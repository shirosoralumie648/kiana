//! A local owner-only session. SSH is only the transport to the machine.
//! Keep the real TUI in its own PTY, so neither view nor a running task
//! depends on the lifetime of any one foreground connection.
mod broker;
mod client;
mod frames;

use super::unix::bind_private_listener;
use rustix::process::geteuid;
use rustix::termios::{self, Winsize};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const HELP: &str = "用法  kiana terminal [--name 名称] [--work] [--offline] [--attach]\n在本机后台启动或续接一个终端。默认名称 main。Ctrl+] 分离，Ctrl+D 退出会话。\n再次使用同一名称可接回，--attach 只连接已有会话。--work 仅控制首次启动。";
const MAX_INPUT: usize = 65536;

struct Options {
    name: String,
    offline: bool,
    work: bool,
    attach: bool,
    serve: bool,
}
impl Options {
    fn parse(args: &[String]) -> io::Result<Self> {
        let mut parsed = Self {
            name: "main".into(),
            offline: kiana_core::config::is_offline_mode_enabled(),
            work: false,
            attach: false,
            serve: false,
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
                _ => return Err(io::Error::other(HELP)),
            }
        }
        if parsed.name.is_empty()
            || parsed.name.len() > 32
            || !parsed
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return Err(io::Error::other(
                "终端名称请用 1–32 个字母、数字、下划线或连字符。",
            ));
        }
        Ok(parsed)
    }
    fn path(&self) -> io::Result<PathBuf> {
        let dir = kiana_core::config::get_agent_dir().join("terminals");
        DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        let meta = fs::symlink_metadata(&dir)?;
        if !meta.is_dir() || meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(io::Error::other("终端目录必须为当前用户独占的真实目录。"));
        }
        Ok(dir.canonicalize()?.join(format!("{}.sock", self.name)))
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
        // SAFETY: this socket outlives the call and both out-pointers
        // refer to live values of the respective libc uid/gid types.
        let ok = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
        ok == 0 && uid == geteuid().as_raw()
    };
    if owner {
        Ok(())
    } else {
        Err(io::Error::other("终端连接不属于当前账号。"))
    }
}

fn connect(path: &Path) -> io::Result<UnixStream> {
    check_socket(path)?;
    let stream = UnixStream::connect(path)?;
    check_peer(&stream)?;
    Ok(stream)
}

#[expect(
    clippy::disallowed_methods,
    reason = "重启自身 attach 终端会话，需保留进程组与 stdio 语义"
)]
fn attach(opts: &Options, path: &Path) -> io::Result<UnixStream> {
    match connect(path) {
        Ok(stream) => return Ok(stream),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) => {}
        Err(error) => return Err(error),
    }
    if opts.attach {
        return Err(io::Error::other("没有同名的常驻终端。"));
    }
    let mut command = Command::new(std::env::current_exe()?);
    command.args(["terminal", "--local-server", "--name", &opts.name]);
    if opts.work {
        command.arg("--work");
    }
    if opts.offline {
        command.arg("--offline");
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
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path.with_extension("lock"))?;
    if !lock.metadata()?.is_file() || lock.try_lock().is_err() {
        return Err(io::Error::other("终端已在运行。"));
    }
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

/// Entry point before CLI runtime setup. Only a real foreground terminal
/// can be attached. The private server never parses text as a prompt.
pub fn run(args: &[String]) -> io::Result<()> {
    if args.iter().any(|s| matches!(s.as_str(), "-h" | "--help")) {
        writeln!(io::stdout().lock(), "{HELP}")?;
        return Ok(());
    }
    let opts = Options::parse(args)?;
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
