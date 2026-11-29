use std::fs;

use kiana_coding_agent::ide::{IdeLockfile, IdeRuntime, workspace_matches};
use kiana_config::settings::{GitSettings, IdeSettings, ReviewSettings, SettingsManager};
use kiana_session::integrations::ide::{IdeDiscoveryStatus, IdeIntegration};
use kiana_session::integrations::review::store::load_manual_review;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn line_based_lockfile_remains_discoverable_and_is_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("legacy workspace");
    fs::create_dir(&workspace).unwrap();
    let lockfile = dir.path().join("10001.lock");
    let bytes = format!("{}\n/other/workspace\n", workspace.display());
    fs::write(&lockfile, &bytes).unwrap();
    let runtime = IdeRuntime::new(dir.path(), &workspace, Default::default());
    let status = runtime.status().await;
    assert_eq!(status.discovered.len(), 1);
    let entry = &status.discovered[0];
    assert_eq!(entry.status, IdeDiscoveryStatus::NoPid);
    let lock = IdeLockfile::parse(10001, &bytes).unwrap();
    assert!(workspace_matches(&lock, &workspace));
    assert_eq!(
        runtime
            .connect(&CancellationToken::new())
            .await
            .unwrap_err()
            .to_string(),
        "No IDE lockfile found",
    );
    assert_eq!(fs::read_to_string(lockfile).unwrap(), bytes);
}

#[test]
fn legacy_settings_load_integration_defaults_without_a_writeback() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let agent = dir.path().join("agent");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&agent).unwrap();
    let path = agent.join("settings.json");
    let original = "{\n  \"theme\": \"dark\"\n}\n";
    fs::write(&path, original).unwrap();
    let settings = SettingsManager::create(project.to_str().unwrap(), agent.to_str().unwrap());
    assert!(settings.resolve_error().is_none());
    assert_eq!(settings.get_settings().theme.as_deref(), Some("dark"));
    assert_eq!(settings.get_ide_settings(), IdeSettings::default());
    assert_eq!(settings.get_git_settings(), GitSettings::default());
    assert_eq!(settings.get_review_settings(), ReviewSettings::default());
    assert_eq!(fs::read_to_string(path).unwrap(), original);
}

#[test]
fn v1_review_reader_accepts_unknown_fields_and_preserves_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("review.json");
    let bytes = br#"{"version":1,"sessionId":"session","reviewId":"review","scope":"uncommitted","effort":"medium","writtenAtMs":1,"findings":[],"futureField":{"enabled":true}}"#;
    fs::write(&path, bytes).unwrap();
    let record = load_manual_review(&path).unwrap();
    assert_eq!(record.version, 1);
    assert_eq!(record.review_id, "review");
    assert_eq!(fs::read(path).unwrap(), bytes);
}
