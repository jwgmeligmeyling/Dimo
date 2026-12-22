use std::str::FromStr;

use api_types::bot_v2::{
    ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind, ConnectorOwnerKind,
};
use axum::{
    Json, Router,
    routing::{delete, post},
};
use db::models::bot_v2::{
    BotConnectorBindingDb, ConnectorAccountDb, UpsertBotConnectorBindingRow,
    UpsertConnectorAccountRow, ensure_bot_v2_schema,
};
use services::vault::{CredentialVault, MemoryVault};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tokio::sync::Mutex;

use super::*;

async fn memory_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("sqlite memory pool");
    ensure_bot_v2_schema(&pool).await.expect("bot_v2 schema");
    ensure_pulse_schema(&pool).await.expect("pulse schema");
    pool
}

#[tokio::test]
async fn chat_delivery_publisher_forwards_conversation_wake_subscription() {
    use crate::host::{HostEventBus, HostRowOpPublisher};

    let pool = db::models::plugin_host_store::PluginHostStore::in_memory_migrated_pool_for_tests()
        .await
        .expect("connect sqlite memory pool");
    let inner = Arc::new(HostRowOpPublisher::new(
        pool,
        conversations::ConversationRowProjectors::default(),
        Arc::new(HostEventBus::new()),
    ));
    let publisher = ChatDeliveryPublisher::new(inner.clone());
    let mut wakes = publisher
        .subscribe_conversation_wakes()
        .expect("chat delivery forwards the host wake subscription");

    let conversation_id = Uuid::new_v4();
    inner.publish_reset(conversation_id, 1).await;
    assert_eq!(wakes.try_recv().unwrap(), conversation_id);
}

#[test]
fn outbound_reply_payload_formatting_across_all_five_platforms() {
    let payload = ImReplyPayload {
        text: "Build passed on main.".to_string(),
        title: Some("Deploy Ready".to_string()),
        buttons: vec![
            ("Approve".to_string(), "cb:ny:approve:item_1".to_string()),
            ("Deny".to_string(), "cb:ny:deny:item_1".to_string()),
        ],
        is_needs_you: true,
    };

    // 1. Feishu in-thread reply with interactive card
    let feishu_target = ImReplyTarget {
        platform: ImPlatform::Feishu,
        channel_id: Some("ch-fs".into()),
        chat_id: "oc_123".into(),
        reply_to_message_id: Some("om_orig_1".into()),
        thread_id: Some("omt_thread_1".into()),
        message_type: None,
        ack_handle: None,
    };
    let feishu_req =
        build_feishu_reply_request(&feishu_target, &payload, "https://open.feishu.cn", "t-1")
            .expect("feishu req");
    assert_eq!(
        feishu_req.url,
        "https://open.feishu.cn/open-apis/im/v1/messages/om_orig_1/reply"
    );
    assert_eq!(feishu_req.body["msg_type"], "interactive");
    assert_eq!(feishu_req.body["reply_in_thread"], true);

    // 2. Telegram with reply_parameters + message_thread_id + inline_keyboard
    let tg_target = ImReplyTarget {
        platform: ImPlatform::Telegram,
        channel_id: Some("ch-tg".into()),
        chat_id: "-100123456".into(),
        reply_to_message_id: Some("77".into()),
        thread_id: Some("999".into()),
        message_type: None,
        ack_handle: None,
    };
    let tg_req = build_telegram_reply_request(
        &tg_target,
        &payload,
        "https://api.telegram.org",
        "12345:AAFakeSecretToken",
    )
    .expect("telegram req");
    assert!(tg_req.url.ends_with("/sendMessage"));
    assert_eq!(tg_req.body["message_thread_id"], 999);
    assert_eq!(tg_req.body["reply_parameters"]["message_id"], 77);
    assert_eq!(
        tg_req.body["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
        "cb:ny:approve:item_1"
    );

    // 3. QQ OneBot 11 with [CQ:reply,id=...]
    let qq_target = ImReplyTarget {
        platform: ImPlatform::Qq,
        channel_id: Some("ch-qq".into()),
        chat_id: "888888".into(),
        reply_to_message_id: Some("4242".into()),
        thread_id: None,
        message_type: Some("group".into()),
        ack_handle: None,
    };
    let qq_req = build_qq_reply_request(
        &qq_target,
        &payload,
        "http://127.0.0.1:5700",
        Some("qq-tok"),
    )
    .expect("qq req");
    assert_eq!(qq_req.url, "http://127.0.0.1:5700/send_group_msg");
    assert_eq!(qq_req.body["group_id"], 888888);
    assert!(
        qq_req.body["message"]
            .as_str()
            .unwrap()
            .starts_with("[CQ:reply,id=4242]")
    );

    // 4. WeCom markdown webhook
    let wecom_target = ImReplyTarget {
        platform: ImPlatform::WeCom,
        channel_id: Some("ch-wc".into()),
        chat_id: "team-ops".into(),
        reply_to_message_id: Some("wc_msg_9".into()),
        thread_id: None,
        message_type: None,
        ack_handle: None,
    };
    let wecom_creds = ImChannelCredentials {
        token: Some("wecom-key-secret-value".into()),
        ..Default::default()
    };
    let wecom_req = build_wecom_reply_request(
        &wecom_target,
        &payload,
        &wecom_creds,
        "https://qyapi.weixin.qq.com",
    )
    .expect("wecom req");
    assert!(wecom_req.url.contains("cgi-bin/webhook/send?key="));
    assert_eq!(wecom_req.body["msgtype"], "markdown");
    assert!(
        wecom_req.body["markdown"]["content"]
            .as_str()
            .unwrap()
            .contains("> Reply to `wc_msg_9`")
    );

    // 5. Slack chat.postMessage with thread_ts + interactive blocks
    let slack_target = ImReplyTarget {
        platform: ImPlatform::Slack,
        channel_id: Some("ch-sl".into()),
        chat_id: "C01234567".into(),
        reply_to_message_id: Some("1700000000.000100".into()),
        thread_id: Some("1700000000.000050".into()),
        message_type: None,
        ack_handle: None,
    };
    let slack_req = build_slack_reply_request(
        &slack_target,
        &payload,
        "https://slack.com",
        "xoxb-123456-abcdef",
    )
    .expect("slack req");
    assert_eq!(slack_req.url, "https://slack.com/api/chat.postMessage");
    assert_eq!(slack_req.body["thread_ts"], "1700000000.000050");
    assert_eq!(slack_req.body["blocks"][1]["type"], "actions");
}

#[test]
fn secret_redaction_strips_known_and_pattern_tokens_and_debug_never_leaks() {
    let creds = ImChannelCredentials {
        token: Some("xoxb-9999999999-supersecrettokenvalue".into()),
        app_id: Some("cli_a1b2c3".into()),
        app_secret: Some("feishu_secret_9876543210abcdef".into()),
        base_url: Some("https://open.feishu.cn".into()),
        webhook_url: Some(
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=wc_secret_123456".into(),
        ),
    };

    let dbg = format!("{creds:?}");
    assert!(!dbg.contains("supersecrettokenvalue"));
    assert!(!dbg.contains("feishu_secret_9876543210abcdef"));
    assert!(!dbg.contains("wc_secret_123456"));

    let raw_err = "POST https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=wc_secret_123456 failed with token xoxb-9999999999-supersecrettokenvalue and secret feishu_secret_9876543210abcdef";
    let redacted = redact_im_error(raw_err, &creds.known_secrets());
    assert!(!redacted.contains("wc_secret_123456"));
    assert!(!redacted.contains("supersecrettokenvalue"));
    assert!(!redacted.contains("feishu_secret_9876543210abcdef"));
    assert!(redacted.contains("[REDACTED]"));
}

#[tokio::test]
async fn resolve_im_credentials_reads_vault_secret_via_connector_account() {
    let pool = memory_pool().await;
    let vault = MemoryVault::new();
    vault
        .set_secret(
            "dimo:connector:feishu:acc-fs-1",
            &json!({ "appId": "cli_vault_app", "appSecret": "fs_vault_secret_abcdef" })
                .to_string(),
        )
        .await
        .expect("set vault secret");
    ConnectorAccountDb::upsert(
        &pool,
        UpsertConnectorAccountRow {
            id: "acc-fs-1".into(),
            provider: "feishu".into(),
            label: "Ops Feishu".into(),
            vault_key: "dimo:connector:feishu:acc-fs-1".into(),
            auth_kind: ConnectorAuthKind::AppSecret,
            status: ConnectorAccountStatus::Active,
        },
    )
    .await
    .expect("upsert account");

    let creds = resolve_im_credentials(
        &pool,
        Some(&vault),
        Some("acc-fs-1"),
        None,
        Some(ImPlatform::Feishu),
        &json!({}),
    )
    .await;
    assert_eq!(creds.app_id.as_deref(), Some("cli_vault_app"));
    assert_eq!(creds.app_secret.as_deref(), Some("fs_vault_secret_abcdef"));
}

#[tokio::test]
async fn ack_reaction_added_and_cleared_on_final_reply_delivery_for_feishu_telegram_slack() {
    let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route(
            "/open-apis/auth/v3/tenant_access_token/internal",
            post(|| async {
                Json(json!({ "code": 0, "tenant_access_token": "tenant-tok-1" }))
            }),
        )
        .route(
            "/open-apis/im/v1/messages/om_1/reactions",
            post({
                let calls = Arc::clone(&calls);
                move |Json(body): Json<Value>| {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls.lock().await.push(("feishu:react:add".into(), body));
                        Json(json!({ "code": 0, "data": { "reaction_id": "rx_99" } }))
                    }
                }
            }),
        )
        .route(
            "/open-apis/im/v1/messages/om_1/reply",
            post({
                let calls = Arc::clone(&calls);
                move |Json(body): Json<Value>| {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls.lock().await.push(("feishu:reply".into(), body));
                        Json(json!({ "code": 0, "data": { "message_id": "om_2" } }))
                    }
                }
            }),
        )
        .route(
            "/open-apis/im/v1/messages/om_1/reactions/rx_99",
            delete({
                let calls = Arc::clone(&calls);
                move || {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls
                            .lock()
                            .await
                            .push(("feishu:react:delete".into(), Value::Null));
                        Json(json!({ "code": 0 }))
                    }
                }
            }),
        )
        .route(
            "/api/reactions.add",
            post({
                let calls = Arc::clone(&calls);
                move |Json(body): Json<Value>| {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls.lock().await.push(("slack:react:add".into(), body));
                        Json(json!({ "ok": true }))
                    }
                }
            }),
        )
        .route(
            "/api/chat.postMessage",
            post({
                let calls = Arc::clone(&calls);
                move |Json(body): Json<Value>| {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls.lock().await.push(("slack:reply".into(), body));
                        Json(json!({ "ok": true }))
                    }
                }
            }),
        )
        .route(
            "/api/reactions.remove",
            post({
                let calls = Arc::clone(&calls);
                move |Json(body): Json<Value>| {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls.lock().await.push(("slack:react:remove".into(), body));
                        Json(json!({ "ok": true }))
                    }
                }
            }),
        )
        .with_state(());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base_url = format!("http://{}", listener.local_addr().expect("addr"));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let adapter = HttpImReactionAdapter::with_api_base_override(true, &base_url);

    // Feishu full ack -> reply -> clear cycle
    let fs_creds = ImChannelCredentials {
        app_id: Some("cli_test".into()),
        app_secret: Some("sec_test_123456".into()),
        ..Default::default()
    };
    let handle = adapter
        .add_ack_reaction(
            &ImAckRequest::eyes(
                ImPlatform::Feishu,
                "ch-fs",
                "oc_1",
                Some("om_1".into()),
                Some("omt_1".into()),
            ),
            &fs_creds,
        )
        .await
        .expect("add feishu ack")
        .expect("feishu ack handle");
    assert_eq!(handle.reaction_id.as_deref(), Some("rx_99"));
    register_pending_ack(handle);

    deliver_im_reply(
        &ImReplyTarget {
            platform: ImPlatform::Feishu,
            channel_id: Some("ch-fs".into()),
            chat_id: "oc_1".into(),
            reply_to_message_id: Some("om_1".into()),
            thread_id: Some("omt_1".into()),
            message_type: None,
            ack_handle: None,
        },
        &ImReplyPayload::plain("Done!"),
        &fs_creds,
        Some(&adapter),
        true,
        Some(&base_url),
    )
    .await
    .expect("deliver feishu reply");

    // Slack full ack -> reply -> clear cycle
    let slack_creds = ImChannelCredentials {
        token: Some("xoxb-slack-test-secret".into()),
        ..Default::default()
    };
    let slack_handle = adapter
        .add_ack_reaction(
            &ImAckRequest::eyes(
                ImPlatform::Slack,
                "ch-sl",
                "C123",
                Some("1700.1".into()),
                None,
            ),
            &slack_creds,
        )
        .await
        .expect("add slack ack")
        .expect("slack handle");
    deliver_im_reply(
        &ImReplyTarget {
            platform: ImPlatform::Slack,
            channel_id: Some("ch-sl".into()),
            chat_id: "C123".into(),
            reply_to_message_id: Some("1700.1".into()),
            thread_id: Some("1700.1".into()),
            message_type: None,
            ack_handle: Some(slack_handle),
        },
        &ImReplyPayload::plain("All set!"),
        &slack_creds,
        Some(&adapter),
        true,
        Some(&base_url),
    )
    .await
    .expect("deliver slack reply");

    // QQ / WeCom graceful no-op on reactions
    let qq_noop = adapter
        .add_ack_reaction(
            &ImAckRequest::eyes(ImPlatform::Qq, "ch-qq", "888", Some("12".into()), None),
            &ImChannelCredentials::default(),
        )
        .await
        .expect("qq ack no-op");
    assert!(qq_noop.is_none());

    let recorded: Vec<String> = calls
        .lock()
        .await
        .iter()
        .map(|(label, _)| label.clone())
        .collect();
    assert_eq!(
        recorded,
        vec![
            "feishu:react:add",
            "feishu:reply",
            "feishu:react:delete",
            "slack:react:add",
            "slack:reply",
            "slack:react:remove",
        ]
    );
    server.abort();
}

#[tokio::test]
async fn needs_you_notification_formats_actions_and_enqueues_owner_outbox() {
    let pool = memory_pool().await;
    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-owner-im".into(),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-ops".into(),
            binding_id: "tg-ops".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: None,
            config_json: json!({
                "platform": "telegram",
                "channelId": "ch-tg-ops",
                "ownerChatId": "555000"
            }),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        },
    )
    .await
    .expect("upsert binding");

    let notification = NeedsYouImNotification {
        bot_id: "bot-ops".into(),
        bot_name: "Ops Bot".into(),
        item_id: "item_abc123".into(),
        title: "IM request approval from external-user".into(),
        reason: "sender `external-user` requires owner approval".into(),
        source_channel: Some("ch-tg-ops".into()),
        sender_id: Some("external-user".into()),
        message_preview: Some(
            "Please restart prod with token ghp_1234567890abcdef1234567890abcdef1234".into(),
        ),
        group_id: None,
    };
    let formatted = format_needs_you_reply_payload(&notification);
    assert!(formatted.is_needs_you);
    assert_eq!(formatted.buttons.len(), 2);
    assert_eq!(formatted.buttons[0].1, "cb:ny:approve:item_abc123");
    assert!(!formatted.text.contains("ghp_1234567890"));

    let count = enqueue_needs_you_owner_notifications(&pool, &notification)
        .await
        .expect("enqueue owner notifications");
    assert_eq!(count, 1);

    let store = SqlitePulseStore::new(pool);
    let due = store
        .claim_due_outbox(&Utc::now().to_rfc3339(), 10)
        .await
        .expect("claim outbox");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].target_kind, "user_interaction_mirror");
    assert_eq!(due[0].payload["destination"], "im:telegram:555000");
    assert_eq!(due[0].payload["needsYou"]["itemId"], "item_abc123");
}

#[tokio::test]
async fn feishu_path_injection_and_qq_cq_code_injection_are_rejected() {
    let payload = ImReplyPayload::plain("hello");

    // Feishu reply_to_message_id rejects path traversal, slashes, query, fragment.
    for bad_id in [
        "om_1/../../admin",
        "om_1?foo=bar",
        "om_1#frag",
        "..",
        "om_1..evil",
        "om_1\\evil",
    ] {
        let target = ImReplyTarget {
            platform: ImPlatform::Feishu,
            channel_id: Some("ch-fs".into()),
            chat_id: "oc_1".into(),
            reply_to_message_id: Some(bad_id.into()),
            thread_id: None,
            message_type: None,
            ack_handle: None,
        };
        assert!(
            build_feishu_reply_request(&target, &payload, "https://open.feishu.cn", "tok")
                .is_err(),
            "Feishu reply_to_message_id `{bad_id}` must be rejected"
        );
    }

    // Feishu reaction add/remove also reject malicious message_id and reaction_id.
    let adapter = HttpImReactionAdapter::new(false);
    let creds = ImChannelCredentials {
        token: Some("tenant-tok".into()),
        ..Default::default()
    };
    assert!(
        adapter
            .add_ack_reaction(
                &ImAckRequest::eyes(
                    ImPlatform::Feishu,
                    "ch-fs",
                    "oc_1",
                    Some("om_1/../../evil".into()),
                    None,
                ),
                &creds,
            )
            .await
            .is_err()
    );
    assert!(
        adapter
            .remove_ack_reaction(
                &ImAckHandle {
                    platform: ImPlatform::Feishu,
                    channel_id: "ch-fs".into(),
                    chat_id: "oc_1".into(),
                    message_id: "om_1".into(),
                    reaction_id: Some("rx_1?delete_all=1".into()),
                    emoji: "EYES".into(),
                },
                &creds,
            )
            .await
            .is_err()
    );

    // QQ OneBot reply_to_message_id rejects CQ-code metacharacters [, ], ,, &.
    for bad_qq_id in [
        "42][CQ:at,qq=all",
        "42,extra=1",
        "42&amp;1",
        "42[CQ:poke]",
        "42\nnext",
    ] {
        let target = ImReplyTarget {
            platform: ImPlatform::Qq,
            channel_id: Some("ch-qq".into()),
            chat_id: "888888".into(),
            reply_to_message_id: Some(bad_qq_id.into()),
            thread_id: None,
            message_type: Some("group".into()),
            ack_handle: None,
        };
        assert!(
            build_qq_reply_request(&target, &payload, "http://127.0.0.1:5700", None).is_err(),
            "QQ reply_to_message_id `{bad_qq_id}` must be rejected"
        );
    }
}

#[test]
fn pending_ack_registry_evicts_beyond_cap() {
    let prefix = format!("ack-cap-{}", Uuid::new_v4().simple());
    for i in 0..(MAX_PENDING_ACKS + 32) {
        register_pending_ack(ImAckHandle {
            platform: ImPlatform::Feishu,
            channel_id: "ch-1".into(),
            chat_id: format!("{prefix}-chat"),
            message_id: format!("msg-{i}"),
            reaction_id: None,
            emoji: DEFAULT_ACK_EMOJI.into(),
        });
    }
    let len = pending_ack_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .len();
    assert!(
        len <= MAX_PENDING_ACKS,
        "pending_ack_registry len {len} exceeded cap {MAX_PENDING_ACKS}"
    );
}
