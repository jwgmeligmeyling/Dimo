//! Per-agent skills CRUD (list / read / save / delete) across global and
//! project scopes, mirroring the codeg skills settings backend. Each agent's
//! skill directories follow that agent CLI's own conventions; a skill is a
//! directory containing `SKILL.md` (or, for Codex, a flat `{id}.md` file).

mod codex_budget;
mod crud;
mod hosting;
mod market;
mod paths;
mod types;

#[cfg(test)]
mod tests;

pub use codex_budget::{
    CODEX_MAX_SCAN_DEPTH, CODEX_MAX_SKILLS_DIRS, CODEX_MAX_SKILLS_ENTRIES, CodexSkillSubdirWeight,
    CodexSkillsTraversalOverflow, codex_extra_skill_roots, enrich_codex_skills_traversal_error,
    is_codex_skills_traversal_limit_error,
};
#[allow(unused_imports)]
pub(crate) use codex_budget::{
    check_codex_skills_traversal_budget_with_limits,
    enrich_codex_skills_traversal_error_with_limits,
};
pub use crud::{
    delete_agent_skill_with_storage, list_agent_skills_with_storage, read_agent_skill_with_storage,
    read_local_skill_with_custom_targets, save_agent_skill_with_storage,
    scan_local_skills_with_custom_targets,
};
pub use hosting::{
    BOT_SKILL_MANAGED_MARKER, BOT_SKILL_PROJECTION_MARKER, HOST_MULTI_AGENT_PLUGIN_ID,
    HOST_MULTI_AGENT_SKILL_ID, dimo_bot_skill_dir, project_plugin_skills,
    refresh_plugin_skill_language, remove_plugin_skill_projections,
    set_skill_hosting_with_custom_targets, sync_bot_home_skills, sync_builtin_host_skills,
    sync_builtin_workflow_pulse_skills, sync_host_multi_agent_skill,
    uninstall_skill_with_custom_targets,
};
pub use market::{
    get_market_skill_detail, install_market_skill_with_custom_targets,
    search_skill_market_with_view,
};
pub use paths::{SkillHostingLayout, system_skill_hosting_layout, with_saved_agent_environment};
pub use types::{
    AgentSkillContent, AgentSkillItem, AgentSkillLocation, AgentSkillScope, AgentSkillsListResult,
    AgentSkillsStrategy, AgentSkillsSurface, CustomAgentSkillStorage, LocalSkill,
    LocalSkillContent, PluginSkillProjectionResult, PluginSkillProjectionStatus, SkillError,
    SkillMarketDetail, SkillMarketItem, skill_capable_agent_ids, skills_surface,
};
