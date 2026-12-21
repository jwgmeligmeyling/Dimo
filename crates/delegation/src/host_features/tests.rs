use sqlx::sqlite::SqlitePoolOptions;

use super::*;

#[tokio::test]
async fn manage_bot_create_automatically_posts_bootstrap_dm_to_new_bot() {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("sqlite memory pool");
    sqlx::migrate!("../../crates/db/migrations")
        .run(&pool)
        .await
        .expect("migrations");

    let workspace_id = Uuid::new_v4();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .expect("fk off");
    sqlx::query("INSERT INTO workspaces (id, task_id, branch) VALUES (?, ?, 'main')")
        .bind(workspace_id)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .expect("insert workspace");
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&pool)
        .await
        .expect("fk on");

    let supervisor = collaboration::host_create_space_member(
        &pool,
        collaboration::HostCreateSpaceMember {
            workspace_id,
            space_id: None,
            nickname: "Lander".to_string(),
            role_id: None,
            agent_id: Some("codex".to_string()),
            team_id: None,
            persona_prompt: Some("主管 Bot".to_string()),
            mode_id: None,
            config_values: Some(json!({ "is_supervisor": true })),
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .expect("create supervisor");
    let caller_id =
        Uuid::parse_str(supervisor.conversation_id.as_deref().unwrap()).expect("caller uuid");

    let delivery = collaboration::DeliveryContext::default();
    let on_space_changed = None;
    let created = manage_bot_tool(
        &pool,
        caller_id,
        &json!({
            "action": "create",
            "nickname": "Hailer",
            "persona_prompt": "专门负责邮件管理的助手"
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_bot create");

    let direct_thread_id = created
        .get("direct_thread_id")
        .and_then(Value::as_str)
        .expect("direct_thread_id")
        .to_string();
    let new_bot_cid = created
        .get("conversation_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .expect("new bot conversation_id");

    // Verify the private bootstrap message was posted into `direct:<identity_member_id>`:
    let raw_envelopes: Vec<String> = sqlx::query_scalar(
        "SELECT envelope_json FROM collaboration_space_messages WHERE space_id = ? ORDER BY seq ASC",
    )
    .bind(&direct_thread_id)
    .fetch_all(&pool)
    .await
    .expect("query direct messages");
    assert_eq!(raw_envelopes.len(), 1);
    assert!(raw_envelopes[0].contains("<dimo-private-bootstrap>"));
    assert!(raw_envelopes[0].contains("Lander just created you for the user."));

    // Verify the new bot's conversation received the queued input without XML wrapper tags:
    let queued_inputs: Vec<String> = sqlx::query_scalar(
        "SELECT payload_json FROM conversation_inputs WHERE conversation_id = ? ORDER BY created_at ASC",
    )
    .bind(new_bot_cid)
    .fetch_all(&pool)
    .await
    .expect("query queued inputs");
    assert_eq!(queued_inputs.len(), 1);
    let payload: Value = serde_json::from_str(&queued_inputs[0]).expect("parse payload");
    let text = payload["text"].as_str().expect("input text");
    assert!(
        text.contains("Lander just created you for the user."),
        "{text}"
    );
    assert!(!text.contains("<dimo-private-bootstrap>"), "{text}");
}

#[tokio::test]
async fn manage_bot_list_agents_and_model_thinking_create_update_round_trip() {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("sqlite memory pool");
    sqlx::migrate!("../../crates/db/migrations")
        .run(&pool)
        .await
        .expect("migrations");

    let workspace_id = Uuid::new_v4();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .expect("fk off");
    sqlx::query("INSERT INTO workspaces (id, task_id, branch) VALUES (?, ?, 'main')")
        .bind(workspace_id)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .expect("insert workspace");
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&pool)
        .await
        .expect("fk on");

    // Seed capability catalog for codex with reasoning_effort as thinking option key
    let codex_controls = json!({
        "modes": [
            { "id": "auto", "label": "Auto", "description": "Default mode" },
            { "id": "plan", "label": "Plan", "description": "Plan mode" }
        ],
        "current_mode": "auto",
        "config_options": [
            {
                "key": "model",
                "label": "Model",
                "category": "model",
                "value": "gpt-5.3-codex",
                "choices": [
                    { "value": "gpt-5.3-codex", "label": "GPT-5.3-Codex" },
                    { "value": "gpt-5.4", "label": "GPT-5.4" }
                ]
            },
            {
                "key": "reasoning_effort",
                "label": "Reasoning Effort",
                "category": "thought_level",
                "value": "medium",
                "choices": [
                    { "value": "low", "label": "Low" },
                    { "value": "medium", "label": "Medium" },
                    { "value": "high", "label": "High" },
                    { "value": "xhigh", "label": "Extra High" }
                ]
            }
        ]
    });
    sqlx::query(
        r#"INSERT INTO agent_capability_catalog
           (agent_type, fingerprint, controls_json, generation, retrieved_at)
           VALUES ('codex', 'fp-test', ?, 1, datetime('now'))"#,
    )
    .bind(codex_controls.to_string())
    .execute(&pool)
    .await
    .expect("insert capability catalog");

    let supervisor = collaboration::host_create_space_member(
        &pool,
        collaboration::HostCreateSpaceMember {
            workspace_id,
            space_id: None,
            nickname: "Lander".to_string(),
            role_id: None,
            agent_id: Some("codex".to_string()),
            team_id: None,
            persona_prompt: Some("主管 Bot".to_string()),
            mode_id: None,
            config_values: Some(json!({ "is_supervisor": true })),
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .expect("create supervisor");
    let caller_id =
        Uuid::parse_str(supervisor.conversation_id.as_deref().unwrap()).expect("caller uuid");

    let delivery = collaboration::DeliveryContext::default();
    let on_space_changed = None;

    // 1. Test list_agents
    let listed = manage_bot_tool(
        &pool,
        caller_id,
        &json!({
            "action": "list_agents",
            "agent_id": "codex"
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_bot list_agents");
    assert_eq!(listed["caller_agent_id"], "codex");
    let agents = listed["agents"].as_array().expect("agents array");
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0]["agent_id"], "codex");
    assert_eq!(agents[0]["catalog_available"], true);
    assert_eq!(agents[0]["model_option_key"], "model");
    assert_eq!(agents[0]["thinking_option_key"], "reasoning_effort");
    assert_eq!(agents[0]["models"].as_array().unwrap().len(), 2);
    assert_eq!(agents[0]["thinking_levels"].as_array().unwrap().len(), 4);

    // 2. Test create with model and thinking_level
    let created = manage_bot_tool(
        &pool,
        caller_id,
        &json!({
            "action": "create",
            "nickname": "Coder",
            "agent_id": "codex",
            "mode_id": "auto",
            "model": "gpt-5.4",
            "thinking_level": "high",
            "persona_prompt": "资深编码助手"
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_bot create with model & thinking_level");
    assert_eq!(created["agent_id"], "codex");
    assert_eq!(created["mode_id"], "auto");
    assert_eq!(created["model"], "gpt-5.4");
    assert_eq!(created["thinking_level"], "high");
    assert_eq!(created["config_values"]["model"], "gpt-5.4");
    assert_eq!(created["config_values"]["reasoning_effort"], "high");

    let identity_member_id = created["identity_member_id"]
        .as_str()
        .expect("identity_member_id")
        .to_string();
    let space_id = created["space_id"].as_str().expect("space_id").to_string();

    // 3. Test list_spaces_for_caller returns model, thinking_level, agent_id, mode_id
    let spaces = collaboration::list_spaces_for_caller(&pool, caller_id, Some(&space_id))
        .await
        .expect("list_spaces_for_caller");
    let members = spaces["members"].as_array().expect("space members");
    let coder_row = members
        .iter()
        .find(|m| m["identity_member_id"] == identity_member_id)
        .expect("find Coder in list_spaces");
    assert_eq!(coder_row["agent_id"], "codex");
    assert_eq!(coder_row["mode_id"], "auto");
    assert_eq!(coder_row["model"], "gpt-5.4");
    assert_eq!(coder_row["thinking_level"], "high");

    // 4. Test update with effort alias and new model
    let updated = manage_bot_tool(
        &pool,
        caller_id,
        &json!({
            "action": "update",
            "space_id": space_id,
            "bot_id": identity_member_id,
            "model": "gpt-5.3-codex",
            "effort": "xhigh"
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_bot update model & effort");
    assert_eq!(updated["model"], "gpt-5.3-codex");
    assert_eq!(updated["thinking_level"], "xhigh");
    assert_eq!(updated["config_values"]["model"], "gpt-5.3-codex");
    assert_eq!(updated["config_values"]["reasoning_effort"], "xhigh");
}

#[tokio::test]
async fn manage_bot_and_manage_group_route_to_bot_v2_and_group_v2_tables() {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("sqlite memory pool");
    sqlx::migrate!("../../crates/db/migrations")
        .run(&pool)
        .await
        .expect("migrations");

    // Caller without any legacy V1 supervisor membership exercises direct Bot V2 / Group V2 CRUD.
    let caller_id = Uuid::new_v4();
    let delivery = collaboration::DeliveryContext::default();
    let on_space_changed = None;

    // 1. Create a Bot V2 directly via manage_bot
    let created_bot = manage_bot_tool(
        &pool,
        caller_id,
        &json!({
            "action": "create",
            "nickname": "Atlas",
            "agent_id": "claude-code",
            "model": "claude-sonnet-4-6"
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_bot create v2");
    assert_eq!(created_bot["name"], "Atlas");
    let bot_id = created_bot["id"]
        .as_str()
        .expect("bot v2 id")
        .to_string();
    assert!(
        db::models::bot_v2::BotDb::get_by_id(&pool, &bot_id)
            .await
            .expect("query bots table")
            .is_some()
    );

    // 2. List & get Bot V2
    let listed_bots = manage_bot_tool(
        &pool,
        caller_id,
        &json!({ "action": "list" }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_bot list v2");
    let bots_arr = listed_bots["bots"].as_array().expect("bots array");
    assert_eq!(bots_arr.len(), 1);
    assert_eq!(bots_arr[0]["id"], bot_id);

    let fetched_bot = manage_bot_tool(
        &pool,
        caller_id,
        &json!({ "action": "get", "bot_id": bot_id }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_bot get v2");
    assert_eq!(fetched_bot["name"], "Atlas");
    assert_eq!(fetched_bot["defaultAgentId"], "claude-code");

    // 3. Update Bot V2
    let updated_bot = manage_bot_tool(
        &pool,
        caller_id,
        &json!({
            "action": "update",
            "bot_id": bot_id,
            "name": "Atlas Prime",
            "model": "claude-opus-4-6"
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_bot update v2");
    assert_eq!(updated_bot["name"], "Atlas Prime");
    assert_eq!(updated_bot["defaultModel"], "claude-opus-4-6");

    // 4. Create, rename/update, add_bot, set_lead, remove_bot, list, get, delete Group V2
    let created_group = manage_group_tool(
        &pool,
        caller_id,
        &json!({
            "action": "create",
            "name": "Ops Squad",
            "governance_mode": "lead_coordinated"
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_group create v2");
    let group_id = created_group["group"]["id"]
        .as_str()
        .expect("group v2 id")
        .to_string();
    assert!(
        db::models::bot_v2::GroupSpaceV2Db::get_by_id(&pool, &group_id)
            .await
            .expect("query group_spaces_v2")
            .is_some()
    );

    let added = manage_group_tool(
        &pool,
        caller_id,
        &json!({
            "action": "add_bot",
            "group_id": group_id,
            "bot_id": bot_id
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_group add_bot v2");
    assert_eq!(added["memberships"].as_array().unwrap().len(), 1);
    assert_eq!(added["memberships"][0]["botId"], bot_id);
    assert_eq!(added["memberships"][0]["role"], "member");

    let lead_set = manage_group_tool(
        &pool,
        caller_id,
        &json!({
            "action": "set_lead",
            "group_id": group_id,
            "bot_id": bot_id
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_group set_lead v2");
    assert_eq!(lead_set["memberships"][0]["role"], "lead");

    let renamed = manage_group_tool(
        &pool,
        caller_id,
        &json!({
            "action": "rename",
            "group_id": group_id,
            "name": "Ops Core"
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_group rename v2");
    assert_eq!(renamed["group"]["name"], "Ops Core");

    let removed = manage_group_tool(
        &pool,
        caller_id,
        &json!({
            "action": "remove_bot",
            "group_id": group_id,
            "bot_id": bot_id
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_group remove_bot v2");
    assert!(removed["memberships"].as_array().unwrap().is_empty());

    let deleted_group = manage_group_tool(
        &pool,
        caller_id,
        &json!({
            "action": "delete",
            "group_id": group_id
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_group delete v2");
    assert_eq!(deleted_group["deleted"], true);

    let deleted_bot = manage_bot_tool(
        &pool,
        caller_id,
        &json!({
            "action": "delete",
            "bot_id": bot_id
        }),
        Uuid::new_v4(),
        &delivery,
        &on_space_changed,
    )
    .await
    .expect("manage_bot delete v2");
    assert_eq!(deleted_bot["deleted"], true);
}
