//! Renders conversation and language instructions for branch summarization.

use kiana_agent_core::types::AgentMessage;

use super::GenerateBranchSummaryOptions;
use crate::compaction::structured_summary::language::summary_language_instruction;
use crate::compaction::utils::{escape_boundary_tags, serialize_conversation};
use crate::messages::convert_to_llm;

/// 分支摘要前缀（结尾有一个空行）。
///
/// TS: `branch-summarization.ts#BRANCH_SUMMARY_PREAMBLE`（UTF-16 长度 103）
pub(super) const BRANCH_SUMMARY_PREAMBLE: &str = r#"The user explored a different conversation branch before returning here.
Summary of that exploration:

"#;

/// 分支摘要 prompt（逐字）。
///
/// TS: `branch-summarization.ts#BRANCH_SUMMARY_PROMPT`（UTF-16 长度 689）
pub(super) const BRANCH_SUMMARY_PROMPT: &str = r#"Create a structured summary of this conversation branch for context when returning later.

Use this EXACT format:

## Goal
[What was the user trying to accomplish in this branch?]

## Constraints & Preferences
- [Any constraints, preferences, or requirements mentioned]
- [Or "(none)" if none were mentioned]

## Progress
### Done
- [x] [Completed tasks/changes]

### In Progress
- [ ] [Work that was started but not finished]

### Blocked
- [Issues preventing progress, if any]

## Key Decisions
- **[Decision]**: [Brief rationale]

## Next Steps
1. [What should happen next to continue this work]

Keep each section concise. Preserve exact file paths, function names, and error messages."#;

pub(super) fn render_branch_summary_prompt(
    messages: &[AgentMessage],
    options: &GenerateBranchSummaryOptions,
    require_chinese: bool,
) -> String {
    // 先转成 LLM 消息再序列化，避免模型把它当成要继续的对话。
    let llm_messages = convert_to_llm(messages);
    let conversation = serialize_conversation(&llm_messages);

    // 空串按缺省处理，非空自定义指令可替换或追加。
    let custom_instructions = options
        .custom_instructions
        .as_deref()
        .filter(|instructions| !instructions.is_empty());
    let instructions =
        if options.replace_instructions == Some(true) && custom_instructions.is_some() {
            custom_instructions.unwrap_or_default().to_string()
        } else if let Some(custom_instructions) = custom_instructions {
            format!("{BRANCH_SUMMARY_PROMPT}\n\nAdditional focus: {custom_instructions}")
        } else {
            BRANCH_SUMMARY_PROMPT.to_string()
        };
    let mut prompt_text = format!(
        "<conversation>\n{}\n</conversation>\n\n{}",
        escape_boundary_tags(&conversation),
        escape_boundary_tags(&instructions)
    );
    if let Some(language) = options
        .output_language
        .as_deref()
        .or(require_chinese.then_some("auto"))
    {
        prompt_text.push_str("\n\n");
        prompt_text.push_str(&summary_language_instruction(language));
    }
    prompt_text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> usize {
        text.encode_utf16().count()
    }

    #[test]
    fn branch_summary_preamble_is_byte_exact() {
        assert_eq!(units(BRANCH_SUMMARY_PREAMBLE), 103);
        assert_eq!(BRANCH_SUMMARY_PREAMBLE.len(), 103);
        assert!(BRANCH_SUMMARY_PREAMBLE.ends_with("\n\n"));
    }

    #[test]
    fn branch_summary_prompt_is_byte_exact() {
        assert_eq!(units(BRANCH_SUMMARY_PROMPT), 689);
        assert_eq!(BRANCH_SUMMARY_PROMPT.len(), 689);
        assert!(
            BRANCH_SUMMARY_PROMPT
                .starts_with("Create a structured summary of this conversation branch")
        );
        assert!(BRANCH_SUMMARY_PROMPT.ends_with("error messages."));
    }
}
