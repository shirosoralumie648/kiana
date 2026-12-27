//! Session grants have stable, opaque IDs. They never become settings or
//! suggestions for a future session. Match literal argv, tool origin and cwd.
use super::PermissionEngine;
use super::rule_matching::precise_allow_rule_blocked;
use crate::{
    ActionKind, PermissionRequest, ShellKind, ShellRuleSuggestion, resolve_permission_path,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Grant {
    Exact {
        key: String,
        label: String,
    },
    Prefix {
        tool: String,
        cwd: PathBuf,
        words: Vec<String>,
    },
    Network(PathBuf),
    ReadDirectory {
        root: PathBuf,
    },
    Domains {
        patterns: Vec<String>,
        label: String,
        created_ms: u64,
    },
}

#[derive(Default, Debug)]
pub(super) struct SessionRules {
    next: u64,
    rules: BTreeMap<u64, Grant>,
}

impl SessionRules {
    pub(super) fn len(&self) -> usize {
        self.rules.len()
    }
    fn add(&mut self, grant: Grant) {
        if !self.rules.values().any(|g| g == &grant) {
            self.next += 1;
            self.rules.insert(self.next, grant);
        }
    }
}

impl PermissionRequest {
    /// 标记请求来自远端工作区执行后端。
    pub fn with_remote(mut self) -> Self {
        self.remote = true;
        self
    }

    /// Restricted control flow can only be replayed as an exact session grant.
    pub fn session_control_flow(&self) -> bool {
        self.builtin
            && self.action == ActionKind::Execute
            && !self.network
            && self.paths.is_empty()
            && self.shell.as_ref().is_some_and(|analysis| {
                analysis.kind == ShellKind::Posix && crate::shell::simple_control(&analysis.command)
            })
    }

    fn literal_command(&self) -> Option<&[String]> {
        let shell = self.shell.as_ref()?;
        if !self.builtin
            || self.action != ActionKind::Execute
            || shell.kind != ShellKind::Posix
            || !shell.is_simple()
            || self.analysis_incomplete
            || self.network
            || !self.paths.is_empty()
            || !shell
                .command
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b" _+-./:".contains(&c))
            || precise_allow_rule_blocked(self)
        {
            return None;
        }
        let words = &shell.subcommands.first()?.words;
        // Don't let a subsequent invocation replace the tool's configuration,
        // change directories, run an alias, or override an external helper.
        if words.iter().skip(2).any(|arg| {
            matches!(
                arg.as_str(),
                "--config"
                    | "-C"
                    | "--manifest-path"
                    | "--exec-path"
                    | "--ext-diff"
                    | "--output"
                    | "--upload-pack"
                    | "--paginate"
                    | "--allow-dirty"
            ) || arg.starts_with("-Z")
                || arg.starts_with("-C")
                || arg.contains("..")
        }) {
            return None;
        }
        Some(words)
    }

    /// The editor can narrow a parsed suggestion with additional literal
    /// arguments. It cannot remove the subcommand or accept wildcard syntax.
    pub fn suggested_session_prefix(&self) -> Option<String> {
        let words = self.literal_command()?;
        let shell = self.shell.as_ref()?;
        let suggestions = shell.rule_suggestions();
        let ShellRuleSuggestion::Prefix { tokens } = suggestions.first()? else {
            return None;
        };
        (tokens.len() >= 2 && words.starts_with(tokens)).then(|| tokens.join(" "))
    }

    /// Directory offered for a session-scoped read grant on an outside-workspace read.
    ///
    /// `read` authorizes its parent directory; `grep`/`find`/`ls` authorize the
    /// target directory itself when it is a directory, otherwise its parent.
    pub fn session_read_directory(&self) -> Option<PathBuf> {
        if !self.builtin
            || self.remote
            || self.action != ActionKind::Read
            || self.analysis_incomplete
            || !matches!(self.tool_name.as_str(), "read" | "grep" | "find" | "ls")
        {
            return None;
        }
        let raw = self.args.get("path").and_then(|v| v.as_str())?;
        let target = resolve_permission_path(&self.cwd, raw);
        let root = if self.tool_name != "read" && target.is_dir() {
            target
        } else {
            target.parent()?.to_path_buf()
        };
        read_paths_within(self, &root).then_some(root)
    }

    /// Check both the suggested minimum scope and the actual invocation.
    pub fn accepts_session_prefix(&self, prefix: &str) -> bool {
        let Some(minimum) = self.suggested_session_prefix() else {
            return false;
        };
        let Some(argv) = self.literal_command() else {
            return false;
        };
        let words = prefix
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        prefix.len() <= 160
            && words.join(" ") == prefix
            && argv.starts_with(&words)
            && words.len() >= minimum.split_ascii_whitespace().count()
    }
}

impl PermissionEngine {
    fn grants(&self) -> MutexGuard<'_, SessionRules> {
        self.session_allow.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn reusable_in_session(
        &self,
        request: &PermissionRequest,
        mode: crate::PermissionMode,
    ) -> bool {
        mode.is_bypass()
            || request.action != ActionKind::Execute
            || self.can_remember_control_flow(request)
            || !precise_allow_rule_blocked(request)
    }

    /// Only permit exact in-memory grants for the recognized control subset.
    pub fn can_remember_control_flow(&self, request: &PermissionRequest) -> bool {
        !self.deny_instead_of_prompting && request.session_control_flow() && !request.is_dangerous()
    }

    /// Remember an exact request (the default for all existing clients).
    pub fn record_session_allow(&self, request: &PermissionRequest) {
        let label = if let Some(cmd) = &request.command {
            format!("仅此命令 · {cmd}")
        } else {
            format!(
                "仅此操作 · {} · {}",
                request.tool_name,
                request.target_summary()
            )
        };
        self.grants().add(Grant::Exact {
            key: request.approval_key(),
            label,
        });
    }

    /// Record that the user allowed session-wide reads inside one directory.
    pub fn record_session_read_directory(&self, request: &PermissionRequest) -> bool {
        if !self.approval_can_persist(request) {
            return false;
        }
        let Some(root) = request.session_read_directory() else {
            return false;
        };
        self.grants().add(Grant::ReadDirectory { root });
        true
    }

    /// Only a client that explicitly supplied this validated prefix may
    /// create it. The normal deny and protected-path checks still run first.
    pub fn record_session_prefix(&self, request: &PermissionRequest, prefix: &str) -> bool {
        if !request.accepts_session_prefix(prefix) || !self.approval_can_persist(request) {
            return false;
        }
        self.grants().add(Grant::Prefix {
            tool: request.tool_name.clone(),
            cwd: request.cwd.clone(),
            words: prefix.split_ascii_whitespace().map(str::to_owned).collect(),
        });
        true
    }

    /// Clear all grants on a mode change without reusing revoked IDs.
    pub fn clear_session_allow(&self) {
        self.grants().rules.clear();
    }

    /// Return user-facing labels without exposing internal approval keys.
    pub fn session_rules(&self) -> Vec<(u64, String)> {
        self.grants()
            .rules
            .iter()
            .map(|(id, rule)| {
                (
                    *id,
                    match rule {
                        Grant::Prefix { words, .. } => format!("命令前缀 · {}", words.join(" ")),
                        Grant::Network(cwd) => format!("工作区联网 · {}", cwd.display()),
                        Grant::Domains { label, .. } => format!("本会话允许网站 · {label}"),
                        Grant::Exact { label, .. } => label.clone(),
                        Grant::ReadDirectory { root } => {
                            format!("会话可读目录 · {}", root.display())
                        }
                    },
                )
            })
            .collect()
    }

    /// Revoke only the grant whose ID was displayed.
    pub fn revoke_session_rule(&self, id: u64) -> bool {
        self.grants().rules.remove(&id).is_some()
    }

    /// Store the separate sandbox network exception for this workspace.
    pub fn record_shell_network(&self, cwd: &Path) {
        self.grants().add(Grant::Network(cwd.to_owned()));
    }

    /// Is shell networking currently approved in this workspace?
    pub fn shell_network_allowed(&self, cwd: &Path) -> bool {
        self.grants()
            .rules
            .values()
            .any(|g| matches!(g,Grant::Network(path) if path==cwd))
    }

    pub(super) fn grants_snapshot(&self) -> Vec<(u64, Grant)> {
        self.grants()
            .rules
            .iter()
            .map(|(id, grant)| (*id, grant.clone()))
            .collect()
    }

    /// Store per-domain network approval for this session only.
    pub fn record_session_network_domains(
        &self,
        patterns: Vec<String>,
        label: String,
        created_ms: u64,
    ) {
        if patterns.is_empty() {
            return;
        }
        self.grants().add(Grant::Domains {
            patterns,
            label,
            created_ms,
        });
    }

    /// Evaluate an exact request or a previously confirmed argv prefix.
    pub fn is_session_allowed(&self, request: &PermissionRequest) -> bool {
        let key = request.approval_key();
        self.grants().rules.values().any(|g| match g {
            Grant::Exact { key: stored, .. } => stored == &key,
            Grant::Network(_) | Grant::Domains { .. } => false,
            Grant::ReadDirectory { root } => read_paths_within(request, root),
            Grant::Prefix { tool, cwd, words } => {
                request.tool_name == *tool
                    && request.cwd == *cwd
                    && request
                        .literal_command()
                        .is_some_and(|argv| argv.starts_with(words))
            }
        })
    }
}

fn read_paths_within(request: &PermissionRequest, root: &Path) -> bool {
    if !request.builtin
        || request.remote
        || request.action != ActionKind::Read
        || request.analysis_incomplete
        || !matches!(request.tool_name.as_str(), "read" | "grep" | "find" | "ls")
        || request.paths.is_empty()
    {
        return false;
    }
    let roots = [root.to_path_buf()];
    request
        .paths
        .iter()
        .all(|p| crate::request::path_is_inside(p, &roots))
        && request
            .read_paths
            .iter()
            .all(|p| crate::request::path_is_inside(p, &roots))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PermissionMode, PermissionPolicy};
    use serde_json::json;
    fn cmd(command: &str) -> PermissionRequest {
        PermissionRequest::from_tool_call("bash", &json!({"command":command}), "/repo")
    }

    #[test]
    fn only_literal_argv_in_the_same_workspace_can_reuse_a_prefix() {
        let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, "/repo"));
        let command = cmd("cargo test -p kiana-policy");
        assert_eq!(
            command.suggested_session_prefix().as_deref(),
            Some("cargo test")
        );
        assert!(!engine.record_session_prefix(&command, "cargo"));
        assert!(!engine.record_session_prefix(&command, "cargo test -p another"));
        assert!(engine.record_session_prefix(&command, "cargo test"));
        assert!(engine.is_session_allowed(&cmd("cargo test -p kiana-tui")));
        for other in [
            "cargo publish",
            "cargo test2",
            "cargo test; pwd",
            "cargo test | wc",
            "cargo test >x",
            "cargo test $(id)",
            "cargo test --config override",
            "env cargo test",
        ] {
            assert!(!engine.is_session_allowed(&cmd(other)), "{other}");
        }
        let mut different = cmd("cargo test");
        different.cwd = PathBuf::from("/elsewhere");
        assert!(!engine.is_session_allowed(&different));
        let id = engine.session_rules()[0].0;
        assert!(engine.revoke_session_rule(id));
        assert!(!engine.is_session_allowed(&command));
        assert!(engine.record_session_prefix(&command, "cargo test -p kiana-policy"));
        assert!(!engine.revoke_session_rule(id));
        assert!(!engine.is_session_allowed(&cmd("cargo test -p kiana-tui")));
        assert!(engine.is_session_allowed(&command));
    }

    #[test]
    fn control_flow_never_produces_an_argv_prefix() {
        let r = cmd("for i in 1 2 3 4 5 6; do echo line $i; sleep 1; done");
        assert!(r.session_control_flow(), "{r:?}");
        assert!(!r.is_dangerous());
        assert_eq!(r.suggested_session_prefix(), None);
        assert!(cmd("for i in 1; do rm x; done").is_dangerous());
    }

    #[test]
    fn domain_grants_are_session_scoped_and_revocable() {
        let policy = PermissionPolicy::new(PermissionMode::Workspace, "/repo");
        let engine = PermissionEngine::new(policy.clone());
        // 调用方给的说明就是用户在 /permissions 里看到的字，里面要带着网站名。
        engine.record_session_network_domains(
            vec!["registry.npmjs.org".into()],
            "npm（registry.npmjs.org）".into(),
            42,
        );
        let rows = engine.session_network_domain_grants();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, vec!["registry.npmjs.org"]);
        assert!(engine.session_rules()[0].1.contains("registry.npmjs.org"));
        assert!(engine.network_domains_allow_request(&cmd("npm install left-pad"), &policy));
        assert!(!engine.network_domains_allow_request(&cmd("curl https://other.example"), &policy));
        assert!(engine.revoke_session_rule(rows[0].0));
        assert!(!engine.network_domains_allow_request(&cmd("npm install left-pad"), &policy));
    }
}
