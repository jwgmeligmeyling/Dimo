use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use agents::{
    AgentId, AgentPermissionResponse, AgentSessionControlsSnapshot, AgentSessionId,
    CancelAgentPromptInput,
    conversation::{
        ConversationAgentConnectionStatus, ConversationError, ConversationEvent,
        ConversationPermissionResponse, ConversationQuestionResponse, ConversationTimelineRow,
    },
};
use chrono::{DateTime, Utc};
use db::models::{
    conversation::{ConversationAgentBindingRecord, ConversationRecord},
    conversation_side_effects::ConversationPermissionRecord,
    conversation_turn::ConversationTurnRecord,
    session::{Session, SessionStatus},
    session_checkpoint::SessionCheckpoint,
};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{
    ConversationSessionService, is_in_flight_turn_status, parse_agent_connection_id,
    parse_agent_prompt_id, spawn_turn_end_collaboration_cleanup,
};
use crate::{ConversationInputControl, ConversationProjector, ConversationServiceError};

impl ConversationSessionService {
    pub async fn cancel_turn(
        &self,
        conversation_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), ConversationServiceError> {
        self.cancel_turn_inner(conversation_id, reason, None, true)
            .await
    }

    pub(super) async fn cancel_specific_turn(
        &self,
        conversation_id: Uuid,
        expected_turn_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), ConversationServiceError> {
        self.cancel_turn_inner(conversation_id, reason, Some(expected_turn_id), false)
            .await
    }

    async fn cancel_turn_inner(
        &self,
        conversation_id: Uuid,
        reason: Option<String>,
        expected_turn_id: Option<Uuid>,
        cancel_queued_when_idle: bool,
    ) -> Result<(), ConversationServiceError> {
        // Share the exact same per-Conversation critical section as start_turn.
        // Without this, a Workflow can expose its child Conversation as running,
        // receive Pause while the first prompt is still being prepared, and then
        // start a follow-up before the first Turn has committed its active pointer.
        // The two Agent bindings race and the old connection's close event can fail
        // the new Turn. Holding this guard makes Pause an acknowledged boundary:
        // when it returns, any concurrent start has either committed and been
        // cancelled, or never existed.
        let (snapshot, turn_id) = {
            let turn_lock = self.turn_lock(conversation_id).await;
            let _turn_guard = turn_lock.lock().await;
            let snapshot = self.runtime_snapshot(conversation_id).await;
            let pool = &self.ctx.deployment.db().pool;
            let persisted_turn_id = ConversationRecord::find_by_id(pool, conversation_id)
                .await?
                .and_then(|conversation| conversation.active_turn_id);
            let turn_id = match persisted_turn_id.or(snapshot.active_turn_id) {
                Some(turn_id) => ConversationTurnRecord::find_by_id(pool, turn_id)
                    .await?
                    .filter(|turn| is_in_flight_turn_status(&turn.status))
                    .map(|turn| turn.id),
                None if expected_turn_id.is_none() => {
                    ConversationTurnRecord::latest_for_conversation(pool, conversation_id)
                        .await?
                        .filter(|turn| is_in_flight_turn_status(&turn.status))
                        .map(|turn| turn.id)
                }
                None => None,
            };
            if let Some(expected) = expected_turn_id
                && turn_id != Some(expected)
            {
                return Ok(());
            }
            if turn_id.is_none() && cancel_queued_when_idle {
                // Optimistic "generating" with no Turn yet: the durable input is
                // queued. Stop must cancel it, or reload shows "queued" forever.
                let inputs = ConversationInputControl::with_publisher(
                    pool.clone(),
                    self.ctx.event_publisher.clone(),
                );
                if let Err(error) = inputs.cancel_queued(conversation_id).await {
                    tracing::warn!(
                        %conversation_id,
                        %error,
                        "failed to cancel queued conversation inputs with no in-flight turn"
                    );
                }
            }
            (snapshot, turn_id)
        };
        if expected_turn_id.is_some() && turn_id.is_none() {
            return Ok(());
        }
        let cancel_target = match (
            snapshot
                .connection_id
                .as_deref()
                .and_then(parse_agent_connection_id),
            snapshot
                .active_prompt_id
                .as_deref()
                .and_then(parse_agent_prompt_id),
        ) {
            (Some(connection_id), Some(prompt_id)) => Some((connection_id, prompt_id)),
            _ => {
                self.ctx
                    .agent_runtime
                    .live_cancel_target(AgentSessionId(conversation_id))
                    .await
            }
        };
        if let Some((connection_id, prompt_id)) = cancel_target {
            if let Err(error) = self
                .ctx
                .agent_runtime
                .cancel_prompt(CancelAgentPromptInput {
                    connection_id,
                    session_id: AgentSessionId(conversation_id),
                    prompt_id,
                })
                .await
            {
                // The runtime may already be dead (auth expiry, crashed process, lost
                // transport). The user's cancel intent must still settle the durable
                // turn locally instead of leaving the composer stuck forever.
                tracing::warn!(
                    %conversation_id,
                    %prompt_id,
                    %error,
                    "Agent prompt cancellation failed; settling turn locally"
                );
            }
        } else {
            // Handshake / session-load retries have no prompt yet. Drop the live
            // connection so Stop aborts `session/new` instead of waiting it out.
            self.drop_live_agent_connection(conversation_id).await;
        }
        let Some(turn_id) = turn_id else {
            return Ok(());
        };
        crate::runtime_events::flush_conversation_persistence(conversation_id).await;
        self.ctx
            .event_publisher
            .flush_conversation(conversation_id)
            .await;
        let settled_here = {
            let turn_lock = self.turn_lock(conversation_id).await;
            let _turn_guard = turn_lock.lock().await;
            let pool = &self.ctx.deployment.db().pool;
            if let Some((_, prompt_id)) = cancel_target
                && let Err(error) =
                    ConversationTurnRecord::set_prompt_id(pool, turn_id, &prompt_id.to_string())
                        .await
            {
                tracing::warn!(
                    %conversation_id,
                    %turn_id,
                    %prompt_id,
                    %error,
                    "failed to persist prompt_id while cancelling turn"
                );
            }
            let still_in_flight = ConversationTurnRecord::find_by_id(pool, turn_id)
                .await?
                .is_some_and(|turn| is_in_flight_turn_status(&turn.status));
            if still_in_flight {
                crate::handoff::settle(pool, turn_id).await?;
                self.void_pending_turn_interactions(conversation_id, turn_id)
                    .await?;
                self.append_event(
                    conversation_id,
                    Some(turn_id),
                    "runtime",
                    ConversationEvent::TurnCancelled {
                        reason: reason.clone(),
                    },
                    Some(format!("turn:{turn_id}:cancelled")),
                )
                .await?;
            }
            if ConversationRecord::find_by_id(pool, conversation_id)
                .await?
                .and_then(|conversation| conversation.active_turn_id)
                == Some(turn_id)
            {
                ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
            }
            still_in_flight
        };
        if settled_here {
            spawn_turn_end_collaboration_cleanup(self.ctx.clone(), conversation_id, false, None);
        }
        self.update_runtime_state(conversation_id, |state| {
            if state.active_turn_id.is_none() || state.active_turn_id == Some(turn_id) {
                state.turn_in_flight = false;
                state.active_turn_id = None;
                state.active_prompt_id = None;
                state.pending_permission_id = None;
                state.pending_question_id = None;
                state.recovery_status = reason;
            }
        })
        .await;
        self.spawn_dispatch_queued_after_bind(conversation_id);
        Ok(())
    }

    /// Read-only atomic preflight check before rewinding a conversation and optionally
    /// restoring workspace files from a Git `CheckpointRef`.
    ///
    /// Aborts with zero partial mutation (neither SQLite/engine state nor the working tree
    /// is touched) if:
    /// - `user_ordinal < 0`,
    /// - the conversation does not exist,
    /// - a turn is currently in flight,
    /// - a turn anchor for `user_ordinal` is missing when turns exist, or
    /// - `restore_files` is `true` and the workspace Git repo or checkpoint commit OID
    ///   cannot be resolved.
    pub async fn preflight_rewind(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
        restore_files: bool,
    ) -> Result<(), ConversationServiceError> {
        self.preflight_rewind_with_checkpoint(conversation_id, user_ordinal, restore_files, None)
            .await
    }

    pub async fn preflight_rewind_with_checkpoint(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
        restore_files: bool,
        checkpoint_handle: Option<&agents::checkpoint_ref::CheckpointRefHandle>,
    ) -> Result<(), ConversationServiceError> {
        if user_ordinal < 0 {
            return Err(ConversationServiceError::BadRequest(
                "ordinal must be non-negative".into(),
            ));
        }
        let pool = &self.ctx.deployment.db().pool;
        let conversation = ConversationRecord::find_by_id(pool, conversation_id).await?;
        let session = Session::find_by_id(pool, conversation_id).await?;
        let workspace_id = match (&conversation, &session) {
            (Some(conv), _) => conv.workspace_id,
            (None, Some(sess)) => sess.workspace_id,
            (None, None) => {
                return Err(ConversationServiceError::NotFound(
                    "Conversation not found".into(),
                ));
            }
        };

        if let Some(ref conv) = conversation
            && let Some(active_turn_id) = conv.active_turn_id
            && let Some(active_turn) =
                ConversationTurnRecord::find_by_id(pool, active_turn_id).await?
            && is_in_flight_turn_status(&active_turn.status)
        {
            return Err(ConversationServiceError::Conflict(
                "Cannot truncate while a Turn is in flight".into(),
            ));
        }

        let turn_count: i64 =
            sqlx::query_scalar("SELECT COUNT(1) FROM conversation_turns WHERE conversation_id = ?")
                .bind(conversation_id)
                .fetch_one(pool)
                .await?;
        if turn_count > 0 {
            let anchor_exists: i64 = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM conversation_turns WHERE conversation_id = ? AND ordinal >= ?)",
            )
            .bind(conversation_id)
            .bind(user_ordinal + 1)
            .fetch_one(pool)
            .await?;
            if anchor_exists == 0 {
                return Err(ConversationServiceError::NotFound(format!(
                    "Turn anchor at ordinal {user_ordinal} not found"
                )));
            }
        }

        if restore_files {
            let worktrees =
                resolve_checkpoint_worktrees(pool, conversation_id, workspace_id).await?;
            let cp = agents::checkpoint_ref::CheckpointRef::new();
            let map_diff_err = |err| match err {
                agents::checkpoint_ref::CheckpointRefError::NotAGitRepository(path) => {
                    ConversationServiceError::BadRequest(format!(
                        "`{}` is not inside a Git repository",
                        path.display()
                    ))
                }
                agents::checkpoint_ref::CheckpointRefError::CheckpointNotFound(name) => {
                    ConversationServiceError::NotFound(format!("Checkpoint `{name}` was not found"))
                }
                other => ConversationServiceError::Internal(other.to_string()),
            };

            if let Some(explicit) = checkpoint_handle {
                let mut last_err = None;
                let mut verified = false;
                for (_, worktree) in &worktrees {
                    match cp.diff_summary(worktree, explicit).await {
                        Ok(_) => {
                            verified = true;
                            break;
                        }
                        Err(err) => last_err = Some(err),
                    }
                }
                if !verified && let Some(err) = last_err {
                    return Err(map_diff_err(err));
                }
            } else {
                let target_ord = i32::try_from(user_ordinal).map_err(|_| {
                    ConversationServiceError::BadRequest(format!(
                        "Checkpoint ordinal {user_ordinal} out of range"
                    ))
                })?;
                let allow_unscoped_fallback = worktrees.len() == 1;
                let mut verified_count = 0usize;
                for (repo_id, worktree) in &worktrees {
                    let Some(resolved_handle) = resolve_worktree_checkpoint_handle(
                        pool,
                        &cp,
                        worktree,
                        *repo_id,
                        conversation_id,
                        target_ord,
                        allow_unscoped_fallback,
                    )
                    .await?
                    else {
                        continue;
                    };
                    cp.diff_summary(worktree, &resolved_handle)
                        .await
                        .map_err(map_diff_err)?;
                    verified_count += 1;
                }
                if verified_count == 0 {
                    return Err(ConversationServiceError::NotFound(format!(
                        "Checkpoint ref for ordinal {user_ordinal} not found"
                    )));
                }
            }
        }

        Ok(())
    }

    /// Atomically verifies both the Git checkpoint ref (when `restore_files` is `true`) and
    /// the conversation turn anchor via [`Self::preflight_rewind_with_checkpoint`] before
    /// mutating either the workspace tree or the conversation/engine state.
    pub async fn atomic_rewind_to_turn(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
        restore_files: bool,
        checkpoint_handle: Option<agents::checkpoint_ref::CheckpointRefHandle>,
    ) -> Result<Option<agents::checkpoint_ref::GitDiffSummary>, ConversationServiceError> {
        self.atomic_rewind_to_turn_repos(
            conversation_id,
            user_ordinal,
            restore_files,
            checkpoint_handle,
            None,
        )
        .await
    }

    /// Variant of [`Self::atomic_rewind_to_turn`] that optionally scopes git
    /// restoration and checkpoint truncation to specific `repo_ids`.
    pub async fn atomic_rewind_to_turn_repos(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
        restore_files: bool,
        checkpoint_handle: Option<agents::checkpoint_ref::CheckpointRefHandle>,
        repo_ids: Option<&[Uuid]>,
    ) -> Result<Option<agents::checkpoint_ref::GitDiffSummary>, ConversationServiceError> {
        // Hold the conversation turn lock across preflight, optional workspace file
        // restoration, and DB truncation so a concurrent turn cannot start or mutate
        // files between preflight and truncate.
        let turn_lock = self.turn_lock(conversation_id).await;
        let _turn_guard = turn_lock.lock().await;

        self.preflight_rewind_with_checkpoint(
            conversation_id,
            user_ordinal,
            restore_files,
            checkpoint_handle.as_ref(),
        )
        .await?;

        let mut inferred_scoped_repos: Option<Vec<Uuid>> = repo_ids
            .filter(|ids| !ids.is_empty())
            .map(|ids| ids.to_vec());

        let summary = if restore_files {
            let pool = &self.ctx.deployment.db().pool;
            let workspace_id = ConversationRecord::find_by_id(pool, conversation_id)
                .await?
                .map(|c| c.workspace_id)
                .or(Session::find_by_id(pool, conversation_id)
                    .await?
                    .map(|s| s.workspace_id))
                .ok_or_else(|| {
                    ConversationServiceError::NotFound("Conversation not found".into())
                })?;
            let all_worktrees =
                resolve_checkpoint_worktrees(pool, conversation_id, workspace_id).await?;
            let worktrees: Vec<(Option<Uuid>, std::path::PathBuf)> =
                if let Some(ids) = inferred_scoped_repos.as_deref() {
                    all_worktrees
                        .into_iter()
                        .filter(|(repo_id, _)| repo_id.is_some_and(|id| ids.contains(&id)))
                        .collect()
                } else {
                    all_worktrees
                };
            if worktrees.is_empty() {
                return Err(ConversationServiceError::NotFound(
                    "No matching repository worktrees found for rewind".into(),
                ));
            }
            let cp = agents::checkpoint_ref::CheckpointRef::new();
            let diff = if let Some(ref handle) = checkpoint_handle {
                let mut target_repo_id = worktrees[0].0;
                let mut target_worktree = &worktrees[0].1;
                if worktrees.len() > 1 {
                    for (repo_id, worktree) in &worktrees {
                        if cp.diff_summary(worktree, handle).await.is_ok() {
                            target_repo_id = *repo_id;
                            target_worktree = worktree;
                            break;
                        }
                    }
                    if inferred_scoped_repos.is_none()
                        && let Some(repo_id) = target_repo_id
                    {
                        inferred_scoped_repos = Some(vec![repo_id]);
                    }
                }
                cp.restore(target_worktree, handle)
                    .await
                    .map_err(|err| ConversationServiceError::Internal(err.to_string()))?
            } else {
                let target_ord = i32::try_from(user_ordinal).map_err(|_| {
                    ConversationServiceError::BadRequest(format!(
                        "Checkpoint ordinal {user_ordinal} out of range"
                    ))
                })?;
                let allow_unscoped_fallback =
                    worktrees.len() == 1 && inferred_scoped_repos.is_none();
                let mut combined = agents::checkpoint_ref::GitDiffSummary::default();
                let mut restored_any = false;
                for (repo_id, worktree) in &worktrees {
                    let Some(resolved_handle) = resolve_worktree_checkpoint_handle(
                        pool,
                        &cp,
                        worktree,
                        *repo_id,
                        conversation_id,
                        target_ord,
                        allow_unscoped_fallback,
                    )
                    .await?
                    else {
                        continue;
                    };
                    let member_diff = cp
                        .restore(worktree, &resolved_handle)
                        .await
                        .map_err(|err| ConversationServiceError::Internal(err.to_string()))?;
                    combined.files_changed += member_diff.files_changed;
                    combined.insertions += member_diff.insertions;
                    combined.deletions += member_diff.deletions;
                    combined.restored_files.extend(member_diff.restored_files);
                    combined.removed_files.extend(member_diff.removed_files);
                    restored_any = true;
                }
                if !restored_any {
                    return Err(ConversationServiceError::NotFound(format!(
                        "Checkpoint ref for ordinal {user_ordinal} not found"
                    )));
                }
                combined
            };
            Some(diff)
        } else {
            None
        };

        self.truncate_to_turn_locked(
            conversation_id,
            user_ordinal,
            inferred_scoped_repos.as_deref(),
        )
        .await?;
        Ok(summary)
    }

    /// Reset-to-here: truncate the conversation back to *before* the user turn at
    /// `ordinal` — delete that turn and everything after it (events, turns,
    /// checkpoints) and rebuild the projection — so the caller can re-send that
    /// message in its original position. The optional workspace file rollback is the
    /// caller's separate concern (it must run before this, while the ordinal's
    /// checkpoint still exists).
    pub async fn truncate_to_turn(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
    ) -> Result<(), ConversationServiceError> {
        // Serialize against start_turn / cancel_turn on the same conversation.
        let turn_lock = self.turn_lock(conversation_id).await;
        let _turn_guard = turn_lock.lock().await;
        self.truncate_to_turn_locked(conversation_id, user_ordinal, None)
            .await
    }

    async fn truncate_to_turn_locked(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
        scoped_repo_ids: Option<&[Uuid]>,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        // Reject truncation while a Turn is in flight; the pending Turn's
        // history and binding are still being established.
        let conversation = ConversationRecord::find_by_id(pool, conversation_id)
            .await?
            .ok_or_else(|| ConversationServiceError::NotFound("Conversation not found".into()))?;
        if let Some(active_turn_id) = conversation.active_turn_id
            && let Some(active_turn) =
                ConversationTurnRecord::find_by_id(pool, active_turn_id).await?
            && is_in_flight_turn_status(&active_turn.status)
        {
            return Err(ConversationServiceError::Conflict(
                "Cannot truncate while a Turn is in flight".into(),
            ));
        }
        if user_ordinal < 0 {
            return Err(ConversationServiceError::BadRequest(
                "ordinal must be non-negative".into(),
            ));
        }
        let lease = crate::checkpoint_safety::CheckpointRollbackSafety::acquire_rollback_lease(
            pool,
            conversation.workspace_id,
            &format!("truncate:{conversation_id}"),
        )
        .await
        .map_err(|err| match err {
            crate::checkpoint_safety::RollbackSafetyError::Database(db_err) => {
                ConversationServiceError::from(db_err)
            }
            other => ConversationServiceError::Conflict(other.to_string()),
        })?;

        let truncate_result: Result<(), ConversationServiceError> = async {
            let _ = crate::ensure_legacy_jsonl_migrated_on_pool(pool, conversation_id).await?;
            let turn_ordinal = user_ordinal + 1;
            let turn_count: i64 = sqlx::query_scalar(
                "SELECT COUNT(1) FROM conversation_turns WHERE conversation_id = ?",
            )
            .bind(conversation_id)
            .fetch_one(pool)
            .await?;
            if turn_count > 0 {
                let anchor_exists: i64 = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM conversation_turns WHERE conversation_id = ? AND ordinal >= ?)",
                )
                .bind(conversation_id)
                .bind(turn_ordinal)
                .fetch_one(pool)
                .await?;
                if anchor_exists == 0 {
                    return Err(ConversationServiceError::NotFound(format!(
                        "Turn anchor at ordinal {user_ordinal} not found"
                    )));
                }
            }
            // For live NativeEngine sessions (e.g. Codex `thread/rollback`), attempt
            // coordinated upstream turn rollback first when keeping at least one turn
            // (`user_ordinal > 0`). If the bound engine does not support turn-count
            // rollback or we are rewinding before Turn 1, detach before truncating the
            // control log so the old session cannot replay deleted messages.
            let turns_to_drop = u32::try_from(turn_count.saturating_sub(user_ordinal).max(1))
                .unwrap_or(u32::MAX);
            let native_rolled_back = if user_ordinal > 0
                && self
                    .ctx
                    .agent_runtime
                    .has_bound_acp_session(AgentSessionId(conversation_id))
                    .await
            {
                let checkpoint_commit = resolve_truncate_checkpoint_commit(
                    pool,
                    conversation.workspace_id,
                    conversation_id,
                    user_ordinal,
                    scoped_repo_ids,
                )
                .await?;
                let git_ref = i32::try_from(user_ordinal).ok().map(|ord| {
                    agents::checkpoint_ref::CheckpointRef::ref_name(conversation_id, ord)
                });
                match self
                    .ctx
                    .agent_runtime
                    .rollback_turns(
                        AgentSessionId(conversation_id),
                        turns_to_drop,
                        None,
                        git_ref,
                        checkpoint_commit,
                    )
                    .await
                {
                    Ok(()) => true,
                    Err(error) => {
                        tracing::warn!(
                            %conversation_id,
                            user_ordinal,
                            turns_to_drop,
                            %error,
                            "native turn rollback failed; detaching agent session instead"
                        );
                        false
                    }
                }
            } else {
                false
            };
            if !native_rolled_back {
                self.detach_agent_session(conversation_id).await?;
            }

            // Cancel queued follow-up inputs so stale prompts authored against the
            // discarded suffix do not auto-dispatch after rewind/truncate.
            if let Err(error) = crate::ConversationInputControl::with_publisher(
                pool.clone(),
                self.ctx.event_publisher.clone(),
            )
            .cancel_queued(conversation_id)
            .await
            {
                tracing::warn!(
                    %conversation_id,
                    %error,
                    "failed to cancel queued conversation inputs during truncate"
                );
            }

            // `user_ordinal` is the 0-based user-message index (same basis as the checkpoint
            // ordinal / `reset_agent_session_to_checkpoint`). `conversation_turns.ordinal`
            // is 1-based (created via `MAX(ordinal)+1`), so the turn to reset *from* is
            // `user_ordinal + 1`; checkpoints share the 0-based basis.
            ConversationProjector::truncate_to_turn_ordinal(pool, conversation_id, turn_ordinal)
                .await?;
            delete_checkpoints_from_ordinal(pool, conversation_id, user_ordinal, scoped_repo_ids)
                .await?;
            ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
            // The live projector cursor may now point beyond the truncated event log.
            // Invalidate it at the mutation boundary so the next committed event seeds a
            // fresh projector from its actual predecessor sequence.
            self.ctx
                .row_projectors
                .lock()
                .await
                .remove(&conversation_id);

            self.update_runtime_state(conversation_id, |state| {
                state.active_turn_id = None;
                state.active_prompt_id = None;
                state.pending_permission_id = None;
                state.pending_question_id = None;
                state.turn_in_flight = false;
                state.pending_user_message = None;
            })
            .await;
            if !native_rolled_back {
                self.record_agent_binding_recovered(
                    conversation_id,
                    agents::SessionRecoveryStrategy::Rebound,
                    None,
                )
                .await?;
            }
            let last_sequence =
                db::models::conversation_event::ConversationEventRecord::max_sequence(
                    pool,
                    conversation_id,
                )
                .await?;
            self.ctx
                .event_publisher
                .publish_reset(conversation_id, last_sequence)
                .await;

            Ok(())
        }
        .await;

        if let Err(error) = lease.release().await {
            tracing::warn!(
                %conversation_id,
                user_ordinal,
                %error,
                "failed to release checkpoint rollback lease"
            );
        }
        truncate_result
    }

    pub async fn interrupt_orphaned_turn(
        &self,
        conversation_id: Uuid,
    ) -> Result<bool, ConversationServiceError> {
        self.reclaim_dead_in_flight_turn(conversation_id).await
    }

    /// Settle an in-flight Turn whose Agent process is gone so follow-up can
    /// dispatch. Handshake still has a live process and no ACP mapping yet —
    /// that is not a zombie and must not be failed.
    pub(super) async fn reclaim_dead_in_flight_turn(
        &self,
        conversation_id: Uuid,
    ) -> Result<bool, ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let Some(conversation) = ConversationRecord::find_by_id(pool, conversation_id).await?
        else {
            return Ok(false);
        };
        let Some(turn_id) = conversation.active_turn_id else {
            return Ok(false);
        };
        let Some(turn) = ConversationTurnRecord::find_by_id(pool, turn_id).await? else {
            return Ok(false);
        };
        if turn.status == "pending" && crate::continuation::preparing(conversation_id) {
            // A reserved Turn may still be preparing history, hooks or session/new.
            return Ok(false);
        }
        if !is_zombie_in_flight_turn(
            is_in_flight_turn_status(&turn.status),
            self.ctx
                .agent_runtime
                .has_bound_acp_session(AgentSessionId(conversation_id))
                .await,
            self.ctx
                .agent_runtime
                .has_live_agent_process(AgentSessionId(conversation_id))
                .await,
        ) {
            return Ok(false);
        }

        if turn_predates_this_host(turn.created_at) {
            self.interrupt_in_flight_turn(turn.conversation_id, turn.id)
                .await?;
            return Ok(true);
        }

        self.fail_dead_in_flight_turn(turn.conversation_id, turn.id)
            .await?;
        Ok(true)
    }

    pub(crate) async fn void_pending_turn_interactions(
        &self,
        conversation_id: Uuid,
        turn_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let permissions = ConversationPermissionRecord::list_for_turn(pool, turn_id).await?;
        for permission in permissions.into_iter().filter(|p| p.status == "pending") {
            self.append_event(
                conversation_id,
                Some(turn_id),
                "runtime",
                ConversationEvent::PermissionResponded {
                    permission_id: permission.permission_id.clone(),
                    response: ConversationPermissionResponse {
                        response: AgentPermissionResponse::Cancelled,
                        auto: true,
                    },
                },
                Some(format!(
                    "recovery:permission-cancelled:{}",
                    permission.permission_id
                )),
            )
            .await?;
        }

        let side_rows = ConversationProjector::persisted_side_rows(pool, conversation_id).await?;
        for entry in side_rows {
            if let ConversationTimelineRow::QuestionRequest {
                request,
                response: None,
            } = entry.row
            {
                self.append_event(
                    conversation_id,
                    Some(turn_id),
                    "runtime",
                    ConversationEvent::QuestionResponded {
                        question_id: request.question_id.clone(),
                        response: ConversationQuestionResponse {
                            answer: "cancelled".to_string(),
                            content: None,
                        },
                    },
                    Some(format!(
                        "conversation:{conversation_id}:question:{}:responded",
                        request.question_id
                    )),
                )
                .await?;
            }
        }
        Ok(())
    }

    async fn fail_dead_in_flight_turn(
        &self,
        conversation_id: Uuid,
        turn_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        crate::handoff::settle(pool, turn_id).await?;
        self.void_pending_turn_interactions(conversation_id, turn_id)
            .await?;
        let agent_id = Session::find_by_id(pool, conversation_id)
            .await?
            .and_then(|session| session.agent_id);
        self.append_event(
            conversation_id,
            Some(turn_id),
            "runtime",
            ConversationEvent::TurnFailed {
                error: ConversationError::new(
                    "Agent connection closed before the turn completed.",
                    Some("connection_closed".into()),
                    None,
                )
                .with_cached_plan_usage(agent_id.as_ref()),
            },
            Some(format!("turn:{turn_id}:connection_closed")),
        )
        .await?;
        ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
        spawn_turn_end_collaboration_cleanup(self.ctx.clone(), conversation_id, false, None);
        self.drop_live_agent_connection(conversation_id).await;
        self.update_runtime_state(conversation_id, |state| {
            state.turn_in_flight = false;
            state.active_turn_id = None;
            state.active_prompt_id = None;
            state.pending_permission_id = None;
            state.pending_question_id = None;
            state.recovery_status = Some("connection_closed".to_string());
        })
        .await;
        Ok(())
    }

    async fn interrupt_in_flight_turn(
        &self,
        conversation_id: Uuid,
        turn_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        crate::handoff::settle(pool, turn_id).await?;
        self.void_pending_turn_interactions(conversation_id, turn_id)
            .await?;
        self.append_event(
            conversation_id,
            Some(turn_id),
            "runtime",
            ConversationEvent::TurnInterrupted {
                reason: Some(utils::ui_locale::UiLocale::current().pick("The app restarted while the agent was responding, interrupting the session.", "会话在生成过程中因应用重启而中断").to_string()),
            },
            Some(format!("recovery:turn-interrupted:{turn_id}")),
        )
        .await?;
        ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
        spawn_turn_end_collaboration_cleanup(self.ctx.clone(), conversation_id, false, None);
        self.forget_conversation_runtime(conversation_id).await;
        Ok(())
    }

    pub async fn close_conversation(
        &self,
        conversation_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), ConversationServiceError> {
        let turn_lock = self.turn_lock(conversation_id).await;
        let _turn_guard = turn_lock.lock().await;
        let pool = &self.ctx.deployment.db().pool;
        if let Some(conversation) = ConversationRecord::find_by_id(pool, conversation_id).await?
            && let Some(turn_id) = conversation.active_turn_id
            && let Some(turn) = ConversationTurnRecord::find_by_id(pool, turn_id).await?
            && is_in_flight_turn_status(&turn.status)
        {
            self.void_pending_turn_interactions(conversation_id, turn.id)
                .await?;
            self.append_event(
                conversation_id,
                Some(turn.id),
                "runtime",
                ConversationEvent::TurnCancelled {
                    reason: reason.clone(),
                },
                Some(format!("turn:{}:cancelled", turn.id)),
            )
            .await?;
            crate::handoff::settle(pool, turn.id).await?;
            ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
        }
        let inputs = crate::ConversationInputControl::with_publisher(
            pool.clone(),
            self.ctx.event_publisher.clone(),
        );
        if let Err(error) = inputs.cancel_queued(conversation_id).await {
            tracing::warn!(
                %conversation_id,
                %error,
                "failed to cancel queued conversation inputs while closing conversation"
            );
        }
        if let Err(error) = inputs.cancel_scheduled_delayed(conversation_id).await {
            tracing::warn!(
                %conversation_id,
                %error,
                "failed to cancel scheduled delayed conversation inputs while closing conversation"
            );
        }
        self.append_event(
            conversation_id,
            None,
            "runtime",
            ConversationEvent::AgentConnectionStatusChanged {
                status: ConversationAgentConnectionStatus::Closed,
                message: None,
                bound: false,
            },
            None,
        )
        .await?;
        ConversationRecord::update_status(
            &self.ctx.deployment.db().pool,
            conversation_id,
            SessionStatus::Done,
        )
        .await?;
        self.update_runtime_state(conversation_id, |state| {
            state.turn_in_flight = false;
            state.active_turn_id = None;
            state.active_prompt_id = None;
            state.pending_permission_id = None;
            state.pending_question_id = None;
            state.connection_status = Some("closed".to_string());
            state.recovery_status = reason;
        })
        .await;
        // Release the ACP child, keepalive registration, and hosted terminals before
        // forgetting maps. Close previously only dropped in-memory coordination, so
        // the agent process kept running until process exit.
        self.drop_live_agent_connection(conversation_id).await;
        // Drop this conversation's in-memory coordination state now that it is closed.
        // Without this, both maps leaked one entry per conversation ever opened — the
        // whole codebase had no `remove` on either (架构报告 recovery). The closed
        // status is authoritative in the event log + SessionStatus, not these maps.
        self.forget_conversation_runtime(conversation_id).await;
        Ok(())
    }
}

mod rebind_and_helpers;
pub(in crate::service) use rebind_and_helpers::*;

#[cfg(test)]
mod tests;
