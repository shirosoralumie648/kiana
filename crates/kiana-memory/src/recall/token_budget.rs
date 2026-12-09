use super::{RecalledMemory, ranking, render::render_memory_block};

/// 按字符类型估算 token。CJK 字符按 1.75 计，ASCII 按单词、数字和符号计。
pub fn estimate_tokens(text: &str) -> usize {
    // Accumulate quarter tokens and only round up once for the entire string.
    let mut quarters: usize = 0;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        quarters += match ch {
            ch if ch.is_ascii_alphabetic() => {
                let mut length = 1;
                while chars.next_if(char::is_ascii_alphabetic).is_some() {
                    length += 1;
                }
                length.max(4)
            }
            ch if ch.is_ascii_digit() => {
                let mut length: usize = 1;
                while chars.next_if(char::is_ascii_digit).is_some() {
                    length += 1;
                }
                length.div_ceil(3) * 4
            }
            ch if ranking::is_cjk(ch)
                || matches!(ch, '\u{3000}'..='\u{303f}' | '\u{ff01}'..='\u{ff60}') =>
            {
                7
            }
            ' ' | '\t' => 1,
            ch if ch.is_ascii() => 2,
            _ => 4,
        };
    }
    quarters.div_ceil(4)
}

pub(super) fn truncate_memory_block(
    memory: &mut RecalledMemory,
    header: &str,
    footer: &str,
    token_budget: usize,
) -> Option<String> {
    let original = std::mem::take(&mut memory.body);
    if original.is_empty() {
        return None;
    }
    let mut low = 0;
    let mut high = original.len() - 1;
    // Search only UTF-8 prefixes and estimate the delivered form, including escaping and framing.
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        let end = original.floor_char_boundary(middle);
        memory.body = format!("{}…", &original[..end]);
        let block = render_memory_block(memory);
        if estimate_tokens(&format!("{header}{block}{footer}")) <= token_budget {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    let end = original.floor_char_boundary(low);
    if end == 0 {
        return None;
    }
    memory.body = format!("{}…", &original[..end]);
    let block = render_memory_block(memory);
    (estimate_tokens(&format!("{header}{block}{footer}")) <= token_budget).then_some(block)
}
