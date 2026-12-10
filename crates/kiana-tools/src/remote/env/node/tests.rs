use super::filesystem::create_temp_dir_in;
use super::io::node_errno;
use super::paths::temp_dir_from_env;
use super::shell::config::{CommandTransport, get_bash_shell_config, is_legacy_wsl_bash_path_with};
use super::*;
use crate::remote::context::BACKGROUND_CONTEXT;

fn context() -> &'static dyn Context {
    &BACKGROUND_CONTEXT
}

/// TS: `selects command transport for %s (SystemRoot=%j)` 的 5 个参数组合。
///
/// TS 用 `Object.defineProperty(process, "platform", "win32")` 打桩后才走到这里；Rust 的
/// `cfg!(windows)` 在编译期固定，因此直接测判定函数（同样的输入、同样的结果）。
#[test]
fn selects_command_transport_for_legacy_wsl_bash_paths() {
    let cases: [(&str, Option<&str>, bool); 5] = [
        ("C:\\Windows\\System32\\bash.exe", None, true),
        ("D:\\WinNT\\System32\\bash.exe", Some("D:\\WinNT"), true),
        ("D:\\WinNT\\Sysnative\\bash.exe", Some("D:\\WinNT"), true),
        ("D:\\WinNT\\System32\\bash.exe", Some(""), false),
        ("E:\\Windows\\System32\\bash.exe", Some("D:\\WinNT"), false),
    ];
    for (path, system_root, expected) in cases {
        assert_eq!(
            is_legacy_wsl_bash_path_with(path, system_root),
            expected,
            "isLegacyWslBashPath({path:?}, SystemRoot={system_root:?})"
        );
    }
}

/// 非 WSL 的 bash 走 `-c`（argv 传输）。
#[test]
fn plain_bash_paths_use_the_argv_transport() {
    let config = get_bash_shell_config("/bin/bash");
    assert_eq!(config.args, vec!["-c".to_owned()]);
    assert_eq!(config.transport, CommandTransport::Argv);
}

/// TS 的 `FailingSpillExecutionEnv`：`createTempFile({prefix: "kiana-output-"})` 返回一个不
/// 存在目录下的路径，spill 打开失败后 `exec` 必须报错而不是静默丢失 spill。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fails_rather_than_silently_losing_a_requested_spill() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "kiana-durable-env-failing-spill-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("create temp dir");
    let cwd = root.to_string_lossy().into_owned();
    let missing = format!("{cwd}/missing/spill.log");

    let mut env = NodeExecutionEnv::new(cwd);
    let spill_path = missing.clone();
    env.spill_temp_file = Some(Arc::new(move || Ok(spill_path.clone())));

    let result = env
        .exec(
            ShellCommand::Shell("printf 12345678901234567890".to_owned()),
            Some(&ShellExecOptions {
                spill: Some(crate::remote::env::ShellSpillOptions {
                    after_bytes: 10,
                    after_lines: 10,
                }),
                ..Default::default()
            }),
            context(),
        )
        .await;
    let _ = std::fs::remove_dir_all(&root);

    let error = match result {
        Ok(_) => panic!("a failed spill must fail the command"),
        Err(error) => error,
    };
    assert_eq!(error.code, ExecutionErrorCode::Unknown);
    // Node 的 `createWriteStream` 在这里是 `fs.open` 失败：消息带 "open '<path>'"。
    assert_eq!(
        error.message,
        format!(
            "Failed to preserve complete shell output: ENOENT: no such file or directory, open '{missing}'"
        )
    );
}

/// TS 的 5 个 WSL 判定还决定 `getBashShellConfig` 的 `-s`（stdin 传输）与 `-c`（argv）。
#[test]
fn legacy_wsl_bash_paths_run_commands_over_stdin() {
    let wsl = get_bash_shell_config("C:\\Windows\\System32\\bash.exe");
    assert_eq!(wsl.args, vec!["-s".to_owned()]);
    assert_eq!(wsl.transport, CommandTransport::Stdin);
    let plain = get_bash_shell_config("/bin/bash");
    assert_eq!(plain.args, vec!["-c".to_owned()]);
    assert_eq!(plain.transport, CommandTransport::Argv);
}

/// `uv_os_tmpdir` 的变量顺序（POSIX：TMPDIR → TMP → TEMP → /tmp，空值跳过）。
#[test]
fn tmpdir_follows_libuvs_environment_order() {
    let resolve = |pairs: &[(&str, &str)]| {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        temp_dir_from_env(move |name| {
            pairs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        })
    };
    assert_eq!(
        resolve(&[("TMPDIR", "/a"), ("TMP", "/b"), ("TEMP", "/c")]),
        if cfg!(windows) { "/b" } else { "/a" }
    );
    assert_eq!(resolve(&[("TMP", "/b"), ("TEMP", "/c")]), "/b");
    assert_eq!(resolve(&[("TEMP", "/c")]), "/c");
    assert_eq!(
        resolve(&[]),
        if cfg!(windows) {
            "C:\\Windows\\Temp"
        } else {
            "/tmp"
        }
    );
    assert_eq!(
        resolve(&[("TMPDIR", "")]),
        if cfg!(windows) {
            "C:\\Windows\\Temp"
        } else {
            "/tmp"
        }
    );
}

/// Node 的 fs 错误消息：`<CODE>: <description>, <syscall> '<path>'`。
#[test]
fn formats_io_errors_like_node() {
    #[cfg(unix)]
    let missing = std::io::Error::from_raw_os_error(libc::ENOENT);
    #[cfg(windows)]
    let missing = std::io::Error::from_raw_os_error(
        windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND as i32,
    );
    assert_eq!(
        node_io_message(&missing, "lstat", Some("/x"), None),
        "ENOENT: no such file or directory, lstat '/x'"
    );
    assert_eq!(
        node_io_message(&missing, "rename", Some("/a"), Some("/b")),
        "ENOENT: no such file or directory, rename '/a' -> '/b'"
    );
    assert_eq!(
        node_io_message(&missing, "fstat", None, None),
        "ENOENT: no such file or directory, fstat"
    );
}

/// TS 的 flush 测试注入 `EIO: i/o error, fsync`：`EIO` 不在 `toFileError` 的映射表里，
/// 因此 code 是 `unknown`，消息是 Node 的文本（句柄上的 syscall 不带路径）。
#[test]
fn maps_a_flush_failure_like_node() {
    #[cfg(unix)]
    let error = std::io::Error::from_raw_os_error(libc::EIO);
    #[cfg(windows)]
    let error =
        std::io::Error::from_raw_os_error(windows_sys::Win32::Foundation::ERROR_GEN_FAILURE as i32);
    let file_error = to_file_error_io_fd(&error, "fsync", Some("/tmp/file.txt"));
    assert_eq!(file_error.code, FileErrorCode::Unknown);
    assert_eq!(file_error.message, "EIO: i/o error, fsync");
    assert_eq!(file_error.path.as_deref(), Some("/tmp/file.txt"));
}

/// Node 只把 EACCES/EAGAIN/EMFILE/ENFILE/ENOENT 作为异步 `error` 事件（`spawn <file>
/// <CODE>`）；其余错误（如 cwd 不是目录时的 ENOTDIR）同步抛出 `spawn <CODE>`。
#[test]
fn formats_spawn_errors_like_node() {
    #[cfg(unix)]
    let async_codes = [
        libc::EACCES,
        libc::EAGAIN,
        libc::EMFILE,
        libc::ENFILE,
        libc::ENOENT,
    ];
    #[cfg(windows)]
    let async_codes = {
        use windows_sys::Win32::Foundation::*;
        [
            ERROR_ELEVATION_REQUIRED,
            ERROR_NO_DATA,
            ERROR_TOO_MANY_OPEN_FILES,
            ERROR_PATH_NOT_FOUND,
        ]
        .map(|code| code as i32)
    };
    for raw in async_codes {
        let error = std::io::Error::from_raw_os_error(raw);
        let (code, _) = node_errno(&error).expect("async code is a libuv code");
        assert_eq!(
            spawn_error_message("/bin/bash", &error),
            format!("spawn /bin/bash {code}")
        );
    }
    #[cfg(unix)]
    let sync_error = std::io::Error::from_raw_os_error(libc::ENOTDIR);
    #[cfg(windows)]
    let sync_error = std::io::Error::from(std::io::ErrorKind::NotADirectory);
    assert_eq!(
        spawn_error_message("/bin/bash", &sync_error),
        "spawn ENOTDIR"
    );
}

/// `resolvePath` 在环境 cwd 相对时以 `process.cwd()` 为起点，而不是把相对 cwd
/// 再前置一次。
#[test]
fn resolves_a_relative_cwd_against_the_process_cwd() {
    let process_cwd = std::env::current_dir().expect("process cwd");
    let path = std::path::PathBuf::from(resolve_path("relative/dir", "x.txt"));
    assert_eq!(path, process_cwd.join("relative").join("dir").join("x.txt"));
    let path = std::path::PathBuf::from(resolve_path(".", "x.txt"));
    assert_eq!(path, process_cwd.join("x.txt"));
    assert_eq!(
        std::path::PathBuf::from(resolve_path(".", ".")),
        process_cwd
    );
}

/// TS 的 `fileURLToPath` 失败时 `catch` 保留原字符串，于是它作为**相对路径**解析：
/// 编码的 `/`、非法百分号转义、非法 UTF-8 与非法宿主都必须保留原串。
#[cfg(not(windows))]
#[test]
fn keeps_file_urls_that_node_rejects_as_relative_paths() {
    for (raw, expected) in [
        ("file:///tmp/a%2Fb", "/base/file:/tmp/a%2Fb"),
        ("file:///tmp/a%2fb", "/base/file:/tmp/a%2fb"),
        ("file:///tmp/%zz", "/base/file:/tmp/%zz"),
        ("file:///tmp/%", "/base/file:/tmp/%"),
        ("file:///tmp/%FF", "/base/file:/tmp/%FF"),
        ("file://host/tmp/x", "/base/file:/host/tmp/x"),
    ] {
        assert_eq!(resolve_path("/base", raw), expected, "raw: {raw}");
    }
    // 合法的 file URL 仍按 fileURLToPath 的百分号解码结果解析。
    assert_eq!(resolve_path("/base", "file:///tmp/a%20b"), "/tmp/a b");
    assert_eq!(resolve_path("/base", "file://localhost/tmp/x"), "/tmp/x");
    assert_eq!(resolve_path("/base", "file:///tmp/%C3%A9"), "/tmp/é");
    assert_eq!(resolve_path("/base", "file:///tmp/a%3Fb"), "/tmp/a?b");
    assert_eq!(resolve_path("/base", "file:///tmp/%252F"), "/tmp/%2F");
    assert_eq!(resolve_path("/base", "file:///tmp/a%2Eb"), "/tmp/a.b");
    assert_eq!(resolve_path("/base", "file:///tmp/a/../b"), "/tmp/b");
    assert_eq!(resolve_path("/base", "file:///tmp/a%5Cb"), "/tmp/a\\b");
    assert_eq!(resolve_path("/base", "file://"), "/");
    assert_eq!(resolve_path("/base", "file:///"), "/");
    assert_eq!(resolve_path("/base", "file:////x"), "/x");
}

#[cfg(windows)]
#[test]
fn resolves_windows_file_urls_and_keeps_rejected_urls_as_relative_paths() {
    let base = r"D:\base";
    for (raw, expected) in [
        ("file:///C:/tmp/a%20b", r"C:\tmp\a b"),
        ("file://localhost/C:/tmp/%C3%A9", r"C:\tmp\é"),
        ("file://server/share/a%20b", r"\\server\share\a b"),
        ("file:///tmp/a%2Fb", r"D:\base\file:\tmp\a%2Fb"),
        ("file:///tmp/a%5Cb", r"D:\base\file:\tmp\a%5Cb"),
        ("file:///tmp/%FF", r"D:\base\file:\tmp\%FF"),
        ("file:///tmp/%zz", r"D:\base\file:\tmp\%zz"),
        ("file:///tmp/plain", r"D:\base\file:\tmp\plain"),
    ] {
        assert_eq!(resolve_path(base, raw), expected, "raw: {raw}");
    }
}

/// Node 是 `mkdtemp(join(base, prefix))`：随机字符追加到 `join` 的结果上，而不是新路径段。
#[test]
fn mkdtemp_appends_random_characters_to_the_joined_prefix() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "kiana-durable-env-mkdtemp-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("create temp dir");
    let base = root.to_string_lossy().into_owned();

    // `path.join(base, "")` 是 base 本身；6 个随机字符直接追加，创建的是 base 的**兄弟**。
    let created = create_temp_dir_in(&base, "").expect("mkdtemp");
    assert_eq!(created.len(), base.len() + 6, "created: {created}");
    assert!(created.starts_with(&base), "created: {created}");
    assert_eq!(
        std::path::Path::new(&created).parent(),
        std::path::Path::new(&base).parent(),
        "created: {created}"
    );
    // 普通前缀：`join` 加分隔符，随机字符仍直接追加。
    let inner = create_temp_dir_in(&base, "abc-").expect("mkdtemp");
    assert_eq!(
        std::path::Path::new(&inner).parent(),
        Some(std::path::Path::new(&base)),
        "created: {inner}"
    );
    assert_eq!(inner.len(), base.len() + 1 + 4 + 6);
    let _ = std::fs::remove_dir(&created);
    let _ = std::fs::remove_dir(&inner);
    let _ = std::fs::remove_dir_all(&root);
}

/// `mkdtemp` 的错误消息带**追加随机字符后的候选路径**（TS 用异步 API；同步 API 才报
/// 字面 `XXXXXX`），与 Node 一致。
#[test]
fn mkdtemp_errors_report_the_candidate_path() {
    let missing = std::env::temp_dir().join(format!(
        "nonexistent-kiana-env-parent-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let missing = missing.to_str().expect("UTF-8 fixture path");
    let error = create_temp_dir_in(missing, "tmp-").expect_err("missing parent must fail");
    let prefix = platform_join(&[missing, "tmp-"]);
    let path = error.path.expect("candidate path");
    assert_eq!(error.code, FileErrorCode::NotFound);
    assert_eq!(
        error.message,
        format!("ENOENT: no such file or directory, mkdtemp '{path}'")
    );
    assert!(path.starts_with(&prefix), "path: {path}");
    assert_eq!(path.len(), prefix.len() + 6, "path: {path}");
}
