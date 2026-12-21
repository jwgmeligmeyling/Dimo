use super::*;

#[derive(Debug, Deserialize)]
pub(super) struct CallbackQuery {
    pub(super) state: Option<String>,
    pub(super) code: Option<String>,
    pub(super) error: Option<String>,
    pub(super) error_description: Option<String>,
}

pub(super) async fn handle_oauth_callback(
    State(manager): State<ConnectorOAuthManager>,
    Query(query): Query<CallbackQuery>,
) -> impl IntoResponse {
    manager.touch_loopback_activity().await;
    let (status, message, ok) = manager
        .complete_callback(query.state, query.code, query.error, query.error_description)
        .await;
    manager.schedule_post_callback_shutdown_check();
    (status, Html(render_callback_html(&message, ok)))
}

pub(super) fn render_callback_html(message: &str, ok: bool) -> String {
    let locale = utils::ui_locale::UiLocale::current();
    let title = if ok {
        locale.pick("Connected — Dimo", "已连接 — Dimo")
    } else {
        locale.pick("Authorization incomplete — Dimo", "授权未完成 — Dimo")
    };
    let html_lang = locale.pick("en", "zh-CN");
    let badge_bg = if ok { "#16a34a" } else { "#dc2626" };
    let badge_symbol = if ok { "✓" } else { "!" };
    let escaped = html_escape(message);
    format!(
        r#"<!doctype html>
<html lang="{html_lang}">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1" />
  <title>{title}</title>
  <style>
    body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; background: #f4f4f4; color: #171717; margin: 0; display: grid; place-items: center; min-height: 100vh; }}
    .card {{ background: #fff; border: 1px solid rgba(0,0,0,0.08); border-radius: 16px; padding: 32px; max-width: 440px; width: calc(100% - 32px); box-shadow: 0 8px 24px rgba(0,0,0,0.06); text-align: center; }}
    .badge {{ width: 48px; height: 48px; border-radius: 999px; background: {badge_bg}; color: #fff; display: inline-grid; place-items: center; font-size: 24px; font-weight: 700; margin-bottom: 16px; }}
    h1 {{ font-size: 18px; margin: 0 0 10px; }}
    p {{ font-size: 14px; line-height: 1.6; color: #525252; margin: 0; word-break: break-word; }}
  </style>
</head>
<body>
  <div class="card">
    <div class="badge">{badge_symbol}</div>
    <h1>{title}</h1>
    <p>{escaped}</p>
  </div>
</body>
</html>"#
    )
}

pub(super) fn html_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Resolves and (if needed) transparently refreshes the OAuth credentials stored in Host
/// [`CredentialVault`] for `account_id`.
pub async fn resolve_valid_provider_credentials(
    pool: &SqlitePool,
    vault: &Arc<dyn CredentialVault>,
    http_client: &reqwest::Client,
    account_id: &str,
) -> Result<StoredProviderCredentials, String> {
    let account = ConnectorAccountDb::get_by_id(pool, account_id)
        .await
        .map_err(|err| format!("failed to load connector account `{account_id}`: {err}"))?
        .ok_or_else(|| format!("connector account `{account_id}` not found"))?;

    if account.status != ConnectorAccountStatus::Active {
        return Err(format!(
            "connector account `{account_id}` is `{}` and cannot be used",
            account.status.as_str()
        ));
    }

    let raw = vault
        .get_secret(&account.vault_key)
        .await
        .map_err(|err| format!("failed to read credential vault: {err}"))?
        .ok_or_else(|| format!("missing stored credentials for account `{account_id}`"))?;

    let mut creds: StoredProviderCredentials = match serde_json::from_str(&raw) {
        Ok(parsed) => parsed,
        Err(_) => StoredProviderCredentials {
            provider: account.provider.clone(),
            access_token: raw.trim().to_string(),
            user_access_token: None,
            refresh_token: None,
            client_id: None,
            client_secret: None,
            token_uri: BuiltinConnectorProvider::parse(&account.provider)
                .map(|p| provider_token_url(p).to_string()),
            expires_at: None,
            scopes: Vec::new(),
            account_label: Some(account.label.clone()),
        },
    };

    if needs_token_refresh(&creds)
        && let (Some(refresh_token), Some(client_id)) =
            (creds.refresh_token.clone(), creds.client_id.clone())
    {
        let token_uri = creds
            .token_uri
            .clone()
            .or_else(|| {
                BuiltinConnectorProvider::parse(&creds.provider)
                    .map(|p| provider_token_url(p).to_string())
            })
            .unwrap_or_else(|| "https://oauth2.googleapis.com/token".to_string());

        let mut form: Vec<(&str, String)> = vec![
            ("grant_type", "refresh_token".to_string()),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
        ];
        if let Some(secret) = creds.client_secret.clone().filter(|s| !s.is_empty()) {
            form.push(("client_secret", secret));
        }

        let response = http_client
            .post(&token_uri)
            .header("Accept", "application/json")
            .form(&form)
            .send()
            .await
            .map_err(|err| format!("failed to refresh OAuth access token: {err}"))?;
        let status = response.status();
        let body: Value = response
            .json()
            .await
            .map_err(|err| format!("invalid OAuth refresh response: {err}"))?;
        if !status.is_success() || body.get("error").is_some() {
            let err_msg = body
                .get("error_description")
                .or_else(|| body.get("error"))
                .and_then(Value::as_str)
                .unwrap_or("token refresh rejected");
            return Err(format!(
                "OAuth token refresh failed ({status}): {err_msg}. Please reconnect the connector."
            ));
        }

        if let Some(new_token) = body
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            creds.access_token = new_token.to_string();
        }
        if let Some(rotated) = body
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            creds.refresh_token = Some(rotated.to_string());
        }
        if let Some(expires_in) = body.get("expires_in").and_then(Value::as_i64) {
            creds.expires_at =
                Some((Utc::now() + ChronoDuration::seconds(expires_in.max(0))).to_rfc3339());
        }

        if let Ok(serialized) = serde_json::to_string(&creds) {
            let _ = vault.set_secret(&account.vault_key, &serialized).await;
        }
    }

    Ok(creds)
}

pub(super) fn needs_token_refresh(creds: &StoredProviderCredentials) -> bool {
    let Some(raw) = creds.expires_at.as_deref() else {
        return false;
    };
    let Ok(parsed) = DateTime::parse_from_rfc3339(raw) else {
        return false;
    };
    parsed.with_timezone(&Utc) <= Utc::now() + ChronoDuration::seconds(TOKEN_REFRESH_SKEW_SECS)
}

pub fn normalize_selected_services(
    provider: BuiltinConnectorProvider,
    raw: &[String],
) -> Vec<String> {
    let allowed = provider.supported_services();
    let mut out = BTreeSet::new();
    for item in raw {
        let normalized = item.trim().to_ascii_lowercase();
        if allowed.contains(&normalized.as_str()) {
            out.insert(normalized);
        }
    }
    if out.is_empty() {
        for default_service in provider.default_services() {
            out.insert((*default_service).to_string());
        }
    }
    out.into_iter().collect()
}

pub fn scopes_for_services(
    provider: BuiltinConnectorProvider,
    selected_services: &[String],
) -> Vec<String> {
    let mut scopes = BTreeSet::new();
    match provider {
        BuiltinConnectorProvider::Google => {
            // Contacts + user email are always requested so name lookup works regardless of service selection.
            scopes.insert("https://www.googleapis.com/auth/userinfo.email".to_string());
            scopes.insert("https://www.googleapis.com/auth/contacts.readonly".to_string());
            scopes.insert("https://www.googleapis.com/auth/contacts.other.readonly".to_string());
            for svc in selected_services {
                match svc.as_str() {
                    "gmail" => {
                        scopes.insert("https://www.googleapis.com/auth/gmail.readonly".to_string());
                        scopes.insert("https://www.googleapis.com/auth/gmail.compose".to_string());
                        scopes.insert("https://www.googleapis.com/auth/gmail.send".to_string());
                    }
                    "calendar" => {
                        scopes.insert("https://www.googleapis.com/auth/calendar".to_string());
                    }
                    "drive" => {
                        scopes.insert("https://www.googleapis.com/auth/drive".to_string());
                        scopes.insert("https://www.googleapis.com/auth/documents".to_string());
                        scopes.insert("https://www.googleapis.com/auth/spreadsheets".to_string());
                    }
                    _ => {}
                }
            }
        }
        BuiltinConnectorProvider::Slack => {
            scopes.insert("users:read".to_string());
            for svc in selected_services {
                match svc.as_str() {
                    "channels_read" => {
                        scopes.insert("channels:read".to_string());
                        scopes.insert("groups:read".to_string());
                        scopes.insert("channels:history".to_string());
                        scopes.insert("groups:history".to_string());
                    }
                    "chat_write" => {
                        scopes.insert("chat:write".to_string());
                    }
                    _ => {}
                }
            }
        }
        BuiltinConnectorProvider::Linear => {
            scopes.insert("read".to_string());
            if selected_services.iter().any(|s| s == "write") {
                scopes.insert("write".to_string());
            }
        }
        BuiltinConnectorProvider::GitHub => {
            scopes.insert("read:user".to_string());
            if selected_services
                .iter()
                .any(|s| s == "repo_read" || s == "issues_prs")
            {
                scopes.insert("repo".to_string());
            }
            if selected_services.iter().any(|s| s == "actions") {
                scopes.insert("workflow".to_string());
            }
        }
    }
    scopes.into_iter().collect()
}

pub fn provider_token_url(provider: BuiltinConnectorProvider) -> &'static str {
    match provider {
        BuiltinConnectorProvider::Google => "https://oauth2.googleapis.com/token",
        BuiltinConnectorProvider::Slack => "https://slack.com/api/oauth.v2.access",
        BuiltinConnectorProvider::Linear => "https://api.linear.app/oauth/token",
        BuiltinConnectorProvider::GitHub => "https://github.com/login/oauth/access_token",
    }
}

pub fn build_authorize_url(
    provider: BuiltinConnectorProvider,
    client_id: &str,
    redirect_uri: &str,
    state_token: &str,
    code_challenge: &str,
    selected_services: &[String],
) -> BotResult<(String, Vec<String>)> {
    let scopes = scopes_for_services(provider, selected_services);
    let base = match provider {
        BuiltinConnectorProvider::Google => "https://accounts.google.com/o/oauth2/v2/auth",
        BuiltinConnectorProvider::Slack => "https://slack.com/oauth/v2/authorize",
        BuiltinConnectorProvider::Linear => "https://linear.app/oauth/authorize",
        BuiltinConnectorProvider::GitHub => "https://github.com/login/oauth/authorize",
    };

    let mut url = Url::parse(base)
        .map_err(|err| BotError::Internal(anyhow::anyhow!("invalid authorize url: {err}")))?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("client_id", client_id);
        q.append_pair("redirect_uri", redirect_uri);
        q.append_pair("response_type", "code");
        q.append_pair("state", state_token);

        match provider {
            BuiltinConnectorProvider::Google => {
                q.append_pair("scope", &scopes.join(" "));
                q.append_pair("access_type", "offline");
                q.append_pair("prompt", "consent");
                q.append_pair("include_granted_scopes", "true");
                q.append_pair("code_challenge", code_challenge);
                q.append_pair("code_challenge_method", "S256");
            }
            BuiltinConnectorProvider::Slack => {
                q.append_pair("scope", &scopes.join(","));
                if selected_services.iter().any(|s| s == "search") {
                    q.append_pair("user_scope", "search:read");
                }
            }
            BuiltinConnectorProvider::Linear => {
                q.append_pair("scope", &scopes.join(","));
                q.append_pair("code_challenge", code_challenge);
                q.append_pair("code_challenge_method", "S256");
            }
            BuiltinConnectorProvider::GitHub => {
                q.append_pair("scope", &scopes.join(" "));
            }
        }
    }

    Ok((url.to_string(), scopes))
}

pub(super) struct ExchangedToken {
    pub(super) access_token: String,
    pub(super) user_access_token: Option<String>,
    pub(super) refresh_token: Option<String>,
    pub(super) expires_in: Option<i64>,
    pub(super) scopes: Vec<String>,
    pub(super) account_hint: Option<String>,
}

pub(super) async fn exchange_authorization_code(
    http_client: &reqwest::Client,
    session: &PendingOAuthSession,
    code: &str,
) -> BotResult<ExchangedToken> {
    let token_url = session
        .custom_token_url
        .as_deref()
        .unwrap_or_else(|| provider_token_url(session.provider));
    let mut form: Vec<(&str, String)> = vec![
        ("client_id", session.client_id.clone()),
        ("code", code.to_string()),
        ("redirect_uri", session.redirect_uri.clone()),
    ];
    if let Some(secret) = session.client_secret.clone().filter(|s| !s.is_empty()) {
        form.push(("client_secret", secret));
    }
    match session.provider {
        BuiltinConnectorProvider::Google | BuiltinConnectorProvider::Linear => {
            form.push(("grant_type", "authorization_code".to_string()));
            form.push(("code_verifier", session.code_verifier.clone()));
        }
        BuiltinConnectorProvider::Slack | BuiltinConnectorProvider::GitHub => {}
    }

    let response = http_client
        .post(token_url)
        .header("Accept", "application/json")
        .form(&form)
        .send()
        .await
        .map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "OAuth token exchange network error: {err}"
            ))
        })?;
    let status = response.status();
    let body: Value = response.json().await.map_err(|err| {
        BotError::Internal(anyhow::anyhow!("invalid JSON from OAuth token endpoint: {err}"))
    })?;

    if !status.is_success() {
        let detail = body
            .get("error_description")
            .or_else(|| body.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("token exchange rejected");
        return Err(BotError::InvalidInput(format!(
            "OAuth token exchange failed ({status}): {detail}"
        )));
    }
    if session.provider == BuiltinConnectorProvider::Slack
        && body.get("ok").and_then(Value::as_bool) == Some(false)
    {
        let err = body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("slack_oauth_error");
        return Err(BotError::InvalidInput(format!(
            "Slack OAuth exchange failed: {err}"
        )));
    }
    if let Some(err) = body.get("error").and_then(Value::as_str) {
        let desc = body
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or(err);
        return Err(BotError::InvalidInput(format!(
            "OAuth exchange failed: {desc}"
        )));
    }

    let access_token = body
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            BotError::InvalidInput("OAuth provider did not return an access_token".to_string())
        })?;

    let user_access_token = body
        .get("authed_user")
        .and_then(|u| u.get("access_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let refresh_token = body
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let expires_in = body.get("expires_in").and_then(Value::as_i64);
    let scopes = body
        .get("scope")
        .and_then(Value::as_str)
        .map(|raw| {
            raw.split(|c: char| c.is_whitespace() || c == ',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let account_hint = body
        .get("team")
        .and_then(|t| t.get("name"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    Ok(ExchangedToken {
        access_token,
        user_access_token,
        refresh_token,
        expires_in,
        scopes,
        account_hint,
    })
}

pub(crate) async fn verify_provider_token(
    http_client: &reqwest::Client,
    provider: BuiltinConnectorProvider,
    access_token: &str,
    hint: Option<&str>,
) -> BotResult<String> {
    match provider {
        BuiltinConnectorProvider::Google => {
            let resp = http_client
                .get("https://www.googleapis.com/oauth2/v2/userinfo")
                .bearer_auth(access_token)
                .send()
                .await
                .map_err(|err| {
                    BotError::InvalidInput(format!("failed to verify Google token: {err}"))
                })?;
            if !resp.status().is_success() {
                return Err(BotError::InvalidInput(format!(
                    "Google token verification failed (HTTP {})",
                    resp.status()
                )));
            }
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            Ok(body
                .get("email")
                .or_else(|| body.get("name"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .or_else(|| hint.map(ToOwned::to_owned))
                .unwrap_or_else(|| "Google Account".to_string()))
        }
        BuiltinConnectorProvider::Slack => {
            let resp = http_client
                .post("https://slack.com/api/auth.test")
                .bearer_auth(access_token)
                .send()
                .await
                .map_err(|err| {
                    BotError::InvalidInput(format!("failed to verify Slack token: {err}"))
                })?;
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if body.get("ok").and_then(Value::as_bool) != Some(true) {
                let err = body
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("invalid_auth");
                return Err(BotError::InvalidInput(format!(
                    "Slack token verification failed: {err}"
                )));
            }
            let team = body.get("team").and_then(Value::as_str).unwrap_or("Slack");
            let user = body.get("user").and_then(Value::as_str).unwrap_or("");
            Ok(if user.is_empty() {
                team.to_string()
            } else {
                format!("{team} (@{user})")
            })
        }
        BuiltinConnectorProvider::Linear => {
            let auth_header = if access_token.starts_with("lin_api_") {
                access_token.to_string()
            } else {
                format!("Bearer {access_token}")
            };
            let resp = http_client
                .post("https://api.linear.app/graphql")
                .header("Authorization", auth_header)
                .json(&json!({ "query": "query { viewer { email name } }" }))
                .send()
                .await
                .map_err(|err| {
                    BotError::InvalidInput(format!("failed to verify Linear token: {err}"))
                })?;
            if !resp.status().is_success() {
                return Err(BotError::InvalidInput(format!(
                    "Linear token verification failed (HTTP {})",
                    resp.status()
                )));
            }
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if body.get("errors").is_some() {
                return Err(BotError::InvalidInput(
                    "Linear rejected the provided credential".to_string(),
                ));
            }
            let viewer = body.get("data").and_then(|d| d.get("viewer"));
            Ok(viewer
                .and_then(|v| v.get("email").or_else(|| v.get("name")))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| "Linear Workspace".to_string()))
        }
        BuiltinConnectorProvider::GitHub => {
            let resp = http_client
                .get("https://api.github.com/user")
                .bearer_auth(access_token)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .send()
                .await
                .map_err(|err| {
                    BotError::InvalidInput(format!("failed to verify GitHub token: {err}"))
                })?;
            if !resp.status().is_success() {
                return Err(BotError::InvalidInput(format!(
                    "GitHub token verification failed (HTTP {})",
                    resp.status()
                )));
            }
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            Ok(body
                .get("login")
                .and_then(Value::as_str)
                .map(|login| format!("@{login}"))
                .unwrap_or_else(|| "GitHub Account".to_string()))
        }
    }
}

pub(super) async fn verify_mcp_streamable_http_token(
    http_client: &reqwest::Client,
    mcp_url: &str,
    access_token: &str,
) -> BotResult<()> {
    let resp = http_client
        .post(mcp_url)
        .bearer_auth(access_token)
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "Dimo", "version": "1.0.0" }
            }
        }))
        .send()
        .await
        .map_err(|err| BotError::InvalidInput(format!("failed to verify MCP endpoint: {err}")))?;
    if !resp.status().is_success() {
        return Err(BotError::InvalidInput(format!(
            "MCP endpoint verification failed (HTTP {})",
            resp.status()
        )));
    }
    Ok(())
}

pub(crate) fn extract_short_account_label(
    full_label: &str,
    provider: BuiltinConnectorProvider,
) -> String {
    let prefix = format!("{} (", provider.display_name());
    if let Some(rest) = full_label.strip_prefix(&prefix)
        && let Some(inner) = rest.strip_suffix(')')
        && !inner.trim().is_empty()
    {
        return inner.trim().to_string();
    }
    full_label.trim().to_string()
}

pub(super) fn generate_random_token(num_bytes: usize) -> String {
    let mut bytes = vec![0u8; num_bytes];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(&bytes)
}

pub fn compute_pkce_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

/// Persists the Host-level Google OAuth client (`client_secret_*.json`) encrypted inside Host [`CredentialVault`].
pub async fn save_host_google_client(
    vault: &Arc<dyn CredentialVault>,
    key: &ParsedGoogleClientKey,
) -> BotResult<()> {
    let serialized = serde_json::to_string(key)
        .map_err(|err| BotError::Internal(anyhow::anyhow!("serialize google client key: {err}")))?;
    vault
        .set_secret(HOST_GOOGLE_CLIENT_VAULT_KEY, &serialized)
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!("store google client key in vault: {err}")))?;
    Ok(())
}

/// Loads the Host-level Google OAuth client (`client_secret_*.json`) from Host [`CredentialVault`].
pub async fn load_host_google_client(
    vault: &Arc<dyn CredentialVault>,
) -> BotResult<Option<ParsedGoogleClientKey>> {
    let Some(raw) = vault
        .get_secret(HOST_GOOGLE_CLIENT_VAULT_KEY)
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!("read google client key from vault: {err}")))?
    else {
        return Ok(None);
    };
    let parsed: ParsedGoogleClientKey = serde_json::from_str(&raw).map_err(|err| {
        BotError::Internal(anyhow::anyhow!("corrupt google client key in vault: {err}"))
    })?;
    Ok(Some(parsed))
}

/// Probes each selected Google API (plus Contacts) against live Google REST endpoints
/// and classifies any failures into Orca-aligned [`GoogleServiceReadinessState`] buckets.
pub async fn probe_google_services_readiness(
    http_client: &reqwest::Client,
    creds: &StoredProviderCredentials,
    selected_services: &[String],
    project_id: Option<&str>,
) -> Vec<GoogleServiceReadiness> {
    let mut services_to_probe: Vec<&'static str> = vec!["contacts"];
    for svc in selected_services {
        match svc.trim().to_ascii_lowercase().as_str() {
            "gmail" => {
                if !services_to_probe.contains(&"gmail") {
                    services_to_probe.push("gmail");
                }
            }
            "calendar" => {
                if !services_to_probe.contains(&"calendar") {
                    services_to_probe.push("calendar");
                }
            }
            "drive" => {
                if !services_to_probe.contains(&"drive") {
                    services_to_probe.push("drive");
                }
            }
            _ => {}
        }
    }

    let token = creds.access_token.as_str();
    let mut results = Vec::with_capacity(services_to_probe.len());
    for service in services_to_probe {
        let probe_url = match service {
            "contacts" => {
                "https://people.googleapis.com/v1/people/me/connections?personFields=names&pageSize=1"
            }
            "gmail" => "https://gmail.googleapis.com/gmail/v1/users/me/profile",
            "calendar" => {
                "https://www.googleapis.com/calendar/v3/users/me/calendarList?maxResults=1"
            }
            "drive" => "https://www.googleapis.com/drive/v3/about?fields=user",
            _ => continue,
        };

        let readiness = match http_client.get(probe_url).bearer_auth(token).send().await {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    crate::http_client::drain_response_body(resp).await;
                    GoogleServiceReadiness {
                        service: service.to_string(),
                        state: GoogleServiceReadinessState::Ready,
                        detail: None,
                        enable_url: None,
                    }
                } else {
                    let body_text = resp.text().await.unwrap_or_default();
                    classify_google_http_error(service, status.as_u16(), &body_text, project_id)
                }
            }
            Err(err) => GoogleServiceReadiness {
                service: service.to_string(),
                state: GoogleServiceReadinessState::CheckFailed,
                detail: Some(format!("Network error probing {service}: {err}")),
                enable_url: None,
            },
        };
        results.push(readiness);
    }

    results
}

/// Classifies a non-2xx Google REST API response into Orca's exact readiness state.
pub fn classify_google_http_error(
    service: &str,
    status_code: u16,
    body_text: &str,
    project_id: Option<&str>,
) -> GoogleServiceReadiness {
    let lower = body_text.to_ascii_lowercase();
    let extracted_message = serde_json::from_str::<Value>(body_text)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message").and_then(Value::as_str))
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| {
            let trimmed = body_text.trim();
            if trimmed.is_empty() {
                format!("HTTP {status_code}")
            } else {
                trimmed.chars().take(240).collect()
            }
        });

    let enable_url = google_api_id_for_service(service)
        .map(|api_id| build_enable_apis_url(&[api_id], project_id));

    if status_code == 401
        || lower.contains("unauthenticated")
        || lower.contains("invalid credentials")
        || lower.contains("invalid_grant")
    {
        return GoogleServiceReadiness {
            service: service.to_string(),
            state: GoogleServiceReadinessState::SignedOut,
            detail: Some(extracted_message),
            enable_url: None,
        };
    }

    if lower.contains("service_disabled")
        || lower.contains("accessnotconfigured")
        || lower.contains("has not been used in project")
        || lower.contains("api has not been used")
        || lower.contains("is disabled")
    {
        return GoogleServiceReadiness {
            service: service.to_string(),
            state: GoogleServiceReadinessState::NotEnabled,
            detail: Some(extracted_message),
            enable_url,
        };
    }

    if lower.contains("access_token_scope_insufficient")
        || lower.contains("insufficientpermissions")
        || lower.contains("insufficient permission")
        || lower.contains("insufficient authentication scopes")
    {
        return GoogleServiceReadiness {
            service: service.to_string(),
            state: GoogleServiceReadinessState::NeedsPermission,
            detail: Some(extracted_message),
            enable_url: None,
        };
    }

    if lower.contains("admin_policy_enforced")
        || lower.contains("org_internal")
        || lower.contains("blocked by admin")
        || lower.contains("blocked by your organization")
        || lower.contains("access_denied")
    {
        return GoogleServiceReadiness {
            service: service.to_string(),
            state: GoogleServiceReadinessState::AdminBlocked,
            detail: Some(extracted_message),
            enable_url: None,
        };
    }

    GoogleServiceReadiness {
        service: service.to_string(),
        state: GoogleServiceReadinessState::CheckFailed,
        detail: Some(extracted_message),
        enable_url: None,
    }
}
