import { contextBridge, ipcRenderer, webUtils } from 'electron';

import { HOST_COMMANDS } from '../../../shared/hostCommands';
import {
  DEVELOPER_MODE_CHANGED_EVENT,
  GPU_MODE_CHANGED_EVENT,
  IPC_CHANNELS,
  SIDECAR_EXITED_EVENT,
  SIDECAR_READY_EVENT,
  SIDECAR_RESTARTED_EVENT,
  convertFileSrcToAssetUrl,
  isLocalDesktopWindowLabel,
  isSafeHostApiPath,
  isValidHostCommandName,
  resolveHostCallTimeoutMs,
  toPublicBackendInfo,
  type BootstrapPayload,
  type CachedServerCapabilities,
  type DesktopGpuMode,
  type DesktopUpdateCheckResult,
  type DesktopUpdateDownloadEventPayload,
  type ElectronBackendConnectionInfo,
  type ElectronPublicBackendInfo,
  type HostJsonRequest,
  type HostJsonResponse,
  type HostRpcProxyRequest,
  type HostRpcProxyResponse,
  type HostWsTicketResult,
  type SidecarEffectiveScheme,
  type SidecarProtocolMode,
  type SidecarRuntimeStatus,
  type SidecarStallReport,
} from '../shared/ipcContract';

const ALLOWED_HOST_COMMANDS = new Set<string>(HOST_COMMANDS);
const HOST_PROTOCOL_VERSION = '1.0';
const DEFAULT_HEALTH_PING_TIMEOUT_MS = 5_000;
const DEFAULT_JSON_TIMEOUT_MS = 30_000;
const PLUGIN_ARTIFACT_PREFIX = '/api/v1/plugin-artifacts/';
const LOOPBACK_HOSTS = new Set(['127.0.0.1', 'localhost', '::1', '[::1]']);

type HostPluginArtifactResponse =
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

function resolveSafePluginArtifactPath(
  urlOrPath: unknown,
  connBaseUrl: string
): string | null {
  if (typeof urlOrPath !== 'string') {
    return null;
  }
  const trimmed = urlOrPath.trim();
  if (trimmed.length === 0) {
    return null;
  }
  if (trimmed.startsWith('/')) {
    if (
      !trimmed.startsWith(PLUGIN_ARTIFACT_PREFIX) ||
      !isSafeHostApiPath(trimmed)
    ) {
      return null;
    }
    return trimmed;
  }
  let parsed: URL;
  let connUrl: URL;
  try {
    parsed = new URL(trimmed);
    connUrl = new URL(connBaseUrl);
  } catch {
    return null;
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    return null;
  }
  if (!LOOPBACK_HOSTS.has(parsed.hostname.toLowerCase())) {
    return null;
  }
  if (parsed.port !== connUrl.port) {
    return null;
  }
  if (
    !parsed.pathname.startsWith(PLUGIN_ARTIFACT_PREFIX) ||
    !isSafeHostApiPath(parsed.pathname)
  ) {
    return null;
  }
  return `${parsed.pathname}${parsed.search}`;
}

interface DragDropPosition {
  x: number;
  y: number;
}

type DragDropPayload =
  | { type: 'enter'; paths: string[]; position: DragDropPosition }
  | { type: 'over'; position: DragDropPosition }
  | { type: 'drop'; paths: string[]; position: DragDropPosition }
  | { type: 'leave' };

interface DragDropEvent {
  payload: DragDropPayload;
}

function extractPrivateBackendConnectionInfo(
  payload: unknown
): ElectronBackendConnectionInfo | undefined {
  if (!payload || typeof payload !== 'object') {
    return undefined;
  }
  const candidate =
    'backend' in payload
      ? (payload as { backend?: unknown }).backend
      : payload;
  if (!candidate || typeof candidate !== 'object') {
    return undefined;
  }
  const record = candidate as {
    baseUrl?: unknown;
    wsUrl?: unknown;
    token?: unknown;
    incarnation?: unknown;
    protocolMode?: unknown;
    effectiveScheme?: unknown;
    dataDir?: unknown;
  };
  if (
    typeof record.baseUrl !== 'string' ||
    record.baseUrl.length === 0 ||
    typeof record.token !== 'string' ||
    record.token.length === 0
  ) {
    return undefined;
  }
  const effectiveScheme: SidecarEffectiveScheme =
    record.effectiveScheme === 'https' || record.effectiveScheme === 'http'
      ? record.effectiveScheme
      : record.baseUrl.startsWith('https://')
        ? 'https'
        : 'http';
  const protocolMode: SidecarProtocolMode =
    record.protocolMode === 'h2-tls' ||
    record.protocolMode === 'http1-fallback' ||
    record.protocolMode === 'http1-legacy'
      ? record.protocolMode
      : effectiveScheme === 'https'
        ? 'h2-tls'
        : 'http1-legacy';
  const wsUrl =
    typeof record.wsUrl === 'string' && record.wsUrl.length > 0
      ? record.wsUrl
      : `${record.baseUrl.replace(/^http/i, 'ws').replace(/\/+$/, '')}/api/v1/ws`;
  const incarnation =
    typeof record.incarnation === 'string' ? record.incarnation : '';
  return Object.freeze({
    baseUrl: record.baseUrl.replace(/\/+$/, ''),
    wsUrl,
    token: record.token,
    incarnation,
    protocolMode,
    effectiveScheme,
    ...(typeof record.dataDir === 'string' ? { dataDir: record.dataDir } : {}),
  });
}

function freezePublicBackend(
  backend: ElectronBackendConnectionInfo | undefined
): ElectronPublicBackendInfo | undefined {
  if (!backend) {
    return undefined;
  }
  return Object.freeze(toPublicBackendInfo(backend));
}

function sanitizeEventPayloadForMainWorld(
  eventName: string,
  payload: unknown,
  sanitizedBackend: ElectronPublicBackendInfo | undefined
): unknown {
  if (
    eventName !== SIDECAR_READY_EVENT &&
    eventName !== SIDECAR_RESTARTED_EVENT
  ) {
    return payload;
  }
  if (!payload || typeof payload !== 'object') {
    return payload;
  }
  const record = payload as Record<string, unknown>;
  const next: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(record)) {
    if (key === 'token') {
      continue;
    }
    if (key === 'backend') {
      next.backend = sanitizedBackend ?? null;
    } else {
      next[key] = value;
    }
  }
  if (!('backend' in record) && sanitizedBackend) {
    return {
      ...next,
      ...sanitizedBackend,
    };
  }
  return next;
}

function extractCachedCapabilities(
  payload: unknown
): CachedServerCapabilities | null {
  if (!payload || typeof payload !== 'object') {
    return null;
  }
  const candidate =
    'capabilities' in payload &&
    payload.capabilities &&
    typeof payload.capabilities === 'object' &&
    !Array.isArray(payload.capabilities)
      ? (payload as { capabilities?: unknown }).capabilities
      : payload;
  if (!candidate || typeof candidate !== 'object') {
    return null;
  }
  const record = candidate as Partial<CachedServerCapabilities>;
  if (
    typeof record.protocol_version !== 'string' ||
    typeof record.server_version !== 'string' ||
    typeof record.minimum_client_version !== 'string' ||
    !Array.isArray(record.capabilities)
  ) {
    return null;
  }
  return Object.freeze({
    ...record,
    capabilities: Object.freeze(
      record.capabilities.filter(
        (item): item is string => typeof item === 'string'
      )
    ) as unknown as string[],
  }) as CachedServerCapabilities;
}

const bootstrap = ipcRenderer.sendSync(
  IPC_CHANNELS.BOOTSTRAP_SYNC
) as BootstrapPayload;

const isLocalDesktopWindow = isLocalDesktopWindowLabel(bootstrap.windowLabel);

// Private scoped closure state: `privateBackend` holds the bearer token ONLY
// inside the isolated preload closure and is NEVER exposed on `window.dimoDesktop`.
let privateBackend: ElectronBackendConnectionInfo | undefined =
  isLocalDesktopWindow
    ? extractPrivateBackendConnectionInfo(bootstrap.backend)
    : undefined;
let publicBackend: ElectronPublicBackendInfo | undefined =
  freezePublicBackend(privateBackend);
let currentCapabilities: CachedServerCapabilities | null = isLocalDesktopWindow
  ? extractCachedCapabilities(bootstrap.capabilities)
  : null;
let currentSidecarStatus: SidecarRuntimeStatus =
  bootstrap.sidecarStatus ?? (privateBackend ? 'running' : 'stopped');

const activeDirectCalls = new Map<
  string,
  { controller: AbortController; incarnation: string }
>();

function abortDirectCallsForStaleIncarnation(nextIncarnation?: string): void {
  for (const [id, entry] of Array.from(activeDirectCalls.entries())) {
    if (!nextIncarnation || entry.incarnation !== nextIncarnation) {
      activeDirectCalls.delete(id);
      entry.controller.abort();
    }
  }
}

function updatePrivateBackend(
  next: ElectronBackendConnectionInfo | undefined
): void {
  const prevIncarnation = privateBackend?.incarnation;
  privateBackend = next;
  publicBackend = freezePublicBackend(next);
  if (!next || (prevIncarnation && next.incarnation !== prevIncarnation)) {
    abortDirectCallsForStaleIncarnation(next?.incarnation);
  }
}

function randomOperationId(): string {
  if (
    typeof globalThis.crypto !== 'undefined' &&
    typeof globalThis.crypto.randomUUID === 'function'
  ) {
    return globalThis.crypto.randomUUID();
  }
  return `op-${Date.now()}-${Math.random().toString(36).slice(2, 12)}`;
}

const getBackend = (): ElectronPublicBackendInfo | undefined => publicBackend;
const getCachedCapabilities = (): CachedServerCapabilities | null =>
  currentCapabilities;
const getSidecarStatus = (): SidecarRuntimeStatus => currentSidecarStatus;

let currentGpuMode: DesktopGpuMode = bootstrap.gpuMode ?? 'hardware';
let currentDeveloperMode = Boolean(bootstrap.developerMode);
function applyGpuModeAttribute(mode: DesktopGpuMode): void {
  currentGpuMode = mode;
  if (typeof document !== 'undefined' && document.documentElement) {
    document.documentElement.dataset.gpuMode = mode;
  }
}
applyGpuModeAttribute(currentGpuMode);
if (typeof window !== 'undefined') {
  window.addEventListener(
    'DOMContentLoaded',
    () => {
      applyGpuModeAttribute(currentGpuMode);
    },
    { once: true }
  );
}

const resizeListeners = new Set<() => void>();
ipcRenderer.on(IPC_CHANNELS.WINDOW_RESIZED, () => {
  for (const listener of Array.from(resizeListeners)) {
    try {
      listener();
    } catch (error) {
      console.error('[dimoDesktop] window.onResized listener error:', error);
    }
  }
});

const eventListeners = new Map<string, Set<(payload: unknown) => void>>();
ipcRenderer.on(
  IPC_CHANNELS.EVENTS_MESSAGE,
  (_ipcEvent, message: { event?: string; payload?: unknown } | undefined) => {
    if (!message || typeof message.event !== 'string') {
      return;
    }
    let dispatchPayload: unknown = message.payload;
    if (
      message.event === SIDECAR_READY_EVENT ||
      message.event === SIDECAR_RESTARTED_EVENT
    ) {
      if (isLocalDesktopWindow) {
        const nextBackend = extractPrivateBackendConnectionInfo(
          message.payload
        );
        if (nextBackend) {
          updatePrivateBackend(nextBackend);
          currentSidecarStatus = 'running';
        }
        const nextCapabilities = extractCachedCapabilities(message.payload);
        if (nextCapabilities) {
          currentCapabilities = nextCapabilities;
        } else if (message.event === SIDECAR_RESTARTED_EVENT) {
          currentCapabilities = null;
        }
      }
      dispatchPayload = sanitizeEventPayloadForMainWorld(
        message.event,
        message.payload,
        isLocalDesktopWindow ? publicBackend : undefined
      );
    }
    if (message.event === SIDECAR_EXITED_EVENT) {
      const willRestart = Boolean(
        (message.payload as { willRestart?: unknown } | undefined)?.willRestart
      );
      currentSidecarStatus = willRestart ? 'restarting' : 'stopped';
      currentCapabilities = null;
      // Always clear privateBackend + abort in-flight direct calls on exit
      // (including willRestart: true) so new RPCs park cleanly until
      // SIDECAR_RESTARTED_EVENT installs the replacement backend & incarnation.
      updatePrivateBackend(undefined);
    }
    if (message.event === GPU_MODE_CHANGED_EVENT) {
      const mode = (message.payload as { mode?: unknown } | undefined)?.mode;
      if (mode === 'software' || mode === 'hardware') {
        applyGpuModeAttribute(mode);
      }
    }
    if (message.event === DEVELOPER_MODE_CHANGED_EVENT) {
      const enabled = (message.payload as { enabled?: unknown } | undefined)
        ?.enabled;
      if (typeof enabled === 'boolean') {
        currentDeveloperMode = enabled;
      }
    }
    const handlers = eventListeners.get(message.event);
    if (!handlers || handlers.size === 0) {
      return;
    }
    for (const handler of Array.from(handlers)) {
      try {
        handler(dispatchPayload);
      } catch (error) {
        console.error(
          `[dimoDesktop] event listener error for "${message.event}":`,
          error
        );
      }
    }
  }
);

// Private preload -> main channel used only when a trusted OS drop yields native
// file paths via `webUtils.getPathForFile`. Never exposed on `window.dimoDesktop`.
const INTERNAL_FS_AUTHORIZE_DROPPED_PATHS_CHANNEL =
  'dimo:fs:authorizeDroppedPaths';

const dragDropListeners = new Set<(event: DragDropEvent) => void>();
let dragDropWired = false;
let dragDepth = 0;
let pendingDropEvent: DragEvent | null = null;

function extractFilePaths(dataTransfer: DataTransfer | null): string[] {
  if (!dataTransfer || !dataTransfer.files || dataTransfer.files.length === 0) {
    return [];
  }
  const paths: string[] = [];
  for (let i = 0; i < dataTransfer.files.length; i += 1) {
    const file = dataTransfer.files.item(i);
    if (!file) continue;
    try {
      const filePath = webUtils.getPathForFile(file);
      if (filePath) {
        paths.push(filePath);
      }
    } catch {
      // Ignore virtual drag items without a local filesystem path.
    }
  }
  return paths;
}

function dispatchDragDrop(payload: DragDropPayload): void {
  const event: DragDropEvent = { payload };
  for (const listener of Array.from(dragDropListeners)) {
    try {
      listener(event);
    } catch (error) {
      console.error('[dimoDesktop] onDragDropEvent listener error:', error);
    }
  }
}

const handleWindowDragEnter = (event: DragEvent): void => {
  if (!event.dataTransfer?.types?.includes('Files')) {
    return;
  }
  event.preventDefault();
  dragDepth += 1;
  if (dragDepth === 1) {
    dispatchDragDrop({
      type: 'enter',
      paths: extractFilePaths(event.dataTransfer),
      position: { x: event.clientX, y: event.clientY },
    });
  }
};

const handleWindowDragOver = (event: DragEvent): void => {
  if (!event.dataTransfer?.types?.includes('Files')) {
    return;
  }
  event.preventDefault();
  dispatchDragDrop({
    type: 'over',
    position: { x: event.clientX, y: event.clientY },
  });
};

const handleWindowDragLeave = (event: DragEvent): void => {
  if (dragDepth <= 0) {
    return;
  }
  dragDepth -= 1;
  if (dragDepth <= 0) {
    dragDepth = 0;
    dispatchDragDrop({ type: 'leave' });
  } else if (event.relatedTarget === null) {
    dragDepth = 0;
    dispatchDragDrop({ type: 'leave' });
  }
};

const handleDocumentDropCapture = (event: DragEvent): void => {
  if (dragDepth <= 0 && !event.dataTransfer?.types?.includes('Files')) {
    return;
  }
  pendingDropEvent = event;
  // If an inner DOM drop target calls `stopPropagation()`, the bubble-phase
  // `handleWindowDrop` never fires; reset drag state on the next macrotask so
  // global drag overlays never remain stuck open. A microtask would fire
  // between capture and target/bubble listeners on native Chromium UI events.
  setTimeout(() => {
    if (pendingDropEvent !== event) {
      return;
    }
    pendingDropEvent = null;
    if (dragDepth > 0) {
      dragDepth = 0;
      dispatchDragDrop({ type: 'leave' });
    }
  }, 0);
};

const handleWindowDrop = (event: DragEvent): void => {
  if (pendingDropEvent === event) {
    pendingDropEvent = null;
  }
  const wasDragging = dragDepth > 0;
  dragDepth = 0;
  // Skip dispatching a duplicate host drop when a DOM drop target (e.g. the
  // React composer) has already handled and prevented the event, but still
  // emit `leave` if a file drag was active so global drag overlays close cleanly.
  if (event.defaultPrevented) {
    if (wasDragging) {
      dispatchDragDrop({ type: 'leave' });
    }
    return;
  }
  if (!event.dataTransfer?.types?.includes('Files')) {
    if (wasDragging) {
      dispatchDragDrop({ type: 'leave' });
    }
    return;
  }
  event.preventDefault();
  const paths = extractFilePaths(event.dataTransfer);
  if (paths.length > 0) {
    if (event.isTrusted) {
      ipcRenderer.send(INTERNAL_FS_AUTHORIZE_DROPPED_PATHS_CHANNEL, paths);
    }
    dispatchDragDrop({
      type: 'drop',
      paths,
      position: { x: event.clientX, y: event.clientY },
    });
  } else {
    dispatchDragDrop({ type: 'leave' });
  }
};

const handleWindowDragEnd = (): void => {
  pendingDropEvent = null;
  if (dragDepth > 0) {
    dragDepth = 0;
    dispatchDragDrop({ type: 'leave' });
  }
};

function attachDragDropListeners(): void {
  if (dragDropWired || typeof window === 'undefined') {
    return;
  }
  dragDropWired = true;
  dragDepth = 0;
  pendingDropEvent = null;
  window.addEventListener('dragenter', handleWindowDragEnter, true);
  window.addEventListener('dragover', handleWindowDragOver);
  window.addEventListener('dragleave', handleWindowDragLeave, true);
  window.addEventListener('drop', handleWindowDrop);
  window.addEventListener('dragend', handleWindowDragEnd, true);
  if (
    typeof document !== 'undefined' &&
    typeof document.addEventListener === 'function'
  ) {
    document.addEventListener('drop', handleDocumentDropCapture, true);
  }
}

function detachDragDropListeners(): void {
  if (!dragDropWired || typeof window === 'undefined') {
    return;
  }
  dragDropWired = false;
  dragDepth = 0;
  pendingDropEvent = null;
  window.removeEventListener('dragenter', handleWindowDragEnter, true);
  window.removeEventListener('dragover', handleWindowDragOver);
  window.removeEventListener('dragleave', handleWindowDragLeave, true);
  window.removeEventListener('drop', handleWindowDrop);
  window.removeEventListener('dragend', handleWindowDragEnd, true);
  if (
    typeof document !== 'undefined' &&
    typeof document.removeEventListener === 'function'
  ) {
    document.removeEventListener('drop', handleDocumentDropCapture, true);
  }
}

const dimoDesktopBridge = {
  platform: bootstrap.platform,
  systemLocale: bootstrap.systemLocale,
  hostname: bootstrap.hostname,
  isDev: Boolean(bootstrap.isDev),
  isDeveloperMode: (): boolean => currentDeveloperMode,
  get backend(): ElectronPublicBackendInfo | undefined {
    return publicBackend;
  },
  getBackend,
  getCachedCapabilities,
  get sidecarStatus(): SidecarRuntimeStatus {
    return currentSidecarStatus;
  },
  getSidecarStatus,
  restartSidecar: async (): Promise<ElectronPublicBackendInfo> => {
    currentSidecarStatus = 'restarting';
    try {
      const restarted = (await ipcRenderer.invoke(
        IPC_CHANNELS.SIDECAR_MANUAL_RESTART
      )) as ElectronBackendConnectionInfo;
      const normalized = extractPrivateBackendConnectionInfo(restarted);
      if (isLocalDesktopWindow && normalized) {
        updatePrivateBackend(normalized);
        currentCapabilities = null;
        currentSidecarStatus = 'running';
      }
      if (publicBackend) {
        return publicBackend;
      }
      return Object.freeze(toPublicBackendInfo(restarted));
    } catch (error) {
      currentSidecarStatus = privateBackend ? 'running' : 'stopped';
      throw error;
    }
  },
  reportSidecarStall: (
    report?: SidecarStallReport
  ): Promise<{ triggeredRestart: boolean; incarnation?: string }> =>
    ipcRenderer.invoke(IPC_CHANNELS.SIDECAR_REPORT_STALL, {
      ...(report ?? {}),
      incarnation: report?.incarnation ?? privateBackend?.incarnation,
    }),

  getAppVersion: (): Promise<string> =>
    ipcRenderer.invoke(IPC_CHANNELS.APP_VERSION),

  getWindowLabel: (): string => bootstrap.windowLabel,

  window: {
    getLabel: (): Promise<string> => Promise.resolve(bootstrap.windowLabel),
    minimize: (): Promise<void> =>
      ipcRenderer.invoke(IPC_CHANNELS.WINDOW_MINIMIZE),
    toggleMaximize: (): Promise<void> =>
      ipcRenderer.invoke(IPC_CHANNELS.WINDOW_TOGGLE_MAXIMIZE),
    isMaximized: (): Promise<boolean> =>
      ipcRenderer.invoke(IPC_CHANNELS.WINDOW_IS_MAXIMIZED),
    close: (): Promise<void> => ipcRenderer.invoke(IPC_CHANNELS.WINDOW_CLOSE),
    show: (): Promise<void> => ipcRenderer.invoke(IPC_CHANNELS.WINDOW_SHOW),
    hide: (): Promise<void> => ipcRenderer.invoke(IPC_CHANNELS.WINDOW_HIDE),
    setFocus: (): Promise<void> =>
      ipcRenderer.invoke(IPC_CHANNELS.WINDOW_SET_FOCUS),
    setTitle: (title: string): Promise<void> =>
      ipcRenderer.invoke(IPC_CHANNELS.WINDOW_SET_TITLE, title),
    startDragging: (): Promise<void> =>
      ipcRenderer.invoke(IPC_CHANNELS.WINDOW_START_DRAGGING),
    onResized: (callback: () => void): Promise<() => void> => {
      resizeListeners.add(callback);
      return Promise.resolve(() => {
        resizeListeners.delete(callback);
      });
    },
    setZoom: (scale: number): Promise<void> =>
      ipcRenderer.invoke(IPC_CHANNELS.WINDOW_SET_ZOOM, scale),
    onDragDropEvent: (
      callback: (event: DragDropEvent) => void
    ): Promise<() => void> => {
      dragDropListeners.add(callback);
      attachDragDropListeners();
      return Promise.resolve(() => {
        dragDropListeners.delete(callback);
        if (dragDropListeners.size === 0) {
          detachDragDropListeners();
        }
      });
    },
  },

  dialog: {
    open: (options?: Record<string, unknown>): Promise<string | string[] | null> =>
      ipcRenderer.invoke(IPC_CHANNELS.DIALOG_OPEN, options),
    save: (options?: Record<string, unknown>): Promise<string | null> =>
      ipcRenderer.invoke(IPC_CHANNELS.DIALOG_SAVE, options),
  },

  fs: {
    readFile: async (filePath: string): Promise<Uint8Array> => {
      const data = (await ipcRenderer.invoke(
        IPC_CHANNELS.FS_READ_FILE,
        filePath
      )) as Uint8Array | ArrayBuffer;
      return data instanceof Uint8Array ? data : new Uint8Array(data);
    },
    writeFile: (filePath: string, contents: Uint8Array): Promise<void> =>
      ipcRenderer.invoke(IPC_CHANNELS.FS_WRITE_FILE, filePath, contents),
    writeTextFile: (filePath: string, contents: string): Promise<void> =>
      ipcRenderer.invoke(IPC_CHANNELS.FS_WRITE_TEXT_FILE, filePath, contents),
  },

  path: {
    join: (...parts: string[]): Promise<string> =>
      ipcRenderer.invoke(IPC_CHANNELS.PATH_JOIN, parts),
  },

  shell: {
    openExternal: (target: string): Promise<void> =>
      ipcRenderer.invoke(IPC_CHANNELS.SHELL_OPEN_EXTERNAL, target),
  },

  assets: {
    convertFileSrc: (filePath: string, protocol?: string): string =>
      convertFileSrcToAssetUrl(filePath, protocol),
  },

  events: {
    listen: <T = unknown>(
      event: string,
      handler: (payload: T) => void
    ): Promise<() => void> => {
      let set = eventListeners.get(event);
      if (!set) {
        set = new Set();
        eventListeners.set(event, set);
      }
      const wrapped = (payload: unknown) => handler(payload as T);
      set.add(wrapped);
      return Promise.resolve(() => {
        const current = eventListeners.get(event);
        if (!current) return;
        current.delete(wrapped);
        if (current.size === 0) {
          eventListeners.delete(event);
        }
      });
    },
    emit: (event: string, payload?: unknown): Promise<void> =>
      ipcRenderer.invoke(IPC_CHANNELS.EVENTS_EMIT, event, payload),
  },

  updater: {
    check: async (options?: { timeout?: number }) => {
      const result = (await ipcRenderer.invoke(
        IPC_CHANNELS.UPDATER_CHECK,
        options
      )) as DesktopUpdateCheckResult | null;
      if (!result) {
        return null;
      }

      const token = result.token;

      const download = async (
        onEvent: (event: {
          event: 'Started' | 'Progress' | 'Finished';
          data?: { contentLength?: number; chunkLength?: number };
        }) => void
      ): Promise<void> => {
        const listener = (
          _ipcEvent: Electron.IpcRendererEvent,
          payload: DesktopUpdateDownloadEventPayload
        ) => {
          if (!payload || payload.token !== token) {
            return;
          }
          try {
            onEvent({
              event: payload.event,
              ...(payload.data ? { data: payload.data } : {}),
            });
          } catch (error) {
            console.error(
              '[dimoDesktop] updater download event listener error:',
              error
            );
          }
        };

        ipcRenderer.on(IPC_CHANNELS.UPDATER_DOWNLOAD_EVENT, listener);
        try {
          await ipcRenderer.invoke(IPC_CHANNELS.UPDATER_DOWNLOAD, token);
        } finally {
          ipcRenderer.removeListener(
            IPC_CHANNELS.UPDATER_DOWNLOAD_EVENT,
            listener
          );
        }
      };

      const install = (): Promise<void> =>
        ipcRenderer.invoke(IPC_CHANNELS.UPDATER_INSTALL, token);

      const close = (): Promise<void> =>
        ipcRenderer.invoke(IPC_CHANNELS.UPDATER_CLOSE, token);

      return {
        version: result.version,
        body: result.body ?? null,
        date: result.date ?? null,
        download,
        install,
        downloadAndInstall: async (
          onEvent: (event: {
            event: 'Started' | 'Progress' | 'Finished';
            data?: { contentLength?: number; chunkLength?: number };
          }) => void
        ) => {
          await download(onEvent);
          await install();
        },
        close,
      };
    },
    relaunch: (): Promise<void> =>
      ipcRenderer.invoke(IPC_CHANNELS.UPDATER_RELAUNCH),
  },

  desktopToast: {
    setIgnoreMouseEvents: (ignore: boolean): Promise<void> =>
      ipcRenderer.invoke(
        IPC_CHANNELS.DESKTOP_TOAST_SET_IGNORE_MOUSE_EVENTS,
        Boolean(ignore)
      ),
    setContentHeight: (height: number): Promise<void> =>
      ipcRenderer.invoke(
        IPC_CHANNELS.DESKTOP_TOAST_SET_CONTENT_HEIGHT,
        Number(height)
      ),
  },

  hostRpc: {
    call: async (request: HostRpcProxyRequest): Promise<HostRpcProxyResponse> => {
      if (!isLocalDesktopWindow) {
        return {
          ok: false,
          status: 403,
          code: 'forbidden',
          message: 'Direct host RPC is restricted to trusted local windows',
          retryable: false,
        };
      }
      const command = request?.command;
      if (
        !isValidHostCommandName(command) ||
        !ALLOWED_HOST_COMMANDS.has(command)
      ) {
        return {
          ok: false,
          status: 403,
          code: 'forbidden',
          message: `Disallowed host command: ${typeof command === 'string' ? command : '<invalid>'}`,
          retryable: false,
        };
      }
      const conn = privateBackend;
      if (!conn) {
        return {
          ok: false,
          code: 'sidecar_unavailable',
          message: 'dimo-server sidecar is unavailable',
          retryable: true,
        };
      }
      const incarnation = conn.incarnation ?? '';
      if (
        request.incarnation &&
        incarnation &&
        request.incarnation !== incarnation
      ) {
        return {
          ok: false,
          code: 'stale_incarnation',
          message: 'Host RPC targeted a stale sidecar incarnation',
          retryable: true,
          incarnation,
        };
      }

      const controller = new AbortController();
      const trackingId =
        typeof request.requestId === 'string' && request.requestId.length > 0
          ? request.requestId
          : randomOperationId();
      activeDirectCalls.set(trackingId, { controller, incarnation });

      const effectiveTimeoutMs = resolveHostCallTimeoutMs(
        command,
        request.timeoutMs
      );
      let timedOut = false;
      const timer =
        effectiveTimeoutMs !== null
          ? setTimeout(() => {
              timedOut = true;
              controller.abort();
            }, effectiveTimeoutMs)
          : undefined;

      try {
        const response = await fetch(
          `${conn.baseUrl}/api/v1/call/${encodeURIComponent(command)}`,
          {
            method: 'POST',
            headers: {
              Authorization: `Bearer ${conn.token}`,
              'Content-Type': 'application/json',
              'X-Dimo-Protocol-Version': HOST_PROTOCOL_VERSION,
              ...(incarnation ? { 'X-Dimo-Incarnation': incarnation } : {}),
            },
            body: JSON.stringify({
              operation_id: request.operationId || randomOperationId(),
              args:
                request.args && typeof request.args === 'object'
                  ? request.args
                  : {},
            }),
            signal: controller.signal,
          }
        );

        const responseIncarnation =
          response.headers?.get?.('x-dimo-incarnation') || incarnation;
        const bodyText = await response.text();
        if (response.ok) {
          return {
            ok: true,
            status: response.status,
            bodyText,
            incarnation: responseIncarnation,
          };
        }

        let envelope: {
          code?: string;
          message?: string;
          retryable?: boolean;
          operation_id?: string;
          details?: unknown;
        } = {};
        if (bodyText.length > 0) {
          try {
            envelope = JSON.parse(bodyText) as typeof envelope;
          } catch {
            // Preserve stable error envelope if non-JSON body is returned.
          }
        }
        return {
          ok: false,
          status: response.status,
          code: envelope.code ?? 'remote_http_error',
          message:
            envelope.message ?? `Dimo Server returned HTTP ${response.status}`,
          retryable: Boolean(envelope.retryable ?? false),
          operationId: envelope.operation_id,
          details: envelope.details,
          incarnation: responseIncarnation,
        };
      } catch (error) {
        if (timedOut) {
          return {
            ok: false,
            code: 'request_timeout',
            message: `Dimo Server request timed out after ${effectiveTimeoutMs}ms`,
            retryable: true,
            incarnation,
          };
        }
        if (controller.signal.aborted) {
          const stale =
            Boolean(incarnation) &&
            privateBackend?.incarnation !== incarnation;
          return {
            ok: false,
            code: stale ? 'stale_incarnation' : 'request_aborted',
            message: stale
              ? 'Dimo Server sidecar restarted during request'
              : 'Dimo Server request was cancelled',
            retryable: true,
            incarnation,
          };
        }
        return {
          ok: false,
          code: 'network_error',
          message:
            error instanceof Error
              ? error.message
              : String(error ?? 'Network error'),
          retryable: true,
          incarnation,
        };
      } finally {
        if (timer !== undefined) {
          clearTimeout(timer);
        }
        activeDirectCalls.delete(trackingId);
      }
    },

    cancel: (requestId: string): void => {
      if (typeof requestId !== 'string' || requestId.length === 0) {
        return;
      }
      const entry = activeDirectCalls.get(requestId);
      if (entry) {
        activeDirectCalls.delete(requestId);
        entry.controller.abort();
      }
    },

    requestJson: async (request: HostJsonRequest): Promise<HostJsonResponse> => {
      if (!isLocalDesktopWindow) {
        return {
          ok: false,
          status: 403,
          code: 'forbidden',
          message: 'Direct host JSON fetch is restricted to trusted local windows',
          retryable: false,
        };
      }
      if (!isSafeHostApiPath(request?.path)) {
        return {
          ok: false,
          status: 400,
          code: 'bad_request',
          message: 'Host JSON path must be a relative /api/ or /health route',
          retryable: false,
        };
      }
      const conn = privateBackend;
      if (!conn) {
        return {
          ok: false,
          code: 'sidecar_unavailable',
          message: 'dimo-server sidecar is unavailable',
          retryable: true,
        };
      }
      const incarnation = conn.incarnation ?? '';
      if (
        request.incarnation &&
        incarnation &&
        request.incarnation !== incarnation
      ) {
        return {
          ok: false,
          code: 'stale_incarnation',
          message: 'Request targeted a stale sidecar incarnation',
          retryable: true,
          incarnation,
        };
      }
      const controller = new AbortController();
      const trackingId = randomOperationId();
      activeDirectCalls.set(trackingId, { controller, incarnation });
      const timeoutMs =
        typeof request.timeoutMs === 'number' &&
        Number.isFinite(request.timeoutMs) &&
        request.timeoutMs > 0
          ? request.timeoutMs
          : DEFAULT_JSON_TIMEOUT_MS;
      let timedOut = false;
      const timer = setTimeout(() => {
        timedOut = true;
        controller.abort();
      }, timeoutMs);
      try {
        const headers: Record<string, string> = {
          Authorization: `Bearer ${conn.token}`,
          'X-Dimo-Protocol-Version': HOST_PROTOCOL_VERSION,
          ...(incarnation ? { 'X-Dimo-Incarnation': incarnation } : {}),
        };
        const hasBody = request.body !== undefined;
        if (hasBody) {
          headers['Content-Type'] = 'application/json';
        }
        const response = await fetch(`${conn.baseUrl}${request.path}`, {
          method: request.method ?? 'GET',
          headers,
          body: hasBody ? JSON.stringify(request.body) : undefined,
          signal: controller.signal,
        });
        const responseIncarnation =
          response.headers?.get?.('x-dimo-incarnation') || incarnation;
        const bodyText = await response.text();
        if (response.ok) {
          return {
            ok: true,
            status: response.status,
            bodyText,
            incarnation: responseIncarnation,
          };
        }
        let envelope: {
          code?: string;
          message?: string;
          retryable?: boolean;
          details?: unknown;
        } = {};
        if (bodyText.length > 0) {
          try {
            envelope = JSON.parse(bodyText) as typeof envelope;
          } catch {
            // Keep default HTTP error envelope.
          }
        }
        return {
          ok: false,
          status: response.status,
          code: envelope.code ?? 'remote_http_error',
          message:
            envelope.message ?? `Dimo Server returned HTTP ${response.status}`,
          retryable: Boolean(envelope.retryable ?? false),
          details: envelope.details,
          incarnation: responseIncarnation,
        };
      } catch (error) {
        if (timedOut) {
          return {
            ok: false,
            code: 'request_timeout',
            message: `Dimo Server request timed out after ${timeoutMs}ms`,
            retryable: true,
            incarnation,
          };
        }
        if (controller.signal.aborted) {
          const stale =
            Boolean(incarnation) &&
            privateBackend?.incarnation !== incarnation;
          return {
            ok: false,
            code: stale ? 'stale_incarnation' : 'request_aborted',
            message: stale
              ? 'Dimo Server sidecar restarted during request'
              : 'Dimo Server request was cancelled',
            retryable: true,
            incarnation,
          };
        }
        return {
          ok: false,
          code: 'network_error',
          message:
            error instanceof Error
              ? error.message
              : String(error ?? 'Network error'),
          retryable: true,
          incarnation,
        };
      } finally {
        clearTimeout(timer);
        activeDirectCalls.delete(trackingId);
      }
    },

    fetchPluginArtifact: async (
      urlOrPath: string
    ): Promise<HostPluginArtifactResponse> => {
      if (!isLocalDesktopWindow) {
        return {
          ok: false,
          status: 403,
          code: 'forbidden',
          message:
            'Direct plugin artifact fetch is restricted to trusted local windows',
          retryable: false,
        };
      }
      const conn = privateBackend;
      if (!conn) {
        return {
          ok: false,
          code: 'sidecar_unavailable',
          message: 'dimo-server sidecar is unavailable',
          retryable: true,
        };
      }
      const artifactPath = resolveSafePluginArtifactPath(
        urlOrPath,
        conn.baseUrl
      );
      if (!artifactPath) {
        return {
          ok: false,
          status: 400,
          code: 'bad_request',
          message:
            'Plugin artifact URL must target the local sidecar /api/v1/plugin-artifacts/ route',
          retryable: false,
        };
      }
      const incarnation = conn.incarnation ?? '';
      const controller = new AbortController();
      const trackingId = randomOperationId();
      activeDirectCalls.set(trackingId, { controller, incarnation });
      let timedOut = false;
      const timer = setTimeout(() => {
        timedOut = true;
        controller.abort();
      }, DEFAULT_JSON_TIMEOUT_MS);
      try {
        const response = await fetch(`${conn.baseUrl}${artifactPath}`, {
          method: 'GET',
          headers: {
            Authorization: `Bearer ${conn.token}`,
            'X-Dimo-Protocol-Version': HOST_PROTOCOL_VERSION,
            ...(incarnation ? { 'X-Dimo-Incarnation': incarnation } : {}),
          },
          signal: controller.signal,
        });
        const responseIncarnation =
          response.headers?.get?.('x-dimo-incarnation') || incarnation;
        const text = await response.text();
        if (response.ok) {
          const contentType =
            response.headers?.get?.('content-type') ?? undefined;
          return {
            ok: true,
            status: response.status,
            text,
            ...(contentType ? { contentType } : {}),
            incarnation: responseIncarnation,
          };
        }
        return {
          ok: false,
          status: response.status,
          code: 'remote_http_error',
          message: `Plugin artifact fetch failed with HTTP ${response.status}`,
          retryable: response.status >= 500,
          incarnation: responseIncarnation,
        };
      } catch (error) {
        if (timedOut) {
          return {
            ok: false,
            code: 'request_timeout',
            message: `Plugin artifact fetch timed out after ${DEFAULT_JSON_TIMEOUT_MS}ms`,
            retryable: true,
            incarnation,
          };
        }
        if (controller.signal.aborted) {
          return {
            ok: false,
            code: 'request_aborted',
            message: 'Plugin artifact fetch was cancelled',
            retryable: true,
            incarnation,
          };
        }
        return {
          ok: false,
          code: 'network_error',
          message:
            error instanceof Error
              ? error.message
              : String(error ?? 'Network error'),
          retryable: true,
          incarnation,
        };
      } finally {
        clearTimeout(timer);
        activeDirectCalls.delete(trackingId);
      }
    },

    issueWsTicket: async (options?: {
      e2eeSessionId?: string;
    }): Promise<HostWsTicketResult> => {
      if (!isLocalDesktopWindow) {
        throw new Error(
          'WebSocket ticket issuance is restricted to trusted local windows'
        );
      }
      const conn = privateBackend;
      if (!conn) {
        throw new Error('dimo-server sidecar is unavailable');
      }
      const incarnation = conn.incarnation ?? '';
      const response = await fetch(`${conn.baseUrl}/api/v1/auth/ws-ticket`, {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${conn.token}`,
          'Content-Type': 'application/json',
          'X-Dimo-Protocol-Version': HOST_PROTOCOL_VERSION,
          ...(incarnation ? { 'X-Dimo-Incarnation': incarnation } : {}),
        },
        body: JSON.stringify(
          options?.e2eeSessionId
            ? { e2ee_session_id: options.e2eeSessionId }
            : {}
        ),
      });
      if (!response.ok) {
        throw new Error(`WebSocket ticket request failed with HTTP ${response.status}`);
      }
      const payload = (await response.json()) as {
        ticket?: unknown;
        expires_at_ms?: unknown;
        data?: { ticket?: unknown; expires_at_ms?: unknown };
      };
      const ticket =
        typeof payload?.ticket === 'string' && payload.ticket.trim()
          ? payload.ticket.trim()
          : typeof payload?.data?.ticket === 'string' &&
              payload.data.ticket.trim()
            ? payload.data.ticket.trim()
            : '';
      if (!ticket) {
        throw new Error('Host returned an invalid WebSocket ticket payload');
      }
      const expiresAtMs =
        typeof payload?.expires_at_ms === 'number'
          ? payload.expires_at_ms
          : typeof payload?.data?.expires_at_ms === 'number'
            ? payload.data.expires_at_ms
            : undefined;
      return {
        ticket,
        ...(expiresAtMs !== undefined ? { expiresAtMs } : {}),
        incarnation,
      };
    },

    healthPing: async (options?: {
      timeoutMs?: number;
    }): Promise<{ ok: boolean; status?: number; incarnation?: string }> => {
      const conn = privateBackend;
      if (!conn) {
        return { ok: false };
      }
      const timeoutMs =
        typeof options?.timeoutMs === 'number' &&
        Number.isFinite(options.timeoutMs) &&
        options.timeoutMs > 0
          ? options.timeoutMs
          : DEFAULT_HEALTH_PING_TIMEOUT_MS;
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), timeoutMs);
      try {
        const response = await fetch(`${conn.baseUrl}/api/v1/health`, {
          method: 'GET',
          signal: controller.signal,
        });
        let incarnation = conn.incarnation;
        if (response.ok) {
          try {
            const body = (await response.json()) as { incarnation?: unknown };
            if (typeof body?.incarnation === 'string' && body.incarnation) {
              incarnation = body.incarnation;
            }
          } catch {
            // Keep known incarnation if health body is empty/non-JSON.
          }
        }
        return {
          ok: response.ok,
          status: response.status,
          incarnation,
        };
      } catch {
        return { ok: false, incarnation: conn.incarnation };
      } finally {
        clearTimeout(timer);
      }
    },

    capabilities: async (options?: {
      forceRefresh?: boolean;
    }): Promise<CachedServerCapabilities> => {
      if (!options?.forceRefresh && currentCapabilities) {
        return currentCapabilities;
      }
      const conn = privateBackend;
      if (isLocalDesktopWindow && conn) {
        const response = await fetch(`${conn.baseUrl}/api/v1/capabilities`, {
          method: 'GET',
          headers: {
            Authorization: `Bearer ${conn.token}`,
            'Content-Type': 'application/json',
            'X-Dimo-Protocol-Version': HOST_PROTOCOL_VERSION,
          },
        });
        if (!response.ok) {
          throw new Error(
            `Dimo Server capabilities request failed with HTTP ${response.status}`
          );
        }
        const caps = (await response.json()) as CachedServerCapabilities;
        const normalized = extractCachedCapabilities(caps);
        if (normalized) {
          currentCapabilities = normalized;
        }
        return caps;
      }
      const caps = (await ipcRenderer.invoke(
        IPC_CHANNELS.HOST_CAPABILITIES,
        options
      )) as CachedServerCapabilities;
      const normalized = extractCachedCapabilities(caps);
      if (normalized) {
        currentCapabilities = normalized;
      }
      return caps;
    },
  },

  invoke: <T = unknown>(
    cmd: string,
    args?: Record<string, unknown>
  ): Promise<T> =>
    args === undefined
      ? ipcRenderer.invoke(IPC_CHANNELS.SHELL_INVOKE, cmd)
      : ipcRenderer.invoke(IPC_CHANNELS.SHELL_INVOKE, cmd, args),
};

// `contextBridge.exposeInMainWorld` evaluates getters once and freezes the
// snapshot, so after a sidecar auto-restart `window.dimoDesktop.backend` would
// otherwise keep returning the dead port/token. Use `executeInMainWorld` to
// attach a live `backend` getter backed by the proxied `getBackend` function
// while keeping `window.dimoDesktop` frozen and non-configurable.
if (typeof contextBridge.executeInMainWorld === 'function') {
  contextBridge.executeInMainWorld({
    func: (
      bridgeObj: Record<string, unknown>,
      getBackendFn: () => ElectronPublicBackendInfo | undefined,
      getSidecarStatusFn: () => SidecarRuntimeStatus
    ) => {
      const target: Record<string, unknown> = {};
      Object.keys(bridgeObj).forEach((key) => {
        if (key !== 'backend' && key !== 'sidecarStatus') {
          target[key] = bridgeObj[key];
        }
      });
      Object.defineProperty(target, 'backend', {
        get: () => getBackendFn(),
        enumerable: true,
        configurable: false,
      });
      Object.defineProperty(target, 'sidecarStatus', {
        get: () => getSidecarStatusFn(),
        enumerable: true,
        configurable: false,
      });
      Object.freeze(target);
      Object.defineProperty(globalThis, 'dimoDesktop', {
        value: target,
        writable: false,
        enumerable: true,
        configurable: false,
      });
    },
    args: [dimoDesktopBridge, getBackend, getSidecarStatus],
  });
} else {
  contextBridge.exposeInMainWorld('dimoDesktop', dimoDesktopBridge);
}
