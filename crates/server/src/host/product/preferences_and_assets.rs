use std::path::Path;

use agents::{AgentId, terminal::agent_terminal_registry};
use application::ApplicationError;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use db::models::workspace_host_store::WorkspaceHostStore;
use serde::Deserialize;
use serde_json::{Value, json};
use services::services::{
    agent_plan_usage::AgentPlanUsageApplicationService,
    settings_store::{merge_object_section, read_section},
    worktree_settings::{load_project_settings, save_project_settings},
};
use uuid::Uuid;

use super::parse_payload_or_value;
use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentIdArgs {
    agent_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadBinaryAssetArgs {
    path: String,
    #[serde(default, alias = "max_bytes")]
    max_bytes: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreferencesArgs {
    #[serde(default)]
    preferences: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectSettingsArgs {
    project_id: Uuid,
    #[serde(default)]
    settings: Option<Value>,
}

impl ServerApplicationDomains {
    pub(super) async fn agent_list_live_terminals(&self) -> Result<Value, ApplicationError> {
        let terminals = agent_terminal_registry().list_live().await;
        serialize(
            terminals
                .into_iter()
                .map(|item| {
                    json!({
                        "terminalId": item.terminal_id.to_string(),
                        "agentSessionId": item.agent_session_id.to_string(),
                        "command": item.command,
                        "args": item.args,
                        "cwd": item.cwd.and_then(|path| path.to_str().map(str::to_string)),
                    })
                })
                .collect::<Vec<_>>(),
        )
    }

    pub(super) async fn agent_plan_usage(&self, args: Value) -> Result<Value, ApplicationError> {
        let store = self.workspace_host_store();
        read_agent_plan_usage(Some(&store), args).await
    }

    pub(super) async fn frontend_preferences_get(&self) -> Result<Value, ApplicationError> {
        let prefs: serde_json::Map<String, Value> =
            read_section(&utils::assets::settings_path(), "frontend")
                .await
                .map_err(internal_error)?
                .unwrap_or_default();
        serialize(prefs)
    }

    pub(super) async fn frontend_preferences_update(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: PreferencesArgs = parse(args)?;
        let touches_account_connectivity = args.preferences.keys().any(|key| {
            matches!(
                key.as_str(),
                "__account_token_v1" | "__account_owner_v1" | "__same_account_auto_connect_v1"
            )
        });
        let stored = merge_object_section(
            &utils::assets::settings_path(),
            "frontend",
            args.preferences.into_iter().collect(),
        )
        .await
        .map_err(internal_error)?;
        if crate::desktop::settings_watcher::refresh_ui_language() {
            let domains = self.clone();
            tokio::spawn(async move { domains.refresh_localized_skills().await });
        }
        if touches_account_connectivity {
            crate::host::connectivity::account_daemon::notify_connectivity_changed();
        }
        serialize(stored)
    }

    pub(super) async fn project_worktree_settings_get(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: ProjectSettingsArgs = parse(args)?;
        serialize(
            load_project_settings(self.deployment.settings_path(), args.project_id)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn project_worktree_settings_update(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: ProjectSettingsArgs = parse(args)?;
        let settings = args
            .settings
            .ok_or_else(|| ApplicationError::bad_request("settings required"))?;
        let settings = serde_json::from_value(settings)
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        serialize(
            save_project_settings(self.deployment.settings_path(), args.project_id, settings)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn read_binary_asset(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ReadBinaryAssetArgs = parse(args)?;
        let path = self.existing_local_file(&args.path).await?;
        read_binary_asset_bounded(&path, args.max_bytes).await
    }
}

pub(super) async fn read_agent_plan_usage(
    store: Option<&WorkspaceHostStore>,
    args: Value,
) -> Result<Value, ApplicationError> {
    let args: AgentIdArgs = parse_payload_or_value(args)?;
    let agent_id = AgentId::parse(&args.agent_id)
        .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
    let result = match store {
        Some(store) => {
            AgentPlanUsageApplicationService::read_with_pool(store.pool(), &agent_id).await
        }
        None => AgentPlanUsageApplicationService::read(&agent_id).await,
    };
    serialize(result)
}

pub(super) async fn read_binary_asset_bounded(
    path: &Path,
    max_bytes: Option<u64>,
) -> Result<Value, ApplicationError> {
    use tokio::io::AsyncReadExt;

    let metadata = tokio::fs::metadata(path).await.map_err(internal_error)?;
    let size_bytes = metadata.len();
    let mime_type = mime_type_for_path(path);
    if let Some(max_bytes) = max_bytes {
        if size_bytes > max_bytes {
            return Ok(json!({
                "data_base64": "",
                "base64": "",
                "mime_type": mime_type,
                "size_bytes": size_bytes,
                "too_large": true,
            }));
        }
        let file = tokio::fs::File::open(path).await.map_err(internal_error)?;
        let limit = max_bytes.saturating_add(1);
        let mut bytes = Vec::with_capacity(size_bytes.min(max_bytes) as usize);
        file.take(limit)
            .read_to_end(&mut bytes)
            .await
            .map_err(internal_error)?;
        if bytes.len() as u64 > max_bytes {
            return Ok(json!({
                "data_base64": "",
                "base64": "",
                "mime_type": mime_type,
                "size_bytes": size_bytes.max(bytes.len() as u64),
                "too_large": true,
            }));
        }
        let encoded = BASE64.encode(&bytes);
        return Ok(json!({
            "data_base64": encoded,
            "base64": encoded,
            "mime_type": mime_type,
            "size_bytes": bytes.len() as u64,
            "too_large": false,
        }));
    }
    let bytes = tokio::fs::read(path).await.map_err(internal_error)?;
    let encoded = BASE64.encode(&bytes);
    Ok(json!({
        "data_base64": encoded,
        "base64": encoded,
        "mime_type": mime_type,
        "size_bytes": size_bytes,
        "too_large": false,
    }))
}

fn mime_type_for_path(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "tif" | "tiff" => "image/tiff",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}
