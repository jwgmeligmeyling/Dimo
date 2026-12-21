use super::*;

pub(super) const OPENCLAW_FIELDS: &[NativeConfigField] = &[
    text_field(
        "openclaw_gateway_url",
        same("Gateway URL"),
        text("Remote OpenClaw Gateway URL", "OpenClaw 远程 Gateway 地址"),
        &["gateway", "remote", "url"],
    ),
    secret_field(
        "openclaw_gateway_token",
        same("Gateway Token"),
        text("Gateway authentication token", "Gateway 认证 Token"),
        &["gateway", "auth", "token"],
    ),
    text_field(
        "openclaw_session",
        same("Session Key"),
        text("OpenClaw session key to reuse", "复用的 OpenClaw 会话键"),
        &["acp", "sessionKey"],
    ),
];
pub(super) const OPENCLAW_CONFIG: &[NativeConfigBinding] = &[NativeConfigBinding {
    binding_id: "config",
    home_relative_path: ".openclaw/openclaw.json",
    directory_override_env: Some("OPENCLAW_HOME"),
    override_relative_path: "openclaw.json",
    format: NativeConfigFormat::Json,
    fields: OPENCLAW_FIELDS,
}];

pub(super) const CLINE_PROVIDER_OPTIONS: &[(&str, LocalizedText)] = &[
    ("anthropic", same("Anthropic")),
    ("openai", same("OpenAI")),
    ("openai-native", same("OpenAI Native")),
    ("openrouter", same("OpenRouter")),
    ("gemini", same("Gemini")),
    ("deepseek", same("DeepSeek")),
    ("bedrock", same("AWS Bedrock")),
    ("vertex", same("GCP Vertex")),
    ("ollama", same("Ollama")),
    ("lmstudio", same("LM Studio")),
];
pub(super) const CLINE_STATE_FIELDS: &[NativeConfigField] = &[
    authentication(select_field(
        "cline_provider",
        same("Provider"),
        same("Cline API Provider"),
        &["apiProvider"],
        CLINE_PROVIDER_OPTIONS,
    )),
    authentication(text_field(
        "cline_model",
        text("Model", "模型"),
        text("Cline model ID", "Cline 模型 ID"),
        &["apiModelId"],
    )),
    authentication(text_field(
        "cline_base_url",
        same("API URL"),
        text("OpenAI-compatible endpoint", "OpenAI 兼容端点"),
        &["openAiBaseUrl"],
    )),
];
pub(super) const CLINE_SECRET_FIELDS: &[NativeConfigField] = &[
    authentication(secret_field(
        "cline_anthropic_key",
        same("Anthropic API Key"),
        text("Anthropic credential for Cline", "Cline Anthropic 凭据"),
        &["apiKey"],
    )),
    authentication(secret_field(
        "cline_openai_key",
        same("OpenAI API Key"),
        text("OpenAI credential for Cline", "Cline OpenAI 凭据"),
        &["openAiApiKey"],
    )),
    authentication(secret_field(
        "cline_openrouter_key",
        same("OpenRouter API Key"),
        text("OpenRouter credential for Cline", "Cline OpenRouter 凭据"),
        &["openRouterApiKey"],
    )),
    authentication(secret_field(
        "cline_gemini_key",
        same("Gemini API Key"),
        text("Gemini credential for Cline", "Cline Gemini 凭据"),
        &["geminiApiKey"],
    )),
];
pub(super) const CLINE_CONFIG: &[NativeConfigBinding] = &[
    NativeConfigBinding {
        binding_id: "state",
        home_relative_path: ".cline/data/globalState.json",
        directory_override_env: Some("CLINE_DIR"),
        override_relative_path: "globalState.json",
        format: NativeConfigFormat::Json,
        fields: CLINE_STATE_FIELDS,
    },
    NativeConfigBinding {
        binding_id: "secrets",
        home_relative_path: ".cline/data/secrets.json",
        directory_override_env: Some("CLINE_DIR"),
        override_relative_path: "secrets.json",
        format: NativeConfigFormat::Json,
        fields: CLINE_SECRET_FIELDS,
    },
];

pub(super) const HERMES_PROVIDER_OPTIONS: &[(&str, LocalizedText)] = &[
    ("openrouter", same("OpenRouter")),
    ("openai-api", same("OpenAI / Compatible")),
    (
        "custom",
        text(
            "Custom OpenAI-compatible endpoint",
            "自定义 OpenAI 兼容端点",
        ),
    ),
    ("anthropic", same("Anthropic")),
    ("gemini", same("Google AI Studio")),
    ("deepseek", same("DeepSeek")),
    ("xai", same("xAI Grok")),
    ("zai", same("Z.AI / GLM")),
    ("minimax", same("MiniMax")),
    ("minimax-cn", text("MiniMax (China)", "MiniMax（中国）")),
    ("kimi-coding", same("Kimi / Moonshot")),
    (
        "kimi-coding-cn",
        text("Kimi / Moonshot (China)", "Kimi / Moonshot（中国）"),
    ),
    ("nvidia", same("NVIDIA NIM")),
    ("alibaba", same("Qwen / DashScope")),
    ("alibaba-coding-plan", same("Alibaba Coding Plan")),
    ("copilot", same("GitHub Copilot")),
    ("lmstudio", same("LM Studio")),
    ("azure-foundry", same("Azure Foundry")),
    ("stepfun", same("StepFun")),
    ("arcee", same("Arcee AI")),
    ("gmi", same("GMI Cloud")),
    ("huggingface", same("Hugging Face")),
    ("kilocode", same("Kilo Code")),
    ("opencode-zen", same("OpenCode Zen")),
    ("opencode-go", same("OpenCode Go")),
    ("xiaomi", same("Xiaomi MiMo")),
    ("tencent-tokenhub", same("Tencent TokenHub")),
    ("ollama-cloud", same("Ollama Cloud")),
    ("novita", same("Novita AI")),
    ("nous", text("Nous Portal (OAuth)", "Nous Portal（OAuth）")),
    (
        "openai-codex",
        text("OpenAI Codex (OAuth)", "OpenAI Codex（OAuth）"),
    ),
    ("minimax-oauth", text("MiniMax (OAuth)", "MiniMax（OAuth）")),
    ("xai-oauth", text("xAI Grok (OAuth)", "xAI Grok（OAuth）")),
    ("qwen-oauth", text("Qwen (OAuth)", "Qwen（OAuth）")),
    (
        "google-gemini-cli",
        text("Gemini CLI (OAuth)", "Gemini CLI（OAuth）"),
    ),
    (
        "copilot-acp",
        text("GitHub Copilot ACP (OAuth)", "GitHub Copilot ACP（OAuth）"),
    ),
    ("bedrock", same("AWS Bedrock")),
];
pub(super) const HERMES_YAML_FIELDS: &[NativeConfigField] = &[
    authentication(select_field(
        "hermes_provider",
        same("Provider"),
        text("Hermes model provider", "Hermes 模型 Provider"),
        &["model", "provider"],
        HERMES_PROVIDER_OPTIONS,
    )),
    authentication(text_field(
        "hermes_model",
        text("Model", "模型"),
        text("Default Hermes model", "Hermes 默认模型"),
        &["model", "default"],
    )),
    authentication(text_field(
        "hermes_base_url",
        same("API URL"),
        text("Custom provider endpoint", "Provider 自定义端点"),
        &["model", "base_url"],
    )),
    authentication(secret_field(
        "hermes_inline_key",
        text("Custom API key", "自定义 API Key"),
        text(
            "Inline credential for the custom provider",
            "custom Provider 的内联凭据",
        ),
        &["model", "api_key"],
    )),
];
pub(super) const HERMES_ENV_FIELDS: &[NativeConfigField] = &[
    secret_field(
        "hermes_anthropic_key",
        same("Anthropic API Key"),
        same("ANTHROPIC_API_KEY"),
        &["ANTHROPIC_API_KEY"],
    ),
    secret_field(
        "hermes_openai_key",
        same("OpenAI API Key"),
        same("OPENAI_API_KEY"),
        &["OPENAI_API_KEY"],
    ),
    text_field(
        "hermes_openai_base_url",
        same("OpenAI API URL"),
        same("OPENAI_BASE_URL"),
        &["OPENAI_BASE_URL"],
    ),
    secret_field(
        "hermes_openrouter_key",
        same("OpenRouter API Key"),
        same("OPENROUTER_API_KEY"),
        &["OPENROUTER_API_KEY"],
    ),
    secret_field(
        "hermes_kimi_key",
        same("Kimi API Key"),
        same("KIMI_API_KEY"),
        &["KIMI_API_KEY"],
    ),
    secret_field(
        "hermes_gemini_key",
        same("Google AI Studio API Key"),
        same("GOOGLE_API_KEY"),
        &["GOOGLE_API_KEY"],
    ),
    secret_field(
        "hermes_deepseek_key",
        same("DeepSeek API Key"),
        same("DEEPSEEK_API_KEY"),
        &["DEEPSEEK_API_KEY"],
    ),
    secret_field(
        "hermes_xai_key",
        same("xAI API Key"),
        same("XAI_API_KEY"),
        &["XAI_API_KEY"],
    ),
    secret_field(
        "hermes_zai_key",
        same("Z.AI API Key"),
        same("GLM_API_KEY"),
        &["GLM_API_KEY"],
    ),
    secret_field(
        "hermes_minimax_key",
        same("MiniMax API Key"),
        same("MINIMAX_API_KEY"),
        &["MINIMAX_API_KEY"],
    ),
    secret_field(
        "hermes_minimax_cn_key",
        text("MiniMax China API Key", "MiniMax 中国 API Key"),
        same("MINIMAX_CN_API_KEY"),
        &["MINIMAX_CN_API_KEY"],
    ),
    secret_field(
        "hermes_kimi_cn_key",
        text("Kimi China API Key", "Kimi 中国 API Key"),
        same("KIMI_CN_API_KEY"),
        &["KIMI_CN_API_KEY"],
    ),
    secret_field(
        "hermes_nvidia_key",
        same("NVIDIA API Key"),
        same("NVIDIA_API_KEY"),
        &["NVIDIA_API_KEY"],
    ),
    secret_field(
        "hermes_alibaba_key",
        same("DashScope API Key"),
        same("DASHSCOPE_API_KEY"),
        &["DASHSCOPE_API_KEY"],
    ),
    secret_field(
        "hermes_alibaba_coding_plan_key",
        same("Alibaba Coding Plan API Key"),
        same("ALIBABA_CODING_PLAN_API_KEY"),
        &["ALIBABA_CODING_PLAN_API_KEY"],
    ),
    secret_field(
        "hermes_copilot_key",
        same("GitHub Copilot Token"),
        same("COPILOT_GITHUB_TOKEN"),
        &["COPILOT_GITHUB_TOKEN"],
    ),
    secret_field(
        "hermes_lmstudio_key",
        same("LM Studio API Key"),
        same("LM_API_KEY"),
        &["LM_API_KEY"],
    ),
    text_field(
        "hermes_lmstudio_base_url",
        same("LM Studio API URL"),
        same("LM_BASE_URL"),
        &["LM_BASE_URL"],
    ),
    secret_field(
        "hermes_azure_foundry_key",
        same("Azure Foundry API Key"),
        same("AZURE_FOUNDRY_API_KEY"),
        &["AZURE_FOUNDRY_API_KEY"],
    ),
    text_field(
        "hermes_azure_foundry_base_url",
        same("Azure Foundry API URL"),
        same("AZURE_FOUNDRY_BASE_URL"),
        &["AZURE_FOUNDRY_BASE_URL"],
    ),
    secret_field(
        "hermes_stepfun_key",
        same("StepFun API Key"),
        same("STEPFUN_API_KEY"),
        &["STEPFUN_API_KEY"],
    ),
    secret_field(
        "hermes_arcee_key",
        same("Arcee AI API Key"),
        same("ARCEEAI_API_KEY"),
        &["ARCEEAI_API_KEY"],
    ),
    secret_field(
        "hermes_gmi_key",
        same("GMI API Key"),
        same("GMI_API_KEY"),
        &["GMI_API_KEY"],
    ),
    secret_field(
        "hermes_huggingface_key",
        same("Hugging Face Token"),
        same("HF_TOKEN"),
        &["HF_TOKEN"],
    ),
    secret_field(
        "hermes_kilocode_key",
        same("Kilo Code API Key"),
        same("KILOCODE_API_KEY"),
        &["KILOCODE_API_KEY"],
    ),
    secret_field(
        "hermes_opencode_zen_key",
        same("OpenCode Zen API Key"),
        same("OPENCODE_ZEN_API_KEY"),
        &["OPENCODE_ZEN_API_KEY"],
    ),
    secret_field(
        "hermes_opencode_go_key",
        same("OpenCode Go API Key"),
        same("OPENCODE_GO_API_KEY"),
        &["OPENCODE_GO_API_KEY"],
    ),
    secret_field(
        "hermes_xiaomi_key",
        same("Xiaomi MiMo API Key"),
        same("XIAOMI_API_KEY"),
        &["XIAOMI_API_KEY"],
    ),
    secret_field(
        "hermes_tencent_tokenhub_key",
        same("Tencent TokenHub API Key"),
        same("TOKENHUB_API_KEY"),
        &["TOKENHUB_API_KEY"],
    ),
    secret_field(
        "hermes_ollama_cloud_key",
        same("Ollama Cloud API Key"),
        same("OLLAMA_API_KEY"),
        &["OLLAMA_API_KEY"],
    ),
    secret_field(
        "hermes_novita_key",
        same("Novita API Key"),
        same("NOVITA_API_KEY"),
        &["NOVITA_API_KEY"],
    ),
];
pub(super) const HERMES_CONFIG: &[NativeConfigBinding] = &[
    NativeConfigBinding {
        binding_id: "config",
        home_relative_path: ".hermes/config.yaml",
        directory_override_env: Some("HERMES_HOME"),
        override_relative_path: "config.yaml",
        format: NativeConfigFormat::Yaml,
        fields: HERMES_YAML_FIELDS,
    },
    NativeConfigBinding {
        binding_id: "env",
        home_relative_path: ".hermes/.env",
        directory_override_env: Some("HERMES_HOME"),
        override_relative_path: ".env",
        format: NativeConfigFormat::Dotenv,
        fields: HERMES_ENV_FIELDS,
    },
];

pub(super) const CODEBUDDY_FIELDS: &[NativeConfigField] = &[
    secret_field(
        "codebuddy_api_key",
        same("API Key"),
        same("CodeBuddy API Key"),
        &["CODEBUDDY_API_KEY"],
    ),
    select_field(
        "codebuddy_environment",
        text("Environment", "环境"),
        text(
            "Public network, internal network, or self-hosted",
            "公网、内网或私有部署",
        ),
        &["CODEBUDDY_INTERNET_ENVIRONMENT"],
        &[
            (
                "overseas",
                text("Public network (outside China)", "海外公网"),
            ),
            ("internal", text("China internal network", "中国内网")),
            ("ioa", same("iOA")),
            ("self_hosted", text("Self-hosted", "私有部署")),
        ],
    ),
    text_field(
        "codebuddy_base_url",
        text("Self-hosted URL", "私有部署 URL"),
        text(
            "URL of the self-hosted CodeBuddy service",
            "CodeBuddy 自托管服务地址",
        ),
        &["CODEBUDDY_BASE_URL"],
    ),
];
pub(super) const CODEBUDDY_CONFIG: &[NativeConfigBinding] = &[NativeConfigBinding {
    binding_id: "env",
    home_relative_path: ".codebuddy/.env",
    directory_override_env: Some("CODEBUDDY_CONFIG_DIR"),
    override_relative_path: ".env",
    format: NativeConfigFormat::Dotenv,
    fields: CODEBUDDY_FIELDS,
}];

pub(super) const KIMI_INTERFACE_OPTIONS: &[(&str, LocalizedText)] = &[
    ("kimi", same("Kimi")),
    ("openai", same("OpenAI Chat Completions")),
    ("openai_responses", same("OpenAI Responses")),
    ("anthropic", same("Anthropic")),
    ("google-genai", same("Google GenAI")),
];
pub(super) const KIMI_FIELDS: &[NativeConfigField] = &[
    authentication(select_field(
        "kimi_interface",
        text("API type", "接口类型"),
        text("API protocol the provider uses", "Provider 使用的 API 协议"),
        &["providers", "dimo", "type"],
        KIMI_INTERFACE_OPTIONS,
    )),
    authentication(text_field(
        "kimi_base_url",
        same("API URL"),
        text("Provider base URL", "Provider 基础地址"),
        &["providers", "dimo", "base_url"],
    )),
    authentication(secret_field(
        "kimi_api_key",
        text("Inline API key", "内联 API Key"),
        text(
            "API key saved directly on the provider",
            "直接写入 Provider 的 API Key",
        ),
        &["providers", "dimo", "api_key"],
    )),
    authentication(json_field(
        "kimi_provider_env",
        text("Provider environment variables", "Provider 环境变量"),
        text(
            "Object of extra environment variables to inject for the provider",
            "Provider 需要注入的额外环境变量对象",
        ),
        &["providers", "dimo", "env"],
    )),
    authentication(tagged_text_field(
        "kimi_model",
        text("Model ID", "模型 ID"),
        text("Default Kimi Code model", "Kimi Code 默认模型"),
        &["models", "dimo", "model"],
        ("provider", "dimo"),
    )),
    number_field(
        "kimi_context",
        text("Context length", "上下文长度"),
        text(
            "Maximum context tokens for the model",
            "模型最大上下文 Token",
        ),
        &["models", "dimo", "max_context_size"],
    ),
    json_field(
        "kimi_capabilities",
        text("Model capabilities", "模型能力"),
        text(
            "Kimi capabilities array, for example [\"tool_use\", \"thinking\"]",
            "Kimi capabilities 数组，例如 [\"tool_use\", \"thinking\"]",
        ),
        &["models", "dimo", "capabilities"],
    ),
    json_field(
        "kimi_support_efforts",
        text("Available reasoning efforts", "可选推理强度"),
        text(
            "The support_efforts array Kimi ACP exposes to sessions",
            "Kimi ACP 暴露给会话的 support_efforts 数组",
        ),
        &["models", "dimo", "support_efforts"],
    ),
    text_field(
        "kimi_default_effort",
        text("Default reasoning effort", "默认推理强度"),
        text(
            "Must be one of the support_efforts values",
            "必须是 support_efforts 中的一个值",
        ),
        &["models", "dimo", "default_effort"],
    ),
];
pub(super) const KIMI_CONFIG: &[NativeConfigBinding] = &[NativeConfigBinding {
    binding_id: "config",
    home_relative_path: ".kimi-code/config.toml",
    directory_override_env: Some("KIMI_CODE_HOME"),
    override_relative_path: "config.toml",
    format: NativeConfigFormat::Toml,
    fields: KIMI_FIELDS,
}];

pub(super) const GROK_PERMISSION_OPTIONS: &[(&str, LocalizedText)] = &[
    ("ask", text("Ask", "询问")),
    ("auto", text("Run automatically", "自动执行")),
    (
        "always-approve",
        text("Bypass permission prompts", "跳过权限确认"),
    ),
];
pub(super) const GROK_FIELDS: &[NativeConfigField] = &[
    select_field(
        "grok_permission",
        text("Permission mode", "权限模式"),
        text("Grok tool permission policy", "Grok 工具权限策略"),
        &["ui", "permission_mode"],
        GROK_PERMISSION_OPTIONS,
    ),
    select_field(
        "grok_effort",
        text("Reasoning effort", "推理强度"),
        text("Default reasoning effort", "默认 reasoning effort"),
        &["models", "default_reasoning_effort"],
        EFFORT_OPTIONS,
    ),
    authentication(text_field(
        "grok_custom_model_id",
        text("Custom model ID", "自定义模型 ID"),
        text(
            "ID of the custom model managed by Dimo",
            "Dimo 管理的自定义模型标识",
        ),
        &["model", "dimo", "model"],
    )),
    authentication(text_field(
        "grok_base_url",
        same("API URL"),
        text("Custom model endpoint", "自定义模型端点"),
        &["model", "dimo", "base_url"],
    )),
    authentication(secret_field(
        "grok_api_key",
        same("xAI API Key"),
        text("Custom model credential", "自定义模型凭据"),
        &["model", "dimo", "api_key"],
    )),
    authentication(select_field(
        "grok_api_backend",
        text("API protocol", "API 协议"),
        text(
            "Request protocol the custom model uses",
            "自定义模型使用的请求协议",
        ),
        &["model", "dimo", "api_backend"],
        &[
            ("responses", same("OpenAI Responses")),
            ("chat_completions", same("OpenAI Chat Completions")),
            ("messages", same("Anthropic Messages")),
        ],
    )),
    authentication(number_field(
        "grok_context_window",
        text("Context length", "上下文长度"),
        text(
            "context_window of the custom model",
            "自定义模型的 context_window",
        ),
        &["model", "dimo", "context_window"],
    )),
    with_default(
        number_field(
            "grok_auto_compact_threshold",
            text("Automatic compaction threshold (%)", "自动压缩阈值（%）"),
            text(
                "session.auto_compact_threshold_percent (0–100)",
                "session.auto_compact_threshold_percent（0–100）",
            ),
            &["session", "auto_compact_threshold_percent"],
        ),
        "85",
    ),
];
pub(super) const GROK_CONFIG: &[NativeConfigBinding] = &[NativeConfigBinding {
    binding_id: "config",
    home_relative_path: ".grok/config.toml",
    directory_override_env: Some("GROK_HOME"),
    override_relative_path: "config.toml",
    format: NativeConfigFormat::Toml,
    fields: GROK_FIELDS,
}];

pub(super) const CURSOR_SANDBOX_OPTIONS: &[(&str, LocalizedText)] = &[
    ("enabled", text("On", "启用")),
    ("disabled", text("Off", "关闭")),
];
pub(super) const CURSOR_FIELDS: &[NativeConfigField] = &[
    text_field(
        "cursor_model",
        text("Default model", "默认模型"),
        text(
            "Passed to Cursor as the top-level --model launch argument",
            "作为 Cursor 根级 --model 启动参数传入",
        ),
        &["dimo", "model"],
    ),
    boolean_field(
        "cursor_force",
        same("Run Everything"),
        text(
            "Passed to Cursor as the top-level --force launch argument",
            "作为 Cursor 根级 --force 启动参数传入",
        ),
        &["dimo", "force"],
    ),
    select_field(
        "cursor_sandbox_mode",
        text("Sandbox", "沙箱"),
        same("Cursor CLI sandbox.mode"),
        &["sandbox", "mode"],
        CURSOR_SANDBOX_OPTIONS,
    ),
    json_field(
        "cursor_allow_rules",
        text("Allow rules", "允许规则"),
        text(
            "Allow rules for commands and tools (JSON)",
            "命令与工具 allow 规则（JSON）",
        ),
        &["permissions", "allow"],
    ),
    json_field(
        "cursor_deny_rules",
        text("Deny rules", "拒绝规则"),
        text(
            "Deny rules for commands and tools (JSON)",
            "命令与工具 deny 规则（JSON）",
        ),
        &["permissions", "deny"],
    ),
];
pub(super) const CURSOR_CONFIG: &[NativeConfigBinding] = &[NativeConfigBinding {
    binding_id: "config",
    home_relative_path: ".cursor/cli-config.json",
    directory_override_env: Some("CURSOR_CONFIG_DIR"),
    override_relative_path: "cli-config.json",
    format: NativeConfigFormat::Json,
    fields: CURSOR_FIELDS,
}];
pub(super) const DEEPSEEK_HARNESS_FIELDS: &[NativeConfigField] = &[authentication(secret_field(
    "deepseek_harness_api_key",
    same("API Key"),
    same("DeepSeek API Key"),
    &["refs", "DEEPSEEK_API_KEY"],
))];
pub(super) const DEEPSEEK_HARNESS_CONFIG: &[NativeConfigBinding] = &[
    NativeConfigBinding {
        binding_id: "credentials",
        home_relative_path: ".dsh/.credentials.yaml",
        directory_override_env: Some("DSH_HOME"),
        override_relative_path: ".credentials.yaml",
        format: NativeConfigFormat::Yaml,
        fields: DEEPSEEK_HARNESS_FIELDS,
    },
    NativeConfigBinding {
        binding_id: "settings",
        home_relative_path: ".dsh/settings.yaml",
        directory_override_env: Some("DSH_HOME"),
        override_relative_path: "settings.yaml",
        format: NativeConfigFormat::Yaml,
        fields: &[],
    },
];

pub(super) const QODER_CONFIG: &[NativeConfigBinding] = &[NativeConfigBinding {
    binding_id: "settings",
    home_relative_path: ".qoder/settings.json",
    directory_override_env: Some("QODER_CONFIG_DIR"),
    override_relative_path: "settings.json",
    format: NativeConfigFormat::Json,
    fields: &[],
}];

pub(super) const fn text_field(
    field_id: &'static str,
    label: LocalizedText,
    description: LocalizedText,
    path: &'static [&'static str],
) -> NativeConfigField {
    NativeConfigField {
        field_id,
        label,
        description,
        path,
        kind: NativeConfigFieldKind::Text,
        options: EMPTY_OPTIONS,
        object_discriminator: None,
        surface: NativeConfigSurface::Configuration,
        default_value: None,
    }
}

pub(super) const fn tagged_text_field(
    field_id: &'static str,
    label: LocalizedText,
    description: LocalizedText,
    path: &'static [&'static str],
    object_discriminator: (&'static str, &'static str),
) -> NativeConfigField {
    NativeConfigField {
        field_id,
        label,
        description,
        path,
        kind: NativeConfigFieldKind::Text,
        options: EMPTY_OPTIONS,
        object_discriminator: Some(object_discriminator),
        surface: NativeConfigSurface::Configuration,
        default_value: None,
    }
}

pub(super) const fn secret_field(
    field_id: &'static str,
    label: LocalizedText,
    description: LocalizedText,
    path: &'static [&'static str],
) -> NativeConfigField {
    NativeConfigField {
        field_id,
        label,
        description,
        path,
        kind: NativeConfigFieldKind::Secret,
        options: EMPTY_OPTIONS,
        object_discriminator: None,
        surface: NativeConfigSurface::Configuration,
        default_value: None,
    }
}

pub(super) const fn tagged_secret_field(
    field_id: &'static str,
    label: LocalizedText,
    description: LocalizedText,
    path: &'static [&'static str],
    object_discriminator: (&'static str, &'static str),
) -> NativeConfigField {
    NativeConfigField {
        field_id,
        label,
        description,
        path,
        kind: NativeConfigFieldKind::Secret,
        options: EMPTY_OPTIONS,
        object_discriminator: Some(object_discriminator),
        surface: NativeConfigSurface::Configuration,
        default_value: None,
    }
}

pub(super) const fn select_field(
    field_id: &'static str,
    label: LocalizedText,
    description: LocalizedText,
    path: &'static [&'static str],
    options: &'static [(&'static str, LocalizedText)],
) -> NativeConfigField {
    NativeConfigField {
        field_id,
        label,
        description,
        path,
        kind: NativeConfigFieldKind::Select,
        options,
        object_discriminator: None,
        surface: NativeConfigSurface::Configuration,
        default_value: None,
    }
}

pub(super) const fn boolean_field(
    field_id: &'static str,
    label: LocalizedText,
    description: LocalizedText,
    path: &'static [&'static str],
) -> NativeConfigField {
    NativeConfigField {
        field_id,
        label,
        description,
        path,
        kind: NativeConfigFieldKind::Boolean,
        options: EMPTY_OPTIONS,
        object_discriminator: None,
        surface: NativeConfigSurface::Configuration,
        default_value: None,
    }
}

pub(super) const fn boolean_field_default(
    field_id: &'static str,
    label: LocalizedText,
    description: LocalizedText,
    path: &'static [&'static str],
    default_value: &'static str,
) -> NativeConfigField {
    let mut field = boolean_field(field_id, label, description, path);
    field.default_value = Some(default_value);
    field
}

pub(super) const fn number_field(
    field_id: &'static str,
    label: LocalizedText,
    description: LocalizedText,
    path: &'static [&'static str],
) -> NativeConfigField {
    NativeConfigField {
        field_id,
        label,
        description,
        path,
        kind: NativeConfigFieldKind::Number,
        options: EMPTY_OPTIONS,
        object_discriminator: None,
        surface: NativeConfigSurface::Configuration,
        default_value: None,
    }
}

pub(super) const fn json_field(
    field_id: &'static str,
    label: LocalizedText,
    description: LocalizedText,
    path: &'static [&'static str],
) -> NativeConfigField {
    NativeConfigField {
        field_id,
        label,
        description,
        path,
        kind: NativeConfigFieldKind::Json,
        options: EMPTY_OPTIONS,
        object_discriminator: None,
        surface: NativeConfigSurface::Configuration,
        default_value: None,
    }
}

pub(super) const fn authentication(mut field: NativeConfigField) -> NativeConfigField {
    field.surface = NativeConfigSurface::Authentication;
    field
}

pub(super) const fn with_default(
    mut field: NativeConfigField,
    default_value: &'static str,
) -> NativeConfigField {
    field.default_value = Some(default_value);
    field
}

pub(super) fn npx(
    component: ProfileComponent,
    package: &'static str,
    version: &'static str,
    command: &'static str,
    node_requirement: &'static str,
    integrity: &'static str,
) -> ProfileInstallSource {
    ProfileInstallSource::Npx {
        component,
        package,
        version,
        command,
        args: &[],
        node_requirement,
        integrity,
    }
}

pub(super) fn native_npx(
    package: &'static str,
    version: &'static str,
    command: &'static str,
    args: &'static [&'static str],
    node_requirement: &'static str,
    integrity: &'static str,
) -> ProfileInstallSource {
    ProfileInstallSource::Npx {
        component: ProfileComponent::CombinedRuntime,
        package,
        version,
        command,
        args,
        node_requirement,
        integrity,
    }
}

pub(super) const AUTH_MODE_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ReusableModelProviders,
    AgentSettingsFeature::GrokPlugins,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
pub(super) const CLAUDE_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ReusableModelProviders,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
pub(super) const CODEX_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ReusableModelProviders,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
pub(super) const MUSE_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ReusableModelProviders,
    AgentSettingsFeature::ModelCatalog,
    AgentSettingsFeature::MusePlugins,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
pub(super) const ANTIGRAVITY_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ReusableModelProviders,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
pub(super) const OPENCODE_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::OpenCodeProviders,
    AgentSettingsFeature::OpenCodePlugins,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
/// Qoder authenticates through `qoder login` (or `QODER_PERSONAL_ACCESS_TOKEN`
/// as the same account's headless credential). There is no official API Key
/// env and no custom endpoint. Skills live in `~/.qoder/skills`; MCP servers
/// live in `~/.qoder/settings.json` `mcpServers`.
pub(super) const QODER_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ReusableModelProviders,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
/// Subscription login, plus a same-account headless secret that is not an
/// official API mode. Supports native MCP and Skills directories.
pub(super) const SUBSCRIPTION_AUTH_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
pub(super) const PROVIDER_AUTH_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ReusableModelProviders,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
/// Command Code documents `~/.commandcode/skills`, `.commandcode/skills`, and
/// `~/.commandcode/mcp.json`.
pub(super) const COMMAND_CODE_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ReusableModelProviders,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
/// Official ZCode owns the account. User skills live under
/// `$ZCODE_HOME/skills` or `~/.zcode/skills`. Client MCP entries live under
/// `$ZCODE_HOME/mcp.json` and are forwarded over `session/new`.
pub(super) const ZCODE_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ReusableModelProviders,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
pub(super) const ZCODE_ACTIONS: &[ProfileManagementAction] = &[terminal_action(
    "login",
    text("Sign in to ZCode", "登录 ZCode"),
    text(
        "Complete the official ZCode account sign-in in your browser",
        "打开浏览器完成 ZCode 官方账号登录",
    ),
    ProfileManagementActionKind::Login,
    &[
        program("zcode", &["login"]),
        program("zcode-acp-server", &["login"]),
    ],
)];
pub(super) const KIMI_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ReusableModelProviders,
    AgentSettingsFeature::ModelCatalog,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
pub(super) const PI_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ReusableModelProviders,
    AgentSettingsFeature::PiConfiguration,
    AgentSettingsFeature::PiPlugins,
    AgentSettingsFeature::NativeSkills,
];
pub(super) const CURSOR_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::ModelCatalog,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
pub(super) const DEEPSEEK_HARNESS_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::DshPlugins,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
/// MiMo Code is an OpenCode fork: Xiaomi OAuth is the official subscription,
/// first-party keys live in `auth.json`, and catalog/custom endpoints use the
/// same provider JSON as OpenCode. Plugins are the `plugin` array in
/// `mimocode.json` plus the cache under `~/.cache/mimocode`.
pub(super) const MIMO_CODE_SETTINGS: &[AgentSettingsFeature] = &[
    AgentSettingsFeature::AuthenticationMode,
    AgentSettingsFeature::OpenCodeProviders,
    AgentSettingsFeature::OpenCodePlugins,
    AgentSettingsFeature::NativeMcp,
    AgentSettingsFeature::NativeSkills,
];
