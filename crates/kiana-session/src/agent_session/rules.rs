//! 按路径加载规则：读取匹配文件后注入，写工具执行前拦截并先注入。
//!
//! 规则文件由资源加载器按路径匹配（见 `kiana_resources::loader::instructions::rules`），
//! 这里只负责会话侧的状态：已加载规则去重、读工具结束后的匹配，以及写工具执行前把
//! 对应规则放进下一次模型请求。规则正文按 `rule:` 键挂到请求副本，和子目录指令共用
//! 临时 user 消息列表；已加载路径在压缩和后续 run 中保留，直到资源重载。

use std::collections::HashSet;

use kiana_resources::loader::instructions::{
    InstructionEscape, InstructionOrigin, InstructionsResult,
};
use kiana_tools::path_utils::{resolve_read_path, resolve_to_cwd};
use serde_json::Value;

use super::*;

pub(super) struct RuleState {
    loaded_paths: HashSet<PathBuf>,
    pending_read_paths: HashMap<String, String>,
    /// 本批写工具触发、尚未随请求发给模型的规则路径；发送后清空。
    pending_visible: HashSet<PathBuf>,
    rules: InstructionsResult,
}

impl RuleState {
    pub(super) fn new(eager: &InstructionsResult) -> Self {
        Self {
            loaded_paths: eager
                .files
                .iter()
                .filter(|file| {
                    matches!(
                        file.origin,
                        InstructionOrigin::Rule | InstructionOrigin::UserRule
                    )
                })
                .map(|file| path_key(&file.path))
                .collect(),
            pending_read_paths: HashMap::new(),
            pending_visible: HashSet::new(),
            rules: InstructionsResult::default(),
        }
    }

    pub(super) fn append_to(&self, result: &mut InstructionsResult) {
        result.files.extend(self.rules.files.iter().cloned());
        for diagnostic in &self.rules.diagnostics {
            if !result.diagnostics.contains(diagnostic) {
                result.diagnostics.push(diagnostic.clone());
            }
        }
    }

    /// 规则已随请求加入上下文，清空待展示集合。
    pub(super) fn clear_pending_visible(&mut self) {
        self.pending_visible.clear();
    }
}

/// 用根指令初始化规则状态（供 `Core::new` 单行接线）。
pub(super) fn rule_state(instructions: &InstructionsResult) -> RuleState {
    RuleState::new(instructions)
}

impl Core {
    /// 根指令与本会话已加载的子目录指令、按路径规则的快照。
    pub(super) fn instruction_snapshot(&self) -> InstructionsResult {
        let loader = self
            .resource_loader_id
            .and_then(lookup_loader)
            .expect("resource loader is registered");
        let mut result = loader.get_instructions();
        lock(&self.nested_instructions).append_to(&mut result);
        lock(&self.rules).append_to(&mut result);
        result
    }

    pub(super) fn remember_rule_read(&self, tool_call_id: &str, args: &Value) {
        if let Some(path) = args.get("path").and_then(Value::as_str) {
            lock(&self.rules)
                .pending_read_paths
                .insert(tool_call_id.to_owned(), path.to_owned());
        }
    }

    pub(super) fn clear_rule_reads(&self) {
        lock(&self.rules).pending_read_paths.clear();
    }

    pub(super) fn finish_rule_read(&self, tool_call_id: &str, is_error: bool) {
        let mut state = lock(&self.rules);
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
        let result = loader.load_path_rules(&[path]);
        let escape = loader.instruction_escape();
        let mut overlays = lock(&self.pending_instruction_overlays);
        queue_rule_overlays(&mut state, &mut overlays, result, escape);
    }

    /// 写工具执行前匹配目标路径的规则；新规则先注入下一次请求并拦截本次调用。
    ///
    /// 模型看到规则后会重试同一工具调用，此时规则已加载且不再挂起，调用正常执行。
    pub(super) fn before_tool_call_rules(
        &self,
        context: &BeforeToolCallContext,
    ) -> Option<BeforeToolCallResult> {
        if self.remote_tools.is_some() {
            return None;
        }
        let args = context.args.get();
        let targets = rule_target_paths(
            &context.tool_call.name,
            &args,
            &self.permission_project_root(),
        );
        if targets.is_empty() {
            return None;
        }
        let Some(loader) = self.resource_loader_id.and_then(lookup_loader) else {
            return None;
        };
        let result = loader.load_path_rules(&targets);
        if result.files.is_empty() {
            return None;
        }
        let escape = loader.instruction_escape();
        let mut state = lock(&self.rules);
        let mut overlays = lock(&self.pending_instruction_overlays);
        let loaded = queue_rule_overlays(&mut state, &mut overlays, result, escape);
        let visible: Vec<_> = loaded
            .into_iter()
            .filter(|(_, _, key)| state.pending_visible.contains(key))
            .collect();
        if visible.is_empty() {
            return None;
        }
        let names = visible
            .iter()
            .map(|(path, trigger, _)| match trigger {
                Some(trigger) => format!("{path} (matched by {trigger})"),
                None => path.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ");
        Some(blocked_tool_result(format!(
            "Loaded path rules before this tool call: {names}. They are included in the next model request; retry this tool call to continue."
        )))
    }

    pub(super) fn reset_rule_state(&self, eager: &InstructionsResult) {
        let mut state = lock(&self.rules);
        lock(&self.pending_instruction_overlays).clear();
        *state = RuleState::new(eager);
    }
}

/// 把本次匹配到的规则加入状态并挂到请求副本；返回每条规则（路径、触发文件、去重键）。
fn queue_rule_overlays(
    state: &mut RuleState,
    overlays: &mut Vec<PendingMemoryContext>,
    result: InstructionsResult,
    escape: InstructionEscape,
) -> Vec<(String, Option<String>, PathBuf)> {
    let InstructionsResult { files, diagnostics } = result;
    for diagnostic in diagnostics {
        if !state.rules.diagnostics.contains(&diagnostic) {
            state.rules.diagnostics.push(diagnostic);
        }
    }
    let mut loaded = Vec::new();
    for file in files {
        let key = path_key(&file.path);
        let path = file.path.clone();
        let trigger = file.rule_trigger.clone();
        if state.loaded_paths.insert(key.clone()) {
            let content = escape.escape_content(&file.content);
            let matched = trigger
                .as_deref()
                .map(|trigger| format!(" (matched by {trigger})"))
                .unwrap_or_default();
            overlays.push(PendingMemoryContext {
                message_key: format!("rule:{}", file.path),
                message: AgentMessage::Standard(Message::User(UserMessage {
                    role: UserRole::User,
                    content: UserContent::Blocks(vec![text_content(format!(
                        "Rule {path}{matched}:\n\n{content}"
                    ))]),
                    timestamp: 0,
                })),
            });
            state.pending_visible.insert(key.clone());
            state.rules.files.push(file);
        }
        loaded.push((path, trigger, key));
    }
    loaded
}

/// 写工具的名称；只有会新建或修改文件的内建工具才触发写前规则加载。
fn is_rule_write_tool(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "write"
            | "write_file"
            | "create_file"
            | "edit"
            | "multi_edit"
            | "multiedit"
            | "apply_patch"
            | "patch"
            | "notebook_edit"
            | "str_replace"
            | "str_replace_editor"
            | "delete_file"
    )
}

fn raw_rule_paths(tool_name: &str, args: &Value) -> Vec<String> {
    if matches!(tool_name, "apply_patch" | "patch") {
        let args = with_apply_patch_permission_paths(args.clone());
        return args
            .get(PERMISSION_PATHS_ARG)
            .and_then(Value::as_array)
            .map(|paths| {
                paths
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
    }
    let mut raw = Vec::new();
    for key in [
        "path",
        "file_path",
        "filePath",
        "notebook_path",
        "notebookPath",
        "target_file",
    ] {
        if let Some(value) = args.get(key).and_then(Value::as_str) {
            raw.push(value.to_owned());
        }
    }
    if let Some(paths) = args.get("paths").and_then(Value::as_array) {
        raw.extend(paths.iter().filter_map(Value::as_str).map(str::to_owned));
    }
    raw
}

/// 提取写工具会触及的目标路径（按项目根解析，纯词法，不要求文件存在）。
fn rule_target_paths(tool_name: &str, args: &Value, project_root: &Path) -> Vec<PathBuf> {
    if !is_rule_write_tool(tool_name) {
        return Vec::new();
    }
    let root = project_root.to_string_lossy();
    let mut paths = Vec::new();
    for raw in raw_rule_paths(tool_name, args) {
        if raw.trim().is_empty() || raw.starts_with("file://") {
            continue;
        }
        let path = resolve_to_cwd(&raw, &root);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

fn path_key(path: &str) -> PathBuf {
    let path = Path::new(path);
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

impl AgentSession {
    /// 列出当前会话生效的规则（含全局规则）及发现时的诊断。
    pub fn list_project_rules(&self) -> crate::project_rules::ProjectRulesSnapshot {
        let settings = self.settings_manager();
        crate::project_rules::list_project_rules_with_settings(
            &self.session_cwd(),
            &settings.agent_dir().to_string_lossy(),
            &settings,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn write_tool_paths_resolve_against_project_root() {
        let root = Path::new("/repo");
        let paths = rule_target_paths(
            "write",
            &json!({"path": "migrations/001_init.sql", "content": "x"}),
            root,
        );
        assert_eq!(paths, vec![PathBuf::from("/repo/migrations/001_init.sql")]);
    }

    #[test]
    fn edit_tool_accepts_file_path_alias() {
        let root = Path::new("/repo");
        let paths = rule_target_paths("edit", &json!({"file_path": "@src/lib.rs"}), root);
        assert_eq!(paths, vec![PathBuf::from("/repo/src/lib.rs")]);
    }

    #[test]
    fn read_and_shell_tools_do_not_trigger_write_rules() {
        let root = Path::new("/repo");
        assert!(rule_target_paths("read", &json!({"path": "migrations/a.sql"}), root).is_empty());
        assert!(rule_target_paths("bash", &json!({"path": "migrations/a.sql"}), root).is_empty());
    }

    #[test]
    fn apply_patch_extracts_patch_targets() {
        let root = Path::new("/repo");
        let patch = "*** Begin Patch\n*** Add File: migrations/001_init.sql\n+create table t;\n*** End Patch";
        let paths = rule_target_paths("apply_patch", &json!({"patch": patch}), root);
        assert_eq!(paths, vec![PathBuf::from("/repo/migrations/001_init.sql")]);
    }

    #[test]
    fn missing_paths_are_ignored() {
        let root = Path::new("/repo");
        assert!(rule_target_paths("write", &json!({}), root).is_empty());
        assert!(rule_target_paths("write", &json!({"path": ""}), root).is_empty());
    }
}
