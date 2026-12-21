use agents::AgentId;
use application::ApplicationError;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

impl ServerApplicationDomains {
    pub(super) async fn agent_management_detail(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentIdArgs = parse(args)?;
        let mut views =
            services::services::agent_management::AgentManagementApplicationService::new(
                self.pool.clone(),
            )
            .list()
            .await
            .map_err(internal_error)?;
        services::services::agent_management_runtime::overlay_local_runtime_evidence(
            &self.agent_management_runtime,
            &mut views,
        )
        .await;
        let view = views
            .into_iter()
            .find(|view| view.agent_id.as_str() == args.agent_id)
            .ok_or_else(|| ApplicationError::not_found(format!("agent {}", args.agent_id)))?;
        serialize(view)
    }

    pub(super) async fn agent_management_set_enabled(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentEnabledArgs = parse(args)?;
        let changed = sqlx::query(
            "UPDATE agent_membership SET enabled = ?, updated_at = CURRENT_TIMESTAMP WHERE agent_id = ?",
        )
        .bind(args.enabled)
        .bind(&args.agent_id)
        .execute(&self.pool)
        .await
        .map_err(internal_error)?
        .rows_affected();
        if changed == 0 {
            return Err(ApplicationError::not_found(format!(
                "agent {}",
                args.agent_id
            )));
        }
        if args.enabled
            && let Ok(agent_id) = AgentId::parse(&args.agent_id)
            && services::services::native_engine_adopt::is_native_engine_profile(&agent_id)
        {
            let cached = self
                .agent_management_runtime
                .local_runtime(&agent_id)
                .await
                .filter(|evidence| evidence.path.is_file());
            let candidate = match cached {
                Some(evidence)
                    if evidence
                        .version
                        .as_deref()
                        .is_some_and(|v| !v.trim().is_empty()) =>
                {
                    Some((evidence.path, evidence.version))
                }
                _ => match crate::host::management::discover_profile_acp(&agent_id).await {
                    Some(path) => {
                        let version =
                            crate::host::management::probe_first_output_line(&path, &["--version"])
                                .await;
                        Some((path, version))
                    }
                    None => None,
                },
            };
            if let Some((path, version)) = candidate {
                let _ = services::services::native_engine_adopt::adopt_native_engine_if_needed(
                    &self.pool,
                    &agent_id,
                    &path,
                    version.as_deref(),
                    None,
                )
                .await;
            }
        }
        let mut views =
            services::services::agent_management::AgentManagementApplicationService::new(
                self.pool.clone(),
            )
            .list()
            .await
            .map_err(internal_error)?;
        services::services::agent_management_runtime::overlay_local_runtime_evidence(
            &self.agent_management_runtime,
            &mut views,
        )
        .await;
        let view = views
            .into_iter()
            .find(|view| view.agent_id.as_str() == args.agent_id)
            .ok_or_else(|| ApplicationError::not_found(format!("agent {}", args.agent_id)))?;
        if args.enabled
            && let Ok(agent_id) = AgentId::parse(&args.agent_id)
        {
            crate::host::management::sync_catalog_after_explicit_change(
                &self.pool,
                Some(&self.conversations.agent_runtime),
                &agent_id,
                None,
                utils::ui_locale::UiLocale::current().pick("Agent enabled", "Agent 已启用"),
                crate::host::management::ExplicitCatalogSyncAction::RefreshIfMissingAndReady,
            )
            .await;
        }
        self.events.emit(
            "agent-management-snapshot-invalidated",
            json!({ "agentId": args.agent_id, "enabled": args.enabled }),
        );
        serialize(view)
    }

    pub(super) async fn agent_management_refresh(&self) -> Result<Value, ApplicationError> {
        let _ = services::services::agent_management::AgentManagementApplicationService::new(
            self.pool.clone(),
        )
        .refresh_component_integrity()
        .await;
        let mut views =
            services::services::agent_management::AgentManagementApplicationService::new(
                self.pool.clone(),
            )
            .list()
            .await
            .map_err(internal_error)?;
        services::services::agent_management_runtime::overlay_local_runtime_evidence(
            &self.agent_management_runtime,
            &mut views,
        )
        .await;
        serialize(views)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentIdArgs {
    agent_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentEnabledArgs {
    agent_id: String,
    enabled: bool,
}
