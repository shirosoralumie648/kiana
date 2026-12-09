use super::process::{RunningProcess, aborted_failure, command_context, start};
use super::spill::{Spill, SpillLimits};
use super::{Control, ExecRequest, ExitDrain, Groups, Message, PROCESS_POLL, Termination};
use crate::decode::StreamDecoder;
use crate::errors::Failure;
use crate::frame::{EVENT, Frame, MAX_PAYLOAD};
use crate::output::Output;
use crate::sys;
use crate::window::{Pending, Skipped, Window};
use serde_json::{Value, json};
use std::process::ExitStatus;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

/// How often a delivery waiting for the link to drain looks again.
const UNSENT_POLL: Duration = Duration::from_millis(20);

/// Run one command and stream its output events until it settles.
///
/// The deadline continues to apply after the child exits. Close its pipes
/// after EOF, an idle interval or the absolute drain deadline. Release the
/// process identity before flushing any buffered window output.
pub fn run(
    id: u32,
    mut request: ExecRequest,
    tmpdir: &str,
    output: &Arc<Output>,
    control: &Control,
    groups: &Groups,
) -> Result<Value, Failure> {
    let process = start(id, &request, output, control, groups)?;
    let exited = process.exited.clone();
    let deadline = process.deadline;
    let delivery_expired = || {
        control.is_cancelled()
            || deadline.is_some_and(|deadline| Instant::now() >= deadline)
            || exited.drain_expired()
    };
    let mut output = CommandOutput::new(
        id,
        tmpdir,
        output,
        request.spill.take(),
        request.window,
        &delivery_expired,
    );
    let outcome = receive_messages(&process, control, &mut output, request.grace);
    if outcome.status.as_ref().is_none_or(Result::is_err) {
        process.group.kill();
    }
    process.finish();
    output.flush();
    outcome.settle(&request, output.spill.as_ref())
}

struct CommandOutput<'a> {
    id: u32,
    tmpdir: &'a str,
    output: &'a Output,
    delivery_expired: &'a dyn Fn() -> bool,
    unsent: Arc<AtomicUsize>,
    pending: Option<Pending>,
    spill: Option<Spill>,
    decoders: [StreamDecoder; 2],
}

impl<'a> CommandOutput<'a> {
    fn new(
        id: u32,
        tmpdir: &'a str,
        output: &'a Output,
        spill_limits: Option<SpillLimits>,
        window: Option<Window>,
        delivery_expired: &'a dyn Fn() -> bool,
    ) -> Self {
        // 每条流一个解码器：跨块的多字节字符状态互不影响，且各自丢弃流开头的 BOM。
        let decoders = [StreamDecoder::new(), StreamDecoder::new()];
        // spill 状态只在请求同时给出两个阈值时创建。
        let spill = spill_limits.map(Spill::new);
        // 有窗口时输出先进入 `Pending` 合并、裁剪；无窗口时 `emit` 直接 bulk 发送。
        let pending = window.map(Pending::new);
        // 窗口投递的“未写完帧”计数：归零才投递下一批，避免慢链路堆积输出。
        let unsent = Arc::new(AtomicUsize::new(0));
        Self {
            id,
            tmpdir,
            output,
            delivery_expired,
            unsent,
            pending,
            spill,
            decoders,
        }
    }

    fn decode(&mut self, stream: usize, bytes: &[u8], end: bool) {
        let text = self.decoders[stream].decode(bytes, end);
        // 流编号到协议字段的映射；下标与 `Message::Data` / `Eof` 携带的编号一致。
        let names = ["stdout", "stderr"];
        if text.is_empty() {
            return;
        }
        match &mut self.pending {
            Some(pending) => pending.push(names[stream], text),
            None => self.output.bulk_with_abort(
                output_frame(self.id, names[stream], text, None),
                None,
                self.delivery_expired,
            ),
        }
    }

    fn flush(&mut self) {
        // 冲刷解码器中可能残留的不完整 UTF-8 序列（变成 U+FFFD），再投递窗口里最后的内容。
        self.decode(0, &[], true);
        self.decode(1, &[], true);
        if let Some(pending) = &mut self.pending
            && !pending.is_empty()
        {
            deliver(
                self.id,
                self.output,
                &self.unsent,
                pending,
                self.delivery_expired,
            );
        }
    }
}

struct Outcome {
    status: Option<Result<ExitStatus, String>>,
    timed_out: bool,
    aborted: bool,
}

fn receive_messages(
    process: &RunningProcess,
    control: &Control,
    output: &mut CommandOutput<'_>,
    grace: Option<Duration>,
) -> Outcome {
    let mut ended = [false, false];
    let mut status = None;
    let mut drain: Option<ExitDrain> = None;
    let mut timed_out = false;
    let mut aborted = false;
    let mut termination = Termination::new(grace);
    loop {
        let now = Instant::now();
        // Deadlines still apply while the last output is draining.
        timed_out |= process.deadline.is_some_and(|deadline| now >= deadline);
        aborted |= control.aborted.load(Ordering::SeqCst);
        termination.update(&process.group, control, timed_out, now);

        if status.is_none()
            && let Some((at, observation)) = process.exited.get()
        {
            if observation.is_ok() {
                drain = Some(ExitDrain::new(at));
            }
            status = Some(observation);
        }
        if status.as_ref().is_some_and(Result::is_err) || (status.is_some() && ended == [true; 2]) {
            break;
        }

        let mut wait = PROCESS_POLL;
        if let Some(drain) = &drain {
            let remaining = drain.remaining(now);
            if remaining.is_zero() {
                break;
            }
            wait = wait.min(remaining);
        }
        if let Some(deadline) = process.deadline.filter(|_| !timed_out) {
            wait = wait.min(deadline.saturating_duration_since(now));
        }
        if let Some(remaining) = termination.remaining(&process.group, now) {
            wait = wait.min(remaining);
        }
        wait = wait.min(maybe_deliver(output, now));

        match process.receiver.recv_timeout(wait) {
            Ok(Message::Data(stream, bytes)) => {
                if let Some(spill) = &mut output.spill {
                    spill.push(&bytes, output.tmpdir);
                }
                output.decode(stream, &bytes, false);
                if let Some(drain) = &mut drain {
                    drain.touch();
                }
            }
            Ok(Message::Eof(stream)) => ended[stream] = true,
            Ok(Message::Wake | Message::Cancel | Message::Kill)
            | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Outcome {
        status,
        timed_out,
        aborted,
    }
}

fn maybe_deliver(output: &mut CommandOutput<'_>, now: Instant) -> Duration {
    let Some(pending) = output
        .pending
        .as_mut()
        .filter(|pending| !pending.is_empty())
    else {
        return PROCESS_POLL;
    };
    if output.unsent.load(Ordering::SeqCst) > 0 {
        return UNSENT_POLL;
    }
    if now >= pending.next_send() {
        deliver(
            output.id,
            output.output,
            &output.unsent,
            pending,
            output.delivery_expired,
        );
        return PROCESS_POLL;
    }
    pending.next_send().saturating_duration_since(now)
}

impl Outcome {
    fn settle(self, request: &ExecRequest, spill: Option<&Spill>) -> Result<Value, Failure> {
        let Self {
            status,
            timed_out,
            aborted,
        } = self;
        let metadata = spill.map(Spill::metadata);
        let with_spill = |failure: Failure| match &metadata {
            Some(fields) => failure.extra(fields.clone()),
            None => failure,
        };
        // 结果优先级：超时 > abort > wait 失败 > 退出码。
        // 超时与 abort 在 spill 已建立时附带 spillPath，便于客户端定位完整输出。
        if timed_out {
            let timeout = request.timeout.expect("a deadline requires a timeout");
            let timeout_ms = timeout.as_nanos() as f64 / 1_000_000.0;
            return Err(with_spill(Failure::new(
                "timeout",
                format!(
                    "Command {} timed out after {timeout_ms} ms. Check the command's output and increase timeoutMs if it needs more time.",
                    command_context(request)
                ),
            )));
        }
        if aborted {
            return Err(with_spill(aborted_failure(request)));
        }
        let status = status
            .unwrap_or_else(|| Err("The process did not report its exit state".into()))
            .map_err(|error| {
                with_spill(Failure::new(
                    "spawn_error",
                    format!(
                        "Could not determine the exit state of {}. {error}. Check the remote host's process logs.",
                        command_context(request)
                    ),
                ))
            })?;
        let mut result = metadata.unwrap_or_else(|| json!({}));
        result["exitCode"] = json!(sys::exit_code(status));
        Ok(result)
    }
}

/// 构造一个 `kind: "output"` 的 `EVENT` 帧。
///
/// JSON 只放元数据：流名（`stdout` / `stderr`）与可选的 `skipped` 计数；文本本身作为 payload 原始字节，
/// 避免 JSON 转义。`skipped` 存在时表示这之前的输出因窗口被丢弃，payload 只含丢弃点之后的文本。
pub(super) fn output_frame(id: u32, stream: &str, text: String, skipped: Option<Skipped>) -> Frame {
    let mut json = json!({ "kind": "output", "stream": stream });
    if let Some(skipped) = skipped {
        skipped.add_metadata(&mut json);
    }
    Frame::with_payload(EVENT, id, json, text.into_bytes())
}

pub(super) fn deliver(
    id: u32,
    output: &Output,
    unsent: &Arc<AtomicUsize>,
    pending: &mut Pending,
    delivery_expired: &dyn Fn() -> bool,
) {
    for event in pending.take() {
        let mut text = event.text.as_str();
        let mut skipped = event.skipped;
        while text.len() > MAX_PAYLOAD {
            let (chunk, remaining) = text.split_at(text.floor_char_boundary(MAX_PAYLOAD));
            output.bulk_with_abort(
                output_frame(id, event.stream, chunk.to_owned(), skipped.take()),
                Some(unsent.clone()),
                delivery_expired,
            );
            text = remaining;
        }
        output.bulk_with_abort(
            output_frame(id, event.stream, text.to_owned(), skipped),
            Some(unsent.clone()),
            delivery_expired,
        );
    }
}
