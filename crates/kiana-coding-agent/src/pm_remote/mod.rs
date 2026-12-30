//! Thin account desk. Resolve the user's PM before entering project startup
//! so a remote conversation cannot implicitly open an execution workspace.
use crate::cli::setup::Output;
use crate::cloud_error;
use crate::terminal_ui::clean;
use kiana_config::cloud::CloudError;
use kiana_config::cloud::pm::{PmClient, location};
use kiana_json::js_object::stringify;
use kiana_pm_core::{Action, Request, ReviewDecision};
use serde_json::{Value, json};
use std::{io::IsTerminal, time::Duration};
use uuid::Uuid;

pub(crate) mod ide;
mod planner_hint;
mod screen;
mod time_view;

fn project_history(history: &Value, project: &str) -> Option<Value> {
    let keys = [
        "outcomes",
        "retainedManualAcceptances",
        "retainedUnknownChecks",
        "unscoredRetainedReceipts",
    ];
    if history["version"] != 1 || keys.iter().any(|key| !history[*key].is_array()) {
        return None;
    }
    let mut view = json!({"version": 1});
    for key in keys {
        let rows: Vec<_> = history[key]
            .as_array()?
            .iter()
            .filter(|row| row["project"].as_str() == Some(project))
            .cloned()
            .collect();
        view[key] = json!(rows);
    }
    Some(view)
}

const HELP: &str = "kiana work pm [status] [--json]
kiana work pm send <消息> [--project 别名] [--device 名称或编号] [--accept 验收项]...
    [--write | --execute [--network]] [--timeout 秒] [--wait] [--json]
kiana work pm choose <派工号> <设备> <项目> [--accept 验收项]... [--confirm] [--wait]
kiana work pm time <派工号> none --confirm
kiana work pm time <派工号> <最早 UTC 毫秒或 -> <截止 UTC 毫秒或 -> <时区> --confirm
kiana work pm auto-read <on|off>
kiana work pm history <project> [clear --confirm]
kiana work pm approve <派工号> <请求号> <审批实例> [--ticket] --confirm
kiana work pm deny <派工号> <请求号> <审批实例> <原因>
kiana work pm accept <派工号>
kiana work pm rework <派工号> <返工要求>
kiana work pm cancel <派工号>
kiana work pm prefer <项目或 ->
kiana work pm model <托管模型编号或 ->

先运行 kiana config set pm.location cloud 或填写自托管服务地址。
直接运行 kiana work 进入管家，kiana work -p <消息> 发送后等待执行结果。
项目的 link、take、portfolio 等命令始终在本机运行。";

pub(crate) async fn dispatch(args: &[String], blocked: bool, output: &Output) -> Option<i32> {
    let explicit =
        args.first().is_some_and(|s| s == "work") && args.get(1).is_some_and(|s| s == "pm");
    if !explicit && !args.first().is_some_and(|s| s == "--pm-desk") {
        return None;
    }
    let tail = &args[if explicit { 2 } else { 1 }..];
    if !explicit
        && tail
            .iter()
            .any(|s| matches!(s.as_str(), "--classic" | "--help" | "-h"))
    {
        return None;
    }
    if explicit && tail.iter().any(|s| matches!(s.as_str(), "--help" | "-h")) {
        output.write_line_stdout(HELP);
        return Some(0);
    }
    let destination = if blocked {
        Ok("local".to_owned())
    } else {
        location()
    };
    if explicit && tail == ["--ide-target"] {
        return Some(ide::inspect(destination, output).await);
    }
    if !explicit && matches!(destination.as_deref(), Ok("local")) {
        return None;
    }
    // The VS Code terminal launcher may supply a local provider/model.
    // A remote desk already owns its model selection. Only an explicit
    // account preference command may change it for the other clients.
    let tail = match tail {
        [flag, model, rest @ ..] if !explicit && flag == "--model" && !model.starts_with('-') => {
            rest
        }
        _ => tail,
    };
    let result = match destination {
        Ok(s) if s == "local" => {
            Err("当前使用本机 PM。请先设置 pm.location，并使用已登录的持久会话。".into())
        }
        Ok(s) => run(&s, tail, explicit, output).await,
        Err(e) => Err(e),
    };
    Some(match result {
        Ok(()) => 0,
        Err(e) => {
            output.write_line_stderr(&format!(
                "Error: {}",
                cloud_error::describe(cloud_error::locale_from_env(), &e)
            ));
            2
        }
    })
}

fn command(words: &[&str]) -> Result<Action, String> {
    let value = match words {
        ["send" | "-p" | "--print", tail @ ..] => {
            let mut data = json!({"type":"message","access":"read"});
            let mut rest = tail;
            let mut input = Vec::new();
            let mut checks = Vec::new();
            while let [arg, next @ ..] = rest {
                rest = next;
                match *arg {
                    "--project" | "--device" | "--accept" | "--timeout" => {
                        let [val, other @ ..] = rest else {
                            return Err(HELP.into());
                        };
                        rest = other;
                        match *arg {
                            "--accept" => checks.push(*val),
                            "--timeout" => {
                                data["timeoutSeconds"] =
                                    json!(val.parse::<u32>().map_err(|_| HELP)?)
                            }
                            _ => data[&arg[2..]] = json!(val),
                        }
                    }
                    "--write" => data["access"] = json!("write"),
                    "--execute" => data["access"] = json!("execute"),
                    "--network" => data["network"] = json!(true),
                    "--" => {
                        input.extend(rest.iter().copied());
                        break;
                    }
                    other if !other.starts_with('-') => input.push(other),
                    _ => return Err(HELP.into()),
                }
            }
            if input.is_empty() {
                return Err(HELP.into());
            }
            data["text"] = json!(input.join(" "));
            data["acceptanceCriteria"] = json!(checks);
            data
        }
        ["choose", id, device, project, flags @ ..] => {
            let (confirmed, checks) = parse_choose_flags(flags)?;
            json!({"type":"choose","taskId":id,"device":device,"project":project,
                "confirmed":confirmed,"acceptanceCriteria":checks})
        }
        ["time", id, "none", "--confirm"] => {
            json!({"type":"set_time","taskId":id,"time":null,"confirmed":true})
        }
        ["time", id, start, deadline, zone, "--confirm"] => {
            let instant = |value: &str| -> Result<Option<u64>, String> {
                if value == "-" {
                    Ok(None)
                } else {
                    value.parse::<u64>().map(Some).map_err(|_| HELP.into())
                }
            };
            json!({"type":"set_time","taskId":id,"time":{"earliestStart":instant(start)?,"deadline":instant(deadline)?,"timezone":zone},"confirmed":true})
        }
        ["history", project, "clear", "--confirm"] => {
            json!({"type":"clear_history","project":project,"confirmed":true})
        }
        ["auto-read", enabled @ ("on" | "off")] => {
            json!({"type":"auto_read","enabled":*enabled=="on"})
        }
        ["approve", id, req, instance, flags @ ..]
            if flags.contains(&"--confirm")
                && flags.iter().all(|f| matches!(*f, "--ticket" | "--confirm")) =>
        {
            json!({"type":"decide","taskId":id,"requestId":req,"instanceId":instance,"decision":if flags.contains(&"--ticket"){"ticket"}else{"once"},"confirmed":true})
        }
        ["deny", id, req, instance, why @ ..] if !why.is_empty() => {
            json!({"type":"decide","taskId":id,"requestId":req,"instanceId":instance,"decision":"deny","reason":why.join(" ")})
        }
        ["accept", id] => json!({"type":"review","taskId":id,"decision":"accept","confirmed":true}),
        ["rework", id, why @ ..] if !why.is_empty() => {
            json!({"type":"review","taskId":id,"decision":"rework","reason":why.join(" "),"confirmed":true})
        }
        ["cancel", id] => json!({"type":"cancel","taskId":id}),
        ["model", name] => json!({"type":"model","model":(*name!="-").then_some(name)}),
        ["prefer", name] => json!({"type":"preferences","project":(*name!="-").then_some(name)}),
        _ => return Err(HELP.into()),
    };
    serde_json::from_value(value).map_err(|_| HELP.into())
}

fn parse_choose_flags<'a>(flags: &[&'a str]) -> Result<(bool, Vec<&'a str>), String> {
    let mut confirmed = false;
    let mut checks = Vec::new();
    let mut rest = flags;
    while let Some((first, tail)) = rest.split_first() {
        rest = tail;
        match *first {
            "--confirm" if !confirmed => confirmed = true,
            "--accept" if !rest.is_empty() => {
                checks.push(rest[0]);
                rest = &rest[1..];
            }
            _ => return Err(HELP.into()),
        }
    }
    Ok((confirmed, checks))
}

fn new_request(action: Action) -> Request {
    Request {
        id: Uuid::new_v4().simple().to_string(),
        action,
    }
}

fn awaiting_receipt(ticket: &Value, card: &Value) -> bool {
    let Some(instance) = card["instanceId"].as_str().filter(|id| !id.is_empty()) else {
        return false;
    };
    array(ticket, "pendingApprovals").iter().any(|pending| {
        pending["requestId"] == card["requestId"] && pending["instanceId"] == instance
    })
}

fn done(view: &Value, selector: &str) -> bool {
    view["tickets"].as_array().is_none_or(|list| {
        list.iter()
            .filter(|t| {
                t["taskId"]
                    .as_str()
                    .is_some_and(|id| id.starts_with(selector))
            })
            .all(|t| {
                !matches!(t["state"].as_str(), Some("queued" | "running"))
                    || !t["attention"].is_null()
                    || array(t, "approvals")
                        .iter()
                        .any(|card| !awaiting_receipt(t, card))
            })
    })
}

fn hint_eligible(words: &[&str], json_output: bool) -> bool {
    !json_output && matches!(words.first(), Some(&"send" | &"-p" | &"--print"))
}

async fn run(
    origin: &str,
    args: &[String],
    explicit: bool,
    output: &Output,
) -> Result<(), CloudError> {
    let words: Vec<_> = args
        .iter()
        .map(String::as_str)
        .filter(|s| !matches!(*s, "--wait" | "--json"))
        .collect();
    let json_output = args.iter().any(|s| s == "--json");
    let wait =
        args.iter().any(|s| s == "--wait") || matches!(words.first(), Some(&"-p" | &"--print"));
    let client = PmClient::connect(origin).await?;
    ide::check_remote(&client)?;
    if words == ["--web"] && origin == "cloud" {
        output.write_line_stdout(&format!("{}/pm", client.origin()));
        return Ok(());
    }
    if words.is_empty()
        && !explicit
        && !json_output
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
    {
        return screen::run(client).await;
    }
    let view = match words.as_slice() {
        ["history", project] => {
            let history = client.history().await?;
            let selected = project_history(&history, project)
                .ok_or_else(|| CloudError::from("服务器不提供可核实的设备履历，结果未知。"))?;
            output.write_line_stdout(&stringify(&selected));
            return Ok(());
        }
        [] | ["status"] => client.request(None).await?,
        _ => {
            if hint_eligible(&words, json_output) {
                match client.request(None).await {
                    Ok(before) => {
                        if let Some(text) =
                            planner_hint::first_time(&before, client.origin(), client.account_id())
                        {
                            output.write_line_stderr(&text);
                        }
                    }
                    Err(error) => output.write_line_stderr(&format!(
                        "没能先读取当前管家状态（{error}），继续执行本次动作。"
                    )),
                }
            }
            let request = new_request(command(&words)?);
            let selector = match &request.action {
                Action::SetTime { task_id, .. }
                | Action::Choose { task_id, .. }
                | Action::Decide { task_id, .. }
                | Action::Review { task_id, .. } => task_id.clone(),
                _ => format!("pm-{}-", request.id),
            };
            let mut result = client.request(Some(&json!(request))).await?;
            if wait {
                let until = tokio::time::Instant::now() + Duration::from_secs(120);
                while !done(&result, &selector) && tokio::time::Instant::now() < until {
                    tokio::time::sleep(Duration::from_millis(650)).await;
                    result = client.request(None).await?;
                }
            }
            result
        }
    };
    if json_output {
        output.write_line_stdout(&stringify(&view));
    } else {
        let rows = lines(&view);
        output.write_line_stdout(&rows.join("\n"));
    }
    Ok(())
}

fn val<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field].as_str().unwrap_or("—")
}
fn array<'a>(v: &'a Value, field: &str) -> &'a [Value] {
    v[field].as_array().map_or(&[], Vec::as_slice)
}

fn planning_details(task: &Value) -> String {
    let plan = &task["plan"];
    if !plan.is_object() {
        return String::new();
    }
    let checks = array(task, "acceptanceCriteria")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("、");
    format!(
        "\n建议设备 {} · 权限 {} · 联网 {}\n{} {}\n验收 {}",
        val(plan, "suggestedDevice"),
        val(task, "access"),
        if task["network"] == true {
            "允许"
        } else {
            "禁止"
        },
        val(plan, "reason"),
        val(plan, "routingNote"),
        checks
    )
}

fn state_label(state: &str) -> &str {
    match state {
        "queued" => "等待接单",
        "running" => "执行中",
        "accepted" => "已验收",
        "accepted_manual" => "已验收（人工）",
        "needs_review" => "需复核",
        "reworked" => "已退回返工",
        "cancelled" => "已取消",
        _ => "未完成",
    }
}

fn lines(view: &Value) -> Vec<String> {
    let mut out = vec!["Kiana Work · 私人管家".into()];
    for line in array(view, "conversation").iter().rev().take(6).rev() {
        out.push(format!(
            "{}  {}",
            if line["role"] == "user" { "你" } else { "PM" },
            clean(val(line, "text"))
        ));
    }
    for item in array(view, "tickets") {
        out.push(clean(&format!(
            "{}  {}  {}  {}",
            val(item, "taskId"),
            val(item, "project"),
            state_label(val(item, "state")),
            val(item, "objective")
        )));
        let checks = array(item, "acceptanceCriteria")
            .iter()
            .filter_map(Value::as_str)
            .map(|c| {
                if kiana_protocol::mesh_sync::relay::work::criterion_auto_checkable(c) {
                    format!("{c}（自动验收）")
                } else {
                    format!("{c}（需人工核对）")
                }
            })
            .collect::<Vec<_>>()
            .join("；");
        out.push(clean(&format!("  验收条件  {checks}")));
        if let Some((_, summary)) = time_view::summary(item) {
            out.push(clean(&format!("  {summary}")));
        }
        if item["plan"].is_object() {
            out.push(clean(&planning_details(item)));
            if item["state"] == "queued" && item["device"].is_null() {
                out.push(
                    "  核对后用 kiana work pm choose <派工号> <设备> <项目> --confirm 派工".into(),
                );
            }
        }
        if item["attention"] == "choose_time" {
            out.push("  请确认时间：网页设置，或 kiana work pm time <派工号> none --confirm 确认无时间要求。".into());
        }
        if item["attention"] == "needs_criteria" {
            out.push("  需先补验收条件：kiana work pm choose <派工号> <设备> <项目> --accept <条件> --confirm".into());
        }
        for c in array(item, "choices") {
            out.push(clean(&format!(
                "  可选设备  {}  {}  {}",
                val(c, "device"),
                val(c, "name"),
                val(c, "project")
            )));
        }
        for card in array(item, "approvals") {
            let label = if awaiting_receipt(item, card) {
                "等待执行设备回报"
            } else if array(item, "uncertainApprovals").contains(&card["requestId"])
                || !card["instanceId"].is_string()
            {
                "请在执行设备核对"
            } else {
                "需要审批"
            };
            out.push(clean(&format!(
                "  {label}  {}  实例 {}  {}  {}  {}",
                val(card, "requestId"),
                val(card, "instanceId"),
                val(card, "tool"),
                val(card, "summary"),
                val(card, "reason")
            )));
        }
        if let Some(rework) = item["reworkOf"].as_str() {
            out.push(clean(&format!("  返工自  {rework}")));
        }
        let review = &item["manualReview"];
        if review.is_object() {
            let decision = match review["decision"].as_str() {
                Some("accept") => "通过",
                Some("rework") => "退回返工",
                _ => "人工验收",
            };
            let source = match review["actorKind"].as_str() {
                Some("browser") => "网页",
                _ => "设备",
            };
            let device = review["actorDevice"]
                .as_str()
                .map(|value| format!(" {value}"))
                .unwrap_or_default();
            let mut text = format!(
                "  人工验收  {decision} · {} · {source}{device}",
                val(review, "actor")
            );
            if let Some(reason) = review["reason"].as_str() {
                text.push_str(&format!(" · 返工要求 {reason}"));
            }
            if let Some(child) = review["reworkTaskId"].as_str() {
                text.push_str(&format!(" · 返工单 {child}"));
            }
            if let Some(note) = review["executorNote"].as_str() {
                text.push_str(&format!(" · {note}"));
            }
            out.push(clean(&text));
        }
    }
    out
}

#[cfg(test)]
mod approval_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_shows_ticket_time_and_zone() {
        let view = json!({"conversation":[],"tickets":[{"taskId":"pm-r-0","project":"gallery","state":"queued","objective":"检查 README","acceptanceCriteria":[],"time":{"earliestStart":0,"deadline":null,"timezone":"Asia/Shanghai"}}]});
        let text = lines(&view).join("\n");
        assert!(text.contains("Asia/Shanghai"));
        assert!(text.contains("+08:00"));
        assert!(text.contains("UTC 1970-01-01"));
    }

    #[test]
    fn time_commands_require_confirmation_and_preserve_instants() {
        assert!(command(&["time", "pm-1-0", "none"]).is_err());
        let none = command(&["time", "pm-1-0", "none", "--confirm"]).unwrap();
        assert!(matches!(
            none,
            Action::SetTime {
                time: None,
                confirmed: true,
                ..
            }
        ));
        let timed =
            command(&["time", "pm-1-0", "100", "200", "Asia/Shanghai", "--confirm"]).unwrap();
        let Action::SetTime {
            time: Some(time), ..
        } = timed
        else {
            panic!("expected time");
        };
        assert_eq!(
            (time.earliest_start, time.deadline, time.timezone.as_str()),
            (Some(100), Some(200), "Asia/Shanghai")
        );
        assert!(command(&["time", "pm-1-0", "bad", "200", "UTC", "--confirm"]).is_err());
    }

    #[test]
    fn approval_commands_require_the_displayed_instance_and_deny_reason() {
        let Action::Decide {
            instance_id,
            decision,
            ..
        } = command(&["approve", "task", "request", "instance", "--confirm"]).unwrap()
        else {
            panic!("expected decision")
        };
        assert_eq!(instance_id.as_deref(), Some("instance"));
        assert_eq!(
            decision,
            kiana_protocol::mesh_sync::relay::work::WorkDecision::Once
        );
        let Action::Decide {
            instance_id,
            reason,
            ..
        } = command(&["deny", "task", "request", "instance", "只留草稿"]).unwrap()
        else {
            panic!("expected decision")
        };
        assert_eq!(instance_id.as_deref(), Some("instance"));
        assert_eq!(reason.as_deref(), Some("只留草稿"));
        assert!(command(&["deny", "task", "request", "instance"]).is_err());
    }

    #[test]
    fn choose_command_accepts_criteria_for_waiting_tickets() {
        let action = command(&[
            "choose",
            "pm-1-0",
            "dev",
            "gallery",
            "--accept",
            "file:README.md exists",
            "--accept",
            "file:README.md non-empty",
            "--confirm",
        ])
        .unwrap();
        let Action::Choose {
            confirmed,
            acceptance_criteria,
            ..
        } = action
        else {
            panic!("expected choose");
        };
        assert!(confirmed);
        assert_eq!(acceptance_criteria.len(), 2);
        assert!(command(&["choose", "pm-1-0", "dev", "gallery", "--bogus"]).is_err());
    }

    #[test]
    fn review_commands_carry_decision_reason_and_confirmation() {
        let Action::Review {
            task_id,
            decision,
            reason,
            confirmed,
            ..
        } = command(&["accept", "pm-1-0"]).unwrap()
        else {
            panic!("expected review");
        };
        assert_eq!(task_id, "pm-1-0");
        assert_eq!(decision, ReviewDecision::Accept);
        assert_eq!(reason, None);
        assert!(confirmed);

        let Action::Review {
            decision,
            reason,
            confirmed,
            ..
        } = command(&["rework", "pm-1-0", "请补充", "测试"]).unwrap()
        else {
            panic!("expected rework");
        };
        assert_eq!(decision, ReviewDecision::Rework);
        assert_eq!(reason.as_deref(), Some("请补充 测试"));
        assert!(confirmed);
        assert!(command(&["rework", "pm-1-0"]).is_err());
    }

    #[test]
    fn planner_hint_runs_before_the_action_request() {
        assert!(hint_eligible(&["send", "hello"], false));
        assert!(hint_eligible(&["-p", "hello"], false));
        assert!(hint_eligible(&["--print", "hello"], false));
        assert!(!hint_eligible(&["send", "hello"], true));
        assert!(!hint_eligible(&["status"], false));
        let source = include_str!("mod.rs");
        let hint = source.find("planner_hint::first_time").unwrap();
        let action = source
            .find("client.request(Some(&json!(request)))")
            .unwrap();
        assert!(hint < action);
        let failure = source.find("没能先读取当前管家状态").unwrap();
        assert!(failure < action);
    }
}

#[cfg(test)]
mod history_tests;
