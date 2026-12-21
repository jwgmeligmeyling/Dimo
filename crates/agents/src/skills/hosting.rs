use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use workspace_utils::{
    skill_locale::{SKILL_LOCALE_TAGS, skill_locale_dir},
    ui_locale::UiLocale,
};

use super::{
    crud::{
        copy_dir_all, locate_skill_entry, place_skill, remove_if_exists, scan_all_skills,
        symlink_dir,
    },
    paths::{
        SkillHostingLayout, custom_skill_dirs, dimo_home_dir, display_path, global_scan_dirs,
        parse_agent_keys, skill_dirs, staging_dir, system_skill_hosting_layout, validate_skill_id,
    },
    types::{
        AgentSkillScope, CustomAgentSkillStorage, LocalSkill, PluginSkillProjectionResult,
        PluginSkillProjectionStatus, SkillError,
    },
};
use crate::{AgentKind, LocalizedText};

pub const HOST_MULTI_AGENT_PLUGIN_ID: &str = "host.multi-agent";
pub const HOST_MULTI_AGENT_SKILL_ID: &str = "dimo-bot";
pub const BOT_SKILL_PROJECTION_MARKER: &str = ".dimo-bot-skill-projection";
pub const BOT_SKILL_MANAGED_MARKER: &str = ".dimo-bot-skill-managed";
pub(super) const LEGACY_MULTI_AGENT_SKILL_ID: &str = "dimo-multi-agent";

const HOST_BOT_SKILL_FILES: &[(&str, LocalizedText)] = &[
    (
        "SKILL.md",
        LocalizedText::same(include_str!("dimo-bot/SKILL.md")),
    ),
    (
        "SPACE-RULES.md",
        LocalizedText::new(
            include_str!("dimo-bot/SPACE-RULES.md"),
            include_str!("dimo-bot/SPACE-RULES.zh-CN.md"),
        ),
    ),
    (
        "MEMORY.md",
        LocalizedText::new(
            include_str!("dimo-bot/MEMORY.md"),
            include_str!("dimo-bot/MEMORY.zh-CN.md"),
        ),
    ),
];

const BUILTIN_WORKFLOW_PULSE_OWNER: &str = "host.workflow-pulse";
const BUILTIN_WORKFLOW_PULSE_OWNER_FILE: &str = ".dimo-builtin-owner";
const BUILTIN_WORKFLOW_PULSE_SKILLS: &[(&str, LocalizedText)] = &[
    (
        "dimo-cli",
        LocalizedText::same(include_str!("dimo-cli/SKILL.md")),
    ),
    (
        "dimo-workflow-creator",
        LocalizedText::same(include_str!("dimo-workflow-creator/SKILL.md")),
    ),
    (
        "pulse-workflow-author",
        LocalizedText::same(include_str!("pulse-workflow-author/SKILL.md")),
    ),
    (
        "pulse-automation-architect",
        LocalizedText::same(include_str!("pulse-automation-architect/SKILL.md")),
    ),
    (
        "dimo-browser",
        LocalizedText::new(
            include_str!("dimo-browser/SKILL.md"),
            include_str!("dimo-browser/SKILL.zh-CN.md"),
        ),
    ),
    (
        "dimo-chat-visuals",
        LocalizedText::same(include_str!("dimo-chat-visuals/SKILL.md")),
    ),
];
const BOT_HOME_SHARED_BUILTIN_SKILLS: &[&str] = &["dimo-cli", "dimo-browser", "dimo-chat-visuals"];

pub(super) fn merge_hosting_destination(
    destinations: &mut BTreeMap<PathBuf, bool>,
    destination: PathBuf,
    selected: bool,
) {
    let destination = physical_path_key(&destination);
    destinations
        .entry(destination)
        .and_modify(|existing| *existing |= selected)
        .or_insert(selected);
}

pub(super) fn physical_path_key(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut lexical = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                lexical.pop();
            }
            other => lexical.push(other.as_os_str()),
        }
    }
    // Resolve the physical parent directory, but deliberately do not
    // canonicalize the final Skill entry. That entry may already be a managed
    // symlink to the Dimo central store; following it would turn the
    // destination key into the source itself and a subsequent replace would
    // delete the central copy.
    let Some(name) = lexical.file_name().map(|name| name.to_os_string()) else {
        return std::fs::canonicalize(&lexical).unwrap_or(lexical);
    };
    let mut ancestor = lexical.parent().unwrap_or_else(|| Path::new(""));
    let mut suffix = Vec::new();
    while !ancestor.exists() {
        let Some(name) = ancestor.file_name() else {
            break;
        };
        suffix.push(name.to_os_string());
        let Some(parent) = ancestor.parent() else {
            break;
        };
        ancestor = parent;
    }
    let mut normalized = std::fs::canonicalize(ancestor).unwrap_or_else(|_| ancestor.to_path_buf());
    for component in suffix.into_iter().rev() {
        normalized.push(component);
    }
    normalized.join(name)
}

/// Apply an exact hosting target set: present in selected agents (or all when
/// global), absent from the rest; recorded in the global store iff `global`.
///
/// `src` is a short-lived staging snapshot the caller deletes right after this
/// returns, so symlinks must never point at it. Global hosting first
/// materializes a real copy in the global store (~/.dimo/skills) and links
/// the agents to that; non-global hosting has no persistent link source, so
/// it always copies into the agent dirs regardless of `link`.
pub(super) fn apply_hosting(
    src: &Path,
    skill_id: &str,
    global: bool,
    agents: &BTreeSet<String>,
    link: bool,
    custom_targets: &[CustomAgentSkillStorage],
) -> Result<(), SkillError> {
    apply_hosting_with_layout(
        src,
        skill_id,
        global,
        agents,
        link,
        &system_skill_hosting_layout(),
        custom_targets,
    )
}

fn apply_hosting_with_layout(
    src: &Path,
    skill_id: &str,
    global: bool,
    agents: &BTreeSet<String>,
    link: bool,
    layout: &SkillHostingLayout,
    custom_targets: &[CustomAgentSkillStorage],
) -> Result<(), SkillError> {
    let dimo = layout.store.join(skill_id);
    let (agent_src, agent_link) = if global {
        place_skill(src, &dimo, false)?;
        (dimo.clone(), link)
    } else {
        (src.to_path_buf(), false)
    };

    // Multiple adapters can intentionally share a physical store (for
    // example Cline and a custom Agent using ~/.agents/skills). Collapse by
    // destination and OR the requested state so an unselected adapter can
    // never remove a skill that a selected adapter needs at the same path.
    let mut destinations: BTreeMap<PathBuf, bool> = BTreeMap::new();
    for (agent, dir) in &layout.agent_dirs {
        let dest = dir.join(skill_id);
        let selected = global || agents.contains(agent);
        merge_hosting_destination(&mut destinations, dest, selected);
    }
    for target in custom_targets {
        let Some(dir) = custom_skill_dirs(target, None)
            .into_iter()
            .find(|dir| dir.scope == AgentSkillScope::Global && !dir.read_only)
            .map(|dir| dir.path)
        else {
            continue;
        };
        let dest = dir.join(skill_id);
        let selected = global || agents.contains(&target.agent_id);
        merge_hosting_destination(&mut destinations, dest, selected);
    }
    for (dest, selected) in destinations {
        if selected {
            place_skill(&agent_src, &dest, agent_link)?;
        } else {
            remove_if_exists(&dest)?;
        }
    }
    if !global {
        remove_if_exists(&dimo)?;
    }
    Ok(())
}

/// Project a portable Plugin's Skill directories without overwriting entries
/// not owned by that Plugin. Sources are first copied into a stable Dimo
/// provenance store, then linked to Agent directories with copy fallback.
///
/// The call is declarative: `skills` is the complete set the Plugin currently
/// contributes, and any Skill this Plugin projected earlier but that is absent
/// now is removed from both the store and the Agent directories. The stable
/// copy holds the Skill text of the current UI language, so callers project
/// again after a language switch.
pub fn project_plugin_skills(
    plugin_id: &str,
    skills: &[(String, PathBuf)],
    agents: Vec<String>,
    link: bool,
) -> Result<Vec<PluginSkillProjectionResult>, SkillError> {
    let agents = parse_agent_keys(&agents, &[])?;
    project_plugin_skills_with_layout(
        plugin_id,
        skills,
        &agents,
        link,
        &system_skill_hosting_layout(),
        UiLocale::current(),
    )
}

// Keep ownership checks and filesystem changes together, including during disable.
static PLUGIN_FILES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Refresh existing copies only. Never create a binding, prune an unrelated
/// Skill, or recreate a projection removed since the catalog was read.
pub fn refresh_plugin_skill_language(
    plugin_id: &str,
    skills: &[(String, PathBuf)],
    desired: &BTreeSet<String>,
    layout: &SkillHostingLayout,
    locale: UiLocale,
) -> Result<(), SkillError> {
    validate_plugin_projection_id(plugin_id)?;
    let _guard = PLUGIN_FILES.lock().unwrap_or_else(|e| e.into_inner());
    for (id, file) in skills {
        let id = validate_skill_id(id)?;
        let stable = layout.store.join(".plugins").join(plugin_id).join(&id);
        if !owned_plugin_projection(&stable, plugin_id) {
            continue;
        }
        let Some(source) = file.parent() else {
            continue;
        };
        if !SKILL_LOCALE_TAGS
            .iter()
            .any(|(lang, _)| skill_locale_dir(source, *lang).is_some())
        {
            continue;
        }
        write_plugin_skill(plugin_id, &id, file, &stable, locale)?;
        for agent in desired {
            if let Some(dir) = layout.agent_dirs.get(agent) {
                let dest = physical_path_key(&dir.join(&id));
                // Symlinks already see the updated store.
                if !dest.is_symlink() && owned_plugin_projection(&dest, plugin_id) {
                    place_skill(&stable, &dest, false)?;
                }
            }
        }
    }
    Ok(())
}

fn write_plugin_skill(
    plugin_id: &str,
    skill_id: &str,
    file: &Path,
    stable: &Path,
    locale: UiLocale,
) -> Result<(), SkillError> {
    if file.file_name().and_then(|name| name.to_str()) != Some("SKILL.md")
        || !file.is_file()
        || file.is_symlink()
    {
        return Err(SkillError::Validation(format!(
            "Plugin Skill source is missing: {}",
            display_path(file)
        )));
    }
    let source = file
        .parent()
        .ok_or_else(|| SkillError::Validation("Plugin Skill has no parent directory".into()))?;
    remove_if_exists(stable)?;
    copy_skill_overlay(source, stable, Some(source)).map_err(|error| {
        SkillError::Other(workspace_utils::ui_text!(
            "Failed to copy skill to {}: {error}",
            "复制技能到 {} 失败: {error}",
            display_path(stable)
        ))
    })?;
    let localized = skill_locale_dir(source, locale)
        .map(|overlay| copy_skill_overlay(&overlay, stable, None))
        .transpose();
    // Record ownership even when that failed, so a retry is not a collision.
    std::fs::write(stable.join(".dimo-plugin-owner"), plugin_id).map_err(|error| {
        SkillError::Other(workspace_utils::ui_text!(
            "Failed to record the plugin skill source: {error}",
            "记录插件 Skill 来源失败: {error}"
        ))
    })?;
    localized.map_err(|error| {
        SkillError::Other(workspace_utils::ui_text!(
            "Failed to apply the language files of plugin skill {skill_id}: {error}",
            "应用插件 Skill {skill_id} 的语言文件失败: {error}"
        ))
    })?;
    Ok(())
}

/// Copy base files (excluding language folders) or apply the overlay. As in
/// [`workspace_utils::skill_locale::localized_skill_file`], symlinks are skipped
/// and the base entry stays where one side is a file and the other a directory.
fn copy_skill_overlay(src: &Path, dst: &Path, base: Option<&Path>) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if let Some(root) = base
            && src == root.join("locales")
            && SKILL_LOCALE_TAGS
                .iter()
                .any(|(_, tag)| entry.file_name() == *tag)
        {
            continue;
        }
        if file_type.is_dir() && !to.is_file() {
            copy_skill_overlay(&entry.path(), &to, base)?;
            if base == Some(src) && entry.file_name() == "locales" {
                let _ = std::fs::remove_dir(&to);
            }
        } else if file_type.is_file() && !to.is_dir() {
            std::fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

/// Absolute path of the host Bot skill: `~/.dimo/skills/dimo-bot`
/// (`$DIMO_HOME/skills/dimo-bot` when `DIMO_HOME` is set).
///
/// Session layer should point Space hidden sessions at this directory on
/// demand. Ordinary non-Space sessions must not load it from Agent CLI
/// global skill directories.
pub fn dimo_bot_skill_dir() -> PathBuf {
    let dir = dimo_home_dir()
        .join("skills")
        .join(HOST_MULTI_AGENT_SKILL_ID);
    if dir.is_absolute() {
        return dir;
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(&dir))
        .unwrap_or(dir)
}

fn host_multi_agent_projection_skill_ids() -> [String; 2] {
    [
        LEGACY_MULTI_AGENT_SKILL_ID.to_owned(),
        HOST_MULTI_AGENT_SKILL_ID.to_owned(),
    ]
}

/// Install or remove the host Bot skill.
///
/// The skill is written only to [`dimo_bot_skill_dir`]. Leftover projections
/// of `dimo-multi-agent` and `dimo-bot` in Agent CLI global skill dirs are
/// always cleaned first so ordinary sessions do not keep loading them.
pub fn sync_host_multi_agent_skill(enabled: bool) -> Result<(), SkillError> {
    sync_host_multi_agent_skill_with_layout(
        enabled,
        &system_skill_hosting_layout(),
        &dimo_bot_skill_dir(),
        UiLocale::current(),
    )
}

pub(super) fn sync_host_multi_agent_skill_with_layout(
    enabled: bool,
    layout: &SkillHostingLayout,
    dest: &Path,
    locale: UiLocale,
) -> Result<(), SkillError> {
    static SYNC_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SYNC_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    remove_plugin_skill_projections_with_layout(
        HOST_MULTI_AGENT_PLUGIN_ID,
        &host_multi_agent_projection_skill_ids(),
        layout,
    )?;
    if !enabled {
        return remove_if_exists(dest);
    }
    if let Ok(meta) = std::fs::symlink_metadata(dest)
        && (meta.file_type().is_symlink() || !meta.file_type().is_dir())
    {
        remove_if_exists(dest)?;
    }
    std::fs::create_dir_all(dest).map_err(|error| {
        SkillError::Other(workspace_utils::ui_text!(
            "Failed to create {}: {error}",
            "创建 {} 失败: {error}",
            display_path(dest)
        ))
    })?;

    if let Ok(entries) = std::fs::read_dir(dest) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let keep = name.to_str().is_some_and(|file_name| {
                HOST_BOT_SKILL_FILES
                    .iter()
                    .any(|(rel, _)| *rel == file_name)
            });
            if !keep {
                let _ = remove_if_exists(&entry.path());
            }
        }
    }

    for (relative_path, contents) in HOST_BOT_SKILL_FILES {
        let contents = contents.pick(locale);
        let file_path = dest.join(relative_path);
        if let Some(parent) = file_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if std::fs::read_to_string(&file_path).ok().as_deref() == Some(contents) {
            continue;
        }
        std::fs::write(&file_path, contents).map_err(|error| {
            SkillError::Other(workspace_utils::ui_text!(
                "Failed to write {}: {error}",
                "写入 {} 失败: {error}",
                display_path(&file_path)
            ))
        })?;
    }
    Ok(())
}

/// Whether every host Bot skill file under `dir` holds the `locale` text.
pub(super) fn host_bot_skill_is_current(dir: &Path, locale: UiLocale) -> bool {
    HOST_BOT_SKILL_FILES.iter().all(|(name, contents)| {
        std::fs::read_to_string(dir.join(name)).ok().as_deref() == Some(contents.pick(locale))
    })
}

/// Projects the host `dimo-bot`, `dimo-cli`, `dimo-browser`, and `dimo-chat-visuals`
/// Skills plus any per-Bot skills under `<bot_home>/skills/` into `<bot_home>`'s native Agent
/// workspace skill directories (`.agents/skills`, `.claude/skills`, plus any
/// dot-prefixed workspace skill directory required by `agent_id`).
///
/// Host Skills are rewritten first when they do not match the current UI
/// language, so a language switch reaches Bots on their next turn.
///
/// Ordinary non-Bot workspaces are never touched; `dimo-bot` stays isolated to Bot Homes.
pub fn sync_bot_home_skills(bot_home: &Path, agent_id: Option<&str>) -> Result<(), SkillError> {
    let host_skill_dir = dimo_bot_skill_dir();
    let locale = UiLocale::current();
    if !host_bot_skill_is_current(&host_skill_dir, locale) {
        let synced = sync_host_multi_agent_skill(true);
        if !host_skill_dir.join("SKILL.md").is_file() {
            synced?;
        }
    }
    if let Some(skills_parent) = host_skill_dir.parent() {
        let needs_builtin_sync = BOT_HOME_SHARED_BUILTIN_SKILLS.iter().any(|skill_id| {
            let expected = BUILTIN_WORKFLOW_PULSE_SKILLS
                .iter()
                .find(|(id, _)| id == skill_id)
                .map(|(_, content)| content.pick(locale));
            let current =
                std::fs::read_to_string(skills_parent.join(skill_id).join("SKILL.md")).ok();
            current.as_deref() != expected
        });
        if needs_builtin_sync {
            let _ = sync_builtin_workflow_pulse_skills();
        }
    }
    sync_bot_home_skills_with_host_dir(bot_home, agent_id, &host_skill_dir)
}

pub(super) fn sync_bot_home_skills_with_host_dir(
    bot_home: &Path,
    agent_id: Option<&str>,
    host_bot_skill_dir: &Path,
) -> Result<(), SkillError> {
    if !bot_home.is_dir() {
        return Ok(());
    }

    let mut desired: BTreeMap<String, PathBuf> = BTreeMap::new();
    if host_bot_skill_dir.join("SKILL.md").is_file() {
        desired.insert(
            HOST_MULTI_AGENT_SKILL_ID.to_owned(),
            host_bot_skill_dir.to_path_buf(),
        );
    }
    if let Some(skills_parent) = host_bot_skill_dir.parent() {
        for skill_id in BOT_HOME_SHARED_BUILTIN_SKILLS {
            let builtin_skill_dir = skills_parent.join(skill_id);
            if builtin_skill_dir.join("SKILL.md").is_file() {
                desired.insert((*skill_id).to_owned(), builtin_skill_dir);
            }
        }
    }

    let custom_skills_root = bot_home.join("skills");
    if let Ok(entries) = std::fs::read_dir(&custom_skills_root) {
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() || file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().trim().to_string();
            if name.is_empty()
                || name.starts_with('.')
                || name == HOST_MULTI_AGENT_SKILL_ID
                || !entry.path().join("SKILL.md").is_file()
            {
                continue;
            }
            desired.insert(name, entry.path());
        }
    }

    let target_roots = bot_home_skill_projection_roots(bot_home, agent_id);
    for (top_dot_dir, skills_root) in target_roots {
        std::fs::create_dir_all(&skills_root).map_err(|error| {
            SkillError::Other(workspace_utils::ui_text!(
                "Failed to create {}: {error}",
                "创建 {} 失败: {error}",
                display_path(&skills_root)
            ))
        })?;
        let marker = top_dot_dir.join(BOT_SKILL_PROJECTION_MARKER);
        if !marker.is_file() {
            let _ = std::fs::write(&marker, "dimo-bot-home-skill-projection\n");
        }

        if let Ok(existing) = std::fs::read_dir(&skills_root) {
            for entry in existing.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if desired.contains_key(&name) {
                    continue;
                }
                let entry_path = entry.path();
                let is_managed = entry
                    .file_type()
                    .map(|ft| ft.is_symlink())
                    .unwrap_or(false)
                    || entry_path.join(BOT_SKILL_MANAGED_MARKER).is_file();
                if is_managed {
                    let _ = remove_if_exists(&entry_path);
                }
            }
        }

        for (skill_id, src_dir) in &desired {
            let dest = skills_root.join(skill_id);
            sync_single_bot_skill_entry(src_dir, &dest)?;
        }
    }

    Ok(())
}

fn bot_home_skill_projection_roots(
    bot_home: &Path,
    agent_id: Option<&str>,
) -> Vec<(PathBuf, PathBuf)> {
    let mut roots: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for top in [".agents", ".claude"] {
        let dot_dir = bot_home.join(top);
        roots.insert(dot_dir.join("skills"), dot_dir);
    }

    if let Some(agent) = agent_id.and_then(AgentKind::from_lenient) {
        for dir in skill_dirs(agent, Some(bot_home)) {
            if dir.scope != AgentSkillScope::Project {
                continue;
            }
            let Ok(rel) = dir.path.strip_prefix(bot_home) else {
                continue;
            };
            let Some(std::path::Component::Normal(first)) = rel.components().next() else {
                continue;
            };
            let Some(first_str) = first.to_str() else {
                continue;
            };
            // Only project into dot-prefixed Agent directories; never mirror into `<bot_home>/skills/`.
            if !first_str.starts_with('.') {
                continue;
            }
            let dot_dir = bot_home.join(first_str);
            roots.insert(dir.path, dot_dir);
        }
    }

    roots
        .into_iter()
        .map(|(skills_root, dot_dir)| (dot_dir, skills_root))
        .collect()
}

fn sync_single_bot_skill_entry(src: &Path, dest: &Path) -> Result<(), SkillError> {
    if let Ok(meta) = std::fs::symlink_metadata(dest) {
        if meta.file_type().is_symlink() {
            if std::fs::read_link(dest).ok().as_deref() == Some(src) {
                return Ok(());
            }
            remove_if_exists(dest)?;
        } else if meta.file_type().is_dir() {
            if dest.join(BOT_SKILL_MANAGED_MARKER).is_file()
                && dirs_match_ignoring_marker(src, dest)
            {
                return Ok(());
            }
            if dest.join(BOT_SKILL_MANAGED_MARKER).is_file() {
                remove_if_exists(dest)?;
            } else {
                // Respect unmanaged user-created entries inside `.agents/skills` or `.claude/skills`.
                return Ok(());
            }
        } else {
            return Ok(());
        }
    }

    if symlink_dir(src, dest).is_ok() {
        return Ok(());
    }
    copy_dir_all(src, dest).map_err(|error| {
        SkillError::Other(workspace_utils::ui_text!(
            "Failed to copy skill to {}: {error}",
            "复制技能到 {} 失败: {error}",
            display_path(dest)
        ))
    })?;
    let _ = std::fs::write(dest.join(BOT_SKILL_MANAGED_MARKER), "managed\n");
    Ok(())
}

fn dirs_match_ignoring_marker(src: &Path, dest: &Path) -> bool {
    let Ok(src_entries) = std::fs::read_dir(src) else {
        return false;
    };
    let Ok(dest_entries) = std::fs::read_dir(dest) else {
        return false;
    };

    let mut src_map = BTreeMap::new();
    for entry in src_entries.flatten() {
        let name = entry.file_name();
        if name == BOT_SKILL_MANAGED_MARKER {
            continue;
        }
        src_map.insert(name, entry.path());
    }

    let mut dest_map = BTreeMap::new();
    for entry in dest_entries.flatten() {
        let name = entry.file_name();
        if name == BOT_SKILL_MANAGED_MARKER {
            continue;
        }
        dest_map.insert(name, entry.path());
    }

    if src_map.len() != dest_map.len() {
        return false;
    }

    for (name, src_path) in src_map {
        let Some(dest_path) = dest_map.get(&name) else {
            return false;
        };
        if src_path.is_dir() && dest_path.is_dir() {
            if !dirs_match_ignoring_marker(&src_path, dest_path) {
                return false;
            }
        } else if src_path.is_file() && dest_path.is_file() {
            if std::fs::read(&src_path).ok() != std::fs::read(dest_path).ok() {
                return false;
            }
        } else {
            return false;
        }
    }

    true
}

/// Project all built-in host skills (`dimo-cli`, `dimo-browser`, `dimo-chat-visuals`,
/// Workflow & Pulse authoring skills) into `~/.dimo/skills` and every supported Agent CLI
/// global skill directory so CLI-first workflows work out of the box without
/// enabling any external plugin.
pub fn sync_builtin_host_skills() -> Result<(), SkillError> {
    sync_builtin_workflow_pulse_skills()
}

/// Project built-in CLI, Browser, Workflow & Pulse authoring skills into
/// `~/.dimo/skills` and every supported Agent CLI global skill directory.
pub fn sync_builtin_workflow_pulse_skills() -> Result<(), SkillError> {
    sync_builtin_workflow_pulse_skills_with_layout(
        &system_skill_hosting_layout(),
        UiLocale::current(),
    )
}

pub(super) fn sync_builtin_workflow_pulse_skills_with_layout(
    layout: &SkillHostingLayout,
    locale: UiLocale,
) -> Result<(), SkillError> {
    static SYNC_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SYNC_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    for (skill_id, contents) in BUILTIN_WORKFLOW_PULSE_SKILLS {
        let contents = contents.pick(locale);
        let store_dir = layout.store.join(skill_id);
        if let Ok(meta) = std::fs::symlink_metadata(&store_dir)
            && (meta.file_type().is_symlink() || !meta.file_type().is_dir())
        {
            remove_if_exists(&store_dir)?;
        }
        std::fs::create_dir_all(&store_dir).map_err(|error| {
            SkillError::Other(workspace_utils::ui_text!(
                "Failed to create {}: {error}",
                "创建 {} 失败: {error}",
                display_path(&store_dir)
            ))
        })?;

        let skill_md = store_dir.join("SKILL.md");
        if std::fs::read_to_string(&skill_md).ok().as_deref() != Some(contents) {
            std::fs::write(&skill_md, contents).map_err(|error| {
                SkillError::Other(workspace_utils::ui_text!(
                    "Failed to write {}: {error}",
                    "写入 {} 失败: {error}",
                    display_path(&skill_md)
                ))
            })?;
        }
        let owner_file = store_dir.join(BUILTIN_WORKFLOW_PULSE_OWNER_FILE);
        if std::fs::read_to_string(&owner_file).ok().as_deref()
            != Some(BUILTIN_WORKFLOW_PULSE_OWNER)
        {
            std::fs::write(&owner_file, BUILTIN_WORKFLOW_PULSE_OWNER).map_err(|error| {
                SkillError::Other(workspace_utils::ui_text!(
                    "Failed to write {}: {error}",
                    "写入 {} 失败: {error}",
                    display_path(&owner_file)
                ))
            })?;
        }

        let mut destinations = BTreeMap::new();
        for dir in layout.agent_dirs.values() {
            merge_hosting_destination(&mut destinations, dir.join(skill_id), true);
        }
        for (dest, _) in destinations {
            let owned_by_legacy_plugin = has_plugin_owner_marker(&dest);
            let owned_by_builtin =
                std::fs::read_to_string(dest.join(BUILTIN_WORKFLOW_PULSE_OWNER_FILE))
                    .ok()
                    .as_deref()
                    == Some(BUILTIN_WORKFLOW_PULSE_OWNER);
            let exists = std::fs::symlink_metadata(&dest).is_ok();
            if exists && !owned_by_legacy_plugin && !owned_by_builtin {
                continue;
            }
            let needs_update = owned_by_legacy_plugin
                || !exists
                || std::fs::read_to_string(dest.join("SKILL.md"))
                    .ok()
                    .as_deref()
                    != Some(contents);
            if needs_update {
                place_skill(&store_dir, &dest, true)?;
            }
        }
    }
    Ok(())
}

pub fn remove_plugin_skill_projections(
    plugin_id: &str,
    skill_ids: &[String],
) -> Result<(), SkillError> {
    remove_plugin_skill_projections_with_layout(
        plugin_id,
        skill_ids,
        &system_skill_hosting_layout(),
    )
}

pub(super) fn remove_plugin_skill_projections_with_layout(
    plugin_id: &str,
    skill_ids: &[String],
    layout: &SkillHostingLayout,
) -> Result<(), SkillError> {
    let _guard = PLUGIN_FILES.lock().unwrap_or_else(|e| e.into_inner());
    validate_plugin_projection_id(plugin_id)?;
    for skill_id in skill_ids {
        let skill_id = validate_skill_id(skill_id)?;
        for directory in layout.agent_dirs.values() {
            let destination = physical_path_key(&directory.join(&skill_id));
            if owned_plugin_projection(&destination, plugin_id) {
                remove_if_exists(&destination)?;
            }
        }
    }
    let store = layout.store.join(".plugins").join(plugin_id);
    remove_if_exists(&store)
}

/// Skill ids currently materialized in a Plugin's stable Skill store.
fn stored_plugin_skill_ids(layout: &SkillHostingLayout, plugin_id: &str) -> Vec<String> {
    let store = layout.store.join(".plugins").join(plugin_id);
    let Ok(entries) = std::fs::read_dir(&store) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .collect()
}

/// Drop one Skill's projection from every Agent directory and from the stable
/// store, leaving sibling Skills of the same Plugin untouched.
///
/// Unlike [`remove_plugin_skill_projections_with_layout`] this never removes
/// the Plugin's store directory itself, so it is safe to run for a subset of a
/// Plugin's Skills.
fn prune_plugin_skill_projection_with_layout(
    layout: &SkillHostingLayout,
    plugin_id: &str,
    skill_id: &str,
) -> Result<(), SkillError> {
    let skill_id = validate_skill_id(skill_id)?;
    for directory in layout.agent_dirs.values() {
        let destination = physical_path_key(&directory.join(&skill_id));
        if owned_plugin_projection(&destination, plugin_id) {
            remove_if_exists(&destination)?;
        }
    }
    remove_if_exists(
        &layout
            .store
            .join(".plugins")
            .join(plugin_id)
            .join(&skill_id),
    )
}

pub(super) fn project_plugin_skills_with_layout(
    plugin_id: &str,
    skills: &[(String, PathBuf)],
    agents: &BTreeSet<String>,
    link: bool,
    layout: &SkillHostingLayout,
    locale: UiLocale,
) -> Result<Vec<PluginSkillProjectionResult>, SkillError> {
    let _guard = PLUGIN_FILES.lock().unwrap_or_else(|e| e.into_inner());
    validate_plugin_projection_id(plugin_id)?;
    // Projection is declarative: once this returns, the stable store holds
    // exactly `skills`. Whatever a previous projection left behind — a domain
    // that has since been switched off, or a Skill a package upgrade dropped —
    // is pruned first, so Agent directories cannot keep serving entries the
    // Plugin no longer contributes.
    let desired = skills
        .iter()
        .map(|(skill_id, _)| skill_id.as_str())
        .collect::<BTreeSet<_>>();
    for stale in stored_plugin_skill_ids(layout, plugin_id) {
        if !desired.contains(stale.as_str()) {
            prune_plugin_skill_projection_with_layout(layout, plugin_id, &stale)?;
        }
    }
    let mut results = Vec::new();
    for (skill_id, skill_file) in skills {
        let skill_id = validate_skill_id(skill_id)?;
        let stable = layout
            .store
            .join(".plugins")
            .join(plugin_id)
            .join(&skill_id);
        write_plugin_skill(plugin_id, &skill_id, skill_file, &stable, locale)?;

        for (agent_id, directory) in &layout.agent_dirs {
            let destination = physical_path_key(&directory.join(&skill_id));
            if agents.contains(agent_id) {
                if std::fs::symlink_metadata(&destination).is_ok()
                    && !owned_plugin_projection(&destination, plugin_id)
                {
                    results.push(PluginSkillProjectionResult {
                        skill_id: skill_id.clone(),
                        agent_id: agent_id.clone(),
                        status: PluginSkillProjectionStatus::Collision,
                        message: Some(format!(
                            "Skill `{skill_id}` already exists and is not owned by plugin `{plugin_id}`"
                        )),
                    });
                    continue;
                }
                place_skill(&stable, &destination, link)?;
                results.push(PluginSkillProjectionResult {
                    skill_id: skill_id.clone(),
                    agent_id: agent_id.clone(),
                    status: PluginSkillProjectionStatus::Projected,
                    message: None,
                });
            } else if owned_plugin_projection(&destination, plugin_id) {
                remove_if_exists(&destination)?;
                results.push(PluginSkillProjectionResult {
                    skill_id: skill_id.clone(),
                    agent_id: agent_id.clone(),
                    status: PluginSkillProjectionStatus::Removed,
                    message: None,
                });
            }
        }
    }
    Ok(results)
}

fn validate_plugin_projection_id(plugin_id: &str) -> Result<(), SkillError> {
    if matches!(plugin_id, "" | "." | "..")
        || !plugin_id.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
        })
    {
        return Err(SkillError::Validation(format!(
            "Invalid plugin ID for Skill projection: {plugin_id}"
        )));
    }
    Ok(())
}

pub(super) fn owned_plugin_projection(path: &Path, plugin_id: &str) -> bool {
    // Projections created before the Dimo rename carry the old marker name;
    // still recognize them so their Skills are refreshed instead of orphaned.
    [".dimo-plugin-owner", ".vibex-plugin-owner"]
        .iter()
        .filter_map(|marker| std::fs::read_to_string(path.join(marker)).ok())
        .any(|owner| owner == plugin_id)
}

fn has_plugin_owner_marker(path: &Path) -> bool {
    [".dimo-plugin-owner", ".vibex-plugin-owner"]
        .iter()
        .any(|marker| path.join(marker).is_file())
}

pub async fn set_skill_hosting_with_custom_targets(
    skill_id: String,
    global: bool,
    apps: Vec<String>,
    link: bool,
    custom_targets: Vec<CustomAgentSkillStorage>,
) -> Result<Vec<LocalSkill>, SkillError> {
    let id = validate_skill_id(&skill_id)?;
    let agents = parse_agent_keys(&apps, &custom_targets)?;
    let located = locate_skill_entry(&id, &custom_targets)
        .ok_or_else(|| SkillError::NotFound(format!("Skill not found: {id}")))?;

    // Snapshot the source into staging first so re-hosting never reads from a
    // target it is about to overwrite or remove.
    let staging = staging_dir();
    let src = staging.join(&id);
    std::fs::create_dir_all(&src).map_err(|e| {
        SkillError::Other(workspace_utils::ui_text!(
            "Failed to create staging folder: {e}",
            "创建暂存目录失败: {e}"
        ))
    })?;
    let snapshot = if located.is_dir() {
        copy_dir_all(&located, &src)
    } else {
        std::fs::copy(&located, src.join("SKILL.md")).map(|_| ())
    };

    let result = snapshot
        .map_err(|e| {
            SkillError::Other(workspace_utils::ui_text!(
                "Failed to snapshot skill: {e}",
                "快照技能失败: {e}"
            ))
        })
        .and_then(|_| apply_hosting(&src, &id, global, &agents, link, &custom_targets));

    let _ = std::fs::remove_dir_all(&staging);
    result?;
    Ok(scan_all_skills(&custom_targets).await)
}

pub async fn uninstall_skill_with_custom_targets(
    skill_id: String,
    custom_targets: Vec<CustomAgentSkillStorage>,
) -> Result<Vec<LocalSkill>, SkillError> {
    let id = validate_skill_id(&skill_id)?;
    for dir in global_scan_dirs(&custom_targets) {
        remove_if_exists(&dir.path.join(&id))?;
        remove_if_exists(&dir.path.join(format!("{id}.md")))?;
    }
    Ok(scan_all_skills(&custom_targets).await)
}
