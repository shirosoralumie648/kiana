//! Render a read-only workflow snapshot.

use super::*;

pub(in crate::work_engine::workflows::user_flow) fn snapshot_text(
    run_id: &str,
    snapshot: &WorkflowSnapshot,
    cancelled: bool,
) -> String {
    let mut lines = vec![format!(
        "流程 {run_id}：{}",
        if cancelled {
            "已取消".to_string()
        } else {
            status_label(&snapshot.status)
        }
    )];
    let current = match &snapshot.status {
        WorkflowStatus::Running { node_id } => Some(node_id.as_str()),
        WorkflowStatus::Failed { node_id, .. } => Some(node_id.as_str()),
        WorkflowStatus::AwaitingHuman(gate) => Some(gate.node_id.as_str()),
        _ => None,
    };
    let nodes = definition_nodes(&snapshot.definition);
    snapshot_node_lines(&mut lines, nodes, snapshot, current, 1);
    if let Some(pause_id) = &snapshot.pause_id {
        lines.push(format!(
            "用户暂停；继续请确认：/flow resume {run_id} --pause-id {pause_id}"
        ));
    }
    if cancelled {
        lines.push("这个流程已取消。".to_string());
    } else if let WorkflowStatus::AwaitingHuman(gate) = &snapshot.status {
        lines.push(format!("确认：{}", gate.prompt));
        lines.push(format!("确认后运行：/flow approve {run_id}"));
    } else if let WorkflowStatus::Failed { node_id, message } = &snapshot.status {
        lines.push(format!("在节点 {node_id} 失败：{message}"));
        let pause_arg = snapshot
            .pause_id
            .as_ref()
            .map(|id| format!(" --pause-id {id}"))
            .unwrap_or_default();
        lines.push(format!("核对：/flow resume {run_id}{pause_arg}"));
        lines.push(format!(
            "重试并继续下游：/flow resume {run_id}{pause_arg} --retry"
        ));
    } else if let WorkflowStatus::Finished { output, .. } = &snapshot.status
        && !output.is_null()
    {
        lines.push(format!("结果：{}", kiana_json::stringify_native(output)));
    }
    lines.join("\n")
}

fn snapshot_node_lines(
    lines: &mut Vec<String>,
    nodes: &[Value],
    snapshot: &WorkflowSnapshot,
    current: Option<&str>,
    depth: usize,
) {
    for node in nodes {
        let id = node_id(node);
        let mark = if snapshot.completed.iter().any(|done| done == id) {
            "[x]"
        } else if current == Some(id) {
            "[>]"
        } else {
            "[ ]"
        };
        lines.push(format!(
            "{}{mark} {id} · {}",
            "  ".repeat(depth),
            node_type(node)
        ));
        if node_type(node) == "loop" {
            let body = node
                .get("body")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            snapshot_node_lines(lines, body, snapshot, current, depth + 1);
        }
    }
}
