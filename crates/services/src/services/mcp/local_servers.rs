//! Local MCP server scanning, target assignment, installation, and removal.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::{
    config_io::{read_servers_for_app, remove_server_for_app, upsert_server_for_app},
    error::{McpError, bad},
    spec::canonicalize_spec,
    tools::{discover_server_tools, resolve_fast_local_tools},
    types::{ALL_APPS, ASSIGNABLE_APPS, LocalMcpServer, McpAppType},
};

pub(super) fn scan_local_servers() -> Result<Vec<LocalMcpServer>, McpError> {
    let mut merged: BTreeMap<String, (Value, BTreeSet<McpAppType>)> = BTreeMap::new();

    for app in ALL_APPS {
        for (id, spec) in read_servers_for_app(app)? {
            let entry = merged
                .entry(id)
                .or_insert_with(|| (spec.clone(), BTreeSet::new()));
            entry.1.insert(app);
        }
    }

    Ok(merged
        .into_iter()
        .map(|(id, (spec, apps))| {
            let global = targets_are_global(&spec, &apps);
            let tools = resolve_fast_local_tools(&id, &spec);
            LocalMcpServer {
                id,
                spec,
                global,
                apps: apps.into_iter().collect(),
                tools,
            }
        })
        .collect())
}

pub(super) async fn scan_local_servers_with_tools() -> Result<Vec<LocalMcpServer>, McpError> {
    let mut servers = scan_local_servers()?;
    let futures = servers
        .iter()
        .map(|server| discover_server_tools(&server.id, &server.spec))
        .collect::<Vec<_>>();
    let discovered = futures::future::join_all(futures).await;
    for (server, tools) in servers.iter_mut().zip(discovered) {
        if !tools.is_empty() {
            server.tools = tools;
        }
    }
    Ok(servers)
}

/// Synchronous read used while constructing ACP `session/new` MCP inputs.
/// This performs local file reads only; no marketplace/network access.
pub fn scan_local_sync() -> Result<Vec<LocalMcpServer>, McpError> {
    scan_local_servers()
}

/// Add a server to the requested targets (never removes from others).
pub(super) fn install_targets(
    id: &str,
    spec: &Value,
    global: bool,
    apps: &[McpAppType],
) -> Result<(), McpError> {
    if global {
        for app in ASSIGNABLE_APPS {
            if app_can_host_spec(app, spec) {
                upsert_server_for_app(app, id, spec)?;
            } else {
                remove_server_for_app(app, id)?;
            }
        }
        return Ok(());
    }
    if apps.is_empty() {
        return Err(bad(utils::ui_text!(
            "Select at least one target app",
            "请至少选择一个目标应用"
        )));
    }
    let hostable = apps
        .iter()
        .copied()
        .filter(|app| ASSIGNABLE_APPS.contains(app) && app_can_host_spec(*app, spec))
        .collect::<Vec<_>>();
    if hostable.is_empty() {
        return Err(bad(utils::ui_text!(
            "None of the selected agents support this MCP transport (Codex does not support SSE)",
            "所选智能体均不支持此 MCP 传输类型（Codex 不支持 SSE）"
        )));
    }
    for app in apps {
        if hostable.contains(app) {
            upsert_server_for_app(*app, id, spec)?;
        } else {
            remove_server_for_app(*app, id)?;
        }
    }
    Ok(())
}

/// Set a server's targets to exactly the requested set (removes from
/// deselected targets). Used by the "本地 MCP" editor. `global` implies all
/// agents, mirroring the install semantics.
pub(super) fn set_targets(
    id: &str,
    spec: &Value,
    global: bool,
    apps: &[McpAppType],
) -> Result<(), McpError> {
    let want: BTreeSet<McpAppType> = if global {
        ASSIGNABLE_APPS
            .into_iter()
            .filter(|app| app_can_host_spec(*app, spec))
            .collect()
    } else {
        let hostable = apps
            .iter()
            .copied()
            .filter(|app| ASSIGNABLE_APPS.contains(app) && app_can_host_spec(*app, spec))
            .collect::<BTreeSet<_>>();
        if hostable.is_empty() {
            return Err(bad(utils::ui_text!(
                "None of the selected agents support this MCP transport (Codex does not support SSE)",
                "所选智能体均不支持此 MCP 传输类型（Codex 不支持 SSE）"
            )));
        }
        hostable
    };
    let mut first_error: Option<McpError> = None;
    for app in ALL_APPS {
        if !ASSIGNABLE_APPS.contains(&app) {
            continue;
        }
        let result = if want.contains(&app) {
            upsert_server_for_app(app, id, spec)
        } else {
            remove_server_for_app(app, id).map(|_| ())
        };
        if let Err(err) = result {
            tracing::warn!(
                app = ?app,
                server_id = id,
                error = %err,
                "failed to sync MCP server config for agent; continuing with remaining agents"
            );
            if first_error.is_none() {
                first_error = Some(err);
            }
        }
    }
    if let Some(err) = first_error {
        return Err(err);
    }
    Ok(())
}

pub(super) fn uninstall_everywhere(id: &str) -> Result<(), McpError> {
    for app in ALL_APPS {
        remove_server_for_app(app, id)?;
    }
    Ok(())
}

pub(super) fn app_can_host_spec(app: McpAppType, spec: &Value) -> bool {
    if app == McpAppType::ZCode {
        return spec.get("type").and_then(Value::as_str) == Some("stdio");
    }
    let is_sse = spec.get("type").and_then(Value::as_str) == Some("sse");
    !(matches!(
        app,
        McpAppType::Codex
            | McpAppType::DeepseekHarness
            | McpAppType::Kiro
            | McpAppType::Trae
            | McpAppType::CommandCode
            | McpAppType::MuseCode
    ) && is_sse)
}

pub(super) fn targets_are_global(spec: &Value, apps: &BTreeSet<McpAppType>) -> bool {
    ASSIGNABLE_APPS
        .into_iter()
        .filter(|app| app_can_host_spec(*app, spec))
        .all(|app| apps.contains(&app))
}

pub(super) fn installed_server_ids() -> BTreeSet<String> {
    scan_local_servers()
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.id.to_ascii_lowercase())
        .collect()
}

pub async fn scan_local() -> Result<Vec<LocalMcpServer>, McpError> {
    scan_local_servers_with_tools().await
}

pub async fn upsert_local_server(
    server_id: String,
    spec: Value,
    global: bool,
    apps: Vec<McpAppType>,
) -> Result<Vec<LocalMcpServer>, McpError> {
    if server_id.trim().is_empty() {
        return Err(bad(utils::ui_text!(
            "Server ID cannot be empty",
            "服务器 ID 不能为空"
        )));
    }
    if !global && apps.is_empty() {
        return Err(bad(utils::ui_text!(
            "Select at least one target app (or enable global access)",
            "请至少选择一个目标应用（或勾选全局）"
        )));
    }
    let canonical = canonicalize_spec(&spec, "local MCP save")?;
    set_targets(server_id.trim(), &canonical, global, &apps)?;
    scan_local_servers_with_tools().await
}

pub async fn uninstall_server(server_id: String) -> Result<Vec<LocalMcpServer>, McpError> {
    uninstall_everywhere(&server_id)?;
    scan_local_servers_with_tools().await
}

/// Best-effort removal of retired or pre-rename server IDs across every
/// supported native agent configuration without aborting if any single app's
/// config file is missing or malformed.
pub fn uninstall_servers_best_effort(server_ids: &[&str]) -> Vec<String> {
    uninstall_servers_for_apps_best_effort(&ALL_APPS, server_ids)
}

pub(super) fn uninstall_servers_for_apps_best_effort(
    apps: &[McpAppType],
    server_ids: &[&str],
) -> Vec<String> {
    let mut removed = Vec::new();
    for &app in apps {
        let mut candidates = server_ids
            .iter()
            .map(|id| (*id).to_string())
            .collect::<Vec<_>>();
        if let Ok(existing) = read_servers_for_app(app) {
            for existing_id in existing.keys() {
                if server_ids
                    .iter()
                    .any(|target| target.eq_ignore_ascii_case(existing_id))
                    && !candidates.iter().any(|candidate| candidate == existing_id)
                {
                    candidates.push(existing_id.clone());
                }
            }
        }
        for id in candidates {
            match remove_server_for_app(app, &id) {
                Ok(true) => {
                    if !removed.iter().any(|existing| existing == &id) {
                        removed.push(id);
                    }
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(
                        mcp_server_id = %id,
                        ?app,
                        %error,
                        "best-effort retired MCP removal failed"
                    );
                }
            }
        }
    }
    removed
}
