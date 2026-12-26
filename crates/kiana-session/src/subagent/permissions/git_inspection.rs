use std::path::PathBuf;

use kiana_policy::{
    PermissionDecision, PermissionEngine, PermissionRequest, PermissionRule, RuleDecision,
    resolve_literal_relative_path,
};

use super::SubagentPermissionContext;

impl SubagentPermissionContext {
    /// 内置只读 Git 检查工具（`git_diff`/`git_status`）的自动放行：
    /// 仅对确认来自内置扩展工厂的工具生效，且结果范围必须留在授权工作区内，
    /// 并逐个检查路径 Deny/Ask 规则是否覆盖结果可能包含的文件。
    pub(super) fn evaluate_bundled_git_inspection(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
    ) -> PermissionDecision {
        const REASON: &str = "Read-only subagent git inspection tool";
        let temporary_allow =
            [
                PermissionRule::tool(request.tool_name.clone(), RuleDecision::Allow)
                    .with_reason(REASON),
            ];
        let allowed = engine.evaluate_with_temporary_allow_rules(request, &temporary_allow, REASON);
        if matches!(allowed, PermissionDecision::Deny { .. }) {
            return allowed;
        }
        let scope = match bundled_git_inspection_scope(request) {
            Ok(scope) => scope,
            Err(denied) => return denied,
        };
        if let Some(restriction) =
            engine.path_scope_restriction(request, &self.workspace_root, &scope)
        {
            return restriction;
        }
        allowed
    }
}

/// Git 工具实际会检查的文件范围。
///
/// 只信工具真正读取的参数：`git_status` 永远只看当前目录，`git_diff` 只认 `path`；
/// 其它路径样式的参数（`file`/`cwd` 等）不会影响 Git 结果，不能被当成缩小后的范围。
fn bundled_git_inspection_scope(
    request: &PermissionRequest,
) -> Result<Vec<PathBuf>, PermissionDecision> {
    if request.tool_name != "git_diff" {
        return Ok(vec![request.cwd.clone()]);
    }
    let Some(value) = request.args.get("path") else {
        return Ok(vec![request.cwd.clone()]);
    };
    let path = value
        .as_str()
        .and_then(|raw| resolve_literal_relative_path(&request.cwd, raw))
        .ok_or_else(|| PermissionDecision::Deny {
            reason: format!(
                "Permission denied: git inspection path filter for '{}' must be a literal relative path inside the working directory.",
                request.tool_name
            ),
        })?;
    Ok(vec![path])
}
