//! Plugin manifest and lifecycle domain services.

mod updates;
pub use updates::{
    PluginSourceLock, PluginUpdateCandidate, PluginUpdateResolver, PluginUpdateStatus,
    validate_update_package,
};

mod activation;
mod app_surface;
mod archive;
mod artifact_http;
mod artifact_preview;
mod blob_store;
mod catalog;
mod cli_extensions;
mod collaboration_host;
mod contribution;
mod control_plane;
mod conversation_host;
mod digest;
mod error;
pub mod grants;
mod host_call;
mod host_capability_broker;
mod host_service;
mod language_runtimes;
mod link_watch;
mod manifest;
mod marketplace;
mod native;
mod official_catalog;
mod official_mcp;
mod package;
mod plugin_mcp;
mod preview_host;
mod process_preview_host;
mod provider_catalog;
mod provider_presets;
mod readiness;
mod remote_profiles;
mod runtime;
mod theme;
mod user_confirm;
mod worker_host;
mod worker_http;

pub use activation::{ActivationLease, ActivationManager, PreparedActivation};
pub use app_surface::{
    AppSurfaceDocument, AppSurfaceError, AppSurfaceErrorKind, AppSurfaceIdentity,
    AppSurfaceInvocation, AppSurfaceOpenRequest, PluginAppSurfaceHost,
};
pub use artifact_http::{artifact_origin, rewrite_remote_entry, set_artifact_origin};
pub use artifact_preview::PluginArtifactPreviewService;
pub use catalog::{
    AUTHORING_SAMPLE_PLUGIN_IDS, COMMUNITY_PAGE_SIZE, CatalogListing, CatalogPage,
    CatalogPluginDetail, REPLACED_PLUGIN_IDS, canonical_listing_id, canonical_plugin_id,
    collapse_replaced_official, detail_from_package, fetch_artifact, fetch_catalog, fetch_listing,
    filter_catalog_page, fold_official_listings, is_authoring_sample_plugin_id, is_newer_version,
    listing_from_package, listing_is_authoring_sample, listing_is_retired, listing_matches_query,
    marketplace_archive_suffix, marketplace_listing_url, marketplace_origin,
    marketplace_plugin_ids, marketplace_plugin_slug, official_github_archive_urls,
    official_github_repository_url, origin_kind, package_matches_marketplace,
    prepare_marketplace_page, source_allows_remote_update, successor_plugin_id,
};
pub use cli_extensions::{
    CLI_ALIASES_FILENAME, CLI_EXTENSION_RESOURCE_SCHEMA_VERSION, CliAliasStore,
    CliCommandContribution, CliExtensionBinding, CliExtensionCommandSpec, CliExtensionEntry,
    CliExtensionFlagSpec, CliExtensionFlagType, CliExtensionPositionalSpec, CliExtensionRegistry,
    CliExtensionResolveError, CliExtensionTarget, NamespaceResolution, RESERVED_OFFICIAL_DOMAINS,
    ResolvedCliInvocation, canonical_plugin_key, is_reserved_official_domain,
    is_valid_cli_identifier, is_valid_cli_namespace_syntax, validate_canonical_plugin_key,
    validate_cli_namespace,
};
pub use collaboration_host::{
    CollaborationHost, CollaborationHostError, UnavailableCollaborationHost,
};
pub use contribution::{
    ContributionCatalog, ContributionDescriptor, ContributionKind, ResolvedFileOpener,
};
pub use control_plane::{
    ActivationRecoveryFailure, BundledPluginActivation, ConflictDecision, ImportConflict,
    ImportDisposition, ImportResult, InMemoryPluginRegistry, InstalledPlugin, PluginAuditEvent,
    PluginBusEvent, PluginCommandHandler, PluginControlPlane, PluginEventSubscriptionBatch,
    PluginRegistry, RuntimeInstallation, SYSTEM_BUNDLE_PLUGIN_MANIFESTS, SqlitePluginRegistry,
    SystemBundlePluginManifest, candidate_capability_grants, is_system_bundle_plugin_id,
    resolve_system_bundle_domain_command, system_bundle_plugin_manifest,
    system_bundle_plugin_manifests,
};
pub use conversation_host::{
    PluginConversationCancelInput, PluginConversationCreate, PluginConversationDraftInsert,
    PluginConversationDraftReceipt, PluginConversationDraftToken, PluginConversationEnqueue,
    PluginConversationError, PluginConversationErrorCode, PluginConversationEventPage,
    PluginConversationHost, PluginConversationInputReceipt, PluginConversationPermission,
    PluginConversationQuestion, PluginConversationSteer, PluginConversationSummary,
    PluginConversationTurn, PluginConversationView, UnavailablePluginConversationHost,
};
pub use error::PluginError;
pub use grants::{
    GrantCapability, PermissionManifest, build_isolated_env_snapshot, collect_allowed_env_vars,
    collect_network_grant_patterns, contains_parent_dir_component, is_blocked_ssrf_host,
    is_blocked_ssrf_ip, path_has_component_prefix, url_matches_grant_pattern, validate_network_url,
    validate_no_parent_dir_str,
};
pub use host_call::{
    HOST_CALL_PLUGIN_ID_ENV, HOST_CALL_STATE_FILE_ENV, HOST_CALL_TOKEN_ENV, HOST_CALL_URL_ENV,
    PluginHostCall, PluginHostCallContext, attach_host_call_env, bind_packaged_stdio_paths,
    prepare_plugin_mcp_projection, spawnable_fs_path, strip_mcp_advertisement_fields,
};
pub use host_capability_broker::{
    AgentInvocationHandler, HostCapabilityBroker, PluginToastNotification, subscribe_plugin_toasts,
};
pub use language_runtimes::{
    LanguageRuntimeLock, PLUGIN_WORKER_CPYTHON_VERSION, plugin_worker_cpython_lock,
};
pub use manifest::{
    ActionId, ArtifactIntent, MANIFEST_DIR, MANIFEST_DIRS, PRE_RENAME_MANIFEST_DIR, PluginAction,
    PluginId, PromptBlock, SkillId, ToolId, existing_manifest_path, manifest_candidates,
    manifest_path,
};
pub use marketplace::{
    MarketplaceIndex, MarketplaceListing, archive_digest, default_index_path, load_index,
};
pub use native::{
    FilesystemNativePluginAdapter, NativeAdapterCapabilities, NativeEcosystem, NativePluginAdapter,
    NativePluginDescriptor, NativePluginImportCommand, OfficialCliNativePluginAdapter,
    parse_official_plugin_import_commands,
};
pub use official_catalog::{
    MONOREPO_OFFICIAL_PLUGIN_DIRS, OfficialPluginCatalog, OfficialPluginRecord,
    discover_monorepo_plugin_roots, github_archive_urls_for_repository,
    listings_from_host_official_catalog, merge_host_official_catalog,
    monorepo_official_plugin_root, official_marketplace_origin, official_plugin_catalog,
    official_plugin_category, official_plugin_record,
};
pub use official_mcp::{
    AGENT_TOOLING_MODE_ENV, DELEGATION_MCP_FEATURES, DELEGATION_MCP_NAME,
    DELEGATION_MCP_SPACE_FEATURES, HOST_FAMILY_MCP_STARTUP_TIMEOUT_SEC, HOST_MULTI_AGENT_ID,
    HostDelegationLimits, OfficialMcpBinding, OfficialMcpRuntime, OfficialProductMcpState,
    PluginMcpHeadline, PluginMcpPluginStatus, PluginMcpServerStatus, PluginMcpStatusReport,
    PluginMcpToolStatus, RETIRED_PRODUCT_MCP_NAMES, SESSION_FEAT_ALL, SESSION_FEAT_ASK,
    SESSION_FEAT_FEEDBACK, SESSION_FEAT_SESSION_CONTROL, SESSION_FEAT_SESSIONS, SESSION_MCP_NAME,
    SUPERAGENT_MCP_NAME, WORKFLOW_MCP_NAME, advertised_mcp_tools, agent_supports_cli_first,
    binding_has_delegation_mcp, host_collaboration_mcp_row, host_family_product,
    companion_language_args, host_family_stdio_spec, host_family_stdio_spec_with_exposure, is_product_mcp_name,
    legacy_projected_mcp_server_id, official_product_mcp_name, plugin_mcp_status_report,
    projected_mcp_server_id, resolve_agent_tooling_mode, resolve_mcp_exposure_mode,
    session_feature_arg, session_features_from_config, superagent_mcp_features,
    with_host_collaboration_mcp,
};
pub use package::{
    APP_PANEL_SLOT, APP_TAB_SLOT, AppCommandContribution, AppComposerActionContribution,
    AppComposerSlashContribution, AppKanbanViewContribution, AppPanelContribution,
    AppRailSectionContribution, AppSettingsPageContribution, AppSettingsSectionContribution,
    AppStatusContribution, AppSurfaceContribution, AppTabContribution, AppTimelineCardContribution,
    AppToolbarContribution, CONTRIBUTION_ICONS, CapabilityRequest, FileOpenerContribution,
    FileOpenerTarget, HostServiceContribution, InvocationDefinition, InvocationKind,
    KANBAN_VIEW_SLOT, PackageAppContributions, PackageFormat, PackageSkill, PackageWarning,
    PluginContentDocument, PluginContentIndex, PluginContentItem, PluginDependency,
    PluginEntrypoints, PluginPackage, PluginProductDetail, PluginSource, PluginSourceKind,
    PreviewProcessContribution, PreviewProviderContribution, ProviderImportSourceContribution,
    RemoteModuleRef, RemoteProvisionerContribution, RuntimeContribution, RuntimeInstall,
    SETTINGS_PAGE_SLOT, SETTINGS_SECTION_SLOT, TIMELINE_CARD_SLOT, package_content_digest,
};
pub use plugin_mcp::{PluginMcpAdmission, PluginMcpKind, admit_plugin_mcp};
pub use preview_host::{
    PluginPreviewHost, PluginPreviewHostError, PluginPreviewRequest, PluginPreviewSession,
};
pub use process_preview_host::ExternalProcessPreviewHost;
pub use provider_catalog::{
    CatalogListInput, ProviderCatalogContribution, ProviderCatalogListView,
    ProviderCatalogSourceView, ProviderCatalogSurface, ProviderCatalogTemplate,
    ProviderCatalogTemplateView, aggregate_provider_catalogs,
};
pub use provider_presets::{
    PROVIDER_BIND_CONFIRMATION_TIMEOUT, ProviderBindDecision, ProviderBindPrompts,
    ProviderBindRequest, ProviderPreset, ProviderPresetDraft, ProviderPresetError,
    ProviderPresetErrorCode, ProviderPresetHost, UnavailableProviderPresetHost,
};
pub use readiness::PluginActivation;
pub use remote_profiles::{
    RemoteConnectRequest, RemoteConnectResult, RemoteHostProfile, RemoteHostProfileDraft,
    RemoteProfileError, RemoteProfileErrorCode, RemoteProfileHost, UnavailableRemoteProfileHost,
};
pub use runtime::{
    ContentAddressedRuntimeHost, GlobalRuntimeHost, GlobalRuntimeInstaller,
    PluginWorkerRuntimeProvider, RuntimeProcess, inherited_runtime_environment,
};
pub use user_confirm::{
    DEFAULT_PLUGIN_CONFIRM_TIMEOUT_SECS, MAX_PLUGIN_CONFIRM_TIMEOUT_SECS,
    MIN_PLUGIN_CONFIRM_TIMEOUT_SECS, PendingPluginConfirm, PluginConfirmAnswer, PluginConfirmError,
    PluginConfirmHost, PluginConfirmOption, PluginConfirmOutcome, PluginConfirmPrompts,
    PluginConfirmRequest, UnavailablePluginConfirmHost,
};
pub use worker_host::{
    CapabilityBroker, CapabilityGrant, DenyCapabilityBroker, GrantLimits, HostCapabilityGrant,
    PluginCrash, PluginLogLine, ScopedCapabilityBroker, SharedNodeWorkerHost, WorkerActivation,
    WorkerHost, WorkerHostError, clear_plugin_crashes, is_plugin_quarantined,
    recent_plugin_crashes, recent_plugin_logs, record_plugin_crash, record_plugin_log,
    reset_plugin_quarantine, subscribe_worker_crashes,
};
pub use worker_http::{
    validate_loopback_mcp_url, worker_http_handler, worker_http_mcp_spec_from_endpoint,
};
