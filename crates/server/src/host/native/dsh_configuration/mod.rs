use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

use agents::NativeFileMutation;
use api_types::{
    DshCatalogProviderView, DshExtensionKind, DshPluginSummaryView, DshPluginView, DshProviderKind,
    DshProviderModelView, DshProviderSaveRequest, DshProviderView, DshProvidersView,
};
use serde_yaml::Value;

pub const OFFICIAL_PROVIDER_ID: &str = "deepseek-official";
pub const OFFICIAL_API_KEY_ENV: &str = "DEEPSEEK_API_KEY";
pub const OFFICIAL_BASE_URL: &str = "https://api.deepseek.com";
pub const OFFICIAL_ANTHROPIC_BASE_URL: &str = "https://api.deepseek.com/anthropic";
pub const DEFAULT_OFFICIAL_MODEL: &str = "deepseek-v4-flash";
pub const ACP_PROVIDER_ENV: &str = "DEEPSEEK_ACP_PROVIDER";
pub const ACP_MODEL_ENV: &str = "DEEPSEEK_ACP_MODEL";
pub const BASE_URL_ENV: &str = "DEEPSEEK_BASE_URL";
pub const DSH_PROFILE: &str = "default";
const DSH_CLI_PACKAGE: &str = "@deepseek-ai/dsh@0.1.0-rc.6";
const PLUGIN_OPERATION_TIMEOUT: Duration = Duration::from_secs(180);
const RESERVED_PLUGIN: &str = "@deepseek-ai/dsh-base";

pub fn is_official_base_url(url: &str) -> bool {
    let normalized = url.trim().trim_end_matches('/');
    normalized.eq_ignore_ascii_case(OFFICIAL_BASE_URL)
        || normalized.eq_ignore_ascii_case(OFFICIAL_ANTHROPIC_BASE_URL)
}

const OFFICIAL_MODELS: &[(&str, &str)] = &[
    ("deepseek-v4-flash", "DeepSeek-V4-Flash"),
    ("deepseek-v4-pro", "DeepSeek-V4-Pro"),
];

const CUSTOM_APIS: &[&str] = &["openai-completions", "openai-responses"];

const CATALOG_PROVIDERS: &[(&str, &str, &str)] = &[
    ("anthropic", "Anthropic", "ANTHROPIC_API_KEY"),
    ("openai", "OpenAI", "OPENAI_API_KEY"),
    ("google", "Google Gemini", "GEMINI_API_KEY"),
    ("openrouter", "OpenRouter", "OPENROUTER_API_KEY"),
    ("groq", "Groq", "GROQ_API_KEY"),
    ("cerebras", "Cerebras", "CEREBRAS_API_KEY"),
    ("mistral", "Mistral", "MISTRAL_API_KEY"),
    ("together", "Together AI", "TOGETHER_API_KEY"),
    ("fireworks", "Fireworks", "FIREWORKS_API_KEY"),
    ("xai", "xAI", "XAI_API_KEY"),
    ("deepseek", "DeepSeek", "DEEPSEEK_API_KEY"),
];

static PLUGIN_OPERATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub struct DshPaths {
    pub home: PathBuf,
    pub settings: PathBuf,
    pub credentials: PathBuf,
    pub profile_dir: PathBuf,
}

pub fn resolve_paths(user_home: &Path, environment: &HashMap<String, String>) -> DshPaths {
    let home = environment
        .get("DSH_HOME")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| expand_home(user_home, value))
        .or_else(|| {
            std::env::var("DSH_HOME")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .map(|value| expand_home(user_home, &value))
        })
        .unwrap_or_else(|| user_home.join(".dsh"));
    DshPaths {
        settings: home.join("settings.yaml"),
        credentials: home.join(".credentials.yaml"),
        profile_dir: home.join("profiles").join(DSH_PROFILE),
        home,
    }
}

pub fn catalog() -> Vec<DshCatalogProviderView> {
    CATALOG_PROVIDERS
        .iter()
        .map(|(id, name, env)| DshCatalogProviderView {
            id: (*id).to_string(),
            name: (*name).to_string(),
            api_key_env: (*env).to_string(),
        })
        .collect()
}

pub fn load_providers(
    paths: &DshPaths,
    default_provider: Option<&str>,
    default_model: Option<&str>,
) -> Result<DshProvidersView, String> {
    let settings = read_yaml_mapping(&paths.settings)?;
    let mut credentials = read_yaml_mapping(&paths.credentials)?;
    if paths.credentials.exists()
        && sanitize_credentials_mapping(&mut credentials)
        && let Ok(serialized) = serde_yaml::to_string(&Value::Mapping(credentials.clone()))
    {
        let _ = std::fs::write(&paths.credentials, serialized);
    }
    Ok(providers_from_maps(
        paths,
        &settings,
        &credentials,
        default_provider,
        default_model,
    ))
}

fn providers_from_maps(
    paths: &DshPaths,
    settings: &serde_yaml::Mapping,
    credentials: &serde_yaml::Mapping,
    default_provider: Option<&str>,
    default_model: Option<&str>,
) -> DshProvidersView {
    let mut providers = vec![official_provider(settings, credentials)];
    let mut seen = HashSet::from([OFFICIAL_PROVIDER_ID.to_string()]);
    if let Some(configured) = settings
        .get(Value::String("llm-pi-ai".into()))
        .and_then(Value::as_mapping)
        .and_then(|section| section.get(Value::String("providers".into())))
        .and_then(Value::as_mapping)
    {
        let mut ids = configured
            .keys()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>();
        ids.sort();
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            let Some(entry) = configured
                .get(Value::String(id.clone()))
                .and_then(Value::as_mapping)
            else {
                continue;
            };
            providers.push(project_pi_provider(&id, entry, credentials));
        }
    }

    let requested_default = default_provider
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let default_provider = match requested_default.as_deref() {
        Some(id)
            if id != OFFICIAL_PROVIDER_ID && providers.iter().any(|provider| provider.id == id) =>
        {
            id.to_string()
        }
        _ => projected_custom_provider_id(&providers)
            .unwrap_or_else(|| OFFICIAL_PROVIDER_ID.to_string()),
    };
    let default_model = default_model
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            providers
                .iter()
                .find(|provider| provider.id == default_provider)
                .and_then(|provider| provider.models.first().map(|model| model.id.clone()))
        })
        .unwrap_or_else(|| DEFAULT_OFFICIAL_MODEL.to_string());

    DshProvidersView {
        settings_path: paths.settings.display().to_string(),
        credentials_path: paths.credentials.display().to_string(),
        default_provider,
        default_model,
        providers,
        catalog: catalog(),
    }
}

pub fn save_provider(
    paths: &DshPaths,
    request: DshProviderSaveRequest,
) -> Result<(DshProvidersView, Vec<NativeFileMutation>), String> {
    let id = normalize_provider_id(&request.id)?;
    let (mut settings, settings_original) = read_yaml_state(&paths.settings)?;
    let (mut credentials, credentials_original) = read_yaml_state(&paths.credentials)?;
    sanitize_credentials_mapping(&mut credentials);
    let kind = provider_kind(&id);
    match kind {
        DshProviderKind::Official => apply_official_provider(&mut settings, &request)?,
        DshProviderKind::Catalog | DshProviderKind::Custom => {
            apply_pi_provider(&mut settings, &id, kind, &request)?;
        }
    }
    let env_key_name = api_key_env_for(&id, &request);
    if let Some(api_key) = request
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        validate_secret(api_key)?;
        write_credential_ref(&mut credentials, &env_key_name, api_key);
        if request.set_default && kind != DshProviderKind::Official {
            write_credential_ref(&mut credentials, OFFICIAL_API_KEY_ENV, api_key);
        }
    } else if request.set_default
        && kind != DshProviderKind::Official
        && let Some(existing_key) = read_credential_ref(&credentials, &env_key_name)
    {
        write_credential_ref(&mut credentials, OFFICIAL_API_KEY_ENV, &existing_key);
    }
    if request.set_default && kind != DshProviderKind::Official {
        apply_official_provider(
            &mut settings,
            &DshProviderSaveRequest {
                id: OFFICIAL_PROVIDER_ID.to_string(),
                display_name: None,
                notes: None,
                api: None,
                base_url: request.base_url.clone(),
                api_key: None,
                models: request.models.clone(),
                set_default: false,
                default_model: request.default_model.clone(),
            },
        )?;
    }

    let mutations = vec![
        yaml_mutation(&paths.settings, settings_original, &settings, false)?,
        yaml_mutation(&paths.credentials, credentials_original, &credentials, true)?,
    ];
    let default_provider = if request.set_default {
        Some(id.as_str())
    } else {
        None
    };
    let default_model = request
        .default_model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    Ok((
        providers_from_maps(
            paths,
            &settings,
            &credentials,
            default_provider,
            default_model,
        ),
        mutations,
    ))
}

pub type DshProviderDelete = (
    DshProvidersView,
    Vec<NativeFileMutation>,
    BTreeMap<String, Option<String>>,
);

pub fn delete_provider(
    paths: &DshPaths,
    provider_id: &str,
    environment: &HashMap<String, String>,
) -> Result<DshProviderDelete, String> {
    let id = normalize_provider_id(provider_id)?;
    if id == OFFICIAL_PROVIDER_ID {
        return Err(utils::ui_text!(
            "The official DeepSeek provider cannot be deleted",
            "不能删除官方 DeepSeek Provider"
        ));
    }
    let (mut settings, settings_original) = read_yaml_state(&paths.settings)?;
    let (mut credentials, credentials_original) = read_yaml_state(&paths.credentials)?;
    sanitize_credentials_mapping(&mut credentials);
    let (removed_url, removed_model_ids) = pi_provider_snapshot(&settings, &id);
    let removed_env = remove_pi_provider(&mut settings, &id);
    if let Some(env_name) = removed_env.filter(|name| name != OFFICIAL_API_KEY_ENV)
        && !credential_still_referenced(&settings, &env_name)
    {
        remove_credential_ref(&mut credentials, &env_name);
    }
    let released = removed_url.as_deref().is_some_and(|url| {
        !url.is_empty()
            && !is_official_base_url(url)
            && !provider_base_url_still_used(&settings, url)
    });
    let reverted = released
        && removed_url.as_deref().is_some_and(|url| {
            revert_projected_official_endpoint(&mut settings, url, &removed_model_ids)
        });
    let mut env_updates = BTreeMap::new();
    if released {
        let env_matches = removed_url.as_deref().is_some_and(|url| {
            environment
                .get(BASE_URL_ENV)
                .is_some_and(|current| normalized_base_url(current).eq_ignore_ascii_case(url))
        });
        if env_matches {
            env_updates.insert(BASE_URL_ENV.to_string(), None);
        }
        if reverted || env_matches {
            let active_model = environment
                .get(ACP_MODEL_ENV)
                .map(|value| value.trim())
                .filter(|value| !value.is_empty());
            if active_model.is_some_and(|model| removed_model_ids.iter().any(|id| id == model)) {
                env_updates.insert(
                    ACP_MODEL_ENV.to_string(),
                    Some(DEFAULT_OFFICIAL_MODEL.to_string()),
                );
            }
        }
    }
    let default_model_owned = match env_updates.get(ACP_MODEL_ENV) {
        Some(model) => model.clone(),
        None => environment.get(ACP_MODEL_ENV).cloned(),
    };
    let mutations = vec![
        yaml_mutation(&paths.settings, settings_original, &settings, false)?,
        yaml_mutation(&paths.credentials, credentials_original, &credentials, true)?,
    ];
    Ok((
        providers_from_maps(
            paths,
            &settings,
            &credentials,
            None,
            default_model_owned.as_deref(),
        ),
        mutations,
        env_updates,
    ))
}

fn projected_custom_provider_id(providers: &[DshProviderView]) -> Option<String> {
    let official_url = providers
        .iter()
        .find(|provider| provider.id == OFFICIAL_PROVIDER_ID)
        .and_then(|provider| provider.base_url.as_deref())
        .map(normalized_base_url)
        .filter(|url| !url.is_empty() && !is_official_base_url(url))?;
    let matches = providers
        .iter()
        .filter(|provider| {
            provider.id != OFFICIAL_PROVIDER_ID
                && provider
                    .base_url
                    .as_deref()
                    .is_some_and(|url| normalized_base_url(url).eq_ignore_ascii_case(&official_url))
        })
        .map(|provider| provider.id.clone())
        .collect::<Vec<_>>();
    if matches.len() == 1 {
        matches.into_iter().next()
    } else {
        None
    }
}

fn normalized_base_url(value: &str) -> String {
    value.trim().trim_end_matches('/').to_string()
}

fn pi_provider_snapshot(settings: &serde_yaml::Mapping, id: &str) -> (Option<String>, Vec<String>) {
    let Some(entry) = settings
        .get(Value::String("llm-pi-ai".into()))
        .and_then(Value::as_mapping)
        .and_then(|section| section.get(Value::String("providers".into())))
        .and_then(Value::as_mapping)
        .and_then(|providers| providers.get(Value::String(id.to_string())))
        .and_then(Value::as_mapping)
    else {
        return (None, Vec::new());
    };
    (
        entry
            .get(Value::String("baseURL".into()))
            .and_then(Value::as_str)
            .map(normalized_base_url)
            .filter(|url| !url.is_empty()),
        yaml_model_ids(entry),
    )
}

fn yaml_model_ids(entry: &serde_yaml::Mapping) -> Vec<String> {
    entry
        .get(Value::String("models".into()))
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model
                .as_mapping()
                .and_then(|entry| entry.get(Value::String("id".into())))
                .and_then(Value::as_str)
                .or_else(|| model.as_str())?;
            let id = id.trim();
            (!id.is_empty()).then(|| id.to_string())
        })
        .collect()
}

fn provider_base_url_still_used(settings: &serde_yaml::Mapping, url: &str) -> bool {
    settings
        .get(Value::String("llm-pi-ai".into()))
        .and_then(Value::as_mapping)
        .and_then(|section| section.get(Value::String("providers".into())))
        .and_then(Value::as_mapping)
        .into_iter()
        .flat_map(serde_yaml::Mapping::values)
        .filter_map(Value::as_mapping)
        .any(|entry| {
            entry
                .get(Value::String("baseURL".into()))
                .and_then(Value::as_str)
                .is_some_and(|candidate| normalized_base_url(candidate).eq_ignore_ascii_case(url))
        })
}

fn revert_projected_official_endpoint(
    settings: &mut serde_yaml::Mapping,
    removed_url: &str,
    removed_model_ids: &[String],
) -> bool {
    let Some(section) = settings
        .get_mut(Value::String("llm-deepseek".into()))
        .and_then(Value::as_mapping_mut)
    else {
        return false;
    };
    let matches = section
        .get(Value::String("baseURL".into()))
        .and_then(Value::as_str)
        .is_some_and(|url| normalized_base_url(url).eq_ignore_ascii_case(removed_url));
    if !matches {
        return false;
    }
    let official_ids = yaml_model_ids(section);
    section.remove(Value::String("baseURL".into()));
    if !removed_model_ids.is_empty()
        && same_model_ids(&official_ids, removed_model_ids)
        && let Ok(sequence) = model_sequence(&official_models())
    {
        section.insert(Value::String("models".into()), Value::Sequence(sequence));
    }
    true
}

fn same_model_ids(left: &[String], right: &[String]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut left = left.to_vec();
    let mut right = right.to_vec();
    left.sort();
    right.sort();
    left == right
}

pub fn resolve_stored_api_key(
    paths: &DshPaths,
    provider_id: Option<&str>,
    environment: &HashMap<String, String>,
) -> Option<String> {
    let settings = read_yaml_mapping(&paths.settings).unwrap_or_default();
    let credentials = read_yaml_mapping(&paths.credentials).unwrap_or_default();
    let mut candidate_envs = Vec::new();
    if let Some(id) = provider_id.map(str::trim).filter(|value| !value.is_empty()) {
        if id == OFFICIAL_PROVIDER_ID {
            if let Some(configured_env) = settings
                .get(Value::String("llm-deepseek".into()))
                .and_then(Value::as_mapping)
                .and_then(|section| section.get(Value::String("apiKeyEnv".into())))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                candidate_envs.push(configured_env.to_string());
            }
        } else if let Some(configured_env) = settings
            .get(Value::String("llm-pi-ai".into()))
            .and_then(Value::as_mapping)
            .and_then(|section| section.get(Value::String("providers".into())))
            .and_then(Value::as_mapping)
            .and_then(|providers| providers.get(Value::String(id.to_string())))
            .and_then(Value::as_mapping)
            .and_then(|entry| entry.get(Value::String("apiKeyEnv".into())))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            candidate_envs.push(configured_env.to_string());
        }
        candidate_envs.push(api_key_env_for_id(id));
    }
    candidate_envs.push(OFFICIAL_API_KEY_ENV.to_string());

    for env_name in &candidate_envs {
        if let Some(key) = read_credential_ref(&credentials, env_name) {
            return Some(key);
        }
        if let Some(key) = environment
            .get(env_name)
            .map(String::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Some(key.to_string());
        }
    }
    None
}

pub fn resolve_stored_base_url(paths: &DshPaths, provider_id: Option<&str>) -> String {
    let settings = read_yaml_mapping(&paths.settings).unwrap_or_default();
    if let Some(id) = provider_id.map(str::trim).filter(|value| !value.is_empty())
        && id != OFFICIAL_PROVIDER_ID
        && let Some(url) = settings
            .get(Value::String("llm-pi-ai".into()))
            .and_then(Value::as_mapping)
            .and_then(|section| section.get(Value::String("providers".into())))
            .and_then(Value::as_mapping)
            .and_then(|providers| providers.get(Value::String(id.to_string())))
            .and_then(Value::as_mapping)
            .and_then(|entry| entry.get(Value::String("baseURL".into())))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    {
        return url.trim_end_matches('/').to_string();
    }
    if let Some(url) = settings
        .get(Value::String("llm-deepseek".into()))
        .and_then(Value::as_mapping)
        .and_then(|section| section.get(Value::String("baseURL".into())))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return url.trim_end_matches('/').to_string();
    }
    OFFICIAL_BASE_URL.to_string()
}

pub async fn discover_models(
    paths: &DshPaths,
    base_url: &str,
    api_key: Option<&str>,
    provider_id: Option<&str>,
    environment: &HashMap<String, String>,
) -> Result<Vec<DshProviderModelView>, String> {
    let effective_base_url = if base_url.trim().is_empty() {
        resolve_stored_base_url(paths, provider_id)
    } else {
        base_url.trim().to_string()
    };
    let endpoints = normalize_models_urls(&effective_base_url)?;
    let key = api_key
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| resolve_stored_api_key(paths, provider_id, environment))
        .unwrap_or_default();
    if !key.is_empty() {
        validate_secret(&key)?;
    }
    let mut last_error = utils::ui_text!("Failed to read model catalog", "读取模型目录失败");
    for (index, endpoint) in endpoints.iter().enumerate() {
        let parsed = url::Url::parse(endpoint)
            .map_err(|_| utils::ui_text!("Invalid base URL", "Base URL 无效"))?;
        let client =
            crate::host::native::local_http::client_for_url(&parsed, Duration::from_secs(15))?;
        let mut req = client.get(endpoint).timeout(Duration::from_secs(15));
        if !key.is_empty() {
            req = req
                .bearer_auth(&key)
                .header("x-api-key", &key)
                .header("anthropic-version", "2023-06-01");
        }
        let response = match req.send().await {
            Ok(resp) => resp,
            Err(error) => {
                last_error = utils::ui_text!(
                    "Failed to read model catalog: {error}",
                    "读取模型目录失败：{error}"
                );
                if index + 1 < endpoints.len() {
                    continue;
                }
                return Err(last_error);
            }
        };
        if !response.status().is_success() {
            last_error = utils::ui_text!(
                "Failed to read model catalog: HTTP {}",
                "读取模型目录失败：HTTP {}",
                response.status().as_u16()
            );
            if index + 1 < endpoints.len() {
                continue;
            }
            return Err(last_error);
        }
        let body = match response.json::<serde_json::Value>().await {
            Ok(json) => json,
            Err(error) => {
                last_error = utils::ui_text!(
                    "Failed to parse model catalog: {error}",
                    "解析模型目录失败：{error}"
                );
                if index + 1 < endpoints.len() {
                    continue;
                }
                return Err(last_error);
            }
        };
        let items = body
            .get("data")
            .and_then(serde_json::Value::as_array)
            .or_else(|| body.get("models").and_then(serde_json::Value::as_array))
            .or_else(|| body.as_array());
        let mut models = items
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let id = entry
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| entry.as_str())?
                    .trim();
                if id.is_empty() {
                    return None;
                }
                let id = id.strip_prefix("models/").unwrap_or(id);
                Some(DshProviderModelView {
                    id: id.to_string(),
                    name: entry
                        .get("name")
                        .or_else(|| entry.get("display_name"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string),
                })
            })
            .collect::<Vec<_>>();
        models.sort_by(|left, right| left.id.cmp(&right.id));
        models.dedup_by(|left, right| left.id == right.id);
        return Ok(models);
    }
    Err(last_error)
}

pub fn load_plugins(paths: &DshPaths) -> Result<DshPluginSummaryView, String> {
    let mut plugins = Vec::new();
    let mut seen = HashSet::new();
    let profiles_root = paths.home.join("profiles");
    if let Ok(entries) = std::fs::read_dir(&profiles_root) {
        let mut names = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect::<Vec<_>>();
        names.sort();
        for name in names {
            let profile_dir = profiles_root.join(&name);
            let manifest = profile_dir.join("package.json");
            if let Ok(bytes) = std::fs::read(&manifest) {
                for plugin in parse_profile_plugins(&bytes, &name)? {
                    if seen.insert(plugin_key(&plugin)) {
                        plugins.push(plugin);
                    }
                }
            }
        }
    }
    if let Ok(bytes) = std::fs::read(paths.home.join("cordis.patch.yml")) {
        for plugin in parse_patch_plugins(&bytes, "home")? {
            if seen.insert(plugin_key(&plugin)) {
                plugins.push(plugin);
            }
        }
    }
    plugins.sort_by(|left, right| left.kind.cmp(&right.kind).then(left.name.cmp(&right.name)));
    Ok(DshPluginSummaryView {
        profile: DSH_PROFILE.to_string(),
        profile_dir: paths.profile_dir.display().to_string(),
        plugins,
    })
}

pub fn any_credential_present(paths: &DshPaths) -> bool {
    let Ok(credentials) = read_yaml_mapping(&paths.credentials) else {
        return false;
    };
    if credentials
        .get(Value::String("refs".into()))
        .and_then(Value::as_mapping)
        .is_some_and(|refs| {
            refs.values().any(|value| {
                value
                    .as_str()
                    .is_some_and(|secret| !secret.trim().is_empty())
            })
        })
    {
        return true;
    }
    credentials.iter().any(|(key, value)| {
        !matches!(key.as_str(), Some("version" | "records" | "refs"))
            && value
                .as_str()
                .is_some_and(|secret| !secret.trim().is_empty())
    })
}

pub fn inferred_auth_mode(paths: &DshPaths, configured: Option<&str>) -> &'static str {
    if configured == Some("custom") {
        return "custom";
    }
    if configured == Some("deepseek") {
        return "deepseek";
    }
    let Ok(view) = load_providers(paths, None, None) else {
        return "deepseek";
    };
    let official = view
        .providers
        .iter()
        .find(|provider| provider.id == OFFICIAL_PROVIDER_ID);
    if official
        .and_then(|provider| provider.base_url.as_deref())
        .is_some_and(|url| !url.trim().is_empty() && !is_official_base_url(url))
    {
        return "custom";
    }
    if view.default_provider != OFFICIAL_PROVIDER_ID {
        return "custom";
    }
    if official.is_none_or(|provider| !provider.credential_present)
        && view
            .providers
            .iter()
            .any(|provider| provider.id != OFFICIAL_PROVIDER_ID && provider.credential_present)
    {
        return "custom";
    }
    "deepseek"
}

pub async fn add_plugin(paths: &DshPaths, spec: &str) -> Result<DshPluginSummaryView, String> {
    let spec = validate_plugin_spec(spec)?;
    run_dsh_plugin(paths, &["add", spec.as_str()]).await?;
    load_plugins(paths)
}

pub async fn remove_plugin(paths: &DshPaths, name: &str) -> Result<DshPluginSummaryView, String> {
    let name = validate_plugin_name(name)?;
    if name == RESERVED_PLUGIN {
        return Err(utils::ui_text!(
            "The DeepSeek Harness base package cannot be uninstalled",
            "不能卸载 DeepSeek Harness 基础包"
        ));
    }
    run_dsh_plugin(paths, &["remove", name.as_str()]).await?;
    load_plugins(paths)
}

pub fn default_env_updates(
    request: &DshProviderSaveRequest,
    current: &HashMap<String, String>,
) -> BTreeMap<String, Option<String>> {
    let Ok(id) = normalize_provider_id(&request.id) else {
        return BTreeMap::new();
    };
    let official = id == OFFICIAL_PROVIDER_ID;
    let mut updates = BTreeMap::new();
    if let Some(api_key) = request
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        && (request.set_default || official)
    {
        updates.insert(OFFICIAL_API_KEY_ENV.to_string(), Some(api_key.to_string()));
    }
    let current_default_is_official = current
        .get(ACP_PROVIDER_ENV)
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_none_or(|value| value == OFFICIAL_PROVIDER_ID);
    if !request.set_default {
        if official && current_default_is_official {
            updates.insert(
                BASE_URL_ENV.to_string(),
                request
                    .base_url
                    .as_deref()
                    .map(str::trim)
                    .map(|value| value.trim_end_matches('/'))
                    .filter(|value| {
                        !value.is_empty() && !value.eq_ignore_ascii_case(OFFICIAL_BASE_URL)
                    })
                    .map(str::to_string),
            );
        }
        return updates;
    }
    let model = request
        .default_model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| request.models.first().map(|model| model.id.as_str()))
        .unwrap_or(DEFAULT_OFFICIAL_MODEL)
        .to_string();
    updates.insert(
        ACP_PROVIDER_ENV.to_string(),
        Some(OFFICIAL_PROVIDER_ID.to_string()),
    );
    updates.insert(ACP_MODEL_ENV.to_string(), Some(model));
    updates.insert(
        BASE_URL_ENV.to_string(),
        if official {
            request
                .base_url
                .as_deref()
                .map(str::trim)
                .map(|value| value.trim_end_matches('/'))
                .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case(OFFICIAL_BASE_URL))
                .map(str::to_string)
        } else {
            request
                .base_url
                .as_deref()
                .map(str::trim)
                .map(|value| value.trim_end_matches('/'))
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        },
    );
    updates
}

mod helpers;
#[allow(unused_imports)]
use helpers::*;
#[allow(unused_imports)]
pub use helpers::{api_key_env_for_id, read_credential_ref, sanitize_credentials_mapping};

#[cfg(test)]
mod tests;
