#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use kiana_session_core::work_protocol::framing::{FramingParser, encode_frame};
use serde_json::{Value, json};

pub const DEADLINE: Duration = Duration::from_secs(5);
pub const TOKEN: &str = "wp21-test-host-secret-value";

pub fn command(session: &Path) -> Command {
    let work = session.parent().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_kiana-host"));
    child
        .arg("--session")
        .arg(session)
        .current_dir(work)
        .env("HOME", work)
        .env("KIANA_CODING_AGENT_DIR", work.join("agent"))
        .env("KIANA_HOST_TOKEN", TOKEN)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    child
}

pub struct Host {
    child: Child,
    stdout: BufReader<ChildStdout>,
    remaining: Vec<u8>,
}

impl Host {
    pub fn spawn(command: &mut Command) -> Self {
        let mut child = command.spawn().expect("spawn host");
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdout,
            remaining: Vec::new(),
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn send(&mut self, frame: &Value) {
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(encode_frame(frame).unwrap().as_bytes())
            .expect("send frame");
    }

    pub fn hello(&mut self) -> Value {
        self.send(
            &json!({"v": 1, "id": "hello", "method": "hello", "params": {
                "protocol": {"min": 1, "max": 1},
                "client": {"purpose": "test"},
                "token": TOKEN
            }}),
        );
        let reply = self.response("hello", DEADLINE);
        assert_eq!(reply["v"], 1, "{reply}");
        assert_eq!(reply["result"]["protocol"], 1, "{reply}");
        reply
    }

    pub fn shutdown(&mut self) {
        self.send(&json!({"v": 1, "id": "stop", "method": "shutdown", "params": {}}));
    }

    pub fn raw_input(&mut self, bytes: &[u8]) {
        self.child.stdin.as_mut().unwrap().write_all(bytes).unwrap();
    }

    pub fn eof(&mut self) {
        self.child.stdin.take();
    }

    pub fn signal(&self, signal: libc::c_int) {
        // SAFETY: the target is the unreaped child started by this test.
        assert_eq!(unsafe { libc::kill(self.pid().cast_signed(), signal) }, 0);
    }

    pub fn assert_stdout_quiet(&self) {
        assert!(self.stdout.buffer().is_empty());
        assert!(!readable(&self.stdout, Duration::from_millis(150)));
    }

    pub fn response(&mut self, id: &str, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            if self.stdout.buffer().is_empty() {
                assert!(
                    readable(
                        &self.stdout,
                        deadline.saturating_duration_since(Instant::now())
                    ),
                    "timed out waiting for request {id}"
                );
            }
            let mut frame = Vec::new();
            assert_ne!(
                self.stdout.read_until(b'\n', &mut frame).unwrap(),
                0,
                "EOF awaiting {id}"
            );
            let parsed = frames(&frame);
            assert_eq!(parsed.len(), 1, "expected one frame");
            self.remaining.extend_from_slice(&frame);
            let value = parsed.into_iter().next().unwrap();
            if value["id"] == id {
                return value;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {id}");
        }
    }

    pub fn finish(mut self, limit: Duration) -> (ExitStatus, Vec<u8>, String) {
        let start = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("wait for host") {
                break status;
            }
            assert!(
                start.elapsed() < limit,
                "host did not exit within {limit:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        self.stdout.read_to_end(&mut self.remaining).unwrap();
        let mut stderr = String::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        (status, std::mem::take(&mut self.remaining), stderr)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub fn frames(bytes: &[u8]) -> Vec<Value> {
    let mut parser = FramingParser::default();
    let frames = parser
        .push(bytes)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("stdout must contain only JSONL objects");
    parser.finish().expect("stdout frame missing newline");
    assert_eq!(
        frames.len(),
        bytes.iter().filter(|&&byte| byte == b'\n').count(),
        "unexpected blank line"
    );
    frames
}

fn readable(stdout: &BufReader<ChildStdout>, timeout: Duration) -> bool {
    let mut poll = libc::pollfd {
        fd: stdout.get_ref().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: poll points to a valid entry until the call returns.
    let result = unsafe { libc::poll(&mut poll, 1, timeout.as_millis().try_into().unwrap()) };
    assert!(result >= 0, "poll stdout");
    result > 0
}

pub fn assert_no_processes(path: &Path) {
    let pattern = format!("{}.*--session {}", "kiana-host", path.display());
    let found = Command::new("pgrep")
        .args(["-f", "--", &pattern])
        .output()
        .expect("pgrep");
    assert_eq!(found.status.code(), Some(1), "residual process: {found:?}");
}
