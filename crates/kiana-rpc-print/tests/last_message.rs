use std::fs;
use std::path::PathBuf;

use kiana_rpc_print::last_message::{LastMessageError, LastMessageWriter};
use serde_json::{Value, json};
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("kiana-last-message-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn last_message_success_writes_exact_bytes_without_newline_and_preserves_permissions() {
    let dir = TempDir::new();
    let path = dir.0.join("out.txt");
    fs::write(&path, b"a longer previous answer\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    }

    let mut writer = LastMessageWriter::open(&path).unwrap();
    let outcome = writer
        .write_for_success(Some("final answer"), Some(&json!({"ignored": true})))
        .unwrap();
    assert_eq!(outcome.warning, None);
    assert_eq!(fs::read(&path).unwrap(), b"final answer");

    writer.write_for_success(Some("完成"), None).unwrap();
    assert_eq!(fs::read(&path).unwrap(), "完成".as_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
}

#[test]
fn last_message_success_falls_back_to_structured_output_via_kiana_json() {
    let dir = TempDir::new();
    let path = dir.0.join("out.json");
    let mut writer = LastMessageWriter::open(&path).unwrap();
    let structured = json!({"10": "ten", "2": "two", "answer": u64::MAX});

    for text in [Some(""), None] {
        let outcome = writer.write_for_success(text, Some(&structured)).unwrap();
        assert_eq!(outcome.warning, None);
        assert_eq!(
            fs::read(&path).unwrap(),
            br#"{"2":"two","10":"ten","answer":18446744073709552000}"#
        );
    }
}

#[test]
fn last_message_failure_leaves_existing_file_untouched() {
    let dir = TempDir::new();
    let path = dir.0.join("out.txt");
    fs::write(&path, b"old").unwrap();

    // 失败轮只打开文件，不调用成功轮的写入方法。
    let writer = LastMessageWriter::open(&path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"old");
    drop(writer);
    assert_eq!(fs::read(&path).unwrap(), b"old");
}

#[test]
fn last_message_empty_content_truncates_and_warns_verbatim() {
    let dir = TempDir::new();
    let path = dir.0.join("out.txt");
    let expected = format!(
        "Warning: no last agent message; wrote empty content to {}",
        path.display()
    );
    fs::write(&path, b"old").unwrap();
    let mut writer = LastMessageWriter::open(&path).unwrap();

    let outcome = writer
        .write_for_success(Some(""), Some(&Value::Null))
        .unwrap();
    assert_eq!(outcome.warning.as_deref(), Some(expected.as_str()));
    assert!(fs::read(&path).unwrap().is_empty());

    writer.write_for_success(Some("new"), None).unwrap();
    let outcome = writer.write_for_success(None, None).unwrap();
    assert_eq!(outcome.warning.as_deref(), Some(expected.as_str()));
    assert!(fs::read(&path).unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn last_message_path_safety_rejects_symlink_hardlink_dir_fifo_and_replaced_path() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let dir = TempDir::new();
    let target = dir.0.join("target.txt");
    fs::write(&target, b"old").unwrap();
    let link = dir.0.join("symlink");
    symlink(&target, &link).unwrap();
    let hardlink = dir.0.join("hardlink");
    fs::hard_link(&target, &hardlink).unwrap();
    let fifo = dir.0.join("fifo");
    let fifo_path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // 路径以空字节结尾，且调用期间保持有效。
    assert_eq!(unsafe { libc::mkfifo(fifo_path.as_ptr(), 0o600) }, 0);

    for (path, detail) in [
        (&PathBuf::new(), "output path is empty"),
        (&link, "symbolic link"),
        (&hardlink, "multiple hard links"),
        (&dir.0, "must be a regular file"),
        (&fifo, "must be a regular file"),
    ] {
        let error = LastMessageWriter::open(path).unwrap_err();
        assert!(matches!(error, LastMessageError::Open { .. }));
        let line = error.error_line();
        assert!(line.starts_with(&format!(
            "Error: Failed to open --output-last-message file {}: ",
            path.display()
        )));
        assert!(line.contains(detail), "{line}");
    }
    assert_eq!(fs::read(&target).unwrap(), b"old");

    fs::remove_file(&hardlink).unwrap();
    let mut writer = LastMessageWriter::open(&target).unwrap();
    let original = dir.0.join("original.txt");
    fs::rename(&target, &original).unwrap();
    fs::write(&target, b"replacement").unwrap();

    let error = writer.write_for_success(Some("new"), None).unwrap_err();
    assert!(matches!(error, LastMessageError::Write { .. }));
    assert_eq!(
        error.error_line(),
        format!(
            "Error: Failed to write --output-last-message file {}: output path was replaced",
            target.display()
        )
    );
    assert_eq!(fs::read(&target).unwrap(), b"replacement");
    assert_eq!(fs::read(&original).unwrap(), b"old");
}
