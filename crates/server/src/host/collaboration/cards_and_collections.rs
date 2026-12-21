use agents::{
    AgentElicitationId, AgentElicitationResponse, AgentEvent, AgentPermissionId,
    AgentPermissionResponse, AgentSessionId, runtime::RespondAgentElicitationInput,
};
use conversations::{
    collaboration::{self, MessageAudience},
    collaboration_sidebar as sidebar, member_memory,
};
use plugins::CollaborationHostError;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    HostCollaborationHost,
    helpers::{host_error, optional_text, required_text, text},
};

impl HostCollaborationHost {
    pub(super) async fn list_cards(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let space_id = optional_text(input, &["threadId", "thread_id", "spaceId", "space_id"]);
        let pending_only = input
            .get("pendingOnly")
            .or_else(|| input.get("pending_only"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let cards = conversations::collaboration_cards::list_cards(
            self.store.pool(),
            space_id.as_deref(),
            pending_only,
        )
        .await
        .map_err(host_error)?;
        Ok(json!({ "cards": cards }))
    }

    pub(super) async fn resolve_card(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let card_id = required_text(input, &["cardId", "card_id", "id"])?;
        // Compat: `actor` is optional and defaults to the user. Host/UI calls can
        // only ever act as the user, so any other value is rejected explicitly.
        if let Some(actor) = optional_text(input, &["actor"])
            && !actor.eq_ignore_ascii_case("user")
        {
            return Err(CollaborationHostError::new(
                "permission_denied",
                "host card.resolve can only act as the user",
            ));
        }
        let delivery = self.delivery.lock().expect("delivery").clone();
        let declined = input
            .get("declined")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let answer = optional_text(input, &["answer", "note"]);
        let mut card = conversations::collaboration_cards::resolve_card(
            self.store.pool(),
            &card_id,
            // Host/UI calls are always the user (the human owner).
            conversations::collaboration_cards::CardActor::User,
            optional_text(input, &["decision"]).as_deref(),
            if declined {
                Some(utils::ui_locale::UiLocale::current().pick("Skipped", "已跳过"))
            } else {
                answer.as_deref()
            },
            &delivery,
        )
        .await
        .map_err(host_error)?;
        if let Some(question_id) = card
            .payload
            .get("question_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            && let Ok(from) = Uuid::parse_str(&card.from_conversation_id)
        {
            let memory = self.companion.lock().expect("companion").clone();
            match card.kind {
                conversations::collaboration_cards::CardKind::Approval => {
                    let decision = card
                        .resolution
                        .as_ref()
                        .and_then(|res| res.get("decision"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| optional_text(input, &["decision"]))
                        .unwrap_or_else(|| "deny".to_string());
                    let companion_answer = card
                        .resolution
                        .clone()
                        .unwrap_or_else(|| json!({ "decision": decision }));
                    let mut answered_in_memory = false;
                    if let Some(memory) = memory
                        && (memory
                            .answer_question(&question_id, from, companion_answer.clone())
                            .await
                            .is_ok()
                            || (question_id != card.id
                                && memory
                                    .answer_question(&card.id, from, companion_answer)
                                    .await
                                    .is_ok()))
                    {
                        answered_in_memory = true;
                    }
                    if let Some(runtime) = &self.runtime
                        && let Ok(permission_uuid) = Uuid::parse_str(&card.id)
                        && let Some(connection_id) =
                            runtime.live_connection_id(AgentSessionId::from(from)).await
                    {
                        let perm_response = match decision.as_str() {
                            "allow_always" => {
                                AgentPermissionResponse::selected_persist("allow_always")
                            }
                            "allow_once" => AgentPermissionResponse::selected("allow_once"),
                            _ => AgentPermissionResponse::selected("deny"),
                        };
                        runtime
                            .emit_external(
                                connection_id,
                                Some(AgentSessionId::from(from)),
                                AgentEvent::PermissionResponded {
                                    permission_id: AgentPermissionId(permission_uuid),
                                    response: perm_response,
                                    auto: false,
                                },
                            )
                            .await;
                    }
                    if !answered_in_memory {
                        let _ = conversations::collaboration_cards::deliver_card_reply(
                            self.store.pool(),
                            &card.id,
                            None,
                            &delivery,
                        )
                        .await;
                        if let Ok(Some(reloaded)) = conversations::collaboration_cards::load_card(
                            self.store.pool(),
                            &card.id,
                        )
                        .await
                        {
                            card = reloaded;
                        }
                    }
                }
                conversations::collaboration_cards::CardKind::Ask => {
                    let companion_answer = if declined {
                        json!({ "__declined": true })
                    } else if let Some(answers) = input.get("answers").cloned() {
                        answers
                    } else {
                        json!([{
                            "questionId": "question-1",
                            "labels": [answer.unwrap_or_default()],
                        }])
                    };
                    let mut answered_live = false;
                    let answered_in_memory = if let Some(memory) = memory {
                        match memory
                            .answer_question(&question_id, from, companion_answer.clone())
                            .await
                        {
                            Ok(pending) => Some(pending),
                            Err(_) if question_id != card.id => memory
                                .answer_question(&card.id, from, companion_answer.clone())
                                .await
                                .ok(),
                            Err(_) => None,
                        }
                    } else {
                        None
                    };
                    let elicitation_response =
                        elicitation_response_from_card_answer(declined, &companion_answer);
                    if let Some(pending) = answered_in_memory {
                        answered_live = true;
                        if let Some(runtime) = &self.runtime
                            && let (Ok(connection_id), Ok(elicitation_id)) = (
                                Uuid::parse_str(&pending.scope.parent_connection_id),
                                Uuid::parse_str(&pending.id),
                            )
                        {
                            runtime
                                .emit_external(
                                    agents::AgentConnectionId::from(connection_id),
                                    Some(AgentSessionId::from(from)),
                                    AgentEvent::ElicitationResponded {
                                        elicitation_id: AgentElicitationId::from(elicitation_id),
                                        response: elicitation_response.clone(),
                                    },
                                )
                                .await;
                        }
                    } else if let Some(runtime) = &self.runtime
                        && let Ok(elicitation_id) = Uuid::parse_str(&question_id)
                        && let Some(connection_id) =
                            runtime.live_connection_id(AgentSessionId::from(from)).await
                        && runtime
                            .respond_elicitation(RespondAgentElicitationInput {
                                connection_id,
                                elicitation_id: AgentElicitationId::from(elicitation_id),
                                response: elicitation_response,
                            })
                            .await
                            .is_ok()
                    {
                        answered_live = true;
                    }
                    if !answered_live {
                        let _ = conversations::collaboration_cards::deliver_card_reply(
                            self.store.pool(),
                            &card.id,
                            None,
                            &delivery,
                        )
                        .await;
                        if let Ok(Some(reloaded)) = conversations::collaboration_cards::load_card(
                            self.store.pool(),
                            &card.id,
                        )
                        .await
                        {
                            card = reloaded;
                        }
                    }
                }
            }
        }
        self.emit_space_changed(&card.space_id, card.member_id.as_deref())
            .await;
        Ok(json!({ "card": card }))
    }

    pub(super) async fn sidebar_op(
        &self,
        op: &str,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let (value, changed_space) = sidebar::execute_sidebar_op(self.store.pool(), op, input)
            .await
            .map_err(host_error)?;
        if let Some(space_id) = changed_space {
            self.emit_space_changed(&space_id, None).await;
        }
        Ok(value)
    }

    pub(super) async fn space_memory_op(
        &self,
        op: &str,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let (value, changed) = member_memory::execute_space_memory_op(self.store.pool(), op, input)
            .await
            .map_err(host_error)?;
        if let Some((space_id, member_id)) = changed {
            self.emit_space_changed(&space_id, member_id.as_deref())
                .await;
        }
        Ok(value)
    }

    pub(super) async fn list_collection(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let limit = input.get("limit").and_then(Value::as_i64);
        let delivery = self.delivery.lock().expect("delivery").clone();
        let items = collaboration::list_space_collection_with(
            self.store.pool(),
            &space_id,
            None,
            limit,
            MessageAudience::User,
            &delivery,
        )
        .await
        .map_err(host_error)?;
        let collection_dir = if collaboration::is_synthetic_unassigned_space_id(&space_id) {
            None
        } else {
            Some(collaboration::collection_dir_display(
                &collaboration::space_collection_dir(&space_id),
            ))
        };
        Ok(json!({
            "items": items,
            "collectionDir": collection_dir,
            "collection_dir": collection_dir,
        }))
    }

    pub(super) async fn add_collection_item(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let operation_id = optional_text(input, &["operationId", "operation_id"])
            .and_then(|v| Uuid::parse_str(&v).ok())
            .unwrap_or_else(Uuid::new_v4);
        let delivery = self.delivery.lock().expect("delivery").clone();
        let item = collaboration::add_to_space_collection_with(
            self.store.pool(),
            collaboration::AddSpaceCollectionItem {
                caller_id: None,
                space_id: space_id.clone(),
                content: optional_text(input, &["content"]),
                source_path: optional_text(input, &["sourcePath", "source_path"]),
                base64_data: optional_text(input, &["base64Data", "base64_data"]),
                file_name: optional_text(input, &["fileName", "file_name", "name"]),
                note: optional_text(input, &["note"]),
                operation_id,
            },
            &delivery,
        )
        .await
        .map_err(host_error)?;
        self.emit_space_changed(&space_id, None).await;
        serde_json::to_value(item).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn read_collection_item(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let item_id = required_text(input, &["itemId", "item_id", "id"])?;
        let delivery = self.delivery.lock().expect("delivery").clone();
        let item = collaboration::read_space_collection_item_with(
            self.store.pool(),
            &space_id,
            &item_id,
            None,
            MessageAudience::User,
            &delivery,
        )
        .await
        .map_err(host_error)?;
        self.emit_space_changed(&space_id, None).await;
        serde_json::to_value(item).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn update_collection_item(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let item_id = required_text(input, &["itemId", "item_id", "id"])?;
        let note = text(input, &["note"]);
        let delivery = self.delivery.lock().expect("delivery").clone();
        let item = collaboration::update_space_collection_item_note_with(
            self.store.pool(),
            &space_id,
            &item_id,
            &note,
            MessageAudience::User,
            &delivery,
        )
        .await
        .map_err(host_error)?;
        self.emit_space_changed(&space_id, None).await;
        serde_json::to_value(item).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn remove_collection_item(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let item_id = required_text(input, &["itemId", "item_id", "id"])?;
        let delivery = self.delivery.lock().expect("delivery").clone();
        collaboration::remove_space_collection_item_with(
            self.store.pool(),
            &space_id,
            &item_id,
            &delivery,
        )
        .await
        .map_err(host_error)?;
        self.emit_space_changed(&space_id, None).await;
        Ok(json!({ "removed": true, "id": item_id }))
    }
}

pub(super) fn elicitation_response_from_card_answer(
    declined: bool,
    companion_answer: &Value,
) -> AgentElicitationResponse {
    if declined {
        return AgentElicitationResponse::Decline;
    }
    let content = if let Some(items) = companion_answer.as_array() {
        let mut map = serde_json::Map::new();
        map.insert("answers".to_string(), Value::Array(items.clone()));
        for item in items {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let Some(qid) = obj
                .get("questionId")
                .or_else(|| obj.get("question_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if let Some(custom_field) = obj
                .get("customFieldName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && let Some(custom_text) = obj
                    .get("customText")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                map.insert(
                    custom_field.to_string(),
                    Value::String(custom_text.to_string()),
                );
            }
            if let Some(selected) = obj.get("selected").and_then(Value::as_array) {
                let multi_select = obj
                    .get("multiSelect")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if multi_select {
                    map.insert(qid.to_string(), Value::Array(selected.clone()));
                } else if let Some(first) = selected.first() {
                    map.insert(qid.to_string(), first.clone());
                }
                continue;
            }
            if let Some(labels) = obj.get("labels").and_then(Value::as_array) {
                let multi_select = obj
                    .get("multiSelect")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if multi_select || labels.len() > 1 {
                    map.insert(qid.to_string(), Value::Array(labels.clone()));
                } else if let Some(first) = labels.first() {
                    map.insert(qid.to_string(), first.clone());
                }
            }
        }
        Value::Object(map)
    } else {
        companion_answer.clone()
    };
    AgentElicitationResponse::Accept { content }
}
