use super::*;

pub(super) fn ensure_non_empty_checkpoint(value: Option<&str>, message: &str) -> Result<(), EngineError> {
    if value.is_some_and(|cp| cp.trim().is_empty()) {
        return Err(EngineError::InvalidRequest(message.to_string()));
    }
    Ok(())
}

pub(super) fn is_unrecoverable_codex_rollout_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("rollout")
        || lower.contains("is empty")
        || lower.contains("failed to read thread")
        || lower.contains("no such file")
        || (lower.contains("not found") && !lower.contains("model"))
}

pub(super) fn working_dir_skill_roots(working_dir: &Path) -> [PathBuf; 2] {
    [
        working_dir.join(".agents").join("skills"),
        working_dir.join(".codex").join("skills"),
    ]
}

pub(super) fn enrich_codex_engine_error(err: EngineError, extra_roots: &[PathBuf]) -> EngineError {
    let enrich = |msg: String| {
        crate::skills::enrich_codex_skills_traversal_error(&msg, extra_roots).unwrap_or(msg)
    };
    match err {
        EngineError::Rpc { code, message } => EngineError::Rpc {
            code,
            message: enrich(message),
        },
        EngineError::Transport(message) => EngineError::Transport(enrich(message)),
        other => other,
    }
}

pub async fn resolve_codex_binary(spec: &EngineStartSpec) -> Result<PathBuf, EngineError> {
    let env_val = |key: &str| {
        spec.env
            .get(key)
            .cloned()
            .or_else(|| std::env::var(key).ok())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    if let Some(val) = env_val("DIMO_CODEX_PATH") {
        let p = PathBuf::from(&val);
        return if p.is_file() {
            Ok(p)
        } else {
            Err(EngineError::BinaryNotFound(format!(
                "DIMO_CODEX_PATH `{val}` not found"
            )))
        };
    }
    if let Some(p) = env_val("CODEX_PATH")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return Ok(p);
    }

    let bins: &[&str] = if cfg!(windows) {
        &["codex.exe", "codex.cmd"]
    } else {
        &["codex"]
    };
    let find_in = |dir: &Path| bins.iter().map(|n| dir.join(n)).find(|p| p.is_file());

    if let Some(spec_path) = spec.env.get("PATH").or_else(|| spec.env.get("Path"))
        && let Some(found) = std::env::split_paths(spec_path).find_map(|d| find_in(&d))
    {
        return Ok(found);
    }
    for name in bins {
        if let Some(found) = workspace_utils::shell::resolve_executable_path(name).await {
            return Ok(found);
        }
    }

    let mut fallback_dirs: Vec<PathBuf> = env_val("USERPROFILE")
        .or_else(|| env_val("HOME"))
        .into_iter()
        .map(|h| PathBuf::from(h).join(".local/bin"))
        .collect();
    if cfg!(windows) {
        fallback_dirs.extend(
            std::env::var("APPDATA")
                .ok()
                .map(|d| PathBuf::from(d).join("npm")),
        );
        fallback_dirs.extend(
            std::env::var("LOCALAPPDATA")
                .ok()
                .map(|d| PathBuf::from(d).join("Programs/OpenAI/Codex/bin")),
        );
    }
    fallback_dirs
        .iter()
        .find_map(|dir| find_in(dir))
        .ok_or_else(|| EngineError::BinaryNotFound("codex CLI not found".into()))
}

pub(super) struct CodexHandleContext {
    spec: EngineStartSpec,
    lease: ServerHandleLease<CodexAppServer>,
    active_prompt_id: RwLock<Option<Uuid>>,
    active_turn_id: RwLock<Option<String>>,
    had_additional_directories: AtomicBool,
}

impl CodexHandleContext {
    pub(super) fn server(&self) -> &Arc<CodexAppServer> {
        self.lease.server()
    }
}

/// `NativeEngineDriver` implementation backed by `CodexAppServer`.
#[derive(Default)]
pub struct CodexNativeDriver {
    handles: RwLock<HashMap<Uuid, Arc<CodexHandleContext>>>,
}

impl CodexNativeDriver {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn connect_duplex<R, W>(
        spec: EngineStartSpec,
        reader: R,
        writer: W,
        stderr_tail: Option<Arc<StderrTail>>,
    ) -> Result<(Self, EngineHandle), EngineError>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let tail = stderr_tail.unwrap_or_else(|| Arc::new(StderrTail::new()));
        let server = CodexAppServer::connect_over_io_with_stderr(
            spec.workspace_id,
            reader,
            writer,
            None,
            None,
            tail,
        );
        let roots = crate::skills::codex_extra_skill_roots(&spec.working_dir, None, &spec.env);
        server
            .handshake()
            .await
            .map_err(|err| enrich_codex_engine_error(err, &roots))?;
        let driver = Self::new();
        let handle = driver.bind_existing_server(spec, server, None);
        Ok((driver, handle))
    }

    pub fn bind_existing_server(
        &self,
        spec: EngineStartSpec,
        server: Arc<CodexAppServer>,
        initial_thread_id: Option<String>,
    ) -> EngineHandle {
        self.bind_leased_server(spec, ServerHandleLease::acquire(server), initial_thread_id)
    }

    pub(super) fn bind_leased_server(
        &self,
        spec: EngineStartSpec,
        lease: ServerHandleLease<CodexAppServer>,
        initial_thread_id: Option<String>,
    ) -> EngineHandle {
        let connection_id = Uuid::new_v4();
        let official = !spec.uses_custom_base_url(NativeEngineKind::CodexNative);
        let clean_initial = initial_thread_id.filter(|s| !is_placeholder_engine_session_id(s));
        let handle = EngineHandle::new(
            connection_id,
            NativeEngineKind::CodexNative,
            spec.workspace_id,
            spec.working_dir.clone(),
            official,
            clean_initial,
        );
        let had_additional_directories = AtomicBool::new(!spec.additional_directories.is_empty());
        let ctx = Arc::new(CodexHandleContext {
            spec,
            lease,
            active_prompt_id: RwLock::new(None),
            active_turn_id: RwLock::new(None),
            had_additional_directories,
        });
        if let Ok(mut map) = self.handles.write() {
            map.insert(connection_id, ctx);
        }
        handle
    }

    pub(super) async fn ensure_server_for_handle(
        &self,
        handle: &EngineHandle,
    ) -> Result<(Arc<CodexHandleContext>, Arc<CodexAppServer>), EngineError> {
        let ctx = self
            .handles
            .read()
            .ok()
            .and_then(|map| map.get(&handle.connection_id).cloned())
            .ok_or(EngineError::UnknownHandle(handle.connection_id))?;

        if ctx.server().is_alive() {
            return Ok((Arc::clone(&ctx), Arc::clone(ctx.server())));
        }

        let reconnected = get_or_spawn_workspace_server(&ctx.spec).await?;
        let reconnected_server = Arc::clone(reconnected.server());
        // Preserve in-flight turn identity across reconnection so that steer /
        // interrupt issued immediately after auto-reconnect can still find the
        // active prompt/turn IDs and reach the new server.
        let preserved_prompt_id = ctx.active_prompt_id.read().ok().and_then(|g| *g);
        let preserved_turn_id = ctx.active_turn_id.read().ok().and_then(|g| g.clone());
        let preserved_had_dirs = ctx.had_additional_directories.load(Ordering::Relaxed);
        let updated_ctx = Arc::new(CodexHandleContext {
            spec: ctx.spec.clone(),
            lease: reconnected,
            active_prompt_id: RwLock::new(preserved_prompt_id),
            active_turn_id: RwLock::new(preserved_turn_id),
            had_additional_directories: AtomicBool::new(preserved_had_dirs),
        });
        let previous =
            self.handles
                .write()
                .ok()
                .and_then(|mut map| match map.entry(handle.connection_id) {
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        Some(entry.insert(Arc::clone(&updated_ctx)))
                    }
                    std::collections::hash_map::Entry::Vacant(_) => None,
                });
        let Some(prev) = previous else {
            let new_key = CodexServerCacheKey::from_spec(&updated_ctx.spec);
            global_codex_servers()
                .release_and_shutdown_if_unused(&new_key, &updated_ctx.lease)
                .await;
            return Err(EngineError::UnknownHandle(handle.connection_id));
        };
        let prev_key = CodexServerCacheKey::from_spec(&prev.spec);
        global_codex_servers()
            .release_and_shutdown_if_unused(&prev_key, &prev.lease)
            .await;
        Ok((updated_ctx, reconnected_server))
    }

    pub async fn list_thread_turns(
        &self,
        handle: &EngineHandle,
        paginated: bool,
        before_turn_id: Option<&str>,
        limit: Option<usize>,
    ) -> Result<CodexTurnsPage, EngineError> {
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        let thread_id = handle
            .external_session_id()
            .filter(|s| !is_placeholder_engine_session_id(s))
            .ok_or_else(|| {
                EngineError::InvalidRequest("handle has no bound Codex threadId".to_string())
            })?;
        server
            .list_turns(&thread_id, paginated, before_turn_id, limit)
            .await
    }
}

pub(super) async fn get_or_spawn_workspace_server(
    spec: &EngineStartSpec,
) -> Result<ServerHandleLease<CodexAppServer>, EngineError> {
    let key = CodexServerCacheKey::from_spec(spec);
    global_codex_servers()
        .get_or_spawn(key, || CodexAppServer::spawn_for_workspace(spec))
        .await
}

pub(super) async fn find_alive_server_for_provider(spec: &EngineStartSpec) -> Option<Arc<CodexAppServer>> {
    let target = CodexServerCacheKey::from_spec(spec);
    global_codex_servers()
        .find_alive(|key| {
            key.provider_instance_id == target.provider_instance_id
                && key.auth_fingerprint == target.auth_fingerprint
                && key.native_config_fingerprint == target.native_config_fingerprint
        })
        .await
}

#[async_trait]
impl NativeEngineDriver for CodexNativeDriver {
    fn engine_id(&self) -> &str {
        NativeEngineKind::CodexNative.engine_id()
    }

    fn kind(&self) -> Option<NativeEngineKind> {
        Some(NativeEngineKind::CodexNative)
    }

    fn supports_agent(&self, agent_kind_or_id: &str) -> bool {
        matches!(
            normalize_agent_token(agent_kind_or_id).as_str(),
            "codex" | "codex_native" | "openai_codex" | "codex_cli"
        )
    }

    fn capabilities(&self) -> EngineCapabilities {
        codex_capabilities(self.engine_id())
    }

    fn normalize_mode(&self, raw: &str) -> Option<String> {
        codex_normalize_mode(raw)
    }

    fn resolve_auth(&self, env: &HashMap<String, String>) -> EngineAuth {
        resolve_codex_auth(env)
    }

    fn prepare_launch_env(
        &self,
        locked_program: &Path,
        snapshot_env: &HashMap<String, String>,
        launch_env: &mut HashMap<String, String>,
        scrubbed_keys: &mut Vec<String>,
    ) {
        prepare_codex_launch_env(locked_program, snapshot_env, launch_env, scrubbed_keys);
    }

    fn profile_isolation_dir(&self) -> Option<(&'static str, &'static str)> {
        Some(("CODEX_HOME", "codex-home"))
    }

    fn uses_custom_base_url(&self, spec: &EngineStartSpec) -> bool {
        spec.uses_custom_base_url(NativeEngineKind::CodexNative)
    }

    fn resolve_default_model(&self, env: &HashMap<String, String>) -> Option<String> {
        resolve_codex_default_model(env)
    }

    fn resolve_default_mode(&self, env: &HashMap<String, String>) -> Option<String> {
        resolve_codex_default_mode(env)
    }

    fn bundled_models(&self) -> Vec<EngineModelInfo> {
        default_codex_models()
    }

    fn accepts_model_id(&self, model_id: &str, env: &HashMap<String, String>) -> bool {
        codex_accepts_model_id(model_id, env)
    }

    async fn invalidate_caches(&self) -> usize {
        invalidate_codex_servers().await
    }

    async fn start(&self, spec: EngineStartSpec) -> Result<EngineHandle, EngineError> {
        let lease = get_or_spawn_workspace_server(&spec).await?;
        Ok(self.bind_leased_server(spec, lease, None))
    }

    async fn send_prompt(
        &self,
        handle: &EngineHandle,
        mut request: EnginePromptRequest,
    ) -> Result<EngineEventStream, EngineError> {
        let servers = request.mcp_servers.take();
        self.send_prompt_with_mcp(handle, request, Box::pin(std::future::ready(servers)))
            .await
    }

    async fn send_prompt_with_mcp(
        &self,
        handle: &EngineHandle,
        request: EnginePromptRequest,
        servers: futures::future::BoxFuture<'_, Option<Value>>,
    ) -> Result<EngineEventStream, EngineError> {
        let (ctx, server) = self.ensure_server_for_handle(handle).await?;

        let requested = request
            .session_id
            .clone()
            .or_else(|| handle.external_session_id());
        let effective_model = request.model.as_deref().or(ctx.spec.model.as_deref());
        // Decide on the same server that will initialize the thread, after
        // reconnect. Resolving the list grants plugin access.
        let mcp = if requested
            .as_deref()
            .is_some_and(|id| server.is_thread_loaded(id))
        {
            None
        } else {
            servers.await
        };
        let effective_mcp = mcp.as_ref().or(Some(&ctx.spec.mcp_servers));
        let effective_dirs = &request.additional_directories;
        if !effective_dirs.is_empty() {
            ctx.had_additional_directories
                .store(true, Ordering::Relaxed);
        }
        let force_workspace_policy =
            effective_dirs.is_empty() && ctx.had_additional_directories.load(Ordering::Relaxed);
        let allow_local_network = ctx
            .spec
            .env
            .get("DIMO_CLI_BIN")
            .is_some_and(|v| !v.trim().is_empty());

        let (thread_id, session_init_event) = server
            .ensure_thread(
                requested.as_deref(),
                effective_model,
                &ctx.spec.working_dir,
                effective_mcp,
                request.permission_mode.as_deref(),
            )
            .await?;
        handle.set_external_session_id(Some(thread_id.clone()));

        let turn_stream = server.turn_router().register_turn(
            TurnRouteFilter::CodexThread {
                thread_id: thread_id.clone(),
            },
            Arc::clone(server.stderr_tail()),
        );

        if let Some(init_ev) = session_init_event {
            server.publish_event(init_ev);
        }

        if let Ok(mut pid_guard) = ctx.active_prompt_id.write() {
            *pid_guard = Some(request.prompt_id);
        }
        let start_res = server
            .start_turn_inner(
                &thread_id,
                request.prompt_id,
                &request.blocks,
                effective_model,
                request.effort.as_deref(),
                request.permission_mode.as_deref(),
                &ctx.spec.working_dir,
                effective_dirs,
                request.mode,
                force_workspace_policy,
                allow_local_network,
            )
            .await?;
        if let Ok(mut guard) = ctx.active_turn_id.write() {
            *guard = nested_or_str(&start_res, "turn", "id", "turnId");
        }

        Ok(Box::pin(turn_stream))
    }

    async fn steer(
        &self,
        handle: &EngineHandle,
        request: EngineSteerRequest,
    ) -> Result<EngineSteerReceipt, EngineError> {
        let (ctx, server) = self.ensure_server_for_handle(handle).await?;
        let thread_id = request
            .session_id
            .or_else(|| handle.external_session_id())
            .filter(|s| !is_placeholder_engine_session_id(s))
            .ok_or_else(|| {
                EngineError::InvalidRequest("cannot steer without active Codex threadId".into())
            })?;

        let active_pid = ctx.active_prompt_id.read().ok().and_then(|g| *g);
        if let (Some(expected_pid), Some(current_pid)) = (request.expected_prompt_id, active_pid)
            && expected_pid != current_pid
        {
            return Ok(EngineSteerReceipt::Rejected {
                code: "turn_mismatch".to_string(),
                message: format!(
                    "expected prompt `{expected_pid}` does not match active prompt `{current_pid}`"
                ),
            });
        }

        let actual_turn_id = ctx.active_turn_id.read().ok().and_then(|g| g.clone());
        let receipt = server
            .steer_turn(&thread_id, actual_turn_id.as_deref(), &request.blocks)
            .await?;
        if matches!(receipt, EngineSteerReceipt::Accepted { .. }) {
            server.publish_event(EngineEvent::PromptSteered {
                prompt_id: active_pid.map(|id| id.to_string()),
                session_id: Some(thread_id),
            });
        }
        Ok(receipt)
    }

    async fn interrupt(&self, handle: &EngineHandle) -> Result<(), EngineError> {
        let (ctx, server) = self.ensure_server_for_handle(handle).await?;
        let Some(thread_id) = handle
            .external_session_id()
            .filter(|s| !is_placeholder_engine_session_id(s))
        else {
            return Ok(());
        };
        let turn_id = ctx.active_turn_id.read().ok().and_then(|g| g.clone());
        server.interrupt_turn(&thread_id, turn_id.as_deref()).await
    }

    async fn fork_session(
        &self,
        handle: &EngineHandle,
        request: EngineForkRequest,
    ) -> Result<EngineForkReceipt, EngineError> {
        ensure_non_empty_checkpoint(
            request.checkpoint_point.as_deref(),
            "fork_session checkpoint_point cannot be empty",
        )?;
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        let source = request
            .source_session_id
            .or_else(|| handle.external_session_id())
            .filter(|s| !is_placeholder_engine_session_id(s))
            .ok_or_else(|| {
                EngineError::InvalidRequest("fork_session requires a source Codex threadId".into())
            })?;
        server
            .fork_thread(
                &source,
                request.new_session_id.as_deref(),
                request.checkpoint_point.as_deref(),
            )
            .await
    }

    async fn revert_to(
        &self,
        handle: &EngineHandle,
        checkpoint: EngineCheckpoint,
    ) -> Result<(), EngineError> {
        ensure_non_empty_checkpoint(
            checkpoint.external_session_point.as_deref(),
            "revert_to external_session_point cannot be empty",
        )?;
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        let thread_id = checkpoint
            .session_id
            .or_else(|| handle.external_session_id())
            .filter(|s| !is_placeholder_engine_session_id(s))
            .ok_or_else(|| {
                EngineError::InvalidRequest("revert_to requires a bound Codex threadId".into())
            })?;
        let before = checkpoint.external_session_point.as_deref();
        server
            .revert_thread(&thread_id, before, checkpoint.turn_ordinal)
            .await
    }

    async fn respond_permission(
        &self,
        handle: &EngineHandle,
        decision: EnginePermissionDecision,
    ) -> Result<(), EngineError> {
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        server.respond_server_request(&decision).await
    }

    async fn respond_question(
        &self,
        handle: &EngineHandle,
        request_id: &str,
        answers: Value,
        cancelled: bool,
    ) -> Result<(), EngineError> {
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        server
            .respond_question_request(request_id, &answers, cancelled)
            .await
    }

    async fn list_models(
        &self,
        handle: &EngineHandle,
    ) -> Result<Vec<EngineModelInfo>, EngineError> {
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        Ok(server.list_models().await)
    }

    async fn probe_models_for_provider(
        &self,
        spec: &EngineStartSpec,
    ) -> Result<Option<Vec<EngineModelInfo>>, EngineError> {
        if let Some(existing) = find_alive_server_for_provider(spec).await {
            return existing.probe_models_fresh().await.map(Some);
        }
        let mut probe_spec = spec.clone();
        probe_spec.workspace_id = Uuid::nil();
        let server = CodexAppServer::spawn_for_workspace(&probe_spec).await?;
        let probe_res = server.probe_models_fresh().await;
        let _ = server.shutdown().await;
        probe_res.map(Some)
    }

    fn rate_limits(&self, handle: &EngineHandle) -> Option<EngineRateLimits> {
        self.handles
            .read()
            .ok()?
            .get(&handle.connection_id)?
            .server()
            .latest_rate_limits()
    }

    fn cache_status(&self, _handle: &EngineHandle) -> Option<EngineCacheStatus> {
        None
    }

    async fn shutdown(&self, handle: EngineHandle) -> Result<(), EngineError> {
        let removed = self
            .handles
            .write()
            .ok()
            .and_then(|mut m| m.remove(&handle.connection_id));
        if let Some(ctx) = removed {
            let key = CodexServerCacheKey::from_spec(&ctx.spec);
            global_codex_servers()
                .release_and_shutdown_if_unused(&key, &ctx.lease)
                .await;
        }
        Ok(())
    }
}

/// Converts Dimo's canonical session MCP server map (`build_native_session_mcp_json`)
/// into the Codex `app-server` `config.mcp_servers` schema:
/// - Streamable HTTP/SSE servers use `url` + `http_headers` (NOT `headers`), with no `type`.
/// - Stdio servers use `command` + optional `args`/`env`/`cwd`, with no `type`.
///
/// Passing `headers` or foreign `type` fields raw causes Codex to omit `Authorization`
/// on Bot loopback HTTP MCP relays (401 + OAuth discovery/startup stall).
pub(crate) fn serialize_codex_session_mcp(mcp_servers: &Value) -> Option<Value> {
    let obj = mcp_servers.as_object()?;
    if obj.is_empty() {
        return None;
    }

    let mut mapped = serde_json::Map::new();
    for (name, spec) in obj {
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            continue;
        }
        let Some(entry) = spec.as_object() else {
            continue;
        };
        if entry.get("disabled").and_then(Value::as_bool) == Some(true)
            || entry.get("enabled").and_then(Value::as_bool) == Some(false)
        {
            continue;
        }

        let mut server = serde_json::Map::new();
        if let Some(url) = entry
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            server.insert("url".into(), Value::String(url.to_string()));
            if let Some(headers) = entry
                .get("http_headers")
                .or_else(|| entry.get("headers"))
                .and_then(Value::as_object)
            {
                let mut clean_headers = serde_json::Map::new();
                for (hk, hv) in headers {
                    let Some(val) = hv.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    clean_headers.insert(hk.clone(), Value::String(val.to_string()));
                }
                if !clean_headers.is_empty() {
                    server.insert("http_headers".into(), Value::Object(clean_headers));
                }
            }
        } else if let Some(command) = entry
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            server.insert("command".into(), Value::String(command.to_string()));
            if let Some(args) = entry.get("args").and_then(Value::as_array) {
                let clean_args: Vec<Value> = args
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| Value::String(s.to_string()))
                    .collect();
                if !clean_args.is_empty() {
                    server.insert("args".into(), Value::Array(clean_args));
                }
            }
            if let Some(env) = entry.get("env").and_then(Value::as_object) {
                let mut clean_env = serde_json::Map::new();
                for (ek, ev) in env {
                    let Some(val) = ev.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    clean_env.insert(ek.clone(), Value::String(val.to_string()));
                }
                if !clean_env.is_empty() {
                    server.insert("env".into(), Value::Object(clean_env));
                }
            }
            if let Some(cwd) = entry
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                server.insert("cwd".into(), Value::String(cwd.to_string()));
            }
        } else {
            continue;
        }

        for key in ["enabled", "required"] {
            if let Some(flag) = entry.get(key).and_then(Value::as_bool) {
                server.insert(key.into(), Value::Bool(flag));
            }
        }
        for key in ["startup_timeout_sec", "tool_timeout_sec"] {
            if let Some(val) = entry.get(key).filter(|v| v.is_number()) {
                server.insert(key.into(), val.clone());
            }
        }

        mapped.insert(trimmed_name.to_string(), Value::Object(server));
    }

    (!mapped.is_empty()).then_some(Value::Object(mapped))
}

