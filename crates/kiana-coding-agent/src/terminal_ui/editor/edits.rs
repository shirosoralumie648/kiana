//! Reversible, draft-local edits. Group continuous typing but keep a paste,
//! completion or cut as a single step regardless of its size.
use super::Editor;
use std::{collections::VecDeque, ops::Range};

#[derive(Clone)]
struct Edit {
    start: usize,
    before: usize,
    removed: String,
    inserted: String,
    folds: Vec<super::pastes::Fold>,
}

#[derive(Clone, Default)]
pub(super) struct Edits {
    undo: VecDeque<Edit>,
    redo: Vec<Edit>,
    join: bool,
    killed: String,
}

impl Editor {
    pub(super) fn break_group(&mut self) {
        self.edits.join = false;
    }

    pub(super) fn replace(&mut self, range: Range<usize>, value: &str, typing: bool) {
        let limit = if self.text.len() > Self::LIMIT {
            Self::LOG_LIMIT
        } else {
            Self::LIMIT
        };
        self.replace_bounded(range, value, typing, limit);
    }

    pub(super) fn replace_bounded(
        &mut self,
        range: Range<usize>,
        value: &str,
        typing: bool,
        limit: usize,
    ) {
        self.rejected = self.text.len() - range.len() + value.len() > limit;
        if self.rejected || range.is_empty() && value.is_empty() {
            return;
        }
        if !typing && !value.is_empty() {
            self.directly_typed = false;
        }
        let start = range.start;
        let folds = self.folds.adjust(range.clone(), value.len());
        let log = &mut self.edits;
        log.redo.clear();
        let word = typing && !value.contains(char::is_whitespace);
        if word
            && log.join
            && let Some(edit) = log.undo.back_mut()
            && start == edit.start + edit.inserted.len()
        {
            edit.inserted.push_str(value);
        } else {
            log.undo.push_back(Edit {
                start,
                before: self.at,
                removed: self.text[range.clone()].to_owned(),
                inserted: value.to_owned(),
                folds,
            });
        }
        log.join = word;
        while log.undo.len() > 100
            || log
                .undo
                .iter()
                .map(|e| e.removed.len() + e.inserted.len())
                .sum::<usize>()
                > 4 * Self::LIMIT
                && log.undo.len() > 1
        {
            log.undo.pop_front();
        }
        self.text.replace_range(range, value);
        self.at = start + value.len();
        self.column = None;
    }

    pub(super) fn cut(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.edits.killed = self.text[range.clone()].to_owned();
        }
        self.replace(range, "", false);
    }

    pub(super) fn yank(&mut self) {
        let value = self.edits.killed.clone();
        self.replace(self.at..self.at, &value, false);
    }

    pub(super) fn undo(&mut self, redo: bool) {
        self.break_group();
        if redo {
            let Some(mut e) = self.edits.redo.pop() else {
                return;
            };
            let range = e.start..e.start + e.removed.len();
            self.folds
                .swap(range.clone(), e.inserted.len(), &mut e.folds);
            self.text.replace_range(range, &e.inserted);
            self.at = e.start + e.inserted.len();
            self.edits.undo.push_back(e);
        } else {
            let Some(mut e) = self.edits.undo.pop_back() else {
                return;
            };
            let range = e.start..e.start + e.inserted.len();
            self.folds
                .swap(range.clone(), e.removed.len(), &mut e.folds);
            self.text.replace_range(range, &e.removed);
            self.at = e.before;
            self.edits.redo.push(e);
        }
        self.rejected = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_groups_typing_but_keeps_a_paste_and_a_reference_separate() {
        let mut e = Editor::new("看 ");
        for key in ["@", "文", "件"] {
            e.key(key);
        }
        e.insert_reference("@目录/文件.md");
        e.key("\x1b[200~标题\r\n正文\x1b[201~");
        e.key("\x1a");
        assert_eq!(e.text, "看 @目录/文件.md ");
        e.key("\x1a");
        assert_eq!(e.text, "看 @文件");
        e.key("\x1a");
        assert_eq!(e.text, "看 ");
        e.key("\x1bz");
        assert_eq!(e.text, "看 @文件");
        e.key("夹");
        e.key("\x1bz");
        assert_eq!(e.text, "看 @文件夹");
    }

    #[test]
    fn cuts_and_recall_restore_the_original_cursor_and_graphemes() {
        let mut e = Editor::new("一 e\u{301}🙌 二");
        e.key("\x1bb");
        e.key("\x17");
        assert_eq!(e.text, "一 二");
        e.key("\x19");
        assert_eq!(e.text, "一 e\u{301}🙌 二");
        e.recall("更早的问题");
        e.key("\x1a");
        e.key("第");
        assert_eq!(e.text, "一 e\u{301}🙌 第二");
        e.key("\x0b");
        assert_eq!(e.text, "一 e\u{301}🙌 第");
        e.key("\x19");
        assert_eq!(e.text, "一 e\u{301}🙌 第二");
    }

    #[test]
    fn undo_is_bounded_by_bytes_and_count_and_rejects_truncated_recall() {
        let mut e = Editor::new("原稿");
        e.recall(&"x".repeat(Editor::LIMIT + 1));
        assert!(e.rejected);
        assert_eq!(e.text, "原稿");
        for _ in 0..150 {
            e.key(" ");
        }
        assert_eq!(e.edits.undo.len(), 100);
        for value in ["a", "b", "c", "d"] {
            e.recall(&value.repeat(Editor::LIMIT));
        }
        assert_eq!(e.edits.undo.len(), 2);
        e.key("\x1a");
        e.key("\x1a");
        e.key("\x1a");
        assert_eq!(e.text, "b".repeat(Editor::LIMIT));
    }

    #[test]
    fn movement_can_return_to_the_caret_after_a_full_visual_row() {
        let mut e = Editor::new("甲乙丙丁");
        for _ in 0..2 {
            assert!(e.move_row(true, Some(4)));
        }
        assert_eq!(e.at, 0);
        for _ in 0..2 {
            assert!(e.move_row(false, Some(4)));
        }
        assert!(e.at_end());
        assert!(!e.move_row(false, Some(4)));
    }
}
