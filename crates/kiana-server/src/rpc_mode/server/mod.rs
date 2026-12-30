//! Legacy RPC server state, command loop, and session event wiring.

mod commands;

pub(crate) use commands::checkpoint_action;
use commands::checkpoints::CheckpointUndoSlot;
mod extensions;
mod shutdown;
mod transport;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64};
use std::sync::{Arc, Mutex};

use kiana_session::agent_session::AgentSessionUnsubscribe;
use kiana_session_core::work_protocol::SCHEMA_VERSION;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::RawStdout;
use crate::v3_control::{Connection, LiveAdapter, V3Dispatcher};

use super::wire::write_record;
use super::{AgentSessionFacade, RpcSessionHost, lock};

pub use shutdown::RunSignal;

/// `force_exit_code` 的“尚未发生重入关停”哨兵值（合法的退出码不会用到这个值）。
const NO_FORCE_EXIT: i32 = i32::MIN;

/// RPC 服务端（TS 的 `runRpcMode` 闭包状态）。
///
/// 关停的并发模型（三态 + 重入抢占）：
/// - 未开始：`shutting_down == false`，所有触发源（EOF、信号、扩展请求）都会进入
///   `perform_shutdown` 的完整序列；
/// - 进行中：`shutting_down == true` 但 `shutdown_exit` 还是 `None`；重入的 `shutdown`
///   不等待，而是把自己的退出码记进 `force_exit_code` 并唤醒所有等待者（TS 重入分支的
///   `process.exit` 等价物）；
/// - 已完成：`shutdown_exit` 变为 `Some(退出码)`，`await_shutdown_code` 的所有
///   等待者返回并退出输入循环。
///
/// 同步锁只保护单个槽位（当前会话、pending map、任务句柄列表等），不跨 await 持有。
/// Work 审批使用单独的异步锁串行读取与提交决定。关停由 `shutting_down` 的 swap 仲裁。
pub struct RpcServer {
    host: Arc<dyn RpcSessionHost>,
    io: Arc<dyn RawStdout>,
    protocol_output: Mutex<()>,
    v3: V3Dispatcher<LiveAdapter>,
    v3_connection: Connection,
    stdio_token_required: bool,
    v3_events: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// 当前会话（rebind 时更新）。
    session: Mutex<Option<Arc<dyn AgentSessionFacade>>>,
    /// 会话事件订阅。
    unsubscribe: Mutex<Option<AgentSessionUnsubscribe>>,
    /// agent 层背压订阅（TS 的 `session.agent.subscribe(...)`）。
    ///
    /// listener 在每个 agent 事件后 `await` stdout 写链清空（[`RawStdout`] 的背压）。
    unsubscribe_backpressure: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    /// 待响应的扩展 UI 请求。
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    /// Ordinary questions have their own opt-in and reply registry.
    question_enabled: Arc<Mutex<bool>>,
    question_epoch: AtomicU64,
    question_generation: Arc<AtomicU64>,
    question_pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    /// 仅客户端的显式协商可开启 Work 交互审批。
    interactive_work_approval: AtomicBool,
    /// RPC 决定和无交互拒绝共用同一把锁，覆盖读取绑定与提交的整个过程。
    work_approval_decision: tokio::sync::Mutex<()>,
    /// 无交互传输时已排队、尚未写完的拒绝。
    headless_work_approvals: Mutex<HashSet<String>>,
    /// 扩展 `shutdownHandler` 置位。
    shutdown_requested: AtomicBool,
    /// 关停是否已经开始（`shuttingDown`）。
    shutting_down: AtomicBool,
    /// 第一个 `shutdown` 的退出码。
    exit_code: AtomicI32,
    /// 第一个 `shutdown` 完成后的退出码（`None` = 仍在进行）。等待者用 `watch` 订阅，
    /// 避免 `Notify::notify_waiters` 在“检查状态 -> 注册等待”之间丢通知。
    shutdown_exit: tokio::sync::watch::Sender<Option<i32>>,
    /// 重入 `shutdown`（扩展在关停期间再次请求 / 测试 seam 的第二次调用）的退出码。
    /// TS 的重入分支直接 `process.exit(exitCode)`，因此它必须先于第一个 `shutdown`
    /// 的完成接管退出。
    force_exit_code: AtomicI32,
    /// 停止读取 stdin（TS 的 `detachInput` + `stdin.pause()`，**不**关闭 stdin）。
    input_stop: CancellationToken,
    /// 信号处理器只注册一次。
    signals_registered: AtomicBool,
    /// 让信号监听任务退出（清理时与 `sigaction` 还原一起触发）。
    #[cfg(unix)]
    signals_stop: CancellationToken,
    /// `process.off` 的等价物：还原注册前的 `sigaction` 并取消监听任务。
    ///
    /// TS 在 `shutdown()` **开头**执行（dispose 期间到达的第二个信号因此走默认处置）。
    signal_cleanups: Mutex<Vec<Box<dyn Fn() + Send + Sync>>>,
    /// 信号处理任务句柄（仅用于持有；取消经 [`Self::signal_cleanups`]）。
    signal_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// 正在处理中的输入行任务（关停完成后取消，等价于 `process.exit` 丢弃在途命令）。
    line_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// 发生过一次 `toJsonEvent` 投影失败：抑制当前 run 的后续事件，直到 `agent_settled`。
    ///
    /// TS 的监听器抛错会让 agent run 以失败收场并合成失败生命周期事件；Rust 的监听器
    /// 签名没有错误通道（见 [`Self::rebind_session`] 的 listener 注释）。
    projection_failed: AtomicBool,
    /// `set_steering_mode` / `set_follow_up_mode` / `set_auto_compaction` 收到的原始值。
    ///
    /// TS 的 setter 不校验，把原始 JSON 写进 agent/settings，`get_state` 原样回显；
    /// Rust 的 `QueueMode`/`bool` 只能表示规范化后的值，因此另行保存原始值供 `get_state`
    /// 使用（见 [`RawSessionSettings`]）。
    raw_settings: RawSessionSettings,
    /// Last `/undo` or `/rewind` restore that can itself be undone.
    checkpoint_undo: CheckpointUndoSlot,
    /// `/side` 旁路会话（只存在内存里；换会话/关停时关闭）。
    side: Mutex<Option<commands::SideState>>,
    side_epoch: AtomicU64,
}

/// `get_state` 回显用的原始 settings 值。
///
/// 每个槽位都是 `Option<Option<Value>>`：
/// - `None`：本次运行还没调用过该 setter，`get_state` 读会话的规范化 getter；
/// - `Some(None)`：setter 收到 JS `undefined`（键缺失）——steering/followUp 在
///   `JSON.stringify` 里省略该键；
/// - `Some(Some(value))`：原样回显该 JSON 值。
#[derive(Default)]
struct RawSessionSettings {
    steering_mode: Mutex<Option<Option<Value>>>,
    follow_up_mode: Mutex<Option<Option<Value>>>,
    auto_compaction_enabled: Mutex<Option<Option<Value>>>,
}

impl RpcServer {
    /// 创建服务端。
    ///
    /// 注意：**不**调用 [`RawStdout::take_over`]（测试不得触碰进程级 stdout 状态）；
    /// 生产入口 [`super::run_rpc_mode`] / [`super::run_rpc_mode_with_host`] 在构造前接管 stdout。
    pub fn new(host: Arc<dyn RpcSessionHost>, io: Arc<dyn RawStdout>) -> Arc<Self> {
        let stdio_token = std::env::var("KIANA_HOST_TOKEN")
            .ok()
            .filter(|token| !token.is_empty());
        Self::new_with_stdio_token(host, io, stdio_token)
    }

    /// 创建服务端并显式指定 stdio `hello` 令牌（供 `kiana-host` 传入 `--token-env` 或随机令牌）。
    pub fn new_with_stdio_token(
        host: Arc<dyn RpcSessionHost>,
        io: Arc<dyn RawStdout>,
        stdio_token: Option<String>,
    ) -> Arc<Self> {
        let stdio_token_required = stdio_token.is_some();
        let v3_host = Arc::clone(&host);
        let v3 = V3Dispatcher::new(LiveAdapter::dynamic(move || {
            Some(v3_host.session().agent_session())
        }))
        .with_stdio_token(stdio_token);
        let server = Arc::new(Self {
            host,
            io,
            protocol_output: Mutex::new(()),
            v3,
            v3_connection: Connection::stdio(CancellationToken::new()),
            stdio_token_required,
            v3_events: Mutex::new(None),
            session: Mutex::new(None),
            unsubscribe: Mutex::new(None),
            unsubscribe_backpressure: Mutex::new(None),
            pending: Arc::new(Mutex::new(HashMap::new())),
            question_enabled: Arc::new(Mutex::new(false)),
            question_epoch: AtomicU64::new(0),
            question_generation: Arc::new(AtomicU64::new(0)),
            question_pending: Arc::new(Mutex::new(HashMap::new())),
            interactive_work_approval: AtomicBool::new(false),
            work_approval_decision: tokio::sync::Mutex::new(()),
            headless_work_approvals: Mutex::new(HashSet::new()),
            shutdown_requested: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
            exit_code: AtomicI32::new(0),
            shutdown_exit: tokio::sync::watch::channel(None).0,
            force_exit_code: AtomicI32::new(NO_FORCE_EXIT),
            input_stop: CancellationToken::new(),
            signals_registered: AtomicBool::new(false),
            #[cfg(unix)]
            signals_stop: CancellationToken::new(),
            signal_cleanups: Mutex::new(Vec::new()),
            signal_tasks: Mutex::new(Vec::new()),
            line_tasks: Mutex::new(Vec::new()),
            projection_failed: AtomicBool::new(false),
            raw_settings: RawSessionSettings::default(),
            checkpoint_undo: CheckpointUndoSlot::default(),
            side: Mutex::new(None),
            side_epoch: AtomicU64::new(0),
        });
        // TS 在 `runRpcMode` 开头注册（早于第一次 `rebindSession()`）；放在 `new` 里
        // 让直接驱动 `rebind_session()` 的测试也拿到与生产一致的装配。
        let callback_server = Arc::downgrade(&server);
        server.host.set_rebind_session(Arc::new(move || {
            let server = callback_server.upgrade();
            Box::pin(async move {
                if let Some(server) = server {
                    server.rebind_session().await;
                }
            })
        }));
        server
    }

    /// 当前会话门面。
    ///
    /// 缓存最近一次 rebind 得到的会话；缓存为空时（构造后、第一次 rebind 前）回落到
    /// `host.session()` 并写入缓存。注意 rebind 总是覆盖缓存（而不是走这个惰性路径），
    /// 会话替换后旧门面立即失效。
    fn session(&self) -> Arc<dyn AgentSessionFacade> {
        if let Some(session) = lock(&self.session).clone() {
            return session;
        }
        let session = self.host.session();
        *lock(&self.session) = Some(Arc::clone(&session));
        session
    }

    /// 写出一条 wire 记录（`JSON.stringify` + `\n`）。
    ///
    /// 序列化失败只写 stderr（`write_record` 的行为），不会 panic——单条记录坏掉不应
    /// 终止整个协议循环。调用方需要保证顺序时自行在之后 `wait_for_backpressure()`。
    fn output<T: Serialize>(&self, record: &T) {
        self.write_legacy(|io| write_record(io, record));
    }

    fn is_v3(&self) -> bool {
        self.v3_connection.schema() >= SCHEMA_VERSION
    }

    fn awaiting_stdio_auth(&self) -> bool {
        self.stdio_token_required && self.v3_connection.schema() == 0
    }

    fn write_legacy(&self, write: impl FnOnce(&Arc<dyn RawStdout>)) -> bool {
        let _guard = lock(&self.protocol_output);
        if self.is_v3() || self.awaiting_stdio_auth() {
            return false;
        }
        write(&self.io);
        true
    }
}
