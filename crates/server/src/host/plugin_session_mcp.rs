//! Per-session delivery of conversation-scoped plugin MCP servers.
//!
//! A managed-runtime `content.mcp` server that declares a `conversation` /
//! `conversation.*` host scope acts on the Conversation it runs in, so it is not
//! projected into native Agent MCP config (shared by every session and blind to
//! the session's Conversation). Instead the Host adds it to each Agent session's
//! MCP list with that session's `DIMO_CONVERSATION_ID`, and binds the
//! Conversation to the plugin at that moment so the plugin's `conversation.*`
//! host calls work for that Conversation only.

use std::{collections::BTreeSet, path::PathBuf, sync::Arc};

use agents::{AgentId, AgentKind, InjectedMcpServer};
use db::{DbPool, models::plugin_host_store::PluginHostStore};
use serde_json::{Value, json};
use uuid::Uuid;

use super::plugin_projections::materialize_plugin_mcp_spec;

pub(crate) const CONVERSATION_ID_ENV: &str = "DIMO_CONVERSATION_ID";
pub(crate) const MCP_SESSION_GRANT_AUDIT_EVENT: &str = "conversation.binding.granted";

pub(crate) fn with_session_bindings(
    plane: plugins::PluginControlPlane,
    pool: DbPool,
) -> plugins::PluginControlPlane {
    let store = PluginHostStore::from_pool(pool);
    plane.with_session_binding_revoker(move |id| {
        let store = store.clone();
        async move {
            store
                .revoke_mcp_session_conversation_bindings(&id)
                .await
                .map_err(|error| error.to_string())
        }
    })
}

/// A `managedRuntime.entrypoint` MCP server (a package stdio script) that
/// declares a `conversation` / `conversation.*` host scope acts on the
/// Conversation it runs in. Other shapes (`workerHttp`, host-family binaries,
/// static commands) are never conversation-scoped.
pub(crate) fn plugin_mcp_is_conversation_scoped(spec: &Value) -> bool {
    let Some(managed) = spec.get("managedRuntime") else {
        return false;
    };
    let entrypoint_runtime = managed.get("entrypoint").and_then(Value::as_str).is_some()
        && !matches!(
            managed.get("kind").and_then(Value::as_str),
            Some("workerHttp" | "hostFamilyBinary")
        );
    let mut scopes = managed
        .get("hostScopes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    entrypoint_runtime
        && scopes.any(|scope| scope == "conversation" || scope.starts_with("conversation."))
}

pub struct PluginSessionMcp {
    store: PluginHostStore,
    control_plane: Arc<plugins::PluginControlPlane>,
    worker_runtime: Arc<plugins::PluginWorkerRuntimeProvider>,
    host_call: Arc<plugins::PluginHostCall>,
}

impl PluginSessionMcp {
    pub fn new(
        pool: DbPool,
        control_plane: Arc<plugins::PluginControlPlane>,
        worker_runtime: Arc<plugins::PluginWorkerRuntimeProvider>,
        host_call: Arc<plugins::PluginHostCall>,
    ) -> Self {
        Self {
            store: PluginHostStore::from_pool(pool),
            control_plane,
            worker_runtime,
            host_call,
        }
    }

    /// Conversation-scoped plugin MCP servers for one Agent session, each bound
    /// to `conversation_id`. Called while the executing Host assembles the
    /// session's MCP list; a server that fails to materialize is skipped.
    pub async fn servers_for_session(
        &self,
        conversation_id: Uuid,
        agent_id: &AgentId,
    ) -> Vec<(InjectedMcpServer, Vec<(String, String)>)> {
        if conversation_id.is_nil() {
            return Vec::new();
        }
        let mut servers = Vec::new();
        for (plugin, server_id, spec) in self.candidates(agent_id).await {
            if self
                .control_plane
                .active_generation(plugin.id())
                .await
                .is_none()
            {
                continue;
            }
            let projected_id = plugins::projected_mcp_server_id(plugin.id(), &server_id, &spec);
            let materialized = match materialize_plugin_mcp_spec(
                &self.control_plane,
                &self.worker_runtime,
                &self.host_call,
                &plugin,
                &server_id,
                &projected_id,
                spec,
            )
            .await
            {
                Ok(Some(materialized)) => materialized,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(
                        plugin_id = plugin.id(),
                        mcp_id = %server_id,
                        %conversation_id,
                        %error,
                        "conversation-scoped plugin MCP not delivered to session"
                    );
                    continue;
                }
            };
            if let Some(server) = self
                .admit(
                    &plugin,
                    &server_id,
                    &projected_id,
                    &materialized,
                    conversation_id,
                    agent_id,
                )
                .await
            {
                servers.push(server);
            }
        }
        servers
    }

    /// Enabled plugins' conversation-scoped MCP servers selected for `agent_id`.
    pub(crate) async fn candidates(
        &self,
        agent_id: &AgentId,
    ) -> Vec<(plugins::InstalledPlugin, String, Value)> {
        let Ok(catalog) = self.control_plane.catalog().await else {
            return Vec::new();
        };
        let mut candidates = Vec::new();
        for plugin in catalog
            .into_iter()
            .filter(|plugin| plugin.activation == plugins::PluginActivation::Enabled)
        {
            let scoped = plugin
                .mcp
                .get("mcpServers")
                .unwrap_or(&plugin.mcp)
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, spec)| plugin_mcp_is_conversation_scoped(spec))
                .map(|(id, spec)| (id.clone(), spec.clone()))
                .collect::<Vec<_>>();
            if scoped.is_empty() {
                continue;
            }
            let desired = match self.desired_servers(plugin.id(), agent_id).await {
                Ok(desired) => desired,
                Err(error) => {
                    tracing::warn!(plugin_id = plugin.id(), %error, "plugin MCP binding read failed");
                    continue;
                }
            };
            for (server_id, spec) in scoped {
                if desired.allows(&server_id) {
                    candidates.push((plugin.clone(), server_id, spec));
                }
            }
        }
        candidates
    }

    /// Turn a materialized spec into the session's stdio server and bind the
    /// Conversation to the plugin. Returns `None` (and grants nothing) when the
    /// spec is not a stdio command or the plugin stopped being enabled.
    pub(crate) async fn admit(
        &self,
        plugin: &plugins::InstalledPlugin,
        server_id: &str,
        projected_id: &str,
        materialized: &Value,
        conversation_id: Uuid,
        agent_id: &AgentId,
    ) -> Option<(InjectedMcpServer, Vec<(String, String)>)> {
        let server = stdio_server(projected_id, materialized, conversation_id)?;
        let plugin_id = plugin.id();
        // Keep the activation stable through binding and audit. A rollback
        // after releasing the lock could delete a later delivery's grant.
        let (_guard, generation) = self.control_plane.lock_mcp_delivery(plugin).await?;
        let token = materialized["env"][plugins::HOST_CALL_TOKEN_ENV].as_str()?;
        if !self.host_call.token_matches(token, plugin_id, generation) {
            return None;
        }
        let granted = match self
            .store
            .bind_conversation_for_mcp_session(plugin_id, conversation_id)
            .await
        {
            Ok(granted) => granted,
            Err(error) => {
                tracing::warn!(plugin_id, %conversation_id, %error, "plugin conversation bind failed");
                return None;
            }
        };
        if granted {
            let evidence = json!({
                "conversationId": conversation_id.to_string(),
                "mcpId": server_id,
                "agentId": agent_id.as_str(),
                "origin": "mcp_session",
            });
            if let Err(error) = self
                .control_plane
                .record_audit(plugin_id, MCP_SESSION_GRANT_AUDIT_EVENT, &evidence)
                .await
            {
                tracing::warn!(plugin_id, %error, "plugin audit write failed");
            }
        }
        Some(server)
    }

    async fn desired_servers(
        &self,
        plugin_id: &str,
        agent_id: &AgentId,
    ) -> Result<DesiredServers, String> {
        let rows = self
            .store
            .list_plugin_mcp_bindings(plugin_id)
            .await
            .map_err(|error| error.to_string())?;
        let configured = rows
            .iter()
            .map(|row| row.mcp_id.clone())
            .collect::<BTreeSet<_>>();
        let selected = rows
            .into_iter()
            .filter(|row| row.desired && same_agent(&row.agent_id, agent_id))
            .map(|row| row.mcp_id)
            .collect();
        Ok(DesiredServers {
            configured,
            selected,
        })
    }
}

/// Agent selection saved for a plugin's MCP servers. A server with no saved
/// rows has never been configured and goes to every Agent, like a native
/// projection with the default all-agents selection.
struct DesiredServers {
    configured: BTreeSet<String>,
    selected: BTreeSet<String>,
}

impl DesiredServers {
    fn allows(&self, server_id: &str) -> bool {
        !self.configured.contains(server_id) || self.selected.contains(server_id)
    }
}

fn same_agent(saved: &str, agent_id: &AgentId) -> bool {
    if saved == agent_id.as_str() {
        return true;
    }
    match (
        AgentKind::from_lenient(saved),
        AgentKind::from_lenient(agent_id.as_str()),
    ) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

fn stdio_server(
    name: &str,
    spec: &Value,
    conversation_id: Uuid,
) -> Option<(InjectedMcpServer, Vec<(String, String)>)> {
    let command = spec.get("command")?.as_str()?.trim();
    if command.is_empty() {
        return None;
    }
    let args = spec
        .get("args")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let mut env = spec
        .get("env")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(key, _)| key.as_str() != CONVERSATION_ID_ENV)
        .filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_owned())))
        .collect::<Vec<_>>();
    env.push((CONVERSATION_ID_ENV.to_owned(), conversation_id.to_string()));
    Some((
        InjectedMcpServer {
            name: name.to_owned(),
            command: PathBuf::from(command),
            args,
        },
        env,
    ))
}

#[cfg(test)]
#[path = "plugin_session_mcp_tests.rs"]
mod tests;
