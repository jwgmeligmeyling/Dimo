use std::{
    collections::BTreeSet,
    net::IpAddr,
    path::{Component, Path as FsPath},
    sync::{Arc, OnceLock, RwLock},
};

use application::{ApplicationCore, CommandRegistry, ConversationRepository};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Extension, OriginalUri, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use local_deployment::pty::PtyService;
use remote_protocol::{
    CapabilityId, CommandRequest, ConversationId, CreateDeviceConnectRequest, CreatePairingRequest,
    DeviceId, DevicePermissionPreset, ErrorCode, ErrorEnvelope, IssuedPairingInvitation,
    OperationId, PairingId, PairingInvitationPayload, ReachabilityOrigin, RedeemPairingRequest,
    ServerCapabilities,
};
use serde::Deserialize;
use serde_json::json;

use crate::{
    AuthStoreError, AuthenticatedCredential, ServerAuth, ServerConfig, ServerCredentials,
    ServerToken, SqliteServerAuth, auth::StaticServerAuth,
};

/// Upper bound for authenticated JSON command payloads (e.g. base64-encoded
/// image/file uploads up to ImageService's 100 MiB raw file limit plus JSON
/// envelope overhead).
pub(crate) const MAX_COMMAND_BODY_BYTES: usize = 140 * 1024 * 1024;

pub(crate) type PowerResumeHandler = Arc<
    dyn Fn(
            crate::pulse_runtime::PowerResumeCatchupRequest,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<
                        Output = Result<
                            crate::pulse_runtime::PowerResumeCatchupReport,
                            application::ApplicationError,
                        >,
                    > + Send,
            >,
        > + Send
        + Sync,
>;

pub(crate) struct ServerState<R> {
    pub(crate) auth: Arc<dyn ServerAuth>,
    pub(crate) capabilities: ServerCapabilities,
    pub(crate) core: Arc<ApplicationCore<R>>,
    pub(crate) commands: CommandRegistry<R>,
    pub(crate) config: ServerConfig,
    pub(crate) preview_proxy: crate::PreviewProxyRegistry,
    pub(crate) preview_client: reqwest::Client,
    pub(crate) pty: PtyService,
    pub(crate) events: Arc<crate::HostEventBus>,
    pub(crate) plugin_control_plane: Option<Arc<plugins::PluginControlPlane>>,
    pub(crate) idempotency_ledger: Option<crate::SqliteIdempotencyLedger>,
    pub(crate) desktop: Option<crate::desktop::DesktopRuntimeState>,
    pub(crate) bot_mcp_relay: Option<crate::bot_mcp_relay::BotMcpRelayState>,
    pub(crate) power_resume_handler: Option<PowerResumeHandler>,
    pub(crate) ws_tickets: crate::ws_ticket::WsTicketStore,
    pub(crate) secret_vault: Arc<delegation::SecretVault>,
    pub(crate) mcp_oauth: Arc<crate::mcp_oauth::McpOAuthStore>,
    pub(crate) incarnation: Arc<str>,
    pub(crate) plugin_dev_router: Option<Router>,
}

impl<R> ServerState<R> {
    pub(crate) async fn is_credential_active(
        &self,
        credential: &AuthenticatedCredential,
    ) -> Result<bool, AuthStoreError> {
        if self.desktop.is_some() && credential.is_host_console_owner() {
            return Ok(true);
        }
        self.auth.is_active(credential).await
    }

    pub(crate) async fn authenticate_bearer_token(
        &self,
        token: &str,
        headers: &HeaderMap,
    ) -> Result<Option<AuthenticatedCredential>, AuthStoreError> {
        if let Some(desktop) = self.desktop.as_ref()
            && !headers.contains_key("x-forwarded-for")
            && !headers.contains_key("x-real-ip")
            && desktop.token_digest.verifies(token)
        {
            return Ok(Some(AuthenticatedCredential::host_console_owner()));
        }
        self.auth.authenticate(token).await
    }
}

pub struct ServerRuntime<R> {
    config: ServerConfig,
    state: Arc<ServerState<R>>,
}

impl<R> ServerRuntime<R>
where
    R: ConversationRepository + Send + Sync + 'static,
{
    pub fn new(config: ServerConfig, token: ServerToken, core: ApplicationCore<R>) -> Self {
        Self::from_credentials(config, ServerCredentials::from_token(&token), core)
    }

    pub fn from_credentials(
        config: ServerConfig,
        credentials: ServerCredentials,
        core: ApplicationCore<R>,
    ) -> Self {
        Self::from_credentials_with_preview_proxy(
            config,
            credentials,
            core,
            crate::PreviewProxyRegistry::default(),
        )
    }

    pub fn from_credentials_with_preview_proxy(
        config: ServerConfig,
        credentials: ServerCredentials,
        core: ApplicationCore<R>,
        preview_proxy: crate::PreviewProxyRegistry,
    ) -> Self {
        Self::from_auth_with_preview_proxy_inner(
            config,
            Arc::new(StaticServerAuth::new(credentials)),
            core,
            preview_proxy,
            PtyService::new(),
        )
    }

    pub fn from_sqlite_auth(
        config: ServerConfig,
        pool: sqlx::SqlitePool,
        core: ApplicationCore<R>,
    ) -> Self {
        Self::from_auth_with_preview_proxy_inner(
            config,
            Arc::new(SqliteServerAuth::new(pool.clone())),
            core,
            crate::PreviewProxyRegistry::default(),
            PtyService::new(),
        )
        .with_idempotency_ledger(crate::SqliteIdempotencyLedger::new(pool))
    }

    pub fn with_idempotency_ledger(mut self, ledger: crate::SqliteIdempotencyLedger) -> Self {
        if let Some(state) = Arc::get_mut(&mut self.state) {
            state.idempotency_ledger = Some(ledger);
        }
        self
    }

    pub fn from_auth_with_preview_proxy(
        config: ServerConfig,
        auth: Arc<dyn ServerAuth>,
        core: ApplicationCore<R>,
        preview_proxy: crate::PreviewProxyRegistry,
    ) -> Self {
        Self::from_auth_with_preview_proxy_inner(
            config,
            auth,
            core,
            preview_proxy,
            PtyService::new(),
        )
    }

    fn from_auth_with_preview_proxy_inner(
        config: ServerConfig,
        auth: Arc<dyn ServerAuth>,
        core: ApplicationCore<R>,
        preview_proxy: crate::PreviewProxyRegistry,
        pty: PtyService,
    ) -> Self {
        Self::from_auth_with_events(
            config,
            auth,
            core,
            preview_proxy,
            pty,
            Arc::new(crate::HostEventBus::new()),
            application::AdapterCapabilities::server_http(),
        )
    }

    fn from_auth_with_events(
        config: ServerConfig,
        auth: Arc<dyn ServerAuth>,
        core: ApplicationCore<R>,
        preview_proxy: crate::PreviewProxyRegistry,
        pty: PtyService,
        events: Arc<crate::HostEventBus>,
        adapter: application::AdapterCapabilities,
    ) -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let host_identity_pubkey = Some(
            crate::host::connectivity::host_identity::global_host_identity().public_key_b64url(),
        );
        let capabilities = ServerCapabilities {
            server_version: config.server_version.clone(),
            protocol_version: remote_protocol::PROTOCOL_VERSION.to_string(),
            minimum_client_version: config.minimum_client_version.clone(),
            host_id: config.host_id.clone(),
            host_identity_pubkey,
            reachability: config.reachability.clone(),
            capabilities: application::DomainCommand::derived_capability_scopes(adapter)
                .into_iter()
                .map(CapabilityId::new)
                .collect(),
        };
        let core = Arc::new(core);
        Self {
            config: config.clone(),
            state: Arc::new(ServerState {
                auth,
                capabilities,
                commands: CommandRegistry::from_core(Arc::clone(&core)),
                core,
                config,
                preview_proxy,
                preview_client: crate::preview_proxy::preview_client()
                    .expect("build loopback-only preview client"),
                pty,
                events,
                plugin_control_plane: None,
                idempotency_ledger: None,
                desktop: None,
                bot_mcp_relay: None,
                power_resume_handler: None,
                ws_tickets: crate::ws_ticket::WsTicketStore::new(),
                secret_vault: Arc::new(delegation::SecretVault::new()),
                mcp_oauth: Arc::new(crate::mcp_oauth::McpOAuthStore::new_in_memory()),
                incarnation: Arc::from(uuid::Uuid::new_v4().to_string()),
                plugin_dev_router: None,
            }),
        }
    }

    pub fn with_incarnation(mut self, incarnation: impl Into<String>) -> Self {
        if let Some(state) = Arc::get_mut(&mut self.state) {
            state.incarnation = Arc::from(incarnation.into());
        }
        self
    }

    pub fn with_plugin_dev_router(mut self, router: Router) -> Self {
        if let Some(state) = Arc::get_mut(&mut self.state) {
            state.plugin_dev_router = Some(router);
        }
        self
    }

    pub fn incarnation(&self) -> &str {
        &self.state.incarnation
    }

    pub fn with_secret_vault(mut self, secret_vault: Arc<delegation::SecretVault>) -> Self {
        if let Some(state) = Arc::get_mut(&mut self.state) {
            state.secret_vault = secret_vault;
        }
        self
    }

    pub fn with_mcp_oauth(mut self, mcp_oauth: Arc<crate::mcp_oauth::McpOAuthStore>) -> Self {
        if let Some(state) = Arc::get_mut(&mut self.state) {
            state.mcp_oauth = mcp_oauth;
        }
        self
    }

    pub fn secret_vault(&self) -> Arc<delegation::SecretVault> {
        Arc::clone(&self.state.secret_vault)
    }

    pub fn mcp_oauth(&self) -> Arc<crate::mcp_oauth::McpOAuthStore> {
        Arc::clone(&self.state.mcp_oauth)
    }
}

impl ServerRuntime<application::SqliteConversationRepository> {
    pub fn from_host(
        config: ServerConfig,
        auth: Arc<dyn ServerAuth>,
        host: crate::HostRuntime,
        pty: PtyService,
    ) -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let host_identity_pubkey = Some(
            crate::host::connectivity::host_identity::global_host_identity().public_key_b64url(),
        );
        let capabilities = ServerCapabilities {
            server_version: config.server_version.clone(),
            protocol_version: remote_protocol::PROTOCOL_VERSION.to_string(),
            minimum_client_version: config.minimum_client_version.clone(),
            host_id: config.host_id.clone(),
            host_identity_pubkey,
            reachability: config.reachability.clone(),
            capabilities: host
                .remote_capability_scopes()
                .into_iter()
                .map(CapabilityId::new)
                .collect(),
        };
        let domains = host.domains.clone();
        let power_resume_handler: PowerResumeHandler = Arc::new(move |request| {
            let domains = Arc::clone(&domains);
            Box::pin(async move { domains.handle_power_resume_catchup(request).await })
        });
        Self {
            config: config.clone(),
            state: Arc::new(ServerState {
                auth,
                capabilities,
                commands: host.commands.clone(),
                core: host.core.clone(),
                config,
                preview_proxy: host.preview_proxy.clone(),
                preview_client: crate::preview_proxy::preview_client()
                    .expect("build loopback-only preview client"),
                pty,
                events: host.events.clone(),
                plugin_control_plane: Some(host.plugin_control_plane.clone()),
                idempotency_ledger: None,
                desktop: None,
                bot_mcp_relay: Some(host.bots.relay_state.clone()),
                power_resume_handler: Some(power_resume_handler),
                ws_tickets: crate::ws_ticket::WsTicketStore::new(),
                secret_vault: host.secret_vault.clone(),
                mcp_oauth: Arc::new(crate::mcp_oauth::McpOAuthStore::new_in_memory()),
                incarnation: Arc::from(uuid::Uuid::new_v4().to_string()),
                plugin_dev_router: None,
            }),
        }
    }

    pub fn with_desktop(mut self, desktop: crate::desktop::DesktopRuntimeState) -> Self {
        if let Some(state) = Arc::get_mut(&mut self.state) {
            state.desktop = Some(desktop);
            let desktop_electron = CapabilityId::new("desktop.electron");
            if !state.capabilities.capabilities.contains(&desktop_electron) {
                state.capabilities.capabilities.push(desktop_electron);
            }
        }
        self
    }

    #[cfg(test)]
    pub(crate) fn with_plugin_control_plane(
        mut self,
        plugins: Arc<plugins::PluginControlPlane>,
    ) -> Self {
        if let Some(state) = Arc::get_mut(&mut self.state) {
            state.plugin_control_plane = Some(plugins);
        }
        self
    }
}

impl<R> ServerRuntime<R>
where
    R: ConversationRepository + Send + Sync + 'static,
{
    pub const fn config(&self) -> &ServerConfig {
        &self.config
    }

    pub fn router(&self) -> Router {
        let protected = Router::new()
            .route("/capabilities", get(capabilities::<R>))
            .route("/ws", get(crate::ws::ws_handler::<R>))
            .route(
                "/call/{command}",
                post(application_call::<R>).layer(DefaultBodyLimit::max(MAX_COMMAND_BODY_BYTES)),
            )
            .merge(crate::secret_routes::secret_routes::<R>())
            .route("/auth/ws-ticket", post(issue_ws_ticket::<R>))
            .route("/auth/pairings", post(create_pairing::<R>))
            .route(
                "/auth/connect-requests/pending",
                get(list_connect_requests::<R>),
            )
            .route(
                "/auth/connect-requests/{request_id}/approve",
                post(approve_connect_request::<R>),
            )
            .route(
                "/auth/connect-requests/{request_id}/reject",
                post(reject_connect_request::<R>),
            )
            .route("/auth/devices/{device_id}", delete(revoke_device::<R>))
            .route(
                "/conversations/{conversation_id}/offline",
                get(offline_conversation::<R>),
            )
            .route(
                "/conversations/{conversation_id}/notification-summary",
                get(notification_summary::<R>),
            )
            .route("/terminals/{session_id}/output", get(terminal_output::<R>))
            .route(
                "/remote-screen/sources",
                get(crate::remote_screen::list_sources_handler::<R>),
            )
            .route(
                "/remote-screen/request-permissions",
                post(crate::remote_screen::request_permissions_handler::<R>),
            )
            .route(
                "/remote-screen/ws",
                get(crate::remote_screen::ws_stream_handler::<R>),
            )
            .nest(
                "/host/connectivity",
                crate::host::connectivity::routes::connectivity_router::<R>(),
            )
            .route_layer(middleware::from_fn_with_state(
                Arc::clone(&self.state),
                require_token::<R>,
            ));
        let plugin_artifacts = Router::new()
            .route(
                "/plugin-artifacts/{plugin_id}/{*path}",
                get(crate::plugin_artifact::serve_runtime_plugin_artifact::<R>),
            )
            .route_layer(middleware::from_fn_with_state(
                Arc::clone(&self.state),
                crate::plugin_artifact::require_plugin_artifact_token::<R>,
            ));
        let app = Router::new()
            .route("/health", get(health::<R>))
            .route("/api/v1/health", get(health::<R>))
            .route("/mcp", post(crate::secret_routes::dual_auth_mcp_handler::<R>))
            .route(
                "/api/v1/mcp",
                post(crate::secret_routes::dual_auth_mcp_handler::<R>),
            )
            .route("/api/v1/e2ee/handshake", get(health::<R>))
            .route("/api/v1/auth/pairings/redeem", post(redeem_pairing::<R>))
            .route(
                "/api/v1/auth/grant-exchange",
                post(crate::host::connectivity::routes::redeem_host_access_grant::<R>),
            )
            .route(
                "/api/v1/auth/connect-requests",
                post(create_connect_request::<R>),
            )
            .route(
                "/api/v1/auth/connect-requests/{request_id}",
                get(poll_connect_request::<R>),
            )
            .route(
                "/api/v1/previews/{lease_id}",
                get(crate::preview_proxy::proxy_root::<R>),
            )
            .route(
                "/api/v1/previews/{lease_id}/{*path}",
                get(crate::preview_proxy::proxy_path::<R>),
            )
            .nest("/api/v1", protected.merge(plugin_artifacts))
            .nest(
                "/api/pulse",
                crate::pulse_http::pulse_router::<R>(Arc::clone(&self.state)),
            );
        let mcp_oauth_admin = crate::mcp_oauth::mcp_oauth_admin_router(Arc::clone(
            &self.state.mcp_oauth,
        ))
        .route_layer(middleware::from_fn_with_state(
            Arc::clone(&self.state),
            require_token::<R>,
        ));
        let mut app = app
            .fallback(get(static_asset::<R>))
            .with_state(Arc::clone(&self.state))
            .merge(crate::mcp_oauth::mcp_oauth_public_router(Arc::clone(
                &self.state.mcp_oauth,
            )))
            .nest("/api/v1/mcp-oauth", mcp_oauth_admin)
            .nest(
                "/api/v1/product-mcp",
                crate::product_mcp::product_mcp_router(),
            );
        if let Some(desktop) = self.state.desktop.clone() {
            app = app.nest(
                "/api/v1/desktop",
                crate::desktop::routes::desktop_router(desktop),
            );
        }
        if let Some(plugin_dev_router) = self.state.plugin_dev_router.clone() {
            app = app.merge(plugin_dev_router);
        }
        if let Some(relay_state) = self.state.bot_mcp_relay.clone() {
            app = app.merge(crate::bot_mcp_relay::bot_mcp_relay_router(relay_state));
        }
        app.layer(middleware::from_fn_with_state(
            Arc::<str>::from(self.config.host_id.as_str()),
            crate::e2ee::e2ee_middleware_with_host_id,
        ))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&self.state),
            enforce_origin::<R>,
        ))
    }

    pub fn preview_proxy_registry(&self) -> crate::PreviewProxyRegistry {
        self.state.preview_proxy.clone()
    }

    pub fn commands(&self) -> &CommandRegistry<R> {
        &self.state.commands
    }

    pub fn events(&self) -> &Arc<crate::HostEventBus> {
        &self.state.events
    }
}

fn host_listen_page(path: &str) -> Response {
    let path = path.trim_start_matches('/');
    if path == "api" || path.starts_with("api/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !path.is_empty() && path != "index.html" {
        return StatusCode::NOT_FOUND.into_response();
    }
    let locale = utils::ui_locale::UiLocale::current();
    let lang = locale.pick("en", "zh-CN");
    let message = locale.pick(
        "The remote protocol is running. Present a pairing invitation from the local console; do not scan this address.",
        "远程协议已在运行。请在本机控制台出示配对邀请，不要扫描这个地址。",
    );
    let html = format!(
        r#"<!doctype html><html lang="{lang}"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Dimo Host</title><style>html,body{{margin:0;min-height:100%;background:#eef1f5;color:#46505b;font:16px/1.45 -apple-system,BlinkMacSystemFont,Segoe UI,sans-serif}}main{{box-sizing:border-box;max-width:22.5rem;margin:18vh auto 0;padding:28px 24px;border:1px solid #0b16280f;border-radius:14px;background:#fafbfc}}h1{{margin:0 0 8px;color:#1d2530;font-size:1.125rem;font-weight:600}}p{{margin:0;color:#727b85}}</style><body><main><h1>Dimo Host</h1><p>{message}</p></main></body></html>"#
    );
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        )],
        html,
    )
        .into_response()
}

async fn static_asset<R>(
    State(state): State<Arc<ServerState<R>>>,
    OriginalUri(uri): OriginalUri,
) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path == "api" || path.starts_with("api/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let relative = if path.is_empty() { "index.html" } else { path };
    let relative_path = FsPath::new(relative);
    if relative_path.is_absolute()
        || relative_path
            .components()
            .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(root) = state.config.static_root.as_ref() {
        let root = match tokio::fs::canonicalize(root).await {
            Ok(root) => root,
            Err(_) => return StatusCode::NOT_FOUND.into_response(),
        };
        let requested = root.join(relative_path);
        let selected = match tokio::fs::canonicalize(&requested).await {
            Ok(path) if path.starts_with(&root) && path.is_file() => path,
            _ => root.join("index.html"),
        };
        if !selected.starts_with(&root) || !selected.is_file() {
            return StatusCode::NOT_FOUND.into_response();
        }
        let bytes = match tokio::fs::read(&selected).await {
            Ok(bytes) => bytes,
            Err(_) => return StatusCode::NOT_FOUND.into_response(),
        };
        let content_type = match selected
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
        {
            "html" => "text/html; charset=utf-8",
            "js" => "text/javascript; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "json" => "application/json",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "woff2" => "font/woff2",
            _ => "application/octet-stream",
        };
        return (
            [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))],
            Body::from(bytes),
        )
            .into_response();
    }
    if let Some(resolver) = state.config.static_asset_resolver.as_ref() {
        let Some(asset) = resolver(relative).or_else(|| resolver("index.html")) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let content_type = HeaderValue::from_str(&asset.mime_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
        return (
            [(header::CONTENT_TYPE, content_type)],
            Body::from(asset.bytes),
        )
            .into_response();
    }
    host_listen_page(uri.path())
}

static EXTRA_BROWSER_ORIGINS: OnceLock<RwLock<BTreeSet<String>>> = OnceLock::new();

fn extra_browser_origins() -> &'static RwLock<BTreeSet<String>> {
    EXTRA_BROWSER_ORIGINS.get_or_init(|| RwLock::new(BTreeSet::new()))
}

/// Origins browsers use when the Host is reached through a published tunnel
/// whose port differs from the local listen port.
pub fn set_extra_browser_origins(origins: impl IntoIterator<Item = impl Into<String>>) {
    let Ok(mut guard) = extra_browser_origins().write() else {
        return;
    };
    guard.clear();
    guard.extend(origins.into_iter().map(Into::into));
}

static PUBLISHED_REACHABILITY: OnceLock<RwLock<Vec<ReachabilityOrigin>>> = OnceLock::new();

fn published_reachability() -> &'static RwLock<Vec<ReachabilityOrigin>> {
    PUBLISHED_REACHABILITY.get_or_init(|| RwLock::new(Vec::new()))
}

/// Active tunnel origins saved after the Host process started.
/// Pairing and capability responses merge these onto the startup snapshot.
pub fn set_published_reachability(origins: impl IntoIterator<Item = ReachabilityOrigin>) {
    let Ok(mut guard) = published_reachability().write() else {
        return;
    };
    guard.clear();
    for origin in origins {
        if guard.iter().any(|item| item.origin == origin.origin) {
            continue;
        }
        guard.push(origin);
    }
}

fn with_published_reachability(base: &[ReachabilityOrigin]) -> Vec<ReachabilityOrigin> {
    let Ok(guard) = published_reachability().read() else {
        return base.to_vec();
    };
    let mut items: Vec<ReachabilityOrigin> = Vec::new();
    for origin in guard.iter().cloned() {
        if items.iter().any(|item| item.origin == origin.origin) {
            continue;
        }
        items.push(origin);
    }
    for origin in base {
        if items.iter().any(|item| item.origin == origin.origin) {
            continue;
        }
        items.push(origin.clone());
    }
    items
}

async fn live_reachability(base: &[ReachabilityOrigin]) -> Vec<ReachabilityOrigin> {
    let mut items = with_published_reachability(base);
    for origin in crate::desktop::web_service::live_lan_origins().await {
        if !items.iter().any(|item| item.origin == origin.origin) {
            items.push(origin);
        }
    }
    items
}

async fn enforce_origin<R>(
    State(state): State<Arc<ServerState<R>>>,
    request: Request,
    next: Next,
) -> Response {
    let Some(origin) = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned)
    else {
        return next.run(request).await;
    };
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    if !origin_matches_request_host(&origin, host) && !origin_allowed(&state.config, &origin) {
        return (
            StatusCode::FORBIDDEN,
            Json(ErrorEnvelope::new(
                ErrorCode::Forbidden,
                "request origin is not allowed",
                false,
                OperationId::new(),
            )),
        )
            .into_response();
    }
    if request.method() == Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        apply_cors_headers(response.headers_mut(), &origin);
        return response;
    }
    let mut response = next.run(request).await;
    apply_cors_headers(response.headers_mut(), &origin);
    response
}

fn origin_matches_request_host(origin: &str, host_header: Option<&str>) -> bool {
    let Some(host_header) = host_header.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    let Ok(uri) = origin.parse::<axum::http::Uri>() else {
        return false;
    };
    if !matches!(uri.scheme_str(), Some("http") | Some("https")) {
        return false;
    }
    let Some(authority) = uri.authority() else {
        return false;
    };
    if authority.as_str().eq_ignore_ascii_case(host_header) {
        return true;
    }
    let origin_port = authority.port_u16().unwrap_or(match uri.scheme_str() {
        Some("https") => 443,
        _ => 80,
    });
    let (header_host, header_port) = split_host_header(host_header, origin_port);
    authority.host().eq_ignore_ascii_case(&header_host) && origin_port == header_port
}

fn split_host_header(host_header: &str, default_port: u16) -> (String, u16) {
    if let Some(rest) = host_header.strip_prefix('[')
        && let Some((host, remainder)) = rest.split_once(']')
    {
        if let Some(port) = remainder
            .strip_prefix(':')
            .and_then(|value| value.parse().ok())
        {
            return (host.to_string(), port);
        }
        return (host.to_string(), default_port);
    }
    if let Some((host, port)) = host_header.rsplit_once(':')
        && let Ok(port) = port.parse::<u16>()
        && host.chars().filter(|ch| *ch == ':').count() == 0
    {
        return (host.to_string(), port);
    }
    (host_header.to_string(), default_port)
}

fn origin_allowed(config: &ServerConfig, origin: &str) -> bool {
    if extra_browser_origins()
        .read()
        .ok()
        .is_some_and(|origins| origins.contains(origin))
    {
        return true;
    }
    if config.allowed_origins.contains(origin) || origin == utils::site_origin() {
        return true;
    }
    if config.reachability.iter().any(|item| {
        item.origin == origin
            || crate::host::connectivity::browser_origin_of(&item.origin).as_deref() == Some(origin)
    }) {
        return true;
    }
    let Ok(uri) = origin.parse::<axum::http::Uri>() else {
        return false;
    };
    if !matches!(uri.scheme_str(), Some("http") | Some("https")) {
        return false;
    }
    let Some(authority) = uri.authority() else {
        return false;
    };
    let origin_port = authority.port_u16().unwrap_or(match uri.scheme_str() {
        Some("https") => 443,
        _ => 80,
    });
    let host = authority.host();
    let listen_ip = config.listen_addr.ip();
    if is_loopback_host(host) {
        return listen_ip.is_loopback() || listen_ip.is_unspecified();
    }
    if origin_port != config.listen_addr.port() {
        return false;
    }
    let Ok(origin_ip) = host.parse::<IpAddr>() else {
        return false;
    };
    origin_ip == listen_ip || (listen_ip.is_unspecified() && is_lan_ip(origin_ip))
}

fn is_loopback_host(host: &str) -> bool {
    let host = host
        .trim_matches(|character| character == '[' || character == ']')
        .to_ascii_lowercase();
    host == "localhost"
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

fn is_lan_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_private() && !ip.is_loopback() && !ip.is_link_local() && !ip.is_multicast()
        }
        IpAddr::V6(ip) => ip.is_unique_local() && !ip.is_loopback() && !ip.is_multicast(),
    }
}

fn bearer_token(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let rest = trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
        .or_else(|| trimmed.strip_prefix("BEARER "))?;
    let token = rest.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_owned())
    }
}

fn apply_cors_headers(headers: &mut HeaderMap, origin: &str) {
    if let Ok(origin) = HeaderValue::from_str(origin) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "authorization, content-type, x-dimo-protocol-version, x-dimo-window-label, x-dimo-incarnation, x-dimo-e2ee, x-dimo-e2ee-version, x-dimo-e2ee-client-pub, x-dimo-e2ee-server-pub, x-dimo-e2ee-session, x-dimo-e2ee-auth",
        ),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static(
            "x-dimo-incarnation, x-dimo-e2ee, x-dimo-e2ee-server-pub, x-dimo-e2ee-session, x-dimo-e2ee-version, x-dimo-e2ee-host-id, x-dimo-e2ee-host-pub, x-dimo-e2ee-ts, x-dimo-e2ee-server-sig",
        ),
    );
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
}

mod handlers;

#[cfg(test)]
#[path = "tests.rs"]
mod origin_allowed_tests;

#[allow(unused_imports)]
use handlers::*;

#[allow(unused_imports)]
pub(crate) use handlers::{
    application_error_response, execute_authenticated_command, require_token,
};
