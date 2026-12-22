use std::{sync::Arc, time::Duration};

use agents::{AgentId, ConversationInputPayload};
use db::models::{conversation::DbConversationSummary, conversation_turn::ConversationTurnRecord};
use serde::Serialize;
use thiserror::Error;
use tokio::{
    sync::broadcast::{
        self,
        error::{RecvError, TryRecvError},
    },
    time::Instant,
};
use uuid::Uuid;

use crate::{
    ConversationContext, ConversationInputControl, ConversationInputSubmission,
    ConversationRelationControl, ConversationSessionService, SubmitConversationInput,
};

#[derive(Debug, Error)]
pub enum ScopedConversationControlError {
    #[error("invalid conversation id")]
    InvalidConversationId,
    #[error("invalid operation id")]
    InvalidOperationId,
    #[error("conversation is outside the companion scope")]
    OutOfScope,
    #[error("conversation has no configured agent")]
    MissingAgent,
    #[error("{0}")]
    Internal(String),
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedConversationWait {
    pub conversation_id: Uuid,
    pub ready: bool,
    pub timed_out: bool,
    pub last_sequence: i64,
    pub turn_id: Option<Uuid>,
    pub turn_status: Option<String>,
}

/// Capability-scoped facade used by the per-session companion. It deliberately
/// exposes only durable input and read-only wait; authority is derived from the
/// parent/descendant relation on every call rather than from a guessed UUID.
#[derive(Clone)]
pub struct ScopedConversationControl {
    context: ConversationContext,
}

impl ScopedConversationControl {
    pub fn new(context: ConversationContext) -> Self {
        Self { context }
    }

    pub fn delivery_context(&self) -> crate::collaboration::DeliveryContext {
        crate::collaboration::DeliveryContext {
            publisher: Some(self.context.event_publisher.clone()),
            dispatcher: Some(Arc::new(ServiceIdleDispatcher {
                context: self.context.clone(),
            })),
            interruptor: Some(Arc::new(ServiceTurnInterruptor {
                context: self.context.clone(),
            })),
            steerer: Some(Arc::new(ServiceTurnSteerer {
                context: self.context.clone(),
            })),
            input_edit_locks: Some(self.context.input_edit_locks.clone()),
            space_changed: None,
        }
    }

    pub async fn submit_text(
        &self,
        parent_conversation_id: Uuid,
        conversation_id: &str,
        operation_id: &str,
        text: &str,
    ) -> Result<ConversationInputSubmission, ScopedConversationControlError> {
        let conversation_id = Uuid::parse_str(conversation_id)
            .map_err(|_| ScopedConversationControlError::InvalidConversationId)?;
        let operation_id = Uuid::parse_str(operation_id)
            .map_err(|_| ScopedConversationControlError::InvalidOperationId)?;
        let summary = self
            .authorize(parent_conversation_id, conversation_id)
            .await?;
        let agent_id = summary
            .agent_id
            .ok_or(ScopedConversationControlError::MissingAgent)
            .and_then(|agent_id| {
                AgentId::parse(agent_id.as_ref())
                    .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))
            })?;
        let inputs = ConversationInputControl::with_publisher(
            self.context.deployment.db().pool.clone(),
            self.context.event_publisher.clone(),
        );
        let submitted = inputs
            .submit(SubmitConversationInput {
                conversation_id,
                operation_id,
                payload: ConversationInputPayload {
                    continuation_policy: None,
                    expected_binding_revision: None,
                    agent_id,
                    workspace_id: summary.workspace_id,
                    executor_profile_id: None,
                    text: text.to_string(),
                    display_text: None,
                    images: Vec::new(),
                    mode_override: None,
                    config_overrides: Vec::new(),
                    workflow_refs: Vec::new(),
                    file_refs: Vec::new(),
                    internal_prompt_contributions: Vec::new(),
                    collaboration_origin: None,
                    provider_instance_id: None,
                    visibility: agents::ConversationInputVisibility::User,
                    internal_event_kind: None,
                },
                principal: serde_json::json!({
                    "kind": "companion",
                    "parentConversationId": parent_conversation_id,
                }),
            })
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?;
        let service = ConversationSessionService::new(self.context.clone());
        let dispatched = service
            .dispatch_next_queued_input(conversation_id)
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?;
        let input = inputs
            .find(conversation_id, submitted.id)
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?;
        let turn = match (dispatched, input.turn_id) {
            (Some(turn), Some(turn_id)) if turn.turn_id == turn_id => Some(turn),
            (_, Some(turn_id)) => service
                .turn_snapshot(turn_id)
                .await
                .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?,
            (_, None) => None,
        };
        Ok(ConversationInputSubmission { input, turn })
    }

    pub async fn wait(
        &self,
        parent_conversation_id: Uuid,
        conversation_id: &str,
        after_sequence: Option<i64>,
        wait_ms: Option<u64>,
    ) -> Result<ScopedConversationWait, ScopedConversationControlError> {
        let conversation_id = Uuid::parse_str(conversation_id)
            .map_err(|_| ScopedConversationControlError::InvalidConversationId)?;
        self.authorize(parent_conversation_id, conversation_id)
            .await?;
        // Subscribe before the first snapshot so an append landing in between
        // still wakes the next sleep.
        let wakes = if wait_ms.is_some() {
            self.context.event_publisher.subscribe_conversation_wakes()
        } else {
            None
        };
        wait_until_ready(conversation_id, wait_ms, wakes, WAKE_FALLBACK_POLL, || {
            self.wait_snapshot(conversation_id, after_sequence)
        })
        .await
    }

    /// Steer a turn that collaboration policy has already authorized.
    /// This never submits a queued input.
    pub async fn steer_authorized(
        &self,
        conversation_id: Uuid,
        operation_id: Uuid,
        expected_turn_id: Uuid,
        text: &str,
        principal: serde_json::Value,
    ) -> Result<crate::ConversationSteeringReceipt, crate::ConversationServiceError> {
        ConversationSessionService::new(self.context.clone())
            .steer(crate::ConversationSteerInput {
                conversation_id,
                operation_id,
                expected_turn_id,
                text: text.to_string(),
                display_text: None,
                images: Vec::new(),
                file_refs: Vec::new(),
                mode_override: None,
                config_overrides: Vec::new(),
                principal,
                promoted_input_id: None,
                promoted_input_expected_revision: None,
                allow_interrupt_restart: false,
            })
            .await
    }

    pub async fn cancel_turn(
        &self,
        parent_conversation_id: Uuid,
        conversation_id: &str,
        reason: Option<String>,
    ) -> Result<(), ScopedConversationControlError> {
        let conversation_id = Uuid::parse_str(conversation_id)
            .map_err(|_| ScopedConversationControlError::InvalidConversationId)?;
        self.authorize(parent_conversation_id, conversation_id)
            .await?;
        ConversationSessionService::new(self.context.clone())
            .cancel_turn(conversation_id, reason)
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))
    }

    async fn wait_snapshot(
        &self,
        conversation_id: Uuid,
        after_sequence: Option<i64>,
    ) -> Result<ScopedConversationWait, ScopedConversationControlError> {
        let pool = &self.context.deployment.db().pool;
        let last_sequence = sqlx::query_scalar::<_, i64>(
            "SELECT COALESCE(MAX(sequence), 0) FROM conversation_events WHERE conversation_id = ?",
        )
        .bind(conversation_id)
        .fetch_one(pool)
        .await
        .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?;
        let turn = ConversationTurnRecord::latest_for_conversation(pool, conversation_id)
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?;
        let turn_terminal = turn.as_ref().is_some_and(|turn| {
            !matches!(
                turn.status.as_str(),
                "pending" | "queued" | "running" | "blocked"
            )
        });
        let cursor_advanced = after_sequence.is_some_and(|cursor| last_sequence > cursor);
        Ok(ScopedConversationWait {
            conversation_id,
            ready: cursor_advanced || turn_terminal,
            timed_out: false,
            last_sequence,
            turn_id: turn.as_ref().map(|turn| turn.id),
            turn_status: turn.map(|turn| turn.status),
        })
    }

    async fn authorize(
        &self,
        parent_conversation_id: Uuid,
        conversation_id: Uuid,
    ) -> Result<DbConversationSummary, ScopedConversationControlError> {
        let pool = &self.context.deployment.db().pool;
        ConversationRelationControl::new(pool.clone())
            .companion_scope_target(parent_conversation_id, conversation_id)
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?
            .ok_or(ScopedConversationControlError::OutOfScope)
    }
}

/// Re-check interval while subscribed to publisher wakes. Only a safety net for
/// writes that bypass the publisher or wakes dropped by a lagged receiver.
const WAKE_FALLBACK_POLL: Duration = Duration::from_secs(1);
/// Re-check interval when the publisher offers no wake signal.
const UNSIGNALLED_POLL: Duration = Duration::from_millis(100);
const MAX_WAIT_MS: u64 = 60_000;

/// Snapshot until ready, sleeping between checks until `conversation_id` is woken,
/// the fallback interval elapses, or the deadline passes. `wait_ms: None` returns
/// the first snapshot; `Some(0)` waits without a deadline.
async fn wait_until_ready<F, Fut>(
    conversation_id: Uuid,
    wait_ms: Option<u64>,
    mut wakes: Option<broadcast::Receiver<Uuid>>,
    fallback_poll: Duration,
    mut snapshot: F,
) -> Result<ScopedConversationWait, ScopedConversationControlError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<ScopedConversationWait, ScopedConversationControlError>>,
{
    let deadline = wait_ms
        .filter(|value| *value > 0)
        .map(|value| Instant::now() + Duration::from_millis(value.min(MAX_WAIT_MS)));

    loop {
        drain_pending_wakes(&mut wakes);
        let snapshot = snapshot().await?;
        if snapshot.ready || wait_ms.is_none() {
            return Ok(snapshot);
        }
        let now = Instant::now();
        if deadline.is_some_and(|deadline| now >= deadline) {
            return Ok(ScopedConversationWait {
                timed_out: true,
                ..snapshot
            });
        }
        let interval = if wakes.is_some() {
            fallback_poll
        } else {
            UNSIGNALLED_POLL
        };
        let nap = deadline.map_or(interval, |deadline| interval.min(deadline - now));
        let Some(receiver) = wakes.as_mut() else {
            tokio::time::sleep(nap).await;
            continue;
        };
        let woken = tokio::time::timeout(nap, async {
            loop {
                match receiver.recv().await {
                    Ok(id) if id == conversation_id => return true,
                    Ok(_) => {}
                    // Missed wakes may include ours: re-check now.
                    Err(RecvError::Lagged(_)) => return true,
                    Err(RecvError::Closed) => return false,
                }
            }
        })
        .await;
        if matches!(woken, Ok(false)) {
            // Publisher gone: fall back to plain polling.
            wakes = None;
        }
    }
}

/// Discard wakes already queued so a burst costs one snapshot, not one per wake.
/// Safe because the publisher sends a wake only after its commit: every wake
/// taken here belongs to a commit the snapshot that follows will read, and a
/// wake sent after this drain stays queued and ends the next sleep.
fn drain_pending_wakes(wakes: &mut Option<broadcast::Receiver<Uuid>>) {
    let Some(receiver) = wakes.as_mut() else {
        return;
    };
    loop {
        match receiver.try_recv() {
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Closed) => {
                // Publisher gone: fall back to plain polling.
                *wakes = None;
                return;
            }
        }
    }
}

struct ServiceIdleDispatcher {
    context: ConversationContext,
}

#[async_trait::async_trait]
impl crate::collaboration::IdleTurnDispatcher for ServiceIdleDispatcher {
    async fn start_if_idle(&self, conversation_id: Uuid) -> Result<Option<Uuid>, String> {
        match ConversationSessionService::new(self.context.clone())
            .dispatch_next_queued_input(conversation_id)
            .await
        {
            Ok(Some(turn)) => Ok(Some(turn.turn_id)),
            Ok(None) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Stops a turn the collaboration layer has already authorized. Authority comes
/// from same-group membership there, not from the companion relation, so this
/// deliberately bypasses `authorize`.
struct ServiceTurnInterruptor {
    context: ConversationContext,
}

#[async_trait::async_trait]
impl crate::collaboration::TurnInterruptor for ServiceTurnInterruptor {
    async fn interrupt_turn(
        &self,
        conversation_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), String> {
        ConversationSessionService::new(self.context.clone())
            .cancel_turn(conversation_id, reason)
            .await
            .map_err(|error| error.to_string())
    }
}

struct ServiceTurnSteerer {
    context: ConversationContext,
}

#[async_trait::async_trait]
impl crate::collaboration::TurnSteerer for ServiceTurnSteerer {
    async fn should_insert_user_messages(&self) -> bool {
        let config = self.context.deployment.config().read().await;
        config.effective_collaboration_message_send_mode()
            == services::services::config::MessageSendMode::Insert
    }

    async fn steer_turn(
        &self,
        request: crate::collaboration::CollaborationSteerRequest,
    ) -> Result<crate::collaboration::CollaborationSteerOutcome, String> {
        let receipt = ConversationSessionService::new(self.context.clone())
            .steer(crate::ConversationSteerInput {
                conversation_id: request.conversation_id,
                operation_id: request.operation_id,
                expected_turn_id: request.expected_turn_id,
                text: request.text,
                display_text: request.display_text,
                images: Vec::new(),
                file_refs: Vec::new(),
                mode_override: None,
                config_overrides: Vec::new(),
                principal: request.principal,
                promoted_input_id: request.promoted_input_id,
                promoted_input_expected_revision: request.promoted_input_expected_revision,
                allow_interrupt_restart: true,
            })
            .await
            .map_err(|error| error.to_string())?;
        if receipt.status == crate::ConversationSteeringStatus::Accepted {
            let delivery_mode = receipt
                .delivery_mode
                .unwrap_or(agents::ConversationSteeringDeliveryMode::InterruptRestart);
            let turn_id = match delivery_mode {
                agents::ConversationSteeringDeliveryMode::Native => Some(receipt.expected_turn_id),
                agents::ConversationSteeringDeliveryMode::InterruptRestart => {
                    receipt.restarted_turn_id
                }
            };
            Ok(crate::collaboration::CollaborationSteerOutcome {
                delivery_mode,
                turn_id,
            })
        } else {
            Err(receipt
                .message
                .unwrap_or_else(|| "steering was not accepted".to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

    use tokio::task::JoinHandle;

    use super::*;

    fn snapshot_fn(
        conversation_id: Uuid,
        after_sequence: i64,
        sequence: Arc<AtomicI64>,
        calls: Arc<AtomicUsize>,
    ) -> impl FnMut() -> std::future::Ready<
        Result<ScopedConversationWait, ScopedConversationControlError>,
    > {
        move || {
            calls.fetch_add(1, Ordering::SeqCst);
            let last_sequence = sequence.load(Ordering::SeqCst);
            std::future::ready(Ok(ScopedConversationWait {
                conversation_id,
                ready: last_sequence > after_sequence,
                timed_out: false,
                last_sequence,
                turn_id: None,
                turn_status: Some("running".to_string()),
            }))
        }
    }

    /// A `wait_until_ready` running on its own task against a fake snapshot that
    /// turns ready once `sequence` exceeds 5. Tests run on a paused clock and
    /// drive it with `send`, `advance`, and `settle`.
    struct Waiter {
        conversation_id: Uuid,
        sequence: Arc<AtomicI64>,
        calls: Arc<AtomicUsize>,
        task: JoinHandle<Result<ScopedConversationWait, ScopedConversationControlError>>,
    }

    impl Waiter {
        fn spawn(
            wait_ms: Option<u64>,
            wakes: Option<broadcast::Receiver<Uuid>>,
            fallback_poll: Duration,
        ) -> Self {
            let conversation_id = Uuid::new_v4();
            let sequence = Arc::new(AtomicI64::new(5));
            let calls = Arc::new(AtomicUsize::new(0));
            let task = tokio::spawn(wait_until_ready(
                conversation_id,
                wait_ms,
                wakes,
                fallback_poll,
                snapshot_fn(conversation_id, 5, sequence.clone(), calls.clone()),
            ));
            Self {
                conversation_id,
                sequence,
                calls,
                task,
            }
        }

        fn snapshots(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        fn commit(&self, sequence: i64) {
            self.sequence.store(sequence, Ordering::SeqCst);
        }

        async fn finish(self) -> ScopedConversationWait {
            assert!(self.task.is_finished(), "wait is still pending");
            self.task.await.unwrap().unwrap()
        }
    }

    /// Let the waiter task run until it parks again without moving the clock.
    async fn settle() {
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn wait_rechecks_immediately_when_wake_arrives_during_stale_snapshot() {
        let conversation_id = Uuid::new_v4();
        let (wake_tx, wake_rx) = broadcast::channel(16);
        let sequence = Arc::new(AtomicI64::new(5));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut snapshot = snapshot_fn(conversation_id, 5, sequence.clone(), calls.clone());

        let start = Instant::now();
        let result = wait_until_ready(
            conversation_id,
            Some(30_000),
            Some(wake_rx),
            WAKE_FALLBACK_POLL,
            || {
                let captured = snapshot();
                // Commit after the first read but before its stale result reaches the waiter.
                if calls.load(Ordering::SeqCst) == 1 {
                    sequence.store(6, Ordering::SeqCst);
                    wake_tx.send(conversation_id).unwrap();
                }
                captured
            },
        )
        .await
        .unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(result.ready);
        assert_eq!(result.last_sequence, 6);
    }

    #[tokio::test(start_paused = true)]
    async fn wait_wakes_on_own_conversation_signal_only() {
        let (wake_tx, wake_rx) = broadcast::channel(16);
        let waiter = Waiter::spawn(Some(30_000), Some(wake_rx), Duration::from_secs(30));
        settle().await;
        assert_eq!(waiter.snapshots(), 1);

        // A wake for another conversation must not trigger a re-check.
        wake_tx.send(Uuid::new_v4()).unwrap();
        settle().await;
        assert_eq!(waiter.snapshots(), 1);
        assert!(!waiter.task.is_finished());

        waiter.commit(6);
        wake_tx.send(waiter.conversation_id).unwrap();
        settle().await;
        assert_eq!(waiter.snapshots(), 2);
        let result = waiter.finish().await;
        assert!(result.ready);
        assert!(!result.timed_out);
        assert_eq!(result.last_sequence, 6);
    }

    #[tokio::test(start_paused = true)]
    async fn wait_coalesces_burst_wakes_into_one_snapshot() {
        let (wake_tx, wake_rx) = broadcast::channel(16);
        let waiter = Waiter::spawn(Some(30_000), Some(wake_rx), Duration::from_secs(30));
        settle().await;
        assert_eq!(waiter.snapshots(), 1);

        // Burst of commits that do not make the wait ready yet.
        for _ in 0..5 {
            wake_tx.send(waiter.conversation_id).unwrap();
            wake_tx.send(Uuid::new_v4()).unwrap();
        }
        settle().await;
        assert_eq!(waiter.snapshots(), 2, "burst must cost one snapshot");
        assert!(!waiter.task.is_finished());

        // A wake sent after the drain is not lost.
        waiter.commit(6);
        wake_tx.send(waiter.conversation_id).unwrap();
        settle().await;
        assert_eq!(waiter.snapshots(), 3);
        let result = waiter.finish().await;
        assert!(result.ready);
        assert_eq!(result.last_sequence, 6);
    }

    #[tokio::test(start_paused = true)]
    async fn wait_rechecks_once_when_receiver_lags() {
        let (wake_tx, wake_rx) = broadcast::channel(2);
        let waiter = Waiter::spawn(Some(30_000), Some(wake_rx), Duration::from_secs(30));
        settle().await;

        // Overflowing the buffer with other ids may have dropped ours.
        for _ in 0..5 {
            wake_tx.send(Uuid::new_v4()).unwrap();
        }
        settle().await;
        assert_eq!(waiter.snapshots(), 2);
        assert!(!waiter.task.is_finished());
    }

    #[tokio::test(start_paused = true)]
    async fn wait_rechecks_on_fallback_poll_without_wakes() {
        let (_wake_tx, wake_rx) = broadcast::channel::<Uuid>(16);
        let waiter = Waiter::spawn(Some(30_000), Some(wake_rx), Duration::from_secs(1));
        settle().await;
        assert_eq!(waiter.snapshots(), 1);

        tokio::time::advance(Duration::from_millis(999)).await;
        settle().await;
        assert_eq!(waiter.snapshots(), 1);

        waiter.commit(6);
        tokio::time::advance(Duration::from_millis(1)).await;
        settle().await;
        assert_eq!(waiter.snapshots(), 2);
        assert!(waiter.finish().await.ready);
    }

    #[tokio::test(start_paused = true)]
    async fn wait_falls_back_to_polling_when_publisher_closes_during_drain() {
        let (wake_tx, wake_rx) = broadcast::channel(16);
        let waiter = Waiter::spawn(Some(30_000), Some(wake_rx), Duration::from_secs(30));
        settle().await;

        // The drain after this wake sees Closed and must switch to polling
        // instead of sleeping out the 30 s fallback.
        wake_tx.send(waiter.conversation_id).unwrap();
        drop(wake_tx);
        settle().await;
        assert_eq!(waiter.snapshots(), 2);

        tokio::time::advance(UNSIGNALLED_POLL).await;
        settle().await;
        assert_eq!(waiter.snapshots(), 3);
        assert!(!waiter.task.is_finished());
    }

    #[tokio::test(start_paused = true)]
    async fn wait_times_out_with_last_snapshot_when_nothing_happens() {
        let (_wake_tx, wake_rx) = broadcast::channel::<Uuid>(16);
        let waiter = Waiter::spawn(Some(150), Some(wake_rx), Duration::from_secs(30));
        settle().await;

        tokio::time::advance(Duration::from_millis(149)).await;
        settle().await;
        assert_eq!(waiter.snapshots(), 1);
        assert!(!waiter.task.is_finished());

        tokio::time::advance(Duration::from_millis(1)).await;
        settle().await;
        assert_eq!(waiter.snapshots(), 2);
        let result = waiter.finish().await;
        assert!(result.timed_out);
        assert!(!result.ready);
        assert_eq!(result.last_sequence, 5);
    }

    #[tokio::test(start_paused = true)]
    async fn wait_ms_zero_waits_past_max_wait() {
        let (wake_tx, wake_rx) = broadcast::channel(16);
        let waiter = Waiter::spawn(Some(0), Some(wake_rx), Duration::from_secs(30));
        settle().await;

        // 90 s is past MAX_WAIT_MS; only explicit positive waits are capped.
        for _ in 0..3 {
            tokio::time::advance(Duration::from_secs(30)).await;
            settle().await;
        }
        assert_eq!(waiter.snapshots(), 4);
        assert!(!waiter.task.is_finished());

        waiter.commit(6);
        wake_tx.send(waiter.conversation_id).unwrap();
        settle().await;
        let result = waiter.finish().await;
        assert!(result.ready);
        assert!(!result.timed_out);
    }

    #[tokio::test(start_paused = true)]
    async fn wait_without_wait_ms_returns_first_snapshot() {
        let conversation_id = Uuid::new_v4();
        let calls = Arc::new(AtomicUsize::new(0));
        let result = wait_until_ready(
            conversation_id,
            None,
            None,
            WAKE_FALLBACK_POLL,
            snapshot_fn(
                conversation_id,
                5,
                Arc::new(AtomicI64::new(5)),
                calls.clone(),
            ),
        )
        .await
        .unwrap();
        assert!(!result.ready);
        assert!(!result.timed_out);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn wait_polls_quickly_when_publisher_has_no_signal() {
        let waiter = Waiter::spawn(Some(5_000), None, Duration::from_secs(30));
        settle().await;
        assert_eq!(waiter.snapshots(), 1);

        tokio::time::advance(UNSIGNALLED_POLL).await;
        settle().await;
        assert_eq!(waiter.snapshots(), 2);

        waiter.commit(7);
        tokio::time::advance(UNSIGNALLED_POLL).await;
        settle().await;
        assert_eq!(waiter.snapshots(), 3);
        let result = waiter.finish().await;
        assert!(result.ready);
        assert_eq!(result.last_sequence, 7);
    }
}
