//! Black-box coverage of file operations through the daemon protocol.

use crate::common;

use common::{Daemon, RESULT, TempDir, assert_error};
use serde_json::json;
use std::fs;

#[test]
fn a_file_written_in_new_parents_can_be_renamed_and_read_by_handle() {
    let dir = TempDir::with_prefix("kiana-env-rs-fs-round-trip-");
    let nested = dir.path().join("nested");
    let original = nested.join("original.bin").to_string_lossy().into_owned();
    let renamed = nested.join("renamed.bin").to_string_lossy().into_owned();
    let content = b"a\x00\xffz";
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();

    daemon.call_payload(1, "write", json!({ "path": original }), content);
    daemon.call(2, "rename", json!({ "path": original, "to": renamed }));
    let missing = daemon.call_error(3, "lstat", json!({ "path": original }));
    assert_error(
        &missing,
        "ENOENT",
        &format!("ENOENT: no such file or directory, lstat '{original}'"),
    );
    assert_eq!(missing["syscall"], json!("lstat"));
    assert_eq!(missing["path"], json!(original));

    let opened = daemon.call(4, "open", json!({ "path": renamed }));
    let handle = opened["handle"].as_u64().expect("file handle");
    let metadata = daemon.call(5, "fstat", json!({ "handle": handle }));
    assert_eq!(metadata, opened["info"]);
    assert_eq!(metadata["name"], json!("renamed.bin"));
    assert_eq!(metadata["size"], json!(content.len()));

    daemon.request(
        6,
        "pread",
        json!({ "handle": handle, "offset": 1, "length": content.len() }),
    );
    let frame = daemon.reply(6);
    assert_eq!(frame.kind, RESULT);
    assert_eq!(frame.payload, &content[1..]);
    daemon.call(7, "close", json!({ "handle": handle }));
}

#[test]
fn a_metadata_batch_preserves_order_and_reports_each_error_locally() {
    let dir = TempDir::with_prefix("kiana-env-rs-fs-batch-");
    dir.write_file("present", b"data");
    let present = dir.join_str("present");
    let missing = dir.join_str("missing");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();

    let entries = daemon.call(
        1,
        "lstatBatch",
        json!({ "paths": [present, missing, present] }),
    );
    let entries = entries["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0], entries[2]);
    assert_eq!(entries[0]["path"], present);
    assert_eq!(entries[0]["info"]["size"], 4);
    assert_eq!(entries[1]["path"], missing);
    assert_eq!(entries[1]["error"]["code"], "ENOENT");

    let oversized = daemon.call_error(2, "lstatBatch", json!({ "paths": vec![""; 257] }));
    assert_eq!(oversized["code"], "E2BIG");
}

#[test]
fn copy_publishes_a_complete_tree_and_replaces_files_only_on_request() {
    let dir = TempDir::with_prefix("kiana-env-rs-fs-copy-");
    dir.write_file("source/.hidden", b"hidden");
    dir.write_file("source/nested/data", b"\0\xffdata");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();

    let tree = json!({ "path": dir.join_str("source"), "to": dir.join_str("copy") });
    assert_eq!(daemon.call_error(1, "copy", tree.clone())["code"], "EISDIR");
    assert!(!dir.path().join("copy").exists());
    let mut recursive = tree;
    recursive["recursive"] = json!(true);
    assert_eq!(daemon.call(2, "copy", recursive.clone()), json!({}));
    assert_eq!(
        fs::read(dir.path().join("copy/.hidden")).unwrap(),
        b"hidden"
    );
    assert_eq!(
        fs::read(dir.path().join("copy/nested/data")).unwrap(),
        b"\0\xffdata"
    );
    assert_eq!(daemon.call_error(3, "copy", recursive)["code"], "EEXIST");

    let source = dir.join_str("source/.hidden");
    let target = dir.join_str("copy/nested/data");
    let file = json!({ "path": source, "to": target });
    assert_eq!(daemon.call_error(4, "copy", file.clone())["code"], "EEXIST");
    let mut overwrite = file;
    overwrite["overwrite"] = json!(true);
    daemon.call(5, "copy", overwrite);
    assert_eq!(fs::read(target).unwrap(), b"hidden");

    let descendant = json!({
        "path": dir.join_str("source"), "to": dir.join_str("source/copy"), "recursive": true,
    });
    assert_eq!(daemon.call_error(6, "copy", descendant)["code"], "EINVAL");
}

#[cfg(unix)]
#[test]
fn copy_reproduces_symlinks_without_following_them() {
    let dir = TempDir::with_prefix("kiana-env-rs-fs-copy-links-");
    fs::create_dir(dir.path().join("source")).unwrap();
    std::os::unix::fs::symlink("../unknown", dir.path().join("source/link")).unwrap();
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();

    daemon.call(
        1,
        "copy",
        json!({ "path": dir.join_str("source"), "to": dir.join_str("copy"), "recursive": true }),
    );
    assert_eq!(
        fs::read_link(dir.path().join("copy/link")).unwrap(),
        std::path::Path::new("../unknown")
    );
}

#[cfg(unix)]
#[test]
fn a_failed_recursive_copy_leaves_no_partial_destination() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let dir = TempDir::with_prefix("kiana-env-rs-fs-copy-failed-");
    let root = dir.scratch_dir().to_path_buf();
    dir.write_file("scratch/source/file", b"copied only to staging");
    let fifo = root.join("source/fifo");
    let fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: fifo is a live NUL-terminated path inside the test directory.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();

    let failure = daemon.call_error(
        1,
        "copy",
        json!({ "path": root.join("source").to_string_lossy(), "to": root.join("copy").to_string_lossy(), "recursive": true }),
    );
    assert_eq!(failure["code"], "ENOTSUP");
    let children: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(children, ["source"]);
}

#[test]
fn list_files_distinguishes_its_three_truncation_budgets() {
    let dir = TempDir::with_prefix("kiana-env-rs-fs-list-budgets-");
    dir.write_file("file", b"");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();

    for (id, (field, reason)) in [
        ("maxEntries", "max_entries"),
        ("maxBytes", "max_bytes"),
        ("timeoutMs", "timeout"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut request = json!({ "path": dir.path_str() });
        request[field] = json!(0);
        let result = daemon.call(id as u32 + 1, "listFiles", request);
        assert_eq!(result["truncated"], true);
        assert_eq!(result["truncatedReason"], reason);
        assert_eq!(result["count"], 0);
    }
}
