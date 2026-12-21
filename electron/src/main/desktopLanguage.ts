import fs from 'node:fs';
import path from 'node:path';

/** Mirrors `SUPPORTED_LANGUAGES` in `frontend/src/lib/uiLanguage.ts`. */
export type DesktopLanguage = 'zh-CN' | 'en';

/** Read by `utils::ui_locale`: GUI launches do not inherit `LANG`. */
export const SYSTEM_LOCALE_ENV = 'DIMO_SYSTEM_LOCALE';

export interface DesktopChromeCopy {
  newWindow: string;
  newWindowDescription: string;
  openSettings: string;
  openSettingsDescription: string;
  showDimo: string;
  hideWindow: string;
  quitDimo: string;
  file: string;
  edit: string;
  view: string;
  window: string;
}

export const DESKTOP_CHROME_COPY: Record<DesktopLanguage, DesktopChromeCopy> = {
  en: {
    newWindow: 'New Window',
    newWindowDescription: 'Open a new Dimo window',
    openSettings: 'Open Settings',
    openSettingsDescription: 'Open the Dimo settings window',
    showDimo: 'Show Dimo',
    hideWindow: 'Hide Window',
    quitDimo: 'Quit Dimo',
    file: 'File',
    edit: 'Edit',
    view: 'View',
    window: 'Window',
  },
  'zh-CN': {
    newWindow: '新建窗口',
    newWindowDescription: '打开新的 Dimo 窗口',
    openSettings: '打开设置',
    openSettingsDescription: '打开 Dimo 设置窗口',
    showDimo: '显示 Dimo',
    hideWindow: '隐藏窗口',
    quitDimo: '退出 Dimo',
    file: '文件',
    edit: '编辑',
    view: '显示',
    window: '窗口',
  },
};

export function desktopLanguageFromTag(tag: string | undefined): DesktopLanguage {
  return /^zh(?:[-_.]|$)/i.test(tag?.trim() ?? '') ? 'zh-CN' : 'en';
}

/**
 * Language for native chrome before the renderer reports the active one: the
 * stored preference, otherwise the system locale.
 */
export function resolveDesktopLanguage(
  dataDir: string | undefined,
  systemLocale: string
): DesktopLanguage {
  if (dataDir) {
    try {
      const settings = JSON.parse(
        fs.readFileSync(path.join(dataDir, 'settings.json'), 'utf8')
      ) as { frontend?: { language?: unknown } };
      const stored = settings.frontend?.language;
      if (stored === 'zh-CN' || stored === 'en') {
        return stored;
      }
    } catch {
      // No readable settings yet; the system locale decides.
    }
  }
  return desktopLanguageFromTag(systemLocale);
}
