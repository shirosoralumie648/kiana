//! Summaries are local transcript rows. Expanding one never replays it to the model.
use super::*;

const PROGRESS: &str = "正在压缩上下文…";

fn tokens(count: &Value) -> String {
    match count.as_u64() {
        Some(n) if n >= 1000 => format!("{:.1}K", n as f64 / 1000.0),
        Some(n) => n.to_string(),
        None => "未知".into(),
    }
}

impl Feed {
    // Show the goal at the top of a long summary when expanding it. New
    // user turns and an existing scroll anchor always take precedence.
    pub(super) fn reveal_recent_summary(&mut self) {
        if self.expanded
            && self.view.pinned().is_none()
            && let Some((id, Entry::Tool(item))) = self
                .rows
                .iter()
                .enumerate()
                .rev()
                .find(|(_, row)| !matches!(row, Entry::Notice(..)))
            && item["type"] == "compaction"
        {
            self.view.pin(id, 0);
        }
    }

    pub(in crate::agent_tui) fn compaction_event(&mut self, packet: &Value) {
        match packet["type"].as_str() {
            Some("compaction_start") => self.note(false, PROGRESS),
            Some("compaction_end") if packet["result"].is_object() => {
                self.compaction_summary(&packet["result"], None);
            }
            Some("compaction_end") => {
                self.end_compaction();
                if packet["aborted"] == true {
                    self.note(false, "已取消压缩。");
                } else if let Some(reason) = packet["errorMessage"].as_str() {
                    self.compaction_failure(reason);
                }
            }
            _ => {}
        }
    }

    fn end_compaction(&mut self) {
        self.mark_changed();
        let Some(index) = self
            .rows
            .iter()
            .rposition(|row| matches!(row, Entry::Notice(false, value) if value == PROGRESS))
        else {
            return;
        };
        // 压缩期间钩子失败或扩展提醒可能排在进度行后面；它们不是对话步骤，
        // 结束压缩时仍要清掉进度行，否则“正在压缩上下文…”会一直留在对话流里。
        if self.rows[index + 1..]
            .iter()
            .all(|row| matches!(row, Entry::HookNotice { .. } | Entry::Notice(..)))
        {
            self.rows.remove(index);
        }
    }

    pub(in crate::agent_tui) fn compaction_failure(&mut self, reason: &str) {
        let message =
            if reason.contains("session too small") || reason.contains("Nothing to compact") {
                "可压缩的内容还很少。若上下文快满了，请缩短消息或换更大窗口的模型。".into()
            } else if reason.contains("already compacted") {
                "上次压缩后还没有新消息。".into()
            } else if reason.contains("input exceeds the context window") {
                "摘要请求超出窗口。请缩短消息、换更大窗口的模型或新开会话。".into()
            } else {
                literal(reason)
            };
        self.note(true, format!("压缩未完成  ·  {message}"));
    }

    pub(in crate::agent_tui) fn compaction_summary(
        &mut self,
        result: &Value,
        turns: Option<usize>,
    ) {
        self.end_compaction();
        let before = tokens(&result["tokensBefore"]);
        let after = tokens(&result["estimatedTokensAfter"]);
        let recent = turns
            .map(|n| format!("，保留最近 {n} 轮"))
            .unwrap_or_default();
        let label = format!("已压缩 {before} → {after}{recent}");
        let detail = literal(text(&result["summary"]));
        self.rows.push(Entry::Tool(json!({
            "id": format!("compaction-{}", self.rows.len()), "type":"compaction",
            "status":"completed", "label":label, "detail":detail
        })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanding_a_long_summary_opens_at_the_goal_without_moving_a_reader() {
        let mut feed = Feed::default();
        for i in 0..18 {
            feed.user(format!("前文 {i}"));
        }
        feed.compaction_summary(&json!({
            "summary":format!("## Goal\n保留中文会话背景。\n{}[archive artifact://abc source=history:test]", "进展\n".repeat(22))
        }),Some(3));
        feed.note(false, "建议新开会话");
        let mut scroll = 0;
        feed.toggle_all();
        let view = feed.viewport(Theme::Plain, 52, 8, &mut scroll);
        assert!(view.lines.join("").contains("保留中文会话背景"));
        assert!(scroll > 0);

        let mut earlier = 45;
        let previous = feed.viewport(Theme::Plain, 52, 8, &mut earlier);
        feed.toggle_all();
        feed.toggle_all();
        let view = feed.viewport(Theme::Plain, 52, 8, &mut earlier);
        assert_eq!(view.lines, previous.lines);
        assert!(view.lines.join("").contains("前文"));
    }

    #[test]
    fn hook_warning_during_compaction_still_clears_progress_on_success() {
        let mut feed = Feed::default();
        feed.compaction_event(&json!({"type": "compaction_start"}));
        let warning = feed.hook_notification(&json!({
            "type": "hook_notification",
            "hookEvent": "PostCompact",
            "level": "warning",
            "message": "project command hook `sh missing.sh` exited with status 127: No such file"
        }));
        assert_eq!(warning, Some(1));
        feed.compaction_event(&json!({
            "type": "compaction_end",
            "result": {"tokensBefore": 1200, "estimatedTokensAfter": 400, "summary": "## Goal\n摘要"}
        }));
        assert_eq!(feed.rows.len(), 2);
        assert!(matches!(&feed.rows[0], Entry::HookNotice { count: 1, .. }));
        assert!(matches!(&feed.rows[1], Entry::Tool(item) if item["type"] == "compaction"));
        let screen = feed
            .viewport(Theme::Plain, 120, 20, &mut 0)
            .lines
            .join("\n");
        assert!(!screen.contains(PROGRESS), "{screen}");
        assert!(screen.contains("已压缩"), "{screen}");
        assert!(screen.contains("钩子 PostCompact"), "{screen}");
    }

    #[test]
    fn hook_warning_during_compaction_still_clears_progress_on_abort() {
        let mut feed = Feed::default();
        feed.compaction_event(&json!({"type": "compaction_start"}));
        feed.hook_notification(&json!({
            "type": "hook_notification",
            "hookEvent": "PreCompact",
            "level": "warning",
            "message": "project command hook `sh missing.sh` exited with status 127: No such file"
        }));
        feed.compaction_event(&json!({"type": "compaction_end", "aborted": true}));
        assert_eq!(feed.rows.len(), 2);
        assert!(matches!(&feed.rows[0], Entry::HookNotice { count: 1, .. }));
        assert!(matches!(&feed.rows[1], Entry::Notice(false, body) if body == "已取消压缩。"));
        let screen = feed
            .viewport(Theme::Plain, 120, 20, &mut 0)
            .lines
            .join("\n");
        assert!(!screen.contains(PROGRESS), "{screen}");
        assert!(screen.contains("已取消压缩"), "{screen}");
        assert!(screen.contains("钩子 PreCompact"), "{screen}");
    }
}
