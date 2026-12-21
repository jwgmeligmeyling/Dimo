use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

use agents::AgentId;
use api_types::{
    AgentOperationEvent, AgentOperationKind, AgentOperationReceipt, AgentOperationStatus,
};
use application::ApplicationError;
use db::models::surface_host_store::SurfaceHostStore;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domains::{internal_error, parse, serialize};

pub(super) fn emit_host_agent_operation(
    events: &crate::host::events::HostEventBus,
    agent_id: &AgentId,
    operation_id: &str,
    kind: AgentOperationKind,
    status: AgentOperationStatus,
    progress_percent: Option<u8>,
    message: Option<String>,
) {
    let sequence = u32::try_from(events.current_sequence().max(0) + 1).unwrap_or(u32::MAX);
    events.emit(
        "agent-management-event",
        AgentOperationEvent {
            sequence,
            agent_id: agent_id.clone(),
            operation_id: operation_id.to_string(),
            kind,
            status,
            progress_percent,
            message,
        },
    );
}

static HOST_INSTANCE_ID: OnceLock<String> = OnceLock::new();
static ACTIVE_AGENT_OPERATIONS: OnceLock<Mutex<HashMap<Uuid, tokio::task::AbortHandle>>> =
    OnceLock::new();

pub(crate) fn host_instance_id() -> &'static str {
    HOST_INSTANCE_ID
        .get_or_init(|| Uuid::new_v4().to_string())
        .as_str()
}

fn active_agent_operations() -> &'static Mutex<HashMap<Uuid, tokio::task::AbortHandle>> {
    ACTIVE_AGENT_OPERATIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn register_active_operation_handle(
    operation_id: Uuid,
    handle: tokio::task::AbortHandle,
) {
    if let Ok(mut map) = active_agent_operations().lock() {
        map.insert(operation_id, handle);
    }
}

fn remove_active_operation_handle(operation_id: Uuid) {
    if let Ok(mut map) = active_agent_operations().lock() {
        map.remove(&operation_id);
    }
}

fn abort_active_operation_handle(operation_id: Uuid) {
    let handle = active_agent_operations()
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&operation_id));
    if let Some(handle) = handle {
        handle.abort();
    }
}

pub(super) struct ActiveOperationGuard(pub(super) Uuid);

impl Drop for ActiveOperationGuard {
    fn drop(&mut self) {
        remove_active_operation_handle(self.0);
    }
}

pub(crate) async fn recover_interrupted_agent_operations(pool: &db::DbPool) {
    let store = SurfaceHostStore::from_pool(pool);
    let recovered = match store
        .recover_interrupted_operations(host_instance_id())
        .await
    {
        Ok(recovered) => recovered,
        Err(error) => {
            tracing::error!(%error, "failed to recover interrupted Agent operations");
            return;
        }
    };
    let Some(home) = dirs::home_dir() else {
        return;
    };
    let managed_artifacts_dir =
        utils::path::managed_artifacts_directory(&home, &utils::assets::host_data_dir());
    for operation_id in recovered {
        let Ok(Some(operation)) = store.find_installation_operation(operation_id).await else {
            continue;
        };
        let Some(staging_path) = operation.staging_path.map(PathBuf::from) else {
            continue;
        };
        let agents_root = managed_artifacts_dir.join("agents");
        let root = agents_root.join(operation.agent_id.as_str());
        if root.parent() != Some(agents_root.as_path()) {
            continue;
        }
        let is_staging = staging_path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(".staging-"));
        if !(staging_path.is_absolute() && staging_path.starts_with(&root) && is_staging) {
            continue;
        }
        let lock_references = store
            .list_install_component_paths(operation.agent_id.as_str())
            .await
            .unwrap_or_default()
            .into_iter()
            .any(|path| PathBuf::from(path).starts_with(&staging_path));
        if lock_references {
            continue;
        }
        let _ = tokio::fs::remove_dir_all(&staging_path).await;
    }
}

pub(super) fn operation_kind_key(kind: AgentOperationKind) -> &'static str {
    match kind {
        AgentOperationKind::Install => "install",
        AgentOperationKind::Update => "update",
        AgentOperationKind::Repair => "repair",
        AgentOperationKind::Rollback => "rollback",
        AgentOperationKind::Uninstall => "uninstall",
        AgentOperationKind::Remove => "remove",
        AgentOperationKind::Check => "check",
    }
}

fn parse_operation_kind(value: &str) -> Option<AgentOperationKind> {
    match value {
        "install" => Some(AgentOperationKind::Install),
        "update" => Some(AgentOperationKind::Update),
        "repair" => Some(AgentOperationKind::Repair),
        "rollback" => Some(AgentOperationKind::Rollback),
        "uninstall" => Some(AgentOperationKind::Uninstall),
        "remove" => Some(AgentOperationKind::Remove),
        "check" => Some(AgentOperationKind::Check),
        _ => None,
    }
}

pub(super) async fn cancel_host_agent_operation(
    store: &SurfaceHostStore,
    events: &crate::host::events::HostEventBus,
    args: Value,
) -> Result<Value, ApplicationError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CancelArgs {
        #[serde(alias = "agent_id")]
        agent_id: AgentId,
        #[serde(default, alias = "operation_id")]
        operation_id: String,
    }
    let args: CancelArgs = parse(args)?;
    let operation = if let Ok(id) = Uuid::parse_str(&args.operation_id) {
        store
            .find_installation_operation(id)
            .await
            .map_err(internal_error)?
    } else {
        None
    };
    let operation = match operation {
        Some(operation) if operation.agent_id == args.agent_id => Some(operation),
        _ => store
            .find_active_installation_operation(&args.agent_id)
            .await
            .map_err(internal_error)?,
    };
    let (operation_id, kind, status) = if let Some(operation) = operation {
        let kind = parse_operation_kind(&operation.kind).ok_or_else(|| {
            ApplicationError::conflict(utils::ui_text!(
                "Invalid persisted management operation type",
                "持久化管理操作类型无效"
            ))
        })?;
        let status = if matches!(operation.status.as_str(), "queued" | "running") {
            abort_active_operation_handle(operation.id);
            store
                .finish_installation_operation(operation.id, "cancelled")
                .await
                .map_err(internal_error)?;
            AgentOperationStatus::Canceled
        } else {
            match operation.status.as_str() {
                "succeeded" => AgentOperationStatus::Succeeded,
                "failed" => AgentOperationStatus::Failed,
                "cancelled" => AgentOperationStatus::Canceled,
                "interrupted" => AgentOperationStatus::Interrupted,
                _ => AgentOperationStatus::Failed,
            }
        };
        store
            .clear_cancelled_installation_operation(
                args.agent_id.as_str(),
                &operation.id.to_string(),
            )
            .await
            .map_err(internal_error)?;
        (operation.id.to_string(), kind, status)
    } else {
        let stale = store
            .find_installation_active_operation(args.agent_id.as_str())
            .await
            .map_err(internal_error)?;
        let Some(stale) = stale else {
            return Err(ApplicationError::not_found(utils::ui_text!(
                "Agent `{}` has no management operation to cancel",
                "Agent `{}` 没有可取消的管理操作",
                args.agent_id
            )));
        };
        let Some(active_kind) = stale.active_operation else {
            return Err(ApplicationError::not_found(utils::ui_text!(
                "Agent `{}` has no management operation to cancel",
                "Agent `{}` 没有可取消的管理操作",
                args.agent_id
            )));
        };
        let active_operation_id = stale.active_operation_id;
        if let Some(id) = active_operation_id
            .as_deref()
            .and_then(|raw| Uuid::parse_str(raw).ok())
        {
            abort_active_operation_handle(id);
            let _ = store.finish_installation_operation(id, "cancelled").await;
        }
        store
            .clear_stale_installation_operation(args.agent_id.as_str())
            .await
            .map_err(internal_error)?;
        let kind = parse_operation_kind(&active_kind).unwrap_or(AgentOperationKind::Update);
        (
            active_operation_id.unwrap_or_else(|| Uuid::new_v4().to_string()),
            kind,
            AgentOperationStatus::Canceled,
        )
    };
    let receipt = AgentOperationReceipt {
        operation_id: operation_id.clone(),
        agent_id: args.agent_id.clone(),
        kind,
        status,
    };
    emit_host_agent_operation(
        events,
        &args.agent_id,
        &operation_id,
        kind,
        status,
        None,
        (status == AgentOperationStatus::Canceled)
            .then(|| utils::ui_text!("Operation canceled", "操作已取消")),
    );
    events.emit(
        "agent-management-snapshot-invalidated",
        json!({ "agentId": args.agent_id }),
    );
    serialize(receipt)
}
