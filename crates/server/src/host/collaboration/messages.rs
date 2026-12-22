use conversations::{
    collaboration::{self, MessageAudience},
    collaboration_sidebar as sidebar,
};
use plugins::CollaborationHostError;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    HostCollaborationHost,
    helpers::{host_error, optional_text, required_text, required_uuid, string_list, text, truthy},
};
use crate::host::events::{
    COLLABORATION_RECEIPTS_CHANGED_EVENT, COLLABORATION_SPACE_CHANGED_EVENT,
};

impl HostCollaborationHost {
    pub(super) async fn list_messages(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let limit = input.get("limit").and_then(Value::as_i64);
        if space_id.starts_with("direct:") {
            return self.list_direct_messages(&space_id, input, limit).await;
        }
        let latest = truthy(input, &["latest"]);
        let before_seq = input
            .get("beforeSeq")
            .or_else(|| input.get("before_seq"))
            .and_then(Value::as_i64);
        let since_seq = if latest || before_seq.is_some() {
            None
        } else {
            input
                .get("sinceSeq")
                .or_else(|| input.get("since_seq"))
                .and_then(Value::as_i64)
        };
        let window = collaboration::list_space_messages_window(
            self.store.pool(),
            &space_id,
            since_seq,
            before_seq,
            latest,
            limit,
            MessageAudience::User,
        )
        .await
        .map_err(host_error)?;
        let scheduled = collaboration::list_space_scheduled_messages(self.store.pool(), &space_id)
            .await
            .unwrap_or_default();
        let cards = conversations::collaboration_cards::list_cards(
            self.store.pool(),
            Some(&space_id),
            false,
        )
        .await
        .unwrap_or_default();
        Ok(json!({
            "messages": window.messages,
            "scheduled": scheduled,
            "cards": cards,
            "hasMoreBefore": window.has_more_before,
            "oldestSeq": window.oldest_seq,
        }))
    }

    pub(super) async fn list_scheduled_messages(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let scheduled = collaboration::list_space_scheduled_messages(self.store.pool(), &space_id)
            .await
            .map_err(host_error)?;
        Ok(json!({ "scheduled": scheduled }))
    }

    pub(super) async fn cancel_scheduled_message(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let id = required_text(input, &["id", "messageId", "message_id"])?;
        let cancelled =
            collaboration::cancel_space_scheduled_message(self.store.pool(), &space_id, &id)
                .await
                .map_err(host_error)?;
        self.emit_space_changed(&space_id, None).await;
        Ok(json!({ "cancelled": cancelled }))
    }

    pub(super) async fn update_scheduled_message(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let id = required_text(input, &["id", "messageId", "message_id"])?;
        let content = optional_text(input, &["content"]);
        let delay_seconds = input
            .get("delaySeconds")
            .or_else(|| input.get("delay_seconds"))
            .and_then(Value::as_i64);
        let updated = collaboration::update_space_scheduled_message(
            self.store.pool(),
            &space_id,
            &id,
            content.as_deref(),
            delay_seconds,
        )
        .await
        .map_err(host_error)?;
        self.emit_space_changed(&space_id, None).await;
        Ok(json!({ "scheduled": updated }))
    }

    /// `space.listMessages` for `direct:<id>`: the member's DM conversation,
    /// in the group message shape. `seq` = conversation event ordinal (pre-cutover)
    /// or `collaboration_space_messages.seq` (post-cutover).
    async fn list_direct_messages(
        &self,
        thread_id: &str,
        input: &Value,
        limit: Option<i64>,
    ) -> Result<Value, CollaborationHostError> {
        let (conversation, member) = sidebar::dm_conversation(self.store.pool(), thread_id)
            .await
            .map_err(host_error)?
            .ok_or_else(|| CollaborationHostError::new("not_found", "direct thread not found"))?;
        let is_latest = truthy(input, &["latest"]);
        let before_seq = input
            .get("beforeSeq")
            .or_else(|| input.get("before_seq"))
            .and_then(Value::as_i64);
        let before_id = optional_text(input, &["beforeId", "before_id"]);
        let since = if is_latest || before_seq.is_some() {
            None
        } else {
            input
                .get("sinceSeq")
                .or_else(|| input.get("since_seq"))
                .and_then(Value::as_i64)
        };
        let effective_limit = if is_latest || before_seq.is_some() {
            Some(limit.unwrap_or(200))
        } else {
            limit
        };
        let dm_window = sidebar::list_dm_messages_window(
            self.store.pool(),
            conversation,
            since,
            before_seq,
            before_id.as_deref(),
            effective_limit,
        )
        .await
        .map_err(host_error)?;
        let has_more_before = dm_window.has_more_before;
        let oldest_seq = dm_window.oldest_seq;
        let messages = dm_window.messages;
        let message_ids: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
        let receipts_by_msg =
            collaboration::list_message_receipts_batch(self.store.pool(), &message_ids)
                .await
                .unwrap_or_default();
        let mut messages = messages
            .into_iter()
            .map(|message| {
                let from_user = message.origin == "user";
                let receipts_val = if let Some(real) = receipts_by_msg.get(&message.id)
                    && !real.is_empty()
                {
                    serde_json::to_value(real).unwrap_or_else(|_| json!([]))
                } else if from_user {
                    json!([{
                        "delivered": message.delivered.as_deref().unwrap_or("dispatched"),
                    }])
                } else {
                    json!([])
                };
                let mut envelope = json!({
                    "id": message.id,
                    "sender": if from_user { "Person" } else { member.name.as_str() },
                    "to": [if from_user { member.name.as_str() } else { "Person" }],
                    "content": message.text,
                    "published": message.created_at,
                });
                if !from_user {
                    envelope["conversation_id"] = json!(member.conversation_id);
                }
                if let Some(sent) = message.cross_chat_sent_to.filter(|value| !value.is_null()) {
                    envelope["crossChatSentTo"] = sent;
                }
                if let Some(received) = message
                    .cross_chat_received_from
                    .filter(|value| !value.is_null())
                {
                    envelope["crossChatReceivedFrom"] = received;
                }
                if let Some(provision) = message.provision_activity.filter(|value| !value.is_null())
                {
                    envelope["provisionActivity"] = provision;
                }
                let mut item = json!({
                    "id": message.id,
                    "seq": message.seq,
                    "origin": message.origin,
                    "in_reply_to": Value::Null,
                    "operationId": message.operation_id,
                    "operation_id": message.operation_id,
                    "receipts": receipts_val,
                    "envelope": envelope,
                });
                if let Some(turn_id) = &message.turn_id
                    && let Some(obj) = item.as_object_mut()
                {
                    obj.insert("turnId".to_string(), json!(turn_id));
                    obj.insert("turn_id".to_string(), json!(turn_id));
                }
                if let Some(streaming) = message.streaming
                    && let Some(obj) = item.as_object_mut()
                {
                    obj.insert("streaming".to_string(), json!(streaming));
                }
                item
            })
            .collect::<Vec<_>>();
        collaboration::attach_reactions_to_json_messages(
            self.store.pool(),
            thread_id,
            &mut messages,
        )
        .await
        .map_err(host_error)?;
        let cards = conversations::collaboration_cards::list_cards(
            self.store.pool(),
            Some(thread_id),
            false,
        )
        .await
        .unwrap_or_default();
        Ok(json!({
            "messages": messages,
            "scheduled": [],
            "cards": cards,
            "conversationId": member.conversation_id,
            "hasMoreBefore": has_more_before,
            "oldestSeq": oldest_seq,
        }))
    }

    /// `space.post` / `space.submit` for `direct:<id>`: persists into
    /// `collaboration_space_messages` + `collaboration_space_deliveries`
    /// and dispatches via `deliver_pending` (same path as group chats).
    async fn post_direct(
        &self,
        thread_id: &str,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let operation_id = required_uuid(input, &["operationId", "operation_id"])?;
        let delivery = self.delivery.lock().expect("delivery").clone();
        let (posted, _workspace_id, member, unresolved) =
            collaboration::post_direct_message_with_mentions(
                self.store.pool(),
                collaboration::PostDirectMessage {
                    thread_id: thread_id.to_string(),
                    content: text(input, &["content"]),
                    summary: optional_text(input, &["summary"]),
                    in_reply_to: optional_text(input, &["inReplyTo", "in_reply_to"]),
                    operation_id,
                },
                string_list(input, &["to"]),
                &delivery,
            )
            .await
            .map_err(host_error)?;

        let real_receipts =
            collaboration::list_message_receipts(self.store.pool(), &posted.message_id)
                .await
                .map_err(host_error)?;
        self.events.emit(
            COLLABORATION_RECEIPTS_CHANGED_EVENT,
            json!({ "spaceId": thread_id, "messageId": posted.message_id, "receipts": real_receipts }),
        );
        self.emit_space_changed(thread_id, Some(&member.member_id))
            .await;

        let direct_delivery = posted
            .receipts
            .iter()
            .find(|r| r.conversation_id.to_string() == member.conversation_id);
        let turn_id = real_receipts
            .iter()
            .find(|r| r.conversation_id == member.conversation_id)
            .and_then(|r| r.turn_id.clone());
        Ok(json!({
            "threadId": thread_id,
            "conversationId": member.conversation_id,
            "memberId": member.member_id,
            "delivered": direct_delivery.map(|r| r.delivered.as_str()).unwrap_or("queued"),
            "inputId": direct_delivery.and_then(|r| r.input_id),
            "turnId": turn_id,
            "messageId": posted.message_id,
            "message_id": posted.message_id,
            "seq": posted.seq,
            "receipts": real_receipts,
            "deliveries": posted.receipts,
            "unresolvedMentions": unresolved,
        }))
    }

    pub(super) async fn post(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        if space_id.starts_with("direct:") {
            return self.post_direct(&space_id, input).await;
        }
        let delay_seconds = input
            .get("delaySeconds")
            .or_else(|| input.get("delay_seconds"))
            .and_then(Value::as_i64);
        let delivery = self.delivery.lock().expect("delivery").clone();
        let posted = collaboration::post_to_space_delayed_with(
            self.store.pool(),
            collaboration::PostToSpace {
                caller_id: None,
                space_id: space_id.clone(),
                content: text(input, &["content"]),
                summary: optional_text(input, &["summary"]),
                to: string_list(input, &["to"]),
                in_reply_to: optional_text(input, &["inReplyTo", "in_reply_to"]),
                operation_id: required_uuid(input, &["operationId", "operation_id"])?,
            },
            delay_seconds,
            &delivery,
        )
        .await
        .map_err(host_error)?;
        let workspace_id = collaboration::space_workspace_id(self.store.pool(), &space_id)
            .await
            .map_err(host_error)?;
        let evt = collaboration::latest_space_changed_event(
            self.store.pool(),
            workspace_id,
            &space_id,
            None,
        )
        .await;
        self.events.emit(COLLABORATION_SPACE_CHANGED_EVENT, evt);
        serde_json::to_value(posted).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn react(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let message_id = required_text(input, &["messageId", "message_id", "id"])?;
        let emoji = required_text(input, &["emoji"])?;
        if let Some(actor) = optional_text(input, &["actor"])
            && !actor.eq_ignore_ascii_case(collaboration::SPACE_REACTION_USER_ACTOR)
        {
            return Err(CollaborationHostError::new(
                "permission_denied",
                "host space.react can only act as the user",
            ));
        }
        let reactions = collaboration::toggle_space_reaction(
            self.store.pool(),
            &space_id,
            &message_id,
            collaboration::SPACE_REACTION_USER_ACTOR,
            &emoji,
        )
        .await
        .map_err(host_error)?;
        self.emit_space_changed(&space_id, None).await;
        Ok(json!({ "reactions": reactions }))
    }

    /// User submit: post into a group thread and return the per-member
    /// receipts (`queued` / `processing` / `replied` / `passed` /
    /// `timed_out` / `cancelled`, plus projected `failed`).
    pub(super) async fn submit(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let space_id = optional_text(input, &["threadId", "thread_id"])
            .map(Ok)
            .unwrap_or_else(|| required_text(input, &["spaceId", "space_id"]))?;
        let mut forwarded = input.clone();
        if let Some(object) = forwarded.as_object_mut() {
            object.insert("spaceId".to_string(), json!(space_id));
        }
        if space_id.starts_with("direct:") {
            return self.post_direct(&space_id, &forwarded).await;
        }
        let posted = self.post(&forwarded).await?;
        let message_id = posted
            .get("message_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let receipts = collaboration::list_message_receipts(self.store.pool(), &message_id)
            .await
            .map_err(host_error)?;
        self.events.emit(
            COLLABORATION_RECEIPTS_CHANGED_EVENT,
            json!({ "spaceId": space_id, "messageId": message_id, "receipts": receipts }),
        );
        Ok(json!({
            "messageId": message_id,
            "seq": posted.get("seq").cloned().unwrap_or(Value::Null),
            "receipts": receipts,
            "deliveries": posted.get("receipts").cloned().unwrap_or(Value::Null),
        }))
    }

    pub(super) async fn list_events(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let space_id = optional_text(input, &["threadId", "thread_id"])
            .map(Ok)
            .unwrap_or_else(|| required_text(input, &["spaceId", "space_id"]))?;
        let caller_id = optional_text(input, &["callerId", "caller_id", "conversationId"])
            .and_then(|raw| Uuid::parse_str(&raw).ok());
        let after_seq = input
            .get("afterSeq")
            .or_else(|| input.get("after_seq"))
            .and_then(Value::as_i64);
        let limit = input.get("limit").and_then(Value::as_i64);
        let res = collaboration::list_space_events(
            self.store.pool(),
            &space_id,
            caller_id,
            after_seq,
            limit,
        )
        .await
        .map_err(host_error)?;
        serde_json::to_value(res).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn receipts(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let message_id = required_text(input, &["messageId", "message_id"])?;
        let receipts = collaboration::list_message_receipts(self.store.pool(), &message_id)
            .await
            .map_err(host_error)?;
        Ok(json!({ "messageId": message_id, "receipts": receipts }))
    }

    pub(super) async fn cancel_turn(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let message_id = optional_text(input, &["messageId", "message_id"]);
        let turn_id = optional_text(input, &["turnId", "turn_id"]);
        let caller_id = optional_text(input, &["callerId", "caller_id", "conversationId"])
            .and_then(|raw| Uuid::parse_str(&raw).ok());
        let delivery = self.delivery.lock().expect("delivery").clone();
        let cancelled = collaboration::cancel_space_turn_with(
            self.store.pool(),
            &space_id,
            message_id.as_deref(),
            turn_id.as_deref(),
            caller_id,
            &delivery,
        )
        .await
        .map_err(host_error)?;
        self.emit_space_changed(&space_id, None).await;
        Ok(json!({
            "spaceId": space_id,
            "cancelled": cancelled,
        }))
    }

    pub(super) async fn wake_preview(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = optional_text(input, &["threadId", "thread_id"])
            .map(Ok)
            .unwrap_or_else(|| required_text(input, &["spaceId", "space_id"]))?;
        let preview = collaboration::preview_space_wake(
            self.store.pool(),
            &space_id,
            None,
            &text(input, &["content"]),
            &string_list(input, &["to"]),
        )
        .await
        .map_err(host_error)?;
        serde_json::to_value(preview).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn warmup(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let space_id = optional_text(input, &["threadId", "thread_id"])
            .map(Ok)
            .unwrap_or_else(|| required_text(input, &["spaceId", "space_id"]))?;
        if space_id.starts_with("direct:") {
            return Ok(json!({ "skipped": true }));
        }
        let warmer = self.warmup.lock().expect("warmup").clone();
        let hot_groups = self.hot_groups.lock().expect("hot groups").clone();
        match collaboration::warmup_space_members(
            self.store.pool(),
            &space_id,
            &text(input, &["content"]),
            &string_list(input, &["to"]),
            warmer.as_deref(),
            hot_groups.as_deref(),
        )
        .await
        {
            Ok(result) => serde_json::to_value(result).map_err(|error| {
                CollaborationHostError::new("conversation_control_failed", error.to_string())
            }),
            Err(error) => {
                tracing::warn!(%error, space_id, "space warmup failed");
                Ok(json!({ "ok": false }))
            }
        }
    }
}
