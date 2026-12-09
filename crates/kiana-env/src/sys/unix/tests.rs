//! 锁定平台层的关键语义：libuv 错误名表、tmpdir 形状、mkdtemp 的六个随机字符与 NUL 拒绝、
//! 信号退出码、Node 的打开模式、`O_NOFOLLOW` 到 `SYMLINK` 的翻译、shell 解析顺序，以及
//! `read_pipe` 的三种结束条件（EOF、`stop`、回调返回 false）。这些测试不依赖外部服务。

use super::*;

// The libuv table (spec §2.2.9): 25 codes, every other errno "UNKNOWN".
const NAMES: [(&str, i32); 25] = [
    ("EPERM", libc::EPERM),
    ("ENOENT", libc::ENOENT),
    ("EIO", libc::EIO),
    ("EBADF", libc::EBADF),
    ("EAGAIN", libc::EAGAIN),
    ("ENOMEM", libc::ENOMEM),
    ("EACCES", libc::EACCES),
    ("EBUSY", libc::EBUSY),
    ("EEXIST", libc::EEXIST),
    ("EXDEV", libc::EXDEV),
    ("ENOTDIR", libc::ENOTDIR),
    ("EISDIR", libc::EISDIR),
    ("EINVAL", libc::EINVAL),
    ("ENFILE", libc::ENFILE),
    ("EMFILE", libc::EMFILE),
    ("ETXTBSY", libc::ETXTBSY),
    ("EFBIG", libc::EFBIG),
    ("ENOSPC", libc::ENOSPC),
    ("EROFS", libc::EROFS),
    ("EMLINK", libc::EMLINK),
    ("ENAMETOOLONG", libc::ENAMETOOLONG),
    ("ENOTEMPTY", libc::ENOTEMPTY),
    ("ELOOP", libc::ELOOP),
    ("ENOSYS", libc::ENOSYS),
    ("ENOTSUP", libc::ENOTSUP),
];

#[test]
fn names_every_libuv_error_and_unknown_otherwise() {
    for (name, errno) in NAMES {
        let error = io::Error::from_raw_os_error(errno);
        assert_eq!(os_error_name(&error), name, "errno {errno}");
    }
    assert_eq!(os_error_name(&io::Error::from_raw_os_error(999)), "UNKNOWN");
    assert_eq!(os_error_name(&io::Error::other("mine")), "UNKNOWN");
}

#[test]
fn tmpdir_falls_back_through_the_environment_and_drops_one_trailing_slash() {
    // The daemon reads TMPDIR, TMP, TEMP; the tests run in one process, so only the shape is fixed here.
    let path = tmpdir();
    assert!(!path.is_empty());
    assert!(
        path.len() == 1 || !path.ends_with('/'),
        "trailing slash removed: {path:?}"
    );
}

#[test]
fn mkdtemp_creates_a_directory_with_six_random_characters() {
    let base = std::env::temp_dir().join(format!("kiana-env-unix-mkdtemp-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let prefix = format!("{}/pre-", base.to_string_lossy());
    let created = mkdtemp(&prefix).unwrap();
    assert!(created.starts_with(&prefix));
    assert_eq!(created.len(), prefix.len() + 6);
    assert!(std::path::Path::new(&created).is_dir());
    // A prefix with a NUL byte cannot be a C string: EINVAL as libuv reports.
    let error = mkdtemp("bad\0prefix").unwrap_err();
    assert_eq!(os_error_name(&error), "EINVAL");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn exit_code_is_the_code_or_128_plus_the_signal() {
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(exit_code(ExitStatus::from_raw(0)), 0);
    assert_eq!(exit_code(ExitStatus::from_raw(3 << 8)), 3);
    // Killed by SIGTERM: 128 + 15.
    assert_eq!(exit_code(ExitStatus::from_raw(15)), 143);
    assert_eq!(exit_code(ExitStatus::from_raw(9)), 137);
}

#[test]
fn open_modes_follow_node() {
    let base = std::env::temp_dir().join(format!("kiana-env-unix-open-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let path = base.join("a.txt").to_string_lossy().into_owned();
    // `w` creates and truncates; `a` appends without truncating.
    let mut file = open(&path, OpenMode::Write).unwrap();
    use std::io::Write;
    file.write_all(b"abc").unwrap();
    drop(file);
    let mut file = open(&path, OpenMode::Append).unwrap();
    file.write_all(b"d").unwrap();
    drop(file);
    assert_eq!(std::fs::read(&path).unwrap(), b"abcd");
    let file = open(&path, OpenMode::Write).unwrap();
    drop(file);
    assert_eq!(std::fs::read(&path).unwrap(), b"");
    // `r` and `r+` never create the file.
    let missing = base.join("missing").to_string_lossy().into_owned();
    assert_eq!(
        os_error_name(&open(&missing, OpenMode::Read).unwrap_err()),
        "ENOENT"
    );
    assert_eq!(
        os_error_name(&open(&missing, OpenMode::ReadWrite).unwrap_err()),
        "ENOENT"
    );
    open(&path, OpenMode::ReadWrite).unwrap();
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn reader_errors_become_symlink_for_a_final_link() {
    let base = std::env::temp_dir().join(format!("kiana-env-unix-reader-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let file = base.join("a.txt");
    std::fs::write(&file, b"hello").unwrap();
    let link = base.join("link");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    let failure = open_reader(&link.to_string_lossy(), true).unwrap_err();
    assert_eq!(failure.code, "SYMLINK");
    assert_eq!(failure.message, "Refusing to follow a symbolic link");
    assert_eq!(
        failure.to_json()["path"],
        serde_json::json!(link.to_string_lossy())
    );
    open_reader(&link.to_string_lossy(), false).unwrap();
    let missing = open_reader(&base.join("missing").to_string_lossy(), false).unwrap_err();
    assert_eq!(missing.code, "ENOENT");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn shell_config_prefers_an_existing_path_then_bash_then_sh() {
    let configured = shell_config(Some("/bin/sh")).unwrap();
    assert_eq!(configured.program, "/bin/sh");
    assert_eq!(configured.args, ["-c"]);
    assert!(!configured.command_on_stdin);
    let Err(failure) = shell_config(Some("/does/not/exist")) else {
        panic!("a missing custom shell is an error");
    };
    assert_eq!(failure.code, "shell_unavailable");
    assert!(failure.message.contains("/does/not/exist"));
    assert!(failure.message.contains("omit shellPath"));
    assert!(!shell_config(None).unwrap().program.is_empty());
}

#[test]
fn resolve_program_and_raw_name_leave_them_to_execvp() {
    assert_eq!(
        resolve_program("sh", "/", &Map::new()).unwrap(),
        "sh",
        "the Unix daemon leaves PATH lookup to Command"
    );
    assert_eq!(raw_name(OsStr::new("a.txt")).unwrap(), b"a.txt");
    assert!(drive_cwds().is_empty());
}

#[test]
fn read_pipe_stops_at_the_end_of_the_pipe() {
    use std::io::Write;
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"hello").unwrap();
    drop(writer);
    let stop = AtomicBool::new(false);
    let mut collected = Vec::new();
    read_pipe(reader, &stop, |bytes| {
        collected.extend_from_slice(bytes);
        true
    });
    assert_eq!(collected, b"hello");
    // `stop` ends the loop without draining the pipe.
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"more").unwrap();
    let stop = AtomicBool::new(true);
    read_pipe(reader, &stop, |_| panic!("on_data runs despite stop"));
    // A callback returning false stops the reader too.
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"again").unwrap();
    let stop = AtomicBool::new(false);
    let mut seen = 0;
    read_pipe(reader, &stop, |_| {
        seen += 1;
        false
    });
    assert_eq!(seen, 1);
}

#[test]
fn waitid_preserves_the_exit_status_until_the_child_is_reaped() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "exit 37"])
        .spawn()
        .unwrap();
    let pid = child.id();
    assert_eq!(observe_exit(pid).unwrap().code(), Some(37));
    assert_eq!(observe_exit(pid).unwrap().code(), Some(37));
    assert_eq!(child.wait().unwrap().code(), Some(37));
    assert_eq!(
        observe_exit(pid).unwrap_err().raw_os_error(),
        Some(libc::ECHILD)
    );
}
