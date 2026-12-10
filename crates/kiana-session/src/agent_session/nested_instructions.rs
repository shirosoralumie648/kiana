//! 成功读取项目文件后发现子目录指令，并为之后的模型请求保留临时 user 消息。
//!
//! 读取和目录去重在会话线程的事件循环内同步完成，每次只探测文件到 cwd 之间的目录。
//! 原文快照保留加载器的字节计数，正文转义在构造请求消息时应用。消息只挂载到请求副本，
//! 生命周期由会话和资源重载决定，与每次 run 重置的召回消息独立。

use std::collections::HashMap;

use kiana_resources::loader::instructions::InstructionsResult;
use kiana_tools::path_utils::resolve_read_path;
use serde_json::Value;

use super::*;

pub(super) struct NestedInstructionState {
    loaded_instruction_paths: HashSet<PathBuf>,
    nested_instruction_dirs: HashSet<PathBuf>,
    pending_read_paths: HashMap<String, String>,
    nested: InstructionsResult,
}

impl NestedInstructionState {
    pub(super) fn new(eager: &InstructionsResult) -> Self {
        Self {
            loaded_instruction_paths: eager
                .files
                .iter()
                .map(|file| path_key(&file.path))
                .collect(),
            nested_instruction_dirs: HashSet::new(),
            pending_read_paths: HashMap::new(),
            nested: InstructionsResult::default(),
        }
    }

    pub(super) fn append_to(&self, result: &mut InstructionsResult) {
        result.files.extend(self.nested.files.iter().cloned());
        for diagnostic in &self.nested.diagnostics {
            if !result.diagnostics.contains(diagnostic) {
                result.diagnostics.push(diagnostic.clone());
            }
        }
    }
}

impl Core {
    pub(super) fn remember_instruction_read(&self, tool_call_id: &str, args: &Value) {
        if let Some(path) = args.get("path").and_then(Value::as_str) {
            lock(&self.nested_instructions)
                .pending_read_paths
                .insert(tool_call_id.to_owned(), path.to_owned());
        }
    }

    pub(super) fn clear_instruction_reads(&self) {
        lock(&self.nested_instructions).pending_read_paths.clear();
    }

    pub(super) fn finish_instruction_read(&self, tool_call_id: &str, is_error: bool) {
        let mut state = lock(&self.nested_instructions);
        let Some(path) = state.pending_read_paths.remove(tool_call_id) else {
            return;
        };
        if is_error || self.remote_tools.is_some() {
            return;
        }
        let Some(loader) = self.resource_loader_id.and_then(lookup_loader) else {
            return;
        };
        let Ok(cwd) = Path::new(&self.cwd).canonicalize() else {
            return;
        };
        let Ok(path) = resolve_read_path(&path, &self.cwd).canonicalize() else {
            return;
        };
        if !path.starts_with(&cwd) || !path.is_file() {
            return;
        }

        let mut dirs: Vec<_> = path
            .ancestors()
            .skip(1)
            .take_while(|dir| *dir != cwd)
            .filter(|dir| state.nested_instruction_dirs.insert(dir.to_path_buf()))
            .map(Path::to_path_buf)
            .collect();
        if dirs.is_empty() {
            return;
        }
        dirs.reverse();
        let InstructionsResult { files, diagnostics } = loader.load_nested_instructions(&dirs);
        state.nested.diagnostics.extend(diagnostics);
        if files.is_empty() {
            return;
        }

        let escape = loader.instruction_escape();
        let mut overlays = lock(&self.pending_instruction_overlays);
        for file in files {
            if state.loaded_instruction_paths.insert(path_key(&file.path)) {
                let content = escape.escape_content(&file.content);
                overlays.push(PendingMemoryContext {
                    message_key: format!("instruction:{}", file.path),
                    message: AgentMessage::Standard(Message::User(UserMessage {
                        role: UserRole::User,
                        content: UserContent::Blocks(vec![text_content(format!(
                            "Contents of {}:\n\n{content}",
                            file.path
                        ))]),
                        timestamp: 0,
                    })),
                });
                state.nested.files.push(file);
            }
        }
    }

    pub(super) fn reset_instruction_state(&self, eager: &InstructionsResult) {
        let mut state = lock(&self.nested_instructions);
        lock(&self.pending_instruction_overlays).clear();
        *state = NestedInstructionState::new(eager);
    }
}

fn path_key(path: &str) -> PathBuf {
    let path = Path::new(path);
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}
