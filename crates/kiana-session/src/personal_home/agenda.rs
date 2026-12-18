//! Private, local errands belong to the user. They never create a project,
//! grant a tool, send a reminder, or assert an external action happened.
use super::*;
use chrono::{Local, NaiveDate};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const FILE: &str = "personal-agenda.json";
const BYTES: u64 = 256 * 1024;
const LIMIT: usize = 128;
const MAX_SHOWN: usize = 8;
const USAGE: &str = "用法 :work agenda [add <日期> <事项> | change <编号> <日期> <事项> | done <编号> | reopen <编号> | remove <编号>]。日期可用今天、明天、YYYY-MM-DD 或 -（未定）。";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Agenda {
    schema_version: u32,
    profile: String,
    version: u32,
    items: Vec<Item>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: u32,
    due: Option<String>,
    text: String,
    done: bool,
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
            },
            Err(_) => return Err("无法读取个人安排。".into()),
        };
        let mut ids = BTreeSet::new();
        if data.schema_version != 1
            || data.profile != owner.profile_id
            || data.items.len() > LIMIT
            || data.items.iter().any(|i| {
                i.id == 0
                    || i.id > data.version
                    || !ids.insert(i.id)
                    || !valid_text(&i.text)
                    || i.due.as_deref().is_some_and(|d| !absolute(d))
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

    fn apply(&mut self, action: AgendaEdit, today: NaiveDate) -> Result<u32, String> {
        let next = self
            .version
            .checked_add(1)
            .ok_or("个人安排版本已达上限。")?;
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
                });
                next
            }
            AgendaEdit::Change { id, due, text } => {
                let row = self.item_mut(id)?;
                row.due = date(due, today)?;
                row.text = text.trim().to_owned();
                id
            }
            AgendaEdit::Done { id } | AgendaEdit::Reopen { id } => {
                let done = matches!(action, AgendaEdit::Done { .. });
                let row = self.item_mut(id)?;
                if row.done == done {
                    return Err("状态已更改，请重新核对。".into());
                }
                row.done = done;
                id
            }
            AgendaEdit::Remove { id } => {
                let index = self
                    .items
                    .iter()
                    .position(|i| i.id == id)
                    .ok_or("未找到这项安排。")?;
                self.items.remove(index);
                id
            }
        };
        if let Some(item) = self.items.iter().find(|i| i.id == id) {
            if !valid_text(&item.text) {
                return Err("事项限 1 至 512 字节的单行文字。".into());
            }
            if !item.done
                && self
                    .items
                    .iter()
                    .any(|i| i.id != id && !i.done && i.text == item.text && i.due == item.due)
            {
                return Err("已有同一天、同内容的待办。".into());
            }
        }
        self.version = next;
        Ok(id)
    }
}

pub(crate) fn edit(
    root: &Path,
    action: AgendaEdit,
    seen: Option<(&str, u32)>,
) -> Result<u32, String> {
    let dir = directory(root);
    let _lock = FileLock::acquire_with_timeout(dir.join("agenda.lock"), Duration::from_secs(5))
        .map_err(|_| "暂时无法更新个人安排。")?;
    let mut data = Agenda::read(root)?;
    if seen.is_some_and(|(owner, version)| owner != data.profile || version != data.version) {
        return Err("个人安排已更新，请重新读取。".into());
    }
    let id = data.apply(action, Local::now().date_naive())?;
    let bytes = private_json(&data).map_err(|_| "无法保存个人安排。")?;
    if bytes.len() as u64 > BYTES {
        return Err("个人安排文件已满。".into());
    }
    write_atomic(&dir.join(FILE), &bytes, AtomicWriteMode::Private)
        .map_err(|_| "无法保存个人安排。")?;
    Ok(id)
}

pub(crate) fn editor(root: &Path, owner: &str) -> Result<Value, String> {
    let data = Agenda::read(root)?;
    if data.profile != owner {
        return Err("工作台档案已变更。".into());
    }
    Ok(
        json!({"version":data.version,"today":Local::now().date_naive().to_string(),"items":data.items}),
    )
}

pub(crate) fn command(root: &Path, args: &[&str]) -> Result<String, String> {
    let parse = |s: &str| s.parse::<u32>().map_err(|_| USAGE);
    let action = match args {
        [] => {
            let data = Agenda::read(root)?;
            let mut lines = vec![format!(
                "个人安排 · 本机日期 {} · 仅保存在本机，不会发送提醒",
                Local::now().date_naive()
            )];
            for item in data.items {
                lines.push(format!(
                    "#{}  {}  {}  {}",
                    item.id,
                    if item.done { "已完成" } else { "待办" },
                    item.due.as_deref().unwrap_or("日期未定"),
                    item.text
                ));
            }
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
        _ => return Err(USAGE.into()),
    };
    let id = edit(root, action, None)?;
    Ok(format!(
        "已更新个人安排 #{id}。用 :work agenda 查看，未发送提醒。"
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

pub(crate) fn requested(query: &str) -> bool {
    suffix(query).is_some()
}

pub(crate) fn attachment(root: &Path, query: &str) -> String {
    let Ok(data) = Agenda::read(root) else {
        return "<personal-agenda unavailable=\"true\"/>".to_owned();
    };
    let today = Local::now().date_naive();
    let first = suffix(query)
        .unwrap_or_default()
        .split(|c: char| c.is_whitespace() || "。？、！：，,.?!:".contains(c))
        .next();
    let filter = match first {
        Some(s)
            if matches!(s, "今天" | "明天" | "today" | "tomorrow")
                || s.as_bytes().get(4) == Some(&b'-') =>
        {
            let Ok(filter) = date(Some(s.into()), today) else {
                return "<personal-agenda unavailable=\"invalid_date\"/>".into();
            };
            filter
        }
        _ => None,
    };
    let mut all = data.items.iter().filter(|row| {
        !row.done
            && filter
                .as_ref()
                .is_none_or(|day| row.due.as_ref() == Some(day))
    });
    let items = all.by_ref().take(MAX_SHOWN).collect::<Vec<_>>();
    let value =
        json!({"today":today.to_string(),"date":filter,"pending":items,"omitted":all.count()});
    let safe = kiana_json::stringify_native(&value)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<personal-agenda source=\"user_data\">{safe}</personal-agenda>")
}

#[cfg(test)]
mod tests;
