use super::*;

#[derive(Debug, Default)]
pub(in super::super) struct TerminalPathProbe {
    pub command_path: Option<String>,
    pub extra_directories: Vec<String>,
    pub note: Option<String>,
}

#[cfg(not(windows))]
pub(in super::super) async fn terminal_path_probe(command: &str, app_path: &[PathBuf]) -> TerminalPathProbe {
    if !command
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return TerminalPathProbe {
            note: Some("unsafe command name rejected".to_string()),
            ..TerminalPathProbe::default()
        };
    }
    let Some(shell) = std::env::var_os("SHELL").map(PathBuf::from) else {
        return TerminalPathProbe {
            note: Some("SHELL is not set".to_string()),
            ..TerminalPathProbe::default()
        };
    };
    if !shell.is_absolute() || !shell.is_file() {
        return TerminalPathProbe {
            note: Some("configured shell is unavailable".to_string()),
            ..TerminalPathProbe::default()
        };
    }
    let script =
        format!("printf 'DIMO_PATH=%s\\n' \"$PATH\"; command -v {command} 2>/dev/null || true");
    let mut process =
        utils::process::new_hidden_tokio_command(&shell, ["-lic", script.as_str()].into_iter());
    process.kill_on_drop(true);
    let output = match tokio::time::timeout(DIAGNOSTIC_COMMAND_TIMEOUT, process.output()).await {
        Ok(Ok(output)) if output.status.success() => output,
        _ => {
            return TerminalPathProbe {
                note: Some("login shell probe failed or timed out".to_string()),
                ..TerminalPathProbe::default()
            };
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut shell_path = Vec::new();
    let mut command_path = None;
    for line in stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if let Some(path) = line.strip_prefix("DIMO_PATH=") {
            shell_path = std::env::split_paths(path).collect();
        } else if command_path.is_none() && Path::new(line).is_absolute() {
            command_path = Some(line.to_string());
        }
    }
    let app_paths = app_path.iter().collect::<HashSet<_>>();
    TerminalPathProbe {
        command_path,
        extra_directories: shell_path
            .iter()
            .filter(|path| !app_paths.contains(path))
            .map(|path| path.display().to_string())
            .collect(),
        note: None,
    }
}

#[cfg(windows)]
pub(in super::super) async fn terminal_path_probe(
    _command: &str,
    _app_path: &[PathBuf],
) -> TerminalPathProbe {
    TerminalPathProbe {
        note: Some("login shell comparison is unavailable on Windows".to_string()),
        ..TerminalPathProbe::default()
    }
}

pub(in super::super) fn check(
    id: &str,
    label_key: &str,
    value: String,
    level: AgentEnvironmentDiagnosticLevel,
    detail_key: Option<&str>,
) -> AgentEnvironmentDiagnosticCheckView {
    AgentEnvironmentDiagnosticCheckView {
        id: id.to_string(),
        label_key: label_key.to_string(),
        value,
        level,
        detail_key: detail_key.map(ToOwned::to_owned),
    }
}

pub(in super::super) fn section(
    id: &str,
    title_key: &str,
    checks: Vec<AgentEnvironmentDiagnosticCheckView>,
) -> AgentEnvironmentDiagnosticSectionView {
    AgentEnvironmentDiagnosticSectionView {
        id: id.to_string(),
        title_key: title_key.to_string(),
        checks,
    }
}

pub(in super::super) fn render_plain_text(
    agent_id: &AgentId,
    verdict: &str,
    sections: &[AgentEnvironmentDiagnosticSectionView],
    generated_at: &str,
    app_path: &[PathBuf],
) -> String {
    let mut lines = vec![
        "===== Dimo Agent environment diagnostics =====".to_string(),
        format!("agent: {agent_id}"),
        format!("verdict: {verdict}"),
        format!("generated_at: {generated_at}"),
    ];
    for section in sections {
        lines.push(String::new());
        lines.push(format!("[{}]", section.id));
        lines.extend(
            section
                .checks
                .iter()
                .map(|check| format!("{} [{:?}]: {}", check.id, check.level, check.value)),
        );
    }
    lines.push(String::new());
    lines.push("[app PATH]".to_string());
    lines.extend(app_path.iter().map(|path| path.display().to_string()));
    let mut report = lines.join("\n");
    const MAX_REPORT_BYTES: usize = 128 * 1024;
    if report.len() > MAX_REPORT_BYTES {
        let mut boundary = MAX_REPORT_BYTES;
        while boundary > 0 && !report.is_char_boundary(boundary) {
            boundary -= 1;
        }
        report.truncate(boundary);
        report.push_str("\n[report truncated]");
    }
    report
}

#[derive(Debug)]
pub(in super::super) struct InstalledComponent {
    pub kind: String,
    pub path: PathBuf,
    pub version: String,
    pub ownership: String,
    pub exists: bool,
}

pub(in super::super) async fn build_environment_diagnostics(
    agent_id: AgentId,
    profile: &BuiltInProfile,
    installed: &[InstalledComponent],
    environment: &HashMap<String, String>,
) -> AgentEnvironmentDiagnosticsView {
    let native_engine = is_native_engine_profile(&agent_id);
    let app_path = std::env::var_os("PATH").unwrap_or_default();
    let app_path_entries = std::env::split_paths(&app_path)
        .filter(|path| !path.as_os_str().is_empty())
        .collect::<Vec<_>>();
    let primary_candidates = profile
        .external_candidates
        .iter()
        .filter(|candidate| {
            matches!(
                candidate.component,
                ProfileComponent::AcpAdapter | ProfileComponent::CombinedRuntime
            )
        })
        .collect::<Vec<_>>();
    let default_target_command = primary_candidates
        .first()
        .copied()
        .or_else(|| profile.external_candidates.first())
        .map(|candidate| candidate.executable)
        .unwrap_or(profile.agent_id.as_str());
    let mut matched_target = None;
    let mut failed_target: Option<(&str, CandidateProbeFailure)> = None;
    'candidates: for candidate in &primary_candidates {
        for path in utils::shell::resolve_executable_paths(candidate.executable).await {
            if agents::launch_program_is_legacy_acp_shim(&agent_id, &path) {
                continue;
            }
            match probe_candidate_executable_health(&path, candidate.version_args).await {
                Ok(()) => {
                    matched_target = Some((candidate.executable, path));
                    break 'candidates;
                }
                Err(detail) => {
                    if failed_target.is_none() {
                        failed_target =
                            Some((candidate.executable, CandidateProbeFailure { path, detail }));
                    }
                }
            }
        }
    }
    let (target_command, target_on_app_path) = match matched_target {
        Some((command, path)) => (command, Some(path)),
        None => (
            failed_target
                .as_ref()
                .map(|(command, _)| *command)
                .unwrap_or(default_target_command),
            native_engine
                .then(dirs::home_dir)
                .flatten()
                .and_then(|home| agents::resolve_native_engine_cli(agent_id.as_str(), &home)),
        ),
    };
    let terminal = terminal_path_probe(target_command, &app_path_entries).await;

    let data_dir = utils::assets::host_data_dir();
    let db_path = data_dir.join("db.sqlite");
    let mut runtime_checks = vec![
        check(
            "os_arch",
            "agents.environmentDiagnosticOsArch",
            format!("{} / {}", std::env::consts::OS, std::env::consts::ARCH),
            AgentEnvironmentDiagnosticLevel::Info,
            None,
        ),
        check(
            "app_version",
            "agents.environmentDiagnosticAppVersion",
            std::env::var("DIMO_APP_VERSION")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string()),
            AgentEnvironmentDiagnosticLevel::Info,
            None,
        ),
        check(
            "data_dir",
            "agents.environmentDiagnosticDataDir",
            data_dir.display().to_string(),
            AgentEnvironmentDiagnosticLevel::Info,
            None,
        ),
        check(
            "database_path",
            "agents.environmentDiagnosticDatabasePath",
            db_path.display().to_string(),
            AgentEnvironmentDiagnosticLevel::Info,
            None,
        ),
        check(
            "shell",
            "agents.environmentDiagnosticShell",
            std::env::var("SHELL").unwrap_or_else(|_| "N/A".to_string()),
            AgentEnvironmentDiagnosticLevel::Info,
            None,
        ),
        check(
            "app_path",
            "agents.environmentDiagnosticAppPath",
            app_path_entries.len().to_string(),
            AgentEnvironmentDiagnosticLevel::Info,
            Some("agents.environmentDiagnosticAppPathHint"),
        ),
    ];
    runtime_checks.extend(SAFE_ENVIRONMENT_KEYS.iter().filter_map(|key| {
        std::env::var(key).ok().map(|value| {
            check(
                &format!("environment.{key}"),
                "agents.environmentDiagnosticSafeEnvironment",
                format!("{key}={value}"),
                AgentEnvironmentDiagnosticLevel::Info,
                None,
            )
        })
    }));

    let mut dependency_checks = Vec::with_capacity(profile.dependencies.len());
    let mut missing_required_dependency = false;
    for dependency in profile.dependencies {
        let path = resolve_on_path(dependency.executable).await;
        let version = match path.as_ref() {
            Some(path) => probe_first_output_line(path, dependency.version_args).await,
            None => None,
        };
        let version_ok = version
            .as_deref()
            .map(|version| dependency_version_ok(dependency.requirement.en(), version))
            .unwrap_or(path.is_some());
        let healthy = path.is_some() && version_ok;
        if dependency.required && !healthy {
            missing_required_dependency = true;
        }
        let level = if healthy {
            AgentEnvironmentDiagnosticLevel::Ok
        } else if dependency.required {
            AgentEnvironmentDiagnosticLevel::Error
        } else {
            AgentEnvironmentDiagnosticLevel::Warning
        };
        let value = match (version, path) {
            (Some(version), Some(path)) => format!("{version} ({})", path.display()),
            (None, Some(path)) => path.display().to_string(),
            _ => format!("NOT FOUND · {}", dependency.requirement),
        };
        dependency_checks.push(check(
            &format!("dependency.{}", dependency.id),
            &format!("agents.environmentDiagnosticDependency.{}", dependency.id),
            value,
            level,
            (!healthy).then_some(if dependency.required {
                "agents.environmentDiagnosticDependencyRequired"
            } else {
                "agents.environmentDiagnosticDependencyOptional"
            }),
        ));
    }
    if dependency_checks.is_empty() {
        dependency_checks.push(check(
            "dependency.none",
            "agents.environmentDiagnosticNoDependencies",
            "N/A".to_string(),
            AgentEnvironmentDiagnosticLevel::Info,
            None,
        ));
    }

    let managed_launchable = installed.iter().any(|component| {
        component.exists
            && !agents::launch_program_is_legacy_acp_shim(&agent_id, &component.path)
            && matches!(component.kind.as_str(), "acp_adapter" | "combined_runtime")
    });
    let launchable = managed_launchable || target_on_app_path.is_some();
    let mut installation_checks = installed
        .iter()
        .map(|component| {
            let is_legacy_shim =
                agents::launch_program_is_legacy_acp_shim(&agent_id, &component.path);
            check(
                &format!("component.{}", component.kind),
                &format!("agents.environmentDiagnosticComponent.{}", component.kind),
                format!(
                    "{} · {} · {}",
                    component.version,
                    component.ownership,
                    component.path.display()
                ),
                if is_legacy_shim {
                    if launchable {
                        AgentEnvironmentDiagnosticLevel::Warning
                    } else {
                        AgentEnvironmentDiagnosticLevel::Error
                    }
                } else if component.exists {
                    AgentEnvironmentDiagnosticLevel::Ok
                } else {
                    AgentEnvironmentDiagnosticLevel::Error
                },
                (!component.exists).then_some("agents.environmentDiagnosticComponentMissing"),
            )
        })
        .collect::<Vec<_>>();
    installation_checks.push(check(
        "target_command",
        "agents.environmentDiagnosticTargetCommand",
        target_on_app_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| {
                if let Some((_, failure)) = failed_target.as_ref() {
                    if managed_launchable {
                        format!(
                            "user environment (external candidate failed: {} · {})",
                            failure.path.display(),
                            failure.detail
                        )
                    } else {
                        format!("FAILED · {} · {}", failure.path.display(), failure.detail)
                    }
                } else if managed_launchable {
                    "user environment".to_string()
                } else {
                    "NOT RESOLVED".to_string()
                }
            }),
        if launchable {
            AgentEnvironmentDiagnosticLevel::Ok
        } else {
            AgentEnvironmentDiagnosticLevel::Error
        },
        managed_launchable.then_some("agents.environmentDiagnosticManagedLaunch"),
    ));
    if let Some((_, failure)) = failed_target.as_ref() {
        installation_checks.push(check(
            "external_candidate_probe",
            "agents.environmentDiagnosticExternalCandidateProbe",
            format!("{} · {}", failure.path.display(), failure.detail),
            if launchable {
                AgentEnvironmentDiagnosticLevel::Warning
            } else {
                AgentEnvironmentDiagnosticLevel::Error
            },
            None,
        ));
    }
    if agent_id.as_str() == "openclaw" {
        let gateway = probe_openclaw_gateway(dirs::home_dir().as_deref(), environment).await;
        installation_checks.push(check(
            "openclaw_gateway",
            "agents.environmentDiagnosticOpenclawGateway",
            if gateway.reachable {
                format!("LISTENING · {}", gateway.endpoint.display)
            } else {
                format!(
                    "NOT LISTENING · {} · {} (CLI readiness is separate from gateway service)",
                    gateway.endpoint.display,
                    gateway.error.as_deref().unwrap_or("connection refused")
                )
            },
            if gateway.reachable {
                AgentEnvironmentDiagnosticLevel::Ok
            } else {
                AgentEnvironmentDiagnosticLevel::Warning
            },
            (!gateway.reachable)
                .then_some("agents.environmentDiagnosticOpenclawGatewayNotListening"),
        ));
    }
    if let Some(relation) = agents::acp_adapter_relation(agent_id.as_str()) {
        let vendor_cli = agents::resolve_vendor_cli(relation.native_cmd, relation.extra_dirs).await;
        installation_checks.push(vendor_cli_diagnostic_check(
            relation,
            launchable,
            vendor_cli.as_deref(),
        ));
    }

    let terminal_has_gap = target_on_app_path.is_none() && terminal.command_path.is_some();
    let terminal_checks = vec![
        check(
            "terminal_command",
            "agents.environmentDiagnosticTerminalCommand",
            terminal
                .command_path
                .clone()
                .or(terminal.note.clone())
                .unwrap_or_else(|| "NOT RESOLVED".to_string()),
            if terminal_has_gap {
                AgentEnvironmentDiagnosticLevel::Warning
            } else {
                AgentEnvironmentDiagnosticLevel::Info
            },
            terminal_has_gap.then_some("agents.environmentDiagnosticTerminalGap"),
        ),
        check(
            "terminal_extra_paths",
            "agents.environmentDiagnosticTerminalExtraPaths",
            if terminal.extra_directories.is_empty() {
                "none".to_string()
            } else {
                terminal.extra_directories.join("\n")
            },
            if terminal.extra_directories.is_empty() {
                AgentEnvironmentDiagnosticLevel::Ok
            } else {
                AgentEnvironmentDiagnosticLevel::Warning
            },
            (!terminal.extra_directories.is_empty())
                .then_some("agents.environmentDiagnosticTerminalExtraPathsHint"),
        ),
    ];

    let has_invalid_component = installed.iter().any(|component| {
        (!component.exists || agents::launch_program_is_legacy_acp_shim(&agent_id, &component.path))
            && !launchable
    });
    let (verdict_code, verdict_level) = if missing_required_dependency {
        ("dependency_missing", AgentEnvironmentDiagnosticLevel::Error)
    } else if !launchable && terminal_has_gap {
        (
            "terminal_path_gap",
            AgentEnvironmentDiagnosticLevel::Warning,
        )
    } else if !launchable {
        ("agent_not_resolved", AgentEnvironmentDiagnosticLevel::Error)
    } else if has_invalid_component {
        (
            "installation_invalid",
            AgentEnvironmentDiagnosticLevel::Error,
        )
    } else {
        ("ok", AgentEnvironmentDiagnosticLevel::Ok)
    };

    let sections = vec![
        section(
            "runtime",
            "agents.environmentDiagnosticRuntime",
            runtime_checks,
        ),
        section(
            "dependencies",
            "agents.environmentDiagnosticDependencies",
            dependency_checks,
        ),
        section(
            "installation",
            "agents.environmentDiagnosticInstallation",
            installation_checks,
        ),
        section(
            "terminal",
            "agents.environmentDiagnosticTerminal",
            terminal_checks,
        ),
    ];
    let generated_at = Utc::now().to_rfc3339();
    let plain_text = render_plain_text(
        &agent_id,
        verdict_code,
        &sections,
        &generated_at,
        &app_path_entries,
    );
    AgentEnvironmentDiagnosticsView {
        agent_id,
        verdict_code: verdict_code.to_string(),
        verdict_level,
        sections,
        generated_at,
        plain_text,
    }
}

pub(in super::super) async fn resolve_management_program_from_components(
    agent_id: &AgentId,
    program: &str,
    environment: &HashMap<String, String>,
    components: &[String],
) -> Option<PathBuf> {
    if agent_id.as_str() == "pi"
        && program == "pi"
        && let Some(command) = environment.get("PI_ACP_PI_COMMAND")
    {
        let exact = PathBuf::from(command.trim());
        if exact.is_file() {
            return Some(exact);
        }
        if let Some(first) = command.split_whitespace().next() {
            let candidate = PathBuf::from(first);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for component in components {
        let path = PathBuf::from(component);
        if agents::launch_program_is_legacy_acp_shim(agent_id, &path) {
            continue;
        }
        let managed_agy = agent_id.as_str() == "antigravity"
            && program == "agy"
            && matches!(
                path.file_name().and_then(|name| name.to_str()),
                Some("antigravity" | "cli_windows_x64.exe" | "cli_windows_arm64.exe")
            );
        if (managed_agy || executable_matches(&path, program)) && path.is_file() {
            return Some(path);
        }
        if let Some(parent) = path.parent() {
            for candidate in [
                parent.join(program),
                parent.join(format!("{program}.cmd")),
                parent.join(format!("{program}.exe")),
            ] {
                if candidate.is_file()
                    && !agents::launch_program_is_legacy_acp_shim(agent_id, &candidate)
                {
                    return Some(candidate);
                }
            }
        }
    }
    if is_native_engine_profile(agent_id)
        && let Some(home) = dirs::home_dir()
        && let Some(path) = agents::resolve_native_engine_cli(agent_id.as_str(), &home)
        && executable_matches(&path, program)
    {
        return Some(path);
    }
    if let Some(relation) = agents::acp_adapter_relation(agent_id.as_str())
        && relation.native_cmd.eq_ignore_ascii_case(program)
        && let Some(path) = agents::resolve_vendor_cli(program, relation.extra_dirs).await
    {
        return Some(path);
    }
    if let Some(path) = utils::shell::resolve_executable_path(program).await
        && !agents::launch_program_is_legacy_acp_shim(agent_id, &path)
    {
        return Some(path);
    }
    if agent_id.as_str() == "antigravity" && program == "agy" {
        return agents::standard_agy_candidates()
            .into_iter()
            .find(|path| path.is_file());
    }
    discover_executable_in_common_locations(program)
}

pub(in super::super) async fn execute_non_antigravity_action(
    agent_id: &AgentId,
    action: &agents::ProfileManagementAction,
    environment: &HashMap<String, String>,
    resolved_program: Option<ResolvedManagementProgram>,
) -> Result<(), ApplicationError> {
    execute_non_antigravity_action_for_instance(
        agent_id,
        None,
        action,
        environment,
        resolved_program,
    )
    .await
}

pub(in super::super) async fn execute_non_antigravity_action_for_instance(
    agent_id: &AgentId,
    instance_id: Option<&str>,
    action: &agents::ProfileManagementAction,
    environment: &HashMap<String, String>,
    resolved_program: Option<ResolvedManagementProgram>,
) -> Result<(), ApplicationError> {
    if let Some(url) = action.url {
        return utils::browser::open_browser(url)
            .await
            .map_err(internal_error);
    }
    let program = resolved_program.ok_or_else(|| {
        ApplicationError::bad_request(utils::ui_text!(
            "{} was not found; reinstall or repair this agent",
            "未找到 {}；请重新安装或修复此 Agent。",
            management_program_names(action)
        ))
    })?;
    let command = std::iter::once(program.path.display().to_string())
        .chain(program.args)
        .map(|part| shell_quote_management_part(&part))
        .collect::<Vec<_>>()
        .join(" ");
    let watches_account = matches!(
        action.kind,
        ProfileManagementActionKind::Login | ProfileManagementActionKind::Logout
    );
    let result_path = watches_account
        .then(|| account_flow::account_flow_result_path_for_instance(agent_id, instance_id));
    if let Some(result_path) = &result_path {
        let _ = tokio::fs::remove_file(result_path).await;
        account_flow::register_account_flow_for_instance(
            agent_id,
            instance_id,
            action.id,
            action.kind,
            result_path.clone(),
        );
    }
    launch_watched_management_action_for_instance(
        agent_id,
        instance_id,
        action.id,
        environment,
        &command,
        result_path.as_deref(),
    )
    .await
}

pub(in super::super) async fn spawn_antigravity_login_flow(
    pool: SqlitePool,
    agent_runtime: Option<std::sync::Arc<agents::AgentRuntime>>,
    agent_id: AgentId,
    custom_record: Option<db::models::provider_instance::ProviderInstanceRecord>,
    action: &agents::ProfileManagementAction,
    mut environment: HashMap<String, String>,
    program: ResolvedManagementProgram,
) -> Result<AgentManagementActionReceipt, ApplicationError> {
    use super::super::instance_scope::{ManagementInstanceScope, scoped_store_path};

    let scope = custom_record
        .clone()
        .map(ManagementInstanceScope::Custom)
        .unwrap_or(ManagementInstanceScope::Local);
    let original_revision = environment_revision(&environment);
    let store_path = scoped_store_path(&scope)?;
    let original_provider = model_providers::list(&store_path, agent_id.clone())
        .await
        .map_err(internal_error)?
        .bound_provider_id;
    if !matches!(
        agents::recorded_auth_method(&environment),
        Some("oauth-personal" | "oauth-business")
    ) {
        environment.insert("AGY_AUTH_METHOD".into(), "oauth-personal".into());
    }
    // An aborted browser login must leave the active provider and settings intact.
    agents::apply_antigravity_env_policy(&mut environment);
    let cwd =
        dirs::home_dir().ok_or_else(|| ApplicationError::internal("home directory missing"))?;
    let instance_id = custom_record
        .as_ref()
        .map(|record| record.instance_id.as_str());
    let result_path = account_flow::account_flow_result_path_for_instance(&agent_id, instance_id)
        .with_extension(format!("{}.exit", uuid::Uuid::new_v4()));
    account_flow::register_account_flow_for_instance(
        &agent_id,
        instance_id,
        action.id,
        action.kind,
        result_path.clone(),
    );
    let receipt = AgentManagementActionReceipt {
        agent_id: agent_id.clone(),
        action_id: action.id.to_string(),
        launched: true,
    };
    tokio::spawn(async move {
        let notify_agent_id = agent_id.clone();
        let notify_instance_id = custom_record
            .as_ref()
            .map(|record| record.instance_id.clone());
        let outcome = agents::run_antigravity_login_with_progress(
            &program.path,
            &program.args,
            &environment,
            &cwd,
            agents::ANTIGRAVITY_LOGIN_TIMEOUT,
            move || {
                conversations::emit_capability_catalog_refreshing(
                    &notify_agent_id,
                    notify_instance_id.as_deref(),
                );
            },
        )
        .await;
        let _guard = super::super::antigravity_auth_write_guard(&agent_id).await;
        if account_flow::peek_account_flow_for_instance(&agent_id, scope.instance_id())
            .is_none_or(|pending| pending.result_path != result_path)
        {
            return;
        }
        let outcome = async {
            let controls = outcome?;
            super::super::account_catalog_sync::activate_antigravity_login(
                &pool,
                &agent_id,
                &scope,
                &original_revision,
                original_provider,
                agents::recorded_auth_method(&environment).unwrap_or("oauth-personal"),
            )
            .await
            .map_err(|error| error.to_string())?;
            Ok::<_, String>(controls)
        }
        .await;
        let exit_code = match outcome {
            Ok(captured_controls) => {
                super::super::account_catalog_sync::finalize_antigravity_login_success(
                    &pool,
                    agent_runtime.as_ref(),
                    &agent_id,
                    custom_record.as_ref(),
                    &environment,
                    &cwd,
                    captured_controls,
                )
                .await;
                0
            }
            Err(reason) => {
                tracing::warn!(%reason, "Antigravity sign-in failed");
                conversations::emit_capability_catalog_refresh_failed(
                    &agent_id,
                    custom_record
                        .as_ref()
                        .map(|record| record.instance_id.as_str()),
                );
                1
            }
        };
        let _ = tokio::fs::write(&result_path, format!("{exit_code}\n")).await;
    });
    Ok(receipt)
}

pub(in super::super) fn apply_environment_patch(
    environment: &mut HashMap<String, String>,
    request: AgentEnvironmentPatchRequest,
) -> Result<AgentEnvironmentView, ApplicationError> {
    if request.values.len() > MAX_AGENT_ENVIRONMENT_ENTRIES {
        return Err(ApplicationError::bad_request(utils::ui_text!(
            "Too many environment variables in a single update",
            "单次环境变量更新项过多"
        )));
    }
    if environment_revision(environment) != request.base_revision {
        return Err(ApplicationError::conflict(utils::ui_text!(
            "Agent environment variables were changed by another operation. Reload them before saving.",
            "Agent 环境变量已被其它操作修改，请重新读取后再保存"
        )));
    }
    for (name, value) in request.values {
        validate_agent_environment_name(&name).map_err(ApplicationError::bad_request)?;
        match value {
            Some(value) => {
                if value.len() > MAX_AGENT_ENVIRONMENT_VALUE_BYTES {
                    return Err(ApplicationError::bad_request(utils::ui_text!(
                        "Value for environment variable `{name}` exceeds 64 KiB",
                        "环境变量 `{name}` 的值超过 64 KiB"
                    )));
                }
                environment.insert(name, value);
            }
            None => {
                environment.remove(&name);
            }
        }
    }
    if environment.len() > MAX_AGENT_ENVIRONMENT_ENTRIES {
        return Err(ApplicationError::bad_request(utils::ui_text!(
            "Agent environment cannot contain more than 256 variables",
            "Agent 环境变量不能超过 256 项"
        )));
    }
    let serialized = serde_json::to_string(environment).map_err(internal_error)?;
    if serialized.len() > MAX_AGENT_ENVIRONMENT_BYTES {
        return Err(ApplicationError::bad_request(utils::ui_text!(
            "Total agent environment size exceeds 256 KiB",
            "Agent 环境变量总大小超过 256 KiB"
        )));
    }
    Ok(project_agent_environment(request.agent_id, environment))
}

