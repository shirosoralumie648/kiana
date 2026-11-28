//! WebFetch 域权限和文档主机预批准。

use std::path::Path;

use kiana_permissions::{
    PermissionDecision, PermissionEngine, PermissionRequest, normalize_domain_host,
};
use serde_json::json;
use url::Url;

// 仅列出按整台主机预批准的站点。按路径批准的参考条目不扩大为整台主机。
const DEFAULT_PREAPPROVED_HOSTS: &[&str] = &[
    "agentskills.io",
    "angular.io",
    "asp.net",
    "blazor.net",
    "bun.sh",
    "cloud.google.com",
    "code.claude.com",
    "cypress.io",
    "d3js.org",
    "dev.mysql.com",
    "devcenter.heroku.com",
    "developer.android.com",
    "developer.apple.com",
    "developer.mozilla.org",
    "doc.rust-lang.org",
    "docs.aws.amazon.com",
    "docs.djangoproject.com",
    "docs.flutter.dev",
    "docs.netlify.com",
    "docs.oracle.com",
    "docs.python.org",
    "docs.spring.io",
    "docs.swift.org",
    "docs.unity.com",
    "docs.unrealengine.com",
    "dotnet.microsoft.com",
    "en.cppreference.com",
    "expressjs.com",
    "fastapi.tiangolo.com",
    "flask.palletsprojects.com",
    "getbootstrap.com",
    "git-scm.com",
    "go.dev",
    "gradle.org",
    "graphql.org",
    "hibernate.org",
    "httpd.apache.org",
    "huggingface.co",
    "jestjs.io",
    "jquery.com",
    "jupyter.org",
    "keras.io",
    "kotlinlang.org",
    "kubernetes.io",
    "laravel.com",
    "learn.microsoft.com",
    "matplotlib.org",
    "maven.apache.org",
    "modelcontextprotocol.io",
    "nextjs.org",
    "nginx.org",
    "nodejs.org",
    "nuget.org",
    "numpy.org",
    "pandas.pydata.org",
    "pkg.go.dev",
    "platform.claude.com",
    "prisma.io",
    "pytorch.org",
    "react.dev",
    "reactnative.dev",
    "reactrouter.com",
    "redis.io",
    "redux.js.org",
    "requests.readthedocs.io",
    "ruby-doc.org",
    "scikit-learn.org",
    "selenium.dev",
    "spark.apache.org",
    "symfony.com",
    "tailwindcss.com",
    "threejs.org",
    "tomcat.apache.org",
    "vuejs.org",
    "webpack.js.org",
    "wordpress.org",
    "www.ansible.com",
    "www.docker.com",
    "www.kaggle.com",
    "www.mongodb.com",
    "www.php.net",
    "www.postgresql.org",
    "www.sqlite.org",
    "www.tensorflow.org",
    "www.terraform.io",
    "www.typescriptlang.org",
];

/// WebFetch 的预批准主机配置。
#[derive(Debug, Clone, Copy, Default)]
pub enum WebFetchPreapproval<'a> {
    /// 使用内置主机表。
    #[default]
    Default,
    /// 向内置表追加精确主机名。
    Extend(&'a [String]),
    /// 使用指定主机表。
    Override(&'a [String]),
    /// 禁用预批准。
    Disabled,
}

/// 将 HTTP(S) URL 转换为可用于 WebFetch 域规则的 `domain:<hostname>` 内容。
pub fn web_fetch_permission_content(url: &str) -> Result<String, String> {
    web_fetch_host(url).map(|host| format!("domain:{host}"))
}

fn web_fetch_host(url: &str) -> Result<String, String> {
    let url = Url::parse(url.trim()).map_err(|error| format!("Invalid WebFetch URL: {error}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("WebFetch requires an HTTP or HTTPS URL".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("WebFetch URL credentials are not allowed".into());
    }
    let host = url.host_str().ok_or("WebFetch URL has no host")?;
    normalize_domain_host(host).map_err(|error| error.message().to_owned())
}

/// 匹配内置表和追加主机。主机名须完整匹配，忽略 ASCII 大小写。
pub fn is_preapproved_host(host: &str, extra_hosts: &[String]) -> bool {
    DEFAULT_PREAPPROVED_HOSTS
        .iter()
        .any(|entry| host.eq_ignore_ascii_case(entry))
        || matches_configured_host(host, extra_hosts)
}

fn matches_configured_host(host: &str, entries: &[String]) -> bool {
    entries.iter().any(|entry| host.eq_ignore_ascii_case(entry))
        && normalize_domain_host(host).is_ok_and(|normalized| normalized.eq_ignore_ascii_case(host))
        && !host.split('.').any(str::is_empty)
}

/// 先求值权限策略，再对需要审批的请求应用预批准主机表。
pub fn evaluate_web_fetch_domain_permission(
    url: &str,
    engine: &PermissionEngine,
    cwd: &Path,
    preapproval: WebFetchPreapproval<'_>,
) -> PermissionDecision {
    let host = match web_fetch_host(url) {
        Ok(host) => host,
        Err(reason) => return PermissionDecision::Deny { reason },
    };
    let request =
        PermissionRequest::from_tool_call_with("web_fetch", &json!({"url": url}), cwd, false);
    let decision = engine.evaluate(&request);
    if !decision.is_ask() {
        return decision;
    }

    let preapproved = match preapproval {
        WebFetchPreapproval::Default => is_preapproved_host(&host, &[]),
        WebFetchPreapproval::Extend(extra) => is_preapproved_host(&host, extra),
        WebFetchPreapproval::Override(hosts) => matches_configured_host(&host, hosts),
        WebFetchPreapproval::Disabled => false,
    };
    if preapproved {
        PermissionDecision::Allow {
            reason: format!("WebFetch host {host} is preapproved"),
        }
    } else {
        decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_permissions::{PermissionMode, PermissionPolicy, PermissionRule, RuleDecision};

    #[test]
    fn web_fetch_permission_content_normalizes_the_host() {
        for (url, content) in [
            ("https://EXAMPLE.com:8443/a?b=c#d", "domain:example.com"),
            ("http://a.Example.COM./", "domain:a.example.com"),
            ("https://例え.jp/", "domain:xn--r8jz45g.jp"),
            ("http://[2001:db8::1]:8080/", "domain:2001:db8::1"),
        ] {
            assert_eq!(web_fetch_permission_content(url).as_deref(), Ok(content));
        }
    }

    #[test]
    fn web_fetch_permission_content_rejects_invalid_urls() {
        for url in [
            "",
            "example.com",
            "https://",
            "file:///etc/passwd",
            "ftp://example.com",
            "https://user:secret@example.com",
            "https://*.example.com",
        ] {
            assert!(web_fetch_permission_content(url).is_err(), "{url}");
        }
    }

    #[test]
    fn preapproved_hosts_match_exactly() {
        let extra = [
            "Docs.Example.COM".into(),
            "*.example.org".into(),
            "example.com:443".into(),
        ];
        assert!(is_preapproved_host("DOCS.PYTHON.ORG", &[]));
        assert!(is_preapproved_host("docs.example.com", &extra));
        for host in [
            "python.org",
            "a.docs.python.org",
            "baddocs.python.org",
            "docs.python.org.example.com",
            "a.docs.example.com",
            "github.com",
            "vercel.com",
            "*.example.org",
            "example.com:443",
        ] {
            assert!(!is_preapproved_host(host, &extra), "{host}");
        }
    }

    #[test]
    fn web_fetch_permission_content_applies_preapproval_and_keeps_denials() {
        let cwd = Path::new("/");
        let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, cwd));
        let docs = "https://docs.python.org/3/";
        let custom = "https://docs.example.com/";
        let extra = ["docs.example.com".into()];
        let evaluate =
            |url, preapproval| evaluate_web_fetch_domain_permission(url, &engine, cwd, preapproval);
        assert!(evaluate(docs, WebFetchPreapproval::Default).is_allow());
        assert!(evaluate(custom, WebFetchPreapproval::Default).is_ask());
        assert!(evaluate(custom, WebFetchPreapproval::Extend(&extra)).is_allow());
        assert!(evaluate(docs, WebFetchPreapproval::Extend(&extra)).is_allow());
        assert!(evaluate(custom, WebFetchPreapproval::Override(&extra)).is_allow());
        assert!(evaluate(docs, WebFetchPreapproval::Override(&extra)).is_ask());
        assert!(evaluate(docs, WebFetchPreapproval::Disabled).is_ask());
        assert!(evaluate(custom, WebFetchPreapproval::Disabled).is_ask());
        assert!(evaluate("bad URL", WebFetchPreapproval::Default).is_deny());

        engine.add_rules([PermissionRule::domain(
            "docs.example.com",
            RuleDecision::Allow,
        )]);
        assert!(evaluate(custom, WebFetchPreapproval::Disabled).is_allow());
        engine.add_rules([PermissionRule::domain("docs.python.org", RuleDecision::Ask)]);
        assert!(evaluate(docs, WebFetchPreapproval::Disabled).is_ask());
        assert!(evaluate(docs, WebFetchPreapproval::Default).is_allow());
        engine.add_rules([
            PermissionRule::domain("docs.example.com", RuleDecision::Deny),
            PermissionRule::domain("*.python.org", RuleDecision::Deny),
        ]);
        assert!(evaluate(custom, WebFetchPreapproval::Extend(&extra)).is_deny());
        assert!(evaluate(docs, WebFetchPreapproval::Default).is_deny());
    }
}
