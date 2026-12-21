//! Language folders of a Skill package: `<skill dir>/locales/<tag>/`.
//!
//! A language folder mirrors the Skill directory. Each file in it replaces the
//! base file at the same relative path for users of that UI language; a file it
//! lacks falls back to the base file. Skill packages are untrusted, so tags come
//! only from [`SKILL_LOCALE_TAGS`] and symlinks in a language folder are ignored.

use std::path::{Component, Path, PathBuf};

use crate::ui_locale::UiLocale;

/// Tags a Skill may ship. The base files serve every other UI language, so the
/// default language has no folder.
pub const SKILL_LOCALE_TAGS: &[(UiLocale, &str)] = &[(UiLocale::ZhCn, "zh-CN")];

/// The language folder of `skill_dir` for `locale`, if the Skill ships one.
pub fn skill_locale_dir(skill_dir: &Path, locale: UiLocale) -> Option<PathBuf> {
    let (_, tag) = SKILL_LOCALE_TAGS.iter().find(|(lang, _)| *lang == locale)?;
    let locales = skill_dir.join("locales");
    let dir = locales.join(tag);
    (is_real_dir(&locales) && is_real_dir(&dir)).then_some(dir)
}

/// The file to read for `locale` in place of `base_file`, a file inside
/// `skill_dir`. Returns `base_file` itself when there is no usable translation.
pub fn localized_skill_file(skill_dir: &Path, base_file: &Path, locale: UiLocale) -> PathBuf {
    translated_file(skill_dir, base_file, locale).unwrap_or_else(|| base_file.to_path_buf())
}

fn translated_file(skill_dir: &Path, base_file: &Path, locale: UiLocale) -> Option<PathBuf> {
    let mut path = skill_locale_dir(skill_dir, locale)?;
    let relative = base_file.strip_prefix(skill_dir).ok()?;
    let mut components = relative
        .components()
        .filter(|component| *component != Component::CurDir)
        .peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return None;
        };
        path.push(name);
        let file_type = std::fs::symlink_metadata(&path).ok()?.file_type();
        let expected = if components.peek().is_some() {
            file_type.is_dir()
        } else {
            file_type.is_file()
        };
        if !expected {
            return None;
        }
    }
    path.is_file().then_some(path)
}

fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "text").unwrap();
    }

    #[test]
    fn picks_the_translation_per_file_and_falls_back_to_the_base() {
        let temp = tempfile::tempdir().unwrap();
        let skill = temp.path().join("skill");
        write(skill.join("SKILL.md"));
        write(skill.join("references/a.md"));
        write(skill.join("references/b.md"));
        write(skill.join("locales/zh-CN/SKILL.md"));
        write(skill.join("locales/zh-CN/references/a.md"));
        let file = |name: &str, locale| localized_skill_file(&skill, &skill.join(name), locale);

        for name in ["SKILL.md", "references/a.md"] {
            assert_eq!(
                file(name, UiLocale::ZhCn),
                skill.join("locales/zh-CN").join(name)
            );
            assert_eq!(file(name, UiLocale::En), skill.join(name));
        }
        assert_eq!(
            file("./references/a.md", UiLocale::ZhCn),
            skill.join("locales/zh-CN/references/a.md")
        );
        for name in ["references/b.md", "references"] {
            assert_eq!(file(name, UiLocale::ZhCn), skill.join(name));
        }
    }

    #[test]
    fn never_leaves_the_language_folder() {
        let temp = tempfile::tempdir().unwrap();
        let skill = temp.path().join("skill");
        write(skill.join("SKILL.md"));
        write(skill.join("locales/zh-CN/SKILL.md"));
        write(skill.join("locales/secret.md"));
        write(temp.path().join("outside.md"));

        for base in [
            skill.join("../secret.md"),
            skill.join("references/../../secret.md"),
            temp.path().join("outside.md"),
            skill.clone(),
        ] {
            assert_eq!(localized_skill_file(&skill, &base, UiLocale::ZhCn), base);
        }
    }

    #[cfg(unix)]
    #[test]
    fn ignores_symlinks_in_or_as_the_language_folder() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        write(temp.path().join("outside/SKILL.md"));

        let linked_file = temp.path().join("linked-file");
        std::fs::create_dir_all(linked_file.join("locales/zh-CN")).unwrap();
        symlink(
            temp.path().join("outside/SKILL.md"),
            linked_file.join("locales/zh-CN/SKILL.md"),
        )
        .unwrap();

        let linked_folder = temp.path().join("linked-folder");
        std::fs::create_dir_all(linked_folder.join("locales")).unwrap();
        symlink(
            temp.path().join("outside"),
            linked_folder.join("locales/zh-CN"),
        )
        .unwrap();

        for skill in [linked_file, linked_folder] {
            let base = skill.join("SKILL.md");
            assert_eq!(localized_skill_file(&skill, &base, UiLocale::ZhCn), base);
        }
    }
}
