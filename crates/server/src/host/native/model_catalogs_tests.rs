use super::*;

#[test]
fn cursor_parser_preserves_labels_and_default() {
    let (models, default_model) = parse_cursor_models(
        "Available models:\n\u{1b}[32mauto - Auto (default)\u{1b}[0m\ncomposer-1 - Composer 1\n",
    );
    assert_eq!(models.len(), 2);
    assert_eq!(models[1].id, "composer-1");
    assert_eq!(models[1].label, "Composer 1");
    assert_eq!(default_model.as_deref(), Some("auto"));
}

#[test]
fn openai_parser_sorts_deduplicates_and_reads_context() {
    let models = parse_openai_models(&serde_json::json!({
        "data": [
            {"id": "z-model"},
            {"id": "a-model", "context_length": 131072},
            {"id": "a-model"}
        ]
    }));
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "a-model");
    assert_eq!(models[0].context_window, Some(131072));
}

#[test]
fn openai_parser_reads_slug_string_ids_and_top_level_arrays() {
    let from_slug = parse_openai_models(&serde_json::json!({
        "models": [{"slug": "glm-5.3", "display_name": "GLM-5.3"}]
    }));
    assert_eq!(from_slug[0].id, "glm-5.3");
    assert_eq!(from_slug[0].label, "GLM-5.3");

    let from_strings = parse_openai_models(&serde_json::json!({
        "data": ["glm-5.3", "glm-5.2"]
    }));
    assert_eq!(
        from_strings
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>(),
        ["glm-5.2", "glm-5.3"]
    );

    let from_array = parse_openai_models(&serde_json::json!([{"id": "only-model"}]));
    assert_eq!(from_array[0].id, "only-model");
    assert!(parse_catalog_models(&serde_json::json!({"error": {"message": "missing"}})).is_none());
}

#[test]
fn endpoint_rejects_credentials_and_non_http_schemes() {
    assert!(validate_model_endpoint("file:///tmp/models").is_err());
    assert!(validate_model_endpoint("https://user:pass@example.com/v1").is_err());
    assert_eq!(
        validate_model_endpoint("https://example.com/v1")
            .unwrap()
            .as_str(),
        "https://example.com/v1/"
    );
}

fn catalog_url_strings(base: &str) -> Vec<String> {
    model_catalog_urls(&validate_model_endpoint(base).unwrap())
        .into_iter()
        .map(|url| url.to_string())
        .collect()
}

#[test]
fn catalog_urls_keep_versioned_openai_endpoints() {
    assert_eq!(
        catalog_url_strings("https://example.com/v1"),
        vec!["https://example.com/v1/models"]
    );
    assert_eq!(
        catalog_url_strings("https://api.z.ai/api/coding/paas/v4"),
        vec![
            "https://api.z.ai/api/coding/paas/v4/models",
            "https://api.z.ai/api/coding/paas/v4/v1/models",
        ]
    );
    assert_eq!(
        catalog_url_strings("https://generativelanguage.googleapis.com/v1beta"),
        vec!["https://generativelanguage.googleapis.com/v1beta/models"]
    );
    assert_eq!(
        catalog_url_strings("https://api.openai.com/v1/models"),
        vec!["https://api.openai.com/v1/models"]
    );
}

#[test]
fn catalog_urls_probe_anthropic_compat_bases_like_cc_switch() {
    assert_eq!(
        catalog_url_strings("https://api.z.ai/api/anthropic"),
        vec![
            "https://api.z.ai/api/anthropic/v1/models",
            "https://api.z.ai/v1/models",
            "https://api.z.ai/models",
        ]
    );
    assert_eq!(
        catalog_url_strings("https://api.deepseek.com/anthropic"),
        vec![
            "https://api.deepseek.com/anthropic/v1/models",
            "https://api.deepseek.com/v1/models",
            "https://api.deepseek.com/models",
        ]
    );
    assert_eq!(
        catalog_url_strings("https://api.siliconflow.cn"),
        vec![
            "https://api.siliconflow.cn/v1/models",
            "https://api.siliconflow.cn/models",
        ]
    );
    assert_eq!(
        catalog_url_strings("https://api.deepseek.com/anthropic/v1"),
        vec![
            "https://api.deepseek.com/anthropic/v1/models",
            "https://api.deepseek.com/v1/models",
            "https://api.deepseek.com/models",
        ]
    );
    assert_eq!(
        catalog_url_strings("https://api.openai.com/v1/chat/completions"),
        vec![
            "https://api.openai.com/v1/models",
            "https://api.openai.com/models",
        ]
    );
    assert_eq!(
        catalog_url_strings("https://gateway.example/api/openai/v1"),
        vec![
            "https://gateway.example/api/openai/v1/models",
            "https://gateway.example/v1/models",
            "https://gateway.example/models",
        ]
    );
}

#[test]
fn catalog_page_cursor_follows_anthropic_has_more() {
    assert_eq!(
        catalog_page_cursor(&serde_json::json!({
            "has_more": true,
            "last_id": "page-2"
        }))
        .as_deref(),
        Some("page-2")
    );
    assert!(
        catalog_page_cursor(&serde_json::json!({
            "has_more": false,
            "last_id": "page-2"
        }))
        .is_none()
    );
}

#[tokio::test]
async fn provider_catalog_uses_the_draft_endpoint_and_returns_normalized_models() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]);
        assert!(request.starts_with("GET /v1/models HTTP/1.1"));
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer draft-secret")
        );

        let body = r#"{"data":[{"id":"z-model"},{"id":"a-model","display_name":"A Model"},{"id":"a-model"}]}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let catalog = provider(
        AgentId::parse("codex").unwrap(),
        &format!("http://{address}/v1"),
        "draft-secret",
    )
    .await
    .unwrap();
    server.await.unwrap();

    assert_eq!(catalog.agent_id.as_str(), "codex");
    assert_eq!(catalog.models.len(), 2);
    assert_eq!(catalog.models[0].id, "a-model");
    assert_eq!(catalog.models[0].label, "A Model");
    assert_eq!(catalog.models[1].id, "z-model");
}

#[tokio::test]
async fn pi_provider_catalog_probes_with_both_credential_headers() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]).to_ascii_lowercase();
        assert!(request.starts_with("get /v1/models http/1.1"));
        assert!(request.contains("authorization: bearer draft-secret"));
        assert!(request.contains("x-api-key: draft-secret"));
        assert!(request.contains("anthropic-version: 2023-06-01"));

        let body = r#"{"data":[{"id":"glm-5.2"}]}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let catalog = provider(
        AgentId::parse("pi").unwrap(),
        &format!("http://{address}/v1"),
        "draft-secret",
    )
    .await
    .unwrap();
    server.await.unwrap();

    assert_eq!(catalog.agent_id.as_str(), "pi");
    assert_eq!(catalog.models.len(), 1);
    assert_eq!(catalog.models[0].id, "glm-5.2");
}

#[tokio::test]
async fn grok_provider_catalog_probes_the_same_way_as_pi() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]).to_ascii_lowercase();
        assert!(request.starts_with("get /v1/models http/1.1"));
        assert!(request.contains("authorization: bearer draft-secret"));
        assert!(request.contains("x-api-key: draft-secret"));
        assert!(request.contains("anthropic-version: 2023-06-01"));

        let body = r#"{"data":[{"id":"grok-4"}]}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let catalog = provider(
        AgentId::parse("grok").unwrap(),
        &format!("http://{address}/v1"),
        "draft-secret",
    )
    .await
    .unwrap();
    server.await.unwrap();

    assert_eq!(catalog.agent_id.as_str(), "grok");
    assert_eq!(catalog.models.len(), 1);
    assert_eq!(catalog.models[0].id, "grok-4");
}

#[tokio::test]
async fn anthropic_compat_base_probes_v1_models_not_bare_models() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]);
        assert!(request.starts_with("GET /api/anthropic/v1/models HTTP/1.1"));
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer draft-secret")
        );
        assert!(
            request
                .to_ascii_lowercase()
                .contains("x-api-key: draft-secret")
        );
        assert!(request.contains("anthropic-version: 2023-06-01"));

        let body = r#"{"data":[{"id":"glm-5.3","display_name":"GLM-5.3"}]}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let catalog = provider(
        AgentId::parse("claude_code").unwrap(),
        &format!("http://{address}/api/anthropic"),
        "draft-secret",
    )
    .await
    .unwrap();
    server.await.unwrap();

    assert_eq!(catalog.models.len(), 1);
    assert_eq!(catalog.models[0].id, "glm-5.3");
    assert_eq!(catalog.models[0].label, "GLM-5.3");
}

#[tokio::test]
async fn provider_catalog_skips_missing_or_non_catalog_candidates() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0_u8; 4096];
            let read = stream.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..read]);
            let (status, body) = if request.starts_with("GET /api/anthropic/v1/models ") {
                ("404 Not Found", r#"{"error":{"message":"not found"}}"#)
            } else if request.starts_with("GET /v1/models ") {
                ("200 OK", r#"{"data":[{"id":"glm-5.3"}]}"#)
            } else {
                panic!("unexpected request: {request}");
            };
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let catalog = provider(
        AgentId::parse("claude_code").unwrap(),
        &format!("http://{address}/api/anthropic"),
        "draft-secret",
    )
    .await
    .unwrap();
    server.await.unwrap();
    assert_eq!(catalog.models[0].id, "glm-5.3");
}

#[tokio::test]
async fn provider_catalog_stops_on_auth_failure() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..read]);
        assert!(request.starts_with("GET /api/anthropic/v1/models "));
        let body = r#"{"error":{"message":"invalid api key"}}"#;
        let response = format!(
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        let second = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
        assert!(
            second.is_err(),
            "401 must not fall through to later candidates"
        );
    });

    let error = provider(
        AgentId::parse("claude_code").unwrap(),
        &format!("http://{address}/api/anthropic"),
        "draft-secret",
    )
    .await
    .unwrap_err();
    server.await.unwrap();
    assert!(error.contains("HTTP 401"));
    assert!(error.contains("invalid api key"));
}

#[tokio::test]
async fn provider_catalog_reports_non_json_when_every_candidate_fails() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut request = vec![0_u8; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            let body = "<html>not json</html>";
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let error = provider(
        AgentId::parse("codex").unwrap(),
        &format!("http://{address}/v1"),
        "draft-secret",
    )
    .await
    .unwrap_err();
    server.abort();
    assert!(error.contains("not valid JSON"));
    assert!(error.contains("HTML"));
}

#[tokio::test]
async fn cursor_cannot_probe_a_reusable_provider_catalog() {
    let error = provider(
        AgentId::parse("cursor").unwrap(),
        "https://example.com/v1",
        "draft-secret",
    )
    .await
    .unwrap_err();
    assert_eq!(
        error,
        "This agent does not support provider model detection"
    );
}

#[tokio::test]
async fn antigravity_probes_the_gateway_with_the_same_protocol_as_agy() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
        }
        let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /tenant/v1beta/models "));
        assert!(request.contains("authorization: bearer gateway-key"));
        assert!(!request.contains("x-api-key"));
        let body =
            r#"{"models":[{"name":"models/acme/claude:high","displayName":"Claude (High)"}]}"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(reply.as_bytes()).await.unwrap();
    });
    let result = provider(
        AgentId::parse("antigravity").unwrap(),
        &format!("http://{address}/tenant"),
        "gateway-key",
    )
    .await
    .unwrap();
    server.await.unwrap();
    assert_eq!(result.models[0].id, "acme/claude:high");
    assert_eq!(result.models[0].label, "Claude (High)");
}

#[test]
fn codex_custom_catalog_clones_official_shape_and_excludes_entries() {
    let official = vec![
        serde_json::json!({
            "slug": "official-a",
            "display_name": "Official A",
            "visibility": "list",
            "priority": 0,
            "context_window": 1000,
            "required_shape": {"kept": true}
        }),
        serde_json::json!({
            "slug": "official-b",
            "display_name": "Official B",
            "visibility": "list",
            "priority": 1
        }),
    ];
    let request = CodexModelCatalogConfigRequest {
        customs: vec![api_types::CodexCustomModelRequest {
            slug: "gateway/model".to_string(),
            display_name: Some("Gateway Model".to_string()),
            context_window: Some(2048),
            base: "official-a".to_string(),
            overrides: Some(serde_json::json!({
                "default_verbosity": "high",
                "supports_parallel_tool_calls": false
            })),
        }],
        excluded_officials: vec!["official-b".to_string()],
        default_model: Some("gateway/model".to_string()),
    };
    validate_codex_config(&request, &official).unwrap();
    let expanded = expand_codex_catalog(&request, &official).unwrap();
    let models = expanded["models"].as_array().unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["slug"], "gateway/model");
    assert_eq!(models[0]["context_window"], 2048);
    assert_eq!(models[0]["required_shape"]["kept"], true);
    assert_eq!(models[0]["default_verbosity"], "high");
    assert_eq!(models[0]["supports_parallel_tool_calls"], false);
    assert_eq!(models[1]["slug"], "official-a");
}

#[test]
fn provider_catalog_keeps_custom_slugs_without_an_official_template() {
    let request = CodexModelCatalogConfigRequest {
        customs: vec![api_types::CodexCustomModelRequest {
            slug: "gpt-5.6-sol".to_string(),
            display_name: Some("GPT-5.6-Sol".to_string()),
            context_window: None,
            base: "gpt-5.5".to_string(),
            overrides: None,
        }],
        excluded_officials: Vec::new(),
        default_model: Some("gpt-5.6-sol".to_string()),
    };
    let expanded = expand_provider_codex_catalog(&request, &[]).unwrap();
    let models = expanded["models"].as_array().unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["slug"], "gpt-5.6-sol");
    assert_eq!(models[0]["display_name"], "GPT-5.6-Sol");
    assert_eq!(models[0]["visibility"], "list");
    assert_eq!(models[0]["supported_in_api"], true);
}

#[test]
fn imports_foreign_codex_catalog_as_compact_user_intent() {
    let official = vec![
        serde_json::json!({
            "slug": "official-a",
            "display_name": "Official A",
            "visibility": "list",
            "priority": 0,
            "context_window": 1000,
            "wire_api": "responses"
        }),
        serde_json::json!({
            "slug": "official-b",
            "display_name": "Official B",
            "visibility": "list",
            "priority": 1
        }),
    ];
    let foreign = serde_json::json!({
        "models": [
            official[0].clone(),
            {
                "slug": "gateway/model",
                "display_name": "Gateway Model",
                "visibility": "list",
                "priority": 1,
                "context_window": 4096,
                "wire_api": "chat"
            }
        ]
    });

    let imported = import_codex_catalog(&foreign, Some("gateway/model"), &official);

    assert_eq!(imported.customs.len(), 1);
    assert_eq!(imported.customs[0].slug, "gateway/model");
    assert_eq!(imported.customs[0].base, "official-a");
    assert_eq!(imported.customs[0].context_window, Some(4096));
    assert_eq!(
        imported.customs[0]
            .overrides
            .as_ref()
            .and_then(|value| value.get("wire_api")),
        Some(&serde_json::json!("chat"))
    );
    assert_eq!(imported.excluded_officials, vec!["official-b"]);
    assert_eq!(imported.default_model.as_deref(), Some("gateway/model"));
}

#[tokio::test]
async fn load_config_adopts_relative_external_catalog_without_rewriting_it() {
    let temp = tempfile::tempdir().unwrap();
    let catalog = temp.path().join("external.json");
    std::fs::write(
        &catalog,
        serde_json::to_vec(&serde_json::json!({
            "models": [{
                "slug": "custom-model",
                "display_name": "Custom",
                "visibility": "list"
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        temp.path().join("config.toml"),
        "model = \"custom-model\"\nmodel_catalog_json = \"external.json\"\n",
    )
    .unwrap();

    let loaded = load_codex_config(temp.path()).await.unwrap();

    assert!(loaded.active);
    assert_eq!(loaded.catalog_path, catalog.display().to_string());
    assert!(loaded.customs.is_empty());
    assert!(loaded.excluded_officials.is_empty());
    assert_eq!(loaded.default_model.as_deref(), Some("custom-model"));
    assert!(!temp.path().join(CODEX_SOURCE_FILE).exists());
    assert!(
        std::fs::read_to_string(&catalog)
            .unwrap()
            .contains("custom-model")
    );
}

#[tokio::test]
async fn load_config_keeps_external_catalog_without_official_document() {
    let temp = tempfile::tempdir().unwrap();
    let catalog = temp.path().join("external.json");
    std::fs::write(
        &catalog,
        serde_json::to_vec(&serde_json::json!({
            "models": [{
                "slug": "custom-model",
                "display_name": "Custom",
                "visibility": "list"
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        temp.path().join("config.toml"),
        "model = \"custom-model\"\nmodel_catalog_json = \"external.json\"\n",
    )
    .unwrap();

    let loaded = load_codex_config(temp.path()).await.unwrap();

    assert!(loaded.active);
    assert_eq!(loaded.catalog_path, catalog.display().to_string());
    assert!(loaded.customs.is_empty());
    assert_eq!(loaded.default_model.as_deref(), Some("custom-model"));
    assert!(!temp.path().join(CODEX_SOURCE_FILE).exists());
}

#[test]
fn opencode_and_mimo_code_support_provider_model_detection() {
    let catalog = agents::BuiltInProfileCatalog::management();
    for id in [
        "opencode",
        "mimo_code",
        "muse_code",
        "codex",
        "omp",
        "openclaw",
        "pi",
    ] {
        let agent_id = api_types::AgentId::parse(id).unwrap();
        assert!(
            catalog.supports_provider_model_detection(&agent_id),
            "{id} must support /models detection"
        );
    }
    let parsed = parse_openai_models(&serde_json::json!({
        "models": [{"model_id": "muse-preview", "display_name": "Muse Preview"}]
    }));
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].id, "muse-preview");
    assert_eq!(parsed[0].label, "Muse Preview");
}
