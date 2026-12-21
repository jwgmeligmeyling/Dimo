export type DesktopShellKind = 'electron' | 'web';

export interface DesktopDialogFilter {
  name: string;
  extensions: string[];
}

export interface DesktopOpenDialogOptions {
  directory?: boolean;
  multiple?: boolean;
  title?: string;
  defaultPath?: string;
  filters?: DesktopDialogFilter[];
}

export interface DesktopSaveDialogOptions {
  title?: string;
  defaultPath?: string;
  filters?: DesktopDialogFilter[];
}

export interface DesktopDragDropPosition {
  x: number;
  y: number;
}

export type DesktopDragDropPayload =
  | {
      type: 'enter';
      paths: string[];
      position: DesktopDragDropPosition;
    }
  | {
      type: 'over';
      position: DesktopDragDropPosition;
    }
  | {
      type: 'drop';
      paths: string[];
      position: DesktopDragDropPosition;
    }
  | {
      type: 'leave';
    };

export interface DesktopDragDropEvent {
  payload: DesktopDragDropPayload;
}

export interface DesktopUpdateDownloadEvent {
  event: 'Started' | 'Progress' | 'Finished';
  data?: {
    contentLength?: number;
    chunkLength?: number;
  };
}

export interface DesktopUpdateHandle {
  version: string;
  body?: string | null;
  date?: string | null;
  download?: (
    onEvent: (event: DesktopUpdateDownloadEvent) => void
  ) => Promise<void>;
  install?: () => Promise<void>;
  downloadAndInstall: (
    onEvent: (event: DesktopUpdateDownloadEvent) => void
  ) => Promise<void>;
  close?: () => Promise<void>;
}

export interface DesktopShellWindowApi {
  getLabel(): Promise<string>;
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  isMaximized(): Promise<boolean>;
  close(): Promise<void>;
  show(): Promise<void>;
  hide(): Promise<void>;
  setFocus(): Promise<void>;
  setTitle(title: string): Promise<void>;
  startDragging(): Promise<void>;
  onResized(callback: () => void): Promise<() => void>;
  setZoom(scale: number): Promise<void>;
  onDragDropEvent(
    callback: (event: DesktopDragDropEvent) => void
  ): Promise<() => void>;
}

export interface DesktopShellDialogApi {
  open(options?: DesktopOpenDialogOptions): Promise<string | string[] | null>;
  save(options?: DesktopSaveDialogOptions): Promise<string | null>;
}

export interface DesktopShellFsApi {
  readFile(path: string): Promise<Uint8Array>;
  writeFile(path: string, contents: Uint8Array): Promise<void>;
  writeTextFile(path: string, contents: string): Promise<void>;
}

export interface DesktopShellPathApi {
  join(...parts: string[]): Promise<string>;
}

export interface DesktopShellExternalApi {
  openExternal(target: string): Promise<void>;
}

export interface DesktopShellAssetsApi {
  convertFileSrc(filePath: string, protocol?: string): string;
}

export interface DesktopShellEventsApi {
  listen<T = unknown>(
    event: string,
    handler: (payload: T) => void
  ): Promise<() => void>;
  emit(event: string, payload?: unknown): Promise<void>;
}

export interface DesktopShellUpdaterApi {
  check(options?: { timeout?: number }): Promise<DesktopUpdateHandle | null>;
  relaunch(): Promise<void>;
}

export interface DesktopShellDesktopToastApi {
  setIgnoreMouseEvents?: (ignore: boolean) => Promise<void>;
  setContentHeight?: (height: number) => Promise<void>;
}

export interface DesktopShellBridge {
  readonly kind: DesktopShellKind;
  getAppVersion(): Promise<string>;
  getWindowLabel(): string;
  readonly window: DesktopShellWindowApi;
  readonly dialog: DesktopShellDialogApi;
  readonly fs: DesktopShellFsApi;
  readonly path: DesktopShellPathApi;
  readonly shell: DesktopShellExternalApi;
  readonly assets: DesktopShellAssetsApi;
  readonly events: DesktopShellEventsApi;
  readonly updater: DesktopShellUpdaterApi;
  readonly desktopToast?: DesktopShellDesktopToastApi;
  invoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T>;
}

export type ElectronSidecarEffectiveScheme = 'https' | 'http';
export type ElectronSidecarProtocolMode =
  | 'h2-tls'
  | 'http1-fallback'
  | 'http1-legacy';

export interface ElectronBackendConnectionInfo {
  baseUrl: string;
  wsUrl?: string;
  /** Optional for legacy test mocks; real Electron Preload NEVER exposes raw tokens. */
  token?: string;
  incarnation?: string;
  protocolMode?: ElectronSidecarProtocolMode;
  effectiveScheme?: ElectronSidecarEffectiveScheme;
  dataDir?: string;
}

export interface ElectronCachedServerCapabilities {
  protocol_version: string;
  server_version: string;
  minimum_client_version: string;
  capabilities: string[];
  reachability?: Array<{ origin: string; kind: string }>;
  host_id?: string | null;
  name?: string | null;
}

export interface ElectronHostRpcRequest {
  command: string;
  args?: Record<string, unknown>;
  operationId?: string;
  requestId?: string;
  timeoutMs?: number;
  incarnation?: string;
}

export type ElectronHostRpcResponse =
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

export interface ElectronHostJsonRequest {
  path: string;
  method?: string;
  body?: unknown;
  timeoutMs?: number;
  incarnation?: string;
}

export type ElectronHostJsonResponse =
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

export interface ElectronHostWsTicketResult {
  ticket: string;
  expiresAtMs?: number;
  incarnation?: string;
}

export type ElectronHostPluginArtifactResponse =
  | {
      ok: true;
      status: number;
      text: string;
      contentType?: string;
      incarnation?: string;
    }
  | {
      ok: false;
      status?: number;
      code: string;
      message: string;
      retryable: boolean;
      incarnation?: string;
    };

export interface ElectronSidecarStallReport {
  reason?: string;
  inFlightCount?: number;
  silentMs?: number;
  incarnation?: string;
}

export interface ElectronHostRpcBridge {
  call(request: ElectronHostRpcRequest): Promise<ElectronHostRpcResponse>;
  cancel?(requestId: string): void;
  requestJson?(
    request: ElectronHostJsonRequest
  ): Promise<ElectronHostJsonResponse>;
  issueWsTicket?(options?: {
    e2eeSessionId?: string;
  }): Promise<ElectronHostWsTicketResult>;
  healthPing?(options?: {
    timeoutMs?: number;
  }): Promise<{ ok: boolean; status?: number; incarnation?: string }>;
  capabilities?(options?: {
    forceRefresh?: boolean;
  }): Promise<ElectronCachedServerCapabilities>;
  fetchPluginArtifact?(
    urlOrPath: string
  ): Promise<ElectronHostPluginArtifactResponse>;
}

export type ElectronSidecarStatus =
  | 'starting'
  | 'running'
  | 'restarting'
  | 'stopped';

/**
 * Preload API exposed by Electron's `contextBridge.exposeInMainWorld('dimoDesktop', ...)`.
 */
export interface ElectronDesktopBridge {
  readonly platform?: string;
  readonly systemLocale?: string;
  readonly hostname?: string;
  readonly isDev?: boolean;
  isDeveloperMode?: () => boolean;
  readonly backend?: ElectronBackendConnectionInfo;
  getBackend?: () => ElectronBackendConnectionInfo | undefined;
  getCachedCapabilities?: () => ElectronCachedServerCapabilities | null;
  readonly hostRpc?: ElectronHostRpcBridge;
  readonly sidecarStatus?: ElectronSidecarStatus;
  getSidecarStatus?: () => ElectronSidecarStatus;
  restartSidecar?: () => Promise<ElectronBackendConnectionInfo>;
  reportSidecarStall?: (
    report?: ElectronSidecarStallReport
  ) => Promise<{ triggeredRestart: boolean; incarnation?: string }>;
  getAppVersion(): Promise<string>;
  getWindowLabel(): string;
  readonly window: Omit<DesktopShellWindowApi, 'getLabel'> & {
    getLabel?: () => Promise<string>;
  };
  readonly dialog: DesktopShellDialogApi;
  readonly fs: DesktopShellFsApi;
  readonly path: DesktopShellPathApi;
  readonly shell: DesktopShellExternalApi;
  readonly assets: DesktopShellAssetsApi;
  readonly events: DesktopShellEventsApi;
  readonly updater: DesktopShellUpdaterApi;
  readonly desktopToast?: DesktopShellDesktopToastApi;
  invoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T>;
}

declare global {
  interface Window {
    dimoDesktop?: ElectronDesktopBridge;
  }
}
