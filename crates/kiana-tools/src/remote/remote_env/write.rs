use crate::remote::context::{AbortSignal, Context};
use crate::remote::env::{FileError, FileErrorCode};
use serde_json::Value;

use crate::remote::connection::{Json, RemoteError, RequestOptions};
use crate::remote::errors::EnvError;

use super::handle::Handle;
use super::{AbortCheck, RemoteExecutionEnv};

/// Node 的 `writeFile` 每次调用最多写这么多，并在每块前检查 abort。
const WRITE_CHUNK: usize = 512 * 1024;
const WRITE_DEPTH: usize = 8;

impl RemoteExecutionEnv {
    /// `writeFile`/`appendFile` 的实现：第一块放在 `write` 请求的 payload 里，剩余块用
    /// `writeChunk` 写到同一个 daemon 句柄。
    ///
    /// - `write` 的 JSON 带 `path`/`append`/`keep`；只有后面还有块时才需要句柄。
    /// - 后续块在**排队时**就发出（`request_now`），最多 `WRITE_DEPTH` 个在途；daemon 按到达
    ///   顺序追加，所以帧的发送顺序必须等于块的顺序。
    /// - 非 append 时每块前检查 abort；中止后先等在途块结算，有错误报第一个错误，否则报
    ///   `Aborted`。append 时内部不检查 abort（`signal` 为 `None`），只在 `file_op` 的前后
    ///   检查（`AbortCheck::Both`）——中止可能发生在写入完成之后。
    /// - 返回前总会 `close` 句柄，并排空所有在途请求；首块失败时根本不会创建句柄。
    ///
    /// 某个 `writeChunk` 失败后，daemon 会把该句柄标记为失败并拒绝后续块（`EBADF`），因此
    /// 文件不会在失败块之后出现“跳过后继续写”的空洞。
    pub(super) async fn write_content(
        &self,
        path: &str,
        content: Vec<u8>,
        append: bool,
        context: &dyn Context,
    ) -> Result<(), FileError> {
        let signal = if append { None } else { context.abort_signal() };
        self.file_op(
            path,
            context,
            |resolved| {
                let bytes = content;
                let signal = signal.clone();
                Box::pin(async move {
                    // 第一块随 `write` 请求发送；`keep` 表示还有后续块，需要在回复里拿句柄。
                    let first = &bytes[..std::cmp::min(bytes.len(), WRITE_CHUNK)];
                    let keep = bytes.len() > WRITE_CHUNK;
                    let mut json = Json::new();
                    json.insert("path".to_owned(), Value::String(resolved.clone()));
                    json.insert("append".to_owned(), Value::Bool(append));
                    json.insert("keep".to_owned(), Value::Bool(keep));
                    let options = RequestOptions {
                        payload: Some(first.to_vec()),
                        ..RequestOptions::default()
                    };
                    if !keep {
                        // 只有一块：daemon 写完就关闭文件，不需要句柄。
                        self.connection
                            .request("write", json, options)
                            .await
                            .map_err(EnvError::Remote)?;
                        return Ok(());
                    }
                    let reply = self
                        .connection
                        .request_with_abandoned_handle("write", json, options)
                        .await
                        .map_err(EnvError::Remote)?;
                    let (handle, _) = Handle::from_reply(&self.connection, resolved, reply);
                    write_remaining_chunks(&handle, &bytes, signal.as_ref()).await
                })
            },
            if append {
                AbortCheck::Both
            } else {
                AbortCheck::Before
            },
        )
        .await
    }
}

async fn write_remaining_chunks(
    handle: &Handle,
    bytes: &[u8],
    signal: Option<&AbortSignal>,
) -> Result<(), EnvError> {
    let mut in_flight: std::collections::VecDeque<crate::remote::connection::ReplyNow> =
        std::collections::VecDeque::new();
    let mut outcome: Result<(), EnvError> = Ok(());
    let aborted = || signal.is_some_and(AbortSignal::is_aborted);
    // 后续块：队列满 WRITE_DEPTH 时等待队首，既保持发送顺序，也限制在途内存。
    'chunks: {
        let mut offset = WRITE_CHUNK;
        while offset < bytes.len() {
            if aborted() {
                // A chunk that failed before this check fails the write, as it
                // would have in sequence.
                let mut first_error: Option<RemoteError> = None;
                while let Some(chunk) = in_flight.pop_front() {
                    if let Err(error) = chunk.await
                        && first_error.is_none()
                    {
                        first_error = Some(error);
                    }
                }
                outcome = Err(match first_error {
                    Some(error) => EnvError::Remote(error),
                    None => EnvError::File(
                        FileError::new(FileErrorCode::Aborted, "The operation was aborted")
                            .with_path(handle.path.clone()),
                    ),
                });
                break 'chunks;
            }
            let chunk = &bytes[offset..std::cmp::min(offset + WRITE_CHUNK, bytes.len())];
            let chunk = chunk.to_vec();
            // 排队时即发出：daemon 按到达顺序追加，帧的顺序就是调用顺序。
            in_flight.push_back(handle.request_now("writeChunk", Json::new(), Some(chunk)));
            offset += WRITE_CHUNK;
            if in_flight.len() >= WRITE_DEPTH
                && let Some(chunk) = in_flight.pop_front()
                && let Err(error) = chunk.await
            {
                outcome = Err(EnvError::Remote(error));
                break 'chunks;
            }
        }
        // The first failure; later chunks are refused by the daemon, so the file has
        // no gaps.
        while let Some(chunk) = in_flight.pop_front() {
            if let Err(error) = chunk.await {
                outcome = Err(EnvError::Remote(error));
                break;
            }
        }
    }
    // `Promise.allSettled(inFlight)` then `handle.close()`.
    while let Some(chunk) = in_flight.pop_front() {
        let _ = chunk.await;
    }
    handle.close().await;
    outcome
}
