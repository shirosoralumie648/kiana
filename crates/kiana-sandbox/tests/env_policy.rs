use std::collections::BTreeMap;

use kiana_sandbox::env_policy::{StdioEnvPolicy, sanitized_env};

fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

#[test]
fn env_policy_filters_inherited_environment_and_applies_overrides() {
    let parent = pairs(&[
        ("PATH", "/usr/bin"),
        ("HOME", "/home/test"),
        ("LC_ALL", "C"),
        ("KIANA_TEST_LEAK", "1"),
        ("GITHUB_TOKEN", "parent-token"),
    ]);
    let explicit = BTreeMap::from_iter(pairs(&[
        ("PATH", "/custom/bin"),
        ("CUSTOM", "v"),
        ("GITHUB_TOKEN", "explicit-token"),
    ]));
    let env = sanitized_env(parent, &explicit, &StdioEnvPolicy::default());
    assert_eq!(
        env,
        pairs(&[
            ("HOME", "/home/test"),
            ("LC_ALL", "C"),
            ("CUSTOM", "v"),
            ("GITHUB_TOKEN", "explicit-token"),
            ("PATH", "/custom/bin"),
        ])
    );
}

#[test]
fn env_policy_extra_allow_excludes_sensitive_names() {
    let policy = StdioEnvPolicy {
        extra_allow: vec!["GITHUB_HOST".into(), "GITHUB_TOKEN".into()],
    };
    let parent = pairs(&[
        ("GITHUB_HOST", "example.com"),
        ("GITHUB_TOKEN", "secret"),
        ("LC_TEST_SECRET", "secret"),
        ("HTTPS_PROXY", "http://localhost"),
    ]);
    assert_eq!(
        sanitized_env(parent, [], &policy),
        pairs(&[
            ("GITHUB_HOST", "example.com"),
            ("HTTPS_PROXY", "http://localhost")
        ])
    );
}

#[test]
fn env_policy_removes_proxy_userinfo_and_preserves_explicit_values() {
    let parent = pairs(&[
        ("HTTP_PROXY", "http://user:pass@proxy.example:80"),
        ("https_proxy", "https://user@proxy.example"),
        ("all_proxy", "socks5://user:p%40ss@[::1]:1080"),
        ("ALL_PROXY", "user:pass@proxy.example/path://segment"),
        ("NO_PROXY", "local.example"),
    ]);
    let explicit = BTreeMap::from_iter(pairs(&[(
        "HTTP_PROXY",
        "http://chosen:credentials@proxy.example:80",
    )]));
    let policy = StdioEnvPolicy::default();
    assert_eq!(
        sanitized_env(parent.clone(), [], &policy),
        pairs(&[
            ("HTTP_PROXY", "http://proxy.example:80"),
            ("https_proxy", "https://proxy.example"),
            ("all_proxy", "socks5://[::1]:1080"),
            ("ALL_PROXY", "proxy.example/path://segment"),
            ("NO_PROXY", "local.example"),
        ])
    );
    assert_eq!(
        sanitized_env(parent, &explicit, &policy),
        pairs(&[
            ("https_proxy", "https://proxy.example"),
            ("all_proxy", "socks5://[::1]:1080"),
            ("ALL_PROXY", "proxy.example/path://segment"),
            ("NO_PROXY", "local.example"),
            ("HTTP_PROXY", "http://chosen:credentials@proxy.example:80"),
        ])
    );
}

#[test]
fn env_policy_keeps_platform_startup_and_enterprise_network_settings() {
    let allowed = [
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "LOCALAPPDATA",
        "APPDATA",
        "USERPROFILE",
        "TEMP",
        "TMP",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "NO_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "no_proxy",
        "all_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "NODE_EXTRA_CA_CERTS",
        "REQUESTS_CA_BUNDLE",
        "CURL_CA_BUNDLE",
        "CARGO_HTTP_CAINFO",
        "XDG_CONFIG_HOME",
        "TERM",
    ];
    let sensitive = [
        "HTTPS_PROXY_PASSWORD",
        "SSL_PRIVATE_KEY",
        "CARGO_REGISTRY_TOKEN",
        "aws_secret_access_key",
        "WINDOWS_CREDENTIALS",
        "KIANA_MCP_CUSTOM",
        "PASSWORD",
        "pgpassword",
        "MYSQL_PWD",
        "DATABASE_URL",
        "REDIS_URL",
        "MONGODB_URI",
        "DOCKER_AUTH_CONFIG",
        "SERVICE_PASS",
        "SERVICE_AUTH",
        "SERVICE_PRIVATE",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
        "BASH_ENV",
    ];
    let mut parent = pairs(&allowed.map(|name| (name, "configured")));
    parent.extend(pairs(&sensitive.map(|name| (name, "secret"))));
    let policy = StdioEnvPolicy {
        extra_allow: sensitive.map(str::to_owned).to_vec(),
    };
    assert_eq!(
        sanitized_env(parent, [], &policy),
        pairs(&allowed.map(|name| (name, "configured")))
    );
}

#[test]
fn env_policy_uses_platform_case_rules_for_names_and_overrides() {
    let parent = pairs(&[
        ("SystemRoot", "parent"),
        ("paTH", "parent"),
        ("lc_ALL", "C"),
    ]);
    let explicit = BTreeMap::from_iter(pairs(&[("PATH", "explicit")]));
    let expected = if cfg!(windows) {
        pairs(&[
            ("SystemRoot", "parent"),
            ("lc_ALL", "C"),
            ("PATH", "explicit"),
        ])
    } else {
        pairs(&[("PATH", "explicit")])
    };
    assert_eq!(
        sanitized_env(parent, &explicit, &StdioEnvPolicy::default()),
        expected
    );
}
