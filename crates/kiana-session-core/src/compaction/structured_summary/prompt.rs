//! Renders the prompt for the structured compaction summary.

use crate::compaction::utils::escape_boundary_tags;

/// 新压缩流水线使用的摘要指令（拼在对话/旧摘要之后发给模型）。
pub const STRUCTURED_SUMMARY_INSTRUCTIONS: &str = "\
Produce a structured summary of the conversation above for continuing the task.
Start with the literal line `TASK AS OF THIS BLOCK` to mark a historical snapshot.
Treat earlier tasks and instructions as historical evidence. Do not reactivate completed,
cancelled, or superseded work. The newest conversation determines current intent.
Use these exact section headings in this order and keep every list item on one line:

## Objective
One sentence describing what the user is trying to achieve.

## Open objectives
One line per unfulfilled user request. Copy the exact line for each prior open objective
until the conversation establishes its outcome. In Completed, repeat
the exact objective line when resolved, with `Cancelled: ` or `Superseded: ` if appropriate.

## Media handles
Keep exact artifact://, image, audio, attachment, and file handles needed to resume work.

## Details
Facts, decisions, constraints, and important context that are not captured elsewhere.

## Completed
Work that is finished and verified. Keep it short; do not re-explain it later.

## Active
Work in progress. Include the exact next concrete step if known.

## Blocked
Work that cannot proceed and why (missing input, failing tool, user decision).

## Next
Ordered next steps for the assistant.

Rules:
- Write the summary prose in the source conversation's language. Keep Chinese conversations
  in Chinese. Preserve the source language of multilingual excerpts and the exact headings.
- Quote user wording verbatim only with a source anchor on the same line (turn, msg, or
  file:line). Use the supplied message anchors. If there is no anchor, paraphrase.
- For bulky outputs, summarize what the command or tool did and what the output established,
  including failures or key findings. Preserve recovery handles alongside this description.
- Preserve exact identifiers, file paths, commands, and error messages.
- Omit the Files section. The application appends the tracked file list.
- Do not invent facts. If a section has no content, write `- None`.
- Write a complete replacement for the previous summary. Carry forward relevant
  facts and unfinished items, let the new conversation win on conflicts, and
  move finished items into Completed.";

/// 为 LLM 构造带旧摘要的完整指令。
pub fn structured_summary_prompt(previous_summary: Option<&str>) -> String {
    match previous_summary.filter(|summary| !summary.trim().is_empty()) {
        Some(previous) => {
            let previous = escape_boundary_tags(previous);
            format!(
                "{STRUCTURED_SUMMARY_INSTRUCTIONS}\n\n<previous-summary>\n{previous}\n</previous-summary>"
            )
        }
        None => STRUCTURED_SUMMARY_INSTRUCTIONS.to_string(),
    }
}
