use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use application::{
    ApplicationCore, ApplicationError, CancelConversationInputRequest, CancelConversationTurn,
    ConversationOutputView, ConversationSteeringStatus, CreateConversation,
    ListConversationInputsRequest, Principal, RespondConversationPermission,
    RespondConversationQuestion, SqliteConversationRepository, SteerConversationTurnRequest,
    SubmitConversationInputRequest,
};
use async_trait::async_trait;
use conversations::ConversationProjector;
use db::{
    DbPool,
    models::{conversation::DbConversationSummary, plugin_host_store::PluginHostStore},
};
use plugins::{
    PluginConversationCancelInput, PluginConversationCreate, PluginConversationDraftInsert,
    PluginConversationDraftReceipt, PluginConversationEnqueue, PluginConversationError,
    PluginConversationErrorCode, PluginConversationEventPage, PluginConversationHost,
    PluginConversationInputReceipt, PluginConversationPermission, PluginConversationQuestion,
    PluginConversationSteer, PluginConversationSummary, PluginConversationTurn,
    PluginConversationView,
};
use remote_protocol::ErrorCode;
use serde_json::json;
use uuid::Uuid;

use crate::host::events::HostEventBus;

pub struct HostPluginConversationHost {
    store: PluginHostStore,
    scratch_root: PathBuf,
    core: OnceLock<Arc<ApplicationCore<SqliteConversationRepository>>>,
    events: Option<Arc<HostEventBus>>,
}

impl HostPluginConversationHost {
    pub fn new(pool: DbPool, scratch_root: PathBuf) -> Self {
        Self {
            store: PluginHostStore::from_pool(pool),
            scratch_root,
            core: OnceLock::new(),
            events: None,
        }
    }

    pub fn with_events(mut self, events: Arc<HostEventBus>) -> Self {
        self.events = Some(events);
        self
    }

    pub fn attach_core(&self, core: Arc<ApplicationCore<SqliteConversationRepository>>) {
        let _ = self.core.set(core);
    }

    fn core(
        &self,
    ) -> Result<&ApplicationCore<SqliteConversationRepository>, PluginConversationError> {
        self.core.get().map(Arc::as_ref).ok_or_else(|| {
            PluginConversationError::new(
                PluginConversationErrorCode::Unavailable,
                "Conversation core is not attached",
            )
        })
    }

    async fn require_bound(
        &self,
        plugin_id: &str,
        conversation_id: Uuid,
    ) -> Result<(), PluginConversationError> {
        let bound = self
            .store
            .is_conversation_bound(plugin_id, conversation_id)
            .await
            .map_err(store_failed)?;
        if !bound {
            return Err(PluginConversationError::new(
                PluginConversationErrorCode::ScopeDenied,
                "No conversation is bound to this plugin",
            ));
        }
        Ok(())
    }

    async fn bind(
        &self,
        plugin_id: &str,
        conversation_id: Uuid,
    ) -> Result<(), PluginConversationError> {
        self.store
            .bind_conversation(plugin_id, conversation_id)
            .await
            .map_err(store_failed)
    }

    async fn bound_summary(
        &self,
        plugin_id: &str,
        conversation_id: Uuid,
    ) -> Result<DbConversationSummary, PluginConversationError> {
        self.require_bound(plugin_id, conversation_id).await?;
        self.store
            .find_conversation_summary(conversation_id)
            .await
            .map_err(store_failed)?
            .ok_or_else(|| {
                PluginConversationError::new(
                    PluginConversationErrorCode::NotFound,
                    format!("conversation {conversation_id} was not found"),
                )
            })
    }

    async fn view_for(
        &self,
        summary: DbConversationSummary,
    ) -> Result<PluginConversationView, PluginConversationError> {
        let output = self
            .core()?
            .conversation_output(&Principal::local_desktop(), summary.id)
            .await
            .map_err(map_application)?;
        let inputs = self
            .core()?
            .list_conversation_inputs(
                &Principal::local_desktop(),
                ListConversationInputsRequest {
                    conversation_id: summary.id,
                },
            )
            .await
            .ok();
        let mut view = view_from(summary, output);
        if let Some(inputs) = inputs {
            view.inputs = Some(serde_json::to_value(inputs).map_err(|error| {
                PluginConversationError::new(PluginConversationErrorCode::Failed, error.to_string())
            })?);
        }
        Ok(view)
    }

    async fn resolve_workspace_id(
        &self,
        plugin_id: &str,
        workspace_id: Option<&str>,
    ) -> Result<Uuid, PluginConversationError> {
        match workspace_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(id) => parse_uuid(id, "workspaceId"),
            None => self.ensure_scratch_workspace(plugin_id).await,
        }
    }

    async fn ensure_scratch_workspace(
        &self,
        plugin_id: &str,
    ) -> Result<Uuid, PluginConversationError> {
        if let Some(existing) = self
            .store
            .find_scratch_workspace(plugin_id)
            .await
            .map_err(store_failed)?
        {
            return Ok(existing);
        }

        let root = self.scratch_root.join(plugin_id);
        ensure_git_repo(&root)?;
        self.store
            .create_scratch_workspace(plugin_id, &root)
            .await
            .map_err(store_failed)
    }
}

#[async_trait]
impl PluginConversationHost for HostPluginConversationHost {
    async fn create(
        &self,
        plugin_id: &str,
        request: PluginConversationCreate,
    ) -> Result<PluginConversationView, PluginConversationError> {
        let workspace_id = self
            .resolve_workspace_id(plugin_id, request.workspace_id.as_deref())
            .await?;
        let prompt = request
            .prompt
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let summary = self
            .core()?
            .create_conversation(
                &Principal::local_desktop(),
                CreateConversation {
                    workspace_id,
                    agent_id: request.agent_id.clone(),
                    title: request.title.clone(),
                    initial_prompt: prompt.clone(),
                },
            )
            .await
            .map_err(map_application)?;
        self.bind(plugin_id, summary.id).await?;
        if let Some(text) = prompt {
            let _ = self
                .enqueue(
                    plugin_id,
                    PluginConversationEnqueue {
                        conversation_id: summary.id.to_string(),
                        text,
                        images: Vec::new(),
                        mode_override: None,
                    },
                )
                .await?;
        }
        let summary = self
            .store
            .find_conversation_summary(summary.id)
            .await
            .map_err(store_failed)?
            .ok_or_else(|| {
                PluginConversationError::new(
                    PluginConversationErrorCode::NotFound,
                    "conversation was not created",
                )
            })?;
        self.view_for(summary).await
    }

    async fn list(
        &self,
        plugin_id: &str,
    ) -> Result<Vec<PluginConversationSummary>, PluginConversationError> {
        let summaries = self
            .store
            .list_bound_conversation_summaries(plugin_id)
            .await
            .map_err(store_failed)?;
        Ok(summaries.iter().map(summary_from).collect())
    }

    async fn get(
        &self,
        plugin_id: &str,
        conversation_id: &str,
    ) -> Result<PluginConversationView, PluginConversationError> {
        let conversation_id = parse_uuid(conversation_id, "conversationId")?;
        let summary = self.bound_summary(plugin_id, conversation_id).await?;
        self.view_for(summary).await
    }

    async fn enqueue(
        &self,
        plugin_id: &str,
        request: PluginConversationEnqueue,
    ) -> Result<PluginConversationInputReceipt, PluginConversationError> {
        let conversation_id = parse_uuid(&request.conversation_id, "conversationId")?;
        let summary = self.bound_summary(plugin_id, conversation_id).await?;
        let agent_id = summary.agent_id.clone().ok_or_else(|| {
            PluginConversationError::new(
                PluginConversationErrorCode::Invalid,
                "conversation has no agent",
            )
        })?;
        let submission = self
            .core()?
            .submit_conversation_input(
                &Principal::local_desktop(),
                Uuid::new_v4(),
                SubmitConversationInputRequest {
                    conversation_id,
                    payload: agents::ConversationInputPayload {
                        continuation_policy: None,
                        expected_binding_revision: None,
                        agent_id,
                        workspace_id: summary.workspace_id,
                        executor_profile_id: None,
                        text: request.text,
                        display_text: None,
                        images: request.images,
                        mode_override: request.mode_override,
                        config_overrides: Vec::new(),
                        workflow_refs: Vec::new(),
                        file_refs: Vec::new(),
                        internal_prompt_contributions: Vec::new(),
                        collaboration_origin: None,
                        provider_instance_id: None,
                        visibility: agents::ConversationInputVisibility::User,
                        internal_event_kind: None,
                    },
                },
            )
            .await
            .map_err(map_application)?;
        Ok(PluginConversationInputReceipt {
            input_id: submission.input.id.to_string(),
            conversation_id: conversation_id.to_string(),
            turn_id: submission.turn.map(|turn| turn.turn_id.to_string()),
        })
    }

    async fn steer(
        &self,
        plugin_id: &str,
        request: PluginConversationSteer,
    ) -> Result<serde_json::Value, PluginConversationError> {
        let conversation_id = parse_uuid(&request.conversation_id, "conversationId")?;
        self.require_bound(plugin_id, conversation_id).await?;
        let expected_turn_id = parse_uuid(&request.expected_turn_id, "expectedTurnId")?;
        let allow_interrupt_restart = request.allow_interrupt_restart.unwrap_or(true);
        let receipt = self
            .core()?
            .steer_conversation_turn(
                &Principal::local_desktop(),
                Uuid::new_v4(),
                SteerConversationTurnRequest {
                    conversation_id,
                    expected_turn_id,
                    text: request.text.clone(),
                    display_text: None,
                    images: request.images.clone(),
                    file_refs: Vec::new(),
                    mode_override: None,
                    config_overrides: Vec::new(),
                    promoted_input_id: None,
                    expected_revision: None,
                    allow_interrupt_restart,
                },
            )
            .await
            .map_err(map_application)?;
        let mut value = serde_json::to_value(&receipt).map_err(json_failed)?;
        // A Rejected steering never reached the Agent. Without the
        // interrupt-restart fallback, hand the text to the durable input queue
        // (ADR-0044) so it runs after the current Turn instead of being lost.
        // Unknown settlements may already have reached the Agent: never re-send.
        if !allow_interrupt_restart && receipt.status == ConversationSteeringStatus::Rejected {
            let queued = self
                .enqueue(
                    plugin_id,
                    PluginConversationEnqueue {
                        conversation_id: request.conversation_id,
                        text: request.text,
                        images: request.images,
                        mode_override: None,
                    },
                )
                .await?;
            if let Some(object) = value.as_object_mut() {
                object.insert(
                    "queuedInput".to_owned(),
                    serde_json::to_value(queued).map_err(json_failed)?,
                );
            }
        }
        Ok(value)
    }

    async fn cancel(
        &self,
        plugin_id: &str,
        conversation_id: &str,
    ) -> Result<(), PluginConversationError> {
        let conversation_id = parse_uuid(conversation_id, "conversationId")?;
        self.require_bound(plugin_id, conversation_id).await?;
        self.core()?
            .cancel_conversation_turn(
                &Principal::local_desktop(),
                CancelConversationTurn {
                    conversation_id,
                    reason: None,
                },
            )
            .await
            .map_err(map_application)
    }

    async fn cancel_input(
        &self,
        plugin_id: &str,
        request: PluginConversationCancelInput,
    ) -> Result<serde_json::Value, PluginConversationError> {
        let conversation_id = parse_uuid(&request.conversation_id, "conversationId")?;
        self.require_bound(plugin_id, conversation_id).await?;
        let input_id = parse_uuid(&request.input_id, "inputId")?;
        let view = self
            .core()?
            .cancel_conversation_input(
                &Principal::local_desktop(),
                Uuid::new_v4(),
                CancelConversationInputRequest {
                    conversation_id,
                    input_id,
                    expected_revision: request.expected_revision,
                },
            )
            .await
            .map_err(map_application)?;
        serde_json::to_value(view).map_err(|error| {
            PluginConversationError::new(PluginConversationErrorCode::Failed, error.to_string())
        })
    }

    async fn list_inputs(
        &self,
        plugin_id: &str,
        conversation_id: &str,
    ) -> Result<serde_json::Value, PluginConversationError> {
        let conversation_id = parse_uuid(conversation_id, "conversationId")?;
        self.require_bound(plugin_id, conversation_id).await?;
        let inputs = self
            .core()?
            .list_conversation_inputs(
                &Principal::local_desktop(),
                ListConversationInputsRequest { conversation_id },
            )
            .await
            .map_err(map_application)?;
        Ok(json!({ "inputs": inputs }))
    }

    async fn respond_permission(
        &self,
        plugin_id: &str,
        request: PluginConversationPermission,
    ) -> Result<(), PluginConversationError> {
        let conversation_id = parse_uuid(&request.conversation_id, "conversationId")?;
        self.require_bound(plugin_id, conversation_id).await?;
        self.core()?
            .respond_conversation_permission(
                &Principal::local_desktop(),
                RespondConversationPermission {
                    conversation_id,
                    permission_id: request.permission_id,
                    response: request.response,
                },
            )
            .await
            .map_err(map_application)
    }

    async fn respond_question(
        &self,
        plugin_id: &str,
        request: PluginConversationQuestion,
    ) -> Result<(), PluginConversationError> {
        let conversation_id = parse_uuid(&request.conversation_id, "conversationId")?;
        self.require_bound(plugin_id, conversation_id).await?;
        self.core()?
            .respond_conversation_question(
                &Principal::local_desktop(),
                RespondConversationQuestion {
                    conversation_id,
                    question_id: request.question_id,
                    response: request.response,
                },
            )
            .await
            .map_err(map_application)
    }

    async fn set_mode(
        &self,
        plugin_id: &str,
        conversation_id: &str,
        mode_id: &str,
    ) -> Result<(), PluginConversationError> {
        let conversation_id = parse_uuid(conversation_id, "conversationId")?;
        self.require_bound(plugin_id, conversation_id).await?;
        self.core()?
            .set_session_mode(
                &Principal::local_desktop(),
                conversation_id,
                mode_id.to_owned(),
            )
            .await
            .map_err(map_application)
    }

    async fn set_config_option(
        &self,
        plugin_id: &str,
        conversation_id: &str,
        key: &str,
        value: serde_json::Value,
    ) -> Result<(), PluginConversationError> {
        let conversation_id = parse_uuid(conversation_id, "conversationId")?;
        self.require_bound(plugin_id, conversation_id).await?;
        self.core()?
            .set_session_config_option(
                &Principal::local_desktop(),
                conversation_id,
                key.to_owned(),
                value,
            )
            .await
            .map_err(map_application)
    }

    async fn events_since(
        &self,
        plugin_id: &str,
        conversation_id: &str,
        after_sequence: i64,
    ) -> Result<PluginConversationEventPage, PluginConversationError> {
        let conversation_id = parse_uuid(conversation_id, "conversationId")?;
        self.require_bound(plugin_id, conversation_id).await?;
        let (rows, last_sequence) =
            ConversationProjector::rows_since(self.store.pool(), conversation_id, after_sequence)
                .await
                .map_err(store_failed)?;
        Ok(PluginConversationEventPage {
            conversation_id: conversation_id.to_string(),
            after_sequence,
            last_sequence,
            rows: serde_json::to_value(rows).map_err(|error| {
                PluginConversationError::new(PluginConversationErrorCode::Failed, error.to_string())
            })?,
        })
    }

    async fn catalog(
        &self,
        _plugin_id: &str,
    ) -> Result<serde_json::Value, PluginConversationError> {
        let catalog = self
            .core()?
            .conversation_catalog(&Principal::local_desktop())
            .await
            .map_err(map_application)?;
        Ok(json!({ "agents": catalog.agents }))
    }

    async fn archive(
        &self,
        plugin_id: &str,
        conversation_id: &str,
    ) -> Result<(), PluginConversationError> {
        let conversation_id = parse_uuid(conversation_id, "conversationId")?;
        self.require_bound(plugin_id, conversation_id).await?;
        self.core()?
            .set_conversation_status(
                &Principal::local_desktop(),
                conversation_id,
                "archived".into(),
            )
            .await
            .map_err(map_application)
    }

    async fn grant(
        &self,
        plugin_id: &str,
        conversation_id: &str,
    ) -> Result<(), PluginConversationError> {
        let conversation_id = parse_uuid(conversation_id, "conversationId")?;
        let exists = self
            .store
            .find_conversation_summary(conversation_id)
            .await
            .map_err(store_failed)?;
        if exists.is_none() {
            return Err(PluginConversationError::new(
                PluginConversationErrorCode::NotFound,
                format!("conversation {conversation_id} was not found"),
            ));
        }
        self.store
            .bind_conversation_for_mcp_session(plugin_id, conversation_id)
            .await
            .map(|_| ())
            .map_err(store_failed)
    }

    async fn insert_draft(
        &self,
        plugin_id: &str,
        request: PluginConversationDraftInsert,
    ) -> Result<PluginConversationDraftReceipt, PluginConversationError> {
        let conversation_id = match request
            .conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            Some(id) => {
                let uuid = parse_uuid(id, "conversationId")?;
                self.require_bound(plugin_id, uuid).await?;
                Some(id.to_owned())
            }
            None => None,
        };
        if let Some(events) = &self.events {
            events.emit(
                "plugin-conversation-draft-insert",
                json!({
                    "pluginId": plugin_id,
                    "conversationId": conversation_id,
                    "token": request.token,
                }),
            );
        }
        Ok(PluginConversationDraftReceipt {
            conversation_id,
            inserted: true,
        })
    }
}

fn summary_from(summary: &DbConversationSummary) -> PluginConversationSummary {
    PluginConversationSummary {
        id: summary.id.to_string(),
        workspace_id: summary.workspace_id.to_string(),
        agent_id: summary.agent_id.as_ref().map(|id| id.as_str().to_owned()),
        title: summary.title.clone(),
        status: summary.status.to_string(),
    }
}

fn view_from(
    summary: DbConversationSummary,
    output: ConversationOutputView,
) -> PluginConversationView {
    PluginConversationView {
        summary: summary_from(&summary),
        sequence: output
            .turn
            .as_ref()
            .map(|turn| turn.last_sequence)
            .unwrap_or(0),
        turn: output.turn.map(|turn| PluginConversationTurn {
            turn_id: turn.turn_id.to_string(),
            status: turn.status,
            last_sequence: turn.last_sequence,
        }),
        assistant_text: output.assistant_text,
        inputs: None,
    }
}

fn ensure_git_repo(dir: &Path) -> Result<(), PluginConversationError> {
    std::fs::create_dir_all(dir).map_err(store_failed)?;
    if dir.join(".git").exists() {
        return Ok(());
    }
    let status = utils::process::new_hidden_std_command("git", ["init"])
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(store_failed)?;
    if !status.success() {
        return Err(PluginConversationError::new(
            PluginConversationErrorCode::Failed,
            "git init failed for the plugin scratch workspace",
        ));
    }
    Ok(())
}

fn parse_uuid(value: &str, field: &str) -> Result<Uuid, PluginConversationError> {
    Uuid::parse_str(value.trim()).map_err(|_| {
        PluginConversationError::new(
            PluginConversationErrorCode::Invalid,
            format!("{field} is not a UUID"),
        )
    })
}

fn json_failed(error: serde_json::Error) -> PluginConversationError {
    PluginConversationError::new(PluginConversationErrorCode::Failed, error.to_string())
}

fn store_failed(error: impl std::fmt::Display) -> PluginConversationError {
    PluginConversationError::new(PluginConversationErrorCode::Failed, error.to_string())
}

fn map_application(error: ApplicationError) -> PluginConversationError {
    let envelope = error.envelope();
    let code = match envelope.code {
        ErrorCode::NotFound => PluginConversationErrorCode::NotFound,
        ErrorCode::Forbidden | ErrorCode::Unauthorized => PluginConversationErrorCode::ScopeDenied,
        ErrorCode::BadRequest | ErrorCode::Conflict => PluginConversationErrorCode::Invalid,
        ErrorCode::CapabilityUnavailable => PluginConversationErrorCode::Unavailable,
        ErrorCode::Internal => PluginConversationErrorCode::Failed,
        _ => PluginConversationErrorCode::Failed,
    };
    PluginConversationError::new(code, envelope.message.clone())
}
