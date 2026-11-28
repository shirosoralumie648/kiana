use std::path::Path;

use kiana_permissions::{
    PermissionEngine, PermissionFlags, PermissionMode, PermissionPolicy, PermissionRequest,
    RuleDisposition, RuleSeverity,
};
use serde_json::{Value, json};

const READS_KEY: &str = "blockReadsOutsideWorkingDirectories";
const WRITES_KEY: &str = "blockWritesOutsideWorkingDirectories";
const PROMPT_KEY: &str = "denyInsteadOfPrompting";

fn engine_with(settings: Value, cwd: &Path) -> PermissionEngine {
    PermissionEngine::from_settings_and_flags(cwd, Some(&settings), &PermissionFlags::default())
        .expect("permission engine")
}

fn file_request(tool: &str, cwd: &Path, target: &Path) -> PermissionRequest {
    PermissionRequest::from_tool_call(tool, &json!({"path": target.to_string_lossy()}), cwd)
}

fn bash_request(cwd: &Path, command: &str) -> PermissionRequest {
    PermissionRequest::from_tool_call("bash", &json!({"command": command}), cwd)
}

#[test]
fn block_reads_outside_workspace_is_deny() {
    let workspace = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside workspace");
    let cwd = workspace.path();
    let outside_target = outside.path().join("a");
    let outside_read = file_request("read", cwd, &outside_target);
    let inside_read = file_request("read", cwd, &cwd.join("src/a"));
    let neutral_read = file_request("read", cwd, Path::new("/dev/null"));

    for mode in ["default", "workspace", "bypass"] {
        let engine = engine_with(json!({"mode": mode, READS_KEY: true}), cwd);
        let decision = engine.evaluate(&outside_read);
        assert!(decision.is_deny(), "{mode}: {decision:?}");
        assert!(decision.reason().contains(READS_KEY), "{decision:?}");
        assert!(engine.evaluate(&inside_read).is_allow());
        assert!(engine.evaluate(&neutral_read).is_deny());

        engine.record_session_allow(&outside_read);
        assert!(engine.is_session_allowed(&outside_read));
        assert!(engine.evaluate(&outside_read).is_deny());
    }

    let outside_cat = bash_request(cwd, &format!("cat '{}'", outside_target.display()));
    let engine = engine_with(json!({"mode": "workspace", READS_KEY: true}), cwd);
    let decision = engine.evaluate(&outside_cat);
    assert!(decision.is_deny() && decision.reason().contains(READS_KEY));
    let neutral_cat = bash_request(cwd, "cat /dev/null");
    assert!(engine.evaluate(&neutral_cat).is_allow());

    // 显式 Deny 先于边界 Deny，直接读取与 shell 虚拟读取都保留原拒绝原因。
    let engine = engine_with(json!({READS_KEY: true, "deny": ["tool:read"]}), cwd);
    let decision = engine.evaluate(&outside_read);
    assert!(decision.is_deny() && decision.reason().contains("denied by rule"));
    let decision = engine.evaluate(&outside_cat);
    assert!(decision.is_deny() && decision.reason().contains("Virtual operation"));
}

#[test]
fn block_writes_outside_workspace_is_deny() {
    let workspace = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside workspace");
    let cwd = workspace.path();
    let outside_target = outside.path().join("a");
    let outside_write = file_request("write", cwd, &outside_target);
    let neutral_write = file_request("write", cwd, Path::new("/dev/null"));

    for mode in ["default", "workspace", "bypass"] {
        let engine = engine_with(json!({"mode": mode, WRITES_KEY: true}), cwd);
        let decision = engine.evaluate(&outside_write);
        assert!(decision.is_deny(), "{mode}: {decision:?}");
        assert!(decision.reason().contains(WRITES_KEY), "{decision:?}");
        assert!(engine.evaluate(&neutral_write).is_deny());
    }

    let engine = engine_with(json!({"mode": "workspace", WRITES_KEY: true}), cwd);
    let inside_write = file_request("write", cwd, &cwd.join("src/a"));
    assert!(engine.evaluate(&inside_write).is_allow());

    let protected_write = file_request("write", cwd, &cwd.join(".git/config"));
    let decision = engine.evaluate(&protected_write);
    assert!(decision.is_ask() && decision.reason().contains("protected subdirectory"));

    let redirect = bash_request(cwd, &format!("echo x > '{}'", outside_target.display()));
    let decision = engine.evaluate(&redirect);
    assert!(decision.is_deny() && decision.reason().contains(WRITES_KEY));
    let neutral_redirect = bash_request(cwd, "echo x > /dev/null");
    assert!(engine.evaluate(&neutral_redirect).is_allow());

    let outside_read_inside_write =
        bash_request(cwd, &format!("cat '{}' > src/a", outside_target.display()));
    let decision = engine.evaluate(&outside_read_inside_write);
    assert!(decision.is_ask() && decision.reason().contains("outside the workspace"));

    let engine = engine_with(json!({"mode": "default", WRITES_KEY: true}), cwd);
    let outside_read = file_request("read", cwd, &outside_target);
    assert!(engine.evaluate(&outside_read).is_allow());
}

#[test]
fn incomplete_analysis_denies_when_boundary_enabled() {
    let workspace = tempfile::tempdir().expect("workspace");
    let _outside = tempfile::tempdir().expect("outside workspace");
    let cwd = workspace.path();
    // 读取提取器会保留 `$HOME`；用普通变量单独覆盖分析不完整且路径集合为空的情形。
    let request = bash_request(cwd, "echo $KIANA_WP04_BOUNDARY_DYNAMIC");
    assert!(request.analysis_incomplete);
    assert!(request.paths.is_empty());
    assert!(request.read_paths.is_empty());

    let engine = engine_with(json!({"mode": "default"}), cwd);
    assert!(engine.evaluate(&request).is_ask());

    for key in [READS_KEY, WRITES_KEY] {
        let engine = engine_with(json!({"mode": "default", key: true}), cwd);
        let decision = engine.evaluate(&request);
        assert!(decision.is_deny(), "{key}: {decision:?}");
        assert!(decision.reason().contains(key), "{decision:?}");
        assert!(decision.reason().contains("analysis is incomplete"));
    }

    let engine = engine_with(
        json!({"mode": "default", READS_KEY: true, WRITES_KEY: true}),
        cwd,
    );
    for request in [request, bash_request(cwd, "echo $HOME")] {
        let decision = engine.evaluate(&request);
        assert!(decision.is_deny(), "{decision:?}");
        assert!(decision.reason().contains(READS_KEY));
        assert!(decision.reason().contains(WRITES_KEY));
        assert!(decision.reason().contains("analysis is incomplete"));
    }
}

#[test]
fn deny_instead_of_prompting_wraps_ask() {
    let workspace = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside workspace");
    let cwd = workspace.path();
    let outside_write = file_request("write", cwd, &outside.path().join("a"));
    let baseline = engine_with(json!({"mode": "default"}), cwd);
    assert!(baseline.approval_can_persist(&outside_write));

    let engine = engine_with(json!({"mode": "default", PROMPT_KEY: true}), cwd);
    for request in [
        bash_request(cwd, "echo $HOME"),
        outside_write,
        file_request("write", cwd, &cwd.join(".git/config")),
    ] {
        let original = baseline.evaluate(&request);
        assert!(original.is_ask(), "{original:?}");
        let decision = engine.evaluate(&request);
        assert!(!decision.is_ask() && decision.is_deny());
        assert!(decision.reason().contains(PROMPT_KEY));
        assert!(decision.reason().contains(original.reason()));
        assert!(!engine.approval_can_persist(&request));
    }

    let simple = bash_request(cwd, "echo hi");
    let allow = engine_with(
        json!({"mode": "default", PROMPT_KEY: true, "allow": ["tool:bash"]}),
        cwd,
    );
    let decision = allow.evaluate(&simple);
    assert!(!decision.is_ask() && decision.is_allow());
    assert!(decision.reason().contains("Allowed by rule"));
    assert!(!allow.approval_can_persist(&simple));

    let deny = engine_with(
        json!({"mode": "default", PROMPT_KEY: true, "deny": ["tool:bash"]}),
        cwd,
    );
    let decision = deny.evaluate(&simple);
    assert!(!decision.is_ask() && decision.is_deny());
    assert!(decision.reason().contains("denied by rule"));
    assert!(!deny.approval_can_persist(&simple));

    let bypass = engine_with(
        json!({"mode": "bypass", PROMPT_KEY: true, "ask": ["tool:bash"]}),
        cwd,
    );
    assert_eq!(bypass.policy().mode, PermissionMode::BypassPermissions);
    let decision = bypass.evaluate(&simple);
    assert!(!decision.is_ask() && decision.is_deny());
    assert!(decision.reason().contains(PROMPT_KEY));
    assert!(decision.reason().contains("Ask rule matched"));
    assert!(!bypass.approval_can_persist(&simple));
}

#[test]
fn boundary_keys_parsing() {
    let workspace = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside workspace");
    let cwd = workspace.path();
    let outside_target = outside.path().join("a");
    let read = file_request("read", cwd, &outside_target);
    let write = file_request("write", cwd, &outside_target);
    let bash = bash_request(cwd, "echo $HOME");

    for (keys, request) in [
        (
            [READS_KEY, "block_reads_outside_working_directories"],
            &read,
        ),
        (
            [WRITES_KEY, "block_writes_outside_working_directories"],
            &write,
        ),
        ([PROMPT_KEY, "deny_instead_of_prompting"], &bash),
    ] {
        for key in keys {
            for value in [json!(true), json!("TrUe")] {
                let engine = engine_with(json!({key: value}), cwd);
                assert_eq!(engine.policy().mode, PermissionMode::Workspace);
                assert!(engine.evaluate(request).is_deny(), "{key}");
                assert!(engine.rule_diagnostics().is_empty(), "{key}");
            }
        }
    }

    let engine = engine_with(
        json!({"block_reads_outside_working_directories": false}),
        cwd,
    );
    assert!(engine.evaluate(&read).is_ask());
    let engine = engine_with(json!({"deny_instead_of_prompting": false}), cwd);
    assert!(engine.evaluate(&bash).is_ask());

    let engine = engine_with(
        json!({READS_KEY: "yes", WRITES_KEY: 1, PROMPT_KEY: null}),
        cwd,
    );
    assert!(engine.policy().rules.is_empty());
    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 3, "{diagnostics:#?}");
    for (diagnostic, (key, raw)) in diagnostics.iter().zip([
        (READS_KEY, r#""yes""#),
        (WRITES_KEY, "1"),
        (PROMPT_KEY, "null"),
    ]) {
        assert_eq!(diagnostic.code, "invalid-boundary-value");
        assert_eq!(diagnostic.severity, RuleSeverity::Error);
        assert_eq!(diagnostic.disposition, RuleDisposition::Dropped);
        assert_eq!(diagnostic.key_path, format!("permissions.{key}"));
        assert_eq!(diagnostic.raw, raw);
    }
    for request in [&read, &write, &bash] {
        assert!(engine.evaluate(request).is_deny());
    }
    let fetch =
        PermissionRequest::from_tool_call("web_fetch", &json!({"url": "https://example.com"}), cwd);
    let decision = engine.evaluate(&fetch);
    assert!(decision.is_deny() && decision.reason().contains(PROMPT_KEY));

    // 只诊断实际命中的拼写，避免低优先级别名改变判定或产生误报。
    let engine = engine_with(
        json!({
            READS_KEY: "FaLsE",
            "block_reads_outside_working_directories": {},
            WRITES_KEY: [false],
            "block_writes_outside_working_directories": false,
            "deny_instead_of_prompting": "汉🙂".repeat(110),
        }),
        cwd,
    );
    let decision = engine.evaluate(&read);
    assert!(decision.is_deny() && decision.reason().contains(PROMPT_KEY));
    assert!(engine.evaluate(&write).is_deny());
    let diagnostics = engine.rule_diagnostics();
    assert_eq!(diagnostics.len(), 2, "{diagnostics:#?}");
    assert_eq!(diagnostics[0].key_path, format!("permissions.{WRITES_KEY}"));
    assert_eq!(diagnostics[0].raw, "[false]");
    assert_eq!(
        diagnostics[1].key_path,
        "permissions.deny_instead_of_prompting"
    );
    assert_eq!(diagnostics[1].raw.chars().count(), 200);

    assert!(!PermissionEngine::configuration_disables(
        cwd,
        Some(&json!({"block_reads_outside_working_directories": true})),
    ));
    let off = json!({"mode": "off", READS_KEY: "yes"});
    assert!(PermissionEngine::configuration_disables(cwd, Some(&off)));
    assert!(
        PermissionEngine::from_settings_and_flags(cwd, Some(&off), &PermissionFlags::default())
            .is_none()
    );

    // 会话传入的已经是 `permissions` 对象，合并 settings 顶层同名键留待开放问题 1。
    let engine = engine_with(
        json!({"mode": "default", "permissions": {READS_KEY: true}}),
        cwd,
    );
    assert!(engine.evaluate(&read).is_allow());
    assert!(
        engine
            .rule_diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.code != "invalid-boundary-value")
    );

    let engine = PermissionEngine::new(PermissionPolicy {
        mode: PermissionMode::Default,
        workspace_roots: vec![cwd.to_path_buf()],
        rules: Vec::new(),
    });
    assert!(engine.evaluate(&read).is_allow());
    assert!(engine.evaluate(&write).is_ask());
    assert!(engine.evaluate(&bash).is_ask());
}
