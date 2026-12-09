//! Bound the result before it reaches the model, including media and formatting overhead.

use kiana_ai::types::{ImageContent, UserContentBlock};

use super::limits::{MAX_OUTPUT_BYTES, MAX_OUTPUT_LINES};
use super::{CHARS_PER_TOKEN, spill_output, text_block, utf16_len, utf16_slice};

const LINE_MARGIN: usize = 100;
const BYTE_MARGIN: usize = 2_048;
const MAX_IMAGES: usize = 32;
const IMAGE_LABEL_MARGIN: usize = 512;
const IMAGE_NOTICE: &str =
    "[Some images were omitted because they exceeded the script output limit.]";
const OUTPUT_NOTICE: &str = "[Script output truncated to the host byte or line limit.]";

fn image_bytes(image: &ImageContent) -> usize {
    image.data.len().saturating_add(image.mime_type.len())
}

fn limit_images(items: &mut Vec<UserContentBlock>) -> (usize, bool) {
    let mut left = MAX_OUTPUT_BYTES - BYTE_MARGIN;
    let mut count = 0;
    let mut omitted = false;
    items.retain(|item| {
        let UserContentBlock::Image(image) = item else {
            return true;
        };
        let bytes = image_bytes(image).saturating_add(IMAGE_LABEL_MARGIN);
        if bytes > left || count == MAX_IMAGES {
            omitted = true;
            return false;
        }
        left -= bytes;
        count += 1;
        true
    });
    (left, omitted)
}

/// Bounds textual output by token estimate and line count, while reserving room for output
/// metadata and retained images. When a text limit is reached, the full text is written to disk.
pub(super) fn truncate_output(
    mut items: Vec<UserContentBlock>,
    max_tokens: f64,
) -> (Vec<UserContentBlock>, Option<String>) {
    let (text_bytes, omitted) = limit_images(&mut items);
    let (mut content, full_output_path) = truncate_text(items, max_tokens, text_bytes);
    if omitted {
        content.push(text_block(IMAGE_NOTICE));
    }
    (content, full_output_path)
}

fn truncate_text(
    items: Vec<UserContentBlock>,
    max_tokens: f64,
    text_bytes: usize,
) -> (Vec<UserContentBlock>, Option<String>) {
    let texts: Vec<&str> = items
        .iter()
        .filter_map(|item| match item {
            UserContentBlock::Text(text) => Some(text.text.as_str()),
            UserContentBlock::Image(_) => None,
        })
        .collect();
    let combined = texts.join("\n");
    // As in durable Codemode, using only a quarter of the byte allowance for UTF-16 units
    // leaves room for UTF-8 encoding even when the entire output is multibyte.
    let budget = (max_tokens * CHARS_PER_TOKEN as f64).min((text_bytes / 4) as f64) as usize;
    let line_budget = (MAX_OUTPUT_LINES - LINE_MARGIN) / 2;
    let length = utf16_len(&combined);
    let lines = combined.split('\n').count();
    if texts.is_empty() || (length <= budget && lines <= 2 * line_budget) {
        return (items, None);
    }
    let retained = length.min(budget);
    let head_chars = retained / 2;
    let tail_chars = retained - head_chars;
    let head = utf16_slice(&combined, 0, head_chars);
    let head = head
        .split('\n')
        .take(line_budget)
        .collect::<Vec<_>>()
        .join("\n");
    let tail = utf16_slice(&combined, length - tail_chars, length);
    let tail = tail
        .rmatch_indices('\n')
        .nth(line_budget - 1)
        .map_or(tail.as_str(), |(index, _)| &tail[index + 1..]);
    let removed = length - utf16_len(&head) - utf16_len(tail);
    let mut text = format!(
        "Warning: truncated output (original token count: {})\nTotal output lines: {lines}\n\n{head}…{} tokens truncated…{tail}",
        length.div_ceil(CHARS_PER_TOKEN),
        removed.div_ceil(CHARS_PER_TOKEN)
    );
    let full_output_path = match spill_output(&combined) {
        Ok(path) => {
            text.push_str(&format!(
                "\n\n[Full output: {} (read with offset/limit)]",
                path.display()
            ));
            Some(path.to_string_lossy().into_owned())
        }
        Err(error) => {
            text.push_str(&format!("\n\n[Could not save the full output: {error}]"));
            None
        }
    };
    let mut output = vec![text_block(text)];
    output.extend(
        items
            .into_iter()
            .filter(|item| matches!(item, UserContentBlock::Image(_))),
    );
    (output, full_output_path)
}

#[derive(Clone, Copy)]
struct Remaining {
    bytes: usize,
    lines: usize,
}

impl Remaining {
    fn charge(&mut self, bytes: usize, lines: usize) -> bool {
        if self.bytes < bytes || self.lines < lines {
            return false;
        }
        self.bytes -= bytes;
        self.lines -= lines;
        true
    }

    fn fits(&mut self, block: &UserContentBlock) -> bool {
        match block {
            UserContentBlock::Text(text) => {
                self.charge(text.text.len(), text.text.split('\n').count())
            }
            UserContentBlock::Image(image) => self.charge(image_bytes(image), 1),
        }
    }
}

/// Applies the final cap after adding the result header and file paths.
pub(super) fn cap_output(content: &mut Vec<UserContentBlock>) {
    let limit = Remaining {
        bytes: MAX_OUTPUT_BYTES,
        lines: MAX_OUTPUT_LINES,
    };
    let mut remaining = limit;
    if content.iter().all(|block| remaining.fits(block)) {
        return;
    }
    let mut remaining = limit;
    remaining.charge(OUTPUT_NOTICE.len(), 1);
    content.retain_mut(|block| {
        if remaining.fits(block) {
            return true;
        }
        let UserContentBlock::Text(text) = block else {
            return false;
        };
        if remaining.bytes == 0 || remaining.lines == 0 {
            return false;
        }
        let prefix_length = text
            .text
            .floor_char_boundary(remaining.bytes.min(text.text.len()));
        let prefix = &text.text[..prefix_length];
        let end = prefix
            .match_indices('\n')
            .nth(remaining.lines - 1)
            .map_or(prefix.len(), |(index, _)| index);
        text.text.truncate(end);
        end > 0 && remaining.charge(end, text.text.split('\n').count())
    });
    content.push(text_block(OUTPUT_NOTICE));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::codemode::execute::image_block;

    #[test]
    fn text_has_independent_utf8_byte_and_line_limits() {
        for script in [
            "汉".repeat(MAX_OUTPUT_BYTES),
            "x\n".repeat(MAX_OUTPUT_LINES),
        ] {
            let (mut content, spill) = truncate_output(vec![text_block(script.clone())], 25_000.0);
            let spill = spill.expect("the full output was saved");
            assert_eq!(std::fs::read_to_string(&spill).unwrap(), script);
            std::fs::remove_file(spill).unwrap();

            content.insert(
                0,
                text_block("Script completed\nWall time 0.0 seconds\nOutput:\n"),
            );
            let mut limit = Remaining {
                bytes: MAX_OUTPUT_BYTES,
                lines: MAX_OUTPUT_LINES,
            };
            assert!(content.iter().all(|block| limit.fits(block)));
        }
    }

    #[test]
    fn excess_images_leave_a_visible_notice_even_at_zero_script_tokens() {
        let oversized = "a".repeat(MAX_OUTPUT_BYTES);
        let items = vec![
            image_block(&oversized, "image/png"),
            image_block("YQ==", "image/png"),
        ];
        let (content, spill) = truncate_output(items, 0.0);
        let UserContentBlock::Image(image) = &content[0] else {
            panic!("expected image");
        };
        assert_eq!(image.data, "YQ==");
        assert_eq!(content[1], text_block(IMAGE_NOTICE));
        assert_eq!(content.len(), 2);
        assert!(spill.is_none());
    }

    #[test]
    fn final_cap_counts_headers_and_other_host_added_text() {
        let mut content = vec![
            text_block("Script completed\nOutput:\n"),
            text_block("字".repeat(MAX_OUTPUT_BYTES)),
            text_block("\n".repeat(MAX_OUTPUT_LINES)),
        ];
        cap_output(&mut content);
        let mut limit = Remaining {
            bytes: MAX_OUTPUT_BYTES,
            lines: MAX_OUTPUT_LINES,
        };
        assert!(content.iter().all(|block| limit.fits(block)));
        assert_eq!(content.last(), Some(&text_block(OUTPUT_NOTICE)));
    }
}
