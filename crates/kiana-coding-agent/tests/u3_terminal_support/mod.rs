use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use kiana_tui::text::strip_terminal_sequences;
use serde_json::json;

pub const BINARY: &str = env!("CARGO_BIN_EXE_kiana");
pub const MODEL: &str = "terminal-fixture";
const BEGIN_FRAME: &str = "\x1b[?2026h";
const END_FRAME: &str = "\x1b[?2026l";
const IO_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Sandbox(tempfile::TempDir);

impl Sandbox {
    pub fn new(provider_url: &str) -> Self {
        let root = tempfile::tempdir().expect("terminal fixture directory");
        fs::create_dir(root.path().join("agent")).expect("agent directory");
        fs::create_dir(root.path().join("project")).expect("project directory");
        let models = json!({
            "providers": {
                "fixture": {
                    "api": "openai-completions",
                    "baseUrl": provider_url,
                    "apiKey": "fixture",
                    "models": [{
                        "id": MODEL,
                        "name": "Terminal Fixture",
                        "contextWindow": 32000,
                        "maxTokens": 1024,
                        "input": ["text"]
                    }]
                }
            }
        });
        fs::write(
            root.path().join("agent/models.json"),
            kiana_json::stringify(&models),
        )
        .expect("fixture model");
        let settings = json!({
            "permissions": {"mode": "default"},
            "showHardwareCursor": true
        });
        fs::write(
            root.path().join("agent/settings.json"),
            kiana_json::stringify(&settings),
        )
        .expect("fixture settings");
        Self(root)
    }

    pub fn project(&self) -> PathBuf {
        self.0.path().join("project")
    }

    pub fn agent_file(&self, name: &str) -> PathBuf {
        self.0.path().join("agent").join(name)
    }

    pub fn command(&self) -> Command {
        let mut cmd = Command::new(BINARY);
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("LANG", "en_US.UTF-8")
            // The shared composer and command waits expect Chinese prompts.
            .env("KIANA_LANG", "zh")
            .env("HOME", self.0.path())
            .env("KIANA_CODING_AGENT_DIR", self.0.path().join("agent"))
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
            )
            .env("KIANA_OFFLINE", "1")
            .env("KIANA_KEEP_ALIVE", "0")
            .env("KIANA_SKIP_VERSION_CHECK", "1")
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .current_dir(self.project());
        cmd
    }

    pub fn interactive(&self) -> Command {
        let mut cmd = self.command();
        cmd.args([
            "--no-session",
            "--approve",
            "--model",
            &format!("fixture/{MODEL}"),
            "--use-theme",
            "dark",
        ]);
        cmd
    }
}

pub fn frames(output: &str) -> impl Iterator<Item = &str> {
    output
        .split(BEGIN_FRAME)
        .skip(1)
        .filter_map(|tail| tail.split_once(END_FRAME).map(|(frame, _)| frame))
}

pub struct Terminal {
    child: Child,
    master: Option<File>,
    pub output: Vec<u8>,
    started: Instant,
}

impl Terminal {
    pub fn spawn(cmd: Command, cols: u16, rows: u16) -> Self {
        Self::spawn_inner(cmd, cols, rows, false)
    }

    pub fn spawn_controlling(cmd: Command, cols: u16, rows: u16) -> Self {
        Self::spawn_inner(cmd, cols, rows, true)
    }

    fn spawn_inner(mut cmd: Command, cols: u16, rows: u16, controlling: bool) -> Self {
        let (mut master, mut slave) = (-1, -1);
        let mut size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: openpty assigns two owned descriptors, with no optional output name.
        let status = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut size,
            )
        };
        assert_eq!(status, 0, "openpty: {}", io::Error::last_os_error());
        // SAFETY: both descriptors came from the successful openpty call.
        let (master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
        for file in [&master, &slave] {
            // SAFETY: fcntl is applied to a valid owned descriptor.
            assert_eq!(
                unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) },
                0
            );
        }
        cmd.stdin(slave.try_clone().expect("PTY stdin"))
            .stdout(slave.try_clone().expect("PTY stdout"))
            .stderr(slave);
        if controlling {
            use std::os::unix::process::CommandExt;
            // SAFETY: the hook runs after the PTY slave is installed as stdin and
            // only calls async-signal-safe setsid/ioctl on that descriptor.
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let started = Instant::now();
        let child = cmd.spawn().expect("start compiled kiana");
        Self {
            child,
            master: Some(master),
            output: Vec::new(),
            started,
        }
    }

    pub fn send(&mut self, keys: &str) {
        self.master
            .as_mut()
            .expect("PTY master open")
            .write_all(keys.as_bytes())
            .expect("PTY input");
    }

    pub fn pump(&mut self, duration: Duration) {
        let deadline = Instant::now() + duration;
        while self.read_until(deadline) {}
    }

    pub fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    pub fn signal(&self, signal: i32) {
        // SAFETY: pid belongs to the child process owned by this terminal.
        let status = unsafe { libc::kill(self.pid(), signal) };
        assert_eq!(
            status,
            0,
            "kill({}, {signal}): {}",
            self.pid(),
            io::Error::last_os_error()
        );
    }

    pub fn close_master(&mut self) {
        self.master = None;
    }

    pub fn wait_exit(&mut self, timeout: Duration) -> std::process::ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().expect("check kiana exit") {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "kiana did not exit in {timeout:?}; recent output: {:?}",
                String::from_utf8_lossy(&self.output[self.output.len().saturating_sub(4096)..])
            );
            if self.master.is_some() {
                self.pump(Duration::from_millis(20));
            } else {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// Pick an option on the approval card, then confirm it. The card ignores keys for the first
    /// 400ms, and keys typed within 700ms of the last message still go to the input box.
    pub fn choose(&mut self, option: &str, label: &str) {
        std::thread::sleep(Duration::from_millis(1000));
        self.send(option);
        self.wait_for_text(&format!("› {label}"));
        self.send("\r");
    }

    pub fn wait_for(&mut self, label: &str, predicate: impl Fn(&str) -> bool) -> Instant {
        let deadline = Instant::now() + IO_TIMEOUT;
        while !predicate(&String::from_utf8_lossy(&self.output)) {
            if !self.read_until(deadline) {
                panic!(
                    "PTY did not show {label:?}; recent output: {:?}",
                    String::from_utf8_lossy(&self.output[self.output.len().saturating_sub(8192)..])
                );
            }
        }
        Instant::now()
    }

    pub fn wait_for_text(&mut self, text: &str) {
        self.wait_for(text, |output| {
            strip_terminal_sequences(output).contains(text)
        });
    }

    fn read_until(&mut self, deadline: Instant) -> bool {
        let (mut master, output) = match self.master.as_ref() {
            Some(master) => (master, &mut self.output),
            None => return false,
        };
        let mut descriptor = libc::pollfd {
            fd: master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let mut chunk = [0; 8192];
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            let millis = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
            // SAFETY: descriptor references a single initialized pollfd.
            let ready = unsafe { libc::poll(&mut descriptor, 1, millis) };
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                panic!("poll PTY: {error}");
            }
            if ready == 0 {
                return false;
            }
            match master.read(&mut chunk) {
                Ok(0) => return false,
                Ok(count) => {
                    output.extend_from_slice(&chunk[..count]);
                    return true;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                // Linux reports EIO after the PTY peer disappears.
                Err(error) if error.raw_os_error() == Some(libc::EIO) => return false,
                Err(error) => panic!("read PTY: {error}"),
            }
        }
        false
    }

    pub fn first_frame(&mut self) -> Duration {
        let received = self.wait_for("first complete composer frame", |output| {
            frames(output).any(|frame| frame.contains(MODEL) && frame.contains("描述任务或提问"))
        });
        received.duration_since(self.started)
    }

    pub fn submit(&mut self, text: &str) {
        self.output.clear();
        self.send(text);
        self.wait_for_text(text);
        // A newline in the same keystroke burst is part of an unbracketed paste.
        std::thread::sleep(Duration::from_millis(15));
        self.send("\r");
    }

    pub fn quit(mut self) {
        self.send("\x1b[200~/quit\x1b[201~\r");
        let deadline = Instant::now() + IO_TIMEOUT;
        while self.read_until(deadline) {}
        loop {
            if let Some(status) = self.child.try_wait().expect("check kiana exit") {
                assert!(status.success(), "{status}");
                return;
            }
            assert!(Instant::now() < deadline, "kiana did not exit after /quit");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
