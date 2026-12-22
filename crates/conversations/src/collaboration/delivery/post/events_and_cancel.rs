use super::*;

pub(crate) async fn insert_collaboration_limit_notice(
    pool: &SqlitePool,
    space_id: &str,
) -> Result<(), CollaborationError> {
    let published = now_stamp();
    let message_id = Uuid::new_v4().to_string();
    let mut extra = Map::new();
    extra.insert(
        "content_en".to_string(),
        json!(COLLABORATION_LIMIT_NOTICE_EN),
    );
    let envelope = build_space_envelope(NewSpaceEnvelope {
        id: &message_id,
        sender: ENVELOPE_SYSTEM_SENDER,
        to: Vec::new(),
        content: COLLABORATION_LIMIT_NOTICE_ZH,
        reply_to: None,
        published: &published,
        summary: Some("collaboration_limit"),
        conversation_id: None,
        extra,
    });
    let mut tx = ::db::begin_immediate_tx(pool).await.map_err(db)?;
    let inserted = insert_space_message_tx(
        &mut tx,
        space_id,
        &message_id,
        &envelope,
        &published,
        "system",
        &message_id,
        0,
        &[],
    )
    .await;
    match inserted {
        Ok(_) => {
            tx.commit().await.map_err(db)?;
        }
        Err(error) => {
            let _ = tx.rollback().await;
            return Err(db(error));
        }
    }
    Ok(())
}

pub(super) fn format_group_created_fallback_content(
    actor_name: Option<&str>,
    actor_is_user: bool,
    group_name: &str,
    members: &[String],
) -> String {
    let actor = if actor_is_user {
        "You"
    } else {
        actor_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Bot")
    };
    if members.is_empty() {
        format!("{actor} created {group_name}")
    } else {
        format!("{actor} created {group_name} with {}", members.join(", "))
    }
}

pub(super) fn format_member_added_fallback_content(
    actor_name: Option<&str>,
    actor_is_user: bool,
    member_nickname: &str,
) -> String {
    if actor_is_user {
        format!("You invited {member_nickname} to join the group")
    } else if let Some(actor) = actor_name
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(member_nickname.trim()))
    {
        format!("{actor} invited {member_nickname} to join the group")
    } else {
        format!("{member_nickname} joined the group")
    }
}

pub(crate) async fn insert_group_created_event(
    pool: &SqlitePool,
    space_id: &str,
    actor_name: Option<&str>,
    actor_is_user: bool,
    group_name: &str,
) -> Result<(), CollaborationError> {
    if parse_unassigned_space_id(space_id).is_some()
        || space_id.starts_with(identity::DIRECT_PREFIX)
    {
        return Ok(());
    }
    let clean_actor = actor_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let clean_group = group_name.trim();
    let published = now_stamp();
    let message_id = Uuid::new_v4().to_string();
    let content = format_group_created_fallback_content(
        clean_actor.as_deref(),
        actor_is_user,
        clean_group,
        &[],
    );
    let mut extra = Map::new();
    extra.insert(
        "spaceEvent".to_string(),
        json!({
            "kind": "group_created",
            "actorName": clean_actor,
            "actorIsUser": actor_is_user,
            "groupName": clean_group,
            "members": [],
        }),
    );
    let envelope = build_space_envelope(NewSpaceEnvelope {
        id: &message_id,
        sender: ENVELOPE_SYSTEM_SENDER,
        to: Vec::new(),
        content: &content,
        reply_to: None,
        published: &published,
        summary: Some("space_event"),
        conversation_id: None,
        extra,
    });
    let mut tx = ::db::begin_immediate_tx(pool).await.map_err(db)?;
    let inserted = insert_space_message_tx(
        &mut tx,
        space_id,
        &message_id,
        &envelope,
        &published,
        "system",
        &message_id,
        0,
        &[],
    )
    .await;
    match inserted {
        Ok(_) => {
            tx.commit().await.map_err(db)?;
        }
        Err(error) => {
            let _ = tx.rollback().await;
            return Err(db(error));
        }
    }
    Ok(())
}

pub(crate) async fn record_member_added_event(
    pool: &SqlitePool,
    space_id: &str,
    actor_name: Option<&str>,
    actor_is_user: bool,
    member_nickname: &str,
    prefer_coalesce_initial: bool,
) -> Result<(), CollaborationError> {
    if parse_unassigned_space_id(space_id).is_some()
        || space_id.starts_with(identity::DIRECT_PREFIX)
    {
        return Ok(());
    }
    let clean_member = member_nickname.trim();
    if clean_member.is_empty() {
        return Ok(());
    }
    let clean_actor = actor_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut tx = ::db::begin_immediate_tx(pool).await.map_err(db)?;

    let outcome: Result<(), CollaborationError> = async {
        let total_messages: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM collaboration_space_messages WHERE space_id = ?",
        )
        .bind(space_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;

        if total_messages == 1 {
            let first_row: Option<(String, String, String, String)> = sqlx::query_as(
                r#"SELECT id, envelope_json, origin, created_at
                   FROM collaboration_space_messages
                   WHERE space_id = ?
                   ORDER BY seq ASC
                   LIMIT 1"#,
            )
            .bind(space_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?;

            if let Some((row_id, raw_env, origin, created_at)) = first_row
                && origin == "system"
                && let Ok(mut env) = serde_json::from_str::<Value>(&raw_env)
                && env
                    .pointer("/spaceEvent/kind")
                    .and_then(Value::as_str)
                    == Some("group_created")
            {
                let evt_actor_is_user = env
                    .pointer("/spaceEvent/actorIsUser")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let evt_actor_name = env
                    .pointer("/spaceEvent/actorName")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let same_actor = evt_actor_is_user == actor_is_user
                    && evt_actor_name.as_deref() == clean_actor.as_deref();
                let within_initial_window = chrono::DateTime::parse_from_rfc3339(&created_at)
                    .map(|dt| (Utc::now() - dt.with_timezone(&Utc)) <= Duration::seconds(120))
                    .unwrap_or(false);

                if same_actor && (prefer_coalesce_initial || within_initial_window) {
                    // Don't list the creator in the "with ..." list if they were re-added.
                    let is_creator_self = evt_actor_name
                        .as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(clean_member));
                    if !is_creator_self {
                        let mut members: Vec<String> = env
                            .pointer("/spaceEvent/members")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default();
                        if !members.iter().any(|m| m.eq_ignore_ascii_case(clean_member)) {
                            members.push(clean_member.to_string());
                        }
                        let group_name = env
                            .pointer("/spaceEvent/groupName")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        let updated_content = format_group_created_fallback_content(
                            evt_actor_name.as_deref(),
                            evt_actor_is_user,
                            &group_name,
                            &members,
                        );
                        if let Some(evt_obj) =
                            env.get_mut("spaceEvent").and_then(Value::as_object_mut)
                        {
                            evt_obj.insert("members".to_string(), json!(members));
                        }
                        env["content"] = json!(updated_content);
                        sqlx::query(
                            "UPDATE collaboration_space_messages SET envelope_json = ? WHERE id = ?",
                        )
                        .bind(env.to_string())
                        .bind(&row_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(db)?;
                        let stamp = now_stamp();
                        append_space_event_tx(
                            &mut tx,
                            space_id,
                            "message",
                            Some(&row_id),
                            &json!({ "action": "space_event_updated" }),
                            &stamp,
                        )
                        .await?;
                    }
                    return Ok(());
                }
            }
        }

        let published = now_stamp();
        let message_id = Uuid::new_v4().to_string();
        let content = format_member_added_fallback_content(
            clean_actor.as_deref(),
            actor_is_user,
            clean_member,
        );
        let mut extra = Map::new();
        extra.insert(
            "spaceEvent".to_string(),
            json!({
                "kind": "member_invited",
                "actorName": clean_actor,
                "actorIsUser": actor_is_user,
                "memberName": clean_member,
            }),
        );
        let envelope = build_space_envelope(NewSpaceEnvelope {
            id: &message_id,
            sender: ENVELOPE_SYSTEM_SENDER,
            to: Vec::new(),
            content: &content,
            reply_to: None,
            published: &published,
            summary: Some("space_event"),
            conversation_id: None,
            extra,
        });
        insert_space_message_tx(
            &mut tx,
            space_id,
            &message_id,
            &envelope,
            &published,
            "system",
            &message_id,
            0,
            &[],
        )
        .await
        .map_err(db)?;
        Ok(())
    }
    .await;

    finish_tx(tx, outcome).await
}

pub(crate) async fn attach_provision_activity_to_latest_agent_message(
    pool: &SqlitePool,
    space_id: &str,
    conversation_id: Uuid,
    after_seq: i64,
    activity: &SpaceTurnProvisionActivity,
) -> Result<bool, CollaborationError> {
    if activity.is_empty() {
        return Ok(false);
    }
    let rows: Vec<(String, String)> = sqlx::query_as(
        r#"SELECT id, envelope_json
           FROM collaboration_space_messages
           WHERE space_id = ? AND seq > ? AND origin = 'agent'
           ORDER BY seq DESC
           LIMIT 10"#,
    )
    .bind(space_id)
    .bind(after_seq)
    .fetch_all(pool)
    .await
    .map_err(db)?;
    let nickname = member_nickname(pool, space_id, conversation_id)
        .await
        .ok()
        .flatten();
    let target = rows.into_iter().find(|(_, raw)| {
        let parsed = parse_space_envelope_str(raw);
        envelope_sender_is_conversation(&parsed, conversation_id, nickname.as_deref())
    });
    let Some((msg_id, raw_env)) = target else {
        return Ok(false);
    };
    let Ok(mut env) = serde_json::from_str::<Value>(&raw_env) else {
        return Ok(false);
    };
    if let Some(obj) = env.as_object_mut() {
        obj.insert("provisionActivity".to_string(), json!(activity));
    }
    let mut tx = ::db::begin_immediate_tx(pool).await.map_err(db)?;
    let outcome: Result<(), CollaborationError> = async {
        sqlx::query("UPDATE collaboration_space_messages SET envelope_json = ? WHERE id = ?")
            .bind(env.to_string())
            .bind(&msg_id)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let stamp = now_stamp();
        append_space_event_tx(
            &mut tx,
            space_id,
            "message",
            Some(&msg_id),
            &json!({ "action": "provision_activity_attached" }),
            &stamp,
        )
        .await?;
        Ok(())
    }
    .await;
    finish_tx(tx, outcome).await?;
    Ok(true)
}

/// Private-chat IM is projected from conversation events. Mirror a DM
/// `post_to_space` into the sender's log so the greeting appears there.
pub(crate) async fn project_direct_space_post(
    pool: &SqlitePool,
    conversation_id: Uuid,
    message_id: &str,
    content: &str,
) -> Result<(), CollaborationError> {
    let event = ConversationEvent::AssistantTextDelta {
        text: content.to_string(),
        message_id: Some(message_id.to_string()),
    };
    let normalized = serde_json::to_string(&event).map_err(|error| {
        CollaborationError::new("conversation_control_failed", error.to_string())
    })?;
    let key = format!("space-post:{message_id}");
    ConversationEventAppender::append(
        pool,
        AppendConversationEvent {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: None,
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            source: "host",
            event_kind: "assistant_text_delta",
            normalized_json: &normalized,
            raw_json: None,
            idempotency_key: Some(&key),
        },
    )
    .await
    .map_err(db)?;
    Ok(())
}

pub(crate) fn caller_may_cancel_turn(
    caller_id: Option<Uuid>,
    turn_conversation_id: Uuid,
    message_actor: Option<Uuid>,
) -> bool {
    match caller_id {
        None => true,
        Some(caller) => caller == turn_conversation_id || message_actor == Some(caller),
    }
}

/// Cancel an open collaboration turn (or every open turn for `message_id`).
pub async fn cancel_space_turn(
    pool: &SqlitePool,
    space_id: &str,
    message_id: Option<&str>,
    turn_id: Option<&str>,
    caller_id: Option<Uuid>,
) -> Result<Vec<String>, CollaborationError> {
    let default_ctx = DeliveryContext::default();
    cancel_space_turn_with(pool, space_id, message_id, turn_id, caller_id, &default_ctx).await
}

/// Cancel an open collaboration turn using the supplied [`DeliveryContext`].
pub async fn cancel_space_turn_with(
    pool: &SqlitePool,
    space_id: &str,
    message_id: Option<&str>,
    turn_id: Option<&str>,
    caller_id: Option<Uuid>,
    ctx: &DeliveryContext,
) -> Result<Vec<String>, CollaborationError> {
    if !space_tracks_turns(space_id) {
        return Err(CollaborationError::new(
            "invalid_space_for_direct_chat",
            "direct chats do not keep collaboration turns",
        ));
    }
    let turn_id = turn_id.map(str::trim).filter(|id| !id.is_empty());
    let message_id = message_id.map(str::trim).filter(|id| !id.is_empty());
    if turn_id.is_none() && message_id.is_none() {
        return Err(CollaborationError::new(
            "not_found",
            "turnId or messageId is required",
        ));
    }
    let rows = sqlx::query_as::<_, (String, String, String, String, Option<String>)>(
        r#"SELECT t.id, t.space_id, t.space_message_id, t.conversation_id, t.round_id
           FROM collaboration_turns t
           LEFT JOIN collaboration_space_messages m ON m.id = t.space_message_id
           WHERE (t.space_id = ? OR m.space_id = ?)
             AND t.state <> 'finished'
             AND (? IS NULL OR t.id = ?)
             AND (? IS NULL OR t.space_message_id = ?)"#,
    )
    .bind(space_id)
    .bind(space_id)
    .bind(turn_id)
    .bind(turn_id)
    .bind(message_id)
    .bind(message_id)
    .fetch_all(pool)
    .await
    .map_err(db)?;
    if rows.is_empty() {
        return Err(CollaborationError::new("not_found", "turn was not found"));
    }
    let now = now_stamp();
    let mut cancelled = Vec::new();
    let mut rounds_to_advance = Vec::new();
    for (id, _turn_space, space_message_id, conversation_raw, round_id) in rows {
        let Ok(turn_conversation_id) = Uuid::parse_str(&conversation_raw) else {
            continue;
        };
        let actor = message_actor_conversation(pool, &space_message_id).await?;
        if !caller_may_cancel_turn(caller_id, turn_conversation_id, actor) {
            continue;
        }
        let updated = sqlx::query(
            r#"UPDATE collaboration_turns
               SET outcome = 'cancelled', state = 'finished', updated_at = ?
               WHERE id = ? AND state <> 'finished'"#,
        )
        .bind(&now)
        .bind(&id)
        .execute(pool)
        .await
        .map_err(db)?;
        if updated.rows_affected() == 0 {
            continue;
        }
        sqlx::query(
            r#"UPDATE collaboration_space_deliveries
               SET receipt_state = 'cancelled', receipt_updated_at = ?
               WHERE turn_id = ? AND receipt_state IN ('queued', 'processing')"#,
        )
        .bind(&now)
        .bind(&id)
        .execute(pool)
        .await
        .map_err(db)?;
        let _ = append_space_event_pool(
            pool,
            space_id,
            "turn",
            Some(&space_message_id),
            &json!({
                "action": "cancelled",
                "turn_id": id,
                "conversation_id": turn_conversation_id.to_string(),
                "outcome": "cancelled",
                "receipt_state": "cancelled",
            }),
        )
        .await;
        if let Some(rid) = round_id {
            rounds_to_advance.push(rid);
        }
        cancelled.push(id);
    }
    if cancelled.is_empty() {
        return Err(CollaborationError::new(
            "out_of_scope",
            "caller cannot cancel this turn",
        ));
    }
    for rid in rounds_to_advance {
        let _ = advance_round(pool, &rid, ctx).await;
    }
    routing::notify_delivery_sweep(pool);
    Ok(cancelled)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceTurnInterrupt {
    pub space_id: String,
    pub member_id: String,
    pub nickname: String,
    pub conversation_id: String,
    pub turn_ids: Vec<String>,
    pub active_turn_id: Option<String>,
    pub interrupted: bool,
}

/// Interrupt a member's in-flight turn in this group. Any agent seat of the
/// group may interrupt another agent seat; the space boundary is the whole
/// permission model, so direct chats and the unassigned space are rejected.
///
/// The Agent turn is the source of truth: it is stopped first, then the
/// collaboration ledger is closed so rounds can advance. A host without a
/// [`TurnInterruptor`] fails before touching the ledger instead of reporting an
/// interruption that never happened.
pub async fn interrupt_space_member_turn(
    pool: &SqlitePool,
    space_id: &str,
    caller_id: Uuid,
    member_ref: &str,
    reason: Option<&str>,
    delivery: &DeliveryContext,
) -> Result<SpaceTurnInterrupt, CollaborationError> {
    let space_id = space_id.trim();
    if space_id.is_empty() {
        return Err(CollaborationError::new(
            "invalid_argument",
            "space_id is required",
        ));
    }
    if space_id.starts_with(identity::DIRECT_PREFIX) {
        return Err(CollaborationError::new(
            "invalid_space_for_direct_chat",
            "direct chats do not keep collaboration turns",
        ));
    }
    roles::require_group_space(space_id)?;
    let space = load_space(pool, space_id).await?;

    let caller = match caller_seat(pool, space_id, caller_id).await {
        Ok(seat) => seat,
        Err(err) => {
            let caller_session = live_session(load_session(pool, caller_id).await?)?;
            if caller_session.workspace_id.to_string() == space.workspace_id
                && roles::is_caller_workspace_supervisor(pool, caller_id).await?
            {
                let caller_identity =
                    identity_member_id_for_conversation(pool, Some(&caller_id.to_string()))
                        .await?
                        .unwrap_or_else(|| caller_id.to_string());
                let nickname: String = sqlx::query_scalar(
                    "SELECT name FROM collaboration_members WHERE id = ? LIMIT 1",
                )
                .bind(&caller_identity)
                .fetch_optional(pool)
                .await
                .map_err(db)?
                .unwrap_or_else(|| "Supervisor".to_string());
                roles::MemberRecord {
                    member_id: caller_identity,
                    conversation_id: Some(caller_id.to_string()),
                    nickname,
                    kind: "agent".to_string(),
                    visible_to_agents: 1,
                }
            } else {
                return Err(err);
            }
        }
    };
    if caller.kind != "agent" {
        return Err(CollaborationError::new(
            "forbidden",
            "only an agent member can interrupt a turn",
        ));
    }
    let target = roles::resolve_space_agent_seat(pool, space_id, member_ref).await?;
    let caller_identity =
        identity_member_id_for_conversation(pool, Some(&caller_id.to_string())).await?;
    let target_identity =
        identity_member_id_for_conversation(pool, target.conversation_id.as_deref()).await?;
    if target.member_id == caller.member_id
        || (caller_identity.is_some() && caller_identity == target_identity)
    {
        return Err(CollaborationError::new(
            "invalid_argument",
            "a member cannot interrupt its own turn",
        ));
    }
    let Some(conversation_id) = target
        .conversation_id
        .as_deref()
        .and_then(|raw| Uuid::parse_str(raw).ok())
    else {
        return Err(CollaborationError::new(
            "not_found",
            "member has no conversation in this space",
        ));
    };
    let Some(interruptor) = delivery.interruptor.clone() else {
        return Err(CollaborationError::new(
            "unavailable",
            "this host cannot interrupt Agent turns",
        ));
    };

    let open_turns = sqlx::query_as::<_, (String, Option<String>)>(
        r#"SELECT id, round_id FROM collaboration_turns
           WHERE space_id = ? AND conversation_id = ? AND state <> 'finished'
           ORDER BY created_at"#,
    )
    .bind(space_id)
    .bind(conversation_id.to_string())
    .fetch_all(pool)
    .await
    .map_err(db)?;
    if open_turns.is_empty() {
        return Err(CollaborationError::new(
            "not_found",
            "member has no running turn in this space",
        ));
    }

    let active_turn_id: Option<String> = sqlx::query_scalar(
        r#"SELECT turn.id FROM sessions conversation
           JOIN conversation_turns turn ON turn.id = conversation.active_turn_id
           WHERE conversation.id = ? AND conversation.deleted_at IS NULL"#,
    )
    .bind(conversation_id)
    .fetch_optional(pool)
    .await
    .map_err(db)?;

    interruptor
        .interrupt_turn(
            conversation_id,
            reason
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(str::to_string),
        )
        .await
        .map_err(|error| {
            CollaborationError::new(
                "conversation_control_failed",
                format!("failed to interrupt the Agent turn: {error}"),
            )
        })?;

    let now = now_stamp();
    let mut changed = false;
    let mut turn_ids = Vec::with_capacity(open_turns.len());
    for (turn_id, round_id) in &open_turns {
        changed |= sqlx::query(
            r#"UPDATE collaboration_turns
               SET outcome = 'cancelled', state = 'finished', updated_at = ?
               WHERE id = ? AND state <> 'finished'"#,
        )
        .bind(&now)
        .bind(turn_id)
        .execute(pool)
        .await
        .map_err(db)?
        .rows_affected()
            > 0;
        changed |= sqlx::query(
            r#"UPDATE collaboration_space_deliveries
               SET receipt_state = 'cancelled', receipt_updated_at = ?
               WHERE turn_id = ? AND receipt_state IN ('queued', 'processing')"#,
        )
        .bind(&now)
        .bind(turn_id)
        .execute(pool)
        .await
        .map_err(db)?
        .rows_affected()
            > 0;
        turn_ids.push(turn_id.clone());
        if let Some(round_id) = round_id {
            let _ = advance_round(pool, round_id, delivery).await;
        }
    }
    let _ = append_space_event_pool(
        pool,
        space_id,
        "turn",
        None,
        &json!({
            "action": "interrupted",
            "turn_ids": turn_ids,
            "conversation_id": conversation_id.to_string(),
            "member_id": target.member_id,
            "nickname": target.nickname,
            "caller_member_id": caller.member_id,
            "caller_nickname": caller.nickname,
            "reason": reason.map(str::trim).filter(|value| !value.is_empty()),
        }),
    )
    .await;

    if changed {
        routing::notify_delivery_sweep(pool);
    }
    Ok(SpaceTurnInterrupt {
        space_id: space_id.to_string(),
        member_id: target.member_id,
        nickname: target.nickname,
        conversation_id: conversation_id.to_string(),
        turn_ids,
        active_turn_id,
        interrupted: true,
    })
}

#[tokio::test]
async fn interrupt_does_not_signal_when_turn_already_finished_during_interrupt() {
    use crate::collaboration::test_support::*;

    struct FinishDuringInterrupt(SqlitePool);

    #[async_trait::async_trait]
    impl TurnInterruptor for FinishDuringInterrupt {
        async fn interrupt_turn(&self, _: Uuid, _: Option<String>) -> Result<(), String> {
            sqlx::raw_sql(
                "UPDATE collaboration_turns SET state = 'finished', outcome = 'cancelled';
                 UPDATE collaboration_space_deliveries SET receipt_state = 'cancelled';",
            )
            .execute(&self.0)
            .await
            .unwrap();
            Ok(())
        }
    }

    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    create_session(&pool, a, workspace, Some("A")).await;
    create_session(&pool, b, workspace, Some("B")).await;
    let space = space_of(&pool, a).await;
    add_space_member(&pool, a, &space, b, "B", Uuid::new_v4())
        .await
        .unwrap();
    post_as(&pool, Some(a), &space, "@B work", &[]).await;
    let delivery = DeliveryContext {
        interruptor: Some(std::sync::Arc::new(FinishDuringInterrupt(pool.clone()))),
        ..Default::default()
    };
    let retry = routing::register_delivery_sweep(&pool);
    interrupt_space_member_turn(&pool, &space, a, "B", None, &delivery)
        .await
        .unwrap();
    assert!(
        !routing::retry_before_deadline(&pool, &delivery, &retry, std::future::ready(())).await
    );
}
