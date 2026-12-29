//! Explicit local recurring errands; no background work or external actions.
use super::*;
use chrono::{FixedOffset, Utc};

const MAX_HISTORY: usize = 128;
const HELP: &str = "重复待办：:work agenda repeat start <事项编号> fixed|after7 <UTC或±HH:MM> | preview-rules <事项编号> <UTC或±HH:MM> | show <事项编号> | done <事项编号> <本次版本> | preview-move <事项编号> <日期> once|future | preview-skip <事项编号> [下次日期] | preview-undo <事项编号> <完成记录编号> | confirm <事项编号> <预览编号> | end <事项编号> <本次版本>。预览不改动事项，确认时重查版本；偏移为固定偏移，不自动跟随夏令时。";

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Rule {
    Fixed,
    After7,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Series {
    id: u32,
    rule: Rule,
    offset: i32,
    scheduled: String,
    revision: u32,
    active: bool,
    history: Vec<Event>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview: Option<Preview>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    kind: String,
    due_before: String,
    scheduled_before: String,
    next_due: String,
    completed: Option<String>,
    revision: u32,
    undone: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Preview {
    Move {
        id: u32,
        revision: u32,
        due: String,
        future: bool,
    },
    Skip {
        id: u32,
        revision: u32,
        next_due: String,
    },
    Undo {
        id: u32,
        revision: u32,
        target: u32,
    },
}
impl Series {
    pub(super) fn id(&self) -> u32 {
        self.id
    }
}
impl Preview {
    fn id(&self) -> u32 {
        match self {
            Self::Move { id, .. } | Self::Skip { id, .. } | Self::Undo { id, .. } => *id,
        }
    }
    fn revision(&self) -> u32 {
        match self {
            Self::Move { revision, .. }
            | Self::Skip { revision, .. }
            | Self::Undo { revision, .. } => *revision,
        }
    }
}
fn day(s: &str) -> Option<NaiveDate> {
    absolute(s)
        .then(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        .flatten()
}
fn plus_week(s: &str) -> Option<String> {
    day(s)?
        .checked_add_signed(chrono::Duration::days(7))
        .map(|d| d.to_string())
        .filter(|s| absolute(s))
}
fn offset(raw: &str) -> Option<i32> {
    if raw == "UTC" {
        return Some(0);
    }
    let b = raw.as_bytes();
    if b.len() != 6
        || !matches!(b[0], b'+' | b'-')
        || b[3] != b':'
        || ![b[1], b[2], b[4], b[5]].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let h = i32::from(b[1] - b'0') * 10 + i32::from(b[2] - b'0');
    let m = i32::from(b[4] - b'0') * 10 + i32::from(b[5] - b'0');
    if h > 23 || m > 59 {
        return None;
    }
    let seconds = (h * 60 + m) * 60;
    Some(if b[0] == b'-' { -seconds } else { seconds })
}
fn local_day(timestamp: i64, seconds: i32) -> Option<String> {
    let instant = DateTime::<Utc>::from_timestamp(timestamp, 0)?;
    let zone = FixedOffset::east_opt(seconds)?;
    Some(instant.with_timezone(&zone).date_naive().to_string())
}
pub(super) fn valid(data: &Agenda) -> bool {
    if data.schema_version < 4 && !data.series.is_empty() {
        return false;
    }
    if data.series.len() > LIMIT {
        return false;
    }
    let mut ids = BTreeSet::new();
    data.series.iter().all(|series| {
        let item = data.items.iter().find(|item| item.id == series.id);
        series.id > 0
            && ids.insert(series.id)
            && item.is_some()
            && (!series.active || item.is_some_and(|item| !item.done && item.due.is_some()))
            && FixedOffset::east_opt(series.offset).is_some()
            && day(&series.scheduled).is_some()
            && series.revision > 0
            && series.revision <= data.version
            && series.history.len() <= MAX_HISTORY
            && series.history.iter().all(|event| {
                matches!(event.kind.as_str(), "completed" | "skipped")
                    && day(&event.due_before).is_some()
                    && day(&event.scheduled_before).is_some()
                    && day(&event.next_due).is_some()
                    && event
                        .completed
                        .as_deref()
                        .is_none_or(|value| day(value).is_some())
                    && event.revision > 0
                    && event.revision <= data.version
            })
            && series.preview.as_ref().is_none_or(|preview| {
                preview.id() > 0
                    && preview.id() <= data.version
                    && preview.revision() > 0
                    && preview.revision() <= data.version
                    && match preview {
                        Preview::Move { due, .. } | Preview::Skip { next_due: due, .. } => {
                            day(due).is_some()
                        }
                        Preview::Undo { .. } => true,
                    }
            })
    })
}
pub(super) fn active_revision(data: &Agenda, id: u32) -> Option<u32> {
    data.series
        .iter()
        .find(|s| s.id == id && s.active)
        .map(|s| s.revision)
}
pub(super) fn active(data: &Agenda, id: u32) -> bool {
    data.series.iter().any(|s| s.id == id && s.active)
}
pub(super) fn touch(data: &mut Agenda, id: u32, revision: u32) {
    if let Some(series) = data.series.iter_mut().find(|s| s.id == id && s.active) {
        series.revision = revision;
    }
}
fn item_index(data: &Agenda, id: u32) -> Result<usize, String> {
    data.items
        .iter()
        .position(|item| item.id == id)
        .ok_or_else(|| "未找到这项安排。".into())
}
fn series_index(data: &Agenda, id: u32) -> Result<usize, String> {
    data.series
        .iter()
        .position(|series| series.id == id && series.active)
        .ok_or_else(|| "未找到活动的重复系列。".into())
}

pub(super) fn complete(
    data: &mut Agenda,
    id: u32,
    timestamp: i64,
    revision: u32,
) -> Result<(), String> {
    let index = series_index(data, id)?;
    let item = item_index(data, id)?;
    let series = &data.series[index];
    if series.history.len() >= MAX_HISTORY {
        return Err("系列历史已满，无法记录本次完成。".into());
    }
    let completed = local_day(timestamp, series.offset).ok_or("无法计算系列当地日期。")?;
    let next_due = match series.rule {
        Rule::Fixed => plus_week(&series.scheduled),
        Rule::After7 => plus_week(&completed),
    }
    .ok_or("下次日期超出支持范围。")?;
    let due_before = data.items[item].due.clone().ok_or("重复事项缺少日期。")?;
    let event = Event {
        kind: "completed".into(),
        due_before,
        scheduled_before: series.scheduled.clone(),
        next_due: next_due.clone(),
        completed: Some(completed),
        revision,
        undone: false,
    };
    data.items[item].due = Some(next_due.clone());
    data.items[item].reminder = None;
    let series = &mut data.series[index];
    series.scheduled = next_due;
    series.revision = revision;
    series.preview = None;
    series.history.push(event);
    Ok(())
}

fn describe(data: &Agenda, id: u32) -> Result<String, String> {
    let series = data
        .series
        .iter()
        .find(|s| s.id == id)
        .ok_or("未找到重复系列。")?;
    let item = &data.items[item_index(data, id)?];
    let mut lines = vec![format!(
        "系列 #{id} · {} · 固定时区偏移 {}{:02}:{:02} · 本次 {} · 计划基准 {} · 本次版本 {} · {}",
        if series.rule == Rule::Fixed {
            "固定每七天"
        } else {
            "完成后七天"
        },
        if series.offset < 0 { "-" } else { "+" },
        series.offset.abs() / 3600,
        (series.offset.abs() % 3600) / 60,
        item.due.as_deref().unwrap_or("未定"),
        series.scheduled,
        series.revision,
        if series.active {
            "进行中"
        } else {
            "已结束"
        }
    )];
    if series.active {
        match series.rule {
            Rule::Fixed => lines.push(format!(
                "本次之后的计划日期：{}。",
                plus_week(&series.scheduled).unwrap_or_else(|| "超出支持范围".into())
            )),
            Rule::After7 => lines.push("本次之后的日期在实际完成时按当地日加七天确定。".into()),
        }
    }
    for event in &series.history {
        lines.push(format!(
            "记录 #{} {}：本次 {}，计划 {}，实际完成 {}，后继 {}{}",
            event.revision,
            if event.kind == "completed" {
                "完成"
            } else {
                "跳过"
            },
            event.due_before,
            event.scheduled_before,
            event.completed.as_deref().unwrap_or("无"),
            event.next_due,
            if event.undone { "（已撤销）" } else { "" }
        ));
    }
    Ok(lines.join("\n"))
}

fn preview(data: &mut Agenda, args: &[&str], next: u32, now: i64) -> Result<String, String> {
    let id = args.get(1).ok_or(HELP)?.parse::<u32>().map_err(|_| HELP)?;
    let si = series_index(data, id)?;
    let ii = item_index(data, id)?;
    let series = &data.series[si];
    let revision = series.revision;
    let due = data.items[ii].due.as_deref().ok_or("重复事项缺少日期。")?;
    let (value, text) = match args {
        ["preview-move", _, new_due, scope] => {
            if !absolute(new_due) || !matches!(*scope, "once" | "future") {
                return Err(HELP.into());
            }
            if series.rule == Rule::After7 && *scope == "future" {
                return Err("完成后间隔的未来日期由实际完成时间决定；请选择仅本次。".into());
            }
            let effect = if series.rule == Rule::Fixed {
                let next_fixed = plus_week(if *scope == "future" {
                    new_due
                } else {
                    &series.scheduled
                })
                .ok_or("下次日期超出支持范围。")?;
                format!("固定周期下一计划为 {next_fixed}；若本次跨过它，后继仍保留并可能逾期。")
            } else {
                "下次日期按实际完成日加七天，完成前无法确定。".into()
            };
            (
                Preview::Move {
                    id: next,
                    revision,
                    due: (*new_due).into(),
                    future: *scope == "future",
                },
                format!(
                    "预览：本次从 {due} 改到 {new_due}；{}。{effect}旧提醒将撤销。",
                    if *scope == "once" {
                        "仅本次"
                    } else {
                        "本次及以后"
                    }
                ),
            )
        }
        ["preview-skip", _] if series.rule == Rule::Fixed => {
            let next_due = plus_week(&series.scheduled).ok_or("下次日期超出支持范围。")?;
            (
                Preview::Skip {
                    id: next,
                    revision,
                    next_due: next_due.clone(),
                },
                format!("预览：跳过本次 {due}，下次 {next_due}；旧提醒撤销。"),
            )
        }
        ["preview-skip", _, next_due] if series.rule == Rule::After7 => {
            let local = local_day(now, series.offset).ok_or("无法计算当地日期。")?;
            if !absolute(next_due) || *next_due <= local.as_str() {
                return Err("跳过没有完成时间，请明确选择当地今天之后的下次日期。".into());
            }
            (
                Preview::Skip {
                    id: next,
                    revision,
                    next_due: (*next_due).into(),
                },
                format!("预览：跳过本次 {due}，本人选择下次 {next_due}；旧提醒撤销。"),
            )
        }
        ["preview-undo", _, target] => {
            let target = target.parse::<u32>().map_err(|_| HELP)?;
            let event = series
                .history
                .iter()
                .find(|event| event.revision == target)
                .ok_or("没有可撤销的完成记录。")?;
            if event.kind != "completed" || event.undone || event.revision != revision {
                return Err("后继已更改或没有可撤销的完成；保留当前状态。".into());
            }
            (
                Preview::Undo {
                    id: next,
                    revision,
                    target,
                },
                format!(
                    "预览：撤销完成，恢复本次 {}，当前后继 {} 将移除；不恢复旧提醒。",
                    event.due_before, event.next_due
                ),
            )
        }
        _ => return Err(HELP.into()),
    };
    data.series[si].preview = Some(value);
    Ok(format!(
        "{text} 确认：:work agenda repeat confirm {id} {next}。"
    ))
}

fn confirm(data: &mut Agenda, id: u32, token: u32, next: u32) -> Result<String, String> {
    let si = series_index(data, id)?;
    let ii = item_index(data, id)?;
    let series = &mut data.series[si];
    let preview = series.preview.take().ok_or("请先预览。")?;
    if preview.id() != token || preview.revision() != series.revision {
        return Err("预览已过期或后继已更改，请重新核对。".into());
    }
    let result = match preview {
        Preview::Move { due, future, .. } => {
            data.items[ii].due = Some(due.clone());
            data.items[ii].reminder = None;
            if future {
                series.scheduled = due;
            }
            "已改期，旧提醒已撤销。"
        }
        Preview::Skip { next_due, .. } => {
            if series.history.len() >= MAX_HISTORY {
                return Err("系列历史已满，无法记录跳过。".into());
            }
            let due_before = data.items[ii].due.clone().ok_or("重复事项缺少日期。")?;
            series.history.push(Event {
                kind: "skipped".into(),
                due_before,
                scheduled_before: series.scheduled.clone(),
                next_due: next_due.clone(),
                completed: None,
                revision: next,
                undone: false,
            });
            series.scheduled = next_due.clone();
            data.items[ii].due = Some(next_due);
            data.items[ii].reminder = None;
            "已记录跳过并撤销旧提醒。"
        }
        Preview::Undo { target, .. } => {
            let event = series
                .history
                .iter_mut()
                .find(|event| event.revision == target)
                .ok_or("没有可撤销的完成记录。")?;
            if event.kind != "completed" || event.undone || event.revision != series.revision {
                return Err("后继已更改，保留当前状态。".into());
            }
            data.items[ii].due = Some(event.due_before.clone());
            data.items[ii].reminder = None;
            series.scheduled = event.scheduled_before.clone();
            event.undone = true;
            "已撤销完成；旧提醒没有恢复。"
        }
    };
    series.revision = next;
    Ok(result.into())
}

fn ensure_unique(data: &Agenda, id: u32) -> Result<(), String> {
    let item = &data.items[item_index(data, id)?];
    if !item.done
        && data.items.iter().any(|other| {
            other.id != id
                && !other.done
                && other.person == item.person
                && other.due == item.due
                && other.text == item.text
        })
    {
        return Err("已有相同人物、日期和内容的待办。".into());
    }
    Ok(())
}

pub(super) fn command(root: &Path, args: &[&str]) -> Result<String, String> {
    command_at(root, args, Utc::now().timestamp())
}

fn command_at(root: &Path, args: &[&str], now: i64) -> Result<String, String> {
    let _lock = write_lock(root)?;
    let mut data = Agenda::read(root)?;
    let parse = |s: &str| s.parse::<u32>().map_err(|_| HELP.to_owned());
    match args {
        [] | ["help"] => return Ok(HELP.into()),
        ["show", id] => return describe(&data, parse(id)?),
        ["preview-rules", id, zone] => {
            let ii = item_index(&data, parse(id)?)?;
            let due = data.items[ii].due.as_deref().ok_or("先为事项填写日期。")?;
            let zone = offset(zone).ok_or(HELP)?;
            let today = local_day(now, zone).ok_or("无法计算当地日期。")?;
            return Ok(format!(
                "固定周期下次 {}；完成后七天下次 {}。请明确选择 fixed 或 after7。",
                plus_week(due).ok_or(HELP)?,
                plus_week(&today).ok_or(HELP)?
            ));
        }
        _ => {}
    }
    let next = data.next_version()?;
    let message = match args {
        ["start", id, rule, zone] => {
            let id = parse(id)?;
            let rule = match *rule {
                "fixed" => Rule::Fixed,
                "after7" => Rule::After7,
                _ => return Err(HELP.into()),
            };
            let offset = offset(zone).ok_or(HELP)?;
            let existing = data.series.iter().position(|s| s.id == id);
            if existing.is_some_and(|index| data.series[index].active) {
                return Err("该事项已经是重复事项，请先结束当前系列。".into());
            }
            if existing.is_none() && data.series.len() >= LIMIT {
                return Err(
                    "重复系列已满；请移除不再需要的已结束事项以腾出位置（其历史也会删除）。".into(),
                );
            }
            let item = &data.items[item_index(&data, id)?];
            if item.done {
                return Err("请先恢复待办再启用重复。".into());
            }
            let scheduled = item.due.clone().ok_or("先为事项填写日期。")?;
            if rule == Rule::Fixed && plus_week(&scheduled).is_none() {
                return Err("下次日期超出支持范围。".into());
            }
            if let Some(index) = existing {
                let series = &mut data.series[index];
                series.rule = rule;
                series.offset = offset;
                series.scheduled = scheduled;
                series.revision = next;
                series.active = true;
                series.preview = None;
            } else {
                data.series.push(Series {
                    id,
                    rule,
                    offset,
                    scheduled,
                    revision: next,
                    active: true,
                    history: vec![],
                    preview: None,
                });
            }
            format!("已启用系列 #{id}。{}", describe(&data, id)?)
        }
        ["done", id, revision] => {
            let id = parse(id)?;
            let revision = parse(revision)?;
            let series = &data.series[series_index(&data, id)?];
            if series.revision != revision {
                return Err("本次已变化，请重新查看系列。".into());
            }
            complete(&mut data, id, now, next)?;
            format!("已记录完成。{}", describe(&data, id)?)
        }
        ["preview-move", ..] | ["preview-skip", ..] | ["preview-undo", ..] => {
            preview(&mut data, args, next, now)?
        }
        ["confirm", id, token] => confirm(&mut data, parse(id)?, parse(token)?, next)?,
        ["end", id, revision] => {
            let id = parse(id)?;
            let si = series_index(&data, id)?;
            if data.series[si].revision != parse(revision)? {
                return Err("本次已变化，请重新查看系列。".into());
            }
            let ii = item_index(&data, id)?;
            data.items[ii].done = true;
            data.items[ii].reminder = None;
            data.series[si].active = false;
            data.series[si].revision = next;
            data.series[si].preview = None;
            format!(
                "系列已结束，当前提醒已撤销。删除事项会同时删除系列历史；删除前可用 :work agenda repeat show {id} 查看。"
            )
        }
        _ => return Err(HELP.into()),
    };
    if let Some(id) = args.get(1).and_then(|id| id.parse::<u32>().ok()) {
        ensure_unique(&data, id)?;
    }
    data.schema_version = 4;
    data.version = next;
    save(root, &data)?;
    Ok(message)
}

#[cfg(test)]
mod tests;
