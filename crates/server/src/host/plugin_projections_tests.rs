use serde_json::json;

use super::{language::refresh_bound_plugin_skills, *};

#[tokio::test]
async fn mcp_update_failure_preserves_each_servers_desired_agents() {
    let store = PluginHostStore::in_memory_migrated_for_tests()
        .await
        .unwrap();
    let plugin_id = format!("test.mcp-update-{}", uuid::Uuid::new_v4());
    let first = BTreeSet::from(["codex".to_owned()]);
    let second = BTreeSet::from(["claude_code".to_owned()]);
    for (server, desired) in [("first", &first), ("second", &second), ("retired", &first)] {
        assert!(
            persist_plugin_mcp_outcome(&store, &plugin_id, server, desired, true, None)
                .await
                .is_empty()
        );
    }
    let root = tempfile::tempdir().unwrap();
    let mut package = PluginPackage::for_test(
        &plugin_id,
        "MCP update",
        "2.0.0",
        plugins::PluginSourceKind::Snapshot,
        root.path(),
    );
    // The declared handler has no activation lease: materialization fails.
    package.mcp = json!({"first":{"managedRuntime":{"kind":"workerHttp","handler":"endpoint"}},"second":{"managedRuntime":{"kind":"workerHttp","handler":"endpoint"}}});
    let plugin = InstalledPlugin {
        package,
        activation: plugins::PluginActivation::Enabled,
        package_digest: String::new(),
    };
    let plane = plugins::PluginControlPlane::new(std::sync::Arc::new(
        plugins::InMemoryPluginRegistry::default(),
    ));
    let runtime = plugins::PluginWorkerRuntimeProvider::new(root.path().to_owned());
    let host_call =
        plugins::PluginHostCall::new(std::sync::Arc::new(plugins::DenyCapabilityBroker));
    for _ in 0..2 {
        let errors = configure_plugin_mcp(
            &store,
            &plane,
            &runtime,
            &host_call,
            &plugin,
            McpProjectionSelection::Refresh,
        )
        .await;
        assert!(
            errors
                .iter()
                .any(|error| error.contains("requires an active Worker"))
        );
        let wanted = store
            .list_desired_plugin_mcp_binding_statuses(&plugin_id)
            .await
            .unwrap();
        assert_eq!(
            wanted,
            vec![
                db::models::plugin_host_store::PluginMcpBindingStatus {
                    mcp_id: "first".into(),
                    agent_id: "codex".into(),
                    applied: false,
                    error_code: Some("mcp_projection_failed".into()),
                },
                db::models::plugin_host_store::PluginMcpBindingStatus {
                    mcp_id: "second".into(),
                    agent_id: "claude_code".into(),
                    applied: false,
                    error_code: Some("mcp_projection_failed".into()),
                },
            ]
        );
        let retired = store
            .count_plugin_mcp_bindings_for_server(&plugin_id, "retired", false)
            .await
            .unwrap();
        assert_eq!(retired, 0);
    }
    // Explicitly opting out remains an opt-out after another failed refresh.
    assert!(
        persist_plugin_mcp_outcome(&store, &plugin_id, "first", &BTreeSet::new(), false, None)
            .await
            .is_empty()
    );
    configure_plugin_mcp(
        &store,
        &plane,
        &runtime,
        &host_call,
        &plugin,
        McpProjectionSelection::Refresh,
    )
    .await;
    let first_wanted = store
        .count_plugin_mcp_bindings_for_server(&plugin_id, "first", true)
        .await
        .unwrap();
    assert_eq!(first_wanted, 0);
}

#[test]
fn configure_agents_args_accept_the_frontend_enable_payload() {
    let args: PluginConfigureAgentsArgs = application::decode_command_args(json!({
        "pluginId": "dimo.plugin-development",
        "allAgents": true,
        "agents": []
    }))
    .expect("frontend enable payload");
    assert_eq!(args.plugin_id, "dimo.plugin-development");
    assert!(args.all_agents);
    assert!(args.agents.is_empty());
}

#[test]
fn projection_targets_fall_back_to_desired_when_no_runtime_is_installed() {
    let desired = BTreeSet::from(["codex".to_owned(), "claude_code".to_owned()]);
    let installed = BTreeSet::new();
    let mut targets = plugin_skill_projection_targets(&desired, &installed);
    targets.sort();
    assert_eq!(targets, vec!["claude_code".to_owned(), "codex".to_owned()]);
}

#[test]
fn projection_targets_prefer_installed_runtimes() {
    let desired = BTreeSet::from(["codex".to_owned(), "claude_code".to_owned()]);
    let installed = BTreeSet::from(["codex".to_owned()]);
    assert_eq!(
        plugin_skill_projection_targets(&desired, &installed),
        vec!["codex".to_owned()]
    );
}

#[test]
fn static_plugin_mcp_specs_receive_host_call_env_without_official_ids() {
    let mut spec = json!({
        "type": "stdio",
        "command": "node",
        "args": ["runtime/mcp-server.mjs"]
    });
    plugins::attach_host_call_env(
        &mut spec,
        &plugins::PluginHostCallContext {
            url: "http://127.0.0.1:9/host-call".into(),
            token: "tok".into(),
            plugin_id: "example.tools".into(),
            state_file: None,
        },
        Some(std::path::Path::new("/tmp/example.tools")),
    );
    assert_eq!(
        spec["env"][plugins::HOST_CALL_URL_ENV],
        "http://127.0.0.1:9/host-call"
    );
    assert_eq!(spec["cwd"], "/tmp/example.tools");
    assert!(!spec.to_string().contains("dimo.browser"));
}

#[test]
fn configure_mcp_args_accept_the_frontend_enable_payload() {
    let args: PluginConfigureMcpArgs = application::decode_command_args(json!({
        "pluginId": "dimo.session-enhance",
        "allAgents": true,
        "agents": []
    }))
    .expect("frontend enable payload");
    assert_eq!(args.plugin_id, "dimo.session-enhance");
    assert!(args.all_agents);
    assert!(args.agents.is_empty());
}

#[test]
fn official_delegation_config_follows_the_host_setting() {
    let gate = plugins::OfficialMcpRuntime::default();
    let disabled = official_delegation_config(DelegationConfig::default(), &gate);
    assert!(!disabled.enabled);

    let limits = plugins::HostDelegationLimits {
        depth_limit: 3,
        completed_cache_max_mb: 64,
        ..Default::default()
    };
    gate.set_host_delegation(true, limits);
    let enabled = official_delegation_config(DelegationConfig::default(), &gate);
    assert!(enabled.enabled);
    assert_eq!(enabled.depth_limit, 3);
    assert_eq!(enabled.completed_cache_cap_bytes, 64 * 1024 * 1024);

    gate.set_host_delegation(false, plugins::HostDelegationLimits::default());
    let closed = official_delegation_config(DelegationConfig::default(), &gate);
    assert!(!closed.enabled);
    assert_eq!(closed.depth_limit, 1);
}

#[test]
fn spec_plugin_id_extracts_host_call_or_mcp_token_plugin_id() {
    let with_host_call = json!({
        "type": "stdio",
        "command": "node",
        "env": {
            "DIMO_PLUGIN_ID": "dimo-plugin-computer-use"
        }
    });
    assert_eq!(
        spec_plugin_id(&with_host_call).as_deref(),
        Some("dimo-plugin-computer-use")
    );

    let with_mcp_token = json!({
        "type": "stdio",
        "command": "node",
        "env": {
            "DIMO_PLUGIN_MCP_TOKEN": r#"{"typ":"dimo.plugin-mcp","plugin_id":"dimo.browser","mcp_id":"browser-tools"}"#
        }
    });
    assert_eq!(
        spec_plugin_id(&with_mcp_token).as_deref(),
        Some("dimo.browser")
    );

    let external = json!({
        "type": "stdio",
        "command": "npx",
        "args": ["some-user-mcp"]
    });
    assert_eq!(spec_plugin_id(&external), None);
}

#[tokio::test]
async fn stateless_plugin_mcp_converges_to_shared_http_relay_while_stateful_stays_stdio() {
    let root = tempfile::tempdir().expect("tempdir");
    let projected_stateless = format!("test-stateless-{}", uuid::Uuid::new_v4());
    let stateless_spec = json!({
        "type": "stdio",
        "command": "node",
        "args": ["/plugins/demo/dist/mcp/computer-use.mjs"],
        "env": {
            "DIMO_PLUGIN_MCP_TOKEN": r#"{"typ":"dimo.plugin-mcp"}"#
        }
    });

    let converged = try_converge_stateless_plugin_mcp(
        &projected_stateless,
        stateless_spec,
        None,
        None,
        root.path(),
    )
    .await;
    assert_eq!(converged["type"], "http");
    let url = converged["url"].as_str().expect("relay url");
    assert!(
        url.starts_with("http://127.0.0.1:")
            && url.ends_with(&format!("/mcp/plugin/{projected_stateless}")),
        "expected shared loopback HTTP MCP relay URL, got {url}"
    );
    assert!(
        converged["headers"]["Authorization"]
            .as_str()
            .is_some_and(|auth| auth.starts_with("Bearer dimo_pmcp_"))
    );
    assert!(
        crate::bot_mcp_relay::global_shared_plugin_mcp_relay().is_registered(&projected_stateless)
    );
    assert!(
        crate::bot_mcp_relay::global_shared_plugin_mcp_relay()
            .unregister_stateless_server(&projected_stateless)
    );
    assert!(
        !crate::bot_mcp_relay::global_shared_plugin_mcp_relay().is_registered(&projected_stateless)
    );

    // Stateful / workspace-bound MCP MUST remain isolated stdio.
    let projected_stateful = format!("test-stateful-{}", uuid::Uuid::new_v4());
    let stateful_spec = json!({
        "type": "stdio",
        "command": "node",
        "args": ["/plugins/demo/dist/mcp/computer-use.mjs"],
        "env": { "WORKSPACE_ROOT": "/repo/a" }
    });
    let kept_stdio = try_converge_stateless_plugin_mcp(
        &projected_stateful,
        stateful_spec,
        Some("/repo/a".to_string()),
        None,
        root.path(),
    )
    .await;
    assert_eq!(kept_stdio["type"], "stdio");
    assert!(
        !crate::bot_mcp_relay::global_shared_plugin_mcp_relay().is_registered(&projected_stateful)
    );
}

#[test]
fn superagent_native_mcp_sync_respects_agent_tooling_mode_and_cli_availability() {
    let gate = plugins::OfficialMcpRuntime::default();

    // Default hybrid_cli_first skips global native MCP sync when dimo CLI binary exists,
    // and falls back to syncing when dimo CLI binary is missing.
    assert!(!should_sync_superagent_native_mcp(&gate, None, true));
    assert!(should_sync_superagent_native_mcp(&gate, None, false));

    // Explicit env override to mcp_legacy re-enables native MCP sync even when dimo CLI exists.
    assert!(should_sync_superagent_native_mcp(
        &gate,
        Some("mcp_legacy"),
        true
    ));

    // Configured mcp_legacy syncs native MCP regardless of CLI availability.
    gate.set_agent_tooling_mode_str("mcp_legacy");
    assert!(should_sync_superagent_native_mcp(&gate, None, true));
    assert!(should_sync_superagent_native_mcp(&gate, None, false));

    // cli_only_internal skips native MCP sync when dimo CLI exists, falls back if missing.
    gate.set_agent_tooling_mode_str("cli_only_internal");
    assert!(!should_sync_superagent_native_mcp(&gate, None, true));
    assert!(should_sync_superagent_native_mcp(&gate, None, false));
}

#[tokio::test]
async fn language_switch_refreshes_only_existing_enabled_bound_skills() {
    use std::fs;

    use plugins::PluginActivation::{Disabled, Enabled};
    use utils::ui_locale::UiLocale;

    let store = PluginHostStore::in_memory_migrated_for_tests()
        .await
        .unwrap();
    for (id, activation, desired) in [
        ("test.active", Enabled, Some(true)),
        ("test.disabled", Disabled, Some(true)),
        ("test.unbound", Enabled, None),
        ("test.excluded", Enabled, Some(false)),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut package = PluginPackage::for_test(
            id,
            "Language test",
            "1.0.0",
            plugins::PluginSourceKind::Snapshot,
            root,
        );
        let frozen = root.join("frozen");
        for (dir, english, chinese) in [
            (root, "draft", "草稿"),
            (frozen.as_path(), "English", "中文"),
        ] {
            let skill = dir.join("skills/test");
            fs::create_dir_all(skill.join("locales/zh-CN")).unwrap();
            fs::write(skill.join("SKILL.md"), english).unwrap();
            fs::write(skill.join("locales/zh-CN/SKILL.md"), chinese).unwrap();
        }
        package.execution_root = Some(frozen);
        let plugin = InstalledPlugin {
            package,
            activation,
            package_digest: String::new(),
        };
        let layout = skills::SkillHostingLayout {
            store: root.join("store"),
            agent_dirs: BTreeMap::from([
                ("codex".into(), root.join("codex")),
                ("claude_code".into(), root.join("claude")),
            ]),
        };
        let stable = layout.store.join(".plugins").join(id).join("test");
        let copy = root.join("codex/test");
        for path in [&stable, &copy] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join(".dimo-plugin-owner"), id).unwrap();
            fs::write(path.join("SKILL.md"), "before").unwrap();
        }
        if let Some(wanted) = desired {
            store
                .upsert_plugin_agent_bindings(
                    id,
                    &[PluginAgentBindingWrite {
                        agent_id: "codex".into(),
                        desired: wanted,
                        applied: wanted,
                        pending_reason: None,
                    }],
                )
                .await
                .unwrap();
        }
        let bindings = store.saved_desired_agent_bindings(id).await.unwrap();
        for (locale, text) in [(UiLocale::ZhCn, "中文"), (UiLocale::En, "English")] {
            refresh_bound_plugin_skills(&store, &plugin, &layout, locale)
                .await
                .unwrap();
            let expected = if id == "test.active" { text } else { "before" };
            for path in [&stable, &copy] {
                assert_eq!(
                    fs::read_to_string(path.join("SKILL.md")).unwrap(),
                    expected,
                    "{id}"
                );
            }
            assert!(!root.join("claude/test").exists());
            assert_eq!(
                store.saved_desired_agent_bindings(id).await.unwrap(),
                bindings
            );
        }
        // A disable can remove the projections after the catalog was read.
        fs::remove_dir_all(&stable).unwrap();
        fs::remove_dir_all(&copy).unwrap();
        refresh_bound_plugin_skills(&store, &plugin, &layout, UiLocale::ZhCn)
            .await
            .unwrap();
        assert!(!stable.exists() && !copy.exists());
    }
}
