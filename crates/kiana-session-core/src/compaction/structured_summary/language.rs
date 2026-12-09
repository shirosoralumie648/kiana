//! Detect clear Chinese input without requiring a locale or a platform language library.

use kiana_agent_core::types::AgentMessage;

use crate::compaction::pruning::typed_user_text;

fn han_character(ch: char) -> bool {
    matches!(
        ch,
        '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}'
    )
}

pub(crate) fn chinese_prose(text: &str) -> bool {
    count_prose_scripts(text).is_some_and(|(han, latin)| han > 0 && han * 2 >= latin)
}

/// Check only clear Chinese user prose and wholly non-Han summaries.
pub(crate) fn chinese_was_lost(messages: &[AgentMessage], summary: &str) -> bool {
    !summary.contains(han_character) && clearly_chinese(messages)
}

pub(crate) fn clearly_chinese(messages: &[AgentMessage]) -> bool {
    let mut total_han = 0usize;
    let mut total_latin = 0usize;
    for text in messages.iter().filter_map(typed_user_text) {
        let Some((han, latin)) = count_prose_scripts(&text) else {
            return false;
        };
        total_han += han;
        total_latin += latin;
    }
    total_han >= 2 && total_han * 2 >= total_latin
}

fn count_prose_scripts(text: &str) -> Option<(usize, usize)> {
    let stripped = strip_code_spans(text);
    let mut han = 0usize;
    let mut latin = 0usize;
    let mut token = String::new();
    let flush = |token: &mut String, latin: &mut usize| {
        if !token.is_empty() {
            if !is_technical_token(token) {
                *latin += token.chars().filter(char::is_ascii_alphabetic).count();
            }
            token.clear();
        }
    };
    for ch in stripped.chars() {
        match ch {
            '\u{3040}'..='\u{30ff}' | '\u{ac00}'..='\u{d7af}' => return None,
            ch if han_character(ch) => {
                flush(&mut token, &mut latin);
                han += 1;
            }
            ch if ch.is_ascii() && !ch.is_ascii_whitespace() => token.push(ch),
            _ => flush(&mut token, &mut latin),
        }
    }
    flush(&mut token, &mut latin);
    Some((han, latin))
}

fn strip_code_spans(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('`') {
        out.push_str(&rest[..index]);
        let after = &rest[index..];
        if let Some(body) = after.strip_prefix("```") {
            out.push(' ');
            if let Some(end) = body.find("```") {
                rest = &body[end + 3..];
            } else {
                return out;
            }
        } else {
            let body = &after[1..];
            if let Some(end) = body.find('`')
                && !body[..end].contains('\n')
            {
                out.push(' ');
                rest = &body[end + 1..];
            } else {
                out.push(' ');
                rest = body;
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_technical_token(raw: &str) -> bool {
    const EDGE: [char; 15] = [
        '"', '\'', '(', ')', '[', ']', '{', '}', '<', '>', ',', ';', ':', '!', '?',
    ];
    let trimmed = raw.trim_matches(EDGE).trim_matches('.');
    if trimmed.is_empty() {
        return true;
    }
    trimmed.contains("://")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("::")
        || trimmed.contains('_')
        || trimmed.starts_with("--")
        || trimmed.contains('.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ai::types::{Message, UserContent, UserMessage};

    fn user(text: &str) -> AgentMessage {
        AgentMessage::Standard(Message::User(UserMessage {
            role: Default::default(),
            content: UserContent::Text(text.to_owned()),
            timestamp: 1,
        }))
    }

    #[test]
    fn recognizes_chinese_mixed_with_rust_file_paths_and_code() {
        assert!(clearly_chinese(&[user(
            "修一下 crates/kiana-ai/src/api/openai_responses.rs"
        )]));
        assert!(clearly_chinese(&[
            user("帮我排查一下登录超时的问题"),
            user("crates/kiana-ai/src/http/reqwest_client.rs"),
            user("运行 `cargo nextest run --workspace` 报错了"),
        ]));
        assert!(!clearly_chinese(&[user(
            "Fix crates/kiana-ai/src/api/openai_responses.rs"
        )]));
        assert!(!clearly_chinese(&[
            user("请生成两份中文测试报告"),
            user("Use this English phrase in the report."),
        ]));
        assert!(!clearly_chinese(&[user("日本語のテストです")]));
    }
}
