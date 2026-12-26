//! 用户亲手输入的命令在对话里的独立条目，与 Agent 运行的工具调用区分开。
use super::*;

/// 界面保留的流式输出上限，避免超长输出撑爆内存。
pub(super) const STREAM_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(super) struct BashEntry {
    pub(super) command: String,
    pub(super) output: String,
    pub(super) exit_code: Option<i64>,
    pub(super) cancelled: bool,
    pub(super) truncated: bool,
    pub(super) full_output_path: Option<String>,
    pub(super) running: bool,
    pub(super) failed: Option<String>,
    pub(super) overflowed: bool,
    pub(super) streamed: bool,
}

fn exit_code(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_f64().filter(|v| v.is_finite()).map(|v| v as i64))
}

impl BashEntry {
    pub(super) fn from_message(message: &Value) -> Self {
        Self {
            command: text(&message["command"]).to_owned(),
            output: text(&message["output"]).to_owned(),
            exit_code: exit_code(&message["exitCode"]),
            cancelled: message["cancelled"].as_bool().unwrap_or(false),
            truncated: message["truncated"].as_bool().unwrap_or(false),
            full_output_path: message["fullOutputPath"].as_str().map(str::to_owned),
            ..Default::default()
        }
    }

    pub(super) fn running(command: String) -> Self {
        Self {
            command,
            running: true,
            ..Default::default()
        }
    }

    pub(super) fn push_delta(&mut self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        self.streamed = true;
        self.output.push_str(delta);
        if self.output.len() > STREAM_LIMIT {
            self.overflowed = true;
            let len = self.output.len();
            let mut cut = len - STREAM_LIMIT / 2;
            while cut < len && !self.output.is_char_boundary(cut) {
                cut += 1;
            }
            self.output.drain(..cut);
        }
    }

    pub(super) fn finish(&mut self, data: &Value) {
        self.running = false;
        self.failed = None;
        let output = text(&data["output"]);
        let truncated = data["truncated"].as_bool().unwrap_or(false);
        // 没截断时最终结果已经清理过（含二进制说明和耗时），以它为准；
        // 截断时给模型的是尾部，界面保留流式收到的完整内容。
        if !self.streamed || self.overflowed || output.is_empty() || !truncated {
            self.output.clear();
            self.output.push_str(output);
        }
        self.exit_code = exit_code(&data["exitCode"]);
        self.cancelled = data["cancelled"].as_bool().unwrap_or(false);
        self.truncated = truncated;
        self.full_output_path = data["fullOutputPath"].as_str().map(str::to_owned);
    }

    pub(super) fn fail(&mut self, error: String) {
        self.running = false;
        self.failed = Some(error);
    }

    pub(super) fn render(&self, t: Theme, w: usize, expanded: bool) -> Vec<String> {
        let mut lines = Vec::new();
        let (color, symbol, state) = if self.running {
            (Blue, "◌", "运行中".to_owned())
        } else if self.failed.is_some() {
            (Red, "×", "失败".to_owned())
        } else if self.cancelled {
            (Peach, "–", "已停止".to_owned())
        } else {
            match self.exit_code {
                Some(0) | None => (Mint, "✓", "完成".to_owned()),
                Some(code) => (Peach, "✓", format!("退出码 {code}")),
            }
        };
        let prefix = if expanded { "▾" } else { "▸" };
        let name = format!("{prefix} 你的命令  {}", one_line(&self.command));
        let right = t.ink(Hint, &state);
        let title = clip(&name, w.saturating_sub(visible_width(&right) + 7).max(6));
        lines.push(pair(
            &format!(" {}  {}", t.ink(color, symbol), t.ink(Text, &title)),
            &right,
            w,
        ));
        if let Some(error) = &self.failed {
            for (i, line) in wrap(error, w.saturating_sub(4)).into_iter().enumerate() {
                lines.push(format!(
                    " {}  {}",
                    t.ink(Red, if i == 0 { "!" } else { " " }),
                    t.ink(Red, &line)
                ));
            }
        }
        let body = self.output.trim_end();
        if body.is_empty() {
            if self.failed.is_none() {
                let empty = if self.running {
                    "等待输出…"
                } else if self.cancelled {
                    "(已停止，没有输出)"
                } else {
                    "(没有输出)"
                };
                lines.push(format!("   {}", t.ink(Hint, empty)));
            }
        } else {
            let rendered = prose::code(t, body, w.saturating_sub(3));
            if expanded {
                for line in rendered {
                    lines.push(format!("   {line}"));
                }
            } else {
                let count = 5;
                if rendered.len() > count {
                    let hidden = rendered.len() - count;
                    lines.push(format!(
                        "   {}",
                        t.ink(Hint, &format!("… 前面还有 {hidden} 行，Enter 展开"))
                    ));
                }
                for line in tail(&rendered, 0, count) {
                    lines.push(format!("   {line}"));
                }
            }
        }
        if self.overflowed {
            lines.push(format!(
                "   {}",
                t.ink(Hint, "输出太长，界面只保留了最近的一部分")
            ));
        }
        if self.truncated {
            lines.push(format!(
                "   {}",
                t.ink(Hint, "发给模型的内容已截断，只保留末尾")
            ));
        }
        if let Some(path) = &self.full_output_path {
            lines.push(format!("   {}", t.ink(Hint, &format!("完整输出：{path}"))));
        }
        lines
    }

    pub(super) fn text(&self) -> String {
        let mut out = format!("!{}", self.command);
        if let Some(error) = &self.failed {
            out.push('\n');
            out.push_str(error);
        } else {
            let body = self.output.trim_end();
            if !body.is_empty() {
                out.push('\n');
                out.push_str(body);
            }
        }
        out
    }
}

pub(in crate::agent_tui) fn one_line(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if matches!(c, '\n' | '\r' | '\t') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

impl Feed {
    pub(in crate::agent_tui) fn bash_start(&mut self, command: &str) -> usize {
        self.groups.current = None;
        self.mark_changed();
        let row = self.rows.len();
        self.rows
            .push(Entry::Bash(BashEntry::running(command.to_owned())));
        row
    }

    pub(in crate::agent_tui) fn bash_delta(&mut self, row: usize, delta: &str) {
        if let Some(Entry::Bash(entry)) = self.rows.get_mut(row) {
            entry.push_delta(delta);
            self.mark_changed();
        }
    }

    pub(in crate::agent_tui) fn bash_done(&mut self, row: usize, data: &Value) {
        if let Some(Entry::Bash(entry)) = self.rows.get_mut(row) {
            entry.finish(data);
            self.mark_changed();
        }
    }

    pub(in crate::agent_tui) fn bash_failed(&mut self, row: usize, error: String) {
        if let Some(Entry::Bash(entry)) = self.rows.get_mut(row) {
            entry.fail(error);
            self.mark_changed();
        }
    }

    pub(in crate::agent_tui) fn bash_commands(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                Entry::Bash(entry) if !entry.command.trim().is_empty() => {
                    Some(entry.command.clone())
                }
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_bash_execution_message_with_numeric_exit_code() {
        let entry = BashEntry::from_message(&json!({
            "role": "bashExecution",
            "command": "git status",
            "output": "nothing to commit\n",
            "exitCode": 0.0,
            "cancelled": false,
            "truncated": true,
            "fullOutputPath": "/tmp/kiana-output.txt",
            "timestamp": 1.0,
        }));
        assert_eq!(entry.command, "git status");
        assert_eq!(entry.output, "nothing to commit\n");
        assert_eq!(entry.exit_code, Some(0));
        assert!(entry.truncated);
        assert_eq!(
            entry.full_output_path.as_deref(),
            Some("/tmp/kiana-output.txt")
        );
        let lines = entry.render(Theme::Plain, 60, false).join("\n");
        assert!(lines.contains("你的命令  git status"));
        assert!(lines.contains("nothing to commit"));
        assert!(lines.contains("发给模型的内容已截断"));
        assert!(lines.contains("/tmp/kiana-output.txt"));
    }

    #[test]
    fn streaming_output_is_kept_when_final_response_is_truncated() {
        let mut entry = BashEntry::running("yes | head".into());
        entry.push_delta("line one\nline two\n");
        entry.finish(&json!({
            "output": "line two\n",
            "exitCode": 0,
            "cancelled": false,
            "truncated": true,
            "fullOutputPath": "/tmp/full.txt",
        }));
        assert!(!entry.running);
        assert_eq!(entry.output, "line one\nline two\n");
        assert_eq!(entry.exit_code, Some(0));
        assert!(entry.truncated);
        assert_eq!(entry.full_output_path.as_deref(), Some("/tmp/full.txt"));
    }

    #[test]
    fn overflow_keeps_recent_output_and_prefers_final_result() {
        let mut entry = BashEntry::running("yes".into());
        entry.push_delta(&"x".repeat(STREAM_LIMIT + 32));
        assert!(entry.overflowed);
        assert!(entry.output.len() <= STREAM_LIMIT);
        entry.finish(&json!({
            "output": "tail\n",
            "exitCode": null,
            "cancelled": true,
            "truncated": false,
        }));
        assert_eq!(entry.output, "tail\n");
        assert!(entry.cancelled);
        let lines = entry.render(Theme::Plain, 60, false).join("\n");
        assert!(lines.contains("输出太长"));
        assert!(lines.contains("已停止"));
    }

    #[test]
    fn bash_commands_are_kept_in_order_for_history() {
        let mut feed = Feed::default();
        let first = feed.bash_start("git status");
        feed.bash_done(
            first,
            &json!({"output": "ok\n", "exitCode": 0, "cancelled": false}),
        );
        feed.user("你好".into());
        let second = feed.bash_start("ls");
        feed.bash_failed(second, "没有权限".into());
        assert_eq!(
            feed.bash_commands(),
            vec!["git status".to_owned(), "ls".to_owned()]
        );
        let lines = match &feed.rows[second] {
            Entry::Bash(entry) => entry.render(Theme::Plain, 60, false).join("\n"),
            _ => panic!("expected bash entry"),
        };
        assert!(lines.contains("失败"));
        assert!(lines.contains("没有权限"));
    }
}
