use std::path::{Path, PathBuf};

use api_types::{
    AgentId, AgentModelProviderImportCandidateView, AgentModelProviderImportPreviewView,
    AgentModelProviderImportSource,
};
use db::models::agent_host_store::{self, CcSwitchProviderRow as CcSwitchRow, CcSwitchReadError};
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct ImportDraft {
    pub source_id: String,
    pub name: String,
    pub api_url: String,
    pub api_key: String,
    pub model: String,
    pub skip_reason: Option<String>,
}

pub fn cc_switch_db_path(home: &Path) -> PathBuf {
    std::env::var_os("CC_SWITCH_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".cc-switch"))
        .join("cc-switch.db")
}

pub fn cc_switch_app_type(agent_id: &AgentId) -> Option<&'static str> {
    match agent_id.as_str() {
        "claude_code" => Some("claude"),
        "codex" => Some("codex"),
        "grok" => Some("grokbuild"),
        "opencode" => Some("opencode"),
        "openclaw" => Some("openclaw"),
        "hermes" => Some("hermes"),
        "pi" => Some("pi"),
        _ => None,
    }
}

pub async fn preview_cc_switch(
    home: &Path,
    agent_id: &AgentId,
    existing_names: &[String],
) -> (PathBuf, Vec<ImportDraft>, Option<String>) {
    let path = cc_switch_db_path(home);
    let Some(app_type) = cc_switch_app_type(agent_id) else {
        return (
            path,
            Vec::new(),
            Some(utils::ui_text!(
                "This agent does not support importing from CC Switch",
                "此 Agent 不支持从 CC Switch 导入"
            )),
        );
    };
    if !path.is_file() {
        return (
            path.clone(),
            Vec::new(),
            Some(utils::ui_text!(
                "CC Switch database not found: {}",
                "未找到 CC Switch 数据库：{}",
                path.display()
            )),
        );
    }
    match read_cc_switch_providers(&path, app_type).await {
        Ok(rows) => {
            let drafts = rows
                .into_iter()
                .map(|row| annotate_duplicate(extract_cc_switch_row(agent_id, row), existing_names))
                .collect();
            (path, drafts, None)
        }
        Err(error) => (path, Vec::new(), Some(error)),
    }
}

async fn read_cc_switch_providers(path: &Path, app_type: &str) -> Result<Vec<CcSwitchRow>, String> {
    agent_host_store::read_cc_switch_providers(path, app_type)
        .await
        .map_err(|error| match error {
            CcSwitchReadError::Open(err) => utils::ui_text!(
                "Could not open the CC Switch database: {err}",
                "无法打开 CC Switch 数据库：{err}"
            ),
            CcSwitchReadError::Query(err) => utils::ui_text!(
                "Failed to read CC Switch providers: {err}",
                "读取 CC Switch 供应商失败：{err}"
            ),
        })
}

fn extract_cc_switch_row(agent_id: &AgentId, row: CcSwitchRow) -> ImportDraft {
    let mut draft = ImportDraft {
        source_id: row.id,
        name: row.name,
        api_url: String::new(),
        api_key: String::new(),
        model: String::new(),
        skip_reason: None,
    };
    if should_skip_cc_switch(&row.meta, &row.settings_config) {
        draft.skip_reason = Some(utils::ui_text!(
            "Authentication method cannot be projected",
            "无法投影的认证方式"
        ));
        return draft;
    }
    match agent_id.as_str() {
        "claude_code" => fill_claude_settings(&row.settings_config, &mut draft),
        "codex" => fill_codex_settings(&row.settings_config, &mut draft),
        "grok" => fill_grok_settings(&row.settings_config, &mut draft),
        "opencode" => fill_opencode_settings(&row.settings_config, &mut draft),
        "openclaw" => fill_openclaw_settings(&row.settings_config, &mut draft),
        "hermes" => fill_hermes_settings(&row.settings_config, &mut draft),
        "pi" => fill_pi_settings(&row.settings_config, &mut draft),
        _ => {}
    }
    if draft.skip_reason.is_none() && draft.api_url.is_empty() {
        draft.skip_reason = Some(utils::ui_text!("Missing endpoint", "缺少端点"));
    }
    draft
}

fn should_skip_cc_switch(meta: &Value, settings: &Value) -> bool {
    let provider_type = meta
        .get("providerType")
        .or_else(|| meta.get("provider_type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if matches!(
        provider_type,
        "codex_oauth" | "xai_oauth" | "github_copilot"
    ) {
        return true;
    }
    settings
        .pointer("/env/ANTHROPIC_BASE_URL")
        .and_then(Value::as_str)
        .is_some_and(|url| url.contains("chatgpt.com/backend-api/codex"))
}

fn fill_claude_settings(settings: &Value, draft: &mut ImportDraft) {
    let env = settings.get("env").unwrap_or(settings);
    draft.api_url = json_string(env, &["ANTHROPIC_BASE_URL"]);
    draft.api_key = json_string(env, &["ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"]);
    let mut mapping = serde_json::Map::new();
    for (source, key) in [
        ("main", "ANTHROPIC_MODEL"),
        ("reasoning", "ANTHROPIC_REASONING_MODEL"),
        ("haiku", "ANTHROPIC_DEFAULT_HAIKU_MODEL"),
        ("sonnet", "ANTHROPIC_DEFAULT_SONNET_MODEL"),
        ("opus", "ANTHROPIC_DEFAULT_OPUS_MODEL"),
        ("customOption", "ANTHROPIC_CUSTOM_MODEL_OPTION"),
        ("customOptionName", "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME"),
        (
            "customOptionDescription",
            "ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION",
        ),
    ] {
        let value = json_string(env, &[key]);
        if !value.is_empty() {
            mapping.insert(source.to_string(), Value::String(value));
        }
    }
    draft.model = if mapping.is_empty() {
        String::new()
    } else {
        serde_json::to_string(&mapping).unwrap_or_default()
    };
}

fn fill_codex_settings(settings: &Value, draft: &mut ImportDraft) {
    let auth = settings.get("auth").unwrap_or(settings);
    draft.api_key = json_string(auth, &["OPENAI_API_KEY"]);
    let config_text = settings
        .get("config")
        .and_then(|value| {
            value
                .as_str()
                .map(str::to_string)
                .or_else(|| serde_json::to_string_pretty(value).ok())
        })
        .unwrap_or_default();
    let table = toml::from_str::<toml::Table>(&config_text).unwrap_or_default();
    let provider = table
        .get("model_providers")
        .and_then(toml::Value::as_table)
        .and_then(|providers| {
            let active = table
                .get("model_provider")
                .and_then(toml::Value::as_str)
                .unwrap_or("");
            providers
                .get(active)
                .or_else(|| providers.values().next())
                .and_then(toml::Value::as_table)
        });
    if draft.api_key.trim().is_empty() {
        draft.api_key = provider
            .map(codex_provider_table_secret)
            .unwrap_or_default();
    }
    draft.api_url = provider
        .and_then(|provider| provider.get("base_url"))
        .and_then(toml::Value::as_str)
        .or_else(|| {
            table
                .get("openai_base_url")
                .or_else(|| table.get("api_base_url"))
                .and_then(toml::Value::as_str)
        })
        .unwrap_or("")
        .trim()
        .to_string();
    if let Some(model) = table.get("model").and_then(toml::Value::as_str) {
        draft.model = serde_json::json!({ "default_model": model }).to_string();
    }
}

fn fill_grok_settings(settings: &Value, draft: &mut ImportDraft) {
    let config_text = settings
        .get("config")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if config_text.trim().is_empty() {
        draft.skip_reason = Some(utils::ui_text!(
            "Official login state cannot be projected as a custom endpoint",
            "官方登录状态无法投影为自定义端点"
        ));
        return;
    }
    let table = toml::from_str::<toml::Table>(&config_text).unwrap_or_default();
    let default = table
        .get("models")
        .and_then(toml::Value::as_table)
        .and_then(|models| models.get("default"))
        .and_then(toml::Value::as_str)
        .unwrap_or("");
    let Some(entry) = table
        .get("model")
        .and_then(toml::Value::as_table)
        .and_then(|models| {
            models
                .get(default)
                .or_else(|| models.values().next())
                .and_then(toml::Value::as_table)
        })
    else {
        draft.skip_reason = Some(utils::ui_text!(
            "Missing endpoint or credentials",
            "缺少端点或凭据"
        ));
        return;
    };
    draft.api_url = entry
        .get("base_url")
        .and_then(toml::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    draft.api_key = entry
        .get("api_key")
        .and_then(toml::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let model_id = entry
        .get("model")
        .and_then(toml::Value::as_str)
        .unwrap_or(default)
        .to_string();
    draft.model = serde_json::json!({
        "id": model_id,
        "api_backend": entry.get("api_backend").and_then(toml::Value::as_str).unwrap_or("responses"),
        "context_window": entry.get("context_window").and_then(toml::Value::as_integer)
    })
    .to_string();
}

fn fill_opencode_settings(settings: &Value, draft: &mut ImportDraft) {
    let options = settings.get("options").unwrap_or(settings);
    draft.api_url = json_string(options, &["baseURL", "baseUrl", "base_url"]);
    draft.api_key = json_string(options, &["apiKey", "api_key"]);
    if let Some((id, model)) = settings
        .get("models")
        .and_then(Value::as_object)
        .and_then(|models| models.iter().next())
    {
        let name = model
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(id.as_str());
        draft.model = serde_json::json!({
            "id": id,
            "name": name,
            "npm": json_string(settings, &["npm"])
        })
        .to_string();
    }
}

fn fill_openclaw_settings(settings: &Value, draft: &mut ImportDraft) {
    draft.api_url = json_string(settings, &["baseUrl", "base_url"]);
    draft.api_key = json_string(settings, &["apiKey", "api_key"]);
    if let Some(model) = settings
        .get("models")
        .and_then(Value::as_array)
        .and_then(|models| models.first())
    {
        draft.model = json_string(model, &["id"]).if_empty_then(|| json_string(model, &["name"]));
    }
}

fn fill_pi_settings(settings: &Value, draft: &mut ImportDraft) {
    if let Some((id, provider)) = settings
        .get("providers")
        .and_then(Value::as_object)
        .and_then(|providers| providers.iter().next())
    {
        fill_pi_provider(id, provider, settings, draft);
        return;
    }
    let id = json_string(settings, &["id", "name"]);
    fill_pi_provider(
        if id.is_empty() { "pi" } else { &id },
        settings,
        settings,
        draft,
    );
}

fn fill_pi_provider(id: &str, provider: &Value, root: &Value, draft: &mut ImportDraft) {
    draft.api_url = json_string(provider, &["baseUrl", "base_url"]);
    draft.api_key = json_string(provider, &["apiKey", "api_key"]).if_empty_then(|| {
        json_string(root, &["apiKey", "api_key"]).if_empty_then(|| {
            root.get("auth")
                .and_then(Value::as_object)
                .and_then(|auth| auth.get(id))
                .map(|entry| json_string(entry, &["key", "apiKey", "api_key"]))
                .unwrap_or_default()
        })
    });
    let api = json_string(provider, &["api"]).if_empty_then(|| "openai-responses".to_string());
    let model = provider
        .get("models")
        .and_then(Value::as_array)
        .and_then(|models| models.first())
        .map(|entry| json_string(entry, &["id"]))
        .unwrap_or_else(|| json_string(provider, &["model", "defaultModel"]));
    draft.model = serde_json::json!({ "id": model, "api": api }).to_string();
}

fn fill_hermes_settings(settings: &Value, draft: &mut ImportDraft) {
    draft.api_url = json_string(settings, &["base_url", "baseUrl"]);
    draft.api_key = json_string(settings, &["api_key", "apiKey"]);
    if let Some(model) = settings
        .get("models")
        .and_then(Value::as_array)
        .and_then(|models| models.first())
    {
        draft.model = json_string(model, &["id"]);
    } else {
        draft.model = json_string(settings, &["name"]);
    }
}

trait IfEmpty {
    fn if_empty_then(self, fallback: impl FnOnce() -> String) -> String;
}

impl IfEmpty for String {
    fn if_empty_then(self, fallback: impl FnOnce() -> String) -> String {
        if self.trim().is_empty() {
            fallback()
        } else {
            self
        }
    }
}

fn codex_provider_table_secret(provider: &toml::Table) -> String {
    ["api_key", "experimental_bearer_token"]
        .into_iter()
        .find_map(|key| {
            provider
                .get(key)
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default()
}

fn json_string(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| {
            value
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|item| !item.is_empty())
        })
        .unwrap_or("")
        .to_string()
}

pub fn annotate_duplicate(mut draft: ImportDraft, existing_names: &[String]) -> ImportDraft {
    if draft.skip_reason.is_none()
        && existing_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&draft.name))
    {
        draft.skip_reason = Some(utils::ui_text!(
            "A preset with the same name already exists",
            "已存在同名预设"
        ));
    }
    draft
}

pub fn drafts_to_preview(
    agent_id: AgentId,
    source: AgentModelProviderImportSource,
    source_path: Option<String>,
    drafts: Vec<ImportDraft>,
    error: Option<String>,
) -> AgentModelProviderImportPreviewView {
    AgentModelProviderImportPreviewView {
        agent_id,
        source,
        source_path,
        candidates: drafts.iter().map(ImportDraft::to_view).collect(),
        error,
    }
}

impl ImportDraft {
    pub fn to_view(&self) -> AgentModelProviderImportCandidateView {
        AgentModelProviderImportCandidateView {
            source_id: self.source_id.clone(),
            name: self.name.clone(),
            api_url: self.api_url.clone(),
            model: self.model.clone(),
            credential_present: !self.api_key.trim().is_empty(),
            skip_reason: self.skip_reason.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_codex_oauth_and_chatgpt_reverse_proxy() {
        let oauth = extract_cc_switch_row(
            &AgentId::parse("claude_code").unwrap(),
            CcSwitchRow {
                id: "oauth".into(),
                name: "Codex OAuth".into(),
                settings_config: serde_json::json!({
                    "env": { "ANTHROPIC_BASE_URL": "https://api.example.com" }
                }),
                meta: serde_json::json!({ "providerType": "codex_oauth" }),
            },
        );
        assert_eq!(
            oauth.skip_reason.as_deref(),
            Some("Authentication method cannot be projected")
        );

        let proxy = extract_cc_switch_row(
            &AgentId::parse("claude_code").unwrap(),
            CcSwitchRow {
                id: "proxy".into(),
                name: "ChatGPT Relay".into(),
                settings_config: serde_json::json!({
                    "env": {
                        "ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex",
                        "ANTHROPIC_API_KEY": "secret"
                    }
                }),
                meta: serde_json::json!({}),
            },
        );
        assert_eq!(
            proxy.skip_reason.as_deref(),
            Some("Authentication method cannot be projected")
        );
    }

    #[test]
    fn extracts_claude_env_and_marks_duplicate_names() {
        let draft = extract_cc_switch_row(
            &AgentId::parse("claude_code").unwrap(),
            CcSwitchRow {
                id: "deepseek".into(),
                name: "DeepSeek".into(),
                settings_config: serde_json::json!({
                    "env": {
                        "ANTHROPIC_BASE_URL": "https://api.deepseek.com",
                        "ANTHROPIC_AUTH_TOKEN": "sk-test",
                        "ANTHROPIC_MODEL": "deepseek-chat"
                    }
                }),
                meta: serde_json::json!({}),
            },
        );
        assert!(draft.skip_reason.is_none());
        assert_eq!(draft.api_url, "https://api.deepseek.com");
        assert_eq!(draft.api_key, "sk-test");
        assert!(draft.model.contains("deepseek-chat"));
        let skipped = annotate_duplicate(draft, &["deepseek".to_string()]);
        assert_eq!(
            skipped.skip_reason.as_deref(),
            Some("A preset with the same name already exists")
        );
    }

    #[test]
    fn extracts_codex_auth_and_toml_config() {
        let draft = extract_cc_switch_row(
            &AgentId::parse("codex").unwrap(),
            CcSwitchRow {
                id: "gw".into(),
                name: "Gateway".into(),
                settings_config: serde_json::json!({
                    "auth": { "OPENAI_API_KEY": "sk-codex" },
                    "config": "model = \"gpt-5.4\"\nmodel_provider = \"custom\"\n[model_providers.custom]\nbase_url = \"https://gateway.example/v1\"\n"
                }),
                meta: serde_json::json!({}),
            },
        );
        assert!(draft.skip_reason.is_none());
        assert_eq!(draft.api_url, "https://gateway.example/v1");
        assert_eq!(draft.api_key, "sk-codex");
        assert!(draft.model.contains("gpt-5.4"));
    }

    #[test]
    fn extracts_codex_experimental_bearer_token_from_the_provider_table() {
        let draft = extract_cc_switch_row(
            &AgentId::parse("codex").unwrap(),
            CcSwitchRow {
                id: "gw".into(),
                name: "BeeAPI".into(),
                settings_config: serde_json::json!({
                    "auth": {},
                    "config": "model_provider = \"custom\"\n[model_providers.custom]\nbase_url = \"https://beeapi.ai/v1\"\nexperimental_bearer_token = \"sk-bee\"\nrequires_openai_auth = false\n"
                }),
                meta: serde_json::json!({}),
            },
        );
        assert!(draft.skip_reason.is_none());
        assert_eq!(draft.api_url, "https://beeapi.ai/v1");
        assert_eq!(draft.api_key, "sk-bee");
    }

    #[test]
    fn extracts_pi_provider_entries() {
        let draft = extract_cc_switch_row(
            &AgentId::parse("pi").unwrap(),
            CcSwitchRow {
                id: "gw".into(),
                name: "Gateway".into(),
                settings_config: serde_json::json!({
                    "providers": {
                        "private": {
                            "baseUrl": "https://private.example/v1",
                            "api": "openai-responses",
                            "models": [{ "id": "private-model" }]
                        }
                    },
                    "auth": { "private": { "type": "api_key", "key": "sk-pi" } }
                }),
                meta: serde_json::json!({}),
            },
        );
        assert!(draft.skip_reason.is_none());
        assert_eq!(draft.api_url, "https://private.example/v1");
        assert_eq!(draft.api_key, "sk-pi");
        assert!(draft.model.contains("private-model"));
        assert!(draft.model.contains("openai-responses"));
    }
}
