use super::*;

impl ConversationAgentEventRecorder {
    pub(super) async fn run_post_commit_side_effects(
        &mut self,
        mapped: &MappedConversationEventRecord,
        streaming_updated_conversations: &mut std::collections::BTreeSet<Uuid>,
        batch: &mut RecordedConversationBatch,
    ) -> Result<(), RuntimeEventRecordError> {
        let terminal = is_terminal_conversation_event(&mapped.event);
        if let Some(context) = &self.conversation_context {
            match &mapped.event {
                ConversationEvent::PermissionRequested { request } => {
                    let mut states = context.runtime_states.lock().await;
                    states
                        .entry(mapped.conversation_id)
                        .or_default()
                        .pending_permission_id = Some(request.permission_id.clone());
                }
                ConversationEvent::PermissionResponded { permission_id, .. } => {
                    let mut states = context.runtime_states.lock().await;
                    if let Some(state) = states.get_mut(&mapped.conversation_id)
                        && state.pending_permission_id.as_deref() == Some(permission_id.as_str())
                    {
                        state.pending_permission_id = None;
                    }
                }
                ConversationEvent::QuestionRequested { request } => {
                    let mut states = context.runtime_states.lock().await;
                    states
                        .entry(mapped.conversation_id)
                        .or_default()
                        .pending_question_id = Some(request.question_id.clone());
                }
                ConversationEvent::QuestionResponded { question_id, .. } => {
                    let mut states = context.runtime_states.lock().await;
                    if let Some(state) = states.get_mut(&mapped.conversation_id)
                        && state.pending_question_id.as_deref() == Some(question_id.as_str())
                    {
                        state.pending_question_id = None;
                    }
                }
                ConversationEvent::TurnBlocked {
                    reason: agents::conversation::TurnBlockedReason::Authentication { .. },
                } => {
                    let mut states = context.runtime_states.lock().await;
                    if let Some(state) = states.get_mut(&mapped.conversation_id) {
                        state.turn_in_flight = false;
                        state.active_turn_id = None;
                        state.active_prompt_id = None;
                        state.pending_permission_id = None;
                        state.pending_question_id = None;
                        state.recovery_status = Some("auth_required".to_string());
                    }
                }
                _ if terminal => {
                    let mut states = context.runtime_states.lock().await;
                    if let Some(state) = states.get_mut(&mapped.conversation_id) {
                        if mapped.turn_id.is_none()
                            || state.active_turn_id == mapped.turn_id
                            || state.active_turn_id.is_none()
                        {
                            state.turn_in_flight = false;
                            state.active_turn_id = None;
                            state.active_prompt_id = None;
                        }
                        state.pending_permission_id = None;
                        state.pending_question_id = None;
                    }
                }
                _ => {}
            }
        }

        match &mapped.event {
            ConversationEvent::QuestionRequested { request } => {
                let delivery_ctx = self.delivery_context();
                if let Err(error) = crate::collaboration_cards::post_elicitation_question_if_seated(
                    &self.pool,
                    mapped.conversation_id,
                    &request.question_id,
                    &request.prompt,
                    request.schema.as_ref(),
                    &delivery_ctx,
                )
                .await
                {
                    tracing::warn!(
                        conversation_id = %mapped.conversation_id,
                        question_id = %request.question_id,
                        error = %error.message,
                        "failed to post collab IM card for elicitation"
                    );
                }
            }
            ConversationEvent::QuestionResponded {
                question_id,
                response,
            } => {
                let answer = if response.answer.trim().is_empty() {
                    utils::ui_locale::UiLocale::current().pick("Skipped", "已跳过")
                } else {
                    response.answer.as_str()
                };
                let delivery_ctx = self.delivery_context();
                if let Err(error) = crate::collaboration_cards::resolve_elicitation_question_card(
                    &self.pool,
                    question_id,
                    answer,
                    &delivery_ctx,
                )
                .await
                {
                    tracing::warn!(
                        conversation_id = %mapped.conversation_id,
                        question_id = %question_id,
                        error = %error.message,
                        "failed to settle collab IM card for elicitation"
                    );
                }
            }
            _ => {}
        }

        if terminal && let Some(turn_id) = mapped.turn_id {
            if matches!(
                &mapped.event,
                ConversationEvent::TurnFailed { .. }
                    | ConversationEvent::TurnCancelled { .. }
                    | ConversationEvent::TurnInterrupted { .. }
            ) && let Some(context) = &self.conversation_context
                && let Err(error) = ConversationSessionService::new(context.clone())
                    .void_pending_turn_interactions(mapped.conversation_id, turn_id)
                    .await
            {
                tracing::warn!(
                    conversation_id = %mapped.conversation_id,
                    %turn_id,
                    %error,
                    "failed to void pending interactions after terminal turn event"
                );
            }
            crate::handoff::settle(&self.pool, turn_id).await?;
            let (status, stop_reason, error_message) = match &mapped.event {
                ConversationEvent::TurnCompleted { stop_reason, .. } => {
                    ("completed".to_string(), stop_reason.clone(), None)
                }
                ConversationEvent::TurnFailed { error } => {
                    ("failed".to_string(), None, Some(error.message.clone()))
                }
                ConversationEvent::TurnCancelled { reason } => {
                    ("cancelled".to_string(), reason.clone(), None)
                }
                ConversationEvent::TurnInterrupted { reason } => {
                    ("interrupted".to_string(), reason.clone(), None)
                }
                _ => ("completed".to_string(), None, None),
            };
            let after_event = crate::service::AfterTurnEvent {
                conversation_id: mapped.conversation_id,
                turn_id,
                status,
                stop_reason,
                error_message,
            };
            if let Some(context) = &self.conversation_context {
                context.host.after_turn(&after_event).await;
            }
            crate::service::emit_after_turn_event(after_event);
        }

        if terminal {
            let conversation_id = mapped.conversation_id;
            streaming_updated_conversations.remove(&conversation_id);
            let leftover_step_text = self
                .pending_step_text
                .remove(&conversation_id)
                .unwrap_or_default();
            let had_tool_call = self.turn_had_tool_call.remove(&conversation_id);
            crate::collaboration::clear_space_turn_tool_started(conversation_id);
            let is_completed = matches!(&mapped.event, ConversationEvent::TurnCompleted { .. });
            if !is_completed {
                crate::collaboration::reset_space_turn_streaming_step(conversation_id);
            }
            let should_drain_queue = should_drain_queued_inputs_after_terminal(&mapped.event);
            let pool_for_collab = self.pool.clone();
            let delivery_ctx = self.delivery_context();
            let next_input_context = self.conversation_context.clone();
            tokio::spawn(async move {
                let reply = if is_completed {
                    load_latest_assistant_conclusion(
                        &pool_for_collab,
                        conversation_id,
                        had_tool_call,
                        &leftover_step_text,
                    )
                    .await
                } else {
                    String::new()
                };
                if let Err(error) = crate::collaboration::finalize_space_turn_deliveries(
                    &pool_for_collab,
                    conversation_id,
                    &reply,
                    &delivery_ctx,
                )
                .await
                {
                    tracing::warn!(
                        %conversation_id,
                        %error,
                        "failed to finalize collaboration space turn deliveries"
                    );
                }
                crate::collaboration::reset_space_turn_streaming_step(conversation_id);
                let _ =
                    crate::collaboration::release_member_write(&pool_for_collab, conversation_id)
                        .await;
                if let Some(context) = next_input_context {
                    let session_service = ConversationSessionService::new(context);
                    if let Err(error) = session_service
                        .apply_pending_workspace_switch_after_turn(conversation_id, is_completed)
                        .await
                    {
                        tracing::warn!(
                            %conversation_id,
                            %error,
                            "failed to apply pending workspace switch after turn end"
                        );
                    }
                    if should_drain_queue
                        && let Err(error) = session_service
                            .dispatch_next_queued_input(conversation_id)
                            .await
                    {
                        tracing::warn!(
                            %conversation_id,
                            %error,
                            "failed to dispatch the next durable conversation input"
                        );
                    }
                }
                if let Err(error) =
                    crate::collaboration::redeliver_deferred(&pool_for_collab, &delivery_ctx).await
                {
                    tracing::warn!(
                        %conversation_id,
                        %error,
                        "failed to redeliver deferred collaboration space messages on turn end"
                    );
                }
            });
        }

        if mapped.complete_reply
            && let Some(turn_id) = mapped.turn_id
            && let Some(context) = self.conversation_context.clone()
        {
            match ConversationTurnRecord::claim_completion_effects(&self.pool, turn_id).await {
                Ok(true) => {
                    if let Some(turn) =
                        ConversationTurnRecord::find_by_id(&self.pool, turn_id).await?
                    {
                        batch.completions.push(RecordedConversationCompletion {
                            conversation_id: mapped.conversation_id,
                            turn_id,
                            origin: turn.origin,
                        });
                    }
                    let conversation_id = mapped.conversation_id;
                    let memory_pool = self.pool.clone();
                    let memory_context = context.clone();
                    tokio::spawn(async move {
                        match crate::member_memory::record_turn_activity(
                            &memory_pool,
                            conversation_id,
                            turn_id,
                        )
                        .await
                        {
                            Ok(Some(_)) => {
                                crate::member_memory::schedule_post_turn_memory_review_with_context(
                                    memory_context,
                                    memory_pool,
                                    conversation_id,
                                );
                            }
                            Ok(None) => {}
                            Err(error) => {
                                tracing::warn!(
                                    %conversation_id,
                                    %turn_id,
                                    %error,
                                    "failed to record member activity"
                                );
                            }
                        }
                    });
                    tokio::spawn(async move {
                        if let Err(error) =
                            start_commit_reminder_if_needed(context, conversation_id, turn_id).await
                        {
                            tracing::warn!(
                                %conversation_id,
                                %turn_id,
                                %error,
                                "failed to start commit reminder"
                            );
                        }
                    });
                }
                Ok(false) => {}
                Err(error) => tracing::warn!(
                    conversation_id = %mapped.conversation_id,
                    %turn_id,
                    %error,
                    "failed to claim completion effects"
                ),
            }
        }
        Ok(())
    }

    pub(super) fn delivery_context(&self) -> crate::collaboration::DeliveryContext {
        match &self.conversation_context {
            Some(context) => {
                crate::ScopedConversationControl::new(context.clone()).delivery_context()
            }
            None => crate::collaboration::DeliveryContext {
                publisher: self.event_publisher.clone(),
                ..Default::default()
            },
        }
    }

    pub(super) fn observe_space_mid_turn(&mut self, mapped: &MappedConversationEventRecord) -> bool {
        match &mapped.event {
            ConversationEvent::UserTurnCreated { .. } | ConversationEvent::UserTurnStarted => {
                self.pending_step_text.remove(&mapped.conversation_id);
                self.turn_had_tool_call.remove(&mapped.conversation_id);
                crate::collaboration::reset_space_turn_streaming_step(mapped.conversation_id);
                false
            }
            ConversationEvent::AssistantTextDelta { text, .. } => {
                self.pending_step_text
                    .entry(mapped.conversation_id)
                    .or_default()
                    .push_str(text);
                crate::collaboration::append_space_turn_streaming_text(
                    mapped.conversation_id,
                    text,
                    false,
                );
                !text.is_empty()
            }
            ConversationEvent::AssistantContentAppended {
                block: agents::ContentBlock::Text { text },
                ..
            } => {
                let entry = self
                    .pending_step_text
                    .entry(mapped.conversation_id)
                    .or_default();
                if !entry.is_empty() && !entry.ends_with('\n') {
                    entry.push('\n');
                }
                entry.push_str(text);
                crate::collaboration::append_space_turn_streaming_text(
                    mapped.conversation_id,
                    text,
                    true,
                );
                !text.is_empty()
            }
            ConversationEvent::ToolCallUpsert { .. } => {
                let step_text = self
                    .pending_step_text
                    .remove(&mapped.conversation_id)
                    .unwrap_or_default();
                let first_tool_in_turn = self.turn_had_tool_call.insert(mapped.conversation_id);
                if !step_text.trim().is_empty() {
                    crate::collaboration::advance_space_turn_streaming_step(mapped.conversation_id);
                }
                if !step_text.trim().is_empty() || first_tool_in_turn {
                    let pool = self.pool.clone();
                    let conversation_id = mapped.conversation_id;
                    let delivery_ctx = self.delivery_context();
                    tokio::spawn(async move {
                        if let Err(error) = crate::collaboration::on_space_turn_tool_call(
                            &pool,
                            conversation_id,
                            &step_text,
                            &delivery_ctx,
                        )
                        .await
                        {
                            tracing::warn!(
                                %conversation_id,
                                %error,
                                "failed to bubble collaboration space mid-turn step"
                            );
                        }
                    });
                }
                false
            }
            ConversationEvent::TurnCompleted { .. }
            | ConversationEvent::TurnFailed { .. }
            | ConversationEvent::TurnCancelled { .. }
            | ConversationEvent::TurnBlocked { .. } => {
                self.pending_step_text.remove(&mapped.conversation_id);
                self.turn_had_tool_call.remove(&mapped.conversation_id);
                false
            }
            _ => false,
        }
    }

    pub(super) async fn event_turn_id(
        &mut self,
        conversation_id: Uuid,
        event: &AgentEvent,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        let current_epoch = db::models::conversation::active_turn_mutation_epoch();
        if self.cached_turn_epoch != current_epoch {
            self.active_turn_cache.clear();
            self.cached_turn_epoch = current_epoch;
        }

        match event {
            AgentEvent::RequestActivity { prompt_id, .. } => {
                request_activity_turn_id(&self.pool, conversation_id, *prompt_id).await
            }
            AgentEvent::PromptStarted { snapshot } => {
                #[cfg(test)]
                {
                    self.turn_db_lookups += 1;
                }
                let turn_id =
                    bind_prompt_turn(&self.pool, conversation_id, &snapshot.id.to_string()).await?;
                if self.active_turn_cache.len() >= 512 {
                    self.active_turn_cache.clear();
                }
                self.active_turn_cache.insert(conversation_id, turn_id);
                Ok(turn_id)
            }
            AgentEvent::PromptFinished { .. } | AgentEvent::TurnCompleted { .. } => {
                #[cfg(test)]
                {
                    self.turn_db_lookups += 1;
                }
                let turn_id =
                    resolve_agent_event_turn_id(&self.pool, conversation_id, event).await?;
                self.active_turn_cache.remove(&conversation_id);
                Ok(turn_id)
            }
            AgentEvent::ConnectionStatusChanged { snapshot }
                if matches!(
                    snapshot.status,
                    AgentConnectionStatus::Disconnected
                        | AgentConnectionStatus::Failed
                        | AgentConnectionStatus::Ready
                ) =>
            {
                self.active_turn_cache.remove(&conversation_id);
                #[cfg(test)]
                {
                    self.turn_db_lookups += 1;
                }
                resolve_agent_event_turn_id(&self.pool, conversation_id, event).await
            }
            event if binds_only_to_in_flight_turn(event) => {
                let turn_id = if let Some(&cached) = self.active_turn_cache.get(&conversation_id) {
                    cached
                } else {
                    #[cfg(test)]
                    {
                        self.turn_db_lookups += 1;
                    }
                    let resolved = in_flight_active_turn_id(&self.pool, conversation_id).await?;
                    if self.active_turn_cache.len() >= 512 {
                        self.active_turn_cache.clear();
                    }
                    self.active_turn_cache.insert(conversation_id, resolved);
                    resolved
                };
                if matches!(event, AgentEvent::Error { .. }) {
                    self.active_turn_cache.remove(&conversation_id);
                }
                Ok(turn_id)
            }
            _ => {
                #[cfg(test)]
                {
                    self.turn_db_lookups += 1;
                }
                resolve_agent_event_turn_id(&self.pool, conversation_id, event).await
            }
        }
    }
}


pub(super) fn should_drain_queued_inputs_after_terminal(event: &ConversationEvent) -> bool {
    let ConversationEvent::TurnFailed { error } = event else {
        return true;
    };
    if let Some(code) = error.code.as_deref()
        && matches!(
            code.to_ascii_lowercase().as_str(),
            "connection_closed"
                | "agent_connection_lost"
                | "auth_required"
                | "authentication_required"
                | "session_unavailable"
                | "session_not_found"
                | "rate_limited"
                | "rate_limit"
                | "usage_limit_reached"
                | "quota_exceeded"
                | "insufficient_quota"
                | "insufficient_balance"
                | "payment_required"
                | "billing_error"
                | "agent_not_installed"
        )
    {
        return false;
    }
    let lower = error.message.to_ascii_lowercase();
    !(lower.contains("connection closed")
        || lower.contains("connection lost")
        || lower.contains("authentication required")
        || lower.contains("not authenticated")
        || lower.contains("session unavailable")
        || lower.contains("rate limit")
        || lower.contains("quota exceeded")
        || lower.contains("insufficient balance")
        || lower.contains("insufficient quota"))
}

pub(super) async fn load_latest_assistant_conclusion(
    pool: &SqlitePool,
    conversation_id: Uuid,
    had_tool_call: bool,
    leftover_step_text: &str,
) -> String {
    let _ = crate::ensure_legacy_jsonl_migrated_on_pool(pool, conversation_id).await;
    if let Ok(turns) = ConversationProjector::project_turns_summary(pool, conversation_id).await {
        let last_user_idx = turns.iter().rposition(|turn| {
            matches!(turn.role, agents::TurnRole::User) && !turn.id.contains(":steer:")
        });
        let round_slice = match last_user_idx {
            Some(idx) => &turns[idx + 1..],
            None => &turns[..],
        };
        if let Some(turn) = round_slice
            .iter()
            .rev()
            .find(|turn| turn.role == agents::TurnRole::Assistant)
            && !turn.blocks.is_empty()
        {
            return space_turn_conclusion_text(&turn.blocks, had_tool_call, leftover_step_text);
        }
    }
    leftover_step_text.to_string()
}

pub(super) fn ephemeral_record(
    mapped: &MappedConversationEventRecord,
    normalized_json: &str,
) -> ConversationEventRecord {
    ConversationEventRecord {
        id: Uuid::new_v4(),
        conversation_id: mapped.conversation_id,
        turn_id: mapped.turn_id,
        binding_id: mapped.binding_id,
        connection_id: Some(mapped.connection_id.clone()),
        prompt_id: mapped.prompt_id.clone(),
        sequence: 0,
        source: mapped.source.to_string(),
        event_kind: mapped.event_kind.clone(),
        event_version: CURRENT_EVENT_VERSION,
        normalized_json: normalized_json.to_string(),
        raw_json: mapped.raw_json.clone(),
        idempotency_key: Some(mapped.idempotency_key.clone()),
        created_at: Utc::now(),
    }
}

pub(super) fn batch_event_from_mapped(
    mapped: &MappedConversationEventRecord,
    normalized_json: String,
    turn_id: Option<Uuid>,
    checkpoint_update: Option<crate::CheckpointMetadataUpdate>,
) -> BatchConversationEvent {
    BatchConversationEvent {
        id: Uuid::new_v4(),
        conversation_id: mapped.conversation_id,
        turn_id,
        binding_id: mapped.binding_id,
        connection_id: Some(mapped.connection_id.clone()),
        prompt_id: mapped.prompt_id.clone(),
        source: mapped.source.to_string(),
        event_kind: mapped.event_kind.clone(),
        normalized_json,
        raw_json: mapped.raw_json.clone(),
        idempotency_key: Some(mapped.idempotency_key.clone()),
        checkpoint_update,
    }
}

#[cfg(test)]
pub(super) async fn append_mapped_event(
    pool: &SqlitePool,
    mapped: &MappedConversationEventRecord,
    normalized_json: &str,
) -> Result<Option<ConversationEventRecord>, sqlx::Error> {
    let initial =
        batch_event_from_mapped(mapped, normalized_json.to_string(), mapped.turn_id, None);
    let mut out =
        ConversationEventAppender::append_batch(pool, std::slice::from_ref(&initial)).await?;
    if let Some(c) = out.committed.pop() {
        return Ok((!c.duplicate).then_some(c.record));
    }
    if let Some((_, error)) = out.failed.pop() {
        if is_foreign_key_constraint(&error) {
            if mapped.turn_id.is_some() {
                let mut retry = initial;
                retry.id = Uuid::new_v4();
                retry.turn_id = None;
                let mut retry_out = ConversationEventAppender::append_batch(pool, &[retry]).await?;
                if let Some(c) = retry_out.committed.pop() {
                    return Ok((!c.duplicate).then_some(c.record));
                }
                if let Some((_, retry_err)) = retry_out.failed.pop() {
                    if is_foreign_key_constraint(&retry_err) {
                        return Ok(None);
                    }
                    return Err(retry_err);
                }
            }
            return Ok(None);
        }
        return Err(error);
    }
    Ok(None)
}

pub(super) fn is_foreign_key_constraint(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Database(database) => {
            database.code().as_deref() == Some("787")
                || database
                    .message()
                    .to_ascii_uppercase()
                    .contains("FOREIGN KEY")
        }
        _ => false,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimeEventRecordError {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Conversation(#[from] ConversationServiceError),
}

pub(super) type RecorderFlushSender = mpsc::UnboundedSender<(Uuid, tokio::sync::oneshot::Sender<()>)>;

pub(super) static ACTIVE_RECORDER_FLUSHERS: std::sync::LazyLock<std::sync::Mutex<Vec<RecorderFlushSender>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Vec::new()));

/// Flush any buffered streaming deltas for `conversation_id` across active persistence loops
/// before detaching or switching its ACP session (Step 3A #15).
pub async fn flush_conversation_persistence(conversation_id: Uuid) {
    let senders = {
        let Ok(mut guard) = ACTIVE_RECORDER_FLUSHERS.lock() else {
            return;
        };
        guard.retain(|tx| !tx.is_closed());
        guard.clone()
    };
    for tx in senders {
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        if tx.send((conversation_id, ack_tx)).is_ok() {
            let _ = tokio::time::timeout(std::time::Duration::from_millis(500), ack_rx).await;
        }
    }
}

/// Start the durable runtime-event bridge for a host composition root.
pub fn start_agent_event_persistence(
    context: ConversationContext,
    receiver: mpsc::Receiver<AgentEventEnvelope>,
) -> JoinHandle<()> {
    start_agent_event_persistence_with_observer(context, receiver, |_| {})
}

/// Same persist loop as [`start_agent_event_persistence`], with an observer for
/// host-specific live fan-out (desktop/headless `agent-events`).
pub fn start_agent_event_persistence_with_observer(
    context: ConversationContext,
    receiver: mpsc::Receiver<AgentEventEnvelope>,
    on_envelope: impl FnMut(&AgentEventEnvelope) + Send + 'static,
) -> JoinHandle<()> {
    start_agent_event_persistence_loop(
        move || ConversationAgentEventRecorder::with_context(context.clone()),
        receiver,
        on_envelope,
    )
}

pub(super) fn start_agent_event_persistence_loop(
    mut make_recorder: impl FnMut() -> ConversationAgentEventRecorder + Send + 'static,
    mut receiver: mpsc::Receiver<AgentEventEnvelope>,
    mut on_envelope: impl FnMut(&AgentEventEnvelope) + Send + 'static,
) -> JoinHandle<()> {
    let (flush_tx, mut flush_rx) =
        mpsc::unbounded_channel::<(Uuid, tokio::sync::oneshot::Sender<()>)>();
    if let Ok(mut guard) = ACTIVE_RECORDER_FLUSHERS.lock() {
        guard.retain(|tx| !tx.is_closed());
        guard.push(flush_tx);
    }
    tokio::spawn(async move {
        use futures::FutureExt as _;

        loop {
            let mut recorder = make_recorder();

            let step = std::panic::AssertUnwindSafe(async {
                loop {
                    let idle_deadline = recorder.next_idle_deadline();
                    tokio::select! {
                        _ = async {
                            match idle_deadline {
                                Some(deadline) => tokio::time::sleep_until(deadline).await,
                                None => std::future::pending::<()>().await,
                            }
                        } => {
                            if let Err(error) = recorder.flush_due().await {
                                tracing::warn!(%error, "failed to flush conversation events");
                            }
                        }
                        Some((conversation_id, ack_tx)) = flush_rx.recv() => {
                            if let Err(error) = recorder.flush_conversation(conversation_id).await {
                                tracing::warn!(
                                    %conversation_id,
                                    %error,
                                    "failed to flush conversation events before detach"
                                );
                            }
                            let _ = ack_tx.send(());
                        }
                        received = receiver.recv() => {
                            match received {
                                Some(envelope) => {
                                    if let Err(error) = recorder.record_buffered(&envelope).await {
                                        tracing::warn!(
                                            sequence = envelope.sequence,
                                            %error,
                                            "failed to persist agent runtime event"
                                        );
                                    }
                                    on_envelope(&envelope);
                                }
                                None => {
                                    if let Err(error) = recorder.flush_buffered().await {
                                        tracing::warn!(%error, "failed to flush conversation events");
                                    }
                                    break;
                                }
                            }
                        }
                    }
                }
            })
            .catch_unwind()
            .await;

            match step {
                Ok(()) => break,
                Err(_) => {
                    tracing::error!(
                        "agent event persistence worker panicked; respawning to keep receiver alive"
                    );
                }
            }
        }
    })
}

