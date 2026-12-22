//! Host-owned IM outbound: one publisher seam for desktop and dimo-server.

use std::{
    collections::HashMap,
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex as StdMutex, OnceLock},
    time::{Duration, Instant},
};

use agents::conversation::{ConversationEvent, ConversationEventEnvelope};
use api_types::bot_v2::{ConnectorBindingKind, ConnectorOwnerKind};
use async_trait::async_trait;
use chrono::Utc;
use conversations::ConversationEventPublisher;
use db::models::{
    bot_v2::{BotConnectorBindingDb, ConnectorAccountDb, ensure_bot_v2_schema},
    conversation_event::ConversationEventRecord,
    pulse::{SqlitePulseStore, ensure_pulse_schema},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use services::{
    services::chat_delivery::{
        ImLang, build_conversation_rich, conversation_event_key, deliver_rich, load_channel_tokens,
        post_event_webhooks, should_send,
    },
    vault::{CredentialVault, PlatformCredentialVault},
};
use sqlx::SqlitePool;
use tokio::sync::{RwLock, mpsc};
use utils::secret_scanner::SecretScanner;
use uuid::Uuid;

const SETTINGS_SECTION: &str = "chat_channels";
const STORE_CACHE_TTL: Duration = Duration::from_secs(2);
const DELIVERY_QUEUE_CAPACITY: usize = 256;
pub(crate) const DEFAULT_ACK_EMOJI: &str = "👀";

#[derive(Clone)]
struct CachedStore {
    path: PathBuf,
    loaded_at: Instant,
    store: ChatChannelStore,
}

static STORE_CACHE: OnceLock<RwLock<Option<CachedStore>>> = OnceLock::new();

fn store_cache() -> &'static RwLock<Option<CachedStore>> {
    STORE_CACHE.get_or_init(|| RwLock::new(None))
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct ChatChannelRecord {
    id: String,
    kind: String,
    enabled: bool,
    #[serde(default)]
    config: Value,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct EventWebhook {
    url: String,
    #[serde(default)]
    enabled: bool,
}

fn default_event_filter() -> Vec<String> {
    services::services::chat_delivery::DEFAULT_CHAT_EVENTS
        .iter()
        .map(|event| (*event).to_string())
        .collect()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ChatChannelStore {
    #[serde(default)]
    channels: Vec<ChatChannelRecord>,
    #[serde(default = "default_event_filter")]
    event_filter: Vec<String>,
    #[serde(default)]
    include_prompt_text: bool,
    #[serde(default)]
    event_webhooks: Vec<EventWebhook>,
    #[serde(default)]
    message_language: String,
}

impl ChatChannelStore {
    fn has_active_targets(&self) -> bool {
        !self.event_filter.is_empty()
            && (self.channels.iter().any(|c| c.enabled)
                || self.event_webhooks.iter().any(|w| w.enabled))
    }
}

impl Default for ChatChannelStore {
    fn default() -> Self {
        Self {
            channels: Vec::new(),
            event_filter: default_event_filter(),
            include_prompt_text: false,
            event_webhooks: Vec::new(),
            message_language: String::new(),
        }
    }
}

struct DeliveryJob {
    envelope: ConversationEventEnvelope,
    event_key: &'static str,
    store: ChatChannelStore,
}

pub struct ChatDeliveryPublisher {
    inner: Arc<dyn ConversationEventPublisher>,
    tx: OnceLock<mpsc::Sender<DeliveryJob>>,
}

impl ChatDeliveryPublisher {
    pub fn new(inner: Arc<dyn ConversationEventPublisher>) -> Self {
        Self {
            inner,
            tx: OnceLock::new(),
        }
    }

    fn sender(&self) -> &mpsc::Sender<DeliveryJob> {
        self.tx.get_or_init(|| {
            let (tx, mut rx) = mpsc::channel::<DeliveryJob>(DELIVERY_QUEUE_CAPACITY);
            tokio::spawn(async move {
                while let Some(job) = rx.recv().await {
                    deliver_conversation_event(&job.envelope, job.event_key, &job.store).await;
                }
            });
            tx
        })
    }

    fn enqueue_record_with_store(
        &self,
        record: &ConversationEventRecord,
        store: &ChatChannelStore,
    ) {
        let Ok(event) = serde_json::from_str::<ConversationEvent>(&record.normalized_json) else {
            return;
        };
        let Some(event_key) = conversation_event_key(&event) else {
            return;
        };
        if !store
            .event_filter
            .iter()
            .any(|enabled| enabled == event_key)
        {
            return;
        }
        let envelope = ConversationEventEnvelope {
            id: record.id,
            conversation_id: record.conversation_id,
            turn_id: record.turn_id,
            sequence: record.sequence,
            source: record.source.clone(),
            event,
            created_at: record.created_at,
        };
        let job = DeliveryJob {
            envelope,
            event_key,
            store: store.clone(),
        };
        if let Err(mpsc::error::TrySendError::Full(_)) = self.sender().try_send(job) {
            tracing::warn!(
                conversation_id = %record.conversation_id,
                event_key,
                "Chat delivery queue full; dropping IM/webhook notification"
            );
        }
    }

    async fn enqueue_record(&self, record: &ConversationEventRecord) {
        let Ok(store) = load_store_cached().await else {
            return;
        };
        if !store.has_active_targets() {
            return;
        }
        self.enqueue_record_with_store(record, &store);
    }
}

#[async_trait]
impl ConversationEventPublisher for ChatDeliveryPublisher {
    async fn publish(&self, record: &ConversationEventRecord) {
        self.inner.publish(record).await;
        self.enqueue_record(record).await;
    }

    async fn publish_batch(&self, records: &[ConversationEventRecord]) {
        self.inner.publish_batch(records).await;
        if records.is_empty() {
            return;
        }
        let Ok(store) = load_store_cached().await else {
            return;
        };
        if !store.has_active_targets() {
            return;
        }
        for record in records {
            self.enqueue_record_with_store(record, &store);
        }
    }

    async fn publish_unpersisted(&self, record: &ConversationEventRecord) {
        self.inner.publish_unpersisted(record).await;
    }

    async fn publish_reset(&self, conversation_id: uuid::Uuid, last_sequence: i64) {
        self.inner
            .publish_reset(conversation_id, last_sequence)
            .await;
    }

    async fn flush_conversation(&self, conversation_id: uuid::Uuid) {
        self.inner.flush_conversation(conversation_id).await;
    }

    async fn publish_session_workspace_switched(
        &self,
        payload: conversations::SessionWorkspaceSwitched,
    ) {
        self.inner
            .publish_session_workspace_switched(payload)
            .await;
    }

    fn subscribe_conversation_wakes(
        &self,
    ) -> Option<tokio::sync::broadcast::Receiver<uuid::Uuid>> {
        self.inner.subscribe_conversation_wakes()
    }
}

pub async fn notify_conversation_event(envelope: &ConversationEventEnvelope) {
    let Ok(store) = load_store_cached().await else {
        return;
    };
    notify_conversation_event_with_store(envelope, &store).await;
}

async fn notify_conversation_event_with_store(
    envelope: &ConversationEventEnvelope,
    store: &ChatChannelStore,
) {
    if !store.has_active_targets() {
        return;
    }
    let Some(event) = conversation_event_key(&envelope.event) else {
        return;
    };
    if !store.event_filter.iter().any(|enabled| enabled == event) {
        return;
    }
    deliver_conversation_event(envelope, event, store).await;
}

async fn deliver_conversation_event(
    envelope: &ConversationEventEnvelope,
    event: &str,
    store: &ChatChannelStore,
) {
    let ids: Vec<String> = store
        .channels
        .iter()
        .map(|channel| channel.id.clone())
        .collect();
    let tokens = load_channel_tokens(&ids).await;
    let lang = ImLang::parse(&store.message_language);
    let mut msg = build_conversation_rich(&envelope.event, store.include_prompt_text, lang)
        .with_field("Conversation", envelope.conversation_id.to_string());
    if let Some(turn_id) = envelope.turn_id {
        msg = msg.with_field("Turn", turn_id.to_string());
    }
    let hooks: Vec<(String, bool)> = store
        .event_webhooks
        .iter()
        .map(|hook| (hook.url.clone(), hook.enabled))
        .collect();
    post_event_webhooks(&hooks, event, &msg.to_plain()).await;

    for channel in store.channels.iter().filter(|channel| channel.enabled) {
        if !should_send(&channel.id, event, msg.level) {
            continue;
        }
        let token = tokens.get(&channel.id).map(String::as_str);
        if let Err(error) =
            deliver_rich(&channel.id, &channel.kind, &channel.config, token, &msg).await
        {
            let known: Vec<&str> = token.into_iter().collect();
            let redacted = redact_im_error(&error.to_string(), &known);
            tracing::warn!(
                channel_id = %channel.id,
                kind = %channel.kind,
                error = %redacted,
                "Failed to send chat channel notification"
            );
        }
    }
}

pub async fn chat_event_webhooks() -> Result<Value, String> {
    let store = load_store().await?;
    serde_json::to_value(store.event_webhooks).map_err(|error| error.to_string())
}

pub async fn set_chat_event_webhooks(webhooks: Value) -> Result<Value, String> {
    let cleaned = webhooks
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|hook| {
            let url = hook.get("url")?.as_str()?.trim().to_string();
            if url.starts_with("http://") || url.starts_with("https://") {
                Some(EventWebhook {
                    url,
                    enabled: hook.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                })
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let mut store = load_store().await?;
    store.event_webhooks = cleaned;
    save_store(&store).await?;
    serde_json::to_value(store.event_webhooks).map_err(|error| error.to_string())
}

pub async fn chat_message_language() -> Result<String, String> {
    let lang = load_store().await?.message_language;
    Ok(if lang.trim().is_empty() {
        "en".to_string()
    } else {
        lang
    })
}

pub async fn set_chat_message_language(language: String) -> Result<String, String> {
    let language = match language.as_str() {
        "zh-CN" | "zh" | "zh-cn" => "zh-CN".to_string(),
        _ => "en".to_string(),
    };
    let mut store = load_store().await?;
    store.message_language = language.clone();
    save_store(&store).await?;
    Ok(language)
}

async fn load_store_cached() -> Result<ChatChannelStore, String> {
    let path = utils::assets::settings_path();
    let now = Instant::now();
    {
        let guard = store_cache().read().await;
        if let Some(cached) = guard.as_ref()
            && cached.path == path
            && now.duration_since(cached.loaded_at) < STORE_CACHE_TTL
        {
            return Ok(cached.store.clone());
        }
    }
    let store = load_store().await?;
    let mut guard = store_cache().write().await;
    *guard = Some(CachedStore {
        path,
        loaded_at: Instant::now(),
        store: store.clone(),
    });
    Ok(store)
}

async fn load_store() -> Result<ChatChannelStore, String> {
    let path = utils::assets::settings_path();
    match services::services::settings_store::read_section(&path, SETTINGS_SECTION)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(store) => Ok(store),
        None => Ok(ChatChannelStore::default()),
    }
}

async fn save_store(store: &ChatChannelStore) -> Result<(), String> {
    let path = utils::assets::settings_path();
    let value = serde_json::to_value(store).map_err(|error| error.to_string())?;
    services::services::settings_store::write_section(&path, SETTINGS_SECTION, &value)
        .await
        .map_err(|error| error.to_string())?;
    let mut guard = store_cache().write().await;
    *guard = Some(CachedStore {
        path,
        loaded_at: Instant::now(),
        store: store.clone(),
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Bot v2 Bidirectional IM Outbound, Ack Reactions, Vault Credentials & NeedsYou
// ---------------------------------------------------------------------------

/// Supported bidirectional IM platforms (ADR-0095).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImPlatform {
    Feishu,
    Telegram,
    Qq,
    WeCom,
    Slack,
}

impl ImPlatform {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "feishu" | "lark" => Some(Self::Feishu),
            "telegram" | "tg" => Some(Self::Telegram),
            "qq" | "onebot" | "onebot11" => Some(Self::Qq),
            "wecom" | "weixin" | "wxwork" | "qywx" | "wechat_work" => Some(Self::WeCom),
            "slack" => Some(Self::Slack),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Feishu => "feishu",
            Self::Telegram => "telegram",
            Self::Qq => "qq",
            Self::WeCom => "wecom",
            Self::Slack => "slack",
        }
    }
}

/// Secret-safe credential bundle resolved from Host `CredentialVault` / connector account.
///
/// Custom `Debug` omits all raw secret material so accidental logging never leaks tokens.
#[derive(Clone, Default)]
pub struct ImChannelCredentials {
    pub token: Option<String>,
    pub app_id: Option<String>,
    pub app_secret: Option<String>,
    pub base_url: Option<String>,
    pub webhook_url: Option<String>,
}

impl fmt::Debug for ImChannelCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImChannelCredentials")
            .field(
                "has_token",
                &self.token.as_deref().is_some_and(|s| !s.is_empty()),
            )
            .field("app_id", &self.app_id)
            .field(
                "has_app_secret",
                &self.app_secret.as_deref().is_some_and(|s| !s.is_empty()),
            )
            .field("base_url", &self.base_url)
            .field(
                "has_webhook_url",
                &self.webhook_url.as_deref().is_some_and(|s| !s.is_empty()),
            )
            .finish()
    }
}

impl ImChannelCredentials {
    /// Returns all known non-empty secret substrings for [`SecretScanner::redact_text`].
    pub fn known_secrets(&self) -> Vec<&str> {
        let mut secrets = Vec::new();
        if let Some(tok) = self
            .token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            secrets.push(tok);
        }
        if let Some(sec) = self
            .app_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            secrets.push(sec);
        }
        if let Some(url) = self
            .webhook_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some((_, query_key)) = url.split_once("key=") {
                let key_part = query_key.split('&').next().unwrap_or("");
                if !key_part.is_empty() {
                    secrets.push(key_part);
                }
            }
            secrets.push(url);
        }
        secrets
    }
}

/// Redacts all known credentials and regex-detected secret patterns from error messages.
pub fn redact_im_error(raw: &str, known_secrets: &[&str]) -> String {
    SecretScanner::redact_text(raw, known_secrets)
}

static IM_VAULT_OVERRIDE: OnceLock<RwLock<Option<Arc<dyn CredentialVault>>>> = OnceLock::new();

fn im_vault_slot() -> &'static RwLock<Option<Arc<dyn CredentialVault>>> {
    IM_VAULT_OVERRIDE.get_or_init(|| RwLock::new(None))
}

/// Registers the Host [`CredentialVault`] for IM inbound/outbox credential resolution.
///
/// Integration hook for `W4-A` host composition.
#[allow(dead_code)]
pub async fn set_im_credential_vault(vault: Arc<dyn CredentialVault>) {
    let mut guard = im_vault_slot().write().await;
    *guard = Some(vault);
}

/// Returns the registered Host [`CredentialVault`], opening [`PlatformCredentialVault::open_default`]
/// lazily if none was explicitly registered yet.
pub async fn default_im_credential_vault() -> Option<Arc<dyn CredentialVault>> {
    {
        let guard = im_vault_slot().read().await;
        if let Some(vault) = guard.as_ref() {
            return Some(Arc::clone(vault));
        }
    }
    match PlatformCredentialVault::open_default().await {
        Ok(vault) => {
            let shared: Arc<dyn CredentialVault> = Arc::new(vault);
            let mut guard = im_vault_slot().write().await;
            if let Some(existing) = guard.as_ref() {
                return Some(Arc::clone(existing));
            }
            *guard = Some(Arc::clone(&shared));
            Some(shared)
        }
        Err(err) => {
            tracing::debug!(error = %err, "default IM credential vault unavailable");
            None
        }
    }
}

fn json_non_empty_str<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(val) = obj.get(*key).and_then(Value::as_str) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn apply_raw_vault_secret(
    creds: &mut ImChannelCredentials,
    raw_secret: &str,
    platform_hint: Option<ImPlatform>,
) {
    let trimmed = raw_secret.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
        && parsed.is_object()
    {
        if let Some(tok) = json_non_empty_str(
            &parsed,
            &[
                "botToken",
                "bot_token",
                "token",
                "accessToken",
                "access_token",
                "webhookKey",
                "webhook_key",
                "corpSecret",
                "corp_secret",
                "secret",
            ],
        ) {
            creds.token = Some(tok.to_string());
        }
        if let Some(app_id) = json_non_empty_str(&parsed, &["appId", "app_id", "corpId", "corp_id"])
        {
            creds.app_id = Some(app_id.to_string());
        }
        if let Some(app_secret) =
            json_non_empty_str(&parsed, &["appSecret", "app_secret", "clientSecret"])
        {
            creds.app_secret = Some(app_secret.to_string());
        }
        if let Some(base_url) = json_non_empty_str(&parsed, &["baseUrl", "base_url", "apiBase"]) {
            creds.base_url = Some(base_url.to_string());
        }
        if let Some(webhook_url) = json_non_empty_str(&parsed, &["webhookUrl", "webhook_url"]) {
            creds.webhook_url = Some(webhook_url.to_string());
        }
        return;
    }

    match platform_hint {
        Some(ImPlatform::Feishu) if creds.app_id.is_some() && creds.app_secret.is_none() => {
            creds.app_secret = Some(trimmed.to_string());
        }
        _ => {
            creds.token = Some(trimmed.to_string());
        }
    }
}

/// Resolves IM platform credentials from Host [`CredentialVault`] via `connector_accounts`,
/// falling back to legacy channel token storage and non-secret config metadata.
pub async fn resolve_im_credentials(
    pool: &SqlitePool,
    vault: Option<&dyn CredentialVault>,
    account_id: Option<&str>,
    channel_id: Option<&str>,
    platform_hint: Option<ImPlatform>,
    config: &Value,
) -> ImChannelCredentials {
    let mut creds = ImChannelCredentials {
        token: None,
        app_id: json_non_empty_str(config, &["appId", "app_id", "corpId", "corp_id"])
            .map(ToOwned::to_owned),
        app_secret: None,
        base_url: json_non_empty_str(config, &["baseUrl", "base_url", "apiBase", "api_base"])
            .map(ToOwned::to_owned),
        webhook_url: json_non_empty_str(config, &["webhookUrl", "webhook_url"])
            .map(ToOwned::to_owned),
    };

    if let Some(aid) = account_id.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(Some(account)) = ConnectorAccountDb::get_by_id(pool, aid).await
    {
        let resolved_platform = platform_hint.or_else(|| ImPlatform::parse(&account.provider));
        let raw_secret = if let Some(v) = vault {
            v.get_secret(&account.vault_key).await.ok().flatten()
        } else if let Some(v) = default_im_credential_vault().await {
            v.get_secret(&account.vault_key).await.ok().flatten()
        } else {
            None
        };
        if let Some(secret) = raw_secret {
            apply_raw_vault_secret(&mut creds, &secret, resolved_platform);
        }
    }

    if creds.token.is_none()
        && creds.app_secret.is_none()
        && let Some(cid) = channel_id.map(str::trim).filter(|s| !s.is_empty())
    {
        let tokens = load_channel_tokens(&[cid.to_string()]).await;
        if let Some(tok) = tokens.get(cid).map(String::as_str).map(str::trim)
            && !tok.is_empty()
        {
            apply_raw_vault_secret(&mut creds, tok, platform_hint);
        }
    }

    // Legacy fallback if credentials were still provided in channel runtime config.
    if creds.token.is_none()
        && let Some(tok) = json_non_empty_str(
            config,
            &[
                "bot_token",
                "botToken",
                "access_token",
                "accessToken",
                "webhook_key",
                "webhookKey",
            ],
        )
    {
        creds.token = Some(tok.to_string());
    }
    if creds.app_secret.is_none()
        && let Some(sec) = json_non_empty_str(config, &["app_secret", "appSecret"])
    {
        creds.app_secret = Some(sec.to_string());
    }

    creds
}

/// Request to attach an immediate acknowledgement reaction (`👀`) to an inbound IM message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImAckRequest {
    pub platform: ImPlatform,
    pub channel_id: String,
    pub chat_id: String,
    pub message_id: Option<String>,
    pub thread_id: Option<String>,
    pub emoji: String,
}

impl ImAckRequest {
    pub fn eyes(
        platform: ImPlatform,
        channel_id: impl Into<String>,
        chat_id: impl Into<String>,
        message_id: Option<String>,
        thread_id: Option<String>,
    ) -> Self {
        Self {
            platform,
            channel_id: channel_id.into(),
            chat_id: chat_id.into(),
            message_id,
            thread_id,
            emoji: DEFAULT_ACK_EMOJI.to_string(),
        }
    }
}

/// Handle representing an active in-progress ack reaction so final reply delivery can clear it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImAckHandle {
    pub platform: ImPlatform,
    pub channel_id: String,
    pub chat_id: String,
    pub message_id: String,
    #[serde(default)]
    pub reaction_id: Option<String>,
    pub emoji: String,
}

const MAX_PENDING_ACKS: usize = 1024;
const PENDING_ACK_TTL: Duration = Duration::from_secs(3600);

type PendingAckMap = HashMap<String, (ImAckHandle, Instant)>;

fn pending_ack_registry() -> &'static StdMutex<PendingAckMap> {
    static REGISTRY: OnceLock<StdMutex<PendingAckMap>> = OnceLock::new();
    REGISTRY.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn evict_pending_acks(map: &mut PendingAckMap, now: Instant) {
    map.retain(|_, (_, inserted_at)| now.saturating_duration_since(*inserted_at) < PENDING_ACK_TTL);
    while map.len() >= MAX_PENDING_ACKS {
        let Some(oldest_key) = map
            .iter()
            .min_by_key(|(_, (_, inserted_at))| *inserted_at)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        map.remove(&oldest_key);
    }
}

/// Canonical lookup key for correlating an inbound ack reaction with its final outbound reply.
pub fn pending_ack_key(platform: ImPlatform, chat_id: &str, message_id: &str) -> String {
    format!(
        "{}:{}:{}",
        platform.as_str(),
        chat_id.trim(),
        message_id.trim()
    )
}

/// Stores an active ack handle until final reply delivery clears it.
pub fn register_pending_ack(handle: ImAckHandle) {
    let key = pending_ack_key(handle.platform, &handle.chat_id, &handle.message_id);
    let now = Instant::now();
    let mut map = pending_ack_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !map.contains_key(&key) {
        evict_pending_acks(&mut map, now);
    }
    map.insert(key, (handle, now));
}

/// Removes and returns a pending ack handle for `(platform, chat_id, message_id)`.
pub fn take_pending_ack(
    platform: ImPlatform,
    chat_id: &str,
    message_id: &str,
) -> Option<ImAckHandle> {
    let key = pending_ack_key(platform, chat_id, message_id);
    let mut map = pending_ack_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (handle, inserted_at) = map.remove(&key)?;
    (Instant::now().saturating_duration_since(inserted_at) < PENDING_ACK_TTL).then_some(handle)
}

/// Trait abstracting IM platform ack-reaction add/remove hooks for production HTTP and tests.
#[async_trait]
pub trait ImReactionAdapter: Send + Sync {
    async fn add_ack_reaction(
        &self,
        req: &ImAckRequest,
        creds: &ImChannelCredentials,
    ) -> Result<Option<ImAckHandle>, String>;

    async fn remove_ack_reaction(
        &self,
        handle: &ImAckHandle,
        creds: &ImChannelCredentials,
    ) -> Result<(), String>;
}

/// Production HTTP implementation of [`ImReactionAdapter`] across Feishu, Telegram, Slack,
/// QQ (graceful no-op), and WeCom (graceful no-op).
#[derive(Debug, Clone)]
pub struct HttpImReactionAdapter {
    allow_loopback: bool,
    api_base_override: Option<String>,
}

impl HttpImReactionAdapter {
    pub fn new(allow_loopback: bool) -> Self {
        Self {
            allow_loopback,
            api_base_override: None,
        }
    }

    pub fn with_api_base_override(allow_loopback: bool, api_base: impl Into<String>) -> Self {
        Self {
            allow_loopback,
            api_base_override: Some(api_base.into()),
        }
    }
}

fn feishu_emoji_type(emoji: &str) -> &str {
    match emoji.trim() {
        "" | "👀" | "eyes" | "EYES" => "EYES",
        "👍" | "+1" | "thumbsup" => "THUMBSUP",
        "⏳" | "hourglass" => "HOURGLASS",
        other => other,
    }
}

fn slack_reaction_name(emoji: &str) -> &str {
    match emoji.trim() {
        "" | "👀" | "EYES" => "eyes",
        "👍" | "THUMBSUP" => "+1",
        "⏳" | "HOURGLASS" => "hourglass_flowing_sand",
        other => other.trim_matches(':'),
    }
}

async fn resolve_feishu_bearer_token(
    creds: &ImChannelCredentials,
    api_base: &str,
    allow_loopback: bool,
) -> Result<String, String> {
    let known = creds.known_secrets();
    if let (Some(app_id), Some(app_secret)) = (
        creds.app_id.as_deref().filter(|s| !s.is_empty()),
        creds.app_secret.as_deref().filter(|s| !s.is_empty()),
    ) {
        let url = format!(
            "{}/open-apis/auth/v3/tenant_access_token/internal",
            api_base.trim_end_matches('/')
        );
        let client = crate::pulse_outbox::build_safe_outbound_client(
            &url,
            allow_loopback,
            Duration::from_secs(10),
            None,
        )
        .await
        .map_err(|err| redact_im_error(&err, &known))?;
        let resp = client
            .post(&url)
            .json(&json!({ "app_id": app_id, "app_secret": app_secret }))
            .send()
            .await
            .map_err(|err| {
                redact_im_error(&format!("Feishu auth request failed: {err}"), &known)
            })?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
        if !status.is_success() || body.get("code").and_then(Value::as_i64) != Some(0) {
            let detail = body
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("feishu tenant token error");
            return Err(redact_im_error(
                &format!("Feishu auth failed (HTTP {status}): {detail}"),
                &known,
            ));
        }
        return body
            .get("tenant_access_token")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "Feishu auth response missing tenant_access_token".to_string());
    }

    creds
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| "Feishu credentials missing app_id/app_secret or tenant token".to_string())
}

fn encode_feishu_path_segment(label: &str, raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("Feishu `{label}` must not be empty"));
    }
    if trimmed == "."
        || trimmed == ".."
        || trimmed.contains("..")
        || trimmed
            .chars()
            .any(|ch| matches!(ch, '/' | '\\' | '?' | '#') || ch.is_control() || ch.is_whitespace())
    {
        return Err(format!(
            "Feishu `{label}` contains forbidden URL path characters"
        ));
    }
    let mut encoded = String::with_capacity(trimmed.len());
    for byte in trimmed.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    Ok(encoded)
}

fn validate_qq_reply_message_id(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("QQ OneBot reply_to_message_id must not be empty".to_string());
    }
    if trimmed
        .chars()
        .any(|ch| matches!(ch, '[' | ']' | ',' | '&') || ch.is_control() || ch.is_whitespace())
    {
        return Err(format!(
            "QQ OneBot reply_to_message_id `{trimmed}` contains forbidden CQ-code characters"
        ));
    }
    Ok(trimmed)
}

mod im_delivery;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
use im_delivery::*;

#[allow(unused_imports)]
pub use im_delivery::{
    ImReplyPayload, ImReplyTarget, NeedsYouImNotification, PreparedImHttpRequest,
    build_feishu_reply_request, build_qq_reply_request, build_slack_reply_request,
    build_telegram_reply_request, build_wecom_reply_request, deliver_im_reply,
    enqueue_needs_you_owner_notifications, format_needs_you_reply_payload,
};
