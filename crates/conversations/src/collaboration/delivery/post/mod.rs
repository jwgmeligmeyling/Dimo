use agents::ConversationEvent;
use chrono::{Duration, Utc};
use db::models::{
    collaboration_identity::{self as identity},
    conversation_event::AppendConversationEvent,
};
use serde::Serialize;
use serde_json::{Map, json};
use sqlx::SqlitePool;
use uuid::Uuid;

use super::*;
use crate::ConversationEventAppender;

struct RetryOnDrop<'a>(&'a SqlitePool);

impl Drop for RetryOnDrop<'_> {
    fn drop(&mut self) {
        routing::notify_delivery_sweep(self.0);
    }
}

#[derive(Debug, Clone)]
pub struct PostToSpace {
    pub caller_id: Option<Uuid>,
    pub space_id: String,
    pub content: String,
    pub summary: Option<String>,
    pub to: Vec<String>,
    pub in_reply_to: Option<String>,
    pub operation_id: Uuid,
}

pub async fn post_to_space(
    pool: &SqlitePool,
    input: PostToSpace,
) -> Result<SpacePostResult, CollaborationError> {
    post_to_space_with(pool, input, &DeliveryContext::default()).await
}

pub async fn post_to_space_with(
    pool: &SqlitePool,
    input: PostToSpace,
    turn_delivery: &DeliveryContext,
) -> Result<SpacePostResult, CollaborationError> {
    post_to_space_inner(pool, input, turn_delivery, true).await
}

pub(crate) async fn post_to_space_inner(
    pool: &SqlitePool,
    input: PostToSpace,
    turn_delivery: &DeliveryContext,
    mirror_direct_to_events: bool,
) -> Result<SpacePostResult, CollaborationError> {
    post_to_space_inner_with_extra(
        pool,
        input,
        turn_delivery,
        mirror_direct_to_events,
        Map::new(),
    )
    .await
}

pub(crate) async fn post_to_space_inner_with_extra(
    pool: &SqlitePool,
    input: PostToSpace,
    turn_delivery: &DeliveryContext,
    mirror_direct_to_events: bool,
    extra_envelope: Map<String, Value>,
) -> Result<SpacePostResult, CollaborationError> {
    post_with_targets(
        pool,
        input,
        turn_delivery,
        mirror_direct_to_events,
        extra_envelope,
        None,
    )
    .await
}

pub(super) async fn post_with_targets(
    pool: &SqlitePool,
    mut input: PostToSpace,
    turn_delivery: &DeliveryContext,
    mirror_direct_to_events: bool,
    extra_envelope: Map<String, Value>,
    resolved: Option<Vec<ResolvedTarget>>,
) -> Result<SpacePostResult, CollaborationError> {
    if parse_unassigned_space_id(input.space_id.trim()).is_some() {
        return Err(CollaborationError::new(
            "invalid_space_for_direct_chat",
            "当前会话属于一对一私聊会话，无需调用 post_space_message 等群空间消息工具；请直接输出回复文本与用户交流。",
        ));
    }
    let content = input.content.trim().to_string();
    let content = content.as_str();
    let has_provision_activity = extra_envelope.contains_key("provisionActivity");
    if content.is_empty() && !has_provision_activity {
        return Err(CollaborationError::new(
            "conversation_control_failed",
            "content must not be empty",
        ));
    }
    if let Some(caller_id) = input.caller_id {
        require_caller_thread(pool, caller_id, &input.space_id).await?;
    }
    let mut sender_nickname = None;
    let mut sender_member_id = None;
    let (actor, sender) = match input.caller_id {
        Some(caller_id) => {
            let member = caller_seat(pool, &input.space_id, caller_id).await?;
            let seat = seat_conversation(&member).unwrap_or(caller_id);
            sender_nickname = Some(member.nickname.clone());
            sender_member_id = Some(member.member_id.clone());
            (envelope_member_name(&member.nickname), Some(seat))
        }
        None => {
            ensure_user_member(pool, &input.space_id).await?;
            (ENVELOPE_USER_ACTOR.to_string(), None)
        }
    };
    let base_operation_id = input.operation_id;
    let mut message_id = input.operation_id.to_string();
    let request = post_fingerprint(&input, content, &actor);
    let mut targets = match resolved {
        Some(targets) => targets,
        None => resolve_targets(pool, &input.space_id, sender, &input.to, content).await?,
    };
    if targets
        .iter()
        .any(|target| target.conversation_id.is_none())
    {
        let _ = ensure_user_member(pool, &input.space_id).await;
    }
    let origin = if sender.is_some() { "agent" } else { "user" };
    let dests = unique_cross_chat_dests(&input.space_id, &targets);
    let mut should_derive = false;
    if let Some(head) = load_message_head(pool, &message_id).await? {
        if head.space_id != input.space_id {
            if input.caller_id.is_some() {
                should_derive = true;
            } else {
                return Err(CollaborationError::new(
                    "not_found",
                    "message was not found",
                ));
            }
        } else if same_post_request(
            pool,
            &message_id,
            &input.space_id,
            &request,
            &head.envelope_json,
        )
        .await?
        {
            return replay_existing_space_post(
                pool,
                &input.space_id,
                &message_id,
                &request,
                &head.envelope_json,
                &actor,
                sender,
                sender_nickname.as_deref(),
                sender_member_id.as_deref(),
                origin,
                &dests,
                turn_delivery,
            )
            .await;
        } else {
            let head_parsed = parse_space_envelope_str(&head.envelope_json);
            if input.caller_id.is_some()
                && (head_parsed.sender != envelope_member_name(&actor)
                    || head_parsed.content != content)
            {
                should_derive = true;
            } else {
                return Err(operation_conflict());
            }
        }
    } else if load_stored_operation(pool, &message_id).await?.is_some() {
        if input.caller_id.is_some() {
            should_derive = true;
        } else {
            return Err(operation_conflict());
        }
    }
    if should_derive {
        let content_digest = digest_text(content);
        let mut selected = None;
        for attempt in 0..64_u32 {
            let seed = if attempt == 0 {
                format!("{base_operation_id}:{actor}:{content_digest}")
            } else {
                format!(
                    "{base_operation_id}:{}:{actor}:{content_digest}:{attempt}",
                    input.space_id
                )
            };
            let derived_op_id = Uuid::new_v5(&Uuid::NAMESPACE_OID, seed.as_bytes());
            let derived_message_id = derived_op_id.to_string();
            if let Some(derived_head) = load_message_head(pool, &derived_message_id).await? {
                if derived_head.space_id == input.space_id
                    && same_post_request(
                        pool,
                        &derived_message_id,
                        &input.space_id,
                        &request,
                        &derived_head.envelope_json,
                    )
                    .await?
                {
                    return replay_existing_space_post(
                        pool,
                        &input.space_id,
                        &derived_message_id,
                        &request,
                        &derived_head.envelope_json,
                        &actor,
                        sender,
                        sender_nickname.as_deref(),
                        sender_member_id.as_deref(),
                        origin,
                        &dests,
                        turn_delivery,
                    )
                    .await;
                }
                continue;
            }
            if load_stored_operation(pool, &derived_message_id)
                .await?
                .is_some()
            {
                continue;
            }
            selected = Some((derived_op_id, derived_message_id));
            break;
        }
        let (derived_op_id, derived_message_id) = selected.unwrap_or_else(|| {
            let fresh = Uuid::new_v4();
            (fresh, fresh.to_string())
        });
        input.operation_id = derived_op_id;
        message_id = derived_message_id;
    }
    let wakes_agents = targets
        .iter()
        .any(|target| target.conversation_id.is_some());
    let (root_id, hop) = resolve_root_and_hop(
        pool,
        &input.space_id,
        &message_id,
        sender,
        input.in_reply_to.as_deref(),
        wakes_agents,
    )
    .await?;
    let hop_exceeded = sender.is_some() && wakes_agents && hop > MAX_ASSISTANT_HOPS_PER_ROOT;
    let is_real_group_space = !input.space_id.starts_with(identity::DIRECT_PREFIX)
        && parse_unassigned_space_id(&input.space_id).is_none();
    let agent_target_count = if hop_exceeded {
        0
    } else {
        targets
            .iter()
            .filter(|t| t.conversation_id.is_some())
            .count()
    };
    if is_real_group_space && !hop_exceeded {
        let _ = advance_open_rounds_for_space(pool, &input.space_id, turn_delivery).await;
    }
    let open_round = if is_real_group_space && !hop_exceeded {
        load_open_round(pool, &input.space_id).await?
    } else {
        None
    };
    let explicit_agent_wake = post_has_explicit_agent_wake(&input.to, content, &targets);
    let is_broadcast = post_is_broadcast(&input.to, content);
    // Person @two-or-more still opens a replacement round (and supersedes).
    // A bot @two-or-more only opens a round when the space has none to splice into.
    // Broadcast stays parallel: it is not a named handoff list.
    let is_round = is_real_group_space
        && agent_target_count >= 2
        && !is_broadcast
        && (sender.is_none() || open_round.is_none());
    let splice_into_open =
        is_real_group_space && !hop_exceeded && open_round.is_some() && !is_round;
    if is_round {
        sort_round_agent_targets(pool, &input.space_id, &input.to, content, &mut targets).await?;
    }
    let round_id = is_round.then(|| Uuid::new_v4().to_string());
    let round_deadline =
        is_round.then(|| stamp(Utc::now() + Duration::minutes(collab_round_timeout_minutes())));
    let mut queued_deliveries = Vec::new();
    let mut splice_ordinal_updates = Vec::new();
    let mut next_ordinal = 1_i64;
    if !hop_exceeded {
        if let (true, Some(open)) = (splice_into_open, open_round.as_ref()) {
            if explicit_agent_wake && !is_broadcast {
                let plan = plan_round_splice(
                    pool,
                    open,
                    sender,
                    &input.to,
                    content,
                    &targets,
                    input.operation_id,
                )
                .await?;
                splice_ordinal_updates = plan.updates;
                queued_deliveries = plan.inserts;
            } else if is_broadcast {
                for target in &targets {
                    let Some(target_id) = target.conversation_id else {
                        continue;
                    };
                    queued_deliveries.push(QueuedSpaceDelivery {
                        conversation_id: target_id,
                        operation_id: delivery_operation_id(input.operation_id, target_id),
                        round_id: None,
                        round_ordinal: None,
                    });
                }
            } else if sender.is_none() {
                queued_deliveries =
                    plan_untargeted_round_tail_append(pool, open, &targets, input.operation_id)
                        .await?;
            }
        } else {
            for target in &targets {
                let Some(target_id) = target.conversation_id else {
                    continue;
                };
                let ordinal = if round_id.is_some() {
                    let current = next_ordinal;
                    next_ordinal += 1;
                    Some(current)
                } else {
                    None
                };
                queued_deliveries.push(QueuedSpaceDelivery {
                    conversation_id: target_id,
                    operation_id: delivery_operation_id(input.operation_id, target_id),
                    round_id: round_id.clone(),
                    round_ordinal: ordinal,
                });
            }
        }
    }
    let summary = input
        .summary
        .as_deref()
        .map(str::trim)
        .filter(|summary| !summary.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| content.lines().next().unwrap_or(content).trim().to_string());
    let published = now_stamp();
    let sent_to = unique_cross_chat_peers(&input.space_id, &targets);
    let mut extra = extra_envelope;
    if !sent_to.is_empty() {
        extra.insert("crossChatSentTo".to_string(), json!(sent_to));
    }
    let envelope = build_space_envelope(NewSpaceEnvelope {
        id: &message_id,
        sender: &actor,
        to: targets
            .iter()
            .map(|target| {
                if target.conversation_id.is_none() {
                    ENVELOPE_PERSON_SENDER.to_string()
                } else {
                    envelope_member_name(&target.nickname)
                }
            })
            .collect(),
        content,
        reply_to: input.in_reply_to.as_deref(),
        published: &published,
        summary: Some(summary.as_str()),
        conversation_id: sender,
        extra,
    });
    let mut tx = ::db::begin_immediate_tx(pool).await.map_err(db)?;
    let mut freed_slot = false;
    let inserted = async {
        if sender.is_none() && is_real_group_space && is_round {
            freed_slot = !supersede_open_rounds_tx(&mut tx, &input.space_id, &published)
                .await?
                .is_empty();
        }
        if let (Some(rid), Some(deadline)) = (&round_id, &round_deadline) {
            sqlx::query(
                r#"INSERT INTO collaboration_rounds
                   (id, space_id, root_message_id, state, current_ordinal, deadline_at, created_at, updated_at)
                   VALUES (?, ?, ?, 'open', 1, ?, ?, ?)"#,
            )
            .bind(rid)
            .bind(&input.space_id)
            .bind(&message_id)
            .bind(deadline)
            .bind(&published)
            .bind(&published)
            .execute(&mut *tx)
            .await?;
        }
        let seq = insert_space_message_tx(
            &mut tx,
            &input.space_id,
            &message_id,
            &envelope,
            &published,
            origin,
            &root_id,
            hop,
            &queued_deliveries,
        )
        .await?;
        for (conversation_id, space_message_id, ordinal, rebind_to_new_message) in
            &splice_ordinal_updates
        {
            if *rebind_to_new_message
                && let Ok(target_uuid) = Uuid::parse_str(conversation_id)
            {
                let new_op_id = delivery_operation_id(input.operation_id, target_uuid).to_string();
                let open_rid = open_round.as_ref().map(|round| round.id.as_str());
                let res = sqlx::query(
                    r#"UPDATE collaboration_space_deliveries
                       SET round_ordinal = ?, space_message_id = ?, operation_id = ?, receipt_updated_at = ?
                       WHERE round_id = ? AND conversation_id = ? AND space_message_id = ?
                         AND receipt_state = 'queued' AND input_id IS NULL"#,
                )
                .bind(ordinal)
                .bind(&message_id)
                .bind(&new_op_id)
                .bind(&published)
                .bind(open_rid)
                .bind(conversation_id)
                .bind(space_message_id)
                .execute(&mut *tx)
                .await?;
                if res.rows_affected() == 0 {
                    sqlx::query(
                        r#"INSERT OR IGNORE INTO collaboration_space_deliveries
                           (space_message_id, conversation_id, operation_id, input_id, status,
                            receipt_state, receipt_updated_at, round_id, round_ordinal)
                           VALUES (?, ?, ?, NULL, 'queued', 'queued', ?, ?, ?)"#,
                    )
                    .bind(&message_id)
                    .bind(conversation_id)
                    .bind(&new_op_id)
                    .bind(&published)
                    .bind(open_rid)
                    .bind(ordinal)
                    .execute(&mut *tx)
                    .await?;
                }
            } else {
                sqlx::query(
                    r#"UPDATE collaboration_space_deliveries
                       SET round_ordinal = ?
                       WHERE round_id = ? AND conversation_id = ? AND space_message_id = ?"#,
                )
                .bind(ordinal)
                .bind(open_round.as_ref().map(|round| round.id.as_str()))
                .bind(conversation_id)
                .bind(space_message_id)
                .execute(&mut *tx)
                .await?;
            }
        }
        if let Some(rid) = &round_id
            && space_tracks_events(&input.space_id)
        {
            let event_seq: i64 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM collaboration_space_events WHERE space_id = ?",
            )
            .bind(&input.space_id)
            .fetch_one(&mut *tx)
            .await?;
            let payload = json!({
                "action": "round_opened",
                "round_id": rid,
                "state": "open",
                "current_ordinal": 1,
                "total": queued_deliveries.len(),
            });
            sqlx::query(
                r#"INSERT INTO collaboration_space_events
                   (space_id, seq, kind, message_id, payload_json, created_at)
                   VALUES (?, ?, 'turn', ?, ?, ?)"#,
            )
            .bind(&input.space_id)
            .bind(event_seq)
            .bind(&message_id)
            .bind(payload.to_string())
            .bind(&published)
            .execute(&mut *tx)
            .await?;
        }
        let is_card_post = content.trim_start().starts_with("<card ");
        let is_pure_cross_chat_post = !sent_to.is_empty()
            && !targets.is_empty()
            && targets.iter().all(|target| {
                target
                    .dest_thread_id
                    .as_deref()
                    .is_some_and(|dest| dest != input.space_id)
            });
        if let Some(sender) = sender
            && !is_card_post
            && !is_pure_cross_chat_post
        {
            // Mid-turn posts in an open sequential round (and interactive <card>
            // posts such as ask/approval, or pure cross-space deliveries to
            // another space) are progress, not the slot's closing reply in this
            // space. Those deliveries stay processing so
            // finalize_space_turn_deliveries can still post the implicit text.
            let closed_deliveries: Vec<String> = sqlx::query_scalar(
                r#"SELECT d.space_message_id FROM collaboration_space_deliveries d
                   WHERE d.conversation_id = ?
                     AND (
                       d.receipt_state = 'processing'
                       OR (
                         d.receipt_state = 'queued'
                         AND (
                           d.status = 'dispatched'
                           OR NOT EXISTS (
                             SELECT 1 FROM collaboration_space_deliveries d2
                             WHERE d2.conversation_id = d.conversation_id
                               AND (d2.receipt_state = 'processing' OR d2.status = 'dispatched')
                           )
                         )
                       )
                     )
                     AND (
                       d.space_message_id IN (
                         SELECT id FROM collaboration_space_messages
                         WHERE space_id = ? AND seq < ?
                       )
                       OR EXISTS (
                         SELECT 1 FROM collaboration_turns ct
                         WHERE ct.id = d.turn_id
                           AND ct.space_id = ?
                           AND ct.state <> 'finished'
                       )
                     )
                     AND (d.round_id IS NULL OR d.round_id NOT IN (
                       SELECT id FROM collaboration_rounds
                       WHERE state IN ('open', 'closing')
                     ))"#,
            )
            .bind(sender.to_string())
            .bind(&input.space_id)
            .bind(seq)
            .bind(&input.space_id)
            .fetch_all(&mut *tx)
            .await?;
            freed_slot |= !closed_deliveries.is_empty();
            for closed_msg_id in &closed_deliveries {
                sqlx::query(
                    r#"UPDATE collaboration_space_deliveries
                       SET receipt_state = 'replied', receipt_updated_at = ?
                       WHERE conversation_id = ?
                         AND space_message_id = ?
                         AND receipt_state IN ('queued', 'processing')"#,
                )
                .bind(&published)
                .bind(sender.to_string())
                .bind(closed_msg_id)
                .execute(&mut *tx)
                .await?;
                sqlx::query(
                    r#"UPDATE collaboration_turns
                       SET outcome = 'sent', state = 'finished', updated_at = ?
                       WHERE conversation_id = ?
                         AND space_message_id = ?
                         AND state <> 'finished'"#,
                )
                .bind(&published)
                .bind(sender.to_string())
                .bind(closed_msg_id)
                .execute(&mut *tx)
                .await?;
            }
            if space_tracks_events(&input.space_id) {
                for closed_msg_id in closed_deliveries {
                    let event_seq: i64 = sqlx::query_scalar(
                        "SELECT COALESCE(MAX(seq), 0) + 1 FROM collaboration_space_events WHERE space_id = ?",
                    )
                    .bind(&input.space_id)
                    .fetch_one(&mut *tx)
                    .await?;
                    let payload = json!({
                        "action": "finished",
                        "conversation_id": sender,
                        "outcome": "sent",
                        "receipt_state": "replied",
                    });
                    sqlx::query(
                        r#"INSERT INTO collaboration_space_events
                           (space_id, seq, kind, message_id, payload_json, created_at)
                           VALUES (?, ?, 'turn', ?, ?, ?)"#,
                    )
                    .bind(&input.space_id)
                    .bind(event_seq)
                    .bind(&closed_msg_id)
                    .bind(payload.to_string())
                    .bind(&published)
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }
        Ok::<i64, sqlx::Error>(seq)
    }
    .await;
    let seq = match inserted {
        Ok(seq) => {
            tx.commit().await.map_err(db)?;
            seq
        }
        Err(error) => {
            let _ = tx.rollback().await;
            return Err(db(error));
        }
    };
    // Give this post first use of the slot, but still signal on error or cancellation.
    let retry = freed_slot.then(|| RetryOnDrop(pool));
    if round_id.is_some() {
        notify_round_sweep();
    }
    store_operation(
        pool,
        &message_id,
        Some(&input.space_id),
        &request,
        &json!({ "message_id": message_id }),
    )
    .await?;
    if !dests.is_empty() {
        let received_from = sender_received_from_peer(
            pool,
            &input.space_id,
            sender,
            sender_nickname.as_deref(),
            sender_member_id.as_deref(),
        )
        .await?;
        project_cross_chat_receipts(
            pool,
            &message_id,
            &actor,
            sender,
            &published,
            origin,
            &received_from,
            &dests,
            turn_delivery,
        )
        .await?;
    }
    let result = deliver_pending(pool, &input.space_id, &message_id, turn_delivery)
        .await
        .map(|mut result| {
            result.seq = seq;
            result
        })?;
    drop(retry);
    let concurrency_held = !is_round
        && !splice_into_open
        && result.receipts.iter().any(|receipt| {
            receipt.delivered == "queued"
                && receipt.input_id.is_none()
                && receipt.error_code.is_none()
        });
    if hop_exceeded || (concurrency_held && !input.space_id.starts_with(identity::DIRECT_PREFIX)) {
        insert_collaboration_limit_notice(pool, &input.space_id).await?;
    }
    let is_card_post = content.starts_with("<card kind=\"");
    if mirror_direct_to_events
        && !is_card_post
        && input.space_id.starts_with(identity::DIRECT_PREFIX)
        && let Some(sender) = sender
    {
        project_direct_space_post(pool, sender, &message_id, content).await?;
    }
    if sender.is_some() && !is_card_post {
        advance_open_rounds_for_space(pool, &input.space_id, turn_delivery).await?;
    }
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn replay_existing_space_post(
    pool: &SqlitePool,
    space_id: &str,
    message_id: &str,
    request: &Value,
    envelope_json: &str,
    actor: &str,
    sender: Option<Uuid>,
    sender_nickname: Option<&str>,
    sender_member_id: Option<&str>,
    origin: &str,
    dests: &[String],
    turn_delivery: &DeliveryContext,
) -> Result<SpacePostResult, CollaborationError> {
    store_operation(
        pool,
        message_id,
        Some(space_id),
        request,
        &json!({ "message_id": message_id }),
    )
    .await?;
    if !dests.is_empty() {
        let published = serde_json::from_str::<Value>(envelope_json)
            .ok()
            .and_then(|env| {
                env.get("published")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(now_stamp);
        let received_from =
            sender_received_from_peer(pool, space_id, sender, sender_nickname, sender_member_id)
                .await?;
        project_cross_chat_receipts(
            pool,
            message_id,
            actor,
            sender,
            &published,
            origin,
            &received_from,
            dests,
            turn_delivery,
        )
        .await?;
    }
    deliver_pending(pool, space_id, message_id, turn_delivery).await
}

pub(crate) fn bare_message_id(raw: &str) -> &str {
    raw.trim()
}

pub(crate) async fn load_hop_parent(
    pool: &SqlitePool,
    space_id: &str,
    in_reply_to: Option<&str>,
) -> Result<Option<HopHead>, CollaborationError> {
    if let Some(parent_id) = in_reply_to.map(bare_message_id).filter(|id| !id.is_empty()) {
        if let Some(head) = HopHead::find_by_id_in_space(pool, parent_id, space_id)
            .await
            .map_err(db)?
        {
            return Ok(Some(head));
        }
        let recv_id = cross_chat_receipt_message_id(parent_id, space_id);
        return HopHead::find_by_id_in_space(pool, &recv_id, space_id)
            .await
            .map_err(db);
    }
    HopHead::find_latest_non_system_in_space(pool, space_id)
        .await
        .map_err(db)
}
pub(crate) async fn resolve_root_and_hop(
    pool: &SqlitePool,
    space_id: &str,
    message_id: &str,
    sender: Option<Uuid>,
    in_reply_to: Option<&str>,
    wakes_agents: bool,
) -> Result<(String, i64), CollaborationError> {
    if sender.is_none() {
        return Ok((message_id.to_string(), 0));
    }
    let Some(parent) = load_hop_parent(pool, space_id, in_reply_to).await? else {
        return Ok((message_id.to_string(), 0));
    };
    let root_id = parent
        .root_id
        .filter(|id| !id.trim().is_empty())
        .unwrap_or(parent.id);
    let hop = if wakes_agents {
        parent.hop.saturating_add(1)
    } else {
        parent.hop
    };
    Ok((root_id, hop))
}

struct OpenRound {
    id: String,
    current_ordinal: i64,
}

struct RoundSplicePlan {
    updates: Vec<(String, String, i64, bool)>,
    inserts: Vec<QueuedSpaceDelivery>,
}

fn post_is_broadcast(to: &[String], content: &str) -> bool {
    crate::collaboration::routing::contains_broadcast_mention(content)
        || to.iter().any(|raw| is_broadcast_target_name(raw))
}

fn post_has_explicit_agent_wake(
    to: &[String],
    content: &str,
    targets: &[super::ResolvedTarget],
) -> bool {
    let explicit_to = to.iter().any(|raw| {
        let name = raw.trim().trim_start_matches('@').trim();
        !name.is_empty() && !crate::collaboration::routing::is_user_target_name(name)
    });
    if explicit_to || crate::collaboration::routing::contains_broadcast_mention(content) {
        return true;
    }
    targets.iter().any(|target| {
        target.conversation_id.is_some()
            && crate::collaboration::routing::contains_mention_token(content, &target.nickname)
    })
}

async fn load_open_round(
    pool: &SqlitePool,
    space_id: &str,
) -> Result<Option<OpenRound>, CollaborationError> {
    let row: Option<(String, i64)> = sqlx::query_as(
        r#"SELECT id, current_ordinal FROM collaboration_rounds
           WHERE space_id = ? AND state IN ('open', 'closing')
           ORDER BY created_at ASC LIMIT 1"#,
    )
    .bind(space_id)
    .fetch_optional(pool)
    .await
    .map_err(db)?;
    Ok(row.map(|(id, current_ordinal)| OpenRound {
        id,
        current_ordinal,
    }))
}

fn sort_splice_targets(to: &[String], content: &str, targets: &mut [super::ResolvedTarget]) {
    let explicit_to: Vec<String> = to
        .iter()
        .map(|name| name.trim().trim_start_matches('@').trim().to_string())
        .filter(|name| {
            !name.is_empty()
                && !is_broadcast_target_name(name)
                && !crate::collaboration::routing::is_user_target_name(name)
        })
        .collect();
    targets.sort_by(|a, b| {
        let a_to = explicit_to
            .iter()
            .position(|name| {
                name == &a.nickname || a.conversation_id.is_some_and(|id| id.to_string() == *name)
            })
            .unwrap_or(usize::MAX);
        let b_to = explicit_to
            .iter()
            .position(|name| {
                name == &b.nickname || b.conversation_id.is_some_and(|id| id.to_string() == *name)
            })
            .unwrap_or(usize::MAX);
        let a_mention = first_mention_offset(content, &a.nickname).unwrap_or(usize::MAX);
        let b_mention = first_mention_offset(content, &b.nickname).unwrap_or(usize::MAX);
        (a_to, a_mention, &a.nickname).cmp(&(b_to, b_mention, &b.nickname))
    });
}

async fn plan_untargeted_round_tail_append(
    pool: &SqlitePool,
    open: &OpenRound,
    targets: &[super::ResolvedTarget],
    operation_id: Uuid,
) -> Result<Vec<QueuedSpaceDelivery>, CollaborationError> {
    let waiting_count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM collaboration_space_deliveries
           WHERE round_id = ? AND round_ordinal > ? AND receipt_state IN ('queued', 'processing')"#,
    )
    .bind(&open.id)
    .bind(open.current_ordinal)
    .fetch_one(pool)
    .await
    .map_err(db)?;
    if waiting_count > 0 {
        return Ok(Vec::new());
    }
    let speaking: Vec<String> = sqlx::query_scalar(
        r#"SELECT conversation_id FROM collaboration_space_deliveries
           WHERE round_id = ? AND (round_ordinal = ? OR receipt_state = 'processing')"#,
    )
    .bind(&open.id)
    .bind(open.current_ordinal)
    .fetch_all(pool)
    .await
    .map_err(db)?;
    let max_ordinal: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(round_ordinal), ?) FROM collaboration_space_deliveries WHERE round_id = ?",
    )
    .bind(open.current_ordinal)
    .bind(&open.id)
    .fetch_one(pool)
    .await
    .map_err(db)?;
    let mut next_ordinal = max_ordinal + 1;
    let mut inserts = Vec::new();
    for target in targets {
        if target.dest_thread_id.is_some() {
            continue;
        }
        let Some(target_id) = target.conversation_id else {
            continue;
        };
        if speaking.iter().any(|cid| cid == &target_id.to_string()) {
            continue;
        }
        inserts.push(QueuedSpaceDelivery {
            conversation_id: target_id,
            operation_id: delivery_operation_id(operation_id, target_id),
            round_id: Some(open.id.clone()),
            round_ordinal: Some(next_ordinal),
        });
        next_ordinal += 1;
    }
    Ok(inserts)
}

async fn plan_round_splice(
    pool: &SqlitePool,
    open: &OpenRound,
    sender: Option<Uuid>,
    to: &[String],
    content: &str,
    targets: &[super::ResolvedTarget],
    operation_id: Uuid,
) -> Result<RoundSplicePlan, CollaborationError> {
    let slots: Vec<(String, i64, String, String)> = sqlx::query_as(
        r#"SELECT conversation_id, COALESCE(round_ordinal, 0), receipt_state, space_message_id
           FROM collaboration_space_deliveries
           WHERE round_id = ?
           ORDER BY COALESCE(round_ordinal, 0) ASC"#,
    )
    .bind(&open.id)
    .fetch_all(pool)
    .await
    .map_err(db)?;

    let mut local_targets: Vec<super::ResolvedTarget> = targets
        .iter()
        .filter(|target| {
            target.dest_thread_id.is_none()
                && target.conversation_id.is_some_and(|id| Some(id) != sender)
        })
        .cloned()
        .collect();
    sort_splice_targets(to, content, &mut local_targets);

    let speaking: std::collections::HashSet<String> = slots
        .iter()
        .filter(|(_, ordinal, state, _)| {
            matches!(state.as_str(), "queued" | "processing")
                && (*ordinal == open.current_ordinal || state == "processing")
        })
        .map(|(conversation_id, _, _, _)| conversation_id.clone())
        .collect();
    let waiting_by_conversation: std::collections::HashMap<String, (i64, String, String)> = slots
        .iter()
        .filter(|(_, ordinal, state, _)| *ordinal > open.current_ordinal && state == "queued")
        .map(|(conversation_id, ordinal, state, message_id)| {
            (
                conversation_id.clone(),
                (*ordinal, state.clone(), message_id.clone()),
            )
        })
        .collect();

    let mut next_ordinal = open.current_ordinal + 1;
    let mut updates = Vec::new();
    let mut inserts = Vec::new();
    let mut placed = std::collections::HashSet::new();

    for target in &local_targets {
        let Some(target_id) = target.conversation_id else {
            continue;
        };
        let key = target_id.to_string();
        if speaking.contains(&key) {
            if sender.is_none() {
                inserts.push(QueuedSpaceDelivery {
                    conversation_id: target_id,
                    operation_id: delivery_operation_id(operation_id, target_id),
                    round_id: None,
                    round_ordinal: None,
                });
            } else {
                placed.insert(key.clone());
                if let Some((_, _, message_id)) = waiting_by_conversation.get(&key) {
                    updates.push((key, message_id.clone(), next_ordinal, true));
                } else {
                    inserts.push(QueuedSpaceDelivery {
                        conversation_id: target_id,
                        operation_id: delivery_operation_id(operation_id, target_id),
                        round_id: Some(open.id.clone()),
                        round_ordinal: Some(next_ordinal),
                    });
                }
                next_ordinal += 1;
            }
            continue;
        }
        placed.insert(key.clone());
        if let Some((_, _, message_id)) = waiting_by_conversation.get(&key) {
            updates.push((key, message_id.clone(), next_ordinal, true));
        } else {
            inserts.push(QueuedSpaceDelivery {
                conversation_id: target_id,
                operation_id: delivery_operation_id(operation_id, target_id),
                round_id: Some(open.id.clone()),
                round_ordinal: Some(next_ordinal),
            });
        }
        next_ordinal += 1;
    }

    let mut remaining: Vec<(String, String, i64)> = slots
        .iter()
        .filter(|(conversation_id, ordinal, state, _)| {
            !placed.contains(conversation_id)
                && !speaking.contains(conversation_id)
                && *ordinal > open.current_ordinal
                && (state == "queued" || state == "processing")
        })
        .map(|(conversation_id, ordinal, _, message_id)| {
            (conversation_id.clone(), message_id.clone(), *ordinal)
        })
        .collect();
    remaining.sort_by_key(|(_, _, ordinal)| *ordinal);
    for (conversation_id, message_id, _) in remaining {
        updates.push((conversation_id, message_id, next_ordinal, false));
        next_ordinal += 1;
    }

    for target in targets {
        if target.dest_thread_id.is_none() {
            continue;
        }
        let Some(target_id) = target.conversation_id else {
            continue;
        };
        if Some(target_id) == sender {
            continue;
        }
        inserts.push(QueuedSpaceDelivery {
            conversation_id: target_id,
            operation_id: delivery_operation_id(operation_id, target_id),
            round_id: None,
            round_ordinal: None,
        });
    }

    Ok(RoundSplicePlan { updates, inserts })
}

mod events_and_cancel;
pub use events_and_cancel::*;
