//! Private, local errands belong to the user. They never create a project,
//! grant a tool or assert an external action happened. Reminders stay local.
use super::*;
use chrono::{DateTime, Local, NaiveDate, TimeZone};
use serde_json::{Value, json};
use std::collections::BTreeSet;

mod capacity;
pub(crate) mod direct;
mod people;
mod recurring;
mod reminders;
mod reply_wait;
use reminders::Reminder;
pub(crate) use reminders::poll_reminders;
pub use reminders::{AgendaReminderNotice, AgendaReminderStatus};
pub(crate) use reply_wait::poll_replies;

const FILE: &str = "personal-agenda.json";
const BYTES: u64 = 256 * 1024;
const LIMIT: usize = 128;
const MAX_SHOWN: usize = 8;
const USAGE: &str = "用法 :work agenda [add <日期> <事项> | change <编号> <日期> <事项> | done <编号> | reopen <编号> | remove <编号> | remind <编号> YYYY-MM-DD HH:MM | remind <编号> off | repeat ... | person ... | capacity ... | wait ...]。日期可用今天、明天、YYYY-MM-DD 或 -（未定）。";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Agenda {
    schema_version: u32,
    profile: String,
    version: u32,
    items: Vec<Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    people: Vec<people::Person>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    series: Vec<recurring::Series>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: u32,
    due: Option<String>,
    text: String,
    done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reminder: Option<Reminder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    person: Option<u32>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgendaEdit {
    Add {
        due: Option<String>,
        text: String,
    },
    Change {
        id: u32,
        due: Option<String>,
        text: String,
    },
    Done {
        id: u32,
    },
    Reopen {
        id: u32,
    },
    Remove {
        id: u32,
    },
    SetReminder {
        id: u32,
        local_time: String,
    },
    ClearReminder {
        id: u32,
    },
}

fn valid_text(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.len() <= 512
        && !text.chars().any(char::is_control)
}

fn absolute(value: &str) -> bool {
    value.len() == 10
        && !value.starts_with("0000")
        && NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok_and(|d| d.to_string() == value)
}

fn date(raw: Option<String>, today: NaiveDate) -> Result<Option<String>, String> {
    match raw.as_deref() {
        None | Some("-") => Ok(None),
        Some("今天" | "today") => Ok(Some(today.to_string())),
        Some("明天" | "tomorrow") => today
            .succ_opt()
            .map(|d| Some(d.to_string()))
            .ok_or_else(|| USAGE.into()),
        Some(value) if absolute(value) => Ok(raw),
        _ => Err(USAGE.into()),
    }
}

impl Agenda {
    fn read(root: &Path) -> Result<Self, String> {
        let owner = load(root)
            .map_err(|_| "无法读取个人档案。")?
            .ok_or("请先打开个人工作台。")?;
        let mut data: Self = match private_bytes(&directory(root).join(FILE), BYTES) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "个人安排文件损坏。")?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self {
                schema_version: 1,
                profile: owner.profile_id.clone(),
                version: 0,
                items: vec![],
                people: vec![],
                series: vec![],
            },
            Err(_) => return Err("无法读取个人安排。".into()),
        };
        let mut ids = BTreeSet::new();
        if !matches!(data.schema_version, 1 | 2 | 3 | 4)
            || !recurring::valid(&data)
            || !people::valid(&data)
            || data.profile != owner.profile_id
            || data.items.len() > LIMIT
            || data.items.iter().any(|i| {
                i.id == 0
                    || i.id > data.version
                    || !ids.insert(i.id)
                    || !valid_text(&i.text)
                    || i.due.as_deref().is_some_and(|d| !absolute(d))
                    || i.reminder.as_ref().is_some_and(|r| {
                        data.schema_version < 2 || i.done || !r.valid(i.id, data.version)
                    })
            })
        {
            return Err("个人安排与当前档案不符或数据有误。".into());
        }
        data.items.sort_by(|a, b| {
            (a.done, a.due.is_none(), &a.due, a.id).cmp(&(b.done, b.due.is_none(), &b.due, b.id))
        });
        Ok(data)
    }

    fn item_mut(&mut self, id: u32) -> Result<&mut Item, String> {
        self.items
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or_else(|| "未找到这项安排。".into())
    }

    fn next_version(&self) -> Result<u32, String> {
        self.version
            .checked_add(1)
            .ok_or_else(|| "个人安排版本已达上限。".into())
    }

    fn apply<Tz: TimeZone>(
        &mut self,
        action: AgendaEdit,
        now: DateTime<Tz>,
        version_checked: bool,
    ) -> Result<u32, String> {
        let today = now.date_naive();
        let next = self.next_version()?;
        let id = match action {
            AgendaEdit::Add { due, text } => {
                if self.items.len() >= LIMIT {
                    return Err("个人安排已满，请先移除不再需要的记录。".into());
                }
                self.items.push(Item {
                    id: next,
                    due: date(due, today)?,
                    text: text.trim().to_owned(),
                    done: false,
                    reminder: None,
                    person: None,
                });
                next
            }
            AgendaEdit::Change { id, due, text } => {
                let due = date(due, today)?;
                if recurring::active(self, id)
                    && self
                        .items
                        .iter()
                        .find(|item| item.id == id)
                        .is_some_and(|item| item.due != due)
                {
                    return Err("重复事项请先用 repeat preview-move 预览改期。".into());
                }
                let row = self.item_mut(id)?;
                if row.due != due {
                    row.reminder = None;
                }
                row.due = due;
                row.text = text.trim().to_owned();
                id
            }
            AgendaEdit::Done { id } | AgendaEdit::Reopen { id } => {
                let done = matches!(action, AgendaEdit::Done { .. });
                if recurring::active(self, id) {
                    if !done || !version_checked {
                        return Err("重复事项请使用 repeat show 和本次版本完成或预览撤销。".into());
                    }
                    recurring::complete(self, id, now.timestamp(), next)?;
                } else {
                    let row = self.item_mut(id)?;
                    if row.done == done {
                        return Err("状态已更改，请重新核对。".into());
                    }
                    row.done = done;
                    row.reminder = None;
                }
                id
            }
            AgendaEdit::SetReminder { id, local_time } => {
                let row = self.item_mut(id)?;
                if row.done {
                    return Err("只能为待办事项设置提醒。".into());
                }
                row.reminder = Some(Reminder::new(next, local_time, &now)?);
                self.schema_version = self.schema_version.max(2);
                id
            }
            AgendaEdit::ClearReminder { id } => {
                self.item_mut(id)?.reminder = None;
                id
            }
            AgendaEdit::Remove { id } => {
                if let Some(revision) = recurring::active_revision(self, id) {
                    return Err(format!(
                        "重复事项仍在进行，请先执行 :work agenda repeat end {id} {revision}。"
                    ));
                }
                let index = self
                    .items
                    .iter()
                    .position(|i| i.id == id)
                    .ok_or("未找到这项安排。")?;
                self.items.remove(index);
                self.series.retain(|series| series.id() != id);
                id
            }
        };
        if let Some(item) = self.items.iter().find(|i| i.id == id) {
            if !valid_text(&item.text) {
                return Err("事项限 1 至 512 字节的单行文字。".into());
            }
            if !item.done
                && self.items.iter().any(|i| {
                    i.id != id
                        && !i.done
                        && i.text == item.text
                        && i.due == item.due
                        && i.person == item.person
                })
            {
                return Err("已有同一天、同内容的待办。".into());
            }
        }
        recurring::touch(self, id, next);
        self.version = next;
        Ok(id)
    }
}

pub(crate) fn edit(
    root: &Path,
    action: AgendaEdit,
    seen: Option<(&str, u32)>,
) -> Result<u32, String> {
    edit_at(root, action, seen, Local::now)
}

fn write_lock(root: &Path) -> Result<FileLock, String> {
    FileLock::acquire_with_timeout(directory(root).join("agenda.lock"), Duration::from_secs(5))
        .map_err(|_| "暂时无法更新个人安排。".into())
}

fn save(root: &Path, data: &Agenda) -> Result<(), String> {
    let bytes = private_json(data).map_err(|_| "无法保存个人安排。")?;
    if bytes.len() as u64 > BYTES {
        return Err("个人安排文件已满。".into());
    }
    write_atomic(
        &directory(root).join(FILE),
        &bytes,
        AtomicWriteMode::Private,
    )
    .map_err(|_| "无法保存个人安排。".into())
}

fn edit_at<Tz: TimeZone>(
    root: &Path,
    action: AgendaEdit,
    seen: Option<(&str, u32)>,
    now: impl FnOnce() -> DateTime<Tz>,
) -> Result<u32, String> {
    let _lock = write_lock(root)?;
    let mut data = Agenda::read(root)?;
    if seen.is_some_and(|(owner, version)| owner != data.profile || version != data.version) {
        return Err("个人安排已更新，请重新读取。".into());
    }
    let id = data.apply(action, now(), seen.is_some())?;
    save(root, &data)?;
    Ok(id)
}

pub(crate) fn editor(root: &Path, owner: &str) -> Result<Value, String> {
    let data = Agenda::read(root)?;
    if data.profile != owner {
        return Err("工作台档案已变更。".into());
    }
    Ok(
        json!({"version":data.version,"today":Local::now().date_naive().to_string(),"items":data.items,"people":data.people,"series":data.series}),
    )
}

pub(crate) fn command(root: &Path, args: &[&str]) -> Result<String, String> {
    if args.first() == Some(&"repeat") {
        return recurring::command(root, &args[1..]);
    }
    if args.first() == Some(&"person") {
        return people::command(root, &args[1..]);
    }
    if args.first() == Some(&"capacity") {
        return capacity::command(root, &args[1..]);
    }
    if args.first() == Some(&"wait") {
        return reply_wait::command(root, &args[1..]);
    }
    let parse = |s: &str| s.parse::<u32>().map_err(|_| USAGE);
    let action = match args {
        [] => {
            let data = Agenda::read(root)?;
            let mut lines = vec![format!(
                "个人安排 · 本机日期 {} · 提醒仅在本机工作台运行时显示",
                Local::now().date_naive()
            )];
            for item in &data.items {
                let reminder = item
                    .reminder
                    .as_ref()
                    .map(Reminder::summary)
                    .unwrap_or_default();
                lines.push(format!(
                    "#{}  {}  {}  {}{}",
                    item.id,
                    if item.done { "已完成" } else { "待办" },
                    item.due.as_deref().unwrap_or("日期未定"),
                    people::item_label(&data, item),
                    reminder,
                ));
            }
            match reply_wait::list(root) {
                Ok(list) => lines.push(list),
                Err(error) => lines.push(format!(
                    "回信等待暂不可用：{error} 文件：{}。普通待办仍可使用；请先保管该文件。",
                    directory(root).join("personal-reply-waits.json").display()
                )),
            }
            lines.push("重新打开工作台时，已到期 5 分钟内补提醒，超过 5 分钟记为错过。改期待办、完成、删除或关闭提醒会撤销该提醒，重开待办后须重新设置。".into());
            lines.push(USAGE.into());
            return Ok(lines.join("\n"));
        }
        ["add", due, parts @ ..] if !parts.is_empty() => AgendaEdit::Add {
            due: Some((*due).into()),
            text: parts.join(" "),
        },
        ["change", id, due, parts @ ..] if !parts.is_empty() => AgendaEdit::Change {
            id: parse(id)?,
            due: Some((*due).into()),
            text: parts.join(" "),
        },
        ["done", id] => AgendaEdit::Done { id: parse(id)? },
        ["reopen", id] => AgendaEdit::Reopen { id: parse(id)? },
        ["remove", id] => AgendaEdit::Remove { id: parse(id)? },
        ["remind", id, "off"] => AgendaEdit::ClearReminder { id: parse(id)? },
        ["remind", id, day, time] => AgendaEdit::SetReminder {
            id: parse(id)?,
            local_time: format!("{day} {time}"),
        },
        _ => return Err(USAGE.into()),
    };
    let detail = match &action {
        AgendaEdit::SetReminder { local_time, .. } => {
            format!("将在本机时间 {local_time} 提醒，需保持工作台运行。")
        }
        AgendaEdit::ClearReminder { .. } => "已关闭提醒。".to_owned(),
        AgendaEdit::Done { .. } => "已完成并取消提醒。".to_owned(),
        _ => String::new(),
    };
    let id = edit(root, action, None)?;
    Ok(format!(
        "已更新个人安排 #{id}。{detail}用 :work agenda 查看。"
    ))
}

/// Only a user-supplied prefix requests the agenda. An incidental mention
/// in an assignment or an old provider response is never sufficient.
fn suffix(query: &str) -> Option<&str> {
    let input = query.trim_start();
    let input = input.strip_prefix("请").unwrap_or(input).trim_start();
    let input = input.strip_prefix("看看").unwrap_or(input).trim_start();
    ["我的安排", "我的待办", "my agenda"]
        .iter()
        .find_map(|prefix| {
            let tail = input.get(prefix.len()..)?;
            if !input.get(..prefix.len())?.eq_ignore_ascii_case(prefix)
                || !tail
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || "。？、！：，,.?!:".contains(c))
            {
                return None;
            }
            Some(tail.trim_start_matches(|c: char| c.is_whitespace() || "，、：,:".contains(c)))
        })
}

fn capacity_requested(query: &str) -> bool {
    let query = query.trim().trim_end_matches(['？', '?', '。', '.']);
    query == "这周还能接一件事吗"
        || suffix(query).is_some_and(|tail| tail == "容量" || tail == "缺口")
}

pub(crate) fn requested(query: &str) -> bool {
    capacity_requested(query) || suffix(query).is_some()
}

fn ambiguous_range(rest: &str) -> bool {
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || "，、：,:".contains(c));
    let lower = rest.to_lowercase();
    [
        "今天",
        "明天",
        "后天",
        "昨天",
        "本周",
        "下周",
        "本月",
        "下月",
        "以后",
        "以前",
        "之前",
        "之后",
        "today",
        "tomorrow",
        "yesterday",
        "next week",
    ]
    .iter()
    .any(|word| lower.contains(word))
        || [
            "到", "至", "和", "与", "及", "起", "and ", "or ", "through ", "until ", "after ",
            "before ",
        ]
        .iter()
        .any(|word| lower.starts_with(word))
        || lower
            .as_bytes()
            .windows(5)
            .any(|window| window[..4].iter().all(u8::is_ascii_digit) && window[4] == b'-')
}

fn query_date(query: &str, today: NaiveDate) -> Result<(Option<String>, bool), ()> {
    let tail = suffix(query).unwrap_or_default();
    for day in ["今天", "明天"] {
        if let Some(rest) = tail.strip_prefix(day) {
            let after =
                rest.trim_start_matches(|c: char| c.is_whitespace() || "，、：,:".contains(c));
            if ambiguous_range(after) {
                return Ok((None, true));
            }
            let phrase =
                after.trim_end_matches(|c: char| c.is_whitespace() || "。？！,.?!".contains(c));
            let separated = rest
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || "。？、！：，,.?!:".contains(c));
            if separated || matches!(phrase, "有什么事" | "要办什么" | "有什么安排" | "有哪些事")
            {
                return date(Some(day.into()), today)
                    .map(|day| (day, false))
                    .map_err(|_| ());
            }
            return Ok((None, true));
        }
    }
    let first = tail
        .split(|c: char| c.is_whitespace() || "。？、！：，,.?!:".contains(c))
        .next();
    match first {
        Some(s) if matches!(s, "today" | "tomorrow") || s.as_bytes().get(4) == Some(&b'-') => {
            if ambiguous_range(&tail[s.len()..]) {
                return Ok((None, true));
            }
            date(Some(s.into()), today)
                .map(|day| (day, false))
                .map_err(|_| ())
        }
        _ => Ok((None, false)),
    }
}

pub(crate) fn attachment(root: &Path, query: &str) -> String {
    attachment_at(root, query, Local::now().date_naive())
}

pub(crate) fn attachment_at(root: &Path, query: &str, today: NaiveDate) -> String {
    if capacity_requested(query) {
        return capacity::attachment(root);
    }
    let Ok(data) = Agenda::read(root) else {
        return "<personal-agenda unavailable=\"true\"/>".to_owned();
    };
    if let Some(label) = suffix(query)
        .and_then(|tail| tail.strip_prefix("人物 "))
        .map(str::trim)
        .filter(|label| !label.is_empty())
    {
        return people::attachment(&data, label);
    }
    let Ok((filter, ambiguous)) = query_date(query, today) else {
        return "<personal-agenda unavailable=\"invalid_date\"/>".into();
    };
    let mut all = data.items.iter().filter(|row| {
        !row.done
            && filter
                .as_ref()
                .is_none_or(|day| row.due.as_ref() == Some(day))
    });
    let items = all
        .by_ref()
        .take(MAX_SHOWN)
        .map(|item| json!({"id":item.id,"due":item.due,"text":item.text,"done":item.done}))
        .collect::<Vec<_>>();
    let (scope, note) = if ambiguous {
        (
            "ambiguous_recent",
            "日期范围或名称不明确；实际展示近期待办，请用户明确查询日期。",
        )
    } else if filter.is_some() {
        ("single_day", "只查指定日期；未展开数量见 omitted。")
    } else {
        ("recent", "未指定日期；展示近期待办，未展开数量见 omitted。")
    };
    let value = json!({"today":today.to_string(),"date":filter,"pending":items,"omitted":all.count(), "scope":scope, "scope_note":note});
    let safe = kiana_json::stringify_native(&value)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<personal-agenda source=\"user_data\">{safe}</personal-agenda>")
}

#[cfg(test)]
mod tests;
