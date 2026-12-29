//! 回信等待：到点后只读核查本地线程样本，区分“已回复”“确认无回复”“暂时无法确认”。
//! 不接真实邮箱、不发送邮件、不扩大权限；来源路径由命令行参数指定。
use super::*;
use chrono::{DateTime, FixedOffset, TimeZone, Utc};

mod archive;
mod check;
mod commands;
mod display;
mod goals;
use goals::ReplyGoal;
mod human;
mod source;
mod version;
pub(crate) use check::poll_replies;
pub(super) use commands::command;
pub(super) use display::list;

const FILE: &str = "personal-reply-waits.json";
const BYTES: u64 = 256 * 1024;
const LIMIT: usize = 64;

pub(super) const USAGE: &str = "用法 :work agenda wait add <账号> <线程> <回复人> <YYYY-MM-DD> <HH:MM> <时区> <来源路径> [说明] | change <编号> <YYYY-MM-DD> <HH:MM> <时区> | add-human <账号> <线程> <回复人> <YYYY-MM-DD> <HH:MM> <时区> <来源路径> [说明] | confirm <编号> | goal add <编号> <事项> | goal done|reopen <编号> <事项编号> | cancel <编号> | archive [编号] | history <编号> | check [编号] | prefer notify|recheck | help。时区用 +08:00、-05:00 或 UTC；来源是只读的本地 JSON/JSONL 线程样本，不接真实邮箱、不发送邮件、不扩大权限。";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Waits {
    schema_version: u32,
    profile: String,
    version: u32,
    #[serde(default)]
    notify_inconclusive: bool,
    #[serde(default)]
    waits: Vec<ReplyWait>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReplyMode {
    #[default]
    Any,
    Human,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn any_mode(mode: &ReplyMode) -> bool {
    *mode == ReplyMode::Any
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReplyWaitStatus {
    Waiting,
    Answered,
    Completed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReplyWaitOutcome {
    Answered,
    NoReply,
    Inconclusive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReplyNoticeKind {
    GoalsDue,
    NoReply,
    Inconclusive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReplyNoticeStatus {
    Claimed,
    Corrected,
    Revoked,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyWait {
    id: u32,
    revision: u32,
    account: String,
    thread_id: String,
    from: String,
    subject: Option<String>,
    thread_last: Option<String>,
    text: String,
    source: String,
    deadline_local: String,
    timezone: String,
    deadline_at: i64,
    since: i64,
    #[serde(default, skip_serializing_if = "any_mode")]
    mode: ReplyMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    automatic_reply: Option<ReplyEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uncertain_reply: Option<ReplyEvidence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prior_uncertain: Vec<ReplyEvidence>,
    #[serde(default, skip_serializing_if = "is_false")]
    manually_confirmed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    goals: Vec<ReplyGoal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    goal_reply: Option<ReplyEvidence>,
    status: ReplyWaitStatus,
    outcome: Option<ReplyWaitOutcome>,
    evidence: Option<ReplyEvidence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prior_evidence: Vec<ReplyEvidence>,
    reminder: Option<ReplyReminder>,
    last_checked_at: Option<i64>,
    last_success_at: Option<i64>,
    source_synced_until: Option<i64>,
    last_reason: Option<String>,
    next_check_at: Option<i64>,
    correction: Option<ReplyCorrection>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyEvidence {
    message_id: String,
    from: String,
    sent_at: String,
    sent_at_unix: i64,
    subject: Option<String>,
    late: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyReminder {
    revision: u32,
    kind: ReplyNoticeKind,
    status: ReplyNoticeStatus,
    at: i64,
    claimed_at: i64,
    corrected_at: Option<i64>,
    reason: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyCorrection {
    at: i64,
    previous: ReplyWaitOutcome,
    current: ReplyWaitOutcome,
    sent_at: Option<String>,
    note: Option<String>,
}

#[derive(Clone, Debug)]
struct ReplyWaitNotice {
    id: u32,
    mode: ReplyMode,
    kind: ReplyNoticeKind,
    account: String,
    thread_id: String,
    from: String,
    subject: Option<String>,
    thread_last: Option<String>,
    text: String,
    source: String,
    deadline_local: String,
    timezone: String,
    last_verified_at: Option<i64>,
    reason: Option<String>,
    pending_goals: Vec<String>,
}

struct CheckReport {
    wait: ReplyWait,
    notice: Option<ReplyWaitNotice>,
    checked: bool,
    now: i64,
}

struct NewWait {
    account: String,
    thread_id: String,
    from: String,
    deadline_local: String,
    timezone: String,
    source: String,
    text: String,
}

fn sanitize(raw: &str, max: usize) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::new();
    for c in trimmed.chars() {
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    let out = out.trim_end().to_owned();
    if out.is_empty() { None } else { Some(out) }
}

fn valid_reason(value: &str) -> bool {
    !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
}

fn valid_thread(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= 256
        && !value.chars().any(char::is_control)
}

fn valid_source(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= 1024
        && !value.chars().any(char::is_control)
}

fn address(raw: &str) -> &str {
    let raw = raw.trim();
    if let Some(start) = raw.rfind('<')
        && let Some(end) = raw[start + 1..].find('>')
    {
        let inner = raw[start + 1..start + 1 + end].trim();
        if !inner.is_empty() {
            return inner;
        }
    }
    raw
}

fn same_address(left: &str, right: &str) -> bool {
    address(left).eq_ignore_ascii_case(address(right))
}

fn valid_address(raw: &str) -> bool {
    let raw = raw.trim();
    let addr = address(raw);
    !raw.is_empty()
        && raw.len() <= 320
        && !addr.is_empty()
        && addr.len() <= 254
        && !raw.chars().any(char::is_control)
        && !addr.chars().any(char::is_whitespace)
        && addr.matches('@').count() == 1
        && !addr.starts_with('@')
        && !addr.ends_with('@')
}

fn parse_zone(raw: &str) -> Option<(FixedOffset, String)> {
    let value = raw.trim();
    let offset = match value {
        "UTC" | "Z" | "utc" | "z" => 0,
        _ => {
            let bytes = value.as_bytes();
            if bytes.len() != 6 || !matches!(bytes[0], b'+' | b'-') || bytes[3] != b':' {
                return None;
            }
            let hours: i32 = value.get(1..3)?.parse().ok()?;
            let minutes: i32 = value.get(4..6)?.parse().ok()?;
            if hours > 14 || minutes > 59 || (hours == 14 && minutes > 0) {
                return None;
            }
            let total = hours * 3600 + minutes * 60;
            if bytes[0] == b'-' { -total } else { total }
        }
    };
    let zone = FixedOffset::east_opt(offset)?;
    let normalized = if offset == 0 {
        "UTC".to_owned()
    } else {
        let sign = if offset < 0 { '-' } else { '+' };
        let abs = offset.abs();
        format!("{sign}{:02}:{:02}", abs / 3600, (abs % 3600) / 60)
    };
    Some((zone, normalized))
}

fn deadline_at(local: &str, zone: FixedOffset) -> Option<i64> {
    let naive = super::reminders::parse_local(local)?;
    zone.from_local_datetime(&naive)
        .single()
        .map(|dt| dt.timestamp())
}

fn format_at(timestamp: i64, zone: FixedOffset) -> String {
    DateTime::<Utc>::from_timestamp(timestamp, 0)
        .map(|dt| dt.with_timezone(&zone).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "未知时间".into())
}

fn zone_of(wait: &ReplyWait) -> FixedOffset {
    parse_zone(&wait.timezone)
        .map(|(zone, _)| zone)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC offset"))
}

fn last_verified_at(wait: &ReplyWait) -> Option<i64> {
    match (wait.source_synced_until, wait.last_success_at) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

fn precise_time(raw: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(raw.trim()).ok()
}

fn is_late(raw: &str, deadline: i64) -> bool {
    precise_time(raw)
        .is_some_and(|at| DateTime::<Utc>::from_timestamp(deadline, 0).is_some_and(|end| at > end))
}

fn parse_rfc3339(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.timestamp())
}

fn resolve_source(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("来源路径不能为空。".into());
    }
    let path = Path::new(raw);
    let resolved = if path.is_absolute() {
        raw.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|_| "无法解析来源路径。")?
            .join(path)
            .to_string_lossy()
            .into_owned()
    };
    if !valid_source(&resolved) {
        return Err("来源路径过长或包含控制字符。".into());
    }
    Ok(resolved)
}

impl ReplyWait {
    fn valid(&self, data: &Waits) -> bool {
        let Some((zone, _)) = parse_zone(&self.timezone) else {
            return false;
        };
        let base = self.id > 0
            && self.id <= data.version
            && self.revision >= self.id
            && self.revision <= data.version
            && valid_address(&self.account)
            && valid_thread(&self.thread_id)
            && valid_address(&self.from)
            && !same_address(&self.account, &self.from)
            && valid_text(&self.text)
            && valid_source(&self.source)
            && super::reminders::parse_local(&self.deadline_local).is_some()
            && deadline_at(&self.deadline_local, zone) == Some(self.deadline_at)
            && self.since > 0
            && self.deadline_at > self.since
            && self.subject.as_deref().is_none_or(valid_text)
            && self.thread_last.as_deref().is_none_or(valid_text)
            && self.last_checked_at.is_none_or(|t| t > 0)
            && self.last_success_at.is_none_or(|t| t > 0)
            && self.source_synced_until.is_none_or(|t| t > 0)
            && self.next_check_at.is_none_or(|t| t >= self.deadline_at)
            && self.last_reason.as_deref().is_none_or(valid_reason);
        if !base {
            return false;
        }
        let state = match self.status {
            ReplyWaitStatus::Waiting => {
                self.evidence.is_none() && self.outcome != Some(ReplyWaitOutcome::Answered)
            }
            ReplyWaitStatus::Answered => {
                self.evidence.is_some()
                    && self.outcome == Some(ReplyWaitOutcome::Answered)
                    && self.next_check_at.is_none()
            }
            ReplyWaitStatus::Completed => {
                !self.goals.is_empty()
                    && self.goals.iter().all(ReplyGoal::confirmed)
                    && self.evidence.is_none()
                    && self.outcome.is_none()
                    && self.next_check_at.is_none()
            }
            ReplyWaitStatus::Cancelled => self.evidence.is_none() && self.next_check_at.is_none(),
        };
        state
            && goals::valid(self)
            && (self.mode == ReplyMode::Human
                || (self.automatic_reply.is_none()
                    && self.uncertain_reply.is_none()
                    && self.prior_uncertain.is_empty()
                    && !self.manually_confirmed))
            && (!self.manually_confirmed || self.status == ReplyWaitStatus::Answered)
            && self.goal_reply.as_ref().is_none_or(|e| e.valid(self))
            && self.automatic_reply.as_ref().is_none_or(|e| e.valid(self))
            && self.uncertain_reply.as_ref().is_none_or(|e| e.valid(self))
            && self.prior_uncertain.len() <= 64
            && self.prior_uncertain.iter().all(|e| e.valid(self))
            && self.evidence.as_ref().is_none_or(|e| e.valid(self))
            && self.prior_evidence.len() <= 64
            && self.prior_evidence.iter().all(|e| e.valid(self))
            && self.reminder.as_ref().is_none_or(|r| r.valid(self))
            && self.correction.as_ref().is_none_or(|c| c.valid())
    }
}

impl ReplyEvidence {
    fn valid(&self, wait: &ReplyWait) -> bool {
        valid_text(&self.message_id)
            && valid_address(&self.from)
            && same_address(&self.from, &wait.from)
            && self.sent_at.len() <= 64
            && parse_rfc3339(&self.sent_at) == Some(self.sent_at_unix)
            && self.sent_at_unix >= wait.since
            && (self.late == (self.sent_at_unix > wait.deadline_at)
                || self.late == is_late(&self.sent_at, wait.deadline_at))
            && self.subject.as_deref().is_none_or(valid_text)
    }
}

impl ReplyReminder {
    fn valid(&self, wait: &ReplyWait) -> bool {
        let base = self.revision >= wait.id
            && self.revision <= wait.revision
            && self.at > 0
            && self.claimed_at > 0
            && self.reason.as_deref().is_none_or(valid_reason);
        if !base {
            return false;
        }
        match self.status {
            ReplyNoticeStatus::Claimed => {
                self.revision == wait.revision && self.corrected_at.is_none()
            }
            ReplyNoticeStatus::Corrected => self.corrected_at.is_some_and(|at| at > 0),
            ReplyNoticeStatus::Revoked => {
                self.revision <= wait.revision && self.corrected_at.is_none()
            }
        }
    }
}

impl ReplyCorrection {
    fn valid(&self) -> bool {
        self.at > 0
            && self.previous != self.current
            && self
                .sent_at
                .as_deref()
                .is_none_or(|value| value.len() <= 64 && parse_rfc3339(value).is_some())
            && self.note.as_deref().is_none_or(valid_text)
    }
}

impl Waits {
    fn read(root: &Path) -> Result<Self, String> {
        let owner = load(root)
            .map_err(|_| "无法读取个人档案。")?
            .ok_or("请先打开个人工作台。")?;
        let mut data: Self = match private_bytes(&directory(root).join(FILE), BYTES) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "回信等待文件损坏。")?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self {
                schema_version: 1,
                profile: owner.profile_id.clone(),
                version: 0,
                notify_inconclusive: false,
                waits: Vec::new(),
            },
            Err(_) => return Err("无法读取回信等待。".into()),
        };
        let mut ids = BTreeSet::new();
        let required = data.required_schema();
        // #1120: only the observed v3 downgrade of a v4 document is recoverable.
        let legacy_fraction = data.schema_version == 1
            && required == 2
            && data.waits.iter().all(|w| {
                w.prior_evidence.is_empty()
                    && !(w.status == ReplyWaitStatus::Answered && w.last_reason.is_some())
            });
        if !matches!(data.schema_version, 1 | 2 | 3 | 4)
            || (data.schema_version < required
                && !(data.schema_version == 3 && required == 4)
                && !legacy_fraction)
            || data.profile != owner.profile_id
            || data.waits.len() > LIMIT
            || data
                .waits
                .iter()
                .any(|w| !ids.insert(w.id) || !w.valid(&data))
        {
            return Err("回信等待与当前档案不符或数据有误。".into());
        }
        if data.schema_version == 3 && required == 4 {
            data.schema_version = 4;
        }
        if data.schema_version == 1 {
            let mut corrected = false;
            for wait in &mut data.waits {
                if let Some(evidence) = &mut wait.evidence {
                    let late = is_late(&evidence.sent_at, wait.deadline_at);
                    if evidence.late != late {
                        evidence.late = late;
                        corrected = true;
                    }
                }
            }
            if corrected {
                data.schema_version = 2;
            }
        }
        data.waits.sort_by_key(|w| w.id);
        Ok(data)
    }

    fn next_version(&self) -> Result<u32, String> {
        self.version
            .checked_add(1)
            .ok_or_else(|| "回信等待版本已达上限。".into())
    }

    fn wait_mut(&mut self, id: u32) -> Result<&mut ReplyWait, String> {
        self.waits
            .iter_mut()
            .find(|w| w.id == id)
            .ok_or_else(|| "未找到这条回信等待。".into())
    }
}

fn save(root: &Path, data: &Waits) -> Result<(), String> {
    let schema = data.schema_version.max(data.required_schema());
    if schema >= 2 {
        let path = directory(root).join(FILE);

        match private_bytes(&path, BYTES) {
            Ok(old) => {
                let version = serde_json::from_slice::<Value>(&old)
                    .ok()
                    .and_then(|v| v.get("schema_version").and_then(Value::as_u64));
                if let Some(version @ (1 | 2 | 3)) = version.filter(|v| *v < u64::from(schema)) {
                    let recovered = version == 3
                        && serde_json::from_slice::<Waits>(&old)
                            .is_ok_and(|old_data| old_data.required_schema() == 4);
                    let name = if recovered {
                        "personal-reply-waits.v3.regressed.backup.json".to_owned()
                    } else {
                        format!("personal-reply-waits.v{version}.backup.json")
                    };
                    let backup = directory(root).join(name);
                    match private_bytes(&backup, BYTES) {
                        Ok(saved) if saved == old => {}
                        Ok(_) => return Err("旧版备份已存在且内容不同，请先保管备份。".into()),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {
                            write_atomic(&backup, &old, AtomicWriteMode::Private)
                                .map_err(|_| "无法备份旧版回信等待。")?;
                        }
                        Err(_) => return Err("无法读取旧版回信等待备份。".into()),
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err("无法备份旧版回信等待。".into()),
        }
    }
    let mut value = serde_json::to_value(data).map_err(|_| "无法保存回信等待。")?;
    value["schema_version"] = Value::from(schema);
    let bytes = kiana_json::stringify_native(&value).into_bytes();
    if bytes.len() as u64 > BYTES {
        return Err("回信等待文件已满。".into());
    }
    write_atomic(
        &directory(root).join(FILE),
        &bytes,
        AtomicWriteMode::Private,
    )
    .map_err(|_| "无法保存回信等待。".into())
}

#[cfg(test)]
mod tests;
