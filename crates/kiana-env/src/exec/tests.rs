use super::run::output_frame;
use super::spill::{MAX_SPILL_BYTES, Spill, SpillLimits, random_uuid};
use super::{Control, ExecRequest, Groups, Message};
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn reports_an_unsupported_process_operation_with_context() {
    let (sender, _receiver) = mpsc::sync_channel(1);
    let failure = Groups::default()
        .start::<()>((1, "exec"), &sender, "cmd.exe", "C:/work", || {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "Windows ConPTY is unavailable",
            ))
        })
        .err()
        .expect("unsupported launch should fail");
    assert_eq!(failure.code, "ENOTSUP");
    for text in [
        "cmd.exe",
        "C:/work",
        "Windows ConPTY is unavailable",
        "remote host supports",
    ] {
        assert!(failure.message.contains(text), "{}", failure.message);
    }
}

#[test]
fn requests_take_the_documented_defaults() {
    let request = ExecRequest::from_json(&json!({ "cwd": "/w" })).unwrap();
    assert_eq!(request.command, None);
    assert_eq!(request.argv, None);
    assert_eq!(request.cwd, "/w");
    assert!(request.env.is_empty());
    assert!(request.inherit_env, "inheritEnv defaults to true");
    assert_eq!(request.shell_path, None);
    assert_eq!(request.timeout, None);
    assert_eq!(request.spill, None);
    assert!(request.window.is_none());

    let failure = ExecRequest::from_json(&json!({})).err().unwrap().to_json();
    assert_eq!(failure["code"], json!("EINVAL"));
    assert_eq!(failure["message"], json!("exec needs cwd"));

    let request = ExecRequest::from_json(&json!({
        "command": "echo hi",
        "argv": ["sh", "-c", "true"],
        "cwd": "/w",
        "env": { "B": "2", "A": "1" },
        "inheritEnv": false,
        "shellPath": "/bin/zsh",
        "timeoutMs": 1500,
        "spill": { "afterBytes": 10, "afterLines": 2 },
        "window": { "maxBytes": 4, "maxLines": 1, "minIntervalMs": 20, "bytesPerSecond": 1000 },
    }))
    .unwrap();
    assert_eq!(request.command.as_deref(), Some("echo hi"));
    assert_eq!(request.argv.unwrap(), ["sh", "-c", "true"]);
    assert!(!request.inherit_env);
    assert_eq!(request.shell_path.as_deref(), Some("/bin/zsh"));
    assert_eq!(request.timeout, Some(Duration::from_millis(1500)));
    assert_eq!(
        request.spill,
        Some(SpillLimits {
            after_bytes: 10,
            after_lines: 2,
            max_bytes: MAX_SPILL_BYTES,
            dir: None
        }),
    );
    assert!(request.window.is_some());
    // The env map keeps the request's key order (this workspace enables serde_json's
    // `preserve_order`; the reference daemon's serde_json sorts these keys instead, which only
    // changes the order the child's environment is passed in, not its contents).
    let keys: Vec<&String> = request.env.keys().collect();
    assert_eq!(keys, ["B", "A"]);
}

#[test]
fn malformed_argv_reports_its_expected_shape() {
    for argv in [json!(["sh", 7]), json!("sh")] {
        let failure = ExecRequest::from_json(&json!({ "cwd": "/w", "argv": argv }))
            .err()
            .unwrap()
            .to_json();
        assert_eq!(failure["code"], "EINVAL");
        assert!(
            failure["message"]
                .as_str()
                .unwrap()
                .contains("argv must be a non-empty array of strings")
        );
    }
    let request =
        ExecRequest::from_json(&json!({ "cwd": "/w", "argv": "sh", "command": "true" })).unwrap();
    assert_eq!(request.command.as_deref(), Some("true"));
    let request = ExecRequest::from_json(&json!({ "cwd": "/w", "argv": [] })).unwrap();
    assert_eq!(request.argv, Some(Vec::new()));
}

#[test]
fn a_spill_needs_both_thresholds() {
    for (spill, message_part) in [
        (json!(null), "spill must be an object"),
        (json!([]), "spill must be an object"),
        (json!({ "afterLines": 1 }), "spill.afterBytes"),
        (json!({ "afterBytes": 1 }), "spill.afterLines"),
        (
            json!({ "afterBytes": 1, "afterLines": "2" }),
            "spill.afterLines",
        ),
        (
            json!({ "afterBytes": 1.5, "afterLines": 0 }),
            "spill.afterBytes",
        ),
        (
            json!({ "afterBytes": 1, "afterLines": -1 }),
            "spill.afterLines",
        ),
        (
            json!({ "afterBytes": u64::MAX, "afterLines": u64::MAX }),
            "256 MiB spill limit",
        ),
    ] {
        let failure = ExecRequest::from_json(&json!({ "cwd": "/w", "spill": spill }))
            .err()
            .unwrap()
            .to_json();
        assert_eq!(failure["code"], "EINVAL");
        assert!(failure["message"].as_str().unwrap().contains(message_part));
    }
    let request = ExecRequest::from_json(&json!({
        "cwd": "/w", "spill": { "afterBytes": u64::MAX, "afterLines": 0 }
    }))
    .unwrap();
    assert_eq!(
        request.spill,
        Some(SpillLimits {
            after_bytes: u64::MAX,
            after_lines: 0,
            max_bytes: MAX_SPILL_BYTES,
            dir: None
        }),
    );
}

#[test]
fn a_fractional_timeout_is_seconds_in_floating_point() {
    let request = ExecRequest::from_json(&json!({ "cwd": "/w", "timeoutMs": 300.5 })).unwrap();
    let timeout = request.timeout.unwrap();
    assert_eq!(timeout.as_secs_f64(), 0.3005);
}

#[test]
fn invalid_timeouts_are_einval_instead_of_panicking() {
    for timeout in [json!(-1), json!(1e300), json!(1e22), json!(9.3e21)] {
        let failure = match ExecRequest::from_json(&json!({ "cwd": "/w", "timeoutMs": timeout })) {
            Err(failure) => failure,
            Ok(_) => panic!("invalid timeout must fail"),
        };
        assert_eq!(failure.code, "EINVAL");
    }
}

#[test]
fn cancel_sets_the_flag_and_forwards_the_message() {
    let (sender, receiver) = mpsc::sync_channel(1);
    let control = Control::default();
    control.attach(sender);
    control.cancel(false);
    assert!(control.aborted.load(Ordering::SeqCst));
    assert!(!control.killed.load(Ordering::SeqCst));
    assert!(matches!(receiver.try_recv(), Ok(Message::Cancel)));

    let (sender, receiver) = mpsc::sync_channel(1);
    let control = Control::default();
    control.attach(sender);
    control.cancel(true);
    assert!(control.killed.load(Ordering::SeqCst));
    assert!(!control.aborted.load(Ordering::SeqCst));
    assert!(matches!(receiver.try_recv(), Ok(Message::Kill)));

    // Without an attached sender, cancelling only flips the flags.
    let control = Control::default();
    control.cancel(false);
    assert!(control.aborted.load(Ordering::SeqCst));
}

#[test]
fn only_a_repeated_protocol_abort_requests_a_forced_kill() {
    let control = Control::default();
    control.cancel_request(false, Some(Duration::from_secs(2)));
    control.cancel(false);
    assert!(!control.killed.load(Ordering::SeqCst));
    control.cancel_request(false, None);
    assert!(control.killed.load(Ordering::SeqCst));
}

#[test]
fn uuids_are_version_four_and_lowercase_hex() {
    let uuid = random_uuid();
    assert_eq!(uuid.len(), 36);
    let parts: Vec<&str> = uuid.split('-').collect();
    assert_eq!(
        parts.iter().map(|part| part.len()).collect::<Vec<_>>(),
        [8, 4, 4, 4, 12]
    );
    assert!(uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
    assert!(uuid.chars().all(|c| !c.is_ascii_uppercase()));
    assert_eq!(&uuid[14..15], "4", "version nibble");
    assert!(
        matches!(&uuid[19..20], "8" | "9" | "a" | "b"),
        "variant nibble"
    );
    assert_ne!(uuid, random_uuid());
}

fn new_spill(after_bytes: u64, after_lines: u64) -> Spill {
    Spill::new(SpillLimits {
        after_bytes,
        after_lines,
        max_bytes: MAX_SPILL_BYTES,
        dir: None,
    })
}

#[test]
fn a_spill_below_both_thresholds_keeps_a_prefix_only() {
    let dir = std::env::temp_dir().join(format!("kiana-env-spill-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tmpdir = dir.to_string_lossy().into_owned();
    let mut kept = new_spill(100, 100);
    kept.push(b"abc", &tmpdir);
    kept.push(b"def\n", &tmpdir);
    assert_eq!(kept.prefix, [b"abc".to_vec(), b"def\n".to_vec()]);
    assert!(kept.file.is_none());
    assert_eq!(kept.seen_bytes, 7);
    assert_eq!(kept.seen_newlines, 1);
    assert!(kept.truncated.is_none());
    assert_eq!(kept.path, None);
    // An empty chunk is ignored, so it cannot start the spill.
    let mut empty = new_spill(0, 0);
    empty.push(b"", &tmpdir);
    assert!(empty.file.is_none());
    assert_eq!(empty.seen_bytes, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_spill_starts_once_a_threshold_is_crossed_and_writes_everything_after() {
    let dir = std::env::temp_dir().join(format!("kiana-env-spill2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tmpdir = dir.to_string_lossy().into_owned();
    let mut over = new_spill(5, 100);
    over.push(b"abc", &tmpdir);
    assert!(over.file.is_none(), "below afterBytes");
    // The third byte of "def" crosses afterBytes: the prefix is flushed and the whole stream is kept.
    over.push(b"def", &tmpdir);
    let path = over.path.clone().expect("spill file");
    assert!(path.contains("/tmp-"), "in a fresh tmp- directory: {path}");
    assert!(path.contains("kiana-output-"));
    assert!(path.ends_with(".log"));
    assert_eq!(std::fs::read(&path).unwrap(), b"abcdef");
    over.push(b"ghi", &tmpdir);
    assert_eq!(std::fs::read(&path).unwrap(), b"abcdefghi");
    // An unterminated last chunk counts as one more line: with `afterLines: 0` the very first chunk starts
    // the spill, and with `afterLines: 1` a whole line is exactly at the limit while the next chunk crosses it.
    let mut no_lines = new_spill(1000, 0);
    no_lines.push(b"x", &tmpdir);
    assert!(no_lines.file.is_some(), "afterLines 0 starts at once");
    let mut whole_line = new_spill(1000, 1);
    whole_line.push(b"a\n", &tmpdir);
    assert!(
        whole_line.file.is_none(),
        "one terminated line is exactly the limit"
    );
    whole_line.push(b"b", &tmpdir);
    assert!(
        whole_line.file.is_some(),
        "the unterminated next line crosses the limit"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_spill_in_a_missing_tmpdir_records_the_failure() {
    let mut broken = new_spill(0, 0);
    broken.push(b"abc", "/nonexistent-kiana-env-tmpdir");
    assert!(broken.file.is_none());
    assert_eq!(broken.metadata()["spillTruncatedReason"], "io_error");
    assert_eq!(broken.metadata()["spillDroppedBytes"], 3);
}

#[test]
fn output_frames_carry_the_stream_and_optional_skipped_counts() {
    use crate::window::{Pending, Window};

    let frame = output_frame(5, "stdout", "hi".to_string(), None);
    assert_eq!(frame.kind, crate::frame::EVENT);
    assert_eq!(frame.id, 5);
    assert_eq!(frame.json, json!({ "kind": "output", "stream": "stdout" }));
    assert_eq!(frame.payload, b"hi");
    let mut pending = Pending::new(Window {
        max_bytes: 0,
        max_lines: 10,
        min_interval: Duration::ZERO,
        bytes_per_second: 1000.0,
    });
    pending.push("stderr", "a\nbcdx".to_owned());
    let event = pending.take().remove(0);
    let frame = output_frame(6, event.stream, event.text, event.skipped);
    let skipped = json!({ "bytes": 5, "newlines": 1, "endsWithNewline": false });
    assert_eq!(
        frame.json,
        json!({
            "kind": "output", "stream": "stderr", "skipped": skipped,
            "stdout_skipped": { "bytes": 0, "newlines": 0, "endsWithNewline": false },
            "stderr_skipped": skipped,
        })
    );
    assert_eq!(frame.payload, b"x");
}

#[test]
fn a_large_window_delivers_ordered_utf8_frames() {
    use crate::frame::{self, MAX_PAYLOAD};
    use crate::output::Output;
    use crate::window::{Pending, Window};
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    let text = format!("{}界!", "a".repeat(MAX_PAYLOAD - 1));
    let mut pending = Pending::new(Window {
        max_bytes: MAX_PAYLOAD + 8,
        max_lines: 1,
        min_interval: Duration::ZERO,
        bytes_per_second: 1.0,
    });
    pending.push("stdout", text.clone());
    let output = Output::default();
    super::run::deliver(
        7,
        &output,
        &Arc::new(AtomicUsize::new(0)),
        &mut pending,
        &|| false,
    );
    output.close();
    let mut wire = Vec::new();
    output.run(&mut wire).unwrap();
    let mut reader = wire.as_slice();
    let first = frame::read_frame(&mut reader).unwrap().unwrap();
    let second = frame::read_frame(&mut reader).unwrap().unwrap();
    assert!(frame::read_frame(&mut reader).unwrap().is_none());
    assert_eq!(first.payload.len(), MAX_PAYLOAD - 1);
    let first = String::from_utf8(first.payload).unwrap();
    let second = String::from_utf8(second.payload).unwrap();
    assert_eq!(second, "界!");
    assert_eq!(first + &second, text);
}
