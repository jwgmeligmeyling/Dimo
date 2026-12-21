use std::{path::PathBuf, sync::Arc};

use agents::{
    AgentId, OfficialRegistryHttpFetcher, REGISTRY_REFRESH_TIMEOUT, RegistryCache,
    RegistryCacheFreshness, RegistrySnapshotClient, SystemClock, apply_component_versions,
};
use api_types::{
    AgentOperationKind, AgentOperationReceipt, AgentOperationStatus, UserAgentDefinitionRequest,
};
use application::ApplicationError;
use chrono::Utc;
use db::models::agent_management::NewInstallationOperation;
use serde::Deserialize;
use serde_json::{Value, json};
use services::services::{
    agent_management::AgentManagementApplicationService, agent_registry::AgentRegistrySnapshotStore,
};

use super::{
    AgentIdArgs, host_instance_id,
    operations::{
        ActiveOperationGuard, cancel_host_agent_operation, emit_host_agent_operation,
        operation_kind_key, register_active_operation_handle,
    },
    parse_payload,
};
use crate::{
    domains::{ServerApplicationDomains, internal_error, parse, serialize},
    plan_host_agent_install,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentReorderArgs {
    agent_ids: Vec<AgentId>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AgentInstallVersionArgs {
    pub(super) agent_id: AgentId,
    pub(super) version: Option<String>,
    pub(super) runtime_version: Option<String>,
    pub(super) acp_version: Option<String>,
}

impl ServerApplicationDomains {
    fn management(&self) -> AgentManagementApplicationService {
        AgentManagementApplicationService::new(self.surface_host_store().cloned_pool())
    }

    pub(super) async fn agent_registry_view(&self) -> Result<Value, ApplicationError> {
        serialize(
            self.management()
                .registry_view(RegistryCacheFreshness::Fresh, None)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn agent_management_check_update(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: crate::host::management::CheckUpdateArgs = parse(args)?;
        let (freshness, _) = self
            .refresh_registry_snapshot(args.force.unwrap_or(false))
            .await?;
        let store = self.surface_host_store();
        serialize(crate::host::management::check_update(store.pool(), args, freshness).await?)
    }

    pub(super) async fn agent_registry_refresh(&self) -> Result<Value, ApplicationError> {
        let (freshness, refresh_error) = self.refresh_registry_snapshot(true).await?;
        serialize(
            self.management()
                .registry_view(freshness, refresh_error)
                .await
                .map_err(internal_error)?,
        )
    }

    async fn refresh_registry_snapshot(
        &self,
        force: bool,
    ) -> Result<(RegistryCacheFreshness, Option<String>), ApplicationError> {
        let store = AgentRegistrySnapshotStore::new(
            self.surface_host_store().registry_snapshot_repository(),
        );
        let mut cache = store
            .load()
            .await
            .map_err(internal_error)?
            .map(RegistryCache::from_snapshot)
            .unwrap_or_default();
        let cached_freshness = cache
            .snapshot()
            .map(|snapshot| {
                if Utc::now().signed_duration_since(snapshot.fetched_at)
                    <= chrono::Duration::hours(24)
                {
                    RegistryCacheFreshness::Fresh
                } else {
                    RegistryCacheFreshness::Stale
                }
            })
            .unwrap_or(RegistryCacheFreshness::Empty);
        if !force && cached_freshness == RegistryCacheFreshness::Fresh {
            return Ok((cached_freshness, None));
        }
        let client = RegistrySnapshotClient::new(
            Arc::new(OfficialRegistryHttpFetcher::default()),
            Arc::new(SystemClock),
        );
        let (freshness, refresh_error, should_save) = match tokio::time::timeout(
            REGISTRY_REFRESH_TIMEOUT,
            client.refresh(&mut cache),
        )
        .await
        {
            Ok(view) => {
                let should_save = view.refresh_error.is_none();
                (view.freshness, view.refresh_error, should_save)
            }
            Err(_) => (
                cached_freshness,
                Some(format!(
                    "Registry refresh timed out after {} seconds",
                    REGISTRY_REFRESH_TIMEOUT.as_secs()
                )),
                false,
            ),
        };
        if should_save && let Some(snapshot) = cache.snapshot() {
            store.save(snapshot).await.map_err(internal_error)?;
        }
        Ok((freshness, refresh_error))
    }

    pub(super) async fn agent_registry_add_and_install(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentIdArgs = parse(args)?;
        self.management()
            .add(args.agent_id.clone())
            .await
            .map_err(internal_error)?;
        self.queue_host_agent_install(
            AgentInstallVersionArgs {
                agent_id: args.agent_id,
                version: None,
                runtime_version: None,
                acp_version: None,
            },
            AgentOperationKind::Install,
        )
        .await
    }

    pub(super) async fn agent_user_definition_add(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let request: UserAgentDefinitionRequest = parse_payload(args)?;
        let view = self
            .management()
            .add_user_definition(request)
            .await
            .map_err(internal_error)?;
        serialize(view)
    }

    pub(super) async fn agent_user_definition_detail(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentIdArgs = parse(args)?;
        let view = self
            .management()
            .user_definition_view(&args.agent_id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found("user agent definition not found"))?;
        serialize(view)
    }

    pub(super) async fn agent_user_definition_update(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let request: UserAgentDefinitionRequest = parse_payload(args)?;
        serialize(
            self.management()
                .update_user_definition(request)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn agent_management_reorder(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentReorderArgs = parse(args)?;
        self.surface_host_store()
            .reorder_agent_memberships(&args.agent_ids)
            .await
            .map_err(internal_error)?;
        self.events
            .emit("agent-management-snapshot-invalidated", json!({}));
        serialize(self.management().list().await.map_err(internal_error)?)
    }

    pub(super) async fn agent_management_install(
        &self,
        args: Value,
        kind: AgentOperationKind,
    ) -> Result<Value, ApplicationError> {
        let args: AgentInstallVersionArgs = parse(args)?;
        self.queue_host_agent_install(args, kind).await
    }

    async fn queue_host_agent_install(
        &self,
        args: AgentInstallVersionArgs,
        kind: AgentOperationKind,
    ) -> Result<Value, ApplicationError> {
        let agent_id = args.agent_id;
        let store = self.surface_host_store();
        let mut plan = match plan_host_agent_install(store.pool(), agent_id.as_str()).await {
            Ok(plan) => plan,
            Err(error) => {
                if agent_id.as_str() == "kiro"
                    && error.to_string().contains("does not support platform")
                {
                    return Err(ApplicationError::bad_request(utils::ui_text!(
                        "Kiro CLI is distributed through the official installer on this system (https://kiro.dev/docs/getting-started/installation/). Install kiro-cli, then click Check now.",
                        "Kiro CLI 在当前系统通过官方安装器分发（https://kiro.dev/docs/getting-started/installation/），请先安装 kiro-cli 后点击立即检查。"
                    )));
                }
                return Err(ApplicationError::bad_request(error.to_string()));
            }
        };
        let runtime = args
            .runtime_version
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let acp = args
            .acp_version
            .or(args.version)
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        if runtime.is_some() || acp.is_some() {
            apply_component_versions(&mut plan, runtime, acp.as_deref())
                .map_err(ApplicationError::bad_request)?;
        }
        let frozen_plan_json = serde_json::to_string(&plan).map_err(internal_error)?;
        let operation = store
            .enqueue_installation_operation(NewInstallationOperation {
                agent_id: agent_id.clone(),
                kind: operation_kind_key(kind).to_string(),
                frozen_plan_json,
                host_instance_id: host_instance_id().to_string(),
                resource_claims: Vec::new(),
                staging_path: None,
            })
            .await
            .map_err(|error| {
                if error.to_string().contains("UNIQUE constraint failed") {
                    ApplicationError::conflict(utils::ui_text!(
                        "This agent already has a management operation in progress",
                        "Agent 已有正在执行的管理操作"
                    ))
                } else {
                    internal_error(error)
                }
            })?;
        let operation_id = operation.id.to_string();
        let receipt = AgentOperationReceipt {
            operation_id: operation_id.clone(),
            agent_id: agent_id.clone(),
            kind,
            status: AgentOperationStatus::Queued,
        };
        emit_host_agent_operation(
            &self.events,
            &agent_id,
            &operation_id,
            kind,
            AgentOperationStatus::Queued,
            Some(5),
            Some(format!(
                "$ dimo agent {} {}",
                operation_kind_key(kind),
                agent_id.as_str()
            )),
        );
        let data_dir = utils::assets::host_data_dir();
        let events = self.events.clone();
        let plan_for_install = plan.clone();
        let operation_uuid = operation.id;
        let task_handle = tokio::spawn(async move {
            let _guard = ActiveOperationGuard(operation_uuid);
            crate::host::events::bind_host_events(events.clone(), async move {
                let _ = store
                    .mark_installation_operation_running(operation_uuid, host_instance_id())
                    .await;
                let progress_events = events.clone();
                let progress_agent_id = agent_id.clone();
                let progress_operation_id = operation_id.clone();
                let result = crate::agent_install::install_resolved_plan_with_progress(
                    store.pool(),
                    &data_dir,
                    &plan_for_install,
                    |percent, message| {
                        emit_host_agent_operation(
                            &progress_events,
                            &progress_agent_id,
                            &progress_operation_id,
                            kind,
                            AgentOperationStatus::Running,
                            Some(percent),
                            Some(message.to_string()),
                        );
                    },
                )
                .await;
                let still_active = matches!(
                    store.find_installation_operation(operation_uuid).await,
                    Ok(Some(current)) if matches!(current.status.as_str(), "queued" | "running")
                );
                if !still_active {
                    return;
                }
                match result {
                    Ok(()) => {
                        let _ = crate::host::management::persist_observed_authentication(
                            store.pool(),
                            &agent_id,
                        )
                        .await;
                        let _ = store
                            .finish_installation_operation(operation_uuid, "succeeded")
                            .await;
                        let _ = store
                            .complete_installation_operation_succeeded(
                                agent_id.as_str(),
                                &operation_id,
                            )
                            .await;
                        emit_host_agent_operation(
                            &events,
                            &agent_id,
                            &operation_id,
                            kind,
                            AgentOperationStatus::Succeeded,
                            Some(100),
                            Some(utils::ui_text!("ACP installation complete", "ACP 安装完成")),
                        );
                    }
                    Err(error) => {
                        tracing::error!(
                            agent_id = agent_id.as_str(),
                            operation_id = operation_id.as_str(),
                            %error,
                            "Host ACP install failed"
                        );
                        let _ = store
                            .finish_installation_operation(operation_uuid, "failed")
                            .await;
                        let _ = store
                            .complete_installation_operation_failed(
                                agent_id.as_str(),
                                &operation_id,
                            )
                            .await;
                        emit_host_agent_operation(
                            &events,
                            &agent_id,
                            &operation_id,
                            kind,
                            AgentOperationStatus::Failed,
                            None,
                            Some(error.to_string()),
                        );
                    }
                }
                events.emit(
                    "agent-management-snapshot-invalidated",
                    json!({ "agentId": agent_id }),
                );
            })
            .await;
        });
        register_active_operation_handle(operation_uuid, task_handle.abort_handle());
        serialize(receipt)
    }

    pub(super) async fn agent_management_uninstall(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct AgentUninstallArgs {
            #[serde(alias = "agent_id")]
            agent_id: AgentId,
            #[serde(default, alias = "clear_data")]
            clear_data: bool,
        }
        let args: AgentUninstallArgs = parse(args)?;
        let store = self.surface_host_store();
        let active_operation = store
            .find_active_installation_operation_kind(args.agent_id.as_str())
            .await
            .map_err(internal_error)?;
        if active_operation.is_some() {
            return Err(ApplicationError::conflict(utils::ui_text!(
                "This agent already has a management operation in progress",
                "Agent 已有正在执行的管理操作"
            )));
        }

        // Only remove ACP adapter executables/shims; never delete the user's
        // local CLI runtime (`agent_runtime` / `combined_runtime`).
        let acp_paths = store
            .list_acp_adapter_component_paths(args.agent_id.as_str())
            .await
            .map_err(internal_error)?;
        for raw_path in acp_paths {
            let path = PathBuf::from(&raw_path);
            let _ = tokio::fs::remove_file(&path).await;
            if let (Some(parent), Some(stem)) =
                (path.parent(), path.file_stem().and_then(|s| s.to_str()))
            {
                for ext in ["", ".cmd", ".ps1", ".exe"] {
                    let sibling = parent.join(format!("{stem}{ext}"));
                    if sibling != path {
                        let _ = tokio::fs::remove_file(&sibling).await;
                    }
                }
            }
        }

        store
            .clear_uninstalled_agent_state(args.agent_id.as_str(), args.clear_data)
            .await
            .map_err(internal_error)?;

        if args.clear_data {
            let agent_data_dir = utils::assets::host_data_dir()
                .join("agents")
                .join(args.agent_id.as_str());
            let _ = tokio::fs::remove_dir_all(agent_data_dir).await;
        }

        self.events.emit(
            "agent-management-snapshot-invalidated",
            json!({ "agentId": args.agent_id }),
        );
        serialize(self.management().list().await.map_err(internal_error)?)
    }

    pub(super) async fn agent_management_remove(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentIdArgs = parse(args)?;
        self.surface_host_store()
            .delete_non_builtin_agent_membership(args.agent_id.as_str())
            .await
            .map_err(internal_error)?;
        self.events.emit(
            "agent-management-snapshot-invalidated",
            json!({ "agentId": args.agent_id }),
        );
        serialize(self.management().list().await.map_err(internal_error)?)
    }

    pub(super) async fn agent_management_rollback(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentIdArgs = parse(args)?;
        let store = self.surface_host_store();
        let installation = store
            .find_installation_rollback_state(args.agent_id.as_str())
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found(format!("agent {}", args.agent_id)))?;
        if installation.active_operation.is_some() {
            return Err(ApplicationError::conflict(utils::ui_text!(
                "This agent already has a management operation in progress",
                "Agent 已有正在执行的管理操作"
            )));
        }
        if installation.rollback_lock_id.is_none() {
            return Err(ApplicationError::bad_request(utils::ui_text!(
                "This agent has no previous version to roll back to",
                "Agent 没有可回滚的上一版本"
            )));
        }
        let changed = store
            .swap_installation_rollback_lock(args.agent_id.as_str())
            .await
            .map_err(internal_error)?;
        if changed == 0 {
            return Err(ApplicationError::conflict(utils::ui_text!(
                "Rollback could not be applied to the installation record",
                "回滚未能应用到安装记录"
            )));
        }
        self.events.emit(
            "agent-management-snapshot-invalidated",
            json!({ "agentId": args.agent_id }),
        );
        self.agent_management_detail_value(json!({ "agentId": args.agent_id.to_string() }))
            .await
    }

    pub(super) async fn agent_management_cancel_operation(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let store = self.surface_host_store();
        cancel_host_agent_operation(&store, &self.events, args).await
    }

    async fn agent_management_detail_value(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: AgentIdArgs = parse(args)?;
        let view = self
            .management()
            .list()
            .await
            .map_err(internal_error)?
            .into_iter()
            .find(|view| view.agent_id == args.agent_id)
            .ok_or_else(|| ApplicationError::not_found("agent not found"))?;
        serialize(view)
    }

    pub(super) async fn agent_model_provider_mutated(
        &self,
        (agent_id, instance_id, view): (AgentId, Option<String>, Value),
        message: &'static str,
    ) -> Result<Value, ApplicationError> {
        self.after_agent_native_model_change(&agent_id, instance_id.as_deref(), message)
            .await;
        Ok(view)
    }

    pub(super) async fn after_agent_native_model_change(
        &self,
        agent_id: &AgentId,
        instance_id: Option<&str>,
        message: &'static str,
    ) {
        let store = self.surface_host_store();
        crate::host::management::sync_catalog_after_explicit_change(
            store.pool(),
            Some(&self.conversations.agent_runtime),
            agent_id,
            instance_id,
            message,
            crate::host::management::ExplicitCatalogSyncAction::InvalidateAndRefreshIfReady,
        )
        .await;
    }

    pub(super) async fn agent_environment(&self, args: Value) -> Result<Value, ApplicationError> {
        let store = self.surface_host_store();
        crate::host::management::dispatch_environment(store.pool(), args).await
    }

    pub(super) async fn agent_environment_write(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let instance_id =
            crate::host::management::instance_scope::extract_provider_instance_id(&args);
        let store = self.surface_host_store();
        let (agent_id, view) =
            crate::host::management::dispatch_environment_write(store.pool(), args).await?;
        if instance_id.is_none() {
            let _ =
                crate::host::management::persist_observed_authentication(store.pool(), &agent_id)
                    .await;
        }
        self.after_agent_native_model_change(
            &agent_id,
            instance_id.as_deref(),
            utils::ui_locale::UiLocale::current().pick(
                "Agent environment variables changed",
                "Agent 环境变量已更改",
            ),
        )
        .await;
        Ok(view)
    }

    pub(super) async fn agent_auth_mode(&self, args: Value) -> Result<Value, ApplicationError> {
        let store = self.surface_host_store();
        crate::host::management::dispatch_auth_mode(store.pool(), args).await
    }

    pub(super) async fn agent_auth_mode_set(&self, args: Value) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct AuthModeSetArgs {
            agent_id: AgentId,
        }
        let instance_id =
            crate::host::management::instance_scope::extract_provider_instance_id(&args);
        let preview: AuthModeSetArgs = parse(args.clone())?;
        let store = self.surface_host_store();
        let view = crate::host::management::dispatch_auth_mode_set(store.pool(), args).await?;
        self.after_agent_native_model_change(
            &preview.agent_id,
            instance_id.as_deref(),
            utils::ui_locale::UiLocale::current()
                .pick("Agent authentication mode changed", "Agent 鉴权模式已更改"),
        )
        .await;
        Ok(view)
    }

    pub(super) async fn dispatch_opencode_provider_mutation(
        &self,
        raw_agent_id: Option<AgentId>,
        view: Value,
    ) -> Result<Value, ApplicationError> {
        let agent_id = match raw_agent_id {
            Some(id) => id,
            None => AgentId::parse("opencode").map_err(internal_error)?,
        };
        let store = self.surface_host_store();
        let _ =
            crate::host::management::persist_observed_authentication(store.pool(), &agent_id).await;
        self.after_agent_native_model_change(
            &agent_id,
            None,
            utils::ui_locale::UiLocale::current()
                .pick("OpenCode provider changed", "OpenCode Provider 已更改"),
        )
        .await;
        Ok(view)
    }
}
