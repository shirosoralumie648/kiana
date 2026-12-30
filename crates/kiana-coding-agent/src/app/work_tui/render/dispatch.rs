//! User-supplied text is always wrapped through the terminal sanitizer.
//! Headings and action labels are drawn by the terminal, never by a model.
use super::*;
use crate::app::work_tui::dispatch::{Review, coverage_text, strings};
use kiana_session::personal_home::progress::time;

pub(super) fn running_lines(theme: Theme, review: &projects::Running, w: usize) -> Vec<String> {
    let view = review.view();
    let card = &view["card"];
    let project = card["project"].as_str().unwrap_or_default();
    if let Some(text) = view["runningFollowUp"].as_str() {
        let objective = card["objective"].as_str().unwrap_or_default();
        let mut lines = wrap(&format!("项目   {project}\n目标   {objective}"), w);
        lines.extend(
            wrap("仅给当前助手追加要求，不重新启动。两分钟内确认。", w)
                .into_iter()
                .map(|line| theme.ink(Peach, &line)),
        );
        lines.extend(wrap(&format!("留言\n{text}"), w));
        return lines;
    }
    vec![]
}

pub(super) fn card_lines(theme: Theme, review: Option<&Review>, w: usize) -> Vec<String> {
    let Some(review) = review else {
        return wrap("派工卡已关闭。", w);
    };
    let view = review.view();
    let card = &view["card"];
    let policy = &view["policy"];
    let project = card["project"].as_str().unwrap_or_default();
    let mut lines = vec![theme.ink(Mint, &clip(&format!("项目   {project}"), w))];
    let mut section = |heading: &str, value: &str, warning: bool| {
        lines.push(String::new());
        lines.push(theme.ink(if warning { Peach } else { Strong }, heading));
        lines.extend(
            wrap(value, w.saturating_sub(2))
                .into_iter()
                .map(|s| format!("  {s}")),
        );
    };
    if let Some(device) = card["device"].as_str() {
        section(
            "跨设备提议",
            &format!(
                "目标设备 {device}。发送后账号服务和有权读取频道的设备可见，接收设备仍须确认。"
            ),
            true,
        );
    } else if view["private"] == true {
        section(
            "用过个人记忆",
            "只将核对后的内容加入项目清单，确认不会启动执行。",
            true,
        );
    } else if card["linked"] != true {
        section(
            "尚未登记",
            &format!("先在项目目录运行 kiana work link {project}，然后重新提出要求。"),
            true,
        );
    } else if !policy.is_object() {
        let (heading, message) = unavailable_reason(&view);
        section(heading, message, true);
    } else {
        if let Some(warning) = view["permissionWarning"].as_str() {
            section("请核对项目权限", warning, true);
        }
        section("接单会话模型", &model_text(&view), false);
        let mode = policy["mode"].as_str().unwrap_or_default();
        let route = policy["engagement"].as_str().unwrap_or_default();
        let budget = policy["budget"].as_str().unwrap_or_default();
        section(
            "执行权限与预算",
            &format!(
                "{mode} · 会话上限 {budget} · 路由 {route}\n走项目 PM 时，规划和执行共享 {} token 上限。",
                policy["projectPmBudget"]
            ),
            view["permissionWarning"].is_string(),
        );
    }
    if let Some(member) = card["assignment"]["member"].as_str() {
        section(
            "团队分工",
            &format!(
                "{member} · 仅限工具 {}",
                strings(&card["assignment"]["tools"])
            ),
            true,
        );
    }
    if let Some(parent) = card["parent"].as_str() {
        section("关联原工单", parent, false);
    }
    section(
        "目标",
        card["objective"].as_str().unwrap_or_default(),
        false,
    );
    let delivery = crate::app::work_tui::dispatch::delivery_text(card);
    if !delivery.is_empty() {
        section("交付范围", &delivery, false);
    }
    if let Some(note) = card["suggestion"].as_str() {
        section("管家建议", note, false);
    }
    let checks = card["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .enumerate()
        .map(|(i, v)| format!("{}. {v}", i + 1))
        .collect::<Vec<_>>()
        .join("\n");
    section("验收条件", &checks, false);
    let opinions = opinion_text(card);
    if !opinions.is_empty() {
        section("你的意见", &opinions, false);
    }
    if card["coverage"].is_array() {
        section("要求与检查", &coverage_text(card), false);
    }
    section("前置工单", &strings(&card["after"]), false);
    if card["parallel"].is_array() {
        section(
            "本次仅入队",
            "逐项授权后才可接单。批量执行还要检查目录和工作树。",
            true,
        );
    } else if view["deferred"] == true {
        section("本次仅入队", "前置验收通过后，须在 F2 再次确认。", true);
    }
    if let Some(goal) = card["charter"]["goal"].as_str() {
        section("项目约定", goal, false);
        section("约束", &strings(&card["charter"]["constraints"]), false);
        section("禁止事项", &strings(&card["charter"]["mustNot"]), true);
    }
    lines
}

fn unavailable_reason(view: &Value) -> (&'static str, &'static str) {
    if view["modelBindingUnavailable"] == true {
        ("无法开始", "当前执行器不支持绑定所选模型，可仅入队。")
    } else if view["model"].is_null() {
        ("尚未选择模型", "请先用 /model 选择模型，再打开派工卡。")
    } else {
        (
            "本次没有可用的项目目录",
            "在项目目录重新执行 kiana work link，或用 --project-dir 指定项目。跨项目还须提供上游目录。",
        )
    }
}

fn model_text(view: &Value) -> String {
    format!(
        "{} / {}",
        view["model"]["provider"].as_str().unwrap_or_default(),
        view["model"]["id"].as_str().unwrap_or_default()
    )
}

fn opinion_text(card: &Value) -> String {
    card["opinions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|opinion| {
            let note = opinion["note"].as_str().unwrap_or_default();
            if note.is_empty() {
                format!(
                    "{} → {}",
                    opinion["before"].as_str().unwrap_or_default(),
                    opinion["after"].as_str().unwrap_or("已删除")
                )
            } else {
                note.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl Ui {
    pub(super) fn report_lines(
        &self,
        lines: &mut Vec<String>,
        w: usize,
        row: &Value,
        event: &Value,
        targets: &mut Vec<ReportTarget>,
    ) {
        let Some(id) = row["id"].as_str() else {
            return;
        };
        let at = time(event["atMs"].as_u64().unwrap_or_default());
        let project = row["project"].as_str().unwrap_or_default();
        let result = progress::status(&event["state"]);
        let label = format!("系统 · {project} · {result}   {at}");
        let goal = row["objective"].as_str().unwrap_or_default();
        lines.push(String::new());
        let first = lines.len();
        lines.push(self.theme.ink(
            if event["state"] == "accepted" {
                Mint
            } else {
                Peach
            },
            &clip(&label, w),
        ));
        lines.push(clip(goal, w));
        targets.extend((first..lines.len()).map(|i| (i, 0, w, Target::Ticket(id.to_owned(), ""))));
        let actions = match event["state"].as_str() {
            Some("accepted") => [("查看改动", "v"), ("收下", "a"), ("返工…", "r")],
            Some("failed") => [("查看日志", "v"), ("重试…", "r"), ("放弃", "x")],
            _ => [("查看原因", "v"), ("返工…", "r"), ("放弃", "x")],
        };
        let mut buttons = String::new();
        for (mut label, key) in actions {
            if key == "r" {
                if row["outdated"] == true {
                    continue;
                }
                if row["assignment"].is_object() {
                    label = "团队处理";
                }
            }
            let x = visible_width(&buttons);
            let width = visible_width(label);
            if x + width > w {
                break;
            }
            targets.push((lines.len(), x, width, Target::Ticket(id.to_owned(), key)));
            buttons.push_str(&self.theme.ink(Hint, label));
            buttons.push_str("   ");
        }
        lines.push(buttons.trim_end().to_owned());
    }
}
