//! 启动 daemon、协商 hello，并在同一会话中收发请求。
//!
//! 客户端拥有子进程和 stdio 管道。关闭后所有在途请求会结算，子进程由后台任务回收。
//! 连接丢失后无会话绑定的下一次请求可以重连；旧请求和句柄不会转发到新会话。

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::remote::context::AbortSignal;
use crate::remote::env::BoxError;
use serde::Deserialize;
use serde_json::Value;

mod client;
mod session;
mod start;
mod wire;

pub use client::Connection;

/// TS 的 `Json = Record<string, unknown>`。
///
/// 工作区为 `serde_json` 启用了 `preserve_order`，插入顺序就是序列化顺序，与 JS 对象的键序
/// 一致。
///
/// TS: packages/env/src/connection.ts#Json
pub type Json = serde_json::Map<String, Value>;

/// daemon 报告的失败，带 Node 风格错误码。
///
/// `code` / `message` / `path` 是构造时从 `fields` 读出的副本；`fields` 保留 daemon 发来的
/// 完整 JSON，其中 `lost: true` 标记连接丢失（[`is_connection_lost`]），调用方据此区分
/// “daemon 拒绝了请求”和“连接没了、结果未知”。
///
/// TS: packages/env/src/connection.ts#RemoteError
#[derive(Debug, Clone)]
pub struct RemoteError {
    /// 机器可读的错误码（`ENOENT`、`aborted`、`spawn_error` …）。
    pub code: String,
    /// daemon 报告的路径（如果有）。
    pub path: Option<String>,
    /// 完整的错误对象（`fields.lost` 区分连接丢失）。
    pub fields: Json,
    message: String,
}

impl RemoteError {
    /// `new RemoteError(fields)`：由 ERROR 帧的 JSON 构造。
    ///
    /// - `message` 不是字符串时用 `"Remote operation failed"`，`code` 不是字符串时用
    ///   `"unknown"`（TS 的 `typeof` 检查）；
    /// - `path` 只在是字符串时设置；
    /// - `fields` 原样保存，之后不再改动，`is_connection_lost` 读的就是它。
    pub fn new(fields: Json) -> Self {
        let message = match fields.get("message") {
            Some(Value::String(message)) => message.clone(),
            _ => "Remote operation failed".to_owned(),
        };
        let code = match fields.get("code") {
            Some(Value::String(code)) => code.clone(),
            _ => "unknown".to_owned(),
        };
        let path = match fields.get("path") {
            Some(Value::String(path)) => Some(path.clone()),
            _ => None,
        };
        RemoteError {
            code,
            path,
            fields,
            message,
        }
    }

    /// `error.message`。
    pub fn message(&self) -> &str {
        &self.message
    }

    /// 连接失败或结束（`fields.lost === true`）。
    pub(in crate::remote) fn lost(message: impl Into<String>) -> Self {
        let message = message.into();
        let mut fields = Json::new();
        fields.insert("code".to_owned(), Value::String("unknown".to_owned()));
        fields.insert("message".to_owned(), Value::String(message.clone()));
        fields.insert("lost".to_owned(), Value::Bool(true));
        RemoteError {
            code: "unknown".to_owned(),
            path: None,
            fields,
            message,
        }
    }

    /// `spawn_error`（`lost` 标记按调用点决定）。
    fn spawn_error(message: impl Into<String>, lost: bool) -> Self {
        let message = message.into();
        let mut fields = Json::new();
        fields.insert("code".to_owned(), Value::String("spawn_error".to_owned()));
        fields.insert("message".to_owned(), Value::String(message.clone()));
        if lost {
            fields.insert("lost".to_owned(), Value::Bool(true));
        }
        RemoteError {
            code: "spawn_error".to_owned(),
            path: None,
            fields,
            message,
        }
    }

    /// `spawn()` 同步抛出的错误（Node 的 `ErrnoException`）：TS 里它不是 `RemoteError`，也没有
    /// `lost` 标记，`error.message` 是 `spawn <CODE>`。
    ///
    /// Rust 的 [`Connection`] API 只有 `RemoteError` 一种错误类型，因此用 `code: "unknown"`、
    /// 无 `lost` 的 `RemoteError` 承载：对 `is_connection_lost`、`to_file_error` 与 `exec` 的
    /// code 映射（非 `RemoteError` → `unknown`）而言，与 TS 的观察结果一致。
    fn thrown(message: impl Into<String>) -> Self {
        let message = message.into();
        let mut fields = Json::new();
        fields.insert("code".to_owned(), Value::String("unknown".to_owned()));
        fields.insert("message".to_owned(), Value::String(message.clone()));
        RemoteError {
            code: "unknown".to_owned(),
            path: None,
            fields,
            message,
        }
    }
}

impl std::fmt::Display for RemoteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for RemoteError {}

/// `hello` 报告的远端机器信息。
///
/// 由 `hello` 回复的 JSON 反序列化；`#[serde(default)]` 让旧 daemon 缺失的字段落到默认值
/// （`features: None` 表示 daemon 不认识后续新增的操作）。
///
/// TS: packages/env/src/connection.ts#RemoteInfo
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteInfo {
    /// 协议版本；`start` 只接受 `1.0`（JSON 的 `1` 与 `1.0` 解析成同一个 `f64`）。
    pub protocol: f64,
    /// daemon 版本。
    pub version: String,
    /// Rust 的系统名（`linux`、`macos`、`windows`、`android`）。
    pub os: String,
    /// Rust 的架构名（`x86_64`、`aarch64`）。
    pub arch: String,
    /// 远端 home 目录。
    pub home: String,
    /// 远端临时目录。
    pub tmpdir: String,
    /// 路径分隔符。
    pub separator: String,
    /// daemon 的工作目录。
    pub cwd: String,
    /// Windows 的每盘符工作目录（`C:` → `C:\work`）。
    pub drive_cwds: indexmap::IndexMap<String, String>,
    /// daemon 进程号。
    pub pid: u32,
    /// 这个 daemon 支持的可选操作，例如 `listFiles`；旧 daemon 没有。
    pub features: Option<Vec<String>>,
}

/// Node 的系统名与架构名（`nodePlatform` 的返回值）。
///
/// TS: packages/env/src/connection.ts#nodePlatform
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodePlatform {
    /// Node 的 `process.platform` 拼写。
    pub platform: String,
    /// Node 的 `process.arch` 拼写。
    pub arch: String,
}

/// `windows` → `win32`、`macos` → `darwin`、`x86_64` → `x64`、`aarch64` → `arm64`、
/// `x86` → `ia32`，其它名字保留。
///
/// TS: packages/env/src/connection.ts#nodePlatform
pub fn node_platform(info: &RemoteInfo) -> NodePlatform {
    let platform = match info.os.as_str() {
        "windows" => "win32".to_owned(),
        "macos" => "darwin".to_owned(),
        other => other.to_owned(),
    };
    let arch = match info.arch.as_str() {
        "x86_64" => "x64".to_owned(),
        "aarch64" => "arm64".to_owned(),
        "x86" => "ia32".to_owned(),
        other => other.to_owned(),
    };
    NodePlatform { platform, arch }
}

/// 连接诊断输出（daemon 的 stderr 与 ssh banner）。
///
/// 在 stdout/stderr 读任务里**同步**调用：回调阻塞会推迟后续帧的读取与派发，回调里不要做
/// 长时间的工作。
///
/// TS: packages/env/src/connection.ts#ConnectionOptions
pub type LogCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// [`ConnectionCommand::Dynamic`] 返回的 future。
///
/// 每次启动尝试都会重新调用一次（`start` 在 spawn 前 `await` 它），所以动态命令可以承担
/// “先探测/部署再返回命令”的工作。
///
/// TS: packages/env/src/connection.ts#ConnectionOptions
pub type CommandFuture = Pin<Box<dyn Future<Output = Result<Vec<String>, BoxError>> + Send>>;

/// 启动 daemon 的命令：固定数组，或每次启动时计算的函数。
///
/// TS: packages/env/src/connection.ts#ConnectionOptions#command
#[derive(Clone)]
pub enum ConnectionCommand {
    /// 固定命令（`["ssh", …, "host", "~/.kiana/mobile/tools/kiana-env"]`）。
    Static(Vec<String>),
    /// 每次启动时计算（先探测并部署）；失败则这次启动失败，下一次请求重试。
    Dynamic(Arc<dyn Fn() -> CommandFuture + Send + Sync>),
}

/// `new Connection(options)` 的选项。
///
/// TS: packages/env/src/connection.ts#ConnectionOptions
#[derive(Clone)]
pub struct ConnectionOptions {
    /// 启动 daemon 的命令，不含末尾的 `serve --token <hex>`。
    ///
    /// `start` 会在数组末尾追加 `serve --token <token>`；命令本身可以是 `ssh host …`。
    pub command: ConnectionCommand,
    /// 接收 daemon 与传输层的诊断输出。
    pub on_log: Option<LogCallback>,
}

impl ConnectionOptions {
    /// 固定命令的选项。
    pub fn new(command: Vec<String>) -> Self {
        ConnectionOptions {
            command: ConnectionCommand::Static(command),
            on_log: None,
        }
    }
}

impl From<Vec<String>> for ConnectionOptions {
    fn from(command: Vec<String>) -> Self {
        ConnectionOptions::new(command)
    }
}

impl From<ConnectionCommand> for ConnectionOptions {
    fn from(command: ConnectionCommand) -> Self {
        ConnectionOptions {
            command,
            on_log: None,
        }
    }
}

/// 一个请求的回复。
///
/// TS: packages/env/src/connection.ts#Reply
#[derive(Debug, Clone)]
pub struct Reply {
    /// 回复的 JSON 对象。
    pub json: Json,
    /// 回复的 payload（复制，不是接收缓冲区的视图）。
    pub payload: Vec<u8>,
    /// 回答的 daemon session；它的 handle 只在这个 session 存活期间有效。
    ///
    /// 把后续请求的 `RequestOptions::session` 设为它，就能继续使用这个 daemon 的 handle；
    /// daemon 重启后这类请求会以 lost 失败，而不是落到新 daemon 上。
    pub session: u64,
}

/// 一个**已经发出**的请求的回复 future。
///
/// 发送在 `request_now` / `request_detached` 返回之前完成（帧已入队），future 只等待结果；
/// 丢弃 future 不会撤回请求，回复到达后 `dispatch` 仍会移除 pending 条目。
pub(in crate::remote) type ReplyNow =
    Pin<Box<dyn Future<Output = Result<Reply, RemoteError>> + Send + 'static>>;

/// 请求进度事件（`exec` 的输出等）。
///
/// 在 stdout 读任务里同步调用，只投递给仍在途的请求：请求结算后 pending 条目已被移除，
/// 迟到的事件直接丢弃。
///
/// TS: packages/env/src/connection.ts#RequestOptions
pub type EventCallback = Arc<dyn Fn(Json, Vec<u8>) + Send + Sync>;

/// 请求开始时的回调：请求 id 与 session，用于 `kill`。
///
/// 在 REQUEST 帧入队之前调用一次：调用方先拿到 id 才能取消；帧一旦入队就可能已被 daemon 处理。
///
/// TS: packages/env/src/connection.ts#RequestOptions
pub type StartCallback = Arc<dyn Fn(u32, u64) + Send + Sync>;

/// `request(op, json, options)` 的选项。
///
/// 默认值不设 payload、signal、回调，也不绑定 session：这样的请求可能触发惰性连接或重启
/// daemon。设置了 `session` 后不会再调用 `connect`（见 [`Connection::request`]）。
///
/// TS: packages/env/src/connection.ts#RequestOptions
#[derive(Clone, Default)]
pub struct RequestOptions {
    /// 请求的 payload。
    pub payload: Option<Vec<u8>>,
    /// 中止时发送 `cancel`；请求仍以 daemon 的结果或错误结算。
    pub signal: Option<AbortSignal>,
    /// 请求的进度事件。
    pub on_event: Option<EventCallback>,
    /// 请求 id 与 session。
    pub on_start: Option<StartCallback>,
    /// 只在这个 daemon session 里执行（handle 请求）；连接丢失并重启后，这类请求直接失败。
    pub session: Option<u64>,
}

impl std::fmt::Debug for RequestOptions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RequestOptions")
            .field("payload", &self.payload.as_ref().map(Vec::len))
            .field("signal", &self.signal)
            .field("on_event", &self.on_event.as_ref().map(|_| "<callback>"))
            .field("on_start", &self.on_start.as_ref().map(|_| "<callback>"))
            .field("session", &self.session)
            .finish()
    }
}

/// 错误是否意味着连接丢失，而不是 daemon 拒绝了请求。
///
/// 只检查 `fields["lost"] == true`。`close()` 产生的 `Connection closed` 与 spawn 的同步
/// 抛出都不带这个标记，因此对它们返回 `false`。
///
/// TS: packages/env/src/connection.ts#isConnectionLost
pub fn is_connection_lost(error: &RemoteError) -> bool {
    matches!(error.fields.get("lost"), Some(Value::Bool(true)))
}

/// TS 的 `closed()`：code `unknown`、message `Connection closed`，**没有** `lost` 标记。
fn closed() -> RemoteError {
    let mut fields = Json::new();
    fields.insert("code".to_owned(), Value::String("unknown".to_owned()));
    fields.insert(
        "message".to_owned(),
        Value::String("Connection closed".to_owned()),
    );
    RemoteError {
        code: "unknown".to_owned(),
        path: None,
        fields,
        message: "Connection closed".to_owned(),
    }
}

/// `closed()`（`watch.rs` 也用它：安装观察器时发现连接已关闭）。
pub(in crate::remote) fn closed_error() -> RemoteError {
    closed()
}

/// 本文件所有内部锁的统一入口：中毒（持锁期间 panic）时取回内部值继续用，避免一次 panic
/// 让整个连接永久失效。
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn local_error(code: &str, message: &str) -> RemoteError {
    let mut fields = Json::new();
    fields.insert("code".to_owned(), Value::String(code.to_owned()));
    fields.insert("message".to_owned(), Value::String(message.to_owned()));
    RemoteError::new(fields)
}

fn lost() -> RemoteError {
    RemoteError::lost("kiana-env connection lost")
}

#[cfg(test)]
pub(in crate::remote) mod test_hooks;
#[cfg(test)]
mod tests;
