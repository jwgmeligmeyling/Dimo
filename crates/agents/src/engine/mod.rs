//! First-party native engine driver boundary for flagship agents (`ClaudeNative`, `CodexNative`).
//!
//! Provides direct control-plane access to rate-limit push events, prompt cache TTL
//! synthesis, native steering, session forking, and atomic session+file rewind while
//! keeping long-tail agents on ACP.

pub mod baseline;
pub mod claude;
pub mod claude_events;
pub mod claude_pool;
pub mod codex;
pub mod codex_protocol;
pub mod codex_sandbox;
pub mod descriptor;
pub mod muse;
pub mod muse_events;
pub mod muse_protocol;
pub mod registry;
pub(crate) mod server_pool;
pub mod stream_router;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, RwLock},
    time::Duration,
};

use async_trait::async_trait;
pub use baseline::{build_native_controls_snapshot, bundled_controls_snapshot};
use chrono::{DateTime, Utc};
pub use claude::{ClaudeNativeDriver, ClaudeSidecarClient};
pub use claude_pool::{
    CLAUDE_POOL_DEFAULT_IDLE_TTL, CLAUDE_POOL_DEFAULT_MAX_IDLE, ClaudePoolKey, ClaudeSidecarPool,
    invalidate_claude_sidecar_pool,
};
pub use codex::{
    CodexAppServer, CodexAutoCompactionThreadState, CodexNativeDriver, CodexServerCacheKey,
    CodexTurnRecord,
};
pub use codex_sandbox::{
    CROSS_DIRECTORY_SANDBOX_BLOCKED_KIND, CrossDirectorySandboxBlocked,
    DIMO_CLI_SANDBOX_TRANSPORT_BLOCKED_HINT, DIMO_CLI_SANDBOX_TRANSPORT_BLOCKED_KIND,
    DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER, DimoCliSandboxTransportBlocked,
    cross_directory_sandbox_blocked_diagnostic, detect_codex_cross_directory_sandbox_blocked,
    detect_dimo_cli_sandbox_transport_blocked, dimo_cli_sandbox_transport_blocked_diagnostic,
    is_dimo_cli_sandbox_transport_blocked,
};
pub use descriptor::{
    CatalogRefreshPolicy, EngineRuntimePreference, NativeEngineDescriptor, NativeEngineKind,
    catalog_refresh_policy_for_agent, resolve_native_engine_kind,
    resolve_native_engine_kind_with_env,
};
use futures::Stream;
pub use muse::{MuseNativeDriver, MuseServer, MuseServerCacheKey};
pub use registry::{EngineRegistry, invalidate_engine_caches_for_agent};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
pub use stream_router::{
    MAX_DIAGNOSTIC_PAYLOAD_BYTES, TurnEventRouter, TurnEventStream, TurnRouteFilter,
    format_bounded_diagnostic, prepare_instance_isolation_env,
    prepare_instance_isolation_env_for_keys, truncate_utf8_bytes,
};
use uuid::Uuid;

use crate::conversation::ContentBlock;
pub use crate::end_turn_usage::{ModelConsistencyMismatch, check_launch_vs_served_model};

/// Converts a [`workspace_utils::jsonrpc_stdio::JsonRpcStdioError`] into an
/// [`EngineError`] enriched with bounded stderr diagnostics since `stderr_mark`.
pub(crate) fn map_jsonrpc_stdio_error(
    err: workspace_utils::jsonrpc_stdio::JsonRpcStdioError,
    stderr_tail: &crate::stderr_tail::StderrTail,
    stderr_mark: u64,
) -> EngineError {
    use workspace_utils::jsonrpc_stdio::JsonRpcStdioError;
    match err {
        JsonRpcStdioError::Timeout { method, timeout_ms } => {
            EngineError::Timeout { method, timeout_ms }
        }
        JsonRpcStdioError::Rpc { code, message, .. } => EngineError::Rpc {
            code,
            message: format_bounded_diagnostic(&message, Some(stderr_tail), Some(stderr_mark)),
        },
        other => EngineError::Transport(format_bounded_diagnostic(
            &other.to_string(),
            Some(stderr_tail),
            Some(stderr_mark),
        )),
    }
}

/// Stream of normalized events emitted during a native engine turn or session.
pub type EngineEventStream = Pin<Box<dyn Stream<Item = EngineEvent> + Send>>;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("Native engine binary or runtime not found: {0}")]
    BinaryNotFound(String),

    #[error("Managed toolchain failed while preparing native engine: {0}")]
    Toolchain(#[from] crate::managed_toolchain::ManagedToolchainError),

    #[error("Failed to spawn or communicate with native engine process: {0}")]
    Transport(String),

    #[error("Native engine JSON-RPC error ({code}): {message}")]
    Rpc { code: i64, message: String },

    #[error("Native engine request `{method}` timed out after {timeout_ms}ms")]
    Timeout { method: String, timeout_ms: u64 },

    #[error("Unknown or disconnected native engine handle `{0}`")]
    UnknownHandle(Uuid),

    #[error("Invalid engine request: {0}")]
    InvalidRequest(String),

    #[error("Native engine operation `{0}` is unsupported")]
    Unsupported(String),

    #[error("I/O error in native engine driver: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error in native engine driver: {0}")]
    Json(#[from] serde_json::Error),
}

/// Authentication material resolved prior to launching a native engine connection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EngineAuth {
    #[default]
    Ambient,
    ApiKey {
        api_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_url: Option<String>,
    },
    OAuth {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        oauth_token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_email: Option<String>,
    },
}

impl EngineAuth {
    /// Returns `true` strictly when targeting official Anthropic infrastructure
    /// rather than a third-party custom proxy endpoint.
    pub fn is_official_anthropic_session(
        &self,
        env: &HashMap<String, String>,
        config_overrides: &serde_json::Value,
    ) -> bool {
        if config_overrides
            .get("isThirdPartyProxy")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        {
            return false;
        }

        let candidate_url = match self {
            EngineAuth::ApiKey {
                base_url: Some(url),
                ..
            } => Some(url.as_str()),
            _ => None,
        }
        .or_else(|| {
            config_overrides
                .get("anthropicBaseUrl")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| {
            config_overrides
                .get("baseUrl")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| env.get("ANTHROPIC_BASE_URL").map(String::as_str));

        let Some(raw_url) = candidate_url.map(str::trim).filter(|s| !s.is_empty()) else {
            return true;
        };

        let Ok(parsed) = url::Url::parse(raw_url) else {
            return false;
        };
        let Some(host) = parsed.host_str() else {
            return false;
        };
        let lower = host.to_ascii_lowercase();
        lower == "api.anthropic.com" || lower.ends_with(".anthropic.com")
    }
}

/// Returns `true` when `raw` is empty or holds a pre-turn placeholder session identifier
/// that must never be sent upstream as an existing Claude `session_id` or Codex `threadId`.
pub fn is_placeholder_engine_session_id(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.is_empty()
        || trimmed.starts_with("prepared-")
        || trimmed.starts_with("pending-")
        || trimmed.starts_with("dimo-new-session-")
        || trimmed.starts_with("claude-native-")
        || trimmed.starts_with("codex-native-")
        || trimmed.starts_with("muse-native-")
}

/// Model metadata surfaced by native engine `initialize` or `model/list` queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineModelInfo {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_default: bool,
}

/// Structured plan/todo entry normalized from Claude `TodoWrite` or Codex `turn/plan/updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnginePlanEntry {
    pub content: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

/// Parameters required to start or bind a native engine connection for a workspace.
#[derive(Debug, Clone, Default)]
pub struct EngineStartSpec {
    pub workspace_id: Uuid,
    pub working_dir: PathBuf,
    pub provider_instance_id: Option<String>,
    pub isolate_profile: bool,
    pub auth: EngineAuth,
    pub model: Option<String>,
    pub config_overrides: serde_json::Value,
    pub env: HashMap<String, String>,
    pub scrubbed_env_keys: Vec<String>,
    pub additional_directories: Vec<PathBuf>,
    pub mcp_servers: serde_json::Value,
}

const AUTH_FINGERPRINT_ENV_KEYS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CONFIG_DIR",
    "CODEX_ACCESS_TOKEN",
    "CODEX_API_KEY",
    "CODEX_HOME",
    "META_API_KEY",
    "MUSE_AUTH_MODE",
    "MUSE_HOME",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

fn feed_length_prefixed(hasher: &mut Sha256, tag: &str, value: &str) {
    hasher.update(tag.as_bytes());
    hasher.update(b":");
    hasher.update((value.len() as u64).to_le_bytes());
    hasher.update(value.as_bytes());
    hasher.update([0xff]);
}

impl EngineStartSpec {
    /// Deterministic SHA-256 hex digest over authentication material, custom endpoints,
    /// and credential environment overrides without retaining or exposing plaintext secrets.
    pub fn auth_fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"dimo-engine-auth-v1\0");

        match &self.auth {
            EngineAuth::Ambient => {
                feed_length_prefixed(&mut hasher, "auth.kind", "ambient");
            }
            EngineAuth::ApiKey { api_key, base_url } => {
                feed_length_prefixed(&mut hasher, "auth.kind", "api_key");
                feed_length_prefixed(&mut hasher, "auth.api_key", api_key);
                feed_length_prefixed(
                    &mut hasher,
                    "auth.base_url",
                    base_url.as_deref().unwrap_or(""),
                );
            }
            EngineAuth::OAuth {
                oauth_token,
                account_email,
            } => {
                feed_length_prefixed(&mut hasher, "auth.kind", "oauth");
                feed_length_prefixed(
                    &mut hasher,
                    "auth.oauth_token",
                    oauth_token.as_deref().unwrap_or(""),
                );
                feed_length_prefixed(
                    &mut hasher,
                    "auth.account_email",
                    account_email.as_deref().unwrap_or(""),
                );
            }
        }

        for key in AUTH_FINGERPRINT_ENV_KEYS {
            if let Some(val) = self.env.get(*key) {
                feed_length_prefixed(&mut hasher, key, val);
            }
        }

        for field in [
            "baseUrl",
            "anthropicBaseUrl",
            "openaiBaseUrl",
            "isThirdPartyProxy",
        ] {
            if let Some(val) = self.config_overrides.get(field) {
                feed_length_prefixed(&mut hasher, field, &val.to_string());
            }
        }

        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }

    /// Returns `true` when this launch targets a non-official custom `base_url` / proxy.
    pub fn uses_custom_base_url(&self, kind: NativeEngineKind) -> bool {
        match kind {
            NativeEngineKind::ClaudeNative => !self
                .auth
                .is_official_anthropic_session(&self.env, &self.config_overrides),
            NativeEngineKind::CodexNative => {
                if self
                    .config_overrides
                    .get("isThirdPartyProxy")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
                {
                    return true;
                }
                let candidate = match &self.auth {
                    EngineAuth::ApiKey {
                        base_url: Some(url),
                        ..
                    } => Some(url.as_str()),
                    _ => None,
                }
                .or_else(|| {
                    self.config_overrides
                        .get("openaiBaseUrl")
                        .and_then(serde_json::Value::as_str)
                })
                .or_else(|| {
                    self.config_overrides
                        .get("baseUrl")
                        .and_then(serde_json::Value::as_str)
                })
                .or_else(|| self.env.get("OPENAI_BASE_URL").map(String::as_str));

                let Some(raw_url) = candidate.map(str::trim).filter(|s| !s.is_empty()) else {
                    return false;
                };
                let Ok(parsed) = url::Url::parse(raw_url) else {
                    return true;
                };
                let Some(host) = parsed.host_str() else {
                    return true;
                };
                let lower = host.to_ascii_lowercase();
                !(lower == "api.openai.com"
                    || lower.ends_with(".openai.com")
                    || lower == "chatgpt.com"
                    || lower.ends_with(".chatgpt.com"))
            }
            NativeEngineKind::MuseNative => {
                if self
                    .config_overrides
                    .get("isThirdPartyProxy")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
                {
                    return true;
                }
                let candidate = match &self.auth {
                    EngineAuth::ApiKey {
                        base_url: Some(url),
                        ..
                    } => Some(url.as_str()),
                    _ => None,
                }
                .or_else(|| {
                    self.config_overrides
                        .get("baseUrl")
                        .and_then(serde_json::Value::as_str)
                })
                .or_else(|| self.env.get("META_API_BASE_URL").map(String::as_str));

                let Some(raw_url) = candidate.map(str::trim).filter(|s| !s.is_empty()) else {
                    return false;
                };
                let Ok(parsed) = url::Url::parse(raw_url) else {
                    return true;
                };
                let Some(host) = parsed.host_str() else {
                    return true;
                };
                let lower = host.to_ascii_lowercase();
                !(lower == "api.meta.ai" || lower.ends_with(".meta.ai"))
            }
        }
    }

    fn resolve_home_dir(&self) -> Option<PathBuf> {
        resolve_home_dir_from_env(&self.env)
    }

    /// Resolves the effective `CODEX_HOME` directory visible to a `CodexNativeDriver` session.
    pub fn effective_codex_home(&self) -> Option<PathBuf> {
        if let Some(explicit) = self
            .env
            .get("CODEX_HOME")
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(PathBuf::from(explicit));
        }
        if self.isolate_profile
            && let Some(instance_id) = self
                .provider_instance_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let root_base = self
                .env
                .get("DIMO_PROVIDER_INSTANCES_ROOT")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("dimo-provider-instances"));
            return Some(
                root_base
                    .join(stream_router::sanitize_instance_dir_segment(instance_id))
                    .join("codex-home"),
            );
        }
        self.resolve_home_dir().map(|home| home.join(".codex"))
    }

    /// Resolves the effective `~/.config/muse` (respecting `XDG_CONFIG_HOME`) directory
    /// visible to a `MuseNativeDriver` session.
    pub fn effective_muse_config_dir(&self) -> Option<PathBuf> {
        if let Some(explicit) = self
            .env
            .get("XDG_CONFIG_HOME")
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(PathBuf::from(explicit).join("muse"));
        }
        if self.isolate_profile
            && let Some(instance_id) = self
                .provider_instance_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let root_base = self
                .env
                .get("DIMO_PROVIDER_INSTANCES_ROOT")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("dimo-provider-instances"));
            return Some(
                root_base
                    .join(stream_router::sanitize_instance_dir_segment(instance_id))
                    .join("muse-config")
                    .join("muse"),
            );
        }
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(xdg).join("muse"));
        }
        self.resolve_home_dir()
            .map(|home| home.join(".config").join("muse"))
    }

    /// Deterministic SHA-256 hex digest over native Muse configuration & auth files
    /// (`settings.json`, `auth.json`, `trust.json`) so `MuseServer` pooling invalidates
    /// automatically when native files change.
    pub fn native_muse_config_fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"dimo-muse-native-config-v1\0");
        if let Some(muse_dir) = self.effective_muse_config_dir() {
            feed_length_prefixed(&mut hasher, "muse_config_dir", &muse_dir.to_string_lossy());
            for name in ["settings.json", "auth.json", "trust.json"] {
                let bytes = std::fs::read(muse_dir.join(name)).ok();
                hash_optional_file_bytes(&mut hasher, name, bytes.as_deref());
            }
        }
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }

    /// Deterministic SHA-256 hex digest over native Codex configuration/catalog/auth files
    /// (`config.toml`, `auth.json`, `dimo-model-catalog.json`, or `model_catalog_json` target)
    /// so `CodexAppServer` pooling invalidates automatically when native files change.
    pub fn native_codex_config_fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"dimo-codex-native-config-v1\0");
        if let Some(codex_home) = self.effective_codex_home() {
            feed_length_prefixed(&mut hasher, "codex_home", &codex_home.to_string_lossy());
            let config_path = codex_home.join("config.toml");
            let config_bytes = std::fs::read(&config_path).ok();
            hash_optional_file_bytes(&mut hasher, "config.toml", config_bytes.as_deref());
            let auth_bytes = std::fs::read(codex_home.join("auth.json")).ok();
            hash_optional_file_bytes(&mut hasher, "auth.json", auth_bytes.as_deref());
            let dimo_catalog = std::fs::read(codex_home.join("dimo-model-catalog.json")).ok();
            hash_optional_file_bytes(
                &mut hasher,
                "dimo-model-catalog.json",
                dimo_catalog.as_deref(),
            );
            if let Some(catalog_rel) = config_bytes
                .as_deref()
                .and_then(|raw| std::str::from_utf8(raw).ok())
                .and_then(|text| text.parse::<toml::Table>().ok())
                .and_then(|table| {
                    table
                        .get("model_catalog_json")
                        .and_then(toml::Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && *s != "dimo-model-catalog.json")
                        .map(str::to_string)
                })
            {
                let catalog_path = PathBuf::from(&catalog_rel);
                let resolved = if catalog_path.is_absolute() {
                    catalog_path
                } else {
                    codex_home.join(catalog_path)
                };
                let extra_bytes = std::fs::read(&resolved).ok();
                hash_optional_file_bytes(&mut hasher, "custom_catalog", extra_bytes.as_deref());
            }
        }
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }
}

pub(crate) fn resolve_home_dir_from_env(env: &HashMap<String, String>) -> Option<PathBuf> {
    ["USERPROFILE", "HOME"]
        .into_iter()
        .find_map(|key| {
            env.get(key)
                .map(String::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            ["USERPROFILE", "HOME"].into_iter().find_map(|key| {
                std::env::var_os(key)
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
        })
        .or_else(dirs::home_dir)
}

fn hash_optional_file_bytes(hasher: &mut Sha256, tag: &str, bytes: Option<&[u8]>) {
    hasher.update(tag.as_bytes());
    match bytes {
        Some(content) => {
            hasher.update(b":present:");
            hasher.update((content.len() as u64).to_le_bytes());
            hasher.update(content);
        }
        None => {
            hasher.update(b":absent");
        }
    }
    hasher.update([0xff]);
}

/// Handle to a live native engine session managed by a [`NativeEngineDriver`].
#[derive(Debug, Clone)]
pub struct EngineHandle {
    pub connection_id: Uuid,
    pub engine_id: String,
    pub engine_kind: Option<NativeEngineKind>,
    pub workspace_id: Uuid,
    pub working_dir: PathBuf,
    pub official_session: bool,
    external_session_id: Arc<RwLock<Option<String>>>,
}

impl EngineHandle {
    pub fn new(
        connection_id: Uuid,
        engine_kind: NativeEngineKind,
        workspace_id: Uuid,
        working_dir: PathBuf,
        official_session: bool,
        initial_session_id: Option<String>,
    ) -> Self {
        Self {
            connection_id,
            engine_id: engine_kind.engine_id().to_string(),
            engine_kind: Some(engine_kind),
            workspace_id,
            working_dir,
            official_session,
            external_session_id: Arc::new(RwLock::new(initial_session_id)),
        }
    }

    pub fn for_engine(
        connection_id: Uuid,
        engine_id: impl Into<String>,
        workspace_id: Uuid,
        working_dir: PathBuf,
        official_session: bool,
        initial_session_id: Option<String>,
    ) -> Self {
        let engine_id = engine_id.into();
        let engine_kind = match engine_id.as_str() {
            "claude-native" => Some(NativeEngineKind::ClaudeNative),
            "codex-native" => Some(NativeEngineKind::CodexNative),
            "muse-native" => Some(NativeEngineKind::MuseNative),
            _ => None,
        };
        Self {
            connection_id,
            engine_id,
            engine_kind,
            workspace_id,
            working_dir,
            official_session,
            external_session_id: Arc::new(RwLock::new(initial_session_id)),
        }
    }

    pub fn external_session_id(&self) -> Option<String> {
        self.external_session_id
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    pub fn set_external_session_id(&self, session_id: Option<String>) {
        if let Ok(mut guard) = self.external_session_id.write() {
            *guard = session_id;
        }
    }
}


mod events;
pub use events::*;

#[async_trait]
pub trait NativeEngineDriver: Send + Sync + 'static {
    /// Stable identifier of the native engine (`"claude-native"`, `"codex-native"`, etc.).
    fn engine_id(&self) -> &str;

    /// Optional typed legacy engine kind for built-in flagship profiles.
    fn kind(&self) -> Option<NativeEngineKind> {
        None
    }

    /// Static legacy capability descriptor when backed by a built-in [`NativeEngineKind`].
    fn descriptor(&self) -> Option<NativeEngineDescriptor> {
        self.kind().map(NativeEngineDescriptor::for_kind)
    }

    /// Returns `true` when this driver handles the given agent kind or profile identifier.
    fn supports_agent(&self, agent_kind_or_id: &str) -> bool;

    /// Full capability & control-plane specification advertised to the runtime runner.
    fn capabilities(&self) -> EngineCapabilities;

    /// Normalizes a requested or preferred session mode string to one of this driver's mode IDs.
    fn normalize_mode(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let mode_spec = self.capabilities().modes;
        if trimmed == "yolo" {
            return Some(mode_spec.yolo_mode_id);
        }
        mode_spec
            .modes
            .into_iter()
            .find(|choice| choice.id == trimmed)
            .map(|choice| choice.id)
    }

    /// Resolves authentication material from sanitized launch environment variables.
    fn resolve_auth(&self, _env: &HashMap<String, String>) -> EngineAuth {
        EngineAuth::Ambient
    }

    /// Applies engine-specific launch environment preparation and parent-env scrubbing.
    fn prepare_launch_env(
        &self,
        _locked_program: &Path,
        _snapshot_env: &HashMap<String, String>,
        _launch_env: &mut HashMap<String, String>,
        _scrubbed_keys: &mut Vec<String>,
    ) {
    }

    /// Optional `(env_var_key, dir_name)` pair used for per-instance profile isolation.
    fn profile_isolation_dir(&self) -> Option<(&'static str, &'static str)> {
        None
    }

    /// Returns `true` when `spec` routes traffic through a third-party proxy / custom base URL.
    fn uses_custom_base_url(&self, _spec: &EngineStartSpec) -> bool {
        false
    }

    /// Resolves the engine's native default model from local configuration when `DIMO_DEFAULT_MODEL` is unset.
    fn resolve_default_model(&self, _env: &HashMap<String, String>) -> Option<String> {
        None
    }

    /// Resolves the engine's native default permission mode from local configuration.
    fn resolve_default_mode(&self, _env: &HashMap<String, String>) -> Option<String> {
        None
    }

    /// Returns configured alias targets (e.g. `sonnet -> <provider-model>`) for model consistency validation.
    fn model_aliases(&self, _env: &HashMap<String, String>) -> HashMap<String, String> {
        HashMap::new()
    }

    /// Static bundled model baseline returned synchronously before any live
    /// provider probe runs. Empty for engines without a static baseline.
    fn bundled_models(&self) -> Vec<EngineModelInfo> {
        Vec::new()
    }

    /// Applies environment/settings-derived model labels, custom models, and default flags onto discovered models.
    fn apply_env_to_models(
        &self,
        _models: &mut Vec<EngineModelInfo>,
        _env: &HashMap<String, String>,
    ) {
    }

    /// Returns `true` when `model_id` is compatible with this engine given `env`
    /// (allowing custom/proxy endpoints while filtering stale foreign models across agent handoffs).
    fn accepts_model_id(&self, _model_id: &str, _env: &HashMap<String, String>) -> bool {
        true
    }

    /// Classifies a tool invocation into semantic kind, display title, and optional vendor metadata.
    fn classify_tool_call(
        &self,
        raw_name: &str,
        input: &Value,
        _parent_tool_use_id: Option<&str>,
    ) -> EngineToolClassification {
        classify_standard_tool_call(raw_name, input)
    }

    /// Encodes elicitation question answers into the payload format expected by `respond_question`.
    fn encode_question_answers(
        &self,
        entries: &[(String, Vec<String>)],
        question_keys: &[(String, String)],
    ) -> Value {
        let mut out = Map::new();
        for (raw_key, labels) in entries {
            let matched = question_keys
                .iter()
                .find(|(qid, qtext)| qid == raw_key || qtext == raw_key);
            let key = matched
                .map(|(qid, _)| qid.clone())
                .unwrap_or_else(|| raw_key.clone());
            out.insert(key, json!({ "answers": labels }));
        }
        Value::Object(out)
    }

    /// Invalidates cached driver-level processes/connections after external config edits,
    /// returning the number of evicted entries.
    async fn invalidate_caches(&self) -> usize {
        0
    }

    /// Starts or binds a native engine process/connection for `spec`.
    async fn start(&self, spec: EngineStartSpec) -> Result<EngineHandle, EngineError>;

    /// Build session servers only once the driver knows it can apply them.
    async fn send_prompt_with_mcp(
        &self,
        handle: &EngineHandle,
        mut request: EnginePromptRequest,
        servers: futures::future::BoxFuture<'_, Option<Value>>,
    ) -> Result<EngineEventStream, EngineError> {
        request.mcp_servers = servers.await;
        self.send_prompt(handle, request).await
    }

    /// Dispatches a prompt and returns the normalized live event stream for this turn.
    async fn send_prompt(
        &self,
        handle: &EngineHandle,
        request: EnginePromptRequest,
    ) -> Result<EngineEventStream, EngineError>;

    /// Injects mid-turn guidance into an active turn (`turn/steer` / `prompt/steer`).
    async fn steer(
        &self,
        handle: &EngineHandle,
        request: EngineSteerRequest,
    ) -> Result<EngineSteerReceipt, EngineError>;

    /// Interrupts the currently active turn.
    async fn interrupt(&self, handle: &EngineHandle) -> Result<(), EngineError>;

    /// Forks the active session at an optional checkpoint cursor.
    async fn fork_session(
        &self,
        _handle: &EngineHandle,
        _request: EngineForkRequest,
    ) -> Result<EngineForkReceipt, EngineError> {
        Err(EngineError::Unsupported("fork_session".to_string()))
    }

    /// Atomically rewinds the engine's conversation state to `checkpoint`.
    async fn revert_to(
        &self,
        handle: &EngineHandle,
        checkpoint: EngineCheckpoint,
    ) -> Result<(), EngineError>;

    /// Responds to a pending tool permission request (`canUseTool` / approval).
    async fn respond_permission(
        &self,
        _handle: &EngineHandle,
        _decision: EnginePermissionDecision,
    ) -> Result<(), EngineError> {
        Ok(())
    }

    /// Pushes a live permission-mode update to the underlying native engine.
    /// Engines whose protocol applies policies per turn (such as Codex) leave
    /// this as a no-op so the updated mode takes effect on the next turn.
    async fn set_permission_mode(
        &self,
        _handle: &EngineHandle,
        _mode: &str,
    ) -> Result<(), EngineError> {
        Ok(())
    }

    /// Responds to a pending structured user-question request (`AskUserQuestion` / `requestUserInput`).
    async fn respond_question(
        &self,
        _handle: &EngineHandle,
        _request_id: &str,
        _answers: serde_json::Value,
        _cancelled: bool,
    ) -> Result<(), EngineError> {
        Ok(())
    }

    /// Lists available models discovered from the native engine runtime.
    async fn list_models(
        &self,
        _handle: &EngineHandle,
    ) -> Result<Vec<EngineModelInfo>, EngineError> {
        Ok(Vec::new())
    }

    /// Probes the live model catalog at provider scope without establishing or
    /// discarding a throwaway session. Returns `Ok(None)` when the driver does
    /// not provide a lightweight provider-level probe.
    async fn probe_models_for_provider(
        &self,
        _spec: &EngineStartSpec,
    ) -> Result<Option<Vec<EngineModelInfo>>, EngineError> {
        Ok(None)
    }

    /// Returns the most recently observed rate-limit snapshot for `handle`.
    fn rate_limits(&self, handle: &EngineHandle) -> Option<EngineRateLimits>;

    /// Returns the most recently observed prompt cache status for `handle`.
    fn cache_status(&self, handle: &EngineHandle) -> Option<EngineCacheStatus>;

    /// Gracefully shuts down `handle` and releases associated resources.
    async fn shutdown(&self, handle: EngineHandle) -> Result<(), EngineError>;
}


#[cfg(test)]
mod subagent_classification_tests;
