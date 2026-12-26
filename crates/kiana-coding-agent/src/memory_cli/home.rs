//! `/memory` 无参首页：状态、条目数、最近用到的记忆与常用命令（#289）。

pub(super) fn home(session: &kiana_session::AgentSession) -> String {
    let enabled = if session.memory_enabled() {
        "已打开"
    } else {
        "未打开"
    };
    let count: usize = session
        .memory_admin()
        .list(None)
        .unwrap_or_default()
        .iter()
        .map(|scope| scope.entries.len())
        .sum();
    let recent = session.memory_recent_used();
    let recent_text = if recent.is_empty() {
        "暂无".to_string()
    } else {
        recent.join("、")
    };
    format!(
        "记忆：{enabled}\n已记录：{count} 条\n最近用到：{recent_text}\n可用：/memory on 打开 · /memory off 关闭 · /memory undo 撤销上次保存 · /memory status 详情 · /memory list 列表 · /memory check 查找"
    )
}
