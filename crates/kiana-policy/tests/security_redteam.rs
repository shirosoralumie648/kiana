//! Security regressions evaluate requests as data. They never run the shell commands.

#[path = "security_redteam/authorization.rs"]
mod authorization;
#[path = "security_redteam/passport.rs"]
mod passport;

use std::path::Path;

use kiana_policy::{
    PermissionEngine, PermissionFlags, PermissionMode, PermissionPolicy, PermissionRequest,
    PermissionRule, ReadOnlyShellConfig, ReadOnlyShellDecision, ReadOnlyShellDenyReason,
    RuleDecision, ShellAnalysisStatus, approval_rules, classify_read_only_shell,
};
use serde_json::json;

fn shell(workspace: &Path, tool: &str, command: &str) -> PermissionRequest {
    PermissionRequest::from_tool_call(tool, &json!({"command": command}), workspace)
}

#[test]
fn opaque_posix_constructs_cannot_reuse_allow_rules_or_session_approvals() {
    let workspace = tempfile::tempdir().unwrap();
    let engine = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Workspace, workspace.path())
            .with_rule(PermissionRule::tool("bash", RuleDecision::Allow)),
    );
    for command in [
        "trap 'printf marker' EXIT",
        "alias marker='printf marker'",
        "source ./fixtures/sample.sh",
        ". ./fixtures/sample.sh",
        "git -c color.ui=never status",
        "fd -x printf marker",
        "rg --pre printf needle src/",
        "find . -fprint ./list.txt",
        "cat <(printf marker)",
        "printf marker > >(cat)",
        "=printf marker",
        "cat =(printf marker)",
        "zmodload zsh/files",
    ] {
        let request = shell(workspace.path(), "bash", command);
        engine.record_session_allow(&request);
        assert!(!engine.evaluate(&request).is_allow(), "{command}");
        assert!(!engine.approval_can_persist(&request), "{command}");
    }
    assert!(
        engine
            .evaluate(&shell(workspace.path(), "bash", "printf marker"))
            .is_allow()
    );
}

#[test]
fn stdin_script_bodies_are_visible_to_deny_rules() {
    let workspace = tempfile::tempdir().unwrap();
    let engine = PermissionEngine::from_settings_and_flags(
        workspace.path(),
        Some(&json!({"mode": "workspace", "deny": ["Bash(printf:*)"]})),
        &PermissionFlags::default(),
    )
    .unwrap();
    for command in [
        "bash -s sample <<'INPUT'\nprintf marker\nINPUT",
        "sh -s sample <<'INPUT'\nprintf marker\nINPUT",
        "cat <<'INPUT' |\nprintf marker\nINPUT\nbash",
    ] {
        let request = shell(workspace.path(), "bash", command);
        assert!(engine.evaluate(&request).is_deny(), "{command}");
    }
    assert!(
        !engine
            .evaluate(&shell(
                workspace.path(),
                "bash",
                "cat <<'INPUT'\nprintf marker\nINPUT"
            ))
            .is_deny()
    );
}

#[test]
fn powershell_block_comments_and_statement_separators_preserve_deny_rules() {
    let workspace = tempfile::tempdir().unwrap();
    let engine = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Workspace, workspace.path()).with_rule(
            PermissionRule::CommandPrefix {
                tokens: vec!["Write-Output".into()],
                decision: RuleDecision::Deny,
                reason: None,
            },
        ),
    );
    for command in [
        "<# note #> Write-Output marker",
        "Get-ChildItem C:\\sample; Write-Output marker",
        "Get-ChildItem C:\\sample\rWrite-Output marker",
        "PWSH.EXE -Command 'Write-Output marker'",
        "Invoke-Expression 'Write-Output marker'",
        "iex 'Write-Output marker'",
        "& 'Write-Output' marker",
    ] {
        let request = shell(workspace.path(), "powershell", command);
        assert!(engine.evaluate(&request).is_deny(), "{command}");
    }
    let unclosed = shell(
        workspace.path(),
        "powershell",
        "<# note\nWrite-Output marker",
    );
    assert_eq!(
        unclosed.shell.as_ref().unwrap().status,
        ShellAnalysisStatus::Unknown
    );
    assert!(!engine.evaluate(&unclosed).is_allow());

    let no_rules = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::Default,
        workspace.path(),
    ));
    let request = shell(
        workspace.path(),
        "powershell",
        "<# note #> Get-Location\rFormat-Volume -WhatIf",
    );
    assert!(
        matches!(no_rules.evaluate(&request), kiana_policy::PermissionDecision::Deny { reason }
        if reason.contains("formatting a disk"))
    );
}

#[test]
fn credential_floor_sees_paths_in_file_options_and_precedes_all_approvals() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let credential = outside.path().join(".ENV.test");
    let path = credential.to_str().unwrap();
    let engine = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Workspace, workspace.path())
            .with_rule(PermissionRule::tool("bash", RuleDecision::Allow)),
    );
    for command in [
        format!("date --file='{path}'"),
        format!("date -f'{path}'"),
        format!("file --files-from='{path}'"),
        format!("wc --files0-from='{path}'"),
        format!("git diff -O'{path}'"),
        format!("grep -nf'{path}' sample.txt"),
        format!("rg --file='{path}'"),
        format!("rg --ignore-file='{path}' marker src/"),
    ] {
        let request = shell(workspace.path(), "bash", &command);
        assert!(request.read_paths.contains(&credential), "{command}");
        engine.record_session_allow(&request);
        assert!(engine.evaluate(&request).is_deny(), "{command}");
    }
    for (tool, command) in [
        ("bash", format!("find . -fprint '{path}'")),
        ("powershell", format!("GIT.EXE diff -O'{path}'")),
    ] {
        let request = shell(workspace.path(), tool, &command);
        assert!(
            request
                .paths
                .iter()
                .chain(&request.read_paths)
                .any(|target| target == &credential),
            "{command}"
        );
        assert!(engine.evaluate(&request).is_deny(), "{command}");
    }
    let direct =
        PermissionRequest::from_tool_call("read", &json!({"path": path}), workspace.path());
    assert!(engine.evaluate(&direct).is_deny());
    let bypass = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::BypassPermissions,
        workspace.path(),
    ));
    assert!(bypass.evaluate(&direct).is_allow());
}

#[test]
fn shell_domain_denials_accept_bare_hosts_uppercase_and_ipv6() {
    let workspace = tempfile::tempdir().unwrap();
    let engine = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Workspace, workspace.path()).with_rules([
            PermissionRule::domain("BLOCKED.INVALID", RuleDecision::Deny),
            PermissionRule::domain("2001:db8::1", RuleDecision::Deny),
        ]),
    );
    for (tool, command) in [
        ("bash", "curl Blocked.Invalid"),
        ("bash", "curl HTTP://BLOCKED.INVALID/a"),
        ("bash", "curl --url=https://BLOCKED.INVALID/a"),
        ("bash", "curl --url 'HTTP://[2001:db8::1]:80/a'"),
        ("bash", "wget BLOCKED.INVALID/a"),
        (
            "powershell",
            "Invoke-WebRequest -Uri 'HTTPS://BLOCKED.INVALID/a'",
        ),
    ] {
        let request = shell(workspace.path(), tool, command);
        assert!(!request.hosts.is_empty(), "{command}");
        assert!(engine.evaluate(&request).is_deny(), "{command}");
    }
    assert!(
        !engine
            .evaluate(&shell(workspace.path(), "bash", "curl allowed.invalid"))
            .is_deny()
    );
}

#[test]
fn read_only_uses_typed_operands_and_safe_options() {
    let workspace = tempfile::tempdir().unwrap();
    let engine = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::ReadOnly,
        workspace.path(),
    ));
    for command in [
        "grep '/api/v1' src/",
        "GREP.EXE -n '/api/v1' src/",
        "rg --glob='/src/**' '/api/v1' src/",
        "find . -path '/foo'",
        "git branch --contains main",
    ] {
        assert!(
            engine
                .evaluate(&shell(workspace.path(), "bash", command))
                .is_allow(),
            "{command}"
        );
    }
    assert!(
        engine
            .evaluate(&shell(workspace.path(), "bash", "date 01010000"))
            .is_deny()
    );
    assert_eq!(
        classify_read_only_shell(
            r"'C:\Tools\FILE.EXE' --compile",
            &ReadOnlyShellConfig::default()
        ),
        ReadOnlyShellDecision::Deny(ReadOnlyShellDenyReason::NonReadonlySubcommand),
    );
}

#[test]
fn inline_script_approval_persists_an_exact_argv_rule() {
    let workspace = tempfile::tempdir().unwrap();
    let request = shell(workspace.path(), "bash", "python3 -c 'print(1)'");
    let rules = approval_rules(&request);
    assert!(
        matches!(rules.as_slice(), [PermissionRule::Approved { rule, .. }]
        if matches!(rule.as_ref(), PermissionRule::ExactArgv { .. }))
    );
    let settings = json!({"mode": "default", "rules": rules.iter().map(PermissionRule::to_settings_value).collect::<Vec<_>>()});
    let engine = PermissionEngine::from_settings_and_flags(
        workspace.path(),
        Some(&settings),
        &PermissionFlags::default(),
    )
    .unwrap();
    assert!(engine.evaluate(&request).is_allow());
    let other = shell(workspace.path(), "bash", "python3 -c 'print(2)'");
    assert!(engine.evaluate(&other).is_ask());
}
