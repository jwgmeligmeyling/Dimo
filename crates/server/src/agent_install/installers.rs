use super::*;

pub(super) async fn ensure_managed_uv(managed_artifacts_dir: &Path) -> anyhow::Result<PathBuf> {
    let platform = current_platform();
    let artifact = managed_uv_artifact(&platform)
        .ok_or_else(|| anyhow::anyhow!("uv is not supported on {platform}"))?;
    let final_executable = managed_uv_executable(managed_artifacts_dir)
        .ok_or_else(|| anyhow::anyhow!("could not resolve managed uv path"))?;
    if tokio::fs::metadata(&final_executable).await.is_ok() {
        tracing::info!(
            "Using managed uv {MANAGED_UV_VERSION}: {}",
            final_executable.display()
        );
        return Ok(final_executable);
    }

    let base = managed_artifacts_dir.join("agent-tools").join("uv");
    tokio::fs::create_dir_all(&base).await?;
    let staging = base.join(format!(".staging-{}", Uuid::new_v4()));
    tokio::fs::create_dir_all(&staging).await?;
    let urls = managed_uv_download_urls(&artifact);
    tracing::info!("Downloading managed uv {MANAGED_UV_VERSION} ({platform})");
    let result = async {
        let (url, bytes) =
            download_archive_from_verified(&urls, MAX_MANAGED_TOOL_BYTES, |_, bytes| {
                let actual = format!("{:x}", Sha256::digest(bytes));
                if !actual.eq_ignore_ascii_case(artifact.sha256) {
                    anyhow::bail!(
                        "uv archive SHA-256 mismatch: expected {}, found {actual}",
                        artifact.sha256
                    );
                }
                Ok(())
            })
            .await?;
        extract_archive(&bytes, &url, &staging)?;
        let staged = staging
            .join(format!("uv-{}", artifact.target))
            .join(if cfg!(windows) { "uv.exe" } else { "uv" });
        let staged = if staged.is_file() {
            staged
        } else {
            find_staged_executable(&staging, if cfg!(windows) { "uv.exe" } else { "uv" })?
        };
        let version_root = base.join(MANAGED_UV_VERSION).join(&platform);
        tokio::fs::create_dir_all(&version_root).await?;
        let dest_dir = version_root.join(format!("uv-{}", artifact.target));
        tokio::fs::create_dir_all(&dest_dir).await?;
        let dest = dest_dir.join(if cfg!(windows) { "uv.exe" } else { "uv" });
        tokio::fs::copy(&staged, &dest).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = tokio::fs::metadata(&dest).await?.permissions();
            permissions.set_mode(0o755);
            tokio::fs::set_permissions(&dest, permissions).await?;
        }
        let _ = tokio::fs::remove_dir_all(&staging).await;
        tracing::info!("Managed uv {MANAGED_UV_VERSION} installed");
        Ok(dest)
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_dir_all(&staging).await;
    }
    result
}

pub(super) async fn ensure_managed_bun(managed_artifacts_dir: &Path) -> anyhow::Result<PathBuf> {
    let platform = current_platform();
    let artifact = managed_bun_artifact(&platform)
        .ok_or_else(|| anyhow::anyhow!("Bun is not supported on {platform}"))?;
    let final_executable = managed_bun_executable(managed_artifacts_dir)
        .ok_or_else(|| anyhow::anyhow!("could not resolve managed Bun path"))?;
    if tokio::fs::metadata(&final_executable).await.is_ok() {
        tracing::info!(
            "Using managed Bun {MANAGED_BUN_VERSION}: {}",
            final_executable.display()
        );
        return Ok(final_executable);
    }

    let base = managed_artifacts_dir.join("agent-tools").join("bun");
    tokio::fs::create_dir_all(&base).await?;
    let staging = base.join(format!(".staging-{}", Uuid::new_v4()));
    tokio::fs::create_dir_all(&staging).await?;
    let urls = managed_bun_download_urls(&artifact);
    tracing::info!("Downloading managed Bun {MANAGED_BUN_VERSION} ({platform})");
    let result = async {
        let (url, bytes) =
            download_archive_from_verified(&urls, MAX_MANAGED_TOOL_BYTES, |_, bytes| {
                let actual = format!("{:x}", Sha256::digest(bytes));
                if !actual.eq_ignore_ascii_case(artifact.sha256) {
                    anyhow::bail!(
                        "Bun archive SHA-256 mismatch: expected {}, found {actual}",
                        artifact.sha256
                    );
                }
                Ok(())
            })
            .await?;
        extract_archive(&bytes, &url, &staging)?;
        let exe_name = if cfg!(windows) { "bun.exe" } else { "bun" };
        let staged = staging
            .join(format!("bun-{}", artifact.target))
            .join(exe_name);
        let staged = if staged.is_file() {
            staged
        } else {
            find_staged_executable(&staging, exe_name)?
        };
        let version_root = base.join(MANAGED_BUN_VERSION).join(&platform);
        tokio::fs::create_dir_all(&version_root).await?;
        let dest_dir = version_root.join(format!("bun-{}", artifact.target));
        tokio::fs::create_dir_all(&dest_dir).await?;
        let dest = dest_dir.join(exe_name);
        tokio::fs::copy(&staged, &dest).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = tokio::fs::metadata(&dest).await?.permissions();
            permissions.set_mode(0o755);
            tokio::fs::set_permissions(&dest, permissions).await?;
        }
        let _ = tokio::fs::remove_dir_all(&staging).await;
        tracing::info!("Managed Bun {MANAGED_BUN_VERSION} installed");
        Ok(dest)
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_dir_all(&staging).await;
    }
    result
}

const NPM_LOCK_RETRY_BACKOFFS_MS: &[u64] = &[500, 1500];

pub(super) fn build_npm_global_install_command(
    npm: &Path,
    component: &PlannedInstallComponent,
    user_env: &UserEnvironmentLayout,
    node: Option<&NodeRuntime>,
    registry: &str,
) -> tokio::process::Command {
    let mut command = utils::process::new_hidden_tokio_command(npm, std::iter::empty::<&str>());
    if std::env::var_os("NODE_USE_ENV_PROXY").is_none() {
        command.env("NODE_USE_ENV_PROXY", "1");
    }
    if std::env::var_os("HERMES_NPM_AUTO_SETUP").is_none() {
        command.env("HERMES_NPM_AUTO_SETUP", "0");
    }
    command.env("npm_config_prefix", &user_env.npm_prefix);
    if let Some(runtime) = node {
        prepend_command_path(&mut command, &runtime.bin_dir);
    }
    command.args(npm_global_install_args_with_registry(
        &user_env.npm_prefix,
        &component.resolved_source,
        registry,
    ));
    command
}

pub(super) async fn run_npm_global_install<F>(
    npm: &Path,
    component: &PlannedInstallComponent,
    user_env: &UserEnvironmentLayout,
    node: Option<&NodeRuntime>,
    on_progress: &mut F,
) -> anyhow::Result<()>
where
    F: FnMut(u8, &str),
{
    let cmd_line = format!(
        "$ npm install -g --force --prefix {} {}",
        user_env.npm_prefix.display(),
        component.resolved_source
    );
    tracing::info!("{cmd_line}");
    on_progress(55, &cmd_line);
    let mut errors = Vec::new();
    for registry in utils::mirror::npm_registry_candidates() {
        let command = build_npm_global_install_command(npm, component, user_env, node, registry);
        match run_command_with_progress("npm install -g", command, 68, on_progress).await {
            Ok(()) => return Ok(()),
            Err(error) => {
                let message = error.to_string();
                if npm_install_permission_denied(&message)
                    || npm_install_resource_busy(&message)
                    || npm_install_unsupported_node_engine(&message)
                {
                    return Err(error);
                }
                errors.push(format!("{registry}: {error}"));
            }
        }
    }
    anyhow::bail!("{}", errors.join("; "))
}

pub(super) fn cleanup_stale_npm_staging_dirs(npm_global_root: &Path, package: &str) -> usize {
    let mut parts = package.split('/');
    let (parent_dir, unscoped_name) = match (parts.next(), parts.next()) {
        (Some(scope), Some(name)) if scope.starts_with('@') && !name.is_empty() => {
            (npm_global_root.join("node_modules").join(scope), name)
        }
        (Some(name), None) if !name.is_empty() => (npm_global_root.join("node_modules"), name),
        _ => return 0,
    };
    let staging_prefix = format!(".{unscoped_name}-");
    let Ok(entries) = std::fs::read_dir(&parent_dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with(&staging_prefix) {
            continue;
        }
        let path = entry.path();
        let ok = if path.is_dir() {
            std::fs::remove_dir_all(&path).is_ok()
        } else {
            std::fs::remove_file(&path).is_ok()
        };
        if ok {
            removed += 1;
        }
    }
    removed
}

fn dimo_managed_npm_prefix() -> PathBuf {
    utils::assets::host_data_dir()
        .join("agent-tools")
        .join("npm-prefix")
}

fn npm_install_is_lock_or_permission_error(message: &str) -> bool {
    npm_install_permission_denied(message) || npm_install_resource_busy(message)
}

fn format_npm_lock_error(error: &anyhow::Error, prefix: &Path) -> anyhow::Error {
    anyhow::anyhow!(utils::ui_text!(
        "{error}\n\nFiles in `{}` are locked or access was denied (EPERM/EBUSY). Retrying after removing leftover temporary directories did not help. Close the relevant agents and terminals, or check whether antivirus / Windows Defender real-time scanning is holding the files, then retry.",
        "{error}\n\n目录 `{}` 存在文件锁定或权限拒绝（EPERM/EBUSY），已清理残留临时目录并重试仍失败。请关闭正在运行的相关 Agent、终端，或检查杀毒软件 / Windows Defender 实时扫描占用后重试。",
        prefix.display()
    ))
}

pub(super) async fn install_npm<F>(
    component: &PlannedInstallComponent,
    user_env: &mut UserEnvironmentLayout,
    node: Option<&NodeRuntime>,
    on_progress: &mut F,
) -> anyhow::Result<PathBuf>
where
    F: FnMut(u8, &str),
{
    let npm = node
        .map(|runtime| runtime.npm.clone())
        .or(utils::shell::resolve_executable_path("npm").await)
        .ok_or_else(|| anyhow::anyhow!("npm was not found; install Node.js and npm first"))?;
    let package = npm_spec_name(&component.resolved_source);
    if let Err(mut last_error) =
        run_npm_global_install(&npm, component, user_env, node, on_progress).await
    {
        let mut message = last_error.to_string();
        if !npm_install_is_lock_or_permission_error(&message) {
            return Err(last_error);
        }

        let mut installed = false;
        let fallback = user_env.user_npm_prefix();
        if fallback != user_env.npm_prefix {
            let reason = if npm_install_resource_busy(&message) {
                "target directory is busy/locked (EBUSY)"
            } else {
                "permission denied (EPERM/EACCES)"
            };
            tracing::info!("{reason}, retrying with user prefix...");
            on_progress(
                60,
                &format!(
                    "[npm] {reason} on global prefix, retrying with {}",
                    fallback.display()
                ),
            );
            *user_env = user_env.clone().with_npm_prefix(fallback);
            prepare_user_environment(user_env).await?;
            match run_npm_global_install(&npm, component, user_env, node, on_progress).await {
                Ok(()) => installed = true,
                Err(error) => {
                    message = error.to_string();
                    last_error = error;
                    if !npm_install_is_lock_or_permission_error(&message) {
                        return Err(last_error);
                    }
                }
            }
        }

        if !installed {
            for (index, delay_ms) in NPM_LOCK_RETRY_BACKOFFS_MS.iter().copied().enumerate() {
                let attempt = index + 1;
                let removed = cleanup_stale_npm_staging_dirs(&user_env.npm_global_root(), &package);
                tracing::info!(
                    attempt,
                    delay_ms,
                    removed_staging_dirs = removed,
                    prefix = %user_env.npm_prefix.display(),
                    "npm install hit EPERM/EBUSY, retrying after backoff"
                );
                on_progress(
                    61 + attempt as u8,
                    &format!(
                        "[npm] file lock or permission error on {}, retrying ({attempt}/{})...",
                        user_env.npm_prefix.display(),
                        NPM_LOCK_RETRY_BACKOFFS_MS.len()
                    ),
                );
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                match run_npm_global_install(&npm, component, user_env, node, on_progress).await {
                    Ok(()) => {
                        installed = true;
                        break;
                    }
                    Err(error) => {
                        message = error.to_string();
                        last_error = error;
                        if !npm_install_is_lock_or_permission_error(&message) {
                            return Err(last_error);
                        }
                    }
                }
            }
        }

        if !installed {
            let managed_prefix = dimo_managed_npm_prefix();
            if managed_prefix != user_env.npm_prefix {
                tracing::info!(
                    managed_prefix = %managed_prefix.display(),
                    "retrying npm install with Dimo-managed npm prefix after repeated EPERM/EBUSY"
                );
                on_progress(
                    65,
                    &format!(
                        "[npm] retrying with Dimo-managed prefix {}",
                        managed_prefix.display()
                    ),
                );
                let managed_env = user_env.clone().with_npm_prefix(managed_prefix);
                if prepare_user_environment(&managed_env).await.is_ok() {
                    cleanup_stale_npm_staging_dirs(&managed_env.npm_global_root(), &package);
                    match run_npm_global_install(&npm, component, &managed_env, node, on_progress)
                        .await
                    {
                        Ok(()) => {
                            *user_env = managed_env;
                            installed = true;
                        }
                        Err(error) => {
                            let managed_msg = error.to_string();
                            if !npm_install_is_lock_or_permission_error(&managed_msg) {
                                return Err(error);
                            }
                            last_error = error;
                        }
                    }
                }
            }
        }

        if !installed {
            return Err(format_npm_lock_error(&last_error, &user_env.npm_prefix));
        }
    }
    let resolved_bin = command_is_placeholder(&component.command)
        .then(|| resolve_npm_package_bin_name(&user_env.npm_prefix, &package));
    let name = if let Some(bin_name) = resolved_bin.as_deref() {
        bin_name
    } else {
        Path::new(&component.command)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&component.command)
    };
    let bin = resolve_npm_shim(&user_env.npm_bin, name).ok_or_else(|| {
        anyhow::anyhow!(
            "npm install did not produce `{}` under {}",
            name,
            user_env.npm_bin.display()
        )
    })?;
    Ok(utils::process::prefer_direct_spawn_executable(
        tokio::fs::canonicalize(bin).await?,
    ))
}

pub(super) fn resolve_npm_package_bin_name(npm_prefix: &Path, package: &str) -> String {
    let unscoped = package.rsplit('/').next().unwrap_or(package);
    let mut pkg_rel = PathBuf::from("node_modules");
    for segment in package.split('/') {
        if !segment.is_empty() {
            pkg_rel.push(segment);
        }
    }
    pkg_rel.push("package.json");
    let candidates = [
        npm_prefix.join(&pkg_rel),
        npm_prefix.join("lib").join(&pkg_rel),
    ];
    for package_json in candidates {
        let Ok(bytes) = std::fs::read(&package_json) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        match parsed.get("bin") {
            Some(serde_json::Value::String(_)) => {
                if let Some(name) = parsed
                    .get("name")
                    .and_then(|value| value.as_str())
                    .map(|value| value.rsplit('/').next().unwrap_or(value).trim())
                    .filter(|value| !value.is_empty())
                {
                    return name.to_string();
                }
                return unscoped.to_string();
            }
            Some(serde_json::Value::Object(map)) if !map.is_empty() => {
                if map.contains_key(unscoped) {
                    return unscoped.to_string();
                }
                if let Some(first) = map.keys().next() {
                    return first.clone();
                }
            }
            _ => {}
        }
    }
    unscoped.to_string()
}

pub(super) fn command_is_placeholder(command: &str) -> bool {
    command.is_empty() || command == "npm"
}

pub(super) async fn live_npm_global_prefix(node: Option<&NodeRuntime>) -> Option<PathBuf> {
    let npm = if let Some(runtime) = node {
        runtime.npm.clone()
    } else {
        utils::shell::resolve_executable_path(if cfg!(windows) { "npm.cmd" } else { "npm" }).await?
    };
    let mut command = utils::process::new_hidden_tokio_command(&npm, std::iter::empty::<&str>());
    if let Some(runtime) = node {
        prepend_command_path(&mut command, &runtime.bin_dir);
    }
    command.arg("prefix").arg("-g");
    let output = utils::process::run_command_output_with_timeout(
        &mut command,
        std::time::Duration::from_secs(3),
    )
    .await
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let decoded = utils::process::decode_process_output(&output.stdout);
    let prefix = decoded.lines().next()?.trim().to_string();
    if prefix.is_empty() {
        None
    } else {
        Some(PathBuf::from(prefix))
    }
}

const MAX_AGENT_BINARY_BYTES: usize = 768 * 1024 * 1024;

pub(super) async fn install_uv<F>(
    component: &PlannedInstallComponent,
    user_env: &UserEnvironmentLayout,
    uv: Option<&Path>,
    on_progress: &mut F,
) -> anyhow::Result<PathBuf>
where
    F: FnMut(u8, &str),
{
    let uv = uv
        .map(Path::to_path_buf)
        .or(utils::shell::resolve_executable_path("uv").await)
        .ok_or_else(|| anyhow::anyhow!("uv was not found; install uv first"))?;
    let cmd_line = format!(
        "$ uv tool install --force --no-config {}",
        component.resolved_source
    );
    tracing::info!("$ uv tool install {}", component.resolved_source);
    on_progress(55, &cmd_line);
    let mut errors = Vec::new();
    let mut installed = false;
    for (pypi_index, python_mirror) in utils::mirror::uv_install_mirror_candidates() {
        let mut command = utils::process::new_hidden_tokio_command(&uv, std::iter::empty::<&str>());
        command
            .arg("tool")
            .arg("install")
            .arg("--force")
            .arg("--no-config")
            .arg("--default-index")
            .arg(pypi_index);
        if component.resolved_source.starts_with("hermes-agent[") {
            command.arg("--python").arg("3.13");
        }
        command
            .arg(&component.resolved_source)
            .env("UV_TOOL_DIR", &user_env.uv_tool_dir)
            .env("UV_TOOL_BIN_DIR", &user_env.uv_tool_bin)
            .env("UV_PYTHON_INSTALL_DIR", &user_env.uv_python_dir)
            .env("UV_CACHE_DIR", &user_env.uv_cache_dir);
        if let Some(mirror) = python_mirror {
            command.env("UV_PYTHON_INSTALL_MIRROR", mirror);
        } else {
            command.env_remove("UV_PYTHON_INSTALL_MIRROR");
        }
        match run_command_with_progress("uv tool install", command, 68, on_progress).await {
            Ok(()) => {
                installed = true;
                break;
            }
            Err(error) => {
                errors.push(format!("{pypi_index}: {error}"));
            }
        }
    }
    if !installed {
        anyhow::bail!("{}", errors.join("; "));
    }
    let name = Path::new(&component.command)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(component.command.as_str());
    let bin = if cfg!(windows) {
        user_env.uv_tool_bin.join(format!("{name}.exe"))
    } else {
        user_env.uv_tool_bin.join(name)
    };
    if tokio::fs::metadata(&bin).await.is_err() {
        anyhow::bail!("uv tool install did not produce `{}`", bin.display());
    }
    Ok(utils::process::prefer_direct_spawn_executable(
        tokio::fs::canonicalize(bin).await?,
    ))
}

pub(super) async fn install_binary<F>(
    agent_id: &AgentId,
    component: &PlannedInstallComponent,
    user_env: &UserEnvironmentLayout,
    on_progress: &mut F,
) -> anyhow::Result<PathBuf>
where
    F: FnMut(u8, &str),
{
    if is_kiro_official_installer(agent_id, &component.resolved_source) {
        on_progress(55, &format!("GET {}", component.resolved_source));
        return install_kiro_from_official_installer(component, user_env).await;
    }
    if is_muse_official_installer(agent_id, &component.resolved_source) {
        on_progress(55, &format!("GET {}", component.resolved_source));
        return install_muse_from_official_installer(component, user_env).await;
    }
    tracing::info!(
        "Downloading {} ({})",
        component.component_id,
        component.version
    );
    let urls = utils::mirror::download_url_candidates(&component.resolved_source);
    on_progress(
        55,
        &format!(
            "GET {}",
            urls.first()
                .map(String::as_str)
                .unwrap_or(&component.resolved_source)
        ),
    );
    let mut last_progress_emit = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(2))
        .unwrap_or_else(std::time::Instant::now);
    let mut last_pct: u8 = 0;
    let (downloaded_url, bytes) = download_archive_from_verified_with_progress(
        &urls,
        MAX_AGENT_BINARY_BYTES,
        |_, bytes| {
            if let agents::ArtifactTrust::ExpectedSha256 { .. } = &component.trust {
                verify_artifact_bytes(&component.trust, bytes, None)
                    .map_err(|error| anyhow::anyhow!("{error}"))?;
            }
            Ok(())
        },
        |downloaded, total| {
            let pct = total
                .filter(|t| *t > 0)
                .map(|t| ((downloaded.saturating_mul(100)) / t).min(100) as u8)
                .unwrap_or(0);
            if last_progress_emit.elapsed() < std::time::Duration::from_secs(1)
                && pct < last_pct.saturating_add(5)
            {
                return;
            }
            last_progress_emit = std::time::Instant::now();
            last_pct = pct;
            let mb = downloaded as f64 / (1024.0 * 1024.0);
            if let Some(total_bytes) = total.filter(|t| *t > 0) {
                let total_mb = total_bytes as f64 / (1024.0 * 1024.0);
                let step_percent = 55 + ((downloaded.saturating_mul(9)) / total_bytes).min(9) as u8;
                on_progress(
                    step_percent,
                    &format!(
                        "[download] {} {mb:.1} / {total_mb:.1} MB ({pct}%)",
                        component.component_id
                    ),
                );
            } else {
                on_progress(
                    58,
                    &format!("[download] {} {mb:.1} MB", component.component_id),
                );
            }
        },
    )
    .await?;
    on_progress(
        65,
        &format!(
            "[download] {} ({} bytes)",
            component.component_id,
            bytes.len()
        ),
    );
    let staging = utils::path::unique_dimo_scratch_dir("agent")?;
    let extract_result = extract_archive(&bytes, &downloaded_url, &staging);
    let staged =
        match extract_result.and_then(|_| find_staged_executable(&staging, &component.command)) {
            Ok(path) => path,
            Err(error) => {
                let _ = tokio::fs::remove_dir_all(&staging).await;
                return Err(error);
            }
        };
    tokio::fs::create_dir_all(&user_env.user_bin).await?;
    let destination = user_bin_destination(&user_env.user_bin, &component.command, &staged);
    let siblings = BuiltInProfileCatalog::bundled()
        .profile(agent_id)
        .map(|profile| profile.binary_required_siblings_for_command(&component.command, cfg!(windows)))
        .unwrap_or(&[]);
    let install_result =
        install_staged_binary_and_siblings(&staged, &destination, &user_env.user_bin, siblings)
            .await;
    let _ = tokio::fs::remove_dir_all(&staging).await;
    install_result?;
    Ok(utils::process::prefer_direct_spawn_executable(
        tokio::fs::canonicalize(destination).await?,
    ))
}

pub(super) async fn install_staged_binary_and_siblings(
    staged: &Path,
    destination: &Path,
    user_bin: &Path,
    siblings: &[&str],
) -> anyhow::Result<()> {
    replace_executable_file(staged, destination).await?;
    if let Some(staged_dir) = staged.parent() {
        for sibling in siblings {
            let name = Path::new(sibling)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(sibling);
            let source = staged_dir.join(name);
            if !source.is_file() {
                anyhow::bail!("extracted archive is missing required sibling `{name}`");
            }
            replace_executable_file(&source, &user_bin.join(name)).await?;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = tokio::fs::metadata(destination).await?.permissions();
        permissions.set_mode(0o755);
        tokio::fs::set_permissions(destination, permissions).await?;
    }
    Ok(())
}

/// Replaces `destination` with `source` in the same directory so an active or
/// lingering process holding `destination` open (Windows `ERROR_SHARING_VIOLATION`
/// / `os error 32` or Unix `ETXTBSY`) does not block binary ACP updates.
pub(super) async fn replace_executable_file(
    source: &Path,
    destination: &Path,
) -> anyhow::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow::anyhow!("destination `{}` has no parent", destination.display()))?;
    let file_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            anyhow::anyhow!("destination `{}` has no file name", destination.display())
        })?;
    cleanup_stale_replaced_files(parent, file_name).await;

    let temp_new = parent.join(format!(".{file_name}.new-{}", Uuid::new_v4()));
    tokio::fs::copy(source, &temp_new).await?;

    if tokio::fs::rename(&temp_new, destination).await.is_ok() {
        return Ok(());
    }

    let aside = parent.join(format!(".{file_name}.old-{}", Uuid::new_v4()));
    let moved_aside = tokio::fs::rename(destination, &aside).await.is_ok();
    match tokio::fs::rename(&temp_new, destination).await {
        Ok(()) => {
            if moved_aside {
                let _ = tokio::fs::remove_file(&aside).await;
            }
            Ok(())
        }
        Err(error) => {
            let _ = tokio::fs::remove_file(&temp_new).await;
            if moved_aside {
                let _ = tokio::fs::rename(&aside, destination).await;
            }
            Err(error.into())
        }
    }
}

pub(super) async fn cleanup_stale_replaced_files(parent: &Path, file_name: &str) {
    let old_prefix = format!(".{file_name}.old-");
    let new_prefix = format!(".{file_name}.new-");
    let Ok(mut entries) = tokio::fs::read_dir(parent).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name.starts_with(&old_prefix) || name.starts_with(&new_prefix) {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

#[path = "official_installers.rs"]
mod official_installers;
#[allow(unused_imports)]
pub(super) use official_installers::*;

#[cfg(test)]
#[path = "installers_tests.rs"]
mod tests;
