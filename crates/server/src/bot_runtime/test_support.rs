use std::sync::Arc;

use application::{CommandRegistry, SqliteConversationRepository};
use bots::items::InMemoryWorkerExecutionAdapter;
use tempfile::TempDir;

use super::*;
use crate::{HeadlessServer, ServerBootstrapConfig, ServerToken};

pub struct BotHostTestHarness {
    pub _temp: TempDir,
    pub commands: CommandRegistry<SqliteConversationRepository>,
    pub events: Arc<HostEventBus>,
    pub bots: BotRuntime,
    pub token: ServerToken,
    pub server: HeadlessServer,
}

pub async fn build_bot_host_test_harness() -> BotHostTestHarness {
    let temp = TempDir::new().expect("create temp dir for bot host tests");
    let data_dir = temp.path().to_path_buf();
    let token = crate::issue_host_token();
    let mut config = ServerBootstrapConfig::new(data_dir).with_token(token.clone());
    config.server.listen_addr = "127.0.0.1:0".parse().expect("parse loopback addr");
    config.bot_worker_adapter_override = Some(Arc::new(InMemoryWorkerExecutionAdapter::new()));
    let server = HeadlessServer::bootstrap(config)
        .await
        .expect("bootstrap headless server for bot host tests");

    let commands = server.runtime().commands().clone();
    let events = server.runtime().events().clone();
    let bots = server.bots().clone();

    BotHostTestHarness {
        _temp: temp,
        commands,
        events,
        bots,
        token,
        server,
    }
}

#[test]
fn parse_worker_agent_id_rejects_unknown_explicit_agent_and_defaults_when_empty() {
    let default_agent = parse_worker_agent_id("").expect("empty defaults to claude_code");
    assert_eq!(default_agent.as_str(), "claude_code");

    let valid = parse_worker_agent_id("codex").expect("valid explicit agent");
    assert_eq!(valid.as_str(), "codex");

    let uppercase =
        parse_worker_agent_id("CLAUDE_CODE").expect("uppercase legacy agent id normalizes");
    assert_eq!(uppercase.as_str(), "claude_code");

    let err = parse_worker_agent_id("not a valid agent id!!!")
        .expect_err("invalid explicit agent must error");
    assert!(matches!(err, BotError::InvalidInput(_)));
}

#[test]
fn short_prefix_is_utf8_safe_for_multibyte_ids() {
    let chinese = "测试机器人名称超过八个字";
    assert_eq!(short_prefix(chinese, 8), "测试机器人名称超");
}

#[test]
fn format_single_line_preview_collapses_whitespace_and_truncates_utf8() {
    assert_eq!(format_single_line_preview("   \n\t  ", 20), None);
    assert_eq!(
        format_single_line_preview("第一行\n\n  第二行\t测试", 20),
        Some("第一行 第二行 测试".to_string())
    );
    assert_eq!(
        format_single_line_preview("一二三四五六七八九十", 5),
        Some("一二三四五…".to_string())
    );
}

#[tokio::test]
async fn bot_v2_list_enriches_last_message_preview_stably_across_session_switches() {
    use agents::{ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole};
    use application::Principal;
    use remote_protocol::OperationId;

    let harness = build_bot_host_test_harness().await;
    let principal = Principal::local_desktop();

    // Create bot with uppercase legacy defaultAgentId to verify case-insensitive session creation too
    let created = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.create",
            OperationId::new(),
            json!({
                "name": "Preview Bot",
                "slug": "preview-bot",
                "defaultAgentId": "CLAUDE_CODE",
                "defaultModel": "claude-sonnet-4-5"
            }),
        )
        .await
        .expect("bot_v2.create");
    let bot_id = created.data["id"].as_str().expect("bot id").to_string();

    let ensured = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.chat_ensure",
            OperationId::new(),
            json!({ "botId": bot_id }),
        )
        .await
        .expect("bot_v2.chat_ensure");
    let first_conv_id = Uuid::parse_str(
        ensured.data["conversationId"]
            .as_str()
            .expect("conversationId"),
    )
    .expect("valid uuid");

    let msg_ts = Utc::now() - chrono::Duration::minutes(10);
    let row = TimelineRow {
        row_id: "turn-preview-1".to_string(),
        revision: 1,
        row: ConversationTimelineRow::MessageTurn {
            turn: MessageTurn {
                id: "turn-preview-1".to_string(),
                role: TurnRole::Assistant,
                blocks: vec![ContentBlock::Text {
                    text: "最新的助手回复\n第二行内容".to_string(),
                }],
                timestamp: msg_ts,
                usage: None,
                duration_ms: None,
                model: None,
                completed_at: Some(msg_ts),
                agent_message_id: None,
            },
            phase: "completed".to_string(),
            fork_point_status: None,
        },
    };
    let row_json = serde_json::to_string(&row).expect("serialize TimelineRow");
    sqlx::query(
        "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
         VALUES (?, 1, ?, 1, ?)",
    )
    .bind(first_conv_id)
    .bind(&row.row_id)
    .bind(&row_json)
    .execute(&harness.bots.pool)
    .await
    .expect("insert timeline row");

    let listed = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.list",
            OperationId::new(),
            json!({}),
        )
        .await
        .expect("bot_v2.list");
    let entry = listed
        .data
        .as_array()
        .expect("bot list array")
        .iter()
        .find(|item| item["id"].as_str() == Some(bot_id.as_str()))
        .expect("created bot present");
    assert_eq!(
        entry["lastMessagePreview"].as_str(),
        Some("最新的助手回复 第二行内容")
    );
    let initial_last_message_at = entry["lastMessageAt"]
        .as_str()
        .expect("initial lastMessageAt")
        .to_string();

    // Starting a new empty conversation with uppercase defaultAgentId succeeds AND keeps
    // lastMessagePreview / lastMessageAt anchored to the newest DM message across all sessions
    // so sidebar ordering stays stable instead of falling back to bot.updatedAt.
    let renewed = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.chat_new_session",
            OperationId::new(),
            json!({ "botId": bot_id }),
        )
        .await
        .expect("bot_v2.chat_new_session");
    let second_conv_id = Uuid::parse_str(
        renewed.data["conversationId"]
            .as_str()
            .expect("second conversationId"),
    )
    .expect("valid second uuid");
    assert_ne!(second_conv_id, first_conv_id);

    let listed_after_new = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.list",
            OperationId::new(),
            json!({}),
        )
        .await
        .expect("bot_v2.list after new session");
    let entry_after_new = listed_after_new
        .data
        .as_array()
        .expect("bot list array")
        .iter()
        .find(|item| item["id"].as_str() == Some(bot_id.as_str()))
        .expect("created bot present");
    assert_eq!(
        entry_after_new["lastMessagePreview"].as_str(),
        Some("最新的助手回复 第二行内容")
    );
    assert_eq!(
        entry_after_new["lastMessageAt"].as_str(),
        Some(initial_last_message_at.as_str())
    );

    // Append a newer message in the second session, then switch back to the older first session:
    // bot_v2.list must continue reporting the newest message across all sessions unchanged.
    let newer_ts = Utc::now();
    let newer_row = TimelineRow {
        row_id: "turn-preview-2".to_string(),
        revision: 1,
        row: ConversationTimelineRow::MessageTurn {
            turn: MessageTurn {
                id: "turn-preview-2".to_string(),
                role: TurnRole::Assistant,
                blocks: vec![ContentBlock::Text {
                    text: "第二个会话的最新消息".to_string(),
                }],
                timestamp: newer_ts,
                usage: None,
                duration_ms: None,
                model: None,
                completed_at: Some(newer_ts),
                agent_message_id: None,
            },
            phase: "completed".to_string(),
            fork_point_status: None,
        },
    };
    let newer_row_json = serde_json::to_string(&newer_row).expect("serialize newer TimelineRow");
    sqlx::query(
        "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
         VALUES (?, 1, ?, 1, ?)",
    )
    .bind(second_conv_id)
    .bind(&newer_row.row_id)
    .bind(&newer_row_json)
    .execute(&harness.bots.pool)
    .await
    .expect("insert newer timeline row");

    let listed_after_newer = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.list",
            OperationId::new(),
            json!({}),
        )
        .await
        .expect("bot_v2.list after newer msg");
    let entry_after_newer = listed_after_newer
        .data
        .as_array()
        .expect("bot list array")
        .iter()
        .find(|item| item["id"].as_str() == Some(bot_id.as_str()))
        .expect("created bot present");
    let newer_last_message_at = entry_after_newer["lastMessageAt"]
        .as_str()
        .expect("newer lastMessageAt")
        .to_string();
    assert_eq!(
        entry_after_newer["lastMessagePreview"].as_str(),
        Some("第二个会话的最新消息")
    );
    assert!(newer_last_message_at > initial_last_message_at);

    harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.chat_switch_session",
            OperationId::new(),
            json!({
                "botId": bot_id,
                "conversationId": first_conv_id.to_string(),
            }),
        )
        .await
        .expect("bot_v2.chat_switch_session back to older session");

    let listed_after_switch = harness
        .commands
        .execute_name(
            &principal,
            "bot_v2.list",
            OperationId::new(),
            json!({}),
        )
        .await
        .expect("bot_v2.list after switch");
    let entry_after_switch = listed_after_switch
        .data
        .as_array()
        .expect("bot list array")
        .iter()
        .find(|item| item["id"].as_str() == Some(bot_id.as_str()))
        .expect("created bot present");
    assert_eq!(
        entry_after_switch["lastMessagePreview"].as_str(),
        Some("第二个会话的最新消息")
    );
    assert_eq!(
        entry_after_switch["lastMessageAt"].as_str(),
        Some(newer_last_message_at.as_str())
    );
}

#[test]
fn completion_wake_decision_honors_always_settled_only_and_silent_policies() {
    // Always wakes immediately even while sibling workers are still running.
    assert!(should_wake_coordinator_on_worker_settlement(
        BotWorkerCompletionWake::Always,
        false,
        false
    ));
    assert!(should_wake_coordinator_on_worker_settlement(
        BotWorkerCompletionWake::Always,
        true,
        false
    ));

    // SettledOnly (alias batch_only) waits until all sibling workers settle (unless NeedsYou).
    assert!(!should_wake_coordinator_on_worker_settlement(
        BotWorkerCompletionWake::SettledOnly,
        false,
        false
    ));
    assert!(should_wake_coordinator_on_worker_settlement(
        BotWorkerCompletionWake::SettledOnly,
        true,
        false
    ));
    assert!(should_wake_coordinator_on_worker_settlement(
        BotWorkerCompletionWake::SettledOnly,
        false,
        true
    ));

    // Silent suppresses automatic wake even when all workers settle, except on NeedsYou escalation.
    assert!(!should_wake_coordinator_on_worker_settlement(
        BotWorkerCompletionWake::Silent,
        false,
        false
    ));
    assert!(!should_wake_coordinator_on_worker_settlement(
        BotWorkerCompletionWake::Silent,
        true,
        false
    ));
    assert!(should_wake_coordinator_on_worker_settlement(
        BotWorkerCompletionWake::Silent,
        true,
        true
    ));
}

#[test]
fn worker_settlement_wake_prompt_reports_settled_and_remaining_workers() {
    use api_types::bot_v2::{BotWorkerRunRecord, BotWorkerStatus, BotWorktreeStrategy};

    let make_worker = |id: &str, role: &str, status: BotWorkerStatus| BotWorkerRunRecord {
        id: id.to_string(),
        item_id: "item-42".to_string(),
        bot_id: "bot-1".to_string(),
        delegation_run_id: None,
        conversation_id: None,
        role_label: Some(role.to_string()),
        target_environment_id: None,
        target_project_id: None,
        worktree_strategy: BotWorktreeStrategy::NewWorktree,
        worktree_path: None,
        git_branch: None,
        agent_id: "claude_code".to_string(),
        model_id: None,
        status,
        progress_phase: None,
        result_summary: None,
        error_message: None,
        handed_over_at: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
        finished_at: None,
    };

    let w1 = make_worker("w-1", "backend", BotWorkerStatus::Completed);
    let w2 = make_worker("w-2", "frontend", BotWorkerStatus::Running);

    let partial = build_worker_settlement_wake_prompt(
        &w1,
        true,
        Some("API ready"),
        &[w1.clone(), w2],
    );
    assert!(partial.contains("settled_workers: 1/2"));
    assert!(partial.contains("remaining_workers: 1 [w-2 (frontend: running)]"));
    assert!(partial.contains("while sibling workers continue running"));

    let w2_done = make_worker("w-2", "frontend", BotWorkerStatus::Completed);
    let complete = build_worker_settlement_wake_prompt(
        &w2_done,
        true,
        Some("UI ready"),
        &[w1, w2_done.clone()],
    );
    assert!(complete.contains("settled_workers: 2/2"));
    assert!(complete.contains("remaining_workers: 0 (all workers settled)"));
}

#[tokio::test]
async fn worker_completion_wake_roundtrips_through_migration_state_persistence() {
    let harness = build_bot_host_test_harness().await;

    // Default fallback when nothing recorded is Always
    assert_eq!(
        load_worker_completion_wake(&harness.bots.pool, "wrk-unrecorded").await,
        BotWorkerCompletionWake::Always
    );

    harness
        .bots
        .record_worker_completion_wake("wrk-silent", BotWorkerCompletionWake::Silent)
        .await;
    assert_eq!(
        load_worker_completion_wake(&harness.bots.pool, "wrk-silent").await,
        BotWorkerCompletionWake::Silent
    );

    harness
        .bots
        .record_worker_completion_wake("wrk-batch", BotWorkerCompletionWake::SettledOnly)
        .await;
    assert_eq!(
        load_worker_completion_wake(&harness.bots.pool, "wrk-batch").await,
        BotWorkerCompletionWake::SettledOnly
    );
}

#[test]
fn bootstrap_greeting_prompt_honors_dimo_ui_language_and_forbids_tool_calls() {
    assert_eq!(
        resolve_bot_greeting_language_tag(Some("zh-CN"), UiLanguage::En),
        Some("zh-CN")
    );
    assert_eq!(
        resolve_bot_greeting_language_tag(Some("zh_TW.UTF-8"), UiLanguage::En),
        Some("zh-TW")
    );
    assert_eq!(
        resolve_bot_greeting_language_tag(None, UiLanguage::ZhHans),
        Some("zh-CN")
    );
    assert_eq!(
        resolve_bot_greeting_language_tag(None, UiLanguage::Ja),
        Some("ja")
    );

    let bot = BotRecord {
        id: "bot-lang".to_string(),
        slug: "mina".to_string(),
        name: "Mina".to_string(),
        home_path: "/tmp/mina".to_string(),
        default_agent_id: None,
        default_model: None,
        avatar_json: None,
        is_supervisor: Some(false),
        status: BotStatus::Active,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
        last_message_preview: None,
        last_message_at: None,
    };

    let zh_prompt = build_bot_bootstrap_greeting_prompt_with_language(&bot, Some("zh-CN"));
    assert!(zh_prompt.contains("严禁调用工具、执行命令或读取文件"));
    assert!(zh_prompt.contains("请全程使用简体中文"));

    let en_prompt = build_bot_bootstrap_greeting_prompt_with_language(&bot, Some("en"));
    assert!(en_prompt.contains("Write your entire greeting in English"));
    assert!(en_prompt.contains("Do NOT call any tools, run commands, or read files"));
    assert!(
        !en_prompt
            .chars()
            .any(|c| ('\u{3400}'..='\u{9fff}').contains(&c))
    );
    assert!(
        build_bot_bootstrap_greeting_prompt(&bot)
            .contains("Match the language and tone of your SOUL.md")
    );
    for (tag, language) in [
        ("zh_TW.UTF-8", "Traditional Chinese"),
        ("ja_JP", "Japanese"),
        ("ko_KR", "Korean"),
        ("fr_FR", "French"),
        ("es_ES", "Spanish"),
    ] {
        let prompt = build_bot_bootstrap_greeting_prompt_with_language(&bot, Some(tag));
        assert!(prompt.contains(language), "{prompt}");
    }
}

#[tokio::test]
async fn bootstrap_greeting_prompt_uses_private_tags_and_preview_extractor_skips_it() {
    use agents::{ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole};
    use api_types::bot_v2::CreateBotRequest;

    let harness = build_bot_host_test_harness().await;
    let bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Nova".to_string(),
            slug: Some("nova".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");

    let prompt = build_bot_bootstrap_greeting_prompt(&bot);
    assert!(prompt.starts_with(BOOTSTRAP_GREETING_PREFIX));
    assert!(prompt.ends_with(BOOTSTRAP_GREETING_SUFFIX));
    assert!(prompt.contains("Nova"));
    assert!(prompt.contains("SOUL.md"));

    let ensured = harness
        .bots
        .ensure_bot_chat(&bot.id)
        .await
        .expect("ensure bot chat");
    let conv_id = Uuid::parse_str(&ensured.conversation_id).expect("valid conversation uuid");
    let now = Utc::now();

    let bootstrap_user_row = TimelineRow {
        row_id: "turn-boot-user".to_string(),
        revision: 1,
        row: ConversationTimelineRow::MessageTurn {
            turn: MessageTurn {
                id: "turn-boot-user".to_string(),
                role: TurnRole::User,
                blocks: vec![ContentBlock::Text { text: prompt }],
                timestamp: now,
                usage: None,
                duration_ms: None,
                model: None,
                completed_at: Some(now),
                agent_message_id: None,
            },
            phase: "completed".to_string(),
            fork_point_status: None,
        },
    };
    let row_json = serde_json::to_string(&bootstrap_user_row).expect("serialize row");
    sqlx::query(
        "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
         VALUES (?, 1, ?, 1, ?)",
    )
    .bind(conv_id)
    .bind(&bootstrap_user_row.row_id)
    .bind(&row_json)
    .execute(&harness.bots.pool)
    .await
    .expect("insert bootstrap user row");

    // Synthetic <dimo-private-bootstrap> user message alone must not appear as preview
    assert_eq!(
        extract_latest_conversation_message_preview(&harness.bots.pool, conv_id).await,
        None
    );

    let greeting_row = TimelineRow {
        row_id: "turn-boot-assistant".to_string(),
        revision: 1,
        row: ConversationTimelineRow::MessageTurn {
            turn: MessageTurn {
                id: "turn-boot-assistant".to_string(),
                role: TurnRole::Assistant,
                blocks: vec![ContentBlock::Text {
                    text: "Hi! I'm Nova. What should we tackle first?".to_string(),
                }],
                timestamp: now,
                usage: None,
                duration_ms: None,
                model: None,
                completed_at: Some(now),
                agent_message_id: None,
            },
            phase: "completed".to_string(),
            fork_point_status: None,
        },
    };
    let greeting_json = serde_json::to_string(&greeting_row).expect("serialize greeting");
    sqlx::query(
        "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
         VALUES (?, 2, ?, 1, ?)",
    )
    .bind(conv_id)
    .bind(&greeting_row.row_id)
    .bind(&greeting_json)
    .execute(&harness.bots.pool)
    .await
    .expect("insert greeting row");

    let preview =
        extract_latest_conversation_message_preview(&harness.bots.pool, conv_id).await;
    assert_eq!(
        preview.map(|(text, _)| text),
        Some("Hi! I'm Nova. What should we tackle first?".to_string())
    );
}

#[tokio::test]
async fn group_conversation_is_isolated_from_bot_dm_and_excluded_from_dm_sessions() {
    use api_types::bot_v2::CreateBotRequest;
    use bots::group::CreateGroupSpaceV2Input;

    let harness = build_bot_host_test_harness().await;
    let bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Iso Bot".to_string(),
            slug: Some("iso-bot".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");

    let group = harness
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Iso Squad".to_string(),
            slug: Some("iso-squad".to_string()),
            governance_mode: GroupGovernanceMode::PeerRoundRobin,
            tag_hue: None,
            charter_markdown: None,
            members: vec![],
        })
        .await
        .expect("create group");

    let dm_conv = harness
        .bots
        .ensure_bot_chat(&bot.id)
        .await
        .expect("ensure DM chat");
    let group_conv_first = harness
        .bots
        .ensure_bot_group_chat(&group.group.id, &bot.id)
        .await
        .expect("ensure group chat");
    let group_conv_second = harness
        .bots
        .ensure_bot_group_chat(&group.group.id, &bot.id)
        .await
        .expect("ensure group chat idempotent");

    assert_ne!(
        dm_conv.conversation_id, group_conv_first.conversation_id,
        "group conversation must be strictly isolated from 1-on-1 DM conversation"
    );
    assert_eq!(
        group_conv_first.conversation_id, group_conv_second.conversation_id,
        "ensure_bot_group_chat must be idempotent per (group_id, bot_id)"
    );

    let expected_key = format!("{GROUP_CHAT_CONV_KEY_PREFIX}{}:{}", group.group.id, bot.id);
    let mapping =
        get_migration_mapping(&harness.bots.pool, MigrationEntityKind::Run, &expected_key)
            .await
            .expect("query migration mapping")
            .expect("group_chat_conv mapping persisted");
    assert_eq!(
        mapping.primary_conversation_id.as_deref(),
        Some(group_conv_first.conversation_id.as_str())
    );

    let dm_sessions = harness
        .bots
        .list_bot_chat_sessions(&bot.id)
        .await
        .expect("list DM sessions");
    assert_eq!(dm_sessions.len(), 1);
    assert_eq!(dm_sessions[0].conversation_id, dm_conv.conversation_id);
    assert!(
        dm_sessions
            .iter()
            .all(|s| s.conversation_id != group_conv_first.conversation_id),
        "DM session list must never leak isolated group conversations"
    );
}

#[tokio::test]
async fn sequential_group_round_dispatches_single_seat_advances_on_pass_and_handoff() {
    use agents::{ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole};
    use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
    use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

    let harness = build_bot_host_test_harness().await;

    let alpha = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Alpha".to_string(),
            slug: Some("alpha".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create alpha");
    let beta = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Beta".to_string(),
            slug: Some("beta".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create beta");
    let boss = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Boss".to_string(),
            slug: Some("boss".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create boss");

    let detail = harness
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Seq Squad".to_string(),
            slug: Some("seq-squad".to_string()),
            governance_mode: GroupGovernanceMode::PeerRoundRobin,
            tag_hue: None,
            charter_markdown: Some("# Charter\nBe concise.".to_string()),
            members: vec![
                GroupMemberAssignment {
                    bot_id: alpha.id.clone(),
                    role: GroupMemberRole::Member,
                },
                GroupMemberAssignment {
                    bot_id: beta.id.clone(),
                    role: GroupMemberRole::Member,
                },
                GroupMemberAssignment {
                    bot_id: boss.id.clone(),
                    role: GroupMemberRole::Supervisor,
                },
            ],
        })
        .await
        .expect("create group");
    let group_id = detail.group.id.clone();

    // Pre-verify DM conversations remain untouched throughout the group round
    let alpha_dm = harness.bots.ensure_bot_chat(&alpha.id).await.expect("alpha dm");
    let beta_dm = harness.bots.ensure_bot_chat(&beta.id).await.expect("beta dm");

    // 1. Broadcast `@all`: must dispatch ONLY the first active seat initially (NOT all 3 concurrently!)
    let sent = harness
        .bots
        .send_group_chat_message(&group_id, "@all please triage", Some("Tester"))
        .await
        .expect("send_group_chat_message");
    assert_eq!(sent.routed_bot_ids.len(), 3);
    assert_eq!(
        sent.dispatched_turns.len(),
        1,
        "sequential scheduler must dispatch ONLY the first active seat initially"
    );
    let first_turn = &sent.dispatched_turns[0];
    assert_ne!(
        first_turn.conversation_id, alpha_dm.conversation_id,
        "group turn must use isolated group conversation, not alpha DM"
    );
    assert_ne!(
        first_turn.conversation_id, beta_dm.conversation_id,
        "group turn must use isolated group conversation, not beta DM"
    );

    // Verify persisted round_robin_cursor reloads even after clearing in-memory cache
    let persisted_cursor = harness.bots.load_group_round_robin_cursor(&group_id).await;
    if let Ok(mut map) = harness.bots.group_round_cursors.lock() {
        map.clear();
    }
    assert_eq!(
        harness.bots.load_group_round_robin_cursor(&group_id).await,
        persisted_cursor
    );

    let helper_insert_reply = |pool: SqlitePool, conv_id: Uuid, turn_id: Uuid, sort_idx: i64, text: String| async move {
        let now = Utc::now();
        let row = TimelineRow {
            row_id: turn_id.to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: turn_id.to_string(),
                    role: TurnRole::Assistant,
                    blocks: vec![ContentBlock::Text { text }],
                    timestamp: now,
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: Some(now),
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };
        let row_json = serde_json::to_string(&row).expect("serialize reply row");
        sqlx::query(
            "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
             VALUES (?, ?, ?, 1, ?)",
        )
        .bind(conv_id)
        .bind(sort_idx)
        .bind(&row.row_id)
        .bind(&row_json)
        .execute(&pool)
        .await
        .expect("insert assistant reply row");
    };

    // 2. Seat 0 replies `[PASS]` -> scheduler advances cleanly to seat 1
    let active_slot_0 = harness
        .bots
        .active_group_rounds
        .read()
        .await
        .get(&group_id)
        .and_then(|s| s.active_slot.clone())
        .expect("active slot 0");
    let turn_0_id = active_slot_0.turn_id.unwrap_or_else(Uuid::new_v4);
    helper_insert_reply(
        harness.bots.pool.clone(),
        active_slot_0.conversation_id,
        turn_0_id,
        100,
        "[PASS]".to_string(),
    )
    .await;
    harness
        .bots
        .handle_group_round_after_turn_event(&AfterTurnEvent {
            conversation_id: active_slot_0.conversation_id,
            turn_id: turn_0_id,
            status: "completed".to_string(),
            stop_reason: None,
            error_message: None,
        })
        .await;

    let messages_after_seat_0 = harness
        .bots
        .list_group_chat_messages(&group_id, Some(10))
        .await
        .expect("list group messages");
    assert_eq!(messages_after_seat_0.len(), 1);
    assert_eq!(
        messages_after_seat_0[0].dispatched_turns.len(),
        2,
        "persisted GroupMessageRecord must record seat 1 after seat 0 [PASS]"
    );

    // 3. Seat 1 replies with substantive content -> advances to seat 2 (and records prior reply)
    let active_slot_1 = harness
        .bots
        .active_group_rounds
        .read()
        .await
        .get(&group_id)
        .and_then(|s| s.active_slot.clone())
        .expect("active slot 1");
    assert_ne!(active_slot_1.bot_id, active_slot_0.bot_id);
    let turn_1_id = active_slot_1.turn_id.unwrap_or_else(Uuid::new_v4);
    helper_insert_reply(
        harness.bots.pool.clone(),
        active_slot_1.conversation_id,
        turn_1_id,
        101,
        "Investigated logs; handing over to next seat.".to_string(),
    )
    .await;
    harness
        .bots
        .handle_group_round_after_turn_event(&AfterTurnEvent {
            conversation_id: active_slot_1.conversation_id,
            turn_id: turn_1_id,
            status: "completed".to_string(),
            stop_reason: None,
            error_message: None,
        })
        .await;

    let messages_after_seat_1 = harness
        .bots
        .list_group_chat_messages(&group_id, Some(10))
        .await
        .expect("list group messages");
    assert_eq!(messages_after_seat_1[0].dispatched_turns.len(), 3);

    // 4. Seat 2 replies with `@alpha` handoff -> starts NextRoundStarted targeting alpha
    let active_slot_2 = harness
        .bots
        .active_group_rounds
        .read()
        .await
        .get(&group_id)
        .and_then(|s| s.active_slot.clone())
        .expect("active slot 2");
    let turn_2_id = active_slot_2.turn_id.unwrap_or_else(Uuid::new_v4);
    helper_insert_reply(
        harness.bots.pool.clone(),
        active_slot_2.conversation_id,
        turn_2_id,
        102,
        "Please double-check @alpha".to_string(),
    )
    .await;
    harness
        .bots
        .handle_group_round_after_turn_event(&AfterTurnEvent {
            conversation_id: active_slot_2.conversation_id,
            turn_id: turn_2_id,
            status: "completed".to_string(),
            stop_reason: None,
            error_message: None,
        })
        .await;

    let active_slot_3 = harness
        .bots
        .active_group_rounds
        .read()
        .await
        .get(&group_id)
        .and_then(|s| s.active_slot.clone())
        .expect("handoff active slot 3");
    assert_eq!(
        active_slot_3.bot_id, alpha.id,
        "bot-to-bot @alpha mention must start NextRoundStarted targeting alpha"
    );
    assert_eq!(active_slot_3.round_number, 2);

    // 5. Alpha finishes with no @mentions -> round completes and active state is cleaned up
    let turn_3_id = active_slot_3.turn_id.unwrap_or_else(Uuid::new_v4);
    helper_insert_reply(
        harness.bots.pool.clone(),
        active_slot_3.conversation_id,
        turn_3_id,
        103,
        "Verified and resolved.".to_string(),
    )
    .await;
    harness
        .bots
        .handle_group_round_after_turn_event(&AfterTurnEvent {
            conversation_id: active_slot_3.conversation_id,
            turn_id: turn_3_id,
            status: "completed".to_string(),
            stop_reason: None,
            error_message: None,
        })
        .await;

    assert!(
        !harness
            .bots
            .active_group_rounds
            .read()
            .await
            .contains_key(&group_id),
        "completed group round must be cleaned up from active_group_rounds"
    );
}

#[tokio::test]
async fn sequential_group_round_enforces_chain_limit_and_escalates_to_supervisor() {
    use agents::{ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole};
    use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
    use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

    let harness = build_bot_host_test_harness().await;

    let alpha = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Alpha".to_string(),
            slug: Some("alpha".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create alpha");
    let beta = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Beta".to_string(),
            slug: Some("beta".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create beta");
    let boss = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Boss".to_string(),
            slug: Some("boss".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create boss");

    let detail = harness
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Chain Squad".to_string(),
            slug: Some("chain-squad".to_string()),
            governance_mode: GroupGovernanceMode::SupervisorLed,
            tag_hue: None,
            charter_markdown: None,
            members: vec![
                GroupMemberAssignment {
                    bot_id: alpha.id.clone(),
                    role: GroupMemberRole::Member,
                },
                GroupMemberAssignment {
                    bot_id: beta.id.clone(),
                    role: GroupMemberRole::Member,
                },
                GroupMemberAssignment {
                    bot_id: boss.id.clone(),
                    role: GroupMemberRole::Supervisor,
                },
            ],
        })
        .await
        .expect("create group");
    let group_id = detail.group.id.clone();

    // Start directly on `@alpha`, then ping-pong `@beta` <-> `@alpha` until chain_limit triggers escalation to Boss
    harness
        .bots
        .send_group_chat_message(&group_id, "@alpha start ping-pong", Some("Tester"))
        .await
        .expect("send initial mention");

    let mut escalated_to_boss = false;
    for step in 0..8_i64 {
        let slot = harness
            .bots
            .active_group_rounds
            .read()
            .await
            .get(&group_id)
            .and_then(|s| s.active_slot.clone())
            .expect("active slot during chain");

        if slot.bot_id == boss.id {
            escalated_to_boss = true;
            // Boss closes out the escalated round cleanly
            let turn_id = slot.turn_id.unwrap_or_else(Uuid::new_v4);
            let now = Utc::now();
            let row = TimelineRow {
                row_id: turn_id.to_string(),
                revision: 1,
                row: ConversationTimelineRow::MessageTurn {
                    turn: MessageTurn {
                        id: turn_id.to_string(),
                        role: TurnRole::Assistant,
                        blocks: vec![ContentBlock::Text {
                            text: "Supervisor decision: stop ping-pong and ship.".to_string(),
                        }],
                        timestamp: now,
                        usage: None,
                        duration_ms: None,
                        model: None,
                        completed_at: Some(now),
                        agent_message_id: None,
                    },
                    phase: "completed".to_string(),
                    fork_point_status: None,
                },
            };
            sqlx::query(
                "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
                 VALUES (?, ?, ?, 1, ?)",
            )
            .bind(slot.conversation_id)
            .bind(200 + step)
            .bind(&row.row_id)
            .bind(serde_json::to_string(&row).expect("serialize row"))
            .execute(&harness.bots.pool)
            .await
            .expect("insert boss reply");

            harness
                .bots
                .handle_group_round_after_turn_event(&AfterTurnEvent {
                    conversation_id: slot.conversation_id,
                    turn_id,
                    status: "completed".to_string(),
                    stop_reason: None,
                    error_message: None,
                })
                .await;
            break;
        }

        let handoff_reply = if slot.bot_id == alpha.id {
            "Your turn @beta"
        } else {
            "Back to you @alpha"
        };
        let turn_id = slot.turn_id.unwrap_or_else(Uuid::new_v4);
        let now = Utc::now();
        let row = TimelineRow {
            row_id: turn_id.to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: turn_id.to_string(),
                    role: TurnRole::Assistant,
                    blocks: vec![ContentBlock::Text {
                        text: handoff_reply.to_string(),
                    }],
                    timestamp: now,
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: Some(now),
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };
        sqlx::query(
            "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
             VALUES (?, ?, ?, 1, ?)",
        )
        .bind(slot.conversation_id)
        .bind(200 + step)
        .bind(&row.row_id)
        .bind(serde_json::to_string(&row).expect("serialize row"))
        .execute(&harness.bots.pool)
        .await
        .expect("insert handoff reply");

        harness
            .bots
            .handle_group_round_after_turn_event(&AfterTurnEvent {
                conversation_id: slot.conversation_id,
                turn_id,
                status: "completed".to_string(),
                stop_reason: None,
                error_message: None,
            })
            .await;
    }

    assert!(
        escalated_to_boss,
        "ping-pong @mention chain must hit chain_limit and escalate to Supervisor Boss"
    );
    assert!(
        !harness
            .bots
            .active_group_rounds
            .read()
            .await
            .contains_key(&group_id),
        "escalated round must clean up after supervisor concludes"
    );
}

#[tokio::test]
async fn switch_bot_chat_session_rejects_cross_bot_and_group_sessions_and_allows_own() {
    use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
    use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

    let harness = build_bot_host_test_harness().await;

    let bot_a = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Bot Alpha".to_string(),
            slug: Some("bot-alpha-own".to_string()),
            avatar_json: None,
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            is_supervisor: None,
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot_a");

    let bot_b = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Bot Beta".to_string(),
            slug: Some("bot-beta-own".to_string()),
            avatar_json: None,
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            is_supervisor: None,
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot_b");

    let a_dm_1 = harness
        .bots
        .ensure_bot_chat(&bot_a.id)
        .await
        .expect("ensure bot_a dm 1");
    let a_dm_2 = harness
        .bots
        .new_bot_chat_session(&bot_a.id)
        .await
        .expect("new bot_a dm 2");
    assert_ne!(a_dm_1.conversation_id, a_dm_2.conversation_id);

    let b_dm = harness
        .bots
        .ensure_bot_chat(&bot_b.id)
        .await
        .expect("ensure bot_b dm");

    let group = harness
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Ownership Group".to_string(),
            slug: None,
            governance_mode: GroupGovernanceMode::PeerRoundRobin,
            tag_hue: None,
            charter_markdown: None,
            members: vec![GroupMemberAssignment {
                bot_id: bot_a.id.clone(),
                role: GroupMemberRole::Member,
            }],
        })
        .await
        .expect("create group");
    let a_group_conv = harness
        .bots
        .ensure_bot_group_chat(&group.group.id, &bot_a.id)
        .await
        .expect("ensure bot_a group chat");

    // 1. Cross-bot switch must be rejected.
    let cross_err = harness
        .bots
        .switch_bot_chat_session(&bot_a.id, &b_dm.conversation_id)
        .await
        .expect_err("switching bot_a to bot_b DM must fail");
    assert!(
        matches!(cross_err, BotError::InvalidInput(_)),
        "expected InvalidInput for cross-bot switch, got {cross_err:?}"
    );

    // 2. Switching DM to a group chat conversation must be rejected.
    let group_err = harness
        .bots
        .switch_bot_chat_session(&bot_a.id, &a_group_conv.conversation_id)
        .await
        .expect_err("switching bot_a DM to group conversation must fail");
    assert!(
        matches!(group_err, BotError::InvalidInput(_)),
        "expected InvalidInput for group conversation switch, got {group_err:?}"
    );

    // 3. Switching back to bot_a's own earlier DM session must succeed.
    let switched = harness
        .bots
        .switch_bot_chat_session(&bot_a.id, &a_dm_1.conversation_id)
        .await
        .expect("switching back to own DM session must succeed");
    assert_eq!(switched.conversation_id, a_dm_1.conversation_id);
}

#[tokio::test]
async fn inspect_conversation_returns_pending_permission_and_pending_question_ids() {
    use agents::conversation::ConversationQuestionRequest;
    use api_types::bot_v2::CreateBotRequest;

    let harness = build_bot_host_test_harness().await;
    let bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Inspector Bot".to_string(),
            slug: Some("inspector-bot".to_string()),
            avatar_json: None,
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            is_supervisor: None,
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");

    let chat = harness
        .bots
        .ensure_bot_chat(&bot.id)
        .await
        .expect("ensure chat session");
    let conv_uuid = Uuid::parse_str(&chat.conversation_id).expect("parse conv uuid");
    let turn_id = Uuid::new_v4();

    // Insert blocked turn + pending permission in conversation_permissions.
    sqlx::query(
        "INSERT INTO conversation_turns (id, conversation_id, ordinal, role, status)
         VALUES (?, ?, 1, 'user_prompt', 'blocked')",
    )
    .bind(turn_id)
    .bind(conv_uuid)
    .execute(&harness.bots.pool)
    .await
    .expect("insert blocked turn");

    let perm_row_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO conversation_permissions
            (id, conversation_id, turn_id, permission_id, title, details_json, options_json, status)
         VALUES (?, ?, ?, ?, ?, ?, ?, 'pending')",
    )
    .bind(perm_row_id)
    .bind(conv_uuid)
    .bind(turn_id)
    .bind("perm_exec_shell_42")
    .bind("Allow shell command")
    .bind(
        json!({
            "toolName": "bash_exec",
            "reason": "Need to run cargo check"
        })
        .to_string(),
    )
    .bind(json!(["allow_once", "deny"]).to_string())
    .execute(&harness.bots.pool)
    .await
    .expect("insert pending permission");

    // Insert pending QuestionRequest side row in conversation_timeline_rows.
    let asked_at = Utc::now();
    let q_row = TimelineRow {
        row_id: "question:q_deploy_env_99".to_string(),
        revision: 1,
        row: ConversationTimelineRow::QuestionRequest {
            request: ConversationQuestionRequest {
                question_id: "q_deploy_env_99".to_string(),
                prompt: "Deploy to staging or production?".to_string(),
                options: vec!["staging".to_string(), "production".to_string()],
                asked_at: Some(asked_at),
                schema: None,
            },
            response: None,
        },
    };
    sqlx::query(
        "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
         VALUES (?, 5, ?, 1, ?)",
    )
    .bind(conv_uuid)
    .bind(&q_row.row_id)
    .bind(serde_json::to_string(&q_row).expect("serialize question row"))
    .execute(&harness.bots.pool)
    .await
    .expect("insert question side row");

    let adapter = ServerWorkerExecutionAdapter::new(
        harness.bots.pool.clone(),
        harness.bots.conversations.clone(),
        harness._temp.path().to_path_buf(),
    );
    let (_messages, pending) = adapter
        .inspect_conversation(&chat.conversation_id, None)
        .await
        .expect("inspect_conversation");

    let pending = pending.expect("expected pending payload");
    assert_eq!(pending["permissionId"], "perm_exec_shell_42");
    assert_eq!(pending["questionId"], "q_deploy_env_99");
    assert_eq!(
        pending["pendingPermission"]["permissionId"],
        "perm_exec_shell_42"
    );
    assert_eq!(pending["pendingPermission"]["toolName"], "bash_exec");
    assert_eq!(
        pending["pendingPermission"]["reason"],
        "Need to run cargo check"
    );
    assert_eq!(
        pending["pendingQuestion"]["questionId"],
        "q_deploy_env_99"
    );
    assert_eq!(
        pending["pendingQuestion"]["prompt"],
        "Deploy to staging or production?"
    );
    assert_eq!(
        pending["pendingQuestion"]["options"],
        json!(["staging", "production"])
    );
}

#[tokio::test]
async fn connector_offer_persistence_decide_cleanup_and_mcp_validation() {
    use api_types::bot_v2::CreateBotRequest;

    let harness = build_bot_host_test_harness().await;
    let bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Offer Bot".to_string(),
            slug: Some("offer-bot".to_string()),
            avatar_json: None,
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            is_supervisor: None,
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");

    let offer_incomplete = BotConnectorOfferRecord {
        offer_id: "offer_mcp_1".to_string(),
        bot_id: bot.id.clone(),
        connector_kind: ConnectorBindingKind::McpServer,
        name: "GitHub MCP".to_string(),
        summary: "Read repository issues".to_string(),
        suggested_config: Some(json!({})),
        provider: Some("github".to_string()),
        suggested_binding_id: Some("github-mcp".to_string()),
        suggested_account_id: None,
        suggested_allowed_tools: vec!["list_issues".to_string()],
        inheritable_by_workers: true,
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        origin: None,
    };
    harness
        .bots
        .persist_connector_offer(offer_incomplete)
        .await
        .expect("persist offer 1");

    let listed = harness
        .bots
        .list_connector_offers(&bot.id)
        .await
        .expect("list offers");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].offer_id, "offer_mcp_1");

    // Accepting an MCP offer with neither endpointUrl nor stdio command must fail cleanly
    // and leave the offer persisted so the owner can retry with transport details.
    let invalid_err = harness
        .bots
        .decide_connector_offer(
            &bot.id,
            "offer_mcp_1",
            "accept",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .expect_err("accepting incomplete mcp_server offer must error");
    assert!(matches!(invalid_err, BotError::InvalidInput(_)));
    assert_eq!(
        harness
            .bots
            .list_connector_offers(&bot.id)
            .await
            .expect("list offers after failed accept")
            .len(),
        1
    );

    // Accepting with an explicit endpointUrl override creates an enabled binding and removes the offer.
    let accepted = harness
        .bots
        .decide_connector_offer(
            &bot.id,
            "offer_mcp_1",
            "accept",
            None,
            None,
            None,
            Some("https://mcp.github.example/sse".to_string()),
            None,
            None,
            None,
        )
        .await
        .expect("accept offer with endpointUrl");
    assert_eq!(accepted.decision, "accept");
    assert!(!accepted.needs_configuration);
    let binding = accepted.binding.expect("binding created on accept");
    assert_eq!(binding.binding_id, "github-mcp");
    assert!(binding.enabled);
    assert_eq!(
        binding.config_json["endpoint"],
        "https://mcp.github.example/sse"
    );
    assert_eq!(
        binding.config_json["endpointUrl"],
        "https://mcp.github.example/sse"
    );
    assert!(
        harness
            .bots
            .list_connector_offers(&bot.id)
            .await
            .expect("list offers after accept")
            .is_empty(),
        "accepted offer must be removed from persisted storage"
    );

    // Persist a second offer and dismiss it — must remove without creating a binding.
    let offer_dismiss = BotConnectorOfferRecord {
        offer_id: "offer_mcp_2".to_string(),
        bot_id: bot.id.clone(),
        connector_kind: ConnectorBindingKind::McpServer,
        name: "Linear MCP".to_string(),
        summary: "Track issues".to_string(),
        suggested_config: Some(json!({ "url": "https://mcp.linear.example" })),
        provider: Some("linear".to_string()),
        suggested_binding_id: Some("linear-mcp".to_string()),
        suggested_account_id: None,
        suggested_allowed_tools: vec![],
        inheritable_by_workers: false,
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        origin: None,
    };
    harness
        .bots
        .persist_connector_offer(offer_dismiss)
        .await
        .expect("persist offer 2");

    let dismissed = harness
        .bots
        .decide_connector_offer(
            &bot.id,
            "offer_mcp_2",
            "dismiss",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .expect("dismiss offer 2");
    assert_eq!(dismissed.decision, "dismiss");
    assert!(dismissed.binding.is_none());
    assert!(
        harness
            .bots
            .list_connector_offers(&bot.id)
            .await
            .expect("list offers after dismiss")
            .is_empty()
    );
    let bindings = harness
        .bots
        .connectors
        .list_bindings(ConnectorOwnerKind::Bot, &bot.id)
        .await
        .expect("list bindings");
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].binding_id, "github-mcp");

    // Persist an offer whose suggested_config only provides `endpointUrl` and accept without overrides.
    let offer_camel = BotConnectorOfferRecord {
        offer_id: "offer_mcp_camel".to_string(),
        bot_id: bot.id.clone(),
        connector_kind: ConnectorBindingKind::McpServer,
        name: "Notion MCP".to_string(),
        summary: "Query docs".to_string(),
        suggested_config: Some(json!({ "endpointUrl": "https://mcp.notion.example/sse" })),
        provider: Some("notion".to_string()),
        suggested_binding_id: Some("notion-mcp".to_string()),
        suggested_account_id: None,
        suggested_allowed_tools: vec![],
        inheritable_by_workers: false,
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        origin: None,
    };
    harness
        .bots
        .persist_connector_offer(offer_camel)
        .await
        .expect("persist camel offer");
    let accepted_camel = harness
        .bots
        .decide_connector_offer(
            &bot.id,
            "offer_mcp_camel",
            "accept",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .expect("accept offer with suggested endpointUrl");
    let camel_binding = accepted_camel.binding.expect("camel binding");
    assert_eq!(
        camel_binding.config_json["endpoint"],
        "https://mcp.notion.example/sse"
    );

    // Persist an offer and accept it with a stdio config_json override (stripping inherited endpointUrl).
    let offer_stdio = BotConnectorOfferRecord {
        offer_id: "offer_mcp_stdio".to_string(),
        bot_id: bot.id.clone(),
        connector_kind: ConnectorBindingKind::McpServer,
        name: "Local Stdio MCP".to_string(),
        summary: "Run local stdio tool".to_string(),
        suggested_config: Some(json!({ "endpointUrl": "https://stale.example/sse" })),
        provider: Some("local-stdio".to_string()),
        suggested_binding_id: Some("local-stdio".to_string()),
        suggested_account_id: None,
        suggested_allowed_tools: vec![],
        inheritable_by_workers: false,
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        origin: None,
    };
    harness
        .bots
        .persist_connector_offer(offer_stdio)
        .await
        .expect("persist stdio offer");
    let accepted_stdio = harness
        .bots
        .decide_connector_offer(
            &bot.id,
            "offer_mcp_stdio",
            "accept",
            None,
            None,
            None,
            None,
            Some(json!({
                "transport": "stdio",
                "command": "npx",
                "args": ["-y", "@modelcontextprotocol/server-filesystem"]
            })),
            None,
            None,
        )
        .await
        .expect("accept offer with stdio config_json override");
    let stdio_binding = accepted_stdio.binding.expect("stdio binding");
    assert_eq!(stdio_binding.config_json["transport"], "stdio");
    assert_eq!(stdio_binding.config_json["command"], "npx");
    assert!(stdio_binding.config_json.get("endpoint").is_none());
    assert!(stdio_binding.config_json.get("endpointUrl").is_none());
}

#[tokio::test]
async fn group_home_files_and_isolated_usage_summary() {
    use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
    use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

    let harness = build_bot_host_test_harness().await;

    let alpha = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Alpha".to_string(),
            slug: Some("alpha-usage".to_string()),
            avatar_json: None,
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            is_supervisor: None,
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create alpha");
    let beta = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Beta".to_string(),
            slug: Some("beta-usage".to_string()),
            avatar_json: None,
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            is_supervisor: None,
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create beta");

    let group = harness
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Usage & Home Squad".to_string(),
            slug: None,
            governance_mode: GroupGovernanceMode::PeerRoundRobin,
            tag_hue: None,
            charter_markdown: None,
            members: vec![
                GroupMemberAssignment {
                    bot_id: alpha.id.clone(),
                    role: GroupMemberRole::Lead,
                },
                GroupMemberAssignment {
                    bot_id: beta.id.clone(),
                    role: GroupMemberRole::Member,
                },
            ],
        })
        .await
        .expect("create group");
    let group_id = group.group.id.clone();

    // 1. Group Home file list / write / read / path-traversal / expected_sha256 check
    let written = harness
        .bots
        .write_group_home_file(
            &group_id,
            "collection/runbook.md",
            "# Incident Runbook\nCheck metrics first.\n",
            None,
        )
        .await
        .expect("write group home file");
    assert_eq!(written.relative_path, "collection/runbook.md");

    let read_back = harness
        .bots
        .read_group_home_file(&group_id, "collection/runbook.md")
        .await
        .expect("read group home file");
    assert_eq!(read_back.content, written.content);
    assert_eq!(read_back.sha256, written.sha256);

    let entries = harness
        .bots
        .list_group_home_files(&group_id, Some("collection"))
        .await
        .expect("list group home files");
    assert!(
        entries
            .iter()
            .any(|e| e.relative_path == "collection/runbook.md")
    );

    let traversal_err = harness
        .bots
        .write_group_home_file(&group_id, "../escape.txt", "nope", None)
        .await
        .expect_err("path traversal must be rejected");
    assert!(matches!(traversal_err, BotError::PathTraversal(_)));

    let sha_err = harness
        .bots
        .write_group_home_file(
            &group_id,
            "collection/runbook.md",
            "overwrite",
            Some("deadbeef"),
        )
        .await
        .expect_err("mismatched expected_sha256 must fail");
    assert!(matches!(sha_err, BotError::GuardRejected { .. }));

    // 2. Group Usage Summary strictly isolated from 1-on-1 DM tokens
    let alpha_dm = harness
        .bots
        .ensure_bot_chat(&alpha.id)
        .await
        .expect("alpha dm");
    let beta_dm = harness
        .bots
        .ensure_bot_chat(&beta.id)
        .await
        .expect("beta dm");
    let alpha_group_chat = harness
        .bots
        .ensure_bot_group_chat(&group_id, &alpha.id)
        .await
        .expect("alpha group chat");
    let beta_group_chat = harness
        .bots
        .ensure_bot_group_chat(&group_id, &beta.id)
        .await
        .expect("beta group chat");

    let mut conn = harness.bots.pool.acquire().await.expect("acquire sqlite conn");
    for (conv_str, input_toks, output_toks, total_toks, turn_total) in [
        (&alpha_dm.conversation_id, 50_000_i64, 49_999_i64, 99_999_i64, 7_i64),
        (&beta_dm.conversation_id, 40_000_i64, 10_000_i64, 50_000_i64, 5_i64),
        (&alpha_group_chat.conversation_id, 100_i64, 50_i64, 150_i64, 2_i64),
        (&beta_group_chat.conversation_id, 200_i64, 80_i64, 280_i64, 1_i64),
    ] {
        let conv_uuid = Uuid::parse_str(conv_str).expect("parse conv uuid");
        ConversationUsageSnapshotRecord::upsert(
            &mut conn,
            &ConversationUsageSnapshotRecord {
                conversation_id: conv_uuid,
                last_sequence: 1,
                protocol_input_tokens: Some(input_toks),
                protocol_output_tokens: Some(output_toks),
                protocol_cache_write_tokens: None,
                protocol_cache_read_tokens: None,
                protocol_total_tokens: Some(total_toks),
                context_used: None,
                context_window_max: None,
                protocol_cost_amount: None,
                protocol_cost_currency: None,
                model: Some("claude-sonnet-4-5".to_string()),
                last_usage_at: None,
            },
        )
        .await
        .expect("upsert usage snapshot");
        for ordinal in 1..=turn_total {
            sqlx::query(
                "INSERT INTO conversation_turns (id, conversation_id, ordinal, status)
                 VALUES (?, ?, ?, 'completed')",
            )
            .bind(Uuid::new_v4())
            .bind(conv_uuid)
            .bind(ordinal)
            .execute(&mut *conn)
            .await
            .expect("insert conversation turn");
        }
    }
    drop(conn);

    let summary = harness
        .bots
        .group_usage_summary(&group_id)
        .await
        .expect("group_usage_summary");
    assert_eq!(summary.group_id, group_id);
    assert_eq!(summary.total_input_tokens, 300);
    assert_eq!(summary.total_output_tokens, 130);
    assert_eq!(summary.total_tokens, 430);
    assert_eq!(summary.members.len(), 2);
    let alpha_usage = summary
        .members
        .iter()
        .find(|m| m.bot_id == alpha.id)
        .expect("alpha member usage");
    assert_eq!(alpha_usage.input_tokens, 100);
    assert_eq!(alpha_usage.output_tokens, 50);
    assert_eq!(alpha_usage.total_tokens, 150);
    assert_eq!(alpha_usage.turn_count, 2);
    let beta_usage = summary
        .members
        .iter()
        .find(|m| m.bot_id == beta.id)
        .expect("beta member usage");
    assert_eq!(beta_usage.turn_count, 1);
}

#[tokio::test]
async fn global_default_agent_fallback_and_archived_guards() {
    use api_types::bot_v2::{CreateBotRequest, GroupMemberRole, UpdateBotRequest};
    use bots::group::{
        CreateGroupSpaceV2Input, GroupMemberAssignment, UpdateGroupSpaceV2Input,
    };

    let harness = build_bot_host_test_harness().await;

    // Global default agent fallback when default_agent_id is None
    harness
        .bots
        .set_global_default_agent(Some(AgentId::parse("codex").expect("parse codex")));
    assert_eq!(
        harness
            .bots
            .resolve_effective_agent_id(None)
            .expect("fallback to global default")
            .as_str(),
        "codex"
    );
    assert_eq!(
        harness
            .bots
            .resolve_effective_agent_id(Some("claude_code"))
            .expect("explicit override wins")
            .as_str(),
        "claude_code"
    );

    // Archived Bot guard in send_bot_chat_message
    let bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Archivable Bot".to_string(),
            slug: Some("archivable-bot".to_string()),
            avatar_json: None,
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            is_supervisor: None,
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");

    harness
        .bots
        .homes
        .update_bot(
            &bot.id,
            UpdateBotRequest {
                status: Some(BotStatus::Archived),
                ..Default::default()
            },
        )
        .await
        .expect("archive bot");

    let bot_err = harness
        .bots
        .send_bot_chat_message(&bot.id, "hello archived bot", "local_desktop")
        .await
        .expect_err("sending to archived bot must fail");
    assert!(
        matches!(bot_err, BotError::InvalidInput(ref msg) if msg.to_ascii_lowercase().contains("archived")),
        "expected archived InvalidInput error, got {bot_err:?}"
    );

    // Archived Group guard in send_group_chat_message
    let active_bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Group Member".to_string(),
            slug: Some("group-member-arch".to_string()),
            avatar_json: None,
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            is_supervisor: None,
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create active bot");

    let group = harness
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Archivable Group".to_string(),
            slug: None,
            governance_mode: GroupGovernanceMode::PeerRoundRobin,
            tag_hue: None,
            charter_markdown: None,
            members: vec![GroupMemberAssignment {
                bot_id: active_bot.id.clone(),
                role: GroupMemberRole::Lead,
            }],
        })
        .await
        .expect("create group");
    harness
        .bots
        .groups
        .update_group(
            &group.group.id,
            UpdateGroupSpaceV2Input {
                status: Some(BotStatus::Archived),
                ..Default::default()
            },
        )
        .await
        .expect("archive group");

    let group_err = harness
        .bots
        .send_group_chat_message(&group.group.id, "hello archived group", None)
        .await
        .expect_err("sending to archived group must fail");
    assert!(
        matches!(group_err, BotError::InvalidInput(ref msg) if msg.to_ascii_lowercase().contains("archived")),
        "expected archived InvalidInput error for group, got {group_err:?}"
    );
}

#[tokio::test]
async fn paused_and_archived_group_and_member_guards() {
    use api_types::bot_v2::{CreateBotRequest, GroupMemberRole, UpdateBotRequest};
    use bots::group::{
        CreateGroupSpaceV2Input, GroupMemberAssignment, UpdateGroupSpaceV2Input,
    };

    let harness = build_bot_host_test_harness().await;

    // Startup bootstrap must seed global_default_agent from deployment config.
    assert!(
        harness.bots.global_default_agent().is_some(),
        "BotRuntime global_default_agent must be initialized at startup"
    );

    let active_bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Active Seat".to_string(),
            slug: Some("active-seat".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create active bot");
    let paused_bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Paused Seat".to_string(),
            slug: Some("paused-seat".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create paused bot");
    let archived_bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Archived Seat".to_string(),
            slug: Some("archived-seat".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create archived bot");

    let group = harness
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Guarded Squad".to_string(),
            slug: Some("guarded-squad".to_string()),
            governance_mode: GroupGovernanceMode::PeerRoundRobin,
            tag_hue: None,
            charter_markdown: None,
            members: vec![
                GroupMemberAssignment {
                    bot_id: paused_bot.id.clone(),
                    role: GroupMemberRole::Lead,
                },
                GroupMemberAssignment {
                    bot_id: archived_bot.id.clone(),
                    role: GroupMemberRole::Member,
                },
                GroupMemberAssignment {
                    bot_id: active_bot.id.clone(),
                    role: GroupMemberRole::Member,
                },
            ],
        })
        .await
        .expect("create group");

    harness
        .bots
        .homes
        .update_bot(
            &paused_bot.id,
            UpdateBotRequest {
                status: Some(BotStatus::Paused),
                ..Default::default()
            },
        )
        .await
        .expect("pause bot");
    harness
        .bots
        .homes
        .update_bot(
            &archived_bot.id,
            UpdateBotRequest {
                status: Some(BotStatus::Archived),
                ..Default::default()
            },
        )
        .await
        .expect("archive bot");

    // 1. Paused group rejects send_group_chat_message_with_attachments.
    harness
        .bots
        .groups
        .update_group(
            &group.group.id,
            UpdateGroupSpaceV2Input {
                status: Some(BotStatus::Paused),
                ..Default::default()
            },
        )
        .await
        .expect("pause group");
    let paused_err = harness
        .bots
        .send_group_chat_message_with_attachments(
            &group.group.id,
            "@all hello paused group",
            Some("Owner"),
            Vec::new(),
            Vec::new(),
        )
        .await
        .expect_err("sending to paused group must fail");
    assert!(
        matches!(paused_err, BotError::InvalidInput(ref msg) if msg.to_ascii_lowercase().contains("paused")),
        "expected paused InvalidInput error, got {paused_err:?}"
    );

    // 2. Archived group rejects send_group_chat_message_with_attachments.
    harness
        .bots
        .groups
        .update_group(
            &group.group.id,
            UpdateGroupSpaceV2Input {
                status: Some(BotStatus::Archived),
                ..Default::default()
            },
        )
        .await
        .expect("archive group");
    let archived_err = harness
        .bots
        .send_group_chat_message_with_attachments(
            &group.group.id,
            "@all hello archived group",
            Some("Owner"),
            Vec::new(),
            Vec::new(),
        )
        .await
        .expect_err("sending to archived group must fail");
    assert!(
        matches!(archived_err, BotError::InvalidInput(ref msg) if msg.to_ascii_lowercase().contains("archived")),
        "expected archived InvalidInput error, got {archived_err:?}"
    );

    // 3. Active group skips paused/archived member bots and routes only to active_bot.
    harness
        .bots
        .groups
        .update_group(
            &group.group.id,
            UpdateGroupSpaceV2Input {
                status: Some(BotStatus::Active),
                ..Default::default()
            },
        )
        .await
        .expect("reactivate group");
    let sent = harness
        .bots
        .send_group_chat_message_with_attachments(
            &group.group.id,
            "@all status update",
            Some("Owner"),
            Vec::new(),
            Vec::new(),
        )
        .await
        .expect("active group with one active bot should succeed");
    assert_eq!(sent.routed_bot_ids, vec![active_bot.id.clone()]);
    assert_eq!(sent.dispatched_turns.len(), 1);
    assert_eq!(sent.dispatched_turns[0].bot_id, active_bot.id);

    // 4. Direct send_bot_group_chat_turn rejects paused/archived bots.
    let origin = CollaborationSpaceOrigin {
        space_id: group.group.id.clone(),
        thread_kind: "group".to_string(),
        sender_kind: "user".to_string(),
        sender_nickname: "Owner".to_string(),
        sender_conversation_id: None,
        sender_member_id: None,
    };
    let direct_paused_err = harness
        .bots
        .send_bot_group_chat_turn(
            &group.group.id,
            None,
            &paused_bot.id,
            "direct turn to paused bot",
            None,
            Vec::new(),
            Vec::new(),
            origin,
            "group_v2_chat",
        )
        .await
        .expect_err("direct group turn to paused bot must fail");
    assert!(
        matches!(direct_paused_err, BotError::InvalidInput(ref msg) if msg.to_ascii_lowercase().contains("paused")),
        "expected paused bot InvalidInput error, got {direct_paused_err:?}"
    );

    // 5. Active group with NO active member bots remaining rejects with explicit error.
    harness
        .bots
        .homes
        .update_bot(
            &active_bot.id,
            UpdateBotRequest {
                status: Some(BotStatus::Paused),
                ..Default::default()
            },
        )
        .await
        .expect("pause last active bot");
    let no_active_err = harness
        .bots
        .send_group_chat_message_with_attachments(
            &group.group.id,
            "@all anyone home?",
            Some("Owner"),
            Vec::new(),
            Vec::new(),
        )
        .await
        .expect_err("group with no active member bots must fail");
    assert!(
        matches!(no_active_err, BotError::InvalidInput(ref msg) if msg.contains("no active member bots")),
        "expected no active member bots error, got {no_active_err:?}"
    );
}

#[tokio::test]
async fn cleanup_bot_and_group_pulse_rules_cascade_deletes_only_targeted_rules() {
    let harness = build_bot_host_test_harness().await;
    db::models::pulse::ensure_pulse_schema(&harness.bots.pool)
        .await
        .expect("pulse schema");
    let store = db::models::pulse::SqlitePulseStore::new(harness.bots.pool.clone());
    let now = Utc::now().to_rfc3339();

    let make_bot_rule = |id: &str, member_id: &str| db::models::pulse::PulseRuleUpsert {
        id: id.to_string(),
        enabled: true,
        draft_only: false,
        mandate_origin: api_types::pulse::MandateOrigin::ExplicitHuman,
        spec: api_types::pulse::PulseRuleSpec {
            name: format!("Rule {id}"),
            description: None,
            project_id: None,
            workspace_id: None,
            eval_mode: api_types::pulse::PulseEvalMode::Auto,
            orchestrator: api_types::pulse::PresetOrchestratorKind::DirectReflex,
            filter: api_types::pulse::GateFilterAst::default(),
            temporal: None,
            debounce_ms: 0,
            claim_exclusive: false,
            targets: vec![api_types::pulse::PulseTargetSpec::Bot {
                member_id: member_id.to_string(),
                conversation_scope: api_types::pulse::BotConversationScope::FixedPrimary,
                mailbox_policy: api_types::pulse::BotMailboxPolicy::FifoSerial,
                subscribe_thread: false,
                prompt_template: "handle event".to_string(),
                thread_id: None,
            }],
            callback: None,
            task_meta: None,
        },
        webhook_route_id: None,
        next_fire_at: None,
        now: now.clone(),
    };

    let make_group_rule = |id: &str, space_id: &str| db::models::pulse::PulseRuleUpsert {
        id: id.to_string(),
        enabled: true,
        draft_only: false,
        mandate_origin: api_types::pulse::MandateOrigin::ExplicitHuman,
        spec: api_types::pulse::PulseRuleSpec {
            name: format!("Group Rule {id}"),
            description: None,
            project_id: None,
            workspace_id: None,
            eval_mode: api_types::pulse::PulseEvalMode::Auto,
            orchestrator: api_types::pulse::PresetOrchestratorKind::DirectReflex,
            filter: api_types::pulse::GateFilterAst::default(),
            temporal: None,
            debounce_ms: 0,
            claim_exclusive: false,
            targets: vec![api_types::pulse::PulseTargetSpec::Group {
                space_id: space_id.to_string(),
                dispatch_mode: api_types::pulse::GroupDispatchMode::BroadcastLogOnly,
                message_template: "notify group".to_string(),
            }],
            callback: None,
            task_meta: None,
        },
        webhook_route_id: None,
        next_fire_at: None,
        now: now.clone(),
    };

    // Seed built-in + user-created rules for bot-a, plus unrelated bot-b, group-a, group-b.
    let builtin_tidy_id = pulse::MemoryTidyUpAutomationConfig::rule_id_for_bot("bot-a");
    store
        .save_rule(make_bot_rule(&builtin_tidy_id, "bot-a"))
        .await
        .expect("save builtin bot-a rule");
    store
        .save_rule(make_bot_rule("rule-user-bot-a", "bot-a"))
        .await
        .expect("save user bot-a rule");
    store
        .save_rule(make_bot_rule("rule-user-bot-b", "bot-b"))
        .await
        .expect("save user bot-b rule");
    store
        .save_rule(make_group_rule("rule-user-group-a", "grp-a"))
        .await
        .expect("save user group-a rule");
    store
        .save_rule(make_group_rule("rule-user-group-b", "grp-b"))
        .await
        .expect("save user group-b rule");

    let deleted_bot_rules = harness
        .bots
        .cleanup_bot_pulse_rules("bot-a")
        .await
        .expect("cleanup bot-a rules");
    assert_eq!(deleted_bot_rules.len(), 2);
    assert!(deleted_bot_rules.contains(&builtin_tidy_id));
    assert!(deleted_bot_rules.contains(&"rule-user-bot-a".to_string()));
    assert!(store.get_rule(&builtin_tidy_id).await.unwrap().is_none());
    assert!(store.get_rule("rule-user-bot-a").await.unwrap().is_none());
    assert!(store.get_rule("rule-user-bot-b").await.unwrap().is_some());
    assert!(store.get_rule("rule-user-group-a").await.unwrap().is_some());

    let deleted_group_rules = harness
        .bots
        .cleanup_group_pulse_rules("grp-a")
        .await
        .expect("cleanup grp-a rules");
    assert_eq!(deleted_group_rules, vec!["rule-user-group-a".to_string()]);
    assert!(store.get_rule("rule-user-group-a").await.unwrap().is_none());
    assert!(store.get_rule("rule-user-group-b").await.unwrap().is_some());
    assert!(store.get_rule("rule-user-bot-b").await.unwrap().is_some());
}

#[tokio::test]
async fn extract_assistant_reply_for_turn_does_not_leak_prior_round_on_tool_only_turn() {
    let harness = build_bot_host_test_harness().await;
    let bot = harness
        .bots
        .homes
        .create_bot(api_types::bot_v2::CreateBotRequest {
            name: "Boundary Bot".to_string(),
            slug: Some("boundary-bot".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");
    let ensured = harness
        .bots
        .ensure_bot_chat(&bot.id)
        .await
        .expect("ensure chat");
    let conv_id = Uuid::parse_str(&ensured.conversation_id).expect("conv uuid");

    let round_1_turn = Uuid::new_v4();
    let round_2_turn = Uuid::new_v4();
    let now = Utc::now();

    let insert_row = |pool: SqlitePool, sort_idx: i64, row_id: String, role: TurnRole, turn_id: String, blocks: Vec<ContentBlock>| async move {
        let row = TimelineRow {
            row_id: row_id.clone(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: turn_id,
                    role,
                    blocks,
                    timestamp: now,
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: Some(now),
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };
        sqlx::query(
            "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
             VALUES (?, ?, ?, 1, ?)",
        )
        .bind(conv_id)
        .bind(sort_idx)
        .bind(&row_id)
        .bind(serde_json::to_string(&row).expect("serialize timeline row"))
        .execute(&pool)
        .await
        .expect("insert timeline row");
    };

    // Round 1: User asks, Assistant replies mentioning @BotB.
    insert_row(
        harness.bots.pool.clone(),
        10,
        format!("{round_1_turn}:user"),
        TurnRole::User,
        format!("{round_1_turn}:user"),
        vec![ContentBlock::Text {
            text: "Round 1 prompt".to_string(),
        }],
    )
    .await;
    insert_row(
        harness.bots.pool.clone(),
        20,
        format!("{round_1_turn}:assistant"),
        TurnRole::Assistant,
        format!("{round_1_turn}:assistant"),
        vec![ContentBlock::Text {
            text: "Please check @BotB".to_string(),
        }],
    )
    .await;

    // Round 2: New User message followed by a tool-only (no Text blocks) Assistant row.
    insert_row(
        harness.bots.pool.clone(),
        30,
        format!("{round_2_turn}:user"),
        TurnRole::User,
        format!("{round_2_turn}:user"),
        vec![ContentBlock::Text {
            text: "Round 2 prompt".to_string(),
        }],
    )
    .await;
    insert_row(
        harness.bots.pool.clone(),
        40,
        format!("{round_2_turn}:assistant"),
        TurnRole::Assistant,
        format!("{round_2_turn}:assistant"),
        vec![],
    )
    .await;

    // Extracting Round 2 MUST return None instead of leaking Round 1's "Please check @BotB"!
    let round_2_reply =
        extract_assistant_reply_for_turn(&harness.bots.pool, conv_id, round_2_turn).await;
    assert_eq!(
        round_2_reply, None,
        "tool-only Round 2 must NOT leak Round 1 assistant reply across User boundary"
    );

    // Even for a turn_3 that has no assistant row at all after Round 2's User boundary,
    // extraction MUST stop at TurnRole::User and return None.
    let round_3_turn = Uuid::new_v4();
    let round_3_reply =
        extract_assistant_reply_for_turn(&harness.bots.pool, conv_id, round_3_turn).await;
    assert_eq!(round_3_reply, None);

    // Exact lookup for Round 1 still succeeds even though Round 2 User row sits on top.
    let round_1_reply =
        extract_assistant_reply_for_turn(&harness.bots.pool, conv_id, round_1_turn).await;
    assert_eq!(round_1_reply.as_deref(), Some("Please check @BotB"));
}

#[tokio::test]
async fn group_round_queued_second_message_ignores_first_turn_completion() {
    use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
    use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

    let harness = build_bot_host_test_harness().await;

    let alpha = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Alpha".to_string(),
            slug: Some("alpha-race".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create alpha");
    let beta = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Beta".to_string(),
            slug: Some("beta-race".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create beta");

    let detail = harness
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Concurrent Squad".to_string(),
            slug: None,
            governance_mode: GroupGovernanceMode::LeadCoordinated,
            tag_hue: None,
            charter_markdown: None,
            members: vec![
                GroupMemberAssignment {
                    bot_id: alpha.id.clone(),
                    role: GroupMemberRole::Lead,
                },
                GroupMemberAssignment {
                    bot_id: beta.id.clone(),
                    role: GroupMemberRole::Member,
                },
            ],
        })
        .await
        .expect("create group");
    let group_id = detail.group.id.clone();

    // Message 1 dispatches immediately to Lead (Alpha), leaving Alpha's group turn in-flight.
    let msg1 = harness
        .bots
        .send_group_chat_message(&group_id, "@all message one", Some("Owner"))
        .await
        .expect("send message 1");
    assert_eq!(msg1.dispatched_turns.len(), 1);
    let msg1_slot = harness
        .bots
        .active_group_rounds
        .read()
        .await
        .get(&group_id)
        .and_then(|s| s.active_slot.clone())
        .expect("msg1 active slot");
    let conv_alpha = msg1_slot.conversation_id;
    let turn_1_id = msg1_slot.turn_id.expect("msg1 must have exact turn_1_id");
    assert_eq!(msg1_slot.bot_id, alpha.id);

    // Message 2 arrives while Message 1's turn on Alpha is still in-flight!
    // `submit_input` queues Message 2 (`turn_id: None`, `queued_input_id: Some(input_2)`).
    let msg2 = harness
        .bots
        .send_group_chat_message(&group_id, "@all message two", Some("Owner"))
        .await
        .expect("send message 2 while msg1 is in-flight");
    let msg2_slot = harness
        .bots
        .active_group_rounds
        .read()
        .await
        .get(&group_id)
        .and_then(|s| s.active_slot.clone())
        .expect("msg2 active slot");
    assert_eq!(msg2_slot.conversation_id, conv_alpha);
    assert_eq!(msg2_slot.turn_id, None, "queued msg2 slot has turn_id=None");
    let queued_input_2 = msg2_slot
        .queued_input_id
        .expect("queued msg2 slot must record queued_input_id");
    assert!(
        msg2_slot.ignore_turn_ids.contains(&turn_1_id),
        "msg2 slot must ignore superseded in-flight turn_1_id"
    );

    let insert_reply = |pool: SqlitePool, conv_id: Uuid, turn_id: Uuid, sort_idx: i64, text: String| async move {
        let now = Utc::now();
        let row = TimelineRow {
            row_id: turn_id.to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: turn_id.to_string(),
                    role: TurnRole::Assistant,
                    blocks: vec![ContentBlock::Text { text }],
                    timestamp: now,
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: Some(now),
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };
        sqlx::query(
            "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
             VALUES (?, ?, ?, 1, ?)",
        )
        .bind(conv_id)
        .bind(sort_idx)
        .bind(&row.row_id)
        .bind(serde_json::to_string(&row).expect("serialize reply"))
        .execute(&pool)
        .await
        .expect("insert reply row");
    };

    // 1. Message 1's turn completes first! Message 2's round MUST IGNORE it completely.
    insert_reply(
        harness.bots.pool.clone(),
        conv_alpha,
        turn_1_id,
        100,
        "Reply to message ONE".to_string(),
    )
    .await;
    harness
        .bots
        .handle_group_round_after_turn_event(&AfterTurnEvent {
            conversation_id: conv_alpha,
            turn_id: turn_1_id,
            status: "completed".to_string(),
            stop_reason: None,
            error_message: None,
        })
        .await;

    {
        let rounds = harness.bots.active_group_rounds.read().await;
        let state = rounds
            .get(&group_id)
            .expect("msg2 round must remain active on Alpha");
        assert_eq!(state.message_id, msg2.message_id.clone().unwrap());
        assert_eq!(
            state.active_slot.as_ref().map(|s| s.bot_id.as_str()),
            Some(alpha.id.as_str()),
            "msg2 must NOT advance to Beta when msg1's turn completes"
        );
        assert!(
            state.prior_replies.is_empty(),
            "msg1's reply must NOT leak into msg2's prior_replies"
        );
    }

    // 2. Now simulate the conversation queue worker dispatching `queued_input_2` as `turn_2_id`.
    let turn_2_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO conversation_turns (id, conversation_id, ordinal, status)
         VALUES (?, ?, 2, 'completed')",
    )
    .bind(turn_2_id)
    .bind(conv_alpha)
    .execute(&harness.bots.pool)
    .await
    .expect("insert turn_2");
    sqlx::query(
        "UPDATE conversation_inputs SET status = 'dispatched', turn_id = ?
         WHERE id = ? AND conversation_id = ?",
    )
    .bind(turn_2_id)
    .bind(queued_input_2)
    .bind(conv_alpha)
    .execute(&harness.bots.pool)
    .await
    .expect("bind queued_input_2 to turn_2");

    insert_reply(
        harness.bots.pool.clone(),
        conv_alpha,
        turn_2_id,
        200,
        "Reply to message TWO".to_string(),
    )
    .await;
    harness
        .bots
        .handle_group_round_after_turn_event(&AfterTurnEvent {
            conversation_id: conv_alpha,
            turn_id: turn_2_id,
            status: "completed".to_string(),
            stop_reason: None,
            error_message: None,
        })
        .await;

    // Message 2's round MUST now have advanced to Beta with Alpha's Message 2 reply recorded!
    let rounds = harness.bots.active_group_rounds.read().await;
    let state = rounds
        .get(&group_id)
        .expect("msg2 round must advance to Beta");
    assert_eq!(
        state.active_slot.as_ref().map(|s| s.bot_id.as_str()),
        Some(beta.id.as_str()),
        "msg2 must advance to Beta once turn_2 completes"
    );
    assert_eq!(state.prior_replies.len(), 1);
    assert_eq!(state.prior_replies[0].reply_text, "Reply to message TWO");
}

#[tokio::test]
async fn bot_chat_sessions_excludes_worker_runs_and_preserves_stable_primary() {
    use api_types::bot_v2::{
        BotItemPriority, BotItemSourceKind, BotItemStatus, BotWorkerStatus,
        CreateBotItemRequest, CreateBotRequest,
    };

    let harness = build_bot_host_test_harness().await;
    let bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Mina".to_string(),
            slug: Some("mina-sessions".to_string()),
            default_agent_id: Some("claude_code".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");

    // 1. Primary session ensured first.
    let primary = harness
        .bots
        .ensure_bot_chat(&bot.id)
        .await
        .expect("ensure primary");

    // 2. Create a secondary DM session.
    let secondary = harness
        .bots
        .new_bot_chat_session(&bot.id)
        .await
        .expect("new secondary session");
    assert_ne!(primary.conversation_id, secondary.conversation_id);

    // 3. Create a dispatched Worker session under the same bot workspace and record it in bot_worker_runs.
    let (workspace_id, task_id) = harness
        .bots
        .ensure_bot_home_workspace(&bot)
        .await
        .expect("ensure bot home workspace");
    let worker_conv_uuid = Uuid::new_v4();
    Session::create(
        &harness.bots.pool,
        &CreateSession {
            executor: Some("claude_code".to_string()),
            agent_id: None,
            provider_instance_id: None,
            task_id: Some(task_id),
            name: Some("Worker Task".to_string()),
            initial_prompt: None,
            status: None,
        },
        worker_conv_uuid,
        workspace_id,
    )
    .await
    .expect("create worker session");

    let item = harness
        .bots
        .items
        .create_item(CreateBotItemRequest {
            bot_id: bot.id.clone(),
            group_id: None,
            parent_item_id: None,
            title: "Run worker".to_string(),
            summary: "Investigate".to_string(),
            status: BotItemStatus::Working,
            priority: BotItemPriority::Normal,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create item");

    db::models::bot_v2::BotWorkerRunDb::insert(
        &harness.bots.pool,
        db::models::bot_v2::NewBotWorkerRunRow {
            id: "wrk-exclude-1".to_string(),
            item_id: item.id,
            bot_id: bot.id.clone(),
            delegation_run_id: None,
            conversation_id: Some(worker_conv_uuid.to_string()),
            role_label: Some("debugger".to_string()),
            target_environment_id: None,
            target_project_id: None,
            worktree_strategy: BotWorktreeStrategy::NewWorktree,
            worktree_path: None,
            git_branch: None,
            agent_id: "claude_code".to_string(),
            model_id: None,
            status: BotWorkerStatus::Running,
            progress_phase: None,
        },
    )
    .await
    .expect("insert worker run");

    // 4. Listing bot chat sessions must exclude the worker conversation and keep `is_primary`
    //    pinned to `primary.conversation_id` while `is_active` is on `secondary.conversation_id`.
    let listed = harness
        .bots
        .list_bot_chat_sessions(&bot.id)
        .await
        .expect("list bot chat sessions");
    assert_eq!(listed.len(), 2, "worker run session must be excluded");
    assert!(
        listed
            .iter()
            .all(|s| s.conversation_id != worker_conv_uuid.to_string()),
        "worker conversation must never appear in bot chat sessions"
    );
    let primary_summary = listed
        .iter()
        .find(|s| s.conversation_id == primary.conversation_id)
        .expect("primary summary present");
    let secondary_summary = listed
        .iter()
        .find(|s| s.conversation_id == secondary.conversation_id)
        .expect("secondary summary present");
    assert!(primary_summary.is_primary);
    assert!(!primary_summary.is_active);
    assert!(!secondary_summary.is_primary);
    assert!(secondary_summary.is_active);

    // 5. Switching back to primary keeps `is_primary` unchanged and moves `is_active`.
    harness
        .bots
        .switch_bot_chat_session(&bot.id, &primary.conversation_id)
        .await
        .expect("switch back to primary");
    let listed_after = harness
        .bots
        .list_bot_chat_sessions(&bot.id)
        .await
        .expect("list after switch");
    let primary_after = listed_after
        .iter()
        .find(|s| s.conversation_id == primary.conversation_id)
        .expect("primary present after switch");
    let secondary_after = listed_after
        .iter()
        .find(|s| s.conversation_id == secondary.conversation_id)
        .expect("secondary present after switch");
    assert!(primary_after.is_primary);
    assert!(primary_after.is_active);
    assert!(!secondary_after.is_primary);
    assert!(!secondary_after.is_active);
}

#[tokio::test]
async fn group_chat_sessions_isolate_messages_and_member_conversations() {
    use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
    use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

    let harness = build_bot_host_test_harness().await;
    let alpha = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Alpha".to_string(),
            slug: Some("alpha-gsess".to_string()),
            default_agent_id: Some("claude_code".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create alpha");

    let group_a = harness
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Backend Squad".to_string(),
            slug: Some("backend-squad-gsess".to_string()),
            governance_mode: GroupGovernanceMode::SupervisorLed,
            members: vec![GroupMemberAssignment {
                bot_id: alpha.id.clone(),
                role: GroupMemberRole::Lead,
            }],
            charter_markdown: None,
            tag_hue: None,
        })
        .await
        .expect("create group A");
    let group_b = harness
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Other Squad".to_string(),
            slug: Some("other-squad-gsess".to_string()),
            governance_mode: GroupGovernanceMode::PeerRoundRobin,
            members: vec![GroupMemberAssignment {
                bot_id: alpha.id.clone(),
                role: GroupMemberRole::Member,
            }],
            charter_markdown: None,
            tag_hue: None,
        })
        .await
        .expect("create group B");

    // Legacy message with `session_id: None` must belong to the primary session.
    GroupChatMessageV2Db::insert(
        &harness.bots.pool,
        NewGroupChatMessageV2Row {
            id: "legacy-msg-1".to_string(),
            group_id: group_a.group.id.clone(),
            session_id: None,
            sender_name: Some("User".to_string()),
            content: "Legacy primary message".to_string(),
            routed_bot_ids: vec![alpha.id.clone()],
            dispatched_turns: Vec::new(),
        },
    )
    .await
    .expect("insert legacy message");

    let initial_sessions = harness
        .bots
        .list_group_chat_sessions(&group_a.group.id)
        .await
        .expect("list initial sessions");
    assert_eq!(initial_sessions.len(), 1);
    assert!(initial_sessions[0].is_primary);
    assert!(initial_sessions[0].is_active);
    assert_eq!(initial_sessions[0].message_count, 1);
    let primary_sid = initial_sessions[0].conversation_id.clone();

    // Create a secondary group session; active shifts to secondary, primary keeps `is_primary`.
    let created = harness
        .bots
        .new_group_chat_session(&group_a.group.id)
        .await
        .expect("new group chat session");
    assert_ne!(created.session_id, primary_sid);

    let msgs_in_new = harness
        .bots
        .list_group_chat_messages(&group_a.group.id, None)
        .await
        .expect("list messages in new session");
    assert!(msgs_in_new.is_empty(), "new group session must start empty");

    // Insert a message in the secondary session and verify strict isolation.
    GroupChatMessageV2Db::insert(
        &harness.bots.pool,
        NewGroupChatMessageV2Row {
            id: "sec-msg-1".to_string(),
            group_id: group_a.group.id.clone(),
            session_id: Some(created.session_id.clone()),
            sender_name: Some("User".to_string()),
            content: "Secondary topic message".to_string(),
            routed_bot_ids: vec![alpha.id.clone()],
            dispatched_turns: Vec::new(),
        },
    )
    .await
    .expect("insert secondary message");

    let sec_msgs = harness
        .bots
        .list_group_chat_messages(&group_a.group.id, None)
        .await
        .expect("list secondary msgs");
    assert_eq!(sec_msgs.len(), 1);
    assert_eq!(sec_msgs[0].id, "sec-msg-1");

    // Per-member Bot conversations are isolated between primary and secondary group sessions
    // and excluded from Alpha's 1-on-1 DM session list.
    let primary_bot_conv = harness
        .bots
        .ensure_bot_group_chat_for_session(&group_a.group.id, None, &alpha.id)
        .await
        .expect("ensure primary group bot conv");
    let secondary_bot_conv = harness
        .bots
        .ensure_bot_group_chat_for_session(
            &group_a.group.id,
            Some(&created.session_id),
            &alpha.id,
        )
        .await
        .expect("ensure secondary group bot conv");
    assert_ne!(
        primary_bot_conv.conversation_id,
        secondary_bot_conv.conversation_id
    );
    let alpha_dm_sessions = harness
        .bots
        .list_bot_chat_sessions(&alpha.id)
        .await
        .expect("list alpha dm sessions");
    assert!(alpha_dm_sessions.iter().all(|s| {
        s.conversation_id != primary_bot_conv.conversation_id
            && s.conversation_id != secondary_bot_conv.conversation_id
    }));

    // Cross-group switch must be rejected.
    let cross_err = harness
        .bots
        .switch_group_chat_session(&group_b.group.id, &created.session_id)
        .await
        .expect_err("cross-group session switch must fail");
    assert!(matches!(cross_err, BotError::InvalidInput(_)));

    // Switching back to primary restores legacy messages.
    harness
        .bots
        .switch_group_chat_session(&group_a.group.id, &primary_sid)
        .await
        .expect("switch back to primary");
    let primary_msgs = harness
        .bots
        .list_group_chat_messages(&group_a.group.id, None)
        .await
        .expect("list primary msgs");
    assert_eq!(primary_msgs.len(), 1);
    assert_eq!(primary_msgs[0].id, "legacy-msg-1");
}

#[tokio::test]
async fn resolve_group_highest_permission_mode_covers_native_catalog_and_acp_defaults() {
    let harness = build_bot_host_test_harness().await;

    assert_eq!(
        harness
            .bots
            .resolve_group_highest_permission_mode(&AgentId::parse("claude_code").unwrap())
            .await,
        "bypassPermissions"
    );
    assert_eq!(
        harness
            .bots
            .resolve_group_highest_permission_mode(&AgentId::parse("codex").unwrap())
            .await,
        "full-access"
    );
    assert_eq!(
        harness
            .bots
            .resolve_group_highest_permission_mode(&AgentId::parse("muse").unwrap())
            .await,
        "full-access"
    );
    assert_eq!(
        harness
            .bots
            .resolve_group_highest_permission_mode(&AgentId::parse("antigravity").unwrap())
            .await,
        "yolo"
    );

    let catalog_controls = serde_json::json!({
        "modes": [
            { "id": "plan", "label": "Plan" },
            { "id": "always-proceed", "label": "Always Proceed" }
        ],
        "config_options": []
    });
    sqlx::query(
        "INSERT INTO agent_capability_catalog (agent_type, fingerprint, generation, controls_json, retrieved_at)
         VALUES (?, 'fp-test', 1, ?, '2026-12-03T00:00:00Z')",
    )
    .bind("antigravity")
    .bind(catalog_controls.to_string())
    .execute(&harness.bots.pool)
    .await
    .expect("insert antigravity capability catalog");

    assert_eq!(
        harness
            .bots
            .resolve_group_highest_permission_mode(&AgentId::parse("antigravity").unwrap())
            .await,
        "always-proceed"
    );
}

#[tokio::test]
async fn list_bot_chat_sessions_includes_session_agent_id() {
    use api_types::bot_v2::CreateBotRequest;

    let harness = build_bot_host_test_harness().await;
    let bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Mina".to_string(),
            slug: Some("mina-agent-id".to_string()),
            default_agent_id: Some("claude_code".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");

    let ensured = harness
        .bots
        .ensure_bot_chat(&bot.id)
        .await
        .expect("ensure bot chat");
    let sessions = harness
        .bots
        .list_bot_chat_sessions(&bot.id)
        .await
        .expect("list bot chat sessions");
    let active = sessions
        .iter()
        .find(|s| s.conversation_id == ensured.conversation_id)
        .expect("active session listed");
    assert_eq!(active.agent_id.as_deref(), Some("claude_code"));
    assert_eq!(active.status.as_deref(), Some("todo"));
}

#[tokio::test]
async fn delete_bot_chat_session_deletes_only_child_session_and_preserves_bot() {
    use api_types::bot_v2::CreateBotRequest;

    let harness = build_bot_host_test_harness().await;
    let bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Mina".to_string(),
            slug: Some("mina-del-child".to_string()),
            default_agent_id: Some("claude_code".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");
    let other_bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Hana".to_string(),
            slug: Some("hana-del-child".to_string()),
            default_agent_id: Some("codex".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create other bot");

    let primary = harness
        .bots
        .ensure_bot_chat(&bot.id)
        .await
        .expect("ensure primary chat");
    let child = harness
        .bots
        .new_bot_chat_session(&bot.id)
        .await
        .expect("create child session");
    let other_child = harness
        .bots
        .new_bot_chat_session(&other_bot.id)
        .await
        .expect("create other bot child session");

    // Mark child session inprogress and verify status is surfaced.
    let child_uuid = Uuid::parse_str(&child.conversation_id).expect("child uuid");
    Session::update_status(&harness.bots.pool, child_uuid, SessionStatus::InProgress)
        .await
        .expect("set inprogress");
    let before = harness
        .bots
        .list_bot_chat_sessions(&bot.id)
        .await
        .expect("list sessions before delete");
    assert_eq!(before.len(), 2);
    let child_summary = before
        .iter()
        .find(|s| s.conversation_id == child.conversation_id)
        .expect("child summary");
    assert_eq!(child_summary.status.as_deref(), Some("inprogress"));
    assert!(!child_summary.is_primary);
    assert!(child_summary.is_active);

    // Deleting primary session must be rejected.
    let primary_err = harness
        .bots
        .delete_bot_chat_session(&bot.id, &primary.conversation_id)
        .await
        .expect_err("deleting primary session must fail");
    assert!(matches!(primary_err, BotError::InvalidInput(_)));

    // Cross-bot deletion must be rejected.
    let cross_err = harness
        .bots
        .delete_bot_chat_session(&bot.id, &other_child.conversation_id)
        .await
        .expect_err("cross-bot session deletion must fail");
    assert!(matches!(cross_err, BotError::InvalidInput(_)));

    // Deleting active child session falls back to primary and preserves the Bot.
    let after_result = harness
        .bots
        .delete_bot_chat_session(&bot.id, &child.conversation_id)
        .await
        .expect("delete child session");
    assert_eq!(after_result.bot_id, bot.id);
    assert_eq!(after_result.conversation_id, primary.conversation_id);

    // Bot and its home directory must remain intact.
    let persisted_bot = harness
        .bots
        .homes
        .get_bot(&bot.id)
        .await
        .expect("bot must still exist");
    assert_eq!(persisted_bot.id, bot.id);
    assert!(Path::new(&persisted_bot.home_path).exists());

    // Only primary session remains; deleted child session is gone.
    let after = harness
        .bots
        .list_bot_chat_sessions(&bot.id)
        .await
        .expect("list sessions after delete");
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].conversation_id, primary.conversation_id);
    assert!(after[0].is_primary);
    assert!(after[0].is_active);
    assert!(
        Session::find_by_id(&harness.bots.pool, child_uuid)
            .await
            .expect("query deleted session")
            .is_none()
    );
}

#[tokio::test]
async fn delete_group_chat_session_deletes_only_child_session_and_preserves_group() {
    use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
    use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

    let harness = build_bot_host_test_harness().await;
    let bot = harness
        .bots
        .homes
        .create_bot(CreateBotRequest {
            name: "LeadBot".to_string(),
            slug: Some("lead-del-group-child".to_string()),
            default_agent_id: Some("claude_code".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");
    let group = harness
        .bots
        .groups
        .create_group(CreateGroupSpaceV2Input {
            name: "Backend Squad".to_string(),
            slug: Some("backend-squad-del-child".to_string()),
            governance_mode: GroupGovernanceMode::LeadCoordinated,
            tag_hue: None,
            charter_markdown: None,
            members: vec![GroupMemberAssignment {
                bot_id: bot.id.clone(),
                role: GroupMemberRole::Lead,
            }],
        })
        .await
        .expect("create group");

    let sessions_initial = harness
        .bots
        .list_group_chat_sessions(&group.group.id)
        .await
        .expect("list initial group sessions");
    assert_eq!(sessions_initial.len(), 1);
    let primary_id = sessions_initial[0].conversation_id.clone();
    assert!(sessions_initial[0].is_primary);
    assert_eq!(sessions_initial[0].status.as_deref(), Some("todo"));

    // Persist a primary message and a child session message.
    GroupChatMessageV2Db::insert(
        &harness.bots.pool,
        NewGroupChatMessageV2Row {
            id: Uuid::new_v4().to_string(),
            group_id: group.group.id.clone(),
            session_id: Some(primary_id.clone()),
            sender_name: Some("User".to_string()),
            content: "primary message".to_string(),
            routed_bot_ids: vec![],
            dispatched_turns: vec![],
        },
    )
    .await
    .expect("insert primary msg");

    let child = harness
        .bots
        .new_group_chat_session(&group.group.id)
        .await
        .expect("create group child session");
    GroupChatMessageV2Db::insert(
        &harness.bots.pool,
        NewGroupChatMessageV2Row {
            id: Uuid::new_v4().to_string(),
            group_id: group.group.id.clone(),
            session_id: Some(child.session_id.clone()),
            sender_name: Some("User".to_string()),
            content: "child message".to_string(),
            routed_bot_ids: vec![],
            dispatched_turns: vec![],
        },
    )
    .await
    .expect("insert child msg");

    // Deleting primary session must fail.
    let primary_err = harness
        .bots
        .delete_group_chat_session(&group.group.id, &primary_id)
        .await
        .expect_err("deleting primary group session must fail");
    assert!(matches!(primary_err, BotError::InvalidInput(_)));

    // Deleting active child session switches back to primary and keeps group & primary messages.
    let result = harness
        .bots
        .delete_group_chat_session(&group.group.id, &child.session_id)
        .await
        .expect("delete group child session");
    assert_eq!(result.group_id, group.group.id);
    assert_eq!(result.session_id, primary_id);

    let persisted_group = harness
        .bots
        .groups
        .get_group(&group.group.id)
        .await
        .expect("group must still exist");
    assert_eq!(persisted_group.group.id, group.group.id);
    assert_eq!(persisted_group.memberships.len(), 1);

    let sessions_after = harness
        .bots
        .list_group_chat_sessions(&group.group.id)
        .await
        .expect("list sessions after delete");
    assert_eq!(sessions_after.len(), 1);
    assert_eq!(sessions_after[0].conversation_id, primary_id);
    assert!(sessions_after[0].is_active);
    assert_eq!(sessions_after[0].status.as_deref(), Some("done"));

    let msgs = harness
        .bots
        .list_group_chat_messages(&group.group.id, None)
        .await
        .expect("list remaining primary msgs");
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].content, "primary message");
}

#[derive(Clone)]
struct MockRemoteHostState {
    expected_token: String,
    project_uuid: Uuid,
    conversation_id: Uuid,
    turn_status: String,
    pending_requests: Vec<Value>,
    worktree_path: Option<String>,
    branch: Option<String>,
    assistant_reply: String,
    fail_wait: bool,
    calls: Vec<(String, Value, Option<String>)>,
}

async fn spawn_mock_remote_host(
    state: Arc<AsyncMutex<MockRemoteHostState>>,
) -> (String, tokio::task::JoinHandle<()>) {
    use axum::{
        Json, Router,
        extract::State,
        http::{HeaderMap, StatusCode},
        routing::post,
    };

    async fn handle_mcp(
        State(state): State<Arc<AsyncMutex<MockRemoteHostState>>>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let mut st = state.lock().await;
        let expected_auth = format!("Bearer {}", st.expected_token);
        let actual_auth = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if actual_auth != expected_auth {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "unauthorized" })),
            );
        }

        let mode_limit = headers
            .get("x-dimo-mode-limit")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let req_id = body.get("id").cloned().unwrap_or_else(|| json!(1));
        let tool_name = body
            .pointer("/params/name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let args = body
            .pointer("/params/arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        st.calls.push((tool_name.clone(), args.clone(), mode_limit.clone()));

        let structured = match tool_name.as_str() {
            "project_list" => json!({
                "projects": [{
                    "project_id": st.project_uuid.to_string(),
                    "name": "backend-api",
                    "root_path": "/srv/repos/backend-api",
                    "default_main_branch": "main"
                }]
            }),
            "orchestrator_capabilities" => json!({
                "agents": [{
                    "agent_id": "remote_gpu_agent",
                    "display_name": "Remote GPU Agent",
                    "available_for_launch": true,
                    "default_model": "gpu-coder-v1"
                }]
            }),
            "thread_launch" => {
                let cid = st.conversation_id.to_string();
                json!({
                    "conversation_id": cid,
                    "worktree_path": st.worktree_path,
                    "branch": st.branch
                })
            }
            "thread_read" => json!({
                "conversation_id": st.conversation_id.to_string(),
                "worktree_path": st.worktree_path,
                "branch": st.branch,
                "pending_requests": st.pending_requests,
                "pending_questions": [],
                "history": {
                    "items": [
                        { "id": "m1", "role": "user", "text": "Run tests on GPU host" },
                        { "id": "m2", "role": "assistant", "text": st.assistant_reply }
                    ]
                }
            }),
            "thread_send" => json!({
                "conversation_id": args.get("conversation_id").cloned().unwrap_or(Value::Null),
                "accepted": true,
                "mode": "steer"
            }),
            "pending_request" => {
                let decision = args
                    .get("decision")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let parsed_ceiling = mode_limit
                    .as_deref()
                    .and_then(OrchestrationModeLimit::from_header_value)
                    .unwrap_or_else(OrchestrationModeLimit::approval_required);
                if decision == "allow_always" && !parsed_ceiling.allows_auto_approval() {
                    json!({
                        "resolved": false,
                        "escalated_to_user": true,
                        "reason": "allow_always exceeds approval_required ceiling"
                    })
                } else {
                    json!({
                        "resolved": true,
                        "escalated_to_user": false
                    })
                }
            }
            "thread_interrupt" => json!({
                "conversation_id": args.get("conversation_id").cloned().unwrap_or(Value::Null),
                "interrupted": true
            }),
            "thread_wait" => {
                if st.fail_wait {
                    return (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!({ "error": "remote host temporarily unavailable" })),
                    );
                }
                json!({
                    "threads": [{
                        "conversation_id": st.conversation_id.to_string(),
                        "ready": matches!(st.turn_status.as_str(), "completed" | "failed" | "cancelled" | "blocked"),
                        "turn_status": st.turn_status,
                        "pending_requests": st.pending_requests,
                        "pending_questions": []
                    }]
                })
            }
            other => {
                return (
                    StatusCode::OK,
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "isError": true,
                            "content": [{ "type": "text", "text": format!("unknown tool: {other}") }]
                        }
                    })),
                );
            }
        };

        (
            StatusCode::OK,
            Json(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "isError": false,
                    "structuredContent": structured,
                    "content": [{ "type": "text", "text": structured.to_string() }]
                }
            })),
        )
    }

    let app = Router::new()
        .route("/api/v1/mcp", post(handle_mcp))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock remote host");
    let addr = listener.local_addr().expect("mock local addr");
    let origin = format!("http://{addr}");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (origin, handle)
}

async fn write_paired_host_profiles(data_dir: &Path, origin: &str, secret_token: &str) {
    let store_json = json!({
        "active_profile_id": "prof-gpu",
        "profiles": [
            {
                "id": "prof-gpu",
                "origin": origin,
                "last_good_origin": origin,
                "host_id": "host-gpu-01",
                "name": "GPU Workstation",
                "access_token": secret_token,
                "needs_token": false
            },
            {
                "id": "prof-unauth",
                "origin": "http://127.0.0.1:1",
                "host_id": "host-no-token",
                "name": "Unpaired Mac",
                "access_token": null,
                "needs_token": true
            }
        ]
    });
    tokio::fs::write(
        data_dir.join("host-client-profiles.json"),
        serde_json::to_string_pretty(&store_json).unwrap(),
    )
    .await
    .expect("write host-client-profiles.json");
}

#[tokio::test]
async fn remote_worker_topology_discovers_paired_hosts_projects_and_agents_without_leaking_tokens()
{
    let secret_token = "dimo-secret-remote-token-never-leak-999";
    let project_uuid = Uuid::new_v4();
    let remote_state = Arc::new(AsyncMutex::new(MockRemoteHostState {
        expected_token: secret_token.to_string(),
        project_uuid,
        conversation_id: Uuid::new_v4(),
        turn_status: "running".to_string(),
        pending_requests: Vec::new(),
        worktree_path: Some("/srv/worktrees/backend-api-1".to_string()),
        branch: Some("feat/remote-test".to_string()),
        assistant_reply: "ready".to_string(),
        fail_wait: false,
        calls: Vec::new(),
    }));
    let (origin, server_handle) = spawn_mock_remote_host(remote_state).await;

    let harness = build_bot_host_test_harness().await;
    let data_dir = harness._temp.path().to_path_buf();
    write_paired_host_profiles(&data_dir, &origin, secret_token).await;

    let adapter = ServerWorkerExecutionAdapter::new(
        harness.bots.pool.clone(),
        harness.bots.conversations.clone(),
        data_dir,
    );
    let topology = adapter.query_topology().await.expect("query_topology ok");

    let serialized = serde_json::to_string(&topology).expect("serialize topology");
    assert!(
        !serialized.contains(secret_token),
        "access_token must never leak into workspace topology"
    );

    let local_host = topology
        .hosts
        .iter()
        .find(|h| h.environment_id == "local")
        .expect("local host present");
    assert!(local_host.is_local);
    assert!(local_host.online);

    let gpu_host = topology
        .hosts
        .iter()
        .find(|h| h.environment_id == "host-gpu-01")
        .expect("paired online remote host present");
    assert!(!gpu_host.is_local);
    assert!(gpu_host.online);
    assert_eq!(gpu_host.label, "GPU Workstation");

    let unauth_host = topology
        .hosts
        .iter()
        .find(|h| h.environment_id == "host-no-token")
        .expect("uncredentialed paired host present");
    assert!(!unauth_host.online);

    let remote_proj = topology
        .projects
        .iter()
        .find(|p| p.project_id == project_uuid.to_string())
        .expect("remote project discovered");
    assert_eq!(remote_proj.environment_id, "host-gpu-01");
    assert_eq!(remote_proj.name, "backend-api");
    assert_eq!(remote_proj.default_branch.as_deref(), Some("main"));

    let remote_agent = topology
        .agents
        .iter()
        .find(|a| a.agent_id == "remote_gpu_agent")
        .expect("remote-only agent discovered");
    assert!(remote_agent.available);
    assert_eq!(remote_agent.default_model.as_deref(), Some("gpu-coder-v1"));

    server_handle.abort();
}

#[tokio::test]
async fn remote_worker_full_lifecycle_launch_inspect_steer_respond_cancel_and_guards() {
    use api_types::bot_v2::{BotWorkerCompletionWake, BotWorktreeStrategy};
    use bots::items::{WorkerLaunchSpec, WorkerRespondOutcome};

    let secret_token = "dimo-secret-lifecycle-token-888";
    let project_uuid = Uuid::new_v4();
    let remote_conv_id = Uuid::new_v4();
    let remote_state = Arc::new(AsyncMutex::new(MockRemoteHostState {
        expected_token: secret_token.to_string(),
        project_uuid,
        conversation_id: remote_conv_id,
        turn_status: "running".to_string(),
        pending_requests: vec![json!({
            "request_id": "perm-remote-1",
            "title": "Run cargo test on GPU host",
            "tool_name": "bash",
            "reason": "Execute verification suite"
        })],
        worktree_path: Some("/srv/worktrees/backend-api-wt".to_string()),
        branch: Some("feat/remote-test".to_string()),
        assistant_reply: "Tests running on remote GPU host".to_string(),
        fail_wait: false,
        calls: Vec::new(),
    }));
    let (origin, server_handle) = spawn_mock_remote_host(remote_state.clone()).await;

    let harness = build_bot_host_test_harness().await;
    let data_dir = harness._temp.path().to_path_buf();
    write_paired_host_profiles(&data_dir, &origin, secret_token).await;

    let adapter = ServerWorkerExecutionAdapter::new(
        harness.bots.pool.clone(),
        harness.bots.conversations.clone(),
        data_dir,
    );

    // 1. Launch on paired host resolving project by name ("backend-api") + NewWorktree.
    let launched = adapter
        .launch_worker(WorkerLaunchSpec {
            worker_run_id: "wrk_remote_1".to_string(),
            bot_id: "bot_test".to_string(),
            item_id: "itm_test".to_string(),
            prompt: "Run cargo test on GPU host".to_string(),
            role_label: Some("GPU Runner".to_string()),
            target_environment_id: Some("host-gpu-01".to_string()),
            target_project_id: Some("backend-api".to_string()),
            worktree_strategy: BotWorktreeStrategy::NewWorktree,
            worktree_path: None,
            git_branch: Some("feat/remote-test".to_string()),
            agent_id: "codex".to_string(),
            model_id: Some("gpt-5.4".to_string()),
            connector_grants: vec![],
            completion_wake: BotWorkerCompletionWake::SettledOnly,
        })
        .await
        .expect("remote launch_worker should succeed");
    assert_eq!(launched.conversation_id, remote_conv_id.to_string());
    assert_eq!(
        launched.worktree_path.as_deref(),
        Some("/srv/worktrees/backend-api-wt")
    );
    assert_eq!(launched.git_branch.as_deref(), Some("feat/remote-test"));
    assert_eq!(
        load_worker_completion_wake(&harness.bots.pool, "wrk_remote_1").await,
        BotWorkerCompletionWake::SettledOnly
    );

    // Verify resolved project UUID & workspace_mode were forwarded to `thread_launch`.
    {
        let st = remote_state.lock().await;
        let launch_call = st
            .calls
            .iter()
            .find(|(name, _, _)| name == "thread_launch")
            .expect("thread_launch called");
        assert_eq!(
            launch_call.1["project_id"].as_str(),
            Some(project_uuid.to_string().as_str())
        );
        assert_eq!(
            launch_call.1.pointer("/workspace_strategy/kind").and_then(Value::as_str),
            Some("worktree")
        );
        assert_eq!(
            launch_call.1.pointer("/workspace_strategy/branch").and_then(Value::as_str),
            Some("feat/remote-test")
        );
        assert_eq!(
            launch_call.1.pointer("/target/agent_id").and_then(Value::as_str),
            Some("codex")
        );
        assert_eq!(
            launch_call.1.pointer("/target/model").and_then(Value::as_str),
            Some("gpt-5.4")
        );
    }

    // 2. Unpaired host fails with NotFound; uncredentialed host fails with GuardRejected.
    let missing_err = adapter
        .launch_worker(WorkerLaunchSpec {
            worker_run_id: "wrk_missing".to_string(),
            bot_id: "bot_test".to_string(),
            item_id: "itm_test".to_string(),
            prompt: "noop".to_string(),
            role_label: None,
            target_environment_id: Some("host-does-not-exist".to_string()),
            target_project_id: None,
            worktree_strategy: BotWorktreeStrategy::Scratch,
            worktree_path: None,
            git_branch: None,
            agent_id: "codex".to_string(),
            model_id: None,
            connector_grants: vec![],
            completion_wake: BotWorkerCompletionWake::Always,
        })
        .await
        .expect_err("unknown remote host must fail");
    assert!(matches!(missing_err, BotError::NotFound(_)));

    let unauth_err = adapter
        .launch_worker(WorkerLaunchSpec {
            worker_run_id: "wrk_unauth".to_string(),
            bot_id: "bot_test".to_string(),
            item_id: "itm_test".to_string(),
            prompt: "noop".to_string(),
            role_label: None,
            target_environment_id: Some("host-no-token".to_string()),
            target_project_id: None,
            worktree_strategy: BotWorktreeStrategy::Scratch,
            worktree_path: None,
            git_branch: None,
            agent_id: "codex".to_string(),
            model_id: None,
            connector_grants: vec![],
            completion_wake: BotWorkerCompletionWake::Always,
        })
        .await
        .expect_err("uncredentialed remote host must be rejected");
    assert!(matches!(
        unauth_err,
        BotError::GuardRejected { guard, .. } if guard == "remote_host_auth"
    ));

    // 3. Inspect conversation reads remote history + pending permission.
    let (recent_turns, pending_opt) = adapter
        .inspect_conversation(&launched.conversation_id, Some("host-gpu-01"))
        .await
        .expect("remote inspect_conversation ok");
    assert_eq!(recent_turns.len(), 2);
    assert!(recent_turns[1].contains("Tests running on remote GPU host"));
    let pending = pending_opt.expect("pending_permission extracted");
    assert_eq!(
        pending
            .pointer("/pendingPermission/permissionId")
            .and_then(Value::as_str),
        Some("perm-remote-1")
    );

    // 4. Steer conversation forwards `thread_send` with `mode: "steer"`.
    adapter
        .steer_conversation(
            &launched.conversation_id,
            Some("host-gpu-01"),
            "Focus on unit tests only",
        )
        .await
        .expect("remote steer_conversation ok");

    // 5. Respond pending request: normal decision resolves; allow_always escalates to human.
    let resolved = adapter
        .respond_pending_request(
            &launched.conversation_id,
            Some("host-gpu-01"),
            json!({
                "requestId": "perm-remote-1",
                "decision": "allow_once"
            }),
        )
        .await
        .expect("remote allow_once resolves");
    assert_eq!(resolved, WorkerRespondOutcome::Resolved);

    let escalated = adapter
        .respond_pending_request(
            &launched.conversation_id,
            Some("host-gpu-01"),
            json!({
                "requestId": "perm-remote-1",
                "decision": "allow_always"
            }),
        )
        .await
        .expect("remote allow_always escalates cleanly");
    assert!(matches!(
        escalated,
        WorkerRespondOutcome::EscalateToHuman { .. }
    ));

    // 6. Cancel execution forwards `thread_interrupt`.
    adapter
        .cancel_execution(
            Some(&launched.conversation_id),
            None,
            Some("host-gpu-01"),
            Some("user cancelled"),
        )
        .await
        .expect("remote cancel_execution ok");

    let st = remote_state.lock().await;
    assert!(st.calls.iter().any(|(name, _, _)| name == "thread_send"));
    assert!(st.calls.iter().any(|(name, _, _)| name == "thread_interrupt"));

    server_handle.abort();
}

#[tokio::test]
async fn remote_worker_poller_reconciles_waiting_running_completion_and_unreachable_failure() {
    use api_types::bot_v2::{
        BotItemPriority, BotItemSourceKind, BotWorkerCompletionWake, BotWorktreeStrategy,
        CreateBotItemRequest, CreateBotRequest, DispatchWorkerRequest,
    };
    use bots::items::{BotItemService, BotWorkerOrchestrator};

    let secret_token = "dimo-secret-poller-token-777";
    let project_uuid = Uuid::new_v4();
    let remote_conv_1 = Uuid::new_v4();
    let remote_state = Arc::new(AsyncMutex::new(MockRemoteHostState {
        expected_token: secret_token.to_string(),
        project_uuid,
        conversation_id: remote_conv_1,
        turn_status: "running".to_string(),
        pending_requests: Vec::new(),
        worktree_path: None,
        branch: None,
        assistant_reply: "All 18 remote tests passed".to_string(),
        fail_wait: false,
        calls: Vec::new(),
    }));
    let (origin, server_handle) = spawn_mock_remote_host(remote_state.clone()).await;

    let temp = TempDir::new().expect("create temp dir");
    let data_dir = temp.path().to_path_buf();
    write_paired_host_profiles(&data_dir, &origin, secret_token).await;

    // Bootstrap HeadlessServer WITHOUT adapter override so it exercises the real
    // `ServerWorkerExecutionAdapter` end-to-end.
    let token = crate::issue_host_token();
    let mut config = ServerBootstrapConfig::new(data_dir.clone()).with_token(token);
    config.server.listen_addr = "127.0.0.1:0".parse().expect("parse addr");
    let server = HeadlessServer::bootstrap(config)
        .await
        .expect("bootstrap headless server");
    let bots = server.bots().clone();

    let bot = bots
        .homes
        .create_bot(CreateBotRequest {
            name: "Remote Ops Bot".to_string(),
            slug: Some("remote-ops-bot".to_string()),
            default_agent_id: Some("codex".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");

    let item = bots
        .items
        .create_item(CreateBotItemRequest {
            bot_id: bot.id.clone(),
            group_id: None,
            parent_item_id: None,
            title: "Run remote GPU suite".to_string(),
            summary: "Execute GPU benchmarks on remote host".to_string(),
            status: BotItemStatus::Open,
            priority: BotItemPriority::High,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create item");

    let dispatched = bots
        .workers
        .dispatch_worker(DispatchWorkerRequest {
            bot_id: bot.id.clone(),
            item_id: item.id.clone(),
            prompt: "Execute GPU benchmarks".to_string(),
            role_label: Some("GPU Worker".to_string()),
            target_environment_id: Some("host-gpu-01".to_string()),
            target_project_id: Some(project_uuid.to_string()),
            worktree_strategy: BotWorktreeStrategy::Scratch,
            worktree_path: None,
            git_branch: None,
            agent_id: Some("codex".to_string()),
            model_id: None,
            connector_grants: vec![],
            completion_wake: BotWorkerCompletionWake::Silent,
        })
        .await
        .expect("dispatch remote worker");
    assert_eq!(dispatched.status, BotWorkerStatus::Running);
    assert_eq!(
        dispatched.conversation_id.as_deref(),
        Some(remote_conv_1.to_string().as_str())
    );

    let forwarder = PairedHostMcpForwarder::new(data_dir.clone());
    let mut consecutive_errors = HashMap::new();
    let mut event_rx = bots.event_tx.subscribe();

    // Phase 1: Remote thread enters `blocked` with pending permission -> `waiting_for_input`.
    {
        let mut st = remote_state.lock().await;
        st.turn_status = "blocked".to_string();
        st.pending_requests = vec![json!({ "request_id": "perm-1", "title": "Approve" })];
    }
    reconcile_active_remote_workers(&bots, &forwarder, &mut consecutive_errors).await;
    let w_waiting = bots.workers.get_worker(&dispatched.id).await.expect("get worker");
    assert_eq!(w_waiting.status, BotWorkerStatus::WaitingForInput);

    // Phase 2: Remote thread resumes `running` and exposes worktree/branch -> backfill + Running.
    {
        let mut st = remote_state.lock().await;
        st.turn_status = "running".to_string();
        st.pending_requests.clear();
        st.worktree_path = Some("/srv/worktrees/gpu-run-1".to_string());
        st.branch = Some("gpu/bench-1".to_string());
    }
    reconcile_active_remote_workers(&bots, &forwarder, &mut consecutive_errors).await;
    let w_running = bots.workers.get_worker(&dispatched.id).await.expect("get worker");
    assert_eq!(w_running.status, BotWorkerStatus::Running);
    assert_eq!(
        w_running.worktree_path.as_deref(),
        Some("/srv/worktrees/gpu-run-1")
    );
    assert_eq!(w_running.git_branch.as_deref(), Some("gpu/bench-1"));

    // Phase 3: Remote thread completes -> Worker Completed, parent BotItem Done, event emitted.
    {
        let mut st = remote_state.lock().await;
        st.turn_status = "completed".to_string();
    }
    reconcile_active_remote_workers(&bots, &forwarder, &mut consecutive_errors).await;
    let w_done = bots.workers.get_worker(&dispatched.id).await.expect("get worker");
    assert_eq!(w_done.status, BotWorkerStatus::Completed);
    assert_eq!(
        w_done.result_summary.as_deref(),
        Some("All 18 remote tests passed")
    );
    let item_done = bots.items.get_item(&item.id).await.expect("get item");
    assert_eq!(item_done.status, BotItemStatus::Done);

    let mut saw_completed_event = false;
    while let Ok(evt) = event_rx.try_recv() {
        if matches!(
            evt,
            BotHostEvent::BotWorkerUpdated {
                ref worker_run_id,
                status: BotWorkerStatus::Completed,
                ..
            } if worker_run_id == &dispatched.id
        ) {
            saw_completed_event = true;
        }
    }
    assert!(
        saw_completed_event,
        "expected BotHostEvent::BotWorkerUpdated(Completed) after remote settlement"
    );

    // Phase 4: Unreachable remote host settles as Failed after REMOTE_WORKER_MAX_CONSECUTIVE_ERRORS.
    let remote_conv_2 = Uuid::new_v4();
    {
        let mut st = remote_state.lock().await;
        st.conversation_id = remote_conv_2;
        st.turn_status = "running".to_string();
        st.fail_wait = false;
    }
    let item2 = bots
        .items
        .create_item(CreateBotItemRequest {
            bot_id: bot.id.clone(),
            group_id: None,
            parent_item_id: None,
            title: "Unreachable remote host test".to_string(),
            summary: "Verify consecutive failure settlement".to_string(),
            status: BotItemStatus::Open,
            priority: BotItemPriority::Normal,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create item 2");
    let w2 = bots
        .workers
        .dispatch_worker(DispatchWorkerRequest {
            bot_id: bot.id.clone(),
            item_id: item2.id.clone(),
            prompt: "Run job".to_string(),
            role_label: Some("Flaky Worker".to_string()),
            target_environment_id: Some("host-gpu-01".to_string()),
            target_project_id: None,
            worktree_strategy: BotWorktreeStrategy::Scratch,
            worktree_path: None,
            git_branch: None,
            agent_id: Some("codex".to_string()),
            model_id: None,
            connector_grants: vec![],
            completion_wake: BotWorkerCompletionWake::Silent,
        })
        .await
        .expect("dispatch worker 2");

    remote_state.lock().await.fail_wait = true;
    for _ in 0..(REMOTE_WORKER_MAX_CONSECUTIVE_ERRORS - 1) {
        reconcile_active_remote_workers(&bots, &forwarder, &mut consecutive_errors).await;
        let current = bots.workers.get_worker(&w2.id).await.expect("get w2");
        assert_eq!(current.status, BotWorkerStatus::Running);
    }
    reconcile_active_remote_workers(&bots, &forwarder, &mut consecutive_errors).await;
    let w2_failed = bots.workers.get_worker(&w2.id).await.expect("get w2 failed");
    assert_eq!(w2_failed.status, BotWorkerStatus::Failed);
    assert!(
        w2_failed
            .error_message
            .as_deref()
            .unwrap_or_default()
            .contains("unreachable")
    );
    let item2_after = bots.items.get_item(&item2.id).await.expect("get item 2");
    assert_eq!(item2_after.status, BotItemStatus::NeedsYou);

    server_handle.abort();
}

#[test]
fn extract_vibe_image_file_name_validates_and_normalizes_paths() {
    assert_eq!(
        extract_vibe_image_file_name(".vibe-images/abc_shot.png").as_deref(),
        Some("abc_shot.png")
    );
    assert_eq!(
        extract_vibe_image_file_name("./.vibe-images/abc_shot.png").as_deref(),
        Some("abc_shot.png")
    );
    assert_eq!(
        extract_vibe_image_file_name(r".vibe-images\abc_shot.png").as_deref(),
        Some("abc_shot.png")
    );
    assert_eq!(extract_vibe_image_file_name(".vibe-images/"), None);
    assert_eq!(extract_vibe_image_file_name(".vibe-images/.."), None);
    assert_eq!(
        extract_vibe_image_file_name(".vibe-images/nested/shot.png"),
        None
    );
    assert_eq!(extract_vibe_image_file_name("/abs/shot.png"), None);
}

#[tokio::test]
async fn stage_vibe_images_for_workspace_copies_cached_image_and_resolves_prompt_block() {
    use db::models::image::{CreateImage, Image};

    let harness = build_bot_host_test_harness().await;
    let bot = harness
        .bots
        .homes
        .create_bot(api_types::bot_v2::CreateBotRequest {
            name: "Image Bot".to_string(),
            slug: Some("image-bot".to_string()),
            default_agent_id: Some("claude_code".to_string()),
            skip_bootstrap_greeting: true,
            ..Default::default()
        })
        .await
        .expect("create bot");

    let (workspace_id, task_id) = harness
        .bots
        .ensure_bot_home_workspace(&bot)
        .await
        .expect("ensure bot home workspace");

    let png_bytes: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
        b'D', b'R',
    ];
    let file_name = "c7e393aa-235e-4748-9a96-1917e7c5d02f_image.png";
    let cache_dir = harness.bots.data_dir.join("images");
    std::fs::create_dir_all(&cache_dir).expect("mkdir cache");
    std::fs::write(cache_dir.join(file_name), png_bytes).expect("write cached image");

    let stored = Image::create(
        &harness.bots.pool,
        &CreateImage {
            file_path: file_name.to_string(),
            original_name: "image.png".to_string(),
            mime_type: Some("image/png".to_string()),
            size_bytes: png_bytes.len() as i64,
            hash: "bot-stage-image-test-hash".to_string(),
        },
    )
    .await
    .expect("insert image record");

    let relative_ref = format!(".vibe-images/{file_name}");
    harness
        .bots
        .stage_vibe_images_for_workspace(
            workspace_id,
            Path::new(&bot.home_path),
            std::slice::from_ref(&relative_ref),
        )
        .await;

    let staged_path = Path::new(&bot.home_path)
        .join(".vibe-images")
        .join(file_name);
    assert!(
        staged_path.is_file(),
        "staged image must exist at {}",
        staged_path.display()
    );
    assert_eq!(std::fs::read(&staged_path).expect("read staged"), png_bytes);
    assert!(
        Path::new(&bot.home_path)
            .join(".vibe-images")
            .join(".gitignore")
            .is_file()
    );

    let task_images = Image::find_by_task_id(&harness.bots.pool, task_id)
        .await
        .expect("find_by_task_id");
    assert!(
        task_images.iter().any(|img| img.id == stored.id),
        "staged image must be associated with bot workspace task"
    );

    let blocks = conversations::host::workspace_prompt_blocks(
        &bot.home_path,
        "Inspect this image".to_string(),
        std::slice::from_ref(&relative_ref),
        &[],
    )
    .await
    .expect("workspace_prompt_blocks must resolve staged .vibe-images attachment");
    assert!(
        blocks.iter().any(|block| matches!(
            block,
            agents::AgentContentBlock::Image { mime_type, uri, .. }
                if mime_type == "image/png" && uri.as_deref() == Some(relative_ref.as_str())
        )),
        "expected resolved image content block in {blocks:?}"
    );
}
