//! Rewrites projected Skills when the UI language changes.

use agents::skills;
use application::ApplicationError;
use db::models::plugin_host_store::PluginHostStore;
use deployment::Deployment;
use plugins::InstalledPlugin;

use super::{plugin_skill_sources, sync_host_skills};
use crate::domains::{ServerApplicationDomains, internal_error};

pub(super) async fn refresh_bound_plugin_skills(
    store: &PluginHostStore,
    plugin: &InstalledPlugin,
    layout: &skills::SkillHostingLayout,
    locale: utils::ui_locale::UiLocale,
) -> Result<(), ApplicationError> {
    if plugin.activation != plugins::PluginActivation::Enabled || plugin.skills.is_empty() {
        return Ok(());
    }
    let Some(desired) = store
        .saved_desired_agent_bindings(plugin.id())
        .await
        .map_err(internal_error)?
    else {
        return Ok(());
    };
    if desired.is_empty() {
        return Ok(());
    }
    // The registry keeps the config from install time, so its Skill domains can
    // be stale. Every Skill is offered; only copies that exist are rewritten.
    skills::refresh_plugin_skill_language(
        plugin.id(),
        &plugin_skill_sources(plugin, plugin.skills.iter()),
        &desired,
        layout,
        locale,
    )
    .map_err(internal_error)
}

impl ServerApplicationDomains {
    /// Agents read Skills from files, so a UI language switch rewrites them.
    /// Native MCP entries of other apps are left alone; startup updates them.
    pub(crate) async fn refresh_localized_skills(&self) {
        static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _serialized = REFRESH.lock().await;
        // A language change must not reapply a stale delegation configuration.
        let enabled = self.deployment.config().read().await.multi_agent_enabled;
        sync_host_skills(enabled);
        let plugins = match self.plugin_control_plane.catalog().await {
            Ok(plugins) => plugins,
            Err(error) => {
                tracing::warn!(%error, "plugin Skill language refresh failed");
                return;
            }
        };
        let store = self.plugin_host_store();
        let layout = skills::system_skill_hosting_layout();
        for plugin in plugins {
            if let Err(error) = refresh_bound_plugin_skills(
                &store,
                &plugin,
                &layout,
                utils::ui_locale::UiLocale::current(),
            )
            .await
            {
                tracing::warn!(
                    plugin_id = plugin.id(),
                    ?error,
                    "plugin Skill language refresh failed"
                );
            }
        }
    }
}
