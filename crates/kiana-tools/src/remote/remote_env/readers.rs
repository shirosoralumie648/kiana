use std::sync::{Arc, Mutex};

use crate::remote::context::{AbortSignal, Context};
use crate::remote::env::decode::StreamDecoder;
use crate::remote::env::{
    BinaryReader, FileError, FileErrorCode, FileInfo, LineRange, LineScan, OpenBinaryReaderOptions,
    TextLine, TextLineReader,
};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;

use crate::remote::connection::Json;
use crate::remote::errors::{EnvError, abort_result, to_file_error};

use super::handle::Handle;
use super::metadata::to_info;
use super::read::{READ_CHUNK, concat, read_range};
use super::{AbortCheck, MAX_SAFE_INTEGER, RemoteExecutionEnv, lock, remote_path};

/// `NodeTextLineReader` 的读取块。
const LINE_CHUNK: usize = 64 * 1024;

/// daemon 端已打开文件的二进制读取器；`Handle` 在显式关闭或读取器被丢弃时释放。
struct RemoteBinaryReader {
    handle: Handle,
}

impl RemoteBinaryReader {
    fn path(&self) -> &str {
        &self.handle.path
    }

    /// 已关闭时返回 `invalid` 错误（消息 `Binary reader is closed`，带打开时的路径）。
    fn closed_result<T>(&self) -> Option<Result<T, FileError>> {
        if self.handle.is_closed() {
            Some(Err(FileError::new(
                FileErrorCode::Invalid,
                "Binary reader is closed",
            )
            .with_path(self.path())))
        } else {
            None
        }
    }
}

#[async_trait]
impl BinaryReader for RemoteBinaryReader {
    async fn info(&self, context: &dyn Context) -> Result<FileInfo, FileError> {
        let signal = context.abort_signal();
        if let Some(early) = abort_result::<FileInfo>(signal.as_ref(), Some(self.path()))
            .or_else(|| self.closed_result())
        {
            return early;
        }
        // fstat 针对的是已打开的对象（路径之后被改名也不影响）；`name` 取打开路径的
        // basename，而不是路径现在指向的文件。
        let result = async {
            // TS 的 `#handle.request("fstat")` 不带 signal：abort 只在这之前检查。
            let reply = self
                .handle
                .request("fstat", Json::new(), None, None)
                .await
                .map_err(EnvError::Remote)?;
            let flavor = remote_path(&self.handle.connection)
                .await
                .map_err(EnvError::Remote)?;
            Ok(to_info(self.path(), &Value::Object(reply.json), flavor)?)
        }
        .await;
        result.map_err(|error| to_file_error(error, Some(self.path())))
    }

    async fn read(
        &self,
        offset: u64,
        length: usize,
        context: &dyn Context,
    ) -> Result<Vec<u8>, FileError> {
        let signal = context.abort_signal();
        if let Some(early) = abort_result::<Vec<u8>>(signal.as_ref(), Some(self.path()))
            .or_else(|| self.closed_result())
        {
            return early;
        }
        // `Number.isSafeInteger(offset) || offset < 0 || ...`：负数在 `u64`/`usize` 上不可达，
        // 但 `2^53` 以上的值可达，TS 在发请求前就以 `invalid` 拒绝。
        if offset > MAX_SAFE_INTEGER || (length as u64) > MAX_SAFE_INTEGER {
            return Err(FileError::new(
                FileErrorCode::Invalid,
                "Offset and length must be non-negative safe integers",
            )
            .with_path(self.path()));
        }
        // 每个 pread 请求本身不带 signal；abort 只在 read_range 的块与块之间观察，因此中止
        // 可能晚于若干块的数据传输。
        let aborted = || signal.as_ref().is_some_and(AbortSignal::is_aborted);
        let result = read_range(&self.handle, offset, length as u64, READ_CHUNK, &aborted).await;
        match result {
            Ok(None) => {
                Err(FileError::new(FileErrorCode::Aborted, "aborted").with_path(self.path()))
            }
            Ok(Some((chunks, total))) => Ok(concat(&chunks, total)),
            Err(error) => Err(to_file_error(EnvError::Remote(error), Some(self.path()))),
        }
    }

    async fn scan_lines(
        &self,
        range: LineRange,
        context: &dyn Context,
    ) -> Result<LineScan, FileError> {
        let signal = context.abort_signal();
        if let Some(early) = abort_result::<LineScan>(signal.as_ref(), Some(self.path()))
            .or_else(|| self.closed_result())
        {
            return early;
        }
        // `!Number.isSafeInteger(startLine) || startLine < 0 || (endLine !== undefined &&
        // (!Number.isSafeInteger(endLine) || endLine <= startLine))`
        if range.start_line > MAX_SAFE_INTEGER
            || range
                .end_line
                .is_some_and(|end| end > MAX_SAFE_INTEGER || end <= range.start_line)
        {
            return Err(
                FileError::new(FileErrorCode::Invalid, "Invalid line range").with_path(self.path())
            );
        }
        // 请求带 signal：中止会向 daemon 发 cancel。回复经 RawLineScan 解析；缺字段或类型不
        // 对时 serde 错误被包成 `Other`，最终映射为 `unknown` 文件错误。
        let mut json = Json::new();
        json.insert("startLine".to_owned(), Value::from(range.start_line));
        if let Some(end_line) = range.end_line {
            json.insert("endLine".to_owned(), Value::from(end_line));
        }
        let result = async {
            let reply = self
                .handle
                .request("scanLines", json, signal, None)
                .await
                .map_err(EnvError::Remote)?;
            let scan: RawLineScan = serde_json::from_value(Value::Object(reply.json))
                .map_err(|error| EnvError::Other(error.to_string()))?;
            Ok(scan.into())
        }
        .await;
        result.map_err(|error| to_file_error(error, Some(self.path())))
    }

    async fn close(&self, _context: &dyn Context) {
        self.handle.close().await;
    }
}

/// `LineScan` 没有 serde 派生（冻结契约），用一个私有镜像解析。
///
/// 字段与 daemon 的 `scanLines` 回复一一对应（camelCase）；没有 `default`，缺字段会解析
/// 失败，而不是得到 0。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawLineScan {
    newlines: u64,
    start: usize,
    end: usize,
    first_line_end: usize,
    last_line_start: usize,
    selected_bytes: usize,
    first_line_bytes: usize,
}

impl From<RawLineScan> for LineScan {
    fn from(scan: RawLineScan) -> Self {
        LineScan {
            newlines: scan.newlines,
            start: scan.start,
            end: scan.end,
            first_line_end: scan.first_line_end,
            last_line_start: scan.last_line_start,
            selected_bytes: scan.selected_bytes,
            first_line_bytes: scan.first_line_bytes,
        }
    }
}

/// 逐行读取器的可变状态，全部由 `RemoteTextLineReader::state` 的 `Mutex` 保护。
///
/// 可以按下面四种情况理解它：
/// - `buffered` 里有换行 → 直接切出一行返回，不读 daemon；
/// - `ended` 且 `buffered` 为空 → 已到 EOF，返回 `None`；
/// - `ended` 且还有剩余内容 → 返回最后一行，`terminated = false`；
/// - 其它 → 从 `offset` 再 `pread` 一块，解码后追加到 `buffered`。
///
/// `decoder` 暂存被块边界截断的 UTF-8 字节；`offset` 是下一个未读取的字节位置。
struct LineReaderState {
    decoder: StreamDecoder,
    offset: u64,
    buffered: String,
    ended: bool,
}

/// daemon 端文本文件的逐行读取器。
///
/// 解码用 `StreamDecoder`：它会在**流首**剥掉字节序标记（BOM），这与 `readFile` 的
/// `RangeDecoder` 不同。`state` 的锁只在检查缓冲/推进偏移时持有，`pread().await` 期间不持锁；
/// 因此并发调用 `read_line` 时，两个调用可能用同一个 `offset` 各读一遍并把相同字节各追加一次。
/// 代码没有为并发读取去重，调用方应按顺序读取。
struct RemoteTextLineReader {
    handle: Handle,
    state: Mutex<LineReaderState>,
}

#[async_trait]
impl TextLineReader for RemoteTextLineReader {
    async fn read_line(&self, context: &dyn Context) -> Result<Option<TextLine>, FileError> {
        let path = &self.handle.path;
        let signal = context.abort_signal();
        if let Some(aborted) = abort_result::<Option<TextLine>>(signal.as_ref(), Some(path)) {
            return aborted;
        }
        if self.handle.is_closed() {
            return Err(
                FileError::new(FileErrorCode::Invalid, "Text line reader is closed")
                    .with_path(path),
            );
        }
        let result = async {
            // 阶段 1：先从缓冲里切行或处理 EOF；阶段 2：需要时按 offset 读一块；阶段 3：推进
            // offset，把解码结果追加回缓冲。
            loop {
                let offset = {
                    let mut state = lock(&self.state);
                    if let Some(newline) = state.buffered.find('\n') {
                        let text = state.buffered[..newline].to_owned();
                        state.buffered.drain(..newline + 1);
                        return Ok(Some(TextLine {
                            text,
                            terminated: true,
                        }));
                    }
                    if state.ended {
                        if state.buffered.is_empty() {
                            return Ok(None);
                        }
                        let text = std::mem::take(&mut state.buffered);
                        return Ok(Some(TextLine {
                            text,
                            terminated: false,
                        }));
                    }
                    state.offset
                };
                let bytes = self
                    .handle
                    .pread(Some(offset), LINE_CHUNK)
                    .await
                    .map_err(EnvError::Remote)?;
                if let Some(aborted) = abort_result::<Option<TextLine>>(signal.as_ref(), Some(path))
                {
                    return aborted.map_err(EnvError::File);
                }
                let mut state = lock(&self.state);
                state.offset += bytes.len() as u64;
                // 空块表示 daemon 端已到 EOF：冲刷解码器残留的不完整字符并标记结束。
                if bytes.is_empty() {
                    let tail = state.decoder.decode(None);
                    state.buffered.push_str(&tail);
                    state.ended = true;
                } else {
                    let text = state.decoder.decode(Some(&bytes));
                    state.buffered.push_str(&text);
                }
            }
        }
        .await;
        result.map_err(|error| to_file_error(error, Some(path)))
    }

    async fn close(&self, _context: &dyn Context) {
        self.handle.close().await;
        lock(&self.state).buffered.clear();
    }
}

impl RemoteExecutionEnv {
    pub(super) async fn open_text_reader(
        &self,
        path: &str,
        context: &dyn Context,
    ) -> Result<Arc<dyn TextLineReader>, FileError> {
        // 以 `mode: "read"` 打开；打开成功后如果调用方已经 abort，先关闭 daemon 句柄再把
        // aborted 返回，避免把句柄留给调用方。
        let opened = self
            .file_op(
                path,
                context,
                |resolved| {
                    Box::pin(async move {
                        let (handle, _json) =
                            self.open_handle(&resolved, Self::read_mode_json()).await?;
                        Ok(handle)
                    })
                },
                AbortCheck::Before,
            )
            .await?;
        let signal = context.abort_signal();
        if let Some(aborted) =
            abort_result::<Arc<dyn TextLineReader>>(signal.as_ref(), Some(&opened.path))
        {
            opened.close().await;
            return aborted;
        }
        Ok(Arc::new(RemoteTextLineReader {
            handle: opened,
            state: Mutex::new(LineReaderState {
                decoder: StreamDecoder::new(),
                offset: 0,
                buffered: String::new(),
                ended: false,
            }),
        }))
    }

    pub(super) async fn open_remote_binary_reader(
        &self,
        path: &str,
        options: Option<&OpenBinaryReaderOptions>,
        context: &dyn Context,
    ) -> Result<Arc<dyn BinaryReader>, FileError> {
        // `noFollow` 默认 false，字段总会发送；打开后再次检查 abort，已中止时关闭句柄。
        let mut json = Json::new();
        json.insert(
            "noFollow".to_owned(),
            Value::Bool(options.and_then(|options| options.no_follow) == Some(true)),
        );
        let opened = self
            .file_op(
                path,
                context,
                |resolved| {
                    Box::pin(async move {
                        let (handle, _json) = self.open_handle(&resolved, json).await?;
                        Ok(handle)
                    })
                },
                AbortCheck::Before,
            )
            .await?;
        let signal = context.abort_signal();
        if let Some(aborted) =
            abort_result::<Arc<dyn BinaryReader>>(signal.as_ref(), Some(&opened.path))
        {
            opened.close().await;
            return aborted;
        }
        Ok(Arc::new(RemoteBinaryReader { handle: opened }))
    }
}
