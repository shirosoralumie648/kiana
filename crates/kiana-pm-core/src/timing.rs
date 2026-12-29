//! Explicit one-off constraints and conservative manual dispatch.
use super::*;
use kiana_protocol::mesh_sync::relay::{
    MeshCapability, MeshOperation, MeshTaskDispatch, work::WorkDispatch,
};

pub(super) fn has_time_words(text: &str) -> bool {
    [
        "明天",
        "明早",
        "今晚",
        "明晚",
        "后天",
        "日期",
        "截止",
        "之前",
        "以后",
        "之后",
        "点钟",
        "小时",
        "分钟",
        "明晨",
        "凌晨",
        "上午",
        "下午",
        "下周",
        "下星期",
        "下月",
        "下个月",
        "明年",
        "稍后",
        "过一会",
        "tomorrow",
        "tonight",
        "today",
        "deadline",
        "until",
        "before",
        "after",
        "next ",
        "later",
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ]
    .iter()
    .any(|word| text.to_lowercase().contains(word))
        || text.as_bytes().windows(3).any(|w| {
            w[0].is_ascii_digit()
                && (w[1] == b':' || w[1] == b'-' || w[1] == b'/')
                && w[2].is_ascii_digit()
        })
        || ((text.contains('点') || text.contains('月') || text.contains('日'))
            && text
                .chars()
                .any(|c| c.is_ascii_digit() || "一二三四五六七八九十".contains(c)))
}

/// Only narrowly recognised ordinary checks bypass the time clarification.
/// Other free-form instructions may contain a constraint we cannot parse.
pub(super) fn plain_untimed(text: &str) -> bool {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .all(|line| {
            let mut text = line.trim().trim_end_matches(['。', '.', '！', '!']);
            if has_time_words(text) {
                return false;
            }
            if text.starts_with('@') {
                let Some((_, rest)) = text.split_once(char::is_whitespace) else {
                    return false;
                };
                text = rest.trim();
            }
            if matches!(
                text,
                "检查说明" | "核对交付" | "检查项目说明" | "查一下项目说明" | "看看发票服务"
            ) {
                return true;
            }
            let path = ["请检查 ", "检查 ", "测试 ", "看看 ", "再看看 ", "check "]
                .iter()
                .find_map(|prefix| text.strip_prefix(prefix));
            let Some(path) = path else {
                return false;
            };
            let path = path
                .strip_suffix(" 是否存在")
                .or_else(|| path.strip_suffix(" 写了什么"))
                .or_else(|| path.strip_suffix(" exists"))
                .unwrap_or(path)
                .trim();
            !path.is_empty()
                && path.len() <= 256
                && path
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
        })
        && !text.trim().is_empty()
}

pub(super) fn valid_time(time: &TicketTime, now: u64) -> bool {
    const MAX_SAFE: u64 = 9_007_199_254_740_991;
    valid_timezone(&time.timezone)
        && (time.earliest_start.is_some() || time.deadline.is_some())
        && time.earliest_start.is_none_or(|t| t <= MAX_SAFE)
        && time.deadline.is_none_or(|t| t <= MAX_SAFE && t > now)
        && !matches!((time.earliest_start, time.deadline), (Some(a), Some(b)) if a >= b)
}

fn valid_timezone(zone: &str) -> bool {
    if zone.parse::<chrono_tz::Tz>().is_ok() {
        return true;
    }
    let bytes = zone.as_bytes();
    if bytes.len() != 6
        || !matches!(bytes[0], b'+' | b'-')
        || bytes[3] != b':'
        || ![bytes[1], bytes[2], bytes[4], bytes[5]]
            .iter()
            .all(u8::is_ascii_digit)
    {
        return false;
    }
    let hour = u32::from(bytes[1] - b'0') * 10 + u32::from(bytes[2] - b'0');
    let minute = u32::from(bytes[4] - b'0') * 10 + u32::from(bytes[5] - b'0');
    hour < 14 && minute < 60 || hour == 14 && minute == 0
}

pub(super) fn time_expiry(time: Option<&TicketTime>, now: u64, timeout: Option<u32>) -> u64 {
    let start = time.and_then(|t| t.earliest_start).unwrap_or(now).max(now);
    let expiry = start.saturating_add(u64::from(timeout.unwrap_or(3600)) * 1000);
    match (time.and_then(|t| t.deadline), timeout) {
        (Some(deadline), Some(_)) => deadline.min(expiry),
        (Some(deadline), None) => deadline,
        (None, _) => expiry,
    }
}

impl Desk {
    pub(super) fn set_time(
        &mut self,
        task_id: &str,
        time: Option<TicketTime>,
        confirmed: bool,
        now: u64,
    ) -> Result<(), Error> {
        if !confirmed || time.as_ref().is_some_and(|t| !valid_time(t, now)) {
            return Err(Error::Invalid);
        }
        let ticket = self.active(task_id, now)?;
        if ticket.state != State::Queued || ticket.device.is_some() {
            return Err(Error::Conflict);
        }
        ticket.time = time;
        ticket.time_unresolved = false;
        ticket.expires_at = time_expiry(ticket.time.as_ref(), now, ticket.timeout_seconds);
        ticket.attention = Some(
            if ticket.acceptance_criteria.is_empty() {
                "needs_criteria"
            } else {
                "confirm_dispatch"
            }
            .into(),
        );
        ticket.updated_at = now;
        let notice = if ticket.time.is_some() {
            "时间已更新；预算尚未核实，定点自动派发尚不可用，请到时间后确认设备并手动派工。"
        } else {
            "已确认没有时间要求，请核对设备和权限后手动派工。"
        };
        self.record(now, "pm", notice.into(), Some(task_id));
        Ok(())
    }

    pub(super) fn defer_for_time(
        &mut self,
        ticket: &mut Ticket,
        selected: &Result<Choice, &'static str>,
        now: u64,
        id: &str,
    ) -> bool {
        if !ticket.time_unresolved && ticket.time.is_none() {
            return false;
        }
        if let Ok(choice) = selected {
            ticket.project = Some(choice.project.clone());
        }
        ticket.attention = Some(
            if ticket.time_unresolved {
                "choose_time"
            } else if ticket.acceptance_criteria.is_empty() {
                "needs_criteria"
            } else {
                "confirm_dispatch"
            }
            .into(),
        );
        self.record(
            now,
            "pm",
            if ticket.time_unresolved {
                "请确认是否有时间要求；如有，请选择最早开始或交付截止时间并注明时区。"
            } else {
                "已保存时间要求；预算尚未核实，定点自动派发尚不可用，请到时间后确认设备并手动派工。"
            }
            .into(),
            Some(id),
        );
        true
    }
}

impl Ticket {
    pub(super) fn dispatch(&mut self, choice: Choice, now: u64) -> Result<Outbound, Error> {
        if self.time_unresolved
            || self.time.as_ref().is_some_and(|time| {
                time.earliest_start.is_some_and(|start| now < start)
                    || time.deadline.is_some_and(|deadline| now >= deadline)
            })
        {
            return Err(Error::Conflict);
        }
        // The executor rejects leases longer than seven days. Keep the user's
        // delivery deadline separately, while bounding this dispatch lease.
        self.expires_at = self.expires_at.min(now.saturating_add(7 * 86_400_000));
        self.updated_at = now;
        self.project = Some(choice.project.clone());
        self.device = Some(choice.device.clone());
        self.attention = None;
        self.reason_code = None;
        self.reason = None;
        let mut capabilities = vec![MeshCapability::Filesystem];
        if self.access == Access::Execute {
            capabilities.push(MeshCapability::Shell);
        }
        let payload = WorkDispatch {
            project: choice.project,
            objective: self.objective.clone(),
            acceptance_criteria: self.acceptance_criteria.clone(),
            network: self.network,
        };
        Ok(Outbound {
            device: choice.device.clone(),
            frame: Frame::TaskDispatch(MeshTaskDispatch {
                task_id: self.task_id.clone(),
                device_id: choice.device,
                expires_at: self.expires_at,
                ephemeral: false,
                capability: *capabilities.last().expect("file capability"),
                required_capabilities: capabilities,
                operation: if self.access == Access::Read {
                    MeshOperation::Read
                } else {
                    MeshOperation::Write
                },
                summary: "Personal PM Work".into(),
                payload: json!(payload).as_object().cloned(),
                envelope: None,
            }),
        })
    }
}
