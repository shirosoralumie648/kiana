//! Source text normalization shared by parsing and execution.

/// ECMA-262 `WhiteSpace` and `LineTerminator`. Unlike Rust whitespace, this includes FEFF
/// and excludes U+0085.
fn is_js_whitespace(ch: char) -> bool {
    matches!(
        ch,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

pub(super) fn js_trim_start(text: &str) -> &str {
    text.trim_start_matches(is_js_whitespace)
}

pub(super) fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

pub(super) struct MarkdownFence<'a> {
    leading: &'a str,
    pub(super) body: &'a str,
    trailing: &'a str,
}

impl MarkdownFence<'_> {
    pub(super) fn preceding_lines(&self) -> usize {
        self.leading.bytes().filter(|byte| *byte == b'\n').count() + 1
    }

    pub(super) fn replace_with(&self, body: &str) -> String {
        format!("{}\n{body}{}", self.leading, self.trailing)
    }
}

pub(super) fn markdown_fence(input: &str) -> Option<MarkdownFence<'_>> {
    let start = js_trim_start(input);
    let (opening, rest) = start.split_once('\n')?;
    if !matches!(js_trim(opening), "```" | "```js" | "```ts") {
        return None;
    }
    let through_closing = rest.trim_end_matches(is_js_whitespace);
    let closing_start = through_closing.rfind('\n').map_or(0, |index| index + 1);
    if js_trim(&through_closing[closing_start..]) != "```" {
        return None;
    }
    let before_opening = &input[..input.len() - start.len()];
    let leading = before_opening
        .rfind('\n')
        .map_or("", |index| &input[..=index]);
    let after_closing = &rest[through_closing.len()..];
    Some(MarkdownFence {
        leading,
        body: &rest[..closing_start],
        trailing: after_closing
            .find('\n')
            .map_or("", |index| &after_closing[index..]),
    })
}

pub(crate) fn strip_markdown_code_fence(input: String) -> String {
    match markdown_fence(&input) {
        Some(fence) => fence.replace_with(fence.body),
        None => input,
    }
}
