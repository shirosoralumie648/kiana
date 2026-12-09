//! 单元测试：用自清理的临时目录 `Tree` 锁定 Node/libuv 的错误码、消息与边界语义；跨进程的帧协议在 tests/ 下。

#[cfg(target_os = "linux")]
use super::writer::open_existing_for_write;
use super::{
    fsync, info, lstat, metadata::dir_entry, mkdir, mkdir_recursive, mkdtemp, open_reader, pread,
    read, realpath, rename, rm, truncate, write,
};
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// A temporary directory that cleans itself up, without a dev-dependency.
struct Tree(std::path::PathBuf);

impl Tree {
    fn new(tag: &str) -> Tree {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "kiana-env-fs-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Tree(path)
    }

    fn str(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }

    fn join(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn code(failure: &Value) -> &str {
    failure["code"].as_str().expect("code")
}

#[test]
fn info_names_the_file_and_a_root_has_no_name() {
    let tree = Tree::new("info");
    fs::write(tree.join("a.txt"), b"hello").unwrap();
    let metadata = fs::symlink_metadata(tree.join("a.txt")).unwrap();
    let value = info(&tree.join("a.txt"), &metadata);
    assert_eq!(value["name"], json!("a.txt"));
    assert_eq!(value["kind"], json!("file"));
    assert_eq!(value["size"], json!(5));
    assert!(value["mtimeSec"].is_i64());
    assert!(value["mtimeNsec"].is_i64());
    assert!(value["dev"].is_u64());
    assert!(value["ino"].is_u64());
    // This daemon's insertion order (serde_json with `preserve_order`). The reference daemon's
    // serde_json sorts keys (`dev`, `ino`, `kind`, `mtimeNsec`, `mtimeSec`, `name`, `size`); key
    // order is not part of the wire contract because clients parse the JSON object.
    assert_eq!(
        value.as_object().unwrap().keys().collect::<Vec<_>>(),
        [
            "name",
            "kind",
            "size",
            "mtimeSec",
            "mtimeNsec",
            "dev",
            "ino"
        ]
    );
    // A path with no final component yields an empty name, not a panic.
    let root = fs::symlink_metadata("/").unwrap();
    assert_eq!(info("/", &root)["name"], json!(""));
    assert_eq!(info("/", &root)["kind"], json!("directory"));
}

#[test]
fn lstat_and_realpath_name_their_syscalls() {
    let tree = Tree::new("lstat");
    fs::write(tree.join("a.txt"), b"").unwrap();
    let missing = tree.join("missing");
    let failure = lstat(&missing).unwrap_err().to_json();
    assert_eq!(code(&failure), "ENOENT");
    assert_eq!(failure["syscall"], json!("lstat"));
    assert_eq!(
        failure["message"],
        json!(format!(
            "ENOENT: no such file or directory, lstat '{missing}'"
        ))
    );
    let failure = realpath(&missing).unwrap_err().to_json();
    assert_eq!(code(&failure), "ENOENT");
    assert_eq!(failure["syscall"], json!("realpath"));
    let resolved = realpath(&tree.join("a.txt")).unwrap();
    assert_eq!(
        resolved["path"],
        json!(
            fs::canonicalize(tree.join("a.txt"))
                .unwrap()
                .to_string_lossy()
        )
    );
}

#[test]
fn mkdir_recursive_accepts_directories_and_refuses_files() {
    let tree = Tree::new("mkdir");
    // The whole chain is created, and an existing directory is fine.
    mkdir_recursive(Path::new(&tree.join("a/b/c"))).unwrap();
    assert!(Path::new(&tree.join("a/b/c")).is_dir());
    mkdir_recursive(Path::new(&tree.join("a/b/c"))).unwrap();
    // An existing file in the way is EEXIST from `create_dir`.
    fs::write(tree.join("file"), b"").unwrap();
    let failure = mkdir(&tree.join("file"), true).unwrap_err().to_json();
    assert_eq!(code(&failure), "EEXIST");
    assert_eq!(failure["syscall"], json!("mkdir"));
    // A file in the way of a parent is synthetic ENOTDIR, as libuv reports.
    let through = tree.join("file/x");
    let failure = mkdir(&through, true).unwrap_err().to_json();
    assert_eq!(code(&failure), "ENOTDIR");
    assert_eq!(
        failure["message"],
        json!(format!("ENOTDIR: not a directory, mkdir '{through}'"))
    );
    // Without `recursive`, one missing parent is enough to fail with ENOENT.
    let failure = mkdir(&tree.join("no/parent"), false).unwrap_err().to_json();
    assert_eq!(code(&failure), "ENOENT");
}

#[test]
fn mkdir_recursive_returns_the_original_error_at_the_root() {
    // The NotFound branch recurses into the parent; without one it returns the error unchanged.
    let error = mkdir_recursive(Path::new("")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

#[test]
fn write_creates_parents_and_reports_the_failing_syscall() {
    let tree = Tree::new("write");
    let nested = tree.join("a/b/c.txt");
    write(&nested, false, true, b"one").unwrap();
    assert_eq!(fs::read(&nested).unwrap(), b"one");
    write(&nested, true, true, b"two").unwrap();
    assert_eq!(fs::read(&nested).unwrap(), b"onetwo");
    write(&nested, false, true, b"x").unwrap();
    assert_eq!(fs::read(&nested).unwrap(), b"x");
    // A missing parent with `parents: false` fails under `open`.
    let failure = write(&tree.join("no/x"), false, false, b"x")
        .err()
        .unwrap()
        .to_json();
    assert_eq!(code(&failure), "ENOENT");
    assert_eq!(failure["syscall"], json!("open"));
    // A parent that is a file fails under `mkdir` with EEXIST naming that parent (the reference daemon does
    // the same: it makes the target's parent, and an existing file there is not a directory to reuse).
    fs::write(tree.join("file"), b"").unwrap();
    let failure = write(&tree.join("file/x"), false, true, b"x")
        .err()
        .unwrap()
        .to_json();
    assert_eq!(code(&failure), "EEXIST");
    assert_eq!(failure["syscall"], json!("mkdir"));
    assert_eq!(failure["path"], json!(tree.join("file")));
    // One level deeper, `create_dir` itself reports ENOTDIR, naming the path it tried to make.
    let failure = write(&tree.join("file/x/y"), false, true, b"x")
        .err()
        .unwrap()
        .to_json();
    assert_eq!(code(&failure), "ENOTDIR");
    assert_eq!(failure["syscall"], json!("mkdir"));
    assert_eq!(failure["path"], json!(tree.join("file/x")));
    // Writing to a directory fails under `open`.
    fs::create_dir(tree.join("dir")).unwrap();
    let failure = write(&tree.join("dir"), false, false, b"x")
        .err()
        .unwrap()
        .to_json();
    assert_eq!(code(&failure), "EISDIR");
    assert_eq!(failure["syscall"], json!("open"));
}

#[test]
fn truncate_and_fsync_never_create_a_file() {
    let tree = Tree::new("truncate");
    let path = tree.join("a.txt");
    write(&path, false, true, b"abcdef").unwrap();
    truncate(&path, 3).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"abc");
    let missing = tree.join("missing");
    let failure = truncate(&missing, 0).unwrap_err().to_json();
    assert_eq!(code(&failure), "ENOENT");
    assert_eq!(failure["syscall"], json!("open"));
    assert!(!Path::new(&missing).exists());
    // A directory is EISDIR with "open" in the message even before the syscall.
    let failure = fsync(&tree.str()).unwrap_err().to_json();
    assert_eq!(code(&failure), "EISDIR");
    assert_eq!(
        failure["message"],
        json!(format!(
            "EISDIR: illegal operation on a directory, open '{}'",
            tree.str()
        ))
    );
    assert_eq!(failure["path"], json!(tree.str()));
    assert!(failure.get("syscall").is_none());
    let failure = fsync(&missing).unwrap_err().to_json();
    assert_eq!(code(&failure), "ENOENT");
    assert_eq!(failure["syscall"], json!("open"));
    fsync(&path).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn truncate_errors_name_ftruncate() {
    // `/dev/full` opens for read+write but refuses `ftruncate` with EINVAL, as the reference daemon reports.
    open_existing_for_write("/dev/full").unwrap();
    let failure = truncate("/dev/full", 0).unwrap_err().to_json();
    assert_eq!(code(&failure), "EINVAL");
    assert_eq!(failure["syscall"], json!("ftruncate"));
    assert_eq!(
        failure["message"],
        json!("EINVAL: invalid argument, ftruncate '/dev/full'")
    );
    assert_eq!(failure["path"], json!("/dev/full"));
}

#[test]
fn rm_follows_node() {
    let tree = Tree::new("rm");
    fs::create_dir_all(tree.join("tree/inner")).unwrap();
    fs::write(tree.join("tree/inner/a"), b"").unwrap();
    let failure = rm(&tree.join("tree"), false, false).unwrap_err().to_json();
    assert_eq!(code(&failure), "ERR_FS_EISDIR");
    assert_eq!(
        failure["message"],
        json!(format!(
            "Path is a directory: rm returned EISDIR (is a directory) {}",
            tree.join("tree")
        ))
    );
    assert_eq!(failure["path"], json!(tree.join("tree")));
    assert!(failure.get("syscall").is_none());
    rm(&tree.join("tree"), true, false).unwrap();
    assert!(!Path::new(&tree.join("tree")).exists());
    // Missing paths fail under lstat unless `force`.
    let missing = tree.join("missing");
    let failure = rm(&missing, false, false).unwrap_err().to_json();
    assert_eq!(code(&failure), "ENOENT");
    assert_eq!(failure["syscall"], json!("lstat"));
    assert_eq!(rm(&missing, false, true).unwrap(), json!({}));
    // A file is removed without `recursive`.
    fs::write(tree.join("f"), b"").unwrap();
    rm(&tree.join("f"), false, false).unwrap();
    assert!(!Path::new(&tree.join("f")).exists());
}

#[test]
fn rename_names_both_paths() {
    let tree = Tree::new("rename");
    write(&tree.join("a"), false, true, b"x").unwrap();
    rename(&tree.join("a"), &tree.join("b")).unwrap();
    assert_eq!(fs::read(tree.join("b")).unwrap(), b"x");
    let from = tree.join("missing");
    let to = tree.join("b");
    let failure = rename(&from, &to).unwrap_err().to_json();
    assert_eq!(code(&failure), "ENOENT");
    assert_eq!(failure["syscall"], json!("rename"));
    assert_eq!(
        failure["message"],
        json!(format!(
            "ENOENT: no such file or directory, rename '{from}' -> '{to}'"
        ))
    );
}

#[test]
fn mkdtemp_appends_the_template_to_the_reported_path() {
    let tree = Tree::new("mkdtemp");
    let created = mkdtemp(&tree.join("pre-")).unwrap();
    let path = created["path"].as_str().unwrap();
    assert!(path.starts_with(&tree.join("pre-")));
    assert_eq!(path.len(), tree.join("pre-").len() + 6);
    assert!(Path::new(path).is_dir());
    let missing = tree.join("missing/pre-");
    let failure = mkdtemp(&missing).unwrap_err().to_json();
    assert_eq!(code(&failure), "ENOENT");
    assert_eq!(failure["syscall"], json!("mkdtemp"));
    assert_eq!(failure["path"], json!(format!("{missing}XXXXXX")));
}

#[test]
fn open_reader_rejects_directories_and_irregular_files() {
    let tree = Tree::new("open-reader");
    fs::write(tree.join("a.txt"), b"hello").unwrap();
    let (_, value) = open_reader(&tree.join("a.txt"), false).unwrap();
    assert_eq!(value["kind"], json!("file"));
    assert_eq!(value["size"], json!(5));
    let failure = open_reader(&tree.str(), false).unwrap_err().to_json();
    assert_eq!(code(&failure), "EISDIR");
    assert_eq!(
        failure["message"],
        json!("EISDIR: illegal operation on a directory, read")
    );
    assert_eq!(failure["path"], json!(tree.str()));
    let failure = open_reader("/dev/null", false).unwrap_err().to_json();
    assert_eq!(code(&failure), "NOT_REGULAR");
    assert_eq!(failure["message"], json!("Not a regular file"));
    assert_eq!(failure["path"], json!("/dev/null"));
    let missing = tree.join("missing");
    let failure = open_reader(&missing, false).unwrap_err().to_json();
    assert_eq!(code(&failure), "ENOENT");
    assert_eq!(failure["syscall"], json!("open"));
}

#[cfg(unix)]
#[test]
fn open_reader_refuses_a_final_symbolic_link_with_no_follow() {
    let tree = Tree::new("nofollow");
    fs::write(tree.join("a.txt"), b"hello").unwrap();
    std::os::unix::fs::symlink(tree.join("a.txt"), tree.join("link")).unwrap();
    let failure = open_reader(&tree.join("link"), true).unwrap_err().to_json();
    assert_eq!(code(&failure), "SYMLINK");
    assert_eq!(
        failure["message"],
        json!("Refusing to follow a symbolic link")
    );
    assert_eq!(failure["path"], json!(tree.join("link")));
    // The default follows it.
    let (_, value) = open_reader(&tree.join("link"), false).unwrap();
    assert_eq!(value["size"], json!(5));
}

#[test]
fn pread_stops_at_the_end_and_read_makes_one_call() {
    let tree = Tree::new("pread");
    write(&tree.join("a.txt"), false, true, b"hello").unwrap();
    let (file, _) = open_reader(&tree.join("a.txt"), false).unwrap();
    assert_eq!(pread(&file, "a.txt", 1, 3).unwrap(), b"ell");
    assert_eq!(pread(&file, "a.txt", 3, 100).unwrap(), b"lo");
    assert_eq!(pread(&file, "a.txt", 5, 4).unwrap(), b"");
    // `read` starts at the current position, which is where `open` left it (0).
    assert_eq!(read(&file, "a.txt", 100).unwrap(), b"hello");
    // Reading a directory reports the syscall.
    let dir = std::fs::File::open(tree.str()).unwrap();
    let failure = pread(&dir, "dir", 0, 4).unwrap_err().to_json();
    assert_eq!(code(&failure), "EISDIR");
    assert_eq!(failure["syscall"], json!("read"));
}

#[test]
fn dir_entry_reports_lstat_failures_and_raw_names() {
    let tree = Tree::new("dir-entry");
    fs::write(tree.join("a.txt"), b"hi").unwrap();
    let entry = dir_entry(&tree.str(), OsStr::new("a.txt"));
    assert_eq!(entry["name"], json!("a.txt"));
    assert_eq!(entry["info"]["size"], json!(2));
    assert!(entry.get("raw").is_none());
    // A name that is not on disk reports the lstat error under the joined path.
    let entry = dir_entry(&tree.str(), OsStr::new("gone"));
    assert_eq!(entry["error"]["code"], json!("ENOENT"));
    assert_eq!(
        entry["error"]["message"],
        json!(format!(
            "ENOENT: no such file or directory, lstat '{}'",
            tree.join("gone")
        ))
    );
}

#[cfg(unix)]
#[test]
fn dir_entry_carries_raw_bytes_of_a_name_that_is_not_utf8() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let tree = Tree::new("raw-name");
    let raw = OsString::from_vec(b"bad\xff".to_vec());
    fs::write(tree.0.join(&raw), b"").unwrap();
    let entry = dir_entry(&tree.str(), &raw);
    assert_eq!(entry["name"], json!("bad\u{fffd}"));
    assert_eq!(entry["raw"], json!([98, 97, 100, 255]));
    // lstat runs under the decoded name, so the entry reports ENOENT as Node does.
    assert_eq!(entry["error"]["code"], json!("ENOENT"));
}
