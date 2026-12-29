//! Handles legacy RPC commands for session history, branches, and exports.

use std::sync::Arc;

use kiana_ext_api::events::ForkPosition;
use kiana_ext_api::types::{ForkOptions, NewSessionOptions};
use kiana_session_core::session_manager::SessionTreeNode;
use serde_json::{Map, Value};

use crate::rpc_mode::approval::{is_approval_entry, redact_approval_entry};
use crate::rpc_mode::js_values::{
    command_field, is_truthy, js_string, required_text_field, text_field_type_error,
};
use crate::rpc_mode::wire::value_line_on_large_stack;

use super::{AgentSessionFacade, RpcResponse, RpcServer, success_response, to_value};

impl RpcServer {
    pub(super) async fn handle_new_session(
        self: &Arc<Self>,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        let parent_session = command_field(command, "parentSession")
            .filter(|value| is_truthy(Some(value)))
            .map(|value| js_string(Some(value)));
        let options = parent_session.map(|parent_session| NewSessionOptions {
            parent_session: Some(parent_session),
            setup: None,
            with_session: None,
        });
        let result = self.host.new_session(options).await?;
        if !result.cancelled {
            self.rebind_session().await;
        }
        Ok(Some(success_response(
            id,
            "new_session",
            Some(cancelled_data(result.cancelled)),
        )))
    }

    pub(super) async fn handle_switch_session(
        self: &Arc<Self>,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        // TS 把原始值交给 `SessionManager.open()` -> `resolvePath()` ->
        // `normalizePath()`，非字符串在 `normalized.startsWith` 上抛 TypeError；
        // 缺失/`null` 分别是 "Cannot read properties of undefined/null ..."。
        let session_path = match command_field(command, "sessionPath") {
            Some(Value::String(path)) => path.clone(),
            other => {
                return Err(text_field_type_error(other, "normalized", "startsWith"));
            }
        };
        let (result, read_only) = self.host.switch_session_with_access(session_path).await?;
        let mut data = Map::new();
        data.insert("cancelled".to_string(), Value::Bool(result.cancelled));
        if !result.cancelled {
            self.rebind_session().await;
            if read_only {
                data.insert("readOnly".to_string(), Value::Bool(true));
            }
        }
        Ok(Some(success_response(
            id,
            "switch_session",
            Some(Value::Object(data)),
        )))
    }

    pub(super) async fn handle_fork(
        self: &Arc<Self>,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        let entry_id = js_string(command_field(command, "entryId"));
        let result = self.host.fork(entry_id, None).await?;
        if !result.cancelled {
            self.rebind_session().await;
        }
        let mut data = Map::new();
        if let Some(text) = result.selected_text {
            data.insert("text".to_string(), Value::String(text));
        }
        data.insert("cancelled".to_string(), Value::Bool(result.cancelled));
        Ok(Some(success_response(
            id,
            "fork",
            Some(Value::Object(data)),
        )))
    }

    pub(super) async fn handle_clone(
        self: &Arc<Self>,
        session: &dyn AgentSessionFacade,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        // TS: `if (!leafId)` —— 空串同样是 falsy。
        let Some(leaf_id) = session.leaf_id().filter(|leaf_id| !leaf_id.is_empty()) else {
            return Err("Cannot clone session: no current entry selected".to_string());
        };
        let options = ForkOptions {
            position: Some(ForkPosition::At),
            with_session: None,
        };
        let result = self.host.fork(leaf_id, Some(options)).await?;
        if !result.cancelled {
            self.rebind_session().await;
        }
        Ok(Some(success_response(
            id,
            "clone",
            Some(cancelled_data(result.cancelled)),
        )))
    }
}

pub(super) async fn export_html(
    session: &dyn AgentSessionFacade,
    command: &Value,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    // TS：`session.exportToHtml(outputPath)` -> `exportSessionToHtml`。后者**先**
    // 检查会话文件（内存会话 / 文件不存在），**之后**才
    // `opts.outputPath ? normalizePath(opts.outputPath) : undefined`。因此真值
    // 非字符串的 `normalizePath` TypeError 必须让位给这两个 session 级错误。
    let output_path_raw = command_field(command, "outputPath");
    let output_path = if !is_truthy(output_path_raw) {
        // `""`/`0`/`false`/`null`/缺失都走默认路径。
        None
    } else {
        match output_path_raw {
            Some(Value::String(path)) => Some(path.clone()),
            _ => {
                let Some(session_file) = session.session_file() else {
                    return Err("Cannot export in-memory session to HTML".to_string());
                };
                if !std::path::Path::new(&session_file).exists() {
                    return Err("Nothing to export yet - start a conversation first".to_string());
                }
                return Err("normalized.startsWith is not a function".to_string());
            }
        }
    };
    let path = session
        .export_html(output_path)
        .await
        .map_err(|error| error.to_string())?;
    let mut data = Map::new();
    data.insert("path".to_string(), Value::String(path));
    Ok(Some(success_response(
        id,
        "export_html",
        Some(Value::Object(data)),
    )))
}

pub(super) fn get_fork_messages(
    session: &dyn AgentSessionFacade,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let messages: Vec<Value> = session
        .get_user_messages_for_forking()
        .into_iter()
        .map(|(entry_id, text)| {
            let mut message = Map::new();
            message.insert("entryId".to_string(), Value::String(entry_id));
            message.insert("text".to_string(), Value::String(text));
            Value::Object(message)
        })
        .collect();
    let mut data = Map::new();
    data.insert("messages".to_string(), Value::Array(messages));
    Ok(Some(success_response(
        id,
        "get_fork_messages",
        Some(Value::Object(data)),
    )))
}

pub(super) async fn get_entries(
    session: &dyn AgentSessionFacade,
    command: &Value,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let mut entries = session.entries();
    if let Some(since) = command.as_object().and_then(|map| map.get("since")) {
        // TS 的 `e.id === command.since` 是严格相等：非字符串 since 永远不匹配。
        let position = since
            .as_str()
            .and_then(|since| entries.iter().position(|entry| entry.id() == since));
        let Some(position) = position else {
            return Err(format!("Entry not found: {}", js_string(Some(since))));
        };
        entries = entries.split_off(position + 1);
    }
    let leaf_id = session.leaf_id().map(Value::String).unwrap_or(Value::Null);
    let response = value_line_on_large_stack(id, "get_entries", move || {
        for entry in &mut entries {
            redact_approval_entry(entry);
        }
        let entries = serde_json::to_value(&entries).map_err(|error| error.to_string())?;
        let mut data = Map::new();
        data.insert("entries".to_string(), entries);
        data.insert("leafId".to_string(), leaf_id);
        Ok(Value::Object(data))
    })
    .await?;
    Ok(Some(response))
}

pub(super) async fn get_tree(
    session: &dyn AgentSessionFacade,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let tree = session.tree();
    let leaf_id = session.leaf_id().map(Value::String).unwrap_or(Value::Null);
    let response = value_line_on_large_stack(id, "get_tree", move || {
        let tree = tree_nodes_value(&tree);
        let mut data = Map::new();
        data.insert("tree".to_string(), tree);
        data.insert("leafId".to_string(), leaf_id);
        Ok(Value::Object(data))
    })
    .await?;
    Ok(Some(response))
}

pub(super) fn get_last_assistant_text(
    session: &dyn AgentSessionFacade,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let mut data = Map::new();
    if let Some(text) = session.get_last_assistant_text() {
        data.insert("text".to_string(), Value::String(text));
    }
    Ok(Some(success_response(
        id,
        "get_last_assistant_text",
        Some(Value::Object(data)),
    )))
}

pub(super) fn set_session_name(
    session: &dyn AgentSessionFacade,
    command: &Value,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let name = required_text_field(command, "name", "command.name", "trim")?;
    let name = kiana_json::js_string::js_trim(&name);
    if name.is_empty() {
        return Err("Session name cannot be empty".to_string());
    }
    session.set_session_name(name);
    Ok(Some(success_response(id, "set_session_name", None)))
}

pub(super) async fn get_messages(
    session: &dyn AgentSessionFacade,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let messages = session.messages();
    let response = value_line_on_large_stack(id, "get_messages", move || {
        let messages = serde_json::to_value(&messages).map_err(|error| error.to_string())?;
        let mut data = Map::new();
        data.insert("messages".to_string(), messages);
        Ok(Value::Object(data))
    })
    .await?;
    Ok(Some(response))
}

pub(super) fn get_commands(
    session: &dyn AgentSessionFacade,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let mut commands: Vec<Value> = Vec::new();
    for command in session.registered_commands() {
        commands.push(slash_command_value(
            &command.invocation_name,
            command.description.as_deref(),
            "extension",
            &command.source_info,
        )?);
    }
    for template in session.prompt_templates() {
        commands.push(slash_command_value(
            &template.name,
            Some(template.description.as_str()),
            "prompt",
            &template.source_info,
        )?);
    }
    for skill in session.skills() {
        commands.push(slash_command_value(
            &format!("skill:{}", skill.name),
            Some(skill.description.as_str()),
            "skill",
            &skill.source_info,
        )?);
    }
    let mut data = Map::new();
    data.insert("commands".to_string(), Value::Array(commands));
    Ok(Some(success_response(
        id,
        "get_commands",
        Some(Value::Object(data)),
    )))
}

fn cancelled_data(cancelled: bool) -> Value {
    let mut data = Map::new();
    data.insert("cancelled".to_string(), Value::Bool(cancelled));
    Value::Object(data)
}

/// `RpcSlashCommand` 的一项：`name`、`description?`、`source`、`sourceInfo`。
fn slash_command_value(
    name: &str,
    description: Option<&str>,
    source: &str,
    source_info: &kiana_core::source_info::SourceInfo,
) -> Result<Value, String> {
    let mut item = Map::new();
    item.insert("name".to_string(), Value::String(name.to_string()));
    if let Some(description) = description {
        item.insert(
            "description".to_string(),
            Value::String(description.to_string()),
        );
    }
    item.insert("source".to_string(), Value::String(source.to_string()));
    item.insert("sourceInfo".to_string(), to_value(source_info)?);
    Ok(Value::Object(item))
}

/// `SessionTreeNode` 没有 `Serialize`：`{ entry, children, label?, labelTimestamp? }`（递归
/// 用显式栈，深树不会栈溢出）。
fn tree_nodes_value(nodes: &[SessionTreeNode]) -> Value {
    // 每棵树单独用一个栈：若把所有根一次性压栈，先完成的根会被挂到下一个根的
    // frame 下，多根/孤儿会话的 `get_tree` 就会返回一条错误的嵌套链。
    Value::Array(nodes.iter().map(tree_node_value).collect())
}

/// 单棵树的后序迭代转换（深度不受调用栈限制）。
fn tree_node_value(root: &SessionTreeNode) -> Value {
    struct Frame<'a> {
        node: &'a SessionTreeNode,
        next_child: usize,
        children: Vec<Value>,
    }

    fn node_value(node: &SessionTreeNode, children: Vec<Value>) -> Value {
        let mut value = Map::new();
        let entry = if is_approval_entry(&node.entry) {
            let mut entry = node.entry.clone();
            redact_approval_entry(&mut entry);
            serde_json::to_value(&entry)
        } else {
            serde_json::to_value(&node.entry)
        };
        value.insert("entry".to_string(), entry.unwrap_or(Value::Null));
        value.insert("children".to_string(), Value::Array(children));
        if let Some(label) = &node.label {
            value.insert("label".to_string(), Value::String(label.clone()));
        }
        if let Some(label_timestamp) = &node.label_timestamp {
            value.insert(
                "labelTimestamp".to_string(),
                Value::String(label_timestamp.clone()),
            );
        }
        Value::Object(value)
    }

    let mut stack: Vec<Frame<'_>> = vec![Frame {
        node: root,
        next_child: 0,
        children: Vec::new(),
    }];
    while let Some(frame) = stack.last_mut() {
        if frame.next_child < frame.node.children.len() {
            let child = &frame.node.children[frame.next_child];
            frame.next_child += 1;
            stack.push(Frame {
                node: child,
                next_child: 0,
                children: Vec::new(),
            });
        } else {
            let frame = stack.pop().expect("frame just borrowed");
            let value = node_value(frame.node, frame.children);
            match stack.last_mut() {
                Some(parent) => parent.children.push(value),
                None => return value,
            }
        }
    }
    unreachable!("the stack starts with one root frame")
}
