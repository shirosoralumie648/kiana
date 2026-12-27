//! Supervise a single native terminal. Only one writer may be attached.
//! Losing the foreground socket clears its partial input and mouse state,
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
    os::unix::{ffi::OsStrExt, net::UnixListener},
    process::Child,
};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "重启自身作为终端会话 broker，需保留进程组与 stdio 语义"
)]
fn launch(opts: &Options, sz: Winsize) -> io::Result<(File, Process)> {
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
    if opts.offline {
        command.arg("--offline");
    }
    if opts.work {
        command.arg("work");
    } else {
        command.args(["--app", "agent"]);
    }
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

fn greet(mut stream: UnixStream, opts: &Options, busy: bool) -> io::Result<(Attachment, Winsize)> {
    check_peer(&stream)?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut header = [0; 11];
    stream.read_exact(&mut header)?;
    if &header[..2] != b"K1" || header[3..7] != [0; 4] {
        return Err(io::Error::other("无效的终端协商。"));
    }
    if busy || header[2] != u8::from(opts.offline) {
        stream.write_all(if busy { b"B" } else { b"M" })?;
        return Err(io::Error::other("终端不可用。"));
    }
    let dims = decode_size(&header[7..]);
    stream.write_all(b"O")?;
    Ok((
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

fn first(listener: &UnixListener, opts: &Options) -> io::Result<(Attachment, Winsize)> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Ok(first) = greet(stream, opts, false) {
                    return Ok(first);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

pub(super) fn run(listener: UnixListener, opts: &Options) -> io::Result<()> {
    let (first, dims) = first(&listener, opts)?;
    let (mut master, mut process) = launch(opts, dims)?;
    let mut peer = Some(first);
    let mut screen = frames::Frame::default();
    let mut bytes = vec![0u8; MAX_INPUT];
    let mut writes = Vec::new();
    let timeout = Timespec {
        tv_sec: 0,
        tv_nsec: 250_000_000,
    };
    loop {
        let mut interest = PollFlags::IN;
        if !writes.is_empty() {
            interest |= PollFlags::OUT
        }
        let mut fds = vec![
            PollFd::new(&listener, PollFlags::IN),
            PollFd::new(&master, interest),
        ];
        if let Some(client) = &peer
            && writes.len() < MAX_INPUT
        {
            fds.push(PollFd::new(&client.stream, PollFlags::IN));
        }
        match poll(&mut fds, Some(&timeout)) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
        }
        let incoming = fds[0].revents().contains(PollFlags::IN);
        let ready = fds[1].revents();
        let keyboard = fds.get(2).is_some_and(|fd| !fd.revents().is_empty());
        drop(fds);
        if keyboard
            && let Some(client) = &mut peer
            && client.read(&master, &mut writes).is_err()
        {
            peer = None;
        }
        if incoming
            && let Ok((stream, _)) = listener.accept()
            && let Ok((mut client, dims)) = greet(stream, opts, peer.is_some())
            && client.resume(&master, dims, &screen).is_ok()
        {
            peer = Some(client);
        }
        if ready.contains(PollFlags::OUT) && !writes.is_empty() {
            match master.write(&writes) {
                Ok(n) => {
                    writes.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        if ready.contains(PollFlags::IN) {
            match master.read(&mut bytes) {
                Ok(0) => break,
                Ok(n) => {
                    screen.feed(&bytes[..n]);
                    if let Some(client) = &mut peer
                        && client.stream.write_all(&bytes[..n]).is_err()
                    {
                        peer = None;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.raw_os_error() == Some(libc::EIO) => break,
                Err(e) => return Err(e),
            }
        } else if process.0.try_wait()?.is_some() {
            break;
        }
    }
    Ok(())
}
