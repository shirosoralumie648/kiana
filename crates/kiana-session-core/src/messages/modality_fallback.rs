//! Fallback placeholder for non-image media blocks (audio, file, video, document).

use kiana_ai::types::UserContentBlock;
use serde_json::Value;

pub(super) use kiana_agent_core::agent::custom_projection::MEDIA_PLACEHOLDER;
use kiana_agent_core::agent::custom_projection::is_media_block;

pub(super) fn user_blocks(blocks: &[Value]) -> Vec<UserContentBlock> {
    let mut out: Vec<UserContentBlock> = blocks
        .iter()
        .filter_map(|block| serde_json::from_value::<UserContentBlock>(block.clone()).ok())
        .collect();
    if blocks.iter().any(is_media_block) {
        out.push(UserContentBlock::Text(super::text_content(
            MEDIA_PLACEHOLDER,
        )));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn texts(blocks: &[UserContentBlock]) -> Vec<&str> {
        blocks
            .iter()
            .filter_map(|b| match b {
                UserContentBlock::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn audio_block_gets_nonempty_placeholder() {
        let blocks = vec![json!({"type": "audio", "data": "abc"})];
        let out = user_blocks(&blocks);
        assert!(texts(&out).iter().any(|t| *t == MEDIA_PLACEHOLDER));
        assert!(!MEDIA_PLACEHOLDER.is_empty());
    }

    #[test]
    fn malformed_file_block_gets_placeholder() {
        let blocks = vec![json!({"type": "file"})];
        let out = user_blocks(&blocks);
        assert_eq!(texts(&out), vec![MEDIA_PLACEHOLDER]);
    }

    #[test]
    fn text_and_audio_keeps_text_and_adds_placeholder() {
        let blocks = vec![
            json!({"type": "text", "text": "listen"}),
            json!({"type": "input_audio"}),
        ];
        let out = user_blocks(&blocks);
        assert_eq!(texts(&out), vec!["listen", MEDIA_PLACEHOLDER]);
    }

    #[test]
    fn unknown_non_media_block_behavior_unchanged() {
        let blocks = vec![json!({"type": "weird", "value": 1})];
        let out = user_blocks(&blocks);
        assert!(out.is_empty());
    }
}
