//! 配置审计的字节契约、脱敏、并发追加与失败语义。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::thread;
use std::time::{Duration, Instant};

use kiana_config::settings::audit::{
    self, ACTOR_CLI, AuditAction, AuditResult, AuditStatus, ConfigAuditEntry,
};
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::versioning::{
    CURRENT_SETTINGS_VERSION, MigrationFileOutcome, list_backups, rollback_file,
};
use kiana_config::settings::{
    ConfigPaths, FingerprintExpectation, SettingsManager, SettingsManagerCreateOptions,
    SettingsScope,
};
use kiana_core::file_lock::FileLock;
use kiana_json::{parse, stringify};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

struct TestPaths {
    _root: tempfile::TempDir,
    agent: PathBuf,
    cwd: PathBuf,
    config: ConfigPaths,
}

impl TestPaths {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let agent = root.path().join("agent");
        let cwd = root.path().join("project");
        fs::create_dir(&agent).unwrap();
        fs::create_dir(&cwd).unwrap();
        let config = ConfigPaths {
            system_dir: root.path().join("system"),
            managed_settings: root.path().join("managed.json"),
            enterprise_settings: root.path().join("enterprise.json"),
            user_settings: agent.join("settings.json"),
        };
        Self {
            _root: root,
            agent,
            cwd,
            config,
        }
    }

    fn manager(&self) -> SettingsManager {
        SettingsManager::create_with_config_paths(
            self.cwd.to_str().unwrap(),
            self.agent.to_str().unwrap(),
            SettingsManagerCreateOptions::default(),
            &self.config,
        )
    }

    fn user(&self) -> &Path {
        &self.config.user_settings
    }

    fn audit(&self) -> PathBuf {
        self.agent.join("audit/config.jsonl")
    }
}

fn prefixed_sha256(bytes: &[u8]) -> String {
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("sha256:{hex}")
}

fn rows(text: &str) -> Vec<Value> {
    assert!(text.ends_with('\n'));
    let timestamp = Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$").unwrap();
    text.lines()
        .map(|line| {
            let row = parse(line).unwrap();
            let mut keys = vec![
                "version",
                "ts",
                "actor",
                "action",
                "scope",
                "file",
                "key",
                "oldHash",
                "newHash",
                "fingerprint",
                "result",
            ];
            if let Some(detail) = row.get("detail") {
                assert!(detail.is_object());
                keys.push("detail");
            }
            assert_eq!(
                row.as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                keys
            );
            assert_eq!(line, stringify(&row));
            assert_eq!(row["version"], 1);
            assert_eq!(row["actor"], "cli");
            assert!(timestamp.is_match(row["ts"].as_str().unwrap()));
            row
        })
        .collect()
}

#[test]
fn appends_redacted_record_for_each_config_mutation() {
    let paths = TestPaths::new();
    let manager = paths.manager();
    let scope = SettingsScope::Global;
    let any = &FingerprintExpectation::Any;
    let key = "httpProxy";
    let proxy = "http://user:sk-live-abc123@proxy.example";
    let value = json!(proxy);
    let hash = prefixed_sha256(stringify(&value).as_bytes());

    let write = manager.set_value(scope, key, value.clone(), any).unwrap();
    assert!(write.modified);
    assert!(write.audit_warning.is_none());
    let write_fingerprint = prefixed_sha256(&fs::read(paths.user()).unwrap());
    let noop = manager.set_value(scope, key, value, any).unwrap();
    assert!(!noop.modified);
    assert!(noop.audit_warning.is_none());
    assert_eq!(noop.fingerprint, write.fingerprint);
    let unset = manager.unset_value(scope, key, any).unwrap();
    assert!(unset.modified);
    assert!(unset.audit_warning.is_none());
    let unset_fingerprint = prefixed_sha256(&fs::read(paths.user()).unwrap());

    let expected = manager.fingerprint_of_file(scope).unwrap().unwrap();
    let external = br#"{"settingsVersion":1,"theme":"external"}"#;
    fs::write(paths.user(), external).unwrap();
    let attempt = json!("http://another-proxy.example");
    let conflict = manager
        .set_value(
            scope,
            key,
            attempt.clone(),
            &FingerprintExpectation::Sha256(expected.clone()),
        )
        .unwrap_err();
    let actual = manager.fingerprint_of_file(scope).unwrap().unwrap();
    assert_eq!(conflict.conflict_actual_fingerprint(), Some(Some(&*actual)));
    assert_eq!(fs::read(paths.user()).unwrap(), external);
    assert!(manager.unset_value(scope, "settingsVersion", any).is_err());

    let legacy = br#"{"theme":"dark"}"#;
    fs::write(paths.user(), legacy).unwrap();
    let reports = manager.migrate_files(&CancellationToken::new()).unwrap();
    assert_eq!(reports.len(), 1);
    let MigrationFileOutcome::Migrated { backup, .. } = &reports[0].outcome else {
        panic!("应当迁移旧设置文件");
    };
    let migrated_fingerprint = prefixed_sha256(&fs::read(paths.user()).unwrap());

    let text = fs::read_to_string(paths.audit()).unwrap();
    assert!(!text.contains("sk-live-abc123"));
    let rows = rows(&text);
    assert_eq!(rows.len(), 6);
    for (row, (action, result, key)) in rows[..5].iter().zip([
        ("write", "ok", key),
        ("noop", "noop", key),
        ("unset", "ok", key),
        ("conflict", "conflict", key),
        ("rejected", "rejected", "settingsVersion"),
    ]) {
        assert_eq!(row["action"], action);
        assert_eq!(row["result"], result);
        assert_eq!(row["scope"], "global");
        assert_eq!(row["file"], json!(paths.user()));
        assert_eq!(row["key"], key);
    }

    assert!(rows[0]["oldHash"].is_null());
    assert_eq!(rows[0]["newHash"], hash);
    assert_eq!(rows[0]["fingerprint"], write_fingerprint);
    assert_eq!(
        rows[0]["detail"],
        json!({"valueType": "string", "valueLength": proxy.chars().count()})
    );
    assert_eq!(rows[1]["oldHash"], hash);
    assert_eq!(rows[1]["newHash"], hash);
    assert_eq!(rows[1]["fingerprint"], write_fingerprint);
    assert!(rows[1].get("detail").is_none());
    assert_eq!(rows[2]["oldHash"], hash);
    assert!(rows[2]["newHash"].is_null());
    assert_eq!(rows[2]["fingerprint"], unset_fingerprint);
    assert!(rows[2].get("detail").is_none());

    let actual = format!("sha256:{actual}");
    assert!(rows[3]["oldHash"].is_null());
    assert_eq!(
        rows[3]["newHash"],
        prefixed_sha256(stringify(&attempt).as_bytes())
    );
    assert_eq!(rows[3]["fingerprint"], actual);
    assert_eq!(
        rows[3]["detail"],
        json!({"expected": format!("sha256:{expected}"), "actual": actual})
    );
    for key in ["oldHash", "newHash", "fingerprint"] {
        assert!(rows[4][key].is_null());
    }
    assert_eq!(rows[4]["detail"], json!({"reason": "read-only"}));

    let migration = &rows[5];
    assert_eq!(migration["action"], "migrate");
    assert_eq!(migration["result"], "ok");
    assert_eq!(migration["scope"], "user");
    assert_eq!(migration["file"], json!(paths.user()));
    assert!(migration["key"].is_null());
    assert_eq!(migration["oldHash"], prefixed_sha256(legacy));
    assert_eq!(migration["newHash"], migrated_fingerprint);
    assert_eq!(migration["fingerprint"], migrated_fingerprint);
    assert_eq!(
        migration["detail"],
        json!({"fromVersion": 0, "toVersion": CURRENT_SETTINGS_VERSION, "backup": backup})
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let audit = paths.audit();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&audit), 0o600);
        assert_eq!(mode(audit.parent().unwrap()), 0o700);
    }
}

#[test]
fn concurrent_appends_keep_lines_intact() {
    let root = tempfile::tempdir().unwrap();
    let start = Barrier::new(2);
    let keys = ["first", "second"];
    let deadline = Instant::now() + Duration::from_secs(30);
    thread::scope(|scope| {
        for key in keys {
            let agent = root.path();
            let start = &start;
            scope.spawn(move || {
                let entry =
                    ConfigAuditEntry::new(ACTOR_CLI, AuditAction::Write, None, AuditResult::Ok)
                        .with_key(Some(key.into()));
                for _ in 0..50 {
                    // 每轮都同时争用锁，避免一个线程连续重取锁耗尽另一侧的重试时间。
                    start.wait();
                    // 磁盘慢时，对方落盘可能超过锁的等待上限。这里只验证内容完整，不验证磁盘速度。
                    while let Err(error) = audit::append(agent, &entry) {
                        assert!(
                            matches!(error, audit::AuditError::LockTimeout { .. })
                                && Instant::now() < deadline,
                            "{error:?}"
                        );
                    }
                }
            });
        }
    });

    let text = fs::read_to_string(audit::audit_path(root.path())).unwrap();
    let rows = rows(&text);
    assert_eq!(rows.len(), 100);
    for key in keys {
        assert_eq!(rows.iter().filter(|row| row["key"] == key).count(), 50);
    }
}

#[test]
fn audit_failure_does_not_fail_the_write() {
    let assert_saved = |paths: &TestPaths, manager: &SettingsManager| {
        let outcome = manager
            .set_value(
                SettingsScope::Global,
                "theme",
                json!("dark"),
                &FingerprintExpectation::Any,
            )
            .unwrap();
        assert!(outcome.modified);
        let warning = outcome.audit_warning.unwrap();
        assert!(warning.contains("audit unavailable"), "{warning}");
        let settings = parse(&fs::read_to_string(paths.user()).unwrap()).unwrap();
        assert_eq!(settings["theme"], "dark");
        assert!(!paths.audit().exists());
    };

    let paths = TestPaths::new();
    fs::write(paths.audit().parent().unwrap(), b"occupied").unwrap();
    assert_saved(&paths, &paths.manager());

    let paths = TestPaths::new();
    let manager = paths.manager();
    fs::create_dir(paths.audit().parent().unwrap()).unwrap();
    let _lock = FileLock::try_acquire_exclusive(paths.audit().with_extension("jsonl.lock"))
        .unwrap()
        .unwrap();
    // 持锁直到写入返回，确保调度延迟不会让审计在超时前取得锁。
    assert_saved(&paths, &manager);
}

#[test]
fn missing_file_noop_and_conflict_have_null_fingerprints() {
    let paths = TestPaths::new();
    let manager = paths.manager();
    let scope = SettingsScope::Global;
    let key = "theme";
    let noop = manager
        .unset_value(scope, key, &FingerprintExpectation::Any)
        .unwrap();
    assert!(!noop.modified);
    assert!(noop.fingerprint.is_none());
    let expected = "aa".repeat(32);
    let error = manager
        .unset_value(
            scope,
            key,
            &FingerprintExpectation::Sha256(expected.clone()),
        )
        .unwrap_err();
    assert_eq!(error.conflict_actual_fingerprint(), Some(None));
    assert!(!paths.user().exists());

    let text = fs::read_to_string(paths.audit()).unwrap();
    let rows = rows(&text);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["action"], "noop");
    assert_eq!(rows[0]["result"], "noop");
    assert_eq!(rows[1]["action"], "conflict");
    assert_eq!(rows[1]["result"], "conflict");
    assert_eq!(
        rows[1]["detail"],
        json!({"expected": format!("sha256:{expected}"), "actual": null})
    );
    for row in &rows {
        assert!(row["oldHash"].is_null());
        assert!(row["newHash"].is_null());
        assert!(row["fingerprint"].is_null());
    }
}

#[test]
fn inspection_counts_malformed_records_without_changing_the_log() {
    let paths = TestPaths::new();
    let entry = ConfigAuditEntry::new(ACTOR_CLI, AuditAction::Noop, None, AuditResult::Noop);
    audit::append(&paths.agent, &entry).unwrap();
    let inspection = audit::inspect(&paths.agent);
    assert_eq!(inspection.status, AuditStatus::Ok);
    assert_eq!(inspection.detail, "1 audit records");

    let log = format!("{}\n\n{{truncated", entry.to_line());
    fs::write(paths.audit(), &log).unwrap();
    let inspection = audit::inspect(&paths.agent);
    assert_eq!(inspection.status, AuditStatus::Warn);
    assert_eq!(
        inspection.detail,
        "audit log contains malformed records (1 of 2 lines)"
    );
    assert_eq!(fs::read_to_string(paths.audit()).unwrap(), log);
}

#[test]
fn append_cannot_turn_the_settings_file_into_an_audit_log() {
    let mut paths = TestPaths::new();
    paths.config.user_settings = paths.audit();
    let manager = paths.manager();
    let scope = SettingsScope::Global;
    let any = &FingerprintExpectation::Any;

    let noop = manager.unset_value(scope, "theme", any).unwrap();
    assert!(!noop.modified);
    assert!(noop.audit_warning.unwrap().contains("audit unavailable"));
    assert!(!paths.user().exists());

    let write = manager
        .set_value(scope, "theme", json!("dark"), any)
        .unwrap();
    assert!(write.modified);
    assert!(write.audit_warning.unwrap().contains("audit unavailable"));
    let saved = parse(&fs::read_to_string(paths.user()).unwrap()).unwrap();
    assert_eq!(saved["theme"], "dark");
}

#[cfg(unix)]
#[test]
fn append_preserves_symlink_targets() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let paths = TestPaths::new();
    let log = paths.audit();
    let directory = log.parent().unwrap();
    let outside = paths.cwd.join("outside");
    let outside_log = outside.join("config.jsonl");
    fs::create_dir(&outside).unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&outside_log, b"untouched").unwrap();
    let entry = ConfigAuditEntry::new(ACTOR_CLI, AuditAction::Noop, None, AuditResult::Noop);

    symlink(&outside, directory).unwrap();
    assert!(audit::append(&paths.agent, &entry).is_err());
    assert_eq!(
        fs::metadata(&outside).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(audit::inspect(&paths.agent).status, AuditStatus::Warn);

    fs::remove_file(directory).unwrap();
    fs::create_dir(directory).unwrap();
    symlink(&outside_log, log).unwrap();
    assert!(audit::append(&paths.agent, &entry).is_err());
    assert_eq!(fs::read(&outside_log).unwrap(), b"untouched");
    assert_eq!(audit::inspect(&paths.agent).status, AuditStatus::Warn);
}

#[test]
fn migration_preserves_original_bytes_and_discards_backup_when_audit_append_fails() {
    let paths = TestPaths::new();
    let original = br#"{ "theme": "dark" }"#;
    fs::write(paths.user(), original).unwrap();
    fs::create_dir_all(paths.audit()).unwrap();
    let error = paths
        .manager()
        .migrate_files(&CancellationToken::new())
        .unwrap_err();
    assert!(error.to_string().contains("audit unavailable"), "{error}");
    assert_eq!(fs::read(paths.user()).unwrap(), original);
    assert!(list_backups(paths.user()).unwrap().is_empty());
}

#[test]
fn rollback_reads_legacy_migration_hashes_and_ignores_rollback_rows() {
    let paths = TestPaths::new();
    let original = br#"{ "theme": "dark" }"#;
    fs::write(paths.user(), original).unwrap();
    let cancel = CancellationToken::new();
    let reports = paths.manager().migrate_files(&cancel).unwrap();
    let MigrationFileOutcome::Migrated { backup, .. } = &reports[0].outcome else {
        panic!("应当迁移旧设置文件");
    };
    let old_hash = prefixed_sha256(original);
    let new_hash = prefixed_sha256(&fs::read(paths.user()).unwrap());
    let wrong_hash = "00".repeat(32);
    let legacy_migration = json!({
        "ts": "2026-01-01T00:00:00.000Z",
        "action": "migrate",
        "scope": "user",
        "path": paths.user(),
        "fromVersion": 0,
        "toVersion": CURRENT_SETTINGS_VERSION,
        "backup": backup,
        "sha256Before": old_hash.trim_start_matches("sha256:"),
        "sha256After": new_hash.trim_start_matches("sha256:"),
    });
    let mut legacy_rollback = legacy_migration.clone();
    legacy_rollback["action"] = json!("rollback");
    legacy_rollback["sha256After"] = json!(wrong_hash);
    legacy_rollback["forced"] = json!(false);
    let wrong_prefixed = format!("sha256:{wrong_hash}");
    let current_rollback = ConfigAuditEntry::new(
        ACTOR_CLI,
        AuditAction::Migrate,
        Some("user".into()),
        AuditResult::Ok,
    )
    .with_file(Some(paths.user().display().to_string()))
    .with_hashes(Some(old_hash), Some(wrong_prefixed.clone()))
    .with_fingerprint(Some(wrong_prefixed))
    .with_detail(json!({
        "operation": "rollback",
        "fromVersion": CURRENT_SETTINGS_VERSION,
        "toVersion": 0,
        "backup": backup,
        "forced": false,
    }));
    fs::write(
        paths.audit(),
        format!(
            "{}\n{}\n{}\n",
            stringify(&legacy_migration),
            stringify(&legacy_rollback),
            current_rollback.to_line()
        ),
    )
    .unwrap();

    let restored = rollback_file(
        paths.user(),
        &paths.agent,
        ConfigLayerSource::User,
        Some(0),
        false,
        &cancel,
    )
    .unwrap();
    assert_eq!(&restored.path, backup);
    assert_eq!(fs::read(paths.user()).unwrap(), original);
}
