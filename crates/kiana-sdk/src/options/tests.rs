//! Tests for SDK launch arguments, configuration validation, and safe defaults.

use super::*;
use crate::permission::PermissionPromptOutcomeExt;
use crate::{CiExitCode, SdkError, ToolCallOutput};
use serde_json::json;

const STREAM_ARGS: [&str; 5] = [
    "--print",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
];

#[test]
fn default_enforces_safe_read_only_baseline() {
    let options = KianaOptions::default();
    assert_eq!(options.permission_mode, Some(PermissionMode::ReadOnly));
    assert_eq!(options.startup_timeout, Duration::from_secs(5));
    assert_eq!(options.graceful_shutdown_timeout, Duration::from_secs(5));
    assert_eq!(options.termination_timeout, Duration::from_secs(2));
    options.validate().unwrap();

    let (command, permission_handler) = options.into_command();
    assert_eq!(command.as_std().get_program(), "kiana");
    assert!(
        command.as_std().get_args().eq(STREAM_ARGS
            .into_iter()
            .chain(["--permission-mode", "read-only"]))
    );
    assert!(permission_handler.is_none());
}

#[test]
fn inherit_cli_permission_mode_omits_default_permission_flag() {
    let (command, _) = KianaOptions::new()
        .inherit_cli_permission_mode()
        .into_command();
    assert!(command.as_std().get_args().eq(STREAM_ARGS));
}

#[test]
fn capabilities_config_maps_to_least_privilege_modes_and_never_bypasses() {
    let read_only = KianaOptions::new().capabilities(CapabilitiesConfig::read_only());
    assert_eq!(read_only.permission_mode, Some(PermissionMode::ReadOnly));
    assert_eq!(read_only.sandbox, Some(SandboxMode::ReadOnly));
    assert!(read_only.permission_deny.contains(&"tool:web_fetch".into()));
    assert!(
        read_only
            .permission_deny
            .contains(&"tool:web_search".into())
    );
    read_only.validate().unwrap();

    let write = KianaOptions::new().capabilities(CapabilitiesConfig::workspace_write());
    assert_eq!(write.permission_mode, Some(PermissionMode::AcceptEdits));
    assert_eq!(write.sandbox, Some(SandboxMode::WorkspaceWrite));
    write.validate().unwrap();

    let exec = KianaOptions::new()
        .capabilities(CapabilitiesConfig::workspace_execute().with_network(true));
    assert_eq!(exec.permission_mode, Some(PermissionMode::Workspace));
    assert_eq!(exec.sandbox, Some(SandboxMode::WorkspaceWrite));
    assert!(!exec.permission_deny.contains(&"tool:web_fetch".into()));
    exec.validate().unwrap();
}

#[test]
fn session_modes_use_headless_cli_arguments() {
    for (mode, expected) in [
        (
            SessionMode::Resume("existing path".into()),
            vec![
                "--session",
                "existing path",
                "--permission-mode",
                "read-only",
            ],
        ),
        (
            SessionMode::Fork("existing ID".into()),
            vec!["--fork", "existing ID", "--permission-mode", "read-only"],
        ),
        (
            SessionMode::Continue,
            vec!["--continue", "--permission-mode", "read-only"],
        ),
        (
            SessionMode::NoSession,
            vec!["--no-session", "--permission-mode", "read-only"],
        ),
        (
            SessionMode::Ephemeral,
            vec!["--ephemeral", "--permission-mode", "read-only"],
        ),
    ] {
        let (command, _) = KianaOptions {
            session: Some(mode),
            ..KianaOptions::default()
        }
        .into_command();
        assert!(
            command
                .as_std()
                .get_args()
                .eq(STREAM_ARGS.into_iter().chain(expected))
        );
    }
}

#[test]
fn common_options_are_forwarded_as_argv() {
    let options = KianaOptions::new()
        .provider("anthropic")
        .session_id("selected ID")
        .session_dir("directory with spaces")
        .max_turns(5)
        .max_tokens(100)
        .max_cost_usd(0.25)
        .max_wall_clock(Duration::from_secs(2))
        .sandbox(SandboxMode::WorkspaceWrite)
        .permission_mode(PermissionMode::AcceptEdits)
        .allow("read")
        .allow("Edit(src/)")
        .deny("bash(curl *)")
        .ask("write")
        .add_dir("/tmp/extra")
        .tools(["read", "edit"])
        .exclude_tools(["bash"])
        .no_mcp(true)
        .no_extensions(true)
        .system_prompt("prompt with spaces")
        .append_system_prompt("first")
        .append_system_prompt("second")
        .thinking(ThinkingLevel::Off)
        .offline(true)
        .extra_arg("--thinking")
        .extra_arg("high");
    options.validate().unwrap();
    let (command, _) = options.into_command();
    let expected = [
        "--provider",
        "anthropic",
        "--session-id",
        "selected ID",
        "--session-dir",
        "directory with spaces",
        "--max-turns",
        "5",
        "--max-tokens",
        "100",
        "--max-cost-usd",
        "0.25",
        "--max-wall-clock-ms",
        "2000",
        "--tools",
        "read,edit",
        "--exclude-tools",
        "bash",
        "--sandbox",
        "workspace-write",
        "--permission-mode",
        "accept-edits",
        "--system-prompt",
        "prompt with spaces",
        "--thinking",
        "off",
        "--allow=read",
        "--allow=Edit(src/)",
        "--deny=bash(curl *)",
        "--ask=write",
        "--add-dir",
        "/tmp/extra",
        "--append-system-prompt",
        "first",
        "--append-system-prompt",
        "second",
        "--no-mcp",
        "--no-extensions",
        "--offline",
        "--thinking",
        "high",
    ];
    assert!(
        command
            .as_std()
            .get_args()
            .eq(STREAM_ARGS.into_iter().chain(expected))
    );
}

#[test]
fn explicit_approvals_add_only_the_requested_cli_flags() {
    for (options, expected) in [
        (
            KianaOptions::new()
                .permission_mode(PermissionMode::Workspace)
                .auto_approve_ask(true),
            vec!["--permission-mode", "workspace", "--yes"],
        ),
        (
            KianaOptions::new().trust_project(true),
            vec!["--permission-mode", "read-only", "--approve"],
        ),
        (
            KianaOptions::new()
                .permission_mode(PermissionMode::Workspace)
                .auto_approve_ask(true)
                .trust_project(false)
                .deny("bash"),
            vec![
                "--permission-mode",
                "workspace",
                "--deny=bash",
                "--yes",
                "--no-approve",
            ],
        ),
    ] {
        options.validate().unwrap();
        let (command, _) = options.into_command();
        assert!(
            command
                .as_std()
                .get_args()
                .eq(STREAM_ARGS.into_iter().chain(expected))
        );
    }
}

#[test]
fn validate_catches_conflicting_or_invalid_options_before_spawn() {
    let cases = [
        KianaOptions::new().executable(""),
        KianaOptions::new().no_tools(true).tools(["read"]),
        KianaOptions::new().no_tools(true).exclude_tools(["bash"]),
        KianaOptions::new()
            .tools(["read", "edit"])
            .exclude_tools(["edit"]),
        KianaOptions::new().max_turns(0),
        KianaOptions::new().max_tokens(0),
        KianaOptions::new().max_cost_usd(-1.0),
        KianaOptions::new().max_cost_usd(f64::NAN),
        KianaOptions::new().max_cost_usd(f64::INFINITY),
        KianaOptions::new()
            .session(SessionMode::Continue)
            .session_id("abc"),
        KianaOptions::new()
            .session(SessionMode::Resume("prev".into()))
            .session_id("abc"),
        KianaOptions::new()
            .session(SessionMode::NoSession)
            .session_id("abc"),
        KianaOptions::new().session_id("   "),
        KianaOptions::new().sandbox(SandboxMode::DangerFullAccess),
        KianaOptions::new().auto_approve_ask(true),
        KianaOptions::new()
            .permission_mode(PermissionMode::BypassPermissions)
            .on_permission_sync(|_, _| Ok(PermissionPromptOutcome::allow())),
        KianaOptions::new().json_schema(json!("not-an-object")),
        KianaOptions::new().on_tool_sync("", "empty", json!({"type": "object"}), |_, _| {
            Ok(ToolCallOutput::text("ok"))
        }),
        KianaOptions::new()
            .on_tool_sync("dup", "first", json!({"type": "object"}), |_, _| {
                Ok(ToolCallOutput::text("1"))
            })
            .on_tool_sync("dup", "second", json!({"type": "object"}), |_, _| {
                Ok(ToolCallOutput::text("2"))
            }),
    ];

    for (index, options) in cases.into_iter().enumerate() {
        let error = options
            .validate()
            .expect_err(&format!("case {index} should fail validation"));
        assert!(
            matches!(error, SdkError::InvalidConfig { .. }),
            "case {index} returned {error:?}"
        );
        assert_eq!(error.ci_exit_code(), Some(CiExitCode::UsageOrConfigError));
    }
}

#[test]
fn options_clone_shares_the_handler_and_debug_redacts_sensitive_inputs() {
    let options = KianaOptions::new()
        .executable("custom-kiana")
        .cwd("project")
        .model("example-model")
        .env("CUSTOM_CREDENTIAL", "secret-env-value")
        .json_schema(json!({"description": "secret-schema-value"}))
        .system_prompt("secret-system-prompt")
        .append_system_prompt("secret-appended-prompt")
        .extra_arg("--api-key=secret-extra-arg")
        .on_permission_sync(|_, _| Ok(PermissionPromptOutcome::allow()))
        .graceful_shutdown_timeout(Duration::from_millis(500))
        .termination_timeout(Duration::from_millis(200));
    let cloned = options.clone();
    let debug = format!("{cloned:?}");
    assert!(debug.contains("CUSTOM_CREDENTIAL"));
    assert!(debug.contains("<redacted>"));
    assert!(debug.contains("example-model"));
    assert!(!debug.contains("secret-"));
    assert_eq!(cloned.graceful_shutdown_timeout, Duration::from_millis(500));
    assert_eq!(cloned.termination_timeout, Duration::from_millis(200));
    assert!(Arc::ptr_eq(
        cloned.permission_handler.as_ref().unwrap(),
        options.permission_handler.as_ref().unwrap(),
    ));

    let (command, _) = cloned.into_command();
    let command = command.as_std();
    assert_eq!(command.get_program(), "custom-kiana");
    assert_eq!(
        command.get_current_dir(),
        Some(std::path::Path::new("project"))
    );
    assert!(command.get_envs().any(|(key, value)| {
        key == "CUSTOM_CREDENTIAL" && value == Some(std::ffi::OsStr::new("secret-env-value"))
    }));
}

#[test]
fn positive_sub_millisecond_wall_clock_budget_rounds_up() {
    let options = KianaOptions::new().max_wall_clock(Duration::from_nanos(1));
    assert_eq!(options.max_wall_clock_ms, Some(1));
}

#[test]
fn unsupported_capability_and_session_presets_are_rejected() {
    for caps in [
        CapabilitiesConfig {
            read_workspace: false,
            ..Default::default()
        },
        CapabilitiesConfig::read_only().with_execute(true),
    ] {
        assert!(KianaOptions::new().capabilities(caps).validate().is_err());
    }
    for mode in [
        SessionMode::Resume(String::new()),
        SessionMode::Fork(" ".to_owned()),
    ] {
        let options = KianaOptions {
            session: Some(mode),
            ..Default::default()
        };
        assert!(options.validate().is_err());
    }
}
