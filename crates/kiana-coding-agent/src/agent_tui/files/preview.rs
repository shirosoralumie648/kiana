//! A local selection and its highlighted, bounded preview. Cursor positions
//! are zero-based here and converted to one-based line numbers at the edge.
use super::*;
use crate::terminal_ui::style::*;
use kiana_core::syntax_highlight::{HighlightOptions, HighlightTheme, highlight};
use std::sync::Arc;

pub(super) struct Page {
    source: source::Source,
    painted: Vec<String>,
}
impl Page {
    pub(super) fn load(
        session: &AgentSession,
        cwd: &str,
        path: &str,
        t: Theme,
    ) -> Result<Self, String> {
        let source = source::read(session, cwd, path)?;
        let mut theme = HighlightTheme::new();
        for (kind, ink) in [
            ("keyword", Blue),
            ("literal", Peach),
            ("string", Mint),
            ("comment", Hint),
            ("function", Strong),
            ("number", Peach),
            ("type", Blue),
            ("title", Strong),
        ] {
            theme.insert(kind.to_owned(), Arc::new(move |s: &str| t.ink(ink, s)));
        }
        let plain: Vec<_> = source
            .lines
            .iter()
            .map(|s| crate::terminal_ui::clean(s))
            .collect();
        // Avoid expensive grammar matching on minified single-line files.
        let painted = if let Some(ext) = Path::new(path).extension().and_then(|s| s.to_str())
            && plain.iter().all(|s| s.len() <= 2048)
        {
            let options = HighlightOptions {
                language: Some(ext.into()),
                ignore_illegals: true,
                theme,
                ..Default::default()
            };
            let lines: Vec<_> = highlight(&plain.join("\n"), &options)
                .split('\n')
                .map(str::to_owned)
                .collect();
            if lines.len() == plain.len() {
                lines
            } else {
                plain
            }
        } else {
            plain
        };
        Ok(Self { source, painted })
    }
}

#[derive(Default)]
pub(super) struct Preview {
    pub path: String,
    pub focus: bool,
    pub cursor: usize,
    pub anchor: Option<usize>,
    pub page: Option<Result<Page, String>>,
    pub job: Option<tokio::task::JoinHandle<Result<Page, String>>>,
}
impl Drop for Preview {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.abort();
        }
    }
}
impl Preview {
    fn bounds(&self) -> (usize, usize) {
        let mark = self.anchor.unwrap_or(self.cursor);
        (mark.min(self.cursor), mark.max(self.cursor))
    }
    pub fn len(&self) -> usize {
        self.page
            .as_ref()
            .and_then(|p| p.as_ref().ok())
            .map_or(0, |p| p.painted.len())
    }
    pub fn select(&mut self, top: bool, count: usize, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = if top {
            self.cursor.saturating_sub(count)
        } else {
            self.cursor
                .saturating_add(count)
                .min(self.len().saturating_sub(1))
        };
    }
    pub fn reference(&self) -> Result<source::Reference, String> {
        let (start, end) = self.bounds();
        let page = self
            .page
            .as_ref()
            .ok_or("等待预览加载。")?
            .as_ref()
            .map_err(Clone::clone)?;
        let text = page.source.range(start, end)?;
        Ok(source::Reference::new(&self.path, start, end, &text))
    }

    fn paint(
        &self,
        t: Theme,
        width: usize,
        cap: usize,
        x: usize,
        y: usize,
        hits: &mut Hits<Target>,
    ) -> Vec<String> {
        let Some(result) = &self.page else {
            return vec![t.ink(
                Hint,
                if self.path.is_empty() {
                    "选择文件查看内容"
                } else {
                    "正在读取…"
                },
            )];
        };
        let page = match result {
            Ok(p) => p,
            Err(error) => {
                return wrap(error, width)
                    .into_iter()
                    .take(cap)
                    .map(|s| t.ink(Peach, &s))
                    .collect();
            }
        };
        let (start, end) = self.bounds();
        let selection = if self.focus {
            format!(" · 第 {}–{} 行", start + 1, end + 1)
        } else {
            String::new()
        };
        let flag = if page.source.clipped {
            " · 仅显示开头"
        } else {
            ""
        };
        let mut lines = vec![t.ink(
            Strong,
            &clip(&format!("只读预览{selection}{flag}  {}", self.path), width),
        )];
        let n = cap.saturating_sub(1);
        let first = window(self.cursor, self.len(), n);
        for (i, line) in page.painted.iter().enumerate().skip(first).take(n) {
            let active = self.focus && (start..=end).contains(&i);
            let mark = if self.focus && i == self.cursor {
                "›"
            } else {
                " "
            };
            let gutter = t.ink(
                if active { Mint } else { Hint },
                &format!("{mark}{:>4} │ ", i + 1),
            );
            let row = fill(&format!("{gutter}{line}"), width);
            hits.row(x, y + lines.len(), width, Target::Preview(i));
            lines.push(if active { t.paper(Selected, &row) } else { row });
        }
        lines
    }
}

impl Ui {
    pub(in crate::agent_tui) fn file_lines(
        &self,
        items: &[Choice],
        w: usize,
        cap: usize,
        hits: &mut Hits<Target>,
        y: usize,
    ) -> Vec<String> {
        let preview = &self.files.preview;
        let split = w >= 72;
        let left = if split {
            (w / 3).min(42)
        } else if preview.focus {
            0
        } else {
            w
        };
        let right = w.saturating_sub(left + usize::from(split));
        let t = self.theme;
        let mut list = vec![];
        if left > 0 {
            list.push(t.ink(
                Strong,
                &clip(&format!(" 项目文件   ./{}", self.files.dir), left),
            ));
            let n = cap.saturating_sub(1);
            for (i, row) in menu::choices(t, items, self.selected, left, n)
                .into_iter()
                .enumerate()
            {
                let index = window(self.selected, items.len(), n) + i;
                if index < items.len() {
                    hits.row(0, y + i + 1, left, Target::Choice(index));
                }
                list.push(row);
            }
        }
        if right == 0 {
            return list;
        }
        let body = preview.paint(t, right, cap, w - right, y, hits);
        if !split {
            return body;
        }
        (0..cap)
            .map(|i| {
                format!(
                    "{}{}{}",
                    fill(list.get(i).map_or("", String::as_str), left),
                    t.ink(Rule, "│"),
                    body.get(i).map_or("", String::as_str)
                )
            })
            .collect()
    }
}
