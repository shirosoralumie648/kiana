//! 会话级「用户明确拒绝过的稳定效果」记忆。
//!
//! 存储只在当前会话内存里有效，不持久化、不跨会话。记录和匹配都用
//! [`kiana_policy::effects_for_request`]，同一套效果谓词保证两边口径一致。

use kiana_policy::{DeniedEffect, PermissionRequest, effects_for_request};

/// 一条命中：哪个已拒效果被当前请求的哪个效果命中。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeniedEffectMatch {
    /// 已记录的拒绝效果。
    pub denied: DeniedEffect,
    /// 当前请求里与它冲突的效果。
    pub requested: DeniedEffect,
}

impl DeniedEffectMatch {
    /// 给模型和审批卡看的说明：为什么这次需要重新明确批准。
    pub fn describe(&self) -> String {
        format!(
            "The user previously rejected this effect ({}). This request would do {}; it needs a fresh approval for its current target, action and arguments, and that approval applies to this call only.",
            self.denied.summary(),
            self.requested.summary()
        )
    }
}

/// 审批被拒绝是否算「用户明确拒绝」。
///
/// 取消、断连和桌面取消也复用 `ApprovalOutcome::Denied` 且 `decided_by` 仍是 `user`，
/// 但它们不是用户明确拒绝，不能记成效果拒绝。任务中断（`task_interrupt`）和过期
/// （`policy`）的 `decided_by` 不是 `user`，同样不算。
pub(crate) fn is_explicit_user_rejection(decided_by: Option<&str>, reason: &str) -> bool {
    decided_by == Some("user")
        && !matches!(
            reason.trim(),
            "Worker approval cancelled"
                | "Desktop disconnected"
                | "Permission approval was cancelled."
        )
}

/// 当前会话里用户明确拒绝过的稳定效果。
#[derive(Debug, Default)]
pub struct DeniedEffectStore {
    effects: Vec<DeniedEffect>,
}

impl DeniedEffectStore {
    /// 记录一次用户明确拒绝的请求产生的效果（去重）。
    pub fn record_request(&mut self, request: &PermissionRequest) {
        for effect in effects_for_request(request) {
            if self.effects.contains(&effect) {
                continue;
            }
            self.effects.push(effect);
        }
    }

    /// 当前请求是否命中已记录的效果。
    pub fn match_request(&self, request: &PermissionRequest) -> Option<DeniedEffectMatch> {
        for requested in effects_for_request(request) {
            if let Some(denied) = self
                .effects
                .iter()
                .find(|denied| denied.conflicts_with(&requested))
            {
                return Some(DeniedEffectMatch {
                    denied: denied.clone(),
                    requested,
                });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    fn cwd() -> PathBuf {
        std::env::temp_dir().join("kiana-denied-effect-store-tests")
    }

    fn bash(command: &str) -> PermissionRequest {
        PermissionRequest::from_tool_call("bash", &json!({ "command": command }), cwd())
    }

    #[test]
    fn record_is_deduplicated() {
        let mut store = DeniedEffectStore::default();
        store.record_request(&bash("rm -rf a"));
        store.record_request(&bash("rm -rf a"));
        assert_eq!(store.effects.len(), 1);
    }

    #[test]
    fn describe_names_denied_and_requested_effects() {
        let mut store = DeniedEffectStore::default();
        store.record_request(&bash("rm -rf dir"));
        let matched = store.match_request(&bash("rm -rf dir/sub")).unwrap();
        let text = matched.describe();
        assert!(text.contains(&matched.denied.summary()), "{text}");
        assert!(text.contains(&matched.requested.summary()), "{text}");
        assert!(text.contains("previously rejected this effect"), "{text}");
    }

    #[test]
    fn matches_same_target_ancestor_and_descendant() {
        let mut store = DeniedEffectStore::default();
        store.record_request(&bash("rm -rf dir"));
        assert!(store.match_request(&bash("rm -rf dir")).is_some());
        assert!(store.match_request(&bash("rm -rf dir/sub")).is_some());
        assert!(
            store
                .match_request(&bash("rm -rf dir/sub/file.txt"))
                .is_some()
        );
    }

    #[test]
    fn does_not_match_different_targets() {
        let mut store = DeniedEffectStore::default();
        store.record_request(&bash("rm -rf dir"));
        assert!(store.match_request(&bash("rm -rf other")).is_none());
        assert!(store.match_request(&bash("rm -rf dir2")).is_none());
    }

    #[test]
    fn write_and_delete_do_not_match_each_other() {
        let mut store = DeniedEffectStore::default();
        store.record_request(&bash("rm -rf dir"));
        let write = PermissionRequest::from_tool_call("write", &json!({ "path": "dir" }), cwd());
        assert!(store.match_request(&write).is_none());

        let mut store = DeniedEffectStore::default();
        store.record_request(&write);
        assert!(store.match_request(&bash("rm -rf dir")).is_none());
    }

    #[test]
    fn only_explicit_user_rejections_count() {
        assert!(is_explicit_user_rejection(Some("user"), "no thanks"));
        assert!(is_explicit_user_rejection(Some("user"), ""));
        assert!(!is_explicit_user_rejection(
            Some("user"),
            "Worker approval cancelled"
        ));
        assert!(!is_explicit_user_rejection(
            Some("user"),
            "Desktop disconnected"
        ));
        assert!(!is_explicit_user_rejection(
            Some("user"),
            "Permission approval was cancelled."
        ));
        assert!(!is_explicit_user_rejection(Some("task_interrupt"), "user"));
        assert!(!is_explicit_user_rejection(Some("policy"), "expired"));
        assert!(!is_explicit_user_rejection(None, "no thanks"));
    }
}
