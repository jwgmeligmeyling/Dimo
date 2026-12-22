use super::*;
use crate::collaboration::test_support::*;

#[test]
fn unresolved_nickname_error_names_the_mention() {
    assert_eq!(
        nickname_not_found_message("小A"),
        "nickname '小A' was not found in this collaboration space"
    );
    assert_eq!(
        nickname_not_found_message("a'b\nc"),
        "nickname 'abc' was not found in this collaboration space"
    );
    assert_eq!(
        nickname_not_found_message("  "),
        "nickname was not found in this collaboration space"
    );
}

#[tokio::test]
async fn wake_preview_counts_members_for_a_draft_without_mentions() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let c = Uuid::new_v4();
    create_session(&pool, a, workspace, Some("小A")).await;
    create_session(&pool, b, workspace, Some("小B")).await;
    create_session(&pool, c, workspace, Some("小C")).await;
    let space = space_of(&pool, a).await;
    add_space_member(&pool, a, &space, b, "小B", Uuid::new_v4())
        .await
        .unwrap();
    add_space_member(&pool, a, &space, c, "小C", Uuid::new_v4())
        .await
        .unwrap();
    let default_wake = preview_space_wake(&pool, &space, None, "大家看看", &[])
        .await
        .unwrap();
    assert!(!default_wake.broadcast);
    assert_eq!(default_wake.will_wake, 1);
    let mentioned = preview_space_wake(&pool, &space, None, "@小B 看看", &[])
        .await
        .unwrap();
    assert!(!mentioned.broadcast);
    assert_eq!(mentioned.will_wake, 1);
    let from_agent = preview_space_wake(&pool, &space, Some(a), "@所有人 大家看看", &[])
        .await
        .unwrap();
    assert_eq!(from_agent.will_wake, 2);
    // Preview never delivers.
    assert!(inputs_of(&pool, b).await.is_empty());
}

#[tokio::test]
async fn explicit_space_seat_id_resolves_to_its_current_conversation() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let owner = Uuid::new_v4();
    let bot = Uuid::new_v4();
    create_session(&pool, owner, workspace, Some("Owner")).await;
    create_session(&pool, bot, workspace, Some("Writer")).await;
    let space = space_of(&pool, owner).await;
    let seat = add_space_member(&pool, owner, &space, bot, "Writer", Uuid::new_v4())
        .await
        .unwrap();
    let expected = Uuid::parse_str(seat.conversation_id.as_deref().unwrap()).unwrap();
    let targets = resolve_seat_targets(&pool, &space, None, &[seat.member_id], "check in")
        .await
        .unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].conversation_id, Some(expected));
    assert_eq!(targets[0].nickname, "Writer");
}

#[tokio::test]
async fn dest_group_in_to_wakes_members_mentioned_in_body() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let c = Uuid::new_v4();
    create_session(&pool, a, workspace, Some("小A")).await;
    create_session(&pool, b, workspace, Some("小B")).await;
    create_session(&pool, c, workspace, Some("小C")).await;
    let origin = space_of(&pool, a).await;
    let dest = create_collaboration_space(&pool, a, "二群", Uuid::new_v4())
        .await
        .unwrap()
        .space_id;
    let b_seat = add_space_member(&pool, a, &dest, b, "小B", Uuid::new_v4())
        .await
        .unwrap();
    let c_seat = add_space_member(&pool, a, &dest, c, "小C", Uuid::new_v4())
        .await
        .unwrap();
    set_space_lead(&pool, &dest, Some(&c_seat.member_id))
        .await
        .unwrap();
    let b_dest = Uuid::parse_str(b_seat.conversation_id.as_deref().unwrap()).unwrap();
    let c_dest = Uuid::parse_str(c_seat.conversation_id.as_deref().unwrap()).unwrap();

    let mentioned = resolve_seat_targets(
        &pool,
        &origin,
        Some(a),
        &["二群".to_string()],
        "@小B 请看登录",
    )
    .await
    .unwrap();
    let woken: Vec<Uuid> = mentioned.iter().filter_map(|t| t.conversation_id).collect();
    assert_eq!(woken, vec![b_dest]);
    assert!(
        mentioned
            .iter()
            .all(|t| t.dest_thread_id.as_deref() == Some(dest.as_str()))
    );

    let silent = resolve_seat_targets(&pool, &origin, Some(a), &["二群".to_string()], "进度同步")
        .await
        .unwrap();
    assert!(silent.iter().all(|t| t.conversation_id.is_none()));
    assert!(
        silent
            .iter()
            .any(|t| t.dest_thread_id.as_deref() == Some(dest.as_str()))
    );

    let broadcast = resolve_seat_targets(
        &pool,
        &origin,
        Some(a),
        &["二群".to_string()],
        "@所有人 请看",
    )
    .await
    .unwrap();
    let woken_all: Vec<Uuid> = broadcast.iter().filter_map(|t| t.conversation_id).collect();
    assert!(woken_all.contains(&b_dest), "{woken_all:?}");
    assert!(woken_all.contains(&c_dest), "{woken_all:?}");
    assert!(!woken_all.contains(&a), "{woken_all:?}");
    assert_eq!(woken_all.len(), 2);
}

#[tokio::test]
async fn idle_sessions_sleep_and_wakes_are_capped_per_turn() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    create_session(&pool, a, workspace, Some("小A")).await;
    let space = space_of(&pool, a).await;
    let mut others = Vec::new();
    for name in ["小B", "小C", "小D", "小E", "小F"] {
        let id = Uuid::new_v4();
        create_session(&pool, id, workspace, Some(name)).await;
        add_space_member(&pool, a, &space, id, name, Uuid::new_v4())
            .await
            .unwrap();
        others.push(id);
    }
    // Busy sessions never sleep.
    mark_running(&pool, others[3]).await;
    sqlx::query("UPDATE collaboration_thread_members SET last_active_at = '2000-01-01T00:00:00Z'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        sleep_idle_sessions(&pool, 0).await.unwrap(),
        0,
        "0 disables"
    );
    let slept = sleep_idle_sessions(&pool, 30).await.unwrap();
    assert_eq!(slept, 5, "a + four idle members");
    assert!(session_is_asleep(&pool, others[0]).await.unwrap());
    assert!(!session_is_asleep(&pool, others[3]).await.unwrap());
    let preview = preview_space_wake(&pool, &space, None, "大家", &[])
        .await
        .unwrap();
    assert_eq!(preview.will_wake, 1);
    assert_eq!(preview.asleep, 1);

    // One agent broadcast is one turn: only DEFAULT_WAKE_CAP_PER_TURN (3)
    // sleeping sessions wake; the rest are deferred.
    let posted = post_as(&pool, Some(a), &space, "@所有人 大家醒醒", &[]).await;
    let woken = posted
        .receipts
        .iter()
        .filter(|r| r.error_code.is_none() && r.conversation_id != others[3])
        .count();
    let deferred: Vec<_> = posted
        .receipts
        .iter()
        .filter(|r| r.error_code.as_deref() == Some("wake_limit_exceeded"))
        .collect();
    assert_eq!(woken, 3);
    assert_eq!(deferred.len(), 1);
    assert_eq!(deferred[0].delivered, "deferred");
    assert!(
        inputs_of(&pool, deferred[0].conversation_id)
            .await
            .is_empty()
    );
    // The awake (busy) member was delivered without using the cap.
    assert_eq!(inputs_of(&pool, others[3]).await.len(), 1);
    // Woken sessions are awake again (a stayed asleep as sender + 1 deferred sleeper = 2).
    let still_asleep: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM collaboration_thread_members WHERE asleep_since IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(still_asleep, 2);
    // A new message is a new turn and may wake the deferred member.
    let next = post_as(&pool, Some(a), &space, "@所有人 再叫一次", &[]).await;
    assert!(next.receipts.iter().all(|r| r.error_code.is_none()));
}

#[tokio::test]
async fn over_cap_wakes_show_limit_reached_and_deliver_after_the_turn_ends() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    create_session(&pool, a, workspace, Some("小A")).await;
    let space = space_of(&pool, a).await;
    let mut others = Vec::new();
    for name in ["小B", "小C", "小D", "小E"] {
        let id = Uuid::new_v4();
        create_session(&pool, id, workspace, Some(name)).await;
        add_space_member(&pool, a, &space, id, name, Uuid::new_v4())
            .await
            .unwrap();
        others.push(id);
    }
    sqlx::query("UPDATE collaboration_thread_members SET last_active_at = '2000-01-01T00:00:00Z'")
        .execute(&pool)
        .await
        .unwrap();
    sleep_idle_sessions(&pool, 30).await.unwrap();
    // 小A posts mid-turn: one turn may wake at most 3 sleepers.
    mark_running(&pool, a).await;
    let posted = post_as(&pool, Some(a), &space, "@所有人 大家醒醒", &[]).await;
    let held: Vec<_> = posted
        .receipts
        .iter()
        .filter(|r| r.error_code.as_deref() == Some("wake_limit_exceeded"))
        .collect();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].state, WAKE_LIMIT_REACHED);
    let held = held[0].conversation_id;
    let held_turns: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM collaboration_turns
           WHERE space_message_id = ? AND conversation_id = ?"#,
    )
    .bind(&posted.message_id)
    .bind(held.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(held_turns, 0, "held deliveries must not open a turn");
    let receipt_of = |receipts: Vec<MessageReceipt>| {
        receipts
            .into_iter()
            .find(|r| r.conversation_id == held.to_string())
            .unwrap()
    };
    let visible = receipt_of(
        list_message_receipts(&pool, &posted.message_id)
            .await
            .unwrap(),
    );
    assert_eq!(
        visible.state, "limit_reached",
        "visible, not silently queued"
    );
    assert!(visible.updated_at.is_some());

    // While the originating turn runs the sweep keeps holding it.
    redeliver_deferred(&pool, &DeliveryContext::default())
        .await
        .unwrap();
    assert!(inputs_of(&pool, held).await.is_empty());
    assert_eq!(
        receipt_of(
            list_message_receipts(&pool, &posted.message_id)
                .await
                .unwrap()
        )
        .state,
        "limit_reached"
    );

    // Exercise only the interval between periodic sweeps. The notification
    // must survive even when the turn ends before the worker starts waiting.
    let retry = register_delivery_sweep(&pool);
    let delivery = DeliveryContext::default();
    sqlx::query("UPDATE sessions SET active_turn_id = NULL WHERE id = ?")
        .bind(a)
        .execute(&pool)
        .await
        .unwrap();
    retry_after_turn(&pool, &delivery).await.unwrap();
    assert!(inputs_of(&pool, held).await.is_empty());
    retry_signaled(&pool, &retry).await;
    assert_eq!(inputs_of(&pool, held).await.len(), 1);
    let after = receipt_of(
        list_message_receipts(&pool, &posted.message_id)
            .await
            .unwrap(),
    );
    assert_ne!(after.state, "limit_reached");
    assert_eq!(
        after.state, "queued",
        "now an ordinary queued input for its next turn"
    );
}

#[test]
fn clean_space_display_text_only_strips_leading_mentions() {
    let nicknames = vec!["架构师".to_string(), "前端专家".to_string()];
    assert_eq!(
        clean_space_display_text("@架构师 @前端专家 请确认接口", &nicknames),
        "请确认接口"
    );
    assert_eq!(
        clean_space_display_text("@前端专家 我已经和 @架构师 确认过了", &nicknames),
        "我已经和 @架构师 确认过了"
    );
    assert_eq!(
        clean_space_display_text("我已经和 @架构师 确认过了，请 @前端专家 跟进", &nicknames),
        "我已经和 @架构师 确认过了，请 @前端专家 跟进"
    );
}

#[tokio::test]
async fn user_message_wake_cap_holds_until_woken_turns_finish() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    create_session(&pool, a, workspace, Some("小A")).await;
    let space = space_of(&pool, a).await;
    let mut all_members = vec![a];
    for name in ["小B", "小C", "小D", "小E"] {
        let id = Uuid::new_v4();
        create_session(&pool, id, workspace, Some(name)).await;
        add_space_member(&pool, a, &space, id, name, Uuid::new_v4())
            .await
            .unwrap();
        all_members.push(id);
    }
    sqlx::query("UPDATE collaboration_thread_members SET last_active_at = '2000-01-01T00:00:00Z'")
        .execute(&pool)
        .await
        .unwrap();
    sleep_idle_sessions(&pool, 30).await.unwrap();

    // Agent without active_turn_id posts a broadcast message -> wake_turn_key is "message:<message_id>"
    let posted = post_as(&pool, Some(a), &space, "@所有人 请大家汇报进展", &[]).await;
    let delivered_convs: Vec<Uuid> = posted
        .receipts
        .iter()
        .filter(|r| r.error_code.is_none())
        .map(|r| r.conversation_id)
        .collect();
    let held_convs: Vec<Uuid> = posted
        .receipts
        .iter()
        .filter(|r| r.error_code.as_deref() == Some("wake_limit_exceeded"))
        .map(|r| r.conversation_id)
        .collect();
    assert_eq!(delivered_convs.len(), 3);
    assert_eq!(held_convs.len(), 1);
    let held = held_convs[0];

    // Simulate one of the woken bots still running its turn
    mark_running(&pool, delivered_convs[0]).await;

    // Sweep must NOT release the held bot while a woken bot is still running
    redeliver_deferred(&pool, &DeliveryContext::default())
        .await
        .unwrap();
    assert!(
        inputs_of(&pool, held).await.is_empty(),
        "held bot must stay deferred while batch turn is still running"
    );

    // Once the woken bot's turn finishes, sweep releases the held bot
    sqlx::query("UPDATE conversation_turns SET status = 'completed' WHERE conversation_id = ?")
        .bind(delivered_convs[0])
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE sessions SET active_turn_id = NULL WHERE id = ?")
        .bind(delivered_convs[0])
        .execute(&pool)
        .await
        .unwrap();

    redeliver_deferred(&pool, &DeliveryContext::default())
        .await
        .unwrap();
    assert_eq!(inputs_of(&pool, held).await.len(), 1);
}

#[tokio::test]
async fn default_user_post_wakes_only_the_lead() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    create_session(&pool, a, workspace, Some("小A")).await;
    create_session(&pool, b, workspace, Some("小B")).await;
    create_session(&pool, c, workspace, Some("小C")).await;
    let space = space_of(&pool, a).await;
    let lead = add_space_member(&pool, a, &space, b, "小B", Uuid::new_v4())
        .await
        .unwrap();
    add_space_member(&pool, a, &space, c, "小C", Uuid::new_v4())
        .await
        .unwrap();
    set_space_lead(&pool, &space, Some(&lead.member_id))
        .await
        .unwrap();
    let posted = post_as(&pool, None, &space, "请推进鉴权", &[]).await;
    assert_eq!(posted.receipts.len(), 1);
    assert_eq!(posted.receipts[0].conversation_id, b);
    assert_eq!(input_count(&pool, a).await, 0);
    assert_eq!(input_count(&pool, c).await, 0);
    assert_eq!(input_count(&pool, b).await, 1);
}

#[tokio::test]
async fn default_user_post_wakes_last_mentioned_when_no_lead() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    create_session(&pool, a, workspace, Some("小A")).await;
    create_session(&pool, b, workspace, Some("小B")).await;
    create_session(&pool, c, workspace, Some("小C")).await;
    let space = space_of(&pool, a).await;
    add_space_member(&pool, a, &space, b, "小B", Uuid::new_v4())
        .await
        .unwrap();
    add_space_member(&pool, a, &space, c, "小C", Uuid::new_v4())
        .await
        .unwrap();
    post_as(&pool, None, &space, "@小C 先看接口", &[]).await;
    let posted = post_as(&pool, None, &space, "继续", &[]).await;
    assert_eq!(posted.receipts.len(), 1);
    assert_eq!(posted.receipts[0].conversation_id, c);
    assert_eq!(input_count(&pool, b).await, 0);
}

#[tokio::test]
async fn default_user_post_wakes_creator_then_first_member() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    create_session(&pool, a, workspace, Some("小A")).await;
    create_session(&pool, b, workspace, Some("小B")).await;
    create_session(&pool, c, workspace, Some("小C")).await;
    let space = space_of(&pool, a).await;
    add_space_member(&pool, a, &space, b, "小B", Uuid::new_v4())
        .await
        .unwrap();
    add_space_member(&pool, a, &space, c, "小C", Uuid::new_v4())
        .await
        .unwrap();
    let posted = post_as(&pool, None, &space, "开工", &[]).await;
    assert_eq!(posted.receipts.len(), 1);
    assert_eq!(posted.receipts[0].conversation_id, a);

    sqlx::query("INSERT INTO workspaces (id, task_id, branch) VALUES (?, ?, 'main')")
        .bind(workspace)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();
    let owned = create_workspace_space(&pool, workspace, "无群主群", Uuid::new_v4())
        .await
        .unwrap()
        .space_id;
    add_space_member(&pool, a, &owned, b, "小B", Uuid::new_v4())
        .await
        .unwrap();
    add_space_member(&pool, a, &owned, c, "小C", Uuid::new_v4())
        .await
        .unwrap();
    let first = post_as(&pool, None, &owned, "开工", &[]).await;
    assert_eq!(first.receipts.len(), 1);
    assert_eq!(first.receipts[0].nickname, "小B");
}

#[tokio::test]
async fn agent_post_without_mention_does_not_wake_assistants() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    create_session(&pool, a, workspace, Some("小A")).await;
    create_session(&pool, b, workspace, Some("小B")).await;
    let space = space_of(&pool, a).await;
    add_space_member(&pool, a, &space, b, "小B", Uuid::new_v4())
        .await
        .unwrap();
    let posted = post_as(&pool, Some(a), &space, "我这边好了", &[]).await;
    assert!(posted.receipts.is_empty());
    assert_eq!(input_count(&pool, b).await, 0);
}

#[tokio::test]
async fn explicit_multi_mention_still_wakes_each_named_assistant() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    create_session(&pool, a, workspace, Some("小A")).await;
    create_session(&pool, b, workspace, Some("小B")).await;
    create_session(&pool, c, workspace, Some("小C")).await;
    let space = space_of(&pool, a).await;
    add_space_member(&pool, a, &space, b, "小B", Uuid::new_v4())
        .await
        .unwrap();
    add_space_member(&pool, a, &space, c, "小C", Uuid::new_v4())
        .await
        .unwrap();
    let posted = post_as(&pool, None, &space, "@小B @小C 一起看", &[]).await;
    let ids: Vec<Uuid> = posted
        .receipts
        .iter()
        .map(|receipt| receipt.conversation_id)
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&b));
    assert!(ids.contains(&c));
}

#[tokio::test]
async fn ninth_assistant_hop_is_blocked_with_a_system_notice() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    create_session(&pool, a, workspace, Some("小A")).await;
    create_session(&pool, b, workspace, Some("小B")).await;
    let space = space_of(&pool, a).await;
    add_space_member(&pool, a, &space, b, "小B", Uuid::new_v4())
        .await
        .unwrap();

    post_as(&pool, None, &space, "@小A 请和小B对齐一下接口", &["小A"]).await;
    assert_eq!(input_count(&pool, a).await, 1);
    assert_eq!(input_count(&pool, b).await, 0);

    for step in 1..=MAX_ASSISTANT_HOPS_PER_ROOT {
        let (sender, target_nick) = if step % 2 == 1 {
            (a, "小B")
        } else {
            (b, "小A")
        };
        let posted = post_as(
            &pool,
            Some(sender),
            &space,
            &format!("@{target_nick} 第{step}轮确认"),
            &[target_nick],
        )
        .await;
        assert_eq!(posted.receipts.len(), 1, "hop {step} must still wake");
    }

    let b_inputs_before_over = input_count(&pool, b).await;
    let over_limit = post_as(&pool, Some(a), &space, "@小B 第9轮继续追问", &["小B"]).await;
    assert!(over_limit.receipts.is_empty());
    assert_eq!(input_count(&pool, b).await, b_inputs_before_over);
    let messages = list_space_messages(&pool, &space, None, None, MessageAudience::User)
        .await
        .unwrap();
    assert!(
        messages.iter().any(|message| {
            message.origin == "system"
                && message.envelope.get("content").and_then(Value::as_str)
                    == Some(COLLABORATION_LIMIT_NOTICE_ZH)
        }),
        "hop cap must insert the system notice"
    );
}

#[tokio::test]
async fn sweep_expired_turns_marks_receipts_timed_out_and_frees_in_flight() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    create_session(&pool, a, workspace, Some("小A")).await;
    create_session(&pool, b, workspace, Some("小B")).await;
    let space = space_of(&pool, a).await;
    add_space_member(&pool, a, &space, b, "小B", Uuid::new_v4())
        .await
        .unwrap();
    let posted = post_as(&pool, None, &space, "@小A 请处理", &[]).await;
    sqlx::query(
        r#"UPDATE collaboration_space_deliveries
           SET receipt_state = 'processing'
           WHERE space_message_id = ? AND conversation_id = ?"#,
    )
    .bind(&posted.message_id)
    .bind(a.to_string())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"UPDATE collaboration_turns
           SET deadline_at = '2000-01-01T00:00:00Z'
           WHERE space_message_id = ? AND conversation_id = ?"#,
    )
    .bind(&posted.message_id)
    .bind(a.to_string())
    .execute(&pool)
    .await
    .unwrap();
    let expired = sweep_expired_turns(&pool).await.unwrap();
    assert_eq!(expired, 1);
    let receipts = list_message_receipts(&pool, &posted.message_id)
        .await
        .unwrap();
    let a_receipt = receipts
        .iter()
        .find(|r| r.conversation_id == a.to_string())
        .unwrap();
    assert_eq!(a_receipt.state, "timed_out");
    assert_eq!(a_receipt.outcome.as_deref(), Some("timed_out"));
    let in_flight: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM collaboration_space_deliveries d
           JOIN collaboration_space_messages m ON m.id = d.space_message_id
           WHERE m.space_id = ? AND d.receipt_state = 'processing'"#,
    )
    .bind(&space)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(in_flight, 0);
    let next = post_as(&pool, None, &space, "@小B 下一条", &[]).await;
    assert!(next.receipts[0].input_id.is_some());
}

fn bot(nickname: &str, conversation_id: Uuid) -> MemberRecord {
    MemberRecord {
        member_id: conversation_id.to_string(),
        conversation_id: Some(conversation_id.to_string()),
        nickname: nickname.to_string(),
        kind: "agent".to_string(),
        visible_to_agents: 1,
    }
}

#[test]
fn pass_token_ignores_case_backticks_and_surrounding_whitespace() {
    assert!(is_pass_token("[PASS]"));
    assert!(is_pass_token("  [pass]  "));
    assert!(is_pass_token("[Pass]"));
    assert!(is_pass_token("`[PASS]`"));
    assert!(is_pass_token("  `[pass]`  "));
    assert!(is_pass_token("` [PASS] `"));
    assert!(is_pass_token("```\n[PASS]\n```"));
    assert!(is_pass_token("[PASS]\n[PASS]"));
    assert!(is_pass_token("`[PASS]`\n`[PASS]`"));
    assert!(is_pass_token("[PASS]\n`[PASS]`"));
    assert!(!is_pass_token("[PASS] 还有一句"));
    assert!(!is_pass_token("`[PASS]` 还有一句"));
    assert!(!is_pass_token("好的"));
}

#[test]
fn strips_own_nickname_colon_and_at_prefixes() {
    assert_eq!(
        strip_own_nickname_prefix("小A: 鉴权已完成", "小A"),
        "鉴权已完成"
    );
    assert_eq!(
        strip_own_nickname_prefix("小A：鉴权已完成", "小A"),
        "鉴权已完成"
    );
    assert_eq!(
        strip_own_nickname_prefix("@小A 请看登录", "小A"),
        "请看登录"
    );
    assert_eq!(
        strip_own_nickname_prefix("@小A: @小B 请接", "小A"),
        "@小B 请接"
    );
    assert_eq!(
        strip_own_nickname_prefix("@小B 请看登录", "小A"),
        "@小B 请看登录"
    );
    assert_eq!(strip_own_nickname_prefix("小A做完了", "小A"), "小A做完了");
    assert_eq!(
        strip_own_nickname_prefix("[PASS]已将原则升级", "Skill专员"),
        "已将原则升级"
    );
    assert_eq!(
        strip_own_nickname_prefix("`[PASS]`已将原则升级", "Skill专员"),
        "已将原则升级"
    );
    assert_eq!(
        strip_own_nickname_prefix("[PASS]\n已将原则升级\n[PASS]", "Skill专员"),
        "已将原则升级"
    );
    assert_eq!(
        strip_own_nickname_prefix("`[PASS]`\n已将原则升级\n`[PASS]`", "Skill专员"),
        "已将原则升级"
    );
    assert_eq!(strip_own_nickname_prefix("[PASS]", "Skill专员"), "[PASS]");
    assert_eq!(
        strip_own_nickname_prefix("`[PASS]`", "Skill专员"),
        "`[PASS]`"
    );
}

#[test]
fn mentioned_local_bots_follow_appearance_and_skip_self() {
    let a = Uuid::from_u128(1);
    let b = Uuid::from_u128(2);
    let c = Uuid::from_u128(3);
    let members = vec![bot("小A", a), bot("小B", b), bot("小C", c)];
    assert_eq!(
        mentioned_local_bot_nicknames("@小C 先看，@小B 再核", &members, Some(a)),
        vec!["小C".to_string(), "小B".to_string()]
    );
    assert!(mentioned_local_bot_nicknames("鉴权已完成", &members, Some(a)).is_empty());
    assert!(mentioned_local_bot_nicknames("@小A 自言自语", &members, Some(a)).is_empty());
}

#[test]
fn person_refs_include_user_and_person_aliases() {
    assert!(is_person_ref("User"));
    assert!(is_person_ref("Person"));
    assert!(is_person_ref("@你"));
    assert!(is_person_ref("用户"));
    assert!(!is_person_ref("小A"));
    assert!(!is_person_ref("dimo://space/demo/user"));
    assert_eq!(actor_display_name("User"), "Person");
    assert_eq!(actor_display_name("小A"), "小A");
    assert_eq!(actor_display_name("@小A"), "小A");
    assert_eq!(recipient_display_name("User"), "@Person");
}

#[tokio::test]
async fn signals_during_redelivery_coalesce_into_one_extra_pass() {
    struct SignalOnce {
        pool: SqlitePool,
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl IdleTurnDispatcher for SignalOnce {
        async fn start_if_idle(&self, _: Uuid) -> Result<Option<Uuid>, String> {
            if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                notify_delivery_sweep(&self.pool);
                notify_delivery_sweep(&self.pool);
            }
            Ok(None)
        }
    }

    let pool = setup_pool().await;
    let a = Uuid::new_v4();
    create_session(&pool, a, Uuid::new_v4(), Some("A")).await;
    let space = space_of(&pool, a).await;
    post_as(&pool, None, &space, "@A work", &[]).await;
    let dispatcher = Arc::new(SignalOnce {
        pool: pool.clone(),
        calls: Default::default(),
    });
    let delivery = DeliveryContext {
        dispatcher: Some(dispatcher.clone()),
        ..Default::default()
    };
    let retry = register_delivery_sweep(&pool);
    notify_delivery_sweep(&pool);
    for expected in 1..=2 {
        assert!(retry_before_deadline(&pool, &delivery, &retry, std::future::ready(())).await);
        assert_eq!(
            dispatcher.calls.load(std::sync::atomic::Ordering::SeqCst),
            expected
        );
    }
    assert!(!retry_before_deadline(&pool, &delivery, &retry, std::future::ready(())).await);
}
