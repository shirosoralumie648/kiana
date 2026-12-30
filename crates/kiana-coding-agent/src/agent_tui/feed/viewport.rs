//! Use the entry and its wrapped line as a scroll anchor. New text below
//! the visible region must not move the passage someone is reading.
use super::*;
use crate::terminal_ui::diff_preview;

#[derive(Default)]
pub(super) struct Position {
    anchor: Option<(usize, usize, usize)>, // entry, line, measured scroll
    focus: Option<(usize, usize)>,         // clicked tool, screen line
}

pub(in crate::agent_tui) struct Transcript {
    pub(in crate::agent_tui) lines: Vec<String>,
    pub(in crate::agent_tui) tools: Vec<(usize, usize)>,
    pub(super) positions: Vec<(usize, usize)>,
}

impl Position {
    pub(super) fn pinned(&self) -> Option<usize> {
        self.anchor.map(|(id, _, _)| id)
    }

    pub(super) fn pin(&mut self, id: usize, line: usize) {
        self.focus = Some((id, line));
    }
}

impl Feed {
    pub(in crate::agent_tui) fn viewport(
        &mut self,
        t: Theme,
        width: usize,
        height: usize,
        scroll: &mut usize,
    ) -> Transcript {
        if *scroll == 0 {
            self.unread = false;
        }
        if height == 0 {
            return Transcript {
                lines: Vec::new(),
                tools: Vec::new(),
                positions: Vec::new(),
            };
        }
        let anchor = self
            .view
            .anchor
            .take()
            .filter(|&(_, _, last)| *scroll > 0 && last == *scroll);
        let focus = self.view.focus.take();
        let target = focus.map(|f| f.0).or_else(|| anchor.map(|a| a.0));
        let mut total = 0usize;
        let mut groups = Vec::new();
        let mut after_tool = false;
        let mut after_summary = false;
        let mut pinned = None;
        for (id, row) in self.rows.iter().enumerate().rev() {
            if !self.visible(id) {
                continue;
            }
            let mut block = self.block(t, width, id, row);
            if self.focus == Some(id)
                && let Some(line) = block.first_mut()
            {
                *line = fill(
                    &format!(
                        "{}{}",
                        t.ink(Mint, "›"),
                        line.strip_prefix(' ').unwrap_or(line)
                    ),
                    width,
                );
            }
            if block.is_empty() {
                continue;
            }
            let tool = matches!(
                row,
                Entry::Tool(_) | Entry::Group(_) | Entry::Thinking(_) | Entry::Bash(_)
            );
            if total > 0 && !after_summary && !(after_tool && tool) {
                block.push(String::new())
            }
            after_tool = tool;
            after_summary = matches!(row, Entry::Summary(_));
            let count = block.len();
            total += count;
            groups.push((id, tool, block));
            if let Some((key, y)) = focus
                && key == id
            {
                pinned = Some(total.saturating_add(y.min(height.saturating_sub(1))));
            } else if let Some((key, n, _)) = anchor
                && key == id
                && focus.is_none()
            {
                pinned = Some(total - n.min(count - 1));
            }
            // Avoid laying out older turns on each streaming delta.
            // When the selected tool is close to the bottom, fill the
            // remaining space with preceding entries instead of blank rows.
            let needed = pinned
                .map(|distance| distance.max(height))
                .unwrap_or_else(|| height.saturating_add(*scroll));
            if total >= needed && target.is_none_or(|key| id <= key) {
                break;
            }
        }
        *scroll = pinned
            .map(|distance| distance.saturating_sub(height))
            .unwrap_or(*scroll)
            .min(total.saturating_sub(height));
        let mut skip = total.saturating_sub(height.saturating_add(*scroll));
        let mut visible = Transcript {
            lines: Vec::new(),
            tools: Vec::new(),
            positions: Vec::new(),
        };
        for (id, tool, block) in groups.into_iter().rev() {
            if skip >= block.len() {
                skip -= block.len();
                continue;
            }
            if visible.lines.is_empty() && *scroll > 0 {
                self.view.anchor = Some((id, skip, *scroll));
            }
            if !matches!(self.rows.get(id), Some(Entry::Summary(_))) {
                visible.positions.push((visible.lines.len(), id));
            }
            if tool && skip == 0 {
                visible.tools.push((visible.lines.len(), id));
            }
            visible.lines.extend(
                block
                    .into_iter()
                    .skip(skip)
                    .take(height - visible.lines.len()),
            );
            if visible.lines.len() >= height {
                break;
            }
            skip = 0;
        }
        visible
    }

    /// Keep the latest conversation visible above a short approval card.
    pub(in crate::agent_tui) fn approval_context(
        &self,
        t: Theme,
        w: usize,
        height: usize,
    ) -> Vec<String> {
        let mut lines = Vec::new();
        let mut saw_reply = false;
        for (id, row) in self.rows.iter().enumerate().rev() {
            if lines.len() >= height {
                break;
            }
            if !self.visible(id) {
                continue;
            }
            let mut block = Vec::new();
            match row {
                // Never duplicate the operation awaiting authorization. Previous
                // calls stay compact even if expanded in the main transcript.
                Entry::Tool(item)
                    if matches!(text(&item["status"]), "completed" | "failed" | "declined") =>
                {
                    self.render_tool(item, t, w, &mut block, false);
                }
                Entry::Group(_) | Entry::Message(..) | Entry::User(_) | Entry::Steer(_) => {
                    saw_reply |=
                        matches!(row, Entry::Message(..) | Entry::User(_) | Entry::Steer(_));
                    block = self.block(t, w, id, row);
                }
                _ => continue,
            }
            let room = height.saturating_sub(lines.len() + if saw_reply { 0 } else { 2 });
            if matches!(row, Entry::Tool(_)) {
                block.truncate(room);
            }
            lines.extend(block.into_iter().rev().take(room));
        }
        lines.resize(height, String::new());
        lines.reverse();
        lines
    }

    fn block(&self, t: Theme, w: usize, id: usize, row: &Entry) -> Vec<String> {
        let mut lines = Vec::new();
        match row {
            Entry::User(body)
            | Entry::Steer(body)
            | Entry::Message(_, body)
            | Entry::Notice(_, body)
                if self.folded.contains(&id) =>
            {
                let title = match row {
                    Entry::User(_) | Entry::Steer(_) => "你",
                    Entry::Message(_, _) => self.speaker.as_deref().unwrap_or("Kiana"),
                    _ => "提示",
                };
                lines.push(format!(
                    " {} {}",
                    t.ink(Hint, &format!("▸ {title}")),
                    clip(body, w.saturating_sub(12))
                ));
            }
            Entry::User(s) | Entry::Steer(s) => {
                let label = t.ink(Blue, "你");
                for (i, line) in wrap(s, w.saturating_sub(6)).iter().enumerate() {
                    let name = if i == 0 { &label } else { "  " };
                    lines
                        .push(t.paper(Sheet, &fill(&format!(" {name}  {}", t.ink(Text, line)), w)));
                }
            }
            Entry::Message(_, s) if s.is_empty() => {}
            Entry::Message(_, s) => {
                if self.speaks(id) {
                    lines.push(format!(
                        " {} {}",
                        t.mark(),
                        t.ink(
                            Mint,
                            &clip(
                                self.speaker.as_deref().unwrap_or("Kiana"),
                                w.saturating_sub(4)
                            )
                        )
                    ));
                }
                for line in prose::render(t, s, w.saturating_sub(3)) {
                    lines.push(format!("   {line}"));
                }
            }
            Entry::Summary(s) => {
                for line in wrap(s, w.saturating_sub(4)) {
                    lines.push(format!("  {}", t.ink(Hint, &line)));
                }
            }
            Entry::Notice(failed, s) => {
                let (tone, mark) = if *failed { (Red, "!") } else { (Peach, "·") };
                for (i, line) in wrap(s, w.saturating_sub(4)).into_iter().enumerate() {
                    lines.push(format!(
                        " {}  {}",
                        t.ink(tone, if i == 0 { mark } else { " " }),
                        t.ink(if *failed { Red } else { Text }, &line)
                    ));
                }
            }
            Entry::HookNotice { body, .. } => {
                for (i, line) in wrap(body, w.saturating_sub(4)).into_iter().enumerate() {
                    lines.push(format!(
                        " {}  {}",
                        t.ink(Red, if i == 0 { "!" } else { " " }),
                        t.ink(Red, &line)
                    ));
                }
            }
            Entry::Thinking(thought) => return thought.lines(t, w),
            Entry::Group(group) => {
                let arrow = if self.open(id) { "▾" } else { "▸" };
                lines.push(format!(
                    " {}  {} {}",
                    t.ink(Mint, "✓"),
                    t.ink(Text, &clip(&group.title(self.locale), w.saturating_sub(6))),
                    t.ink(Hint, arrow)
                ));
            }
            Entry::Tool(item) => self.render_tool(item, t, w, &mut lines, self.open(id)),
            Entry::Bash(entry) => return entry.render(t, w, self.open(id)),
        }
        lines
    }

    /// 同一轮的第一段说明文字才画抬头，后面的说明文字接在同一个块里。
    fn speaks(&self, id: usize) -> bool {
        for row in self.rows[..id].iter().rev() {
            match row {
                Entry::User(_) | Entry::Summary(_) => return true,
                Entry::Message(_, body) if !body.trim().is_empty() => return false,
                Entry::Steer(_) => {}
                _ => {}
            }
        }
        true
    }

    fn render_tool(
        &self,
        item: &Value,
        t: Theme,
        w: usize,
        lines: &mut Vec<String>,
        expanded: bool,
    ) {
        let (color, symbol, state) = match text(&item["status"]) {
            "completed" => (Mint, "✓", self.locale.text("native.tool.state.completed")),
            "failed" => (Red, "×", self.locale.text("native.tool.state.failed")),
            "declined" => (Peach, "–", self.locale.text("native.tool.state.declined")),
            _ => (Blue, "◌", self.locale.text("native.tool.state.running")),
        };
        let prefix = if expanded { "▾" } else { "▸" };
        let name = format!("{prefix} {}", tool_title(item, self.locale));
        let mut right_parts = vec![state];
        right_parts.extend(tool_summary(item, self.locale));
        let right = t.ink(Hint, &right_parts.join(" · "));
        let title = clip(&name, w.saturating_sub(visible_width(&right) + 7).max(6));
        lines.push(pair(
            &format!(" {}  {}", t.ink(color, symbol), t.ink(Text, &title)),
            &right,
            w,
        ));
        lines.extend(image_lines(item, self.model_text_only));
        if self.archive.render(item, t, w, expanded, lines) {
            return;
        }
        if !expanded && item["type"] == "compaction" {
            return;
        }
        if !expanded
            && self.display != ToolDisplay::Grouped
            && item["status"] != "failed"
            && item["status"] != "declined"
        {
            preview::append(item, t, w, lines);
            return;
        }
        if !expanded && let Some(summary) = item["displaySummary"].as_str() {
            for line in prose::code(t, summary, w.saturating_sub(3)) {
                lines.push(format!("   {line}"));
            }
            return;
        }
        if expanded
            || (matches!(text(&item["status"]), "failed" | "declined")
                && item["type"] != "providerFailure")
        {
            if item["type"] == "fileChange"
                && !matches!(text(&item["status"]), "failed" | "declined")
            {
                let changes = diff_preview::parse_changes(item);
                if !changes.is_empty() {
                    let rendered = diff_preview::render_full(t, &changes, w.saturating_sub(3));
                    for line in rendered {
                        lines.push(format!("   {line}"));
                    }
                    return;
                }
            }
            let body = tool_output(item);
            if body.trim().is_empty() {
                return;
            }
            let output = prose::code(t, body.trim_end(), w.saturating_sub(3));
            let count = if expanded || item["type"] == "fileChange" {
                output.len()
            } else {
                4
            };
            for line in tail(&output, 0, count) {
                lines.push(format!("   {line}"))
            }
        }
    }
}

fn image_lines(item: &Value, text_only: bool) -> Vec<String> {
    let count = item["imageCount"].as_u64().unwrap_or(0);
    if count == 0 {
        return Vec::new();
    }
    let mut out = vec![format!("   图片 {count} 张")];
    if text_only {
        out.push("   当前模型看不到这张图（原图已保留）".into());
        out.push("   输入 /model vision 换一个能看图的模型".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_preserves_the_passage_until_returning_to_the_bottom() {
        let mut feed = Feed::default();
        for i in 0..20 {
            feed.user(format!("上文 {i}"));
        }
        feed.rows
            .push(Entry::Message("answer".into(), "部分内容".into()));
        let mut scroll = 7;
        let before = feed.viewport(Theme::Plain, 56, 5, &mut scroll);
        feed.update(
            "item/agentMessage/delta",
            &json!({"itemId":"answer",
            "delta":"\n一\n二\n三\n四\n已完成"}),
        );
        let after = feed.viewport(Theme::Plain, 56, 5, &mut scroll);
        assert!(feed.unread);
        assert_eq!(before.lines, after.lines);
        assert!(scroll > 7);
        let bottom = feed.viewport(Theme::Plain, 56, 5, &mut 0);
        assert!(bottom.lines.join("").contains("已完成"));
        assert!(!feed.unread);
    }

    #[test]
    fn individual_tools_toggle_independently_until_an_all_tools_action() {
        let mut feed = Feed::default();
        for id in ["first", "second"] {
            feed.rows.push(Entry::Tool(json!({
                "type":"commandExecution", "status":"completed", "command":"ls",
                "id":id,"aggregatedOutput":format!("result-{id}\na\nb\nc")
            })));
        }
        let view = |feed: &mut Feed| feed.viewport(Theme::Plain, 56, 15, &mut 0).lines.join("");
        assert!(!view(&mut feed).contains("result-"));
        feed.toggle_tool(0, 0);
        let one = view(&mut feed);
        assert!(one.contains("result-first") && !one.contains("result-second"));
        feed.toggle_all();
        let both = view(&mut feed);
        assert!(both.contains("result-first") && both.contains("result-second"));
        feed.toggle_tool(feed.latest_tool().unwrap(), 0);
        assert_eq!(view(&mut feed), one);
    }

    #[test]
    fn image_lines_show_text_only_notice_only_for_text_models() {
        let item = json!({"type":"fileChange", "imageCount": 2});
        let text_only = image_lines(&item, true).join("\n");
        assert!(text_only.contains("图片 2 张"));
        assert!(text_only.contains("当前模型看不到这张图"));
        assert!(text_only.contains("/model vision"));
        let vision = image_lines(&item, false).join("\n");
        assert_eq!(vision, "   图片 2 张");
        assert!(image_lines(&json!({"type":"fileChange"}), true).is_empty());
    }
}
