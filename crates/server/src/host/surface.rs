mod agent_management;
mod agent_runtime;
mod local_history;
mod operations;
mod plugin_commands;
#[cfg(test)]
mod tests;

use agents::AgentId;
use api_types::AgentOperationKind;
use application::{ApplicationError, DomainCommand};
use db::models::surface_host_store::SurfaceHostStore;
pub(crate) use operations::{host_instance_id, recover_interrupted_agent_operations};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use services::services::chat_delivery::save_channel_token;
use uuid::Uuid;

use crate::{
    domains::{ServerApplicationDomains, internal_error, parse, serialize},
    weixin_check_qrcode, weixin_get_qrcode,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentIdArgs {
    agent_id: AgentId,
    #[serde(default, alias = "provider_instance_id")]
    provider_instance_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowDebugWorkspaceArgs {
    project_id: Uuid,
    name: String,
    repos: Vec<WorkspaceRepoSpec>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceRepoSpec {
    repo_id: Uuid,
    target_branch: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WeixinCheckArgs {
    #[serde(alias = "channel_id")]
    channel_id: String,
    qrcode: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatLanguageArgs {
    language: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatWebhooksArgs {
    webhooks: Value,
}

fn parse_uuid(field: &str, value: &str) -> Result<Uuid, ApplicationError> {
    Uuid::parse_str(value)
        .map_err(|_| ApplicationError::bad_request(format!("{field} is not a valid UUID")))
}

fn parse_payload<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, ApplicationError> {
    if let Some(payload) = args.get("payload") {
        return parse(payload.clone());
    }
    if let Some(request) = args.get("request") {
        return parse(request.clone());
    }
    parse(args)
}

impl ServerApplicationDomains {
    pub(crate) fn surface_host_store(&self) -> SurfaceHostStore {
        SurfaceHostStore::new(self.db_service())
    }

    pub(crate) async fn surface_command(
        &self,
        command: DomainCommand,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let store = self.surface_host_store();
        match command {
            DomainCommand::AgentConnect => self.agent_connect(args).await,
            DomainCommand::AgentPrepareSession => self.agent_prepare_session(args).await,
            DomainCommand::AgentNewSession => self.agent_new_session(args).await,
            DomainCommand::AgentResumeSession => self.agent_resume_session(args).await,
            DomainCommand::AgentSendPrompt => self.agent_send_prompt(args).await,
            DomainCommand::AgentCancelPrompt => self.agent_cancel_prompt(args).await,
            DomainCommand::AgentDisconnect => self.agent_disconnect(args).await,
            DomainCommand::AgentRespondPermission => self.agent_respond_permission(args).await,
            DomainCommand::AgentRuntimeSnapshot => {
                serialize(self.conversations.agent_runtime.snapshot().await)
            }
            DomainCommand::AgentConnectionSnapshot => self.agent_connection_snapshot(args).await,
            DomainCommand::AgentLoadSession => self.agent_load_session(args).await,
            DomainCommand::AgentListSessionCommands => self.agent_list_session_commands(args).await,
            DomainCommand::AgentDiscardPreparedSession => {
                self.agent_discard_prepared_session(args).await
            }
            DomainCommand::AgentSetPreparedSessionMode => {
                self.agent_set_prepared_session_mode(args).await
            }
            DomainCommand::AgentSetPreparedSessionConfig => {
                self.agent_set_prepared_session_config(args).await
            }
            DomainCommand::AgentListRemoteSessions => self.agent_list_remote_sessions(args).await,
            DomainCommand::AgentDeleteRemoteSession => self.agent_delete_remote_session(args).await,
            DomainCommand::AgentImportRemoteSession => self.agent_import_remote_session(args).await,
            DomainCommand::AgentResetToCheckpoint => self.agent_reset_to_checkpoint(args).await,
            DomainCommand::AgentListLocalHistory => self.agent_list_local_history(args).await,
            DomainCommand::AgentDiscoverLocalHistorySources => serialize(
                crate::host::local_history::discover_local_history_sources(store.pool()).await?,
            ),
            DomainCommand::AgentScanLocalHistory => self.agent_scan_local_history(args).await,
            DomainCommand::AgentImportLocalHistory => self.agent_import_local_history(args).await,
            DomainCommand::AgentImportLocalHistoryBatch => {
                self.agent_import_local_history_batch(args).await
            }
            DomainCommand::AgentLocalHistoryImportSnapshot => serialize(
                local_history::local_history_job()
                    .lock()
                    .expect("history job")
                    .snapshot
                    .clone(),
            ),
            DomainCommand::AgentTerminalSnapshot => self.agent_terminal_snapshot(args).await,
            DomainCommand::AgentSessionDefaults => self.agent_session_defaults(args).await,
            DomainCommand::AgentSetSessionDefaults => self.agent_set_session_defaults(args).await,
            DomainCommand::AgentRegistryView => self.agent_registry_view().await,
            DomainCommand::AgentRegistryRefresh => self.agent_registry_refresh().await,
            DomainCommand::AgentRegistryAddAndInstall => {
                self.agent_registry_add_and_install(args).await
            }
            DomainCommand::AgentUserDefinitionAddAndInstall => {
                self.agent_user_definition_add(args).await
            }
            DomainCommand::AgentUserDefinitionDetail => {
                self.agent_user_definition_detail(args).await
            }
            DomainCommand::AgentUserDefinitionUpdate => {
                self.agent_user_definition_update(args).await
            }
            DomainCommand::AgentManagementReorder => self.agent_management_reorder(args).await,
            DomainCommand::AgentManagementInstallVersion => {
                self.agent_management_install(args, AgentOperationKind::Install)
                    .await
            }
            DomainCommand::AgentManagementRepair => {
                self.agent_management_install(args, AgentOperationKind::Repair)
                    .await
            }
            DomainCommand::AgentManagementApplyUpdate => {
                self.agent_management_install(args, AgentOperationKind::Update)
                    .await
            }
            DomainCommand::AgentManagementUninstall => self.agent_management_uninstall(args).await,
            DomainCommand::AgentManagementRemove => self.agent_management_remove(args).await,
            DomainCommand::AgentManagementRollback => self.agent_management_rollback(args).await,
            DomainCommand::AgentManagementCheckUpdate => {
                self.agent_management_check_update(args).await
            }
            DomainCommand::AgentManagementCancelOperation => {
                self.agent_management_cancel_operation(args).await
            }
            DomainCommand::AgentManagementPreflight => {
                super::management::dispatch_preflight(store.pool(), args).await
            }
            DomainCommand::AgentManagementActions => {
                super::management::dispatch_actions(store.pool(), args).await
            }
            DomainCommand::AgentManagementRunAction => {
                super::management::dispatch_run_action(
                    store.pool(),
                    Some(&self.conversations.agent_runtime),
                    args,
                )
                .await
            }
            DomainCommand::AgentManagementAccountFlow => {
                super::management::dispatch_account_flow(
                    store.pool(),
                    Some(&self.conversations.agent_runtime),
                    args,
                )
                .await
            }
            DomainCommand::AgentManagementDiscoveryProgress => {
                super::management::dispatch_discovery_progress(&self.agent_management_runtime).await
            }
            DomainCommand::AgentManagementDiagnostics => {
                super::management::dispatch_diagnostics(store.pool(), args).await
            }
            DomainCommand::AgentManagementEnvironmentDiagnostics => {
                super::management::dispatch_environment_diagnostics(store.pool(), args).await
            }
            DomainCommand::AgentManagementClearDiagnostics => {
                super::management::dispatch_clear_diagnostics(store.pool(), args).await
            }
            DomainCommand::AgentManagementMarkDiagnosticsRead => {
                super::management::dispatch_mark_diagnostics_read(store.pool(), args).await
            }
            DomainCommand::AgentManagementEnvironment => self.agent_environment(args).await,
            DomainCommand::AgentManagementEnvironmentWrite => {
                self.agent_environment_write(args).await
            }
            DomainCommand::AgentManagementConfigRead => {
                super::native_commands::dispatch_native_config_read(store.pool(), args).await
            }
            DomainCommand::AgentManagementConfigWrite => {
                let instance_id =
                    crate::host::management::instance_scope::extract_provider_instance_id(&args);
                let agent_id = extract_optional_agent_id(&args);
                let view =
                    super::native_commands::dispatch_native_config_write(store.pool(), args)
                        .await?;
                if let Some(agent_id) = agent_id {
                    self.after_agent_native_model_change(
                        &agent_id,
                        instance_id.as_deref(),
                        utils::ui_locale::UiLocale::current()
                            .pick("Agent native configuration changed", "Agent 原生配置已更改"),
                    )
                    .await;
                }
                Ok(view)
            }
            DomainCommand::AgentManagementConfigFileWrite => {
                let instance_id =
                    crate::host::management::instance_scope::extract_provider_instance_id(&args);
                let agent_id = extract_optional_agent_id(&args);
                let view =
                    super::native_commands::dispatch_native_config_file_write(store.pool(), args)
                        .await?;
                if let Some(agent_id) = agent_id {
                    self.after_agent_native_model_change(
                        &agent_id,
                        instance_id.as_deref(),
                        utils::ui_locale::UiLocale::current()
                            .pick("Agent configuration file changed", "Agent 配置文件已更改"),
                    )
                    .await;
                }
                Ok(view)
            }
            DomainCommand::AgentAuthMode => self.agent_auth_mode(args).await,
            DomainCommand::AgentAuthModeSet => self.agent_auth_mode_set(args).await,
            DomainCommand::AgentModelProviders => {
                super::native_commands::dispatch_model_providers(store.pool(), args).await
            }
            DomainCommand::AgentModelProviderSave => {
                self.agent_model_provider_mutated(
                    super::native_commands::dispatch_model_provider_save(store.pool(), args)
                        .await?,
                    utils::ui_locale::UiLocale::current()
                        .pick("Model provider changed", "Model Provider 已更改"),
                )
                .await
            }
            DomainCommand::AgentModelProviderDelete => {
                self.agent_model_provider_mutated(
                    super::native_commands::dispatch_model_provider_delete(store.pool(), args)
                        .await?,
                    utils::ui_locale::UiLocale::current()
                        .pick("Model provider deleted", "Model Provider 已删除"),
                )
                .await
            }
            DomainCommand::AgentModelProviderBind => {
                self.agent_model_provider_mutated(
                    super::native_commands::dispatch_model_provider_bind(store.pool(), args)
                        .await?,
                    utils::ui_locale::UiLocale::current().pick(
                        "Model provider binding changed",
                        "Model Provider 绑定已更改",
                    ),
                )
                .await
            }
            DomainCommand::AgentModelProviderCatalog => {
                super::native_commands::dispatch_model_catalog(
                    store.pool(),
                    "agent_model_provider_catalog",
                    args,
                )
                .await
            }
            DomainCommand::AgentModelProviderProbe => {
                super::native_commands::dispatch_model_provider_probe(store.pool(), args).await
            }
            DomainCommand::CodexModelCatalog => {
                super::native_commands::dispatch_model_catalog(
                    store.pool(),
                    "codex_model_catalog",
                    args,
                )
                .await
            }
            DomainCommand::CursorModelCatalog => {
                super::native_commands::dispatch_model_catalog(
                    store.pool(),
                    "cursor_model_catalog",
                    args,
                )
                .await
            }
            DomainCommand::KimiModelCatalog => {
                super::native_commands::dispatch_model_catalog(
                    store.pool(),
                    "kimi_model_catalog",
                    args,
                )
                .await
            }
            DomainCommand::AgentModelProviderImportPreview => {
                super::native_commands::dispatch_model_provider_import_preview(store.pool(), args)
                    .await
            }
            DomainCommand::AgentModelProviderImport => {
                self.agent_model_provider_mutated(
                    super::native_commands::dispatch_model_provider_import(store.pool(), args)
                        .await?,
                    utils::ui_locale::UiLocale::current()
                        .pick("Model providers imported", "Model Provider 已导入"),
                )
                .await
            }
            DomainCommand::CodexModelCatalogConfig => {
                super::native_commands::dispatch_codex_catalog_config(store.pool()).await
            }
            DomainCommand::CodexModelCatalogApply => {
                let view = super::native_commands::dispatch_codex_catalog_apply(store.pool(), args)
                    .await?;
                let agent_id = AgentId::parse("codex").map_err(internal_error)?;
                self.after_agent_native_model_change(
                    &agent_id,
                    None,
                    utils::ui_locale::UiLocale::current()
                        .pick("Codex model list changed", "Codex 模型清单已更改"),
                )
                .await;
                Ok(view)
            }
            DomainCommand::CodexRequestDeviceCode => {
                super::native_commands::dispatch_codex_request_device_code().await
            }
            DomainCommand::CodexPollDeviceCode => {
                let instance_id =
                    crate::host::management::instance_scope::extract_provider_instance_id(&args);
                let view =
                    super::native_commands::dispatch_codex_poll_device_code(store.pool(), args)
                        .await?;
                if view.get("status").and_then(Value::as_str) == Some("success") {
                    let agent_id = AgentId::parse("codex").map_err(internal_error)?;
                    self.after_agent_native_model_change(
                        &agent_id,
                        instance_id.as_deref(),
                        utils::ui_locale::UiLocale::current()
                            .pick("Agent account changed", "Agent 账号已变更"),
                    )
                    .await;
                }
                Ok(view)
            }
            DomainCommand::CreateWorkflowDebugWorkspace => {
                self.create_workflow_debug_workspace(args).await
            }
            DomainCommand::GetChatEventWebhooks => crate::chat_notify::chat_event_webhooks()
                .await
                .map_err(internal_error),
            DomainCommand::SetChatEventWebhooks => {
                let args: ChatWebhooksArgs = parse(args)?;
                crate::chat_notify::set_chat_event_webhooks(args.webhooks)
                    .await
                    .map_err(internal_error)
            }
            DomainCommand::GetChatMessageLanguage => serialize(
                crate::chat_notify::chat_message_language()
                    .await
                    .map_err(internal_error)?,
            ),
            DomainCommand::SetChatMessageLanguage => {
                let args: ChatLanguageArgs = parse(args)?;
                serialize(
                    crate::chat_notify::set_chat_message_language(args.language)
                        .await
                        .map_err(internal_error)?,
                )
            }
            DomainCommand::WeixinGetQrcode => {
                serialize(weixin_get_qrcode().await.map_err(internal_error)?)
            }
            DomainCommand::WeixinCheckQrcode => self.weixin_check(args).await,
            DomainCommand::PluginWorkflowCatalog => self.plugin_workflow_catalog().await,
            DomainCommand::PluginMarketplaceIndex => self.plugin_marketplace_index().await,
            DomainCommand::PluginInstall => self.plugin_install(args).await,
            DomainCommand::PluginUninstall => self.plugin_control_uninstall(args).await,
            DomainCommand::PluginUpdate => {
                if let Some(item) = self.native_plugin_update(args.clone()).await? {
                    return Ok(item);
                }
                self.plugin_update_with_mode(args, true).await
            }
            DomainCommand::PluginControlUpdate => {
                if let Some(item) = self.native_plugin_update(args.clone()).await? {
                    return Ok(item);
                }
                self.plugin_update_with_mode(args, false).await
            }
            DomainCommand::PluginControlPreviewImport => self.plugin_preview_import(args).await,
            DomainCommand::PluginControlRollback => self.plugin_rollback(args).await,
            DomainCommand::PluginControlContributions => self.plugin_contributions(args).await,
            DomainCommand::PluginControlConfigureAgents => self.plugin_configure_agents(args).await,
            DomainCommand::PluginControlConfigureMcp => self.plugin_configure_mcp(args).await,
            DomainCommand::DshPlugins => {
                super::native_commands::dispatch_dsh_plugins(store.pool()).await
            }
            DomainCommand::GrokPlugins
            | DomainCommand::GrokPluginAdd
            | DomainCommand::GrokPluginRemove
            | DomainCommand::MusePlugins
            | DomainCommand::MusePluginInstall
            | DomainCommand::MusePluginApprove
            | DomainCommand::MusePluginSetEnabled
            | DomainCommand::MusePluginRemove => {
                super::native_commands::dispatch_cli_plugin_command(store.pool(), command, args)
                    .await
            }
            DomainCommand::PiPlugins => {
                super::native_commands::dispatch_pi_plugins(store.pool()).await
            }
            DomainCommand::OpenCodePluginList => {
                super::native_commands::dispatch_opencode_plugin_list(store.pool(), args).await
            }
            DomainCommand::DshPluginAdd => {
                super::native_commands::dispatch_dsh_plugin_add(store.pool(), args).await
            }
            DomainCommand::DshPluginRemove => {
                super::native_commands::dispatch_dsh_plugin_remove(store.pool(), args).await
            }
            DomainCommand::PiPluginAdd => {
                super::native_commands::dispatch_pi_plugin_add(store.pool(), args).await
            }
            DomainCommand::PiPluginRemove => {
                super::native_commands::dispatch_pi_plugin_remove(store.pool(), args).await
            }
            DomainCommand::OpenCodePluginAdd => {
                super::native_commands::dispatch_opencode_plugin_add(store.pool(), args).await
            }
            DomainCommand::OpenCodePluginInstall => {
                super::native_commands::dispatch_opencode_plugin_install(store.pool(), args).await
            }
            DomainCommand::OpenCodePluginUninstall => {
                super::native_commands::dispatch_opencode_plugin_uninstall(store.pool(), args).await
            }
            DomainCommand::DshProviders => {
                super::native_commands::dispatch_dsh_providers(store.pool()).await
            }
            DomainCommand::DshProviderSave => {
                let view =
                    super::native_commands::dispatch_dsh_provider_save(store.pool(), args).await?;
                let agent_id = AgentId::parse("deepseek_harness").map_err(internal_error)?;
                self.after_agent_native_model_change(
                    &agent_id,
                    None,
                    utils::ui_locale::UiLocale::current()
                        .pick("DeepSeek provider changed", "DeepSeek Provider 已更改"),
                )
                .await;
                Ok(view)
            }
            DomainCommand::DshProviderDelete => {
                let view =
                    super::native_commands::dispatch_dsh_provider_delete(store.pool(), args)
                        .await?;
                let agent_id = AgentId::parse("deepseek_harness").map_err(internal_error)?;
                self.after_agent_native_model_change(
                    &agent_id,
                    None,
                    utils::ui_locale::UiLocale::current()
                        .pick("DeepSeek provider deleted", "DeepSeek Provider 已删除"),
                )
                .await;
                Ok(view)
            }
            DomainCommand::DshProviderDiscoverModels => {
                super::native_commands::dispatch_dsh_provider_discover(store.pool(), args).await
            }
            DomainCommand::OpenCodeProviderCatalog => {
                super::native_commands::dispatch_opencode_provider_catalog(args).await
            }
            DomainCommand::OpenCodeProviderConnections => {
                super::native_commands::dispatch_opencode_provider_connections(store.pool(), args)
                    .await
            }
            DomainCommand::OpenCodeProviderConnect => {
                let agent_id = extract_optional_agent_id(&args);
                self.dispatch_opencode_provider_mutation(
                    agent_id,
                    super::native_commands::dispatch_opencode_provider_connect(store.pool(), args)
                        .await?,
                )
                .await
            }
            DomainCommand::OpenCodeProviderDisconnect => {
                let agent_id = extract_optional_agent_id(&args);
                self.dispatch_opencode_provider_mutation(
                    agent_id,
                    super::native_commands::dispatch_opencode_provider_disconnect(
                        store.pool(),
                        args,
                    )
                    .await?,
                )
                .await
            }
            DomainCommand::OpenCodeProviderImport => {
                let agent_id = extract_optional_agent_id(&args);
                self.dispatch_opencode_provider_mutation(
                    agent_id,
                    super::native_commands::dispatch_opencode_provider_import(store.pool(), args)
                        .await?,
                )
                .await
            }
            DomainCommand::OpenCodeProviderSetEnabled => {
                let agent_id = extract_optional_agent_id(&args);
                self.dispatch_opencode_provider_mutation(
                    agent_id,
                    super::native_commands::dispatch_opencode_provider_set_enabled(
                        store.pool(),
                        args,
                    )
                    .await?,
                )
                .await
            }
            DomainCommand::PiConfiguration => {
                super::native_commands::dispatch_pi_configuration(store.pool()).await
            }
            DomainCommand::PiCredentialsSave => {
                let view =
                    super::native_commands::dispatch_pi_credentials_save(store.pool(), args)
                        .await?;
                let agent_id = AgentId::parse("pi").map_err(internal_error)?;
                self.after_agent_native_model_change(
                    &agent_id,
                    None,
                    utils::ui_locale::UiLocale::current()
                        .pick("Pi credentials changed", "Pi 凭据已更改"),
                )
                .await;
                Ok(view)
            }
            DomainCommand::PiRuntimeSave => {
                let view =
                    super::native_commands::dispatch_pi_runtime_save(store.pool(), args).await?;
                let agent_id = AgentId::parse("pi").map_err(internal_error)?;
                self.after_agent_native_model_change(
                    &agent_id,
                    None,
                    utils::ui_locale::UiLocale::current()
                        .pick("Pi runtime configuration changed", "Pi 运行时配置已更改"),
                )
                .await;
                Ok(view)
            }
            DomainCommand::PiCommandValidate => {
                super::native_commands::dispatch_pi_command_validate(args).await
            }
            DomainCommand::PiProjectTrustState => {
                super::native_commands::dispatch_pi_project_trust_state(store.pool(), args).await
            }
            DomainCommand::PiProjectTrustSet => {
                super::native_commands::dispatch_pi_project_trust_set(store.pool(), args).await
            }
            DomainCommand::PiProjectTrustAcknowledge => {
                super::native_commands::dispatch_pi_project_trust_acknowledge(store.pool(), args)
                    .await
            }
            DomainCommand::PiTrustEntries => {
                super::native_commands::dispatch_pi_trust_entries(store.pool()).await
            }
            other => Err(ApplicationError::not_found(format!(
                "command `{}` is not registered",
                other.as_str()
            ))),
        }
    }

    async fn create_workflow_debug_workspace(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkflowDebugWorkspaceArgs = parse(args)?;
        if args.repos.is_empty() {
            return Err(ApplicationError::bad_request(
                "At least one repository is required",
            ));
        }
        let created = self
            .product_command(
                DomainCommand::TaskCreate,
                json!({
                    "project_id": args.project_id,
                    "title": args.name,
                }),
            )
            .await?;
        let task_id = created
            .get("id")
            .cloned()
            .ok_or_else(|| ApplicationError::internal("created task missing id"))?;
        self.create_workspace(json!({
            "taskId": task_id,
            "repos": args.repos,
        }))
        .await
    }

    async fn weixin_check(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WeixinCheckArgs = parse(args)?;
        let status = weixin_check_qrcode(&args.qrcode)
            .await
            .map_err(internal_error)?;
        if status.status == "confirmed"
            && let Some(token) = status.bot_token.as_deref()
        {
            save_channel_token(&args.channel_id, token)
                .await
                .map_err(internal_error)?;
        }
        serialize(json!({ "status": status.status }))
    }
}

fn extract_optional_agent_id(args: &Value) -> Option<AgentId> {
    let raw = args
        .get("request")
        .and_then(|req| req.get("agentId").or_else(|| req.get("agent_id")))
        .or_else(|| args.get("agentId"))
        .or_else(|| args.get("agent_id"))
        .and_then(Value::as_str)?;
    AgentId::parse(raw.trim()).ok()
}
