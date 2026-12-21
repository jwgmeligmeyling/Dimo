use super::*;

pub(super) async fn manage_bot_tool(
    pool: &SqlitePool,
    caller_id: Uuid,
    arguments: &Value,
    operation_id: Uuid,
    delivery: &collaboration::DeliveryContext,
    on_space_changed: &Option<SpaceChangedCallback>,
) -> Result<Value, collaboration::CollaborationError> {
    let action = arguments
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    let space_id = first_nonempty_arg(arguments, &["space_id", "group_id", "groupId"]);
    let nickname = first_nonempty_arg(arguments, &["nickname", "name"]);
    let mut bot_ref = first_nonempty_arg(
        arguments,
        &[
            "bot_id",
            "botId",
            "id",
            "conversation_id",
            "member_id",
            "identity_member_id",
            "slug",
        ],
    );
    if bot_ref.is_empty() && action != "create" && action != "update" {
        bot_ref = nickname.clone();
    }
    match action {
        "list" => {
            ensure_v2_tables(pool).await?;
            let status_filter = optional_arg(arguments, "status").map(|s| s.to_ascii_lowercase());
            let mut bots = BotDb::list(pool, None).await.map_err(collab_db_err)?;
            if let Some(filter) = status_filter.as_deref() {
                bots.retain(|b| b.status.as_str() == filter);
            }
            let count = bots.len();
            Ok(json!({ "bots": bots, "count": count }))
        }
        "get" => {
            if bot_ref.is_empty() {
                return Err(missing_arg("bot_id"));
            }
            let bot_id = resolve_bot_v2_id(pool, &bot_ref)
                .await
                .ok_or_else(|| collaboration::CollaborationError::new("not_found", "bot was not found"))?;
            let bot = BotDb::get_by_id(pool, &bot_id)
                .await
                .map_err(collab_db_err)?
                .ok_or_else(|| collaboration::CollaborationError::new("not_found", "bot was not found"))?;
            Ok(serde_json::to_value(bot).unwrap_or_else(|_| json!({ "id": bot_id })))
        }
        "list_agents" | "list_options" => {
            let agent_filter = optional_arg(arguments, "agent_id");
            collaboration::list_available_bot_agents(pool, caller_id, agent_filter.as_deref()).await
        }
        "create" => {
            if nickname.is_empty() {
                return Err(missing_arg("nickname"));
            }
            let requested_agent_id = optional_arg(arguments, "agent_id")
                .or_else(|| optional_arg(arguments, "default_agent_id"))
                .or_else(|| optional_arg(arguments, "defaultAgentId"));
            let model = optional_arg(arguments, "model")
                .or_else(|| optional_arg(arguments, "default_model"))
                .or_else(|| optional_arg(arguments, "defaultModel"));
            let requested_slug = optional_arg(arguments, "slug");
            let is_supervisor = arguments
                .get("is_supervisor")
                .or_else(|| arguments.get("isSupervisor"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let thinking_level = optional_arg(arguments, "thinking_level")
                .or_else(|| optional_arg(arguments, "effort"));
            let raw_config_values = arguments.get("config_values").filter(|v| v.is_object());
            let config_values =
                if model.is_some() || thinking_level.is_some() || raw_config_values.is_some() {
                    let thinking_key = collaboration::resolve_agent_thinking_option_key(
                        pool,
                        requested_agent_id.as_deref(),
                        Some(caller_id),
                    )
                    .await;
                    Some(collaboration::merge_bot_config_values(
                        None,
                        raw_config_values,
                        model.as_deref(),
                        thinking_level.as_deref(),
                        &thinking_key,
                    ))
                } else {
                    None
                };
            let v1_result = collaboration::create_space_member(
                pool,
                caller_id,
                collaboration::CreateSpaceMemberRequest {
                    nickname: nickname.clone(),
                    role_id: optional_arg(arguments, "role_id"),
                    agent_id: requested_agent_id.clone(),
                    team_id: optional_arg(arguments, "team_id"),
                    mode_id: optional_arg(arguments, "mode_id"),
                    config_values,
                    persona_prompt: optional_arg(arguments, "persona_prompt")
                        .or_else(|| optional_arg(arguments, "soul_markdown"))
                        .or_else(|| optional_arg(arguments, "soulMarkdown")),
                    operation_id,
                },
            )
            .await;

            let mut created = match v1_result {
                Ok(v1_created) => v1_created,
                Err(err) if err.code == "not_found" => {
                    // Standalone Bot V2 creation (no legacy V1 workspace/session for caller).
                    let bot_v2 = upsert_bot_v2_record(
                        pool,
                        None,
                        &nickname,
                        requested_slug.as_deref(),
                        requested_agent_id.as_deref(),
                        model.as_deref(),
                        is_supervisor,
                    )
                    .await?;
                    let bot_id = bot_v2["id"].as_str().unwrap_or_default().to_string();
                    if !space_id.is_empty()
                        && let Some(group_id) = resolve_group_v2_id(pool, &space_id).await
                    {
                        let _ = upsert_group_v2_membership(pool, &group_id, &bot_id, "member").await;
                    }
                    return Ok(json!({
                        "id": bot_id,
                        "bot_id": bot_id,
                        "slug": bot_v2["slug"],
                        "name": bot_v2["name"],
                        "default_agent_id": bot_v2["defaultAgentId"],
                        "default_model": bot_v2["defaultModel"],
                        "bot": bot_v2,
                    }));
                }
                Err(err) => return Err(err),
            };
            let mut creator_name =
                conversations::collaboration_sidebar::identity_member_name_of_conversation(
                    pool, caller_id,
                )
                .await
                .ok()
                .flatten()
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty());
            if creator_name.is_none() {
                creator_name = collaboration::conversation_persona(pool, caller_id)
                    .await
                    .ok()
                    .flatten()
                    .map(|persona| persona.name.trim().to_string())
                    .filter(|name| !name.is_empty());
            }
            let identity_member_id = created
                .get("identity_member_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            // Mirror newly created bot into Bot V2 `bots` table so it appears immediately in Bot V2 UI.
            if let Ok(bot_v2) = upsert_bot_v2_record(
                pool,
                identity_member_id.as_deref(),
                &nickname,
                requested_slug.as_deref(),
                requested_agent_id.as_deref(),
                model.as_deref(),
                is_supervisor,
            )
            .await
                && let Some(object) = created.as_object_mut()
            {
                if let Some(id) = bot_v2.get("id").and_then(Value::as_str) {
                    object.insert("bot_id".into(), json!(id));
                }
                object.insert("bot_v2".into(), bot_v2);
            }
            if let Some(created_space_id) = created
                .get("space_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                emit_space_changed(
                    pool,
                    on_space_changed,
                    created_space_id,
                    identity_member_id.clone(),
                )
                .await;
            }
            if let Some(direct_thread_id) = created
                .get("direct_thread_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let bootstrap = collaboration::build_bot_bootstrap_prompt(
                    conversations::UiLocale::current(),
                    creator_name.as_deref(),
                    false,
                );
                if let Err(error) = collaboration::post_direct_message_with(
                    pool,
                    collaboration::PostDirectMessage {
                        thread_id: direct_thread_id.to_string(),
                        content: bootstrap,
                        summary: None,
                        in_reply_to: None,
                        operation_id: Uuid::new_v5(&operation_id, b"bootstrap_dm"),
                    },
                    delivery,
                )
                .await
                {
                    tracing::warn!(
                        %caller_id,
                        %direct_thread_id,
                        error = %error.message,
                        "failed to send bootstrap greeting to newly created bot"
                    );
                } else {
                    emit_space_changed(
                        pool,
                        on_space_changed,
                        direct_thread_id,
                        identity_member_id.clone(),
                    )
                    .await;
                }
            }
            record_provisioned_bot_for_caller(pool, caller_id, &nickname, &created, delivery).await;
            if is_manageable_group(&space_id) {
                let conversation_id = created
                    .get("conversation_id")
                    .and_then(Value::as_str)
                    .and_then(|value| Uuid::parse_str(value).ok())
                    .ok_or_else(|| {
                        collaboration::CollaborationError::new(
                            "not_found",
                            "conversation was not found",
                        )
                    })?;
                let add_operation_id = Uuid::new_v5(&operation_id, b"add_space_member");
                let member = collaboration::add_space_member(
                    pool,
                    caller_id,
                    &space_id,
                    conversation_id,
                    &nickname,
                    add_operation_id,
                )
                .await?;
                if let (Some(group_v2_id), Some(bot_v2_id)) = (
                    resolve_group_v2_id(pool, &space_id).await,
                    identity_member_id.as_deref(),
                ) {
                    let _ = upsert_group_v2_membership(pool, &group_v2_id, bot_v2_id, "member").await;
                }
                emit_space_changed(
                    pool,
                    on_space_changed,
                    &space_id,
                    Some(member.member_id.clone()),
                )
                .await;
                record_provisioned_group_for_caller(pool, caller_id, &space_id, None, delivery)
                    .await;
                let mut joined = created;
                if let Some(object) = joined.as_object_mut() {
                    object.insert("space_id".into(), json!(space_id));
                    object.insert("member_id".into(), json!(member.member_id));
                }
                return Ok(joined);
            }
            Ok(created)
        }
        "update" => {
            let persona = optional_arg(arguments, "persona_prompt")
                .or_else(|| optional_arg(arguments, "soul_markdown"))
                .or_else(|| optional_arg(arguments, "soulMarkdown"));
            let mode_id = optional_arg(arguments, "mode_id");
            let agent_id = optional_arg(arguments, "agent_id")
                .or_else(|| optional_arg(arguments, "default_agent_id"))
                .or_else(|| optional_arg(arguments, "defaultAgentId"));
            let model = optional_arg(arguments, "model")
                .or_else(|| optional_arg(arguments, "default_model"))
                .or_else(|| optional_arg(arguments, "defaultModel"));
            let status = optional_arg(arguments, "status");
            let is_supervisor = arguments
                .get("is_supervisor")
                .or_else(|| arguments.get("isSupervisor"))
                .and_then(Value::as_bool);
            let thinking_level = optional_arg(arguments, "thinking_level")
                .or_else(|| optional_arg(arguments, "effort"));
            let raw_config_values = arguments.get("config_values").filter(|v| v.is_object());
            let has_config_mutation = persona.is_some()
                || mode_id.is_some()
                || agent_id.is_some()
                || model.is_some()
                || status.is_some()
                || is_supervisor.is_some()
                || thinking_level.is_some()
                || raw_config_values.is_some();
            if nickname.is_empty() && !has_config_mutation {
                return Err(missing_arg("nickname"));
            }

            // Direct Bot V2 update when targeting a Bot V2 record without a legacy V1 conversation.
            let v1_target = if bot_ref.is_empty() {
                Ok(caller_id)
            } else {
                collaboration::resolve_bot_conversation(pool, caller_id, &space_id, &bot_ref)
                    .await
                    .map(|(cid, _)| cid)
            };
            let target_id = match v1_target {
                Ok(id) => id,
                Err(_) if !bot_ref.is_empty() => {
                    if let Some(bot_v2_id) = resolve_bot_v2_id(pool, &bot_ref).await {
                        let updated_bot = update_bot_v2_record(
                            pool,
                            &bot_v2_id,
                            (!nickname.is_empty()).then_some(nickname.as_str()),
                            agent_id.as_deref(),
                            model.as_deref(),
                            status.as_deref(),
                            is_supervisor,
                        )
                        .await?;
                        return Ok(json!({
                            "updated": true,
                            "id": bot_v2_id,
                            "bot_id": bot_v2_id,
                            "name": updated_bot["name"],
                            "defaultAgentId": updated_bot["defaultAgentId"],
                            "defaultModel": updated_bot["defaultModel"],
                            "bot": updated_bot,
                        }));
                    }
                    return Err(collaboration::CollaborationError::new(
                        "not_found",
                        "bot was not found",
                    ));
                }
                Err(err) => return Err(err),
            };
            let caller_identity = collaboration::identity_member_id_for_conversation(
                pool,
                Some(&caller_id.to_string()),
            )
            .await?;
            let target_identity = collaboration::identity_member_id_for_conversation(
                pool,
                Some(&target_id.to_string()),
            )
            .await?;
            let is_self = target_id == caller_id
                || (caller_identity.is_some() && caller_identity == target_identity);
            if !is_self || has_config_mutation {
                collaboration::require_workspace_supervisor(
                    pool,
                    caller_id,
                    ("update another bot or change persona, agent, mode, model or thinking settings", "update another bot or modify persona/agent/mode/model/thinking settings (修改其他 Bot 或变更人设/模型/思考程度配置)"),
                )
                .await?;
            }
            let mut result = json!({ "updated": true, "conversation_id": target_id });
            if !nickname.is_empty() {
                if space_id.is_empty() {
                    return Err(missing_arg("space_id"));
                }
                let rename_space_id = if !is_self
                    && space_id.starts_with("direct:")
                    && let Some(ref tid) = target_identity
                {
                    format!("direct:{tid}")
                } else {
                    space_id.clone()
                };
                let member = collaboration::set_space_identity(
                    pool,
                    target_id,
                    &rename_space_id,
                    &nickname,
                    operation_id,
                )
                .await?;
                emit_space_changed(
                    pool,
                    on_space_changed,
                    &rename_space_id,
                    Some(member.member_id.clone()),
                )
                .await;
                result = serde_json::to_value(&member).unwrap_or(result);
            }
            if has_config_mutation {
                let identity = target_identity.clone().ok_or_else(|| {
                    collaboration::CollaborationError::new("not_found", "member was not found")
                })?;
                let mut config = collaboration::load_member_session_config(pool, &identity)
                    .await?
                    .unwrap_or(collaboration::MemberSessionConfig {
                        agent_id: None,
                        mode_id: None,
                        config_values: json!({}),
                        persona_prompt: None,
                    });
                if let Some(persona) = persona {
                    config.persona_prompt = Some(persona);
                }
                if let Some(mode_id) = mode_id {
                    config.mode_id = Some(mode_id);
                }
                if let Some(agent_id) = agent_id.clone() {
                    config.agent_id = Some(agent_id);
                }
                if model.is_some() || thinking_level.is_some() || raw_config_values.is_some() {
                    let thinking_key = collaboration::resolve_agent_thinking_option_key(
                        pool,
                        config.agent_id.as_deref(),
                        Some(target_id),
                    )
                    .await;
                    config.config_values = collaboration::merge_bot_config_values(
                        Some(&config.config_values),
                        raw_config_values,
                        model.as_deref(),
                        thinking_level.as_deref(),
                        &thinking_key,
                    );
                }
                let saved =
                    collaboration::set_member_session_config(pool, &identity, config).await?;
                if let Some(object) = result.as_object_mut() {
                    object.insert("identity_member_id".into(), json!(identity));
                    collaboration::enrich_member_json_with_session_config(object, Some(&saved));
                    object.insert(
                        "session_config".into(),
                        serde_json::to_value(saved).unwrap_or(json!({})),
                    );
                }
            } else if let Some(ref tid) = target_identity
                && let Ok(Some(existing_cfg)) =
                    collaboration::load_member_session_config(pool, tid).await
                && let Some(object) = result.as_object_mut()
            {
                collaboration::enrich_member_json_with_session_config(object, Some(&existing_cfg));
            }
            // Mirror update into Bot V2 `bots` table when a matching Bot V2 record exists.
            if let Some(v2_id) = match target_identity.as_deref() {
                Some(tid) => resolve_bot_v2_id(pool, tid).await,
                None => resolve_bot_v2_id(pool, &bot_ref).await,
            } && let Ok(updated_bot) = update_bot_v2_record(
                pool,
                &v2_id,
                (!nickname.is_empty()).then_some(nickname.as_str()),
                agent_id.as_deref(),
                model.as_deref(),
                status.as_deref(),
                is_supervisor,
            )
            .await
                && let Some(object) = result.as_object_mut()
            {
                object.insert("bot_id".into(), json!(v2_id));
                object.insert("bot_v2".into(), updated_bot);
            }
            Ok(result)
        }
        "delete" => {
            if bot_ref.is_empty() {
                return Err(missing_arg("bot_id"));
            }
            if space_id.is_empty() {
                if let Some(bot_v2_id) = resolve_bot_v2_id(pool, &bot_ref).await {
                    let deleted = BotDb::delete(pool, &bot_v2_id)
                        .await
                        .map_err(collab_db_err)?;
                    return Ok(json!({ "deleted": deleted, "bot_id": bot_v2_id }));
                }
                return Err(missing_arg("space_id"));
            }
            let result = collaboration::delete_space_member(
                pool,
                caller_id,
                &space_id,
                &bot_ref,
                operation_id,
            )
            .await?;
            if let Some(v2_id) = resolve_bot_v2_id(pool, &bot_ref).await {
                let _ = BotDb::delete(pool, &v2_id).await;
            }
            let member = result
                .get("member_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            emit_space_changed(pool, on_space_changed, &space_id, member).await;
            Ok(result)
        }
        "interrupt" => {
            if bot_ref.is_empty() {
                return Err(missing_arg("bot_id"));
            }
            if space_id.is_empty() {
                return Err(missing_arg("space_id"));
            }
            let reason = optional_arg(arguments, "reason");
            let result = collaboration::interrupt_space_member_turn(
                pool,
                &space_id,
                caller_id,
                &bot_ref,
                reason.as_deref(),
                delivery,
            )
            .await?;
            emit_space_changed(
                pool,
                on_space_changed,
                &space_id,
                Some(result.member_id.clone()),
            )
            .await;
            Ok(serde_json::to_value(result).unwrap_or(json!({})))
        }
        _ => Err(collaboration::CollaborationError::new(
            "invalid_argument",
            "unknown manage_bot action",
        )),
    }
}

pub(super) async fn manage_group_tool(
    pool: &SqlitePool,
    caller_id: Uuid,
    arguments: &Value,
    operation_id: Uuid,
    delivery: &collaboration::DeliveryContext,
    on_space_changed: &Option<SpaceChangedCallback>,
) -> Result<Value, collaboration::CollaborationError> {
    let action = arguments
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    let space_id = first_nonempty_arg(arguments, &["group_id", "groupId", "space_id", "id"]);
    let name = first_nonempty_arg(arguments, &["name"]);
    let nickname = first_nonempty_arg(arguments, &["nickname"]);
    let mut bot_ref = first_nonempty_arg(
        arguments,
        &[
            "bot_id",
            "botId",
            "conversation_id",
            "member_id",
            "identity_member_id",
            "slug",
        ],
    );
    if bot_ref.is_empty() {
        bot_ref = nickname.clone();
    }
    match action {
        "list" => {
            ensure_v2_tables(pool).await?;
            let status_filter = optional_arg(arguments, "status").map(|s| s.to_ascii_lowercase());
            let mut groups = GroupSpaceV2Db::list(pool, None)
                .await
                .map_err(collab_db_err)?;
            if let Some(filter) = status_filter.as_deref() {
                groups.retain(|g| g.status.as_str() == filter);
            }
            let count = groups.len();
            Ok(json!({ "groups": groups, "count": count }))
        }
        "get" => {
            if space_id.is_empty() {
                return Err(missing_arg("group_id"));
            }
            let group_id = resolve_group_v2_id(pool, &space_id).await.ok_or_else(|| {
                collaboration::CollaborationError::new("not_found", "group space was not found")
            })?;
            group_v2_detail_json(pool, &group_id).await
        }
        "create" => {
            if name.is_empty() {
                return Err(missing_arg("name"));
            }
            let requested_slug = optional_arg(arguments, "slug");
            let governance_mode = optional_arg(arguments, "governance_mode")
                .or_else(|| optional_arg(arguments, "governanceMode"));
            let tag_hue = optional_arg(arguments, "tag_hue")
                .or_else(|| optional_arg(arguments, "tagHue"));

            let v1_allowed = collaboration::require_workspace_supervisor(
                pool,
                caller_id,
                ("create group spaces", "create group spaces (创建群组)"),
            )
            .await;
            match v1_allowed {
                Ok(()) => {
                    let space = collaboration::create_collaboration_space(
                        pool,
                        caller_id,
                        &name,
                        operation_id,
                    )
                    .await?;
                    let _ = upsert_group_v2_record(
                        pool,
                        Some(&space.space_id),
                        &space.name,
                        requested_slug.as_deref(),
                        governance_mode.as_deref(),
                        tag_hue.as_deref(),
                    )
                    .await;
                    emit_space_changed(pool, on_space_changed, &space.space_id, None).await;
                    record_provisioned_group_for_caller(
                        pool,
                        caller_id,
                        &space.space_id,
                        Some(&space.name),
                        delivery,
                    )
                    .await;
                    Ok(serde_json::to_value(space).unwrap_or(json!({})))
                }
                Err(err) if err.code == "not_found" => {
                    // Standalone Group V2 creation when caller is not inside a legacy V1 workspace.
                    upsert_group_v2_record(
                        pool,
                        None,
                        &name,
                        requested_slug.as_deref(),
                        governance_mode.as_deref(),
                        tag_hue.as_deref(),
                    )
                    .await
                }
                Err(err) => Err(err),
            }
        }
        "rename" | "update" => {
            if space_id.is_empty() {
                return Err(missing_arg("space_id"));
            }
            let governance_mode = optional_arg(arguments, "governance_mode")
                .or_else(|| optional_arg(arguments, "governanceMode"));
            let tag_hue = optional_arg(arguments, "tag_hue")
                .or_else(|| optional_arg(arguments, "tagHue"));
            let status = optional_arg(arguments, "status");
            if action == "rename" && name.is_empty() {
                return Err(missing_arg("name"));
            }
            if action == "rename"
                && collaboration::require_supervisor_or_group_admin(pool, caller_id, &space_id)
                    .await
                    .is_ok()
                && let Ok(space) =
                    collaboration::rename_workspace_space(pool, &space_id, &name).await
            {
                if let Some(group_v2_id) = resolve_group_v2_id(pool, &space_id).await {
                    let _ = sqlx::query(
                        "UPDATE group_spaces_v2 SET name = ?, updated_at = ? WHERE id = ?",
                    )
                    .bind(&name)
                    .bind(Utc::now().to_rfc3339())
                    .bind(&group_v2_id)
                    .execute(pool)
                    .await;
                }
                emit_space_changed(pool, on_space_changed, &space_id, None).await;
                return Ok(serde_json::to_value(space).unwrap_or(json!({})));
            }
            let group_id = resolve_group_v2_id(pool, &space_id).await.ok_or_else(|| {
                collaboration::CollaborationError::new("not_found", "group space was not found")
            })?;
            let now = Utc::now().to_rfc3339();
            if !name.is_empty() {
                sqlx::query("UPDATE group_spaces_v2 SET name = ?, updated_at = ? WHERE id = ?")
                    .bind(&name)
                    .bind(&now)
                    .bind(&group_id)
                    .execute(pool)
                    .await
                    .map_err(collab_db_err)?;
            }
            if let Some(raw_mode) = governance_mode.as_deref() {
                let mode = match raw_mode.trim().to_ascii_lowercase().as_str() {
                    "lead_coordinated" | "leadcoordinated" => Some("lead_coordinated"),
                    "peer_round_robin" | "peerroundrobin" => Some("peer_round_robin"),
                    "supervisor_led" | "supervisorled" => Some("supervisor_led"),
                    _ => None,
                };
                if let Some(mode) = mode {
                    sqlx::query(
                        "UPDATE group_spaces_v2 SET governance_mode = ?, updated_at = ? WHERE id = ?",
                    )
                    .bind(mode)
                    .bind(&now)
                    .bind(&group_id)
                    .execute(pool)
                    .await
                    .map_err(collab_db_err)?;
                }
            }
            if let Some(hue) = tag_hue.as_deref() {
                sqlx::query("UPDATE group_spaces_v2 SET tag_hue = ?, updated_at = ? WHERE id = ?")
                    .bind(hue)
                    .bind(&now)
                    .bind(&group_id)
                    .execute(pool)
                    .await
                    .map_err(collab_db_err)?;
            }
            if let Some(raw_status) = status.as_deref() {
                let normalized = raw_status.trim().to_ascii_lowercase();
                if matches!(normalized.as_str(), "active" | "paused" | "archived") {
                    sqlx::query(
                        "UPDATE group_spaces_v2 SET status = ?, updated_at = ? WHERE id = ?",
                    )
                    .bind(normalized)
                    .bind(&now)
                    .bind(&group_id)
                    .execute(pool)
                    .await
                    .map_err(collab_db_err)?;
                }
            }
            group_v2_detail_json(pool, &group_id).await
        }
        "delete" => {
            if space_id.is_empty() {
                return Err(missing_arg("space_id"));
            }
            let workspace_id = collaboration::space_workspace_id(pool, &space_id)
                .await
                .ok();
            match collaboration::delete_collaboration_space(pool, caller_id, &space_id, operation_id)
                .await
            {
                Ok(result) => {
                    if let Some(group_v2_id) = resolve_group_v2_id(pool, &space_id).await {
                        let _ = GroupSpaceV2Db::delete(pool, &group_v2_id).await;
                    }
                    if let (Some(listener), Some(workspace_id)) =
                        (on_space_changed.as_ref(), workspace_id)
                    {
                        let evt = collaboration::latest_space_changed_event(
                            pool,
                            workspace_id,
                            &space_id,
                            None,
                        )
                        .await;
                        listener(evt);
                    }
                    Ok(result)
                }
                Err(err) if err.code == "not_found" => {
                    if let Some(group_v2_id) = resolve_group_v2_id(pool, &space_id).await {
                        let deleted = GroupSpaceV2Db::delete(pool, &group_v2_id)
                            .await
                            .map_err(collab_db_err)?;
                        return Ok(json!({ "deleted": deleted, "group_id": group_v2_id }));
                    }
                    Err(err)
                }
                Err(err) => Err(err),
            }
        }
        "add_bot" => {
            if space_id.is_empty() {
                return Err(missing_arg("space_id"));
            }
            if bot_ref.is_empty() {
                return Err(missing_arg("bot_id"));
            }
            let role = optional_arg(arguments, "role").unwrap_or_else(|| "member".to_string());
            if collaboration::require_supervisor_or_group_admin(pool, caller_id, &space_id)
                .await
                .is_ok()
                && let Ok((conversation_id, current_nick)) =
                    collaboration::resolve_bot_conversation(pool, caller_id, &space_id, &bot_ref)
                        .await
            {
                let seat_name = if nickname.is_empty() {
                    current_nick
                } else {
                    nickname
                };
                let member = collaboration::add_space_member(
                    pool,
                    caller_id,
                    &space_id,
                    conversation_id,
                    &seat_name,
                    operation_id,
                )
                .await?;
                if let (Some(group_v2_id), Some(bot_v2_id)) = (
                    resolve_group_v2_id(pool, &space_id).await,
                    resolve_bot_v2_id(pool, &bot_ref).await,
                ) {
                    let _ = upsert_group_v2_membership(pool, &group_v2_id, &bot_v2_id, &role).await;
                }
                emit_space_changed(
                    pool,
                    on_space_changed,
                    &space_id,
                    Some(member.member_id.clone()),
                )
                .await;
                let should_record_group = collaboration::has_space_turn_provision_activity(caller_id)
                    || collaboration::is_caller_workspace_supervisor(pool, caller_id)
                        .await
                        .unwrap_or(false);
                if should_record_group {
                    record_provisioned_group_for_caller(pool, caller_id, &space_id, None, delivery)
                        .await;
                }
                return collaboration::space_member_tool_value(pool, &member).await;
            }
            let group_id = resolve_group_v2_id(pool, &space_id).await.ok_or_else(|| {
                collaboration::CollaborationError::new("not_found", "group space was not found")
            })?;
            let bot_id = resolve_bot_v2_id(pool, &bot_ref).await.ok_or_else(|| {
                collaboration::CollaborationError::new("not_found", "bot was not found")
            })?;
            upsert_group_v2_membership(pool, &group_id, &bot_id, &role).await?;
            group_v2_detail_json(pool, &group_id).await
        }
        "remove_bot" => {
            if space_id.is_empty() {
                return Err(missing_arg("space_id"));
            }
            if bot_ref.is_empty() {
                return Err(missing_arg("bot_id"));
            }
            match collaboration::remove_space_member(
                pool,
                caller_id,
                &space_id,
                &bot_ref,
                operation_id,
            )
            .await
            {
                Ok(result) => {
                    if let (Some(group_v2_id), Some(bot_v2_id)) = (
                        resolve_group_v2_id(pool, &space_id).await,
                        resolve_bot_v2_id(pool, &bot_ref).await,
                    ) {
                        let _ = sqlx::query(
                            "DELETE FROM group_memberships_v2 WHERE group_id = ? AND bot_id = ?",
                        )
                        .bind(&group_v2_id)
                        .bind(&bot_v2_id)
                        .execute(pool)
                        .await;
                    }
                    let member = result
                        .get("member_id")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    emit_space_changed(pool, on_space_changed, &space_id, member).await;
                    Ok(result)
                }
                Err(err) if err.code == "not_found" => {
                    let group_id = resolve_group_v2_id(pool, &space_id).await.ok_or(err)?;
                    let bot_id = resolve_bot_v2_id(pool, &bot_ref).await.ok_or_else(|| {
                        collaboration::CollaborationError::new("not_found", "bot was not found")
                    })?;
                    sqlx::query(
                        "DELETE FROM group_memberships_v2 WHERE group_id = ? AND bot_id = ?",
                    )
                    .bind(&group_id)
                    .bind(&bot_id)
                    .execute(pool)
                    .await
                    .map_err(collab_db_err)?;
                    group_v2_detail_json(pool, &group_id).await
                }
                Err(err) => Err(err),
            }
        }
        "leave" => {
            if space_id.is_empty() {
                return Err(missing_arg("space_id"));
            }
            let result =
                collaboration::leave_space(pool, caller_id, &space_id, operation_id).await?;
            emit_space_changed(pool, on_space_changed, &space_id, None).await;
            Ok(result)
        }
        "set_lead" => {
            if space_id.is_empty() {
                return Err(missing_arg("space_id"));
            }
            if bot_ref.is_empty() {
                return Err(missing_arg("bot_id"));
            }
            match collaboration::transfer_space_lead(
                pool,
                caller_id,
                &space_id,
                &bot_ref,
                operation_id,
            )
            .await
            {
                Ok(result) => {
                    if let (Some(group_v2_id), Some(bot_v2_id)) = (
                        resolve_group_v2_id(pool, &space_id).await,
                        resolve_bot_v2_id(pool, &bot_ref).await,
                    ) {
                        let _ =
                            upsert_group_v2_membership(pool, &group_v2_id, &bot_v2_id, "lead").await;
                    }
                    let lead = result
                        .get("lead_member_id")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    emit_space_changed(pool, on_space_changed, &space_id, lead).await;
                    Ok(result)
                }
                Err(err) if err.code == "not_found" => {
                    let group_id = resolve_group_v2_id(pool, &space_id).await.ok_or(err)?;
                    let bot_id = resolve_bot_v2_id(pool, &bot_ref).await.ok_or_else(|| {
                        collaboration::CollaborationError::new("not_found", "bot was not found")
                    })?;
                    upsert_group_v2_membership(pool, &group_id, &bot_id, "lead").await?;
                    group_v2_detail_json(pool, &group_id).await
                }
                Err(err) => Err(err),
            }
        }
        _ => Err(collaboration::CollaborationError::new(
            "invalid_argument",
            "unknown manage_group action",
        )),
    }
}

pub(super) fn role_input(arguments: &Value) -> collaboration::SaveRole {
    let text = |key: &str| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    collaboration::SaveRole {
        id: None,
        name: text("name"),
        team_id: arguments
            .get("team_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        summary: text("summary"),
        persona_prompt: text("persona_prompt"),
        agent_id: text("agent_id"),
        mode_id: arguments
            .get("mode_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        config_values: arguments
            .get("config_values")
            .cloned()
            .unwrap_or_else(|| json!({})),
    }
}

pub(super) fn control_error(
    conversation_id: &str,
    error: ScopedConversationControlError,
    send: bool,
) -> Value {
    let code = match &error {
        ScopedConversationControlError::InvalidConversationId => "invalid_conversation_id",
        ScopedConversationControlError::InvalidOperationId => "invalid_operation_id",
        ScopedConversationControlError::OutOfScope => "conversation_out_of_scope",
        ScopedConversationControlError::MissingAgent => "conversation_missing_agent",
        ScopedConversationControlError::Internal(_) => "conversation_control_failed",
    };
    if send {
        json!({
            "accepted": false,
            "conversation_id": conversation_id,
            "error_code": code,
            "message": error.to_string(),
        })
    } else {
        json!({
            "found": false,
            "conversation_id": conversation_id,
            "error_code": code,
            "message": error.to_string(),
        })
    }
}

