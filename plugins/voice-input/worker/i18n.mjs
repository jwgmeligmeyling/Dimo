/**
 * Text in the UI language of the App, which sends it with every invocation as
 * `uiLanguage`: the Worker process cannot see the Host's language setting.
 */

let current = 'en';

export function setUiLanguage(tag) {
  if (typeof tag === 'string' && tag) {
    current = /^zh\b/i.test(tag) ? 'zh-CN' : 'en';
  }
}

export function tr(en, zh) {
  return current === 'zh-CN' ? zh : en;
}
