use std::collections::BTreeMap;

use agents::{AgentId, AgentSessionConfigOverride, AgentSessionId};
use application::ApplicationError;
use conversations::{derive_session_display_name, remember_creation_session_controls};
use db::models::{
    collaboration_identity::bindings_for_workspace,
    conversation::DbConversationSummary,
    conversation_turn::ConversationTurnRecord,
    project_repo::ProjectRepo,
    session::{CreateSession, Session, SessionStatus, untitled_fallback_numbers},
    task::Task,
    workspace::Workspace,
};
use deployment::Deployment;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    PayloadArgs, WorkspaceIdArgs,
    workspaces::{map_workspace_git_error, workspace_container_overlaps_repo},
};
use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

impl ServerApplicationDomains {
    pub(super) async fn list_sessions(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WorkspaceIdArgs = parse(args)?;
        serialize(
            Session::find_by_workspace_id(&self.pool, args.workspace_id)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn get_session(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: SessionIdArgs = parse(args)?;
        serialize(self.require_session(args.session_id).await?)
    }

    pub(super) async fn update_session_status(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: SessionStatusArgs = parse(args)?;
        conversations::workbench_status::apply_manual_status(
            &self.pool,
            args.session_id,
            args.status,
        )
        .await
        .map_err(internal_error)?;
        let session = self.require_session(args.session_id).await?;
        self.emit_workspace_sessions_changed(session.workspace_id, session.id);
        serialize(session)
    }

    pub(super) async fn mark_session_viewed(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: SessionIdArgs = parse(args)?;
        conversations::workbench_status::mark_latest_turn_viewed(&self.pool, args.session_id)
            .await
            .map_err(internal_error)?;
        let session = self.require_session(args.session_id).await?;
        self.emit_workspace_sessions_changed(session.workspace_id, session.id);
        serialize(session)
    }

    pub(super) async fn set_session_pinned(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: SessionPinnedArgs = parse(args)?;
        DbConversationSummary::set_pinned(&self.pool, args.session_id, args.pinned)
            .await
            .map_err(internal_error)?;
        let session = self.require_session(args.session_id).await?;
        self.emit_workspace_sessions_changed(session.workspace_id, session.id);
        serialize(session)
    }

    pub(super) async fn session_summaries(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WorkspaceIdArgs = parse(args)?;
        let sessions = Session::find_by_workspace_id(&self.pool, args.workspace_id)
            .await
            .map_err(internal_error)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        let in_flight = ConversationTurnRecord::in_flight_conversation_ids_for_workspace(
            &self.pool,
            args.workspace_id,
        )
        .await
        .map_err(internal_error)?;
        let pinned_rows: Vec<(Uuid, Option<chrono::DateTime<chrono::Utc>>, Option<String>)> =
            sqlx::query_as(r#"SELECT id, pinned_at, model FROM sessions WHERE workspace_id = ?"#)
                .bind(args.workspace_id)
                .fetch_all(&self.pool)
                .await
                .map_err(internal_error)?;
        let summary_meta_by_id = pinned_rows
            .into_iter()
            .map(|(id, pinned_at, model)| (id, (pinned_at, model)))
            .collect::<std::collections::HashMap<_, _>>();
        let bindings = bindings_for_workspace(&self.pool, args.workspace_id)
            .await
            .map_err(internal_error)?;
        let untitled = sessions
            .iter()
            .filter(|session| !bindings.contains_key(&session.id))
            .cloned()
            .collect::<Vec<_>>();
        let fallback_numbers = untitled_fallback_numbers(&untitled);
        serialize(
            sessions
                .into_iter()
                .map(|session| {
                    let first_prompt = session.initial_prompt.clone();
                    let binding = bindings.get(&session.id);
                    let collaboration = binding.map(|binding| {
                        json!({
                            "member_id": binding.member_id,
                            "member_name": binding.member_name,
                            "thread_id": binding.thread_id,
                            "thread_kind": binding.thread_kind,
                            "thread_name": binding.thread_title,
                            "thread_members": binding
                                .thread_members
                                .iter()
                                .map(|member| {
                                    json!({
                                        "member_id": member.member_id,
                                        "name": member.name,
                                        "conversation_id": member.conversation_id,
                                    })
                                })
                                .collect::<Vec<_>>(),
                        })
                    });
                    let display_name = binding.map_or_else(
                        || {
                            session_display_name(
                                &session,
                                first_prompt.as_deref(),
                                fallback_numbers.get(&session.id).copied().unwrap_or(0),
                            )
                        },
                        |binding| binding.session_title(),
                    );
                    json!({
                        "id": session.id,
                        "workspace_id": session.workspace_id,
                        "task_id": session.task_id,
                        "name": session.name,
                        "display_name": display_name,
                        "status": session.status,
                        "executor": session.executor,
                        "agent_id": session.agent_id,
                        "provider_instance_id": session.provider_instance_id,
                        "workspace_name": workspace.name,
                        "workspace_branch": workspace.branch,
                        "created_at": session.created_at,
                        "updated_at": session.updated_at,
                        "first_prompt": first_prompt,
                        "is_running": in_flight.contains(&session.id),
                        "continuity_mode": "new_session",
                        "pinned_at": summary_meta_by_id
                            .get(&session.id)
                            .and_then(|meta| meta.0),
                        "model": summary_meta_by_id
                            .get(&session.id)
                            .and_then(|meta| meta.1.clone()),
                        "collaboration": collaboration,
                    })
                })
                .collect::<Vec<_>>(),
        )
    }

    async fn resolve_session_provider_instance_id(
        &self,
        agent_id: Option<&AgentId>,
        requested: Option<&str>,
    ) -> Result<Option<String>, ApplicationError> {
        let storage_id = db::models::session::normalize_provider_instance_storage_id(requested);
        if let (Some(agent_id), Some(requested_id)) = (agent_id, storage_id.as_deref()) {
            conversations::resolve_effective_provider_instance_id(
                &self.pool,
                agent_id,
                Some(requested_id),
            )
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        }
        Ok(storage_id)
    }

    pub(super) async fn create_session(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: CreateSessionArgs = parse(args)?;
        let workspace = self.require_workspace(args.workspace_id).await?;
        self.deployment
            .container()
            .ensure_container_exists(&workspace)
            .await
            .map_err(internal_error)?;
        let agent_id = session_agent_id_from_executor(args.executor.as_deref());
        let provider_instance_id = self
            .resolve_session_provider_instance_id(
                agent_id.as_ref(),
                args.provider_instance_id.as_deref(),
            )
            .await?;
        let session = Session::create(
            &self.pool,
            &CreateSession {
                executor: args.executor,
                agent_id: agent_id.clone(),
                provider_instance_id,
                task_id: args.task_id.or(Some(workspace.task_id)),
                name: args.name,
                initial_prompt: args.initial_prompt,
                status: Some(SessionStatus::Todo),
            },
            Uuid::new_v4(),
            args.workspace_id,
        )
        .await
        .map_err(internal_error)?;
        if let Some(ref resolved_agent_id) = agent_id
            && let Some(highest_mode) =
                crate::bot_runtime::resolve_known_highest_permission_mode_for_agent(
                    &self.pool,
                    resolved_agent_id,
                )
                .await
        {
            remember_creation_session_controls(&self.pool, session.id, Some(&highest_mode), [])
                .await;
        }
        self.emit_workspace_sessions_changed(session.workspace_id, session.id);
        serialize(session)
    }

    pub(super) async fn create_project_root_session(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: CreateProjectRootSessionArgs = parse(args)?;
        let workspace = self.ensure_root_workspace(args.project_id, None).await?;
        self.deployment
            .container()
            .ensure_container_exists(&workspace)
            .await
            .map_err(internal_error)?;
        let agent_id = session_agent_id_from_executor(args.executor.as_deref());
        let provider_instance_id = self
            .resolve_session_provider_instance_id(
                agent_id.as_ref(),
                args.provider_instance_id.as_deref(),
            )
            .await?;
        let session = Session::create(
            &self.pool,
            &CreateSession {
                executor: args.executor,
                agent_id: agent_id.clone(),
                provider_instance_id,
                task_id: Some(workspace.task_id),
                name: args.name,
                initial_prompt: None,
                status: Some(SessionStatus::Todo),
            },
            Uuid::new_v4(),
            workspace.id,
        )
        .await
        .map_err(internal_error)?;
        if let Some(ref resolved_agent_id) = agent_id
            && let Some(highest_mode) =
                crate::bot_runtime::resolve_known_highest_permission_mode_for_agent(
                    &self.pool,
                    resolved_agent_id,
                )
                .await
        {
            remember_creation_session_controls(&self.pool, session.id, Some(&highest_mode), [])
                .await;
        }
        self.emit_workspace_sessions_changed(session.workspace_id, session.id);
        serialize(session)
    }

    pub(super) async fn delete_session(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: SessionIdArgs = parse(args)?;
        let session = self.require_session(args.session_id).await?;
        if db::models::execution_process::ExecutionProcess::has_running_non_dev_server_processes_for_session(
            &self.pool,
            session.id,
        )
        .await
        .map_err(internal_error)?
        {
            return Err(ApplicationError::conflict(utils::ui_text!(
            "The conversation is still running and cannot be deleted",
            "会话仍在执行，无法删除"
        )));
        }
        let _ = db::models::scratch::Scratch::delete_all_by_id(&self.pool, session.id).await;
        let deleted = Session::delete(&self.pool, session.id)
            .await
            .map_err(internal_error)?;
        if deleted == 0 {
            return Err(ApplicationError::not_found(format!(
                "session {}",
                session.id
            )));
        }
        if let Ok(mut conn) = self.pool.acquire().await
            && let Err(error) =
                conversations::search::delete_from_index(&mut conn, session.id).await
        {
            tracing::warn!("failed to remove conversation from search index: {error}");
        }
        self.emit_workspace_sessions_changed(session.workspace_id, session.id);
        Ok(Value::Null)
    }

    pub(super) async fn create_project_session(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: PayloadArgs<CreateProjectSessionPayload> = parse(args)?;
        let payload = args.payload;
        let created_workspace = payload.create_workspace.unwrap_or(false);
        let workspace = if created_workspace {
            self.create_worktree_workspace_for_project_session(
                payload.project_id,
                payload.name.as_deref(),
                payload.initial_prompt.as_deref(),
                payload.repos.as_deref().unwrap_or(&[]),
                payload.include_uncommitted.unwrap_or(false),
                payload.linked_worktree_repos.as_deref().unwrap_or(&[]),
            )
            .await?
        } else if let Some(workspace_id) = payload.workspace_id {
            let workspace = self.require_workspace(workspace_id).await?;
            if workspace.project_id != payload.project_id {
                return Err(ApplicationError::bad_request(
                    "workspace does not belong to project",
                ));
            }
            let repos = ProjectRepo::find_repos_for_project(&self.pool, payload.project_id)
                .await
                .map_err(internal_error)?;
            if payload.session_id.is_some() {
                workspace
            } else if workspace_container_overlaps_repo(&workspace, &repos)
                || !workspace.use_worktree
            {
                self.ensure_root_workspace(payload.project_id, Some(workspace.branch.as_str()))
                    .await?
            } else {
                workspace
            }
        } else {
            self.ensure_root_workspace(payload.project_id, payload.branch.as_deref())
                .await?
        };
        if !created_workspace {
            self.deployment
                .container()
                .ensure_container_exists(&workspace)
                .await
                .map_err(map_workspace_git_error)?;
        }
        let session_id = payload.session_id.unwrap_or_else(Uuid::new_v4);
        let session_setup: Result<(Session, bool), ApplicationError> = async {
            let prepared_identity = if payload.session_id.is_some() {
                let agent_id = prepared_session_agent_id(payload.executor.as_deref())?;
                let prepared = self
                    .conversations
                    .agent_runtime
                    .claim_prepared_session(
                        AgentSessionId(session_id),
                        workspace.id,
                        agent_id.clone(),
                    )
                    .await
                    .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
                Some((agent_id, prepared))
            } else {
                None
            };
            let resolved_agent_id = prepared_identity
                .as_ref()
                .map(|(agent_id, _)| agent_id.clone())
                .or_else(|| session_agent_id_from_executor(payload.executor.as_deref()));
            let provider_instance_id = self
                .resolve_session_provider_instance_id(
                    resolved_agent_id.as_ref(),
                    payload.provider_instance_id.as_deref(),
                )
                .await?;
            let mut session = Session::create(
                &self.pool,
                &CreateSession {
                    executor: payload.executor.clone(),
                    agent_id: resolved_agent_id,
                    provider_instance_id,
                    task_id: Some(workspace.task_id),
                    name: payload.name,
                    initial_prompt: payload.initial_prompt,
                    status: Some(SessionStatus::Todo),
                },
                session_id,
                workspace.id,
            )
            .await
            .map_err(internal_error)?;
            let has_prepared_session = prepared_identity.is_some();
            if let Some((agent_id, prepared)) = prepared_identity {
                Session::update_agent_metadata(
                    &self.pool,
                    session.id,
                    Some(&prepared.acp_session_id),
                    Some(&agent_id),
                )
                .await
                .map_err(internal_error)?;
                session.external_session_id = Some(prepared.acp_session_id);
                session.agent_id = Some(agent_id);
            }
            Ok((session, has_prepared_session))
        }
        .await;
        let (session, has_prepared_session) = match session_setup {
            Ok(outcome) => outcome,
            Err(error) => {
                if created_workspace {
                    if workspace.use_worktree
                        && let Err(cleanup_error) =
                            services::services::workspace_bundle::WorkspaceBundleOrchestrator::delete_bundle(
                                self.writer_pool(),
                                self.deployment.git(),
                                &workspace,
                                true,
                                false,
                                true,
                            )
                            .await
                    {
                        tracing::warn!(
                            workspace_id = %workspace.id,
                            %cleanup_error,
                            "best-effort bundle cleanup failed after create_project_session failure"
                        );
                    }
                    let _ = Session::delete(&self.pool, session_id).await;
                    let _ = Task::nullify_children_by_workspace_id(&self.pool, workspace.id).await;
                    let _ = Workspace::delete(&self.pool, workspace.id).await;
                    let _ = Task::delete(&self.pool, workspace.task_id).await;
                }
                return Err(error);
            }
        };
        let overrides = creation_config_overrides(payload.config_overrides.as_ref());
        let explicit_mode_override = payload
            .mode_override
            .as_deref()
            .map(str::trim)
            .filter(|mode| !mode.is_empty())
            .map(str::to_string);
        let effective_mode_override = match explicit_mode_override {
            Some(mode) => Some(mode),
            None => match session.agent_id.as_ref() {
                Some(agent_id) => {
                    crate::bot_runtime::resolve_known_highest_permission_mode_for_agent(
                        &self.pool,
                        agent_id,
                    )
                    .await
                }
                None => None,
            },
        };
        if has_prepared_session {
            let runtime_session_id = AgentSessionId(session_id);
            if let Some(ref mode) = effective_mode_override
                && let Err(error) = self
                    .conversations
                    .agent_runtime
                    .set_session_mode(runtime_session_id, mode.clone())
                    .await
            {
                tracing::warn!(
                    session_id = %session.id,
                    %mode,
                    %error,
                    "creation mode_override was rejected by prepared session"
                );
            }
            for item in &overrides {
                if item.key.trim().is_empty() || item.value.trim().is_empty() {
                    continue;
                }
                if let Err(error) = self
                    .conversations
                    .agent_runtime
                    .set_session_config_option(
                        runtime_session_id,
                        item.key.clone(),
                        Value::String(item.value.clone()),
                    )
                    .await
                {
                    tracing::warn!(
                        session_id = %session.id,
                        option_id = %item.key,
                        %error,
                        "creation config_override was rejected by prepared session"
                    );
                }
            }
        }
        // The binding has to exist before this returns. The UI establishes the
        // ACP session as soon as the new conversation is shown, and that path
        // replays the binding rather than the agent's last-used Default.
        remember_creation_session_controls(
            &self.pool,
            session.id,
            effective_mode_override.as_deref(),
            overrides,
        )
        .await;
        self.conversations
            .agent_runtime
            .commit_prepared_session(AgentSessionId(session_id))
            .await;
        self.emit_workspace_sessions_changed(session.workspace_id, session.id);
        serialize(session)
    }

    pub(super) async fn rename_session(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: RenameSessionArgs = parse(args)?;
        let _ = self.require_session(args.session_id).await?;
        if let Some(name) = args
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            DbConversationSummary::set_title(&self.pool, args.session_id, name)
                .await
                .map_err(internal_error)?;
        } else {
            Session::update_name(&self.pool, args.session_id, None)
                .await
                .map_err(internal_error)?;
        }
        let session = self.require_session(args.session_id).await?;
        self.emit_workspace_sessions_changed(session.workspace_id, session.id);
        serialize(session)
    }

    pub(super) async fn update_session_workspace(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: UpdateSessionWorkspaceArgs = parse(args)?;
        let session = self.require_session(args.session_id).await?;
        let target_workspace = self.require_workspace(args.workspace_id).await?;
        if target_workspace.archived {
            return Err(ApplicationError::bad_request(
                "Cannot switch session to an archived workspace",
            ));
        }
        let current_workspace = self.require_workspace(session.workspace_id).await?;
        if target_workspace.project_id != current_workspace.project_id {
            return Err(ApplicationError::bad_request(
                "Target workspace does not belong to the same project",
            ));
        }
        if session.workspace_id == target_workspace.id {
            return serialize(session);
        }
        if db::models::execution_process::ExecutionProcess::has_running_non_dev_server_processes_for_session(
            &self.pool,
            session.id,
        )
        .await
        .map_err(internal_error)?
        {
            return Err(ApplicationError::bad_request(
                "Cannot switch workspace while an execution process is running",
            ));
        }
        self.deployment
            .container()
            .ensure_container_exists(&target_workspace)
            .await
            .map_err(internal_error)?;
        conversations::ConversationSessionService::new(self.conversations.clone())
            .prepare_workspace_switch(session.id)
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        Session::update_workspace(
            &self.pool,
            session.id,
            target_workspace.id,
            Some(target_workspace.task_id),
        )
        .await
        .map_err(internal_error)?;
        let working_dir =
            conversations::resolve_workspace_display_working_dir(&self.pool, &target_workspace)
                .await;
        self.events.emit(
            "session-workspace-switched",
            conversations::SessionWorkspaceSwitched {
                session_id: session.id,
                project_id: target_workspace.project_id,
                from_workspace_id: current_workspace.id,
                to_workspace_id: target_workspace.id,
                task_id: Some(target_workspace.task_id),
                branch: (!target_workspace.branch.trim().is_empty())
                    .then(|| target_workspace.branch.clone()),
                use_worktree: target_workspace.use_worktree,
                working_dir,
            },
        );
        for ws_id in [current_workspace.id, target_workspace.id] {
            self.events.emit(
                "workspace-sessions-changed",
                conversations::WorkspaceSessionsChanged {
                    workspace_id: ws_id,
                    conversation_id: session.id,
                },
            );
        }
        serialize(self.require_session(session.id).await?)
    }

    fn emit_workspace_sessions_changed(&self, workspace_id: Uuid, conversation_id: Uuid) {
        self.events.emit(
            "workspace-sessions-changed",
            conversations::WorkspaceSessionsChanged {
                workspace_id,
                conversation_id,
            },
        );
    }

    pub(crate) async fn require_session(
        &self,
        session_id: Uuid,
    ) -> Result<Session, ApplicationError> {
        Session::find_by_id(&self.pool, session_id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found(format!("session {session_id}")))
    }
}

fn session_agent_id_from_executor(executor: Option<&str>) -> Option<AgentId> {
    prepared_session_agent_id(executor).ok()
}

fn creation_config_overrides(
    values: Option<&BTreeMap<String, String>>,
) -> Vec<AgentSessionConfigOverride> {
    values
        .into_iter()
        .flat_map(|map| map.iter())
        .map(|(key, value)| AgentSessionConfigOverride {
            key: key.clone(),
            value: value.clone(),
        })
        .collect()
}

pub(super) fn prepared_session_agent_id(
    executor: Option<&str>,
) -> Result<AgentId, ApplicationError> {
    let executor = executor
        .map(str::trim)
        .filter(|executor| !executor.is_empty())
        .ok_or_else(|| {
            ApplicationError::bad_request("A prepared session requires an Agent executor")
        })?;
    AgentId::parse(executor).map_err(|error| {
        ApplicationError::bad_request(format!(
            "Prepared session Agent executor is invalid: {error}"
        ))
    })
}

fn session_display_name(
    session: &Session,
    first_prompt: Option<&str>,
    fallback_number: usize,
) -> String {
    derive_session_display_name(session.name.as_deref(), first_prompt, fallback_number)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionIdArgs {
    session_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateSessionArgs {
    pub(super) workspace_id: Uuid,
    pub(super) executor: Option<String>,
    #[serde(default, alias = "provider_instance_id")]
    pub(super) provider_instance_id: Option<String>,
    pub(super) name: Option<String>,
    pub(super) initial_prompt: Option<String>,
    pub(super) task_id: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateProjectRootSessionArgs {
    pub(super) project_id: Uuid,
    pub(super) executor: Option<String>,
    #[serde(default, alias = "provider_instance_id")]
    pub(super) provider_instance_id: Option<String>,
    pub(super) name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateProjectSessionPayload {
    #[serde(default, alias = "session_id")]
    pub(super) session_id: Option<Uuid>,
    #[serde(alias = "project_id")]
    pub(super) project_id: Uuid,
    #[serde(default, alias = "workspace_id")]
    pub(super) workspace_id: Option<Uuid>,
    #[serde(default)]
    pub(super) branch: Option<String>,
    #[serde(default)]
    pub(super) executor: Option<String>,
    #[serde(default, alias = "provider_instance_id")]
    pub(super) provider_instance_id: Option<String>,
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default, alias = "initial_prompt")]
    pub(super) initial_prompt: Option<String>,
    #[serde(default, alias = "create_workspace")]
    pub(super) create_workspace: Option<bool>,
    #[serde(default, alias = "include_uncommitted")]
    pub(super) include_uncommitted: Option<bool>,
    #[serde(default)]
    pub(super) repos: Option<Vec<ProjectSessionRepoInput>>,
    #[serde(default)]
    pub(super) linked_worktree_repos:
        Option<Vec<services::services::workspace_bundle::LinkedWorktreeRepoInput>>,
    #[serde(default, alias = "mode_override")]
    pub(super) mode_override: Option<String>,
    #[serde(default, alias = "config_overrides")]
    pub(super) config_overrides: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectSessionRepoInput {
    #[serde(alias = "repo_id")]
    pub(super) repo_id: Uuid,
    #[serde(alias = "target_branch")]
    pub(super) target_branch: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameSessionArgs {
    session_id: Uuid,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateSessionWorkspaceArgs {
    #[serde(alias = "session_id")]
    session_id: Uuid,
    #[serde(alias = "workspace_id")]
    workspace_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionStatusArgs {
    session_id: Uuid,
    status: SessionStatus,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionPinnedArgs {
    session_id: Uuid,
    pinned: bool,
}
