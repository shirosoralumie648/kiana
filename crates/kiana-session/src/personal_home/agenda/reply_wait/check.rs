use super::display::{format_banner, format_notice, format_report};
use super::source::*;
use super::*;

const RECHECK_SECONDS: i64 = 5 * 60;

fn correct_reminder(wait: &mut ReplyWait, now: i64, reason: &str) {
    let revision = wait.revision;
    if let Some(reminder) = &mut wait.reminder
        && reminder.status == ReplyNoticeStatus::Claimed
        && reminder.revision == revision
    {
        reminder.status = ReplyNoticeStatus::Corrected;
        reminder.corrected_at = Some(now);
        reminder.reason = Some(reason.to_owned());
    }
}

fn make_notice(wait: &ReplyWait, kind: ReplyNoticeKind) -> ReplyWaitNotice {
    ReplyWaitNotice {
        id: wait.id,
        kind,
        account: wait.account.clone(),
        thread_id: wait.thread_id.clone(),
        from: wait.from.clone(),
        subject: wait.subject.clone(),
        thread_last: wait.thread_last.clone(),
        text: wait.text.clone(),
        source: wait.source.clone(),
        deadline_local: wait.deadline_local.clone(),
        timezone: wait.timezone.clone(),
        last_verified_at: last_verified_at(wait),
        reason: wait.last_reason.clone(),
    }
}

fn apply_reply(
    wait: &mut ReplyWait,
    view: &SourceView,
    reply: &ParsedMessage,
    zone: FixedOffset,
    previous: Option<ReplyWaitOutcome>,
    now: i64,
) {
    let late = is_late(&reply.sent_at, wait.deadline_at);
    correct_reminder(
        wait,
        now,
        if late {
            "收到晚于截止时间的回复，原提醒已更正"
        } else {
            "按来源时间确认已回复，原提醒已更正"
        },
    );
    wait.status = ReplyWaitStatus::Answered;
    wait.outcome = Some(ReplyWaitOutcome::Answered);
    wait.evidence = Some(ReplyEvidence {
        message_id: reply.id.clone(),
        from: reply.from.clone(),
        sent_at: reply.sent_at.clone(),
        sent_at_unix: reply.sent_at_unix,
        subject: reply.subject.clone(),
        late,
    });
    wait.last_checked_at = Some(now);
    if view.coverage(wait, zone).is_ok() {
        wait.last_success_at = Some(now);
    }
    wait.last_reason = view.coverage(wait, zone).err();
    wait.next_check_at = None;
    if let Some(prev) = previous
        && prev != ReplyWaitOutcome::Answered
    {
        wait.correction = Some(ReplyCorrection {
            at: now,
            previous: prev,
            current: ReplyWaitOutcome::Answered,
            sent_at: Some(reply.sent_at.clone()),
            note: Some(if late {
                "迟到回复：已更新同一条记录，原提醒已更正".into()
            } else {
                "按来源时间结案，旧提醒已更正或撤销".into()
            }),
        });
    }
}

fn inspect_and_apply(
    wait: &mut ReplyWait,
    notify_inconclusive: bool,
    now: i64,
) -> Option<ReplyWaitNotice> {
    let zone = zone_of(wait);
    let view = read_source(&wait.source);
    let previous = wait.outcome;
    if view.parsed {
        let (subject, last) = view.thread_context(wait, zone);
        if subject.is_some() {
            wait.subject = subject;
        }
        if last.is_some() {
            wait.thread_last = last;
        }
        if view.targets_wait(wait)
            && view.complete
            && view.error.is_none()
            && let Some(synced) = view.synced_until
        {
            wait.source_synced_until = Some(synced);
        }
    }
    if let Some(reply) = view.matching_reply(wait) {
        if let Some(old) = &wait.evidence {
            if precise_time(&reply.sent_at) >= precise_time(&old.sent_at) {
                wait.last_checked_at = Some(now);
                wait.last_reason = view.coverage(wait, zone).err();
                if wait.last_reason.is_none() {
                    wait.last_success_at = Some(now);
                }
                return None;
            }
            if wait.prior_evidence.len() >= 64 {
                wait.last_checked_at = Some(now);
                wait.last_reason = Some("证据记录已满，无法保存更正".into());
                return None;
            }
            wait.prior_evidence.push(old.clone());
            if let Some(correction) = &mut wait.correction {
                correction.at = now;
                correction.sent_at = Some(reply.sent_at.clone());
                correction.note = Some("发现更早的匹配回复，按来源时间更正".into());
            }
        }
        apply_reply(wait, &view, reply, zone, previous, now);
        return None;
    }
    if wait.status == ReplyWaitStatus::Answered {
        wait.last_checked_at = Some(now);
        wait.last_reason = Some(
            view.coverage(wait, zone)
                .err()
                .unwrap_or_else(|| "当前来源未包含已记录的回复".into()),
        );
        return None;
    }
    wait.last_checked_at = Some(now);
    wait.next_check_at = Some(now.saturating_add(RECHECK_SECONDS));
    match view.coverage(wait, zone) {
        Ok(()) => {
            wait.last_success_at = Some(now);
            wait.last_reason = None;
            let was_inconclusive = previous == Some(ReplyWaitOutcome::Inconclusive);
            wait.outcome = Some(ReplyWaitOutcome::NoReply);
            if was_inconclusive && wait.correction.is_none() {
                wait.correction = Some(ReplyCorrection {
                    at: now,
                    previous: ReplyWaitOutcome::Inconclusive,
                    current: ReplyWaitOutcome::NoReply,
                    sent_at: None,
                    note: Some("已从暂时无法确认更正为确认无回复，原提醒已更正".into()),
                });
            }
            let already = wait.reminder.as_ref().is_some_and(|r| {
                r.kind == ReplyNoticeKind::NoReply
                    && r.status == ReplyNoticeStatus::Claimed
                    && r.revision == wait.revision
            });
            if already {
                return None;
            }
            wait.reminder = Some(ReplyReminder {
                revision: wait.revision,
                kind: ReplyNoticeKind::NoReply,
                status: ReplyNoticeStatus::Claimed,
                at: wait.deadline_at,
                claimed_at: now,
                corrected_at: None,
                reason: None,
            });
            Some(make_notice(wait, ReplyNoticeKind::NoReply))
        }
        Err(reason) => {
            wait.outcome = Some(ReplyWaitOutcome::Inconclusive);
            wait.last_reason = Some(reason.clone());
            let has_claimed = wait.reminder.as_ref().is_some_and(|r| {
                r.status == ReplyNoticeStatus::Claimed && r.revision == wait.revision
            });
            if !notify_inconclusive || has_claimed {
                return None;
            }
            wait.reminder = Some(ReplyReminder {
                revision: wait.revision,
                kind: ReplyNoticeKind::Inconclusive,
                status: ReplyNoticeStatus::Claimed,
                at: wait.deadline_at,
                claimed_at: now,
                corrected_at: None,
                reason: Some(reason),
            });
            Some(make_notice(wait, ReplyNoticeKind::Inconclusive))
        }
    }
}

fn due(wait: &ReplyWait, now: i64) -> bool {
    wait.status == ReplyWaitStatus::Waiting
        && now >= wait.deadline_at
        && wait.next_check_at.is_none_or(|next| now >= next)
}

pub(super) fn trigger_candidates(
    root: &Path,
    owner: &str,
    candidates: &[(u32, u32)],
    now: i64,
) -> Result<Vec<ReplyWaitNotice>, String> {
    let _lock = write_lock(root)?;
    let mut data = Waits::read(root)?;
    if data.profile != owner {
        return Err("工作台档案已变更。".into());
    }
    let notify = data.notify_inconclusive;
    let mut notices = Vec::new();
    let mut changed = false;
    for &(id, revision) in candidates {
        let Some(wait) = data.waits.iter_mut().find(|w| w.id == id) else {
            continue;
        };
        if wait.revision != revision || !due(wait, now) {
            continue;
        }
        changed = true;
        if let Some(notice) = inspect_and_apply(wait, notify, now) {
            notices.push(notice);
        }
    }
    if changed {
        if data.waits.iter().any(|w| {
            w.status == ReplyWaitStatus::Answered
                && (w.last_reason.is_some()
                    || w.evidence
                        .as_ref()
                        .is_some_and(|e| e.late != (e.sent_at_unix > w.deadline_at)))
        }) {
            data.schema_version = 2;
        }
        data.version = data.next_version()?;
        save(root, &data)?;
    }
    notices.sort_by_key(|notice| notice.id);
    Ok(notices)
}

/// Check the waits that are due and return one line for each that needs the user. Every wait
/// is reported once. A visible local desk calls this, so nobody has to run `check` by hand.
pub(crate) fn poll_replies(root: &Path, owner: &str) -> Result<Vec<String>, String> {
    let notices = poll_at(root, owner, || Utc::now().timestamp())?;
    Ok(notices.iter().map(format_banner).collect())
}

pub(super) fn poll_at(
    root: &Path,
    owner: &str,
    now: impl FnOnce() -> i64,
) -> Result<Vec<ReplyWaitNotice>, String> {
    let now = now();
    let view = Waits::read(root)?;
    if view.profile != owner {
        return Err("工作台档案已变更。".into());
    }
    let candidates: Vec<(u32, u32)> = view
        .waits
        .iter()
        .filter(|wait| due(wait, now))
        .map(|wait| (wait.id, wait.revision))
        .collect();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    trigger_candidates(root, owner, &candidates, now)
}

pub(super) fn check_at(root: &Path, id: u32, now: i64) -> Result<CheckReport, String> {
    let _lock = write_lock(root)?;
    let mut data = Waits::read(root)?;
    let notify = data.notify_inconclusive;
    if !data.waits.iter().any(|wait| wait.id == id) {
        return Err(format!(
            "未找到这条活动回信等待；归档记录可用 :work agenda wait history {id} 查看，不能重查来源。"
        ));
    }
    super::archive::ensure_no_pending(root, id)?;
    let wait = data.wait_mut(id)?;
    if wait.status == ReplyWaitStatus::Cancelled || now < wait.deadline_at {
        return Ok(CheckReport {
            wait: wait.clone(),
            notice: None,
            checked: false,
            now,
        });
    }
    let notice = inspect_and_apply(wait, notify, now);
    let wait_clone = wait.clone();
    if wait_clone.status == ReplyWaitStatus::Answered
        && (wait_clone.last_reason.is_some()
            || !wait_clone.prior_evidence.is_empty()
            || wait_clone
                .evidence
                .as_ref()
                .is_some_and(|e| e.late != (e.sent_at_unix > wait_clone.deadline_at)))
    {
        data.schema_version = 2;
    }
    data.version = data.next_version()?;
    save(root, &data)?;
    Ok(CheckReport {
        wait: wait_clone,
        notice,
        checked: true,
        now,
    })
}

pub(super) fn add_at(root: &Path, input: NewWait, now: i64) -> Result<ReplyWait, String> {
    let account = input.account.trim().to_owned();
    let thread_id = input.thread_id.trim().to_owned();
    let from = input.from.trim().to_owned();
    let source = resolve_source(&input.source)?;
    let text = input.text.trim().to_owned();
    if !valid_address(&account) || !valid_address(&from) || same_address(&account, &from) {
        return Err("请填写不同的账号和回复人地址。".into());
    }
    if !valid_thread(&thread_id) {
        return Err("线程不能为空，且不超过 256 字节的单行文字。".into());
    }
    if !valid_text(&text) {
        return Err("事项限 1 至 512 字节的单行文字。".into());
    }
    let Some((zone, timezone)) = parse_zone(&input.timezone) else {
        return Err("时区请用 +08:00、-05:00 或 UTC。".into());
    };
    let Some(at) = deadline_at(&input.deadline_local, zone) else {
        return Err("截止时间必须是 YYYY-MM-DD HH:MM。".into());
    };
    if at <= now {
        return Err("请选择之后的截止时间。".into());
    }
    let _lock = write_lock(root)?;
    let mut data = Waits::read(root)?;
    if data.waits.len() >= LIMIT {
        let active = data
            .waits
            .iter()
            .filter(|w| w.status == ReplyWaitStatus::Waiting)
            .count();
        return Err(format!(
            "回信等待已满（{active} 件未结束），用 :work agenda wait archive 预览并归档已结束记录。"
        ));
    }
    let next = data.next_version()?;
    let wait = ReplyWait {
        id: next,
        revision: next,
        account,
        thread_id,
        from,
        subject: None,
        thread_last: None,
        text,
        source,
        deadline_local: input.deadline_local,
        timezone,
        deadline_at: at,
        since: now,
        status: ReplyWaitStatus::Waiting,
        outcome: None,
        evidence: None,
        prior_evidence: Vec::new(),
        reminder: None,
        last_checked_at: None,
        last_success_at: None,
        source_synced_until: None,
        last_reason: None,
        next_check_at: None,
        correction: None,
    };
    data.waits.push(wait.clone());
    data.version = next;
    save(root, &data)?;
    Ok(wait)
}

pub(super) fn reschedule_at(
    root: &Path,
    id: u32,
    deadline_local: &str,
    timezone: &str,
    now: i64,
) -> Result<ReplyWait, String> {
    let Some((zone, timezone)) = parse_zone(timezone) else {
        return Err("时区请用 +08:00、-05:00 或 UTC。".into());
    };
    let Some(at) = deadline_at(deadline_local, zone) else {
        return Err("截止时间必须是 YYYY-MM-DD HH:MM。".into());
    };
    let _lock = write_lock(root)?;
    let mut data = Waits::read(root)?;
    let next = data.next_version()?;
    let wait = data.wait_mut(id)?;
    if wait.status != ReplyWaitStatus::Waiting {
        return Err("这条回信等待已结束，不能改期。".into());
    }
    if at <= now || at <= wait.since {
        return Err("请选择之后的截止时间。".into());
    }
    if let Some(reminder) = &mut wait.reminder
        && reminder.status == ReplyNoticeStatus::Claimed
    {
        reminder.status = ReplyNoticeStatus::Revoked;
        reminder.corrected_at = None;
        reminder.reason = Some("已改期".into());
    }
    wait.revision = next;
    wait.deadline_local = deadline_local.to_owned();
    wait.timezone = timezone;
    wait.deadline_at = at;
    wait.outcome = None;
    wait.evidence = None;
    wait.last_checked_at = None;
    wait.last_success_at = None;
    wait.source_synced_until = None;
    wait.last_reason = None;
    wait.next_check_at = None;
    wait.correction = None;
    let result = wait.clone();
    data.version = next;
    save(root, &data)?;
    Ok(result)
}

pub(super) fn cancel_at(root: &Path, id: u32) -> Result<ReplyWait, String> {
    let _lock = write_lock(root)?;
    let mut data = Waits::read(root)?;
    let next = data.next_version()?;
    let wait = data.wait_mut(id)?;
    if wait.status != ReplyWaitStatus::Waiting {
        return Err("这条回信等待已结束，不能取消。".into());
    }
    if let Some(reminder) = &mut wait.reminder
        && reminder.status == ReplyNoticeStatus::Claimed
    {
        reminder.status = ReplyNoticeStatus::Revoked;
        reminder.corrected_at = None;
        reminder.reason = Some("已取消".into());
    }
    wait.revision = next;
    wait.status = ReplyWaitStatus::Cancelled;
    wait.outcome = None;
    wait.evidence = None;
    wait.last_reason = None;
    wait.next_check_at = None;
    wait.correction = None;
    let result = wait.clone();
    data.version = next;
    save(root, &data)?;
    Ok(result)
}

pub(super) fn set_prefer_at(root: &Path, notify: bool) -> Result<bool, String> {
    let _lock = write_lock(root)?;
    let mut data = Waits::read(root)?;
    if data.notify_inconclusive == notify {
        return Ok(false);
    }
    let next = data.next_version()?;
    data.notify_inconclusive = notify;
    data.version = next;
    save(root, &data)?;
    Ok(true)
}

fn parse_id(raw: &str) -> Result<u32, String> {
    raw.parse::<u32>().map_err(|_| USAGE.to_owned())
}

fn check_due(root: &Path, now: i64) -> Result<String, String> {
    let owner = load(root)
        .map_err(|_| "无法读取个人档案。")?
        .ok_or("请先打开个人工作台。")?
        .profile_id;
    let notices = poll_at(root, &owner, || now)?;
    if notices.is_empty() {
        return Ok(
            "本次没有到期的回信等待需要核查（未到检查时间时不读取来源，也不询问模型）。".into(),
        );
    }
    let mut lines = vec![format!("本次产生 {} 条回信提醒：", notices.len())];
    for notice in &notices {
        lines.push(format_notice(notice));
    }
    Ok(lines.join("\n"))
}

pub(in crate::personal_home::agenda) fn command(
    root: &Path,
    args: &[&str],
) -> Result<String, String> {
    command_at(root, args, Utc::now().timestamp())
}

pub(super) fn command_at(root: &Path, args: &[&str], now: i64) -> Result<String, String> {
    match args {
        [] | ["help"] => Ok(format!(
            "{USAGE}\n来源格式：JSON 快照或 JSONL，只读本地线程样本，不接真实邮箱、不发送邮件。"
        )),
        [
            "add",
            account,
            thread,
            from,
            day,
            time,
            tz,
            source,
            rest @ ..,
        ] => {
            let text = if rest.is_empty() {
                format!("等 {} 的回复", address(from))
            } else {
                rest.join(" ")
            };
            let input = NewWait {
                account: (*account).into(),
                thread_id: (*thread).into(),
                from: (*from).into(),
                deadline_local: format!("{day} {time}"),
                timezone: (*tz).into(),
                source: (*source).into(),
                text,
            };
            let wait = add_at(root, input, now)?;
            Ok(format!(
                "已登记回信等待 #{}：账号 {} · 线程 {} · 等 {} 的回复 · 截止 {}（{}） · 事项：{} · 来源 {}。到期时只读核查原线程，不发送邮件，也不自动催促。用 :work agenda 查看；改期 :work agenda wait change {} <YYYY-MM-DD> <HH:MM> <时区>；取消 :work agenda wait cancel {}。",
                wait.id,
                wait.account,
                wait.thread_id,
                wait.from,
                wait.deadline_local,
                wait.timezone,
                wait.text,
                wait.source,
                wait.id,
                wait.id
            ))
        }
        ["change", id, day, time, tz] => {
            let wait = reschedule_at(root, parse_id(id)?, &format!("{day} {time}"), tz, now)?;
            Ok(format!(
                "已将回信等待 #{} 改期至 {}（{}）。旧提醒已撤销，旧触发不会重新激活。用 :work agenda 查看。",
                wait.id, wait.deadline_local, wait.timezone
            ))
        }
        ["cancel", id] => {
            let wait = cancel_at(root, parse_id(id)?)?;
            Ok(format!(
                "已取消回信等待 #{}。旧提醒已撤销，旧触发不会重新激活。用 :work agenda 查看。",
                wait.id
            ))
        }
        ["archive"] => super::archive::preview(root),
        ["archive", id] => super::archive::archive(root, parse_id(id)?),
        ["history", id] => super::archive::history(root, parse_id(id)?),
        ["check", id] => {
            let report = check_at(root, parse_id(id)?, now)?;
            Ok(format_report(&report))
        }
        ["check"] => check_due(root, now),
        ["prefer", mode] if matches!(*mode, "notify" | "recheck") => {
            let notify = *mode == "notify";
            let changed = set_prefer_at(root, notify)?;
            let action = if notify {
                "无法确认时立即通知"
            } else {
                "无法确认时稍后复查，不立即打扰"
            };
            Ok(if changed {
                format!("已设置为{action}。")
            } else {
                format!("当前已经是{action}。")
            })
        }
        _ => Err(USAGE.into()),
    }
}
