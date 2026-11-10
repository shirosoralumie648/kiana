//! I-03 Stage 1：凭据路径地板的公开 API 验收。
//!
//! home 目录下的凭据规则在 `sensitive` 模块单测中用假 home 覆盖；这里验证公开入口
//! `request_floor_denial` 对工作区外 `.env`、shell 读取路径与显式 bypass 的行为。

use std::path::PathBuf;

use kiana_permissions::{PermissionRequest, request_floor_denial};
use serde_json::json;

#[test]
fn dotenv_outside_the_workspace_is_denied_for_write_and_shell_reads() {
    let workspace = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside");
    let env_path = outside.path().join(".env");
    std::fs::write(&env_path, "TOKEN=secret").expect("write env");
    let roots = vec![workspace.path().to_path_buf()];
    let cwd = workspace.path().to_string_lossy().into_owned();

    let write = PermissionRequest::from_tool_call(
        "write",
        &json!({"path": env_path.to_string_lossy()}),
        &cwd,
    );
    let reason = request_floor_denial(&write, &roots, false).expect("write must be denied");
    assert!(reason.contains("environment file outside the workspace"));

    let shell = PermissionRequest::from_tool_call(
        "bash",
        &json!({"command": format!("cat {}", env_path.display())}),
        &cwd,
    );
    assert!(request_floor_denial(&shell, &roots, false).is_some());
}

#[test]
fn dotenv_inside_the_workspace_is_a_normal_project_file() {
    let workspace = tempfile::tempdir().expect("workspace");
    let path = workspace.path().join(".env.local");
    std::fs::write(&path, "LOCAL=1").expect("write env");
    let roots = vec![workspace.path().to_path_buf()];
    let request = PermissionRequest::from_tool_call(
        "read",
        &json!({"path": path.to_string_lossy()}),
        workspace.path().to_string_lossy().into_owned(),
    );
    assert!(request_floor_denial(&request, &roots, false).is_none());
}

#[test]
fn explicit_bypass_skips_the_floor() {
    let workspace = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside");
    let env_path = outside.path().join(".env");
    std::fs::write(&env_path, "TOKEN=secret").expect("write env");
    let request = PermissionRequest::from_tool_call(
        "read",
        &json!({"path": env_path.to_string_lossy()}),
        workspace.path().to_string_lossy().into_owned(),
    );
    assert!(request_floor_denial(&request, &[PathBuf::from(workspace.path())], true).is_none());
}
