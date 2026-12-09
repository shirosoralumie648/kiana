use std::fs;
use std::path::Path;
use std::sync::Barrier;
use std::thread;

use kiana_config::atomic_file::{
    AtomicWriteMode, acquire_lock_sync_with_retry, acquire_lock_sync_with_retry_at, write_atomic,
};
use kiana_config::settings::{FileSettingsStorage, SettingsScope, SettingsStorage};
use tempfile::tempdir;

#[cfg(unix)]
#[test]
fn applies_mode_policy_to_new_and_existing_files() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempdir().unwrap();
    for (name, policy, new_mode, updated_mode) in [
        ("mcp.local.json", AtomicWriteMode::Private, 0o600, 0o600),
        ("mcp.json", AtomicWriteMode::ProjectShared, 0o644, 0o664),
        (
            "trust.json",
            AtomicWriteMode::PreserveOrPrivate,
            0o600,
            0o664,
        ),
    ] {
        let path = directory.path().join(name);
        let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        write_atomic(&path, b"old", policy).unwrap();
        assert_eq!(mode(), new_mode, "{name}");

        fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
        write_atomic(&path, b"new", policy).unwrap();
        assert_eq!(mode(), updated_mode, "{name}");
        assert_eq!(fs::read(&path).unwrap(), b"new");
    }
}

#[cfg(unix)]
#[test]
fn settings_local_write_tightens_legacy_mode() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempdir().unwrap();
    let path = directory.path().join("settings.local.json");
    fs::write(&path, br#"{"theme":"dark"}"#).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

    kiana_config::settings::permissions::update_permissions_file(&path, |permissions| {
        permissions["enabledMcpjsonServers"] = serde_json::json!(["docs"]);
        Ok(true)
    })
    .unwrap();

    let text = fs::read_to_string(&path).unwrap();
    let settings: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(settings["theme"], "dark");
    assert_eq!(
        settings["permissions"]["enabledMcpjsonServers"],
        serde_json::json!(["docs"])
    );
    assert!(!text.ends_with('\n'));
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn ignores_existing_crash_temporary_file_and_leaves_no_new_one() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("mcp.local.json");
    let crash_file = directory.path().join("mcp.local.json.tmp.999.123");
    fs::write(&path, br#"{"mcpServers":{}}"#).unwrap();
    fs::write(&crash_file, b"{").unwrap();
    assert_eq!(read_json(&path)["mcpServers"], serde_json::json!({}));

    write_atomic(
        &path,
        br#"{"mcpServers":{"docs":{"command":"docs"}}}"#,
        AtomicWriteMode::Private,
    )
    .unwrap();

    assert_eq!(read_json(&path)["mcpServers"]["docs"]["command"], "docs");
    assert_eq!(fs::read(&crash_file).unwrap(), b"{");
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn refuses_symlinks_with_existing_and_missing_referents() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().unwrap();
    let path = directory.path().join("mcp.json");
    let referent = directory.path().join("original.json");
    fs::write(&referent, b"original").unwrap();
    symlink(&referent, &path).unwrap();

    assert!(write_atomic(&path, b"replacement", AtomicWriteMode::ProjectShared).is_err());
    assert_eq!(fs::read(&referent).unwrap(), b"original");
    assert_eq!(fs::read_link(&path).unwrap(), referent);
    fs::remove_file(&referent).unwrap();

    assert!(write_atomic(&path, b"replacement", AtomicWriteMode::ProjectShared).is_err());
    assert_eq!(fs::read_link(&path).unwrap(), referent);
    assert!(!referent.exists());
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn refuses_a_symlink_parent_directory() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().unwrap();
    let referent = directory.path().join("outside");
    let link = directory.path().join(".kiana");
    fs::create_dir(&referent).unwrap();
    symlink(&referent, &link).unwrap();

    assert!(
        write_atomic(
            &link.join("mcp.json"),
            b"{}",
            AtomicWriteMode::ProjectShared
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(&referent).unwrap().count(), 0);
}

#[test]
fn concurrent_read_modify_write_shares_a_stable_lock_file() {
    const WRITERS: u64 = 4;
    let directory = tempdir().unwrap();
    let path = directory.path().join("mcp.json");
    let lock = directory.path().join("mcp.json.lockfile");
    write_atomic(&path, b"0", AtomicWriteMode::ProjectShared).unwrap();

    let start = Barrier::new(WRITERS as usize + 1);
    thread::scope(|scope| {
        for id in 0..WRITERS {
            let (start, path, lock) = (&start, &path, &lock);
            let parent = directory.path();
            scope.spawn(move || {
                start.wait();
                let _guard = loop {
                    let result = if id % 2 == 0 {
                        acquire_lock_sync_with_retry(path)
                    } else {
                        acquire_lock_sync_with_retry_at(parent, lock)
                    };
                    match result {
                        Ok(guard) => break guard,
                        Err(kiana_config::atomic_file::LockError::Locked { .. }) => {
                            thread::sleep(std::time::Duration::from_millis(10));
                        }
                        Err(error) => panic!("unexpected lock error: {error}"),
                    }
                };
                assert!(lock.is_file());
                let count = read_json(path).as_u64().unwrap();
                write_atomic(
                    path,
                    (count + 1).to_string().as_bytes(),
                    AtomicWriteMode::ProjectShared,
                )
                .unwrap();
            });
        }
        start.wait();
        for _ in 0..100 {
            assert!(read_json(&path).as_u64().unwrap() <= WRITERS);
            thread::yield_now();
        }
    });

    assert_eq!(read_json(&path), WRITERS);
    assert!(lock.is_file());
}

#[test]
fn reads_settings_while_a_writer_holds_the_lock() {
    let directory = tempdir().unwrap();
    let root = directory.path().to_str().unwrap();
    let storage = FileSettingsStorage::new(root, root);
    let path = Path::new(storage.global_settings_path());
    write_atomic(path, b"{}", AtomicWriteMode::Private).unwrap();
    let _held = acquire_lock_sync_with_retry(path).unwrap();

    storage
        .with_lock(SettingsScope::Global, &mut |current| {
            assert_eq!(current, Some("{}"));
            Ok(None)
        })
        .unwrap();
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
