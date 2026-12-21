import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';

import { desktopShellCall, isLocalDesktopHost } from '@/lib/desktopShell';

/**
 * Mirrors the active UI language onto the native menus, tray and jump list.
 * Renders nothing; best-effort, like {@link ./TrayBadgeSync}.
 */
export function NativeLanguageSync() {
  const { i18n } = useTranslation();
  const language = i18n.language;

  useEffect(() => {
    if (!isLocalDesktopHost()) return;
    void desktopShellCall('set_ui_language', { language }).catch(() => {});
  }, [language]);

  return null;
}
