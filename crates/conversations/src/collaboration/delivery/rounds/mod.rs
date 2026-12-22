use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use uuid::Uuid;

use super::{routing::ResolvedTarget, *};

pub const DEFAULT_COLLAB_ROUND_TIMEOUT_MINUTES: i64 = 30;
pub const DEFAULT_COLLAB_ROUND_GRACE_SECS: i64 = 3;
pub const DEFAULT_COLLAB_ROUND_TURN_WAIT_SECS: i64 = 15;

static ROUND_SWEEP_NOTIFY: OnceLock<tokio::sync::Notify> = OnceLock::new();

pub(crate) fn round_sweep_notify() -> &'static tokio::sync::Notify {
    ROUND_SWEEP_NOTIFY.get_or_init(tokio::sync::Notify::new)
}

pub(crate) fn notify_round_sweep() {
    if let Some(notify) = ROUND_SWEEP_NOTIFY.get() {
        notify.notify_waiters();
    }
}

static ACTIVE_TOOL_TURNS: OnceLock<Mutex<HashMap<Uuid, DateTime<Utc>>>> = OnceLock::new();

fn active_tool_turns() -> &'static Mutex<HashMap<Uuid, DateTime<Utc>>> {
    ACTIVE_TOOL_TURNS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Record the first tool call on this conversation's in-flight space turn.
pub fn mark_space_turn_tool_started(conversation_id: Uuid) {
    let mut map = active_tool_turns()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.entry(conversation_id).or_insert_with(Utc::now);
}

/// Clear the in-memory tool-call mark when the space turn ends.
pub fn clear_space_turn_tool_started(conversation_id: Uuid) {
    let mut map = active_tool_turns()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.remove(&conversation_id);
}

fn space_turn_tool_started_at(conversation_id: Uuid) -> Option<DateTime<Utc>> {
    let map = active_tool_turns()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.get(&conversation_id).copied()
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProvisionedBotEntry {
    pub nickname: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProvisionedGroupMemberSummary {
    pub nickname: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProvisionedGroupEntry {
    pub space_id: String,
    pub name: String,
    #[serde(default)]
    pub members: Vec<ProvisionedGroupMemberSummary>,
    pub member_count: usize,
    pub status: String,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SpaceTurnProvisionActivity {
    #[serde(default)]
    pub bots: Vec<ProvisionedBotEntry>,
    #[serde(default)]
    pub groups: Vec<ProvisionedGroupEntry>,
}

impl SpaceTurnProvisionActivity {
    pub fn is_empty(&self) -> bool {
        self.bots.is_empty() && self.groups.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceTurnStreamingStep {
    pub step_index: u32,
    pub text: String,
    pub updated_at: String,
    pub provision_activity: Option<SpaceTurnProvisionActivity>,
}

#[derive(Debug, Clone, Default)]
struct SpaceTurnStreamingState {
    step_index: u32,
    text: String,
    updated_at: String,
    flushing_step_index: u32,
    flushing_text: String,
    flushing_updated_at: String,
    provision_activity: SpaceTurnProvisionActivity,
}

static ACTIVE_STREAMING_STEPS: OnceLock<Mutex<HashMap<Uuid, SpaceTurnStreamingState>>> =
    OnceLock::new();

fn active_streaming_steps() -> &'static Mutex<HashMap<Uuid, SpaceTurnStreamingState>> {
    ACTIVE_STREAMING_STEPS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn reset_space_turn_streaming_step(conversation_id: Uuid) {
    let mut map = active_streaming_steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.remove(&conversation_id);
}

pub fn record_space_turn_provision_bot(conversation_id: Uuid, bot: ProvisionedBotEntry) {
    let mut map = active_streaming_steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entry = map.entry(conversation_id).or_default();
    if let Some(existing) = entry.provision_activity.bots.iter_mut().find(|item| {
        (item.identity_member_id.is_some() && item.identity_member_id == bot.identity_member_id)
            || item.nickname.eq_ignore_ascii_case(&bot.nickname)
    }) {
        *existing = bot;
    } else {
        entry.provision_activity.bots.push(bot);
    }
    entry.updated_at = now_stamp();
}

pub fn record_space_turn_provision_group(conversation_id: Uuid, group: ProvisionedGroupEntry) {
    let mut map = active_streaming_steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entry = map.entry(conversation_id).or_default();
    if let Some(existing) = entry
        .provision_activity
        .groups
        .iter_mut()
        .find(|item| item.space_id == group.space_id)
    {
        *existing = group;
    } else {
        entry.provision_activity.groups.push(group);
    }
    entry.updated_at = now_stamp();
}

pub fn has_space_turn_provision_activity(conversation_id: Uuid) -> bool {
    let map = active_streaming_steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.get(&conversation_id)
        .is_some_and(|entry| !entry.provision_activity.is_empty())
}

pub(crate) fn take_space_turn_provision_activity(
    conversation_id: Uuid,
) -> Option<SpaceTurnProvisionActivity> {
    let mut map = active_streaming_steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entry = map.get_mut(&conversation_id)?;
    if entry.provision_activity.is_empty() {
        return None;
    }
    Some(std::mem::take(&mut entry.provision_activity))
}

pub fn append_space_turn_streaming_text(
    conversation_id: Uuid,
    delta: &str,
    separator_newline: bool,
) {
    if delta.is_empty() {
        return;
    }
    let mut map = active_streaming_steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entry = map.entry(conversation_id).or_default();
    if separator_newline && !entry.text.is_empty() && !entry.text.ends_with('\n') {
        entry.text.push('\n');
    }
    entry.text.push_str(delta);
    entry.updated_at = now_stamp();
    entry.flushing_text.clear();
}

pub fn advance_space_turn_streaming_step(conversation_id: Uuid) {
    let mut map = active_streaming_steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(entry) = map.get_mut(&conversation_id)
        && !entry.text.trim().is_empty()
    {
        entry.flushing_step_index = entry.step_index;
        entry.flushing_text = std::mem::take(&mut entry.text);
        entry.flushing_updated_at = entry.updated_at.clone();
        entry.step_index = entry.step_index.saturating_add(1);
    }
}

pub fn clear_space_turn_flushing_step(conversation_id: Uuid) {
    let mut map = active_streaming_steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(entry) = map.get_mut(&conversation_id) {
        entry.flushing_text.clear();
        entry.flushing_updated_at.clear();
    }
}

pub fn space_turn_streaming_step(conversation_id: Uuid) -> Option<SpaceTurnStreamingStep> {
    let map = active_streaming_steps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entry = map.get(&conversation_id)?;
    let provision =
        (!entry.provision_activity.is_empty()).then(|| entry.provision_activity.clone());
    let clean_text = strip_stray_pass_tokens(&entry.text);
    if !clean_text.is_empty() && !is_pass_token(clean_text) {
        return Some(SpaceTurnStreamingStep {
            step_index: entry.step_index,
            text: clean_text.to_string(),
            updated_at: entry.updated_at.clone(),
            provision_activity: provision,
        });
    }
    let clean_flushing = strip_stray_pass_tokens(&entry.flushing_text);
    if !clean_flushing.is_empty() && !is_pass_token(clean_flushing) {
        return Some(SpaceTurnStreamingStep {
            step_index: entry.flushing_step_index,
            text: clean_flushing.to_string(),
            updated_at: entry.flushing_updated_at.clone(),
            provision_activity: provision,
        });
    }
    if provision.is_some() {
        return Some(SpaceTurnStreamingStep {
            step_index: entry.step_index,
            text: String::new(),
            updated_at: if entry.updated_at.is_empty() {
                now_stamp()
            } else {
                entry.updated_at.clone()
            },
            provision_activity: provision,
        });
    }
    None
}

pub async fn notify_space_turn_streaming(
    pool: &SqlitePool,
    conversation_id: Uuid,
    delivery: &DeliveryContext,
) {
    let Ok(rows) = open_space_turn_deliveries(pool, conversation_id).await else {
        return;
    };
    let mut space_ids = std::collections::BTreeSet::new();
    for row in rows {
        if space_tracks_turns(&row.target_space_id) {
            space_ids.insert(row.target_space_id);
        }
        if space_tracks_turns(&row.origin_space_id) {
            space_ids.insert(row.origin_space_id);
        }
    }
    if space_ids.is_empty()
        && let Ok(Some(direct_ctx)) = latest_direct_session_turn(pool, conversation_id, true).await
    {
        for space_id in direct_ctx.space_ids {
            space_ids.insert(space_id);
        }
    }
    for space_id in space_ids {
        if let Ok(space) = load_space_or_unassigned(pool, &space_id).await
            && let Ok(ws_id) = Uuid::parse_str(&space.workspace_id)
        {
            let mut evt = latest_space_changed_event(pool, ws_id, &space_id, None).await;
            evt.kind = Some("turn".to_string());
            delivery.notify_space_changed(evt);
        }
    }
}

pub fn collab_round_timeout_minutes() -> i64 {
    super::routing::env_i64(
        "DIMO_COLLAB_ROUND_TIMEOUT_MINUTES",
        DEFAULT_COLLAB_ROUND_TIMEOUT_MINUTES,
    )
    .max(1)
}

pub fn collab_round_grace_secs() -> i64 {
    super::routing::env_i64(
        "DIMO_COLLAB_ROUND_GRACE_SECONDS",
        DEFAULT_COLLAB_ROUND_GRACE_SECS,
    )
    .max(1)
}

pub fn collab_round_turn_wait_secs() -> i64 {
    super::routing::env_i64(
        "DIMO_COLLAB_ROUND_TURN_WAIT_SECS",
        DEFAULT_COLLAB_ROUND_TURN_WAIT_SECS,
    )
    .max(3)
}

pub(crate) fn first_mention_offset(content: &str, name: &str) -> Option<usize> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let needle = format!("@{name}");
    for (idx, _) in content.match_indices(&needle) {
        if idx > 0 {
            let prev = content[..idx].chars().last();
            if prev.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '@') {
                continue;
            }
        }
        let after = content[idx + needle.len()..].chars().next();
        if super::routing::is_valid_mention_boundary(name, after) {
            return Some(idx);
        }
    }
    None
}

pub(crate) async fn sort_round_agent_targets(
    pool: &SqlitePool,
    space_id: &str,
    to: &[String],
    content: &str,
    targets: &mut [ResolvedTarget],
) -> Result<(), CollaborationError> {
    let lead_member_id: Option<String> = sqlx::query_scalar::<_, Option<String>>(
        "SELECT lead_member_id FROM collaboration_spaces WHERE id = ?",
    )
    .bind(space_id)
    .fetch_optional(pool)
    .await
    .map_err(db)?
    .flatten()
    .map(|id| id.trim().to_string())
    .filter(|id| !id.is_empty());
    let members = list_space_members(pool, space_id, MessageAudience::Agent)
        .await
        .unwrap_or_default();
    let lead_nickname = lead_member_id.as_deref().and_then(|lead_id| {
        members
            .iter()
            .find(|m| m.member_id == lead_id)
            .map(|m| m.nickname.clone())
    });
    let explicit_to: Vec<String> = to
        .iter()
        .map(|s| s.trim().trim_start_matches('@').trim().to_string())
        .filter(|s| {
            !s.is_empty()
                && !super::routing::is_broadcast_target_name(s)
                && !super::routing::is_user_target_name(s)
        })
        .collect();
    targets.sort_by(|a, b| {
        let a_is_agent = a.conversation_id.is_some();
        let b_is_agent = b.conversation_id.is_some();
        if a_is_agent != b_is_agent {
            return b_is_agent.cmp(&a_is_agent);
        }
        let a_lead = usize::from(
            !(a.dest_thread_id.is_none() && lead_nickname.as_deref() == Some(a.nickname.as_str())),
        );
        let b_lead = usize::from(
            !(b.dest_thread_id.is_none() && lead_nickname.as_deref() == Some(b.nickname.as_str())),
        );
        let a_to = explicit_to
            .iter()
            .position(|n| {
                n == &a.nickname || a.conversation_id.is_some_and(|cid| cid.to_string() == *n)
            })
            .unwrap_or(usize::MAX);
        let b_to = explicit_to
            .iter()
            .position(|n| {
                n == &b.nickname || b.conversation_id.is_some_and(|cid| cid.to_string() == *n)
            })
            .unwrap_or(usize::MAX);
        let a_mention = first_mention_offset(content, &a.nickname).unwrap_or(usize::MAX);
        let b_mention = first_mention_offset(content, &b.nickname).unwrap_or(usize::MAX);
        (a_lead, a_to, a_mention, &a.nickname).cmp(&(b_lead, b_to, b_mention, &b.nickname))
    });
    Ok(())
}

pub(crate) async fn supersede_open_rounds_tx(
    conn: &mut sqlx::SqliteConnection,
    space_id: &str,
    now: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let open_rounds: Vec<(String, String)> = sqlx::query_as(
        r#"SELECT id, root_message_id FROM collaboration_rounds
           WHERE space_id = ? AND state IN ('open', 'closing')"#,
    )
    .bind(space_id)
    .fetch_all(&mut *conn)
    .await?;
    if open_rounds.is_empty() {
        return Ok(Vec::new());
    }
    let mut round_ids = Vec::with_capacity(open_rounds.len());
    for (round_id, root_message_id) in open_rounds {
        sqlx::query(
            r#"UPDATE collaboration_rounds
               SET state = 'superseded', updated_at = ?
               WHERE id = ?"#,
        )
        .bind(now)
        .bind(&round_id)
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            r#"UPDATE collaboration_turns
               SET outcome = 'cancelled', error_code = 'superseded', state = 'finished', updated_at = ?
               WHERE round_id = ? AND state <> 'finished'"#,
        )
        .bind(now)
        .bind(&round_id)
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            r#"UPDATE collaboration_space_deliveries
               SET receipt_state = 'cancelled', receipt_updated_at = ?
               WHERE round_id = ? AND receipt_state IN ('queued', 'processing')"#,
        )
        .bind(now)
        .bind(&round_id)
        .execute(&mut *conn)
        .await?;
        if space_tracks_events(space_id) {
            let event_seq: i64 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM collaboration_space_events WHERE space_id = ?",
            )
            .bind(space_id)
            .fetch_one(&mut *conn)
            .await?;
            let payload = json!({
                "action": "round_superseded",
                "round_id": round_id,
                "state": "superseded",
                "outcome": "cancelled",
                "error_code": "superseded",
            });
            sqlx::query(
                r#"INSERT INTO collaboration_space_events
                   (space_id, seq, kind, message_id, payload_json, created_at)
                   VALUES (?, ?, 'turn', ?, ?, ?)"#,
            )
            .bind(space_id)
            .bind(event_seq)
            .bind(&root_message_id)
            .bind(payload.to_string())
            .bind(now)
            .execute(&mut *conn)
            .await?;
        }
        round_ids.push(round_id);
    }
    Ok(round_ids)
}

pub(crate) fn space_tracks_turns(space_id: &str) -> bool {
    parse_unassigned_space_id(space_id).is_none()
}

pub(crate) fn is_unique_violation(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Database(err) => {
            err.is_unique_violation()
                || err.code().as_deref() == Some("2067")
                || err.message().contains("UNIQUE constraint failed")
                || err.message().contains("collaboration_turns_open")
        }
        _ => false,
    }
}

pub(crate) fn envelope_in_reply_to(envelope: &Value) -> Option<String> {
    parse_space_envelope(envelope).reply_to
}

pub(crate) fn envelope_sender_conversation(envelope: &Value) -> Option<Uuid> {
    parse_space_envelope(envelope).conversation_id
}

pub(crate) async fn parent_turn_row(
    pool: &SqlitePool,
    envelope: &Value,
) -> Result<Option<(String, Option<String>)>, CollaborationError> {
    let Some(parent_message_id) = envelope_in_reply_to(envelope) else {
        return Ok(None);
    };
    let Some(sender) = envelope_sender_conversation(envelope) else {
        return Ok(None);
    };
    sqlx::query_as::<_, (String, Option<String>)>(
        r#"SELECT id, root_turn_id FROM collaboration_turns
           WHERE space_message_id = ? AND conversation_id = ?
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(parent_message_id)
    .bind(sender.to_string())
    .fetch_optional(pool)
    .await
    .map_err(db)
}

/// Create a running turn for a delivery that obtained an `input_id`.
/// Reuses an existing unfinished turn on unique-index conflict.
pub(crate) async fn bind_delivery_turn(
    pool: &SqlitePool,
    space_id: &str,
    message_id: &str,
    conversation_id: Uuid,
    envelope: &Value,
    round_id: Option<&str>,
    round_ordinal: Option<i64>,
) -> Result<Option<String>, CollaborationError> {
    if !space_tracks_turns(space_id) {
        return Ok(None);
    }
    let now = now_stamp();
    let deadline = stamp(Utc::now() + Duration::minutes(collab_turn_timeout_minutes()));
    let turn_id = Uuid::new_v4().to_string();
    let parent = parent_turn_row(pool, envelope).await?;
    let parent_turn_id = parent.as_ref().map(|(id, _)| id.clone());
    let root_turn_id = parent
        .as_ref()
        .and_then(|(_, root)| root.clone())
        .or_else(|| parent_turn_id.clone())
        .unwrap_or_else(|| turn_id.clone());
    let inserted = sqlx::query(
        r#"INSERT INTO collaboration_turns(
               id, space_id, space_message_id, conversation_id,
               state, deadline_at, parent_turn_id, root_turn_id, round_id, round_ordinal,
               created_at, updated_at
           ) VALUES (?, ?, ?, ?, 'running', ?, ?, ?, ?, ?, ?, ?)"#,
    )
    .bind(&turn_id)
    .bind(space_id)
    .bind(message_id)
    .bind(conversation_id.to_string())
    .bind(&deadline)
    .bind(parent_turn_id.as_deref())
    .bind(&root_turn_id)
    .bind(round_id)
    .bind(round_ordinal)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await;
    match inserted {
        Ok(_) => {
            let _ = append_space_event_pool(
                pool,
                space_id,
                "turn",
                Some(message_id),
                &json!({
                    "action": "started",
                    "turn_id": turn_id,
                    "conversation_id": conversation_id.to_string(),
                    "round_id": round_id,
                    "round_ordinal": round_ordinal,
                }),
            )
            .await;
            Ok(Some(turn_id))
        }
        Err(error) if is_unique_violation(&error) => {
            let existing: Option<String> = sqlx::query_scalar(
                r#"SELECT id FROM collaboration_turns
                   WHERE space_message_id = ? AND conversation_id = ?
                     AND state <> 'finished'
                   LIMIT 1"#,
            )
            .bind(message_id)
            .bind(conversation_id.to_string())
            .fetch_optional(pool)
            .await
            .map_err(db)?;
            tracing::warn!(
                %space_id,
                %message_id,
                %conversation_id,
                existing = existing.as_deref().unwrap_or(""),
                "reusing unfinished collaboration turn instead of inserting a second open turn"
            );
            Ok(existing)
        }
        Err(error) => Err(db(error)),
    }
}

pub(crate) async fn finish_open_turn(
    pool: &SqlitePool,
    message_id: &str,
    conversation_id: Uuid,
    outcome: &str,
) -> Result<(), CollaborationError> {
    sqlx::query(
        r#"UPDATE collaboration_turns
           SET outcome = ?, state = 'finished', updated_at = ?
           WHERE space_message_id = ? AND conversation_id = ? AND state <> 'finished'"#,
    )
    .bind(outcome)
    .bind(now_stamp())
    .bind(message_id)
    .bind(conversation_id.to_string())
    .execute(pool)
    .await
    .map_err(db)?;
    Ok(())
}

pub(crate) async fn close_processing_delivery(
    pool: &SqlitePool,
    conversation_id: Uuid,
    message_id: &str,
    turn_id: Option<&str>,
    outcome: &str,
    receipt_state: &str,
) -> Result<(), CollaborationError> {
    let now = now_stamp();
    sqlx::query(
        r#"UPDATE collaboration_space_deliveries
           SET receipt_state = ?, receipt_updated_at = ?
           WHERE conversation_id = ?
             AND space_message_id = ?
             AND receipt_state IN ('queued', 'processing')"#,
    )
    .bind(receipt_state)
    .bind(&now)
    .bind(conversation_id.to_string())
    .bind(message_id)
    .execute(pool)
    .await
    .map_err(db)?;
    if let Some(turn_id) = turn_id {
        sqlx::query(
            r#"UPDATE collaboration_turns
               SET outcome = ?, state = 'finished', updated_at = ?
               WHERE id = ? AND state <> 'finished'"#,
        )
        .bind(outcome)
        .bind(&now)
        .bind(turn_id)
        .execute(pool)
        .await
        .map_err(db)?;
    } else {
        finish_open_turn(pool, message_id, conversation_id, outcome).await?;
    }
    if let Ok(Some(space_id)) = sqlx::query_scalar::<_, String>(
        "SELECT space_id FROM collaboration_space_messages WHERE id = ?",
    )
    .bind(message_id)
    .fetch_optional(pool)
    .await
    {
        let _ = append_space_event_pool(
            pool,
            &space_id,
            "turn",
            Some(message_id),
            &json!({
                "action": "finished",
                "turn_id": turn_id,
                "conversation_id": conversation_id.to_string(),
                "outcome": outcome,
                "receipt_state": receipt_state,
            }),
        )
        .await;
    }
    Ok(())
}

pub async fn advance_round(
    pool: &SqlitePool,
    round_id: &str,
    delivery_ctx: &DeliveryContext,
) -> Result<bool, CollaborationError> {
    let row: Option<(String, String, String, i64, String)> = sqlx::query_as(
        r#"SELECT space_id, root_message_id, state, current_ordinal, deadline_at
           FROM collaboration_rounds
           WHERE id = ?"#,
    )
    .bind(round_id)
    .fetch_optional(pool)
    .await
    .map_err(db)?;
    let Some((space_id, root_message_id, state, mut current_ordinal, deadline_at)) = row else {
        return Ok(false);
    };
    if state != "open" && state != "closing" {
        return Ok(false);
    }
    let now = now_stamp();
    if deadline_at <= now {
        sqlx::query(
            r#"UPDATE collaboration_rounds
               SET state = 'closed', updated_at = ?
               WHERE id = ? AND state IN ('open', 'closing')"#,
        )
        .bind(&now)
        .bind(round_id)
        .execute(pool)
        .await
        .map_err(db)?;
        sqlx::query(
            r#"UPDATE collaboration_turns
               SET state = 'finished', outcome = 'timeout', error_code = 'round_timeout', updated_at = ?
               WHERE round_id = ? AND state <> 'finished'"#,
        )
        .bind(&now)
        .bind(round_id)
        .execute(pool)
        .await
        .map_err(db)?;
        sqlx::query(
            r#"UPDATE collaboration_space_deliveries
               SET receipt_state = 'timed_out', receipt_updated_at = ?
               WHERE round_id = ? AND receipt_state IN ('queued', 'processing')"#,
        )
        .bind(&now)
        .bind(round_id)
        .execute(pool)
        .await
        .map_err(db)?;
        routing::notify_delivery_sweep(pool);
        let _ = append_space_event_pool(
            pool,
            &space_id,
            "turn",
            Some(&root_message_id),
            &json!({
                "action": "round_timeout",
                "round_id": round_id,
            }),
        )
        .await;
        return Ok(true);
    }

    let mut progressed = false;
    loop {
        let cur_deliv: Option<(String, Option<String>, Option<String>, String)> = sqlx::query_as(
            r#"SELECT receipt_state, turn_id, input_id, space_message_id
               FROM collaboration_space_deliveries
               WHERE round_id = ? AND round_ordinal = ?
               LIMIT 1"#,
        )
        .bind(round_id)
        .bind(current_ordinal)
        .fetch_optional(pool)
        .await
        .map_err(db)?;
        let Some((mut receipt_state, mut turn_id, input_id, slot_message_id)) = cur_deliv else {
            break;
        };
        if receipt_state == "queued" && input_id.is_none() {
            let _ = deliver_pending(pool, &space_id, &slot_message_id, delivery_ctx).await;
            if let Some((new_rs, new_tid)) = sqlx::query_as::<_, (String, Option<String>)>(
                r#"SELECT receipt_state, turn_id
                   FROM collaboration_space_deliveries
                   WHERE round_id = ? AND round_ordinal = ?
                   LIMIT 1"#,
            )
            .bind(round_id)
            .bind(current_ordinal)
            .fetch_optional(pool)
            .await
            .map_err(db)?
            {
                receipt_state = new_rs;
                turn_id = new_tid;
            }
        }
        let mut is_terminal = matches!(
            receipt_state.as_str(),
            "replied" | "passed" | "timed_out" | "cancelled" | "failed"
        );
        if !is_terminal && let Some(tid) = turn_id.as_deref() {
            let turn_state: Option<String> =
                sqlx::query_scalar("SELECT state FROM collaboration_turns WHERE id = ?")
                    .bind(tid)
                    .fetch_optional(pool)
                    .await
                    .map_err(db)?;
            if turn_state.as_deref() == Some("finished") {
                is_terminal = true;
            }
        }
        if !is_terminal
            && !round_slot_is_detachable(
                pool,
                &space_id,
                round_id,
                current_ordinal,
                &receipt_state,
                turn_id.as_deref(),
            )
            .await?
        {
            return Ok(progressed);
        }

        let next_ordinal: Option<i64> = sqlx::query_scalar(
            r#"SELECT MIN(round_ordinal)
               FROM collaboration_space_deliveries
               WHERE round_id = ? AND round_ordinal > ?"#,
        )
        .bind(round_id)
        .bind(current_ordinal)
        .fetch_optional(pool)
        .await
        .map_err(db)?
        .flatten();

        if let Some(next_ord) = next_ordinal {
            let res = sqlx::query(
                r#"UPDATE collaboration_rounds
                   SET current_ordinal = ?, updated_at = ?
                   WHERE id = ? AND current_ordinal = ? AND state IN ('open', 'closing')"#,
            )
            .bind(next_ord)
            .bind(&now)
            .bind(round_id)
            .bind(current_ordinal)
            .execute(pool)
            .await
            .map_err(db)?;
            if res.rows_affected() == 0 {
                return Ok(progressed);
            }
            progressed = true;
            current_ordinal = next_ord;
            let _ = sqlx::query(
                r#"UPDATE collaboration_space_deliveries
                   SET receipt_updated_at = ?
                   WHERE round_id = ? AND round_ordinal = ? AND receipt_state = 'queued'"#,
            )
            .bind(&now)
            .bind(round_id)
            .bind(current_ordinal)
            .execute(pool)
            .await;
            let slot_message_id: String = sqlx::query_scalar(
                r#"SELECT space_message_id FROM collaboration_space_deliveries
                   WHERE round_id = ? AND round_ordinal = ?
                   LIMIT 1"#,
            )
            .bind(round_id)
            .bind(current_ordinal)
            .fetch_optional(pool)
            .await
            .map_err(db)?
            .unwrap_or_else(|| root_message_id.clone());
            let _ = deliver_pending(pool, &space_id, &slot_message_id, delivery_ctx).await;
            let next_state: Option<(String, Option<String>)> = sqlx::query_as(
                r#"SELECT receipt_state, input_id
                   FROM collaboration_space_deliveries
                   WHERE round_id = ? AND round_ordinal = ?
                   LIMIT 1"#,
            )
            .bind(round_id)
            .bind(current_ordinal)
            .fetch_optional(pool)
            .await
            .map_err(db)?;
            if let Some((rs, inp)) = next_state
                && (rs == "processing" || (rs == "queued" && inp.is_some()))
            {
                return Ok(true);
            }
        } else if round_has_unfinished_slots(pool, round_id).await? {
            return Ok(progressed);
        } else {
            break;
        }
    }

    sqlx::query(
        r#"UPDATE collaboration_rounds
           SET state = 'closed', updated_at = ?
           WHERE id = ? AND state IN ('open', 'closing')"#,
    )
    .bind(&now)
    .bind(round_id)
    .execute(pool)
    .await
    .map_err(db)?;
    let _ = append_space_event_pool(
        pool,
        &space_id,
        "turn",
        Some(&root_message_id),
        &json!({
            "action": "round_closed",
            "round_id": round_id,
        }),
    )
    .await;
    Ok(true)
}

async fn round_slot_is_detachable(
    pool: &SqlitePool,
    space_id: &str,
    round_id: &str,
    ordinal: i64,
    receipt_state: &str,
    turn_id: Option<&str>,
) -> Result<bool, CollaborationError> {
    if !matches!(receipt_state, "queued" | "processing") {
        return Ok(false);
    }
    type DeliverySlotRow = (
        String,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
    );
    let row: Option<DeliverySlotRow> = sqlx::query_as(
        r#"SELECT d.conversation_id, d.receipt_updated_at, t.created_at, d.space_message_id, d.input_id
           FROM collaboration_space_deliveries d
           LEFT JOIN collaboration_turns t ON t.id = d.turn_id
           WHERE d.round_id = ? AND d.round_ordinal = ?
           LIMIT 1"#,
    )
    .bind(round_id)
    .bind(ordinal)
    .fetch_optional(pool)
    .await
    .map_err(db)?;
    let Some((conversation_id, receipt_updated_at, turn_created_at, space_message_id, input_id)) =
        row
    else {
        return Ok(false);
    };
    let Ok(cid) = Uuid::parse_str(&conversation_id) else {
        return Ok(false);
    };
    let trigger_seq: i64 =
        sqlx::query_scalar("SELECT seq FROM collaboration_space_messages WHERE id = ?")
            .bind(&space_message_id)
            .fetch_optional(pool)
            .await
            .map_err(db)?
            .unwrap_or(0);
    if member_posted_after(pool, space_id, cid, trigger_seq).await? {
        return Ok(true);
    }
    if receipt_state == "queued" && input_id.is_none() {
        return Ok(false);
    }
    if let Some(tool_start) = space_turn_tool_started_at(cid) {
        let elapsed = Utc::now().signed_duration_since(tool_start);
        return Ok(elapsed.num_seconds() >= collab_round_grace_secs());
    }
    let started = turn_created_at
        .as_deref()
        .or(receipt_updated_at.as_deref())
        .and_then(parse_stamp);
    if conversation_has_open_tool_calls(pool, cid).await? {
        return Ok(true);
    }
    if let Some(started) = started {
        let elapsed = Utc::now().signed_duration_since(started);
        if elapsed.num_seconds() >= collab_round_turn_wait_secs() {
            return Ok(true);
        }
    }
    let _ = turn_id;
    Ok(false)
}

fn normalize_tool_call_status_for_round(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "pending" => "pending",
        "running" => "running",
        "completed" => "completed",
        "failed" | "denied" | "declined" | "timed_out" | "timedout" | "error" => "failed",
        "cancelled" | "canceled" => "cancelled",
        _ => "running",
    }
}

async fn conversation_has_open_tool_calls(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<bool, CollaborationError> {
    let active_turns: Vec<(Uuid, String)> = sqlx::query_as(
        r#"SELECT id, status FROM conversation_turns
           WHERE conversation_id = ?
             AND status IN ('blocked', 'running', 'pending', 'queued')"#,
    )
    .bind(conversation_id)
    .fetch_all(pool)
    .await
    .map_err(db)?;

    if active_turns.iter().any(|(_, status)| status == "blocked") {
        return Ok(true);
    }

    for (turn_id, _) in active_turns {
        let payloads: Vec<String> = sqlx::query_scalar(
            r#"SELECT normalized_json FROM conversation_events
               WHERE conversation_id = ?
                 AND turn_id = ?
                 AND event_kind = 'tool_call_upsert'
               ORDER BY sequence ASC"#,
        )
        .bind(conversation_id)
        .bind(turn_id)
        .fetch_all(pool)
        .await
        .map_err(db)?;

        if !payloads.is_empty() {
            let mut status_by_call: std::collections::HashMap<String, &'static str> =
                std::collections::HashMap::new();
            for payload in payloads {
                if let Ok(agents::conversation::ConversationEvent::ToolCallUpsert { tool_call }) =
                    serde_json::from_str::<agents::conversation::ConversationEvent>(&payload)
                {
                    let next = tool_call
                        .status
                        .as_deref()
                        .map(normalize_tool_call_status_for_round);
                    match status_by_call.get_mut(&tool_call.tool_call_id) {
                        Some(existing) => {
                            if let Some(status) = next {
                                *existing = status;
                            }
                        }
                        None => {
                            status_by_call
                                .insert(tool_call.tool_call_id, next.unwrap_or("running"));
                        }
                    }
                }
            }
            if status_by_call
                .values()
                .any(|status| matches!(*status, "pending" | "running"))
            {
                return Ok(true);
            }
            continue;
        }

        // Legacy fallback for pre-upgrade turns whose tool calls were persisted
        // only in `conversation_tool_calls`.
        let legacy_open: Option<i64> = sqlx::query_scalar(
            r#"SELECT 1 FROM conversation_tool_calls
               WHERE turn_id = ?
                 AND status IN ('pending', 'running')
               LIMIT 1"#,
        )
        .bind(turn_id)
        .fetch_optional(pool)
        .await
        .map_err(db)?;
        if legacy_open.is_some() {
            return Ok(true);
        }
    }

    Ok(false)
}

fn parse_stamp(raw: &str) -> Option<chrono::DateTime<Utc>> {
    chrono::DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

async fn round_has_unfinished_slots(
    pool: &SqlitePool,
    round_id: &str,
) -> Result<bool, CollaborationError> {
    let open: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM collaboration_space_deliveries
           WHERE round_id = ? AND receipt_state IN ('queued', 'processing')"#,
    )
    .bind(round_id)
    .fetch_one(pool)
    .await
    .map_err(db)?;
    Ok(open > 0)
}

pub(crate) async fn has_active_collaboration_rounds(pool: &SqlitePool) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM collaboration_rounds WHERE state IN ('open', 'closing') LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .is_some()
}


mod turn_finalize;
pub use turn_finalize::*;
