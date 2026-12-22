use std::sync::Arc;

use conversations::collaboration;
use db::{DbPool, models::collaboration_host_store::CollaborationHostStore};
use plugins::CollaborationHost;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{call, new_space, sidebar_host};

struct RecordingWarmer {
    calls: std::sync::Mutex<Vec<Uuid>>,
}

#[async_trait::async_trait]
impl collaboration::SessionProcessWarmup for RecordingWarmer {
    async fn ensure_process(&self, conversation_id: Uuid) -> Result<bool, String> {
        self.calls.lock().expect("calls").push(conversation_id);
        Ok(false)
    }
}

#[tokio::test]
async fn space_warmup_starts_no_turn_and_writes_no_message() {
    let (pool, host, workspace) = sidebar_host().await;
    let store = CollaborationHostStore::from_pool(pool);
    let space = new_space(&host, workspace, "g1").await;
    let warmer = Arc::new(RecordingWarmer {
        calls: std::sync::Mutex::new(Vec::new()),
    });
    host.install_session_warmup(warmer.clone());
    host.install_hot_groups(Arc::new(collaboration::HotGroupTracker::default()));
    let before = store.count_space_messages(&space).await.unwrap();
    let turns_before = store.count_conversation_turns().await.unwrap();
    let result = call(
        &host,
        "space.warmup",
        json!({ "spaceId": space, "content": "开工", "to": [] }),
    )
    .await;
    assert!(result["nicknames"].as_array().is_some());
    let after = store.count_space_messages(&space).await.unwrap();
    let turns_after = store.count_conversation_turns().await.unwrap();
    assert_eq!(after, before);
    assert_eq!(turns_after, turns_before);
    let dm = call(
        &host,
        "space.warmup",
        json!({ "spaceId": "direct:mem-a", "content": "hi", "to": [] }),
    )
    .await;
    assert_eq!(dm["skipped"], json!(true));
}

#[tokio::test]
async fn current_create_member_form_payload_maps_onto_member_definition() {
    let (_pool, host, workspace) = sidebar_host().await;
    let space = new_space(&host, workspace, "g1").await;
    // Exact payload of the current frontend form (source = agent).
    let created = call(
        &host,
        "space.createMember",
        json!({
            "workspaceId": workspace,
            "spaceId": space,
            "nickname": "Alice",
            "source": "agent",
            "agentId": "codex",
            "modeId": "plan",
            "configValues": { "model": "gpt-5" },
            "personaPrompt": "be terse",
            "operationId": Uuid::new_v4(),
        }),
    )
    .await;
    assert_eq!(created["nickname"], json!("Alice"));
    assert_eq!(
        created["space_id"],
        json!(format!("unassigned:{workspace}"))
    );
    let conversation = created["conversation_id"].as_str().unwrap().to_string();
    let identity = created["identity_member_id"].as_str().unwrap().to_string();

    let config = call(&host, "member.config.get", json!({ "memberId": identity })).await;
    assert_eq!(config["config"]["agent_id"], json!("codex"));
    assert_eq!(config["config"]["mode_id"], json!("plan"));
    assert_eq!(config["config"]["config_values"]["model"], json!("gpt-5"));
    assert_eq!(config["config"]["persona_prompt"], json!("be terse"));

    let direct_thread = created["direct_thread_id"].as_str().unwrap().to_string();
    assert_eq!(direct_thread, format!("direct:{identity}"));
    let dm = call(
        &host,
        "member.session.resolve",
        json!({ "memberId": identity, "threadId": direct_thread }),
    )
    .await;
    assert_eq!(dm["conversationId"], json!(conversation));

    // Later group join: per-group session for the same member.
    call(
        &host,
        "space.addMember",
        json!({
            "spaceId": space, "conversationId": conversation, "nickname": "Alice",
            "operationId": Uuid::new_v4(),
        }),
    )
    .await;
    let in_group = call(
        &host,
        "member.session.resolve",
        json!({ "memberId": identity, "threadId": space }),
    )
    .await;
    let group_session = in_group["conversationId"].as_str().unwrap().to_string();
    assert_ne!(group_session, conversation);

    // The joined seat still resolves to the bot identity, so the UI can
    // keep showing the identity's name/avatar instead of the hidden
    // per-thread conversation.
    let listed = call(&host, "space.listMembers", json!({ "spaceId": space })).await;
    let seat = listed["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|member| member["conversation_id"] == json!(group_session))
        .expect("joined seat");
    assert_eq!(seat["nickname"], json!("Alice"));
    assert_eq!(seat["identity_member_id"], json!(identity));

    let sidebar = call(
        &host,
        "thread.listSidebar",
        json!({ "workspaceId": workspace }),
    )
    .await;
    let group = sidebar["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["thread_id"] == json!(space))
        .unwrap()
        .clone();
    assert_eq!(group["kind"], json!("group"));
    assert_eq!(group["name"], json!("g1"));
    assert_eq!(group["members_preview"][0]["member_id"], json!(identity));
    assert_eq!(group["members_preview"][0]["name"], json!("Alice"));
    assert_eq!(
        group["members_preview"][0]["conversation_id"],
        json!(group_session)
    );
    let dm_item = sidebar["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["thread_id"] == json!(direct_thread))
        .unwrap()
        .clone();
    assert_eq!(dm_item["kind"], json!("dm"));
    let members = call(&host, "member.list", json!({ "workspaceId": workspace })).await;
    assert!(
        members["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["member_id"] == json!(identity))
    );
    call(
        &host,
        "member.update",
        json!({ "memberId": identity, "avatar": "🐱", "color": "#f00" }),
    )
    .await;
    let sidebar = call(
        &host,
        "thread.listSidebar",
        json!({ "workspaceId": workspace }),
    )
    .await;
    let group = sidebar["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["thread_id"] == json!(space))
        .unwrap()
        .clone();
    assert_eq!(group["members_preview"][0]["avatar"], json!("🐱"));
    assert_eq!(group["members_preview"][0]["color"], json!("#f00"));
}

#[tokio::test]
async fn current_create_member_form_role_payload_uses_role_config() {
    let (_pool, host, workspace) = sidebar_host().await;
    let role = call(
        &host,
        "role.create",
        json!({
            "name": "Reviewer", "summary": "", "personaPrompt": "review carefully",
            "agentId": "codex", "modeId": "review", "configValues": { "model": "m1" },
        }),
    )
    .await;
    let role_id = role["id"].as_str().unwrap().to_string();
    // Exact payload of the current frontend form (source = role), undecided space.
    let created = call(
        &host,
        "space.createMember",
        json!({
            "workspaceId": workspace,
            "spaceId": format!("unassigned:{workspace}"),
            "nickname": "Rev",
            "source": "role",
            "roleId": role_id,
            "operationId": Uuid::new_v4(),
        }),
    )
    .await;
    let identity = created["identity_member_id"].as_str().unwrap().to_string();
    let config = call(&host, "member.config.get", json!({ "memberId": identity })).await;
    assert_eq!(config["config"]["agent_id"], json!("codex"));
    assert_eq!(config["config"]["mode_id"], json!("review"));
    assert_eq!(config["config"]["config_values"]["model"], json!("m1"));
    assert_eq!(
        config["config"]["persona_prompt"],
        json!("review carefully")
    );

    let sidebar = call(
        &host,
        "thread.listSidebar",
        json!({ "workspaceId": workspace }),
    )
    .await;
    let direct = sidebar["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == json!("dm"))
        .unwrap()
        .clone();
    assert_eq!(direct["thread_id"], json!(format!("direct:{identity}")));
    assert_eq!(direct["name"], json!("Rev"));
    assert_eq!(direct["member"]["member_id"], json!(identity));
    assert_eq!(
        direct["member"]["conversation_id"],
        created["conversation_id"]
    );
    let resolved = call(
        &host,
        "member.session.resolve",
        json!({ "memberId": identity, "threadId": direct["thread_id"] }),
    )
    .await;
    assert_eq!(resolved["conversationId"], created["conversation_id"]);
}

#[tokio::test]
async fn sidebar_sorts_by_activity_and_tracks_unread_and_tag_color() {
    let (pool, host, workspace) = sidebar_host().await;
    let a = new_space(&host, workspace, "A").await;
    let b = new_space(&host, workspace, "B").await;
    let first = call(
        &host,
        "thread.listSidebar",
        json!({ "workspaceId": workspace }),
    )
    .await;
    let items = first["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|item| item["unread_count"] == json!(0)));
    CollaborationHostStore::from_pool(pool.clone())
        .insert_space_message_for_tests(
            &Uuid::new_v4().to_string(),
            &a,
            2,
            &json!({ "content": "hello  from\nagent" }).to_string(),
            "2999-01-01T00:00:00Z",
            "agent",
        )
        .await
        .unwrap();
    call(
        &host,
        "thread.update",
        json!({ "threadId": a, "tagColor": "#22c55e" }),
    )
    .await;
    let listed = call(
        &host,
        "thread.listSidebar",
        json!({ "workspaceId": workspace }),
    )
    .await;
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items[0]["thread_id"], json!(a));
    assert_eq!(items[0]["unread_count"], json!(1));
    assert_eq!(items[0]["tag_color"], json!("#22c55e"));
    assert_eq!(
        items[0]["last_message"]["preview"],
        json!("hello from agent")
    );
    assert_eq!(items[1]["thread_id"], json!(b));
    let read = call(&host, "thread.markRead", json!({ "threadId": a })).await;
    assert_eq!(read["lastReadSeq"], json!(2));
    let listed = call(
        &host,
        "thread.listSidebar",
        json!({ "workspaceId": workspace }),
    )
    .await;
    assert_eq!(listed["items"][0]["unread_count"], json!(0));
    // Existing space.list response shape is unchanged.
    let spaces = call(&host, "space.list", json!({ "workspaceId": workspace })).await;
    let space_obj = spaces["spaces"][0].as_object().unwrap();
    assert!(space_obj.contains_key("space_id"));
    assert!(space_obj.contains_key("name"));
    assert!(space_obj.contains_key("workspace_id"));
}

#[tokio::test]
async fn create_member_yields_one_dm_session_and_one_direct_thread_only() {
    let (pool, host, workspace) = sidebar_host().await;
    let store = CollaborationHostStore::from_pool(pool);
    let space = new_space(&host, workspace, "g").await;
    let sessions_before = store.count_sessions().await.unwrap();
    let spaces_before = store.count_collaboration_spaces().await.unwrap();
    // Current form payload, created from inside a group.
    let created = call(
        &host,
        "space.createMember",
        json!({
            "workspaceId": workspace, "spaceId": space, "nickname": "Solo",
            "source": "agent", "agentId": "codex", "modeId": "", "configValues": {},
            "personaPrompt": "", "operationId": Uuid::new_v4(),
        }),
    )
    .await;
    let identity = created["identity_member_id"].as_str().unwrap().to_string();
    assert_eq!(store.count_sessions().await.unwrap(), sessions_before + 1);
    assert_eq!(
        store.count_collaboration_spaces().await.unwrap(),
        spaces_before
    );
    let bindings = store.list_thread_member_bindings(&identity).await.unwrap();
    assert_eq!(
        bindings,
        vec![(
            format!("direct:{identity}"),
            created["conversation_id"].as_str().unwrap().to_string()
        )]
    );
    let kind = store
        .find_thread_kind(&format!("direct:{identity}"))
        .await
        .unwrap();
    assert_eq!(kind, "direct");
    let in_group = store.count_space_agent_members(&space).await.unwrap();
    assert_eq!(in_group, 0);
    assert_eq!(
        created["direct_thread_id"],
        json!(format!("direct:{identity}"))
    );
}

async fn dm_event(pool: &DbPool, conversation: Uuid, sequence: i64, kind: &str, body: Value) {
    CollaborationHostStore::from_pool(pool.clone())
        .insert_conversation_event_for_tests(conversation, sequence, kind, &body.to_string())
        .await
        .unwrap();
}

#[tokio::test]
async fn dm_sidebar_preview_unread_and_direct_space_routes() {
    let (pool, host, workspace) = sidebar_host().await;
    let created = call(
        &host,
        "space.createMember",
        json!({
            "workspaceId": workspace, "spaceId": format!("unassigned:{workspace}"),
            "nickname": "Alice", "source": "agent", "agentId": "codex", "modeId": "",
            "configValues": {}, "personaPrompt": "", "operationId": Uuid::new_v4(),
        }),
    )
    .await;
    let thread = created["direct_thread_id"].as_str().unwrap().to_string();
    let conversation = Uuid::parse_str(created["conversation_id"].as_str().unwrap()).unwrap();
    let dm_item = |sidebar: Value| {
        sidebar["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["thread_id"] == json!(thread))
            .unwrap()
            .clone()
    };

    let empty = dm_item(
        call(
            &host,
            "thread.listSidebar",
            json!({ "workspaceId": workspace }),
        )
        .await,
    );
    assert_eq!(empty["kind"], json!("dm"));
    assert!(empty["last_message"].is_null());

    let user = |text: &str| json!({ "kind": "user_turn_created", "blocks": [{ "kind": "text", "text": text }] });
    let delta = |text: &str, id: &str| json!({ "kind": "assistant_text_delta", "text": text, "message_id": id });
    dm_event(
        &pool,
        conversation,
        1,
        "user_turn_created",
        user("hello   there"),
    )
    .await;
    dm_event(
        &pool,
        conversation,
        2,
        "tool_call_upsert",
        json!({ "kind": "tool_call_upsert" }),
    )
    .await;
    dm_event(
        &pool,
        conversation,
        3,
        "assistant_text_delta",
        delta("Hi", "m1"),
    )
    .await;
    dm_event(
        &pool,
        conversation,
        4,
        "assistant_text_delta",
        delta(" Alice here", "m1"),
    )
    .await;
    dm_event(
        &pool,
        conversation,
        5,
        "usage_updated",
        json!({ "kind": "usage_updated" }),
    )
    .await;

    let first = dm_item(
        call(
            &host,
            "thread.listSidebar",
            json!({ "workspaceId": workspace }),
        )
        .await,
    );
    assert_eq!(first["last_message"]["preview"], json!("Hi Alice here"));
    assert_eq!(first["last_message"]["origin"], json!("agent"));
    assert_eq!(first["last_message"]["seq"], json!(3));
    assert_eq!(
        first["last_activity_at"],
        first["last_message"]["created_at"]
    );
    assert_eq!(
        first["unread_count"],
        json!(1),
        "reply arrived after the empty-thread baseline"
    );

    let long = "x".repeat(300);
    dm_event(
        &pool,
        conversation,
        6,
        "user_turn_created",
        user("question two"),
    )
    .await;
    dm_event(
        &pool,
        conversation,
        7,
        "assistant_text_delta",
        delta("answer two", "m2"),
    )
    .await;
    dm_event(
        &pool,
        conversation,
        8,
        "assistant_text_delta",
        delta(&long, "m3"),
    )
    .await;
    let second = dm_item(
        call(
            &host,
            "thread.listSidebar",
            json!({ "workspaceId": workspace }),
        )
        .await,
    );
    assert_eq!(second["unread_count"], json!(3));
    assert_eq!(second["last_message"]["seq"], json!(8));
    assert_eq!(
        second["last_message"]["preview"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        120
    );

    let marked = call(
        &host,
        "thread.markRead",
        json!({ "threadId": thread, "seq": 7 }),
    )
    .await;
    assert_eq!(marked["lastReadSeq"], json!(7));
    let after = dm_item(
        call(
            &host,
            "thread.listSidebar",
            json!({ "workspaceId": workspace }),
        )
        .await,
    );
    assert_eq!(after["unread_count"], json!(1));
    call(&host, "thread.markRead", json!({ "threadId": thread })).await;
    let all_read = dm_item(
        call(
            &host,
            "thread.listSidebar",
            json!({ "workspaceId": workspace }),
        )
        .await,
    );
    assert_eq!(all_read["unread_count"], json!(0));
    call(&host, "thread.markUnread", json!({ "threadId": thread })).await;
    let unread_again = dm_item(
        call(
            &host,
            "thread.listSidebar",
            json!({ "workspaceId": workspace }),
        )
        .await,
    );
    assert!(
        unread_again["unread_count"].as_i64().unwrap() > 0,
        "markUnread must restore an unread badge"
    );

    // space.listMessages with spaceId = direct:<id> reads the DM conversation.
    let listed = call(&host, "space.listMessages", json!({ "spaceId": thread })).await;
    let messages = listed["messages"].as_array().unwrap();
    let summary = messages
        .iter()
        .map(|m| {
            (
                m["seq"].as_i64().unwrap(),
                m["origin"].as_str().unwrap().to_string(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        summary,
        vec![
            (1, "user".to_string()),
            (3, "agent".to_string()),
            (6, "user".to_string()),
            (7, "agent".to_string()),
            (8, "agent".to_string()),
        ]
    );
    assert_eq!(messages[0]["envelope"]["content"], json!("hello   there"));
    assert_eq!(messages[1]["envelope"]["content"], json!("Hi Alice here"));
    assert_eq!(listed["conversationId"], json!(conversation.to_string()));
    let since = call(
        &host,
        "space.listMessages",
        json!({ "spaceId": thread, "sinceSeq": 3 }),
    )
    .await;
    assert_eq!(since["messages"].as_array().unwrap().len(), 3);

    dm_event(
        &pool,
        conversation,
        9,
        "user_turn_created",
        user("<dimo-private-bootstrap>\n你是我创建的一个助手\n</dimo-private-bootstrap>"),
    )
    .await;
    let after_bootstrap = call(&host, "space.listMessages", json!({ "spaceId": thread })).await;
    let after_texts: Vec<&str> = after_bootstrap["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["envelope"]["content"].as_str())
        .collect();
    assert!(
        !after_texts
            .iter()
            .any(|text| text.contains("dimo-private-bootstrap"))
    );
    let last = dm_item(
        call(
            &host,
            "thread.listSidebar",
            json!({ "workspaceId": workspace }),
        )
        .await,
    );
    assert_eq!(last["last_message"]["seq"], json!(8));

    // space.post / space.submit with a direct thread queue user input on the DM session.
    let operation = Uuid::new_v4();
    let posted = call(
        &host,
        "space.post",
        json!({
            "spaceId": thread, "content": "ping", "operationId": operation,
        }),
    )
    .await;
    assert_eq!(posted["conversationId"], json!(conversation.to_string()));
    assert!(posted["inputId"].is_string());
    call(
        &host,
        "space.post",
        json!({ "spaceId": thread, "content": "ping", "operationId": operation }),
    )
    .await;
    call(
        &host,
        "space.submit",
        json!({ "threadId": thread, "content": "pong", "operationId": Uuid::new_v4() }),
    )
    .await;
    let store = CollaborationHostStore::from_pool(pool.clone());
    let inputs = store.count_conversation_inputs(conversation).await.unwrap();
    assert_eq!(inputs, 2, "replayed operation is idempotent");
    let dm_rows = store.count_space_messages(&thread).await.unwrap();
    assert_eq!(dm_rows, 2);
}

#[tokio::test]
async fn dm_post_lists_queued_text_and_member_session_appears_in_workspace_list() {
    let (pool, host, workspace) = sidebar_host().await;
    let created = call(
        &host,
        "space.createMember",
        json!({
            "workspaceId": workspace,
            "nickname": "Alice",
            "source": "agent",
            "agentId": "codex",
            "modeId": "",
            "configValues": {},
            "personaPrompt": "",
            "operationId": Uuid::new_v4(),
        }),
    )
    .await;
    let thread = created["direct_thread_id"].as_str().unwrap().to_string();
    let conversation = Uuid::parse_str(created["conversation_id"].as_str().unwrap()).unwrap();

    let sessions = CollaborationHostStore::from_pool(pool.clone())
        .find_sessions_by_workspace_id(workspace)
        .await
        .expect("workspace sessions");
    assert!(
        sessions.iter().any(|session| session.id == conversation),
        "createMember's private-chat session must appear in the workspace session list"
    );

    let operation = Uuid::new_v4();
    let posted = call(
        &host,
        "space.post",
        json!({
            "spaceId": thread,
            "content": "hello from im",
            "operationId": operation,
        }),
    )
    .await;
    assert!(posted["inputId"].is_string());

    let listed = call(&host, "space.listMessages", json!({ "spaceId": thread })).await;
    let messages = listed["messages"].as_array().expect("messages");
    let ping = messages
        .iter()
        .find(|message| message["envelope"]["content"].as_str() == Some("hello from im"))
        .expect("queued DM must list as a user message before the turn starts");
    assert_eq!(ping["origin"], json!("user"));
    assert_eq!(ping["operationId"], json!(operation.to_string()));
    let receipts = ping["receipts"].as_array().expect("receipts");
    assert_eq!(receipts[0]["delivered"], json!("queued"));

    let sidebar = call(
        &host,
        "thread.listSidebar",
        json!({ "workspaceId": workspace }),
    )
    .await;
    let item = sidebar["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["thread_id"] == json!(thread))
        .expect("dm sidebar row");
    assert_eq!(item["last_message"]["preview"], json!("hello from im"));
    assert_eq!(item["last_message"]["origin"], json!("user"));
}

#[tokio::test]
async fn contact_groups_crud_reorder_and_thread_filing() {
    let (_pool, host, workspace) = sidebar_host().await;
    let space = new_space(&host, workspace, "g").await;
    let created = call(
        &host,
        "space.createMember",
        json!({
            "workspaceId": workspace, "spaceId": format!("unassigned:{workspace}"),
            "nickname": "Bob", "source": "agent", "agentId": "codex", "modeId": "",
            "configValues": {}, "personaPrompt": "", "operationId": Uuid::new_v4(),
        }),
    )
    .await;
    let dm = created["direct_thread_id"].as_str().unwrap().to_string();
    let group_of = |sidebar: Value, id: &str| {
        sidebar["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["thread_id"] == json!(id))
            .unwrap()["group_id"]
            .clone()
    };

    let work = call(
        &host,
        "contactGroup.create",
        json!({ "workspaceId": workspace, "name": " Work " }),
    )
    .await["group"]
        .clone();
    let home = call(
        &host,
        "contactGroup.create",
        json!({ "workspaceId": workspace, "name": "Home" }),
    )
    .await["group"]
        .clone();
    assert_eq!(work["name"], json!("Work"));
    assert_eq!(
        (work["sort_order"].clone(), home["sort_order"].clone()),
        (json!(0), json!(1))
    );
    let work_id = work["group_id"].as_str().unwrap().to_string();
    let home_id = home["group_id"].as_str().unwrap().to_string();
    assert!(
        host.call(
            "host",
            "collaboration",
            "contactGroup.create",
            json!({ "workspaceId": workspace, "name": "  " })
        )
        .await
        .is_err()
    );

    let renamed = call(
        &host,
        "contactGroup.rename",
        json!({ "groupId": work_id, "name": "Job" }),
    )
    .await;
    assert_eq!(renamed["group"]["name"], json!("Job"));

    let order = call(
        &host,
        "contactGroup.reorder",
        json!({ "workspaceId": workspace, "groupIds": [home_id, work_id] }),
    )
    .await;
    let names: Vec<_> = order["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, vec!["Home", "Job"]);
    assert!(
        host.call(
            "host",
            "collaboration",
            "contactGroup.reorder",
            json!({ "workspaceId": workspace, "groupIds": [home_id] })
        )
        .await
        .is_err()
    );
    let listed = call(
        &host,
        "contactGroup.list",
        json!({ "workspaceId": workspace }),
    )
    .await;
    assert_eq!(listed["groups"][0]["group_id"], json!(home_id));

    let sidebar = call(
        &host,
        "thread.listSidebar",
        json!({ "workspaceId": workspace }),
    )
    .await;
    assert!(group_of(sidebar.clone(), &dm).is_null());
    assert!(group_of(sidebar, &space).is_null());

    call(
        &host,
        "thread.setGroup",
        json!({ "threadId": dm, "groupId": work_id }),
    )
    .await;
    call(
        &host,
        "thread.setGroup",
        json!({ "threadId": space, "groupId": work_id }),
    )
    .await;
    let sidebar = call(
        &host,
        "thread.listSidebar",
        json!({ "workspaceId": workspace }),
    )
    .await;
    assert_eq!(group_of(sidebar.clone(), &dm), json!(work_id));
    assert_eq!(group_of(sidebar, &space), json!(work_id));

    call(
        &host,
        "thread.setGroup",
        json!({ "threadId": space, "groupId": home_id }),
    )
    .await;
    call(
        &host,
        "thread.setGroup",
        json!({ "threadId": dm, "groupId": null }),
    )
    .await;
    let sidebar = call(
        &host,
        "thread.listSidebar",
        json!({ "workspaceId": workspace }),
    )
    .await;
    assert!(group_of(sidebar.clone(), &dm).is_null());
    assert_eq!(group_of(sidebar, &space), json!(home_id));

    assert!(
        host.call(
            "host",
            "collaboration",
            "thread.setGroup",
            json!({ "threadId": "direct:nope", "groupId": home_id })
        )
        .await
        .is_err()
    );
    assert!(
        host.call(
            "host",
            "collaboration",
            "thread.setGroup",
            json!({ "threadId": dm, "groupId": "nope" })
        )
        .await
        .is_err()
    );
    let other = call(
        &host,
        "contactGroup.create",
        json!({ "workspaceId": Uuid::new_v4(), "name": "Else" }),
    )
    .await["group"]["group_id"]
        .clone();
    assert!(
        host.call(
            "host",
            "collaboration",
            "thread.setGroup",
            json!({ "threadId": dm, "groupId": other })
        )
        .await
        .is_err()
    );

    let deleted = call(&host, "contactGroup.delete", json!({ "groupId": home_id })).await;
    assert_eq!(deleted["ungroupedThreadIds"], json!([space]));
    let sidebar = call(
        &host,
        "thread.listSidebar",
        json!({ "workspaceId": workspace }),
    )
    .await;
    assert!(group_of(sidebar, &space).is_null());
    let listed = call(
        &host,
        "contactGroup.list",
        json!({ "workspaceId": workspace }),
    )
    .await;
    assert_eq!(listed["groups"].as_array().unwrap().len(), 1);
    assert!(
        host.call(
            "host",
            "collaboration",
            "contactGroup.delete",
            json!({ "groupId": home_id })
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn dm_mentions_share_one_message_and_wake_each_recipient_once_on_replay() {
    check_dm_mentions(json!(["@Bob", "Bob", "@Alice"]), json!([])).await;
}

#[tokio::test]
async fn dm_mentions_report_unknown_names_without_dropping_valid_recipients() {
    check_dm_mentions(json!(["Unknown", "Bob", "@alice"]), json!(["Unknown"])).await;
}

async fn dm_member(host: &super::HostCollaborationHost, workspace: Uuid, nickname: &str) -> Value {
    call(
        host,
        "space.createMember",
        json!({
            "workspaceId": workspace, "nickname": nickname, "source": "agent",
            "agentId": "codex", "operationId": Uuid::new_v4(),
        }),
    )
    .await
}

async fn check_dm_mentions(mut to: Value, unresolved: Value) {
    let (pool, host, workspace) = sidebar_host().await;
    let alice = dm_member(&host, workspace, "Alice").await;
    let bob = dm_member(&host, workspace, "Bob").await;
    to.as_array_mut()
        .unwrap()
        .push(alice["conversation_id"].clone());
    let thread = alice["direct_thread_id"].as_str().unwrap();
    let operation = Uuid::new_v4();
    let input = json!({
        "spaceId": thread, "operationId": operation, "content": "@Bob please review",
        "to": to,
    });
    let posted = call(&host, "space.post", input.clone()).await;
    let replay = call(&host, "space.submit", input.clone()).await;
    assert_eq!(posted["messageId"], json!(operation));
    assert_eq!(replay["seq"], posted["seq"]);
    let store = CollaborationHostStore::from_pool(pool.clone());
    assert_eq!(store.count_space_messages(thread).await.unwrap(), 1);
    assert_eq!(posted["unresolvedMentions"], unresolved);
    assert_eq!(replay["unresolvedMentions"], unresolved);
    for member in [&alice, &bob] {
        let id = Uuid::parse_str(member["conversation_id"].as_str().unwrap()).unwrap();
        assert_eq!(store.count_conversation_inputs(id).await.unwrap(), 1);
    }
    assert_eq!(
        store
            .count_space_messages(bob["direct_thread_id"].as_str().unwrap())
            .await
            .unwrap(),
        1
    );
    let primary = posted["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|delivery| delivery["conversation_id"] == alice["conversation_id"])
        .unwrap();
    assert!(posted["inputId"].is_string());
    assert_eq!(posted["inputId"], primary["input_id"]);
    let owner = Uuid::parse_str(alice["conversation_id"].as_str().unwrap()).unwrap();
    let history = conversations::collaboration_sidebar::list_dm_messages(&pool, owner, None, None)
        .await
        .unwrap();
    assert_eq!(json!(history[0].delivered), primary["state"]);
    assert_eq!(posted["receipts"].as_array().unwrap().len(), 2);
    for query in [
        json!({"spaceId": thread}),
        json!({"spaceId": thread, "sinceSeq": 0}),
    ] {
        let listed = call(&host, "space.listMessages", query).await;
        let messages = listed["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["id"], posted["messageId"]);
        assert_eq!(messages[0]["receipts"], posted["receipts"]);
        assert_eq!(
            messages[0]["envelope"]["crossChatSentTo"][0]["id"],
            bob["direct_thread_id"]
        );
    }

    let received = call(
        &host,
        "space.listMessages",
        json!({"spaceId": bob["direct_thread_id"]}),
    )
    .await;
    let notice = &received["messages"][0]["envelope"];
    assert_eq!(notice["content"], "");
    assert_eq!(notice["crossChatReceivedFrom"][0]["id"], thread);

    let mut changed = input;
    changed["to"] = json!([]);
    let conflict = host
        .call("host", "collaboration", "space.post", changed)
        .await
        .unwrap_err();
    assert_eq!(conflict.code(), "conversation_control_failed");
    assert_eq!(store.count_space_messages(thread).await.unwrap(), 1);
}

#[tokio::test]
async fn dm_retry_does_not_deliver_to_a_newly_created_member() {
    let (pool, host, workspace) = sidebar_host().await;
    let alice = dm_member(&host, workspace, "Alice").await;
    let thread = alice["direct_thread_id"].as_str().unwrap();
    let input = json!({
        "spaceId": thread, "operationId": Uuid::new_v4(), "content": "hello", "to": ["Carol"],
    });
    let posted = call(&host, "space.post", input.clone()).await;
    let carol = dm_member(&host, workspace, "Carol").await;
    let replay = call(&host, "space.post", input).await;
    assert_eq!(replay["seq"], posted["seq"]);
    assert_eq!(replay["unresolvedMentions"], json!(["Carol"]));
    let store = CollaborationHostStore::from_pool(pool);
    assert_eq!(store.count_space_messages(thread).await.unwrap(), 1);
    assert_eq!(
        store
            .count_space_messages(carol["direct_thread_id"].as_str().unwrap())
            .await
            .unwrap(),
        0
    );
    let id = Uuid::parse_str(carol["conversation_id"].as_str().unwrap()).unwrap();
    assert_eq!(store.count_conversation_inputs(id).await.unwrap(), 0);
}
