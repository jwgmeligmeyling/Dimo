//! Collaboration member identity (phase 1).
//!
//! A *member* is an identity (name, avatar, role, agent). A *thread* is either
//! a group thread (same id as the collaboration space it replaces) or a direct
//! thread between the user and one member. Every `(member, thread)` pair owns
//! exactly one underlying conversation, recorded in
//! `collaboration_thread_members`. [`resolve_session`] is the single place that
//! maps an identity plus a thread to a conversation, creating it when missing.
//!
//! `collaboration_space_members` remains the per-space seat projection used by
//! the existing delivery, receipt and dedupe code. Each agent seat points at
//! the conversation that [`resolve_session`] returns for that seat.

use std::collections::HashMap;

use api_types::pulse::BotConversationScope;
use chrono::{SecondsFormat, Utc};
use sqlx::{SqliteConnection, SqlitePool};
use uuid::Uuid;

/// Prefix of the synthetic per-workspace "undecided" space id.
pub const UNASSIGNED_PREFIX: &str = "unassigned:";
/// Prefix of direct thread ids.
pub const DIRECT_PREFIX: &str = "direct:";

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Deterministic member id for a member backfilled from a legacy conversation.
pub fn member_id_for_conversation(conversation_id: Uuid) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_OID,
        format!("dimo-member:{conversation_id}").as_bytes(),
    )
    .to_string()
}

/// Deterministic conversation id for `(member, thread)` when one is created.
pub fn thread_session_id(member_id: &str, thread_id: &str) -> Uuid {
    Uuid::new_v5(
        &Uuid::NAMESPACE_OID,
        format!("dimo-member-thread:{member_id}:{thread_id}").as_bytes(),
    )
}

pub fn direct_thread_id(member_id: &str) -> String {
    format!("{DIRECT_PREFIX}{member_id}")
}

/// Extra BotSpace thread: `direct:<member_id>/<session_id>`.
pub fn extra_direct_thread_id(member_id: &str, session_id: &str) -> String {
    format!("{DIRECT_PREFIX}{member_id}/{session_id}")
}

/// Member id encoded in a direct (or extra-direct) thread id.
pub fn parse_direct_member_id(thread_id: &str) -> Option<&str> {
    let rest = thread_id.strip_prefix(DIRECT_PREFIX)?.trim();
    if rest.is_empty() {
        return None;
    }
    rest.split('/').next().filter(|part| !part.is_empty())
}

/// Primary BotSpace `direct:<member_id>` with no extra-session suffix.
pub fn is_primary_direct_thread(thread_id: &str) -> bool {
    let Some(rest) = thread_id.strip_prefix(DIRECT_PREFIX) else {
        return false;
    };
    let rest = rest.trim();
    !rest.is_empty() && !rest.contains('/')
}

/// User-created extra BotSpace `direct:<member_id>/<session_uuid>`.
pub fn is_extra_direct_thread(thread_id: &str) -> bool {
    let Some(rest) = thread_id.strip_prefix(DIRECT_PREFIX) else {
        return false;
    };
    rest.contains('/')
}

pub fn is_pulse_thread(thread_id: &str) -> bool {
    thread_id.starts_with("pulse:")
}

pub fn parse_unassigned_workspace(space_id: &str) -> Option<Uuid> {
    space_id
        .strip_prefix(UNASSIGNED_PREFIX)
        .and_then(|raw| Uuid::parse_str(raw).ok())
}

/// Thread that a seat in `space_id` belongs to for `member_id`.
pub fn thread_for_seat(space_id: &str, member_id: &str) -> String {
    if parse_unassigned_workspace(space_id).is_some() {
        direct_thread_id(member_id)
    } else {
        space_id.to_string()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("{0} was not found")]
    NotFound(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct MemberRow {
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
    pub role_id: Option<String>,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ThreadRow {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ThreadMemberRow {
    pub thread_id: String,
    pub member_id: String,
    pub conversation_id: String,
    pub status: String,
}

pub async fn load_member_in(
    conn: &mut SqliteConnection,
    member_id: &str,
) -> Result<Option<MemberRow>, sqlx::Error> {
    sqlx::query_as::<_, MemberRow>(
        "SELECT id, name, avatar, role_id, agent, model, created_at
         FROM collaboration_members WHERE id = ?",
    )
    .bind(member_id)
    .fetch_optional(&mut *conn)
    .await
}

pub async fn load_thread_in(
    conn: &mut SqliteConnection,
    thread_id: &str,
) -> Result<Option<ThreadRow>, sqlx::Error> {
    sqlx::query_as::<_, ThreadRow>(
        "SELECT id, kind, title, workspace_id FROM collaboration_threads WHERE id = ?",
    )
    .bind(thread_id)
    .fetch_optional(&mut *conn)
    .await
}

/// The `(thread, member)` binding that owns `conversation_id`, if any.
pub async fn binding_of_conversation_in(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
) -> Result<Option<ThreadMemberRow>, sqlx::Error> {
    sqlx::query_as::<_, ThreadMemberRow>(
        "SELECT thread_id, member_id, conversation_id, status
         FROM collaboration_thread_members WHERE conversation_id = ?",
    )
    .bind(conversation_id.to_string())
    .fetch_optional(&mut *conn)
    .await
}

pub async fn thread_members_in(
    conn: &mut SqliteConnection,
    thread_id: &str,
) -> Result<Vec<ThreadMemberRow>, sqlx::Error> {
    sqlx::query_as::<_, ThreadMemberRow>(
        "SELECT thread_id, member_id, conversation_id, status
         FROM collaboration_thread_members WHERE thread_id = ? ORDER BY joined_at, member_id",
    )
    .bind(thread_id)
    .fetch_all(&mut *conn)
    .await
}

pub async fn member_bindings_in(
    conn: &mut SqliteConnection,
    member_id: &str,
) -> Result<Vec<ThreadMemberRow>, sqlx::Error> {
    sqlx::query_as::<_, ThreadMemberRow>(
        "SELECT thread_id, member_id, conversation_id, status
         FROM collaboration_thread_members WHERE member_id = ? ORDER BY joined_at, thread_id",
    )
    .bind(member_id)
    .fetch_all(&mut *conn)
    .await
}

/// Member identity for a conversation. A conversation that is not bound yet
/// gets a deterministic member derived from its persona (role_id inherited)
/// or, failing that, from the session row.
pub async fn ensure_member_for_conversation_in(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
    fallback_name: Option<&str>,
) -> Result<String, IdentityError> {
    if let Some(binding) = binding_of_conversation_in(&mut *conn, conversation_id).await? {
        return Ok(binding.member_id);
    }
    let member_id = member_id_for_conversation(conversation_id);
    if load_member_in(&mut *conn, &member_id).await?.is_some() {
        return Ok(member_id);
    }
    let persona = sqlx::query_as::<_, (String, Option<String>, String)>(
        "SELECT name, role_id, agent_id FROM conversation_personas WHERE conversation_id = ?",
    )
    .bind(conversation_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    let session = sqlx::query_as::<_, (Option<String>, Option<String>)>(
        "SELECT name, agent_id FROM sessions WHERE id = ?",
    )
    .bind(conversation_id)
    .fetch_optional(&mut *conn)
    .await?;
    let non_empty = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    let name = non_empty(persona.as_ref().map(|p| p.0.clone()))
        .or_else(|| non_empty(fallback_name.map(str::to_string)))
        .or_else(|| non_empty(session.as_ref().and_then(|s| s.0.clone())))
        .unwrap_or_else(|| utils::ui_text!("Member", "成员"));
    let role_id = non_empty(persona.as_ref().and_then(|p| p.1.clone()));
    let agent = non_empty(persona.as_ref().map(|p| p.2.clone()))
        .or_else(|| non_empty(session.as_ref().and_then(|s| s.1.clone())));
    sqlx::query(
        "INSERT INTO collaboration_members (id, name, avatar, role_id, agent, model, created_at)
         VALUES (?, ?, NULL, ?, ?, NULL, ?)
         ON CONFLICT(id) DO NOTHING",
    )
    .bind(&member_id)
    .bind(&name)
    .bind(role_id)
    .bind(agent)
    .bind(now())
    .execute(&mut *conn)
    .await?;
    Ok(member_id)
}

/// Create the thread row backing a seat in `space_id` if it does not exist.
pub async fn ensure_thread_for_seat_in(
    conn: &mut SqliteConnection,
    space_id: &str,
    member_id: &str,
) -> Result<String, IdentityError> {
    let thread_id = thread_for_seat(space_id, member_id);
    if let Some(workspace_id) = parse_unassigned_workspace(space_id) {
        let title: Option<String> =
            sqlx::query_scalar("SELECT name FROM collaboration_members WHERE id = ?")
                .bind(member_id)
                .fetch_optional(&mut *conn)
                .await?;
        sqlx::query(
            "INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at, space_cutover_seq, space_cutover_at)
             VALUES (?, 'direct', ?, ?, ?, 0, ?)
             ON CONFLICT(id) DO NOTHING",
        )
        .bind(&thread_id)
        .bind(title.unwrap_or_default())
        .bind(workspace_id.to_string())
        .bind(now())
        .bind(now())
        .execute(&mut *conn)
        .await?;
    } else {
        let inserted = sqlx::query(
            "INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at)
             SELECT id, 'group', name, workspace_id, created_at
             FROM collaboration_spaces WHERE id = ?
             ON CONFLICT(id) DO UPDATE SET title = excluded.title",
        )
        .bind(space_id)
        .execute(&mut *conn)
        .await?;
        if inserted.rows_affected() == 0 && load_thread_in(&mut *conn, &thread_id).await?.is_none()
        {
            return Err(IdentityError::NotFound("space"));
        }
    }
    Ok(thread_id)
}

/// Record that `conversation_id` is the conversation of the agent seat it
/// occupies in `space_id`. Returns `(member_id, thread_id, resolved)` where
/// `resolved.conversation_id` is the one [`resolve_session`] will hand out. A
/// conversation that already belongs to another thread keeps that binding;
/// the caller must then use the returned conversation for this seat.
pub async fn bind_seat_in(
    conn: &mut SqliteConnection,
    space_id: &str,
    conversation_id: Uuid,
    fallback_name: Option<&str>,
) -> Result<(String, String, ResolvedSession), IdentityError> {
    let member_id =
        ensure_member_for_conversation_in(&mut *conn, conversation_id, fallback_name).await?;
    let thread_id = ensure_thread_for_seat_in(&mut *conn, space_id, &member_id).await?;
    if let Some(binding) = binding_of_conversation_in(&mut *conn, conversation_id).await?
        && binding.thread_id != thread_id
    {
        let resolved = resolve_session_in(&mut *conn, &member_id, &thread_id).await?;
        return Ok((member_id, thread_id, resolved));
    }
    sqlx::query(
        "INSERT INTO collaboration_thread_members
           (thread_id, member_id, conversation_id, last_seen_message_id, status, joined_at)
         VALUES (?, ?, ?, NULL, 'active', ?)
         ON CONFLICT DO NOTHING",
    )
    .bind(&thread_id)
    .bind(&member_id)
    .bind(conversation_id.to_string())
    .bind(now())
    .execute(&mut *conn)
    .await?;
    let resolved = resolve_session_in(&mut *conn, &member_id, &thread_id).await?;
    Ok((member_id, thread_id, resolved))
}

/// Move the binding that owns `conversation_id` to the seat in `space_id`.
/// Used when the product transfers a conversation (e.g. from the undecided
/// space into a group) instead of opening a second one.
pub async fn transfer_conversation_in(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
    space_id: &str,
    fallback_name: Option<&str>,
) -> Result<(), IdentityError> {
    let member_id =
        ensure_member_for_conversation_in(&mut *conn, conversation_id, fallback_name).await?;
    let thread_id = ensure_thread_for_seat_in(&mut *conn, space_id, &member_id).await?;
    let occupied: Option<String> = sqlx::query_scalar(
        "SELECT conversation_id FROM collaboration_thread_members
         WHERE thread_id = ? AND member_id = ?",
    )
    .bind(&thread_id)
    .bind(&member_id)
    .fetch_optional(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM collaboration_thread_members WHERE conversation_id = ?")
        .bind(conversation_id.to_string())
        .execute(&mut *conn)
        .await?;
    if occupied.is_some_and(|existing| existing != conversation_id.to_string()) {
        // The member already has its own conversation in that thread.
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO collaboration_thread_members
           (thread_id, member_id, conversation_id, last_seen_message_id, status, joined_at)
         VALUES (?, ?, ?, NULL, 'active', ?)
         ON CONFLICT DO NOTHING",
    )
    .bind(&thread_id)
    .bind(&member_id)
    .bind(conversation_id.to_string())
    .bind(now())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Drop the binding of a conversation (seat removed or conversation archived).
pub async fn unbind_conversation_in(
    conn: &mut SqliteConnection,
    conversation_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM collaboration_thread_members WHERE conversation_id = ?")
        .bind(conversation_id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSession {
    pub conversation_id: Uuid,
    /// True when this call created the conversation.
    pub created: bool,
    /// Conversation the new one was templated from (persona/agent source).
    pub template_conversation_id: Option<Uuid>,
}

/// Map `(member, thread)` to its conversation, creating it when missing.
///
/// A new conversation copies agent/executor from the member's earliest bound
/// conversation and its persona snapshot; without one it uses the member row
/// (and the role persona when `role_id` is set). Session title stays unset so
/// the ordinary 新会话 / first-message / Agent auto-name path applies. The new
/// id is deterministic, so concurrent or repeated calls converge on one row.
pub async fn resolve_session_in(
    conn: &mut SqliteConnection,
    member_id: &str,
    thread_id: &str,
) -> Result<ResolvedSession, IdentityError> {
    let bound = bound_conversation_in(&mut *conn, thread_id, member_id).await?;
    if let Some(existing) = bound
        && sqlx::query_scalar::<_, i64>(
            "SELECT 1 FROM sessions WHERE id = ? AND deleted_at IS NULL AND status != 'archived'",
        )
        .bind(existing)
        .fetch_optional(&mut *conn)
        .await?
        .is_some()
    {
        return Ok(ResolvedSession {
            conversation_id: existing,
            created: false,
            template_conversation_id: None,
        });
    }
    let member = load_member_in(&mut *conn, member_id)
        .await?
        .ok_or(IdentityError::NotFound("member"))?;
    let thread = load_thread_in(&mut *conn, thread_id)
        .await?
        .ok_or(IdentityError::NotFound("thread"))?;
    let template = sqlx::query_scalar::<_, String>(
        "SELECT tm.conversation_id FROM collaboration_thread_members tm
         JOIN sessions s ON lower(hex(s.id)) = replace(tm.conversation_id, '-', '')
         WHERE tm.member_id = ?
         ORDER BY (s.deleted_at IS NULL AND s.status != 'archived') DESC, tm.joined_at, tm.thread_id
         LIMIT 1",
    )
    .bind(member_id)
    .fetch_optional(&mut *conn)
    .await?
    .and_then(|raw| Uuid::parse_str(&raw).ok());
    let template_session = match template {
        Some(id) => {
            sqlx::query_as::<_, (Uuid, Option<String>, Option<String>)>(
                "SELECT workspace_id, executor, agent_id FROM sessions WHERE id = ?",
            )
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?
        }
        None => None,
    };
    let workspace_id = match thread
        .workspace_id
        .as_deref()
        .and_then(|raw| Uuid::parse_str(raw).ok())
    {
        Some(id) => id,
        None => template_session
            .as_ref()
            .map(|session| session.0)
            .ok_or(IdentityError::NotFound("workspace"))?,
    };
    let candidate_id = bound.unwrap_or_else(|| thread_session_id(member_id, thread_id));
    let candidate_occupied_dead = sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM sessions WHERE id = ? AND (deleted_at IS NOT NULL OR status = 'archived')",
    )
    .bind(candidate_id)
    .fetch_optional(&mut *conn)
    .await?
    .is_some();
    let new_id = if candidate_occupied_dead {
        Uuid::new_v4()
    } else {
        candidate_id
    };
    let executor = template_session.as_ref().and_then(|s| s.1.clone());
    let agent = member
        .agent
        .clone()
        .or_else(|| template_session.as_ref().and_then(|s| s.2.clone()));
    let mut tx = sqlx::Connection::begin(&mut *conn).await?;
    let session_inserted = sqlx::query(
        "INSERT INTO sessions (id, workspace_id, name, executor, agent_id)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(id) DO NOTHING",
    )
    .bind(new_id)
    .bind(workspace_id)
    .bind(Option::<String>::None)
    .bind(executor)
    .bind(&agent)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let copied = match template {
        Some(template) => sqlx::query(
            "INSERT INTO conversation_personas
               (conversation_id, role_id, name, team_name, summary, agent_id,
                persona_prompt, snapshotted_at)
             SELECT ?, role_id, name, team_name, summary, agent_id, persona_prompt, ?
             FROM conversation_personas WHERE conversation_id = ?
             ON CONFLICT(conversation_id) DO NOTHING",
        )
        .bind(new_id.to_string())
        .bind(now())
        .bind(template.to_string())
        .execute(&mut *tx)
        .await?
        .rows_affected(),
        None => 0,
    };
    if copied == 0 {
        let mut inserted_from_role = 0;
        if let Some(role_id) = member.role_id.as_deref() {
            inserted_from_role = sqlx::query(
                "INSERT INTO conversation_personas
                   (conversation_id, role_id, name, team_name, summary, agent_id,
                    persona_prompt, snapshotted_at)
                 SELECT ?, r.id, ?, t.name, r.summary, r.agent_id, r.persona_prompt, ?
                 FROM collaboration_roles r
                 LEFT JOIN collaboration_teams t ON t.id = r.team_id
                 WHERE r.id = ?
                 ON CONFLICT(conversation_id) DO NOTHING",
            )
            .bind(new_id.to_string())
            .bind(&member.name)
            .bind(now())
            .bind(role_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        }
        if inserted_from_role == 0 {
            sqlx::query(
                "INSERT INTO conversation_personas
                   (conversation_id, role_id, name, team_name, summary, agent_id,
                    persona_prompt, snapshotted_at)
                 SELECT ?, m.role_id, m.name, NULL, '', COALESCE(NULLIF(trim(m.agent), ''), ?), COALESCE(m.persona_prompt, ''), ?
                 FROM collaboration_members m
                 WHERE m.id = ?
                 ON CONFLICT(conversation_id) DO NOTHING",
            )
            .bind(new_id.to_string())
            .bind(agent.as_deref().unwrap_or("codex"))
            .bind(now())
            .bind(member_id)
            .execute(&mut *tx)
            .await?;
        }
    }
    let replaced_dead_bound = bound.is_some_and(|old_id| old_id != new_id);
    let inserted = if replaced_dead_bound {
        sqlx::query(
            "INSERT INTO collaboration_thread_members
               (thread_id, member_id, conversation_id, last_seen_message_id, status, joined_at)
             VALUES (?, ?, ?, NULL, 'active', ?)
             ON CONFLICT(thread_id, member_id) DO UPDATE SET
               conversation_id = excluded.conversation_id,
               last_seen_message_id = NULL,
               status = 'active'",
        )
        .bind(thread_id)
        .bind(member_id)
        .bind(new_id.to_string())
        .bind(now())
        .execute(&mut *tx)
        .await?
        .rows_affected()
    } else {
        sqlx::query(
            "INSERT INTO collaboration_thread_members
               (thread_id, member_id, conversation_id, last_seen_message_id, status, joined_at)
             VALUES (?, ?, ?, NULL, 'active', ?)
             ON CONFLICT DO NOTHING",
        )
        .bind(thread_id)
        .bind(member_id)
        .bind(new_id.to_string())
        .bind(now())
        .execute(&mut *tx)
        .await?
        .rows_affected()
    };
    if let Some(old_id) = bound
        && old_id != new_id
    {
        sqlx::query(
            "UPDATE collaboration_space_members
             SET conversation_id = ?
             WHERE space_id = ? AND conversation_id = ?",
        )
        .bind(new_id.to_string())
        .bind(thread_id)
        .bind(old_id.to_string())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    let conversation_id = bound_conversation_in(&mut *conn, thread_id, member_id)
        .await?
        .ok_or(IdentityError::NotFound("conversation"))?;
    Ok(ResolvedSession {
        conversation_id,
        created: (inserted > 0 || session_inserted > 0) && conversation_id == new_id,
        template_conversation_id: template,
    })
}

async fn bound_conversation_in(
    conn: &mut SqliteConnection,
    thread_id: &str,
    member_id: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, String>(
        "SELECT conversation_id FROM collaboration_thread_members
         WHERE thread_id = ? AND member_id = ?",
    )
    .bind(thread_id)
    .bind(member_id)
    .fetch_optional(&mut *conn)
    .await?
    .and_then(|raw| Uuid::parse_str(&raw).ok()))
}

// Pool entry points; each `*_in` variant runs on a caller-provided
// connection or transaction.

pub async fn load_member(
    pool: &SqlitePool,
    member_id: &str,
) -> Result<Option<MemberRow>, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    load_member_in(&mut conn, member_id).await
}

pub async fn load_thread(
    pool: &SqlitePool,
    thread_id: &str,
) -> Result<Option<ThreadRow>, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    load_thread_in(&mut conn, thread_id).await
}

pub async fn binding_of_conversation(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<Option<ThreadMemberRow>, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    binding_of_conversation_in(&mut conn, conversation_id).await
}

pub async fn thread_members(
    pool: &SqlitePool,
    thread_id: &str,
) -> Result<Vec<ThreadMemberRow>, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    thread_members_in(&mut conn, thread_id).await
}

pub async fn member_bindings(
    pool: &SqlitePool,
    member_id: &str,
) -> Result<Vec<ThreadMemberRow>, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    member_bindings_in(&mut conn, member_id).await
}

pub async fn ensure_member_for_conversation(
    pool: &SqlitePool,
    conversation_id: Uuid,
    fallback_name: Option<&str>,
) -> Result<String, IdentityError> {
    let mut conn = pool.acquire().await?;
    ensure_member_for_conversation_in(&mut conn, conversation_id, fallback_name).await
}

pub async fn ensure_thread_for_seat(
    pool: &SqlitePool,
    space_id: &str,
    member_id: &str,
) -> Result<String, IdentityError> {
    let mut conn = pool.acquire().await?;
    ensure_thread_for_seat_in(&mut conn, space_id, member_id).await
}

pub async fn bind_seat(
    pool: &SqlitePool,
    space_id: &str,
    conversation_id: Uuid,
    fallback_name: Option<&str>,
) -> Result<(String, String, ResolvedSession), IdentityError> {
    let mut conn = pool.acquire().await?;
    bind_seat_in(&mut conn, space_id, conversation_id, fallback_name).await
}

pub async fn transfer_conversation(
    pool: &SqlitePool,
    conversation_id: Uuid,
    space_id: &str,
    fallback_name: Option<&str>,
) -> Result<(), IdentityError> {
    let mut conn = pool.acquire().await?;
    transfer_conversation_in(&mut conn, conversation_id, space_id, fallback_name).await
}

pub async fn unbind_conversation(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<(), sqlx::Error> {
    let mut conn = pool.acquire().await?;
    unbind_conversation_in(&mut conn, conversation_id).await
}

pub async fn resolve_session(
    pool: &SqlitePool,
    member_id: &str,
    thread_id: &str,
) -> Result<ResolvedSession, IdentityError> {
    let mut conn = pool.acquire().await?;
    resolve_session_in(&mut conn, member_id, thread_id).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PulseBotSession {
    pub conversation_id: Uuid,
    pub workspace_id: Uuid,
    pub agent: String,
    pub model: Option<String>,
}

/// Resolves (or deterministically provisions) the persistent Bot conversation
/// for a Pulse `Bot` target or Dual-Primitive `Bot` workflow step without ever
/// resetting the Bot's accumulated conversation history across runs.
pub async fn resolve_pulse_bot_session(
    pool: &SqlitePool,
    member_id: &str,
    topic_thread_key: Option<&str>,
    fallback_workspace_id: Uuid,
) -> Result<PulseBotSession, IdentityError> {
    let mut conn = pool.acquire().await?;
    if load_member_in(&mut conn, member_id).await?.is_none() {
        let ts = now();
        sqlx::query(
            "INSERT INTO collaboration_members (id, name, avatar, role_id, agent, model, created_at)
             VALUES (?, ?, NULL, NULL, 'codex', NULL, ?)
             ON CONFLICT(id) DO NOTHING",
        )
        .bind(member_id)
        .bind(member_id)
        .bind(&ts)
        .execute(&mut *conn)
        .await?;
    }
    let member = load_member_in(&mut conn, member_id)
        .await?
        .ok_or(IdentityError::NotFound("member"))?;
    let thread_id = match topic_thread_key.filter(|key| !key.trim().is_empty()) {
        Some(topic_key) => {
            let tid = format!("pulse:{member_id}:{topic_key}");
            let ts = now();
            let parent = direct_thread_id(member_id);
            sqlx::query(
                "INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at, space_cutover_seq, space_cutover_at, parent_thread_id)
                 VALUES (?, 'direct', ?, ?, ?, 0, ?, ?)
                 ON CONFLICT(id) DO NOTHING",
            )
            .bind(&tid)
            .bind(format!("{} · {topic_key}", member.name))
            .bind(fallback_workspace_id.to_string())
            .bind(&ts)
            .bind(&ts)
            .bind(&parent)
            .execute(&mut *conn)
            .await?;
            tid
        }
        None => {
            let unassigned = format!("{UNASSIGNED_PREFIX}{fallback_workspace_id}");
            ensure_thread_for_seat_in(&mut conn, &unassigned, member_id).await?
        }
    };
    let resolved = resolve_session_in(&mut conn, member_id, &thread_id).await?;
    pulse_bot_session_from_member(
        &mut conn,
        &member,
        resolved.conversation_id,
        fallback_workspace_id,
    )
    .await
}

async fn pulse_bot_session_from_member(
    conn: &mut SqliteConnection,
    member: &MemberRow,
    conversation_id: Uuid,
    fallback_workspace_id: Uuid,
) -> Result<PulseBotSession, IdentityError> {
    let session_workspace: Option<Uuid> =
        sqlx::query_scalar("SELECT workspace_id FROM sessions WHERE id = ?")
            .bind(conversation_id)
            .fetch_optional(&mut *conn)
            .await?;
    let agent = member
        .agent
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "codex".to_string());
    Ok(PulseBotSession {
        conversation_id,
        workspace_id: session_workspace.unwrap_or(fallback_workspace_id),
        agent,
        model: member
            .model
            .clone()
            .filter(|value| !value.trim().is_empty()),
    })
}

/// Insert a user-visible extra BotSpace thread `direct:<member_id>/<uuid>`.
pub async fn insert_extra_direct_thread(
    pool: &SqlitePool,
    member_id: &str,
    workspace_id: Uuid,
) -> Result<String, IdentityError> {
    let mut conn = pool.acquire().await?;
    insert_extra_direct_thread_in(&mut conn, member_id, workspace_id).await
}

async fn insert_extra_direct_thread_in(
    conn: &mut SqliteConnection,
    member_id: &str,
    workspace_id: Uuid,
) -> Result<String, IdentityError> {
    let member = load_member_in(&mut *conn, member_id)
        .await?
        .ok_or(IdentityError::NotFound("member"))?;
    let extra_id = extra_direct_thread_id(member_id, &Uuid::new_v4().to_string());
    let parent = direct_thread_id(member_id);
    let ts = now();
    sqlx::query(
        "INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at, space_cutover_seq, space_cutover_at, parent_thread_id)
         VALUES (?, 'direct', ?, ?, ?, 0, ?, ?)",
    )
    .bind(&extra_id)
    .bind(&member.name)
    .bind(workspace_id.to_string())
    .bind(&ts)
    .bind(&ts)
    .bind(&parent)
    .execute(&mut *conn)
    .await?;
    Ok(extra_id)
}

/// Pulse / workflow Bot run: Home Chat, hidden topic thread, new extra session, or a bound extra.
pub async fn resolve_pulse_bot_run_session(
    pool: &SqlitePool,
    member_id: &str,
    scope: BotConversationScope,
    thread_key: Option<&str>,
    fallback_workspace_id: Uuid,
) -> Result<PulseBotSession, IdentityError> {
    match scope {
        BotConversationScope::FixedPrimary => {
            resolve_pulse_bot_session(pool, member_id, None, fallback_workspace_id).await
        }
        BotConversationScope::PerThreadTopic => {
            resolve_pulse_bot_session(pool, member_id, thread_key, fallback_workspace_id).await
        }
        BotConversationScope::NewSession => {
            let extra_id =
                insert_extra_direct_thread(pool, member_id, fallback_workspace_id).await?;
            resolve_pulse_bot_session_on_thread(pool, member_id, &extra_id, fallback_workspace_id)
                .await
        }
        BotConversationScope::BoundThread => {
            let thread_id = thread_key
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or(IdentityError::NotFound("thread"))?;
            let mut conn = pool.acquire().await?;
            let thread = load_thread_in(&mut conn, thread_id)
                .await?
                .ok_or(IdentityError::NotFound("thread"))?;
            if parse_direct_member_id(&thread.id) != Some(member_id) {
                return Err(IdentityError::NotFound("thread"));
            }
            drop(conn);
            resolve_pulse_bot_session_on_thread(pool, member_id, thread_id, fallback_workspace_id)
                .await
        }
    }
}

async fn resolve_pulse_bot_session_on_thread(
    pool: &SqlitePool,
    member_id: &str,
    thread_id: &str,
    fallback_workspace_id: Uuid,
) -> Result<PulseBotSession, IdentityError> {
    let mut conn = pool.acquire().await?;
    let member = load_member_in(&mut conn, member_id)
        .await?
        .ok_or(IdentityError::NotFound("member"))?;
    let resolved = resolve_session_in(&mut conn, member_id, thread_id).await?;
    pulse_bot_session_from_member(
        &mut conn,
        &member,
        resolved.conversation_id,
        fallback_workspace_id,
    )
    .await
}

/// Binding that owns a member session inside a workspace, for session-list titles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSessionBinding {
    pub conversation_id: Uuid,
    pub member_id: String,
    pub member_name: String,
    pub thread_id: String,
    pub thread_kind: String,
    pub thread_title: String,
    /// Active members of a group thread in join order (the group avatar);
    /// empty for direct threads.
    pub thread_members: Vec<ThreadMemberRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadMemberRef {
    pub member_id: String,
    pub name: String,
    pub conversation_id: String,
}

/// Name shown in direct-thread session titles for the user side.
pub const DIRECT_THREAD_USER_LABEL: &str = "User";

impl WorkspaceSessionBinding {
    /// `User → 小A` for a direct chat, `后端群 → 小A` inside a group.
    pub fn session_title(&self) -> String {
        let space = if self.thread_kind == "group" {
            self.thread_title.as_str()
        } else {
            DIRECT_THREAD_USER_LABEL
        };
        format!("{space} → {}", self.member_name)
    }
}

pub async fn bindings_for_workspace(
    pool: &SqlitePool,
    workspace_id: Uuid,
) -> Result<HashMap<Uuid, WorkspaceSessionBinding>, sqlx::Error> {
    let rows = sqlx::query_as::<_, (String, String, String, String, String, String)>(
        r#"SELECT tm.conversation_id, tm.member_id, m.name, tm.thread_id, t.kind, t.title
           FROM collaboration_thread_members tm
           JOIN collaboration_members m ON m.id = tm.member_id
           JOIN collaboration_threads t ON t.id = tm.thread_id
           JOIN sessions s ON replace(tm.conversation_id, '-', '') = lower(hex(s.id))
           WHERE s.workspace_id = ?
             AND tm.status = 'active'"#,
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?;
    let mut group_members: HashMap<String, Vec<ThreadMemberRef>> = rows
        .iter()
        .filter(|row| row.4 == "group")
        .map(|row| (row.3.clone(), Vec::new()))
        .collect();
    if !group_members.is_empty() {
        let placeholders = vec!["?"; group_members.len()].join(", ");
        let sql = format!(
            "SELECT tm.thread_id, tm.member_id, m.name, tm.conversation_id
             FROM collaboration_thread_members tm
             JOIN collaboration_members m ON m.id = tm.member_id
             WHERE tm.status = 'active' AND tm.thread_id IN ({placeholders})
             ORDER BY tm.joined_at, tm.rowid"
        );
        let mut query = sqlx::query_as::<_, (String, String, String, String)>(&sql);
        for thread_id in group_members.keys() {
            query = query.bind(thread_id);
        }
        for (thread_id, member_id, name, conversation_id) in query.fetch_all(pool).await? {
            if let Some(members) = group_members.get_mut(&thread_id) {
                members.push(ThreadMemberRef {
                    member_id,
                    name,
                    conversation_id,
                });
            }
        }
    }
    let mut map = HashMap::new();
    for (conversation_id, member_id, member_name, thread_id, thread_kind, thread_title) in rows {
        let Ok(conversation_id) = Uuid::parse_str(&conversation_id) else {
            continue;
        };
        let thread_members = group_members.get(&thread_id).cloned().unwrap_or_default();
        map.insert(
            conversation_id,
            WorkspaceSessionBinding {
                conversation_id,
                member_id,
                member_name,
                thread_id,
                thread_kind,
                thread_title,
                thread_members,
            },
        );
    }
    Ok(map)
}

/// Idempotent backfill from the legacy "member == conversation" layout.
///
/// * every agent seat's conversation becomes a member (role_id inherited
///   from `conversation_personas`);
/// * every space becomes a group thread with the same id (messages stay);
/// * seats in the undecided space become direct threads;
/// * a conversation seated in several spaces keeps its conversation for the
///   earliest-joined seat (lowest seat rowid) and gets a fresh conversation in
///   every other space; that seat is repointed at the fresh conversation.
pub struct MemberIdentityMigration;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MemberIdentityReport {
    pub seats_bound: u32,
    pub conversations_created: u32,
}

impl MemberIdentityMigration {
    pub async fn run(pool: &SqlitePool) -> Result<MemberIdentityReport, IdentityError> {
        // One transaction for the whole backfill: a crash leaves either the
        // previous layout or the complete one, never half-bound seats.
        let mut tx = pool.begin().await?;
        let seats = sqlx::query_as::<_, (i64, String, String, String)>(
            "SELECT rowid, space_id, conversation_id, nickname
             FROM collaboration_space_members
             WHERE kind = 'agent' AND conversation_id IS NOT NULL
             ORDER BY rowid",
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut report = MemberIdentityReport::default();
        for (rowid, space_id, raw_conversation, nickname) in seats {
            let Ok(conversation_id) = Uuid::parse_str(&raw_conversation) else {
                continue;
            };
            let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM sessions WHERE id = ?")
                .bind(conversation_id)
                .fetch_optional(&mut *tx)
                .await?;
            if exists.is_none() {
                continue;
            }
            if parse_unassigned_workspace(&space_id).is_none() {
                let space: Option<i64> =
                    sqlx::query_scalar("SELECT 1 FROM collaboration_spaces WHERE id = ?")
                        .bind(&space_id)
                        .fetch_optional(&mut *tx)
                        .await?;
                if space.is_none() {
                    continue;
                }
            }
            let (_, _, resolved) =
                bind_seat_in(&mut tx, &space_id, conversation_id, Some(&nickname)).await?;
            let resolved = resolved.conversation_id;
            if resolved != conversation_id {
                sqlx::query(
                    "UPDATE collaboration_space_members SET conversation_id = ? WHERE rowid = ?",
                )
                .bind(resolved.to_string())
                .bind(rowid)
                .execute(&mut *tx)
                .await?;
                report.conversations_created += 1;
            }
            report.seats_bound += 1;
        }
        tx.commit().await?;
        Ok(report)
    }
}

#[cfg(test)]
#[path = "collaboration_identity_tests.rs"]
mod tests;
