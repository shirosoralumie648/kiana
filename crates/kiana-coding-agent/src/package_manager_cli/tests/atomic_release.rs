use super::*;

#[test]
fn activate_managed_release_keeps_previous_version_when_fsync_fails() {
    let dir = tempfile::tempdir().expect("tempdir");
    let current = dir.path().join("current-version");
    std::fs::write(&current, "1.0.0\n").expect("seed current-version");
    let managed_root = dir.path().to_string_lossy().into_owned();
    let error = activate_managed_release_with_sync(&managed_root, "2.0.0", |_| {
        Err(std::io::Error::other("injected fsync failure"))
    })
    .expect_err("fsync failure must fail activation");
    assert!(error.contains("injected fsync failure"), "{error}");
    assert_eq!(
        std::fs::read_to_string(&current).expect("current-version"),
        "1.0.0\n"
    );
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .expect("read_dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".tmp."))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
}
