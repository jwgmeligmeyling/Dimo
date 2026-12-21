import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { DesktopChromeManager } from './chrome';
import { resolveDesktopLanguage } from './desktopLanguage';
import type { WindowManager } from './windows';

const menus = vi.hoisted(() => ({
  tray: vi.fn(),
  application: vi.fn(),
  dock: vi.fn(),
  tasks: vi.fn(),
}));

vi.mock('electron', () => ({
  app: {
    name: 'Dimo',
    isPackaged: true,
    dock: { setMenu: menus.dock },
    setUserTasks: menus.tasks,
  },
  Menu: {
    buildFromTemplate: (template: unknown) => template,
    setApplicationMenu: menus.application,
  },
  nativeImage: {
    createFromPath: () => ({ isEmpty: () => false, resize: () => ({}) }),
  },
  Tray: class {
    setToolTip() {}
    setContextMenu = menus.tray;
    on() {}
  },
}));

afterEach(() => {
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

describe('resolveDesktopLanguage', () => {
  it('uses only supported stored values, otherwise the system language', () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-lang-'));
    try {
      expect(resolveDesktopLanguage(undefined, '')).toBe('en');
      expect(resolveDesktopLanguage(dir, 'zh_TW.UTF-8')).toBe('zh-CN');
      expect(resolveDesktopLanguage(dir, 'zh.UTF-8')).toBe('zh-CN');
      for (const raw of [
        '{',
        'null',
        '{}',
        '{"frontend":{"language":42}}',
        '{"frontend":{"language":"bogus"}}',
      ]) {
        fs.writeFileSync(path.join(dir, 'settings.json'), raw);
        expect(resolveDesktopLanguage(dir, 'zh-Hans')).toBe('zh-CN');
        expect(resolveDesktopLanguage(dir, 'fr-FR')).toBe('en');
      }
      for (const language of ['en', 'zh-CN']) {
        fs.writeFileSync(
          path.join(dir, 'settings.json'),
          JSON.stringify({ frontend: { language } })
        );
        expect(
          resolveDesktopLanguage(dir, language === 'en' ? 'zh-CN' : 'en')
        ).toBe(language);
      }
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});

interface MenuItem {
  label?: string;
  submenu?: MenuItem[];
}

function labels(items: MenuItem[]): string[] {
  return items.flatMap(({ label, submenu }) => [
    ...(label ? [label] : []),
    ...labels(submenu ?? []),
  ]);
}

it.each(['darwin', 'win32', 'linux'])(
  'rebuilds native menus on %s',
  (platform) => {
    const original = process.platform;
    Object.defineProperty(process, 'platform', { value: platform });
    try {
      const chrome = new DesktopChromeManager({
        windows: { setTrayEnabled: vi.fn() } as unknown as WindowManager,
        defaultIconPath: __filename,
        language: 'en',
        onExitRequested: async () => {},
      });
      chrome.install();
      chrome.setLanguage('zh-CN');
      chrome.setLanguage('zh-CN');
      chrome.setLanguage('en');

      expect(menus.tray).toHaveBeenCalledTimes(3);
      expect(labels(menus.tray.mock.calls[0][0])).toEqual([
        'New Window',
        'Open Settings',
        'Show Dimo',
        'Hide Window',
        'Quit Dimo',
      ]);
      expect(labels(menus.tray.mock.calls[1][0])).toEqual([
        '新建窗口',
        '打开设置',
        '显示 Dimo',
        '隐藏窗口',
        '退出 Dimo',
      ]);
      if (platform === 'darwin') {
        expect(labels(menus.application.mock.calls[0][0])).toEqual([
          'Dimo',
          'New Window',
          'Open Settings',
          'Quit Dimo',
          'File',
          'New Window',
          'Open Settings',
          'Edit',
          'View',
          'Window',
        ]);
        expect(labels(menus.dock.mock.calls[0][0])).toEqual([
          'New Window',
          'Open Settings',
        ]);
        expect(labels(menus.application.mock.calls[1][0])).toEqual([
          'Dimo',
          '新建窗口',
          '打开设置',
          '退出 Dimo',
          '文件',
          '新建窗口',
          '打开设置',
          '编辑',
          '显示',
          '窗口',
        ]);
        expect(labels(menus.dock.mock.calls[1][0])).toEqual([
          '新建窗口',
          '打开设置',
        ]);
      } else {
        expect(menus.application).toHaveBeenCalledWith(null);
        expect(menus.dock).not.toHaveBeenCalled();
      }
      if (platform === 'win32') {
        expect(menus.tasks.mock.calls[0][0]).toMatchObject([
          { title: 'New Window', description: 'Open a new Dimo window' },
          {
            title: 'Open Settings',
            description: 'Open the Dimo settings window',
          },
        ]);
        expect(menus.tasks.mock.calls[1][0]).toMatchObject([
          { title: '新建窗口', description: '打开新的 Dimo 窗口' },
          { title: '打开设置', description: '打开 Dimo 设置窗口' },
        ]);
      } else {
        expect(menus.tasks).not.toHaveBeenCalled();
      }
      for (const menu of Object.values(menus)) {
        if (!menu.mock.calls.length) continue;
        expect(menu).toHaveBeenCalledTimes(3);
        const [initial, , rebuilt] = menu.mock.calls;
        // Exclude the executable path, which may contain a user's own text.
        const strings = JSON.stringify(initial, (key, value) =>
          key === 'program' || key === 'iconPath' ? undefined : value
        );
        expect(strings).not.toMatch(/\p{Script=Han}/u);
        expect(JSON.stringify(rebuilt)).toEqual(JSON.stringify(initial));
      }
    } finally {
      Object.defineProperty(process, 'platform', { value: original });
    }
  }
);
