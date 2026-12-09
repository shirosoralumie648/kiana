//! Process requests and daemon introspection.

use super::{MAX_HANDLES, PROTOCOL, resume_from_seq, target};
use crate::errors::Failure;
use crate::exec::{self, Control};
use crate::{Server, VERSION, pty, sys, watch};
use serde_json::{Value, json};
use std::env;

/// Additive protocol capabilities, with platform-specific entries gated by support.
pub(crate) const FEATURES: &[&str] = &[
    "listFiles",
    "status",
    "lstatBatch",
    "copy",
    "loginShell",
    "ptyReplay",
    "execStdin",
    "processSignal",
    "spillTruncation",
    #[cfg(unix)]
    "detachResume",
    #[cfg(unix)]
    "bashSession",
];
impl Server {
    pub(super) fn info(&self, op: &str) -> Value {
        match op {
            // `hello` 报告协议版本、平台、路径和可选功能。
            "hello" => json!({
                "protocol": PROTOCOL,
                "version": VERSION,
                "os": env::consts::OS,
                "arch": env::consts::ARCH,
                "home": sys::home(),
                "separator": sys::PATH_SEPARATOR,
                "tmpdir": self.tmpdir,
                "cwd": sys::cwd(),
                "driveCwds": sys::drive_cwds(),
                "pid": std::process::id(),
                "features": FEATURES,
                "shell": sys::default_shell(),
                "loginShell": sys::login_shell(),
                "resumeSession": self.resume_session,
                "silenceTimeoutMs": self.silence_ms,
                "keepaliveGraceMs": self.keepalive_grace_ms,
            }),
            _ => json!({
                "uptimeMs": self.started.elapsed().as_millis() as u64,
                "pid": std::process::id(),
                "activeRequests": self.controls.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner).len(),
                "maxActiveRequests": crate::session_loop::MAX_ACTIVE_REQUESTS,
                "openHandles": self.handles.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner).len(),
                "maxHandles": MAX_HANDLES,
                "activeProcesses": self.groups.status(),
                "ptyInputBytes": self.terminals.input_bytes(),
            }),
        }
    }

    pub(super) fn process(
        &self,
        id: u32,
        op: &str,
        json: &Value,
        control: &Control,
    ) -> Result<(Value, Vec<u8>), Failure> {
        let plain = |result: Result<Value, Failure>| result.map(|value| (value, Vec::new()));
        match op {
            // 三个长任务：在调用线程上阻塞到请求结束，过程中产生的事件直接投递到 output；
            // `id` 用于给这些事件帧标记所属请求。
            "exec" => plain(exec::run(
                id,
                exec::ExecRequest::from_json(json)?,
                &self.tmpdir,
                &self.output,
                control,
                &self.groups,
            )),
            "watch" => plain(watch::run(id, json, &self.output, control)),
            "pty" => plain(pty::run(
                id,
                pty::PtyRequest::from_json(json)?,
                &self.output,
                control,
                &self.groups,
                &self.terminals,
            )),
            "ptyReplay" => self
                .output
                .pty_replay(target(json)?, resume_from_seq(json)?),
            #[cfg(unix)]
            "sessionOpen" => {
                plain(
                    self.bash_sessions
                        .open(id, json, &self.groups, &self.terminals, control),
                )
            }
            #[cfg(unix)]
            "sessionExec" => plain(self.bash_sessions.exec(id, json, &self.output, control)),
            #[cfg(unix)]
            "sessionClose" => plain(self.bash_sessions.close(json)),
            _ => Err(Failure::new(
                "ENOTSUP",
                "operation unsupported on this host",
            )),
        }
    }
}
