//! Per-domain network approvals: suggestion, matching and one-shot tokens.
//! The managed proxy enforces every granted domain at connection time; this
//! module only decides which domains an approval card offers or reuses.

use std::time::Instant;

use kiana_sandbox::proxy::{ManagedProxyConfig, ProxyPreset};

use super::PermissionEngine;
use super::mode_decision::paths_within_workspace;
use super::session_rules::Grant;
use crate::{ActionKind, PermissionPolicy, PermissionRequest};

/// Domains proposed on a network approval card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkDomainSuggestion {
    /// Exact domain rules admitted to the managed proxy.
    pub patterns: Vec<String>,
    /// Subset of `patterns` that also allows plaintext HTTP on port 80.
    pub http_domains: Vec<String>,
    /// User-facing summary of the rule scope.
    pub summary: String,
}

impl NetworkDomainSuggestion {
    /// Exact domains persisted for a project grant.
    pub fn exact_domains(&self) -> Vec<String> {
        self.patterns
            .iter()
            .filter(|pattern| !pattern.contains('*'))
            .cloned()
            .collect()
    }
}

/// A single-use grant consumed by the next matching shell execution.
#[derive(Clone, Debug)]
pub struct OneShotNetworkGrant {
    /// Allowed proxy domain patterns; empty only when `full_access` is true.
    pub patterns: Vec<String>,
    /// Exact domains that may also use plaintext HTTP.
    pub http_domains: Vec<String>,
    /// Allow direct FullAccess on backends without managed-proxy support.
    pub full_access: bool,
    /// Exact shell command text this token authorizes.
    pub command: String,
    /// Creation instant, bounding token lifetime.
    pub created: Instant,
}

/// A persisted project domain rule read from `.kiana/settings.local.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectDomainGrant {
    /// Exact canonical domain.
    pub host: String,
    /// Creation timestamp in milliseconds since the Unix epoch.
    pub created_ms: u64,
}

/// Infer canonical domains for a network shell command, if bounded enough.
pub fn suggest_network_domains(request: &PermissionRequest) -> Option<NetworkDomainSuggestion> {
    if !request.builtin || request.tool_name != "bash" || request.action != ActionKind::Execute {
        return None;
    }
    let mut patterns: Vec<String> = Vec::new();
    let mut push = |domain: &str| {
        if valid_exact(domain) && !patterns.iter().any(|p| p.eq_ignore_ascii_case(domain)) {
            patterns.push(domain.trim().trim_end_matches('.').to_ascii_lowercase());
        }
    };
    for host in &request.hosts {
        push(host);
    }
    let command = request.command.as_deref().unwrap_or_default();
    let mut http_domains = Vec::new();
    for (scheme, rest) in url_literals(command) {
        let host = rest
            .split(['/', '?', '#', ' ', '\t', '"', '\'', ')', ']'])
            .next()
            .unwrap_or_default()
            .split('@')
            .next_back()
            .unwrap_or_default();
        let host = strip_port(host);
        if valid_exact(&host) {
            let canonical = host.trim().trim_end_matches('.').to_ascii_lowercase();
            push(&canonical);
            if scheme == "http" && !http_domains.contains(&canonical) {
                http_domains.push(canonical);
            }
        }
    }
    for tool in package_tools(command) {
        let preset = match tool.as_str() {
            "npm" | "pnpm" | "yarn" | "bun" => ProxyPreset::Npm,
            "pip" | "pip3" | "uv" => ProxyPreset::PyPi,
            "cargo" => ProxyPreset::RustCrates,
            "git" | "gh" => ProxyPreset::GitHub,
            _ => continue,
        };
        for domain in preset.domains() {
            push(domain);
        }
    }
    if patterns.is_empty() {
        return None;
    }
    let mut summary = patterns.join("、");
    if !http_domains.is_empty() {
        summary.push_str(&format!(
            "（其中 {} 另允许 80 端口 HTTP）",
            http_domains.join("、")
        ));
    }
    Some(NetworkDomainSuggestion {
        patterns,
        http_domains,
        summary,
    })
}

fn valid_exact(domain: &str) -> bool {
    let trimmed = domain.trim();
    if trimmed.is_empty() || trimmed.contains('*') || trimmed.contains(':') || trimmed.contains('[')
    {
        return false;
    }
    ManagedProxyConfig::default()
        .add_allowed_domain(trimmed)
        .is_ok()
}

fn strip_port(host: &str) -> String {
    if host.starts_with('[') {
        return host.to_owned();
    }
    host.split_once(':')
        .map_or(host, |(name, _)| name)
        .to_owned()
}

fn url_literals(command: &str) -> Vec<(&str, &str)> {
    let mut found = Vec::new();
    for (prefix, scheme) in [("https://", "https"), ("http://", "http")] {
        let mut rest = command;
        while let Some(index) = rest.find(prefix) {
            let tail = &rest[index + prefix.len()..];
            found.push((scheme, tail));
            rest = tail;
        }
    }
    found
}

fn package_tools(command: &str) -> Vec<String> {
    let mut tools = Vec::new();
    for segment in command.split([';', '\n', '|', '&']) {
        let mut words = segment.split_whitespace().peekable();
        while let Some(word) = words.next() {
            if word == "env" || (word.contains('=') && !word.starts_with('-')) {
                continue;
            }
            if word == "-m"
                && let Some(module) = words.peek()
            {
                let module = (*module).to_string();
                tools.push(module);
                break;
            }
            let base = word
                .rsplit('/')
                .next()
                .unwrap_or(word)
                .trim_end_matches(".cmd")
                .to_ascii_lowercase();
            if matches!(
                base.as_str(),
                "npm" | "pnpm" | "yarn" | "bun" | "pip" | "pip3" | "uv" | "cargo" | "git" | "gh"
            ) {
                tools.push(base);
            }
            break;
        }
    }
    tools
}

/// Whether a stored pattern matches an exact host (same semantics as DomainRule).
pub fn network_pattern_matches(pattern: &str, host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let pattern = pattern.trim().to_ascii_lowercase();
    if let Some(suffix) = pattern.strip_prefix("**.") {
        return host
            .strip_suffix(suffix)
            .and_then(|prefix| prefix.strip_suffix('.'))
            .is_some_and(|prefix| !prefix.is_empty());
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return host
            .strip_suffix(suffix)
            .and_then(|prefix| prefix.strip_suffix('.'))
            .is_some_and(|prefix| !prefix.is_empty() && !prefix.contains('.'));
    }
    host == pattern.trim_end_matches('.')
}

/// Named package registry presets offered by `/permissions allow`.
pub fn package_preset(name: &str) -> Option<(&'static str, Vec<String>)> {
    let preset = match name.trim().to_ascii_lowercase().as_str() {
        "npm" => ("npm（registry.npmjs.org）", ProxyPreset::Npm),
        "pypi" | "pip" => (
            "PyPI（pypi.org、files.pythonhosted.org）",
            ProxyPreset::PyPi,
        ),
        "crates" | "crates.io" | "cargo" => ("crates.io", ProxyPreset::RustCrates),
        "github" | "gh" => ("GitHub", ProxyPreset::GitHub),
        _ => return None,
    };
    Some((
        preset.0,
        preset.1.domains().iter().map(|s| (*s).to_owned()).collect(),
    ))
}

/// Validate and canonicalize one exact domain (never an IP literal or wildcard).
pub fn validate_exact_domain(domain: &str) -> Result<String, String> {
    if !valid_exact(domain) {
        return Err(format!("无效域名或不允许使用 IP/通配符：{domain}"));
    }
    Ok(domain.trim().trim_end_matches('.').to_ascii_lowercase())
}

/// Whether command output indicates a network/proxy failure rather than a normal exit.
pub fn looks_like_network_failure(output: &str) -> bool {
    let text = output.to_ascii_lowercase();
    [
        "could not resolve",
        "temporary failure in name resolution",
        "name or service not known",
        "failed to connect",
        "connection timed out",
        "network is unreachable",
        "network unreachable",
        "connection refused",
        "from proxy after connect",
        "connect tunnel failed",
        "curl: (6)",
        "curl: (7)",
        "curl: (35)",
        "curl: (56)",
        "econnrefused",
        "econnreset",
        "enotfound",
        "eai_again",
        "fetch failed",
        "socket hang up",
        "403 forbidden",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

impl PermissionEngine {
    pub(crate) fn session_network_domain_rules(&self) -> Vec<(u64, Vec<String>, u64)> {
        self.grants_snapshot()
            .into_iter()
            .filter_map(|(id, grant)| match grant {
                Grant::Domains {
                    patterns,
                    created_ms,
                    ..
                } => Some((id, patterns, created_ms)),
                _ => None,
            })
            .collect()
    }

    /// Domain patterns approved for this session.
    pub fn session_network_domain_patterns(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (_, patterns, _) in self.session_network_domain_rules() {
            for pattern in patterns {
                if !out.contains(&pattern) {
                    out.push(pattern);
                }
            }
        }
        out
    }

    /// Replace the trusted project's persisted domain grants in memory.
    pub fn set_project_network_domains(&self, grants: Vec<ProjectDomainGrant>) {
        *self
            .project_network_domains
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = grants;
    }

    /// Current trusted project domain grants.
    pub fn project_network_domains(&self) -> Vec<ProjectDomainGrant> {
        self.project_network_domains
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// All per-domain patterns active now (session + trusted project).
    pub fn all_network_domain_patterns(&self) -> Vec<String> {
        let mut out = self.session_network_domain_patterns();
        for grant in self.project_network_domains() {
            if !out.contains(&grant.host) {
                out.push(grant.host);
            }
        }
        out
    }

    /// Session domain grant rows for the `/permissions` listing.
    pub fn session_network_domain_grants(&self) -> Vec<(u64, Vec<String>, u64)> {
        self.session_network_domain_rules()
    }

    /// Only the mode's own network/execute prompt may be replaced by a domain
    /// grant. Explicit Ask rules, protected-path prompts and boundary prompts
    /// must keep asking.
    pub(crate) fn is_default_network_ask_reason(reason: &str) -> bool {
        matches!(
            reason,
            "command may access the network"
                | "default mode asks before execute actions (tool 'bash')."
                | "accept-edits mode asks before execute actions (tool 'bash')."
        )
    }

    pub(super) fn network_domains_allow_request(
        &self,
        request: &PermissionRequest,
        policy: &PermissionPolicy,
    ) -> bool {
        if self.deny_instead_of_prompting
            || self.mode() == crate::PermissionMode::ReadOnly
            || request.shell.as_ref().is_some_and(|s| !s.is_trustworthy())
            || !request.builtin
            || request.tool_name != "bash"
            || !(request.network || !request.hosts.is_empty())
            || request.is_dangerous()
            || request.analysis_incomplete
            || crate::command::unsafe_leading_env(&request.command_tokens)
            || request.shell.as_ref().is_some_and(|shell| {
                shell
                    .subcommands
                    .iter()
                    .any(|segment| crate::command::unsafe_leading_env(&segment.words))
            })
            || !paths_within_workspace(&request.paths, &policy.workspace_roots)
            || !paths_within_workspace(&request.read_paths, &policy.workspace_roots)
        {
            return false;
        }
        let Some(suggestion) = suggest_network_domains(request) else {
            return false;
        };
        let active = self.all_network_domain_patterns();
        !active.is_empty()
            && suggestion.patterns.iter().all(|target| {
                active
                    .iter()
                    .any(|rule| network_pattern_matches(rule, target))
            })
    }

    /// Whether active session/project domain grants cover this request under
    /// the same guards `evaluate` uses. Safe to call outside evaluation.
    pub fn allows_network_domains(&self, request: &PermissionRequest) -> bool {
        let policy = self.policy();
        self.network_domains_allow_request(request, &policy)
    }

    /// Store a one-shot approval for `tool_call_id`.
    pub fn store_network_once(&self, tool_call_id: &str, grant: OneShotNetworkGrant) {
        let mut map = self
            .network_once
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.retain(|_, value| value.created.elapsed().as_secs() < 300);
        map.insert(tool_call_id.to_owned(), grant);
    }

    /// Consume the one-shot approval for `tool_call_id`, if still fresh.
    pub fn take_network_once(&self, tool_call_id: &str) -> Option<OneShotNetworkGrant> {
        let mut map = self
            .network_once
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let grant = map.remove(tool_call_id)?;
        (grant.created.elapsed().as_secs() < 300).then_some(grant)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PermissionMode, PermissionPolicy};
    use serde_json::json;

    fn bash(command: &str) -> PermissionRequest {
        PermissionRequest::from_tool_call("bash", &json!({"command": command}), "/repo")
    }

    #[test]
    fn suggestions_cover_urls_package_managers_and_ports() {
        let curl = suggest_network_domains(&bash("curl https://Example.COM/a")).unwrap();
        assert_eq!(curl.patterns, vec!["example.com"]);
        assert!(curl.http_domains.is_empty());
        let http =
            suggest_network_domains(&bash("curl http://api.internal.test/x | head")).unwrap();
        assert_eq!(http.http_domains, vec!["api.internal.test"]);
        let npm = suggest_network_domains(&bash("npm install left-pad")).unwrap();
        assert_eq!(npm.patterns, vec!["registry.npmjs.org"]);
        let both =
            suggest_network_domains(&bash("pip install requests && curl https://example.com"))
                .unwrap();
        assert!(both.patterns.contains(&"pypi.org".to_owned()));
        assert!(both.patterns.contains(&"files.pythonhosted.org".to_owned()));
        assert!(both.patterns.contains(&"example.com".to_owned()));
        assert!(suggest_network_domains(&bash("cargo build")).is_some());
        assert!(suggest_network_domains(&bash("echo hello")).is_none());
        assert!(suggest_network_domains(&bash("curl http://127.0.0.1:8080")).is_none());
        assert!(validate_exact_domain("127.0.0.1").is_err());
        assert!(validate_exact_domain("*.example.com").is_err());
        assert_eq!(
            validate_exact_domain("Example.COM.").unwrap(),
            "example.com"
        );
    }

    #[test]
    fn pattern_matching_and_failure_detection_are_exact() {
        assert!(network_pattern_matches(
            "registry.npmjs.org",
            "REGISTRY.npmjs.org."
        ));
        assert!(!network_pattern_matches("*.example.com", "example.com"));
        assert!(network_pattern_matches("*.example.com", "a.example.com"));
        assert!(!network_pattern_matches("*.example.com", "b.a.example.com"));
        assert!(network_pattern_matches("**.example.com", "b.a.example.com"));
        assert!(!network_pattern_matches("example.com", "other.com"));
        assert!(looks_like_network_failure(
            "curl: (56) CONNECT tunnel failed, response 403"
        ));
        assert!(looks_like_network_failure(
            "Received HTTP code 403 from proxy after CONNECT"
        ));
        assert!(looks_like_network_failure(
            "npm ERR! ENOTFOUND registry.npmjs.org"
        ));
        assert!(!looks_like_network_failure(
            "[沙箱] 沙箱不允许联网：命令仍在等待网络或重试。"
        ));

        let policy = PermissionPolicy::new(PermissionMode::Workspace, "/repo");
        let engine = PermissionEngine::new(policy.clone());
        engine.record_session_network_domains(vec!["registry.npmjs.org".into()], "npm".into(), 1);
        assert!(engine.network_domains_allow_request(&bash("npm install left-pad"), &policy));
        assert!(!engine.network_domains_allow_request(&bash("curl https://example.com"), &policy));
        engine.set_project_network_domains(vec![ProjectDomainGrant {
            host: "example.com".into(),
            created_ms: 2,
        }]);
        assert!(engine.network_domains_allow_request(&bash("curl https://example.com"), &policy));
        let mut denied = PermissionPolicy::new(PermissionMode::Workspace, "/repo");
        denied.rules.push(crate::PermissionRule::domain(
            "registry.npmjs.org",
            crate::RuleDecision::Deny,
        ));
        let engine2 = PermissionEngine::new(denied);
        engine2.record_session_network_domains(vec!["registry.npmjs.org".into()], "npm".into(), 1);
        assert!(engine2.evaluate(&bash("npm install")).is_deny());
        let engine3 =
            PermissionEngine::new(PermissionPolicy::new(PermissionMode::Workspace, "/repo"));
        engine3.record_session_network_domains(vec!["registry.npmjs.org".into()], "npm".into(), 1);
        assert!(engine3.evaluate(&bash("npm install left-pad")).is_allow());
        assert!(engine3.evaluate(&bash("curl https://example.com")).is_ask());
        engine3.set_project_network_domains(vec![ProjectDomainGrant {
            host: "example.com".into(),
            created_ms: 2,
        }]);
        let mut ro_policy = PermissionPolicy::new(PermissionMode::ReadOnly, "/repo");
        ro_policy.rules.clear();
        let ro = PermissionEngine::new(ro_policy.clone());
        ro.record_session_network_domains(vec!["example.com".into()], "ex".into(), 1);
        assert!(!ro.network_domains_allow_request(&bash("curl https://example.com"), &ro_policy));
    }

    #[test]
    fn domain_grants_never_override_explicit_asks_or_boundaries() {
        let mut ask = PermissionPolicy::new(PermissionMode::Workspace, "/repo");
        ask.rules.push(crate::PermissionRule::command(
            vec!["npm".into()],
            crate::RuleDecision::Ask,
        ));
        let engine = PermissionEngine::new(ask);
        engine.record_session_network_domains(vec!["registry.npmjs.org".into()], "npm".into(), 1);
        assert!(engine.evaluate(&bash("npm install left-pad")).is_ask());

        let policy = PermissionPolicy::new(PermissionMode::Workspace, "/repo");
        let engine = PermissionEngine::new(policy.clone());
        engine.record_session_network_domains(vec!["example.com".into()], "ex".into(), 1);
        let outside = bash("curl https://example.com && cat /etc/passwd");
        assert!(!engine.network_domains_allow_request(&outside, &policy));
        assert!(engine.evaluate(&outside).is_ask());
    }

    #[test]
    fn one_shot_tokens_are_consumed_once() {
        let engine =
            PermissionEngine::new(PermissionPolicy::new(PermissionMode::Workspace, "/repo"));
        engine.store_network_once(
            "tc1",
            OneShotNetworkGrant {
                patterns: vec!["registry.npmjs.org".into()],
                http_domains: vec![],
                full_access: false,
                command: "npm install left-pad".into(),
                created: Instant::now(),
            },
        );
        assert!(engine.take_network_once("tc1").is_some());
        assert!(engine.take_network_once("tc1").is_none());
        assert!(package_preset("npm").is_some());
        assert!(package_preset("unknown").is_none());
    }
}
