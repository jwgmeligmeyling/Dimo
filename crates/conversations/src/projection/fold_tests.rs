use agents::{
    AgentId,
    conversation::{
        ConversationAgentConnectionStatus, ConversationEvent, ConversationSessionNotice,
        ConversationTimelineRow, ConversationUsage, TurnUsage,
    },
};
use db::models::conversation_event::{CURRENT_EVENT_VERSION, ConversationEventRecord};
use uuid::Uuid;

use super::merge_reported_turn_usage;
use crate::projection::{
    CONVERSATION_PROJECTION_VERSION, ConversationProjector, rows::tests::diagnostic_record,
};
#[test]
fn newer_event_version_renders_upgrade_guidance() {
    let conversation_id = Uuid::new_v4();
    let timeline = ConversationProjector::project_records(
        conversation_id,
        &[ConversationEventRecord {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: None,
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            sequence: 1,
            source: "test".into(),
            event_kind: "future_event".into(),
            event_version: CURRENT_EVENT_VERSION + 1,
            normalized_json: r#"{"kind":"future_event"}"#.into(),
            raw_json: None,
            idempotency_key: None,
            created_at: chrono::Utc::now(),
        }],
    )
    .expect("future event should degrade to a notice");

    let notice = timeline.rows.iter().find_map(|row| match &row.row {
        ConversationTimelineRow::SessionNotice { notice } => Some(notice),
        _ => None,
    });
    assert_eq!(
        notice.map(|notice| notice.title.as_str()),
        Some("This conversation includes a record from a newer version")
    );
    assert!(
        notice
            .and_then(|notice| notice.message.as_deref())
            .is_some_and(|message| message.contains("Update Dimo"))
    );
}

#[test]
fn unrecognized_ext_notifications_are_not_timeline_notices() {
    let conversation_id = Uuid::new_v4();
    let ext = ConversationEvent::RawDiagnosticRecorded {
        label: "ext_notification".into(),
        payload: Some(serde_json::json!({
            "kind": "ext_notification",
            "method": "x.ai/announcements/update",
        })),
    };
    let skipped = ConversationEvent::RawDiagnosticRecorded {
        label: "session_config_override_skipped".into(),
        payload: Some(serde_json::json!({
            "kind": "session_config_override_skipped",
            "reason": "config_choice_not_found",
            "requested": "model=missing",
        })),
    };
    let user_ack = ConversationEvent::RawDiagnosticRecorded {
        label: "user_message_acknowledged".into(),
        payload: Some(serde_json::json!({
            "kind": "user_message_acknowledged",
            "preview": "hello",
        })),
    };
    let companion = ConversationEvent::RawDiagnosticRecorded {
        label: "companion_capability".into(),
        payload: Some(serde_json::json!({
            "kind": "companion_capability",
            "code": "official_product_mcp_disabled",
        })),
    };
    let timeline = ConversationProjector::project_records(
        conversation_id,
        &[
            diagnostic_record(conversation_id, 1, &ext),
            diagnostic_record(conversation_id, 2, &skipped),
            diagnostic_record(conversation_id, 3, &user_ack),
            diagnostic_record(conversation_id, 4, &companion),
        ],
    )
    .expect("diagnostics should fold");

    let notices: Vec<&ConversationSessionNotice> = timeline
        .rows
        .iter()
        .filter_map(|row| match &row.row {
            ConversationTimelineRow::SessionNotice { notice } => Some(notice),
            _ => None,
        })
        .collect();
    assert_eq!(
        notices.len(),
        1,
        "protocol and capability noise must stay hidden"
    );
    assert_eq!(notices[0].title, "Some session settings weren't applied");
    assert!(notices.iter().all(|notice| {
        notice.title != "Unrecognized session update"
            && notice.title != "用户消息已确认"
            && notice.title != "未识别的代理通知"
    }));
}

#[test]
fn prompt_cancel_requested_is_not_a_timeline_notice() {
    let conversation_id = Uuid::new_v4();
    let cancel = ConversationEvent::RawDiagnosticRecorded {
        label: "prompt_cancel_requested".into(),
        payload: Some(serde_json::json!({
            "kind": "prompt_cancel_requested",
            "prompt_id": Uuid::new_v4(),
        })),
    };
    let acp_update = ConversationEvent::RawDiagnosticRecorded {
        label: "prompt_cancel_requested".into(),
        payload: Some(serde_json::json!({
            "sessionUpdate": "prompt_cancel_requested",
        })),
    };
    let timeline = ConversationProjector::project_records(
        conversation_id,
        &[
            diagnostic_record(conversation_id, 1, &cancel),
            diagnostic_record(conversation_id, 2, &acp_update),
        ],
    )
    .expect("cancel handshake diagnostics should fold");

    assert!(
        timeline
            .rows
            .iter()
            .all(|row| { !matches!(row.row, ConversationTimelineRow::SessionNotice { .. }) }),
        "stopping a turn must not surface a session notice"
    );
}

#[test]
fn agent_session_notices_project_as_warning_cards() {
    let conversation_id = Uuid::new_v4();
    let event = ConversationEvent::RawDiagnosticRecorded {
        label: agents::AGENT_SESSION_NOTICE_KIND.into(),
        payload: Some(serde_json::json!({
            "kind": agents::AGENT_SESSION_NOTICE_KIND,
            "title": "Skill descriptions were shortened to fit the skills context budget.",
            "message": "Skill descriptions were shortened to fit the skills context budget. Codex can still see every skill, but some descriptions are shorter.",
            "severity": "warning",
        })),
    };
    let timeline = ConversationProjector::project_records(
        conversation_id,
        &[diagnostic_record(conversation_id, 1, &event)],
    )
    .expect("agent notice should fold");
    assert_eq!(timeline.rows.len(), 1);
    match &timeline.rows[0].row {
        ConversationTimelineRow::SessionNotice { notice } => {
            assert_eq!(
                notice.title,
                "Skill descriptions were shortened to fit the skills context budget."
            );
            assert_eq!(notice.severity, "warning");
            assert!(
                notice
                    .message
                    .as_deref()
                    .is_some_and(|message| message.contains("Codex can still see every skill"))
            );
        }
        other => panic!("expected session notice, got {other:?}"),
    }
}

#[test]
fn announcement_updates_replace_previous_banners() {
    let conversation_id = Uuid::new_v4();
    let first = ConversationEvent::AnnouncementsUpdated {
        generation: 1,
        notices: vec![ConversationSessionNotice {
            title: "Grok CLI".into(),
            message: Some("A new version is available.".into()),
            severity: "info".into(),
            announcement_id: Some("cli-update".into()),
            action: Some(
                agents::conversation::ConversationNoticeAction::UpdateAgent {
                    agent_id: AgentId::parse("grok").expect("grok"),
                    fallback_url: Some("https://x.ai/cli/install".into()),
                },
            ),
            ..Default::default()
        }],
    };
    let cleared = ConversationEvent::AnnouncementsUpdated {
        generation: 2,
        notices: Vec::new(),
    };
    let first_timeline = ConversationProjector::project_records(
        conversation_id,
        &[ConversationEventRecord {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: None,
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            sequence: 1,
            source: "acp".into(),
            event_kind: "announcements_updated".into(),
            event_version: CURRENT_EVENT_VERSION,
            normalized_json: serde_json::to_string(&first).expect("first json"),
            raw_json: None,
            idempotency_key: None,
            created_at: chrono::Utc::now(),
        }],
    )
    .expect("first announcements");
    assert_eq!(first_timeline.rows.len(), 1);
    assert_eq!(
        first_timeline.rows[0].row_id,
        "notice:announcement:cli-update"
    );

    let cleared_timeline = ConversationProjector::project_records(
        conversation_id,
        &[
            ConversationEventRecord {
                id: Uuid::new_v4(),
                conversation_id,
                turn_id: None,
                binding_id: None,
                connection_id: None,
                prompt_id: None,
                sequence: 1,
                source: "acp".into(),
                event_kind: "announcements_updated".into(),
                event_version: CURRENT_EVENT_VERSION,
                normalized_json: serde_json::to_string(&first).expect("first json"),
                raw_json: None,
                idempotency_key: None,
                created_at: chrono::Utc::now(),
            },
            ConversationEventRecord {
                id: Uuid::new_v4(),
                conversation_id,
                turn_id: None,
                binding_id: None,
                connection_id: None,
                prompt_id: None,
                sequence: 2,
                source: "acp".into(),
                event_kind: "announcements_updated".into(),
                event_version: CURRENT_EVENT_VERSION,
                normalized_json: serde_json::to_string(&cleared).expect("cleared json"),
                raw_json: None,
                idempotency_key: None,
                created_at: chrono::Utc::now(),
            },
        ],
    )
    .expect("cleared announcements");
    assert!(cleared_timeline.rows.is_empty());
}

#[test]
fn host_note_stays_when_announcements_clear() {
    let conversation_id = Uuid::new_v4();
    let note = ConversationEvent::RawDiagnosticRecorded {
        label: "host_note".into(),
        payload: Some(serde_json::json!({
            "kind": "host_note",
            "title": "人设",
            "message": "只评论 diff，不改文件",
            "announcementId": "host-note:persona",
        })),
    };
    let cleared = ConversationEvent::AnnouncementsUpdated {
        generation: 1,
        notices: Vec::new(),
    };
    let timeline = ConversationProjector::project_records(
        conversation_id,
        &[
            diagnostic_record(conversation_id, 1, &note),
            ConversationEventRecord {
                id: Uuid::new_v4(),
                conversation_id,
                turn_id: None,
                binding_id: None,
                connection_id: None,
                prompt_id: None,
                sequence: 2,
                source: "acp".into(),
                event_kind: "announcements_updated".into(),
                event_version: CURRENT_EVENT_VERSION,
                normalized_json: serde_json::to_string(&cleared).expect("cleared json"),
                raw_json: None,
                idempotency_key: None,
                created_at: chrono::Utc::now(),
            },
        ],
    )
    .expect("host note survives");
    assert_eq!(timeline.rows.len(), 1);
    assert_eq!(timeline.rows[0].row_id, "host-note:persona");
    match &timeline.rows[0].row {
        ConversationTimelineRow::SessionNotice { notice } => {
            assert_eq!(notice.message.as_deref(), Some("只评论 diff，不改文件"));
        }
        other => panic!("expected host note, got {other:?}"),
    }
}

#[test]
fn reconnect_progress_notice_replaces_itself_and_clears_on_ready() {
    let conversation_id = Uuid::new_v4();
    let progress = ConversationEvent::RawDiagnosticRecorded {
        label: agents::SESSION_RECONNECT_PROGRESS_KIND.into(),
        payload: Some(serde_json::json!({
            "kind": agents::SESSION_RECONNECT_PROGRESS_KIND,
            "attempt": 3,
            "max": 10,
        })),
    };
    let error = ConversationEvent::RawDiagnosticRecorded {
        label: agents::SESSION_CONNECT_ERROR_KIND.into(),
        payload: Some(serde_json::json!({
            "kind": agents::SESSION_CONNECT_ERROR_KIND,
            "message": "agent connection closed",
        })),
    };
    let ready = ConversationEvent::AgentConnectionStatusChanged {
        status: ConversationAgentConnectionStatus::Ready,
        message: None,
        bound: true,
    };
    let in_progress = ConversationProjector::project_records(
        conversation_id,
        &[diagnostic_record(conversation_id, 1, &progress)],
    )
    .expect("reconnect progress notice");
    let progress_notices: Vec<_> = in_progress
        .rows
        .iter()
        .filter_map(|row| match &row.row {
            ConversationTimelineRow::SessionNotice { notice }
                if notice.connection_status.is_none() && notice.request_status.is_none() =>
            {
                Some(notice)
            }
            _ => None,
        })
        .collect();
    assert_eq!(progress_notices.len(), 1);
    assert!(progress_notices[0].title.contains("Reconnecting 3/10"));

    let retrying = ConversationProjector::project_records(
        conversation_id,
        &[
            diagnostic_record(conversation_id, 1, &progress),
            diagnostic_record(conversation_id, 2, &error),
        ],
    )
    .expect("reconnect notices");
    let notices: Vec<_> = retrying
        .rows
        .iter()
        .filter_map(|row| match &row.row {
            ConversationTimelineRow::SessionNotice { notice }
                if notice.connection_status.is_none() && notice.request_status.is_none() =>
            {
                Some(notice)
            }
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 2);
    assert!(notices.iter().any(|notice| notice.severity == "error"));

    let recovered = ConversationProjector::project_records(
        conversation_id,
        &[
            diagnostic_record(conversation_id, 1, &progress),
            diagnostic_record(conversation_id, 2, &error),
            diagnostic_record(conversation_id, 3, &ready),
        ],
    )
    .expect("ready clears reconnect notices");
    assert!(recovered.rows.iter().all(|row| {
        row.row_id == "status:agent-connection"
            || !matches!(row.row, ConversationTimelineRow::SessionNotice { .. })
    }));
}

#[test]
fn connecting_warning_is_visible_until_the_turn_settles() {
    let conversation_id = Uuid::new_v4();
    let connecting = ConversationEvent::AgentConnectionStatusChanged {
        status: ConversationAgentConnectionStatus::Connecting,
        message: None,
        bound: false,
    };
    let waiting = ConversationProjector::project_records(
        conversation_id,
        &[diagnostic_record(conversation_id, 1, &connecting)],
    )
    .expect("connecting notice");
    let notices: Vec<_> = waiting
        .rows
        .iter()
        .filter_map(|row| match &row.row {
            ConversationTimelineRow::SessionNotice { notice }
                if notice.connection_status.is_none() && notice.request_status.is_none() =>
            {
                Some(notice)
            }
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].severity, "info");
    assert!(notices[0].title.contains("Connecting to agent"));

    let cancelled = ConversationEvent::TurnCancelled { reason: None };
    let settled = ConversationProjector::project_records(
        conversation_id,
        &[
            diagnostic_record(conversation_id, 1, &connecting),
            diagnostic_record(conversation_id, 2, &cancelled),
        ],
    )
    .expect("cancel clears connecting notice");
    assert!(
        settled.rows.iter().all(|row| {
            row.row_id.starts_with("status:")
                || !matches!(row.row, ConversationTimelineRow::SessionNotice { .. })
        }),
        "stopping a hang must remove the connecting warning so the user is not left waiting"
    );
}

#[test]
fn conversation_projection_fixtures_are_present_and_parse() {
    let fixtures = [
        (
            "happy-path",
            include_str!("../../../db/fixtures/conversation-projection/happy-path.json"),
        ),
        (
            "no-assistant-output-error",
            include_str!(
                "../../../db/fixtures/conversation-projection/no-assistant-output-error.json"
            ),
        ),
        (
            "permission-blocked",
            include_str!("../../../db/fixtures/conversation-projection/permission-blocked.json"),
        ),
        (
            "tool-heavy",
            include_str!("../../../db/fixtures/conversation-projection/tool-heavy.json"),
        ),
        (
            "terminal",
            include_str!("../../../db/fixtures/conversation-projection/terminal.json"),
        ),
        (
            "file-change",
            include_str!("../../../db/fixtures/conversation-projection/file-change.json"),
        ),
    ];
    for (expected_name, raw) in fixtures {
        let value: serde_json::Value = serde_json::from_str(raw).expect("fixture json");
        assert_eq!(value["name"], expected_name);
        assert_eq!(value["projectionVersion"], CONVERSATION_PROJECTION_VERSION);
        assert!(value["events"].as_array().is_some_and(|e| !e.is_empty()));
        assert!(
            value["expectedTimeline"]
                .as_array()
                .is_some_and(|r| !r.is_empty())
        );
    }
}

#[test]
fn occupancy_update_keeps_reported_protocol_buckets() {
    let existing = TurnUsage {
        input_tokens: 20,
        output_tokens: 10,
        cache_read_input_tokens: 70,
        ..Default::default()
    };
    let merged = merge_reported_turn_usage(
        Some(existing),
        &ConversationUsage {
            context_used: Some(12_000),
            context_window_max: Some(200_000),
            ..Default::default()
        },
    );
    assert_eq!(
        (
            merged.input_tokens,
            merged.output_tokens,
            merged.cache_read_input_tokens
        ),
        (20, 10, 70)
    );
    assert_eq!(
        (merged.context_used, merged.context_window_max),
        (Some(12_000), Some(200_000))
    );
}

#[test]
fn session_info_notices_and_tool_output_append_fold_cleanly() {
    use agents::conversation::{ContentBlock, ConversationToolCallPatch};
    let (cid, tid) = (Uuid::new_v4(), Uuid::new_v4());
    let with_turn = |seq, ev: &ConversationEvent| {
        let mut r = diagnostic_record(cid, seq, ev);
        r.turn_id = Some(tid);
        r
    };
    let patch = |raw_output_append: Option<&str>, raw_output: Option<serde_json::Value>| {
        ConversationEvent::ToolCallUpsert {
            tool_call: ConversationToolCallPatch {
                tool_call_id: "c1".into(),
                title: Some("Bash".into()),
                kind: Some("execute".into()),
                status: Some("in_progress".into()),
                raw_input: None,
                raw_output,
                raw_output_append: raw_output_append.map(str::to_owned),
                content: None,
                locations: None,
                metadata: None,
                images: Vec::new(),
            },
        }
    };
    let info_on = ConversationEvent::AgentSessionInfoUpdated {
        patch: serde_json::json!({
            "autoCompactionInProgress": true, "trigger": "auto",
            "modelConsistencyWarning": { "requestedModel": "claude-opus-4-6", "servedModel": "claude-sonnet-4-5" },
            "rateLimits": { "utilization": 1.0, "resetAt": "2026-11-15T12:00:00Z" }
        }),
    };
    let info_off = ConversationEvent::AgentSessionInfoUpdated {
        patch: serde_json::json!({ "autoCompactionInProgress": false, "rateLimits": { "isRateLimited": false } }),
    };
    let timeline = ConversationProjector::project_records(
        cid,
        &[
            with_turn(1, &patch(Some("chunk-1\n"), None)),
            with_turn(2, &patch(Some("chunk-2\n"), None)),
            diagnostic_record(cid, 3, &info_on),
        ],
    )
    .expect("projection succeeds");
    assert!(
        timeline
            .rows
            .iter()
            .any(|r| r.row_id == "notice:context-compaction")
    );
    assert!(
        timeline
            .rows
            .iter()
            .any(|r| r.row_id == "notice:model-consistency-warning")
    );
    assert!(
        timeline
            .rows
            .iter()
            .any(|r| r.row_id == "notice:rate-limit")
    );
    let output = timeline.rows.iter().find_map(|r| match &r.row {
        ConversationTimelineRow::MessageTurn { turn, .. } => {
            turn.blocks.iter().find_map(|b| match b {
                ContentBlock::ToolResult { output_preview, .. } => output_preview.clone(),
                _ => None,
            })
        }
        _ => None,
    });
    assert_eq!(output.as_deref(), Some("chunk-1\nchunk-2\n"));
    let cleared = ConversationProjector::project_records(
        cid,
        &[
            diagnostic_record(cid, 1, &info_on),
            diagnostic_record(cid, 2, &info_off),
        ],
    )
    .expect("clears");
    assert!(
        !cleared
            .rows
            .iter()
            .any(|r| r.row_id == "notice:context-compaction" || r.row_id == "notice:rate-limit")
    );
}

#[test]
fn terminal_turn_events_settle_pending_question_requests() {
    use agents::conversation::{ConversationError, ConversationQuestionRequest};
    let cid = Uuid::new_v4();
    let make_question = |tid: Uuid, qid: &str, seq: i64| {
        let ev = ConversationEvent::QuestionRequested {
            request: ConversationQuestionRequest {
                question_id: qid.to_string(),
                prompt: "Proceed?".to_string(),
                options: vec!["Yes".to_string(), "No".to_string()],
                schema: None,
                asked_at: None,
            },
        };
        let mut rec = diagnostic_record(cid, seq, &ev);
        rec.turn_id = Some(tid);
        rec.event_kind = "question_requested".to_string();
        rec
    };
    let make_terminal = |tid: Uuid, seq: i64, ev: ConversationEvent, kind: &str| {
        let mut rec = diagnostic_record(cid, seq, &ev);
        rec.turn_id = Some(tid);
        rec.event_kind = kind.to_string();
        rec
    };

    let t1 = Uuid::new_v4();
    let t2 = Uuid::new_v4();
    let t3 = Uuid::new_v4();
    let timeline = ConversationProjector::project_records(
        cid,
        &[
            make_question(t1, "q-cancel", 1),
            make_terminal(
                t1,
                2,
                ConversationEvent::TurnCancelled { reason: None },
                "turn_cancelled",
            ),
            make_question(t2, "q-interrupt", 3),
            make_terminal(
                t2,
                4,
                ConversationEvent::TurnInterrupted { reason: None },
                "turn_interrupted",
            ),
            make_question(t3, "q-fail", 5),
            make_terminal(
                t3,
                6,
                ConversationEvent::TurnFailed {
                    error: ConversationError::new("boom", None, None),
                },
                "turn_failed",
            ),
        ],
    )
    .expect("projection succeeds");

    let answers: Vec<(String, Option<String>)> = timeline
        .rows
        .iter()
        .filter_map(|row| match &row.row {
            ConversationTimelineRow::QuestionRequest { request, response } => Some((
                request.question_id.clone(),
                response.as_ref().map(|r| r.answer.clone()),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        answers,
        vec![
            ("q-cancel".to_string(), Some("cancelled".to_string())),
            ("q-interrupt".to_string(), Some("cancelled".to_string())),
            ("q-fail".to_string(), Some("cancelled".to_string())),
        ]
    );
}

#[test]
fn tool_call_upsert_deep_merges_subagent_metadata_and_preserves_subagent_kind() {
    use agents::conversation::{ContentBlock, ConversationToolCallPatch};
    let (cid, tid) = (Uuid::new_v4(), Uuid::new_v4());
    let with_turn = |seq, ev: &ConversationEvent| {
        let mut r = diagnostic_record(cid, seq, ev);
        r.turn_id = Some(tid);
        r
    };
    let ev1 = ConversationEvent::ToolCallUpsert {
        tool_call: ConversationToolCallPatch {
            tool_call_id: "sub-1".into(),
            title: Some("Inspect auth".into()),
            kind: Some("subagent".into()),
            status: Some("in_progress".into()),
            raw_input: Some(serde_json::json!({ "description": "Inspect auth" })),
            raw_output: None,
            raw_output_append: None,
            content: None,
            locations: None,
            metadata: Some(serde_json::json!({
                "claudeCode": { "toolName": "Agent", "subagent": true },
                "subagent": { "rawToolName": "Agent", "subagentType": "explore" }
            })),
            images: Vec::new(),
        },
    };
    let ev2 = ConversationEvent::ToolCallUpsert {
        tool_call: ConversationToolCallPatch {
            tool_call_id: "sub-1".into(),
            title: None,
            kind: Some("other".into()),
            status: Some("completed".into()),
            raw_input: None,
            raw_output: Some(serde_json::json!("done")),
            raw_output_append: None,
            content: None,
            locations: None,
            metadata: Some(serde_json::json!({
                "subagent": { "text": "Found 3 handlers" }
            })),
            images: Vec::new(),
        },
    };
    let timeline =
        ConversationProjector::project_records(cid, &[with_turn(1, &ev1), with_turn(2, &ev2)])
            .expect("projection succeeds");
    let block = timeline
        .rows
        .iter()
        .find_map(|row| match &row.row {
            ConversationTimelineRow::MessageTurn { turn, .. } => turn.blocks.iter().find_map(|b| {
                if let ContentBlock::ToolUse {
                    tool_use_id,
                    kind,
                    meta,
                    ..
                } = b
                    && tool_use_id.as_deref() == Some("sub-1")
                {
                    Some((kind.clone(), meta.clone()))
                } else {
                    None
                }
            }),
            _ => None,
        })
        .expect("tool use block exists");
    assert_eq!(block.0.as_deref(), Some("subagent"));
    let meta = block.1.expect("meta exists");
    assert_eq!(meta["claudeCode"]["subagent"], serde_json::json!(true));
    assert_eq!(meta["subagent"]["rawToolName"], serde_json::json!("Agent"));
    assert_eq!(
        meta["subagent"]["subagentType"],
        serde_json::json!("explore")
    );
    assert_eq!(
        meta["subagent"]["text"],
        serde_json::json!("Found 3 handlers")
    );
}
