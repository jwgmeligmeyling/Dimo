use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
};

use agents::conversation::{
    ConversationEvent, ConversationEventEnvelope, ConversationFileChange,
    ConversationFileChangeSummary,
};
use db::models::{
    conversation::ConversationRecord,
    conversation_event::AppendConversationEvent,
    conversation_turn::{ConversationTurnRecord, CreateConversationTurn},
    session_checkpoint::SessionCheckpoint,
    workspace::Workspace,
    workspace_repo::WorkspaceRepo,
};
use deployment::Deployment;
use git::{Commit, DiffTarget};
use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

use super::{
    BeforeTurnContext, CommittedTurnLaunch, ConversationSessionService, ConversationStartTurnInput,
    collect_registered_async_before_turn_contributions,
    collect_registered_before_turn_contributions, ensure_conversation_has_no_in_flight_turn,
    is_in_flight_turn_status, start::agent_blocks_with_display_text,
};
use crate::{
    ConversationEventAppender, ConversationServiceError,
    projection::{BatchConversationEvent, CheckpointMetadataUpdate},
};

impl ConversationSessionService {
    /// Idle-check, claim consumption, and Turn commit. Caller must hold the
    /// conversation turn lock. Do not call `turn_lock.lock()` here: dispatch
    /// already holds it, and tokio Mutex is not reentrant.
    pub(super) async fn commit_new_turn(
        &self,
        input: ConversationStartTurnInput,
        origin: &str,
    ) -> Result<CommittedTurnLaunch, ConversationServiceError> {
        let display_text = input
            .display_text
            .as_deref()
            .unwrap_or(&input.text)
            .to_string();
        if display_text.trim().is_empty() && input.images.is_empty() {
            return Err(ConversationServiceError::BadRequest(
                "Prompt must include text or an image".to_string(),
            ));
        }
        if input.text.trim().is_empty() && input.images.is_empty() {
            return Err(ConversationServiceError::BadRequest(
                "Agent prompt must include text or an image".to_string(),
            ));
        }
        self.interrupt_orphaned_turn(input.conversation_id).await?;

        let preparation_lock = crate::continuation::preparation_lock(input.conversation_id);
        let pool = &self.ctx.deployment.db().pool;
        let session_workspace_id =
            db::models::session::Session::find_by_id(pool, input.conversation_id)
                .await?
                .map(|session| session.workspace_id);
        if session_workspace_id.is_some_and(|ws_id| ws_id != input.workspace_id)
            && Workspace::find_by_id(pool, input.workspace_id)
                .await?
                .is_none()
        {
            return Err(ConversationServiceError::NotFound(format!(
                "Workspace {} not found",
                input.workspace_id
            )));
        }
        let effective_workspace_id = session_workspace_id.unwrap_or(input.workspace_id);
        let execution_workspace_id = crate::isolated_workspace::execution_workspace_id(
            &self.ctx,
            input.conversation_id,
            effective_workspace_id,
        )
        .await
        .map_err(|error| ConversationServiceError::Internal(error.message))?;
        let workspace = match Workspace::find_by_id(pool, execution_workspace_id).await? {
            Some(workspace) => workspace,
            None if execution_workspace_id != effective_workspace_id => {
                Workspace::find_by_id(pool, effective_workspace_id)
                    .await?
                    .ok_or_else(|| {
                        ConversationServiceError::NotFound(format!(
                            "Workspace {} not found",
                            effective_workspace_id
                        ))
                    })?
            }
            None => {
                return Err(ConversationServiceError::NotFound(format!(
                    "Workspace {} not found",
                    effective_workspace_id
                )));
            }
        };
        let mut workspace_ids = vec![effective_workspace_id, workspace.id];
        workspace_ids.sort_unstable();
        workspace_ids.dedup();
        let mut _workspace_permits = Vec::new();
        for id in workspace_ids {
            _workspace_permits.push(
                services::services::workspace_lifecycle::workspace_operation(id)
                    .read_owned()
                    .await,
            );
            if Workspace::find_by_id(pool, id).await?.is_none() {
                return Err(ConversationServiceError::NotFound(format!(
                    "Workspace {id} not found"
                )));
            }
        }
        let display_assets = input
            .images
            .iter()
            .map(|uri| agents::AgentContentBlock::Image {
                data: String::new(),
                uri: Some(uri.clone()),
                mime_type: crate::host::mime_type_for_agent_asset(std::path::Path::new(uri)).into(),
            })
            .chain(
                input
                    .file_refs
                    .iter()
                    .map(|file| agents::AgentContentBlock::Resource {
                        uri: file.path.clone(),
                        title: None,
                    }),
            )
            .collect::<Vec<_>>();
        let conversation_blocks = super::start::conversation_input_blocks_with_display_text(
            &display_assets,
            &display_text,
            input.collaboration_origin.as_ref(),
        );
        let is_internal_event =
            input.visibility == agents::ConversationInputVisibility::InternalEvent;
        let conversation = self
            .ensure_conversation(pool, &input, if is_internal_event { "" } else { &display_text })
            .await?;
        ensure_conversation_has_no_in_flight_turn(pool, &conversation).await?;
        let turn_id = Uuid::new_v4();
        let conversation_blocks_json = serde_json::to_string(&conversation_blocks)
            .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
        let created_event = ConversationEvent::UserTurnCreated {
            blocks: conversation_blocks,
            workflow_refs: input.workflow_refs.clone(),
            visibility: input.visibility,
            internal_event_kind: input.internal_event_kind.clone(),
        };
        let turn_text_preview = if is_internal_event {
            None
        } else {
            Some(display_text.as_str())
        };

        let (turn, created) = if let Some(claim) = input.queued_input_claim {
            // The durable input is the acceptance boundary. Its claim, the Turn row,
            // active-turn pointer, and both causal events therefore commit together.
            // Agent I/O begins only after this transaction has committed and published.
            let dispatched_event = ConversationEvent::ConversationInput {
                event: agents::ConversationInputEvent::Dispatched {
                    input_id: claim.input_id,
                    claim_token: claim.claim_token,
                    turn_id,
                },
            };
            let dispatched_json = serde_json::to_string(&dispatched_event)
                .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
            let created_json = serde_json::to_string(&created_event)
                .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
            let dispatched_key = format!("conversation-input:{}:dispatched", claim.input_id);
            let created_key = format!("turn:{turn_id}:created");
            let dispatched_id = Uuid::new_v4();
            let created_id = Uuid::new_v4();
            let mut tx = db::begin_immediate_tx(pool).await?;
            let transaction = async {
                let active_status: Option<String> = sqlx::query_scalar(
                    r#"SELECT status
                       FROM conversation_turns
                       WHERE id = (
                           SELECT active_turn_id FROM sessions WHERE id = ?
                       )"#,
                )
                .bind(input.conversation_id)
                .fetch_optional(&mut *tx)
                .await?;
                if active_status
                    .as_deref()
                    .is_some_and(is_in_flight_turn_status)
                {
                    return Err(ConversationServiceError::Conflict(
                        "Conversation already has an active turn".to_string(),
                    ));
                }

                if !is_internal_event {
                    ConversationRecord::capture_initial_prompt_on_connection(
                        &mut tx,
                        input.conversation_id,
                        &display_text,
                    )
                    .await?;
                }
                let turn = ConversationTurnRecord::create_pending_on_connection(
                    &mut tx,
                    turn_id,
                    CreateConversationTurn {
                        conversation_id: input.conversation_id,
                        prompt_id: None,
                        text_preview: turn_text_preview,
                        input_blocks_json: &conversation_blocks_json,
                    },
                )
                .await?;
                if origin != crate::commit_reminder::USER_ORIGIN {
                    ConversationTurnRecord::set_origin_on_connection(&mut tx, turn.id, origin)
                        .await?;
                }
                ConversationRecord::update_active_turn_on_connection(
                    &mut tx,
                    input.conversation_id,
                    Some(turn.id),
                )
                .await?;
                let dispatched = ConversationEventAppender::append_and_apply(
                    &mut tx,
                    AppendConversationEvent {
                        id: dispatched_id,
                        conversation_id: input.conversation_id,
                        turn_id: Some(turn.id),
                        binding_id: None,
                        connection_id: None,
                        prompt_id: None,
                        source: "system",
                        event_kind: "conversation_input",
                        normalized_json: &dispatched_json,
                        raw_json: None,
                        idempotency_key: Some(&dispatched_key),
                    },
                )
                .await?;
                let created = ConversationEventAppender::append_and_apply(
                    &mut tx,
                    AppendConversationEvent {
                        id: created_id,
                        conversation_id: input.conversation_id,
                        turn_id: Some(turn.id),
                        binding_id: None,
                        connection_id: None,
                        prompt_id: None,
                        source: "user",
                        event_kind: "user_turn_created",
                        normalized_json: &created_json,
                        raw_json: None,
                        idempotency_key: Some(&created_key),
                    },
                )
                .await?;
                Ok::<_, ConversationServiceError>((turn, dispatched, created))
            }
            .await;
            let (turn, dispatched, created) = match transaction {
                Ok(committed) => {
                    tx.commit().await?;
                    committed
                }
                Err(error) => {
                    let _ = tx.rollback().await;
                    return Err(error);
                }
            };
            self.ctx.event_publisher.publish(&dispatched).await;
            self.ctx.event_publisher.publish(&created).await;
            (turn, created)
        } else {
            if !is_internal_event {
                ConversationRecord::capture_initial_prompt(
                    pool,
                    input.conversation_id,
                    &display_text,
                )
                .await?;
            }
            let turn = ConversationTurnRecord::create_pending(
                pool,
                turn_id,
                CreateConversationTurn {
                    conversation_id: input.conversation_id,
                    prompt_id: None,
                    text_preview: turn_text_preview,
                    input_blocks_json: &conversation_blocks_json,
                },
            )
            .await?;
            crate::workbench_status::reconcile(pool, input.conversation_id).await?;
            if origin != crate::commit_reminder::USER_ORIGIN {
                ConversationTurnRecord::set_origin(pool, turn.id, origin).await?;
            }
            ConversationRecord::update_active_turn(pool, input.conversation_id, Some(turn.id))
                .await?;
            let created = self
                .append_event(
                    input.conversation_id,
                    Some(turn.id),
                    "user",
                    created_event,
                    Some(format!("turn:{}:created", turn.id)),
                )
                .await?;
            (turn, created)
        };

        self.update_runtime_state(input.conversation_id, |state| {
            state.conversation_id = Some(input.conversation_id);
            state.active_turn_id = Some(turn.id);
            state.pending_user_message = if is_internal_event {
                None
            } else {
                Some(display_text.clone())
            };
            state.turn_in_flight = true;
            state.event_sequence = created.sequence;
        })
        .await;
        Ok(CommittedTurnLaunch {
            input,
            origin: origin.to_string(),
            preparation_lock,
            turn_id: turn.id,
            created_sequence: created.sequence,
        })
    }
    pub(super) async fn prepare_turn_prompt(
        &self,
        input: &ConversationStartTurnInput,
        origin: &str,
    ) -> Result<super::PreparedTurnPrompt, ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let display_text = input
            .display_text
            .as_deref()
            .unwrap_or(&input.text)
            .to_string();
        let effective_workspace_id =
            db::models::session::Session::find_by_id(pool, input.conversation_id)
                .await?
                .map(|session| session.workspace_id)
                .unwrap_or(input.workspace_id);
        let execution_workspace_id = crate::isolated_workspace::execution_workspace_id(
            &self.ctx,
            input.conversation_id,
            effective_workspace_id,
        )
        .await
        .map_err(|error| ConversationServiceError::Internal(error.message))?;
        let workspace = match Workspace::find_by_id(pool, execution_workspace_id).await? {
            Some(workspace) => workspace,
            None if execution_workspace_id != effective_workspace_id => {
                Workspace::find_by_id(pool, effective_workspace_id)
                    .await?
                    .ok_or_else(|| {
                        ConversationServiceError::NotFound(format!(
                            "Workspace {} not found",
                            effective_workspace_id
                        ))
                    })?
            }
            None => {
                return Err(ConversationServiceError::NotFound(format!(
                    "Workspace {} not found",
                    effective_workspace_id
                )));
            }
        };
        let container_ref = self
            .ctx
            .deployment
            .container()
            .ensure_container_exists(&workspace)
            .await?;
        let members =
            WorkspaceRepo::find_repos_with_target_branch_for_workspace(pool, workspace.id).await?;
        let working_dir = self
            .ctx
            .host
            .resolve_working_dir(&workspace, &container_ref, &members)
            .unwrap_or_else(|| container_ref.clone());
        let (additional_directories, linked_prompt_entries) = self
            .resolve_session_linked_directories(
                Some(&workspace),
                Some(&container_ref),
                &members,
                &working_dir,
                input.conversation_id,
            )
            .await;
        let working_dir_is_git =
            services::services::project_link::is_git_directory(std::path::Path::new(&working_dir));
        let (linked_projects_context, linked_projects_fingerprint) =
            if linked_prompt_entries.is_empty() {
                (None, None)
            } else {
                let fingerprint = crate::linked_directories::linked_projects_fingerprint(
                    &input.agent_id,
                    &working_dir,
                    working_dir_is_git,
                    &linked_prompt_entries,
                );
                let context = crate::linked_directories::format_linked_projects_context(
                    &working_dir,
                    working_dir_is_git,
                    &linked_prompt_entries,
                );
                (context, Some(fingerprint))
            };
        let smart_reminder = crate::commit_reminder::pending_smart_reminder_prompt(
            &self.ctx,
            input.conversation_id,
            workspace.clone(),
            origin,
        )
        .await?;
        let prompt_text = if input.collaboration_origin.is_some() {
            input.text.clone()
        } else {
            let locale = utils::ui_locale::UiLocale::current();
            let persona = crate::collaboration::persona_prompt_text_for_turn(
                locale,
                pool,
                input.conversation_id,
                Some(&display_text),
            )
            .await
            .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
            match persona.as_deref() {
                Some(persona) => {
                    crate::collaboration::prefix_persona_prompt(locale, persona, &input.text)
                }
                None => input.text.clone(),
            }
        };
        let mut agent_text = match smart_reminder.as_deref() {
            Some(reminder) if !prompt_text.trim().is_empty() => {
                format!("{prompt_text}\n\n{reminder}")
            }
            Some(reminder) => reminder.to_string(),
            None => prompt_text,
        };

        let before_turn_ctx = BeforeTurnContext {
            conversation_id: input.conversation_id,
            workspace_id: workspace.id,
            agent_id: input.agent_id.clone(),
            text: input.text.clone(),
            display_text: display_text.clone(),
            origin: origin.to_string(),
        };
        let mut internal_contributions = input.internal_prompt_contributions.clone();
        internal_contributions.extend(self.ctx.host.before_turn(&before_turn_ctx).await?);
        internal_contributions.extend(collect_registered_before_turn_contributions(
            &before_turn_ctx,
        ));
        internal_contributions
            .extend(collect_registered_async_before_turn_contributions(&before_turn_ctx).await);
        match agents::format_internal_prompt_contributions(&internal_contributions) {
            Ok(Some(plugin_context_block)) => {
                if agent_text.trim().is_empty() {
                    agent_text = plugin_context_block;
                } else {
                    agent_text = format!("{agent_text}\n\n{plugin_context_block}");
                }
            }
            Ok(None) => {}
            Err(total_bytes) => {
                return Err(ConversationServiceError::BadRequest(format!(
                    "internalPromptContributions size ({total_bytes} bytes) exceeds maximum allowed {} bytes (16 KiB)",
                    agents::MAX_INTERNAL_PROMPT_CONTRIBUTIONS_BYTES
                )));
            }
        }

        self.ctx
            .deployment
            .image()
            .stage_vibe_images_to_dir(
                std::path::Path::new(&working_dir),
                &input.images,
                Some(workspace.task_id),
            )
            .await
            .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;

        let agent_blocks = self
            .ctx
            .host
            .build_prompt_blocks_with_additional_directories(
                &working_dir,
                &additional_directories,
                agent_text,
                &input.images,
                &input.file_refs,
            )
            .await?;
        let display_blocks = agent_blocks_with_display_text(&agent_blocks, &display_text);
        {
            let _workspace_permit =
                services::services::workspace_lifecycle::workspace_operation(workspace.id)
                    .read_owned()
                    .await;
            let current = Workspace::find_by_id(pool, workspace.id)
                .await?
                .ok_or_else(|| {
                    ConversationServiceError::NotFound(format!(
                        "Workspace {} not found",
                        workspace.id
                    ))
                })?;
            if current.container_ref.is_none() || !std::path::Path::new(&container_ref).exists() {
                return Err(ConversationServiceError::Conflict(
                    "Workspace was cleaned up during turn preparation; retry the message".into(),
                ));
            }
        }
        Ok(super::PreparedTurnPrompt {
            working_dir,
            additional_directories,
            agent_blocks,
            display_blocks,
            smart_reminder,
            linked_projects_context,
            linked_projects_fingerprint,
        })
    }
}

#[derive(Debug, sqlx::FromRow)]
struct ConversationCheckpointRow {
    id: Uuid,
    ordinal: i64,
    before_snapshot_json: Option<String>,
}

struct CollectedCheckpointFileChanges {
    files: Vec<ConversationFileChange>,
    after_repos: Vec<serde_json::Value>,
}

async fn collect_checkpoint_file_changes<D: Deployment + ?Sized>(
    deployment: &D,
    conversation_id: Uuid,
    checkpoint: &ConversationCheckpointRow,
) -> Result<CollectedCheckpointFileChanges, ConversationServiceError> {
    let pool = deployment.db().reader().as_pool();
    let conversation = ConversationRecord::find_by_id(pool, conversation_id)
        .await?
        .ok_or_else(|| {
            ConversationServiceError::NotFound(format!("Conversation {conversation_id} not found"))
        })?;
    let mut workspace = Workspace::find_by_id(pool, conversation.workspace_id)
        .await?
        .ok_or_else(|| {
            ConversationServiceError::NotFound(format!(
                "Workspace {} not found",
                conversation.workspace_id
            ))
        })?;
    let container_ref = deployment
        .container()
        .ensure_container_exists(&workspace)
        .await?;
    workspace.container_ref = Some(container_ref.clone());
    let members =
        WorkspaceRepo::find_repos_with_target_branch_for_workspace(pool, workspace.id).await?;
    let checkpoints =
        SessionCheckpoint::find_by_ordinal(pool, conversation_id, checkpoint.ordinal).await?;

    let mut files = Vec::new();
    let mut after_repos = Vec::new();
    for checkpoint_repo in checkpoints {
        let Some(member) = members
            .iter()
            .find(|member| member.repo.id == checkpoint_repo.repo_id)
        else {
            continue;
        };
        let repo = &member.repo;
        let repo_path = workspace
            .repo_path_for_workspace_repo(member)
            .unwrap_or_else(|| PathBuf::from(&container_ref));
        let after_head = deployment.container().git().get_head_info(&repo_path).ok();
        after_repos.push(serde_json::json!({
            "repoId": repo.id,
            "repoName": repo.name,
            "beforeHeadCommit": checkpoint_repo.before_head_commit,
            "afterHeadCommit": after_head.as_ref().map(|head| head.oid.clone()),
        }));

        let Ok(oid) = git2::Oid::from_str(&checkpoint_repo.before_head_commit) else {
            tracing::warn!(
                repo_id = %repo.id,
                before_head = %checkpoint_repo.before_head_commit,
                "failed to parse conversation checkpoint commit"
            );
            continue;
        };
        let base_commit = Commit::new(oid);
        let diffs = match deployment.container().git().get_tracked_diffs(
            DiffTarget::Worktree {
                worktree_path: &repo_path,
                base_commit: &base_commit,
            },
            None,
        ) {
            Ok(diffs) => diffs,
            Err(error) => {
                tracing::warn!(
                    repo_id = %repo.id,
                    path = %repo_path.display(),
                    %error,
                    "failed to compute conversation checkpoint diff"
                );
                continue;
            }
        };
        let repo_id = repo.id.to_string();
        let mut repo_files: Vec<ConversationFileChange> = if let Some(before_diffs) =
            checkpoint_before_diffs(checkpoint.before_snapshot_json.as_deref(), &repo_id)
        {
            checkpoint_turn_file_changes(&before_diffs, &diffs)
        } else if let Some(cp_oid) = resolve_checkpoint_repo_commit_oid(
            &repo_path,
            checkpoint.before_snapshot_json.as_deref(),
            &repo_id,
            checkpoint_repo.commit_oid.as_deref(),
            checkpoint_repo.git_ref_name.as_deref(),
        ) {
            let cp_commit = Commit::new(cp_oid);
            match deployment.container().git().get_tracked_diffs(
                DiffTarget::Worktree {
                    worktree_path: &repo_path,
                    base_commit: &cp_commit,
                },
                None,
            ) {
                Ok(ref_diffs) => {
                    let mut mapped: Vec<ConversationFileChange> = ref_diffs
                        .into_iter()
                        .filter_map(|diff| {
                            let mut change = diff_to_conversation_file_change(diff)?;
                            if change.old_path.as_deref() == Some(change.path.as_str()) {
                                change.old_path = None;
                            }
                            Some(change)
                        })
                        .collect();
                    mapped.sort_by(|a, b| a.path.cmp(&b.path));
                    mapped
                }
                Err(error) => {
                    tracing::warn!(
                        repo_id = %repo.id,
                        path = %repo_path.display(),
                        %error,
                        "failed to diff against git checkpoint ref; falling back to head diff"
                    );
                    diffs
                        .into_iter()
                        .filter_map(diff_to_conversation_file_change)
                        .collect()
                }
            }
        } else {
            let before_files =
                checkpoint_before_files(checkpoint.before_snapshot_json.as_deref(), &repo_id);
            let before_paths = before_files
                .iter()
                .flat_map(|file| std::iter::once(&file.path).chain(file.old_path.as_ref()))
                .collect::<std::collections::HashSet<_>>();
            diffs
                .into_iter()
                .filter_map(diff_to_conversation_file_change)
                .filter(|file| !before_paths.contains(&file.path))
                .collect()
        };
        for file in &mut repo_files {
            file.repo_id = Some(member.repo.id);
            file.repo_name = Some(member.repo.display_name.clone());
        }
        files.extend(repo_files);
    }

    Ok(CollectedCheckpointFileChanges { files, after_repos })
}

/// Compute the files that a reset to the checkpoint before `ordinal` would
/// currently change. This is read-only and uses the same checkpoint snapshot
/// comparison as the persisted per-turn file summary.
pub async fn preview_checkpoint_file_changes<D: Deployment + ?Sized>(
    deployment: &D,
    conversation_id: Uuid,
    ordinal: i64,
) -> Result<ConversationFileChangeSummary, ConversationServiceError> {
    let checkpoint = sqlx::query_as::<_, ConversationCheckpointRow>(
        r#"SELECT id, ordinal, before_snapshot_json
           FROM conversation_checkpoints
           WHERE conversation_id = ? AND ordinal = ?
           ORDER BY created_at DESC
           LIMIT 1"#,
    )
    .bind(conversation_id)
    .bind(ordinal)
    .fetch_optional(deployment.db().reader().as_pool())
    .await?
    .ok_or_else(|| {
        ConversationServiceError::NotFound(format!(
            "No checkpoint at ordinal {ordinal} for conversation {conversation_id}"
        ))
    })?;

    let collected =
        collect_checkpoint_file_changes(deployment, conversation_id, &checkpoint).await?;
    let summary = checkpoint_file_change_summary(&collected.files);
    Ok(ConversationFileChangeSummary {
        source: "checkpoint_preview".to_string(),
        files: collected.files,
        summary: Some(summary),
    })
}

/// Parsed view of `conversation_checkpoints.diff_summary_json`, falling back to
/// the `before_snapshot_json` column for rows written without an embedded `"before"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointDiffSummary {
    pub file_count: usize,
    pub summary: String,
    pub before: Option<String>,
}

/// Build `conversation_checkpoints.diff_summary_json` without re-embedding the
/// full `before_snapshot_json` blob (which already lives in its own column).
pub fn build_checkpoint_diff_summary_json(
    file_count: usize,
    summary: &str,
) -> Result<String, serde_json::Error> {
    serde_json::to_string(&serde_json::json!({
        "fileCount": file_count,
        "summary": summary,
    }))
}

/// Parse `conversation_checkpoints.diff_summary_json` with full backward and
/// forward compatibility: legacy rows embed `"before"` inside `diff_summary_json`,
/// while new rows omit it and read from the `before_snapshot_json` column.
pub fn read_checkpoint_diff_summary(
    diff_summary_json: &str,
    before_snapshot_json: Option<&str>,
) -> Option<CheckpointDiffSummary> {
    let parsed: serde_json::Value = serde_json::from_str(diff_summary_json).ok()?;
    let file_count = usize::try_from(parsed.get("fileCount")?.as_u64()?).ok()?;
    let summary = parsed.get("summary")?.as_str()?.to_string();
    let before = parsed
        .get("before")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .or_else(|| before_snapshot_json.map(str::to_string));
    Some(CheckpointDiffSummary {
        file_count,
        summary,
        before,
    })
}

/// Pre-computed git checkpoint diff result produced outside `BEGIN IMMEDIATE`.
#[derive(Debug, Clone)]
pub struct PreparedCheckpointFileChanges {
    pub metadata: CheckpointMetadataUpdate,
    pub event: Option<(ConversationEvent, BatchConversationEvent)>,
}

/// Read the checkpoint on `ReadPool` and compute all git worktree diffs outside any SQLite
/// write transaction so `BEGIN IMMEDIATE` never performs filesystem or `git2` I/O.
pub async fn prepare_checkpoint_file_changes<D: Deployment + ?Sized>(
    deployment: &D,
    conversation_id: Uuid,
    turn_id: Uuid,
) -> Result<Option<PreparedCheckpointFileChanges>, ConversationServiceError> {
    let reader = deployment.db().reader().as_pool();
    let Some(checkpoint) = sqlx::query_as::<_, ConversationCheckpointRow>(
        r#"SELECT id, ordinal, before_snapshot_json
           FROM conversation_checkpoints
           WHERE conversation_id = ? AND turn_id = ? AND finalized_at IS NULL
           ORDER BY created_at DESC
           LIMIT 1"#,
    )
    .bind(conversation_id)
    .bind(turn_id)
    .fetch_optional(reader)
    .await?
    else {
        return Ok(None);
    };

    let collected =
        collect_checkpoint_file_changes(deployment, conversation_id, &checkpoint).await?;
    let files = collected.files;
    let after_repos = collected.after_repos;

    let after_snapshot_json = serde_json::json!({
        "ordinal": checkpoint.ordinal,
        "repos": after_repos,
    })
    .to_string();
    let diff_summary = checkpoint_file_change_summary(&files);
    let diff_summary_json = build_checkpoint_diff_summary_json(files.len(), &diff_summary)?;

    let metadata = CheckpointMetadataUpdate {
        checkpoint_id: checkpoint.id,
        after_snapshot_json,
        diff_summary_json: diff_summary_json.clone(),
    };

    if files.is_empty() {
        return Ok(Some(PreparedCheckpointFileChanges {
            metadata,
            event: None,
        }));
    }

    let event = ConversationEvent::FileChangeSummaryUpdated {
        summary: ConversationFileChangeSummary {
            source: "checkpoint_diff".to_string(),
            files,
            summary: Some(diff_summary),
        },
    };
    let value = serde_json::to_value(&event)?;
    let event_kind = value["kind"].as_str().unwrap_or("unknown").to_string();
    let normalized_json = serde_json::to_string(&event)?;
    let idempotency_key = format!("checkpoint:{turn_id}:file_changes");
    let batch_event = BatchConversationEvent {
        id: Uuid::new_v4(),
        conversation_id,
        turn_id: Some(turn_id),
        binding_id: None,
        connection_id: None,
        prompt_id: None,
        source: "system".to_string(),
        event_kind,
        normalized_json,
        raw_json: Some(diff_summary_json),
        idempotency_key: Some(idempotency_key),
        checkpoint_update: Some(metadata.clone()),
    };

    Ok(Some(PreparedCheckpointFileChanges {
        metadata,
        event: Some((event, batch_event)),
    }))
}

pub async fn commit_checkpoint_metadata_on_connection(
    conn: &mut SqliteConnection,
    metadata: &CheckpointMetadataUpdate,
) -> Result<(), sqlx::Error> {
    crate::projection::applier_checkpoint_update(conn, metadata).await
}

pub async fn finalize_checkpoint_file_changes<D: Deployment + ?Sized>(
    deployment: &D,
    conversation_id: Uuid,
    turn_id: Uuid,
) -> Result<Option<ConversationEventEnvelope>, ConversationServiceError> {
    let Some(prepared) =
        prepare_checkpoint_file_changes(deployment, conversation_id, turn_id).await?
    else {
        return Ok(None);
    };
    let writer = deployment.db().writer().as_pool();
    match prepared.event {
        None => {
            let mut conn = writer.acquire().await?;
            commit_checkpoint_metadata_on_connection(&mut conn, &prepared.metadata).await?;
            Ok(None)
        }
        Some((event, batch_event)) => {
            let mut out = ConversationEventAppender::append_batch(writer, &[batch_event]).await?;
            if let Some((_, error)) = out.failed.pop() {
                return Err(error.into());
            }
            let record = out.committed.pop().map(|c| c.record).ok_or_else(|| {
                ConversationServiceError::Internal(
                    "checkpoint append_batch produced no committed event".into(),
                )
            })?;
            Ok(Some(ConversationEventEnvelope {
                id: record.id,
                conversation_id: record.conversation_id,
                turn_id: record.turn_id,
                sequence: record.sequence,
                source: record.source,
                event,
                created_at: record.created_at,
            }))
        }
    }
}

pub(super) async fn record_conversation_checkpoint(
    deployment: &dyn Deployment,
    pool: &SqlitePool,
    conversation_id: Uuid,
    turn_id: Uuid,
    ordinal: i64,
) -> Result<(), ConversationServiceError> {
    let checkpoints = SessionCheckpoint::find_by_ordinal(pool, conversation_id, ordinal).await?;
    let conversation = ConversationRecord::find_by_id(pool, conversation_id)
        .await?
        .ok_or_else(|| {
            ConversationServiceError::NotFound(format!("Conversation {conversation_id} not found"))
        })?;
    let mut workspace = Workspace::find_by_id(pool, conversation.workspace_id)
        .await?
        .ok_or_else(|| {
            ConversationServiceError::NotFound(format!(
                "Workspace {} not found",
                conversation.workspace_id
            ))
        })?;
    let members =
        WorkspaceRepo::find_repos_with_target_branch_for_workspace(pool, workspace.id).await?;
    let container_ref = deployment
        .container()
        .ensure_container_exists(&workspace)
        .await?;
    workspace.container_ref = Some(container_ref.clone());
    let checkpoint_ref = agents::checkpoint_ref::CheckpointRef::new();
    let turn_ref_name =
        agents::checkpoint_ref::CheckpointRef::turn_ref_name(conversation_id, turn_id);
    let mut repo_entries = Vec::with_capacity(checkpoints.len());
    for checkpoint in &checkpoints {
        let repo_path = members
            .iter()
            .find(|member| member.repo.id == checkpoint.repo_id)
            .and_then(|member| workspace.repo_path_for_workspace_repo(member))
            .unwrap_or_else(|| PathBuf::from(&container_ref));

        let (git_ref, commit_oid, tree_oid, capture_status) = if let Some(existing_oid) =
            checkpoint
                .commit_oid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            match checkpoint_ref
                .alias_ref(&repo_path, &turn_ref_name, existing_oid)
                .await
            {
                Ok(tree_oid) => (
                    Some(turn_ref_name.clone()),
                    Some(existing_oid.to_string()),
                    Some(tree_oid),
                    "captured",
                ),
                Err(_) => (
                    checkpoint.git_ref_name.clone(),
                    Some(existing_oid.to_string()),
                    None,
                    "captured",
                ),
            }
        } else {
            let outcome = checkpoint_ref
                .capture_turn_outcome(&repo_path, conversation_id, ordinal as i32, turn_id)
                .await;
            let status = outcome.status_label();
            let tree_oid = outcome.tree_oid().map(str::to_string);
            match outcome.handle() {
                Some(handle) => (
                    Some(handle.ref_name.clone()),
                    Some(handle.commit_oid.clone()),
                    tree_oid,
                    status,
                ),
                None => (None, None, None, status),
            }
        };

        let mut entry = serde_json::json!({
            "repoId": checkpoint.repo_id,
            "beforeHeadCommit": checkpoint.before_head_commit,
            "captureStatus": capture_status,
        });
        if let Some(obj) = entry.as_object_mut() {
            if let Some(git_ref) = git_ref {
                obj.insert("gitRef".to_string(), serde_json::Value::String(git_ref));
            }
            if let Some(commit_oid) = commit_oid {
                obj.insert(
                    "commitOid".to_string(),
                    serde_json::Value::String(commit_oid),
                );
            }
            if let Some(tree_oid) = tree_oid {
                obj.insert("treeOid".to_string(), serde_json::Value::String(tree_oid));
            }
        }
        repo_entries.push(entry);
    }

    let before_snapshot_json = serde_json::json!({
        "version": 3,
        "ordinal": ordinal,
        "repos": repo_entries,
    })
    .to_string();
    sqlx::query(
        r#"INSERT INTO conversation_checkpoints (
               id, conversation_id, turn_id, ordinal, before_snapshot_json
           )
           VALUES (?, ?, ?, ?, ?)
           ON CONFLICT(conversation_id, ordinal) DO UPDATE SET
               turn_id = excluded.turn_id,
               before_snapshot_json = excluded.before_snapshot_json"#,
    )
    .bind(Uuid::new_v4())
    .bind(conversation_id)
    .bind(turn_id)
    .bind(ordinal)
    .bind(before_snapshot_json)
    .execute(pool)
    .await?;
    Ok(())
}

pub(super) fn checkpoint_before_files(
    before_snapshot_json: Option<&str>,
    repo_id: &str,
) -> Vec<ConversationFileChange> {
    let Some(snapshot) =
        before_snapshot_json.and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
    else {
        return Vec::new();
    };
    snapshot["repos"]
        .as_array()
        .and_then(|repos| {
            repos
                .iter()
                .find(|repo| repo["repoId"].as_str() == Some(repo_id))
        })
        .and_then(|repo| serde_json::from_value(repo["files"].clone()).ok())
        .unwrap_or_default()
}

/// Reads the v2 checkpoint payload. Unlike the legacy file summary, a full diff
/// snapshot preserves the worktree contents at the beginning of a turn, which
/// lets us compare the two endpoints instead of comparing both to the branch
/// head.
pub(super) fn checkpoint_before_diffs(
    before_snapshot_json: Option<&str>,
    repo_id: &str,
) -> Option<Vec<utils::diff::Diff>> {
    let snapshot: serde_json::Value =
        before_snapshot_json.and_then(|json| serde_json::from_str(json).ok())?;
    let repo = snapshot["repos"]
        .as_array()?
        .iter()
        .find(|repo| repo["repoId"].as_str() == Some(repo_id))?;
    let files = repo.get("files")?;
    if !files.is_array() {
        return None;
    }
    serde_json::from_value(files.clone()).ok()
}

/// Resolves the Git checkpoint commit OID for v3 compact ref snapshots (falling back
/// to `session_checkpoints.commit_oid` / `git_ref_name` when present).
pub(crate) fn resolve_checkpoint_repo_commit_oid(
    repo_path: &std::path::Path,
    before_snapshot_json: Option<&str>,
    repo_id: &str,
    session_commit_oid: Option<&str>,
    session_git_ref: Option<&str>,
) -> Option<git2::Oid> {
    let parsed_repo = before_snapshot_json
        .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
        .and_then(|snapshot| {
            snapshot["repos"]
                .as_array()?
                .iter()
                .find(|repo| repo["repoId"].as_str() == Some(repo_id))
                .cloned()
        });

    let repo_git_ref = parsed_repo
        .as_ref()
        .and_then(|r| r.get("gitRef").and_then(serde_json::Value::as_str))
        .filter(|s| !s.trim().is_empty())
        .or_else(|| session_git_ref.filter(|s| !s.trim().is_empty()));

    let repo_commit_oid = parsed_repo
        .as_ref()
        .and_then(|r| r.get("commitOid").and_then(serde_json::Value::as_str))
        .filter(|s| !s.trim().is_empty())
        .or_else(|| session_commit_oid.filter(|s| !s.trim().is_empty()));

    let git_repo = git2::Repository::open(repo_path).ok()?;
    if let Some(ref_name) = repo_git_ref
        && let Ok(reference) = git_repo.find_reference(ref_name)
        && let Ok(commit) = reference.peel_to_commit()
    {
        return Some(commit.id());
    }
    if let Some(oid_str) = repo_commit_oid
        && let Ok(oid) = git2::Oid::from_str(oid_str.trim())
        && git_repo.find_commit(oid).is_ok()
    {
        return Some(oid);
    }
    None
}

pub(super) fn checkpoint_turn_file_changes(
    before_diffs: &[utils::diff::Diff],
    after_diffs: &[utils::diff::Diff],
) -> Vec<ConversationFileChange> {
    let before_by_path = checkpoint_diffs_by_path(before_diffs);
    let after_by_path = checkpoint_diffs_by_path(after_diffs);
    let renamed_from_after = after_diffs
        .iter()
        .filter_map(|diff| {
            diff.old_path
                .as_ref()
                .filter(|old_path| diff.new_path.as_ref() != Some(*old_path))
                .cloned()
        })
        .collect::<BTreeSet<_>>();
    let paths = before_by_path
        .keys()
        .filter(|path| !renamed_from_after.contains(*path))
        .chain(after_by_path.keys())
        .cloned()
        .collect::<BTreeSet<_>>();

    paths
        .into_iter()
        .filter_map(|path| {
            let after = after_by_path.get(&path).copied();
            let before = before_by_path.get(&path).copied().or_else(|| {
                after.and_then(|diff| {
                    diff.old_path
                        .as_ref()
                        .and_then(|old_path| before_by_path.get(old_path).copied())
                })
            });
            checkpoint_turn_file_change(&path, before, after)
        })
        .collect()
}

fn checkpoint_diffs_by_path(diffs: &[utils::diff::Diff]) -> HashMap<String, &utils::diff::Diff> {
    diffs
        .iter()
        .filter_map(|diff| {
            let path = git::GitService::diff_path(diff);
            (!path.trim().is_empty()).then_some((path, diff))
        })
        .collect()
}

fn checkpoint_turn_file_change(
    path: &str,
    before: Option<&utils::diff::Diff>,
    after: Option<&utils::diff::Diff>,
) -> Option<ConversationFileChange> {
    let before_exists = before
        .map(|diff| diff.new_path.is_some())
        .unwrap_or_else(|| after.is_some_and(|diff| diff.old_path.is_some()));
    let after_exists = after
        .map(|diff| diff.new_path.is_some())
        .unwrap_or_else(|| before.is_some_and(|diff| diff.old_path.is_some()));
    let before_content = before
        .and_then(|diff| diff.new_content.as_deref())
        .or_else(|| after.and_then(|diff| diff.old_content.as_deref()));
    let after_content = after
        .and_then(|diff| diff.new_content.as_deref())
        .or_else(|| before.and_then(|diff| diff.old_content.as_deref()));

    let (change_kind, additions, deletions) = match (before_exists, after_exists) {
        (false, false) => return None,
        (false, true) => (
            "added",
            after_content.map(|content| content.lines().count() as i64),
            Some(0),
        ),
        (true, false) => (
            "deleted",
            Some(0),
            before_content.map(|content| content.lines().count() as i64),
        ),
        (true, true) => match (before_content, after_content) {
            (Some(before_content), Some(after_content)) if before_content == after_content => {
                return None;
            }
            (Some(before_content), Some(after_content)) => {
                let (additions, deletions) =
                    utils::diff::compute_line_change_counts(before_content, after_content);
                let change_kind = after
                    .map(|diff| diff_change_kind(&diff.change))
                    .unwrap_or("modified");
                (change_kind, Some(additions as i64), Some(deletions as i64))
            }
            _ if before.is_none() || after.is_none() => (
                after
                    .map(|diff| diff_change_kind(&diff.change))
                    .unwrap_or("modified"),
                None,
                None,
            ),
            _ => return None,
        },
    };

    Some(ConversationFileChange {
        path: path.to_string(),
        change_kind: change_kind.to_string(),
        additions,
        deletions,
        old_path: after
            .and_then(|diff| diff.old_path.clone())
            .filter(|old_path| old_path != path),
        repo_id: None,
        repo_name: None,
    })
}

pub(super) fn diff_to_conversation_file_change(
    diff: utils::diff::Diff,
) -> Option<ConversationFileChange> {
    let path = git::GitService::diff_path(&diff);
    if path.trim().is_empty() {
        return None;
    }
    Some(ConversationFileChange {
        path,
        change_kind: diff_change_kind(&diff.change).to_string(),
        additions: diff.additions.map(|value| value as i64),
        deletions: diff.deletions.map(|value| value as i64),
        old_path: diff.old_path,
        repo_id: None,
        repo_name: None,
    })
}

fn diff_change_kind(change: &utils::diff::DiffChangeKind) -> &'static str {
    match change {
        utils::diff::DiffChangeKind::Added => "added",
        utils::diff::DiffChangeKind::Deleted => "deleted",
        utils::diff::DiffChangeKind::Renamed => "renamed",
        utils::diff::DiffChangeKind::Modified
        | utils::diff::DiffChangeKind::Copied
        | utils::diff::DiffChangeKind::PermissionChange => "modified",
    }
}

pub(super) fn checkpoint_file_change_summary(files: &[ConversationFileChange]) -> String {
    let added = files
        .iter()
        .filter(|file| file.change_kind == "added")
        .count();
    let modified = files
        .iter()
        .filter(|file| file.change_kind == "modified")
        .count();
    let deleted = files
        .iter()
        .filter(|file| file.change_kind == "deleted")
        .count();
    let renamed = files
        .iter()
        .filter(|file| file.change_kind == "renamed")
        .count();
    format!(
        "{} file(s) changed: {} added, {} modified, {} deleted, {} renamed",
        files.len(),
        added,
        modified,
        deleted,
        renamed
    )
}

#[cfg(test)]
mod workspace_lock_tests {
    use std::{collections::HashMap, sync::Arc, time::Duration};

    use db::models::{
        session::{CreateSession, Session},
        task::{CreateTask, Task},
        workspace::CreateWorkspace,
    };
    use local_deployment::LocalDeployment;
    use services::services::config::CommitReminderMode;
    use tokio::sync::Mutex;

    use super::*;
    use crate::{
        ConversationContext, ConversationRuntimeState, DefaultConversationHost,
        NoopConversationEventPublisher,
    };

    #[tokio::test]
    async fn smart_reminder_can_recheck_workspace_before_turn_commit() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        std::fs::create_dir_all(&source).unwrap();
        let deployment = Arc::new(
            LocalDeployment::new_at(&temp.path().join("data"))
                .await
                .unwrap(),
        );
        {
            let mut config = deployment.config().write().await;
            config.commit_reminder_enabled = true;
            config.commit_reminder_mode = CommitReminderMode::Smart;
        }
        let pool = &deployment.db().pool;
        let project_id = Uuid::new_v4();
        sqlx::query("INSERT INTO projects (id, name, root_path) VALUES (?, 'Reminder', ?)")
            .bind(project_id)
            .bind(source.to_string_lossy().as_ref())
            .execute(pool)
            .await
            .unwrap();
        let task = Task::create(
            pool,
            &CreateTask {
                project_id,
                title: "Reminder".into(),
                description: None,
                status: None,
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap();
        let workspace = Workspace::create(
            pool,
            &CreateWorkspace {
                project_id,
                parent_workspace_id: None,
                branch: "main".into(),
                container_ref: Some(source.to_string_lossy().into_owned()),
                use_worktree: false,
                agent_working_dir: None,
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .unwrap();
        let session = Session::create(
            pool,
            &CreateSession {
                executor: None,
                agent_id: None,
                provider_instance_id: None,
                task_id: Some(task.id),
                name: None,
                initial_prompt: None,
                status: None,
            },
            Uuid::new_v4(),
            workspace.id,
        )
        .await
        .unwrap();
        let (sink, _events) = agents::runtime_event_channel();
        let context = ConversationContext {
            deployment: deployment.clone(),
            agent_runtime: Arc::new(agents::AgentRuntime::new(sink)),
            turn_locks: Arc::new(Mutex::new(HashMap::new())),
            runtime_states: Arc::new(Mutex::new(HashMap::from([(
                session.id,
                ConversationRuntimeState {
                    commit_reminder_pending: true,
                    ..Default::default()
                },
            )]))),
            row_projectors: Arc::new(Mutex::new(HashMap::new())),
            input_edit_locks: Default::default(),
            host: Arc::new(DefaultConversationHost::default()),
            event_publisher: Arc::new(NoopConversationEventPublisher),
        };
        let service = ConversationSessionService::new(context);
        let committed = tokio::time::timeout(
            Duration::from_secs(5),
            service.commit_new_turn(
                ConversationStartTurnInput {
                    continuation_policy: None,
                    expected_binding_revision: None,
                    agent_id: agents::AgentId::parse("test-agent").unwrap(),
                    workspace_id: workspace.id,
                    conversation_id: session.id,
                    executor_profile_id: None,
                    text: "next message".into(),
                    display_text: None,
                    images: Vec::new(),
                    mode_override: None,
                    config_overrides: Vec::new(),
                    workflow_refs: Vec::new(),
                    file_refs: Vec::new(),
                    internal_prompt_contributions: Vec::new(),
                    queued_input_claim: None,
                    operation_id: None,
                    collaboration_origin: None,
                    provider_instance_id: None,
                    visibility: agents::ConversationInputVisibility::User,
                    internal_event_kind: None,
                },
                crate::commit_reminder::USER_ORIGIN,
            ),
        )
        .await
        .expect("commit_new_turn must not deadlock workspace lock")
        .unwrap();
        let _prepared = tokio::time::timeout(
            Duration::from_secs(5),
            service.prepare_turn_prompt(&committed.input, crate::commit_reminder::USER_ORIGIN),
        )
        .await
        .expect("smart reminder must not reenter a held workspace lock")
        .unwrap();
        assert!(
            ConversationTurnRecord::find_by_id(pool, committed.turn_id)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            services::services::workspace_lifecycle::workspace_operation(workspace.id)
                .try_write()
                .is_ok()
        );
    }

    #[test]
    fn checkpoint_diff_summary_omits_embedded_before_and_reads_legacy_and_new_identically() {
        let before_snapshot = r#"{"ordinal":1,"repos":[{"path":"repo","head":"abc123","patch":"huge diff"}]}"#;
        let summary_text = "2 files changed (+10, -4)";

        let new_diff_summary_json =
            build_checkpoint_diff_summary_json(2, summary_text).expect("serialize new summary");
        let parsed_new: serde_json::Value =
            serde_json::from_str(&new_diff_summary_json).expect("valid json");
        assert!(
            parsed_new.get("before").is_none(),
            "new diff_summary_json must not double-embed before_snapshot_json: {new_diff_summary_json}"
        );
        assert_eq!(parsed_new["fileCount"], 2);
        assert_eq!(parsed_new["summary"], summary_text);

        let legacy_diff_summary_json = serde_json::json!({
            "fileCount": 2,
            "summary": summary_text,
            "before": before_snapshot,
        })
        .to_string();

        let from_new = read_checkpoint_diff_summary(&new_diff_summary_json, Some(before_snapshot))
            .expect("read new row");
        let from_legacy_with_col =
            read_checkpoint_diff_summary(&legacy_diff_summary_json, Some(before_snapshot))
                .expect("read legacy row with column");
        let from_legacy_without_col =
            read_checkpoint_diff_summary(&legacy_diff_summary_json, None)
                .expect("read legacy row without column");

        assert_eq!(from_new, from_legacy_with_col);
        assert_eq!(from_new, from_legacy_without_col);
        assert_eq!(from_new.file_count, 2);
        assert_eq!(from_new.summary, summary_text);
        assert_eq!(from_new.before.as_deref(), Some(before_snapshot));
    }
}
