use std::path::{Component, Path, PathBuf};

use crate::command;
use crate::mode::PermissionMode;
use crate::read_only::{ReadOnlyShellConfig, ReadOnlyShellDecision, classify_read_only_shell};
use crate::request::{ActionKind, PermissionRequest, path_is_inside};

use super::{PermissionDecision, PermissionPolicy};

/// 设备/标准流伪路径不参与工作区边界判定（`2>/dev/null` 是常见写法）。
fn is_neutral_io_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    matches!(
        text,
        "/dev/null"
            | "/dev/zero"
            | "/dev/stdin"
            | "/dev/stdout"
            | "/dev/stderr"
            | "/dev/fd/0"
            | "/dev/fd/1"
            | "/dev/fd/2"
    ) || text.starts_with("/proc/self/fd/")
}

/// 所有路径都在工作区内；空集合视为真（命令不显式触达路径）。
///
/// `/dev/null` 等中性路径只对 shell 执行豁免；文件读取必须先解析真实路径。
pub(super) fn paths_within_workspace(paths: &[PathBuf], roots: &[PathBuf]) -> bool {
    paths
        .iter()
        .filter(|path| !is_neutral_io_path(path))
        .all(|path| path_is_inside(path, roots))
}

/// 严格版本：包含中性路径在内，所有路径都必须在工作区内（用于 Read 动作）。
pub(super) fn paths_strictly_within_workspace(paths: &[PathBuf], roots: &[PathBuf]) -> bool {
    paths.iter().all(|path| path_is_inside(path, roots))
}

fn is_plan_session_tool(request: &PermissionRequest) -> bool {
    request.builtin
        && matches!(
            request.tool_name.as_str(),
            "update_plan"
                | "TodoWrite"
                | "EnterPlanMode"
                | "ExitPlanMode"
                | "AskUserQuestion"
                | "wait"
                | "send_message_to_user"
                | "edit_workbench"
                | "peek_artifact"
        )
}

pub(super) fn read_only_decision(
    policy: &PermissionPolicy,
    request: &PermissionRequest,
    config: &ReadOnlyShellConfig,
) -> PermissionDecision {
    match request.action {
        _ if is_plan_session_tool(request) => plan_session_tool_allowed(),
        ActionKind::Read => {
            if !request.analysis_incomplete
                && paths_strictly_within_workspace(&request.paths, &policy.workspace_roots)
                && paths_strictly_within_workspace(&request.read_paths, &policy.workspace_roots)
            {
                PermissionDecision::Allow {
                    reason: "read-only mode allows reads inside the workspace".to_string(),
                }
            } else {
                PermissionDecision::Deny {
                    reason: "read-only mode only allows reads inside the workspace; the target is outside or cannot be proven inside.".to_string(),
                }
            }
        }
        ActionKind::Execute if request.builtin && request.tool_name == "bash" => {
            if request.analysis_incomplete
                || !paths_strictly_within_workspace(&request.read_paths, &policy.workspace_roots)
                || !paths_strictly_within_workspace(&request.paths, &policy.workspace_roots)
            {
                return PermissionDecision::Deny {
                    reason: "shell paths must stay inside the workspace".into(),
                };
            }
            match classify_read_only_shell(request.command.as_deref().unwrap_or_default(), config) {
                ReadOnlyShellDecision::Allow => PermissionDecision::Allow {
                    reason: "read-only shell policy allows the bash command".to_string(),
                },
                ReadOnlyShellDecision::Deny(reason) => PermissionDecision::Deny {
                    reason: format!("bash command is not read-only: {reason}"),
                },
            }
        }
        ActionKind::Network if matches!(request.tool_name.as_str(), "web_fetch" | "web_search") => {
            if request.builtin {
                return PermissionDecision::Allow {
                    reason: "read-only mode allows web queries".to_string(),
                };
            }
            // 同名扩展依然走既有网络审批，显式规则可以授权实际的查询工具。
            base_decision(policy, PermissionMode::Default, request)
        }
        action => PermissionDecision::Deny {
            reason: format!(
                "Permission mode 'read-only' does not allow {} actions (tool '{}').",
                action.as_str(),
                request.tool_name
            ),
        },
    }
}

fn plan_session_tool_allowed() -> PermissionDecision {
    PermissionDecision::Allow {
        reason: "permission mode allows built-in plan session tools".to_string(),
    }
}

pub(super) fn base_decision(
    policy: &PermissionPolicy,
    mode: PermissionMode,
    request: &PermissionRequest,
) -> PermissionDecision {
    if is_plan_session_tool(request) {
        return plan_session_tool_allowed();
    }
    match mode {
        PermissionMode::ReadOnly => unreachable!("read-only permission mode is already handled"),
        PermissionMode::Workspace => workspace_decision(policy, request),
        PermissionMode::Default => match request.action {
            ActionKind::Read => PermissionDecision::Allow {
                reason: "default mode allows reads".to_string(),
            },
            action => PermissionDecision::Ask {
                prompt: request.approval_message(),
                reason: format!(
                    "default mode asks before {} actions (tool '{}').",
                    action.as_str(),
                    request.tool_name
                ),
            },
        },
        PermissionMode::AcceptEdits => match request.action {
            ActionKind::Read => PermissionDecision::Allow {
                reason: "accept-edits mode allows reads".to_string(),
            },
            ActionKind::Write => {
                // `.git` / `.kiana` 与沙箱的只读保护一致：写它们等于写入会在下一次
                // git 命令时执行的代码，不能因为“在工作区内”就自动放行。
                if !request.analysis_incomplete
                    && request.paths_inside(&policy.workspace_roots)
                    && !request
                        .paths
                        .iter()
                        .any(|path| is_protected_subpath(path, &policy.workspace_roots))
                {
                    PermissionDecision::Allow {
                        reason: "write is inside the workspace".to_string(),
                    }
                } else {
                    let reason = if request.analysis_incomplete {
                        "write analysis is incomplete, so the target cannot be proven to be inside the workspace"
                    } else if request
                        .paths
                        .iter()
                        .any(|path| is_protected_subpath(path, &policy.workspace_roots))
                    {
                        "write targets a protected subdirectory (.git/.kiana)"
                    } else {
                        "write is outside the workspace"
                    };
                    PermissionDecision::Ask {
                        prompt: request.approval_message(),
                        reason: reason.to_string(),
                    }
                }
            }
            action => PermissionDecision::Ask {
                prompt: request.approval_message(),
                reason: format!(
                    "accept-edits mode asks before {} actions (tool '{}').",
                    action.as_str(),
                    request.tool_name
                ),
            },
        },
        PermissionMode::BypassPermissions => PermissionDecision::Allow {
            reason: "bypass mode allows every call".to_string(),
        },
    }
}

fn workspace_execution(
    policy: &PermissionPolicy,
    request: &PermissionRequest,
) -> PermissionDecision {
    let untrustworthy = request.analysis_incomplete
        || command::unsafe_leading_env(&request.command_tokens)
        || request.shell.as_ref().is_some_and(|shell| {
            shell
                .subcommands
                .iter()
                .any(|segment| command::unsafe_leading_env(&segment.words))
        })
        || request
            .shell
            .as_ref()
            .is_some_and(|shell| !shell.is_trustworthy())
        || command::has_inline_interpreter_script(&request.command_tokens);
    if untrustworthy && request.session_control_flow() && !request.is_dangerous() {
        // The allowlist parser recognizes a bounded grammar. Keep
        // prompting and never treat the compound script as an argv prefix.
        PermissionDecision::Ask {
            prompt: request.approval_message(),
            reason: "approve this exact shell control flow before execution".to_string(),
        }
    } else if untrustworthy || request.is_dangerous() {
        PermissionDecision::Ask {
        prompt: request.approval_message(),
        reason: "shell command is dangerous or its analysis is incomplete; it cannot be proven to stay inside the workspace".to_string(),
    }
    } else if request.network {
        PermissionDecision::Ask {
            prompt: request.approval_message(),
            reason: "command may access the network".to_string(),
        }
    } else if !paths_within_workspace(&request.paths, &policy.workspace_roots)
        || !paths_within_workspace(&request.read_paths, &policy.workspace_roots)
    {
        PermissionDecision::Ask {
            prompt: request.approval_message(),
            reason: "command reads or writes paths outside the workspace".to_string(),
        }
    } else {
        PermissionDecision::Allow {
            reason: "command runs inside the workspace sandbox".to_string(),
        }
    }
}
fn workspace_decision(
    policy: &PermissionPolicy,
    request: &PermissionRequest,
) -> PermissionDecision {
    match request.action {
        ActionKind::Read => {
            if !request.analysis_incomplete
                && paths_strictly_within_workspace(&request.paths, &policy.workspace_roots)
                && paths_strictly_within_workspace(&request.read_paths, &policy.workspace_roots)
            {
                PermissionDecision::Allow {
                    reason: "read is inside the workspace".to_string(),
                }
            } else {
                let reason = if request.analysis_incomplete {
                    "read analysis is incomplete, so the target cannot be proven to be inside the workspace"
                } else {
                    "read is outside the workspace"
                };
                PermissionDecision::Ask {
                    prompt: request.approval_message(),
                    reason: reason.to_string(),
                }
            }
        }
        ActionKind::Write => {
            if !request.analysis_incomplete
                && request.paths_inside(&policy.workspace_roots)
                && !request
                    .paths
                    .iter()
                    .any(|path| is_protected_subpath(path, &policy.workspace_roots))
            {
                PermissionDecision::Allow {
                    reason: "write is inside the workspace".to_string(),
                }
            } else {
                let reason = if request.analysis_incomplete {
                    "write analysis is incomplete, so the target cannot be proven to be inside the workspace"
                } else if request
                    .paths
                    .iter()
                    .any(|path| is_protected_subpath(path, &policy.workspace_roots))
                {
                    "write targets a protected subdirectory (.git/.kiana)"
                } else {
                    "write is outside the workspace"
                };
                PermissionDecision::Ask {
                    prompt: request.approval_message(),
                    reason: reason.to_string(),
                }
            }
        }
        ActionKind::Execute => workspace_execution(policy, request),
        // SEC-01-02：内建非文件工具（task/skill 等）可以沿用放行语义；由扩展/
        // SDK 注册的工具不是内建能力，默认必须 Ask。它们可以执行宿主侧副作用
        // （部署、远程 API、网络访问），不能仅凭 workspace 模式免审。
        ActionKind::Other if request.builtin => PermissionDecision::Allow {
            reason: "workspace mode allows built-in non-filesystem tools".to_string(),
        },
        ActionKind::Other => PermissionDecision::Ask {
            prompt: request.approval_message(),
            reason: format!(
                "extension tool '{}' requires explicit approval in workspace mode",
                request.tool_name
            ),
        },
        action => PermissionDecision::Ask {
            prompt: request.approval_message(),
            reason: format!(
                "workspace mode asks before {} actions (tool '{}').",
                action.as_str(),
                request.tool_name
            ),
        },
    }
}

/// 路径是否落在工作区里的受保护子目录（`.git` / `.kiana`）。
///
/// 必须按 canonical 路径判断：工作区里的 `link -> .git` 会让词法前缀看起来是 `link`，
/// 实际写入却落在 `.git` 里。
pub(super) fn is_protected_subpath(path: &Path, roots: &[PathBuf]) -> bool {
    is_protected_subpath_with_case(path, roots, crate::path_glob::CASE_INSENSITIVE_PATHS)
}

fn is_protected_subpath_with_case(path: &Path, roots: &[PathBuf], case_insensitive: bool) -> bool {
    let Some(resolved) = crate::request::canonical_with_missing(path) else {
        // 无法解析（链接环等）：按受保护处理，交给用户确认。
        return true;
    };
    roots.iter().any(|root| {
        let root = crate::request::canonical_with_missing(root)
            .unwrap_or_else(|| crate::request::normalize_path(root));
        let Some(relative) =
            crate::path_glob::strip_path_prefix(&resolved, &root, case_insensitive)
        else {
            return false;
        };
        matches!(
            relative.components().next(),
            Some(Component::Normal(name)) if is_protected_name(name, case_insensitive)
        )
    })
}

fn is_protected_name(name: &std::ffi::OsStr, case_insensitive: bool) -> bool {
    kiana_sandbox::DEFAULT_PROTECTED_SUBDIR_NAMES
        .iter()
        .any(|protected| {
            if case_insensitive {
                name.to_string_lossy().eq_ignore_ascii_case(protected)
            } else {
                name == std::ffi::OsStr::new(protected)
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_does_not_call_recognized_control_flow_dangerous_or_auto_grant_it() {
        let policy = PermissionPolicy::new(PermissionMode::Workspace, "/repo");
        for (command, expected) in [
            ("for i in 1 2 3 4 5 6; do echo line $i; sleep 1; done", true),
            ("for i in 1 2; do rm file; done", false),
            ("for i in 1 2; do echo $(unknown); done", false),
        ] {
            let req = PermissionRequest::from_tool_call(
                "bash",
                &serde_json::json!({"command":command}),
                "/repo",
            );
            let PermissionDecision::Ask { reason, .. } = workspace_decision(&policy, &req) else {
                panic!("compound script must be reviewed");
            };
            assert_eq!(
                reason == "approve this exact shell control flow before execution",
                expected,
                "{command} {reason}"
            );
        }
    }

    #[test]
    fn case_insensitive_protected_subpaths_block_mixed_case_git_and_kiana() {
        let roots = vec![PathBuf::from("/Workspace/Repo")];
        for target in [
            "/Workspace/Repo/.GIT/hooks/pre-commit",
            "/workspace/repo/.Git/config",
            "/workspace/repo/.KIANA/settings.json",
        ] {
            assert!(
                is_protected_subpath_with_case(Path::new(target), &roots, true),
                "{target} must be protected on case-insensitive filesystems"
            );
        }
        assert!(!is_protected_subpath_with_case(
            Path::new("/Workspace/Repo/.GIT/config"),
            &roots,
            false
        ));
        assert!(!is_protected_subpath_with_case(
            Path::new("/workspace/repo/src/main.rs"),
            &roots,
            true
        ));
    }
}
