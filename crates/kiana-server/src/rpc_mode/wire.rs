//! Builds and serializes responses and events for the legacy RPC wire.

use std::sync::Arc;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::RawStdout;
use crate::json_event::serialize_wire_line;
use crate::logging::stderr_line;
use crate::rpc_types::RpcResponse;

/// 单条记录的统一出口：经 [`serialize_wire_line`]（遵守 `docs/wiki/reference/ARCHITECTURE.md` §4.3 的写出
/// 纪律），序列化失败只写 stderr，循环继续。
pub(super) fn write_record<T: Serialize>(io: &Arc<dyn RawStdout>, record: &T) {
    match serialize_wire_line(record) {
        Ok(line) => io.write_raw(&line),
        Err(error) => stderr_line(format_args!("{error}")),
    }
}

pub(super) fn to_value<T: Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

/// 在 64 MiB 栈的线程上构造会话数据、重排键序并序列化成一整行响应。
///
/// `serde_json::to_value`、`reorder_wire_keys` 与 `Value::drop` 都是递归的；模型可控
/// 的深嵌套（长会话的 tree 每个条目约两层）会让默认 8 MiB 栈溢出。这里把**构造、
/// 重排、序列化和回收**全部放在大栈线程上，主线程只拿到一行浅字符串，因此不再需要
/// 人为的深度上限。
///
/// 返回的 [`RpcResponse`] 带 `raw_line`，由 [`super::RpcServer::handle_input_line`] 直接写出。
///
/// 异步等待大栈线程的结果（`oneshot`），而不是 `JoinHandle::join()`：调用方是
/// current-thread runtime 时，同步 join 会把整个 runtime（包括会话事件与其它 RPC 命令）
/// 阻塞到序列化结束。
pub(super) async fn value_line_on_large_stack<F>(
    id: Option<Value>,
    command: &'static str,
    build_data: F,
) -> Result<RpcResponse, String>
where
    F: FnOnce() -> Result<Value, String> + Send + 'static,
{
    const STACK_SIZE: usize = 64 * 1024 * 1024;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(move || {
            let result = (|| {
                let mut data = build_data()?;
                crate::json_event::reorder_wire_keys(&mut data);
                let mut response = Map::new();
                if let Some(id) = id {
                    response.insert("id".to_string(), id);
                }
                response.insert("type".to_string(), Value::String("response".to_string()));
                response.insert("command".to_string(), Value::String(command.to_string()));
                response.insert("success".to_string(), Value::Bool(true));
                response.insert("data".to_string(), data);
                Ok::<String, String>(crate::jsonl::serialize_json_line(&Value::Object(response)))
            })();
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    receiver
        .await
        .map_err(|_| "session value serialization thread panicked".to_string())?
        .map(RpcResponse::success_raw_line)
}

/// 成功响应（`{id?, type, command, success:true, data?}`）。
pub(super) fn success_response(
    id: Option<Value>,
    command: &str,
    data: Option<Value>,
) -> RpcResponse {
    RpcResponse::success(id, Some(Value::String(command.to_string())), data)
}

/// 失败响应（`{id?, type, command?, success:false, error}`）。
pub(super) fn error_response(
    id: Option<Value>,
    command: Option<Value>,
    error: Option<String>,
) -> RpcResponse {
    RpcResponse {
        id,
        kind: crate::rpc_types::RpcResponseType::Response,
        command,
        success: false,
        data: None,
        error,
        raw_line: None,
    }
}
