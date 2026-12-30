//! Explicit source classifications never turn missing metadata into a human reply.
use super::check::correct_reminder;
use super::source::{ParsedMessage, ReplyKind, SourceView};
use super::*;

pub(super) fn evidence(wait: &ReplyWait, msg: &ParsedMessage) -> ReplyEvidence {
    ReplyEvidence {
        message_id: msg.id.clone(),
        from: msg.from.clone(),
        sent_at: msg.sent_at.clone(),
        sent_at_unix: msg.sent_at_unix,
        subject: msg.subject.clone(),
        late: is_late(&msg.sent_at, wait.deadline_at),
    }
}

pub(super) fn source_capability(wait: &ReplyWait) -> &'static str {
    let view = super::source::read_source(&wait.source);
    if !view.targets_wait(wait) {
        "当前来源不可读或不匹配，无法判断分类能力"
    } else if view.conflicting_human_id(wait, None).is_some() {
        "当前来源有矛盾分类，不能可靠地区分人工与自动回复"
    } else if view.matching_kind(wait, Some(ReplyKind::Unknown)).is_some() {
        "当前来源有未分类来信，不能可靠地区分人工与自动回复"
    } else if view.matching_kind(wait, Some(ReplyKind::Human)).is_some()
        || view
            .matching_kind(wait, Some(ReplyKind::Automatic))
            .is_some()
    {
        "当前来源有显式分类；未标注的来信仍视为未知"
    } else {
        "当前来源没有分类样本，无法判断分类能力"
    }
}

fn same_evidence(msg: &ParsedMessage, old: &ReplyEvidence) -> bool {
    msg.sent_at == old.sent_at && same_address(&msg.from, &old.from) && msg.subject == old.subject
}

pub(super) fn capture_clues(wait: &mut ReplyWait, view: &SourceView) {
    if let Some(msg) = view.matching_kind(wait, Some(ReplyKind::Automatic)) {
        wait.automatic_reply = Some(evidence(wait, msg));
    }
    if let Some(old) = &wait.uncertain_reply {
        let still_unknown = view
            .matching_kind_id(wait, Some(ReplyKind::Unknown), Some(&old.message_id))
            .is_some_and(|msg| same_evidence(msg, old))
            || view
                .conflicting_human_id(wait, Some(&old.message_id))
                .is_some_and(|msg| same_evidence(msg, old));
        let covered = view.coverage(wait, zone_of(wait)).is_ok()
            && view
                .synced_until
                .is_some_and(|synced| synced >= old.sent_at_unix);
        if !still_unknown && covered && wait.prior_uncertain.len() < 64 {
            wait.prior_uncertain.push(old.clone());
            wait.uncertain_reply = None;
        }
    }
    if wait.uncertain_reply.is_none()
        && let Some(msg) = view
            .matching_kind(wait, Some(ReplyKind::Unknown))
            .or_else(|| view.conflicting_human_id(wait, None))
    {
        wait.uncertain_reply = Some(evidence(wait, msg));
    }
}

pub(super) fn unknown_notice(wait: &mut ReplyWait, now: i64) -> Option<ReplyWaitNotice> {
    let reason = "收到来信，暂不能确认是否为人工答复";
    wait.outcome = Some(ReplyWaitOutcome::Inconclusive);
    wait.last_reason = Some(reason.into());
    let same_unknown = wait.reminder.as_ref().is_some_and(|r| {
        r.kind == ReplyNoticeKind::Inconclusive
            && r.status == ReplyNoticeStatus::Claimed
            && r.revision == wait.revision
            && r.reason.as_deref() == Some(reason)
    });
    if same_unknown {
        return None;
    }
    if wait.reminder.as_ref().is_some_and(|r| {
        r.kind == ReplyNoticeKind::NoReply
            && r.status == ReplyNoticeStatus::Claimed
            && r.revision == wait.revision
    }) {
        correct_reminder(wait, now, "发现类型未知的来信，原无回复提醒已更正");
        wait.correction = Some(ReplyCorrection {
            at: now,
            previous: ReplyWaitOutcome::NoReply,
            current: ReplyWaitOutcome::Inconclusive,
            sent_at: None,
            note: Some("发现类型未知的来信，原无回复提醒已更正".into()),
        });
    }
    correct_reminder(wait, now, "发现类型未知的来信，原提示已更新");
    wait.reminder = Some(ReplyReminder {
        revision: wait.revision,
        kind: ReplyNoticeKind::Inconclusive,
        status: ReplyNoticeStatus::Claimed,
        at: wait.deadline_at,
        claimed_at: now,
        corrected_at: None,
        reason: Some(reason.into()),
    });
    Some(super::check::make_notice(
        wait,
        ReplyNoticeKind::Inconclusive,
    ))
}

pub(super) fn confirm(root: &Path, id: u32, now: i64) -> Result<String, String> {
    let _lock = write_lock(root)?;
    let mut data = Waits::read(root)?;
    super::archive::ensure_live(root, &data, id)?;
    let next = data.next_version()?;
    let wait = data.wait_mut(id)?;
    if wait.status != ReplyWaitStatus::Waiting
        || wait.mode != ReplyMode::Human
        || !wait.goals.is_empty()
    {
        return Err("只有等待人工回复的未结束记录可以手动结案。".into());
    }
    let evidence = wait
        .uncertain_reply
        .clone()
        .ok_or("没有待确认的未知来信。")?;
    let view = super::source::read_source(&wait.source);
    let evidence_id = Some(evidence.message_id.as_str());
    if view.coverage(wait, zone_of(wait)).is_err()
        || view
            .synced_until
            .is_none_or(|synced| synced < evidence.sent_at_unix)
        || view
            .matching_kind_id(wait, Some(ReplyKind::Unknown), evidence_id)
            .is_none_or(|msg| {
                msg.sent_at != evidence.sent_at
                    || !same_address(&msg.from, &evidence.from)
                    || msg.subject != evidence.subject
            })
        || view
            .matching_kind_id(wait, Some(ReplyKind::Automatic), evidence_id)
            .is_some()
        || view
            .matching_kind_id(wait, Some(ReplyKind::Human), evidence_id)
            .is_some()
    {
        return Err("当前来源无法核实这条未知来信，请先检查原线程并重新核查。".into());
    }
    correct_reminder(wait, now, "用户手动确认来信并结案");
    let previous = wait.outcome;
    wait.revision = next;
    wait.status = ReplyWaitStatus::Answered;
    wait.outcome = Some(ReplyWaitOutcome::Answered);
    wait.evidence = Some(evidence);
    wait.manually_confirmed = true;
    wait.next_check_at = None;
    wait.last_reason = None;
    if let Some(previous) = previous {
        wait.correction = Some(ReplyCorrection {
            at: now,
            previous,
            current: ReplyWaitOutcome::Answered,
            sent_at: None,
            note: Some("用户手动确认来信；不代表所等事项已完成".into()),
        });
    }
    data.version = next;
    save(root, &data)?;
    Ok(format!(
        "已手动确认回信等待 #{id} 并结案；这不代表所等事项已完成。"
    ))
}
