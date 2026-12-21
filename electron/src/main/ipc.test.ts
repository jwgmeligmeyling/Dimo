import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { afterEach, describe, expect, it, vi } from 'vitest';

const handleHandlers = new Map<string, (...args: unknown[]) => unknown>();
const onHandlers = new Map<string, (...args: unknown[]) => unknown>();

vi.mock('electron', () => ({
  ipcMain: {
    handle: vi.fn((channel: string, handler: (...args: unknown[]) => unknown) => {
      handleHandlers.set(channel, handler);
    }),
    on: vi.fn((channel: string, handler: (...args: unknown[]) => unknown) => {
      onHandlers.set(channel, handler);
    }),
  },
  dialog: {
    showOpenDialog: vi.fn(async () => ({ canceled: true, filePaths: [] })),
    showSaveDialog: vi.fn(async () => ({ canceled: true, filePath: undefined })),
  },
  shell: {
    openExternal: vi.fn(async () => undefined),
    showItemInFolder: vi.fn(),
  },
}));

import {
  IPC_CHANNELS,
  type BootstrapPayload,
  type CachedServerCapabilities,
} from '../shared/ipcContract';
import {
  isTrustedDesktopAppSender,
  isTrustedLocalHostSender,
  registerIpcHandlers,
  type IpcContext,
} from './ipc';
import { INTERNAL_FS_AUTHORIZE_DROPPED_PATHS_CHANNEL } from './osBridge';
import { PreviewAssetScope } from './protocol';

function createFakeSender(
  id: number,
  options: { type?: string } = {}
): EventEmitter & { id: number; getType: () => string } {
  const emitter = new EventEmitter();
  return Object.assign(emitter, {
    id,
    getType: () => options.type ?? 'window',
  });
}

function createInvokeEvent(params: {
  sender: EventEmitter & { id: number; getType: () => string };
  frameUrl?: string;
  frameParent?: unknown;
  omitFrame?: boolean;
}) {
  return {
    sender: params.sender,
    senderFrame: params.omitFrame
      ? null
      : {
          url: params.frameUrl ?? 'dimo://app/settings/general',
          parent: params.frameParent ?? null,
        },
  } as unknown as Electron.IpcMainInvokeEvent;
}

describe('isTrustedLocalHostSender security boundary', () => {
  it('allows registered main and settings top-level frames matching custom dimo://app origin', () => {
    const mainSender = createFakeSender(1);
    const settingsSender = createFakeSender(2);
    const labels = new Map<unknown, string>([
      [mainSender, 'main'],
      [settingsSender, 'settings'],
    ]);
    const windows = {
      getRegisteredLabelForWebContents: (wc: unknown) => labels.get(wc) ?? null,
      getAllowedAppOrigin: () => 'dimo://app',
    };

    expect(
      isTrustedLocalHostSender(
        createInvokeEvent({
          sender: mainSender,
          frameUrl: 'dimo://app/workspace/1',
        }),
        windows
      )
    ).toBe(true);

    expect(
      isTrustedLocalHostSender(
        createInvokeEvent({
          sender: settingsSender,
          frameUrl: 'dimo://app/settings/general',
        }),
        windows
      )
    ).toBe(true);
  });

  it('rejects unregistered senders, webviews, subframes, missing frames, wrong origins, and remote/toast windows', () => {
    const mainSender = createFakeSender(10);
    const remoteSender = createFakeSender(11);
    const remoteSettingsSender = createFakeSender(12);
    const toastSender = createFakeSender(13);
    const webviewSender = createFakeSender(14, { type: 'webview' });
    const unknownSender = createFakeSender(15);

    const labels = new Map<unknown, string>([
      [mainSender, 'main'],
      [remoteSender, 'host-remote-1'],
      [remoteSettingsSender, 'settings-host-remote-1'],
      [toastSender, 'desktop-toast'],
      [webviewSender, 'main'],
    ]);
    const windows = {
      getRegisteredLabelForWebContents: (wc: unknown) => labels.get(wc) ?? null,
      getAllowedAppOrigin: () => 'dimo://app',
    };

    // Unregistered webContents
    expect(
      isTrustedLocalHostSender(
        createInvokeEvent({ sender: unknownSender }),
        windows
      )
    ).toBe(false);

    // Webview sender even if label map were spoofed
    expect(
      isTrustedLocalHostSender(
        createInvokeEvent({ sender: webviewSender }),
        windows
      )
    ).toBe(false);

    // Remote host & remote settings & desktop toast windows
    expect(
      isTrustedLocalHostSender(
        createInvokeEvent({ sender: remoteSender }),
        windows
      )
    ).toBe(false);
    expect(
      isTrustedLocalHostSender(
        createInvokeEvent({ sender: remoteSettingsSender }),
        windows
      )
    ).toBe(false);
    expect(
      isTrustedLocalHostSender(
        createInvokeEvent({ sender: toastSender }),
        windows
      )
    ).toBe(false);

    // Subframe inside main window
    expect(
      isTrustedLocalHostSender(
        createInvokeEvent({
          sender: mainSender,
          frameParent: { url: 'dimo://app/' },
        }),
        windows
      )
    ).toBe(false);

    // Missing / detached senderFrame fails closed
    expect(
      isTrustedLocalHostSender(
        createInvokeEvent({
          sender: mainSender,
          omitFrame: true,
        }),
        windows
      )
    ).toBe(false);

    // Different scheme or origin (including another custom scheme whose URL.origin is "null")
    expect(
      isTrustedLocalHostSender(
        createInvokeEvent({
          sender: mainSender,
          frameUrl: 'https://evil.example/settings',
        }),
        windows
      )
    ).toBe(false);
    expect(
      isTrustedLocalHostSender(
        createInvokeEvent({
          sender: mainSender,
          frameUrl: 'evil://app/settings',
        }),
        windows
      )
    ).toBe(false);
  });
});

describe('registerIpcHandlers Host RPC proxy & bootstrap capabilities', () => {
  afterEach(() => {
    handleHandlers.clear();
    onHandlers.clear();
    vi.clearAllMocks();
  });

  function setupIpcHarness(cachedCaps: CachedServerCapabilities | null) {
    const mainSender = createFakeSender(100);
    const settingsSender = createFakeSender(101);
    const remoteSender = createFakeSender(102);
    const setLanguage = vi.fn();
    const labels = new Map<unknown, string>([
      [mainSender, 'main'],
      [settingsSender, 'settings'],
      [remoteSender, 'host-remote-1'],
    ]);

    const invokeDesktopCommand = vi.fn();
    const fetchCapabilities = vi.fn();
    const getCachedCapabilities = vi.fn(() => cachedCaps);
    const reportStall = vi.fn(async () => ({
      triggeredRestart: true,
      incarnation: 'inc-2',
    }));
    const broadcastEvent = vi.fn();
    const openOrFocusHostWindow = vi.fn();

    const context = {
      systemLocale: 'zh-TW',
      appVersion: '0.5.4',
      windows: {
        getLabelForWebContents: (wc: unknown) => labels.get(wc) ?? 'main',
        getRegisteredLabelForWebContents: (wc: unknown) =>
          labels.get(wc) ?? null,
        getAllowedAppOrigin: () => 'dimo://app',
        isDeveloperModeEnabled: () => false,
        isDevSession: () => false,
        broadcastEvent,
        openOrFocusHostWindow,
      },
      sidecar: {
        getConnectionOrNull: () => ({
          baseUrl: 'https://127.0.0.1:41234',
          wsUrl: 'wss://127.0.0.1:41234/api/v1/ws',
          token: 'secret-token',
          incarnation: 'inc-1',
          protocolMode: 'h2-tls',
          effectiveScheme: 'https',
          dataDir: '/tmp/dimo',
        }),
        getStatus: () => 'running',
        getCachedCapabilities,
        fetchCapabilities,
        reportStall,
        invokeDesktopCommand,
      },
      assetScope: {},
      toast: {},
      deeplinks: {},
      chrome: { setLanguage },
      browser: {},
      browserRpc: {},
      updater: {},
      onExitRequested: vi.fn(async () => undefined),
    } as unknown as IpcContext;

    registerIpcHandlers(context);

    return {
      labels,
      setLanguage,
      mainSender,
      settingsSender,
      remoteSender,
      invokeDesktopCommand,
      fetchCapabilities,
      getCachedCapabilities,
      reportStall,
      broadcastEvent,
      openOrFocusHostWindow,
    };
  }

  it('injects O(1) cached capabilities in BOOTSTRAP_SYNC only for local windows without network fetch', () => {
    const cachedCaps: CachedServerCapabilities = {
      protocol_version: '1.0',
      server_version: '0.5.4',
      minimum_client_version: '0.5.0',
      capabilities: ['application.call', 'desktop.electron', 'plugin.read'],
    };
    const {
      mainSender,
      settingsSender,
      remoteSender,
      fetchCapabilities,
      getCachedCapabilities,
    } = setupIpcHarness(cachedCaps);

    const bootstrapHandler = onHandlers.get(IPC_CHANNELS.BOOTSTRAP_SYNC);
    expect(bootstrapHandler).toBeTypeOf('function');

    const settingsEvent = { sender: settingsSender, returnValue: undefined as unknown };
    bootstrapHandler!(settingsEvent);
    expect((settingsEvent.returnValue as BootstrapPayload).capabilities).toEqual(
      cachedCaps
    );

    const mainEvent = { sender: mainSender, returnValue: undefined as unknown };
    bootstrapHandler!(mainEvent);
    expect((mainEvent.returnValue as BootstrapPayload).systemLocale).toBe('zh-TW');
    expect((mainEvent.returnValue as BootstrapPayload).capabilities).toEqual(
      cachedCaps
    );

    const remoteEvent = { sender: remoteSender, returnValue: undefined as unknown };
    bootstrapHandler!(remoteEvent);
    expect((remoteEvent.returnValue as BootstrapPayload).capabilities).toBeNull();

    const unknownEvent = {
      sender: createFakeSender(999),
      returnValue: undefined as unknown,
    };
    bootstrapHandler!(unknownEvent);
    expect((unknownEvent.returnValue as BootstrapPayload).capabilities).toBeNull();

    expect(getCachedCapabilities).toHaveBeenCalledTimes(2);
    expect(fetchCapabilities).not.toHaveBeenCalled();
  });

  it('retires Main-process HOST_CALL data-plane proxy and enforces trusted sender on SIDECAR_REPORT_STALL', async () => {
    const { mainSender, remoteSender, reportStall } = setupIpcHarness(null);

    // Main process must NOT register legacy data-plane HOST_CALL / HOST_CALL_CANCEL IPC channels
    expect(handleHandlers.has('dimo:host:call')).toBe(false);
    expect(onHandlers.has('dimo:host:callCancel')).toBe(false);

    // SIDECAR_REPORT_STALL is restricted to trusted local windows
    const stallHandler = handleHandlers.get(IPC_CHANNELS.SIDECAR_REPORT_STALL);
    expect(stallHandler).toBeTypeOf('function');

    await expect(
      stallHandler!(createInvokeEvent({ sender: remoteSender }), {
        reason: 'health_ping_failed',
        inFlightCount: 2,
        silentMs: 30_000,
      })
    ).rejects.toThrow(/restricted to trusted local windows/);
    expect(reportStall).not.toHaveBeenCalled();

    const result = await stallHandler!(
      createInvokeEvent({ sender: mainSender }),
      {
        reason: 'health_ping_failed',
        inFlightCount: 2,
        silentMs: 30_000,
        incarnation: 'inc-1',
      }
    );
    expect(reportStall).toHaveBeenCalledWith({
      reason: 'health_ping_failed',
      inFlightCount: 2,
      silentMs: 30_000,
      incarnation: 'inc-1',
    });
    expect(result).toEqual({ triggeredRestart: true, incarnation: 'inc-2' });
  });

  it('rejects untrusted senderFrame subframes and wrong origins during BOOTSTRAP_SYNC admission', () => {
    const { mainSender } = setupIpcHarness(null);
    const bootstrapHandler = onHandlers.get(IPC_CHANNELS.BOOTSTRAP_SYNC)!;

    // Subframe inside main window must NOT receive backend connection info
    const subframeEvent = {
      sender: mainSender,
      senderFrame: { url: 'dimo://app/', parent: { url: 'dimo://app/' } },
      returnValue: undefined as unknown,
    };
    bootstrapHandler(subframeEvent);
    expect((subframeEvent.returnValue as BootstrapPayload).backend).toBeNull();

    // Wrong origin frame must NOT receive backend connection info
    const wrongOriginEvent = {
      sender: mainSender,
      senderFrame: { url: 'https://evil.example/', parent: null },
      returnValue: undefined as unknown,
    };
    bootstrapHandler(wrongOriginEvent);
    expect(
      (wrongOriginEvent.returnValue as BootstrapPayload).backend
    ).toBeNull();
  });

  it('restricts set_ui_language to trusted local desktop windows', async () => {
    const { mainSender, remoteSender, labels, setLanguage } = setupIpcHarness(null);
    const remoteSettings = createFakeSender(103);
    const toast = createFakeSender(104);
    const webview = createFakeSender(105, { type: 'webview' });
    labels.set(remoteSettings, 'settings-host-remote-1');
    labels.set(toast, 'desktop-toast');
    labels.set(webview, 'main');
    const invoke = handleHandlers.get(IPC_CHANNELS.SHELL_INVOKE)!;
    const changeLanguage = (event: Electron.IpcMainInvokeEvent) =>
      invoke(event, 'set_ui_language', { language: 'zh-CN' });

    for (const event of [
      createInvokeEvent({ sender: remoteSender }),
      createInvokeEvent({ sender: remoteSettings }),
      createInvokeEvent({ sender: toast }),
      createInvokeEvent({ sender: webview }),
      createInvokeEvent({ sender: createFakeSender(106) }),
      createInvokeEvent({ sender: mainSender, frameParent: {} }),
      createInvokeEvent({ sender: mainSender, frameUrl: 'https://example.org' }),
    ]) {
      await expect(changeLanguage(event)).rejects.toThrow(/restricted|not permitted/);
    }
    expect(setLanguage).not.toHaveBeenCalled();
    await changeLanguage(createInvokeEvent({ sender: mainSender }));
    expect(setLanguage).toHaveBeenCalledWith('zh-CN');
  });

  it('enforces trusted local sender on HOST_CAPABILITIES and forwards forceRefresh', async () => {
    const expected: CachedServerCapabilities = {
      protocol_version: '1.0',
      server_version: '0.5.4',
      minimum_client_version: '0.5.0',
      capabilities: ['application.call', 'desktop.electron'],
    };
    const { settingsSender, remoteSender, fetchCapabilities } =
      setupIpcHarness(null);
    fetchCapabilities.mockResolvedValue(expected);

    const capsHandler = handleHandlers.get(IPC_CHANNELS.HOST_CAPABILITIES)!;

    await expect(
      capsHandler(createInvokeEvent({ sender: remoteSender }), {
        forceRefresh: false,
      })
    ).rejects.toThrow(/restricted to trusted local windows/);

    await expect(
      capsHandler(createInvokeEvent({ sender: settingsSender }), {
        forceRefresh: true,
      })
    ).resolves.toEqual(expected);

    expect(fetchCapabilities).toHaveBeenCalledWith({ forceRefresh: true });
  });

  it('omits local sidecar backend from BOOTSTRAP_SYNC for remote host-* and unregistered windows while keeping it for local windows', () => {
    const { mainSender, settingsSender, remoteSender } = setupIpcHarness(null);
    const bootstrapHandler = onHandlers.get(IPC_CHANNELS.BOOTSTRAP_SYNC)!;

    const mainEvent = { sender: mainSender, returnValue: undefined as unknown };
    bootstrapHandler(mainEvent);
    expect((mainEvent.returnValue as BootstrapPayload).backend).toEqual({
      baseUrl: 'https://127.0.0.1:41234',
      wsUrl: 'wss://127.0.0.1:41234/api/v1/ws',
      token: 'secret-token',
      incarnation: 'inc-1',
      protocolMode: 'h2-tls',
      effectiveScheme: 'https',
      dataDir: '/tmp/dimo',
    });

    const settingsEvent = {
      sender: settingsSender,
      returnValue: undefined as unknown,
    };
    bootstrapHandler(settingsEvent);
    expect((settingsEvent.returnValue as BootstrapPayload).backend).toEqual({
      baseUrl: 'https://127.0.0.1:41234',
      wsUrl: 'wss://127.0.0.1:41234/api/v1/ws',
      token: 'secret-token',
      incarnation: 'inc-1',
      protocolMode: 'h2-tls',
      effectiveScheme: 'https',
      dataDir: '/tmp/dimo',
    });

    const remoteEvent = {
      sender: remoteSender,
      returnValue: undefined as unknown,
    };
    bootstrapHandler(remoteEvent);
    expect((remoteEvent.returnValue as BootstrapPayload).backend).toBeNull();

    const unknownEvent = {
      sender: createFakeSender(998),
      returnValue: undefined as unknown,
    };
    bootstrapHandler(unknownEvent);
    expect((unknownEvent.returnValue as BootstrapPayload).backend).toBeNull();
  });

  it('blocks renderer EVENTS_EMIT from spoofing main-process-only lifecycle events while allowing normal events', async () => {
    const { mainSender, remoteSender, broadcastEvent } = setupIpcHarness(null);
    const emitHandler = handleHandlers.get(IPC_CHANNELS.EVENTS_EMIT)!;

    for (const blockedEvent of [
      'sidecar-ready',
      'sidecar-restarted',
      'sidecar-exited',
      'sidecar-custom-spoof',
      'gpu-mode-changed',
      'developer-mode-changed',
      'system-power-resumed',
    ]) {
      await expect(
        Promise.resolve().then(() =>
          emitHandler(
            createInvokeEvent({ sender: remoteSender }),
            blockedEvent,
            { baseUrl: 'http://attacker.invalid', token: 'evil' }
          )
        )
      ).rejects.toThrow(/restricted to the main process/i);

      await expect(
        Promise.resolve().then(() =>
          emitHandler(
            createInvokeEvent({ sender: mainSender }),
            blockedEvent,
            {}
          )
        )
      ).rejects.toThrow(/restricted to the main process/i);
    }

    expect(broadcastEvent).not.toHaveBeenCalled();

    // Normal cross-window renderer events continue to work unchanged.
    await emitHandler(
      createInvokeEvent({ sender: mainSender }),
      'theme-changed',
      { theme: 'dark' }
    );
    expect(broadcastEvent).toHaveBeenCalledWith('theme-changed', {
      theme: 'dark',
    });
  });

  it('enforces trusted desktop sender checks on SHELL_INVOKE, FS_*, DIALOG_*, and SHELL_OPEN_EXTERNAL', async () => {
    const mainSender = createFakeSender(200);
    const remoteSender = createFakeSender(201);
    const toastSender = createFakeSender(202);
    const webviewSender = createFakeSender(203, { type: 'webview' });
    const unknownSender = createFakeSender(204);
    const labels = new Map<unknown, string>([
      [mainSender, 'main'],
      [remoteSender, 'host-remote-1'],
      [toastSender, 'desktop-toast'],
      [webviewSender, 'main'],
    ]);

    const markWindowReady = vi.fn();
    const hideCurrent = vi.fn();
    const assetScope = new PreviewAssetScope();

    const context = {
      appVersion: '0.5.4',
      windows: {
        getLabelForWebContents: (wc: unknown) => labels.get(wc) ?? 'main',
        getRegisteredLabelForWebContents: (wc: unknown) =>
          labels.get(wc) ?? null,
        getWindowForWebContents: () => undefined,
        getAllowedAppOrigin: () => 'dimo://app',
        isDeveloperModeEnabled: () => false,
        isDevSession: () => false,
        broadcastEvent: vi.fn(),
      },
      sidecar: {
        getConnectionOrNull: () => null,
        getStatus: () => 'running',
        getCachedCapabilities: () => null,
        fetchCapabilities: vi.fn(),
        proxyHostCommand: vi.fn(),
      },
      assetScope,
      toast: { markWindowReady, hideCurrent },
      deeplinks: {},
      chrome: {},
      browser: {},
      browserRpc: {},
      updater: {},
      onExitRequested: vi.fn(async () => undefined),
    } as unknown as IpcContext;

    registerIpcHandlers(context);

    // isTrustedDesktopAppSender permits main & remote host windows, rejects toast/webview/subframe/wrong origin
    expect(
      isTrustedDesktopAppSender(
        createInvokeEvent({ sender: mainSender }),
        context.windows
      )
    ).toBe(true);
    expect(
      isTrustedDesktopAppSender(
        createInvokeEvent({ sender: remoteSender }),
        context.windows
      )
    ).toBe(true);
    expect(
      isTrustedDesktopAppSender(
        createInvokeEvent({ sender: toastSender }),
        context.windows
      )
    ).toBe(false);
    expect(
      isTrustedDesktopAppSender(
        createInvokeEvent({ sender: webviewSender }),
        context.windows
      )
    ).toBe(false);

    const untrustedEvents = [
      createInvokeEvent({ sender: webviewSender }),
      createInvokeEvent({ sender: unknownSender }),
      createInvokeEvent({
        sender: mainSender,
        frameParent: { url: 'dimo://app/' },
      }),
      createInvokeEvent({
        sender: mainSender,
        frameUrl: 'https://evil.example/app',
      }),
      createInvokeEvent({ sender: mainSender, omitFrame: true }),
    ];

    const shellInvoke = handleHandlers.get(IPC_CHANNELS.SHELL_INVOKE)!;
    const fsRead = handleHandlers.get(IPC_CHANNELS.FS_READ_FILE)!;
    const fsWrite = handleHandlers.get(IPC_CHANNELS.FS_WRITE_FILE)!;
    const fsWriteText = handleHandlers.get(IPC_CHANNELS.FS_WRITE_TEXT_FILE)!;
    const dialogOpen = handleHandlers.get(IPC_CHANNELS.DIALOG_OPEN)!;
    const dialogSave = handleHandlers.get(IPC_CHANNELS.DIALOG_SAVE)!;
    const openExternal = handleHandlers.get(IPC_CHANNELS.SHELL_OPEN_EXTERNAL)!;
    const authorizeDropped = onHandlers.get(
      INTERNAL_FS_AUTHORIZE_DROPPED_PATHS_CHANNEL
    )!;

    for (const badEvent of untrustedEvents) {
      await expect(
        Promise.resolve().then(() =>
          shellInvoke(badEvent, 'allow_preview_asset_scope', { path: '/tmp/a' })
        )
      ).rejects.toThrow(/restricted to trusted/i);
      await expect(
        Promise.resolve().then(() => fsRead(badEvent, '/tmp/a'))
      ).rejects.toThrow(/restricted to trusted/i);
      await expect(
        Promise.resolve().then(() =>
          fsWrite(badEvent, '/tmp/a', new Uint8Array([1]))
        )
      ).rejects.toThrow(/restricted to trusted/i);
      await expect(
        Promise.resolve().then(() => fsWriteText(badEvent, '/tmp/a', 'x'))
      ).rejects.toThrow(/restricted to trusted/i);
      await expect(
        Promise.resolve().then(() => dialogOpen(badEvent, {}))
      ).rejects.toThrow(/restricted to trusted/i);
      await expect(
        Promise.resolve().then(() => dialogSave(badEvent, {}))
      ).rejects.toThrow(/restricted to trusted/i);
      await expect(
        Promise.resolve().then(() => openExternal(badEvent, 'https://example.com'))
      ).rejects.toThrow(/restricted to trusted/i);
      // ipcMain.on dropped-path channel ignores untrusted senders silently
      expect(() => authorizeDropped(badEvent, ['/tmp/a'])).not.toThrow();
    }

    // desktop-toast is denied FS_* and arbitrary shell commands, but allowed toast lifecycle commands
    await expect(
      Promise.resolve().then(() =>
        fsRead(createInvokeEvent({ sender: toastSender }), '/tmp/a')
      )
    ).rejects.toThrow(/restricted to trusted/i);
    await expect(
      Promise.resolve().then(() =>
        shellInvoke(
          createInvokeEvent({ sender: toastSender }),
          'allow_preview_asset_scope',
          { path: '/tmp/a' }
        )
      )
    ).rejects.toThrow(/not permitted from desktop-toast/i);
    await shellInvoke(
      createInvokeEvent({ sender: toastSender }),
      'desktop_toast_window_ready'
    );
    expect(markWindowReady).toHaveBeenCalledTimes(1);

    // Remote host-* window cannot invoke local-only allow_preview_asset_scope
    await expect(
      Promise.resolve().then(() =>
        shellInvoke(
          createInvokeEvent({ sender: remoteSender }),
          'allow_preview_asset_scope',
          { path: '/tmp/a' }
        )
      )
    ).rejects.toThrow(/restricted to trusted local windows/i);
  });

  it('decouples allow_preview_asset_scope from FS_READ_FILE so preview scope cannot bypass AuthorizedLocalPathRegistry', async () => {
    const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-ipc-scope-'));
    try {
      const targetFile = path.join(tempDir, 'secret.txt');
      fs.writeFileSync(targetFile, 'preview-only-content', 'utf8');

      const mainSender = createFakeSender(210);
      const webviewSender = createFakeSender(211, { type: 'webview' });
      const labels = new Map<unknown, string>([
        [mainSender, 'main'],
        [webviewSender, 'main'],
      ]);
      const assetScope = new PreviewAssetScope();

      registerIpcHandlers({
        appVersion: '0.5.4',
        windows: {
          getLabelForWebContents: (wc: unknown) => labels.get(wc) ?? 'main',
          getRegisteredLabelForWebContents: (wc: unknown) =>
            labels.get(wc) ?? null,
          getAllowedAppOrigin: () => 'dimo://app',
          isDeveloperModeEnabled: () => false,
          isDevSession: () => false,
          broadcastEvent: vi.fn(),
        },
        sidecar: {
          getConnectionOrNull: () => null,
          getStatus: () => 'running',
          getCachedCapabilities: () => null,
          fetchCapabilities: vi.fn(),
          proxyHostCommand: vi.fn(),
        },
        assetScope,
        toast: {},
        deeplinks: {},
        chrome: {},
        browser: {},
        browserRpc: {},
        updater: {},
        onExitRequested: vi.fn(async () => undefined),
      } as unknown as IpcContext);

      const shellInvoke = handleHandlers.get(IPC_CHANNELS.SHELL_INVOKE)!;
      const fsRead = handleHandlers.get(IPC_CHANNELS.FS_READ_FILE)!;
      const authorizeDropped = onHandlers.get(
        INTERNAL_FS_AUTHORIZE_DROPPED_PATHS_CHANNEL
      )!;
      const mainEv = createInvokeEvent({ sender: mainSender });

      // Granting preview asset scope enables dimo-asset:// previews...
      await shellInvoke(mainEv, 'allow_preview_asset_scope', { path: tempDir });
      expect(assetScope.isAllowed(targetFile)).toBe(true);

      // ...but MUST NOT unlock FS_READ_FILE.
      await expect(
        Promise.resolve().then(() => fsRead(mainEv, targetFile))
      ).rejects.toThrow(/unauthorized local file read/i);

      // Untrusted webview calling dropped-path channel MUST NOT grant read access.
      authorizeDropped(createInvokeEvent({ sender: webviewSender }), [targetFile]);
      await expect(
        Promise.resolve().then(() => fsRead(mainEv, targetFile))
      ).rejects.toThrow(/unauthorized local file read/i);

      // Explicit OS drag-and-drop authorization from trusted window allows FS_READ_FILE.
      authorizeDropped(mainEv, [targetFile]);
      const bytes = (await fsRead(mainEv, targetFile)) as Uint8Array;
      expect(Buffer.from(bytes).toString('utf8')).toBe('preview-only-content');
    } finally {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it('allows set_app_icon from host-* and no-ops from desktop-toast, while enforcing ACLs on UPDATER_* and WINDOW_SET_ZOOM', async () => {
    const mainSender = Object.assign(createFakeSender(300), {
      isDestroyed: () => false,
      send: vi.fn(),
      setZoomFactor: vi.fn(),
    });
    const settingsSender = Object.assign(createFakeSender(301), {
      isDestroyed: () => false,
      send: vi.fn(),
      setZoomFactor: vi.fn(),
    });
    const remoteSender = Object.assign(createFakeSender(302), {
      isDestroyed: () => false,
      send: vi.fn(),
      setZoomFactor: vi.fn(),
    });
    const toastSender = Object.assign(createFakeSender(303), {
      isDestroyed: () => false,
      send: vi.fn(),
      setZoomFactor: vi.fn(),
    });
    const webviewSender = Object.assign(
      createFakeSender(304, { type: 'webview' }),
      {
        isDestroyed: () => false,
        send: vi.fn(),
        setZoomFactor: vi.fn(),
      }
    );
    const unknownSender = Object.assign(createFakeSender(305), {
      isDestroyed: () => false,
      send: vi.fn(),
      setZoomFactor: vi.fn(),
    });

    const labels = new Map<unknown, string>([
      [mainSender, 'main'],
      [settingsSender, 'settings'],
      [remoteSender, 'host-remote-1'],
      [toastSender, 'desktop-toast'],
      [webviewSender, 'main'],
    ]);

    const setAppIcon = vi.fn();
    const setZoomFactor = vi.fn();
    const updaterCheck = vi.fn(async () => null);
    const updaterDownload = vi.fn(async () => undefined);
    const updaterInstall = vi.fn(async () => undefined);
    const updaterClose = vi.fn(async () => undefined);
    const updaterRelaunch = vi.fn(async () => undefined);

    registerIpcHandlers({
      appVersion: '0.5.4',
      windows: {
        getLabelForWebContents: (wc: unknown) => labels.get(wc) ?? 'main',
        getRegisteredLabelForWebContents: (wc: unknown) =>
          labels.get(wc) ?? null,
        getWindowForWebContents: () => undefined,
        getAllowedAppOrigin: () => 'dimo://app',
        isDeveloperModeEnabled: () => false,
        isDevSession: () => false,
        broadcastEvent: vi.fn(),
        setZoomFactor,
      },
      sidecar: {
        getConnectionOrNull: () => null,
        getStatus: () => 'running',
        getCachedCapabilities: () => null,
        fetchCapabilities: vi.fn(),
        proxyHostCommand: vi.fn(),
      },
      assetScope: new PreviewAssetScope(),
      toast: {},
      deeplinks: {},
      chrome: { setAppIcon },
      browser: {},
      browserRpc: {},
      updater: {
        check: updaterCheck,
        download: updaterDownload,
        install: updaterInstall,
        close: updaterClose,
        relaunch: updaterRelaunch,
      },
      onExitRequested: vi.fn(async () => undefined),
    } as unknown as IpcContext);

    const shellInvoke = handleHandlers.get(IPC_CHANNELS.SHELL_INVOKE)!;
    const updaterCheckHandler = handleHandlers.get(IPC_CHANNELS.UPDATER_CHECK)!;
    const updaterDownloadHandler = handleHandlers.get(
      IPC_CHANNELS.UPDATER_DOWNLOAD
    )!;
    const updaterInstallHandler = handleHandlers.get(
      IPC_CHANNELS.UPDATER_INSTALL
    )!;
    const updaterCloseHandler = handleHandlers.get(IPC_CHANNELS.UPDATER_CLOSE)!;
    const updaterRelaunchHandler = handleHandlers.get(
      IPC_CHANNELS.UPDATER_RELAUNCH
    )!;
    const windowSetZoomHandler = handleHandlers.get(
      IPC_CHANNELS.WINDOW_SET_ZOOM
    )!;

    // 1. set_app_icon succeeds from host-* and delegates callerLabel to chrome.setAppIcon
    await expect(
      shellInvoke(createInvokeEvent({ sender: remoteSender }), 'set_app_icon', {
        style: 'lite',
        theme: 'dark',
      })
    ).resolves.toBeNull();
    expect(setAppIcon).toHaveBeenCalledWith('host-remote-1', 'lite', 'dark');

    // desktop-toast calling set_app_icon (e.g. from <ThemeProvider>) safely no-ops without throwing
    setAppIcon.mockClear();
    await expect(
      shellInvoke(createInvokeEvent({ sender: toastSender }), 'set_app_icon', {
        style: 'default',
        theme: 'dark',
      })
    ).resolves.toBeNull();
    expect(setAppIcon).not.toHaveBeenCalled();

    // 2. All five UPDATER_* handlers reject remote host-*, desktop-toast, and untrusted frames
    const deniedUpdaterEvents = [
      createInvokeEvent({ sender: remoteSender }),
      createInvokeEvent({ sender: toastSender }),
      createInvokeEvent({ sender: webviewSender }),
      createInvokeEvent({ sender: unknownSender }),
      createInvokeEvent({
        sender: mainSender,
        frameParent: { url: 'dimo://app/' },
      }),
      createInvokeEvent({
        sender: mainSender,
        frameUrl: 'https://evil.example/app',
      }),
      createInvokeEvent({ sender: mainSender, omitFrame: true }),
    ];

    for (const badEvent of deniedUpdaterEvents) {
      await expect(
        Promise.resolve().then(() => updaterCheckHandler(badEvent, {}))
      ).rejects.toThrow(/restricted to trusted local windows/i);
      await expect(
        Promise.resolve().then(() => updaterDownloadHandler(badEvent, 'tok-1'))
      ).rejects.toThrow(/restricted to trusted local windows/i);
      await expect(
        Promise.resolve().then(() => updaterInstallHandler(badEvent, 'tok-1'))
      ).rejects.toThrow(/restricted to trusted local windows/i);
      await expect(
        Promise.resolve().then(() => updaterCloseHandler(badEvent, 'tok-1'))
      ).rejects.toThrow(/restricted to trusted local windows/i);
      await expect(
        Promise.resolve().then(() => updaterRelaunchHandler(badEvent))
      ).rejects.toThrow(/restricted to trusted local windows/i);
    }

    expect(updaterCheck).not.toHaveBeenCalled();
    expect(updaterDownload).not.toHaveBeenCalled();
    expect(updaterInstall).not.toHaveBeenCalled();
    expect(updaterClose).not.toHaveBeenCalled();
    expect(updaterRelaunch).not.toHaveBeenCalled();

    // Local main/settings windows succeed on all UPDATER_* handlers
    const mainEv = createInvokeEvent({ sender: mainSender });
    const settingsEv = createInvokeEvent({ sender: settingsSender });
    await updaterCheckHandler(mainEv, { timeout: 1000 });
    await updaterDownloadHandler(settingsEv, 'tok-1');
    await updaterInstallHandler(mainEv, 'tok-1');
    await updaterCloseHandler(mainEv, 'tok-1');
    await updaterRelaunchHandler(mainEv);
    expect(updaterCheck).toHaveBeenCalledTimes(1);
    expect(updaterDownload).toHaveBeenCalledTimes(1);
    expect(updaterInstall).toHaveBeenCalledTimes(1);
    expect(updaterClose).toHaveBeenCalledTimes(1);
    expect(updaterRelaunch).toHaveBeenCalledTimes(1);

    // 3. WINDOW_SET_ZOOM rejects untrusted frames and desktop-toast, allows trusted app windows
    const deniedZoomEvents = [
      createInvokeEvent({ sender: toastSender }),
      createInvokeEvent({ sender: webviewSender }),
      createInvokeEvent({ sender: unknownSender }),
      createInvokeEvent({
        sender: mainSender,
        frameParent: { url: 'dimo://app/' },
      }),
      createInvokeEvent({
        sender: mainSender,
        frameUrl: 'https://evil.example/app',
      }),
      createInvokeEvent({ sender: mainSender, omitFrame: true }),
    ];

    for (const badEvent of deniedZoomEvents) {
      await expect(
        Promise.resolve().then(() => windowSetZoomHandler(badEvent, 1.25))
      ).rejects.toThrow(/restricted to trusted desktop application windows/i);
    }
    expect(setZoomFactor).not.toHaveBeenCalled();

    await windowSetZoomHandler(mainEv, 1.25);
    await windowSetZoomHandler(createInvokeEvent({ sender: remoteSender }), 1.1);
    expect(setZoomFactor).toHaveBeenCalledWith(1.25);
    expect(setZoomFactor).toHaveBeenCalledWith(1.1);
  });

  it('forwards host_client_identity, host_client_lookup_beacon, and custom public origin commands to the sidecar', async () => {
    const { mainSender, invokeDesktopCommand, broadcastEvent } =
      setupIpcHarness(null);
    const shellHandler = handleHandlers.get(IPC_CHANNELS.SHELL_INVOKE)!;

    invokeDesktopCommand.mockResolvedValueOnce({
      publicKeyEd25519: 'pk-test-123',
      fingerprint: 'fp-123',
    });
    const identity = await shellHandler(
      createInvokeEvent({ sender: mainSender }),
      'host_client_identity'
    );
    expect(identity).toEqual({
      publicKeyEd25519: 'pk-test-123',
      fingerprint: 'fp-123',
    });
    expect(invokeDesktopCommand).toHaveBeenLastCalledWith(
      'host_client_identity',
      undefined,
      'main'
    );

    invokeDesktopCommand.mockResolvedValueOnce({ hostId: 'host-1' });
    const beacon = await shellHandler(
      createInvokeEvent({ sender: mainSender }),
      'host_client_lookup_beacon',
      { relayOrigin: 'https://relay.example', pairingCode: 'ABCD-1234' }
    );
    expect(beacon).toEqual({ hostId: 'host-1' });
    expect(invokeDesktopCommand).toHaveBeenLastCalledWith(
      'host_client_lookup_beacon',
      { relayOrigin: 'https://relay.example', pairingCode: 'ABCD-1234' },
      'main'
    );

    invokeDesktopCommand.mockResolvedValueOnce([]);
    const origins = await shellHandler(
      createInvokeEvent({ sender: mainSender }),
      'list_custom_public_origins'
    );
    expect(origins).toEqual([]);
    expect(invokeDesktopCommand).toHaveBeenLastCalledWith(
      'list_custom_public_origins',
      undefined,
      'main'
    );
    expect(broadcastEvent).not.toHaveBeenCalled();
  });

  it('opens the host window and broadcasts host-client-changed on host_client_connect_with_grant', async () => {
    const {
      mainSender,
      invokeDesktopCommand,
      openOrFocusHostWindow,
      broadcastEvent,
    } = setupIpcHarness(null);
    const shellHandler = handleHandlers.get(IPC_CHANNELS.SHELL_INVOKE)!;

    const connectResult = {
      profile: { id: 'remote-42', name: 'Office Mac' },
      stopped_host: false,
    };
    invokeDesktopCommand.mockResolvedValueOnce(connectResult);

    const result = await shellHandler(
      createInvokeEvent({ sender: mainSender }),
      'host_client_connect_with_grant',
      { request: { hostId: 'remote-42', grantToken: 'grant-xyz', endpoints: [] } }
    );

    expect(result).toEqual(connectResult);
    expect(invokeDesktopCommand).toHaveBeenCalledWith(
      'host_client_connect_with_grant',
      { request: { hostId: 'remote-42', grantToken: 'grant-xyz', endpoints: [] } },
      'main'
    );
    expect(openOrFocusHostWindow).toHaveBeenCalledWith({
      id: 'remote-42',
      name: 'Office Mac',
    });
    expect(broadcastEvent).toHaveBeenCalledWith('host-client-changed', undefined);
  });

  it('rolls back host_client_connect_with_grant via host_client_disconnect if opening the host window throws', async () => {
    const { mainSender, invokeDesktopCommand, openOrFocusHostWindow } =
      setupIpcHarness(null);
    const shellHandler = handleHandlers.get(IPC_CHANNELS.SHELL_INVOKE)!;

    invokeDesktopCommand
      .mockResolvedValueOnce({
        profile: { id: 'remote-err', name: 'Broken Host' },
      })
      .mockResolvedValueOnce(null);
    openOrFocusHostWindow.mockImplementationOnce(() => {
      throw new Error('window creation failed');
    });

    await expect(
      shellHandler(
        createInvokeEvent({ sender: mainSender }),
        'host_client_connect_with_grant',
        { request: { hostId: 'remote-err', grantToken: 'grant-xyz', endpoints: [] } }
      )
    ).rejects.toThrow('window creation failed');

    expect(invokeDesktopCommand).toHaveBeenNthCalledWith(
      2,
      'host_client_disconnect',
      {},
      'host-remote-err'
    );
  });
});
