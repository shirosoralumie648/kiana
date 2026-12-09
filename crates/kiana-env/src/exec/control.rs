use super::RunningGroup;
use super::groups::ProcessGroup;
use super::stdin::InputPipe;
use crate::errors::Failure;
use crate::sys;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// Number of output messages buffered by each exec or terminal.
pub(crate) const OUTPUT_QUEUE: usize = 8;
/// Poll interval also used to recheck a cancel coalesced into a full data queue.
pub(crate) const PROCESS_POLL: std::time::Duration = std::time::Duration::from_millis(100);
/// Allow idle descendants one short grace period, with an absolute bound for
/// descendants that keep writing after the session leader exits.
pub(crate) const EXIT_IDLE: std::time::Duration = std::time::Duration::from_millis(100);
pub(crate) const EXIT_DRAIN: std::time::Duration = std::time::Duration::from_secs(1);
pub const DEFAULT_TERMINATION_GRACE: Duration = Duration::from_secs(2);
const MAX_TERMINATION_GRACE_MS: u64 = 60_000;

#[derive(Clone, Copy)]
pub enum Signal {
    Interrupt,
    Terminate,
    Kill,
}

impl Signal {
    pub fn from_name(name: &str) -> Result<Self, Failure> {
        match name {
            "SIGINT" => Ok(Self::Interrupt),
            "SIGTERM" => Ok(Self::Terminate),
            "SIGKILL" => Ok(Self::Kill),
            _ => Err(Failure::new(
                "EINVAL",
                "signal must be SIGINT, SIGTERM, or SIGKILL",
            )),
        }
    }
}

pub fn grace_period(fields: &Value) -> Result<Option<Duration>, Failure> {
    fields
        .get("graceMs")
        .map(|value| {
            value
                .as_u64()
                .filter(|ms| *ms <= MAX_TERMINATION_GRACE_MS)
                .map(Duration::from_millis)
                .ok_or_else(|| {
                    Failure::new("EINVAL", "graceMs must be an integer between 0 and 60000")
                })
        })
        .transpose()
}

/// 读线程、等待线程与主循环之间的消息。
///
/// `Data` / `Eof` 的 `usize` 是流编号：0 = stdout，1 = stderr，与 `names`、`decoders` 数组下标一致。
/// 数据使用有界通道。进程退出有独立通道，空闲时通过 Wake 唤醒接收端。
pub enum Message {
    /// 某个流到达一段原始字节（块大小由平台层读缓冲决定，当前两种实现都是 64 KiB）。
    Data(usize, Vec<u8>),
    /// 某个流结束（管道 EOF）。
    Eof(usize),
    /// A separate exit report is ready.
    Wake,
    /// Abort: the command settles as `aborted`.
    Cancel,
    /// Kill without aborting, as `cleanup()` does: the command settles with the killed process's status.
    Kill,
}

/// Cancellation of one request, registered before the request runs so a cancel that arrives first is not lost.
///
/// 两种取消语义：
/// - abort（`cancel(false)`）：若请求尚未先超时/结束，则以 `aborted` 错误结束
///   （超时优先，见模块文档的结果判定顺序）；
/// - kill（`cancel(true)`）：只杀进程组，不改变结果语义，按被杀死进程的状态结算
///   （Unix 上被 `SIGKILL` 杀死时为 137）。
///
/// 标志先于消息写入：即使 `sender` 尚未 `attach`（请求还没开始跑）或通道发送失败，
/// 请求开始时也能看到这些标志并立即处理。`sender` 由 `Mutex` 保护，`attach` 只调用一次；
/// 队列满时接收方已有待处理消息，通过检查原子标志处理取消。
#[derive(Default)]
pub struct Control {
    /// 是否收到过 abort 语义的取消。
    pub aborted: AtomicBool,
    /// 是否收到过 kill 语义的取消（不产生 `aborted` 结果）。
    pub killed: AtomicBool,
    state: Mutex<ControlState>,
    stdin: OnceLock<Arc<InputPipe>>,
}

#[derive(Default)]
struct ControlState {
    sender: Option<SyncSender<Message>>,
    abort_grace: Option<Duration>,
    signals: Option<SignalTarget>,
}

enum SignalTarget {
    Starting(Vec<Signal>),
    Running(Weak<ProcessGroup>),
}

impl Control {
    pub fn cancel(&self, kill: bool) {
        self.record_cancel(kill, None, false);
    }

    /// Abort with grace or explicitly force termination. The flags survive a full wake queue.
    pub fn cancel_request(&self, kill: bool, grace: Option<Duration>) {
        self.record_cancel(kill, grace, true);
    }

    fn record_cancel(&self, kill: bool, grace: Option<Duration>, repeated_abort_forces: bool) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut force = kill;
        if kill {
            self.killed.store(true, Ordering::SeqCst);
        } else if !self.aborted.swap(true, Ordering::SeqCst) {
            state.abort_grace = grace;
        } else if repeated_abort_forces {
            self.killed.store(true, Ordering::SeqCst);
            force = true;
        }
        if force
            && let Some(SignalTarget::Running(group)) = &state.signals
            && let Some(group) = group.upgrade()
        {
            group.kill();
        }
        if let Some(sender) = &state.sender {
            let _ = sender.try_send(if force {
                Message::Kill
            } else {
                Message::Cancel
            });
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.aborted.load(Ordering::SeqCst) || self.killed.load(Ordering::SeqCst)
    }

    /// 绑定执行主循环的消息接收端；由 `run` 在启动时调用一次。
    ///
    /// 绑定之前发生的取消只会置位标志、消息被丢弃，因此 `run` 在使用前必须检查这两个标志。
    pub fn attach(&self, sender: SyncSender<Message>) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .sender = Some(sender);
    }

    pub fn enable_signals(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .signals
            .get_or_insert_with(|| SignalTarget::Starting(Vec::new()));
    }

    pub(crate) fn bind_group(&self, group: &RunningGroup) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(SignalTarget::Starting(signals)) =
            state.signals.replace(SignalTarget::Running(group.weak()))
        {
            for signal in signals {
                let _ = group.signal(signal);
            }
        }
    }

    pub fn signal(&self, signal: Signal) -> Result<(), Failure> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &mut state.signals {
            Some(SignalTarget::Running(group)) => group
                .upgrade()
                .ok_or_else(|| Failure::new("ESRCH", "the target process has exited"))?
                .signal(signal)
                .map_err(|error| Failure::new(sys::error_name(&error), error.to_string())),
            Some(SignalTarget::Starting(pending)) if pending.len() < OUTPUT_QUEUE => {
                pending.push(signal);
                Ok(())
            }
            Some(SignalTarget::Starting(_)) => {
                Err(Failure::new("EAGAIN", "the process is still starting"))
            }
            None => Err(Failure::new(
                "ENOTSUP",
                "the target is not an exec or PTY process",
            )),
        }?;
        if matches!(signal, Signal::Kill) {
            self.killed.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    pub fn enable_stdin(&self) {
        self.stdin.get_or_init(Arc::default);
    }

    pub(super) fn stdin(&self) -> Option<&Arc<InputPipe>> {
        self.stdin.get()
    }

    pub fn write_stdin(&self, payload: Vec<u8>, eof: bool) -> Result<(), Failure> {
        self.stdin()
            .ok_or_else(|| Failure::new("ENOTSUP", "exec requires pipeStdin to accept input"))?
            .write(payload, eof)
    }
}

pub(crate) struct Termination {
    grace: Duration,
    started: bool,
}

impl Termination {
    pub(crate) fn new(grace: Option<Duration>) -> Self {
        Self {
            grace: grace.unwrap_or(DEFAULT_TERMINATION_GRACE),
            started: false,
        }
    }

    pub(crate) fn update(
        &mut self,
        group: &RunningGroup,
        control: &Control,
        timed_out: bool,
        now: Instant,
    ) {
        if control.killed.load(Ordering::SeqCst) {
            group.kill();
        } else if !self.started && (timed_out || control.aborted.load(Ordering::SeqCst)) {
            self.started = true;
            let override_grace = control
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .abort_grace;
            group.begin_termination(override_grace.unwrap_or(self.grace));
        }
        if self
            .remaining(group, now)
            .is_some_and(|remaining| remaining.is_zero())
        {
            group.kill();
        }
    }

    pub(crate) fn remaining(&self, group: &RunningGroup, now: Instant) -> Option<Duration> {
        group
            .kill_deadline()
            .map(|deadline| deadline.saturating_duration_since(now))
    }
}

pub(crate) struct ExitDrain {
    hard: std::time::Instant,
    idle: std::time::Instant,
}

impl ExitDrain {
    pub(crate) fn new(at: std::time::Instant) -> Self {
        Self {
            hard: at + EXIT_DRAIN,
            idle: std::time::Instant::now() + EXIT_IDLE,
        }
    }

    pub(crate) fn touch(&mut self) {
        self.idle = std::time::Instant::now() + EXIT_IDLE;
    }

    pub(crate) fn remaining(&self, now: std::time::Instant) -> std::time::Duration {
        self.hard.min(self.idle).saturating_duration_since(now)
    }
}
