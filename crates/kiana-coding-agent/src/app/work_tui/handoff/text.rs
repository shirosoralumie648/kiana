use super::details::*;
use super::{ChangedFile, Extra, FileKind, Step};
use serde_json::Value;

pub(super) fn conclusion(t: &Value, extra: Option<&Extra>) -> String {
    let state = state(t);
    let reason = human_reason(t, extra);
    match state {
        "accepted" => {
            let files = known_files(extra).map_or(0, |files| files.len());
            if files > 0 && !check_results(t).is_empty() {
                format!("做成了：改了 {files} 个文件，自动检查通过。")
            } else if !check_results(t).is_empty() {
                "做成了：自动检查通过。".into()
            } else {
                "做成了：项目已通过验收。".into()
            }
        }
        "queued" => format!("还没开始：{reason}。"),
        "running" => "还在做：助手正在执行，暂时没有最终结论。".into(),
        "cancelled" => "已取消：这件事没有交付。".into(),
        "needs_review"
            if !no_changes(t, extra)
                && first_failed_check(t).is_none()
                && uncovered(t).is_empty() =>
        {
            format!("基本做成，需要你核对：{reason}。")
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
        return stop_reason_reason(&stop);
    }
    let o = ops(t);
    if state == "failed"
        && extra.is_none_or(|extra| extra.steps.is_empty() && extra.files.is_empty())
        && o.writes + o.edits + o.commands == 0
    {
        return "派工失败，助手没有开始执行或没有留下结果".into();
    }
    if no_changes(t, extra) {
        return if o.commands == 0 {
            "助手说改好了，但没有改任何文件，测试也没跑".into()
        } else {
            format!("助手运行了 {} 条命令，但没有改任何文件", o.commands)
        };
    }
    let files = known_files(extra).map_or(0, |files| files.len());
    if files > 0 {
        let missing = uncovered(t);
        if !missing.is_empty() {
            return format!(
                "改了 {files} 个文件，但还有 {} 项要求没有自动检查，需要你确认",
                missing.len()
            );
        }
        if state == "needs_review" {
            return format!("改了 {files} 个文件，自动检查也通过了，但项目还没确认验收");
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
    let o = ops(t);
    let state = state(t);
    let mut lines = Vec::new();
    match extra {
        Some(extra) if extra.files_known => {
            if extra.files.is_empty() {
                if o.writes + o.edits == 0 {
                    lines.push("没有改任何文件".into());
                } else {
                    lines.push(format!(
                        "没有保存文件清单（助手写入 {} 次、编辑 {} 次）。",
                        o.writes, o.edits
                    ));
                }
            } else {
                lines.extend(extra.files.iter().map(file_line));
            }
        }
        Some(extra) => {
            if o.writes + o.edits == 0 {
                lines.push("没有改任何文件".into());
            } else if extra.files_error {
                lines.push(format!(
                    "没有保存文件清单（读取工作区改动失败；助手写入 {} 次、编辑 {} 次）。",
                    o.writes, o.edits
                ));
            } else {
                lines.push(format!(
                    "没有保存文件清单（助手写入 {} 次、编辑 {} 次）。",
                    o.writes, o.edits
                ));
            }
        }
        None => {
            if o.writes + o.edits == 0 {
                lines.push("没有改任何文件".into());
            } else if state == "running" {
                lines.push("还在改，文件清单尚未保存。".into());
            } else {
                lines.push(format!(
                    "还没有读到文件清单（助手写入 {} 次、编辑 {} 次）。",
                    o.writes, o.edits
                ));
            }
        }
    }
    if let Some(extra) = extra {
        if !extra.steps.is_empty() {
            let summary = step_summary(&extra.steps);
            let interrupted = extra
                .terminal
                .as_ref()
                .is_some_and(|terminal| terminal.status != "success")
                || matches!(state, "failed" | "needs_review");
            if interrupted {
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
                lines.push("做到了哪一步：中断前没有保存到已完成步骤。".into());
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
    format!("{name}{suffix}  +{} −{}", file.added, file.removed)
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
    let missing = requirements
        .iter()
        .filter(|row| matches!(row.status, "uncovered" | "unavailable" | "pending"))
        .map(|row| row.requirement.to_owned())
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        lines.push(format!("没有自动检查：{}。", missing.join("、")));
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
        risks.push(format!(
            "有 {} 项要求没有自动检查，需要你确认。",
            missing.len()
        ));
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
    let o = ops(t);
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
                "先前约定已经失效。按 Enter 重新核对派工卡；不需要继续可按 D 标成完成。\n管家推荐：先重新核对派工卡。".into()
            } else if assignment {
                "这张工单由团队分工执行。按 R 回到原团队分工处理（会重新执行该步骤，不会只补没做的部分），按 S 也可回到原分工换人；按 L 看记录，按 D 标成完成。\n管家推荐：按 R 回到原分工处理。".into()
            } else if no_changes(t, extra) {
                let lead = if o.commands == 0 {
                    "助手没有改文件也没有跑测试。".to_owned()
                } else {
                    format!("助手没有改任何文件，只运行了 {} 条命令。", o.commands)
                };
                format!(
                    "{lead}按 D 标成完成并收起；要让它重做，按 R 重试或按 S 换人。按 R 重试会新开一张派工卡，从原目标重新执行，已经做好的部分也会重做，工作区里已有的改动不会自动撤销。\n管家推荐：按 D 标成完成。"
                )
            } else if !uncovered(t).is_empty()
                || first_failed_check(t).is_some()
                || !risks.is_empty()
            {
                "按 L 看记录核对改动和检查结果：没问题按 D 标成完成；需要重做按 R 重试或按 S 换人。按 R 重试会新开一张派工卡，从原目标重新执行，已经做好的部分也会重做，工作区里已有的改动不会自动撤销。\n管家推荐：先按 L 看记录。".into()
            } else {
                "按 L 看完整记录后决定：没问题按 D 标成完成；需要重做按 R 重试或按 S 换人。按 R 重试会新开一张派工卡，从原目标重新执行，已经做好的部分也会重做，工作区里已有的改动不会自动撤销。\n管家推荐：先按 L 看记录。".into()
            }
        }
        _ => "按 L 看记录，再按 Esc 返回。".into(),
    }
}
