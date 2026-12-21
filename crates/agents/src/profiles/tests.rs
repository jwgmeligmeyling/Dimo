use workspace_utils::ui_locale::UiLocale;

use super::*;

#[test]
fn omp_profile_marks_bun_dependency_as_required_and_repairable() {
    let catalog = BuiltInProfileCatalog::bundled();
    let omp = catalog
        .profile(&AgentId::parse("omp").unwrap())
        .expect("omp profile");
    let bun = omp
        .dependencies
        .iter()
        .find(|dep| dep.id == "bun")
        .expect("omp bun dependency");
    assert_eq!(bun.executable, "bun");
    assert_eq!(bun.requirement, LocalizedText::same(">=1.3.14"));
    assert!(bun.required);
    assert!(bun.repairable);
}

#[test]
fn flagship_profiles_resolve_native_engine_topology_first_and_honor_acp_override() {
    let catalog = BuiltInProfileCatalog::bundled();
    let claude = catalog
        .profile(&AgentId::parse("claude_code").unwrap())
        .expect("claude_code profile");
    let codex = catalog
        .profile(&AgentId::parse("codex").unwrap())
        .expect("codex profile");
    let muse = catalog
        .profile(&AgentId::parse("muse_code").unwrap())
        .expect("muse_code profile");
    let opencode = catalog
        .profile(&AgentId::parse("opencode").unwrap())
        .expect("opencode profile");

    assert_eq!(
        claude.native_engine_kind(),
        Some(crate::engine::NativeEngineKind::ClaudeNative)
    );
    assert_eq!(
        codex.native_engine_kind(),
        Some(crate::engine::NativeEngineKind::CodexNative)
    );
    assert_eq!(
        muse.native_engine_kind(),
        Some(crate::engine::NativeEngineKind::MuseNative)
    );
    assert_eq!(opencode.native_engine_kind(), None);

    assert_eq!(
        claude.topology,
        ProfileTopology::NativeEngine(crate::engine::NativeEngineKind::ClaudeNative)
    );
    assert_eq!(
        codex.topology,
        ProfileTopology::NativeEngine(crate::engine::NativeEngineKind::CodexNative)
    );
    assert_eq!(
        muse.topology,
        ProfileTopology::NativeEngine(crate::engine::NativeEngineKind::MuseNative)
    );
    assert_eq!(
        claude.effective_topology(crate::engine::EngineRuntimePreference::NativeFirst, None),
        ProfileTopology::NativeEngine(crate::engine::NativeEngineKind::ClaudeNative)
    );
    assert_eq!(
        claude.effective_topology(crate::engine::EngineRuntimePreference::AcpOnly, None),
        ProfileTopology::NativeEngine(crate::engine::NativeEngineKind::ClaudeNative)
    );
    assert_eq!(
        codex.effective_topology(crate::engine::EngineRuntimePreference::NativeFirst, None),
        ProfileTopology::NativeEngine(crate::engine::NativeEngineKind::CodexNative)
    );
    assert_eq!(
        muse.effective_topology(crate::engine::EngineRuntimePreference::NativeFirst, None),
        ProfileTopology::NativeEngine(crate::engine::NativeEngineKind::MuseNative)
    );
    assert_eq!(
        claude.effective_topology(
            crate::engine::EngineRuntimePreference::NativeFirst,
            Some("acp")
        ),
        ProfileTopology::AdapterBacked
    );
    assert_eq!(
        opencode.effective_topology(crate::engine::EngineRuntimePreference::NativeFirst, None),
        ProfileTopology::NativeAcp
    );
}

#[test]
fn resolve_native_engine_cli_finds_standalone_install_dirs() {
    let home = tempfile::tempdir().unwrap();
    let claude_dir = home.path().join(".claude").join("local");
    let codex_dir = home.path().join("AppData/Local/Programs/OpenAI/Codex/bin");
    let muse_dir = home.path().join("AppData/Local/Programs/muse");
    std::fs::create_dir_all(&claude_dir).unwrap();
    std::fs::create_dir_all(&codex_dir).unwrap();
    std::fs::create_dir_all(&muse_dir).unwrap();
    #[cfg(windows)]
    let (claude_bin, codex_bin, muse_bin) = (
        claude_dir.join("claude.exe"),
        codex_dir.join("codex.exe"),
        muse_dir.join("muse.cmd"),
    );
    #[cfg(not(windows))]
    let (claude_bin, codex_bin, muse_bin) = (
        claude_dir.join("claude"),
        codex_dir.join("codex"),
        muse_dir.join("muse"),
    );
    std::fs::write(&claude_bin, b"claude").unwrap();
    std::fs::write(&codex_bin, b"codex").unwrap();
    std::fs::write(&muse_bin, b"muse").unwrap();

    assert_eq!(
        resolve_native_engine_cli("claude_code", home.path()),
        Some(claude_bin)
    );
    assert_eq!(
        resolve_native_engine_cli("codex", home.path()),
        Some(codex_bin)
    );
    assert_eq!(
        resolve_native_engine_cli("muse_code", home.path()),
        Some(muse_bin)
    );
    assert_eq!(
        suppressed_registry_ids_for_built_ins(),
        &["claude-acp", "claude-code-acp", "codex-acp"]
    );
}

#[test]
fn hermes_profile_distinguishes_hermes_and_hermes_acp_launch_args() {
    let catalog = BuiltInProfileCatalog::bundled();
    let hermes = catalog
        .profile(&AgentId::parse("hermes").unwrap())
        .expect("hermes profile");

    assert!(candidate_command_matches(
        "hermes",
        std::path::Path::new(r"C:\Users\dev\.local\bin\hermes.exe")
    ));
    assert!(candidate_command_matches(
        "hermes-acp",
        std::path::Path::new("/usr/local/bin/hermes-acp")
    ));

    assert_eq!(
        acp_launch_args_for_program(
            hermes,
            ProfileComponent::CombinedRuntime,
            Some(std::path::Path::new("/usr/local/bin/hermes"))
        ),
        vec!["acp".to_string()]
    );
    assert_eq!(
        acp_launch_args_for_program(
            hermes,
            ProfileComponent::CombinedRuntime,
            Some(std::path::Path::new("/usr/local/bin/hermes-acp"))
        ),
        Vec::<String>::new()
    );

    let mut args = vec!["acp".to_string()];
    normalize_acp_launch_args_for_program(
        hermes,
        ProfileComponent::CombinedRuntime,
        Some(std::path::Path::new("/usr/local/bin/hermes-acp")),
        &mut args,
    );
    assert!(args.is_empty());

    let mut duplicate = vec!["acp".to_string(), "acp".to_string()];
    normalize_acp_launch_args_for_program(
        hermes,
        ProfileComponent::CombinedRuntime,
        Some(std::path::Path::new("/usr/local/bin/hermes")),
        &mut duplicate,
    );
    assert_eq!(duplicate, vec!["acp".to_string()]);

    assert_eq!(
        version_args_for_program(
            hermes,
            ProfileComponent::CombinedRuntime,
            Some(std::path::Path::new("/usr/local/bin/hermes-acp"))
        ),
        &["--version"]
    );
}

#[test]
fn profile_text_is_english_for_english_users_and_keeps_the_chinese_wording() {
    let catalog = BuiltInProfileCatalog::management();
    let mut texts = Vec::new();
    for profile in catalog.profiles() {
        for dependency in profile.dependencies {
            texts.extend([dependency.label, dependency.requirement]);
        }
        for action in profile.management_actions {
            texts.extend([action.label, action.description]);
        }
        for field in profile.native_config.iter().flat_map(|config| config.fields) {
            texts.extend([field.label, field.description]);
            texts.extend(field.options.iter().map(|(_, label)| *label));
        }
    }
    for text in &texts {
        let en = text.pick(UiLocale::En);
        assert!(
            !en.chars()
                .any(|c| matches!(c, '\u{3000}'..='\u{303f}' | '\u{3400}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')),
            "Chinese text or punctuation in `{en}`"
        );
        assert!(!en.is_empty() && !text.pick(UiLocale::ZhCn).is_empty());
    }
    let chinese = |text: &str| texts.iter().any(|item| item.pick(UiLocale::ZhCn) == text);
    assert!(chinese("推理强度") && chinese("工具审批模式") && chinese("随 Node.js 安装"));
}
