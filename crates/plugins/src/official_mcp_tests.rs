use std::path::PathBuf;

use serde_json::json;

use super::*;
use crate::{PluginId, PluginPackage, PluginSourceKind};

fn plugin(id: &str, mcp: Value, config: Value) -> InstalledPlugin {
    let mut package = PluginPackage::for_test(
        id,
        id,
        "1.0.0",
        PluginSourceKind::Builtin,
        &PathBuf::from("."),
    );
    package.id = PluginId::from_string(id.to_owned());
    package.mcp = mcp;
    package.config = config;
    InstalledPlugin {
        package,
        activation: PluginActivation::Enabled,
        package_digest: "sha256:test".into(),
    }
}

#[test]
fn capability_state_reflects_products_not_plugin_ids() {
    let runtime = OfficialMcpRuntime::default();
    assert_eq!(
        runtime.capability_state(),
        OfficialProductMcpState::default()
    );

    runtime.publish_binding(OfficialMcpBinding {
        plugin_id: "any.publisher.delegation".to_owned(),
        binary_id: "dimo-mcp".to_owned(),
        product: "delegation".to_owned(),
        features: 0,
        token: "t".to_owned(),
    });
    let state = runtime.capability_state();
    assert!(state.delegation);
    assert!(
        !state.feedback,
        "session features stay off without a session product"
    );

    runtime.publish_binding(OfficialMcpBinding {
        plugin_id: "any.publisher.session".to_owned(),
        binary_id: "dimo-mcp".to_owned(),
        product: "session".to_owned(),
        features: SESSION_FEAT_ASK,
        token: "t".to_owned(),
    });
    let state = runtime.capability_state();
    assert!(state.ask);
    assert!(
        !state.feedback,
        "config-disabled feedback must not report on"
    );

    runtime.reset();
    assert_eq!(
        runtime.capability_state(),
        OfficialProductMcpState::default()
    );
}

#[test]
fn bindings_come_from_host_family_binary_not_plugin_id_match() {
    let runtime = OfficialMcpRuntime::default();
    runtime.sync_from_plugins(&[plugin(
        "acme.session",
        json!({
            "session": {
                "managedRuntime": {
                    "kind": "hostFamilyBinary",
                    "binaryId": "dimo-mcp",
                    "product": "session"
                }
            }
        }),
        json!({ "feedback": true, "question": false, "sessionInfo": true, "sessionControl": true }),
    )]);
    assert!(runtime.allow_session_mcp());
    assert!(!runtime.allow_delegation_mcp());
    assert_eq!(runtime.session_features() & SESSION_FEAT_ASK, 0);
    assert_ne!(runtime.session_features() & SESSION_FEAT_FEEDBACK, 0);
}

#[test]
fn official_host_family_keeps_product_mcp_identity() {
    let spec = json!({
        "managedRuntime": {
            "kind": "hostFamilyBinary",
            "binaryId": "dimo-mcp",
            "product": "delegation"
        }
    });
    assert_eq!(host_family_product(&spec), Some("delegation"));
    assert_eq!(
        projected_mcp_server_id("dimo.multi-agent", "dimo-delegation-mcp", &spec),
        DELEGATION_MCP_NAME
    );
    assert_eq!(
        projected_mcp_server_id(
            "acme.tools",
            "search",
            &json!({ "command": "npx", "args": ["demo-mcp"] })
        ),
        "acme-tools-search"
    );
    assert_eq!(
        projected_mcp_server_id(
            "acme.connector",
            "mcp",
            &json!({
                "managedRuntime": { "kind": "workerHttp", "handler": "mcp.endpoint" }
            })
        ),
        "acme-connector-mcp"
    );
    assert_eq!(
        legacy_projected_mcp_server_id("acme.connector", "mcp", &json!({})),
        "acme.connector.mcp"
    );
}

#[test]
fn workflow_snapshots_project_to_the_current_product_name() {
    for binary_id in ["vibex-workflow-mcp", "dimo-workflow-mcp"] {
        let spec = json!({
            "managedRuntime": { "kind": "hostFamilyBinary", "binaryId": binary_id }
        });
        assert_eq!(host_family_product(&spec), Some("workflow"));
        assert_eq!(official_product_mcp_name(&spec), Some(WORKFLOW_MCP_NAME));
    }
}

#[test]
fn host_family_stdio_spec_is_plugin_lifetime_not_session_scoped() {
    let spec = host_family_stdio_spec(
        "/opt/dimo-mcp",
        "delegation",
        "delegation",
        Some("http://127.0.0.1:9"),
        Some("plugin-token"),
    );
    assert_eq!(spec["type"], "stdio");
    assert_eq!(spec["command"], "/opt/dimo-mcp");
    let args = spec["args"]
        .as_array()
        .expect("args")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        args[0..4],
        ["--features", "delegation", "--product", "delegation"]
    );
    assert!(args.contains(&"--parent-pid"));
    assert!(args.contains(&"--server-url"));
    assert!(args.contains(&"--server-token"));
    assert!(!args.contains(&"--conversation-id"));
    assert!(!args.contains(&"--exposure-mode"));
    assert_eq!(
        spec["startup_timeout_sec"],
        json!(HOST_FAMILY_MCP_STARTUP_TIMEOUT_SEC)
    );

    let deferred = host_family_stdio_spec_with_exposure(
        "/opt/dimo-mcp",
        "superagent",
        "delegation,pulse,workflow",
        Some("http://127.0.0.1:9"),
        Some("plugin-token"),
        Some("deferred_proxy"),
    );
    let deferred_args = deferred["args"]
        .as_array()
        .expect("args")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let idx = deferred_args
        .iter()
        .position(|a| *a == "--exposure-mode")
        .expect("--exposure-mode present");
    assert_eq!(deferred_args.get(idx + 1), Some(&"deferred_proxy"));

    let full = host_family_stdio_spec_with_exposure(
        "/opt/dimo-mcp",
        "superagent",
        "delegation",
        None,
        None,
        Some("full"),
    );
    let full_args = full["args"]
        .as_array()
        .expect("args")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    assert!(!full_args.contains(&"--exposure-mode"));

    let workflow = host_family_stdio_spec("/opt/dimo-workflow-mcp", "workflow", "", None, None);
    assert_eq!(workflow["args"], json!([]));
    assert_eq!(
        workflow["startup_timeout_sec"],
        json!(HOST_FAMILY_MCP_STARTUP_TIMEOUT_SEC)
    );
}

#[test]
fn companion_receives_the_language_only_for_a_chinese_ui() {
    use utils::ui_locale::UiLocale;
    assert!(companion_language_args(UiLocale::En).is_empty());
    assert_eq!(
        companion_language_args(UiLocale::ZhCn),
        ["--ui-language", "zh-CN"]
    );
}

#[test]
fn resolve_mcp_exposure_mode_negotiates_per_agent() {
    assert_eq!(resolve_mcp_exposure_mode("full", "antigravity"), "full");
    assert_eq!(resolve_mcp_exposure_mode("full", "claude_code"), "full");
    assert_eq!(
        resolve_mcp_exposure_mode("deferred_proxy", "claude_code"),
        "deferred_proxy"
    );
    assert_eq!(
        resolve_mcp_exposure_mode("deferred_proxy", "codex"),
        "deferred_proxy"
    );
    assert_eq!(resolve_mcp_exposure_mode("auto", "claude_code"), "full");
    assert_eq!(
        resolve_mcp_exposure_mode("auto", "antigravity"),
        "deferred_proxy"
    );
    assert_eq!(resolve_mcp_exposure_mode("auto", "codex"), "deferred_proxy");
    assert_eq!(
        resolve_mcp_exposure_mode("unknown", "copilot"),
        "deferred_proxy"
    );

    let runtime = OfficialMcpRuntime::default();
    assert_eq!(runtime.mcp_exposure_mode_str(), "auto");
    runtime.set_mcp_exposure_mode_str("full");
    assert_eq!(runtime.mcp_exposure_mode_str(), "full");
    runtime.set_mcp_exposure_mode_str("deferred_proxy");
    assert_eq!(runtime.mcp_exposure_mode_str(), "deferred_proxy");
    runtime.reset();
    assert_eq!(runtime.mcp_exposure_mode_str(), "auto");
}

#[test]
fn resolve_agent_tooling_mode_honors_env_override_and_safety_fallbacks() {
    // 1. Env override takes precedence when valid.
    assert_eq!(
        resolve_agent_tooling_mode("hybrid_cli_first", Some("mcp_legacy"), true, true),
        "mcp_legacy"
    );
    assert_eq!(
        resolve_agent_tooling_mode("mcp_legacy", Some("  HYBRID_CLI_FIRST "), true, true),
        "hybrid_cli_first"
    );
    assert_eq!(
        resolve_agent_tooling_mode("mcp_legacy", Some("cli_only_internal"), true, true),
        "cli_only_internal"
    );

    // 2. Invalid/blank env override is ignored and falls through to configured mode.
    assert_eq!(
        resolve_agent_tooling_mode("mcp_legacy", Some("not_a_mode"), true, true),
        "mcp_legacy"
    );
    assert_eq!(
        resolve_agent_tooling_mode("cli_only_internal", Some("   "), true, true),
        "cli_only_internal"
    );

    // 3. Unknown configured mode defaults to hybrid_cli_first (when binary + shell available).
    assert_eq!(
        resolve_agent_tooling_mode("unknown", None, true, true),
        "hybrid_cli_first"
    );

    // 4. Missing CLI binary ALWAYS downgrades to mcp_legacy to prevent regressions.
    assert_eq!(
        resolve_agent_tooling_mode("hybrid_cli_first", None, false, true),
        "mcp_legacy"
    );
    assert_eq!(
        resolve_agent_tooling_mode("cli_only_internal", None, false, true),
        "mcp_legacy"
    );
    assert_eq!(
        resolve_agent_tooling_mode("mcp_legacy", Some("cli_only_internal"), false, true),
        "mcp_legacy"
    );
    assert_eq!(
        resolve_agent_tooling_mode("hybrid_cli_first", None, false, false),
        "mcp_legacy"
    );

    // 5. No-shell engine downgrades hybrid_cli_first to mcp_legacy, while
    //    cli_only_internal still skips internal MCP when CLI binary is available.
    assert_eq!(
        resolve_agent_tooling_mode("hybrid_cli_first", None, true, false),
        "mcp_legacy"
    );
    assert_eq!(
        resolve_agent_tooling_mode("cli_only_internal", None, true, false),
        "cli_only_internal"
    );
    assert_eq!(
        resolve_agent_tooling_mode("mcp_legacy", None, true, false),
        "mcp_legacy"
    );

    // 6. Runtime atomic toggle getter/setter/reset.
    let runtime = OfficialMcpRuntime::default();
    assert_eq!(runtime.agent_tooling_mode_str(), "hybrid_cli_first");
    runtime.set_agent_tooling_mode_str("mcp_legacy");
    assert_eq!(runtime.agent_tooling_mode_str(), "mcp_legacy");
    runtime.set_agent_tooling_mode_str(" CLI_ONLY_INTERNAL ");
    assert_eq!(runtime.agent_tooling_mode_str(), "cli_only_internal");
    runtime.set_agent_tooling_mode_str("unknown");
    assert_eq!(runtime.agent_tooling_mode_str(), "hybrid_cli_first");
    runtime.set_agent_tooling_mode_str("mcp_legacy");
    runtime.reset();
    assert_eq!(runtime.agent_tooling_mode_str(), "hybrid_cli_first");
}

#[test]
fn agent_supports_cli_first_gates_incompatible_engines_and_integrates_with_tooling_mode() {
    for supported in [
        "claude_code",
        "codex",
        "antigravity",
        "opencode",
        "kimi_code",
        "grok",
        "cursor",
        "pi",
        "cline",
        "openclaw",
        "hermes",
        "codebuddy",
        "deepseek_harness",
        "qoder",
        "kiro",
        "auggie",
        "trae",
        "command_code",
        "zcode",
        "omp",
        "muse_code",
        "muse-code",
        "muse",
        "  Muse_Code  ",
        "custom.acp-agent",
    ] {
        assert!(
            agent_supports_cli_first(supported),
            "expected {supported} to support CLI-first"
        );
        assert_eq!(
            resolve_agent_tooling_mode(
                "hybrid_cli_first",
                None,
                true,
                agent_supports_cli_first(supported)
            ),
            "hybrid_cli_first",
            "expected hybrid_cli_first for {supported}"
        );
    }

    for unsupported in ["qa_mock", "qamock", "QA_MOCK"] {
        assert!(
            !agent_supports_cli_first(unsupported),
            "expected {unsupported} to opt out of CLI-first"
        );
        assert_eq!(
            resolve_agent_tooling_mode(
                "hybrid_cli_first",
                None,
                true,
                agent_supports_cli_first(unsupported)
            ),
            "mcp_legacy",
            "expected hybrid_cli_first to fall back to mcp_legacy for {unsupported}"
        );
    }
}

#[test]
fn host_delegation_survives_plugin_sync_and_ignores_packages() {
    let runtime = OfficialMcpRuntime::default();
    let package = plugin(
        "dimo.multi-agent",
        json!({
            "dimo-delegation-mcp": {
                "managedRuntime": {
                    "kind": "hostFamilyBinary",
                    "binaryId": "dimo-mcp",
                    "product": "delegation"
                }
            }
        }),
        json!({}),
    );
    runtime.sync_from_plugins(std::slice::from_ref(&package));
    assert!(runtime.delegation_token().is_none());
    assert!(!runtime.allow_delegation_mcp());

    runtime.set_host_delegation(true, HostDelegationLimits::default());
    let first = runtime.delegation_token().expect("token");
    assert_eq!(
        runtime
            .bindings()
            .iter()
            .find(|binding| binding.product == "delegation")
            .map(|binding| binding.plugin_id.as_str()),
        Some(HOST_MULTI_AGENT_ID)
    );
    runtime.sync_from_plugins(&[package]);
    assert_eq!(runtime.delegation_token().as_deref(), Some(first.as_str()));
    assert_eq!(
        runtime
            .bindings()
            .iter()
            .filter(|binding| binding.product == "delegation")
            .count(),
        1
    );

    runtime.set_host_delegation(false, HostDelegationLimits::default());
    assert!(!runtime.allow_delegation_mcp());
    assert!(runtime.host_delegation_limits().is_some());
}

#[test]
fn status_report_groups_tools_by_plugin_and_skips_empty_binaries() {
    let enabled = plugin(
        "acme.delegation",
        json!({
            "dimo-delegation-mcp": {
                "managedRuntime": {
                    "kind": "hostFamilyBinary",
                    "binaryId": "dimo-mcp",
                    "product": "delegation"
                }
            }
        }),
        json!({}),
    );
    let mut disabled = plugin(
        "acme.session",
        json!({
            "session": {
                "managedRuntime": {
                    "kind": "hostFamilyBinary",
                    "binaryId": "dimo-mcp",
                    "product": "session"
                }
            }
        }),
        json!({ "question": false }),
    );
    disabled.activation = PluginActivation::Disabled;

    let report = plugin_mcp_status_report(&[enabled, disabled], |binary| binary != "dimo-mcp");
    assert_eq!(report.state, PluginMcpHeadline::Unavailable);
    assert_eq!(report.plugins.len(), 2);
    assert_eq!(report.plugins[0].plugin_id, "acme.delegation");
    assert_eq!(report.plugins[0].connection, "unavailable");
    assert_eq!(report.plugins[0].mcp_count, 1);
    let tools = &report.plugins[0].servers[0].tools;
    assert_eq!(tools, &advertised_mcp_tools("delegation", 0));
    for name in [
        "list_spaces",
        "read_space_messages",
        "post_space_message",
        "manage_bot",
        "manage_group",
        "ask_user_question",
        "request_secret",
        "request_approval",
        "memory_search",
        "memory_write",
    ] {
        assert!(tools.iter().any(|tool| tool.name == name), "{name}");
    }
    for name in [
        "cancel_session_turn",
        "wait_for_session",
        "check_inbox",
        "fetch_inbox",
        "handoff",
        "ask_person",
        "resolve_card",
        "list_space_collection",
        "create_role",
        "post_to_space",
        "list_collaboration_spaces",
    ] {
        assert!(tools.iter().all(|tool| tool.name != name), "{name}");
    }
    assert_eq!(report.plugins[1].connection, "disabled");
    let session_tools = &report.plugins[1].servers[0].tools;
    assert!(
        session_tools
            .iter()
            .all(|tool| tool.name != "ask_user_question")
    );
    assert!(
        session_tools
            .iter()
            .all(|tool| tool.name != "request_secret")
    );
    for name in [
        "check_user_feedback",
        "get_session_info",
        "send_session_input",
        "cancel_session_turn",
        "wait_for_session",
    ] {
        assert!(
            session_tools.iter().any(|tool| tool.name == name),
            "session MCP should advertise {name}"
        );
    }

    let running = plugin_mcp_status_report(
        std::slice::from_ref(&plugin(
            "acme.delegation",
            json!({
                "dimo-delegation-mcp": {
                    "managedRuntime": {
                        "kind": "hostFamilyBinary",
                        "binaryId": "dimo-mcp",
                        "product": "delegation"
                    }
                }
            }),
            json!({}),
        )),
        |_| true,
    );
    assert_eq!(running.state, PluginMcpHeadline::Running);
    assert_eq!(running.plugins[0].connection, "running");
}

#[test]
fn status_report_includes_host_collaboration_mcp() {
    let empty = plugin_mcp_status_report(&[], |_| true);
    assert_eq!(empty.plugins.len(), 0);
    assert_eq!(empty.state, PluginMcpHeadline::Empty);

    let on = with_host_collaboration_mcp(empty.clone(), true, |_| true);
    assert_eq!(on.plugins.len(), 1);
    assert_eq!(on.plugins[0].plugin_id, HOST_MULTI_AGENT_ID);
    assert_eq!(on.plugins[0].name, "Collaboration space");
    assert_eq!(
        on.plugins[0].description.as_deref(),
        Some("New sessions can use delegation, roles, and collaboration spaces.")
    );
    let chinese = collaboration_mcp_row(true, |_| true, utils::ui_locale::UiLocale::ZhCn);
    assert_eq!(chinese.name, "协作空间");
    assert_eq!(
        chinese.description.as_deref(),
        Some("新会话可以使用委派、角色和协作空间。")
    );
    assert!(on.plugins[0].enabled);
    assert_eq!(on.plugins[0].connection, "running");
    assert_eq!(on.plugins[0].servers[0].id, DELEGATION_MCP_NAME);
    assert!(
        on.plugins[0].servers[0]
            .tools
            .iter()
            .any(|tool| tool.name == "post_space_message"),
        "collaboration tools must be listed"
    );
    assert_eq!(on.state, PluginMcpHeadline::Running);

    let off = with_host_collaboration_mcp(empty, false, |_| true);
    assert!(!off.plugins[0].enabled);
    assert_eq!(off.plugins[0].connection, "disabled");
    assert_eq!(off.state, PluginMcpHeadline::Stopped);

    let missing =
        with_host_collaboration_mcp(plugin_mcp_status_report(&[], |_| false), true, |_| false);
    assert_eq!(missing.plugins[0].connection, "unavailable");
    assert_eq!(missing.state, PluginMcpHeadline::Unavailable);
}

#[test]
fn worker_http_status_lists_declared_tools() {
    let report = plugin_mcp_status_report(
        std::slice::from_ref(&plugin(
            "acme.connector",
            json!({
                "mcp": {
                    "managedRuntime": {
                        "kind": "workerHttp",
                        "handler": "mcp.endpoint"
                    },
                    "tools": [
                        { "name": "list_apps", "group": "open-connector" },
                        "search_actions"
                    ]
                }
            }),
            json!({}),
        )),
        |_| true,
    );
    assert_eq!(report.plugins[0].servers[0].id, "acme-connector-mcp");
    assert_eq!(
        report.plugins[0].servers[0]
            .tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>(),
        ["list_apps", "search_actions"]
    );
}

#[test]
fn superagent_mcp_exposes_workflow_pulse_and_dynamic_features() {
    let runtime = OfficialMcpRuntime::default();
    assert!(runtime.allow_workflow_mcp());
    assert!(runtime.allow_pulse_mcp());
    assert_eq!(runtime.product_mcp_names(), vec![SUPERAGENT_MCP_NAME]);

    let token = runtime.superagent_token();
    assert!(!token.is_empty());
    assert!(runtime.is_valid_product_token(&token));
    assert_eq!(runtime.token_for_product("superagent"), Some(token));

    assert_eq!(
        superagent_mcp_features(false, false, 0),
        "pulse,workflow,browser"
    );
    assert_eq!(
        superagent_mcp_features(true, true, SESSION_FEAT_ASK | SESSION_FEAT_FEEDBACK),
        "delegation,sessions,collaboration,space,feedback,ask,pulse,workflow,browser"
    );
    let tools = advertised_mcp_tools("superagent", SESSION_FEAT_ASK);
    assert!(tools.iter().any(|t| t.name == "workflow_graph_patch"));
    assert!(tools.iter().any(|t| t.name == "pulse_rule_propose_or_save"));
    assert!(tools.iter().any(|t| t.name == "delegate_task"));
    assert!(tools.iter().any(|t| t.name == "thread_launch"));
    assert!(tools.iter().any(|t| t.name == "orchestrator_capabilities"));
    assert!(tools.iter().any(|t| t.name == "environment_links"));
    assert!(tools.iter().any(|t| t.name == "ask_user_question"));
    assert!(tools.iter().any(|t| t.name == "request_secret"));

    let coordinator_tools = advertised_mcp_tools("bot-coordinator", 0);
    assert!(coordinator_tools.iter().any(|t| t.name == "worker_dispatch"));
    assert!(coordinator_tools.iter().any(|t| t.name == "bot_item_create"));
    assert!(coordinator_tools.iter().any(|t| t.name == "memory_write"));
    assert!(coordinator_tools.iter().any(|t| t.name == "connector_offer"));
    assert!(coordinator_tools.iter().any(|t| t.name == "workspace_topology"));

    let worker_tools = advertised_mcp_tools("bot-worker", 0);
    assert!(worker_tools.iter().any(|t| t.name == "memory_read"));
    assert!(worker_tools.iter().any(|t| t.name == "memory_search"));
    assert!(!worker_tools.iter().any(|t| t.name == "worker_dispatch"));
}

#[test]
fn recognizes_active_retired_and_pre_rename_product_mcp_names() {
    assert!(is_product_mcp_name(SUPERAGENT_MCP_NAME));
    assert!(is_product_mcp_name("dimo-superagent-mcp"));
    assert!(is_product_mcp_name("dimo-delegation-mcp"));
    assert!(is_product_mcp_name("vibex-delegation-mcp"));
    assert!(is_product_mcp_name("vibex-session-mcp"));
    assert!(is_product_mcp_name("vibex-workflow-mcp"));
    assert!(is_product_mcp_name("VibeX-superagent-mcp"));
    assert!(!is_product_mcp_name("github"));
    assert!(binding_has_delegation_mcp(r#"["vibex-delegation-mcp"]"#));
    assert!(binding_has_delegation_mcp(r#"["Dimo-superagent-mcp"]"#));
    assert!(!binding_has_delegation_mcp(r#"["github"]"#));
    assert!(RETIRED_PRODUCT_MCP_NAMES.contains(&"vibex-delegation-mcp"));
    assert!(!RETIRED_PRODUCT_MCP_NAMES.contains(&SUPERAGENT_MCP_NAME));
}

#[test]
fn projected_mcp_server_id_deduplicates_suffix_and_respects_64_char_tool_limit() {
    let spec = json!({ "command": "node", "args": ["mcp.mjs"] });

    let computer_use_server =
        projected_mcp_server_id("dimo-plugin-computer-use", "computer-use", &spec);
    assert_eq!(computer_use_server, "dimo-computer-use");
    let full_tool_name = format!("mcp_{computer_use_server}_computer_set_window_frame");
    assert!(
        full_tool_name.len() <= 64,
        "expected mcp_<server>_<tool> <= 64 chars, got {} ({})",
        full_tool_name.len(),
        full_tool_name
    );

    assert_eq!(
        projected_mcp_server_id("dimo.browser", "browser", &spec),
        "dimo-browser"
    );
    assert_eq!(projected_mcp_server_id("mytool", "mytool", &spec), "mytool");

    let long_a = projected_mcp_server_id(
        "com.example.enterprise.super-long-plugin",
        "automation-server-alpha",
        &spec,
    );
    let long_b = projected_mcp_server_id(
        "com.example.enterprise.super-long-plugin",
        "automation-server-beta",
        &spec,
    );
    assert!(long_a.len() <= MAX_PROJECTED_MCP_SERVER_ID_LEN);
    assert!(long_b.len() <= MAX_PROJECTED_MCP_SERVER_ID_LEN);
    assert_ne!(long_a, long_b);
    assert!(
        format!("mcp_{long_a}_computer_set_window_frame").len() <= 64,
        "capped server id must keep combined tool name <= 64 chars: {long_a}"
    );
    assert!(
        long_a
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    );
    assert!(
        long_a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    );
}
