use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};

use agents::skills::{self, PluginSkillProjectionStatus};
use application::ApplicationError;
use db::models::plugin_host_store::{
    PluginAgentBindingWrite, PluginHostStore, PluginMcpBindingWrite,
};
use delegation::{AgentDelegationDefaults, DelegationConfig};
use deployment::Deployment;
use plugins::{InstalledPlugin, PluginPackage};
use serde::Deserialize;
use serde_json::{Value, json};

use super::plugin_session_mcp::plugin_mcp_is_conversation_scoped;
use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PluginConfigureAgentsArgs {
    plugin_id: String,
    #[serde(default)]
    all_agents: bool,
    #[serde(default)]
    agents: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PluginConfigureMcpArgs {
    plugin_id: String,
    #[serde(default)]
    all_agents: bool,
    #[serde(default)]
    agents: Vec<String>,
}

pub(crate) fn plugin_skill_projection_targets(
    desired: &BTreeSet<String>,
    installed: &BTreeSet<String>,
) -> Vec<String> {
    let targets = desired.intersection(installed).cloned().collect::<Vec<_>>();
    if targets.is_empty() {
        desired.iter().cloned().collect()
    } else {
        targets
    }
}

fn skill_projection_json(
    skill_id: String,
    agent_id: String,
    status: PluginSkillProjectionStatus,
    message: Option<String>,
) -> Value {
    json!({
        "skillId": skill_id,
        "agentId": agent_id,
        "status": match status {
            PluginSkillProjectionStatus::Projected => "projected",
            PluginSkillProjectionStatus::Removed => "removed",
            PluginSkillProjectionStatus::Collision => "collision",
        },
        "message": message,
    })
}

impl ServerApplicationDomains {
    pub(crate) async fn plugin_configure_agents(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: PluginConfigureAgentsArgs = parse(args)?;
        let plugin = self.enabled_plugin(&args.plugin_id).await?;
        let projections = self
            .project_plugin_skills(&plugin, args.all_agents, args.agents)
            .await?;
        serialize(json!({
            "skillProjections": projections,
            "mcpErrors": [],
        }))
    }

    pub(crate) async fn plugin_configure_mcp(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: PluginConfigureMcpArgs = parse(args)?;
        let plugin = self.enabled_plugin(&args.plugin_id).await?;
        let known = skills::skill_capable_agent_ids()
            .into_iter()
            .collect::<BTreeSet<_>>();
        let desired = if args.all_agents {
            known
        } else {
            let requested = args.agents.into_iter().collect::<BTreeSet<_>>();
            if let Some(unknown) = requested.iter().find(|agent| !known.contains(*agent)) {
                return Err(ApplicationError::bad_request(format!(
                    "Agent `{unknown}` does not support managed MCP projection"
                )));
            }
            requested
        };
        let mcp_errors = self
            .project_plugin_mcp(&plugin, args.all_agents, &desired)
            .await;
        serialize(json!({ "mcpErrors": mcp_errors }))
    }

    /// Project a Plugin's currently-enabled Skills onto the Agents it is bound
    /// to and persist the resulting bindings.
    ///
    /// Takes the package rather than an installed Plugin so a caller that has
    /// just written `config.json` projects from the config it persisted rather
    /// than the one loaded before the write — that config is what switches
    /// Skill domains on and off.
    pub(crate) async fn apply_default_plugin_skill_projections(
        &self,
        plugin: &PluginPackage,
    ) -> Result<(), ApplicationError> {
        if !plugin.skills.is_empty() {
            let (desired, all_agents) = self.desired_bound_agents(plugin.id.as_str()).await?;
            let agents = if all_agents {
                Vec::new()
            } else {
                desired.into_iter().collect()
            };
            let _ = self
                .project_plugin_skills(plugin, all_agents, agents)
                .await?;
        }
        Ok(())
    }

    /// Project a Plugin's managed MCP servers onto the Agents it is bound to.
    pub(crate) async fn apply_default_plugin_mcp_projections(
        &self,
        plugin: &InstalledPlugin,
    ) -> Result<(), ApplicationError> {
        let (known, desired) = self.desired_mcp_agents(plugin.id()).await?;
        let all_agents = desired == known;
        for error in self.project_plugin_mcp(plugin, all_agents, &desired).await {
            tracing::warn!(
                plugin_id = plugin.id(),
                %error,
                "default MCP projection failed"
            );
        }
        Ok(())
    }

    pub(crate) async fn apply_default_plugin_projections(
        &self,
        plugin: &InstalledPlugin,
    ) -> Result<(), ApplicationError> {
        let skill_result = self.apply_default_plugin_skill_projections(plugin).await;
        let mcp_result = self.apply_default_plugin_mcp_projections(plugin).await;
        if let Err(ref error) = skill_result {
            tracing::warn!(
                plugin_id = plugin.id(),
                %error,
                "default skill projection failed"
            );
        }
        skill_result.and(mcp_result)
    }

    fn plugin_host_store(&self) -> PluginHostStore {
        PluginHostStore::new(self.db_service())
    }

    /// Refresh the existing bindings without opting new Agents into an update.
    pub(crate) async fn refresh_updated_plugin_projections(
        &self,
        previous: &InstalledPlugin,
        current: &InstalledPlugin,
    ) -> Result<(), ApplicationError> {
        let store = self.plugin_host_store();
        let mut skill_result = Ok(());
        let removed = previous
            .skills
            .iter()
            .filter(|old| !current.skills.iter().any(|new| new.id == old.id))
            .map(|skill| skill.id.clone())
            .collect::<Vec<_>>();
        if !removed.is_empty()
            && let Err(error) = skills::remove_plugin_skill_projections(current.id(), &removed)
                .map_err(internal_error)
        {
            skill_result = Err(error);
        }
        let bindings = store
            .count_plugin_agent_bindings(current.id())
            .await
            .map_err(internal_error)?;
        if bindings > 0
            && let Err(error) = self.apply_default_plugin_skill_projections(current).await
            && skill_result.is_ok()
        {
            skill_result = Err(error);
        }
        for id in plugin_mcp_server_ids(previous) {
            if !plugin_mcp_server_ids(current).contains(&id) {
                crate::bot_mcp_relay::global_shared_plugin_mcp_relay()
                    .unregister_stateless_server(&id);
                if let Err(error) = services::services::mcp::uninstall_server(id).await {
                    tracing::warn!(?error, "could not remove retired plugin MCP projection");
                }
            }
        }
        let bindings = store
            .count_plugin_mcp_bindings(current.id())
            .await
            .map_err(internal_error)?;
        if bindings > 0 {
            for error in configure_plugin_mcp(
                &store,
                &self.plugin_control_plane,
                &self.worker_runtime,
                &self.host_call,
                current,
                McpProjectionSelection::Refresh,
            )
            .await
            {
                tracing::warn!(plugin_id = current.id(), %error, "MCP update projection failed");
            }
        }
        skill_result
    }

    pub(crate) async fn remove_plugin_projections(
        plugin: &InstalledPlugin,
    ) -> Result<(), ApplicationError> {
        if let Some(host_call) = plugins::PluginHostCall::process_instance() {
            host_call.revoke_plugin(plugin.id());
        }
        if !plugin.skills.is_empty() {
            let skill_ids = plugin
                .skills
                .iter()
                .map(|skill| skill.id.clone())
                .collect::<Vec<_>>();
            skills::remove_plugin_skill_projections(plugin.id(), &skill_ids)
                .map_err(|error| ApplicationError::internal(error.to_string()))?;
        }
        for server_id in plugin_mcp_server_ids(plugin) {
            crate::bot_mcp_relay::global_shared_plugin_mcp_relay()
                .unregister_stateless_server(&server_id);
            if let Err(error) = services::services::mcp::uninstall_server(server_id).await {
                tracing::warn!(
                    plugin_id = plugin.id(),
                    %error,
                    "plugin MCP projection removal failed"
                );
            }
        }
        Ok(())
    }

    pub(crate) async fn mark_plugin_bindings_disabled(
        &self,
        plugin_id: &str,
    ) -> Result<(), ApplicationError> {
        self.plugin_host_store()
            .mark_plugin_bindings_disabled(plugin_id)
            .await
            .map_err(internal_error)
    }

    pub(crate) async fn refresh_official_product_runtime(&self) -> Result<(), ApplicationError> {
        let config = self.deployment.config().read().await.clone();
        let Some(broker) = self.delegation_broker.as_ref() else {
            self.plugin_control_plane
                .sync_official_product_mcp_gate()
                .await
                .map_err(internal_error)?;
            apply_host_multi_agent(
                self.plugin_control_plane
                    .official_product_mcp_gate()
                    .as_ref(),
                None,
                &config,
            );
            return Ok(());
        };
        refresh_official_product_runtime_with(&self.plugin_control_plane, broker, &config).await
    }

    async fn enabled_plugin(&self, plugin_id: &str) -> Result<InstalledPlugin, ApplicationError> {
        let plugin = self
            .plugin_control_plane
            .plugin(plugin_id)
            .await
            .map_err(|error| ApplicationError::internal(error.to_string()))?
            .ok_or_else(|| ApplicationError::not_found(plugin_id.to_owned()))?;
        if plugin.activation != plugins::PluginActivation::Enabled {
            return Err(ApplicationError::bad_request(
                "plugin must be enabled before configuring Agent projections",
            ));
        }
        Ok(plugin)
    }

    async fn project_plugin_skills(
        &self,
        plugin: &PluginPackage,
        all_agents: bool,
        agents: Vec<String>,
    ) -> Result<Vec<Value>, ApplicationError> {
        let known = skills::skill_capable_agent_ids()
            .into_iter()
            .collect::<BTreeSet<_>>();
        let desired = if all_agents {
            known.clone()
        } else {
            let requested = agents.into_iter().collect::<BTreeSet<_>>();
            if let Some(unknown) = requested.iter().find(|agent| !known.contains(*agent)) {
                return Err(ApplicationError::bad_request(format!(
                    "Agent `{unknown}` does not support Skill projection"
                )));
            }
            requested
        };
        let installed = self
            .agent_management_runtime
            .local_runtimes()
            .await
            .keys()
            .map(|agent| agent.as_str().to_owned())
            .collect::<BTreeSet<_>>();
        let targets = plugin_skill_projection_targets(&desired, &installed);
        let skill_sources = plugin
            .enabled_skills()
            .map(|skill| (skill.id.clone(), plugin.source.path.join(&skill.path)))
            .collect::<Vec<_>>();
        let projected =
            skills::project_plugin_skills(plugin.id.as_str(), &skill_sources, targets, true)
                .map_err(|error| ApplicationError::internal(error.to_string()))?;
        let projections = projected
            .into_iter()
            .map(|result| {
                skill_projection_json(
                    result.skill_id,
                    result.agent_id,
                    result.status,
                    result.message,
                )
            })
            .collect::<Vec<_>>();
        self.persist_plugin_agent_bindings(
            plugin.id.as_str(),
            &known,
            &desired,
            &installed,
            &projections,
        )
        .await?;
        Ok(projections)
    }

    async fn persist_plugin_agent_bindings(
        &self,
        plugin_id: &str,
        known: &BTreeSet<String>,
        desired: &BTreeSet<String>,
        installed: &BTreeSet<String>,
        projections: &[Value],
    ) -> Result<(), ApplicationError> {
        let outcomes =
            projections
                .iter()
                .fold(BTreeMap::<&str, bool>::new(), |mut outcomes, projection| {
                    let Some(agent_id) = projection.get("agentId").and_then(Value::as_str) else {
                        return outcomes;
                    };
                    let ready =
                        projection.get("status").and_then(Value::as_str) == Some("projected");
                    outcomes
                        .entry(agent_id)
                        .and_modify(|current| *current &= ready)
                        .or_insert(ready);
                    outcomes
                });
        let bindings = known
            .iter()
            .map(|agent_id| {
                let wanted = desired.contains(agent_id);
                let applied = wanted
                    && (installed.is_empty() || installed.contains(agent_id))
                    && outcomes.get(agent_id.as_str()) == Some(&true);
                let pending_reason =
                    if wanted && !installed.is_empty() && !installed.contains(agent_id) {
                        Some("agent_not_installed".to_owned())
                    } else if wanted && !applied {
                        Some("projection_incomplete".to_owned())
                    } else {
                        None
                    };
                PluginAgentBindingWrite {
                    agent_id: agent_id.clone(),
                    desired: wanted,
                    applied,
                    pending_reason,
                }
            })
            .collect::<Vec<_>>();
        self.plugin_host_store()
            .upsert_plugin_agent_bindings(plugin_id, &bindings)
            .await
            .map_err(internal_error)
    }

    async fn desired_bound_agents(
        &self,
        plugin_id: &str,
    ) -> Result<(BTreeSet<String>, bool), ApplicationError> {
        let known = skills::skill_capable_agent_ids()
            .into_iter()
            .collect::<BTreeSet<_>>();
        match self
            .plugin_host_store()
            .saved_desired_agent_bindings(plugin_id)
            .await
            .map_err(internal_error)?
        {
            Some(saved) => Ok((saved, false)),
            None => Ok((known, true)),
        }
    }

    pub(crate) async fn desired_mcp_agents(
        &self,
        plugin_id: &str,
    ) -> Result<(BTreeSet<String>, BTreeSet<String>), ApplicationError> {
        let known = skills::skill_capable_agent_ids()
            .into_iter()
            .collect::<BTreeSet<_>>();
        let desired = self
            .plugin_host_store()
            .saved_desired_mcp_agents(plugin_id)
            .await
            .map_err(internal_error)?
            .unwrap_or_else(|| known.clone());
        Ok((known, desired))
    }

    pub(crate) async fn project_plugin_mcp(
        &self,
        plugin: &InstalledPlugin,
        all_agents: bool,
        desired: &BTreeSet<String>,
    ) -> Vec<String> {
        let store = self.plugin_host_store();
        configure_plugin_mcp(
            &store,
            &self.plugin_control_plane,
            &self.worker_runtime,
            &self.host_call,
            plugin,
            McpProjectionSelection::Configure {
                all_agents,
                desired,
            },
        )
        .await
    }
}

pub(crate) async fn refresh_official_product_runtime_with(
    plane: &plugins::PluginControlPlane,
    broker: &delegation::DelegationBroker,
    config: &services::services::config::Config,
) -> Result<(), ApplicationError> {
    refresh_official_product_runtime_with_inner(plane, broker, config).await?;
    sync_host_delegation_native_mcp(
        plane.official_product_mcp_gate().as_ref(),
        config.multi_agent_enabled,
    )
    .await;
    Ok(())
}

pub(crate) async fn refresh_official_product_runtime_with_inner(
    plane: &plugins::PluginControlPlane,
    broker: &delegation::DelegationBroker,
    config: &services::services::config::Config,
) -> Result<(), ApplicationError> {
    plane
        .sync_official_product_mcp_gate()
        .await
        .map_err(internal_error)?;
    apply_host_multi_agent(
        plane.official_product_mcp_gate().as_ref(),
        Some(broker),
        config,
    );
    Ok(())
}

fn should_sync_superagent_native_mcp(
    gate: &plugins::OfficialMcpRuntime,
    env_override: Option<&str>,
    cli_binary_available: bool,
) -> bool {
    let effective_mode = plugins::resolve_agent_tooling_mode(
        gate.agent_tooling_mode_str(),
        env_override,
        cli_binary_available,
        true,
    );
    effective_mode == "mcp_legacy"
}

async fn sync_host_delegation_native_mcp(gate: &plugins::OfficialMcpRuntime, enabled: bool) {
    let removed =
        services::services::mcp::uninstall_servers_best_effort(plugins::RETIRED_PRODUCT_MCP_NAMES);
    if !removed.is_empty() {
        tracing::info!(
            ?removed,
            "removed retired or pre-rename product MCP entries"
        );
    }
    let env_override = std::env::var(plugins::AGENT_TOOLING_MODE_ENV).ok();
    let cli_available = crate::delegation_runtime::resolve_dimo_cli_binary().is_some();
    if !should_sync_superagent_native_mcp(gate, env_override.as_deref(), cli_available) {
        let removed_superagent =
            services::services::mcp::uninstall_servers_best_effort(&[plugins::SUPERAGENT_MCP_NAME]);
        if !removed_superagent.is_empty() {
            tracing::info!(
                ?removed_superagent,
                agent_tooling_mode = gate.agent_tooling_mode_str(),
                "removed stale superagent native MCP entry under CLI-first agent tooling mode"
            );
        }
        return;
    }
    let Some(http_base) = gate.http_base().filter(|value| !value.trim().is_empty()) else {
        return;
    };
    let Some(command) = utils::host_bin::locate_runnable_host_family_binary("dimo-mcp") else {
        tracing::warn!("skipping superagent native MCP sync; dimo-mcp sidecar is missing");
        return;
    };
    let token = gate.superagent_token();
    let features = plugins::superagent_mcp_features(enabled, false, gate.session_features());
    let exposure_mode = plugins::resolve_mcp_exposure_mode(gate.mcp_exposure_mode_str(), "native");
    let spec = plugins::host_family_stdio_spec_with_exposure(
        &command.to_string_lossy(),
        "superagent",
        &features,
        Some(&http_base),
        Some(&token),
        Some(exposure_mode),
    );
    if let Err(error) = services::services::mcp::upsert_local_server(
        plugins::SUPERAGENT_MCP_NAME.to_string(),
        spec,
        true,
        Vec::new(),
    )
    .await
    {
        tracing::warn!(%error, "host superagent native MCP sync failed");
    }
}

pub(crate) fn apply_host_multi_agent(
    gate: &plugins::OfficialMcpRuntime,
    broker: Option<&delegation::DelegationBroker>,
    config: &services::services::config::Config,
) {
    let mut config = config.clone();
    config.clamp_multi_agent();
    let agent_defaults = config
        .multi_agent_agent_defaults
        .iter()
        .map(|(agent_id, defaults)| {
            (
                agent_id.clone(),
                (defaults.mode_id.clone(), defaults.config_values.clone()),
            )
        })
        .collect();
    gate.set_mcp_exposure_mode_str(config.mcp_exposure_mode.as_str());
    gate.set_agent_tooling_mode_str(config.agent_tooling_mode.as_str());
    gate.set_host_delegation(
        config.multi_agent_enabled,
        plugins::HostDelegationLimits {
            depth_limit: config.multi_agent_depth_limit,
            completed_cache_max_mb: config.multi_agent_completed_cache_max_mb,
            conversation_list_default_days: config.multi_agent_conversation_list_default_days,
            delay_max_hours: config.multi_agent_delay_max_hours,
            agent_defaults,
        },
    );
    if let Some(broker) = broker {
        broker.set_config(official_delegation_config(broker.config_snapshot(), gate));
    }
    if let Err(error) = skills::sync_host_multi_agent_skill(config.multi_agent_enabled) {
        tracing::warn!(%error, "multi-agent skill projection failed");
    }
    if let Err(error) = skills::sync_builtin_workflow_pulse_skills() {
        tracing::warn!(%error, "built-in CLI/workflow/pulse skill projection failed");
    }
}

pub(crate) fn official_delegation_config(
    mut config: DelegationConfig,
    gate: &plugins::OfficialMcpRuntime,
) -> DelegationConfig {
    config.enabled = gate.allow_delegation_mcp();
    if let Some(limits) = gate.host_delegation_limits() {
        config.depth_limit = limits.depth_limit;
        config.completed_cache_cap_bytes =
            limits.completed_cache_max_mb.saturating_mul(1024 * 1024);
        config.conversation_list_default_days = limits.conversation_list_default_days;
        config.delay_max_hours = limits.delay_max_hours;
        config.agent_defaults = limits
            .agent_defaults
            .into_iter()
            .map(|(agent_id, (mode_id, config_values))| {
                (
                    agent_id,
                    AgentDelegationDefaults {
                        mode_id,
                        config_values,
                    },
                )
            })
            .collect();
    }
    config
}

fn plugin_mcp_server_ids(plugin: &InstalledPlugin) -> Vec<String> {
    package_mcp_server_ids(&plugin.package)
}

pub(crate) fn package_mcp_server_ids(package: &PluginPackage) -> Vec<String> {
    let mut ids = package
        .mcp
        .get("mcpServers")
        .unwrap_or(&package.mcp)
        .as_object()
        .map(|servers| {
            servers
                .iter()
                .flat_map(|(server_id, spec)| {
                    [
                        plugins::projected_mcp_server_id(package.id.as_str(), server_id, spec),
                        plugins::legacy_projected_mcp_server_id(
                            package.id.as_str(),
                            server_id,
                            spec,
                        ),
                    ]
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    ids.sort();
    ids.dedup();
    ids
}

pub(crate) fn spec_plugin_id(spec: &Value) -> Option<String> {
    let env = spec.get("env")?.as_object()?;
    if let Some(plugin_id) = env
        .get(plugins::HOST_CALL_PLUGIN_ID_ENV)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Some(plugin_id.to_owned());
    }
    let raw_token = env.get("DIMO_PLUGIN_MCP_TOKEN")?.as_str()?;
    let parsed: Value = serde_json::from_str(raw_token).ok()?;
    parsed
        .get("plugin_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Remove native Agent MCP and Skill projections for any plugin that is
/// currently disabled or uninstalled, including official monorepo plugins and
/// any leftover local MCP entry carrying `DIMO_PLUGIN_ID` /
/// `DIMO_PLUGIN_MCP_TOKEN`.
pub async fn reconcile_disabled_and_uninstalled_plugin_projections(
    plane: &plugins::PluginControlPlane,
) {
    let Ok(catalog) = plane.catalog().await else {
        return;
    };
    let enabled_plugins = catalog
        .iter()
        .filter(|plugin| plugin.activation == plugins::PluginActivation::Enabled)
        .collect::<Vec<_>>();
    let enabled_plugin_ids = enabled_plugins
        .iter()
        .map(|plugin| plugin.id())
        .collect::<BTreeSet<_>>();
    let mut active_mcp_server_ids = enabled_plugins
        .iter()
        .flat_map(|plugin| {
            plugin
                .mcp
                .get("mcpServers")
                .unwrap_or(&plugin.mcp)
                .as_object()
                .into_iter()
                .flatten()
                .map(|(server_id, spec)| {
                    plugins::projected_mcp_server_id(plugin.id(), server_id, spec)
                })
        })
        .collect::<BTreeSet<_>>();
    active_mcp_server_ids.insert(plugins::SUPERAGENT_MCP_NAME.to_owned());

    let mut stale_mcp_server_ids = BTreeSet::new();

    for plugin in catalog
        .iter()
        .filter(|plugin| plugin.activation != plugins::PluginActivation::Enabled)
    {
        if let Some(host_call) = plugins::PluginHostCall::process_instance() {
            host_call.revoke_plugin(plugin.id());
        }
        if !plugin.skills.is_empty() {
            let skill_ids = plugin
                .skills
                .iter()
                .map(|skill| skill.id.clone())
                .collect::<Vec<_>>();
            let _ = skills::remove_plugin_skill_projections(plugin.id(), &skill_ids);
        }
        for server_id in package_mcp_server_ids(&plugin.package) {
            if !active_mcp_server_ids.contains(&server_id) {
                stale_mcp_server_ids.insert(server_id);
            }
        }
    }

    for &(_, plugin_id) in plugins::MONOREPO_OFFICIAL_PLUGIN_DIRS {
        if enabled_plugin_ids.contains(plugin_id) {
            continue;
        }
        if let Some(host_call) = plugins::PluginHostCall::process_instance() {
            host_call.revoke_plugin(plugin_id);
        }
        let Some(root) = plugins::monorepo_official_plugin_root(plugin_id) else {
            continue;
        };
        let Ok(package) = PluginPackage::inspect(&root, plugins::PluginSourceKind::Snapshot) else {
            continue;
        };
        if !package.skills.is_empty() {
            let skill_ids = package
                .skills
                .iter()
                .map(|skill| skill.id.clone())
                .collect::<Vec<_>>();
            let _ = skills::remove_plugin_skill_projections(package.id.as_str(), &skill_ids);
        }
        for server_id in package_mcp_server_ids(&package) {
            if !active_mcp_server_ids.contains(&server_id) {
                stale_mcp_server_ids.insert(server_id);
            }
        }
    }

    let local_servers = services::services::mcp::scan_local_sync().unwrap_or_default();
    let local_server_ids = local_servers
        .iter()
        .map(|server| server.id.clone())
        .collect::<BTreeSet<_>>();
    for server in &local_servers {
        if let Some(plugin_id) = spec_plugin_id(&server.spec)
            && !enabled_plugin_ids.contains(plugin_id.as_str())
            && !active_mcp_server_ids.contains(&server.id)
        {
            if let Some(host_call) = plugins::PluginHostCall::process_instance() {
                host_call.revoke_plugin(&plugin_id);
            }
            stale_mcp_server_ids.insert(server.id.clone());
        }
    }

    for server_id in stale_mcp_server_ids {
        crate::bot_mcp_relay::global_shared_plugin_mcp_relay()
            .unregister_stateless_server(&server_id);
        if local_server_ids.contains(&server_id)
            && let Err(error) = services::services::mcp::uninstall_server(server_id.clone()).await
        {
            tracing::warn!(
                mcp_server_id = %server_id,
                %error,
                "stale plugin MCP projection removal failed"
            );
        }
    }
}

/// Refresh projected native Agent MCP configs and loopback `host.call` state
/// files for every currently enabled plugin on server startup.
///
/// `PluginHostCall::bind_loopback()` allocates an ephemeral loopback port and
/// fresh bearer tokens on every `dimo-server` restart. Re-projecting enabled
/// plugins updates native Agent MCP files (`~/.codex/config.toml`,
/// `~/.claude.json`, etc.) with the live endpoint/token and refreshes each
/// plugin's `host.call` state file so already-running stdio MCP processes
/// self-heal transparently without restarting the Agent session.
pub async fn refresh_enabled_plugin_mcp_projections(
    db: &db::DBService,
    control_plane: &plugins::PluginControlPlane,
    worker_runtime: &plugins::PluginWorkerRuntimeProvider,
    host_call: &plugins::PluginHostCall,
) {
    let Ok(catalog) = control_plane.catalog().await else {
        return;
    };
    let store = PluginHostStore::new(db);
    let local_server_ids = services::services::mcp::scan_local_sync()
        .unwrap_or_default()
        .into_iter()
        .map(|server| server.id)
        .collect::<BTreeSet<_>>();
    let known_agents = skills::skill_capable_agent_ids()
        .into_iter()
        .collect::<BTreeSet<_>>();

    for plugin in catalog
        .into_iter()
        .filter(|plugin| plugin.activation == plugins::PluginActivation::Enabled)
    {
        let server_ids = plugin_mcp_server_ids(&plugin);
        if server_ids.is_empty() {
            continue;
        }
        let has_bindings = store
            .count_plugin_mcp_bindings(plugin.id())
            .await
            .unwrap_or(0)
            > 0;
        let has_desired_bindings = has_bindings
            && !store
                .list_desired_plugin_mcp_binding_statuses(plugin.id())
                .await
                .unwrap_or_default()
                .is_empty();
        let has_local_projection = server_ids.iter().any(|id| local_server_ids.contains(id));

        if has_desired_bindings || (has_bindings && has_local_projection) {
            for error in configure_plugin_mcp(
                &store,
                control_plane,
                worker_runtime,
                host_call,
                &plugin,
                McpProjectionSelection::Refresh,
            )
            .await
            {
                tracing::warn!(
                    plugin_id = plugin.id(),
                    %error,
                    "startup plugin MCP projection refresh failed"
                );
            }
        } else if !has_bindings && has_local_projection {
            for error in configure_plugin_mcp(
                &store,
                control_plane,
                worker_runtime,
                host_call,
                &plugin,
                McpProjectionSelection::Configure {
                    all_agents: true,
                    desired: &known_agents,
                },
            )
            .await
            {
                tracing::warn!(
                    plugin_id = plugin.id(),
                    %error,
                    "startup legacy plugin MCP projection refresh failed"
                );
            }
        } else if host_call.endpoint().is_some() {
            let Some(generation) = control_plane.active_generation(plugin.id()).await else {
                continue;
            };
            if let Err(error) = host_call.issue(plugin.id(), generation) {
                tracing::warn!(
                    plugin_id = plugin.id(),
                    %error,
                    "startup plugin host.call state refresh failed"
                );
            }
        }
    }
}

enum McpProjectionSelection<'a> {
    Configure {
        all_agents: bool,
        desired: &'a BTreeSet<String>,
    },
    Refresh,
}

async fn configure_plugin_mcp(
    store: &PluginHostStore,
    control_plane: &plugins::PluginControlPlane,
    worker_runtime: &plugins::PluginWorkerRuntimeProvider,
    host_call: &plugins::PluginHostCall,
    plugin: &InstalledPlugin,
    selection: McpProjectionSelection<'_>,
) -> Vec<String> {
    let saved = match store.list_plugin_mcp_bindings(plugin.id()).await {
        Ok(saved) => saved,
        Err(error) => return vec![format!("control-plane binding read: {error}")],
    };
    let mut desired_by_server = BTreeMap::<String, BTreeSet<String>>::new();
    for binding in saved {
        let desired = desired_by_server.entry(binding.mcp_id).or_default();
        if binding.desired {
            desired.insert(binding.agent_id);
        }
    }
    let existing_agents: BTreeSet<_> = desired_by_server.values().flatten().cloned().collect();
    let raw_mcp = &plugin.mcp;
    let servers = raw_mcp
        .get("mcpServers")
        .unwrap_or(raw_mcp)
        .as_object()
        .cloned()
        .unwrap_or_default();
    let mut errors = Vec::new();
    for retired in desired_by_server
        .keys()
        .filter(|id| !servers.contains_key(*id))
    {
        if let Err(error) = store
            .delete_plugin_mcp_bindings_for_server(plugin.id(), retired)
            .await
        {
            errors.push(format!("{retired} binding removal: {error}"));
        }
    }
    for (server_id, spec) in servers {
        let (all_agents, desired) = match &selection {
            McpProjectionSelection::Configure {
                all_agents,
                desired,
            } => (*all_agents, *desired),
            McpProjectionSelection::Refresh => (
                false,
                desired_by_server
                    .get(&server_id)
                    .unwrap_or(&existing_agents),
            ),
        };
        let apps = if all_agents {
            Vec::new()
        } else {
            desired
                .iter()
                .filter_map(|agent| {
                    serde_json::from_value::<services::services::mcp::McpAppType>(Value::String(
                        agent.clone(),
                    ))
                    .ok()
                })
                .collect()
        };
        let projected_id = plugins::projected_mcp_server_id(plugin.id(), &server_id, &spec);
        let legacy_id = plugins::legacy_projected_mcp_server_id(plugin.id(), &server_id, &spec);
        if legacy_id != projected_id {
            crate::bot_mcp_relay::global_shared_plugin_mcp_relay()
                .unregister_stateless_server(&legacy_id);
            let _ = services::services::mcp::uninstall_server(legacy_id).await;
        }
        let conversation_scoped = plugin_mcp_is_conversation_scoped(&spec);
        let materialized = materialize_plugin_mcp_spec(
            control_plane,
            worker_runtime,
            host_call,
            plugin,
            &server_id,
            &projected_id,
            spec,
        )
        .await;
        let mut applied = false;
        let error_message = match materialized {
            Err(error) => {
                crate::bot_mcp_relay::global_shared_plugin_mcp_relay()
                    .unregister_stateless_server(&projected_id);
                if let Err(uninstall_error) =
                    services::services::mcp::uninstall_server(projected_id.clone()).await
                {
                    errors.push(format!("{server_id}: {uninstall_error}"));
                }
                Some(error.to_string())
            }
            Ok(None) => {
                crate::bot_mcp_relay::global_shared_plugin_mcp_relay()
                    .unregister_stateless_server(&projected_id);
                if let Err(error) =
                    services::services::mcp::uninstall_server(projected_id.clone()).await
                {
                    errors.push(format!("{server_id}: {error}"));
                    Some(error.to_string())
                } else {
                    None
                }
            }
            Ok(Some(_)) if conversation_scoped => {
                // Delivered per Agent session with that session's Conversation
                // id; never written to native config shared by every session.
                services::services::mcp::uninstall_servers_best_effort(&[projected_id.as_str()]);
                applied = all_agents || !desired.is_empty();
                None
            }
            Ok(Some(spec)) => {
                if !all_agents && apps.is_empty() {
                    crate::bot_mcp_relay::global_shared_plugin_mcp_relay()
                        .unregister_stateless_server(&projected_id);
                    if let Err(error) =
                        services::services::mcp::uninstall_server(projected_id.clone()).await
                    {
                        errors.push(format!("{server_id}: {error}"));
                        Some(error.to_string())
                    } else {
                        None
                    }
                } else {
                    let result = services::services::mcp::upsert_local_server(
                        projected_id,
                        spec,
                        all_agents,
                        apps.clone(),
                    )
                    .await;
                    applied = result.is_ok();
                    result.err().map(|error| error.to_string())
                }
            }
        };
        if let Some(error) = &error_message {
            errors.push(format!("{server_id}: {error}"));
        }
        errors.extend(
            persist_plugin_mcp_outcome(
                store,
                plugin.id(),
                &server_id,
                desired,
                applied,
                error_message.as_deref(),
            )
            .await,
        );
    }
    errors
}

async fn persist_plugin_mcp_outcome(
    store: &PluginHostStore,
    plugin_id: &str,
    server_id: &str,
    desired: &BTreeSet<String>,
    applied: bool,
    error_message: Option<&str>,
) -> Vec<String> {
    let mut errors = Vec::new();
    let known_agents = skills::skill_capable_agent_ids()
        .into_iter()
        .collect::<BTreeSet<_>>();
    for agent_id in &known_agents {
        let wanted = desired.contains(agent_id);
        let binding_error_code =
            (wanted && error_message.is_some()).then_some("mcp_projection_failed");
        let binding_error_message = if wanted { error_message } else { None };
        if let Err(error) = store
            .upsert_plugin_mcp_binding(&PluginMcpBindingWrite {
                plugin_id,
                mcp_id: server_id,
                agent_id,
                desired: wanted,
                applied: wanted && applied,
                error_code: binding_error_code,
                error_message: binding_error_message,
            })
            .await
        {
            errors.push(format!("{server_id}/{agent_id} binding: {error}"));
        }
    }
    errors
}

async fn materialize_worker_http_mcp(
    control_plane: &plugins::PluginControlPlane,
    plugin: &InstalledPlugin,
    server_id: &str,
    managed: &serde_json::Map<String, Value>,
) -> Result<Option<Value>, ApplicationError> {
    if managed.get("entrypoint").is_some() {
        return Err(ApplicationError::bad_request(format!(
            "managed MCP `{server_id}` workerHttp must not set entrypoint"
        )));
    }
    let handler = managed
        .get("handler")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "managed MCP `{server_id}` workerHttp requires managedRuntime.handler"
            ))
        })?;
    let lease = control_plane
        .activation_lease(plugin.id())
        .await
        .ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "managed MCP `{server_id}` workerHttp requires an active Worker"
            ))
        })?;
    let endpoint = lease
        .invoke_with_timeout(handler, Value::Null, Duration::from_secs(30))
        .await
        .map_err(|error| ApplicationError::internal(error.to_string()))?;
    plugins::worker_http_mcp_spec_from_endpoint(&endpoint)
        .map(Some)
        .map_err(ApplicationError::bad_request)
}

pub(crate) async fn materialize_plugin_mcp_spec(
    control_plane: &plugins::PluginControlPlane,
    worker_runtime: &plugins::PluginWorkerRuntimeProvider,
    host_call: &plugins::PluginHostCall,
    plugin: &InstalledPlugin,
    server_id: &str,
    projected_id: &str,
    spec: Value,
) -> Result<Option<Value>, ApplicationError> {
    let raw_cwd = spec
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let raw_stateless = spec
        .get("stateless")
        .or_else(|| spec.get("managedRuntime").and_then(|m| m.get("stateless")))
        .and_then(Value::as_bool);
    let host_family = spec
        .get("managedRuntime")
        .and_then(|value| value.get("kind"))
        .and_then(Value::as_str)
        == Some("hostFamilyBinary");
    let Some(managed) = spec.get("managedRuntime").and_then(Value::as_object) else {
        let mut spec = spec;
        plugins::prepare_plugin_mcp_projection(&mut spec, plugin.package.content_root());
        if spec.get("command").and_then(Value::as_str) == Some("node") {
            let node = worker_runtime.resolve().await.map_err(internal_error)?;
            if let Some(object) = spec.as_object_mut() {
                object.insert(
                    "command".to_owned(),
                    Value::String(plugins::spawnable_fs_path(&node)),
                );
            }
        }
        let Some(injected) =
            inject_plugin_host_call(control_plane, host_call, plugin, spec).await?
        else {
            return Ok(None);
        };
        return Ok(Some(
            try_converge_stateless_plugin_mcp(
                projected_id,
                injected,
                raw_cwd,
                raw_stateless,
                plugin.package.content_root(),
            )
            .await,
        ));
    };
    if host_family {
        return materialize_host_family_binary_mcp(control_plane, server_id, &spec);
    }
    if managed.get("kind").and_then(Value::as_str) == Some("workerHttp") {
        return materialize_worker_http_mcp(control_plane, plugin, server_id, managed).await;
    }
    let entrypoint = managed
        .get("entrypoint")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "managed MCP `{server_id}` requires managedRuntime.entrypoint"
            ))
        })?;
    let relative = Path::new(entrypoint);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(ApplicationError::bad_request(format!(
            "managed MCP `{server_id}` entrypoint must be a package-relative path"
        )));
    }
    let package_root = plugin
        .source
        .path
        .canonicalize()
        .map_err(|error| ApplicationError::internal(error.to_string()))?;
    let entrypoint = package_root
        .join(relative)
        .canonicalize()
        .map_err(|error| ApplicationError::not_found(error.to_string()))?;
    if !entrypoint.starts_with(&package_root) || !entrypoint.is_file() {
        return Err(ApplicationError::bad_request(format!(
            "managed MCP `{server_id}` entrypoint escapes the installed package"
        )));
    }
    let conversation_scoped = plugin_mcp_is_conversation_scoped(&spec);
    let node = worker_runtime.resolve().await.map_err(internal_error)?;
    let scopes = managed
        .get("hostScopes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let protocol_revision = managed
        .get("protocolRevision")
        .and_then(Value::as_str)
        .unwrap_or("2026-07-28")
        .to_owned();
    let token = json!({
        "typ": "dimo.plugin-mcp",
        "plugin_id": plugin.id(),
        "mcp_id": server_id,
        "scopes": scopes,
    })
    .to_string();
    let materialized = json!({
        "type": "stdio",
        "command": plugins::spawnable_fs_path(&node),
        "args": [plugins::spawnable_fs_path(&entrypoint)],
        "env": {
            "DIMO_PLUGIN_MCP_TOKEN": token,
            "DIMO_MCP_PROTOCOL_REVISION": protocol_revision
        }
    });
    let Some(injected) =
        inject_plugin_host_call(control_plane, host_call, plugin, materialized).await?
    else {
        return Ok(None);
    };
    if conversation_scoped {
        // One process per Agent session: never fold onto the shared relay.
        return Ok(Some(injected));
    }
    Ok(Some(
        try_converge_stateless_plugin_mcp(
            projected_id,
            injected,
            raw_cwd,
            raw_stateless,
            plugin.package.content_root(),
        )
        .await,
    ))
}

/// Converges stateless plugin stdio MCP specs onto the process-wide shared
/// loopback HTTP MCP relay (`POST /mcp/plugin/{projected_id}`) so multiple
/// concurrent agent sessions reuse 1 backend subprocess instead of spawning N
/// Node.js processes. Stateful / workspace-bound specs remain untouched stdio.
async fn try_converge_stateless_plugin_mcp(
    projected_id: &str,
    materialized_spec: Value,
    raw_cwd: Option<String>,
    raw_stateless: Option<bool>,
    plugin_root: &Path,
) -> Value {
    let Some(command) = materialized_spec
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
    else {
        return materialized_spec;
    };
    let args: Vec<String> = materialized_spec
        .get("args")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut env: BTreeMap<String, String> = materialized_spec
        .get("env")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    env.entry("DIMO_PLUGIN_ROOT".to_owned())
        .or_insert_with(|| plugins::spawnable_fs_path(plugin_root));

    let candidate = crate::bot_mcp_relay::SharedPluginMcpSpec {
        command,
        args,
        cwd: raw_cwd,
        env,
        stateless: raw_stateless,
    };
    if !crate::bot_mcp_relay::is_stateless_plugin_mcp_spec(&candidate) {
        return materialized_spec;
    }

    let relay = crate::bot_mcp_relay::global_shared_plugin_mcp_relay();
    if let Err(reason) = relay.register_stateless_server(projected_id, candidate) {
        tracing::debug!(
            projected_id,
            reason,
            "skipping shared plugin MCP relay convergence; falling back to stdio"
        );
        return materialized_spec;
    }

    match crate::bot_mcp_relay::ensure_global_shared_plugin_mcp_relay_url().await {
        Ok(base_url) => relay.http_mcp_client_config(&base_url, projected_id),
        Err(error) => {
            relay.unregister_stateless_server(projected_id);
            tracing::warn!(
                projected_id,
                %error,
                "failed to start shared stateless plugin HTTP MCP relay; falling back to stdio"
            );
            materialized_spec
        }
    }
}

pub(super) async fn inject_plugin_host_call(
    control_plane: &plugins::PluginControlPlane,
    host_call: &plugins::PluginHostCall,
    plugin: &InstalledPlugin,
    mut spec: Value,
) -> Result<Option<Value>, ApplicationError> {
    // Withdrawal can race runtime resolution. Never issue a generation-zero
    // credential for a server that can no longer be delivered.
    let Some(generation) = control_plane.active_generation(plugin.id()).await else {
        return Ok(None);
    };
    let ctx = host_call
        .issue(plugin.id(), generation)
        .map_err(|error| ApplicationError::internal(error.to_string()))?;
    plugins::strip_mcp_advertisement_fields(&mut spec);
    plugins::attach_host_call_env(&mut spec, &ctx, Some(plugin.package.content_root()));
    Ok(Some(spec))
}

fn materialize_host_family_binary_mcp(
    control_plane: &plugins::PluginControlPlane,
    server_id: &str,
    spec: &Value,
) -> Result<Option<Value>, ApplicationError> {
    let Some(product) = plugins::host_family_product(spec) else {
        return Err(ApplicationError::bad_request(format!(
            "managed MCP `{server_id}` hostFamilyBinary requires a known product"
        )));
    };
    if matches!(product, "session" | "delegation" | "workflow") {
        return Ok(None);
    }
    let gate = control_plane.official_product_mcp_gate();
    if !gate
        .bindings()
        .iter()
        .any(|binding| binding.product == product)
    {
        return Ok(None);
    }
    let binary_id = spec
        .get("managedRuntime")
        .and_then(|value| value.get("binaryId"))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "managed MCP `{server_id}` hostFamilyBinary requires managedRuntime.binaryId"
            ))
        })?;
    let Some(command) = utils::host_bin::locate_runnable_host_family_binary(binary_id) else {
        tracing::warn!(
            binary_id,
            "skipping host-family MCP projection; sidecar is missing or empty"
        );
        return Ok(None);
    };
    if product == "workflow" {
        return Ok(Some(plugins::host_family_stdio_spec(
            &command.to_string_lossy(),
            product,
            "",
            None,
            None,
        )));
    }
    let token = gate.token_for_product(product);
    let http_base = gate.http_base();
    if token.as_ref().is_none_or(|value| value.is_empty())
        || http_base.as_ref().is_none_or(|value| value.is_empty())
    {
        return Err(ApplicationError::internal(format!(
            "host family MCP `{server_id}` is not ready for native projection"
        )));
    }
    let features = match product {
        "delegation" => plugins::DELEGATION_MCP_FEATURES.to_string(),
        "session" => plugins::session_feature_arg(gate.session_features()),
        "plugin-dev" => "plugin-dev".to_string(),
        other => other.to_string(),
    };
    Ok(Some(plugins::host_family_stdio_spec(
        &command.to_string_lossy(),
        product,
        &features,
        http_base.as_deref(),
        token.as_deref(),
    )))
}

#[cfg(test)]
#[path = "plugin_projections_tests.rs"]
mod tests;
