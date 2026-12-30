use std::path::PathBuf;

use serde_json::Value;

use crate::approval::{ApprovalDecision, ApprovalScope};
use crate::mode::PermissionMode;
use crate::request::{ActionKind, PermissionRequest};

use super::rule_matching::tool_matches;
use super::rule_settings::rule_from_settings_value_with_diagnostics;
use super::{
    PermissionDecision, PermissionEngine, PermissionFlags, PermissionPolicy, PermissionRule,
    RuleDecision, parse_cli_rule,
};

/// 供兼容性单测读取设置规则本身。
fn rule_from_settings_value(value: &Value) -> Option<PermissionRule> {
    rule_from_settings_value_with_diagnostics(value, None, "").rule
}

#[test]
fn session_network_grants_do_not_replace_other_approvals() {
    let cwd = std::env::temp_dir();
    let make = |data| {
        PermissionEngine::from_settings_and_flags(&cwd, Some(&data), &PermissionFlags::default())
            .unwrap()
    };
    let engine = make(serde_json::json!({"mode":"workspace"}));
    let command = |value: &str| {
        PermissionRequest::from_tool_call("bash", &serde_json::json!({"command": value}), &cwd)
    };
    let get = command("curl -s --max-time 3 http://127.0.0.1:8080/test");
    assert!(get.simple_shell_network(), "{get:?}");
    assert!(engine.evaluate(&get).is_ask());
    engine.record_shell_network(&cwd);
    assert!(matches!(
        engine.evaluate(&get),
        PermissionDecision::Allow { .. }
    ));
    assert!(!engine.shell_network_allowed(&cwd.join("child")));
    for other in [
        "curl https://example.org && rm x",
        "curl https://example.org > other.txt",
    ] {
        assert!(!command(other).simple_shell_network(), "{other}");
    }
    for rule in ["ask", "deny"] {
        let engine = make(serde_json::json!({"mode":"workspace",(rule):["bash"]}));
        engine.record_shell_network(&cwd);
        assert!(!matches!(
            engine.evaluate(&get),
            PermissionDecision::Allow { .. }
        ));
    }
    engine.set_mode(PermissionMode::Default);
    assert!(!engine.shell_network_allowed(&cwd));
}

#[test]
fn tool_patterns_match_end_wildcards() {
    assert!(tool_matches("*", "bash"));
    assert!(tool_matches("mcp__*", "mcp__docs__search"));
    assert!(tool_matches("*__search", "mcp__docs__search"));
    assert!(tool_matches("bash", "bash"));
    assert!(!tool_matches("bash", "bash2"));
}

#[test]
fn leading_assignments_require_explicit_permission() {
    let root = tempfile::tempdir().unwrap();
    let rule = PermissionRule::command(vec!["git".into(), "status".into()], RuleDecision::Allow);
    let engine = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Workspace, root.path()).with_rule(rule.clone()),
    );
    for name in [
        "PATH",
        "LD_PRELOAD",
        "DYLD_LIBRARY_PATH",
        "GIT_CONFIG_COUNT",
        "NODE_OPTIONS",
        "PYTHONPATH",
        "BASH_ENV",
        "ENV",
        "ZDOTDIR",
        "IFS",
        "RUSTFLAGS",
        "CARGO_HOME",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "UNRECOGNIZED",
    ] {
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command":format!("{name}=x git status")}),
            root.path(),
        );
        assert!(!rule.matches(&request), "{name}");
        assert!(
            !matches!(engine.evaluate(&request), PermissionDecision::Allow { .. }),
            "{name}"
        );
    }
}

#[test]
fn command_prefix_requires_simple_command() {
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "git status; rm -rf /"}),
        "/workspace",
    );
    let rule = PermissionRule::command(
        vec!["git".to_string(), "status".to_string()],
        RuleDecision::Allow,
    );
    assert!(!rule.matches(&request));
}

#[test]
fn allow_prefix_rule_requires_exact_relative_command_paths() {
    let allow = PermissionRule::command(
        vec!["git".to_string(), "status".to_string()],
        RuleDecision::Allow,
    );
    for command in ["./git status", "sub/git status"] {
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({ "command": command }),
            "/workspace",
        );
        assert!(!allow.matches(&request), "{command} 不应命中 git 规则");
    }
    for command in ["git status", "/usr/bin/git status"] {
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({ "command": command }),
            "/workspace",
        );
        assert!(allow.matches(&request), "{command} 应命中 git 规则");
    }
    // 不受信任目录里的同名程序不能借用 Allow 规则。
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({ "command": "/tmp/evil/git status" }),
        "/workspace",
    );
    assert!(!allow.matches(&request));
}

#[test]
fn command_prefix_sees_through_wrappers_and_absolute_paths() {
    let ask = PermissionRule::command(vec!["rm".to_string()], RuleDecision::Ask);
    for command in [
        "sudo rm -rf ~/Documents",
        "/bin/rm -rf ~/Documents",
        "env rm -rf ~/Documents",
        "timeout 5 rm -rf ~/Documents",
    ] {
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({ "command": command }),
            "/workspace",
        );
        assert!(ask.matches(&request), "{command} 应命中 rm 规则");
    }
}

#[test]
fn ask_prefix_rule_applies_to_compound_commands() {
    let ask = PermissionRule::command(vec!["rm".to_string()], RuleDecision::Ask);
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "echo hi; rm -rf ~/Documents"}),
        "/workspace",
    );
    assert!(!request.simple_command);
    assert!(ask.matches(&request), "复合命令里的 rm 仍应触发 Ask 规则");
}

#[test]
fn ask_prefix_rule_sees_shell_c_and_substitutions() {
    let ask = PermissionRule::command(vec!["rm".to_string()], RuleDecision::Ask);
    for command in [
        r#"bash -c "rm -rf ~/Documents""#,
        r#"sh -c 'rm -rf ~/Documents'"#,
        "echo $(rm -rf ~/Documents)",
        "echo `rm -rf ~/Documents`",
    ] {
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({ "command": command }),
            "/workspace",
        );
        assert!(ask.matches(&request), "{command} 应命中 rm 规则");
    }
}

#[test]
fn allow_prefix_rule_does_not_match_privileged_variants() {
    let allow = PermissionRule::command(
        vec!["npm".to_string(), "test".to_string()],
        RuleDecision::Allow,
    );
    let plain = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "npm test"}),
        "/workspace",
    );
    assert!(allow.matches(&plain));

    for command in ["sudo npm test", "env npm test"] {
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({ "command": command }),
            "/workspace",
        );
        assert!(
            !allow.matches(&request),
            "{command} 不应命中未提权的 Allow 规则"
        );
    }
}

#[cfg(not(windows))]
#[test]
fn command_name_match_is_case_sensitive_on_unix() {
    let allow = PermissionRule::command(
        vec!["git".to_string(), "status".to_string()],
        RuleDecision::Allow,
    );
    for command in ["./GIT status", "./Git status"] {
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({ "command": command }),
            "/workspace",
        );
        assert!(
            !allow.matches(&request),
            "Unix 上的命令名区分大小写：{command}"
        );
    }
}

#[test]
fn deny_prefix_rule_matches_the_wrapper_itself() {
    let deny = PermissionRule::command(vec!["sudo".to_string()], RuleDecision::Deny);
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "sudo rm -rf /tmp/foo"}),
        "/workspace",
    );
    assert!(deny.matches(&request));
}

#[test]
fn allow_path_rule_rejects_incomplete_analysis() {
    let mut command = "echo x > /root/.bashrc".to_string();
    for _ in 0..40 {
        command = format!("echo $({command})");
    }
    let command = format!("touch /workspace/ok && {command}");
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({ "command": command }),
        "/workspace",
    );
    assert!(request.analysis_incomplete);
    let rule = PermissionRule::path("/workspace", RuleDecision::Allow);
    assert!(
        !rule.matches(&request),
        "分析不完整时路径集合不可信，Allow 规则必须失效"
    );
}

#[test]
fn accept_edits_asks_before_writing_protected_subpaths() {
    let engine = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::AcceptEdits,
        "/workspace",
    ));
    for path in [".git/hooks/pre-commit", ".kiana/settings.json"] {
        let request = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({ "path": format!("/workspace/{path}") }),
            "/workspace",
        );
        assert!(
            engine.evaluate(&request).is_ask(),
            "{path} 不能被 accept-edits 自动放行"
        );
    }
    let normal = PermissionRequest::from_tool_call(
        "write",
        &serde_json::json!({ "path": "/workspace/src/lib.rs" }),
        "/workspace",
    );
    assert!(engine.evaluate(&normal).is_allow());
}

#[cfg(unix)]
#[test]
fn accept_edits_protected_subpath_via_symlink() {
    let workspace = tempfile::TempDir::new().expect("workspace");
    std::fs::create_dir_all(workspace.path().join(".git/hooks")).expect("git dir");
    std::os::unix::fs::symlink(".git", workspace.path().join("link")).expect("symlink");

    let engine = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::AcceptEdits,
        workspace.path().to_path_buf(),
    ));
    let request = PermissionRequest::from_tool_call(
        "write",
        &serde_json::json!({ "path": workspace.path().join("link/hooks/pre-commit").to_string_lossy() }),
        workspace.path().to_path_buf(),
    );
    assert!(
        engine.evaluate(&request).is_ask(),
        "指向 .git 的符号链接不能被 accept-edits 自动放行"
    );
}

#[cfg(unix)]
#[test]
fn empty_path_prefix_is_rejected_and_never_matches_everything() {
    assert!(parse_cli_rule("path:", RuleDecision::Allow).is_none());
    assert!(parse_cli_rule("path:   ", RuleDecision::Deny).is_none());
    let rule = PermissionRule::PathPrefix {
        prefix: PathBuf::new(),
        actions: None,
        decision: RuleDecision::Allow,
        reason: None,
    };
    let request = PermissionRequest::from_tool_call(
        "write",
        &serde_json::json!({ "path": "/etc/passwd" }),
        "/workspace",
    );
    assert!(!rule.matches(&request), "空前缀的 Allow 不能匹配一切");
}

#[test]
fn tilde_path_rules_are_expanded_against_the_workspace_root() {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let engine =
        PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, "/workspace"));
    let rule = parse_cli_rule("path:~/secrets", RuleDecision::Deny).expect("rule");
    engine.add_rules([rule]);
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({
            "command": format!("cat {}/secrets/key", home.display())
        }),
        "/workspace",
    );
    assert!(
        engine.evaluate(&request).is_deny(),
        "`~` 规则必须按 HOME 展开后匹配读取路径"
    );
}

#[test]
fn find_roots_after_option_terminator_are_checked_against_path_rules() {
    let engine =
        PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, "/workspace"));
    let rule = parse_cli_rule("path:/workspace/secret", RuleDecision::Deny).expect("rule");
    engine.add_rules([rule]);
    let delete = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({ "command": "find -- secret -delete" }),
        "/workspace",
    );
    assert!(
        delete.paths.iter().any(|path| path.ends_with("secret")),
        "{:?}",
        delete.paths
    );
    assert!(
        engine.evaluate(&delete).is_deny(),
        "`find -- secret -delete` 的根操作数必须命中 Deny 路径规则"
    );
    let read = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({ "command": "find -- secret -name x" }),
        "/workspace",
    );
    assert!(
        engine.evaluate(&read).is_deny(),
        "`find -- secret -name x` 的根操作数必须按读取路径命中 Deny 路径规则"
    );
    let workspace = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::Workspace,
        "/workspace",
    ));
    assert!(
        workspace.evaluate(&delete).is_ask(),
        "workspace 模式下 `find -- secret -delete` 必须询问"
    );
}

#[test]
fn configuration_disables_only_recognizes_explicit_off() {
    assert!(PermissionEngine::configuration_disables(
        "/workspace",
        Some(&serde_json::json!({"mode": "off"}))
    ));
    assert!(!PermissionEngine::configuration_disables(
        "/workspace",
        Some(&serde_json::json!({"mode": "read-only"}))
    ));
    assert!(!PermissionEngine::configuration_disables(
        "/workspace",
        Some(&serde_json::json!({"rules": []}))
    ));
}

#[test]
fn approval_path_rule_is_scoped_to_the_approved_action() {
    let rule = PermissionRule::PathPrefix {
        prefix: PathBuf::from("/workspace"),
        actions: Some(vec![ActionKind::Write]),
        decision: RuleDecision::Allow,
        reason: None,
    };
    let write = PermissionRequest::from_tool_call(
        "write",
        &serde_json::json!({ "path": "/workspace/notes.txt" }),
        "/workspace",
    );
    assert!(rule.matches(&write), "审批时的动作必须命中");
    let shell = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({ "command": "cat /workspace/notes.txt" }),
        "/workspace",
    );
    assert!(
        !rule.matches(&shell),
        "单文件写审批不能变成 shell 对该路径的通行证"
    );
}

#[test]
fn malformed_rule_actions_do_not_widen_the_rule() {
    let rule = rule_from_settings_value(&serde_json::json!({
        "path": "/workspace",
        "decision": "allow",
        "actions": "write"
    }))
    .expect("rule parses");
    let write = PermissionRequest::from_tool_call(
        "write",
        &serde_json::json!({ "path": "/workspace/notes.txt" }),
        "/workspace",
    );
    assert!(
        !rule.matches(&write),
        "无法识别的 actions 必须让规则不匹配任何动作，而不是匹配全部"
    );
}

#[test]
fn write_allow_rules_cannot_bypass_the_protected_subdirectory_guard() {
    let engine = PermissionEngine::new(PermissionPolicy {
        mode: PermissionMode::Default,
        workspace_roots: vec![PathBuf::from("/workspace")],
        rules: vec![PermissionRule::tool("write", RuleDecision::Allow)],
    });
    let protected = PermissionRequest::from_tool_call(
        "write",
        &serde_json::json!({ "path": "/workspace/.git/hooks/pre-commit" }),
        "/workspace",
    );
    assert!(
        engine.evaluate(&protected).is_ask(),
        "Allow 规则不能放行 .git/.kiana 的写入"
    );
    let normal = PermissionRequest::from_tool_call(
        "write",
        &serde_json::json!({ "path": "/workspace/src/lib.rs" }),
        "/workspace",
    );
    assert!(engine.evaluate(&normal).is_allow());
}

#[test]
fn malformed_permissions_object_does_not_disable_the_engine() {
    let malformed = serde_json::json!(5);
    assert!(
        !PermissionEngine::configuration_disables("/workspace", Some(&malformed)),
        "形状错误不能被当成 mode: off"
    );
    let engine = PermissionEngine::from_settings_and_flags(
        "/workspace",
        Some(&malformed),
        &PermissionFlags::default(),
    )
    .expect("engine should stay enabled");
    let write = PermissionRequest::from_tool_call(
        "write",
        &serde_json::json!({ "path": "/workspace/notes.txt" }),
        "/workspace",
    );
    assert!(engine.evaluate(&write).is_ask(), "default 模式必须逐次批准");
}

#[test]
fn cli_path_rules_with_spaces_stay_paths() {
    for spec in [
        r"C:\Users\me\Private Files",
        "/opt/My Apps",
        "./build cache",
        ".git",
        r"\\server\share\dir name",
    ] {
        let rule = parse_cli_rule(spec, RuleDecision::Deny).expect("rule parses");
        assert!(
            matches!(rule, PermissionRule::PathPrefix { .. }),
            "{spec} 必须是 PathPrefix"
        );
    }
    // 普通命令仍然按前缀规则处理。
    let rule = parse_cli_rule("git status", RuleDecision::Deny).expect("rule parses");
    assert!(matches!(rule, PermissionRule::CommandPrefix { .. }));
}

#[cfg(unix)]
#[test]
fn deny_path_rule_resolves_symlink_targets() {
    let workspace = tempfile::TempDir::new().expect("workspace");
    let secret = tempfile::TempDir::new().expect("secret");
    let link = workspace.path().join("link");
    std::os::unix::fs::symlink(secret.path(), &link).expect("symlink");
    std::fs::write(secret.path().join("shadow"), "secret").expect("write");

    let deny = PermissionRule::path(secret.path(), RuleDecision::Deny);
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({ "command": format!("cat {}/shadow", link.display()) }),
        workspace.path(),
    );
    assert!(deny.matches(&request), "符号链接指向 Deny 目录必须命中");
}

#[test]
fn deny_path_rule_sees_read_and_incomplete_analysis() {
    let deny = PermissionRule::path("/etc", RuleDecision::Deny);
    let read = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "cat /etc/shadow"}),
        "/workspace",
    );
    assert!(deny.matches(&read), "读取路径也要命中 Deny");

    // `cd` 之后的相对写入无法按会话 cwd 解析：分析不完整时 Deny 必须命中。
    let changed_directory = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "cd /etc && echo key >> shadow"}),
        "/workspace",
    );
    assert!(deny.matches(&changed_directory));
}

#[test]
fn allow_path_rule_ignores_read_only_paths() {
    let allow = PermissionRule::path("/workspace", RuleDecision::Allow);
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "touch /workspace/ok && cat /etc/shadow"}),
        "/workspace",
    );
    assert!(
        allow.matches(&request),
        "读取区外文件不应阻止工作区写入的 Allow"
    );
}

#[test]
fn allow_path_rule_requires_every_path_inside() {
    let rule = PermissionRule::path("/workspace", RuleDecision::Allow);
    let inside = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "touch /workspace/ok"}),
        "/workspace",
    );
    assert!(rule.matches(&inside));

    let mixed = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "touch /workspace/ok && echo x > /root/.bashrc"}),
        "/workspace",
    );
    assert!(
        !rule.matches(&mixed),
        "Allow 路径规则不能在存在外部写入路径时整条放行"
    );
}

#[test]
fn settings_mode_controls_base_decision() {
    let cwd = std::env::temp_dir();
    let write = PermissionRequest::from_tool_call(
        "write",
        &serde_json::json!({"path": cwd.join("a.txt")}),
        &cwd,
    );
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&serde_json::json!({"mode": "read-only"})),
        &PermissionFlags::default(),
    )
    .expect("settings enable the engine");
    assert!(engine.evaluate(&write).is_deny());

    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&serde_json::json!({"mode": "accept-edits"})),
        &PermissionFlags::default(),
    )
    .expect("settings enable the engine");
    assert!(engine.evaluate(&write).is_allow());
}

#[test]
fn settings_without_mode_keep_workspace_baseline() {
    let cwd = tempfile::tempdir().expect("workspace");
    let settings = serde_json::json!({"permissions": {"deny": ["Bash(rm:*)"]}});
    let engine = PermissionEngine::from_settings_and_flags(
        cwd.path(),
        settings.get("permissions"),
        &PermissionFlags::default(),
    )
    .expect("permission rules enable the engine");
    assert_eq!(engine.mode(), PermissionMode::Workspace);
    let request = |command| {
        PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": command}),
            cwd.path(),
        )
    };
    assert!(engine.evaluate(&request("echo hi")).is_allow());
    assert!(engine.evaluate(&request("rm sample.txt")).is_deny());

    let explicit_default = serde_json::json!({
        "mode": "default",
        "deny": ["Bash(rm:*)"],
    });
    let engine = PermissionEngine::from_settings_and_flags(
        cwd.path(),
        Some(&explicit_default),
        &PermissionFlags::default(),
    )
    .expect("explicit default mode enables the engine");
    assert_eq!(engine.mode(), PermissionMode::Default);
    assert!(engine.evaluate(&request("echo hi")).is_ask());
}

#[test]
fn settings_off_disables_the_engine_unless_a_flag_sets_a_mode() {
    let cwd = std::env::temp_dir();
    let settings = serde_json::json!({"mode": "off"});
    assert!(
        PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&settings),
            &PermissionFlags::default()
        )
        .is_none()
    );
    let flags = PermissionFlags {
        mode: Some(PermissionMode::BypassPermissions),
        ..Default::default()
    };
    let engine = PermissionEngine::from_settings_and_flags(&cwd, Some(&settings), &flags)
        .expect("an explicit CLI mode overrides settings off");
    assert_eq!(engine.mode(), PermissionMode::BypassPermissions);
}

#[test]
fn managed_bypass_disable_prevents_off_from_disabling_the_engine() {
    let cwd = std::env::temp_dir();
    // managed policy 把 `disableBypassPermissionsMode` 合并进有效 permissions 后，
    // 用户/项目层写 `mode: "off"` 不能把整层权限检查关掉。
    let settings = serde_json::json!({
        "mode": "off",
        "disableBypassPermissionsMode": true,
        "rules": [{"tool": "bash", "decision": "deny"}]
    });
    assert!(
        !PermissionEngine::configuration_disables(&cwd, Some(&settings)),
        "managed policy must keep permissions enabled"
    );
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("managed policy must keep the engine alive");
    assert!(engine.bypass_permissions_disabled());
    assert_eq!(engine.mode(), PermissionMode::Default);

    // managed deny 规则仍然生效。
    let bash =
        PermissionRequest::from_tool_call("bash", &serde_json::json!({"command": "echo hi"}), &cwd);
    assert!(engine.evaluate(&bash).is_deny(), "managed deny must apply");

    // 同层没有规则覆盖的写操作仍然逐次询问（不是静默放行）。
    let write = PermissionRequest::from_tool_call(
        "write",
        &serde_json::json!({"path": cwd.join("notes.txt").to_string_lossy()}),
        &cwd,
    );
    assert!(engine.evaluate(&write).is_ask(), "default mode must ask");

    // 命令行 `--permission-mode bypass` 也被 managed 键降级，而不是重新启用 off。
    let flags = PermissionFlags {
        mode: Some(PermissionMode::BypassPermissions),
        ..Default::default()
    };
    let engine =
        PermissionEngine::from_settings_and_flags(&cwd, Some(&settings), &flags).expect("engine");
    assert_eq!(engine.mode(), PermissionMode::Default);
    assert!(engine.evaluate(&bash).is_deny());

    // snake_case 与字符串形态同样触发保护。
    let snake = serde_json::json!({
        "mode": "disabled",
        "disable_bypass_permissions_mode": "disable",
    });
    let engine =
        PermissionEngine::from_settings_and_flags(&cwd, Some(&snake), &PermissionFlags::default())
            .expect("snake_case managed flag must keep the engine alive");
    assert!(engine.bypass_permissions_disabled());
    assert_eq!(engine.mode(), PermissionMode::Default);
}

#[test]
fn managed_policy_disables_bypass_mode() {
    let cwd = std::env::temp_dir();
    let bash =
        PermissionRequest::from_tool_call("bash", &serde_json::json!({"command": "echo hi"}), &cwd);
    // settings 里的 bypass 被 `disableBypassPermissionsMode` 降级为 default。
    let settings = serde_json::json!({
        "mode": "bypass",
        "disableBypassPermissionsMode": true
    });
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("engine");
    assert!(engine.bypass_permissions_disabled());
    assert_eq!(engine.mode(), PermissionMode::Default);
    assert!(engine.evaluate(&bash).is_ask());

    // 命令行 `--permission-mode bypass` 同样不能覆盖 managed policy。
    let flags = PermissionFlags {
        mode: Some(PermissionMode::BypassPermissions),
        ..Default::default()
    };
    let engine =
        PermissionEngine::from_settings_and_flags(&cwd, Some(&settings), &flags).expect("engine");
    assert_eq!(engine.mode(), PermissionMode::Default);
    assert!(engine.evaluate(&bash).is_ask());

    // 运行期切换也被忽略。
    engine.set_mode(PermissionMode::BypassPermissions);
    assert_eq!(engine.mode(), PermissionMode::Default);
    assert!(engine.evaluate(&bash).is_ask());
}

#[test]
fn bypass_disable_accepts_snake_case_and_string_form() {
    let cwd = std::env::temp_dir();
    let settings = serde_json::json!({
        "mode": "bypass",
        "disable_bypass_permissions_mode": "disable"
    });
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("engine");
    assert_eq!(engine.mode(), PermissionMode::Default);
    assert!(engine.bypass_permissions_disabled());
}

#[test]
fn bypass_disable_flag_alone_still_enables_the_engine() {
    let cwd = std::env::temp_dir();
    let settings = serde_json::json!({"disableBypassPermissionsMode": true});
    assert!(!PermissionEngine::configuration_disables(
        &cwd,
        Some(&settings)
    ));
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("policy flag alone must enable the engine");
    assert_eq!(engine.mode(), PermissionMode::Workspace);
    assert!(engine.bypass_permissions_disabled());
}

#[test]
fn deny_flag_wins_over_allow_setting() {
    let cwd = std::env::temp_dir();
    let settings = serde_json::json!({
        "mode": "default",
        "rules": [{"tool": "bash", "decision": "allow"}]
    });
    let flags = PermissionFlags {
        deny: vec!["bash".to_string()],
        ..Default::default()
    };
    let engine =
        PermissionEngine::from_settings_and_flags(&cwd, Some(&settings), &flags).expect("engine");
    let request =
        PermissionRequest::from_tool_call("bash", &serde_json::json!({"command": "echo hi"}), &cwd);
    assert!(engine.evaluate(&request).is_deny());
}

#[test]
fn settings_rules_and_add_dirs_are_parsed() {
    let cwd = std::env::temp_dir();
    let settings = serde_json::json!({
        "rules": [
            {"command": ["git", "status"], "decision": "allow"},
            {"path": "/tmp/out", "decision": "deny", "reason": "no"}
        ],
        "addDirs": ["/tmp/extra"]
    });
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("rules enable the engine");
    assert_eq!(engine.policy().workspace_roots.len(), 2);
    let status = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "git status"}),
        &cwd,
    );
    assert!(engine.evaluate(&status).is_allow());
}

#[test]
fn runtime_mode_and_rule_updates_take_effect() {
    let cwd = std::env::temp_dir();
    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, &cwd));
    let request =
        PermissionRequest::from_tool_call("bash", &serde_json::json!({"command": "echo hi"}), &cwd);
    assert!(engine.evaluate(&request).is_ask());
    engine.set_mode(PermissionMode::BypassPermissions);
    assert!(engine.evaluate(&request).is_allow());
    engine.set_mode(PermissionMode::ReadOnly);
    assert!(engine.evaluate(&request).is_deny());
    let read_only_cmd =
        PermissionRequest::from_tool_call("bash", &serde_json::json!({"command": "ls"}), &cwd);
    assert!(engine.evaluate(&read_only_cmd).is_allow());
    let write = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "touch out.txt"}),
        &cwd,
    );
    assert!(engine.evaluate(&write).is_deny());
    engine.set_rules(vec![PermissionRule::tool("bash", RuleDecision::Allow)]);
    assert!(
        engine.evaluate(&write).is_deny(),
        "an explicit allow rule cannot override the read-only shell gate"
    );
}

#[test]
fn cli_rule_syntax_is_parsed() {
    assert!(matches!(
        parse_cli_rule("read", RuleDecision::Allow),
        Some(PermissionRule::Tool { .. })
    ));
    assert!(matches!(
        parse_cli_rule("tool:mcp__*", RuleDecision::Allow),
        Some(PermissionRule::Tool { .. })
    ));
    assert!(matches!(
        parse_cli_rule("command:git status", RuleDecision::Deny),
        Some(PermissionRule::CommandPrefix { .. })
    ));
    assert!(matches!(
        parse_cli_rule("/tmp/extra", RuleDecision::Allow),
        Some(PermissionRule::PathPrefix { .. })
    ));
    assert!(parse_cli_rule("   ", RuleDecision::Allow).is_none());
}

#[test]
fn exact_command_rules_match_only_the_same_command() {
    let rule = PermissionRule::exact_command("echo a; echo b", RuleDecision::Allow);
    let same = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "  echo a; echo b  "}),
        "/workspace",
    );
    assert!(rule.matches(&same));
    let different = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "echo a; echo b; rm -rf /"}),
        "/workspace",
    );
    assert!(!rule.matches(&different));
    let write =
        PermissionRequest::from_tool_call("write", &serde_json::json!({"path": "/x"}), "/w");
    assert!(!rule.matches(&write), "exact command 只匹配执行类工具");
}

#[test]
fn rules_round_trip_through_settings_json() {
    let rules = vec![
        PermissionRule::command(
            vec!["git".to_string(), "status".to_string()],
            RuleDecision::Allow,
        ),
        PermissionRule::exact_command("echo a; echo b", RuleDecision::Allow),
        PermissionRule::path("/workspace/out", RuleDecision::Allow),
        PermissionRule::tool("mcp__*", RuleDecision::Deny).with_reason("no mcp"),
    ];
    let settings = serde_json::json!({ "rules": rules.iter().map(PermissionRule::to_settings_value).collect::<Vec<_>>() });
    let engine = PermissionEngine::from_settings_and_flags(
        "/workspace",
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("rules enable the engine");
    assert_eq!(engine.policy().rules, rules);
}

#[test]
fn always_allow_rules_never_override_deny() {
    let cwd = std::env::temp_dir();
    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, &cwd));
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "git status"}),
        &cwd,
    );
    engine.add_rules(vec![PermissionRule::command(
        vec!["git".to_string(), "status".to_string()],
        RuleDecision::Allow,
    )]);
    engine.add_rules(vec![PermissionRule::command(
        vec!["git".to_string()],
        RuleDecision::Deny,
    )]);
    assert!(engine.evaluate(&request).is_deny());
}

/// 配置层接受的 `permissions.ask` / `permissions.defaultMode` /
/// `permissions.additionalDirectories` 必须真正进入引擎。
#[test]
fn settings_ask_default_mode_and_additional_directories_are_enforced() {
    let cwd = std::env::temp_dir();
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&serde_json::json!({
            "ask": ["bash"],
            "additionalDirectories": ["/tmp/extra"]
        })),
        &PermissionFlags::default(),
    )
    .expect("ask/additionalDirectories enable the engine");
    assert_eq!(
        engine.policy().workspace_roots.len(),
        2,
        "additionalDirectories 必须加入工作区根"
    );
    let bash =
        PermissionRequest::from_tool_call("bash", &serde_json::json!({"command": "echo hi"}), &cwd);
    assert!(
        engine.evaluate(&bash).is_ask(),
        "permissions.ask 里的 bash 规则必须生效"
    );

    // managed policy 常用的 `defaultMode: "read-only"` 必须等同 `mode`。
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&serde_json::json!({"defaultMode": "read-only"})),
        &PermissionFlags::default(),
    )
    .expect("defaultMode must enable the engine");
    assert_eq!(engine.mode(), PermissionMode::ReadOnly);
    assert!(engine.evaluate(&bash).is_deny());

    // `mode` 同时存在时优先。
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&serde_json::json!({"mode": "bypass", "defaultMode": "read-only"})),
        &PermissionFlags::default(),
    )
    .expect("mode wins over defaultMode");
    assert_eq!(engine.mode(), PermissionMode::BypassPermissions);
}

/// 「总是允许」的三个作用域都必须真正生效：显式 Ask 规则不能让 Local/Project
/// 持久化的批准每次重新询问；普通 Allow 规则仍然不能覆盖 Ask。
#[test]
fn persisted_approvals_override_ask_rules_for_every_scope() {
    let cwd = std::env::temp_dir();
    let settings = serde_json::json!({"mode": "default", "ask": ["bash"]});
    let request = PermissionRequest::from_tool_call(
        "bash",
        &serde_json::json!({"command": "git status"}),
        &cwd,
    );

    // Session：会话批准在 Ask 规则之前检查（已有行为）。
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("engine");
    assert!(engine.evaluate(&request).is_ask());
    engine.record_session_allow(&request);
    assert!(engine.evaluate(&request).is_allow());

    // Local / Project：规则写回 settings 后，重新构造的引擎也必须先于 Ask 规则应用。
    for scope in [ApprovalScope::Local, ApprovalScope::Project] {
        let rules = ApprovalDecision::AllowAlways { scope }.rules_for(&request);
        let persisted = serde_json::json!({
            "mode": "default",
            "ask": ["bash"],
            "rules": rules.iter().map(PermissionRule::to_settings_value).collect::<Vec<_>>(),
        });
        let engine = PermissionEngine::from_settings_and_flags(
            &cwd,
            Some(&persisted),
            &PermissionFlags::default(),
        )
        .expect("persisted approval enables the engine");
        assert!(
            engine.evaluate(&request).is_allow(),
            "{scope:?} 作用域的批准必须覆盖同名 Ask 规则"
        );
    }

    // 普通 Allow 规则（非审批生成）不能覆盖 Ask 规则：deny > ask > allow 不变。
    let engine = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&serde_json::json!({
            "mode": "default",
            "ask": ["bash"],
            "rules": [{"tool": "bash", "decision": "allow"}]
        })),
        &PermissionFlags::default(),
    )
    .expect("engine");
    assert!(
        engine.evaluate(&request).is_ask(),
        "配置里的普通 Allow 规则仍然不能覆盖显式 Ask 规则"
    );
}

/// `.git`/`.kiana` 写入必须每次都询问；任何作用域的批准都不能绕过安全检查。
#[test]
fn protected_path_writes_always_ask_for_every_scope() {
    let workspace = tempfile::TempDir::new().expect("workspace");
    std::fs::create_dir_all(workspace.path().join(".git/hooks")).expect("git dir");
    std::fs::create_dir_all(workspace.path().join(".kiana")).expect("kiana dir");

    for relative in [".git/hooks/pre-commit", ".kiana/settings.json"] {
        let path = workspace.path().join(relative);
        let request = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({ "path": path.to_string_lossy() }),
            workspace.path(),
        );
        let engine = PermissionEngine::new(PermissionPolicy::new(
            PermissionMode::Default,
            workspace.path().to_path_buf(),
        ));
        assert!(engine.evaluate(&request).is_ask(), "{relative}");
        assert!(
            !engine.approval_can_persist(&request),
            "{relative} 不能被「总是允许」记住"
        );

        // Session 作用域：记录批准后仍然重新询问（安全确认先于会话批准）。
        engine.record_session_allow(&request);
        assert!(
            engine.evaluate(&request).is_ask(),
            "{relative}: session 批准不能绕过安全检查"
        );

        // Local / Project：即使规则被写进设置，也仍然重新询问。
        for scope in [ApprovalScope::Local, ApprovalScope::Project] {
            let engine = PermissionEngine::new(PermissionPolicy::new(
                PermissionMode::Default,
                workspace.path().to_path_buf(),
            ));
            engine.add_rules(ApprovalDecision::AllowAlways { scope }.rules_for(&request));
            assert!(
                engine.evaluate(&request).is_ask(),
                "{relative}: {scope:?} 批准不能绕过安全检查"
            );
        }
    }
}

#[test]
fn powershell_has_no_read_only_shell_classifier() {
    let cwd = std::env::temp_dir();
    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::ReadOnly, &cwd));
    for (tool, allow) in [("bash", true), ("powershell", false)] {
        let request =
            PermissionRequest::from_tool_call(tool, &serde_json::json!({"command": "ls"}), &cwd);
        assert_eq!(engine.evaluate(&request).is_allow(), allow, "{tool}");
    }
    for tool in ["bash", "powershell"] {
        let request = PermissionRequest::from_tool_call(
            tool,
            &serde_json::json!({"command": "echo hi"}),
            &cwd,
        );
        assert!(engine.evaluate(&request).is_deny(), "{tool}");
    }
    let engine = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::BypassPermissions,
        &cwd,
    ));
    for tool in ["bash", "powershell"] {
        let request = PermissionRequest::from_tool_call(
            tool,
            &serde_json::json!({"command": "echo hi"}),
            &cwd,
        );
        assert!(
            engine.evaluate(&request).is_allow(),
            "{tool} must follow the same bypass policy as bash"
        );
    }
}

#[test]
fn internal_docs_read_exemption_requires_builtin_provenance() {
    let cwd = std::env::temp_dir();
    let bundled =
        PermissionRequest::from_tool_call_with("internal_docs", &serde_json::json!({}), &cwd, true);
    let custom = PermissionRequest::from_tool_call_with(
        "internal_docs",
        &serde_json::json!({}),
        &cwd,
        false,
    );
    for mode in [
        PermissionMode::Default,
        PermissionMode::Workspace,
        PermissionMode::ReadOnly,
        PermissionMode::AcceptEdits,
    ] {
        let engine = PermissionEngine::new(PermissionPolicy::new(mode, &cwd));
        assert!(
            engine.evaluate(&bundled).is_allow(),
            "bundled internal_docs must stay allowed in {mode:?}"
        );
        assert!(
            !engine.evaluate(&custom).is_allow(),
            "custom internal_docs must not be auto-allowed in {mode:?}"
        );
    }
    let default = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, &cwd));
    assert!(default.evaluate(&custom).is_ask());
    let read_only = PermissionEngine::new(PermissionPolicy::new(PermissionMode::ReadOnly, &cwd));
    assert!(read_only.evaluate(&custom).is_deny());
}

#[test]
fn temporary_allow_opens_custom_other_tool_without_overriding_explicit_rules() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().canonicalize().unwrap();
    let request = PermissionRequest::from_tool_call_with(
        "git_diff",
        &serde_json::json!({"scope": "all"}),
        &cwd,
        false,
    );
    let temp_rule = [PermissionRule::tool("git_diff", RuleDecision::Allow)];
    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::ReadOnly, &cwd));
    assert!(engine.evaluate(&request).is_deny());
    match engine.evaluate_with_temporary_allow_rules(&request, &temp_rule, "Read-only git") {
        PermissionDecision::Allow { reason } => assert_eq!(reason, "Read-only git"),
        other => panic!("expected temporary allow, got {other:?}"),
    }

    let ask = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::ReadOnly, &cwd)
            .with_rule(PermissionRule::tool("git_diff", RuleDecision::Ask).with_reason("ask diff")),
    );
    let decision = ask.evaluate_with_temporary_allow_rules(&request, &temp_rule, "Read-only git");
    assert!(decision.is_ask(), "{decision:?}");
    assert!(decision.reason().contains("ask diff"), "{decision:?}");

    let deny = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::ReadOnly, &cwd).with_rule(
            PermissionRule::tool("git_diff", RuleDecision::Deny).with_reason("deny diff"),
        ),
    );
    let decision = deny.evaluate_with_temporary_allow_rules(&request, &temp_rule, "Read-only git");
    assert!(decision.is_deny(), "{decision:?}");
    assert!(decision.reason().contains("deny diff"), "{decision:?}");

    let settings = serde_json::json!({"mode": "read-only", "denyInsteadOfPrompting": true});
    let strict = PermissionEngine::from_settings_and_flags(
        &cwd,
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("engine");
    strict.add_rules([PermissionRule::tool("git_diff", RuleDecision::Ask).with_reason("ask diff")]);
    let decision =
        strict.evaluate_with_temporary_allow_rules(&request, &temp_rule, "Read-only git");
    assert!(decision.is_deny(), "{decision:?}");
    assert!(
        decision.reason().contains("denyInsteadOfPrompting"),
        "{decision:?}"
    );
    assert!(decision.reason().contains("ask diff"), "{decision:?}");
}

#[test]
fn path_scope_restriction_requires_confined_scope() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let workspace = root.join("allowed");
    let outside = root.join("outside");
    let nested = workspace.join("nested");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::create_dir_all(&nested).unwrap();
    let engine = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::ReadOnly,
        workspace.clone(),
    ));
    let diff = PermissionRequest::from_tool_call_with(
        "git_diff",
        &serde_json::json!({"scope": "all"}),
        &workspace,
        false,
    );
    let whole = std::slice::from_ref(&workspace);

    assert!(
        engine
            .path_scope_restriction(&diff, &workspace, whole)
            .is_none()
    );
    assert!(
        engine
            .path_scope_restriction(&diff, &workspace, &[])
            .is_some_and(|decision| decision.is_deny())
    );
    assert!(
        engine
            .path_scope_restriction(&diff, &workspace, &[PathBuf::from("sub")])
            .is_some_and(|decision| decision.is_deny())
    );
    assert!(
        engine
            .path_scope_restriction(&diff, &workspace, std::slice::from_ref(&outside))
            .is_some_and(|decision| decision.is_deny())
    );

    let outside_request = PermissionRequest::from_tool_call_with(
        "git_diff",
        &serde_json::json!({"scope": "all"}),
        &outside,
        false,
    );
    assert!(
        engine
            .path_scope_restriction(&outside_request, &workspace, whole)
            .is_some_and(|decision| decision.is_deny())
    );

    let nested_request = PermissionRequest::from_tool_call_with(
        "git_diff",
        &serde_json::json!({"scope": "all"}),
        &nested,
        false,
    );
    assert!(
        engine
            .path_scope_restriction(&nested_request, &workspace, whole)
            .is_some_and(|decision| decision.is_deny())
    );

    let extra_paths = PermissionRequest::from_tool_call_with(
        "git_diff",
        &serde_json::json!({"scope": "all", "file": "../outside/file.txt"}),
        &workspace,
        false,
    );
    assert!(
        engine
            .path_scope_restriction(&extra_paths, &workspace, whole)
            .is_some_and(|decision| decision.is_deny())
    );

    let root_request = PermissionRequest::from_tool_call_with(
        "git_diff",
        &serde_json::json!({"scope": "all"}),
        &root,
        false,
    );
    assert!(
        engine
            .path_scope_restriction(&root_request, &root, std::slice::from_ref(&root))
            .is_some_and(|decision| decision.is_deny())
    );
}

#[test]
fn path_scope_restriction_matches_rules_against_scope() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let workspace = root.join("allowed");
    std::fs::create_dir_all(&workspace).unwrap();
    let allowed_private = workspace.join("private.txt");
    let allowed_public = workspace.join("public.txt");
    let sibling = root.join("private.txt");
    let diff = PermissionRequest::from_tool_call_with(
        "git_diff",
        &serde_json::json!({"scope": "all"}),
        &workspace,
        false,
    );
    let engine_with = |rules: Vec<PermissionRule>| {
        PermissionEngine::new(
            PermissionPolicy::new(PermissionMode::ReadOnly, workspace.clone()).with_rules(rules),
        )
    };
    let whole = std::slice::from_ref(&workspace);
    let public = std::slice::from_ref(&allowed_public);

    let engine = engine_with(vec![
        PermissionRule::path(allowed_private.clone(), RuleDecision::Deny)
            .with_reason("deny private"),
    ]);
    match engine.path_scope_restriction(&diff, &workspace, whole) {
        Some(PermissionDecision::Deny { reason }) => assert_eq!(reason, "deny private"),
        other => panic!("expected deny, got {other:?}"),
    }
    assert!(
        engine
            .path_scope_restriction(&diff, &workspace, public)
            .is_none()
    );

    // 工作区外的兄弟目录规则与工作区范围不重叠。
    let engine = engine_with(vec![PermissionRule::path(sibling, RuleDecision::Deny)]);
    assert!(
        engine
            .path_scope_restriction(&diff, &workspace, whole)
            .is_none()
    );

    let engine = engine_with(vec![
        PermissionRule::path(allowed_private.clone(), RuleDecision::Ask).with_reason("ask private"),
    ]);
    match engine.path_scope_restriction(&diff, &workspace, whole) {
        Some(PermissionDecision::Ask { reason, prompt }) => {
            assert_eq!(reason, "ask private");
            assert!(prompt.contains("ask private"));
        }
        other => panic!("expected ask, got {other:?}"),
    }
    assert!(
        engine
            .path_scope_restriction(&diff, &workspace, public)
            .is_none()
    );

    let settings = serde_json::json!({"mode": "read-only", "denyInsteadOfPrompting": true});
    let strict = PermissionEngine::from_settings_and_flags(
        &workspace,
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("engine");
    strict.add_rules([
        PermissionRule::path(allowed_private.clone(), RuleDecision::Ask).with_reason("ask private"),
    ]);
    match strict.path_scope_restriction(&diff, &workspace, whole) {
        Some(PermissionDecision::Deny { reason }) => {
            assert!(reason.contains("denyInsteadOfPrompting"), "{reason}");
            assert!(reason.contains("ask private"), "{reason}");
        }
        other => panic!("expected deny, got {other:?}"),
    }

    let write_only = PermissionRule::PathPrefix {
        prefix: allowed_private.clone(),
        actions: Some(vec![ActionKind::Write]),
        decision: RuleDecision::Deny,
        reason: None,
    };
    assert!(
        engine_with(vec![write_only])
            .path_scope_restriction(&diff, &workspace, whole)
            .is_none()
    );

    let anchored = engine_with(vec![PermissionRule::path_glob(
        vec![ActionKind::Read],
        "./private.txt",
        RuleDecision::Deny,
    )]);
    assert!(
        anchored
            .path_scope_restriction(&diff, &workspace, whole)
            .is_some_and(|decision| decision.is_deny())
    );
    assert!(
        anchored
            .path_scope_restriction(&diff, &workspace, public)
            .is_none()
    );

    let unanchored = engine_with(vec![PermissionRule::path_glob(
        vec![ActionKind::Read],
        "private.txt",
        RuleDecision::Deny,
    )]);
    assert!(
        unanchored
            .path_scope_restriction(&diff, &workspace, whole)
            .is_some_and(|decision| decision.is_deny())
    );

    let invalid = engine_with(vec![PermissionRule::path_glob(
        vec![ActionKind::Read],
        "!",
        RuleDecision::Deny,
    )]);
    assert!(
        invalid
            .path_scope_restriction(&diff, &workspace, whole)
            .is_some_and(|decision| decision.is_deny())
    );

    let other_action = engine_with(vec![PermissionRule::path_glob(
        vec![ActionKind::Other],
        "./private.txt",
        RuleDecision::Deny,
    )]);
    assert!(
        other_action
            .path_scope_restriction(&diff, &workspace, whole)
            .is_some_and(|decision| decision.is_deny())
    );

    let approved_builtin = engine_with(vec![PermissionRule::Approved {
        rule: Box::new(PermissionRule::path(
            allowed_private.clone(),
            RuleDecision::Deny,
        )),
        builtin: true,
    }]);
    assert!(
        approved_builtin
            .path_scope_restriction(&diff, &workspace, whole)
            .is_none()
    );
    let approved_custom = engine_with(vec![PermissionRule::Approved {
        rule: Box::new(PermissionRule::path(allowed_private, RuleDecision::Deny)),
        builtin: false,
    }]);
    assert!(
        approved_custom
            .path_scope_restriction(&diff, &workspace, whole)
            .is_some_and(|decision| decision.is_deny())
    );
}

#[cfg(unix)]
#[test]
fn symlink_to_outside_file_requires_approval_for_writes() {
    let workspace = tempfile::TempDir::new().expect("workspace");
    let outside = tempfile::TempDir::new().expect("outside");
    let target = outside.path().join("secret.txt");
    std::fs::write(&target, "secret").expect("write target");
    let link = workspace.path().join("link.txt");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");

    let engine = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::Workspace,
        workspace.path().to_path_buf(),
    ));
    let request = PermissionRequest::from_tool_call(
        "write",
        &serde_json::json!({ "path": link.to_string_lossy(), "content": "changed" }),
        workspace.path().to_path_buf(),
    );
    match engine.evaluate(&request) {
        PermissionDecision::Ask { reason, .. } => {
            assert!(
                reason.contains("write is outside the workspace"),
                "symlink 指向工作区外必须按区外权限询问: {reason}"
            );
        }
        other => panic!("expected Ask for symlink escape, got {other:?}"),
    }
}
