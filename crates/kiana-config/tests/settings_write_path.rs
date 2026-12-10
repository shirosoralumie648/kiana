//! 验证设置写入的原子性、版本盖章、指纹冲突和取消后的磁盘状态。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::versioning::{RollbackError, list_backups, rollback_file};
use kiana_config::settings::{
    ConfigPaths, FileSettingsStorage, MigrationError, SettingsLockCallback, SettingsManager,
    SettingsManagerCreateOptions, SettingsScope, SettingsStorage, SettingsStorageError,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

const TRUSTED_PROJECT: SettingsManagerCreateOptions = SettingsManagerCreateOptions {
    project_trusted: Some(true),
};

const BEFORE_RENAME_FAILURE: &str = "injected failure before settings rename";

struct TestFiles {
    root: tempfile::TempDir,
    project: PathBuf,
    agent: PathBuf,
    config_paths: ConfigPaths,
}

impl TestFiles {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let agent = root.path().join("agent");
        let project = root.path().join("project");
        fs::create_dir(&agent).unwrap();
        fs::create_dir(&project).unwrap();
        let config_paths = ConfigPaths {
            system_dir: root.path().join("system"),
            managed_settings: root.path().join("managed.json"),
            enterprise_settings: root.path().join("enterprise.json"),
            user_settings: agent.join("settings.json"),
        };
        Self {
            root,
            project,
            agent,
            config_paths,
        }
    }

    fn user_settings(&self) -> &Path {
        &self.config_paths.user_settings
    }

    fn audit(&self) -> PathBuf {
        self.agent.join("audit/config.jsonl")
    }

    fn storage(&self) -> FileSettingsStorage {
        FileSettingsStorage::new(
            &self.project.to_string_lossy(),
            &self.agent.to_string_lossy(),
        )
    }

    fn manager(&self) -> SettingsManager {
        SettingsManager::create_with_config_paths(
            &self.project.to_string_lossy(),
            &self.agent.to_string_lossy(),
            TRUSTED_PROJECT,
            &self.config_paths,
        )
    }

    fn use_custom_user_settings_path(&mut self) {
        self.config_paths.user_settings = self.root.path().join("custom-settings.json");
    }
}

struct RecordingStorage {
    file: FileSettingsStorage,
    read_calls: AtomicUsize,
    atomic_calls: AtomicUsize,
    fail_before_rename: bool,
}

impl RecordingStorage {
    fn new(files: &TestFiles, fail_before_rename: bool) -> Self {
        Self {
            file: files.storage(),
            read_calls: AtomicUsize::new(0),
            atomic_calls: AtomicUsize::new(0),
            fail_before_rename,
        }
    }
}

impl SettingsStorage for RecordingStorage {
    fn with_lock(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError> {
        self.read_calls.fetch_add(1, Ordering::Relaxed);
        self.file.with_lock(scope, &mut |current| {
            assert!(f(current)?.is_none(), "with_lock must only read");
            Ok(None)
        })
    }

    fn with_lock_atomic(
        &self,
        scope: SettingsScope,
        f: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError> {
        self.atomic_calls.fetch_add(1, Ordering::Relaxed);
        self.file.with_lock_atomic(scope, &mut |current| {
            let next = f(current)?;
            if self.fail_before_rename
                && let Some(next) = &next
            {
                let file = match scope {
                    SettingsScope::Global => self.file.global_settings_path(),
                    SettingsScope::Project => self.file.project_settings_path(),
                    _ => panic!("unexpected storage scope: {scope}"),
                };
                let mut temp = tempfile::NamedTempFile::new_in(Path::new(file).parent().unwrap())?;
                temp.write_all(next.as_bytes())?;
                return Err(io::Error::other(BEFORE_RENAME_FAILURE).into());
            }
            Ok(next)
        })
    }
}

#[tokio::test]
async fn write_setters_and_permissions_only_use_atomic_lock() {
    let files = TestFiles::new();
    let storage = Arc::new(RecordingStorage::new(&files, false));
    let manager = SettingsManager::from_storage_with_options(storage.clone(), TRUSTED_PROJECT);
    let reads_at_load = storage.read_calls.load(Ordering::Relaxed);
    assert!(reads_at_load > 0);
    assert_eq!(storage.atomic_calls.load(Ordering::Relaxed), 0);

    manager.set_theme("night".into());
    manager.set_compaction_enabled(false).unwrap();
    manager
        .set_project_extension_paths(vec!["./extension.ts".into()])
        .unwrap();
    manager.flush().await;
    let writes_from_setters = storage.atomic_calls.load(Ordering::Relaxed);
    assert!(writes_from_setters > 0);
    let permissions = json!({"addDirs": ["new"]});
    manager
        .commit_permissions(SettingsScope::Global, None, permissions.clone())
        .await
        .unwrap();
    assert!(storage.atomic_calls.load(Ordering::Relaxed) > writes_from_setters);
    assert_eq!(storage.read_calls.load(Ordering::Relaxed), reads_at_load);
    assert!(manager.drain_errors().is_empty());

    let user = kiana_json::parse(&fs::read_to_string(files.user_settings()).unwrap()).unwrap();
    assert_eq!(user["theme"], "night");
    assert_eq!(user["compaction"]["enabled"], false);
    assert_eq!(user["permissions"], permissions);
    let project_file = storage.file.project_settings_path();
    let project = kiana_json::parse(&fs::read_to_string(project_file).unwrap()).unwrap();
    assert_eq!(project["extensions"], json!(["./extension.ts"]));
}

#[test]
fn write_file_read_lock_refuses_replacement() {
    let files = TestFiles::new();
    let original = br#"{"theme":"dark"}"#;
    fs::write(files.user_settings(), original).unwrap();
    let storage = files.storage();
    let result = storage.with_lock(SettingsScope::Global, &mut |_| Ok(Some("{}".into())));
    assert!(result.is_err());
    assert_eq!(fs::read(files.user_settings()).unwrap(), original);
}

#[tokio::test]
async fn write_propagates_failure_before_rename() {
    let files = TestFiles::new();
    let original = br#"{"theme":"dark"}"#;
    fs::write(files.user_settings(), original).unwrap();
    let manager = SettingsManager::from_storage(Arc::new(RecordingStorage::new(&files, true)));
    let result = manager
        .commit_permissions(SettingsScope::Global, None, json!({"addDirs": ["new"]}))
        .await;
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains(BEFORE_RENAME_FAILURE)
    );
    assert_eq!(fs::read(files.user_settings()).unwrap(), original);
    assert_eq!(manager.get_global_settings().raw("permissions"), None);
}

#[tokio::test]
async fn write_preserves_unknown_keys_and_relative_key_order() {
    let files = TestFiles::new();
    let original = r#"{"zeta":{"custom":true},"theme":"dark","compaction":{"custom":5,"reserveTokens":8192},"alpha":null}"#;
    fs::write(files.user_settings(), original).unwrap();
    let manager = files.manager();
    manager.set_compaction_enabled(false).unwrap();
    manager.flush().await;
    assert!(manager.drain_errors().is_empty());

    let written = fs::read_to_string(files.user_settings()).unwrap();
    let value = kiana_json::parse(&written).unwrap();
    assert_eq!(value["zeta"], json!({"custom": true}));
    assert_eq!(value["alpha"], json!(null));
    assert_eq!(value["compaction"]["custom"], 5);
    assert_eq!(value["compaction"]["reserveTokens"], 8192);
    assert_eq!(value["compaction"]["enabled"], false);
    let keys: Vec<_> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        ["settingsVersion", "zeta", "theme", "compaction", "alpha"]
    );
    let nested_keys: Vec<_> = value["compaction"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(nested_keys, ["custom", "reserveTokens", "enabled"]);
}

#[tokio::test]
async fn write_new_file_stamps_version_and_same_manager_does_not_self_conflict() {
    let files = TestFiles::new();
    let manager = files.manager();
    assert!(!files.user_settings().exists());
    manager.set_theme("first".into());
    manager.flush().await;
    assert!(manager.drain_errors().is_empty());
    let first = fs::read_to_string(files.user_settings()).unwrap();
    assert_eq!(
        first,
        "{\n  \"settingsVersion\": 1,\n  \"theme\": \"first\"\n}"
    );

    manager.set_theme("second".into());
    manager.flush().await;
    assert!(manager.drain_errors().is_empty());
    let second = fs::read_to_string(files.user_settings()).unwrap();
    assert_eq!(
        second,
        "{\n  \"settingsVersion\": 1,\n  \"theme\": \"second\"\n}"
    );
}

#[tokio::test]
async fn write_existing_v1_keeps_one_version_key_in_place() {
    let files = TestFiles::new();
    fs::write(
        files.user_settings(),
        r#"{"theme":"dark","settingsVersion":1}"#,
    )
    .unwrap();
    let manager = files.manager();
    manager.set_theme("light".into());
    manager.flush().await;
    assert!(manager.drain_errors().is_empty());
    let written = fs::read_to_string(files.user_settings()).unwrap();
    assert_eq!(
        written,
        "{\n  \"theme\": \"light\",\n  \"settingsVersion\": 1\n}"
    );
}

#[tokio::test]
async fn write_stamped_version_stays_first_with_integer_key() {
    let files = TestFiles::new();
    fs::write(files.user_settings(), r#"{"0":"unknown","theme":"dark"}"#).unwrap();
    let manager = files.manager();

    for theme in ["first", "second"] {
        manager.set_theme(theme.into());
        manager.flush().await;
        assert!(manager.drain_errors().is_empty());
        let written = fs::read_to_string(files.user_settings()).unwrap();
        assert_eq!(
            written,
            format!(
                "{{\n  \"settingsVersion\": 1,\n  \"0\": \"unknown\",\n  \"theme\": \"{theme}\"\n}}"
            )
        );
    }
}

#[tokio::test]
async fn write_rejects_external_byte_change_without_updating_memory() {
    for custom_path in [false, true] {
        let mut files = TestFiles::new();
        if custom_path {
            files.use_custom_user_settings_path();
        }
        let original = br#"{"theme":"dark"}"#;
        fs::write(files.user_settings(), original).unwrap();
        let manager = files.manager();
        let before = manager.get_settings();
        let external = br#"{ "theme": "dark" }"#;
        fs::write(files.user_settings(), external).unwrap();

        manager.set_theme("light".into());
        manager.flush().await;
        let errors = manager.drain_errors();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].message().contains("settings_conflict"));
        let error = manager.set_compaction_enabled(false).unwrap_err();
        assert!(error.to_string().contains("settings_conflict"));
        assert_eq!(fs::read(files.user_settings()).unwrap(), external);
        assert_eq!(manager.get_settings(), before);
    }
}

#[tokio::test]
async fn write_conflicts_when_distinct_bytes_decode_to_same_text() {
    let files = TestFiles::new();
    let original = b"{\"theme\":\"dark\",\"extra\":\"\xff\"}";
    let external = b"{\"theme\":\"dark\",\"extra\":\"\xfe\"}";
    assert_eq!(
        String::from_utf8_lossy(original),
        String::from_utf8_lossy(external)
    );
    fs::write(files.user_settings(), original).unwrap();
    let manager = files.manager();
    assert!(manager.drain_errors().is_empty());
    fs::write(files.user_settings(), external).unwrap();

    let error = manager.set_compaction_enabled(false).unwrap_err();
    assert!(error.to_string().contains("settings_conflict"));
    assert_eq!(fs::read(files.user_settings()).unwrap(), external);
}

#[tokio::test]
async fn write_rejects_missing_file_assumption_after_another_manager_writes() {
    let files = TestFiles::new();
    let first = files.manager();
    let stale = files.manager();
    let original_theme = stale.get_theme();
    first.set_theme("first".into());
    first.flush().await;
    assert!(first.drain_errors().is_empty());
    let first_write = fs::read(files.user_settings()).unwrap();

    stale.set_theme("second".into());
    stale.flush().await;
    let errors = stale.drain_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].message().contains("settings_conflict"));
    assert_eq!(stale.get_theme(), original_theme);
    assert_eq!(fs::read(files.user_settings()).unwrap(), first_write);

    stale.reload().await;
    stale.set_theme("second".into());
    stale.flush().await;
    assert!(stale.drain_errors().is_empty());
    let written = kiana_json::parse(&fs::read_to_string(files.user_settings()).unwrap()).unwrap();
    assert_eq!(written["theme"], "second");
}

#[tokio::test]
async fn write_commit_permissions_keeps_expected_object_check() {
    let files = TestFiles::new();
    fs::write(
        files.user_settings(),
        r#"{"permissions":{"addDirs":["old"]},"theme":"dark"}"#,
    )
    .unwrap();
    let manager = files.manager();
    let expected = manager.get_global_settings().raw("permissions");
    let next = json!({"addDirs": ["new"]});
    let changed_permissions = br#"{"theme":"outside","permissions":{"addDirs":["outside"]}}"#;
    fs::write(files.user_settings(), changed_permissions).unwrap();
    let error = manager
        .commit_permissions(SettingsScope::Global, expected.clone(), next.clone())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Permissions settings changed"));
    assert_eq!(
        fs::read(files.user_settings()).unwrap(),
        changed_permissions
    );
    assert_eq!(manager.get_global_settings().raw("permissions"), expected);

    fs::write(
        files.user_settings(),
        r#"{"theme":"outside","permissions":{"addDirs":["old"]},"extra":true}"#,
    )
    .unwrap();
    manager
        .commit_permissions(SettingsScope::Global, expected, next.clone())
        .await
        .unwrap();
    assert_eq!(
        manager.get_global_settings().raw("permissions"),
        Some(next.clone())
    );
    let committed = fs::read_to_string(files.user_settings()).unwrap();
    assert!(committed.starts_with("{\n  \"settingsVersion\": 1,"));
    let committed = kiana_json::parse(&committed).unwrap();
    assert_eq!(committed["theme"], "outside");
    assert_eq!(committed["permissions"], next);

    manager.set_theme("inside".into());
    manager.flush().await;
    assert!(manager.drain_errors().is_empty());
    let written = kiana_json::parse(&fs::read_to_string(files.user_settings()).unwrap()).unwrap();
    assert_eq!(written["theme"], "inside");
    assert_eq!(written["extra"], true);
    assert_eq!(written["permissions"], next);
}

#[tokio::test]
async fn crash_and_cancel_injected_failure_preserves_file_and_cleans_temp() {
    let files = TestFiles::new();
    let original = br#"{"theme":"dark"}"#;
    fs::write(files.user_settings(), original).unwrap();
    let storage = Arc::new(RecordingStorage::new(&files, true));
    let manager = SettingsManager::from_storage(storage.clone());
    manager.set_theme("light".into());
    manager.flush().await;
    let errors = manager.drain_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].message().contains(BEFORE_RENAME_FAILURE));
    assert!(storage.atomic_calls.load(Ordering::Relaxed) > 0);
    assert_eq!(fs::read(files.user_settings()).unwrap(), original);
    let mut directory: Vec<_> = fs::read_dir(&files.agent)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    directory.sort();
    assert_eq!(
        directory,
        [
            files.user_settings().to_path_buf(),
            files.agent.join("settings.json.lockfile")
        ]
    );
    let reloaded = SettingsManager::from_storage(storage);
    assert_eq!(reloaded.get_theme().as_deref(), Some("dark"));
    assert!(reloaded.drain_errors().is_empty());
}

#[test]
fn crash_and_cancel_loader_ignores_crash_leftover() {
    let files = TestFiles::new();
    fs::write(files.user_settings(), br#"{"theme":"dark"}"#).unwrap();
    let before = files.manager().get_settings();
    let contents = br#"{"theme":"temporary"}"#;
    let mut temp = tempfile::NamedTempFile::new_in(&files.agent).unwrap();
    temp.write_all(contents).unwrap();
    let (_, leftover) = temp.keep().unwrap();

    let manager = files.manager();
    assert_eq!(manager.get_settings(), before);
    assert!(manager.drain_errors().is_empty());
    assert_eq!(fs::read(leftover).unwrap(), contents);
}

#[test]
fn crash_and_cancel_pre_cancelled_migration_leaves_no_changes() {
    let files = TestFiles::new();
    let original = br#"{"theme":"dark","queueMode":"all"}"#;
    fs::write(files.user_settings(), original).unwrap();
    let manager = files.manager();
    let cancel = CancellationToken::new();
    cancel.cancel();

    assert!(matches!(
        manager.migrate_files(&cancel),
        Err(MigrationError::Cancelled)
    ));
    assert_eq!(fs::read(files.user_settings()).unwrap(), original);
    assert!(list_backups(files.user_settings()).unwrap().is_empty());
    assert!(!files.audit().exists());
}

#[test]
fn crash_and_cancel_pre_cancelled_forced_rollback_leaves_no_changes() {
    let files = TestFiles::new();
    let original = br#"{"theme":"dark","queueMode":"all"}"#;
    fs::write(files.user_settings(), original).unwrap();
    files
        .manager()
        .migrate_files(&CancellationToken::new())
        .unwrap();
    let backups = list_backups(files.user_settings()).unwrap();
    assert_eq!(backups.len(), 1);
    let external = br#"{"theme":"outside","settingsVersion":1}"#;
    fs::write(files.user_settings(), external).unwrap();
    let audit = fs::read(files.audit()).unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();

    assert!(matches!(
        rollback_file(
            files.user_settings(),
            &files.agent,
            ConfigLayerSource::User,
            Some(0),
            true,
            &cancel
        ),
        Err(RollbackError::Cancelled)
    ));
    assert_eq!(fs::read(files.user_settings()).unwrap(), external);
    assert_eq!(list_backups(files.user_settings()).unwrap(), backups);
    assert_eq!(fs::read(files.audit()).unwrap(), audit);
}
