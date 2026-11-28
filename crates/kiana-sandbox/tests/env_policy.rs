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
