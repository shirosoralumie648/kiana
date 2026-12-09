//! Ordered input and process control requests handled by the frame reader.

use crate::errors::Failure;
use crate::exec::{self, Signal};
use crate::frame::{ERROR, Frame, RESULT};
use crate::{Server, pty};

pub(super) fn request(server: &Server, request: Frame) {
    let op = request.json["op"].as_str().unwrap_or_default();
    let id = request.id;
    let result = if server.control(id).is_some() {
        Err(Failure::new(
            "EBUSY",
            format!("Duplicate active request id {id}"),
        ))
    } else if op == "resume" {
        crate::dispatch::resume_from_seq(&request.json)
            .and_then(|after| server.output.resume(id, after))
            .map(|()| None)
    } else {
        inline(server, request).map(Some)
    };
    match result {
        Ok(Some(json)) => server.output.control(Frame::new(RESULT, id, json)),
        Ok(None) => {}
        Err(failure) => server
            .output
            .control(Frame::new(ERROR, id, failure.to_json())),
    }
}

pub(super) fn cancel(server: &Server, request: Frame) {
    if let Some(control) = server.control(request.id) {
        match request.json["mode"].as_str() {
            Some("signal") => {
                if let Some(name) = request.json["signal"].as_str()
                    && let Ok(signal) = Signal::from_name(name)
                {
                    let _ = control.signal(signal);
                }
            }
            mode => {
                if let Ok(grace) = exec::grace_period(&request.json) {
                    control.cancel_request(mode == Some("kill"), grace);
                }
            }
        }
    }
}

fn inline(server: &Server, request: Frame) -> Result<serde_json::Value, Failure> {
    let json = &request.json;
    let target_control = || {
        let id = crate::dispatch::target(json)?;
        server
            .control(id)
            .ok_or_else(|| Failure::new("EBADF", "unknown active request target"))
    };
    match json["op"].as_str().unwrap_or_default() {
        "ptyWrite" => pty::write(&server.terminals, json, request.payload),
        "ptyResize" => pty::resize(&server.terminals, json),
        "ptyForeground" => pty::foreground(&server.terminals, json),
        "execWrite" => {
            target_control()?.write_stdin(request.payload, crate::dispatch::flag(json, "eof"))?;
            Ok(serde_json::json!({}))
        }
        "signal" => {
            let signal = Signal::from_name(crate::dispatch::field(json, "signal")?)?;
            target_control()?.signal(signal)?;
            Ok(serde_json::json!({}))
        }
        #[cfg(unix)]
        "sessionWrite" => server.bash_sessions.write(json, &request.payload),
        #[cfg(unix)]
        "sessionInterrupt" => server.bash_sessions.interrupt(json),
        _ => Err(Failure::new(
            "ENOTSUP",
            "operation unsupported on this host",
        )),
    }
}
