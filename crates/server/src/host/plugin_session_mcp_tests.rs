use std::sync::Arc;

use plugins::{
    ConflictDecision, InMemoryPluginRegistry, PluginControlPlane, PluginConversationErrorCode,
    PluginConversationHost, PluginPackage, PluginSourceKind,
};

use super::*;
use crate::HostPluginConversationHost;

const SCOPED: &str = "test.scp-scoped";
const UNSCOPED: &str = "test.scp-unscoped";

struct Fixture {
    _root: tempfile::TempDir,
    pool: DbPool,
    plane: Arc<PluginControlPlane>,
    sessions: PluginSessionMcp,
    conversations: HostPluginConversationHost,
}

async fn install(plane: &PluginControlPlane, root: &std::path::Path, id: &str, mcp: Value) {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let mut package = PluginPackage::for_test(id, id, "1.0.0", PluginSourceKind::Snapshot, &dir);
    package.mcp = mcp;
    plane
        .import(package, ConflictDecision::Replace)
        .await
        .unwrap();
    plane.set_enabled(id, true).await.unwrap();
}

impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let pool = PluginHostStore::in_memory_migrated_pool_for_tests()
            .await
            .unwrap();
        let plane = Arc::new(with_session_bindings(
            PluginControlPlane::new(Arc::new(InMemoryPluginRegistry::default())),
            pool.clone(),
        ));
        install(
            &plane,
            root.path(),
            SCOPED,
            json!({"scp": {"managedRuntime": {
                "entrypoint": "runtime/scp-mcp.mjs",
                "hostScopes": ["conversation.read", "conversation.steer"]
            }}}),
        )
        .await;
        install(
            &plane,
            root.path(),
            UNSCOPED,
            json!({"tools": {"managedRuntime": {
                "entrypoint": "runtime/tools.mjs",
                "hostScopes": ["storage.kv"]
            }}}),
        )
        .await;
        let sessions = PluginSessionMcp::new(
            pool.clone(),
            plane.clone(),
            Arc::new(plugins::PluginWorkerRuntimeProvider::new(
                root.path().into(),
            )),
            plugins::PluginHostCall::new(Arc::new(plugins::DenyCapabilityBroker))
                .bind_loopback()
                .await
                .unwrap(),
        );
        let conversations = HostPluginConversationHost::new(pool.clone(), root.path().into());
        Self {
            _root: root,
            pool,
            plane,
            sessions,
            conversations,
        }
    }

    async fn admit(
        &self,
        conversation_id: Uuid,
    ) -> Option<(InjectedMcpServer, Vec<(String, String)>)> {
        // Stand in for the pinned Node executable, then use the same host.call
        // injection and admission as a managed MCP prompt.
        let spec = json!({
            "type": "stdio",
            "command": "/managed/node",
            "args": ["/plugins/scp/runtime/scp-mcp.mjs"],
            "env": {
                "DIMO_PLUGIN_MCP_TOKEN": "{}",
                CONVERSATION_ID_ENV: "stale-prewarm-id"
            }
        });
        let plugin = self.plane.plugin(SCOPED).await.unwrap()?;
        let materialized = super::super::plugin_projections::inject_plugin_host_call(
            &self.plane,
            &self.sessions.host_call,
            &plugin,
            spec,
        )
        .await
        .unwrap()?;
        self.sessions
            .admit(
                &plugin,
                "scp",
                "plugin-scp",
                &materialized,
                conversation_id,
                &AgentId::parse("claude_code").unwrap(),
            )
            .await
    }

    /// `listInputs` checks the binding before touching the (unattached) core:
    /// a bound Conversation fails with `Unavailable`, an unbound one with
    /// `ScopeDenied`.
    async fn access(&self, plugin_id: &str, conversation_id: Uuid) -> PluginConversationErrorCode {
        self.conversations
            .list_inputs(plugin_id, &conversation_id.to_string())
            .await
            .expect_err("core is not attached")
            .code()
    }

    async fn audit_count(&self, event: &str) -> usize {
        self.plane
            .audit_events(SCOPED)
            .await
            .unwrap()
            .iter()
            .filter(|audit| audit.event == event)
            .count()
    }
}

#[tokio::test]
async fn only_conversation_scoped_plugin_mcp_is_delivered_per_session() {
    let fx = Fixture::new().await;
    let candidates = fx
        .sessions
        .candidates(&AgentId::parse("claude_code").unwrap())
        .await;
    let ids = candidates
        .iter()
        .map(|(plugin, server, _)| (plugin.id().to_owned(), server.clone()))
        .collect::<Vec<_>>();
    assert_eq!(ids, vec![(SCOPED.to_owned(), "scp".to_owned())]);
}

#[tokio::test]
async fn session_delivery_binds_only_that_conversation_to_that_plugin() {
    let fx = Fixture::new().await;
    let injected = Uuid::new_v4();
    let other = Uuid::new_v4();

    assert_eq!(
        fx.access(SCOPED, injected).await,
        PluginConversationErrorCode::ScopeDenied
    );

    let (server, env) = fx.admit(injected).await.expect("delivered");
    assert_eq!(server.name, "plugin-scp");
    let conversation_env = env
        .iter()
        .filter(|(key, _)| key == CONVERSATION_ID_ENV)
        .map(|(_, value)| value.clone())
        .collect::<Vec<_>>();
    assert_eq!(conversation_env, vec![injected.to_string()]);

    assert_eq!(
        fx.access(SCOPED, injected).await,
        PluginConversationErrorCode::Unavailable
    );
    assert_eq!(
        fx.access(SCOPED, other).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(
        fx.access(UNSCOPED, injected).await,
        PluginConversationErrorCode::ScopeDenied
    );

    // A second prompt must keep the entire stdio spec, including credentials.
    assert!(
        env.iter()
            .any(|(key, value)| key == plugins::HOST_CALL_TOKEN_ENV && !value.is_empty())
    );
    assert_eq!(fx.admit(injected).await.unwrap(), (server, env));
    assert_eq!(fx.audit_count(MCP_SESSION_GRANT_AUDIT_EVENT).await, 1);
}

#[tokio::test]
async fn revoking_session_bindings_keeps_conversations_the_plugin_created() {
    let fx = Fixture::new().await;
    let injected = Uuid::new_v4();
    let created = Uuid::new_v4();
    let store = PluginHostStore::from_pool(fx.pool.clone());
    store.bind_conversation(SCOPED, created).await.unwrap();
    fx.admit(injected).await.expect("delivered");

    fx.plane.set_enabled(SCOPED, false).await.unwrap();
    assert_eq!(fx.audit_count("conversation.binding.revoked").await, 1);
    assert_eq!(
        fx.access(SCOPED, injected).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(
        fx.access(SCOPED, created).await,
        PluginConversationErrorCode::Unavailable
    );
}

#[tokio::test]
async fn disabled_plugin_is_neither_delivered_nor_bound() {
    let fx = Fixture::new().await;
    fx.plane.set_enabled(SCOPED, false).await.unwrap();
    let conversation = Uuid::new_v4();

    assert!(
        fx.sessions
            .candidates(&AgentId::parse("claude_code").unwrap())
            .await
            .is_empty()
    );
    assert!(fx.admit(conversation).await.is_none());
    assert_eq!(
        fx.access(SCOPED, conversation).await,
        PluginConversationErrorCode::ScopeDenied
    );

    // A refused delivery leaves existing bindings intact.
    let created = Uuid::new_v4();
    PluginHostStore::from_pool(fx.pool.clone())
        .bind_conversation(SCOPED, created)
        .await
        .unwrap();
    assert!(fx.admit(created).await.is_none());
    assert_eq!(
        fx.access(SCOPED, created).await,
        PluginConversationErrorCode::Unavailable
    );
}

#[tokio::test]
async fn saved_agent_selection_limits_session_delivery() {
    let fx = Fixture::new().await;
    let store = PluginHostStore::from_pool(fx.pool.clone());
    store
        .upsert_plugin_mcp_binding(&db::models::plugin_host_store::PluginMcpBindingWrite {
            plugin_id: SCOPED,
            mcp_id: "scp",
            agent_id: "codex",
            desired: true,
            applied: true,
            error_code: None,
            error_message: None,
        })
        .await
        .unwrap();

    let for_codex = fx
        .sessions
        .candidates(&AgentId::parse("codex").unwrap())
        .await;
    let for_claude = fx
        .sessions
        .candidates(&AgentId::parse("claude_code").unwrap())
        .await;
    assert_eq!(for_codex.len(), 1);
    assert!(for_claude.is_empty());
}

#[test]
fn conversation_scope_detection_reads_managed_host_scopes() {
    use super::plugin_mcp_is_conversation_scoped as scoped;
    assert!(scoped(
        &json!({"managedRuntime": {"entrypoint": "a.mjs", "hostScopes": ["conversation"]}})
    ));
    assert!(scoped(
        &json!({"managedRuntime": {"entrypoint": "a.mjs", "hostScopes": ["conversation.steer"]}})
    ));
    assert!(!scoped(
        &json!({"managedRuntime": {"entrypoint": "a.mjs", "hostScopes": ["conversations.x", "storage.kv"]}})
    ));
    assert!(!scoped(
        &json!({"managedRuntime": {"kind": "workerHttp", "handler": "h", "hostScopes": ["conversation.steer"]}})
    ));
    assert!(!scoped(&json!({"command": "node", "args": ["x.mjs"]})));
}

#[tokio::test]
async fn quarantine_revokes_session_access_until_redelivery() {
    let fx = Fixture::new().await;
    let id = Uuid::new_v4();
    let first = fx.admit(id).await.unwrap();
    fx.plane
        .quarantine_plugin(SCOPED, "repeated crashes")
        .await
        .unwrap();
    fx.plane.set_enabled(SCOPED, true).await.unwrap();
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(fx.audit_count("conversation.binding.revoked").await, 1);
    assert_ne!(first, fx.admit(id).await.unwrap());
    assert_eq!(fx.audit_count(MCP_SESSION_GRANT_AUDIT_EVENT).await, 2);
}

#[tokio::test]
async fn withdrawing_a_live_generation_revokes_even_when_enable_intent_remains() {
    let fx = Fixture::new().await;
    let id = Uuid::new_v4();
    fx.admit(id).await.unwrap();
    fx.plane.withdraw_live_generation(SCOPED).await.unwrap();
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(fx.audit_count("conversation.binding.revoked").await, 1);
    assert!(fx.admit(id).await.is_none());
}

#[tokio::test]
async fn uninstall_revokes_and_audits_session_bindings() {
    let fx = Fixture::new().await;
    let id = Uuid::new_v4();
    fx.admit(id).await.unwrap();
    fx.plane.uninstall(SCOPED).await.unwrap();
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(fx.audit_count("conversation.binding.revoked").await, 1);
}

#[tokio::test]
async fn stale_delivery_cannot_grant_after_reenable_or_disturb_a_new_grant() {
    let fx = Fixture::new().await;
    let id = Uuid::new_v4();
    let plugin = fx.plane.plugin(SCOPED).await.unwrap().unwrap();
    let old = super::super::plugin_projections::inject_plugin_host_call(
        &fx.plane,
        &fx.sessions.host_call,
        &plugin,
        json!({"command":"node"}),
    )
    .await
    .unwrap()
    .unwrap();
    fx.plane.set_enabled(SCOPED, false).await.unwrap();
    fx.plane.set_enabled(SCOPED, true).await.unwrap();
    let agent = AgentId::parse("claude_code").unwrap();
    let stale = || {
        fx.sessions
            .admit(&plugin, "scp", "plugin-scp", &old, id, &agent)
    };
    assert!(stale().await.is_none());
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    fx.admit(id).await.unwrap();
    assert!(stale().await.is_none());
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::Unavailable
    );
    assert_eq!(fx.audit_count(MCP_SESSION_GRANT_AUDIT_EVENT).await, 1);
}

#[tokio::test]
async fn live_update_dropping_conversation_scope_revokes_session_grants() {
    let fx = Fixture::new().await;
    let id = Uuid::new_v4();
    fx.admit(id).await.unwrap();
    let next = tempfile::tempdir().unwrap();
    let package = PluginPackage::for_test(
        SCOPED,
        SCOPED,
        "2.0.0",
        PluginSourceKind::Snapshot,
        next.path(),
    );
    fx.plane
        .update_and_activate(
            std::path::Path::new("node"),
            package,
            &[],
            Arc::new(plugins::DenyCapabilityBroker),
        )
        .await
        .unwrap();
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(fx.audit_count("conversation.binding.revoked").await, 1);
}
