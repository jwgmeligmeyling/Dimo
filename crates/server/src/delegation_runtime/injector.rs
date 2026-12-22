use super::*;

/// Complete MCP injection plan resolved for a session launch.
#[derive(Debug, Clone)]
pub struct SessionMcpInjectionPlan {
    pub stdio_servers: CompanionInjectionList,
    pub forwarded_stdio_servers: Vec<(InjectedMcpServer, Vec<(String, String)>)>,
    pub remote_servers: Vec<InjectedRemoteMcpServer>,
}

pub(super) fn default_global_remote_servers() -> Vec<InjectedRemoteMcpServer> {
    services::services::mcp::scan_local_sync()
        .unwrap_or_default()
        .into_iter()
        .filter(|server| server.global && !plugins::is_product_mcp_name(&server.id))
        .filter_map(|server| {
            let object = server.spec.as_object()?;
            let transport = match object.get("type")?.as_str()? {
                "http" => InjectedRemoteMcpTransport::Http,
                "sse" => InjectedRemoteMcpTransport::Sse,
                _ => return None,
            };
            let url = object.get("url")?.as_str()?.trim();
            if url.is_empty() {
                return None;
            }
            let headers = object
                .get("headers")
                .and_then(serde_json::Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(name, value)| {
                    value
                        .as_str()
                        .map(|value| (name.clone(), value.to_string()))
                })
                .collect();
            Some(InjectedRemoteMcpServer {
                name: server.id,
                transport,
                url: url.to_string(),
                headers,
            })
        })
        .collect()
}

pub(super) fn default_global_forwarded_stdio_servers(
    agent_id: &AgentId,
) -> Vec<(InjectedMcpServer, Vec<(String, String)>)> {
    services::services::mcp::read_session_forwarded_servers_sync(agent_id.as_str())
        .into_iter()
        .filter(|(id, _)| !plugins::is_product_mcp_name(id))
        .filter_map(|(id, spec)| {
            let object = spec.as_object()?;
            if object.get("type").and_then(serde_json::Value::as_str) != Some("stdio") {
                return None;
            }
            let command = object
                .get("command")
                .and_then(serde_json::Value::as_str)?
                .trim();
            if command.is_empty() {
                return None;
            }
            let args = object
                .get("args")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect();
            let env = object
                .get("env")
                .and_then(serde_json::Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect();
            Some((
                InjectedMcpServer {
                    name: id,
                    command: PathBuf::from(command),
                    args,
                },
                env,
            ))
        })
        .collect()
}

pub(super) async fn compute_conversation_delegation_depth(pool: &SqlitePool, conversation_id: Uuid) -> u32 {
    let mut depth = 0u32;
    let mut cursor = conversation_id;
    let mut visited = std::collections::HashSet::new();
    while visited.insert(cursor) && depth < 16 {
        let parent: Option<Uuid> =
            sqlx::query_scalar("SELECT parent_session_id FROM sessions WHERE id = ?")
                .bind(cursor)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .flatten();
        let Some(parent_id) = parent else {
            break;
        };
        depth += 1;
        cursor = parent_id;
    }
    depth
}

/// Resolves the bundled `dimo` CLI sidecar binary via `utils::host_bin`,
/// honoring `DIMO_CLI_BIN`, executable validation, and build-tree staging.
pub(crate) fn resolve_dimo_cli_binary() -> Option<PathBuf> {
    utils::host_bin::locate_runnable_host_family_binary("dimo")
}

/// Persists `<data_dir>/runtime-endpoint.json` atomically (`0600` on Unix) so
/// external terminals running `dimo` can auto-discover the active `dimo-server`.
pub(crate) fn persist_runtime_endpoint(
    data_dir: &Path,
    http_base: &str,
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(data_dir)?;
    let target = data_dir.join("runtime-endpoint.json");
    let tmp = data_dir.join(format!(
        "runtime-endpoint.json.tmp-{}-{}",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    let payload = serde_json::json!({
        "url": http_base,
        "pid": std::process::id(),
        "updatedAt": chrono::Utc::now().to_rfc3339(),
    });
    let bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|error| std::io::Error::other(error.to_string()))?;

    {
        use std::io::Write;
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        let mut file = open.open(&tmp)?;
        file.write_all(&bytes)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }

    if let Err(error) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(target)
}

pub struct DimoDelegationInjector {
    pub tokens: Arc<TokenRegistry>,
    pub socket_path: PathBuf,
    pub official_mcp: Arc<OfficialMcpRuntime>,
    pub locate_binary: fn(&str) -> Option<PathBuf>,
    pub space_session: SpaceSessionLookup,
    pub bot_sessions: BotSessionLookup,
    pub bot_relay: BotRelayInjectionConfig,
    pub bot_session_claims: Arc<BotSessionTokenRegistry>,
    global_remote_provider: GlobalRemoteMcpProvider,
    global_forwarded_stdio_provider: GlobalForwardedStdioProvider,
    session_plugin_mcp: Option<Arc<crate::host::plugin_session_mcp::PluginSessionMcp>>,
}

impl std::fmt::Debug for DimoDelegationInjector {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DimoDelegationInjector")
            .field("socket_path", &self.socket_path)
            .finish_non_exhaustive()
    }
}

impl DelegationInjector for DimoDelegationInjector {
    fn companion(&self, context: CompanionInjectionContext<'_>) -> CompanionInjection {
        match self.injected_stdio_servers(context) {
            CompanionInjectionList::Injected(mut servers) if !servers.is_empty() => {
                CompanionInjection::Injected(servers.remove(0))
            }
            CompanionInjectionList::Injected(_) => CompanionInjection::Unsupported {
                code: "companion_features_disabled",
            },
            CompanionInjectionList::Unsupported { code } => {
                CompanionInjection::Unsupported { code }
            }
        }
    }

    fn injected_stdio_servers(
        &self,
        context: CompanionInjectionContext<'_>,
    ) -> CompanionInjectionList {
        if !context.capabilities.accepts_session_mcp_servers {
            return CompanionInjectionList::Unsupported {
                code: "delegation_parent_unsupported",
            };
        }
        let effective_mode = self.effective_agent_tooling_mode(context.agent_id);
        if matches!(effective_mode, "hybrid_cli_first" | "cli_only_internal") {
            tracing::debug!(
                conversation_id = %context.parent_conversation_id,
                agent_id = %context.agent_id,
                effective_mode,
                "omitting internal product stdio MCP injection under CLI-first agent tooling mode"
            );
            return CompanionInjectionList::Injected(Vec::new());
        }
        if let Some(bot_identity) = self
            .bot_sessions
            .resolve_sync(context.parent_conversation_id, context.working_root)
        {
            return self.build_bot_injected_stdio_servers(context, &bot_identity);
        }
        let delegation_on = self.official_mcp.allow_delegation_mcp();
        let space = delegation_on
            && self
                .space_session
                .is_space_session_sync(context.parent_conversation_id);
        self.build_injected_stdio_servers(context, delegation_on, space)
    }

    fn injected_stdio_servers_async<'a>(
        &'a self,
        context: CompanionInjectionContext<'a>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = CompanionInjectionList> + Send + 'a>>
    {
        Box::pin(async move {
            if !context.capabilities.accepts_session_mcp_servers {
                return CompanionInjectionList::Unsupported {
                    code: "delegation_parent_unsupported",
                };
            }
            let effective_mode = self.effective_agent_tooling_mode(context.agent_id);
            if matches!(effective_mode, "hybrid_cli_first" | "cli_only_internal") {
                tracing::debug!(
                    conversation_id = %context.parent_conversation_id,
                    agent_id = %context.agent_id,
                    effective_mode,
                    "omitting internal product stdio MCP injection under CLI-first agent tooling mode"
                );
                return CompanionInjectionList::Injected(Vec::new());
            }
            if let Some(bot_identity) = self
                .bot_sessions
                .resolve(context.parent_conversation_id, context.working_root)
                .await
            {
                return self.build_bot_injected_stdio_servers(context, &bot_identity);
            }
            let depth = self
                .space_session
                .delegation_depth(context.parent_conversation_id)
                .await;
            let depth_limit = self
                .official_mcp
                .host_delegation_limits()
                .map(|limits| limits.depth_limit)
                .unwrap_or(1);
            if depth > 0 && depth >= depth_limit {
                tracing::debug!(
                    conversation_id = %context.parent_conversation_id,
                    agent_id = %context.agent_id,
                    depth,
                    depth_limit,
                    "omitting Dimo-superagent-mcp for leaf delegated conversation at depth limit"
                );
                return CompanionInjectionList::Injected(Vec::new());
            }
            let delegation_on = self.official_mcp.allow_delegation_mcp();
            let space = if delegation_on {
                self.space_session
                    .is_space_session(context.parent_conversation_id)
                    .await
            } else {
                false
            };
            self.build_injected_stdio_servers(context, delegation_on, space)
        })
    }

    fn remote_servers(&self) -> Vec<InjectedRemoteMcpServer> {
        // ADR-0095: Bot Coordinator and Bot Worker sessions MUST NEVER inherit global
        // remote MCP servers; they receive ONLY their dedicated Loopback MCP Relay.
        if let Some(identity) = active_bot_session_scope() {
            return self
                .bot_relay
                .issue_relay_server(&identity)
                .into_iter()
                .collect();
        }
        (self.global_remote_provider)()
    }

    fn remote_servers_for_conversation(
        &self,
        conversation_id: Uuid,
    ) -> Vec<InjectedRemoteMcpServer> {
        self.remote_servers_for_session_sync(conversation_id, Path::new(""))
    }

    fn remote_servers_for_conversation_async<'a>(
        &'a self,
        conversation_id: Uuid,
        working_root: &'a Path,
        _agent_id: &'a AgentId,
    ) -> agents::delegation_inject::RemoteMcpServersFuture<'a> {
        Box::pin(async move {
            self.remote_servers_for_session(conversation_id, working_root)
                .await
        })
    }

    fn forwarded_stdio_servers(
        &self,
        agent_id: &AgentId,
    ) -> Vec<agents::delegation_inject::ForwardedStdioServerEntry> {
        // ADR-0095: Bot Coordinator and Bot Worker sessions MUST NEVER inherit global
        // forwarded stdio MCP servers.
        if active_bot_session_scope().is_some() {
            return Vec::new();
        }
        (self.global_forwarded_stdio_provider)(agent_id)
    }

    fn forwarded_stdio_servers_for_conversation(
        &self,
        conversation_id: Uuid,
        agent_id: &AgentId,
    ) -> Vec<agents::delegation_inject::ForwardedStdioServerEntry> {
        self.forwarded_stdio_servers_for_session_sync(conversation_id, Path::new(""), agent_id)
    }

    fn forwarded_stdio_servers_for_conversation_async<'a>(
        &'a self,
        conversation_id: Uuid,
        working_root: &'a Path,
        agent_id: &'a AgentId,
    ) -> agents::delegation_inject::ForwardedStdioServersFuture<'a> {
        Box::pin(async move {
            self.forwarded_stdio_servers_for_session(conversation_id, working_root, agent_id)
                .await
        })
    }

    fn cli_environment(
        &self,
        conversation_id: Uuid,
        working_root: &Path,
        agent_id: &AgentId,
    ) -> InjectedCliEnvironment {
        let cli_bin = self.resolve_cli_binary();
        let prepend_path_dir = cli_bin
            .as_ref()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        let effective_mode = plugins::resolve_agent_tooling_mode(
            self.official_mcp.agent_tooling_mode_str(),
            std::env::var(plugins::AGENT_TOOLING_MODE_ENV)
                .ok()
                .as_deref(),
            cli_bin.is_some(),
            plugins::agent_supports_cli_first(agent_id.as_str()),
        );

        let mut env = Vec::new();
        if let Some(http_base) = self
            .official_mcp
            .http_base()
            .filter(|value| !value.trim().is_empty())
        {
            env.push(("DIMO_HOST_URL".to_string(), http_base));
        }

        let bot_identity = self
            .bot_sessions
            .resolve_sync(conversation_id, working_root)
            .or_else(|| global_bot_session_registry().get(conversation_id));

        if let Some(identity) = bot_identity {
            let (token, product) =
                self.issue_bot_cli_session_token(conversation_id, working_root, &identity);
            env.push(("DIMO_SESSION_TOKEN".to_string(), token));
            env.push(("DIMO_BOT_ID".to_string(), identity.bot_id));
            env.push(("DIMO_PRODUCT".to_string(), product.to_string()));
        } else if let Some(claims) = self
            .bot_session_claims
            .lookup_conversation(conversation_id)
            .or_else(|| global_bot_session_tokens().lookup_conversation(conversation_id))
        {
            let bot_id = claims.bot_id.clone();
            let (token, product) =
                self.issue_bot_cli_token_from_claims(conversation_id, working_root, claims);
            env.push(("DIMO_SESSION_TOKEN".to_string(), token));
            env.push(("DIMO_BOT_ID".to_string(), bot_id));
            env.push(("DIMO_PRODUCT".to_string(), product.to_string()));
        } else {
            let token = self
                .official_mcp
                .token_for_product("superagent")
                .unwrap_or_else(|| self.official_mcp.superagent_token());
            env.push(("DIMO_SESSION_TOKEN".to_string(), token));
        }

        if !conversation_id.is_nil() {
            env.push((
                "DIMO_CONVERSATION_ID".to_string(),
                conversation_id.to_string(),
            ));
        }
        if !working_root.as_os_str().is_empty() {
            env.push((
                "DIMO_WORKSPACE_ROOT".to_string(),
                working_root.to_string_lossy().into_owned(),
            ));
        }
        env.push((
            plugins::AGENT_TOOLING_MODE_ENV.to_string(),
            effective_mode.to_string(),
        ));

        InjectedCliEnvironment {
            cli_bin,
            prepend_path_dir,
            env,
        }
    }
}

impl DimoDelegationInjector {
    pub fn new(
        tokens: Arc<TokenRegistry>,
        socket_path: PathBuf,
        official_mcp: Arc<OfficialMcpRuntime>,
        locate_binary: fn(&str) -> Option<PathBuf>,
        space_session: SpaceSessionLookup,
    ) -> Self {
        Self {
            tokens,
            socket_path,
            official_mcp,
            locate_binary,
            space_session,
            bot_sessions: BotSessionLookup::None,
            bot_relay: BotRelayInjectionConfig::default(),
            bot_session_claims: Arc::new(BotSessionTokenRegistry::new()),
            global_remote_provider: Arc::new(default_global_remote_servers),
            global_forwarded_stdio_provider: Arc::new(default_global_forwarded_stdio_servers),
            session_plugin_mcp: None,
        }
    }

    pub fn with_session_plugin_mcp(
        mut self,
        plugin_mcp: Option<Arc<crate::host::plugin_session_mcp::PluginSessionMcp>>,
    ) -> Self {
        self.session_plugin_mcp = plugin_mcp;
        self
    }

    pub fn with_bot_sessions(mut self, bot_sessions: BotSessionLookup) -> Self {
        self.bot_sessions = bot_sessions;
        self
    }

    pub fn with_bot_relay(mut self, bot_relay: BotRelayInjectionConfig) -> Self {
        self.bot_relay = bot_relay;
        self
    }

    pub fn with_bot_session_claims(mut self, claims: Arc<BotSessionTokenRegistry>) -> Self {
        self.bot_session_claims = claims;
        self
    }

    #[doc(hidden)]
    pub fn with_global_mcp_providers_for_tests(
        mut self,
        remote: GlobalRemoteMcpProvider,
        forwarded_stdio: GlobalForwardedStdioProvider,
    ) -> Self {
        self.global_remote_provider = remote;
        self.global_forwarded_stdio_provider = forwarded_stdio;
        self
    }

    #[cfg(test)]
    pub(super) fn with_global_mcp_providers(
        self,
        remote: GlobalRemoteMcpProvider,
        forwarded_stdio: GlobalForwardedStdioProvider,
    ) -> Self {
        self.with_global_mcp_providers_for_tests(remote, forwarded_stdio)
    }

    pub fn space_session_lookup(pool: SqlitePool) -> SpaceSessionLookup {
        SpaceSessionLookup::Pool(pool)
    }

    pub(super) fn resolve_cli_binary(&self) -> Option<PathBuf> {
        (self.locate_binary)("dimo")
    }

    pub(super) fn effective_agent_tooling_mode(&self, agent_id: &AgentId) -> &'static str {
        let env_override = std::env::var(plugins::AGENT_TOOLING_MODE_ENV).ok();
        plugins::resolve_agent_tooling_mode(
            self.official_mcp.agent_tooling_mode_str(),
            env_override.as_deref(),
            self.resolve_cli_binary().is_some(),
            plugins::agent_supports_cli_first(agent_id.as_str()),
        )
    }

    pub(super) fn issue_bot_cli_session_token(
        &self,
        conversation_id: Uuid,
        working_root: &Path,
        identity: &BotSessionIdentity,
    ) -> (String, &'static str) {
        let existing_origin = self
            .bot_session_claims
            .lookup_conversation(conversation_id)
            .or_else(|| global_bot_session_tokens().lookup_conversation(conversation_id))
            .and_then(|claims| claims.origin);
        let (permissions, product, mut claims) = match &identity.role {
            BotSessionRole::Coordinator => (
                bot_coordinator_token_permissions(),
                "bot-coordinator",
                BotMcpCallerClaims::coordinator(&identity.bot_id),
            ),
            BotSessionRole::Worker {
                worker_run_id,
                connector_grants,
            } => (
                bot_worker_token_permissions(),
                "bot-worker",
                BotMcpCallerClaims::worker(
                    &identity.bot_id,
                    worker_run_id,
                    connector_grants.clone(),
                ),
            ),
        };
        if let Some(origin) = existing_origin {
            claims = claims.with_origin(origin);
        } else if !conversation_id.is_nil() && !claims.is_worker() {
            claims = claims.with_origin(api_types::bot_v2::BotInteractionOrigin::bot_dm(
                &identity.bot_id,
                Some(conversation_id.to_string()),
            ));
        }
        self.register_bot_cli_token(conversation_id, working_root, permissions, product, claims)
    }

    pub(super) fn issue_bot_cli_token_from_claims(
        &self,
        conversation_id: Uuid,
        working_root: &Path,
        claims: BotMcpCallerClaims,
    ) -> (String, &'static str) {
        let (permissions, product) = match claims.role {
            crate::bot_mcp_tools::BotMcpCallerRole::Coordinator => {
                (bot_coordinator_token_permissions(), "bot-coordinator")
            }
            crate::bot_mcp_tools::BotMcpCallerRole::Worker => {
                (bot_worker_token_permissions(), "bot-worker")
            }
        };
        self.register_bot_cli_token(conversation_id, working_root, permissions, product, claims)
    }

    pub(super) fn register_bot_cli_token(
        &self,
        conversation_id: Uuid,
        working_root: &Path,
        permissions: TokenPermissions,
        product: &'static str,
        claims: BotMcpCallerClaims,
    ) -> (String, &'static str) {
        let token = format!("dimo_cst_{}", Uuid::new_v4().simple());
        self.tokens.register_product_token(
            token.clone(),
            TokenEntry {
                parent_connection_id: String::new(),
                parent_conversation_id: conversation_id,
                working_root: working_root.to_path_buf(),
            },
            permissions,
            product,
        );
        self.bot_session_claims
            .register_token(token.clone(), claims.clone());
        if !conversation_id.is_nil() {
            self.bot_session_claims
                .register_conversation(conversation_id, claims);
        }
        (token, product)
    }

    /// Resolves remote MCP servers for a specific session.
    ///
    /// - Bot Coordinator / Bot Worker sessions receive ONLY `/mcp/bot/<bot_id>` with
    ///   an ephemeral Bearer token issued by [`BotRelayTokenRegistry`] (ZERO global servers).
    /// - Ordinary non-Bot sessions keep existing global remote MCP behavior.
    pub async fn remote_servers_for_session(
        &self,
        conversation_id: Uuid,
        working_root: &Path,
    ) -> Vec<InjectedRemoteMcpServer> {
        if let Some(identity) = self
            .bot_sessions
            .resolve(conversation_id, working_root)
            .await
        {
            return self
                .bot_relay
                .issue_relay_server(&identity)
                .into_iter()
                .collect();
        }
        (self.global_remote_provider)()
    }

    /// Synchronous variant of [`Self::remote_servers_for_session`].
    pub fn remote_servers_for_session_sync(
        &self,
        conversation_id: Uuid,
        working_root: &Path,
    ) -> Vec<InjectedRemoteMcpServer> {
        if let Some(identity) = self
            .bot_sessions
            .resolve_sync(conversation_id, working_root)
        {
            return self
                .bot_relay
                .issue_relay_server(&identity)
                .into_iter()
                .collect();
        }
        (self.global_remote_provider)()
    }

    /// Resolves forwarded stdio MCP servers for a specific session.
    ///
    /// - Bot Coordinator / Bot Worker sessions ALWAYS receive an empty list (ZERO global stdio leakage).
    /// - Ordinary non-Bot sessions keep existing forwarded stdio MCP behavior,
    ///   plus conversation-scoped plugin MCP servers bound to this Conversation.
    pub async fn forwarded_stdio_servers_for_session(
        &self,
        conversation_id: Uuid,
        working_root: &Path,
        agent_id: &AgentId,
    ) -> Vec<(InjectedMcpServer, Vec<(String, String)>)> {
        if self
            .bot_sessions
            .resolve(conversation_id, working_root)
            .await
            .is_some()
        {
            return Vec::new();
        }
        let mut servers = (self.global_forwarded_stdio_provider)(agent_id);
        if let Some(plugin_mcp) = &self.session_plugin_mcp {
            servers.extend(
                plugin_mcp
                    .servers_for_session(conversation_id, agent_id)
                    .await,
            );
        }
        servers
    }

    /// Synchronous variant of [`Self::forwarded_stdio_servers_for_session`].
    pub fn forwarded_stdio_servers_for_session_sync(
        &self,
        conversation_id: Uuid,
        working_root: &Path,
        agent_id: &AgentId,
    ) -> Vec<(InjectedMcpServer, Vec<(String, String)>)> {
        if self
            .bot_sessions
            .resolve_sync(conversation_id, working_root)
            .is_some()
        {
            return Vec::new();
        }
        (self.global_forwarded_stdio_provider)(agent_id)
    }

    /// Resolves the complete MCP injection bundle (product stdio companion, forwarded
    /// stdio servers, and remote HTTP/SSE servers) for a session launch.
    pub async fn resolve_session_mcp_bundle(
        &self,
        context: CompanionInjectionContext<'_>,
    ) -> SessionMcpInjectionPlan {
        let stdio_servers = self.injected_stdio_servers_async(context).await;
        let forwarded_stdio_servers = self
            .forwarded_stdio_servers_for_session(
                context.parent_conversation_id,
                context.working_root,
                context.agent_id,
            )
            .await;
        let remote_servers = self
            .remote_servers_for_session(context.parent_conversation_id, context.working_root)
            .await;
        SessionMcpInjectionPlan {
            stdio_servers,
            forwarded_stdio_servers,
            remote_servers,
        }
    }

    pub(super) fn build_bot_injected_stdio_servers(
        &self,
        context: CompanionInjectionContext<'_>,
        identity: &BotSessionIdentity,
    ) -> CompanionInjectionList {
        let existing_origin = self
            .bot_session_claims
            .lookup_conversation(context.parent_conversation_id)
            .and_then(|c| c.origin);
        let (features, permissions, product, mut claims) = match &identity.role {
            BotSessionRole::Coordinator => (
                "bot-coordinator,feedback,ask,browser",
                bot_coordinator_token_permissions(),
                "bot-coordinator",
                BotMcpCallerClaims::coordinator(&identity.bot_id),
            ),
            BotSessionRole::Worker {
                worker_run_id,
                connector_grants,
            } => {
                let has_browser = connector_grants
                    .iter()
                    .any(|grant| grant.eq_ignore_ascii_case("browser"));
                (
                    if has_browser {
                        "bot-worker,feedback,ask,browser"
                    } else {
                        "bot-worker,feedback,ask"
                    },
                    bot_worker_token_permissions(),
                    "bot-worker",
                    BotMcpCallerClaims::worker(
                        &identity.bot_id,
                        worker_run_id,
                        connector_grants.clone(),
                    ),
                )
            }
        };
        if let Some(origin) = existing_origin {
            claims = claims.with_origin(origin);
        }
        let Some((server, token)) = self.product_server_with_token(
            context,
            plugins::SUPERAGENT_MCP_NAME,
            "dimo-mcp",
            features,
            permissions,
            product,
        ) else {
            return CompanionInjectionList::Unsupported {
                code: "companion_binary_missing",
            };
        };
        self.bot_session_claims
            .register_token(token, claims.clone());
        self.bot_session_claims
            .register_conversation(context.parent_conversation_id, claims);
        CompanionInjectionList::Injected(vec![server])
    }

    pub(super) fn build_injected_stdio_servers(
        &self,
        context: CompanionInjectionContext<'_>,
        delegation_on: bool,
        space: bool,
    ) -> CompanionInjectionList {
        let session_bits = if self.official_mcp.allow_session_mcp() {
            self.official_mcp.session_features()
        } else {
            0
        };
        let features = plugins::superagent_mcp_features(delegation_on, space, session_bits);
        let permissions = TokenPermissions {
            delegation: delegation_on,
            feedback: session_bits & SESSION_FEAT_FEEDBACK != 0,
            ask: session_bits & SESSION_FEAT_ASK != 0,
            session_info: delegation_on || (session_bits & SESSION_FEAT_SESSIONS != 0),
            session_control: session_bits & SESSION_FEAT_SESSION_CONTROL != 0,
            workspace_write: delegation_on,
            collaboration: delegation_on,
            space_session: space,
        };
        let Some((server, _token)) = self.product_server_with_token(
            context,
            plugins::SUPERAGENT_MCP_NAME,
            "dimo-mcp",
            &features,
            permissions,
            "superagent",
        ) else {
            return CompanionInjectionList::Unsupported {
                code: "companion_binary_missing",
            };
        };
        CompanionInjectionList::Injected(vec![server])
    }

    pub(super) fn product_server_with_token(
        &self,
        context: CompanionInjectionContext<'_>,
        name: &str,
        binary_id: &str,
        features: &str,
        permissions: TokenPermissions,
        product: &str,
    ) -> Option<(InjectedMcpServer, String)> {
        let command = (self.locate_binary)(binary_id)?;
        let token = Uuid::new_v4().to_string();
        self.tokens.register_product_token(
            token.clone(),
            TokenEntry {
                parent_connection_id: context.parent_connection_id.to_string(),
                parent_conversation_id: context.parent_conversation_id,
                working_root: context.working_root.to_path_buf(),
            },
            permissions,
            product,
        );
        let mut args = vec![
            "--parent-connection-id".to_string(),
            context.parent_connection_id.to_string(),
            "--socket-path".to_string(),
            self.socket_path.to_string_lossy().into_owned(),
            "--token".to_string(),
            token.clone(),
            "--features".to_string(),
            features.to_string(),
            "--conversation-id".to_string(),
            context.parent_conversation_id.to_string(),
            "--workspace-root".to_string(),
            context.working_root.to_string_lossy().into_owned(),
            "--parent-pid".to_string(),
            std::process::id().to_string(),
            "--product".to_string(),
            product.to_string(),
        ];
        if let Some(url) = self.official_mcp.http_base() {
            args.push("--server-url".to_string());
            args.push(url);
            if let Some(plugin_token) = self.official_mcp.token_for_product(product) {
                args.push("--server-token".to_string());
                args.push(plugin_token);
            }
        }
        let exposure_mode = if matches!(product, "bot-coordinator" | "bot-worker") {
            "full"
        } else {
            plugins::resolve_mcp_exposure_mode(
                self.official_mcp.mcp_exposure_mode_str(),
                context.agent_id.as_str(),
            )
        };
        args.push("--exposure-mode".to_string());
        args.push(exposure_mode.to_string());
        Some((
            InjectedMcpServer {
                name: name.to_string(),
                command,
                args,
            },
            token,
        ))
    }
}
