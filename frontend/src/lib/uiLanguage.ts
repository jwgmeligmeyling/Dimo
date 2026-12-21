import { persistFrontendPreference } from '@/lib/frontendPreferences';
import { readLocalStorage, writeLocalStorage } from '@/lib/safeStorage';

/** Desktop mirrors frontend.language in settings.json. Web keeps a browser preference. */
export const SUPPORTED_LANGUAGES = ['zh-CN', 'en'] as const;
export type UiLanguage = (typeof SUPPORTED_LANGUAGES)[number];

export const LANGUAGE_LABELS: Record<UiLanguage, string> = {
  'zh-CN': '简体中文',
  en: 'English',
};

export const LANGUAGE_KEY = 'dimo:ui-language';
export const DEFAULT_LANGUAGE: UiLanguage = 'en';

function isSupported(value: string | null): value is UiLanguage {
  return value !== null && SUPPORTED_LANGUAGES.includes(value as UiLanguage);
}

export function getUiLanguage(): UiLanguage {
  const stored = readLocalStorage(LANGUAGE_KEY);
  if (isSupported(stored)) return stored;

  if (typeof navigator === 'undefined') return DEFAULT_LANGUAGE;
  const systemLanguage =
    (typeof window !== 'undefined' && window.dimoDesktop?.systemLocale) ||
    navigator.languages?.find((tag) => tag.trim()) ||
    navigator.language;
  return /^zh(?:[-_.]|$)/i.test(systemLanguage.trim()) ? 'zh-CN' : 'en';
}

export function persistUiLanguage(language: UiLanguage): void {
  writeLocalStorage(LANGUAGE_KEY, language);
  persistFrontendPreference(LANGUAGE_KEY, language);
}
