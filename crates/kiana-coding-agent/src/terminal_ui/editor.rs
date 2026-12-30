//! A form and composer share grapheme-aware edit keys. Control sequences
//! from pasted content are never emitted back into the terminal.
mod edits;
mod pastes;
use super::matches_key;
use kiana_tui::text::truncate_to_width;
use kiana_tui::{
    keys::decode_printable_key,
    text::{get_grapheme_segmenter, grapheme_width},
};

pub(crate) fn clean(value: &str) -> String {
    prompt_text(value).replace('\t', "  ")
}

fn prompt_text(value: &str) -> String {
    value
        .chars()
        .filter(|&c| {
            (!c.is_control() || matches!(c, '\n' | '\t'))
                && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .collect::<String>()
}

#[derive(Clone)]
pub(crate) struct Editor {
    pub text: String,
    at: usize,
    column: Option<usize>,
    edits: edits::Edits,
    folds: pastes::Folds,
    pub(crate) rejected: bool,
    // 整体清空（Ctrl+C）和手动删空要分开：前者取消原位编辑并恢复原文，后者按删除处理。
    cleared: bool,
    // 预填、粘贴和历史内容即使经过编辑，也不能当作直接键入的本机操作。
    directly_typed: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            text: String::new(),
            at: 0,
            column: None,
            edits: Default::default(),
            folds: Default::default(),
            rejected: false,
            cleared: true,
            directly_typed: true,
        }
    }
}

/// A visible slice of the draft. The prefix includes the prompt and any
/// horizontal scroll marker. Byte offsets always describe the unstyled text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Caret {
    start: usize,
    end: usize,
    pub(super) prefix: usize,
}

pub(crate) struct View {
    pub(crate) lines: Vec<String>,
    pub(crate) cursor: (usize, usize),
    pub(crate) carets: Vec<Caret>,
}

impl Editor {
    pub(crate) fn seek(&mut self, row: Caret, cell: usize) {
        self.break_group();
        if let Some(mut view) = self.projection() {
            view.seek(row, cell);
            self.at = self.source_offset(view.at);
            self.column = None;
            return;
        }
        let Some(line) = self.text.get(row.start..row.end) else {
            return;
        };
        self.at = row.start;
        self.column = None;
        let mut remaining = cell.saturating_sub(row.prefix);
        for g in get_grapheme_segmenter().segment(line) {
            let width = grapheme_width(g.segment);
            if width > remaining {
                break;
            }
            self.at += g.segment.len();
            remaining -= width;
        }
    }

    pub(crate) const LIMIT: usize = 64 * 1024;
    const LOG_LIMIT: usize = 1024 * 1024;
    pub(crate) const TOO_LONG: &str = "超过 64 KiB，未插入。编辑草稿后再提交";

    pub fn new(text: impl Into<String>) -> Self {
        let text = clean(&text.into().replace("\r\n", "\n").replace('\r', "\n"));
        Self {
            at: text.len(),
            column: None,
            edits: Default::default(),
            folds: Default::default(),
            rejected: text.len() > Self::LIMIT,
            cleared: false,
            directly_typed: false,
            text,
        }
    }

    pub(crate) fn directly_typed(&self) -> bool {
        self.directly_typed && !self.text.chars().any(char::is_control)
    }

    pub(crate) fn was_cleared(&self) -> bool {
        self.cleared
    }
    /// A recalled item is one undoable replacement of the original draft.
    pub(crate) fn recall(&mut self, body: &str) {
        let limit = if body.lines().take(21).count() > 20 {
            Self::LOG_LIMIT
        } else {
            Self::LIMIT
        };
        self.replace_bounded(0..self.text.len(), &prompt_text(body), false, limit);
    }

    pub(crate) fn at_end(&self) -> bool {
        self.at == self.text.len()
    }

    pub(crate) fn reference(&self) -> Option<&str> {
        if self.folds.ends_at(self.at).is_some() {
            return None;
        }
        self.text[..self.at]
            .rsplit(char::is_whitespace)
            .next()?
            .strip_prefix('@')
    }
    pub(crate) fn insert_reference(&mut self, value: &str) {
        let from = self.reference().map_or(self.at, |s| self.at - s.len() - 1);
        let space = if self.text[..from].ends_with(|c: char| !c.is_whitespace()) {
            " "
        } else {
            ""
        };
        let suffix = if self.text[self.at..].starts_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        let next = format!("{space}{value}{suffix}");
        self.replace(from..self.at, &next, false);
    }
    fn before(&self) -> usize {
        if let Some(start) = self.folds.ends_at(self.at) {
            return start;
        }
        self.at
            - get_grapheme_segmenter()
                .segment(&self.text[..self.at])
                .last()
                .map_or(0, |s| s.segment.len())
    }
    fn after(&self) -> usize {
        if let Some(end) = self.folds.starts_at(self.at) {
            return end;
        }
        self.at
            + get_grapheme_segmenter()
                .segment(&self.text[self.at..])
                .next()
                .map_or(0, |s| s.segment.len())
    }
    /// Move between logical lines, retaining the requested cell column when
    /// passing a shorter line or a double-width glyph.
    fn vertical(&mut self, up: bool) {
        let current = self.text[..self.at].rfind('\n').map_or(0, |i| i + 1);
        let wanted = *self
            .column
            .get_or_insert_with(|| kiana_tui::text::visible_width(&self.text[current..self.at]));
        let start = if up {
            if current == 0 {
                return;
            }
            self.text[..current - 1].rfind('\n').map_or(0, |i| i + 1)
        } else {
            let Some(i) = self.text[self.at..].find('\n') else {
                return;
            };
            self.at + i + 1
        };
        self.at = start;
        let mut cells = 0;
        let line = self.text[start..].split('\n').next().unwrap_or_default();
        for g in get_grapheme_segmenter().segment(line) {
            cells += grapheme_width(g.segment);
            if cells > wanted {
                break;
            }
            self.at += g.segment.len();
        }
    }

    /// Move along the same visual rows that compose() paints. Only fall back
    /// to input history or transcript navigation at the outer edges.
    pub(crate) fn move_row(&mut self, up: bool, wrap: Option<usize>) -> bool {
        self.break_group();
        if let Some(mut visible) = self.projection() {
            let moved = visible.move_row(up, wrap);
            self.at = self.source_offset(visible.at);
            self.column = visible.column;
            return moved;
        }
        let Some(width) = wrap else {
            let before = self.at;
            self.vertical(up);
            return self.at != before;
        };
        let view = self.lines(width, 3);
        let (x, y) = view.cursor;
        let Some(row) = y
            .checked_add_signed(if up { -1 } else { 1 })
            .and_then(|index| view.carets.get(index))
            .copied()
        else {
            // A full final row has a caret-only continuation. It is painted
            // only while the caret is there, but Down must still reach it.
            if !up
                && !self.at_end()
                && view.carets[y].end == self.text.len()
                && kiana_tui::text::visible_width(&view.lines[y]) >= width.max(2)
            {
                self.column.get_or_insert(x);
                self.at = self.text.len();
                return true;
            }
            return false;
        };
        let column = self.column.unwrap_or(x);
        self.seek(row, column);
        // At a soft wrap the byte just past a row belongs to the next row.
        if self.at == row.end
            && self.at > row.start
            && self.at < self.text.len()
            && !self.text[self.at..].starts_with('\n')
        {
            self.at = self.before();
        }
        self.column = Some(column);
        true
    }

    fn previous_word(&self) -> usize {
        let prefix = self.text[..self.at].trim_end();
        self.folds.edge(
            prefix.trim_end_matches(|c: char| !c.is_whitespace()).len(),
            false,
        )
    }

    fn next_word(&self) -> usize {
        let rest = self.text[self.at..].trim_start();
        self.folds.edge(
            self.text.len() - rest.trim_start_matches(|c: char| !c.is_whitespace()).len(),
            true,
        )
    }

    pub fn key(&mut self, k: &str) {
        let is = |id| matches_key(k, id);
        if is("up") || is("down") {
            self.move_row(is("up"), None);
            return;
        }
        self.column = None;
        if is("left") || is("ctrl+b") {
            self.at = self.before();
        } else if is("right") || is("ctrl+f") {
            self.at = self.after();
        } else if is("alt+b") || is("ctrl+left") || is("alt+left") {
            self.at = self.previous_word();
        } else if is("alt+f") || is("ctrl+right") || is("alt+right") {
            self.at = self.next_word();
        } else if is("home") || is("ctrl+a") {
            self.at = 0;
        } else if is("end") || is("ctrl+e") {
            self.at = self.text.len();
        } else if is("backspace") {
            self.replace(self.before()..self.at, "", false);
        } else if is("delete") || is("ctrl+d") {
            self.replace(self.at..self.after(), "", false);
        } else if is("ctrl+u") {
            self.cut(0..self.at);
        } else if is("ctrl+k") {
            self.cut(self.at..self.text.len());
        } else if is("ctrl+w") || is("alt+backspace") {
            self.cut(self.previous_word()..self.at);
        } else if is("alt+d") {
            self.cut(self.at..self.next_word());
        } else if is("ctrl+y") {
            self.yank();
        } else if is("ctrl+_") || is("ctrl+/") || is("ctrl+z") {
            self.undo(false);
        } else if is("alt+z") || is("ctrl+shift+z") {
            self.undo(true);
        } else {
            let pasted = k
                .strip_prefix("\x1b[200~")
                .and_then(|s| s.strip_suffix("\x1b[201~"));
            let value = if let Some(data) = pasted {
                clean(&data.replace("\r\n", "\n").replace('\r', "\n"))
            } else if is("shift+enter") || is("ctrl+j") {
                "\n".to_owned()
            } else if let Some(value) = decode_printable_key(k) {
                clean(&value)
            } else if !k.chars().any(char::is_control) {
                clean(k)
            } else {
                return;
            };
            if !value.is_empty() {
                self.replace(self.at..self.at, &value, pasted.is_none());
            }
            return;
        }
        self.break_group();
    }

    /// Wrap at cell boundaries, including an empty cell when the caret is
    /// just past a full row. Crop around the caret, not the end of the draft.
    pub(crate) fn lines(&self, width: usize, cap: usize) -> View {
        let width = width.max(2);
        let cap = cap.max(1);
        let mut lines = vec![String::new()];
        let mut starts = vec![0];
        let mut cells = 0;
        let mut cursor = None;
        let mut byte = 0;
        for g in get_grapheme_segmenter().segment(&self.text) {
            let hard = g.segment == "\n";
            let n = if hard { 0 } else { grapheme_width(g.segment) };
            if !hard && cells + n > width {
                starts.push(byte);
                lines.push(String::new());
                cells = 0;
            }
            if byte == self.at {
                cursor = Some((cells.min(width - 1), lines.len() - 1));
            }
            if hard {
                starts.push(byte + 1);
                lines.push(String::new());
                cells = 0;
            } else {
                lines
                    .last_mut()
                    .expect("wrapping starts with one line and only appends")
                    .push_str(g.segment);
                cells += n;
            }
            byte += g.segment.len();
        }
        if cursor.is_none() && cells >= width {
            starts.push(byte);
            lines.push(String::new());
            cells = 0;
        }
        let (x, y) = cursor.unwrap_or((cells, lines.len() - 1));
        let start = super::style::window(y, lines.len(), cap);
        let lines: Vec<_> = lines.into_iter().skip(start).take(cap).collect();
        let carets = lines
            .iter()
            .zip(&starts[start..])
            .map(|(line, &start)| Caret {
                start,
                end: start + line.len(),
                prefix: 0,
            })
            .collect();
        View {
            lines,
            cursor: (x, y - start),
            carets,
        }
    }

    /// Return a horizontally scrolled viewport and the cursor's cell offset.
    pub(super) fn window(&self, width: usize) -> View {
        debug_assert!(!self.text.contains('\n'));
        let left = &self.text[..self.at];
        let right = &self.text[self.at..];
        let mut used = 0;
        let mut start = left.len();
        let cells = get_grapheme_segmenter().segment(left).collect::<Vec<_>>();
        for c in cells.iter().rev() {
            let n = grapheme_width(c.segment);
            if used + n >= width.saturating_sub(1) {
                break;
            }
            start -= c.segment.len();
            used += n;
        }
        let marker = if start > 0 { "…" } else { "" };
        let line = format!("{marker}{}{right}", &left[start..]);
        let line = truncate_to_width(&line, width, "", false);
        let prefix = usize::from(start > 0);
        let end = start + line.len().saturating_sub(marker.len());
        View {
            lines: vec![line],
            cursor: (used + prefix, 0),
            carets: vec![Caret { start, end, prefix }],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_tui::text::visible_width;
    #[test]
    fn line_feed_is_distinct_from_send() {
        assert!(matches_key("\r", "enter"));
        assert!(!matches_key("\n", "enter"));
        let mut e = Editor::new("一");
        e.key("\n");
        e.key("二");
        e.key("\x1b[13;2u");
        assert_eq!(e.text, "一\n二\n");
    }

    #[test]
    fn caret_follows_hard_and_soft_breaks_when_scrolled() {
        let mut e = Editor::new("甲乙\r\n一e\u{301}三四");
        let View {
            lines: rows,
            cursor: (x, y),
            ..
        } = e.lines(4, 2);
        assert_eq!(rows, ["三四", ""]);
        assert_eq!((x, y), (0, 1));
        e.key("\x1b[D");
        let View {
            lines: rows,
            cursor: (x, y),
            ..
        } = e.lines(4, 2);
        assert_eq!(rows, ["一e\u{301}", "三四"]);
        assert_eq!((x, y), (2, 1));
        e.key("\x01");
        let v = e.lines(3, 1);
        assert_eq!(v.lines, ["甲"]);
        assert_eq!(v.cursor, (0, 0));
    }

    #[test]
    fn an_oversized_paste_never_partially_overwrites_a_draft() {
        let mut e = Editor::new("原文");
        e.key(&format!("\x1b[200~{}\x1b[201~", "a".repeat(Editor::LIMIT)));
        assert!(e.rejected);
        assert_eq!(e.text, "原文");
        e.key("\x1b[D");
        assert!(e.rejected);
        e.key("来");
        assert!(!e.rejected);
        assert_eq!(e.text, "原来文");
    }

    #[test]
    fn clicking_a_cell_preserves_graphemes_and_scroll_offsets() {
        let mut e = Editor::new("上\n甲乙e\u{301}🙌");
        let view = e.lines(4, 2);
        assert_eq!(view.lines, ["甲乙", "e\u{301}🙌"]);
        e.seek(view.carets[0], 3);
        e.key("!");
        assert_eq!(e.text, "上\n甲!乙e\u{301}🙌");
        let mut e = Editor::new("ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        let view = e.window(7);
        assert!(view.lines[0].starts_with('…'));
        e.seek(view.carets[0], 2);
        e.key("!");
        assert!(e.text.ends_with("V!WXYZ"));
    }

    #[test]
    fn vertical_arrows_keep_the_cell_column_across_short_lines() {
        let mut e = Editor::new("一e\u{301}三\n\nabc");
        e.key("\x1b[A");
        e.key("\x1b[A");
        e.key("!");
        assert_eq!(e.text, "一e\u{301}!三\n\nabc");
        e.key("\x1b[B");
        e.key("\x1b[B");
        e.key("?");
        assert_eq!(e.text, "一e\u{301}!三\n\nabc?");
    }

    #[test]
    fn edits_keep_graphemes_and_pastes_inside_the_composer() {
        let mut e = Editor::new("产品e\u{301}🙌");
        e.key("\x1b[D");
        e.key("\x7f");
        assert_eq!(e.text, "产品🙌");
        e.key("\x1b[200~核对\r\n进度\x1b[201~");
        assert_eq!(e.text, "产品核对\n进度🙌");
        let v = e.lines(8, 1);
        assert!(visible_width(&v.lines[0]) <= 8 && v.cursor.0 < 8);
        assert!(!clean("\x1b]9;9;x\u{7}\u{202e}").contains(['\x1b', '\u{7}', '\u{202e}']));
    }

    #[test]
    fn chinese_insert_and_delete_mid_sentence_keep_the_neighbours() {
        let mut e = Editor::new("这是一句中文");
        e.key("\x1b[D");
        e.key("\x1b[D");
        for c in "测试123".chars() {
            e.key(&c.to_string());
        }
        assert_eq!(e.text, "这是一句测试123中文");
        let view = e.lines(40, 3);
        assert_eq!(view.lines, ["这是一句测试123中文"]);
        assert_eq!(view.cursor, (15, 0));
        for _ in 0..3 {
            e.key("\x7f");
        }
        assert_eq!(e.text, "这是一句测试中文");
        assert_eq!(e.lines(40, 3).cursor, (12, 0));
        for _ in 0..2 {
            e.key("\x7f");
        }
        assert_eq!(e.text, "这是一句中文");
        assert_eq!(e.lines(40, 3).cursor, (8, 0));
    }
}
