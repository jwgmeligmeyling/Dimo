#[cfg(not(windows))]
use std::collections::HashSet;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    time::Duration,
};

use agents::{
    AgentId, BuiltInProfile, BuiltInProfileCatalog, NativeFileMutation, ProfileComponent,
    ProfileManagementActionKind, version_at_least,
};
use api_types::{
    AgentEnvironmentDiagnosticCheckView, AgentEnvironmentDiagnosticLevel,
    AgentEnvironmentDiagnosticSectionView, AgentEnvironmentDiagnosticsView,
    AgentEnvironmentEntryView, AgentEnvironmentPatchRequest, AgentEnvironmentView,
    AgentManagementActionKind, AgentManagementActionReceipt, AgentPreflightItemView,
};
use application::ApplicationError;
use chrono::Utc;
use db::DbPool as SqlitePool;
use sha2::{Digest, Sha256};

use super::{
    ResolvedManagementProgram,
    native_preflight::{is_native_engine_profile, vendor_cli_diagnostic_check},
};
use crate::{
    domains::internal_error,
    host::{
        account_flow,
        native::{apply_native_file_mutations, model_providers},
    },
};

pub(super) const DIAGNOSTIC_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const MAX_AGENT_ENVIRONMENT_ENTRIES: usize = 256;
pub(super) const MAX_AGENT_ENVIRONMENT_NAME_BYTES: usize = 128;
pub(super) const MAX_AGENT_ENVIRONMENT_VALUE_BYTES: usize = 64 * 1024;
pub(super) const MAX_AGENT_ENVIRONMENT_BYTES: usize = 256 * 1024;
pub(super) const SAFE_ENVIRONMENT_KEYS: &[&str] = &[
    "SHELL",
    "LANG",
    "NVM_DIR",
    "FNM_DIR",
    "FNM_MULTISHELL_PATH",
    "VOLTA_HOME",
    "ASDF_DATA_DIR",
    "MISE_DATA_DIR",
    "N_PREFIX",
    "HOMEBREW_PREFIX",
    "npm_config_prefix",
];

pub(super) fn parse_agent_env(
    value: Option<&str>,
) -> Result<HashMap<String, String>, serde_json::Error> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(serde_json::from_str)
        .transpose()
        .map(Option::unwrap_or_default)
}

pub(super) fn project_agent_environment(
    agent_id: AgentId,
    environment: &HashMap<String, String>,
) -> AgentEnvironmentView {
    let ordered: BTreeMap<_, _> = environment
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    AgentEnvironmentView {
        agent_id,
        entries: ordered
            .iter()
            .map(|(name, value)| {
                let secret = is_secret_environment_name(name);
                AgentEnvironmentEntryView {
                    name: name.clone(),
                    value: (!secret).then(|| value.clone()),
                    secret,
                    present: true,
                    masked_value: secret.then(|| "••••••••".to_string()),
                }
            })
            .collect(),
        revision: environment_revision(environment),
    }
}

pub(super) fn environment_revision(environment: &HashMap<String, String>) -> String {
    let ordered: BTreeMap<_, _> = environment
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let bytes = serde_json::to_vec(&ordered).expect("environment map is serializable");
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn validate_agent_environment_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > MAX_AGENT_ENVIRONMENT_NAME_BYTES {
        return Err(utils::ui_text!(
            "Environment variable name must be 1 to 128 bytes long",
            "环境变量名称长度必须为 1 到 128 字节"
        ));
    }
    let mut bytes = name.bytes();
    let first = bytes.next().expect("non-empty environment name");
    if !(first == b'_' || first.is_ascii_alphabetic())
        || !bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
    {
        return Err(utils::ui_text!(
            "Invalid environment variable name `{name}`",
            "环境变量名称 `{name}` 不合法"
        ));
    }
    Ok(())
}

fn is_secret_environment_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "API_KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "CREDENTIAL",
        "PRIVATE_KEY",
        "ACCESS_KEY",
    ]
    .iter()
    .any(|marker| upper.contains(marker))
}

pub(super) async fn probe_profile_dependencies(
    profile: &BuiltInProfile,
) -> Vec<AgentPreflightItemView> {
    let mut items = Vec::with_capacity(profile.dependencies.len());
    for dependency in profile.dependencies {
        if matches!(dependency.executable, "node" | "npm" | "uv") {
            continue;
        }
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
        items.push(AgentPreflightItemView {
            id: format!("dependency.{}", dependency.id),
            label: dependency.label.to_string(),
            status: if healthy {
                "pass".to_string()
            } else if dependency.required {
                "fail".to_string()
            } else {
                "warning".to_string()
            },
            detail: if healthy {
                String::new()
            } else {
                utils::ui_text!(
                    "Dependency `{}` is not satisfied ({})",
                    "未满足依赖 `{}` ({})",
                    dependency.executable,
                    dependency.requirement
                )
            },
            version,
            path: path.map(|path| path.display().to_string()),
            source: None,
            repairable: dependency.repairable,
            update_available: false,
            available_version: None,
            update_group: None,
        });
    }
    items
}

pub(super) const OPENCLAW_DEFAULT_GATEWAY_PORT: u16 = 18789;
#[cfg(test)]
pub(super) const OPENCLAW_DEFAULT_GATEWAY_ENDPOINT: &str = "127.0.0.1:18789";
pub(super) const OPENCLAW_LOCAL_GATEWAY_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
pub(super) const OPENCLAW_REMOTE_GATEWAY_PROBE_TIMEOUT: Duration = Duration::from_millis(2500);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CandidateProbeFailure {
    pub path: PathBuf,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ProfileAcpDiscovery {
    pub path: Option<PathBuf>,
    pub failed_candidate: Option<CandidateProbeFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OpenClawGatewayEndpoint {
    pub display: String,
    pub connect_addr: String,
    pub is_local: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OpenClawGatewayProbe {
    pub endpoint: OpenClawGatewayEndpoint,
    pub reachable: bool,
    pub error: Option<String>,
}

pub(super) fn parse_openclaw_gateway_endpoint(raw: &str) -> Option<OpenClawGatewayEndpoint> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (default_port, rest) = if let Some(rest) = trimmed.strip_prefix("wss://") {
        (443u16, rest)
    } else if let Some(rest) = trimmed.strip_prefix("https://") {
        (443u16, rest)
    } else if let Some(rest) = trimmed.strip_prefix("ws://") {
        (80u16, rest)
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        (80u16, rest)
    } else {
        (OPENCLAW_DEFAULT_GATEWAY_PORT, trimmed)
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("").trim();
    let authority = authority
        .rsplit_once('@')
        .map(|(_, host_port)| host_port)
        .unwrap_or(authority);
    if authority.is_empty() {
        return None;
    }
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, after) = bracketed.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(port_str) => port_str.parse::<u16>().ok()?,
            None if after.is_empty() => default_port,
            None => return None,
        };
        (host, port)
    } else if let Some((host, port_str)) = authority.rsplit_once(':') {
        if host.contains(':') {
            (authority, default_port)
        } else {
            let port = port_str.parse::<u16>().ok()?;
            (host, port)
        }
    } else {
        (authority, default_port)
    };
    let host = host.trim();
    if host.is_empty() {
        return None;
    }
    let host_lower = host.to_ascii_lowercase();
    let is_local = matches!(
        host_lower.as_str(),
        "127.0.0.1" | "localhost" | "::1" | "0.0.0.0" | "::"
    );
    let connect_host = if matches!(host_lower.as_str(), "0.0.0.0" | "::") {
        "127.0.0.1"
    } else {
        host
    };
    let connect_addr = if connect_host.contains(':') {
        format!("[{connect_host}]:{port}")
    } else {
        format!("{connect_host}:{port}")
    };
    Some(OpenClawGatewayEndpoint {
        display: trimmed.to_string(),
        connect_addr,
        is_local,
    })
}

fn openclaw_env_value(environment: &HashMap<String, String>, key: &str) -> Option<String> {
    environment
        .get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            std::env::var(key)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
}

fn parse_port_str(raw: &str) -> Option<u16> {
    raw.trim().parse::<u16>().ok().filter(|&port| port > 0)
}

fn parse_json_port(value: &serde_json::Value) -> Option<u16> {
    value
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
        .filter(|&port| port > 0)
        .or_else(|| value.as_str().and_then(parse_port_str))
}

fn strip_json5_comments_and_trailing_commas(source: &str) -> String {
    let mut no_comments = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if in_string {
            no_comments.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                no_comments.push(ch);
            }
            '/' if chars.peek() == Some(&'/') => {
                chars.next();
                for next in chars.by_ref() {
                    if next == '\n' {
                        no_comments.push(next);
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut previous = '\0';
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
            }
            _ => no_comments.push(ch),
        }
    }

    let bytes = no_comments.as_bytes();
    let mut output = String::with_capacity(no_comments.len());
    let mut index = 0usize;
    in_string = false;
    escaped = false;
    while index < bytes.len() {
        let ch = no_comments[index..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        if in_string {
            output.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            index += ch_len;
            continue;
        }
        if ch == '"' {
            in_string = true;
            output.push(ch);
            index += ch_len;
            continue;
        }
        if ch == ',' {
            let rest = no_comments[index + ch_len..].trim_start();
            if rest.starts_with('}') || rest.starts_with(']') {
                index += ch_len;
                continue;
            }
        }
        output.push(ch);
        index += ch_len;
    }
    output
}

fn parse_openclaw_config_json(bytes: &[u8]) -> Option<serde_json::Value> {
    if let Ok(json) = serde_json::from_slice::<serde_json::Value>(bytes) {
        return Some(json);
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let stripped = strip_json5_comments_and_trailing_commas(text);
    serde_json::from_str::<serde_json::Value>(&stripped).ok()
}

fn resolve_openclaw_config_path(
    home: Option<&Path>,
    environment: &HashMap<String, String>,
) -> Option<PathBuf> {
    if let Some(config_path) = openclaw_env_value(environment, "OPENCLAW_CONFIG_PATH") {
        return Some(PathBuf::from(config_path));
    }
    let openclaw_home = openclaw_env_value(environment, "OPENCLAW_STATE_DIR")
        .or_else(|| openclaw_env_value(environment, "OPENCLAW_HOME"))
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".openclaw")));
    openclaw_home.map(|dir| dir.join("openclaw.json"))
}

pub(super) async fn resolve_openclaw_gateway_endpoint(
    home: Option<&Path>,
    environment: &HashMap<String, String>,
) -> OpenClawGatewayEndpoint {
    if let Some(raw) = openclaw_env_value(environment, "OPENCLAW_GATEWAY_URL")
        && let Some(parsed) = parse_openclaw_gateway_endpoint(&raw)
    {
        return parsed;
    }
    let env_port =
        openclaw_env_value(environment, "OPENCLAW_GATEWAY_PORT").and_then(|v| parse_port_str(&v));
    let mut config_port: Option<u16> = None;
    let mut custom_bind_host: Option<String> = None;

    if let Some(config_path) = resolve_openclaw_config_path(home, environment)
        && let Ok(bytes) = tokio::fs::read(&config_path).await
        && let Some(json) = parse_openclaw_config_json(&bytes)
    {
        let gateway_mode = json
            .pointer("/gateway/mode")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .map(str::to_ascii_lowercase);
        if gateway_mode.as_deref() != Some("local")
            && let Some(raw) = json
                .pointer("/gateway/remote/url")
                .and_then(serde_json::Value::as_str)
            && let Some(parsed) = parse_openclaw_gateway_endpoint(raw)
        {
            return parsed;
        }
        config_port = json.pointer("/gateway/port").and_then(parse_json_port);
        if json
            .pointer("/gateway/bind")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|bind| bind.trim().eq_ignore_ascii_case("custom"))
        {
            custom_bind_host = json
                .pointer("/gateway/customBindHost")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|host| !host.is_empty())
                .map(str::to_string);
        }
    }

    let port = env_port
        .or(config_port)
        .unwrap_or(OPENCLAW_DEFAULT_GATEWAY_PORT);
    if let Some(host) = custom_bind_host {
        let candidate = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        if let Some(parsed) = parse_openclaw_gateway_endpoint(&candidate) {
            return parsed;
        }
    }
    let endpoint = format!("127.0.0.1:{port}");
    OpenClawGatewayEndpoint {
        display: endpoint.clone(),
        connect_addr: endpoint,
        is_local: true,
    }
}

fn openclaw_probe_targets(endpoint: &OpenClawGatewayEndpoint) -> Vec<String> {
    let mut targets = vec![endpoint.connect_addr.clone()];
    if !endpoint.is_local {
        return targets;
    }
    let port = if let Some(after) = endpoint.connect_addr.strip_prefix('[') {
        after
            .split_once("]:")
            .and_then(|(_, port)| port.parse::<u16>().ok())
    } else {
        endpoint
            .connect_addr
            .rsplit_once(':')
            .and_then(|(_, port)| port.parse::<u16>().ok())
    };
    if let Some(port) = port {
        for fallback in [format!("127.0.0.1:{port}"), format!("[::1]:{port}")] {
            if !targets.iter().any(|existing| existing == &fallback) {
                targets.push(fallback);
            }
        }
    }
    targets
}

pub(super) async fn probe_openclaw_gateway_endpoint(
    endpoint: OpenClawGatewayEndpoint,
) -> OpenClawGatewayProbe {
    let timeout = if endpoint.is_local {
        OPENCLAW_LOCAL_GATEWAY_PROBE_TIMEOUT
    } else {
        OPENCLAW_REMOTE_GATEWAY_PROBE_TIMEOUT
    };
    let mut set = tokio::task::JoinSet::new();
    for target in openclaw_probe_targets(&endpoint) {
        set.spawn(async move {
            match tokio::time::timeout(timeout, tokio::net::TcpStream::connect(&target)).await {
                Ok(Ok(_stream)) => Ok(()),
                Ok(Err(error)) => Err((false, error.to_string())),
                Err(_) => Err((
                    true,
                    format!("connection timed out after {}ms", timeout.as_millis()),
                )),
            }
        });
    }

    let mut first_error: Option<String> = None;
    let mut first_non_timeout_error: Option<String> = None;
    while let Some(result) = set.join_next().await {
        match result {
            Ok(Ok(())) => {
                set.abort_all();
                return OpenClawGatewayProbe {
                    endpoint,
                    reachable: true,
                    error: None,
                };
            }
            Ok(Err((is_timeout, message))) => {
                if !is_timeout && first_non_timeout_error.is_none() {
                    first_non_timeout_error = Some(message.clone());
                }
                if first_error.is_none() {
                    first_error = Some(message);
                }
            }
            Err(join_error) => {
                if first_error.is_none() {
                    first_error = Some(join_error.to_string());
                }
            }
        }
    }

    OpenClawGatewayProbe {
        endpoint,
        reachable: false,
        error: first_non_timeout_error.or(first_error),
    }
}

pub(super) async fn probe_openclaw_gateway(
    home: Option<&Path>,
    environment: &HashMap<String, String>,
) -> OpenClawGatewayProbe {
    let endpoint = resolve_openclaw_gateway_endpoint(home, environment).await;
    probe_openclaw_gateway_endpoint(endpoint).await
}

pub(super) async fn probe_candidate_executable_health(
    path: &Path,
    version_args: &[&str],
) -> Result<(), String> {
    if version_args.is_empty() {
        return Ok(());
    }
    let mut command = utils::process::new_hidden_tokio_command(path, version_args.iter().copied());
    if std::env::var_os("HERMES_NPM_AUTO_SETUP").is_none() {
        command.env("HERMES_NPM_AUTO_SETUP", "0");
    }
    match utils::process::run_command_output_with_timeout(&mut command, DIAGNOSTIC_COMMAND_TIMEOUT)
        .await
    {
        Ok(output) => {
            if output.status.success() {
                return Ok(());
            }
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            if agents::probe_output_indicates_broken_executable(&stdout, &stderr) {
                let line = stderr
                    .lines()
                    .chain(stdout.lines())
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or("executable failed to run");
                return Err(redact_operation_output(line));
            }
            Ok(())
        }
        Err(error) => {
            let message = error.to_string();
            if message.contains("timed out") {
                Ok(())
            } else {
                Err(redact_operation_output(&message))
            }
        }
    }
}

pub(super) async fn discover_profile_acp_with_diagnostics(
    agent_id: &AgentId,
) -> ProfileAcpDiscovery {
    let catalog = BuiltInProfileCatalog::management();
    let Some(profile) = catalog.profile(agent_id) else {
        return ProfileAcpDiscovery::default();
    };
    let mut failed_candidate: Option<CandidateProbeFailure> = None;
    for candidate in profile.external_candidates {
        if !matches!(
            candidate.component,
            ProfileComponent::AcpAdapter | ProfileComponent::CombinedRuntime
        ) {
            continue;
        }
        let mut paths = utils::shell::resolve_executable_paths(candidate.executable).await;
        if is_native_engine_profile(agent_id)
            && let Some(home) = dirs::home_dir()
            && let Some(path) = agents::resolve_native_engine_cli(agent_id.as_str(), &home)
            && !paths.contains(&path)
        {
            paths.push(path);
        }
        if let Some(path) = discover_executable_in_common_locations(candidate.executable)
            && !paths.contains(&path)
        {
            paths.push(path);
        }
        for path in paths {
            if agents::launch_program_is_legacy_acp_shim(agent_id, &path) {
                continue;
            }
            match probe_candidate_executable_health(&path, candidate.version_args).await {
                Ok(()) => {
                    return ProfileAcpDiscovery {
                        path: Some(path),
                        failed_candidate,
                    };
                }
                Err(detail) => {
                    if failed_candidate.is_none() {
                        failed_candidate = Some(CandidateProbeFailure { path, detail });
                    }
                }
            }
        }
    }
    ProfileAcpDiscovery {
        path: None,
        failed_candidate,
    }
}

pub(crate) async fn discover_profile_acp(agent_id: &AgentId) -> Option<PathBuf> {
    discover_profile_acp_with_diagnostics(agent_id).await.path
}

pub(super) fn discover_executable_in_common_locations(executable: &str) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".cargo/bin"));
    }
    #[cfg(windows)]
    {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            dirs.push(local_app_data.join("Programs").join("Kiro CLI").join("bin"));
            dirs.push(local_app_data.join("Programs").join("Kiro CLI"));
            dirs.push(local_app_data.join("Programs").join("Kiro").join("bin"));
            dirs.push(local_app_data.join("Programs").join("TraeCLI").join("bin"));
            dirs.push(local_app_data.join("Programs").join("muse"));
        }
        for env_key in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
            if let Some(program_files) = std::env::var_os(env_key).map(PathBuf::from) {
                dirs.push(program_files.join("Kiro-Cli"));
                dirs.push(program_files.join("Kiro CLI"));
                dirs.push(program_files.join("Kiro CLI").join("bin"));
            }
        }
    }
    for dir in dirs {
        for candidate in [
            dir.join(executable),
            dir.join(format!("{executable}.exe")),
            dir.join(format!("{executable}.cmd")),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub(super) fn management_program_names(action: &agents::ProfileManagementAction) -> String {
    action
        .programs
        .iter()
        .map(|entry| format!("`{}`", entry.program))
        .collect::<Vec<_>>()
        .join(" / ")
}

fn management_environment_assignments(environment: &HashMap<String, String>) -> Vec<String> {
    let mut variables = environment
        .iter()
        .filter(|(key, value)| {
            !value.trim().is_empty()
                && !["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"]
                    .iter()
                    .any(|marker| key.contains(marker))
                && (key.ends_with("_HOME")
                    || key.ends_with("_DIR")
                    || key.ends_with("_BASE_URL")
                    || key.starts_with("XDG_"))
        })
        .collect::<Vec<_>>();
    variables.sort_by_key(|(key, _)| *key);
    #[cfg(not(windows))]
    {
        variables
            .into_iter()
            .map(|(key, value)| format!("{key}={}", shell_quote_management_part(value)))
            .collect()
    }
    #[cfg(windows)]
    {
        variables
            .into_iter()
            .map(|(key, value)| {
                let escaped = value
                    .replace('^', "^^")
                    .replace('%', "%%")
                    .replace('&', "^&")
                    .replace('|', "^|")
                    .replace('<', "^<")
                    .replace('>', "^>");
                format!("set \"{key}={escaped}\"")
            })
            .collect()
    }
}

pub(super) fn executable_matches(path: &Path, program: &str) -> bool {
    path.file_stem()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(program))
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(program))
}

pub(super) fn shell_quote_management_part(value: &str) -> String {
    if value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-._/:\\".contains(&byte))
    {
        return value.to_string();
    }
    #[cfg(windows)]
    return format!("\"{}\"", value.replace('"', "\\\""));
    #[cfg(not(windows))]
    return format!("'{}'", value.replace('\'', "'\\''"));
}

pub(super) async fn launch_watched_management_action_for_instance(
    agent_id: &AgentId,
    instance_id: Option<&str>,
    action_id: &str,
    environment: &HashMap<String, String>,
    command: &str,
    result_path: Option<&Path>,
) -> Result<(), ApplicationError> {
    let launched = async {
        let command = account_flow::prepare_management_launch_for_instance(
            agent_id,
            instance_id,
            action_id,
            command,
            &management_environment_assignments(environment),
            result_path,
        )
        .await
        .map_err(internal_error)?;
        launch_management_terminal(agent_id, action_id, environment, &command).await
    }
    .await;
    if launched.is_err() && result_path.is_some() {
        account_flow::cancel_account_flow_for_instance(agent_id, instance_id);
    }
    launched
}

async fn launch_management_terminal(
    agent_id: &AgentId,
    action_id: &str,
    environment: &HashMap<String, String>,
    command: &str,
) -> Result<(), ApplicationError> {
    if !model_providers::has_synthetic_gate(agent_id) || action_id != "login" {
        return spawn_agent_management_terminal(command)
            .await
            .map_err(internal_error);
    }
    let home =
        dirs::home_dir().ok_or_else(|| ApplicationError::internal("home directory missing"))?;
    let mutations = model_providers::prepare_kimi_dimo_configuration_cleanup(&home, environment)
        .await
        .map_err(internal_error)?;
    apply_config_transition_then(mutations, || spawn_agent_management_terminal(command)).await
}

async fn apply_config_transition_then<F, Fut>(
    mutations: Vec<NativeFileMutation>,
    operation: F,
) -> Result<(), ApplicationError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = std::io::Result<()>>,
{
    if !mutations.is_empty() {
        apply_native_file_mutations(&mutations)
            .await
            .map_err(internal_error)?;
    }
    if let Err(operation_error) = operation().await {
        let rollback = mutations
            .iter()
            .map(|mutation| NativeFileMutation {
                path: mutation.path.clone(),
                expected: mutation.replacement.clone(),
                replacement: mutation.expected.clone(),
                sensitive: mutation.sensitive,
            })
            .collect::<Vec<_>>();
        return match apply_native_file_mutations(&rollback).await {
            Ok(()) => Err(internal_error(operation_error)),
            Err(rollback_error) => Err(internal_error(utils::ui_text!(
                "{operation_error}; failed to restore the original configuration: {rollback_error}",
                "{operation_error}；恢复原配置失败：{rollback_error}"
            ))),
        };
    }
    Ok(())
}

async fn spawn_agent_management_terminal(command: &str) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = std::process::Command::new("cmd");
        utils::process::configure_std_command_no_window(&mut cmd);
        cmd.args(["/C", "start", "", "cmd", "/K", command])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "tell application \"Terminal\"\nactivate\ndo script \"{}\"\nend tell",
            command.replace('\\', "\\\\").replace('"', "\\\"")
        );
        std::process::Command::new("osascript")
            .args(["-e", &script])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let run = format!("{command}; exec $SHELL");
        for terminal in ["x-terminal-emulator", "gnome-terminal", "konsole", "xterm"] {
            if utils::shell::resolve_executable_path(terminal)
                .await
                .is_some()
                && std::process::Command::new(terminal)
                    .args(["-e", "sh", "-lc", &run])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .map(|_| ())
                    .is_ok()
            {
                return Ok(());
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no supported terminal emulator found",
        ))
    }
}

pub(super) fn management_action_kind(
    kind: ProfileManagementActionKind,
) -> AgentManagementActionKind {
    match kind {
        ProfileManagementActionKind::Login => AgentManagementActionKind::Login,
        ProfileManagementActionKind::Logout => AgentManagementActionKind::Logout,
        ProfileManagementActionKind::Setup => AgentManagementActionKind::Setup,
        ProfileManagementActionKind::Subscription => AgentManagementActionKind::Subscription,
    }
}

pub(super) async fn resolve_on_path(executable: &str) -> Option<PathBuf> {
    if executable.trim().is_empty() {
        return None;
    }
    utils::shell::resolve_executable_path(executable).await
}

pub(crate) async fn probe_first_output_line(path: &Path, args: &[&str]) -> Option<String> {
    if args.is_empty() {
        return None;
    }
    let mut command = utils::process::new_hidden_tokio_command(path, args.iter().copied());
    if std::env::var_os("HERMES_NPM_AUTO_SETUP").is_none() {
        command.env("HERMES_NPM_AUTO_SETUP", "0");
    }
    let output =
        utils::process::run_command_output_with_timeout(&mut command, DIAGNOSTIC_COMMAND_TIMEOUT)
            .await
            .ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(redact_operation_output)
}

fn redact_operation_output(value: &str) -> String {
    let mut redacted = value.to_string();
    for marker in ["sk-", "key-", "token=", "Bearer "] {
        if let Some(index) = redacted.find(marker) {
            redacted.replace_range(index + marker.len().., "***");
            break;
        }
    }
    redacted
}

pub(super) fn dependency_version_ok(requirement: &str, output: &str) -> bool {
    let requirement = requirement.trim();
    if let Some(min) = requirement.strip_prefix(">=") {
        return version_at_least(output, min.trim());
    }
    if let Some(min) = requirement.strip_prefix('>') {
        return version_at_least(output, min.trim()) && !output.contains(min.trim());
    }
    true
}

mod report;
#[allow(unused_imports)]
pub(super) use report::*;

#[cfg(test)]
mod tests;
