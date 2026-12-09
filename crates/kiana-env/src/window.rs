//! Durable's output window (`ShellExecOptions.window`, `ShellOutputInfo.skipped`): undelivered command output is held
//! and coalesced; text followed by more than the window (by a byte or a line) can never be in the caller's tail and is
//! replaced by counts. Delivery follows the caller's commit pace, and waits while an earlier frame is still unsent.
//!
//! `Pending` belongs to one request thread. It counts decoded UTF-8 bytes and LF-delimited lines.

use crate::errors::Failure;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const MAX_WINDOW_BYTES: usize = 16 * 1024 * 1024;
const MAX_INTERVAL: Duration = Duration::from_secs(10 * 365 * 24 * 60 * 60);

/// 输出窗口参数（对应 Durable 的 `ShellExecOptions.window`）。
///
/// 四个字段都来自请求 JSON 且必须存在：
/// - `max_bytes`：调用方关心的尾部字节数上限；
/// - `max_lines`：调用方关心的尾部行数上限（按 `\n` 计数）；
/// - `min_interval`：两次交付之间的最小间隔（由 `minIntervalMs` 换算）；
/// - `bytes_per_second`：限速，基准至少为 1.0 字节/秒。
#[derive(Clone, Copy)]
pub struct Window {
    /// 调用方关心的尾部字节数上限。
    pub max_bytes: usize,
    /// 调用方关心的尾部行数上限（按 `\n` 计数）。
    pub max_lines: usize,
    /// 两次交付之间的最小时间间隔。
    pub min_interval: Duration,
    /// 限速（字节/秒），至少 1.0。
    pub bytes_per_second: f64,
}

impl Window {
    /// Parse a supplied window. All four fields are required.
    pub fn from_json(json: &Value) -> Result<Window, Failure> {
        let fields = json
            .as_object()
            .ok_or_else(|| Failure::new("EINVAL", "exec window must be an object"))?;
        let invalid = |field, requirement| {
            Failure::new(
                "EINVAL",
                format!("exec window.{field} must be {requirement}"),
            )
        };
        let integer = |field| {
            fields
                .get(field)
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| invalid(field, "a non-negative integer in range"))
        };
        let nonnegative = |field| {
            fields
                .get(field)
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite() && *n >= 0.0)
                .ok_or_else(|| invalid(field, "a non-negative finite number"))
        };
        let max_bytes = integer("maxBytes")?;
        if max_bytes > MAX_WINDOW_BYTES {
            return Err(invalid("maxBytes", "at most 16 MiB (16777216 bytes)"));
        }
        let min_interval = Duration::try_from_secs_f64(nonnegative("minIntervalMs")? / 1000.0)
            .ok()
            .filter(|duration| *duration <= MAX_INTERVAL)
            .ok_or_else(|| invalid("minIntervalMs", "at most ten years in milliseconds"))?;
        Ok(Window {
            max_bytes,
            max_lines: integer("maxLines")?,
            min_interval,
            bytes_per_second: nonnegative("bytesPerSecond")?.max(1.0),
        })
    }
}

/// Output omitted since the previous delivery, both in total and by stream.
#[derive(Default)]
pub(super) struct Skipped {
    total: Counts,
    stdout: Counts,
    stderr: Counts,
}

#[derive(Default)]
struct Counts {
    bytes: u64,
    newlines: u64,
    ends_with_newline: bool,
}

impl Counts {
    fn add(&mut self, bytes: usize, newlines: usize, ends_with_newline: bool) {
        self.bytes = self.bytes.saturating_add(bytes as u64);
        self.newlines = self.newlines.saturating_add(newlines as u64);
        self.ends_with_newline = ends_with_newline;
    }

    fn to_json(&self) -> Value {
        json!({
            "bytes": self.bytes,
            "newlines": self.newlines,
            "endsWithNewline": self.ends_with_newline,
        })
    }
}

impl Skipped {
    pub(super) fn add_metadata(self, frame: &mut Value) {
        frame["skipped"] = self.total.to_json();
        frame["stdout_skipped"] = self.stdout.to_json();
        frame["stderr_skipped"] = self.stderr.to_json();
    }
}

/// One output event: its stream, text, and the output omitted right before it.
pub struct Event {
    /// 输出流名：`"stdout"` 或 `"stderr"`。
    pub stream: &'static str,
    /// 本次交付的文本（已解码的 UTF-8）。
    pub text: String,
    /// 紧挨在 `text` 之前被省略的输出统计；没有省略时为 `None`。
    pub(super) skipped: Option<Skipped>,
}

/// 一个命令尚未交付的输出缓冲区。
///
/// 生命周期（见 `exec::run`）：`Pending::new` → 多次 `push` → `take` 生成事件 → 循环往复，
/// 直到命令结束。它只在持有它的请求线程内被访问，不跨线程共享。
pub struct Pending {
    window: Window,
    /// Undelivered text in arrival order, by stream.
    segments: VecDeque<(&'static str, String)>,
    /// 待交付文本的总字节数与换行数，用于快速判断是否需要 `trim` 以及计算交付节奏。
    bytes: usize,
    newlines: usize,
    /// 自上次 `take` 以来被省略文本的累计统计；`take` 时取走。
    skipped: Option<Skipped>,
    /// 下一次允许交付的时间点；由上一次 `take` 按窗口限速推进。
    next_send: Instant,
}

// 按 `\n` 字节计数：UTF-8 的多字节字符不会包含 0x0A，所以按字节扫描与按字符判断等价。
fn newline_count(text: &str) -> usize {
    text.bytes().filter(|byte| *byte == b'\n').count()
}

impl Pending {
    /// 创建空缓冲区；`next_send` 初始为当前时刻，因此首次交付不被 `min_interval` 延迟。
    pub fn new(window: Window) -> Pending {
        Pending {
            window,
            segments: VecDeque::new(),
            bytes: 0,
            newlines: 0,
            skipped: None,
            next_send: Instant::now(),
        }
    }

    /// 是否没有待交付文本。只检查 `segments`：按 `trim` 的保留条件，产生 `skipped` 时一定还留有文本。
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// When the next delivery may happen.
    ///
    /// 值是上一次 `take` 计算出的时间点；没有待交付内容时 `exec` 不会查询它。
    pub fn next_send(&self) -> Instant {
        self.next_send
    }

    /// 追加一段已解码文本，并按需触发截断。
    ///
    /// 相邻且同流的文本直接拼接到最后一个片段，避免每块输出都产生一个事件；同时累加字节与换行数。
    /// 为摊薄扫描成本，只有累计超过约 4 个窗口（字节或行任一维度）时才调用 `trim`。
    pub fn push(&mut self, stream: &'static str, text: String) {
        if text.is_empty() {
            return;
        }
        self.bytes += text.len();
        self.newlines += newline_count(&text);
        match self.segments.back_mut() {
            Some((last, existing)) if *last == stream => existing.push_str(&text),
            _ => self.segments.push_back((stream, text)),
        }
        // Trimming costs a pass over the held text; do it once a few windows have accumulated.
        if self.bytes > self.window.max_bytes.saturating_add(1).saturating_mul(4)
            || self.newlines > self.window.max_lines.saturating_add(1).saturating_mul(4)
        {
            self.trim();
        }
    }

    /// Whether the text after a cut still proves the cut text is outside the window.
    ///
    /// 只要"剩下的文本"自身超过任一窗口上限，它之前的文本就不可能出现在调用方保留的尾部：
    /// 字节超限说明前面的内容距离末尾超过 `maxBytes`；行数超限说明距离末尾超过 `maxLines` 行。
    fn proves(&self, bytes: usize, newlines: usize) -> bool {
        bytes > self.window.max_bytes || newlines > self.window.max_lines
    }

    /// Remove whole segments first, then the provably excluded prefix of the first remaining segment.
    fn trim(&mut self) {
        while self.segments.len() > 1 {
            let (stream, first) = &self.segments[0];
            let stream = *stream;
            let (bytes, newlines) = (first.len(), newline_count(first));
            if !self.proves(self.bytes - bytes, self.newlines - newlines) {
                break;
            }
            let ends_with_newline = first.ends_with('\n');
            self.segments.pop_front();
            self.record_skip(stream, bytes, newlines, ends_with_newline);
        }

        let cut = self.prefix_to_trim();
        if cut > 0 {
            let (stream, first) = &mut self.segments[0];
            let stream = *stream;
            let prefix = &first[..cut];
            let (newlines, ends_with_newline) = (newline_count(prefix), prefix.ends_with('\n'));
            drop(first.drain(..cut));
            if first.is_empty() {
                self.segments.pop_front();
            }
            self.record_skip(stream, cut, newlines, ends_with_newline);
        }
    }

    fn prefix_to_trim(&self) -> usize {
        let first = &self.segments[0].1;
        let rest_bytes = self.bytes - first.len();
        let rest_newlines = self.newlines - newline_count(first);
        let keep_bytes = self
            .window
            .max_bytes
            .saturating_add(1)
            .saturating_sub(rest_bytes);
        let by_bytes = first.floor_char_boundary(first.len().saturating_sub(keep_bytes));
        let keep_lines = self
            .window
            .max_lines
            .saturating_add(1)
            .saturating_sub(rest_newlines);
        if keep_lines == 0 {
            return first.len();
        }
        let by_lines = first
            .bytes()
            .enumerate()
            .rev()
            .filter_map(|(index, byte)| (byte == b'\n').then_some(index))
            .nth(keep_lines - 1)
            .unwrap_or_default();
        by_bytes.max(by_lines)
    }

    fn record_skip(
        &mut self,
        stream: &str,
        bytes: usize,
        newlines: usize,
        ends_with_newline: bool,
    ) {
        self.bytes -= bytes;
        self.newlines -= newlines;
        let skipped = self.skipped.get_or_insert_with(Skipped::default);
        skipped.total.add(bytes, newlines, ends_with_newline);
        let per_stream = if stream == "stderr" {
            &mut skipped.stderr
        } else {
            &mut skipped.stdout
        };
        per_stream.add(bytes, newlines, ends_with_newline);
    }

    /// Deliver retained segments in order, with the skip counts on the first event only.
    ///
    /// 同时重置计数并按本次交付量设置 `next_send`：至少等待 `min_interval`，且按
    /// `min(delivered, max_bytes) / bytes_per_second` 估算这批数据发完所需时间。
    pub fn take(&mut self) -> Vec<Event> {
        // 取走待发片段，结构立刻可以继续接收新数据。
        let segments = std::mem::take(&mut self.segments);
        let delivered = self.bytes;
        self.bytes = 0;
        self.newlines = 0;
        // The caller writes at most the window per sample, and paces itself by what it wrote.
        // 交付节奏：按交付字节数与限速估算，且不小于最小间隔；上限截到窗口大小（近似值）。
        let pace = Duration::try_from_secs_f64(
            delivered.min(self.window.max_bytes) as f64 / self.window.bytes_per_second,
        )
        .unwrap_or(MAX_INTERVAL);
        let now = Instant::now();
        self.next_send = now
            .checked_add(self.window.min_interval.max(pace))
            .unwrap_or(now);
        let mut skipped = self.skipped.take();
        segments
            .into_iter()
            .map(|(stream, text)| Event {
                stream,
                text,
                skipped: skipped.take(),
            })
            .collect()
    }
}

// 测试：跳过与交付的字节/行数守恒、跳过后保留的尾部确实是原文后缀、跨流时的分段行为。
#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn window(max_bytes: usize, max_lines: usize) -> Window {
        Window {
            max_bytes,
            max_lines,
            min_interval: Duration::ZERO,
            bytes_per_second: 1e12,
        }
    }

    /// Bytes and newlines delivered or skipped, and the text after the last skip.
    fn total(events: &[Event]) -> (u64, u64, String) {
        let mut bytes = 0;
        let mut newlines = 0;
        let mut after = String::new();
        for event in events {
            if let Some(skipped) = &event.skipped {
                bytes += skipped.total.bytes;
                newlines += skipped.total.newlines;
                after.clear();
            }
            bytes += event.text.len() as u64;
            newlines += newline_count(&event.text) as u64;
            after.push_str(&event.text);
        }
        (bytes, newlines, after)
    }

    #[test]
    fn counts_everything_and_keeps_more_than_the_window_after_a_skip() {
        let mut pending = Pending::new(window(10, 2));
        let mut full = String::new();
        let mut events = Vec::new();
        for index in 0..500 {
            let text = format!("line {index} é😀\n");
            full.push_str(&text);
            pending.push(if index % 7 == 0 { "stderr" } else { "stdout" }, text);
            if index % 50 == 49 {
                events.extend(pending.take());
            }
        }
        events.extend(pending.take());
        let (bytes, newlines, after) = total(&events);
        assert_eq!(bytes, full.len() as u64);
        assert_eq!(newlines, newline_count(&full) as u64);
        assert!(full.ends_with(&after));
        assert!(after.len() > 10 || newline_count(&after) > 2);
        assert!(events.iter().any(|event| event.skipped.is_some()));
    }

    #[test]
    fn delivers_streams_apart_without_skips() {
        let mut pending = Pending::new(window(1000, 1000));
        pending.push("stdout", "a".into());
        pending.push("stderr", "b".into());
        pending.push("stdout", "c".into());
        let events = pending.take();
        let streams: Vec<_> = events.iter().map(|event| event.stream).collect();
        assert_eq!(streams, ["stdout", "stderr", "stdout"]);
    }
}

// 测试窗口字段、时间范围和小数毫秒。
#[cfg(test)]
mod parsing_tests {
    use super::*;

    #[test]
    fn a_window_requires_an_object_with_all_four_fields() {
        for malformed in [json!(null), json!(7), json!([])] {
            let failure = Window::from_json(&malformed).err().unwrap().to_json();
            assert_eq!(failure["message"], "exec window must be an object");
        }
        let full = json!({
            "maxBytes": 1000,
            "maxLines": 20,
            "minIntervalMs": 20,
            "bytesPerSecond": 1_000_000,
        });
        let window = Window::from_json(&full).unwrap();
        assert_eq!(window.max_bytes, 1000);
        assert_eq!(window.max_lines, 20);
        assert_eq!(window.min_interval, Duration::from_millis(20));
        assert_eq!(window.bytes_per_second, 1_000_000.0);
        for key in ["maxBytes", "maxLines", "minIntervalMs", "bytesPerSecond"] {
            let mut invalid = full.clone();
            invalid.as_object_mut().unwrap().remove(key);
            for replacement in [None, Some(json!("1000")), Some(json!(null))] {
                if let Some(replacement) = replacement {
                    invalid[key] = replacement;
                }
                let failure = Window::from_json(&invalid).err().unwrap().to_json();
                assert_eq!(failure["code"], "EINVAL");
                assert!(
                    failure["message"]
                        .as_str()
                        .unwrap()
                        .contains(&format!("window.{key}"))
                );
            }
        }
    }

    #[test]
    fn fractional_milliseconds_and_a_slow_rate() {
        let window = Window::from_json(&json!({
            "maxBytes": 0,
            "maxLines": 0,
            "minIntervalMs": 0.5,
            "bytesPerSecond": 0.25,
        }))
        .unwrap();
        assert_eq!(window.min_interval, Duration::from_secs_f64(0.0005));
        assert_eq!(
            window.bytes_per_second, 1.0,
            "clamped up to one byte a second"
        );
    }
}

// 测试：空 push 被忽略、同流片段合并、`take` 重置计数与推进节奏、逐流跳过统计，
// 以及截断不会劈开 UTF-8 字符。
#[cfg(test)]
mod pending_tests {
    use super::tests::window;
    use super::*;

    #[test]
    fn an_empty_push_is_ignored_and_segments_merge_per_stream() {
        let mut pending = Pending::new(window(100, 100));
        assert!(pending.is_empty());
        pending.push("stdout", String::new());
        assert!(pending.is_empty(), "empty text adds nothing");
        pending.push("stdout", "a".into());
        pending.push("stdout", "b".into());
        assert_eq!(
            pending.segments,
            VecDeque::from([("stdout", "ab".to_string())])
        );
        pending.push("stderr", "c".into());
        assert_eq!(pending.segments.len(), 2);
        assert!(!pending.is_empty());
    }

    #[test]
    fn take_resets_the_counters_and_paces_the_next_send() {
        let mut pending = Pending::new(Window {
            max_bytes: 1000,
            max_lines: 1000,
            min_interval: Duration::from_millis(20),
            bytes_per_second: 1000.0,
        });
        pending.push("stdout", "abcdef".into());
        let events = pending.take();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].text, "abcdef");
        assert!(events[0].skipped.is_none());
        // The next send waits at least `min_interval`, and at least bytes/rate for the delivered bytes.
        let now = Instant::now();
        let wait = pending.next_send().saturating_duration_since(now);
        assert!(wait >= Duration::from_millis(5), "waited {wait:?}");
        assert!(pending.is_empty());
    }

    #[test]
    fn a_skip_counts_each_stream_and_preserves_the_retained_segments() {
        let mut pending = Pending::new(window(6, 1000));
        pending.push("stdout", "one\n".into());
        pending.push("stderr", "two".into());
        pending.push("stdout", "3\n".into());
        pending.push("stderr", "4\n".into());
        pending.push("stdout", "END".into());
        pending.trim();
        let mut events = pending.take();
        assert_eq!(
            events
                .iter()
                .map(|event| (event.stream, event.text.as_str()))
                .collect::<Vec<_>>(),
            [("stdout", "3\n"), ("stderr", "4\n"), ("stdout", "END")]
        );
        let mut metadata = json!({});
        events[0]
            .skipped
            .take()
            .expect("skipped counts")
            .add_metadata(&mut metadata);
        assert_eq!(
            metadata,
            json!({
                "skipped": {"bytes": 7, "newlines": 1, "endsWithNewline": false},
                "stdout_skipped": {"bytes": 4, "newlines": 1, "endsWithNewline": true},
                "stderr_skipped": {"bytes": 3, "newlines": 0, "endsWithNewline": false},
            })
        );
        assert!(events.iter().all(|event| event.skipped.is_none()));
        pending.push("stderr", "next".into());
        assert!(pending.take()[0].skipped.is_none());
    }

    #[test]
    fn trimming_never_splits_a_character() {
        // A window too small for one character forces the trim on multi-byte text.
        let mut pending = Pending::new(window(0, 0));
        for _ in 0..64 {
            pending.push("stdout", "é".into());
        }
        let events = pending.take();
        assert_eq!(events.len(), 1);
        assert!(events[0].text.is_char_boundary(0));
        assert!(events[0].text.chars().all(|character| character == 'é'));
    }
}
