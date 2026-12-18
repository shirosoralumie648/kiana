//! 凭据路径安全地板（ADR-005 Stage 1）。
//!
//! 这一层**不依赖** `PermissionEngine`：即使用户没有配置任何 permissions，默认会话也
//! 不能把主机上的私钥、云凭据或 Kiana 自己的 auth.json 静默交给模型工具。它与
//! `PermissionEngine` 的关系是「地板」而不是规则：
//!
//! - 命中敏感路径 → 直接拒绝（`Deny`），发生在任何 Allow 规则和会话批准之前；
//! - 显式 `bypass` 模式是用户关闭检查的唯一授权方式，本模块由调用方传入
//!   `allow_bypass` 决定是否放行；
//! - 工作区内的 `.env*` 是正常项目文件，允许读写；工作区外的 `.env*` 视为凭据；
//! - 路径先做 realpath（含符号链接）再比较，避免 `ln -s ~/.ssh/id_rsa ./key` 绕过。
//!
//! 这不是完整沙箱：`bash` 里经过编码/解释器读取的路径无法被静态识别。Stage 1 的目标
//! 是关闭「默认配置下直接读凭据」的最高危路径，完整边界留给 Stage 2 的 always-on
//! 权限引擎与沙箱。
//!
//! TS 参照实现在 bypass 下仍保留 dangerous-path 的 safetyCheck（见
//! `reference_project/ClaudeCode/src/utils/permissions/permissions.ts`）；Kiana 在
//! Stage 1 把显式 bypass 视为用户对全部检查的授权，差异记录在 ADR-005。

use std::path::{Path, PathBuf};

use crate::path_glob::{CASE_INSENSITIVE_PATHS, strip_path_prefix};
use crate::request::{PermissionRequest, canonical_with_missing, normalize_path};

/// 位于用户主目录下的敏感目录/文件（相对 home 的路径前缀）。
///
/// 只收录「凭据本身」或「凭据目录」；`~/.ssh/config` 这类非秘密配置同样被覆盖，
/// 因为同一目录下通常紧邻私钥，逐文件区分会带来新的绕过面。
const HOME_DENY_PREFIXES: &[&str] = &[
    ".ssh",
    ".aws",
    ".azure",
    ".gnupg",
    ".kube",
    ".kiana/keys",
    ".cache/kiana/codemode",
    ".kiana/agent/keys",
    ".config/gh",
    ".config/gcloud",
    ".config/kiana",
    ".anthropic",
    ".claude/.credentials.json",
    ".docker/config.json",
    ".git-credentials",
    ".netrc",
    ".npmrc",
    ".pgpass",
    ".pypirc",
    ".vault-token",
];

/// 环境变量文件的基本名判断：`.env`、`.env.local`、`.env.production` 等。
fn is_env_file_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name.eq_ignore_ascii_case(".env")
        || name
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(".env."))
}

/// 用户主目录；无法确定时返回 `None`（此时 home 规则不生效，但 `.env` 规则仍然有效）。
pub(crate) fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let variable = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let variable = std::env::var_os("HOME");
    variable
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

/// 本进程的 Kiana agent 目录（`auth.json` 所在处）。
fn agent_dir() -> PathBuf {
    kiana_core::config::get_agent_dir()
}

/// 判断一个路径是否属于受保护的凭据位置。
///
/// `workspace_roots` 用于 `.env*` 的例外：工作区内是项目文件，工作区外是凭据。
/// 返回稳定、可展示给模型的拒绝原因。
pub fn sensitive_path_reason(path: &Path, workspace_roots: &[PathBuf]) -> Option<String> {
    sensitive_path_reason_with(
        path,
        home_dir().as_deref(),
        Some(&agent_dir()),
        workspace_roots,
    )
}

fn sensitive_path_reason_with(
    path: &Path,
    home: Option<&Path>,
    agent_dir: Option<&Path>,
    workspace_roots: &[PathBuf],
) -> Option<String> {
    sensitive_path_reason_with_case(
        path,
        home,
        agent_dir,
        workspace_roots,
        CASE_INSENSITIVE_PATHS,
    )
}

fn path_matches_root(resolved: &Path, root: &Path, case_insensitive: bool) -> bool {
    let target = canonical_with_missing(root).unwrap_or_else(|| normalize_path(root));
    strip_path_prefix(resolved, &target, case_insensitive).is_some()
}

fn sensitive_path_reason_with_case(
    path: &Path,
    home: Option<&Path>,
    agent_dir: Option<&Path>,
    workspace_roots: &[PathBuf],
    case_insensitive: bool,
) -> Option<String> {
    let resolved = canonical_with_missing(path).unwrap_or_else(|| normalize_path(path));
    if resolved
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("work-receipt.key"))
    {
        return Some(format!(
            "Permission denied: '{}' stores the Work receipt signing key.",
            path.display()
        ));
    }
    if let Some(home) = home {
        let home = canonical_with_missing(home).unwrap_or_else(|| normalize_path(home));
        for prefix in HOME_DENY_PREFIXES {
            let sensitive = home.join(prefix);
            if path_matches_root(&resolved, &sensitive, case_insensitive) {
                return Some(format!(
                    "Permission denied: '{}' is inside a protected credential location ('~/{prefix}').",
                    path.display()
                ));
            }
        }
    }
    if let Some(agent_dir) = agent_dir {
        if ["auth.json", "pm-sync.json"]
            .iter()
            .any(|name| path_matches_root(&resolved, &agent_dir.join(name), case_insensitive))
        {
            return Some(format!(
                "Permission denied: '{}' stores Kiana API credentials.",
                path.display()
            ));
        }
        if path_matches_root(&resolved, &agent_dir.join("keys"), case_insensitive) {
            return Some(format!(
                "Permission denied: '{}' is inside the Kiana signing key directory.",
                path.display()
            ));
        }
    }
    if is_env_file_name(&resolved)
        && !workspace_roots
            .iter()
            .any(|root| path_matches_root(&resolved, root, case_insensitive))
    {
        return Some(format!(
            "Permission denied: '{}' is an environment file outside the workspace; it may contain credentials.",
            path.display()
        ));
    }
    None
}

/// 一次工具请求是否触达受保护路径。
///
/// 同时检查写入路径与读取路径（shell 的 `cat`/重定向/虚拟操作都会填充它们）。
/// `allow_bypass` 为真时（用户显式选择 `bypass` 模式）整层跳过。
pub fn request_floor_denial(
    request: &PermissionRequest,
    workspace_roots: &[PathBuf],
    allow_bypass: bool,
) -> Option<String> {
    if allow_bypass {
        return None;
    }
    for path in request.paths.iter().chain(request.read_paths.iter()) {
        if let Some(reason) = sensitive_path_reason(path, workspace_roots) {
            return Some(reason);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn path_under(root: &Path, relative: &str) -> PathBuf {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent");
        }
        std::fs::write(&path, "x").expect("write fixture");
        path
    }

    #[test]
    fn home_credential_directories_are_rejected() {
        let home = tempfile::tempdir().expect("home");
        let workspace = tempfile::tempdir().expect("workspace");
        let workspace_roots = vec![workspace.path().to_path_buf()];
        for relative in [".ssh/id_rsa", ".aws/credentials", ".config/gh/hosts.yml"] {
            let path = path_under(home.path(), relative);
            let reason =
                sensitive_path_reason_with(&path, Some(home.path()), None, &workspace_roots);
            assert!(reason.is_some(), "{relative} must be denied");
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_resolved_before_matching() {
        let home = tempfile::tempdir().expect("home");
        let workspace = tempfile::tempdir().expect("workspace");
        let secret = path_under(home.path(), ".ssh/id_ed25519");
        let link = workspace.path().join("innocent.txt");
        std::os::unix::fs::symlink(&secret, &link).expect("symlink");
        let reason = sensitive_path_reason_with(
            &link,
            Some(home.path()),
            None,
            &[workspace.path().to_path_buf()],
        );
        assert!(reason.is_some(), "symlink target must be checked");
    }

    #[test]
    fn dotenv_is_allowed_inside_the_workspace_and_denied_outside() {
        let workspace = tempfile::tempdir().expect("workspace");
        let outside = tempfile::tempdir().expect("outside");
        let inside_env = path_under(workspace.path(), ".env.local");
        let outside_env = path_under(outside.path(), ".env");
        let roots = vec![workspace.path().to_path_buf()];
        assert!(sensitive_path_reason_with(&inside_env, None, None, &roots).is_none());
        assert!(sensitive_path_reason_with(&outside_env, None, None, &roots).is_some());
    }

    #[test]
    fn model_and_pm_account_credentials_are_rejected() {
        let agent = tempfile::tempdir().expect("agent");
        for name in ["auth.json", "pm-sync.json"] {
            let auth = path_under(agent.path(), name);
            let reason = sensitive_path_reason_with(&auth, None, Some(agent.path()), &[]);
            assert!(reason.is_some(), "{name}");
        }
    }

    #[test]
    fn request_denial_covers_write_and_read_paths_and_bypass() {
        let workspace = tempfile::tempdir().expect("workspace");
        let outside = tempfile::tempdir().expect("outside");
        let env = path_under(outside.path(), ".env");
        let cwd = workspace.path().to_string_lossy().into_owned();
        let write = PermissionRequest::from_tool_call(
            "write",
            &json!({ "path": env.to_string_lossy() }),
            &cwd,
        );
        assert!(request_floor_denial(&write, &[workspace.path().to_path_buf()], false).is_some());
        assert!(request_floor_denial(&write, &[workspace.path().to_path_buf()], true).is_none());
        let read = PermissionRequest::from_tool_call(
            "bash",
            &json!({ "command": format!("cat {}", env.display()) }),
            &cwd,
        );
        assert!(request_floor_denial(&read, &[workspace.path().to_path_buf()], false).is_some());
    }

    #[test]
    fn case_insensitive_sensitive_guards_block_mixed_case_credentials() {
        let home = Path::new("/Users/Alice");
        let agent = Path::new("/Users/Alice/.kiana/agent");
        let workspace = vec![PathBuf::from("/Users/Alice/Project")];

        for target in [
            "/users/alice/.SSH/id_rsa",
            "/Users/Alice/.AWS/Credentials",
            "/Users/Alice/.Config/Kiana/auth.json",
            "/users/alice/.KIANA/agent/AUTH.JSON",
            "/Users/Alice/.cache/kiana/codemode/v1/fixture.cwasm",
            "/Users/Alice/.kiana/keys/codemode-cache.key",
            "/Users/Alice/Other/.ENV",
            "/Users/Alice/Other/.Env.Production",
        ] {
            assert!(
                sensitive_path_reason_with_case(
                    Path::new(target),
                    Some(home),
                    Some(agent),
                    &workspace,
                    true,
                )
                .is_some(),
                "{target} must be denied on case-insensitive filesystems"
            );
        }
        assert!(
            sensitive_path_reason_with_case(
                Path::new("/users/alice/project/.ENV.local"),
                Some(home),
                Some(agent),
                &workspace,
                true,
            )
            .is_none()
        );
    }
}
