use super::*;
use crate::collaboration::{
    PostToSpace, post_to_space,
    test_support::{create_session, setup_pool, space_of},
};

#[test]
fn missed_context_localizes_folding_and_truncation() {
    let long = "x".repeat(MISSED_CONTEXT_MESSAGE_CHARS + 1);
    let lines = (1..=MISSED_CONTEXT_VERBATIM + 1)
        .map(|seq| (seq as i64, "Ada".to_owned(), long.clone()))
        .collect::<Vec<_>>();
    let en = format_missed_group_block(UiLocale::En, "History", &lines).unwrap();
    assert!(en.contains("Earlier messages from Ada (1 folded"));
    assert!(en.contains("… (call read_space_messages for the full message)"));
    assert!(!en.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c)));
    let zh = format_missed_group_block(UiLocale::ZhCn, "History", &lines).unwrap();
    assert!(zh.contains("[#1–#1] 更早 1 条来自 Ada（已折叠；完整内容请调用 read_space_messages）"));
    assert!(zh.contains("…（完整内容请调用 read_space_messages）"));
}

#[tokio::test]
async fn split_missed_group_context_pins_root_task_verbatim_past_15_messages_and_preserves_over_1500_chars()
 {
    let pool = setup_pool().await;
    let ws = Uuid::new_v4();
    let master = Uuid::new_v4();
    let peer = Uuid::new_v4();
    let child = Uuid::new_v4();
    create_session(&pool, master, ws, Some("Master")).await;
    create_session(&pool, peer, ws, Some("Peer")).await;
    create_session(&pool, child, ws, Some("Child")).await;

    let space_id = space_of(&pool, master).await;
    for (cid, name) in [(peer, "Peer"), (child, "Child")] {
        crate::collaboration::add_space_member(&pool, master, &space_id, cid, name, Uuid::new_v4())
            .await
            .expect("add member");
    }

    // 1. Root task message (#1) with > 1500 chars (2200+ chars) and a unique tail marker.
    let body_filler = "任务需求背景与验收标准说明。".repeat(160);
    let root_spec = format!("ROOT_SPEC_HEADER_81 {body_filler} END_OF_ROOT_SPEC_TOKEN_81");
    assert!(
        root_spec.chars().count() > MISSED_CONTEXT_MESSAGE_CHARS,
        "root spec must exceed 1500 chars"
    );
    assert!(
        root_spec.chars().count() < PINNED_ROOT_CONTEXT_CHARS,
        "root spec should fit inside pinned cap"
    );

    let root_post = post_to_space(
        &pool,
        PostToSpace {
            caller_id: Some(master),
            space_id: space_id.clone(),
            content: root_spec,
            summary: None,
            to: vec!["Peer".to_string()],
            in_reply_to: None,
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .expect("post root task");

    // 2. Intervene with 18 messages (> MISSED_CONTEXT_VERBATIM = 15) from Peer/Master.
    for i in 1..=18 {
        let sender = if i % 2 == 0 { master } else { peer };
        post_to_space(
            &pool,
            PostToSpace {
                caller_id: Some(sender),
                space_id: space_id.clone(),
                content: format!("Intervening chatter round {i}"),
                summary: None,
                to: Vec::new(),
                in_reply_to: Some(root_post.message_id.clone()),
                operation_id: Uuid::new_v4(),
            },
        )
        .await
        .expect("post intervening message");
    }

    // 3. Final @Child mention replying to the root task (#20).
    let trigger_post = post_to_space(
        &pool,
        PostToSpace {
            caller_id: Some(master),
            space_id: space_id.clone(),
            content: "@Child please implement the plan now".to_string(),
            summary: None,
            to: vec!["Child".to_string()],
            in_reply_to: Some(root_post.message_id.clone()),
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .expect("post trigger mention");

    let (pre, post) = split_missed_group_context(
        utils::ui_locale::UiLocale::ZhCn,
        &pool,
        &space_id,
        child,
        0,
        trigger_post.seq,
    )
    .await
    .expect("split missed context");
    assert!(post.is_none());
    let pre = pre.expect("expected pre-trigger missed context");

    // Root task (#1) must be pinned verbatim at the top, not folded or truncated at 1500 chars.
    let first_content_line = pre.lines().nth(1).expect("first line after header");
    assert!(
        first_content_line.starts_with(&format!("[#{}]", root_post.seq)),
        "root task must be pinned at top of missed context, got: {first_content_line}"
    );
    assert!(
        pre.contains("ROOT_SPEC_HEADER_81") && pre.contains("END_OF_ROOT_SPEC_TOKEN_81"),
        "pinned root task must preserve >1500 chars verbatim"
    );
    assert_eq!(
        pre.matches("ROOT_SPEC_HEADER_81").count(),
        1,
        "pinned root task must not be duplicated"
    );
    // Older intervening chatter should still be collapsed cleanly without folding #1.
    assert!(
        pre.contains("已折叠"),
        "older intervening messages beyond verbatim window should be folded: {pre}"
    );
    assert!(
        !pre.contains("root_id"),
        "rendered context must never leak internal root_id field"
    );
}

#[tokio::test]
async fn deliver_pending_heals_soft_deleted_and_archived_group_seats_before_not_found() {
    let pool = setup_pool().await;
    let ws = Uuid::new_v4();
    let leader = Uuid::new_v4();
    let worker = Uuid::new_v4();
    create_session(&pool, leader, ws, Some("Leader")).await;
    create_session(&pool, worker, ws, Some("Worker")).await;

    let space_id = space_of(&pool, leader).await;
    let added = crate::collaboration::add_space_member(
        &pool,
        leader,
        &space_id,
        worker,
        "Worker",
        Uuid::new_v4(),
    )
    .await
    .expect("add worker seat");
    let seat_cid = Uuid::parse_str(added.conversation_id.as_deref().unwrap()).unwrap();

    // 1. Soft-delete the worker's seat session row before posting a mention.
    sqlx::query("UPDATE sessions SET deleted_at = datetime('now') WHERE id = ?")
        .bind(seat_cid)
        .execute(&pool)
        .await
        .expect("soft-delete worker seat");

    let post1 = post_to_space(
        &pool,
        PostToSpace {
            caller_id: Some(leader),
            space_id: space_id.clone(),
            content: "@Worker please handle task 1".to_string(),
            summary: None,
            to: vec!["Worker".to_string()],
            in_reply_to: None,
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .expect("post after soft-delete");

    let receipt1 = post1
        .receipts
        .iter()
        .find(|r| r.nickname == "Worker")
        .expect("worker receipt 1");
    assert_ne!(
        receipt1.delivered, "failed",
        "soft-deleted seat should self-heal instead of failing with not_found: {receipt1:?}"
    );
    assert_eq!(receipt1.error_code, None);
    assert_ne!(receipt1.conversation_id, seat_cid);
    let healed_cid_1 = receipt1.conversation_id;

    // 2. Archive the healed seat session row and post again -> heals again!
    sqlx::query("UPDATE sessions SET status = 'archived' WHERE id = ?")
        .bind(healed_cid_1)
        .execute(&pool)
        .await
        .expect("archive healed seat");

    let post2 = post_to_space(
        &pool,
        PostToSpace {
            caller_id: Some(leader),
            space_id: space_id.clone(),
            content: "@Worker please handle task 2".to_string(),
            summary: None,
            to: vec!["Worker".to_string()],
            in_reply_to: None,
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .expect("post after archive");

    let receipt2 = post2
        .receipts
        .iter()
        .find(|r| r.nickname == "Worker")
        .expect("worker receipt 2");
    assert_ne!(
        receipt2.delivered, "failed",
        "archived seat should self-heal instead of failing with not_found: {receipt2:?}"
    );
    assert_eq!(receipt2.error_code, None);
    assert_ne!(receipt2.conversation_id, healed_cid_1);
}

#[tokio::test]
async fn deliver_pending_chain_limit_and_dispatch_respect_check_and_foreign_key_constraints() {
    use std::str::FromStr;

    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("connect memory db");
    sqlx::migrate!("../db/migrations")
        .run(&pool)
        .await
        .expect("run migrations");
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&pool)
        .await
        .expect("enable foreign keys");
    sqlx::query("PRAGMA ignore_check_constraints = OFF")
        .execute(&pool)
        .await
        .expect("enforce check constraints");

    let fk_on: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(&pool)
        .await
        .expect("query foreign_keys pragma");
    assert_eq!(fk_on, 1, "PRAGMA foreign_keys must be ON");

    // Seed project -> task -> workspace so sessions satisfy foreign keys with FK=ON.
    let project_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let ws = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO projects (id, name, created_at, updated_at) \
         VALUES (?, 'CollabTest', datetime('now'), datetime('now'))",
    )
    .bind(project_id)
    .execute(&pool)
    .await
    .expect("insert project");
    sqlx::query(
        "INSERT INTO tasks (id, project_id, title, status, created_at, updated_at) \
         VALUES (?, ?, 'Task', 'todo', datetime('now'), datetime('now'))",
    )
    .bind(task_id)
    .bind(project_id)
    .execute(&pool)
    .await
    .expect("insert task");
    sqlx::query(
        "INSERT INTO workspaces (id, task_id, project_id, branch, created_at, updated_at, archived, pinned) \
         VALUES (?, ?, ?, 'main', datetime('now'), datetime('now'), 0, 0)",
    )
    .bind(ws)
    .bind(task_id)
    .bind(project_id)
    .execute(&pool)
    .await
    .expect("insert workspace");

    let leader = Uuid::new_v4();
    let worker = Uuid::new_v4();
    create_session(&pool, leader, ws, Some("Leader")).await;
    create_session(&pool, worker, ws, Some("Worker")).await;

    let space_id = space_of(&pool, leader).await;
    let added = crate::collaboration::add_space_member(
        &pool,
        leader,
        &space_id,
        worker,
        "Worker",
        Uuid::new_v4(),
    )
    .await
    .expect("add worker seat");
    let worker_seat = Uuid::parse_str(added.conversation_id.as_deref().unwrap()).unwrap();

    // 1. Normal dispatch passes all CHECK and FK constraints.
    let normal_post = post_to_space(
        &pool,
        PostToSpace {
            caller_id: Some(leader),
            space_id: space_id.clone(),
            content: "@Worker normal hop".to_string(),
            summary: None,
            to: vec!["Worker".to_string()],
            in_reply_to: None,
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .expect("normal post_to_space under FK=ON and CHECK=ON");
    assert_eq!(normal_post.receipts.len(), 1);
    assert_eq!(normal_post.receipts[0].error_code, None);

    // 2. Chain-limit-exceeded dispatch (hop > MAX_ASSISTANT_HOPS_PER_ROOT)
    //    must succeed with PRAGMA ignore_check_constraints = OFF and PRAGMA foreign_keys = ON.
    let over_hop_msg_id = Uuid::new_v4().to_string();
    let over_hop_seq = normal_post.seq + 1;
    let over_hop_envelope = json!({
        "sender": "Leader",
        "conversation_id": leader.to_string(),
        "content": "@Worker hop limit exceeded",
        "to": ["Worker"],
    });
    sqlx::query(
        r#"INSERT INTO collaboration_space_messages
           (id, space_id, seq, envelope_json, created_at, origin, root_id, hop)
           VALUES (?, ?, ?, ?, ?, 'agent', ?, ?)"#,
    )
    .bind(&over_hop_msg_id)
    .bind(&space_id)
    .bind(over_hop_seq)
    .bind(over_hop_envelope.to_string())
    .bind(now_stamp())
    .bind(&normal_post.message_id)
    .bind(MAX_ASSISTANT_HOPS_PER_ROOT + 1)
    .execute(&pool)
    .await
    .expect("insert over-hop space message");

    sqlx::query(
        r#"INSERT INTO collaboration_space_deliveries
           (space_message_id, conversation_id, operation_id, input_id, status, receipt_state, wake_deferred_turn_key)
           VALUES (?, ?, ?, NULL, 'queued', 'queued', 'turn:stale')"#,
    )
    .bind(&over_hop_msg_id)
    .bind(worker_seat.to_string())
    .bind(Uuid::new_v4().to_string())
    .execute(&pool)
    .await
    .expect("insert over-hop pending delivery");

    let result = deliver_pending(
        &pool,
        &space_id,
        &over_hop_msg_id,
        &DeliveryContext::default(),
    )
    .await
    .expect("deliver_pending must succeed with CHECK and FK constraints enforced");
    assert_eq!(result.receipts.len(), 1);
    assert_eq!(result.receipts[0].conversation_id, worker_seat);
    assert_eq!(result.receipts[0].delivered, "skipped_chain_limit");
    assert_eq!(result.receipts[0].state, "cancelled");
    assert_eq!(result.receipts[0].input_id, None);
    assert_eq!(
        result.receipts[0].error_code.as_deref(),
        Some("chain_limit_exceeded")
    );

    let (stored_status, stored_receipt_state, stored_wake_key, stored_updated_at): (
        String,
        String,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        r#"SELECT status, receipt_state, wake_deferred_turn_key, receipt_updated_at
           FROM collaboration_space_deliveries
           WHERE space_message_id = ? AND conversation_id = ?"#,
    )
    .bind(&over_hop_msg_id)
    .bind(worker_seat.to_string())
    .fetch_one(&pool)
    .await
    .expect("read stored delivery row");
    assert_eq!(stored_status, "queued");
    assert_eq!(stored_receipt_state, "cancelled");
    assert_eq!(stored_wake_key, None);
    assert!(stored_updated_at.is_some());

    let listed = crate::collaboration::list_message_receipts(&pool, &over_hop_msg_id)
        .await
        .expect("list_message_receipts");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, "cancelled");

    // Re-running deliver_pending is idempotent and preserves receipt semantics.
    let replay = deliver_pending(
        &pool,
        &space_id,
        &over_hop_msg_id,
        &DeliveryContext::default(),
    )
    .await
    .expect("idempotent replay of cancelled chain-limit delivery");
    assert_eq!(replay.receipts.len(), 1);
    assert_eq!(replay.receipts[0].delivered, "skipped_chain_limit");
    assert_eq!(replay.receipts[0].state, "cancelled");
    assert_eq!(
        replay.receipts[0].error_code.as_deref(),
        Some("chain_limit_exceeded")
    );

    // redeliver_deferred must not re-pick cancelled chain-limit deliveries.
    let retried = redeliver_deferred(&pool, &DeliveryContext::default())
        .await
        .expect("redeliver_deferred");
    assert_eq!(retried, 0);

    // Prove CHECK and FK enforcement stayed active throughout (never toggled off).
    let fk_after: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(&pool)
        .await
        .expect("query foreign_keys after dispatch");
    assert_eq!(fk_after, 1, "PRAGMA foreign_keys must remain ON");

    let invalid_status_err = sqlx::query(
        r#"UPDATE collaboration_space_deliveries
           SET status = 'skipped_chain_limit'
           WHERE space_message_id = ? AND conversation_id = ?"#,
    )
    .bind(&over_hop_msg_id)
    .bind(worker_seat.to_string())
    .execute(&pool)
    .await
    .expect_err("CHECK constraint must actively reject invalid delivery status");
    assert!(
        invalid_status_err
            .to_string()
            .contains("CHECK constraint failed"),
        "expected CHECK constraint error, got: {invalid_status_err}"
    );
}
