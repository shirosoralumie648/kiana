use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{LlamaProgress, format_bytes};

/// `parseDownloadProgress(data)`：累加 `{file: {done,total}}` 的字节数。
///
/// `data` 或 `data.progress` 可以是对象或数组（TS 的 `typeof === "object"`）；遍历其中
/// 每个值，只有同时带数字 `done` 与 `total` 的对象才参与累加（字符串数字不算）。
/// 总量未知或计数无效时返回 `None`（无法给出比例）。
fn parse_download_progress(data: &Value) -> Option<DownloadBytes> {
    // `typeof data !== "object" || data === null` → undefined（数组也算 object）。
    if !data.is_object() && !data.is_array() {
        return None;
    }
    let nested = data.get("progress");
    // 服务器有两种形状：事件 `data` 里再包一层 `progress`，或者 `data` 本身就是文件表；
    // 前者是对象/数组时优先。
    let files = match nested {
        // `typeof nested === "object" && nested !== null`（数组同样成立）。
        Some(value) if value.is_object() || value.is_array() => value,
        _ => data,
    };
    let values: Vec<&Value> = match files {
        Value::Object(entries) => entries.values().collect(),
        Value::Array(entries) => entries.iter().collect(),
        _ => Vec::new(),
    };
    let mut done = 0.0;
    let mut total = 0.0;
    for value in values {
        let Some(entry) = value.as_object() else {
            continue;
        };
        let (Some(entry_done), Some(entry_total)) = (
            entry.get("done").and_then(Value::as_f64),
            entry.get("total").and_then(Value::as_f64),
        ) else {
            continue;
        };
        done += entry_done;
        total += entry_total;
    }
    // 没有任何“带数字 done/total 的条目”、或总量非正时不报告进度：
    // 否则会得到 0/0 的 NaN 比例（TS 的 `if (total <= 0) return undefined`）。
    if !total.is_finite() || total <= 0.0 || !done.is_finite() || done < 0.0 {
        return None;
    }
    Some(DownloadBytes { done, total })
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct DownloadBytes {
    done: f64,
    total: f64,
}

/// SSE 和目录轮询共用同一组三秒内的字节采样。
#[derive(Default)]
pub(super) struct DownloadRate {
    samples: VecDeque<(Instant, f64)>,
    total: Option<f64>,
}

impl DownloadRate {
    pub(super) fn update(&mut self, data: &Value, now: Instant) -> Option<LlamaProgress> {
        let bytes = parse_download_progress(data)?;
        const WINDOW: Duration = Duration::from_secs(3);
        if self.total != Some(bytes.total) {
            self.samples.clear();
            self.total = Some(bytes.total);
        }
        while self
            .samples
            .front()
            .is_some_and(|&(time, _)| now.duration_since(time) > WINDOW)
        {
            self.samples.pop_front();
        }
        // A catalog response can contain an older snapshot than the last SSE event.
        if self
            .samples
            .back()
            .is_some_and(|&(_, done)| done > bytes.done)
        {
            return None;
        }
        let mut detail = format!(
            "{} / {}",
            format_bytes(bytes.done),
            format_bytes(bytes.total)
        );
        if let Some(&(time, done)) = self.samples.front() {
            let elapsed = now.duration_since(time).as_secs_f64();
            let speed = (bytes.done - done) / elapsed;
            if speed.is_finite() && speed > 0.0 {
                let seconds = ((bytes.total - bytes.done).max(0.0) / speed).ceil() as u64;
                let eta = match seconds {
                    0..=59 => format!("{seconds}s"),
                    60..=3599 => format!("{}m {}s", seconds / 60, seconds % 60),
                    _ => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
                };
                detail.push_str(&format!(" · {}/s · ETA {eta}", format_bytes(speed)));
            }
        }
        self.samples.push_back((now, bytes.done));
        Some(LlamaProgress {
            message: "Downloading model".to_string(),
            ratio: Some(Some(bytes.done / bytes.total)),
            detail: Some(Some(detail)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sums_download_progress_from_arrays_and_file_maps() {
        let expected = Some(DownloadBytes {
            done: 512.0,
            total: 1024.0,
        });
        let files = json!({
            "part-a": { "done": 512, "total": 768 },
            "part-b": { "done": 0, "total": 256 },
            "ignored": { "done": "22", "total": 50 }
        });
        assert_eq!(parse_download_progress(&files), expected);
        assert_eq!(
            parse_download_progress(&json!({ "progress": files })),
            expected
        );
        assert_eq!(
            parse_download_progress(&json!([{ "done": 512, "total": 1024 }])),
            expected
        );
        assert_eq!(parse_download_progress(&json!({"f": {"done": 1}})), None);
        assert_eq!(
            parse_download_progress(&json!({"f": {"done": 0, "total": 0}})),
            None
        );
    }

    #[test]
    fn download_rate_uses_recent_byte_deltas_and_ignores_stale_snapshots() {
        let start = Instant::now();
        let mut rate = DownloadRate::default();
        let mut update = |done, total, seconds| {
            rate.update(
                &json!({ "file": { "done": done, "total": total } }),
                start + Duration::from_secs(seconds),
            )
        };
        assert_eq!(
            update(128, 1024, 0)
                .and_then(|progress| progress.detail.flatten())
                .as_deref(),
            Some("128 B / 1.00 KiB")
        );
        assert_eq!(
            update(256, 1024, 2)
                .and_then(|progress| progress.detail.flatten())
                .as_deref(),
            Some("256 B / 1.00 KiB · 64 B/s · ETA 12s")
        );
        assert_eq!(update(128, 1024, 3), None);
        assert_eq!(
            update(768, 1024, 4)
                .and_then(|progress| progress.detail.flatten())
                .as_deref(),
            Some("768 B / 1.00 KiB · 256 B/s · ETA 1s")
        );
        assert_eq!(
            update(768, 2048, 5)
                .and_then(|progress| progress.detail.flatten())
                .as_deref(),
            Some("768 B / 2.00 KiB")
        );
        assert_eq!(
            update(768, 2048, 6)
                .and_then(|progress| progress.detail.flatten())
                .as_deref(),
            Some("768 B / 2.00 KiB")
        );
    }
}
