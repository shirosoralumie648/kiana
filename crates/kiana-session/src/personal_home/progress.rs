//! One projection for the F2 view and the owner web desk. These rows carry
//! display facts only. Opening a row is never an instruction to claim work.

use super::team::{Board, Phase, Status};
use chrono::{DateTime, Local};
use serde::Serialize;
use serde_json::Value;

const WEEK: u64 = 7 * 86_400_000;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Action,
    Working,
    Delivered,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Self::Action => "需要你",
            Self::Working => "在做",
            Self::Delivered => "已交付",
        }
    }
}

#[derive(PartialEq, Eq, Serialize)]
pub struct Item {
    pub group: Group,
    pub id: String,
    pub project: bool,
    pub title: String,
    pub detail: String,
    pub at: u64,
}

#[derive(Default, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub items: Vec<Item>,
    pub action: usize,
    pub working: usize,
    pub today: usize,
}

fn local(at: u64) -> Option<DateTime<Local>> {
    DateTime::from_timestamp_millis(i64::try_from(at).ok()?).map(|d| d.with_timezone(&Local))
}

pub fn time(at: u64) -> String {
    local(at)
        .map(|d| d.format("%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn details(mut text: String, start: Option<u64>, tokens: Option<u64>) -> String {
    if let Some(at) = start {
        text.push_str(&format!(" · {} 开始", time(at)));
    }
    if let Some(n) = tokens {
        text.push_str(&format!(" · 已用 {n} token"));
    }
    text
}

pub fn usage(row: &Value) -> Option<u64> {
    let p = &row["receipt"]["progress"];
    [p["leadTokens"].as_u64(), p["workerTokens"].as_u64()]
        .into_iter()
        .flatten()
        .reduce(u64::saturating_add)
}

/// Local desk caption only. This is independent of the Worker verdict.
pub fn tool_progress_caption(report: &Value) -> Option<String> {
    let status = match report["status"].as_str()? {
        "starting" => "由工具报告 · 准备中",
        "running" => "由工具报告 · 运行中",
        "finalizing" => "由工具报告 · 收尾中，等待结果",
        "settling" => "本次工具调用已结束，等待 Work 结果",
        "inconsistent" => "工具回报不一致，当前进度未知",
        "stale" => "工具回报已过期，当前进度未知",
        "unknown" => "运行中，进度未知",
        _ => return None,
    };
    let mut text = status.to_owned();
    if let Some((current, total)) = report["current"].as_u64().zip(report["total"].as_u64()) {
        text.push_str(&format!(" · {current}/{total}"));
    }
    if let Some(at) = report["updatedAtMs"].as_u64().and_then(local) {
        text.push_str(&format!(" · 最近更新 {}", at.format("%m-%d %H:%M:%S")));
    }
    Some(text)
}

fn project(t: &Value) -> Option<Item> {
    let status = t["state"].as_str()?;
    let activity = &t["activity"];
    let report = activity["reports"]
        .as_array()
        .and_then(|rs| rs.iter().find(|r| r["state"] == status));
    let at = report
        .and_then(|r| r["atMs"].as_u64())
        .or_else(|| t["updatedAtMs"].as_u64())?;
    let mut state = t["delivery"].as_str()?.to_owned();
    let group = match status {
        "cancelled" => return None,
        // Only the ledger knows whether a manual receipt records who accepted it.
        // Keep its delivery text verbatim, including any warning on older records.
        "accepted" | "accepted_manual" => Group::Delivered,
        "needs_review" | "failed" if report.is_some_and(|r| r["read"] == true) => return None,
        "needs_review" | "failed" => Group::Action,
        "queued" if t["outdated"] == true => Group::Action,
        "queued" if t["waitingFor"].as_array().is_some_and(|a| !a.is_empty()) => {
            state = "等待前置验收".into();
            Group::Working
        }
        "queued"
            if activity["confirmRequested"] == true
                || t["after"].as_array().is_some_and(|a| !a.is_empty()) =>
        {
            state = if activity["confirmRequested"] == true {
                "待接单 · 未启动请重新核对"
            } else {
                "前置已通过 · 可以开始"
            }
            .into();
            Group::Action
        }
        "running" => {
            if let Some(progress) = tool_progress_caption(&t["toolProgress"]) {
                state = progress;
            }
            Group::Working
        }
        "queued" => Group::Working,
        _ => return None,
    };
    Some(Item {
        group,
        at,
        project: true,
        id: t["id"].as_str()?.into(),
        title: format!("{} · {}", t["project"].as_str()?, t["objective"].as_str()?),
        detail: details(state, activity["startedAtMs"].as_u64(), usage(t)),
    })
}

pub fn overview(board: &Board, portfolio: &Value) -> Progress {
    let now = super::timestamp();
    let rows = portfolio["tickets"].as_array().into_iter().flatten();
    let mut items: Vec<_> = rows.filter_map(project).collect();
    for r in &board.runs {
        let (group, label) = match r.status() {
            Status::Cancelled => continue,
            Status::Completed => (Group::Delivered, "已完成"),
            Status::Failed => (Group::Action, "需处理"),
            Status::Paused => (Group::Action, "已暂停"),
            _ if r
                .stages
                .iter()
                .any(|s| matches!(s.phase, Phase::Review | Phase::Failed)) =>
            {
                (Group::Action, "待确认")
            }
            Status::Waiting => (Group::Working, "等待项目"),
            Status::Running => (Group::Working, "进行中"),
        };
        let started = r.stages.iter().filter_map(|s| s.started).min();
        let tokens = r
            .stages
            .iter()
            .flat_map(|s| s.deliveries.iter())
            .map(|d| d.tokens)
            .reduce(u64::saturating_add);
        items.push(Item {
            group,
            at: r.updated,
            project: false,
            id: r.id.clone(),
            title: format!("{} · {}", r.team_name, r.goal),
            detail: details(format!("{} · {label}", r.flow.name), started, tokens),
        });
    }
    items.retain(|i| i.group != Group::Delivered || now.saturating_sub(i.at) <= WEEK);
    items.sort_by_key(|i| (i.group, std::cmp::Reverse(i.at)));
    let today = local(now).map(|d| d.date_naive());
    Progress {
        action: items.iter().filter(|i| i.group == Group::Action).count(),
        working: items.iter().filter(|i| i.group == Group::Working).count(),
        today: items
            .iter()
            .filter(|i| i.group == Group::Delivered && local(i.at).map(|d| d.date_naive()) == today)
            .count(),
        items,
    }
}
