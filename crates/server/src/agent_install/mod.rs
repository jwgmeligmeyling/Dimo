//! Host-side Agent catalog and user-environment installer for `dimo-server`.

use std::{
    collections::{BTreeMap, HashMap},
    io::{IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use agents::{
    AgentAutoApproveMode, AgentConnectionId, AgentConnectionLaunch, AgentConnectionManager,
    AgentId, BuiltInProfile, BuiltInProfileCatalog, InstallCandidateSource, InstallEnvironment,
    InstallPlanner, InstallPlanningInput, LockedInstallSource, MANAGED_BUN_VERSION,
    MANAGED_NODE_VERSION, MANAGED_UV_VERSION, NpmRegistryHttpFetcher, ObservedUserComponent,
    OfficialRegistryHttpFetcher, PlannedDistributionKind, PlannedInstallComponent,
    ProfileComponent, ProfileInstallSource, ProfileTopology, RegistryCache, RegistrySnapshotClient,
    ResolvedInstallPlan, SessionLaunchLock, ShellFamily, SystemClock, UserEnvironmentAdoptDecision,
    UserEnvironmentLayout, current_platform, decide_user_environment_adopt,
    existing_path_satisfies_component, export_managed_bun_to_user_environment,
    export_managed_node_to_user_environment, fetch_npm_node_engine, managed_bun_artifact,
    managed_bun_download_urls, managed_node_artifact, managed_node_download_urls,
    managed_uv_artifact, managed_uv_download_urls, node_verified_for_install,
    npm_global_install_args_with_registry, npm_install_permission_denied,
    npm_install_resource_busy, npm_install_unsupported_node_engine,
    npm_package_name as npm_spec_name, npm_range_allows, overlay_npx_latest_from_npm,
    path_is_dimo_toolchain_shim, plan_required_components, registry_target_for_built_in_update,
    resolve_npm_shim, uv_verified_for_install, verify_artifact_bytes, version_at_least,
};
use api_types::AgentSource;
use chrono::Utc;
use db::{
    DBService,
    models::agent_management::{
        AgentMembershipRepository, NewAgentMembership, RegistrySnapshotRepository,
    },
};
use serde::Serialize;
use services::services::{
    agent_management::AgentManagementApplicationService, agent_registry::AgentRegistrySnapshotStore,
};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::AgentsCommand;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentCatalogGroup {
    BuiltIn,
    Registry,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentCatalogEntry {
    pub agent_id: String,
    pub display_name: String,
    pub description: String,
    pub group: AgentCatalogGroup,
    pub status: String,
    pub detail: String,
}

pub async fn run_agents_command(command: AgentsCommand) -> ExitCode {
    let data_dir = utils::assets::host_data_dir();
    let db = match DBService::new_at(&data_dir).await {
        Ok(db) => db,
        Err(error) => {
            eprintln!("could not open the Host data directory: {error}");
            return ExitCode::from(1);
        }
    };
    match command {
        AgentsCommand::List { json, refresh } => match list_agents(&db.pool, refresh).await {
            Ok(entries) => {
                if json {
                    match serde_json::to_string_pretty(&entries) {
                        Ok(body) => println!("{body}"),
                        Err(error) => {
                            eprintln!("{error}");
                            return ExitCode::from(1);
                        }
                    }
                } else {
                    print_catalog(&entries);
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{error}");
                ExitCode::from(1)
            }
        },
        AgentsCommand::Install { agent_id, yes } => {
            match install_agent(&db.pool, &data_dir, &agent_id, yes).await {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::from(1)
                }
            }
        }
    }
}

async fn list_agents(pool: &SqlitePool, refresh: bool) -> anyhow::Result<Vec<AgentCatalogEntry>> {
    let snapshot = load_registry_snapshot(pool, refresh).await?;
    let statuses = installation_statuses(pool).await?;
    let profiles = BuiltInProfileCatalog::bundled();
    let mut entries = Vec::new();
    let mut built_in_ids = std::collections::HashSet::new();
    for profile in profiles.profiles() {
        built_in_ids.insert(profile.agent_id.clone());
        let status = statuses
            .get(profile.agent_id.as_str())
            .cloned()
            .unwrap_or_else(|| "uninstalled".to_string());
        entries.push(AgentCatalogEntry {
            agent_id: profile.agent_id.to_string(),
            display_name: profile.display_name.to_string(),
            description: profile.description.to_string(),
            group: AgentCatalogGroup::BuiltIn,
            status,
            detail: profile_detail(profile),
        });
    }
    if let Some(snapshot) = snapshot {
        let mut extras = snapshot
            .entries
            .into_iter()
            .filter(|entry| {
                !built_in_ids.contains(&entry.agent_id)
                    && agents::suppressed_registry_built_in_agent_id(&entry.registry_id).is_none()
                    && agents::suppressed_registry_built_in_agent_id(entry.agent_id.as_str())
                        .is_none()
            })
            .map(|entry| {
                let status = statuses
                    .get(entry.agent_id.as_str())
                    .cloned()
                    .unwrap_or_else(|| "available".to_string());
                AgentCatalogEntry {
                    agent_id: entry.agent_id.to_string(),
                    display_name: entry.name,
                    description: entry.description,
                    group: AgentCatalogGroup::Registry,
                    status,
                    detail: registry_detail(&entry.distributions),
                }
            })
            .collect::<Vec<_>>();
        extras.sort_by(|left, right| left.display_name.cmp(&right.display_name));
        entries.extend(extras);
    }
    Ok(entries)
}

pub(crate) fn is_native_engine_profile(agent_id: &AgentId) -> bool {
    let catalog = BuiltInProfileCatalog::bundled();
    let Some(profile) = catalog.profile(agent_id) else {
        return false;
    };
    let mode_env = std::env::var("DIMO_ENGINE_MODE").ok();
    matches!(
        profile.effective_topology(
            agents::engine::EngineRuntimePreference::NativeFirst,
            mode_env.as_deref(),
        ),
        ProfileTopology::NativeEngine(_)
    )
}

fn profile_detail(profile: &BuiltInProfile) -> String {
    let names = profile
        .external_candidates
        .iter()
        .map(|candidate| candidate.executable)
        .collect::<Vec<_>>();
    match profile.topology {
        ProfileTopology::AdapterBacked => format!("adapter {}", names.join(" + ")),
        ProfileTopology::NativeAcp => format!("native {}", names.join(" ")),
        ProfileTopology::NativeEngine(_) => format!("native engine {}", names.join(" ")),
    }
}

fn registry_detail(distributions: &agents::RegistryDistributions) -> String {
    let mut kinds = Vec::new();
    if distributions.binary.is_some() {
        kinds.push("binary");
    }
    if distributions.npx.is_some() {
        kinds.push("npx");
    }
    if distributions.uvx.is_some() {
        kinds.push("uvx");
    }
    if kinds.is_empty() {
        "registry".to_string()
    } else {
        kinds.join(" ")
    }
}

fn print_catalog(entries: &[AgentCatalogEntry]) {
    let (built_in, registry): (Vec<_>, Vec<_>) = entries
        .iter()
        .partition(|entry| entry.group == AgentCatalogGroup::BuiltIn);
    println!("Built-in");
    if built_in.is_empty() {
        println!("  (none)");
    } else {
        for entry in built_in {
            print_entry(entry);
        }
    }
    println!();
    println!("ACP Registry");
    if registry.is_empty() {
        println!("  (refresh with `dimo-server list --refresh`)");
    } else {
        for entry in registry {
            print_entry(entry);
        }
    }
}

fn print_entry(entry: &AgentCatalogEntry) {
    println!(
        "  {:<20} {:<22} {:<14} {}",
        entry.agent_id, entry.display_name, entry.status, entry.detail
    );
}

async fn installation_statuses(pool: &SqlitePool) -> anyhow::Result<HashMap<String, String>> {
    let rows = sqlx::query_as::<_, (String, String)>(
        r#"SELECT agent_id, lifecycle
           FROM agent_installation
           WHERE current_lock_id IS NOT NULL"#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

async fn load_registry_snapshot(
    pool: &SqlitePool,
    refresh: bool,
) -> anyhow::Result<Option<agents::RegistrySnapshot>> {
    let store = AgentRegistrySnapshotStore::new(RegistrySnapshotRepository::new(pool.clone()));
    let existing = store.load().await?;
    if !refresh && existing.is_some() {
        return Ok(existing);
    }
    let mut cache = existing
        .clone()
        .map(RegistryCache::from_snapshot)
        .unwrap_or_default();
    let client = RegistrySnapshotClient::new(
        std::sync::Arc::new(OfficialRegistryHttpFetcher::default()),
        std::sync::Arc::new(SystemClock),
    );
    let view = if refresh {
        client.refresh(&mut cache).await
    } else {
        client.open(&mut cache).await
    };
    if let Some(error) = view.refresh_error {
        if existing.is_some() {
            eprintln!("registry refresh failed; using the cached snapshot: {error}");
            return Ok(existing);
        }
        anyhow::bail!("ACP Registry is unavailable: {error}");
    }
    if let Some(snapshot) = cache.snapshot().cloned() {
        store.save(&snapshot).await?;
        Ok(Some(snapshot))
    } else {
        Ok(existing)
    }
}

pub async fn install_agent_unattended(
    pool: &SqlitePool,
    data_dir: &Path,
    raw_id: &str,
) -> anyhow::Result<()> {
    install_agent(pool, data_dir, raw_id, true).await
}

pub async fn plan_host_agent_install(
    pool: &SqlitePool,
    raw_id: &str,
) -> anyhow::Result<ResolvedInstallPlan> {
    Ok(plan_host_agent_install_with_overlay(pool, raw_id).await?.0)
}

pub async fn plan_host_agent_install_with_overlay(
    pool: &SqlitePool,
    raw_id: &str,
) -> anyhow::Result<(ResolvedInstallPlan, Vec<String>)> {
    let agent_id = AgentId::parse(raw_id)
        .map_err(|error| anyhow::anyhow!("invalid Agent id `{raw_id}`: {error}"))?;
    resolve_plan(pool, &agent_id).await
}

pub async fn install_resolved_plan(
    pool: &SqlitePool,
    data_dir: &Path,
    plan: &ResolvedInstallPlan,
) -> anyhow::Result<()> {
    install_resolved_plan_with_progress(pool, data_dir, plan, |_, _| {}).await
}

pub async fn install_resolved_plan_with_progress<F>(
    pool: &SqlitePool,
    data_dir: &Path,
    plan: &ResolvedInstallPlan,
    mut on_progress: F,
) -> anyhow::Result<()>
where
    F: FnMut(u8, &str),
{
    on_progress(
        10,
        &format!(
            "[env] agent={} platform={}",
            plan.agent_id.as_str(),
            plan.platform
        ),
    );
    for component in &plan.components {
        on_progress(
            12,
            &format!(
                "[plan] {} ({:?}) -> {}@{}",
                component.component_id,
                component.distribution_kind,
                component.resolved_source,
                component.version
            ),
        );
    }
    let home =
        dirs::home_dir().ok_or_else(|| anyhow::anyhow!("could not resolve the home directory"))?;
    let managed_artifacts = utils::path::managed_artifacts_directory(&home, data_dir);
    let node_requirements = if plan
        .components
        .iter()
        .any(|component| component.distribution_kind == PlannedDistributionKind::Npx)
    {
        plan_node_requirements(plan).await
    } else {
        Vec::new()
    };
    let node = if plan
        .components
        .iter()
        .any(|component| component.distribution_kind == PlannedDistributionKind::Npx)
    {
        let resolved =
            resolve_node_runtime(&managed_artifacts, &node_requirements, &mut on_progress).await?;
        on_progress(
            16,
            &format!(
                "[env] node={} | npm={}",
                resolved.runtime.node.display(),
                resolved.runtime.npm.display()
            ),
        );
        Some(resolved)
    } else {
        None
    };
    let uv = if plan
        .components
        .iter()
        .any(|component| component.distribution_kind == PlannedDistributionKind::Uvx)
    {
        let resolved = resolve_uv_runtime(&managed_artifacts).await?;
        on_progress(18, &format!("[env] uv={}", resolved.display()));
        Some(resolved)
    } else {
        None
    };
    if let Some(resolved) = node.as_ref()
        && (!resolved.is_managed || resolved.exported_to_user_path)
    {
        utils::shell::expose_user_bin_to_process_path(&resolved.runtime.bin_dir);
    }
    if let Some(executable) = uv.as_ref().and_then(|path| path.parent()) {
        utils::shell::expose_user_bin_to_process_path(executable);
    }
    let native_engine = is_native_engine_profile(&plan.agent_id);
    if native_engine {
        on_progress(
            20,
            utils::ui_locale::UiLocale::current()
                .pick("Checking native engine environment", "正在检查原生引擎环境"),
        );
    }
    on_progress(
        22,
        &format!(
            "[probe] checking local executables for {}",
            plan.agent_id.as_str()
        ),
    );
    let mut user_env = UserEnvironmentLayout::for_current_user(&home);
    let live_prefix = if node.as_ref().is_some_and(|resolved| resolved.is_managed) {
        live_npm_global_prefix(None).await.filter(|prefix| {
            !prefix.starts_with(&managed_artifacts) && !live_prefix_has_bundled_node(prefix)
        })
    } else {
        live_npm_global_prefix(node.as_ref().map(|resolved| &resolved.runtime))
            .await
            .filter(|prefix| !prefix.starts_with(&managed_artifacts))
    };
    user_env = user_env.with_live_npm_prefix_if_writable(live_prefix);
    on_progress(
        35,
        &format!(
            "[env] npm_prefix={} | user_bin={}",
            user_env.npm_prefix.display(),
            user_env.user_bin.display()
        ),
    );
    prepare_user_environment(&user_env).await?;
    let _bun = if profile_requires_bun(&plan.agent_id) {
        let resolved = resolve_bun_runtime(
            &managed_artifacts,
            node.as_ref().map(|resolved| &resolved.runtime),
            &user_env,
        )
        .await?;
        on_progress(36, &format!("[env] bun={}", resolved.display()));
        if let Some(executable) = resolved.parent() {
            utils::shell::expose_user_bin_to_process_path(executable);
        }
        Some(resolved)
    } else {
        None
    };
    let managed_node_bin_dir = node
        .as_ref()
        .filter(|resolved| resolved.is_managed)
        .map(|resolved| resolved.runtime.bin_dir.as_path());
    let installation = if let Some(adopted) = try_adopt_at_home(
        &plan.agent_id,
        plan,
        &user_env,
        Some(&home),
        managed_node_bin_dir,
    )
    .await?
    {
        tracing::info!("Using the user-environment CLI that already matches the planned versions.");
        for component in &adopted.components {
            on_progress(
                60,
                &format!(
                    "[adopt] {} {} ({})",
                    component.kind,
                    component.version,
                    component.absolute_path.display()
                ),
            );
        }
        adopted
    } else {
        if native_engine {
            on_progress(
                48,
                utils::ui_locale::UiLocale::current()
                    .pick("Installing Agent runtime", "正在安装 Agent 运行时"),
            );
        }
        install_plan(
            plan,
            &mut user_env,
            node.as_ref().map(|resolved| &resolved.runtime),
            managed_node_bin_dir,
            uv.as_deref(),
            &mut on_progress,
        )
        .await?
    };
    if native_engine {
        on_progress(
            85,
            utils::ui_locale::UiLocale::current()
                .pick("Verifying native engine readiness", "正在验证原生引擎就绪"),
        );
    } else {
        on_progress(
            85,
            &format!(
                "$ {} {} (verify ACP handshake)",
                installation.launch_lock.absolute_acp_program.display(),
                installation.launch_lock.args.join(" ")
            ),
        );
    }
    ensure_installation_matches_plan(plan, &installation)?;
    persist_lock(pool, plan, &installation).await?;
    let working_dir = data_dir.join("agents").join(plan.agent_id.as_str());
    tokio::fs::create_dir_all(&working_dir).await?;
    match verify_handshake(&plan.agent_id, &installation.launch_lock, &working_dir).await {
        Ok(()) => {
            if native_engine {
                on_progress(
                    95,
                    utils::ui_locale::UiLocale::current()
                        .pick("Installation and verification complete", "安装与验证完成"),
                );
            } else {
                on_progress(95, "[handshake] ACP initialize check passed");
            }
        }
        Err(error) => {
            if native_engine {
                tracing::info!(
                    "Installed native runtime; readiness check will be retried when a session starts ({error})"
                );
                on_progress(
                    95,
                    &format!("[verify] deferred until session start: {error}"),
                );
            } else {
                tracing::info!(
                    "Installed CLI; ACP handshake will be retried when a session starts ({error})"
                );
                on_progress(
                    95,
                    &format!("[handshake] deferred until session start: {error}"),
                );
            }
        }
    }
    let summary = if native_engine {
        format!(
            "[ready] {} runtime={}",
            plan.agent_id.as_str(),
            if installation.launch_lock.runtime_version.is_empty() {
                &installation.launch_lock.acp_version
            } else {
                &installation.launch_lock.runtime_version
            }
        )
    } else {
        format!(
            "[ready] {} runtime={} acp={}",
            plan.agent_id.as_str(),
            if installation.launch_lock.runtime_version.is_empty() {
                "n/a"
            } else {
                &installation.launch_lock.runtime_version
            },
            installation.launch_lock.acp_version
        )
    };
    if native_engine {
        tracing::info!(
            "Installed {} native runtime {}",
            plan.agent_id.as_str(),
            installation.launch_lock.runtime_version
        );
    } else {
        tracing::info!(
            "Installed {} runtime {} / ACP {}",
            plan.agent_id.as_str(),
            installation.launch_lock.runtime_version,
            installation.launch_lock.acp_version
        );
    }
    on_progress(98, &summary);
    Ok(())
}

async fn install_agent(
    pool: &SqlitePool,
    data_dir: &Path,
    raw_id: &str,
    yes: bool,
) -> anyhow::Result<()> {
    let agent_id = AgentId::parse(raw_id)
        .map_err(|error| anyhow::anyhow!("invalid Agent id `{raw_id}`: {error}"))?;
    ensure_membership(pool, &agent_id).await?;
    let (plan, _) = resolve_plan(pool, &agent_id).await?;
    if !yes && !confirm_install(&plan)? {
        anyhow::bail!("installation canceled");
    }
    println!(
        "Installing {} ({})",
        display_name_for(&agent_id),
        agent_id.as_str()
    );
    install_resolved_plan(pool, data_dir, &plan).await
}

fn display_name_for(agent_id: &AgentId) -> String {
    BuiltInProfileCatalog::bundled()
        .profile(agent_id)
        .map(|profile| profile.display_name.to_string())
        .unwrap_or_else(|| agent_id.to_string())
}

fn confirm_install(plan: &ResolvedInstallPlan) -> anyhow::Result<bool> {
    println!("Plan");
    for component in &plan.components {
        println!(
            "  {:<18} {:<8} {}",
            component.component_id,
            format!("{:?}", component.distribution_kind).to_lowercase(),
            component.resolved_source
        );
    }
    if !std::io::stdin().is_terminal() {
        anyhow::bail!("pass --yes to install without a prompt");
    }
    eprint!("Install these user-environment packages? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes" | "Yes" | "YES"))
}

async fn ensure_membership(pool: &SqlitePool, agent_id: &AgentId) -> anyhow::Result<()> {
    let repository = AgentMembershipRepository::new(pool.clone());
    if repository.find(agent_id).await?.is_some() {
        return Ok(());
    }
    if BuiltInProfileCatalog::bundled().profile(agent_id).is_some() {
        anyhow::bail!("built-in Agent `{agent_id}` is missing from membership");
    }
    let snapshot = load_registry_snapshot(pool, true).await?.ok_or_else(|| {
        anyhow::anyhow!("ACP Registry is empty; run `dimo-server list --refresh`")
    })?;
    let entry = snapshot
        .entries
        .iter()
        .find(|entry| &entry.agent_id == agent_id)
        .ok_or_else(|| anyhow::anyhow!("unknown Agent `{agent_id}`; run `dimo-server list`"))?;
    let position = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM agent_membership",
    )
    .fetch_one(pool)
    .await?;
    repository
        .add(NewAgentMembership {
            agent_id: agent_id.clone(),
            source: AgentSource::OfficialRegistry,
            built_in: false,
            retired: false,
            enabled: true,
            position,
            retained_metadata_json: Some(
                serde_json::json!({
                    "name": entry.name,
                    "description": entry.description,
                    "version": entry.version,
                    "registry_id": entry.registry_id,
                })
                .to_string(),
            ),
            retained_icon_svg: entry.icon_svg.clone(),
        })
        .await?;
    Ok(())
}

async fn resolve_plan(
    pool: &SqlitePool,
    agent_id: &AgentId,
) -> anyhow::Result<(ResolvedInstallPlan, Vec<String>)> {
    let _ = utils::shell::refresh_process_path_after_install().await;
    let platform = current_platform();
    let system_node = utils::shell::resolve_executable_path("node")
        .await
        .is_some()
        && utils::shell::resolve_executable_path("npm").await.is_some();
    let node_verified = node_verified_for_install(system_node, &platform);
    let uv_verified = uv_verified_for_install(
        utils::shell::resolve_executable_path("uv").await.is_some(),
        &platform,
    );
    let python_verified = utils::shell::resolve_executable_path("python3")
        .await
        .is_some()
        || utils::shell::resolve_executable_path("python")
            .await
            .is_some();
    let membership = AgentMembershipRepository::new(pool.clone())
        .find(agent_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Agent `{agent_id}` has not been added"))?;
    let source = match membership.source {
        AgentSource::BuiltInProfile => {
            let snapshot = load_registry_snapshot(pool, false).await?;
            let registry_target = snapshot.and_then(|snapshot| {
                registry_target_for_built_in_update(
                    &BuiltInProfileCatalog::bundled(),
                    &snapshot,
                    agent_id,
                )
            });
            match registry_target {
                Some(target) => {
                    InstallCandidateSource::BuiltInProfileWithRegistry(Box::new(target))
                }
                None => InstallCandidateSource::BuiltInProfile,
            }
        }
        AgentSource::OfficialRegistry => {
            let snapshot = load_registry_snapshot(pool, false)
                .await?
                .ok_or_else(|| anyhow::anyhow!("ACP Registry cache is empty"))?;
            let entry = snapshot
                .entries
                .iter()
                .find(|entry| &entry.agent_id == agent_id)
                .ok_or_else(|| {
                    anyhow::anyhow!("Agent `{agent_id}` is not in the Registry cache")
                })?;
            InstallCandidateSource::Registry(Box::new(entry.lock_add_target(snapshot.id)))
        }
        AgentSource::UserDefinition => {
            let target = AgentManagementApplicationService::new(pool.clone())
                .user_install_target(agent_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("user-declared Agent `{agent_id}` was not found"))?;
            InstallCandidateSource::UserDefinition(Box::new(target))
        }
        AgentSource::RetiredLegacy => anyhow::bail!("retired Agents cannot be installed"),
    };
    let mut plan = InstallPlanner::bundled()
        .plan(InstallPlanningInput {
            agent_id: agent_id.clone(),
            source,
            platform,
            environment: InstallEnvironment {
                node_verified,
                uv_verified,
                python_verified,
            },
        })
        .map_err(anyhow::Error::from)?;
    let overlay_fetched = overlay_npx_latest_from_npm(&mut plan).await;
    Ok((plan, overlay_fetched))
}

struct InstalledComponent {
    kind: String,
    absolute_path: PathBuf,
    version: String,
    sha256: Option<String>,
}

struct InstalledPlan {
    launch_lock: SessionLaunchLock,
    components: Vec<InstalledComponent>,
}

async fn resolve_local_candidate_executable(
    agent_id: &AgentId,
    executable: &str,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = utils::shell::resolve_executable_path(executable).await
        && !agents::launch_program_is_legacy_acp_shim(agent_id, &path)
    {
        return Some(path);
    }
    if is_native_engine_profile(agent_id)
        && let Some(resolved) = home
            .map(Path::to_path_buf)
            .or_else(dirs::home_dir)
            .and_then(|home_dir| agents::resolve_native_engine_cli(agent_id.as_str(), &home_dir))
        && !agents::launch_program_is_legacy_acp_shim(agent_id, &resolved)
    {
        return Some(resolved);
    }
    None
}

async fn try_adopt_at_home(
    agent_id: &AgentId,
    plan: &ResolvedInstallPlan,
    user_env: &UserEnvironmentLayout,
    home: Option<&Path>,
    extra_node_bin_dir: Option<&Path>,
) -> anyhow::Result<Option<InstalledPlan>> {
    try_adopt_with_options(agent_id, plan, user_env, home, true, extra_node_bin_dir).await
}

async fn try_adopt_with_options(
    agent_id: &AgentId,
    plan: &ResolvedInstallPlan,
    user_env: &UserEnvironmentLayout,
    home: Option<&Path>,
    check_system_path: bool,
    extra_node_bin_dir: Option<&Path>,
) -> anyhow::Result<Option<InstalledPlan>> {
    let catalog = BuiltInProfileCatalog::bundled();
    let Some(profile) = catalog.profile(agent_id) else {
        return Ok(None);
    };
    let requires_separate_runtime = matches!(profile.topology, ProfileTopology::AdapterBacked)
        && profile
            .external_candidates
            .iter()
            .any(|candidate| candidate.component == ProfileComponent::AgentRuntime);
    let mut components = Vec::new();
    for kind in [
        ProfileComponent::AgentRuntime,
        ProfileComponent::AcpAdapter,
        ProfileComponent::CombinedRuntime,
    ] {
        let matching = profile
            .external_candidates
            .iter()
            .filter(|candidate| candidate.component == kind)
            .collect::<Vec<_>>();
        if matching.is_empty() {
            continue;
        }
        let mut resolved = None;
        for candidate in matching {
            if candidate.version_args.is_empty() {
                continue;
            }
            let path = if check_system_path {
                resolve_local_candidate_executable(agent_id, candidate.executable, home).await
            } else if is_native_engine_profile(agent_id) {
                home.and_then(|home_dir| {
                    agents::resolve_native_engine_cli(agent_id.as_str(), home_dir)
                })
            } else {
                None
            };
            let Some(path) = path else {
                continue;
            };
            let path = utils::process::prefer_direct_spawn_executable(
                tokio::fs::canonicalize(&path).await?,
            );
            if agents::launch_program_is_legacy_acp_shim(agent_id, &path) {
                return Ok(None);
            }
            let version =
                probe_version_with_path(&path, candidate.version_args, extra_node_bin_dir)
                    .await
                    .unwrap_or_default();
            if version.is_empty() {
                continue;
            }
            resolved = Some(InstalledComponent {
                kind: match candidate.component {
                    ProfileComponent::AgentRuntime => "agent_runtime",
                    ProfileComponent::AcpAdapter => "acp_adapter",
                    ProfileComponent::CombinedRuntime => "combined_runtime",
                }
                .to_string(),
                absolute_path: path,
                version,
                sha256: None,
            });
            break;
        }
        match resolved {
            Some(component) => components.push(component),
            None if kind == ProfileComponent::AgentRuntime && !requires_separate_runtime => {
                continue;
            }
            None => return Ok(None),
        }
    }
    let observed = components
        .iter()
        .map(|component| ObservedUserComponent {
            component_id: component.kind.clone(),
            version: Some(component.version.clone()),
        })
        .collect::<Vec<_>>();
    if decide_user_environment_adopt(&plan_required_components(plan), &observed)
        != UserEnvironmentAdoptDecision::Adopt
    {
        return Ok(None);
    }
    for component in &mut components {
        component.sha256 = Some(file_sha256(&component.absolute_path).await?);
    }
    Ok(Some(build_installed_plan(
        agent_id,
        plan,
        user_env,
        components,
        extra_node_bin_dir,
    )?))
}

mod installers;
mod plan;
#[allow(unused_imports)]
use installers::*;
#[allow(unused_imports)]
use plan::*;

#[cfg(test)]
mod tests;
