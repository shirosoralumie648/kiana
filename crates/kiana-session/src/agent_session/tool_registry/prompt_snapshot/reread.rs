//! Confirm a full rule reread or initial nested overlay only from the outgoing request.
use super::*;

#[derive(Debug, Clone)]
pub(super) struct RereadConfirmation {
    pub(super) snapshot: PromptSnapshot,
    pub(super) guard: scope::BranchGuard,
    pub(super) paths: Vec<(String, String)>,
}

impl Core {
    pub(super) fn nested_overlay(&self, path: &str) -> Option<AgentMessage> {
        lock(&self.pending_instruction_overlays)
            .iter()
            .find(|overlay| overlay.message_key.strip_prefix("instruction:") == Some(path))
            .map(|overlay| overlay.message.clone())
    }

    pub(super) fn reread_paths_in_request(
        &self,
        context: &kiana_ai::types::TranscriptContext,
        snapshot: &PromptSnapshot,
    ) -> Vec<(String, String)> {
        if self.resource_loader_id.and_then(lookup_loader).is_none() {
            return Vec::new();
        }
        let files = self.instruction_snapshot().files;
        let mut confirmed = Vec::new();
        // Never use a historical overlay to clear an outstanding update. Newly
        // discovered files enter the same post-response confirmation as rereads.
        for file in &files {
            if file.truncated
                || snapshot
                    .instructions
                    .iter()
                    .any(|old| old.path == file.path)
                || snapshot
                    .pending_instructions
                    .iter()
                    .any(|pending| pending.path == file.path)
            {
                continue;
            }
            let Some(AgentMessage::Standard(overlay)) = self.nested_overlay(&file.path) else {
                continue;
            };
            if context.0.messages.contains(&overlay)
                && matches!(self.read_instruction(&file.path, Some(file.origin)), InstructionRead::Allowed(current) if current == file.content)
            {
                confirmed.push((file.path.clone(), file.content.clone()));
            }
        }
        for pending in &snapshot.pending_instructions {
            let (true, Some(target), Some(notice_key)) = (
                pending.requires_reread,
                pending.target.as_ref(),
                pending.reread_notice_key.as_ref(),
            ) else {
                continue;
            };
            let Some(notice_index) = context.0.messages.iter().rposition(|message| {
                message_key(&AgentMessage::Standard(message.clone())) == *notice_key
            }) else {
                continue;
            };
            let origin = files
                .iter()
                .find(|file| file.path == pending.path)
                .map(|file| file.origin);
            if !matches!(self.read_instruction(&pending.path, origin), InstructionRead::Allowed(ref current) if current == target)
            {
                continue;
            }
            let Ok(expected_path) =
                kiana_tools::path_utils::resolve_read_path(&pending.path, &self.cwd).canonicalize()
            else {
                continue;
            };
            let numbered = numbered_full_text(target);
            let suffix = &context.0.messages[notice_index + 1..];
            let matched = suffix.iter().enumerate().any(|(index, message)| {
                let Message::Assistant(assistant) = message else {
                    return false;
                };
                assistant.content.iter().any(|block| {
                    let AssistantContentBlock::ToolCall(call) = block else {
                        return false;
                    };
                    if call.name != "read" || call.arguments.len() != 1 {
                        return false;
                    }
                    let Some(path) = call.arguments.get("path").and_then(|value| value.as_str())
                    else {
                        return false;
                    };
                    if kiana_tools::path_utils::resolve_read_path(path, &self.cwd)
                        .canonicalize()
                        .ok()
                        .as_ref()
                        != Some(&expected_path)
                    {
                        return false;
                    }
                    suffix[index + 1..]
                        .iter()
                        .find_map(|message| match message {
                            Message::ToolResult(result) if result.tool_call_id == call.id => {
                                Some(result)
                            }
                            _ => None,
                        })
                        .is_some_and(|result| {
                            if result.is_error || result.tool_name != "read" {
                                return false;
                            }
                            match result.content.as_slice() {
                                [UserContentBlock::Text(text)] => {
                                    text.text.as_str() == target.as_str() || text.text == numbered
                                }
                                _ => false,
                            }
                        })
                })
            });
            if matched {
                confirmed.push((pending.path.clone(), target.clone()));
            }
        }
        confirmed
    }
}

pub(super) fn apply_reread_paths(snapshot: &mut PromptSnapshot, paths: &[(String, String)]) {
    for (path, content) in paths {
        snapshot
            .pending_instructions
            .retain(|pending| pending.path != *path);
        snapshot
            .instructions
            .retain(|instruction| instruction.path != *path);
        snapshot.instructions.push(PromptInstruction {
            path: path.clone(),
            content: content.clone(),
        });
    }
}

impl Core {
    pub(super) fn reread_paths_still_current(&self, paths: &[(String, String)]) -> bool {
        if self.resource_loader_id.and_then(lookup_loader).is_none() {
            return false;
        }
        let files = self.instruction_snapshot().files;
        paths.iter().all(|(path, target)| {
            let origin = files.iter().find(|file| file.path == *path).map(|file| file.origin);
            matches!(self.read_instruction(path, origin), InstructionRead::Allowed(content) if content.as_str() == target.as_str())
        })
    }
}

fn numbered_full_text(content: &str) -> String {
    if content.is_empty() {
        return String::new();
    }
    let mut lines: Vec<&str> = content.split('\n').collect();
    let implicit_last = content.ends_with('\n');
    if implicit_last {
        lines.pop();
    }
    let total = lines.len();
    lines
        .iter()
        .enumerate()
        .map(|(index, &line)| {
            let text = if index + 1 < total || implicit_last {
                line.strip_suffix('\r').unwrap_or(line)
            } else {
                line
            };
            format!("{}\t{}", index + 1, text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn finish_completed_instructions(snapshot: &mut PromptSnapshot) {
    let completed: Vec<PendingInstruction> = snapshot
        .pending_instructions
        .iter()
        .filter(|pending| pending.chunks.is_empty() && !pending.requires_reread)
        .cloned()
        .collect();
    for pending in completed {
        snapshot
            .instructions
            .retain(|file| file.path != pending.path);
        if let Some(content) = pending.target {
            snapshot.instructions.push(PromptInstruction {
                path: pending.path,
                content,
            });
        }
    }
    snapshot
        .pending_instructions
        .retain(|pending| !pending.chunks.is_empty() || pending.requires_reread);
}
