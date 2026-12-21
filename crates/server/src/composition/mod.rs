use std::{
    collections::HashMap,
    fs::File,
    future::Future,
    net::SocketAddr,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use agents::{AgentRuntime, runtime_event_channel};
use application::SqliteConversationRepository;
use automation::{
    AutomationEngine, EngineError, FileOwnerLock, StartupReconciler, StartupRecoveryReport,
    SystemClock,
};
use conversations::{
    ConversationContext, DefaultConversationHost, start_agent_event_persistence_with_observer,
};
use deployment::{Deployment, DeploymentError};
use local_deployment::LocalDeployment;
use plugins::{PluginControlPlane, PluginPreviewHost, SqlitePluginRegistry};
use sqlx::SqlitePool;
use tokio::{
    sync::{Mutex, Notify},
    task::JoinHandle,
};

use crate::{
    PreviewProxyRegistry, ServerConfig, ServerRuntime, ServerToken, SqliteTokenHashStore,
    automation_runtime::HeadlessAutomationRuntime, automation_store::SqliteAutomationStore,
    delegation_runtime::HeadlessDelegationRuntime,
};

#[derive(Clone, Debug)]
pub struct ReadyServerInfo {
    pub listen_addr: SocketAddr,
    pub tls_fingerprint: String,
    pub incarnation: String,
    pub dual_mode: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ServerBootstrapError {
    #[error(transparent)]
    Deployment(#[from] DeploymentError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Automation(#[from] EngineError),
    #[error("plugin bootstrap failed: {0}")]
    Plugin(String),
    #[error("conversation recovery failed: {0}")]
    Conversation(String),
    #[error("host identity failed: {0}")]
    HostIdentity(String),
    #[error("desktop runtime failed: {0}")]
    Desktop(String),
}

pub struct ServerBootstrapConfig {
    pub data_dir: PathBuf,
    pub server: ServerConfig,
    pub token: Option<ServerToken>,
    pub allow_loopback_outbox_for_tests: bool,
    pub desktop_mode: bool,
    pub desktop_token: Option<ServerToken>,
    pub resources_dir: Option<PathBuf>,
    pub shutdown_notify: Option<Arc<Notify>>,
    pub autostart_web_service: bool,
    pub(crate) bot_worker_adapter_override: Option<Arc<dyn bots::items::WorkerExecutionAdapter>>,
}

impl ServerBootstrapConfig {
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        Self {
            data_dir: data_dir.as_ref().to_path_buf(),
            server: ServerConfig::default(),
            token: None,
            allow_loopback_outbox_for_tests: false,
            desktop_mode: false,
            desktop_token: None,
            resources_dir: None,
            shutdown_notify: None,
            autostart_web_service: true,
            bot_worker_adapter_override: None,
        }
    }

    pub fn with_token(mut self, token: ServerToken) -> Self {
        self.token = Some(token);
        self
    }

    pub fn with_desktop_mode(mut self, enabled: bool) -> Self {
        self.desktop_mode = enabled;
        self
    }

    pub fn with_desktop_token(mut self, token: ServerToken) -> Self {
        self.desktop_token = Some(token);
        self
    }

    pub fn with_autostart_web_service(mut self, autostart: bool) -> Self {
        self.autostart_web_service = autostart;
        self
    }

    #[doc(hidden)]
    pub fn with_allow_loopback_outbox_for_tests(mut self, allow: bool) -> Self {
        self.allow_loopback_outbox_for_tests = allow;
        self
    }

    #[doc(hidden)]
    pub fn with_bot_worker_adapter_for_tests(
        mut self,
        adapter: Arc<dyn bots::items::WorkerExecutionAdapter>,
    ) -> Self {
        self.bot_worker_adapter_override = Some(adapter);
        self
    }
}

pub struct HeadlessServer {
    db: db::DBService,
    pool: SqlitePool,
    data_dir: PathBuf,
    runtime: ServerRuntime<SqliteConversationRepository>,
    bots: crate::bot_runtime::BotRuntime,
    pty: local_deployment::pty::PtyService,
    issued_token: Option<ServerToken>,
    _agent_runtime: Arc<AgentRuntime>,
    plugin_control_plane: Arc<PluginControlPlane>,
    capability_broker: Arc<plugins::HostCapabilityBroker>,
    automation_runtime: HeadlessAutomationRuntime,
    automation_owner: Option<AutomationEngine<File>>,
    automation_recovery: Option<StartupRecoveryReport>,
    agent_event_task: Option<JoinHandle<()>>,
    catalog_event_task: Option<JoinHandle<()>>,
    bot_event_bridge_task: Option<JoinHandle<()>>,
    bot_worker_bridge_task: Option<JoinHandle<()>>,
    terminal_task: Option<JoinHandle<()>>,
    idle_recycle_task: Option<JoinHandle<()>>,
    local_discovery_task: Option<JoinHandle<()>>,
    _delegation_runtime: HeadlessDelegationRuntime,
    workflow_dispatch_task: Option<JoinHandle<()>>,
    startup_recovery_task: Option<JoinHandle<()>>,
    plugin_startup_task: Option<JoinHandle<()>>,
    backfill_task: Option<JoinHandle<()>>,
    _durable_commit_wake: services::services::events::DurableCommitWakeGuard,
    host_background_tasks: Vec<JoinHandle<()>>,
    developer_link_slot: Arc<Mutex<Option<JoinHandle<()>>>>,
    web_service_autostart_task: Option<JoinHandle<()>>,
    settings_watcher: Option<crate::desktop::settings_watcher::SettingsWatcherHandle>,
    plugin_dev_server: Option<crate::desktop::plugin_dev_server::PluginDevServerHandle>,
    #[cfg(test)]
    domains: Arc<crate::ServerApplicationDomains>,
    desktop_mode: bool,
    shutdown_notify: Arc<Notify>,
}

impl HeadlessServer {
    pub async fn bootstrap(config: ServerBootstrapConfig) -> Result<Self, ServerBootstrapError> {
        Box::pin(Self::bootstrap_inner(config)).await
    }

    async fn bootstrap_inner(
        mut config: ServerBootstrapConfig,
    ) -> Result<Self, ServerBootstrapError> {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        if config.desktop_mode {
            config.server = config.server.with_desktop_mode(true);
        }
        if let Err(error) =
            crate::desktop::backup::apply_pending_backup_restore_async(config.data_dir.clone())
                .await
        {
            tracing::warn!(
                %error,
                "could not apply pending backup restore before opening database"
            );
        }
        // After the restore, which may replace settings.json.
        utils::ui_locale::refresh_from_settings(&utils::assets::settings_path());
        if config.server.host_id.trim().is_empty() {
            config.server.host_id = utils::assets::load_or_create_host_id(&config.data_dir)
                .map_err(|error| ServerBootstrapError::HostIdentity(error.to_string()))?;
        }
        if config.server.reachability.is_empty() {
            let allow_lan = utils::net::listen_allows_lan(config.server.listen_addr);
            config.server.reachability =
                utils::net::advertised_http_origins(config.server.listen_addr.port(), allow_lan)
                    .into_iter()
                    .filter(|origin| {
                        !remote_protocol::is_loopback_origin(origin)
                            && !remote_protocol::is_public_plaintext_http_origin(origin)
                    })
                    .map(remote_protocol::ReachabilityOrigin::lan)
                    .collect();
        }
        let deployment = Arc::new(LocalDeployment::new_at(&config.data_dir).await?);
        let pool = deployment.db().pool.clone();
        if let Err(error) = crate::reconcile_migrated_data_dir_paths(&pool, &config.data_dir).await
        {
            tracing::warn!(%error, "could not reconcile migrated data directory paths");
        }
        let provisioned = SqliteTokenHashStore::new(pool.clone())
            .provision(config.token)
            .await?;
        let (agent_event_sink, agent_events) = runtime_event_channel();
        let agent_runtime = Arc::new(AgentRuntime::new(agent_event_sink));
        let plugin_control_plane = Arc::new(PluginControlPlane::new(Arc::new(
            SqlitePluginRegistry::new(pool.clone()),
        )));
        plugin_control_plane.watch_worker_crashes();
        let application_deployment: Arc<dyn Deployment> = deployment.clone();
        let row_projectors = Arc::new(Mutex::new(HashMap::new()));
        let events = Arc::new(crate::HostEventBus::new());
        events.mark_durable_wake_producer_attached();
        let durable_commit_wake = {
            let events = events.clone();
            deployment.events().attach_durable_commit_wake(Arc::new(move || {
                events.notify_durable_wake(crate::host::events::DurableWakeTarget::All);
            }))
        };
        let allow_primary_checkout_access = Arc::new(std::sync::atomic::AtomicBool::new(
            deployment
                .config()
                .read()
                .await
                .worktree_settings
                .allow_primary_checkout_access,
        ));
        let conversation_context = ConversationContext {
            deployment: application_deployment,
            agent_runtime: agent_runtime.clone(),
            turn_locks: Arc::new(Mutex::new(HashMap::new())),
            runtime_states: Arc::new(Mutex::new(HashMap::new())),
            row_projectors: row_projectors.clone(),
            input_edit_locks: Default::default(),
            host: Arc::new(
                DefaultConversationHost::with_product_mcp_server_names({
                    let gate = plugin_control_plane.official_product_mcp_gate();
                    std::sync::Arc::new(move || gate.product_mcp_names())
                })
                .with_primary_checkout_access_provider({
                    let config = deployment.config().clone();
                    let cached = allow_primary_checkout_access.clone();
                    Arc::new(move || match config.try_read() {
                        Ok(guard) => {
                            let allowed = guard.worktree_settings.allow_primary_checkout_access;
                            cached.store(allowed, std::sync::atomic::Ordering::Relaxed);
                            allowed
                        }
                        Err(_) => cached.load(std::sync::atomic::Ordering::Relaxed),
                    })
                }),
            ),
            event_publisher: Arc::new(crate::chat_notify::ChatDeliveryPublisher::new(Arc::new(
                crate::host::HostRowOpPublisher::new(pool.clone(), row_projectors, events.clone()),
            ))),
        };
        let hot_groups = Arc::new(conversations::HotGroupTracker::default());
        agent_runtime
            .idle_extension()
            .install({
                let pool = pool.clone();
                let hot_groups = hot_groups.clone();
                Arc::new(move || {
                    let pool = pool.clone();
                    let hot_groups = hot_groups.clone();
                    Box::pin(async move { hot_groups.hot_member_sessions(&pool).await })
                        as Pin<Box<dyn Future<Output = _> + Send>>
                })
            })
            .await;
        let agent_event_task = {
            let events = events.clone();
            start_agent_event_persistence_with_observer(
                conversation_context.clone(),
                agent_events,
                move |envelope| {
                    if !matches!(
                        envelope.event,
                        agents::AgentEvent::MessageChunk { .. }
                            | agents::AgentEvent::ThoughtChunk { .. }
                            | agents::AgentEvent::ToolCallUpdate { .. }
                            | agents::AgentEvent::TerminalOutput { .. }
                            | agents::AgentEvent::RawAcpDiagnostic { .. }
                    ) {
                        events.emit("agent-events", envelope);
                    }
                },
            )
        };
        let catalog_event_task = {
            let events = events.clone();
            tokio::spawn(async move {
                let mut rx = conversations::subscribe_capability_catalog_updates();
                loop {
                    match rx.recv().await {
                        Ok(event) => {
                            events.emit("agent-capability-catalog-updated", event);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            })
        };
        let terminal_task = {
            let pool = pool.clone();
            let events = events.clone();
            tokio::spawn(async move {
                use agents::terminal::AgentTerminalLifecycleEvent;
                use db::models::session::Session;
                let mut rx = agents::terminal::agent_terminal_registry().subscribe_lifecycle();
                loop {
                    match rx.recv().await {
                        Ok(AgentTerminalLifecycleEvent::Created(event)) => {
                            let workspace_id = Session::find_by_id(&pool, event.session_id.0)
                                .await
                                .ok()
                                .flatten()
                                .map(|session| session.workspace_id);
                            events.emit(
                                "agent-terminal-events",
                                serde_json::json!({
                                    "Created": {
                                        "source": "acp",
                                        "session_id": event.terminal_id.0,
                                        "agent_session_id": event.session_id.0,
                                        "workspace_id": workspace_id,
                                        "title": format!("ACP {}", event.command.split_whitespace().next().unwrap_or("Terminal")),
                                        "command": event.command,
                                        "agent_label": "Agent",
                                        "cwd": event.cwd.and_then(|cwd| cwd.to_str().map(str::to_string)),
                                    }
                                }),
                            );
                        }
                        Ok(AgentTerminalLifecycleEvent::Exited { terminal_id, .. }) => {
                            events.emit(
                                "agent-terminal-events",
                                serde_json::json!({
                                    "Exited": {
                                        "source": "acp",
                                        "session_id": terminal_id.0,
                                        "workspace_id": null,
                                    }
                                }),
                            );
                        }
                        Ok(AgentTerminalLifecycleEvent::Released { terminal_id }) => {
                            events.emit(
                                "agent-terminal-events",
                                serde_json::json!({
                                    "Released": {
                                        "source": "acp",
                                        "session_id": terminal_id.0,
                                        "workspace_id": null,
                                    }
                                }),
                            );
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            })
        };
        let conversation_service =
            conversations::ConversationSessionService::new(conversation_context.clone());
        let startup_recovery_task = if config.desktop_mode {
            let recovery_pool = pool.clone();
            Some(tokio::spawn(async move {
                if let Err(error) = conversation_service.recover_interrupted_turns().await {
                    tracing::warn!(%error, "deferred interrupted turn recovery failed");
                }
                crate::host::surface::recover_interrupted_agent_operations(&recovery_pool).await;
                if let Err(error) = conversations::ConversationRelationControl::new(recovery_pool)
                    .backfill_legacy_delegations()
                    .await
                {
                    tracing::warn!(%error, "deferred legacy delegation backfill failed");
                }
                if let Err(error) = conversation_service.dispatch_queued_inputs().await {
                    tracing::warn!(%error, "deferred queued input dispatch failed");
                }
            }))
        } else {
            conversation_service
                .recover_interrupted_turns()
                .await
                .map_err(|error| ServerBootstrapError::Conversation(error.to_string()))?;
            crate::host::surface::recover_interrupted_agent_operations(&pool).await;
            conversations::ConversationRelationControl::new(pool.clone())
                .backfill_legacy_delegations()
                .await
                .map_err(|error| ServerBootstrapError::Conversation(error.to_string()))?;
            conversation_service
                .dispatch_queued_inputs()
                .await
                .map_err(|error| ServerBootstrapError::Conversation(error.to_string()))?;
            None
        };
        let space_delivery =
            conversations::ScopedConversationControl::new(conversation_context.clone())
                .delivery_context()
                .with_space_changed({
                    let events = events.clone();
                    move |event| {
                        events.emit(
                            crate::host::events::COLLABORATION_SPACE_CHANGED_EVENT,
                            event,
                        );
                    }
                });
        let mut tracked_tasks: Vec<JoinHandle<()>> = Vec::new();
        tracked_tasks.extend(conversations::spawn_idle_session_sweeper(
            pool.clone(),
            space_delivery.clone(),
        ));
        tracked_tasks.push(conversations::spawn_delayed_input_promoter(
            pool.clone(),
            space_delivery,
        ));

        let preview_host: Arc<dyn PluginPreviewHost> = Arc::new(
            plugins::ExternalProcessPreviewHost::new(plugin_control_plane.clone()),
        );
        let bind_prompts = Arc::new(plugins::ProviderBindPrompts::default());
        let confirm_prompts = Arc::new(plugins::PluginConfirmPrompts::default());
        let user_confirm_host =
            Arc::new(crate::host::plugin_confirm::HostPluginConfirmHost::new(
                events.clone(),
                confirm_prompts.clone(),
                plugin_control_plane.clone(),
            ));
        let provider_preset_host =
            Arc::new(crate::host::provider_bind::HostProviderPresetHost::new(
                pool.clone(),
                events.clone(),
                bind_prompts.clone(),
                plugin_control_plane.clone(),
            ));
        let remote_profile_host = Arc::new(
            crate::host::remote_profiles::FileRemoteProfileHost::load(&config.data_dir),
        );
        let conversation_host = Arc::new(
            crate::HostPluginConversationHost::new(
                pool.clone(),
                config.data_dir.join("scratch").join("plugins"),
            )
            .with_events(events.clone()),
        );
        let collaboration_host = Arc::new(
            crate::host::collaboration::HostCollaborationHost::new(pool.clone(), events.clone())
                .with_agent_runtime(agent_runtime.clone())
                .with_delivery(
                    conversations::ScopedConversationControl::new(conversation_context.clone())
                        .delivery_context(),
                )
                .with_hot_groups(hot_groups.clone())
                .with_session_warmup(Arc::new(conversations::ConversationSessionWarmup::new(
                    conversation_context.clone(),
                ))),
        );
        let desktop_browser_bridge = if config.desktop_mode {
            Some(crate::desktop::browser_bridge::ElectronBrowserBridge::new(
                events.clone(),
            ))
        } else {
            None
        };
        let capability_broker = plugins::HostCapabilityBroker::with_hosts_and_prompts(
            plugin_control_plane.clone(),
            preview_host.clone(),
            provider_preset_host,
            remote_profile_host,
            bind_prompts,
        )
        .with_conversation_host(conversation_host.clone())
        .with_collaboration_host(collaboration_host.clone())
        .with_user_confirm_host(user_confirm_host, confirm_prompts);
        let browser_service = if let Some(ref bridge) = desktop_browser_bridge {
            let service = Arc::new(browser_host::BrowserService::with_data_dir(
                bridge.clone(),
                true,
                Some(config.data_dir.clone()),
            ));
            bridge.attach_service(&service);
            service
        } else {
            Arc::new(browser_host::BrowserService::with_data_dir(
                Arc::new(browser_host::UnavailableNative),
                false,
                Some(config.data_dir.clone()),
            ))
        };
        crate::host::catalog::browser::load_or_migrate_browser_settings(
            &config.data_dir,
            &browser_service,
        );
        crate::product_mcp::attach_product_mcp_browser_service(browser_service.clone()).await;
        let capability_broker = Arc::new(capability_broker);
        let host_call = plugins::PluginHostCall::with_state_dir(
            capability_broker.clone() as Arc<dyn plugins::CapabilityBroker>,
            config.data_dir.join("plugins").join("host-call"),
        );
        if let Err(error) = host_call.clone().bind_loopback().await {
            tracing::warn!(%error, "plugin host.call loopback is unavailable");
        }
        let worker_runtime = Arc::new(plugins::PluginWorkerRuntimeProvider::new(
            config.data_dir.clone(),
        ));
        plugin_control_plane
            .configure_lazy_worker_runtime(
                worker_runtime.clone(),
                config.data_dir.join("plugins").join("dev-candidates"),
                capability_broker.clone(),
            )
            .await;
        // Hydrate live contribution descriptors and the official MCP gate from
        // SQLite immediately (~1ms) so the desktop UI sees installed plugin
        // surfaces at t=0 while heavy plugin refresh/worker recovery runs in
        // the background.
        plugin_control_plane
            .sync_official_product_mcp_gate()
            .await
            .map_err(|error| ServerBootstrapError::Plugin(error.to_string()))?;
        let developer_link_slot = Arc::new(Mutex::new(None));
        let idle_recycle_task = {
            let idle_recycle = plugin_control_plane.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    interval.tick().await;
                    idle_recycle
                        .recycle_idle_workers(std::time::Duration::from_secs(10 * 60))
                        .await;
                }
            })
        };
        let app_surfaces = Arc::new(plugins::PluginAppSurfaceHost::new(
            plugin_control_plane.clone(),
        ));
        let data_dir_key = config.data_dir.to_string_lossy().into_owned();
        let automation_owner =
            AutomationEngine::acquire(&data_dir_key, FileOwnerLock::default()).await?;
        let automation_recovery = if automation_owner.is_some() && !config.desktop_mode {
            Some(
                StartupReconciler::new(SqliteAutomationStore::new(pool.clone()), SystemClock)
                    .reconcile()
                    .await?,
            )
        } else {
            None
        };
        let automation_runtime = HeadlessAutomationRuntime::new(
            deployment.clone(),
            conversation_context.clone(),
            plugin_control_plane.clone(),
        );
        let preview_proxy = PreviewProxyRegistry::default();
        tracked_tasks.push(conversations::member_memory::spawn_memory_distiller(
            pool.clone(),
            std::time::Duration::from_secs(120),
        ));
        tracked_tasks.push(crate::chat_inbound::start_chat_inbound(
            pool.clone(),
            conversation_context.clone(),
        ));
        tracked_tasks.push(tokio::spawn(async {
            match tokio::task::spawn_blocking(
                conversations::collaboration::prune_empty_legacy_space_dirs,
            )
            .await
            {
                Ok(pruned) if pruned > 0 => {
                    tracing::info!(pruned, "pruned empty legacy space directories on startup");
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "empty legacy space directory prune task failed");
                }
            }
        }));
        if !config.desktop_mode {
            application::WorkflowStoreExecutionPort::with_conversations(
                pool.clone(),
                conversation_context.clone(),
            )
            .reconcile_interrupted()
            .await
            .map_err(|error| ServerBootstrapError::Conversation(error.to_string()))?;
        }
        let product_mcp_commands = crate::ProductMcpCommandHost::default();
        let (delegation_runtime, companion_memory, delegation_broker) =
            HeadlessDelegationRuntime::start(
                agent_runtime.clone(),
                pool.clone(),
                conversation_context.clone(),
                plugin_control_plane.official_product_mcp_gate(),
                events.clone(),
                product_mcp_commands.clone(),
                config.data_dir.clone(),
            )
            .await;
        if config.server.listen_addr.port() != 0 {
            let product_mcp_base = format!(
                "http://127.0.0.1:{}/api/v1/product-mcp",
                config.server.listen_addr.port()
            );
            crate::product_mcp::bind_main_port_base(product_mcp_base.clone());
            if let Err(error) = crate::delegation_runtime::persist_runtime_endpoint(
                &config.data_dir,
                &product_mcp_base,
            ) {
                tracing::warn!(
                    %error,
                    data_dir = %config.data_dir.display(),
                    "failed to persist runtime-endpoint.json"
                );
            }
        }
        collaboration_host.install_companion_memory(companion_memory.clone());
        let plugin_startup_ctx = PluginStartupContext {
            plugin_control_plane: plugin_control_plane.clone(),
            worker_runtime: worker_runtime.clone(),
            capability_broker: capability_broker.clone(),
            host_call: host_call.clone(),
            delegation_broker: delegation_broker.clone(),
            deployment: deployment.clone(),
            data_dir: config.data_dir.clone(),
            developer_link_slot: developer_link_slot.clone(),
        };
        if !config.desktop_mode {
            initialize_plugins_and_runtime(&plugin_startup_ctx).await?;
        }
        let bots = if let Some(adapter) = config.bot_worker_adapter_override.take() {
            let _ = db::models::bot_v2::ensure_bot_v2_schema(&pool).await;
            crate::bot_runtime::BotRuntime::from_parts(
                pool.clone(),
                conversation_context.clone(),
                config.data_dir.join("bots"),
                config.data_dir.join("groups"),
                config.data_dir.join("spaces"),
                config.data_dir.join("exports"),
                Arc::new(services::vault::MemoryVault::new()),
                adapter,
                events.clone(),
            )
            .map_err(|error| ServerBootstrapError::Conversation(error.to_string()))?
        } else {
            crate::bot_runtime::BotRuntime::build(
                pool.clone(),
                conversation_context.clone(),
                &config.data_dir,
                events.clone(),
            )
            .await
            .map_err(|error| ServerBootstrapError::Conversation(error.to_string()))?
        };
        {
            let global_default_agent = deployment
                .config()
                .read()
                .await
                .executor_profile
                .executor
                .clone();
            bots.set_global_default_agent(Some(global_default_agent));
        }
        {
            let plane = plugin_control_plane.clone();
            let broker = delegation_broker.clone();
            let deployment = deployment.clone();
            let bots = bots.clone();
            capability_broker.set_settings_saved_hook(move || {
                let plane = plane.clone();
                let broker = broker.clone();
                let deployment = deployment.clone();
                let bots = bots.clone();
                tokio::spawn(async move {
                    let config = deployment.config().read().await.clone();
                    bots.set_global_default_agent(Some(config.executor_profile.executor.clone()));
                    let _ = crate::host::plugin_projections::refresh_official_product_runtime_with(
                        &plane, &broker, &config,
                    )
                    .await;
                });
            });
        }

        let shutdown_notify = config
            .shutdown_notify
            .unwrap_or_else(|| Arc::new(Notify::new()));

        let host = crate::HostRuntime::build_with_outbox_policy(
            crate::HostRuntimeParts {
                pool: pool.clone(),
                conversations: conversation_context.clone(),
                plugin_control_plane: plugin_control_plane.clone(),
                companion_memory: Some(companion_memory),
                preview_host,
                capability_broker: capability_broker.clone(),
                host_call,
                app_surfaces,
                preview_proxy: preview_proxy.clone(),
                automation: automation_runtime.clone(),
                automation_ownership: crate::AutomationOwnership::fixed(automation_owner.is_some()),
                deployment: deployment.clone(),
                runtime_root: config.data_dir.join("plugins/runtimes"),
                worker_runtime: worker_runtime.clone(),
                adapter: if config.desktop_mode {
                    application::AdapterCapabilities::desktop_electron_host()
                } else {
                    application::AdapterCapabilities::server_http()
                },
                events: Some(events),
                terminal_bridges: None,
                agent_management_runtime: None,
                conversation_host: Some(conversation_host),
                delegation_broker: Some(delegation_broker.clone()),
                browser_service: Some(browser_service),
                bots: Some(bots.clone()),
                shutdown_notify: Some(Arc::clone(&shutdown_notify)),
            },
            config.allow_loopback_outbox_for_tests,
        );
        let mut host_background_tasks = host.take_background_tasks();
        host_background_tasks.extend(tracked_tasks);
        let initial_relay_url = if config.server.listen_addr.port() != 0 {
            Some(format!(
                "http://127.0.0.1:{}",
                config.server.listen_addr.port()
            ))
        } else {
            None
        };
        bots.attach_wave3_hooks(
            host.events.clone(),
            initial_relay_url,
            Some(host.domains.pulse_engine.clone()),
        )
        .await;
        if let Err(error) =
            bots::BotV2Migrator::migrate_legacy_bots_and_groups(bots.migrator.as_ref()).await
        {
            tracing::warn!(%error, "idempotent Bot v2 startup migration skipped with warning");
        }
        bots.start_watching_all_active_bots().await;
        let bot_event_bridge_task = bots.take_event_bridge_task();
        let bot_worker_bridge_task = Some(bots.spawn_worker_event_bridge(host.events.clone()));
        crate::desktop::logging::attach_event_bus(host.events.clone());
        crate::desktop::host_tunnel::attach_event_bus(host.events.clone());
        product_mcp_commands
            .attach_commands(host.commands.clone())
            .await;
        // Spawn deferred plugin startup AFTER HostRuntime subscribes to
        // `catalog_changes` so any newly installed/refreshed bundled plugins
        // reliably broadcast `plugin-contributions-changed` to connected UIs.
        let plugin_startup_task = if config.desktop_mode {
            let inbox_ctx = crate::desktop::startup_hooks::CliInboxContext {
                plugin_control_plane: plugin_control_plane.clone(),
                worker_runtime: worker_runtime.clone(),
                capability_broker: capability_broker.clone(),
                delegation_broker: delegation_broker.clone(),
                deployment: deployment.clone(),
                data_dir: config.data_dir.clone(),
            };
            Some(tokio::spawn(async move {
                if let Err(error) = initialize_plugins_and_runtime(&plugin_startup_ctx).await {
                    tracing::warn!(%error, "deferred desktop plugin startup failed");
                }
                crate::desktop::startup_hooks::import_cli_inbox(inbox_ctx).await;
            }))
        } else {
            None
        };
        let local_discovery_task = {
            let runtime = host.agent_management_runtime.clone();
            let agent_runtime = agent_runtime.clone();
            let events = host.events.clone();
            let pool = pool.clone();
            let desktop_mode = config.desktop_mode;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                if desktop_mode {
                    crate::desktop::startup_hooks::reconcile_managed_cli_exposures(&pool).await;
                }
                services::services::local_runtime_discovery::warm_local_runtime_discovery(
                    &pool,
                    &runtime,
                    {
                        let events = events.clone();
                        move |progress| {
                            events.emit("agent-management-discovery-progress", progress);
                        }
                    },
                )
                .await;
                crate::desktop::startup_hooks::warm_agent_management(&pool, &runtime, &events).await;
                warm_native_capability_catalogs(&pool, &agent_runtime).await;
            })
        };
        let workflow_dispatcher =
            application::WorkflowAgentDispatcher::new(conversation_context.clone());
        let workflow_dispatch_task = {
            let workflow_pool = pool.clone();
            let workflow_conversations = conversation_context.clone();
            let desktop_mode = config.desktop_mode;
            tokio::spawn(async move {
                if desktop_mode
                    && let Err(error) = application::WorkflowStoreExecutionPort::with_conversations(
                        workflow_pool,
                        workflow_conversations,
                    )
                    .reconcile_interrupted()
                    .await
                {
                    tracing::warn!(%error, "deferred workflow interrupted reconciliation failed");
                }
                loop {
                    let woken = workflows::workflow_wake().notified();
                    tokio::pin!(woken);
                    woken.as_mut().enable();

                    match workflow_dispatcher.tick().await {
                        Ok(true) => continue,
                        Ok(false) => {
                            tokio::select! {
                                _ = &mut woken => {}
                                _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                            }
                        }
                        Err(error) => {
                            tracing::warn!(%error, "workflow dispatcher tick failed");
                            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        }
                    }
                }
            })
        };
        let mut backfill_task = None;
        let mut web_service_autostart_task = None;
        let mut settings_watcher = None;
        let mut plugin_dev_server = None;
        let mut plugin_dev_router = None;
        let desktop_state = if config.desktop_mode {
            let (dev_router, dev_handle) =
                crate::desktop::plugin_dev_server::prepare_on_main_port(
                    crate::desktop::plugin_dev_server::PluginDevServerConfig {
                        plugins: plugin_control_plane.clone(),
                        pool: pool.clone(),
                        broker: capability_broker.clone(),
                        worker_runtime: worker_runtime.clone(),
                        runtime_root: config.data_dir.join("plugins/runtimes"),
                        candidate_root: config.data_dir.join("plugins/dev-candidates"),
                        connection_path: Some(config.data_dir.join("plugin-dev.json")),
                        events: host.events.clone(),
                    },
                );
            let plugin_dev = dev_handle.shared_connection();
            plugin_dev_router = Some(dev_router);
            plugin_dev_server = Some(dev_handle);
            let search_pool = pool.clone();
            backfill_task = Some(tokio::spawn(async move {
                match conversations::backfill_missing(&search_pool).await {
                    Ok(indexed) if indexed > 0 => {
                        tracing::info!("indexed {indexed} conversations for search");
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!("conversation search backfill failed: {error}");
                    }
                }
                crate::desktop::release_startup_working_set(&search_pool).await;
            }));
            let proxy_handle = tokio::runtime::Handle::current();
            let skill_domains = host.domains.clone();
            settings_watcher = crate::desktop::settings_watcher::start(
                host.events.clone(),
                Some(Arc::new(move || {
                    if crate::desktop::settings_watcher::refresh_ui_language() {
                        let domains = skill_domains.clone();
                        proxy_handle.spawn(async move { domains.refresh_localized_skills().await });
                    }
                    proxy_handle.spawn(async {
                        crate::init_system_proxy().await;
                    });
                })),
            );
            let desktop_token = config.desktop_token.unwrap_or_else(crate::issue_host_token);
            let remote_desktop = Arc::new(
                crate::desktop::remote_desktop::RemoteDesktopRegistry::new()
                    .map_err(|error| ServerBootstrapError::Desktop(error.to_string()))?,
            );
            let web_service = crate::desktop::web_service::DesktopWebServiceContext {
                pool: pool.clone(),
                host: host.clone(),
                pty: deployment.pty().clone(),
                resources_dir: config.resources_dir.clone(),
                static_asset_resolver: config.server.static_asset_resolver.clone(),
                server_version: config.server.server_version.clone(),
            };
            if config.autostart_web_service {
                let autostart_ctx = web_service.clone();
                web_service_autostart_task = Some(tokio::spawn(async move {
                    if let Err(error) =
                        crate::desktop::web_service::ensure_web_service_autostart(&autostart_ctx)
                            .await
                    {
                        tracing::warn!(%error, "Failed to autostart web service");
                    }
                }));
            }
            let browser_bridge = desktop_browser_bridge.unwrap_or_else(|| {
                crate::desktop::browser_bridge::ElectronBrowserBridge::new(host.events.clone())
            });
            Some(crate::desktop::DesktopRuntimeState {
                token_digest: desktop_token.digest(),
                shutdown: Arc::clone(&shutdown_notify),
                deployment: deployment.clone(),
                web_service,
                remote_desktop,
                browser_bridge,
                plugin_dev,
                events: host.events.clone(),
            })
        } else {
            None
        };
        let pty = deployment.pty().clone();
        #[cfg(test)]
        let domains = host.domains.clone();
        let mcp_oauth = match crate::mcp_oauth::McpOAuthStore::with_persistence_path(
            config.data_dir.join("mcp_oauth.json"),
        ) {
            Ok(store) => Arc::new(store),
            Err(error) => {
                tracing::warn!(%error, "could not load mcp_oauth.json; using in-memory OAuth store");
                Arc::new(crate::mcp_oauth::McpOAuthStore::new_in_memory())
            }
        };
        let mut runtime = ServerRuntime::from_host(
            config.server,
            Arc::new(
                crate::SqliteServerAuth::new(pool.clone())
                    .with_read_pool(deployment.db().reader().as_pool().clone()),
            ),
            host,
            pty.clone(),
        )
        .with_mcp_oauth(mcp_oauth);
        if let Some(desktop) = desktop_state {
            runtime = runtime.with_desktop(desktop);
        }
        if let Some(dev_router) = plugin_dev_router {
            runtime = runtime.with_plugin_dev_router(dev_router);
        }

        let db = deployment.db().clone();
        Ok(Self {
            db,
            pool,
            data_dir: config.data_dir,
            runtime,
            bots,
            pty,
            issued_token: provisioned.issued_token,
            _agent_runtime: agent_runtime,
            plugin_control_plane,
            capability_broker,
            automation_runtime,
            automation_owner,
            automation_recovery,
            agent_event_task: Some(agent_event_task),
            catalog_event_task: Some(catalog_event_task),
            bot_event_bridge_task,
            bot_worker_bridge_task,
            terminal_task: Some(terminal_task),
            idle_recycle_task: Some(idle_recycle_task),
            local_discovery_task: Some(local_discovery_task),
            _delegation_runtime: delegation_runtime,
            workflow_dispatch_task: Some(workflow_dispatch_task),
            startup_recovery_task,
            plugin_startup_task,
            backfill_task,
            _durable_commit_wake: durable_commit_wake,
            host_background_tasks,
            developer_link_slot,
            web_service_autostart_task,
            settings_watcher,
            plugin_dev_server,
            #[cfg(test)]
            domains,
            desktop_mode: config.desktop_mode,
            shutdown_notify,
        })
    }

    pub const fn runtime(&self) -> &ServerRuntime<SqliteConversationRepository> {
        &self.runtime
    }

    #[cfg(test)]
    pub(crate) const fn domains(&self) -> &Arc<crate::ServerApplicationDomains> {
        &self.domains
    }

    pub const fn bots(&self) -> &crate::bot_runtime::BotRuntime {
        &self.bots
    }

    pub const fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Runtime port retained by the headless composition for domain adapters
    /// such as delegation and durable conversation event persistence.
    pub const fn agent_runtime(&self) -> &Arc<AgentRuntime> {
        &self._agent_runtime
    }

    pub fn take_issued_token(&mut self) -> Option<ServerToken> {
        self.issued_token.take()
    }

    pub const fn owns_automation_engine(&self) -> bool {
        self.automation_owner.is_some()
    }

    pub const fn automation_recovery(&self) -> Option<&StartupRecoveryReport> {
        self.automation_recovery.as_ref()
    }

    pub async fn serve(self) -> std::io::Result<()> {
        self.serve_with_shutdown(std::future::pending()).await
    }

    pub async fn serve_with_shutdown(
        self,
        shutdown: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> std::io::Result<()> {
        self.serve_with_ready_and_shutdown(|_| {}, shutdown).await
    }

    pub async fn serve_with_ready_and_shutdown(
        self,
        on_ready: impl FnOnce(SocketAddr),
        shutdown: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> std::io::Result<()> {
        self.serve_with_ready_info_and_shutdown(|info| on_ready(info.listen_addr), shutdown)
            .await
    }

    pub async fn serve_with_ready_info_and_shutdown(
        mut self,
        on_ready: impl FnOnce(ReadyServerInfo),
        shutdown: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> std::io::Result<()> {
        let tls_identity = crate::tls_dual_mode::EphemeralTlsIdentity::generate()?;
        let listen_addr = self.runtime.config().listen_addr;
        let listener = tokio::net::TcpListener::bind(listen_addr).await?;
        let bound_addr = listener.local_addr()?;
        let loopback_origin = format!("http://127.0.0.1:{}", bound_addr.port());
        let product_mcp_base = format!("{loopback_origin}/api/v1/product-mcp");
        plugins::set_artifact_origin(format!("{loopback_origin}/api/v1/plugin-artifacts"));
        crate::product_mcp::bind_main_port_base(product_mcp_base.clone());
        if let Err(error) = crate::delegation_runtime::persist_runtime_endpoint(
            &self.data_dir,
            &product_mcp_base,
        ) {
            tracing::warn!(
                %error,
                data_dir = %self.data_dir.display(),
                "failed to persist runtime-endpoint.json"
            );
        }
        if let Some(plugin_dev) = self.plugin_dev_server.as_mut() {
            plugin_dev.bind_endpoint(&loopback_origin);
        }
        if self.desktop_mode {
            self.runtime
                .preview_proxy_registry()
                .set_loopback_endpoint(loopback_origin.clone())
                .await;
        }
        self.bots.attach_relay_base_url(loopback_origin);
        let connectivity_daemon_task = if cfg!(test) {
            None
        } else {
            let allow_lan = utils::net::listen_allows_lan(listen_addr);
            Some(
                crate::host::connectivity::account_daemon::spawn_host_connectivity_daemon(
                    self.runtime.config().host_id.clone(),
                    bound_addr.port(),
                    allow_lan,
                    self.desktop_mode,
                    self.runtime.config().server_version.clone(),
                ),
            )
        };
        let automation_task = self.automation_owner.take().map(|engine| {
            let runtime = self.automation_runtime.clone();
            let recovery = self.automation_recovery.take();
            let pool = self.pool.clone();
            let desktop_mode = self.desktop_mode;
            tokio::spawn(async move {
                let recovery = match recovery {
                    Some(report) => Some(report),
                    None if desktop_mode => {
                        match StartupReconciler::new(SqliteAutomationStore::new(pool), SystemClock)
                            .reconcile()
                            .await
                        {
                            Ok(report) => Some(report),
                            Err(error) => {
                                tracing::warn!(
                                    %error,
                                    "deferred automation startup reconciliation failed"
                                );
                                None
                            }
                        }
                    }
                    None => None,
                };
                runtime.run(engine, recovery).await;
            })
        });
        let ready_info = ReadyServerInfo {
            listen_addr: bound_addr,
            tls_fingerprint: tls_identity.fingerprint().to_string(),
            incarnation: self.runtime.incarnation().to_string(),
            dual_mode: true,
        };
        tracing::info!(
            listen_addr = %bound_addr,
            desktop_mode = self.desktop_mode,
            dual_mode = true,
            incarnation = %ready_info.incarnation,
            "dimo-server listening"
        );
        on_ready(ready_info);
        let notify = Arc::clone(&self.shutdown_notify);
        let combined_shutdown = async move {
            tokio::select! {
                _ = shutdown => {}
                _ = notify.notified() => {}
            }
        };
        let result = crate::tls_dual_mode::serve_dual_mode(
            listener,
            self.runtime.router(),
            tls_identity.acceptor(),
            combined_shutdown,
        )
        .await;

        self.shutdown_notify.notify_waiters();

        // 1. Stop file watchers and any on-demand OAuth loopback listener before tearing down tasks & SQLite.
        self.bots.stop_all_watchers();
        self.bots.connector_oauth.shutdown_loopback_server().await;
        if let Some(mut watcher) = self.settings_watcher.take() {
            let _ = tokio::task::spawn_blocking(move || watcher.stop()).await;
        }

        // 2. Abort & await ALL background tasks concurrently under a single bounded timeout
        //    so no writers race with WAL checkpoint and shutdown stays well inside the 5s budget.
        let plugin_dev_task = self.plugin_dev_server.take().and_then(|mut handle| {
            handle.cleanup_connection_file();
            handle.take_task()
        });
        let developer_link_task = self.developer_link_slot.lock().await.take();
        let mut background_tasks: Vec<JoinHandle<()>> = [
            automation_task,
            connectivity_daemon_task,
            plugin_dev_task,
            self.agent_event_task.take(),
            self.catalog_event_task.take(),
            self.bot_event_bridge_task.take(),
            self.bot_worker_bridge_task.take(),
            self.workflow_dispatch_task.take(),
            self.startup_recovery_task.take(),
            self.plugin_startup_task.take(),
            self.terminal_task.take(),
            self.idle_recycle_task.take(),
            self.local_discovery_task.take(),
            self.backfill_task.take(),
            developer_link_task,
            self.web_service_autostart_task.take(),
        ]
        .into_iter()
        .flatten()
        .collect();
        background_tasks.extend(std::mem::take(&mut self.host_background_tasks));
        for task in &background_tasks {
            task.abort();
        }
        let _ = tokio::time::timeout(
            Duration::from_millis(1500),
            futures::future::join_all(background_tasks),
        )
        .await;
        if let Some(late_dev_link_task) = self.developer_link_slot.lock().await.take() {
            late_dev_link_task.abort();
            let _ = tokio::time::timeout(Duration::from_millis(250), late_dev_link_task).await;
        }

        // 3. Stop desktop web service (HTTP listeners, relay, quick tunnel).
        if self.desktop_mode {
            let _ = crate::desktop::web_service::stop_web_server().await;
        } else {
            crate::desktop::host_tunnel::stop_quick_tunnel().await;
            crate::desktop::host_tunnel::stop_relay().await;
        }

        // 4. Shut down PluginControlPlane workers, host services, and plugin child processes.
        shutdown_plugin_control_plane(&self.plugin_control_plane, &self.capability_broker).await;

        // 5. Terminate instance-owned agent child processes and PTY sessions.
        //    Only tear down process-global registries (agent terminal registry,
        //    desktop companions) in desktop mode so parallel in-process test
        //    servers do not kill sibling instances' shared resources.
        self._agent_runtime.kill_all_processes_on_exit();
        let _ = tokio::time::timeout(Duration::from_secs(1), async {
            if self.desktop_mode {
                tokio::join!(
                    agents::terminal::agent_terminal_registry().release_all(),
                    self.pty.close_all(),
                );
            } else {
                self.pty.close_all().await;
            }
        })
        .await;
        if self.desktop_mode {
            crate::desktop::kill_companion_processes_on_exit();
        }

        // 6. Close the conversation search sidecar and ReadPool BEFORE WAL truncation
        //    so file handles release cleanly on Windows and idle read connections do not
        //    block `PRAGMA wal_checkpoint(TRUNCATE)`.
        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            conversations::search::close_sidecar_for_dir(&self.data_dir),
        )
        .await;
        let reader_closed_cleanly =
            match tokio::time::timeout(Duration::from_secs(1), self.db.close_reader()).await {
                Ok(()) => true,
                Err(_) => {
                    tracing::warn!(
                        "timed out closing SQLite ReadPool before shutdown WAL checkpoint"
                    );
                    false
                }
            };
        match tokio::time::timeout(
            Duration::from_secs(2),
            sqlx::query_as::<_, (i64, i64, i64)>("PRAGMA wal_checkpoint(TRUNCATE)")
                .fetch_one(&self.pool),
        )
        .await
        {
            Ok(Ok((busy, log, checkpointed))) => {
                if busy != 0 {
                    tracing::warn!(
                        busy,
                        log_frames = log,
                        checkpointed_frames = checkpointed,
                        "shutdown WAL checkpoint(TRUNCATE) was blocked by active reader(s)"
                    );
                } else {
                    tracing::debug!(
                        log_frames = log,
                        checkpointed_frames = checkpointed,
                        "shutdown WAL checkpoint(TRUNCATE) completed"
                    );
                }
            }
            Ok(Err(error)) => {
                tracing::warn!(%error, "shutdown WAL checkpoint(TRUNCATE) failed");
            }
            Err(_) => {
                tracing::warn!("shutdown WAL checkpoint(TRUNCATE) timed out");
            }
        }

        // 7. Close SQLite pool and apply any pending staged backup restore cleanly.
        let has_pending_restore = self
            .data_dir
            .join(".pending-restore")
            .join("pending.json")
            .is_file();
        if self.desktop_mode || has_pending_restore {
            let writer_closed_cleanly =
                match tokio::time::timeout(Duration::from_secs(2), self.pool.close()).await {
                    Ok(()) => true,
                    Err(_) => {
                        tracing::warn!("timed out closing SQLite WritePool during shutdown");
                        false
                    }
                };
            if has_pending_restore {
                if reader_closed_cleanly && writer_closed_cleanly {
                    if let Err(error) = crate::desktop::backup::apply_pending_backup_restore_async(
                        self.data_dir.clone(),
                    )
                    .await
                    {
                        tracing::warn!(
                            %error,
                            "could not apply pending backup restore on shutdown; will retry on next startup"
                        );
                    }
                } else {
                    tracing::warn!(
                        reader_closed_cleanly,
                        writer_closed_cleanly,
                        "deferring pending backup restore to next startup because SQLite pools did not close cleanly"
                    );
                }
            }
        }
        result
    }
}

mod startup_helpers;
use startup_helpers::*;

impl Drop for HeadlessServer {
    fn drop(&mut self) {
        self.shutdown_notify.notify_waiters();
        self.bots.shutdown();
        self.settings_watcher.take();
        self.plugin_dev_server.take();
        let developer_link_task = self
            .developer_link_slot
            .try_lock()
            .ok()
            .and_then(|mut guard| guard.take());
        for task in [
            self.workflow_dispatch_task.take(),
            self.startup_recovery_task.take(),
            self.plugin_startup_task.take(),
            self.terminal_task.take(),
            self.idle_recycle_task.take(),
            self.local_discovery_task.take(),
            self.backfill_task.take(),
            self.agent_event_task.take(),
            self.catalog_event_task.take(),
            self.bot_event_bridge_task.take(),
            self.bot_worker_bridge_task.take(),
            developer_link_task,
            self.web_service_autostart_task.take(),
        ]
        .into_iter()
        .flatten()
        .chain(std::mem::take(&mut self.host_background_tasks))
        {
            task.abort();
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let data_dir = self.data_dir.clone();
            handle.spawn(async move {
                conversations::search::close_sidecar_for_dir(&data_dir).await;
            });
        }
    }
}

