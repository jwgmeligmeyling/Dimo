//! Official product MCP bindings published from enabled plugin packages.
//!
//! Injection reads this snapshot. Package identity is taken from declared
//! `hostFamilyBinary` MCP resources, not from a hardcoded plugin-id match.

use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{InstalledPlugin, PluginActivation};

pub const SESSION_FEAT_FEEDBACK: u8 = 1;
pub const SESSION_FEAT_ASK: u8 = 1 << 1;
pub const SESSION_FEAT_SESSIONS: u8 = 1 << 2;
pub const SESSION_FEAT_SESSION_CONTROL: u8 = 1 << 3;
pub const SESSION_FEAT_ALL: u8 =
    SESSION_FEAT_FEEDBACK | SESSION_FEAT_ASK | SESSION_FEAT_SESSIONS | SESSION_FEAT_SESSION_CONTROL;

/// Canonical unified MCP identity consolidating delegation, session,
/// pulse automation, and workflow orchestration tools.
pub const SUPERAGENT_MCP_NAME: &str = "Dimo-superagent-mcp";

/// Host-injected / native-projected MCP identity for multi-agent delegation.
pub const DELEGATION_MCP_NAME: &str = "dimo-delegation-mcp";

/// `--features` for the host delegation companion. Ordinary sessions omit `space`.
pub const DELEGATION_MCP_FEATURES: &str = "delegation,sessions,collaboration";
/// Same as [`DELEGATION_MCP_FEATURES`] plus Space-internal tools.
pub const DELEGATION_MCP_SPACE_FEATURES: &str = "delegation,sessions,collaboration,space";

/// Build the unified `--features` list for `Dimo-superagent-mcp`.
/// `pulse` and `workflow` are built-in and always enabled.
pub fn superagent_mcp_features(delegation: bool, space_session: bool, session_bits: u8) -> String {
    let mut features: Vec<&'static str> = Vec::new();
    if delegation {
        features.push("delegation");
        features.push("sessions");
        features.push("collaboration");
        if space_session {
            features.push("space");
        }
    }
    if session_bits & SESSION_FEAT_FEEDBACK != 0 {
        features.push("feedback");
    }
    if session_bits & SESSION_FEAT_ASK != 0 {
        features.push("ask");
    }
    if session_bits & SESSION_FEAT_SESSIONS != 0 && !features.contains(&"sessions") {
        features.push("sessions");
    }
    if session_bits & SESSION_FEAT_SESSION_CONTROL != 0 {
        features.push("session-control");
    }
    features.push("pulse");
    features.push("workflow");
    features.push("browser");
    features.join(",")
}

/// Sentinel binding id for the host MultiAgent setting. Not an official plugin.
pub const HOST_MULTI_AGENT_ID: &str = "host.multi-agent";

/// Scalars for the host MultiAgent setting. `completed_cache_max_mb` of 0 is unlimited.
#[derive(Clone, Debug)]
pub struct HostDelegationLimits {
    pub depth_limit: u32,
    pub completed_cache_max_mb: u64,
    pub conversation_list_default_days: u32,
    pub delay_max_hours: u32,
    pub agent_defaults: BTreeMap<String, (Option<String>, BTreeMap<String, String>)>,
}

impl Default for HostDelegationLimits {
    fn default() -> Self {
        Self {
            depth_limit: 1,
            completed_cache_max_mb: 512,
            conversation_list_default_days: 7,
            delay_max_hours: 24,
            agent_defaults: BTreeMap::new(),
        }
    }
}

/// Host-injected / native-projected MCP identity for session enhancement.
pub const SESSION_MCP_NAME: &str = "dimo-session-mcp";

/// Host-injected / native-projected MCP identity for Workflow Creator.
pub const WORKFLOW_MCP_NAME: &str = "dimo-workflow-mcp";

/// Retired and pre-rename (`VibeX`) host-injected MCP identities that were
/// consolidated into [`SUPERAGENT_MCP_NAME`].
pub const RETIRED_PRODUCT_MCP_NAMES: &[&str] = &[
    DELEGATION_MCP_NAME,
    SESSION_MCP_NAME,
    WORKFLOW_MCP_NAME,
    "dimo-superagent-mcp",
    "dimo-browser",
    "dimo-browser-browser-tools",
    "dimo.browser.browser-tools",
    "dimo.browser.browser",
    "vibex-delegation-mcp",
    "vibex-session-mcp",
    "vibex-workflow-mcp",
    "vibex-superagent-mcp",
    "VibeX-superagent-mcp",
];

/// Returns true for the active superagent MCP ID as well as any retired
/// `dimo-*` or pre-rename `vibex-*` product MCP server ID.
pub fn is_product_mcp_name(id: &str) -> bool {
    let trimmed = id.trim();
    trimmed == SUPERAGENT_MCP_NAME
        || RETIRED_PRODUCT_MCP_NAMES
            .iter()
            .any(|legacy| legacy.eq_ignore_ascii_case(trimmed))
}

/// Grok `session/new` waits for every native `config.toml` MCP server using
/// `startup_timeout_sec` (default 30). Official product MCPs are also injected
/// per ACP session, so a stale Host URL must not freeze conversation create.
pub const HOST_FAMILY_MCP_STARTUP_TIMEOUT_SEC: u64 = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficialMcpBinding {
    pub plugin_id: String,
    pub binary_id: String,
    pub product: String,
    pub features: u8,
    pub token: String,
}

/// ID-free capability snapshot for host UI consumers. Host code must branch on
/// these product capabilities, never on official plugin IDs (ADR-0069).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OfficialProductMcpState {
    pub delegation: bool,
    pub feedback: bool,
    pub ask: bool,
    pub sessions: bool,
    pub session_control: bool,
}

const MCP_EXPOSURE_MODE_AUTO: u8 = 0;
const MCP_EXPOSURE_MODE_FULL: u8 = 1;
const MCP_EXPOSURE_MODE_DEFERRED_PROXY: u8 = 2;

/// Environment variable overriding the configured `agent_tooling_mode`.
pub const AGENT_TOOLING_MODE_ENV: &str = "DIMO_AGENT_TOOLING_MODE";

const AGENT_TOOLING_MODE_HYBRID_CLI_FIRST: u8 = 0;
const AGENT_TOOLING_MODE_MCP_LEGACY: u8 = 1;
const AGENT_TOOLING_MODE_CLI_ONLY_INTERNAL: u8 = 2;

fn parse_agent_tooling_mode(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "mcp_legacy" => Some("mcp_legacy"),
        "hybrid_cli_first" => Some("hybrid_cli_first"),
        "cli_only_internal" => Some("cli_only_internal"),
        _ => None,
    }
}

/// Returns `true` when the target agent engine can reliably execute the bundled
/// `dimo` CLI from its shell tool and reach `dimo-server` over local IPC / loopback HTTP.
///
/// Only engines that lack a real shell (`qa_mock`) return `false` so `hybrid_cli_first`
/// safely falls back to `"mcp_legacy"` internal MCP injection.
pub fn agent_supports_cli_first(agent_id: &str) -> bool {
    let normalized = agent_id.trim().to_ascii_lowercase();
    !matches!(normalized.as_str(), "qa_mock" | "qamock")
}

/// Resolve the effective internal agent tooling mode for a session.
///
/// 1. Honors `env_override` (from `DIMO_AGENT_TOOLING_MODE`) first when valid
///    (`"mcp_legacy"`, `"hybrid_cli_first"`, or `"cli_only_internal"`).
/// 2. Falls back to `configured` (defaulting unknown values to `"hybrid_cli_first"`).
/// 3. Safety downgrade:
///    - If `!cli_binary_available`, ALWAYS falls back to `"mcp_legacy"` so unit tests
///      and environments without a staged `dimo` binary never regress.
///    - If the requested mode is `"hybrid_cli_first"` and `!engine_supports_shell`,
///      falls back to `"mcp_legacy"`.
///    - `"cli_only_internal"` stays `"cli_only_internal"` whenever `cli_binary_available`
///      is `true` (even when `!engine_supports_shell`).
pub fn resolve_agent_tooling_mode(
    configured: &str,
    env_override: Option<&str>,
    cli_binary_available: bool,
    engine_supports_shell: bool,
) -> &'static str {
    let requested = env_override
        .and_then(parse_agent_tooling_mode)
        .or_else(|| parse_agent_tooling_mode(configured))
        .unwrap_or("hybrid_cli_first");

    match requested {
        "mcp_legacy" => "mcp_legacy",
        "hybrid_cli_first" => {
            if cli_binary_available && engine_supports_shell {
                "hybrid_cli_first"
            } else {
                "mcp_legacy"
            }
        }
        "cli_only_internal" => {
            if cli_binary_available {
                "cli_only_internal"
            } else {
                "mcp_legacy"
            }
        }
        _ => "mcp_legacy",
    }
}

/// Resolve the effective `dimo-mcp --exposure-mode` for an agent session.
///
/// - `"full"` -> `"full"`
/// - `"deferred_proxy"` -> `"deferred_proxy"`
/// - `"auto"` (or unknown) -> `"full"` for `"claude_code"` (native tool search deferral),
///   `"deferred_proxy"` for all other agents (prevents Antigravity >53KB eviction and
///   Copilot/Codex/OpenCode token bloat).
pub fn resolve_mcp_exposure_mode(configured: &str, agent_id: &str) -> &'static str {
    match configured.trim().to_ascii_lowercase().as_str() {
        "full" => "full",
        "deferred_proxy" => "deferred_proxy",
        _ => {
            if agent_id.trim().eq_ignore_ascii_case("claude_code") {
                "full"
            } else {
                "deferred_proxy"
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct OfficialMcpRuntime {
    bindings: Mutex<Vec<OfficialMcpBinding>>,
    session_features: AtomicU8,
    mcp_exposure_mode: AtomicU8,
    agent_tooling_mode: AtomicU8,
    http_base: Mutex<Option<String>>,
    host_delegation: AtomicBool,
    host_limits_ready: AtomicBool,
    host_limits: Mutex<HostDelegationLimits>,
    host_delegation_token: Mutex<Option<String>>,
    superagent_token: Mutex<Option<String>>,
}

impl OfficialMcpRuntime {
    pub fn bindings(&self) -> Vec<OfficialMcpBinding> {
        self.bindings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn allow_delegation_mcp(&self) -> bool {
        self.has_product("delegation")
    }

    pub fn allow_session_mcp(&self) -> bool {
        self.has_product("session")
    }

    pub fn allow_workflow_mcp(&self) -> bool {
        true
    }

    pub fn allow_pulse_mcp(&self) -> bool {
        true
    }

    pub fn product_mcp_names(&self) -> Vec<String> {
        vec![SUPERAGENT_MCP_NAME.to_string()]
    }

    pub fn session_features(&self) -> u8 {
        if !self.allow_session_mcp() {
            return 0;
        }
        let bits = self.session_features.load(Ordering::SeqCst);
        if bits == 0 { SESSION_FEAT_ALL } else { bits }
    }

    /// Snapshot of product capabilities derived from enabled-plugin bindings
    /// and session feature bits; the only sanctioned way for host UI to learn
    /// whether delegation mention or session features are available.
    pub fn capability_state(&self) -> OfficialProductMcpState {
        let session_bits = self.session_features();
        OfficialProductMcpState {
            delegation: self.allow_delegation_mcp(),
            feedback: session_bits & SESSION_FEAT_FEEDBACK != 0,
            ask: session_bits & SESSION_FEAT_ASK != 0,
            sessions: session_bits & SESSION_FEAT_SESSIONS != 0,
            session_control: session_bits & SESSION_FEAT_SESSION_CONTROL != 0,
        }
    }

    pub fn delegation_token(&self) -> Option<String> {
        self.token_for_product("delegation")
    }

    pub fn superagent_token(&self) -> String {
        let mut slot = self
            .superagent_token
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = slot.as_ref().filter(|value| !value.is_empty()) {
            return existing.clone();
        }
        let generated = uuid::Uuid::new_v4().to_string();
        *slot = Some(generated.clone());
        generated
    }

    pub fn is_valid_product_token(&self, candidate: &str) -> bool {
        if candidate.trim().is_empty() {
            return false;
        }
        if self
            .superagent_token
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_deref()
            == Some(candidate)
        {
            return true;
        }
        if self
            .host_delegation_token
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_deref()
            == Some(candidate)
        {
            return true;
        }
        self.bindings()
            .iter()
            .any(|binding| binding.token == candidate)
    }

    pub fn token_for_product(&self, product: &str) -> Option<String> {
        if product == "superagent" {
            return Some(self.superagent_token());
        }
        self.bindings()
            .into_iter()
            .find(|binding| binding.product == product)
            .map(|binding| binding.token)
    }

    pub fn set_http_base(&self, base: Option<String>) {
        *self.http_base.lock().unwrap_or_else(|p| p.into_inner()) = base;
    }

    pub fn http_base(&self) -> Option<String> {
        self.http_base
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn mcp_exposure_mode_str(&self) -> &'static str {
        match self.mcp_exposure_mode.load(Ordering::SeqCst) {
            MCP_EXPOSURE_MODE_FULL => "full",
            MCP_EXPOSURE_MODE_DEFERRED_PROXY => "deferred_proxy",
            _ => "auto",
        }
    }

    pub fn set_mcp_exposure_mode_str(&self, mode: &str) {
        let encoded = match mode.trim().to_ascii_lowercase().as_str() {
            "full" => MCP_EXPOSURE_MODE_FULL,
            "deferred_proxy" => MCP_EXPOSURE_MODE_DEFERRED_PROXY,
            _ => MCP_EXPOSURE_MODE_AUTO,
        };
        self.mcp_exposure_mode.store(encoded, Ordering::SeqCst);
    }

    pub fn agent_tooling_mode_str(&self) -> &'static str {
        match self.agent_tooling_mode.load(Ordering::SeqCst) {
            AGENT_TOOLING_MODE_MCP_LEGACY => "mcp_legacy",
            AGENT_TOOLING_MODE_CLI_ONLY_INTERNAL => "cli_only_internal",
            _ => "hybrid_cli_first",
        }
    }

    pub fn set_agent_tooling_mode_str(&self, mode: &str) {
        let encoded = match mode.trim().to_ascii_lowercase().as_str() {
            "mcp_legacy" => AGENT_TOOLING_MODE_MCP_LEGACY,
            "cli_only_internal" => AGENT_TOOLING_MODE_CLI_ONLY_INTERNAL,
            _ => AGENT_TOOLING_MODE_HYBRID_CLI_FIRST,
        };
        self.agent_tooling_mode.store(encoded, Ordering::SeqCst);
    }

    pub fn reset(&self) {
        self.host_delegation.store(false, Ordering::SeqCst);
        self.host_limits_ready.store(false, Ordering::SeqCst);
        *self.host_limits.lock().unwrap_or_else(|p| p.into_inner()) =
            HostDelegationLimits::default();
        *self
            .host_delegation_token
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
        *self
            .superagent_token
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
        self.bindings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.session_features.store(0, Ordering::SeqCst);
        self.mcp_exposure_mode
            .store(MCP_EXPOSURE_MODE_AUTO, Ordering::SeqCst);
        self.agent_tooling_mode
            .store(AGENT_TOOLING_MODE_HYBRID_CLI_FIRST, Ordering::SeqCst);
        *self.http_base.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Publish or withdraw the host delegation binding. A plugin package cannot
    /// open this gate.
    pub fn set_host_delegation(&self, enabled: bool, mut limits: HostDelegationLimits) {
        limits.depth_limit = limits.depth_limit.clamp(1, 8);
        limits.completed_cache_max_mb = limits.completed_cache_max_mb.min(1_000_000);
        limits.conversation_list_default_days = limits.conversation_list_default_days.clamp(1, 90);
        limits.delay_max_hours = limits.delay_max_hours.clamp(1, 168);
        self.host_delegation.store(enabled, Ordering::SeqCst);
        *self.host_limits.lock().unwrap_or_else(|p| p.into_inner()) = limits;
        self.host_limits_ready.store(true, Ordering::SeqCst);
        self.reinsert_host_delegation();
    }

    pub fn host_delegation_limits(&self) -> Option<HostDelegationLimits> {
        if !self.host_limits_ready.load(Ordering::SeqCst) {
            return None;
        }
        Some(
            self.host_limits
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone(),
        )
    }

    pub fn sync_from_plugins(&self, plugins: &[InstalledPlugin]) {
        let http_base = self.http_base();
        let previous = self.bindings();
        let mut bindings = Vec::new();
        let mut session_bits = 0u8;
        for plugin in plugins {
            if plugin.activation != PluginActivation::Enabled {
                continue;
            }
            if let Some(mut binding) = binding_from_plugin(plugin) {
                if binding.product == "session" {
                    session_bits = binding.features;
                }
                if binding.token.is_empty() {
                    binding.token = previous
                        .iter()
                        .find(|existing| {
                            existing.plugin_id == binding.plugin_id
                                && existing.product == binding.product
                        })
                        .map(|existing| existing.token.clone())
                        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                }
                bindings.push(binding);
            }
        }
        *self.bindings.lock().unwrap_or_else(|p| p.into_inner()) = bindings;
        self.session_features.store(session_bits, Ordering::SeqCst);
        if let Some(base) = http_base {
            *self.http_base.lock().unwrap_or_else(|p| p.into_inner()) = Some(base);
        }
        self.reinsert_host_delegation();
    }

    fn reinsert_host_delegation(&self) {
        let enabled = self.host_delegation.load(Ordering::SeqCst);
        let mut token_slot = self
            .host_delegation_token
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut bindings = self.bindings.lock().unwrap_or_else(|p| p.into_inner());
        bindings.retain(|binding| binding.product != "delegation");
        if !enabled {
            return;
        }
        if token_slot.is_none() {
            *token_slot = Some(uuid::Uuid::new_v4().to_string());
        }
        let token = token_slot.clone().unwrap_or_default();
        bindings.push(OfficialMcpBinding {
            plugin_id: HOST_MULTI_AGENT_ID.to_owned(),
            binary_id: "dimo-mcp".to_owned(),
            product: "delegation".to_owned(),
            features: 0,
            token,
        });
    }

    /// Test helper: publish one binding without a package.
    pub fn publish_binding(&self, binding: OfficialMcpBinding) {
        if binding.product == "session" {
            self.session_features
                .store(binding.features, Ordering::SeqCst);
        }
        self.bindings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(binding);
    }

    fn has_product(&self, product: &str) -> bool {
        self.bindings()
            .iter()
            .any(|binding| binding.product == product)
    }
}

fn binding_from_plugin(plugin: &InstalledPlugin) -> Option<OfficialMcpBinding> {
    let servers = plugin.mcp.get("mcpServers").unwrap_or(&plugin.mcp);
    let object = servers.as_object()?;
    for spec in object.values() {
        let Some(product) = host_family_product(spec) else {
            continue;
        };
        // Delegation is a host setting; workflow is built into Dimo-superagent-mcp.
        if matches!(product, "delegation" | "workflow") {
            continue;
        }
        let binary_id = spec
            .get("managedRuntime")?
            .get("binaryId")?
            .as_str()?
            .to_owned();
        let config = live_plugin_config(plugin);
        return Some(OfficialMcpBinding {
            plugin_id: plugin.id().to_owned(),
            binary_id,
            product: product.to_owned(),
            features: if product == "session" {
                session_features_from_config(&config)
            } else {
                0
            },
            token: String::new(),
        });
    }
    None
}

/// Product key (`delegation`, `session`, `workflow`) declared on a
/// `hostFamilyBinary` MCP resource.
pub fn host_family_product(spec: &Value) -> Option<&'static str> {
    let managed = spec.get("managedRuntime")?.as_object()?;
    if managed.get("kind").and_then(Value::as_str) != Some("hostFamilyBinary") {
        return None;
    }
    let binary_id = managed
        .get("binaryId")
        .and_then(Value::as_str)
        .unwrap_or("");
    match (managed.get("product").and_then(Value::as_str), binary_id) {
        (Some("session"), _) => Some("session"),
        (Some("delegation"), _) => Some("delegation"),
        (Some("workflow"), _) | (_, "dimo-workflow-mcp" | "vibex-workflow-mcp") => Some("workflow"),
        _ => None,
    }
}

/// Stable native/ACP MCP server name for an official `hostFamilyBinary` spec.
pub fn official_product_mcp_name(spec: &Value) -> Option<&'static str> {
    match host_family_product(spec)? {
        "session" => Some(SESSION_MCP_NAME),
        "delegation" => Some(DELEGATION_MCP_NAME),
        "workflow" => Some(WORKFLOW_MCP_NAME),
        _ => None,
    }
}

/// Maximum projected length for non-product MCP server IDs so combined names
/// like `mcp_<server_id>_<tool_name>` stay within 64-character provider limits
/// (e.g. Gemini / Antigravity) even for 30+ character tool names.
const MAX_PROJECTED_MCP_SERVER_ID_LEN: usize = 28;
const PROJECTED_MCP_HASH_HEX_LEN: usize = 8;

/// Native-config identity written by the MCP manager. Official product MCPs keep
/// their ADR names so Grok `server__tool` titles and uninstall match injection.
///
/// Grok session admission requires each MCP name segment to match
/// `[A-Za-z_][A-Za-z0-9_-]*`. Plugin ids contain `.`, so dotted names
/// handshake but then have every tool skipped. Non-product names also collapse
/// redundant `dimo-plugin-` prefixes and trailing `{server_id}` overlap and are
/// capped deterministically so `mcp_<server_id>_<tool_name>` stays `<= 64` chars.
pub fn projected_mcp_server_id(plugin_id: &str, server_id: &str, spec: &Value) -> String {
    if let Some(official) = official_product_mcp_name(spec) {
        return sanitize_mcp_server_id(official);
    }
    let compact_plugin = compact_plugin_id_for_mcp(plugin_id);
    let sanitized_plugin = sanitize_mcp_segment(&compact_plugin);
    let sanitized_server = sanitize_mcp_segment(server_id);
    let combined = combine_plugin_and_server_id(&sanitized_plugin, &sanitized_server);
    let sanitized = sanitize_mcp_server_id(&combined);
    cap_projected_mcp_server_id(&sanitized, plugin_id, server_id)
}

/// Pre-sanitize identity previously written into Agent native files.
pub fn legacy_projected_mcp_server_id(plugin_id: &str, server_id: &str, spec: &Value) -> String {
    raw_projected_mcp_server_id(plugin_id, server_id, spec)
}

fn raw_projected_mcp_server_id(plugin_id: &str, server_id: &str, spec: &Value) -> String {
    official_product_mcp_name(spec)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{plugin_id}.{server_id}"))
}

fn compact_plugin_id_for_mcp(plugin_id: &str) -> String {
    if let Some(rest) = plugin_id
        .strip_prefix("dimo-plugin-")
        .filter(|rest| !rest.is_empty())
    {
        return format!("dimo-{rest}");
    }
    plugin_id.to_owned()
}

fn sanitize_mcp_segment(segment: &str) -> String {
    segment
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
                character
            } else {
                '-'
            }
        })
        .collect()
}

fn combine_plugin_and_server_id(plugin: &str, server: &str) -> String {
    if server.is_empty() {
        return plugin.to_owned();
    }
    if plugin.is_empty() {
        return server.to_owned();
    }
    let plugin_lower = plugin.to_ascii_lowercase();
    let server_lower = server.to_ascii_lowercase();
    if plugin_lower == server_lower
        || plugin_lower.ends_with(&format!("-{server_lower}"))
        || plugin_lower.ends_with(&format!("_{server_lower}"))
    {
        return plugin.to_owned();
    }
    format!("{plugin}-{server}")
}

fn cap_projected_mcp_server_id(
    sanitized: &str,
    raw_plugin_id: &str,
    raw_server_id: &str,
) -> String {
    if sanitized.len() <= MAX_PROJECTED_MCP_SERVER_ID_LEN {
        return sanitized.to_owned();
    }
    let mut hasher = Sha256::new();
    hasher.update(raw_plugin_id.as_bytes());
    hasher.update(b".");
    hasher.update(raw_server_id.as_bytes());
    let digest = hasher.finalize();
    let hash_suffix = format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    );
    debug_assert_eq!(hash_suffix.len(), PROJECTED_MCP_HASH_HEX_LEN);
    let prefix_budget = MAX_PROJECTED_MCP_SERVER_ID_LEN - 1 - PROJECTED_MCP_HASH_HEX_LEN;
    let prefix = sanitized[..prefix_budget].trim_end_matches(['-', '_']);
    if prefix.is_empty() {
        format!("_{hash_suffix}")
    } else {
        format!("{prefix}-{hash_suffix}")
    }
}

fn sanitize_mcp_server_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for (index, character) in id.chars().enumerate() {
        let allowed = character.is_ascii_alphanumeric() || character == '_' || character == '-';
        let mapped = if allowed { character } else { '-' };
        if index == 0 && !mapped.is_ascii_alphabetic() && mapped != '_' {
            out.push('_');
            if mapped != '-' {
                out.push(mapped);
            }
        } else {
            out.push(mapped);
        }
    }
    out
}

/// `--features` value consumed by `dimo-mcp`.
pub fn session_feature_arg(bits: u8) -> String {
    [
        (bits & SESSION_FEAT_FEEDBACK != 0, "feedback"),
        (bits & SESSION_FEAT_ASK != 0, "ask"),
        (bits & SESSION_FEAT_SESSIONS != 0, "sessions"),
        (bits & SESSION_FEAT_SESSION_CONTROL != 0, "session-control"),
    ]
    .into_iter()
    .filter_map(|(enabled, name)| enabled.then_some(name))
    .collect::<Vec<_>>()
    .join(",")
}

/// Static stdio spec projected into Agent native MCP files at plugin enable.
/// Session identity is not baked in; the Agent process inherits
/// `DIMO_CONVERSATION_ID`, and ACP agents still get per-session `session/new`.
pub fn host_family_stdio_spec(
    command: &str,
    product: &str,
    features: &str,
    http_base: Option<&str>,
    token: Option<&str>,
) -> Value {
    host_family_stdio_spec_with_exposure(command, product, features, http_base, token, None)
}

/// Launch arguments that give the `dimo-mcp` companion, a separate process, the
/// UI language. English is its default. A running companion keeps its language.
pub fn companion_language_args(locale: utils::ui_locale::UiLocale) -> Vec<String> {
    locale.pick(Vec::new(), vec!["--ui-language".into(), "zh-CN".into()])
}

/// Static stdio spec projected into Agent native MCP files with an optional
/// `--exposure-mode` flag (appended whenever `exposure_mode` is non-empty and
/// not `"full"`).
pub fn host_family_stdio_spec_with_exposure(
    command: &str,
    product: &str,
    features: &str,
    http_base: Option<&str>,
    token: Option<&str>,
    exposure_mode: Option<&str>,
) -> Value {
    if product == "workflow" {
        return serde_json::json!({
            "type": "stdio",
            "command": command,
            "args": [],
            "startup_timeout_sec": HOST_FAMILY_MCP_STARTUP_TIMEOUT_SEC,
        });
    }
    let mut args = vec![
        "--features".to_string(),
        features.to_string(),
        "--product".to_string(),
        product.to_string(),
        "--parent-pid".to_string(),
        std::process::id().to_string(),
    ];
    if let Some(url) = http_base.filter(|value| !value.is_empty()) {
        args.push("--server-url".to_string());
        args.push(url.to_string());
    }
    if let Some(token) = token.filter(|value| !value.is_empty()) {
        args.push("--server-token".to_string());
        args.push(token.to_string());
    }
    if let Some(mode) = exposure_mode
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("full"))
    {
        args.push("--exposure-mode".to_string());
        args.push(mode.to_string());
    }
    args.extend(companion_language_args(
        utils::ui_locale::UiLocale::current(),
    ));
    serde_json::json!({
        "type": "stdio",
        "command": command,
        "args": args,
        "startup_timeout_sec": HOST_FAMILY_MCP_STARTUP_TIMEOUT_SEC,
    })
}

/// Headline for the status-bar MCP popover.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginMcpHeadline {
    Empty,
    Running,
    Partial,
    Stopped,
    Unavailable,
}

/// One advertised tool inside a plugin MCP server.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMcpToolStatus {
    pub name: String,
    pub group: String,
}

/// One MCP server declared by a plugin.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMcpServerStatus {
    pub id: String,
    pub product: Option<String>,
    pub tools: Vec<PluginMcpToolStatus>,
}

/// Plugin row in the status-bar MCP popover.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMcpPluginStatus {
    pub plugin_id: String,
    pub name: String,
    pub description: Option<String>,
    pub enabled: bool,
    pub enable_supported: bool,
    pub mcp_count: u32,
    pub connection: String,
    pub servers: Vec<PluginMcpServerStatus>,
}

/// Snapshot consumed by the Host status-bar MCP indicator.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMcpStatusReport {
    pub state: PluginMcpHeadline,
    pub listening: bool,
    pub plugins: Vec<PluginMcpPluginStatus>,
}

/// Tools an official product MCP advertises for the given feature bits.
pub fn advertised_mcp_tools(product: &str, features: u8) -> Vec<PluginMcpToolStatus> {
    let tool = |name: &str, group: &str| PluginMcpToolStatus {
        name: name.to_owned(),
        group: group.to_owned(),
    };
    match product {
        "delegation" => vec![
            tool("orchestrator_capabilities", "delegation"),
            tool("environment_links", "delegation"),
            tool("delegate_task", "delegation"),
            tool("task_status", "delegation"),
            tool("task_cancel", "delegation"),
            tool("thread_launch", "delegation"),
            tool("create_threads", "delegation"),
            tool("thread_list", "delegation"),
            tool("thread_read", "delegation"),
            tool("thread_send", "delegation"),
            tool("thread_wait", "delegation"),
            tool("thread_interrupt", "delegation"),
            tool("thread_transfer", "delegation"),
            tool("project_list", "delegation"),
            tool("project_read", "delegation"),
            tool("project_create", "delegation"),
            tool("project_clone", "delegation"),
            tool("pending_request", "delegation"),
            tool("worktree_status", "delegation"),
            tool("worktree_switch", "delegation"),
            tool("get_session_info", "collaboration"),
            tool("list_conversations", "collaboration"),
            tool("send_session_input", "collaboration"),
            tool("create_conversation", "collaboration"),
            tool("list_spaces", "collaboration"),
            tool("read_space_messages", "collaboration"),
            tool("post_space_message", "collaboration"),
            tool("manage_bot", "collaboration"),
            tool("manage_group", "collaboration"),
            tool("ask_user_question", "collaboration"),
            tool("request_secret", "collaboration"),
            tool("request_approval", "collaboration"),
            tool("memory_search", "collaboration"),
            tool("memory_write", "collaboration"),
        ],
        "session" => {
            let mut tools = Vec::new();
            if features & SESSION_FEAT_FEEDBACK != 0 {
                tools.push(tool("check_user_feedback", "feedback"));
            }
            if features & SESSION_FEAT_ASK != 0 {
                tools.push(tool("ask_user_question", "ask"));
                tools.push(tool("request_secret", "ask"));
            }
            if features & SESSION_FEAT_SESSIONS != 0 {
                tools.push(tool("get_session_info", "sessions"));
            }
            if features & SESSION_FEAT_SESSION_CONTROL != 0 {
                tools.push(tool("send_session_input", "sessionControl"));
                tools.push(tool("cancel_session_turn", "sessionControl"));
                tools.push(tool("wait_for_session", "sessionControl"));
            }
            tools
        }
        "workflow" => [
            "workflow_source_read",
            "workflow_source_write",
            "workflow_graph_patch",
            "workflow_validate",
            "workflow_publish",
            "workflow_catalog",
            "workflow_start",
            "workflow_run_inspect",
            "workflow_debug_source",
            "workflow_debug_from_step",
            "workflow_pause_run",
            "workflow_resume_run",
            "workflow_cancel_run",
            "workflow_pause_step",
            "workflow_continue_step",
            "workflow_accept_candidate",
            "workflow_review_step",
            "workflow_decide_approval",
        ]
        .into_iter()
        .map(|name| tool(name, "workflow"))
        .collect(),
        "pulse" => [
            "pulse_catalog_inspect",
            "pulse_event_define",
            "pulse_event_emit",
            "pulse_timer_schedule",
            "pulse_rule_propose_or_save",
            "pulse_rule_dry_run",
            "pulse_thread_subscribe",
        ]
        .into_iter()
        .map(|name| tool(name, "pulse"))
        .collect(),
        "bot-coordinator" => {
            let mut tools: Vec<PluginMcpToolStatus> = [
                "bot_item_create",
                "bot_item_update",
                "bot_item_list",
                "worker_dispatch",
                "worker_batch_dispatch",
                "worker_inspect",
                "worker_steer",
                "worker_respond",
                "worker_cancel",
                "workspace_topology",
                "connector_offer",
                "memory_read",
                "memory_write",
                "memory_search",
            ]
            .into_iter()
            .map(|name| tool(name, "bot"))
            .collect();
            tools.extend(advertised_mcp_tools("browser", features));
            tools
        }
        "bot-worker" => [
            "worker_inspect",
            "workspace_topology",
            "memory_read",
            "memory_search",
        ]
        .into_iter()
        .map(|name| tool(name, "bot"))
        .collect(),
        "browser" => [
            "browser_list_tabs",
            "browser_open_tab",
            "browser_navigate",
            "browser_close_tab",
            "browser_snapshot",
            "browser_console_messages",
            "browser_screenshot",
            "browser_prefer",
            "browser_click",
            "browser_hover",
            "browser_type",
            "browser_press_key",
            "browser_select_option",
            "browser_eval",
        ]
        .into_iter()
        .map(|name| tool(name, "browser"))
        .collect(),
        "superagent" => {
            let mut tools = advertised_mcp_tools("delegation", features);
            for item in advertised_mcp_tools("session", features) {
                if !tools.iter().any(|existing| existing.name == item.name) {
                    tools.push(item);
                }
            }
            tools.extend(advertised_mcp_tools("pulse", features));
            tools.extend(advertised_mcp_tools("workflow", features));
            tools.extend(advertised_mcp_tools("browser", features));
            tools
        }
        _ => Vec::new(),
    }
}

pub(crate) fn advertised_tools_from_spec(spec: &Value) -> Vec<PluginMcpToolStatus> {
    let Some(tools) = spec.get("tools").and_then(Value::as_array) else {
        return Vec::new();
    };
    tools
        .iter()
        .filter_map(|tool| {
            if let Some(name) = tool.as_str() {
                let name = name.trim();
                if name.is_empty() {
                    return None;
                }
                return Some(PluginMcpToolStatus {
                    name: name.to_owned(),
                    group: "mcp".to_owned(),
                });
            }
            let name = tool.get("name").and_then(Value::as_str)?.trim();
            if name.is_empty() {
                return None;
            }
            let group = tool
                .get("group")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("mcp");
            Some(PluginMcpToolStatus {
                name: name.to_owned(),
                group: group.to_owned(),
            })
        })
        .collect()
}

fn sort_mcp_plugin_rows(rows: &mut [PluginMcpPluginStatus]) {
    rows.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.plugin_id.cmp(&right.plugin_id))
    });
}

fn mcp_headline(rows: &[PluginMcpPluginStatus]) -> PluginMcpHeadline {
    if rows.is_empty() {
        PluginMcpHeadline::Empty
    } else if rows.iter().any(|row| row.connection == "unavailable") {
        PluginMcpHeadline::Unavailable
    } else if rows.iter().all(|row| row.connection == "disabled") {
        PluginMcpHeadline::Stopped
    } else if rows
        .iter()
        .filter(|row| row.enabled)
        .all(|row| row.connection == "running")
        && rows.iter().any(|row| row.enabled)
    {
        PluginMcpHeadline::Running
    } else {
        PluginMcpHeadline::Partial
    }
}

/// Status-bar row for the host collaboration-space MCP.
///
/// This is not a plugin package; the enable flag is `multi_agent_enabled`.
pub fn host_collaboration_mcp_row(
    enabled: bool,
    binary_runnable: impl Fn(&str) -> bool,
) -> PluginMcpPluginStatus {
    collaboration_mcp_row(
        enabled,
        binary_runnable,
        utils::ui_locale::UiLocale::current(),
    )
}

fn collaboration_mcp_row(
    enabled: bool,
    binary_runnable: impl Fn(&str) -> bool,
    locale: utils::ui_locale::UiLocale,
) -> PluginMcpPluginStatus {
    let connection = if !enabled {
        "disabled"
    } else if !binary_runnable("dimo-mcp") {
        "unavailable"
    } else {
        "running"
    };
    PluginMcpPluginStatus {
        plugin_id: HOST_MULTI_AGENT_ID.to_owned(),
        name: locale.pick("Collaboration space", "协作空间").to_owned(),
        description: Some(
            locale
                .pick(
                    "New sessions can use delegation, roles, and collaboration spaces.",
                    "新会话可以使用委派、角色和协作空间。",
                )
                .to_owned(),
        ),
        enabled,
        enable_supported: true,
        mcp_count: 1,
        connection: connection.to_owned(),
        servers: vec![PluginMcpServerStatus {
            id: DELEGATION_MCP_NAME.to_owned(),
            product: Some("delegation".to_owned()),
            tools: advertised_mcp_tools("delegation", 0),
        }],
    }
}

/// Insert or replace the host collaboration-space row in a plugin MCP snapshot.
pub fn with_host_collaboration_mcp(
    mut report: PluginMcpStatusReport,
    enabled: bool,
    binary_runnable: impl Fn(&str) -> bool,
) -> PluginMcpStatusReport {
    report
        .plugins
        .retain(|row| row.plugin_id != HOST_MULTI_AGENT_ID);
    report
        .plugins
        .push(host_collaboration_mcp_row(enabled, binary_runnable));
    sort_mcp_plugin_rows(&mut report.plugins);
    report.state = mcp_headline(&report.plugins);
    report
}

/// Build the status-bar snapshot from installed plugins.
///
/// `binary_runnable` answers whether a Host-family binary id is a real
/// executable (non-empty). Missing binaries mark the plugin unavailable.
pub fn plugin_mcp_status_report(
    plugins: &[InstalledPlugin],
    binary_runnable: impl Fn(&str) -> bool,
) -> PluginMcpStatusReport {
    let mut rows = plugins
        .iter()
        .filter_map(|plugin| plugin_mcp_row(plugin, &binary_runnable))
        .collect::<Vec<_>>();
    sort_mcp_plugin_rows(&mut rows);

    PluginMcpStatusReport {
        state: mcp_headline(&rows),
        listening: false,
        plugins: rows,
    }
}

fn plugin_mcp_row(
    plugin: &InstalledPlugin,
    binary_runnable: &impl Fn(&str) -> bool,
) -> Option<PluginMcpPluginStatus> {
    let live_mcp = live_plugin_mcp(plugin);
    let servers_value = live_mcp.get("mcpServers").unwrap_or(&live_mcp);
    let object = servers_value.as_object()?;
    if object.is_empty() {
        return None;
    }
    let config = live_plugin_config(plugin);
    let mut servers = Vec::new();
    let mut needs_binary: Option<String> = None;
    for (id, spec) in object {
        let admitted = crate::plugin_mcp::admit_plugin_mcp(plugin.id(), id, spec, &config);
        if admitted.kind == crate::plugin_mcp::PluginMcpKind::HostFamily {
            let binary_id = spec
                .get("managedRuntime")
                .and_then(|value| value.get("binaryId"))
                .and_then(Value::as_str)
                .unwrap_or("dimo-mcp");
            needs_binary = Some(binary_id.to_owned());
        }
        servers.push(PluginMcpServerStatus {
            id: admitted.server_id,
            product: admitted.product,
            tools: admitted.tools,
        });
    }
    servers.sort_by(|left, right| left.id.cmp(&right.id));
    let enabled = plugin.activation == PluginActivation::Enabled;
    let connection = if !enabled {
        "disabled"
    } else if needs_binary
        .as_deref()
        .is_some_and(|binary_id| !binary_runnable(binary_id))
    {
        "unavailable"
    } else {
        "running"
    };
    Some(PluginMcpPluginStatus {
        plugin_id: plugin.id().to_owned(),
        name: plugin.name.clone(),
        description: plugin.description.clone(),
        enabled,
        enable_supported: true,
        mcp_count: servers.len() as u32,
        connection: connection.to_owned(),
        servers,
    })
}

pub(crate) fn live_plugin_mcp(plugin: &InstalledPlugin) -> Value {
    plugin.package.mcp.clone()
}

pub(crate) fn live_plugin_config(plugin: &InstalledPlugin) -> Value {
    std::fs::read_to_string(plugin.source.path.join("config.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| plugin.config.clone())
}

pub fn session_features_from_config(config: &Value) -> u8 {
    let flag = |name: &str, bit: u8| {
        if config.get(name).and_then(Value::as_bool) == Some(false) {
            0
        } else {
            bit
        }
    };
    flag("feedback", SESSION_FEAT_FEEDBACK)
        | flag("question", SESSION_FEAT_ASK)
        | flag("sessionInfo", SESSION_FEAT_SESSIONS)
        | flag("sessionControl", SESSION_FEAT_SESSION_CONTROL)
}

pub fn binding_has_delegation_mcp(mcp_servers_json: &str) -> bool {
    serde_json::from_str::<Vec<String>>(mcp_servers_json)
        .ok()
        .is_some_and(|names| {
            names.iter().any(|name| {
                name == SUPERAGENT_MCP_NAME
                    || name == DELEGATION_MCP_NAME
                    || name.eq_ignore_ascii_case("dimo-superagent-mcp")
                    || name.eq_ignore_ascii_case("vibex-delegation-mcp")
                    || name.eq_ignore_ascii_case("vibex-superagent-mcp")
            })
        })
}

#[cfg(test)]
#[path = "official_mcp_tests.rs"]
mod tests;
