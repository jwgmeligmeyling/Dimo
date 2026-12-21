use super::*;

pub(super) const fn text(en: &'static str, zh: &'static str) -> LocalizedText {
    LocalizedText::new(en, zh)
}

pub(super) const fn same(text: &'static str) -> LocalizedText {
    LocalizedText::same(text)
}

pub(super) const DESKTOP_PLATFORMS: &[&str] = &[
    "darwin-aarch64",
    "darwin-x86_64",
    "linux-aarch64",
    "linux-x86_64",
    "windows-aarch64",
    "windows-x86_64",
];

pub(super) const CLAUDE_CANDIDATES: &[ProfileExternalCandidate] = &[ProfileExternalCandidate {
    component: ProfileComponent::CombinedRuntime,
    executable: "claude",
    version_args: &["--version"],
    acp_args: &[],
}];
pub(super) const CODEX_CANDIDATES: &[ProfileExternalCandidate] = &[ProfileExternalCandidate {
    component: ProfileComponent::CombinedRuntime,
    executable: "codex",
    version_args: &["--version"],
    acp_args: &[],
}];
pub(super) const MUSE_CANDIDATES: &[ProfileExternalCandidate] = &[ProfileExternalCandidate {
    component: ProfileComponent::CombinedRuntime,
    executable: "muse",
    version_args: &["--version"],
    acp_args: &[],
}];
pub(super) const OPENCODE_ACP_ARGS: &[&str] = &["acp"];
pub(super) const OPENCODE_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("opencode", OPENCODE_ACP_ARGS)];
pub(super) const MIMO_ACP_ARGS: &[&str] = &["acp"];
pub(super) const MIMO_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("mimo", MIMO_ACP_ARGS)];
pub(super) const PI_CANDIDATES: &[ProfileExternalCandidate] = &[
    ProfileExternalCandidate {
        component: ProfileComponent::AgentRuntime,
        executable: "pi",
        version_args: &["--version"],
        acp_args: &[],
    },
    ProfileExternalCandidate {
        component: ProfileComponent::AcpAdapter,
        executable: "pi-acp",
        version_args: &["--version"],
        acp_args: &[],
    },
];
pub(super) const ANTIGRAVITY_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("agy", ANTIGRAVITY_LAUNCH_ARGS)];
pub(super) const ANTIGRAVITY_PLATFORMS: &[&str] = &[
    "darwin-aarch64",
    "darwin-x86_64",
    "linux-aarch64",
    "linux-x86_64",
    "windows-aarch64",
    "windows-x86_64",
];
pub(super) const ANTIGRAVITY_LAUNCH_ARGS: &[&str] = &["acp"];
pub(super) const OPENCLAW_ACP_ARGS: &[&str] = &["acp"];
pub(super) const OPENCLAW_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("openclaw", OPENCLAW_ACP_ARGS)];
pub(super) const CLINE_ACP_ARGS: &[&str] = &["--acp"];
pub(super) const CLINE_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("cline", CLINE_ACP_ARGS)];
pub(super) const HERMES_ACP_ARGS: &[&str] = &["acp"];
pub(super) const HERMES_CANDIDATES: &[ProfileExternalCandidate] = &[
    external_acp("hermes", HERMES_ACP_ARGS),
    external("hermes-acp"),
];
pub(super) const CODEBUDDY_ACP_ARGS: &[&str] = &["--acp"];
pub(super) const CODEBUDDY_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("codebuddy", CODEBUDDY_ACP_ARGS)];
pub(super) const KIMI_ACP_ARGS: &[&str] = &["acp"];
pub(super) const KIMI_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("kimi", KIMI_ACP_ARGS)];
pub(super) const GROK_ACP_ARGS: &[&str] = &["agent", "stdio"];
pub(super) const GROK_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("grok", GROK_ACP_ARGS)];
pub(super) const CURSOR_ACP_ARGS: &[&str] = &["acp"];
pub(super) const CURSOR_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("cursor-agent", CURSOR_ACP_ARGS)];
pub(super) const DEEPSEEK_HARNESS_CANDIDATES: &[ProfileExternalCandidate] =
    &[external("deepseek-acp")];
/// `omp` without `acp` is the interactive TUI. The subcommand is the stdio server.
pub(super) const OMP_ACP_ARGS: &[&str] = &["acp"];
pub(super) const OMP_CANDIDATES: &[ProfileExternalCandidate] = &[external_acp("omp", OMP_ACP_ARGS)];
/// Qoder CLI turns into an ACP stdio server with `--acp`; without it the same
/// executable starts the interactive TUI. Both published executable names are
/// probed because the official ACP guide uses `qoder` while the Model Studio
/// install guide verifies `qodercli`.
pub(super) const QODER_ACP_ARGS: &[&str] = &["--acp"];
pub(super) const QODER_CANDIDATES: &[ProfileExternalCandidate] = &[
    external_acp("qoder", QODER_ACP_ARGS),
    external_acp("qodercli", QODER_ACP_ARGS),
];
/// `kiro-cli acp` is the native ACP server. A bare `kiro-cli` starts the TUI.
pub(super) const KIRO_ACP_ARGS: &[&str] = &["acp"];
pub(super) const KIRO_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("kiro-cli", KIRO_ACP_ARGS)];
/// The CLI runs on these desktops. Managed install artifacts exist only for
/// Linux zip archives; macOS is a DMG and Windows is an MSI, which this
/// installer does not extract. PATH detection still launches `kiro-cli acp`.
pub(super) const KIRO_PLATFORMS: &[&str] = &[
    "darwin-aarch64",
    "darwin-x86_64",
    "linux-aarch64",
    "linux-x86_64",
    "windows-x86_64",
];
pub(super) const AUGGIE_ACP_ARGS: &[&str] = &["--acp"];
pub(super) const AUGGIE_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("auggie", AUGGIE_ACP_ARGS)];
/// `acp serve` is the documented stdio server. Global flags, when present,
/// must precede the subcommand; Dimo does not pass permission overrides.
pub(super) const TRAE_ACP_ARGS: &[&str] = &["acp", "serve"];
pub(super) const TRAE_CANDIDATES: &[ProfileExternalCandidate] = &[
    external_acp("traex", TRAE_ACP_ARGS),
    external_acp("traecli", TRAE_ACP_ARGS),
    external_acp("trae-cli", TRAE_ACP_ARGS),
];
/// Published bins are `command-code`, `commandcode`, and `cmdc`. `cmd` is the
/// Windows shell and is not a candidate.
pub(super) const COMMAND_CODE_ACP_ARGS: &[&str] = &["acp"];
pub(super) const COMMAND_CODE_CANDIDATES: &[ProfileExternalCandidate] = &[
    external_acp("command-code", COMMAND_CODE_ACP_ARGS),
    external_acp("cmdc", COMMAND_CODE_ACP_ARGS),
    external_acp("commandcode", COMMAND_CODE_ACP_ARGS),
];
/// `zcode-acp-server server` is the pinned community bridge. Without `server`
/// the same bin opens a TTY. The official `zcode` binary is not an ACP server.
pub(super) const ZCODE_ACP_ARGS: &[&str] = &["server"];
pub(super) const ZCODE_CANDIDATES: &[ProfileExternalCandidate] =
    &[external_acp("zcode-acp-server", ZCODE_ACP_ARGS)];

pub(super) const fn external(executable: &'static str) -> ProfileExternalCandidate {
    ProfileExternalCandidate {
        component: ProfileComponent::CombinedRuntime,
        executable,
        version_args: &["--version"],
        acp_args: &[],
    }
}

pub(super) const fn external_acp(
    executable: &'static str,
    acp_args: &'static [&'static str],
) -> ProfileExternalCandidate {
    ProfileExternalCandidate {
        component: ProfileComponent::CombinedRuntime,
        executable,
        version_args: &["--version"],
        acp_args,
    }
}

pub(super) const NODE_20_DEPENDENCIES: &[ProfileDependency] = &[
    dependency(
        "node",
        same("Node.js"),
        "node",
        &["--version"],
        same(">=20"),
        true,
    ),
    dependency(
        "npm",
        same("npm"),
        "npm",
        &["--version"],
        text("Bundled with Node.js", "随 Node.js 安装"),
        true,
    ),
];
pub(super) const NODE_22_DEPENDENCIES: &[ProfileDependency] = &[
    dependency(
        "node",
        same("Node.js"),
        "node",
        &["--version"],
        same(">=22"),
        true,
    ),
    dependency(
        "npm",
        same("npm"),
        "npm",
        &["--version"],
        text("Bundled with Node.js", "随 Node.js 安装"),
        true,
    ),
];
pub(super) const NODE_22_19_DEPENDENCIES: &[ProfileDependency] = &[
    dependency(
        "node",
        same("Node.js"),
        "node",
        &["--version"],
        same(">=22.19"),
        true,
    ),
    dependency(
        "npm",
        same("npm"),
        "npm",
        &["--version"],
        text("Bundled with Node.js", "随 Node.js 安装"),
        true,
    ),
];
pub(super) const NODE_24_16_DEPENDENCIES: &[ProfileDependency] = &[
    dependency(
        "node",
        same("Node.js"),
        "node",
        &["--version"],
        same(">=24.16.0"),
        true,
    ),
    dependency(
        "npm",
        same("npm"),
        "npm",
        &["--version"],
        text("Bundled with Node.js", "随 Node.js 安装"),
        true,
    ),
];
pub(super) const OMP_DEPENDENCIES: &[ProfileDependency] = &[
    dependency(
        "node",
        same("Node.js"),
        "node",
        &["--version"],
        same(">=20"),
        true,
    ),
    dependency(
        "npm",
        same("npm"),
        "npm",
        &["--version"],
        text("Bundled with Node.js", "随 Node.js 安装"),
        true,
    ),
    ProfileDependency {
        id: "bun",
        label: same("Bun"),
        executable: "bun",
        version_args: &["--version"],
        requirement: same(">=1.3.14"),
        required: true,
        repairable: true,
    },
];
pub(super) const ARCHIVE_DEPENDENCIES: &[ProfileDependency] = &[dependency(
    "archive",
    text("Archive extractor", "归档解压工具"),
    "tar",
    &["--version"],
    text(
        "Bundled with the OS (not needed for ZIP on Windows)",
        "系统自带（Windows ZIP 无需）",
    ),
    false,
)];

pub(super) const fn dependency(
    id: &'static str,
    label: LocalizedText,
    executable: &'static str,
    version_args: &'static [&'static str],
    requirement: LocalizedText,
    required: bool,
) -> ProfileDependency {
    ProfileDependency {
        id,
        label,
        executable,
        version_args,
        requirement,
        required,
        repairable: false,
    }
}

pub(super) const EMPTY_OPTIONS: &[(&str, LocalizedText)] = &[];
pub(super) const EFFORT_OPTIONS: &[(&str, LocalizedText)] = &[
    ("low", text("Low", "低")),
    ("medium", text("Medium", "中")),
    ("high", text("High", "高")),
    ("xhigh", text("Extra high", "极高")),
];
pub(super) const CLAUDE_PERMISSION_OPTIONS: &[(&str, LocalizedText)] = &[
    ("default", text("Ask by default", "默认询问")),
    (
        "acceptEdits",
        text("Accept edits automatically", "自动接受编辑"),
    ),
    ("plan", text("Plan mode", "计划模式")),
    (
        "bypassPermissions",
        text("Bypass permission prompts", "跳过权限确认"),
    ),
];
pub(super) const CLAUDE_UPDATE_OPTIONS: &[(&str, LocalizedText)] = &[
    ("stable", text("Stable", "稳定版")),
    ("latest", text("Latest", "最新版")),
];
pub(super) const CLAUDE_SETTINGS_FIELDS: &[NativeConfigField] = &[
    authentication(text_field(
        "anthropic_base_url",
        same("API URL"),
        text(
            "URL of the Anthropic API or a compatible gateway",
            "Anthropic API 或兼容网关地址",
        ),
        &["env", "ANTHROPIC_BASE_URL"],
    )),
    authentication(secret_field(
        "anthropic_api_key",
        same("API Key"),
        text(
            "Saved as ANTHROPIC_API_KEY for Claude Code",
            "写入 Claude Code 的 ANTHROPIC_API_KEY",
        ),
        &["env", "ANTHROPIC_API_KEY"],
    )),
    authentication(text_field(
        "haiku_model",
        text("Default Haiku model", "Haiku 默认模型"),
        text(
            "Model the haiku alias resolves to",
            "haiku 别名解析到的模型",
        ),
        &["env", "ANTHROPIC_DEFAULT_HAIKU_MODEL"],
    )),
    authentication(text_field(
        "sonnet_model",
        text("Default Sonnet model", "Sonnet 默认模型"),
        text(
            "Model the sonnet alias resolves to",
            "sonnet 别名解析到的模型",
        ),
        &["env", "ANTHROPIC_DEFAULT_SONNET_MODEL"],
    )),
    authentication(text_field(
        "opus_model",
        text("Default Opus model", "Opus 默认模型"),
        text("Model the opus alias resolves to", "opus 别名解析到的模型"),
        &["env", "ANTHROPIC_DEFAULT_OPUS_MODEL"],
    )),
    select_field(
        "effort_level",
        text("Reasoning effort", "推理强度"),
        text(
            "Persistent effortLevel for models that support it",
            "支持模型的持久化 effortLevel",
        ),
        &["effortLevel"],
        EFFORT_OPTIONS,
    ),
    select_field(
        "permission_mode",
        text("Default permission mode", "默认权限模式"),
        text(
            "Permission policy Claude Code starts with",
            "Claude Code 启动后的默认权限策略",
        ),
        &["permissions", "defaultMode"],
        CLAUDE_PERMISSION_OPTIONS,
    ),
    boolean_field_default(
        "include_co_authored_by",
        text("Commit attribution", "提交署名"),
        text(
            "Credit Claude in commits and pull requests",
            "在提交和 Pull Request 中加入 Claude 署名",
        ),
        &["includeCoAuthoredBy"],
        "true",
    ),
    select_field(
        "claude_send_attribution_header",
        text("Send attribution header", "发送归因请求头"),
        text(
            "Controls CLAUDE_CODE_ATTRIBUTION_HEADER",
            "控制 CLAUDE_CODE_ATTRIBUTION_HEADER",
        ),
        &["env", "CLAUDE_CODE_ATTRIBUTION_HEADER"],
        &[("0", text("Off", "关闭")), ("1", text("On", "开启"))],
    ),
    select_field(
        "claude_disable_nonessential_traffic",
        text("Disable nonessential traffic", "禁用非必要流量"),
        text(
            "Controls telemetry and nonessential network requests",
            "控制遥测与非必要网络请求",
        ),
        &["env", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"],
        &[("0", text("Off", "关闭")), ("1", text("On", "开启"))],
    ),
    select_field(
        "auto_updates_channel",
        text("Update channel", "更新通道"),
        text(
            "Release channel Claude Code uses for automatic updates",
            "Claude Code 自动更新使用的发布通道",
        ),
        &["autoUpdatesChannel"],
        CLAUDE_UPDATE_OPTIONS,
    ),
];
pub(super) const CLAUDE_CONFIG: &[NativeConfigBinding] = &[NativeConfigBinding {
    binding_id: "settings",
    home_relative_path: ".claude/settings.json",
    directory_override_env: Some("CLAUDE_CONFIG_DIR"),
    override_relative_path: "settings.json",
    format: NativeConfigFormat::Json,
    fields: CLAUDE_SETTINGS_FIELDS,
}];
pub(super) const CODEX_AUTH_FIELDS: &[NativeConfigField] = &[authentication(secret_field(
    "openai_api_key",
    same("OpenAI API Key"),
    text(
        "Saved to the local Codex auth file",
        "写入 Codex 的本地认证文件",
    ),
    &["OPENAI_API_KEY"],
))];
pub(super) const CODEX_REASONING_OPTIONS: &[(&str, LocalizedText)] = &[
    ("minimal", text("Minimal", "最少")),
    ("low", text("Low", "低")),
    ("medium", text("Medium", "中")),
    ("high", text("High", "高")),
    ("xhigh", text("Extra high", "极高")),
    ("max", same("Max")),
    ("ultra", same("Ultra")),
];
pub(super) const CODEX_SUMMARY_OPTIONS: &[(&str, LocalizedText)] = &[
    ("auto", text("Auto", "自动")),
    ("concise", text("Concise", "简洁")),
    ("detailed", text("Detailed", "详细")),
    ("none", text("Hidden", "不显示")),
];
pub(super) const CODEX_VERBOSITY_OPTIONS: &[(&str, LocalizedText)] = &[
    ("low", text("Concise", "简洁")),
    ("medium", text("Balanced", "适中")),
    ("high", text("Detailed", "详细")),
];
pub(super) const CODEX_APPROVAL_OPTIONS: &[(&str, LocalizedText)] = &[
    (
        "untrusted",
        text("Trust safe commands only", "仅信任安全命令"),
    ),
    ("on-request", text("Ask when needed", "按需确认")),
    ("never", text("Never ask", "从不确认")),
    ("granular", text("Set per capability", "按能力分别确认")),
];
pub(super) const CODEX_SANDBOX_OPTIONS: &[(&str, LocalizedText)] = &[
    ("read-only", text("Read-only", "只读")),
    ("workspace-write", text("Workspace write", "工作区可写")),
    ("danger-full-access", text("Full access", "完全访问")),
];
pub(super) const CODEX_WEB_SEARCH_OPTIONS: &[(&str, LocalizedText)] = &[
    ("disabled", text("Off", "关闭")),
    ("cached", text("Cached", "缓存")),
    ("live", text("Live", "实时")),
];
pub(super) const CODEX_CONFIG_FIELDS: &[NativeConfigField] = &[
    authentication(text_field(
        "codex_openai_base_url",
        same("API URL"),
        text(
            "URL of the API or compatible gateway Codex uses",
            "Codex 使用的 API 或兼容网关地址",
        ),
        &["openai_base_url"],
    )),
    authentication(text_field(
        "codex_model_provider",
        text("Model provider", "模型提供商"),
        text(
            "Provider ID in model_providers",
            "model_providers 中的提供商标识",
        ),
        &["model_provider"],
    )),
    select_field(
        "codex_reasoning_effort",
        text("Reasoning effort", "推理强度"),
        text(
            "Reasoning effort for Codex models",
            "Codex 模型的 reasoning effort",
        ),
        &["model_reasoning_effort"],
        CODEX_REASONING_OPTIONS,
    ),
    select_field(
        "codex_reasoning_summary",
        text("Reasoning summary", "推理摘要"),
        text("How reasoning summaries are shown", "推理摘要的显示方式"),
        &["model_reasoning_summary"],
        CODEX_SUMMARY_OPTIONS,
    ),
    select_field(
        "codex_verbosity",
        text("Response verbosity", "回答详细度"),
        text(
            "Output verbosity for models that support it",
            "支持模型的输出详细度",
        ),
        &["model_verbosity"],
        CODEX_VERBOSITY_OPTIONS,
    ),
    with_default(
        select_field(
            "codex_service_tier",
            text("Service tier", "服务等级"),
            text(
                "OpenAI service_tier: auto, fast, or flex",
                "OpenAI service_tier：auto、fast 或 flex",
            ),
            &["service_tier"],
            &[
                ("auto", same("auto")),
                ("fast", same("fast")),
                ("flex", same("flex")),
            ],
        ),
        "auto",
    ),
    select_field(
        "codex_personality",
        text("Personality", "交流风格"),
        text(
            "Personality used in Codex sessions",
            "Codex 会话使用的 personality",
        ),
        &["personality"],
        &[
            ("friendly", text("Friendly", "友好")),
            ("pragmatic", text("Pragmatic", "务实")),
            ("none", text("None", "无")),
        ],
    ),
    with_default(
        select_field(
            "codex_approval_policy",
            text("Command approval", "命令确认"),
            text(
                "When to ask before running commands",
                "执行命令前的确认策略",
            ),
            &["approval_policy"],
            CODEX_APPROVAL_OPTIONS,
        ),
        "on-request",
    ),
    boolean_field(
        "codex_approval_sandbox",
        text("Sandbox approval", "沙箱命令确认"),
        text(
            "Let Codex ask to run commands outside the sandbox",
            "允许 Codex 针对沙箱外命令发起确认",
        ),
        &["approval_policy", "granular", "sandbox_approval"],
    ),
    boolean_field(
        "codex_approval_rules",
        text("Rule approval", "规则确认"),
        text(
            "Let Codex ask when a command matches a rule",
            "允许 Codex 针对规则匹配结果发起确认",
        ),
        &["approval_policy", "granular", "rules"],
    ),
    boolean_field(
        "codex_approval_skills",
        text("Skill approval", "Skill 确认"),
        text(
            "Let Codex ask before running a skill",
            "允许 Codex 在运行 Skill 前发起确认",
        ),
        &["approval_policy", "granular", "skill_approval"],
    ),
    boolean_field(
        "codex_approval_permissions",
        text("Permission requests", "权限请求确认"),
        text(
            "Let Codex request additional file or system permissions",
            "允许 Codex 请求额外文件或系统权限",
        ),
        &["approval_policy", "granular", "request_permissions"],
    ),
    boolean_field(
        "codex_approval_mcp",
        text("MCP elicitations", "MCP 交互确认"),
        text(
            "Let MCP servers ask for input through Codex",
            "允许 MCP server 通过 Codex 发起交互确认",
        ),
        &["approval_policy", "granular", "mcp_elicitations"],
    ),
    select_field(
        "codex_sandbox_mode",
        text("File access", "文件访问"),
        text("Local files Codex can access", "Codex 的本地文件访问范围"),
        &["sandbox_mode"],
        CODEX_SANDBOX_OPTIONS,
    ),
    with_default(
        select_field(
            "codex_web_search",
            text("Web search", "网页搜索"),
            text(
                "Data source for Codex web search",
                "Codex 网页搜索的数据来源",
            ),
            &["web_search"],
            CODEX_WEB_SEARCH_OPTIONS,
        ),
        "cached",
    ),
    boolean_field(
        "codex_responses_websockets",
        text("Disable WebSocket connections", "关闭 WebSocket 连接"),
        text(
            "Turns off WebSocket transport for the Responses API by writing supports_websockets on the active model_providers entry. Built-in Codex providers cannot be changed with this switch",
            "关闭 Responses API 的 WebSocket 传输，写入活跃 model_providers 提供商的 supports_websockets；Codex 内置提供商不支持由此开关改变",
        ),
        &["features", "responses_websockets_v2"],
    ),
    boolean_field(
        "codex_network_access",
        text("Sandbox network access", "沙箱网络访问"),
        text(
            "Allow network access in the workspace-write sandbox",
            "允许 workspace-write 沙箱访问网络",
        ),
        &["sandbox_workspace_write", "network_access"],
    ),
    boolean_field(
        "codex_exclude_tmpdir",
        text("Exclude TMPDIR", "排除 TMPDIR"),
        text(
            "Exclude the user's TMPDIR from the default writable directories",
            "从默认可写目录中排除用户 TMPDIR",
        ),
        &["sandbox_workspace_write", "exclude_tmpdir_env_var"],
    ),
    boolean_field(
        "codex_exclude_slash_tmp",
        text("Exclude /tmp", "排除 /tmp"),
        text(
            "Exclude /tmp from the default writable directories",
            "从默认可写目录中排除 /tmp",
        ),
        &["sandbox_workspace_write", "exclude_slash_tmp"],
    ),
];
pub(super) const CODEX_CONFIG: &[NativeConfigBinding] = &[
    NativeConfigBinding {
        binding_id: "auth",
        home_relative_path: ".codex/auth.json",
        directory_override_env: Some("CODEX_HOME"),
        override_relative_path: "auth.json",
        format: NativeConfigFormat::Json,
        fields: CODEX_AUTH_FIELDS,
    },
    NativeConfigBinding {
        binding_id: "config",
        home_relative_path: ".codex/config.toml",
        directory_override_env: Some("CODEX_HOME"),
        override_relative_path: "config.toml",
        format: NativeConfigFormat::Toml,
        fields: CODEX_CONFIG_FIELDS,
    },
];

pub(super) const MUSE_PERMISSION_PROFILE_OPTIONS: &[(&str, LocalizedText)] = &[
    (
        ":ask-me",
        text("Ask when needed (:ask-me)", "按需确认 (:ask-me)"),
    ),
    (
        ":unrestricted",
        text("Unrestricted (:unrestricted)", "无限制执行 (:unrestricted)"),
    ),
];
pub(super) const MUSE_SETTINGS_FIELDS: &[NativeConfigField] = &[
    text_field(
        "muse_model",
        text("Default model", "默认模型"),
        text(
            "Model ID Muse Code uses by default",
            "Muse Code 默认使用的模型 ID",
        ),
        &["model"],
    ),
    with_default(
        select_field(
            "muse_permission_profile",
            text("Default permission profile", "默认权限配置"),
            text(
                "Permission policy Muse Code starts with (permissions.default_profile)",
                "Muse Code 启动时的默认权限策略 (permissions.default_profile)",
            ),
            &["permissions", "default_profile"],
            MUSE_PERMISSION_PROFILE_OPTIONS,
        ),
        ":ask-me",
    ),
    boolean_field_default(
        "muse_show_reasoning",
        text("Show reasoning", "显示推理过程"),
        text(
            "Controls whether Muse Code shows reasoning summaries (show_reasoning)",
            "控制 Muse Code 是否展示推理摘要 (show_reasoning)",
        ),
        &["show_reasoning"],
        "true",
    ),
    number_field(
        "muse_session_retention_days",
        text("Session retention (days)", "会话保留天数"),
        text(
            "Days to keep local session history (session_retention_days)",
            "本地会话历史的保留天数 (session_retention_days)",
        ),
        &["session_retention_days"],
    ),
    authentication(text_field(
        "muse_base_url",
        same("API URL"),
        text(
            "Custom Meta Muse API endpoint (endpoint_transport.base_url)",
            "自定义 Meta Muse API 端点 (endpoint_transport.base_url)",
        ),
        &["endpoint_transport", "base_url"],
    )),
];
pub(super) const MUSE_CONFIG: &[NativeConfigBinding] = &[NativeConfigBinding {
    binding_id: "settings",
    home_relative_path: ".config/muse/settings.json",
    directory_override_env: Some("XDG_CONFIG_HOME"),
    override_relative_path: "muse/settings.json",
    format: NativeConfigFormat::Json,
    fields: MUSE_SETTINGS_FIELDS,
}];

pub(super) const OPENCODE_AUTH_FIELDS: &[NativeConfigField] = &[
    authentication(tagged_secret_field(
        "opencode_anthropic_api_key",
        same("Anthropic API Key"),
        text(
            "Anthropic provider credential for OpenCode",
            "OpenCode 的 Anthropic provider 凭据",
        ),
        &["anthropic", "key"],
        ("type", "api"),
    )),
    authentication(tagged_secret_field(
        "opencode_openai_api_key",
        same("OpenAI API Key"),
        text(
            "OpenAI provider credential for OpenCode",
            "OpenCode 的 OpenAI provider 凭据",
        ),
        &["openai", "key"],
        ("type", "api"),
    )),
    authentication(tagged_secret_field(
        "opencode_google_api_key",
        same("Google API Key"),
        text(
            "Google provider credential for OpenCode",
            "OpenCode 的 Google provider 凭据",
        ),
        &["google", "key"],
        ("type", "api"),
    )),
];
pub(super) const OPENCODE_SHARE_OPTIONS: &[(&str, LocalizedText)] = &[
    ("manual", text("Manual", "手动")),
    ("auto", text("Auto", "自动")),
    ("disabled", text("Off", "关闭")),
];
pub(super) const OPENCODE_SETTINGS_FIELDS: &[NativeConfigField] = &[
    select_field(
        "opencode_share",
        text("Session sharing", "会话分享"),
        text("When session links are created", "会话链接的创建策略"),
        &["share"],
        OPENCODE_SHARE_OPTIONS,
    ),
    boolean_field_default(
        "opencode_autoupdate",
        text("Automatic updates", "自动更新"),
        text(
            "Update OpenCode automatically at startup",
            "启动时自动更新 OpenCode",
        ),
        &["autoupdate"],
        "true",
    ),
    text_field(
        "opencode_username",
        text("Display name", "显示名称"),
        text("User name shown in conversations", "对话中显示的用户名称"),
        &["username"],
    ),
];
pub(super) const OPENCODE_CONFIG: &[NativeConfigBinding] = &[
    NativeConfigBinding {
        binding_id: "auth",
        home_relative_path: ".local/share/opencode/auth.json",
        directory_override_env: Some("XDG_DATA_HOME"),
        override_relative_path: "opencode/auth.json",
        format: NativeConfigFormat::Json,
        fields: OPENCODE_AUTH_FIELDS,
    },
    NativeConfigBinding {
        binding_id: "config",
        home_relative_path: ".config/opencode/opencode.json",
        directory_override_env: Some("XDG_CONFIG_HOME"),
        override_relative_path: "opencode/opencode.json",
        format: NativeConfigFormat::Json,
        fields: OPENCODE_SETTINGS_FIELDS,
    },
];

pub(super) const MIMO_AUTH_FIELDS: &[NativeConfigField] = &[authentication(tagged_secret_field(
    "mimo_api_key",
    same("MiMo API Key"),
    same("Xiaomi MiMo first-party API key in auth.json"),
    &["mimo", "key"],
    ("type", "api"),
))];
pub(super) const MIMO_SETTINGS_FIELDS: &[NativeConfigField] = &[
    text_field(
        "mimo_model",
        text("Default model", "默认模型"),
        text(
            "provider/model, for example mimo/mimo-auto",
            "provider/model，例如 mimo/mimo-auto",
        ),
        &["model"],
    ),
    text_field(
        "mimo_default_agent",
        text("Default agent", "默认 Agent"),
        text(
            "Primary agent used when none is specified (build / plan / compose)",
            "未指定时使用的主 Agent（build / plan / compose）",
        ),
        &["default_agent"],
    ),
    text_field(
        "mimo_username",
        text("Display name", "显示名称"),
        text("User name shown in conversations", "对话中显示的用户名称"),
        &["username"],
    ),
];
pub(super) const MIMO_CONFIG: &[NativeConfigBinding] = &[
    NativeConfigBinding {
        binding_id: "mimo_auth",
        home_relative_path: ".local/share/mimocode/auth.json",
        directory_override_env: Some("MIMOCODE_HOME"),
        override_relative_path: "data/auth.json",
        format: NativeConfigFormat::Json,
        fields: MIMO_AUTH_FIELDS,
    },
    NativeConfigBinding {
        binding_id: "mimo_config",
        home_relative_path: ".config/mimocode/mimocode.json",
        directory_override_env: Some("MIMOCODE_HOME"),
        override_relative_path: "config/mimocode.json",
        format: NativeConfigFormat::Json,
        fields: MIMO_SETTINGS_FIELDS,
    },
];
pub(super) const MIMO_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in to MiMo", "登录 MiMo"),
        text(
            "Start the official Xiaomi MiMo account sign-in",
            "启动 Xiaomi MiMo 官方账号登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("mimo", &["auth", "login"])],
    ),
    terminal_action(
        "logout",
        text("Sign out", "退出登录"),
        text(
            "Sign out of the local Xiaomi MiMo account",
            "注销 Xiaomi MiMo 本地账号",
        ),
        ProfileManagementActionKind::Logout,
        &[program("mimo", &["auth", "logout"])],
    ),
    url_action(
        "subscription",
        text("Manage subscription", "管理订阅"),
        text("Open the Xiaomi MiMo platform", "打开 Xiaomi MiMo 平台"),
        "https://mimo.xiaomi.com/coder",
    ),
];

pub(super) const PI_AUTH_FIELDS: &[NativeConfigField] = &[
    authentication(tagged_secret_field(
        "pi_anthropic_api_key",
        same("Anthropic API Key"),
        text(
            "Anthropic provider credential for Pi",
            "Pi 的 Anthropic provider 凭据",
        ),
        &["anthropic", "key"],
        ("type", "api_key"),
    )),
    authentication(tagged_secret_field(
        "pi_openai_api_key",
        same("OpenAI API Key"),
        text(
            "OpenAI provider credential for Pi",
            "Pi 的 OpenAI provider 凭据",
        ),
        &["openai", "key"],
        ("type", "api_key"),
    )),
    authentication(tagged_secret_field(
        "pi_google_api_key",
        same("Google API Key"),
        text(
            "Google provider credential for Pi",
            "Pi 的 Google provider 凭据",
        ),
        &["google", "key"],
        ("type", "api_key"),
    )),
    authentication(tagged_secret_field(
        "pi_opencode_api_key",
        same("OpenCode API Key"),
        text(
            "OpenCode provider credential for Pi",
            "Pi 的 OpenCode provider 凭据",
        ),
        &["opencode", "key"],
        ("type", "api_key"),
    )),
];
pub(super) const PI_THINKING_OPTIONS: &[(&str, LocalizedText)] = &[
    ("off", text("Off", "关闭")),
    ("minimal", text("Minimal", "最少")),
    ("low", text("Low", "低")),
    ("medium", text("Medium", "中")),
    ("high", text("High", "高")),
    ("xhigh", text("Extra high", "极高")),
];
pub(super) const PI_THEME_OPTIONS: &[(&str, LocalizedText)] = &[
    ("dark", text("Dark", "深色")),
    ("light", text("Light", "浅色")),
];
pub(super) const PI_SETTINGS_FIELDS: &[NativeConfigField] = &[
    text_field(
        "pi_default_provider",
        text("Default provider", "默认提供商"),
        text("Provider Pi starts with", "Pi 启动时使用的 provider"),
        &["defaultProvider"],
    ),
    text_field(
        "pi_default_model",
        text("Default model", "默认模型"),
        text("Model ID Pi starts with", "Pi 启动时使用的模型 ID"),
        &["defaultModel"],
    ),
    select_field(
        "pi_thinking_level",
        text("Default reasoning effort", "默认推理强度"),
        text("Pi defaultThinkingLevel", "Pi 的 defaultThinkingLevel"),
        &["defaultThinkingLevel"],
        PI_THINKING_OPTIONS,
    ),
    select_field(
        "pi_theme",
        text("Terminal theme", "终端主题"),
        text("Built-in Pi terminal theme", "Pi 内置终端主题"),
        &["theme"],
        PI_THEME_OPTIONS,
    ),
    boolean_field(
        "pi_hide_thinking",
        text("Hide reasoning", "隐藏推理内容"),
        text(
            "Hide thinking blocks in the output",
            "在输出中隐藏 thinking block",
        ),
        &["hideThinkingBlock"],
    ),
    boolean_field(
        "pi_quiet_startup",
        text("Quiet startup", "精简启动界面"),
        text("Hide Pi startup messages", "隐藏 Pi 的启动信息"),
        &["quietStartup"],
    ),
    boolean_field(
        "pi_compaction_enabled",
        text("Compact context automatically", "自动压缩上下文"),
        text("Enable automatic compaction", "启用自动 compaction"),
        &["compaction", "enabled"],
    ),
    number_field(
        "pi_compaction_reserve_tokens",
        text("Compaction reserve tokens", "压缩预留 Token"),
        text(
            "Tokens reserved for the model's reply",
            "为模型回复预留的 Token 数",
        ),
        &["compaction", "reserveTokens"],
    ),
];
pub(super) const PI_CONFIG: &[NativeConfigBinding] = &[
    NativeConfigBinding {
        binding_id: "auth",
        home_relative_path: ".pi/agent/auth.json",
        directory_override_env: Some("PI_CODING_AGENT_DIR"),
        override_relative_path: "auth.json",
        format: NativeConfigFormat::Json,
        fields: PI_AUTH_FIELDS,
    },
    NativeConfigBinding {
        binding_id: "settings",
        home_relative_path: ".pi/agent/settings.json",
        directory_override_env: Some("PI_CODING_AGENT_DIR"),
        override_relative_path: "settings.json",
        format: NativeConfigFormat::Json,
        fields: PI_SETTINGS_FIELDS,
    },
    NativeConfigBinding {
        binding_id: "models",
        home_relative_path: ".pi/agent/models.json",
        directory_override_env: Some("PI_CODING_AGENT_DIR"),
        override_relative_path: "models.json",
        format: NativeConfigFormat::Json,
        fields: &[json_field(
            "pi_custom_providers",
            text("Custom providers", "自定义 Provider"),
            text(
                "The providers object in Pi's models.json",
                "Pi models.json 的 providers 对象",
            ),
            &["providers"],
        )],
    },
];

pub(super) const ANTIGRAVITY_AUTH_OPTIONS: &[(&str, LocalizedText)] = &[
    ("oauth-personal", text("Google account", "Google 账号")),
    ("oauth-business", same("Gemini Enterprise")),
    ("gemini-api-key", same("Gemini API Key")),
    ("agent-platform", same("Agent Platform")),
];
pub(super) const ANTIGRAVITY_TOOL_PERMISSION_OPTIONS: &[(&str, LocalizedText)] = &[
    ("request-review", text("Request review", "请求确认")),
    (
        "proceed-in-sandbox",
        text("Proceed in sandbox", "沙箱内自动执行"),
    ),
    ("strict", text("Strict review", "严格确认")),
    ("always-proceed", text("Always proceed", "始终执行")),
];
pub(super) const ANTIGRAVITY_AGENT_MODE_OPTIONS: &[(&str, LocalizedText)] = &[
    ("plan", text("Plan", "计划")),
    (
        "accept-edits",
        text("Accept edits automatically", "自动接受编辑"),
    ),
];
pub(super) const ANTIGRAVITY_FIELDS: &[NativeConfigField] = &[
    authentication(select_field(
        "antigravity_auth",
        text("Authentication method", "认证方式"),
        text(
            "Authentication source Antigravity uses",
            "Antigravity 使用的认证来源",
        ),
        &["auth", "type"],
        ANTIGRAVITY_AUTH_OPTIONS,
    )),
    authentication(text_field(
        "antigravity_cloud_project",
        same("Google Cloud Project"),
        text(
            "Gemini Enterprise / Agent Platform project",
            "Gemini Enterprise / Agent Platform 项目",
        ),
        &["gcp", "project"],
    )),
    authentication(text_field(
        "antigravity_cloud_location",
        same("Google Cloud Location"),
        text(
            "For example, global or us-central1",
            "例如 global 或 us-central1",
        ),
        &["gcp", "location"],
    )),
];
pub(super) const ANTIGRAVITY_ENV_FIELDS: &[NativeConfigField] = &[
    authentication(secret_field(
        "antigravity_api_key",
        same("Gemini API Key"),
        text(
            "Key used in gemini-api-key mode",
            "gemini-api-key 模式使用的密钥",
        ),
        &["GEMINI_API_KEY"],
    )),
    authentication(secret_field(
        "antigravity_google_api_key",
        same("Agent Platform API Key"),
        text(
            "Key used in agent-platform mode",
            "agent-platform 模式使用的密钥",
        ),
        &["GOOGLE_API_KEY"],
    )),
];
pub(super) const ANTIGRAVITY_CLI_FIELDS: &[NativeConfigField] = &[
    with_default(
        select_field(
            "antigravity_tool_permission",
            text("Tool permissions", "工具权限"),
            text(
                "When to ask before using terminal, write, and web tools",
                "终端、写入与网页工具的确认策略",
            ),
            &["toolPermission"],
            ANTIGRAVITY_TOOL_PERMISSION_OPTIONS,
        ),
        "request-review",
    ),
    select_field(
        "antigravity_agent_mode",
        text("Execution mode", "执行模式"),
        text("Execution mode used at startup", "启动后的默认执行模式"),
        &["agentMode"],
        ANTIGRAVITY_AGENT_MODE_OPTIONS,
    ),
    boolean_field_default(
        "antigravity_terminal_sandbox",
        text("Terminal sandbox", "终端沙箱"),
        text(
            "Restrict terminal commands run by the agent to an OS-level container",
            "将 Agent 发起的终端命令限制在操作系统容器内",
        ),
        &["enableTerminalSandbox"],
        "false",
    ),
    boolean_field(
        "antigravity_telemetry",
        text("Telemetry", "遥测"),
        text(
            "Send anonymous usage and crash reports to Google",
            "向 Google 发送匿名用量与崩溃报告",
        ),
        &["enableTelemetry"],
    ),
    json_field(
        "antigravity_permissions",
        text("Permission rules", "权限规则"),
        text(
            "Fine-grained allow / deny / ask permission lists",
            "allow / deny / ask 细粒度权限列表",
        ),
        &["permissions"],
    ),
];
pub(super) const ANTIGRAVITY_CONFIG: &[NativeConfigBinding] = &[
    NativeConfigBinding {
        binding_id: "settings",
        home_relative_path: ".gemini/antigravity-acp/settings.json",
        directory_override_env: Some("GEMINI_HOME"),
        override_relative_path: "antigravity-acp/settings.json",
        format: NativeConfigFormat::Json,
        fields: ANTIGRAVITY_FIELDS,
    },
    NativeConfigBinding {
        binding_id: "cli",
        home_relative_path: ".gemini/antigravity-cli/settings.json",
        directory_override_env: Some("GEMINI_HOME"),
        override_relative_path: "antigravity-cli/settings.json",
        format: NativeConfigFormat::Json,
        fields: ANTIGRAVITY_CLI_FIELDS,
    },
    NativeConfigBinding {
        binding_id: "env",
        home_relative_path: ".gemini/antigravity-acp/.env",
        directory_override_env: Some("GEMINI_HOME"),
        override_relative_path: "antigravity-acp/.env",
        format: NativeConfigFormat::Dotenv,
        fields: ANTIGRAVITY_ENV_FIELDS,
    },
];
