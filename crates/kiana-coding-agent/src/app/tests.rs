//! 启动编排的单测：锁定 TS 真值语义（空串等价于未提供）、模式判定优先级、
//! print 输出模式映射，以及管道 stdin 的 EOF 探测（含普通文件重定向）。
//! 会话选择与退出码等进程级行为在 `tests/session_id_readonly.rs` 等集成测试中覆盖。

use super::background::{cron_startup_config_with_env, generate_daemon_token};
use super::modes::to_print_output_mode;
use super::permissions::{
    acp_mcp_sandbox, apply_cli_permission_overrides, mcp_sandbox_policy_for_mode,
    resolve_mcp_sandbox_policy, should_start_in_plan_mode,
};
use super::startup_args::{
    is_plain_runtime_metadata_command, resolve_app_mode, validate_fork_flags,
    validate_session_id_flags,
};
#[cfg(unix)]
use super::stdin::fd_reached_eof;
use super::support::{is_truthy_env_flag, select_http_proxy_settings};
use crate::cli::args::{Args, ListModelsArg, Mode, OutputFormat, parse_args};
use crate::cli::setup::Output;
use kiana_config::settings::{PlanMode, SettingsManager, SettingsManagerCreateOptions};
use kiana_config::trust::project_trust::AppMode;
use kiana_policy::{PermissionEngine, PermissionFlags, PermissionMode};
use kiana_sandbox::SandboxPolicy;
use kiana_server::PrintOutputMode;
use kiana_session_core::session_manager::SessionManager;
#[cfg(unix)]
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kiana_config::settings::Settings;

fn args_with(overrides: impl FnOnce(&mut Args)) -> Args {
    let mut args = Args::default();
    overrides(&mut args);
    args
}

#[test]
fn truthy_env_flag_matches_ts() {
    assert!(!is_truthy_env_flag(None));
    assert!(!is_truthy_env_flag(Some("")));
    assert!(is_truthy_env_flag(Some("1")));
    assert!(is_truthy_env_flag(Some("true")));
    assert!(is_truthy_env_flag(Some("TRUE")));
    assert!(is_truthy_env_flag(Some("Yes")));
    assert!(!is_truthy_env_flag(Some("0")));
    assert!(!is_truthy_env_flag(Some("no")));
}

#[test]
fn cli_http_proxy_takes_precedence_over_user_settings() {
    let cli = "http://cli.example:8080";
    let user = "http://user.example:8080";
    assert_eq!(
        select_http_proxy_settings(Some(cli), Some(user)),
        Some((cli, true))
    );
    assert_eq!(
        select_http_proxy_settings(Some(cli), None),
        Some((cli, true))
    );
    assert_eq!(
        select_http_proxy_settings(None, Some(user)),
        Some((user, false))
    );
    assert_eq!(select_http_proxy_settings(None, None), None);
}

#[test]
fn explicit_empty_cli_http_proxy_overrides_user_settings() {
    let user = "http://user.example:8080";
    assert_eq!(
        select_http_proxy_settings(Some(" \t"), Some(user)),
        Some(("", true))
    );
    assert_eq!(select_http_proxy_settings(None, Some(" \t")), None);
}

#[test]
fn resolve_app_mode_matches_ts_precedence() {
    let rpc = args_with(|args| args.mode = Some(Mode::Rpc));
    assert_eq!(resolve_app_mode(&rpc, true, true), AppMode::Rpc);

    let json = args_with(|args| args.mode = Some(Mode::Json));
    assert_eq!(resolve_app_mode(&json, true, true), AppMode::Json);

    let text = args_with(|args| args.mode = Some(Mode::Text));
    assert_eq!(resolve_app_mode(&text, true, true), AppMode::Interactive);
    assert_eq!(resolve_app_mode(&text, false, true), AppMode::Print);
    assert_eq!(resolve_app_mode(&text, true, false), AppMode::Print);

    let printed = args_with(|args| args.print = true);
    assert_eq!(resolve_app_mode(&printed, true, true), AppMode::Print);
}

#[test]
fn plain_runtime_metadata_command_requires_no_mode_and_no_print() {
    assert!(is_plain_runtime_metadata_command(&args_with(|args| {
        args.help = true;
    })));
    assert!(is_plain_runtime_metadata_command(&args_with(|args| {
        args.list_models = Some(ListModelsArg::True);
    })));
    assert!(!is_plain_runtime_metadata_command(&args_with(|args| {
        args.help = true;
        args.print = true;
    })));
    assert!(!is_plain_runtime_metadata_command(&args_with(|args| {
        args.help = true;
        args.mode = Some(Mode::Json);
    })));
    assert!(!is_plain_runtime_metadata_command(&args_with(|_| {})));
}

#[test]
fn print_output_mode_maps_json_only() {
    for (format, app_mode, output_mode) in [
        (None, AppMode::Json, PrintOutputMode::Json),
        (
            Some(OutputFormat::Text),
            AppMode::Print,
            PrintOutputMode::Text,
        ),
        (
            Some(OutputFormat::Json),
            AppMode::Json,
            PrintOutputMode::JsonResult,
        ),
        (
            Some(OutputFormat::StreamJson),
            AppMode::Json,
            PrintOutputMode::Json,
        ),
    ] {
        let parsed = args_with(|args| {
            args.mode = Some(Mode::Json);
            args.output_format = format;
        });
        assert_eq!(resolve_app_mode(&parsed, true, true), app_mode);
        assert_eq!(to_print_output_mode(&parsed, app_mode), output_mode);
    }
    let schema = args_with(|args| args.json_schema = Some("{}".into()));
    assert_eq!(resolve_app_mode(&schema, true, true), AppMode::Print);
    assert_eq!(
        to_print_output_mode(&Args::default(), AppMode::Rpc),
        PrintOutputMode::Text
    );
}

/// TS: `if (!parsed.fork) return;` —— 显式空 `--fork ''` 不参与冲突校验。
#[test]
fn empty_fork_value_is_treated_as_absent() {
    let output = Output::capture();
    let parsed = args_with(|args| {
        args.fork = Some(String::new());
        args.session = Some("x".to_string());
    });
    assert_eq!(validate_fork_flags(&parsed, &output), Ok(()));
    assert_eq!(output.captured_stderr(), "");

    let parsed = args_with(|args| {
        args.fork = Some("source".to_string());
        args.session = Some("x".to_string());
    });
    let error = validate_fork_flags(&parsed, &output).expect_err("conflict must be rejected");
    assert_eq!(error.code, 1);
    assert!(
        output
            .captured_stderr()
            .contains("Error: --fork cannot be combined with --session")
    );
}
/// TS: `parsed.session ? "--session" : undefined` —— 显式空 `--session ''` 是假值，
/// 不参与 `--fork` / `--session-id` 的冲突校验（main.ts:299-336）。
#[test]
fn empty_session_value_is_falsy_for_conflict_validation() {
    let output = Output::capture();
    let parsed = args_with(|args| {
        args.fork = Some("source".to_string());
        args.session = Some(String::new());
    });
    assert_eq!(validate_fork_flags(&parsed, &output), Ok(()));
    assert_eq!(output.captured_stderr(), "");

    let parsed = args_with(|args| {
        args.session_id = Some("abc".to_string());
        args.session = Some(String::new());
    });
    assert_eq!(validate_session_id_flags(&parsed, &output), Ok(()));
    assert_eq!(output.captured_stderr(), "");

    // 非空串仍然是冲突。
    let parsed = args_with(|args| {
        args.session_id = Some("abc".to_string());
        args.session = Some("x".to_string());
    });
    let error = validate_session_id_flags(&parsed, &output).expect_err("conflict must be rejected");
    assert_eq!(error.code, 1);
    assert!(
        output
            .captured_stderr()
            .contains("Error: --session-id cannot be combined with --session")
    );
}

/// TS 的 `promptConfirm` 在回答后 `rl.close()` 暂停管道 stdin；`readPipedStdin` 只有在
/// 流尚未 EOF 时才能等到 `end`。EOF 判定用零超时 `poll(2)`：
/// - 写端仍打开、暂无数据 → 不是 EOF（之后的数据/EOF 仍会到达）；
/// - 写端已关闭但还有未读数据 → 不是 EOF（剩余数据仍要读）；
/// - 写端已关闭且没有未读数据 → EOF（`end` 不会再触发）。
#[cfg(unix)]
#[test]
fn stdin_eof_detection_matches_node_stream_end_semantics() {
    let mut fds = [0; 2];
    // SAFETY: `fds` 指向容量为 2 的有效数组。
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let (read_fd, write_fd) = (fds[0], fds[1]);

    // 写端打开、无数据：不是 EOF。
    assert!(!fd_reached_eof(read_fd));

    // 有未读数据（写端已关闭）：不是 EOF。
    let payload = b"hello\n";
    // SAFETY: 缓冲区与 fd 均有效。
    assert_eq!(
        unsafe { libc::write(write_fd, payload.as_ptr().cast(), payload.len()) },
        payload.len() as isize
    );
    // SAFETY: 关闭后不再使用该 fd。
    unsafe { libc::close(write_fd) };
    assert!(!fd_reached_eof(read_fd));

    // 读空所有数据后：EOF。
    let mut buffer = [0u8; 8];
    // SAFETY: 缓冲区与 fd 均有效。
    let read = unsafe { libc::read(read_fd, buffer.as_mut_ptr().cast(), buffer.len()) };
    assert_eq!(read, payload.len() as isize);
    assert!(fd_reached_eof(read_fd));

    // SAFETY: 关闭后不再使用该 fd。
    unsafe { libc::close(read_fd) };
}

/// 重定向自普通文件时 `poll(2)` 永远报告可读，EOF 必须用文件偏移判断。
#[cfg(unix)]
#[test]
fn stdin_eof_detection_handles_redirected_regular_files() {
    use std::os::fd::AsRawFd;

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("input.txt");
    std::fs::write(&path, b"y\nhello\n").expect("write input");
    let mut file = std::fs::File::open(&path).expect("open input");

    let mut answer = [0u8; 2];
    file.read_exact(&mut answer).expect("read answer");
    assert!(
        !fd_reached_eof(file.as_raw_fd()),
        "remaining bytes mean the stream is not at EOF"
    );

    let mut rest = Vec::new();
    file.read_to_end(&mut rest).expect("read rest");
    assert_eq!(rest, b"hello\n");
    assert!(
        fd_reached_eof(file.as_raw_fd()),
        "reading a regular file to its end is EOF"
    );
}

/// `cron` 设置（settings.json 里的未知键）能开启 cron 后台并读取 dir/interval。
#[test]
fn cron_settings_object_enables_startup_with_dir_and_interval() {
    let mut settings = Settings::default();
    settings.extra.insert(
        "cron".to_string(),
        serde_json::json!({
            "enabled": true,
            "dir": "/tmp/kiana-cron-test",
            "intervalSecs": 7,
        }),
    );
    let manager = SettingsManager::in_memory(settings);
    let (root, interval) =
        cron_startup_config_with_env(&manager, None).expect("cron enabled via settings");
    assert_eq!(root, PathBuf::from("/tmp/kiana-cron-test"));
    assert_eq!(interval, Duration::from_secs(7));
}

fn with_cron_env(value: Option<&str>, settings: Settings) -> Option<(PathBuf, Duration)> {
    cron_startup_config_with_env(&SettingsManager::in_memory(settings), value)
}

/// 显式 `cron: false` 必须压过环境变量：事故后禁用 cron 的配置不能被 shell 里
/// 残留的 `KIANA_CRON=1` 悄悄重新打开。
#[test]
fn explicit_settings_disable_overrides_the_environment() {
    let mut settings = Settings::default();
    settings
        .extra
        .insert("cron".to_string(), serde_json::Value::Bool(false));
    assert!(with_cron_env(Some("1"), settings).is_none());

    let mut settings = Settings::default();
    settings
        .extra
        .insert("cron".to_string(), serde_json::json!({ "enabled": false }));
    assert!(with_cron_env(Some("1"), settings).is_none());
}

/// settings 没有 cron 键时，环境变量仍然可以开启；显式 true 也可开启。
#[test]
fn environment_enables_cron_only_when_settings_say_nothing() {
    assert!(with_cron_env(Some("on"), Settings::default()).is_some());
    assert!(with_cron_env(Some("0"), Settings::default()).is_none());

    let mut settings = Settings::default();
    settings
        .extra
        .insert("cron".to_string(), serde_json::Value::Bool(true));
    assert!(with_cron_env(None, settings).is_some());
}

// ------------------------------------------------------------------
// MCP stdio 沙箱：权限模式 → SandboxPolicy
// ------------------------------------------------------------------

#[test]
fn read_only_permission_mode_maps_to_read_only_sandbox() {
    assert_eq!(
        mcp_sandbox_policy_for_mode(
            PermissionMode::ReadOnly,
            Path::new("/workspace/project"),
            &[],
        ),
        SandboxPolicy::read_only()
    );
}

#[test]
fn default_and_accept_edits_map_to_workspace_write_with_add_dirs() {
    let cwd = Path::new("/workspace/project");
    let add_dirs = [
        PathBuf::from("/workspace/shared"),
        PathBuf::from("/workspace/other"),
    ];
    for mode in [PermissionMode::Default, PermissionMode::AcceptEdits] {
        let policy = mcp_sandbox_policy_for_mode(mode, cwd, &add_dirs);
        assert_eq!(
            policy,
            SandboxPolicy::workspace_write_with_roots(vec![
                cwd.to_path_buf(),
                add_dirs[0].clone(),
                add_dirs[1].clone(),
            ])
        );
        assert_eq!(policy.writable_roots()[0], cwd);
        assert!(policy.writable_roots().contains(&add_dirs[0]));
    }
}

#[test]
fn bypass_permission_mode_maps_to_danger_full_access() {
    assert_eq!(
        mcp_sandbox_policy_for_mode(
            PermissionMode::BypassPermissions,
            Path::new("/workspace/project"),
            &[PathBuf::from("/workspace/shared")],
        ),
        SandboxPolicy::danger_full_access()
    );
}

#[test]
fn acp_mcp_sandbox_keeps_each_workspace_on_its_own_policy() {
    let workspace = tempfile::tempdir().unwrap();
    let first = workspace.path().join("first");
    let second = workspace.path().join("second");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
    let settings = SettingsManager::in_memory(Settings::default());
    let args = Args {
        permission_mode: Some(PermissionMode::BypassPermissions),
        ..Default::default()
    };

    for cwd in [first, second] {
        let sandbox = acp_mcp_sandbox(&args, &settings, cwd.to_str().unwrap());
        assert_eq!(sandbox.cwd(), cwd);
        assert!(sandbox.policy().requires_sandbox());
        assert_eq!(sandbox.policy().writable_roots(), &[cwd]);
    }
}

#[test]
fn explicit_sandbox_policy_env_wins_over_permission_mode() {
    let cwd = Path::new("/workspace/project");
    // 非空值：不安装，交给 SandboxManager::from_env。
    assert_eq!(
        resolve_mcp_sandbox_policy(
            PermissionMode::ReadOnly,
            cwd,
            &[],
            Some("workspace-write"),
            None
        ),
        None
    );
    // 空串/空白等价于未设置（kiana-sandbox 的既有语义）。
    assert_eq!(
        resolve_mcp_sandbox_policy(PermissionMode::ReadOnly, cwd, &[], Some("   "), None),
        Some(SandboxPolicy::read_only())
    );
}

#[test]
fn sandbox_none_disables_the_process_default() {
    for value in ["none", "off", "disabled", "false", "NONE"] {
        assert_eq!(
            resolve_mcp_sandbox_policy(
                PermissionMode::Default,
                Path::new("/workspace/project"),
                &[PathBuf::from("/workspace/shared")],
                None,
                Some(value),
            ),
            None,
            "KIANA_SANDBOX={value} must not install a manager"
        );
    }
}

/// 未受信仓库里的 `permissions.mode` 不能影响进程级 MCP 沙箱：`project_trusted`
/// 为 false 时 manager 必须忽略项目层（受信时才生效）。
#[test]
fn untrusted_project_permissions_do_not_loosen_mcp_sandbox() {
    let dir = tempfile::tempdir().expect("tempdir");
    let project = dir.path().join(".kiana");
    std::fs::create_dir_all(&project).expect("mkdir");
    std::fs::write(
        project.join("settings.json"),
        r#"{"permissions":{"mode":"bypass"}}"#,
    )
    .expect("write settings");
    let cwd = dir.path().to_string_lossy();
    let agent_dir = dir.path().join("agent").to_string_lossy().into_owned();
    let mode_for = |trusted: bool| {
        let manager = SettingsManager::create_with_options(
            cwd.as_ref(),
            &agent_dir,
            SettingsManagerCreateOptions {
                project_trusted: Some(trusted),
            },
        );
        let raw = manager.get_settings().raw("permissions");
        PermissionEngine::from_settings_and_flags(
            cwd.as_ref(),
            raw.as_ref(),
            &PermissionFlags::default(),
        )
        .map(|engine| engine.mode())
        .unwrap_or_default()
    };
    assert_eq!(mode_for(false), PermissionMode::Default);
    assert_eq!(mode_for(true), PermissionMode::BypassPermissions);
    assert_eq!(
        mcp_sandbox_policy_for_mode(mode_for(false), dir.path(), &[]),
        SandboxPolicy::workspace_write_with_roots(vec![dir.path().to_path_buf()])
    );
}

/// 有效模式来自 settings + CLI flags：`PermissionEngine::from_settings_and_flags`
/// 产出后才会进入沙箱策略映射（不复制权限规则）。
#[test]
fn settings_and_cli_flags_produce_the_effective_permission_mode() {
    let cwd = "/workspace/project";
    let settings = serde_json::json!({"mode": "read-only"});
    let flags = PermissionFlags::default();
    let engine = PermissionEngine::from_settings_and_flags(cwd, Some(&settings), &flags)
        .expect("settings permissions always create an engine");
    assert_eq!(engine.mode(), PermissionMode::ReadOnly);
    assert_eq!(
        resolve_mcp_sandbox_policy(engine.mode(), Path::new(cwd), &[], None, None),
        Some(SandboxPolicy::read_only())
    );

    // CLI `--permission-mode bypass` 覆盖 settings 的 read-only。
    let flags = PermissionFlags {
        mode: Some(PermissionMode::BypassPermissions),
        ..PermissionFlags::default()
    };
    let engine = PermissionEngine::from_settings_and_flags(cwd, Some(&settings), &flags)
        .expect("settings permissions always create an engine");
    assert_eq!(engine.mode(), PermissionMode::BypassPermissions);
}

#[tokio::test]
async fn cli_plan_startup_sets_session_state_distinct_from_read_only() {
    use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};

    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_owned()),
                agent_dir: Some(cwd.to_owned()),
                session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                settings_manager: Some(SettingsManager::in_memory(Settings::default())),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            let mode = session.settings_manager().get_planning_settings().plan_mode;
            assert_eq!(mode, PlanMode::Approval);

            let read_only = Args {
                permission_mode: Some(PermissionMode::ReadOnly),
                ..Default::default()
            };
            let start = should_start_in_plan_mode(&read_only, mode, false);
            apply_cli_permission_overrides(&session, &read_only, start);
            assert_eq!(session.permission_mode(), Some(PermissionMode::ReadOnly));
            assert_eq!(session.plan_state(), Default::default());

            let plan = parse_args(&["--permission-mode=plan".into(), "--plan".into()]);
            let start = should_start_in_plan_mode(&plan, mode, false);
            apply_cli_permission_overrides(&session, &plan, start);
            let state = session.plan_state();
            assert!(state.plan_mode);
            assert!(!state.approved);
            assert_eq!(session.permission_mode(), Some(PermissionMode::ReadOnly));
            apply_cli_permission_overrides(&session, &plan, start);
            assert_eq!(session.plan_state(), state);
            session.dispose();
        })
        .await;
}

#[test]
fn daemon_tokens_are_independent_256_bit_hex_values() {
    let token = generate_daemon_token().unwrap();
    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_ne!(token, generate_daemon_token().unwrap());
}
