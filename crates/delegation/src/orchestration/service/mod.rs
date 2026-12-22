//! Unified SQLite-backed OrchestrationService handling all 18 orchestration MCP
//! tools (`orchestrator_capabilities`, `environment_links`, `delegate_task`,
//! `task_*`, `thread_*`, `project_*`, `pending_request`) with Access Guard,
//! Mode Ceiling, deterministic `client_request_id` idempotency, quotas, and
//! cross-Host remote forwarding + shadow tracking.

use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::{Arc, RwLock},
    time::Duration,
};

use agents::{
    AgentEvent, AgentId, AgentPermissionOptionKind, AgentPermissionResponse, AgentRuntime,
    AgentSessionId, ids::AgentConnectionId,
};
use chrono::{Duration as ChronoDuration, Utc};
use conversations::{
    ConversationContext, ConversationSessionService, ForkVisibleConversation,
    ScopedConversationControl, WorkspaceLaunchStrategy, fork_visible_conversation,
    read_history_page, rollback_prepared_workspace,
};
use db::models::{
    conversation::{ConversationRecord, DbConversationSummary},
    conversation_delegation::{
        ConversationDelegationRecord, CreateConversationDelegation, McpIdempotencyReceipt,
    },
    project::{CreateProject, Project},
    project_repo::ProjectRepo,
    session::Session,
    workspace::Workspace,
};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, Notify},
    time::Instant,
};
use uuid::Uuid;

use super::{
    ActivePreparations, ConversationLaunchService, McpInvocationContext, OrchestrationConfig,
    OrchestrationError, PendingPermissionStore, SharedRemoteForwarder, conversation_link,
    idempotency_scope_key,
    launch::{
        DelegationLaunchSpec, LaunchTargetSpec, ThreadLaunchSpec, agent_entry_is_launchable,
        resolve_conversation_project_id,
    },
    reactors::{
        RemoteDelegationWatchSpec, emit_parent_completion_event, maybe_schedule_parent_wakeup,
        spawn_remote_delegation_watcher, sync_remote_status_into_shadow,
    },
};
use crate::{
    mode_limit::{InteractionModeRank, OrchestrationModeLimit, RuntimeModeRank},
    steering::InMemoryCompanionFeatures,
};

pub struct OrchestrationService {
    pub context: ConversationContext,
    pub runtime: Arc<AgentRuntime>,
    pub launcher: ConversationLaunchService,
    pub config: Arc<RwLock<OrchestrationConfig>>,
    pub pending_permissions: PendingPermissionStore,
    pub companion_memory: Arc<InMemoryCompanionFeatures>,
    remote_forwarder: RwLock<Option<SharedRemoteForwarder>>,
    coalescing_parents: Arc<Mutex<HashSet<Uuid>>>,
    remote_poll_interval: Duration,
    pub(super) wait_notify: Arc<Notify>,
    #[cfg(test)]
    pub(super) waiting: Notify,
    #[cfg(test)]
    pub(super) rechecking: Notify,
    #[cfg(test)]
    pub(super) remote_shadow_inserted: Option<Arc<tokio::sync::Barrier>>,
    wait_poll_interval: Duration,
}

impl OrchestrationService {
    pub fn new(
        context: ConversationContext,
        runtime: Arc<AgentRuntime>,
        preparations: ActivePreparations,
        pending_permissions: PendingPermissionStore,
        companion_memory: Arc<InMemoryCompanionFeatures>,
        config: OrchestrationConfig,
    ) -> Self {
        let launcher =
            ConversationLaunchService::new(context.clone(), runtime.clone(), preparations);
        Self {
            context,
            runtime,
            config: Arc::new(RwLock::new(config)),
            pending_permissions,
            companion_memory,
            remote_forwarder: RwLock::new(None),
            coalescing_parents: Arc::new(Mutex::new(HashSet::new())),
            remote_poll_interval: Duration::from_secs(2),
            wait_notify: launcher.preparations.wait_notify.clone(),
            #[cfg(test)]
            waiting: Notify::new(),
            #[cfg(test)]
            rechecking: Notify::new(),
            #[cfg(test)]
            remote_shadow_inserted: None,
            wait_poll_interval: Duration::from_secs(1),
            launcher,
        }
    }

    #[cfg(test)]
    pub(super) fn set_wait_poll_interval(&mut self, interval: Duration) {
        self.wait_poll_interval = interval;
    }

    pub fn set_remote_forwarder(&self, forwarder: SharedRemoteForwarder) {
        *self
            .remote_forwarder
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(forwarder);
    }

    pub fn update_config(&self, updater: impl FnOnce(&mut OrchestrationConfig)) {
        let mut guard = self.config.write().unwrap_or_else(|e| e.into_inner());
        updater(&mut guard);
    }

    pub fn config_snapshot(&self) -> OrchestrationConfig {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn current_remote_forwarder(&self) -> Option<Arc<dyn super::RemoteMcpForwarder>> {
        self.remote_forwarder
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Unified guarded entry point for every orchestration MCP tool call.
    pub async fn call_tool(
        &self,
        ctx: &McpInvocationContext,
        name: &str,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        if !ctx.permissions.delegation && requires_delegation_permission(name) {
            return Err(OrchestrationError::Forbidden(format!(
                "tool '{name}' requires delegation permission"
            )));
        }

        // Cross-machine forwarding when a non-local `environment_id` is specified.
        let env_id = extract_environment_id(&args);
        if let Some(env_id) = env_id {
            if matches!(name, "worktree_status" | "worktree_switch") {
                return Err(OrchestrationError::BadRequest(format!(
                    "tool '{name}' only operates on the calling local conversation and does not accept environment_id"
                )));
            }
            let Some(forwarder) = self.current_remote_forwarder() else {
                return Err(OrchestrationError::Unavailable(format!(
                    "remote Host forwarding is not configured for environment_id '{env_id}'"
                )));
            };
            return match name {
                "delegate_task" => {
                    self.delegate_task_remote(ctx, &env_id, args, forwarder)
                        .await
                }
                "task_status" => self.task_status_remote(ctx, &env_id, args, forwarder).await,
                "task_cancel" => self.task_cancel_remote(ctx, &env_id, args, forwarder).await,
                _ => {
                    let mut result = forwarder
                        .forward_tool_call(&env_id, name, args, ctx.mode_limit)
                        .await?;
                    annotate_remote_links(&mut result, &env_id);
                    Ok(result)
                }
            };
        }

        match name {
            "orchestrator_capabilities" => self.orchestrator_capabilities(ctx, args).await,
            "environment_links" => self.environment_links(args).await,
            "delegate_task" => self.delegate_task(ctx, args).await,
            "task_status" => self.task_status(ctx, args).await,
            "task_cancel" => self.task_cancel(ctx, args).await,
            "thread_launch" => self.thread_launch(ctx, args).await,
            "create_threads" => self.create_threads(ctx, args).await,
            "thread_list" => self.thread_list(args).await,
            "thread_read" => self.thread_read(args).await,
            "thread_send" => self.thread_send(ctx, args).await,
            "thread_wait" => self.thread_wait(args).await,
            "thread_interrupt" => self.thread_interrupt(args).await,
            "thread_transfer" => self.thread_transfer(ctx, args).await,
            "project_list" => self.project_list(args).await,
            "project_read" => self.project_read(args).await,
            "project_create" => self.project_create(args).await,
            "project_clone" => self.project_clone(args).await,
            "pending_request" => self.pending_request(ctx, args).await,
            "worktree_status" => self.worktree_status(ctx).await,
            "worktree_switch" => self.worktree_switch(ctx, args).await,
            other => Err(OrchestrationError::BadRequest(format!(
                "unknown orchestration tool '{other}'"
            ))),
        }
    }

    async fn environment_links(&self, args: Value) -> Result<Value, OrchestrationError> {
        let query = str_field(&args, "query").map(|q| q.to_ascii_lowercase());
        let forwarder = self.current_remote_forwarder();
        let mut payload = match forwarder {
            Some(forwarder) => forwarder.list_environments().await?,
            None => json!({
                "local": { "environment_id": "local" },
                "environments": [],
            }),
        };
        if let Some(q) = query.as_deref()
            && let Some(envs) = payload
                .get_mut("environments")
                .and_then(Value::as_array_mut)
        {
            envs.retain(|entry| entry.to_string().to_ascii_lowercase().contains(q));
        }
        Ok(payload)
    }

    async fn orchestrator_capabilities(
        &self,
        ctx: &McpInvocationContext,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        let query = str_field(&args, "query").map(|q| q.to_ascii_lowercase());

        let catalog = conversations::collaboration::list_available_bot_agents(
            pool,
            ctx.caller_conversation_id,
            None,
        )
        .await
        .map_err(|e| OrchestrationError::Internal(e.to_string()))?;

        let raw_agents: Vec<Value> = catalog
            .get("agents")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|mut entry| {
                let launchable = agent_entry_is_launchable(&entry);
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert("available_for_launch".to_string(), json!(launchable));
                }
                entry
            })
            .collect();

        let ready_agent_ids: Vec<String> = raw_agents
            .iter()
            .filter(|entry| {
                entry
                    .get("available_for_launch")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            })
            .filter_map(|entry| {
                entry
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();

        let agents: Vec<Value> = match query.as_deref() {
            None => raw_agents,
            Some(q) => raw_agents
                .into_iter()
                .filter(|entry| entry.to_string().to_ascii_lowercase().contains(q))
                .collect(),
        };

        let config = self.config_snapshot();
        Ok(json!({
            "caller_agent_id": catalog.get("caller_agent_id").cloned().unwrap_or(Value::Null),
            "ready_agent_ids": ready_agent_ids,
            "agents": agents,
            "caller_mode_limit": {
                "max_runtime_mode": ctx.mode_limit.max_runtime_mode.as_str(),
                "max_interaction_mode": ctx.mode_limit.max_interaction_mode.as_str(),
            },
            "quotas": {
                "depth_limit": config.depth_limit,
                "max_active_children": config.max_active_children,
                "max_calls_per_parent": config.max_calls_per_parent,
                "child_deadline_ms": config.child_deadline_ms,
                "max_result_bytes": config.max_result_bytes,
            }
        }))
    }

    async fn delegate_task(
        &self,
        ctx: &McpInvocationContext,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;

        // Deterministic idempotency check.
        let idempotency_key = str_field(&args, "client_request_id").map(|req_id| {
            idempotency_scope_key(ctx.caller_conversation_id, "delegate_task", req_id)
        });
        if let Some(scope_key) = idempotency_key.as_deref()
            && let Some(receipt) = McpIdempotencyReceipt::find(pool, scope_key)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?
            && let Ok(cached) = serde_json::from_str::<Value>(&receipt.response_json)
        {
            return Ok(cached);
        }

        let task = str_field(&args, "task")
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| OrchestrationError::BadRequest("task is required".into()))?
            .to_string();
        let target = args
            .get("target")
            .and_then(Value::as_object)
            .ok_or_else(|| OrchestrationError::BadRequest("target object is required".into()))?;
        let raw_agent_id = target
            .get("agent_id")
            .and_then(Value::as_str)
            .ok_or_else(|| OrchestrationError::BadRequest("target.agent_id is required".into()))?;
        let agent_id = AgentId::parse(raw_agent_id)
            .map_err(|e| OrchestrationError::BadRequest(format!("invalid agent_id: {e}")))?;

        // Enforce SQLite-backed quotas (depth, active children, total per parent).
        let config = self.config_snapshot();
        let caller_depth = compute_delegation_depth(pool, ctx.caller_conversation_id).await?;
        if caller_depth >= config.depth_limit {
            return Err(OrchestrationError::QuotaExceeded(format!(
                "delegation depth limit ({}) reached",
                config.depth_limit
            )));
        }
        let active =
            ConversationDelegationRecord::count_active_for_parent(pool, ctx.caller_conversation_id)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
        if active >= config.max_active_children {
            return Err(OrchestrationError::QuotaExceeded(format!(
                "max_active_children ({}) reached",
                config.max_active_children
            )));
        }
        let total =
            ConversationDelegationRecord::count_total_for_parent(pool, ctx.caller_conversation_id)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
        if total >= config.max_calls_per_parent {
            return Err(OrchestrationError::QuotaExceeded(format!(
                "max_calls_per_parent ({}) reached",
                config.max_calls_per_parent
            )));
        }

        // Enforce monotonic Mode Ceiling.
        let req_runtime = str_field(&args, "runtime_mode").and_then(RuntimeModeRank::parse_str);
        let req_interaction =
            str_field(&args, "interaction_mode").and_then(InteractionModeRank::parse_str);
        let effective_mode_limit = ctx.mode_limit.clamp(req_runtime, req_interaction);

        // Resolve target project (explicit target.project_id or caller's project).
        let explicit_project_id = target
            .get("project_id")
            .and_then(Value::as_str)
            .is_some_and(|raw| !raw.trim().is_empty());
        let caller_workspace_id = Session::find_by_id(pool, ctx.caller_conversation_id)
            .await
            .ok()
            .flatten()
            .map(|s| s.workspace_id);
        let target_project_id = match target.get("project_id").and_then(Value::as_str) {
            Some(raw) if !raw.trim().is_empty() => {
                Some(Uuid::parse_str(raw.trim()).map_err(|_| {
                    OrchestrationError::BadRequest("invalid target.project_id".into())
                })?)
            }
            _ => resolve_conversation_project_id(pool, ctx.caller_conversation_id).await,
        };

        let isolation = str_field(&args, "isolation")
            .unwrap_or("shared")
            .to_string();
        let workspace_strategy = match isolation.as_str() {
            "worktree" => {
                let wt = args.get("worktree").and_then(Value::as_object);
                WorkspaceLaunchStrategy::Worktree {
                    base_ref: wt
                        .and_then(|o| o.get("base_ref"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    branch: wt
                        .and_then(|o| o.get("branch"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    start_from_origin: wt
                        .and_then(|o| o.get("start_from_origin"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                }
            }
            "shared" => WorkspaceLaunchStrategy::Root,
            other => {
                return Err(OrchestrationError::BadRequest(format!(
                    "unsupported isolation '{other}'"
                )));
            }
        };

        let mode = match str_field(&args, "mode").unwrap_or("async") {
            "async" => "async",
            "wait" => "wait",
            other => {
                return Err(OrchestrationError::BadRequest(format!(
                    "unsupported mode '{other}'"
                )));
            }
        };
        let completion_wake = match str_field(&args, "completion_wake").unwrap_or("always") {
            "always" => "always",
            "settled_only" => "settled_only",
            other => {
                return Err(OrchestrationError::BadRequest(format!(
                    "unsupported completion_wake '{other}'"
                )));
            }
        };
        let timeout_ms = args
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(config.child_deadline_ms)
            .clamp(1_000, 86_400_000);

        let mut options = parse_string_map(target.get("options"));
        if let Some(defaults) = config.agent_defaults.get(agent_id.as_str()) {
            for (k, v) in &defaults.config_values {
                options.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }

        let run_id = format!("run_{}", Uuid::new_v4().simple());
        let launched = self
            .launcher
            .launch_delegation(DelegationLaunchSpec {
                run_id: run_id.clone(),
                parent_conversation_id: ctx.caller_conversation_id,
                parent_connection_id: ctx.caller_connection_id.clone(),
                parent_tool_use_id: ctx.parent_tool_use_id.clone(),
                caller_workspace_id,
                caller_working_root: ctx.working_root.clone(),
                explicit_project_id,
                role: str_field(&args, "role").map(str::to_string),
                task,
                isolation: isolation.clone(),
                mode: mode.to_string(),
                completion_wake: completion_wake.to_string(),
                deadline_ms: timeout_ms,
                target: LaunchTargetSpec {
                    agent_id,
                    provider_instance_id: target
                        .get("provider_instance_id")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    model: target
                        .get("model")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    options,
                    project_id: target_project_id,
                    scratch: false,
                    workspace_strategy,
                    effective_mode_limit,
                    requested_runtime_mode: req_runtime,
                },
            })
            .await?;

        const WAIT_MODE_MAX_MS: u64 = 180_000;
        let response = if mode == "wait" {
            self.wait_for_delegation(&run_id, timeout_ms.min(WAIT_MODE_MAX_MS))
                .await?
        } else {
            json!({
                "run_id": launched.run_id,
                "child_conversation_id": launched.conversation_id,
                "project_id": launched.project_id,
                "workspace_id": launched.workspace_id,
                "link": launched.link,
                "status": launched.status,
                "branch": launched.branch,
                "worktree_path": launched.worktree_path,
                "effective_mode_limit": {
                    "runtime_mode": effective_mode_limit.max_runtime_mode.as_str(),
                    "interaction_mode": effective_mode_limit.max_interaction_mode.as_str(),
                },
                "next": "Wait for automatic completion delivery; do not poll task_status in a loop."
            })
        };

        if let Some(scope_key) = idempotency_key.as_deref()
            && let Ok(raw) = serde_json::to_string(&response)
        {
            let _ = McpIdempotencyReceipt::put(pool, scope_key, "delegate_task", &raw).await;
        }
        Ok(response)
    }

    async fn delegate_task_remote(
        &self,
        ctx: &McpInvocationContext,
        env_id: &str,
        args: Value,
        forwarder: SharedRemoteForwarder,
    ) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;

        // Deterministic idempotency check on the local Host before forwarding.
        let idempotency_key = str_field(&args, "client_request_id").map(|req_id| {
            idempotency_scope_key(ctx.caller_conversation_id, "delegate_task", req_id)
        });
        if let Some(scope_key) = idempotency_key.as_deref()
            && let Some(receipt) = McpIdempotencyReceipt::find(pool, scope_key)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?
            && let Ok(cached) = serde_json::from_str::<Value>(&receipt.response_json)
        {
            return Ok(cached);
        }

        let task = str_field(&args, "task")
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| OrchestrationError::BadRequest("task is required".into()))?
            .to_string();
        let target = args
            .get("target")
            .and_then(Value::as_object)
            .ok_or_else(|| OrchestrationError::BadRequest("target object is required".into()))?;
        let raw_agent_id = target
            .get("agent_id")
            .and_then(Value::as_str)
            .ok_or_else(|| OrchestrationError::BadRequest("target.agent_id is required".into()))?;
        let agent_id = AgentId::parse(raw_agent_id)
            .map_err(|e| OrchestrationError::BadRequest(format!("invalid agent_id: {e}")))?;

        // Enforce local parent quotas before dispatching to the remote Host.
        let config = self.config_snapshot();
        let caller_depth = compute_delegation_depth(pool, ctx.caller_conversation_id).await?;
        if caller_depth >= config.depth_limit {
            return Err(OrchestrationError::QuotaExceeded(format!(
                "delegation depth limit ({}) reached",
                config.depth_limit
            )));
        }
        let active =
            ConversationDelegationRecord::count_active_for_parent(pool, ctx.caller_conversation_id)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
        if active >= config.max_active_children {
            return Err(OrchestrationError::QuotaExceeded(format!(
                "max_active_children ({}) reached",
                config.max_active_children
            )));
        }
        let total =
            ConversationDelegationRecord::count_total_for_parent(pool, ctx.caller_conversation_id)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
        if total >= config.max_calls_per_parent {
            return Err(OrchestrationError::QuotaExceeded(format!(
                "max_calls_per_parent ({}) reached",
                config.max_calls_per_parent
            )));
        }

        let req_runtime = str_field(&args, "runtime_mode").and_then(RuntimeModeRank::parse_str);
        let req_interaction =
            str_field(&args, "interaction_mode").and_then(InteractionModeRank::parse_str);
        let effective_mode_limit = ctx.mode_limit.clamp(req_runtime, req_interaction);

        let isolation = str_field(&args, "isolation")
            .unwrap_or("shared")
            .to_string();
        let mode = match str_field(&args, "mode").unwrap_or("async") {
            "async" => "async",
            "wait" => "wait",
            other => {
                return Err(OrchestrationError::BadRequest(format!(
                    "unsupported mode '{other}'"
                )));
            }
        };
        let completion_wake = match str_field(&args, "completion_wake").unwrap_or("always") {
            "always" => "always",
            "settled_only" => "settled_only",
            other => {
                return Err(OrchestrationError::BadRequest(format!(
                    "unsupported completion_wake '{other}'"
                )));
            }
        };
        let timeout_ms = args
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(config.child_deadline_ms)
            .clamp(1_000, 86_400_000);
        let role = str_field(&args, "role").map(str::to_string);
        let provider_instance_id = target
            .get("provider_instance_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let model = target
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string);

        // Forward to the remote Host with the clamped monotonic mode ceiling.
        let mut remote_response = forwarder
            .forward_tool_call(env_id, "delegate_task", args, effective_mode_limit)
            .await?;

        let run_id = remote_response
            .get("run_id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("run_{}", Uuid::new_v4().simple()));
        let child_conversation_id = remote_response
            .get("child_conversation_id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| {
                OrchestrationError::Internal(format!(
                    "remote host '{env_id}' returned invalid or missing child_conversation_id"
                ))
            })?;
        let remote_project_id = remote_response
            .get("project_id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok());
        let remote_workspace_id = remote_response
            .get("workspace_id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok());
        let remote_status = remote_response
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("running")
            .to_string();
        let remote_branch = remote_response
            .get("branch")
            .and_then(Value::as_str)
            .map(str::to_string);
        let remote_worktree_path = remote_response
            .get("worktree_path")
            .and_then(Value::as_str)
            .map(str::to_string);

        let task_preview: String = task.chars().take(240).collect();
        let deadline_at =
            Utc::now() + ChronoDuration::milliseconds(timeout_ms.min(86_400_000) as i64);

        let terminal = matches!(
            remote_status.as_str(),
            "completed" | "failed" | "cancelled" | "timed_out"
        );
        // Persist a local shadow row so quotas, UI DelegationCards, `task_status`,
        // `task_cancel`, and automatic coalesced completion wakeups work seamlessly
        // across Hosts.
        ConversationDelegationRecord::create_with_delivery(
            pool,
            CreateConversationDelegation {
                run_id: &run_id,
                parent_conversation_id: ctx.caller_conversation_id,
                child_conversation_id,
                parent_tool_call_id: &ctx.parent_tool_use_id,
                target_project_id: remote_project_id,
                target_workspace_id: remote_workspace_id,
                target_environment_id: Some(env_id),
                agent_id: agent_id.as_str(),
                provider_instance_id: provider_instance_id.as_deref(),
                model: model.as_deref(),
                role: role.as_deref(),
                task_preview: &task_preview,
                isolation: &isolation,
                mode,
                completion_wake,
                max_runtime_mode: effective_mode_limit.max_runtime_mode.as_i64(),
                max_interaction_mode: effective_mode_limit.max_interaction_mode.as_i64(),
                // Publish terminal status only together with the result.
                status: if terminal { "running" } else { &remote_status },
                preparation_stage: remote_response
                    .get("preparation_stage")
                    .and_then(Value::as_str),
                worktree_path: remote_worktree_path.as_deref(),
                branch: remote_branch.as_deref(),
                deadline_at: Some(deadline_at),
            },
            terminal,
        )
        .await
        .map_err(|e| OrchestrationError::Internal(e.to_string()))?;

        #[cfg(test)]
        if let Some(barrier) = &self.remote_shadow_inserted {
            barrier.wait().await;
            barrier.wait().await;
        }

        // Emit DelegationStarted on the local parent connection for UI cards.
        if let Ok(conn_uuid) = Uuid::parse_str(&ctx.caller_connection_id) {
            self.runtime
                .emit_external(
                    AgentConnectionId::from(conn_uuid),
                    Some(AgentSessionId::from(ctx.caller_conversation_id)),
                    AgentEvent::DelegationStarted {
                        delegation_id: run_id.clone(),
                        parent_tool_use_id: ctx.parent_tool_use_id.clone(),
                        child_session_id: child_conversation_id,
                        agent_id: agent_id.clone(),
                        task_preview,
                    },
                )
                .await;
        }

        if let Some(obj) = remote_response.as_object_mut() {
            obj.insert(
                "link".to_string(),
                json!(conversation_link(child_conversation_id, Some(env_id))),
            );
            obj.insert("environment_id".to_string(), json!(env_id));
        }

        if terminal
            && let Some(finished) = sync_remote_status_into_shadow(
                pool,
                &run_id,
                &remote_response,
                config.max_result_bytes,
                &self.wait_notify,
            )
            .await
        {
            emit_parent_completion_event(&self.runtime, &finished).await;
            // A settled_only sibling may have finished while this shadow
            // counted as active. Its result is now eligible for delivery.
            maybe_schedule_parent_wakeup(
                self.context.clone(),
                self.coalescing_parents.clone(),
                &finished,
            )
            .await;
        } else {
            // A failed finish needs a retry. The watcher exits for a missing
            // or already finished row, and only the winning finish emits.
            if remote_status == "waiting_for_input" {
                self.wait_notify.notify_waiters();
            }
            let cancel_token = self
                .launcher
                .preparations
                .register(child_conversation_id)
                .await;
            spawn_remote_delegation_watcher(RemoteDelegationWatchSpec {
                context: self.context.clone(),
                runtime: self.runtime.clone(),
                preparations: self.launcher.preparations.clone(),
                forwarder,
                coalescing_parents: self.coalescing_parents.clone(),
                environment_id: env_id.to_string(),
                run_id: run_id.clone(),
                child_conversation_id,
                mode_limit: effective_mode_limit,
                deadline_at: Some(deadline_at),
                max_result_bytes: config.max_result_bytes,
                cancel_token,
                initial_poll_interval: self.remote_poll_interval,
            });
        }

        if let Some(scope_key) = idempotency_key.as_deref()
            && let Ok(raw) = serde_json::to_string(&remote_response)
        {
            let _ = McpIdempotencyReceipt::put(pool, scope_key, "delegate_task", &raw).await;
        }
        Ok(remote_response)
    }

    async fn task_status_remote(
        &self,
        ctx: &McpInvocationContext,
        env_id: &str,
        args: Value,
        forwarder: SharedRemoteForwarder,
    ) -> Result<Value, OrchestrationError> {
        let mut remote_payload = forwarder
            .forward_tool_call(env_id, "task_status", args, ctx.mode_limit)
            .await?;
        annotate_remote_links(&mut remote_payload, env_id);
        if let Some(obj) = remote_payload.as_object_mut() {
            obj.insert("environment_id".to_string(), json!(env_id));
        }

        // Sync remote state back into any matching local shadow row.
        if let Some(run_id) = remote_payload.get("run_id").and_then(Value::as_str) {
            let pool = &self.context.deployment.db().pool;
            if let Ok(Some(local)) =
                ConversationDelegationRecord::find_by_run_id(pool, run_id).await
                && !local.is_terminal()
            {
                let config = self.config_snapshot();
                if let Some(finished) = sync_remote_status_into_shadow(
                    pool,
                    run_id,
                    &remote_payload,
                    config.max_result_bytes,
                    &self.wait_notify,
                )
                .await
                {
                    self.launcher
                        .preparations
                        .cancel(finished.child_conversation_id)
                        .await;
                    emit_parent_completion_event(&self.runtime, &finished).await;
                    maybe_schedule_parent_wakeup(
                        self.context.clone(),
                        self.coalescing_parents.clone(),
                        &finished,
                    )
                    .await;
                }
            }
        }
        Ok(remote_payload)
    }

    async fn task_cancel_remote(
        &self,
        ctx: &McpInvocationContext,
        env_id: &str,
        args: Value,
        forwarder: SharedRemoteForwarder,
    ) -> Result<Value, OrchestrationError> {
        let reason = str_field(&args, "reason")
            .unwrap_or("cancelled by parent via task_cancel")
            .to_string();
        let mut remote_payload = forwarder
            .forward_tool_call(env_id, "task_cancel", args.clone(), ctx.mode_limit)
            .await?;
        annotate_remote_links(&mut remote_payload, env_id);
        if let Some(obj) = remote_payload.as_object_mut() {
            obj.insert("environment_id".to_string(), json!(env_id));
        }

        // Also mark any matching local shadow row cancelled and stop its watcher.
        let pool = &self.context.deployment.db().pool;
        let shadow = if let Some(run_id) = remote_payload
            .get("run_id")
            .and_then(Value::as_str)
            .or_else(|| str_field(&args, "run_id"))
        {
            ConversationDelegationRecord::find_by_run_id(pool, run_id)
                .await
                .ok()
                .flatten()
        } else if let Some(child_id) =
            str_field(&args, "child_conversation_id").and_then(|s| Uuid::parse_str(s).ok())
        {
            ConversationDelegationRecord::find_by_child_conversation(pool, child_id)
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        if let Some(record) = shadow {
            self.launcher
                .preparations
                .cancel(record.child_conversation_id)
                .await;
            let updated = ConversationDelegationRecord::finish(
                pool,
                &record.run_id,
                "cancelled",
                None,
                Some("cancelled"),
                Some(&reason),
            )
            .await
            .ok()
            .flatten()
            .inspect(|_| self.wait_notify.notify_waiters())
            .unwrap_or(record);
            let _ = ConversationDelegationRecord::mark_delivered(
                pool,
                std::slice::from_ref(&updated.run_id),
            )
            .await;
            emit_parent_completion_event(&self.runtime, &updated).await;
        }
        Ok(remote_payload)
    }

    pub(super) async fn wait_for_delegation(
        &self,
        run_id: &str,
        wait_ms: u64,
    ) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        loop {
            // Subscribe before reading so a concurrent commit cannot be missed.
            let notified = self.wait_notify.notified();

            let record = ConversationDelegationRecord::find_by_run_id(pool, run_id)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?
                .ok_or_else(|| OrchestrationError::NotFound(format!("run '{run_id}' not found")))?;
            if record.is_terminal() || record.status == "waiting_for_input" {
                return Ok(self.serialize_delegation_record(&record).await);
            }
            let now = Instant::now();
            if now >= deadline {
                // Promote to async so the completion reactor delivers results
                // automatically when the still-running child eventually settles.
                let _ = ConversationDelegationRecord::promote_to_async(pool, run_id).await;
                let latest = ConversationDelegationRecord::find_by_run_id(pool, run_id)
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or(record);
                let mut payload = self.serialize_delegation_record(&latest).await;
                if !latest.is_terminal()
                    && latest.status != "waiting_for_input"
                    && let Some(obj) = payload.as_object_mut()
                {
                    obj.insert("timed_out".to_string(), json!(true));
                    obj.insert(
                        "next".to_string(),
                        json!(
                            "Wait timed out while the delegated agent is still running; promoted to async completion delivery. Wait for automatic completion delivery, or inspect with task_status / cancel with task_cancel."
                        ),
                    );
                }
                return Ok(payload);
            }
            #[cfg(test)]
            self.waiting.notify_one();
            let fallback = tokio::time::sleep_until(deadline.min(now + self.wait_poll_interval));
            tokio::select! {
                _ = notified => {}
                _ = fallback => {}
            }
            #[cfg(test)]
            self.rechecking.notify_one();
        }
    }

    async fn task_status(
        &self,
        ctx: &McpInvocationContext,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        let record = self.find_delegation_by_args(&args).await?;
        // Transparently query the remote Host when inspecting a non-terminal
        // cross-Host shadow row without explicitly repeating `environment_id`.
        if let Some(ref remote_env) = record.target_environment_id
            && !record.is_terminal()
            && let Some(forwarder) = self.current_remote_forwarder()
            && let Ok(remote_payload) = self
                .task_status_remote(
                    ctx,
                    remote_env,
                    json!({ "run_id": record.run_id }),
                    forwarder,
                )
                .await
        {
            return Ok(remote_payload);
        }
        Ok(self.serialize_delegation_record(&record).await)
    }

    async fn task_cancel(
        &self,
        ctx: &McpInvocationContext,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        let record = self.find_delegation_by_args(&args).await?;
        let reason = str_field(&args, "reason")
            .unwrap_or("cancelled by parent via task_cancel")
            .to_string();

        self.launcher
            .preparations
            .cancel(record.child_conversation_id)
            .await;

        if let Some(ref remote_env) = record.target_environment_id {
            // Forward cancellation to the remote Host when cancelling a shadow row.
            if let Some(forwarder) = self.current_remote_forwarder() {
                let _ = forwarder
                    .forward_tool_call(
                        remote_env,
                        "task_cancel",
                        json!({
                            "run_id": record.run_id,
                            "reason": reason,
                        }),
                        ctx.mode_limit,
                    )
                    .await;
            }
        } else {
            if record.status == "preparing"
                && let Some(ws_id) = record.target_workspace_id
            {
                let _ = rollback_prepared_workspace(&self.context, ws_id).await;
            }
            let service = ConversationSessionService::new(self.context.clone());
            let _ = service
                .cancel_turn(record.child_conversation_id, Some(reason.clone()))
                .await;
        }

        let updated = ConversationDelegationRecord::finish(
            pool,
            &record.run_id,
            "cancelled",
            None,
            Some("cancelled"),
            Some(&reason),
        )
        .await
        .map_err(|e| OrchestrationError::Internal(e.to_string()))?
        .inspect(|_| self.wait_notify.notify_waiters())
        .unwrap_or(record);

        // Explicit cancellation must update UI cards immediately and never
        // spuriously re-deliver as an async completion wakeup later.
        let _ = ConversationDelegationRecord::mark_delivered(
            pool,
            std::slice::from_ref(&updated.run_id),
        )
        .await;
        emit_parent_completion_event(&self.runtime, &updated).await;

        Ok(self.serialize_delegation_record(&updated).await)
    }

}

mod threads;
#[allow(unused_imports)]
use threads::*;
#[cfg(test)]
pub(crate) use threads::{
    resolve_caller_mode_limit_from_state, resolve_caller_mode_limit_with_pool,
};
