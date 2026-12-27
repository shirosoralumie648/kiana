use super::*;
use kiana_core::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_core::child_process::{SpawnSyncOptions, spawn_process_sync_bytes};

fn wait_for_scan(index: &Arc<Index>) {
    assert!(
        index.wait_until_finished(Duration::from_secs(10)),
        "后台扫描没有在 10 秒内结束"
    );
}

fn seeded(paths: Vec<String>) -> Arc<Index> {
    let index = Index::new(Path::new("/"));
    index.push(paths);
    index.finished.store(true, Ordering::SeqCst);
    index
}

fn git(dir: &Path, args: &[&str]) -> kiana_core::child_process::SpawnSyncBytesResult {
    let mut all = vec!["-C".to_owned(), dir.to_string_lossy().into_owned()];
    all.extend(args.iter().map(|arg| (*arg).to_owned()));
    let out = spawn_process_sync_bytes("git", &all, &SpawnSyncOptions::default());
    assert!(
        out.status == Some(0),
        "git {} 失败: {:?} {}",
        all.join(" "),
        out.error,
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn init_git(dir: &Path) {
    git(dir, &["init", "-q"]);
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    write_atomic(&path, text.as_bytes(), AtomicWriteMode::ProjectShared).unwrap();
}

#[test]
fn search_finds_deep_file_among_many_paths() {
    let mut paths: Vec<String> = (0..120_000)
        .map(|i| format!("pkg{}/mod{}/file{}.rs", i / 100, i % 100, i % 50))
        .collect();
    paths.push("pkg33/mod22/needle.rs".to_owned());
    let index = seeded(paths);
    let choices = index.search("needle", Kind::Reference);
    assert_eq!(
        choices.first().map(|c| c.label.as_str()),
        Some("pkg33/mod22/needle.rs")
    );
    assert_eq!(
        choices.first().map(|c| c.id.as_str()),
        Some("@pkg33/mod22/needle.rs")
    );
    let scanned = index.scanned_count();
    let again = index.search("needle", Kind::Reference);
    assert_eq!(
        again.first().map(|c| c.label.as_str()),
        Some("pkg33/mod22/needle.rs")
    );
    assert_eq!(index.scanned_count(), scanned);
    assert!(index.is_finished());
}

#[test]
fn search_breaks_ties_by_path() {
    let index = seeded(vec![
        "z/x.rs".to_owned(),
        "a/x.rs".to_owned(),
        "m/x.rs".to_owned(),
    ]);
    let labels: Vec<String> = index
        .search("x.rs", Kind::Reference)
        .into_iter()
        .map(|c| c.label)
        .collect();
    assert_eq!(labels, vec!["a/x.rs", "m/x.rs", "z/x.rs"]);
}

#[test]
fn skipped_only_skips_directory_segments() {
    assert!(skipped("target/debug/a.rs"));
    assert!(skipped("a/node_modules/b.js"));
    assert!(!skipped("target"));
    assert!(!skipped("src/target.rs"));
    assert!(!skipped("src/targets/a.rs"));
}

#[test]
fn git_listing_skips_ignored_and_symlinked_files() {
    let dir = tempfile::tempdir().unwrap();
    init_git(dir.path());
    write(dir.path(), ".gitignore", "ignored.txt\n");
    write(dir.path(), "pkg33/mod22/file11.txt", "needle");
    write(dir.path(), "ignored.txt", "needle");
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        dir.path().join("pkg33/mod22/file11.txt"),
        dir.path().join("link.txt"),
    )
    .unwrap();
    let index = Index::spawn(dir.path());
    wait_for_scan(&index);
    let paths: Vec<String> = index
        .state
        .lock()
        .unwrap()
        .entries
        .iter()
        .map(|entry| entry.path.to_string())
        .collect();
    assert!(
        paths.contains(&"pkg33/mod22/file11.txt".to_owned()),
        "{paths:?}"
    );
    assert!(!paths.iter().any(|p| p.contains("ignored")), "{paths:?}");
    assert!(!paths.iter().any(|p| p == "link.txt"), "{paths:?}");
    assert!(index.search("ignored", Kind::Reference).is_empty());
    assert!(index.search("link", Kind::Reference).is_empty());
}

#[test]
fn git_listing_respects_dot_ignore() {
    let dir = tempfile::tempdir().unwrap();
    init_git(dir.path());
    write(dir.path(), ".ignore", "byignore.txt\n");
    write(dir.path(), "byignore.txt", "needle");
    write(dir.path(), "keep.txt", "needle");
    let index = Index::spawn(dir.path());
    wait_for_scan(&index);
    let labels: Vec<String> = index
        .search("keep", Kind::Reference)
        .into_iter()
        .map(|c| c.label)
        .collect();
    assert_eq!(labels.first().map(String::as_str), Some("keep.txt"));
    assert!(index.search("byignore", Kind::Reference).is_empty());
}

#[test]
fn git_listing_respects_nested_dot_ignore() {
    let dir = tempfile::tempdir().unwrap();
    init_git(dir.path());
    write(dir.path(), "sub/.ignore", "*.log\n!keep.log\n");
    write(dir.path(), "sub/drop.log", "needle");
    write(dir.path(), "sub/keep.log", "needle");
    write(dir.path(), "sub2/keep.log", "needle");
    write(dir.path(), "top.log", "needle");
    let index = Index::spawn(dir.path());
    wait_for_scan(&index);
    assert!(index.search("drop", Kind::Reference).is_empty());
    let kept: Vec<String> = index
        .search("keep", Kind::Reference)
        .into_iter()
        .map(|c| c.label)
        .collect();
    assert!(kept.iter().any(|l| l == "sub/keep.log"), "{kept:?}");
    assert!(kept.iter().any(|l| l == "sub2/keep.log"), "{kept:?}");
    assert_eq!(
        index
            .search("top", Kind::Reference)
            .first()
            .map(|c| c.label.as_str()),
        Some("top.log")
    );
}

#[test]
fn git_listing_respects_deeper_dot_ignore() {
    let dir = tempfile::tempdir().unwrap();
    init_git(dir.path());
    write(dir.path(), "sub/.ignore", "*.log\n");
    write(dir.path(), "sub/deep/.ignore", "*.log\n!keep.log\n");
    write(dir.path(), "sub/deep/drop.log", "needle");
    write(dir.path(), "sub/deep/keep.log", "needle");
    write(dir.path(), "sub/deep/note.txt", "needle");
    write(dir.path(), "sub/outer.log", "needle");
    let index = Index::spawn(dir.path());
    wait_for_scan(&index);
    assert!(index.search("drop", Kind::Reference).is_empty());
    assert!(index.search("outer", Kind::Reference).is_empty());
    assert_eq!(
        index
            .search("keep", Kind::Reference)
            .first()
            .map(|c| c.label.as_str()),
        Some("sub/deep/keep.log")
    );
    assert_eq!(
        index
            .search("note", Kind::Reference)
            .first()
            .map(|c| c.label.as_str()),
        Some("sub/deep/note.txt")
    );
}

#[test]
fn non_git_directory_scans_in_background() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "deep/nested/lonely.rs", "x");
    let index = Index::spawn(dir.path());
    wait_for_scan(&index);
    let choices = index.search("lonely", Kind::Reference);
    assert_eq!(
        choices.first().map(|c| c.label.as_str()),
        Some("deep/nested/lonely.rs")
    );
}

#[test]
fn status_tells_scanning_and_limit() {
    let index = Index::new(Path::new("/"));
    assert_eq!(index.status().as_deref(), Some("还在找…"));
    index.scanned.store(3, Ordering::SeqCst);
    assert_eq!(index.status().as_deref(), Some("还在找… 已找到 3 个路径"));
    index.finished.store(true, Ordering::SeqCst);
    assert_eq!(index.status(), None);
    index.limited.store(true, Ordering::SeqCst);
    assert_eq!(
        index.status().as_deref(),
        Some("只找了 3 个路径，请继续输入缩小范围")
    );
}

#[test]
fn scanning_index_returns_partial_results_until_finished() {
    let index = Index::new(Path::new("/"));
    index.push(vec!["src/early.rs".to_owned()]);
    assert!(!index.is_finished());
    assert_eq!(index.status().as_deref(), Some("还在找… 已找到 1 个路径"));
    assert_eq!(
        index
            .search("early", Kind::Reference)
            .first()
            .map(|c| c.label.as_str()),
        Some("src/early.rs")
    );
    index.push(vec!["src/late.rs".to_owned()]);
    assert_eq!(index.status().as_deref(), Some("还在找… 已找到 2 个路径"));
    index.mark_finished();
    assert!(index.is_finished());
    assert_eq!(index.status(), None);
    assert_eq!(
        index
            .search("late", Kind::Reference)
            .first()
            .map(|c| c.label.as_str()),
        Some("src/late.rs")
    );
}

#[test]
fn scan_stops_at_path_limit() {
    let index = Index::new(Path::new("/"));
    let many: Vec<String> = (0..SCAN_PATHS).map(|i| format!("a{i}")).collect();
    index.push(many);
    assert_eq!(index.scanned_count(), SCAN_PATHS);
    assert!(!index.limited.load(Ordering::SeqCst));
    index.push(vec!["zzz.rs".to_owned()]);
    assert!(index.limited.load(Ordering::SeqCst));
    assert_eq!(index.scanned_count(), SCAN_PATHS);
    assert_eq!(
        index.status().as_deref(),
        Some("只找了 500000 个路径，请继续输入缩小范围")
    );
}

#[test]
fn scan_stops_at_byte_limit() {
    let index = Index::new(Path::new("/"));
    index.push(vec!["a".to_owned()]);
    // 造 64 MiB 的路径清单太贵，直接设字节计数走 push 的上限分支。
    index.state.lock().unwrap().bytes = SCAN_BYTES;
    index.push(vec!["b".to_owned()]);
    assert!(index.limited.load(Ordering::SeqCst));
    assert_eq!(index.scanned_count(), 1);
}

#[test]
fn cancel_stops_scan_and_marks_finished() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "a.txt", "x");
    let index = Index::spawn(dir.path());
    index.cancel();
    assert!(index.wait_until_finished(Duration::from_secs(10)));
}
