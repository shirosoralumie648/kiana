use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::auth_provider::McpTransportError;
use crate::transports::DEFAULT_MAX_MESSAGE_BYTES;

use super::utf8::Utf8Decoder;

/// `SseEvent`：一个已派发的事件，只含存在的字段（空串的 `event`/`id` 被省略）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SseEvent {
    /// `event:` 字段（空串被省略）。
    pub event: Option<String>,
    /// `data:` 行以 `\n` 连接。
    pub data: String,
    /// `id:` 字段（空串被省略）。
    pub id: Option<String>,
}

/// `onEvent(event)`（返回 `Err` 时中断解析并向上传播，与 TS 的抛出等价）。
///
/// 回调在解析器内部**同步**调用（不 await）；`Err` 会让 [`consume_sse_stream`] 立即返回，
/// 同一 chunk 里尚未处理的行与剩余字节都不再解析。
pub type SseEventHandler = Arc<dyn Fn(SseEvent) -> Result<(), McpTransportError> + Send + Sync>;

/// `onId?(id)`。
///
/// 每个通过校验（值不含 NUL）的 `id:` 字段都会调用它，**早于**该事件派发；没有 `data`
/// 的事件也会调用（这正是恢复点的来源）。回调没有错误通道，无法中断解析。
pub type SseIdHandler = Arc<dyn Fn(&str) + Send + Sync>;

/// `onRetry?(delayMs)`（超长数字可能解析为 `Infinity`）。
///
/// 只在值匹配 `/^\d+$/` 时调用，单位毫秒；超长数字串得到 `f64::INFINITY`。与 `id` 一样，
/// 回调在解析该行时立即触发，早于事件派发；它没有错误通道。
pub type SseRetryHandler = Arc<dyn Fn(f64) + Send + Sync>;

/// `ConsumeSseOptions`。
///
/// [`consume_sse_stream`] 的全部配置。三个回调都是 `Arc<dyn Fn …>`：解析器在异步读循环里
/// 持有它们直到流结束（EOF、超限或取消），因此必须是 `Send + Sync`。`on_event` 可以失败并
/// 终止解析；`on_id`/`on_retry` 没有错误通道。未给出 `max_event_bytes` 时使用
/// [`DEFAULT_MAX_MESSAGE_BYTES`](crate::transports::DEFAULT_MAX_MESSAGE_BYTES)（16 MiB）。
#[derive(Default)]
pub struct ConsumeSseOptions {
    /// `maxEventBytes ?? 16 MiB`。
    pub max_event_bytes: Option<usize>,
    /// 每个已派发事件调用一次。
    pub on_event: Option<SseEventHandler>,
    /// 每个完整事件块中的最后一个 `id` 字段触发一次，包括无 data 的预备事件。
    pub on_id: Option<SseIdHandler>,
    /// 每个合法 `retry` 字段，单位毫秒。
    pub on_retry: Option<SseRetryHandler>,
    /// 取消：Node 里 `AbortSignal` 会中止响应体读取，因此在读循环里 select 它。
    ///
    /// 被取消时 [`consume_sse_stream`] 返回 `Ok(())` 且**不**派发 `on_event`（剩下的数据已不可读），
    /// 与 `fetch` 抛 `AbortError` 后被上层当作流结束的行为一致。
    pub cancel: Option<CancellationToken>,
}

impl ConsumeSseOptions {
    /// 只有 `on_event` 的最小配置。
    pub fn new<F>(on_event: F) -> Self
    where
        F: Fn(SseEvent) -> Result<(), McpTransportError> + Send + Sync + 'static,
    {
        ConsumeSseOptions {
            on_event: Some(Arc::new(on_event)),
            ..ConsumeSseOptions::default()
        }
    }
}

impl std::fmt::Debug for ConsumeSseOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsumeSseOptions")
            .field("max_event_bytes", &self.max_event_bytes)
            .field("on_event", &self.on_event.is_some())
            .field("on_id", &self.on_id.is_some())
            .field("on_retry", &self.on_retry.is_some())
            .field("cancel", &self.cancel.is_some())
            .finish()
    }
}

// ---------------------------------------------------------------------------
// consumeSseStream
// ---------------------------------------------------------------------------

/// `consumeSseStream(stream, options)`：解析 WHATWG SSE 子集（§17.1）。
///
/// 必须遵守的规则：
/// - 每行剥掉**一个**尾随 `\r`；空行派发；`:` 开头是注释；`field: value` 里冒号后的一个空格被剥掉；
///   没有冒号时整行是字段名、值为空串。
/// - `data` 行以 `\n` 连接；`dataBytes` 只累计 `data` 值（多行时每行再加 1 个 `\n`），
///   逐行检查超限，且每个 chunk 处理完完整行后再检查一次未换行的缓冲。
/// - `id` 含 NUL 时忽略，并且只在空行结束事件块时更新恢复点；`retry` 只接受 ASCII 数字。
/// - `dispatch()` 清空 event/id；空串的 event/id 不出现在事件里。
/// - EOF 时丢弃尚未以空行结束的事件块。
///
/// 错误：超限时 `MCP SSE event exceeds {max} bytes`；`on_event` 的错误原样向上传播。
///
/// 输入是字节块流；`Ok(())` 表示读到 EOF 或 `cancel` 被触发，`Err` 来自底层流、超限或
/// `on_event` 的返回值。解析状态（解码器、未成行的缓冲、当前事件字段）都封装在 `SseParser`
/// 里，本函数只负责"读一块 → 解码 → 切行 → 检查上限"的顺序。
pub async fn consume_sse_stream(
    mut stream: crate::auth_provider::FetchByteStream,
    options: ConsumeSseOptions,
) -> Result<(), McpTransportError> {
    use futures_core::Stream;

    let mut parser = SseParser::new(options);
    loop {
        let next = std::future::poll_fn(|cx| std::pin::Pin::new(&mut stream).poll_next(cx));
        let item = match &parser.cancel {
            Some(cancel) => {
                // 取消优先：`close()` 之后立即结束读循环，与 Node 里流被 abort 后读到 EOF 等价。
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Ok(()),
                    item = next => item,
                }
            }
            None => next.await,
        };
        let Some(chunk) = item else { break };
        // 读错误（连接在体中途断开）：TS 的 `reader.read()` reject，这里同样向上传播，
        // 由重连状态机的 `isRetryable` 分类（`reqwest` 的体错误被映射成 `TypeError`）。
        let chunk = chunk?;
        // 解码是流式的：跨 chunk 的多字节序列留在 parser 的解码器里，不在这里拼接。
        parser.push_decoded(&chunk);
        // 先处理所有完整行（`data` 行在这里逐行检查超限）。
        parser.drain_lines()?;
        // 再检查没有任何换行的残留缓冲：TS 在每次 read 之后做同样的 `byteLength` 检查。
        if parser.buffered_bytes() > parser.max_event_bytes {
            return Err(parser.exceeds());
        }
    }
    Ok(())
}

/// `consumeSseStream` 的状态机（把 TS 的闭包拆成方法，语义一一对应）。
///
/// 一段输入的固定处理顺序：解码（跨 chunk 的字节挂在 `decoder` 里）→ 追加到 `buffered`
/// → 按 `\n` 切行逐条 `process_line` → 每次 chunk 结束检查剩余缓冲的字节数。`dispatch`
/// 是唯一重置事件状态的地方：`event_name`/`event_id`/`data_lines`/`data_bytes` 在派发后
/// 或空行无 data 时清空；`buffered` 只在行被消费时前移。
struct SseParser {
    /// 实际使用的上限（选项缺省时是 16 MiB）。
    max_event_bytes: usize,
    on_event: Option<SseEventHandler>,
    on_id: Option<SseIdHandler>,
    on_retry: Option<SseRetryHandler>,
    cancel: Option<CancellationToken>,
    /// 跨 chunk 的流式 UTF-8 解码器（见 `Utf8Decoder`）。
    decoder: Utf8Decoder,
    /// 已解码但尚未按行切分的文本；完整行处理后立即移除。
    buffered: String,
    /// 当前事件的 `event:` 值（`dispatch` 清空）。
    event_name: Option<String>,
    /// 当前事件的 `id:` 值（`dispatch` 清空；含 NUL 的 id 被忽略）。
    event_id: Option<String>,
    /// 当前事件的 `data:` 值集合，派发时以 `\n` 连接。
    data_lines: Vec<String>,
    /// 当前事件已累计的 data 字节数（含多行之间的 `\n`），用于逐行超限检查。
    data_bytes: usize,
}

impl SseParser {
    fn new(options: ConsumeSseOptions) -> Self {
        SseParser {
            max_event_bytes: options.max_event_bytes.unwrap_or(DEFAULT_MAX_MESSAGE_BYTES),
            on_event: options.on_event,
            on_id: options.on_id,
            on_retry: options.on_retry,
            cancel: options.cancel,
            decoder: Utf8Decoder::new(),
            buffered: String::new(),
            event_name: None,
            event_id: None,
            data_lines: Vec::new(),
            data_bytes: 0,
        }
    }

    /// 超限错误（`MCP SSE event exceeds {max} bytes`）。
    fn exceeds(&self) -> McpTransportError {
        McpTransportError::new(format!(
            "MCP SSE event exceeds {} bytes",
            self.max_event_bytes
        ))
    }

    /// `buffered += decoder.decode(value, { stream: true })`。
    fn push_decoded(&mut self, chunk: &[u8]) {
        let text = self.decoder.decode(chunk);
        self.buffered.push_str(&text);
    }

    /// `Buffer.byteLength(buffered)`（UTF-8 字节数）。
    fn buffered_bytes(&self) -> usize {
        self.buffered.len()
    }

    /// 处理所有完整行（`while (newline >= 0)`）。
    fn drain_lines(&mut self) -> Result<(), McpTransportError> {
        while let Some(newline) = self.buffered.find('\n') {
            let line: String = self.buffered[..newline].to_owned();
            self.buffered.drain(..newline + 1);
            self.process_line(&line)?;
        }
        Ok(())
    }

    /// `processLine(rawLine)`。
    ///
    /// 字段名区分大小写：只有小写的 `data`/`event`/`id`/`retry` 生效，未知字段与 `:` 注释行
    /// 都被忽略（不报错）。
    fn process_line(&mut self, raw_line: &str) -> Result<(), McpTransportError> {
        // 每行最多剥掉**一个**尾随 `\r`。
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            return Ok(());
        }
        let (field, mut value) = match line.find(':') {
            Some(colon) => (&line[..colon], &line[colon + 1..]),
            None => (line, ""),
        };
        if let Some(rest) = value.strip_prefix(' ') {
            value = rest;
        }
        match field {
            "data" => {
                // `Buffer.byteLength(value) + (dataLines.length > 0 ? 1 : 0)`
                self.data_bytes += value.len() + usize::from(!self.data_lines.is_empty());
                if self.data_bytes > self.max_event_bytes {
                    return Err(self.exceeds());
                }
                self.data_lines.push(value.to_owned());
            }
            "event" => self.event_name = Some(value.to_owned()),
            "id" => {
                if !value.contains('\0') {
                    self.event_id = Some(value.to_owned());
                }
            }
            "retry" => {
                if let (Some(delay), Some(on_retry)) = (parse_sse_retry(value), &self.on_retry) {
                    on_retry(delay);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `dispatch()`：没有 data 行时只清 event/id；否则派发并重置全部状态。
    fn dispatch(&mut self) -> Result<(), McpTransportError> {
        let id = self.event_id.take();
        if let (Some(id), Some(on_id)) = (&id, &self.on_id) {
            on_id(id);
        }
        let event = self.event_name.take();
        if self.data_lines.is_empty() {
            return Ok(());
        }
        let message = SseEvent {
            // 空字符串的 event/id 被省略（TS 的 `eventName ? {...} : {}`）。
            event: event.filter(|name| !name.is_empty()),
            data: self.data_lines.join("\n"),
            id: id.filter(|id| !id.is_empty()),
        };
        self.data_lines.clear();
        self.data_bytes = 0;
        match &self.on_event {
            Some(on_event) => on_event(message),
            None => Ok(()),
        }
    }
}

/// `/^\d+$/` + `Number(value)`。
///
/// 不能用 `str::parse::<u64>()`：它接受前导 `+`（`"+5"` → `Ok(5)`），而 JS 的正则不接受
/// （§30.28，最容易漏的一处）。超长数字串在 JS 里是 `Infinity`——这里同样返回 `f64::INFINITY`
/// （重连状态机会把等待时间限制在安全区间）。
pub(super) fn parse_sse_retry(value: &str) -> Option<f64> {
    if value.is_empty() {
        return None;
    }
    // 只接受 ASCII 数字；JS 的 `\d` 是 ASCII-only（不是 Unicode 数字）。
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // `Number("0012")` = 12；溢出时是 `Infinity`（`f64` 的解析也给出 `inf`）。
    Some(value.parse::<f64>().unwrap_or(f64::INFINITY))
}
