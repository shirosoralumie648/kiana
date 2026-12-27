//! Per-domain network approval cards, one-shot grants and execution scopes.
//!
//! The permission engine decides whether a request is allowed, asked or denied.
//! This module turns an approved network card into either a per-domain managed
//! proxy scope (Linux bubblewrap only) or, for backends without per-domain
//! isolation, an explicit whole-invocation network retry.

use std::time::Instant;

use kiana_config::settings::permissions::{
    append_rule_to_permissions, local_settings_path, read_permissions_file,
};
use kiana_policy::{
    ActionKind, NetworkDomainSuggestion, OneShotNetworkGrant, ProjectDomainGrant, RuleDecision,
    suggest_network_domains, validate_exact_domain,
};
use kiana_sandbox::{NetworkPolicy, SandboxError, SandboxManager, SandboxType};

use super::*;

pub(in crate::agent_session) const PROJECT_REASON_PREFIX: &str = "kiana-domain-grant:v1:";
const NO_CREDENTIAL_MESSAGE: &str = "无法为这次联网请求创建沙箱放行凭证。";

/// Current Unix time in milliseconds.
pub(in crate::agent_session) fn current_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_project_domain_grants(permissions: Option<&JsonValue>) -> Vec<ProjectDomainGrant> {
    let mut grants = Vec::new();
    let Some(rules) = permissions
        .and_then(|value| value.get("rules"))
        .and_then(JsonValue::as_array)
    else {
        return grants;
    };
    for rule in rules {
        if rule.get("decision").and_then(JsonValue::as_str) != Some("allow") {
            continue;
        }
        let Some(host) = rule.get("domain").and_then(JsonValue::as_str) else {
            continue;
        };
        let Some(stamp) = rule
            .get("reason")
            .and_then(JsonValue::as_str)
            .and_then(|reason| reason.strip_prefix(PROJECT_REASON_PREFIX))
        else {
            continue;
        };
        let Ok(host) = validate_exact_domain(host) else {
            continue;
        };
        if grants
            .iter()
            .any(|grant: &ProjectDomainGrant| grant.host == host)
        {
            continue;
        }
        grants.push(ProjectDomainGrant {
            host,
            created_ms: stamp.trim().parse().unwrap_or(0),
        });
    }
    grants
}

pub(in crate::agent_session) fn project_domain_grants(
    settings: &SettingsManager,
    cwd: &Path,
) -> Vec<ProjectDomainGrant> {
    if !settings.is_project_trusted() {
        return Vec::new();
    }
    match read_permissions_file(&local_settings_path(cwd)) {
        Ok(permissions) => parse_project_domain_grants(permissions.as_ref()),
        Err(_) => Vec::new(),
    }
}

pub(in crate::agent_session) fn has_project_domain_rule(
    permissions: &JsonValue,
    host: &str,
) -> bool {
    permissions
        .get("rules")
        .and_then(JsonValue::as_array)
        .is_some_and(|rules| {
            rules.iter().any(|rule| {
                rule.get("decision").and_then(JsonValue::as_str) == Some("allow")
                    && rule
                        .get("domain")
                        .and_then(JsonValue::as_str)
                        .is_some_and(|domain| {
                            domain
                                .trim()
                                .trim_end_matches('.')
                                .eq_ignore_ascii_case(host)
                        })
                    && rule
                        .get("reason")
                        .and_then(JsonValue::as_str)
                        .is_some_and(|reason| reason.starts_with(PROJECT_REASON_PREFIX))
            })
        })
}

/// Reload persisted project domain grants into the engine.
pub(in crate::agent_session) fn refresh_project_domains(core: &Core, engine: &PermissionEngine) {
    let cwd = Path::new(&core.cwd);
    engine.set_project_network_domains(project_domain_grants(&core.settings_manager, cwd));
}

/// Keep only plaintext-HTTP candidates that are exact members of `patterns`.
fn domain_http_for(patterns: &[String], http_candidates: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for candidate in http_candidates {
        let Ok(canonical) = validate_exact_domain(candidate) else {
            continue;
        };
        if patterns.iter().any(|pattern| pattern == &canonical) && !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    out
}

/// Full rule text shown on a per-domain network approval card.
pub(in crate::agent_session) fn network_card_reason(
    suggestion: &NetworkDomainSuggestion,
    base_reason: &str,
    can_persist: bool,
) -> String {
    let mut text = format!(
        "{base_reason}\n将访问的网站：{}。\n规则：默认只允许这些网站的 HTTPS（443 端口）；换用 IP、跳转到其他网站或安装脚本里再联网都会被代理拦下。",
        suggestion.patterns.join("、")
    );
    if !suggestion.http_domains.is_empty() {
        text.push_str(&format!(
            "\n其中 {} 另允许明文 HTTP（80 端口）。",
            suggestion.http_domains.join("、")
        ));
    }
    if can_persist {
        text.push_str(
            "\n批准后本次直接在允许访问这些网站的代理环境中运行，不再重跑。\n本会话允许只记在当前会话；这个项目一直允许只把精确域名写入 <项目>/.kiana/settings.local.json。可在 /permissions 查看和撤销。",
        );
    } else {
        text.push_str(
            "\n批准后本次直接在允许访问这些网站的代理环境中运行，不再重跑。\n这次只能本次允许，不会记住授权。",
        );
    }
    text
}

fn per_domain_backend(manager: &SandboxManager) -> bool {
    manager.sandbox_type() == SandboxType::LinuxBubblewrap
        && manager.policy().requires_sandbox()
        && matches!(
            manager.policy().network_policy(),
            NetworkPolicy::Disabled | NetworkPolicy::ProxyOnly { .. }
        )
}

fn persistent_allowed(engine: &PermissionEngine, request: &PermissionRequest) -> bool {
    !request.is_dangerous()
        && !request.analysis_incomplete
        && request
            .shell
            .as_ref()
            .is_some_and(|shell| shell.is_trustworthy())
        && engine.mode() != PermissionMode::ReadOnly
        && !engine.mode().is_bypass()
        && engine.authorization_denial(request).is_none()
}

impl Core {
    /// Adjust the card reason and offered scopes for network shell requests.
    pub(in crate::agent_session) fn network_card_adjustment(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        reason: String,
        default_scopes: Vec<PermissionScopeKind>,
    ) -> (String, Vec<PermissionScopeKind>, bool) {
        let Some(manager) = self.sandbox_manager() else {
            return (reason, default_scopes, false);
        };
        if !manager.sandbox_type().is_sandboxed()
            || !manager.policy().requires_sandbox()
            || !request.builtin
            || request.tool_name != "bash"
            || request.action != ActionKind::Execute
            || !(request.network || !request.hosts.is_empty())
            || engine.mode() == PermissionMode::ReadOnly
            || engine.mode().is_bypass()
            || engine.authorization_denial(request).is_some()
        {
            return (reason, default_scopes, false);
        }
        let persistent = persistent_allowed(engine, request)
            && !self.private_content_gate_applies(engine, request);
        if per_domain_backend(&manager)
            && let Some(suggestion) = suggest_network_domains(request)
        {
            refresh_project_domains(self, engine);
            let mut scopes = Vec::new();
            if persistent {
                scopes.push(PermissionScopeKind::Session);
                if !suggestion.exact_domains().is_empty()
                    && self.settings_manager.is_project_trusted()
                {
                    scopes.push(PermissionScopeKind::Project);
                }
            }
            return (
                network_card_reason(&suggestion, &reason, persistent),
                scopes,
                true,
            );
        }
        let explanation = if per_domain_backend(&manager) {
            "无法从命令中识别要访问的网站，当前后端不能按网站放行。\n批准后本次允许整次联网（保留文件隔离），不再重跑。"
        } else {
            "当前沙箱后端不支持按网站隔离。\n批准后本次允许整次联网（沙箱外直连，文件隔离保持不变），不再重跑。"
        };
        if manager.approved_network_retry().is_ok() {
            return (format!("{reason}\n{explanation}"), Vec::new(), true);
        }
        (reason, default_scopes, false)
    }

    /// Complete a network card decision: persist the grant, store the
    /// one-shot token and return an optional refusal message.
    pub(in crate::agent_session) async fn finish_network_domain_card(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        decision: ApprovalDecision,
        tool_call_id: Option<&str>,
    ) -> Option<String> {
        let manager = self.sandbox_manager();
        let suggestion = manager
            .as_deref()
            .filter(|manager| per_domain_backend(manager))
            .and_then(|_| suggest_network_domains(request))
            .filter(|suggestion| !suggestion.patterns.is_empty());
        let full_access = suggestion.is_none()
            && manager
                .as_deref()
                .is_some_and(|manager| manager.approved_network_retry().is_ok());
        let key = network_once_key(tool_call_id, request);
        let command = request.command.clone().unwrap_or_default();
        let persistent = persistent_allowed(engine, request)
            && !self.private_content_gate_applies(engine, request);
        let store = |patterns: Vec<String>, http_domains: Vec<String>, full_access: bool| {
            engine.store_network_once(
                &key,
                OneShotNetworkGrant {
                    patterns,
                    http_domains,
                    full_access,
                    command: command.clone(),
                    created: Instant::now(),
                },
            );
        };
        match decision {
            ApprovalDecision::AllowOnce => {
                if let Some(suggestion) = suggestion.as_ref() {
                    store(
                        suggestion.patterns.clone(),
                        suggestion.http_domains.clone(),
                        false,
                    );
                    return None;
                }
                if full_access {
                    store(Vec::new(), Vec::new(), true);
                    return None;
                }
                self.refuse_network_approval(request, NO_CREDENTIAL_MESSAGE)
                    .await
            }
            ApprovalDecision::AllowAlways {
                scope: ApprovalScope::Session,
            } => {
                if persistent && let Some(suggestion) = suggestion.as_ref() {
                    engine.record_session_network_domains(
                        suggestion.patterns.clone(),
                        suggestion.summary.clone(),
                        current_ms(),
                    );
                    store(
                        suggestion.patterns.clone(),
                        suggestion.http_domains.clone(),
                        false,
                    );
                    return None;
                }
                if persistent && full_access {
                    engine.record_shell_network(&request.cwd);
                    store(Vec::new(), Vec::new(), true);
                    return None;
                }
                self.refuse_network_approval(
                    request,
                    "这次联网请求不支持记住授权，请选择仅这一次。",
                )
                .await
            }
            ApprovalDecision::AllowAlways {
                scope: ApprovalScope::Project | ApprovalScope::Local,
            } => {
                self.finish_project_domain_card(
                    engine,
                    request,
                    &key,
                    &command,
                    suggestion.as_ref(),
                    persistent,
                )
                .await
            }
            ApprovalDecision::Reject { reason } => Some(
                self.finish_user_rejection(request, reason.as_deref(), tool_call_id)
                    .await,
            ),
        }
    }

    async fn refuse_network_approval(
        &self,
        request: &PermissionRequest,
        message: &str,
    ) -> Option<String> {
        self.report_permission_denial(request, "network-approval", message)
            .await;
        Some(
            self.permission_denied_message(request, message.to_owned())
                .await,
        )
    }

    async fn finish_project_domain_card(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        key: &str,
        command: &str,
        suggestion: Option<&NetworkDomainSuggestion>,
        persistent: bool,
    ) -> Option<String> {
        let exact = suggestion
            .map(NetworkDomainSuggestion::exact_domains)
            .unwrap_or_default();
        if !persistent || exact.is_empty() || !self.settings_manager.is_project_trusted() {
            return self
                .refuse_network_approval(
                    request,
                    "不能保存这个项目放行规则：需要受信任的项目且域名必须精确（不支持通配符）。",
                )
                .await;
        }
        let created = current_ms();
        let reason = format!("{PROJECT_REASON_PREFIX}{created}");
        let write = self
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
            let message = format!("Could not save the local permission rule: {error}");
            self.report_permission_denial(request, "persist-approval", &message)
                .await;
            return Some(self.permission_denied_message(request, message).await);
        }
        refresh_project_domains(self, engine);
        if let Some(suggestion) = suggestion {
            engine.store_network_once(
                key,
                OneShotNetworkGrant {
                    patterns: suggestion.patterns.clone(),
                    http_domains: suggestion.http_domains.clone(),
                    full_access: false,
                    command: command.to_owned(),
                    created: Instant::now(),
                },
            );
        }
        None
    }
}

fn network_once_key(tool_call_id: Option<&str>, request: &PermissionRequest) -> String {
    match tool_call_id {
        Some(id) => id.to_owned(),
        None => format!(
            "cmd:{}:{}",
            request.cwd.display(),
            request.command.as_deref().unwrap_or_default()
        ),
    }
}

fn local_grant_allowed(core: &Core) -> bool {
    core.remote_tools.is_none()
        && core.settings_manager.get_shell_command_prefix().is_none()
        && lock(&core.external_permission_handler).is_none()
        && lock(&core.sandbox_resolution).permits_local_retry(true)
}

fn granted_manager(
    manager: &SandboxManager,
    engine: &PermissionEngine,
    key: &str,
    request: &PermissionRequest,
) -> Option<SandboxManager> {
    if !manager.sandbox_type().is_sandboxed() || !manager.policy().requires_sandbox() {
        return None;
    }
    if engine.mode() == PermissionMode::ReadOnly
        || engine.mode().is_bypass()
        || engine.authorization_denial(request).is_some()
        || matches!(engine.evaluate(request), PermissionDecision::Deny { .. })
    {
        return None;
    }
    if let Some(grant) = engine.take_network_once(key) {
        if request.command.as_deref() != Some(grant.command.as_str()) {
            return None;
        }
        if !grant.full_access {
            return manager
                .approved_domain_proxy(&grant.patterns, &grant.http_domains)
                .ok();
        }
        return manager.approved_network_retry().ok();
    }
    if !engine.allows_network_domains(request) {
        return None;
    }
    let suggestion = suggest_network_domains(request)?;
    let active = engine.all_network_domain_patterns();
    let http = domain_http_for(&active, &suggestion.http_domains);
    manager.approved_domain_proxy(&active, &http).ok()
}

/// Scope the upcoming bash tool call to a previously approved network grant.
pub(in crate::agent_session) fn network_grant_manager(
    core: &Core,
    tool_call_id: &str,
    params: &JsonValue,
    signal: Option<&CancellationToken>,
) -> Option<SandboxManager> {
    if signal.is_some_and(CancellationToken::is_cancelled)
        || core.config_watch_cancel.is_cancelled()
        || core.agent.signal().is_some_and(|s| s.is_cancelled())
        || !local_grant_allowed(core)
    {
        return None;
    }
    let manager = core.sandbox_manager()?;
    let engine = lock(&core.permissions).clone()?;
    let cwd = Core::permission_shell_workdir("bash", true, params, &core.permission_project_root())
        .unwrap_or_else(|| core.bash_cwd_for_spawn());
    let request = PermissionRequest::from_tool_call("bash", params, cwd);
    refresh_project_domains(core, &engine);
    granted_manager(&manager, &engine, tool_call_id, &request)
}

/// Scope a direct `execute_bash` call to a previously approved network grant.
pub(in crate::agent_session) fn session_grant_manager(
    core: &Core,
    command: &str,
    cwd: &Path,
) -> Option<SandboxManager> {
    if !local_grant_allowed(core) {
        return None;
    }
    let manager = core.sandbox_manager()?;
    let engine = lock(&core.permissions).clone()?;
    let args = serde_json::json!({ "command": command });
    let request = PermissionRequest::from_tool_call("bash", &args, cwd);
    refresh_project_domains(core, &engine);
    let key = network_once_key(None, &request);
    granted_manager(&manager, &engine, &key, &request)
}

/// Whether a network retry runs inside a per-domain proxy scope.
pub(in crate::agent_session) fn network_retry_is_per_domain(
    manager: &SandboxManager,
    request: &PermissionRequest,
) -> bool {
    per_domain_backend(manager) && suggest_network_domains(request).is_some()
}

/// Explain the scope a network retry will run with on the retry card.
pub(in crate::agent_session) fn network_retry_scope_note(
    manager: &SandboxManager,
    request: &PermissionRequest,
) -> String {
    if per_domain_backend(manager)
        && let Some(suggestion) = suggest_network_domains(request)
    {
        return format!("重跑将按网站放行：{}。", suggestion.summary);
    }
    if manager.sandbox_type() == SandboxType::LinuxBubblewrap && manager.policy().requires_sandbox()
    {
        "无法识别要访问的网站，重跑会允许本次整次联网（保留文件隔离）。".to_owned()
    } else {
        "当前沙箱后端不支持按网站隔离，重跑会允许本次整次联网。".to_owned()
    }
}

/// Whether an offline/blocked network failure can be retried.
pub(in crate::agent_session) fn can_retry_network(
    manager: &SandboxManager,
    request: &PermissionRequest,
) -> bool {
    if network_retry_is_per_domain(manager, request) {
        return true;
    }
    manager.approved_network_retry().is_ok()
}

/// Build the scoped manager used to re-run a command after a network denial.
pub(in crate::agent_session) fn network_retry_manager(
    manager: &SandboxManager,
    engine: &PermissionEngine,
    request: &PermissionRequest,
) -> Result<SandboxManager, SandboxError> {
    if network_retry_is_per_domain(manager, request)
        && let Some(suggestion) = suggest_network_domains(request)
    {
        let mut patterns = engine.all_network_domain_patterns();
        for pattern in &suggestion.patterns {
            if !patterns
                .iter()
                .any(|active| active.eq_ignore_ascii_case(pattern))
            {
                patterns.push(pattern.clone());
            }
        }
        if !patterns.is_empty() {
            let http = domain_http_for(&patterns, &suggestion.http_domains);
            return manager.approved_domain_proxy(&patterns, &http);
        }
    }
    manager.approved_network_retry()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_candidates_stay_exact_members() {
        let patterns = vec!["registry.npmjs.org".to_string(), "pypi.org".to_string()];
        let http = domain_http_for(
            &patterns,
            &[
                "Registry.NPMJS.org".to_string(),
                "other.example".to_string(),
                "*.pypi.org".to_string(),
                "127.0.0.1".to_string(),
            ],
        );
        assert_eq!(http, vec!["registry.npmjs.org".to_string()]);
    }

    #[test]
    fn project_grants_only_read_prefixed_allow_rules() {
        let permissions = serde_json::json!({
            "rules": [
                {"domain": "Registry.NPMJS.org", "decision": "allow", "reason": "kiana-domain-grant:v1:1700"},
                {"domain": "registry.npmjs.org", "decision": "allow", "reason": "kiana-domain-grant:v1:1800"},
                {"domain": "evil.example", "decision": "allow", "reason": "manual"},
                {"domain": "denied.example", "decision": "deny", "reason": "kiana-domain-grant:v1:1900"},
                {"domain": "*.wild.example", "decision": "allow", "reason": "kiana-domain-grant:v1:2000"},
                {"domain": "127.0.0.1", "decision": "allow", "reason": "kiana-domain-grant:v1:2100"},
                {"domain": "pypi.org", "decision": "allow", "reason": "kiana-domain-grant:v1:bad"}
            ]
        });
        let grants = parse_project_domain_grants(Some(&permissions));
        assert_eq!(
            grants,
            vec![
                ProjectDomainGrant {
                    host: "registry.npmjs.org".to_string(),
                    created_ms: 1700,
                },
                ProjectDomainGrant {
                    host: "pypi.org".to_string(),
                    created_ms: 0,
                },
            ]
        );
    }

    #[test]
    fn card_reason_lists_every_rule_detail() {
        let suggestion = NetworkDomainSuggestion {
            patterns: vec!["registry.npmjs.org".to_string()],
            http_domains: vec!["registry.npmjs.org".to_string()],
            summary: "registry.npmjs.org".to_string(),
        };
        let text = network_card_reason(&suggestion, "command may access the network", true);
        assert!(text.contains("registry.npmjs.org"));
        assert!(text.contains("HTTPS"));
        assert!(text.contains("80 端口"));
        assert!(text.contains(".kiana/settings.local.json"));
        assert!(text.contains("/permissions"));

        let one_shot = network_card_reason(&suggestion, "command may access the network", false);
        assert!(one_shot.contains("本次"));
        assert!(!one_shot.contains(".kiana/settings.local.json"));
        assert!(!one_shot.contains("/permissions"));
        assert!(!one_shot.contains("这个项目一直允许"));
    }

    #[test]
    fn once_key_matches_direct_and_tool_paths() {
        let request = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "curl https://example.com"}),
            "/tmp/work",
        );
        assert_eq!(network_once_key(Some("call-1"), &request), "call-1");
        assert_eq!(
            network_once_key(None, &request),
            "cmd:/tmp/work:curl https://example.com"
        );
    }
}
