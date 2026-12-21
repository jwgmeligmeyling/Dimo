use agents::{
    LockedInstallSource, PlannedDistributionKind, PlannedInstallComponent,
    managed_node_download_urls_for_proxy, managed_uv_download_urls_for_proxy,
    node_verified_for_install, uv_verified_for_install,
};

use super::*;

#[test]
fn raw_gzip_archive_installs_as_the_single_binary() {
    use flate2::{Compression, write::GzEncoder};

    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(b"traex-binary").unwrap();
    let bytes = encoder.finish().unwrap();
    let destination = std::env::temp_dir().join(format!("dimo-gz-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&destination).unwrap();
    extract_archive(
        &bytes,
        "https://example.invalid/traex-windows-x86_64.exe.gz",
        &destination,
    )
    .unwrap();
    let staged = find_staged_executable(&destination, "traex").unwrap();
    assert_eq!(std::fs::read(&staged).unwrap(), b"traex-binary");
    let _ = std::fs::remove_dir_all(&destination);
}

#[test]
fn standalone_executable_extracts_as_single_binary_for_muse_code() {
    let pe_bytes = b"MZ\x90\x00muse-windows-payload";
    let elf_bytes = b"\x7fELF\x02\x01\x01\x00muse-linux-payload";
    let macho_bytes = b"\xcf\xfa\xed\xfemuse-macos-payload";
    for (label, bytes, url, expected_name) in [
        (
            "pe",
            pe_bytes.as_slice(),
            "https://mirror.dimo-ai.com/dl/facebook/lookaside/muse/download/?channel=muse&version=1.4.25-R9361.1&file=muse-x86-windows.exe",
            "muse-x86-windows.exe",
        ),
        (
            "elf",
            elf_bytes.as_slice(),
            "https://lookaside.facebook.com/lookaside/muse/download/?channel=muse&version=1.4.25-R9361.1&file=muse-x86-linux",
            "muse-x86-linux",
        ),
        (
            "macho",
            macho_bytes.as_slice(),
            "https://mirror.dimo-ai.com/dl/facebook/lookaside/muse/download/?channel=muse&version=1.4.25-R9361.1&file=muse-aarch64-macos",
            "muse-aarch64-macos",
        ),
    ] {
        let destination =
            std::env::temp_dir().join(format!("dimo-raw-{label}-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&destination).unwrap();
        extract_archive(bytes, url, &destination).unwrap();
        let staged = find_staged_executable(&destination, "muse").unwrap();
        assert_eq!(
            staged.file_name().and_then(|name| name.to_str()),
            Some(expected_name)
        );
        assert_eq!(std::fs::read(&staged).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(&destination);
    }

    let catalog = BuiltInProfileCatalog::bundled();
    let muse = catalog
        .profile(&AgentId::parse("muse_code").unwrap())
        .expect("muse_code profile");
    let agents::ProfileInstallSource::Binary { artifacts, .. } = &muse.install_sources[0] else {
        panic!("muse_code must use binary install source");
    };
    assert_eq!(artifacts.len(), 6);
    for artifact in artifacts {
        assert!(
            artifact.sha256.is_some(),
            "missing sha256 for {}",
            artifact.platform
        );
        let direct = utils::mirror::download_url_candidates_for_proxy(artifact.archive_url, false);
        assert!(
            direct[0]
                .starts_with("https://mirror.dimo-ai.com/dl/facebook/lookaside/muse/download/"),
            "direct traffic must route muse_code through mirror.dimo-ai.com: {:?}",
            direct
        );
        assert_eq!(direct[1], artifact.archive_url);
        let proxied = utils::mirror::download_url_candidates_for_proxy(artifact.archive_url, true);
        assert_eq!(proxied[0], artifact.archive_url);
        assert_eq!(proxied[1], direct[0]);
    }
}

#[test]
fn host_install_plans_npx_without_a_system_node() {
    let platform = current_platform();
    assert!(
        node_verified_for_install(false, &platform),
        "Host ACP install must plan npx distributions on {platform} without a system Node"
    );
}

#[test]
fn connected_app_host_install_downloads_node_with_mirrors() {
    let artifact = managed_node_artifact("linux-x86_64").expect("linux node");
    let with_proxy = managed_node_download_urls_for_proxy(&artifact, true);
    assert!(
        with_proxy[0].starts_with("https://nodejs.org/dist/"),
        "{}",
        with_proxy[0]
    );
    assert!(
        with_proxy.iter().any(|url| url.contains("npmmirror.com")),
        "a self-hosted Host must be able to bootstrap Node without SSH upload"
    );
    assert!(
        with_proxy
            .iter()
            .any(|url| url.contains("mirror.dimo-ai.com")),
        "Dimo mirror must be included as fallback"
    );

    let no_proxy = managed_node_download_urls_for_proxy(&artifact, false);
    assert!(
        no_proxy[0].contains("npmmirror.com"),
        "direct traffic must prefer public China mirror first: {}",
        no_proxy[0]
    );
    assert!(
        no_proxy
            .iter()
            .any(|url| url.contains("mirror.dimo-ai.com"))
    );
    assert!(
        no_proxy
            .last()
            .unwrap()
            .starts_with("https://nodejs.org/dist/")
    );
}

#[test]
fn host_install_routes_uv_and_kiro_sources_by_proxy_state() {
    let artifact = managed_uv_artifact("linux-x86_64").expect("linux uv");
    let uv_proxy = managed_uv_download_urls_for_proxy(&artifact, true);
    assert!(uv_proxy[0].starts_with("https://github.com/astral-sh/uv/releases/download/"));
    assert!(uv_proxy[1].starts_with("https://mirror.dimo-ai.com/dl/github/astral-sh/uv/"));

    let uv_direct = managed_uv_download_urls_for_proxy(&artifact, false);
    assert!(uv_direct[0].starts_with("https://mirror.dimo-ai.com/dl/github/astral-sh/uv/"));
    assert!(uv_direct[1].starts_with("https://github.com/astral-sh/uv/releases/download/"));

    let pip_proxy = utils::mirror::uv_install_mirror_candidates_for_proxy(true);
    assert_eq!(pip_proxy[0].0, utils::mirror::OFFICIAL_PYPI_INDEX);
    assert_eq!(pip_proxy.last().unwrap().0, utils::mirror::DIMO_PYPI_INDEX);

    let pip_direct = utils::mirror::uv_install_mirror_candidates_for_proxy(false);
    assert_eq!(pip_direct[0].0, utils::mirror::PUBLIC_PYPI_TUNA_INDEX);
    assert!(
        pip_direct
            .iter()
            .any(|(idx, _)| *idx == utils::mirror::DIMO_PYPI_INDEX)
    );
    assert_eq!(
        pip_direct.last().unwrap().0,
        utils::mirror::OFFICIAL_PYPI_INDEX
    );

    let kiro_direct = utils::mirror::download_url_candidates_for_proxy(
        "https://prod.download.cli.kiro.dev/stable/latest/manifest.json",
        false,
    );
    assert_eq!(
        kiro_direct,
        vec![
            "https://mirror.dimo-ai.com/dl/kiro-prod/stable/latest/manifest.json",
            "https://prod.download.cli.kiro.dev/stable/latest/manifest.json",
        ]
    );
    let kiro_proxy =
        utils::mirror::download_url_candidates_for_proxy("https://cli.kiro.dev/install.ps1", true);
    assert_eq!(
        kiro_proxy,
        vec![
            "https://cli.kiro.dev/install.ps1",
            "https://mirror.dimo-ai.com/dl/kiro-cli/install.ps1",
        ]
    );
}

#[test]
fn host_install_plans_uvx_without_a_system_uv() {
    let platform = current_platform();
    assert!(
        uv_verified_for_install(false, &platform),
        "Host ACP install must plan uvx distributions on {platform} without a system uv"
    );
}

#[test]
fn managed_node_runtime_is_under_the_user_toolchain_root() {
    let root = PathBuf::from("/tmp/dimo-share");
    let runtime = managed_node_runtime(&root).expect("current platform has managed Node");
    let path = runtime.node.to_string_lossy().replace('\\', "/");
    assert!(
        path.contains("agent-tools/node"),
        "managed Node must live under agent-tools: {path}"
    );
    assert!(path.contains(MANAGED_NODE_VERSION));
}

fn adapter_plan(version: &str) -> ResolvedInstallPlan {
    ResolvedInstallPlan {
        agent_id: AgentId::parse("pi").unwrap(),
        source: LockedInstallSource::BuiltInProfile,
        version: version.into(),
        platform: "test".into(),
        components: vec![PlannedInstallComponent {
            component_id: "acp_adapter".into(),
            distribution_kind: PlannedDistributionKind::Npx,
            version: version.into(),
            resolved_source: format!("pi-acp@{version}"),
            command: "npm".into(),
            args: Vec::new(),
            env: Default::default(),
            trust: agents::ArtifactTrust::EcosystemIntegrityRequired,
        }],
    }
}

fn adapter_installation(version: &str) -> InstalledPlan {
    InstalledPlan {
        launch_lock: SessionLaunchLock {
            agent_id: AgentId::parse("pi").unwrap(),
            absolute_acp_program: PathBuf::from("/tmp/pi-acp"),
            args: Vec::new(),
            env: Default::default(),
            runtime_version: String::new(),
            acp_version: version.into(),
        },
        components: vec![InstalledComponent {
            kind: "acp_adapter".into(),
            absolute_path: PathBuf::from("/tmp/pi-acp"),
            version: version.into(),
            sha256: None,
        }],
    }
}

#[test]
fn host_update_rejects_a_lock_that_is_still_behind_npm_latest() {
    let error = ensure_installation_matches_plan(
        &adapter_plan("0.0.35"),
        &adapter_installation("pi-acp 0.0.30"),
    )
    .unwrap_err();
    assert!(error.to_string().contains("outdated"), "{error}");
}

#[test]
fn host_update_accepts_the_planned_adapter_version() {
    ensure_installation_matches_plan(&adapter_plan("0.0.35"), &adapter_installation("0.0.35"))
        .unwrap();
}

#[test]
fn kiro_powershell_installer_sanitization_removes_interactive_prompt_and_preserves_staged_msi() {
    let kiro = AgentId::parse("kiro").unwrap();
    assert!(is_kiro_official_installer(
        &kiro,
        "https://cli.kiro.dev/install.ps1"
    ));
    assert!(is_kiro_official_installer(
        &kiro,
        "https://cli.kiro.dev/install"
    ));
    assert!(!is_kiro_official_installer(
        &kiro,
        "https://prod.download.cli.kiro.dev/stable/2.33.1/kirocli-x86_64-linux.zip"
    ));

    let original = r#"
$tempDir = Join-Path ([System.IO.Path]::GetTempPath()) "kiro-cli-install-$(Get-Random)"
Remove-Item -Path $tempDir -Recurse -Force -ErrorAction SilentlyContinue
Read-Host "Press Enter to exit"
"#;
    let sanitized = sanitize_kiro_powershell_script(original);
    assert!(
        !sanitized.contains("Read-Host \"Press Enter to exit\""),
        "non-interactive execution must not block on Read-Host: {sanitized}"
    );
    assert!(
        !sanitized.lines().any(|line| line.trim()
            == "Remove-Item -Path $tempDir -Recurse -Force -ErrorAction SilentlyContinue"),
        "tempDir removal must be commented out so MSI fallback can reuse the downloaded file: {sanitized}"
    );
}

#[test]
fn antigravity_component_probes_the_cli_version() {
    let antigravity = AgentId::parse("antigravity").unwrap();
    assert_eq!(
        component_version_args(&antigravity, "combined_runtime", "agy"),
        ["--version"]
    );
}

#[tokio::test]
async fn binary_install_replaces_in_use_executable_and_siblings_without_sharing_violation() {
    let temp = tempfile::tempdir().unwrap();
    let staging = temp.path().join("staging");
    let user_bin = temp.path().join("bin");
    tokio::fs::create_dir_all(&staging).await.unwrap();
    tokio::fs::create_dir_all(&user_bin).await.unwrap();

    let dest_exe = user_bin.join(if cfg!(windows) {
        "agy_acp_server.exe"
    } else {
        "agy_acp_server"
    });
    let dest_sibling = user_bin.join(if cfg!(windows) {
        "localharness_external.exe"
    } else {
        "localharness_external"
    });
    tokio::fs::write(&dest_exe, b"old-server").await.unwrap();
    tokio::fs::write(&dest_sibling, b"old-sibling")
        .await
        .unwrap();

    #[cfg(windows)]
    let (_locked_exe, _locked_sibling) = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x00000001;
        const FILE_SHARE_DELETE: u32 = 0x00000004;
        let f1 = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(&dest_exe)
            .unwrap();
        let f2 = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(&dest_sibling)
            .unwrap();
        let direct_err = std::fs::copy(&dest_exe, &dest_exe).unwrap_err();
        assert_eq!(direct_err.raw_os_error(), Some(32));
        (f1, f2)
    };

    let staged_exe = staging.join(dest_exe.file_name().unwrap());
    let staged_sibling = staging.join(dest_sibling.file_name().unwrap());
    tokio::fs::write(&staged_exe, b"new-server").await.unwrap();
    tokio::fs::write(&staged_sibling, b"new-sibling")
        .await
        .unwrap();

    let sibling_name = dest_sibling.file_name().unwrap().to_str().unwrap();
    install_staged_binary_and_siblings(&staged_exe, &dest_exe, &user_bin, &[sibling_name])
        .await
        .expect("updating a running/locked binary and its sibling must succeed");

    assert_eq!(tokio::fs::read(&dest_exe).await.unwrap(), b"new-server");
    assert_eq!(
        tokio::fs::read(&dest_sibling).await.unwrap(),
        b"new-sibling"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn run_npm_global_install_handles_spaced_npm_cmd_and_spaced_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let node_dir = temp.path().join("Program Files").join("nodejs");
    let prefix_dir = temp.path().join("Program Files").join("npm global");
    tokio::fs::create_dir_all(&node_dir).await.unwrap();
    tokio::fs::create_dir_all(&prefix_dir).await.unwrap();

    let marker = prefix_dir.join("installed.txt");
    let npm_cmd = node_dir.join("npm.cmd");
    let script = format!(
        "@echo off\r\necho %~6^|%*> \"{}\"\r\nexit /b 0\r\n",
        marker.display()
    );
    tokio::fs::write(&npm_cmd, script).await.unwrap();

    let component = PlannedInstallComponent {
        component_id: "acp_adapter".into(),
        distribution_kind: PlannedDistributionKind::Npx,
        version: "0.0.34".into(),
        resolved_source: "pi-acp@0.0.34".into(),
        command: "npm".into(),
        args: Vec::new(),
        env: Default::default(),
        trust: agents::ArtifactTrust::EcosystemIntegrityRequired,
    };
    let user_env =
        UserEnvironmentLayout::for_current_user(temp.path()).with_npm_prefix(prefix_dir.clone());

    run_npm_global_install(&npm_cmd, &component, &user_env, None, &mut |_, _| {})
        .await
        .expect("npm.cmd in spaced Program Files path with spaced --prefix must succeed");

    let recorded = tokio::fs::read_to_string(&marker).await.unwrap();
    let trimmed = recorded.trim();
    assert!(
        trimmed.starts_with(&format!("{}|", prefix_dir.display())),
        "expected prefix `{}` in `{trimmed}`",
        prefix_dir.display()
    );
    assert!(
        trimmed.ends_with("pi-acp@0.0.34"),
        "expected package spec at end of `{trimmed}`"
    );
}

fn write_fake_version_cli(dir: &Path, stem: &str, version_output: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    #[cfg(windows)]
    {
        let path = dir.join(format!("{stem}.cmd"));
        let script = format!(
            "@echo off\r\nif \"%~1\"==\"--version\" (\r\n  echo {version_output}\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n"
        );
        std::fs::write(&path, script).unwrap();
        path
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(stem);
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo \"{version_output}\"\n  exit 0\nfi\nexit 1\n"
        );
        std::fs::write(&path, script).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }
}

#[test]
fn native_engine_profiles_report_native_engine_catalog_detail() {
    let catalog = BuiltInProfileCatalog::bundled();
    let claude = catalog
        .profile(&AgentId::parse("claude_code").unwrap())
        .unwrap();
    let codex = catalog.profile(&AgentId::parse("codex").unwrap()).unwrap();
    assert_eq!(profile_detail(claude), "native engine claude");
    assert_eq!(profile_detail(codex), "native engine codex");
}

#[tokio::test]
async fn native_engine_verify_handshake_uses_version_probe_and_rejects_legacy_shims() {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("bin");
    let claude_cli = write_fake_version_cli(&bin, "claude", "2.1.325 (Claude Code)");
    let codex_cli = write_fake_version_cli(&bin, "codex", "codex-cli 0.169.0");
    let legacy_claude_shim = write_fake_version_cli(&bin, "claude-agent-acp", "0.94.0");
    let legacy_codex_shim = write_fake_version_cli(&bin, "codex-acp", "2.2.2");

    let claude_id = AgentId::parse("claude_code").unwrap();
    let codex_id = AgentId::parse("codex").unwrap();

    for (agent_id, cli_path, version) in [
        (&claude_id, claude_cli, "2.1.325"),
        (&codex_id, codex_cli, "0.169.0"),
    ] {
        let lock = SessionLaunchLock {
            agent_id: agent_id.clone(),
            absolute_acp_program: cli_path,
            args: Vec::new(),
            env: Default::default(),
            runtime_version: version.into(),
            acp_version: version.into(),
        };
        verify_handshake(agent_id, &lock, temp.path())
            .await
            .expect("native engine handshake must succeed via --version without ACP stdio");
    }

    for (agent_id, shim_path) in [
        (&claude_id, legacy_claude_shim),
        (&codex_id, legacy_codex_shim),
    ] {
        let lock = SessionLaunchLock {
            agent_id: agent_id.clone(),
            absolute_acp_program: shim_path,
            args: Vec::new(),
            env: Default::default(),
            runtime_version: "1.0.0".into(),
            acp_version: "1.0.0".into(),
        };
        let err = verify_handshake(agent_id, &lock, temp.path())
            .await
            .expect_err("legacy ACP shim must be rejected for native engine profile");
        assert!(err.to_string().contains("legacy ACP shim"), "{err}");
    }
}

#[tokio::test]
async fn native_engine_try_adopt_discovers_standalone_claude_and_codex_extra_dirs() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    write_fake_version_cli(
        &home.join(".local").join("bin"),
        "claude",
        "2.1.325 (Claude Code)",
    );
    write_fake_version_cli(
        &home
            .join("AppData")
            .join("Local")
            .join("Programs")
            .join("OpenAI")
            .join("Codex")
            .join("bin"),
        "codex",
        "codex-cli 0.169.0",
    );
    let user_env = UserEnvironmentLayout::for_current_user(home);

    for (raw_id, pkg, version, cmd) in [
        (
            "claude_code",
            "@anthropic-ai/claude-code",
            "2.1.325",
            "claude",
        ),
        ("codex", "@openai/codex", "0.169.0", "codex"),
    ] {
        let agent_id = AgentId::parse(raw_id).unwrap();
        let plan = ResolvedInstallPlan {
            agent_id: agent_id.clone(),
            source: LockedInstallSource::BuiltInProfile,
            version: version.into(),
            platform: current_platform(),
            components: vec![PlannedInstallComponent {
                component_id: "combined_runtime".into(),
                distribution_kind: PlannedDistributionKind::Npx,
                version: version.into(),
                resolved_source: format!("{pkg}@{version}"),
                command: cmd.into(),
                args: Vec::new(),
                env: Default::default(),
                trust: agents::ArtifactTrust::EcosystemIntegrityRequired,
            }],
        };
        let adopted = try_adopt_with_options(&agent_id, &plan, &user_env, Some(home), false, None)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("expected standalone {raw_id} CLI to be adopted"));
        assert_eq!(adopted.components.len(), 1);
        assert_eq!(adopted.components[0].kind, "combined_runtime");
        assert!(adopted.launch_lock.runtime_version.contains(version));
        assert!(adopted.launch_lock.acp_version.contains(version));
    }
}

#[test]
fn resolve_npm_package_bin_name_reads_package_json_bin_map_and_string() {
    let temp = tempfile::tempdir().unwrap();
    let kimi_pkg = temp
        .path()
        .join("node_modules")
        .join("@moonshot-ai")
        .join("kimi-code");
    std::fs::create_dir_all(&kimi_pkg).unwrap();
    std::fs::write(
        kimi_pkg.join("package.json"),
        r#"{"name":"@moonshot-ai/kimi-code","bin":{"kimi":"dist/main.mjs"}}"#,
    )
    .unwrap();
    assert_eq!(
        installers::resolve_npm_package_bin_name(temp.path(), "@moonshot-ai/kimi-code"),
        "kimi"
    );

    let unix_prefix = temp.path().join("unix");
    let string_pkg = unix_prefix
        .join("lib")
        .join("node_modules")
        .join("@scope")
        .join("custom-cli");
    std::fs::create_dir_all(&string_pkg).unwrap();
    std::fs::write(
        string_pkg.join("package.json"),
        r#"{"name":"@scope/custom-cli","bin":"./dist/index.js"}"#,
    )
    .unwrap();
    assert_eq!(
        installers::resolve_npm_package_bin_name(&unix_prefix, "@scope/custom-cli"),
        "custom-cli"
    );
}

#[test]
fn build_installed_plan_strips_acp_arg_for_hermes_acp() {
    let temp = tempfile::tempdir().unwrap();
    let hermes = AgentId::parse("hermes").unwrap();
    let user_env = UserEnvironmentLayout::for_current_user(temp.path());
    let plan = ResolvedInstallPlan {
        agent_id: hermes.clone(),
        source: LockedInstallSource::BuiltInProfile,
        version: "0.22.2".into(),
        platform: current_platform(),
        components: vec![PlannedInstallComponent {
            component_id: "combined_runtime".into(),
            distribution_kind: PlannedDistributionKind::Uvx,
            version: "0.22.2".into(),
            resolved_source: "hermes-agent[acp]".into(),
            command: "hermes".into(),
            args: vec!["acp".into()],
            env: Default::default(),
            trust: agents::ArtifactTrust::EcosystemIntegrityRequired,
        }],
    };
    let installed = build_installed_plan(
        &hermes,
        &plan,
        &user_env,
        vec![InstalledComponent {
            kind: "combined_runtime".into(),
            absolute_path: temp.path().join("hermes-acp"),
            version: "0.22.2".into(),
            sha256: None,
        }],
        None,
    )
    .unwrap();
    assert!(installed.launch_lock.args.is_empty());
}

#[test]
fn profile_node_requirements_reads_openclaw_node_24_requirement() {
    let openclaw = AgentId::parse("openclaw").unwrap();
    let plan = ResolvedInstallPlan {
        agent_id: openclaw,
        source: LockedInstallSource::BuiltInProfile,
        version: "2026.9.8".into(),
        platform: current_platform(),
        components: vec![PlannedInstallComponent {
            component_id: "combined_runtime".into(),
            distribution_kind: PlannedDistributionKind::Npx,
            version: "2026.9.8".into(),
            resolved_source: "openclaw@2026.9.8".into(),
            command: "openclaw".into(),
            args: vec!["acp".into()],
            env: Default::default(),
            trust: agents::ArtifactTrust::EcosystemIntegrityRequired,
        }],
    };
    let requirements = profile_node_requirements(&plan);
    assert!(
        requirements.iter().any(|req| req == ">=24.16.0"),
        "expected >=24.16.0 in {requirements:?}"
    );
}

#[test]
fn node_runtime_satisfies_requirements_checks_all_constraints() {
    let requirements = vec![
        ">=24.16.0".to_string(),
        ">=24.16.0 <25 || >=26.1.0".to_string(),
    ];
    assert!(!node_runtime_satisfies_requirements(None, &requirements));
    assert!(!node_runtime_satisfies_requirements(
        Some("v22.22.3"),
        &requirements
    ));
    assert!(!node_runtime_satisfies_requirements(
        Some("v24.15.0"),
        &requirements
    ));
    assert!(!node_runtime_satisfies_requirements(
        Some("v25.0.0"),
        &requirements
    ));
    assert!(node_runtime_satisfies_requirements(
        Some("v24.22.3"),
        &requirements
    ));
    assert!(node_runtime_satisfies_requirements(
        Some("v26.1.0"),
        &requirements
    ));
    assert!(node_runtime_satisfies_requirements(Some("v22.22.3"), &[]));
}

#[test]
fn build_installed_plan_prepends_managed_node_bin_dir_to_path() {
    let temp = tempfile::tempdir().unwrap();
    let openclaw = AgentId::parse("openclaw").unwrap();
    let user_env = UserEnvironmentLayout::for_current_user(temp.path());
    let managed_node_bin = temp.path().join("managed-node-24");
    let plan = ResolvedInstallPlan {
        agent_id: openclaw.clone(),
        source: LockedInstallSource::BuiltInProfile,
        version: "2026.9.8".into(),
        platform: current_platform(),
        components: vec![PlannedInstallComponent {
            component_id: "combined_runtime".into(),
            distribution_kind: PlannedDistributionKind::Npx,
            version: "2026.9.8".into(),
            resolved_source: "openclaw@2026.9.8".into(),
            command: "openclaw".into(),
            args: vec!["acp".into()],
            env: Default::default(),
            trust: agents::ArtifactTrust::EcosystemIntegrityRequired,
        }],
    };
    let installed = build_installed_plan(
        &openclaw,
        &plan,
        &user_env,
        vec![InstalledComponent {
            kind: "combined_runtime".into(),
            absolute_path: user_env.npm_bin.join("openclaw"),
            version: "2026.9.8".into(),
            sha256: None,
        }],
        Some(&managed_node_bin),
    )
    .unwrap();
    let path_value = installed.launch_lock.env.get("PATH").unwrap();
    let first_entry = std::env::split_paths(path_value).next().unwrap();
    assert_eq!(first_entry, managed_node_bin);
}

#[test]
fn live_prefix_has_bundled_node_detects_portable_node_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let portable_prefix = temp.path().join("portable-node");
    let clean_prefix = temp.path().join("clean-npm-prefix");
    std::fs::create_dir_all(&clean_prefix).unwrap();
    assert!(!live_prefix_has_bundled_node(&clean_prefix));

    #[cfg(windows)]
    {
        std::fs::create_dir_all(&portable_prefix).unwrap();
        std::fs::write(portable_prefix.join("node.exe"), b"").unwrap();
    }
    #[cfg(not(windows))]
    {
        std::fs::create_dir_all(portable_prefix.join("bin")).unwrap();
        std::fs::write(portable_prefix.join("bin").join("node"), b"").unwrap();
    }
    assert!(live_prefix_has_bundled_node(&portable_prefix));
}

#[tokio::test]
async fn run_npm_global_install_short_circuits_on_ebusy_and_unsupported_node_engine() {
    for (name, stderr_msg) in [
        (
            "ebusy",
            "npm error EBUSY: resource busy or locked, rename 'a' -> 'b'",
        ),
        (
            "engine",
            "[openclaw] error: openclaw requires Node.js >=24.16.0 (detected v22.22.3)",
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let log_file = temp.path().join("calls.log");
        let npm_path =
            write_fake_npm_script(temp.path(), None, &log_file, stderr_msg, "openclaw", false);
        let component = PlannedInstallComponent {
            component_id: "combined_runtime".into(),
            distribution_kind: PlannedDistributionKind::Npx,
            version: "2026.9.8".into(),
            resolved_source: "openclaw@2026.9.8".into(),
            command: "openclaw".into(),
            args: Vec::new(),
            env: Default::default(),
            trust: agents::ArtifactTrust::EcosystemIntegrityRequired,
        };
        let user_env = UserEnvironmentLayout::for_current_user(temp.path());
        let err = run_npm_global_install(&npm_path, &component, &user_env, None, &mut |_, _| {})
            .await
            .expect_err(&format!("{name} must fail"));
        let logged = std::fs::read_to_string(&log_file).unwrap();
        assert_eq!(
            logged.lines().count(),
            1,
            "{name} should fail fast after 1 attempt instead of retrying all mirrors: {err}\nlog:\n{logged}"
        );
    }
}

#[tokio::test]
async fn install_npm_falls_back_to_user_prefix_on_ebusy_and_reports_lock_if_both_locked() {
    let temp = tempfile::tempdir().unwrap();
    let locked_prefix = temp.path().join("locked-global-prefix");
    std::fs::create_dir_all(&locked_prefix).unwrap();
    let log_file = temp.path().join("calls.log");
    let npm_path = write_fake_npm_script(
        temp.path(),
        Some(&locked_prefix),
        &log_file,
        "npm error EBUSY: resource busy or locked, rename 'a' -> 'b'",
        "hermes",
        true,
    );
    let node = NodeRuntime {
        node: npm_path.with_file_name(if cfg!(windows) { "node.exe" } else { "node" }),
        npm: npm_path.clone(),
        bin_dir: npm_path.parent().unwrap().to_path_buf(),
    };
    let component = PlannedInstallComponent {
        component_id: "combined_runtime".into(),
        distribution_kind: PlannedDistributionKind::Npx,
        version: "0.23.2".into(),
        resolved_source: "hermes-agent@0.23.2".into(),
        command: "hermes".into(),
        args: Vec::new(),
        env: Default::default(),
        trust: agents::ArtifactTrust::EcosystemIntegrityRequired,
    };
    let mut user_env =
        UserEnvironmentLayout::for_current_user(temp.path()).with_npm_prefix(locked_prefix.clone());
    let expected_user_prefix = user_env.user_npm_prefix();
    let installed_bin = install_npm(&component, &mut user_env, Some(&node), &mut |_, _| {})
        .await
        .expect("EBUSY on global prefix should fall back to user npm prefix");
    assert_eq!(user_env.npm_prefix, expected_user_prefix);
    assert!(installed_bin.is_file());

    // Now test when the user prefix itself returns EBUSY -> surfaces lock diagnostic
    let log_file_2 = temp.path().join("calls2.log");
    let always_busy_npm = write_fake_npm_script(
        &temp.path().join("busy"),
        None,
        &log_file_2,
        "npm error EBUSY: resource busy or locked, rename 'a' -> 'b'",
        "hermes",
        false,
    );
    let busy_node = NodeRuntime {
        node: always_busy_npm.with_file_name(if cfg!(windows) { "node.exe" } else { "node" }),
        npm: always_busy_npm,
        bin_dir: temp.path().join("busy"),
    };
    let mut user_env_2 = UserEnvironmentLayout::for_current_user(temp.path());
    let err = install_npm(
        &component,
        &mut user_env_2,
        Some(&busy_node),
        &mut |_, _| {},
    )
    .await
    .expect_err("EBUSY on user prefix must fail with actionable hint");
    assert!(err.to_string().contains("EBUSY"), "{err}");
    assert!(
        err.to_string().contains("are locked or access was denied"),
        "expected lock guidance in error: {err}"
    );
}

fn write_fake_npm_script(
    dir: &Path,
    fail_only_for_prefix: Option<&Path>,
    log_file: &Path,
    stderr_msg: &str,
    bin_stem: &str,
    succeed_on_other_prefix: bool,
) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    #[cfg(windows)]
    {
        let path = dir.join("npm.cmd");
        let fail_prefix = fail_only_for_prefix
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let script = if succeed_on_other_prefix {
            format!(
                "@echo off\r\n\
                 echo %*>> \"{}\"\r\n\
                 if /I \"%npm_config_prefix%\"==\"{fail_prefix}\" (\r\n\
                   echo {stderr_msg} 1>&2\r\n\
                   exit /b 1\r\n\
                 )\r\n\
                 echo @echo ok> \"%npm_config_prefix%\\{bin_stem}.cmd\"\r\n\
                 exit /b 0\r\n",
                log_file.display(),
            )
        } else {
            format!(
                "@echo off\r\n\
                 echo %*>> \"{}\"\r\n\
                 echo {stderr_msg} 1>&2\r\n\
                 exit /b 1\r\n",
                log_file.display(),
            )
        };
        std::fs::write(&path, script).unwrap();
        path
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("npm");
        let fail_prefix = fail_only_for_prefix
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let script = if succeed_on_other_prefix {
            format!(
                "#!/bin/sh\n\
                 echo \"$*\" >> \"{}\"\n\
                 if [ \"$npm_config_prefix\" = \"{fail_prefix}\" ]; then\n\
                   echo \"{stderr_msg}\" >&2\n\
                   exit 1\n\
                 fi\n\
                 mkdir -p \"$npm_config_prefix/bin\"\n\
                 echo \"#!/bin/sh\" > \"$npm_config_prefix/bin/{bin_stem}\"\n\
                 chmod +x \"$npm_config_prefix/bin/{bin_stem}\"\n\
                 exit 0\n",
                log_file.display(),
            )
        } else {
            format!(
                "#!/bin/sh\n\
                 echo \"$*\" >> \"{}\"\n\
                 echo \"{stderr_msg}\" >&2\n\
                 exit 1\n",
                log_file.display(),
            )
        };
        std::fs::write(&path, script).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }
}

async fn spawn_test_download_server(
    routes: Vec<(&'static str, &'static str, Vec<u8>)>,
) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut req_buf = [0u8; 2048];
            let Ok(read) = socket.read(&mut req_buf).await else {
                continue;
            };
            if read == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&req_buf[..read]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let response = if let Some((_, content_type, body)) =
                routes.iter().find(|(route, _, _)| *route == path)
            {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let mut bytes = header.into_bytes();
                bytes.extend_from_slice(body);
                bytes
            } else {
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
            };
            let _ = socket.write_all(&response).await;
            let _ = socket.shutdown().await;
        }
    });
    (format!("http://{addr}"), handle)
}

#[tokio::test]
async fn download_archive_from_verified_falls_back_past_html_mirror_response() {
    let valid_payload = b"MZ\x90\x00muse-valid-windows-binary".to_vec();
    let expected_sha = format!("{:x}", Sha256::digest(&valid_payload));
    let (base, server) = spawn_test_download_server(vec![
        (
            "/mirror",
            "text/html; charset=\"utf-8\"",
            b"<!DOCTYPE html><html><body>Facebook error page</body></html>".to_vec(),
        ),
        (
            "/official",
            "application/octet-stream",
            valid_payload.clone(),
        ),
    ])
    .await;

    let urls = vec![format!("{base}/mirror"), format!("{base}/official")];
    let trust = agents::ArtifactTrust::ExpectedSha256 {
        sha256: expected_sha,
    };
    let (chosen_url, bytes) =
        download_archive_from_verified(&urls, MAX_MANAGED_TOOL_BYTES, |_, bytes| {
            verify_artifact_bytes(&trust, bytes, None)
                .map(|_| ())
                .map_err(|error| anyhow::anyhow!("{error}"))
        })
        .await
        .expect("must reject HTML mirror response and fall back to official candidate");

    server.abort();
    assert_eq!(chosen_url, format!("{base}/official"));
    assert_eq!(bytes, valid_payload);
}

#[tokio::test]
async fn download_archive_from_verified_falls_back_past_sha256_mismatch() {
    let valid_payload = b"MZ\x90\x00muse-valid-windows-binary".to_vec();
    let expected_sha = format!("{:x}", Sha256::digest(&valid_payload));
    let (base, server) = spawn_test_download_server(vec![
        (
            "/corrupt",
            "application/octet-stream",
            b"corrupt-mirror-bytes".to_vec(),
        ),
        (
            "/official",
            "application/octet-stream",
            valid_payload.clone(),
        ),
    ])
    .await;

    let urls = vec![format!("{base}/corrupt"), format!("{base}/official")];
    let trust = agents::ArtifactTrust::ExpectedSha256 {
        sha256: expected_sha,
    };
    let (chosen_url, bytes) =
        download_archive_from_verified(&urls, MAX_MANAGED_TOOL_BYTES, |_, bytes| {
            verify_artifact_bytes(&trust, bytes, None)
                .map(|_| ())
                .map_err(|error| anyhow::anyhow!("{error}"))
        })
        .await
        .expect("must fall back past SHA-256 mismatch to next candidate");

    server.abort();
    assert_eq!(chosen_url, format!("{base}/official"));
    assert_eq!(bytes, valid_payload);
}

#[tokio::test]
async fn download_archive_resumes_with_range_after_mid_stream_disconnect() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let full_payload: Vec<u8> = (0..64 * 1024).map(|i| (i % 251) as u8).collect();
    let total_len = full_payload.len();
    let cut_at = 20 * 1024;
    let payload_for_server = full_payload.clone();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_server = attempts.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind range test server");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut req_buf = [0u8; 4096];
            let n = socket.read(&mut req_buf).await.unwrap_or(0);
            if n == 0 {
                continue;
            }
            let req_text = String::from_utf8_lossy(&req_buf[..n]);
            let attempt = attempts_for_server.fetch_add(1, Ordering::SeqCst);
            let range_start = req_text
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("range").then(|| value.trim())
                })
                .and_then(|val| val.strip_prefix("bytes="))
                .and_then(|val| val.strip_suffix('-'))
                .and_then(|val| val.parse::<usize>().ok());

            if attempt == 0 {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {total_len}\r\nAccept-Ranges: bytes\r\nETag: \"antigravity-v1\"\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&payload_for_server[..cut_at]).await;
                let _ = socket.shutdown().await;
            } else if let Some(start) = range_start {
                assert_eq!(start, cut_at, "resume request must start at cut offset");
                assert!(
                    req_text
                        .lines()
                        .any(|l| l.eq_ignore_ascii_case("if-range: \"antigravity-v1\"")),
                    "resume request should send If-Range ETag: {req_text}"
                );
                let remaining = &payload_for_server[start..];
                let end = total_len - 1;
                let header = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nContent-Range: bytes {start}-{end}/{total_len}\r\nContent-Length: {}\r\nETag: \"antigravity-v1\"\r\nConnection: close\r\n\r\n",
                    remaining.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(remaining).await;
                let _ = socket.shutdown().await;
            } else {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {total_len}\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&payload_for_server).await;
                let _ = socket.shutdown().await;
            }
        }
    });

    let url = format!("http://{addr}/cli_windows_x64.exe");
    let downloaded = download_archive(&url, MAX_MANAGED_TOOL_BYTES)
        .await
        .expect("download_archive must resume via Range after mid-stream disconnect");
    server.abort();
    assert_eq!(downloaded, full_payload);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn download_archive_succeeds_for_slow_steady_stream_exceeding_chunk_timeout() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let chunks = [b"part-1-".as_slice(), b"part-2-", b"part-3-", b"part-4"];
    let total_len: usize = chunks.iter().map(|c| c.len()).sum();
    let expected: Vec<u8> = chunks.iter().copied().flatten().copied().collect();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind slow stream test server");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut req_buf = [0u8; 2048];
            let _ = socket.read(&mut req_buf).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {total_len}\r\nConnection: close\r\n\r\n"
            );
            let _ = socket.write_all(header.as_bytes()).await;
            for chunk in chunks {
                tokio::time::sleep(std::time::Duration::from_millis(90)).await;
                let _ = socket.write_all(chunk).await;
            }
            let _ = socket.shutdown().await;
        }
    });

    // Total transfer takes ~360ms (> chunk_timeout of 220ms), but every individual
    // chunk arrives well within chunk_timeout so the download must succeed.
    let config = DownloadArchiveConfig {
        headers_timeout: std::time::Duration::from_secs(2),
        chunk_timeout: std::time::Duration::from_millis(220),
        max_total_timeout: std::time::Duration::from_secs(5),
        max_zero_progress_retries: 2,
        max_total_attempts: 5,
        retry_backoff_base: std::time::Duration::from_millis(20),
        resume_delay: std::time::Duration::from_millis(10),
    };
    let mut progress_updates = 0usize;
    let downloaded = download_archive_with_config(
        &format!("http://{addr}/slow.exe"),
        MAX_MANAGED_TOOL_BYTES,
        config,
        |_downloaded, _total| {
            progress_updates += 1;
        },
    )
    .await
    .expect("slow steady stream must not be killed by a fixed total timeout");
    server.abort();
    assert_eq!(downloaded, expected);
    assert!(progress_updates > 0);
}

#[tokio::test]
async fn download_archive_recovers_from_chunk_stall_via_range_resume() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let full_payload: Vec<u8> = (0..16 * 1024).map(|i| (i % 199) as u8).collect();
    let total_len = full_payload.len();
    let cut_at = 4096;
    let payload_for_server = full_payload.clone();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_server = attempts.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind stall test server");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let payload_for_conn = payload_for_server.clone();
            let attempts_for_conn = attempts_for_server.clone();
            tokio::spawn(async move {
                let mut req_buf = [0u8; 4096];
                let n = socket.read(&mut req_buf).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                let req_text = String::from_utf8_lossy(&req_buf[..n]);
                let attempt = attempts_for_conn.fetch_add(1, Ordering::SeqCst);
                if attempt == 0 {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {total_len}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n"
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&payload_for_conn[..cut_at]).await;
                    // Stall silently longer than chunk_timeout.
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                } else {
                    let start = req_text
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("range").then(|| value.trim())
                        })
                        .and_then(|val| val.strip_prefix("bytes="))
                        .and_then(|val| val.strip_suffix('-'))
                        .and_then(|val| val.parse::<usize>().ok())
                        .expect("expected Range resume header");
                    let remaining = &payload_for_conn[start..];
                    let end = total_len - 1;
                    let header = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nContent-Range: bytes {start}-{end}/{total_len}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        remaining.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(remaining).await;
                    let _ = socket.shutdown().await;
                }
            });
        }
    });

    let config = DownloadArchiveConfig {
        headers_timeout: std::time::Duration::from_secs(2),
        chunk_timeout: std::time::Duration::from_millis(180),
        max_total_timeout: std::time::Duration::from_secs(5),
        max_zero_progress_retries: 2,
        max_total_attempts: 5,
        retry_backoff_base: std::time::Duration::from_millis(20),
        resume_delay: std::time::Duration::from_millis(10),
    };
    let downloaded = download_archive_with_config(
        &format!("http://{addr}/stalled.exe"),
        MAX_MANAGED_TOOL_BYTES,
        config,
        |_, _| {},
    )
    .await
    .expect("must recover from mid-stream stall via Range resume");
    server.abort();
    assert_eq!(downloaded, full_payload);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn download_archive_resets_buffer_when_server_returns_full_200_on_resume() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let full_payload = b"MZ\x90\x00complete-replacement-payload-bytes".to_vec();
    let total_len = full_payload.len();
    let payload_for_server = full_payload.clone();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_server = attempts.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind 200 fallback server");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut req_buf = [0u8; 2048];
            let n = socket.read(&mut req_buf).await.unwrap_or(0);
            if n == 0 {
                continue;
            }
            let attempt = attempts_for_server.fetch_add(1, Ordering::SeqCst);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {total_len}\r\nConnection: close\r\n\r\n"
            );
            let _ = socket.write_all(header.as_bytes()).await;
            if attempt == 0 {
                let _ = socket.write_all(&payload_for_server[..10]).await;
            } else {
                let _ = socket.write_all(&payload_for_server).await;
            }
            let _ = socket.shutdown().await;
        }
    });

    let config = DownloadArchiveConfig {
        resume_delay: std::time::Duration::from_millis(10),
        retry_backoff_base: std::time::Duration::from_millis(10),
        ..DownloadArchiveConfig::default()
    };
    let downloaded = download_archive_with_config(
        &format!("http://{addr}/no-range.exe"),
        MAX_MANAGED_TOOL_BYTES,
        config,
        |_, _| {},
    )
    .await
    .expect("must replace buffer cleanly on full 200 OK retry");
    server.abort();
    assert_eq!(downloaded, full_payload);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn download_archive_fails_fast_on_404_and_enforces_streaming_size_limit() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let not_found_attempts = Arc::new(AtomicUsize::new(0));
    let not_found_for_server = not_found_attempts.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind status/limit server");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut req_buf = [0u8; 2048];
            let n = socket.read(&mut req_buf).await.unwrap_or(0);
            if n == 0 {
                continue;
            }
            let req_text = String::from_utf8_lossy(&req_buf[..n]);
            let path = req_text
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            if path == "/missing" {
                not_found_for_server.fetch_add(1, Ordering::SeqCst);
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            } else {
                // Chunked response without Content-Length exceeding a 32-byte limit.
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n28\r\n0123456789012345678901234567890123456789\r\n0\r\n\r\n",
                    )
                    .await;
            }
            let _ = socket.shutdown().await;
        }
    });

    let err_404 = download_archive(&format!("http://{addr}/missing"), 1024)
        .await
        .expect_err("404 must fail");
    assert!(err_404.to_string().contains("404"), "got: {err_404}");
    assert_eq!(
        not_found_attempts.load(Ordering::SeqCst),
        1,
        "non-retryable 404 must fail fast without retrying"
    );

    let err_limit = download_archive(&format!("http://{addr}/oversize"), 32)
        .await
        .expect_err("oversize chunked response must fail");
    assert!(
        err_limit.to_string().contains("32 byte size limit"),
        "got: {err_limit}"
    );
    server.abort();
}

#[test]
fn parse_content_range_validates_rfc9110_values() {
    assert_eq!(
        parse_content_range("bytes 100-199/200"),
        Some((100, 199, Some(200)))
    );
    assert_eq!(parse_content_range("BYTES 0-0/*"), Some((0, 0, None)));
    assert_eq!(parse_content_range("bytes 200-100/300"), None);
    assert_eq!(parse_content_range("bytes 0-200/200"), None);
    assert_eq!(parse_content_range("items 0-10/20"), None);
    assert_eq!(parse_content_range("bytes */200"), None);
}

#[tokio::test]
async fn existing_component_reuses_sha256_verified_antigravity_standalone_binary() {
    let temp = tempfile::tempdir().unwrap();
    let user_env = UserEnvironmentLayout::for_home(temp.path());
    tokio::fs::create_dir_all(&user_env.user_bin).await.unwrap();
    let payload = b"MZ\x90\x00antigravity-1.5.29-binary";
    let expected_sha = format!("{:x}", Sha256::digest(payload));
    let exe_name = if cfg!(windows) {
        "cli_windows_x64.exe"
    } else {
        "antigravity"
    };
    let installed_path = user_env.user_bin.join(exe_name);
    tokio::fs::write(&installed_path, payload).await.unwrap();

    let antigravity = AgentId::parse("antigravity").unwrap();
    let component = PlannedInstallComponent {
        component_id: "combined_runtime".to_string(),
        distribution_kind: PlannedDistributionKind::Binary,
        version: "1.5.29".to_string(),
        resolved_source: format!("https://storage.googleapis.com/antigravity-public/{exe_name}"),
        command: format!("./{exe_name}"),
        args: vec!["acp".to_string(), "--process-per-session".to_string()],
        env: BTreeMap::new(),
        trust: agents::ArtifactTrust::ExpectedSha256 {
            sha256: expected_sha,
        },
    };

    let reused = existing_component(&antigravity, &component, &user_env, &[], None)
        .await
        .expect("matching SHA-256 binary must be reused without --version probe");
    assert_eq!(reused.1, "1.5.29");
    assert_eq!(
        reused.0.file_name().and_then(|name| name.to_str()),
        Some(exe_name)
    );

    let mut mismatched = component.clone();
    mismatched.trust = agents::ArtifactTrust::ExpectedSha256 {
        sha256: "0".repeat(64),
    };
    assert!(
        existing_component(&antigravity, &mismatched, &user_env, &[], None)
            .await
            .is_none(),
        "mismatched SHA-256 binary must not be reused"
    );
}
