//! WP11-AC14 compatibility for environment settings, v1 storage and prompt bytes.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{HarnessOptions, create_harness, run};
use kiana_config::settings::SettingsManager;
use kiana_config::settings::schema::Settings;
use kiana_memory::{FileExtractionStore, MemoryConfig, MemoryScope, MemoryStore, ScopePaths};
use kiana_session::memory_admin::{AuditRecord, MemoryAdmin, MemoryEntrySummary, format_list};
use kiana_session::memory_config::resolve_memory_settings_for_session_with_override;
use serde_json::json;

const BASELINE_INDEX: &str = include_str!("fixtures/memory/v1/MEMORY.md");
const SUMMARY: &str = "Schedule deployments Monday through Thursday.\n- Confirm on-call coverage.";
const ENV_TEST: &str = "KIANA_TEST_MEMORY_COMPAT_CHILD";

async fn check_legacy_environment(test_name: &str, env_value: &str, settings: Settings) {
    if std::env::var(ENV_TEST).as_deref() != Ok(test_name) {
        // Set the real environment in an isolated process so parallel tests cannot see it.
        let home = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name, "--nocapture"])
            .env(ENV_TEST, test_name)
            .env("HOME", home.path())
            .env("KIANA_CODING_AGENT_DIR", home.path().join("agent"))
            .env("KIANA_MEMORY", env_value)
            .env_remove("KIANA_MEMORY_AUTO_EXTRACT")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{test_name} ({})\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }

    // On Windows the default user scope uses the OS profile directory, independently of HOME.
    #[cfg(windows)]
    {
        let project = tempfile::tempdir().unwrap();
        let manager = SettingsManager::in_memory(settings);
        let resolution = resolve_memory_settings_for_session_with_override(
            &manager,
            project.path().to_str().unwrap(),
            None,
        );
        assert!(resolution.enabled);
        assert!(!resolution.config.auto_extract);
    }

    #[cfg(not(windows))]
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings),
            ..Default::default()
        })
        .await;
        assert!(harness.session.memory_enabled());
        assert!(!harness.session.memory_resolution().config.auto_extract);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn env_only_configuration_still_works() {
    check_legacy_environment(
        "env_only_configuration_still_works",
        "1",
        Settings::default(),
    )
    .await;
}

#[tokio::test]
async fn settings_block_ignores_env() {
    let mut settings = Settings::default();
    settings
        .extra
        .insert("memory".into(), json!({"enabled": true}));
    check_legacy_environment("settings_block_ignores_env", "0", settings).await;
}

fn fixture_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn collect(root: &Path, dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                collect(root, &path, files);
            } else {
                files.insert(
                    path.strip_prefix(root).unwrap().into(),
                    fs::read(path).unwrap(),
                );
            }
        }
    }

    let mut files = BTreeMap::new();
    collect(root, root, &mut files);
    files
}

fn copy_v1_fixture(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/memory/v1");
    let original = fixture_files(&fixture);
    for (relative, bytes) in &original {
        let destination = root.join(relative);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(destination, bytes).unwrap();
    }
    original
}

#[test]
fn v1_fixture_lists_unchanged() {
    let project = tempfile::tempdir().unwrap();
    let paths = ScopePaths::project_at(project.path());
    let original = copy_v1_fixture(&paths.root);
    let config = MemoryConfig::default();
    let store = MemoryStore::open_existing(paths.clone(), config.clone())
        .unwrap()
        .unwrap();
    let index = store.load_snapshot().unwrap();
    assert_eq!(index.revision, 1);
    assert_eq!(index.entries.len(), 1);
    assert_eq!(index.entries[0].id, "deploy-rule");
    assert!(index.warnings.is_empty());

    let state = FileExtractionStore::for_scope(&paths, config.lock_timeout)
        .load()
        .unwrap();
    assert_eq!(state.version, 1);
    assert_eq!(state.revision, 1);
    assert_eq!(state.watermark_ms, 1_736_164_800_000);
    assert_eq!(state.watermark_session.as_deref(), Some("deployment-notes"));

    let cwd = project.path().to_str().unwrap();
    let manager = SettingsManager::in_memory(Settings::default());
    let mut resolution =
        resolve_memory_settings_for_session_with_override(&manager, cwd, Some(false));
    let user = ScopePaths::user_at(project.path().join("home"));
    resolution.options.user_root = Some(user.root.clone());
    let admin = MemoryAdmin::from_resolution(resolution, cwd, None);
    let listing = admin.list(None).unwrap();
    let [scope, absent_user] = listing.as_slice() else {
        panic!("expected project and user scope, got {listing:?}");
    };
    assert_eq!(scope.scope, MemoryScope::Project);
    assert!(scope.exists);
    assert_eq!(scope.revision, Some(1));
    assert!(!absent_user.exists);
    assert!(!user.root.exists());
    assert_eq!(
        scope.entries,
        [MemoryEntrySummary {
            id: "deploy-rule".into(),
            name: "deploy-rule".into(),
            description: "never deploy on Fridays".into(),
            mtype: "user".into(),
            path: paths.entry_path("deploy-rule"),
            bytes: 51,
        }]
    );
    let listing_text = format_list(&listing).replace(
        &user.root.display().to_string(),
        "<PROJECT_ROOT>/home/.kiana/memory",
    );
    insta::assert_snapshot!("memory_v1_listing", listing_text);

    let audit = admin.audit(MemoryScope::Project, 20).unwrap();
    assert_eq!(audit.total, 1);
    assert_eq!(
        audit.records,
        [AuditRecord {
            version: 1,
            ts_ms: 1_736_164_800_000,
            scope: "project".into(),
            source: "tool".into(),
            op: "add".into(),
            entry: Some("deploy-rule".into()),
            name: Some("deploy-rule".into()),
            outcome: "applied".into(),
            reason: None,
            revision: Some(1),
            redactions: 0,
        }]
    );

    // Include MEMORY.md and every other fixture file in the byte-for-byte check.
    assert_eq!(fixture_files(&paths.root), original);
}

async fn system_prompt_index(summary: Option<&str>) -> String {
    let project = tempfile::tempdir().unwrap();
    let paths = ScopePaths::project_at(project.path());
    copy_v1_fixture(&paths.root);
    if let Some(body) = summary {
        fs::write(
            &paths.summary_path,
            format!("<!-- kiana-memory-summary: 1 -->\n{body}\n"),
        )
        .unwrap();
    } else {
        assert!(!paths.summary_path.exists());
    }

    let mut settings = Settings::default();
    settings.extra.insert(
        "memory".into(),
        json!({"enabled": true, "scopes": {"user": false}}),
    );
    let harness = create_harness(HarnessOptions {
        temp_dir: Some(project),
        settings: Some(settings),
        ..Default::default()
    })
    .await;
    let index = harness
        .session
        .memory_prompt_index()
        .expect("v1 prompt index");
    harness.cleanup();
    index
}

#[tokio::test]
async fn system_prompt_bytes_unchanged_without_summary() {
    run(async {
        let baseline = system_prompt_index(None).await;
        // Captured before summary support with project memory seeded from this
        // v1 entry and INSTA_UPDATE=always cargo nextest run -p kiana-session --test memory_compat.
        // Keep the exact-byte assertion because Insta normalizes the final newline.
        assert_eq!(baseline.as_bytes(), BASELINE_INDEX.as_bytes());
        insta::assert_snapshot!("memory_prompt_without_summary", baseline);
        assert_eq!(system_prompt_index(Some(" \n\t")).await, baseline);
    })
    .await;
}

#[tokio::test]
async fn system_prompt_includes_summary_block() {
    run(async {
        let with_summary = system_prompt_index(Some(SUMMARY)).await;
        assert_eq!(
            with_summary,
            format!("{BASELINE_INDEX}\n<memory-summary>\n{SUMMARY}\n</memory-summary>")
        );
        insta::assert_snapshot!("memory_prompt_with_summary", with_summary);
    })
    .await;
}
