//! User-confirmed results are separate from the fact that a reply arrived.
use super::check::{correct_reminder, make_notice};
use super::source::SourceView;
use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplyGoal {
    pub(super) id: u32,
    pub(super) text: String,
    pub(super) events: Vec<GoalEvent>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GoalEvent {
    pub(super) revision: u32,
    pub(super) at: i64,
    pub(super) confirmed: bool,
}

const GOAL_LIMIT: usize = 16;
const EVENT_LIMIT: usize = 64;
const RECHECK_SECONDS: i64 = 5 * 60;

impl ReplyGoal {
    pub(super) fn confirmed(&self) -> bool {
        self.events.last().is_some_and(|event| event.confirmed)
    }
}

pub(super) fn valid(wait: &ReplyWait) -> bool {
    if wait.goals.len() > GOAL_LIMIT || (wait.goals.is_empty() && wait.goal_reply.is_some()) {
        return false;
    }
    if !wait.goals.is_empty() {
        if wait.status == ReplyWaitStatus::Answered || wait.manually_confirmed {
            return false;
        }
        if wait.status == ReplyWaitStatus::Waiting && wait.goals.iter().all(ReplyGoal::confirmed) {
            return false;
        }
    }
    wait.goals.iter().enumerate().all(|(index, goal)| {
        goal.id as usize == index + 1
            && valid_text(&goal.text)
            && goal.events.len() <= EVENT_LIMIT
            && goal.events.iter().enumerate().all(|(n, event)| {
                event.at > 0
                    && event.revision >= wait.id
                    && event.revision <= wait.revision
                    && event.confirmed == (n % 2 == 0)
                    && (n == 0 || goal.events[n - 1].revision < event.revision)
            })
    })
}

pub(super) fn pending(wait: &ReplyWait) -> Vec<String> {
    wait.goals
        .iter()
        .filter(|goal| !goal.confirmed())
        .map(|goal| format!("#{} {}", goal.id, goal.text))
        .collect()
}

fn revoke_for_change(wait: &mut ReplyWait) {
    if let Some(reminder) = &mut wait.reminder
        && reminder.status == ReplyNoticeStatus::Claimed
    {
        reminder.status = ReplyNoticeStatus::Revoked;
        reminder.reason = Some("用户变更了待确认事项".into());
    }
    wait.next_check_at = None;
}

pub(super) fn add(root: &Path, id: u32, text: &str) -> Result<String, String> {
    if !valid_text(text) {
        return Err("事项限 1 至 512 字节的单行文字。".into());
    }
    let _lock = write_lock(root)?;
    let mut data = Waits::read(root)?;
    super::archive::ensure_live(root, &data, id)?;
    let next = data.next_version()?;
    let wait = data.wait_mut(id)?;
    if wait.status != ReplyWaitStatus::Waiting {
        return Err("只能给等待中的记录添加事项。".into());
    }
    if wait.goals.len() >= GOAL_LIMIT {
        return Err("每条等待最多 16 项。".into());
    }
    revoke_for_change(wait);
    wait.revision = next;
    wait.outcome = None;
    let goal_id = wait.goals.len() as u32 + 1;
    wait.goals.push(ReplyGoal {
        id: goal_id,
        text: text.into(),
        events: Vec::new(),
    });
    data.version = next;
    data.schema_version = 4;
    save(root, &data)?;
    Ok(format!(
        "已为回信等待 #{id} 登记事项 #{goal_id}：{text}。需要用户逐项确认，不会自动发送或启动任务。"
    ))
}

pub(super) fn set(
    root: &Path,
    id: u32,
    goal_id: u32,
    confirmed: bool,
    now: i64,
) -> Result<String, String> {
    let _lock = write_lock(root)?;
    let mut data = Waits::read(root)?;
    super::archive::ensure_live(root, &data, id)?;
    let next = data.next_version()?;
    let wait = data.wait_mut(id)?;
    if wait.status != ReplyWaitStatus::Waiting
        && !(wait.status == ReplyWaitStatus::Completed && !confirmed)
    {
        return Err("这条等待不能修改事项确认。".into());
    }
    let goal = wait
        .goals
        .iter_mut()
        .find(|goal| goal.id == goal_id)
        .ok_or("未找到这项事项。")?;
    if goal.confirmed() == confirmed {
        return Err("这项事项已经是所选状态。".into());
    }
    if goal.events.len() >= EVENT_LIMIT {
        return Err("这项事项的确认历史已满，原记录保留。".into());
    }
    goal.events.push(GoalEvent {
        revision: next,
        at: now,
        confirmed,
    });
    let all_confirmed = wait.goals.iter().all(ReplyGoal::confirmed);
    if all_confirmed {
        correct_reminder(wait, now, "用户已确认全部事项");
        wait.status = ReplyWaitStatus::Completed;
        wait.next_check_at = None;
    } else if !confirmed {
        revoke_for_change(wait);
        wait.status = ReplyWaitStatus::Waiting;
    } else if let Some(reminder) = &mut wait.reminder
        && reminder.kind == ReplyNoticeKind::GoalsDue
        && reminder.status == ReplyNoticeStatus::Claimed
    {
        reminder.revision = next;
    }
    wait.revision = next;
    data.version = next;
    data.schema_version = 4;
    save(root, &data)?;
    let action = if confirmed {
        "确认"
    } else {
        "恢复待确认"
    };
    Ok(format!(
        "已由用户{action}回信等待 #{id} 的事项 #{goal_id}。"
    ))
}

pub(super) fn inspect(
    wait: &mut ReplyWait,
    view: &SourceView,
    now: i64,
) -> Option<ReplyWaitNotice> {
    let zone = zone_of(wait);
    wait.last_checked_at = Some(now);
    wait.next_check_at = Some(now.saturating_add(RECHECK_SECONDS));
    wait.last_reason = view.coverage(wait, zone).err();
    if wait.last_reason.is_none() {
        wait.last_success_at = Some(now);
    }
    if let Some(reply) = view.matching_reply(wait) {
        let new = super::human::evidence(wait, reply);
        match &wait.goal_reply {
            None => wait.goal_reply = Some(new),
            Some(old) if precise_time(&new.sent_at) < precise_time(&old.sent_at) => {
                if wait.prior_evidence.len() < 64 {
                    wait.prior_evidence.push(old.clone());
                    wait.goal_reply = Some(new);
                } else {
                    wait.last_reason = Some("答复依据历史已满，未替换原依据".into());
                }
            }
            _ => {}
        }
    }
    let already = wait.reminder.as_ref().is_some_and(|r| {
        r.kind == ReplyNoticeKind::GoalsDue
            && r.status == ReplyNoticeStatus::Claimed
            && r.revision == wait.revision
    });
    if already {
        return None;
    }
    correct_reminder(wait, now, "改为提醒待确认事项");
    wait.reminder = Some(ReplyReminder {
        revision: wait.revision,
        kind: ReplyNoticeKind::GoalsDue,
        status: ReplyNoticeStatus::Claimed,
        at: wait.deadline_at,
        claimed_at: now,
        corrected_at: None,
        reason: None,
    });
    Some(make_notice(wait, ReplyNoticeKind::GoalsDue))
}
