use super::*;

pub(super) fn official_provider(
    settings: &serde_yaml::Mapping,
    credentials: &serde_yaml::Mapping,
) -> DshProviderView {
    let section = settings
        .get(Value::String("llm-deepseek".into()))
        .and_then(Value::as_mapping);
    let models = section
        .and_then(|section| section.get(Value::String("models".into())))
        .and_then(Value::as_sequence)
        .map(|models| {
            models
                .iter()
                .filter_map(|model| {
                    let id = model
                        .as_mapping()
                        .and_then(|entry| entry.get(Value::String("id".into())))
                        .and_then(Value::as_str)
                        .or_else(|| model.as_str())?
                        .trim();
                    if id.is_empty() {
                        return None;
                    }
                    Some(DshProviderModelView {
                        id: id.to_string(),
                        name: model
                            .as_mapping()
                            .and_then(|entry| entry.get(Value::String("name".into())))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .map(str::to_string),
                    })
                })
                .collect::<Vec<_>>()
        })
        .filter(|models| !models.is_empty())
        .unwrap_or_else(official_models);
    let api_key = read_credential_ref(credentials, OFFICIAL_API_KEY_ENV);
    DshProviderView {
        id: OFFICIAL_PROVIDER_ID.to_string(),
        display_name: "DeepSeek".to_string(),
        kind: DshProviderKind::Official,
        notes: None,
        api: None,
        base_url: section
            .and_then(|section| section.get(Value::String("baseURL".into())))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        api_key_env: OFFICIAL_API_KEY_ENV.to_string(),
        credential_present: api_key.is_some(),
        api_key,
        models,
    }
}

pub(super) fn official_models() -> Vec<DshProviderModelView> {
    OFFICIAL_MODELS
        .iter()
        .map(|(id, name)| DshProviderModelView {
            id: (*id).to_string(),
            name: Some((*name).to_string()),
        })
        .collect()
}

pub(super) fn project_pi_provider(
    id: &str,
    entry: &serde_yaml::Mapping,
    credentials: &serde_yaml::Mapping,
) -> DshProviderView {
    let kind = provider_kind(id);
    let api_key_env = entry
        .get(Value::String("apiKeyEnv".into()))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| api_key_env_for_id(id));
    let api_key = read_credential_ref(credentials, &api_key_env);
    DshProviderView {
        id: id.to_string(),
        display_name: entry
            .get(Value::String("displayName".into()))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| catalog_name(id).unwrap_or_else(|| id.to_string())),
        notes: entry
            .get(Value::String("notes".into()))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        kind,
        api: entry
            .get(Value::String("api".into()))
            .and_then(Value::as_str)
            .map(str::to_string),
        base_url: entry
            .get(Value::String("baseURL".into()))
            .and_then(Value::as_str)
            .map(str::to_string),
        credential_present: api_key.is_some(),
        api_key,
        api_key_env,
        models: entry
            .get(Value::String("models".into()))
            .and_then(Value::as_sequence)
            .into_iter()
            .flatten()
            .filter_map(|model| {
                let id = model
                    .as_mapping()
                    .and_then(|entry| entry.get(Value::String("id".into())))
                    .and_then(Value::as_str)
                    .or_else(|| model.as_str())?
                    .trim();
                if id.is_empty() {
                    return None;
                }
                Some(DshProviderModelView {
                    id: id.to_string(),
                    name: model
                        .as_mapping()
                        .and_then(|entry| entry.get(Value::String("name".into())))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                })
            })
            .collect(),
    }
}

pub(super) fn apply_official_provider(
    settings: &mut serde_yaml::Mapping,
    request: &DshProviderSaveRequest,
) -> Result<(), String> {
    let section = mapping_entry(settings, "llm-deepseek");
    section.insert(
        Value::String("apiKeyEnv".into()),
        Value::String(OFFICIAL_API_KEY_ENV.into()),
    );
    if let Some(base_url) = request
        .base_url
        .as_deref()
        .map(str::trim)
        .map(|value| value.trim_end_matches('/'))
        .filter(|value| !value.is_empty())
    {
        validate_http_url(base_url)?;
        section.insert(
            Value::String("baseURL".into()),
            Value::String(base_url.to_string()),
        );
    } else {
        section.remove(Value::String("baseURL".into()));
    }
    if !request.models.is_empty() {
        section.insert(
            Value::String("models".into()),
            Value::Sequence(model_sequence(&request.models)?),
        );
    }
    Ok(())
}

pub(super) fn apply_pi_provider(
    settings: &mut serde_yaml::Mapping,
    id: &str,
    kind: DshProviderKind,
    request: &DshProviderSaveRequest,
) -> Result<(), String> {
    let providers = {
        let section = mapping_entry(settings, "llm-pi-ai");
        mapping_entry(section, "providers")
    };
    let existing = providers
        .get(Value::String(id.to_string()))
        .and_then(Value::as_mapping)
        .cloned()
        .unwrap_or_default();
    let mut entry = existing;
    let env_name = api_key_env_for(id, request);
    entry.insert(Value::String("apiKeyEnv".into()), Value::String(env_name));
    if let Some(name) = request
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        entry.insert(
            Value::String("displayName".into()),
            Value::String(name.to_string()),
        );
    } else if kind == DshProviderKind::Catalog
        && let Some(name) = catalog_name(id)
    {
        entry.insert(Value::String("displayName".into()), Value::String(name));
    }
    if let Some(notes) = request
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        entry.insert(
            Value::String("notes".into()),
            Value::String(notes.to_string()),
        );
    }
    if kind == DshProviderKind::Custom {
        let api = request
            .api
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                utils::ui_text!(
                    "Custom provider requires an API protocol",
                    "自定义 Provider 需要 API 协议"
                )
            })?;
        if !CUSTOM_APIS.contains(&api) {
            return Err(utils::ui_text!(
                "Invalid custom provider protocol",
                "自定义 Provider 协议无效"
            ));
        }
        let base_url = request
            .base_url
            .as_deref()
            .map(str::trim)
            .map(|value| value.trim_end_matches('/'))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                utils::ui_text!(
                    "Custom provider requires a base URL",
                    "自定义 Provider 需要 Base URL"
                )
            })?;
        validate_http_url(base_url)?;
        let effective_models: Vec<DshProviderModelView> = if request.models.is_empty() {
            request
                .default_model
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|id| {
                    vec![DshProviderModelView {
                        id: id.to_string(),
                        name: None,
                    }]
                })
                .unwrap_or_default()
        } else {
            request.models.clone()
        };
        entry.insert(Value::String("api".into()), Value::String(api.to_string()));
        entry.insert(
            Value::String("baseURL".into()),
            Value::String(base_url.to_string()),
        );
        if !effective_models.is_empty() {
            entry.insert(
                Value::String("models".into()),
                Value::Sequence(model_sequence(&effective_models)?),
            );
        }
    } else if !request.models.is_empty() {
        entry.insert(
            Value::String("models".into()),
            Value::Sequence(model_sequence(&request.models)?),
        );
    }
    providers.insert(Value::String(id.to_string()), Value::Mapping(entry));
    Ok(())
}

pub(super) fn remove_pi_provider(settings: &mut serde_yaml::Mapping, id: &str) -> Option<String> {
    let providers = settings
        .get_mut(Value::String("llm-pi-ai".into()))?
        .as_mapping_mut()?
        .get_mut(Value::String("providers".into()))?
        .as_mapping_mut()?;
    let removed = providers.remove(Value::String(id.to_string()))?;
    removed
        .as_mapping()
        .and_then(|entry| entry.get(Value::String("apiKeyEnv".into())))
        .and_then(Value::as_str)
        .map(str::to_string)
}

pub(super) fn credential_still_referenced(settings: &serde_yaml::Mapping, env_name: &str) -> bool {
    if settings
        .get(Value::String("llm-deepseek".into()))
        .and_then(Value::as_mapping)
        .and_then(|section| section.get(Value::String("apiKeyEnv".into())))
        .and_then(Value::as_str)
        == Some(env_name)
    {
        return true;
    }
    settings
        .get(Value::String("llm-pi-ai".into()))
        .and_then(Value::as_mapping)
        .and_then(|section| section.get(Value::String("providers".into())))
        .and_then(Value::as_mapping)
        .into_iter()
        .flatten()
        .any(|(_, provider)| {
            provider
                .as_mapping()
                .and_then(|entry| entry.get(Value::String("apiKeyEnv".into())))
                .and_then(Value::as_str)
                == Some(env_name)
        })
}

pub(super) fn model_sequence(models: &[DshProviderModelView]) -> Result<Vec<Value>, String> {
    let mut seen = HashSet::new();
    let mut sequence = Vec::new();
    for model in models {
        let id = model.id.trim();
        if id.is_empty() {
            return Err(utils::ui_text!(
                "Model ID cannot be empty",
                "模型 ID 不能为空"
            ));
        }
        if !seen.insert(id.to_string()) {
            return Err(utils::ui_text!(
                "Duplicate model ID `{id}`",
                "模型 ID `{id}` 重复"
            ));
        }
        let mut entry = serde_yaml::Mapping::new();
        entry.insert(Value::String("id".into()), Value::String(id.to_string()));
        if let Some(name) = model
            .name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            entry.insert(
                Value::String("name".into()),
                Value::String(name.to_string()),
            );
        }
        sequence.push(Value::Mapping(entry));
    }
    Ok(sequence)
}

pub(super) fn plugin_key(plugin: &DshPluginView) -> String {
    format!("{:?}:{}", plugin.kind, plugin.name)
}

pub(super) fn extension_view(name: String, version: Option<String>, source: &str) -> DshPluginView {
    DshPluginView {
        reserved: name == RESERVED_PLUGIN,
        name,
        version,
        source: source.to_string(),
        kind: DshExtensionKind::Plugin,
        path: None,
        summary: None,
    }
}

pub(super) fn parse_profile_plugins(
    bytes: &[u8],
    source: &str,
) -> Result<Vec<DshPluginView>, String> {
    let document: serde_json::Value = serde_json::from_slice(bytes).map_err(|error| {
        utils::ui_text!(
            "Failed to parse profile package.json: {error}",
            "解析 profile package.json 失败：{error}"
        )
    })?;
    let dependencies = document
        .get("dependencies")
        .and_then(serde_json::Value::as_object);
    Ok(document
        .pointer("/dsh/profile/bundles")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .map(|name| {
            extension_view(
                name.to_string(),
                dependencies
                    .and_then(|deps| deps.get(name))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string),
                source,
            )
        })
        .collect())
}

pub(super) fn parse_patch_plugins(
    bytes: &[u8],
    source: &str,
) -> Result<Vec<DshPluginView>, String> {
    let value: Value = serde_yaml::from_slice(bytes).map_err(|error| {
        utils::ui_text!(
            "Failed to parse cordis.patch.yml: {error}",
            "解析 cordis.patch.yml 失败：{error}"
        )
    })?;
    let mut plugins = Vec::new();
    let Some(items) = value.as_sequence() else {
        return Ok(plugins);
    };
    for item in items {
        let Some(insert) = item
            .as_mapping()
            .and_then(|entry| entry.get(Value::String("insert".into())))
            .and_then(Value::as_sequence)
        else {
            continue;
        };
        for row in insert {
            let Some(name) = row
                .as_mapping()
                .and_then(|entry| entry.get(Value::String("name".into())))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| {
                    !value.is_empty() && !value.starts_with('.') && !value.starts_with('/')
                })
            else {
                continue;
            };
            plugins.push(extension_view(name.to_string(), None, source));
        }
    }
    Ok(plugins)
}

pub(super) async fn run_dsh_plugin(paths: &DshPaths, args: &[&str]) -> Result<(), String> {
    let _guard = PLUGIN_OPERATION.try_lock().map_err(|_| {
        utils::ui_text!(
            "Another DeepSeek Harness plugin operation is in progress",
            "另一个 DeepSeek Harness 插件操作正在进行"
        )
    })?;
    tokio::fs::create_dir_all(&paths.profile_dir)
        .await
        .map_err(|error| {
            utils::ui_text!(
                "Failed to create DSH profile: {error}",
                "创建 DSH profile 失败：{error}"
            )
        })?;
    let (program, prefix): (PathBuf, Vec<&str>) = if let Ok(dsh) = which::which("dsh") {
        (dsh, vec!["plugin", "--profile", DSH_PROFILE])
    } else {
        let npx = which::which("npx").map_err(|_| {
            utils::ui_text!(
                "dsh and npx were not found; install DeepSeek Harness to manage plugins",
                "未找到 dsh 或 npx；安装 DeepSeek Harness 后才能管理插件"
            )
        })?;
        (
            npx,
            vec!["--yes", DSH_CLI_PACKAGE, "plugin", "--profile", DSH_PROFILE],
        )
    };
    let mut command = utils::process::new_hidden_tokio_command(
        &program,
        prefix.into_iter().chain(args.iter().copied()),
    );
    command
        .env("DSH_HOME", &paths.home)
        .current_dir(&paths.home)
        .kill_on_drop(true);
    let output = tokio::time::timeout(PLUGIN_OPERATION_TIMEOUT, command.output())
        .await
        .map_err(|_| {
            utils::ui_text!(
                "dsh plugin timed out and was terminated",
                "dsh plugin 超时并已终止"
            )
        })?
        .map_err(|error| {
            utils::ui_text!(
                "Failed to start dsh plugin: {error}",
                "启动 dsh plugin 失败：{error}"
            )
        })?;
    if output.status.success() {
        return Ok(());
    }
    Err(
        utils::process::command_output_detail(&output).unwrap_or_else(|| {
            utils::ui_text!(
                "dsh plugin exited with status {}",
                "dsh plugin 退出码为 {}",
                output.status
            )
        }),
    )
}

pub(super) fn normalize_provider_id(id: &str) -> Result<String, String> {
    let id = id.trim().to_ascii_lowercase();
    if id == OFFICIAL_PROVIDER_ID {
        return Ok(id);
    }
    if id.is_empty()
        || !id.chars().next().is_some_and(|ch| ch.is_ascii_lowercase())
        || !id
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
    {
        return Err(utils::ui_text!(
            "Provider ID must start with a letter and contain only lowercase letters, digits, and hyphens",
            "Provider ID 只能使用小写字母、数字和连字符，并以字母开头"
        ));
    }
    if id.len() > 64 {
        return Err(utils::ui_text!(
            "Provider ID is too long",
            "Provider ID 过长"
        ));
    }
    Ok(id)
}

pub(super) fn provider_kind(id: &str) -> DshProviderKind {
    if id == OFFICIAL_PROVIDER_ID {
        DshProviderKind::Official
    } else if CATALOG_PROVIDERS.iter().any(|(catalog, ..)| *catalog == id) {
        DshProviderKind::Catalog
    } else {
        DshProviderKind::Custom
    }
}

pub fn api_key_env_for_id(id: &str) -> String {
    let normalized = id.trim();
    if normalized.is_empty() || normalized.eq_ignore_ascii_case(OFFICIAL_PROVIDER_ID) {
        return OFFICIAL_API_KEY_ENV.to_string();
    }
    catalog_env(normalized).unwrap_or_else(|| default_custom_env(normalized))
}

pub(super) fn api_key_env_for(id: &str, _request: &DshProviderSaveRequest) -> String {
    api_key_env_for_id(id)
}

pub(super) fn catalog_env(id: &str) -> Option<String> {
    CATALOG_PROVIDERS
        .iter()
        .find(|(catalog, ..)| *catalog == id)
        .map(|(_, _, env)| (*env).to_string())
}

pub(super) fn catalog_name(id: &str) -> Option<String> {
    CATALOG_PROVIDERS
        .iter()
        .find(|(catalog, ..)| *catalog == id)
        .map(|(_, name, _)| (*name).to_string())
}

pub(super) fn default_custom_env(id: &str) -> String {
    format!("{}_API_KEY", id.to_ascii_uppercase().replace('-', "_"))
}

pub fn sanitize_credentials_mapping(credentials: &mut serde_yaml::Mapping) -> bool {
    let mut mutated = false;
    let stray: Vec<(String, Value)> = credentials
        .iter()
        .filter_map(|(key, value)| {
            let name = key.as_str()?;
            if matches!(name, "version" | "records" | "refs") {
                None
            } else {
                Some((name.to_string(), value.clone()))
            }
        })
        .collect();
    for (name, _) in &stray {
        credentials.remove(Value::String(name.clone()));
        mutated = true;
    }
    let version_key = Value::String("version".into());
    if credentials.get(&version_key).and_then(Value::as_u64) != Some(1) {
        credentials.insert(version_key, Value::Number(serde_yaml::Number::from(1)));
        mutated = true;
    }
    if !stray.is_empty() {
        let refs = mapping_entry(credentials, "refs");
        for (name, value) in stray {
            if value
                .as_str()
                .is_some_and(|secret| !secret.trim().is_empty())
            {
                let key = Value::String(name);
                if !refs.contains_key(&key) {
                    refs.insert(key, value);
                }
            }
        }
    }
    mutated
}

pub fn read_credential_ref(credentials: &serde_yaml::Mapping, env_name: &str) -> Option<String> {
    let key = Value::String(env_name.to_string());
    credentials
        .get(Value::String("refs".into()))
        .and_then(Value::as_mapping)
        .and_then(|refs| refs.get(&key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            credentials
                .get(&key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
}

pub(super) fn write_credential_ref(credentials: &mut serde_yaml::Mapping, env_name: &str, value: &str) {
    sanitize_credentials_mapping(credentials);
    let refs = mapping_entry(credentials, "refs");
    refs.insert(
        Value::String(env_name.to_string()),
        Value::String(value.to_string()),
    );
}

pub(super) fn remove_credential_ref(credentials: &mut serde_yaml::Mapping, env_name: &str) {
    sanitize_credentials_mapping(credentials);
    let key = Value::String(env_name.to_string());
    credentials.remove(&key);
    if let Some(refs) = credentials
        .get_mut(Value::String("refs".into()))
        .and_then(Value::as_mapping_mut)
    {
        refs.remove(&key);
    }
}

pub(super) fn validate_secret(value: &str) -> Result<(), String> {
    if value.contains(['\n', '\r', '\0']) {
        return Err(utils::ui_text!(
            "API key cannot contain newlines or null characters",
            "API Key 不能包含换行或空字符"
        ));
    }
    if value.len() > 16 * 1024 {
        return Err(utils::ui_text!("API key is too long", "API Key 过长"));
    }
    Ok(())
}

pub(super) fn validate_http_url(value: &str) -> Result<(), String> {
    let parsed =
        url::Url::parse(value).map_err(|_| utils::ui_text!("Invalid base URL", "Base URL 无效"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(utils::ui_text!(
            "Base URL must use http or https",
            "Base URL 必须是 http 或 https"
        ));
    }
    if parsed.host_str().is_none() {
        return Err(utils::ui_text!(
            "Base URL is missing a hostname",
            "Base URL 缺少主机名"
        ));
    }
    Ok(())
}

pub(super) fn normalize_models_urls(base_url: &str) -> Result<Vec<String>, String> {
    validate_http_url(base_url)?;
    let mut trimmed = base_url.trim().trim_end_matches('/');
    for suffix in [
        "/v1/chat/completions",
        "/chat/completions",
        "/v1/messages",
        "/messages",
        "/v1/responses",
        "/responses",
    ] {
        if let Some(prefix) = trimmed.strip_suffix(suffix) {
            trimmed = prefix.trim_end_matches('/');
            break;
        }
    }
    if trimmed.ends_with("/models") {
        return Ok(vec![trimmed.to_string()]);
    }
    let mut urls = Vec::new();
    let push_unique = |list: &mut Vec<String>, candidate: String| {
        if !list.contains(&candidate) {
            list.push(candidate);
        }
    };
    if let Some(without_v1) = trimmed.strip_suffix("/v1") {
        push_unique(&mut urls, format!("{trimmed}/models"));
        let without_v1 = without_v1.trim_end_matches('/');
        if !without_v1.is_empty() {
            push_unique(&mut urls, format!("{without_v1}/models"));
        }
    } else {
        push_unique(&mut urls, format!("{trimmed}/v1/models"));
        push_unique(&mut urls, format!("{trimmed}/models"));
    }
    let anthropic_root = trimmed
        .strip_suffix("/anthropic/v1")
        .or_else(|| trimmed.strip_suffix("/anthropic"))
        .map(|root| root.trim_end_matches('/'))
        .filter(|root| !root.is_empty());
    if let Some(root) = anthropic_root {
        push_unique(&mut urls, format!("{root}/v1/models"));
        push_unique(&mut urls, format!("{root}/models"));
    }
    Ok(urls)
}

pub(super) fn validate_plugin_spec(spec: &str) -> Result<String, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err(utils::ui_text!(
            "Plugin spec cannot be empty",
            "插件规格不能为空"
        ));
    }
    if spec
        .chars()
        .any(|ch| ch.is_whitespace() || matches!(ch, ';' | '|' | '&' | '`' | '$' | '\n' | '\r'))
    {
        return Err(utils::ui_text!(
            "Plugin spec contains invalid characters",
            "插件规格包含非法字符"
        ));
    }
    if spec.starts_with("github:") {
        let rest = spec.trim_start_matches("github:");
        if rest.split('/').count() != 2 || rest.contains("..") {
            return Err(utils::ui_text!(
                "Invalid GitHub plugin spec",
                "GitHub 插件规格无效"
            ));
        }
        return Ok(spec.to_string());
    }
    validate_plugin_name(spec)
}

pub(super) fn validate_plugin_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    let package = package_name(name);
    if package.starts_with('.')
        || package.contains("..")
        || (package.contains('/') && !package.starts_with('@'))
    {
        return Err(utils::ui_text!("Invalid plugin name", "插件名无效"));
    }
    let scoped = package.starts_with('@') && package.matches('/').count() == 1;
    let plain = !package.starts_with('@') && !package.contains('/');
    if !(scoped || plain)
        || !package
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '@' | '/' | '-' | '_' | '.'))
    {
        return Err(utils::ui_text!("Invalid plugin name", "插件名无效"));
    }
    Ok(name.to_string())
}

pub(super) fn package_name(spec: &str) -> &str {
    if spec.starts_with('@') {
        spec.rsplit_once('@')
            .filter(|(package, _)| package.starts_with('@') && package.contains('/'))
            .map(|(package, _)| package)
            .unwrap_or(spec)
    } else {
        spec.split_once('@')
            .map(|(package, _)| package)
            .unwrap_or(spec)
    }
}

pub(super) fn expand_home(user_home: &Path, value: &str) -> PathBuf {
    if let Some(rest) = value.strip_prefix("~/") {
        return user_home.join(rest);
    }
    if value == "~" {
        return user_home.to_path_buf();
    }
    if let Some(rest) = value.strip_prefix("~\\") {
        return user_home.join(rest);
    }
    PathBuf::from(value)
}

pub(super) fn read_yaml_mapping(path: &Path) -> Result<serde_yaml::Mapping, String> {
    Ok(read_yaml_state(path)?.0)
}

pub(super) fn read_yaml_state(path: &Path) -> Result<(serde_yaml::Mapping, Option<Vec<u8>>), String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let value: Value = serde_yaml::from_slice(&bytes).map_err(|error| {
                utils::ui_text!(
                    "Failed to parse {}: {error}",
                    "解析 {} 失败：{error}",
                    path.display()
                )
            })?;
            match value {
                Value::Mapping(mapping) => Ok((mapping, Some(bytes))),
                Value::Null => Ok((serde_yaml::Mapping::new(), Some(bytes))),
                _ => Err(utils::ui_text!(
                    "{} must contain a YAML object at the top level",
                    "{} 顶层必须是 YAML 对象",
                    path.display()
                )),
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok((serde_yaml::Mapping::new(), None))
        }
        Err(error) => Err(utils::ui_text!(
            "Failed to read {}: {error}",
            "读取 {} 失败：{error}",
            path.display()
        )),
    }
}

pub(super) fn mapping_entry<'a>(
    parent: &'a mut serde_yaml::Mapping,
    key: &str,
) -> &'a mut serde_yaml::Mapping {
    if !parent
        .get(Value::String(key.into()))
        .is_some_and(Value::is_mapping)
    {
        parent.insert(
            Value::String(key.into()),
            Value::Mapping(serde_yaml::Mapping::new()),
        );
    }
    parent
        .get_mut(Value::String(key.into()))
        .and_then(Value::as_mapping_mut)
        .expect("mapping just inserted")
}

pub(super) fn yaml_mutation(
    path: &Path,
    expected: Option<Vec<u8>>,
    value: &serde_yaml::Mapping,
    sensitive: bool,
) -> Result<NativeFileMutation, String> {
    Ok(NativeFileMutation {
        path: path.to_path_buf(),
        expected,
        replacement: Some(
            serde_yaml::to_string(&Value::Mapping(value.clone()))
                .map_err(|error| {
                    utils::ui_text!(
                        "Failed to serialize {}: {error}",
                        "序列化 {} 失败：{error}",
                        path.display()
                    )
                })?
                .into_bytes(),
        ),
        sensitive,
    })
}

