//! WP01-S5 的版本迁移字节契约、写回隔离与策略拒绝。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::NaiveDateTime;
use kiana_config::settings::layers::{ConfigLayerSource, ConfigLayers};
use kiana_config::settings::schema::{SteeringMode, TransportSetting};
use kiana_config::settings::versioning::{
    CURRENT_SETTINGS_VERSION, MigrationError, MigrationFileOutcome, MigrationOutcome,
    MigrationReport, migrate_to_current,
};
use kiana_config::settings::{
    ConfigLayersError, ConfigPaths, SettingsManager, SettingsManagerCreateOptions, SettingsScope,
    SettingsValueError,
};
use kiana_json::{parse, stringify, stringify_pretty};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

#[test]
fn v0_to_v1_migration_matches_golden_bytes() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/settings/versioning");
    let mut inputs: Vec<_> = fs::read_dir(fixtures)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_str().unwrap().ends_with(".input.json"))
        .collect();
    inputs.sort();
    assert!(!inputs.is_empty());

    for input in inputs {
        let name = input
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .strip_suffix(".input.json")
            .unwrap();
        let expected = input.with_file_name(format!("{name}.expected.json"));
        let mut value = parse(&fs::read_to_string(&input).unwrap()).unwrap();
        assert_eq!(
            migrate_to_current(&mut value).unwrap(),
            MigrationOutcome::Migrated {
                from: 0,
                to: CURRENT_SETTINGS_VERSION,
            },
            "{name}"
        );
        assert_eq!(
            value.as_object().unwrap().keys().next().map(String::as_str),
            Some("settingsVersion"),
            "{name}"
        );
        let output = format!("{}\n", stringify_pretty(&value, 2));
        assert_eq!(output.as_bytes(), fs::read(expected).unwrap(), "{name}");
        assert_eq!(
            migrate_to_current(&mut value).unwrap(),
            MigrationOutcome::Unchanged,
            "{name}"
        );
        assert_eq!(
            output,
            format!("{}\n", stringify_pretty(&value, 2)),
            "{name}"
        );
    }

    let mut v1 = parse(r#"{"extra":null,"settingsVersion":1,"queueMode":"all"}"#).unwrap();
    let before = stringify_pretty(&v1, 2);
    assert_eq!(
        migrate_to_current(&mut v1).unwrap(),
        MigrationOutcome::Unchanged
    );
    assert_eq!(before, stringify_pretty(&v1, 2));
}

struct TestPaths {
    _root: tempfile::TempDir,
    paths: ConfigPaths,
    cwd: PathBuf,
    agent: PathBuf,
}

impl TestPaths {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let paths = ConfigPaths {
            system_dir: base.join("system"),
            managed_settings: base.join("managed.json"),
            enterprise_settings: base.join("enterprise.json"),
            user_settings: base.join("user/settings.json"),
        };
        let cwd = base.join("project");
        let agent = base.join("agent");
        Self {
            _root: root,
            paths,
            cwd,
            agent,
        }
    }

    fn manager(&self, project_trusted: bool) -> SettingsManager {
        SettingsManager::create_with_config_paths(
            self.cwd.to_str().unwrap(),
            self.agent.to_str().unwrap(),
            SettingsManagerCreateOptions {
                project_trusted: Some(project_trusted),
            },
            &self.paths,
        )
    }

    fn user(&self) -> &Path {
        &self.paths.user_settings
    }

    fn project(&self) -> PathBuf {
        self.cwd.join(".kiana/settings.json")
    }

    fn local(&self) -> PathBuf {
        self.cwd.join(".kiana/settings.local.json")
    }

    fn audit(&self) -> PathBuf {
        self.agent.join("audit/config.jsonl")
    }
}

fn write_file(path: &Path, input: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, input).unwrap();
}

fn set_past_mtime(path: &Path) -> SystemTime {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(
            fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000)),
        )
        .unwrap();
    fs::metadata(path).unwrap().modified().unwrap()
}

fn assert_untouched(path: &Path, bytes: &[u8], mtime: SystemTime) {
    assert_eq!(fs::read(path).unwrap(), bytes, "{}", path.display());
    assert_eq!(
        fs::metadata(path).unwrap().modified().unwrap(),
        mtime,
        "{}",
        path.display()
    );
}

fn backup_prefix(path: &Path) -> String {
    format!("{}.bak.v0.", path.file_name().unwrap().to_str().unwrap())
}

fn backups(path: &Path) -> Vec<PathBuf> {
    let prefix = backup_prefix(path);
    fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_name().to_str().unwrap().starts_with(&prefix))
        .map(|entry| entry.path())
        .collect()
}

fn assert_private_file(_path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(_path).unwrap().permissions().mode() & 0o777,
            0o600,
            "{}",
            _path.display()
        );
    }
}

fn assert_migration(
    report: &MigrationReport,
    scope: ConfigLayerSource,
    path: &Path,
    original: &[u8],
) -> PathBuf {
    assert_eq!(report.scope, scope);
    assert_eq!(report.path, path);
    let MigrationFileOutcome::Migrated { from, to, backup } = &report.outcome else {
        panic!("expected a migration, got {:?}", report.outcome);
    };
    assert_eq!((*from, *to), (0, CURRENT_SETTINGS_VERSION));
    assert_eq!(backup.parent(), path.parent());
    let name = backup.file_name().unwrap().to_str().unwrap();
    let stamp = name.strip_prefix(&backup_prefix(path)).unwrap();
    let date = if let Some((stamp, suffix)) = stamp.split_once('-') {
        assert!(suffix.parse::<u32>().unwrap() > 0);
        stamp
    } else {
        stamp
    };
    assert_eq!(date.len(), 19);
    NaiveDateTime::parse_from_str(date, "%Y%m%dT%H%M%S%3fZ").unwrap();
    assert_eq!(fs::read(backup).unwrap(), original);
    assert_private_file(backup);
    backup.clone()
}

fn audit_lines(path: &Path) -> Vec<String> {
    assert_private_file(path);
    let audit = fs::read_to_string(path).unwrap();
    assert!(audit.ends_with('\n'));
    audit.lines().map(str::to_owned).collect()
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn assert_audit(
    line: &str,
    scope: ConfigLayerSource,
    path: &Path,
    backup: &Path,
    original: &[u8],
    written: &[u8],
) {
    let row = parse(line).unwrap();
    assert_eq!(line, stringify(&row));
    let expected = json!({
        "version": 1,
        "ts": row["ts"],
        "actor": "cli",
        "action": "migrate",
        "scope": scope.as_str(),
        "file": path,
        "key": null,
        "oldHash": format!("sha256:{}", sha256(original)),
        "newHash": format!("sha256:{}", sha256(written)),
        "fingerprint": format!("sha256:{}", sha256(written)),
        "result": "ok",
        "detail": {
            "fromVersion": 0,
            "toVersion": CURRENT_SETTINGS_VERSION,
            "backup": backup,
        },
    });
    assert_eq!(row, expected);
    assert_eq!(line, stringify(&expected));
    assert!(row["ts"].as_str().is_some_and(|ts| !ts.is_empty()));
}

#[test]
fn migration_is_idempotent_with_backups_and_audit() {
    let cancel = CancellationToken::new();
    let short = TestPaths::new();
    let original = br#"{"queueMode":"all","unknown":null,"theme":"migration-private-theme"}"#;
    write_file(short.user(), original);
    let before_mtime = set_past_mtime(short.user());
    let manager = short.manager(true);
    let before = manager.get_settings();
    assert_eq!(before.steering_mode, Some(SteeringMode::All));
    assert_untouched(short.user(), original, before_mtime);
    assert!(backups(short.user()).is_empty());
    assert!(!short.audit().exists());

    let reports = manager.migrate_files(&cancel).unwrap();
    assert_eq!(reports.len(), 1);
    let backup = assert_migration(&reports[0], ConfigLayerSource::User, short.user(), original);
    let written = fs::read(short.user()).unwrap();
    let mut value = parse(std::str::from_utf8(original).unwrap()).unwrap();
    migrate_to_current(&mut value).unwrap();
    assert_eq!(
        written,
        format!("{}\n", stringify_pretty(&value, 2)).as_bytes()
    );
    assert_eq!(manager.get_settings(), before);
    let lines = audit_lines(&short.audit());
    assert_eq!(lines.len(), 1);
    assert_audit(
        &lines[0],
        ConfigLayerSource::User,
        short.user(),
        &backup,
        original,
        &written,
    );
    let written_mtime = set_past_mtime(short.user());
    for _ in 0..2 {
        assert!(manager.migrate_files(&cancel).unwrap().is_empty());
        assert_untouched(short.user(), &written, written_mtime);
        assert_eq!(
            backups(short.user()).as_slice(),
            std::slice::from_ref(&backup)
        );
        assert_eq!(audit_lines(&short.audit()), lines);
    }

    let retention = TestPaths::new();
    let manager = retention.manager(true);
    let mut created = Vec::new();
    for index in 0..4 {
        let model = format!("migration-private-model-{index}");
        let original = format!("{{ \"defaultModel\": \"{model}\" }}\n");
        write_file(retention.user(), original.as_bytes());
        let reports = manager.migrate_files(&cancel).unwrap();
        assert_eq!(reports.len(), 1);
        let backup = assert_migration(
            &reports[0],
            ConfigLayerSource::User,
            retention.user(),
            original.as_bytes(),
        );
        assert!(!created.contains(&backup));
        assert_eq!(manager.get_default_model().as_deref(), Some(model.as_str()));
        let lines = audit_lines(&retention.audit());
        assert_eq!(lines.len(), index + 1);
        assert_audit(
            lines.last().unwrap(),
            ConfigLayerSource::User,
            retention.user(),
            &backup,
            original.as_bytes(),
            &fs::read(retention.user()).unwrap(),
        );
        assert!(!lines.last().unwrap().contains(&model));
        created.push(backup);
        assert_eq!(backups(retention.user()).len(), (index + 1).min(3));
    }
    assert!(!created[0].exists());
    assert!(created[1..].iter().all(|backup| backup.is_file()));

    let read_only_path = TestPaths::new();
    let local = read_only_path.local();
    let project = read_only_path.project();
    let files: [(&Path, &[u8]); 3] = [
        (read_only_path.user(), br#"{"queueMode":"all"}"#),
        (&local, br#"{"websockets":true}"#),
        (&project, br#"{"theme":"project-theme"}"#),
    ];
    let states = files.map(|(path, bytes)| {
        write_file(path, bytes);
        (path, bytes, set_past_mtime(path))
    });
    let manager = read_only_path.manager(true);
    let effective = manager.get_settings();
    assert_eq!(effective.steering_mode, Some(SteeringMode::All));
    assert_eq!(effective.transport, Some(TransportSetting::Websocket));
    assert_eq!(effective.theme.as_deref(), Some("project-theme"));
    for (path, bytes, mtime) in states {
        assert_untouched(path, bytes, mtime);
        assert!(backups(path).is_empty());
    }
    assert!(!read_only_path.audit().exists());
}

fn assert_read_only_error(result: Result<(), SettingsValueError>) {
    let error = result.unwrap_err();
    assert!(
        error.message().contains("settings_version_too_new"),
        "{error}"
    );
}

#[tokio::test]
async fn bad_or_newer_files_are_never_rewritten() {
    let cancel = CancellationToken::new();
    let invalid: &[&[u8]] = &[
        br#"{"theme": ]"#,
        b"3",
        b"null",
        br#"{"settingsVersion":"1","theme":"dark"}"#,
        br#"{"settingsVersion":1.5,"theme":"dark"}"#,
    ];
    for original in invalid {
        let paths = TestPaths::new();
        write_file(paths.user(), original);
        let mtime = set_past_mtime(paths.user());
        let manager = paths.manager(true);
        let _ = manager.get_settings();
        assert!(manager.migrate_files(&cancel).is_err());
        let errors = manager.drain_errors();
        assert!(
            errors
                .iter()
                .any(|error| error.path.as_deref() == paths.user().to_str()),
            "{errors:?}"
        );
        assert_untouched(paths.user(), original, mtime);
        assert!(backups(paths.user()).is_empty());
        assert!(!paths.audit().exists());
    }

    let paths = TestPaths::new();
    let project = paths.project();
    let local = paths.local();
    let files: [(&Path, &[u8]); 3] = [
        (
            paths.user(),
            br#"{"settingsVersion":2,"defaultModel":"newer-user","queueMode":"all"}"#,
        ),
        (
            &project,
            br#"{"settingsVersion":2,"defaultProvider":"newer-project"}"#,
        ),
        (&local, br#"{"settingsVersion":2,"theme":"newer-local"}"#),
    ];
    let states = files.map(|(path, bytes)| {
        write_file(path, bytes);
        (path, bytes, set_past_mtime(path))
    });
    let manager = paths.manager(true);
    let before = manager.get_settings();
    assert_eq!(before.default_model.as_deref(), Some("newer-user"));
    assert_eq!(before.default_provider.as_deref(), Some("newer-project"));
    assert_eq!(before.theme.as_deref(), Some("newer-local"));
    assert_ne!(before.steering_mode, Some(SteeringMode::All));
    assert_read_only_error(manager.update_global_permissions(|_| panic!("updated User")));
    assert_read_only_error(manager.update_project_permissions(|_| panic!("updated Project")));
    assert_read_only_error(manager.update_local_permissions(|_| panic!("updated Local")));
    assert_read_only_error(manager.set_project_skill_paths(vec!["not-written".into()]));
    assert_read_only_error(manager.set_compaction_enabled(false));
    assert_read_only_error(
        manager
            .commit_permissions(SettingsScope::Global, None, json!({"allow": []}))
            .await,
    );
    assert_read_only_error(
        manager
            .commit_permissions(SettingsScope::Project, None, json!({"allow": []}))
            .await,
    );
    manager.drain_errors();
    manager.set_default_model("not-written".into());
    manager.flush().await;
    assert_eq!(manager.get_settings(), before);
    assert!(manager.drain_errors().iter().any(|error| {
        error.path.as_deref() == paths.user().to_str()
            && error.message().contains("settings_version_too_new")
    }));
    let reports = manager.migrate_files(&cancel).unwrap();
    assert_eq!(reports.len(), 2);
    for (scope, path) in [
        (ConfigLayerSource::User, paths.user()),
        (ConfigLayerSource::Local, local.as_path()),
    ] {
        let report = reports.iter().find(|report| report.scope == scope).unwrap();
        assert_eq!(report.path, path);
        assert!(matches!(
            report.outcome,
            MigrationFileOutcome::SkippedTooNew {
                found: 2,
                supported: CURRENT_SETTINGS_VERSION,
            }
        ));
    }
    for (path, bytes, mtime) in states {
        assert_untouched(path, bytes, mtime);
        assert!(backups(path).is_empty());
    }
    assert!(!paths.audit().exists());

    let paths = TestPaths::new();
    write_file(paths.user(), br#"{"defaultModel":"v0"}"#);
    let manager = paths.manager(true);
    let newer = br#"{"settingsVersion":2,"defaultModel":"v2"}"#;
    write_file(paths.user(), newer);
    let mtime = set_past_mtime(paths.user());
    assert!(matches!(
        manager.migrate_files(&cancel).unwrap()[0].outcome,
        MigrationFileOutcome::SkippedTooNew { found: 2, .. }
    ));
    assert_eq!(manager.get_default_model().as_deref(), Some("v2"));
    assert_read_only_error(manager.update_global_permissions(|_| panic!("updated User")));
    assert_untouched(paths.user(), newer, mtime);
    assert!(!paths.audit().exists());

    let local = paths.local();
    let newer_with_bom = b"\xef\xbb\xbf{\"settingsVersion\":2,\"theme\":\"newer-local\"}";
    write_file(&local, newer_with_bom);
    let mtime = set_past_mtime(&local);
    manager.reload().await;
    assert_eq!(manager.get_theme_setting().as_deref(), Some("newer-local"));
    assert_read_only_error(manager.update_local_permissions(|_| panic!("updated Local")));
    assert_untouched(&local, newer_with_bom, mtime);

    let paths = TestPaths::new();
    let policy = &paths.paths.managed_settings;
    let original = br#"{"settingsVersion":2,"disableBypassPermissionsMode":true}"#;
    write_file(policy, original);
    let mtime = set_past_mtime(policy);
    let (layers, errors) = ConfigLayers::with_paths(&paths.cwd, &paths.paths);
    assert!(errors.is_empty(), "{errors:?}");
    let expected = ConfigLayersError::PolicyVersionTooNew {
        path: policy.clone(),
        found: 2,
        supported: CURRENT_SETTINGS_VERSION,
    };
    assert_eq!(layers.resolve().unwrap_err(), expected);
    let manager = paths.manager(true);
    assert_eq!(manager.resolve_error(), Some(expected));
    assert_untouched(policy, original, mtime);
    assert!(backups(policy).is_empty());
    assert!(!paths.audit().exists());
}

#[test]
fn local_writeback_respects_trust_project_scope_and_cancellation() {
    let paths = TestPaths::new();
    let local = paths.local();
    let project = paths.project();
    let local_original = br#"{"queueMode":"all","theme":"local-theme"}"#;
    let project_original = br#"{"defaultModel":"project-model"}"#;
    write_file(&local, local_original);
    write_file(&project, project_original);
    let local_mtime = set_past_mtime(&local);
    let project_mtime = set_past_mtime(&project);
    let cancel = CancellationToken::new();
    assert!(
        paths
            .manager(false)
            .migrate_files(&cancel)
            .unwrap()
            .is_empty()
    );
    let manager = paths.manager(true);
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        manager.migrate_files(&cancelled),
        Err(MigrationError::Cancelled)
    ));
    assert_untouched(&local, local_original, local_mtime);
    assert_untouched(&project, project_original, project_mtime);
    assert!(backups(&local).is_empty());
    assert!(!paths.audit().exists());

    let before = manager.get_settings();
    let reports = manager.migrate_files(&cancel).unwrap();
    assert_eq!(reports.len(), 1);
    let backup = assert_migration(
        &reports[0],
        ConfigLayerSource::Local,
        &local,
        local_original,
    );
    assert_eq!(manager.get_settings(), before);
    assert_untouched(&project, project_original, project_mtime);
    assert!(backups(&project).is_empty());
    let lines = audit_lines(&paths.audit());
    assert_eq!(lines.len(), 1);
    assert_audit(
        &lines[0],
        ConfigLayerSource::Local,
        &local,
        &backup,
        local_original,
        &fs::read(&local).unwrap(),
    );
}
