use super::check::{
    add_at, add_at_mode, cancel_at, check_at, poll_at, reschedule_at, set_prefer_at,
};
use super::display::{format_notice, format_report};
use super::*;

fn add_confirmation(wait: &ReplyWait) -> String {
    let mut text = format!(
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
    );
    if wait.mode == ReplyMode::Human {
        text.push_str(&format!(
            " 等待人工回复；来源须显式标注 reply_kind=human 或 automatic，缺失则为未知。{}。",
            human::source_capability(wait)
        ));
    }
    text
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
            mode @ ("add" | "add-human"),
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
            let wait = if *mode == "add-human" {
                add_at_mode(root, input, now, ReplyMode::Human)?
            } else {
                add_at(root, input, now)?
            };
            Ok(add_confirmation(&wait))
        }
        ["confirm", id] => human::confirm(root, parse_id(id)?, now),
        ["goal", "add", id, text @ ..] if !text.is_empty() => {
            goals::add(root, parse_id(id)?, &text.join(" "))
        }
        ["goal", mode @ ("done" | "reopen"), id, item] => {
            goals::set(root, parse_id(id)?, parse_id(item)?, *mode == "done", now)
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
