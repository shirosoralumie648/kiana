use super::*;

fn wait_status_label(wait: &ReplyWait) -> &'static str {
    match wait.status {
        ReplyWaitStatus::Waiting => match wait.outcome {
            Some(ReplyWaitOutcome::Inconclusive) => "暂时无法确认",
            Some(ReplyWaitOutcome::NoReply) if wait.mode == ReplyMode::Human => "已提醒无人工回复",
            Some(ReplyWaitOutcome::NoReply) => "已提醒无回复",
            _ => "等待中",
        },
        ReplyWaitStatus::Answered => "已回复",
        ReplyWaitStatus::Completed => "事项已确认",
        ReplyWaitStatus::Cancelled => "已取消",
    }
}

pub(super) fn wait_line(wait: &ReplyWait) -> String {
    format!(
        "#{}  [{}]  账号 {} · 线程 {} · 等 {} 的回复 · 截止 {}（{}） · {}",
        wait.id,
        wait_status_label(wait),
        wait.account,
        wait.thread_id,
        wait.from,
        wait.deadline_local,
        wait.timezone,
        wait.text
    )
}

fn add_goal_details(parts: &mut Vec<String>, wait: &ReplyWait, zone: FixedOffset) {
    if !wait.goals.is_empty() {
        for goal in &wait.goals {
            parts.push(format!(
                "事项 #{} {}：{}",
                goal.id,
                if goal.confirmed() {
                    "用户已确认"
                } else {
                    "待确认"
                },
                goal.text
            ));
            for event in &goal.events {
                parts.push(format!(
                    "事项 #{}：用户{}（版本 {}，时间 {}）",
                    goal.id,
                    if event.confirmed {
                        "确认"
                    } else {
                        "恢复待确认"
                    },
                    event.revision,
                    format_at(event.at, zone)
                ));
            }
        }
        if let Some(evidence) = &wait.goal_reply {
            parts.push(format!(
                "收到回复线索：消息 {}，来源时间 {}；不自动确认事项",
                evidence.message_id, evidence.sent_at
            ));
        }
        for evidence in &wait.prior_evidence {
            parts.push(format!(
                "此前回复依据：消息 {}，来源时间 {}",
                evidence.message_id, evidence.sent_at
            ));
        }
    }
}

pub(super) fn wait_detail(wait: &ReplyWait) -> String {
    let zone = zone_of(wait);
    let mut parts = vec![format!("来源 {}", wait.source)];
    if wait.mode == ReplyMode::Human {
        parts.push("等待人工回复".into());
        if let Some(evidence) = &wait.automatic_reply {
            parts.push(format!(
                "自动回复线索：消息 {}，来源时间 {}",
                evidence.message_id, evidence.sent_at
            ));
        }
        if let Some(evidence) = &wait.uncertain_reply {
            let action = if wait.status == ReplyWaitStatus::Waiting {
                format!("；可用 :work agenda wait confirm {} 手动结案", wait.id)
            } else {
                String::new()
            };
            parts.push(format!(
                "来信类型未知：消息 {}{}",
                evidence.message_id, action
            ));
        }
        for evidence in &wait.prior_uncertain {
            parts.push(format!(
                "此前待分类来信：消息 {}，来源时间 {}",
                evidence.message_id, evidence.sent_at
            ));
        }
        if wait.manually_confirmed {
            parts.push("由用户手动确认结案，不代表事项已完成".into());
        }
    }
    add_goal_details(&mut parts, wait, zone);
    if let Some(subject) = &wait.subject {
        parts.push(format!("主题 {subject}"));
    }
    match wait.status {
        ReplyWaitStatus::Waiting => match wait.outcome {
            Some(ReplyWaitOutcome::Inconclusive) => {
                parts.push(inconclusive_text(wait, zone));
                if wait.reminder.as_ref().is_some_and(|r| {
                    r.kind == ReplyNoticeKind::Inconclusive
                        && r.status == ReplyNoticeStatus::Claimed
                }) {
                    parts.push("已按打扰偏好通知".into());
                }
            }
            Some(ReplyWaitOutcome::NoReply) => {
                if wait.reminder.as_ref().is_some_and(|r| {
                    r.kind == ReplyNoticeKind::NoReply && r.status == ReplyNoticeStatus::Claimed
                }) {
                    parts.push(format!(
                        "已提醒一次，原线程 {}（主题 {}，最后消息 {}）",
                        wait.thread_id,
                        wait.subject.as_deref().unwrap_or("未知"),
                        wait.thread_last.as_deref().unwrap_or("无")
                    ));
                }
            }
            _ => {
                if let Some(next) = wait.next_check_at {
                    parts.push(format!("下次核查 {}", format_at(next, zone)));
                }
            }
        },
        ReplyWaitStatus::Answered => {
            if let Some(evidence) = &wait.evidence {
                let late =
                    if is_late(&evidence.sent_at, wait.deadline_at) && wait.last_reason.is_some() {
                        "，截止前是否回复待核"
                    } else if is_late(&evidence.sent_at, wait.deadline_at) {
                        "，晚于截止时间"
                    } else {
                        ""
                    };
                parts.push(format!(
                    "来源时间 {}{}，消息 {}；安静结束，回查 :work agenda wait check {}",
                    evidence.sent_at, late, evidence.message_id, wait.id
                ));
            }
            if let Some(reason) = &wait.last_reason {
                parts.push(format!("截止判断待核：{reason}"));
            }
            for evidence in &wait.prior_evidence {
                parts.push(format!(
                    "更正：此前依据消息 {}，来源时间 {}；采用更早的匹配回复",
                    evidence.message_id, evidence.sent_at
                ));
            }
        }
        ReplyWaitStatus::Completed => parts.push("全部事项由用户确认；不代表已授权后续操作".into()),
        ReplyWaitStatus::Cancelled => parts.push("旧触发不会重新激活".into()),
    }
    if let Some(reminder) = &wait.reminder {
        match reminder.status {
            ReplyNoticeStatus::Claimed => {}
            ReplyNoticeStatus::Corrected => parts.push("旧提醒已标明已更正".into()),
            ReplyNoticeStatus::Revoked => parts.push("旧提醒已撤销".into()),
        }
    }
    if let Some(correction) = &wait.correction {
        parts.push(format!(
            "更正：{}",
            correction.note.as_deref().unwrap_or("已按来源时间更新")
        ));
    }
    parts.join(" · ")
}

pub(in crate::personal_home::agenda) fn list(root: &Path) -> Result<String, String> {
    let data = Waits::read(root)?;
    let mut lines = vec![format!(
        "回信等待 · {} 项（:work agenda wait help 查看用法）",
        data.waits.len()
    )];
    for wait in &data.waits {
        lines.push(wait_line(wait));
        lines.push(format!("    {}", wait_detail(wait)));
    }
    Ok(lines.join("\n"))
}

pub(super) fn inconclusive_text(wait: &ReplyWait, zone: FixedOffset) -> String {
    let checked = match last_verified_at(wait) {
        Some(at) => format!("最后成功检查于 {}", format_at(at, zone)),
        None => "最后成功检查于：尚无成功检查记录".into(),
    };
    format!(
        "暂时无法确认，{checked}；{}",
        wait.last_reason.as_deref().unwrap_or("来源无法确认")
    )
}

fn correction_note(wait: &ReplyWait) -> String {
    wait.correction
        .as_ref()
        .map(|correction| {
            let sent = correction
                .sent_at
                .as_deref()
                .map(|value| format!("（来源时间 {value}）"))
                .unwrap_or_default();
            format!(
                "更正：{}{}。",
                correction.note.as_deref().unwrap_or("此前状态已更正"),
                sent
            )
        })
        .unwrap_or_default()
}

fn format_answered(wait: &ReplyWait) -> String {
    let evidence = wait.evidence.as_ref();
    let message_id = evidence.map(|e| e.message_id.as_str()).unwrap_or("未知");
    let sent_at = evidence.map(|e| e.sent_at.as_str()).unwrap_or("未知");
    let late_text = if evidence.is_some_and(|e| is_late(&e.sent_at, wait.deadline_at))
        && wait.last_reason.is_some()
    {
        "，截止前是否回复待核"
    } else if evidence.is_some_and(|e| is_late(&e.sent_at, wait.deadline_at)) {
        "，晚于截止时间"
    } else {
        ""
    };
    let corrected = wait
        .correction
        .as_ref()
        .and_then(|c| c.note.as_deref())
        .map(|note| format!("已更正：{note}。"))
        .unwrap_or_default();
    let review = wait
        .last_reason
        .as_ref()
        .map(|reason| format!("截止判断待核：{reason}。"))
        .unwrap_or_default();
    let history = wait
        .prior_evidence
        .iter()
        .map(|e| {
            format!(
                "更正：此前依据消息 {}，来源时间 {}；采用更早的匹配回复。",
                e.message_id, e.sent_at
            )
        })
        .collect::<String>();
    format!(
        "回信等待 #{} 已结案：收到 {} 的回复（来源时间 {}{}，消息 {}）。安静结束，不产生新提醒。{}{}{}回查：:work agenda wait check {}。",
        wait.id, wait.from, sent_at, late_text, message_id, corrected, review, history, wait.id
    )
}

pub(super) fn format_report(report: &CheckReport) -> String {
    let wait = &report.wait;
    let zone = zone_of(wait);
    if !report.checked {
        return match wait.status {
            ReplyWaitStatus::Answered => {
                format!("回信等待 #{} 已回复，无需再核查。", wait.id)
            }
            ReplyWaitStatus::Cancelled => {
                format!("回信等待 #{} 已取消，旧触发不会重新激活。", wait.id)
            }
            ReplyWaitStatus::Completed => format!("回信等待 #{} 的事项均由用户确认。", wait.id),
            ReplyWaitStatus::Waiting => {
                if let Some(next) = wait.next_check_at.filter(|next| report.now < *next) {
                    format!(
                        "回信等待 #{} 下次核查时间为 {}，本次未读取来源。",
                        wait.id,
                        format_at(next, zone)
                    )
                } else {
                    format!(
                        "回信等待 #{} 未到截止时间 {}（{}），本次未读取来源，也不询问模型。",
                        wait.id, wait.deadline_local, wait.timezone
                    )
                }
            }
        };
    }
    if !wait.goals.is_empty() {
        return format!(
            "回信等待 #{}：待用户确认 {}。来源：{}。",
            wait.id,
            goals::pending(wait).join("、"),
            wait.last_reason.as_deref().unwrap_or("已核查")
        );
    }
    match wait.outcome {
        Some(ReplyWaitOutcome::Answered) => format_answered(wait),
        Some(ReplyWaitOutcome::NoReply) => {
            let claimed = wait.reminder.as_ref().is_some_and(|r| {
                r.kind == ReplyNoticeKind::NoReply && r.status == ReplyNoticeStatus::Claimed
            });
            let reminder = if claimed && report.notice.is_some() {
                format!(
                    "已提醒一次并附原线程：{}（主题 {}，最后消息 {}）。",
                    wait.thread_id,
                    wait.subject.as_deref().unwrap_or("未知"),
                    wait.thread_last.as_deref().unwrap_or("无")
                )
            } else if claimed {
                "此前已提醒过一次，本次复查仍无回复，不重复提醒。".into()
            } else {
                "确认无回复。".into()
            };
            let text = format!(
                "回信等待 #{} 已确认无回复（来源完整覆盖截止时间 {}）。{}{}",
                wait.id,
                wait.deadline_local,
                reminder,
                correction_note(wait)
            );
            if wait.mode == ReplyMode::Human {
                text.replace("无回复", "无人工回复")
            } else {
                text
            }
        }
        Some(ReplyWaitOutcome::Inconclusive) => {
            let notified = if report.notice.is_some() {
                if wait.mode == ReplyMode::Human && wait.uncertain_reply.is_some() {
                    "已提示未知类型来信。"
                } else {
                    "已按打扰偏好通知。"
                }
            } else if wait
                .reminder
                .as_ref()
                .is_some_and(|r| r.status == ReplyNoticeStatus::Claimed)
            {
                "已保留此前的提醒，本次不重复打扰。"
            } else {
                "按打扰偏好稍后复查。"
            };
            let synced = wait
                .source_synced_until
                .map(|at| format!("来源最后同步于 {}。", format_at(at, zone)))
                .unwrap_or_default();
            format!(
                "回信等待 #{}：{}。{}{}{}",
                wait.id,
                inconclusive_text(wait, zone),
                notified,
                synced,
                correction_note(wait)
            )
        }
        None => format!("回信等待 #{} 已核查。", wait.id),
    }
}

/// One line for the desk banner. The list from `:work agenda` has the thread and the source.
pub(super) fn format_banner(notice: &ReplyWaitNotice) -> String {
    let what = notice.subject.as_deref().unwrap_or(&notice.text);
    match notice.kind {
        ReplyNoticeKind::GoalsDue => format!(
            "事项到期待确认：{} · :work agenda 查看 #{}",
            notice.pending_goals.join("、"),
            notice.id
        ),
        ReplyNoticeKind::NoReply if notice.mode == ReplyMode::Human => format!(
            "{} 到截止时间还没人工回信 · {what} · 截止 {} · :work agenda 查看 #{}",
            notice.from, notice.deadline_local, notice.id
        ),
        ReplyNoticeKind::NoReply => format!(
            "{} 到截止时间还没回信 · {what} · 截止 {} · :work agenda 查看 #{}",
            notice.from, notice.deadline_local, notice.id
        ),
        ReplyNoticeKind::Inconclusive => format!(
            "暂时无法确认 {} 有没有回信 · {} · :work agenda 查看 #{}",
            notice.from,
            notice.reason.as_deref().unwrap_or("来源无法确认"),
            notice.id
        ),
    }
}

pub(super) fn format_notice(notice: &ReplyWaitNotice) -> String {
    let zone = parse_zone(&notice.timezone)
        .map(|(zone, _)| zone)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC offset"));
    match notice.kind {
        ReplyNoticeKind::GoalsDue => format!(
            "回信等待 #{} 事项到期待用户确认：{} · 账号 {} · 原线程 {} · 来源 {} · {}",
            notice.id,
            notice.pending_goals.join("、"),
            notice.account,
            notice.thread_id,
            notice.source,
            notice
                .reason
                .as_deref()
                .unwrap_or("已核查来源；来信不会自动确认事项")
        ),
        ReplyNoticeKind::NoReply => format!(
            "回信提醒 #{}（{}，附原线程）：账号 {} · 线程 {} · 主题 {} · 最后消息 {} · 等 {} 的回复 · 截止 {}（{}） · 事项 {} · 来源 {}",
            notice.id,
            if notice.mode == ReplyMode::Human {
                "已确认无人工回复"
            } else {
                "已确认无回复"
            },
            notice.account,
            notice.thread_id,
            notice.subject.as_deref().unwrap_or("未知"),
            notice.thread_last.as_deref().unwrap_or("无"),
            notice.from,
            notice.deadline_local,
            notice.timezone,
            notice.text,
            notice.source
        ),
        ReplyNoticeKind::Inconclusive => {
            let checked = notice
                .last_verified_at
                .map(|at| format_at(at, zone))
                .unwrap_or_else(|| "尚无成功检查记录".into());
            format!(
                "回信提醒 #{}（暂时无法确认）：账号 {} · 线程 {} · 截止 {}（{}） · 暂时无法确认，最后成功检查于 {}；{} · 来源 {}",
                notice.id,
                notice.account,
                notice.thread_id,
                notice.deadline_local,
                notice.timezone,
                checked,
                notice.reason.as_deref().unwrap_or("来源无法确认"),
                notice.source
            )
        }
    }
}
