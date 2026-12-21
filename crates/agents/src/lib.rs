//! ACP-native agent runtime primitives.
//!
//! This crate is the new product-owned live agent boundary. It intentionally
//! does not depend on Dimo's legacy executor, provider-runtime, `MsgStore`, or
//! `ExecutionProcess` systems.

mod account_session;
pub mod acp_tool_projection;
pub mod acp_transcript;
mod air_contract;
mod antigravity_auth;
mod antigravity_login;
mod antigravity_plan;
pub mod async_tasks;
mod auth_mode;
pub mod auth_status;
pub mod capability;
pub mod checkpoint_ref;
pub mod cli_exposure;
mod codex_auth;
pub mod codex_goal;
pub mod codex_shadow_home;
mod community_acp_presets;
pub mod contribution_capability;
pub mod conversation;
mod cursor_ask;
mod cursor_auth;
pub mod delegation_inject;
pub mod distribution;
pub mod elicitation;
mod end_turn_usage;
pub mod engine;
pub mod error;
pub mod events;
mod ext_question;
pub mod filesystem;
pub mod fork;
mod grok_announcements;
mod grok_ask;
mod grok_mcp;
mod grok_plan;
mod grok_subagent;
mod grok_usage;
pub mod history;
mod host_capabilities;
mod hosted_terminal;
pub mod idle_compaction;
pub mod idle_sweep;
pub mod ids;
pub mod install_planner;
pub mod launch_gate;
pub mod lifecycle;
pub mod local_detection;
mod localized_text;
pub mod managed_toolchain;
pub mod management_boundary;
pub mod management_state;
pub mod manager;
pub mod metadata;
pub mod native_config;
mod native_steering;
pub mod npm_registry;
mod omp_auth;
mod omp_mcp;
pub mod omp_providers;
pub mod operations;
pub mod parsers;
pub mod permissions;
mod pi_commands;
pub mod pi_trust;
pub mod plan_usage;
pub mod profiles;
pub mod rate_limit_recovery;
pub mod registry_client;
pub mod request_status;
pub mod runtime;
mod runtime_temp;
pub mod secret_resolution;
pub mod session;
mod session_bind_metrics;
mod session_config_guard;
mod session_meta;
mod session_notice;
pub mod timeline_images;
pub mod transcript_target;
mod vendor_request_activity;
mod zcode;
pub use session_notice::{
    AGENT_SESSION_NOTICE_KIND, SESSION_CONNECT_ERROR_KIND, SESSION_RECONNECT_PROGRESS_KIND,
    notice_from_diagnostic_payload as session_notice_from_diagnostic,
};
pub mod session_gate;
pub mod shell_flavor;
pub mod skills;
pub mod state;
pub mod stderr_tail;
pub mod terminal;
pub mod user_definition;
pub mod user_environment;

pub use account_session::{
    AccountSessionConfirmation, account_label_from_antigravity_token,
    account_label_from_codex_auth, account_label_from_document, account_session_from_codex_http,
    account_session_from_http, account_still_present, antigravity_cli_token_path,
    antigravity_token_path_with_env, authentication_from_account_command,
    authentication_with_bound_provider, clear_antigravity_account_token,
    extract_codex_access_token, jwt_identity, official_account_present,
    prefer_recorded_account_over_residue, resolve_account_label, resolve_account_label_with_env,
    resolve_antigravity_account_label_with_env, resolve_observed_authentication,
};
pub use antigravity_auth::{
    ANTIGRAVITY_PROVIDER_CONFIG, ANTIGRAVITY_PROVIDER_SETTINGS, AntigravitySyncReport,
    AntigravitySyncStatus, antigravity_native_auth_mode, apply_antigravity_env_policy,
    apply_antigravity_launch_env, recorded_auth_method, resolve_gemini_home,
    resolve_gemini_home_from, sync_antigravity_settings,
};
pub use antigravity_login::{
    AntigravityAccountAction, LOGIN_TIMEOUT as ANTIGRAVITY_LOGIN_TIMEOUT,
    antigravity_account_action, run_antigravity_login, run_antigravity_login_with_progress,
};
pub use antigravity_plan::standard_agy_candidates;
pub use api_types::{
    AgentAuthenticationStatus, AgentId, AgentKind, AgentLifecycleState, UserAgentDistributionKind,
};
pub use async_tasks::{
    ASYNC_TASK_STOP_METHOD, AsyncTaskDelta, AsyncTaskRecord, AsyncTaskUsage,
    apply_async_task_delta, async_task_state_is_terminal, parse_grok_workflow_updated,
};
pub use auth_mode::{
    BuiltInAuthModePolicy, apply_built_in_auth_mode_policy, apply_built_in_launch_argument_policy,
    apply_built_in_launch_argument_policy_for_program, apply_built_in_launch_policy,
    apply_built_in_launch_policy_for_program, apply_pi_native_launch_env, auth_mode_credential_env,
    auth_mode_kind, auto_approve_mode_for_launch, bind_pi_acp_pi_command,
    built_in_auth_mode_policy, built_in_auth_mode_scrubbed_env_keys,
    codex_uses_chatgpt_subscription, headless_account_env, is_non_official_api_url,
    native_uses_custom_endpoint, official_api_url, resolve_built_in_auth_mode,
    resolve_pi_acp_command,
};
pub use auth_status::{
    AUTH_STATUS_DRAFT_REVISION, AcpAuthStatusAdapter, AcpAuthStatusAdapterError,
    AuthenticationMethod, AuthenticationObservation, AuthenticationObservationState,
    AuthenticationSource, ResolvedSessionAuthentication, SessionAuthenticationEvidence,
    resolve_session_authentication_evidence,
};
pub use capability::AcpCapabilityNormalizer;
pub use cli_exposure::{
    CliExposureError, PublishedCliCommand, ShellFamily, export_managed_bun_to_user_environment,
    export_managed_node_to_user_environment, path_is_dimo_toolchain_shim,
    publish_managed_runtime_cli, publish_user_toolchain_commands, published_cli_shim_agent,
    published_cli_shim_target, remove_managed_runtime_cli, remove_orphaned_cli_shims,
    resolve_user_runtime_commands,
};
pub use codex_auth::{
    CODEX_AUTH_MODES, CodexAuthModeProjection, apply_codex_auth_mode, project_codex_auth_mode,
};
pub use codex_goal::{
    CodexGoalMarker, GoalControlReceipt, LEGACY_GOAL_ACTIONS, LEGACY_GOAL_CONTROL_METHOD,
    NEUTRAL_GOAL_CONTROL_METHOD, goal_advertised_control, goal_control_is_out_of_band, goal_marker,
    goal_tool_call_id, init_advertises_goal, next_goal_marker, normalize_goal_snapshot,
    normalize_goal_status, resolve_goal_control, session_info_goal_value,
};
pub use community_acp_presets::{CommunityAcpPreset, bundled_community_acp_presets};
pub use conversation::{
    AcpAuthenticationObservationSnapshot, AcpCapabilitySnapshot, AgentExecutionStats,
    AgentPromptCapabilities, CapturedInternalMessage, CollaborationSpaceOrigin, ContentBlock,
    ConversationAgentConnectionStatus, ConversationBundleChecksum, ConversationBundleManifest,
    ConversationBundlePayload, ConversationDelegation, ConversationDelegationResult,
    ConversationDetail, ConversationError, ConversationErrorView, ConversationEvent,
    ConversationEventEnvelope, ConversationEventsPage, ConversationFeedbackRequest,
    ConversationFeedbackResponse, ConversationFileChange, ConversationFileChangeSummary,
    ConversationFileLocation, ConversationFileRef, ConversationInputBlock, ConversationInputEvent,
    ConversationInputPayload, ConversationInputVisibility, ConversationNoticeAction,
    ConversationPermissionRequest, ConversationPermissionResponse, ConversationPermissionView,
    ConversationPlanEntry, ConversationPromptSuggestion, ConversationQuestionRequest,
    ConversationQuestionResponse, ConversationRelationKind, ConversationRelationVisibility,
    ConversationRowOp, ConversationRowOpBatch, ConversationRowPage, ConversationRowsSincePage,
    ConversationSessionGoal, ConversationSessionModes, ConversationSessionNotice,
    ConversationSteeringDeliveryMode, ConversationSteeringEvent, ConversationSummary,
    ConversationTerminalPatch, ConversationTerminalView, ConversationTimeline,
    ConversationTimelinePage, ConversationTimelineRow, ConversationToolCallPatch,
    ConversationUsage, ConversationWorkflowRef, ImageData, InternalMessageExtraction,
    InternalPromptBlock, MAX_INTERNAL_PROMPT_CONTRIBUTIONS_BYTES, MAX_TIMELINE_PREVIEW_BYTES,
    MessageTurn, SessionLoadFailureReason, SessionRecoveryStrategy, SessionStats, SubAgentToolCall,
    TimelineRow, TimelineTextStream, TurnBlockedReason, TurnRole, TurnUsage, cap_content_blocks,
    cap_json_value, cap_preview_bytes, cap_timeline_preview_fields, cap_timeline_row_for_storage,
    cap_timeline_row_preview_fields, extract_and_strip_internal_messages,
    format_internal_prompt_contributions,
};
pub use cursor_auth::cursor_account_token;
pub use delegation_inject::{
    CompanionCapabilities, CompanionInjection, CompanionInjectionContext, CompanionInjectionList,
    DelegationInjector, InjectedCliEnvironment, InjectedMcpServer, InjectedRemoteMcpServer,
    InjectedRemoteMcpTransport,
};
pub use distribution::current_platform;
pub use elicitation::{AgentElicitationRequest, AgentElicitationResponse};
pub use end_turn_usage::{
    is_unresolved_model_alias, merge_agent_usage, model_id_from_config_options, model_id_from_meta,
    prompt_usage_from_value, usage_from_error_data, usage_from_session_notification_params,
    usage_from_session_update,
};
pub use engine::{
    CROSS_DIRECTORY_SANDBOX_BLOCKED_KIND, CatalogRefreshPolicy, CrossDirectorySandboxBlocked,
    DIMO_CLI_SANDBOX_TRANSPORT_BLOCKED_HINT, DIMO_CLI_SANDBOX_TRANSPORT_BLOCKED_KIND,
    DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER, DimoCliSandboxTransportBlocked,
    build_native_controls_snapshot, bundled_controls_snapshot, catalog_refresh_policy_for_agent,
    cross_directory_sandbox_blocked_diagnostic, detect_codex_cross_directory_sandbox_blocked,
    detect_dimo_cli_sandbox_transport_blocked, dimo_cli_sandbox_transport_blocked_diagnostic,
    is_dimo_cli_sandbox_transport_blocked,
};
pub use error::{AgentError, AgentResult};
pub use events::{
    AgentAvailableCommand, AgentContentBlock, AgentErrorEvent, AgentEvent, AgentEventEnvelope,
    AgentListedSession, AgentPlan, AgentPlanEntry, AgentPreparedSessionSnapshot,
    AgentPromptFinished, AgentSessionConfigChoice, AgentSessionConfigDependency,
    AgentSessionConfigOption, AgentSessionConfigOverride, AgentSessionControlsSnapshot,
    AgentSessionListPage, AgentSessionMode, AgentSteerOutcome, AgentSteerReceipt,
    AgentTerminalOutput, AgentTerminalSnapshot, AgentToolCall, AgentToolCallUpdate, AgentUsage,
    DelegationResultSummary, SessionControlPreferences,
};
pub use filesystem::{AgentFileReadRequest, AgentFileWriteRequest};
pub use fork::{
    ForkPoint, ForkPointStatus, can_name_fork_point_turn, classify_fork_point,
    classify_fork_point_turn, fingerprint_agent_message, resolve_fork_point,
    resolve_fork_point_for_turn,
};
pub use grok_mcp::{mcp_bare_tool_name, unwrap_grok_use_tool};
pub use grok_usage::grok_home_dir;
pub use history::{
    AgentHistoryError, AgentHistorySource, HistoryPathDestination, HistoryScanEntry,
    ImportedAgentMessage, ImportedAgentMessageMetadata, ImportedAgentMessageRole,
    ImportedAgentSession, LocalHistoryDestination, LocalHistoryImportJobSnapshot,
    LocalHistoryImportJobStatus, LocalHistoryImportLogEntry, LocalHistoryImportPhase,
    LocalHistoryImportProgress, LocalHistoryImportResult, LocalHistoryImportSelection,
    LocalHistoryScanFolder, LocalHistoryScanPage, LocalHistoryScanProgress,
    LocalHistoryScanSession, LocalHistorySessionStatus, build_local_history_scan_page,
    configured_history_sources, default_history_sources, history_folder_name,
    import_history_source, load_configured_history_session, match_history_destination,
    merge_history_sources, normalize_history_path, scan_configured_history,
    scan_configured_history_with_progress,
};
pub use idle_sweep::{
    AGENT_IDLE_TTL_ENV, DEFAULT_ELEVATED_CONNECTION_THRESHOLD, DEFAULT_ELEVATED_MEMORY_PERCENT,
    DEFAULT_HIGH_CONNECTION_THRESHOLD, DEFAULT_HIGH_MEMORY_PERCENT,
    DEFAULT_HOT_GROUP_IDLE_TIMEOUT_SECS, DEFAULT_HOT_GROUP_WINDOW_SECS, DEFAULT_IDLE_TIMEOUT_SECS,
    DynamicIdleDecision, DynamicIdlePolicy, ELEVATED_IDLE_TIMEOUT_SECS,
    HIGH_PRESSURE_IDLE_TIMEOUT_SECS, HOT_GROUP_IDLE_TIMEOUT_ENV, HOT_GROUP_WINDOW_ENV,
    IDLE_TIMEOUT_ENV, IdleExtension, IdlePressureLevel, IdlePressureSnapshot,
    hot_group_idle_timeout_from_env, hot_group_window_from_env, idle_timeout_from_env,
    run_dynamic_idle_sweep_once, sample_host_memory_used_percent, touch_interval_from_idle_timeout,
};
pub use ids::{
    AgentConnectionId, AgentElicitationId, AgentPermissionId, AgentPromptId, AgentSessionId,
    AgentTerminalId,
};
pub use install_planner::{
    ArtifactTrust, ArtifactVerification, InstallCandidateSource, InstallEnvironment,
    InstallPlanner, InstallPlanningError, InstallPlanningInput, LockedInstallSource,
    PlannedDistributionKind, PlannedInstallComponent, ResolvedInstallPlan, TofuFingerprint,
    VersionEvidence, apply_component_versions, apply_npx_component_version,
    registry_target_for_built_in_update, verify_artifact_bytes, verify_version_evidence,
};
pub use launch_gate::{
    LaunchComponentEvidence, LaunchGate, LaunchGateError, bind_runtime_executable_env,
    discover_acp_launch_lock_in_dirs, discover_path_acp_launch_lock, launch_program_available,
    launch_program_is_legacy_acp_shim, launch_program_is_vendor_cli, lifecycle_ready_for_path_acp,
    missing_launch_program_error, prefer_path_launch_program, probe_launch_candidate_executable,
    probe_output_indicates_broken_executable, runtime_executable_env_key,
    sanitize_runtime_executable_env, sanitize_runtime_executable_lock_env,
    validate_antigravity_version,
};
pub use lifecycle::{
    BUSY_LIFECYCLE_MESSAGE, ComponentOwnership, LifecycleAction, LifecycleBlockReason,
    LifecycleComponent, LifecycleFacts, LifecyclePlan, LifecycleService,
};
pub use local_detection::{npm_package_name, version_at_least};
pub use localized_text::LocalizedText;
pub use managed_toolchain::{
    MANAGED_BUN_VERSION, MANAGED_NODE_VERSION, MANAGED_UV_VERSION, ManagedBunArtifact,
    ManagedNodeArtifact, ManagedUvArtifact, bun_verified_for_install, managed_bun_archive_name,
    managed_bun_artifact, managed_bun_download_urls, managed_bun_download_urls_for_proxy,
    managed_node_archive_name, managed_node_artifact, managed_node_download_urls,
    managed_node_download_urls_for_proxy, managed_uv_archive_name, managed_uv_artifact,
    managed_uv_download_urls, managed_uv_download_urls_for_proxy, node_verified_for_install,
    uv_verified_for_install,
};
pub use management_boundary::{
    BoundaryError, Clock, InstallInvocation, InstallOutput, InstallRunner, NativeFileMetadata,
    NativeFileMutation, NativeFileSystem, RegistryFetchResponse, RegistryFetcher, SystemClock,
    TokioNativeFileSystem,
};
pub use management_state::{
    AgentManagementSnapshot, ComponentProbeState, ExternalCandidateObservation, ManagementFacts,
    ManagementOperationState, ProbeService, RequiredComponentProbe, VerifiedExternalRuntime,
    installation_is_complete, reduce_management_snapshot,
};
pub use manager::{
    AgentConnectionCommand, AgentConnectionLaunch, AgentConnectionManager,
    AgentConnectionManagerEvent, IdleSweepOptions, ManagedAgentConnectionSnapshot,
    normalize_agent_controls_snapshot,
};
pub use metadata::{
    AgentCapability, agent_capabilities, claude_config_path, codex_auth_path, codex_home,
    mimo_auth_path_from_env, mimo_cache_dir_from_env, mimo_config_path_from_env,
    mimo_native_binding_path, opencode_auth_path, opencode_auth_path_from_env,
    opencode_cache_dir_from_env, opencode_config_dir, opencode_config_dir_from_env,
    opencode_config_path,
};
pub use native_config::{
    ConfigApplyEffect, NativeConfigError, NativeConfigFieldSnapshot, NativeConfigFilePatch,
    NativeConfigFileSnapshot, NativeConfigPatch, NativeConfigProvider, NativeConfigSaveError,
    NativeConfigSaveResult, NativeConfigSnapshot,
};
pub use npm_registry::{
    ExternalChangeVerdict, NpmRegistryHttpFetcher, NpmVerificationOutcome, fetch_npm_latest,
    fetch_npm_node_engine, fetch_npm_package_requirements, is_npm_package_payload_path,
    npm_range_allows, overlay_npx_latest_from_npm, overlay_npx_latest_versions,
    plan_runtime_acp_compatibility_warning, runtime_acp_compatibility_warning, split_npm_spec,
    verify_external_component_change, verify_npm_component_file,
};
pub use omp_auth::{
    OmpCredentialPresence, agent_dir as omp_agent_dir,
    credential_fingerprint as omp_credential_fingerprint,
    credential_presence as omp_credential_presence,
};
pub use operations::{InstallOperationError, InstallOrchestrator, OrchestratorAgentSnapshot};
pub use permissions::{
    AgentAutoApproveMode, AgentPermissionOption, AgentPermissionOptionKind, AgentPermissionRequest,
    AgentPermissionResponse, RemotePermissionIntent, decide_auto_permission_response,
    decide_remote_permission_response, default_highest_permission_mode_for_agent,
    score_highest_permission_mode, select_highest_permission_mode_from_acp,
    select_highest_permission_mode_from_controls,
};
pub use plan_usage::{
    AgentPlanUsage, PlanCredits, PlanProbeContext, PlanUsageResult, PlanUsageUnavailableReason,
    PlanUsageWindow, cached_plan_usage, probe_plan_usage, probe_plan_usage_with,
};
pub use profiles::{
    AccountEvidence, AccountEvidenceKind, AcpAdapterRelation, AuthenticationPrecedence,
    BuiltInProfile, BuiltInProfileCatalog, NativeConfigBinding, NativeConfigField,
    NativeConfigFieldKind, NativeConfigFormat, NativeConfigSurface, ProfileBinaryArtifact,
    ProfileBinaryEntry, ProfileComponent, ProfileDependency, ProfileExternalCandidate, ProfileIcon,
    ProfileInstallSource, ProfileManagementAction, ProfileManagementActionKind,
    ProfileManagementProgram, ProfileRegistryBinding, ProfileTopology, RegistryEntryIdentity,
    acp_adapter_relation, acp_launch_args, acp_launch_args_for_program, candidate_command_matches,
    external_candidate_for_program, native_engine_extra_dirs,
    normalize_acp_launch_args_for_program, profile_delivers_session_mcp, resolve_native_engine_cli,
    resolve_vendor_cli, resolve_vendor_cli_in_extra_dirs, suppressed_registry_built_in_agent_id,
    suppressed_registry_ids_for_built_ins, version_args_for_program,
};
pub use registry_client::{
    OfficialRegistryHttpFetcher, REGISTRY_CONNECT_TIMEOUT, REGISTRY_ICON_FETCH_BUDGET,
    REGISTRY_REFRESH_TIMEOUT, REGISTRY_REQUEST_TIMEOUT, RegistryAddTarget, RegistryAgentEntry,
    RegistryBinaryTarget, RegistryCache, RegistryCacheFreshness, RegistryDistributions,
    RegistryPackageDistribution, RegistrySnapshot, RegistrySnapshotClient, RegistryView,
    parse_registry_distributions_json, sanitize_registry_svg,
};
pub use runtime::{
    AgentPrewarmPool, AgentRuntime, CancelAgentPromptInput, ConnectAgentInput,
    EnsureAgentSessionInput, NoopEventSink, PREWARM_DEFAULT_IDLE_TTL_SECS,
    PREWARM_DEFAULT_MAX_TOTAL_SLOTS, PREWARM_ELEVATED_IDLE_TTL_SECS, PREWARM_MAX_SLOTS_ENV,
    PREWARM_MAX_SLOTS_PER_ENGINE, PREWARM_PRESSURE_IDLE_TTL_SECS, PrewarmPoolConfig,
    PrewarmPoolMetrics, PrewarmSlotKey, ProbeNativeProviderControlsInput,
    RespondAgentElicitationInput, RespondAgentPermissionInput, ResumeAgentSessionInput,
    RuntimeEventSink, RuntimeSnapshot, SendAgentPromptInput, SteerAgentPromptInput,
    canonical_prewarm_engine_id, is_placeholder_acp_session_id, is_prewarm_eligible,
    is_prewarm_eligible_for_launch, is_restorable_acp_session_id, runtime_event_channel,
};
pub use runtime_temp::{
    AgentRuntimeTempSession, agent_runtime_temp_dir, bind_agent_runtime_temp_env,
    prepare_agent_runtime_temp, prepare_agent_runtime_temp_session,
    sweep_stale_agent_runtime_temps,
};
pub use session::{AgentPromptQueue, QueueTransition};
pub use session_gate::{
    SessionBinding, SessionDefaultValidation, SessionGate, SessionGateError, SessionGateInput,
    SessionLaunchAuthorization, SessionLaunchLock, resolve_session_defaults,
    session_launch_rejection_message, validate_session_defaults,
};
pub use shell_flavor::{classify_shell_family, is_bash_like_posix_shell, shell_basename};
pub use skills::{AgentSkillsStrategy, AgentSkillsSurface, skills_surface};
pub use state::{
    AgentConnectionSnapshot, AgentConnectionStatus, AgentPromptSnapshot, AgentPromptStatus,
    AgentSessionSnapshot, AgentSessionStatus,
};
pub use terminal::{
    AgentTerminalCreateRequest, AgentTerminalEnvVar, AgentTerminalExit, AgentTerminalLiveItem,
    AgentTerminalOutputSnapshot, HostTerminalSnapshot, TerminalOutputChunk, TerminalOutputRx,
    TerminalOutputTx, apply_configured_terminal_shell, configured_terminal_shell,
};
pub use timeline_images::{
    TimelineImageBytes, TimelineImageError, read_timeline_image, read_timeline_image_in,
};
pub use user_definition::{UserAgentDefinition, UserAgentInstallTarget};
pub use user_environment::{
    AgentUpdateCheckInput, ObservedUserComponent, PlannedPreflightUpdate,
    UserEnvironmentAdoptDecision, UserEnvironmentLayout, compose_agent_update_check,
    decide_user_environment_adopt, existing_path_satisfies_component, npm_global_install_args,
    npm_global_install_args_with_registry, npm_install_permission_denied,
    npm_install_resource_busy, npm_install_unsupported_node_engine, npm_prefix_is_writable,
    npm_shim_candidates, observed_satisfies_profile, plan_required_components,
    planned_preflight_updates, profile_required_versions, resolve_npm_shim,
};
