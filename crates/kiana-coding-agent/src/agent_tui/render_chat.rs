use super::*;

impl Ui {
    pub(super) fn render_chat(&mut self, cols: usize, rows: usize, mouse_enabled: bool) -> String {
        let t = self.theme;
        let inset = usize::from(cols >= 28) + usize::from(cols >= 74);
        let w = cols.saturating_sub(2 * inset + 1).max(2);
        let mut hits = Hits::new(w, rows);
        let mut lines = Vec::new();
        let compact = self.compact_shell(cols, rows);
        let authorization = self.picker == Some(Picker::Panel(super::super::Panel::Authorize));
        if rows >= 5 && !compact && (!authorization || rows >= 10) {
            if self.picker.is_none() {
                hits.row(
                    0,
                    0,
                    visible_width(&self.brand()),
                    Target::Command("/status"),
                );
            }
            lines.push(self.head(w))
        }
        if rows > 25 {
            lines.push(t.rule(w))
        }
        let input = self.compose(w, rows);
        if self.picker.is_none() {
            self.wrap = input.wrap;
        }
        let space = rows.saturating_sub(lines.len() + input.lines.len() + 2);
        let (mut before, mut menu_hits) = self.context_rows(w, rows, space);
        if authorization && rows < 10 {
            before.clear();
        }
        if let Some(picker) = self.picker {
            hits.wheel(0, 0, w, rows, Target::Picker);
            before.extend(self.picker_lines(
                picker,
                w,
                picker::capacity(picker, rows, lines.len() + input.lines.len() + before.len()),
                &mut menu_hits,
                before.len(),
            ));
        }
        let mut bottom = vec![];
        if rows >= 4 {
            bottom.push(if rows < 6 && !self.notice.is_empty() {
                t.ink(Peach, &clip(&self.notice, w))
            } else {
                self.hint(w, &mut hits, rows - 1, mouse_enabled)
            })
        }
        let room =
            rows.saturating_sub(lines.len() + before.len() + input.lines.len() + bottom.len());
        self.page = room.saturating_sub(2).max(1);
        if self.feed.empty() && self.picker.is_none() {
            let mut splash_hits = Hits::new(w, room);
            let top = lines.len();
            lines.extend(self.splash(w, room, &mut splash_hits));
            hits.place(0, top, splash_hits);
        } else if !self.feed.empty() {
            if self.picker.is_none() {
                hits.wheel(0, 0, w, rows, Target::Transcript)
            }
            let blank = usize::from(rows > 25 && room >= 8);
            let h = room.saturating_sub(2 * blank);
            let log = self.feed.viewport(t, w, h, &mut self.scroll);
            if blank > 0 {
                lines.push(String::new())
            }
            if self.picker.is_none() {
                for (y, id) in log.tools {
                    hits.row(0, lines.len() + y, w, Target::Tool(id, y));
                }
            }
            lines.extend(log.lines);
        }
        lines.resize(
            rows.saturating_sub(before.len() + input.lines.len() + bottom.len()),
            String::new(),
        );
        hits.place(0, lines.len(), menu_hits);
        lines.extend(before);
        input.targets(&mut hits, lines.len(), w, Target::Input);
        if self.picker.is_none() && !self.work && !self.bash.mode {
            let (commands, files) = if self.locale == Locale::English {
                ("/ for commands", "@ for files")
            } else {
                ("/ 查看命令", "@ 引用文件")
            };
            input.link(&mut hits, lines.len(), commands, Target::Key("\x10"));
            input.link(&mut hits, lines.len(), files, Target::Key("\x14"));
        }
        let cursor = (inset + input.cursor.0, lines.len() + input.cursor.1);
        lines.extend(input.lines);
        lines.extend(bottom);
        let pad = " ".repeat(inset);
        for line in &mut lines {
            line.insert_str(0, &pad)
        }
        self.hits.place(inset, 0, hits);
        t.frame(&lines, cols, rows, Some(cursor))
    }
}
