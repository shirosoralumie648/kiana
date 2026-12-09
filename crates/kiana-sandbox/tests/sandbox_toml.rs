use kiana_sandbox::{NetworkPolicy, SandboxToml};

#[test]
fn inherited_rules_retain_denials_and_use_workspace_relative_paths() {
    let cwd = tempfile::tempdir().unwrap();
    let parsed = SandboxToml::parse(
        r#"
        extends = ["dev-packages", "team"]
        allowedDomains = ["packages.example"]
        denyRead = ["child.env"]

        [presets.team]
        extends = "platform"
        deniedDomains = ["packages.example"]
        writableRoots = ["cache"]

        [presets.platform]
        denyRead = ['parent.env']
        "#,
        cwd.path(),
    )
    .unwrap();
    let policy = parsed.policy();
    assert!(matches!(
        policy.network_policy(),
        NetworkPolicy::ProxyOnly { .. }
    ));
    let proxy = policy.managed_proxy().unwrap();
    assert!(
        proxy
            .allowed_domains()
            .contains(&"files.pythonhosted.org".into())
    );
    assert!(proxy.allowed_domains().contains(&"packages.example".into()));
    assert_eq!(proxy.denied_domains(), ["packages.example"]);
    assert!(policy.writable_roots().contains(&cwd.path().join("cache")));
    assert!(
        policy
            .unreadable_paths()
            .contains(&cwd.path().join("parent.env"))
    );
    assert!(
        policy
            .unreadable_paths()
            .contains(&cwd.path().join("child.env"))
    );
}

#[test]
fn strict_and_offline_close_network_and_bad_config_is_rejected() {
    let cwd = tempfile::tempdir().unwrap();
    for preset in ["strict", "offline"] {
        let config = SandboxToml::parse(&format!("extends = \"{preset}\""), cwd.path()).unwrap();
        assert_eq!(config.policy().network_policy(), NetworkPolicy::Disabled);
    }
    for input in [
        "extends = [\"strict\"",
        "extends = [\"strict\",",
        "extends = \"a\"\n[presets.a]\nextends = \"b\"\n[presets.b]\nextends = \"a\"",
        "extends = \"missing\"",
        "mode = \"read-only\"\nwritableRoots = [\"cache\"]",
        "network = \"full-access\"",
        "excluded = [[\"git\", \"push\"]]",
        "extends = \"strict\"\nextends = \"offline\"",
    ] {
        assert!(SandboxToml::parse(input, cwd.path()).is_err(), "{input}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn exceptions_are_separate_explicit_launches_with_exact_argv() {
    use std::path::Path;

    let cwd = tempfile::tempdir().unwrap();
    let config = SandboxToml::parse(
        r#"sandbox.excluded = [["/bin/true", "approved"]]"#,
        cwd.path(),
    )
    .unwrap();
    let rules = config.excluded();
    assert!(rules[0].matches(Path::new("/bin/true"), &["approved".into()]));
    assert!(!rules[0].matches(Path::new("/bin/true"), &["anything".into()]));
    assert!(
        config
            .spawn_approved_exception(cwd.path(), "/bin/true", &[], &Default::default())
            .is_err()
    );
    let mut child = config
        .spawn_approved_exception(
            cwd.path(),
            "/bin/true",
            &["approved".into()],
            &Default::default(),
        )
        .unwrap();
    assert!(child.child_mut().wait().await.unwrap().success());
}
