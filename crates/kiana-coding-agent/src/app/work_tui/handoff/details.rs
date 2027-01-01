use super::{ChangedFile, Extra};
use kiana_session::personal_home::progress as desk;
use serde_json::Value;

/// A hint is not authorization: the command still checks the Work owner.
pub(in crate::app::work_tui) fn feedback_target(t: &Value) -> Option<(&str, &str)> {
    fn token(value: &Value) -> Option<&str> {
        let value = value.as_str()?;
        (!value.is_empty()
            && value.len() <= 128
            && value.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
            }))
        .then_some(value)
    }
    if state(t) != "accepted"
        || t["outdated"] != false
        || t["receipt"]["lifecycle"] != "accepted"
        || t["receipt"]["workId"].as_i64().is_none_or(|id| id <= 0)
        || t["receipt"]["progress"]["revision"].as_u64().is_none()
    {
        return None;
    }
    let uid = token(&t["receipt"]["workUid"])?;
    // The command parser treats positive decimal input as a local WorkId.
    if uid.parse::<i64>().is_ok_and(|id| id > 0) {
        return None;
    }
    Some((uid, token(&t["receipt"]["runId"])?))
}

pub(super) fn technical(t: &Value, extra: Option<&Extra>, open: bool) -> Vec<String> {
    if !open {
        return vec!["技术细节（已收起，按 T 展开）".into()];
    }
    let receipt = &t["receipt"];
    let progress = &receipt["progress"];
    let mut lines = vec!["技术细节（已展开，按 T 收起）".into()];
    push_field(&mut lines, "工单编号", &t["id"]);
    push_field(&mut lines, "项目", &t["project"]);
    push_field(&mut lines, "状态", &t["state"]);
    if let Some(parent) = t["activity"]["parent"].as_str() {
        lines.push(format!("原工单：{parent}"));
    }
    push_field(&mut lines, "目标", &t["objective"]);
    push_field(&mut lines, "交付说明", &t["delivery"]);
    push_field(&mut lines, "Work", &receipt["workId"]);
    push_field(&mut lines, "Work UID", &receipt["workUid"]);
    push_field(&mut lines, "Run", &receipt["runId"]);
    if feedback_target(t).is_some() {
        lines.push("实际使用遇到问题：返回交付详情按 B 反馈；需在原 Work 所属会话中操作。".into());
    }
    let revision = if progress["revision"].is_null() {
        &receipt["revision"]
    } else {
        &progress["revision"]
    };
    push_field(&mut lines, "修订", revision);
    push_field(&mut lines, "工作区版本", &progress["workspaceRevision"]);
    push_field(&mut lines, "生命周期", &receipt["lifecycle"]);
    push_field(&mut lines, "阶段", &receipt["phase"]);
    push_field(&mut lines, "证据条数", &receipt["evidence"]);
    push_field(&mut lines, "检查状态", &progress["checks"]);
    push_field(&mut lines, "执行状态", &progress["execution"]["status"]);
    push_field(&mut lines, "执行者终态", &progress["workerStatus"]);
    push_field(&mut lines, "规划用量（token）", &progress["leadTokens"]);
    push_field(&mut lines, "助手总用量（token）", &progress["workerTokens"]);
    push_field(&mut lines, "停止原因", &progress["stopReason"]);
    push_field(&mut lines, "阻塞原因", &progress["blocker"]);
    push_field(&mut lines, "已升级", &progress["escalated"]);
    let o = ops(t);
    if o.writes + o.edits + o.commands + o.failed > 0 {
        lines.push(format!(
            "工具操作：写入 {} · 编辑 {} · 命令 {} · 失败 {}",
            o.writes, o.edits, o.commands, o.failed
        ));
    }
    for (index, (family, status)) in check_results(t).iter().enumerate() {
        lines.push(format!("检查 {}：{family} · {status}", index + 1));
    }
    let requirements = requirements(t);
    if !requirements.is_empty() {
        lines.push("要求与检查：".into());
        for row in &requirements {
            let mut line = format!("  {}（{}）{}", row.label, row.status, row.requirement);
            if let Some(number) = row.check_number {
                line.push_str(&format!(" · 检查 {number}"));
            }
            if !row.reason.is_empty() {
                line.push_str(&format!(" · {}", row.reason));
            }
            lines.push(line);
        }
    }
    technical_extra(&mut lines, extra);
    let waiting = waiting(t);
    if !waiting.is_empty() {
        lines.push(format!("等待前置：{}", waiting.join("、")));
    }
    if let Some(at) = t["createdAtMs"].as_u64() {
        lines.push(format!("创建时间：{}", desk::time(at)));
    }
    if let Some(at) = t["updatedAtMs"].as_u64() {
        lines.push(format!("更新时间：{}", desk::time(at)));
    }
    if let Some(hint) = t["takeHint"].as_str()
        && !hint.is_empty()
    {
        lines.push(format!("提示：{hint}"));
    }
    lines
}

fn technical_extra(lines: &mut Vec<String>, extra: Option<&Extra>) {
    let Some(extra) = extra else {
        return;
    };
    if let Some(reason) = &extra.first_protection_failure {
        lines.push(reason.clone());
    }
    if !extra.steps.is_empty() {
        lines.push("已保存的工具步骤：".into());
        for (index, step) in extra.steps.iter().enumerate() {
            let call = step.tool_call_id.as_deref().unwrap_or("-");
            lines.push(format!(
                "  {}. {} · {} · {} · call={call} · args={} · out={}",
                index + 1,
                step.tool,
                step.status,
                if step.ok { "成功" } else { "未成功" },
                step.args_sha256,
                step.output_sha256
            ));
        }
    }
    if extra.files_known {
        lines.push("文件改动：".into());
        for file in &extra.files {
            let old = file
                .old_path
                .as_ref()
                .map(|old| format!(" · 原路径 {old}"))
                .unwrap_or_default();
            let count = if file.counted {
                format!("+{} −{}", file.added, file.removed)
            } else {
                "增删行数未知".into()
            };
            lines.push(format!(
                "  {} · {} · {count}{old}",
                file.path,
                file.kind.as_str()
            ));
        }
    }
    if let Some(terminal) = &extra.terminal {
        let mut parts = vec![format!("状态 {}", terminal.status)];
        if let Some(reason) = &terminal.stop_reason {
            parts.push(format!("停止原因 {reason}"));
        }
        if let Some(error) = &terminal.error {
            parts.push(format!("错误 {error}"));
        }
        if let Some(reason) = &terminal.reason {
            parts.push(format!("说明 {reason}"));
        }
        lines.push(format!("终态：{}", parts.join(" · ")));
    }
}

fn push_field(lines: &mut Vec<String>, label: &str, value: &Value) {
    let text = value_text(value);
    if !text.is_empty() {
        lines.push(format!("{label}：{text}"));
    }
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub(super) struct Requirement<'a> {
    pub(super) requirement: &'a str,
    pub(super) status: &'a str,
    pub(super) label: &'a str,
    pub(super) reason: &'a str,
    pub(super) check_number: Option<u64>,
}

pub(super) fn requirements(t: &Value) -> Vec<Requirement<'_>> {
    t["coverage"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let requirement = row["requirement"].as_str()?;
            Some(Requirement {
                requirement,
                status: row["status"].as_str().unwrap_or_default(),
                label: row["label"].as_str().unwrap_or_default(),
                reason: row["reason"].as_str().unwrap_or_default(),
                check_number: row["checkNumber"].as_u64(),
            })
        })
        .collect()
}

pub(super) fn uncovered(t: &Value) -> Vec<String> {
    requirements(t)
        .into_iter()
        .filter(|row| matches!(row.status, "uncovered" | "unavailable" | "pending"))
        .map(|row| row.requirement.to_owned())
        .collect()
}

pub(super) fn check_results(t: &Value) -> Vec<(String, String)> {
    t["receipt"]["progress"]["checkResults"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            (
                row["family"].as_str().unwrap_or_default().to_owned(),
                row["status"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

pub(super) fn first_failed_check(t: &Value) -> Option<String> {
    check_results(t)
        .into_iter()
        .find(|(_, status)| status == "failed")
        .map(|(family, _)| family_label(&family))
}

pub(super) fn family_label(family: &str) -> String {
    match family {
        "file_exists" => "文件存在".into(),
        "file_non_empty" => "文件非空".into(),
        "file_json_valid" => "JSON 格式".into(),
        "file_json_exact" => "JSON 内容精确匹配".into(),
        "file_csv_columns" => "CSV 列名".into(),
        "file_written" => "文件写入".into(),
        "tests_passed" => "测试命令".into(),
        "undecidable" => "人工核对".into(),
        _ => "自动检查".into(),
    }
}

pub(super) fn check_status_label(status: &str) -> &'static str {
    match status {
        "passed" => "通过",
        "failed" => "未通过",
        "unverified" => "尚未验证",
        _ => "状态未知",
    }
}

pub(super) fn blocker_reason(blocker: &str) -> String {
    match blocker {
        "authority" => "助手需要你确认权限后才能继续".into(),
        "scope" => "需要你确认这次改动的范围".into(),
        "dependency" => "需要你先协调依赖".into(),
        "budget" => "需要你确认预算".into(),
        "evidence" => "助手没有留下足够的验收依据，需要你补充确认".into(),
        _ => "需要你决定接下来怎么做".into(),
    }
}

pub(super) fn blocker_label(blocker: &str) -> &'static str {
    match blocker {
        "authority" => "需确认权限",
        "scope" => "需确认范围",
        "dependency" => "需协调依赖",
        "budget" => "需确认预算",
        "evidence" => "需补验收依据",
        _ => "需用户决策",
    }
}

pub(super) fn token_stop_notice(t: &Value, extra: Option<&Extra>) -> Option<String> {
    if !matches!(state(t), "failed" | "needs_review")
        || stop_reason(t, extra).as_deref() != Some("token_capped")
    {
        return None;
    }
    let receipt = &t["receipt"];
    let p = &receipt["progress"];
    if p["workerStatus"] == "failed"
        && p["stopReason"] == "token_capped"
        && receipt["runId"].is_string()
        && let Ok(execution) = serde_json::from_value::<
            kiana_session::subagent::WorkExecutionEvidence,
        >(p["execution"].clone())
        && let Some(notice) = execution.token_stop_notice()
    {
        return Some(notice);
    }
    Some("用到了 token 上限，助手已停止。".into())
}

pub(super) fn stop_reason_reason(reason: &str) -> String {
    match reason {
        "token_capped" => "助手做到 token 上限就停了".into(),
        "turn_capped" => "助手做到轮数上限就停了".into(),
        "cost_capped" => "助手做到费用上限就停了".into(),
        "time_capped" => "助手做到时间上限就停了".into(),
        "loop_capped" => "助手重复调用同一个工具，被提前停下".into(),
        "model_length_capped" => "模型输出被截断，没能做完".into(),
        "permission_denied" => "助手没有权限继续".into(),
        "error" => "工具或模型出错，没能做完".into(),
        "interrupted" => "执行被中断，没能做完".into(),
        _ => "助手提前停止，没能做完".into(),
    }
}

pub(super) fn stop_reason(t: &Value, extra: Option<&Extra>) -> Option<String> {
    t["receipt"]["progress"]["stopReason"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            extra
                .and_then(|extra| extra.terminal.as_ref())
                .and_then(|terminal| terminal.stop_reason.clone())
        })
}

#[derive(Clone, Copy, Default)]
pub(super) struct Ops {
    pub(super) writes: u64,
    pub(super) edits: u64,
    pub(super) commands: u64,
    pub(super) failed: u64,
}

pub(super) fn ops(t: &Value) -> Ops {
    let operations = &t["receipt"]["progress"]["operations"];
    Ops {
        writes: number(&operations["writes"]),
        edits: number(&operations["edits"]),
        commands: number(&operations["commands"]),
        failed: number(&operations["failed"]),
    }
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}

pub(super) fn state(t: &Value) -> &str {
    t["state"].as_str().unwrap_or_default()
}

pub(super) fn outdated(t: &Value) -> bool {
    t["outdated"] == true
}

pub(super) fn waiting(t: &Value) -> Vec<String> {
    t["waitingFor"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

pub(super) fn blocker(t: &Value) -> Option<String> {
    t["receipt"]["progress"]["blocker"]
        .as_str()
        .map(str::to_owned)
}

pub(super) fn ticket_ready(t: &Value) -> bool {
    !outdated(t) && waiting(t).is_empty()
}

pub(super) fn known_files(extra: Option<&Extra>) -> Option<&[ChangedFile]> {
    extra
        .filter(|extra| extra.files_known)
        .map(|extra| extra.files.as_slice())
}

pub(super) fn no_changes(t: &Value, extra: Option<&Extra>) -> bool {
    let o = ops(t);
    ["writes", "edits", "commands"].iter().all(|key| {
        t["receipt"]["progress"]["operations"][key]
            .as_u64()
            .is_some()
    }) && o.writes + o.edits == 0
        && known_files(extra).is_some_and(|files| files.is_empty())
}
