//! `/permissions` network domain listing and subcommands.
//!
//! Lists per-session and per-project website grants with scope and time, and
//! lets the user enable package presets or exact domains, or revoke a grant.

use super::*;
use crate::agent_session::network_approval::{
    PROJECT_REASON_PREFIX, current_ms, has_project_domain_rule, refresh_project_domains,
};
use kiana_config::settings::permissions::{append_rule_to_permissions, local_settings_path};
use kiana_policy::{RuleDecision, package_preset, validate_exact_domain};
use kiana_sandbox::SandboxType;

const PANEL_USAGE: &str = "用法：\n  /permissions                              查看放行过的网站\n  /permissions allow npm|pypi|crates|github [--project]\n  /permissions allow-domain <域名> [--project]\n  /permissions revoke-domain <域名>\n  /permissions revoke-session <编号>";
const UNSUPPORTED_BACKEND: &str =
    "当前沙箱后端不支持按网站隔离（仅 Linux bubblewrap 支持）；可在确认卡批准本次整次联网。";

enum PanelAction {
    List,
    AllowPreset { name: String, project: bool },
    AllowDomain { domain: String, project: bool },
    RevokeDomain { domain: String },
    RevokeSession { id: u64 },
}

fn parse_panel_args(args: &str) -> Result<PanelAction, String> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let Some((head, rest)) = tokens.split_first() else {
        return Ok(PanelAction::List);
    };
    match *head {
        "allow" | "allow-domain" => {
            let mut project = false;
            let mut positional = Vec::new();
            for token in rest {
                if *token == "--project" {
                    project = true;
                } else if token.starts_with("--") {
                    return Err(PANEL_USAGE.to_string());
                } else {
                    positional.push(*token);
                }
            }
            if positional.len() != 1 {
                return Err(PANEL_USAGE.to_string());
            }
            let value = positional[0].to_string();
            if *head == "allow" {
                Ok(PanelAction::AllowPreset {
                    name: value,
                    project,
                })
            } else {
                Ok(PanelAction::AllowDomain {
                    domain: value,
                    project,
                })
            }
        }
        "revoke-domain" => {
            if rest.len() != 1 {
                return Err(PANEL_USAGE.to_string());
            }
            Ok(PanelAction::RevokeDomain {
                domain: rest[0].to_string(),
            })
        }
        "revoke-session" => {
            if rest.len() != 1 {
                return Err(PANEL_USAGE.to_string());
            }
            let id = rest[0]
                .parse::<u64>()
                .map_err(|_| format!("无效的会话放行编号：{}。\n{PANEL_USAGE}", rest[0]))?;
            Ok(PanelAction::RevokeSession { id })
        }
        _ => Err(PANEL_USAGE.to_string()),
    }
}

pub(super) fn format_time(ms: u64) -> String {
    if ms == 0 {
        return "未知时间".to_string();
    }
    chrono::DateTime::from_timestamp_millis(ms as i64)
        .map(|utc| {
            utc.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "未知时间".to_string())
}

impl AgentSession {
    fn per_domain_backend(&self) -> bool {
        self.core.sandbox_manager().is_some_and(|manager| {
            manager.sandbox_type() == SandboxType::LinuxBubblewrap
                && manager.policy().requires_sandbox()
        })
    }

    /// Handle `/permissions <args>` in terminal/headless text mode.
    pub fn permissions_command(&self, args: &str) -> Result<String, String> {
        match parse_panel_args(args)? {
            PanelAction::List => Ok(self.permissions_network_lines().join("\n")),
            PanelAction::AllowPreset { name, project } => {
                let Some((label, patterns)) = package_preset(&name) else {
                    return Err(format!(
                        "未知包源：{name}。可用：npm、pypi、crates、github。"
                    ));
                };
                self.grant_domains(&patterns, label, project)
            }
            PanelAction::AllowDomain { domain, project } => {
                let host = validate_exact_domain(&domain)?;
                let label = host.clone();
                self.grant_domains(&[host], &label, project)
            }
            PanelAction::RevokeDomain { domain } => self.revoke_project_domain(&domain),
            PanelAction::RevokeSession { id } => {
                if self.revoke_session_permission(id) {
                    Ok(format!("已撤销会话放行 #{id}。"))
                } else {
                    Err(format!("找不到会话放行 #{id}（可能已撤销或权限已变化）。"))
                }
            }
        }
    }

    fn grant_domains(
        &self,
        patterns: &[String],
        label: &str,
        project: bool,
    ) -> Result<String, String> {
        if !self.per_domain_backend() {
            return Err(UNSUPPORTED_BACKEND.to_string());
        }
        if !project {
            let engine = lock(&self.core.permissions)
                .clone()
                .ok_or_else(|| "权限引擎未启用。".to_string())?;
            engine.record_session_network_domains(
                patterns.to_vec(),
                label.to_string(),
                current_ms(),
            );
            return Ok(format!(
                "已在本会话允许：{}（/permissions 可查看，/permissions revoke-session <编号> 可撤销）。",
                patterns.join("、")
            ));
        }
        if !self.core.settings_manager.is_project_trusted() {
            return Err("项目未受信任，不能写入项目本地权限设置。".to_string());
        }
        let mut exact = Vec::new();
        for pattern in patterns {
            exact.push(validate_exact_domain(pattern)?);
        }
        let reason = format!("{PROJECT_REASON_PREFIX}{}", current_ms());
        let write = self
            .core
            .settings_manager
            .update_local_permissions(|permissions| {
                let previous = permissions.clone();
                for host in &exact {
                    if !has_project_domain_rule(permissions, host) {
                        let rule = PermissionRule::Domain {
                            host: host.clone(),
                            decision: RuleDecision::Allow,
                            reason: Some(reason.clone()),
                        };
                        append_rule_to_permissions(permissions, &rule.to_settings_value())?;
                    }
                }
                Ok(*permissions != previous)
            });
        if let Err(error) = write {
            return Err(format!("Could not save the local permission rule: {error}"));
        }
        if let Some(engine) = lock(&self.core.permissions).clone() {
            refresh_project_domains(&self.core, &engine);
        }
        Ok(format!(
            "已在本项目一直允许：{}（写入 {}）。",
            exact.join("、"),
            local_settings_path(Path::new(&self.core.cwd)).display()
        ))
    }

    /// Project domain grants for the `/permissions` picker: `(host, detail)`.
    pub fn project_network_domain_rows(&self) -> Vec<(String, String)> {
        let Some(engine) = lock(&self.core.permissions).clone() else {
            return Vec::new();
        };
        refresh_project_domains(&self.core, &engine);
        let local_path = local_settings_path(Path::new(&self.core.cwd));
        engine
            .project_network_domains()
            .into_iter()
            .map(|grant| {
                (
                    grant.host,
                    format!(
                        "范围: 本项目（{}）· 时间: {}",
                        local_path.display(),
                        format_time(grant.created_ms)
                    ),
                )
            })
            .collect()
    }

    /// Revoke one persisted project domain grant.
    pub fn revoke_project_domain(&self, domain: &str) -> Result<String, String> {
        let host = validate_exact_domain(domain)?;
        if !self.core.settings_manager.is_project_trusted() {
            return Err("项目未受信任，不能修改项目本地权限设置。".to_string());
        }
        let mut removed = false;
        let write =
            self.core
                .settings_manager
                .update_local_permissions(|permissions| {
                    let Some(rules) = permissions
                        .get_mut("rules")
                        .and_then(JsonValue::as_array_mut)
                    else {
                        return Ok(false);
                    };
                    let before = rules.len();
                    rules.retain(|rule| {
                        let matched =
                            rule.get("decision").and_then(JsonValue::as_str) == Some("allow")
                                && rule.get("domain").and_then(JsonValue::as_str).is_some_and(
                                    |value| {
                                        value
                                            .trim()
                                            .trim_end_matches('.')
                                            .eq_ignore_ascii_case(&host)
                                    },
                                )
                                && rule.get("reason").and_then(JsonValue::as_str).is_some_and(
                                    |reason| reason.starts_with(PROJECT_REASON_PREFIX),
                                );
                        !matched
                    });
                    removed = rules.len() != before;
                    Ok(removed)
                });
        if let Err(error) = write {
            return Err(format!("Could not save the local permission rule: {error}"));
        }
        if !removed {
            return Err(format!("本项目没有网站放行记录：{host}"));
        }
        if let Some(engine) = lock(&self.core.permissions).clone() {
            refresh_project_domains(&self.core, &engine);
        }
        Ok(format!("已撤销本项目的网站放行：{host}。"))
    }

    /// Lines appended to the `/permissions` report for website grants.
    pub fn permissions_network_lines(&self) -> Vec<String> {
        let mut lines = vec!["  network domains:".to_string()];
        let supported = self.per_domain_backend();
        lines.push(format!(
            "    per-site isolation: {}",
            if supported {
                "enabled (Linux bubblewrap managed proxy)"
            } else {
                "unsupported (only Linux bubblewrap); approvals allow whole-invocation network"
            }
        ));
        let Some(engine) = lock(&self.core.permissions).clone() else {
            lines.push("    permission engine: off".to_string());
            return lines;
        };
        refresh_project_domains(&self.core, &engine);
        let session = engine.session_network_domain_grants();
        lines.push(format!(
            "    本会话:{}",
            if session.is_empty() { " (none)" } else { "" }
        ));
        for (id, patterns, created_ms) in session {
            lines.push(format!(
                "      {} · 范围: 本会话 · 时间: {} · id: {}（/permissions revoke-session {}）",
                patterns.join("、"),
                format_time(created_ms),
                id,
                id
            ));
        }
        let project = engine.project_network_domains();
        let has_project = !project.is_empty();
        let local_path = local_settings_path(Path::new(&self.core.cwd));
        lines.push(format!(
            "    本项目:{}",
            if !has_project { " (none)" } else { "" }
        ));
        for grant in project {
            lines.push(format!(
                "      {} · 范围: 本项目（{}）· 时间: {}（/permissions revoke-domain {}）",
                grant.host,
                local_path.display(),
                format_time(grant.created_ms),
                grant.host
            ));
        }
        let active = engine.all_network_domain_patterns();
        let session_patterns = engine.session_network_domain_patterns();
        let mut closed = Vec::new();
        for name in ["npm", "pypi", "crates", "github"] {
            let Some((label, patterns)) = package_preset(name) else {
                continue;
            };
            let covered = |source: &[String]| {
                patterns.iter().all(|target| {
                    source
                        .iter()
                        .any(|rule| kiana_policy::network_pattern_matches(rule, target))
                })
            };
            let state = if !covered(&active) {
                closed.push(name);
                continue;
            } else if covered(&session_patterns) {
                "已开启（本会话）"
            } else {
                "已开启（本项目）"
            };
            lines.push(format!("    包源 {name} = {label}: {state}"));
        }
        if !closed.is_empty() {
            lines.push(format!(
                "    没放行的包源: {}（/permissions allow <名字>）",
                closed.join("、")
            ));
        }
        if !supported && (has_project || !engine.session_network_domain_grants().is_empty()) {
            lines.push(
                "    注意：当前后端不按网站隔离，这些规则只用于匹配询问，不会按站限制网络。"
                    .to_string(),
            );
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_allow_presets_and_domains() {
        assert!(matches!(parse_panel_args(""), Ok(PanelAction::List)));
        assert!(matches!(
            parse_panel_args("allow npm"),
            Ok(PanelAction::AllowPreset { ref name, project: false }) if name == "npm"
        ));
        assert!(matches!(
            parse_panel_args("allow pypi --project"),
            Ok(PanelAction::AllowPreset { ref name, project: true }) if name == "pypi"
        ));
        assert!(matches!(
            parse_panel_args("allow-domain --project Example.COM"),
            Ok(PanelAction::AllowDomain { ref domain, project: true }) if domain == "Example.COM"
        ));
    }

    #[test]
    fn parses_revocations_and_rejects_bad_input() {
        assert!(matches!(
            parse_panel_args("revoke-domain registry.npmjs.org"),
            Ok(PanelAction::RevokeDomain { ref domain }) if domain == "registry.npmjs.org"
        ));
        assert!(matches!(
            parse_panel_args("revoke-session 7"),
            Ok(PanelAction::RevokeSession { id: 7 })
        ));
        assert!(parse_panel_args("revoke-session nope").is_err());
        assert!(parse_panel_args("allow").is_err());
        assert!(parse_panel_args("allow npm pypi").is_err());
        assert!(parse_panel_args("allow --project").is_err());
        assert!(parse_panel_args("revoke-domain a b").is_err());
        assert!(parse_panel_args("unknown").is_err());
    }

    #[test]
    fn time_formats_known_and_unknown() {
        assert_eq!(format_time(0), "未知时间");
        assert_eq!(format_time(1_700_000_000_000).len(), 16);
    }
}
