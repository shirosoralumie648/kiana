//! 测试锁定的是这些纯函数行为：路径分隔与包含判断、祖先顺序、排除规则、
//! UTF-16 码元排序、错误码映射、targets 解析默认值，以及 FileWatcher 的 scope/reported/spelling 逻辑。
//! 涉及文件系统的用例只使用临时目录，不依赖仓库内容。

use super::{scan::ScanError, *};
use std::fs;

fn target(path: &str) -> Target {
    Target {
        path: path.to_string(),
        recursive: true,
        hidden: false,
        names: HashSet::new(),
    }
}

#[test]
fn separators_and_containment_follow_the_platform() {
    let separator = sys::PATH_SEPARATOR;
    assert_eq!(with_separator("/a"), format!("/a{separator}"));
    assert_eq!(
        with_separator(&format!("/a{separator}")),
        format!("/a{separator}"),
        "an existing separator is not doubled"
    );
    assert!(is_within("/a", "/a"), "a path contains itself");
    assert!(is_within(&format!("/a{separator}b"), "/a"));
    assert!(is_within(&format!("/a{separator}b{separator}c"), "/a/b"));
    assert!(
        !is_within("/a", &format!("/a{separator}b")),
        "a parent is not inside its child"
    );
    assert!(
        !is_within("/ab", "/a"),
        "no prefix match across a separator"
    );
}

#[test]
fn ancestors_are_nearest_first_and_exclude_the_path_itself() {
    let separator = sys::PATH_SEPARATOR;
    let path = format!("/a{separator}b{separator}c");
    assert_eq!(
        ancestors(&path),
        [format!("/a{separator}b"), "/a".to_string(), "/".to_string()]
    );
}

#[test]
fn exclusions_cover_hidden_names_and_the_named_set() {
    let mut target = target("/a");
    assert!(!excluded(&target, ".hidden"));
    assert!(!excluded(&target, "visible"));
    target.hidden = true;
    assert!(excluded(&target, ".hidden"));
    assert!(!excluded(&target, "visible"));
    target.names.insert("skip.txt".into());
    assert!(excluded(&target, "skip.txt"));
    assert!(!excluded(&target, "other.txt"));
}

#[test]
fn sorting_is_by_utf16_code_units() {
    // JavaScript's default sort compares UTF-16 code units, so an astral character (surrogate D83D DE00)
    // sorts before U+FF5E; UTF-8 byte order would put it last.
    let mut paths = vec![
        "😀".to_string(),
        "～".to_string(),
        "a".to_string(),
        "A".to_string(),
    ];
    sort_like_javascript(&mut paths);
    assert!(paths == ["A", "a", "😀", "～"], "got {paths:?}");
    let mut mixed = vec!["b/c".to_string(), "b".to_string(), "a/x".to_string()];
    sort_like_javascript(&mut mixed);
    assert!(mixed == ["a/x", "b", "b/c"]);
}

#[test]
fn escaped_watch_paths_over_budget_report_overflow() {
    let event = super::scan::change_event(vec!["\u{1}".repeat(180_000)], Mode::Native);
    assert_eq!(
        event,
        json!({ "kind": "change", "overflow": true, "mode": "native" })
    );
    let event = super::scan::change_event(vec!["z".into(), "a".into()], Mode::Polling);
    assert_eq!(event, json!({ "kind": "change", "paths": ["a", "z"] }));
}

#[test]
fn modes_are_named_as_the_protocol_says() {
    assert_eq!(Mode::Native.name(), "native");
    assert_eq!(Mode::Polling.name(), "polling");
}

#[test]
fn scan_errors_map_to_the_documented_failures() {
    let budget = ScanError::Budget {
        max: 10_000,
        path: "/p".into(),
    };
    let failure = budget.failure().to_json();
    assert_eq!(failure["code"], json!("max_directories"));
    assert_eq!(
        failure["message"],
        json!("Watched paths exceed 10000 directories")
    );
    assert_eq!(failure["path"], json!("/p"));
    assert_eq!(failure["maxDirectories"], json!(10_000));
    assert_eq!(budget.event()["code"], json!("max_directories"));

    let denied_error = ScanError::Io(
        io::Error::from(io::ErrorKind::PermissionDenied),
        "stat",
        "/p".into(),
    );
    assert_eq!(denied_error.code(), "permission_denied");

    let missing = ScanError::Io(
        io::Error::from(io::ErrorKind::NotFound),
        "scandir",
        "/p".into(),
    );
    assert_eq!(missing.code(), "invalid");
    let failure = missing.failure().to_json();
    assert_eq!(failure["code"], json!("UNKNOWN"));
    assert_eq!(failure["syscall"], json!("scandir"));
    assert_eq!(failure["path"], json!("/p"));
}

#[test]
fn parse_targets_defaults_and_rejects() {
    let failure = parse_targets(&json!({})).err().unwrap().to_json();
    assert_eq!(failure["code"], json!("EINVAL"));
    assert_eq!(failure["message"], json!("watch needs targets"));
    let failure = parse_targets(&json!({ "targets": "x" }))
        .err()
        .unwrap()
        .to_json();
    assert_eq!(failure["message"], json!("watch needs targets"));
    // A target without a path is the same message, as the reference's `invalid` closure is reused.
    let failure = parse_targets(&json!({ "targets": [{}] }))
        .err()
        .unwrap()
        .to_json();
    assert_eq!(failure["message"], json!("watch needs targets"));
    let targets = parse_targets(&json!({
        "targets": [
            { "path": "/a" },
            { "path": "/b", "recursive": true, "exclude": { "hidden": true, "names": ["x", 7] } },
            { "path": "/c", "exclude": { "names": "not an array" } },
        ],
    }))
    .unwrap();
    assert_eq!(targets[0].path, "/a");
    assert!(!targets[0].recursive);
    assert!(!targets[0].hidden);
    assert!(targets[0].names.is_empty());
    assert!(targets[1].recursive);
    assert!(targets[1].hidden);
    // Non-string names are dropped silently.
    assert_eq!(targets[1].names.iter().collect::<Vec<_>>(), ["x"]);
    // A non-array `names` is an empty set, not an error.
    assert!(targets[2].names.is_empty());
}

#[test]
fn entries_zero_the_timestamp_of_a_directory() {
    let dir = std::env::temp_dir();
    let metadata = fs::metadata(&dir).unwrap();
    let entry = entry_of(&dir.to_string_lossy(), &metadata, true, None);
    assert!(matches!(entry.kind, Kind::Directory));
    assert_eq!(entry.size, 0);
    assert_eq!(entry.mtime, (0, 0));
    let path = dir.join(format!("kiana-env-watch-entry-{}", std::process::id()));
    fs::write(&path, b"hello").unwrap();
    let metadata = fs::metadata(&path).unwrap();
    let entry = entry_of(&path.to_string_lossy(), &metadata, true, Some(7));
    assert!(matches!(entry.kind, Kind::File));
    assert_eq!(entry.size, 5);
    assert_ne!(entry.mtime, (0, 0));
    assert_eq!(entry.hash, Some(7));
    // Snapshot entries compare by value, so an unchanged file yields an unchanged entry.
    assert!(entry == entry.clone());
    let _ = fs::remove_file(&path);
}

#[test]
fn a_watcher_with_only_pure_fields_can_be_built() {
    // `run` builds this from JSON; the pure helpers on it are what the loop relies on.
    let output = Output::default();
    let control = Control::default();
    let (sender, _events) = mpsc::channel();
    let watcher = FileWatcher {
        id: 3,
        output: &output,
        control: &control,
        targets: vec![Target {
            path: "/watched/sub".into(),
            recursive: false,
            hidden: true,
            names: ["skip".to_string()].into_iter().collect(),
        }],
        mode: Mode::Native,
        poll_interval: Duration::from_millis(2000),
        max_directories: DEFAULT_MAX_DIRECTORIES,
        snapshot: Snapshot::new(),
        native: None,
        events_sender: sender,
        installed: HashMap::new(),
        events: HashSet::new(),
        settle_at: None,
    };
    // A path inside a target reports itself; an ancestor reports the target below it.
    assert_eq!(watcher.reported("/watched/sub/a.txt"), "/watched/sub/a.txt");
    assert_eq!(watcher.reported("/watched/sub"), "/watched/sub");
    assert_eq!(watcher.reported("/"), "/watched/sub");
    assert_eq!(watcher.reported("/elsewhere"), "/elsewhere");
    // Events inside a target are in scope; excluded names and deeper paths of a non-recursive target are not.
    assert!(watcher.in_scope("/watched/sub/a.txt"));
    assert!(watcher.in_scope("/watched/sub"));
    assert!(
        !watcher.in_scope("/watched/sub/deep/a.txt"),
        "non-recursive target"
    );
    assert!(!watcher.in_scope("/watched/sub/skip"), "excluded name");
    assert!(
        !watcher.in_scope("/watched/sub/.hidden"),
        "hidden excluded for that target"
    );
    assert!(!watcher.in_scope("/elsewhere"));
    // An ancestor of a target is in scope too (its identity changes move the target).
    assert!(watcher.in_scope("/"));
    // The event path is reported in the spelling of the watched path.
    assert_eq!(
        watcher.watched_spelling("/watched/sub/a.txt"),
        "/watched/sub/a.txt"
    );
}
