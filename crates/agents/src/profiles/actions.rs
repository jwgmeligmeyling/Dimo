use super::*;

// Claude Code and Codex run their official vendor CLIs directly as native engines.
pub(super) const CLAUDE_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in to Claude", "登录 Claude"),
        text(
            "Start the official Claude Code account sign-in",
            "启动 Claude Code 官方账号登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("claude", &["auth", "login", "--claudeai"])],
    ),
    terminal_action(
        "logout",
        text("Sign out", "退出登录"),
        text(
            "Sign out of the local Claude Code account",
            "注销 Claude Code 本地账号",
        ),
        ProfileManagementActionKind::Logout,
        &[program("claude", &["auth", "logout"])],
    ),
    url_action(
        "subscription",
        text("Manage subscription", "管理订阅"),
        text(
            "Open the Claude plan and billing page",
            "打开 Claude 套餐与账单页面",
        ),
        "https://claude.ai/settings/billing",
    ),
];
pub(super) const CODEX_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in with ChatGPT", "登录 ChatGPT"),
        text(
            "Start the official Codex device-code sign-in",
            "启动 Codex 官方设备码登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("codex", &["login", "--device-auth"])],
    ),
    terminal_action(
        "logout",
        text("Sign out", "退出登录"),
        text("Sign out of the local Codex account", "注销 Codex 本地账号"),
        ProfileManagementActionKind::Logout,
        &[program("codex", &["logout"])],
    ),
    url_action(
        "subscription",
        text("Manage subscription", "管理订阅"),
        text("Open the ChatGPT plan page", "打开 ChatGPT 套餐管理页面"),
        "https://chatgpt.com/#pricing",
    ),
];
pub(super) const MUSE_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in to Meta Muse", "登录 Meta Muse"),
        text(
            "Start the official Muse Code account sign-in",
            "启动 Muse Code 官方账号登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("muse", &["login"])],
    ),
    terminal_action(
        "logout",
        text("Sign out", "退出登录"),
        text(
            "Sign out of the local Muse Code account",
            "注销 Muse Code 本地账号",
        ),
        ProfileManagementActionKind::Logout,
        &[program("muse", &["logout"])],
    ),
    url_action(
        "subscription",
        text("Manage subscription", "管理订阅"),
        text(
            "Open the Meta Muse Code account and documentation page",
            "打开 Meta Muse Code 账号与文档页面",
        ),
        "https://dev.meta.ai/docs/muse-code",
    ),
];
// Login negotiates the advertised OAuth method over the CLI’s ACP transport.
pub(super) const ANTIGRAVITY_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in", "登录"),
        text(
            "Complete the Antigravity account sign-in in your browser",
            "在浏览器中完成 Antigravity 账号登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("agy", ANTIGRAVITY_LAUNCH_ARGS)],
    ),
    terminal_action(
        "logout",
        text("Sign out of Antigravity", "退出 Antigravity"),
        text(
            "Remove the local Antigravity account session",
            "移除 Antigravity 本地账号会话",
        ),
        ProfileManagementActionKind::Logout,
        &[program("agy", &["logout"])],
    ),
];
pub(super) const OPENCLAW_ACTIONS: &[ProfileManagementAction] = &[terminal_action(
    "onboard",
    text("Initialize OpenClaw", "初始化 OpenClaw"),
    text(
        "Run the official onboarding and configure the Gateway",
        "运行官方引导并配置 Gateway",
    ),
    ProfileManagementActionKind::Setup,
    &[program("openclaw", &["onboard"])],
)];
pub(super) const OPENCODE_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Connect a provider", "连接 Provider"),
        text(
            "Start the official OpenCode authentication flow",
            "启动 OpenCode 官方认证流程",
        ),
        ProfileManagementActionKind::Login,
        &[program("opencode", &["auth", "login"])],
    ),
    terminal_action(
        "logout",
        text("Disconnect a provider", "断开 Provider"),
        text(
            "Start the official OpenCode sign-out flow",
            "启动 OpenCode 官方注销流程",
        ),
        ProfileManagementActionKind::Logout,
        &[program("opencode", &["auth", "logout"])],
    ),
];
pub(super) const CLINE_ACTIONS: &[ProfileManagementAction] = &[terminal_action(
    "login",
    text("Sign in to Cline", "登录 Cline"),
    text(
        "Start the official Cline authentication flow",
        "启动 Cline 官方认证流程",
    ),
    ProfileManagementActionKind::Login,
    &[program("cline", &["auth"])],
)];
pub(super) const HERMES_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "setup",
        text("Run Hermes Setup", "运行 Hermes Setup"),
        text(
            "Configure providers and credentials",
            "配置 Provider 与凭据",
        ),
        ProfileManagementActionKind::Setup,
        &[
            program("hermes", &["acp", "--setup"]),
            program("hermes-acp", &["--setup"]),
        ],
    ),
    terminal_action(
        "model",
        text("Configure model", "配置模型"),
        text(
            "Open the Hermes model configuration flow",
            "打开 Hermes 模型配置流程",
        ),
        ProfileManagementActionKind::Setup,
        &[program("hermes", &["model"])],
    ),
];
pub(super) const CODEBUDDY_ACTIONS: &[ProfileManagementAction] = &[terminal_action(
    "login",
    text("Sign in to CodeBuddy", "登录 CodeBuddy"),
    text(
        "Start the official CodeBuddy sign-in",
        "启动 CodeBuddy 官方登录",
    ),
    ProfileManagementActionKind::Login,
    &[program("codebuddy", &["login"])],
)];
pub(super) const QODER_ACTIONS: &[ProfileManagementAction] = &[terminal_action(
    "login",
    text("Sign in to Qoder", "登录 Qoder"),
    text(
        "Complete the official Qoder account sign-in in your browser",
        "打开浏览器完成 Qoder 官方账号登录",
    ),
    ProfileManagementActionKind::Login,
    &[program("qodercli", &["login"])],
)];
pub(super) const KIRO_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in to Kiro", "登录 Kiro"),
        text(
            "Complete the official Kiro account sign-in in your browser",
            "打开浏览器完成 Kiro 官方账号登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("kiro-cli", &["login"])],
    ),
    terminal_action(
        "logout",
        text("Sign out", "退出登录"),
        text("Sign out of the local Kiro account", "注销 Kiro 本地账号"),
        ProfileManagementActionKind::Logout,
        &[program("kiro-cli", &["logout"])],
    ),
];
pub(super) const AUGGIE_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in to Auggie", "登录 Auggie"),
        text(
            "Complete the Augment account sign-in in your browser",
            "打开浏览器完成 Augment 账号登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("auggie", &["login"])],
    ),
    terminal_action(
        "logout",
        text("Sign out", "退出登录"),
        text(
            "Sign out of the local Auggie account",
            "注销 Auggie 本地账号",
        ),
        ProfileManagementActionKind::Logout,
        &[program("auggie", &["logout"])],
    ),
];
pub(super) const TRAE_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in to TRAE", "登录 TRAE"),
        text(
            "Complete the TRAE account sign-in in your browser",
            "打开浏览器完成 TRAE 账号登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("traex", &["login"]), program("traecli", &["login"])],
    ),
    terminal_action(
        "logout",
        text("Sign out", "退出登录"),
        text("Sign out of the local TRAE account", "注销 TRAE 本地账号"),
        ProfileManagementActionKind::Logout,
        &[
            program("traex", &["logout"]),
            program("traecli", &["logout"]),
        ],
    ),
];
pub(super) const COMMAND_CODE_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in to Command Code", "登录 Command Code"),
        text(
            "Complete the Command Code account sign-in in your browser",
            "打开浏览器完成 Command Code 账号登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("command-code", &["login"])],
    ),
    terminal_action(
        "logout",
        text("Sign out", "退出登录"),
        text(
            "Sign out of the local Command Code account",
            "注销 Command Code 本地账号",
        ),
        ProfileManagementActionKind::Logout,
        &[program("command-code", &["logout"])],
    ),
];
pub(super) const KIMI_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in to Kimi", "登录 Kimi"),
        text(
            "Switch to the Kimi Code subscription account and start device-code sign-in",
            "切换到 Kimi Code 订阅账号并启动设备码登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("kimi", &["acp", "--login"])],
    ),
    terminal_action(
        "logout",
        text("Sign out", "退出登录"),
        text(
            "Sign out of the local Kimi Code account",
            "注销 Kimi Code 本地账号",
        ),
        ProfileManagementActionKind::Logout,
        &[program("kimi", &["acp"])],
    ),
];
pub(super) const PI_ACTIONS: &[ProfileManagementAction] = &[terminal_action(
    "login",
    text("Configure a Pi provider", "配置 Pi Provider"),
    text(
        "Start Pi and use /login in the terminal",
        "启动 Pi，在终端中使用 /login",
    ),
    ProfileManagementActionKind::Login,
    &[program("pi", &[])],
)];
pub(super) const GROK_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in to Grok", "登录 Grok"),
        text(
            "Sign in with a SuperGrok or X Premium+ account",
            "使用 SuperGrok / X Premium+ 账号登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("grok", &["login"])],
    ),
    terminal_action(
        "logout",
        text("Sign out", "退出登录"),
        text("Sign out of the local Grok account", "注销 Grok 本地账号"),
        ProfileManagementActionKind::Logout,
        &[program("grok", &["logout"])],
    ),
    url_action(
        "subscription",
        text("Manage subscription", "管理订阅"),
        text(
            "Open the Grok plan and billing page",
            "打开 Grok 套餐与账单页面",
        ),
        "https://grok.com?_s=usage",
    ),
];
pub(super) const CURSOR_ACTIONS: &[ProfileManagementAction] = &[
    terminal_action(
        "login",
        text("Sign in to Cursor", "登录 Cursor"),
        text(
            "Sign in with a Cursor subscription account",
            "使用 Cursor 订阅账号登录",
        ),
        ProfileManagementActionKind::Login,
        &[program("cursor-agent", &["login"])],
    ),
    terminal_action(
        "logout",
        text("Sign out", "退出登录"),
        text(
            "Sign out of the local Cursor Agent account",
            "注销 Cursor Agent 本地账号",
        ),
        ProfileManagementActionKind::Logout,
        &[program("cursor-agent", &["logout"])],
    ),
    url_action(
        "subscription",
        text("Manage subscription", "管理订阅"),
        text("Open the Cursor plan page", "打开 Cursor 套餐管理页面"),
        "https://www.cursor.com/settings",
    ),
];
pub(super) const DEEPSEEK_HARNESS_ACTIONS: &[ProfileManagementAction] = &[terminal_action(
    "setup",
    text("Configure API key", "配置 API Key"),
    text(
        "Save a DeepSeek API key to the local credentials",
        "把 DeepSeek API Key 写入本地凭据",
    ),
    ProfileManagementActionKind::Setup,
    &[program("deepseek-acp", &["--setup"])],
)];

pub(super) const fn program(
    program: &'static str,
    args: &'static [&'static str],
) -> ProfileManagementProgram {
    ProfileManagementProgram { program, args }
}

pub(super) const fn terminal_action(
    id: &'static str,
    label: LocalizedText,
    description: LocalizedText,
    kind: ProfileManagementActionKind,
    programs: &'static [ProfileManagementProgram],
) -> ProfileManagementAction {
    ProfileManagementAction {
        id,
        label,
        description,
        kind,
        programs,
        url: None,
    }
}

pub(super) const fn url_action(
    id: &'static str,
    label: LocalizedText,
    description: LocalizedText,
    url: &'static str,
) -> ProfileManagementAction {
    ProfileManagementAction {
        id,
        label,
        description,
        kind: ProfileManagementActionKind::Subscription,
        programs: &[],
        url: Some(url),
    }
}
