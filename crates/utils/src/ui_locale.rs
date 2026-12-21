//! Host-side view of the Dimo UI language.
//!
//! Both the text a person reads (errors, labels, notices) and the prompts an
//! agent reads are maintained in English and Chinese. Short text uses
//! [`crate::ui_text!`] or [`UiLocale::pick`]. Prompt builders take a
//! [`UiLocale`] argument, resolved with [`UiLocale::current`] at the delivery
//! edge, so both variants stay testable without process-global state.
//!
//! Anything that parses stored text must accept the markers of both languages:
//! the UI language can change while conversations persist.

use std::sync::atomic::{AtomicU8, Ordering};

/// System locale reported by the desktop shell. GUI launches on macOS and
/// Windows do not inherit `LANG`, so Electron passes it explicitly.
pub const SYSTEM_LOCALE_ENV: &str = "DIMO_SYSTEM_LOCALE";

static CURRENT: AtomicU8 = AtomicU8::new(UiLocale::En as u8);

/// Languages the UI ships. Mirrors `SUPPORTED_LANGUAGES` in
/// `frontend/src/lib/uiLanguage.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum UiLocale {
    En = 0,
    ZhCn = 1,
}

impl UiLocale {
    /// Any Chinese tag selects Chinese; every other language uses English.
    pub fn from_tag(tag: &str) -> Self {
        let primary = tag.trim().split(['-', '_', '.']).next().unwrap_or("");
        if primary.eq_ignore_ascii_case("zh") {
            Self::ZhCn
        } else {
            Self::En
        }
    }

    /// The explicit UI preference wins, then the first non-empty system locale.
    pub fn resolve<'a>(
        preference: Option<&'a str>,
        system: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        preference
            .filter(|tag| matches!(*tag, "en" | "zh-CN"))
            .into_iter()
            .chain(system)
            .find(|tag| !tag.trim().is_empty())
            .map_or(Self::En, Self::from_tag)
    }

    pub fn current() -> Self {
        if CURRENT.load(Ordering::Relaxed) == Self::ZhCn as u8 {
            Self::ZhCn
        } else {
            Self::En
        }
    }

    pub fn pick<T>(self, en: T, zh: T) -> T {
        match self {
            Self::En => en,
            Self::ZhCn => zh,
        }
    }
}

/// Re-resolves the process locale from the stored `frontend.language`
/// preference, falling back to the system locale. Returns whether it changed.
pub fn refresh(preference: Option<&str>) -> bool {
    let system: Vec<String> = [SYSTEM_LOCALE_ENV, "LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .collect();
    let locale = UiLocale::resolve(preference, system.iter().map(String::as_str));
    CURRENT.swap(locale as u8, Ordering::Relaxed) != locale as u8
}

/// [`refresh`] from the settings document on disk. A missing or malformed file
/// counts as "no preference".
pub fn refresh_from_settings(path: &std::path::Path) -> bool {
    refresh(read_preference(path).as_deref())
}

fn read_preference(path: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|document| {
            document
                .pointer("/frontend/language")?
                .as_str()
                .map(str::to_owned)
        })
}

/// Formats user-visible text in the current UI language:
/// `ui_text!("Failed to read {path}", "读取 {path} 失败")`.
#[macro_export]
macro_rules! ui_text {
    ($en:literal, $zh:literal $(, $($arg:tt)*)?) => {
        match $crate::ui_locale::UiLocale::current() {
            $crate::ui_locale::UiLocale::En => ::std::format!($en $(, $($arg)*)?),
            $crate::ui_locale::UiLocale::ZhCn => ::std::format!($zh $(, $($arg)*)?),
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_wins_over_system_locale() {
        assert_eq!(UiLocale::resolve(Some("en"), ["zh_CN.UTF-8"]), UiLocale::En);
        assert_eq!(UiLocale::resolve(Some("zh-CN"), ["en-US"]), UiLocale::ZhCn);
    }

    #[test]
    fn settings_preference_is_optional_and_only_accepts_supported_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(read_preference(&path), None);
        for (raw, expected) in [
            (r#"{"frontend":{"language":"en"}}"#, Some("en")),
            (r#"{"frontend":{"language":"zh-CN"}}"#, Some("zh-CN")),
            (r#"{"language":"zh-CN"}"#, None),
            (r#"{"frontend":{"language":null}}"#, None),
            (r#"{"frontend":{"language":42}}"#, None),
            ("{", None),
        ] {
            std::fs::write(&path, raw).unwrap();
            assert_eq!(read_preference(&path).as_deref(), expected);
        }
        for invalid in ["", "bogus", "zh-TW"] {
            let raw = serde_json::json!({"frontend": {"language": invalid}});
            std::fs::write(&path, raw.to_string()).unwrap();
            let preference = read_preference(&path);
            for system in ["zh-CN", "en"] {
                assert_eq!(
                    UiLocale::resolve(preference.as_deref(), [system]),
                    UiLocale::from_tag(system)
                );
            }
        }
    }

    #[test]
    fn system_locale_applies_without_preference() {
        assert_eq!(UiLocale::resolve(None, ["", "zh_TW.UTF-8"]), UiLocale::ZhCn);
        assert_eq!(UiLocale::resolve(None, ["en_GB", "zh_CN"]), UiLocale::En);
        assert_eq!(UiLocale::resolve(None, ["nl-NL"]), UiLocale::En);
        assert_eq!(UiLocale::resolve(None, []), UiLocale::En);
    }

    #[test]
    fn ui_text_defaults_to_english_and_captures_arguments() {
        let path = "a.json";
        assert_eq!(ui_text!("read {path}", "读取 {path}"), "read a.json");
        assert_eq!(ui_text!("exit {}", "退出 {}", 3), "exit 3");
    }
}
