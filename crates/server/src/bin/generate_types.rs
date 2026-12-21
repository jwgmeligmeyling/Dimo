use std::{collections::BTreeMap, path::PathBuf, process::ExitCode};

use agents::{
    AgentAutoApproveMode, AgentAvailableCommand, AgentCapability, AgentConnectionId,
    AgentConnectionSnapshot, AgentConnectionStatus, AgentContentBlock, AgentElicitationId,
    AgentElicitationRequest, AgentElicitationResponse, AgentErrorEvent, AgentEvent,
    AgentEventEnvelope, AgentFileReadRequest, AgentFileWriteRequest, AgentListedSession,
    AgentPermissionId, AgentPermissionOption, AgentPermissionOptionKind, AgentPermissionRequest,
    AgentPermissionResponse, AgentPlan, AgentPlanEntry, AgentPlanUsage,
    AgentPreparedSessionSnapshot, AgentPromptFinished, AgentPromptId, AgentPromptSnapshot,
    AgentPromptStatus, AgentSessionConfigChoice, AgentSessionConfigDependency,
    AgentSessionConfigOption, AgentSessionConfigOverride, AgentSessionControlsSnapshot,
    AgentSessionId, AgentSessionListPage, AgentSessionMode, AgentSessionSnapshot,
    AgentSessionStatus, AgentTerminalCreateRequest, AgentTerminalEnvVar, AgentTerminalExit,
    AgentTerminalId, AgentTerminalOutput, AgentTerminalOutputSnapshot, AgentTerminalSnapshot,
    AgentToolCall, AgentToolCallUpdate, AgentUsage, AsyncTaskRecord, AsyncTaskUsage,
    AuthenticationMethod, AuthenticationObservationState, AuthenticationSource,
    DelegationResultSummary, ForkPointStatus, GoalControlReceipt, HostTerminalSnapshot,
    ImportedAgentMessage, ImportedAgentMessageMetadata, ImportedAgentMessageRole,
    ImportedAgentSession, LocalHistoryDestination, LocalHistoryImportJobSnapshot,
    LocalHistoryImportJobStatus, LocalHistoryImportLogEntry, LocalHistoryImportPhase,
    LocalHistoryImportProgress, LocalHistoryImportResult, LocalHistoryImportSelection,
    LocalHistoryScanFolder, LocalHistoryScanPage, LocalHistoryScanProgress,
    LocalHistoryScanSession, LocalHistorySessionStatus, PlanCredits, PlanUsageResult,
    PlanUsageUnavailableReason, PlanUsageWindow, RuntimeSnapshot,
    conversation::{
        AcpAuthenticationObservationSnapshot, AcpCapabilitySnapshot, AgentExecutionStats,
        AgentPromptCapabilities, CapturedInternalMessage, CollaborationSpaceOrigin, ContentBlock,
        ContinuationPolicy, ConversationAgentConnectionStatus,
        ConversationArtifactPreviewReference, ConversationArtifactReference,
        ConversationBundleChecksum, ConversationBundleManifest, ConversationBundlePayload,
        ConversationDelegation, ConversationDelegationResult, ConversationDelegationView,
        ConversationDetail, ConversationError, ConversationErrorView, ConversationEvent,
        ConversationEventEnvelope, ConversationEventsPage, ConversationFeedbackRequest,
        ConversationFeedbackResponse, ConversationFileChange, ConversationFileChangeSummary,
        ConversationFileLocation, ConversationFileRef, ConversationInputBlock,
        ConversationInputEvent, ConversationInputPayload, ConversationInputVisibility,
        ConversationNoticeAction,
        ConversationPermissionRequest, ConversationPermissionResponse, ConversationPermissionView,
        ConversationPlanEntry, ConversationPromptSuggestion, ConversationQuestionRequest,
        ConversationQuestionResponse, ConversationRelationKind, ConversationRelationVisibility,
        ConversationRowOp, ConversationRowOpBatch, ConversationRowPage, ConversationRowsSincePage,
        ConversationSessionGoal, ConversationSessionModes, ConversationSessionNotice,
        ConversationSteeringDeliveryMode, ConversationSteeringEvent, ConversationSummary,
        ConversationTerminalPatch, ConversationTerminalView, ConversationTimeline,
        ConversationTimelinePage, ConversationTimelineRow, ConversationToolCallPatch,
        ConversationTurnErrorKind, ConversationUsage, ConversationWorkflowRef,
        ContextUsageCategory, DeliveryChannel, ImageData, InternalPromptBlock, MessageTurn,
        PlanEntry, SessionLoadFailureReason, SessionRecoveryStrategy, SessionStats,
        SubAgentToolCall, TimelineRow, TimelineTextStream, TurnBlockedReason, TurnRole, TurnUsage,
    },
    request_status::{
        ConversationConnectionStatus, ConversationRequestStatus, RequestActivity, RequestPhase,
        RequestRetry,
    },
};
use api_types::{
    AgentAccountFlowStatus, AgentAccountFlowView, AgentAuthModeKind, AgentAuthModeOptionView,
    AgentAuthModeView, AgentAuthenticationStatus, AgentDiagnosticView, AgentDiscoveryPhase,
    AgentDiscoveryProgressView, AgentEnvironmentDiagnosticCheckView,
    AgentEnvironmentDiagnosticLevel, AgentEnvironmentDiagnosticSectionView,
    AgentEnvironmentDiagnosticsView, AgentEnvironmentEntryView, AgentEnvironmentPatchRequest,
    AgentEnvironmentView, AgentId, AgentKind, AgentLifecycleState, AgentLocalRuntimeView,
    AgentManagementActionKind, AgentManagementActionReceipt, AgentManagementActionView,
    AgentManagementActionsView, AgentManagementView, AgentModelCatalogItemView,
    AgentModelCatalogSource, AgentModelCatalogView, AgentModelProviderImportCandidateView,
    AgentModelProviderImportPreviewView, AgentModelProviderImportRequest,
    AgentModelProviderImportSource, AgentModelProviderProbeView, AgentModelProviderSaveRequest,
    AgentModelProviderView, AgentModelProvidersView, AgentNativeConfigFieldKind,
    AgentNativeConfigFieldView, AgentNativeConfigFileView, AgentNativeConfigFileWriteRequest,
    AgentNativeConfigFormat, AgentNativeConfigOptionView, AgentNativeConfigPatchRequest,
    AgentNativeConfigSurface, AgentNativeConfigView, AgentOperationEvent, AgentOperationKind,
    AgentOperationReceipt, AgentOperationStatus, AgentPreflightItemView, AgentPreflightSource,
    AgentPreflightView, AgentRegistryView, AgentRegistryViewRow, AgentSettingsFeature, AgentSource,
    AgentUpdateCheckView, CodexCustomModelRequest, CodexDeviceCodePollView, CodexDeviceCodeView,
    CodexModelCatalogConfigRequest, CodexModelCatalogConfigView, CommunityAcpPresetView,
    DshCatalogProviderView, DshExtensionKind, DshPluginSummaryView, DshPluginView,
    DshProviderDiscoverRequest, DshProviderKind, DshProviderModelView, DshProviderSaveRequest,
    DshProviderView, DshProvidersView, GrokPluginSummaryView, GrokPluginView,
    MusePluginSummaryView, MusePluginView, OpenCodeCatalogModelView, OpenCodeCatalogProviderView,
    OpenCodePluginStatus, OpenCodePluginSummaryView, OpenCodePluginView,
    OpenCodeProviderCatalogSource, OpenCodeProviderCatalogView, OpenCodeProviderConnectRequest,
    OpenCodeProviderConnectionView, OpenCodeProviderConnectionsView, OpenCodeProviderModelRequest,
    OpenCodeProviderModelView, PiCommandValidationView, PiConfigurationView,
    PiCredentialsSaveRequest, PiCustomModelView, PiCustomProviderView, PiModelReasoningSpec,
    PiPluginSummaryView, PiPluginView, PiProjectResourceView, PiProjectTrustStateView,
    PiRuntimeConfigurationView, PiRuntimeSaveRequest, PiTrustEntryView, PiTrustSetRequest,
    PiTrustWorkspaceRequest, UserAgentDefinitionRequest, UserAgentDefinitionView,
    UserAgentDistributionKind, UserAgentDistributionView, UserAgentEnvironmentVariableView,
    UserAgentIntegrityKind,
    bot_v2::{
        BotAutomationRecord, BotChatEnsureResult, BotChatSendResult, BotChatSessionSummary,
        BotConnectorBindingRecord, BotConnectorOffer, BotConnectorOfferDecisionResult,
        BotConnectorOfferRecord, BotHomeFileContent, BotHomeFileEntry, BotHostEvent,
        BotInteractionOrigin, BotInteractionOriginKind, BotItemPriority, BotItemRecord, BotItemSourceKind, BotItemStatus, BotMemorySnapshot,
        BotMigrationStatusResult, BotRecord, BotStatus, BotWorkerCompletionWake,
        BotWorkerRunRecord, BotWorkerStatus, BotWorktreeStrategy, ConnectorAccountRecord,
        ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind,
        ConnectorOAuthSessionStatus, ConnectorOAuthStartRequest, ConnectorOAuthStartResponse,
        ConnectorOAuthStatusResponse, ConnectorOwnerKind, ConnectorProviderProbeRequest,
        ConnectorProviderProbeResponse, ConnectorQuickConnectRequest,
        ConnectorQuickConnectResponse, ConnectorSetupStartRequest,
        ConnectorSetupStartResponse, ConnectorTokenConnectRequest, ConnectorTokenConnectResponse,
        CreateBotItemRequest, CreateBotRequest, DispatchWorkerRequest, GoogleAccountKind,
        GoogleServiceReadiness, GoogleServiceReadinessState, GoogleSetupAccountOption,
        GoogleSetupActor, GoogleSetupAnswerRecord, GoogleSetupAnswerRequest, GoogleSetupBlocker,
        GoogleSetupBlockerActionKind, GoogleSetupBlockerKind, GoogleSetupCardEntry,
        GoogleSetupCardKind, GoogleSetupImportKeyRequest, GoogleSetupImportKeyResponse,
        GoogleSetupMode, GoogleSetupRunRecord, GoogleSetupRunState, GoogleSetupSnapshot,
        GoogleSetupStartOAuthRequest, GoogleSetupStartRequest, GoogleSetupStep,
        GoogleSetupStepEntry, GoogleSetupStepStatus, GoogleSetupStopRequest, GroupCharterContent,
        GroupChatDispatchedTurn, GroupChatMessageRecord, GroupChatSendResult,
        GroupChatSessionEnsureResult, GroupGovernanceMode, GroupInteractiveCardsSnapshot,
        GroupMemberRole, GroupMemberUsageSummary, GroupMembershipV2Record, GroupSpaceV2Record,
        GroupUsageSummary, MemoryReaddGuardEntry, MemoryTidyDiffSummary, MemoryTidyRunRecord,
        MemoryTidyRunStatus, ResolveNeedsYouRequest, SessionHandToBotResult, UpdateBotItemRequest,
        UpdateBotRequest, WhoCanAskConfig, WhoCanAskPolicy, WorkerTransferResult,
        WorkspaceTopologyAgent, WorkspaceTopologyHost, WorkspaceTopologyProject,
        WorkspaceTopologySnapshot,
    },
    pulse::{
        ApprovalOptionSpec, BotConversationScope, BotMailboxPolicy, EventActor, EventEnvelope,
        EventSourceKind, EventSourceMeta, EventTrace, EventTrustLevel, GateFilterAst,
        GateFilterCondition, GroupDispatchMode, GroupMentionOrder, MandateOrigin,
        PresetOrchestratorKind, PulseCallbackKind, PulseCallbackSpec, PulseDeckSnapshot,
        PulseDryRunReport, PulseDryRunViolation, PulseEvalMode, PulseEventSchemaView,
        PulseObservedCandidateView, PulseOutboxEntryView, PulseRuleSpec, PulseRuleView,
        PulseSourceTestResult, PulseSourceView, PulseSubscriptionView, PulseTargetSpec,
        PulseTaskKind, PulseTaskLifecycleState, PulseTaskMeta, PulseTemporalSpec,
        PulseUserInteractionView, PulseWorkspaceIsolation, ReplyChannelAddress,
        SessionDeliveryStrategy, SessionTargetMode, UserInteractionKind, UserInteractionSeverity,
    },
};
use application::{ConversationLiveFeedbackNote, ConversationOutputView};
use conversations::{
    CheckpointCompactionReport, ConversationChildSummaryView, ConversationExportResult,
    ConversationForkContinuity, ConversationForkResult, ConversationImportResult,
    ConversationInputStatus, ConversationInputSubmission, ConversationInputView,
    ConversationRelationView, ConversationSearchHit, ConversationSteeringReceipt,
    ConversationSteeringStatus, ConversationTurnSnapshot, DatabaseCompactResult,
    DatabaseMaintenanceStats,
    collaboration::{CollaborationSpaceChangedEvent, ConversationPersonaView},
};
use db::models::{
    chat_channel_message_log::ChatChannelMessageLog,
    conversation::DbConversationSummary,
    execution_process::ExecutionProcessRunReason,
    project_link::{
        LinkedDirectoryAccessMode, ProjectLinkInput, ProjectLinkView, SessionDirectorySource,
        SessionExtraDirectoryView,
    },
    scratch::{CreateScratch, DraftFollowUpData, Scratch, ScratchUpdateOutcome, UpdateScratch},
    session::{CreateSession, Session, SessionStatus},
    task::{CreateTask, Task, TaskRelationships, TaskStatus, TaskWithAttemptStatus, UpdateTask},
    workspace::{Workspace, WorkspaceWithStatus},
    workspace_repo::{RepoWithTargetBranch, WorkspaceRepo},
};
use executors::{
    actions::{ExecutorAction, ExecutorActionType},
    executors::{CodingAgent, SlashCommandDescription, SlashCommandKind, codex::ReasoningEffort},
    logs::{ActionType, utils::shell_command_parsing::CommandCategory},
    profile::ExecutorProfileId,
};
use git::{
    ConflictFileDetail, ConflictHunk, ConflictStageContent, GitBranch, GitLogEntry, GitLogStatus,
    GitWorktreeInfo, StashEntry, WriteConflictResolutionResult,
};
use remote_protocol::{
    CapabilityId, ConversationId, ErrorCode, ErrorEnvelope, EventDurability, OperationId,
    ReachabilityOrigin, RemoteEvent, ServerCapabilities, SubscriptionBootstrap, SubscriptionId,
    SubscriptionRequest, SubscriptionResource, SubscriptionSnapshot,
};
use server::{
    ProjectLinksChanged, ProjectSummariesEvent, ProjectSummariesSnapshot, ProjectSummaryEntry,
    SessionExtraDirectoriesChanged, WorkspaceReposChanged,
    dto::{
        AttentionInbox, AttentionItem, AttentionItemKind, ConversationActiveBinding,
        ConversationCurrentTurn, CrashReportMeta, CrashReportsInfo, DbConversationDetail,
        SessionCollaborationMemberRef, SessionCollaborationRef, SessionContinuityMode,
        SessionSummary,
    },
};
use services::services::{
    config::{
        AgentToolingMode, CommitReminderMode, Config, LinkOpenBehavior, McpExposureMode,
        MessageSendMode, MultiAgentAgentDefault, MultiRepoWorktreeSettings, NotificationConfig,
        NotificationWhen,
    },
    project_link::ProjectLinkValidationViolation,
    usage::{
        ProjectUsageAgentUsage, ProjectUsageDailyUsage, ProjectUsageFolderUsage,
        ProjectUsageModelUsage, ProjectUsageProviderStatus, ProjectUsageSessionSummary,
        ProjectUsageSourcedTokens, ProjectUsageStatistics, ProjectUsageTokenCounts,
        ProjectUsageTrends, ProjectUsageUsageData, ProjectUsageWeekData,
        ProjectUsageWeeklyComparison,
    },
    workspace_bundle::{
        BundleDeleteResult, BundlePreflightIssue, BundlePreflightIssueCode,
        BundlePreflightRepoSpec, BundlePreflightResult, BundlePreflightSeverity,
        LinkedWorktreeRepoInput, WorkspaceRepoMemberStatus,
    },
};
use ts_rs::TS;
use workflows::{
    AgentStepSpec, ApprovalStepSpec, BotStepSpec, BoundedLoopStepSpec, ClaimedWorkflowStep,
    CompletionPolicy, ConditionBranchStepSpec, DebugRunScope, GroupStageStepSpec, NotifyStepSpec,
    OutboxActionKind, OutboxActionStepSpec, SessionStepSpec, SideEffectClass, UserGateStepSpec,
    WaitForEventStepSpec, WaitingWorkflowStep, WorkflowBinding, WorkflowDefinition,
    WorkflowDefinitionSummary, WorkflowEvent, WorkflowEventRecord, WorkflowPolicy,
    WorkflowReviewDecision, WorkflowRunStatus, WorkflowRunView, WorkflowStep, WorkflowStepSpec,
    WorkflowStepStatus, WorkflowStepView, WorkflowValidationView, WorkflowVersionView,
    WorkspaceAccess,
};

const HEADER: &str = "// This file was generated by `crates/server/src/bin/generate_types.rs`.\n\
\n\
// Do not edit this file manually.";

#[derive(Clone)]
struct Declaration {
    name: String,
    content: String,
}

fn main() -> ExitCode {
    let mut check = false;
    for arg in std::env::args().skip(1) {
        if arg == "--check" {
            check = true;
        } else {
            eprintln!("Unknown argument: {arg}");
            eprintln!("Usage: cargo run -p server --bin generate_types -- [--check]");
            return ExitCode::from(2);
        }
    }

    match run(check) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("generate-types failed: {error}");
            ExitCode::from(1)
        }
    }
}

fn run(check: bool) -> Result<ExitCode, String> {
    let mut failed = false;
    match sync_file(
        check,
        workspace_root().join("shared").join("types.ts"),
        |current| render_merged_types(&normalize_newlines(current)),
    )? {
        FileSync::UpToDate => println!("shared/types.ts is up to date"),
        FileSync::Updated => println!("updated shared/types.ts"),
        FileSync::Stale => {
            eprintln!("shared/types.ts is out of date. Run `pnpm run generate-types`.");
            failed = true;
        }
    }
    match sync_file(
        check,
        workspace_root().join("shared").join("hostCommands.ts"),
        |_| render_host_commands(),
    )? {
        FileSync::UpToDate => println!("shared/hostCommands.ts is up to date"),
        FileSync::Updated => println!("updated shared/hostCommands.ts"),
        FileSync::Stale => {
            eprintln!("shared/hostCommands.ts is out of date. Run `pnpm run generate-types`.");
            failed = true;
        }
    }
    if failed {
        Ok(ExitCode::from(1))
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

enum FileSync {
    UpToDate,
    Updated,
    Stale,
}

fn sync_file(
    check: bool,
    path: PathBuf,
    render: impl FnOnce(&str) -> String,
) -> Result<FileSync, String> {
    let current_raw = std::fs::read_to_string(&path).unwrap_or_default();
    let line_ending = if current_raw.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let current = normalize_newlines(&current_raw);
    let generated = render(&current);
    if current == generated {
        return Ok(FileSync::UpToDate);
    }
    if check {
        return Ok(FileSync::Stale);
    }
    let output = if line_ending == "\r\n" {
        generated.replace('\n', "\r\n")
    } else {
        generated
    };
    std::fs::write(&path, output)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
    Ok(FileSync::Updated)
}

fn render_host_commands() -> String {
    let mut names = application::RegisteredCommand::host_command_names();
    names.sort_unstable();
    names.dedup();
    let host = names
        .into_iter()
        .map(|name| format!("  '{name}',"))
        .collect::<Vec<_>>()
        .join("\n");
    let shell = DESKTOP_SHELL_COMMANDS
        .iter()
        .map(|name| format!("  '{name}',"))
        .collect::<Vec<_>>()
        .join("\n");
    let scopes = application::DomainCommand::capability_scopes()
        .into_iter()
        .map(|scope| format!("  '{scope}',"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut descriptors = application::RegisteredCommand::descriptors();
    descriptors.sort_by_key(|descriptor| descriptor.name);
    let descriptor_rows = descriptors
        .into_iter()
        .map(|descriptor| {
            let kind = match descriptor.kind {
                application::HostCommandKind::Core => "core",
                application::HostCommandKind::Domain => "domain",
            };
            let shape = match descriptor.arg_shape {
                application::ArgShape::Canonical => "canonical",
                application::ArgShape::Request => "request",
                application::ArgShape::Payload => "payload",
                application::ArgShape::Compat => "compat",
            };
            format!(
                "  {{ name: '{}', scope: '{}', kind: '{}', argShape: '{}' }},",
                descriptor.name, descriptor.scope, kind, shape
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let events = server::HOST_EVENT_CHANNELS
        .iter()
        .map(|channel| {
            let durability = match channel.durability {
                remote_protocol::EventDurability::Durable => "durable",
                remote_protocol::EventDurability::Invalidation => "invalidation",
                remote_protocol::EventDurability::BestEffort => "best_effort",
            };
            format!(
                "  {{ prefix: '{}', durability: '{durability}', scope: '{}' }},",
                channel.prefix, channel.required_scope
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "/* Generated from RegisteredCommand + DomainCommand. Do not hand-edit. */\n\n\
export const HOST_COMMANDS = [\n{host}\n] as const;\n\n\
export const DESKTOP_SHELL_COMMANDS = [\n{shell}\n] as const;\n\n\
export const HOST_CAPABILITY_SCOPES = [\n{scopes}\n] as const;\n\n\
export const HOST_COMMAND_DESCRIPTORS = [\n{descriptor_rows}\n] as const;\n\n\
export const HOST_EVENT_CHANNELS = [\n{events}\n] as const;\n\n\
export type HostCommand = (typeof HOST_COMMANDS)[number];\n\
export type DesktopShellCommand = (typeof DESKTOP_SHELL_COMMANDS)[number];\n"
    )
}

const DESKTOP_SHELL_COMMANDS: &[&str] = &[
    "open_in_editor",
    "open_project_in_editor",
    "show_desktop_toast",
    "start_web_server",
    "stop_web_server",
    "host_client_connect",
    "host_client_disconnect",
    "remote_desktop_connect",
    "remote_desktop_disconnect",
    "remote_desktop_call",
    "remote_desktop_request_json",
    "remote_desktop_capabilities",
    "remote_desktop_listen",
    "remote_desktop_subscribe",
    "remote_desktop_cancel_subscription",
    "backup_create",
    "open_devtools",
    "plugin_dev_connection",
    "activate_desktop_toast",
    "hide_desktop_toast",
    "set_app_icon",
    "set_ui_language",
    "update_tray_badge",
    "host_client_delete",
    "revoke_host_device",
    "revoke_account_linked_devices",
    "fixture_delegate",
    "fixture_reset",
    // The asset protocol lives in the local webview, so the Host — which may be
    // remote — can never grant it. The desktop shell owns this one end to end.
    "allow_preview_asset_scope",
    "backup_cancel",
    "backup_inspect",
    "backup_restore_stage",
    "cancel_create_host_tunnel",
    "check_existing_host_tunnel",
    "confirm_create_host_tunnel",
    "create_host_device_pairing",
    "desktop_toast_window_ready",
    "electron_browser_attach",
    "electron_browser_bridge_status",
    "electron_browser_capture_thumbnail",
    "electron_browser_detach",
    "electron_browser_extensions",
    "evacuate_user_data_before_update",
    "exit_app",
    "generate_web_service_token",
    "get_host_tunnel",
    "get_web_server_status",
    "get_web_service_config",
    "health_check",
    "host_client_ack_sync_deletes",
    "host_client_apply_host_update",
    "host_client_connect_with_grant",
    "host_client_discover",
    "host_client_export_sync_profiles",
    "host_client_host_updates",
    "host_client_identity",
    "host_client_lookup_beacon",
    "host_client_mark_sync_pushed",
    "host_client_merge_sync_profiles",
    "host_client_set_sync_account",
    "host_client_ssh_ensure",
    "host_client_ssh_history_save",
    "host_client_ssh_load",
    "host_client_ssh_provision_cancel",
    "host_client_ssh_provision_start",
    "host_client_ssh_provision_status",
    "host_client_ssh_test",
    "host_client_status",
    "is_main_window_focused",
    "list_custom_public_origins",
    "list_host_connect_requests",
    "list_host_devices",
    "open_app_window",
    "open_external_terminal",
    "open_repo_in_editor",
    "open_settings_window",
    "open_workspace_in_editor",
    "probe_custom_public_origin",
    "probe_web_service_port",
    "reconnect_host_tunnel",
    "remove_custom_public_origin",
    "remove_saved_host_tunnel",
    "add_custom_public_origin",
    "respond_host_connect_request",
    "reveal_in_file_manager",
    "reveal_main_window",
    "select_saved_host_tunnel",
    "set_account_relay_lease",
    "set_host_tunnel_enabled",
    "start_create_host_tunnel",
    "take_pending_desktop_toast_activation",
    "take_pending_model_router_import",
    "take_pending_open_files",
    "record_shell_crash",
    "update_web_service_config",
    "get_developer_mode",
    "set_developer_mode",
    "open_developer_tools",
    "inspect_element",
    "reload_window",
    "force_reload_window",
];

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|dir| dir.parent())
        .expect("crates/server should sit two levels below the workspace root")
        .to_path_buf()
}

fn render_merged_types(existing: &str) -> String {
    let existing = remove_legacy_commit_reminder_constant(existing);
    let (_, existing_decls) = parse_declarations(&existing);
    let mut replacements = replacement_declarations();
    let tombstones = removed_declarations();
    let mut merged = Vec::with_capacity(existing_decls.len() + replacements.len());
    let mut inserted_session_continuity_mode = false;
    let mut seen_existing = std::collections::BTreeSet::new();

    for declaration in existing_decls {
        if tombstones.contains(declaration.name.as_str()) {
            continue;
        }

        if !seen_existing.insert(declaration.name.clone()) {
            continue;
        }

        if declaration.name == "SessionSummary"
            && let Some(replacement) = replacements.remove("SessionContinuityMode")
        {
            merged.push(replacement);
            inserted_session_continuity_mode = true;
        }

        if inserted_session_continuity_mode && declaration.name == "SessionContinuityMode" {
            continue;
        }

        if let Some(replacement) = replacements.remove(&declaration.name) {
            merged.push(replacement);
        } else {
            merged.push(declaration.content);
        }
    }

    for (_, replacement) in replacements {
        merged.push(replacement);
    }

    if merged.is_empty() {
        format!("{HEADER}\n")
    } else {
        format!("{HEADER}\n\n{}\n", merged.join("\n\n"))
    }
}

fn removed_declarations() -> &'static std::collections::BTreeSet<&'static str> {
    static REMOVED: std::sync::OnceLock<std::collections::BTreeSet<&'static str>> =
        std::sync::OnceLock::new();
    REMOVED.get_or_init(|| {
        std::collections::BTreeSet::from([
            // AgentKind remains a generated compatibility declaration while
            // live session identity migrates to AgentId. A declaration cannot
            // be both replaced and tombstoned without breaking idempotence.
            "ConversationPluginActionInvocation",
            "CapabilitySource",
            "CapabilityState",
            "CapabilityStatus",
            "ProviderCapabilityState",
            "AvailabilityInfo",
            "BaseAgentCapability",
            "GetMcpServerResponse",
            "McpConfig",
            "ProviderCommand",
            "ProviderHistorySnapshot",
            "ProviderId",
            "ProviderModel",
            "ProviderSessionSummary",
            "ProviderTurnRequest",
            "AgentPromptQueue",
            "QueueTransition",
            "AgentConfigStrategy",
            "AgentConfigSurface",
            "PathTemplate",
            "AgentMcpStrategy",
            "AgentMcpSurface",
            "AgentMcpConfig",
            "AgentSkillsStrategy",
            "AgentSkillsSurface",
            "AgentDistribution",
            "PlatformBinary",
            "SystemCommand",
            "CommandParts",
            "AgentRegistryEntry",
            "AgentInstallPlan",
            "AgentInstallStatus",
            "AgentPreflight",
            "AgentPreflightIssue",
            "AgentPreflightSeverity",
            "AgentRuntimeComponentInfo",
            "AgentAvailabilityInfo",
            "LocalAgentRuntimeInfo",
            "AgentSettingInfo",
            "UpdateAgentPreferences",
            "ReorderAgentsRequest",
            // Plugins: agent-driven console contract replaced the
            // Dimo-spawned console process (PluginConsoleStart → PluginActivation).
            "PluginConsoleStart",
            "Plugin",
            "PluginInput",
            "PluginActivation",
            "UserSystemInfo",
            "Automation",
            "AutomationInput",
            "AutomationRun",
            "Amp",
            "Auggie",
            "AuggieModel",
            "Autonomy",
            "CodingAgentFollowUpRequest",
            "CodingAgentInitialRequest",
            "Copilot",
            "CursorAgent",
            "Droid",
            "DroidReasoningEffort",
            "Gemini",
            "QwenCode",
            "RepoReviewContext",
            "ReviewRequest",
            "WorkflowGraphPatch",
            "WorkflowGraphPatchOp",
            "DualPrimitiveActorSpec",
            "SpecialistSessionSpec",
            "DirectReflexPresetConfig",
            "SuperagentRouterPresetConfig",
            "HybridPipelinePresetConfig",
            "EventSagaPresetConfig",
            "WindowAggregatorPresetConfig",
            "PresetOrchestratorSpec",
            "CreateWorkspaceRepo",
        ])
    })
}

fn remove_legacy_commit_reminder_constant(existing: &str) -> String {
    let Some(start) = existing.find("\nexport const DEFAULT_COMMIT_REMINDER_PROMPT =") else {
        return existing.to_string();
    };
    let Some(relative_end) =
        existing[start + 1..].find("\nexport const DEFAULT_MERGE_COMMIT_MESSAGE_TEMPLATE =")
    else {
        return existing.to_string();
    };
    let end = start + 1 + relative_end;
    format!("{}{}", &existing[..start], &existing[end..])
}

fn replacement_declarations() -> BTreeMap<String, String> {
    let mut decls = BTreeMap::new();
    insert_declaration::<SessionStatus>(&mut decls);
    insert_declaration::<Session>(&mut decls);
    insert_declaration::<CreateSession>(&mut decls);
    insert_declaration::<SessionContinuityMode>(&mut decls);
    insert_declaration::<SessionCollaborationRef>(&mut decls);
    insert_declaration::<SessionCollaborationMemberRef>(&mut decls);
    insert_declaration::<SessionSummary>(&mut decls);
    insert_declaration::<Config>(&mut decls);
    insert_declaration::<MultiRepoWorktreeSettings>(&mut decls);
    insert_declaration::<MultiAgentAgentDefault>(&mut decls);
    insert_declaration::<NotificationConfig>(&mut decls);
    insert_declaration::<NotificationWhen>(&mut decls);
    insert_declaration::<LinkOpenBehavior>(&mut decls);
    insert_declaration::<CommitReminderMode>(&mut decls);
    insert_declaration::<McpExposureMode>(&mut decls);
    insert_declaration::<AgentToolingMode>(&mut decls);
    insert_declaration::<MessageSendMode>(&mut decls);
    insert_declaration::<DraftFollowUpData>(&mut decls);
    insert_declaration::<Scratch>(&mut decls);
    insert_declaration::<CreateScratch>(&mut decls);
    insert_declaration::<UpdateScratch>(&mut decls);
    insert_declaration::<ScratchUpdateOutcome>(&mut decls);
    insert_declaration::<ExecutorProfileId>(&mut decls);
    insert_declaration::<ExecutorAction>(&mut decls);
    insert_declaration::<ExecutorActionType>(&mut decls);
    insert_declaration::<CodingAgent>(&mut decls);
    insert_declaration::<ReasoningEffort>(&mut decls);
    insert_declaration::<ActionType>(&mut decls);
    insert_declaration::<CommandCategory>(&mut decls);
    // Temporary compatibility enum while live session identity migrates to the
    // open AgentId contract.
    insert_declaration::<AgentKind>(&mut decls);
    insert_declaration::<AgentId>(&mut decls);
    insert_declaration::<PlanUsageWindow>(&mut decls);
    insert_declaration::<PlanCredits>(&mut decls);
    insert_declaration::<AgentPlanUsage>(&mut decls);
    insert_declaration::<PlanUsageUnavailableReason>(&mut decls);
    insert_declaration::<PlanUsageResult>(&mut decls);
    insert_declaration::<AgentSource>(&mut decls);
    insert_declaration::<UserAgentDistributionKind>(&mut decls);
    insert_declaration::<UserAgentDefinitionRequest>(&mut decls);
    insert_declaration::<UserAgentIntegrityKind>(&mut decls);
    insert_declaration::<UserAgentEnvironmentVariableView>(&mut decls);
    insert_declaration::<UserAgentDistributionView>(&mut decls);
    insert_declaration::<UserAgentDefinitionView>(&mut decls);
    insert_declaration::<AgentLifecycleState>(&mut decls);
    insert_declaration::<AgentAuthenticationStatus>(&mut decls);
    insert_declaration::<AgentOperationKind>(&mut decls);
    insert_declaration::<AgentOperationStatus>(&mut decls);
    insert_declaration::<AgentLocalRuntimeView>(&mut decls);
    insert_declaration::<AgentDiscoveryPhase>(&mut decls);
    insert_declaration::<AgentDiscoveryProgressView>(&mut decls);
    insert_declaration::<AgentManagementView>(&mut decls);
    insert_declaration::<AgentRegistryViewRow>(&mut decls);
    insert_declaration::<CommunityAcpPresetView>(&mut decls);
    insert_declaration::<AgentRegistryView>(&mut decls);
    insert_declaration::<AgentUpdateCheckView>(&mut decls);
    insert_declaration::<AgentOperationEvent>(&mut decls);
    insert_declaration::<AgentPreflightSource>(&mut decls);
    insert_declaration::<AgentPreflightItemView>(&mut decls);
    insert_declaration::<AgentPreflightView>(&mut decls);
    insert_declaration::<AgentManagementActionKind>(&mut decls);
    insert_declaration::<AgentManagementActionView>(&mut decls);
    insert_declaration::<AgentManagementActionsView>(&mut decls);
    insert_declaration::<AgentManagementActionReceipt>(&mut decls);
    insert_declaration::<AgentAccountFlowStatus>(&mut decls);
    insert_declaration::<AgentAccountFlowView>(&mut decls);
    insert_declaration::<OpenCodeProviderConnectionView>(&mut decls);
    insert_declaration::<OpenCodeProviderModelView>(&mut decls);
    insert_declaration::<OpenCodeProviderConnectionsView>(&mut decls);
    insert_declaration::<OpenCodeProviderConnectRequest>(&mut decls);
    insert_declaration::<OpenCodeProviderModelRequest>(&mut decls);
    insert_declaration::<OpenCodeProviderCatalogSource>(&mut decls);
    insert_declaration::<OpenCodeCatalogModelView>(&mut decls);
    insert_declaration::<OpenCodeCatalogProviderView>(&mut decls);
    insert_declaration::<OpenCodeProviderCatalogView>(&mut decls);
    insert_declaration::<CodexDeviceCodeView>(&mut decls);
    insert_declaration::<CodexDeviceCodePollView>(&mut decls);
    insert_declaration::<AgentModelCatalogSource>(&mut decls);
    insert_declaration::<AgentModelCatalogItemView>(&mut decls);
    insert_declaration::<AgentModelCatalogView>(&mut decls);
    insert_declaration::<CodexCustomModelRequest>(&mut decls);
    insert_declaration::<CodexModelCatalogConfigRequest>(&mut decls);
    insert_declaration::<CodexModelCatalogConfigView>(&mut decls);
    insert_declaration::<AgentModelProviderView>(&mut decls);
    insert_declaration::<AgentModelProvidersView>(&mut decls);
    insert_declaration::<AgentModelProviderProbeView>(&mut decls);
    insert_declaration::<AgentModelProviderImportSource>(&mut decls);
    insert_declaration::<AgentModelProviderImportCandidateView>(&mut decls);
    insert_declaration::<AgentModelProviderImportPreviewView>(&mut decls);
    insert_declaration::<AgentModelProviderImportRequest>(&mut decls);
    insert_declaration::<AgentModelProviderSaveRequest>(&mut decls);
    insert_declaration::<PiCustomModelView>(&mut decls);
    insert_declaration::<PiCustomProviderView>(&mut decls);
    insert_declaration::<PiModelReasoningSpec>(&mut decls);
    insert_declaration::<PiRuntimeConfigurationView>(&mut decls);
    insert_declaration::<PiConfigurationView>(&mut decls);
    insert_declaration::<PiCredentialsSaveRequest>(&mut decls);
    insert_declaration::<PiRuntimeSaveRequest>(&mut decls);
    insert_declaration::<PiCommandValidationView>(&mut decls);
    insert_declaration::<PiProjectResourceView>(&mut decls);
    insert_declaration::<PiProjectTrustStateView>(&mut decls);
    insert_declaration::<PiTrustEntryView>(&mut decls);
    insert_declaration::<PiTrustSetRequest>(&mut decls);
    insert_declaration::<PiTrustWorkspaceRequest>(&mut decls);
    insert_declaration::<DshProviderKind>(&mut decls);
    insert_declaration::<DshProviderModelView>(&mut decls);
    insert_declaration::<DshCatalogProviderView>(&mut decls);
    insert_declaration::<DshProviderView>(&mut decls);
    insert_declaration::<DshProvidersView>(&mut decls);
    insert_declaration::<DshProviderSaveRequest>(&mut decls);
    insert_declaration::<DshProviderDiscoverRequest>(&mut decls);
    insert_declaration::<DshExtensionKind>(&mut decls);
    insert_declaration::<DshPluginView>(&mut decls);
    insert_declaration::<DshPluginSummaryView>(&mut decls);
    insert_declaration::<GrokPluginView>(&mut decls);
    insert_declaration::<GrokPluginSummaryView>(&mut decls);
    insert_declaration::<MusePluginView>(&mut decls);
    insert_declaration::<MusePluginSummaryView>(&mut decls);
    insert_declaration::<PiPluginView>(&mut decls);
    insert_declaration::<PiPluginSummaryView>(&mut decls);
    insert_declaration::<AgentAuthModeKind>(&mut decls);
    insert_declaration::<AgentAuthModeOptionView>(&mut decls);
    insert_declaration::<AgentAuthModeView>(&mut decls);
    insert_declaration::<AgentEnvironmentEntryView>(&mut decls);
    insert_declaration::<AgentEnvironmentView>(&mut decls);
    insert_declaration::<AgentEnvironmentPatchRequest>(&mut decls);
    insert_declaration::<AgentEnvironmentDiagnosticLevel>(&mut decls);
    insert_declaration::<AgentEnvironmentDiagnosticCheckView>(&mut decls);
    insert_declaration::<AgentEnvironmentDiagnosticSectionView>(&mut decls);
    insert_declaration::<AgentEnvironmentDiagnosticsView>(&mut decls);
    insert_declaration::<OpenCodePluginStatus>(&mut decls);
    insert_declaration::<OpenCodePluginView>(&mut decls);
    insert_declaration::<OpenCodePluginSummaryView>(&mut decls);
    insert_declaration::<AgentNativeConfigOptionView>(&mut decls);
    insert_declaration::<AgentNativeConfigFieldKind>(&mut decls);
    insert_declaration::<AgentNativeConfigSurface>(&mut decls);
    insert_declaration::<AgentNativeConfigFieldView>(&mut decls);
    insert_declaration::<AgentNativeConfigFormat>(&mut decls);
    insert_declaration::<AgentNativeConfigFileView>(&mut decls);
    insert_declaration::<AgentNativeConfigFileWriteRequest>(&mut decls);
    insert_declaration::<AgentSettingsFeature>(&mut decls);
    insert_declaration::<AgentNativeConfigView>(&mut decls);
    insert_declaration::<AgentNativeConfigPatchRequest>(&mut decls);
    insert_declaration::<AgentDiagnosticView>(&mut decls);
    insert_declaration::<AgentOperationReceipt>(&mut decls);
    insert_declaration::<SlashCommandKind>(&mut decls);
    insert_declaration::<SlashCommandDescription>(&mut decls);
    insert_declaration::<TaskStatus>(&mut decls);
    insert_declaration::<Task>(&mut decls);
    insert_declaration::<TaskWithAttemptStatus>(&mut decls);
    insert_declaration::<TaskRelationships>(&mut decls);
    insert_declaration::<CreateTask>(&mut decls);
    insert_declaration::<UpdateTask>(&mut decls);

    insert_declaration::<Workspace>(&mut decls);
    insert_declaration::<WorkspaceWithStatus>(&mut decls);
    insert_declaration::<WorkspaceRepo>(&mut decls);
    insert_declaration::<RepoWithTargetBranch>(&mut decls);
    insert_declaration::<GitBranch>(&mut decls);
    insert_declaration::<GitWorktreeInfo>(&mut decls);
    insert_declaration::<GitLogEntry>(&mut decls);
    insert_declaration::<GitLogStatus>(&mut decls);
    insert_declaration::<StashEntry>(&mut decls);
    insert_declaration::<ConflictStageContent>(&mut decls);
    insert_declaration::<ConflictHunk>(&mut decls);
    insert_declaration::<ConflictFileDetail>(&mut decls);
    insert_declaration::<WriteConflictResolutionResult>(&mut decls);
    insert_declaration::<ConversationSearchHit>(&mut decls);
    insert_declaration::<ExecutionProcessRunReason>(&mut decls);
    insert_declaration::<ChatChannelMessageLog>(&mut decls);
    insert_declaration::<AgentCapability>(&mut decls);
    insert_declaration::<CrashReportMeta>(&mut decls);
    insert_declaration::<CrashReportsInfo>(&mut decls);
    insert_declaration::<AttentionItemKind>(&mut decls);
    insert_declaration::<AttentionItem>(&mut decls);
    insert_declaration::<AttentionInbox>(&mut decls);
    insert_declaration::<AgentConnectionId>(&mut decls);
    insert_declaration::<AgentSessionId>(&mut decls);
    insert_declaration::<AgentPromptId>(&mut decls);
    insert_declaration::<AgentPermissionId>(&mut decls);
    insert_declaration::<AgentTerminalId>(&mut decls);
    insert_declaration::<AgentConnectionStatus>(&mut decls);
    insert_declaration::<AgentSessionStatus>(&mut decls);
    insert_declaration::<AgentPromptStatus>(&mut decls);
    insert_declaration::<AgentConnectionSnapshot>(&mut decls);
    insert_declaration::<AgentSessionSnapshot>(&mut decls);
    insert_declaration::<AgentPromptSnapshot>(&mut decls);
    insert_declaration::<AgentEventEnvelope>(&mut decls);
    insert_declaration::<AgentEvent>(&mut decls);
    insert_declaration::<DelegationResultSummary>(&mut decls);
    insert_declaration::<AgentContentBlock>(&mut decls);
    insert_declaration::<AgentToolCall>(&mut decls);
    insert_declaration::<AgentToolCallUpdate>(&mut decls);
    insert_declaration::<AgentPlan>(&mut decls);
    insert_declaration::<AgentPlanEntry>(&mut decls);
    insert_declaration::<AgentUsage>(&mut decls);
    insert_declaration::<ProjectUsageTokenCounts>(&mut decls);
    insert_declaration::<ProjectUsageSourcedTokens>(&mut decls);
    insert_declaration::<ProjectUsageUsageData>(&mut decls);
    insert_declaration::<ProjectUsageDailyUsage>(&mut decls);
    insert_declaration::<ProjectUsageModelUsage>(&mut decls);
    insert_declaration::<ProjectUsageFolderUsage>(&mut decls);
    insert_declaration::<ProjectUsageAgentUsage>(&mut decls);
    insert_declaration::<ProjectUsageSessionSummary>(&mut decls);
    insert_declaration::<ProjectUsageWeekData>(&mut decls);
    insert_declaration::<ProjectUsageTrends>(&mut decls);
    insert_declaration::<ProjectUsageWeeklyComparison>(&mut decls);
    insert_declaration::<ProjectUsageProviderStatus>(&mut decls);
    insert_declaration::<ProjectUsageStatistics>(&mut decls);
    insert_declaration::<LinkedDirectoryAccessMode>(&mut decls);
    insert_declaration::<SessionDirectorySource>(&mut decls);
    insert_declaration::<ProjectLinkView>(&mut decls);
    insert_declaration::<ProjectLinkInput>(&mut decls);
    insert_declaration::<SessionExtraDirectoryView>(&mut decls);
    insert_declaration::<ProjectLinkValidationViolation>(&mut decls);
    insert_declaration::<ProjectLinksChanged>(&mut decls);
    insert_declaration::<SessionExtraDirectoriesChanged>(&mut decls);
    insert_declaration::<WorkspaceReposChanged>(&mut decls);
    insert_declaration::<LinkedWorktreeRepoInput>(&mut decls);
    insert_declaration::<BundlePreflightRepoSpec>(&mut decls);
    insert_declaration::<BundlePreflightIssueCode>(&mut decls);
    insert_declaration::<BundlePreflightSeverity>(&mut decls);
    insert_declaration::<BundlePreflightIssue>(&mut decls);
    insert_declaration::<BundlePreflightResult>(&mut decls);
    insert_declaration::<WorkspaceRepoMemberStatus>(&mut decls);
    insert_declaration::<BundleDeleteResult>(&mut decls);
    insert_declaration::<AgentListedSession>(&mut decls);
    insert_declaration::<AgentSessionListPage>(&mut decls);
    insert_declaration::<AgentSessionMode>(&mut decls);
    insert_declaration::<AgentSessionConfigChoice>(&mut decls);
    insert_declaration::<AgentPreparedSessionSnapshot>(&mut decls);
    insert_declaration::<AgentSessionConfigDependency>(&mut decls);
    insert_declaration::<AgentSessionConfigOption>(&mut decls);
    insert_declaration::<AgentSessionConfigOverride>(&mut decls);
    insert_declaration::<AgentSessionControlsSnapshot>(&mut decls);
    insert_declaration::<AgentAvailableCommand>(&mut decls);
    insert_declaration::<AgentPromptFinished>(&mut decls);
    insert_declaration::<AgentErrorEvent>(&mut decls);
    insert_declaration::<AgentTerminalOutput>(&mut decls);
    insert_declaration::<AgentTerminalSnapshot>(&mut decls);
    insert_declaration::<AgentAutoApproveMode>(&mut decls);
    insert_declaration::<AgentPermissionOptionKind>(&mut decls);
    insert_declaration::<AgentPermissionOption>(&mut decls);
    insert_declaration::<AgentPermissionRequest>(&mut decls);
    insert_declaration::<AgentPermissionResponse>(&mut decls);
    insert_declaration::<AgentElicitationId>(&mut decls);
    insert_declaration::<AgentElicitationRequest>(&mut decls);
    insert_declaration::<AgentElicitationResponse>(&mut decls);
    insert_declaration::<AgentTerminalCreateRequest>(&mut decls);
    insert_declaration::<AgentTerminalEnvVar>(&mut decls);
    insert_declaration::<AgentTerminalOutputSnapshot>(&mut decls);
    insert_declaration::<HostTerminalSnapshot>(&mut decls);
    insert_declaration::<AgentTerminalExit>(&mut decls);
    insert_declaration::<AgentFileReadRequest>(&mut decls);
    insert_declaration::<AgentFileWriteRequest>(&mut decls);
    insert_declaration::<ImportedAgentMessageRole>(&mut decls);
    insert_declaration::<ImportedAgentMessageMetadata>(&mut decls);
    insert_declaration::<ImportedAgentMessage>(&mut decls);
    insert_declaration::<ImportedAgentSession>(&mut decls);
    insert_declaration::<LocalHistorySessionStatus>(&mut decls);
    insert_declaration::<LocalHistoryScanSession>(&mut decls);
    insert_declaration::<LocalHistoryScanFolder>(&mut decls);
    insert_declaration::<LocalHistoryDestination>(&mut decls);
    insert_declaration::<LocalHistoryScanPage>(&mut decls);
    insert_declaration::<LocalHistoryScanProgress>(&mut decls);
    insert_declaration::<LocalHistoryImportSelection>(&mut decls);
    insert_declaration::<LocalHistoryImportResult>(&mut decls);
    insert_declaration::<LocalHistoryImportPhase>(&mut decls);
    insert_declaration::<LocalHistoryImportProgress>(&mut decls);
    insert_declaration::<LocalHistoryImportJobStatus>(&mut decls);
    insert_declaration::<LocalHistoryImportLogEntry>(&mut decls);
    insert_declaration::<LocalHistoryImportJobSnapshot>(&mut decls);
    insert_declaration::<RuntimeSnapshot>(&mut decls);
    insert_declaration::<TurnRole>(&mut decls);
    insert_declaration::<ContextUsageCategory>(&mut decls);
    insert_declaration::<TurnUsage>(&mut decls);
    insert_declaration::<ImageData>(&mut decls);
    insert_declaration::<SubAgentToolCall>(&mut decls);
    insert_declaration::<AgentExecutionStats>(&mut decls);
    insert_declaration::<PlanEntry>(&mut decls);
    insert_declaration::<ContentBlock>(&mut decls);
    insert_declaration::<MessageTurn>(&mut decls);
    insert_declaration::<SessionStats>(&mut decls);
    insert_declaration::<ConversationSummary>(&mut decls);
    insert_declaration::<ConversationDetail>(&mut decls);
    insert_declaration::<AgentPromptCapabilities>(&mut decls);
    insert_declaration::<AuthenticationObservationState>(&mut decls);
    insert_declaration::<AuthenticationMethod>(&mut decls);
    insert_declaration::<AuthenticationSource>(&mut decls);
    insert_declaration::<AcpAuthenticationObservationSnapshot>(&mut decls);
    insert_declaration::<AcpCapabilitySnapshot>(&mut decls);
    insert_declaration::<DeliveryChannel>(&mut decls);
    insert_declaration::<ForkPointStatus>(&mut decls);
    insert_declaration::<ConversationInputBlock>(&mut decls);
    insert_declaration::<InternalPromptBlock>(&mut decls);
    insert_declaration::<CapturedInternalMessage>(&mut decls);
    insert_declaration::<ConversationInputPayload>(&mut decls);
    insert_declaration::<ConversationInputVisibility>(&mut decls);
    insert_declaration::<ContinuationPolicy>(&mut decls);
    insert_declaration::<CollaborationSpaceOrigin>(&mut decls);
    insert_declaration::<ConversationFileRef>(&mut decls);
    insert_declaration::<ConversationInputEvent>(&mut decls);
    insert_declaration::<ConversationInputStatus>(&mut decls);
    insert_declaration::<ConversationInputView>(&mut decls);
    insert_declaration::<ConversationInputSubmission>(&mut decls);
    insert_declaration::<ConversationRelationView>(&mut decls);
    insert_declaration::<ConversationChildSummaryView>(&mut decls);
    insert_declaration::<ConversationRelationKind>(&mut decls);
    insert_declaration::<ConversationRelationVisibility>(&mut decls);
    insert_declaration::<ConversationSteeringDeliveryMode>(&mut decls);
    insert_declaration::<ConversationSteeringEvent>(&mut decls);
    insert_declaration::<ConversationSteeringStatus>(&mut decls);
    insert_declaration::<ConversationSteeringReceipt>(&mut decls);
    insert_declaration::<ConversationLiveFeedbackNote>(&mut decls);
    insert_declaration::<ConversationPlanEntry>(&mut decls);
    insert_declaration::<ConversationFileLocation>(&mut decls);
    insert_declaration::<ConversationToolCallPatch>(&mut decls);
    insert_declaration::<ConversationPermissionRequest>(&mut decls);
    insert_declaration::<ConversationPermissionResponse>(&mut decls);
    insert_declaration::<ConversationQuestionRequest>(&mut decls);
    insert_declaration::<ConversationQuestionResponse>(&mut decls);
    insert_declaration::<ConversationFeedbackRequest>(&mut decls);
    insert_declaration::<ConversationFeedbackResponse>(&mut decls);
    insert_declaration::<ConversationTerminalPatch>(&mut decls);
    insert_declaration::<ConversationUsage>(&mut decls);
    insert_declaration::<ConversationFileChange>(&mut decls);
    insert_declaration::<ConversationFileChangeSummary>(&mut decls);
    insert_declaration::<ConversationTurnErrorKind>(&mut decls);
    insert_declaration::<ConversationError>(&mut decls);
    insert_declaration::<TurnBlockedReason>(&mut decls);
    insert_declaration::<SessionRecoveryStrategy>(&mut decls);
    insert_declaration::<SessionLoadFailureReason>(&mut decls);
    insert_declaration::<ConversationAgentConnectionStatus>(&mut decls);
    insert_declaration::<ConversationDelegation>(&mut decls);
    insert_declaration::<ConversationDelegationResult>(&mut decls);
    insert_declaration::<ConversationDelegationView>(&mut decls);
    insert_declaration::<ConversationArtifactReference>(&mut decls);
    insert_declaration::<ConversationArtifactPreviewReference>(&mut decls);
    insert_declaration::<ConversationWorkflowRef>(&mut decls);
    insert_declaration::<ConversationEvent>(&mut decls);
    insert_declaration::<ConversationEventEnvelope>(&mut decls);
    insert_declaration::<ConversationPermissionView>(&mut decls);
    insert_declaration::<ConversationTerminalView>(&mut decls);
    insert_declaration::<ConversationErrorView>(&mut decls);
    insert_declaration::<ConversationSessionNotice>(&mut decls);
    insert_declaration::<ConversationConnectionStatus>(&mut decls);
    insert_declaration::<ConversationRequestStatus>(&mut decls);
    insert_declaration::<RequestActivity>(&mut decls);
    insert_declaration::<RequestPhase>(&mut decls);
    insert_declaration::<RequestRetry>(&mut decls);
    insert_declaration::<ConversationNoticeAction>(&mut decls);
    insert_declaration::<ConversationTimelineRow>(&mut decls);
    insert_declaration::<TimelineRow>(&mut decls);
    insert_declaration::<TimelineTextStream>(&mut decls);
    insert_declaration::<ConversationRowOp>(&mut decls);
    insert_declaration::<ConversationRowOpBatch>(&mut decls);
    insert_declaration::<ConversationRowPage>(&mut decls);
    insert_declaration::<ConversationRowsSincePage>(&mut decls);
    insert_declaration::<ConversationSessionModes>(&mut decls);
    insert_declaration::<ConversationSessionGoal>(&mut decls);
    insert_declaration::<ConversationPromptSuggestion>(&mut decls);
    insert_declaration::<AsyncTaskUsage>(&mut decls);
    insert_declaration::<AsyncTaskRecord>(&mut decls);
    insert_declaration::<GoalControlReceipt>(&mut decls);
    insert_declaration::<ConversationTimeline>(&mut decls);
    insert_declaration::<ConversationEventsPage>(&mut decls);
    insert_declaration::<ConversationTimelinePage>(&mut decls);
    insert_declaration::<ConversationBundleChecksum>(&mut decls);
    insert_declaration::<ConversationBundleManifest>(&mut decls);
    insert_declaration::<ConversationBundlePayload>(&mut decls);
    insert_declaration::<ConversationExportResult>(&mut decls);
    insert_declaration::<ConversationImportResult>(&mut decls);
    insert_declaration::<ConversationForkContinuity>(&mut decls);
    insert_declaration::<ConversationForkResult>(&mut decls);
    insert_declaration::<DbConversationSummary>(&mut decls);
    insert_declaration::<ConversationActiveBinding>(&mut decls);
    insert_declaration::<ConversationCurrentTurn>(&mut decls);
    insert_declaration::<ConversationPersonaView>(&mut decls);
    insert_declaration::<CollaborationSpaceChangedEvent>(&mut decls);
    insert_declaration::<DbConversationDetail>(&mut decls);
    insert_declaration::<ConversationTurnSnapshot>(&mut decls);
    insert_declaration::<ConversationOutputView>(&mut decls);
    insert_declaration::<OperationId>(&mut decls);
    insert_declaration::<SubscriptionId>(&mut decls);
    insert_declaration::<ConversationId>(&mut decls);
    insert_declaration::<ErrorCode>(&mut decls);
    insert_declaration::<ErrorEnvelope>(&mut decls);
    insert_declaration::<CapabilityId>(&mut decls);
    insert_declaration::<ReachabilityOrigin>(&mut decls);
    insert_declaration::<ServerCapabilities>(&mut decls);
    insert_declaration::<WorkflowDefinition>(&mut decls);
    insert_declaration::<WorkflowStep>(&mut decls);
    insert_declaration::<WorkflowStepSpec>(&mut decls);
    insert_declaration::<AgentStepSpec>(&mut decls);
    insert_declaration::<ApprovalStepSpec>(&mut decls);
    insert_declaration::<NotifyStepSpec>(&mut decls);
    insert_declaration::<SessionStepSpec>(&mut decls);
    insert_declaration::<BotStepSpec>(&mut decls);
    insert_declaration::<GroupStageStepSpec>(&mut decls);
    insert_declaration::<UserGateStepSpec>(&mut decls);
    insert_declaration::<ConditionBranchStepSpec>(&mut decls);
    insert_declaration::<BoundedLoopStepSpec>(&mut decls);
    insert_declaration::<WaitForEventStepSpec>(&mut decls);
    insert_declaration::<OutboxActionKind>(&mut decls);
    insert_declaration::<OutboxActionStepSpec>(&mut decls);
    insert_declaration::<WaitingWorkflowStep>(&mut decls);
    insert_declaration::<EventSourceKind>(&mut decls);
    insert_declaration::<EventTrustLevel>(&mut decls);
    insert_declaration::<MandateOrigin>(&mut decls);
    insert_declaration::<PulseEvalMode>(&mut decls);
    insert_declaration::<EventSourceMeta>(&mut decls);
    insert_declaration::<EventActor>(&mut decls);
    insert_declaration::<ReplyChannelAddress>(&mut decls);
    insert_declaration::<EventTrace>(&mut decls);
    insert_declaration::<EventEnvelope>(&mut decls);
    insert_declaration::<GateFilterCondition>(&mut decls);
    insert_declaration::<GateFilterAst>(&mut decls);
    insert_declaration::<SessionTargetMode>(&mut decls);
    insert_declaration::<PulseWorkspaceIsolation>(&mut decls);
    insert_declaration::<SessionDeliveryStrategy>(&mut decls);
    insert_declaration::<BotConversationScope>(&mut decls);
    insert_declaration::<BotMailboxPolicy>(&mut decls);
    insert_declaration::<GroupMentionOrder>(&mut decls);
    insert_declaration::<GroupDispatchMode>(&mut decls);
    insert_declaration::<UserInteractionKind>(&mut decls);
    insert_declaration::<UserInteractionSeverity>(&mut decls);
    insert_declaration::<ApprovalOptionSpec>(&mut decls);
    insert_declaration::<PulseTargetSpec>(&mut decls);
    insert_declaration::<PulseTemporalSpec>(&mut decls);
    insert_declaration::<PresetOrchestratorKind>(&mut decls);
    insert_declaration::<PulseCallbackKind>(&mut decls);
    insert_declaration::<PulseCallbackSpec>(&mut decls);
    insert_declaration::<PulseTaskLifecycleState>(&mut decls);
    insert_declaration::<PulseTaskKind>(&mut decls);
    insert_declaration::<PulseTaskMeta>(&mut decls);
    insert_declaration::<PulseRuleSpec>(&mut decls);
    insert_declaration::<PulseRuleView>(&mut decls);
    insert_declaration::<PulseDryRunViolation>(&mut decls);
    insert_declaration::<PulseDryRunReport>(&mut decls);
    insert_declaration::<PulseSourceView>(&mut decls);
    insert_declaration::<PulseOutboxEntryView>(&mut decls);
    insert_declaration::<PulseSourceTestResult>(&mut decls);
    insert_declaration::<PulseObservedCandidateView>(&mut decls);
    insert_declaration::<PulseUserInteractionView>(&mut decls);
    insert_declaration::<PulseSubscriptionView>(&mut decls);
    insert_declaration::<PulseEventSchemaView>(&mut decls);
    insert_declaration::<PulseDeckSnapshot>(&mut decls);
    insert_declaration::<CompletionPolicy>(&mut decls);
    insert_declaration::<WorkflowBinding>(&mut decls);
    insert_declaration::<WorkspaceAccess>(&mut decls);
    insert_declaration::<SideEffectClass>(&mut decls);
    insert_declaration::<WorkflowPolicy>(&mut decls);
    insert_declaration::<WorkflowRunStatus>(&mut decls);
    insert_declaration::<DebugRunScope>(&mut decls);
    insert_declaration::<WorkflowStepStatus>(&mut decls);
    insert_declaration::<WorkflowEvent>(&mut decls);
    insert_declaration::<WorkflowReviewDecision>(&mut decls);
    insert_declaration::<WorkflowValidationView>(&mut decls);
    insert_declaration::<WorkflowVersionView>(&mut decls);
    insert_declaration::<WorkflowDefinitionSummary>(&mut decls);
    insert_declaration::<WorkflowRunView>(&mut decls);
    insert_declaration::<WorkflowStepView>(&mut decls);
    insert_declaration::<WorkflowEventRecord>(&mut decls);
    insert_declaration::<ClaimedWorkflowStep>(&mut decls);
    insert_declaration::<SubscriptionRequest>(&mut decls);
    insert_declaration::<SubscriptionResource>(&mut decls);
    insert_declaration::<RemoteEvent>(&mut decls);
    insert_declaration::<SubscriptionSnapshot>(&mut decls);
    insert_declaration::<EventDurability>(&mut decls);
    insert_declaration::<SubscriptionBootstrap>(&mut decls);
    insert_declaration::<BotStatus>(&mut decls);
    insert_declaration::<BotRecord>(&mut decls);
    insert_declaration::<CreateBotRequest>(&mut decls);
    insert_declaration::<UpdateBotRequest>(&mut decls);
    insert_declaration::<BotHomeFileEntry>(&mut decls);
    insert_declaration::<BotHomeFileContent>(&mut decls);
    insert_declaration::<BotItemStatus>(&mut decls);
    insert_declaration::<BotItemPriority>(&mut decls);
    insert_declaration::<BotItemSourceKind>(&mut decls);
    insert_declaration::<BotItemRecord>(&mut decls);
    insert_declaration::<CreateBotItemRequest>(&mut decls);
    insert_declaration::<UpdateBotItemRequest>(&mut decls);
    insert_declaration::<ResolveNeedsYouRequest>(&mut decls);
    insert_declaration::<BotWorkerStatus>(&mut decls);
    insert_declaration::<BotWorktreeStrategy>(&mut decls);
    insert_declaration::<BotWorkerCompletionWake>(&mut decls);
    insert_declaration::<BotWorkerRunRecord>(&mut decls);
    insert_declaration::<DispatchWorkerRequest>(&mut decls);
    insert_declaration::<WorkerTransferResult>(&mut decls);
    insert_declaration::<SessionHandToBotResult>(&mut decls);
    insert_declaration::<ConnectorAuthKind>(&mut decls);
    insert_declaration::<ConnectorAccountStatus>(&mut decls);
    insert_declaration::<ConnectorAccountRecord>(&mut decls);
    insert_declaration::<ConnectorOwnerKind>(&mut decls);
    insert_declaration::<ConnectorBindingKind>(&mut decls);
    insert_declaration::<WhoCanAskPolicy>(&mut decls);
    insert_declaration::<WhoCanAskConfig>(&mut decls);
    insert_declaration::<BotInteractionOriginKind>(&mut decls);
    insert_declaration::<BotInteractionOrigin>(&mut decls);
    insert_declaration::<GroupInteractiveCardsSnapshot>(&mut decls);
    insert_declaration::<BotConnectorBindingRecord>(&mut decls);
    insert_declaration::<BotConnectorOffer>(&mut decls);
    insert_declaration::<BotConnectorOfferRecord>(&mut decls);
    insert_declaration::<BotConnectorOfferDecisionResult>(&mut decls);
    insert_declaration::<ConnectorOAuthSessionStatus>(&mut decls);
    insert_declaration::<ConnectorSetupStartRequest>(&mut decls);
    insert_declaration::<ConnectorSetupStartResponse>(&mut decls);
    insert_declaration::<ConnectorOAuthStartRequest>(&mut decls);
    insert_declaration::<ConnectorOAuthStartResponse>(&mut decls);
    insert_declaration::<ConnectorOAuthStatusResponse>(&mut decls);
    insert_declaration::<ConnectorTokenConnectRequest>(&mut decls);
    insert_declaration::<ConnectorTokenConnectResponse>(&mut decls);
    insert_declaration::<ConnectorProviderProbeRequest>(&mut decls);
    insert_declaration::<ConnectorProviderProbeResponse>(&mut decls);
    insert_declaration::<ConnectorQuickConnectRequest>(&mut decls);
    insert_declaration::<ConnectorQuickConnectResponse>(&mut decls);
    insert_declaration::<GoogleSetupMode>(&mut decls);
    insert_declaration::<GoogleSetupRunState>(&mut decls);
    insert_declaration::<GoogleSetupStep>(&mut decls);
    insert_declaration::<GoogleSetupStepStatus>(&mut decls);
    insert_declaration::<GoogleSetupActor>(&mut decls);
    insert_declaration::<GoogleAccountKind>(&mut decls);
    insert_declaration::<GoogleSetupCardKind>(&mut decls);
    insert_declaration::<GoogleSetupStepEntry>(&mut decls);
    insert_declaration::<GoogleSetupAccountOption>(&mut decls);
    insert_declaration::<GoogleSetupAnswerRecord>(&mut decls);
    insert_declaration::<GoogleSetupCardEntry>(&mut decls);
    insert_declaration::<GoogleServiceReadinessState>(&mut decls);
    insert_declaration::<GoogleServiceReadiness>(&mut decls);
    insert_declaration::<GoogleSetupBlockerKind>(&mut decls);
    insert_declaration::<GoogleSetupBlockerActionKind>(&mut decls);
    insert_declaration::<GoogleSetupBlocker>(&mut decls);
    insert_declaration::<GoogleSetupRunRecord>(&mut decls);
    insert_declaration::<GoogleSetupSnapshot>(&mut decls);
    insert_declaration::<GoogleSetupStartRequest>(&mut decls);
    insert_declaration::<GoogleSetupAnswerRequest>(&mut decls);
    insert_declaration::<GoogleSetupStopRequest>(&mut decls);
    insert_declaration::<GoogleSetupImportKeyRequest>(&mut decls);
    insert_declaration::<GoogleSetupImportKeyResponse>(&mut decls);
    insert_declaration::<GoogleSetupStartOAuthRequest>(&mut decls);
    insert_declaration::<MemoryTidyRunStatus>(&mut decls);
    insert_declaration::<MemoryTidyDiffSummary>(&mut decls);
    insert_declaration::<MemoryTidyRunRecord>(&mut decls);
    insert_declaration::<MemoryReaddGuardEntry>(&mut decls);
    insert_declaration::<BotMemorySnapshot>(&mut decls);
    insert_declaration::<BotAutomationRecord>(&mut decls);
    insert_declaration::<GroupGovernanceMode>(&mut decls);
    insert_declaration::<GroupMemberRole>(&mut decls);
    insert_declaration::<GroupSpaceV2Record>(&mut decls);
    insert_declaration::<GroupMembershipV2Record>(&mut decls);
    insert_declaration::<GroupMemberUsageSummary>(&mut decls);
    insert_declaration::<GroupUsageSummary>(&mut decls);
    insert_declaration::<WorkspaceTopologyHost>(&mut decls);
    insert_declaration::<WorkspaceTopologyProject>(&mut decls);
    insert_declaration::<WorkspaceTopologyAgent>(&mut decls);
    insert_declaration::<WorkspaceTopologySnapshot>(&mut decls);
    insert_declaration::<BotHostEvent>(&mut decls);
    insert_declaration::<BotChatEnsureResult>(&mut decls);
    insert_declaration::<BotChatSendResult>(&mut decls);
    insert_declaration::<BotChatSessionSummary>(&mut decls);
    insert_declaration::<BotMigrationStatusResult>(&mut decls);
    insert_declaration::<GroupChatDispatchedTurn>(&mut decls);
    insert_declaration::<GroupChatSendResult>(&mut decls);
    insert_declaration::<GroupChatSessionEnsureResult>(&mut decls);
    insert_declaration::<GroupChatMessageRecord>(&mut decls);
    insert_declaration::<GroupCharterContent>(&mut decls);
    insert_declaration::<ProjectSummaryEntry>(&mut decls);
    insert_declaration::<ProjectSummariesSnapshot>(&mut decls);
    insert_declaration::<ProjectSummariesEvent>(&mut decls);
    insert_declaration::<CheckpointCompactionReport>(&mut decls);
    insert_declaration::<DatabaseMaintenanceStats>(&mut decls);
    insert_declaration::<DatabaseCompactResult>(&mut decls);
    decls
}

fn insert_declaration<T: TS>(decls: &mut BTreeMap<String, String>) {
    let name = T::ident();
    let declaration = format!("export {}", T::decl().trim());
    let declaration = trim_trailing_line_whitespace(&declaration);
    decls.insert(name, declaration);
}

fn trim_trailing_line_whitespace(content: &str) -> String {
    content
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_declarations(content: &str) -> (String, Vec<Declaration>) {
    let lines: Vec<&str> = content.lines().collect();
    let mut starts: Vec<(usize, String)> = Vec::new();

    for (index, line) in lines.iter().enumerate() {
        if let Some(name) = declaration_name(line) {
            starts.push((index, name.to_string()));
        }
    }

    if starts.is_empty() {
        return (content.trim().to_string(), Vec::new());
    }

    let header = lines[..starts[0].0].join("\n").trim().to_string();
    let mut declarations = Vec::with_capacity(starts.len());

    for i in 0..starts.len() {
        let (start_index, name) = &starts[i];
        let end_index = if i + 1 < starts.len() {
            starts[i + 1].0
        } else {
            lines.len()
        };
        let decl = lines[*start_index..end_index].join("\n").trim().to_string();
        declarations.push(Declaration {
            name: name.clone(),
            content: decl,
        });
    }

    (header, declarations)
}

fn declaration_name(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let rest = trimmed
        .strip_prefix("export type ")
        .or_else(|| trimmed.strip_prefix("export enum "))?;
    let end = rest
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .unwrap_or(rest.len());
    if end == 0 { None } else { Some(&rest[..end]) }
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_types_include_open_agent_identity_contract() {
        let declarations = replacement_declarations();

        for name in [
            "AgentId",
            "AgentSource",
            "AgentLifecycleState",
            "AgentAuthenticationStatus",
            "AgentManagementView",
            "AgentRegistryView",
            "CommunityAcpPresetView",
            "AgentOperationEvent",
        ] {
            assert!(
                declarations.contains_key(name),
                "missing generated declaration {name}"
            );
        }
    }

    #[test]
    fn adding_open_agent_types_is_idempotent_in_one_generation() {
        let existing =
            format!("{HEADER}\n\nexport type AgentKind = \"claude_code\" | \"codex\";\n");

        let once = render_merged_types(&existing);
        let twice = render_merged_types(&once);

        assert_eq!(once, twice);
    }

    #[test]
    fn generation_removes_the_legacy_commit_reminder_prompt_constant() {
        let existing = "export type ResetMode = \"soft\";\n\nexport const DEFAULT_COMMIT_REMINDER_PROMPT =\n  \"legacy\";\n\nexport const DEFAULT_MERGE_COMMIT_MESSAGE_TEMPLATE =\n  \"merge\";\n\nexport type Config = {};\n";

        let generated = render_merged_types(existing);

        assert!(!generated.contains("DEFAULT_COMMIT_REMINDER_PROMPT"));
        assert!(generated.contains("DEFAULT_MERGE_COMMIT_MESSAGE_TEMPLATE"));
    }
}
