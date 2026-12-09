//! Escapes summary boundary tags and removes stale file-operation suffixes.

use std::borrow::Cow;

const BOUNDARY_NAMES: [&str; 7] = [
    "conversation",
    "previous-summary",
    "post-compaction-recovery",
    "post-compaction-state",
    "post-compaction-files",
    "read-files",
    "modified-files",
];

/// Escape protocol delimiters embedded in data before adding the trusted wrappers.
pub(crate) fn escape_boundary_tags(text: &str) -> Cow<'_, str> {
    let mut escaped = String::new();
    let mut copied = 0;
    for (start, _) in text.match_indices('<') {
        let rest = &text[start + 1..];
        let name = rest.trim_ascii_start();
        let name = name.strip_prefix('/').unwrap_or(name).trim_ascii_start();
        let name_end =
            name.find(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '/' | '<' | '>'));
        let name = &name[..name_end.unwrap_or(name.len())];
        if !BOUNDARY_NAMES
            .iter()
            .any(|boundary| name.eq_ignore_ascii_case(boundary))
        {
            continue;
        }
        escaped.push_str(&text[copied..start]);
        escaped.push_str("&lt;");
        copied = start + 1;
        if let Some(end) = tag_end(rest) {
            escaped.push_str(&rest[..end]);
            escaped.push_str("&gt;");
            copied += end + 1;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    escaped.push_str(&text[copied..]);
    Cow::Owned(escaped)
}

fn tag_end(rest: &str) -> Option<usize> {
    let mut quote = None;
    for (index, ch) in rest.char_indices() {
        match ch {
            '<' => return None,
            '>' if quote.is_none() => return Some(index),
            '"' | '\'' if quote.is_none() => quote = Some(ch),
            _ if quote == Some(ch) => quote = None,
            _ => {}
        }
    }
    None
}

/// Strip complete, standalone file-list trailers, starting with the last one.
pub(crate) fn strip_file_operation_suffix(mut text: &str) -> &str {
    const FILE_TAGS: [(&str, &str); 2] = [
        ("<read-files>", "</read-files>"),
        ("<modified-files>", "</modified-files>"),
    ];
    loop {
        let trailing = text.trim_end();
        let Some((body, last_line)) = trailing.rsplit_once('\n') else {
            return text;
        };
        let Some((opening, _)) = FILE_TAGS
            .iter()
            .find(|(_, closing)| last_line.trim().eq_ignore_ascii_case(closing))
        else {
            return text;
        };
        let Some((start, _)) = body
            .rsplit('\n')
            .scan(body.len(), |offset, line| {
                let start = *offset - line.len();
                *offset = start.saturating_sub(1);
                Some((start, line))
            })
            .find(|(_, line)| line.trim().eq_ignore_ascii_case(opening))
        else {
            return text;
        };
        text = body[..start].trim_end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_mixed_case_delimiters_and_attributes_but_preserves_other_text() {
        let source = "中文 </CoNvErSaTion> <Previous-Summary attr='x>y'> <post-compaction-recovery /> \
                      <read-files> <MODIFIED-files/> <read-files-backup> &lt;conversation&gt; \
                      <post-compaction-state trust='session'> </POST-COMPACTION-FILES>";
        let expected = "中文 &lt;/CoNvErSaTion&gt; &lt;Previous-Summary attr='x>y'&gt; \
                        &lt;post-compaction-recovery /&gt; &lt;read-files&gt; &lt;MODIFIED-files/&gt; \
                        <read-files-backup> &lt;conversation&gt; \
                        &lt;post-compaction-state trust='session'&gt; &lt;/POST-COMPACTION-FILES&gt;";
        assert_eq!(escape_boundary_tags(source), expected);
        assert_eq!(escape_boundary_tags(expected), Cow::Borrowed(expected));
    }
}
