//! 普通 `kiana` 启动时自动进入常驻终端的判定。
//!
//! 只在一个真正的前台交互终端里、且没有显式要求别的运行方式时生效；
//! 其余情况保持原来的启动路径。`KIANA_KEEP_ALIVE=0` 可以关掉自动常驻。
use crate::cli::args::{Application, Args, Mode};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::cli::setup::CliExit;
use crate::cli::setup::{CliResult, Output};
use std::io::IsTerminal;

pub(crate) async fn enter(
    args: &[String],
    parsed: &Args,
    settings_from_stdin: bool,
    output: &Output,
) -> CliResult<()> {
    if !eligible(parsed, settings_from_stdin) {
        return Ok(());
    }
    // 等待按 Enter 和接上终端都要读 stdin、轮询 socket：放到阻塞线程，
    // 别把单线程 LocalSet 的 async 执行器卡住。
    let args = args.to_vec();
    let output = output.clone();
    match tokio::task::spawn_blocking(move || run_auto(&args, &output)).await {
        Ok(result) => result,
        Err(error) => {
            crate::cli::setup::Output::process()
                .write_line_stderr(&format!(
                    "Kiana · 常驻终端 · 启动失败，已改用普通模式：{error}（可设置 KIANA_KEEP_ALIVE=0 关闭常驻）"
                ));
            // A local socket or its private directory may be unavailable even
            // though the ordinary foreground session is usable. Continue
            // through the normal startup path so a path-length or permission
            // problem does not make `kiana` unusable altogether.
            Ok(())
        }
    }
}

pub(crate) fn keep_alive_enabled() -> bool {
    keep_alive_value(std::env::var("KIANA_KEEP_ALIVE").ok().as_deref())
}

fn keep_alive_value(value: Option<&str>) -> bool {
    match value {
        Some(value) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        ),
        None => true,
    }
}

fn eligible(parsed: &Args, settings_from_stdin: bool) -> bool {
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::env::var_os("KIANA_TERMINAL_CHILD").is_none()
        && keep_alive_enabled()
        && wants_auto(parsed, settings_from_stdin)
}

fn wants_auto(parsed: &Args, settings_from_stdin: bool) -> bool {
    if parsed.help
        || parsed.list_models.is_some()
        || parsed.ephemeral
        || parsed.print
        || parsed.implies_non_interactive()
        || !parsed.unknown_flags.is_empty()
    {
        return false;
    }
    if matches!(parsed.mode, Some(Mode::Json | Mode::Rpc | Mode::Acp)) {
        return false;
    }
    if parsed.worktree.is_some()
        || settings_from_stdin
        || parsed.api_key_stdin
        || parsed.api_key.is_some()
        || parsed.application == Some(Application::Work)
    {
        return false;
    }
    // 私人管家（`kiana work …`）会在 parse 之前被改写成 `--pm-*`，此时
    // `application` 还是 None，必须按字段本身排除；serve 和远程入口也一样。
    if parsed.pm_desk
        || parsed.pm_classic
        || parsed.pm_web
        || parsed.pm_personal_settings
        || parsed.pm_device_handoffs
        || parsed.pm_handoff.is_some()
        || !parsed.pm_project_dirs.is_empty()
        || !parsed.pm_source_dirs.is_empty()
        || parsed.serve
        || parsed.serve_addr.is_some()
        || parsed.serve_token.is_some()
        || parsed.serve_control
        || parsed.remote.is_some()
        || parsed.remote_cwd.is_some()
    {
        return false;
    }
    true
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_auto(args: &[String], output: &Output) -> CliResult<()> {
    match kiana_server::daemon::terminal_session::run_auto(args) {
        Ok(()) => Err(CliExit::new(0)),
        Err(error) => {
            output.write_line_stderr(&format!("Kiana · 常驻终端 · {error}"));
            Err(CliExit::new(1))
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn run_auto(_args: &[String], _output: &Output) -> CliResult<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_args_want_auto_and_keep_alive_values_switch_it_off() {
        assert!(wants_auto(&Args::default(), false));
        assert!(keep_alive_value(None));
        assert!(keep_alive_value(Some("1")));
        assert!(!keep_alive_value(Some("0")));
        assert!(!keep_alive_value(Some("false")));
        assert!(!keep_alive_value(Some(" OFF ")));
    }

    #[test]
    fn non_interactive_flags_are_not_wanted() {
        let mut parsed = Args::default();
        parsed.print = true;
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.ephemeral = true;
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.mode = Some(Mode::Json);
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.application = Some(Application::Work);
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.worktree = Some("x".into());
        assert!(!wants_auto(&parsed, false));
        assert!(!wants_auto(&Args::default(), true));
    }

    #[test]
    fn api_key_on_the_command_line_is_not_wanted() {
        let mut parsed = Args::default();
        parsed.api_key = Some("secret".to_owned().into());
        assert!(!wants_auto(&parsed, false));
    }

    #[test]
    fn unknown_flags_are_not_wanted() {
        let mut parsed = Args::default();
        parsed
            .unknown_flags
            .insert("attach".into(), kiana_ext_api::types::FlagValue::Bool(true));
        assert!(!wants_auto(&parsed, false));
    }

    #[test]
    fn work_personal_desk_serve_and_remote_are_not_wanted() {
        use crate::cli::args::Handoff;

        let mut parsed = Args::default();
        parsed.pm_desk = true;
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.pm_classic = true;
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.pm_web = true;
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.pm_personal_settings = true;
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.pm_device_handoffs = true;
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.pm_project_dirs = vec!["/tmp/p".into()];
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.pm_source_dirs = vec!["/tmp/s".into()];
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.pm_handoff = Some(Handoff::Take {
            id: "1".into(),
            reviewed: None,
        });
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.serve = true;
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.serve_addr = Some("127.0.0.1:0".into());
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.serve_token = Some("t".into());
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.serve_control = true;
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.remote = Some("host".into());
        assert!(!wants_auto(&parsed, false));
        let mut parsed = Args::default();
        parsed.remote_cwd = Some("/tmp/r".into());
        assert!(!wants_auto(&parsed, false));
    }
}
