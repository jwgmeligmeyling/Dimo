//! Two-phase deferred launch service shared by `delegate_task`, `thread_launch`,
//! and `create_threads`.
//!
//! Phase 1 (sync): validate, persist SQLite rows (`preparing` when worktree
//! setup is required), and return `{ conversation_id, link, status }` immediately.
//! Phase 2 (background, cancellable): run git fetch / worktree checkout / setup,
//! bind the target agent session in the resolved working directory, and dispatch
//! the initial turn. Cancellation or error cleans up newly created worktrees.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Arc,
};

use agents::{
    AgentEvent, AgentId, AgentRuntime, AgentSessionConfigOverride, AgentSessionControlsSnapshot,
    AgentSessionId, events::DelegationResultSummary, ids::AgentConnectionId,
};
use chrono::{Duration as ChronoDuration, Utc};
use conversations::{
    ConversationContext, ConversationSessionService, CreateOrchestratedConversation,
    WorkspaceLaunchStrategy, create_orchestrated_conversation,
    ensure_orchestration_scratch_workspace, prepare_project_workspace, rollback_prepared_workspace,
};
use db::models::{
    conversation_delegation::{ConversationDelegationRecord, CreateConversationDelegation},
    project::Project,
    session::Session,
    workspace::Workspace,
};
use tokio::sync::{Mutex, Notify};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{OrchestrationError, conversation_link};
use crate::mode_limit::{
    InteractionModeRank, OrchestrationModeLimit, RuntimeModeRank, extract_live_mode_from_controls,
    lookup_mode_label, select_non_highest_permission_mode_from_controls,
};

#[derive(Debug, Clone)]
pub struct LaunchTargetSpec {
    pub agent_id: AgentId,
    pub provider_instance_id: Option<String>,
    pub model: Option<String>,
    pub options: BTreeMap<String, String>,
    pub project_id: Option<Uuid>,
    pub scratch: bool,
    pub workspace_strategy: WorkspaceLaunchStrategy,
    pub effective_mode_limit: OrchestrationModeLimit,
    pub requested_runtime_mode: Option<RuntimeModeRank>,
}

#[derive(Debug, Clone)]
pub struct DelegationLaunchSpec {
    pub run_id: String,
    pub parent_conversation_id: Uuid,
    pub parent_connection_id: String,
    pub parent_tool_use_id: String,
    pub caller_workspace_id: Option<Uuid>,
    pub caller_working_root: PathBuf,
    pub explicit_project_id: bool,
    pub role: Option<String>,
    pub task: String,
    pub isolation: String,
    pub mode: String,
    pub completion_wake: String,
    pub deadline_ms: u64,
    pub target: LaunchTargetSpec,
}

#[derive(Debug, Clone)]
pub struct ThreadLaunchSpec {
    pub caller_conversation_id: Uuid,
    pub title: Option<String>,
    pub message: Option<String>,
    pub attachment_paths: Vec<String>,
    pub target: LaunchTargetSpec,
}

#[derive(Debug, Clone)]
pub struct PreparedLaunchResult {
    pub run_id: Option<String>,
    pub conversation_id: Uuid,
    pub project_id: Option<Uuid>,
    pub workspace_id: Option<Uuid>,
    pub link: String,
    pub status: String,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
}

/// Tracks cancellable Phase-2 preparation tasks so `task_cancel` and
/// `thread_interrupt` can abort in-flight worktree setup and trigger rollback.
#[derive(Default, Clone)]
pub struct ActivePreparations {
    // Shared by the launcher, service, and reactors for this Host.
    pub(super) wait_notify: Arc<Notify>,
    tokens: Arc<Mutex<HashMap<Uuid, CancellationToken>>>,
}

impl ActivePreparations {
    pub async fn register(&self, conversation_id: Uuid) -> CancellationToken {
        let token = CancellationToken::new();
        self.tokens
            .lock()
            .await
            .insert(conversation_id, token.clone());
        token
    }

    pub async fn cancel(&self, conversation_id: Uuid) -> bool {
        if let Some(token) = self.tokens.lock().await.remove(&conversation_id) {
            token.cancel();
            true
        } else {
            false
        }
    }

    pub async fn finish(&self, conversation_id: Uuid) {
        self.tokens.lock().await.remove(&conversation_id);
    }
}

#[derive(Clone)]
pub struct ConversationLaunchService {
    pub context: ConversationContext,
    pub runtime: Arc<AgentRuntime>,
    pub preparations: ActivePreparations,
}

impl ConversationLaunchService {
    pub(super) async fn finish_launch_error(
        &self,
        run_id: &str,
        status: &str,
        code: &str,
        message: &str,
    ) {
        if let Ok(Some(_)) = ConversationDelegationRecord::finish(
            &self.context.deployment.db().pool,
            run_id,
            status,
            None,
            Some(code),
            Some(message),
        )
        .await
        {
            self.preparations.wait_notify.notify_waiters();
        }
    }

    pub fn new(
        context: ConversationContext,
        runtime: Arc<AgentRuntime>,
        preparations: ActivePreparations,
    ) -> Self {
        Self {
            context,
            runtime,
            preparations,
        }
    }

    /// Launch a delegated child conversation using two-phase deferred launch.
    pub async fn launch_delegation(
        &self,
        spec: DelegationLaunchSpec,
    ) -> Result<PreparedLaunchResult, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        self.preflight_target_agent(
            pool,
            &spec.target.agent_id,
            spec.target.provider_instance_id.as_deref(),
        )
        .await?;

        let child_conversation_id = Uuid::new_v4();
        let target_project = resolve_target_project(pool, spec.target.project_id, false).await?;
        let needs_async_worktree = matches!(
            spec.target.workspace_strategy,
            WorkspaceLaunchStrategy::Worktree { .. }
        );
        if needs_async_worktree && target_project.is_none() {
            return Err(OrchestrationError::BadRequest(
                "worktree isolation requires a registered target project".into(),
            ));
        }

        let ws_title = spec
            .role
            .clone()
            .unwrap_or_else(|| format!("Delegation · {}", spec.target.agent_id));

        // Phase 1 MUST always bind a real FK-valid `session_workspace_id` because
        // `sessions.workspace_id` is `BLOB NOT NULL REFERENCES workspaces(id)`.
        // For async worktrees we bind the project's fast root workspace temporarily
        // and swap `sessions.workspace_id` to the new worktree once Phase 2 finishes.
        let (
            session_workspace_id,
            delegation_workspace_id,
            resolved_project_id,
            initial_working_dir,
            initial_branch,
            initial_worktree_path,
        ) = if needs_async_worktree {
            let project = target_project.as_ref().expect("validated above");
            let placeholder = prepare_project_workspace(
                &self.context,
                project.id,
                None,
                WorkspaceLaunchStrategy::Root,
                ws_title,
            )
            .await
            .map_err(|err| OrchestrationError::BadRequest(err.to_string()))?;
            (
                placeholder.workspace_id,
                None,
                Some(project.id),
                None,
                None,
                None,
            )
        } else if spec.isolation == "shared"
            && !spec.explicit_project_id
            && let Some(caller_ws_id) = spec.caller_workspace_id
            && let Ok(Some(caller_ws)) = Workspace::find_by_id(pool, caller_ws_id).await
        {
            // Inherit the caller's exact checkout (including if caller is in a git worktree).
            let inherited_dir = if spec.caller_working_root.is_dir() {
                spec.caller_working_root.clone()
            } else if let Some(container_ref) = caller_ws.container_ref.as_deref() {
                PathBuf::from(container_ref)
            } else {
                spec.caller_working_root.clone()
            };
            let wt_path = caller_ws
                .use_worktree
                .then(|| inherited_dir.to_string_lossy().into_owned());
            (
                caller_ws.id,
                Some(caller_ws.id),
                Some(caller_ws.project_id),
                Some(inherited_dir),
                (!caller_ws.branch.is_empty()).then_some(caller_ws.branch),
                wt_path,
            )
        } else if let Some(project) = target_project.as_ref() {
            let prepared = prepare_project_workspace(
                &self.context,
                project.id,
                None,
                spec.target.workspace_strategy.clone(),
                ws_title,
            )
            .await
            .map_err(|err| OrchestrationError::BadRequest(err.to_string()))?;
            (
                prepared.workspace_id,
                Some(prepared.workspace_id),
                Some(project.id),
                Some(prepared.working_dir),
                prepared.branch,
                prepared
                    .worktree_path
                    .map(|p| p.to_string_lossy().into_owned()),
            )
        } else {
            let scratch = ensure_orchestration_scratch_workspace(pool)
                .await
                .map_err(|err| OrchestrationError::Internal(err.to_string()))?;
            let working_dir = if spec.caller_working_root.is_dir() {
                spec.caller_working_root.clone()
            } else {
                scratch.working_dir
            };
            (
                scratch.workspace_id,
                Some(scratch.workspace_id),
                Some(scratch.project_id),
                Some(working_dir),
                scratch.branch,
                None,
            )
        };

        let title = spec
            .role
            .as_deref()
            .filter(|r| !r.trim().is_empty())
            .map(|r| format!("{r} · {}", spec.target.agent_id))
            .or_else(|| Some(format!("Delegation · {}", spec.target.agent_id)));
        let task_preview: String = spec.task.chars().take(240).collect();

        // `sessions.parent_session_id` has a SQLite FK on `sessions(id)`. When a
        // remote Host forwards `delegate_task`, the originating parent conversation
        // lives on another machine (or is `Uuid::nil()`), so we bind `NULL` on the
        // local `sessions` row while recording the remote parent ID in `policy` and
        // `conversation_delegations`.
        let local_parent_exists = if spec.parent_conversation_id.is_nil() {
            false
        } else {
            Session::find_by_id(pool, spec.parent_conversation_id)
                .await
                .ok()
                .flatten()
                .is_some()
        };
        let session_parent_id = local_parent_exists.then_some(spec.parent_conversation_id);
        let mut policy = serde_json::json!({
            "isolation": &spec.isolation,
            "mode": &spec.mode,
            "completionWake": &spec.completion_wake,
            "maxRuntimeMode": spec.target.effective_mode_limit.max_runtime_mode.as_str(),
            "maxInteractionMode": spec.target.effective_mode_limit.max_interaction_mode.as_str(),
        });
        if !local_parent_exists
            && !spec.parent_conversation_id.is_nil()
            && let Some(obj) = policy.as_object_mut()
        {
            obj.insert(
                "remoteParentConversationId".to_string(),
                serde_json::json!(spec.parent_conversation_id),
            );
        }

        create_orchestrated_conversation(
            pool,
            CreateOrchestratedConversation {
                id: child_conversation_id,
                parent_conversation_id: session_parent_id,
                parent_tool_call_id: Some(spec.parent_tool_use_id.clone()),
                delegation_id: Some(spec.run_id.clone()),
                workspace_id: session_workspace_id,
                agent_id: spec.target.agent_id.clone(),
                provider_instance_id: spec.target.provider_instance_id.clone(),
                title,
                initial_prompt: Some(spec.task.clone()),
                policy,
            },
        )
        .await
        .map_err(|err| OrchestrationError::Internal(err.to_string()))?;

        let deadline_at =
            Utc::now() + ChronoDuration::milliseconds(spec.deadline_ms.min(86_400_000) as i64);
        let initial_status = "preparing";
        let initial_stage = if needs_async_worktree {
            Some("creating_worktree")
        } else {
            Some("connecting_agent")
        };

        ConversationDelegationRecord::create(
            pool,
            CreateConversationDelegation {
                run_id: &spec.run_id,
                parent_conversation_id: spec.parent_conversation_id,
                child_conversation_id,
                parent_tool_call_id: &spec.parent_tool_use_id,
                target_project_id: resolved_project_id,
                target_workspace_id: delegation_workspace_id,
                target_environment_id: None,
                agent_id: spec.target.agent_id.as_str(),
                provider_instance_id: spec.target.provider_instance_id.as_deref(),
                model: spec.target.model.as_deref(),
                role: spec.role.as_deref(),
                task_preview: &task_preview,
                isolation: &spec.isolation,
                mode: &spec.mode,
                completion_wake: &spec.completion_wake,
                max_runtime_mode: spec.target.effective_mode_limit.max_runtime_mode.as_i64(),
                max_interaction_mode: spec
                    .target
                    .effective_mode_limit
                    .max_interaction_mode
                    .as_i64(),
                status: initial_status,
                preparation_stage: initial_stage,
                worktree_path: initial_worktree_path.as_deref(),
                branch: initial_branch.as_deref(),
                deadline_at: Some(deadline_at),
            },
        )
        .await
        .map_err(|err| OrchestrationError::Internal(err.to_string()))?;

        // Emit AgentEvent::DelegationStarted for parent UI DelegationCard immediately.
        if local_parent_exists && let Ok(conn_uuid) = Uuid::parse_str(&spec.parent_connection_id) {
            self.runtime
                .emit_external(
                    AgentConnectionId::from(conn_uuid),
                    Some(AgentSessionId::from(spec.parent_conversation_id)),
                    AgentEvent::DelegationStarted {
                        delegation_id: spec.run_id.clone(),
                        parent_tool_use_id: spec.parent_tool_use_id.clone(),
                        child_session_id: child_conversation_id,
                        agent_id: spec.target.agent_id.clone(),
                        task_preview: task_preview.clone(),
                    },
                )
                .await;
        }

        // Phase 2: prepare worktree (if needed), bind child session, start turn.
        let cancel_token = self.preparations.register(child_conversation_id).await;
        let launcher = self.clone();
        let target_project_id = resolved_project_id;
        let run_id_bg = spec.run_id.clone();
        let parent_conn_bg = spec.parent_connection_id.clone();
        let parent_conv_bg = spec.parent_conversation_id;
        let parent_tool_bg = spec.parent_tool_use_id.clone();
        let agent_id_bg = spec.target.agent_id.clone();
        let strategy_bg = spec.target.workspace_strategy.clone();
        let mode_limit_bg = spec.target.effective_mode_limit;
        let requested_runtime_bg = spec.target.requested_runtime_mode;
        let model_bg = spec.target.model.clone();
        let options_bg = spec.target.options.clone();
        let task_bg = spec.task.clone();
        let role_bg = spec.role.clone();
        let mode_bg = spec.mode.clone();

        tokio::spawn(async move {
            let outcome = launcher
                .run_delegation_phase2(
                    child_conversation_id,
                    &run_id_bg,
                    target_project_id,
                    initial_working_dir,
                    needs_async_worktree,
                    strategy_bg,
                    role_bg,
                    agent_id_bg.clone(),
                    mode_limit_bg,
                    requested_runtime_bg,
                    model_bg,
                    options_bg,
                    task_bg,
                    cancel_token,
                )
                .await;
            launcher.preparations.finish(child_conversation_id).await;

            if let Err((status, code, message)) = outcome {
                let pool = &launcher.context.deployment.db().pool;
                launcher
                    .finish_launch_error(&run_id_bg, status, code, &message)
                    .await;
                let effective_async = mode_bg == "async"
                    || ConversationDelegationRecord::find_by_run_id(pool, &run_id_bg)
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|record| record.mode == "async");
                if status == "cancelled" || !local_parent_exists {
                    let _ = ConversationDelegationRecord::mark_delivered(
                        pool,
                        std::slice::from_ref(&run_id_bg),
                    )
                    .await;
                }
                if local_parent_exists && let Ok(conn_uuid) = Uuid::parse_str(&parent_conn_bg) {
                    launcher
                        .runtime
                        .emit_external(
                            AgentConnectionId::from(conn_uuid),
                            Some(AgentSessionId::from(parent_conv_bg)),
                            AgentEvent::DelegationCompleted {
                                delegation_id: run_id_bg,
                                parent_tool_use_id: parent_tool_bg,
                                child_session_id: child_conversation_id,
                                agent_id: agent_id_bg,
                                result: DelegationResultSummary::Err {
                                    error_code: code.to_string(),
                                },
                            },
                        )
                        .await;
                }
                // Wake async parents (including wait runs promoted to async) immediately when Phase 2 fails so they never hang.
                if local_parent_exists && status != "cancelled" && effective_async {
                    super::reactors::deliver_coalesced_completions(
                        &launcher.context,
                        parent_conv_bg,
                    )
                    .await;
                }
            }
        });

        Ok(PreparedLaunchResult {
            run_id: Some(spec.run_id),
            conversation_id: child_conversation_id,
            project_id: resolved_project_id,
            workspace_id: delegation_workspace_id,
            link: conversation_link(child_conversation_id, None),
            status: initial_status.to_string(),
            branch: initial_branch,
            worktree_path: initial_worktree_path,
        })
    }

    /// Launch a durable top-level conversation thread (`thread_launch` / `create_threads`).
    pub async fn launch_top_level_thread(
        &self,
        spec: ThreadLaunchSpec,
    ) -> Result<PreparedLaunchResult, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        self.preflight_target_agent(
            pool,
            &spec.target.agent_id,
            spec.target.provider_instance_id.as_deref(),
        )
        .await?;

        let conversation_id = Uuid::new_v4();
        let target_project =
            resolve_target_project(pool, spec.target.project_id, spec.target.scratch).await?;
        let needs_async_worktree = !spec.target.scratch
            && matches!(
                spec.target.workspace_strategy,
                WorkspaceLaunchStrategy::Worktree { .. }
            );
        if needs_async_worktree && target_project.is_none() {
            return Err(OrchestrationError::BadRequest(
                "worktree strategy requires a registered target project".into(),
            ));
        }

        let ws_title = spec
            .title
            .clone()
            .unwrap_or_else(|| format!("Thread · {}", spec.target.agent_id));

        let (
            session_workspace_id,
            reported_workspace_id,
            resolved_project_id,
            initial_working_dir,
            initial_branch,
            initial_worktree_path,
        ) = if spec.target.scratch {
            let scratch = ensure_orchestration_scratch_workspace(pool)
                .await
                .map_err(|err| OrchestrationError::Internal(err.to_string()))?;
            (
                scratch.workspace_id,
                Some(scratch.workspace_id),
                Some(scratch.project_id),
                Some(scratch.working_dir),
                scratch.branch,
                None,
            )
        } else if needs_async_worktree {
            let project = target_project.as_ref().expect("validated above");
            let placeholder = prepare_project_workspace(
                &self.context,
                project.id,
                None,
                WorkspaceLaunchStrategy::Root,
                ws_title,
            )
            .await
            .map_err(|err| OrchestrationError::BadRequest(err.to_string()))?;
            (
                placeholder.workspace_id,
                None,
                Some(project.id),
                None,
                None,
                None,
            )
        } else if let Some(project) = target_project.as_ref() {
            let prepared = prepare_project_workspace(
                &self.context,
                project.id,
                None,
                spec.target.workspace_strategy.clone(),
                ws_title,
            )
            .await
            .map_err(|err| OrchestrationError::BadRequest(err.to_string()))?;
            (
                prepared.workspace_id,
                Some(prepared.workspace_id),
                Some(project.id),
                Some(prepared.working_dir),
                prepared.branch,
                prepared
                    .worktree_path
                    .map(|p| p.to_string_lossy().into_owned()),
            )
        } else {
            let scratch = ensure_orchestration_scratch_workspace(pool)
                .await
                .map_err(|err| OrchestrationError::Internal(err.to_string()))?;
            (
                scratch.workspace_id,
                Some(scratch.workspace_id),
                Some(scratch.project_id),
                Some(scratch.working_dir),
                scratch.branch,
                None,
            )
        };

        let effective_message =
            compose_message_with_attachments(spec.message.as_deref(), &spec.attachment_paths);

        create_orchestrated_conversation(
            pool,
            CreateOrchestratedConversation {
                id: conversation_id,
                parent_conversation_id: None,
                parent_tool_call_id: None,
                delegation_id: None,
                workspace_id: session_workspace_id,
                agent_id: spec.target.agent_id.clone(),
                provider_instance_id: spec.target.provider_instance_id.clone(),
                title: spec.title.clone(),
                initial_prompt: effective_message.clone(),
                policy: serde_json::json!({
                    "launchedBy": spec.caller_conversation_id,
                    "maxRuntimeMode": spec.target.effective_mode_limit.max_runtime_mode.as_str(),
                    "maxInteractionMode": spec.target.effective_mode_limit.max_interaction_mode.as_str(),
                }),
            },
        )
        .await
        .map_err(|err| OrchestrationError::Internal(err.to_string()))?;

        let status = if needs_async_worktree {
            "preparing"
        } else if effective_message
            .as_deref()
            .is_some_and(|msg| !msg.trim().is_empty())
        {
            "running"
        } else {
            "ready"
        };

        if needs_async_worktree
            || effective_message
                .as_deref()
                .is_some_and(|msg| !msg.trim().is_empty())
        {
            let cancel_token = self.preparations.register(conversation_id).await;
            let launcher = self.clone();
            let target_project_id = resolved_project_id;
            let title_bg = spec.title.clone();
            let message_bg = effective_message;
            let strategy_bg = spec.target.workspace_strategy.clone();
            let mode_limit_bg = spec.target.effective_mode_limit;
            let requested_runtime_bg = spec.target.requested_runtime_mode;
            let model_bg = spec.target.model.clone();
            let options_bg = spec.target.options.clone();
            let agent_id_bg = spec.target.agent_id.clone();

            tokio::spawn(async move {
                let _ = launcher
                    .run_thread_phase2(
                        conversation_id,
                        target_project_id,
                        initial_working_dir,
                        needs_async_worktree,
                        strategy_bg,
                        title_bg,
                        agent_id_bg,
                        mode_limit_bg,
                        requested_runtime_bg,
                        model_bg,
                        options_bg,
                        message_bg,
                        cancel_token,
                    )
                    .await;
                launcher.preparations.finish(conversation_id).await;
            });
        }

        Ok(PreparedLaunchResult {
            run_id: None,
            conversation_id,
            project_id: resolved_project_id,
            workspace_id: reported_workspace_id,
            link: conversation_link(conversation_id, None),
            status: status.to_string(),
            branch: initial_branch,
            worktree_path: initial_worktree_path,
        })
    }

    async fn cleanup_aborted_child_launch(
        &self,
        child_conversation_id: Uuid,
        created_worktree_workspace_id: Option<Uuid>,
    ) {
        if let Some(conn_id) = self
            .runtime
            .live_connection_id(AgentSessionId(child_conversation_id))
            .await
        {
            let _ = self.runtime.discard_connection(conn_id).await;
        }
        if let Some(ws_id) = created_worktree_workspace_id {
            let _ = rollback_prepared_workspace(&self.context, ws_id).await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_delegation_phase2(
        &self,
        child_conversation_id: Uuid,
        run_id: &str,
        target_project_id: Option<Uuid>,
        initial_working_dir: Option<PathBuf>,
        needs_async_worktree: bool,
        strategy: WorkspaceLaunchStrategy,
        role: Option<String>,
        agent_id: AgentId,
        mode_limit: OrchestrationModeLimit,
        requested_runtime_mode: Option<RuntimeModeRank>,
        model: Option<String>,
        options: BTreeMap<String, String>,
        task: String,
        cancel_token: CancellationToken,
    ) -> Result<(), (&'static str, &'static str, String)> {
        let pool = &self.context.deployment.db().pool;
        let mut working_dir = initial_working_dir;
        let mut created_worktree_workspace_id: Option<Uuid> = None;

        if needs_async_worktree {
            if cancel_token.is_cancelled() {
                return Err((
                    "cancelled",
                    "cancelled",
                    "cancelled before preparation".into(),
                ));
            }
            let project_id = target_project_id.ok_or((
                "failed",
                "missing_project",
                "worktree isolation requires a registered target project".into(),
            ))?;
            let _ = ConversationDelegationRecord::update_preparation(
                pool,
                run_id,
                "preparing",
                Some("creating_worktree"),
                None,
                None,
                None,
            )
            .await;

            let prepared = tokio::select! {
                _ = cancel_token.cancelled() => {
                    return Err(("cancelled", "cancelled", "cancelled during worktree preparation".into()));
                }
                res = prepare_project_workspace(
                    &self.context,
                    project_id,
                    None,
                    strategy,
                    role.unwrap_or_else(|| format!("Delegation · {agent_id}")),
                ) => {
                    res.map_err(|err| ("failed", "worktree_prepare_failed", err.to_string()))?
                }
            };
            if prepared.created_worktree {
                created_worktree_workspace_id = Some(prepared.workspace_id);
            }

            if cancel_token.is_cancelled() {
                self.cleanup_aborted_child_launch(
                    child_conversation_id,
                    created_worktree_workspace_id,
                )
                .await;
                return Err((
                    "cancelled",
                    "cancelled",
                    "cancelled after worktree creation".into(),
                ));
            }

            // Reassign the child session onto the newly created worktree workspace and task.
            let task_id = Workspace::find_by_id(pool, prepared.workspace_id)
                .await
                .ok()
                .flatten()
                .map(|ws| ws.task_id);
            let _ = Session::update_workspace(
                pool,
                child_conversation_id,
                prepared.workspace_id,
                task_id,
            )
            .await;

            let wt_str = prepared
                .worktree_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned());
            let _ = ConversationDelegationRecord::update_preparation(
                pool,
                run_id,
                "preparing",
                Some("connecting_agent"),
                Some(prepared.workspace_id),
                wt_str.as_deref(),
                prepared.branch.as_deref(),
            )
            .await;
            working_dir = Some(prepared.working_dir);
        }

        if cancel_token.is_cancelled() {
            self.cleanup_aborted_child_launch(child_conversation_id, created_worktree_workspace_id)
                .await;
            return Err((
                "cancelled",
                "cancelled",
                "cancelled before agent bind".into(),
            ));
        }

        let _ = ConversationDelegationRecord::update_preparation(
            pool,
            run_id,
            "preparing",
            Some("connecting_agent"),
            None,
            None,
            None,
        )
        .await;

        let service = ConversationSessionService::new(self.context.clone());
        let bind_result = tokio::select! {
            _ = cancel_token.cancelled() => {
                self.cleanup_aborted_child_launch(child_conversation_id, created_worktree_workspace_id).await;
                return Err(("cancelled", "cancelled", "cancelled while connecting agent".into()));
            }
            res = service.ensure_session_controls_with_working_dir(child_conversation_id, working_dir) => res,
        };
        let controls = match bind_result {
            Ok(controls) => controls,
            Err(err) => {
                let message = err.to_string();
                let code = classify_session_bind_error(&message);
                self.cleanup_aborted_child_launch(
                    child_conversation_id,
                    created_worktree_workspace_id,
                )
                .await;
                return Err(("failed", code, message));
            }
        };

        if cancel_token.is_cancelled() {
            self.cleanup_aborted_child_launch(child_conversation_id, created_worktree_workspace_id)
                .await;
            return Err((
                "cancelled",
                "cancelled",
                "cancelled before starting turn".into(),
            ));
        }

        let _ = ConversationDelegationRecord::update_preparation(
            pool,
            run_id,
            "preparing",
            Some("starting_turn"),
            None,
            None,
            None,
        )
        .await;

        let (mode_override, overrides) = resolve_launch_mode_and_overrides(
            mode_limit,
            requested_runtime_mode,
            &controls,
            model,
            options,
        );

        let turn_result = tokio::select! {
            _ = cancel_token.cancelled() => {
                self.cleanup_aborted_child_launch(child_conversation_id, created_worktree_workspace_id).await;
                return Err(("cancelled", "cancelled", "cancelled while starting turn".into()));
            }
            res = service.start_delegated_turn(child_conversation_id, task, mode_override, overrides) => res,
        };
        if let Err(err) = turn_result {
            self.cleanup_aborted_child_launch(child_conversation_id, created_worktree_workspace_id)
                .await;
            return Err(("failed", "turn_start_failed", err.to_string()));
        }

        let _ = ConversationDelegationRecord::update_preparation(
            pool,
            run_id,
            "running",
            Some("ready"),
            None,
            None,
            None,
        )
        .await;

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_thread_phase2(
        &self,
        conversation_id: Uuid,
        target_project_id: Option<Uuid>,
        initial_working_dir: Option<PathBuf>,
        needs_async_worktree: bool,
        strategy: WorkspaceLaunchStrategy,
        title: Option<String>,
        agent_id: AgentId,
        mode_limit: OrchestrationModeLimit,
        requested_runtime_mode: Option<RuntimeModeRank>,
        model: Option<String>,
        options: BTreeMap<String, String>,
        message: Option<String>,
        cancel_token: CancellationToken,
    ) -> Result<(), String> {
        let pool = &self.context.deployment.db().pool;
        let mut working_dir = initial_working_dir;
        let mut created_worktree_workspace_id: Option<Uuid> = None;

        if needs_async_worktree {
            if cancel_token.is_cancelled() {
                return Err("cancelled".into());
            }
            let project_id = target_project_id.ok_or_else(|| "missing project".to_string())?;
            let prepared = tokio::select! {
                _ = cancel_token.cancelled() => return Err("cancelled".into()),
                res = prepare_project_workspace(
                    &self.context,
                    project_id,
                    None,
                    strategy,
                    title.unwrap_or_else(|| format!("Thread · {agent_id}")),
                ) => res.map_err(|err| err.to_string())?
            };
            if prepared.created_worktree {
                created_worktree_workspace_id = Some(prepared.workspace_id);
            }
            if cancel_token.is_cancelled() {
                self.cleanup_aborted_child_launch(conversation_id, created_worktree_workspace_id)
                    .await;
                return Err("cancelled".into());
            }
            let task_id = Workspace::find_by_id(pool, prepared.workspace_id)
                .await
                .ok()
                .flatten()
                .map(|ws| ws.task_id);
            let _ =
                Session::update_workspace(pool, conversation_id, prepared.workspace_id, task_id)
                    .await;
            working_dir = Some(prepared.working_dir);
        }

        if cancel_token.is_cancelled() {
            self.cleanup_aborted_child_launch(conversation_id, created_worktree_workspace_id)
                .await;
            return Err("cancelled".into());
        }

        if let Some(prompt) = message.filter(|m| !m.trim().is_empty()) {
            let service = ConversationSessionService::new(self.context.clone());
            let bind_result = tokio::select! {
                _ = cancel_token.cancelled() => {
                    self.cleanup_aborted_child_launch(conversation_id, created_worktree_workspace_id).await;
                    return Err("cancelled".into());
                }
                res = service.ensure_session_controls_with_working_dir(conversation_id, working_dir) => res,
            };
            let controls = match bind_result {
                Ok(controls) => controls,
                Err(err) => {
                    self.cleanup_aborted_child_launch(
                        conversation_id,
                        created_worktree_workspace_id,
                    )
                    .await;
                    return Err(err.to_string());
                }
            };
            let (mode_override, overrides) = resolve_launch_mode_and_overrides(
                mode_limit,
                requested_runtime_mode,
                &controls,
                model,
                options,
            );
            let turn_result = tokio::select! {
                _ = cancel_token.cancelled() => {
                    self.cleanup_aborted_child_launch(conversation_id, created_worktree_workspace_id).await;
                    return Err("cancelled".into());
                }
                res = service.start_delegated_turn(conversation_id, prompt, mode_override, overrides) => res,
            };
            if let Err(err) = turn_result {
                self.cleanup_aborted_child_launch(conversation_id, created_worktree_workspace_id)
                    .await;
                return Err(err.to_string());
            }
        }
        Ok(())
    }

    /// Synchronous Phase-1 preflight check executed BEFORE creating any
    /// `sessions` row or git worktree. Verifies via the host's authoritative
    /// `SessionGate` / launch settings resolution that `agent_id` is enabled,
    /// installed/runnable on this Host, and that `provider_instance_id` (if
    /// specified) exists for that agent.
    async fn preflight_target_agent(
        &self,
        pool: &sqlx::SqlitePool,
        agent_id: &AgentId,
        provider_instance_id: Option<&str>,
    ) -> Result<(), OrchestrationError> {
        match self
            .context
            .host
            .launch_settings_with_provider_instance(pool, agent_id, provider_instance_id)
            .await
        {
            Ok(_) => Ok(()),
            Err(error) => {
                let available = ready_agent_ids_on_host(pool).await;
                let hint = if available.is_empty() {
                    "No enabled ready agents detected on this host; call orchestrator_capabilities to inspect agent status."
                        .to_string()
                } else {
                    format!(
                        "Available ready agents on this host: [{}]. Call orchestrator_capabilities to inspect models/options.",
                        available.join(", ")
                    )
                };
                Err(OrchestrationError::Unavailable(format!(
                    "agent '{}' cannot be launched on this host: {error}. {hint}",
                    agent_id
                )))
            }
        }
    }
}

/// Whether a catalog agent entry from `list_available_bot_agents` is enabled
/// and installed in a launchable lifecycle state (matching ADR-0021 where
/// persisted `needs_auth` does not hard-block launch).
pub(crate) fn agent_entry_is_launchable(entry: &serde_json::Value) -> bool {
    let enabled = entry
        .get("enabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if !enabled {
        return false;
    }
    matches!(
        entry
            .get("lifecycle")
            .and_then(serde_json::Value::as_str)
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("ready" | "needs_auth" | "needs_config")
    )
}

async fn ready_agent_ids_on_host(pool: &sqlx::SqlitePool) -> Vec<String> {
    let Ok(catalog) =
        conversations::collaboration::list_available_bot_agents(pool, Uuid::nil(), None).await
    else {
        return Vec::new();
    };
    catalog
        .get("agents")
        .and_then(serde_json::Value::as_array)
        .map(|agents| {
            agents
                .iter()
                .filter(|entry| agent_entry_is_launchable(entry))
                .filter_map(|entry| {
                    entry
                        .get("agent_id")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn compose_message_with_attachments(
    message: Option<&str>,
    attachment_paths: &[String],
) -> Option<String> {
    let cleaned_paths: Vec<&str> = attachment_paths
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let trimmed_msg = message.map(str::trim).filter(|m| !m.is_empty());
    match (trimmed_msg, cleaned_paths.is_empty()) {
        (None, true) => None,
        (Some(msg), true) => Some(msg.to_string()),
        (msg, false) => {
            let mut out = String::new();
            if let Some(body) = msg {
                out.push_str(body);
                out.push_str("\n\n");
            }
            out.push_str("[Attached files]\n");
            for path in cleaned_paths {
                out.push_str("- ");
                out.push_str(path);
                out.push('\n');
            }
            Some(out)
        }
    }
}

pub(crate) fn resolve_launch_mode_and_overrides(
    mode_limit: OrchestrationModeLimit,
    requested_runtime_mode: Option<RuntimeModeRank>,
    controls: &AgentSessionControlsSnapshot,
    model: Option<String>,
    mut options: BTreeMap<String, String>,
) -> (Option<String>, Vec<AgentSessionConfigOverride>) {
    let explicit_mode_key = options
        .keys()
        .find(|k| k.eq_ignore_ascii_case("mode"))
        .cloned();
    let explicit_mode = explicit_mode_key
        .as_deref()
        .and_then(|k| options.get(k))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    let mode_override = if mode_limit.max_interaction_mode == InteractionModeRank::Plan {
        if let Some(ref key) = explicit_mode_key {
            options.remove(key);
        }
        mode_limit.preferred_mode_id()
    } else if mode_limit.max_runtime_mode == RuntimeModeRank::ApprovalRequired {
        let explicit_is_highest = explicit_mode.as_deref().is_some_and(|mode_id| {
            let label = lookup_mode_label(controls, mode_id);
            agents::score_highest_permission_mode(mode_id, &label).is_some()
        });
        if explicit_is_highest
            && let Some(ref key) = explicit_mode_key
        {
            options.remove(key);
        }
        let has_safe_explicit_mode = explicit_mode.is_some() && !explicit_is_highest;
        let live_default_is_highest = extract_live_mode_from_controls(controls).is_some_and(
            |(id, label)| agents::score_highest_permission_mode(&id, &label).is_some(),
        );
        if !has_safe_explicit_mode && (live_default_is_highest || explicit_is_highest) {
            Some(select_non_highest_permission_mode_from_controls(controls))
        } else {
            None
        }
    } else if mode_limit.max_runtime_mode == RuntimeModeRank::FullAccess
        && requested_runtime_mode == Some(RuntimeModeRank::FullAccess)
        && explicit_mode.is_none()
    {
        agents::select_highest_permission_mode_from_controls(controls)
    } else {
        None
    };

    let overrides = build_config_overrides(model, options);
    (mode_override, overrides)
}

fn build_config_overrides(
    model: Option<String>,
    options: BTreeMap<String, String>,
) -> Vec<AgentSessionConfigOverride> {
    let mut overrides: Vec<AgentSessionConfigOverride> = options
        .into_iter()
        .map(|(key, value)| AgentSessionConfigOverride { key, value })
        .collect();
    if let Some(model_id) = model.filter(|m| !m.trim().is_empty())
        && !overrides.iter().any(|o| o.key == "model")
    {
        overrides.push(AgentSessionConfigOverride {
            key: "model".to_string(),
            value: model_id,
        });
    }
    overrides
}

async fn resolve_target_project(
    pool: &sqlx::SqlitePool,
    project_id: Option<Uuid>,
    scratch: bool,
) -> Result<Option<Project>, OrchestrationError> {
    if scratch {
        return Ok(None);
    }
    let Some(project_id) = project_id else {
        return Ok(None);
    };
    let project = Project::find_by_id(pool, project_id)
        .await
        .map_err(|err| OrchestrationError::Internal(err.to_string()))?
        .ok_or_else(|| OrchestrationError::NotFound(format!("project {project_id} not found")))?;
    Ok(Some(project))
}

/// Resolve the caller conversation's owning project ID, if any.
pub async fn resolve_conversation_project_id(
    pool: &sqlx::SqlitePool,
    conversation_id: Uuid,
) -> Option<Uuid> {
    let session = db::models::session::Session::find_by_id(pool, conversation_id)
        .await
        .ok()??;
    if session.workspace_id.is_nil() {
        return None;
    }
    let workspace = Workspace::find_by_id(pool, session.workspace_id)
        .await
        .ok()??;
    Some(workspace.project_id)
}

pub(crate) fn classify_session_bind_error(message: &str) -> &'static str {
    let lower = message.to_ascii_lowercase();
    if lower.contains("authentication required")
        || lower.contains("auth_required")
        || lower.contains("not authenticated")
        || lower.contains("sign in required")
        || lower.contains("login required")
    {
        return "agent_auth_required";
    }
    if lower.contains("not installed") || lower.contains("agent_not_installed") {
        return "agent_not_installed";
    }
    if lower.contains("handshake timed out") || lower.contains("initialize timed out") {
        return "agent_handshake_timeout";
    }
    if lower.contains("session preparation timed out") || lower.contains("timed out") {
        return "agent_session_prep_timeout";
    }
    if lower.contains("process exited")
        || lower.contains("connection closed")
        || lower.contains("broken pipe")
        || lower.contains("unexpected eof")
        || lower.contains("command channel closed")
    {
        return "agent_process_exited";
    }
    "session_bind_failed"
}

#[cfg(test)]
mod launch_error_tests {
    use super::classify_session_bind_error;

    #[test]
    fn classifies_common_agent_bind_failures_into_actionable_codes() {
        assert_eq!(
            classify_session_bind_error("ACP handshake timed out after 180s. No stderr captured."),
            "agent_handshake_timeout"
        );
        assert_eq!(
            classify_session_bind_error("ACP session preparation timed out after 120s"),
            "agent_session_prep_timeout"
        );
        assert_eq!(
            classify_session_bind_error("agent authentication required: sign in to Antigravity"),
            "agent_auth_required"
        );
        assert_eq!(
            classify_session_bind_error("Antigravity is not installed on this machine"),
            "agent_not_installed"
        );
        assert_eq!(
            classify_session_bind_error(
                "agent connection closed: ACP agent process exited (exit status: 1)"
            ),
            "agent_process_exited"
        );
        assert_eq!(
            classify_session_bind_error("unexpected internal validation mismatch"),
            "session_bind_failed"
        );
    }
}
