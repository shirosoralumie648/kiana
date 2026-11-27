//! 验证 shell cwd 变化后，权限策略仍以原工作区根判断相对路径。

use kiana_core::shell::ShellCwdState;
use kiana_permissions::{
    PermissionDecision, PermissionEngine, PermissionMode, PermissionPolicy, PermissionRequest,
};
use serde_json::json;

#[test]
fn cwd_does_not_widen_roots() {
    let temp = tempfile::tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    let outside = temp.path().join("outside");
    std::fs::create_dir(&workspace).expect("workspace directory");
    std::fs::create_dir(&outside).expect("outside directory");

    let state = ShellCwdState::new(&workspace);
    let engine =
        PermissionEngine::new(PermissionPolicy::new(PermissionMode::Workspace, &workspace));
    let roots = engine.policy().workspace_roots.clone();
    let args = json!({"path": "x.txt", "content": "x"});
    let request = PermissionRequest::from_tool_call("write", &args, state.current());
    assert!(matches!(
        engine.evaluate(&request),
        PermissionDecision::Allow { .. }
    ));

    state.set(&outside);
    let request = PermissionRequest::from_tool_call("write", &args, state.current());
    let outside = outside.canonicalize().expect("canonical outside");
    assert_eq!(request.paths, [outside.join("x.txt")]);
    let decision = engine.evaluate(&request);
    assert!(
        !matches!(decision, PermissionDecision::Allow { .. }),
        "{decision:?}"
    );
    assert_eq!(engine.policy().workspace_roots, roots);
}
