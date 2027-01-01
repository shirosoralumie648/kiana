use super::details::*;
use super::{ChangedFile, Extra, FileKind, Step};
use serde_json::Value;

fn protection_failure(t: &Value, extra: Option<&Extra>) -> bool {
    extra.is_some_and(|e| e.first_protection_failure.is_some())
        || t["receipt"]["progress"]["prohibitions"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| {
                matches!(
                    p["outcome"].as_str(),
                    Some("created" | "deleted" | "changed")
                )
            })
}

fn rejected(t: &Value, extra: Option<&Extra>) -> bool {
    t["receipt"]["lifecycle"] == "rejected"
        || protection_failure(t, extra)
        || first_failed_check(t).is_some()
        || t["receipt"]["progress"]["checks"] == "failed"
        || requirements(t).iter().any(|row| row.status == "failed")
        || extra
            .and_then(|e| e.terminal.as_ref())
            .is_some_and(|terminal| terminal.acceptance_failed)
}

fn checks_passed(t: &Value, extra: Option<&Extra>) -> bool {
    let checks = check_results(t);
    let p = &t["receipt"]["progress"];
    !checks.is_empty()
        && checks.iter().all(|(_, status)| status == "passed")
        && p["checks"] == "passed"
        && !rejected(t, extra)
        && ticket_ready(t)
        && requirements(t).iter().all(|row| row.status == "verified")
        && p["prohibitions"]
            .as_array()
            .into_iter()
            .flatten()
            .all(|p| p["outcome"] == "unchanged")
        && p["workerStatus"].as_str().is_none_or(|s| s == "success")
        && extra
            .and_then(|e| e.terminal.as_ref())
            .is_none_or(|terminal| terminal.status == "success")
        && stop_reason(t, extra).is_none()
        && blocker(t).is_none()
}

fn unavailable(t: &Value, extra: Option<&Extra>) -> bool {
    t["receipt"]["runId"].is_string()
        && extra.is_some_and(|e| e.files_error && e.terminal.is_none())
}

// Strict execution can finish while the verifier still needs evidence.
// Legacy terminal failures alone do not prove that the worker finished.
pub(super) fn completed_pending(t: &Value, extra: Option<&Extra>) -> bool {
    let p = &t["receipt"]["progress"];
    state(t) == "needs_review"
        && !unavailable(t, extra)
        && t["receipt"]["lifecycle"] == "submitted"
        && p["execution"]["status"] == "completed"
        && p["checks"] == "unverified"
        && p["workerStatus"] == "failed"
        && !rejected(t, extra)
        && stop_reason(t, extra).is_none()
        && ticket_ready(t)
}

// This status only comes from the host's current, correlated receipt.
pub(super) fn manual_pending(t: &Value, extra: Option<&Extra>) -> bool {
    let p = &t["receipt"]["progress"];
    let checks = check_results(t);
    state(t) == "needs_review"
        && ticket_ready(t)
        && !unavailable(t, extra)
        && !rejected(t, extra)
        && t["receipt"]["lifecycle"] == "submitted"
        && t["receipt"]["runId"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
        && t["receipt"]["evidence"]
            .as_u64()
            .is_some_and(|count| count > 0)
        && p["toolCalls"].as_u64().is_some_and(|count| count > 0)
        && p["workspaceRevision"].is_string()
        && p["execution"]["status"] == "completed"
        && p["workerStatus"] == "success"
        && p["checks"] == "passed"
        && !checks.is_empty()
        && checks.iter().all(|(_, status)| status == "passed")
        && requirements(t).iter().any(|row| row.status == "manual")
        && p["prohibitions"].as_array().is_some_and(|rows| {
            rows.iter().any(|row| row["outcome"] == "manual")
                && rows
                    .iter()
                    .all(|row| matches!(row["outcome"].as_str(), Some("manual" | "unchanged")))
        })
        && stop_reason(t, extra).is_none()
        && blocker(t).is_none()
        && extra
            .and_then(|e| e.terminal.as_ref())
            .is_none_or(|terminal| terminal.status == "success")
}

pub(super) fn conclusion(t: &Value, extra: Option<&Extra>) -> String {
    let verdict = verdict(t, extra);
    if let Some(notice) = token_stop_notice(t, extra) {
        return format!("{notice}\n{verdict}");
    }
    verdict
}

fn verdict(t: &Value, extra: Option<&Extra>) -> String {
    if unavailable(t, extra) {
        let prior = match state(t) {
            "accepted_manual" if t["activity"]["deskConfirmation"].is_object() => {
                "由你确认收下，项目尚未验收"
            }
            "accepted_manual" => "已有旧的人工收下记录",
            _ if t["receipt"]["lifecycle"] == "rejected" => "项目已拒绝本次交付",
            "accepted" => "该次交付已通过验收",
            "failed" => "工单失败",
            _ => "仍需核对",
        };
        return format!("工单回执显示{prior}，暂时无法核对原项目的本次执行记录。");
    }
    let reason = human_reason(t, extra);
    match state(t) {
        "accepted" if !rejected(t, extra) => {
            let files = known_files(extra).map_or(0, |files| files.len());
            if !checks_passed(t, extra) {
                "做成了：项目已通过验收。".into()
            } else if files > 0 {
                format!("做成了：改了 {files} 个文件，自动检查通过。")
            } else {
                "做成了：自动检查通过。".into()
            }
        }
        "accepted_manual" if t["activity"]["deskConfirmation"].is_object() => {
            "已人工确认收下。由你确认，项目尚未验收，后续依赖仍需等待。".into()
        }
        "accepted_manual" => "旧记录显示已人工确认收下，无法核对项目验收。".into(),
        "queued" => format!("还没开始：{reason}。"),
        "running" => "还在做：助手正在执行，暂时没有最终结论。".into(),
        "cancelled" => "已取消：这件事没有交付。".into(),
        "needs_review" if manual_pending(t, extra) => t["delivery"]
            .as_str()
            .unwrap_or("已执行完，禁止事项请你核对。")
            .to_owned(),
        "needs_review" if completed_pending(t, extra) => {
            "助手已执行完，自动验收尚无法确认，需要你核对。".into()
        }
        "needs_review" if !no_changes(t, extra) && checks_passed(t, extra) => {
            format!("基本做成，需要你核对：{reason}。")
        }
        "needs_review"
            if known_files(extra).is_some_and(|files| !files.is_empty())
                && !rejected(t, extra)
                && stop_reason(t, extra).is_none()
                && t["receipt"]["progress"]["workerStatus"]
                    .as_str()
                    .is_none_or(|s| s == "success")
                && extra
                    .and_then(|e| e.terminal.as_ref())
                    .is_none_or(|terminal| terminal.status == "success") =>
        {
            format!("待核对：{reason}。")
        }
        _ => format!("没做成：{reason}。"),
    }
}

/// 执行设备或上游给出的失败原因。只用固定中文文案，不显示原始报错或项目内容。
fn reported_reason(t: &Value) -> Option<String> {
    let reason = t["reason"].as_str().or_else(|| {
        [
            &t["reasonCode"],
            &t["receipt"]["reasonCode"],
            &t["receipt"]["progress"]["reasonCode"],
        ]
        .into_iter()
        .filter_map(Value::as_str)
        .find_map(kiana_pm_core::reasons::label)
    })?;
    let reason = reason.trim().trim_end_matches('。');
    (!reason.is_empty()).then(|| reason.to_owned())
}

fn human_reason(t: &Value, extra: Option<&Extra>) -> String {
    let state = state(t);
    if outdated(t) {
        return "先前约定已经失效，这次结果不能直接确认".into();
    }
    if !waiting(t).is_empty() {
        return "还在等前置工单，当前没有可确认的交付".into();
    }
    match state {
        "queued" => {
            return if ticket_ready(t) {
                "工单等待核对后派工".into()
            } else {
                "工单暂时不能派工，需要先处理卡住的原因".into()
            };
        }
        "running" => return "助手还在执行，暂时没有最终结论".into(),
        "cancelled" => return "这件事已经取消，没有交付".into(),
        _ => {}
    }
    if let Some(reason) = extra.and_then(|e| e.first_protection_failure.as_ref()) {
        return reason.trim_end_matches('。').to_owned();
    }
    if protection_failure(t, extra) {
        return "受保护文件发生了不允许的改动".into();
    }
    if t["receipt"]["lifecycle"] == "rejected" && t["receipt"]["progress"]["checks"] == "unverified"
    {
        if let Some(check) = first_failed_check(t) {
            return format!("自动检查没有通过：{check}");
        }
        return "项目验收没有通过".into();
    }
    if let Some(reason) = reported_reason(t) {
        return reason;
    }
    if let Some(blocker) = blocker(t) {
        return blocker_reason(&blocker);
    }
    if let Some(terminal) = extra.and_then(|extra| extra.terminal.as_ref()) {
        match terminal.status.as_str() {
            "timed_out" => return "助手超时了，没能在规定时间内做完".into(),
            "cancelled" => return "执行被取消，没能做完".into(),
            "suspended" => return "执行被暂停，还没做完".into(),
            "skipped" => return "这一步被跳过，没有执行".into(),
            "failed" if terminal.acceptance_failed => {
                return match first_failed_check(t) {
                    Some(check) => format!("自动检查没有通过：{check}"),
                    None => "自动检查没有通过".into(),
                };
            }
            _ => {}
        }
    }
    if let Some(check) = first_failed_check(t) {
        return format!("自动检查没有通过：{check}");
    }
    if let Some(stop) = stop_reason(t, extra) {
        if stop == "token_capped" {
            return "助手提前停止，尚未确认交付".into();
        }
        return stop_reason_reason(&stop);
    }
    if rejected(t, extra) {
        return "项目验收没有通过".into();
    }
    if t["receipt"]["progress"]["workerStatus"] == "failed"
        || extra
            .and_then(|e| e.terminal.as_ref())
            .is_some_and(|terminal| terminal.status == "failed")
    {
        return "助手未正常结束，没能确认结果".into();
    }
    let o = ops(t);
    if no_changes(t, extra) {
        return if o.commands == 0 {
            "没有发现文件改动，也没有记录到命令".into()
        } else {
            format!("助手运行了 {} 条命令，但没有改任何文件", o.commands)
        };
    }
    let files = known_files(extra).map_or(0, |files| files.len());
    if files > 0 {
        let missing = uncovered(t);
        if !missing.is_empty() {
            return format!("改了 {files} 个文件，还有要求尚未确认");
        }
        if state == "needs_review" {
            if checks_passed(t, extra) {
                return format!("改了 {files} 个文件，自动检查也通过了，但项目还没确认验收");
            }
            if check_results(t).is_empty() {
                return format!("改了 {files} 个文件，但没有保存自动检查结果");
            }
            return format!("改了 {files} 个文件，检查结果仍需核对");
        }
    }
    if o.commands > 0 && check_results(t).is_empty() {
        return format!("助手运行了 {} 条命令，但没有保存自动检查结果", o.commands);
    }
    if state == "failed" {
        "助手没有交回可确认的结果".into()
    } else {
        "助手交回了结果，但项目还不能确认验收".into()
    }
}

pub(super) fn changed_text(t: &Value, extra: Option<&Extra>) -> Vec<String> {
    let state = state(t);
    let mut lines = Vec::new();
    match extra {
        Some(extra) if extra.files_known && !extra.files.is_empty() => {
            lines.extend(extra.files.iter().map(file_line));
            if extra.partial_files {
                lines.push("仅列出能核对的工具改动，命令等其他操作可能另有改动。".into());
            }
            if !extra.patches.is_empty() {
                lines.push("增删行按操作累计，按 T 或 L 看已保存的差异。".into());
            } else {
                lines.push("这次没有可核对的文本差异。".into());
            }
        }
        Some(extra) if extra.files_known && no_changes(t, Some(extra)) => {
            lines.push("没有发现文件改动".into());
        }
        _ if state == "running" => lines.push("还在执行，文件清单尚未确认。".into()),
        _ => lines.push("文件改动尚无法确认，请查看记录。".into()),
    }
    if let Some(extra) = extra {
        if !extra.steps.is_empty() {
            let summary = step_summary(&extra.steps);
            let interrupted = extra
                .terminal
                .as_ref()
                .is_some_and(|terminal| terminal.status != "success")
                || matches!(state, "failed" | "needs_review");
            if stop_reason(t, Some(extra)).as_deref() == Some("token_capped") {
                lines.push(format!(
                    "已保存 {} 条工具记录（{summary}）。",
                    extra.steps.len()
                ));
            } else if interrupted {
                lines.push(format!(
                    "做到了哪一步，已保存：共 {} 步（{summary}）。",
                    extra.steps.len()
                ));
            } else {
                lines.push(format!("已保存 {} 步（{summary}）。", extra.steps.len()));
            }
        } else if let Some(terminal) = &extra.terminal {
            if matches!(
                terminal.status.as_str(),
                "timed_out" | "cancelled" | "failed" | "suspended" | "skipped"
            ) {
                lines.push("本次没有已保存的工具步骤。".into());
            }
        } else if state == "failed" {
            lines.push("失败前没有保存到已完成步骤。".into());
        }
    }
    lines
}

fn file_line(file: &ChangedFile) -> String {
    let name = match (&file.old_path, file.kind) {
        (Some(old), FileKind::Renamed) if old != &file.path => format!("{old} → {}", file.path),
        _ => file.path.clone(),
    };
    let suffix = match file.kind {
        FileKind::Added => "（新建）",
        FileKind::Deleted => "（删除）",
        FileKind::Renamed => "（改名）",
        _ => "",
    };
    if file.counted {
        format!("{name}{suffix}  +{} −{}", file.added, file.removed)
    } else {
        format!("{name}{suffix}（增删行数未知）")
    }
}

fn step_summary(steps: &[Step]) -> String {
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    for step in steps {
        if let Some((_, count)) = counts.iter_mut().find(|(label, _)| *label == step.label) {
            *count += 1;
        } else {
            counts.push((step.label, 1));
        }
    }
    counts
        .into_iter()
        .map(|(label, count)| format!("{label} {count} 次"))
        .collect::<Vec<_>>()
        .join("、")
}

pub(super) fn verified_lines(t: &Value) -> Vec<String> {
    let checks = check_results(t);
    let requirements = requirements(t);
    let mut lines = Vec::new();
    if checks.is_empty() {
        match state(t) {
            "queued" => lines.push("还没有开始验证。".into()),
            "running" => lines.push("还在执行，尚未验证。".into()),
            "accepted" => lines.push("项目记录没有列出自动检查结果。".into()),
            _ => lines.push("没有自动检查结果。".into()),
        }
    } else {
        let list = checks
            .iter()
            .map(|(family, status)| {
                format!("{}（{}）", family_label(family), check_status_label(status))
            })
            .collect::<Vec<_>>()
            .join("、");
        lines.push(format!("自动检查：{list}。"));
    }
    let manual = requirements
        .iter()
        .filter(|row| row.status == "manual")
        .map(|row| row.requirement)
        .collect::<Vec<_>>();
    if !manual.is_empty() {
        lines.push(format!("请你核对：{}。", manual.join("、")));
    }
    for row in requirements
        .iter()
        .filter(|row| row.status == "user_confirmed")
    {
        lines.push(format!("由你确认：{}。", row.requirement));
    }
    let missing = requirements
        .iter()
        .filter(|row| matches!(row.status, "uncovered" | "unavailable" | "pending"))
        .map(|row| row.requirement.to_owned())
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        lines.push(format!("尚未确认的要求：{}。", missing.join("、")));
    }
    let failed = requirements
        .iter()
        .filter(|row| row.status == "failed")
        .map(|row| row.requirement.to_owned())
        .collect::<Vec<_>>();
    if !failed.is_empty() {
        lines.push(format!("未通过的要求：{}。", failed.join("、")));
    }
    if !requirements.is_empty()
        && missing.is_empty()
        && failed.is_empty()
        && requirements.iter().all(|row| row.status == "verified")
    {
        lines.push("列出的要求都有自动检查。".into());
    }
    let o = ops(t);
    if o.commands > 0 && checks.is_empty() {
        lines.push(format!(
            "助手运行了 {} 条命令，但没有保存自动检查结果。",
            o.commands
        ));
    }
    lines
}

pub(super) fn risks(t: &Value, extra: Option<&Extra>) -> Vec<String> {
    let mut risks = Vec::new();
    if outdated(t) {
        risks.push("先前约定已经失效，这次交付不能直接确认。".into());
    }
    if let Some(blocker) = blocker(t) {
        risks.push(format!(
            "项目卡在“{}”，需要你处理。",
            blocker_label(&blocker)
        ));
    }
    if requirements(t).iter().any(|row| row.status == "stale") {
        risks.push("验收回执已过期，当前版本需要重新核对。".into());
    }
    let missing = uncovered(t);
    if !missing.is_empty() {
        risks.push("还有要求尚未确认，请对照任务书核对。".into());
    }
    let o = ops(t);
    if o.failed > 0 {
        risks.push(format!("有 {} 次工具调用失败、中断或超时。", o.failed));
    }
    if let Some(terminal) = extra.and_then(|extra| extra.terminal.as_ref()) {
        match terminal.status.as_str() {
            "timed_out" => risks.push("执行超时，已保存的步骤可能不是完整结果。".into()),
            "cancelled" => risks.push("执行被取消，已保存的步骤可能不是完整结果。".into()),
            "suspended" => risks.push("执行被暂停，结果可能不完整。".into()),
            "skipped" => risks.push("执行被跳过，没有产生结果。".into()),
            _ => {}
        }
    }
    if extra.is_some()
        && !no_changes(t, extra)
        && o.writes + o.edits > 0
        && known_files(extra).is_none_or(|files| files.is_empty())
    {
        risks.push("没有保存文件清单，无法确认具体改了哪些文件。".into());
    }
    if matches!(state(t), "needs_review" | "failed")
        && !unavailable(t, extra)
        && extra.is_some_and(|extra| extra.assistant.is_none())
    {
        risks.push("没有保存到助手的原始答复，无法核对助手的说法。".into());
    }
    if !waiting(t).is_empty() {
        risks.push("还在等前置工单，当前结果可能不完整。".into());
    }
    risks.truncate(2);
    risks
}

pub(super) fn next_text(t: &Value, extra: Option<&Extra>, risks: &[String]) -> String {
    let state = state(t);
    let assignment = t["assignment"]["run"].is_string();
    match state {
        "queued" => {
            if ticket_ready(t) {
                "按 Enter 核对派工卡，确认后项目才会开始。\n管家推荐：先核对派工卡。".into()
            } else {
                "先处理上面卡住的原因；准备好后按 Enter 重新核对派工卡。\n管家推荐：先按 L 看记录确认卡在哪里。".into()
            }
        }
        "running" => "现在不用你处理，等助手跑完再看这张交接卡。\n管家推荐：先等它做完。".into(),
        "accepted" if unavailable(t, extra) => "请检查项目登记和执行进程，再重新打开详情。".into(),
        "accepted" => {
            if risks.is_empty() {
                "不用返工。按 A 收下即可；想留档可按 L 看记录。\n管家推荐：按 A 收下。".into()
            } else {
                "先核对上面的风险；没问题按 A 收下，需要返工按 R。\n管家推荐：核对风险后按 A 收下。"
                    .into()
            }
        }
        "cancelled" => "这件事已经取消，不用你处理。".into(),
        "needs_review" | "failed" => {
            if outdated(t) {
                "先前约定已经失效。按 Enter 重新核对派工卡。\n管家推荐：先重新核对派工卡。".into()
            } else if unavailable(t, extra) {
                "请检查项目登记和执行进程，再重新打开详情。".into()
            } else if assignment {
                "这张工单由团队分工执行。按 R 回到原团队分工处理（会重新执行该步骤，不会只补没做的部分），按 S 也可回到原分工换人；按 L 看记录。\n管家推荐：按 R 回到原分工处理。".into()
            } else if manual_pending(t, extra) && super::offers_confirmation(t) {
                "按 L 查看执行记录。按 D 核对并收下，只在个人工作台记为由你确认，项目仍未验收。"
                    .into()
            } else if manual_pending(t, extra) {
                "按 L 查看执行记录，请核对原始要求和执行证据，此单无法在个人工作台确认收下。".into()
            } else if completed_pending(t, extra) {
                "按 L 核对答复、改动和检查结果，再判断是否需要补充验证。".into()
            } else if stop_reason(t, extra).as_deref() == Some("token_capped") {
                "按 L 核对已保存的改动和检查结果。按 R 会从原目标重新派工，已有改动不会自动撤销，请先核对预算和可能重复的操作。".into()
            } else if state == "failed"
                || t["receipt"]["progress"]["workerStatus"] == "failed"
                || extra
                    .and_then(|e| e.terminal.as_ref())
                    .is_some_and(|terminal| terminal.status == "failed")
                || t["receipt"]["progress"]["toolCalls"].as_u64() == Some(0)
            {
                "按 L 看记录，按 R 重试或按 S 换人；如模型不可用，请先换模型。重试会新开派工卡，从原目标重新执行，已经做好的部分也会重做，已有改动不会自动撤销，请先核对可能重复的操作。\n管家推荐：检查原因后按 R 重试。".into()
            } else if no_changes(t, extra) {
                "先按 L 核对记录，确认助手做过什么；需要重做按 R 重试或按 S 换人。重试会从原目标重新执行，已有改动不会自动撤销，请先核对可能重复的操作。\n管家推荐：先按 L 看记录。".into()
            } else if !uncovered(t).is_empty()
                || first_failed_check(t).is_some()
                || !risks.is_empty()
            {
                "按 L 看记录核对改动和检查结果。需要重做按 R 重试或按 S 换人。按 R 重试会新开一张派工卡，从原目标重新执行，已经做好的部分也会重做，工作区里已有的改动不会自动撤销。\n管家推荐：先按 L 看记录。".into()
            } else {
                "按 L 看完整记录后决定。需要重做按 R 重试或按 S 换人。按 R 重试会新开一张派工卡，从原目标重新执行，已经做好的部分也会重做，工作区里已有的改动不会自动撤销。\n管家推荐：先按 L 看记录。".into()
            }
        }
        _ => "按 L 看记录，再按 Esc 返回。".into(),
    }
}
