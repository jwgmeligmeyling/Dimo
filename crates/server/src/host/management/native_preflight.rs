use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use agents::{AgentId, ProfileComponent};
use api_types::{
    AgentEnvironmentDiagnosticCheckView, AgentEnvironmentDiagnosticLevel, AgentPreflightItemView,
};
use utils::ui_locale::UiLocale;

use super::diagnostics_and_env::{
    InstalledComponent, check, resolve_management_program_from_components,
};

pub(super) fn legacy_shim_repair_detail(locale: UiLocale) -> &'static str {
    locale.pick(
        "Upgraded to the native engine. Install the official CLI runtime",
        "已升级至原生驱动引擎，请安装官方 CLI 运行时",
    )
}

pub(super) async fn resolve_required_agent_runtime(
    agent_id: &AgentId,
    profile: &agents::BuiltInProfile,
    components: &[InstalledComponent],
    discovered_acp_path: Option<&Path>,
    env: &HashMap<String, String>,
) -> Option<PathBuf> {
    if let Some(component) = components
        .iter()
        .find(|component| component.kind == "agent_runtime" && component.exists)
    {
        return Some(component.path.clone());
    }
    if agent_id.as_str() == "pi" {
        let command = env
            .get("PI_ACP_PI_COMMAND")
            .map(String::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("pi");
        if let Some(path) = agents::pi_trust::resolve_pi_command_in_env(command, env) {
            return Some(path);
        }
    }
    let mut component_paths = components
        .iter()
        .map(|component| component.path.display().to_string())
        .collect::<Vec<_>>();
    if let Some(path) = discovered_acp_path {
        component_paths.push(path.display().to_string());
    }
    for candidate in profile
        .external_candidates
        .iter()
        .filter(|candidate| candidate.component == ProfileComponent::AgentRuntime)
    {
        if let Some(path) = resolve_management_program_from_components(
            agent_id,
            candidate.executable,
            env,
            &component_paths,
        )
        .await
        {
            return Some(path);
        }
    }
    None
}

pub(super) fn is_native_engine_profile(agent_id: &AgentId) -> bool {
    crate::agent_install::is_native_engine_profile(agent_id)
}

fn runtime_preflight_item_label(locale: UiLocale) -> &'static str {
    locale.pick("Runtime entry", "运行入口")
}

pub(super) struct PrimaryRuntimePreflightInput<'a> {
    pub retired: bool,
    pub native_engine: bool,
    pub acp_ok: bool,
    pub legacy_shim_locked: bool,
    pub has_recorded_component: bool,
    pub acp_error: Option<&'a str>,
    pub external_installer_url: Option<&'a str>,
    pub adapter_relation: Option<agents::AcpAdapterRelation>,
    pub vendor_cli_path: Option<&'a Path>,
    pub version: Option<String>,
    pub path: Option<String>,
    pub repairable: bool,
}

pub(super) fn build_primary_runtime_preflight_item(
    input: PrimaryRuntimePreflightInput<'_>,
) -> AgentPreflightItemView {
    let ok = !input.retired && input.acp_ok;
    let detail = if input.retired {
        utils::ui_text!(
            "This agent is retained for history only.",
            "此 Agent 仅保留历史记录。"
        )
    } else if input.acp_ok {
        String::new()
    } else if input.native_engine && input.legacy_shim_locked {
        legacy_shim_repair_detail(UiLocale::current()).to_string()
    } else if let Some(error) = input.acp_error {
        error.to_string()
    } else if input.external_installer_url.is_some() {
        utils::ui_text!(
            "Kiro CLI is distributed through the official installer on this system. Install kiro-cli, then click Check now.",
            "Kiro CLI 在当前系统通过官方安装器分发，请先安装 kiro-cli 后点击立即检查。"
        )
    } else if input.native_engine {
        if input.has_recorded_component {
            utils::ui_text!(
                "The install path is recorded, but the native engine CLI executable was not found.",
                "已记录安装路径，但找不到原生引擎 CLI 可执行文件。"
            )
        } else {
            utils::ui_text!(
                "No official CLI runtime was found. Click Install runtime or install it in a terminal, then retry.",
                "未发现官方 CLI 运行时，请点击安装运行时或在终端安装后重试。"
            )
        }
    } else if !input.has_recorded_component {
        acp_missing_preflight_detail(input.adapter_relation, input.vendor_cli_path)
    } else {
        utils::ui_text!(
            "The install path is recorded, but the ACP executable was not found.",
            "已记录安装路径，但找不到 ACP 可执行文件。"
        )
    };

    AgentPreflightItemView {
        id: "acp".to_string(),
        label: runtime_preflight_item_label(UiLocale::current()).to_string(),
        status: if ok { "pass" } else { "fail" }.to_string(),
        detail,
        version: nonempty_preflight_text(input.version),
        path: nonempty_preflight_text(input.path),
        source: None,
        repairable: !input.retired && input.repairable,
        update_available: false,
        available_version: None,
        update_group: None,
    }
}

pub(super) fn nonempty_preflight_text(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

pub(super) fn acp_missing_preflight_detail(
    relation: Option<agents::AcpAdapterRelation>,
    vendor_cli_path: Option<&Path>,
) -> String {
    match (relation, vendor_cli_path) {
        (Some(relation), Some(path)) => utils::ui_text!(
            "Detected {} ({}), but no ACP adapter was found. The adapter and CLI share the {} login state.",
            "已检测到 {} ({})，但未发现 ACP 适配器；适配器与 CLI 共用 {} 登录态。",
            relation.native_label,
            path.display(),
            relation.shared_config_dir
        ),
        (Some(relation), None) => utils::ui_text!(
            "No ACP installation component was found. The adapter shares the {1} login state with {0}.",
            "未发现 ACP 安装组件（适配器与 {} 共用 {} 登录态）。",
            relation.native_label,
            relation.shared_config_dir
        ),
        (None, _) => utils::ui_text!(
            "No ACP installation component was found.",
            "未发现 ACP 安装组件。"
        ),
    }
}

pub(super) fn vendor_cli_diagnostic_check(
    relation: agents::AcpAdapterRelation,
    acp_present: bool,
    vendor_cli_path: Option<&Path>,
) -> AgentEnvironmentDiagnosticCheckView {
    let value = match vendor_cli_path {
        Some(path) if !acp_present => utils::ui_text!(
            "{} ({}) · Shares the {} login state (ACP adapter still required)",
            "{} ({}) · 共享 {} 登录态（仍需安装 ACP 适配器）",
            relation.native_label,
            path.display(),
            relation.shared_config_dir
        ),
        Some(path) => utils::ui_text!(
            "{} ({}) · Shares {}",
            "{} ({}) · 共享 {}",
            relation.native_label,
            path.display(),
            relation.shared_config_dir
        ),
        None => utils::ui_text!(
            "NOT RESOLVED ({}) · Shares {}",
            "NOT RESOLVED ({}) · 共享 {}",
            relation.native_cmd,
            relation.shared_config_dir
        ),
    };
    let level = match (acp_present, vendor_cli_path.is_some()) {
        (false, true) => AgentEnvironmentDiagnosticLevel::Warning,
        (true, true) => AgentEnvironmentDiagnosticLevel::Ok,
        (_, false) => AgentEnvironmentDiagnosticLevel::Info,
    };
    check(
        "vendor_cli",
        "agents.environmentDiagnosticVendorCli",
        value,
        level,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_runtime_preflight_item_normalizes_blank_version_and_marks_retired_history_only() {
        let blank_version = build_primary_runtime_preflight_item(PrimaryRuntimePreflightInput {
            retired: false,
            native_engine: true,
            acp_ok: true,
            legacy_shim_locked: false,
            has_recorded_component: true,
            acp_error: None,
            external_installer_url: None,
            adapter_relation: None,
            vendor_cli_path: None,
            version: Some("  ".to_string()),
            path: Some("/usr/local/bin/codex".to_string()),
            repairable: true,
        });
        assert_eq!(blank_version.status, "pass");
        assert_eq!(blank_version.version, None);
        assert_eq!(blank_version.path.as_deref(), Some("/usr/local/bin/codex"));

        let retired = build_primary_runtime_preflight_item(PrimaryRuntimePreflightInput {
            retired: true,
            native_engine: false,
            acp_ok: true,
            legacy_shim_locked: false,
            has_recorded_component: true,
            acp_error: None,
            external_installer_url: None,
            adapter_relation: None,
            vendor_cli_path: None,
            version: Some("1.0.0".to_string()),
            path: None,
            repairable: true,
        });
        assert_eq!(retired.status, "fail");
        assert!(!retired.repairable);
        assert_eq!(retired.detail, "This agent is retained for history only.");
    }

    #[test]
    fn vendor_cli_diagnostics_distinguish_adapter_missing_with_cli_vs_both_missing() {
        let relation = agents::acp_adapter_relation("zcode").expect("zcode wrapper relation");
        let cli_path = Path::new("/Users/alice/.local/bin/zcode");

        let detail_with_cli = acp_missing_preflight_detail(Some(relation), Some(cli_path));
        assert!(detail_with_cli.contains("ZCode CLI"));
        assert!(detail_with_cli.contains("~/.zcode"));
        assert!(detail_with_cli.contains("no ACP adapter was found"));

        let detail_without_cli = acp_missing_preflight_detail(Some(relation), None);
        assert!(detail_without_cli.contains("No ACP installation component was found"));
        assert!(detail_without_cli.contains("~/.zcode"));

        let check_missing_adapter_with_cli =
            vendor_cli_diagnostic_check(relation, false, Some(cli_path));
        assert_eq!(
            check_missing_adapter_with_cli.level,
            AgentEnvironmentDiagnosticLevel::Warning
        );
        assert!(check_missing_adapter_with_cli.value.contains("~/.zcode"));
        assert!(
            check_missing_adapter_with_cli
                .value
                .contains("ACP adapter still required")
        );

        let check_both_missing = vendor_cli_diagnostic_check(relation, false, None);
        assert_eq!(
            check_both_missing.level,
            AgentEnvironmentDiagnosticLevel::Info
        );
        assert!(check_both_missing.value.contains("NOT RESOLVED (zcode)"));
    }

    #[test]
    fn runtime_label_and_legacy_repair_detail_keep_both_language_variants() {
        let english = runtime_preflight_item_label(UiLocale::En);
        assert_eq!(english, "Runtime entry");
        assert!(
            !english
                .chars()
                .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
        );
        assert!(
            !legacy_shim_repair_detail(UiLocale::En)
                .chars()
                .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
        );
        assert_eq!(runtime_preflight_item_label(UiLocale::ZhCn), "运行入口");
        assert_eq!(
            legacy_shim_repair_detail(UiLocale::ZhCn),
            "已升级至原生驱动引擎，请安装官方 CLI 运行时"
        );
    }

    #[test]
    fn native_engine_preflight_item_uses_unified_runtime_entry_label_and_migrates_legacy_shims() {
        assert!(is_native_engine_profile(
            &AgentId::parse("claude_code").unwrap()
        ));
        assert!(is_native_engine_profile(&AgentId::parse("codex").unwrap()));
        assert!(agents::acp_adapter_relation("claude_code").is_none());
        assert!(agents::acp_adapter_relation("codex").is_none());

        let ready_item = build_primary_runtime_preflight_item(PrimaryRuntimePreflightInput {
            retired: false,
            native_engine: true,
            acp_ok: true,
            legacy_shim_locked: false,
            has_recorded_component: true,
            acp_error: None,
            external_installer_url: None,
            adapter_relation: None,
            vendor_cli_path: None,
            version: Some("2.1.325".to_string()),
            path: Some("/Users/alice/.local/bin/claude".to_string()),
            repairable: true,
        });
        assert_eq!(ready_item.id, "acp");
        assert_eq!(ready_item.label, "Runtime entry");
        assert_eq!(ready_item.status, "pass");
        assert!(ready_item.detail.is_empty());

        let acp_item = build_primary_runtime_preflight_item(PrimaryRuntimePreflightInput {
            retired: false,
            native_engine: false,
            acp_ok: true,
            legacy_shim_locked: false,
            has_recorded_component: true,
            acp_error: None,
            external_installer_url: None,
            adapter_relation: None,
            vendor_cli_path: None,
            version: Some("1.0.0".to_string()),
            path: Some("/usr/local/bin/pi-acp".to_string()),
            repairable: true,
        });
        assert_eq!(acp_item.label, "Runtime entry");

        let missing_item = build_primary_runtime_preflight_item(PrimaryRuntimePreflightInput {
            retired: false,
            native_engine: true,
            acp_ok: false,
            legacy_shim_locked: false,
            has_recorded_component: false,
            acp_error: None,
            external_installer_url: None,
            adapter_relation: None,
            vendor_cli_path: None,
            version: None,
            path: None,
            repairable: true,
        });
        assert_eq!(missing_item.label, "Runtime entry");
        assert_eq!(missing_item.status, "fail");
        assert!(!missing_item.detail.contains("ACP"));

        let legacy_shim_item = build_primary_runtime_preflight_item(PrimaryRuntimePreflightInput {
            retired: false,
            native_engine: true,
            acp_ok: false,
            legacy_shim_locked: true,
            has_recorded_component: true,
            acp_error: None,
            external_installer_url: None,
            adapter_relation: None,
            vendor_cli_path: None,
            version: None,
            path: None,
            repairable: true,
        });
        assert_eq!(legacy_shim_item.label, "Runtime entry");
        assert_eq!(legacy_shim_item.status, "fail");
        assert_eq!(
            legacy_shim_item.detail,
            legacy_shim_repair_detail(UiLocale::En)
        );
    }
}
