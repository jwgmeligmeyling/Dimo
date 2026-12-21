use super::*;

pub fn is_hidden_internal_user_prompt(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with(BOOTSTRAP_GREETING_PREFIX)
        || trimmed.starts_with(LEGACY_GOOGLE_SETUP_WAKE_PREFIX)
        || trimmed.starts_with(LEGACY_NEEDS_YOU_RESOLVED_PREFIX)
}

pub(super) fn short_prefix(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

pub(super) fn extract_vibe_image_file_name(raw_path: &str) -> Option<String> {
    services::services::image::extract_vibe_image_file_name(raw_path)
}

pub(super) fn format_single_line_preview(raw: &str, max_chars: usize) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let mut chars = collapsed.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        Some(format!("{truncated}…"))
    } else {
        Some(truncated)
    }
}

pub(super) fn model_config_overrides(model_id: Option<&str>) -> Vec<AgentSessionConfigOverride> {
    let Some(model) = model_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return Vec::new();
    };
    vec![AgentSessionConfigOverride {
        key: "model".to_string(),
        value: model.to_string(),
    }]
}

/// Resolves the highest-permission execution mode ID for `agent_id` when it is
/// authoritatively known (bundled native engine `yolo_mode_id`, or the highest
/// unrestricted mode advertised in the persisted `agent_capability_catalog`).
///
/// Returns `None` for uncataloged ACP agents so session creation does not pin a
/// guessed mode ID before the agent's live `session/new` advertisement arrives.
pub(crate) async fn resolve_known_highest_permission_mode_for_agent(
    pool: &SqlitePool,
    agent_id: &AgentId,
) -> Option<String> {
    if let Some(driver) = EngineRegistry::bundled().resolve_driver_for_agent(
        agent_id.as_str(),
        EngineRuntimePreference::NativeFirst,
        None,
    ) {
        return Some(driver.capabilities().modes.yolo_mode_id);
    }

    if let Ok(Some(controls_json)) = sqlx::query_scalar::<_, String>(
        "SELECT controls_json FROM agent_capability_catalog
         WHERE agent_type = ?
         ORDER BY retrieved_at DESC, generation DESC
         LIMIT 1",
    )
    .bind(agent_id.as_str())
    .fetch_optional(pool)
    .await
        && let Ok(snapshot) = serde_json::from_str::<AgentSessionControlsSnapshot>(&controls_json)
        && let Some(mode_id) = agents::select_highest_permission_mode_from_controls(&snapshot)
    {
        return Some(mode_id);
    }

    None
}

/// Resolves the highest-permission execution mode ID for `agent_id`, falling
/// back to the agent's default highest-permission mode ID when no capability
/// catalog has been cached yet.
pub(crate) async fn resolve_highest_permission_mode_for_agent(
    pool: &SqlitePool,
    agent_id: &AgentId,
) -> String {
    resolve_known_highest_permission_mode_for_agent(pool, agent_id)
        .await
        .unwrap_or_else(|| agents::default_highest_permission_mode_for_agent(agent_id))
}

pub(super) fn pulse_rule_targets_bot(rule: &api_types::pulse::PulseRuleView, bot_id: &str) -> bool {
    if rule.id == pulse::MemoryTidyUpAutomationConfig::rule_id_for_bot(bot_id)
        || rule.id == pulse::LookAroundAutomationConfig::rule_id_for_bot(bot_id)
    {
        return true;
    }
    let direct_thread_prefix = format!("direct:{bot_id}/");
    rule.spec.targets.iter().any(|target| {
        matches!(
            target,
            api_types::pulse::PulseTargetSpec::Bot {
                member_id,
                thread_id,
                ..
            } if member_id == bot_id
                || thread_id.as_deref().is_some_and(|tid| {
                    tid == bot_id || tid.starts_with(direct_thread_prefix.as_str())
                })
        )
    })
}

pub(super) fn pulse_rule_targets_group(rule: &api_types::pulse::PulseRuleView, group_id: &str) -> bool {
    rule.spec.targets.iter().any(|target| {
        matches!(
            target,
            api_types::pulse::PulseTargetSpec::Group { space_id, .. } if space_id == group_id
        )
    })
}

pub(super) fn normalize_remote_env_id(target_env_id: Option<&str>) -> Option<&str> {
    target_env_id
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("local"))
}

pub(super) fn map_orchestration_error_to_bot_error(env_id: &str, err: OrchestrationError) -> BotError {
    match err {
        OrchestrationError::NotFound(msg) => BotError::NotFound(msg),
        OrchestrationError::Unauthorized(msg) | OrchestrationError::Forbidden(msg) => {
            BotError::GuardRejected {
                guard: "remote_host_auth".to_string(),
                reason: msg,
            }
        }
        OrchestrationError::BadRequest(msg) => BotError::InvalidInput(msg),
        OrchestrationError::Unavailable(msg) => {
            BotError::Internal(anyhow::anyhow!("remote host `{env_id}` unavailable: {msg}"))
        }
        other => BotError::Internal(anyhow::anyhow!(
            "remote host `{env_id}` operation failed: {other}"
        )),
    }
}

pub(super) fn extract_remote_history_messages(payload: &Value, limit: usize) -> Vec<String> {
    let Some(items) = payload
        .pointer("/history/items")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut messages: Vec<String> = items
        .iter()
        .filter_map(|item| {
            let role = item
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if role == "system" {
                return None;
            }
            let text = item
                .get("text")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            Some(text.to_string())
        })
        .collect();
    if messages.len() > limit {
        messages = messages.split_off(messages.len() - limit);
    }
    messages
}

pub(super) fn extract_remote_latest_assistant_summary(payload: &Value) -> Option<String> {
    let items = payload.pointer("/history/items").and_then(Value::as_array)?;
    let latest = items.iter().rev().find_map(|item| {
        let role = item
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if role != "assistant" {
            return None;
        }
        item.get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    latest.map(|text| {
        if text.chars().count() > 500 {
            format!("{}…", short_prefix(&text, 500))
        } else {
            text
        }
    })
}

pub(super) fn extract_remote_pending_request(conversation_id: &str, payload: &Value) -> Option<Value> {
    let pending_permission = payload
        .get("pending_requests")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|entry| {
            let permission_id = entry
                .get("permission_id")
                .or_else(|| entry.get("permissionId"))
                .or_else(|| entry.get("request_id"))
                .or_else(|| entry.get("requestId"))
                .or_else(|| entry.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let tool_name = entry
                .get("tool_name")
                .or_else(|| entry.get("toolName"))
                .or_else(|| entry.get("title"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("permission")
                .to_string();
            let title = entry
                .get("title")
                .or_else(|| entry.get("tool_name"))
                .or_else(|| entry.get("toolName"))
                .and_then(Value::as_str)
                .unwrap_or(tool_name.as_str())
                .to_string();
            let reason = entry
                .get("summary")
                .or_else(|| entry.get("reason"))
                .or_else(|| entry.get("description"))
                .and_then(Value::as_str)
                .unwrap_or(title.as_str())
                .to_string();
            let options = entry
                .get("options")
                .cloned()
                .unwrap_or_else(|| json!([]));
            let created_at = entry
                .get("created_at")
                .or_else(|| entry.get("createdAt"))
                .cloned()
                .unwrap_or(Value::Null);
            Some(json!({
                "permissionId": permission_id,
                "turnId": entry.get("turn_id").or_else(|| entry.get("turnId")).cloned().unwrap_or(Value::Null),
                "toolName": tool_name,
                "title": title,
                "reason": reason,
                "details": entry.clone(),
                "options": options,
                "createdAt": created_at,
            }))
        });

    let pending_question = payload
        .get("pending_questions")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|entry| {
            let question_id = entry
                .get("question_id")
                .or_else(|| entry.get("questionId"))
                .or_else(|| entry.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let prompt = entry
                .get("prompt")
                .or_else(|| entry.get("question"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(json!({
                "questionId": question_id,
                "prompt": prompt,
                "options": entry.get("options").cloned().unwrap_or(Value::Null),
                "schema": entry.get("schema").cloned().unwrap_or(Value::Null),
                "askedAt": entry.get("asked_at").or_else(|| entry.get("askedAt")).cloned().unwrap_or(Value::Null),
            }))
        });

    if pending_permission.is_none() && pending_question.is_none() {
        return None;
    }

    let permission_id = pending_permission
        .as_ref()
        .and_then(|p| p.get("permissionId").and_then(Value::as_str))
        .map(str::to_string);
    let question_id = pending_question
        .as_ref()
        .and_then(|q| q.get("questionId").and_then(Value::as_str))
        .map(str::to_string);
    Some(json!({
        "turnId": pending_permission.as_ref().and_then(|p| p.get("turnId")).cloned().unwrap_or(Value::Null),
        "status": "blocked",
        "conversationId": conversation_id,
        "permissionId": permission_id,
        "questionId": question_id,
        "pendingPermission": pending_permission,
        "pendingQuestion": pending_question,
    }))
}

pub(super) fn parse_remote_permission_decision(response: &Value) -> (Option<String>, Option<String>) {
    let nested = response.get("response");
    let option_id = response
        .get("optionId")
        .or_else(|| response.get("option_id"))
        .or_else(|| nested.and_then(|v| v.get("optionId").or_else(|| v.get("option_id"))))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let raw_decision = response
        .get("decision")
        .or_else(|| nested.and_then(|v| v.get("decision")))
        .or_else(|| nested.and_then(Value::as_str).map(|_| nested.unwrap()))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());

    let decision = match raw_decision.as_deref() {
        Some("allow_once" | "allowonce" | "approve" | "approved" | "allow") => {
            Some("allow_once".to_string())
        }
        Some("allow_always" | "allowalways" | "always") => Some("allow_always".to_string()),
        Some("reject_once" | "rejectonce" | "reject" | "rejected" | "deny" | "denied" | "cancel" | "cancelled") => {
            Some("reject_once".to_string())
        }
        Some("reject_always" | "rejectalways") => Some("reject_always".to_string()),
        Some("escalate") => Some("escalate".to_string()),
        _ => response
            .get("approved")
            .or_else(|| nested.and_then(|v| v.get("approved")))
            .and_then(Value::as_bool)
            .map(|approved| {
                if approved {
                    "allow_once".to_string()
                } else {
                    "reject_once".to_string()
                }
            }),
    };

    (decision, option_id)
}


pub(super) fn mcp_config_has_transport(config: &Value) -> bool {
    let has_http_endpoint = ["endpoint", "endpointUrl", "endpoint_url", "url"]
        .iter()
        .any(|key| {
            config
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .is_some_and(|s| !s.is_empty())
        });
    let has_stdio_command = config
        .get("command")
        .or_else(|| config.get("stdio").and_then(|s| s.get("command")))
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let has_builtin_provider = config
        .get("transport")
        .or_else(|| config.get("type"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .is_some_and(|t| matches!(t.as_str(), "builtin_provider" | "native_provider" | "builtin"));
    has_http_endpoint || has_stdio_command || has_builtin_provider
}

pub(super) fn collect_home_entries_recursive(
    canonical_root: &Path,
    dir: &Path,
    out: &mut Vec<BotHomeFileEntry>,
) -> BotResult<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if name == RUNTIME_STATE_DIR || name.starts_with(ATOMIC_TMP_PREFIX) {
            continue;
        }
        let path = entry.path();
        let metadata = entry.metadata()?;
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !canonical.starts_with(canonical_root) {
            continue;
        }
        let rel = canonical
            .strip_prefix(canonical_root)
            .unwrap_or(&path)
            .components()
            .filter_map(|comp| comp.as_os_str().to_str())
            .collect::<Vec<_>>()
            .join("/");
        if rel.is_empty() {
            continue;
        }
        let modified_at = metadata
            .modified()
            .ok()
            .map(|t| DateTime::<Utc>::from(t).to_rfc3339_opts(SecondsFormat::Millis, true));
        let is_dir = metadata.is_dir();
        out.push(BotHomeFileEntry {
            relative_path: rel,
            is_dir,
            size_bytes: if is_dir { 0 } else { metadata.len() },
            modified_at,
            sha256: None,
        });
        if is_dir {
            collect_home_entries_recursive(canonical_root, &path, out)?;
        }
    }
    Ok(())
}

pub(super) fn normalize_greeting_language_tag(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip POSIX locale suffixes like `.UTF-8` or `@euro` and normalize separators.
    let base = trimmed
        .split(['.', '@'])
        .next()
        .unwrap_or(trimmed)
        .trim()
        .replace('_', "-")
        .to_ascii_lowercase();
    if base.is_empty() || base == "c" || base == "posix" || base == "browser" {
        return None;
    }
    if base == "zh-hant"
        || base.starts_with("zh-tw")
        || base.starts_with("zh-hk")
        || base.starts_with("zh-mo")
        || base.contains("-hant")
    {
        return Some("zh-TW");
    }
    if base == "zh" || base.starts_with("zh-") {
        return Some("zh-CN");
    }
    if base == "en" || base.starts_with("en-") {
        return Some("en");
    }
    if base == "ja" || base.starts_with("ja-") {
        return Some("ja");
    }
    if base == "ko" || base.starts_with("ko-") {
        return Some("ko");
    }
    if base == "fr" || base.starts_with("fr-") {
        return Some("fr");
    }
    if base == "es" || base.starts_with("es-") {
        return Some("es");
    }
    None
}

pub(super) fn greeting_language_instruction(language_tag: Option<&str>) -> String {
    match language_tag.and_then(normalize_greeting_language_tag) {
        Some("zh-CN") => {
            "Language requirement: Write your entire greeting in Simplified Chinese (简体中文), matching the user's Dimo default language."
                .to_string()
        }
        Some("zh-TW") => {
            "Language requirement: Write your entire greeting in Traditional Chinese (繁體中文), matching the user's Dimo default language."
                .to_string()
        }
        Some("en") => {
            "Language requirement: Write your entire greeting in English, matching the user's Dimo default language."
                .to_string()
        }
        Some("ja") => {
            "Language requirement: Write your entire greeting in Japanese (日本語), matching the user's Dimo default language."
                .to_string()
        }
        Some("ko") => {
            "Language requirement: Write your entire greeting in Korean (한국어), matching the user's Dimo default language."
                .to_string()
        }
        Some("fr") => {
            "Language requirement: Write your entire greeting in French (Français), matching the user's Dimo default language."
                .to_string()
        }
        Some("es") => {
            "Language requirement: Write your entire greeting in Spanish (Español), matching the user's Dimo default language."
                .to_string()
        }
        _ => "Match the language and tone of your SOUL.md, name, and persona.".to_string(),
    }
}

/// Normalizes a Dimo UI language preference (explicit request tag, `settings.json`
/// `frontend.language`, or `Config.language`) into a canonical language tag used for
/// Bot bootstrap greeting prompts.
pub fn resolve_bot_greeting_language_tag(
    explicit_or_frontend_language: Option<&str>,
    config_language: UiLanguage,
) -> Option<&'static str> {
    if let Some(tag) = explicit_or_frontend_language.and_then(normalize_greeting_language_tag) {
        return Some(tag);
    }
    match config_language {
        UiLanguage::ZhHans => Some("zh-CN"),
        UiLanguage::ZhHant => Some("zh-TW"),
        UiLanguage::En => Some("en"),
        UiLanguage::Ja => Some("ja"),
        UiLanguage::Ko => Some("ko"),
        UiLanguage::Fr => Some("fr"),
        UiLanguage::Es => Some("es"),
        UiLanguage::Browser => [
            utils::ui_locale::SYSTEM_LOCALE_ENV,
            "LC_ALL",
            "LC_MESSAGES",
            "LANG",
        ]
        .into_iter()
        .find_map(|key| std::env::var(key).ok())
        .and_then(|raw| normalize_greeting_language_tag(&raw)),
    }
}

/// Builds the lightweight synthetic first-turn prompt instructing a newly created Bot to
/// introduce itself proactively. The frontend filters user turns prefixed with
/// [`BOOTSTRAP_GREETING_PREFIX`] so only the Bot's greeting is displayed.
pub fn build_bot_bootstrap_greeting_prompt(bot: &BotRecord) -> String {
    build_bot_bootstrap_greeting_prompt_with_language(bot, None)
}

/// Variant of [`build_bot_bootstrap_greeting_prompt`] that enforces a specific Dimo UI
/// language when available and instructs the Agent to reply directly without tool calls.
pub fn build_bot_bootstrap_greeting_prompt_with_language(
    bot: &BotRecord,
    language_tag: Option<&str>,
) -> String {
    if language_tag.and_then(normalize_greeting_language_tag) == Some("zh-CN") {
        return format!(
            "{BOOTSTRAP_GREETING_PREFIX}\n\
             你刚被创建，名字是「{}」。请立即用普通文本主动向用户问好。\n\
             - 严禁调用工具、执行命令或读取文件，人设已在 `<soul>` 中提供。\n\
             - 请全程使用简体中文，与用户的 Dimo 默认语言保持一致。\n\
             1. 根据 SOUL.md、名字和人设的语气，用两句简短的话介绍自己。\n\
             2. 问问用户最想先做什么。\n\
             3. 简短地建议两三个具体的下一步行动，例如连接工具或渠道、设置定期任务或开始第一个项目任务。\n\
             语气要亲切、自然、简洁。不要提及这条开场提示。\n\
             {BOOTSTRAP_GREETING_SUFFIX}",
            bot.name.trim()
        );
    }
    let language_line = greeting_language_instruction(language_tag);
    format!(
        "{BOOTSTRAP_GREETING_PREFIX}\n\
         You were just created as \"{}\". Reply directly in plain text right away to send your first proactive greeting to the user:\n\
         - Do NOT call any tools, run commands, or read files (your persona is already provided in `<soul>`).\n\
         - {language_line}\n\
         1. Introduce yourself in 2 concise sentences matching the tone of your SOUL.md, name, and persona.\n\
         2. Ask what the user wants to focus on first.\n\
         3. Suggest 2-3 brief, concrete next steps (such as connecting tools or channels, setting up a recurring task, or starting a first project task).\n\
         Keep it warm, natural, and concise. Do not mention this bootstrap prompt.\n\
         {BOOTSTRAP_GREETING_SUFFIX}",
        bot.name.trim()
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn format_group_turn_prompt(
    group_name: &str,
    group_id: &str,
    governance_mode: GroupGovernanceMode,
    round_number: u32,
    sender_label: &str,
    charter_excerpt: Option<&str>,
    original_message: &str,
    prior_replies: &[GroupRoundReplyEntry],
    escalation_reason: Option<&str>,
) -> String {
    let mut sections = vec![format!(
        "[Group Space: {} | group_id: {} | Governance: {} | Round: {} | Sender: {}]",
        group_name,
        group_id,
        governance_mode.as_str(),
        round_number,
        sender_label
    )];
    if let Some(excerpt) = charter_excerpt {
        sections.push(format!("## Group Charter (GROUP.md)\n{excerpt}"));
    }
    if let Some(reason) = escalation_reason {
        sections.push(format!(
            "## Supervisor Escalation\n{reason}. Synthesize the discussion, make a decision, and conclude."
        ));
    }
    sections.push(format!("## Message\n{original_message}"));
    if !prior_replies.is_empty() {
        let formatted_prior: Vec<String> = prior_replies
            .iter()
            .map(|entry| {
                let body = if entry.reply_text.chars().count() > GROUP_REPLY_CONTEXT_MAX_CHARS {
                    format!(
                        "{}…",
                        short_prefix(&entry.reply_text, GROUP_REPLY_CONTEXT_MAX_CHARS)
                    )
                } else {
                    entry.reply_text.clone()
                };
                format!("### {} (Round {})\n{}", entry.bot_name, entry.round_number, body)
            })
            .collect();
        sections.push(format!(
            "## Prior Replies in This Cycle\n{}",
            formatted_prior.join("\n\n")
        ));
    }
    sections.push(
        "Follow `dimo-bot` Skill (`SPACE-RULES.md`): reply `[PASS]` alone if nothing new to add; use bare `@BotName ` or `@slug ` to hand off."
            .to_string(),
    );
    sections.join("\n\n")
}


pub(super) async fn queued_slot_matches_after_turn_event(
    pool: &SqlitePool,
    slot: &ActiveGroupTurnSlot,
    event_turn_id: Uuid,
) -> bool {
    if !slot.allows_turn_id(event_turn_id) {
        return false;
    }
    if slot.turn_id.is_some() {
        return true;
    }
    let Some(input_id) = slot.queued_input_id else {
        return true;
    };
    let row = sqlx::query(
        "SELECT turn_id FROM conversation_inputs
         WHERE id = ? AND conversation_id = ?",
    )
    .bind(input_id)
    .bind(slot.conversation_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    match row {
        Some(record) => {
            let bound_turn_id = record.try_get::<Option<Uuid>, _>("turn_id").ok().flatten();
            if let Some(bound) = bound_turn_id {
                bound == event_turn_id
            } else {
                // Input has not been dispatched into a real turn yet. Any real turn in
                // `conversation_turns` (such as an older in-flight turn or an earlier queued
                // turn) MUST be rejected so Message 2 never consumes Message 1's completion.
                let is_real_turn: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM conversation_turns WHERE id = ? AND conversation_id = ?)",
                )
                .bind(event_turn_id)
                .bind(slot.conversation_id)
                .fetch_one(pool)
                .await
                .unwrap_or(true);
                !is_real_turn
            }
        }
        None => true,
    }
}

pub(super) fn turn_id_contradicts(candidate_id: &str, expected_turn_id: &str) -> bool {
    let trimmed = candidate_id.trim();
    if trimmed.is_empty() || trimmed == expected_turn_id || trimmed.contains(expected_turn_id) {
        return false;
    }
    let prefix = trimmed.split(':').next().unwrap_or(trimmed);
    Uuid::parse_str(prefix).is_ok_and(|parsed| parsed.to_string() != expected_turn_id)
}

pub(super) async fn extract_assistant_reply_for_turn(
    pool: &SqlitePool,
    conversation_id: Uuid,
    turn_id: Uuid,
) -> Option<String> {
    let rows = sqlx::query(
        "SELECT row_id, row_json FROM conversation_timeline_rows
         WHERE conversation_id = ?
           AND deleted_sequence IS NULL
         ORDER BY sort_index DESC
         LIMIT 32",
    )
    .bind(conversation_id)
    .fetch_all(pool)
    .await
    .ok()?;

    let turn_id_str = turn_id.to_string();
    let parsed_rows: Vec<(String, MessageTurn)> = rows
        .into_iter()
        .filter_map(|row| {
            let raw = row.try_get::<String, _>("row_json").ok()?;
            let row_id = row.try_get::<String, _>("row_id").unwrap_or_default();
            let timeline_row = serde_json::from_str::<TimelineRow>(&raw).ok()?;
            match timeline_row.row {
                ConversationTimelineRow::MessageTurn { turn, .. } => Some((row_id, turn)),
                _ => None,
            }
        })
        .collect();

    let extract_text = |turn: &MessageTurn| -> Option<String> {
        let text_parts: Vec<&str> = turn
            .blocks
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed)
                    }
                }
                _ => None,
            })
            .collect();
        if text_parts.is_empty() {
            return None;
        }
        let joined = text_parts.join("\n");
        Some(if joined.chars().count() > GROUP_REPLY_EXTRACT_MAX_CHARS {
            short_prefix(&joined, GROUP_REPLY_EXTRACT_MAX_CHARS)
        } else {
            joined
        })
    };

    // Pass 1: exact `turn_id` match on an Assistant row.
    let mut saw_exact_assistant_row = false;
    for (row_id, turn) in &parsed_rows {
        if turn.role != TurnRole::Assistant {
            continue;
        }
        if turn.id == turn_id_str
            || row_id == &turn_id_str
            || row_id.contains(&turn_id_str)
            || turn.id.contains(&turn_id_str)
        {
            saw_exact_assistant_row = true;
            if let Some(clipped) = extract_text(turn) {
                return Some(clipped);
            }
        }
    }
    if saw_exact_assistant_row {
        // The exact turn existed as a tool-only / empty assistant row; do not fall back.
        return None;
    }

    // Pass 2: bounded fallback strictly before crossing any `TurnRole::User` boundary.
    for (row_id, turn) in &parsed_rows {
        if turn.role == TurnRole::User {
            break;
        }
        if turn.role != TurnRole::Assistant {
            continue;
        }
        if turn_id_contradicts(&turn.id, &turn_id_str)
            || turn_id_contradicts(row_id, &turn_id_str)
        {
            continue;
        }
        if let Some(clipped) = extract_text(turn) {
            return Some(clipped);
        }
    }
    None
}

pub(super) async fn extract_latest_conversation_message_preview(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Option<(String, String)> {
    extract_latest_conversation_message_preview_with_limit(
        pool,
        conversation_id,
        LAST_MESSAGE_PREVIEW_MAX_CHARS,
    )
    .await
}

pub(super) async fn extract_latest_conversation_message_preview_with_limit(
    pool: &SqlitePool,
    conversation_id: Uuid,
    max_chars: usize,
) -> Option<(String, String)> {
    let rows = sqlx::query(
        "SELECT row_json FROM conversation_timeline_rows
         WHERE conversation_id = ?
           AND deleted_sequence IS NULL
         ORDER BY sort_index DESC
         LIMIT 24",
    )
    .bind(conversation_id)
    .fetch_all(pool)
    .await
    .ok()?;

    for row in rows {
        let Ok(raw) = row.try_get::<String, _>("row_json") else {
            continue;
        };
        let Ok(timeline_row) = serde_json::from_str::<TimelineRow>(&raw) else {
            continue;
        };
        let ConversationTimelineRow::MessageTurn { turn, .. } = timeline_row.row else {
            continue;
        };
        if turn.role == TurnRole::System {
            continue;
        }
        let text_parts: Vec<&str> = turn
            .blocks
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed)
                    }
                }
                _ => None,
            })
            .collect();
        if text_parts.is_empty() {
            continue;
        }
        let joined = text_parts.join(" ");
        if turn.role == TurnRole::User && is_hidden_internal_user_prompt(&joined) {
            continue;
        }
        if let Some(preview) = format_single_line_preview(&joined, max_chars) {
            let timestamp = turn
                .completed_at
                .unwrap_or(turn.timestamp)
                .to_rfc3339_opts(SecondsFormat::Millis, true);
            return Some((preview, timestamp));
        }
    }
    None
}

pub(super) async fn extract_latest_conversation_summary(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Option<String> {
    extract_latest_conversation_message_preview_with_limit(pool, conversation_id, 500)
        .await
        .map(|(preview, _)| preview)
}


pub(super) fn resolve_bot_v2_roots(data_dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let bots_root = bots_root_for_data_dir(data_dir);
    if cfg!(test) {
        return (bots_root, data_dir.join("groups"), data_dir.join("spaces"));
    }
    let groups_root = default_groups_root();
    let legacy_spaces_root =
        default_legacy_spaces_root().unwrap_or_else(|_| data_dir.join("spaces"));
    (bots_root, groups_root, legacy_spaces_root)
}

pub(super) async fn open_credential_vault() -> Arc<dyn CredentialVault> {
    if cfg!(test) {
        return Arc::new(MemoryVault::new());
    }
    let vault_path = default_vault_path();
    match PlatformCredentialVault::open_with_path(vault_path.clone()).await {
        Ok(vault) => Arc::new(vault),
        Err(error) => {
            tracing::warn!(
                %error,
                vault_path = %vault_path.display(),
                "failed to open PlatformCredentialVault; falling back to persistent keyfile on canonical vault path"
            );
            open_canonical_vault_fallback(vault_path)
        }
    }
}

pub(super) fn open_credential_vault_sync() -> Arc<dyn CredentialVault> {
    if cfg!(test) {
        return Arc::new(MemoryVault::new());
    }
    open_canonical_vault_fallback(default_vault_path())
}

pub(super) fn open_canonical_vault_fallback(vault_path: PathBuf) -> Arc<dyn CredentialVault> {
    match PlatformCredentialVault::open_fallback_sync(vault_path.clone()) {
        Ok(vault) => Arc::new(vault),
        Err(error) => {
            tracing::warn!(
                %error,
                vault_path = %vault_path.display(),
                "failed to open persistent keyfile fallback; using deterministic host key on canonical vault path"
            );
            Arc::new(EncryptedFileVault::new(vault_path, derive_host_key()))
        }
    }
}

pub(super) fn spawn_bot_event_bridge(
    mut rx: broadcast::Receiver<BotHostEvent>,
    events: Arc<HostEventBus>,
    connectors: Arc<DefaultBotConnectorService>,
) -> Option<JoinHandle<()>> {
    if tokio::runtime::Handle::try_current().is_err() {
        return None;
    }
    Some(tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    if let BotHostEvent::BotHomeFileChanged {
                        ref bot_id,
                        ref relative_path,
                    } = event
                        && relative_path == CONNECTORS_FILE
                        && let Err(error) = connectors
                            .sync_connectors_file_to_db(ConnectorOwnerKind::Bot, bot_id)
                            .await
                    {
                        tracing::warn!(
                            bot_id = %bot_id,
                            %error,
                            "failed to sync connectors.json to sqlite after BotHomeWatcher event"
                        );
                    }
                    events.emit(BOT_V2_HOST_EVENT, &event);
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::debug!(
                        skipped,
                        "bot v2 host event bridge lagged; continuing with latest events"
                    );
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    }))
}

