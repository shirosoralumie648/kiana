//! Search and render short action lists without intercepting ordinary prompts.
use super::{Caret, Editor, clean, mouse::Hits, style::*};
use kiana_tui::text::visible_width;

#[derive(Clone, Debug)]
pub(crate) struct Choice {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) hint: String,
    pub(crate) search: String,
    pub(crate) preview: Vec<String>,
}

impl Choice {
    pub(crate) fn new(id: impl Into<String>, label: &str, hint: &str) -> Self {
        Self {
            id: id.into(),
            label: clean(label).replace('\n', " "),
            hint: clean(hint).replace('\n', " "),
            search: String::new(),
            preview: Vec::new(),
        }
    }
    pub(crate) fn with_search(mut self, text: &str) -> Self {
        self.search = clean(text).replace('\n', " ");
        self
    }
    pub(crate) fn with_preview(mut self, lines: Vec<String>) -> Self {
        self.preview = lines.into_iter().map(|line| clean(&line)).collect();
        self
    }
}

pub(crate) fn filter(mut choices: Vec<Choice>, query: &str) -> Vec<Choice> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return choices;
    }
    choices.retain(|it| {
        let text = format!("{} {} {} {}", it.id, it.label, it.hint, it.search).to_lowercase();
        q.split_whitespace().all(|s| text.contains(s))
    });
    choices.sort_by_key(|it| {
        let label = it.label.trim_start_matches(['/', ':', '@']).to_lowercase();
        if label == q || it.id.to_lowercase() == q {
            0
        } else if label.starts_with(&q) {
            1
        } else if label.contains(&q) {
            2
        } else {
            3
        }
    });
    choices
}

pub(crate) fn cycle(index: usize, len: usize, forward: bool) -> usize {
    let n = len.max(1);
    (index.min(n - 1) + if forward { 1 } else { n - 1 }) % n
}

pub(crate) fn choices(
    theme: Theme,
    items: &[Choice],
    index: usize,
    width: usize,
    cap: usize,
) -> Vec<String> {
    if cap == 0 {
        return Vec::new();
    }
    if items.is_empty() {
        return vec![format!("  {}", theme.ink(Hint, "没有匹配项   Esc 返回"))];
    }
    let i = index.min(items.len() - 1);
    let start = window(i, items.len(), cap);
    let label_width = items
        .iter()
        .map(|c| visible_width(&c.label))
        .max()
        .unwrap_or(0)
        .min((width / 2).max(12));
    items
        .iter()
        .enumerate()
        .skip(start)
        .take(cap)
        .map(|(n, item)| {
            let selected = n == i;
            let icon = if selected { "›" } else { " " };
            let left = if item.hint.is_empty() || width < 24 {
                clip(&item.label, width.saturating_sub(4))
            } else {
                fill(&item.label, label_width)
            };
            let right = clip(&item.hint, width.saturating_sub(visible_width(&left) + 6));
            let line = format!(
                " {} {}  {}",
                theme.ink(Mint, icon),
                theme.ink(if selected { Mint } else { Text }, &left),
                theme.ink(if selected { Strong } else { Hint }, &right)
            );
            theme.paper(if selected { Selected } else { Sheet }, &fill(&line, width))
        })
        .collect()
}

pub(crate) struct Composer {
    pub(crate) wrap: Option<usize>,
    pub(crate) placeholder: Option<String>,
    pub(crate) carets: Vec<(usize, Caret)>,
    pub(crate) lines: Vec<String>,
    pub(crate) cursor: (usize, usize),
}

impl Composer {
    /// Use only the clipped placeholder we actually painted, never a draft
    /// or a line of chat that happens to contain the same words.
    pub(crate) fn link<T>(&self, hits: &mut Hits<T>, y: usize, label: &str, action: T) {
        if let Some((prefix, _)) = self.placeholder.as_ref().and_then(|s| s.split_once(label)) {
            hits.row(
                self.cursor.0 + visible_width(prefix),
                y + self.cursor.1,
                visible_width(label),
                action,
            );
        }
    }
    pub(crate) fn targets<T>(
        &self,
        hits: &mut Hits<T>,
        y: usize,
        width: usize,
        action: fn(Caret) -> T,
    ) {
        for &(i, caret) in &self.carets {
            hits.row(0, y + i, width, action(caret));
        }
    }
}

/// The left rail also distinguishes commands and prompts on monochrome terminals.
pub(crate) fn compose(
    theme: Theme,
    editor: &Editor,
    prompt: &str,
    placeholder: &str,
    width: usize,
    height: usize,
    padded: bool,
) -> Composer {
    compose_accented(AccentedCompose {
        theme,
        editor,
        prompt,
        placeholder,
        width,
        height,
        padded,
        accent: Mint,
    })
}

/// `compose` 的输入参数；主输入框用调用方选定的强调色。
pub(crate) struct AccentedCompose<'a> {
    pub(crate) theme: Theme,
    pub(crate) editor: &'a Editor,
    pub(crate) prompt: &'a str,
    pub(crate) placeholder: &'a str,
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) padded: bool,
    pub(crate) accent: Ink,
}

/// Same composer with a caller-chosen rail color, used by the main prompt to
/// mirror the active permission mode.
pub(crate) fn compose_accented(input: AccentedCompose<'_>) -> Composer {
    let AccentedCompose {
        theme,
        editor,
        prompt,
        placeholder,
        width,
        height,
        padded,
        accent,
    } = input;
    // A slash is the first character of the command users can copy.
    // Other prompts are decorative and keep their breathing room.
    let space = if prompt == "/" { "" } else { " " };
    let indent = 1 + visible_width(prompt) + space.len();
    let pad = usize::from(padded && height >= 3);
    let w = width.saturating_sub(indent + 1).max(2);
    let cap = height.saturating_sub(2 * pad).clamp(1, 7);
    let preview = editor.projection();
    let editor = preview.as_ref().unwrap_or(editor);
    let view = if cap == 1 && !editor.text.contains('\n') {
        editor.window(w)
    } else {
        editor.lines(w, cap)
    };
    let mut text = view.lines;
    let (x, y) = view.cursor;
    if editor.rejected {
        let message = theme.ink(Peach, &clip(Editor::TOO_LONG, width.saturating_sub(3)));
        return Composer {
            wrap: None,
            placeholder: None,
            carets: vec![],
            lines: vec![theme.paper(Sheet, &fill(&format!(" ! {message}"), width))],
            cursor: (width, 0),
        };
    }
    let empty = editor.text.is_empty();
    if empty {
        text[0] = format!(" {}", clip(placeholder, w.saturating_sub(1)))
    }
    let mut lines = Vec::new();
    let blank = theme.paper(Sheet, &" ".repeat(width));
    if pad > 0 {
        lines.push(blank.clone())
    }
    for (i, s) in text.iter().enumerate() {
        let glyph = if i == y {
            theme.ink(accent, prompt)
        } else {
            theme.ink(accent, &fill("│", visible_width(prompt)))
        };
        let label = theme.ink(if empty { Hint } else { Strong }, s);
        lines.push(theme.paper(Sheet, &fill(&format!(" {glyph}{space}{label}"), width)));
    }
    if pad > 0 {
        lines.push(blank)
    }
    Composer {
        wrap: (cap > 1).then_some(w),
        placeholder: empty.then(|| text.remove(0)),
        carets: view
            .carets
            .into_iter()
            .enumerate()
            .map(|(i, mut row)| {
                row.prefix += indent;
                (i + pad, row)
            })
            .collect(),
        lines,
        cursor: ((indent + x).min(width.saturating_sub(1)), pad + y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slash_and_command_are_contiguous_and_the_caret_follows_the_argument() {
        let row = compose(
            Theme::Plain,
            &Editor::new("plan 目标"),
            "/",
            "",
            30,
            1,
            false,
        );
        assert_eq!(row.lines[0].trim(), "/plan 目标");
        assert_eq!(row.cursor, (visible_width(" /plan 目标"), 0));
    }

    #[test]
    fn compose_accent_colors_prompt_and_rail_without_changing_layout() {
        let plain = compose_accented(AccentedCompose {
            theme: Theme::Plain,
            editor: &Editor::new("写文件"),
            prompt: "›",
            placeholder: "",
            width: 20,
            height: 3,
            padded: true,
            accent: Red,
        });
        let base = compose(Theme::Plain, &Editor::new("写文件"), "›", "", 20, 3, true);
        assert_eq!(plain.lines, base.lines);
        assert!(plain.lines.iter().all(|line| !line.contains('\x1b')));
        assert!(plain.lines[1].contains('›'));
        assert!(plain.lines[1].contains('│') || plain.lines[1].contains('写'));
        let dark = Theme::Dark(kiana_tui::theme::TerminalColorMode::Ansi16);
        let painted = compose_accented(AccentedCompose {
            theme: dark,
            editor: &Editor::new("写文件"),
            prompt: "›",
            placeholder: "",
            width: 20,
            height: 1,
            padded: false,
            accent: Red,
        });
        assert!(painted.lines[0].contains("\x1b["));
        assert_ne!(
            painted.lines[0],
            compose(dark, &Editor::new("写文件"), "›", "", 20, 1, false).lines[0]
        );
    }

    #[test]
    fn rank_exact_command_ahead_of_description_and_allow_chinese_search() {
        let options = vec![
            Choice::new("rename", "/rename", "name a model"),
            Choice::new("model", "/model", "选择模型"),
        ];
        assert_eq!(filter(options.clone(), "model")[0].id, "model");
        assert_eq!(filter(options, "模型").len(), 1);
        assert_eq!(cycle(0, 5, false), 4);
        assert_eq!(cycle(0, 0, false), 0);
        let c = compose(
            Theme::Plain,
            &Editor::new("一二三\n好"),
            "›",
            "",
            12,
            5,
            true,
        );
        assert_eq!(c.cursor, (5, 2));
        assert!(c.lines.iter().all(|s| visible_width(s) == 12));
    }
}
