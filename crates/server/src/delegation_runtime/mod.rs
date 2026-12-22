use std::{
    cell::RefCell,
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use agents::{
    AgentConnectionStatus, AgentEvent, AgentId, AgentRuntime, AgentSessionConfigOverride,
    CompanionInjection, CompanionInjectionContext, CompanionInjectionList, DelegationInjector,
    InjectedCliEnvironment, InjectedMcpServer, InjectedRemoteMcpServer, InjectedRemoteMcpTransport,
    InternalPromptBlock,
    events::DelegationResultSummary,
    ids::{AgentConnectionId, AgentSessionId},
};
use api_types::bot_v2::{BotItemStatus, ConnectorOwnerKind, WorkspaceTopologySnapshot};
use async_trait::async_trait;
use bots::{
    BotConnectorService, BotHomeService, BotItemService, BotWorkerOrchestrator,
    home::{MEMORY_FILE, SOUL_FILE},
    memory::{LiveTurnContextTracker, fence_memory_for_prompt},
};
use conversations::{
    BeforeTurnContext, ConversationContext, ConversationSessionService,
    CreateDelegatedConversation, ScopedConversationControl, create_delegated_conversation,
};
use db::models::{
    bot_v2::{BotDb, BotWorkerRunDb},
    session::Session,
};
use delegation::{
    AssistantReplyAccumulator, ChildStatusLookup, ChildStatusRecord, ConnectionSpawner,
    DelegationBroker, DelegationCompletedEvent, DelegationConfig, DelegationError,
    DelegationEventEmitter, DelegationLink, DelegationListener, DelegationMetaWriter,
    DelegationOutcome, DelegationService, DelegationStartedEvent, DepthLookup,
    InMemoryCompanionFeatures, ParentSessionLookup, ResolverEntry, SpawnerError, TaskStatus,
    TokenEntry, TokenPermissions, TokenRegistry, process_resolver_event,
};
use plugins::{
    OfficialMcpRuntime, SESSION_FEAT_ASK, SESSION_FEAT_FEEDBACK, SESSION_FEAT_SESSION_CONTROL,
    SESSION_FEAT_SESSIONS,
};
use sqlx::SqlitePool;
use tokio::{
    sync::{Mutex, RwLock as AsyncRwLock, broadcast::error::RecvError},
    task::JoinHandle,
};
use uuid::Uuid;

use crate::{
    bot_mcp_relay::BotRelayTokenRegistry,
    bot_mcp_tools::{BotMcpCallerClaims, BotSessionTokenRegistry},
    product_mcp::{
        bot_coordinator_token_permissions, bot_worker_token_permissions, global_bot_session_tokens,
    },
};

type ResolverMap = Arc<Mutex<HashMap<Uuid, ResolverEntry>>>;
type GlobalRemoteMcpProvider = Arc<dyn Fn() -> Vec<InjectedRemoteMcpServer> + Send + Sync>;
type GlobalForwardedStdioProvider =
    Arc<dyn Fn(&AgentId) -> Vec<(InjectedMcpServer, Vec<(String, String)>)> + Send + Sync>;

static ACTIVE_ORCHESTRATION: std::sync::RwLock<
    Option<Arc<delegation::orchestration::OrchestrationService>>,
> = std::sync::RwLock::new(None);
static GLOBAL_BOT_RELAY_CONFIG: OnceLock<BotRelayInjectionConfig> = OnceLock::new();
static GLOBAL_BOT_SESSION_REGISTRY: OnceLock<Arc<BotSessionRegistry>> = OnceLock::new();
static GLOBAL_BOT_PREAMBLE_DEPS: OnceLock<BotPreambleDepsHost> = OnceLock::new();

tokio::task_local! {
    static ACTIVE_BOT_SESSION_SCOPE: BotSessionIdentity;
}

thread_local! {
    static ACTIVE_BOT_SESSION_SYNC_SCOPE: RefCell<Option<BotSessionIdentity>> =
        const { RefCell::new(None) };
}

pub(crate) fn active_orchestration_service()
-> Option<Arc<delegation::orchestration::OrchestrationService>> {
    ACTIVE_ORCHESTRATION.read().ok().and_then(|g| g.clone())
}

/// Returns the process-wide late-bound Bot Loopback MCP Relay config shared with
/// [`DimoDelegationInjector`].
pub fn global_bot_relay_config() -> BotRelayInjectionConfig {
    GLOBAL_BOT_RELAY_CONFIG
        .get_or_init(BotRelayInjectionConfig::default)
        .clone()
}

/// Attaches the running Loopback Bot MCP Relay base URL and [`BotRelayTokenRegistry`]
/// for `W4-A` composition wiring.
#[allow(dead_code)]
pub fn attach_bot_v2_relay(base_url: impl Into<String>, tokens: Arc<BotRelayTokenRegistry>) {
    global_bot_relay_config().attach(base_url, tokens);
}

/// Returns the process-wide in-memory registry mapping active Bot Coordinator and
/// Bot Worker conversation IDs to their [`BotSessionIdentity`].
pub fn global_bot_session_registry() -> Arc<BotSessionRegistry> {
    GLOBAL_BOT_SESSION_REGISTRY
        .get_or_init(|| Arc::new(BotSessionRegistry::new()))
        .clone()
}

/// Registers an active Bot Coordinator conversation for MCP isolation, `/mcp`
/// claim resolution, and Turn 1 / Turn 2+ preamble/delta injection (1v1 DM origin).
pub fn register_bot_coordinator_session(
    conversation_id: Uuid,
    bot_id: impl Into<String>,
    home_path: Option<PathBuf>,
) {
    let bot_id = bot_id.into();
    let origin = api_types::bot_v2::BotInteractionOrigin::bot_dm(
        bot_id.clone(),
        Some(conversation_id.to_string()),
    );
    register_bot_coordinator_session_with_origin(conversation_id, bot_id, home_path, origin);
}

/// Registers an active Bot Coordinator conversation with an explicit [`BotInteractionOrigin`]
/// (1v1 DM or GroupSpace member room) so all Host MCP tool calls inherit authoritative room origin.
pub fn register_bot_coordinator_session_with_origin(
    conversation_id: Uuid,
    bot_id: impl Into<String>,
    home_path: Option<PathBuf>,
    origin: api_types::bot_v2::BotInteractionOrigin,
) {
    let bot_id = bot_id.into();
    global_bot_session_registry().register(
        conversation_id,
        BotSessionIdentity::coordinator(bot_id.clone(), home_path),
    );
    global_bot_session_tokens().register_conversation(
        conversation_id,
        BotMcpCallerClaims::coordinator(bot_id).with_origin(origin),
    );
}

/// Registers an active Bot Worker conversation for MCP relay isolation and
/// least-privilege `/mcp` claim resolution.
#[allow(dead_code)]
pub fn register_bot_worker_session(
    conversation_id: Uuid,
    bot_id: impl Into<String>,
    worker_run_id: impl Into<String>,
    connector_grants: Vec<String>,
    home_path: Option<PathBuf>,
) {
    let bot_id = bot_id.into();
    let worker_run_id = worker_run_id.into();
    global_bot_session_registry().register(
        conversation_id,
        BotSessionIdentity::worker(
            bot_id.clone(),
            worker_run_id.clone(),
            connector_grants.clone(),
            home_path,
        ),
    );
    global_bot_session_tokens().register_conversation(
        conversation_id,
        BotMcpCallerClaims::worker(bot_id, worker_run_id, connector_grants),
    );
}

/// Removes a closed Bot session from both the session identity and `/mcp` claim registries.
#[allow(dead_code)]
pub fn unregister_bot_session(conversation_id: Uuid) {
    global_bot_session_registry().unregister(conversation_id);
    global_bot_session_tokens().revoke_conversation(conversation_id);
}

/// Returns the process-wide late-bound [`BotPreambleDepsHost`] used by the Bot v2
/// Coordinator `before_turn` hook.
pub fn global_bot_preamble_deps_host() -> BotPreambleDepsHost {
    GLOBAL_BOT_PREAMBLE_DEPS
        .get_or_init(BotPreambleDepsHost::default)
        .clone()
}

/// Attaches [`BotPreambleDeps`] so the Bot v2 Coordinator `before_turn` hook emits
/// `<dimo_bot_v2_preamble>` on Turn 1 and `<bot_context_delta>` on Turn 2+ when changed.
#[allow(dead_code)]
pub async fn attach_bot_v2_preamble_deps(deps: Arc<BotPreambleDeps>) {
    global_bot_preamble_deps_host().attach(deps).await;
}

/// Executes an async session-launch future with `identity` bound as the active
/// Bot session scope so `DelegationInjector::remote_servers()` and
/// `DelegationInjector::forwarded_stdio_servers()` never leak global MCP servers.
#[allow(dead_code)]
pub async fn with_bot_session_mcp_scope<F, T>(identity: BotSessionIdentity, fut: F) -> T
where
    F: Future<Output = T>,
{
    ACTIVE_BOT_SESSION_SCOPE.scope(identity, fut).await
}

/// Synchronous companion to [`with_bot_session_mcp_scope`].
#[allow(dead_code)]
pub fn with_bot_session_mcp_scope_sync<F, T>(identity: BotSessionIdentity, f: F) -> T
where
    F: FnOnce() -> T,
{
    struct SyncScopeReset(Option<BotSessionIdentity>);
    impl Drop for SyncScopeReset {
        fn drop(&mut self) {
            ACTIVE_BOT_SESSION_SYNC_SCOPE.with(|cell| {
                *cell.borrow_mut() = self.0.take();
            });
        }
    }
    let previous = ACTIVE_BOT_SESSION_SYNC_SCOPE.with(|cell| cell.borrow_mut().replace(identity));
    let _reset = SyncScopeReset(previous);
    f()
}

fn active_bot_session_scope() -> Option<BotSessionIdentity> {
    if let Ok(identity) = ACTIVE_BOT_SESSION_SCOPE.try_with(Clone::clone) {
        return Some(identity);
    }
    ACTIVE_BOT_SESSION_SYNC_SCOPE.with(|cell| cell.borrow().clone())
}

pub(crate) struct HeadlessDelegationRuntime {
    tasks: Vec<JoinHandle<()>>,
    _reactors: delegation::orchestration::DelegationReactors,
    service: Arc<DelegationService>,
}

impl HeadlessDelegationRuntime {
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn start(
        runtime: Arc<AgentRuntime>,
        pool: SqlitePool,
        conversation_context: ConversationContext,
        official_mcp: Arc<OfficialMcpRuntime>,
        events: Arc<crate::HostEventBus>,
        command_host: crate::ProductMcpCommandHost,
        data_dir: PathBuf,
        session_plugin_mcp: Arc<crate::host::plugin_session_mcp::PluginSessionMcp>,
    ) -> (Self, Arc<InMemoryCompanionFeatures>, Arc<DelegationBroker>) {
        let map = Arc::new(Mutex::new(HashMap::new()));
        let broker = Arc::new(DelegationBroker::new(
            Arc::new(RuntimeSpawner {
                runtime: runtime.clone(),
                pool: pool.clone(),
                context: conversation_context.clone(),
                map: map.clone(),
            }),
            Arc::new(DbDepthLookup { pool: pool.clone() }),
            Arc::new(DbChildStatusLookup { pool: pool.clone() }),
            Arc::new(NoopMetaWriter),
            Arc::new(RuntimeEventEmitter {
                runtime: runtime.clone(),
            }),
            DelegationConfig::default(),
        ));
        let tokens = Arc::new(TokenRegistry::new());
        {
            let official_mcp = official_mcp.clone();
            tokens.set_product_gate(move |product| match product {
                "delegation" => official_mcp.allow_delegation_mcp(),
                "session" => official_mcp.allow_session_mcp(),
                "workflow" | "pulse" | "superagent" | "bot-coordinator" | "bot-worker" => true,
                _ => false,
            });
        }
        let features = Arc::new(InMemoryCompanionFeatures::new());
        let socket_path = process_socket_path();
        let bot_sessions =
            BotSessionLookup::pool_with_registry(pool.clone(), global_bot_session_registry());
        let injector = DimoDelegationInjector::new(
            tokens.clone(),
            socket_path.clone(),
            official_mcp.clone(),
            utils::host_bin::locate_runnable_host_family_binary,
            DimoDelegationInjector::space_session_lookup(pool.clone()),
        )
        .with_bot_sessions(bot_sessions.clone())
        .with_bot_relay(global_bot_relay_config())
        .with_bot_session_claims(global_bot_session_tokens())
        .with_session_plugin_mcp(Some(session_plugin_mcp));
        runtime.install_delegation_injector(Arc::new(injector));
        let runtime_features = Arc::new(
            delegation::HostCompanionFeatures::new(
                features.clone(),
                pool.clone(),
                runtime.clone(),
                ScopedConversationControl::new(conversation_context.clone()),
            )
            .with_secret_vault(broker.secret_vault()),
        );
        runtime_features.set_collaboration_limits({
            let broker = broker.clone();
            move || {
                let config = broker.config_snapshot();
                delegation::CollaborationLimits {
                    since_days: config.conversation_list_default_days as i64,
                    delay_cap_hours: config.delay_max_hours as i64,
                    depth_limit: config.depth_limit,
                    max_active_children: config.max_active_children,
                }
            }
        });
        runtime_features.set_space_changed_listener({
            let events = events.clone();
            move |event| {
                events.emit(
                    crate::host::events::COLLABORATION_SPACE_CHANGED_EVENT,
                    event,
                );
            }
        });

        // Build unified SQLite Single-Authority OrchestrationService & reactors.
        let preparations = delegation::orchestration::ActivePreparations::default();
        let pending_permissions = delegation::orchestration::PendingPermissionStore::default();
        let orchestration_config = delegation::orchestration::OrchestrationConfig::default();
        let max_result_bytes = orchestration_config.max_result_bytes;
        let orchestration = Arc::new(delegation::orchestration::OrchestrationService::new(
            conversation_context.clone(),
            runtime.clone(),
            preparations.clone(),
            pending_permissions.clone(),
            features.clone(),
            orchestration_config,
        ));
        let remote_forwarder: delegation::SharedRemoteForwarder = Arc::new(
            crate::remote_mcp_forwarder::PairedHostMcpForwarder::new(data_dir.clone()),
        );
        orchestration.set_remote_forwarder(remote_forwarder.clone());
        if let Ok(mut slot) = ACTIVE_ORCHESTRATION.write() {
            *slot = Some(orchestration.clone());
        }
        rebind_process_before_turn_hook_target(RebindableBeforeTurnTarget {
            pool: pool.clone(),
            official_mcp: official_mcp.clone(),
            bot_sessions: bot_sessions.clone(),
            preamble_deps: global_bot_preamble_deps_host(),
        });
        let reactors = delegation::orchestration::spawn_orchestration_reactors(
            conversation_context.clone(),
            runtime.clone(),
            preparations.clone(),
            pending_permissions,
            max_result_bytes,
        );
        let reconciler_task = tokio::spawn(
            delegation::orchestration::run_startup_reconciler_with_remote(
                conversation_context,
                Some(runtime.clone()),
                Some(preparations),
                Some(remote_forwarder),
                max_result_bytes,
            ),
        );

        let listener = Arc::new(DelegationListener::new_with_features(
            broker.clone(),
            tokens.clone(),
            Arc::new(RuntimeParentLookup {
                runtime: runtime.clone(),
            }),
            runtime_features,
        ));
        let listen_path = socket_path.clone();
        // Register the product MCP gateway state in-process without binding an
        // extra standalone loopback port; requests route through the single main
        // server port under `/api/v1/product-mcp` once bound, where
        // `persist_runtime_endpoint` writes `<data_dir>/runtime-endpoint.json`.
        crate::register_product_mcp_gateway(
            listener.clone(),
            tokens.clone(),
            official_mcp.clone(),
            Arc::new(RuntimeConversationLookup {
                runtime: runtime.clone(),
                pool: pool.clone(),
            }),
            command_host,
            Some(orchestration),
            broker.secret_vault(),
        );
        let service = DelegationService::new(listener.clone(), listen_path);
        DelegationService::install(service.clone());
        let start_service = service.clone();
        let listener_task = tokio::spawn(async move {
            if let Err(error) = start_service.start().await {
                tracing::warn!(%error, "headless delegation listener failed to start");
            }
            std::future::pending::<()>().await;
        });
        let resolver_task = spawn_resolver(broker.clone(), runtime.clone(), map);
        let teardown_task =
            spawn_parent_teardown(broker.clone(), tokens.clone(), features.clone(), runtime);

        (
            Self {
                tasks: vec![listener_task, resolver_task, teardown_task, reconciler_task],
                _reactors: reactors,
                service,
            },
            features,
            broker,
        )
    }
}

impl Drop for HeadlessDelegationRuntime {
    fn drop(&mut self) {
        self.service.abort();
        for task in &self.tasks {
            task.abort();
        }
    }
}

struct RuntimeConversationLookup {
    runtime: Arc<AgentRuntime>,
    pool: SqlitePool,
}

#[async_trait]
impl crate::ProductMcpSessionLookup for RuntimeConversationLookup {
    async fn resolve(&self, conversation_id: Uuid) -> Option<(String, PathBuf)> {
        let snapshot = self.runtime.snapshot().await;
        if let Some(session) = snapshot
            .sessions
            .iter()
            .find(|session| session.id.0 == conversation_id)
            && let Some(connection) = snapshot
                .connections
                .iter()
                .find(|connection| connection.id == session.connection_id)
        {
            return Some((
                connection.id.0.to_string(),
                PathBuf::from(&connection.working_dir),
            ));
        }

        // Fall back to SQLite when the parent is temporarily disconnected or
        // absent from the live AgentRuntime snapshot so delegation never falls
        // back to the server process's `.` directory.
        resolve_conversation_working_dir_from_db(&self.pool, conversation_id)
            .await
            .map(|working_dir| (String::new(), working_dir))
    }

    async fn is_space_session(&self, conversation_id: Uuid) -> bool {
        conversations::collaboration::conversation_is_space_session(&self.pool, conversation_id)
            .await
            .unwrap_or(false)
    }
}

async fn resolve_conversation_working_dir_from_db(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Option<PathBuf> {
    if let Ok(Some(binding)) =
        db::models::conversation::ConversationAgentBindingRecord::active_for_conversation(
            pool,
            conversation_id,
        )
        .await
    {
        let trimmed = binding.working_dir.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }

    let session = db::models::session::Session::find_by_id(pool, conversation_id)
        .await
        .ok()??;
    if session.workspace_id.is_nil() {
        return None;
    }
    let workspace = db::models::workspace::Workspace::find_by_id(pool, session.workspace_id)
        .await
        .ok()??;
    if let Some(container_ref) = workspace
        .container_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let base = PathBuf::from(container_ref);
        if let Some(sub) = workspace
            .agent_working_dir
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let candidate = base.join(sub);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
        return Some(base);
    }
    let repos =
        db::models::workspace_repo::WorkspaceRepo::find_repos_for_workspace(pool, workspace.id)
            .await
            .ok()?;
    repos.into_iter().next().map(|repo| repo.path)
}

struct RuntimeSpawner {
    runtime: Arc<AgentRuntime>,
    pool: SqlitePool,
    context: ConversationContext,
    map: ResolverMap,
}

#[async_trait]
impl ConnectionSpawner for RuntimeSpawner {
    async fn spawn(
        &self,
        parent_connection_id: &str,
        _agent_type: AgentId,
        working_dir: Option<String>,
        child_session_id: Uuid,
    ) -> Result<String, SpawnerError> {
        let parent_id = parse_connection(parent_connection_id)
            .ok_or_else(|| SpawnerError::Spawn("invalid parent connection".to_string()))?;
        let snapshot = self.runtime.snapshot().await;
        if !snapshot
            .connections
            .iter()
            .any(|connection| connection.id == parent_id)
        {
            return Err(SpawnerError::Spawn(
                "parent connection not found".to_string(),
            ));
        }
        let service = ConversationSessionService::new(self.context.clone());
        service
            .ensure_session_controls_with_working_dir(
                child_session_id,
                working_dir.map(PathBuf::from),
            )
            .await
            .map_err(|error| SpawnerError::Spawn(error.to_string()))?;
        self.runtime
            .live_connection_id(AgentSessionId::from(child_session_id))
            .await
            .map(|id| id.to_string())
            .ok_or_else(|| SpawnerError::Spawn("child ACP session is not bound".to_string()))
    }

    async fn create_child_conversation(
        &self,
        child_session_id: Uuid,
        task: &str,
        link: &DelegationLink,
    ) -> Result<Uuid, SpawnerError> {
        let child_id = child_session_id;
        create_delegated_conversation(
            &self.pool,
            CreateDelegatedConversation {
                id: child_id,
                parent_conversation_id: link.parent_session_id,
                parent_tool_call_id: link.parent_tool_use_id.clone(),
                delegation_id: link.delegation_call_id.clone(),
                agent_id: link.agent_type.clone(),
                prompt: task.to_string(),
                policy: serde_json::to_value(&link.policy)
                    .map_err(|error| SpawnerError::SendPrompt(error.to_string()))?,
            },
        )
        .await
        .map_err(|error| SpawnerError::SendPrompt(error.to_string()))?;
        Ok(child_id)
    }

    async fn send_prompt_linked(
        &self,
        child_connection_id: &str,
        child_session_id: Uuid,
        task: String,
        link: DelegationLink,
    ) -> Result<Uuid, SpawnerError> {
        let child_id = child_session_id;
        let config_overrides = link
            .preferred_config_values
            .into_iter()
            .map(|(key, value)| AgentSessionConfigOverride { key, value })
            .collect();
        self.map.lock().await.insert(
            child_id,
            ResolverEntry {
                call_id: link.delegation_call_id.clone(),
                agent_type: link.agent_type.clone(),
                connection_id: child_connection_id.to_string(),
            },
        );
        let service = ConversationSessionService::new(self.context.clone());
        if let Err(error) = service
            .start_delegated_turn(child_id, task, link.preferred_mode_id, config_overrides)
            .await
        {
            self.map.lock().await.remove(&child_id);
            return Err(SpawnerError::SendPromptAfterLink {
                child_session_id: child_id,
                message: error.to_string(),
            });
        }
        Ok(child_id)
    }

    async fn cancel(&self, child_connection_id: &str) -> Result<(), SpawnerError> {
        let connection_id = parse_connection(child_connection_id)
            .ok_or_else(|| SpawnerError::Other("invalid child connection".to_string()))?;
        let snapshot = self.runtime.snapshot().await;
        if let Some(session) = snapshot
            .sessions
            .iter()
            .find(|session| session.connection_id == connection_id)
        {
            let service = ConversationSessionService::new(self.context.clone());
            let _ = service
                .cancel_turn(session.id.0, Some("canceled by MCP client".to_string()))
                .await;
        }
        Ok(())
    }

    async fn release_child(&self, child_session_id: Uuid) -> Result<(), SpawnerError> {
        self.map.lock().await.remove(&child_session_id);
        Ok(())
    }

    async fn disconnect(&self, child_connection_id: &str) -> Result<(), SpawnerError> {
        let connection_id = parse_connection(child_connection_id)
            .ok_or_else(|| SpawnerError::Other("invalid child connection".to_string()))?;
        let _ = self.runtime.disconnect(connection_id).await;
        Ok(())
    }
}

struct DbDepthLookup {
    pool: SqlitePool,
}

#[async_trait]
impl DepthLookup for DbDepthLookup {
    async fn parent_session_id(&self, id: Uuid) -> Result<Option<Uuid>, DelegationError> {
        Session::find_by_id(&self.pool, id)
            .await
            .map(|session| session.and_then(|session| session.parent_session_id))
            .map_err(|error| DelegationError::SubagentRuntimeError(error.to_string()))
    }

    async fn active_durable_children(&self, session_id: Uuid) -> Result<u32, DelegationError> {
        conversations::collaboration::active_collaboration_children(&self.pool, session_id)
            .await
            .map_err(|error| DelegationError::SubagentRuntimeError(error.to_string()))
    }
}

struct DbChildStatusLookup {
    pool: SqlitePool,
}

#[async_trait]
impl ChildStatusLookup for DbChildStatusLookup {
    async fn status_by_call_id(&self, call_id: &str) -> Option<ChildStatusRecord> {
        let session = Session::find_by_delegation_call_id(&self.pool, call_id)
            .await
            .ok()??;
        let status = sqlx::query_scalar::<_, String>(
            r#"SELECT event_kind FROM conversation_events
               WHERE conversation_id = ? AND event_kind IN
                 ('turn_completed','turn_failed','turn_cancelled','turn_interrupted')
               ORDER BY sequence DESC LIMIT 1"#,
        )
        .bind(session.id)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten()
        .map(|kind| match kind.as_str() {
            "turn_completed" => TaskStatus::Completed,
            "turn_cancelled" => TaskStatus::Canceled,
            "turn_failed" | "turn_interrupted" => TaskStatus::Failed,
            _ => TaskStatus::Running,
        })
        .unwrap_or(TaskStatus::Running);
        Some(ChildStatusRecord {
            child_session_id: session.id,
            parent_conversation_id: session.parent_session_id,
            status,
            agent_type: session.agent_id,
        })
    }
}

struct RuntimeParentLookup {
    runtime: Arc<AgentRuntime>,
}

#[async_trait]
impl ParentSessionLookup for RuntimeParentLookup {
    async fn contains_session(&self, parent_connection_id: &str, conversation_id: Uuid) -> bool {
        let Some(connection_id) = parse_connection(parent_connection_id) else {
            return false;
        };
        self.runtime
            .snapshot()
            .await
            .sessions
            .iter()
            .any(|session| {
                session.connection_id == connection_id && session.id.0 == conversation_id
            })
    }
}

struct RuntimeEventEmitter {
    runtime: Arc<AgentRuntime>,
}

#[async_trait]
impl DelegationEventEmitter for RuntimeEventEmitter {
    async fn emit_started(&self, event: DelegationStartedEvent) {
        let Some(connection_id) = parse_connection(&event.parent_connection_id) else {
            return;
        };
        self.runtime
            .emit_external(
                connection_id,
                Some(AgentSessionId::from(event.parent_conversation_id)),
                AgentEvent::DelegationStarted {
                    delegation_id: event.delegation_id,
                    parent_tool_use_id: event.parent_tool_use_id,
                    child_session_id: event.child_session_id,
                    agent_id: event.agent_type,
                    task_preview: event.task_preview,
                },
            )
            .await;
    }

    async fn emit_completed(&self, event: DelegationCompletedEvent) {
        let Some(connection_id) = parse_connection(&event.parent_connection_id) else {
            return;
        };
        let result = match event.outcome {
            DelegationOutcome::Ok(success) => DelegationResultSummary::Ok {
                duration_ms: Some(success.duration_ms),
                text_preview: Some(success.text.clone()),
            },
            DelegationOutcome::Err { code, .. } => {
                DelegationResultSummary::Err { error_code: code }
            }
        };
        self.runtime
            .emit_external(
                connection_id,
                Some(AgentSessionId::from(event.parent_conversation_id)),
                AgentEvent::DelegationCompleted {
                    delegation_id: event.delegation_id,
                    parent_tool_use_id: event.parent_tool_use_id,
                    child_session_id: event.child_session_id,
                    agent_id: event.agent_type,
                    result,
                },
            )
            .await;
    }
}

struct NoopMetaWriter;

#[async_trait]
impl DelegationMetaWriter for NoopMetaWriter {
    async fn write_meta(
        &self,
        _parent_connection_id: &str,
        _parent_tool_use_id: &str,
        _meta: serde_json::Value,
    ) {
    }
}

#[derive(Clone)]
pub enum SpaceSessionLookup {
    Sync(Arc<dyn Fn(Uuid) -> bool + Send + Sync>),
    Pool(SqlitePool),
}

impl SpaceSessionLookup {
    pub fn sync<F>(lookup: F) -> Self
    where
        F: Fn(Uuid) -> bool + Send + Sync + 'static,
    {
        Self::Sync(Arc::new(lookup))
    }

    pub async fn is_space_session(&self, conversation_id: Uuid) -> bool {
        match self {
            Self::Sync(lookup) => lookup(conversation_id),
            Self::Pool(pool) => {
                conversations::collaboration::conversation_is_space_session(pool, conversation_id)
                    .await
                    .unwrap_or(false)
            }
        }
    }

    pub async fn delegation_depth(&self, conversation_id: Uuid) -> u32 {
        match self {
            Self::Sync(_) => 0,
            Self::Pool(pool) => compute_conversation_delegation_depth(pool, conversation_id).await,
        }
    }

    fn is_space_session_sync(&self, conversation_id: Uuid) -> bool {
        match self {
            Self::Sync(lookup) => lookup(conversation_id),
            Self::Pool(_) => false,
        }
    }
}

/// Role of an authenticated Bot v2 session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotSessionRole {
    Coordinator,
    Worker {
        worker_run_id: String,
        connector_grants: Vec<String>,
    },
}

/// Identity metadata for a Bot v2 Coordinator or Bot Worker session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotSessionIdentity {
    pub bot_id: String,
    pub role: BotSessionRole,
    pub home_path: Option<PathBuf>,
}

impl BotSessionIdentity {
    pub fn coordinator(bot_id: impl Into<String>, home_path: Option<PathBuf>) -> Self {
        Self {
            bot_id: bot_id.into(),
            role: BotSessionRole::Coordinator,
            home_path,
        }
    }

    pub fn worker(
        bot_id: impl Into<String>,
        worker_run_id: impl Into<String>,
        connector_grants: Vec<String>,
        home_path: Option<PathBuf>,
    ) -> Self {
        Self {
            bot_id: bot_id.into(),
            role: BotSessionRole::Worker {
                worker_run_id: worker_run_id.into(),
                connector_grants,
            },
            home_path,
        }
    }

    pub fn is_worker(&self) -> bool {
        matches!(self.role, BotSessionRole::Worker { .. })
    }
}

/// Thread-safe in-memory registry mapping active Bot conversation IDs to [`BotSessionIdentity`].
#[derive(Debug, Default)]
pub struct BotSessionRegistry {
    by_conversation: std::sync::RwLock<HashMap<Uuid, BotSessionIdentity>>,
}

impl BotSessionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, conversation_id: Uuid, identity: BotSessionIdentity) {
        if let Ok(mut guard) = self.by_conversation.write() {
            guard.insert(conversation_id, identity);
        }
    }

    pub fn get(&self, conversation_id: Uuid) -> Option<BotSessionIdentity> {
        self.by_conversation
            .read()
            .ok()?
            .get(&conversation_id)
            .cloned()
    }

    pub fn unregister(&self, conversation_id: Uuid) {
        if let Ok(mut guard) = self.by_conversation.write() {
            guard.remove(&conversation_id);
        }
    }
}

/// Sync lookup function resolving a Bot v2 session identity from `(conversation_id, working_root)`.
pub type BotSessionLookupFn = Arc<dyn Fn(Uuid, &Path) -> Option<BotSessionIdentity> + Send + Sync>;

/// Resolves whether a session belongs to a Bot v2 Coordinator or Bot Worker.
#[derive(Clone)]
pub enum BotSessionLookup {
    None,
    Sync(BotSessionLookupFn),
    Pool {
        pool: SqlitePool,
        registry: Arc<BotSessionRegistry>,
    },
}

impl BotSessionLookup {
    pub fn sync<F>(lookup: F) -> Self
    where
        F: Fn(Uuid, &Path) -> Option<BotSessionIdentity> + Send + Sync + 'static,
    {
        Self::Sync(Arc::new(lookup))
    }

    pub fn pool(pool: SqlitePool) -> Self {
        Self::Pool {
            pool,
            registry: Arc::new(BotSessionRegistry::new()),
        }
    }

    pub fn pool_with_registry(pool: SqlitePool, registry: Arc<BotSessionRegistry>) -> Self {
        Self::Pool { pool, registry }
    }

    pub async fn resolve(
        &self,
        conversation_id: Uuid,
        working_root: &Path,
    ) -> Option<BotSessionIdentity> {
        if let Some(scoped) = active_bot_session_scope() {
            return Some(scoped);
        }
        match self {
            Self::None => None,
            Self::Sync(lookup) => lookup(conversation_id, working_root),
            Self::Pool { pool, registry } => {
                if let Some(found) = registry.get(conversation_id) {
                    return Some(found);
                }
                if let Ok(Some(run)) =
                    BotWorkerRunDb::get_by_conversation_id(pool, &conversation_id.to_string()).await
                {
                    let home_path = BotDb::get_by_id(pool, &run.bot_id)
                        .await
                        .ok()
                        .flatten()
                        .map(|bot| PathBuf::from(bot.home_path));
                    let connector_grants = bots::items::load_worker_connector_grants(pool, &run.id)
                        .await
                        .unwrap_or_default();
                    return Some(BotSessionIdentity::worker(
                        run.bot_id,
                        run.id,
                        connector_grants,
                        home_path,
                    ));
                }
                if !working_root.as_os_str().is_empty()
                    && let Ok(bots) = BotDb::list(pool, None).await
                {
                    let normalized_root = normalize_path_for_compare(working_root);
                    for bot in bots {
                        let bot_home = PathBuf::from(&bot.home_path);
                        if normalize_path_for_compare(&bot_home) == normalized_root {
                            return Some(BotSessionIdentity::coordinator(bot.id, Some(bot_home)));
                        }
                    }
                }
                None
            }
        }
    }

    pub fn resolve_sync(
        &self,
        conversation_id: Uuid,
        working_root: &Path,
    ) -> Option<BotSessionIdentity> {
        if let Some(scoped) = active_bot_session_scope() {
            return Some(scoped);
        }
        match self {
            Self::None => None,
            Self::Sync(lookup) => lookup(conversation_id, working_root),
            Self::Pool { registry, .. } => registry.get(conversation_id),
        }
    }
}

fn normalize_path_for_compare(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

type BotRelayBinding = (String, Arc<BotRelayTokenRegistry>);

/// Late-bound Loopback MCP Relay configuration used to inject `/mcp/bot/<bot_id>`
/// with an ephemeral per-session Bearer token for Bot Coordinator & Bot Worker sessions.
#[derive(Clone, Default)]
pub struct BotRelayInjectionConfig {
    inner: Arc<std::sync::RwLock<Option<BotRelayBinding>>>,
}

impl BotRelayInjectionConfig {
    pub fn new(base_url: impl Into<String>, tokens: Arc<BotRelayTokenRegistry>) -> Self {
        let cfg = Self::default();
        cfg.attach(base_url, tokens);
        cfg
    }

    pub fn attach(&self, base_url: impl Into<String>, tokens: Arc<BotRelayTokenRegistry>) {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        if let Ok(mut guard) = self.inner.write() {
            *guard = Some((base_url, tokens));
        }
    }

    pub fn base_url(&self) -> Option<String> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|(url, _)| url.clone()))
    }

    pub fn tokens(&self) -> Option<Arc<BotRelayTokenRegistry>> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|(_, tokens)| tokens.clone()))
    }

    /// Mints an ephemeral per-session Bearer token from [`BotRelayTokenRegistry`] and
    /// returns the single dedicated `/mcp/bot/<bot_id>` HTTP MCP server descriptor.
    pub fn issue_relay_server(
        &self,
        identity: &BotSessionIdentity,
    ) -> Option<InjectedRemoteMcpServer> {
        let (base_url, tokens) = self.inner.read().ok()?.clone()?;
        let bearer = match &identity.role {
            BotSessionRole::Coordinator => tokens.issue_coordinator_token(&identity.bot_id),
            BotSessionRole::Worker {
                worker_run_id,
                connector_grants,
            } => {
                tokens.issue_worker_token(&identity.bot_id, worker_run_id, connector_grants.clone())
            }
        };
        Some(InjectedRemoteMcpServer {
            name: format!("dimo_bot_relay_{}", identity.bot_id),
            transport: InjectedRemoteMcpTransport::Http,
            url: format!("{base_url}/mcp/bot/{}", identity.bot_id),
            headers: vec![("Authorization".to_string(), format!("Bearer {bearer}"))],
        })
    }
}


mod injector;
mod preamble;

pub use injector::*;
pub use preamble::*;

#[cfg(test)]
mod official_mcp_tests;
