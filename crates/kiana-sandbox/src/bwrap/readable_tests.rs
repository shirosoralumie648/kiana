use super::{SandboxPolicy, tests::args_for};

#[test]
fn explicit_readable_file_is_bound_after_private_tmp() {
    let dir = tempfile::tempdir().unwrap();
    let readable = dir.path().join("stdin.log");
    std::fs::write(&readable, "log").unwrap();
    let policy = SandboxPolicy::read_only().with_readable_paths(vec![readable.clone()]);
    let args = args_for(&policy, std::path::Path::new("/workspace"));
    let readable = readable.to_str().unwrap();
    let tmpfs = args
        .windows(2)
        .position(|w| w == ["--tmpfs", "/tmp"])
        .expect("private tmp");
    let bind = args
        .windows(3)
        .position(|w| w == ["--ro-bind", readable, readable])
        .expect("explicit readable bind");
    assert!(bind > tmpfs, "可读文件必须在私有 /tmp 之后绑定");
}

#[test]
fn missing_explicit_readable_file_is_skipped() {
    let missing = tempfile::tempdir().unwrap().path().join("gone.log");
    let policy = SandboxPolicy::read_only().with_readable_paths(vec![missing.clone()]);
    let args = args_for(&policy, std::path::Path::new("/workspace"));
    assert!(!args.iter().any(|arg| arg == missing.to_str().unwrap()));
}
