use std::{collections::HashMap, path::Path, sync::Arc};

use agents::{
    AgentId, AgentKind, AgentRuntime, AgentSessionControlsSnapshot, ProfileManagementActionKind,
};
use api_types::{AgentAuthenticationStatus, AgentManagementActionReceipt};
use application::ApplicationError;
use db::{DbPool as SqlitePool, models::provider_instance::ProviderInstanceRecord};
use services::services::agent_management::AgentManagementApplicationService;

use super::{
    account_flow,
    diagnostics_and_env::{management_program_names, spawn_antigravity_login_flow},
    instance_scope::{
        ManagementInstanceScope, scoped_environment, scoped_logged_in,
        sync_custom_instance_auth_summary,
    },
    read_agent_environment, resolve_management_action_program,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExplicitCatalogSyncAction {
    /// Invalidate stale entries and broadcast cleared state without probing
    /// (e.g. logout or deleting a provider instance).
    InvalidateOnly,
    /// Invalidate stale entries and asynchronously refresh the catalog whenever
    /// the agent is enabled, installed, and authenticated — including ACP
    /// (`PassiveOnly`) agents because the user explicitly changed auth,
    /// provider, or config.
    InvalidateAndRefreshIfReady,
    /// Keep any already-matching catalog intact (e.g. enabling an agent), but
    /// asynchronously refresh when no matching catalog exists yet and the agent
    /// is enabled, installed, and authenticated.
    RefreshIfMissingAndReady,
}

pub(super) async fn start_antigravity_login(
    pool: &SqlitePool,
    agent_runtime: Option<&Arc<AgentRuntime>>,
    agent_id: AgentId,
    action: &agents::ProfileManagementAction,
) -> Result<AgentManagementActionReceipt, ApplicationError> {
    if let Some(pending) = account_flow::peek_account_flow(&agent_id) {
        let is_finished =
            if let Ok(contents) = tokio::fs::read_to_string(&pending.result_path).await {
                account_flow::parse_account_flow_exit(&contents).is_some()
            } else {
                false
            };
        if is_finished {
            account_flow::take_account_flow(&agent_id);
            let _ = tokio::fs::remove_file(&pending.result_path).await;
        } else {
            return Err(ApplicationError::conflict(utils::ui_text!(
                "Sign-in is already in progress; complete it in the browser first",
                "登录正在进行，请先在浏览器中完成"
            )));
        }
    }
    let environment = read_agent_environment(pool, &agent_id).await?;
    let program = resolve_management_action_program(pool, &agent_id, action, &environment)
        .await
        .ok_or_else(|| {
            ApplicationError::bad_request(utils::ui_text!(
                "{} was not found; reinstall or repair this agent",
                "未找到 {}；请重新安装或修复此 Agent。",
                management_program_names(action)
            ))
        })?;
    spawn_antigravity_login_flow(
        pool.clone(),
        agent_runtime.cloned(),
        agent_id,
        None,
        action,
        environment,
        program,
    )
    .await
}

pub(super) async fn invalidate_catalog_and_stale_sessions(
    pool: &SqlitePool,
    agent_runtime: Option<&Arc<AgentRuntime>>,
    agent_id: &AgentId,
    instance_id: Option<&str>,
    reason: &'static str,
) {
    if let Some(runtime) = agent_runtime {
        runtime
            .mark_agent_sessions_config_stale(agent_id, reason)
            .await;
    }
    let result = conversations::invalidate_open_capability_catalog_for_provider_instance(
        pool,
        agent_id,
        instance_id,
    )
    .await;
    if let Err(error) = result {
        tracing::warn!(
            agent_id = %agent_id,
            instance_id = ?instance_id,
            %error,
            "failed to invalidate capability catalog after account change"
        );
    }
}

pub(crate) async fn agent_ready_for_explicit_catalog_refresh(
    pool: &SqlitePool,
    agent_id: &AgentId,
    instance_id: Option<&str>,
) -> bool {
    let normalized_instance = db::models::session::normalize_provider_instance_id(instance_id);

    if !db::models::agent_host_store::is_installed_enabled_agent(pool, agent_id.as_str())
        .await
        .unwrap_or(false)
    {
        return false;
    }

    if db::models::surface_host_store::SurfaceHostStore::from_pool(pool)
        .find_active_installation_operation_kind(agent_id.as_str())
        .await
        .ok()
        .flatten()
        .is_some()
    {
        return false;
    }

    if conversations::resolve_agent_runtime_launch_settings_for_provider_instance(
        pool,
        agent_id,
        normalized_instance.as_deref(),
    )
    .await
    .is_err()
    {
        return false;
    }

    if let Some(custom_id) = normalized_instance.as_deref() {
        let record = match ProviderInstanceRecord::find_by_instance(
            pool,
            agent_id.as_str(),
            custom_id,
        )
        .await
        {
            Ok(Some(record)) => record,
            _ => return false,
        };
        let auth_mode: serde_json::Value =
            serde_json::from_str(&record.auth_mode).unwrap_or(serde_json::Value::Null);
        let mode = auth_mode
            .get("mode")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("OfficialOAuth");
        if mode == "OfficialOAuth" {
            let has_token_ref = auth_mode
                .get("oauthTokenRef")
                .or_else(|| auth_mode.get("oauth_token_ref"))
                .is_some_and(|v| !v.is_null());
            let has_email = auth_mode
                .get("accountEmail")
                .or_else(|| auth_mode.get("account_email"))
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            if !has_token_ref && !has_email {
                let scope = ManagementInstanceScope::Custom(record);
                let env = scoped_environment(pool, &scope, agent_id)
                    .await
                    .unwrap_or_default();
                if !scoped_logged_in(pool, &scope, agent_id, &env).await {
                    return false;
                }
            }
        }
        return true;
    }

    if AgentManagementApplicationService::new(pool.clone())
        .account_signed_out(agent_id)
        .await
        .unwrap_or(false)
    {
        return false;
    }

    if let Ok(Some(probe)) =
        db::models::agent_host_store::find_agent_probe_auth_state(pool, agent_id.as_str()).await
        && probe.authentication == "not_logged_in"
        && probe.authentication_required
    {
        return false;
    }
    true
}

fn spawn_explicit_catalog_refresh(
    pool: SqlitePool,
    runtime: Arc<AgentRuntime>,
    agent_id: AgentId,
    instance_id: Option<String>,
) {
    tokio::spawn(async move {
        if let Err(error) = conversations::refresh_open_capability_catalog_for_provider_instance(
            &pool,
            &runtime,
            &agent_id,
            instance_id.as_deref(),
        )
        .await
        {
            tracing::debug!(
                agent_id = %agent_id,
                instance_id = ?instance_id,
                %error,
                "explicit capability catalog refresh after auth/provider change did not complete"
            );
            conversations::emit_capability_catalog_refresh_failed(
                &agent_id,
                instance_id.as_deref(),
            );
        }
    });
}

/// Synchronizes an Agent's capability catalog after an explicit user-initiated
/// authentication, provider, configuration, or enablement change.
///
/// Unlike startup warmup and TTL sweeps (which strictly skip `PassiveOnly` ACP
/// engines), explicit user mutations invalidate stale caches, broadcast
/// invalidation over `HostEventBus`, and trigger an asynchronous deduplicated
/// refresh for any enabled, ready, authenticated engine (both Native and ACP).
pub(crate) async fn sync_catalog_after_explicit_change(
    pool: &SqlitePool,
    agent_runtime: Option<&Arc<AgentRuntime>>,
    agent_id: &AgentId,
    instance_id: Option<&str>,
    reason: &'static str,
    action: ExplicitCatalogSyncAction,
) -> bool {
    let normalized_instance = db::models::session::normalize_provider_instance_id(instance_id);
    let scoped = normalized_instance.as_deref();

    match action {
        ExplicitCatalogSyncAction::InvalidateOnly => {
            invalidate_catalog_and_stale_sessions(pool, agent_runtime, agent_id, scoped, reason)
                .await;
            conversations::emit_capability_catalog_invalidated(agent_id, scoped, false);
            false
        }
        ExplicitCatalogSyncAction::InvalidateAndRefreshIfReady => {
            invalidate_catalog_and_stale_sessions(pool, agent_runtime, agent_id, scoped, reason)
                .await;
            let should_refresh = agent_runtime.is_some()
                && agent_ready_for_explicit_catalog_refresh(pool, agent_id, scoped).await;
            conversations::emit_capability_catalog_invalidated(agent_id, scoped, should_refresh);
            if should_refresh && let Some(runtime) = agent_runtime.cloned() {
                spawn_explicit_catalog_refresh(
                    pool.clone(),
                    runtime,
                    agent_id.clone(),
                    normalized_instance,
                );
            }
            should_refresh
        }
        ExplicitCatalogSyncAction::RefreshIfMissingAndReady => {
            let has_matching =
                conversations::read_matching_capability_catalog_for_defaults_for_provider_instance(
                    pool, agent_id, scoped,
                )
                .await
                .ok()
                .flatten()
                .is_some();
            if has_matching {
                return false;
            }
            let should_refresh = agent_runtime.is_some()
                && agent_ready_for_explicit_catalog_refresh(pool, agent_id, scoped).await;
            if should_refresh && let Some(runtime) = agent_runtime.cloned() {
                conversations::emit_capability_catalog_refreshing(agent_id, scoped);
                spawn_explicit_catalog_refresh(
                    pool.clone(),
                    runtime,
                    agent_id.clone(),
                    normalized_instance,
                );
            }
            should_refresh
        }
    }
}

/// Commit the switch only after agy has established an OAuth session. A later
/// provider choice made while the browser was open takes precedence.
pub(super) async fn activate_antigravity_login(
    pool: &SqlitePool,
    agent_id: &AgentId,
    scope: &ManagementInstanceScope,
    original_revision: &str,
    original_provider: Option<String>,
    method: &str,
) -> Result<(), ApplicationError> {
    use super::instance_scope::{persist_scoped_environment, scoped_store_path};
    use crate::{domains::internal_error, host::native::model_providers};

    let mut env = scoped_environment(pool, scope, agent_id).await?;
    let store = scoped_store_path(scope)?;
    let current = model_providers::list(&store, agent_id.clone())
        .await
        .map_err(internal_error)?;
    if super::diagnostics_and_env::environment_revision(&env) != original_revision
        || current.bound_provider_id != original_provider
    {
        return Err(ApplicationError::conflict(utils::ui_text!(
            "Authentication settings changed during sign-in; sign in again",
            "登录期间鉴权设置已更改，请重新登录"
        )));
    }
    let home = dirs::home_dir().ok_or_else(|| ApplicationError::internal("home directory missing"))?;
    env.insert("AGY_AUTH_METHOD".to_string(), method.to_owned());
    agents::apply_built_in_auth_mode_policy(agent_id, &mut env);
    super::release_provider_projection(&home, &store, agent_id, &env).await?;
    if let Err(error) = persist_scoped_environment(pool, scope, agent_id, &env).await {
        if original_provider.is_some() {
            model_providers::bind(&store, &home, &env, agent_id.clone(), original_provider)
                .await
                .map_err(internal_error)?;
        }
        return Err(error);
    }
    Ok(())
}

pub(super) async fn finalize_antigravity_login_success(
    pool: &SqlitePool,
    agent_runtime: Option<&Arc<AgentRuntime>>,
    agent_id: &AgentId,
    custom_record: Option<&ProviderInstanceRecord>,
    environment: &HashMap<String, String>,
    home: &Path,
    captured_controls: Option<AgentSessionControlsSnapshot>,
) {
    // Resolve the account label from the same CLI slot that opened the session.
    let account_email =
        agents::resolve_antigravity_account_label_with_env(Some(home), environment).await;

    let instance_id = custom_record.map(|record| record.instance_id.as_str());
    match custom_record {
        Some(record) => {
            let mode = agents::recorded_auth_method(environment)
                .unwrap_or("oauth-personal")
                .to_string();
            let _ = sync_custom_instance_auth_summary(
                pool,
                record,
                agent_id,
                &mode,
                None,
                account_email,
            )
            .await;
        }
        None => {
            let service = AgentManagementApplicationService::new(pool.clone());
            // Explicitly settle `authentication_required = Some(false)` before
            // fingerprinting so the subsequent preflight probe does not alter
            // `agent_probe` and drift the catalog fingerprint.
            if let Err(error) = service
                .sync_authentication(agent_id, AgentAuthenticationStatus::Account, Some(false))
                .await
            {
                tracing::warn!(
                    agent_id = %agent_id,
                    %error,
                    "failed to sync Antigravity authentication before recording catalog"
                );
            }
            if let Err(error) = service.set_account_signed_out(agent_id, false).await {
                tracing::warn!(
                    agent_id = %agent_id,
                    %error,
                    "failed to clear Antigravity signed-out flag after login"
                );
            }
        }
    }

    let Some(controls) = captured_controls else {
        sync_catalog_after_explicit_change(
            pool,
            agent_runtime,
            agent_id,
            instance_id,
            utils::ui_locale::UiLocale::current().pick("Agent account changed", "Agent 账号已变更"),
            ExplicitCatalogSyncAction::InvalidateAndRefreshIfReady,
        )
        .await;
        return;
    };

    invalidate_catalog_and_stale_sessions(
        pool,
        agent_runtime,
        agent_id,
        instance_id,
        utils::ui_locale::UiLocale::current().pick("Agent account changed", "Agent 账号已变更"),
    )
    .await;
    conversations::emit_capability_catalog_invalidated(agent_id, instance_id, true);

    match conversations::resolve_agent_runtime_launch_settings_for_provider_instance(
        pool,
        agent_id,
        instance_id,
    )
    .await
    {
        Ok(launch) => {
            if let Err(error) =
                conversations::record_open_capability_catalog(pool, agent_id, &launch, &controls)
                    .await
            {
                tracing::warn!(
                    agent_id = %agent_id,
                    instance_id = ?instance_id,
                    %error,
                    "failed to persist capability catalog captured from Antigravity login"
                );
                conversations::emit_capability_catalog_refresh_failed(agent_id, instance_id);
            }
        }
        Err(error) => {
            tracing::warn!(
                agent_id = %agent_id,
                instance_id = ?instance_id,
                %error,
                "failed to resolve launch settings after Antigravity login"
            );
            conversations::emit_capability_catalog_refresh_failed(agent_id, instance_id);
        }
    }
}

pub(super) async fn after_account_flow_succeeded(
    pool: &SqlitePool,
    agent_runtime: Option<&Arc<AgentRuntime>>,
    agent_id: &AgentId,
    instance_id: Option<&str>,
    kind: ProfileManagementActionKind,
) {
    match kind {
        ProfileManagementActionKind::Logout => {
            sync_catalog_after_explicit_change(
                pool,
                agent_runtime,
                agent_id,
                instance_id,
                utils::ui_locale::UiLocale::current()
                    .pick("Agent account signed out", "Agent 账号已退出"),
                ExplicitCatalogSyncAction::InvalidateOnly,
            )
            .await;
        }
        ProfileManagementActionKind::Login => {
            // Antigravity already invalidated stale entries and passively
            // persisted (or scheduled fallback refresh for) the new account's
            // controls during `finalize_antigravity_login_success`.
            if AgentKind::Antigravity.matches_id(agent_id.as_str()) {
                return;
            }
            sync_catalog_after_explicit_change(
                pool,
                agent_runtime,
                agent_id,
                instance_id,
                utils::ui_locale::UiLocale::current()
                    .pick("Agent account changed", "Agent 账号已变更"),
                ExplicitCatalogSyncAction::InvalidateAndRefreshIfReady,
            )
            .await;
        }
        _ => {}
    }
}
