//! The provider credential help has a stable compatibility prefix. Device
//! enrollment is a separate service, with its own lifecycle and permissions.

use super::AuthCommandKind;

/// `AUTH_COMMAND_USAGE`。
///
/// 返回逐字 usage 行（`{app}` 展开为 `APP_NAME`），用于错误后的
/// `Use ... or <usage>.` 提示；`tests/credential_print.rs` 断言了 check 的字符串。
pub fn get_auth_command_usage(kind: AuthCommandKind) -> String {
    let app = kiana_core::config::APP_NAME;
    match kind {
        AuthCommandKind::Check => format!(
            "{app} auth check --provider <provider> [--json] [--credentials] [--no-refresh]"
        ),
        AuthCommandKind::ApiKey => {
            format!("{app} auth print-api-key --provider <provider> [--model <model>]")
        }
        AuthCommandKind::BearerToken => format!(
            "{app} auth print-bearer-token --provider <provider> [--model <model>] [--min-expiry <duration>]"
        ),
        AuthCommandKind::Status => {
            format!("{app} auth status [--provider <provider>] [--model <model>] [--json] [--text]")
        }
        AuthCommandKind::Login => {
            format!(
                "{app} auth login [--provider <provider>] [--api-key-stdin] [--account <alias>]"
            )
        }
        AuthCommandKind::SwitchAccount => {
            format!("{app} auth switch-account --session-id <id> --account <alias>")
        }
        AuthCommandKind::Logout => {
            format!("{app} auth logout [--provider <provider> | <provider>]")
        }
    }
}

/// `getAuthCommandName(kind)`。
///
/// 返回用户可见的子命令名（`auth check` / `auth print-api-key` /
/// `auth print-bearer-token`），用于 `Unknown option ... for "<name>".` 错误。
pub fn get_auth_command_name(kind: AuthCommandKind) -> &'static str {
    match kind {
        AuthCommandKind::Check => "auth check",
        AuthCommandKind::ApiKey => "auth print-api-key",
        AuthCommandKind::BearerToken => "auth print-bearer-token",
        AuthCommandKind::Status => "auth status",
        AuthCommandKind::Login => "auth login",
        AuthCommandKind::Logout => "auth logout",
        AuthCommandKind::SwitchAccount => "auth switch-account",
    }
}

/// `isAuthCommandHelp(args)`。
///
/// 判定比名字更宽：第一个参数是 `auth`，且满足任一条件即为真——
/// 没有第二个参数、第二个参数是 `help`、或任意位置出现 `--help` / `-h`。
/// 因此 `kiana auth`、`kiana auth --help`、`kiana auth check --help` 都打印帮助；
/// 即使 `--help` 出现在取值位置（如 `--provider --help`）也会命中。
/// 调用方必须在 [`super::parse_auth_command`] 之前调用它（否则裸 `auth` 会被判为未知子命令）。
pub fn is_auth_command_help(args: &[String]) -> bool {
    args.first().is_some_and(|arg| arg == "auth")
        && (args.get(1).is_none()
            || args.get(1).is_some_and(|arg| arg == "help")
            || args.iter().any(|arg| arg == "--help")
            || args.iter().any(|arg| arg == "-h"))
}

/// `printAuthCommandHelp()` 的纯文本（`console.log` 会追加末尾换行，这里已包含）。
///
/// Legacy help text, including the trailing newline checked by
/// `tests/credential_print.rs::auth_command_help_text_matches_ts`.
pub fn auth_command_help_text() -> String {
    let app = kiana_core::config::APP_NAME;
    format!(
        "Usage:
  {app} auth print-api-key [--provider <provider>] [--model <model>]
  {app} auth print-bearer-token [--provider <provider>] [--model <model>] [--min-expiry <duration>]
  {app} auth check [--provider <provider>] [--model <model>] [--json] [--credentials] [--no-refresh]

Auth commands require at least one of --provider or --model. Checks refresh expired OAuth credentials by default; --no-refresh prevents this. --credentials emits the credential, or includes it in JSON output.
"
    )
}

/// Print the complete command help while preserving the legacy help text as a prefix.
pub fn print_auth_command_help(output: &crate::cli::setup::Output) {
    let mut help = auth_command_help_text();
    help.push_str(
        "\nAccount commands (use the configured default provider when no target is supplied):\n",
    );
    for kind in [
        AuthCommandKind::Status,
        AuthCommandKind::Login,
        AuthCommandKind::Logout,
        AuthCommandKind::SwitchAccount,
    ] {
        help.push_str("  ");
        help.push_str(&get_auth_command_usage(kind));
        help.push('\n');
    }
    help.push_str("\n模型渠道登录（可在交互终端使用 /login）\n");
    help.push_str("  kiana auth login --provider openai          用 ChatGPT 登录\n");
    help.push_str("  kiana auth login --provider openrouter      浏览器授权\n");
    help.push_str("  kiana auth login --provider anthropic       输入开发者 API 密钥\n");
    help.push_str("  kiana auth status --provider amazon-bedrock 检查 AWS 凭证\n");
    help.push_str("SSH 登录 OpenAI 时请粘贴完整的本机回调网址。OpenRouter 也可粘贴授权码。\n");
    help.push_str("\nKiana 云端设备授权（SSH 或当前机器没有浏览器时，在其他设备确认）\n");
    help.push_str(
        "  kiana login                                使用内置服务地址或 KIANA_API_BASE_URL 登录\n",
    );
    help.push_str("  kiana login --device-code [--name <设备名>]  登记并保存本机身份\n");
    help.push_str("  kiana auth device-code                     临时验证，不保存凭据\n");
    help.push_str("  kiana devices list | revoke <ID> | logout  管理已登记设备\n");
    help.push_str("  kiana cloud deploy                         部署账号服务（需要 Node.js，先 npx wrangler login）\n");
    help.push_str("用 KIANA_API_BASE_URL 指定云端服务。模型渠道的 API Key 或 OAuth 另行配置。\n");
    output.write_stdout(&help);
}
