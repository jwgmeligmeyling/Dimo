use super::*;

#[test]
fn embedded_tool_descriptions_are_english() {
    for schema in [TOOL_SCHEMA, include_str!("../workflow_tool_schema.json")] {
        let tools: Vec<Value> = serde_json::from_str(schema).unwrap();
        for tool in tools {
            assert!(
                !tool
                    .to_string()
                    .chars()
                    .any(|c| ('\u{3400}'..='\u{9fff}').contains(&c)),
                "{tool}"
            );
        }
    }
}

#[test]
fn chinese_ui_restores_the_chinese_description_phrases() {
    let launch = |extra: &[&str]| {
        let argv = ["--token", "t", "--features", "collaboration,space,workflow"];
        let launch = parse_args_from(argv.iter().chain(extra).map(|arg| arg.to_string()))
            .expect("valid args");
        let companion = Companion::with_language(launch.args, launch.chinese_ui);
        Value::Array(companion.tools).to_string()
    };
    let english = launch(&[]);
    let chinese = launch(&["--ui-language", "zh-CN"]);
    assert_eq!(english, launch(&["--ui-language", "en"]));
    for (en, zh) in ZH_DESCRIPTION_PHRASES {
        let json = |text: &str| Value::from(text).to_string().trim_matches('"').to_string();
        assert!(english.contains(&json(en)) && !english.contains(&json(zh)), "{en}");
        assert!(chinese.contains(&json(zh)) && !chinese.contains(&json(en)), "{zh}");
    }
}

#[cfg(test)]
mod parent_watch_tests {
    use super::*;

    #[test]
    fn parse_args_records_parent_pid_and_rejects_invalid_values() {
        let args = parse_args_from(
            [
                "--token",
                "tok-1",
                "--parent-pid",
                "4242",
            ]
            .into_iter()
            .map(String::from),
        )
        .expect("valid args");
        assert_eq!(args.parent_pid, Some(4242));

        let zero = parse_args_from(
            ["--token", "tok-1", "--parent-pid", "0"]
                .into_iter()
                .map(String::from),
        )
        .expect("zero parent-pid treated as disabled");
        assert_eq!(zero.parent_pid, None);

        let err = parse_args_from(
            ["--token", "tok-1", "--parent-pid", "not-a-pid"]
                .into_iter()
                .map(String::from),
        )
        .err()
        .expect("non-numeric parent-pid must fail");
        assert!(err.contains("--parent-pid"), "{err}");
    }

    #[test]
    fn wait_for_parent_exit_detects_terminated_child_process_and_missing_pid() {
        assert!(!wait_for_parent_exit(0));
        assert!(!wait_for_parent_exit(std::process::id()));
        assert!(wait_for_parent_exit(u32::MAX));

        #[cfg(windows)]
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "exit", "0"])
            .spawn()
            .expect("spawn short-lived windows child");
        #[cfg(unix)]
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("spawn short-lived unix child");

        let child_pid = child.id();
        let rx = spawn_parent_watch(child_pid).expect("spawn parent watch");
        let _ = child.wait();
        rx.blocking_recv()
            .expect("parent watch must signal once watched process exits");
    }
}

#[cfg(test)]
mod pulse_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;

#[cfg(test)]
mod bot_v2_proxy_tests {
    use super::*;

    #[test]
    fn bot_coordinator_feature_exposes_all_18_bot_v2_tools_with_read_only_hints() {
        let features = CompanionFeatures::parse(Some("bot-coordinator"));
        let tools = enabled_tools(&features);
        let names: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().expect("tool name"))
            .collect();
        assert_eq!(
            names,
            vec![
                "bot_item_create",
                "bot_item_update",
                "bot_item_list",
                "worker_dispatch",
                "worker_batch_dispatch",
                "worker_inspect",
                "worker_steer",
                "worker_cancel",
                "worker_respond",
                "workspace_topology",
                "connector_offer",
                "google_setup_control",
                "memory_read",
                "memory_write",
                "memory_search",
                "bot_automation_list",
                "bot_automation_upsert",
                "bot_automation_delete",
            ]
        );
        for ro in [
            "bot_item_list",
            "worker_inspect",
            "workspace_topology",
            "memory_read",
            "memory_search",
            "bot_automation_list",
        ] {
            let tool = tools.iter().find(|t| t["name"] == ro).expect("ro tool");
            assert_eq!(tool["annotations"]["readOnlyHint"], true, "{ro}");
        }
        let expected: Vec<Value> = delegation_proto::bot_v2_tool_schemas()
            .into_iter()
            .map(exposure::ensure_tool_annotations)
            .collect();
        assert_eq!(tools, expected);
        let connector_offer = tools
            .iter()
            .find(|t| t["name"] == "connector_offer")
            .expect("connector_offer tool");
        assert_eq!(
            connector_offer["inputSchema"]["properties"]["connector_kind"]["enum"],
            json!(["mcp_server", "im_channel", "pulse_source"])
        );
        for tool in &tools {
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        }
    }

    #[test]
    fn bot_coordinator_always_advertises_tools_directly_even_with_deferred_proxy_flag() {
        let companion = Companion::new(Args {
            parent_connection_id: "conn-codex-bot".into(),
            socket_path: String::new(),
            token: "tok-bot".into(),
            features: CompanionFeatures::parse(Some("bot-coordinator,feedback,ask")),
            server_url: Some("http://127.0.0.1:41234".into()),
            server_token: None,
            conversation_id: None,
            workspace_root: None,
            product: "bot-coordinator".into(),
            exposure_mode: ExposureMode::DeferredProxy,
        });
        assert_eq!(companion.exposure_mode, ExposureMode::Full);
        let advertised: Vec<&str> = companion
            .tools
            .iter()
            .map(|t| t["name"].as_str().expect("tool name"))
            .collect();
        assert!(advertised.contains(&"connector_offer"));
        assert!(advertised.contains(&"bot_automation_list"));
        assert!(advertised.contains(&"bot_automation_upsert"));
        assert!(advertised.contains(&"bot_automation_delete"));
        assert!(!advertised.contains(&"tool_search"));
        assert!(!advertised.contains(&"tool_call"));
    }

    #[test]
    fn bot_worker_feature_exposes_only_minimal_read_only_tools() {
        let features = CompanionFeatures::parse(Some("bot-worker"));
        let tools = enabled_tools(&features);
        let names: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().expect("tool name"))
            .collect();
        assert_eq!(
            names,
            vec![
                "worker_inspect",
                "workspace_topology",
                "memory_read",
                "memory_search",
            ]
        );
    }

    #[test]
    fn bot_v2_tools_route_to_mcp_http_while_legacy_space_memory_stays_on_broker() {
        let bot_companion = Companion::new(Args {
            parent_connection_id: "conn-1".into(),
            socket_path: String::new(),
            token: "tok-bot".into(),
            features: CompanionFeatures::parse(Some("bot-coordinator")),
            server_url: Some("http://127.0.0.1:41234".into()),
            server_token: None,
            conversation_id: None,
            workspace_root: None,
            product: "bot-coordinator".into(),
            exposure_mode: ExposureMode::Full,
        });
        for name in [
            "bot_item_create",
            "bot_item_update",
            "bot_item_list",
            "worker_dispatch",
            "worker_batch_dispatch",
            "worker_inspect",
            "worker_steer",
            "worker_cancel",
            "worker_respond",
            "workspace_topology",
            "connector_offer",
            "memory_read",
            "memory_write",
            "memory_search",
            "bot_automation_list",
            "bot_automation_upsert",
            "bot_automation_delete",
        ] {
            assert!(
                bot_companion.should_proxy_to_mcp_http(name),
                "Bot v2 tool {name} must proxy to /mcp"
            );
        }

        let legacy_space_companion = Companion::new(Args {
            parent_connection_id: "conn-2".into(),
            socket_path: String::new(),
            token: "tok-space".into(),
            features: CompanionFeatures::parse(Some("collaboration,space")),
            server_url: Some("http://127.0.0.1:41234".into()),
            server_token: None,
            conversation_id: None,
            workspace_root: None,
            product: "delegation".into(),
            exposure_mode: ExposureMode::Full,
        });
        assert!(!legacy_space_companion.should_proxy_to_mcp_http("memory_search"));
        assert!(!legacy_space_companion.should_proxy_to_mcp_http("memory_write"));
    }

    #[test]
    fn manage_bot_maps_crud_actions_to_bot_v2_commands_with_compat_aliases() {
        let list_plan = map_manage_bot_to_v2(&json!({ "action": "list", "status": "active" }))
            .expect("list handled")
            .expect("valid list");
        assert_eq!(list_plan.command, "bot_v2.list");
        assert_eq!(list_plan.args, json!({ "status": "active" }));

        let get_plan = map_manage_bot_to_v2(&json!({ "action": "get", "bot_id": "bot-1" }))
            .expect("get handled")
            .expect("valid get");
        assert_eq!(get_plan.command, "bot_v2.get");
        assert_eq!(get_plan.args, json!({ "botId": "bot-1" }));

        let create_plan = map_manage_bot_to_v2(&json!({
            "action": "create",
            "nickname": "Atlas",
            "agent_id": "codex",
            "model": "gpt-5.4",
            "persona_prompt": "You are Atlas.",
            "space_id": "grp-ops"
        }))
        .expect("create handled")
        .expect("valid create");
        assert_eq!(create_plan.command, "bot_v2.create");
        assert_eq!(create_plan.args["request"]["name"], "Atlas");
        assert_eq!(create_plan.args["request"]["defaultAgentId"], "codex");
        assert_eq!(create_plan.args["request"]["defaultModel"], "gpt-5.4");
        assert_eq!(
            create_plan.args["request"]["soulMarkdown"],
            "You are Atlas."
        );
        assert_eq!(create_plan.attach_group_id.as_deref(), Some("grp-ops"));

        let update_plan = map_manage_bot_to_v2(&json!({
            "action": "update",
            "bot_id": "bot-1",
            "nickname": "Atlas V2",
            "model": "claude-opus-4-6",
            "persona_prompt": "Updated persona"
        }))
        .expect("update handled")
        .expect("valid update");
        assert_eq!(update_plan.command, "bot_v2.update");
        assert_eq!(update_plan.args["botId"], "bot-1");
        assert_eq!(update_plan.args["request"]["name"], "Atlas V2");
        assert_eq!(
            update_plan.args["request"]["defaultModel"],
            "claude-opus-4-6"
        );
        assert_eq!(
            update_plan.follow_up_soul.as_deref(),
            Some("Updated persona")
        );

        let delete_plan = map_manage_bot_to_v2(&json!({
            "action": "delete",
            "bot_id": "bot-1",
            "delete_home_dir": true
        }))
        .expect("delete handled")
        .expect("valid delete");
        assert_eq!(delete_plan.command, "bot_v2.delete");
        assert_eq!(
            delete_plan.args,
            json!({ "botId": "bot-1", "deleteHomeDir": true })
        );

        // Broker-only actions must fall through (None)
        assert!(map_manage_bot_to_v2(&json!({ "action": "list_agents" })).is_none());
        assert!(map_manage_bot_to_v2(&json!({ "action": "interrupt" })).is_none());
    }

    #[test]
    fn manage_group_maps_crud_and_membership_actions_to_group_v2_commands() {
        let create_plan = map_manage_group_to_v2(&json!({
            "action": "create",
            "name": "Ops Squad",
            "governance_mode": "lead_coordinated",
            "members": [{ "bot_id": "bot-a", "role": "lead" }]
        }))
        .expect("create handled")
        .expect("valid create");
        assert_eq!(
            create_plan,
            GroupV2CommandPlan::Direct {
                command: "group_v2.create",
                args: json!({
                    "input": {
                        "name": "Ops Squad",
                        "governanceMode": "lead_coordinated",
                        "members": [{ "botId": "bot-a", "role": "lead" }]
                    }
                }),
            }
        );

        let rename_plan = map_manage_group_to_v2(&json!({
            "action": "rename",
            "space_id": "grp-1",
            "name": "Core Ops"
        }))
        .expect("rename handled")
        .expect("valid rename");
        assert_eq!(
            rename_plan,
            GroupV2CommandPlan::Direct {
                command: "group_v2.update",
                args: json!({
                    "groupId": "grp-1",
                    "input": { "name": "Core Ops" }
                }),
            }
        );

        let detail = json!({
            "memberships": [
                { "botId": "bot-a", "role": "lead" },
                { "botId": "bot-b", "role": "member" }
            ]
        });
        let added = apply_group_v2_member_mutation(
            &detail,
            &GroupV2MemberOp::Add {
                bot_id: "bot-c".into(),
                role: "member".into(),
            },
        );
        assert_eq!(added.len(), 3);
        let promoted = apply_group_v2_member_mutation(
            &detail,
            &GroupV2MemberOp::SetLead {
                bot_id: "bot-b".into(),
            },
        );
        assert_eq!(
            promoted,
            vec![
                json!({ "botId": "bot-a", "role": "member" }),
                json!({ "botId": "bot-b", "role": "lead" }),
            ]
        );
        let removed = apply_group_v2_member_mutation(
            &detail,
            &GroupV2MemberOp::Remove {
                bot_id: "bot-a".into(),
            },
        );
        assert_eq!(removed, vec![json!({ "botId": "bot-b", "role": "member" })]);
    }

    #[test]
    fn removed_legacy_v1_collaboration_arms_are_rejected_as_unknown() {
        let companion = Companion::new(Args {
            parent_connection_id: "conn-1".into(),
            socket_path: String::new(),
            token: "tok".into(),
            features: CompanionFeatures::parse(Some("collaboration,space")),
            server_url: None,
            server_token: None,
            conversation_id: None,
            workspace_root: None,
            product: "delegation".into(),
            exposure_mode: ExposureMode::Full,
        });
        for dead_tool in [
            "list_roles",
            "create_role",
            "create_team",
            "create_collaboration_space",
            "post_to_space",
            "handoff",
            "ask_person",
            "resolve_card",
            "list_space_collection",
        ] {
            let err = companion
                .build_message(dead_tool, &json!({}), None)
                .expect_err("dead legacy V1 tool must not match");
            assert!(
                err.contains("unknown tool"),
                "expected unknown tool error for {dead_tool}, got: {err}"
            );
        }
        // Active manage_bot / manage_group remain valid on broker fallback
        assert!(
            companion
                .build_message("manage_bot", &json!({ "action": "list" }), None)
                .is_ok()
        );
        assert!(
            companion
                .build_message("manage_group", &json!({ "action": "list" }), None)
                .is_ok()
        );
    }
}

