use super::*;

impl ConversationSessionService {
    /// Reconcile turns orphaned by the previous process lifecycle (startup recovery,
    /// ADR-0001). Drives orphaned in-flight turns to **Interrupted**, voids pending
    /// interactions, and enqueues automatic restart continuations for eligible
    /// conversations (dispatched immediately afterward by `dispatch_queued_inputs`).
    /// Returns the number of turns recovered.
    pub async fn recover_interrupted_turns(&self) -> Result<usize, ConversationServiceError> {
        note_host_lifetime();
        let pool = &self.ctx.deployment.db().pool;
        crate::handoff::recover(pool).await?;
        let inputs = ConversationInputControl::with_publisher(
            pool.clone(),
            self.ctx.event_publisher.clone(),
        );
        let released_claims = inputs.recover_orphaned_unsubmitted_claims().await?;
        if released_claims > 0 {
            tracing::info!(
                released_claims,
                "released orphaned unsubmitted input claims"
            );
        }
        if let Err(error) = self.recover_orphaned_connecting_conversations().await {
            tracing::warn!(
                %error,
                "startup recovery: failed to reconcile orphaned connecting conversations"
            );
        }
        match self.settle_unsettled_imported_turns().await {
            Ok(settled) if settled > 0 => {
                tracing::info!(
                    settled,
                    "startup recovery: settled legacy imported history turns to completed"
                );
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(
                    %error,
                    "startup recovery: failed to settle legacy imported history turns"
                );
            }
        }
        let in_flight = ConversationTurnRecord::list_in_flight(pool).await?;
        if in_flight.is_empty() {
            return Ok(0);
        }

        let count = in_flight.len();
        tracing::info!(
            count,
            "startup recovery: marking orphaned in-flight turns as interrupted"
        );

        let mut recovered = 0usize;
        let mut failed = 0usize;
        let mut settled_turns = Vec::with_capacity(in_flight.len());
        for turn in in_flight {
            let turn_lock = self.turn_lock(turn.conversation_id).await;
            let _turn_guard = turn_lock.lock().await;
            let still_in_flight = ConversationTurnRecord::find_by_id(pool, turn.id)
                .await?
                .is_some_and(|current| is_in_flight_turn_status(&current.status));
            if !still_in_flight {
                continue;
            }
            if self
                .conversation_has_live_host_activity(turn.conversation_id)
                .await
            {
                tracing::info!(
                    conversation_id = %turn.conversation_id,
                    turn_id = %turn.id,
                    "startup recovery: skipping live in-flight turn owned by current host"
                );
                continue;
            }
            let had_pending_user_interaction = self
                .turn_had_pending_user_interaction(&turn)
                .await
                .unwrap_or(true);
            match self
                .interrupt_in_flight_turn(turn.conversation_id, turn.id)
                .await
            {
                Ok(()) => {
                    recovered += 1;
                    settled_turns.push(
                        super::super::restart_continuation::SettledInterruptedTurn {
                            turn,
                            had_pending_user_interaction,
                        },
                    );
                }
                Err(error) => {
                    failed += 1;
                    tracing::error!(
                        conversation_id = %turn.conversation_id,
                        turn_id = %turn.id,
                        %error,
                        "startup crash-recovery failed for one turn"
                    );
                }
            }
        }
        if failed > 0 {
            tracing::error!(
                recovered,
                failed,
                "startup crash-recovery left orphaned in-flight turns; they will be interrupted when next opened"
            );
        }
        if let Err(error) = self.enqueue_restart_continuations(&settled_turns).await {
            tracing::warn!(%error, "startup recovery: failed to schedule automatic restart continuations");
        }

        Ok(recovered)
    }

    async fn settle_unsettled_imported_turns(&self) -> Result<usize, ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let unsettled = ConversationTurnRecord::list_unsettled_imported_turns(pool).await?;
        if unsettled.is_empty() {
            return Ok(0);
        }

        let mut settled = 0usize;
        let mut affected_conversations: std::collections::HashMap<
            Uuid,
            std::collections::HashSet<Uuid>,
        > = std::collections::HashMap::new();
        for turn in unsettled {
            let turn_lock = self.turn_lock(turn.conversation_id).await;
            let _turn_guard = turn_lock.lock().await;
            let still_pending = ConversationTurnRecord::find_by_id(pool, turn.id)
                .await?
                .is_some_and(|current| current.status == "pending");
            if !still_pending {
                continue;
            }
            if let Err(error) = self
                .append_event(
                    turn.conversation_id,
                    Some(turn.id),
                    "import",
                    ConversationEvent::TurnCompleted {
                        stop_reason: Some("end_turn".to_string()),
                    },
                    Some(format!("import-turn-completed-{}", turn.id)),
                )
                .await
            {
                tracing::warn!(
                    conversation_id = %turn.conversation_id,
                    turn_id = %turn.id,
                    %error,
                    "startup recovery: failed to settle legacy imported turn"
                );
                continue;
            }
            settled += 1;
            affected_conversations
                .entry(turn.conversation_id)
                .or_default()
                .insert(turn.id);
        }

        for (conversation_id, settled_turn_ids) in affected_conversations {
            let has_active_turn = ConversationRecord::find_by_id(pool, conversation_id)
                .await?
                .and_then(|conv| conv.active_turn_id)
                .is_some();
            if has_active_turn {
                continue;
            }
            let latest_was_imported =
                ConversationTurnRecord::latest_for_conversation(pool, conversation_id)
                    .await?
                    .is_some_and(|latest| settled_turn_ids.contains(&latest.id));
            if latest_was_imported
                && let Err(error) =
                    crate::workbench_status::mark_latest_turn_viewed(pool, conversation_id).await
            {
                tracing::warn!(
                    %conversation_id,
                    %error,
                    "startup recovery: failed to reconcile settled imported conversation status"
                );
            }
        }

        Ok(settled)
    }

    pub(super) async fn conversation_has_live_host_activity(&self, conversation_id: Uuid) -> bool {
        let session_id = AgentSessionId(conversation_id);
        self.ctx
            .agent_runtime
            .has_live_agent_process(session_id)
            .await
            || self
                .ctx
                .agent_runtime
                .live_connection_id(session_id)
                .await
                .is_some()
            || self.runtime_snapshot(conversation_id).await.turn_in_flight
    }

    pub(super) async fn recover_orphaned_connecting_conversations(
        &self,
    ) -> Result<usize, ConversationServiceError> {
        reconcile_orphaned_connecting_conversations_with_skip(
            &self.ctx.deployment.db().pool,
            Some(self.ctx.event_publisher.as_ref()),
            |conversation_id| self.conversation_has_live_host_activity(conversation_id),
        )
        .await
    }
    /// Remove a conversation's entries from the in-memory coordination maps (turn
    /// locks, runtime state, and the cached incremental row projector).
    ///
    /// The turn lock is only pruned when nobody still holds a clone of it. Removing
    /// a referenced lock lets a concurrent `start_turn` / `dispatch_next_queued_input`
    /// `or_insert` a *second* mutex for the same conversation, after which both tasks
    /// believe they hold exclusive access — the very double in-flight Turn the lock
    /// exists to prevent (ADR-0061 §4.2, CONTEXT.md "In-flight turn").
    pub(crate) async fn drop_live_agent_connection(&self, conversation_id: Uuid) {
        let from_state = self
            .runtime_snapshot(conversation_id)
            .await
            .connection_id
            .as_deref()
            .and_then(parse_agent_connection_id);
        let from_runtime = self
            .ctx
            .agent_runtime
            .live_connection_id(AgentSessionId(conversation_id))
            .await;
        let mut connection_ids = Vec::with_capacity(2);
        if let Some(conn_id) = from_state {
            connection_ids.push(conn_id);
        }
        if let Some(conn_id) = from_runtime
            && !connection_ids.contains(&conn_id)
        {
            connection_ids.push(conn_id);
        }
        for connection_id in connection_ids {
            agents::transcript_target::release(connection_id);
            if let Err(error) = self
                .ctx
                .agent_runtime
                .discard_connection(connection_id)
                .await
            {
                tracing::warn!(
                    %conversation_id,
                    %connection_id,
                    %error,
                    "failed to drop Agent connection while reloading or cancelling"
                );
            }
        }
        let session_id = AgentSessionId(conversation_id);
        let _ = self
            .ctx
            .agent_runtime
            .set_session_keepalive(session_id, false)
            .await;
        agents::terminal::agent_terminal_registry()
            .release_all_for_session(session_id)
            .await;
        crate::linked_directories::clear_linked_projects_fingerprint(conversation_id);
        self.update_runtime_state(conversation_id, |state| {
            state.connection_id = None;
            state.active_prompt_id = None;
            state.pending_permission_id = None;
            state.pending_question_id = None;
            state.connection_status = Some("closed".to_string());
        })
        .await;
    }

    pub(in crate::service) async fn forget_conversation_runtime(&self, conversation_id: Uuid) {
        super::super::clear_pending_workspace_switch(conversation_id);
        crate::linked_directories::clear_linked_projects_fingerprint(conversation_id);
        self.ctx
            .input_edit_locks
            .clear_conversation(conversation_id);
        self.prune_turn_lock(conversation_id).await;
        self.ctx
            .runtime_states
            .lock()
            .await
            .remove(&conversation_id);
        self.ctx
            .row_projectors
            .lock()
            .await
            .remove(&conversation_id);
    }

    pub(super) async fn prune_turn_lock(&self, conversation_id: Uuid) {
        prune_unreferenced_turn_lock(&mut *self.ctx.turn_locks.lock().await, conversation_id);
    }

    pub(in crate::service) async fn turn_is_still_in_flight(
        &self,
        conversation_id: Uuid,
        turn_id: Uuid,
    ) -> Result<bool, ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let Some(turn) = ConversationTurnRecord::find_by_id(pool, turn_id).await? else {
            return Ok(false);
        };
        if !is_in_flight_turn_status(&turn.status) {
            return Ok(false);
        }
        let active = ConversationRecord::find_by_id(pool, conversation_id)
            .await?
            .and_then(|conversation| conversation.active_turn_id);
        Ok(active == Some(turn_id))
    }

    pub async fn rebind_session(
        &self,
        conversation_id: Uuid,
    ) -> Result<AgentSessionControlsSnapshot, ConversationServiceError> {
        let preparation = crate::continuation::preparation_lock(conversation_id);
        let _preparation_guard = preparation.lock().await;
        let controls = {
            let turn_lock = self.turn_lock(conversation_id).await;
            let _turn_guard = turn_lock.lock().await;
            self.interrupt_orphaned_turn(conversation_id).await?;
            let conversation =
                ConversationRecord::find_by_id(&self.ctx.deployment.db().pool, conversation_id)
                    .await?
                    .ok_or_else(|| {
                        ConversationServiceError::NotFound(format!(
                            "Conversation {conversation_id} not found"
                        ))
                    })?;
            if let Some(active_turn_id) = conversation.active_turn_id {
                let pool = &self.ctx.deployment.db().pool;
                if let Some(active_turn) =
                    ConversationTurnRecord::find_by_id(pool, active_turn_id).await?
                    && active_turn.status == "blocked"
                {
                    if super::super::turn_is_auth_blocked(pool, active_turn_id).await? {
                        ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
                        spawn_turn_end_collaboration_cleanup(
                            self.ctx.clone(),
                            conversation_id,
                            false,
                            None,
                        );
                    } else {
                        self.void_pending_turn_interactions(conversation_id, active_turn_id)
                            .await?;
                        self.append_event(
                            conversation_id,
                            Some(active_turn_id),
                            "host",
                            ConversationEvent::TurnCancelled {
                                reason: Some("Session rebound".to_string()),
                            },
                            Some(format!("turn:{active_turn_id}:rebind_cancelled")),
                        )
                        .await?;
                        ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
                    }
                    self.update_runtime_state(conversation_id, |state| {
                        state.turn_in_flight = false;
                        state.active_turn_id = None;
                        state.active_prompt_id = None;
                        state.pending_permission_id = None;
                        state.pending_question_id = None;
                    })
                    .await;
                }
            }
            let conversation =
                ConversationRecord::find_by_id(&self.ctx.deployment.db().pool, conversation_id)
                    .await?
                    .ok_or_else(|| {
                        ConversationServiceError::NotFound(format!(
                            "Conversation {conversation_id} not found"
                        ))
                    })?;
            super::super::ensure_conversation_has_no_in_flight_turn(
                &self.ctx.deployment.db().pool,
                &conversation,
            )
            .await?;
            self.detach_agent_session(conversation_id).await?;
            self.record_agent_binding_recovered(
                conversation_id,
                agents::SessionRecoveryStrategy::Rebound,
                None,
            )
            .await?;
            self.ensure_session_controls_locked(conversation_id, None)
                .await?
        };
        self.spawn_dispatch_queued_after_bind(conversation_id);
        Ok(controls)
    }

    /// Release execution while retaining the native generation for a future return.
    pub(in crate::service) async fn release_agent_session_for_switch(
        &self,
        conversation_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        crate::runtime_events::flush_conversation_persistence(conversation_id).await;
        self.ctx
            .event_publisher
            .flush_conversation(conversation_id)
            .await;
        self.drop_live_agent_connection(conversation_id).await;
        self.forget_conversation_runtime(conversation_id).await;
        let _ = sqlx::query("UPDATE conversation_agent_bindings SET connection_id = NULL WHERE id = (SELECT active_agent_binding_id FROM sessions WHERE id = ?)")
            .bind(conversation_id).execute(pool).await?;
        Ok(())
    }

    /// Prepare a session for moving to another workspace. Rejects while a turn or
    /// background Agent task is active, drops any live Agent connection, and clears
    /// unprompted pre-bound ACP state so the session opens cleanly in the new root.
    pub async fn prepare_workspace_switch(
        &self,
        conversation_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        let preparation = crate::continuation::preparation_lock(conversation_id);
        let _preparation_guard = preparation.lock().await;
        self.interrupt_orphaned_turn(conversation_id).await?;

        let pool = &self.ctx.deployment.db().pool;
        if let Some(conversation) = ConversationRecord::find_by_id(pool, conversation_id).await?
            && let Some(active_turn_id) = conversation.active_turn_id
            && let Some(active_turn) =
                ConversationTurnRecord::find_by_id(pool, active_turn_id).await?
            && is_in_flight_turn_status(&active_turn.status)
        {
            return Err(ConversationServiceError::Conflict(
                "Cannot switch workspace while a turn is running".into(),
            ));
        }
        if self
            .runtime_snapshot(conversation_id)
            .await
            .active_turn_id
            .is_some()
        {
            return Err(ConversationServiceError::Conflict(
                "Cannot switch workspace while a turn is running".into(),
            ));
        }
        if let Ok(controls) = self
            .ctx
            .agent_runtime
            .session_controls_snapshot(agents::AgentSessionId(conversation_id))
            .await
            && controls
                .async_tasks
                .iter()
                .any(|task| !agents::async_tasks::async_task_state_is_terminal(&task.state))
        {
            return Err(ConversationServiceError::Conflict(
                "Stop background Agent tasks before switching workspace".into(),
            ));
        }

        super::super::workspace_switch::clear_pending_workspace_switch(conversation_id);
        self.release_agent_session_for_switch(conversation_id)
            .await?;

        let has_turns = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM conversation_turns WHERE conversation_id = ?)",
        )
        .bind(conversation_id)
        .fetch_one(pool)
        .await?;

        if !has_turns {
            ConversationAgentBindingRecord::invalidate_active(
                pool,
                conversation_id,
                "workspace_switch",
            )
            .await?;
            sqlx::query(
                r#"UPDATE sessions
                   SET external_session_id = NULL,
                       active_agent_binding_id = NULL,
                       binding_revision = binding_revision + 1,
                       updated_at = datetime('now', 'subsec')
                   WHERE id = ?"#,
            )
            .bind(conversation_id)
            .execute(pool)
            .await?;
        }
        Ok(())
    }

    /// Rebind abandons this native generation; keeping its ID is evidence only.
    pub(in crate::service) async fn detach_agent_session(
        &self,
        conversation_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        self.release_agent_session_for_switch(conversation_id)
            .await?;
        ConversationAgentBindingRecord::invalidate_active(
            &self.ctx.deployment.db().pool,
            conversation_id,
            "rebind",
        )
        .await?;
        Ok(())
    }

    pub(in crate::service) async fn record_agent_binding_recovered(
        &self,
        conversation_id: Uuid,
        strategy: agents::SessionRecoveryStrategy,
        continues_from: Option<String>,
    ) -> Result<(), ConversationServiceError> {
        self.append_event(
            conversation_id,
            None,
            "runtime",
            ConversationEvent::AgentBindingRecovered {
                strategy,
                continues_from,
            },
            None,
        )
        .await?;
        Ok(())
    }
}

/// Handshake has a live process and no ACP mapping yet. A leftover running
/// Turn with neither mapping nor process can never complete — follow-up must
/// settle it instead of queueing behind a ghost.
pub(in crate::service) fn is_zombie_in_flight_turn(
    turn_is_in_flight: bool,
    has_bound_acp_session: bool,
    has_live_agent_process: bool,
) -> bool {
    turn_is_in_flight && !has_bound_acp_session && !has_live_agent_process
}

pub(in crate::service) fn host_started_at() -> DateTime<Utc> {
    static STARTED: OnceLock<DateTime<Utc>> = OnceLock::new();
    *STARTED.get_or_init(Utc::now)
}

pub(super) fn note_host_lifetime() {
    let _ = host_started_at();
}

pub(in crate::service) fn turn_predates_this_host(created_at: DateTime<Utc>) -> bool {
    created_at < host_started_at()
}

/// Drop a conversation's turn mutex only when the map holds its last reference.
///
/// The map itself owns one strong reference; anything above that is a live guard
/// holder. Evicting a referenced mutex lets the next `or_insert` mint a second one
/// for the same conversation, so two tasks can hold "the" turn lock at once.
pub(in crate::service) fn prune_unreferenced_turn_lock(
    locks: &mut HashMap<Uuid, Arc<Mutex<()>>>,
    conversation_id: Uuid,
) {
    if locks
        .get(&conversation_id)
        .is_some_and(|lock| Arc::strong_count(lock) == 1)
    {
        locks.remove(&conversation_id);
    }
}

pub(in crate::service) fn resume_external_session_id(
    known_id: Option<String>,
    has_live_bound_acp_session: bool,
) -> Option<String> {
    known_id
        .filter(|id| !is_placeholder_acp_session_id(id))
        .filter(|_| !has_live_bound_acp_session)
}

pub(super) fn is_placeholder_acp_session_id(id: &str) -> bool {
    agents::is_placeholder_acp_session_id(id)
}

pub(in crate::service) fn restorable_agent_binding<'a>(
    bindings: &'a [ConversationAgentBindingRecord],
    agent_id: &AgentId,
) -> Option<&'a ConversationAgentBindingRecord> {
    // An invalidated generation is a recovery barrier even when its native ID
    // is retained. Never fall back to an older generation after rebind.
    let latest_for_agent = bindings
        .iter()
        .rev()
        .find(|binding| binding.agent_id == *agent_id)?;
    if !latest_for_agent.resume_allowed {
        return None;
    }
    latest_for_agent
        .acp_session_id
        .as_deref()
        .filter(|id| !is_placeholder_acp_session_id(id))?;
    Some(latest_for_agent)
}

pub(in crate::service) fn known_acp_session_id(
    latest_binding: Option<&ConversationAgentBindingRecord>,
    persisted_session: Option<&Session>,
    agent_id: &AgentId,
) -> Option<String> {
    if latest_binding
        .is_some_and(|binding| binding.agent_id == *agent_id && !binding.resume_allowed)
    {
        return None;
    }
    latest_binding
        .filter(|binding| binding.agent_id == *agent_id && binding.resume_allowed)
        .and_then(|binding| binding.acp_session_id.clone())
        .filter(|id| !is_placeholder_acp_session_id(id))
        .or_else(|| {
            persisted_session
                .filter(|session| {
                    session
                        .agent_id
                        .as_ref()
                        .is_some_and(|persisted_id| persisted_id == agent_id)
                })
                .and_then(|session| session.external_session_id.clone())
                .filter(|id| !is_placeholder_acp_session_id(id))
        })
}

#[cfg(test)]
pub(in crate::service) async fn reconcile_orphaned_connecting_conversations_in_pool(
    pool: &sqlx::SqlitePool,
    publisher: Option<&dyn super::super::ConversationEventPublisher>,
) -> Result<usize, ConversationServiceError> {
    reconcile_orphaned_connecting_conversations_with_skip(pool, publisher, |_| async { false })
        .await
}

pub(in crate::service) async fn reconcile_orphaned_connecting_conversations_with_skip<F, Fut>(
    pool: &sqlx::SqlitePool,
    publisher: Option<&dyn super::super::ConversationEventPublisher>,
    is_live: F,
) -> Result<usize, ConversationServiceError>
where
    F: Fn(Uuid) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let candidates: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT DISTINCT r.conversation_id
           FROM conversation_timeline_rows r
           LEFT JOIN sessions s ON s.id = r.conversation_id
           WHERE r.deleted_sequence IS NULL
             AND COALESCE(s.status, '') NOT IN ('done', 'archived')
             AND s.deleted_at IS NULL
             AND (
                 r.row_id = 'notice:agent-connection-recovering'
                 OR (
                     r.row_id = 'status:agent-connection'
                     AND COALESCE(
                         json_extract(r.row_json, '$.row.notice.connection_status.status'),
                         ''
                     ) NOT IN ('', 'closed', 'error')
                 )
             )"#,
    )
    .fetch_all(pool)
    .await?;

    let mut closed_count = 0usize;
    for conversation_id in candidates {
        if is_live(conversation_id).await {
            continue;
        }
        let side_rows: Vec<(String, String)> = sqlx::query_as(
            r#"SELECT row_id, row_json
               FROM conversation_timeline_rows
               WHERE conversation_id = ?
                 AND deleted_sequence IS NULL
                 AND row_id IN ('notice:agent-connection-recovering', 'status:agent-connection')"#,
        )
        .bind(conversation_id)
        .fetch_all(pool)
        .await?;

        let mut has_recovering_notice = false;
        let mut had_live_connection = false;
        for (row_id, row_json) in side_rows {
            if row_id == "notice:agent-connection-recovering" {
                has_recovering_notice = true;
            } else if row_id == "status:agent-connection"
                && let Ok(row) =
                    serde_json::from_str::<agents::conversation::TimelineRow>(&row_json)
                && let agents::conversation::ConversationTimelineRow::SessionNotice { notice } =
                    row.row
                && notice.connection_status.as_ref().is_some_and(|connection| {
                    !matches!(
                        connection.status,
                        ConversationAgentConnectionStatus::Closed
                            | ConversationAgentConnectionStatus::Error
                    )
                })
            {
                had_live_connection = true;
            }
        }

        if has_recovering_notice || had_live_connection {
            let last_sequence: i64 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(sequence), 0) FROM conversation_events WHERE conversation_id = ?",
            )
            .bind(conversation_id)
            .fetch_one(pool)
            .await?;
            let event = ConversationEvent::AgentConnectionStatusChanged {
                status: ConversationAgentConnectionStatus::Closed,
                message: None,
                bound: false,
            };
            let normalized_json = serde_json::to_string(&event)
                .map_err(|e| ConversationServiceError::Internal(e.to_string()))?;
            let idempotency_key = format!("recovery:connection-closed:{last_sequence}");
            let record = crate::ConversationEventAppender::append(
                pool,
                db::models::conversation_event::AppendConversationEvent {
                    id: Uuid::new_v4(),
                    conversation_id,
                    turn_id: None,
                    binding_id: None,
                    connection_id: None,
                    prompt_id: None,
                    source: "runtime",
                    event_kind: "agent_connection_status_changed",
                    normalized_json: &normalized_json,
                    raw_json: None,
                    idempotency_key: Some(&idempotency_key),
                },
            )
            .await?;
            if let Some(publisher) = publisher {
                publisher.publish(&record).await;
            }
            closed_count += 1;
        }
    }
    Ok(closed_count)
}

pub(super) async fn resolve_checkpoint_worktrees(
    pool: &sqlx::SqlitePool,
    conversation_id: Uuid,
    workspace_id: Uuid,
) -> Result<Vec<(Option<Uuid>, std::path::PathBuf)>, ConversationServiceError> {
    if let Some(ws) = db::models::workspace::Workspace::find_by_id(pool, workspace_id).await? {
        let container_path = ws
            .container_ref
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(std::path::PathBuf::from);
        let members =
            db::models::workspace_repo::WorkspaceRepo::find_repos_with_target_branch_for_workspace(
                pool, ws.id,
            )
            .await?;
        if let Some(ref container) = container_path
            && (members.is_empty() || (members.len() == 1 && container.join(".git").exists()))
        {
            let repo_id = members.first().map(|m| m.repo.id);
            return Ok(vec![(repo_id, container.clone())]);
        }
        if !members.is_empty() {
            let mut resolved = Vec::new();
            for member in &members {
                if let Some(path) = ws.repo_path_for_workspace_repo(member)
                    && !resolved.iter().any(|(_, existing)| existing == &path)
                {
                    resolved.push((Some(member.repo.id), path));
                }
            }
            if !resolved.is_empty() {
                return Ok(resolved);
            }
        }
        if let Some(container) = container_path {
            return Ok(vec![(None, container)]);
        }
    }
    if let Some(working_dir) =
        ConversationAgentBindingRecord::latest_for_conversation(pool, conversation_id)
            .await?
            .map(|b| b.working_dir)
            .filter(|s| !s.trim().is_empty())
    {
        return Ok(vec![(None, std::path::PathBuf::from(working_dir))]);
    }
    Err(ConversationServiceError::BadRequest(
        "Cannot restore files: conversation has no bound workspace directory".into(),
    ))
}

pub(super) async fn resolve_worktree_checkpoint_handle(
    pool: &sqlx::SqlitePool,
    cp: &agents::checkpoint_ref::CheckpointRef,
    worktree: &std::path::Path,
    repo_id: Option<Uuid>,
    conversation_id: Uuid,
    target_ord: i32,
    allow_unscoped_fallback: bool,
) -> Result<Option<agents::checkpoint_ref::CheckpointRefHandle>, ConversationServiceError> {
    let handles = cp
        .list_checkpoints(worktree, conversation_id)
        .await
        .map_err(|err| match err {
            agents::checkpoint_ref::CheckpointRefError::NotAGitRepository(path) => {
                ConversationServiceError::BadRequest(format!(
                    "`{}` is not inside a Git repository",
                    path.display()
                ))
            }
            other => ConversationServiceError::Internal(other.to_string()),
        })?;
    if let Some(found) = handles.into_iter().find(|h| h.turn_ordinal == target_ord) {
        return Ok(Some(found));
    }
    let user_ordinal = i64::from(target_ord);
    let mut stored_commit: Option<String> = if let Some(repo_id) = repo_id {
        sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(commit_oid, ''), before_head_commit) \
             FROM session_checkpoints \
             WHERE session_id = ? AND ordinal = ? AND repo_id = ? \
             LIMIT 1",
        )
        .bind(conversation_id)
        .bind(user_ordinal)
        .bind(repo_id)
        .fetch_optional(pool)
        .await?
        .flatten()
    } else {
        None
    };
    if stored_commit.as_deref().is_none_or(|s| s.trim().is_empty()) && allow_unscoped_fallback {
        stored_commit = sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(commit_oid, ''), before_head_commit) \
             FROM session_checkpoints \
             WHERE session_id = ? AND ordinal = ? \
             LIMIT 1",
        )
        .bind(conversation_id)
        .bind(user_ordinal)
        .fetch_optional(pool)
        .await?
        .flatten();
    }
    let Some(commit_oid) = stored_commit.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    Ok(Some(agents::checkpoint_ref::CheckpointRefHandle {
        conversation_id,
        turn_ordinal: target_ord,
        ref_name: agents::checkpoint_ref::CheckpointRef::ref_name(conversation_id, target_ord),
        commit_oid,
        head_commit_oid: None,
    }))
}

pub(super) async fn resolve_truncate_checkpoint_commit(
    pool: &sqlx::SqlitePool,
    workspace_id: Uuid,
    conversation_id: Uuid,
    user_ordinal: i64,
    scoped_repo_ids: Option<&[Uuid]>,
) -> Result<Option<String>, ConversationServiceError> {
    let rows: Vec<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT sc.repo_id, COALESCE(NULLIF(sc.commit_oid, ''), sc.before_head_commit) \
         FROM session_checkpoints sc \
         LEFT JOIN workspace_repos wr \
           ON wr.workspace_id = ? AND wr.repo_id = sc.repo_id \
         WHERE sc.session_id = ? AND sc.ordinal = ? \
         ORDER BY COALESCE(wr.is_primary, 0) DESC, wr.created_at ASC, sc.repo_id ASC",
    )
    .bind(workspace_id)
    .bind(conversation_id)
    .bind(user_ordinal)
    .fetch_all(pool)
    .await?;

    let scoped = scoped_repo_ids.filter(|ids| !ids.is_empty());
    let matched = rows.into_iter().find_map(|(repo_id, commit)| {
        if let Some(ids) = scoped
            && !ids.contains(&repo_id)
        {
            return None;
        }
        commit.filter(|value| !value.is_empty())
    });
    Ok(matched)
}

pub(super) async fn delete_checkpoints_from_ordinal(
    pool: &sqlx::SqlitePool,
    conversation_id: Uuid,
    user_ordinal: i64,
    scoped_repo_ids: Option<&[Uuid]>,
) -> Result<(), ConversationServiceError> {
    if let Some(repo_ids) = scoped_repo_ids.filter(|ids| !ids.is_empty()) {
        for repo_id in repo_ids {
            sqlx::query(
                "DELETE FROM session_checkpoints \
                 WHERE session_id = ? AND ordinal >= ? AND repo_id = ?",
            )
            .bind(conversation_id)
            .bind(user_ordinal)
            .bind(*repo_id)
            .execute(pool)
            .await?;
        }
    } else {
        SessionCheckpoint::delete_from_ordinal(pool, conversation_id, user_ordinal).await?;
    }
    Ok(())
}
