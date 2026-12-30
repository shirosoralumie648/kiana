#![cfg(unix)]

use crate::common;

use common::{Daemon, EVENT, RESULT, TempDir};
use kiana_env::bash_session::{
    BashConfig, BashEvent, BashSession, BashSessionError, BashSyntaxError, BashTransport,
};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(10);
const PTY: u32 = 1;

struct Terminal {
    daemon: Daemon,
    next_id: u32,
    output: VecDeque<u8>,
    ended: bool,
}

impl Terminal {
    fn start(dir: &TempDir) -> BashSession<Self> {
        let config = BashConfig::new("bash");
        let env = config
            .environment()
            .into_iter()
            .map(|(name, value)| (name.to_owned(), Value::String(value.to_owned())))
            .collect::<Map<_, _>>();
        let mut daemon = Daemon::start(&[]);
        daemon.handshake();
        daemon.request(
            PTY,
            "pty",
            json!({"cwd": dir.path_str(), "argv": config.argv(), "env": env, "cols": 80, "rows": 24}),
        );
        let transport = Self {
            daemon,
            next_id: PTY + 1,
            output: VecDeque::new(),
            ended: false,
        };
        BashSession::attach(config, transport, TIMEOUT).unwrap()
    }

    fn recv(&mut self, until: Instant) -> io::Result<common::Frame> {
        let remaining = until.saturating_duration_since(Instant::now());
        let frame = self.daemon.recv(remaining).ok_or(io::ErrorKind::TimedOut)?;
        if frame.id == PTY {
            if frame.kind == EVENT && frame.json["kind"] == "output" {
                self.output.extend(&frame.payload);
            } else if frame.kind != EVENT {
                self.ended = true;
            }
        }
        Ok(frame)
    }
}

impl BashTransport for Terminal {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        for bytes in bytes.chunks(1024) {
            let id = self.next_id;
            self.next_id += 1;
            self.daemon
                .request_payload(id, "ptyWrite", json!({"target": PTY}), bytes);
            let until = Instant::now() + TIMEOUT;
            loop {
                let frame = self.recv(until)?;
                if frame.id == id {
                    if frame.kind != RESULT {
                        return Err(io::Error::other(format!(
                            "PTY write failed: {}",
                            frame.json
                        )));
                    }
                    break;
                }
            }
        }
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        let until = Instant::now() + timeout;
        while self.output.is_empty() && !self.ended {
            self.recv(until)?;
        }
        let n = buffer.len().min(self.output.len());
        for (byte, value) in buffer[..n].iter_mut().zip(self.output.drain(..n)) {
            *byte = value;
        }
        Ok(n)
    }
}

#[test]
fn retains_shell_state_across_multiline_commands_and_reports_real_status() {
    let dir = TempDir::with_prefix("kiana-env-rs-bash-state-");
    std::fs::create_dir(dir.join_str("child")).unwrap();
    let mut shell = Terminal::start(&dir);
    let setup = "cd child\nexport SAVED='引号 and spaces'\nf() { printf '%s' \"$SAVED\"; }\nfalse";
    assert_eq!(shell.run(setup, TIMEOUT).unwrap().exit_code, 1);
    let result = shell
        .run(
            "printf '%s:%s:' \"$?\" \"${PWD##*/}\"; f; (exit 27)",
            TIMEOUT,
        )
        .unwrap();
    assert_eq!(result.output, "1:child:引号 and spaces".as_bytes());
    assert_eq!(result.exit_code, 27);

    let heredoc = "cat <<'END'\n$SAVED stays literal\nEND\nprintf %s first\\\nsecond";
    let output = shell.run(heredoc, TIMEOUT).unwrap();
    assert_eq!(
        String::from_utf8(output.output)
            .unwrap()
            .replace("\r\n", "\n"),
        "$SAVED stays literal\nfirstsecond"
    );
    let text = "🎉λ'\\".repeat(2000);
    let large = format!("cat <<'END'\n{text}\nEND");
    let result = shell.run(&large, TIMEOUT).unwrap();
    assert_eq!(
        String::from_utf8(result.output)
            .unwrap()
            .trim_end_matches(['\r', '\n']),
        text
    );
}

#[test]
fn syntax_errors_are_structured_and_have_no_side_effects() {
    let dir = TempDir::with_prefix("kiana-env-rs-bash-syntax-");
    let mut shell = Terminal::start(&dir);
    let error = shell
        .run("touch should-not-exist\nif then", TIMEOUT)
        .unwrap_err();
    let BashSessionError::Syntax(BashSyntaxError {
        exit_code,
        diagnostic,
    }) = error
    else {
        panic!("expected BashSyntaxError, got {error:?}");
    };
    assert_eq!(exit_code, Some(2));
    assert!(!diagnostic.is_empty());
    assert!(!std::path::Path::new(&dir.join_str("should-not-exist")).exists());
    assert_eq!(shell.run("printf ready", TIMEOUT).unwrap().output, b"ready");
}

#[test]
fn accepts_interactive_input_then_interrupts_a_foreground_job() {
    let dir = TempDir::with_prefix("kiana-env-rs-bash-interactive-");
    let mut shell = Terminal::start(&dir);
    shell
        .start("printf 'name? '; read -r name; printf '<%s>' \"$name\"")
        .unwrap();
    assert_eq!(
        shell.expect(b"name? ", TIMEOUT).unwrap(),
        BashEvent::Expected(Vec::new())
    );
    shell.write_input(b"world\n").unwrap();
    assert_eq!(shell.wait(TIMEOUT).unwrap().output, b"<world>");

    shell
        .start("bash -c 'printf running; exec sleep 60'")
        .unwrap();
    shell.expect(b"running", TIMEOUT).unwrap();
    assert_eq!(shell.interrupt(2, TIMEOUT).unwrap().exit_code, 130);
    assert_eq!(
        shell.run("printf resumed", TIMEOUT).unwrap().output,
        b"resumed"
    );
}

#[test]
fn stops_and_kills_an_interrupt_resistant_job_without_killing_an_earlier_job() {
    let dir = TempDir::with_prefix("kiana-env-rs-bash-interrupt-");
    let mut shell = Terminal::start(&dir);
    assert_eq!(
        shell
            .run("sleep 60 & saved_pid=$!", TIMEOUT)
            .unwrap()
            .exit_code,
        0
    );
    shell
        .start("bash -c 'trap \"\" INT; printf \"%s:running\" \"$$\"; exec sleep 60'")
        .unwrap();
    let BashEvent::Expected(pid) = shell.expect(b":running", TIMEOUT).unwrap() else {
        panic!("the foreground job never started");
    };
    let pid: u32 = std::str::from_utf8(&pid).unwrap().parse().unwrap();
    let result = shell.interrupt(2, Duration::from_millis(250)).unwrap();
    assert_eq!(result.exit_code, 128 + libc::SIGTSTP as u8);
    // The killed job is reaped by the interactive shell. Only the earlier background job survives.
    // Bash can miss the job's own SIGCHLD and leave a zombie, which `kill -0` still finds. The
    // subshell sends another one, and Bash then reaps every child that has ended.
    let deadline = Instant::now() + TIMEOUT;
    let still_running = format!("(:); kill -0 {pid} 2>/dev/null");
    while shell.run(&still_running, TIMEOUT).unwrap().exit_code == 0 {
        assert!(Instant::now() < deadline, "foreground job {pid} survived");
        std::thread::sleep(Duration::from_millis(5));
    }
    let result = shell
        .run(
            "kill -0 \"$saved_pid\" && printf survived; kill \"$saved_pid\"",
            TIMEOUT,
        )
        .unwrap();
    assert_eq!(result.exit_code, 0);
    assert!(String::from_utf8_lossy(&result.output).contains("survived"));
}

#[test]
fn remote_session_restores_the_prompt_after_startup_and_keeps_state() {
    let dir = TempDir::with_prefix("kiana-env-rs-bash-remote-state-");
    std::fs::create_dir(dir.join_str("child")).unwrap();
    let startup = dir.join_str("startup's env");
    std::fs::write(&startup, "export INITIAL=hello\nPS1='custom prompt'\n").unwrap();
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    let hello = daemon.call(1, "hello", json!({}));
    assert!(
        hello["features"]
            .as_array()
            .unwrap()
            .contains(&json!("bashSession"))
    );
    let opened = daemon.call(
        2,
        "sessionOpen",
        json!({ "cwd": dir.path_str(), "startupSource": startup }),
    );
    let session_id = opened["sessionId"].as_u64().unwrap();
    assert!(opened["pid"].as_u64().unwrap() > 0);
    daemon.request(
        3,
        "sessionExec",
        json!({
            "sessionId": session_id,
            "command": "cd child; export SAVED=world; f() { printf %s \"$SAVED\"; }; (exit 7)",
        }),
    );
    let reply = daemon.reply(3);
    assert_eq!(reply.kind, RESULT, "{}", reply.json);
    assert_eq!(reply.json["exitCode"], 7);
    daemon.request(
        4,
        "sessionExec",
        json!({
            "sessionId": session_id,
            "command": "printf '%s:%s:%s:' \"$?\" \"${PWD##*/}\" \"$INITIAL\"; f",
        }),
    );
    let (events, reply) = daemon.reply_with_events(4);
    assert_eq!(reply.kind, RESULT, "{}", reply.json);
    let bytes: Vec<_> = events.into_iter().flat_map(|event| event.payload).collect();
    assert_eq!(bytes, b"7:child:hello:world");
    let syntax = daemon.call_error(
        5,
        "sessionExec",
        json!({ "sessionId": session_id, "command": "if then" }),
    );
    assert_eq!(syntax["code"], "bash_syntax");
    assert_eq!(syntax["exitCode"], 2);
    daemon.call(
        6,
        "sessionExec",
        json!({
            "sessionId": session_id,
            "command": "trap 'printf closed > close-marker' EXIT",
        }),
    );
    daemon.call(7, "sessionClose", json!({ "sessionId": session_id }));
    assert_eq!(
        std::fs::read(dir.path().join("child/close-marker")).unwrap(),
        b"closed"
    );
    let error = daemon.call_error(
        8,
        "sessionExec",
        json!({ "sessionId": session_id, "command": "true" }),
    );
    assert_eq!(error["code"], "EBADF");
}

#[test]
fn remote_session_streams_prompts_and_accepts_input_and_interrupts() {
    let dir = TempDir::with_prefix("kiana-env-rs-bash-remote-io-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    let session_id = daemon.call(1, "sessionOpen", json!({ "cwd": dir.path_str() }))["sessionId"]
        .as_u64()
        .unwrap();
    daemon.request(
        2,
        "sessionExec",
        json!({
            "sessionId": session_id,
            "command": "printf 'name? '; read -r name; printf '<%s>' \"$name\"",
        }),
    );
    assert_eq!(daemon.wait_event(2, TIMEOUT).json["kind"], "started");
    let prompt = daemon.wait_event(2, TIMEOUT);
    assert_eq!(prompt.payload, b"name? ");
    let busy = daemon.call_error(
        3,
        "sessionExec",
        json!({ "sessionId": session_id, "command": "false" }),
    );
    assert_eq!(busy["code"], "EBUSY");
    daemon.call_payload(
        4,
        "sessionWrite",
        json!({ "sessionId": session_id }),
        b"Ada\n",
    );
    let (events, reply) = daemon.reply_with_events(2);
    assert_eq!(reply.kind, RESULT, "{}", reply.json);
    let bytes: Vec<_> = events.into_iter().flat_map(|event| event.payload).collect();
    assert_eq!(bytes, b"<Ada>");

    daemon.request(
        5,
        "sessionExec",
        json!({
            "sessionId": session_id,
            "command": "bash -c 'printf running; exec sleep 60'",
        }),
    );
    assert_eq!(daemon.wait_event(5, TIMEOUT).json["kind"], "started");
    assert_eq!(daemon.wait_event(5, TIMEOUT).payload, b"running");
    daemon.call(6, "sessionInterrupt", json!({ "sessionId": session_id }));
    let reply = daemon.reply(5);
    assert_eq!(reply.kind, RESULT, "{}", reply.json);
    assert_eq!(reply.json["exitCode"], 130);
    let resumed = daemon.call(
        7,
        "sessionExec",
        json!({ "sessionId": session_id, "command": "true" }),
    );
    assert_eq!(resumed["exitCode"], 0);
}
