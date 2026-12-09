use crate::remote::context::AbortSignal;
use crate::remote::env::path::PathFlavor;
use crate::remote::env::{FileErrorCode, FileKind, LineScan};

#[cfg(not(windows))]
use super::RemoteInfo;
use super::metadata::to_info;
#[cfg(not(windows))]
use super::paths::resolve_path;
use super::paths::{drive_relative, file_url_to_path};
use super::random_uuid;
use super::readers::RawLineScan;
use super::shell::{MAX_TIMEOUT_SECONDS, forward_abort};

#[test]
fn drive_relative_recognizes_only_a_drive_without_a_separator() {
    assert_eq!(drive_relative("C:foo"), Some("C:".to_owned()));
    assert_eq!(drive_relative("C:\\foo"), None);
    assert_eq!(drive_relative("C:/foo"), None);
    assert_eq!(drive_relative("C:"), Some("C:".to_owned()));
    assert_eq!(drive_relative("foo"), None);
    assert_eq!(drive_relative("1:foo"), None);
}

/// 回归（review finding）：绝对路径分支的回退基准是**客户端**的 `process.cwd()`
/// （Node 的 `path.win32.resolve` 只从 process.cwd() 取盘符），不是远端 daemon 的
/// `info.cwd` —— 后者会把 `\foo` 变成 `C:\foo`。期望值来自 Linux 上的 Node 26，
/// 该机器的 cwd 没有盘符。
#[cfg(not(windows))]
#[test]
fn absolute_windows_paths_use_the_client_cwd() {
    let info = RemoteInfo {
        os: "windows".to_owned(),
        home: "C:\\Users\\me".to_owned(),
        cwd: "C:\\work".to_owned(),
        ..RemoteInfo::default()
    };
    assert_eq!(resolve_path(&info, "C:\\work", "\\foo"), "\\foo");
    assert_eq!(resolve_path(&info, "C:\\work", "/foo"), "\\foo");
    assert_eq!(resolve_path(&info, "C:\\work", "C:\\foo"), "C:\\foo");
    assert_eq!(
        resolve_path(&info, "C:\\work", "//server/share/x"),
        "\\\\server\\share\\x"
    );
    // 远端 cwd 若被误用（`C:\work`），`\foo` 会变成 `C:\foo`。
    assert_ne!(resolve_path(&info, "C:\\work", "\\foo"), "C:\\foo");

    let posix = RemoteInfo {
        os: "linux".to_owned(),
        home: "/home/me".to_owned(),
        cwd: "/work".to_owned(),
        ..RemoteInfo::default()
    };
    assert_eq!(resolve_path(&posix, "/work", "/foo"), "/foo");
    // 相对路径仍以实例的 cwd 为基准（TS: `paths.resolve(this.cwd, normalized)`）。
    assert_eq!(resolve_path(&posix, "/work", "foo"), "/work/foo");
}

/// 期望值来自 Node 的 `fileURLToPath`（node:url），逐个用真实 Node 跑过。
#[test]
fn file_urls_follow_node_rules() {
    // POSIX。
    let posix = [
        ("file:///tmp/x", Some("/tmp/x")),
        ("file://localhost/tmp/x", Some("/tmp/x")),
        ("file:tmp/x", Some("/tmp/x")),
        ("FILE:///tmp/x", Some("/tmp/x")),
        ("file:///tmp/x?q=1#frag", Some("/tmp/x")),
        ("file:///tmp/%E2%82%AC", Some("/tmp/€")),
        ("file:///tmp/a%5Cb", Some("/tmp/a\\b")),
        ("file:///tmp/a%20b", Some("/tmp/a b")),
        // WHATWG 解析把 file URL 里的 `\` 当作 `/`。
        ("file:///tmp\\a", Some("/tmp/a")),
        ("file:///C:/tmp/x", Some("/C:/tmp/x")),
        ("file:///C|/tmp/x", Some("/C:/tmp/x")),
        ("file://", Some("/")),
        ("file:///", Some("/")),
        ("file:///tmp/a%2Fb", None),
        ("file:///tmp/x%2fY", None),
        ("file:///tmp/a%zzb", None),
        ("file://server/share/x", None),
        ("http://x/y", None),
        ("not a url", None),
    ];
    for (text, expected) in posix {
        assert_eq!(
            file_url_to_path(text, false).as_deref(),
            expected,
            "POSIX {text}"
        );
    }
    // Windows。
    let windows = [
        ("file:///C:/work/x", Some("C:\\work\\x")),
        ("file:///c:/work/x", Some("c:\\work\\x")),
        ("file://C:/work/x", Some("C:\\work\\x")),
        ("file://localhost/C:/x", Some("C:\\x")),
        ("file:///C|/x", Some("C:\\x")),
        ("file:///c|/x", Some("c:\\x")),
        ("file:///C|", Some("C:")),
        ("file://server/share/x", Some("\\\\server\\share\\x")),
        ("file:///C:/tmp/x", Some("C:\\tmp\\x")),
        ("file:///C:\\tmp\\x", Some("C:\\tmp\\x")),
        ("file:///tmp/a%20b", None),
        ("file:///tmp/x", None),
        ("file:///tmp/a%2Fb", None),
        ("file:///tmp/a%5Cb", None),
        ("file:///C%7C/x", None),
        ("file:///C|foo/x", None),
        ("file:///tmp/a%zzb", None),
        ("file://", None),
    ];
    for (text, expected) in windows {
        assert_eq!(
            file_url_to_path(text, true).as_deref(),
            expected,
            "Windows {text}"
        );
    }
}

#[test]
fn to_info_uses_the_basename_and_millisecond_mtime() {
    let remote = serde_json::json!({
        "name": "ignored",
        "kind": "file",
        "size": 12,
        "mtimeSec": 1,
        "mtimeNsec": 500_000_000,
    });
    let info = to_info("/a/b.txt", &remote, PathFlavor::Posix).expect("info");
    assert_eq!(info.name, "b.txt");
    assert_eq!(info.path, "/a/b.txt");
    assert_eq!(info.kind, FileKind::File);
    assert_eq!(info.size, 12);
    assert_eq!(info.mtime_ms, 1500.0);
}

#[test]
fn to_info_rejects_unsupported_kinds() {
    let remote = serde_json::json!({ "kind": "other", "size": 1 });
    let error = to_info("/a", &remote, PathFlavor::Posix).expect_err("other");
    assert_eq!(error.code, FileErrorCode::Invalid);
    assert_eq!(error.message, "Unsupported file type");
    assert_eq!(error.path.as_deref(), Some("/a"));
}

#[test]
fn timeout_validation_messages_are_verbatim() {
    assert_eq!(
        format!("Invalid timeout: maximum is {MAX_TIMEOUT_SECONDS} seconds"),
        "Invalid timeout: maximum is 2147483.647 seconds"
    );
}

#[test]
fn uuids_have_the_version_4_shape() {
    let uuid = random_uuid();
    assert_eq!(uuid.len(), 36);
    let bytes = uuid.as_bytes();
    assert_eq!(bytes[8], b'-');
    assert_eq!(bytes[13], b'-');
    assert_eq!(bytes[18], b'-');
    assert_eq!(bytes[23], b'-');
    assert_eq!(uuid.chars().nth(14), Some('4'));
    assert!(matches!(uuid.chars().nth(19), Some('8' | '9' | 'a' | 'b')));
    assert_ne!(uuid, random_uuid());
}

/// 回归（review finding）：`AbortSignal::on_abort` 不回放订阅前的 abort（DOM 语义），
/// 而 TS 在最后一次检查后同步注册监听器。`forward_abort` 订阅后重新检查，堵住这段窗口。
#[test]
fn forwarding_an_abort_replays_one_that_already_happened() {
    let signal = AbortSignal::new();
    signal.abort_without_reason();
    let controller = AbortSignal::new();
    let subscription = forward_abort(Some(&signal), &controller);
    assert!(controller.is_aborted());
    assert!(subscription.is_some());
}

#[test]
fn forwarding_an_abort_subscribes_before_the_abort_happens() {
    let signal = AbortSignal::new();
    let controller = AbortSignal::new();
    let subscription = forward_abort(Some(&signal), &controller);
    assert!(!controller.is_aborted());
    signal.abort_without_reason();
    assert!(controller.is_aborted());
    drop(subscription);
    // Dropping the subscription removes the listener, like `removeEventListener`.
    let after = AbortSignal::new();
    let controller = AbortSignal::new();
    drop(forward_abort(Some(&after), &controller));
    after.abort_without_reason();
    assert!(!controller.is_aborted());
}

#[test]
fn a_missing_signal_forwards_nothing() {
    let controller = AbortSignal::new();
    assert!(forward_abort(None, &controller).is_none());
    assert!(!controller.is_aborted());
}

#[test]
fn line_scan_mirror_parses_the_daemon_shape() {
    let scan: RawLineScan = serde_json::from_value(serde_json::json!({
        "newlines": 3,
        "start": 0,
        "end": 10,
        "firstLineEnd": 4,
        "lastLineStart": 8,
        "selectedBytes": 10,
        "firstLineBytes": 4,
    }))
    .expect("scan");
    let scan: LineScan = scan.into();
    assert_eq!(scan.newlines, 3);
    assert_eq!(scan.first_line_end, 4);
    assert_eq!(scan.last_line_start, 8);
}
