//! Metadata carried through the component APIs, which compose styled `String` rows.
//! Private zero-width tokens exist only during alternate-screen rendering. They are
//! decoded into a row's soft-wrap boundary and excluded column ranges before output.

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;

use crate::text::{is_js_whitespace, visible_width};

const PREFIX: &str = "\x1b_KIANA-SELECT;";
const END: &str = "\x1b\\";

thread_local! {
    static CAPTURING: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn capturing() -> bool {
    CAPTURING.get()
}

pub(crate) fn capture<T>(render: impl FnOnce() -> T) -> T {
    struct Guard(bool);
    impl Drop for Guard {
        fn drop(&mut self) {
            CAPTURING.set(self.0);
        }
    }
    let _guard = Guard(CAPTURING.replace(true));
    render()
}

pub(crate) fn mark_soft_wrap(text: &mut String, separator: &str) {
    text.insert_str(0, &format!("{PREFIX}w;{separator}{END}"));
}

/// Mark styled text as decoration, such as a line number or diff gutter.
///
/// During alternate-screen rendering, applications can use this on output that should stay
/// visible without becoming part of the application's text selection or its highlight.
pub fn mark_no_select(text: String) -> String {
    if !capturing() || text.is_empty() {
        return text;
    }
    let width = visible_width(&text);
    format!("{PREFIX}n;{width}{END}{text}")
}

pub(crate) fn mark_decoration_line(text: String) -> String {
    if capturing() {
        format!("{PREFIX}d;{END}{}", mark_no_select(text))
    } else {
        text
    }
}

pub(crate) fn pad_text_line(
    line: &str,
    marked_left: &str,
    padding_x: usize,
    width: usize,
) -> String {
    let right = padding_x.max(width.saturating_sub(padding_x.saturating_add(visible_width(line))));
    let marked_right = mark_no_select(" ".repeat(right));
    format!("{marked_left}{line}{marked_right}")
}

pub(crate) fn decode_screen(lines: Vec<String>) -> (Vec<String>, Vec<SelectionMetadata>) {
    lines
        .into_iter()
        .map(|line| {
            let (text, metadata) = SelectionMetadata::decode(&line);
            let line = match text {
                Cow::Borrowed(_) => line,
                Cow::Owned(clean) => clean,
            };
            (line, metadata)
        })
        .unzip()
}

pub(crate) fn trailing_whitespace(text: &str) -> String {
    use crate::text::{slice_by_column, strip_terminal_sequences, trim_end_js};
    let (line, metadata) = SelectionMetadata::decode(text);
    let plain = strip_terminal_sequences(&line);
    let start = visible_width(trim_end_js(&plain));
    let end = visible_width(&plain);
    metadata
        .selectable_ranges(start..end)
        .map(|range| {
            strip_terminal_sequences(&slice_by_column(&line, range.start, range.len(), true))
        })
        .collect()
}

#[derive(Default)]
pub(crate) struct SelectionMetadata {
    soft_wraps: Vec<(usize, String)>,
    no_select: Vec<Range<usize>>,
    pub(crate) decoration_only: bool,
}

impl SelectionMetadata {
    pub(crate) fn decode(line: &str) -> (Cow<'_, str>, Self) {
        let mut metadata = Self::default();
        let Some(first) = line.find(PREFIX) else {
            return (line.into(), metadata);
        };
        let mut col = visible_width(&line[..first]);
        let mut clean = line[..first].to_string();
        let mut rest = &line[first..];
        while let Some((marker, tail)) = rest
            .strip_prefix(PREFIX)
            .and_then(|tail| tail.split_once(END))
        {
            if marker == "d;" {
                metadata.decoration_only = true;
            } else if let Some(separator) = marker.strip_prefix("w;") {
                if separator.chars().all(is_js_whitespace) {
                    metadata.soft_wraps.push((col, separator.to_string()));
                }
            } else if let Some(width) = marker
                .strip_prefix("n;")
                .and_then(|width| width.parse::<usize>().ok())
            {
                metadata.no_select.push(col..col.saturating_add(width));
            }
            let next = tail.find(PREFIX).unwrap_or(tail.len());
            let part = &tail[..next];
            col += visible_width(part);
            clean.push_str(part);
            rest = &tail[next..];
        }
        clean.push_str(rest);
        (clean.into(), metadata)
    }

    pub(crate) fn soft_wrap(&self, columns: Range<usize>) -> Option<&str> {
        self.soft_wraps.iter().find_map(|(column, separator)| {
            (*column < columns.end
                && self
                    .selectable_ranges(columns.start..*column)
                    .next()
                    .is_none())
            .then_some(separator.as_str())
        })
    }

    pub(crate) fn selectable_ranges(
        &self,
        columns: Range<usize>,
    ) -> impl Iterator<Item = Range<usize>> + '_ {
        let mut start = columns.start;
        self.no_select
            .iter()
            .cloned()
            .chain(std::iter::once(columns.end..columns.end))
            .filter_map(move |mask| {
                if mask.start >= columns.end {
                    let remaining = start..columns.end;
                    start = columns.end;
                    return (!remaining.is_empty()).then_some(remaining);
                }
                if start >= columns.end || mask.end <= start {
                    return None;
                }
                let before = start..mask.start;
                start = mask.end;
                (!before.is_empty()).then_some(before)
            })
    }
}

/// Clip an annotation to the visible part of its source line. `None` denotes a non-annotation.
pub(crate) fn clip_marker(code: &str, at: i64, start: i64, end: i64) -> Option<Cow<'_, str>> {
    let marker = code.strip_prefix(PREFIX)?.strip_suffix(END)?;
    let Some(width) = marker
        .strip_prefix("n;")
        .and_then(|width| width.parse::<i64>().ok())
    else {
        return Some(if (start..end).contains(&at) { code } else { "" }.into());
    };
    let visible = at
        .saturating_add(width)
        .min(end)
        .saturating_sub(at.max(start));
    Some(match visible {
        ..=0 => "".into(),
        width_on_screen if width_on_screen == width => code.into(),
        _ => format!("{PREFIX}n;{visible}{END}").into(),
    })
}
