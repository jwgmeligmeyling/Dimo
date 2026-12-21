use std::{str::FromStr, sync::Mutex as StdMutex};

use agents::{
    AgentContentBlock, AgentId, AgentSessionConfigOverride,
    conversation::{
        AcpCapabilitySnapshot, ConversationAgentConnectionStatus, ConversationEvent,
        ConversationFileChange, SessionLoadFailureReason,
    },
};
use db::models::{
    agent_management::SessionDefaultRepository,
    conversation::{ConversationAgentBindingRecord, ConversationRecord, CreateConversationRecord},
    conversation_event::AppendConversationEvent,
    conversation_turn::{ConversationTurnRecord, CreateConversationTurn},
    session::{Session, SessionStatus},
};
use executors::profile::ExecutorProfileId;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use utils::diff::{Diff, DiffChangeKind};
use uuid::Uuid;

use super::{
    AgentPromptOverrides, ConversationServiceError, agent_prompt_overrides_from_profile,
    checkpoint_before_files, checkpoint_file_change_summary, checkpoint_turn_file_changes,
    conversation_input_blocks_with_display_text, diff_to_conversation_file_change,
    ensure_conversation_has_no_in_flight_turn, host_started_at, is_zombie_in_flight_turn,
    known_acp_session_id, merge_user_prompt_overrides, persist_confirmed_session_controls,
    prune_unreferenced_turn_lock, remember_creation_session_controls, resume_external_session_id,
    session_control_preferences, session_control_replay_plan, turn_predates_this_host,
};

#[test]
fn conversation_selection_outranks_the_agents_last_used_defaults() {
    let agent_defaults = [
        (
            "mode".to_string(),
            serde_json::Value::String("default".into()),
        ),
        (
            "model".to_string(),
            serde_json::Value::String("sonnet".into()),
        ),
        (
            "thought_level".to_string(),
            serde_json::Value::String("low".into()),
        ),
    ];
    let prefs = session_control_preferences(None, &agent_defaults);
    assert_eq!(prefs.mode.as_deref(), Some("default"));
    assert_eq!(
        prefs
            .config
            .iter()
            .map(|item| (item.key.as_str(), item.value.as_str()))
            .collect::<Vec<_>>(),
        vec![("model", "sonnet"), ("thought_level", "low")]
    );

    let binding = ConversationAgentBindingRecord {
        resume_allowed: true,
        invalidated_reason: None,
        connection_id: None,
        continuation_key: None,
        is_resume_head: false,
        id: Uuid::nil(),
        conversation_id: Uuid::nil(),
        agent_id: AgentId::parse("codex").expect("agent id"),
        working_dir: String::new(),
        acp_session_id: None,
        acp_protocol_version: None,
        runtime_version: None,
        acp_version: None,
        load_supported: false,
        resume_supported: false,
        close_supported: false,
        terminal_supported: false,
        additional_directories_supported: false,
        prompt_capabilities_json: "{}".into(),
        session_capabilities_json: "{}".into(),
        client_capabilities_json: "{}".into(),
        mcp_servers_json: "[]".into(),
        modes_json: "[]".into(),
        config_options_json: "[]".into(),
        current_mode: Some("bypassPermissions".into()),
        config_selection_json: r#"{"model":"opus"}"#.into(),
        status: "ready".into(),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    let prefs = session_control_preferences(Some(&binding), &agent_defaults);
    assert_eq!(prefs.mode.as_deref(), Some("bypassPermissions"));
    assert_eq!(
        prefs
            .config
            .iter()
            .map(|item| (item.key.as_str(), item.value.as_str()))
            .collect::<Vec<_>>(),
        vec![("model", "opus"), ("thought_level", "low")]
    );
}

#[test]
fn session_load_failure_messages_are_legible_in_both_languages() {
    use crate::UiLocale::{En, ZhCn};
    let zh = super::session_load_failure_message(ZhCn, &SessionLoadFailureReason::ResourceNotFound);
    assert_eq!(
        zh,
        "代理侧已不存在该会话。可见历史仍在，但 Agent 隐藏上下文已丢失。确认重新绑定后才能继续。"
    );
    let message =
        super::session_load_failure_message(En, &SessionLoadFailureReason::ResourceNotFound);
    assert_eq!(
        message,
        "The agent no longer has this session. Visible history remains, but the agent’s hidden context is lost. Confirm the rebind to continue."
    );
    assert!(
        !zh.contains('?') && !message.contains('?'),
        "message must not contain encoding artifacts"
    );
    let archived = SessionLoadFailureReason::SessionArchived {
        recovery_command: Some("codex unarchive abc".into()),
    };
    assert_eq!(
        super::session_load_failure_message(ZhCn, &archived),
        "代理会话已归档。运行 `codex unarchive abc` 后重新加载。"
    );
    assert_eq!(
        super::session_load_failure_message(En, &archived),
        "The agent session is archived. Run `codex unarchive abc`, then reload."
    );
}

#[test]
fn queued_dispatch_does_not_retry_an_expired_agent_session() {
    let expired = ConversationServiceError::SessionUnavailable {
        code: "resource_not_found",
        message: "gone".into(),
    };
    assert!(
        !expired.should_retry_queued_dispatch(),
        "ResourceNotFound needs rebind; retrying ensure_session_controls storms toasts"
    );
    assert!(
        !ConversationServiceError::AuthenticationRequired("login".into())
            .should_retry_queued_dispatch()
    );
    assert!(
        ConversationServiceError::Internal("agent spawn timeout".into())
            .should_retry_queued_dispatch()
    );
}

/// Regression: a re-established session reports the agent's own defaults, and
/// those reached the UI unchallenged. The conversation would show "Approve for me"
/// after a rebind even though the user had chosen full access and the next turn
/// would run with full access.
#[test]
fn a_re_established_session_replays_the_remembered_selection_over_agent_defaults() {
    let agent_defaults = agents::AgentSessionControlsSnapshot {
        current_mode: Some("default".to_string()),
        config_options: vec![config_option("model", "sonnet")],
        ..Default::default()
    };

    let plan = session_control_replay_plan(
        Some("bypassPermissions".to_string()),
        vec![AgentSessionConfigOverride {
            key: "model".to_string(),
            value: "opus".to_string(),
        }],
        &agent_defaults,
    );

    assert_eq!(plan.mode.as_deref(), Some("bypassPermissions"));
    assert_eq!(
        plan.config_overrides
            .iter()
            .map(|item| (item.key.as_str(), item.value.as_str()))
            .collect::<Vec<_>>(),
        vec![("model", "opus")]
    );
}

/// Antigravity cold resume advertises Default and Gemini 3.8 Flash. A live
/// conversation often has no binding row, so YOLO and Gemini 4 Argon chosen
/// in the composer were never stored and the next resume painted the
/// agent's defaults.
#[tokio::test]
async fn confirmed_yolo_and_gemini_4_argon_survive_a_bindingless_resume() {
    let pool = migrated_pool().await;
    let conversation = ConversationRecord::create(
        &pool,
        Uuid::new_v4(),
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some("Antigravity"),
            initial_prompt: None,
            status: Some(SessionStatus::InProgress),
            executor: Some("antigravity"),
        },
    )
    .await
    .expect("create conversation");
    let antigravity = AgentId::parse("antigravity").expect("agent id");
    Session::update_agent_metadata(
        &pool,
        conversation.id,
        Some("agy-session-1"),
        Some(&antigravity),
    )
    .await
    .expect("store agent id");
    SessionDefaultRepository::new(pool.clone())
        .upsert(
            &antigravity,
            "thinking_level",
            &serde_json::Value::String("high".into()).to_string(),
        )
        .await
        .expect("seed thinking level");

    persist_confirmed_session_controls(&pool, conversation.id, Some("yolo"), &[]).await;
    persist_confirmed_session_controls(
        &pool,
        conversation.id,
        None,
        &[AgentSessionConfigOverride {
            key: "model".into(),
            value: "gemini-4-argon".into(),
        }],
    )
    .await;

    let binding = ConversationAgentBindingRecord::active_for_conversation(&pool, conversation.id)
        .await
        .expect("read binding")
        .expect("confirmed Antigravity controls create a conversation binding");
    let bindings = ConversationAgentBindingRecord::list_for_conversation(&pool, conversation.id)
        .await
        .expect("list bindings");
    assert_eq!(
        bindings.len(),
        1,
        "each confirmed pick updates the same binding"
    );
    assert_eq!(binding.acp_session_id.as_deref(), Some("agy-session-1"));
    assert!(
        binding.mcp_servers_json.contains("dimo-delegation-mcp"),
        "remembering controls must not hide agent mentions"
    );
    let defaults = SessionDefaultRepository::new(pool.clone())
        .list_for_agent(&antigravity)
        .await
        .expect("list defaults")
        .into_iter()
        .filter_map(|record| {
            serde_json::from_str(&record.value_json)
                .ok()
                .map(|value| (record.option_id, value))
        })
        .collect::<Vec<_>>();
    let prefs = session_control_preferences(Some(&binding), &defaults);
    assert_eq!(prefs.mode.as_deref(), Some("yolo"));
    let mut config = prefs
        .config
        .iter()
        .map(|item| (item.key.as_str(), item.value.as_str()))
        .collect::<Vec<_>>();
    config.sort();
    assert_eq!(
        config,
        vec![("model", "gemini-4-argon"), ("thinking_level", "high"),]
    );

    let resumed_defaults = agents::AgentSessionControlsSnapshot {
        current_mode: Some("default".into()),
        config_options: vec![
            config_option("model", "gemini-3.8-flash"),
            config_option("thinking_level", "high"),
        ],
        ..Default::default()
    };
    let plan =
        session_control_replay_plan(prefs.mode.clone(), prefs.config.clone(), &resumed_defaults);
    assert_eq!(plan.mode.as_deref(), Some("yolo"));
    assert_eq!(
        plan.config_overrides
            .iter()
            .map(|item| (item.key.as_str(), item.value.as_str()))
            .collect::<Vec<_>>(),
        vec![("model", "gemini-4-argon")]
    );
}

/// The create form's YOLO pick has to be on the binding before the ACP
/// session exists. Otherwise establishment applies the agent's last-used
/// Default, and a later resume has nothing else to replay.
#[tokio::test]
async fn creation_time_yolo_is_remembered_before_the_acp_session_exists() {
    let pool = migrated_pool().await;
    let conversation = ConversationRecord::create(
        &pool,
        Uuid::new_v4(),
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some("Antigravity"),
            initial_prompt: None,
            status: Some(SessionStatus::Todo),
            executor: Some("antigravity"),
        },
    )
    .await
    .expect("create conversation");
    let antigravity = AgentId::parse("antigravity").expect("agent id");
    Session::update_agent_metadata(&pool, conversation.id, None, Some(&antigravity))
        .await
        .expect("store agent id");
    SessionDefaultRepository::new(pool.clone())
        .upsert(
            &antigravity,
            "mode",
            &serde_json::Value::String("default".into()).to_string(),
        )
        .await
        .expect("seed last-used default mode");

    remember_creation_session_controls(
        &pool,
        conversation.id,
        Some(" yolo "),
        [AgentSessionConfigOverride {
            key: " model ".into(),
            value: " gemini-4-argon ".into(),
        }],
    )
    .await;

    let binding = ConversationAgentBindingRecord::active_for_conversation(&pool, conversation.id)
        .await
        .expect("read binding")
        .expect("creation controls open a binding before ACP exists");
    assert_eq!(binding.acp_session_id, None);
    assert_eq!(binding.current_mode.as_deref(), Some("yolo"));
    let defaults = SessionDefaultRepository::new(pool.clone())
        .list_for_agent(&antigravity)
        .await
        .expect("list defaults")
        .into_iter()
        .filter_map(|record| {
            serde_json::from_str(&record.value_json)
                .ok()
                .map(|value| (record.option_id, value))
        })
        .collect::<Vec<_>>();
    let prefs = session_control_preferences(Some(&binding), &defaults);
    assert_eq!(prefs.mode.as_deref(), Some("yolo"));
    let advertised = agents::AgentSessionControlsSnapshot {
        current_mode: Some("default".into()),
        config_options: vec![config_option("model", "gemini-3.8-flash")],
        ..Default::default()
    };
    let plan = session_control_replay_plan(prefs.mode.clone(), prefs.config.clone(), &advertised);
    assert_eq!(plan.mode.as_deref(), Some("yolo"));
    assert_eq!(
        plan.config_overrides
            .iter()
            .map(|item| (item.key.as_str(), item.value.as_str()))
            .collect::<Vec<_>>(),
        vec![("model", "gemini-4-argon")]
    );

    remember_creation_session_controls(&pool, conversation.id, Some("   "), std::iter::empty())
        .await;
    let unchanged = ConversationAgentBindingRecord::active_for_conversation(&pool, conversation.id)
        .await
        .expect("read binding")
        .expect("blank mode does not drop the binding");
    assert_eq!(unchanged.current_mode.as_deref(), Some("yolo"));
}

/// Replaying a value the session already holds is not free: some agents rebuild
/// dependent options on every `set_config_option`.
#[test]
fn a_remembered_selection_the_session_already_holds_is_not_replayed() {
    let already_applied = agents::AgentSessionControlsSnapshot {
        current_mode: Some("bypassPermissions".to_string()),
        config_options: vec![config_option("model", "opus")],
        ..Default::default()
    };

    let plan = session_control_replay_plan(
        Some("bypassPermissions".to_string()),
        vec![AgentSessionConfigOverride {
            key: "model".to_string(),
            value: "opus".to_string(),
        }],
        &already_applied,
    );

    assert_eq!(plan, Default::default());
}

fn config_option(key: &str, value: &str) -> agents::AgentSessionConfigOption {
    agents::AgentSessionConfigOption {
        key: key.to_string(),
        label: key.to_string(),
        description: None,
        category: None,
        value: Some(serde_json::Value::String(value.to_string())),
        choices: Vec::new(),
        dependency: None,
    }
}

/// Dispatch holds this mutex across claim → Turn commit. Starting that Turn
/// must not lock it again: tokio Mutex is not reentrant, and the hang is the
/// user-visible "generating" with no timeline message and a queued input.
#[tokio::test]
async fn the_conversation_turn_lock_cannot_be_reacquired_by_the_holding_task() {
    use std::sync::Arc;

    use tokio::sync::Mutex;

    let lock = Arc::new(Mutex::new(()));
    let _guard = lock.lock().await;
    assert!(
        lock.try_lock().is_err(),
        "dispatch_next_queued_input must call commit_new_turn while holding the lock, not start_turn_under_lock"
    );
}

/// Regression: `forget_conversation_runtime` used to evict the turn mutex while
/// `truncate_to_turn` / `rebind_session` still held its guard, so the next
/// `or_insert` minted a second mutex and two tasks could run turns concurrently.
#[tokio::test]
async fn a_held_turn_lock_survives_pruning_and_keeps_its_identity() {
    use std::{collections::HashMap, sync::Arc};

    use tokio::sync::Mutex;

    let conversation_id = Uuid::new_v4();
    let mut locks: HashMap<Uuid, Arc<Mutex<()>>> = HashMap::new();
    let lock = Arc::clone(locks.entry(conversation_id).or_default());
    let _guard = lock.lock().await;

    prune_unreferenced_turn_lock(&mut locks, conversation_id);

    let same_lock = Arc::clone(
        locks
            .get(&conversation_id)
            .expect("a referenced turn lock must not be pruned"),
    );
    assert!(Arc::ptr_eq(&lock, &same_lock));
    assert!(
        same_lock.try_lock().is_err(),
        "the surviving lock must still be the one the guard holds"
    );

    drop(_guard);
    drop(same_lock);
    drop(lock);
    prune_unreferenced_turn_lock(&mut locks, conversation_id);
    assert!(
        !locks.contains_key(&conversation_id),
        "an unreferenced turn lock must be pruned so the map stays bounded"
    );
}

async fn migrated_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory db");
    sqlx::migrate!("../db/migrations")
        .run(&pool)
        .await
        .expect("run migrations");
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .expect("disable foreign keys");
    pool
}

#[tokio::test]
async fn host_restart_closes_ready_connection_even_after_binding_event() {
    let pool = migrated_pool().await;
    let conversation = seed_conversation_with_active_turn(&pool).await;
    let events = [
        serde_json::json!({"kind":"agent_connection_status_changed","status":"ready","bound":true}),
        serde_json::json!({"kind":"agent_binding_ready","acp_session_id":"acp-session","capabilities":{}}),
    ];
    for event in events {
        let normalized = event.to_string();
        crate::ConversationEventAppender::append(
            &pool,
            AppendConversationEvent {
                id: Uuid::new_v4(),
                conversation_id: conversation.id,
                turn_id: None,
                binding_id: None,
                connection_id: Some("previous-host-connection"),
                prompt_id: None,
                source: "runtime",
                event_kind: event["kind"].as_str().unwrap(),
                normalized_json: &normalized,
                raw_json: None,
                idempotency_key: None,
            },
        )
        .await
        .unwrap();
    }
    let count = super::recover::reconcile_orphaned_connecting_conversations_in_pool(&pool, None)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let fold = crate::ConversationProjector::fold(&pool, conversation.id)
        .await
        .unwrap();
    assert!(fold.side_rows.iter().any(|row| matches!(&row.row,
            agents::conversation::ConversationTimelineRow::SessionNotice {notice}
            if notice.connection_status.as_ref().is_some_and(|status| status.status == ConversationAgentConnectionStatus::Closed && !status.bound))));
    assert_eq!(
        super::recover::reconcile_orphaned_connecting_conversations_in_pool(&pool, None)
            .await
            .unwrap(),
        0
    );
}

#[derive(Default)]
struct RecordingConversationEventPublisher {
    published_sequences: StdMutex<Vec<i64>>,
}

#[async_trait::async_trait]
impl super::ConversationEventPublisher for RecordingConversationEventPublisher {
    async fn publish(&self, record: &db::models::conversation_event::ConversationEventRecord) {
        self.published_sequences
            .lock()
            .expect("publisher lock")
            .push(record.sequence);
    }
}

#[tokio::test]
async fn append_boundary_publishes_committed_event_before_returning() {
    let pool = migrated_pool().await;
    let conversation_id = Uuid::new_v4();
    ConversationRecord::create(
        &pool,
        conversation_id,
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some("Publish boundary"),
            initial_prompt: None,
            status: Some(SessionStatus::InProgress),
            executor: Some("agent"),
        },
    )
    .await
    .expect("create conversation");
    let event = ConversationEvent::AgentConnectionStatusChanged {
        status: ConversationAgentConnectionStatus::Closed,
        message: None,
        bound: false,
    };
    let normalized_json = serde_json::to_string(&event).expect("serialize event");
    let publisher = RecordingConversationEventPublisher::default();

    let record = super::append_and_publish_conversation_event(
        &pool,
        &publisher,
        AppendConversationEvent {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id: None,
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            source: "runtime",
            event_kind: "agent_connection_status_changed",
            normalized_json: &normalized_json,
            raw_json: None,
            idempotency_key: Some("publish-boundary"),
        },
    )
    .await
    .expect("append and publish");

    assert_eq!(
        *publisher
            .published_sequences
            .lock()
            .expect("publisher lock"),
        vec![record.sequence]
    );
}

async fn seed_conversation_with_active_turn(pool: &SqlitePool) -> ConversationRecord {
    let conversation_id = Uuid::new_v4();
    ConversationRecord::create(
        pool,
        conversation_id,
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some("Guard test"),
            initial_prompt: Some("hello"),
            status: Some(SessionStatus::InProgress),
            executor: Some("agent"),
        },
    )
    .await
    .expect("create conversation");

    let turn = ConversationTurnRecord::create_pending(
        pool,
        Uuid::new_v4(),
        CreateConversationTurn {
            conversation_id,
            prompt_id: None,
            text_preview: Some("hello"),
            input_blocks_json: r#"[{"kind":"text","text":"hello"}]"#,
        },
    )
    .await
    .expect("create turn");
    ConversationRecord::update_active_turn(pool, conversation_id, Some(turn.id))
        .await
        .expect("set active turn");

    ConversationRecord::find_by_id(pool, conversation_id)
        .await
        .expect("find conversation")
        .expect("conversation exists")
}

#[tokio::test]
async fn prepared_external_session_id_survives_until_first_turn() {
    let pool = migrated_pool().await;
    let conversation = ConversationRecord::create(
        &pool,
        Uuid::new_v4(),
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some("Prepared"),
            initial_prompt: None,
            status: Some(SessionStatus::Todo),
            executor: Some("codex"),
        },
    )
    .await
    .unwrap();
    let codex = AgentId::parse("codex").unwrap();
    Session::update_agent_metadata(
        &pool,
        conversation.id,
        Some("external-prepared-1"),
        Some(&codex),
    )
    .await
    .unwrap();
    let persisted = Session::find_by_id(&pool, conversation.id)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        known_acp_session_id(None, Some(&persisted), &AgentId::parse("codex").unwrap()).as_deref(),
        Some("external-prepared-1")
    );
    assert_eq!(
        known_acp_session_id(
            None,
            Some(&persisted),
            &AgentId::parse("claude_code").unwrap()
        ),
        None
    );
}

#[test]
fn stored_thread_id_is_resumed_even_when_the_binding_never_advertised_restore() {
    // 0.2.6 still forked Codex threads because resume was gated on
    // resume_supported/load_supported. Old bindings often stored the
    // real thread id with both flags false, so follow-up called
    // session/new and Codex APP showed a new thread B.
    assert_eq!(
        resume_external_session_id(Some("codex-thread-a".to_string()), false).as_deref(),
        Some("codex-thread-a")
    );
    assert_eq!(
        resume_external_session_id(Some("claude-original-session".to_string()), false).as_deref(),
        Some("claude-original-session")
    );
}

#[test]
fn placeholder_and_live_sessions_do_not_call_session_resume() {
    assert_eq!(
        resume_external_session_id(Some("".to_string()), false),
        None
    );
    assert_eq!(
        resume_external_session_id(Some("dimo-new-session-abc".to_string()), false),
        None
    );
    assert_eq!(
        resume_external_session_id(Some("pending-abc".to_string()), false),
        None
    );
    assert_eq!(
        resume_external_session_id(Some("prepared-abc".to_string()), false),
        None
    );
    assert_eq!(
        resume_external_session_id(Some("acp-live-1".to_string()), true),
        None
    );
}

fn sample_binding(
    agent_id: AgentId,
    acp_session_id: &str,
    resume_supported: bool,
) -> ConversationAgentBindingRecord {
    ConversationAgentBindingRecord {
        resume_allowed: true,
        invalidated_reason: None,
        connection_id: None,
        continuation_key: None,
        is_resume_head: false,
        id: Uuid::new_v4(),
        conversation_id: Uuid::new_v4(),
        agent_id,
        working_dir: "/tmp".to_string(),
        acp_session_id: Some(acp_session_id.to_string()),
        acp_protocol_version: None,
        runtime_version: None,
        acp_version: None,
        load_supported: resume_supported,
        resume_supported,
        close_supported: false,
        terminal_supported: false,
        additional_directories_supported: false,
        prompt_capabilities_json: "{}".to_string(),
        session_capabilities_json: "{}".to_string(),
        client_capabilities_json: "{}".to_string(),
        mcp_servers_json: "[]".to_string(),
        modes_json: "[]".to_string(),
        config_options_json: "[]".to_string(),
        current_mode: None,
        config_selection_json: "{}".to_string(),
        status: "ready".to_string(),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    }
}

#[test]
fn restorable_binding_uses_the_newest_real_id_and_ignores_older_threads() {
    let codex = AgentId::parse("codex").unwrap();
    let older = sample_binding(codex.clone(), "thread-old", true);
    let newer = sample_binding(codex.clone(), "thread-new", false);
    assert_eq!(
        super::restorable_agent_binding(&[older.clone(), newer], &codex)
            .and_then(|binding| binding.acp_session_id.clone())
            .as_deref(),
        Some("thread-new")
    );

    let rebound = sample_binding(codex.clone(), "dimo-new-session-rebound", false);
    assert!(
        super::restorable_agent_binding(&[older, rebound], &codex).is_none(),
        "a rebind placeholder must not resume the abandoned older thread"
    );
}

#[test]
fn stop_then_continue_resumes_stored_id_when_acp_session_is_unbound() {
    // A live connection id without a bound ACP session (cancel never
    // acknowledged) must resume this conversation's stored id, not skip
    // restore and call session/new.
    let resume_a = resume_external_session_id(Some("acp-session-a".to_string()), false);
    let resume_b = resume_external_session_id(Some("acp-session-b".to_string()), false);
    assert_eq!(resume_a.as_deref(), Some("acp-session-a"));
    assert_eq!(resume_b.as_deref(), Some("acp-session-b"));
    assert_ne!(resume_a, resume_b);
    assert_eq!(
        resume_external_session_id(Some("acp-session-a".to_string()), true),
        None
    );
}

#[test]
fn zombie_in_flight_turn_is_only_the_dead_process_case() {
    assert!(
        is_zombie_in_flight_turn(true, false, false),
        "a running turn with no process cannot complete"
    );
    assert!(
        !is_zombie_in_flight_turn(true, false, true),
        "handshake still has a live process before session/resume binds"
    );
    assert!(
        !is_zombie_in_flight_turn(true, true, true),
        "a bound live session is generating, not a zombie"
    );
    assert!(!is_zombie_in_flight_turn(false, false, false));
}

#[test]
fn restart_interrupt_only_applies_to_turns_from_the_previous_host() {
    let started = host_started_at();
    assert!(!turn_predates_this_host(started));
    assert!(!turn_predates_this_host(
        started + chrono::Duration::seconds(1)
    ));
    assert!(turn_predates_this_host(
        started - chrono::Duration::seconds(1)
    ));
}

#[test]
fn conversation_start_turn_maps_agent_blocks_to_input_blocks() {
    let blocks = conversation_input_blocks_with_display_text(
        &[
            AgentContentBlock::Text {
                text: "hello".to_string(),
            },
            AgentContentBlock::Image {
                data: "abc".to_string(),
                mime_type: "image/png".to_string(),
                uri: Some("image.png".to_string()),
            },
        ],
        "hello",
        None,
    );

    assert_eq!(blocks.len(), 2);
}

#[test]
fn hidden_agent_suffix_is_not_persisted_in_the_visible_user_message() {
    let blocks = conversation_input_blocks_with_display_text(
        &[
            AgentContentBlock::Text {
                text: "visible request\n\nhidden commit instruction".to_string(),
            },
            AgentContentBlock::Image {
                data: "abc".to_string(),
                mime_type: "image/png".to_string(),
                uri: Some("image.png".to_string()),
            },
        ],
        "visible request",
        None,
    );

    assert!(matches!(
        &blocks[0],
        agents::conversation::ConversationInputBlock::Text { text }
            if text == "visible request"
    ));
    assert_eq!(blocks.len(), 2);
}

#[test]
fn space_origin_is_a_protocol_block_ahead_of_display_text() {
    let origin = agents::CollaborationSpaceOrigin {
        space_id: "space-1".to_string(),
        thread_kind: "group".to_string(),
        sender_kind: "member".to_string(),
        sender_nickname: "小A".to_string(),
        sender_conversation_id: Some("conv-a".to_string()),
        sender_member_id: Some("member-a".to_string()),
    };
    let blocks = conversation_input_blocks_with_display_text(
        &[AgentContentBlock::Text {
            text: "full wrapper".to_string(),
        }],
        "请核对接口",
        Some(&origin),
    );
    assert!(matches!(
        &blocks[0],
        agents::conversation::ConversationInputBlock::Protocol { content }
            if content["kind"] == "collaboration_space_origin"
                && content["senderNickname"] == "小A"
                && content["threadKind"] == "group"
    ));
    assert!(matches!(
        &blocks[1],
        agents::conversation::ConversationInputBlock::Text { text }
            if text == "请核对接口"
    ));
}

#[test]
fn user_prompt_overrides_take_precedence_over_profile_defaults() {
    let mut overrides = AgentPromptOverrides {
        mode_override: Some("plan".to_string()),
        config_overrides: vec![AgentSessionConfigOverride {
            key: "reasoning".to_string(),
            value: "low".to_string(),
        }],
    };

    merge_user_prompt_overrides(
        &mut overrides,
        Some("code".to_string()),
        vec![
            // Overrides the existing key…
            AgentSessionConfigOverride {
                key: "reasoning".to_string(),
                value: "high".to_string(),
            },
            // …and adds a new one.
            AgentSessionConfigOverride {
                key: "verbosity".to_string(),
                value: "concise".to_string(),
            },
        ],
    );

    assert_eq!(overrides.mode_override.as_deref(), Some("code"));
    assert_eq!(overrides.config_overrides.len(), 2);
    let reasoning = overrides
        .config_overrides
        .iter()
        .find(|o| o.key == "reasoning")
        .unwrap();
    assert_eq!(reasoning.value, "high");
}

#[test]
fn blank_user_mode_override_keeps_the_default() {
    let mut overrides = AgentPromptOverrides {
        mode_override: Some("plan".to_string()),
        config_overrides: Vec::new(),
    };

    merge_user_prompt_overrides(&mut overrides, Some("   ".to_string()), Vec::new());

    assert_eq!(overrides.mode_override.as_deref(), Some("plan"));
}

#[test]
fn local_acp_runtime_profiles_do_not_inject_session_controls() {
    for agent_id in [
        "codex",
        "claude_code",
        "opencode",
        "gemini",
        "openclaw",
        "cline",
        "hermes",
        "registry_generic",
    ] {
        let profile = ExecutorProfileId {
            executor: AgentId::parse(agent_id).unwrap(),
            variant: Some("PLAN".to_string()),
            model: Some("stale-profile-model".to_string()),
            fast_mode: Some(true),
            reasoning_effort: Some("high".to_string()),
        };

        let overrides = agent_prompt_overrides_from_profile(&profile.executor, Some(&profile));

        assert_eq!(
            overrides.mode_override, None,
            "{agent_id} profile must not write an unverified mode"
        );
        assert!(
            overrides.config_overrides.is_empty(),
            "{agent_id} profile must not write unverified session controls"
        );
    }
}

#[test]
fn catalog_managed_agent_explicit_session_controls_survive_profile_suppression() {
    let profile = ExecutorProfileId {
        executor: AgentId::parse("codex").unwrap(),
        variant: Some("GPT_5_5".to_string()),
        model: Some("stale-profile-model".to_string()),
        fast_mode: Some(true),
        reasoning_effort: Some("high".to_string()),
    };
    let mut overrides = agent_prompt_overrides_from_profile(&profile.executor, Some(&profile));

    // These are the controls the user picked from the verified persisted catalog
    // (or the live ACP selector) when creating the first session.
    merge_user_prompt_overrides(
        &mut overrides,
        Some("plan".to_string()),
        vec![
            AgentSessionConfigOverride {
                key: "model".to_string(),
                value: "gpt-5.6-sol".to_string(),
            },
            AgentSessionConfigOverride {
                key: "reasoning_effort".to_string(),
                value: "xhigh".to_string(),
            },
            AgentSessionConfigOverride {
                key: "fast_mode".to_string(),
                value: "true".to_string(),
            },
        ],
    );

    assert_eq!(overrides.mode_override.as_deref(), Some("plan"));
    assert_eq!(
        overrides.config_overrides,
        vec![
            AgentSessionConfigOverride {
                key: "model".to_string(),
                value: "gpt-5.6-sol".to_string(),
            },
            AgentSessionConfigOverride {
                key: "reasoning_effort".to_string(),
                value: "xhigh".to_string(),
            },
            AgentSessionConfigOverride {
                key: "fast_mode".to_string(),
                value: "true".to_string(),
            },
        ]
    );
}

#[test]
fn generic_acp_profiles_do_not_inject_unadvertised_overrides() {
    let profile = ExecutorProfileId {
        executor: AgentId::parse("qa_mock").unwrap(),
        variant: None,
        model: Some("qa-model".to_string()),
        fast_mode: Some(true),
        reasoning_effort: Some("high".to_string()),
    };

    let overrides = agent_prompt_overrides_from_profile(&profile.executor, Some(&profile));

    assert_eq!(overrides.mode_override, None);
    assert!(overrides.config_overrides.is_empty());
}

#[test]
fn conversation_capabilities_are_conservative_until_handshake_event() {
    let capabilities = AcpCapabilitySnapshot::default();

    assert!(!capabilities.prompt.text);
    assert!(!capabilities.prompt.image);
    assert!(!capabilities.load_session);
    assert!(!capabilities.close_session);
    assert!(!capabilities.terminal);
}

#[test]
fn conversation_checkpoint_file_changes_map_git_diffs() {
    let change = diff_to_conversation_file_change(Diff {
        change: DiffChangeKind::Renamed,
        old_path: Some("src/old.rs".to_string()),
        new_path: Some("src/new.rs".to_string()),
        old_content: None,
        new_content: None,
        content_omitted: false,
        additions: Some(4),
        deletions: Some(1),
        repo_id: None,
    })
    .expect("file change");

    assert_eq!(change.path, "src/new.rs");
    assert_eq!(change.old_path.as_deref(), Some("src/old.rs"));
    assert_eq!(change.change_kind, "renamed");
    assert_eq!(change.additions, Some(4));
    assert_eq!(
        checkpoint_file_change_summary(&[change]),
        "1 file(s) changed: 0 added, 0 modified, 0 deleted, 1 renamed"
    );
}

#[test]
fn checkpoint_file_summary_excludes_preexisting_worktree_changes() {
    let existing = ConversationFileChange {
        path: "src/existing.rs".to_string(),
        change_kind: "modified".to_string(),
        additions: Some(2),
        deletions: Some(1),
        old_path: None,
        repo_id: None,
        repo_name: None,
    };
    let snapshot = serde_json::json!({
        "repos": [{ "repoId": "repo-1", "files": [existing.clone()] }]
    })
    .to_string();

    let before = checkpoint_before_files(Some(&snapshot), "repo-1");
    let current = vec![existing];

    assert!(current.iter().all(|file| before.contains(file)));
    assert!(!current.into_iter().any(|file| !before.contains(&file)));
}

fn modified_diff(path: &str, old_content: &str, new_content: &str) -> Diff {
    Diff {
        change: DiffChangeKind::Modified,
        old_path: Some(path.to_string()),
        new_path: Some(path.to_string()),
        old_content: Some(old_content.to_string()),
        new_content: Some(new_content.to_string()),
        content_omitted: false,
        additions: None,
        deletions: None,
        repo_id: None,
    }
}

#[test]
fn checkpoint_file_summary_only_reports_changes_made_after_turn_start() {
    let before = vec![
        modified_diff("src/already-dirty.ts", "base\n", "base\nlocal\n"),
        modified_diff("src/untouched.ts", "old\n", "old\nlocal\n"),
    ];
    let after = vec![
        modified_diff("src/already-dirty.ts", "base\n", "base\nlocal\nagent\n"),
        modified_diff("src/untouched.ts", "old\n", "old\nlocal\n"),
        modified_diff("src/new-change.ts", "before\n", "after\n"),
    ];

    let files = checkpoint_turn_file_changes(&before, &after);

    assert_eq!(files.len(), 2);
    assert_eq!(files[0].path, "src/already-dirty.ts");
    assert_eq!(files[0].change_kind, "modified");
    assert_eq!(files[0].additions, Some(1));
    assert_eq!(files[0].deletions, Some(0));
    assert_eq!(files[1].path, "src/new-change.ts");
    assert_eq!(files[1].additions, Some(1));
    assert_eq!(files[1].deletions, Some(1));
}

#[test]
fn checkpoint_file_summary_omits_a_preexisting_change_when_unchanged() {
    let before = vec![modified_diff("src/dirty.ts", "base\n", "base\nlocal\n")];
    let after = before.clone();

    assert!(checkpoint_turn_file_changes(&before, &after).is_empty());
}

#[tokio::test]
async fn in_flight_active_turn_blocks_starting_another_turn() {
    let pool = migrated_pool().await;
    let conversation = seed_conversation_with_active_turn(&pool).await;

    let error = ensure_conversation_has_no_in_flight_turn(&pool, &conversation)
        .await
        .expect_err("pending active turn should block");

    assert!(matches!(
        error,
        ConversationServiceError::Conflict(message) if message.contains("active turn")
    ));
}

#[tokio::test]
async fn terminal_active_turn_does_not_block_next_turn() {
    let pool = migrated_pool().await;
    let conversation = seed_conversation_with_active_turn(&pool).await;
    let active_turn_id = conversation
        .active_turn_id
        .expect("seeded conversation has active turn");

    ConversationTurnRecord::mark_completed(&pool, active_turn_id, Some("end_turn"), None, None)
        .await
        .expect("mark completed");

    ensure_conversation_has_no_in_flight_turn(&pool, &conversation)
        .await
        .expect("completed active turn should not block");
}

#[tokio::test]
async fn backfilled_initial_mode_isolates_conversation_from_other_sessions_global_defaults() {
    let pool = migrated_pool().await;
    let claude = AgentId::parse("claude_code").expect("agent id");

    let conv_a = ConversationRecord::create(
        &pool,
        Uuid::new_v4(),
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some("Session A"),
            initial_prompt: None,
            status: Some(SessionStatus::InProgress),
            executor: Some("claude_code"),
        },
    )
    .await
    .expect("create conv A");
    ConversationAgentBindingRecord::create(
        &pool,
        Uuid::new_v4(),
        db::models::conversation::CreateConversationAgentBinding {
            conversation_id: conv_a.id,
            agent_id: &claude,
            working_dir: "/work",
            acp_session_id: None,
            continuation_key: None,
            acp_protocol_version: None,
            runtime_version: None,
            acp_version: None,
            load_supported: false,
            resume_supported: false,
            close_supported: false,
            terminal_supported: false,
            additional_directories_supported: false,
            prompt_capabilities_json: "{}",
            session_capabilities_json: "{}",
            client_capabilities_json: "{}",
            mcp_servers_json: "[]",
            modes_json: "[]",
            config_options_json: "[]",
            current_mode: None,
            config_selection_json: "{}",
            status: db::models::conversation::BindingStatus::Ready,
        },
    )
    .await
    .expect("create binding A");

    // Conversation A locks its initial mode upon receiving SessionModes.
    ConversationAgentBindingRecord::backfill_initial_mode(&pool, conv_a.id, "acceptEdits")
        .await
        .expect("backfill mode A");

    // Conversation B changes mode to bypassPermissions, updating global agent_session_defaults.
    let conv_b = ConversationRecord::create(
        &pool,
        Uuid::new_v4(),
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some("Session B"),
            initial_prompt: None,
            status: Some(SessionStatus::InProgress),
            executor: Some("claude_code"),
        },
    )
    .await
    .expect("create conv B");
    Session::update_agent_metadata(&pool, conv_b.id, Some("claude-b"), Some(&claude))
        .await
        .expect("bind agent B");
    persist_confirmed_session_controls(&pool, conv_b.id, Some("bypassPermissions"), &[]).await;

    // Resolving preferences for Conversation A must stay pinned to acceptEdits.
    let binding_a = ConversationAgentBindingRecord::active_for_conversation(&pool, conv_a.id)
        .await
        .expect("read binding A");
    let global_defaults: Vec<(String, serde_json::Value)> =
        SessionDefaultRepository::new(pool.clone())
            .list_for_agent(&claude)
            .await
            .expect("list defaults")
            .into_iter()
            .filter_map(|record| {
                serde_json::from_str(&record.value_json)
                    .ok()
                    .map(|value| (record.option_id, value))
            })
            .collect();
    let prefs_a = session_control_preferences(binding_a.as_ref(), &global_defaults);
    assert_eq!(prefs_a.mode.as_deref(), Some("acceptEdits"));

    // A brand-new conversation with no binding still inherits global default `bypassPermissions`.
    let prefs_new = session_control_preferences(None, &global_defaults);
    assert_eq!(prefs_new.mode.as_deref(), Some("bypassPermissions"));
}

#[tokio::test]
async fn remembered_target_binding_mode_survives_cold_handoff_lookup() {
    let pool = migrated_pool().await;
    let codex = AgentId::parse("codex").expect("codex");
    let claude = AgentId::parse("claude_code").expect("claude");

    let conv = ConversationRecord::create(
        &pool,
        Uuid::new_v4(),
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some("Handoff"),
            initial_prompt: None,
            status: Some(SessionStatus::InProgress),
            executor: Some("codex"),
        },
    )
    .await
    .expect("create conv");

    // Prior Codex binding had `plan`, then conversation switched to Claude (`acceptEdits`).
    ConversationAgentBindingRecord::create(
        &pool,
        Uuid::new_v4(),
        db::models::conversation::CreateConversationAgentBinding {
            conversation_id: conv.id,
            agent_id: &codex,
            working_dir: "/work",
            acp_session_id: Some("codex-prev"),
            continuation_key: None,
            acp_protocol_version: None,
            runtime_version: None,
            acp_version: None,
            load_supported: false,
            resume_supported: false,
            close_supported: false,
            terminal_supported: false,
            additional_directories_supported: false,
            prompt_capabilities_json: "{}",
            session_capabilities_json: "{}",
            client_capabilities_json: "{}",
            mcp_servers_json: "[]",
            modes_json: "[]",
            config_options_json: "[]",
            current_mode: Some("plan"),
            config_selection_json: "{}",
            status: db::models::conversation::BindingStatus::Closed,
        },
    )
    .await
    .expect("create codex binding");
    ConversationAgentBindingRecord::create(
        &pool,
        Uuid::new_v4(),
        db::models::conversation::CreateConversationAgentBinding {
            conversation_id: conv.id,
            agent_id: &claude,
            working_dir: "/work",
            acp_session_id: Some("claude-active"),
            continuation_key: None,
            acp_protocol_version: None,
            runtime_version: None,
            acp_version: None,
            load_supported: false,
            resume_supported: false,
            close_supported: false,
            terminal_supported: false,
            additional_directories_supported: false,
            prompt_capabilities_json: "{}",
            session_capabilities_json: "{}",
            client_capabilities_json: "{}",
            mcp_servers_json: "[]",
            modes_json: "[]",
            config_options_json: "[]",
            current_mode: Some("acceptEdits"),
            config_selection_json: "{}",
            status: db::models::conversation::BindingStatus::Ready,
        },
    )
    .await
    .expect("create claude binding");

    // Global Codex default is `full-access`.
    let global_codex_defaults = vec![(
        "mode".to_string(),
        serde_json::Value::String("full-access".into()),
    )];

    // When cold-handing off back to Codex, lookup of prior Codex binding recovers `plan`.
    let remembered = ConversationAgentBindingRecord::list_for_conversation(&pool, conv.id)
        .await
        .expect("list bindings")
        .into_iter()
        .rev()
        .find(|binding| binding.agent_id == codex);
    let prefs = session_control_preferences(remembered.as_ref(), &global_codex_defaults);
    assert_eq!(prefs.mode.as_deref(), Some("plan"));
}

#[tokio::test]
async fn offline_zero_turn_selection_persists_to_binding_and_plans_first_turn_replay() {
    let pool = migrated_pool().await;
    let antigravity = agents::AgentId::parse("antigravity").expect("antigravity");
    let conv = ConversationRecord::create(
        &pool,
        Uuid::new_v4(),
        CreateConversationRecord {
            workspace_id: Uuid::new_v4(),
            task_id: None,
            title: Some("Lazy Antigravity"),
            initial_prompt: None,
            status: Some(SessionStatus::InProgress),
            executor: Some("antigravity"),
        },
    )
    .await
    .expect("create conv");
    db::models::session::Session::update_agent_metadata(&pool, conv.id, None, Some(&antigravity))
        .await
        .expect("set agent_id");

    // Simulate offline mode + model/effort selection before any live agent process exists.
    let overrides = vec![
        agents::AgentSessionConfigOverride {
            key: "model".to_string(),
            value: "gemini-3-pro".to_string(),
        },
        agents::AgentSessionConfigOverride {
            key: "thought_level".to_string(),
            value: "high".to_string(),
        },
    ];
    super::binding::persist_confirmed_session_controls_strict(
        &pool,
        conv.id,
        Some("plan"),
        &overrides,
    )
    .await
    .expect("persist offline controls");

    let bindings = ConversationAgentBindingRecord::list_for_conversation(&pool, conv.id)
        .await
        .expect("list bindings");
    assert_eq!(bindings.len(), 1);
    let binding = &bindings[0];
    assert_eq!(binding.agent_id, antigravity);
    assert_eq!(binding.current_mode.as_deref(), Some("plan"));

    // On first turn bind, session_control_preferences + session_control_replay_plan
    // recover all offline choices so they are applied to the freshly created session.
    let prefs = session_control_preferences(Some(binding), &[]);
    assert_eq!(prefs.mode.as_deref(), Some("plan"));
    assert!(
        prefs
            .config
            .iter()
            .any(|item| item.key == "model" && item.value == "gemini-3-pro")
    );
    assert!(
        prefs
            .config
            .iter()
            .any(|item| item.key == "thought_level" && item.value == "high")
    );

    let fresh_session_controls = agents::AgentSessionControlsSnapshot {
        modes: vec![
            agents::AgentSessionMode {
                id: "default".to_string(),
                label: "Default".to_string(),
                description: None,
            },
            agents::AgentSessionMode {
                id: "plan".to_string(),
                label: "Plan".to_string(),
                description: None,
            },
        ],
        current_mode: Some("default".to_string()),
        config_options: vec![
            agents::AgentSessionConfigOption {
                key: "model".to_string(),
                label: "Model".to_string(),
                description: None,
                category: Some("model".to_string()),
                value: Some(serde_json::json!("gemini-2.5-flash")),
                choices: vec![],
                dependency: None,
            },
            agents::AgentSessionConfigOption {
                key: "thought_level".to_string(),
                label: "Effort".to_string(),
                description: None,
                category: Some("thought_level".to_string()),
                value: Some(serde_json::json!("medium")),
                choices: vec![],
                dependency: None,
            },
        ],
        capabilities: None,
        ..Default::default()
    };
    let replay = session_control_replay_plan(prefs.mode, prefs.config, &fresh_session_controls);
    assert_eq!(replay.mode.as_deref(), Some("plan"));
    assert_eq!(replay.config_overrides.len(), 2);
}

#[tokio::test]
async fn offline_controls_during_pending_cross_agent_handoff_preserve_source_binding() {
    let pool = migrated_pool().await;
    let claude = agents::AgentId::parse("claude_code").expect("claude_code");
    let codex = agents::AgentId::parse("codex").expect("codex");
    let conv = seed_conversation_with_active_turn(&pool).await;
    sqlx::query("UPDATE conversation_turns SET status = 'completed' WHERE conversation_id = ?1")
        .bind(conv.id)
        .execute(&pool)
        .await
        .expect("mark seeded turn completed");

    // Seed an older inactive Codex binding first, then an active Claude binding.
    let old_codex_binding = ConversationAgentBindingRecord::create(
        &pool,
        Uuid::new_v4(),
        db::models::conversation::CreateConversationAgentBinding {
            conversation_id: conv.id,
            agent_id: &codex,
            working_dir: "/work",
            acp_session_id: Some("codex-native-old"),
            continuation_key: None,
            acp_protocol_version: None,
            runtime_version: None,
            acp_version: None,
            load_supported: false,
            resume_supported: true,
            close_supported: false,
            terminal_supported: false,
            additional_directories_supported: false,
            prompt_capabilities_json: "{}",
            session_capabilities_json: "{}",
            client_capabilities_json: "{}",
            mcp_servers_json: "[]",
            modes_json: "[]",
            config_options_json: "[]",
            current_mode: Some("plan"),
            config_selection_json: r#"{"model":"gpt-4.1"}"#,
            status: db::models::conversation::BindingStatus::Ready,
        },
    )
    .await
    .expect("create codex binding");
    let claude_binding = ConversationAgentBindingRecord::create(
        &pool,
        Uuid::new_v4(),
        db::models::conversation::CreateConversationAgentBinding {
            conversation_id: conv.id,
            agent_id: &claude,
            working_dir: "/work",
            acp_session_id: Some("claude-native-1"),
            continuation_key: None,
            acp_protocol_version: None,
            runtime_version: None,
            acp_version: None,
            load_supported: false,
            resume_supported: true,
            close_supported: false,
            terminal_supported: false,
            additional_directories_supported: false,
            prompt_capabilities_json: "{}",
            session_capabilities_json: "{}",
            client_capabilities_json: "{}",
            mcp_servers_json: "[]",
            modes_json: "[]",
            config_options_json: "[]",
            current_mode: Some("default"),
            config_selection_json: r#"{"model":"claude-sonnet-4-6"}"#,
            status: db::models::conversation::BindingStatus::Ready,
        },
    )
    .await
    .expect("create claude binding");

    // Ensure Claude is the active binding, then switch the composer's selected agent to Codex
    // without sending a turn yet (pending cross-agent handoff).
    sqlx::query("UPDATE sessions SET active_agent_binding_id = ?1 WHERE id = ?2")
        .bind(claude_binding.id)
        .bind(conv.id)
        .execute(&pool)
        .await
        .expect("set active claude binding");
    db::models::session::Session::update_agent_metadata(&pool, conv.id, None, Some(&codex))
        .await
        .expect("switch selected agent to codex");

    // Changing Codex controls offline must NOT hijack active_agent_binding_id or
    // overwrite Claude's binding; it should update Codex's defaults and any prior
    // inactive Codex binding in place.
    let overrides = vec![agents::AgentSessionConfigOverride {
        key: "model".to_string(),
        value: "gpt-5.4".to_string(),
    }];
    super::binding::persist_confirmed_session_controls_strict(
        &pool,
        conv.id,
        Some("full-access"),
        &overrides,
    )
    .await
    .expect("persist offline codex controls during pending handoff");

    let active_after = ConversationAgentBindingRecord::active_for_conversation(&pool, conv.id)
        .await
        .expect("read active binding")
        .expect("active binding exists");
    assert_eq!(
        active_after.id, claude_binding.id,
        "pending handoff must keep source Claude binding active until first turn commits"
    );
    assert_eq!(active_after.current_mode.as_deref(), Some("default"));
    assert_eq!(
        active_after.config_selection_json,
        r#"{"model":"claude-sonnet-4-6"}"#
    );

    let all_bindings = ConversationAgentBindingRecord::list_for_conversation(&pool, conv.id)
        .await
        .expect("list bindings");
    let codex_after = all_bindings
        .iter()
        .find(|b| b.id == old_codex_binding.id)
        .expect("codex binding exists");
    assert_eq!(codex_after.current_mode.as_deref(), Some("full-access"));
    assert!(
        codex_after.config_selection_json.contains("gpt-5.4"),
        "prior inactive Codex binding should reflect newly chosen model"
    );

    let codex_defaults: std::collections::HashMap<String, serde_json::Value> =
        SessionDefaultRepository::new(pool.clone())
            .list_for_agent(&codex)
            .await
            .expect("list codex defaults")
            .into_iter()
            .filter_map(|record| {
                serde_json::from_str(&record.value_json)
                    .ok()
                    .map(|value| (record.option_id, value))
            })
            .collect();
    assert_eq!(
        codex_defaults.get("mode").and_then(|v| v.as_str()),
        Some("full-access")
    );
    assert_eq!(
        codex_defaults.get("model").and_then(|v| v.as_str()),
        Some("gpt-5.4")
    );
}

#[tokio::test]
async fn reconcile_orphaned_connecting_skips_live_conversations() {
    let pool = migrated_pool().await;
    let live_conv = seed_conversation_with_active_turn(&pool).await;
    let orphaned_conv = seed_conversation_with_active_turn(&pool).await;

    for cid in [live_conv.id, orphaned_conv.id] {
        let normalized = serde_json::json!({
            "kind": "agent_connection_status_changed",
            "status": "connecting",
            "bound": false
        })
        .to_string();
        crate::ConversationEventAppender::append(
            &pool,
            AppendConversationEvent {
                id: Uuid::new_v4(),
                conversation_id: cid,
                turn_id: None,
                binding_id: None,
                connection_id: Some("conn-check"),
                prompt_id: None,
                source: "runtime",
                event_kind: "agent_connection_status_changed",
                normalized_json: &normalized,
                raw_json: None,
                idempotency_key: None,
            },
        )
        .await
        .unwrap();
    }

    let live_id = live_conv.id;
    let closed_count = super::recover::reconcile_orphaned_connecting_conversations_with_skip(
        &pool,
        None,
        move |cid| async move { cid == live_id },
    )
    .await
    .expect("reconcile with skip");
    assert_eq!(
        closed_count, 1,
        "only the orphaned conversation should be closed"
    );

    let live_fold = crate::ConversationProjector::fold(&pool, live_conv.id)
        .await
        .expect("fold live");
    assert!(live_fold.side_rows.iter().any(|row| matches!(
        &row.row,
        agents::conversation::ConversationTimelineRow::SessionNotice { notice }
            if notice.connection_status.as_ref().is_some_and(|s| s.status == ConversationAgentConnectionStatus::Connecting)
    )));

    let orphaned_fold = crate::ConversationProjector::fold(&pool, orphaned_conv.id)
        .await
        .expect("fold orphaned");
    assert!(orphaned_fold.side_rows.iter().any(|row| matches!(
        &row.row,
        agents::conversation::ConversationTimelineRow::SessionNotice { notice }
            if notice.connection_status.as_ref().is_some_and(|s| s.status == ConversationAgentConnectionStatus::Closed && !s.bound)
    )));
}

#[tokio::test]
async fn reconcile_orphaned_connecting_excludes_closed_done_and_archived_without_full_replay() {
    let pool = migrated_pool().await;
    let active_orphaned = seed_conversation_with_active_turn(&pool).await;
    let done_conv = seed_conversation_with_active_turn(&pool).await;
    let archived_conv = seed_conversation_with_active_turn(&pool).await;
    let already_closed = seed_conversation_with_active_turn(&pool).await;

    let connecting_json = serde_json::json!({
        "kind": "agent_connection_status_changed",
        "status": "connecting",
        "bound": false
    })
    .to_string();
    let closed_json = serde_json::json!({
        "kind": "agent_connection_status_changed",
        "status": "closed",
        "bound": false
    })
    .to_string();

    for cid in [
        active_orphaned.id,
        done_conv.id,
        archived_conv.id,
        already_closed.id,
    ] {
        crate::ConversationEventAppender::append(
            &pool,
            AppendConversationEvent {
                id: Uuid::new_v4(),
                conversation_id: cid,
                turn_id: None,
                binding_id: None,
                connection_id: Some("conn-b6"),
                prompt_id: None,
                source: "runtime",
                event_kind: "agent_connection_status_changed",
                normalized_json: &connecting_json,
                raw_json: None,
                idempotency_key: None,
            },
        )
        .await
        .unwrap();
    }

    // Mark already_closed's connection as closed.
    crate::ConversationEventAppender::append(
        &pool,
        AppendConversationEvent {
            id: Uuid::new_v4(),
            conversation_id: already_closed.id,
            turn_id: None,
            binding_id: None,
            connection_id: Some("conn-b6"),
            prompt_id: None,
            source: "runtime",
            event_kind: "agent_connection_status_changed",
            normalized_json: &closed_json,
            raw_json: None,
            idempotency_key: None,
        },
    )
    .await
    .unwrap();

    // Mark done_conv and archived_conv as closed sessions even though their stale
    // connecting timeline side row was left behind.
    sqlx::query("UPDATE sessions SET status = 'done' WHERE id = ?")
        .bind(done_conv.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE sessions SET status = 'archived' WHERE id = ?")
        .bind(archived_conv.id)
        .execute(&pool)
        .await
        .unwrap();

    let checked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let checked_cb = std::sync::Arc::clone(&checked);
    let closed_count = super::recover::reconcile_orphaned_connecting_conversations_with_skip(
        &pool,
        None,
        move |cid| {
            let checked_cb = std::sync::Arc::clone(&checked_cb);
            async move {
                checked_cb.lock().unwrap().push(cid);
                false
            }
        },
    )
    .await
    .expect("reconcile orphaned connecting");

    assert_eq!(closed_count, 1);
    assert_eq!(
        *checked.lock().unwrap(),
        vec![active_orphaned.id],
        "only the active orphaned conversation should be selected as a recovery candidate"
    );

    // done_conv and archived_conv must remain untouched (still only 1 event each).
    for cid in [done_conv.id, archived_conv.id] {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM conversation_events WHERE conversation_id = ?",
        )
        .bind(cid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 1, "closed/archived session must not be reconciled");
    }
}
