//! modes/rpc/jsonl.ts：严格 JSONL 框架（LF-only）与增量 UTF-8 解码。
//!
//! TS: `packages/coding-agent/src/modes/rpc/jsonl.ts`
//! （`serializeJsonLine` / `attachJsonlLineReader`；spec §2.4、§4.1、§4.1.1）。
//!
//! ## 框架规则（spec §4.1）
//!
//! - 记录分隔符只有 `\n`；`\r`、U+2028、U+2029、U+0085、VT、FF 都不是边界。
//! - 每行剥离**一个**尾随 `\r`（`a\r\r\n` -> `a\r`；`a\r\n` -> `a`）。
//! - 空行以 `""` 回调。
//! - 输入结束（`finish`）时若非空，最后一段作为一条记录（无尾随 LF 也输出）。
//! - UTF-8 增量解码：跨 chunk 的不完整序列保留到下一 chunk；`finish` 对被截断的序列补 U+FFFD
//!   （合法前缀整体一个；range 无效的 lead 及其续字节各自一个）。见 §4.1.1 的 15 行表。
//!
//! ## 为什么自己实现而不是用 `encoding_rs`
//!
//! `encoding_rs` 的替换计数与 Node `StringDecoder("utf8")` 在 overlong / 代理区 / 截断 4 字节
//! 序列上不同（spec §4.1.1）。Rust 标准库 `str::from_utf8` 的 `Utf8Error::error_len` 恰好是
//! V8/WHATWG 的 “maximal subpart” 语义：`Some(n)` 是本次无效子段的字节数，`None` 表示输入以
//! 一个未完成的前缀结尾。逐段解码与 V8 的替换结果逐字节一致（由随机分块对拍保证）。
//!
//! ## 缓冲规则必须逐字复刻 `StringDecoder`（不只是替换语义）
//!
//! Node 的 decoder 在**形状**层面决定是否把尾部字节留到下一 chunk（`src/string_decoder.cc`
//! `DecodeData`）：从末尾向前扫最多 3 个 `10xxxxxx` 续字节，若它们前面的 lead 字节
//! （`110xxxxx` / `1110xxxx` / `11110xxx`，**不检查范围**）声明的长度大于已看到的字节数，
//! 就把这段整体留到下一 `write`/`end`。这与“用 `str::from_utf8` 的 `error_len == None`
//! 决定是否保留”不同：`e0 80` 形状上是 3 字节序列的前 2 字节（range 无效），Node 会保留，
//! 而 `from_utf8` 会立刻报错。纯字节输入下最终文本相同，但只要中间插入字符串 chunk
//! （`push_str` 不经过 decoder），替换字符出现的位置就会不同，进而改变行内容与行数。
//! 因此 [`JsonlLineReader`] 精确实现 Node 的两个状态（`pending` + `missing`）。
//!
//! 混合调用 `push_bytes` / `push_str` 时，未完成的字节缓冲独立存在：字符串 chunk 直接并入行
//! 缓冲（TS 的 `typeof chunk === "string"` 分支不经过 decoder）；被保留的字节在下次
//! `push_bytes` 或 `finish` 时产出（位置在该字符串之后）。
//!
//! ## 状态与数据流
//!
//! 输入按 LF 一次性切分。LF 是 ASCII，会结束前面的 UTF-8 序列，因此可以先判断帧长度，
//! 再解码未超限的内容：
//!
//! ```text
//! bytes --(LF 切分与长度检查)--> frames --(decoder: pending/missing)--> UTF-8 lines
//! ```
//!
//! - `pending` + `missing` 是 decoder 的未完成序列（对应 Node 的 `incomplete` 与
//!   `lastNeed`）；只有 `missing == 0` 时才会去解码新字节。
//! - `buffer` 保存“已解码但没有换行”的文本。`push_*` 只返回**本次**因遇到 `\n` 而完成的
//!   行；余下文本留在 `buffer`，直到后续 chunk 或 [`JsonlLineReader::finish`]。
//! - `\n` 本身与它前面的一个 `\r` 被消费掉，不再出现在结果里；其余空白与其它
//!   Unicode 换行符（U+2028 等）按普通字符处理。
//! - 上限按原始 UTF-8 字节计数，排除 LF 和一个尾随 CR。超限帧只报一次错并丢弃至下一个 LF。
//!
//! ## 调用方与错误边界
//!
//! 生产路径是 `rpc_mode` 的输入循环（`crates/kiana-server/src/rpc_mode.rs` 直接
//! `JsonlLineReader::new()` 后逐块 `push_bytes`），因为它需要和 stdin 取消/关停的
//! `select!` 交织。[`pump_jsonl`] 由 `rpc_client` 读取子进程的 stdout 时使用
//! （`crates/kiana-server/src/rpc_client.rs`）；[`attach_jsonl_line_reader`] 是
//! `pump_jsonl` 的 trait-object 适配，当前只有测试与导出面审计在引用
//! （`crates/kiana-server/tests/jsonl_parity.rs`、`tests/export_surface.rs`）。
//!
//! 本模块只做分帧和解码。[`JsonlLineReader::push_bytes`] 同时返回成功的行和
//! [`LineReadError`]。带 `_checked` 的接口按帧顺序返回结果。
//! [`pump_jsonl`] 和 [`pump_jsonl_with_limit`] 将超限报告为 [`std::io::ErrorKind::InvalidData`]。

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};

/// 一次读取的块大小；与语义无关（Node 的流块大小由 `highWaterMark` 决定）。
const READ_CHUNK: usize = 64 * 1024;

/// 默认单行字节上限，与 v3 控制面一致。
pub const DEFAULT_MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

/// JSONL 分帧错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LineReadError {
    /// 一行超过单行字节上限：该帧被丢弃，读取器继续找下一个 LF。
    #[error("JSONL line exceeds the {max_line_bytes}-byte limit")]
    LineTooLong {
        /// 触发的单行字节上限（来自调用方配置或 `DEFAULT_MAX_LINE_BYTES`）。
        max_line_bytes: usize,
    },
}

/// The complete lines and framing errors produced by one input chunk.
///
/// Indexing and iteration expose the successful lines for existing callers. Inspect `errors`
/// for rejected frames, or use [`JsonlLineReader::push_bytes_checked`] to see all outcomes in
/// frame order.
#[derive(Debug, Default, PartialEq, Eq)]
#[must_use = "inspect the lines and framing errors returned for this chunk"]
pub struct LineReadBatch {
    /// 这一块输入中成功切出的完整行（不含换行符）。
    pub lines: Vec<String>,
    /// 这一块输入中被拒绝的帧；与成功行一起按帧顺序产生。
    pub errors: Vec<LineReadError>,
}

impl std::ops::Deref for LineReadBatch {
    type Target = [String];

    fn deref(&self) -> &Self::Target {
        &self.lines
    }
}

impl IntoIterator for LineReadBatch {
    type Item = String;
    type IntoIter = std::vec::IntoIter<String>;

    fn into_iter(self) -> Self::IntoIter {
        self.lines.into_iter()
    }
}

impl PartialEq<Vec<String>> for LineReadBatch {
    fn eq(&self, other: &Vec<String>) -> bool {
        self.errors.is_empty() && self.lines == *other
    }
}

/// `serializeJsonLine(value)`：`JSON.stringify(value)` + 单个 `\n`。
///
/// TS: `jsonl.ts#serializeJsonLine`。数字格式/字符串转义/键序全部走
/// [`kiana_json::js_object::stringify`]（`docs/wiki/reference/ARCHITECTURE.md` §4.3）。
///
/// TS 的顶层 `undefined`/函数/symbol 会得到 `"undefined\n"`；[`Value`] 无法表示这些值，
/// 因此 Rust 侧不存在该分支。
pub fn serialize_json_line(value: &Value) -> String {
    let mut line = kiana_json::js_object::stringify(value);
    line.push('\n');
    line
}

/// LF-only 的增量 JSONL 读取器（TS: `attachJsonlLineReader` 的 `buffer` + `StringDecoder`）。
///
/// 每次 `push_*` 返回本次新产生的完整行；`finish` 返回剩余的最后一行（若有）。
#[derive(Debug)]
pub struct JsonlLineReader {
    /// 已解码、尚未遇到 `\n` 的文本。
    buffer: String,
    /// decoder 的 incomplete-character buffer：形状上跨 chunk 序列已收到的前缀。
    pending: Vec<u8>,
    /// decoder 还需要多少个续字节才能完成 `pending` 里的序列（Node `StringDecoder.lastNeed`）。
    missing: usize,
    /// 已提交到 `buffer` 的原始字节数，不含 decoder 中的 `pending`。
    line_bytes: usize,
    max_line_bytes: usize,
    discarding: bool,
}

impl Default for JsonlLineReader {
    fn default() -> Self {
        Self::with_max_line_bytes(DEFAULT_MAX_LINE_BYTES)
    }
}

/// Node `StringDecoder` 在单个 chunk 末尾保留未完成序列的起点与缺失字节数。
///
/// 逐行对应 `src/string_decoder.cc` 的向后扫描：只按位掩码判断形状，不做范围校验；
/// 遇到 4 个以上续字节、扫到下标 0、或 lead 字节形状无效时保留 0 字节。
///
/// 返回 `(tail_start, missing)`：`tail_start` 之前可以安全解码，`tail_start..` 是应留到
/// 下一 chunk 的前缀，`missing` 是完成该前缀还差的续字节数。`missing == 0` 时
/// `tail_start == data.len()`（即没有任何字节需要保留）。末字节是 ASCII 时走快路径直接
/// 返回，避免常见情况下进入扫描循环。
fn scan_incomplete_tail(data: &[u8]) -> (usize, usize) {
    let len = data.len();
    if len == 0 || data[len - 1] & 0x80 == 0 {
        return (len, 0);
    }
    let mut buffered = 0usize;
    let mut index = len - 1;
    loop {
        buffered += 1;
        if data[index] & 0xC0 == 0x80 {
            if buffered >= 4 || index == 0 {
                return (len, 0);
            }
            index -= 1;
            continue;
        }
        let needed = if data[index] & 0xE0 == 0xC0 {
            2
        } else if data[index] & 0xF0 == 0xE0 {
            3
        } else if data[index] & 0xF8 == 0xF0 {
            4
        } else {
            return (len, 0);
        };
        if buffered >= needed {
            return (len, 0);
        }
        return (index, needed - buffered);
    }
}

impl JsonlLineReader {
    /// 新建空读取器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 新建读取器，限制每行移除分隔符及一个尾随 CR 后的原始字节数。
    pub fn with_max_line_bytes(max_line_bytes: usize) -> Self {
        Self {
            buffer: String::new(),
            pending: Vec::new(),
            missing: 0,
            line_bytes: 0,
            max_line_bytes,
            discarding: false,
        }
    }

    /// Returns the complete lines and structured framing errors from this chunk.
    ///
    /// Each oversized frame produces one error. Reading resumes at the next LF.
    pub fn push_bytes(&mut self, bytes: &[u8]) -> LineReadBatch {
        let mut batch = LineReadBatch::default();
        for frame in self.push_bytes_checked(bytes) {
            match frame {
                Ok(line) => batch.lines.push(line),
                Err(error) => batch.errors.push(error),
            }
        }
        batch
    }

    /// 喂入字节，按帧顺序返回完整行与超限错误。
    ///
    /// 每条超限帧只产生一次错误。跨块丢弃其余字节直至 LF，随后恢复分帧。
    pub fn push_bytes_checked(&mut self, bytes: &[u8]) -> Vec<Result<String, LineReadError>> {
        self.push_segments(bytes, true)
    }

    /// Returns completed lines from a string chunk. Use [`Self::push_str_checked`] to receive
    /// errors for oversized frames.
    pub fn push_str(&mut self, text: &str) -> Vec<String> {
        self.push_str_checked(text)
            .into_iter()
            .filter_map(Result::ok)
            .collect()
    }

    /// Returns lines and framing errors from a string chunk in frame order.
    ///
    /// String input is already UTF-8. Any pending decoder bytes are emitted on the next byte
    /// chunk or at EOF, following Node's mixed-input behavior.
    pub fn push_str_checked(&mut self, text: &str) -> Vec<Result<String, LineReadError>> {
        self.push_segments(text.as_bytes(), false)
    }

    /// Returns the final line if it fits the limit. Use [`Self::finish_checked`] to receive
    /// an error when the final frame is oversized.
    pub fn finish(&mut self) -> Vec<String> {
        self.finish_checked()
            .into_iter()
            .filter_map(Result::ok)
            .collect()
    }

    /// 输入结束，返回残留行或超限错误。已经报告过的超限帧会直接丢弃。
    pub fn finish_checked(&mut self) -> Vec<Result<String, LineReadError>> {
        if std::mem::take(&mut self.discarding) {
            return Vec::new();
        }
        match self.append_segment(&[], true, true) {
            Err(error) => vec![Err(error)],
            Ok(()) if self.buffer.is_empty() => Vec::new(),
            Ok(()) => vec![Ok(self.take_line())],
        }
    }

    /// 只扫描本块中的 LF，已完成的行直接移出缓冲，无需搬移尚未处理的前缀。
    fn push_segments(&mut self, input: &[u8], decode: bool) -> Vec<Result<String, LineReadError>> {
        let mut lines = Vec::new();
        for segment in input.split_inclusive(|&byte| byte == b'\n') {
            let complete = segment.last() == Some(&b'\n');
            if self.discarding {
                self.discarding = !complete;
                continue;
            }
            let data = &segment[..segment.len() - usize::from(complete)];
            match self.append_segment(data, complete, decode) {
                Ok(()) if complete => lines.push(Ok(self.take_line())),
                Ok(()) => {}
                Err(error) => {
                    self.discarding = !complete;
                    lines.push(Err(error));
                }
            }
        }
        lines
    }

    fn append_segment(
        &mut self,
        data: &[u8],
        complete: bool,
        decode: bool,
    ) -> Result<(), LineReadError> {
        let pending = if decode { self.pending.len() } else { 0 };
        let trailing_cr = data
            .last()
            .map_or(pending == 0 && self.buffer.ends_with('\r'), |&b| b == b'\r');
        let line_bytes = self
            .line_bytes
            .saturating_add(pending)
            .saturating_add(data.len());
        if line_bytes.saturating_sub(usize::from(trailing_cr)) > self.max_line_bytes {
            self.buffer = String::new();
            self.pending.clear();
            self.missing = 0;
            self.line_bytes = 0;
            return Err(LineReadError::LineTooLong {
                max_line_bytes: self.max_line_bytes,
            });
        }
        if decode {
            self.decode_bytes(data);
            if complete {
                self.flush_pending();
            }
            self.line_bytes = line_bytes - self.pending.len();
        } else {
            // 来源是合法 UTF-8 的字符串，且分割点 LF 一定在字符边界。
            self.buffer
                .push_str(std::str::from_utf8(data).expect("valid UTF-8 string segment"));
            self.line_bytes = line_bytes;
        }
        Ok(())
    }

    /// 从当前缓冲中移出一行并剥离一个尾随 CR，保留独立的解码器状态。
    fn take_line(&mut self) -> String {
        self.line_bytes = 0;
        let mut line = std::mem::take(&mut self.buffer);
        if line.ends_with('\r') {
            line.pop();
        }
        line
    }

    /// 增量解码一个不包含 LF 的字节段（TS: `decoder.write(chunk)` 分支）。
    ///
    /// 复刻 `StringDecoder::DecodeData` 的两段逻辑：先用新字节补完上一 chunk 留下的
    /// `pending`（遇到非续字节就提前结束该序列），再对剩余数据做一次“尾部是否可能不完整”
    /// 的向后扫描。
    ///
    /// 顺序不可交换：必须先补完旧序列，否则旧 `pending` 会被新字节的形状判断覆盖。第一阶段
    /// 若在新字节里遇到非续字节（`broken`），说明旧序列已确定无效，此时旧前缀立即按替换规则
    /// 落地，而**这个非续字节本身**必须留给第二阶段重新当作候选 lead。
    fn decode_bytes(&mut self, bytes: &[u8]) {
        let mut data = bytes;

        // 阶段 1：补完上一 chunk 留下的未完成序列。
        if self.missing > 0 {
            let limit = data.len().min(self.missing);
            let mut consumed = 0;
            let mut broken = false;
            while consumed < limit {
                if data[consumed] & 0xC0 != 0x80 {
                    // 期望续字节却遇到新字符：结束旧序列，新字节留给后面的扫描。
                    self.missing = 0;
                    self.pending.extend_from_slice(&data[..consumed]);
                    data = &data[consumed..];
                    broken = true;
                    break;
                }
                consumed += 1;
            }
            if !broken {
                let found = data.len().min(self.missing);
                self.pending.extend_from_slice(&data[..found]);
                data = &data[found..];
                self.missing -= found;
            }
            if self.missing == 0 {
                self.flush_pending();
            }
        }

        // 阶段 2：新字节（或阶段 1 剩下的部分）里可能又有“形状上未完成”的尾部。
        // `tail_start` 之前立即解码，之后最多 3 字节留到下一 chunk。
        if !data.is_empty() && self.missing == 0 {
            let (tail_start, missing) = scan_incomplete_tail(data);
            self.decode_all(&data[..tail_start]);
            if tail_start < data.len() {
                self.pending.extend_from_slice(&data[tail_start..]);
                self.missing = missing;
            }
        }
    }

    /// 解码并清空 `pending`（Node：`MakeString(incomplete, buffered)` / `FlushData`）。
    ///
    /// 序列完整、确定无效或到达 LF/EOF 时，残留前缀交给 [`Self::decode_all`] 按替换规则收尾。
    fn flush_pending(&mut self) {
        if self.pending.is_empty() {
            self.missing = 0;
            return;
        }
        let pending = std::mem::take(&mut self.pending);
        self.missing = 0;
        self.decode_all(&pending);
    }

    /// 按 V8/WHATWG maximal-subpart 规则把一段字节解码进 `buffer`。
    ///
    /// 末尾未完成的前缀在这种情况下是**最终**的（不会再有后续字节），因此只补一个 U+FFFD；
    /// 无效子段每个补一个。
    ///
    /// 循环语义：`str::from_utf8` 一次只报告第一个错误，处理完就继续下一轮；`error_len()`
    /// 返回 `None` 表示“输入以不完整前缀结尾”，此时补一个 U+FFFD 后直接返回（合法的前缀
    /// 已写完）。`valid_up_to` 之前的字节由标准库保证合法，`expect` 因此不会触发。
    fn decode_all(&mut self, mut bytes: &[u8]) {
        loop {
            match std::str::from_utf8(bytes) {
                Ok(text) => {
                    self.buffer.push_str(text);
                    return;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    // `valid_up_to` 之前保证是合法 UTF-8。
                    self.buffer.push_str(
                        std::str::from_utf8(&bytes[..valid]).expect("valid_up_to is valid UTF-8"),
                    );
                    self.buffer.push('\u{FFFD}');
                    match error.error_len() {
                        Some(len) => bytes = &bytes[valid + len..],
                        None => return,
                    }
                }
            }
        }
    }
}

/// Pumps JSONL with the default 8 MiB frame limit.
pub async fn pump_jsonl<R, F>(reader: &mut R, on_line: &mut F) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    F: FnMut(String),
{
    pump_jsonl_with_limit(reader, DEFAULT_MAX_LINE_BYTES, on_line).await
}

/// Pumps JSONL with a caller-selected limit such as the negotiated `max_line_bytes`.
///
/// EOF 时调用 [`JsonlLineReader::finish_checked`]，因此无尾随 LF 的最后一行也会回调。
///
/// 每读满一块（`READ_CHUNK`，64 KiB；不足时按实际读取量）就按块内顺序回调。回调是同步的
/// `FnMut`，因此 `on_line` 中的耗时操作会阻塞后续读取——需要背压时由调用方在回调里处理。
/// 底层读错误直接返回。首条超限帧以 [`std::io::ErrorKind::InvalidData`] 返回，此前完成的
/// 行已回调。需要逐帧处理错误并恢复的调用方可使用 [`JsonlLineReader::push_bytes_checked`]。
pub async fn pump_jsonl_with_limit<R, F>(
    reader: &mut R,
    max_line_bytes: usize,
    on_line: &mut F,
) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    F: FnMut(String),
{
    let invalid_data = |error| std::io::Error::new(std::io::ErrorKind::InvalidData, error);
    let mut line_reader = JsonlLineReader::with_max_line_bytes(max_line_bytes);
    let mut chunk = vec![0u8; READ_CHUNK];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        for line in line_reader.push_bytes_checked(&chunk[..read]) {
            on_line(line.map_err(invalid_data)?);
        }
    }
    for line in line_reader.finish_checked() {
        on_line(line.map_err(invalid_data)?);
    }
    Ok(())
}

/// [`pump_jsonl`] 的 trait-object 适配（spec §2.9 要求暴露的
/// `attach_jsonl_line_reader` 名字）。
///
/// 与 TS 的 `attachJsonlLineReader` 不同：TS 返回 detach 闭包并让流继续运行；Rust 侧把
/// “持续读取”表达为一个 pump 到 EOF 的 future，取消由调用方丢弃/取消 task 实现。
/// 参数是 `&mut dyn FnMut(String)`，因此可以和泛型版本 [`pump_jsonl`] 共享实现；这里的
/// 适配闭包只做一次转发，不持有额外状态。
pub async fn attach_jsonl_line_reader<R>(
    reader: &mut R,
    on_line: &mut dyn FnMut(String),
) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
{
    let mut adapter = |line: String| on_line(line);
    pump_jsonl(reader, &mut adapter).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serialize_json_line_appends_one_lf() {
        let line = serialize_json_line(&json!({"a": 1}));
        assert_eq!(line, "{\"a\":1}\n");
    }

    #[test]
    fn reader_strips_exactly_one_cr() {
        let mut reader = JsonlLineReader::new();
        assert_eq!(reader.push_str("a\r\r\n"), vec!["a\r".to_string()]);
    }
}
