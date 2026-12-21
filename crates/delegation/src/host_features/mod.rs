//! Production companion tools shared by desktop and `dimo-server`.

use std::sync::{Arc, Mutex};

use agents::{
    AgentElicitationId, AgentElicitationRequest, AgentEvent, AgentPermissionId,
    AgentPermissionOption, AgentPermissionOptionKind, AgentPermissionRequest, AgentSessionId,
    ids::AgentConnectionId, runtime::AgentRuntime,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use conversations::{
    ScopedConversationControl, ScopedConversationControlError, collaboration,
    resolve_referenced_session, session_info_value,
};
use db::models::bot_v2::{BotDb, GroupMembershipV2Db, GroupSpaceV2Db, ensure_bot_v2_schema};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::{CompanionFeaturePort, DelegationScope, InMemoryCompanionFeatures, PendingQuestion};

#[derive(Debug, Clone, Copy)]
pub struct CollaborationLimits {
    pub since_days: i64,
    pub delay_cap_hours: i64,
    pub depth_limit: u32,
    pub max_active_children: u32,
}

impl Default for CollaborationLimits {
    fn default() -> Self {
        Self {
            since_days: 7,
            delay_cap_hours: 24,
            depth_limit: 1,
            max_active_children: 4,
        }
    }
}

type SpaceChangedCallback =
    Arc<dyn Fn(collaboration::CollaborationSpaceChangedEvent) + Send + Sync>;

pub struct HostCompanionFeatures {
    pub memory: Arc<InMemoryCompanionFeatures>,
    pub pool: SqlitePool,
    pub runtime: Arc<AgentRuntime>,
    pub conversations: ScopedConversationControl,
    pub secret_vault: Arc<crate::SecretVault>,
    limits: Mutex<Arc<dyn Fn() -> CollaborationLimits + Send + Sync>>,
    space_changed: Mutex<Option<SpaceChangedCallback>>,
}

impl std::fmt::Debug for HostCompanionFeatures {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HostCompanionFeatures")
            .finish_non_exhaustive()
    }
}

impl HostCompanionFeatures {
    pub fn new(
        memory: Arc<InMemoryCompanionFeatures>,
        pool: SqlitePool,
        runtime: Arc<AgentRuntime>,
        conversations: ScopedConversationControl,
    ) -> Self {
        Self {
            memory,
            pool,
            runtime,
            conversations,
            secret_vault: Arc::new(crate::SecretVault::new()),
            limits: Mutex::new(Arc::new(CollaborationLimits::default)),
            space_changed: Mutex::new(None),
        }
    }

    pub fn with_secret_vault(mut self, secret_vault: Arc<crate::SecretVault>) -> Self {
        self.secret_vault = secret_vault;
        self
    }

    pub fn secret_vault(&self) -> Arc<crate::SecretVault> {
        Arc::clone(&self.secret_vault)
    }

    pub fn set_collaboration_limits(
        &self,
        limits: impl Fn() -> CollaborationLimits + Send + Sync + 'static,
    ) {
        *self.limits.lock().expect("collaboration limits") = Arc::new(limits);
    }

    pub fn set_space_changed_listener(
        &self,
        listener: impl Fn(collaboration::CollaborationSpaceChangedEvent) + Send + Sync + 'static,
    ) {
        *self
            .space_changed
            .lock()
            .expect("collaboration space listener") = Some(Arc::new(listener));
    }

    fn space_changed_listener(
        &self,
    ) -> Option<Arc<dyn Fn(collaboration::CollaborationSpaceChangedEvent) + Send + Sync>> {
        self.space_changed
            .lock()
            .expect("collaboration space listener")
            .clone()
    }

    fn limits(&self) -> CollaborationLimits {
        (self.limits.lock().expect("collaboration limits"))()
    }

    pub async fn answer_question(
        &self,
        question_id: &str,
        parent_conversation_id: Uuid,
        answers: Value,
    ) -> Result<PendingQuestion, &'static str> {
        self.memory
            .answer_question(question_id, parent_conversation_id, answers)
            .await
    }

    async fn request_approval(&self, scope: &DelegationScope, arguments: Value) -> Value {
        let text = |key: &str| {
            arguments
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let mut space_id = text("space_id");
        if space_id.is_empty()
            && let Ok(Some(thread_id)) =
                collaboration::thread_id_for_conversation(&self.pool, scope.parent_conversation_id)
                    .await
        {
            space_id = thread_id;
        }
        let action = text("action");
        let command = text("command");
        let reason = text("reason");
        let provided_operation_id = match arguments.get("operation_id").and_then(|v| v.as_str()) {
            Some(raw) if !raw.trim().is_empty() => match Uuid::parse_str(raw.trim()) {
                Ok(id) => Some(id),
                Err(_) => {
                    return collaboration::CollaborationError::new(
                        "conversation_control_failed",
                        "operation_id must be a UUID",
                    )
                    .to_json();
                }
            },
            _ => None,
        };
        if let Some(op_id) = provided_operation_id
            && let Ok(Some(existing)) =
                conversations::collaboration_cards::load_card(&self.pool, &op_id.to_string()).await
        {
            if existing.space_id != space_id
                || existing.kind != conversations::collaboration_cards::CardKind::Approval
            {
                return collaboration::CollaborationError::new(
                    "operation_conflict",
                    "operation_id was already used for a different card",
                )
                .to_json();
            }
            if existing.status == "resolved" {
                return approval_card_value(existing, None);
            }
        }
        let Ok(wait) = self.memory.begin_question(scope.clone(), json!([])).await else {
            return collaboration::CollaborationError::new(
                "conversation_control_failed",
                "question or approval already pending for parent conversation",
            )
            .to_json();
        };
        let pending = wait.question().clone();
        let wait_fut = wait.wait();
        let operation_id = provided_operation_id
            .or_else(|| Uuid::parse_str(&pending.id).ok())
            .unwrap_or_else(Uuid::new_v4);
        let mut delivery = self.conversations.delivery_context();
        delivery.space_changed = self.space_changed_listener();
        let card = match conversations::collaboration_cards::post_card(
            &self.pool,
            conversations::collaboration_cards::PostCard {
                caller_id: scope.parent_conversation_id,
                space_id: space_id.clone(),
                kind: conversations::collaboration_cards::CardKind::Approval,
                payload: json!({
                    "action": action,
                    "command": command,
                    "reason": reason,
                    "question_id": pending.id,
                }),
                operation_id,
            },
            &delivery,
        )
        .await
        {
            Ok(card) => card,
            Err(error) => return error.to_json(),
        };
        if let Some(listener) = self.space_changed_listener()
            && let Ok(workspace_id) =
                collaboration::space_workspace_id(&self.pool, &card.space_id).await
        {
            let evt = collaboration::latest_space_changed_event(
                &self.pool,
                workspace_id,
                &card.space_id,
                card.member_id.clone(),
            )
            .await;
            listener(evt);
        }
        if let (Ok(connection_id), Ok(permission_uuid)) = (
            Uuid::parse_str(&scope.parent_connection_id),
            Uuid::parse_str(&card.id),
        ) {
            let mut content_blocks = Vec::new();
            if !command.is_empty() && !reason.is_empty() {
                content_blocks.push(json!({ "text": command }));
                content_blocks.push(json!({ "text": reason }));
            } else if !reason.is_empty() {
                content_blocks.push(json!({ "text": reason }));
            }
            let raw_input = if !command.is_empty() {
                json!({
                    "command": command,
                    "description": reason,
                })
            } else {
                json!({
                    "description": reason,
                })
            };
            let locale = conversations::UiLocale::current();
            self.runtime
                .emit_external(
                    AgentConnectionId::from(connection_id),
                    Some(AgentSessionId::from(scope.parent_conversation_id)),
                    AgentEvent::PermissionRequested {
                        request: AgentPermissionRequest {
                            id: AgentPermissionId(permission_uuid),
                            session_id: AgentSessionId::from(scope.parent_conversation_id),
                            title: action.clone(),
                            details: Some(json!({
                                "fields": {
                                    "kind": if command.is_empty() { "tool" } else { "execute" },
                                    "title": action,
                                    "rawInput": raw_input,
                                    "content": content_blocks,
                                }
                            })),
                            options: vec![
                                AgentPermissionOption {
                                    id: "allow_once".to_string(),
                                    label: locale.pick("Allow once", "允许一次").to_string(),
                                    kind: AgentPermissionOptionKind::AllowOnce,
                                    description: None,
                                },
                                AgentPermissionOption {
                                    id: "allow_always".to_string(),
                                    label: locale.pick("Always allow", "始终允许").to_string(),
                                    kind: AgentPermissionOptionKind::AllowAlways,
                                    description: None,
                                },
                                AgentPermissionOption {
                                    id: "deny".to_string(),
                                    label: locale.pick("Deny", "拒绝").to_string(),
                                    kind: AgentPermissionOptionKind::RejectOnce,
                                    description: None,
                                },
                            ],
                            revision: 1,
                        },
                    },
                )
                .await;
        }
        let waited_decision = match wait_fut.await {
            Ok(answer) if answer["__declined"] == true => Some("deny".to_string()),
            Ok(answer) => answer
                .get("decision")
                .and_then(Value::as_str)
                .map(str::to_string),
            Err(_) => Some("deny".to_string()),
        };
        let resolved_card = conversations::collaboration_cards::load_card(&self.pool, &card.id)
            .await
            .ok()
            .flatten()
            .unwrap_or(card);
        approval_card_value(resolved_card, waited_decision.as_deref())
    }
}

fn approval_card_value(
    card: conversations::collaboration_cards::Card,
    fallback_decision: Option<&str>,
) -> Value {
    let decision = card
        .resolution
        .as_ref()
        .and_then(|res| res.get("decision"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| fallback_decision.map(str::to_string));
    let mut value = serde_json::to_value(&card).unwrap_or_else(|_| json!({}));
    if let (Some(obj), Some(decision)) = (value.as_object_mut(), decision) {
        let approved = matches!(decision.as_str(), "allow_once" | "allow_always");
        obj.insert("decision".to_string(), json!(decision));
        obj.insert("approved".to_string(), json!(approved));
    }
    value
}

mod manage_tools;
mod port;
#[allow(unused_imports)]
use manage_tools::*;

fn first_nonempty_arg(arguments: &Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(value) = arguments
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return value.to_string();
        }
    }
    String::new()
}

fn optional_arg(arguments: &Value, key: &str) -> Option<String> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn is_manageable_group(space_id: &str) -> bool {
    let space_id = space_id.trim();
    !space_id.is_empty()
        && !space_id.starts_with("direct:")
        && collaboration::parse_unassigned_space_id(space_id).is_none()
}

async fn emit_space_changed(
    pool: &SqlitePool,
    on_space_changed: &Option<SpaceChangedCallback>,
    space_id: &str,
    member_id: Option<String>,
) {
    let Some(listener) = on_space_changed else {
        return;
    };
    let Ok(workspace_id) = collaboration::space_workspace_id(pool, space_id).await else {
        return;
    };
    let evt =
        collaboration::latest_space_changed_event(pool, workspace_id, space_id, member_id).await;
    listener(evt);
}

fn missing_arg(name: &str) -> collaboration::CollaborationError {
    collaboration::CollaborationError::new("invalid_argument", format!("{name} is required"))
}

async fn require_supervisor_if_space_session(
    pool: &SqlitePool,
    caller_id: Uuid,
    action_label: (&str, &str),
) -> Result<(), collaboration::CollaborationError> {
    if collaboration::conversation_is_space_session(pool, caller_id)
        .await
        .unwrap_or(false)
    {
        collaboration::require_workspace_supervisor(pool, caller_id, action_label).await?;
    }
    Ok(())
}

async fn record_provisioned_bot_for_caller(
    pool: &SqlitePool,
    caller_id: Uuid,
    nickname: &str,
    created: &Value,
    delivery: &collaboration::DeliveryContext,
) {
    let identity_member_id = created
        .get("identity_member_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let conversation_id = created
        .get("conversation_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let mut avatar = created
        .get("avatar")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let mut color = created
        .get("color")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let mut agent_id = created
        .get("agent_id")
        .or_else(|| created.get("agent"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let mut explicit_model = created
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);

    if let Some(ref mid) = identity_member_id
        && let Ok(Some((db_avatar, db_color, db_agent, db_cfg))) = sqlx::query_as::<
            _,
            (
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
            ),
        >(
            "SELECT avatar, color, agent, config_values FROM collaboration_members WHERE id = ?",
        )
        .bind(mid)
        .fetch_optional(pool)
        .await
    {
        if avatar.is_none() {
            avatar = db_avatar;
        }
        if color.is_none() {
            color = db_color;
        }
        if agent_id.is_none() {
            agent_id = db_agent;
        }
        if explicit_model.is_none() {
            explicit_model = db_cfg
                .as_deref()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .and_then(|val| collaboration::extract_model_and_thinking(&val).0);
        }
    }

    let conv_uuid = conversation_id
        .as_deref()
        .and_then(|raw| Uuid::parse_str(raw).ok());
    let resolved = collaboration::resolve_bot_agent_model(
        pool,
        agent_id.as_deref(),
        explicit_model.as_deref(),
        conv_uuid,
    )
    .await;

    collaboration::record_space_turn_provision_bot(
        caller_id,
        collaboration::ProvisionedBotEntry {
            nickname: nickname.trim().to_string(),
            identity_member_id,
            conversation_id,
            agent_id: resolved.agent_id.or(agent_id),
            model: resolved.model.or(explicit_model),
            model_label: resolved.model_label,
            avatar,
            color,
            status: "ready".to_string(),
        },
    );
    collaboration::notify_space_turn_streaming(pool, caller_id, delivery).await;
}

async fn record_provisioned_group_for_caller(
    pool: &SqlitePool,
    caller_id: Uuid,
    space_id: &str,
    group_name_hint: Option<&str>,
    delivery: &collaboration::DeliveryContext,
) {
    let space_name = match group_name_hint.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => name.to_string(),
        None => {
            sqlx::query_scalar::<_, String>("SELECT name FROM collaboration_spaces WHERE id = ?")
                .bind(space_id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .unwrap_or_default()
        }
    };
    if space_name.is_empty() {
        return;
    }

    type GroupMemberPreviewRow = (String, String, Option<String>, Option<String>, i64);
    let rows: Vec<GroupMemberPreviewRow> = sqlx::query_as(
        r#"SELECT m.id, m.name, m.avatar, m.color, COALESCE(m.is_supervisor, 0)
           FROM collaboration_thread_members tm
           JOIN collaboration_members m ON m.id = tm.member_id
           WHERE tm.thread_id = ? AND tm.status = 'active'
           ORDER BY tm.joined_at ASC, tm.member_id ASC"#,
    )
    .bind(space_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let non_supervisor: Vec<_> = rows
        .iter()
        .filter(|(_, _, _, _, is_sup)| *is_sup == 0)
        .cloned()
        .collect();
    let chosen = if !non_supervisor.is_empty() {
        non_supervisor
    } else {
        rows
    };

    let member_count = chosen.len();
    let members = chosen
        .into_iter()
        .map(|(identity_member_id, nickname, avatar, color, _)| {
            collaboration::ProvisionedGroupMemberSummary {
                nickname,
                identity_member_id: Some(identity_member_id),
                avatar,
                color,
            }
        })
        .collect();

    collaboration::record_space_turn_provision_group(
        caller_id,
        collaboration::ProvisionedGroupEntry {
            space_id: space_id.to_string(),
            name: space_name,
            members,
            member_count,
            status: "ready".to_string(),
        },
    );
    collaboration::notify_space_turn_streaming(pool, caller_id, delivery).await;
}

fn slugify_v2_name(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("bot-{}", &Uuid::new_v4().simple().to_string()[..8])
    } else {
        trimmed
    }
}

fn default_v2_home_path(kind_dir: &str, slug: &str) -> String {
    let base = std::env::var_os("DIMO_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(|home| std::path::PathBuf::from(home).join(".dimo"))
        })
        .unwrap_or_else(|| std::env::temp_dir().join("dimo"));
    base.join(kind_dir)
        .join(slug)
        .to_string_lossy()
        .into_owned()
}

fn collab_db_err(err: impl std::fmt::Display) -> collaboration::CollaborationError {
    collaboration::CollaborationError::new("internal_error", err.to_string())
}

async fn ensure_v2_tables(pool: &SqlitePool) -> Result<(), collaboration::CollaborationError> {
    ensure_bot_v2_schema(pool).await.map_err(collab_db_err)
}

async fn resolve_bot_v2_id(pool: &SqlitePool, bot_ref: &str) -> Option<String> {
    let needle = bot_ref.trim();
    if needle.is_empty() {
        return None;
    }
    let _ = ensure_bot_v2_schema(pool).await;
    if let Ok(Some(bot)) = BotDb::get_by_id(pool, needle).await {
        return Some(bot.id);
    }
    if let Ok(Some(bot)) = BotDb::get_by_slug(pool, needle).await {
        return Some(bot.id);
    }
    sqlx::query_scalar::<_, String>("SELECT id FROM bots WHERE lower(name) = lower(?) LIMIT 1")
        .bind(needle)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
}

async fn resolve_group_v2_id(pool: &SqlitePool, group_ref: &str) -> Option<String> {
    let needle = group_ref.trim();
    if needle.is_empty() {
        return None;
    }
    let _ = ensure_bot_v2_schema(pool).await;
    if let Ok(Some(group)) = GroupSpaceV2Db::get_by_id(pool, needle).await {
        return Some(group.id);
    }
    if let Ok(Some(group)) = GroupSpaceV2Db::get_by_slug(pool, needle).await {
        return Some(group.id);
    }
    sqlx::query_scalar::<_, String>(
        "SELECT id FROM group_spaces_v2 WHERE lower(name) = lower(?) LIMIT 1",
    )
    .bind(needle)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

async fn unique_v2_slug(pool: &SqlitePool, table: &str, base: &str) -> String {
    let candidate = slugify_v2_name(base);
    let query_sql = match table {
        "bots" => "SELECT COUNT(*) FROM bots WHERE slug = ?",
        _ => "SELECT COUNT(*) FROM group_spaces_v2 WHERE slug = ?",
    };
    let exists: i64 = sqlx::query_scalar(query_sql)
        .bind(&candidate)
        .fetch_one(pool)
        .await
        .unwrap_or(0);
    if exists == 0 {
        candidate
    } else {
        format!("{candidate}-{}", &Uuid::new_v4().simple().to_string()[..6])
    }
}

async fn upsert_bot_v2_record(
    pool: &SqlitePool,
    preferred_id: Option<&str>,
    name: &str,
    requested_slug: Option<&str>,
    default_agent_id: Option<&str>,
    default_model: Option<&str>,
    is_supervisor: bool,
) -> Result<Value, collaboration::CollaborationError> {
    ensure_v2_tables(pool).await?;
    let bot_id = preferred_id
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("bot_{}", Uuid::new_v4().simple()));
    let now = Utc::now().to_rfc3339();
    if let Ok(Some(_)) = BotDb::get_by_id(pool, &bot_id).await {
        sqlx::query(
            "UPDATE bots
             SET name = ?,
                 default_agent_id = COALESCE(?, default_agent_id),
                 default_model = COALESCE(?, default_model),
                 updated_at = ?
             WHERE id = ?",
        )
        .bind(name)
        .bind(default_agent_id)
        .bind(default_model)
        .bind(&now)
        .bind(&bot_id)
        .execute(pool)
        .await
        .map_err(collab_db_err)?;
    } else {
        let slug = unique_v2_slug(pool, "bots", requested_slug.unwrap_or(name)).await;
        let home_path = default_v2_home_path("bots", &slug);
        if is_supervisor {
            let _ = sqlx::query("UPDATE bots SET is_supervisor = 0 WHERE is_supervisor != 0")
                .execute(pool)
                .await;
        }
        sqlx::query(
            "INSERT INTO bots (id, slug, name, home_path, default_agent_id, default_model, avatar_json, is_supervisor, status, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, NULL, ?, 'active', ?, ?)",
        )
        .bind(&bot_id)
        .bind(&slug)
        .bind(name)
        .bind(&home_path)
        .bind(default_agent_id)
        .bind(default_model)
        .bind(if is_supervisor { 1i64 } else { 0i64 })
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await
        .map_err(collab_db_err)?;
    }
    let bot = BotDb::get_by_id(pool, &bot_id)
        .await
        .map_err(collab_db_err)?
        .ok_or_else(|| collaboration::CollaborationError::new("not_found", "bot was not found"))?;
    Ok(serde_json::to_value(bot).unwrap_or_else(|_| json!({ "id": bot_id })))
}

async fn update_bot_v2_record(
    pool: &SqlitePool,
    bot_id: &str,
    name: Option<&str>,
    default_agent_id: Option<&str>,
    default_model: Option<&str>,
    status: Option<&str>,
    is_supervisor: Option<bool>,
) -> Result<Value, collaboration::CollaborationError> {
    ensure_v2_tables(pool).await?;
    let now = Utc::now().to_rfc3339();
    if let Some(true) = is_supervisor {
        let _ = sqlx::query("UPDATE bots SET is_supervisor = 0 WHERE is_supervisor != 0 AND id != ?")
            .bind(bot_id)
            .execute(pool)
            .await;
    }
    if let Some(name) = name.map(str::trim).filter(|v| !v.is_empty()) {
        sqlx::query("UPDATE bots SET name = ?, updated_at = ? WHERE id = ?")
            .bind(name)
            .bind(&now)
            .bind(bot_id)
            .execute(pool)
            .await
            .map_err(collab_db_err)?;
    }
    if let Some(agent_id) = default_agent_id.map(str::trim).filter(|v| !v.is_empty()) {
        sqlx::query("UPDATE bots SET default_agent_id = ?, updated_at = ? WHERE id = ?")
            .bind(agent_id)
            .bind(&now)
            .bind(bot_id)
            .execute(pool)
            .await
            .map_err(collab_db_err)?;
    }
    if let Some(model) = default_model.map(str::trim).filter(|v| !v.is_empty()) {
        sqlx::query("UPDATE bots SET default_model = ?, updated_at = ? WHERE id = ?")
            .bind(model)
            .bind(&now)
            .bind(bot_id)
            .execute(pool)
            .await
            .map_err(collab_db_err)?;
    }
    if let Some(status) = status.map(str::trim).filter(|v| !v.is_empty()) {
        let normalized = status.to_ascii_lowercase();
        if matches!(normalized.as_str(), "active" | "paused" | "archived") {
            sqlx::query("UPDATE bots SET status = ?, updated_at = ? WHERE id = ?")
                .bind(normalized)
                .bind(&now)
                .bind(bot_id)
                .execute(pool)
                .await
                .map_err(collab_db_err)?;
        }
    }
    if let Some(is_sup) = is_supervisor {
        sqlx::query("UPDATE bots SET is_supervisor = ?, updated_at = ? WHERE id = ?")
            .bind(if is_sup { 1i64 } else { 0i64 })
            .bind(&now)
            .bind(bot_id)
            .execute(pool)
            .await
            .map_err(collab_db_err)?;
    }
    let bot = BotDb::get_by_id(pool, bot_id)
        .await
        .map_err(collab_db_err)?
        .ok_or_else(|| collaboration::CollaborationError::new("not_found", "bot was not found"))?;
    Ok(serde_json::to_value(bot).unwrap_or_else(|_| json!({ "id": bot_id })))
}

async fn upsert_group_v2_record(
    pool: &SqlitePool,
    preferred_id: Option<&str>,
    name: &str,
    requested_slug: Option<&str>,
    governance_mode: Option<&str>,
    tag_hue: Option<&str>,
) -> Result<Value, collaboration::CollaborationError> {
    ensure_v2_tables(pool).await?;
    let group_id = preferred_id
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("grp_{}", Uuid::new_v4().simple()));
    let now = Utc::now().to_rfc3339();
    let mode = match governance_mode
        .map(|v| v.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("lead_coordinated" | "leadcoordinated") => "lead_coordinated",
        Some("peer_round_robin" | "peerroundrobin") => "peer_round_robin",
        _ => "supervisor_led",
    };
    if let Ok(Some(_)) = GroupSpaceV2Db::get_by_id(pool, &group_id).await {
        sqlx::query("UPDATE group_spaces_v2 SET name = ?, updated_at = ? WHERE id = ?")
            .bind(name)
            .bind(&now)
            .bind(&group_id)
            .execute(pool)
            .await
            .map_err(collab_db_err)?;
    } else {
        let slug = unique_v2_slug(pool, "group_spaces_v2", requested_slug.unwrap_or(name)).await;
        let home_path = default_v2_home_path("groups", &slug);
        sqlx::query(
            "INSERT INTO group_spaces_v2 (id, slug, name, home_path, governance_mode, tag_hue, status, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, 'active', ?, ?)",
        )
        .bind(&group_id)
        .bind(&slug)
        .bind(name)
        .bind(&home_path)
        .bind(mode)
        .bind(tag_hue)
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await
        .map_err(collab_db_err)?;
    }
    group_v2_detail_json(pool, &group_id).await
}

async fn group_v2_detail_json(
    pool: &SqlitePool,
    group_id: &str,
) -> Result<Value, collaboration::CollaborationError> {
    ensure_v2_tables(pool).await?;
    let group = GroupSpaceV2Db::get_by_id(pool, group_id)
        .await
        .map_err(collab_db_err)?
        .ok_or_else(|| {
            collaboration::CollaborationError::new("not_found", "group space was not found")
        })?;
    let memberships = GroupMembershipV2Db::list_by_group(pool, &group.id)
        .await
        .map_err(collab_db_err)?;
    Ok(json!({
        "id": group.id,
        "group_id": group.id,
        "space_id": group.id,
        "slug": group.slug,
        "name": group.name,
        "group": group,
        "memberships": memberships,
    }))
}

async fn upsert_group_v2_membership(
    pool: &SqlitePool,
    group_id: &str,
    bot_id: &str,
    role: &str,
) -> Result<(), collaboration::CollaborationError> {
    ensure_v2_tables(pool).await?;
    let normalized_role = match role.trim().to_ascii_lowercase().as_str() {
        "supervisor" => "supervisor",
        "lead" => "lead",
        _ => "member",
    };
    let now = Utc::now().to_rfc3339();
    let existing = sqlx::query(
        "SELECT id FROM group_memberships_v2 WHERE group_id = ? AND bot_id = ? LIMIT 1",
    )
    .bind(group_id)
    .bind(bot_id)
    .fetch_optional(pool)
    .await
    .map_err(collab_db_err)?;
    if let Some(row) = existing {
        let id: String = row.try_get("id").map_err(collab_db_err)?;
        sqlx::query("UPDATE group_memberships_v2 SET role = ? WHERE id = ?")
            .bind(normalized_role)
            .bind(id)
            .execute(pool)
            .await
            .map_err(collab_db_err)?;
    } else {
        sqlx::query(
            "INSERT INTO group_memberships_v2 (id, group_id, bot_id, role, created_at)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(format!("gm_{}", Uuid::new_v4().simple()))
        .bind(group_id)
        .bind(bot_id)
        .bind(normalized_role)
        .bind(&now)
        .execute(pool)
        .await
        .map_err(collab_db_err)?;
    }
    Ok(())
}


#[cfg(test)]
mod tests;
