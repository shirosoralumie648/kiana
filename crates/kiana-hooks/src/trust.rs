//! 逐条 hook 的内容哈希与加载时的信任门控。

use std::collections::HashSet;
use std::fmt::Write as _;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{HookConfigDiagnostic, HookConfigLoad, HookEvent, HookSource, HooksConfig};

/// 审批哈希的版本。版本变更后，同一配置需要重新审批。
#[derive(Debug, Clone, Copy)]
pub struct TrustHasher {
    version: u32,
}

impl Default for TrustHasher {
    fn default() -> Self {
        Self::with_version(Self::HASH_VERSION)
    }
}

impl TrustHasher {
    /// 当前哈希输入的版本。
    pub const HASH_VERSION: u32 = 1;

    /// 指定哈希版本，供版本切换验证使用。
    pub const fn with_version(version: u32) -> Self {
        Self { version }
    }

    /// 使用原始配置字符串计算内容哈希。无法构造规范输入时返回 `None`。
    pub fn hash(self, event: HookEvent, matcher: Option<&str>, handler: &Value) -> Option<String> {
        let handler = handler.as_object()?;
        let kind = match handler.get("type") {
            Some(kind) => kind.as_str()?,
            None => "command",
        };
        let payload_key = match kind {
            "command" | "prompt" => kind,
            "http" => "url",
            _ => return None,
        };
        let payload = handler.get(payload_key)?.as_str()?;
        let condition = match handler.get("if") {
            None | Some(Value::Null) => None,
            Some(condition) => Some(condition.as_str()?),
        };
        let input = json!({
            "v": self.version,
            "event": event.as_str(),
            "matcher": matcher,
            "type": kind,
            "if": condition,
            "payload": payload,
        });
        let bytes = kiana_json::stringify(&input);
        let digest = Sha256::digest(bytes.as_bytes());
        let mut hash = String::with_capacity(digest.len() * 2);
        for byte in digest {
            let _ = write!(hash, "{byte:02x}");
        }
        Some(hash)
    }
}

/// 加载时的信任判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookTrustStatus {
    /// 项目来源尚未受信。
    UntrustedSource,
    /// 内容尚未批准。
    PendingApproval,
    /// 内容审批关闭或哈希已批准。
    Allowed,
    /// 管理员提供的 hook。
    Managed,
}

/// 会话使用的内容审批设置。
#[derive(Debug, Default)]
pub struct HookTrust<'a> {
    require_approval: bool,
    approved: HashSet<&'a str>,
    hasher: TrustHasher,
}

impl<'a> HookTrust<'a> {
    /// 建立内容审批集合。无效哈希不会获得信任。
    pub fn new(require_approval: bool, approved: impl IntoIterator<Item = &'a str>) -> Self {
        Self::with_hasher(require_approval, approved, TrustHasher::default())
    }

    /// 用指定版本计算内容哈希。已保存的审批只适用于当前版本。
    pub fn with_hasher(
        require_approval: bool,
        approved: impl IntoIterator<Item = &'a str>,
        hasher: TrustHasher,
    ) -> Self {
        Self {
            require_approval,
            approved: approved
                .into_iter()
                .filter(|hash| is_valid_hash(hash))
                .collect(),
            hasher,
        }
    }

    /// 先判断项目来源，再核对内容哈希。
    pub fn check(
        &self,
        source: HookSource,
        project_trusted: bool,
        hash: Option<&str>,
    ) -> HookTrustStatus {
        if source.requires_trust() && !project_trusted {
            HookTrustStatus::UntrustedSource
        } else if source.is_managed() {
            HookTrustStatus::Managed
        } else if !self.require_approval
            || (self.hasher.version == TrustHasher::HASH_VERSION
                && hash.is_some_and(|hash| self.approved.contains(hash)))
        {
            HookTrustStatus::Allowed
        } else {
            HookTrustStatus::PendingApproval
        }
    }

    /// 解析已通过来源检查的 hooks，保留配置诊断并移除待审批的条目。
    pub fn load(&self, source: HookSource, hooks: &Value) -> HookConfigLoad {
        let mut load = HooksConfig::from_value(hooks);
        if !self.approved.is_empty() && self.hasher.version != TrustHasher::HASH_VERSION {
            load.diagnostics.push(
                HookConfigDiagnostic::new(
                    None,
                    format!(
                        "Stored hook approvals use hash version {}; active version {} requires reapproval",
                        TrustHasher::HASH_VERSION,
                        self.hasher.version
                    ),
                )
                .with_code("hook_trust_version_mismatch")
                .with_path("hookTrust"),
            );
        }
        if self.check(source, true, None) != HookTrustStatus::PendingApproval || load.is_empty() {
            return load;
        }

        // 先按原始位置解析，避免把非法配置误报为待审批。
        let all_invalid_paths = invalid_paths(&load.diagnostics);
        let mut pending = Vec::new();
        let mut removed = false;
        let mut filtered = hooks.clone();
        let Some(events) = filtered.as_object_mut() else {
            return load;
        };
        let mut seen = HashSet::new();
        let aliases: HashSet<_> = events
            .keys()
            .filter_map(|name| HookEvent::from_name(name))
            .filter(|event| !seen.insert(*event))
            .collect();
        for (name, groups) in events {
            // 解析诊断使用规范事件名。存在大小写别名时分别定位，避免路径碰撞。
            let alias_load;
            let alias_invalid_paths;
            let (Some(event), Some(groups)) = (HookEvent::from_name(name), groups.as_array_mut())
            else {
                continue;
            };
            let invalid_paths = if aliases.contains(&event) {
                alias_load = HooksConfig::from_value(&json!({(name): groups}));
                alias_invalid_paths = invalid_paths(&alias_load.diagnostics);
                &alias_invalid_paths
            } else {
                &all_invalid_paths
            };
            for (index, group) in groups.iter_mut().enumerate() {
                let group_path = format!("hooks.{event}.{index}");
                let Some(group) = group.as_object_mut() else {
                    continue;
                };
                let matcher = group
                    .get("matcher")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let Some(handlers) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                    continue;
                };
                let mut index = 0;
                handlers.retain(|handler| {
                    let path = format!("{group_path}.hooks.{index}");
                    index += 1;
                    let hash = self.hasher.hash(event, matcher.as_deref(), handler);
                    if self.check(source, true, hash.as_deref()) == HookTrustStatus::Allowed {
                        return true;
                    }
                    removed = true;
                    if !invalid_paths.contains(group_path.as_str())
                        && !invalid_paths.contains(path.as_str())
                    {
                        pending.push(
                            HookConfigDiagnostic::new(
                                Some(event),
                                format!("pendingApproval: {source} hook at {path} requires content approval"),
                            )
                            .with_code("pendingApproval")
                            .with_path(path),
                        );
                    }
                    false
                });
            }
        }
        if removed {
            load.config = HooksConfig::from_value(&filtered).config;
            load.diagnostics.extend(pending);
        }
        load
    }
}

fn invalid_paths(diagnostics: &[HookConfigDiagnostic]) -> HashSet<&str> {
    diagnostics
        .iter()
        .flat_map(|diagnostic| {
            let path = diagnostic.path.as_str();
            [Some(path), path.rsplit_once('.').map(|(parent, _)| parent)]
        })
        .flatten()
        .collect()
}

/// 校验设置中存储的 SHA-256 小写十六进制字符串。
pub fn is_valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable_and_normalized() {
        let handler = kiana_json::parse(
            r#"{
            "if": "Bash(echo:*)",
            "command": " echo 雪  "
        }"#,
        )
        .unwrap();
        let variant = kiana_json::parse(
            r#"{"asyncRewake":true,"timeout":12,"once":true,
            "type":"command","command":" echo 雪  ","if":"Bash(echo:*)","async":true,
            "statusMessage":"working"}"#,
        )
        .unwrap();
        let hasher = TrustHasher::default();
        let hash = |hook: &Value| {
            hasher
                .hash(HookEvent::PreToolUse, Some("bash"), hook)
                .unwrap()
        };
        assert_eq!(
            hash(&handler),
            "e6bc0c2fcd980a5433975f30b7b233b5021cbffea1b38b8960a240b7d6c3902e"
        );
        assert_eq!(hash(&handler), hash(&variant));
        for (field, value) in [("command", "echo 雪"), ("if", "Bash(printf:*)")] {
            let mut edited = variant.clone();
            edited[field] = json!(value);
            assert_ne!(hash(&handler), hash(&edited));
        }
    }

    #[test]
    fn hash_preserves_prompt_http_and_matcher_text() {
        let hasher = TrustHasher::default();
        for (kind, key, original, edited) in [
            ("prompt", "prompt", " check ", "check"),
            ("http", "url", "https://example.com", "https://example.com/"),
        ] {
            let hook = json!({"type":kind, (key): original});
            let old_hash = hasher.hash(HookEvent::Stop, None, &hook).unwrap();
            let new_hash = hasher.hash(HookEvent::Stop, None, &json!({"type":kind, (key):edited}));
            assert!(is_valid_hash(&old_hash));
            assert_ne!(Some(&old_hash), new_hash.as_ref());
            assert_ne!(
                Some(&old_hash),
                hasher.hash(HookEvent::Stop, Some("*"), &hook).as_ref()
            );
            assert_ne!(
                Some(&old_hash),
                hasher.hash(HookEvent::SessionStart, None, &hook).as_ref()
            );
        }
    }

    #[test]
    fn hash_version_change_invalidates_entries() {
        let handler = json!({"command":"true"});
        let hash = |hasher: TrustHasher| hasher.hash(HookEvent::Stop, None, &handler).unwrap();
        let approved = hash(TrustHasher::default());
        let updated = hash(TrustHasher::with_version(2));
        let trust = HookTrust::new(true, [approved.as_str()]);
        assert_eq!(
            trust.check(HookSource::User, true, Some(&updated)),
            HookTrustStatus::PendingApproval
        );
        assert_eq!(
            trust.check(HookSource::Project, false, Some(&approved)),
            HookTrustStatus::UntrustedSource
        );
        assert_eq!(
            trust.check(HookSource::Project, true, Some(&approved)),
            HookTrustStatus::Allowed
        );
        assert_eq!(
            trust.check(HookSource::Policy, false, None),
            HookTrustStatus::Managed
        );
    }

    #[test]
    fn invalid_entries_do_not_bypass_approval_at_a_shared_event_path() {
        let hooks = json!({
            "SessionStart": [{"hooks": [{"type": false}]}],
            "sessionstart": [{"hooks": [{"command": "true"}]}]
        });
        let loaded = HookTrust::new(true, []).load(HookSource::User, &hooks);
        assert!(loaded.is_empty());
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "hook_config_invalid_type")
        );
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "pendingApproval")
        );
    }
}
