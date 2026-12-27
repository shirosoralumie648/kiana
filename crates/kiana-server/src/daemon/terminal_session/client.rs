//! The foreground process owns only this terminal attachment. Restoring
//! its raw mode or losing SSH must not send an abort to the running agent.
use super::*;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use termios::{OptionalActions, Termios};

struct Foreground(Termios);
impl Foreground {
    fn start() -> io::Result<Self> {
        let original = termios::tcgetattr(io::stdin())?;
        let mut raw = original.clone();
        raw.make_raw();
        termios::tcsetattr(io::stdin(), OptionalActions::Now, &raw)?;
        Ok(Self(original))
    }
}
impl Drop for Foreground {
    fn drop(&mut self) {
        if let Err(error) = termios::tcsetattr(io::stdin(), OptionalActions::Now, &self.0) {
            crate::logging::stderr_line(format_args!("终端会话：恢复终端模式失败：{error}"));
        }
        if let Err(error) = io::stdout().write_all(
            b"\x1b[?2026l\x1b[?1006l\x1b[?1000l\x1b[?2004l\x1b[>4;0m\x1b[?25h\x1b[0m\x1b[?1049l",
        ) {
            crate::logging::stderr_line(format_args!("终端会话：恢复终端显示失败：{error}"));
        }
        if let Err(error) = io::stdout().flush() {
            crate::logging::stderr_line(format_args!("终端会话：刷新终端输出失败：{error}"));
        }
    }
}

fn resize(stream: &mut UnixStream, sz: Winsize) -> io::Result<()> {
    stream.write_all(&0u32.to_be_bytes())?;
    stream.write_all(&sz.ws_row.to_be_bytes())?;
    stream.write_all(&sz.ws_col.to_be_bytes())
}
pub(super) fn run(mut stream: UnixStream, opts: &Options) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(4)))?;
    stream.set_write_timeout(Some(Duration::from_secs(4)))?;
    stream.write_all(b"K1")?;
    stream.write_all(&[u8::from(opts.offline)])?;
    let mut dims = size()?;
    resize(&mut stream, dims)?;
    let mut ack = [0];
    stream.read_exact(&mut ack)?;
    match ack[0] {
        b'O' => {}
        b'B' => {
            return Err(io::Error::other(
                "此终端已连接另一客户端，请先在那里按 Ctrl+] 分离。",
            ));
        }
        b'M' => {
            return Err(io::Error::other(
                "同名终端的离线模式不同，请核对 --offline。",
            ));
        }
        _ => return Err(io::Error::other("终端握手失败。")),
    }
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    let _guard = Foreground::start()?;
    let signals = SignalWatch::install();
    let input = io::stdin();
    let mut output = io::stdout().lock();
    let mut bytes = vec![0; MAX_INPUT];
    let tick = Timespec {
        tv_sec: 0,
        tv_nsec: 100_000_000,
    };
    loop {
        let mut fds = vec![
            PollFd::new(&input, PollFlags::IN),
            PollFd::new(&stream, PollFlags::IN),
        ];
        for fd in signals.fds() {
            fds.push(PollFd::new(fd, PollFlags::IN));
        }
        match poll(&mut fds, Some(&tick)) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
        }
        let tty_ready = !fds[0].revents().is_empty();
        let stream_ready = !fds[1].revents().is_empty();
        let signal_ready = fds[2..].iter().any(|fd| !fd.revents().is_empty());
        drop(fds);
        if signal_ready {
            return Ok(());
        }
        if stream_ready {
            let n = stream.read(&mut bytes)?;
            if n == 0 {
                return Ok(());
            }
            output.write_all(&bytes[..n])?;
            output.flush()?;
        }
        if tty_ready {
            let n = input.lock().read(&mut bytes)?;
            if n == 0 || bytes[..n] == [0x1d] {
                return Ok(());
            }
            stream.write_all(&(n as u32).to_be_bytes())?;
            stream.write_all(&bytes[..n])?;
        }
        let next = size()?;
        if dims != next {
            resize(&mut stream, next)?;
            dims = next;
        }
    }
}
