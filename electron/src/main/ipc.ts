import os from 'node:os';

import { ipcMain, type IpcMainInvokeEvent } from 'electron';

import {
  DEVELOPER_MODE_CHANGED_EVENT,
  HOST_CLIENT_MUTATING_COMMANDS,
  IPC_CHANNELS,
  SERVER_DESKTOP_COMMANDS,
  hostAppWindowLabel,
  hostWindowLabel,
  isLocalDesktopWindowLabel,
  isMainProcessOnlyEvent,
  type BootstrapPayload,
  type DesktopToastPayload,
  type HostClientProfileView,
  type SidecarStallReport,
} from '../shared/ipcContract';
import type { ElectronBrowserController } from './browser/controller';
import type { NativeTabsRpcClient } from './browser/nativeTabsRpc';
import type { DesktopChromeManager } from './chrome';
import type { DeepLinkManager } from './deeplink';
import { desktopLanguageFromTag } from './desktopLanguage';
import type { DesktopToastManager } from './desktopToast';
import {
  AuthorizedLocalPathRegistry,
  INTERNAL_FS_AUTHORIZE_DROPPED_PATHS_CHANNEL,
  joinLocalPath,
  openExternalTarget,
  readLocalFile,
  revealInFileManager,
  showOpenDialog,
  showSaveDialog,
  writeLocalFile,
  writeLocalTextFile,
  type DesktopOpenDialogOptions,
  type DesktopSaveDialogOptions,
} from './osBridge';
import type { PreviewAssetScope, VisualDocumentStore } from './protocol';
import type { SidecarManager } from './sidecar';
import type { DesktopUpdaterManager } from './updater';
import type { WindowManager } from './windows';

export interface IpcContext {
  appVersion: string;
  systemLocale?: string;
  windows: WindowManager;
  sidecar: SidecarManager;
  assetScope: PreviewAssetScope;
  visualStore?: VisualDocumentStore;
  toast: DesktopToastManager;
  deeplinks: DeepLinkManager;
  chrome: DesktopChromeManager;
  browser: ElectronBrowserController;
  browserRpc: NativeTabsRpcClient;
  updater: DesktopUpdaterManager;
  getGpuMode?: () => 'hardware' | 'software';
  onExitRequested: () => Promise<void>;
}

const HOST_CLIENT_CHANGED_EVENT = 'host-client-changed';

function normalizeOrigin(rawUrl: string | undefined | null): string | null {
  if (!rawUrl || typeof rawUrl !== 'string') {
    return null;
  }
  try {
    const parsed = new URL(rawUrl);
    if (parsed.origin && parsed.origin !== 'null') {
      return parsed.origin.toLowerCase();
    }
    if (parsed.protocol && parsed.host) {
      return `${parsed.protocol}//${parsed.host}`.toLowerCase();
    }
    return null;
  } catch {
    return null;
  }
}

const DESKTOP_TOAST_ALLOWED_SHELL_COMMANDS = new Set<string>([
  'desktop_toast_window_ready',
  'activate_desktop_toast',
  'hide_desktop_toast',
  'set_app_icon',
]);

const LOCAL_HOST_ONLY_SHELL_COMMANDS = new Set<string>([
  'allow_preview_asset_scope',
  'reveal_in_file_manager',
  'take_pending_model_router_import',
  'take_pending_desktop_toast_activation',
  'take_pending_open_files',
  'update_tray_badge',
  'set_ui_language',
  'electron_browser_attach',
  'electron_browser_detach',
  'electron_browser_extensions',
  'electron_browser_capture_thumbnail',
  'electron_browser_bridge_status',
]);

function resolveTrustedDesktopSenderLabel(
  event: Pick<IpcMainInvokeEvent, 'sender' | 'senderFrame'>,
  windows: Pick<
    WindowManager,
    'getRegisteredLabelForWebContents' | 'getAllowedAppOrigin'
  >
): string | null {
  const senderType =
    typeof (event.sender as { getType?: () => string } | undefined)?.getType ===
    'function'
      ? (event.sender as { getType: () => string }).getType()
      : null;
  if (senderType === 'webview') {
    return null;
  }
  const registeredLabel = windows.getRegisteredLabelForWebContents(event.sender);
  if (!registeredLabel) {
    return null;
  }
  const frame = event.senderFrame;
  if (!frame || frame.parent !== null) {
    return null;
  }
  const frameOrigin = normalizeOrigin(frame.url);
  const allowedOrigin = normalizeOrigin(windows.getAllowedAppOrigin());
  if (!frameOrigin || !allowedOrigin || frameOrigin !== allowedOrigin) {
    return null;
  }
  return registeredLabel;
}

export function isTrustedDesktopAppSender(
  event: Pick<IpcMainInvokeEvent, 'sender' | 'senderFrame'>,
  windows: Pick<
    WindowManager,
    'getRegisteredLabelForWebContents' | 'getAllowedAppOrigin'
  >
): boolean {
  const label = resolveTrustedDesktopSenderLabel(event, windows);
  return label !== null && label !== 'desktop-toast';
}

export function isTrustedLocalHostSender(
  event: Pick<IpcMainInvokeEvent, 'sender' | 'senderFrame'>,
  windows: Pick<
    WindowManager,
    'getRegisteredLabelForWebContents' | 'getAllowedAppOrigin'
  >
): boolean {
  const label = resolveTrustedDesktopSenderLabel(event, windows);
  return label !== null && isLocalDesktopWindowLabel(label);
}

function extractHostProfile(value: unknown): HostClientProfileView | null {
  if (typeof value !== 'object' || value === null || !('profile' in value)) {
    return null;
  }
  const profile = (value as { profile?: unknown }).profile;
  if (typeof profile !== 'object' || profile === null) {
    return null;
  }
  const id = (profile as { id?: unknown }).id;
  const name = (profile as { name?: unknown }).name;
  if (typeof id !== 'string' || id.trim().length === 0) {
    return null;
  }
  return {
    id,
    name: typeof name === 'string' ? name : '',
  };
}

function extractToastPayload(
  args?: Record<string, unknown>
): DesktopToastPayload | null {
  const candidate =
    args && typeof args.payload === 'object' && args.payload !== null
      ? (args.payload as Record<string, unknown>)
      : args;
  if (!candidate) {
    return null;
  }
  const projectId =
    typeof candidate.projectId === 'string' ? candidate.projectId : '';
  const workspaceId =
    typeof candidate.workspaceId === 'string' ? candidate.workspaceId : '';
  const sessionId =
    typeof candidate.sessionId === 'string' ? candidate.sessionId : '';
  const title = typeof candidate.title === 'string' ? candidate.title : '';
  const description =
    typeof candidate.description === 'string' ? candidate.description : '';
  const kind =
    candidate.kind === 'error' || candidate.kind === 'success'
      ? candidate.kind
      : 'success';
  const durationMs =
    typeof candidate.durationMs === 'number' ? candidate.durationMs : null;

  return {
    projectId,
    workspaceId,
    sessionId,
    title,
    description,
    kind,
    durationMs,
  };
}

export function registerIpcHandlers(context: IpcContext): void {
  const {
    appVersion,
    windows,
    sidecar,
    assetScope,
    visualStore,
    toast,
    deeplinks,
    chrome,
    browser,
    browserRpc,
    updater,
    getGpuMode,
    onExitRequested,
  } = context;

  ipcMain.on(IPC_CHANNELS.BOOTSTRAP_SYNC, (event) => {
    const windowLabel = windows.getLabelForWebContents(event.sender);
    const registeredLabel = windows.getRegisteredLabelForWebContents(
      event.sender
    );
    const senderType =
      typeof (event.sender as { getType?: () => string } | undefined)?.getType ===
      'function'
        ? (event.sender as { getType: () => string }).getType()
        : null;
    const frame = event.senderFrame;
    const frameAdmitted =
      senderType !== 'webview' &&
      (!frame ||
        (frame.parent === null &&
          (!frame.url ||
            normalizeOrigin(frame.url) ===
              normalizeOrigin(windows.getAllowedAppOrigin()))));
    const includeLocalSidecar =
      frameAdmitted &&
      registeredLabel !== null &&
      isLocalDesktopWindowLabel(registeredLabel);
    const rawHostname = (() => {
      try {
        return os.hostname().trim();
      } catch {
        return '';
      }
    })();
    const payload: BootstrapPayload = {
      windowLabel,
      platform: process.platform,
      systemLocale: context.systemLocale,
      ...(rawHostname ? { hostname: rawHostname } : {}),
      appVersion,
      backend: includeLocalSidecar ? sidecar.getConnectionOrNull() : null,
      capabilities: includeLocalSidecar
        ? sidecar.getCachedCapabilities()
        : null,
      sidecarStatus: sidecar.getStatus(),
      gpuMode: getGpuMode?.() ?? 'hardware',
      developerMode: windows.isDeveloperModeEnabled(),
      isDev: windows.isDevSession(),
    };
    event.returnValue = payload;
  });

  ipcMain.handle(
    IPC_CHANNELS.HOST_CAPABILITIES,
    async (
      event: IpcMainInvokeEvent,
      options?: { forceRefresh?: boolean }
    ) => {
      if (!isTrustedLocalHostSender(event, windows)) {
        throw new Error(
          'Host capabilities proxy is restricted to trusted local windows'
        );
      }
      return sidecar.fetchCapabilities({
        forceRefresh: Boolean(options?.forceRefresh),
      });
    }
  );

  ipcMain.handle(
    IPC_CHANNELS.SIDECAR_MANUAL_RESTART,
    async (event: IpcMainInvokeEvent) => {
      if (!isTrustedLocalHostSender(event, windows)) {
        throw new Error(
          'Sidecar manual restart is restricted to trusted local windows'
        );
      }
      return sidecar.manualRestart();
    }
  );

  ipcMain.handle(
    IPC_CHANNELS.SIDECAR_REPORT_STALL,
    async (event: IpcMainInvokeEvent, report?: SidecarStallReport) => {
      if (!isTrustedLocalHostSender(event, windows)) {
        throw new Error(
          'Sidecar stall reporting is restricted to trusted local windows'
        );
      }
      return sidecar.reportStall(report);
    }
  );

  ipcMain.handle(IPC_CHANNELS.APP_VERSION, () => appVersion);

  // Window controls
  ipcMain.handle(IPC_CHANNELS.WINDOW_MINIMIZE, (event) => {
    windows.getWindowForWebContents(event.sender)?.minimize();
  });

  ipcMain.handle(IPC_CHANNELS.WINDOW_TOGGLE_MAXIMIZE, (event) => {
    const win = windows.getWindowForWebContents(event.sender);
    if (!win) return;
    if (win.isMaximized()) {
      win.unmaximize();
    } else {
      win.maximize();
    }
  });

  ipcMain.handle(IPC_CHANNELS.WINDOW_IS_MAXIMIZED, (event) => {
    return windows.getWindowForWebContents(event.sender)?.isMaximized() ?? false;
  });

  ipcMain.handle(IPC_CHANNELS.WINDOW_CLOSE, (event) => {
    windows.getWindowForWebContents(event.sender)?.close();
  });

  ipcMain.handle(IPC_CHANNELS.WINDOW_SHOW, (event) => {
    const win = windows.getWindowForWebContents(event.sender);
    if (win) {
      windows.showWindow(win);
    }
  });

  ipcMain.handle(IPC_CHANNELS.WINDOW_HIDE, (event) => {
    windows.getWindowForWebContents(event.sender)?.hide();
  });

  ipcMain.handle(IPC_CHANNELS.WINDOW_SET_FOCUS, (event) => {
    const win = windows.getWindowForWebContents(event.sender);
    if (win) {
      windows.focusWindow(win);
    }
  });

  ipcMain.handle(IPC_CHANNELS.WINDOW_SET_TITLE, (event, title: string) => {
    if (typeof title === 'string') {
      windows.getWindowForWebContents(event.sender)?.setTitle(title);
    }
  });

  ipcMain.handle(IPC_CHANNELS.WINDOW_START_DRAGGING, () => {
    // Window dragging in Electron is handled natively via CSS `-webkit-app-region: drag`.
  });

  const authorizedLocalPaths = new AuthorizedLocalPathRegistry();

  const assertTrustedDesktopAppSender = (
    event: Pick<IpcMainInvokeEvent, 'sender' | 'senderFrame'>,
    channelLabel: string
  ): void => {
    if (!isTrustedDesktopAppSender(event, windows)) {
      throw new Error(
        `${channelLabel} is restricted to trusted desktop application windows`
      );
    }
  };

  const assertTrustedLocalHostSender = (
    event: Pick<IpcMainInvokeEvent, 'sender' | 'senderFrame'>,
    channelLabel: string
  ): void => {
    if (!isTrustedLocalHostSender(event, windows)) {
      throw new Error(
        `${channelLabel} is restricted to trusted local windows`
      );
    }
  };

  ipcMain.handle(IPC_CHANNELS.WINDOW_SET_ZOOM, (event, scale: number) => {
    assertTrustedDesktopAppSender(event, 'Window zoom');
    if (typeof scale === 'number' && Number.isFinite(scale) && scale > 0) {
      windows.setZoomFactor(scale);
      if (!windows.getWindowForWebContents(event.sender)) {
        event.sender.setZoomFactor(scale);
      }
    }
  });

  // Dialogs
  ipcMain.handle(
    IPC_CHANNELS.DIALOG_OPEN,
    (event, options?: DesktopOpenDialogOptions) => {
      assertTrustedDesktopAppSender(event, 'Dialog open');
      return showOpenDialog(
        windows.getWindowForWebContents(event.sender),
        options,
        authorizedLocalPaths
      );
    }
  );

  ipcMain.handle(
    IPC_CHANNELS.DIALOG_SAVE,
    (event, options?: DesktopSaveDialogOptions) => {
      assertTrustedDesktopAppSender(event, 'Dialog save');
      return showSaveDialog(
        windows.getWindowForWebContents(event.sender),
        options,
        authorizedLocalPaths
      );
    }
  );

  // Private preload-only registration for trusted OS drag-and-drop file paths.
  ipcMain.on(
    INTERNAL_FS_AUTHORIZE_DROPPED_PATHS_CHANNEL,
    (event, filePaths: unknown) => {
      if (!isTrustedDesktopAppSender(event, windows)) {
        return;
      }
      if (!Array.isArray(filePaths)) {
        return;
      }
      const validPaths = filePaths
        .filter((entry): entry is string => typeof entry === 'string')
        .slice(0, 256);
      authorizedLocalPaths.grantReadFiles(validPaths);
    }
  );

  // Local FS & path helpers
  ipcMain.handle(IPC_CHANNELS.FS_READ_FILE, (event, filePath: string) => {
    assertTrustedDesktopAppSender(event, 'Filesystem read');
    return readLocalFile(filePath, authorizedLocalPaths);
  });

  ipcMain.handle(
    IPC_CHANNELS.FS_WRITE_FILE,
    (event, filePath: string, contents: Uint8Array) => {
      assertTrustedDesktopAppSender(event, 'Filesystem write');
      return writeLocalFile(filePath, contents, authorizedLocalPaths);
    }
  );

  ipcMain.handle(
    IPC_CHANNELS.FS_WRITE_TEXT_FILE,
    (event, filePath: string, contents: string) => {
      assertTrustedDesktopAppSender(event, 'Filesystem write');
      return writeLocalTextFile(filePath, contents, authorizedLocalPaths);
    }
  );

  ipcMain.handle(IPC_CHANNELS.PATH_JOIN, (event, parts: string[]) => {
    assertTrustedDesktopAppSender(event, 'Path join');
    return joinLocalPath(...parts);
  });

  // External shell
  ipcMain.handle(IPC_CHANNELS.SHELL_OPEN_EXTERNAL, (event, target: string) => {
    assertTrustedDesktopAppSender(event, 'External shell open');
    return openExternalTarget(target);
  });

  // Cross-window event bus
  ipcMain.handle(
    IPC_CHANNELS.EVENTS_EMIT,
    (event, name: string, payload?: unknown) => {
      if (resolveTrustedDesktopSenderLabel(event, windows) === null) {
        throw new Error(
          'Event emit is restricted to trusted desktop windows'
        );
      }
      if (typeof name !== 'string' || name.length === 0) {
        return;
      }
      if (isMainProcessOnlyEvent(name)) {
        throw new Error(`Event "${name}" is restricted to the main process`);
      }
      windows.broadcastEvent(name, payload);
    }
  );

  ipcMain.handle(
    IPC_CHANNELS.DESKTOP_TOAST_SET_IGNORE_MOUSE_EVENTS,
    (event, ignore: boolean) => {
      if (resolveTrustedDesktopSenderLabel(event, windows) === null) {
        throw new Error(
          'Desktop toast control is restricted to trusted desktop windows'
        );
      }
      toast.setIgnoreMouseEvents(Boolean(ignore));
    }
  );
  ipcMain.handle(
    IPC_CHANNELS.DESKTOP_TOAST_SET_CONTENT_HEIGHT,
    (event, height: number) => {
      if (resolveTrustedDesktopSenderLabel(event, windows) === null) {
        throw new Error(
          'Desktop toast control is restricted to trusted desktop windows'
        );
      }
      toast.setContentHeight(Number(height));
    }
  );

  // Electron auto-updater handlers (electron-updater)
  ipcMain.handle(
    IPC_CHANNELS.UPDATER_CHECK,
    (event, options?: { timeout?: number }) => {
      assertTrustedLocalHostSender(event, 'Updater check');
      return updater.check(options);
    }
  );
  ipcMain.handle(IPC_CHANNELS.UPDATER_DOWNLOAD, (event, token: string) => {
    assertTrustedLocalHostSender(event, 'Updater download');
    return updater.download(token, (payload) => {
      if (!event.sender.isDestroyed()) {
        event.sender.send(IPC_CHANNELS.UPDATER_DOWNLOAD_EVENT, payload);
      }
    });
  });
  ipcMain.handle(IPC_CHANNELS.UPDATER_INSTALL, (event, token: string) => {
    assertTrustedLocalHostSender(event, 'Updater install');
    return updater.install(token);
  });
  ipcMain.handle(IPC_CHANNELS.UPDATER_CLOSE, (event, token: string) => {
    assertTrustedLocalHostSender(event, 'Updater close');
    return updater.close(token);
  });
  ipcMain.handle(IPC_CHANNELS.UPDATER_RELAUNCH, (event) => {
    assertTrustedLocalHostSender(event, 'Updater relaunch');
    return updater.relaunch();
  });

  // Shell & migrated desktop command dispatcher
  ipcMain.handle(
    IPC_CHANNELS.SHELL_INVOKE,
    async (
      event: IpcMainInvokeEvent,
      cmd: string,
      args?: Record<string, unknown>
    ) => {
      const callerLabel = resolveTrustedDesktopSenderLabel(event, windows);
      if (!callerLabel) {
        throw new Error(
          'Shell invoke is restricted to trusted desktop windows'
        );
      }
      if (
        callerLabel === 'desktop-toast' &&
        !DESKTOP_TOAST_ALLOWED_SHELL_COMMANDS.has(cmd)
      ) {
        throw new Error(
          `Shell command "${cmd}" is not permitted from desktop-toast`
        );
      }
      if (
        LOCAL_HOST_ONLY_SHELL_COMMANDS.has(cmd) &&
        !isLocalDesktopWindowLabel(callerLabel)
      ) {
        throw new Error(
          `Shell command "${cmd}" is restricted to trusted local windows`
        );
      }

      if (cmd === 'restore_host_window') {
        throw new Error('Host window recovery is owned by Electron main');
      }
      if (SERVER_DESKTOP_COMMANDS.has(cmd)) {
        const result = await sidecar.invokeDesktopCommand(
          cmd,
          args,
          callerLabel
        );

        // Side effect: `host_client_connect` and `host_client_connect_with_grant`
        // open or focus the dedicated `host-<id>` window.
        if (
          cmd === 'host_client_connect' ||
          cmd === 'host_client_connect_with_grant'
        ) {
          const profile = extractHostProfile(result);
          if (profile) {
            try {
              windows.openOrFocusHostWindow(profile);
            } catch (error) {
              await sidecar
                .invokeDesktopCommand(
                  'host_client_disconnect',
                  {},
                  hostWindowLabel(profile.id)
                )
                .catch(() => {});
              throw error;
            }
          }
        }

        // Side effect: `host_client_disconnect` from a host family window closes that host family.
        if (
          cmd === 'host_client_disconnect' &&
          hostAppWindowLabel(callerLabel) !== null
        ) {
          windows.closeHostFamily(callerLabel);
        }

        if (
          typeof result === 'object' &&
          result !== null &&
          'closedWindows' in result &&
          Array.isArray((result as { closedWindows?: unknown }).closedWindows)
        ) {
          const closedLabels = (
            result as { closedWindows: unknown[] }
          ).closedWindows.filter(
            (item): item is string => typeof item === 'string'
          );
          windows.closeWindowsByLabels(closedLabels);
        }

        if (
          cmd === 'host_client_set_sync_account' ||
          cmd === 'host_client_merge_sync_profiles'
        ) {
          const changed =
            typeof result === 'object' && result !== null && 'changed' in result
              ? Boolean((result as { changed?: unknown }).changed)
              : Boolean(result);
          if (changed) {
            windows.broadcastEvent(HOST_CLIENT_CHANGED_EVENT, undefined);
          }
          return changed;
        }

        if (cmd === 'host_client_delete') {
          windows.broadcastEvent(HOST_CLIENT_CHANGED_EVENT, undefined);
          return null;
        }

        if (HOST_CLIENT_MUTATING_COMMANDS.has(cmd)) {
          windows.broadcastEvent(HOST_CLIENT_CHANGED_EVENT, undefined);
        }
        return result;
      }

      switch (cmd) {
        case 'health_check': {
          const status = await sidecar.healthCheck();
          return status.status === 'ok' ? 'ok' : status.status;
        }
        case 'reveal_main_window': {
          windows.revealWindow(callerLabel);
          return null;
        }
        case 'exit_app': {
          await onExitRequested();
          return null;
        }
        case 'allow_preview_asset_scope': {
          const pathArg =
            typeof args?.path === 'string' ? args.path : undefined;
          const directoriesArg = Array.isArray(args?.directories)
            ? args.directories.filter(
                (entry): entry is string => typeof entry === 'string'
              )
            : undefined;
          return assetScope.allow({
            path: pathArg,
            directories: directoriesArg,
          });
        }
        case 'reveal_in_file_manager': {
          const targetPath = typeof args?.path === 'string' ? args.path : '';
          await revealInFileManager(targetPath);
          return null;
        }
        case 'open_settings_window': {
          windows.openSettingsWindow(callerLabel, {
            title: typeof args?.title === 'string' ? args.title : undefined,
            path: typeof args?.path === 'string' ? args.path : undefined,
          });
          return null;
        }
        case 'open_app_window': {
          return windows.openAppWindow();
        }
        case 'is_main_window_focused': {
          return windows.isMainWindowFocused();
        }
        case 'get_developer_mode': {
          const enabled = Boolean(
            await sidecar.invokeDesktopCommand(
              'get_developer_mode',
              {},
              callerLabel
            )
          );
          windows.applyDeveloperMode(enabled);
          return enabled;
        }
        case 'set_developer_mode': {
          const enabled = Boolean(args?.enabled);
          const persisted = Boolean(
            await sidecar.invokeDesktopCommand(
              'set_developer_mode',
              { enabled },
              callerLabel
            )
          );
          windows.applyDeveloperMode(persisted);
          windows.broadcastEvent(DEVELOPER_MODE_CHANGED_EVENT, {
            enabled: persisted,
          });
          return persisted;
        }
        case 'open_developer_tools':
        case 'open_devtools': {
          if (!windows.isDeveloperContextEnabled()) {
            const persisted = Boolean(
              await sidecar
                .invokeDesktopCommand('get_developer_mode', {}, callerLabel)
                .catch(() => false)
            );
            windows.applyDeveloperMode(persisted);
            if (!windows.isDeveloperContextEnabled()) {
              throw new Error('Developer mode is off');
            }
          }
          event.sender.openDevTools({ mode: 'detach' });
          return null;
        }
        case 'inspect_element': {
          if (!windows.isDeveloperContextEnabled()) {
            const persisted = Boolean(
              await sidecar
                .invokeDesktopCommand('get_developer_mode', {}, callerLabel)
                .catch(() => false)
            );
            windows.applyDeveloperMode(persisted);
            if (!windows.isDeveloperContextEnabled()) {
              throw new Error('Developer mode is off');
            }
          }
          const rawX = Number(args?.x);
          const rawY = Number(args?.y);
          const x = Number.isFinite(rawX) ? Math.round(rawX) : 0;
          const y = Number.isFinite(rawY) ? Math.round(rawY) : 0;
          event.sender.inspectElement(x, y);
          return null;
        }
        case 'reload_window': {
          if (!windows.isDeveloperContextEnabled()) {
            const persisted = Boolean(
              await sidecar
                .invokeDesktopCommand('get_developer_mode', {}, callerLabel)
                .catch(() => false)
            );
            windows.applyDeveloperMode(persisted);
            if (!windows.isDeveloperContextEnabled()) {
              throw new Error('Developer mode is off');
            }
          }
          event.sender.reload();
          return null;
        }
        case 'force_reload_window': {
          if (!windows.isDeveloperContextEnabled()) {
            const persisted = Boolean(
              await sidecar
                .invokeDesktopCommand('get_developer_mode', {}, callerLabel)
                .catch(() => false)
            );
            windows.applyDeveloperMode(persisted);
            if (!windows.isDeveloperContextEnabled()) {
              throw new Error('Developer mode is off');
            }
          }
          event.sender.reloadIgnoringCache();
          return null;
        }
        case 'take_pending_model_router_import': {
          return deeplinks.takePendingModelRouterImport();
        }
        case 'take_pending_desktop_toast_activation': {
          return deeplinks.takePendingSessionActivation();
        }
        case 'take_pending_open_files': {
          return deeplinks.takePendingOpenFiles();
        }
        case 'show_desktop_toast': {
          const payload = extractToastPayload(args);
          if (payload) {
            toast.show(payload);
          }
          return null;
        }
        case 'activate_desktop_toast': {
          const payload = extractToastPayload(args);
          if (payload) {
            toast.activate(payload);
          }
          return null;
        }
        case 'hide_desktop_toast': {
          toast.hide();
          return null;
        }
        case 'desktop_toast_window_ready': {
          return toast.markWindowReady();
        }
        case 'update_tray_badge': {
          const count = typeof args?.count === 'number' ? args.count : 0;
          chrome.updateTrayBadge(count);
          return null;
        }
        case 'set_app_icon': {
          if (callerLabel === 'desktop-toast') {
            return null;
          }
          const style = typeof args?.style === 'string' ? args.style : 'default';
          const theme = typeof args?.theme === 'string' ? args.theme : 'light';
          chrome.setAppIcon(callerLabel, style, theme);
          return null;
        }
        case 'set_ui_language': {
          chrome.setLanguage(
            desktopLanguageFromTag(
              typeof args?.language === 'string' ? args.language : undefined
            )
          );
          return null;
        }
        case 'electron_browser_extensions':
          if (!browser.extensions) throw new Error('Extension management unavailable');
          return browser.extensions.manage(args ?? {});
        case 'electron_browser_attach': {
          const tabId = typeof args?.tabId === 'string' ? args.tabId : '';
          const webContentsId =
            typeof args?.webContentsId === 'number' ? args.webContentsId : -1;
          const profileId =
            typeof args?.profileId === 'string' ? args.profileId : undefined;
          const url = typeof args?.url === 'string' ? args.url : undefined;
          return browser.attachWebContents({
            tabId,
            webContentsId,
            profileId,
            url,
          });
        }
        case 'electron_browser_detach': {
          const tabId = typeof args?.tabId === 'string' ? args.tabId : '';
          const webContentsId =
            typeof args?.webContentsId === 'number'
              ? args.webContentsId
              : undefined;
          return browser.detachWebContents(tabId, webContentsId);
        }
        case 'electron_browser_capture_thumbnail': {
          const tabId = typeof args?.tabId === 'string' ? args.tabId : '';
          return browser.captureThumbnail(tabId);
        }
        case 'electron_browser_bridge_status': {
          return { connected: browserRpc.isConnected() };
        }
        case 'register_visual_document': {
          if (!visualStore) {
            throw new Error('Visual document store is unavailable');
          }
          const html = typeof args?.html === 'string' ? args.html : '';
          const csp = typeof args?.csp === 'string' ? args.csp : undefined;
          return visualStore.register(html, csp);
        }
        case 'unregister_visual_document': {
          if (!visualStore) {
            return null;
          }
          const tokenOrUrl =
            typeof args?.token === 'string'
              ? args.token
              : typeof args?.url === 'string'
                ? args.url
                : '';
          if (tokenOrUrl) {
            visualStore.unregister(tokenOrUrl);
          }
          return null;
        }
        case 'fixture_delegate':
        case 'fixture_reset': {
          throw new Error(
            `${cmd} is only available inside the E2E fixture transport`
          );
        }
        default: {
          throw new Error(`Unsupported Electron shell command: ${cmd}`);
        }
      }
    }
  );
}
