use agents::{
    AgentAvailableCommand, AgentSessionConfigOption, AgentSessionControlsSnapshot, AgentSessionId,
    conversation::{
        AcpCapabilitySnapshot, ConversationBundlePayload, ConversationEvent, ConversationRowPage,
        ConversationSessionGoal, ConversationSessionModes, ConversationTimeline, MessageTurn,
        SessionStats,
    },
};
use application::ApplicationError;
use conversations::{
    CONVERSATION_PROJECTION_VERSION, ConversationBundleError, ConversationForkResult,
    ConversationImportResult, ConversationProjector, ConversationRelationControl,
    CreateConversationRelation, ForkVisibleConversation, OPEN_TIMELINE_ROW_LIMIT,
    ensure_legacy_jsonl_migrated_on_pool, export_conversation_bundle, fork_visible_conversation,
    import_conversation_bundle, preview_checkpoint_file_changes, render_html, render_markdown,
    session_stats_with_usage_snapshot,
};
use db::models::{
    conversation::{ConversationAgentBindingRecord, DbConversationSummary},
    workspace_host_store::WorkspaceHostStore,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostConversationDetail {
    pub summary: DbConversationSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<MessageTurn>,
    pub timeline: ConversationTimeline,
    #[serde(default)]
    pub turns_offset: u32,
    #[serde(default)]
    pub turns_total: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_hash: Option<String>,
    #[serde(default)]
    pub user_turns_before_offset: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_binding: Option<HostConversationActiveBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_turn: Option<HostConversationCurrentTurn>,
    pub projection_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_stats: Option<SessionStats>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_flight_user_turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_modes: Option<ConversationSessionModes>,
    #[serde(default)]
    pub session_config_options: Vec<AgentSessionConfigOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_commands: Option<Vec<AgentAvailableCommand>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_goal: Option<ConversationSessionGoal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub async_tasks: Vec<agents::AsyncTaskRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_suggestion: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<conversations::collaboration::ConversationPersonaView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostConversationActiveBinding {
    pub id: Uuid,
    pub agent_type: String,
    pub working_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_session_id: Option<String>,
    pub status: String,
    pub capabilities: AcpCapabilitySnapshot,
    #[serde(default)]
    pub delegation_mcp_delivered: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostConversationCurrentTurn {
    pub id: Uuid,
    pub ordinal: i64,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_preview: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationIdArgs {
    #[serde(alias = "sessionId", alias = "session_id", alias = "conversation_id")]
    conversation_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationTouchArgs {
    #[serde(alias = "sessionId", alias = "session_id", alias = "conversation_id")]
    conversation_id: String,
    /// `Some` registers or forgets the on-screen surface. `None` is one bump.
    #[serde(default)]
    watch: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationEnsureSessionControlsArgs {
    #[serde(alias = "sessionId", alias = "session_id", alias = "conversation_id")]
    conversation_id: String,
    #[serde(default)]
    reload: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationGoalControlArgs {
    #[serde(alias = "sessionId", alias = "session_id", alias = "conversation_id")]
    conversation_id: String,
    action: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationStopAsyncTaskArgs {
    #[serde(alias = "sessionId", alias = "session_id", alias = "conversation_id")]
    conversation_id: String,
    #[serde(alias = "task_id", alias = "asyncTaskId", alias = "async_task_id")]
    task_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TruncateArgs {
    #[serde(alias = "sessionId", alias = "session_id", alias = "conversation_id")]
    conversation_id: String,
    ordinal: i64,
    #[serde(default, alias = "restore_files")]
    restore_files: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationForkArgs {
    #[serde(alias = "sessionId", alias = "session_id", alias = "conversation_id")]
    conversation_id: String,
    #[serde(default, alias = "at_turn_id")]
    at_turn_id: Option<String>,
    #[serde(default)]
    _current_mode: Option<String>,
    #[serde(default, alias = "config_selection_json")]
    _config_selection_json: Option<String>,
    #[serde(
        default,
        alias = "target_agent_id",
        alias = "agentId",
        alias = "agent_id"
    )]
    target_agent_id: Option<String>,
    #[serde(
        default,
        alias = "target_provider_instance_id",
        alias = "providerInstanceId",
        alias = "provider_instance_id"
    )]
    target_provider_instance_id: Option<String>,
    #[serde(default, alias = "operation_id")]
    _operation_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventsSinceArgs {
    #[serde(alias = "sessionId", alias = "session_id", alias = "conversation_id")]
    conversation_id: String,
    #[serde(alias = "after_sequence")]
    after_sequence: i64,
    #[serde(default)]
    limit: Option<i64>,
}

impl ServerApplicationDomains {
    pub(crate) async fn conversation_detail(&self, args: Value) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct DetailArgs {
            #[serde(alias = "sessionId", alias = "session_id", alias = "conversation_id")]
            conversation_id: String,
            #[serde(default)]
            tail_turns: Option<u32>,
            #[serde(default)]
            from_index: Option<u32>,
        }
        let args: DetailArgs = parse(args)?;
        if args.tail_turns.is_some() && args.from_index.is_some() {
            return Err(ApplicationError::bad_request(
                "tailTurns and fromIndex are mutually exclusive",
            ));
        }
        let id = parse_uuid(&args.conversation_id)?;
        let row_limit = args
            .tail_turns
            .map(|turns| (turns as usize).saturating_mul(2).clamp(1, 500))
            .unwrap_or_else(|| {
                if args.from_index == Some(0) {
                    i64::MAX as usize
                } else {
                    OPEN_TIMELINE_ROW_LIMIT
                }
            });
        let store = self.workspace_host_store();
        let mut detail = load_conversation_detail(&store, id, row_limit).await?;
        if let Some(detail) = detail.as_mut() {
            {
                let projectors = self.conversations.row_projectors.lock().await;
                if let Some(entry) = projectors.get(&id)
                    && entry.db_cursor >= detail.timeline.last_sequence
                {
                    if entry.live_sequence > 0 {
                        detail.timeline.live_sequence = Some(entry.live_sequence);
                    }
                    if entry.has_unpersisted() {
                        for overlay in entry.unpersisted_overlay_rows() {
                            if let Some(existing) = detail
                                .timeline
                                .rows
                                .iter_mut()
                                .find(|row| row.row_id == overlay.row_id)
                            {
                                *existing = overlay;
                            } else {
                                detail.timeline.rows.push(overlay);
                            }
                        }
                    }
                }
            }
            if let Some(retained) = self
                .conversations
                .agent_runtime
                .retained_session_controls(AgentSessionId(id))
                .await
            {
                if retained.goal.is_some() || retained.goal_actions.is_some() {
                    let fallback_goal = detail
                        .session_goal
                        .as_ref()
                        .and_then(|goal| goal.goal.clone());
                    detail.session_goal = Some(ConversationSessionGoal {
                        goal: retained.goal.or(fallback_goal),
                        actions: retained.goal_actions,
                    });
                }
                detail.async_tasks = retained.async_tasks;
                detail.prompt_suggestion = retained.prompt_suggestion;
            }
        }
        serialize(detail)
    }

    pub(crate) async fn conversation_events_since(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: EventsSinceArgs = parse(args)?;
        let conversation_id = parse_uuid(&args.conversation_id)?;
        let _ = args.limit;
        let store = self.workspace_host_store();
        let _ = ensure_legacy_jsonl_migrated_on_pool(store.pool(), conversation_id).await;
        let (rows, last_sequence) =
            ConversationProjector::rows_since(store.pool(), conversation_id, args.after_sequence)
                .await
                .map_err(internal_error)?;
        serialize(ConversationRowPage {
            conversation_id,
            after_sequence: args.after_sequence,
            last_sequence,
            rows,
        })
    }

    pub(crate) async fn conversation_rows_since(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: EventsSinceArgs = parse(args)?;
        let conversation_id = parse_uuid(&args.conversation_id)?;
        let limit = args.limit.and_then(|v| usize::try_from(v).ok());
        let store = self.workspace_host_store();
        let _ = ensure_legacy_jsonl_migrated_on_pool(store.pool(), conversation_id).await;
        let page = ConversationProjector::rows_since_with_tombstones(
            store.pool(),
            conversation_id,
            args.after_sequence,
            limit,
        )
        .await
        .map_err(internal_error)?;
        serialize(page)
    }

    pub(crate) async fn conversation_ensure_session_controls(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: ConversationEnsureSessionControlsArgs = parse(args)?;
        let id = parse_uuid(&args.conversation_id)?;
        let snapshot: AgentSessionControlsSnapshot =
            conversations::ConversationSessionService::new(self.conversations.clone())
                .ensure_session_controls_with_reload(id, args.reload)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        serialize(snapshot)
    }

    pub(crate) async fn conversation_touch(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ConversationTouchArgs = parse(args)?;
        let id = parse_uuid(&args.conversation_id)?;
        let service = conversations::ConversationSessionService::new(self.conversations.clone());
        match args.watch {
            Some(watch) => service
                .set_session_keepalive(id, watch)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
            None => service
                .touch_session(id)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        }
        let idle_timeout_secs = agents::idle_timeout_from_env()
            .map(|timeout| timeout.as_secs())
            .unwrap_or(0);
        serialize(json!({ "ok": true, "idleTimeoutSecs": idle_timeout_secs }))
    }

    pub(crate) async fn conversation_rebind_session(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: ConversationIdArgs = parse(args)?;
        let id = parse_uuid(&args.conversation_id)?;
        let snapshot: AgentSessionControlsSnapshot =
            conversations::ConversationSessionService::new(self.conversations.clone())
                .rebind_session(id)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        serialize(snapshot)
    }

    pub(crate) async fn conversation_goal_control(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: ConversationGoalControlArgs = parse(args)?;
        let id = parse_uuid(&args.conversation_id)?;
        let receipt = conversations::ConversationSessionService::new(self.conversations.clone())
            .goal_control(id, args.action)
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        serialize(receipt)
    }

    pub(crate) async fn conversation_stop_async_task(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: ConversationStopAsyncTaskArgs = parse(args)?;
        let id = parse_uuid(&args.conversation_id)?;
        let stopped = conversations::ConversationSessionService::new(self.conversations.clone())
            .stop_async_task(id, args.task_id)
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        serialize(json!({ "stopped": stopped }))
    }

    pub(crate) async fn conversation_timeline_page(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct TimelinePageArgs {
            #[serde(alias = "sessionId", alias = "session_id", alias = "conversation_id")]
            conversation_id: String,
            #[serde(default)]
            cursor: Option<String>,
            #[serde(default, alias = "before_sort_index")]
            before_sort_index: Option<i64>,
            #[serde(default)]
            start: Option<usize>,
            #[serde(default)]
            limit: Option<usize>,
        }
        let args: TimelinePageArgs = parse(args)?;
        let conversation_id = parse_uuid(&args.conversation_id)?;
        let bounded_limit = args
            .limit
            .unwrap_or(100)
            .clamp(1, conversations::turn_window::MAX_WINDOW_TURNS);
        let store = self.workspace_host_store();
        let _ = ensure_legacy_jsonl_migrated_on_pool(store.pool(), conversation_id).await;
        let page = ConversationProjector::project_timeline_page(
            store.pool(),
            conversation_id,
            args.cursor.as_deref(),
            args.before_sort_index,
            args.start,
            bounded_limit,
        )
        .await
        .map_err(internal_error)?;
        serialize(page)
    }

    pub(crate) async fn conversation_timeline_image(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct TimelineImageArgs {
            hash: String,
        }
        let args: TimelineImageArgs = parse(args)?;
        match agents::read_timeline_image(&args.hash) {
            Ok(image) => serialize(image),
            Err(agents::TimelineImageError::InvalidHash) => {
                Err(ApplicationError::bad_request("invalid timeline image hash"))
            }
            Err(agents::TimelineImageError::NotFound) => {
                Err(ApplicationError::not_found("timeline image not found"))
            }
            Err(agents::TimelineImageError::Io(error)) => Err(internal_error(error)),
        }
    }

    pub(crate) async fn conversation_truncate_to_turn(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: TruncateArgs = parse(args)?;
        let id = parse_uuid(&args.conversation_id)?;
        let service = conversations::ConversationSessionService::new(self.conversations.clone());
        if args.restore_files {
            let summary = service
                .atomic_rewind_to_turn(id, args.ordinal, true, None)
                .await
                .map_err(|error| match error {
                    conversations::ConversationServiceError::NotFound(msg) => {
                        ApplicationError::not_found(msg)
                    }
                    conversations::ConversationServiceError::Conflict(msg) => {
                        ApplicationError::conflict(msg)
                    }
                    conversations::ConversationServiceError::BadRequest(msg) => {
                        ApplicationError::bad_request(msg)
                    }
                    other => internal_error(other),
                })?;
            return serialize(summary);
        }
        service
            .truncate_to_turn(id, args.ordinal)
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        Ok(Value::Null)
    }

    pub(crate) async fn conversation_search_host(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SearchArgs {
            query: String,
            #[serde(default, alias = "workspace_id")]
            workspace_id: Option<String>,
            #[serde(default, alias = "project_id")]
            project_id: Option<String>,
            limit: Option<i64>,
            offset: Option<i64>,
        }
        let args: SearchArgs = parse(args)?;
        let workspace_id = args
            .workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(parse_uuid)
            .transpose()?;
        let project_id = args
            .project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(parse_uuid)
            .transpose()?;
        let scope = if let Some(ws_id) = workspace_id {
            conversations::SearchScope::Workspace(ws_id)
        } else if let Some(proj_id) = project_id {
            conversations::SearchScope::Project(proj_id)
        } else {
            conversations::SearchScope::All
        };
        let mut conn = self
            .workspace_host_store()
            .acquire()
            .await
            .map_err(internal_error)?;
        let hits = conversations::search_conversations_scoped_with_offset(
            &mut conn,
            &args.query,
            scope,
            args.limit.unwrap_or(50),
            args.offset.unwrap_or(0),
        )
        .await
        .map_err(internal_error)?;
        serialize(hits)
    }

    pub(crate) async fn conversation_export_text(
        &self,
        args: Value,
        html: bool,
    ) -> Result<Value, ApplicationError> {
        let args: ConversationIdArgs = parse(args)?;
        let id = parse_uuid(&args.conversation_id)?;
        let store = self.workspace_host_store();
        let (title, timeline) = export_title_and_timeline(&store, id).await?;
        if html {
            serialize(render_html(&title, &timeline.rows))
        } else {
            serialize(render_markdown(&title, &timeline.rows))
        }
    }

    pub(crate) async fn conversation_export_bundle(
        &self,
        principal: &application::Principal,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct ExportArgs {
            conversation_id: String,
            #[serde(default)]
            destination_path: Option<String>,
        }
        let args: ExportArgs = parse(args)?;
        if args
            .destination_path
            .as_deref()
            .is_some_and(|path| !path.trim().is_empty())
            && !matches!(principal, application::Principal::LocalDesktop)
        {
            return Err(ApplicationError::forbidden(
                "writing export bundles to a host path is restricted to the local desktop host",
            ));
        }
        let id = parse_uuid(&args.conversation_id)?;
        let store = self.workspace_host_store();
        serialize(
            export_conversation_bundle(
                store.pool(),
                id,
                args.destination_path.as_deref(),
                env!("CARGO_PKG_VERSION"),
            )
            .await
            .map_err(bundle_error)?,
        )
    }

    pub(crate) async fn conversation_close_host(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct CloseArgs {
            conversation_id: String,
            #[serde(default)]
            reason: Option<String>,
        }
        let args: CloseArgs = parse(args)?;
        let id = parse_uuid(&args.conversation_id)?;
        self.rate_limit_recovery.cancel_wait(id);
        conversations::ConversationSessionService::new(self.conversations.clone())
            .close_conversation(id, args.reason)
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        Ok(Value::Null)
    }

    pub(crate) async fn conversation_checkpoint_preview(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PreviewArgs {
            conversation_id: String,
            ordinal: i64,
        }
        let args: PreviewArgs = parse(args)?;
        let id = parse_uuid(&args.conversation_id)?;
        serialize(
            preview_checkpoint_file_changes(self.deployment.as_ref(), id, args.ordinal)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(crate) async fn conversation_import_host(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct ImportArgs {
            workspace_id: String,
            bundle: ConversationBundlePayload,
        }
        let args: ImportArgs = parse(args)?;
        let workspace_id = parse_uuid(&args.workspace_id)?;
        let store = self.workspace_host_store();
        serialize(
            import_conversation_bundle(store.pool(), args.bundle, workspace_id)
                .await
                .map_err(bundle_error)?,
        )
    }

    pub(crate) async fn conversation_fork_host(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: ConversationForkArgs = parse(args)?;
        let source_id = parse_uuid(&args.conversation_id)?;
        let until_turn_id = self
            .resolve_fork_target_turn_uuid(source_id, args.at_turn_id.as_deref())
            .await?;
        serialize(
            self.fork_conversation(
                source_id,
                until_turn_id,
                args.target_agent_id,
                args.target_provider_instance_id,
            )
            .await?,
        )
    }

    async fn resolve_fork_target_turn_uuid(
        &self,
        source_id: Uuid,
        raw_turn_id: Option<&str>,
    ) -> Result<Option<Uuid>, ApplicationError> {
        let Some(raw) = raw_turn_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let stripped = raw
            .strip_suffix(":assistant")
            .or_else(|| raw.strip_suffix(":user"))
            .unwrap_or(raw);
        if let Ok(uuid) = Uuid::parse_str(stripped) {
            return Ok(Some(uuid));
        }
        if let Some((prefix, _)) = stripped.split_once(':')
            && let Ok(uuid) = Uuid::parse_str(prefix)
        {
            return Ok(Some(uuid));
        }
        let store = self.workspace_host_store();
        let _ = ensure_legacy_jsonl_migrated_on_pool(store.pool(), source_id).await;
        let turns = ConversationProjector::project_turns_summary(store.pool(), source_id)
            .await
            .map_err(internal_error)?;
        let db_turns = store
            .list_conversation_turns(source_id)
            .await
            .map_err(internal_error)?;
        let mut round_index: Option<usize> = None;
        for turn in &turns {
            if matches!(turn.role, agents::conversation::TurnRole::User)
                && !turn.id.contains(":steer:")
            {
                round_index = Some(round_index.map_or(0, |idx| idx + 1));
            }
            if turn.id == raw {
                if let Some(idx) = round_index
                    && let Some(db_turn) = db_turns.get(idx)
                {
                    return Ok(Some(db_turn.id));
                }
                break;
            }
        }
        Err(ApplicationError::bad_request(format!(
            "invalid fork turn id: {raw}"
        )))
    }

    async fn fork_conversation(
        &self,
        source_id: Uuid,
        until_turn_id: Option<Uuid>,
        target_agent_id: Option<String>,
        target_provider_instance_id: Option<String>,
    ) -> Result<ConversationForkResult, ApplicationError> {
        let parsed_target_agent_id = match target_agent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => {
                let parsed = agents::AgentId::parse(raw).ok().or_else(|| {
                    agents::AgentKind::from_lenient(raw)
                        .and_then(|kind| agents::AgentId::parse(kind.as_str()).ok())
                });
                Some(parsed.ok_or_else(|| {
                    ApplicationError::bad_request(format!("invalid targetAgentId: {raw}"))
                })?)
            }
            None => None,
        };

        let store = self.workspace_host_store();
        let summary = store
            .find_conversation_summary(source_id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| {
                ApplicationError::not_found(format!("conversation {source_id} not found"))
            })?;

        let latest_turn = store
            .latest_conversation_turn(source_id)
            .await
            .map_err(internal_error)?;
        let latest_in_flight = latest_turn.as_ref().is_some_and(|turn| {
            matches!(
                turn.status.as_str(),
                "pending" | "queued" | "running" | "blocked"
            )
        });
        if until_turn_id.is_none() && latest_in_flight {
            return Err(ApplicationError::conflict("fork_turn_in_flight"));
        }
        let is_tail = match until_turn_id {
            None => true,
            Some(turn_id) => latest_turn
                .as_ref()
                .is_some_and(|latest| latest.id == turn_id),
        };
        if is_tail && latest_in_flight {
            return Err(ApplicationError::conflict("fork_turn_in_flight"));
        }

        conversations::runtime_events::flush_conversation_persistence(source_id).await;

        let source_binding = store
            .active_conversation_binding(source_id)
            .await
            .map_err(internal_error)?;
        let source_agent_id = summary
            .agent_id
            .clone()
            .or_else(|| source_binding.as_ref().map(|b| b.agent_id.clone()));
        let resolved_target_agent_id = parsed_target_agent_id.or_else(|| source_agent_id.clone());

        let (new_id, imported_event_count) = fork_visible_conversation(
            store.pool(),
            ForkVisibleConversation {
                source_id,
                until_turn_id,
                target_agent_id: resolved_target_agent_id.clone(),
                target_provider_instance_id,
            },
        )
        .await
        .map_err(|error| match error {
            conversations::ConversationServiceError::NotFound(message) => {
                ApplicationError::not_found(message)
            }
            conversations::ConversationServiceError::BadRequest(message) => {
                ApplicationError::bad_request(message)
            }
            conversations::ConversationServiceError::Conflict(message) => {
                ApplicationError::conflict(message)
            }
            other => ApplicationError::internal(other.to_string()),
        })?;

        let imported = ConversationImportResult {
            conversation_id: new_id,
            imported_event_count,
            projection_version: CONVERSATION_PROJECTION_VERSION,
        };

        ConversationRelationControl::with_publisher(
            store.cloned_pool(),
            self.conversations.event_publisher.clone(),
        )
        .create(CreateConversationRelation {
            parent_conversation_id: source_id,
            child_conversation_id: new_id,
            kind: agents::ConversationRelationKind::Fork,
            visibility: agents::ConversationRelationVisibility::Visible,
            metadata: serde_json::json!({
                "source": "conversation_fork",
                "forkTurnId": until_turn_id,
                "targetAgentId": resolved_target_agent_id.as_ref().map(|id| id.as_str()),
                "handoff": true,
            }),
        })
        .await
        .map_err(internal_error)?;

        let mut first_prompt = store
            .find_session_by_id(source_id)
            .await
            .ok()
            .flatten()
            .and_then(|session| session.initial_prompt);
        if first_prompt
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
        {
            first_prompt = store
                .find_conversation_turn_by_ordinal(source_id, 1)
                .await
                .ok()
                .flatten()
                .and_then(|turn| turn.text_preview);
        }
        let fork_title = conversations::format_forked_session_title(
            summary.title.as_deref(),
            first_prompt.as_deref(),
        );
        if let Err(error) = store.set_conversation_title(new_id, &fork_title).await {
            tracing::warn!(%error, conversation_id = %new_id, "forked conversation title was not updated");
        }

        let source_after_turn_id = until_turn_id.or_else(|| latest_turn.as_ref().map(|t| t.id));
        let emit_changed = || {
            self.events.emit(
                "workspace-sessions-changed",
                conversations::WorkspaceSessionsChanged {
                    workspace_id: summary.workspace_id,
                    conversation_id: new_id,
                },
            );
        };

        if let (Some(source_agent), Some(target_agent)) =
            (source_agent_id.as_ref(), resolved_target_agent_id.as_ref())
        {
            if imported_event_count > 0 {
                let service =
                    conversations::ConversationSessionService::new(self.conversations.clone());
                service
                    .record_fork_handoff_notices(conversations::ForkHandoffNoticeContext {
                        source_conversation_id: source_id,
                        child_conversation_id: new_id,
                        workspace_id: summary.workspace_id,
                        source_after_turn_id,
                        from_agent: source_agent,
                        to_agent: target_agent,
                        fallback_model: summary.model.as_deref(),
                    })
                    .await;
            }
            emit_changed();
            return Ok(ConversationForkResult::with_agent_context(
                imported, source_id,
            ));
        }

        emit_changed();
        Ok(ConversationForkResult::history_only(
            imported,
            source_id,
            "The source conversation has no Agent; only visible history was copied",
        ))
    }
}

fn bundle_error(error: ConversationBundleError) -> ApplicationError {
    match error {
        ConversationBundleError::NotFound(message) => ApplicationError::not_found(message),
        ConversationBundleError::BadRequest(message) => ApplicationError::bad_request(message),
        ConversationBundleError::Conflict(message) => ApplicationError::conflict(message),
        ConversationBundleError::Internal(message) => ApplicationError::internal(message),
    }
}

async fn export_title_and_timeline(
    store: &WorkspaceHostStore,
    conversation_id: Uuid,
) -> Result<(String, ConversationTimeline), ApplicationError> {
    let title = store
        .find_conversation_summary(conversation_id)
        .await
        .map_err(internal_error)?
        .and_then(|summary| summary.title)
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| utils::ui_text!("Conversation", "会话"));
    let _ = ensure_legacy_jsonl_migrated_on_pool(store.pool(), conversation_id).await;
    let timeline = ConversationProjector::project(store.pool(), conversation_id)
        .await
        .map_err(internal_error)?;
    Ok((title, timeline))
}

pub async fn load_conversation_detail(
    store: &WorkspaceHostStore,
    id: Uuid,
    row_limit: usize,
) -> Result<Option<HostConversationDetail>, ApplicationError> {
    let Some(summary) = store
        .find_conversation_summary(id)
        .await
        .map_err(internal_error)?
    else {
        return Ok(None);
    };
    let _ = ensure_legacy_jsonl_migrated_on_pool(store.pool(), id).await;
    let current_turn = current_turn_for_conversation(store, id).await?;
    let in_flight_user_turn_id = current_turn.as_ref().and_then(|turn| {
        matches!(
            turn.status.as_str(),
            "pending" | "queued" | "running" | "blocked"
        )
        .then(|| turn.id.to_string())
    });
    if in_flight_user_turn_id.is_some() {
        conversations::runtime_events::flush_conversation_persistence(id).await;
    }
    let open = ConversationProjector::project_open(store.pool(), id, row_limit)
        .await
        .map_err(internal_error)?;
    let usage_snapshot = store
        .find_conversation_usage_snapshot(id)
        .await
        .map_err(internal_error)?;
    let session_stats =
        session_stats_with_usage_snapshot(open.session_stats, usage_snapshot.as_ref());
    let active_binding_record = store
        .active_conversation_binding(id)
        .await
        .map_err(internal_error)?;
    let active_binding = active_binding_record
        .as_ref()
        .map(active_binding_from_record);
    let persona = conversations::collaboration::conversation_persona(store.pool(), id)
        .await
        .map_err(internal_error)?;
    let latest_handoff_seq = conversations::latest_agent_handoff_sequence(store.pool(), id)
        .await
        .map_err(internal_error)?;
    let summary_instance = db::models::session::normalize_provider_instance_storage_id(
        summary.provider_instance_id.as_deref(),
    );
    let resolved_summary_instance = match summary.agent_id.as_ref() {
        Some(agent_id) => conversations::resolve_effective_provider_instance_id(
            store.pool(),
            agent_id,
            summary_instance.as_deref(),
        )
        .await
        .ok()
        .flatten(),
        None => None,
    };
    let (session_modes, session_config_options) = load_conversation_session_controls(
        store,
        id,
        summary.agent_id.as_ref().map(|a| a.as_str()),
        summary_instance.as_deref(),
        resolved_summary_instance.as_deref(),
        active_binding.as_ref().map(|b| b.agent_type.as_str()),
        persona.as_ref().map(|p| p.agent_name.as_str()),
        latest_handoff_seq,
    )
    .await?;
    let turns_total = summary.message_count.max(0) as u32;
    let active_binding_matches_summary = active_binding_record.as_ref().is_none_or(|binding| {
        let agent_matches = summary
            .agent_id
            .as_ref()
            .is_none_or(|summary_agent| summary_agent == &binding.agent_id);
        agent_matches
            && binding_matches_summary_instance(
                binding.continuation_key.as_deref(),
                binding.acp_session_id.as_deref(),
                resolved_summary_instance.as_deref(),
            )
    });
    let available_commands = if active_binding_matches_summary {
        latest_event_since(
            store,
            id,
            "available_commands_updated",
            latest_handoff_seq,
            |event| match event {
                ConversationEvent::AvailableCommandsUpdated { commands } => Some(commands),
                _ => None,
            },
        )
        .await?
    } else {
        None
    };
    Ok(Some(HostConversationDetail {
        summary,
        turns: Vec::new(),
        timeline: open.timeline,
        turns_offset: 0,
        turns_total,
        prefix_hash: None,
        user_turns_before_offset: 0,
        active_binding,
        current_turn,
        projection_version: CONVERSATION_PROJECTION_VERSION,
        session_stats,
        in_flight_user_turn_id,
        session_modes,
        session_config_options,
        persona,
        available_commands,
        session_goal: latest_event(store, id, "session_goal_updated", |event| match event {
            ConversationEvent::SessionGoalUpdated { goal, .. } => Some(ConversationSessionGoal {
                goal,
                actions: None,
            }),
            _ => None,
        })
        .await?,
        async_tasks: Vec::new(),
        prompt_suggestion: None,
    }))
}

fn binding_matches_summary_instance(
    continuation_key: Option<&str>,
    acp_session_id: Option<&str>,
    resolved_summary_instance: Option<&str>,
) -> bool {
    match continuation_key {
        Some(existing_key) => {
            conversations::continuation_key_instance_id(existing_key) == resolved_summary_instance
        }
        None => !(resolved_summary_instance.is_some() && acp_session_id.is_some()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn load_conversation_session_controls(
    store: &WorkspaceHostStore,
    conversation_id: Uuid,
    summary_agent_id: Option<&str>,
    summary_instance_request: Option<&str>,
    resolved_summary_instance: Option<&str>,
    binding_agent_id: Option<&str>,
    persona_agent_id: Option<&str>,
    min_sequence_exclusive: i64,
) -> Result<
    (
        Option<ConversationSessionModes>,
        Vec<AgentSessionConfigOption>,
    ),
    ApplicationError,
> {
    let parse_lenient_agent_id = |raw: Option<&str>| {
        raw.map(str::trim).filter(|s| !s.is_empty()).and_then(|s| {
            agents::AgentId::parse(s).ok().or_else(|| {
                agents::AgentKind::from_lenient(s)
                    .and_then(|kind| agents::AgentId::parse(kind.as_str()).ok())
            })
        })
    };
    let parsed_summary_agent = parse_lenient_agent_id(summary_agent_id);
    let mut parsed_binding_agent = parse_lenient_agent_id(binding_agent_id);
    let active_binding = store
        .active_conversation_binding(conversation_id)
        .await
        .ok()
        .flatten();
    let reference_binding = if let Some(active) = active_binding.as_ref() {
        Some(active.clone())
    } else {
        store
            .latest_conversation_binding(conversation_id)
            .await
            .ok()
            .flatten()
    };
    if parsed_binding_agent.is_none()
        && let Some(latest_binding) = reference_binding.as_ref()
    {
        parsed_binding_agent = Some(latest_binding.agent_id.clone());
    }
    let binding_agent_matches = match (&parsed_summary_agent, &parsed_binding_agent) {
        (Some(summary_agent), Some(binding_agent)) => summary_agent == binding_agent,
        _ => true,
    };
    let binding_instance_matches = reference_binding.as_ref().is_none_or(|binding| {
        binding_matches_summary_instance(
            binding.continuation_key.as_deref(),
            binding.acp_session_id.as_deref(),
            resolved_summary_instance,
        )
    });
    let binding_matches_summary = binding_agent_matches && binding_instance_matches;

    let (live_modes, live_options) = if binding_matches_summary {
        let modes = latest_event_since(
            store,
            conversation_id,
            "session_mode_updated",
            min_sequence_exclusive,
            |event| match event {
                ConversationEvent::SessionModeUpdated { current, modes } => {
                    Some(ConversationSessionModes { current, modes })
                }
                _ => None,
            },
        )
        .await?;
        let options = latest_event_since(
            store,
            conversation_id,
            "session_config_options_updated",
            min_sequence_exclusive,
            |event| match event {
                ConversationEvent::SessionConfigOptionsUpdated { options } => Some(options),
                _ => None,
            },
        )
        .await?;
        (modes, options)
    } else {
        (None, None)
    };
    let had_live_modes = live_modes.as_ref().is_some_and(|m| !m.modes.is_empty());
    let live_option_keys: std::collections::HashSet<String> = live_options
        .as_ref()
        .map(|opts| opts.iter().map(|o| o.key.clone()).collect())
        .unwrap_or_default();
    let mut session_modes = live_modes;
    let mut session_config_options = live_options.unwrap_or_default();

    let resolved_agent_id = parsed_summary_agent
        .or(parsed_binding_agent)
        .or_else(|| parse_lenient_agent_id(persona_agent_id));

    if let Some(agent_id) = resolved_agent_id.as_ref() {
        let catalog = conversations::resolve_instant_capability_catalog_for_provider_instance(
            store.pool(),
            agent_id,
            summary_instance_request,
        )
        .await
        .ok()
        .and_then(|resolved| resolved.snapshot);
        if let Some(catalog) = catalog {
            if session_modes.as_ref().is_none_or(|m| m.modes.is_empty())
                && !catalog.modes.is_empty()
            {
                let current = session_modes
                    .and_then(|m| m.current)
                    .or(catalog.current_mode);
                session_modes = Some(ConversationSessionModes {
                    current,
                    modes: catalog.modes,
                });
            }
            if session_config_options.is_empty() {
                session_config_options = catalog.config_options;
            } else {
                for catalog_opt in catalog.config_options {
                    let exists = session_config_options.iter().any(|existing| {
                        existing.key == catalog_opt.key
                            || (existing.category.as_deref() == Some("thought_level")
                                && catalog_opt.category.as_deref() == Some("thought_level"))
                    });
                    if !exists {
                        session_config_options.push(catalog_opt);
                    }
                }
            }
        }
    }

    if binding_matches_summary && let Some(binding) = active_binding {
        if !had_live_modes
            && let Some(mode) = binding
                .current_mode
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
            && let Some(modes) = session_modes.as_mut()
        {
            modes.current = Some(mode.to_string());
        }
        if let Ok(selection) =
            serde_json::from_str::<serde_json::Map<String, Value>>(&binding.config_selection_json)
        {
            for (key, value) in selection {
                if live_option_keys.contains(&key) {
                    continue;
                }
                let Some(val_str) = value.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    continue;
                };
                if let Some(opt) = session_config_options.iter_mut().find(|o| o.key == key) {
                    opt.value = Some(Value::String(val_str.to_string()));
                }
            }
        }
    } else if !binding_matches_summary && let Some(agent_id) = resolved_agent_id.as_ref() {
        let saved_defaults = store
            .list_session_defaults_for_agent(agent_id)
            .await
            .unwrap_or_default();
        for record in saved_defaults {
            let Ok(parsed_val) = serde_json::from_str::<Value>(&record.value_json) else {
                continue;
            };
            let Some(val_str) = parsed_val.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            if record.option_id == "mode" {
                if let Some(modes) = session_modes.as_mut()
                    && modes.modes.iter().any(|m| m.id == val_str)
                {
                    modes.current = Some(val_str.to_string());
                }
            } else if let Some(opt) = session_config_options
                .iter_mut()
                .find(|o| o.key == record.option_id)
            {
                let valid = opt.choices.is_empty()
                    || opt.choices.iter().any(|choice| choice.value == val_str);
                if valid {
                    opt.value = Some(Value::String(val_str.to_string()));
                }
            }
        }
    }

    Ok((session_modes, session_config_options))
}

async fn latest_event<T>(
    store: &WorkspaceHostStore,
    conversation_id: Uuid,
    kind: &str,
    map: impl FnOnce(ConversationEvent) -> Option<T>,
) -> Result<Option<T>, ApplicationError> {
    latest_event_since(store, conversation_id, kind, 0, map).await
}

async fn latest_event_since<T>(
    store: &WorkspaceHostStore,
    conversation_id: Uuid,
    kind: &str,
    min_sequence_exclusive: i64,
    map: impl FnOnce(ConversationEvent) -> Option<T>,
) -> Result<Option<T>, ApplicationError> {
    let record = store
        .latest_conversation_event_of_kind(conversation_id, kind)
        .await
        .map_err(internal_error)?;
    Ok(record
        .filter(|record| record.sequence > min_sequence_exclusive)
        .and_then(|record| {
            serde_json::from_str::<ConversationEvent>(&record.normalized_json)
                .ok()
                .and_then(map)
        }))
}

fn active_binding_from_record(
    binding: &ConversationAgentBindingRecord,
) -> HostConversationActiveBinding {
    let mut capabilities =
        serde_json::from_str::<AcpCapabilitySnapshot>(&binding.session_capabilities_json)
            .unwrap_or_default();
    if let Ok(prompt) = serde_json::from_str(&binding.prompt_capabilities_json) {
        capabilities.prompt = prompt;
    }
    capabilities.load_session = binding.load_supported;
    capabilities.resume_session = binding.resume_supported;
    capabilities.close_session = binding.close_supported;
    capabilities.terminal = binding.terminal_supported;
    capabilities.additional_directories = binding.additional_directories_supported;
    if capabilities.delivery_channel == agents::conversation::DeliveryChannel::None {
        capabilities.delivery_channel = if capabilities.steering {
            agents::conversation::DeliveryChannel::Native
        } else if binding.mcp_servers_json.contains("check_user_feedback") {
            agents::conversation::DeliveryChannel::Pull
        } else {
            agents::conversation::DeliveryChannel::None
        };
    }
    HostConversationActiveBinding {
        id: binding.id,
        agent_type: binding.agent_id.as_str().to_string(),
        working_dir: binding.working_dir.clone(),
        acp_session_id: binding.acp_session_id.clone(),
        status: binding.status.clone(),
        capabilities,
        delegation_mcp_delivered: plugins::binding_has_delegation_mcp(&binding.mcp_servers_json),
    }
}

async fn current_turn_for_conversation(
    store: &WorkspaceHostStore,
    conversation_id: Uuid,
) -> Result<Option<HostConversationCurrentTurn>, ApplicationError> {
    let Some(turn) = store
        .find_active_turn_for_session(conversation_id)
        .await
        .map_err(internal_error)?
    else {
        return Ok(None);
    };
    Ok(Some(HostConversationCurrentTurn {
        id: turn.id,
        ordinal: turn.ordinal,
        status: turn.status,
        prompt_id: turn.prompt_id,
        text_preview: turn.text_preview,
    }))
}

fn parse_uuid(value: &str) -> Result<Uuid, ApplicationError> {
    Uuid::parse_str(value).map_err(|error| ApplicationError::bad_request(error.to_string()))
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;
