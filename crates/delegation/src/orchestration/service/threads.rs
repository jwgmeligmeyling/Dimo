use tokio::sync::broadcast::{Receiver, error::RecvError};

use super::*;

async fn wait_for_thread_wake(wakes: Option<Receiver<Uuid>>, ids: &[Uuid]) {
    if let Some(mut receiver) = wakes {
        loop {
            match receiver.recv().await {
                Ok(id) if !ids.contains(&id) => continue,
                Ok(_) | Err(RecvError::Lagged(_)) => return,
                Err(RecvError::Closed) => break,
            }
        }
    }
    // Closed or unsupported channels leave the other signals and timer active.
    std::future::pending().await
}

impl OrchestrationService {
    pub(super) async fn thread_launch(
        &self,
        ctx: &McpInvocationContext,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        let idempotency_key = str_field(&args, "client_request_id").map(|req_id| {
            idempotency_scope_key(ctx.caller_conversation_id, "thread_launch", req_id)
        });
        if let Some(scope_key) = idempotency_key.as_deref()
            && let Some(receipt) = McpIdempotencyReceipt::find(pool, scope_key)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?
            && let Ok(cached) = serde_json::from_str::<Value>(&receipt.response_json)
        {
            return Ok(cached);
        }

        let scratch = args
            .get("scratch")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let project_id = match str_field(&args, "project_id") {
            Some(raw) => Some(
                Uuid::parse_str(raw)
                    .map_err(|_| OrchestrationError::BadRequest("invalid project_id".into()))?,
            ),
            None if scratch => None,
            None => resolve_conversation_project_id(pool, ctx.caller_conversation_id).await,
        };
        if !scratch && project_id.is_none() {
            return Err(OrchestrationError::BadRequest(
                "project_id is required unless scratch=true".into(),
            ));
        }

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

        let workspace_strategy = parse_workspace_strategy(args.get("workspace_strategy"))?;
        let req_runtime = str_field(&args, "runtime_mode").and_then(RuntimeModeRank::parse_str);
        let req_interaction =
            str_field(&args, "interaction_mode").and_then(InteractionModeRank::parse_str);
        let effective_mode_limit = ctx.mode_limit.clamp(req_runtime, req_interaction);
        let attachment_paths: Vec<String> = args
            .get("attachment_paths")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        let launched = self
            .launcher
            .launch_top_level_thread(ThreadLaunchSpec {
                caller_conversation_id: ctx.caller_conversation_id,
                title: str_field(&args, "title").map(str::to_string),
                message: str_field(&args, "message").map(str::to_string),
                attachment_paths,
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
                    options: parse_string_map(target.get("options")),
                    project_id,
                    scratch,
                    workspace_strategy,
                    effective_mode_limit,
                    requested_runtime_mode: req_runtime,
                },
            })
            .await?;

        let response = json!({
            "conversation_id": launched.conversation_id,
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
        });

        if let Some(scope_key) = idempotency_key.as_deref()
            && let Ok(raw) = serde_json::to_string(&response)
        {
            let _ = McpIdempotencyReceipt::put(pool, scope_key, "thread_launch", &raw).await;
        }
        Ok(response)
    }

    pub(super) async fn create_threads(
        &self,
        ctx: &McpInvocationContext,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        let items = args
            .get("threads")
            .and_then(Value::as_array)
            .ok_or_else(|| OrchestrationError::BadRequest("threads array is required".into()))?;
        if items.is_empty() || items.len() > 16 {
            return Err(OrchestrationError::BadRequest(
                "threads must contain between 1 and 16 entries".into(),
            ));
        }
        let mut results = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            match self.thread_launch(ctx, item.clone()).await {
                Ok(launched) => results.push(json!({
                    "index": index,
                    "ok": true,
                    "thread": launched,
                })),
                Err(error) => results.push(json!({
                    "index": index,
                    "ok": false,
                    "error": {
                        "code": error.code(),
                        "message": error.to_string(),
                    }
                })),
            }
        }
        Ok(json!({ "results": results }))
    }

    pub(super) async fn thread_list(&self, args: Value) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        let limit = args
            .get("limit")
            .and_then(Value::as_i64)
            .unwrap_or(30)
            .clamp(1, 100);
        let project_filter = str_field(&args, "project_id").and_then(|s| Uuid::parse_str(s).ok());
        let parent_filter =
            str_field(&args, "parent_conversation_id").and_then(|s| Uuid::parse_str(s).ok());
        let status_filter = str_field(&args, "status").map(str::to_ascii_lowercase);
        let query_filter = str_field(&args, "query").map(str::to_ascii_lowercase);

        let sessions: Vec<Session> = sqlx::query_as(
            r#"SELECT s.* FROM sessions s
               LEFT JOIN workspaces w ON w.id = s.workspace_id
               WHERE s.deleted_at IS NULL
                 AND (?1 IS NULL OR w.project_id = ?1)
                 AND (?2 IS NULL OR s.parent_session_id = ?2)
               ORDER BY s.updated_at DESC
               LIMIT ?3"#,
        )
        .bind(project_filter)
        .bind(parent_filter)
        .bind(limit)
        .fetch_all(pool)
        .await
        .map_err(|e| OrchestrationError::Internal(e.to_string()))?;

        let mut threads = Vec::new();
        for session in sessions {
            let status_str = format!("{:?}", session.status).to_ascii_lowercase();
            if let Some(ref wanted) = status_filter
                && !status_str.contains(wanted)
            {
                continue;
            }
            if let Some(ref q) = query_filter {
                let title = session.name.as_deref().unwrap_or("").to_ascii_lowercase();
                if !title.contains(q) && !session.id.to_string().contains(q) {
                    continue;
                }
            }
            threads.push(json!({
                "conversation_id": session.id,
                "link": conversation_link(session.id, None),
                "workspace_id": session.workspace_id,
                "parent_conversation_id": session.parent_session_id,
                "agent_id": session.agent_id,
                "title": session.name,
                "status": session.status,
                "created_at": session.created_at,
                "updated_at": session.updated_at,
            }));
        }
        Ok(json!({ "threads": threads }))
    }

    pub(super) async fn thread_read(&self, args: Value) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        let conversation_id = parse_required_uuid(&args, "conversation_id")?;
        let summary = DbConversationSummary::find_by_id(pool, conversation_id)
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?
            .ok_or_else(|| {
                OrchestrationError::NotFound(format!("conversation {conversation_id} not found"))
            })?;

        let max_chars = args
            .get("max_chars")
            .and_then(Value::as_u64)
            .unwrap_or(16_000)
            .clamp(256, 65_536) as usize;
        let history = read_history_page(
            pool,
            conversation_id,
            &delegation_proto::SessionHistoryRequest {
                item_id: None,
                after_item_id: None,
                text_offset: None,
                max_chars: Some(max_chars),
                history_revision: None,
                item_ids: Vec::new(),
            },
        )
        .await
        .ok();

        let workspace = if summary.workspace_id.is_nil() {
            None
        } else {
            Workspace::find_by_id(pool, summary.workspace_id)
                .await
                .ok()
                .flatten()
        };
        let delegation =
            ConversationDelegationRecord::find_by_child_conversation(pool, conversation_id)
                .await
                .ok()
                .flatten();
        let children = ConversationDelegationRecord::list_for_parent(pool, conversation_id)
            .await
            .unwrap_or_default();
        let pending = self.pending_permissions.list_entries(conversation_id).await;
        let pending_questions = self
            .companion_memory
            .list_pending_questions(conversation_id)
            .await;

        Ok(json!({
            "conversation_id": conversation_id,
            "link": conversation_link(conversation_id, None),
            "title": summary.title,
            "agent_id": summary.agent_id,
            "workspace_id": summary.workspace_id,
            "project_id": workspace.as_ref().map(|w| w.project_id),
            "branch": workspace.as_ref().map(|w| &w.branch),
            "worktree_path": workspace.as_ref().and_then(|w| w.container_ref.as_deref()),
            "delegation": delegation,
            "children": children,
            "pending_requests": pending,
            "pending_questions": pending_questions,
            "history": history,
        }))
    }

    pub(super) async fn thread_send(
        &self,
        ctx: &McpInvocationContext,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        let conversation_id = parse_required_uuid(&args, "conversation_id")?;
        let message = str_field(&args, "message")
            .filter(|m| !m.trim().is_empty())
            .ok_or_else(|| OrchestrationError::BadRequest("message is required".into()))?;

        // Protect delegated children from misuse (parity with T3Code orchestration rule).
        if let Some(delegation) =
            ConversationDelegationRecord::find_by_child_conversation(pool, conversation_id)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?
            && !delegation.is_terminal()
        {
            return Err(OrchestrationError::Conflict(
                "cannot thread_send to an active delegated child; use pending_request or launch a new delegate_task"
                    .into(),
            ));
        }

        let op_id = str_field(&args, "client_request_id")
            .and_then(|s| Uuid::parse_str(s).ok())
            .unwrap_or_else(Uuid::new_v4);
        let control = ScopedConversationControl::new(self.context.clone());
        let mode = str_field(&args, "mode").unwrap_or("enqueue");
        if mode == "steer"
            && let Ok(Some(conv)) = ConversationRecord::find_by_id(pool, conversation_id).await
            && let Some(active_turn_id) = conv.active_turn_id
            && let Ok(receipt) = control
                .steer_authorized(
                    conversation_id,
                    op_id,
                    active_turn_id,
                    message,
                    json!({
                        "kind": "orchestration",
                        "caller_conversation_id": ctx.caller_conversation_id,
                    }),
                )
                .await
        {
            return Ok(json!({
                "conversation_id": conversation_id,
                "link": conversation_link(conversation_id, None),
                "steered": true,
                "steering_id": receipt.steering_id,
                "turn_id": active_turn_id,
                "status": format!("{:?}", receipt.status),
            }));
        }

        let submission = control
            .submit_text(
                conversation_id,
                &conversation_id.to_string(),
                &op_id.to_string(),
                message,
            )
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
        Ok(json!({
            "conversation_id": conversation_id,
            "link": conversation_link(conversation_id, None),
            "steered": false,
            "input_id": submission.input.id,
            "turn_id": submission.turn.as_ref().map(|t| t.turn_id),
            "status": format!("{:?}", submission.input.status),
        }))
    }

    pub(in crate::orchestration) async fn thread_wait(
        &self,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        let ids: Vec<Uuid> = args
            .get("conversation_ids")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                OrchestrationError::BadRequest("conversation_ids array is required".into())
            })?
            .iter()
            .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
            .collect();
        if ids.is_empty() {
            return Err(OrchestrationError::BadRequest(
                "at least one valid conversation_id is required".into(),
            ));
        }
        let timeout_ms = args
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(30_000)
            .clamp(100, 60_000);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let control = ScopedConversationControl::new(self.context.clone());

        loop {
            // Fresh receivers skip the queued burst. Earlier commits are visible
            // to this snapshot, and later wakes queue while we read every id.
            let commits = self.context.event_publisher.subscribe_conversation_wakes();
            let agent_events = self.pending_permissions.thread_wakes.subscribe();

            let mut snapshots = Vec::with_capacity(ids.len());
            let mut any_ready = false;
            for &id in &ids {
                let pending = self.pending_permissions.list_entries(id).await;
                let pending_questions = self.companion_memory.list_pending_questions(id).await;
                let wait = control.wait(id, &id.to_string(), None, None).await.ok();
                let ready = !pending.is_empty()
                    || !pending_questions.is_empty()
                    || wait.as_ref().is_some_and(|w| w.ready);
                if ready {
                    any_ready = true;
                }
                snapshots.push(json!({
                    "conversation_id": id,
                    "link": conversation_link(id, None),
                    "ready": ready,
                    "turn_status": wait.as_ref().and_then(|w| w.turn_status.clone()),
                    "pending_requests": pending,
                    "pending_questions": pending_questions,
                }));
            }
            let now = Instant::now();
            if any_ready || now >= deadline {
                return Ok(json!({
                    "timed_out": !any_ready,
                    "threads": snapshots,
                }));
            }
            #[cfg(test)]
            self.waiting.notify_one();
            let fallback = tokio::time::sleep_until(deadline.min(now + self.wait_poll_interval));
            tokio::select! {
                _ = wait_for_thread_wake(commits, &ids) => {}
                _ = wait_for_thread_wake(Some(agent_events), &ids) => {}
                _ = self.companion_memory.wait_for_question(&ids) => {}
                _ = fallback => {}
            }
            #[cfg(test)]
            self.rechecking.notify_one();
        }
    }

    pub(super) async fn thread_interrupt(&self, args: Value) -> Result<Value, OrchestrationError> {
        let conversation_id = parse_required_uuid(&args, "conversation_id")?;
        let reason = str_field(&args, "reason")
            .unwrap_or("interrupted via thread_interrupt")
            .to_string();
        self.launcher.preparations.cancel(conversation_id).await;
        let service = ConversationSessionService::new(self.context.clone());
        service
            .cancel_turn(conversation_id, Some(reason))
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
        Ok(json!({
            "conversation_id": conversation_id,
            "link": conversation_link(conversation_id, None),
            "interrupted": true,
        }))
    }

    pub(super) async fn thread_transfer(
        &self,
        _ctx: &McpInvocationContext,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        let action = str_field(&args, "action")
            .ok_or_else(|| OrchestrationError::BadRequest("action is required".into()))?;
        let source_id = parse_required_uuid(&args, "source_conversation_id")?;

        match action {
            "fork" => {
                let target_agent_id = match str_field(&args, "agent_id") {
                    Some(raw) => Some(
                        AgentId::parse(raw)
                            .map_err(|e| OrchestrationError::BadRequest(e.to_string()))?,
                    ),
                    None => None,
                };
                let (forked_id, copied_turns) = fork_visible_conversation(
                    pool,
                    ForkVisibleConversation {
                        source_id,
                        until_turn_id: None,
                        target_agent_id,
                        target_provider_instance_id: str_field(&args, "provider_instance_id")
                            .map(str::to_string),
                    },
                )
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
                Ok(json!({
                    "action": "fork",
                    "source_conversation_id": source_id,
                    "conversation_id": forked_id,
                    "copied_turns": copied_turns,
                    "link": conversation_link(forked_id, None),
                }))
            }
            "merge_back" => {
                let target_id = parse_required_uuid(&args, "target_conversation_id")?;
                let summary = match str_field(&args, "summary") {
                    Some(text) if !text.trim().is_empty() => text.to_string(),
                    _ => {
                        let page = read_history_page(
                            pool,
                            source_id,
                            &delegation_proto::SessionHistoryRequest {
                                item_id: None,
                                after_item_id: None,
                                text_offset: None,
                                max_chars: Some(8_000),
                                history_revision: None,
                                item_ids: Vec::new(),
                            },
                        )
                        .await
                        .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
                        page.items
                            .last()
                            .map(|item| item.text.clone())
                            .unwrap_or_else(|| "(empty source conversation)".to_string())
                    }
                };
                let payload = format!(
                    "[Merged summary from {}]\n\n{}",
                    conversation_link(source_id, None),
                    summary
                );
                let control = ScopedConversationControl::new(self.context.clone());
                let sub = control
                    .submit_text(
                        target_id,
                        &target_id.to_string(),
                        &Uuid::new_v4().to_string(),
                        &payload,
                    )
                    .await
                    .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
                Ok(json!({
                    "action": "merge_back",
                    "source_conversation_id": source_id,
                    "target_conversation_id": target_id,
                    "target_link": conversation_link(target_id, None),
                    "input_id": sub.input.id,
                }))
            }
            other => Err(OrchestrationError::BadRequest(format!(
                "unsupported thread_transfer action '{other}'"
            ))),
        }
    }

    pub(super) async fn project_list(&self, args: Value) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        let query = str_field(&args, "query").map(str::to_ascii_lowercase);
        let projects = Project::find_all(pool)
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
        let filtered: Vec<Value> = projects
            .into_iter()
            .filter(|p| {
                query.as_deref().is_none_or(|q| {
                    p.name.to_ascii_lowercase().contains(q)
                        || p.root_path.to_ascii_lowercase().contains(q)
                })
            })
            .map(|p| {
                json!({
                    "project_id": p.id,
                    "name": p.name,
                    "root_path": p.root_path,
                    "is_git": p.is_git,
                    "default_main_branch": p.default_main_branch,
                })
            })
            .collect();
        Ok(json!({ "projects": filtered }))
    }

    pub(super) async fn project_read(&self, args: Value) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        let project_id = parse_required_uuid(&args, "project_id")?;
        let project = Project::find_by_id(pool, project_id)
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?
            .ok_or_else(|| {
                OrchestrationError::NotFound(format!("project {project_id} not found"))
            })?;
        let repos = ProjectRepo::find_repos_for_project(pool, project_id)
            .await
            .unwrap_or_default();
        let workspaces = Workspace::fetch_by_project_id(pool, project_id)
            .await
            .unwrap_or_default();
        Ok(json!({
            "project_id": project.id,
            "name": project.name,
            "root_path": project.root_path,
            "is_git": project.is_git,
            "default_main_branch": project.default_main_branch,
            "repos": repos.into_iter().map(|r| json!({
                "id": r.id,
                "name": r.name,
                "path": r.path,
                "setup_script": r.setup_script,
            })).collect::<Vec<_>>(),
            "workspaces": workspaces.into_iter().map(|w| json!({
                "workspace_id": w.id,
                "branch": w.branch,
                "use_worktree": w.use_worktree,
                "container_ref": w.container_ref,
                "archived": w.archived,
            })).collect::<Vec<_>>(),
        }))
    }

    pub(super) async fn project_create(&self, args: Value) -> Result<Value, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        let raw_path = str_field(&args, "root_path")
            .ok_or_else(|| OrchestrationError::BadRequest("root_path is required".into()))?;
        let path = PathBuf::from(raw_path);
        if !path.is_dir() {
            return Err(OrchestrationError::BadRequest(format!(
                "directory '{}' does not exist",
                path.display()
            )));
        }
        let canonical = tokio::fs::canonicalize(&path).await.unwrap_or(path);
        let root_str = canonical.to_string_lossy().into_owned();
        if let Some(existing) = Project::find_any_by_root_path(pool, &root_str)
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?
        {
            return Ok(json!({
                "project_id": existing.id,
                "name": existing.name,
                "root_path": existing.root_path,
                "existing": true,
            }));
        }
        let name = str_field(&args, "name")
            .map(str::to_string)
            .or_else(|| {
                canonical
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "project".to_string());
        let project_id = Uuid::new_v4();
        let created = Project::create(
            pool,
            &CreateProject {
                name: name.clone(),
                root_path: root_str.clone(),
                parent_project_id: None,
                repositories: Vec::new(),
            },
            project_id,
        )
        .await
        .map_err(|e| OrchestrationError::Internal(e.to_string()))?;

        // Attach git repo automatically if `.git` is present.
        if canonical.join(".git").exists() {
            let _ = ProjectRepo::add_repo_to_project(pool, project_id, &root_str, &name).await;
        }
        if let Some(branch) = str_field(&args, "default_main_branch") {
            let _ = Project::update(
                pool,
                project_id,
                &db::models::project::UpdateProject {
                    name: None,
                    default_main_branch: Some(branch.to_string()),
                },
            )
            .await;
        }
        Ok(json!({
            "project_id": created.id,
            "name": created.name,
            "root_path": created.root_path,
            "existing": false,
        }))
    }

    pub(super) async fn project_clone(&self, args: Value) -> Result<Value, OrchestrationError> {
        let repo_url = str_field(&args, "repo_url")
            .ok_or_else(|| OrchestrationError::BadRequest("repo_url is required".into()))?;
        let dest = str_field(&args, "destination_path")
            .ok_or_else(|| OrchestrationError::BadRequest("destination_path is required".into()))?;
        let mut cmd = tokio::process::Command::new("git");
        cmd.arg("clone");
        if let Some(branch) = str_field(&args, "branch") {
            cmd.args(["--branch", branch]);
        }
        cmd.arg(repo_url).arg(dest);
        let output = cmd
            .output()
            .await
            .map_err(|e| OrchestrationError::Internal(format!("git clone failed: {e}")))?;
        if !output.status.success() {
            return Err(OrchestrationError::BadRequest(format!(
                "git clone failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        self.project_create(json!({
            "root_path": dest,
            "name": args.get("name"),
            "default_main_branch": args.get("branch"),
        }))
        .await
    }

    pub(super) async fn pending_request(
        &self,
        ctx: &McpInvocationContext,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        let action = str_field(&args, "action")
            .ok_or_else(|| OrchestrationError::BadRequest("action is required".into()))?;
        let conversation_id = parse_required_uuid(&args, "conversation_id")?;

        match action {
            "read" => {
                let permissions = self.pending_permissions.list_entries(conversation_id).await;
                let questions = self
                    .companion_memory
                    .list_pending_questions(conversation_id)
                    .await;
                Ok(json!({
                    "conversation_id": conversation_id,
                    "link": conversation_link(conversation_id, None),
                    "permissions": permissions,
                    "questions": questions,
                }))
            }
            "respond" => {
                let request_id = str_field(&args, "request_id").ok_or_else(|| {
                    OrchestrationError::BadRequest("request_id is required for respond".into())
                })?;

                // First check if this is a pending `ask_user_question`.
                if let Some(answers) = args.get("answers")
                    && self
                        .companion_memory
                        .answer_question(request_id, conversation_id, answers.clone())
                        .await
                        .is_ok()
                {
                    let _ = ConversationDelegationRecord::resume_running(
                        &self.context.deployment.db().pool,
                        conversation_id,
                    )
                    .await;
                    return Ok(json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                        "resolved": true,
                        "kind": "question",
                    }));
                }

                // Otherwise handle a pending AgentPermissionRequest.
                let decision = str_field(&args, "decision").unwrap_or("escalate");
                let requesting_approval = matches!(decision, "allow_once" | "allow_always")
                    || args.get("option_id").is_some();

                // Mode Ceiling guard: parent cannot auto-approve beyond its own mode limit.
                if decision == "escalate"
                    || (requesting_approval && !ctx.mode_limit.allows_auto_approval())
                {
                    return Ok(json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                        "resolved": false,
                        "escalated_to_user": true,
                        "reason": if decision == "escalate" {
                            "explicitly escalated to user"
                        } else {
                            "caller mode_limit does not allow auto-approving permission requests; escalated to human UI"
                        },
                    }));
                }

                let req = self
                    .pending_permissions
                    .find_request(conversation_id, request_id)
                    .await
                    .ok_or_else(|| {
                        OrchestrationError::NotFound(format!(
                            "pending permission '{request_id}' not found on conversation {conversation_id}"
                        ))
                    })?;

                let option_id = if let Some(explicit) = str_field(&args, "option_id") {
                    Some(explicit.to_string())
                } else {
                    let wanted_kind = match decision {
                        "allow_once" => AgentPermissionOptionKind::AllowOnce,
                        "allow_always" => AgentPermissionOptionKind::AllowAlways,
                        "reject_once" => AgentPermissionOptionKind::RejectOnce,
                        "reject_always" => AgentPermissionOptionKind::RejectAlways,
                        other => {
                            return Err(OrchestrationError::BadRequest(format!(
                                "invalid decision '{other}'"
                            )));
                        }
                    };
                    req.options
                        .iter()
                        .find(|opt| opt.kind == wanted_kind)
                        .map(|opt| opt.id.clone())
                };

                let response = match option_id {
                    Some(option_id) => AgentPermissionResponse::selected(option_id),
                    None => AgentPermissionResponse::Cancelled,
                };
                let service = ConversationSessionService::new(self.context.clone());
                service
                    .respond_permission(conversation_id, request_id.to_string(), response)
                    .await
                    .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
                self.pending_permissions
                    .remove(conversation_id, request_id)
                    .await;
                let _ = ConversationDelegationRecord::resume_running(
                    &self.context.deployment.db().pool,
                    conversation_id,
                )
                .await;

                Ok(json!({
                    "conversation_id": conversation_id,
                    "request_id": request_id,
                    "resolved": true,
                    "kind": "permission",
                    "decision": decision,
                }))
            }
            other => Err(OrchestrationError::BadRequest(format!(
                "unsupported pending_request action '{other}'"
            ))),
        }
    }

    pub(super) async fn find_delegation_by_args(
        &self,
        args: &Value,
    ) -> Result<ConversationDelegationRecord, OrchestrationError> {
        let pool = &self.context.deployment.db().pool;
        if let Some(run_id) = str_field(args, "run_id") {
            return ConversationDelegationRecord::find_by_run_id(pool, run_id)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?
                .ok_or_else(|| OrchestrationError::NotFound(format!("run '{run_id}' not found")));
        }
        if let Some(child_raw) = str_field(args, "child_conversation_id") {
            let child_id = Uuid::parse_str(child_raw).map_err(|_| {
                OrchestrationError::BadRequest("invalid child_conversation_id".into())
            })?;
            return ConversationDelegationRecord::find_by_child_conversation(pool, child_id)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?
                .ok_or_else(|| {
                    OrchestrationError::NotFound(format!(
                        "no delegation found for child_conversation_id {child_id}"
                    ))
                });
        }
        Err(OrchestrationError::BadRequest(
            "either run_id or child_conversation_id is required".into(),
        ))
    }

    pub(super) async fn serialize_delegation_record(&self, record: &ConversationDelegationRecord) -> Value {
        let pending = self
            .pending_permissions
            .list_entries(record.child_conversation_id)
            .await;
        json!({
            "run_id": record.run_id,
            "parent_conversation_id": record.parent_conversation_id,
            "child_conversation_id": record.child_conversation_id,
            "link": conversation_link(
                record.child_conversation_id,
                record.target_environment_id.as_deref()
            ),
            "project_id": record.target_project_id,
            "workspace_id": record.target_workspace_id,
            "agent_id": record.agent_id,
            "provider_instance_id": record.provider_instance_id,
            "model": record.model,
            "role": record.role,
            "isolation": record.isolation,
            "mode": record.mode,
            "completion_wake": record.completion_wake,
            "status": record.status,
            "preparation_stage": record.preparation_stage,
            "worktree_path": record.worktree_path,
            "branch": record.branch,
            "result_summary": record.result_summary,
            "error_code": record.error_code,
            "error_message": record.error_message,
            "pending_requests": pending,
            "created_at": record.created_at,
            "finished_at": record.finished_at,
            "delivered_at": record.delivered_at,
        })
    }

    /// Resolve a session's effective mode limit from:
    /// 1. Explicit `base_limit` (e.g., token ceiling or incoming remote header)
    /// 2. Live `AgentRuntime` session state (active ACP `current_mode` / mode `config_options`
    ///    and connection `auto_approve_mode`)
    /// 3. Persisted SQLite delegation ceiling (if this session is itself a delegated child)
    pub async fn resolve_caller_mode_limit(
        &self,
        conversation_id: Uuid,
        base_limit: OrchestrationModeLimit,
    ) -> OrchestrationModeLimit {
        let session_id = AgentSessionId::from(conversation_id);
        let controls = self.runtime.retained_session_controls(session_id).await;
        let auto_approve = self.runtime.session_auto_approve_mode(session_id).await;
        let pool = &self.context.deployment.db().pool;
        resolve_caller_mode_limit_with_pool(
            pool,
            conversation_id,
            base_limit,
            controls.as_ref(),
            auto_approve,
        )
        .await
    }

    /// Lookup live parent connection id if connected.
    pub async fn live_connection_id(&self, conversation_id: Uuid) -> Option<String> {
        self.runtime
            .live_connection_id(AgentSessionId::from(conversation_id))
            .await
            .map(|id| id.to_string())
    }

    /// Cancel an active delegation by its `child_conversation_id` (used by Host UI `delegation_cancel`).
    pub async fn cancel_child_conversation(&self, child_conversation_id: Uuid, reason: &str) {
        let pool = &self.context.deployment.db().pool;
        let Ok(Some(record)) =
            ConversationDelegationRecord::find_by_child_conversation(pool, child_conversation_id)
                .await
        else {
            return;
        };
        if record.is_terminal() {
            return;
        }
        self.launcher
            .preparations
            .cancel(child_conversation_id)
            .await;
        if let Some(ref remote_env) = record.target_environment_id {
            if let Some(forwarder) = self.current_remote_forwarder() {
                let mode_limit = OrchestrationModeLimit {
                    max_runtime_mode: RuntimeModeRank::from_i64(record.max_runtime_mode),
                    max_interaction_mode: InteractionModeRank::from_i64(
                        record.max_interaction_mode,
                    ),
                };
                let _ = forwarder
                    .forward_tool_call(
                        remote_env,
                        "task_cancel",
                        json!({
                            "run_id": record.run_id,
                            "reason": reason,
                        }),
                        mode_limit,
                    )
                    .await;
            }
        } else {
            let _ = ConversationSessionService::new(self.context.clone())
                .cancel_turn(child_conversation_id, Some(reason.to_string()))
                .await;
            if let Some(ws_id) = record.target_workspace_id
                && record.status == "preparing"
            {
                let _ = rollback_prepared_workspace(&self.context, ws_id).await;
            }
        }
        let updated = ConversationDelegationRecord::finish(
            pool,
            &record.run_id,
            "cancelled",
            None,
            Some("cancelled"),
            Some(reason),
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
}


/// Recursively append `?env=<env_id>` to any `dimo://conversation/<id>` deep
/// links returned by a remote Host so links open on the right environment.
pub(super) fn annotate_remote_links(value: &mut Value, env_id: &str) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(link)) = map.get_mut("link")
                && link.starts_with("dimo://conversation/")
                && !link.contains("?env=")
            {
                link.push_str(&format!("?env={env_id}"));
            }
            for child in map.values_mut() {
                annotate_remote_links(child, env_id);
            }
        }
        Value::Array(items) => {
            for item in items {
                annotate_remote_links(item, env_id);
            }
        }
        _ => {}
    }
}

pub(super) fn requires_delegation_permission(name: &str) -> bool {
    matches!(
        name,
        "delegate_task"
            | "task_cancel"
            | "thread_launch"
            | "create_threads"
            | "thread_send"
            | "thread_interrupt"
            | "thread_transfer"
            | "project_create"
            | "project_clone"
            | "pending_request"
            | "worktree_switch"
    )
}

pub(super) fn extract_environment_id(args: &Value) -> Option<String> {
    let direct = args
        .get("environment_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "local");
    if let Some(env) = direct {
        return Some(env.to_string());
    }
    args.get("target")
        .and_then(|t| t.get("environment_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "local")
        .map(str::to_string)
}

pub(super) fn str_field<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

pub(super) fn parse_required_uuid(args: &Value, key: &str) -> Result<Uuid, OrchestrationError> {
    let raw = str_field(args, key)
        .ok_or_else(|| OrchestrationError::BadRequest(format!("{key} is required")))?;
    Uuid::parse_str(raw)
        .map_err(|_| OrchestrationError::BadRequest(format!("invalid UUID for {key}")))
}

pub(super) fn parse_string_map(value: Option<&Value>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(obj) = value.and_then(Value::as_object) else {
        return map;
    };
    for (k, v) in obj {
        if let Some(s) = v.as_str() {
            map.insert(k.clone(), s.to_string());
        } else if v.is_boolean() || v.is_number() {
            map.insert(k.clone(), v.to_string());
        }
    }
    map
}

pub(super) fn parse_workspace_strategy(
    value: Option<&Value>,
) -> Result<WorkspaceLaunchStrategy, OrchestrationError> {
    let Some(obj) = value.and_then(Value::as_object) else {
        return Ok(WorkspaceLaunchStrategy::Root);
    };
    match obj.get("kind").and_then(Value::as_str).unwrap_or("root") {
        "root" => Ok(WorkspaceLaunchStrategy::Root),
        "worktree" => Ok(WorkspaceLaunchStrategy::Worktree {
            base_ref: obj
                .get("base_ref")
                .and_then(Value::as_str)
                .map(str::to_string),
            branch: obj
                .get("branch")
                .and_then(Value::as_str)
                .map(str::to_string),
            start_from_origin: obj
                .get("start_from_origin")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        "existing_worktree" => {
            let path = obj
                .get("worktree_path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    OrchestrationError::BadRequest(
                        "workspace_strategy.worktree_path is required for existing_worktree".into(),
                    )
                })?;
            Ok(WorkspaceLaunchStrategy::ExistingWorktree {
                worktree_path: PathBuf::from(path),
            })
        }
        other => Err(OrchestrationError::BadRequest(format!(
            "unsupported workspace_strategy.kind '{other}'"
        ))),
    }
}

pub(super) async fn compute_delegation_depth(
    pool: &sqlx::SqlitePool,
    conversation_id: Uuid,
) -> Result<u32, OrchestrationError> {
    let mut depth = 0u32;
    let mut cursor = conversation_id;
    let mut visited = std::collections::HashSet::new();
    while visited.insert(cursor) && depth < 16 {
        let parent: Option<Uuid> =
            sqlx::query_scalar("SELECT parent_session_id FROM sessions WHERE id = ?")
                .bind(cursor)
                .fetch_optional(pool)
                .await
                .map_err(|e| OrchestrationError::Internal(e.to_string()))?
                .flatten();
        let Some(parent_id) = parent else {
            break;
        };
        depth += 1;
        cursor = parent_id;
    }
    Ok(depth)
}

pub(crate) async fn resolve_caller_mode_limit_with_pool(
    pool: &sqlx::SqlitePool,
    conversation_id: Uuid,
    base_limit: OrchestrationModeLimit,
    controls: Option<&agents::AgentSessionControlsSnapshot>,
    auto_approve: Option<agents::AgentAutoApproveMode>,
) -> OrchestrationModeLimit {
    let persisted = ConversationDelegationRecord::find_by_child_conversation(pool, conversation_id)
        .await
        .ok()
        .flatten()
        .map(|record| OrchestrationModeLimit {
            max_runtime_mode: RuntimeModeRank::from_i64(record.max_runtime_mode),
            max_interaction_mode: InteractionModeRank::from_i64(record.max_interaction_mode),
        });
    resolve_caller_mode_limit_from_state(base_limit, controls, auto_approve, persisted)
}

pub(crate) fn resolve_caller_mode_limit_from_state(
    base_limit: OrchestrationModeLimit,
    controls: Option<&agents::AgentSessionControlsSnapshot>,
    auto_approve: Option<agents::AgentAutoApproveMode>,
    persisted: Option<OrchestrationModeLimit>,
) -> OrchestrationModeLimit {
    let mut limit = base_limit;
    let live_mode = controls.and_then(crate::mode_limit::extract_live_mode_from_controls);

    if let Some((ref mode_id, _)) = live_mode
        && InteractionModeRank::parse_str(mode_id) == Some(InteractionModeRank::Plan)
    {
        limit = limit.intersect(OrchestrationModeLimit::plan_only());
    }

    if auto_approve.is_some() || live_mode.is_some() {
        let host_auto_approve_full = auto_approve.is_some_and(|mode| {
            matches!(
                mode,
                agents::AgentAutoApproveMode::Yolo | agents::AgentAutoApproveMode::AllowAlways
            )
        });
        let live_mode_is_highest = live_mode.as_ref().is_some_and(|(mode_id, label)| {
            agents::score_highest_permission_mode(mode_id, label).is_some()
        });
        let live_runtime_rank = if host_auto_approve_full || live_mode_is_highest {
            RuntimeModeRank::FullAccess
        } else {
            RuntimeModeRank::ApprovalRequired
        };
        limit = limit.intersect(OrchestrationModeLimit {
            max_runtime_mode: live_runtime_rank,
            max_interaction_mode: InteractionModeRank::Default,
        });
    }

    if let Some(persisted_limit) = persisted {
        limit = limit.intersect(persisted_limit);
    }

    limit
}


#[tokio::test(start_paused = true)]
async fn thread_wake_rechecks_on_lag_and_leaves_closed_channels_to_the_timer() {
    let ids = [Uuid::new_v4()];
    let (sender, lagged) = tokio::sync::broadcast::channel(1);
    sender.send(ids[0]).unwrap();
    sender.send(Uuid::new_v4()).unwrap();
    let closed = sender.subscribe();
    drop(sender);

    let interval = Duration::from_secs(1);
    tokio::time::timeout(interval, wait_for_thread_wake(Some(lagged), &ids))
        .await
        .expect("lag may hide a watched wake");
    for wakes in [Some(closed), None] {
        assert!(
            tokio::time::timeout(interval, wait_for_thread_wake(wakes, &ids))
                .await
                .is_err()
        );
    }
}
