use super::*;

/// Retry deliveries that were deferred (wake cap or write serialization):
/// queued rows with no input yet. Returns how many messages were retried.
pub async fn redeliver_deferred(
    pool: &SqlitePool,
    delivery: &DeliveryContext,
) -> Result<usize, CollaborationError> {
    // A round splice can rebind an input-less delivery to a different message.
    // Snapshot only the IDs so this pass never follows rekeys or new arrivals.
    let pending = sqlx::query_as::<_, (String, String)>(
        r#"SELECT DISTINCT m.space_id, d.space_message_id
           FROM collaboration_space_deliveries d
           JOIN collaboration_space_messages m ON m.id = d.space_message_id
           WHERE d.status = 'queued' AND d.input_id IS NULL
             AND d.receipt_state = 'queued'
             AND (d.round_id IS NULL
                  OR d.round_ordinal <= (SELECT current_ordinal FROM collaboration_rounds r
                                         WHERE r.id = d.round_id AND r.state IN ('open','closing'))
                  OR EXISTS (SELECT 1 FROM collaboration_rounds r
                             WHERE r.id = d.round_id AND r.state = 'closed'))
           ORDER BY d.space_message_id"#,
    )
    .fetch_all(pool)
    .await
    .map_err(db)?;
    let mut retried = pending.len();
    for (space_id, message_id) in pending {
        if let Err(error) = deliver_pending(pool, &space_id, &message_id, delivery).await {
            tracing::warn!(%error, %message_id, "deferred space delivery retry failed");
        }
    }

    // Splices leave input-bound rows on their original message.
    const PAGE_SIZE: i64 = 100;
    let mut cursor = (String::new(), String::new());
    loop {
        let queued_with_input = sqlx::query_as::<_, (String, String, Option<String>)>(
            r#"SELECT d.space_message_id, d.conversation_id, ci.status
           FROM collaboration_space_deliveries d
           LEFT JOIN conversation_inputs ci
             ON lower(hex(ci.id)) = replace(lower(d.input_id), '-', '')
           WHERE d.receipt_state = 'queued'
             AND d.input_id IS NOT NULL
             AND TRIM(d.input_id) != ''
             AND (d.space_message_id, d.conversation_id) > (?, ?)
           ORDER BY d.space_message_id, d.conversation_id LIMIT ?"#,
        )
        .bind(&cursor.0)
        .bind(&cursor.1)
        .bind(PAGE_SIZE)
        .fetch_all(pool)
        .await
        .map_err(db)?;

        retried += retry_queued_inputs(pool, delivery, &queued_with_input).await;
        if queued_with_input.len() < PAGE_SIZE as usize {
            break;
        }
        if let Some((message, conversation, _)) = queued_with_input.last() {
            cursor = (message.clone(), conversation.clone());
        }
    }
    Ok(retried)
}

async fn retry_queued_inputs(
    pool: &SqlitePool,
    delivery: &DeliveryContext,
    queued_with_input: &[(String, String, Option<String>)],
) -> usize {
    let mut retried = 0;
    for (space_message_id, cid_raw, ci_status) in queued_with_input {
        let Ok(conversation_id) = Uuid::parse_str(cid_raw) else {
            continue;
        };
        let mut dispatched = ci_status.as_deref() == Some("dispatched");
        if !dispatched
            && ci_status.as_deref() == Some("queued")
            && let Some(dispatcher) = &delivery.dispatcher
        {
            match dispatcher.start_if_idle(conversation_id).await {
                Ok(Some(_)) => {
                    dispatched = true;
                }
                Ok(None) => {
                    let current_status: Option<String> = sqlx::query_scalar(
                        r#"SELECT ci.status
                           FROM collaboration_space_deliveries d
                           JOIN conversation_inputs ci
                             ON lower(hex(ci.id)) = replace(lower(d.input_id), '-', '')
                           WHERE d.space_message_id = ? AND d.conversation_id = ?
                           LIMIT 1"#,
                    )
                    .bind(space_message_id)
                    .bind(cid_raw)
                    .fetch_optional(pool)
                    .await
                    .ok()
                    .flatten();
                    if current_status.as_deref() == Some("dispatched") {
                        dispatched = true;
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        %conversation_id,
                        %space_message_id,
                        "deferred queued input start_if_idle failed"
                    );
                }
            }
        }
        if dispatched {
            let now = now_stamp();
            let _ = sqlx::query(
                r#"UPDATE collaboration_space_deliveries
                   SET status = 'dispatched',
                       receipt_state = 'processing',
                       receipt_updated_at = ?
                   WHERE space_message_id = ?
                     AND conversation_id = ?
                     AND receipt_state = 'queued'"#,
            )
            .bind(&now)
            .bind(space_message_id)
            .bind(cid_raw)
            .execute(pool)
            .await;
            retried += 1;
        }
    }
    retried
}

#[tokio::test]
async fn retry_delivers_past_one_page_without_chasing_a_mid_pass_rekey() {
    use crate::collaboration::test_support::*;

    let pool = setup_pool().await;
    // Split the backlog across members to stay below the per-conversation hourly cap.
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    create_session(&pool, a, workspace, Some("A")).await;
    create_session(&pool, b, workspace, Some("B")).await;
    let space = space_of(&pool, a).await;
    add_space_member(&pool, a, &space, b, "B", Uuid::new_v4())
        .await
        .unwrap();
    sqlx::query(
        r#"WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i < 103)
           INSERT INTO collaboration_space_messages (id, space_id, seq, envelope_json, created_at)
           SELECT printf('m%03d', i), ?1, i + (SELECT COALESCE(MAX(seq), 0) FROM collaboration_space_messages WHERE space_id = ?1),
                  json_object('id', printf('m%03d', i), 'sender', 'User', 'content', printf('task %03d', i)),
                  datetime('now') FROM n"#,
    )
    .bind(&space)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO collaboration_space_deliveries (space_message_id, conversation_id, operation_id, status)
           SELECT id, CASE WHEN id <= 'm051' THEN ? ELSE ? END,
                  printf('00000000-0000-0000-0000-%012d', substr(id, 2)), 'queued'
           FROM collaboration_space_messages WHERE space_id = ? AND id BETWEEN 'm001' AND 'm102'"#,
    )
    .bind(a.to_string())
    .bind(b.to_string())
    .bind(&space)
    .execute(&pool)
    .await
    .unwrap();

    // Rebind a waiting delivery exactly when the first input lands. Unlike a
    // real splice, this trigger leaves dispatch of the new message to a retry.
    sqlx::query(
        r#"CREATE TRIGGER splice_during_retry AFTER UPDATE OF input_id ON collaboration_space_deliveries
           WHEN NEW.space_message_id = 'm001' AND NEW.input_id IS NOT NULL
           BEGIN
             UPDATE collaboration_space_deliveries
             SET space_message_id = 'm103', operation_id = '00000000-0000-0000-0000-000000000103'
             WHERE space_message_id = 'm101' AND input_id IS NULL;
           END"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let delivery = DeliveryContext::default();
    redeliver_deferred(&pool, &delivery).await.unwrap();
    assert_eq!(inputs_of(&pool, a).await.len(), 51);
    let inputs = inputs_of(&pool, b).await;
    assert_eq!(inputs.len(), 50);
    assert!(inputs.last().unwrap().contains("task 102"));
    redeliver_deferred(&pool, &delivery).await.unwrap();
    let inputs = inputs_of(&pool, b).await;
    assert_eq!(inputs.len(), 51);
    assert!(inputs.last().unwrap().contains("task 103"));
}
