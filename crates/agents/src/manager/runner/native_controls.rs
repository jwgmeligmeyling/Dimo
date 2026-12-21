//! Native engine capabilities, MCP server serialization, and session controls
//! (`modes`, `model`, `effort`, `available_commands`, `Yolo` mode) for
//! `AgentConnectionRunner::run_native`.

use serde_json::{Map, Value, json};

use super::*;
use crate::{
    conversation::{AgentPromptCapabilities, DeliveryChannel},
    engine::{
        EngineCommandSpec, EngineEffortSpec, EngineHandle, EngineModeSpec, EngineModelInfo,
        NativeEngineDriver,
    },
};

fn build_select_choice(
    id: impl Into<String>,
    label: impl Into<String>,
    description: Option<String>,
) -> SessionConfigSelectOption {
    let mut opt = SessionConfigSelectOption::new(id.into(), label.into());
    if let Some(desc) = description.filter(|d| !d.trim().is_empty()) {
        opt = opt.description(desc);
    }
    opt
}

fn build_mode_state(
    spec: &EngineModeSpec,
    yolo: bool,
    configured_default: Option<&str>,
) -> SessionModeState {
    let modes = spec
        .modes
        .iter()
        .map(|choice| {
            let mut mode =
                acp::schema::v1::SessionMode::new(choice.id.clone(), choice.label.clone());
            if let Some(desc) = choice
                .description
                .as_deref()
                .filter(|d| !d.trim().is_empty())
            {
                mode = mode.description(desc.to_string());
            }
            mode
        })
        .collect();
    let initial = configured_default
        .filter(|id| spec.modes.iter().any(|choice| choice.id == *id))
        .map(str::to_string)
        .unwrap_or_else(|| {
            if yolo {
                spec.yolo_mode_id.clone()
            } else {
                spec.default_mode_id.clone()
            }
        });
    SessionModeState::new(initial, modes)
}

fn build_effort_option(spec: &EngineEffortSpec) -> AcpSessionConfigOption {
    let choices = spec
        .choices
        .iter()
        .map(|choice| {
            build_select_choice(
                choice.id.clone(),
                choice.label.clone(),
                choice.description.clone(),
            )
        })
        .collect();
    AcpSessionConfigOption::select(
        "effort",
        workspace_utils::ui_text!("Reasoning effort", "推理强度"),
        spec.default_value.clone(),
        SessionConfigSelectOptions::Ungrouped(choices),
    )
    .category(SessionConfigOptionCategory::ThoughtLevel)
}

fn build_model_option(
    models: &[EngineModelInfo],
    preferred_default: Option<&str>,
) -> Option<AcpSessionConfigOption> {
    let mut choices: Vec<SessionConfigSelectOption> = models
        .iter()
        .filter(|m| !m.id.trim().is_empty())
        .map(|m| build_select_choice(m.id.clone(), m.label.clone(), m.description.clone()))
        .collect();

    if let Some(pref) = preferred_default.map(str::trim).filter(|s| !s.is_empty())
        && !choices.iter().any(|c| c.value.0.as_ref() == pref)
    {
        choices.insert(0, build_select_choice(pref, pref, None));
    }

    if choices.is_empty() {
        return None;
    }

    let current = preferred_default
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| models.iter().find(|m| m.is_default).map(|m| m.id.clone()))
        .unwrap_or_else(|| choices[0].value.0.to_string());

    Some(
        AcpSessionConfigOption::select(
            "model",
            "Model",
            current,
            SessionConfigSelectOptions::Ungrouped(choices),
        )
        .category(SessionConfigOptionCategory::Model),
    )
}

fn build_available_commands(specs: &[EngineCommandSpec]) -> Vec<AgentAvailableCommand> {
    specs
        .iter()
        .map(|cmd| AgentAvailableCommand {
            name: cmd.name.clone(),
            description: (!cmd.description.trim().is_empty()).then(|| cmd.description.clone()),
            input_schema: None,
        })
        .collect()
}

fn update_select_option_value(
    options: &mut [AcpSessionConfigOption],
    key: &str,
    new_value: &str,
    allow_custom_insert: bool,
) -> bool {
    let Some(opt) = options.iter_mut().find(|o| o.id.0.as_ref() == key) else {
        return false;
    };
    let SessionConfigKind::Select(select) = &mut opt.kind else {
        return false;
    };
    if let SessionConfigSelectOptions::Ungrouped(choices) = &mut select.options {
        let exists = choices.iter().any(|c| c.value.0.as_ref() == new_value);
        if !exists {
            if !allow_custom_insert {
                return false;
            }
            choices.push(build_select_choice(new_value, new_value, None));
        }
    }
    select.current_value = SessionConfigValueId::new(new_value.to_string());
    true
}

fn current_select_option_value(options: &[AcpSessionConfigOption], key: &str) -> Option<String> {
    let opt = options.iter().find(|o| o.id.0.as_ref() == key)?;
    let SessionConfigKind::Select(select) = &opt.kind else {
        return None;
    };
    let val = select.current_value.0.trim();
    (!val.is_empty()).then(|| val.to_string())
}

impl AgentConnectionRunner {
    fn merged_native_env(&self) -> HashMap<String, String> {
        let mut merged_env: HashMap<String, String> = self
            .snapshot
            .launch_lock
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (k, v) in &self.snapshot.env {
            merged_env.insert(k.clone(), v.clone());
        }
        merged_env
    }

    pub(in crate::manager) async fn populate_native_capabilities(
        &self,
        driver: &dyn NativeEngineDriver,
    ) {
        let yolo = *self.auto_approve_mode.lock().await == AgentAutoApproveMode::Yolo;
        let engine_caps = driver.capabilities();
        let modes_state = build_mode_state(&engine_caps.modes, yolo, None);
        let extra_opts = engine_caps
            .effort
            .as_ref()
            .map(build_effort_option)
            .into_iter()
            .collect();
        let (unified_opts, _) = unify_session_config_options(Some(modes_state), extra_opts, true);
        let (modes, current_mode) = session_modes_from_config_options(&unified_opts);
        let config_options = agent_session_config_options_from_acp(unified_opts);
        let available_commands = build_available_commands(&engine_caps.default_commands);

        let mut caps = self.capabilities.write().await;
        caps.protocol_version = Some("native-v1".to_string());
        caps.prompt = AgentPromptCapabilities {
            text: true,
            image: true,
            audio: false,
            resource: true,
            resource_link: true,
        };
        caps.load_session = true;
        caps.resume_session = true;
        caps.close_session = true;
        caps.fork_session = engine_caps.supports_native_fork;
        caps.list_sessions = false;
        caps.delete_session = false;
        caps.steering = engine_caps.supports_native_steer;
        caps.delivery_channel = DeliveryChannel::Native;
        caps.terminal = true;
        caps.additional_directories = true;
        caps.filesystem_requests = true;
        caps.mcp_stdio = true;
        caps.mcp_http = true;
        caps.mcp_sse = true;
        caps.modes = modes;
        caps.current_mode = current_mode;
        caps.config_options = config_options;
        caps.available_commands = available_commands;
    }

    /// Serializes session + delegation-companion MCP servers into the JSON map format
    /// consumed by both `claude-native-driver.mjs` (`options.mcpServers`) and Codex
    /// `app-server` (`config.mcp_servers`).
    pub(in crate::manager) async fn build_native_session_mcp_json(
        &self,
        session_id: Option<AgentSessionId>,
    ) -> Value {
        let servers = match session_id {
            Some(sid) => {
                self.session_mcp_servers_with_companion(
                    &self.snapshot.working_dir,
                    sid,
                    CompanionCapabilities {
                        accepts_session_mcp_servers: true,
                    },
                )
                .await
            }
            None => {
                self.session_mcp_servers_for_conversation(None, &self.snapshot.working_dir)
                    .await
            }
        };

        let mut map = Map::new();
        for server in servers {
            match server {
                acp::schema::v1::McpServer::Stdio(s) => {
                    if s.name.trim().is_empty() {
                        continue;
                    }
                    let mut env_obj = Map::new();
                    for item in s.env {
                        env_obj.insert(item.name, Value::String(item.value));
                    }
                    map.insert(
                        s.name,
                        json!({
                            "type": "stdio",
                            "command": s.command.to_string_lossy(),
                            "args": s.args,
                            "env": env_obj,
                        }),
                    );
                }
                acp::schema::v1::McpServer::Http(s) => {
                    if s.name.trim().is_empty() || s.url.trim().is_empty() {
                        continue;
                    }
                    let mut headers_obj = Map::new();
                    for h in s.headers {
                        headers_obj.insert(h.name, Value::String(h.value));
                    }
                    map.insert(
                        s.name,
                        json!({
                            "type": "http",
                            "url": s.url,
                            "headers": headers_obj,
                        }),
                    );
                }
                acp::schema::v1::McpServer::Sse(s) => {
                    if s.name.trim().is_empty() || s.url.trim().is_empty() {
                        continue;
                    }
                    let mut headers_obj = Map::new();
                    for h in s.headers {
                        headers_obj.insert(h.name, Value::String(h.value));
                    }
                    map.insert(
                        s.name,
                        json!({
                            "type": "sse",
                            "url": s.url,
                            "headers": headers_obj,
                        }),
                    );
                }
                #[allow(unreachable_patterns)]
                _ => {}
            }
        }
        Value::Object(map)
    }

    pub(in crate::manager) async fn seed_native_session_controls(
        &self,
        driver: &dyn NativeEngineDriver,
        handle: &EngineHandle,
        session_id: AgentSessionId,
    ) -> AgentSessionControlsSnapshot {
        let mut models = match driver.list_models(handle).await {
            Ok(models) => models,
            Err(error) => {
                tracing::warn!(
                    session_id = %session_id.0,
                    %error,
                    "failed to list native engine models while seeding session controls"
                );
                Vec::new()
            }
        };
        let yolo = *self.auto_approve_mode.lock().await == AgentAutoApproveMode::Yolo;
        let engine_caps = driver.capabilities();
        let merged_env = self.merged_native_env();
        let mut modes = build_mode_state(&engine_caps.modes, yolo, None);
        if modes.current_mode_id.0.as_ref() == engine_caps.modes.yolo_mode_id {
            *self.auto_approve_mode.lock().await = AgentAutoApproveMode::Yolo;
        }
        driver.apply_env_to_models(&mut models, &merged_env);
        let default_model_env = merged_env
            .get("DIMO_DEFAULT_MODEL")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| driver.resolve_default_model(&merged_env));
        let mut raw_options = Vec::new();
        if let Some(model_opt) = build_model_option(&models, default_model_env.as_deref()) {
            raw_options.push(model_opt);
        }
        if let Some(effort_opt) = engine_caps.effort.as_ref().map(build_effort_option) {
            raw_options.push(effort_opt);
        }

        let mut asserted = BTreeMap::new();
        if let Some(preferences) = self
            .preferred_controls
            .read()
            .await
            .get(&session_id)
            .cloned()
        {
            if let Some(raw_pref_mode) = preferences.mode.as_deref() {
                if let Some(pref_mode) = driver.normalize_mode(raw_pref_mode) {
                    let mut auto_guard = self.auto_approve_mode.lock().await;
                    if pref_mode == engine_caps.modes.yolo_mode_id {
                        *auto_guard = AgentAutoApproveMode::Yolo;
                    } else if *auto_guard == AgentAutoApproveMode::Yolo {
                        *auto_guard = AgentAutoApproveMode::Off;
                    }
                    drop(auto_guard);
                    modes.current_mode_id = acp::schema::v1::SessionModeId::new(pref_mode.clone());
                    asserted.insert("mode".to_string(), pref_mode);
                } else {
                    tracing::warn!(
                        %session_id,
                        raw_pref_mode,
                        "preferred native session mode could not be normalized; falling back to default"
                    );
                }
            }
            for item in &preferences.config {
                let val = item.value.trim();
                if val.is_empty() {
                    continue;
                }
                let canonical_key = canonical_native_config_key(&item.key);
                let allow_custom = canonical_key == "model";
                if update_select_option_value(&mut raw_options, canonical_key, val, allow_custom) {
                    asserted.insert(canonical_key.to_string(), val.to_string());
                }
            }
        }

        let (unified_options, mode_uses_set_mode) =
            unify_session_config_options(Some(modes.clone()), raw_options, true);
        let model_ids: Vec<String> = models.into_iter().map(|m| m.id).collect();
        let last_model_id = current_select_option_value(&unified_options, "model");
        let commands = build_available_commands(&engine_caps.default_commands);

        {
            let mut controls = self.session_controls.write().await;
            let entry = controls.entry(session_id).or_default();
            entry.modes = Some(modes);
            entry.config_options = unified_options;
            entry.mode_uses_set_mode = mode_uses_set_mode;
            entry.session_model_ids = model_ids;
            entry.last_model_id = last_model_id;
            entry.available_commands = Some(commands);
            entry.asserted_config_values = asserted;
            entry.drift_retry_counts.clear();
        }

        let snapshot = self.session_controls_snapshot(session_id).await;
        {
            let mut caps = self.capabilities.write().await;
            caps.modes = snapshot.modes.clone();
            caps.current_mode = snapshot.current_mode.clone();
            caps.config_options = snapshot.config_options.clone();
            if let Some(ref cmds) = snapshot.available_commands {
                caps.available_commands = cmds.clone();
            }
        }
        snapshot
    }

    pub(in crate::manager) fn is_plan_approval_tool(tool_name: &str) -> bool {
        tool_name == "ExitPlanMode" || tool_name.eq_ignore_ascii_case("exit_plan_mode")
    }

    pub(in crate::manager) async fn session_controls_in_plan_mode(
        session_controls: &RwLock<HashMap<AgentSessionId, SessionControlState>>,
        session_id: AgentSessionId,
    ) -> bool {
        let controls = session_controls.read().await;
        let Some(entry) = controls.get(&session_id) else {
            return false;
        };
        if entry
            .modes
            .as_ref()
            .is_some_and(|m| m.current_mode_id.0.as_ref() == "plan")
        {
            return true;
        }
        current_select_option_value(&entry.config_options, "mode").as_deref() == Some("plan")
    }

    pub(in crate::manager) async fn is_session_in_plan_mode(
        &self,
        session_id: AgentSessionId,
    ) -> bool {
        Self::session_controls_in_plan_mode(&self.session_controls, session_id).await
    }

    pub(in crate::manager) async fn apply_native_mode_change(
        &self,
        driver: &dyn NativeEngineDriver,
        handle: &EngineHandle,
        session_id: AgentSessionId,
        mode_id: String,
    ) -> AgentSessionControlsSnapshot {
        let Some(normalized) = driver.normalize_mode(&mode_id) else {
            tracing::warn!(
                %session_id,
                mode = %mode_id,
                "rejected unrecognized native session mode"
            );
            return self.session_controls_snapshot(session_id).await;
        };
        let yolo_mode_id = driver.capabilities().modes.yolo_mode_id;
        {
            let mut auto_guard = self.auto_approve_mode.lock().await;
            if normalized == yolo_mode_id {
                *auto_guard = AgentAutoApproveMode::Yolo;
            } else if *auto_guard == AgentAutoApproveMode::Yolo {
                *auto_guard = AgentAutoApproveMode::Off;
            }
        }
        if let Err(err) = driver.set_permission_mode(handle, &normalized).await {
            tracing::warn!(
                %session_id,
                mode = %normalized,
                %err,
                "failed to push live native permission mode; updated mode will apply on next turn"
            );
        }
        {
            let mut controls = self.session_controls.write().await;
            let entry = controls.entry(session_id).or_default();
            let updated = entry.config_options.is_empty()
                || update_select_option_value(
                    &mut entry.config_options,
                    "mode",
                    &normalized,
                    false,
                );
            if !updated {
                drop(controls);
                return self.session_controls_snapshot(session_id).await;
            }
            if let Some(ref mut mode_state) = entry.modes {
                mode_state.current_mode_id =
                    acp::schema::v1::SessionModeId::new(normalized.clone());
            }
            entry
                .asserted_config_values
                .insert("mode".to_string(), normalized.clone());
            entry.drift_retry_counts.remove("mode");
        }
        {
            let mut prefs = self.preferred_controls.write().await;
            prefs.entry(session_id).or_default().mode = Some(normalized.clone());
        }
        self.emit(
            Some(session_id),
            None,
            AgentEvent::ModeChanged {
                mode_id: normalized,
            },
        );
        let snapshot = self.session_controls_snapshot(session_id).await;
        {
            let mut caps = self.capabilities.write().await;
            caps.modes = snapshot.modes.clone();
            caps.current_mode = snapshot.current_mode.clone();
            caps.config_options = snapshot.config_options.clone();
        }
        self.emit(
            Some(session_id),
            None,
            AgentEvent::SessionModes {
                modes: snapshot.modes.clone(),
                current: snapshot.current_mode.clone(),
            },
        );
        snapshot
    }

    pub(in crate::manager) async fn apply_native_config_change(
        &self,
        driver: &dyn NativeEngineDriver,
        handle: &EngineHandle,
        session_id: AgentSessionId,
        key: String,
        value: Value,
    ) -> AgentSessionControlsSnapshot {
        if key == "mode"
            && let Some(mode_str) = value.as_str().map(str::trim).filter(|s| !s.is_empty())
        {
            return self
                .apply_native_mode_change(driver, handle, session_id, mode_str.to_string())
                .await;
        }

        let canonical_key = canonical_native_config_key(&key).to_string();
        let mut accepted = false;
        if let Some(val_str) = value.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let mut controls = self.session_controls.write().await;
            let entry = controls.entry(session_id).or_default();
            let allow_custom = canonical_key == "model";
            accepted = entry.config_options.is_empty()
                || update_select_option_value(
                    &mut entry.config_options,
                    &canonical_key,
                    val_str,
                    allow_custom,
                );
            if accepted {
                entry
                    .asserted_config_values
                    .insert(canonical_key.clone(), val_str.to_string());
                entry.drift_retry_counts.remove(&canonical_key);
                if canonical_key == "model" {
                    entry.last_model_id = Some(val_str.to_string());
                }
                drop(controls);
                let mut prefs = self.preferred_controls.write().await;
                let entry = prefs.entry(session_id).or_default();
                if let Some(existing) = entry
                    .config
                    .iter_mut()
                    .find(|item| canonical_native_config_key(&item.key) == canonical_key)
                {
                    existing.key = canonical_key.clone();
                    existing.value = val_str.to_string();
                } else {
                    entry.config.push(AgentSessionConfigOverride {
                        key: canonical_key.clone(),
                        value: val_str.to_string(),
                    });
                }
            }
        }
        if !accepted {
            return self.session_controls_snapshot(session_id).await;
        }
        self.emit(
            Some(session_id),
            None,
            AgentEvent::ConfigChanged {
                key: canonical_key,
                value,
            },
        );
        let snapshot = self.session_controls_snapshot(session_id).await;
        {
            let mut caps = self.capabilities.write().await;
            caps.modes = snapshot.modes.clone();
            caps.current_mode = snapshot.current_mode.clone();
            caps.config_options = snapshot.config_options.clone();
        }
        self.emit(
            Some(session_id),
            None,
            AgentEvent::SessionConfigOptions {
                options: snapshot.config_options.clone(),
            },
        );
        snapshot
    }

    pub(in crate::manager) async fn update_native_controls_from_session_init(
        &self,
        session_id: AgentSessionId,
        model: Option<&str>,
        slash_commands: &[String],
    ) {
        let mut changed = false;
        {
            let mut controls = self.session_controls.write().await;
            let entry = controls.entry(session_id).or_default();
            if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
                entry.last_model_id = Some(m.to_string());
                if !entry.asserted_config_values.contains_key("model") {
                    changed |=
                        update_select_option_value(&mut entry.config_options, "model", m, true);
                }
            }
            if !slash_commands.is_empty() {
                let mut cmds = entry.available_commands.clone().unwrap_or_default();
                for raw in slash_commands {
                    let clean = raw.trim().trim_start_matches('/').to_string();
                    if clean.is_empty() || cmds.iter().any(|c| c.name == clean) {
                        continue;
                    }
                    cmds.push(AgentAvailableCommand {
                        name: clean,
                        description: None,
                        input_schema: None,
                    });
                    changed = true;
                }
                entry.available_commands = Some(cmds);
            }
        }
        if changed {
            self.emit_derived_session_controls(session_id).await;
        }
    }

    pub(in crate::manager) async fn resolve_native_turn_controls(
        &self,
        driver: &dyn NativeEngineDriver,
        session_id: AgentSessionId,
        mode_override: Option<&str>,
        config_overrides: &[AgentSessionConfigOverride],
    ) -> (Option<String>, Option<String>, Option<String>) {
        let explicit_mode = mode_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                config_overrides
                    .iter()
                    .find(|o| o.key == "mode")
                    .map(|o| o.value.trim().to_string())
                    .filter(|s| !s.is_empty())
            });
        if let Some(ref exp_raw) = explicit_mode {
            let exp_norm = driver
                .normalize_mode(exp_raw)
                .unwrap_or_else(|| exp_raw.clone());
            let yolo_mode_id = driver.capabilities().modes.yolo_mode_id;
            let mut auto_guard = self.auto_approve_mode.lock().await;
            if exp_norm == yolo_mode_id {
                *auto_guard = AgentAutoApproveMode::Yolo;
            } else if *auto_guard == AgentAutoApproveMode::Yolo {
                *auto_guard = AgentAutoApproveMode::Off;
            }
        }
        let yolo = *self.auto_approve_mode.lock().await == AgentAutoApproveMode::Yolo;
        let (preferred_model, preferred_effort, preferred_mode) = {
            let prefs_guard = self.preferred_controls.read().await;
            let prefs = prefs_guard.get(&session_id);
            let model = prefs.and_then(|p| {
                p.config
                    .iter()
                    .find(|o| o.key == "model")
                    .map(|o| o.value.trim().to_string())
                    .filter(|s| !s.is_empty())
            });
            let effort = prefs.and_then(|p| {
                p.config
                    .iter()
                    .find(|o| canonical_native_config_key(&o.key) == "effort")
                    .map(|o| o.value.trim().to_string())
                    .filter(|s| !s.is_empty())
            });
            let mode = prefs
                .and_then(|p| p.mode.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            (model, effort, mode)
        };
        let controls_guard = self.session_controls.read().await;
        let stored = controls_guard.get(&session_id);

        let mut merged_env: HashMap<String, String> = self
            .snapshot
            .launch_lock
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        merged_env.extend(
            self.snapshot
                .env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone())),
        );

        let model = config_overrides
            .iter()
            .find(|o| o.key == "model")
            .map(|o| o.value.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| stored.and_then(|s| s.asserted_config_values.get("model").cloned()))
            .or(preferred_model)
            .or_else(|| self.snapshot.env.get("DIMO_DEFAULT_MODEL").cloned())
            .filter(|candidate| driver.accepts_model_id(candidate, &merged_env));

        let effort = config_overrides
            .iter()
            .find(|o| canonical_native_config_key(&o.key) == "effort")
            .map(|o| o.value.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                stored.and_then(|s| {
                    s.asserted_config_values
                        .get("effort")
                        .cloned()
                        .or_else(|| current_select_option_value(&s.config_options, "effort"))
                })
            })
            .or(preferred_effort);

        let raw_mode = explicit_mode
            .or_else(|| stored.and_then(|s| s.asserted_config_values.get("mode").cloned()))
            .or_else(|| stored.and_then(|s| current_select_option_value(&s.config_options, "mode")))
            .or(preferred_mode);

        let normalized_mode = raw_mode
            .as_deref()
            .and_then(|m| driver.normalize_mode(m))
            .or(raw_mode);

        // Explicit or stored session mode always wins; otherwise default to the
        // engine's configured default mode (highest permission mode for new sessions).
        let effective_mode = normalized_mode.or_else(|| {
            if yolo {
                Some(driver.capabilities().modes.yolo_mode_id)
            } else {
                Some(driver.capabilities().modes.default_mode_id)
            }
        });

        (model, effort, effective_mode)
    }
}

fn canonical_native_config_key(key: &str) -> &str {
    match key.trim() {
        "reasoning_effort" | "thought_level" | "reasoning" | "thinking" => "effort",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AgentId, auto_approve_mode_for_launch,
        engine::{ClaudeNativeDriver, CodexNativeDriver, NativeEngineDriver},
    };

    #[test]
    fn claude_resolve_default_mode_reads_all_configured_modes_and_launch_policy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let settings_path = dir.path().join("settings.json");
        let mut env = HashMap::new();
        env.insert(
            "CLAUDE_CONFIG_DIR".to_string(),
            dir.path().to_string_lossy().into_owned(),
        );
        let driver = ClaudeNativeDriver::new();
        let claude_id = AgentId::parse("claude_code").expect("agent id");

        for (configured, expected_mode, expected_auto) in [
            (
                "bypassPermissions",
                "bypassPermissions",
                AgentAutoApproveMode::Yolo,
            ),
            ("acceptEdits", "acceptEdits", AgentAutoApproveMode::Off),
            ("plan", "plan", AgentAutoApproveMode::Off),
            ("default", "default", AgentAutoApproveMode::Off),
        ] {
            std::fs::write(
                &settings_path,
                serde_json::json!({ "permissions": { "defaultMode": configured } }).to_string(),
            )
            .expect("write settings.json");
            let resolved = driver.resolve_default_mode(&env);
            assert_eq!(resolved.as_deref(), Some(expected_mode));
            assert_eq!(
                auto_approve_mode_for_launch(&claude_id, &env),
                expected_auto
            );

            let state = build_mode_state(
                &driver.capabilities().modes,
                expected_auto == AgentAutoApproveMode::Yolo,
                resolved.as_deref(),
            );
            assert_eq!(state.current_mode_id.0.as_ref(), expected_mode);
        }
    }

    #[test]
    fn codex_resolve_default_mode_reads_config_toml_and_env() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.toml");
        let mut env = HashMap::new();
        env.insert(
            "CODEX_HOME".to_string(),
            dir.path().to_string_lossy().into_owned(),
        );
        let driver = CodexNativeDriver::new();
        let codex_id = AgentId::parse("codex").expect("agent id");

        std::fs::write(
            &config_path,
            "approval_policy = \"never\"\nsandbox_mode = \"danger-full-access\"\n",
        )
        .expect("write config.toml");
        assert_eq!(
            driver.resolve_default_mode(&env).as_deref(),
            Some("full-access")
        );
        assert_eq!(
            auto_approve_mode_for_launch(&codex_id, &env),
            AgentAutoApproveMode::Yolo
        );

        std::fs::write(&config_path, "sandbox_mode = \"read-only\"\n").expect("write config.toml");
        assert_eq!(driver.resolve_default_mode(&env).as_deref(), Some("plan"));
        assert_eq!(
            auto_approve_mode_for_launch(&codex_id, &env),
            AgentAutoApproveMode::Off
        );

        env.insert(
            "INITIAL_AGENT_MODE".to_string(),
            "agent-full-access".to_string(),
        );
        assert_eq!(
            driver.resolve_default_mode(&env).as_deref(),
            Some("full-access")
        );
        assert_eq!(
            auto_approve_mode_for_launch(&codex_id, &env),
            AgentAutoApproveMode::Yolo
        );
    }

    #[test]
    fn canonical_native_config_key_normalizes_effort_aliases() {
        for alias in [
            "reasoning_effort",
            "thought_level",
            "reasoning",
            "thinking",
            " reasoning_effort ",
            "effort",
        ] {
            assert_eq!(canonical_native_config_key(alias), "effort");
        }
        assert_eq!(canonical_native_config_key("model"), "model");
        assert_eq!(canonical_native_config_key("mode"), "mode");
    }
}
