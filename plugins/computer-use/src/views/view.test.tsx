import path from 'node:path';
import { createRequire } from 'node:module';
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import ComputerUseSettingsView, {
  catalogItems,
  resolveBrokerSurface,
  type ComputerStatus,
  type ComputerToolsSettings,
  type StopKeyStatus,
} from './view';

const require = createRequire(import.meta.url);

beforeAll(() => {
  if (typeof document === 'undefined') {
    const jsdomPath = require.resolve('jsdom', {
      paths: [
        path.resolve(process.cwd(), 'frontend/node_modules'),
        path.resolve(process.cwd(), '../../frontend/node_modules'),
        path.resolve(process.cwd(), '../Dimo/frontend/node_modules'),
      ],
    });
    const { JSDOM } = require(jsdomPath);
    const dom = new JSDOM('<!doctype html><html><body></body></html>', {
      url: 'http://127.0.0.1/',
    });
    Object.assign(globalThis, {
      window: dom.window,
      document: dom.window.document,
      HTMLElement: dom.window.HTMLElement,
      HTMLButtonElement: dom.window.HTMLButtonElement,
      HTMLInputElement: dom.window.HTMLInputElement,
      HTMLSelectElement: dom.window.HTMLSelectElement,
      Event: dom.window.Event,
      KeyboardEvent: dom.window.KeyboardEvent,
      MouseEvent: dom.window.MouseEvent,
      Node: dom.window.Node,
      MutationObserver: dom.window.MutationObserver,
      IS_REACT_ACT_ENVIRONMENT: true,
    });
  } else {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  }
});

beforeEach(() => {
  document.documentElement.lang = 'zh-CN';
});

describe('ComputerUseSettingsView (OS-level fast authorization)', () => {
  it('renders simplified settings with capability controls, blocklist, and activity log — without master switch, driver/permissions section, or window picker', async () => {
    const liveSettings: ComputerToolsSettings = {
      enabled: true,
      envOverride: null,
      grantTimeoutSecs: 0,
      stopShortcut: 'Ctrl+Alt+Shift+Period',
      defaultStopShortcut: 'Ctrl+Alt+Shift+Period',
      allowForeground: true,
      defaultDelivery: 'background',
      defaultBlocklist: [
        { key: '1password', name: '1Password', blocked: true },
        { key: 'bitwarden', name: 'Bitwarden', blocked: true },
      ],
      customBlocklist: ['keepass.exe'],
      launchEnabled: true,
      clipboardEnabled: true,
      screenEnabled: true,
      showIndicator: false,
    };

    const liveStatus: ComputerStatus = {
      enabled: true,
      platform: 'windows',
      verifiedPlatform: false,
      backend: {
        driverVersion: '0.32.0',
        peer: 'notApplicable',
        state: 'ready',
      },
      permissions: {
        required: false,
        accessibility: true,
        screenRecording: true,
      },
      shared: [],
      screenOffered: true,
    };

    const liveStopKey: StopKeyStatus = {
      active: 'Ctrl+Alt+Shift+Period',
      failed: null,
      detail: null,
    };

    const invokeMock = vi.fn(
      async (handler: string, input?: Record<string, unknown> | null) => {
        const method = (input?.rpcMethod as string) ?? handler;
        switch (method) {
          case 'computer.snapshotState':
            return {
              settings: liveSettings,
              status: liveStatus,
              stopKeyStatus: liveStopKey,
              activity: [
                {
                  targetId: 'w5',
                  app: 'Notepad',
                  action: 'snapshot',
                  outcome: 'done',
                  at: Date.now() - 12_000,
                },
              ],
            };
          case 'computer.getSettings':
            return liveSettings;
          case 'computer.status':
            return liveStatus;
          case 'computer.stopKeyStatus':
            return liveStopKey;
          case 'computer.activity':
            return [
              {
                targetId: 'w5',
                app: 'Notepad',
                action: 'snapshot',
                outcome: 'done',
                at: Date.now() - 12_000,
              },
            ];
          case 'computer.listLocalApps':
            return [
              {
                name: '微信',
                identifier: 'Weixin.exe',
                exeName: 'Weixin.exe',
                path: 'C:\\Program Files\\Tencent\\Weixin\\Weixin.exe',
                running: true,
              },
            ];
          default:
            return {};
        }
      }
    );

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        React.createElement(ComputerUseSettingsView, {
          environment: {
            pluginId: 'dimo-plugin-computer-use',
            surfaceId: 'computer-use',
            slot: 'settings.page',
            invoke: invokeMock,
          },
        })
      );
    });

    const text = container.textContent ?? '';
    expect(container.querySelector('.settings-page-header')).toBeNull();
    expect(text).not.toContain('已启用');
    expect(
      Array.from(container.querySelectorAll('button')).some(
        (btn) => btn.textContent?.trim() === '紧急停止'
      )
    ).toBe(false);
    expect(text).not.toContain('插件启用后自动开放系统级桌面控制');
    expect(text).toContain('能力设置');
    expect(text).toContain('全局紧急停止快捷键');
    expect(text).toContain('允许前台输入投递');
    expect(text).toContain('禁止访问的应用名单');
    expect(text).toContain('1Password');
    expect(text).toContain('Bitwarden');
    expect(text).toContain('keepass.exe');
    expect(text).toContain('最近控制记录');
    expect(text).toContain('无障碍快照');

    // Removed sections & controls must not appear
    expect(text).not.toContain('服务开关与实时共享');
    expect(text).not.toContain('启用电脑控制 (Computer Use)');
    expect(text).not.toContain('驱动与系统权限');
    expect(text).not.toContain('cua-driver 桌面驱动');
    expect(text).not.toContain('选择共享窗口');
    expect(text).not.toContain('共享闲置自动过期时间');
    expect(text).not.toContain('显示桌面共享状态指示条');
    expect(text).not.toContain('允许在窗口选择器中共享整个屏幕');

    // Delivery selector works cleanly
    const deliveryCombobox = container.querySelector(
      '[role="combobox"][aria-label="默认输入投递模式"]'
    ) as HTMLElement | null;
    expect(deliveryCombobox).not.toBeNull();
    expect(deliveryCombobox?.className).toContain('astryx-selector');

    await act(async () => {
      deliveryCombobox?.click();
    });

    const listbox = container.querySelector(
      '[role="listbox"][aria-label="默认输入投递模式"]'
    ) as HTMLElement | null;
    expect(listbox).not.toBeNull();
    const fgOption = Array.from(
      listbox?.querySelectorAll('[role="option"]') ?? []
    ).find((el) => el.textContent?.includes('前台投递')) as
      | HTMLElement
      | undefined;
    expect(fgOption).toBeDefined();
    await act(async () => {
      fgOption?.click();
    });
    expect(deliveryCombobox?.textContent).toContain('前台投递');
    expect(
      container.querySelector('[data-testid="settings-action-bar"]')
    ).not.toBeNull();

    // LocalAppPickerModal opens for blocklist selection
    const pickAppBtn = Array.from(container.querySelectorAll('button')).find(
      (btn) => btn.textContent?.includes('选择应用...')
    );
    expect(pickAppBtn).toBeDefined();

    await act(async () => {
      pickAppBtn?.click();
    });

    const appPickerDialog = container.querySelector(
      '[role="dialog"][aria-label="选择本机拒绝共享的应用"]'
    ) as HTMLElement | null;
    expect(appPickerDialog).not.toBeNull();
    expect(appPickerDialog?.textContent).toContain('微信');
    expect(appPickerDialog?.textContent).toContain('Weixin.exe');

    const closeAppPickerBtn = Array.from(
      appPickerDialog?.querySelectorAll('button') ?? []
    ).find((btn) => btn.textContent?.trim() === '取消');
    await act(async () => {
      closeAppPickerBtn?.click();
    });

    await act(async () => {
      root.unmount();
    });
    container.remove();
  });

  it('shows no Chinese in an English UI', async () => {
    document.documentElement.lang = 'en';
    const settings: ComputerToolsSettings = {
      enabled: true,
      envOverride: null,
      grantTimeoutSecs: 0,
      stopShortcut: 'Ctrl+Alt+Shift+Period',
      defaultStopShortcut: 'Ctrl+Alt+Shift+Period',
      allowForeground: true,
      defaultDelivery: 'background',
      defaultBlocklist: [
        { key: 'keychain', name: 'Keychain Access', blocked: true },
      ],
      customBlocklist: [],
      allowWindowTools: true,
      allowClipboard: true,
    } as ComputerToolsSettings;
    const activity = [
      { app: 'Notepad', action: 'snapshot', outcome: 'done', at: Date.now() },
    ];
    const invokeMock = vi.fn(
      async (handler: string, input?: Record<string, unknown> | null) => {
        const method =
          handler === 'surface.createSession' ? input?.rpcMethod : handler;
        if (method === 'computer.getSettings') return settings;
        if (method === 'computer.activity') return activity;
        if (method === 'computer.snapshotState') {
          return { settings, activity };
        }
        return {};
      }
    );
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);
    await act(async () => {
      root.render(
        React.createElement(ComputerUseSettingsView, {
          environment: {
            pluginId: 'dimo-plugin-computer-use',
            surfaceId: 'computer-use',
            slot: 'settings.page',
            invoke: invokeMock,
          },
        })
      );
    });

    expect(container.textContent).toContain('Global emergency stop shortcut');
    expect(container.textContent).toContain('Accessibility snapshot');
    expect(container.textContent).toContain('Keychain Access');
    expect(container.innerHTML).not.toMatch(/\p{Script=Han}/u);

    await act(async () => {
      document.documentElement.lang = 'zh-CN';
    });
    expect(container.textContent).toContain('全局紧急停止快捷键');
    expect(container.textContent).toContain('钥匙串访问');

    await act(async () => {
      root.unmount();
    });
    container.remove();
  });

  it('formats plain-object host invoke errors instead of rendering [object Object]', async () => {
    const invokeMock = vi.fn(async () =>
      Promise.reject({
        code: 'conflict',
        message: 'App surface session is missing or expired',
      })
    );

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        React.createElement(ComputerUseSettingsView, {
          environment: {
            pluginId: 'dimo-plugin-computer-use',
            surfaceId: 'computer-use',
            slot: 'settings.page',
            invoke: invokeMock,
          },
        })
      );
    });

    expect(container.textContent).not.toContain('[object Object]');
    expect(container.textContent).toContain(
      'App surface session is missing or expired'
    );

    await act(async () => {
      root.unmount();
    });
    container.remove();
  });

  it('mounts and renders against the real worker and dimo-computer-helper daemon', async () => {
    const fs = await import('node:fs');
    const os = await import('node:os');
    const { createWorkerHarness } = await import('@dimoai/plugin-sdk/testing');
    const workerModule = await import('../../runtime/worker.mjs');

    const tempDataDir = fs.mkdtempSync(
      path.join(os.tmpdir(), 'dimo-computer-view-e2e-')
    );
    process.env.DIMO_PLUGIN_DATA_DIR = tempDataDir;

    const worker = await createWorkerHarness(workerModule.default);
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          React.createElement(ComputerUseSettingsView, {
            environment: {
              pluginId: 'dimo-plugin-computer-use',
              surfaceId: 'computer-use',
              slot: 'settings.page',
              invoke: (handler: string, input?: Record<string, unknown> | null) =>
                worker.invoke(handler, input ?? {}),
            },
          })
        );
      });

      // Wait for async refreshLiveState to settle
      for (let i = 0; i < 10; i += 1) {
        if (container.textContent?.includes('能力设置')) break;
        await act(async () => {
          await new Promise((r) => setTimeout(r, 100));
        });
      }

      expect(container.querySelector('.settings-page-header')).toBeNull();
      expect(container.textContent).toContain('能力设置');
      expect(container.textContent).toContain('禁止访问的应用名单');
      expect(container.textContent).not.toContain('服务开关与实时共享');
      expect(container.textContent).not.toContain('驱动与系统权限');
      expect(container.textContent).not.toContain('选择共享窗口');
    } finally {
      await act(async () => {
        root.unmount();
      });
      container.remove();
      await worker.dispose();
    }
  });
});

describe('broker surface resolver helpers', () => {
  const pluginId = 'dimo-plugin-computer-use';

  it('reads catalog items from the host object or a bare array', () => {
    expect(
      catalogItems({
        generation: 4,
        items: [{ pluginId, id: 'computer-use', kind: 'settings_page', generation: 4 }],
      })
    ).toEqual([
      { pluginId, id: 'computer-use', kind: 'settings_page', generation: 4 },
    ]);
    expect(
      catalogItems([{ pluginId, id: 'computer-use', kind: 'settings_page', generation: 2 }])
    ).toHaveLength(1);
    expect(catalogItems(null)).toEqual([]);
    expect(catalogItems({ items: 'nope' })).toEqual([]);
  });

  it('keeps an id that is already an openable surface', () => {
    expect(
      resolveBrokerSurface(
        [
          { pluginId, id: 'computer-use', kind: 'settings_page', generation: 8 },
          { pluginId, id: 'older', kind: 'app_panel', generation: 2 },
        ],
        pluginId,
        'computer-use'
      )
    ).toEqual({ id: 'computer-use', generation: 8 });
  });
});
