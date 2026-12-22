//! `conversation.steer` through the plugin Conversation host against a real
//! Application Core on an Agent without native in-flight steering.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Arc,
};

use agents::{AgentContentBlock, AgentId, AgentRuntime, SessionLaunchLock, runtime_event_channel};
use application::{
    ApplicationCore, ConversationSessionExecutionPort, SqliteConversationRepository,
};
use async_trait::async_trait;
use conversations::{
    AgentRuntimeLaunchSettings, ConversationContext, ConversationHost, ConversationInputControl,
    ConversationInputStatus, ConversationServiceError, ConversationSessionService,
    ConversationStartTurnInput,
};
use db::models::{
    conversation::{ConversationRecord, CreateConversationRecord},
    conversation_turn::ConversationTurnRecord,
    plugin_host_store::PluginHostStore,
    project::{CreateProject, Project},
    task::{CreateTask, Task},
    workspace::{CreateWorkspace, Workspace},
    workspace_repo::RepoWithTargetBranch,
};
use deployment::Deployment;
use local_deployment::LocalDeployment;
use plugins::{PluginConversationHost, PluginConversationSteer};
use server::HostPluginConversationHost;
use sqlx::SqlitePool;
use tokio::sync::Mutex;
use uuid::Uuid;

const PLUGIN: &str = "test.steer";

struct NonNativeHost;

#[async_trait]
impl ConversationHost for NonNativeHost {
    fn resolve_working_dir(
        &self,
        _: &Workspace,
        container: &str,
        _: &[RepoWithTargetBranch],
    ) -> Option<String> {
        Some(container.into())
    }

    fn resolve_additional_directories(
        &self,
        _: &Workspace,
        _: &str,
        _: &[RepoWithTargetBranch],
        _: &str,
    ) -> Vec<PathBuf> {
        Vec::new()
    }

    async fn build_prompt_blocks(
        &self,
        _: &str,
        text: String,
        _: &[String],
        _: &[agents::ConversationFileRef],
    ) -> Result<Vec<AgentContentBlock>, ConversationServiceError> {
        Ok(vec![AgentContentBlock::Text { text }])
    }

    async fn launch_settings(
        &self,
        _: &SqlitePool,
        agent: &AgentId,
    ) -> Result<AgentRuntimeLaunchSettings, ConversationServiceError> {
        Ok(AgentRuntimeLaunchSettings {
            auto_approve_mode: agents::AgentAutoApproveMode::Off,
            env: HashMap::new(),
            launch_lock: SessionLaunchLock {
                agent_id: agent.clone(),
                absolute_acp_program: std::env::temp_dir().join("fixture-acp"),
                args: Vec::new(),
                env: BTreeMap::new(),
                runtime_version: "fixture".into(),
                acp_version: "fixture".into(),
            },
        })
    }
}

struct Fixture {
    _data: tempfile::TempDir,
    _work: tempfile::TempDir,
    event_task: tokio::task::JoinHandle<()>,
    pool: SqlitePool,
    service: ConversationSessionService,
    inputs: ConversationInputControl,
    host: HostPluginConversationHost,
    conversation: Uuid,
    workspace: Uuid,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.event_task.abort();
    }
}

impl Fixture {
    async fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let deployment = Arc::new(LocalDeployment::new_at(data.path()).await.unwrap());
        let pool = deployment.db().pool.clone();
        let project = Project::create(
            &pool,
            &CreateProject {
                name: "plugin-steer".into(),
                root_path: work.path().to_string_lossy().into(),
                ..Default::default()
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap();
        let task = Task::create(
            &pool,
            &CreateTask::from_title_description(project.id, "plugin-steer".into(), None),
            Uuid::new_v4(),
        )
        .await
        .unwrap();
        let workspace = Workspace::create(
            &pool,
            &CreateWorkspace {
                project_id: project.id,
                parent_workspace_id: None,
                branch: "main".into(),
                container_ref: Some(work.path().to_string_lossy().into()),
                use_worktree: false,
                agent_working_dir: Some(work.path().to_string_lossy().into()),
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .unwrap();
        let conversation = Uuid::new_v4();
        ConversationRecord::create(
            &pool,
            conversation,
            CreateConversationRecord {
                workspace_id: workspace.id,
                task_id: None,
                title: None,
                initial_prompt: None,
                status: None,
                executor: Some("codex"),
            },
        )
        .await
        .unwrap();

        let publisher = Arc::new(conversations::NoopConversationEventPublisher);
        let (event_sink, event_rx) = runtime_event_channel();
        let ctx = ConversationContext {
            deployment: deployment.clone(),
            agent_runtime: Arc::new(AgentRuntime::new_with_driver(event_sink, false)),
            turn_locks: Arc::new(Mutex::new(HashMap::new())),
            runtime_states: Default::default(),
            row_projectors: Default::default(),
            input_edit_locks: Default::default(),
            host: Arc::new(NonNativeHost),
            event_publisher: publisher.clone(),
        };
        let event_task = conversations::start_agent_event_persistence(ctx.clone(), event_rx);
        let host = HostPluginConversationHost::new(pool.clone(), data.path().join("scratch"));
        host.attach_core(Arc::new(ApplicationCore::with_execution(
            SqliteConversationRepository::new(pool.clone()),
            Arc::new(ConversationSessionExecutionPort::new(ctx.clone())),
        )));
        PluginHostStore::from_pool(pool.clone())
            .bind_conversation(PLUGIN, conversation)
            .await
            .unwrap();
        Self {
            _data: data,
            _work: work,
            event_task,
            inputs: ConversationInputControl::with_publisher(pool.clone(), publisher),
            service: ConversationSessionService::new(ctx),
            pool,
            host,
            conversation,
            workspace: workspace.id,
        }
    }

    async fn start_turn(&self) -> Uuid {
        let (turn, _) = self
            .service
            .start_turn(ConversationStartTurnInput {
                continuation_policy: Some(agents::conversation::ContinuationPolicy::Portable),
                expected_binding_revision: None,
                agent_id: AgentId::parse("codex").unwrap(),
                workspace_id: self.workspace,
                conversation_id: self.conversation,
                executor_profile_id: None,
                text: "initial prompt".into(),
                display_text: None,
                images: Vec::new(),
                mode_override: None,
                config_overrides: Vec::new(),
                workflow_refs: Vec::new(),
                file_refs: Vec::new(),
                internal_prompt_contributions: Vec::new(),
                queued_input_claim: None,
                operation_id: Some(Uuid::new_v4()),
                collaboration_origin: None,
                provider_instance_id: None,
                visibility: agents::ConversationInputVisibility::User,
                internal_event_kind: None,
            })
            .await
            .unwrap();
        assert_eq!(turn.status, "running");
        turn.turn_id
    }

    async fn steer(&self, turn_id: Uuid, allow: Option<bool>) -> serde_json::Value {
        self.host
            .steer(
                PLUGIN,
                PluginConversationSteer {
                    conversation_id: self.conversation.to_string(),
                    expected_turn_id: turn_id.to_string(),
                    text: "peer message".into(),
                    images: Vec::new(),
                    allow_interrupt_restart: allow,
                },
            )
            .await
            .unwrap()
    }

    async fn turn_status(&self, turn_id: Uuid) -> String {
        ConversationTurnRecord::find_by_id(&self.pool, turn_id)
            .await
            .unwrap()
            .unwrap()
            .status
    }
}

#[tokio::test]
async fn non_interrupting_steer_queues_the_text_without_touching_the_running_turn() {
    let fx = Fixture::new().await;
    let turn_id = fx.start_turn().await;

    let receipt = fx.steer(turn_id, Some(false)).await;

    assert_eq!(receipt["status"], "rejected");
    assert!(
        receipt
            .get("restartedTurnId")
            .is_none_or(serde_json::Value::is_null)
    );
    assert_eq!(fx.turn_status(turn_id).await, "running");
    let queued_id = receipt["queuedInput"]["inputId"]
        .as_str()
        .expect("queued input receipt");
    let inputs = fx.inputs.list(fx.conversation).await.unwrap();
    let queued = inputs
        .iter()
        .filter(|input| input.status == ConversationInputStatus::Queued)
        .collect::<Vec<_>>();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].id.to_string(), queued_id);
    assert_eq!(queued[0].payload.text, "peer message");
}

#[tokio::test]
async fn steer_without_the_flag_keeps_interrupt_restart() {
    let fx = Fixture::new().await;
    let turn_id = fx.start_turn().await;

    let receipt = fx.steer(turn_id, None).await;

    assert_eq!(receipt["status"], "accepted");
    assert_eq!(receipt["deliveryMode"], "interrupt_restart");
    assert!(receipt.get("queuedInput").is_none());
    assert_eq!(fx.turn_status(turn_id).await, "cancelled");
}
