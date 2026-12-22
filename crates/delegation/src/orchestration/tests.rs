use std::{collections::HashMap, sync::Arc, time::Duration as StdDuration};

use agents::{
    AgentEvent, AgentPermissionId, AgentPermissionOption, AgentPermissionOptionKind,
    AgentPermissionRequest, AgentRuntime, AgentSessionId, NoopEventSink, ids::AgentConnectionId,
};
use chrono::{Duration, Utc};
use db::models::{
    conversation_delegation::{
        ConversationDelegationRecord, CreateConversationDelegation, McpIdempotencyReceipt,
    },
    project::{CreateProject, Project},
    session::{CreateSession, Session},
};
use serde_json::json;
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};
use uuid::Uuid;

use super::{
    ActivePreparations, OrchestrationConfig, OrchestrationService, PendingPermissionStore,
    conversation_link, idempotency_scope_key, is_orchestration_tool, orchestration_tool_schemas,
    spawn_orchestration_reactors, tools::ORCHESTRATION_TOOL_NAMES, truncate_utf8_bytes,
};
use crate::mode_limit::{InteractionModeRank, OrchestrationModeLimit, RuntimeModeRank};

async fn setup_test_db() -> SqlitePool {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("connect sqlite memory");
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&pool)
        .await
        .expect("enable foreign_keys");
    sqlx::migrate!("../db/migrations")
        .run(&pool)
        .await
        .expect("run migrations");
    pool
}

async fn seed_parent_and_child(pool: &SqlitePool) -> (Uuid, Uuid, Uuid, Uuid) {
    let project_id = Uuid::new_v4();
    Project::create(
        pool,
        &CreateProject {
            name: "test-project".into(),
            root_path: format!("/tmp/test-project-{project_id}"),
            parent_project_id: None,
            repositories: Vec::new(),
        },
        project_id,
    )
    .await
    .expect("create project");

    let task_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO tasks (id, project_id, title, status)
           VALUES (?, ?, 'test-task', 'todo')"#,
    )
    .bind(task_id)
    .bind(project_id)
    .execute(pool)
    .await
    .expect("insert task");

    let workspace_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO workspaces (id, project_id, task_id, branch, use_worktree)
           VALUES (?, ?, ?, 'main', 0)"#,
    )
    .bind(workspace_id)
    .bind(project_id)
    .bind(task_id)
    .execute(pool)
    .await
    .expect("insert workspace");

    let parent_id = Uuid::new_v4();
    let child_id = Uuid::new_v4();
    let mut conn = pool.acquire().await.expect("acquire conn");
    Session::create_on_connection(
        &mut conn,
        &CreateSession {
            executor: Some("codex".into()),
            agent_id: None,
            provider_instance_id: None,
            initial_prompt: None,
            name: Some("parent".into()),
            status: None,
            task_id: None,
        },
        parent_id,
        workspace_id,
    )
    .await
    .expect("create parent session");

    Session::create_on_connection(
        &mut conn,
        &CreateSession {
            executor: Some("codex".into()),
            agent_id: None,
            provider_instance_id: None,
            initial_prompt: None,
            name: Some("child".into()),
            status: None,
            task_id: None,
        },
        child_id,
        workspace_id,
    )
    .await
    .expect("create child session");

    (project_id, workspace_id, parent_id, child_id)
}

#[test]
fn advertises_all_twenty_orchestration_tools() {
    let schemas = orchestration_tool_schemas();
    assert_eq!(schemas.len(), 20);
    assert_eq!(ORCHESTRATION_TOOL_NAMES.len(), 20);
    for name in ORCHESTRATION_TOOL_NAMES {
        assert!(is_orchestration_tool(name), "missing tool {name}");
        assert!(
            schemas
                .iter()
                .any(|s| s.get("name").and_then(|v| v.as_str()) == Some(*name)),
            "schema missing for {name}"
        );
    }
    assert!(is_orchestration_tool("environment_links"));
    assert!(is_orchestration_tool("worktree_status"));
    assert!(is_orchestration_tool("worktree_switch"));
    assert!(!is_orchestration_tool("delegate_to_agent"));
    assert!(!is_orchestration_tool("list_spaces"));
}

fn assert_strict_json_schema_node(node: &serde_json::Value, path: &str) {
    let obj = node
        .as_object()
        .unwrap_or_else(|| panic!("{path}: schema node must be a JSON object"));
    let ty = obj
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| panic!("{path}: schema node must declare a single string `type`"));
    assert!(
        matches!(
            ty,
            "object" | "array" | "string" | "integer" | "number" | "boolean"
        ),
        "{path}: unexpected JSON schema type `{ty}`"
    );
    if ty == "array" {
        let items = obj
            .get("items")
            .unwrap_or_else(|| panic!("{path}: array schema must define `items`"));
        assert_strict_json_schema_node(items, &format!("{path}.items"));
    }
    if ty == "object" {
        if let Some(props) = obj.get("properties") {
            let prop_map = props
                .as_object()
                .unwrap_or_else(|| panic!("{path}: `properties` must be a JSON object"));
            for (key, value) in prop_map {
                assert_strict_json_schema_node(value, &format!("{path}.properties.{key}"));
            }
        } else {
            assert!(
                obj.get("additionalProperties").is_some(),
                "{path}: object schema without `properties` must declare `additionalProperties`"
            );
        }
    }
}

#[test]
fn all_orchestration_tools_have_valid_annotations_and_strict_json_schemas() {
    let schemas = orchestration_tool_schemas();
    assert_eq!(schemas.len(), 20);

    let expected_read_only = [
        "orchestrator_capabilities",
        "environment_links",
        "task_status",
        "thread_list",
        "thread_read",
        "thread_wait",
        "project_list",
        "project_read",
        "worktree_status",
    ];
    let expected_destructive = ["task_cancel", "thread_interrupt", "worktree_switch"];

    for schema in &schemas {
        let name = schema
            .get("name")
            .and_then(|v| v.as_str())
            .expect("tool name");
        let input_schema = schema
            .get("inputSchema")
            .unwrap_or_else(|| panic!("{name}: missing inputSchema"));
        assert_eq!(
            input_schema.get("type").and_then(|v| v.as_str()),
            Some("object"),
            "{name}: root inputSchema.type must be 'object'"
        );
        assert_strict_json_schema_node(input_schema, &format!("{name}.inputSchema"));

        let annotations = schema
            .get("annotations")
            .and_then(|v| v.as_object())
            .unwrap_or_else(|| panic!("{name}: missing annotations object"));
        for hint in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(
                annotations.get(hint).and_then(|v| v.as_bool()).is_some(),
                "{name}: annotations.{hint} must be a boolean"
            );
        }

        let read_only = annotations["readOnlyHint"].as_bool().unwrap();
        let destructive = annotations["destructiveHint"].as_bool().unwrap();
        if expected_read_only.contains(&name) {
            assert!(read_only, "{name}: expected readOnlyHint == true");
            assert!(!destructive, "{name}: expected destructiveHint == false");
        } else {
            assert!(!read_only, "{name}: expected readOnlyHint == false");
        }
        if expected_destructive.contains(&name) {
            assert!(destructive, "{name}: expected destructiveHint == true");
        }
    }
}

#[test]
fn link_and_idempotency_helpers_are_deterministic() {
    let id = Uuid::new_v4();
    assert_eq!(
        conversation_link(id, None),
        format!("dimo://conversation/{id}")
    );
    assert_eq!(
        conversation_link(id, Some("remote-mac")),
        format!("dimo://conversation/{id}?env=remote-mac")
    );

    let k1 = idempotency_scope_key(id, "delegate_task", "req-1");
    let k2 = idempotency_scope_key(id, "delegate_task", " req-1 ");
    let k3 = idempotency_scope_key(id, "thread_launch", "req-1");
    assert_eq!(k1, k2);
    assert_ne!(k1, k3);
    assert_eq!(k1.len(), 64);

    let (truncated, did_truncate) = truncate_utf8_bytes("你好世界", 6);
    assert!(did_truncate);
    assert!(truncated.starts_with("你好"));
    assert!(truncated.ends_with("[truncated]"));
}

#[test]
fn mode_ceiling_header_and_escalation_guards() {
    let strict = OrchestrationModeLimit {
        max_runtime_mode: RuntimeModeRank::ApprovalRequired,
        max_interaction_mode: InteractionModeRank::Plan,
    };
    let permissive = OrchestrationModeLimit::full();
    assert!(!strict.allows_auto_approval());
    assert!(permissive.allows_auto_approval());

    let encoded = strict.to_header_value();
    assert_eq!(
        OrchestrationModeLimit::from_header_value(&encoded),
        Some(strict)
    );

    let clamped = strict.clamp(
        Some(RuntimeModeRank::FullAccess),
        Some(InteractionModeRank::Default),
    );
    assert_eq!(clamped, strict);
    assert_eq!(permissive.intersect(strict), strict);
}

#[tokio::test]
async fn sqlite_delegation_lifecycle_quotas_and_delivery_idempotency() {
    let pool = setup_test_db().await;
    let (project_id, workspace_id, parent_id, child_id) = seed_parent_and_child(&pool).await;
    let run_id = format!("run_{}", Uuid::new_v4());

    let created = ConversationDelegationRecord::create(
        &pool,
        CreateConversationDelegation {
            run_id: &run_id,
            parent_conversation_id: parent_id,
            child_conversation_id: child_id,
            parent_tool_call_id: "tool_1",
            target_environment_id: None,
            target_project_id: Some(project_id),
            target_workspace_id: Some(workspace_id),
            agent_id: "codex",
            provider_instance_id: None,
            model: Some("gpt-5"),
            role: Some("reviewer"),
            task_preview: "Review diff and run unit tests",
            isolation: "worktree",
            mode: "async",
            completion_wake: "always",
            status: "preparing",
            preparation_stage: Some("allocating_worktree"),
            worktree_path: None,
            branch: None,
            max_runtime_mode: RuntimeModeRank::ApprovalRequired.as_i64(),
            max_interaction_mode: InteractionModeRank::Default.as_i64(),
            deadline_at: Some(Utc::now() - Duration::seconds(5)),
        },
    )
    .await
    .expect("create delegation record");
    assert_eq!(created.status, "preparing");
    assert_eq!(
        ConversationDelegationRecord::count_active_for_parent(&pool, parent_id)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        ConversationDelegationRecord::count_total_for_parent(&pool, parent_id)
            .await
            .unwrap(),
        1
    );

    // Expired watchdog query should detect overdue preparing/running records.
    let expired = ConversationDelegationRecord::list_expired_active(&pool, Utc::now())
        .await
        .unwrap();
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].run_id, run_id);

    // Transition preparing -> running -> waiting_for_input -> running -> completed.
    ConversationDelegationRecord::update_preparation(
        &pool,
        &run_id,
        "running",
        None,
        Some(workspace_id),
        Some("/tmp/wt-1"),
        Some("dimo/delegation-1"),
    )
    .await
    .unwrap();
    let waiting = ConversationDelegationRecord::mark_waiting_for_input(&pool, child_id)
        .await
        .unwrap()
        .expect("waiting");
    assert_eq!(waiting.status, "waiting_for_input");
    assert_eq!(
        ConversationDelegationRecord::resume_running(&pool, child_id)
            .await
            .unwrap(),
        1
    );

    let finished = ConversationDelegationRecord::finish(
        &pool,
        &run_id,
        "completed",
        Some("All tests pass."),
        None,
        None,
    )
    .await
    .unwrap()
    .expect("finished");
    assert_eq!(finished.status, "completed");
    assert_eq!(finished.result_summary.as_deref(), Some("All tests pass."));
    assert_eq!(
        ConversationDelegationRecord::count_active_for_parent(&pool, parent_id)
            .await
            .unwrap(),
        0
    );

    // Undelivered completions list + mark_delivered idempotency.
    let undelivered = ConversationDelegationRecord::list_undelivered_for_parent(&pool, parent_id)
        .await
        .unwrap();
    assert_eq!(undelivered.len(), 1);
    assert_eq!(
        ConversationDelegationRecord::mark_delivered(&pool, std::slice::from_ref(&run_id))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        ConversationDelegationRecord::mark_delivered(&pool, std::slice::from_ref(&run_id))
            .await
            .unwrap(),
        0
    );
    assert!(
        ConversationDelegationRecord::list_undelivered_for_parent(&pool, parent_id)
            .await
            .unwrap()
            .is_empty()
    );
}

struct TestPublisher(tokio::sync::broadcast::Sender<Uuid>);

#[async_trait::async_trait]
impl conversations::ConversationEventPublisher for TestPublisher {
    async fn publish(&self, record: &db::models::conversation_event::ConversationEventRecord) {
        let _ = self.0.send(record.conversation_id);
    }

    fn subscribe_conversation_wakes(&self) -> Option<tokio::sync::broadcast::Receiver<Uuid>> {
        Some(self.0.subscribe())
    }
}

struct WaitFixture {
    wakes: tokio::sync::broadcast::Sender<Uuid>,
    service: Arc<OrchestrationService>,
    child: Uuid,
    run: String,
    _reactors: super::reactors::DelegationReactors,
    _data: tempfile::TempDir,
}

impl WaitFixture {
    async fn new() -> Self {
        use conversations::{ConversationContext, DefaultConversationHost};
        use deployment::Deployment as _;
        use local_deployment::LocalDeployment;

        let data = tempfile::tempdir().expect("temp data dir");
        let deployment = Arc::new(
            LocalDeployment::new_at(data.path())
                .await
                .expect("local deployment"),
        );
        let pool = deployment.db().pool.clone();
        let (project_id, workspace_id, parent_id, child_id) = seed_parent_and_child(&pool).await;
        let run_id = format!("run_wait_notify_{}", Uuid::new_v4().simple());
        ConversationDelegationRecord::create(
            &pool,
            CreateConversationDelegation {
                run_id: &run_id,
                parent_conversation_id: parent_id,
                child_conversation_id: child_id,
                parent_tool_call_id: "tool_wait_notify",
                target_environment_id: None,
                target_project_id: Some(project_id),
                target_workspace_id: Some(workspace_id),
                agent_id: "codex",
                provider_instance_id: None,
                model: None,
                role: None,
                task_preview: "Wait for a terminal event",
                isolation: "shared",
                mode: "wait",
                completion_wake: "always",
                status: "running",
                preparation_stage: Some("ready"),
                worktree_path: None,
                branch: None,
                max_runtime_mode: RuntimeModeRank::FullAccess.as_i64(),
                max_interaction_mode: InteractionModeRank::Default.as_i64(),
                deadline_at: None,
            },
        )
        .await
        .expect("create running delegation");

        let runtime = Arc::new(AgentRuntime::new_with_driver(
            Arc::new(NoopEventSink),
            false,
        ));
        let (wakes, _) = tokio::sync::broadcast::channel(128);
        let context = ConversationContext {
            deployment,
            agent_runtime: runtime.clone(),
            turn_locks: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            runtime_states: Default::default(),
            row_projectors: Default::default(),
            input_edit_locks: Default::default(),
            host: Arc::new(DefaultConversationHost::default()),
            event_publisher: Arc::new(TestPublisher(wakes.clone())),
        };
        let preparations = ActivePreparations::default();
        let pending_permissions = PendingPermissionStore::default();
        let mut service = OrchestrationService::new(
            context,
            runtime.clone(),
            preparations.clone(),
            pending_permissions.clone(),
            Arc::new(crate::InMemoryCompanionFeatures::new()),
            OrchestrationConfig::default(),
        );
        service.set_wait_poll_interval(StdDuration::from_secs(60));
        let service = Arc::new(service);
        let _reactors = spawn_orchestration_reactors(
            service.context.clone(),
            runtime.clone(),
            preparations,
            pending_permissions,
            4096,
        );
        Self {
            wakes,
            service,
            child: child_id,
            run: run_id,
            _reactors,
            _data: data,
        }
    }

    async fn start(&self, deadline_ms: u64) -> tokio::task::JoinHandle<serde_json::Value> {
        let service = self.service.clone();
        let run = self.run.clone();
        let waiter = tokio::spawn(async move {
            service
                .wait_for_delegation(&run, deadline_ms)
                .await
                .unwrap()
        });
        // The first snapshot must have observed a running row before the write.
        self.service.waiting.notified().await;
        waiter
    }

    async fn start_thread(&self) -> tokio::task::JoinHandle<serde_json::Value> {
        let service = self.service.clone();
        let id = self.child;
        let waiter = tokio::spawn(async move {
            service
                .thread_wait(json!({"conversation_ids":[id], "timeout_ms":60000}))
                .await
                .unwrap()
        });
        self.service.waiting.notified().await;
        waiter
    }

    async fn emit(&self, event: AgentEvent) {
        self.service
            .runtime
            .emit_external(
                AgentConnectionId::from(Uuid::new_v4()),
                Some(AgentSessionId::from(self.child)),
                event,
            )
            .await;
    }
}

async fn signalled(waiter: tokio::task::JoinHandle<serde_json::Value>) -> serde_json::Value {
    tokio::time::timeout(StdDuration::from_secs(10), waiter)
        .await
        .expect("missing notification before the 60s fallback")
        .unwrap()
}

#[tokio::test]
async fn delegation_wait_wakes_on_reactor_completion() {
    let f = WaitFixture::new().await;
    let waiter = f.start(60_000).await;
    f.emit(AgentEvent::TurnCompleted {
        stop_reason: Some("end_turn".into()),
    })
    .await;
    assert_eq!(signalled(waiter).await["status"], "completed");
}

#[tokio::test]
async fn delegation_wait_wakes_on_permission() {
    let f = WaitFixture::new().await;
    let waiter = f.start(60_000).await;
    let thread = f.start_thread().await;
    f.emit(AgentEvent::PermissionRequested {
        request: AgentPermissionRequest {
            id: AgentPermissionId(Uuid::new_v4()),
            session_id: AgentSessionId::from(f.child),
            title: "Permission".into(),
            details: None,
            options: vec![],
            revision: 1,
        },
    })
    .await;
    let result = signalled(waiter).await;
    assert_eq!(result["status"], "waiting_for_input");
    assert_eq!(result["pending_requests"].as_array().unwrap().len(), 1);
    let snapshot = signalled(thread).await;
    assert_eq!(snapshot["threads"][0]["pending_requests"], result["pending_requests"]);
}

#[tokio::test]
async fn delegation_wait_wakes_on_launch_error() {
    for status in ["failed", "cancelled"] {
        let f = WaitFixture::new().await;
        let waiter = f.start(60_000).await;
        f.service
            .launcher
            .finish_launch_error(&f.run, status, "launch", "setup stopped")
            .await;
        let result = signalled(waiter).await;
        assert_eq!(result["status"], status);
        assert_eq!(result["error_message"], "setup stopped");
    }
}

#[tokio::test]
async fn delegation_wait_wakes_on_shadow_updates() {
    for status in ["waiting_for_input", "completed"] {
        let f = WaitFixture::new().await;
        let pool = &f.service.context.deployment.db().pool;
        ConversationDelegationRecord::update_preparation(
            pool,
            &f.run,
            "preparing",
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let waiter = f.start(60_000).await;
        super::reactors::sync_remote_status_into_shadow(pool, &f.run, &json!({
            "status": status, "branch": "work", "worktree_path": "/remote", "result_summary": "done"
        }), 4096, &f.service.wait_notify).await;
        let result = signalled(waiter).await;
        assert_eq!(result["status"], status);
        assert_eq!(result["branch"], "work");
        assert_eq!(result["worktree_path"], "/remote");
        if status == "completed" {
            assert_eq!(result["result_summary"], "done");
            assert!(!result["finished_at"].is_null());
        }
    }
}

#[tokio::test]
async fn shadow_finish_failure_rolls_back_metadata_and_does_not_notify() {
    let f = WaitFixture::new().await;
    let pool = &f.service.context.deployment.db().pool;
    sqlx::query(
        "CREATE TRIGGER reject_finish BEFORE UPDATE OF finished_at ON conversation_delegations
                 BEGIN SELECT RAISE(ABORT, 'finish rejected'); END",
    )
    .execute(pool)
    .await
    .unwrap();
    let notified = f.service.wait_notify.notified();
    tokio::pin!(notified);
    for run in [&f.run[..], "missing"] {
        let payload = if run == "missing" {
            json!({"status":"waiting_for_input"})
        } else {
            json!({"status":"completed", "branch":"work", "result_summary":"done"})
        };
        assert!(
            super::reactors::sync_remote_status_into_shadow(
                pool,
                run,
                &payload,
                4096,
                &f.service.wait_notify
            )
            .await
            .is_none()
        );
        assert!(!notified.as_mut().enable());
    }
    let record = ConversationDelegationRecord::find_by_run_id(pool, &f.run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.status, "running");
    assert!(record.branch.is_none());
}

async fn assert_deadline_recheck(f: &WaitFixture, start: tokio::time::Instant) {
    // Observe the sleep ending before SQLx work can advance paused time.
    tokio::time::pause();
    tokio::time::timeout(
        StdDuration::from_millis(5_010),
        f.service.rechecking.notified(),
    )
    .await
    .expect("missed the five-second deadline");
    assert!(start.elapsed() >= StdDuration::from_secs(5), "polled early");
    tokio::time::resume();
}

#[tokio::test]
async fn delegation_timeout_promotes_running_task_to_async() {
    let f = WaitFixture::new().await;
    let start = tokio::time::Instant::now();
    let waiter = f.start(5_000).await;
    assert_deadline_recheck(&f, start).await;
    let result = signalled(waiter).await;
    assert_eq!(result["timed_out"], true);
    assert_eq!(result["mode"], "async");
}

#[tokio::test]
async fn delegation_wait_reads_unsignalled_write_at_deadline() {
    let f = WaitFixture::new().await;
    let start = tokio::time::Instant::now();
    let waiter = f.start(5_000).await;
    ConversationDelegationRecord::finish(
        &f.service.context.deployment.db().pool,
        &f.run,
        "completed",
        Some("done"),
        None,
        None,
    )
    .await
    .unwrap();
    assert_deadline_recheck(&f, start).await;
    assert_eq!(signalled(waiter).await["result_summary"], "done");
}

#[tokio::test]
async fn thread_wait_wakes_after_turn_row_commit() {
    use db::models::conversation_turn::{ConversationTurnRecord, CreateConversationTurn};

    let f = WaitFixture::new().await;
    let pool = f.service.context.deployment.db().pool.clone();
    let turn_id = Uuid::new_v4();
    ConversationTurnRecord::create_pending(
        &pool,
        turn_id,
        CreateConversationTurn {
            conversation_id: f.child,
            prompt_id: None,
            text_preview: None,
            input_blocks_json: "[]",
        },
    )
    .await
    .unwrap();
    ConversationTurnRecord::mark_running(&pool, turn_id)
        .await
        .unwrap();

    let waiter = f.start_thread().await;
    f.emit(AgentEvent::TurnCompleted {
        stop_reason: Some("end_turn".into()),
    })
    .await;
    // Force the reactor wake to observe the still-running turn.
    tokio::time::timeout(StdDuration::from_secs(2), f.service.waiting.notified())
        .await
        .expect("missing agent wake");
    ConversationTurnRecord::mark_completed(&pool, turn_id, Some("end_turn"), None, None)
        .await
        .unwrap();
    let _ = f.wakes.send(f.child);
    let result = tokio::time::timeout(StdDuration::from_millis(500), waiter)
        .await
        .expect("missing post-commit wake")
        .unwrap();
    assert_eq!(result["threads"][0]["turn_status"], "completed");
}

#[tokio::test]
async fn thread_wait_filters_streaming_and_coalesces_watched_burst() {
    let f = WaitFixture::new().await;
    let waiter = f.start_thread().await;
    let other = Uuid::new_v4();
    let _question = f
        .service
        .companion_memory
        .begin_question(
            crate::DelegationScope {
                parent_connection_id: "other".into(),
                parent_conversation_id: other,
            },
            json!([]),
        )
        .await
        .unwrap();
    f.service
        .pending_permissions
        .thread_wakes
        .send(other)
        .unwrap();
    for _ in 0..64 {
        let _ = f.wakes.send(other);
    }
    tokio::time::pause();
    assert!(
        tokio::time::timeout(
            StdDuration::from_millis(100),
            f.service.rechecking.notified()
        )
        .await
        .is_err(),
        "unrelated stream triggered a snapshot"
    );
    tokio::time::resume();
    for _ in 0..64 {
        let _ = f.wakes.send(f.child);
    }
    tokio::time::timeout(StdDuration::from_secs(1), f.service.rechecking.notified())
        .await
        .expect("missing watched wake");
    f.service.waiting.notified().await;
    tokio::time::pause();
    assert!(
        tokio::time::timeout(
            StdDuration::from_millis(100),
            f.service.rechecking.notified()
        )
        .await
        .is_err(),
        "burst triggered multiple snapshots"
    );
    waiter.abort();
}

async fn launch_finished_remote(f: &WaitFixture, parent: Uuid) -> serde_json::Value {
    struct FinishedRemote(Uuid);

    #[async_trait::async_trait]
    impl super::RemoteMcpForwarder for FinishedRemote {
        async fn forward_tool_call(
            &self,
            _: &str,
            tool: &str,
            _: serde_json::Value,
            _: OrchestrationModeLimit,
        ) -> Result<serde_json::Value, super::OrchestrationError> {
            assert!(matches!(tool, "delegate_task" | "task_status"));
            Ok(json!({"run_id":"remote", "child_conversation_id":self.0,
                      "status":"completed", "result_summary":"done"}))
        }
    }

    f.service
        .set_remote_forwarder(Arc::new(FinishedRemote(Uuid::new_v4())));
    let ctx = super::McpInvocationContext {
        caller_connection_id: Uuid::new_v4().to_string(),
        caller_conversation_id: parent,
        working_root: Default::default(),
        permissions: super::TokenPermissions {
            delegation: true,
            ..Default::default()
        },
        mode_limit: OrchestrationModeLimit::full(),
        parent_tool_use_id: "remote-tool".into(),
    };
    f.service
        .call_tool(
            &ctx,
            "delegate_task",
            json!({
                "environment_id":"remote", "task":"test", "target":{"agent_id":"codex"}
            }),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn terminal_remote_launch_wakes_only_the_settled_sibling() {
    let mut f = WaitFixture::new().await;
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    Arc::get_mut(&mut f.service).unwrap().remote_shadow_inserted = Some(barrier.clone());
    let pool = &f.service.context.deployment.db().pool;
    let parent = sqlx::query_scalar::<_, Uuid>(
        "UPDATE conversation_delegations SET mode = 'async', completion_wake = 'settled_only'
         WHERE run_id = ? RETURNING parent_conversation_id",
    )
    .bind(&f.run)
    .fetch_one(pool)
    .await
    .unwrap();
    Session::update_agent_metadata(
        pool,
        parent,
        None,
        Some(&agents::AgentId::parse("codex").unwrap()),
    )
    .await
    .unwrap();

    // Hold dispatch so the durable parent input can be inspected without an agent.
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    let _guard = lock.lock().await;
    f.service
        .context
        .turn_locks
        .lock()
        .await
        .insert(parent, lock.clone());
    let mut wakes = f.wakes.subscribe();
    let sibling = async {
        barrier.wait().await;
        let finished = ConversationDelegationRecord::finish(
            pool,
            &f.run,
            "completed",
            Some("sibling result"),
            None,
            None,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            ConversationDelegationRecord::count_active_for_parent(pool, parent)
                .await
                .unwrap(),
            1
        );
        let pending = Arc::default();
        super::reactors::maybe_schedule_parent_wakeup(
            f.service.context.clone(),
            Arc::clone(&pending),
            &finished,
        )
        .await;
        assert!(pending.lock().await.is_empty());
        barrier.wait().await;
        super::reactors::format_coalesced_completion_message(&[finished])
    };
    let (response, expected) = tokio::time::timeout(StdDuration::from_secs(5), async {
        tokio::join!(launch_finished_remote(&f, parent), sibling)
    })
    .await
    .expect("remote launch did not reach the shadow insert");
    assert_eq!(response["result_summary"], "done");
    tokio::time::timeout(StdDuration::from_secs(2), async {
        while wakes.recv().await.unwrap() != parent {}
    })
    .await
    .expect("settled sibling never woke the parent");
    // Keep dispatch blocked through another coalescing window to catch duplicates.
    tokio::time::sleep(StdDuration::from_millis(super::DEFAULT_COALESCE_WINDOW_MS)).await;
    let messages: Vec<String> = sqlx::query_scalar(
        "SELECT json_extract(payload_json, '$.text') FROM conversation_inputs WHERE conversation_id = ?",
    ).bind(parent).fetch_all(pool).await.unwrap();
    assert_eq!(messages, [expected]);
}

#[tokio::test]
async fn remote_terminal_write_failure_recovers() {
    let f = WaitFixture::new().await;
    let pool = &f.service.context.deployment.db().pool;
    sqlx::query(
        "CREATE TRIGGER reject_finish BEFORE UPDATE OF finished_at ON conversation_delegations
         BEGIN SELECT RAISE(ABORT, 'finish rejected'); END",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER reject_delivery BEFORE UPDATE OF delivered_at ON conversation_delegations
         BEGIN SELECT RAISE(ABORT, 'delivery rejected'); END",
    )
    .execute(pool)
    .await
    .unwrap();
    let response = launch_finished_remote(&f, Uuid::new_v4()).await;
    assert_eq!(response["status"], "completed");
    let shadow = || ConversationDelegationRecord::find_by_run_id(pool, "remote");
    assert_eq!(shadow().await.unwrap().unwrap().status, "running");
    sqlx::query("DROP TRIGGER reject_finish")
        .execute(pool)
        .await
        .unwrap();
    let notified = f.service.wait_notify.notified();
    tokio::time::pause();
    tokio::time::advance(StdDuration::from_secs(3)).await;
    tokio::time::resume();
    tokio::time::timeout(StdDuration::from_secs(1), notified)
        .await
        .expect("terminal shadow was never retried");
    let finished = shadow().await.unwrap().unwrap();
    assert_eq!(finished.status, "completed");
    assert_eq!(finished.result_summary.as_deref(), Some("done"));
    assert!(finished.delivered_at.is_some());
    // A racing status read cannot claim a second completion.
    assert!(
        super::reactors::sync_remote_status_into_shadow(
            pool,
            "remote",
            &response,
            4096,
            &f.service.wait_notify,
        )
        .await
        .is_none()
    );
}

#[tokio::test]
async fn thread_wait_wakes_on_pending_question() {
    let f = WaitFixture::new().await;
    let id = f.child;
    let waiter = f.start_thread().await;
    let _question = f
        .service
        .companion_memory
        .begin_question(
            crate::DelegationScope {
                parent_connection_id: "parent".into(),
                parent_conversation_id: id,
            },
            json!([]),
        )
        .await
        .unwrap();
    let result = signalled(waiter).await;
    assert_eq!(result["timed_out"], false);
    assert_eq!(
        result["threads"][0]["pending_questions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn idempotency_receipt_persists_in_sqlite() {
    let pool = setup_test_db().await;
    let key = idempotency_scope_key(Uuid::new_v4(), "thread_launch", "idem-42");
    assert!(
        McpIdempotencyReceipt::find(&pool, &key)
            .await
            .unwrap()
            .is_none()
    );
    let payload = json!({ "conversation_id": Uuid::new_v4(), "status": "preparing" }).to_string();
    McpIdempotencyReceipt::put(&pool, &key, "thread_launch", &payload)
        .await
        .unwrap();
    let loaded = McpIdempotencyReceipt::find(&pool, &key)
        .await
        .unwrap()
        .expect("stored receipt");
    assert_eq!(loaded.tool_name, "thread_launch");
    assert_eq!(loaded.response_json, payload);
}

#[tokio::test]
async fn pending_permission_store_round_trip() {
    let store = PendingPermissionStore::default();
    let conv_id = Uuid::new_v4();
    let perm_id = AgentPermissionId(Uuid::new_v4());
    store
        .insert(
            conv_id,
            AgentPermissionRequest {
                id: perm_id,
                session_id: AgentSessionId::from(conv_id),
                title: "Run git push".into(),
                details: Some(json!("git push origin feat")),
                options: vec![AgentPermissionOption {
                    id: "opt-allow".into(),
                    label: "Allow once".into(),
                    kind: AgentPermissionOptionKind::AllowOnce,
                    description: None,
                }],
                revision: 1,
            },
        )
        .await;

    let entries = store.list_entries(conv_id).await;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].permission_id, perm_id.to_string());
    assert_eq!(entries[0].summary, "git push origin feat");
    assert!(
        store
            .find_request(conv_id, &perm_id.to_string())
            .await
            .is_some()
    );

    store.remove(conv_id, &perm_id.to_string()).await;
    assert!(store.list_entries(conv_id).await.is_empty());
}

#[tokio::test]
async fn orchestration_scratch_workspace_and_session_fk_roundtrip() {
    let pool = setup_test_db().await;
    let first = conversations::ensure_orchestration_scratch_workspace(&pool)
        .await
        .expect("create scratch workspace");
    let second = conversations::ensure_orchestration_scratch_workspace(&pool)
        .await
        .expect("reuse scratch workspace");
    assert_eq!(first.project_id, second.project_id);
    assert_eq!(first.workspace_id, second.workspace_id);

    let conv_id = Uuid::new_v4();
    conversations::create_orchestrated_conversation(
        &pool,
        conversations::CreateOrchestratedConversation {
            id: conv_id,
            parent_conversation_id: None,
            parent_tool_call_id: None,
            delegation_id: None,
            workspace_id: first.workspace_id,
            agent_id: agents::AgentId::parse("codex").unwrap(),
            provider_instance_id: None,
            title: Some("Scratch thread".into()),
            initial_prompt: Some("Hello scratch".into()),
            policy: json!({ "scratch": true }),
        },
    )
    .await
    .expect("create orchestrated conversation with scratch workspace FK");

    let session = Session::find_by_id(&pool, conv_id)
        .await
        .expect("query session")
        .expect("session exists");
    assert_eq!(session.workspace_id, first.workspace_id);
    assert_eq!(session.name.as_deref(), Some("Scratch thread"));
}

#[tokio::test]
async fn explicit_cancel_mark_delivered_excludes_from_undelivered_queue() {
    let pool = setup_test_db().await;
    let (project_id, workspace_id, parent_id, child_id) = seed_parent_and_child(&pool).await;
    let run_id = format!("run_cancel_{}", Uuid::new_v4());

    ConversationDelegationRecord::create(
        &pool,
        CreateConversationDelegation {
            run_id: &run_id,
            parent_conversation_id: parent_id,
            child_conversation_id: child_id,
            parent_tool_call_id: "tool_cancel",
            target_environment_id: None,
            target_project_id: Some(project_id),
            target_workspace_id: Some(workspace_id),
            agent_id: "codex",
            provider_instance_id: None,
            model: None,
            role: None,
            task_preview: "Long task to cancel",
            isolation: "shared",
            mode: "async",
            completion_wake: "always",
            status: "running",
            preparation_stage: None,
            worktree_path: None,
            branch: None,
            max_runtime_mode: RuntimeModeRank::FullAccess.as_i64(),
            max_interaction_mode: InteractionModeRank::Default.as_i64(),
            deadline_at: None,
        },
    )
    .await
    .expect("create delegation");

    let cancelled = ConversationDelegationRecord::finish(
        &pool,
        &run_id,
        "cancelled",
        None,
        Some("cancelled"),
        Some("cancelled by parent"),
    )
    .await
    .expect("finish cancelled")
    .expect("row updated");
    assert_eq!(cancelled.status, "cancelled");

    ConversationDelegationRecord::mark_delivered(&pool, std::slice::from_ref(&run_id))
        .await
        .expect("mark cancelled run delivered");
    let undelivered = ConversationDelegationRecord::list_undelivered_for_parent(&pool, parent_id)
        .await
        .expect("query undelivered");
    assert!(undelivered.is_empty());
}

#[test]
fn compose_message_with_attachments_handles_all_cases() {
    use super::launch::compose_message_with_attachments;

    assert_eq!(compose_message_with_attachments(None, &[]), None);
    assert_eq!(
        compose_message_with_attachments(Some("  "), &["".into(), "   ".into()]),
        None
    );
    assert_eq!(
        compose_message_with_attachments(Some("Inspect logs"), &[]),
        Some("Inspect logs".into())
    );
    assert_eq!(
        compose_message_with_attachments(None, &["/tmp/a.log".into(), " /tmp/b.png ".into()]),
        Some("[Attached files]\n- /tmp/a.log\n- /tmp/b.png\n".into())
    );
    assert_eq!(
        compose_message_with_attachments(Some("Please check"), &["/tmp/a.log".into()]),
        Some("Please check\n\n[Attached files]\n- /tmp/a.log\n".into())
    );
}

#[test]
fn agent_entry_is_launchable_distinguishes_ready_from_uninstalled_and_disabled() {
    use super::launch::agent_entry_is_launchable;

    assert!(agent_entry_is_launchable(&json!({
        "agent_id": "codex",
        "enabled": true,
        "lifecycle": "ready"
    })));
    assert!(agent_entry_is_launchable(&json!({
        "agent_id": "claude_code",
        "enabled": true,
        "lifecycle": "needs_auth"
    })));
    assert!(agent_entry_is_launchable(&json!({
        "agent_id": "gemini",
        "enabled": true,
        "lifecycle": "needs_config"
    })));
    assert!(!agent_entry_is_launchable(&json!({
        "agent_id": "claude_code",
        "enabled": false,
        "lifecycle": "ready"
    })));
    assert!(!agent_entry_is_launchable(&json!({
        "agent_id": "claude_code",
        "enabled": true,
        "lifecycle": "uninstalled"
    })));
    assert!(!agent_entry_is_launchable(&json!({
        "agent_id": "claude_code",
        "enabled": true,
        "lifecycle": "needs_repair"
    })));
}

#[tokio::test]
async fn remote_originated_delegation_avoids_parent_session_fk_violation() {
    use conversations::{CreateOrchestratedConversation, create_orchestrated_conversation};

    let pool = setup_test_db().await;
    let (_project_id, workspace_id, _parent_id, _existing_child) =
        seed_parent_and_child(&pool).await;

    let child_id = Uuid::new_v4();
    let remote_parent_id = Uuid::new_v4(); // Does NOT exist in local `sessions` table!
    let run_id = format!("run_remote_fk_{}", Uuid::new_v4().simple());

    // Passing `parent_conversation_id: None` on `sessions` avoids FK failure under PRAGMA foreign_keys = ON,
    // while `conversation_delegations` preserves `remote_parent_id` without FK constraints.
    create_orchestrated_conversation(
        &pool,
        CreateOrchestratedConversation {
            id: child_id,
            parent_conversation_id: None,
            parent_tool_call_id: Some("tool_remote_1".into()),
            delegation_id: Some(run_id.clone()),
            workspace_id,
            agent_id: agents::AgentId::parse("codex").unwrap(),
            provider_instance_id: None,
            title: Some("Remote Child".into()),
            initial_prompt: Some("Run tests on remote host".into()),
            policy: json!({
                "remoteParentConversationId": remote_parent_id,
            }),
        },
    )
    .await
    .expect("remote-originated child session should insert without FK error");

    let rec = ConversationDelegationRecord::create(
        &pool,
        CreateConversationDelegation {
            run_id: &run_id,
            parent_conversation_id: remote_parent_id,
            child_conversation_id: child_id,
            parent_tool_call_id: "tool_remote_1",
            target_project_id: None,
            target_workspace_id: Some(workspace_id),
            target_environment_id: None,
            agent_id: "codex",
            provider_instance_id: None,
            model: None,
            role: None,
            task_preview: "Run tests on remote host",
            isolation: "shared",
            mode: "async",
            completion_wake: "always",
            status: "running",
            preparation_stage: Some("ready"),
            worktree_path: None,
            branch: None,
            max_runtime_mode: RuntimeModeRank::FullAccess.as_i64(),
            max_interaction_mode: InteractionModeRank::Default.as_i64(),
            deadline_at: None,
        },
    )
    .await
    .expect("delegation row with remote parent id should insert cleanly");

    assert_eq!(rec.parent_conversation_id, remote_parent_id);
    let session = Session::find_by_id(&pool, child_id)
        .await
        .expect("query session")
        .expect("session exists");
    assert_eq!(session.parent_session_id, None);
    assert_eq!(session.delegation_call_id.as_deref(), Some(run_id.as_str()));
}

#[tokio::test]
async fn remote_shadow_row_syncs_status_and_formats_env_deep_link() {
    use super::reactors::{format_coalesced_completion_message, sync_remote_status_into_shadow};

    let pool = setup_test_db().await;
    let (_project_id, _workspace_id, parent_id, _local_child) = seed_parent_and_child(&pool).await;

    let remote_child_id = Uuid::new_v4(); // Lives on remote Host, NOT in local `sessions`!
    let run_id = format!("run_shadow_{}", Uuid::new_v4().simple());

    ConversationDelegationRecord::create(
        &pool,
        CreateConversationDelegation {
            run_id: &run_id,
            parent_conversation_id: parent_id,
            child_conversation_id: remote_child_id,
            parent_tool_call_id: "tool_shadow_1",
            target_project_id: None,
            target_workspace_id: None,
            target_environment_id: Some("gpu-box"),
            agent_id: "claude_code",
            provider_instance_id: None,
            model: Some("claude-sonnet-4-6"),
            role: Some("Remote Trainer"),
            task_preview: "Train evaluation baseline",
            isolation: "worktree",
            mode: "async",
            completion_wake: "always",
            status: "preparing",
            preparation_stage: Some("creating_worktree"),
            worktree_path: None,
            branch: None,
            max_runtime_mode: RuntimeModeRank::ApprovalRequired.as_i64(),
            max_interaction_mode: InteractionModeRank::Default.as_i64(),
            deadline_at: Some(Utc::now() + Duration::minutes(5)),
        },
    )
    .await
    .expect("insert local shadow row");

    // Intermediate running sync should not mark terminal.
    let still_running = sync_remote_status_into_shadow(
        &pool,
        &run_id,
        &json!({
            "run_id": run_id,
            "status": "running",
            "preparation_stage": "ready",
            "branch": "feat/gpu-eval",
            "worktree_path": "/srv/worktrees/gpu-eval",
        }),
        4096,
        &tokio::sync::Notify::new(),
    )
    .await;
    assert!(still_running.is_none());

    // Terminal sync finishes shadow row and preserves branch/worktree/result_summary.
    let finished = sync_remote_status_into_shadow(
        &pool,
        &run_id,
        &json!({
            "run_id": run_id,
            "status": "completed",
            "result_summary": "Eval passed with 98.4% accuracy.",
            "branch": "feat/gpu-eval",
            "worktree_path": "/srv/worktrees/gpu-eval",
        }),
        4096,
        &tokio::sync::Notify::new(),
    )
    .await
    .expect("terminal shadow transition");

    assert_eq!(finished.status, "completed");
    assert_eq!(finished.target_environment_id.as_deref(), Some("gpu-box"));
    assert_eq!(finished.branch.as_deref(), Some("feat/gpu-eval"));
    assert_eq!(
        finished.result_summary.as_deref(),
        Some("Eval passed with 98.4% accuracy.")
    );

    let msg = format_coalesced_completion_message(std::slice::from_ref(&finished));
    assert!(
        msg.contains(&format!(
            "dimo://conversation/{remote_child_id}?env=gpu-box"
        )),
        "completion message must include ?env=gpu-box deep link, got: {msg}"
    );
    assert!(msg.contains("Eval passed with 98.4% accuracy."));
}

#[tokio::test]
async fn orchestration_before_turn_instructions_gate_first_turn_child_space_and_disabled() {
    use super::instructions::{
        DELEGATED_CHILD_INSTRUCTIONS, ORCHESTRATION_PLUGIN_ID,
        TOP_LEVEL_ORCHESTRATION_INSTRUCTIONS, build_orchestration_before_turn_blocks,
    };

    let pool = setup_test_db().await;
    let (_project_id, workspace_id, parent_id, child_id) = seed_parent_and_child(&pool).await;

    let parent_ctx = conversations::BeforeTurnContext {
        conversation_id: parent_id,
        workspace_id,
        agent_id: agents::AgentId::parse("codex").unwrap(),
        text: "Help me inspect this repo".into(),
        display_text: "Help me inspect this repo".into(),
        origin: "user".into(),
    };

    // 1. Disabled -> empty.
    let disabled = build_orchestration_before_turn_blocks(&pool, &parent_ctx, false).await;
    assert!(disabled.is_empty());

    // 2. Collaboration origin -> empty.
    let mut collab_ctx = parent_ctx.clone();
    collab_ctx.origin = "collaboration".into();
    let collab_blocks = build_orchestration_before_turn_blocks(&pool, &collab_ctx, true).await;
    assert!(collab_blocks.is_empty());

    // 3. Ordinary session turn #1 -> injects concise top-level orchestration block.
    let turn1_blocks = build_orchestration_before_turn_blocks(&pool, &parent_ctx, true).await;
    assert_eq!(turn1_blocks.len(), 1);
    assert_eq!(turn1_blocks[0].plugin_id, ORCHESTRATION_PLUGIN_ID);
    assert_eq!(
        turn1_blocks[0].content,
        TOP_LEVEL_ORCHESTRATION_INSTRUCTIONS
    );

    // 4. Turn #2+ -> skipped once conversation_turns has >= 2 rows.
    for idx in 0..2 {
        db::models::conversation_turn::ConversationTurnRecord::create_pending(
            &pool,
            Uuid::new_v4(),
            db::models::conversation_turn::CreateConversationTurn {
                conversation_id: parent_id,
                prompt_id: None,
                text_preview: Some(&format!("turn {idx}")),
                input_blocks_json: "[]",
            },
        )
        .await
        .expect("insert turn");
    }
    let turn2_blocks = build_orchestration_before_turn_blocks(&pool, &parent_ctx, true).await;
    assert!(turn2_blocks.is_empty());

    // 5. Delegated child session -> injects compact child instructions.
    let run_id = format!("run_child_instr_{}", Uuid::new_v4().simple());
    ConversationDelegationRecord::create(
        &pool,
        CreateConversationDelegation {
            run_id: &run_id,
            parent_conversation_id: parent_id,
            child_conversation_id: child_id,
            parent_tool_call_id: "tool_instr",
            target_project_id: None,
            target_workspace_id: Some(workspace_id),
            target_environment_id: None,
            agent_id: "codex",
            provider_instance_id: None,
            model: None,
            role: None,
            task_preview: "Child task",
            isolation: "shared",
            mode: "async",
            completion_wake: "always",
            status: "running",
            preparation_stage: Some("ready"),
            worktree_path: None,
            branch: None,
            max_runtime_mode: RuntimeModeRank::FullAccess.as_i64(),
            max_interaction_mode: InteractionModeRank::Default.as_i64(),
            deadline_at: None,
        },
    )
    .await
    .expect("insert child delegation");
    let child_ctx = conversations::BeforeTurnContext {
        conversation_id: child_id,
        workspace_id,
        agent_id: agents::AgentId::parse("codex").unwrap(),
        text: "Do child task".into(),
        display_text: "Do child task".into(),
        origin: "user".into(),
    };
    let child_blocks = build_orchestration_before_turn_blocks(&pool, &child_ctx, true).await;
    assert_eq!(child_blocks.len(), 1);
    assert_eq!(child_blocks[0].content, DELEGATED_CHILD_INSTRUCTIONS);

    // 6. Collaboration Space session -> strictly skipped even when origin is "user".
    let space_id = Uuid::new_v4().to_string();
    let bot_conv_id = Uuid::new_v4();
    let mut conn = pool.acquire().await.expect("conn");
    Session::create_on_connection(
        &mut conn,
        &CreateSession {
            executor: Some("codex".into()),
            agent_id: None,
            provider_instance_id: None,
            initial_prompt: None,
            name: Some("Bot Space Session".into()),
            status: None,
            task_id: None,
        },
        bot_conv_id,
        workspace_id,
    )
    .await
    .expect("create bot session");
    drop(conn);
    sqlx::query(
        r#"INSERT INTO collaboration_spaces (id, workspace_id, name, created_at)
           VALUES (?, ?, 'Bot Space', datetime('now'))"#,
    )
    .bind(&space_id)
    .bind(workspace_id.to_string())
    .execute(&pool)
    .await
    .expect("insert space");
    sqlx::query(
        r#"INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
           VALUES (?, ?, ?, 'HelperBot', 'agent', 1)"#,
    )
    .bind(&space_id)
    .bind(Uuid::new_v4().to_string())
    .bind(bot_conv_id.to_string())
    .execute(&pool)
    .await
    .expect("insert space member");

    let space_ctx = conversations::BeforeTurnContext {
        conversation_id: bot_conv_id,
        workspace_id,
        agent_id: agents::AgentId::parse("codex").unwrap(),
        text: "Hello bot".into(),
        display_text: "Hello bot".into(),
        origin: "user".into(),
    };
    let space_blocks = build_orchestration_before_turn_blocks(&pool, &space_ctx, true).await;
    assert!(
        space_blocks.is_empty(),
        "Collaboration Space sessions must never receive orchestration instructions"
    );
}

#[tokio::test]
async fn resolve_caller_mode_limit_respects_live_yolo_config_options_plan_and_monotonic_ceiling() {
    use agents::{
        AgentAutoApproveMode, AgentSessionConfigChoice, AgentSessionConfigOption,
        AgentSessionControlsSnapshot, AgentSessionMode,
    };

    let pool = setup_test_db().await;
    let (project_id, workspace_id, parent_id, child_id) = seed_parent_and_child(&pool).await;

    let yolo_controls = AgentSessionControlsSnapshot {
        modes: vec![
            AgentSessionMode {
                id: "default".into(),
                label: "Default".into(),
                description: None,
            },
            AgentSessionMode {
                id: "plan".into(),
                label: "Plan".into(),
                description: None,
            },
            AgentSessionMode {
                id: "yolo".into(),
                label: "YOLO".into(),
                description: None,
            },
        ],
        current_mode: Some("yolo".into()),
        ..Default::default()
    };

    // 1. auto_approve_mode == Off, but controls.current_mode == Some("yolo") (Antigravity) -> FullAccess.
    let resolved_yolo = super::service::resolve_caller_mode_limit_with_pool(
        &pool,
        parent_id,
        OrchestrationModeLimit::full(),
        Some(&yolo_controls),
        Some(AgentAutoApproveMode::Off),
    )
    .await;
    assert_eq!(resolved_yolo, OrchestrationModeLimit::full());

    // 2. Only config_options (category = "mode", value = "yolo") sets YOLO -> FullAccess.
    let config_option_yolo = AgentSessionControlsSnapshot {
        current_mode: None,
        config_options: vec![AgentSessionConfigOption {
            key: "permission_mode".into(),
            label: "Mode".into(),
            description: None,
            category: Some("mode".into()),
            value: Some(json!("yolo")),
            choices: vec![
                AgentSessionConfigChoice {
                    value: json!("default"),
                    label: "Default".into(),
                    description: None,
                },
                AgentSessionConfigChoice {
                    value: json!("yolo"),
                    label: "YOLO".into(),
                    description: None,
                },
            ],
            dependency: None,
        }],
        ..Default::default()
    };
    let resolved_config_yolo = super::service::resolve_caller_mode_limit_with_pool(
        &pool,
        parent_id,
        OrchestrationModeLimit::full(),
        Some(&config_option_yolo),
        Some(AgentAutoApproveMode::Off),
    )
    .await;
    assert_eq!(resolved_config_yolo, OrchestrationModeLimit::full());

    // 3. auto_approve_mode == Off and controls.current_mode == Some("default") -> ApprovalRequired.
    let default_controls = AgentSessionControlsSnapshot {
        modes: yolo_controls.modes.clone(),
        current_mode: Some("default".into()),
        ..Default::default()
    };
    let resolved_default = super::service::resolve_caller_mode_limit_with_pool(
        &pool,
        parent_id,
        OrchestrationModeLimit::full(),
        Some(&default_controls),
        Some(AgentAutoApproveMode::Off),
    )
    .await;
    assert_eq!(resolved_default, OrchestrationModeLimit::approval_required());

    // 4. Delegated child persisted as ApprovalRequired in SQLite stays clamped even when its
    //    ACP current_mode == Some("yolo") (monotonic ceiling preserved).
    let run_id = format!("run_clamp_{}", Uuid::new_v4().simple());
    ConversationDelegationRecord::create(
        &pool,
        CreateConversationDelegation {
            run_id: &run_id,
            parent_conversation_id: parent_id,
            child_conversation_id: child_id,
            parent_tool_call_id: "tool_clamp",
            target_project_id: Some(project_id),
            target_workspace_id: Some(workspace_id),
            target_environment_id: None,
            agent_id: "antigravity",
            provider_instance_id: None,
            model: None,
            role: None,
            task_preview: "Restricted child",
            isolation: "shared",
            mode: "async",
            completion_wake: "always",
            status: "running",
            preparation_stage: Some("ready"),
            worktree_path: None,
            branch: None,
            max_runtime_mode: RuntimeModeRank::ApprovalRequired.as_i64(),
            max_interaction_mode: InteractionModeRank::Default.as_i64(),
            deadline_at: None,
        },
    )
    .await
    .expect("create restricted delegation record");

    let resolved_clamped_child = super::service::resolve_caller_mode_limit_with_pool(
        &pool,
        child_id,
        OrchestrationModeLimit::full(),
        Some(&yolo_controls),
        Some(AgentAutoApproveMode::Off),
    )
    .await;
    assert_eq!(
        resolved_clamped_child,
        OrchestrationModeLimit::approval_required()
    );

    // 5. controls.current_mode == Some("plan") -> still returns plan_only().
    let plan_controls = AgentSessionControlsSnapshot {
        modes: yolo_controls.modes.clone(),
        current_mode: Some("plan".into()),
        ..Default::default()
    };
    let resolved_plan = super::service::resolve_caller_mode_limit_with_pool(
        &pool,
        parent_id,
        OrchestrationModeLimit::full(),
        Some(&plan_controls),
        Some(AgentAutoApproveMode::Yolo),
    )
    .await;
    assert_eq!(resolved_plan, OrchestrationModeLimit::plan_only());
}

#[test]
fn launch_mode_enforcement_downgrades_default_yolo_and_applies_requested_full_access() {
    use std::collections::BTreeMap;

    use agents::{AgentSessionControlsSnapshot, AgentSessionMode};

    use super::launch::resolve_launch_mode_and_overrides;

    let agy_default_yolo = AgentSessionControlsSnapshot {
        modes: vec![
            AgentSessionMode {
                id: "default".into(),
                label: "Default".into(),
                description: None,
            },
            AgentSessionMode {
                id: "plan".into(),
                label: "Plan".into(),
                description: None,
            },
            AgentSessionMode {
                id: "yolo".into(),
                label: "YOLO".into(),
                description: None,
            },
        ],
        current_mode: Some("yolo".into()),
        ..Default::default()
    };

    // 1. ApprovalRequired + agent defaults to YOLO -> forces downgrade to "default".
    let (mode_override, overrides) = resolve_launch_mode_and_overrides(
        OrchestrationModeLimit::approval_required(),
        None,
        &agy_default_yolo,
        None,
        BTreeMap::new(),
    );
    assert_eq!(mode_override.as_deref(), Some("default"));
    assert!(overrides.is_empty());

    // 1b. ApprovalRequired also strips an explicit options.mode = "yolo" escape attempt.
    let mut sneaked_yolo = BTreeMap::new();
    sneaked_yolo.insert("mode".into(), "yolo".into());
    let (mode_override, overrides) = resolve_launch_mode_and_overrides(
        OrchestrationModeLimit::approval_required(),
        None,
        &agy_default_yolo,
        None,
        sneaked_yolo,
    );
    assert_eq!(mode_override.as_deref(), Some("default"));
    assert!(overrides.iter().all(|o| !o.key.eq_ignore_ascii_case("mode")));

    // 2. FullAccess + explicit runtime_mode = FullAccess + no options.mode -> auto-applies highest mode.
    let claude_default = AgentSessionControlsSnapshot {
        modes: vec![
            AgentSessionMode {
                id: "default".into(),
                label: "Default".into(),
                description: None,
            },
            AgentSessionMode {
                id: "bypassPermissions".into(),
                label: "Bypass Permissions".into(),
                description: None,
            },
        ],
        current_mode: Some("default".into()),
        ..Default::default()
    };
    let (mode_override, _) = resolve_launch_mode_and_overrides(
        OrchestrationModeLimit::full(),
        Some(RuntimeModeRank::FullAccess),
        &claude_default,
        None,
        BTreeMap::new(),
    );
    assert_eq!(mode_override.as_deref(), Some("bypassPermissions"));

    // 2b. FullAccess + explicit options.mode -> respects caller's explicit options.mode.
    let mut explicit_opts = BTreeMap::new();
    explicit_opts.insert("mode".into(), "default".into());
    let (mode_override, overrides) = resolve_launch_mode_and_overrides(
        OrchestrationModeLimit::full(),
        Some(RuntimeModeRank::FullAccess),
        &claude_default,
        None,
        explicit_opts,
    );
    assert_eq!(mode_override, None);
    assert!(overrides
        .iter()
        .any(|o| o.key == "mode" && o.value == "default"));

    // 2c. FullAccess without explicit requested_runtime_mode -> does not force mode override.
    let (mode_override, _) = resolve_launch_mode_and_overrides(
        OrchestrationModeLimit::full(),
        None,
        &claude_default,
        None,
        BTreeMap::new(),
    );
    assert_eq!(mode_override, None);

    // 3. Antigravity without `default` (`[accept-edits, plan, yolo]`):
    //    - ApprovalRequired downgrades YOLO (and sneaked options.mode = "yolo") to `accept-edits`,
    //      never falling back to removed `default`.
    //    - FullAccess selects `yolo`.
    //    - Parent caller mode limit derives ApprovalRequired from `accept-edits` and FullAccess from `yolo`.
    let agy_without_default = AgentSessionControlsSnapshot {
        modes: vec![
            AgentSessionMode {
                id: "accept-edits".into(),
                label: "Accept edits".into(),
                description: None,
            },
            AgentSessionMode {
                id: "plan".into(),
                label: "Plan".into(),
                description: None,
            },
            AgentSessionMode {
                id: "yolo".into(),
                label: "YOLO".into(),
                description: None,
            },
        ],
        current_mode: Some("yolo".into()),
        ..Default::default()
    };

    let (mode_override, overrides) = resolve_launch_mode_and_overrides(
        OrchestrationModeLimit::approval_required(),
        None,
        &agy_without_default,
        None,
        BTreeMap::new(),
    );
    assert_eq!(mode_override.as_deref(), Some("accept-edits"));
    assert!(overrides.is_empty());

    let mut sneaked_agy_yolo = BTreeMap::new();
    sneaked_agy_yolo.insert("mode".into(), "yolo".into());
    let (mode_override, overrides) = resolve_launch_mode_and_overrides(
        OrchestrationModeLimit::approval_required(),
        None,
        &agy_without_default,
        None,
        sneaked_agy_yolo,
    );
    assert_eq!(mode_override.as_deref(), Some("accept-edits"));
    assert!(overrides.iter().all(|o| !o.key.eq_ignore_ascii_case("mode")));

    let mut agy_accept_edits = agy_without_default.clone();
    agy_accept_edits.current_mode = Some("accept-edits".into());
    let (mode_override, _) = resolve_launch_mode_and_overrides(
        OrchestrationModeLimit::full(),
        Some(RuntimeModeRank::FullAccess),
        &agy_accept_edits,
        None,
        BTreeMap::new(),
    );
    assert_eq!(mode_override.as_deref(), Some("yolo"));

    let parent_accept_edits_limit = super::service::resolve_caller_mode_limit_from_state(
        OrchestrationModeLimit::full(),
        Some(&agy_accept_edits),
        Some(agents::AgentAutoApproveMode::Off),
        None,
    );
    assert_eq!(
        parent_accept_edits_limit,
        OrchestrationModeLimit::approval_required()
    );

    let parent_yolo_limit = super::service::resolve_caller_mode_limit_from_state(
        OrchestrationModeLimit::full(),
        Some(&agy_without_default),
        Some(agents::AgentAutoApproveMode::Off),
        None,
    );
    assert_eq!(parent_yolo_limit, OrchestrationModeLimit::full());
}
