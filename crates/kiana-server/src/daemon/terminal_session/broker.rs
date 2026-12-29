//! Supervise a single native terminal. Only one writer may be attached.
//! Losing the foreground socket drops its decoded-but-unwritten input (the
//! client restores its own terminal modes, including mouse, on the way out),
//! while the PTY keeps draining even if nobody is connected.
use super::*;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    io::{FdFlags, fcntl_setfd},
    pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt},
};
use std::{
    ffi::OsStr,
    fs::File,
    os::unix::{ffi::OsStrExt, net::UnixListener, process::CommandExt},
    process::Child,
};

struct Process(Child);
impl Process {
    fn group_alive(pid: i32) -> bool {
        // SAFETY: signal 0 only asks whether the process group exists.
        unsafe { libc::kill(-pid, 0) == 0 }
    }
    /// 直接子进程可能自己改了进程组，所以除了 -pid 进程组，也直接发给子进程 pid。
    fn signal(pid: i32, signal: i32) {
        for target in [pid, -pid] {
            // SAFETY: kill is a plain syscall with no pointer arguments.
            if unsafe { libc::kill(target, signal) } != 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    crate::logging::stderr_line(format_args!(
                        "终端会话：向 {target} 发信号 {signal} 失败：{error}"
                    ));
                }
            }
        }
    }
    fn terminate(&mut self) {
        let Ok(pid) = i32::try_from(self.0.id()) else {
            return;
        };
        let mut exited = match self.0.try_wait() {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(error) => {
                crate::logging::stderr_line(format_args!("终端会话：检查子进程状态失败：{error}"));
                false
            }
        };
        if exited && !Self::group_alive(pid) {
            return;
        }
        Self::signal(pid, libc::SIGTERM);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if !exited {
                match self.0.try_wait() {
                    Ok(Some(_)) => exited = true,
                    Ok(None) => {}
                    Err(error) => {
                        crate::logging::stderr_line(format_args!(
                            "终端会话：等待子进程退出失败：{error}"
                        ));
                        break;
                    }
                }
            }
            if exited && !Self::group_alive(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Self::signal(pid, libc::SIGKILL);
        // 有界等待，并确认子进程真的被回收、整个进程组真的消失，避免无界 wait()。
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if !exited {
                match self.0.try_wait() {
                    Ok(Some(_)) => exited = true,
                    Ok(None) => {}
                    Err(error) => {
                        crate::logging::stderr_line(format_args!(
                            "终端会话：等待子进程退出失败：{error}"
                        ));
                        break;
                    }
                }
            }
            if exited && !Self::group_alive(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        crate::logging::stderr_line(format_args!(
            "终端会话：进程组 {pid} 在 SIGKILL 后仍未消失。"
        ));
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "重启自身作为终端会话 broker，需保留进程组与 stdio 语义"
)]
fn launch(opts: &Options, sz: Winsize, status: &Path) -> io::Result<(File, Process)> {
    let fd = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
    fcntl_setfd(&fd, FdFlags::CLOEXEC)?;
    grantpt(&fd)?;
    unlockpt(&fd)?;
    let path = ptsname(&fd, Vec::new())?;
    let tty = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(OsStr::from_bytes(path.to_bytes()))?;
    termios::tcsetwinsize(&tty, sz)?;
    fcntl_setfl(&fd, fcntl_getfl(&fd)? | OFlags::NONBLOCK)?;
    let mut command = Command::new(std::env::current_exe()?);
    match &opts.inner {
        Some(inner) => {
            let has = |flag: &str| {
                inner
                    .iter()
                    .take_while(|arg| arg.as_str() != "--")
                    .any(|arg| arg.as_str() == flag)
            };
            if opts.offline && !has("--offline") {
                command.arg("--offline");
            }
            if opts.work && !has("work") {
                command.arg("work");
            }
            command.args(inner);
        }
        None => {
            if opts.offline {
                command.arg("--offline");
            }
            if opts.work {
                command.arg("work");
            } else {
                command.args(["--app", "agent"]);
            }
        }
    }
    command.env("KIANA_TERMINAL_CHILD", "1");
    command.env("KIANA_TERMINAL_SESSION", &opts.name);
    command.env("KIANA_TERMINAL_STATUS", status);
    command.process_group(0);
    let child = command
        .stdin(tty.try_clone()?)
        .stdout(tty.try_clone()?)
        .stderr(tty)
        .spawn()?;
    Ok((File::from(fd), Process(child)))
}

struct Attachment {
    stream: UnixStream,
    input: Vec<u8>,
}

enum Incoming {
    Client(Attachment, Winsize),
    Detach,
    Stop,
    Probe,
}

fn greet(mut stream: UnixStream, opts: &Options, busy: bool) -> io::Result<Incoming> {
    check_peer(&stream)?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut tag = [0u8; 2];
    stream.read_exact(&mut tag)?;
    if &tag == b"K2" {
        let mut op = [0u8; 1];
        stream.read_exact(&mut op)?;
        let incoming = match op[0] {
            b'P' => Incoming::Probe,
            b'D' => Incoming::Detach,
            b'S' => Incoming::Stop,
            _ => return Err(io::Error::other("无效的终端控制请求。")),
        };
        stream.write_all(b"O")?;
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        return Ok(incoming);
    }
    if &tag != b"K1" {
        return Err(io::Error::other("无效的终端协商。"));
    }
    let mut rest = [0u8; 9];
    stream.read_exact(&mut rest)?;
    if rest[1..5] != [0; 4] {
        return Err(io::Error::other("无效的终端协商。"));
    }
    if busy || rest[0] != u8::from(opts.offline) {
        stream.write_all(if busy { b"B" } else { b"M" })?;
        return Err(io::Error::other("终端不可用。"));
    }
    let dims = decode_size(&rest[5..]);
    stream.write_all(b"O")?;
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    Ok(Incoming::Client(
        Attachment {
            stream,
            input: vec![],
        },
        dims,
    ))
}

impl Attachment {
    fn resume(&mut self, master: &File, dims: Winsize, screen: &frames::Frame) -> io::Result<()> {
        termios::tcsetwinsize(master, dims)?;
        self.stream
            .write_all(b"\x1b[?1049h\x1b[?2004h\x1b[2J\x1b[H")?;
        if std::env::var("KIANA_TUI_MOUSE").as_deref() != Ok("0") {
            self.stream.write_all(b"\x1b[?1000h\x1b[?1006h")?;
        }
        self.stream.write_all(&screen.latest)
    }

    fn read(&mut self, master: &File, out: &mut Vec<u8>) -> io::Result<()> {
        let mut data = [0u8; 16384];
        let n = self.stream.read(&mut data)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.input.extend_from_slice(&data[..n]);
        let mut pending = self.input.as_slice();
        while let Some(len) = pending.get(..4) {
            let len = u32::from_be_bytes(len.try_into().expect("four bytes")) as usize;
            if len > MAX_INPUT {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let end = if len == 0 { 8 } else { 4 + len };
            let Some(payload) = pending.get(4..end) else {
                break;
            };
            if len == 0 {
                termios::tcsetwinsize(master, decode_size(payload))?
            } else {
                out.extend_from_slice(payload)
            }
            pending = &pending[end..];
        }
        let used = self.input.len() - pending.len();
        self.input.drain(..used);
        Ok(())
    }
}

fn first(
    listener: &UnixListener,
    opts: &Options,
    signals: &SignalWatch,
) -> io::Result<(Attachment, Winsize)> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        match listener.accept() {
            Ok((stream, _)) => match greet(stream, opts, false) {
                Ok(Incoming::Client(first, dims)) => return Ok((first, dims)),
                Ok(Incoming::Stop) => {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "收到停止请求。"));
                }
                Ok(Incoming::Detach | Incoming::Probe) | Err(_) => {}
            },
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if signals.pending() {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "收到退出信号。"));
                }
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

struct Session {
    listener: UnixListener,
    master: File,
    process: Process,
    status_path: PathBuf,
    peer: Option<Attachment>,
    screen: frames::Frame,
    bytes: Vec<u8>,
    writes: Vec<u8>,
    touched: u64,
    expiry: Option<super::lifecycle::DetachedExpiry>,
}

impl Session {
    /// 前台 socket 丢了：已经解码但还没写进 PTY 的输入一起丢掉。
    fn drop_peer(&mut self) {
        self.peer = None;
        self.writes.clear();
        super::touch_meta(&self.status_path, |m| m.attached = false);
    }

    /// 处理一轮 poll：返回 Ok(true) 继续，Ok(false) 正常结束。
    fn turn(
        &mut self,
        opts: &Options,
        signals: &SignalWatch,
        timeout: &Timespec,
    ) -> io::Result<bool> {
        let mut interest = PollFlags::IN;
        if !self.writes.is_empty() {
            interest |= PollFlags::OUT
        }
        let mut fds = vec![
            PollFd::new(&self.listener, PollFlags::IN),
            PollFd::new(&self.master, interest),
        ];
        let has_client = self.peer.is_some() && self.writes.len() < MAX_INPUT;
        if has_client && let Some(client) = &self.peer {
            fds.push(PollFd::new(&client.stream, PollFlags::IN));
        }
        let signal_base = fds.len();
        for fd in signals.fds() {
            fds.push(PollFd::new(fd, PollFlags::IN));
        }
        match poll(&mut fds, Some(timeout)) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => return Ok(true),
            Err(e) => return Err(e.into()),
        }
        let incoming = fds[0].revents().contains(PollFlags::IN);
        let ready = fds[1].revents();
        let keyboard = has_client && !fds[2].revents().is_empty();
        let signal_ready = fds[signal_base..].iter().any(|fd| !fd.revents().is_empty());
        drop(fds);
        if signal_ready {
            return Ok(false);
        }
        if keyboard && let Some(client) = &mut self.peer {
            let lost = client.read(&self.master, &mut self.writes).is_err();
            if lost {
                self.drop_peer();
            } else if !self.writes.is_empty() && meta::now() > self.touched {
                let now = meta::now();
                self.touched = now;
                super::touch_meta(&self.status_path, |m| m.last_activity = now);
            }
        }
        if incoming && let Ok((stream, _)) = self.listener.accept() {
            match greet(stream, opts, self.peer.is_some()) {
                Ok(Incoming::Client(mut client, dims)) => {
                    if client.resume(&self.master, dims, &self.screen).is_ok() {
                        self.peer = Some(client);
                        if let Some(expiry) = &mut self.expiry {
                            expiry.reset();
                        }
                        super::touch_meta(&self.status_path, |m| m.attached = true);
                    }
                }
                Ok(Incoming::Detach) => self.drop_peer(),
                Ok(Incoming::Stop) => return Ok(false),
                Ok(Incoming::Probe) | Err(_) => {}
            }
        }
        if ready.contains(PollFlags::OUT) && !self.writes.is_empty() {
            match self.master.write(&self.writes) {
                Ok(n) => {
                    self.writes.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        if ready.contains(PollFlags::IN) {
            match self.master.read(&mut self.bytes) {
                Ok(0) => return Ok(false),
                Ok(n) => {
                    self.screen.feed(&self.bytes[..n]);
                    if let Some(client) = &mut self.peer
                        && client.stream.write_all(&self.bytes[..n]).is_err()
                    {
                        self.drop_peer();
                    }
                    if meta::now() > self.touched {
                        let now = meta::now();
                        self.touched = now;
                        super::touch_meta(&self.status_path, |m| m.last_activity = now);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.raw_os_error() == Some(libc::EIO) => return Ok(false),
                Err(e) => return Err(e),
            }
        } else {
            match self.process.0.try_wait() {
                Ok(Some(_)) => return Ok(false),
                Ok(None) => {}
                Err(e) => return Err(e),
            }
        }
        if self.peer.is_none()
            && let Some(expiry) = &mut self.expiry
        {
            let status = meta::read(&self.status_path);
            if expiry.expired(
                status.as_ref().map_or("", |meta| &meta.status),
                Instant::now(),
            ) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

pub(super) fn run(listener: UnixListener, opts: &Options) -> io::Result<()> {
    let signals = SignalWatch::install();
    let status_path = super::meta_path(&opts.name)?;
    let (first, dims) = match first(&listener, opts, &signals) {
        Ok(found) => found,
        Err(error) => {
            meta::remove(&status_path);
            return Err(error);
        }
    };
    let started = meta::now();
    let initial = meta::Meta {
        name: opts.name.clone(),
        project: opts.project.clone(),
        cwd: opts.cwd.clone(),
        broker_pid: std::process::id(),
        child_pid: 0,
        started_at: started,
        last_activity: started,
        attached: true,
        offline: opts.offline,
        work: opts.work,
        status: "starting".into(),
        minutes: 0,
        title: String::new(),
    };
    if let Err(error) = meta::write(&status_path, &initial) {
        meta::remove(&status_path);
        return Err(error);
    }
    let (master, mut process) = match launch(opts, dims, &status_path) {
        Ok(launched) => launched,
        Err(error) => {
            meta::remove(&status_path);
            return Err(error);
        }
    };
    let child_pid = process.0.id();
    if let Err(error) = meta::update(&status_path, |current| {
        current.child_pid = child_pid;
        true
    }) {
        process.terminate();
        meta::remove(&status_path);
        return Err(error);
    }
    let timeout = Timespec {
        tv_sec: 0,
        tv_nsec: 250_000_000,
    };
    let mut session = Session {
        listener,
        master,
        process,
        status_path,
        peer: Some(first),
        screen: frames::Frame::default(),
        bytes: vec![0u8; MAX_INPUT],
        writes: Vec::new(),
        touched: started,
        expiry: opts
            .inner
            .as_ref()
            .map(|_| super::lifecycle::DetachedExpiry::from_env()),
    };
    let mut result: io::Result<()> = Ok(());
    loop {
        match session.turn(opts, &signals, &timeout) {
            Ok(true) => {}
            Ok(false) => break,
            Err(error) => {
                result = Err(error);
                break;
            }
        }
    }
    session.process.terminate();
    meta::remove(&session.status_path);
    result
}
