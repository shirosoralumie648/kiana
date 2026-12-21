//! Folds are byte ranges in the draft. A label is display-only: copying
//! label-looking text into another draft can never recover a previous paste.
use super::{Editor, prompt_text};
use kiana_config::settings::schema::PasteSettings;
use std::ops::Range;

#[derive(Clone)]
pub(super) struct Fold {
    span: Range<usize>,
    label: String,
}

#[derive(Default, Clone)]
pub(super) struct Folds {
    ranges: Vec<Fold>,
    serial: u64,
}

impl Folds {
    pub(super) fn starts_at(&self, at: usize) -> Option<usize> {
        self.ranges
            .iter()
            .find(|f| f.span.start == at)
            .map(|f| f.span.end)
    }
    pub(super) fn ends_at(&self, at: usize) -> Option<usize> {
        self.ranges
            .iter()
            .find(|f| f.span.end == at)
            .map(|f| f.span.start)
    }
    pub(super) fn edge(&self, at: usize, right: bool) -> usize {
        self.ranges
            .iter()
            .find(|f| f.span.contains(&at) && at != f.span.start)
            .map_or(at, |f| if right { f.span.end } else { f.span.start })
    }
    pub(super) fn adjust(&mut self, range: Range<usize>, len: usize) -> Vec<Fold> {
        let mut removed = Vec::new();
        self.ranges.retain_mut(|fold| {
            if fold.span.start >= range.end {
                fold.span.start = fold.span.start - range.len() + len;
                fold.span.end = fold.span.end - range.len() + len;
            } else if fold.span.end > range.start {
                removed.push(fold.clone());
                return false;
            }
            true
        });
        removed
    }
    pub(super) fn swap(&mut self, range: Range<usize>, len: usize, saved: &mut Vec<Fold>) {
        let removed = self.adjust(range, len);
        self.ranges.append(saved);
        self.ranges.sort_by_key(|f| f.span.start);
        *saved = removed;
    }
}

impl Editor {
    pub(crate) fn paste_body(key: &str) -> Option<&str> {
        key.strip_prefix("\x1b[200~")?.strip_suffix("\x1b[201~")
    }

    pub(crate) fn paste_chat(&mut self, body: &str, settings: PasteSettings) {
        let value = prompt_text(&body.replace("\r\n", "\n").replace('\r', "\n"));
        if value.is_empty() {
            return;
        }
        let start = self.at;
        // Only a framed chat transcript can raise the normal form limit.
        let lines = value.lines().count().max(1);
        let limit = if lines > 20 || self.text.len() > Self::LIMIT {
            Self::LOG_LIMIT
        } else {
            Self::LIMIT
        };
        self.replace_bounded(start..start, &value, false, limit);
        if self.rejected || !settings.enabled {
            return;
        }
        if lines as u64 <= settings.max_lines && value.chars().count() as u64 <= settings.max_chars
        {
            return;
        }
        self.folds.serial += 1;
        let label = format!("［粘贴的文本 #{} · {lines} 行］", self.folds.serial);
        let index = self.folds.ranges.partition_point(|f| f.span.start < start);
        self.folds.ranges.insert(
            index,
            Fold {
                span: start..self.at,
                label,
            },
        );
    }

    /// The caret just past a paste sends normally. Left moves onto the
    /// marker so Enter can expand it, even at column zero.
    pub(crate) fn expand_paste(&mut self) -> bool {
        let Some(i) = self
            .folds
            .ranges
            .iter()
            .position(|f| f.span.start == self.at)
        else {
            return false;
        };
        self.folds.ranges.remove(i);
        self.break_group();
        true
    }

    pub(crate) fn unfold_all(&mut self) {
        self.folds.ranges.clear();
    }

    pub(crate) fn projection(&self) -> Option<Self> {
        if self.folds.ranges.is_empty() && !self.text.contains('\t') {
            return None;
        }
        let mut out = Self {
            at: self.at,
            column: self.column,
            rejected: self.rejected,
            ..Self::default()
        };
        let mut last = 0;
        for f in &self.folds.ranges {
            out.text.push_str(&self.text[last..f.span.start]);
            out.text.push_str(&f.label);
            if self.at >= f.span.end {
                out.at = out.at - f.span.len() + f.label.len();
            }
            last = f.span.end;
        }
        out.text.push_str(&self.text[last..]);
        // A tab occupies one byte like its paint-only replacement, so the
        // cursor maps back to the same source offset without terminal tabs.
        if out.text.contains('\t') {
            out.text = out.text.replace('\t', " ");
        }
        Some(out)
    }

    pub(super) fn source_offset(&self, mut pos: usize) -> usize {
        for f in &self.folds.ranges {
            if pos < f.span.start {
                break;
            }
            if pos < f.span.start + f.label.len() {
                return f.span.start;
            }
            pos = pos - f.label.len() + f.span.len();
        }
        pos
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_pastes_are_range_backed_and_undo_restores_the_right_label() {
        let mut e = Editor::new("开头");
        let first = "甲\n".repeat(3000);
        e.paste_chat(&first, PasteSettings::default());
        e.key("中");
        let second = "测".repeat(2001);
        e.paste_chat(&second, PasteSettings::default());
        let view = e.projection().unwrap();
        assert_eq!(
            view.text,
            "开头［粘贴的文本 #1 · 3000 行］中［粘贴的文本 #2 · 1 行］"
        );
        assert!(view.at_end());
        assert_eq!(e.text, format!("开头{first}中{second}"));
        assert!(!e.expand_paste());
        e.key("\x7f");
        assert_eq!(e.text, format!("开头{first}中"));
        e.key("\x1a");
        assert_eq!(e.projection().unwrap().text, view.text);
        e.key("\x1b[D");
        assert!(e.expand_paste());
        e.key("改");
        assert!(e.text.ends_with(&format!("中改{second}")));
        let row = e.projection().unwrap().lines(60, 2).carets[0];
        e.seek(row, 10);
        assert!(e.expand_paste());
        assert!(e.projection().is_none());
        assert_eq!(e.at, "开头".len());
    }
    #[test]
    fn folding_thresholds_are_exclusive_and_can_be_disabled() {
        let mut e = Editor::default();
        let mut settings = PasteSettings::default();
        e.paste_chat(&"甲\n".repeat(20), settings);
        e.paste_chat(&"甲".repeat(2000), settings);
        settings.enabled = false;
        e.paste_chat(&"乙".repeat(2001), settings);
        assert!(e.projection().is_none());
    }
}
