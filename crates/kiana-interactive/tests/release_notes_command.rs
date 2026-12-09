mod common;

use std::path::PathBuf;

use kiana_core::changelog::LatestKianaRelease;
use kiana_core::updates::{VersionCheckPolicy, check_version};
use kiana_interactive::interactive_mode::commands::release_notes::test_release_notes_command;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let changelog = dir.path().join("CHANGELOG.md");
    std::fs::write(
        &changelog,
        "# Changelog\n\n## 1.2.9\nEarlier release.\n\n## [1.2.10] - 2026-11-20\nCurrent release.\n",
    )
    .unwrap();
    (dir, changelog)
}

#[test]
fn current_and_all() {
    let (dir, changelog) = fixture();
    let run = |args| test_release_notes_command(dir.path(), &changelog, "1.2.10", args).unwrap();
    let current = run("");
    assert_eq!(run("1.2.10"), current);
    assert!(!current.contains("1.2.9"));
    insta::assert_snapshot!("text", format!("Current\n{current}\n\nAll\n{}", run("all")));
}

#[test]
fn missing_version_is_friendly() {
    let (dir, changelog) = fixture();
    assert_eq!(
        test_release_notes_command(dir.path(), &changelog, "1.2.10", "4.5.6").unwrap(),
        "No release notes found for 4.5.6."
    );
}

#[tokio::test(flavor = "current_thread")]
async fn json_contract() {
    let (dir, changelog) = fixture();
    let local = test_release_notes_command(dir.path(), &changelog, "1.2.10", "all --json").unwrap();
    std::fs::remove_file(&changelog).unwrap();
    let policy = VersionCheckPolicy {
        api_base_url: Some("https://example.invalid"),
        ..Default::default()
    };
    check_version(dir.path(), 42, &policy, || async {
        Ok(Some(LatestKianaRelease {
            version: "1.2.11".into(),
            note: Some("API release note.".into()),
            ..Default::default()
        }))
    })
    .await
    .unwrap();
    let fallback = test_release_notes_command(dir.path(), &changelog, "1.2.10", "--json").unwrap();
    assert!(fallback.ends_with(r#""source":"api_note"}"#));
    insta::assert_snapshot!("json", format!("{local}\n{fallback}"));
}

#[tokio::test(flavor = "current_thread")]
async fn slash_dispatch_renders_a_missing_version_and_the_supported_usage() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(Default::default()).await;
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                ..Default::default()
            },
        );
        mode.test_dispatch_submit("/release-notes 9999.0.0");
        assert!(
            mode.chat_render_text()
                .contains("No release notes found for 9999.0.0.")
        );
        assert_eq!(mode.test_pending_user_input_count(), 0);
        mode.test_dispatch_submit("/release-notes --since");
        let chat = mode.chat_render_text();
        assert!(chat.contains("expected all, latest, a version, --since VERSION, or FROM..TO"));
        assert!(chat.contains("[all|latest|VERSION|--since VERSION|FROM..TO] [--json]"));
        assert_eq!(mode.test_pending_user_input_count(), 0);
    })
    .await;
}
