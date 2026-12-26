use std::path::{Path, PathBuf};

use crate::path_glob::GlobRoots;
use crate::request::{
    ActionKind, PermissionRequest, canonical_with_missing, normalize_path, path_is_inside,
    path_starts_with,
};

use super::super::{PermissionDecision, PermissionEngine, PermissionRule, RuleDecision};

impl PermissionEngine {
    /// Verifies that a bundled read-only Git inspection call stays inside the authorized
    /// workspace and that no Deny/Ask path rule covers files the Git result may include.
    ///
    /// `scope` is the subtree the Git command is limited to: the request cwd for a
    /// pathless call, or the explicit path filter. Returns `Some(Deny)` when the scope
    /// cannot be proven confined or a Deny rule overlaps; returns `Some(Ask)` (subject to
    /// `denyInsteadOfPrompting`) when an Ask rule overlaps; `None` when safe.
    pub fn path_scope_restriction(
        &self,
        request: &PermissionRequest,
        workspace_root: &Path,
        scope: &[PathBuf],
    ) -> Option<PermissionDecision> {
        let deny = |reason: &str| {
            Some(PermissionDecision::Deny {
                reason: reason.to_owned(),
            })
        };
        if scope.is_empty() {
            return deny("Permission denied: git inspection has no path scope.");
        }
        if !workspace_root.is_absolute() || !request.cwd.is_absolute() {
            return deny(
                "Permission denied: git inspection is not confined to an absolute workspace path.",
            );
        }
        let workspace_roots = [workspace_root.to_path_buf()];
        if !path_is_inside(&request.cwd, &workspace_roots) {
            return deny(
                "Permission denied: git inspection working directory is outside the workspace.",
            );
        }
        let cwd_roots = [request.cwd.clone()];
        if scope
            .iter()
            .any(|path| !path.is_absolute() || !path_is_inside(path, &workspace_roots))
        {
            return deny("Permission denied: git inspection path is outside the workspace.");
        }
        if scope.iter().any(|path| !path_is_inside(path, &cwd_roots))
            || request
                .paths
                .iter()
                .any(|path| !path_is_inside(path, &cwd_roots))
        {
            return deny(
                "Permission denied: git inspection path is outside the working directory.",
            );
        }
        let policy = self
            .policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !path_is_inside(&request.cwd, &policy.workspace_roots)
            || scope
                .iter()
                .any(|path| !path_is_inside(path, &policy.workspace_roots))
        {
            return deny(
                "Permission denied: git inspection path is outside the configured workspace.",
            );
        }
        let roots = GlobRoots {
            workspace_root: policy.workspace_roots.first().map(PathBuf::as_path),
            home: self.glob_home.as_deref(),
        };
        let mut ask: Option<Option<String>> = None;
        for rule in &policy.rules {
            let Some((decision, reason)) = path_rule_restriction(rule, request, scope, &roots)
            else {
                continue;
            };
            match decision {
                RuleDecision::Deny => {
                    return deny(&reason.unwrap_or_else(|| {
                        format!(
                            "Permission denied: git inspection would include a path restricted by a deny rule for tool '{}'.",
                            request.tool_name
                        )
                    }));
                }
                RuleDecision::Ask => {
                    if ask.is_none() {
                        ask = Some(reason);
                    }
                }
                RuleDecision::Allow => {}
            }
        }
        let rule_reason = ask?;
        let reason = rule_reason.clone().unwrap_or_else(|| {
            format!(
                "Ask rule matched for tool '{}' ({}) on a path included in git inspection results.",
                request.tool_name,
                request.action.as_str()
            )
        });
        let mut prompt = request.approval_message();
        if let Some(rule_reason) = rule_reason.as_deref() {
            prompt = format!("{rule_reason}\n\n{prompt}");
        }
        Some(self.enforce_prompt_policy(PermissionDecision::Ask { prompt, reason }))
    }
}

fn path_rule_restriction(
    rule: &PermissionRule,
    request: &PermissionRequest,
    scope: &[PathBuf],
    roots: &GlobRoots<'_>,
) -> Option<(RuleDecision, Option<String>)> {
    let (inner, approved_builtin) = match rule {
        PermissionRule::Approved { rule, builtin } => (rule.as_ref(), Some(*builtin)),
        other => (other, None),
    };
    if approved_builtin.is_some_and(|builtin| builtin != request.builtin) {
        return None;
    }
    let decision = inner.decision();
    if !matches!(decision, RuleDecision::Deny | RuleDecision::Ask) {
        return None;
    }
    let read_scope = |actions: &[ActionKind]| {
        actions.is_empty()
            || actions
                .iter()
                .any(|action| matches!(action, ActionKind::Read | ActionKind::Other))
    };
    let overlaps = match inner {
        PermissionRule::PathPrefix {
            prefix, actions, ..
        } => {
            actions.as_ref().is_none_or(|actions| read_scope(actions))
                && (!prefix.is_absolute() || scope.iter().any(|path| paths_overlap(prefix, path)))
        }
        PermissionRule::PathGlob { pattern, .. } => {
            read_scope(pattern.actions())
                && (!pattern.is_compiled()
                    || pattern
                        .literal_prefix(roots)
                        .is_none_or(|prefix| scope.iter().any(|path| paths_overlap(&prefix, path))))
        }
        _ => false,
    };
    overlaps.then(|| (decision, inner.reason().map(str::to_owned)))
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    if !left.is_absolute() || !right.is_absolute() {
        return true;
    }
    // 先按未折叠 `..` 的原始路径解析符号链接，再归一化比较；反过来会像
    // `path_is_inside` 注释所说，把 `link/../x` 折叠成看似无关的路径。
    let (Some(left_real), Some(right_real)) =
        (canonical_with_missing(left), canonical_with_missing(right))
    else {
        return true;
    };
    let left = normalize_path(&left_real);
    let right = normalize_path(&right_real);
    path_starts_with(&left, &right) || path_starts_with(&right, &left)
}
