//! I-01：会话整文件重写的原子性与临时文件生命周期。
//!
//! 证据对应 `docs/wiki/reference/implementation/EVIDENCE-MATRIX.md` DUR-01。
//! 失败注入：把会话目录设为只读（非 root），使 `rewrite_file` 在创建临时文件时失败；
//! 旧文件必须逐字节不变。

#![cfg(unix)]

use crate::common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use common::temp_dir;
use kiana_session_core::session_manager::SessionManager;

fn temp_path(prefix: &str) -> (tempfile::TempDir, String) {
    let temp = temp_dir(prefix);
    let dir = temp.path().to_string_lossy().into_owned();
    std::fs::create_dir_all(&dir).unwrap();
    (temp, dir)
}

fn v1_session_content() -> &'static str {
    "{\"type\":\"session\",\"id\":\"abc\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"cwd\":\"/tmp\"}\n\
     {\"type\":\"message\",\"role\":\"user\",\"content\":\"hi\",\"timestamp\":1}\n"
}

fn temp_files(dir: &str) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp."))
        .collect()
}

#[test]
fn failed_rewrite_leaves_the_old_file_byte_identical() {
    let (_temp, dir) = temp_path("kiana-atomic-fail-");
    let file = format!("{dir}/session.jsonl");
    let original = v1_session_content();
    std::fs::write(&file, original).unwrap();

    // 预先创建 lease 锁文件：目录变只读后仍可打开已存在的锁文件。
    let lock = format!("{dir}/.session.jsonl.lock");
    std::fs::write(&lock, b"").unwrap();

    let permissions = std::fs::metadata(&dir).unwrap().permissions();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    // root 不受目录权限限制；此时无法可靠注入失败，跳过（记录在测试输出）。
    if std::fs::write(Path::new(&dir).join("probe"), b"").is_ok() {
        let _ = std::fs::remove_file(Path::new(&dir).join("probe"));
        std::fs::set_permissions(&dir, permissions).unwrap();
        eprintln!("skipping: running with privileges that ignore directory permissions");
        return;
    }

    let result = SessionManager::open(&file, Some(&dir), None);

    std::fs::set_permissions(&dir, permissions).unwrap();
    assert!(
        result.is_err(),
        "read-only directory must fail the migration rewrite"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        original,
        "failed rewrite must not truncate or partially replace the old file"
    );
    assert!(
        temp_files(&dir).is_empty(),
        "failed rewrite must clean its temp file"
    );
}

#[test]
fn successful_rewrite_is_line_complete_and_leaves_no_temp() {
    let (_temp, dir) = temp_path("kiana-atomic-ok-");
    let file = format!("{dir}/empty.jsonl");
    std::fs::write(&file, "").unwrap();

    let manager = SessionManager::open(&file, Some(&dir), None).unwrap();
    assert!(manager.is_persisted());

    let bytes = std::fs::read(&file).unwrap();
    assert!(
        bytes.ends_with(b"\n"),
        "rewritten session must end with a newline"
    );
    assert_eq!(bytes.iter().filter(|byte| **byte == b'\n').count(), 1);
    let first: serde_json::Value =
        serde_json::from_slice(bytes.split(|byte| *byte == b'\n').next().unwrap()).unwrap();
    assert_eq!(first["type"], "session");
    assert!(
        temp_files(&dir).is_empty(),
        "no temp files may survive a successful rewrite"
    );
    drop(manager);
}

#[test]
fn stale_temp_files_are_reclaimed_on_rewrite() {
    let (_temp, dir) = temp_path("kiana-atomic-stale-");
    let file = format!("{dir}/empty.jsonl");
    std::fs::write(&file, "").unwrap();
    let stale = format!("{dir}/.empty.jsonl.tmp.999.1");
    std::fs::write(&stale, b"partial").unwrap();

    let _manager = SessionManager::open(&file, Some(&dir), None).unwrap();

    assert!(
        !Path::new(&stale).exists(),
        "stale temp from a crashed writer must be reclaimed"
    );
    assert!(temp_files(&dir).is_empty());
}
