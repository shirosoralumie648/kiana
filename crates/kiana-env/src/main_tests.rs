use crate::dispatch::{
    FEATURES, MAX_HANDLES, PROTOCOL, SCAN_CHUNK, field, flag, number, scan_lines,
};
use crate::exec::Control;
use crate::output::Output;
use crate::session_loop::{
    CONTROL_PAYLOAD, MAX_ACTIVE_REQUESTS, PING_INTERVAL, SILENCE_LIMIT_MS, WORKERS, guarded_reply,
    now_ms,
};
use crate::{DirHandle, Handle, Server, VERSION};
use serde_json::json;
use std::fs::File;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[test]
fn request_helpers_report_the_field_names() {
    let json = json!({ "path": "/p", "handle": 3, "flag": true });
    assert_eq!(field(&json, "path").unwrap(), "/p");
    let failure = field(&json, "to").unwrap_err().to_json();
    assert_eq!(failure["code"], json!("EINVAL"));
    assert_eq!(failure["message"], json!("missing field to"));
    assert_eq!(number(&json, "handle").unwrap(), 3);
    let failure = number(&json, "handle2").unwrap_err().to_json();
    assert_eq!(
        failure["message"],
        json!("missing or invalid field handle2")
    );
    // Negative, fractional and string numbers are not u64.
    for value in [json!(-1), json!(1.5), json!("3")] {
        let failure = number(&json!({ "n": value }), "n").unwrap_err().to_json();
        assert_eq!(failure["message"], json!("missing or invalid field n"));
    }
    assert!(flag(&json, "flag"));
    assert!(!flag(&json, "missing"), "a missing flag is false");
    assert!(!flag(&json!({ "flag": "yes" }), "flag"));
}

#[test]
fn poisoned_request_registry_recovers_and_bounds_in_flight_requests() {
    let server = server(".");
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = server.controls.lock().expect("fresh registry");
        panic!("interrupt handler");
    }));
    let first = server.register_request(0).unwrap();
    let slots: Vec<_> = (1..MAX_ACTIVE_REQUESTS as u32)
        .map(|id| server.register_request(id).unwrap())
        .collect();
    let duplicate = server.register_request(0).err().unwrap().to_json();
    assert_eq!(duplicate["code"], "EBUSY");
    assert!(
        duplicate["message"]
            .as_str()
            .unwrap()
            .contains("request id 0")
    );
    let limit = server
        .register_request(MAX_ACTIVE_REQUESTS as u32)
        .err()
        .unwrap()
        .to_json();
    assert_eq!(limit["code"], "EBUSY");
    assert!(
        limit["message"]
            .as_str()
            .unwrap()
            .contains("active limit: 64")
    );
    assert!(Arc::ptr_eq(
        &first.control,
        &server
            .controls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[&0]
    ));
    drop(slots);
    assert!(server.register_request(MAX_ACTIVE_REQUESTS as u32).is_ok());
}

#[test]
fn panic_returns_an_error_and_unwinding_releases_the_request_slot() {
    let server = server(".");
    let slot = server.register_request(9).unwrap();
    let reply = guarded_reply(9, move || {
        let _slot = slot;
        panic!("test handler failure");
    });
    assert_eq!((reply.kind, reply.id), (crate::frame::ERROR, 9));
    assert_eq!(reply.json["code"], "unknown");
    assert!(server.register_request(9).is_ok());
}

#[test]
fn heartbeat_clock_is_monotonic() {
    let before = now_ms();
    std::thread::sleep(Duration::from_millis(2));
    assert!(now_ms() > before);
}

#[test]
fn shutdown_reports_the_registry_only_once() {
    let groups = crate::exec::Groups::default();
    let mut count = None;
    groups.shutdown(Duration::ZERO, |active| count = Some(active));
    groups.shutdown(Duration::ZERO, |_| panic!("cleanup has already started"));
    assert_eq!(count, Some(0));
}

#[test]
fn serving_constants_match_the_documented_values() {
    assert_eq!(PROTOCOL, 1);
    assert_eq!(FEATURES.first(), Some(&"listFiles"));
    assert_eq!(PING_INTERVAL, Duration::from_secs(5));
    assert_eq!(SILENCE_LIMIT_MS, 30_000);
    assert_eq!(SCAN_CHUNK, 64 * 1024);
    assert_eq!(WORKERS, 16);
    assert_eq!(MAX_HANDLES, 4096);
    assert_eq!(CONTROL_PAYLOAD, 64 * 1024);
}

/// A `Server` with no writer thread: handle bookkeeping needs only the maps.
fn server(tmpdir: &str) -> Arc<Server> {
    let mut server = Server::new(Output::default(), None, SILENCE_LIMIT_MS, None);
    Arc::get_mut(&mut server).unwrap().tmpdir = tmpdir.to_string();
    server
}

#[test]
fn handles_start_at_one_and_file_handles_report_a_kind_mismatch() {
    let dir = std::env::temp_dir().join(format!("kiana-env-handles-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a");
    std::fs::write(&path, b"x").unwrap();
    let server = server(&dir.to_string_lossy());
    let first = server
        .insert_file(File::open(&path).unwrap(), &path.to_string_lossy())
        .unwrap();
    assert_eq!(first, 1, "handle ids start at one");
    let second = server
        .insert_file(File::open(&path).unwrap(), &path.to_string_lossy())
        .unwrap();
    assert_eq!(second, 2);
    // `file` finds a file handle, and rejects a directory handle with "not a file handle".
    let file = server.file(&json!({ "handle": first })).unwrap();
    assert_eq!(file.path, path.to_string_lossy());
    let dir_handle = server
        .insert(Handle::Dir(Arc::new(Mutex::new(DirHandle {
            entries: std::fs::read_dir(&dir).unwrap(),
            path: dir.to_string_lossy().into_owned(),
            pending: None,
        }))))
        .unwrap();
    let failure = server
        .file(&json!({ "handle": dir_handle }))
        .err()
        .unwrap()
        .to_json();
    assert_eq!(failure["code"], json!("EBADF"));
    assert_eq!(failure["message"], json!("not a file handle"));
    let failure = server
        .file(&json!({ "handle": 99 }))
        .err()
        .unwrap()
        .to_json();
    assert_eq!(failure["code"], json!("EBADF"));
    assert_eq!(failure["message"], json!("unknown handle"));
    let failure = server.file(&json!({})).err().unwrap().to_json();
    assert_eq!(failure["message"], json!("missing or invalid field handle"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_handle_limit_is_4096_with_libuv_wording() {
    let server = server("/tmp");
    let path = "/dev/null";
    for index in 1..=MAX_HANDLES as u64 {
        let id = server.insert_file(File::open(path).unwrap(), path).unwrap();
        assert_eq!(id, index);
    }
    let failure = server
        .insert_file(File::open(path).unwrap(), path)
        .err()
        .unwrap()
        .to_json();
    assert_eq!(failure["code"], json!("EMFILE"));
    assert_eq!(failure["message"], json!("EMFILE: too many open files"));
}

#[test]
fn events_carry_the_request_id_and_scan_lines_rejects_empty_ranges() {
    // `scan_lines` validates the range before reading, so a scratch file is enough.
    let dir = std::env::temp_dir().join(format!("kiana-env-scan-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a");
    std::fs::write(&path, b"one\ntwo\n").unwrap();
    let file = File::open(&path).unwrap();
    let control = Control::default();
    let failure = scan_lines(
        &file,
        "a",
        &json!({ "startLine": 2, "endLine": 2 }),
        &control,
    )
    .unwrap_err()
    .to_json();
    assert_eq!(failure["code"], json!("EINVAL"));
    assert_eq!(failure["message"], json!("Invalid line range"));
    let failure = scan_lines(&file, "a", &json!({}), &control)
        .unwrap_err()
        .to_json();
    assert_eq!(
        failure["message"],
        json!("missing or invalid field startLine")
    );
    // Non-u64 `endLine` counts as absent, so no range check happens.
    let value = scan_lines(
        &file,
        "a",
        &json!({ "startLine": 0, "endLine": "x" }),
        &control,
    )
    .unwrap();
    assert_eq!(value["newlines"], json!(2));
    assert_eq!(value["end"], json!(8));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_cancelled_control_stops_the_scan() {
    let dir = std::env::temp_dir().join(format!("kiana-env-scan-cancel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a");
    std::fs::write(&path, b"one\ntwo\n").unwrap();
    let file = File::open(&path).unwrap();
    let control = Control::default();
    control.cancel(false);
    let failure = scan_lines(&file, "a", &json!({ "startLine": 0 }), &control)
        .unwrap_err()
        .to_json();
    assert_eq!(failure["code"], json!("aborted"));
    assert_eq!(failure["message"], json!("aborted"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_version_comes_from_the_build_script() {
    // build.rs sets KIANA_ENV_VERSION from the environment or falls back to the npm package version
    // (see crates/kiana-env/build.rs), as the reference build.rs reads packages/env/package.json.
    assert_eq!(VERSION, env!("KIANA_ENV_VERSION"));
    assert!(!VERSION.is_empty());
}
