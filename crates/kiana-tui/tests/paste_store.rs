use std::fs::{self, File, FileTimes};
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::time::{Duration, SystemTime};

use kiana_tui::components::editor::PasteStore;

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).unwrap();
        let path =
            std::env::temp_dir().join(format!("kiana-pastes-{:016x}", u64::from_ne_bytes(random)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn age(path: &Path, duration: Duration) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - duration))
        .unwrap();
}

#[test]
fn persist_across_instances() {
    let dir = TestDir::new();
    let content = "../a 🌱\r\nsecond line\t\n";
    let first = PasteStore::new(dir.path());
    let key = first.store(content);
    assert_eq!(first.store(content), key);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    let file = dir.path().join(format!("{key}.txt"));
    assert_eq!(fs::read(file).unwrap(), content.as_bytes());
    assert_eq!(
        PasteStore::new(dir.path()).read(&key).as_deref(),
        Some(content)
    );
    assert_eq!(key.len(), 16);
    assert!(
        key.bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
}

#[test]
fn matches_sha256_vectors() {
    let dir = TestDir::new();
    let store = PasteStore::new(dir.path());
    assert_eq!(store.store(""), "e3b0c44298fc1c14");
    assert_eq!(store.store("abc"), "ba7816bf8f01cfea");
    assert_eq!(
        store.store("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8"
    );
    assert_eq!(store.store(&"a".repeat(1_000)), "41edece42d63e8d9");
}

#[cfg(unix)]
#[test]
fn file_mode_0600() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    const CHILD: &str = "KIANA_TEST_PASTE_MODE_0600";
    if std::env::var_os(CHILD).is_none() {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name!("file_mode_0600"), "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        return;
    }
    let dir = TestDir::new();
    let store = PasteStore::new(dir.path());
    // SAFETY: This test is isolated in a process dedicated to the restrictive umask case.
    unsafe { libc::umask(0o777) };
    let key = store.store("private");
    let file = dir.path().join(format!("{key}.txt"));
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(store.store("private"), key);
    assert_eq!(
        fs::metadata(file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn missing_file_degrades() {
    let dir = TestDir::new();
    let store = PasteStore::new(dir.path());
    let key = store.store("original");
    let file = dir.path().join(format!("{key}.txt"));
    fs::write(&file, "orig").unwrap();
    assert_eq!(store.read(&key), None);
    assert_eq!(store.warning_count(), 1);
    fs::remove_file(file).unwrap();
    assert_eq!(store.read(&key), None);
    assert_eq!(store.warning_count(), 2);
}

#[test]
fn stray_tmp_never_read_and_startup_only_cleans_stale_temp_files() {
    let dir = TestDir::new();
    let key = "ba7816bf8f01cfea";
    let old = dir.path().join(format!("{key}.txt.tmp.4.0"));
    let recent = dir.path().join(format!("{key}.txt.tmp.4.1"));
    let unrelated = dir.path().join("random.txt.tmp.4.0");
    for file in [&old, &recent, &unrelated] {
        fs::write(file, "abc").unwrap();
    }
    for file in [&old, &unrelated] {
        age(file, Duration::from_secs(90_000));
    }
    let store = PasteStore::new(dir.path());
    assert!(!old.exists());
    assert!(recent.exists());
    assert!(unrelated.exists());
    assert_eq!(store.read(key), None);
    assert_eq!(store.warning_count(), 1);
}

#[cfg(unix)]
#[test]
fn write_is_atomic_rename() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let dir = TestDir::new();
    let store = PasteStore::new(dir.path());
    let key = "ba7816bf8f01cfea";
    let path = dir.path().join(format!("{key}.txt"));
    fs::write(&path, "ab").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let old = File::open(&path).unwrap();
    let inode = old.metadata().unwrap().ino();

    assert_eq!(store.store("abc"), key);
    assert_ne!(fs::metadata(&path).unwrap().ino(), inode);
    assert_eq!(std::io::read_to_string(old).unwrap(), "ab");
    assert_eq!(fs::read_to_string(path).unwrap(), "abc");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn concurrent_identical_writes_deduplicate() {
    let dir = TestDir::new();
    let start = Barrier::new(8);
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    let store = PasteStore::new(dir.path());
                    start.wait();
                    assert_eq!(store.store("identical\n"), store.store("identical\n"));
                    assert_eq!(store.warning_count(), 0);
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
    });
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn cleanup_respects_cutoff() {
    let dir = TestDir::new();
    let store = PasteStore::new(dir.path());
    let old = dir.path().join(format!("{}.txt", store.store("expired")));
    let current = store.store("recent");
    let unrelated = dir.path().join("random.txt");
    fs::write(&unrelated, "old").unwrap();
    let matching_directory = dir.path().join("0123456789abcdef.txt");
    fs::create_dir(&matching_directory).unwrap();
    let seven_days = Duration::from_secs(7 * 86_400);
    for file in [&old, &unrelated] {
        age(file, seven_days * 2);
    }
    #[cfg(unix)]
    let link = {
        let link = dir.path().join("ffffffffffffffff.txt");
        std::os::unix::fs::symlink(&unrelated, &link).unwrap();
        link
    };
    assert_eq!(
        store
            .cleanup_old_pastes(SystemTime::now() - seven_days)
            .unwrap(),
        1
    );
    assert!(!old.exists());
    assert!(unrelated.exists());
    assert!(matching_directory.is_dir());
    #[cfg(unix)]
    assert!(link.is_symlink());
    assert_eq!(store.read(&current).as_deref(), Some("recent"));
}

#[test]
fn unwritable_directory_falls_back_once() {
    let dir = TestDir::new();
    let root = dir.path().join("file");
    fs::write(&root, "not a directory").unwrap();
    let store = PasteStore::new(&root);
    let first = store.store("first");
    let second = store.store("second");
    assert_eq!(store.read(&first).as_deref(), Some("first"));
    assert_eq!(store.read(&second).as_deref(), Some("second"));
    assert_eq!(store.warning_count(), 1);
}

#[cfg(unix)]
#[test]
fn cleanup_skips_a_symlinked_root() {
    let dir = TestDir::new();
    let target = dir.path().join("target");
    let store = PasteStore::new(&target);
    let key = store.store("preserve");
    let link = dir.path().join("linked-store");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let linked_store = PasteStore::new(&link);
    assert_eq!(
        linked_store
            .cleanup_old_pastes(SystemTime::now() + Duration::from_secs(60))
            .unwrap(),
        0
    );
    assert_eq!(linked_store.read(&key), None);
    let mem_key = linked_store.store("memory-only");
    assert_eq!(linked_store.read(&mem_key).as_deref(), Some("memory-only"));
    assert!(!target.join(format!("{mem_key}.txt")).exists());
    assert!(linked_store.warning_count() >= 2);
    assert_eq!(store.read(&key).as_deref(), Some("preserve"));
}
