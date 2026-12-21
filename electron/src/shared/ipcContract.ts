export const DESKTOP_APP_SCHEME = 'dimo-app';
export const DESKTOP_ASSET_SCHEME = 'dimo-asset';
export const DESKTOP_VISUAL_SCHEME = 'dimo-visual';
export const DESKTOP_APP_ORIGIN = `${DESKTOP_APP_SCHEME}://localhost`;
export const DEFAULT_APP_USER_MODEL_ID = 'com.dimo.app';
export const SIDECAR_READY_EVENT = 'sidecar-ready';
export const SIDECAR_EXITED_EVENT = 'sidecar-exited';
export const SIDECAR_RESTARTED_EVENT = 'sidecar-restarted';
export const GPU_MODE_CHANGED_EVENT = 'gpu-mode-changed';
export const DEVELOPER_MODE_CHANGED_EVENT = 'developer-mode-changed';
export const SYSTEM_POWER_RESUMED_EVENT = 'system-power-resumed';
export const ELECTRON_BROWSER_WAKE_TAB_EVENT = 'electron-browser-wake-tab';

export const MAIN_PROCESS_ONLY_EVENTS = new Set<string>([
  SIDECAR_READY_EVENT,
  SIDECAR_EXITED_EVENT,
  SIDECAR_RESTARTED_EVENT,
  GPU_MODE_CHANGED_EVENT,
  DEVELOPER_MODE_CHANGED_EVENT,
  SYSTEM_POWER_RESUMED_EVENT,
  ELECTRON_BROWSER_WAKE_TAB_EVENT,
]);

export function isMainProcessOnlyEvent(eventName: string): boolean {
  return (
    MAIN_PROCESS_ONLY_EVENTS.has(eventName) ||
    eventName.startsWith('sidecar-')
  );
}

export type SidecarRuntimeStatus = 'starting' | 'running' | 'restarting' | 'stopped';
export type DesktopGpuMode = 'hardware' | 'software';
export type SidecarEffectiveScheme = 'https' | 'http';
export type SidecarProtocolMode = 'h2-tls' | 'http1-fallback' | 'http1-legacy';

/**
 * Internal Main <-> Preload connection payload containing the scoped bearer token.
 * Must NEVER be exposed directly onto `window.dimoDesktop` or any Renderer Main World global.
 */
export interface ElectronBackendConnectionInfo {
  baseUrl: string;
  wsUrl?: string;
  token: string;
  incarnation?: string;
  protocolMode?: SidecarProtocolMode;
  effectiveScheme?: SidecarEffectiveScheme;
  dataDir?: string;
}

/**
 * Sanitized Renderer Main World backend metadata exposed via `window.dimoDesktop.backend`
 * and `window.dimoDesktop.getBackend()`. Explicitly omits `token`.
 */
export interface ElectronPublicBackendInfo {
  baseUrl: string;
  wsUrl: string;
  incarnation: string;
  protocolMode: SidecarProtocolMode;
  effectiveScheme: SidecarEffectiveScheme;
  dataDir?: string;
}

export interface CachedServerCapabilities {
  protocol_version: string;
  server_version: string;
  minimum_client_version: string;
  capabilities: string[];
  reachability?: Array<{ origin: string; kind: string }>;
  host_id?: string | null;
  name?: string | null;
}

export interface HostRpcProxyRequest {
  command: string;
  args?: Record<string, unknown>;
  operationId?: string;
  requestId?: string;
  timeoutMs?: number;
  incarnation?: string;
}

export type HostRpcProxyResponse =
  | {
      ok: true;
      status: number;
      bodyText: string;
      incarnation?: string;
    }
  | {
      ok: false;
      status?: number;
      code: string;
      message: string;
      retryable: boolean;
      operationId?: string;
      details?: unknown;
      incarnation?: string;
    };

export interface HostJsonRequest {
  path: string;
  method?: string;
  body?: unknown;
  timeoutMs?: number;
  incarnation?: string;
}

export type HostJsonResponse =
  | {
      ok: true;
      status: number;
      bodyText: string;
      incarnation?: string;
    }
  | {
      ok: false;
      status?: number;
      code: string;
      message: string;
      retryable: boolean;
      details?: unknown;
      incarnation?: string;
    };

export interface HostWsTicketResult {
  ticket: string;
  expiresAtMs?: number;
  incarnation?: string;
}

export interface SidecarStallReport {
  reason?: string;
  inFlightCount?: number;
  silentMs?: number;
  incarnation?: string;
}

export function isValidHostCommandName(command: unknown): command is string {
  return (
    typeof command === 'string' && /^[a-z0-9_]+(\.[a-z0-9_]+)*$/.test(command)
  );
}

export const DEFAULT_HOST_CALL_TIMEOUT_MS = 30_000;

/**
 * Long-running streaming, installation, git network, workspace script, or LLM
 * turn host commands that legitimately exceed the default 30s RPC timeout.
 */
export const HOST_CALL_TIMEOUT_EXEMPT_COMMANDS = new Set<string>([
  // Agent & LLM turns / history imports / installations
  'agent_send_prompt',
  'agent_import_local_history',
  'agent_import_local_history_batch',
  'agent_scan_local_history',
  'agent_management_account_flow',
  'agent_management_apply_update',
  'agent_management_install_version',
  'agent_management_repair',
  'agent_management_rollback',
  'agent_management_run_action',
  'agent_management_uninstall',
  'agent_registry_add_and_install',
  'agent_user_definition_add_and_install',
  'apply_host_upgrade',
  'bot_v2.chat_send',
  'bot_v2.export_bundle',
  'bot_v2.import_bundle',
  'bot_v2.memory_tidy_run',
  'conversation_export',
  'conversation_export_html',
  'conversation_export_markdown',
  'conversation_import',
  'conversation_side_chat_send',
  'conversation_start_turn',
  'enhance_prompt',
  'group_v2.chat_send',
  // Git / workspace network & script operations
  'clone_repo',
  'create_workspace',
  'create_workspace_from_pr',
  'db_optimize',
  'fetch_repo',
  'fetch_workspace',
  'merge_workspace',
  'pull_repo',
  'pull_workspace_branch',
  'push_repo',
  'push_workspace_branch',
  'rebase_back_workspace',
  'rebase_workspace',
  'retry_workspace_initialization',
  'run_archive_script',
  'run_cleanup_script',
  'run_setup_script',
  'start_workspace_dev_server',
  // Tooling, skill, MCP & plugin installation / runtime management
  'codex_poll_device_code',
  'gh_cli_setup',
  'install_github_cli',
  'install_market_skill',
  'install_official_instruction',
  'install_version_control_tools',
  'mcp_install_marketplace_server',
  'mcp_uninstall_server',
  'muse_plugin_install',
  'opencode_plugin_install',
  'plugin_control_gc_runtimes',
  'plugin_control_import',
  'plugin_control_import_cli',
  'plugin_control_install_runtime',
  'plugin_control_rollback',
  'plugin_control_update',
  'plugin_install',
  'plugin_marketplace_install',
  'plugin_uninstall',
  'plugin_update',
  'weixin_check_qrcode',
]);

export function resolveHostCallTimeoutMs(
  command: string,
  explicitTimeoutMs?: number,
  defaultTimeoutMs = DEFAULT_HOST_CALL_TIMEOUT_MS
): number | null {
  if (
    typeof explicitTimeoutMs === 'number' &&
    Number.isFinite(explicitTimeoutMs) &&
    explicitTimeoutMs > 0
  ) {
    return explicitTimeoutMs;
  }
  if (
    command.startsWith('subscribe_') ||
    HOST_CALL_TIMEOUT_EXEMPT_COMMANDS.has(command)
  ) {
    return null;
  }
  return typeof defaultTimeoutMs === 'number' &&
    Number.isFinite(defaultTimeoutMs) &&
    defaultTimeoutMs > 0
    ? defaultTimeoutMs
    : DEFAULT_HOST_CALL_TIMEOUT_MS;
}

export function isSafeHostApiPath(rawPath: unknown): rawPath is string {
  if (typeof rawPath !== 'string' || rawPath.length === 0) {
    return false;
  }
  if (!rawPath.startsWith('/api/') && rawPath !== '/health') {
    return false;
  }
  if (rawPath.startsWith('//') || rawPath.includes('..') || rawPath.includes('\\')) {
    return false;
  }
  return true;
}

export function toPublicBackendInfo(
  info: ElectronBackendConnectionInfo
): ElectronPublicBackendInfo {
  const effectiveScheme: SidecarEffectiveScheme =
    info.effectiveScheme ??
    (info.baseUrl.startsWith('https://') ? 'https' : 'http');
  const wsUrl =
    info.wsUrl ??
    `${info.baseUrl.replace(/^http/i, 'ws').replace(/\/+$/, '')}/api/v1/ws`;
  const protocolMode: SidecarProtocolMode =
    info.protocolMode ??
    (effectiveScheme === 'https' ? 'h2-tls' : 'http1-legacy');
  const incarnation = info.incarnation ?? '';
  return {
    baseUrl: info.baseUrl,
    wsUrl,
    incarnation,
    protocolMode,
    effectiveScheme,
    ...(typeof info.dataDir === 'string' ? { dataDir: info.dataDir } : {}),
  };
}

export interface SidecarReadyPayload {
  backend: ElectronBackendConnectionInfo;
  capabilities?: CachedServerCapabilities | null;
}

export interface SidecarRestartedPayload {
  backend: ElectronBackendConnectionInfo;
  capabilities?: CachedServerCapabilities | null;
  attempt?: number;
}

export interface BootstrapPayload {
  windowLabel: string;
  platform: NodeJS.Platform;
  systemLocale?: string;
  hostname?: string;
  appVersion: string;
  backend: ElectronBackendConnectionInfo | null;
  capabilities?: CachedServerCapabilities | null;
  sidecarStatus?: SidecarRuntimeStatus;
  gpuMode?: DesktopGpuMode;
  developerMode?: boolean;
  isDev?: boolean;
}

export const IPC_CHANNELS = {
  BOOTSTRAP_SYNC: 'dimo:bootstrap:sync',
  APP_VERSION: 'dimo:app:version',
  WINDOW_MINIMIZE: 'dimo:window:minimize',
  WINDOW_TOGGLE_MAXIMIZE: 'dimo:window:toggleMaximize',
  WINDOW_IS_MAXIMIZED: 'dimo:window:isMaximized',
  WINDOW_CLOSE: 'dimo:window:close',
  WINDOW_SHOW: 'dimo:window:show',
  WINDOW_HIDE: 'dimo:window:hide',
  WINDOW_SET_FOCUS: 'dimo:window:setFocus',
  WINDOW_SET_TITLE: 'dimo:window:setTitle',
  WINDOW_START_DRAGGING: 'dimo:window:startDragging',
  WINDOW_SET_ZOOM: 'dimo:window:setZoom',
  WINDOW_RESIZED: 'dimo:window:resized',
  DESKTOP_TOAST_SET_IGNORE_MOUSE_EVENTS: 'dimo:desktopToast:setIgnoreMouseEvents',
  DESKTOP_TOAST_SET_CONTENT_HEIGHT: 'dimo:desktopToast:setContentHeight',
  DIALOG_OPEN: 'dimo:dialog:open',
  DIALOG_SAVE: 'dimo:dialog:save',
  FS_READ_FILE: 'dimo:fs:readFile',
  FS_WRITE_FILE: 'dimo:fs:writeFile',
  FS_WRITE_TEXT_FILE: 'dimo:fs:writeTextFile',
  PATH_JOIN: 'dimo:path:join',
  SHELL_OPEN_EXTERNAL: 'dimo:shell:openExternal',
  EVENTS_EMIT: 'dimo:events:emit',
  EVENTS_MESSAGE: 'dimo:events:message',
  UPDATER_CHECK: 'dimo:updater:check',
  UPDATER_DOWNLOAD: 'dimo:updater:download',
  UPDATER_INSTALL: 'dimo:updater:install',
  UPDATER_CLOSE: 'dimo:updater:close',
  UPDATER_DOWNLOAD_EVENT: 'dimo:updater:downloadEvent',
  UPDATER_RELAUNCH: 'dimo:updater:relaunch',
  SHELL_INVOKE: 'dimo:shell:invoke',
  HOST_CAPABILITIES: 'dimo:host:capabilities',
  SIDECAR_MANUAL_RESTART: 'dimo:sidecar:manualRestart',
  SIDECAR_REPORT_STALL: 'dimo:sidecar:reportStall',
} as const;

export interface DesktopUpdateCheckResult {
  token: string;
  version: string;
  currentVersion: string;
  body?: string | null;
  date?: string | null;
}

export interface DesktopUpdateDownloadEventPayload {
  token: string;
  event: 'Started' | 'Progress' | 'Finished';
  data?: {
    contentLength?: number;
    chunkLength?: number;
  };
}

/**
 * Desktop business commands migrated to `crates/server/src/desktop/routes.rs`
 * and served via `POST /api/v1/desktop/invoke/{command}`.
 */
export const SERVER_DESKTOP_COMMANDS = new Set<string>([
  'plugin_dev_connection',
  'evacuate_user_data_before_update',
  'record_shell_crash',
  // Backup
  'backup_create',
  'backup_inspect',
  'backup_restore_stage',
  'backup_cancel',
  // Web service & device pairing
  'get_web_service_config',
  'update_web_service_config',
  'get_web_server_status',
  'start_web_server',
  'stop_web_server',
  'probe_web_service_port',
  'generate_web_service_token',
  'create_host_device_pairing',
  'list_host_devices',
  'list_host_connect_requests',
  'respond_host_connect_request',
  'revoke_host_device',
  'revoke_account_linked_devices',
  // Host tunnel & custom public origins
  'get_host_tunnel',
  'set_host_tunnel_enabled',
  'check_existing_host_tunnel',
  'select_saved_host_tunnel',
  'start_create_host_tunnel',
  'confirm_create_host_tunnel',
  'cancel_create_host_tunnel',
  'remove_saved_host_tunnel',
  'set_account_relay_lease',
  'reconnect_host_tunnel',
  'list_custom_public_origins',
  'probe_custom_public_origin',
  'add_custom_public_origin',
  'remove_custom_public_origin',
  // Remote desktop proxy
  'remote_desktop_connect',
  'remote_desktop_disconnect',
  'remote_desktop_call',
  'remote_desktop_request_json',
  'restore_host_window',
  'remote_desktop_capabilities',
  'remote_desktop_listen',
  'remote_desktop_subscribe',
  'remote_desktop_cancel_subscription',
  // Host client
  'host_client_status',
  'host_client_discover',
  'host_client_host_updates',
  'host_client_apply_host_update',
  'host_client_connect',
  'host_client_identity',
  'host_client_connect_with_grant',
  'host_client_lookup_beacon',
  'host_client_disconnect',
  'host_client_delete',
  'host_client_set_sync_account',
  'host_client_export_sync_profiles',
  'host_client_merge_sync_profiles',
  'host_client_mark_sync_pushed',
  'host_client_ack_sync_deletes',
  'host_client_ssh_load',
  'host_client_ssh_test',
  'host_client_ssh_provision_start',
  'host_client_ssh_provision_status',
  'host_client_ssh_provision_cancel',
  'host_client_ssh_history_save',
  'host_client_ssh_ensure',
  // Editor & external terminal launchers
  'open_project_in_editor',
  'open_repo_in_editor',
  'open_workspace_in_editor',
  'open_in_editor',
  'open_external_terminal',
]);

/**
 * Commands whose side effects mutate host client window bindings or saved
 * profiles and should broadcast `host-client-changed` across Electron windows.
 */
export const HOST_CLIENT_MUTATING_COMMANDS = new Set<string>([
  'host_client_connect',
  'host_client_connect_with_grant',
  'host_client_disconnect',
  'host_client_delete',
  'host_client_set_sync_account',
  'host_client_merge_sync_profiles',
  'host_client_ssh_history_save',
  'host_client_ssh_ensure',
]);

export interface DesktopToastPayload {
  projectId: string;
  workspaceId: string;
  sessionId: string;
  title: string;
  description: string;
  kind: string;
  durationMs?: number | null;
}

export interface PendingModelRouterImport {
  id: number;
  ticket: string;
  agentId: string | null;
  hostId: string | null;
}

export interface HostClientProfileView {
  id: string;
  name: string;
}

export function hostWindowLabel(profileId: string): string {
  const safe = Array.from(profileId)
    .map((ch) => (/^[A-Za-z0-9_-]$/.test(ch) ? ch : '-'))
    .join('');
  return `host-${safe}`;
}

export function hostSettingsWindowLabel(profileId: string): string {
  return `settings-${hostWindowLabel(profileId)}`;
}

export function isHostWindowLabel(label: string): boolean {
  return label.startsWith('host-') && label.length > 'host-'.length;
}

export function isHostSettingsWindowLabel(label: string): boolean {
  return (
    label.startsWith('settings-') &&
    isHostWindowLabel(label.slice('settings-'.length))
  );
}

export function hostAppWindowLabel(windowLabel: string): string | null {
  if (isHostWindowLabel(windowLabel)) {
    return windowLabel;
  }
  if (isHostSettingsWindowLabel(windowLabel)) {
    return windowLabel.slice('settings-'.length);
  }
  return null;
}

export function hostSettingsWindowForApp(hostLabel: string): string | null {
  if (!isHostWindowLabel(hostLabel)) {
    return null;
  }
  return `settings-${hostLabel}`;
}

export function settingsWindowLabelForCaller(callerLabel: string): string {
  const host = hostAppWindowLabel(callerLabel);
  return host ? `settings-${host}` : 'settings';
}

export function isLocalDesktopWindowLabel(label: string): boolean {
  return label !== 'desktop-toast' && hostAppWindowLabel(label) === null;
}

export function hostWindowTitle(name: string): string {
  const trimmed = name.trim();
  return trimmed.length === 0 ? 'Dimo' : `Dimo — ${trimmed}`;
}

/**
 * Converts a local filesystem path into a `dimo-asset://localhost/...` URL
 * while preserving `/` path separators so relative URLs inside HTML previews
 * resolve naturally under Chromium's standard URL parser.
 */
export function convertFileSrcToAssetUrl(
  filePath: string,
  protocol = DESKTOP_ASSET_SCHEME
): string {
  const scheme = protocol === 'asset' ? DESKTOP_ASSET_SCHEME : protocol;
  let normalized = filePath.trim();
  if (/^\\\\\?\\unc\\/i.test(normalized)) {
    normalized = `\\\\${normalized.slice(8)}`;
  } else if (normalized.startsWith('\\\\?\\')) {
    normalized = normalized.slice(4);
  }

  // UNC path (\\server\share\...)
  if (normalized.startsWith('\\\\')) {
    const rest = normalized.slice(2).replace(/\\/g, '/');
    const segments = rest
      .split('/')
      .filter((segment) => segment.length > 0)
      .map((segment) => encodeURIComponent(segment));
    return `${scheme}://localhost/__unc__/${segments.join('/')}`;
  }

  const slashPath = normalized.replace(/\\/g, '/');
  const rawSegments = slashPath.split('/');
  const encodedSegments: string[] = [];

  for (let i = 0; i < rawSegments.length; i += 1) {
    const segment = rawSegments[i];
    if (segment === '') {
      continue;
    }
    // Preserve Windows drive colon (e.g. `C:`) on the first segment.
    if (encodedSegments.length === 0 && /^[A-Za-z]:$/.test(segment)) {
      encodedSegments.push(segment);
    } else {
      encodedSegments.push(encodeURIComponent(segment));
    }
  }

  return `${scheme}://localhost/${encodedSegments.join('/')}`;
}

/**
 * Reverses `convertFileSrcToAssetUrl` back to a native filesystem path.
 * Returns `null` if the URL does not target `localhost` or contains invalid encoding.
 */
export function decodeAssetUrlPath(
  rawUrl: string,
  platform: NodeJS.Platform = process.platform
): string | null {
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return null;
  }

  if (parsed.hostname.toLowerCase() !== 'localhost') {
    return null;
  }

  const rawSegments = parsed.pathname
    .split('/')
    .filter((segment) => segment.length > 0);
  if (rawSegments.length === 0) {
    return null;
  }

  const decoded: string[] = [];
  for (const segment of rawSegments) {
    try {
      const value = decodeURIComponent(segment);
      if (value.includes('\0')) {
        return null;
      }
      decoded.push(value);
    } catch {
      return null;
    }
  }

  if (decoded[0] === '__unc__') {
    const uncParts = decoded.slice(1);
    if (uncParts.length < 2) {
      return null;
    }
    return `\\\\${uncParts.join('\\')}`;
  }

  if (/^[A-Za-z]:$/.test(decoded[0])) {
    const drive = decoded[0];
    const rest = decoded.slice(1);
    if (platform === 'win32') {
      return `${drive}\\${rest.join('\\')}`;
    }
    return `${drive}/${rest.join('/')}`;
  }

  return `/${decoded.join('/')}`;
}
