//! Local, explicitly supplied capacity inputs. No scheduling or external actions.
use super::*;
use chrono::{DateTime, Utc};

const FILE: &str = "personal-agenda-capacity.json";
const USAGE: &str = "用法 :work agenda capacity show | estimate <容量版本> <待办版本> <事项编号> <分钟> <截止RFC3339> split|continuous|machine | window <版本> <起始RFC3339> <结束RFC3339> | windows-clear <版本> | clear <版本>。版本见 show；时间格式为 YYYY-MM-DDTHH:MM:00Z 或 YYYY-MM-DDTHH:MM:00+08:00，须带时区。";
const MAX_WINDOWS: usize = 128;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    schema_version: u32,
    profile: String,
    version: u32,
    estimates: Vec<Estimate>,
    windows: Vec<Window>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Estimate {
    id: u32,
    minutes: u32,
    deadline: String,
    kind: Kind,
    text_hash: String,
    due: Option<String>,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Split,
    Continuous,
    Machine,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    start: String,
    end: String,
}

fn instant(s: &str) -> Option<i64> {
    if !matches!(s.len(), 20 | 25) || !absolute(s.get(..10)?) {
        return None;
    }
    let value = DateTime::parse_from_rfc3339(s).ok()?;
    (value.timestamp() % 60 == 0 && value.timestamp_subsec_nanos() == 0)
        .then_some(value.timestamp())
}
impl Plan {
    fn read(root: &Path, profile: &str) -> Result<Self, String> {
        let plan: Self = match private_bytes(&directory(root).join(FILE), BYTES) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "容量资料损坏。")?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self {
                schema_version: 1,
                profile: profile.into(),
                version: 0,
                estimates: vec![],
                windows: vec![],
            },
            Err(_) => return Err("无法读取容量资料。".into()),
        };
        let mut ids = BTreeSet::new();
        if plan.schema_version != 1
            || plan.profile != profile
            || plan.estimates.len() > LIMIT
            || plan.windows.len() > MAX_WINDOWS
            || plan.estimates.iter().any(|e| {
                e.id == 0
                    || e.minutes == 0
                    || e.minutes > 525_600
                    || instant(&e.deadline).is_none()
                    || e.text_hash.len() != 64
                    || !e.text_hash.bytes().all(|b| b.is_ascii_hexdigit())
                    || e.due.as_deref().is_some_and(|d| !absolute(d))
                    || !ids.insert(e.id)
            })
            || plan
                .windows
                .iter()
                .any(|w| match (instant(&w.start), instant(&w.end)) {
                    (Some(a), Some(b)) => a >= b,
                    _ => true,
                })
        {
            return Err("容量资料与档案不符或数据有误。".into());
        }
        Ok(plan)
    }
    fn save(&self, root: &Path) -> Result<(), String> {
        let bytes = private_json(self).map_err(|_| "无法保存容量资料。")?;
        if bytes.len() as u64 > BYTES {
            return Err("容量资料已满。".into());
        }
        write_atomic(
            &directory(root).join(FILE),
            &bytes,
            AtomicWriteMode::Private,
        )
        .map_err(|_| "无法保存容量资料。".into())
    }
}

fn merged_windows(plan: &Plan, now: i64) -> Vec<(i64, i64)> {
    let mut windows: Vec<(i64, i64)> = plan
        .windows
        .iter()
        .filter_map(|w| Some((instant(&w.start)?.max(now), instant(&w.end)?)))
        .filter(|(a, b)| a < b)
        .collect();
    windows.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (start, end) in windows {
        if let Some(last) = merged.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        merged.push((start, end));
    }
    merged
}

fn append_window_details(
    lines: &mut Vec<String>,
    merged: &[(i64, i64)],
    deadline: i64,
    deadline_text: &str,
    window_details: &mut usize,
    omitted_windows: &mut usize,
) {
    for (start, end) in merged {
        let end = (*end).min(deadline);
        if *start >= end {
            continue;
        }
        if *window_details >= 8 {
            *omitted_windows += 1;
            continue;
        }
        *window_details += 1;
        let format = |t| {
            DateTime::<Utc>::from_timestamp(t, 0)
                .map(|d| d.to_rfc3339())
                .unwrap_or_default()
        };
        lines.push(format!(
            "截至 {} 计入空档 {} 至 {}（UTC）",
            deadline_text,
            format(*start),
            format(end)
        ));
    }
}

fn report(data: &Agenda, plan: &Plan, now: i64) -> String {
    let merged = merged_windows(plan, now);
    let mut known = Vec::new();
    let mut missing = Vec::new();
    let mut lines = vec![format!(
        "容量检查 · 版本 {} · 待办版本 {} · 截至 {}",
        plan.version,
        data.version,
        DateTime::<Utc>::from_timestamp(now, 0)
            .map(|t| t.to_rfc3339())
            .unwrap_or_default()
    )];
    for item in data.items.iter().filter(|i| !i.done) {
        let mut label: String = item.text.chars().take(64).collect();
        if item.text.chars().count() > 64 {
            label.push('…');
        }
        match plan.estimates.iter().find(|e| e.id == item.id) {
            None => missing.push(item.id),
            Some(e)
                if e.text_hash != crate::subagent::result::sha256_hex(item.text.as_bytes())
                    || e.due != item.due =>
            {
                missing.push(item.id);
                lines.push(format!("#{} 已变更，原估时须重新确认。", item.id));
            }
            Some(e) if e.kind == Kind::Machine => lines.push(format!(
                "#{} {}：机器任务 {} 分钟，未计入本人的容量；未核实机器可用性。",
                item.id, label, e.minutes
            )),
            Some(e) => {
                if let (Some(due), Ok(deadline)) =
                    (&item.due, DateTime::parse_from_rfc3339(&e.deadline))
                {
                    if due != &deadline.date_naive().to_string() {
                        lines.push(format!("#{} 的截止日期与待办日期不一致，请核对。", item.id));
                    }
                }
                lines.push(format!(
                    "#{} {}：{} 分钟，截止 {}{}",
                    item.id,
                    label,
                    e.minutes,
                    e.deadline,
                    if e.kind == Kind::Continuous {
                        "，要求连续"
                    } else {
                        "，可拆分"
                    }
                ));
                known.push((instant(&e.deadline).unwrap_or(0), e));
            }
        }
    }
    known.sort_by_key(|(deadline, _)| *deadline);
    let mut required = 0_i64;
    let mut largest_gap = 0_i64;
    let mut window_details = 0_usize;
    let mut omitted_windows = 0_usize;
    for (deadline, estimate) in known {
        required += i64::from(estimate.minutes);
        let available: i64 = merged
            .iter()
            .map(|(a, b)| (b.min(&deadline) - a).max(0) / 60)
            .sum();
        let gap = (required - available).max(0);
        largest_gap = largest_gap.max(gap);
        lines.push(format!(
            "截至 {}：累计需 {} 分钟，已合并空档 {} 分钟，缺 {} 分钟。",
            estimate.deadline, required, available, gap
        ));
        append_window_details(
            &mut lines,
            &merged,
            deadline,
            &estimate.deadline,
            &mut window_details,
            &mut omitted_windows,
        );
        if estimate.kind == Kind::Continuous {
            lines.push("连续任务未做连续排程验证，不能据此保证来得及。".into());
        }
    }
    if omitted_windows > 0 {
        lines.push(format!(
            "省略 {} 条按截止截断的空档明细；所有空档仍参与计算。",
            omitted_windows
        ));
    }
    if !missing.is_empty() {
        lines.push(format!(
            "未估时或未给截止：{:?}；结果仅涵盖已知部分。",
            missing
        ));
    }
    if plan.windows.is_empty() {
        lines.push("尚未提供可用时段；不能推断其他空档。".into());
    }
    lines.push(format!(
        "已知本人任务最大累计缺口 {} 分钟。仅供预警，不保证能完成；不自动改期、派工或发消息。",
        largest_gap
    ));
    lines.push(
        "范围是全部未完成待办，不限本周；未登记的新任务未计入，须先明确其时长和截止才能评估。"
            .into(),
    );
    lines.push(USAGE.into());
    lines.join("\n")
}

pub(super) fn attachment(root: &Path) -> String {
    let result = (|| {
        let _lock = write_lock(root)?;
        let data = Agenda::read(root)?;
        let plan = Plan::read(root, &data.profile)?;
        Ok::<_, String>(report(
            &data,
            &plan,
            (Utc::now().timestamp() + 59).div_euclid(60) * 60,
        ))
    })();
    match result {
        Ok(value) => {
            let safe = kiana_json::stringify_native(&json!({"report": value}))
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            format!(
                "<personal-agenda-capacity source=\"user_data\">{safe}</personal-agenda-capacity>"
            )
        }
        Err(_) => "<personal-agenda-capacity unavailable=\"true\"/>".into(),
    }
}

pub(super) fn command(root: &Path, args: &[&str]) -> Result<String, String> {
    let _lock = write_lock(root)?;
    let data = Agenda::read(root)?;
    let mut plan = Plan::read(root, &data.profile)?;
    if args == ["show"] || args.is_empty() {
        return Ok(report(
            &data,
            &plan,
            (Utc::now().timestamp() + 59).div_euclid(60) * 60,
        ));
    }
    let (op, version, rest) = match args {
        [op, version, rest @ ..] => (*op, version.parse::<u32>().map_err(|_| USAGE)?, rest),
        _ => return Err(USAGE.into()),
    };
    if version != plan.version {
        return Err("容量资料已更新，请重新读取。".into());
    }
    match (op, rest) {
        ("estimate", [agenda_version, id, minutes, deadline, kind]) => {
            if agenda_version.parse::<u32>().map_err(|_| USAGE)? != data.version {
                return Err("待办已更新，请重新读取。".into());
            }
            let id = id.parse::<u32>().map_err(|_| USAGE)?;
            let minutes = minutes.parse::<u32>().map_err(|_| USAGE)?;
            let item = data
                .items
                .iter()
                .find(|i| i.id == id && !i.done)
                .ok_or(USAGE)?;
            if minutes == 0 || minutes > 525_600 || instant(deadline).is_none() {
                return Err(USAGE.into());
            }
            let kind = match *kind {
                "split" => Kind::Split,
                "continuous" => Kind::Continuous,
                "machine" => Kind::Machine,
                _ => return Err(USAGE.into()),
            };
            plan.estimates
                .retain(|e| e.id != id && data.items.iter().any(|item| item.id == e.id));
            plan.estimates.push(Estimate {
                id,
                minutes,
                deadline: (*deadline).into(),
                kind,
                text_hash: crate::subagent::result::sha256_hex(item.text.as_bytes()),
                due: item.due.clone(),
            });
        }
        ("window", [start, end]) => {
            let (a, b) = (instant(start).ok_or(USAGE)?, instant(end).ok_or(USAGE)?);
            if a >= b || plan.windows.len() >= MAX_WINDOWS {
                return Err(USAGE.into());
            }
            plan.windows.push(Window {
                start: (*start).into(),
                end: (*end).into(),
            });
        }
        ("windows-clear", []) => {
            plan.windows.clear();
        }
        ("clear", []) => {
            plan.estimates.clear();
            plan.windows.clear();
        }
        _ => return Err(USAGE.into()),
    }
    plan.version = plan
        .version
        .checked_add(1)
        .ok_or("容量资料版本已达上限。")?;
    plan.save(root)?;
    Ok(format!(
        "已保存容量资料，版本 {}。用 :work agenda capacity show 核查。",
        plan.version
    ))
}

#[cfg(test)]
mod tests;
