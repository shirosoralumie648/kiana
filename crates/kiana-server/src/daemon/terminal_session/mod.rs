//! A local owner-only session. SSH is only the transport to the machine; keep the real TUI in its own PTY, so neither view nor a running task depends on the lifetime of any one foreground connection.
mod broker;
mod client;
mod frames;
mod lifecycle;
mod meta;
mod paths;

use paths::{meta_path, session_path, terminal_dirs, validate_name};

use super::unix::bind_private_listener;
use crate::signal::SignalKind;
use rustix::process::geteuid;
use rustix::termios::{self, Winsize};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn canonical_cwd() -> PathBuf {
    std::env::current_dir()
        .ok()
        .and_then(|cwd| cwd.canonicalize().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn project_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| root.display().to_string())
}

const HELP: &str = "用法  kiana terminal [--name 名称] [--work] [--offline] [--attach]\n在本机后台启动或续接一个终端。默认名称 main。Ctrl+] 分离，Ctrl+D 退出会话（任务还在跑时可选在后台继续、停止或取消）。\n再次使用同一名称可接回，--attach 只连接已有会话。--work 仅控制首次启动。\n--list 列出后台终端，--stop --name 名称 停止后台终端。";
const MAX_INPUT: usize = 65536;

struct Options {
    name: String,
    offline: bool,
    work: bool,
    attach: bool,
    serve: bool,
    list: bool,
    stop: bool,
    inner: Option<Vec<String>>,
    project: String,
    cwd: String,
}
impl Options {
    fn parse(args: &[String]) -> io::Result<Self> {
        let cwd = canonical_cwd();
        let mut parsed = Self {
            name: "main".into(),
            offline: kiana_core::config::is_offline_mode_enabled(),
            work: false,
            attach: false,
            serve: false,
            list: false,
            stop: false,
            inner: None,
            project: project_name(&cwd),
            cwd: cwd.to_string_lossy().into_owned(),
        };
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--name" => {
                    parsed.name = iter.next().ok_or_else(|| io::Error::other(HELP))?.clone()
                }
                "--offline" => parsed.offline = true,
                "--work" => parsed.work = true,
                "--attach" => parsed.attach = true,
                "--local-server" => parsed.serve = true,
                "--list" => parsed.list = true,
                "--stop" => parsed.stop = true,
                "--" => {
                    parsed.inner = Some(iter.by_ref().cloned().collect());
                    break;
                }
                _ => return Err(io::Error::other(HELP)),
            }
        }
        validate_name(&parsed.name)?;
        Ok(parsed)
    }
    fn path(&self) -> io::Result<PathBuf> {
        session_path(&self.name)
    }
}
/// 把 SIGTERM/SIGHUP/SIGINT 变成可轮询的读端：信号处理器只写一个字节，复用 `crate::signal` 的 self-pipe。Drop 时恢复原信号处置。
struct SignalWatch {
    registrations: Vec<crate::signal::Registration>,
}

impl SignalWatch {
    fn install() -> Self {
        let mut registrations = Vec::new();
        for kind in [SignalKind::Term, SignalKind::Hup, SignalKind::Int] {
            if let Some(registration) = crate::signal::register(kind) {
                registrations.push(registration);
            }
        }
        Self { registrations }
    }

    fn fds(&self) -> impl Iterator<Item = &std::os::fd::OwnedFd> {
        self.registrations
            .iter()
            .map(|registration| &registration.read_end)
    }

    /// 非阻塞检查是否已经收到信号（self-pipe 可读）。
    fn pending(&self) -> bool {
        let mut fds: Vec<_> = self
            .fds()
            .map(|fd| rustix::event::PollFd::new(fd, rustix::event::PollFlags::IN))
            .collect();
        if fds.is_empty() {
            return false;
        }
        let zero = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        matches!(rustix::event::poll(&mut fds, Some(&zero)), Ok(ready) if ready > 0)
    }
}

impl Drop for SignalWatch {
    fn drop(&mut self) {
        for registration in self.registrations.drain(..) {
            crate::signal::restore(registration.signal_number, registration.previous);
        }
    }
}

fn check_socket(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket() || meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "拒绝访问不安全的终端套接字。",
        ));
    }
    Ok(())
}
fn check_peer(stream: &UnixStream) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let owner = rustix::net::sockopt::socket_peercred(stream)?.uid == geteuid();
    #[cfg(target_os = "macos")]
    let owner = {
        use std::os::fd::AsRawFd;
        let mut uid = 0;
        let mut gid = 0;
        // SAFETY: this socket outlives the call and both out-pointers refer to live values of the respective libc uid/gid types.
        let ok = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
        ok == 0 && uid == geteuid().as_raw()
    };
    if owner {
        return Ok(());
    }
    Err(io::Error::other("终端连接不属于当前账号。"))
}

fn connect(path: &Path) -> io::Result<UnixStream> {
    check_socket(path)?;
    let stream = UnixStream::connect(path)?;
    check_peer(&stream)?;
    Ok(stream)
}

/// 控制连接：`K2` + 一个操作字节，同一账号的本机进程才能用。P 只是控制握手（broker 不读业务帧），不是业务连接。
fn control(path: &Path, op: u8) -> io::Result<()> {
    let mut stream = connect(path)?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    stream.write_all(&[b'K', b'2', op])?;
    let mut ack = [0u8; 1];
    stream.read_exact(&mut ack)?;
    if &ack != b"O" {
        return Err(io::Error::other("终端没有回应。"));
    }
    Ok(())
}

/// 让 broker 断开当前前台连接，PTY 里的任务继续跑。
pub fn detach(name: &str) -> io::Result<()> {
    control(&session_path(name)?, b'D')
}

fn session_alive(path: &Path) -> bool {
    control(path, b'P').is_ok()
}

enum Probe {
    Alive,
    Dead,
    Unsafe,
    Unknown,
}

fn gone(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

fn probe(path: &Path) -> Probe {
    match check_socket(path).and_then(|()| control(path, b'P')) {
        Ok(()) => Probe::Alive,
        Err(error) if gone(error.kind()) => Probe::Dead,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Probe::Unsafe,
        Err(_) => Probe::Unknown,
    }
}

/// 只清掉「确实已经不在、而且 lock 能拿到」的残留，避免删掉刚起来的 broker。
fn cleanup_stale(path: &Path) -> bool {
    let lock_path = path.with_extension("lock");
    let Ok(lock) = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lock_path)
    else {
        return false;
    };
    if lock.try_lock().is_err() || !matches!(probe(path), Probe::Dead) {
        return false;
    }
    if let Err(error) = fs::remove_file(path) {
        if error.kind() != io::ErrorKind::NotFound {
            crate::logging::stderr_line(format_args!("清理残留套接字失败：{error}"));
        }
    }
    if let Err(error) = fs::remove_file(path.with_extension("json"))
        && error.kind() != io::ErrorKind::NotFound
    {
        crate::logging::stderr_line(format_args!("清理残留状态文件失败：{error}"));
    }
    // 持锁时删掉锁文件，与 serve 退出时一致，别让残留的锁文件一直留着。
    if let Err(error) = fs::remove_file(&lock_path) {
        crate::logging::stderr_line(format_args!("清理残留锁文件失败：{error}"));
    }
    meta::remove_lock(&path.with_extension("json"));
    drop(lock);
    true
}

fn touch_meta(path: &Path, change: impl FnOnce(&mut meta::Meta)) {
    match meta::update(path, |info| {
        change(info);
        true
    }) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => crate::logging::stderr_line(format_args!("终端状态写入失败：{error}")),
    }
}

/// TUI 在 draw 时通过 `KIANA_TERMINAL_STATUS` 指向的状态文件上报当前状态。
pub fn update_status(path: &Path, status: &str, minutes: u64, title: &str) -> io::Result<()> {
    meta::update(path, |info| {
        if info.status == status && info.minutes == minutes && info.title == title {
            return false;
        }
        info.status = status.to_owned();
        info.minutes = minutes;
        info.title = title.to_owned();
        info.last_activity = meta::now();
        true
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "重启自身 attach 终端会话，需保留进程组与 stdio 语义"
)]
fn attach(opts: &Options, path: &Path) -> io::Result<UnixStream> {
    match connect(path) {
        Ok(stream) => return Ok(stream),
        Err(error) if gone(error.kind()) => {}
        Err(error) => return Err(error),
    }
    if opts.attach {
        return Err(io::Error::other("没有同名的常驻终端。"));
    }
    let mut command = Command::new(std::env::current_exe()?);
    command.args(["terminal", "--local-server", "--name", &opts.name]);
    command.args(opts.work.then_some("--work"));
    command.args(opts.offline.then_some("--offline"));
    if let Some(inner) = &opts.inner {
        command.arg("--");
        command.args(inner);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Ok(stream) = connect(path) {
            return Ok(stream);
        }
        if child.try_wait()?.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25))
    }
    Err(io::Error::other(
        "无法启动常驻终端，请核对名称、目录权限和套接字路径长度。",
    ))
}

fn serve(opts: &Options, path: &Path) -> io::Result<()> {
    rustix::process::setsid()?;
    let lock_path = path.with_extension("lock");
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lock_path)?;
    if !lock.metadata()?.is_file() || lock.try_lock().is_err() {
        return Err(io::Error::other("终端已在运行。"));
    }
    let result = serve_locked(opts, path);
    // 持锁时删掉自己的锁文件，释放后别的进程不会接着用同一个文件。
    let removed = fs::remove_file(&lock_path);
    meta::remove_lock(&path.with_extension("json"));
    drop(lock);
    if let Err(error) = &removed {
        crate::logging::stderr_line(format_args!("删除终端锁文件失败：{error}"));
    }
    result?;
    removed
}

fn serve_locked(opts: &Options, path: &Path) -> io::Result<()> {
    // Only a stale socket can be removed, and only under the name lease.
    if fs::symlink_metadata(path).is_ok() {
        check_socket(path)?;
        match UnixStream::connect(path) {
            Ok(_) => return Err(io::Error::other("此终端已在使用。")),
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {}
            Err(e) => return Err(e),
        }
        fs::remove_file(path)?;
    }
    let (listener, _lease) = bind_private_listener(path)?;
    listener.set_nonblocking(true)?;
    broker::run(listener, opts)
}

/// Entry point before CLI runtime setup. Only a real foreground terminal can be attached. The private server never parses text as a prompt.
pub fn run(args: &[String]) -> io::Result<()> {
    if args
        .iter()
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        writeln!(io::stdout().lock(), "{HELP}")?;
        return Ok(());
    }
    let opts = Options::parse(args)?;
    if opts.list {
        return list();
    }
    if opts.stop {
        return stop(&opts.name);
    }
    let path = opts.path()?;
    if opts.serve {
        return serve(&opts, &path);
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other(
            "续接需要交互终端。通过 SSH 连接时请分配终端。",
        ));
    }
    let stream = attach(&opts, &path)?;
    client::run(stream, &opts)
}

fn project_root(cwd: &Path) -> PathBuf {
    let mut current = Some(cwd);
    while let Some(dir) = current {
        if dir.join(".git").exists() {
            return dir.to_path_buf();
        }
        current = dir.parent();
    }
    cwd.to_path_buf()
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn reopen_prompt(info: Option<&meta::Meta>, project: &str) -> String {
    let project = info
        .map(|m| m.project.as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(project);
    let project = kiana_core::redact::strip_controls(project);
    let status = info.map_or("空闲", |m| meta::status_label(&m.status));
    let age = info
        .map(|m| meta::age_text(meta::now().saturating_sub(m.started_at)))
        .unwrap_or_else(|| "0 秒".into());
    format!(
        "上次的任务还在进行（{project}，{status}，已运行 {age}），按 Enter 接上；Ctrl+C 退出（后台保留）"
    )
}

/// 普通 `kiana` 的自动常驻入口：原样参数交给后台终端。同名会话还在就提示按 Enter 接上；不在就照常起一个。
pub fn run_auto(raw_args: &[String]) -> io::Result<()> {
    let cwd = canonical_cwd();
    let root = project_root(&cwd);
    let name = format!("auto-{:016x}", fnv1a64(root.as_os_str().as_encoded_bytes()));
    let opts = Options {
        name,
        offline: kiana_core::config::is_offline_mode_enabled()
            || raw_args
                .iter()
                .take_while(|arg| arg.as_str() != "--")
                .any(|arg| arg == "--offline"),
        work: false,
        attach: false,
        serve: false,
        list: false,
        stop: false,
        inner: Some(raw_args.to_vec()),
        project: project_name(&root),
        cwd: cwd.to_string_lossy().into_owned(),
    };
    let path = opts.path()?;
    if session_alive(&path) {
        let info = meta::read(&meta_path(&opts.name)?);
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{}", reopen_prompt(info.as_ref(), &opts.project))?;
        stdout.flush()?;
        drop(stdout);
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        if line.is_empty() {
            return Ok(());
        }
    }
    let stream = attach(&opts, &path)?;
    client::run(stream, &opts)
}

fn print_row(name: &str, info: Option<&meta::Meta>, note: &str) -> io::Result<()> {
    let name = kiana_core::redact::strip_controls(name);
    let project =
        kiana_core::redact::strip_controls(info.map(|m| m.project.as_str()).unwrap_or(""));
    let status = info.map_or("空闲", |m| meta::status_label(&m.status));
    let now = meta::now();
    let age = info
        .map(|m| meta::age_text(now.saturating_sub(m.started_at)))
        .unwrap_or_else(|| "0 秒".into());
    let idle = info
        .map(|m| meta::age_text(now.saturating_sub(m.last_activity)))
        .unwrap_or_else(|| "0 秒".into());
    let attached = if info.is_some_and(|m| m.attached) {
        "已连接"
    } else {
        "未连接"
    };
    let mut out = io::stdout().lock();
    writeln!(
        out,
        "{name}  {project}  {status}  已运行 {age}  最近活动 {idle}前  {attached}{note}"
    )?;
    writeln!(out, "  接上  kiana terminal --name {name}")?;
    writeln!(out, "  停止  kiana terminal --stop --name {name}")
}

fn list_entries(dirs: Vec<PathBuf>) -> io::Result<Vec<(String, PathBuf)>> {
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for (index, dir) in dirs.into_iter().enumerate() {
        let directory_entries =
            match fs::read_dir(&dir).and_then(|entries| entries.collect::<io::Result<Vec<_>>>()) {
                Ok(entries) => entries,
                Err(error) if index > 0 => {
                    writeln!(io::stderr().lock(), "无法读取旧终端目录：{error}")?;
                    continue;
                }
                Err(error) => return Err(error),
            };
        for entry in directory_entries {
            let file = entry.file_name();
            let Some(file) = file.to_str() else { continue };
            let name = file
                .strip_suffix(".json")
                .or_else(|| file.strip_suffix(".sock"))
                .unwrap_or("");
            if !name.is_empty()
                && !entries
                    .iter()
                    .any(|(known, location)| known == name && location == &dir)
            {
                entries.push((name.to_owned(), dir.clone()));
            }
        }
    }
    entries.sort();
    Ok(entries)
}

fn list() -> io::Result<()> {
    let entries = list_entries(terminal_dirs()?)?;
    let mut shown = 0;
    let deadline = Instant::now() + Duration::from_secs(5);
    for (name, dir) in entries {
        let path = dir.join(format!("{name}.sock"));
        let info = meta::read(&dir.join(format!("{name}.json")));
        let note = if Instant::now() >= deadline {
            "（未检查）"
        } else {
            match probe(&path) {
                Probe::Alive => "",
                Probe::Dead if cleanup_stale(&path) => continue,
                Probe::Dead => "",
                Probe::Unsafe => continue,
                Probe::Unknown => "（没有回应）",
            }
        };
        print_row(&name, info.as_ref(), note)?;
        shown += 1;
    }
    if shown == 0 {
        writeln!(io::stdout().lock(), "没有后台终端。")?;
    }
    Ok(())
}

fn stop(name: &str) -> io::Result<()> {
    let path = session_path(name)?;
    match control(&path, b'S') {
        Ok(()) => {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(5) {
                if connect(&path).is_err() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(io::Error::other("终端没有在 5 秒内停止。"))
        }
        Err(error) if gone(error.kind()) => {
            if fs::symlink_metadata(&path).is_ok() {
                cleanup_stale(&path);
            }
            Err(io::Error::other("没有同名的常驻终端。"))
        }
        Err(error) => Err(error),
    }
}

fn size() -> io::Result<Winsize> {
    Ok(termios::tcgetwinsize(io::stdin())?)
}
fn decode_size(bytes: &[u8]) -> Winsize {
    Winsize {
        ws_row: u16::from_be_bytes([bytes[0], bytes[1]]).clamp(1, 512),
        ws_col: u16::from_be_bytes([bytes[2], bytes[3]]).clamp(1, 1024),
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn list_entries_finds_sessions_in_both_directories() {
        let temp = tempfile::tempdir().unwrap();
        let primary = temp.path().join("primary");
        let fallback = temp.path().join("fallback");
        std::fs::create_dir(&primary).unwrap();
        std::fs::create_dir(&fallback).unwrap();
        std::fs::write(primary.join("auto-0123456789abcdef.json"), "").unwrap();
        std::fs::write(fallback.join("long-name.json"), "").unwrap();
        let entries = super::list_entries(vec![fallback.clone(), primary.clone()]).unwrap();
        assert!(entries.contains(&("auto-0123456789abcdef".into(), primary)));
        assert!(entries.contains(&("long-name".into(), fallback)));
    }
    use super::*;

    #[test]
    fn unreadable_legacy_directory_does_not_hide_selected_sessions() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let selected = temp.path().join("selected");
        let legacy = temp.path().join("legacy");
        fs::create_dir(&selected).unwrap();
        fs::create_dir(&legacy).unwrap();
        fs::write(selected.join("main.json"), "").unwrap();
        fs::set_permissions(&legacy, fs::Permissions::from_mode(0o300)).unwrap();
        let result = list_entries(vec![selected.clone(), legacy.clone()]);
        let selected_error = list_entries(vec![legacy.clone()]);
        fs::set_permissions(&legacy, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result.unwrap(), vec![("main".to_owned(), selected)]);
        assert_eq!(
            selected_error.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn fnv1a64_matches_the_reference_vector() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn auto_name_is_valid_and_stable_for_the_same_root() {
        let name = format!("auto-{:016x}", fnv1a64(b"/tmp/project"));
        assert_eq!(name.len(), 21);
        assert!(validate_name(&name).is_ok());
        assert_ne!(name, format!("auto-{:016x}", fnv1a64(b"/tmp/other")));
    }

    #[test]
    fn reopen_prompt_shows_project_status_and_duration() {
        let info = meta::Meta {
            name: "auto-x".into(),
            project: "kiana".into(),
            cwd: "/tmp/kiana".into(),
            broker_pid: 1,
            child_pid: 2,
            started_at: meta::now().saturating_sub(120),
            last_activity: meta::now(),
            attached: false,
            offline: false,
            work: false,
            status: "waiting".into(),
            minutes: 2,
            title: String::new(),
        };
        let text = reopen_prompt(Some(&info), "fallback");
        assert!(text.contains("kiana"));
        assert!(text.contains("等你确认"));
        assert!(text.contains("按 Enter 接上"));
        assert!(text.contains("Ctrl+C 退出（后台保留）"));
    }
}
