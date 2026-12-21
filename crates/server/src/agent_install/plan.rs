use super::*;

pub(super) async fn install_plan<F>(
    plan: &ResolvedInstallPlan,
    user_env: &mut UserEnvironmentLayout,
    node: Option<&NodeRuntime>,
    managed_node_bin_dir: Option<&Path>,
    uv: Option<&Path>,
    on_progress: &mut F,
) -> anyhow::Result<InstalledPlan>
where
    F: FnMut(u8, &str),
{
    let mut components = Vec::new();
    for component in &plan.components {
        let version_args =
            component_version_args(&plan.agent_id, &component.component_id, &component.command);
        if let Some(existing) = existing_component(
            &plan.agent_id,
            component,
            user_env,
            version_args,
            managed_node_bin_dir,
        )
        .await
        {
            tracing::info!(
                "Reusing {} {} at {}",
                component.component_id,
                existing.1,
                existing.0.display()
            );
            on_progress(
                58,
                &format!(
                    "[reuse] {} {} ({})",
                    component.component_id,
                    existing.1,
                    existing.0.display()
                ),
            );
            components.push(InstalledComponent {
                kind: component.component_id.clone(),
                absolute_path: existing.0,
                version: existing.1,
                sha256: None,
            });
            continue;
        }
        let path = match component.distribution_kind {
            PlannedDistributionKind::Npx => {
                install_npm(component, user_env, node, on_progress).await?
            }
            PlannedDistributionKind::Uvx => {
                install_uv(component, user_env, uv, on_progress).await?
            }
            PlannedDistributionKind::Binary => {
                install_binary(&plan.agent_id, component, user_env, on_progress).await?
            }
        };
        let version = probe_version_with_path(&path, version_args, managed_node_bin_dir)
            .await
            .unwrap_or_else(|| component.version.clone());
        on_progress(
            75,
            &format!(
                "[installed] {} {} -> {}",
                component.component_id,
                version,
                path.display()
            ),
        );
        components.push(InstalledComponent {
            kind: component.component_id.clone(),
            absolute_path: path,
            version,
            sha256: None,
        });
    }
    for component in &mut components {
        component.sha256 = Some(file_sha256(&component.absolute_path).await?);
    }
    build_installed_plan(
        &plan.agent_id,
        plan,
        user_env,
        components,
        managed_node_bin_dir,
    )
}

pub(super) fn ensure_installation_matches_plan(
    plan: &ResolvedInstallPlan,
    installation: &InstalledPlan,
) -> anyhow::Result<()> {
    let observed = installation
        .components
        .iter()
        .map(|component| ObservedUserComponent {
            component_id: component.kind.clone(),
            version: Some(component.version.clone()),
        })
        .collect::<Vec<_>>();
    match decide_user_environment_adopt(&plan_required_components(plan), &observed) {
        UserEnvironmentAdoptDecision::Adopt => Ok(()),
        UserEnvironmentAdoptDecision::Install { missing, outdated } => anyhow::bail!(
            "installed runtime does not match the update plan (missing {missing:?}, outdated {outdated:?})"
        ),
    }
}

pub(super) fn build_installed_plan(
    agent_id: &AgentId,
    plan: &ResolvedInstallPlan,
    user_env: &UserEnvironmentLayout,
    components: Vec<InstalledComponent>,
    managed_node_bin_dir: Option<&Path>,
) -> anyhow::Result<InstalledPlan> {
    let runtime = components.iter().find(|component| {
        matches!(
            component.kind.as_str(),
            "agent_runtime" | "combined_runtime"
        )
    });
    let acp = components
        .iter()
        .find(|component| matches!(component.kind.as_str(), "acp_adapter" | "combined_runtime"))
        .ok_or_else(|| anyhow::anyhow!("installation is missing the primary executable"))?;
    let mut args = plan
        .components
        .iter()
        .find(|component| component.component_id == acp.kind)
        .map(|component| component.args.clone())
        .unwrap_or_default();
    if let Some(profile) = BuiltInProfileCatalog::bundled().profile(agent_id)
        && let Some(component_kind) = match acp.kind.as_str() {
            "agent_runtime" => Some(ProfileComponent::AgentRuntime),
            "acp_adapter" => Some(ProfileComponent::AcpAdapter),
            "combined_runtime" => Some(ProfileComponent::CombinedRuntime),
            _ => None,
        }
    {
        agents::normalize_acp_launch_args_for_program(
            profile,
            component_kind,
            Some(&acp.absolute_path),
            &mut args,
        );
    }
    let mut env = BTreeMap::new();
    let mut path_entries = Vec::new();
    if let Some(node_bin) = managed_node_bin_dir {
        path_entries.push(node_bin.to_path_buf());
    }
    path_entries.extend(user_env.path_entries());
    path_entries.extend(
        components
            .iter()
            .filter_map(|component| component.absolute_path.parent().map(Path::to_path_buf)),
    );
    path_entries.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let mut seen_paths = std::collections::HashSet::new();
    path_entries.retain(|entry| !entry.as_os_str().is_empty() && seen_paths.insert(entry.clone()));
    env.insert(
        "PATH".to_string(),
        std::env::join_paths(path_entries)?
            .to_string_lossy()
            .into_owned(),
    );
    if let Some(runtime) = runtime {
        agents::bind_runtime_executable_env(agent_id, &runtime.absolute_path, &mut env);
    }
    Ok(InstalledPlan {
        launch_lock: SessionLaunchLock {
            agent_id: agent_id.clone(),
            absolute_acp_program: acp.absolute_path.clone(),
            args,
            env,
            runtime_version: runtime
                .map(|component| component.version.clone())
                .unwrap_or_default(),
            acp_version: acp.version.clone(),
        },
        components,
    })
}

pub(super) fn component_version_args(
    agent_id: &AgentId,
    component_id: &str,
    command: &str,
) -> &'static [&'static str] {
    let catalog = BuiltInProfileCatalog::bundled();
    let Some(profile) = catalog.profile(agent_id) else {
        return &["--version"];
    };
    let expected = match component_id {
        "agent_runtime" => ProfileComponent::AgentRuntime,
        "acp_adapter" => ProfileComponent::AcpAdapter,
        "combined_runtime" => ProfileComponent::CombinedRuntime,
        _ => return &["--version"],
    };
    let command = command.trim();
    if !command.is_empty()
        && let Some(candidate) = profile.external_candidates.iter().find(|candidate| {
            candidate.component == expected && candidate.executable.eq_ignore_ascii_case(command)
        })
    {
        return candidate.version_args;
    }
    profile
        .external_candidates
        .iter()
        .find(|candidate| candidate.component == expected)
        .map(|candidate| candidate.version_args)
        .unwrap_or(&["--version"])
}

pub(super) async fn existing_component(
    agent_id: &AgentId,
    component: &PlannedInstallComponent,
    user_env: &UserEnvironmentLayout,
    version_args: &[&str],
    extra_node_bin_dir: Option<&Path>,
) -> Option<(PathBuf, String)> {
    let command = component.command.trim();
    if command.is_empty() || command == "npm" || command == "uv" {
        return None;
    }
    let lookup_name = Path::new(command)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(command);
    let user_bin_candidate = user_bin_destination(&user_env.user_bin, command, Path::new(command));
    let path = if user_bin_candidate.is_file() {
        user_bin_candidate
    } else {
        resolve_local_candidate_executable(agent_id, lookup_name, None).await?
    };
    let path =
        utils::process::prefer_direct_spawn_executable(tokio::fs::canonicalize(path).await.ok()?);
    if agents::launch_program_is_legacy_acp_shim(agent_id, &path) {
        return None;
    }
    if component.distribution_kind == PlannedDistributionKind::Binary
        && let agents::ArtifactTrust::ExpectedSha256 { sha256 } = &component.trust
        && file_sha256(&path)
            .await
            .is_ok_and(|actual| actual.eq_ignore_ascii_case(sha256))
    {
        let siblings_present = BuiltInProfileCatalog::bundled()
            .profile(agent_id)
            .map(|profile| profile.binary_required_siblings_for_command(command, cfg!(windows)))
            .unwrap_or(&[])
            .iter()
            .all(|sibling| {
                let name = Path::new(sibling)
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or(sibling);
                path.parent().is_some_and(|dir| dir.join(name).is_file())
            });
        if siblings_present {
            return Some((path, component.version.clone()));
        }
    }
    if version_args.is_empty() {
        return None;
    }
    let version = probe_version_with_path(&path, version_args, extra_node_bin_dir).await?;
    existing_path_satisfies_component(&component.component_id, &version, &component.version)
        .then_some((path, version))
}

#[derive(Debug, Clone)]
pub(super) struct NodeRuntime {
    pub(super) node: PathBuf,
    pub(super) npm: PathBuf,
    pub(super) bin_dir: PathBuf,
}

pub(super) fn prepend_command_path(command: &mut tokio::process::Command, directory: &Path) {
    let existing = std::env::var_os("PATH").unwrap_or_default();
    let mut entries = vec![directory.to_path_buf()];
    entries.extend(std::env::split_paths(&existing));
    if let Ok(joined) = std::env::join_paths(entries) {
        command.env("PATH", joined);
    }
}

pub(super) const MAX_MANAGED_TOOL_BYTES: usize = 128 * 1024 * 1024;

pub(super) fn managed_node_runtime(managed_artifacts_dir: &Path) -> Option<NodeRuntime> {
    let platform = current_platform();
    let artifact = managed_node_artifact(&platform)?;
    let archive_root = managed_artifacts_dir
        .join("agent-tools")
        .join("node")
        .join(MANAGED_NODE_VERSION)
        .join(&platform)
        .join(format!("node-v{MANAGED_NODE_VERSION}-{}", artifact.target));
    let bin_dir = if cfg!(windows) {
        archive_root
    } else {
        archive_root.join("bin")
    };
    Some(NodeRuntime {
        node: bin_dir.join(if cfg!(windows) { "node.exe" } else { "node" }),
        npm: bin_dir.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
        bin_dir,
    })
}

pub(super) fn profile_requires_bun(agent_id: &AgentId) -> bool {
    BuiltInProfileCatalog::bundled()
        .profile(agent_id)
        .is_some_and(|profile| {
            profile
                .dependencies
                .iter()
                .any(|dep| dep.executable == "bun" && dep.required)
        })
}

pub(super) fn managed_uv_executable(managed_artifacts_dir: &Path) -> Option<PathBuf> {
    let artifact = managed_uv_artifact(&current_platform())?;
    let executable = if cfg!(windows) { "uv.exe" } else { "uv" };
    Some(
        managed_artifacts_dir
            .join("agent-tools")
            .join("uv")
            .join(MANAGED_UV_VERSION)
            .join(current_platform())
            .join(format!("uv-{}", artifact.target))
            .join(executable),
    )
}

pub(super) fn managed_bun_executable(managed_artifacts_dir: &Path) -> Option<PathBuf> {
    let artifact = managed_bun_artifact(&current_platform())?;
    let executable = if cfg!(windows) { "bun.exe" } else { "bun" };
    Some(
        managed_artifacts_dir
            .join("agent-tools")
            .join("bun")
            .join(MANAGED_BUN_VERSION)
            .join(current_platform())
            .join(format!("bun-{}", artifact.target))
            .join(executable),
    )
}

pub(super) async fn discover_system_node_runtime() -> Option<NodeRuntime> {
    let node = utils::shell::resolve_executable_path("node").await?;
    let npm = utils::shell::resolve_executable_path(if cfg!(windows) { "npm.cmd" } else { "npm" })
        .await?;
    let bin_dir = node.parent()?.to_path_buf();
    Some(NodeRuntime { node, npm, bin_dir })
}

#[derive(Debug, Clone)]
pub(super) struct ResolvedNodeRuntime {
    pub(super) runtime: NodeRuntime,
    pub(super) is_managed: bool,
    pub(super) exported_to_user_path: bool,
}

pub(super) fn live_prefix_has_bundled_node(prefix: &Path) -> bool {
    if cfg!(windows) {
        prefix.join("node.exe").is_file() || prefix.join("node.cmd").is_file()
    } else {
        prefix.join("bin").join("node").is_file()
    }
}

pub(super) fn profile_node_requirements(plan: &ResolvedInstallPlan) -> Vec<String> {
    let mut requirements = Vec::new();
    let catalog = BuiltInProfileCatalog::bundled();
    let Some(profile) = catalog.profile(&plan.agent_id) else {
        return requirements;
    };
    for source in &profile.install_sources {
        if let ProfileInstallSource::Npx {
            node_requirement, ..
        } = source
        {
            let req = node_requirement.trim();
            if !req.is_empty() && !requirements.iter().any(|existing| existing == req) {
                requirements.push(req.to_string());
            }
        }
    }
    for dep in profile.dependencies {
        if dep.required && dep.executable.eq_ignore_ascii_case("node") {
            let req = dep.requirement.en().trim();
            if !req.is_empty() && !requirements.iter().any(|existing| existing == req) {
                requirements.push(req.to_string());
            }
        }
    }
    requirements
}

pub(super) async fn plan_node_requirements(plan: &ResolvedInstallPlan) -> Vec<String> {
    let mut requirements = profile_node_requirements(plan);
    let fetcher = NpmRegistryHttpFetcher::new();
    for component in &plan.components {
        if component.distribution_kind != PlannedDistributionKind::Npx {
            continue;
        }
        let package = npm_spec_name(&component.resolved_source);
        let version = component.version.trim();
        if package.is_empty() || version.is_empty() {
            continue;
        }
        if let Ok(Some(engine)) = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            fetch_npm_node_engine(&fetcher, &package, version),
        )
        .await
        {
            let req = engine.trim();
            if !req.is_empty() && !requirements.iter().any(|existing| existing == req) {
                requirements.push(req.to_string());
            }
        }
    }
    requirements
}

pub(super) fn node_runtime_satisfies_requirements(
    detected_version: Option<&str>,
    requirements: &[String],
) -> bool {
    let Some(version) = detected_version
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return false;
    };
    if requirements.is_empty() {
        return true;
    }
    requirements
        .iter()
        .all(|requirement| npm_range_allows(requirement, version))
}

pub(super) async fn resolve_node_runtime<F>(
    managed_artifacts_dir: &Path,
    node_requirements: &[String],
    on_progress: &mut F,
) -> anyhow::Result<ResolvedNodeRuntime>
where
    F: FnMut(u8, &str),
{
    let system = discover_system_node_runtime().await;
    let system_is_dimo_shim = system
        .as_ref()
        .is_some_and(|runtime| path_is_dimo_toolchain_shim(&runtime.node));
    if let Some(runtime) = system.as_ref() {
        let detected_version = probe_version(&runtime.node, &["--version"]).await;
        if node_runtime_satisfies_requirements(detected_version.as_deref(), node_requirements) {
            tracing::info!("Using system Node.js at {}", runtime.node.display());
            return Ok(ResolvedNodeRuntime {
                runtime: runtime.clone(),
                is_managed: false,
                exported_to_user_path: false,
            });
        }
        let version_label = detected_version.as_deref().unwrap_or("unknown");
        let req_label = if node_requirements.is_empty() {
            "a working Node.js runtime".to_string()
        } else {
            node_requirements.join(", ")
        };
        let message = format!(
            "System Node.js ({version_label}) at {} does not satisfy `{req_label}`; falling back to Dimo-managed Node.js {MANAGED_NODE_VERSION}",
            runtime.node.display()
        );
        tracing::info!("{message}");
        on_progress(14, &format!("[env] {message}"));
    } else {
        tracing::info!(
            "System Node.js is unavailable; falling back to Dimo-managed Node.js {MANAGED_NODE_VERSION}"
        );
        on_progress(
            14,
            &format!(
                "[env] System Node.js is unavailable; downloading Dimo-managed Node.js {MANAGED_NODE_VERSION}"
            ),
        );
    }
    let runtime = ensure_managed_node(managed_artifacts_dir).await?;
    let should_export = system.is_none() || system_is_dimo_shim;
    if should_export {
        export_bootstrapped_node(&runtime)?;
    }
    Ok(ResolvedNodeRuntime {
        runtime,
        is_managed: true,
        exported_to_user_path: should_export,
    })
}

pub(super) fn export_bootstrapped_node(runtime: &NodeRuntime) -> anyhow::Result<()> {
    let home =
        dirs::home_dir().ok_or_else(|| anyhow::anyhow!("could not resolve the home directory"))?;
    let published =
        export_managed_node_to_user_environment(&home, &runtime.bin_dir, host_shell_family())
            .map_err(|error| {
                anyhow::anyhow!("failed to export Node.js and npm to the user environment: {error}")
            })?;
    if published.is_empty() {
        anyhow::bail!("managed Node.js did not contain node or npm executables to export");
    }
    for command in published {
        tracing::info!(
            "Exported {} to {}",
            command.command_name,
            command.shim_path.display()
        );
    }
    Ok(())
}

pub(super) fn export_bootstrapped_bun(bin_dir: &Path) -> anyhow::Result<()> {
    let home =
        dirs::home_dir().ok_or_else(|| anyhow::anyhow!("could not resolve the home directory"))?;
    let published = export_managed_bun_to_user_environment(&home, bin_dir, host_shell_family())
        .map_err(|error| {
            anyhow::anyhow!("failed to export Bun to the user environment: {error}")
        })?;
    if published.is_empty() {
        anyhow::bail!("managed Bun did not contain a bun executable to export");
    }
    for command in published {
        tracing::info!(
            "Exported {} to {}",
            command.command_name,
            command.shim_path.display()
        );
    }
    Ok(())
}

pub(super) fn host_shell_family() -> ShellFamily {
    #[cfg(windows)]
    {
        ShellFamily::Windows
    }
    #[cfg(not(windows))]
    {
        ShellFamily::from_shell_path(std::env::var_os("SHELL").as_deref().map(Path::new))
    }
}

pub(super) async fn resolve_uv_runtime(managed_artifacts_dir: &Path) -> anyhow::Result<PathBuf> {
    if let Some(uv) = utils::shell::resolve_executable_path("uv").await {
        tracing::info!("Using system uv at {}", uv.display());
        return Ok(uv);
    }
    tracing::info!(
        "System uv is unavailable; falling back to Dimo-managed uv {MANAGED_UV_VERSION}"
    );
    ensure_managed_uv(managed_artifacts_dir).await
}

pub(super) async fn resolve_bun_runtime(
    managed_artifacts_dir: &Path,
    node: Option<&NodeRuntime>,
    user_env: &UserEnvironmentLayout,
) -> anyhow::Result<PathBuf> {
    if let Some(bun) = utils::shell::resolve_executable_path("bun").await
        && let Some(version) = probe_version(&bun, &["--version"]).await
        && version_at_least(&version, ">=1.3.14")
    {
        tracing::info!("Using system Bun {version} at {}", bun.display());
        #[cfg(windows)]
        sync_windows_npm_bun_binary(&bun, user_env).await;
        return Ok(bun);
    }
    tracing::info!(
        "System Bun (>=1.3.14) is unavailable; falling back to Dimo-managed Bun {MANAGED_BUN_VERSION}"
    );
    let bun = match ensure_managed_bun(managed_artifacts_dir).await {
        Ok(path) => path,
        Err(download_error) => {
            tracing::warn!(
                "Managed Bun archive download failed ({download_error}); trying npm fallback..."
            );
            install_bun_via_npm_fallback(node, user_env)
                .await
                .map_err(|npm_error| {
                    anyhow::anyhow!(
                        "failed to bootstrap Bun {MANAGED_BUN_VERSION} via GitHub release ({download_error}) or npm fallback ({npm_error})"
                    )
                })?
        }
    };
    if let Some(bin_dir) = bun.parent() {
        export_bootstrapped_bun(bin_dir)?;
    }
    #[cfg(windows)]
    sync_windows_npm_bun_binary(&bun, user_env).await;
    Ok(bun)
}

#[cfg(windows)]
pub(super) async fn sync_windows_npm_bun_binary(bun: &Path, user_env: &UserEnvironmentLayout) {
    let is_exe = bun
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    if is_exe && bun.is_file() && user_env.npm_bin.is_dir() {
        let npm_bun = user_env.npm_bin.join("bun.exe");
        if !npm_bun.is_file() {
            let _ = tokio::fs::copy(bun, &npm_bun).await;
        }
    }
}

pub(super) async fn install_bun_via_npm_fallback(
    node: Option<&NodeRuntime>,
    user_env: &UserEnvironmentLayout,
) -> anyhow::Result<PathBuf> {
    let npm = node
        .map(|runtime| runtime.npm.clone())
        .or(
            utils::shell::resolve_executable_path(if cfg!(windows) { "npm.cmd" } else { "npm" })
                .await,
        )
        .ok_or_else(|| anyhow::anyhow!("npm is unavailable for Bun fallback install"))?;
    let spec = format!("bun@{MANAGED_BUN_VERSION}");
    let mut noop_progress = |_: u8, _: &str| {};
    let mut errors = Vec::new();
    let mut installed = false;
    for registry in utils::mirror::npm_registry_candidates() {
        let mut command =
            utils::process::new_hidden_tokio_command(&npm, std::iter::empty::<&str>());
        if std::env::var_os("NODE_USE_ENV_PROXY").is_none() {
            command.env("NODE_USE_ENV_PROXY", "1");
        }
        if let Some(runtime) = node {
            prepend_command_path(&mut command, &runtime.bin_dir);
            command.env("npm_config_prefix", &user_env.npm_prefix);
        }
        command.args(npm_global_install_args_with_registry(
            &user_env.npm_prefix,
            &spec,
            registry,
        ));
        match run_command_with_progress("npm install -g bun", command, 36, &mut noop_progress).await
        {
            Ok(()) => {
                installed = true;
                break;
            }
            Err(error) => {
                errors.push(format!("{registry}: {error}"));
            }
        }
    }
    if !installed {
        anyhow::bail!("{}", errors.join("; "));
    }
    #[cfg(windows)]
    {
        for candidate in [
            user_env
                .npm_prefix
                .join("node_modules")
                .join("bun")
                .join("bin")
                .join("bun.exe"),
            user_env.npm_bin.join("bun.exe"),
        ] {
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    let shim = resolve_npm_shim(&user_env.npm_bin, "bun").ok_or_else(|| {
        anyhow::anyhow!(
            "npm install of {spec} did not produce `bun` under {}",
            user_env.npm_bin.display()
        )
    })?;
    Ok(utils::process::prefer_direct_spawn_executable(
        tokio::fs::canonicalize(shim).await?,
    ))
}

pub(super) fn html_response_content_type(response: &reqwest::Response) -> Option<String> {
    let raw = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)?
        .to_str()
        .ok()?;
    let media_type = raw.split(';').next()?.trim().to_ascii_lowercase();
    matches!(media_type.as_str(), "text/html" | "application/xhtml+xml")
        .then(|| raw.trim().to_string())
}

#[derive(Debug, Clone, Copy)]
pub(super) struct DownloadArchiveConfig {
    pub(super) headers_timeout: std::time::Duration,
    pub(super) chunk_timeout: std::time::Duration,
    pub(super) max_total_timeout: std::time::Duration,
    pub(super) max_zero_progress_retries: usize,
    pub(super) max_total_attempts: usize,
    pub(super) retry_backoff_base: std::time::Duration,
    pub(super) resume_delay: std::time::Duration,
}

impl Default for DownloadArchiveConfig {
    fn default() -> Self {
        Self {
            headers_timeout: std::time::Duration::from_secs(30),
            chunk_timeout: std::time::Duration::from_secs(30),
            max_total_timeout: std::time::Duration::from_secs(30 * 60),
            max_zero_progress_retries: 4,
            max_total_attempts: 20,
            retry_backoff_base: std::time::Duration::from_secs(1),
            resume_delay: std::time::Duration::from_millis(500),
        }
    }
}

pub(super) fn parse_content_range(header: &str) -> Option<(u64, u64, Option<u64>)> {
    let trimmed = header.trim();
    let rest = trimmed
        .strip_prefix("bytes")
        .or_else(|| trimmed.strip_prefix("BYTES"))
        .or_else(|| {
            trimmed
                .get(..5)
                .filter(|prefix| prefix.eq_ignore_ascii_case("bytes"))
                .and_then(|_| trimmed.get(5..))
        })?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let (range_part, total_part) = rest.trim().split_once('/')?;
    let (start_str, end_str) = range_part.trim().split_once('-')?;
    let start = start_str.trim().parse::<u64>().ok()?;
    let end = end_str.trim().parse::<u64>().ok()?;
    if start > end {
        return None;
    }
    let total_trimmed = total_part.trim();
    let total = if total_trimmed == "*" {
        None
    } else {
        let total_val = total_trimmed.parse::<u64>().ok()?;
        if end >= total_val {
            return None;
        }
        Some(total_val)
    };
    Some((start, end, total))
}

fn extract_if_range_validator(headers: &reqwest::header::HeaderMap) -> Option<String> {
    // RFC 9110 §13.1.5: If-Range requires a strong ETag (not W/) or Last-Modified date.
    if let Some(etag) = headers
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.starts_with("W/") && !value.starts_with("w/"))
    {
        return Some(etag.to_string());
    }
    headers
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn format_bytes_total_suffix(expected_total: Option<u64>) -> String {
    expected_total
        .map(|total| format!(" of {total}"))
        .unwrap_or_default()
}

fn is_retryable_http_status(status: reqwest::StatusCode) -> bool {
    status.is_server_error()
        || status == reqwest::StatusCode::REQUEST_TIMEOUT
        || status == reqwest::StatusCode::TOO_MANY_REQUESTS
}

pub(super) async fn download_archive_with_config<P>(
    url: &str,
    limit: usize,
    config: DownloadArchiveConfig,
    mut on_progress: P,
) -> anyhow::Result<Vec<u8>>
where
    P: FnMut(u64, Option<u64>),
{
    let client = crate::http_client::shared_download_http_client();
    let started = std::time::Instant::now();
    let mut buffer: Vec<u8> = Vec::new();
    let mut expected_total: Option<u64> = None;
    let mut validator: Option<String> = None;
    let mut supports_range = true;
    let mut high_water_mark: usize = 0;
    let mut zero_progress_failures: usize = 0;
    let mut total_attempts: usize = 0;

    loop {
        let elapsed = started.elapsed();
        if elapsed >= config.max_total_timeout {
            anyhow::bail!(
                "download timed out after {}s (downloaded {} bytes{})",
                elapsed.as_secs(),
                buffer.len(),
                format_bytes_total_suffix(expected_total)
            );
        }
        total_attempts += 1;

        let resume_offset = if supports_range && !buffer.is_empty() {
            buffer.len() as u64
        } else {
            0
        };
        let mut request = client.get(url);
        if resume_offset > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={resume_offset}-"));
            if let Some(if_range) = validator.as_deref() {
                request = request.header(reqwest::header::IF_RANGE, if_range);
            }
        }

        let headers_budget = config
            .headers_timeout
            .min(config.max_total_timeout.saturating_sub(started.elapsed()));
        let error_message: String = match tokio::time::timeout(headers_budget, request.send()).await
        {
            Err(_) => format!(
                "timed out waiting for response headers after {}s",
                headers_budget.as_secs()
            ),
            Ok(Err(error)) => format!("{:#}", anyhow::Error::new(error)),
            Ok(Ok(response)) => {
                let status = response.status();
                if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && resume_offset > 0 {
                    crate::http_client::drain_response_body(response).await;
                    if expected_total == Some(resume_offset) {
                        return Ok(buffer);
                    }
                    buffer.clear();
                    expected_total = None;
                    validator = None;
                    supports_range = false;
                    format!(
                        "server rejected byte range resume at offset {resume_offset} (HTTP 416)"
                    )
                } else if !status.is_success() {
                    crate::http_client::drain_response_body(response).await;
                    let message = format!("HTTP status error ({status})");
                    if !is_retryable_http_status(status) {
                        anyhow::bail!("{message}");
                    }
                    message
                } else if let Some(content_type) = html_response_content_type(&response) {
                    crate::http_client::drain_response_body(response).await;
                    anyhow::bail!("unexpected HTML response (Content-Type: {content_type})");
                } else {
                    let ready_response: Result<reqwest::Response, String> = if resume_offset > 0
                        && status == reqwest::StatusCode::PARTIAL_CONTENT
                    {
                        let parsed = response
                            .headers()
                            .get(reqwest::header::CONTENT_RANGE)
                            .and_then(|value| value.to_str().ok())
                            .and_then(parse_content_range);
                        match parsed {
                            Some((start, _end, range_total)) if start == resume_offset => {
                                if let Some(total) = range_total {
                                    if total > limit as u64 {
                                        crate::http_client::drain_response_body(response).await;
                                        anyhow::bail!(
                                            "download exceeds the {limit} byte size limit"
                                        );
                                    }
                                    if let Some(prev_total) = expected_total
                                        && prev_total != total
                                    {
                                        crate::http_client::drain_response_body(response).await;
                                        buffer.clear();
                                        expected_total = None;
                                        validator = None;
                                        Err(format!(
                                            "remote artifact size changed during resume ({prev_total} -> {total} bytes)"
                                        ))
                                    } else {
                                        expected_total = Some(total);
                                        if response.content_length().is_some_and(|len| {
                                            resume_offset.saturating_add(len) > limit as u64
                                        }) {
                                            crate::http_client::drain_response_body(response).await;
                                            anyhow::bail!(
                                                "download exceeds the {limit} byte size limit"
                                            );
                                        }
                                        Ok(response)
                                    }
                                } else if response.content_length().is_some_and(|len| {
                                    resume_offset.saturating_add(len) > limit as u64
                                }) {
                                    crate::http_client::drain_response_body(response).await;
                                    anyhow::bail!("download exceeds the {limit} byte size limit");
                                } else {
                                    Ok(response)
                                }
                            }
                            _ => {
                                crate::http_client::drain_response_body(response).await;
                                buffer.clear();
                                expected_total = None;
                                validator = None;
                                supports_range = false;
                                Err(format!(
                                    "server returned invalid Content-Range for resume offset {resume_offset}"
                                ))
                            }
                        }
                    } else {
                        if resume_offset > 0 {
                            buffer.clear();
                        }
                        if response
                            .headers()
                            .get(reqwest::header::ACCEPT_RANGES)
                            .and_then(|value| value.to_str().ok())
                            .is_some_and(|value| value.trim().eq_ignore_ascii_case("none"))
                        {
                            supports_range = false;
                        }
                        expected_total = response.content_length();
                        if expected_total.is_some_and(|length| length > limit as u64) {
                            crate::http_client::drain_response_body(response).await;
                            anyhow::bail!("download exceeds the {limit} byte size limit");
                        }
                        validator = extract_if_range_validator(response.headers());
                        if let Some(total) = expected_total {
                            let target = usize::try_from(total)
                                .unwrap_or(limit)
                                .min(limit)
                                .min(16 * 1024 * 1024);
                            if target > buffer.len() {
                                buffer.reserve(target - buffer.len());
                            }
                        }
                        Ok(response)
                    };

                    match ready_response {
                        Err(message) => message,
                        Ok(mut response) => loop {
                            let remaining =
                                config.max_total_timeout.saturating_sub(started.elapsed());
                            if remaining.is_zero() {
                                break format!(
                                    "download timed out after {}s (downloaded {} bytes{})",
                                    started.elapsed().as_secs(),
                                    buffer.len(),
                                    format_bytes_total_suffix(expected_total)
                                );
                            }
                            let step_timeout = config.chunk_timeout.min(remaining);
                            match tokio::time::timeout(step_timeout, response.chunk()).await {
                                Ok(Ok(Some(chunk))) => {
                                    if buffer.len().saturating_add(chunk.len()) > limit {
                                        anyhow::bail!(
                                            "download exceeds the {limit} byte size limit"
                                        );
                                    }
                                    buffer.extend_from_slice(&chunk);
                                    on_progress(buffer.len() as u64, expected_total);
                                }
                                Ok(Ok(None)) => {
                                    if let Some(total) = expected_total
                                        && (buffer.len() as u64) < total
                                    {
                                        break format!(
                                            "incomplete response body: received {} of {total} bytes",
                                            buffer.len()
                                        );
                                    }
                                    return Ok(buffer);
                                }
                                Ok(Err(error)) => {
                                    break format!(
                                        "error reading response body after {} bytes{}: {:#}",
                                        buffer.len(),
                                        format_bytes_total_suffix(expected_total),
                                        anyhow::Error::new(error)
                                    );
                                }
                                Err(_) => {
                                    break format!(
                                        "timed out waiting for response data after {}s (downloaded {} bytes{})",
                                        step_timeout.as_secs(),
                                        buffer.len(),
                                        format_bytes_total_suffix(expected_total)
                                    );
                                }
                            }
                        },
                    }
                }
            }
        };

        let made_progress = buffer.len() > high_water_mark;
        if made_progress {
            high_water_mark = buffer.len();
            zero_progress_failures = 0;
        } else {
            zero_progress_failures += 1;
        }

        if zero_progress_failures > config.max_zero_progress_retries
            || total_attempts >= config.max_total_attempts
            || started.elapsed() >= config.max_total_timeout
        {
            anyhow::bail!("{error_message}");
        }

        let backoff = if made_progress {
            config.resume_delay
        } else {
            let shift = u32::try_from(zero_progress_failures.saturating_sub(1))
                .unwrap_or(3)
                .min(3);
            config
                .retry_backoff_base
                .saturating_mul(1u32 << shift)
                .min(std::time::Duration::from_secs(8))
        };
        let remaining = config.max_total_timeout.saturating_sub(started.elapsed());
        let sleep_for = backoff.min(remaining);
        tracing::warn!(
            url,
            attempt = total_attempts,
            downloaded_bytes = buffer.len(),
            expected_total,
            resume_supported = supports_range,
            retry_in_ms = sleep_for.as_millis() as u64,
            error = %error_message,
            "archive download interrupted; retrying"
        );
        if !sleep_for.is_zero() {
            tokio::time::sleep(sleep_for).await;
        }
    }
}

#[cfg(test)]
pub(super) async fn download_archive(url: &str, limit: usize) -> anyhow::Result<Vec<u8>> {
    download_archive_with_config(url, limit, DownloadArchiveConfig::default(), |_, _| {}).await
}

pub(super) async fn download_archive_from_verified_with_progress<F, P>(
    urls: &[String],
    limit: usize,
    mut validate: F,
    mut on_progress: P,
) -> anyhow::Result<(String, Vec<u8>)>
where
    F: FnMut(&str, &[u8]) -> anyhow::Result<()>,
    P: FnMut(u64, Option<u64>),
{
    let mut errors = Vec::new();
    for url in urls {
        tracing::info!("GET {url}");
        match download_archive_with_config(
            url,
            limit,
            DownloadArchiveConfig::default(),
            &mut on_progress,
        )
        .await
        {
            Ok(bytes) => match validate(url, &bytes) {
                Ok(()) => return Ok((url.clone(), bytes)),
                Err(error) => {
                    tracing::warn!("download verification failed: {url}: {error:#}");
                    errors.push(format!("{url}: {error:#}"));
                }
            },
            Err(error) => {
                tracing::warn!("download failed: {url}: {error:#}");
                errors.push(format!("{url}: {error:#}"));
            }
        }
    }
    anyhow::bail!("{}", errors.join("; "))
}

pub(super) async fn download_archive_from_verified<F>(
    urls: &[String],
    limit: usize,
    validate: F,
) -> anyhow::Result<(String, Vec<u8>)>
where
    F: FnMut(&str, &[u8]) -> anyhow::Result<()>,
{
    download_archive_from_verified_with_progress(urls, limit, validate, |_, _| {}).await
}

pub(super) async fn download_archive_from(urls: &[String], limit: usize) -> anyhow::Result<(String, Vec<u8>)> {
    download_archive_from_verified(urls, limit, |_, _| Ok(())).await
}

pub(super) async fn ensure_managed_node(managed_artifacts_dir: &Path) -> anyhow::Result<NodeRuntime> {
    let platform = current_platform();
    let artifact = managed_node_artifact(&platform)
        .ok_or_else(|| anyhow::anyhow!("Node.js is not supported on {platform}"))?;
    let runtime = managed_node_runtime(managed_artifacts_dir)
        .ok_or_else(|| anyhow::anyhow!("could not resolve managed Node.js paths"))?;
    if tokio::fs::metadata(&runtime.node).await.is_ok()
        && tokio::fs::metadata(&runtime.npm).await.is_ok()
    {
        tracing::info!(
            "Using managed Node.js {MANAGED_NODE_VERSION}: {}",
            runtime.node.display()
        );
        return Ok(runtime);
    }

    let base = managed_artifacts_dir
        .join("agent-tools")
        .join("node")
        .join(MANAGED_NODE_VERSION);
    tokio::fs::create_dir_all(&base).await?;
    let staging = base.join(format!(".staging-{}", Uuid::new_v4()));
    tokio::fs::create_dir_all(&staging).await?;
    let urls = managed_node_download_urls(&artifact);
    tracing::info!("Downloading managed Node.js {MANAGED_NODE_VERSION} ({platform})");
    let result = async {
        let (url, bytes) =
            download_archive_from_verified(&urls, MAX_MANAGED_TOOL_BYTES, |_, bytes| {
                let actual = format!("{:x}", Sha256::digest(bytes));
                if !actual.eq_ignore_ascii_case(artifact.sha256) {
                    anyhow::bail!(
                        "Node.js archive SHA-256 mismatch: expected {}, found {actual}",
                        artifact.sha256
                    );
                }
                Ok(())
            })
            .await?;
        extract_archive(&bytes, &url, &staging)?;
        let staged_root = staging.join(format!("node-v{MANAGED_NODE_VERSION}-{}", artifact.target));
        let staged_bin = if cfg!(windows) {
            staged_root.clone()
        } else {
            staged_root.join("bin")
        };
        for expected in [
            staged_bin.join(if cfg!(windows) { "node.exe" } else { "node" }),
            staged_bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
        ] {
            if !expected.is_file() {
                anyhow::bail!(
                    "Node.js archive did not contain expected executable {}",
                    expected.display()
                );
            }
        }
        let final_root = base.join(&platform);
        if tokio::fs::metadata(&final_root).await.is_ok() {
            let aside = base.join(format!(".invalid-{}", Uuid::new_v4()));
            tokio::fs::rename(&final_root, &aside).await?;
            if let Err(error) = tokio::fs::rename(&staging, &final_root).await {
                let _ = tokio::fs::rename(&aside, &final_root).await;
                return Err(error.into());
            }
            let _ = tokio::fs::remove_dir_all(aside).await;
        } else {
            tokio::fs::rename(&staging, &final_root).await?;
        }
        let runtime = managed_node_runtime(managed_artifacts_dir)
            .ok_or_else(|| anyhow::anyhow!("could not resolve managed Node.js after install"))?;
        if tokio::fs::metadata(&runtime.node).await.is_err()
            || tokio::fs::metadata(&runtime.npm).await.is_err()
        {
            anyhow::bail!("installed managed Node.js is missing node or npm");
        }
        tracing::info!("Managed Node.js {MANAGED_NODE_VERSION} installed");
        Ok(runtime)
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_dir_all(&staging).await;
    }
    result
}

