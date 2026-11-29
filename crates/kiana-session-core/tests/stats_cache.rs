use std::fs::{self, File, FileTimes};
use std::path::Path;

use kiana_core::file_lock::FileLock;
use kiana_session_core::stats::{StatsError, StatsFilter, scan_sessions_stats};
use kiana_session_core::stats_cache::StatsCache;
use serde_json::{Value, json};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    root: std::path::PathBuf,
    path: std::path::PathBuf,
    cache: StatsCache,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("sessions");
        let path = temp.path().join("stats-cache.json");
        fs::create_dir(&root).unwrap();
        session(&root.join("a.jsonl"), "a", 1);
        let cache = StatsCache::new(&path);
        Self {
            _temp: temp,
            root,
            path,
            cache,
        }
    }

    fn load_json(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.path).unwrap()).unwrap()
    }

    fn scan(&self) -> kiana_session_core::stats::StatsReport {
        self.cache
            .scan(&self.root, &StatsFilter::default())
            .unwrap()
    }

    fn full_scan(&self) -> kiana_session_core::stats::StatsReport {
        scan_sessions_stats(&self.root, &StatsFilter::default()).unwrap()
    }
}

fn session(path: &Path, id: &str, messages: u64) {
    let mut content = kiana_json::js_object::stringify(&json!({
        "type": "session", "id": id, "cwd": "/cache-test", "timestamp": "2026-01-01T00:00:00.000Z"
    }));
    for id in 0..messages {
        content.push('\n');
        content.push_str(&kiana_json::js_object::stringify(&json!({
            "type": "message", "id": id.to_string(),
            "message": {"role": "user", "content": "test", "timestamp": 1767225600000_i64}
        })));
    }
    fs::write(path, content).unwrap();
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, kiana_json::js_object::stringify(value)).unwrap();
}

#[test]
fn v1_partial_migrates_matches_full_scan() {
    let fixture = Fixture::new();
    assert_eq!(fixture.scan(), fixture.full_scan());
    let mut partial = fixture.load_json();
    partial["files"]["a.jsonl"]["stats"]
        .as_object_mut()
        .unwrap()
        .remove("dailyActivity");
    write_json(&fixture.path, &partial);
    assert_eq!(fixture.scan(), fixture.full_scan());
    assert!(fixture.load_json()["files"]["a.jsonl"]["stats"]["dailyActivity"].is_object());
    let original = fs::read(&fixture.path).unwrap();
    assert_eq!(fixture.scan(), fixture.full_scan());
    assert_eq!(fs::read(&fixture.path).unwrap(), original);
}

#[test]
fn v0_or_missing_version_backed_up_and_rebuilt() {
    for old in [
        br#"{"schemaVersion":0,"other":"legacy"}"#.as_slice(),
        br#"{ "other": 1 }"#,
    ] {
        let fixture = Fixture::new();
        fs::write(&fixture.path, old).unwrap();
        assert_eq!(fixture.scan(), fixture.full_scan());
        assert_eq!(
            fs::read(fixture.path.with_extension("json.bak")).unwrap(),
            old
        );
        assert_eq!(fixture.load_json()["schemaVersion"], 1);
    }
}

#[test]
fn future_version_not_destroyed() {
    let fixture = Fixture::new();
    let future = br#"{"schemaVersion":2,"data":"keep me"}"#;
    fs::write(&fixture.path, future).unwrap();
    let mut report = fixture.scan();
    assert_eq!(report.cache_warnings, ["cache_future_version"]);
    report.cache_warnings.clear();
    assert_eq!(report, fixture.full_scan());
    assert_eq!(fs::read(&fixture.path).unwrap(), future);
    assert!(!fixture.path.with_extension("json.bak").exists());
}

#[test]
fn no_cache_mode_touches_nothing() {
    let fixture = Fixture::new();
    let path = fixture.path.with_file_name("uncreated/stats-cache.json");
    let cache = StatsCache::new(&path);
    let filter = StatsFilter {
        no_cache: true,
        ..Default::default()
    };
    assert_eq!(
        cache.scan(&fixture.root, &filter).unwrap(),
        fixture.full_scan()
    );
    assert!(!path.parent().unwrap().exists());

    fs::write(&fixture.path, b"leave untouched").unwrap();
    let modified = fs::metadata(&fixture.path).unwrap().modified().unwrap();
    assert_eq!(
        fixture.cache.scan(&fixture.root, &filter).unwrap(),
        fixture.full_scan()
    );
    assert_eq!(fs::read(&fixture.path).unwrap(), b"leave untouched");
    assert_eq!(
        fs::metadata(&fixture.path).unwrap().modified().unwrap(),
        modified
    );
    assert!(!fixture.path.with_extension("lock").exists());
}

#[test]
fn lock_held_falls_back_to_scan() {
    let fixture = Fixture::new();
    assert_eq!(fixture.scan(), fixture.full_scan());
    let before = fs::read(&fixture.path).unwrap();
    let old_lock = FileLock::try_acquire_exclusive(fixture.path.with_extension("lock"))
        .unwrap()
        .unwrap();
    session(&fixture.root.join("a.jsonl"), "a", 2);
    let start = std::time::Instant::now();
    let mut report = fixture.scan();
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
    assert_eq!(report.cache_warnings, ["cache_locked"]);
    report.cache_warnings.clear();
    assert_eq!(report, fixture.full_scan());
    assert_eq!(fs::read(&fixture.path).unwrap(), before);
    drop(old_lock);
    fs::write(fixture.path.with_extension("exclusive"), b"held").unwrap();
    assert_eq!(fixture.scan().cache_warnings, ["cache_locked"]);
    assert_eq!(fs::read(&fixture.path).unwrap(), before);
}

#[test]
fn cache_reuses_hits_and_invalidates_mtime_size_and_missing_files() {
    let fixture = Fixture::new();
    let a = fixture.root.join("a.jsonl");
    let b = fixture.root.join("b.jsonl");
    session(&b, "b", 1);
    assert_eq!(fixture.scan().messages, 2);
    let mut entries = fixture.load_json();
    entries["files"]["a.jsonl"]["stats"]["messages"] = json!(10);
    write_json(&fixture.path, &entries);

    let mtime = fs::metadata(&b).unwrap().modified().unwrap();
    session(&b, "b", 2);
    File::options()
        .write(true)
        .open(&b)
        .unwrap()
        .set_times(FileTimes::new().set_modified(mtime))
        .unwrap();
    assert_eq!(fixture.scan().messages, 12);

    let mtime = fs::metadata(&a).unwrap().modified().unwrap();
    File::options()
        .write(true)
        .open(&a)
        .unwrap()
        .set_times(FileTimes::new().set_modified(mtime - std::time::Duration::from_secs(1)))
        .unwrap();
    assert_eq!(fixture.scan(), fixture.full_scan());
    fs::remove_file(b).unwrap();
    assert_eq!(fixture.scan(), fixture.full_scan());
    assert!(fixture.load_json()["files"].get("b.jsonl").is_none());
}

#[test]
fn corrupt_cache_is_rebuilt_and_cancellation_leaves_cache_in_place() {
    let fixture = Fixture::new();
    fs::write(&fixture.path, b"{\"schemaVersion\":1,").unwrap();
    assert_eq!(fixture.scan(), fixture.full_scan());
    let mut corrupt = fixture.load_json();
    corrupt["files"]["a.jsonl"]["stats"]["dailyActivity"] = json!({"-9223372036854775808": 1});
    write_json(&fixture.path, &corrupt);
    assert_eq!(fixture.scan(), fixture.full_scan());
    assert!(!fixture.path.with_extension("json.bak").exists());

    let before = fs::read(&fixture.path).unwrap();
    session(&fixture.root.join("a.jsonl"), "a", 2);
    assert!(matches!(
        fixture
            .cache
            .scan_with_cancel(&fixture.root, &StatsFilter::default(), || true),
        Err(StatsError::Cancelled)
    ));
    assert_eq!(fs::read(&fixture.path).unwrap(), before);
}
