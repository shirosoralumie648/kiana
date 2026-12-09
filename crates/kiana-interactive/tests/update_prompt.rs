use kiana_core::updates::VersionCache;
use kiana_interactive::interactive_mode::update_prompt::{
    test_available_update, test_update_prompt_outcomes,
};

#[test]
fn three_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let version_path = dir.path().join("version.json");
    std::fs::write(
        &version_path,
        r#"{"schemaVersion":1,"latestVersion":"v1.2.10","checkedAtMs":42,"dismissedVersion":null}"#,
    )
    .unwrap();
    let version = test_available_update("1.2.9", "v1.2.10", None).unwrap();
    insta::assert_snapshot!(
        "outcomes",
        test_update_prompt_outcomes(dir.path(), version).unwrap()
    );

    let cache = VersionCache::load(dir.path()).unwrap().unwrap();
    assert_eq!(cache.latest_version, "v1.2.10");
    assert_eq!(cache.checked_at_ms, 42);
    assert_eq!(cache.dismissed_version.as_deref(), Some("1.2.10"));
    assert_eq!(
        test_available_update("1.2.9", "v1.2.10", cache.dismissed_version.as_deref()),
        None
    );
    assert_eq!(
        test_available_update("1.2.9", "v1.2.11", cache.dismissed_version.as_deref()),
        Some("1.2.11")
    );
}

#[test]
fn only_newer_valid_versions_are_offered() {
    assert_eq!(
        test_available_update("1.2.9", "1.2.3; rm -rf /", None),
        None
    );
    assert_eq!(test_available_update("1.2.9", "1.2.9+build.5", None), None);
    assert_eq!(
        test_available_update("1.2.9", "v1.2.10-beta.1+build.5", None),
        Some("1.2.10-beta.1+build.5")
    );
}

mod common;

#[tokio::test(flavor = "current_thread")]
async fn prompt_can_be_postponed_or_dismissed_from_the_tui() {
    use kiana_core::changelog::LatestKianaRelease;
    use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(Default::default()).await;
        let agent_dir = std::path::PathBuf::from(&host.agent_dir);
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                ..Default::default()
            },
        );
        // Startup in these fixtures must not install tools or contact release services.
        unsafe { std::env::set_var("KIANA_OFFLINE", "1") };
        mode.init().await;
        let release = LatestKianaRelease {
            version: "v1.2.10".into(),
            ..Default::default()
        };

        mode.test_show_update_prompt("1.2.9", release.clone());
        let displayed = mode.test_selector_render_text();
        for choice in ["Update now", "Not now", "Don't remind"] {
            assert!(displayed.contains(choice), "{displayed}");
        }
        mode.test_ui_handle_input("\x1b[B");
        mode.test_ui_handle_input("\r");
        common::yield_tasks(3).await;
        assert!(!mode.test_has_active_selector());
        assert!(VersionCache::load(&agent_dir).unwrap().is_none());

        mode.test_show_update_prompt("1.2.9", release.clone());
        mode.test_ui_handle_input("\x1b[B");
        mode.test_ui_handle_input("\x1b[B");
        mode.test_ui_handle_input("\r");
        common::yield_tasks(3).await;
        let cache = VersionCache::load(&agent_dir).unwrap().unwrap();
        assert_eq!(cache.dismissed_version.as_deref(), Some("1.2.10"));
        mode.test_show_update_prompt("1.2.9", release);
        assert!(!mode.test_has_active_selector());
    })
    .await;
}
