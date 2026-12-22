//! Native engine session runner for `AgentConnectionRunner`, enabling direct
//! rate-limit telemetry, prompt cache TTL synthesis, native mid-turn steering,
//! session forking, atomic session rewind, full session controls, MCP server
//! injection, and interactive question elicitation via pluggable [`NativeEngineDriver`]s.

use futures::StreamExt;
use serde_json::json;

use super::{native_events::NativeTurnState, *};
use crate::{
    conversation::ContentBlock as TranscriptContentBlock,
    engine::{
        EngineCheckpoint, EngineForkRequest, EngineHandle, EnginePromptRequest, EngineRegistry,
        EngineRuntimePreference, EngineStartSpec, EngineSteerReceipt, EngineSteerRequest,
        NativeEngineDriver, PromptMode, is_placeholder_engine_session_id,
    },
};

fn agent_block_to_transcript_block(block: AgentContentBlock) -> TranscriptContentBlock {
    match block {
        AgentContentBlock::Text { text } => TranscriptContentBlock::Text { text },
        AgentContentBlock::Image {
            data,
            mime_type,
            uri,
        } => TranscriptContentBlock::Image {
            data,
            mime_type,
            uri,
            width: None,
            height: None,
        },
        AgentContentBlock::Resource { uri, title } => {
            TranscriptContentBlock::Resource { uri, title }
        }
        AgentContentBlock::Protocol { content } => TranscriptContentBlock::Protocol { content },
    }
}

fn agent_block_to_acp_content_block(block: &AgentContentBlock) -> Option<ContentBlock> {
    match block {
        AgentContentBlock::Text { text } => {
            Some(ContentBlock::Text(TextContent::new(text.clone())))
        }
        AgentContentBlock::Image {
            data,
            mime_type,
            uri,
        } => {
            let mut img = ImageContent::new(data.clone(), mime_type.clone());
            if let Some(u) = uri.clone() {
                img = img.uri(u);
            }
            Some(ContentBlock::Image(img))
        }
        AgentContentBlock::Resource { uri, title } => Some(ContentBlock::ResourceLink(
            ResourceLink::new(title.clone().unwrap_or_else(|| uri.clone()), uri.clone()),
        )),
        AgentContentBlock::Protocol { .. } => None,
    }
}

#[derive(Debug, Clone, Copy)]
struct NativePromptTimeouts {
    idle_timeout: Option<Duration>,
    tool_silence_ceiling: Option<Duration>,
    watchdog_interval: Duration,
    failed_interrupt_deadline: Duration,
}

impl NativePromptTimeouts {
    fn from_env() -> Self {
        Self {
            idle_timeout: prompt_idle_timeout(),
            tool_silence_ceiling: prompt::tool_silence_timeout(),
            watchdog_interval: Duration::from_secs(2),
            failed_interrupt_deadline: prompt::NATIVE_FAILED_INTERRUPT_DEADLINE,
        }
    }
}

impl AgentConnectionRunner {
    /// Resolves a registered [`NativeEngineDriver`] when this connection should
    /// launch through a native engine rather than an ACP adapter subprocess (`[F1]`).
    pub(in crate::manager) fn resolve_native_engine_driver(
        &self,
        mode_env: Option<&str>,
    ) -> Option<Arc<dyn NativeEngineDriver>> {
        EngineRegistry::bundled().resolve_driver_for_agent(
            self.snapshot.agent_id.as_str(),
            EngineRuntimePreference::NativeFirst,
            mode_env,
        )
    }

    pub(in crate::manager) async fn run_native(
        &self,
        cmd_rx: &mut mpsc::Receiver<AgentConnectionCommand>,
        ready_tx: Arc<Mutex<Option<oneshot::Sender<AgentResult<()>>>>>,
        driver: Arc<dyn NativeEngineDriver>,
    ) -> AgentResult<()> {
        let launch_lock = &self.snapshot.launch_lock;
        if launch_lock.agent_id != self.snapshot.agent_id {
            return Err(AgentError::Runtime(
                "Installation lock belongs to another Agent".to_string(),
            ));
        }
        if !launch_lock.absolute_acp_program.is_absolute() {
            return Err(AgentError::Runtime(
                "Installation lock does not contain an absolute ACP program".to_string(),
            ));
        }
        if !self.snapshot.working_dir.is_dir() {
            return Err(AgentError::Runtime(format!(
                "workspace working directory is missing: {}",
                self.snapshot.working_dir.display()
            )));
        }

        self.populate_native_capabilities(&*driver).await;
        let (launch_env, scrubbed_env_keys, _runtime_temp) =
            self.build_native_engine_launch_env(&*driver)?;
        let auth = driver.resolve_auth(&launch_env);
        let provider_instance_id = launch_env
            .get("DIMO_PROVIDER_INSTANCE_ID")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let isolate_profile = launch_env
            .get("DIMO_ISOLATE_PROVIDER_PROFILE")
            .is_some_and(|value| value.trim() == "1");
        let initial_mcp = self.build_native_session_mcp_json(None).await;

        let spec = EngineStartSpec {
            workspace_id: self.snapshot.workspace_id,
            working_dir: self.snapshot.working_dir.clone(),
            provider_instance_id,
            isolate_profile,
            auth,
            model: launch_env.get("DIMO_DEFAULT_MODEL").cloned(),
            config_overrides: json!({}),
            env: launch_env,
            scrubbed_env_keys,
            additional_directories: self.current_additional_directories().await,
            mcp_servers: initial_mcp,
        };
        let custom_base_url = driver.uses_custom_base_url(&spec);

        self.emit_connection_status(AgentConnectionStatus::Connecting, None, None);
        let handle = driver
            .start(spec)
            .await
            .map_err(|err| AgentError::Runtime(err.to_string()))?;

        self.handshake_completed.store(true, Ordering::SeqCst);
        self.emit_connection_status(AgentConnectionStatus::Ready, None, None);
        if let Some(tx) = ready_tx.lock().await.take() {
            let _ = tx.send(Ok(()));
        }

        // Persist estimated character counts across turns per session (`[F20]`).
        let mut session_char_accumulators: HashMap<AgentSessionId, usize> = HashMap::new();

        while let Some(command) = cmd_rx.recv().await {
            match command {
                AgentConnectionCommand::PrepareSession {
                    session_id,
                    preferences,
                    result_tx,
                } => {
                    self.record_wants_prompt_suggestions(
                        session_id,
                        preferences.wants_prompt_suggestions,
                    )
                    .await;
                    self.store_preferred_controls(session_id, preferences).await;
                    let existing_real = self
                        .session_map
                        .read()
                        .await
                        .get(&session_id)
                        .cloned()
                        .filter(|id| !is_placeholder_engine_session_id(id))
                        .or_else(|| {
                            handle
                                .external_session_id()
                                .filter(|id| !is_placeholder_engine_session_id(id))
                        });

                    *self.pending_session_id.lock().await = Some(session_id);
                    let controls = self
                        .seed_native_session_controls(&*driver, &handle, session_id)
                        .await;

                    let ext_id = match existing_real {
                        Some(real_id) => {
                            handle.set_external_session_id(Some(real_id.clone()));
                            self.session_map
                                .write()
                                .await
                                .insert(session_id, real_id.clone());
                            self.emit_session_linked(session_id, real_id.clone()).await;
                            real_id
                        }
                        None => {
                            let prepared_id = format!("prepared-{}", session_id.0);
                            self.session_map
                                .write()
                                .await
                                .insert(session_id, prepared_id.clone());
                            crate::session_bind_metrics::record_bind_ready(
                                session_id.0,
                                "prepared",
                                self.handshake_started.elapsed().as_millis(),
                            );
                            self.emit_connection_status(
                                AgentConnectionStatus::Ready,
                                None,
                                Some(session_id),
                            );
                            self.emit(
                                Some(session_id),
                                None,
                                AgentEvent::SessionBindReady {
                                    acp_session_id: prepared_id.clone(),
                                },
                            );
                            prepared_id
                        }
                    };
                    *self.pending_session_id.lock().await = None;
                    self.emit_controls_snapshot(session_id, &controls);
                    let _ = result_tx.send(Ok((ext_id, controls)));
                }
                AgentConnectionCommand::DiscardSession {
                    session_id,
                    result_tx,
                } => {
                    self.cancel_pending_interactions(session_id).await;
                    self.cleanup_discarded_session(session_id).await;
                    session_char_accumulators.remove(&session_id);
                    let _ = result_tx.send(Ok(()));
                }
                AgentConnectionCommand::ResumeSession {
                    session_id,
                    external_session_id,
                    preferences,
                    result_tx,
                } => {
                    self.record_wants_prompt_suggestions(
                        session_id,
                        preferences.wants_prompt_suggestions,
                    )
                    .await;
                    self.store_preferred_controls(session_id, preferences).await;
                    *self.pending_session_id.lock().await = Some(session_id);
                    let is_placeholder = is_placeholder_engine_session_id(&external_session_id);
                    if !is_placeholder {
                        self.emit_connection_status(
                            AgentConnectionStatus::Recovering,
                            None,
                            Some(session_id),
                        );
                    }
                    let controls = self
                        .seed_native_session_controls(&*driver, &handle, session_id)
                        .await;

                    let (ext_id, strategy) = if is_placeholder {
                        let prepared_id = format!("prepared-{}", session_id.0);
                        self.session_map
                            .write()
                            .await
                            .insert(session_id, prepared_id.clone());
                        self.emit_connection_status(
                            AgentConnectionStatus::Ready,
                            None,
                            Some(session_id),
                        );
                        self.emit(
                            Some(session_id),
                            None,
                            AgentEvent::SessionBindReady {
                                acp_session_id: prepared_id.clone(),
                            },
                        );
                        (prepared_id, None)
                    } else {
                        handle.set_external_session_id(Some(external_session_id.clone()));
                        self.session_map
                            .write()
                            .await
                            .insert(session_id, external_session_id.clone());
                        self.emit_session_linked(session_id, external_session_id.clone())
                            .await;
                        (
                            external_session_id,
                            Some(crate::conversation::SessionRecoveryStrategy::Resumed),
                        )
                    };
                    *self.pending_session_id.lock().await = None;
                    self.emit_controls_snapshot(session_id, &controls);
                    let _ = result_tx.send(Ok((ext_id, controls, strategy)));
                }
                AgentConnectionCommand::ForkSession {
                    session_id,
                    fork_point,
                    result_tx,
                } => {
                    let res = self
                        .execute_native_fork(&driver, &handle, session_id, fork_point)
                        .await;
                    let _ = result_tx.send(res);
                }
                AgentConnectionCommand::RollbackTurns {
                    session_id,
                    num_turns,
                    checkpoint_point,
                    git_ref,
                    commit_oid,
                    result_tx,
                } => {
                    let res = self
                        .execute_native_rollback(
                            &driver,
                            &handle,
                            session_id,
                            num_turns,
                            checkpoint_point,
                            git_ref,
                            commit_oid,
                        )
                        .await;
                    let _ = result_tx.send(res);
                }
                AgentConnectionCommand::Prompt {
                    session_id,
                    prompt_id,
                    blocks,
                    mode_override,
                    config_overrides,
                    ..
                } => {
                    let char_acc = session_char_accumulators.entry(session_id).or_insert(0);
                    let closed = self
                        .drive_native_prompt(
                            Arc::clone(&driver),
                            &handle,
                            custom_base_url,
                            session_id,
                            prompt_id,
                            blocks,
                            mode_override.as_deref(),
                            &config_overrides,
                            char_acc,
                            cmd_rx,
                        )
                        .await;
                    if closed {
                        break;
                    }
                }
                AgentConnectionCommand::Cancel {
                    session_id,
                    prompt_id,
                    result_tx,
                } => {
                    let _ = driver.interrupt(&handle).await;
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::PromptFinished {
                            finished: AgentPromptFinished {
                                prompt_id,
                                stop_reason: Some("cancelled".to_string()),
                                usage: None,
                            },
                        },
                    );
                    let _ = result_tx.send(true);
                }
                AgentConnectionCommand::Steer { result_tx, .. } => {
                    let _ = result_tx.send(Ok(AgentSteerReceipt {
                        outcome: AgentSteerOutcome::PromptRequired,
                        reason: Some("no active turn".to_string()),
                    }));
                }
                AgentConnectionCommand::RespondPermission {
                    permission_id,
                    response,
                } => {
                    self.forward_native_permission(&driver, &handle, &permission_id, response)
                        .await;
                }
                AgentConnectionCommand::SetAutoApproveMode { mode } => {
                    self.set_connection_auto_approve_mode(mode).await;
                }
                AgentConnectionCommand::RespondElicitation {
                    elicitation_id,
                    response,
                } => {
                    self.respond_pending_elicitation(&elicitation_id, response)
                        .await;
                }
                AgentConnectionCommand::SetSessionMode {
                    session_id,
                    mode_id,
                    result_tx,
                } => {
                    let snapshot = self
                        .apply_native_mode_change(&*driver, &handle, session_id, mode_id)
                        .await;
                    let _ = result_tx.send(Ok(snapshot));
                }
                AgentConnectionCommand::SetSessionConfigOption {
                    session_id,
                    key,
                    value,
                    result_tx,
                } => {
                    let snapshot = self
                        .apply_native_config_change(&*driver, &handle, session_id, key, value)
                        .await;
                    let _ = result_tx.send(Ok(snapshot));
                }
                AgentConnectionCommand::ListSessions { result_tx, .. } => {
                    let _ = result_tx.send(Ok(AgentSessionListPage {
                        sessions: Vec::new(),
                        next_cursor: None,
                        meta: None,
                    }));
                }
                AgentConnectionCommand::DeleteSession { result_tx, .. } => {
                    let _ = result_tx.send(Ok(()));
                }
                AgentConnectionCommand::GoalControl { result_tx, .. } => {
                    let _ = result_tx.send(Err(AgentError::Runtime(
                        "native engine does not expose session goal control".into(),
                    )));
                }
                AgentConnectionCommand::StopAsyncTask { result_tx, .. } => {
                    let _ = result_tx.send(Ok(false));
                }
                AgentConnectionCommand::Disconnect => break,
            }
        }

        let _ = driver.shutdown(handle).await;
        Ok(())
    }

    async fn execute_native_fork(
        &self,
        driver: &Arc<dyn NativeEngineDriver>,
        handle: &EngineHandle,
        session_id: AgentSessionId,
        fork_point: Option<crate::ForkPoint>,
    ) -> AgentResult<String> {
        let source_session_id = self
            .session_map
            .read()
            .await
            .get(&session_id)
            .cloned()
            .filter(|id| !is_placeholder_engine_session_id(id))
            .or_else(|| {
                handle
                    .external_session_id()
                    .filter(|id| !is_placeholder_engine_session_id(id))
            });
        let checkpoint_point = fork_point.map(|fp| fp.message_id);
        driver
            .fork_session(
                handle,
                EngineForkRequest {
                    source_session_id,
                    new_session_id: None,
                    checkpoint_point,
                },
            )
            .await
            .map(|receipt| receipt.forked_session_id)
            .map_err(|err| AgentError::Runtime(err.to_string()))
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_native_rollback(
        &self,
        driver: &Arc<dyn NativeEngineDriver>,
        handle: &EngineHandle,
        session_id: AgentSessionId,
        num_turns: u32,
        checkpoint_point: Option<String>,
        git_ref: Option<String>,
        commit_oid: Option<String>,
    ) -> AgentResult<()> {
        let ext_sid = self
            .session_map
            .read()
            .await
            .get(&session_id)
            .cloned()
            .filter(|id| !is_placeholder_engine_session_id(id))
            .or_else(|| {
                handle
                    .external_session_id()
                    .filter(|id| !is_placeholder_engine_session_id(id))
            });
        driver
            .revert_to(
                handle,
                EngineCheckpoint {
                    turn_ordinal: num_turns as i32,
                    git_ref,
                    commit_oid,
                    external_session_point: checkpoint_point,
                    session_id: ext_sid,
                },
            )
            .await
            .map_err(|err| AgentError::Runtime(err.to_string()))
    }

    #[allow(clippy::too_many_arguments)]
    async fn drive_native_prompt(
        &self,
        driver: Arc<dyn NativeEngineDriver>,
        handle: &EngineHandle,
        custom_base_url: bool,
        session_id: AgentSessionId,
        prompt_id: AgentPromptId,
        blocks: Vec<AgentContentBlock>,
        mode_override: Option<&str>,
        config_overrides: &[AgentSessionConfigOverride],
        char_accumulator: &mut usize,
        cmd_rx: &mut mpsc::Receiver<AgentConnectionCommand>,
    ) -> bool {
        self.drive_native_prompt_with_timeouts(
            driver,
            handle,
            custom_base_url,
            session_id,
            prompt_id,
            blocks,
            mode_override,
            config_overrides,
            char_accumulator,
            cmd_rx,
            NativePromptTimeouts::from_env(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn drive_native_prompt_with_timeouts(
        &self,
        driver: Arc<dyn NativeEngineDriver>,
        handle: &EngineHandle,
        custom_base_url: bool,
        session_id: AgentSessionId,
        prompt_id: AgentPromptId,
        blocks: Vec<AgentContentBlock>,
        mode_override: Option<&str>,
        config_overrides: &[AgentSessionConfigOverride],
        char_accumulator: &mut usize,
        cmd_rx: &mut mpsc::Receiver<AgentConnectionCommand>,
        timeouts: NativePromptTimeouts,
    ) -> bool {
        let (requested_model, requested_effort, requested_permission_mode) = self
            .resolve_native_turn_controls(&*driver, session_id, mode_override, config_overrides)
            .await;

        let is_compact = blocks.len() == 1
            && matches!(
                &blocks[0],
                AgentContentBlock::Text { text } if text.trim() == "/compact"
            );
        let mode = if is_compact {
            PromptMode::Compact
        } else {
            PromptMode::Normal
        };
        let ext_sid = self
            .session_map
            .read()
            .await
            .get(&session_id)
            .cloned()
            .filter(|id| !is_placeholder_engine_session_id(id));

        let transcript_blocks = blocks
            .into_iter()
            .map(agent_block_to_transcript_block)
            .collect::<Vec<_>>();
        let estimated_chars: usize = transcript_blocks
            .iter()
            .map(|b| match b {
                TranscriptContentBlock::Text { text } => text.len(),
                _ => 64,
            })
            .sum();
        *char_accumulator = char_accumulator.saturating_add(estimated_chars);

        *self.active_prompt.lock().await = Some((session_id, prompt_id));
        *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();

        let mut stream = match driver
            .send_prompt_with_mcp(
                handle,
                EnginePromptRequest {
                    prompt_id: prompt_id.0,
                    blocks: transcript_blocks,
                    session_id: ext_sid,
                    mode,
                    model: requested_model.clone(),
                    effort: requested_effort,
                    permission_mode: requested_permission_mode,
                    mcp_servers: None,
                    additional_directories: self.current_additional_directories().await,
                },
                Box::pin(async {
                    Some(self.build_native_session_mcp_json(Some(session_id)).await)
                }),
            )
            .await
        {
            Ok(stream) => stream,
            Err(err) => {
                self.fail_active_turn(
                    session_id,
                    prompt_id,
                    super::native_events::classify_native_turn_error(err.to_string()),
                )
                .await;
                return false;
            }
        };

        self.emit(
            Some(session_id),
            Some(prompt_id),
            AgentEvent::PromptAccepted { prompt_id },
        );

        let mut turn_state = NativeTurnState::default();
        let mut disconnect_requested = false;
        let mut pending_cancel_acks: Vec<oneshot::Sender<bool>> = Vec::new();
        let mut cancel_deadline: Option<tokio::time::Instant> = None;
        let idle_timeout = timeouts.idle_timeout;
        let tool_silence_ceiling = timeouts.tool_silence_ceiling;
        let mut watchdog_tick = tokio::time::interval_at(
            Instant::now() + timeouts.watchdog_interval,
            timeouts.watchdog_interval,
        );
        watchdog_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                maybe_event = stream.next() => {
                    let Some(engine_event) = maybe_event else {
                        if self.active_prompt.lock().await.is_some() {
                            self.cancel_pending_interactions(session_id).await;
                            self.fail_active_turn(
                                session_id,
                                prompt_id,
                                AgentError::Runtime(
                                    "Native engine event stream closed before turn completed"
                                        .to_string(),
                                ),
                            )
                            .await;
                        }
                        for tx in pending_cancel_acks.drain(..) {
                            let _ = tx.send(true);
                        }
                        break;
                    };
                    *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                    if self
                        .handle_native_stream_event(
                            &driver,
                            handle,
                            custom_base_url,
                            requested_model.as_deref(),
                            session_id,
                            prompt_id,
                            engine_event,
                            char_accumulator,
                            &mut turn_state,
                        )
                        .await
                    {
                        for tx in pending_cancel_acks.drain(..) {
                            let _ = tx.send(true);
                        }
                        break;
                    }
                }
                _ = async {
                    if let Some(deadline) = cancel_deadline {
                        tokio::time::sleep_until(deadline).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    self.cancel_pending_interactions(session_id).await;
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::SessionInvalidated {
                            reason: "cancel_unacknowledged".into(),
                        },
                    );
                    self.emit(
                        Some(session_id),
                        Some(prompt_id),
                        AgentEvent::Error {
                            error: AgentErrorEvent {
                                message: "Native engine did not acknowledge cancel in time; retiring connection.".to_string(),
                                code: Some("cancel_unacknowledged".to_string()),
                                raw: None,
                            },
                        },
                    );
                    *self.active_prompt.lock().await = None;
                    for tx in pending_cancel_acks.drain(..) {
                        let _ = tx.send(false);
                    }
                    self.emit_connection_status(
                        AgentConnectionStatus::Failed,
                        Some("agent session retired after cancel was not acknowledged".to_string()),
                        Some(session_id),
                    );
                    disconnect_requested = true;
                    break;
                }
                _ = watchdog_tick.tick() => {
                    let interactive_blocked = prompt_idle_watchdog_blocked(
                        self.has_pending_permission_for(session_id).await,
                        self.has_pending_elicitation_for(session_id).await,
                        self.has_running_terminal_for(session_id).await,
                    );
                    let has_running_tools = !turn_state.running_tool_calls.is_empty();
                    let elapsed = self
                        .last_activity
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .elapsed();
                    match prompt::evaluate_prompt_watchdog(
                        elapsed,
                        has_running_tools,
                        interactive_blocked,
                        idle_timeout,
                        tool_silence_ceiling,
                    ) {
                        prompt::WatchdogVerdict::ExemptInteractive => {
                            *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) =
                                Instant::now();
                            turn_state.silence_waiting_emitted = false;
                            continue;
                        }
                        prompt::WatchdogVerdict::Continue => {
                            if !has_running_tools
                                && cancel_deadline.is_none()
                                && !turn_state.in_retry
                                && !turn_state.silence_waiting_emitted
                                && elapsed >= SILENT_WAIT_ADVISORY_THRESHOLD
                            {
                                turn_state.silence_waiting_emitted = true;
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::RequestActivity {
                                        prompt_id,
                                        activity: crate::request_status::RequestActivity::phase(
                                            crate::request_status::RequestPhase::WaitingModel,
                                        ),
                                    },
                                );
                            }
                            continue;
                        }
                        prompt::WatchdogVerdict::TimedOut {
                            timeout,
                            is_tool_silence,
                        } => {
                            self.cancel_pending_interactions(session_id).await;
                            let _ = driver.interrupt(handle).await;
                            let reason = if is_tool_silence {
                                "tool_silence_timeout"
                            } else {
                                "idle_timeout"
                            };
                            self.emit(
                                Some(session_id),
                                Some(prompt_id),
                                AgentEvent::SessionInvalidated {
                                    reason: reason.into(),
                                },
                            );
                            let message = if is_tool_silence {
                                format!(
                                    "Running tool produced no native engine activity for {}s. The request ended because the configured tool silence timeout elapsed.",
                                    elapsed.as_secs()
                                )
                            } else {
                                format!(
                                    "No native engine activity was received for {}s. The request ended because the configured idle timeout elapsed.",
                                    elapsed.as_secs()
                                )
                            };
                            self.emit(
                                Some(session_id),
                                Some(prompt_id),
                                AgentEvent::Error {
                                    error: AgentErrorEvent {
                                        message,
                                        code: Some(reason.to_string()),
                                        raw: Some(serde_json::json!({
                                            "elapsed_secs": elapsed.as_secs(),
                                            "timeout_secs": timeout.as_secs(),
                                            "running_tools": is_tool_silence,
                                        })),
                                    },
                                },
                            );
                            *self.active_prompt.lock().await = None;
                            for tx in pending_cancel_acks.drain(..) {
                                let _ = tx.send(false);
                            }
                            self.emit_connection_status(
                                AgentConnectionStatus::Failed,
                                Some(if is_tool_silence {
                                    "agent session retired after tool silence timeout".to_string()
                                } else {
                                    "agent session retired after prompt idle timeout".to_string()
                                }),
                                Some(session_id),
                            );
                            disconnect_requested = true;
                            break;
                        }
                    }
                }
                maybe_cmd = cmd_rx.recv() => {
                    let Some(cmd) = maybe_cmd else {
                        self.cancel_pending_interactions(session_id).await;
                        let _ = driver.interrupt(handle).await;
                        if self.active_prompt.lock().await.take().is_some() {
                            self.emit(
                                Some(session_id),
                                Some(prompt_id),
                                AgentEvent::Error {
                                    error: AgentErrorEvent {
                                        message: "Agent connection closed before the turn completed."
                                            .to_string(),
                                        code: Some("connection_closed".to_string()),
                                        raw: None,
                                    },
                                },
                            );
                        }
                        for tx in pending_cancel_acks.drain(..) {
                            let _ = tx.send(false);
                        }
                        disconnect_requested = true;
                        break;
                    };
                    match cmd {
                        AgentConnectionCommand::Steer {
                            expected_prompt_id,
                            blocks,
                            display_blocks,
                            result_tx,
                            ..
                        } => {
                            let record_source = display_blocks.as_deref().unwrap_or(&blocks);
                            let acp_blocks: Vec<ContentBlock> = record_source
                                .iter()
                                .filter_map(agent_block_to_acp_content_block)
                                .collect();
                            let steer_blocks = blocks
                                .into_iter()
                                .map(agent_block_to_transcript_block)
                                .collect();
                            let ext_sid = self
                                .session_map
                                .read()
                                .await
                                .get(&session_id)
                                .cloned()
                                .filter(|id| !is_placeholder_engine_session_id(id));
                            let steer_driver = Arc::clone(&driver);
                            let steer_handle = handle.clone();
                            let steer_runner = self.clone();
                            tokio::spawn(async move {
                                let res = match tokio::time::timeout(
                                    prompt::ACP_STEER_TIMEOUT,
                                    steer_driver.steer(
                                        &steer_handle,
                                        EngineSteerRequest {
                                            steering_id: uuid::Uuid::new_v4(),
                                            expected_prompt_id: Some(expected_prompt_id.0),
                                            session_id: ext_sid.clone(),
                                            blocks: steer_blocks,
                                        },
                                    ),
                                )
                                .await
                                {
                                    Ok(Ok(EngineSteerReceipt::Accepted { .. })) => {
                                        if let Some(ref sid_str) =
                                            ext_sid.or_else(|| steer_handle.external_session_id())
                                        {
                                            steer_runner.record_steer(sid_str, &acp_blocks).await;
                                        }
                                        Ok(AgentSteerReceipt {
                                            outcome: AgentSteerOutcome::Injected,
                                            reason: None,
                                        })
                                    }
                                    Ok(Ok(EngineSteerReceipt::Rejected { message, .. })) => {
                                        Ok(AgentSteerReceipt {
                                            outcome: AgentSteerOutcome::PromptRequired,
                                            reason: Some(message),
                                        })
                                    }
                                    Ok(Err(err)) => Err(AgentError::Runtime(err.to_string())),
                                    Err(_) => Err(AgentError::Runtime(format!(
                                        "Native engine steering timed out after {}s",
                                        prompt::ACP_STEER_TIMEOUT.as_secs()
                                    ))),
                                };
                                let _ = result_tx.send(res);
                            });
                        }
                        AgentConnectionCommand::Cancel {
                            session_id: cancel_session,
                            prompt_id: cancel_prompt,
                            result_tx,
                        } => {
                            if cancel_session == session_id && cancel_prompt == prompt_id {
                                self.cancel_pending_interactions(session_id).await;
                                let deadline_duration = if driver.interrupt(handle).await.is_ok() {
                                    pending_cancel_acks.push(result_tx);
                                    CANCEL_ACKNOWLEDGEMENT_TIMEOUT
                                } else {
                                    let _ = result_tx.send(false);
                                    // Even when `driver.interrupt` fails, still bound the turn
                                    // with a short cancel deadline so a dead/wedged engine can
                                    // never leave the active turn hanging forever.
                                    timeouts.failed_interrupt_deadline
                                };
                                let target_deadline =
                                    tokio::time::Instant::now() + deadline_duration;
                                cancel_deadline = Some(match cancel_deadline {
                                    Some(existing) => existing.min(target_deadline),
                                    None => target_deadline,
                                });
                            } else {
                                let _ = result_tx.send(false);
                            }
                        }
                        AgentConnectionCommand::RespondPermission {
                            permission_id,
                            response,
                        } => {
                            self.forward_native_permission(&driver, handle, &permission_id, response)
                                .await;
                        }
                        AgentConnectionCommand::SetAutoApproveMode { mode } => {
                            self.set_connection_auto_approve_mode(mode).await;
                        }
                        AgentConnectionCommand::RespondElicitation {
                            elicitation_id,
                            response,
                        } => {
                            self.respond_pending_elicitation(&elicitation_id, response)
                                .await;
                        }
                        AgentConnectionCommand::SetSessionMode {
                            session_id: target_sid,
                            mode_id,
                            result_tx,
                        } => {
                            let snapshot = self
                                .apply_native_mode_change(&*driver, handle, target_sid, mode_id)
                                .await;
                            let _ = result_tx.send(Ok(snapshot));
                        }
                        AgentConnectionCommand::SetSessionConfigOption {
                            session_id: target_sid,
                            key,
                            value,
                            result_tx,
                        } => {
                            let snapshot = self
                                .apply_native_config_change(&*driver, handle, target_sid, key, value)
                                .await;
                            let _ = result_tx.send(Ok(snapshot));
                        }
                        AgentConnectionCommand::ListSessions { result_tx, .. } => {
                            let _ = result_tx.send(Ok(AgentSessionListPage {
                                sessions: Vec::new(),
                                next_cursor: None,
                                meta: None,
                            }));
                        }
                        AgentConnectionCommand::DeleteSession { result_tx, .. } => {
                            let _ = result_tx.send(Ok(()));
                        }
                        AgentConnectionCommand::Disconnect => {
                            self.cancel_pending_interactions(session_id).await;
                            let _ = driver.interrupt(handle).await;
                            if self.active_prompt.lock().await.take().is_some() {
                                self.emit(
                                    Some(session_id),
                                    Some(prompt_id),
                                    AgentEvent::Error {
                                        error: AgentErrorEvent {
                                            message:
                                                "Agent connection closed before the turn completed."
                                                    .to_string(),
                                            code: Some("connection_closed".to_string()),
                                            raw: None,
                                        },
                                    },
                                );
                            }
                            for tx in pending_cancel_acks.drain(..) {
                                let _ = tx.send(false);
                            }
                            disconnect_requested = true;
                            break;
                        }
                        other => {
                            self.reject_in_flight_command(other).await;
                        }
                    }
                }
            }
        }

        disconnect_requested
    }

    async fn reject_in_flight_command(&self, command: AgentConnectionCommand) {
        let busy = || AgentError::Runtime("native engine turn already in flight".into());
        match command {
            AgentConnectionCommand::PrepareSession { result_tx, .. } => {
                let _ = result_tx.send(Err(busy()));
            }
            AgentConnectionCommand::ResumeSession { result_tx, .. } => {
                let _ = result_tx.send(Err(busy()));
            }
            AgentConnectionCommand::ForkSession { result_tx, .. } => {
                let _ = result_tx.send(Err(busy()));
            }
            AgentConnectionCommand::RollbackTurns { result_tx, .. } => {
                let _ = result_tx.send(Err(busy()));
            }
            AgentConnectionCommand::DiscardSession { result_tx, .. } => {
                let _ = result_tx.send(Err(busy()));
            }
            AgentConnectionCommand::GoalControl { result_tx, .. } => {
                let _ = result_tx.send(Err(AgentError::Runtime(
                    "native engine does not expose session goal control".into(),
                )));
            }
            AgentConnectionCommand::StopAsyncTask { result_tx, .. } => {
                let _ = result_tx.send(Ok(false));
            }
            AgentConnectionCommand::Prompt {
                session_id,
                prompt_id,
                ..
            } => {
                self.reject_prompt(session_id, prompt_id, busy());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use futures::stream;

    use super::*;
    use crate::engine::{
        EngineCacheStatus, EngineCapabilities, EngineError, EngineEvent, EngineEventStream,
        EngineModeSpec, EngineRateLimits, EngineSelectChoice,
    };

    struct FaultNativeDriver {
        events_rx: Mutex<Option<mpsc::UnboundedReceiver<EngineEvent>>>,
        fail_interrupt: bool,
    }

    impl FaultNativeDriver {
        fn new(events_rx: mpsc::UnboundedReceiver<EngineEvent>, fail_interrupt: bool) -> Self {
            Self {
                events_rx: Mutex::new(Some(events_rx)),
                fail_interrupt,
            }
        }
    }

    #[async_trait]
    impl NativeEngineDriver for FaultNativeDriver {
        fn engine_id(&self) -> &str {
            "fault-test-native"
        }

        fn supports_agent(&self, _agent_kind_or_id: &str) -> bool {
            true
        }

        fn capabilities(&self) -> EngineCapabilities {
            EngineCapabilities {
                engine_id: self.engine_id().to_string(),
                supports_native_steer: true,
                supports_native_revert: false,
                supports_native_fork: false,
                supports_rate_limit_push: false,
                supports_prompt_cache_ttl: false,
                records_idle_compaction_activity: false,
                modes: EngineModeSpec {
                    modes: vec![EngineSelectChoice {
                        id: "default".to_string(),
                        label: "Default".to_string(),
                        description: None,
                    }],
                    default_mode_id: "default".to_string(),
                    yolo_mode_id: "default".to_string(),
                },
                effort: None,
                default_commands: Vec::new(),
            }
        }

        async fn start(&self, spec: EngineStartSpec) -> Result<EngineHandle, EngineError> {
            Ok(EngineHandle::for_engine(
                uuid::Uuid::new_v4(),
                self.engine_id(),
                spec.workspace_id,
                spec.working_dir,
                false,
                None,
            ))
        }

        async fn send_prompt(
            &self,
            _handle: &EngineHandle,
            _request: EnginePromptRequest,
        ) -> Result<EngineEventStream, EngineError> {
            let rx = self
                .events_rx
                .lock()
                .await
                .take()
                .expect("test stream receiver");
            let stream = stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            });
            Ok(Box::pin(stream))
        }

        async fn steer(
            &self,
            _handle: &EngineHandle,
            _request: EngineSteerRequest,
        ) -> Result<EngineSteerReceipt, EngineError> {
            Ok(EngineSteerReceipt::Accepted {
                prompt_id: None,
                session_id: None,
                delivery_mode: "native".to_string(),
            })
        }

        async fn interrupt(&self, _handle: &EngineHandle) -> Result<(), EngineError> {
            if self.fail_interrupt {
                Err(EngineError::Transport("simulated interrupt failure".into()))
            } else {
                Ok(())
            }
        }

        async fn revert_to(
            &self,
            _handle: &EngineHandle,
            _checkpoint: EngineCheckpoint,
        ) -> Result<(), EngineError> {
            Ok(())
        }

        fn rate_limits(&self, _handle: &EngineHandle) -> Option<EngineRateLimits> {
            None
        }

        fn cache_status(&self, _handle: &EngineHandle) -> Option<EngineCacheStatus> {
            None
        }

        async fn shutdown(&self, _handle: EngineHandle) -> Result<(), EngineError> {
            Ok(())
        }
    }

    fn test_native_runner(event_tx: ManagerEventSender) -> AgentConnectionRunner {
        let agent_id = AgentId::parse("codex").expect("agent id");
        AgentConnectionRunner::new(
            ManagedAgentConnectionSnapshot {
                connection_id: AgentConnectionId::new(),
                agent_id: agent_id.clone(),
                launch_lock: SessionLaunchLock {
                    agent_id,
                    absolute_acp_program: PathBuf::from("/managed/codex"),
                    args: Vec::new(),
                    env: BTreeMap::new(),
                    runtime_version: String::new(),
                    acp_version: String::new(),
                },
                workspace_id: uuid::Uuid::new_v4(),
                working_dir: std::env::temp_dir(),
                additional_directories: Vec::new(),
                auto_approve_mode: AgentAutoApproveMode::default(),
                env: HashMap::new(),
            },
            event_tx,
            None,
        )
    }

    #[tokio::test]
    async fn failed_native_interrupt_sets_cancel_deadline_and_terminates_turn() {
        let (event_tx, mut event_rx) = manager_event_channel();
        let runner = test_native_runner(event_tx);
        let (_engine_tx, engine_rx) = mpsc::unbounded_channel::<EngineEvent>();
        let driver: Arc<dyn NativeEngineDriver> =
            Arc::new(FaultNativeDriver::new(engine_rx, true));
        let handle = EngineHandle::for_engine(
            runner.snapshot.connection_id.0,
            driver.engine_id(),
            runner.snapshot.workspace_id,
            runner.snapshot.working_dir.clone(),
            false,
            None,
        );
        let session_id = AgentSessionId::new();
        let prompt_id = AgentPromptId::new();
        let (cmd_tx, mut cmd_rx) = mpsc::channel(8);
        let _cmd_tx_keepalive = cmd_tx.clone();

        let cancel_task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let (ack_tx, ack_rx) = oneshot::channel();
            cmd_tx
                .send(AgentConnectionCommand::Cancel {
                    session_id,
                    prompt_id,
                    result_tx: ack_tx,
                })
                .await
                .expect("send cancel");
            assert!(
                !ack_rx.await.expect("cancel ack"),
                "failed interrupt returns false"
            );
        });

        let mut char_acc = 0usize;
        let disconnected = tokio::time::timeout(
            Duration::from_secs(2),
            runner.drive_native_prompt_with_timeouts(
                driver,
                &handle,
                false,
                session_id,
                prompt_id,
                vec![AgentContentBlock::Text {
                    text: "run".into(),
                }],
                None,
                &[],
                &mut char_acc,
                &mut cmd_rx,
                NativePromptTimeouts {
                    idle_timeout: Some(Duration::from_secs(60)),
                    tool_silence_ceiling: Some(Duration::from_secs(90)),
                    watchdog_interval: Duration::from_millis(20),
                    failed_interrupt_deadline: Duration::from_millis(60),
                },
            ),
        )
        .await
        .expect("turn must terminate cleanly after failed interrupt deadline");
        cancel_task.await.expect("cancel task");
        assert!(
            disconnected,
            "turn must retire connection after failed interrupt cancel deadline"
        );
        assert!(runner.active_prompt.lock().await.is_none());

        let mut saw_cancel_unacked = false;
        while let Ok(ev) = event_rx.try_recv() {
            if matches!(
                ev.event,
                AgentEvent::Error { ref error }
                    if error.code.as_deref() == Some("cancel_unacknowledged")
            ) {
                saw_cancel_unacked = true;
            }
        }
        assert!(
            saw_cancel_unacked,
            "expected cancel_unacknowledged Error event when interrupt fails"
        );
    }

    #[tokio::test]
    async fn native_watchdog_fires_on_silent_hung_tool_and_renews_on_active_output() {
        let (event_tx, mut event_rx) = manager_event_channel();
        let runner = test_native_runner(event_tx);
        let (engine_tx, engine_rx) = mpsc::unbounded_channel::<EngineEvent>();
        let driver: Arc<dyn NativeEngineDriver> =
            Arc::new(FaultNativeDriver::new(engine_rx, false));
        let handle = EngineHandle::for_engine(
            runner.snapshot.connection_id.0,
            driver.engine_id(),
            runner.snapshot.workspace_id,
            runner.snapshot.working_dir.clone(),
            false,
            None,
        );
        let session_id = AgentSessionId::new();
        let prompt_id = AgentPromptId::new();
        let (_cmd_tx, mut cmd_rx) = mpsc::channel(8);

        let producer = tokio::spawn(async move {
            // Start a long-running tool.
            engine_tx
                .send(EngineEvent::ToolCall {
                    prompt_id: None,
                    session_id: None,
                    parent_tool_use_id: None,
                    tool_use_id: Some("tool-build-1".to_string()),
                    tool_name: "Bash".to_string(),
                    input: json!({ "command": "cargo build" }),
                })
                .expect("send tool call");
            // Emit active output at 60ms and 120ms (total > 120ms ceiling,
            // while per-interval silence stays < 120ms so progress renews).
            tokio::time::sleep(Duration::from_millis(60)).await;
            engine_tx
                .send(EngineEvent::TerminalOutputDelta {
                    prompt_id: None,
                    session_id: None,
                    call_id: Some("tool-build-1".to_string()),
                    delta: "Compiling step 1\n".to_string(),
                })
                .expect("send output 1");
            tokio::time::sleep(Duration::from_millis(60)).await;
            engine_tx
                .send(EngineEvent::TerminalOutputDelta {
                    prompt_id: None,
                    session_id: None,
                    call_id: Some("tool-build-1".to_string()),
                    delta: "Compiling step 2\n".to_string(),
                })
                .expect("send output 2");
            // Keep channel alive with total silence — watchdog MUST fire after ceiling.
            std::future::pending::<()>().await;
        });

        let started = Instant::now();
        let mut char_acc = 0usize;
        let disconnected = tokio::time::timeout(
            Duration::from_secs(2),
            runner.drive_native_prompt_with_timeouts(
                driver,
                &handle,
                false,
                session_id,
                prompt_id,
                vec![AgentContentBlock::Text {
                    text: "build".into(),
                }],
                None,
                &[],
                &mut char_acc,
                &mut cmd_rx,
                NativePromptTimeouts {
                    idle_timeout: Some(Duration::from_millis(80)),
                    tool_silence_ceiling: Some(Duration::from_millis(120)),
                    watchdog_interval: Duration::from_millis(20),
                    failed_interrupt_deadline: Duration::from_millis(60),
                },
            ),
        )
        .await
        .expect("silent hung tool must be terminated by tool silence watchdog");
        let total_elapsed = started.elapsed();
        producer.abort();

        assert!(disconnected, "silent hung tool must retire connection");
        // Must have stayed alive past 120ms (two 60ms output pulses) + 120ms silence = 240ms.
        assert!(
            total_elapsed >= Duration::from_millis(220),
            "active tool output should renew silence window; elapsed={total_elapsed:?}"
        );
        let mut saw_tool_silence = false;
        while let Ok(ev) = event_rx.try_recv() {
            if matches!(
                ev.event,
                AgentEvent::Error { ref error }
                    if error.code.as_deref() == Some("tool_silence_timeout")
            ) {
                saw_tool_silence = true;
            }
        }
        assert!(
            saw_tool_silence,
            "expected tool_silence_timeout Error event after silent hung tool"
        );
    }
}
