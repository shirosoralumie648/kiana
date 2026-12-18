//! 将不同读取工具的路径、偏移和行数归一为读取区间，供循环保护区分重复读取和向后翻页。

use indexmap::IndexMap;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReadTarget {
    pub(super) path: String,
    start: u64,
    end: Option<u64>,
}

impl ReadTarget {
    pub(super) fn from_call(tool_name: &str, arguments: &IndexMap<String, Value>) -> Option<Self> {
        if !matches!(
            tool_name.to_ascii_lowercase().as_str(),
            "read" | "read_file" | "readfile" | "read-file" | "read_file_tool"
        ) {
            return None;
        }
        let path = ["path", "file_path", "filePath", "file", "filepath"]
            .iter()
            .find_map(|key| arguments.get(*key).and_then(Value::as_str))?;
        let line = |aliases: &[&str]| {
            aliases
                .iter()
                .find_map(|key| arguments.get(*key).and_then(Value::as_f64))
                .map(|value| value as u64)
        };
        let start = line(&["start_line", "startLine"])
            .or_else(|| line(&["offset"]))
            .unwrap_or(1)
            .max(1);
        let end_line = line(&["end_line", "endLine"]).map(|end| end.saturating_add(1));
        let limit_end = line(&["limit"]).map(|limit| start.saturating_add(limit));
        Some(Self {
            path: path.replace('\\', "/"),
            start,
            end: end_line.into_iter().chain(limit_end).min(),
        })
    }

    pub(super) fn stalls_after(&self, previous: &Self) -> bool {
        if self == previous {
            return true;
        }
        let (Some(end), Some(previous_end)) = (self.end, previous.end) else {
            return false;
        };
        if self.path != previous.path
            || self.start < previous.start
            || end > previous_end
            || end <= self.start
        {
            return false;
        }
        // A contained range covering at least 75% of the last read offers little new progress.
        // An advancing page remains progress even when the two windows overlap.
        let previous_span = previous_end - previous.start;
        end - self.start >= previous_span - previous_span / 4
    }
}
