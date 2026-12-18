//! 记录修复时替换的文本范围，让后续解析错误仍能指向原始输入。

use std::{borrow::Cow, ops::Range};

pub(super) struct Edits<'a> {
    source: &'a str,
    text: Cow<'a, str>,
    spans: Vec<Edit>,
}

struct Edit {
    source: Range<usize>,
    output: Range<usize>,
}

impl<'a> Edits<'a> {
    pub(super) fn new(source: &'a str) -> Self {
        Self {
            source,
            text: Cow::Borrowed(source),
            spans: Vec::new(),
        }
    }

    pub(super) fn replace(&mut self, source: Range<usize>, replacement: &str) {
        let copied_through = self.spans.last().map_or(0, |edit| edit.source.end);
        if matches!(self.text, Cow::Borrowed(_)) {
            self.text = Cow::Owned(String::with_capacity(self.source.len()));
        }
        let output = self.text.to_mut();
        output.push_str(&self.source[copied_through..source.start]);
        let start = output.len();
        output.push_str(replacement);
        self.spans.push(Edit {
            source,
            output: start..output.len(),
        });
    }

    pub(super) fn finish(mut self) -> Self {
        if let Some(last) = self.spans.last() {
            self.text.to_mut().push_str(&self.source[last.source.end..]);
        }
        self
    }

    pub(super) fn as_str(&self) -> &str {
        &self.text
    }

    pub(super) fn into_text(self) -> Cow<'a, str> {
        self.text
    }

    pub(super) fn changed(&self) -> bool {
        !self.spans.is_empty()
    }

    pub(super) fn source_offset(&self, offset: usize) -> usize {
        let (mut source_end, mut output_end) = (0, 0);
        for edit in &self.spans {
            if offset < edit.output.start {
                break;
            }
            if offset < edit.output.end {
                return edit.source.start;
            }
            source_end = edit.source.end;
            output_end = edit.output.end;
        }
        source_end + (offset - output_end)
    }
}
