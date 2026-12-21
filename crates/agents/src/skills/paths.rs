use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    future::Future,
    path::{Path, PathBuf},
};

use workspace_utils::path::normalize_windows_extended_path_prefix;

use super::types::{ALL_AGENTS, AgentSkillScope, CustomAgentSkillStorage, SkillDir, SkillError};
use crate::AgentKind;

tokio::task_local! {
    static SAVED_AGENT_ENVIRONMENT: HashMap<String, String>;
}

pub async fn with_saved_agent_environment<F>(
    environment: HashMap<String, String>,
    future: F,
) -> F::Output
where
    F: Future,
{
    SAVED_AGENT_ENVIRONMENT.scope(environment, future).await
}

pub(super) fn hermes_home() -> Option<PathBuf> {
    configured_dir(
        "HERMES_HOME",
        dirs::home_dir().map(|home| home.join(".hermes")),
    )
}

pub(super) fn zcode_home() -> Option<PathBuf> {
    configured_dir(
        "ZCODE_HOME",
        dirs::home_dir().map(|home| home.join(".zcode")),
    )
}

fn configured_value(variable: &str) -> Option<String> {
    SAVED_AGENT_ENVIRONMENT
        .try_with(|environment| environment.get(variable).cloned())
        .ok()
        .flatten()
        .or_else(|| std::env::var(variable).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn configured_dir(variable: &str, fallback: Option<PathBuf>) -> Option<PathBuf> {
    let value = configured_value(variable);
    match value {
        Some(value) if value == "~" => dirs::home_dir(),
        Some(value) if value.starts_with("~/") => {
            dirs::home_dir().map(|home| home.join(value.trim_start_matches("~/")))
        }
        Some(value) => Some(PathBuf::from(value)),
        None => fallback,
    }
}

fn omp_skill_agent_dir(fallback_home: Option<&Path>) -> Option<PathBuf> {
    let mut environment = BTreeMap::new();
    if let Ok(saved) = SAVED_AGENT_ENVIRONMENT.try_with(|env| env.clone()) {
        environment.extend(saved);
    }
    if let Ok(value) = std::env::var("PI_CODING_AGENT_DIR") {
        environment
            .entry("PI_CODING_AGENT_DIR".to_string())
            .or_insert(value);
    }
    let home = environment
        .get("HOME")
        .or_else(|| environment.get("USERPROFILE"))
        .map(PathBuf::from)
        .or_else(|| fallback_home.map(Path::to_path_buf))
        .or_else(dirs::home_dir)?;
    Some(crate::omp_auth::agent_dir(&home, &environment))
}

fn cline_skills_root(home: Option<PathBuf>) -> Option<PathBuf> {
    let configured = configured_dir("CLINE_DIR", None);
    configured
        .and_then(|data_root| data_root.parent().map(Path::to_path_buf))
        .or_else(|| home.map(|home| home.join(".cline")))
}

pub(super) fn codex_skills_home() -> Option<PathBuf> {
    configured_dir(
        "CODEX_HOME",
        dirs::home_dir().map(|home| home.join(".codex")),
    )
}

/// Whether the agent also supports a flat `{id}.md` skill layout (Codex only).
pub(super) fn allows_markdown_file(agent: AgentKind) -> bool {
    matches!(agent, AgentKind::Codex | AgentKind::Pi)
}

fn git_project_root(start: &Path) -> PathBuf {
    let mut current = start;
    loop {
        if current.join(".git").exists() {
            return current.to_path_buf();
        }
        match current.parent() {
            Some(parent) if parent != current => current = parent,
            _ => return start.to_path_buf(),
        }
    }
}

fn project_skill_base(agent: AgentKind, workspace: &Path) -> PathBuf {
    if matches!(agent, AgentKind::DeepseekHarness) {
        git_project_root(workspace)
    } else {
        workspace.to_path_buf()
    }
}

/// All skill directories for an agent, tagged by scope and read-only status.
/// Mirrors codeg's `skill_storage_spec`.
pub(super) fn skill_dirs(agent: AgentKind, workspace: Option<&Path>) -> Vec<SkillDir> {
    let home = dirs::home_dir();
    let mut out: Vec<SkillDir> = Vec::new();

    let globals: Vec<(PathBuf, bool)> = match agent {
        AgentKind::ClaudeCode => configured_dir(
            "CLAUDE_CONFIG_DIR",
            home.as_ref().map(|home| home.join(".claude")),
        )
        .into_iter()
        .map(|home| (home.join("skills"), false))
        .collect(),
        AgentKind::Codex => {
            let mut dirs = Vec::new();
            if let Some(codex) = codex_skills_home() {
                dirs.push((codex.join("skills"), false));
                dirs.push((codex.join("skills").join(".system"), true));
            }
            if let Some(h) = &home {
                dirs.push((h.join(".agents").join("skills"), false));
            }
            dirs
        }
        AgentKind::MuseCode => configured_dir(
            "XDG_CONFIG_HOME",
            home.as_ref().map(|home| home.join(".config")),
        )
        .into_iter()
        .map(|dir| (dir.join("muse").join("skills"), false))
        .chain(
            home.iter()
                .map(|home| (home.join(".agents").join("skills"), false)),
        )
        .collect(),
        AgentKind::Opencode => configured_dir(
            "XDG_CONFIG_HOME",
            home.as_ref().map(|home| home.join(".config")),
        )
        .into_iter()
        .map(|dir| (dir.join("opencode").join("skills"), false))
        .chain(
            home.iter()
                .map(|home| (home.join(".agents").join("skills"), false)),
        )
        .collect(),
        AgentKind::Antigravity => configured_dir(
            "GEMINI_HOME",
            home.as_ref().map(|home| home.join(".gemini")),
        )
        .into_iter()
        .flat_map(|dir| {
            [
                (dir.join("config").join("skills"), false),
                (dir.join("antigravity-cli").join("skills"), true),
            ]
        })
        .chain(
            home.iter()
                .map(|home| (home.join(".agents").join("skills"), false)),
        )
        .collect(),
        AgentKind::Openclaw => configured_dir(
            "OPENCLAW_HOME",
            home.as_ref().map(|home| home.join(".openclaw")),
        )
        .into_iter()
        .map(|dir| (dir.join("skills"), false))
        .collect(),
        AgentKind::Cline => home
            .iter()
            .map(|home| (home.join(".agents").join("skills"), false))
            .chain(
                cline_skills_root(home.clone())
                    .into_iter()
                    .map(|dir| (dir.join("skills"), false)),
            )
            .collect(),
        AgentKind::Hermes => hermes_home()
            .into_iter()
            .map(|h| (h.join("skills"), false))
            .collect(),
        AgentKind::Codebuddy => configured_dir(
            "CODEBUDDY_CONFIG_DIR",
            home.as_ref().map(|home| home.join(".codebuddy")),
        )
        .into_iter()
        .map(|dir| (dir.join("skills"), false))
        .collect(),
        AgentKind::KimiCode => configured_dir(
            "KIMI_CODE_HOME",
            home.as_ref().map(|home| home.join(".kimi-code")),
        )
        .into_iter()
        .map(|dir| (dir.join("skills"), false))
        .collect(),
        AgentKind::Pi => configured_dir(
            "PI_CODING_AGENT_DIR",
            home.as_ref().map(|home| home.join(".pi").join("agent")),
        )
        .into_iter()
        .map(|dir| (dir.join("skills"), false))
        .chain(
            home.iter()
                .map(|home| (home.join(".agents").join("skills"), false)),
        )
        .collect(),
        AgentKind::Grok => {
            configured_dir("GROK_HOME", home.as_ref().map(|home| home.join(".grok")))
                .into_iter()
                .map(|dir| (dir.join("skills"), false))
                .collect()
        }
        AgentKind::Cursor => configured_dir(
            "CURSOR_CONFIG_DIR",
            home.as_ref().map(|home| home.join(".cursor")),
        )
        .iter()
        .flat_map(|cursor_root| {
            let mut directories = vec![
                (cursor_root.join("skills"), false),
                (cursor_root.join("skills-cursor"), true),
            ];
            if let Some(home) = dirs::home_dir() {
                directories.push((home.join(".agents").join("skills"), false));
            }
            directories
        })
        .collect(),
        AgentKind::DeepseekHarness => {
            configured_dir("DSH_HOME", home.as_ref().map(|home| home.join(".dsh")))
                .into_iter()
                .map(|dir| (dir.join("skills"), false))
                .chain(
                    home.iter()
                        .map(|home| (home.join(".agents").join("skills"), false)),
                )
                .collect()
        }
        AgentKind::Qoder => configured_dir(
            "QODER_CONFIG_DIR",
            home.as_ref().map(|home| home.join(".qoder")),
        )
        .into_iter()
        .map(|dir| (dir.join("skills"), false))
        .collect(),
        AgentKind::Kiro => {
            configured_dir("KIRO_HOME", home.as_ref().map(|home| home.join(".kiro")))
                .into_iter()
                .map(|dir| (dir.join("skills"), false))
                .collect()
        }
        AgentKind::Auggie => configured_dir(
            "AUGMENT_HOME",
            home.as_ref().map(|home| home.join(".augment")),
        )
        .into_iter()
        .map(|dir| (dir.join("skills"), false))
        .chain(
            home.iter()
                .map(|home| (home.join(".agents").join("skills"), false)),
        )
        .collect(),
        AgentKind::Trae => {
            configured_dir("TRAE_HOME", home.as_ref().map(|home| home.join(".trae")))
                .into_iter()
                .map(|dir| (dir.join("skills"), false))
                .chain(
                    home.iter()
                        .map(|home| (home.join(".agents").join("skills"), false)),
                )
                .collect()
        }
        AgentKind::CommandCode => configured_dir(
            "COMMAND_CODE_HOME",
            home.as_ref().map(|home| home.join(".commandcode")),
        )
        .into_iter()
        .map(|dir| (dir.join("skills"), false))
        .chain(
            home.iter()
                .map(|home| (home.join(".agents").join("skills"), false)),
        )
        .collect(),
        AgentKind::ZCode => zcode_home()
            .into_iter()
            .map(|dir| (dir.join("skills"), false))
            .chain(
                home.iter()
                    .map(|home| (home.join(".agents").join("skills"), false)),
            )
            .collect(),
        AgentKind::Omp => omp_skill_agent_dir(home.as_deref())
            .into_iter()
            .map(|dir| (dir.join("skills"), false))
            .collect(),
        AgentKind::QaMock => Vec::new(),
    };
    for (path, read_only) in globals {
        out.push(SkillDir {
            scope: AgentSkillScope::Global,
            path,
            read_only,
        });
    }

    if let Some(workspace) = workspace {
        let project_base = project_skill_base(agent, workspace);
        let relatives: &[&str] = match agent {
            AgentKind::ClaudeCode => &[".claude/skills"],
            AgentKind::Codex => &[".codex/skills", ".agents/skills"],
            AgentKind::MuseCode => &[".agents/skills"],
            AgentKind::Opencode => &[".agents/skills", ".opencode/skills"],
            AgentKind::Antigravity => &[".gemini/skills", ".agents/skills"],
            AgentKind::Openclaw => &["skills"],
            AgentKind::Cline => &[
                ".agents/skills",
                ".cline/skills",
                ".clinerules/skills",
                ".claude/skills",
            ],
            AgentKind::Hermes => &[],
            AgentKind::Codebuddy => &[".codebuddy/skills"],
            AgentKind::KimiCode => &[".kimi-code/skills"],
            AgentKind::Pi => &[".pi/skills", ".agents/skills"],
            AgentKind::Grok => &[".grok/skills"],
            AgentKind::Cursor => &[".cursor/skills", ".agents/skills"],
            AgentKind::DeepseekHarness => &[".dsh/skills", ".agents/skills"],
            AgentKind::Qoder => &[".qoder/skills"],
            AgentKind::Kiro => &[".kiro/skills"],
            AgentKind::Auggie => &[".augment/skills", ".agents/skills"],
            AgentKind::Trae => &[".trae/skills", ".agents/skills"],
            AgentKind::CommandCode => &[".commandcode/skills", ".agents/skills"],
            AgentKind::ZCode => &[".zcode/skills", ".agents/skills"],
            AgentKind::Omp => &[".agents/skills"],
            AgentKind::QaMock => &[],
        };
        for relative in relatives {
            let mut path = project_base.clone();
            for segment in relative.split('/') {
                path = path.join(segment);
            }
            out.push(SkillDir {
                scope: AgentSkillScope::Project,
                path,
                read_only: false,
            });
        }
    }

    out
}

pub(super) fn custom_skill_dirs(
    storage: &CustomAgentSkillStorage,
    workspace: Option<&Path>,
) -> Vec<SkillDir> {
    let mut dirs = Vec::new();
    if let Some(directory) = storage
        .directory
        .as_ref()
        .filter(|directory| directory.is_absolute())
    {
        dirs.push(SkillDir {
            scope: AgentSkillScope::Global,
            path: directory.clone(),
            read_only: false,
        });
    }
    if storage.shared_store {
        if let Some(home) = dirs::home_dir() {
            dirs.push(SkillDir {
                scope: AgentSkillScope::Global,
                path: home.join(".agents").join("skills"),
                read_only: false,
            });
        }
        if let Some(workspace) = workspace {
            dirs.push(SkillDir {
                scope: AgentSkillScope::Project,
                path: workspace.join(".agents").join("skills"),
                read_only: false,
            });
        }
    }
    dirs
}

fn declared_custom_storage<'a>(
    agent_type: &str,
    storage: Option<&'a CustomAgentSkillStorage>,
) -> Option<&'a CustomAgentSkillStorage> {
    storage.filter(|storage| {
        storage.agent_id == agent_type
            && (storage.shared_store
                || storage
                    .directory
                    .as_ref()
                    .is_some_and(|directory| directory.is_absolute()))
    })
}

pub(super) fn resolved_skill_dirs(
    agent_type: &str,
    storage: Option<&CustomAgentSkillStorage>,
    workspace: Option<&Path>,
) -> Result<(Vec<SkillDir>, bool), SkillError> {
    if let Some(agent) = AgentKind::from_lenient(agent_type) {
        return Ok((skill_dirs(agent, workspace), allows_markdown_file(agent)));
    }
    let storage = declared_custom_storage(agent_type, storage).ok_or_else(|| {
        SkillError::Validation(format!("Unknown or undeclared agent: {agent_type}"))
    })?;
    Ok((custom_skill_dirs(storage, workspace), false))
}

pub(super) fn display_path(path: &Path) -> String {
    normalize_windows_extended_path_prefix(path)
        .display()
        .to_string()
}

pub(super) fn validate_skill_id(raw: &str) -> Result<String, SkillError> {
    let id = raw.trim();
    if id.is_empty() {
        return Err(SkillError::Validation(workspace_utils::ui_text!(
            "Skill name can't be empty",
            "技能名不能为空"
        )));
    }
    if id.starts_with('.') {
        return Err(SkillError::Validation(workspace_utils::ui_text!(
            "Skill name can't start with a dot",
            "技能名不能以点开头"
        )));
    }
    if id.contains('/') || id.contains('\\') {
        return Err(SkillError::Validation(workspace_utils::ui_text!(
            "Skill name can't contain path separators",
            "技能名不能包含路径分隔符"
        )));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(SkillError::Validation(workspace_utils::ui_text!(
            "Skill name can only contain letters, numbers, - _ .",
            "技能名只能包含字母、数字、- _ ."
        )));
    }
    Ok(id.to_string())
}

pub(super) fn dimo_skills_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".dimo")
        .join("skills")
}

/// `$DIMO_HOME` when set, otherwise `~/.dimo`.
pub(super) fn dimo_home_dir() -> PathBuf {
    if let Ok(value) = std::env::var("DIMO_HOME") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".dimo")
}

/// The agent-specific directory Dimo writes skills into when hosting.
pub(super) fn agent_primary_skill_dir(agent: AgentKind) -> Option<PathBuf> {
    let home = dirs::home_dir();
    match agent {
        AgentKind::ClaudeCode => {
            configured_dir("CLAUDE_CONFIG_DIR", home.map(|home| home.join(".claude")))
                .map(|home| home.join("skills"))
        }
        AgentKind::Codex => codex_skills_home().map(|c| c.join("skills")),
        AgentKind::MuseCode => {
            configured_dir("XDG_CONFIG_HOME", home.map(|home| home.join(".config")))
                .map(|dir| dir.join("muse").join("skills"))
        }
        AgentKind::Opencode => {
            configured_dir("XDG_CONFIG_HOME", home.map(|home| home.join(".config")))
                .map(|dir| dir.join("opencode").join("skills"))
        }
        AgentKind::Antigravity => {
            configured_dir("GEMINI_HOME", home.map(|home| home.join(".gemini")))
                .map(|dir| dir.join("config").join("skills"))
        }
        AgentKind::Openclaw => {
            configured_dir("OPENCLAW_HOME", home.map(|home| home.join(".openclaw")))
                .map(|dir| dir.join("skills"))
        }
        AgentKind::Cline => home.map(|home| home.join(".agents").join("skills")),
        AgentKind::Hermes => hermes_home().map(|h| h.join("skills")),
        AgentKind::Codebuddy => configured_dir(
            "CODEBUDDY_CONFIG_DIR",
            home.map(|home| home.join(".codebuddy")),
        )
        .map(|dir| dir.join("skills")),
        AgentKind::KimiCode => {
            configured_dir("KIMI_CODE_HOME", home.map(|home| home.join(".kimi-code")))
                .map(|dir| dir.join("skills"))
        }
        AgentKind::Pi => configured_dir(
            "PI_CODING_AGENT_DIR",
            home.map(|home| home.join(".pi").join("agent")),
        )
        .map(|dir| dir.join("skills")),
        AgentKind::Grok => configured_dir("GROK_HOME", home.map(|home| home.join(".grok")))
            .map(|dir| dir.join("skills")),
        AgentKind::Cursor => {
            configured_dir("CURSOR_CONFIG_DIR", home.map(|home| home.join(".cursor")))
                .map(|home| home.join("skills"))
        }
        AgentKind::DeepseekHarness => {
            configured_dir("DSH_HOME", home.map(|home| home.join(".dsh")))
                .map(|dir| dir.join("skills"))
        }
        AgentKind::Qoder => {
            configured_dir("QODER_CONFIG_DIR", home.map(|home| home.join(".qoder")))
                .map(|dir| dir.join("skills"))
        }
        AgentKind::Kiro => configured_dir("KIRO_HOME", home.map(|home| home.join(".kiro")))
            .map(|dir| dir.join("skills")),
        AgentKind::Auggie => configured_dir("AUGMENT_HOME", home.map(|home| home.join(".augment")))
            .map(|dir| dir.join("skills")),
        AgentKind::Trae => configured_dir("TRAE_HOME", home.map(|home| home.join(".trae")))
            .map(|dir| dir.join("skills")),
        AgentKind::CommandCode => configured_dir(
            "COMMAND_CODE_HOME",
            home.map(|home| home.join(".commandcode")),
        )
        .map(|dir| dir.join("skills")),
        AgentKind::ZCode => zcode_home().map(|dir| dir.join("skills")),
        AgentKind::Omp => omp_skill_agent_dir(home.as_deref()).map(|dir| dir.join("skills")),
        AgentKind::QaMock => None,
    }
}

pub(super) struct SkillHostingLayout {
    pub(super) store: PathBuf,
    pub(super) agent_dirs: BTreeMap<String, PathBuf>,
}

pub(super) fn system_skill_hosting_layout() -> SkillHostingLayout {
    SkillHostingLayout {
        store: dimo_skills_dir(),
        agent_dirs: ALL_AGENTS
            .into_iter()
            .filter_map(|agent| {
                agent_primary_skill_dir(agent).map(|dir| (agent.as_str().to_string(), dir))
            })
            .collect(),
    }
}

/// Every global skill directory across all agents, plus the global store.
pub(super) fn global_scan_dirs(custom_targets: &[CustomAgentSkillStorage]) -> Vec<SkillDir> {
    let mut dirs: Vec<SkillDir> = Vec::new();
    for agent in ALL_AGENTS {
        for dir in skill_dirs(agent, None) {
            if dir.scope == AgentSkillScope::Global {
                dirs.push(dir);
            }
        }
    }
    for target in custom_targets {
        dirs.extend(
            custom_skill_dirs(target, None)
                .into_iter()
                .filter(|dir| dir.scope == AgentSkillScope::Global),
        );
    }
    dirs.push(SkillDir {
        scope: AgentSkillScope::Global,
        path: dimo_skills_dir(),
        read_only: false,
    });
    dirs
}

pub(super) fn parse_agent_keys(
    keys: &[String],
    custom_targets: &[CustomAgentSkillStorage],
) -> Result<BTreeSet<String>, SkillError> {
    let mut set = BTreeSet::new();
    for key in keys {
        if let Some(agent) = AgentKind::from_lenient(key) {
            set.insert(agent.as_str().to_string());
        } else if custom_targets.iter().any(|target| target.agent_id == *key) {
            set.insert(key.clone());
        } else {
            return Err(SkillError::Validation(format!("Unknown agent type: {key}")));
        }
    }
    Ok(set)
}

pub(super) fn staging_dir() -> PathBuf {
    workspace_utils::path::get_dimo_temp_dir().join(format!("skill-{}", uuid::Uuid::new_v4()))
}
