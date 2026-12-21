use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use tokio::fs;

use super::{
    paths::{
        allows_markdown_file, custom_skill_dirs, dimo_skills_dir, display_path, global_scan_dirs,
        resolved_skill_dirs, skill_dirs, validate_skill_id,
    },
    types::{
        ALL_AGENTS, AgentSkillContent, AgentSkillItem, AgentSkillLocation, AgentSkillScope,
        AgentSkillsListResult, CustomAgentSkillStorage, LocalSkill, LocalSkillContent, SkillDir,
        SkillError, skills_surface,
    },
};
use crate::AgentKind;

/// Parse a `short-description` / `description` value from YAML frontmatter.
pub(super) fn parse_frontmatter_description(content: &str) -> Option<String> {
    let trimmed = content.trim_start();
    let rest = trimmed.strip_prefix("---")?;
    let end = rest.find("\n---")?;
    let frontmatter = &rest[..end];

    let mut description = None;
    for line in frontmatter.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("short-description:") {
            let value = value.trim().trim_matches(['"', '\'']).trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
        if description.is_none()
            && let Some(value) = line.strip_prefix("description:")
        {
            let value = value.trim().trim_matches(['"', '\'']).trim();
            if !value.is_empty() {
                description = Some(value.to_string());
            }
        }
    }
    description
}

async fn read_skill_description(skill_path: &Path) -> Option<String> {
    let content_path = skill_content_path(skill_path)?;
    let content = fs::read_to_string(&content_path).await.ok()?;
    parse_frontmatter_description(&content)
}

/// The markdown file holding a skill's content, given its on-disk entry (a
/// directory with `SKILL.md`, or a flat `.md` file).
pub(super) fn skill_content_path(skill_path: &Path) -> Option<PathBuf> {
    if skill_path.is_dir() {
        for candidate in ["SKILL.md", "skill.md"] {
            let path = skill_path.join(candidate);
            if path.exists() {
                return Some(path);
            }
        }
        None
    } else if skill_path.extension().and_then(|e| e.to_str()) == Some("md") {
        Some(skill_path.to_path_buf())
    } else {
        None
    }
}

const MAX_SKILL_NESTING: u32 = 4;

pub(super) async fn list_skills_in_dir(dir: &SkillDir, allow_md: bool) -> Vec<AgentSkillItem> {
    let mut items = Vec::new();
    let mut stack = vec![(dir.path.clone(), 0_u32)];
    while let Some((path, depth)) = stack.pop() {
        if depth > MAX_SKILL_NESTING {
            continue;
        }
        let Ok(mut entries) = fs::read_dir(&path).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let entry_path = entry.path();
            let Some(name) = entry_path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if entry_path.is_dir() {
                if skill_content_path(&entry_path).is_some() {
                    items.push(AgentSkillItem {
                        id: name.to_string(),
                        scope: dir.scope,
                        path: display_path(&entry_path),
                        description: read_skill_description(&entry_path).await,
                        read_only: dir.read_only,
                    });
                } else {
                    stack.push((entry_path, depth + 1));
                }
            } else if allow_md && entry_path.extension().and_then(|e| e.to_str()) == Some("md") {
                let id = entry_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(name)
                    .to_string();
                items.push(AgentSkillItem {
                    id,
                    scope: dir.scope,
                    path: display_path(&entry_path),
                    description: read_skill_description(&entry_path).await,
                    read_only: dir.read_only,
                });
            }
        }
    }
    items
}

fn scope_rank(scope: AgentSkillScope) -> u8 {
    match scope {
        AgentSkillScope::Global => 0,
        AgentSkillScope::Project => 1,
    }
}

fn workspace_dir(workspace_path: Option<String>) -> Option<PathBuf> {
    workspace_path
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

fn is_bot_home_workspace(workspace: &Path) -> bool {
    workspace.join("bot.json").is_file()
}

fn augment_bot_home_skill_dirs(dirs: &mut Vec<SkillDir>, workspace: Option<&Path>) {
    let Some(ws) = workspace.filter(|path| is_bot_home_workspace(path)) else {
        return;
    };

    let bot_skills_dir = ws.join("skills");
    if !dirs.iter().any(|dir| dir.path == bot_skills_dir) {
        let insert_at = dirs
            .iter()
            .position(|dir| dir.scope == AgentSkillScope::Project)
            .unwrap_or(dirs.len());
        dirs.insert(
            insert_at,
            SkillDir {
                scope: AgentSkillScope::Project,
                path: bot_skills_dir,
                read_only: false,
            },
        );
    }

    let projected_agents_dir = ws.join(".agents").join("skills");
    if !dirs.iter().any(|dir| dir.path == projected_agents_dir) {
        dirs.push(SkillDir {
            scope: AgentSkillScope::Project,
            path: projected_agents_dir,
            read_only: true,
        });
    }
}

pub async fn list_agent_skills_with_storage(
    agent_type: String,
    workspace_path: Option<String>,
    storage: Option<CustomAgentSkillStorage>,
) -> Result<AgentSkillsListResult, SkillError> {
    let workspace = workspace_dir(workspace_path);
    let is_bot_home = workspace.as_deref().is_some_and(is_bot_home_workspace);
    let (mut dirs, allow_md, resolved_known_agent) =
        match resolved_skill_dirs(&agent_type, storage.as_ref(), workspace.as_deref()) {
            Ok((dirs, allow_md)) => (dirs, allow_md, true),
            Err(_) if is_bot_home => (Vec::new(), false, false),
            Err(_) => {
                return Ok(AgentSkillsListResult {
                    supported: false,
                    global_supported: false,
                    project_supported: false,
                    locations: Vec::new(),
                    skills: Vec::new(),
                });
            }
        };
    augment_bot_home_skill_dirs(&mut dirs, workspace.as_deref());

    let locations = dirs
        .iter()
        .map(|dir| AgentSkillLocation {
            scope: dir.scope,
            path: display_path(&dir.path),
            exists: dir.path.exists(),
            read_only: dir.read_only,
        })
        .collect();

    let mut seen: BTreeSet<(u8, String)> = BTreeSet::new();
    let mut skills = Vec::new();
    for dir in &dirs {
        for item in list_skills_in_dir(dir, allow_md).await {
            if seen.insert((scope_rank(item.scope), item.id.clone())) {
                skills.push(item);
            }
        }
    }
    skills.sort_by(|a, b| {
        scope_rank(a.scope)
            .cmp(&scope_rank(b.scope))
            .then_with(|| a.id.cmp(&b.id))
    });

    let (global_supported, project_supported) = if !resolved_known_agent {
        (false, is_bot_home)
    } else if let Some(agent) = AgentKind::from_lenient(&agent_type) {
        let surface = skills_surface(agent);
        (
            surface.global_supported,
            surface.project_supported || is_bot_home,
        )
    } else {
        let storage = storage.as_ref().expect("resolved custom storage");
        (
            storage.directory.is_some() || storage.shared_store,
            storage.shared_store || is_bot_home,
        )
    };
    Ok(AgentSkillsListResult {
        supported: true,
        global_supported,
        project_supported,
        locations,
        skills,
    })
}

/// Resolve an existing skill's on-disk entry within a directory.
fn resolve_skill_entry(dir: &SkillDir, id: &str, allow_md: bool) -> Option<PathBuf> {
    let skill_dir = dir.path.join(id);
    if skill_content_path(&skill_dir).is_some() {
        return Some(skill_dir);
    }
    if allow_md {
        let md = dir.path.join(format!("{id}.md"));
        if md.exists() {
            return Some(md);
        }
    }
    None
}

pub async fn read_agent_skill_with_storage(
    agent_type: String,
    scope: AgentSkillScope,
    skill_id: String,
    workspace_path: Option<String>,
    storage: Option<CustomAgentSkillStorage>,
) -> Result<AgentSkillContent, SkillError> {
    let id = validate_skill_id(&skill_id)?;
    let workspace = workspace_dir(workspace_path);
    let is_bot_home = workspace.as_deref().is_some_and(is_bot_home_workspace);
    let (mut dirs, allow_md) =
        match resolved_skill_dirs(&agent_type, storage.as_ref(), workspace.as_deref()) {
            Ok(resolved) => resolved,
            Err(_) if is_bot_home => (Vec::new(), false),
            Err(err) => return Err(err),
        };
    augment_bot_home_skill_dirs(&mut dirs, workspace.as_deref());

    for dir in dirs.into_iter().filter(|dir| dir.scope == scope) {
        if let Some(entry) = resolve_skill_entry(&dir, &id, allow_md) {
            let content_path = skill_content_path(&entry)
                .ok_or_else(|| SkillError::Other(format!("Skill content file missing for {id}")))?;
            let content = fs::read_to_string(&content_path)
                .await
                .map_err(|e| SkillError::Other(format!("Failed to read skill {id}: {e}")))?;
            return Ok(AgentSkillContent {
                skill: AgentSkillItem {
                    id,
                    scope,
                    path: display_path(&entry),
                    description: parse_frontmatter_description(&content),
                    read_only: dir.read_only,
                },
                content,
            });
        }
    }

    Err(SkillError::NotFound(format!("Skill not found: {id}")))
}

pub async fn save_agent_skill_with_storage(
    agent_type: String,
    scope: AgentSkillScope,
    skill_id: String,
    content: String,
    workspace_path: Option<String>,
    storage: Option<CustomAgentSkillStorage>,
) -> Result<AgentSkillItem, SkillError> {
    let id = validate_skill_id(&skill_id)?;
    let workspace = workspace_dir(workspace_path);
    let (dirs, allow_md) =
        resolved_skill_dirs(&agent_type, storage.as_ref(), workspace.as_deref())?;

    let target = dirs
        .into_iter()
        .find(|dir| dir.scope == scope && !dir.read_only)
        .ok_or_else(|| {
            SkillError::Validation(workspace_utils::ui_text!(
                "This scope has no writable skills folder",
                "当前作用域没有可写的技能目录"
            ))
        })?;

    // Preserve an existing flat-file layout (Codex); otherwise use a directory.
    let md_file = target.path.join(format!("{id}.md"));
    let (content_path, entry_path) = if allow_md && md_file.exists() {
        (md_file.clone(), md_file)
    } else {
        let skill_dir = target.path.join(&id);
        (skill_dir.join("SKILL.md"), skill_dir)
    };

    if let Some(parent) = content_path.parent() {
        fs::create_dir_all(parent)
            .await
            .map_err(|e| SkillError::Other(format!("Failed to create skill directory: {e}")))?;
    }
    fs::write(&content_path, &content)
        .await
        .map_err(|e| SkillError::Other(format!("Failed to write skill {id}: {e}")))?;

    Ok(AgentSkillItem {
        id,
        scope,
        path: display_path(&entry_path),
        description: parse_frontmatter_description(&content),
        read_only: false,
    })
}

/// Symlink-safe removal: drop a symlink/file directly, recurse real directories.
pub(super) fn remove_skill_entry(path: &Path) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileTypeExt;
            if file_type.is_symlink_dir() {
                return std::fs::remove_dir(path).or_else(|_| std::fs::remove_file(path));
            }
            return std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path));
        }
        #[cfg(not(windows))]
        {
            return std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path));
        }
    }
    if metadata.is_file() {
        clear_readonly_if_needed(path);
        return std::fs::remove_file(path);
    }
    let mut last_err = None;
    for attempt in 0..3 {
        if attempt > 0 {
            clear_readonly_recursive(path);
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        match std::fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("remove_dir_all failed")))
}

fn clear_readonly_if_needed(path: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
}

fn clear_readonly_recursive(path: &Path) {
    clear_readonly_if_needed(path);
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let child = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&child) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            clear_readonly_recursive(&child);
        } else {
            clear_readonly_if_needed(&child);
        }
    }
}

pub async fn delete_agent_skill_with_storage(
    agent_type: String,
    scope: AgentSkillScope,
    skill_id: String,
    workspace_path: Option<String>,
    storage: Option<CustomAgentSkillStorage>,
) -> Result<(), SkillError> {
    let id = validate_skill_id(&skill_id)?;
    let workspace = workspace_dir(workspace_path);
    let (dirs, allow_md) =
        resolved_skill_dirs(&agent_type, storage.as_ref(), workspace.as_deref())?;

    for dir in dirs.into_iter().filter(|dir| dir.scope == scope) {
        if let Some(entry) = resolve_skill_entry(&dir, &id, allow_md) {
            if dir.read_only {
                return Err(SkillError::Validation(workspace_utils::ui_text!(
                    "System skills are read-only and can't be deleted",
                    "系统技能为只读，无法删除"
                )));
            }
            let entry_to_remove = entry.clone();
            tokio::task::spawn_blocking(move || remove_skill_entry(&entry_to_remove))
                .await
                .map_err(|e| SkillError::Other(format!("Failed to delete skill {id}: {e}")))?
                .map_err(|e| SkillError::Other(format!("Failed to delete skill {id}: {e}")))?;
            return Ok(());
        }
    }

    Err(SkillError::NotFound(format!("Skill not found: {id}")))
}

/// Prefix before the first '-', or the whole name when there is none.
pub(super) fn skill_group(name: &str) -> String {
    match name.split_once('-') {
        Some((prefix, _)) if !prefix.is_empty() => prefix.to_string(),
        _ => name.to_string(),
    }
}

pub(super) async fn scan_all_skills(custom_targets: &[CustomAgentSkillStorage]) -> Vec<LocalSkill> {
    #[derive(Default)]
    struct Agg {
        description: Option<String>,
        apps: BTreeSet<String>,
        global: bool,
        path: String,
    }

    let mut map: BTreeMap<String, Agg> = BTreeMap::new();
    let dimo = dimo_skills_dir();

    for agent in ALL_AGENTS {
        let allow_md = allows_markdown_file(agent);
        for dir in skill_dirs(agent, None)
            .into_iter()
            .filter(|d| d.scope == AgentSkillScope::Global)
        {
            for item in list_skills_in_dir(&dir, allow_md).await {
                let entry = map.entry(item.id.clone()).or_default();
                entry.apps.insert(agent.as_str().to_string());
                if entry.description.is_none() {
                    entry.description = item.description.clone();
                }
                if entry.path.is_empty() {
                    entry.path = item.path.clone();
                }
            }
        }
    }

    for target in custom_targets {
        for dir in custom_skill_dirs(target, None)
            .into_iter()
            .filter(|dir| dir.scope == AgentSkillScope::Global)
        {
            for item in list_skills_in_dir(&dir, false).await {
                let entry = map.entry(item.id.clone()).or_default();
                entry.apps.insert(target.agent_id.clone());
                if entry.description.is_none() {
                    entry.description = item.description.clone();
                }
                if entry.path.is_empty() {
                    entry.path = item.path.clone();
                }
            }
        }
    }

    let dimo_dir = SkillDir {
        scope: AgentSkillScope::Global,
        path: dimo,
        read_only: false,
    };
    for item in list_skills_in_dir(&dimo_dir, false).await {
        let entry = map.entry(item.id.clone()).or_default();
        entry.global = true;
        if entry.description.is_none() {
            entry.description = item.description.clone();
        }
        if entry.path.is_empty() {
            entry.path = item.path.clone();
        }
    }

    let mut out: Vec<LocalSkill> = map
        .into_iter()
        .map(|(name, agg)| LocalSkill {
            id: name.clone(),
            group: skill_group(&name),
            name,
            description: agg.description,
            global: agg.global,
            apps: agg.apps.into_iter().collect(),
            path: agg.path,
        })
        .collect();
    out.sort_by(|a, b| a.group.cmp(&b.group).then_with(|| a.id.cmp(&b.id)));
    out
}

/// Find an existing on-disk instance of a skill (dir with SKILL.md, or a flat
/// `{id}.md`) across every global scan dir.
pub(super) fn locate_skill_entry(
    skill_id: &str,
    custom_targets: &[CustomAgentSkillStorage],
) -> Option<PathBuf> {
    for dir in global_scan_dirs(custom_targets) {
        let entry = dir.path.join(skill_id);
        if skill_content_path(&entry).is_some() {
            return Some(entry);
        }
        let md = dir.path.join(format!("{skill_id}.md"));
        if md.exists() {
            return Some(md);
        }
    }
    None
}

pub(super) fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_all(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

pub(super) fn symlink_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(src, dst)
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dst)
    }
}

pub(super) fn remove_if_exists(path: &Path) -> Result<(), SkillError> {
    if std::fs::symlink_metadata(path).is_ok() {
        remove_skill_entry(path).map_err(|e| {
            SkillError::Other(workspace_utils::ui_text!(
                "Failed to delete {}: {e}",
                "删除 {} 失败: {e}",
                display_path(path)
            ))
        })?;
    }
    Ok(())
}

/// Place `src` (a skill directory) at `dest`, replacing any existing entry.
/// When `link` is set, attempts a symlink first and silently falls back to a
/// copy if the OS rejects it (Windows without Developer Mode / admin).
pub(super) fn place_skill(src: &Path, dest: &Path, link: bool) -> Result<(), SkillError> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            SkillError::Other(workspace_utils::ui_text!(
                "Failed to create folder: {e}",
                "创建目录失败: {e}"
            ))
        })?;
    }
    remove_if_exists(dest)?;
    if link && symlink_dir(src, dest).is_ok() {
        return Ok(());
    }
    copy_dir_all(src, dest).map_err(|e| {
        SkillError::Other(workspace_utils::ui_text!(
            "Failed to copy skill to {}: {e}",
            "复制技能到 {} 失败: {e}",
            display_path(dest)
        ))
    })
}

pub async fn scan_local_skills_with_custom_targets(
    custom_targets: Vec<CustomAgentSkillStorage>,
) -> Result<Vec<LocalSkill>, SkillError> {
    Ok(scan_all_skills(&custom_targets).await)
}

pub async fn read_local_skill_with_custom_targets(
    skill_id: String,
    custom_targets: Vec<CustomAgentSkillStorage>,
) -> Result<LocalSkillContent, SkillError> {
    let id = validate_skill_id(&skill_id)?;
    let entry = locate_skill_entry(&id, &custom_targets)
        .ok_or_else(|| SkillError::NotFound(format!("Skill not found: {id}")))?;
    let content_path = skill_content_path(&entry)
        .ok_or_else(|| SkillError::Other(format!("Skill content file missing for {id}")))?;
    let content = fs::read_to_string(&content_path)
        .await
        .map_err(|e| SkillError::Other(format!("Failed to read skill {id}: {e}")))?;
    Ok(LocalSkillContent {
        id,
        path: display_path(&entry),
        content,
    })
}
