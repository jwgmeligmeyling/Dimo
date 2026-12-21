/**
 * Text in the current UI language. The Host keeps `<html lang>` in sync with
 * the language setting, so call `tr` when rendering and do not store the result.
 */

export function uiLanguage() {
  const lang = globalThis.document?.documentElement?.lang || '';
  return /^zh\b/i.test(lang) ? 'zh-CN' : 'en';
}

export function tr(en, zh) {
  return uiLanguage() === 'zh-CN' ? zh : en;
}

/** Label of a select option: plain text, or a function for translated text. */
export function optionLabel(option) {
  return typeof option.label === 'function' ? option.label() : option.label;
}
