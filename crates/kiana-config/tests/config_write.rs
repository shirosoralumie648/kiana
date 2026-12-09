//! 验证单键设置的分层读取、写前校验和原子提交。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::permissions::{local_settings_path, project_settings_path};
use kiana_config::settings::{
    ConfigPaths, FingerprintExpectation, PROJECT_NOT_TRUSTED_WRITE_MESSAGE, SettingsManager,
    SettingsManagerCreateOptions, SettingsScope,
};
use serde_json::json;
use sha2::{Digest, Sha256};

struct TestFiles {
    _root: tempfile::TempDir,
    project: PathBuf,
    agent: PathBuf,
    paths: ConfigPaths,
}

impl TestFiles {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let agent = root.path().join("agent");
        fs::create_dir_all(project_settings_path(&project).parent().unwrap()).unwrap();
        fs::create_dir(&agent).unwrap();
        let paths = ConfigPaths {
            system_dir: root.path().join("system"),
            managed_settings: root.path().join("managed.json"),
            enterprise_settings: root.path().join("enterprise.json"),
            user_settings: agent.join("settings.json"),
        };
        Self {
            _root: root,
            project,
            agent,
            paths,
        }
    }

    fn manager(&self, trusted: bool) -> SettingsManager {
        SettingsManager::create_with_config_paths(
            &self.project.to_string_lossy(),
            &self.agent.to_string_lossy(),
            SettingsManagerCreateOptions {
                project_trusted: Some(trusted),
            },
            &self.paths,
        )
    }
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn fixed_mtime(path: &Path) -> SystemTime {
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

#[test]
fn get_uses_merged_layers() {
    let files = TestFiles::new();
    let user_path = &files.paths.user_settings;
    let project_path = project_settings_path(&files.project);
    let user = br#"{"theme":"light"}"#;
    let project = br#"{"theme":"dark","queueMode":"all"}"#;
    fs::write(user_path, user).unwrap();
    fs::write(&project_path, project).unwrap();
    let manager = files.manager(true);

    for (scope, value, origin, path, bytes) in [
        (
            None,
            "dark",
            ConfigLayerSource::Project,
            &project_path,
            project.as_slice(),
        ),
        (
            Some(SettingsScope::Project),
            "dark",
            ConfigLayerSource::Project,
            &project_path,
            project.as_slice(),
        ),
        (
            Some(SettingsScope::Global),
            "light",
            ConfigLayerSource::User,
            user_path,
            user.as_slice(),
        ),
    ] {
        let info = manager.get_key_info("theme", scope);
        assert_eq!(info.key, "theme");
        assert_eq!(info.value, Some(json!(value)));
        assert_eq!(info.origin, Some(origin));
        assert_eq!(info.scope, scope);
        assert_eq!(info.file.as_ref(), Some(path));
        assert_eq!(info.fingerprint, Some(sha256(bytes)));
    }

    let missing = manager.get_key_info("nope", None);
    assert_eq!(missing.key, "nope");
    assert_eq!(missing.value, None);
    assert_eq!(missing.origin, None);
    assert_eq!(missing.scope, None);
    assert_eq!(missing.file, None);
    assert_eq!(missing.fingerprint, None);

    for scope in [None, Some(SettingsScope::Project)] {
        let migrated = manager.get_key_info("steeringMode", scope);
        assert_eq!(migrated.value, Some(json!("all")));
        assert_eq!(migrated.origin, Some(ConfigLayerSource::Project));
        assert_eq!(migrated.fingerprint, Some(sha256(project)));
    }
    assert_eq!(fs::read(&project_path).unwrap(), project);

    manager.push_session_layer(json!({"theme":"night"}));
    let session = manager.get_key_info("theme", None);
    assert_eq!(session.value, Some(json!("night")));
    assert_eq!(session.origin, Some(ConfigLayerSource::Session));
    assert_eq!(session.file, None);
    assert_eq!(session.fingerprint, None);
    assert_eq!(
        manager
            .get_key_info("theme", Some(SettingsScope::Project))
            .value,
        Some(json!("dark"))
    );
}

#[test]
fn persist_uses_atomic_rename() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let files = TestFiles::new();
    let path = project_settings_path(&files.project);
    let manager = files.manager(true);
    let scope = SettingsScope::Project;
    let any = &FingerprintExpectation::Any;
    let expected = b"{\n  \"settingsVersion\": 1,\n  \"theme\": \"dark\"\n}";

    let first = manager
        .set_value(scope, "theme", json!("dark"), any)
        .unwrap();
    assert!(first.modified);
    assert_eq!(first.fingerprint, Some(sha256(expected)));
    assert_eq!(fs::read(&path).unwrap(), expected);

    #[cfg(unix)]
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let mtime = fixed_mtime(&path);
    let same = manager
        .set_value(scope, "theme", json!("dark"), any)
        .unwrap();
    assert!(!same.modified);
    assert_eq!(same.fingerprint, first.fingerprint);
    assert_eq!(fs::read(&path).unwrap(), expected);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), mtime);

    let changed = manager
        .set_value(scope, "theme", json!("light"), any)
        .unwrap();
    assert!(changed.modified);
    let changed_bytes = fs::read(&path).unwrap();
    assert_eq!(changed.fingerprint, Some(sha256(&changed_bytes)));
    assert_ne!(changed.fingerprint, first.fingerprint);
    assert_eq!(manager.get_theme().as_deref(), Some("light"));

    let mut entries: Vec<_> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    assert_eq!(
        entries,
        [path.clone(), path.with_file_name("settings.json.lockfile")]
    );

    #[cfg(unix)]
    {
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let mtime = fixed_mtime(&path);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        for theme in ["dark", "light"] {
            let error = manager
                .set_value(scope, "theme", json!(theme), any)
                .unwrap_err();
            assert!(
                error.message().contains("read-only or not a regular file"),
                "{error}"
            );
        }
        assert_eq!(fs::read(&path).unwrap(), changed_bytes);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), mtime);
        assert_eq!(manager.get_theme().as_deref(), Some("light"));
    }
}

#[test]
fn set_value_validates_before_write() {
    let files = TestFiles::new();
    let path = &files.paths.user_settings;
    let original = br#"{"theme":"light","unknownExtension":true}"#;
    fs::write(path, original).unwrap();
    let mtime = fixed_mtime(path);
    let manager = files.manager(true);
    let scope = SettingsScope::Global;
    let before = manager.get_settings();

    for (key, value, code, suggestion) in [
        ("theme", json!(123), "invalid-type", "dark"),
        (
            "transport",
            json!("carrier-pigeon"),
            "invalid-value",
            "websocket-cached",
        ),
        (
            "permissons.allow",
            json!([]),
            "unknown-field",
            "permissions",
        ),
    ] {
        let error = manager
            .set_value(scope, key, value, &FingerprintExpectation::Any)
            .unwrap_err();
        assert!(error.message().contains(code), "{error}");
        assert!(error.message().contains(suggestion), "{error}");
        assert_eq!(fs::read(path).unwrap(), original);
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), mtime);
        assert_eq!(
            manager.fingerprint_of_file(scope).unwrap(),
            Some(sha256(original))
        );
        assert_eq!(manager.get_settings(), before);
    }
    assert!(manager.drain_errors().is_empty());
}

#[test]
fn expected_fingerprint_mismatch_does_not_write() {
    let files = TestFiles::new();
    let path = &files.paths.user_settings;
    let scope = SettingsScope::Global;
    let original = br#"{"theme":"light"}"#;
    fs::write(path, original).unwrap();
    let manager = files.manager(true);
    let fingerprint = manager.get_key_info("theme", None).fingerprint.unwrap();
    let before = manager.get_settings();

    let external = br#"{ "theme": "light", "unknownExtension": true, "settingsVersion": 1 }"#;
    fs::write(path, external).unwrap();
    let mtime = fixed_mtime(path);
    for expected in [
        FingerprintExpectation::Sha256(fingerprint),
        FingerprintExpectation::Absent,
    ] {
        let error = manager
            .set_value(scope, "theme", json!("dark"), &expected)
            .unwrap_err();
        assert!(error.message().contains("config_conflict"), "{error}");
        assert_eq!(fs::read(path).unwrap(), external);
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), mtime);
        assert_eq!(manager.get_settings(), before);
    }
    assert!(manager.drain_errors().is_empty());

    let changed = manager
        .set_value(scope, "theme", json!("dark"), &FingerprintExpectation::Any)
        .unwrap();
    assert!(changed.modified);
    let expected =
        b"{\n  \"settingsVersion\": 1,\n  \"theme\": \"dark\",\n  \"unknownExtension\": true\n}";
    assert_eq!(fs::read(path).unwrap(), expected);
    assert_eq!(changed.fingerprint, Some(sha256(expected)));

    let fingerprint = FingerprintExpectation::Sha256(changed.fingerprint.unwrap());
    let changed = manager
        .set_value(scope, "theme", json!("light"), &fingerprint)
        .unwrap();
    assert!(changed.modified);
    assert_eq!(changed.fingerprint, Some(sha256(&fs::read(path).unwrap())));
    assert_eq!(manager.get_theme().as_deref(), Some("light"));

    manager.set_theme("dark".to_owned());
    assert!(manager.drain_errors().is_empty());
    assert_eq!(manager.get_theme().as_deref(), Some("dark"));
    assert_eq!(
        kiana_json::parse(&fs::read_to_string(path).unwrap()).unwrap()["theme"],
        "dark"
    );
}

#[test]
fn local_single_key_edits_obey_project_trust_and_preserve_siblings() {
    let files = TestFiles::new();
    let local = local_settings_path(&files.project);
    let manager = files.manager(false);
    let absent = &FingerprintExpectation::Absent;
    for scope in [SettingsScope::Project, SettingsScope::Local] {
        let error = manager
            .set_value(scope, "theme", json!("dark"), absent)
            .unwrap_err();
        assert_eq!(error.message(), PROJECT_NOT_TRUSTED_WRITE_MESSAGE);
        let error = manager.unset_value(scope, "theme", absent).unwrap_err();
        assert_eq!(error.message(), PROJECT_NOT_TRUSTED_WRITE_MESSAGE);
    }
    assert!(!local.exists());
    assert!(!project_settings_path(&files.project).exists());

    manager.set_project_trusted(true);
    let scope = SettingsScope::Local;
    assert_eq!(manager.fingerprint_of_file(scope).unwrap(), None);
    let missing = manager.unset_value(scope, "env.REMOVE", absent).unwrap();
    assert!(!missing.modified);
    assert_eq!(missing.fingerprint, None);
    assert!(!local.exists());

    let before = manager
        .set_value(
            scope,
            "env",
            json!({"KEEP":"kept","REMOVE":"remove"}),
            absent,
        )
        .unwrap();
    assert!(before.modified);
    let same = manager
        .set_value(
            scope,
            "env",
            json!({"REMOVE":"remove","KEEP":"kept"}),
            &FingerprintExpectation::Any,
        )
        .unwrap();
    assert!(!same.modified);
    assert_eq!(same.fingerprint, before.fingerprint);
    let info = manager.get_key_info("env.REMOVE", Some(scope));
    assert_eq!(info.key, "env.REMOVE");
    assert_eq!(info.value, Some(json!("remove")));
    assert_eq!(info.origin, Some(ConfigLayerSource::Local));
    assert_eq!(info.scope, Some(scope));
    assert_eq!(info.file.as_ref(), Some(&local));
    assert_eq!(info.fingerprint, before.fingerprint);
    assert_eq!(
        manager.get_key_info("env.REMOVE", None).origin,
        Some(ConfigLayerSource::Local)
    );

    let matching = FingerprintExpectation::Sha256(before.fingerprint.unwrap());
    let after = manager.unset_value(scope, "env.REMOVE", &matching).unwrap();
    assert!(after.modified);
    assert_eq!(after.fingerprint, Some(sha256(&fs::read(&local).unwrap())));
    assert_eq!(manager.get_key_info("env.REMOVE", None).value, None);
    assert_eq!(
        manager.get_key_info("env.KEEP", None).value,
        Some(json!("kept"))
    );
    assert!(!project_settings_path(&files.project).exists());
}

#[test]
fn policy_scopes_can_be_read_but_not_written() {
    let files = TestFiles::new();
    let managed = &files.paths.managed_settings;
    let original = br#"{"theme":"light"}"#;
    fs::write(managed, original).unwrap();
    let manager = files.manager(true);
    let any = &FingerprintExpectation::Any;

    let info = manager.get_key_info("theme", Some(SettingsScope::Managed));
    assert_eq!(info.value, Some(json!("light")));
    assert_eq!(info.origin, Some(ConfigLayerSource::Managed));
    assert_eq!(info.scope, Some(SettingsScope::Managed));
    assert_eq!(info.file.as_ref(), Some(managed));
    assert_eq!(info.fingerprint, Some(sha256(original)));

    let missing = manager.get_key_info("theme", Some(SettingsScope::Enterprise));
    assert_eq!(missing.scope, Some(SettingsScope::Enterprise));
    assert_eq!(missing.value, None);
    assert_eq!(missing.origin, None);
    assert_eq!(missing.file, None);
    assert_eq!(missing.fingerprint, None);

    for scope in [
        SettingsScope::Managed,
        SettingsScope::System,
        SettingsScope::Enterprise,
    ] {
        let error = manager
            .set_value(scope, "theme", json!("dark"), any)
            .unwrap_err();
        assert!(error.message().contains("read-only"), "{error}");
        let error = manager.unset_value(scope, "theme", any).unwrap_err();
        assert!(error.message().contains("read-only"), "{error}");
    }
    assert_eq!(fs::read(managed).unwrap(), original);
    assert!(!files.paths.system_dir.exists());
    assert!(!files.paths.enterprise_settings.exists());
}

#[cfg(unix)]
#[test]
fn global_single_key_edit_writes_through_regular_symlink() {
    let files = TestFiles::new();
    let link = &files.paths.user_settings;
    let target = files.agent.join("target.json");
    let original = br#"{"theme":"light"}"#;
    fs::write(&target, original).unwrap();
    std::os::unix::fs::symlink("target.json", link).unwrap();
    let manager = files.manager(true);
    let scope = SettingsScope::Global;

    let before = manager.get_key_info("theme", Some(scope));
    assert_eq!(before.file.as_ref(), Some(link));
    assert_eq!(before.fingerprint, Some(sha256(original)));
    let outcome = manager
        .set_value(
            scope,
            "theme",
            json!("dark"),
            &FingerprintExpectation::Sha256(before.fingerprint.unwrap()),
        )
        .unwrap();
    assert!(outcome.modified);
    assert_eq!(fs::read_link(link).unwrap(), Path::new("target.json"));
    let written = fs::read(&target).unwrap();
    assert_eq!(outcome.fingerprint, Some(sha256(&written)));
    assert_eq!(
        written,
        b"{\n  \"settingsVersion\": 1,\n  \"theme\": \"dark\"\n}"
    );
}

#[cfg(unix)]
#[test]
fn fifo_and_non_regular_paths_are_rejected() {
    use std::os::unix::fs::symlink;
    use std::process::Command;
    use std::sync::mpsc;

    use kiana_config::settings::{FileSettingsStorage, SettingsStorage};

    let files = TestFiles::new();
    let fifo = files.agent.join("fifo");
    let status = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(status.success());
    let (done, results) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let storage = FileSettingsStorage::new(
            &files.project.to_string_lossy(),
            &files.agent.to_string_lossy(),
        );
        let scope = SettingsScope::Global;
        let path = &files.paths.user_settings;
        let check = |kind| {
            let read = storage.with_lock(scope, &mut |_| panic!("读取回调不应执行"));
            let write = storage.with_lock_atomic(scope, &mut |_| panic!("写入回调不应执行"));
            done.send((kind, read.unwrap_err(), write.unwrap_err()))
                .unwrap();
        };
        fs::rename(&fifo, path).unwrap();
        check("FIFO");
        fs::rename(path, &fifo).unwrap();
        symlink(&fifo, path).unwrap();
        check("指向 FIFO 的符号链接");
        fs::remove_file(path).unwrap();
        fs::create_dir(path).unwrap();
        check("目录");
    });
    for _ in 0..3 {
        let (kind, read, write) = results.recv_timeout(Duration::from_secs(5)).unwrap();
        for error in [read, write] {
            assert!(
                error
                    .to_string()
                    .contains("read-only or not a regular file"),
                "{kind}: {error}"
            );
        }
    }
    worker.join().unwrap();
}
