use super::*;

pub(super) async fn dm_space_messages_since(
    pool: &SqlitePool,
    thread_id: &str,
    conversation_id: Uuid,
    after_seq: i64,
) -> Result<Vec<DmMessage>, CollaborationError> {
    let rows = sqlx::query_as::<_, SpaceDmRow>(
        r#"SELECT m.id, m.seq, m.envelope_json, m.origin, m.created_at,
                  d.status, d.receipt_state,
                  CASE
                    WHEN m.origin = 'user' THEN NULL
                    ELSE COALESCE(
                      d.turn_id,
                      (SELECT ct.id FROM collaboration_turns ct
                       WHERE ct.space_message_id = json_extract(m.envelope_json, '$.reply_to')
                         AND (
                           ct.space_id = m.space_id
                           OR ct.conversation_id = json_extract(m.envelope_json, '$.conversation_id')
                         )
                       ORDER BY ct.created_at DESC LIMIT 1)
                    )
                  END AS resolved_turn_id
           FROM collaboration_space_messages m
           LEFT JOIN collaboration_space_deliveries d
             ON d.space_message_id = m.id AND d.conversation_id = ?
           WHERE m.space_id = ? AND m.seq > ?
           ORDER BY m.seq ASC"#,
    )
    .bind(conversation_id.to_string())
    .bind(thread_id)
    .bind(after_seq)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        if let Some(message) = parse_space_dm_row(row) {
            out.push(message);
        }
    }
    Ok(out)
}

/// Fetch at most `limit` latest visible post-cutover DM messages (optionally strictly
/// before `initial_before_seq`) in ascending `seq` order using descending queries.
pub(super) async fn dm_space_messages_tail(
    pool: &SqlitePool,
    thread_id: &str,
    conversation_id: Uuid,
    limit: usize,
) -> Result<Vec<DmMessage>, CollaborationError> {
    dm_space_messages_window_before(pool, thread_id, conversation_id, None, limit).await
}

pub(super) async fn dm_space_messages_window_before(
    pool: &SqlitePool,
    thread_id: &str,
    conversation_id: Uuid,
    initial_before_seq: Option<i64>,
    limit: usize,
) -> Result<Vec<DmMessage>, CollaborationError> {
    if limit == 0 || initial_before_seq.is_some_and(|seq| seq <= 1) {
        return Ok(Vec::new());
    }
    let batch_size = (limit.saturating_mul(2).max(64)) as i64;
    let mut before_seq: Option<i64> = initial_before_seq;
    let mut collected_rev = Vec::with_capacity(limit);

    loop {
        let rows = match before_seq {
            Some(upper) => {
                sqlx::query_as::<_, SpaceDmRow>(
                    r#"SELECT m.id, m.seq, m.envelope_json, m.origin, m.created_at,
                              d.status, d.receipt_state,
                              CASE
                                WHEN m.origin = 'user' THEN NULL
                                ELSE COALESCE(
                                  d.turn_id,
                                  (SELECT ct.id FROM collaboration_turns ct
                                   WHERE ct.space_message_id = json_extract(m.envelope_json, '$.reply_to')
                                     AND (
                                       ct.space_id = m.space_id
                                       OR ct.conversation_id = json_extract(m.envelope_json, '$.conversation_id')
                                     )
                                   ORDER BY ct.created_at DESC LIMIT 1)
                                )
                              END AS resolved_turn_id
                       FROM collaboration_space_messages m
                       LEFT JOIN collaboration_space_deliveries d
                         ON d.space_message_id = m.id AND d.conversation_id = ?
                       WHERE m.space_id = ? AND m.seq < ?
                       ORDER BY m.seq DESC
                       LIMIT ?"#,
                )
                .bind(conversation_id.to_string())
                .bind(thread_id)
                .bind(upper)
                .bind(batch_size)
                .fetch_all(pool)
                .await
                .map_err(db_err)?
            }
            None => {
                sqlx::query_as::<_, SpaceDmRow>(
                    r#"SELECT m.id, m.seq, m.envelope_json, m.origin, m.created_at,
                              d.status, d.receipt_state,
                              CASE
                                WHEN m.origin = 'user' THEN NULL
                                ELSE COALESCE(
                                  d.turn_id,
                                  (SELECT ct.id FROM collaboration_turns ct
                                   WHERE ct.space_message_id = json_extract(m.envelope_json, '$.reply_to')
                                     AND (
                                       ct.space_id = m.space_id
                                       OR ct.conversation_id = json_extract(m.envelope_json, '$.conversation_id')
                                     )
                                   ORDER BY ct.created_at DESC LIMIT 1)
                                )
                              END AS resolved_turn_id
                       FROM collaboration_space_messages m
                       LEFT JOIN collaboration_space_deliveries d
                         ON d.space_message_id = m.id AND d.conversation_id = ?
                       WHERE m.space_id = ?
                       ORDER BY m.seq DESC
                       LIMIT ?"#,
                )
                .bind(conversation_id.to_string())
                .bind(thread_id)
                .bind(batch_size)
                .fetch_all(pool)
                .await
                .map_err(db_err)?
            }
        };

        let fetched_count = rows.len();
        let oldest_seq = rows.last().map(|r| r.1);
        for row in rows {
            if let Some(message) = parse_space_dm_row(row) {
                if collected_rev
                    .last()
                    .is_some_and(|prev: &DmMessage| prev.id == message.id)
                {
                    continue;
                }
                collected_rev.push(message);
                if collected_rev.len() >= limit {
                    break;
                }
            }
        }
        if collected_rev.len() >= limit || fetched_count < batch_size as usize {
            break;
        }
        match oldest_seq {
            Some(seq) if seq > 1 => before_seq = Some(seq),
            _ => break,
        }
    }

    collected_rev.reverse();
    Ok(collected_rev)
}

pub(super) async fn dm_streaming_draft(
    pool: &SqlitePool,
    conversation_id: Uuid,
    thread_id: &str,
    cutover_seq: i64,
) -> Result<Option<DmMessage>, CollaborationError> {
    let open_turns: Vec<(String, String, String, i64, String, Option<String>)> = sqlx::query_as(
        r#"SELECT t.id, t.space_message_id, m.space_id, m.seq, m.created_at, d.receipt_state
           FROM collaboration_turns t
           JOIN collaboration_space_messages m ON m.id = t.space_message_id
           LEFT JOIN collaboration_space_deliveries d
             ON d.space_message_id = t.space_message_id
            AND d.conversation_id = t.conversation_id
           WHERE (t.space_id = ? OR m.space_id = ?) AND t.conversation_id = ? AND t.state = 'running'
           ORDER BY m.seq ASC, t.created_at ASC"#,
    )
    .bind(thread_id)
    .bind(thread_id)
    .bind(conversation_id.to_string())
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    if open_turns.is_empty() {
        return Ok(None);
    }
    let mut chosen_turn_id: Option<String> = None;
    let mut chosen_processing = false;
    let mut trigger_seq = i64::MAX;
    for (tid, trigger_msg_id, origin_space_id, origin_seq, origin_created_at, receipt_state) in
        open_turns
    {
        let resolved_seq = crate::collaboration::resolve_turn_trigger_seq_in_space(
            pool,
            thread_id,
            &origin_space_id,
            &trigger_msg_id,
            origin_seq,
            &origin_created_at,
        )
        .await?;
        trigger_seq = trigger_seq.min(resolved_seq);
        let is_processing = receipt_state.as_deref() == Some("processing");
        if chosen_turn_id.is_none() || is_processing || !chosen_processing {
            chosen_turn_id = Some(tid);
            chosen_processing = chosen_processing || is_processing;
        }
    }
    let Some(turn_id) = chosen_turn_id else {
        return Ok(None);
    };
    let posted_rows: Vec<(i64, String)> = sqlx::query_as(
        r#"SELECT seq, envelope_json FROM collaboration_space_messages
           WHERE space_id = ? AND seq > ? AND origin = 'agent'
           ORDER BY seq ASC"#,
    )
    .bind(thread_id)
    .bind(trigger_seq)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let max_seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(seq), 0) FROM collaboration_space_messages WHERE space_id = ?",
    )
    .bind(thread_id)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    let draft_seq = max_seq.max(trigger_seq) + 1;

    let draft_candidate: Option<(u32, String, String, Option<Value>)> =
        if let Some(step) = crate::collaboration::space_turn_streaming_step(conversation_id) {
            let provision = step
                .provision_activity
                .and_then(|activity| serde_json::to_value(activity).ok());
            Some((step.step_index, step.text, step.updated_at, provision))
        } else {
            let mut from_deltas = None;
            if posted_rows.is_empty() {
                let user_sql = format!(
                    r#"SELECT COALESCE(MAX(sequence), 0)
                       FROM conversation_events
                       WHERE conversation_id = ?
                         AND event_kind IN ({DM_USER_EVENT_KINDS})"#
                );
                let latest_user_seq: i64 = sqlx::query_scalar(&user_sql)
                    .bind(conversation_id)
                    .fetch_one(pool)
                    .await
                    .map_err(db_err)?;
                let lower_seq = latest_user_seq.max(cutover_seq);
                let delta_rows = sqlx::query_as::<_, (i64, String, String)>(
                    r#"SELECT sequence, normalized_json, CAST(created_at AS TEXT)
                       FROM conversation_events
                       WHERE conversation_id = ? AND sequence > ?
                         AND event_kind = 'assistant_text_delta'
                       ORDER BY sequence ASC"#,
                )
                .bind(conversation_id)
                .bind(lower_seq)
                .fetch_all(pool)
                .await
                .map_err(db_err)?;
                if !delta_rows.is_empty() {
                    let mut text = String::new();
                    let mut created_at = String::new();
                    for (_seq, raw, ts) in delta_rows {
                        if let Ok(agents::ConversationEvent::AssistantTextDelta {
                            text: delta,
                            ..
                        }) = serde_json::from_str::<agents::ConversationEvent>(&raw)
                        {
                            text.push_str(&delta);
                            created_at = ts;
                        }
                    }
                    if !text.trim().is_empty() {
                        from_deltas = Some((0, text, created_at, None));
                    }
                }
            }
            if from_deltas.is_some() {
                from_deltas
            } else {
                let _ = crate::ensure_legacy_jsonl_migrated_on_pool(pool, conversation_id).await;
                crate::ConversationProjector::project_turns_summary(pool, conversation_id)
                    .await
                    .ok()
                    .and_then(|turns| {
                        let last_turn = turns.last()?;
                        if last_turn.role != agents::TurnRole::Assistant
                            || last_turn.completed_at.is_some()
                        {
                            return None;
                        }
                        let tool_count = last_turn
                            .blocks
                            .iter()
                            .filter(|block| matches!(block, agents::ContentBlock::ToolUse { .. }))
                            .count() as u32;
                        let last_tool = last_turn.blocks.iter().rposition(|block| {
                            matches!(block, agents::ContentBlock::ToolUse { .. })
                        });
                        let slice = match last_tool {
                            Some(idx) => &last_turn.blocks[idx + 1..],
                            None => &last_turn.blocks[..],
                        };
                        let text = slice
                            .iter()
                            .filter_map(|block| match block {
                                agents::ContentBlock::Text { text } => Some(text.as_str()),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        if text.trim().is_empty() {
                            None
                        } else {
                            Some((tool_count, text, last_turn.timestamp.to_rfc3339(), None))
                        }
                    })
            }
        };

    let Some((step_index, raw_text, created_at, provision_activity)) = draft_candidate else {
        return Ok(None);
    };
    let nickname = identity_member_name_of_conversation(pool, conversation_id)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let text = crate::collaboration::strip_own_nickname_prefix(raw_text.trim(), &nickname);
    let has_provision = provision_activity.is_some();
    if !has_provision && (text.is_empty() || crate::collaboration::is_pass_token(&text)) {
        return Ok(None);
    }
    let effective_text = if crate::collaboration::is_pass_token(&text) {
        String::new()
    } else {
        text
    };
    let already_posted_same = !has_provision
        && posted_rows.iter().any(|(_, raw)| {
            let parsed = crate::collaboration::parse_space_envelope_str(raw);
            crate::collaboration::strip_own_nickname_prefix(parsed.content.trim(), &nickname)
                == effective_text
        });
    if already_posted_same {
        return Ok(None);
    }
    let id = if step_index == 0 {
        format!("draft:{turn_id}")
    } else {
        format!("draft:{turn_id}:{step_index}")
    };
    Ok(Some(DmMessage {
        id,
        seq: draft_seq,
        origin: "agent".into(),
        text: effective_text,
        created_at,
        operation_id: None,
        delivered: None,
        cross_chat_sent_to: None,
        cross_chat_received_from: None,
        provision_activity,
        turn_id: Some(turn_id),
        streaming: Some(true),
    }))
}

pub(super) async fn list_pre_cutover_dm_messages(
    pool: &SqlitePool,
    conversation_id: Uuid,
    since_seq: Option<i64>,
    limit: usize,
    cutover_seq: Option<i64>,
) -> Result<Vec<DmMessage>, CollaborationError> {
    if cutover_seq == Some(0) {
        return Ok(Vec::new());
    }
    let cutover_upper = cutover_seq.map(|seq| seq.saturating_add(1));
    match since_seq {
        Some(since) => {
            if let Some(c_seq) = cutover_seq
                && since >= c_seq
            {
                return Ok(Vec::new());
            }
            let user_event_offset = (limit.saturating_mul(4).saturating_add(4)) as i64;
            let upper_sql = format!(
                r#"SELECT sequence
                   FROM conversation_events
                   WHERE conversation_id = ? AND sequence > ?
                     AND event_kind IN ({DM_USER_EVENT_KINDS})
                   ORDER BY sequence ASC
                   LIMIT 1 OFFSET ?"#
            );
            let mut upper_seq = sqlx::query_scalar::<_, i64>(&upper_sql)
                .bind(conversation_id)
                .bind(since)
                .bind(user_event_offset)
                .fetch_optional(pool)
                .await
                .map_err(db_err)?;
            if let Some(c_upper) = cutover_upper {
                upper_seq = Some(match upper_seq {
                    Some(u) => u.min(c_upper),
                    None => c_upper,
                });
            }
            let mut messages = grouped_dm_rows(
                pool,
                conversation_id,
                dm_rows_since(pool, conversation_id, since, upper_seq).await?,
            )
            .await?;
            messages.retain(|message| {
                message.seq > since && cutover_seq.is_none_or(|c_seq| message.seq <= c_seq)
            });
            if messages.len() < limit && upper_seq != cutover_upper {
                messages = grouped_dm_rows(
                    pool,
                    conversation_id,
                    dm_rows_since(pool, conversation_id, since, cutover_upper).await?,
                )
                .await?;
                messages.retain(|message| {
                    message.seq > since && cutover_seq.is_none_or(|c_seq| message.seq <= c_seq)
                });
            }
            messages.truncate(limit);
            Ok(messages)
        }
        None => {
            let start_seq =
                dm_tail_window_start_seq(pool, conversation_id, limit, cutover_seq).await?;
            let mut messages = grouped_dm_rows(
                pool,
                conversation_id,
                dm_rows_since(pool, conversation_id, start_seq, cutover_upper).await?,
            )
            .await?;
            if let Some(c_seq) = cutover_seq {
                messages.retain(|message| message.seq <= c_seq);
            }
            if messages.len() < limit && start_seq > 0 {
                messages = grouped_dm_rows(
                    pool,
                    conversation_id,
                    dm_rows_since(pool, conversation_id, 0, cutover_upper).await?,
                )
                .await?;
                if let Some(c_seq) = cutover_seq {
                    messages.retain(|message| message.seq <= c_seq);
                }
            }
            let skip = messages.len().saturating_sub(limit);
            Ok(messages.into_iter().skip(skip).collect())
        }
    }
}

#[derive(Debug, Clone)]
pub struct DmMessageWindow {
    pub messages: Vec<DmMessage>,
    pub has_more_before: bool,
    pub oldest_seq: Option<i64>,
}

/// DM history. `since_seq`: messages after that ordinal (oldest first);
/// otherwise the latest `limit` messages.
pub async fn list_dm_messages(
    pool: &SqlitePool,
    conversation_id: Uuid,
    since_seq: Option<i64>,
    limit: Option<i64>,
) -> Result<Vec<DmMessage>, CollaborationError> {
    Ok(
        list_dm_messages_window(pool, conversation_id, since_seq, None, None, limit)
            .await?
            .messages,
    )
}

pub async fn list_dm_messages_window(
    pool: &SqlitePool,
    conversation_id: Uuid,
    since_seq: Option<i64>,
    before_seq: Option<i64>,
    before_id: Option<&str>,
    limit: Option<i64>,
) -> Result<DmMessageWindow, CollaborationError> {
    let limit = usize::try_from(limit.unwrap_or(200).clamp(1, 1000)).unwrap_or(200);
    let thread_id = conversation_thread_id(pool, conversation_id).await?;
    let cutover_seq = dm_cutover_info(pool, conversation_id, &thread_id).await?;

    if let Some(before) = before_seq {
        let target_plus_one = limit.saturating_add(1);
        let mut combined = match cutover_seq {
            None => {
                if before <= 1 {
                    Vec::new()
                } else {
                    list_pre_cutover_dm_messages(
                        pool,
                        conversation_id,
                        None,
                        target_plus_one,
                        Some(before.saturating_sub(1)),
                    )
                    .await?
                }
            }
            Some(c_seq) => {
                let cursor_in_post = if let Some(bid) =
                    before_id.map(str::trim).filter(|s| !s.is_empty())
                {
                    sqlx::query_scalar::<_, i64>(
                        "SELECT EXISTS(SELECT 1 FROM collaboration_space_messages WHERE space_id = ? AND id = ?)",
                    )
                    .bind(&thread_id)
                    .bind(bid)
                    .fetch_one(pool)
                    .await
                    .map_err(db_err)?
                        != 0
                } else {
                    sqlx::query_scalar::<_, i64>(
                        "SELECT EXISTS(SELECT 1 FROM collaboration_space_messages WHERE space_id = ? AND seq = ?)",
                    )
                    .bind(&thread_id)
                    .bind(before)
                    .fetch_one(pool)
                    .await
                    .map_err(db_err)?
                        != 0
                };
                if cursor_in_post {
                    let post = dm_space_messages_window_before(
                        pool,
                        &thread_id,
                        conversation_id,
                        Some(before),
                        target_plus_one,
                    )
                    .await?;
                    let mut pre = if post.len() >= target_plus_one || c_seq <= 0 {
                        Vec::new()
                    } else {
                        let pre_limit =
                            target_plus_one.saturating_sub(post.len()).saturating_add(2);
                        list_pre_cutover_dm_messages(
                            pool,
                            conversation_id,
                            None,
                            pre_limit,
                            Some(c_seq),
                        )
                        .await?
                    };
                    let post_keys: HashSet<(String, String)> = post
                        .iter()
                        .map(|m| (m.origin.clone(), normalize_dm_text(&m.text)))
                        .collect();
                    pre.retain(|m| {
                        !post_keys.contains(&(m.origin.clone(), normalize_dm_text(&m.text)))
                    });
                    pre.extend(post);
                    pre
                } else if before <= 1 || c_seq <= 0 {
                    Vec::new()
                } else {
                    list_pre_cutover_dm_messages(
                        pool,
                        conversation_id,
                        None,
                        target_plus_one,
                        Some(before.saturating_sub(1).min(c_seq)),
                    )
                    .await?
                }
            }
        };
        let has_more_before = combined.len() > limit;
        if has_more_before {
            let skip = combined.len().saturating_sub(limit);
            combined = combined.into_iter().skip(skip).collect();
        }
        let oldest_seq = combined.first().map(|m| m.seq);
        return Ok(DmMessageWindow {
            messages: combined,
            has_more_before,
            oldest_seq,
        });
    }

    let fetch_limit = if since_seq.is_none() {
        limit.saturating_add(1)
    } else {
        limit
    };

    let Some(cutover_seq) = cutover_seq else {
        let mut messages =
            list_pre_cutover_dm_messages(pool, conversation_id, since_seq, fetch_limit, None)
                .await?;
        let has_more_before = if since_seq.is_none() {
            let more = messages.len() > limit;
            if more {
                let skip = messages.len().saturating_sub(limit);
                messages = messages.into_iter().skip(skip).collect();
            }
            more
        } else {
            false
        };
        let oldest_seq = messages.first().map(|m| m.seq);
        return Ok(DmMessageWindow {
            messages,
            has_more_before,
            oldest_seq,
        });
    };

    let (mut pre, post) = match since_seq {
        Some(since) => {
            let mut pre = list_pre_cutover_dm_messages(
                pool,
                conversation_id,
                Some(since),
                limit,
                Some(cutover_seq),
            )
            .await?;
            let post = dm_space_messages_since(pool, &thread_id, conversation_id, since).await?;
            if pre.is_empty() && post.is_empty() && cutover_seq == 0 {
                pre = list_pre_cutover_dm_messages(pool, conversation_id, Some(since), limit, None)
                    .await?;
            }
            (pre, post)
        }
        None => {
            let post =
                dm_space_messages_tail(pool, &thread_id, conversation_id, fetch_limit).await?;
            let mut pre = if post.len() >= fetch_limit {
                Vec::new()
            } else {
                let pre_limit = fetch_limit
                    .saturating_sub(post.len())
                    .saturating_add(2)
                    .min(fetch_limit.saturating_add(2));
                list_pre_cutover_dm_messages(
                    pool,
                    conversation_id,
                    None,
                    pre_limit,
                    Some(cutover_seq),
                )
                .await?
            };
            if pre.is_empty() && post.is_empty() && cutover_seq == 0 {
                pre = list_pre_cutover_dm_messages(pool, conversation_id, None, fetch_limit, None)
                    .await?;
            }
            (pre, post)
        }
    };
    let post_keys: HashSet<(String, String)> = post
        .iter()
        .map(|message| (message.origin.clone(), normalize_dm_text(&message.text)))
        .collect();
    pre.retain(|message| {
        !post_keys.contains(&(message.origin.clone(), normalize_dm_text(&message.text)))
    });
    pre.extend(post);
    let persisted_overflow = since_seq.is_none() && pre.len() > limit;
    if let Some(draft) = dm_streaming_draft(pool, conversation_id, &thread_id, cutover_seq).await? {
        let draft_key = (draft.origin.clone(), normalize_dm_text(&draft.text));
        if !pre
            .iter()
            .any(|message| (message.origin.clone(), normalize_dm_text(&message.text)) == draft_key)
        {
            pre.push(draft);
        }
    }
    match since_seq {
        Some(_) => {
            pre.truncate(limit);
            let oldest_seq = pre.first().map(|m| m.seq);
            Ok(DmMessageWindow {
                messages: pre,
                has_more_before: false,
                oldest_seq,
            })
        }
        None => {
            let skip = pre.len().saturating_sub(limit);
            let messages: Vec<DmMessage> = pre.into_iter().skip(skip).collect();
            let oldest_seq = messages
                .iter()
                .find(|m| m.streaming != Some(true))
                .or_else(|| messages.first())
                .map(|m| m.seq);
            Ok(DmMessageWindow {
                messages,
                has_more_before: persisted_overflow || skip > 0,
                oldest_seq,
            })
        }
    }
}

/// Assemble the last visible DM message by locating the latest user-turn
/// boundary and reading only the trailing turn's events.
pub(super) async fn dm_last_message(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<Option<SidebarLastMessage>, CollaborationError> {
    let thread_id = conversation_thread_id(pool, conversation_id).await?;
    if dm_cutover_info(pool, conversation_id, &thread_id)
        .await?
        .is_some()
    {
        let post = dm_space_messages_tail(pool, &thread_id, conversation_id, 1).await?;
        if let Some(last) = last_previewable_dm(post) {
            return Ok(Some(sidebar_last_from_dm(last)));
        }
    }

    let user_sql = format!(
        r#"SELECT sequence, normalized_json, CAST(created_at AS TEXT)
           FROM conversation_events
           WHERE conversation_id = ?
             AND event_kind IN ({DM_USER_EVENT_KINDS})
           ORDER BY sequence DESC
           LIMIT 32"#
    );
    let user_rows = sqlx::query_as::<_, (i64, String, String)>(&user_sql)
        .bind(conversation_id)
        .fetch_all(pool)
        .await
        .map_err(db_err)?;
    let latest_user_seq = user_rows.first().map(|row| row.0).unwrap_or(0);

    let delta_rows = sqlx::query_as::<_, (i64, String, String)>(
        r#"SELECT sequence, normalized_json, CAST(created_at AS TEXT)
           FROM conversation_events
           WHERE conversation_id = ? AND sequence > ?
             AND event_kind = 'assistant_text_delta'
           ORDER BY sequence ASC"#,
    )
    .bind(conversation_id)
    .bind(latest_user_seq)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    if !delta_rows.is_empty()
        && let Some(message) =
            last_previewable_dm(grouped_dm_rows(pool, conversation_id, delta_rows).await?)
    {
        return Ok(Some(sidebar_last_from_dm(message)));
    }
    if user_rows.is_empty() {
        return Ok(None);
    }

    let max_delta_seq = sqlx::query_scalar::<_, Option<i64>>(
        r#"SELECT MAX(sequence)
           FROM conversation_events
           WHERE conversation_id = ? AND event_kind = 'assistant_text_delta'"#,
    )
    .bind(conversation_id)
    .fetch_one(pool)
    .await
    .map_err(db_err)?
    .unwrap_or(0);

    let trailing_user_rows: Vec<(i64, String, String)> = user_rows
        .iter()
        .filter(|row| row.0 > max_delta_seq)
        .cloned()
        .rev()
        .collect();
    if !trailing_user_rows.is_empty()
        && let Some(message) =
            last_previewable_dm(grouped_dm_rows(pool, conversation_id, trailing_user_rows).await?)
    {
        return Ok(Some(sidebar_last_from_dm(message)));
    }

    if max_delta_seq > 0 {
        let prev_user_seq = user_rows
            .iter()
            .map(|row| row.0)
            .find(|&seq| seq < max_delta_seq)
            .unwrap_or(0);
        let prev_deltas = sqlx::query_as::<_, (i64, String, String)>(
            r#"SELECT sequence, normalized_json, CAST(created_at AS TEXT)
               FROM conversation_events
               WHERE conversation_id = ? AND sequence > ? AND sequence <= ?
                 AND event_kind = 'assistant_text_delta'
               ORDER BY sequence ASC"#,
        )
        .bind(conversation_id)
        .bind(prev_user_seq)
        .bind(max_delta_seq)
        .fetch_all(pool)
        .await
        .map_err(db_err)?;
        if let Some(message) =
            last_previewable_dm(grouped_dm_rows(pool, conversation_id, prev_deltas).await?)
        {
            return Ok(Some(sidebar_last_from_dm(message)));
        }
    }

    Ok(
        last_previewable_dm(list_dm_messages(pool, conversation_id, None, Some(20)).await?)
            .map(sidebar_last_from_dm),
    )
}
