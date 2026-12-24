use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kiana_memory::lock::FileLock;
use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryError, MemoryScope, MemoryService, MemoryStore,
    MemoryType, ScopePaths, WriteBatch, WriteSource, parse_index, read_audit,
};

fn capture_tree(path: &Path, snapshot: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => {
            snapshot.insert(path.to_owned(), None);
            for child in fs::read_dir(path).unwrap() {
                capture_tree(&child.unwrap().path(), snapshot);
            }
        }
        Ok(_) => {
            snapshot.insert(path.to_owned(), Some(fs::read(path).unwrap()));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => panic!("cannot snapshot {}: {error}", path.display()),
    }
}

fn business_files(paths: &ScopePaths) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut snapshot = BTreeMap::new();
    for path in [&paths.index_path, &paths.topics_dir, &paths.state_dir] {
        capture_tree(path, &mut snapshot);
    }
    snapshot
}

fn add_entry() -> WriteBatch {
    WriteBatch::new().add(MemoryEntryDraft::new(
        "deploy-rule",
        "production deployments need approval",
        MemoryType::User,
        "Get approval before deploying to production.",
    ))
}

#[test]
fn write_lock_timeout_does_not_touch_disk() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path());
    let config = MemoryConfig {
        lock_timeout: Duration::from_millis(100),
        ..Default::default()
    };
    let service = MemoryService::trusted(MemoryStore::open(paths.clone(), config).unwrap());
    let empty_index = service.store_snapshot().unwrap().index;
    fs::write(&paths.index_path, empty_index).unwrap();
    fs::write(paths.state_dir.join("sentinel"), b"existing state").unwrap();
    let held = FileLock::acquire(&paths.lock_path, Duration::from_secs(5)).unwrap();
    let before = business_files(&paths);
    let display = regex::Regex::new(r"^memory lock timed out after \d+ ms at ").unwrap();

    let add_error = service.apply(add_entry(), WriteSource::Test).unwrap_err();
    assert!(matches!(add_error, MemoryError::LockTimeout { .. }));
    assert!(display.is_match(&add_error.to_string()), "{add_error}");
    assert_eq!(business_files(&paths), before);

    let rebuild_error = service.rebuild_index(1).unwrap_err();
    assert!(matches!(rebuild_error, MemoryError::LockTimeout { .. }));
    assert!(
        display.is_match(&rebuild_error.to_string()),
        "{rebuild_error}"
    );
    assert_eq!(business_files(&paths), before);

    drop(held);
    service.apply(add_entry(), WriteSource::Test).unwrap();
    let index = fs::read_to_string(&paths.index_path).unwrap();
    assert_eq!(parse_index(&index).unwrap().revision, 1);
    assert_eq!(fs::read_dir(&paths.topics_dir).unwrap().count(), 1);
    assert!(paths.entry_path("deploy-rule").is_file());
}

#[test]
fn read_summary_handles_missing_blank_and_versioned_text() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path());
    let store = MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap();
    assert_eq!(store.read_summary().unwrap(), None);
    for blank in ["", " \n\t", "<!-- kiana-memory-summary: 1 -->\n\n"] {
        fs::write(&paths.summary_path, blank).unwrap();
        assert_eq!(store.read_summary().unwrap(), None);
    }
    for text in [
        "Release notes\n- Use the deploy checklist.\n",
        "<!-- kiana-memory-summary: 1 -->\r\nRelease notes\n- Use the deploy checklist.\n",
    ] {
        fs::write(&paths.summary_path, text).unwrap();
        assert_eq!(
            store.read_summary().unwrap().as_deref(),
            Some("Release notes\n- Use the deploy checklist."),
        );
    }
    fs::write(&paths.summary_path, "<!-- kiana-memory-summary: 99 -->\n").unwrap();
    assert!(matches!(
        store.read_summary(),
        Err(MemoryError::UnsupportedFormat { version: 99, .. }),
    ));
}

#[test]
fn read_summary_truncates_at_a_unicode_character_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path());
    let store = MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap();
    let expected = "记🦀".repeat(2_000);
    fs::write(&paths.summary_path, format!("{expected}截断")).unwrap();
    assert_eq!(store.read_summary().unwrap(), Some(expected));
}

#[test]
fn open_existing_leaves_uninitialized_paths_unmodified() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path().join("memory"));
    let config = MemoryConfig::default();
    assert!(
        MemoryStore::open_existing(paths.clone(), config.clone())
            .unwrap()
            .is_none()
    );
    assert!(!paths.root.exists());

    fs::create_dir(&paths.root).unwrap();
    let store = MemoryStore::open_existing(paths.clone(), config)
        .unwrap()
        .unwrap();
    assert_eq!(store.load_snapshot().unwrap().revision, 0);
    assert_eq!(fs::read_dir(&paths.root).unwrap().count(), 0);

    fs::remove_dir(&paths.root).unwrap();
    let service = MemoryService::trusted(store);
    for error in [
        service.store().rebuild_index_with(false).unwrap_err(),
        service.rebuild_index_with(1, false).unwrap_err(),
    ] {
        assert!(matches!(
            error,
            MemoryError::Io { path, source }
                if path == paths.root && source.kind() == ErrorKind::NotFound
        ));
    }
    assert!(!paths.root.exists());
}

#[test]
fn rebuild_index_with_tolerates_corruption_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path());
    let store = MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap();
    let service = MemoryService::trusted(store);
    service.apply(add_entry(), WriteSource::Test).unwrap();
    service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                "approval-owner",
                "who approves releases",
                MemoryType::User,
                "The release manager approves production deployments.",
            )),
            WriteSource::Test,
        )
        .unwrap();
    assert!(!service.store().rebuild_index_with(false).unwrap().changed);

    fs::write(paths.root.join(".MEMORY.md.tmp.99999.0"), b"partial").unwrap();

    let corrupt = b"garbage\xff\n<!-- revision: 4 -->\n";
    fs::write(&paths.index_path, corrupt).unwrap();
    let outcome = service.store().rebuild_index_with(false).unwrap();
    assert!(outcome.changed);
    assert_eq!(outcome.snapshot.entries.len(), 2);
    assert_eq!(outcome.snapshot.revision, 5);
    let backup = outcome.backup.unwrap();
    assert_eq!(backup, paths.root.join("MEMORY.md.bak"));
    assert_eq!(fs::read(&backup).unwrap(), corrupt);

    let unsupported = "<!-- kiana-memory-format: 99 -->\n<!-- revision: 5 -->\n";
    fs::write(&paths.index_path, unsupported).unwrap();
    assert!(matches!(
        service.rebuild_index_with(2, false),
        Err(MemoryError::UnsupportedFormat { version: 99, .. }),
    ));
    assert_eq!(fs::read_to_string(&paths.index_path).unwrap(), unsupported);
    assert_eq!(fs::read(&backup).unwrap(), corrupt);

    let report = service.rebuild_index_with(3, true).unwrap();
    assert!(report.changed);
    assert_eq!(report.snapshot.revision, 6);
    assert_eq!(report.backup.as_ref(), Some(&backup));
    assert_eq!(fs::read_to_string(&backup).unwrap(), unsupported);
    let audit = fs::read(&paths.audit_path).unwrap();
    assert_eq!(
        read_audit(&paths.audit_path).unwrap().last().unwrap().op,
        "rebuild_index"
    );
    let modified = fs::metadata(&paths.index_path).unwrap().modified().unwrap();

    let repeat = service.rebuild_index_with(4, true).unwrap();
    assert!(!repeat.changed);
    assert_eq!(repeat.snapshot, report.snapshot);
    assert_eq!(repeat.backup, None);
    assert_eq!(
        fs::metadata(&paths.index_path).unwrap().modified().unwrap(),
        modified
    );
    assert_eq!(fs::read(&paths.audit_path).unwrap(), audit);
    assert_eq!(fs::read_to_string(backup).unwrap(), unsupported);
}

#[test]
fn kernel_releases_lock_when_holder_is_killed() {
    const FIXTURE: &str = "KIANA_TEST_MEMORY_LOCK_HOLDER_DIR";
    if let Some(dir) = std::env::var_os(FIXTURE) {
        let dir = PathBuf::from(dir);
        let _held = FileLock::acquire(dir.join("lock"), Duration::ZERO).unwrap();
        fs::write(dir.join("ready"), []).unwrap();
        std::thread::sleep(Duration::from_secs(30));
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            test_name!("kernel_releases_lock_when_holder_is_killed"),
        ])
        .env(FIXTURE, dir.path())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while !dir.path().join("ready").exists() {
        assert!(child.try_wait().unwrap().is_none());
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    let path = dir.path().join("lock");
    assert!(matches!(
        FileLock::acquire(&path, Duration::ZERO),
        Err(MemoryError::LockTimeout { .. })
    ));
    child.kill().unwrap();
    child.wait().unwrap();
    let _held = FileLock::acquire(path, Duration::ZERO).unwrap();
}
