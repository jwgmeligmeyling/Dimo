use super::*;

#[test]
fn official_provider_is_always_present() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DshPaths {
        home: dir.path().to_path_buf(),
        settings: dir.path().join("settings.yaml"),
        credentials: dir.path().join(".credentials.yaml"),
        profile_dir: dir.path().join("profiles").join("default"),
    };
    let view = load_providers(&paths, None, None).unwrap();
    assert_eq!(view.providers.len(), 1);
    assert_eq!(view.providers[0].id, OFFICIAL_PROVIDER_ID);
    assert!(!view.providers[0].credential_present);
    assert_eq!(view.providers[0].models[0].id, DEFAULT_OFFICIAL_MODEL);
}

#[test]
fn custom_provider_round_trip_preserves_unknown_settings() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DshPaths {
        home: dir.path().to_path_buf(),
        settings: dir.path().join("settings.yaml"),
        credentials: dir.path().join(".credentials.yaml"),
        profile_dir: dir.path().join("profiles").join("default"),
    };
    std::fs::write(&paths.settings, "keep: true\nllm-pi-ai:\n  providers: {}\n").unwrap();
    let request = DshProviderSaveRequest {
        id: "my-gateway".into(),
        display_name: Some("Gateway".into()),
        notes: Some("Company gateway".into()),
        api: Some("openai-completions".into()),
        base_url: Some("https://gateway.example/v1".into()),
        api_key: Some("sk-test".into()),
        models: vec![DshProviderModelView {
            id: "router-large".into(),
            name: Some("Router Large".into()),
        }],
        set_default: true,
        default_model: Some("router-large".into()),
    };
    let (view, mutations) = save_provider(&paths, request).unwrap();
    for mutation in &mutations {
        if let Some(bytes) = &mutation.replacement {
            std::fs::write(&mutation.path, bytes).unwrap();
        }
    }
    let saved = std::fs::read_to_string(&paths.settings).unwrap();
    assert!(saved.contains("keep: true"));
    assert!(saved.contains("my-gateway"));
    assert!(saved.contains("https://gateway.example/v1"));
    let gateway = view
        .providers
        .iter()
        .find(|provider| provider.id == "my-gateway")
        .unwrap();
    assert_eq!(gateway.kind, DshProviderKind::Custom);
    assert!(gateway.credential_present);
    assert_eq!(gateway.api_key_env, "MY_GATEWAY_API_KEY");
    let credentials = std::fs::read_to_string(&paths.credentials).unwrap();
    assert!(credentials.contains("sk-test"));
}

#[test]
fn catalog_provider_uses_declared_credential_env() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DshPaths {
        home: dir.path().to_path_buf(),
        settings: dir.path().join("settings.yaml"),
        credentials: dir.path().join(".credentials.yaml"),
        profile_dir: dir.path().join("profiles").join("default"),
    };
    let request = DshProviderSaveRequest {
        id: "anthropic".into(),
        display_name: None,
        notes: None,
        api: None,
        base_url: None,
        api_key: Some("sk-ant".into()),
        models: Vec::new(),
        set_default: false,
        default_model: None,
    };
    let (view, mutations) = save_provider(&paths, request).unwrap();
    for mutation in &mutations {
        if let Some(bytes) = &mutation.replacement {
            std::fs::write(&mutation.path, bytes).unwrap();
        }
    }
    let anthropic = view
        .providers
        .iter()
        .find(|provider| provider.id == "anthropic")
        .unwrap();
    assert_eq!(anthropic.kind, DshProviderKind::Catalog);
    assert_eq!(anthropic.api_key_env, "ANTHROPIC_API_KEY");
    assert!(anthropic.credential_present);
}

#[test]
fn delete_custom_provider_removes_dedicated_credential() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DshPaths {
        home: dir.path().to_path_buf(),
        settings: dir.path().join("settings.yaml"),
        credentials: dir.path().join(".credentials.yaml"),
        profile_dir: dir.path().join("profiles").join("default"),
    };
    std::fs::write(
        &paths.settings,
        "llm-pi-ai:\n  providers:\n    my-gateway:\n      apiKeyEnv: MY_GATEWAY_API_KEY\n      api: openai-completions\n      baseURL: https://gateway.example/v1\n      models:\n        - id: router-large\n",
    )
    .unwrap();
    std::fs::write(
        &paths.credentials,
        "DEEPSEEK_API_KEY: keep\nMY_GATEWAY_API_KEY: drop\n",
    )
    .unwrap();
    let (view, mutations, _env) =
        delete_provider(&paths, "my-gateway", &HashMap::new()).unwrap();
    for mutation in &mutations {
        if let Some(bytes) = &mutation.replacement {
            std::fs::write(&mutation.path, bytes).unwrap();
        }
    }
    assert!(
        view.providers
            .iter()
            .all(|provider| provider.id != "my-gateway")
    );
    let credentials = std::fs::read_to_string(&paths.credentials).unwrap();
    assert!(credentials.contains("DEEPSEEK_API_KEY"));
    assert!(!credentials.contains("MY_GATEWAY_API_KEY"));
}

#[test]
fn rejects_deleting_official_provider() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DshPaths {
        home: dir.path().to_path_buf(),
        settings: dir.path().join("settings.yaml"),
        credentials: dir.path().join(".credentials.yaml"),
        profile_dir: dir.path().join("profiles").join("default"),
    };
    let error = delete_provider(&paths, "deepseek-official", &HashMap::new()).unwrap_err();
    assert!(error.contains("official DeepSeek provider"));
}

fn test_paths(root: &std::path::Path) -> DshPaths {
    DshPaths {
        home: root.to_path_buf(),
        settings: root.join("settings.yaml"),
        credentials: root.join(".credentials.yaml"),
        profile_dir: root.join("profiles").join("default"),
    }
}

fn write_saved(paths: &DshPaths, request: DshProviderSaveRequest) {
    let (_, mutations) = save_provider(paths, request).unwrap();
    for mutation in &mutations {
        if let Some(bytes) = &mutation.replacement {
            std::fs::write(&mutation.path, bytes).unwrap();
        }
    }
}

fn gateway_request(set_default: bool) -> DshProviderSaveRequest {
    DshProviderSaveRequest {
        id: "my-gateway".into(),
        display_name: Some("Gateway".into()),
        notes: None,
        api: Some("openai-completions".into()),
        base_url: Some("https://gateway.example/v1".into()),
        api_key: Some("sk-test".into()),
        models: vec![DshProviderModelView {
            id: "router-large".into(),
            name: None,
        }],
        set_default,
        default_model: Some("router-large".into()),
    }
}

#[test]
fn projected_custom_provider_stays_enabled_after_official_slot_reload() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    write_saved(&paths, gateway_request(true));
    write_saved(
        &paths,
        DshProviderSaveRequest {
            id: "other-gateway".into(),
            display_name: Some("Other".into()),
            notes: None,
            api: Some("openai-completions".into()),
            base_url: Some("https://other.example/v1".into()),
            api_key: None,
            models: vec![DshProviderModelView {
                id: "other-model".into(),
                name: None,
            }],
            set_default: false,
            default_model: None,
        },
    );
    let view =
        load_providers(&paths, Some(OFFICIAL_PROVIDER_ID), Some("router-large")).unwrap();
    assert_eq!(view.default_provider, "my-gateway");
    assert_eq!(view.default_model, "router-large");
}

#[test]
fn deleting_projected_provider_removes_only_that_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    write_saved(&paths, gateway_request(true));
    write_saved(
        &paths,
        DshProviderSaveRequest {
            id: "other-gateway".into(),
            display_name: Some("Other".into()),
            notes: None,
            api: Some("openai-completions".into()),
            base_url: Some("https://other.example/v1".into()),
            api_key: None,
            models: vec![DshProviderModelView {
                id: "other-model".into(),
                name: None,
            }],
            set_default: false,
            default_model: None,
        },
    );
    let env = HashMap::from([
        (
            BASE_URL_ENV.to_string(),
            "https://gateway.example/v1".to_string(),
        ),
        (ACP_MODEL_ENV.to_string(), "router-large".to_string()),
        (
            ACP_PROVIDER_ENV.to_string(),
            OFFICIAL_PROVIDER_ID.to_string(),
        ),
    ]);
    let (view, mutations, env_updates) = delete_provider(&paths, "my-gateway", &env).unwrap();
    for mutation in &mutations {
        if let Some(bytes) = &mutation.replacement {
            std::fs::write(&mutation.path, bytes).unwrap();
        }
    }
    assert!(
        view.providers
            .iter()
            .any(|provider| provider.id == "other-gateway")
    );
    assert!(
        view.providers
            .iter()
            .all(|provider| provider.id != "my-gateway")
    );
    assert_eq!(view.default_provider, OFFICIAL_PROVIDER_ID);
    let settings = std::fs::read_to_string(&paths.settings).unwrap();
    assert!(!settings.contains("https://gateway.example/v1"));
    assert!(settings.contains("https://other.example/v1"));
    assert!(settings.contains("deepseek-v4-flash"));
    assert!(!settings.contains("router-large"));
    assert_eq!(env_updates.get(BASE_URL_ENV), Some(&None));
    assert_eq!(
        env_updates.get(ACP_MODEL_ENV),
        Some(&Some(DEFAULT_OFFICIAL_MODEL.to_string()))
    );
    assert!(!env_updates.contains_key(ACP_PROVIDER_ENV));
}

#[test]
fn deleting_one_of_two_providers_that_share_a_url_keeps_the_projection() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    write_saved(&paths, gateway_request(true));
    write_saved(
        &paths,
        DshProviderSaveRequest {
            id: "same-gateway".into(),
            display_name: Some("Same".into()),
            notes: None,
            api: Some("openai-completions".into()),
            base_url: Some("https://gateway.example/v1/".into()),
            api_key: None,
            models: vec![DshProviderModelView {
                id: "router-large".into(),
                name: None,
            }],
            set_default: false,
            default_model: None,
        },
    );
    let env = HashMap::from([(
        BASE_URL_ENV.to_string(),
        "https://gateway.example/v1".to_string(),
    )]);
    let (view, mutations, env_updates) = delete_provider(&paths, "same-gateway", &env).unwrap();
    for mutation in &mutations {
        if let Some(bytes) = &mutation.replacement {
            std::fs::write(&mutation.path, bytes).unwrap();
        }
    }
    assert_eq!(view.default_provider, "my-gateway");
    assert!(env_updates.is_empty());
    let settings = std::fs::read_to_string(&paths.settings).unwrap();
    assert!(settings.contains("https://gateway.example/v1"));
}

#[test]
fn plugin_spec_accepts_npm_and_github() {
    assert!(validate_plugin_spec("@acme/dsh-weather").is_ok());
    assert!(validate_plugin_spec("dsh-weather@1.2.3").is_ok());
    assert!(validate_plugin_spec("github:acme/dsh-weather").is_ok());
    assert!(validate_plugin_spec("github:acme/dsh-weather#abc123").is_ok());
    assert!(validate_plugin_spec("../evil").is_err());
    assert!(validate_plugin_spec("dsh;rm -rf").is_err());
    assert_eq!(
        validate_plugin_name("@deepseek-ai/dsh-base").unwrap(),
        RESERVED_PLUGIN
    );
}

#[test]
fn profile_bundles_are_projected() {
    let plugins = parse_profile_plugins(
        br#"{
          "dependencies": {
            "@deepseek-ai/dsh-base": "0.1.0-rc.6",
            "dsh-hello-plugin": "0.1.0"
          },
          "dsh": { "profile": { "bundles": ["@deepseek-ai/dsh-base", "dsh-hello-plugin"] } }
        }"#,
        "default",
    )
    .unwrap();
    assert_eq!(plugins.len(), 2);
    assert!(plugins[0].reserved);
    assert_eq!(plugins[0].source, "default");
    assert_eq!(plugins[1].name, "dsh-hello-plugin");
    assert_eq!(plugins[1].version.as_deref(), Some("0.1.0"));
}

#[test]
fn plugin_list_reads_all_profiles_and_home_patch() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let demo = home.join("profiles").join("demo");
    std::fs::create_dir_all(&demo).unwrap();
    std::fs::write(
        demo.join("package.json"),
        r#"{"dependencies":{"dsh-hello-plugin":"0.1.0"},"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base","dsh-hello-plugin"]}}}"#,
    )
    .unwrap();
    std::fs::write(
        home.join("cordis.patch.yml"),
        "- insert:\n    - id: weather\n      name: dsh-weather\n",
    )
    .unwrap();
    let view = load_plugins(&DshPaths {
        home: home.to_path_buf(),
        settings: home.join("settings.yaml"),
        credentials: home.join(".credentials.yaml"),
        profile_dir: home.join("profiles").join("default"),
    })
    .unwrap();
    let names = view
        .plugins
        .iter()
        .map(|plugin| plugin.name.as_str())
        .collect::<Vec<_>>();
    assert!(names.contains(&"@deepseek-ai/dsh-base"));
    assert!(names.contains(&"dsh-hello-plugin"));
    assert!(names.contains(&"dsh-weather"));
}

#[test]
fn plugin_list_does_not_include_skills() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let skill = home.join("skills").join("dimo-workflow-creator");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: dimo-workflow-creator\ndescription: Create Dimo workflows\n---\n# Skill\n",
    )
    .unwrap();
    let demo = home.join("profiles").join("default");
    std::fs::create_dir_all(&demo).unwrap();
    std::fs::write(
        demo.join("package.json"),
        r#"{"dependencies":{"@deepseek-ai/dsh-base":"0.1.0-rc.6","dsh-hello-plugin":"0.1.0"},"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base","dsh-hello-plugin"]}}}"#,
    )
    .unwrap();
    let view = load_plugins(&DshPaths {
        home: home.to_path_buf(),
        settings: home.join("settings.yaml"),
        credentials: home.join(".credentials.yaml"),
        profile_dir: demo,
    })
    .unwrap();
    let names = view
        .plugins
        .iter()
        .map(|plugin| plugin.name.as_str())
        .collect::<Vec<_>>();
    assert!(names.contains(&"@deepseek-ai/dsh-base"));
    assert!(names.contains(&"dsh-hello-plugin"));
    assert!(!names.contains(&"dimo-workflow-creator"));
    assert!(
        view.plugins
            .iter()
            .all(|plugin| plugin.kind == DshExtensionKind::Plugin)
    );
}

#[test]
fn custom_default_provider_projects_official_acp_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DshPaths {
        home: dir.path().to_path_buf(),
        settings: dir.path().join("settings.yaml"),
        credentials: dir.path().join(".credentials.yaml"),
        profile_dir: dir.path().join("profiles").join("default"),
    };
    let request = DshProviderSaveRequest {
        id: "opencode-go".into(),
        display_name: Some("OpenCode Go".into()),
        notes: None,
        api: Some("openai-completions".into()),
        base_url: Some("https://opencode.ai/zen/go/v1".into()),
        api_key: Some("sk-go".into()),
        models: vec![DshProviderModelView {
            id: "kimi-k3".into(),
            name: None,
        }],
        set_default: true,
        default_model: Some("kimi-k3".into()),
    };
    let (_, mutations) = save_provider(&paths, request).unwrap();
    for mutation in &mutations {
        if let Some(bytes) = &mutation.replacement {
            std::fs::write(&mutation.path, bytes).unwrap();
        }
    }
    assert!(any_credential_present(&paths));
    assert_eq!(inferred_auth_mode(&paths, None), "custom");
    let credentials = std::fs::read_to_string(&paths.credentials).unwrap();
    assert!(credentials.contains("DEEPSEEK_API_KEY"));
    assert!(credentials.contains("OPENCODE_GO_API_KEY"));
    let settings = std::fs::read_to_string(&paths.settings).unwrap();
    assert!(settings.contains("https://opencode.ai/zen/go/v1"));
    let view = load_providers(&paths, Some("opencode-go"), Some("kimi-k3")).unwrap();
    let official = view
        .providers
        .iter()
        .find(|provider| provider.id == OFFICIAL_PROVIDER_ID)
        .unwrap();
    assert_eq!(
        official.base_url.as_deref(),
        Some("https://opencode.ai/zen/go/v1")
    );
}

#[test]
fn credentials_yaml_writes_under_refs_and_migrates_legacy_top_level_keys() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DshPaths {
        home: dir.path().to_path_buf(),
        settings: dir.path().join("settings.yaml"),
        credentials: dir.path().join(".credentials.yaml"),
        profile_dir: dir.path().join("profiles").join("default"),
    };
    std::fs::write(&paths.credentials, "DEEPSEEK_API_KEY: sk-legacy\n").unwrap();
    let view = load_providers(&paths, None, None).unwrap();
    let official = view
        .providers
        .iter()
        .find(|provider| provider.id == OFFICIAL_PROVIDER_ID)
        .unwrap();
    assert!(official.credential_present);
    assert_eq!(official.api_key.as_deref(), Some("sk-legacy"));
    let healed: Value =
        serde_yaml::from_str(&std::fs::read_to_string(&paths.credentials).unwrap()).unwrap();
    assert_eq!(healed.get("version").and_then(Value::as_u64), Some(1));
    assert!(healed.get("DEEPSEEK_API_KEY").is_none());
    assert_eq!(
        healed
            .get("refs")
            .and_then(|refs| refs.get("DEEPSEEK_API_KEY"))
            .and_then(Value::as_str),
        Some("sk-legacy")
    );
    assert_eq!(
        api_key_env_for_id(OFFICIAL_PROVIDER_ID),
        OFFICIAL_API_KEY_ENV
    );
    assert_eq!(
        normalize_models_urls("https://api.deepseek.com/").unwrap(),
        vec![
            "https://api.deepseek.com/v1/models".to_string(),
            "https://api.deepseek.com/models".to_string(),
        ]
    );
    assert_eq!(
        normalize_models_urls("https://api.deepseek.com/anthropic").unwrap(),
        vec![
            "https://api.deepseek.com/anthropic/v1/models".to_string(),
            "https://api.deepseek.com/anthropic/models".to_string(),
            "https://api.deepseek.com/v1/models".to_string(),
            "https://api.deepseek.com/models".to_string(),
        ]
    );
}

#[test]
fn official_anthropic_base_url_stays_in_deepseek_auth_mode_and_updates_env() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DshPaths {
        home: dir.path().to_path_buf(),
        settings: dir.path().join("settings.yaml"),
        credentials: dir.path().join(".credentials.yaml"),
        profile_dir: dir.path().join("profiles").join("default"),
    };
    let request = DshProviderSaveRequest {
        id: OFFICIAL_PROVIDER_ID.into(),
        display_name: Some("DeepSeek".into()),
        notes: None,
        api: None,
        base_url: Some(OFFICIAL_ANTHROPIC_BASE_URL.into()),
        api_key: Some("sk-official".into()),
        models: vec![],
        set_default: false,
        default_model: None,
    };
    let (view, mutations) = save_provider(&paths, request.clone()).unwrap();
    for mutation in &mutations {
        if let Some(bytes) = &mutation.replacement {
            std::fs::write(&mutation.path, bytes).unwrap();
        }
    }
    let official = view
        .providers
        .iter()
        .find(|provider| provider.id == OFFICIAL_PROVIDER_ID)
        .unwrap();
    assert_eq!(
        official.base_url.as_deref(),
        Some(OFFICIAL_ANTHROPIC_BASE_URL)
    );
    assert_eq!(official.api_key.as_deref(), Some("sk-official"));
    assert_eq!(inferred_auth_mode(&paths, None), "deepseek");
    let updates = default_env_updates(&request, &HashMap::new());
    assert_eq!(
        updates.get(BASE_URL_ENV),
        Some(&Some(OFFICIAL_ANTHROPIC_BASE_URL.to_string()))
    );
}
