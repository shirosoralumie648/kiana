//! Portfolio commands run without loading a model or trusting project settings.
//! Only "take" enters the normal Work execution pipeline.

#[path = "schedule_policy.rs"]
mod schedule_policy;

use super::*;
use kiana_session::personal_home::portfolio;

pub(super) async fn dispatch(
    args: &[String],
    policy: SettingsLoadPolicy,
    output: &Output,
) -> Option<i32> {
    let command = args.first()?.as_str();
    if command == "schedule-policy" {
        return Some(schedule_policy::run(&args[1..], output).await);
    }
    if command == "schedule-history" {
        return Some(schedule_history::run(&args[1..], output).await);
    }
    if !matches!(
        command,
        "link"
            | "unlink"
            | "dispatch"
            | "portfolio"
            | "team"
            | "cancel"
            | "charter"
            | "report"
            | "export"
    ) {
        return None;
    }
    Some(match execute(args, policy).await {
        Ok(text) => {
            output.write_line_stdout(&text);
            0
        }
        Err(message) => {
            output.write_line_stderr(&format!("Error: {message}"));
            2
        }
    })
}

pub(crate) fn profile(policy: SettingsLoadPolicy) -> (PathBuf, Option<PathBuf>) {
    let agent = get_agent_dir();
    let settings = SettingsManager::create_with_policy_and_options(
        &agent.to_string_lossy(),
        &agent.to_string_lossy(),
        SettingsLoadPolicy {
            read_only: true,
            ..policy
        },
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );
    let custom = crate::app::resolve_session_dir(None, &settings);
    (agent, custom.map(PathBuf::from))
}

/// Only the explicit owner CLI command may consume a piped proposal. Do
/// not put user-reviewed project text in process arguments or shell history.
fn read_flat_plan() -> Result<String, String> {
    use std::io::{IsTerminal, Read};
    const LIMIT: u64 = 64 * 1024;
    let stdin = std::io::stdin();
    let mut text = String::new();
    if stdin.is_terminal()
        || stdin
            .lock()
            .take(LIMIT + 1)
            .read_to_string(&mut text)
            .is_err()
        || text.len() as u64 > LIMIT
        || text.trim().is_empty()
    {
        return Err("请从标准输入提供一份已核对的分工 JSON，最大 64 KiB。".into());
    }
    Ok(text)
}

async fn execute(args: &[String], policy: SettingsLoadPolicy) -> Result<String, String> {
    let fields: Vec<_> = args.iter().map(String::as_str).collect();
    if let ["export", run_id, "--state-dir", dir, tail @ ..] = fields.as_slice() {
        let raw = auto::receipt::export(Path::new(dir), run_id)?;
        match tail {
            [] => {}
            ["--out", path] => {
                write_audit_bundle_atomic(Path::new(path), &format!("{raw}\n"), false)
                    .map_err(|_| "无法写入回执，请指定新的普通文件。")?
            }
            _ => return Err(HELP.into()),
        }
        return Ok(raw);
    }
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    let (agent, custom) = profile(policy);
    let root = kiana_session::workspace_home::root(&agent, custom.as_deref());
    crate::pm_remote::ide::check_local(&root).map_err(|_| "管家已切换，请重新打开工作台。")?;
    match fields.as_slice() {
        ["team", "flat", "--stdin"] => {
            let plan = read_flat_plan()?;
            kiana_session::personal_home::team::local_command(&root, &["flat", &plan])
        }
        ["team", "flat", "--stdin", ..] => Err("请单独使用 team flat --stdin。".into()),
        ["team", args @ ..] => kiana_session::personal_home::team::local_command(&root, args),
        ["link", alias] => {
            portfolio::link(&root, &cwd, alias)?;
            Ok(format!(
                "已登记项目 {alias}。已记住本机目录，每张派工卡仍须单独确认。"
            ))
        }
        ["unlink", alias] => {
            portfolio::unlink(&root, &cwd, alias)?;
            Ok(format!("已移除项目 {alias}。"))
        }
        ["charter", alias, tail @ ..] => charter(&root, &cwd, alias, tail),
        ["report", alias] | ["report", alias, "--json"] => {
            let link = portfolio::project_link(&root, &cwd)?;
            if link.alias != *alias {
                return Err("请在别名对应的登记目录运行现场核对。".into());
            }
            let report = portfolio::report_site(&root, &cwd, &link).await?;
            Ok(if fields.len() == 3 {
                stringify(&json!(report))
            } else {
                report.summary()
            })
        }
        ["dispatch", alias, objective, tail @ ..] => {
            let mut after = Vec::new();
            let mut checks = Vec::new();
            for pair in tail.chunks(2) {
                match pair {
                    ["--accept", value] => checks.push((*value).to_owned()),
                    ["--after", id] => after.push((*id).to_owned()),
                    _ => {
                        return Err(
                            "Use --accept <criterion> and optionally --after <handoff-id>.".into(),
                        );
                    }
                }
            }
            let id = portfolio::enqueue_after(&root, alias, objective, checks, after)?;
            Ok(format!("待项目 {alias} 接单 · {id}"))
        }
        ["cancel", id] => {
            portfolio::cancel(&root, id)?;
            Ok(format!("已取消派工 {id}"))
        }
        ["export", "--verify", path] => {
            let bundle = fs::read_to_string(path)
                .map_err(|error| format!("Could not read work run receipt: {error}"))?;
            portfolio::RunReceiptRecorder::verify(&bundle)?;
            Ok(canonical_lexical_json(&json!({"valid": true})))
        }
        ["export", run_id] => portfolio::RunReceiptRecorder::export(&root, run_id),
        ["export", run_id, "--out", path] => {
            let raw = portfolio::RunReceiptRecorder::export(&root, run_id)?;
            write_audit_bundle_atomic(Path::new(path), &format!("{raw}\n"), true)
                .map_err(|error| format!("Could not write work run receipt: {error}"))?;
            Ok(raw)
        }
        ["export", ..] => Err(HELP.into()),
        ["portfolio", args @ ..] => {
            let json = args.last() == Some(&"--json");
            let selector = args.strip_suffix(&["--json"]).unwrap_or(args);
            let only = match selector {
                [] => None,
                [value] => Some(*value),
                _ => return Err(HELP.into()),
            };
            let mut value = portfolio::inspect_filtered(&root, only)?;
            sanitize(&mut value);
            if json {
                Ok(stringify(&value))
            } else {
                Ok(render(&value))
            }
        }
        _ => Err(HELP.into()),
    }
}

fn render(value: &Value) -> String {
    let projects = value["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let mut lines = vec![format!("Personal PM · 已登记项目 {projects}")];
    for row in value["tickets"].as_array().into_iter().flatten() {
        lines.push(format!(
            "{} · {} · {} · {}",
            row["id"].as_str().unwrap_or_default(),
            row["project"].as_str().unwrap_or_default(),
            row["state"].as_str().unwrap_or_default(),
            row["objective"].as_str().unwrap_or_default()
        ));
        if let Some(delivery) = row["delivery"].as_str() {
            lines.push(format!("  交付结论  {delivery}"));
        }
        if let Some(hint) = row["takeHint"].as_str() {
            lines.push(format!("  {hint}"));
        }
        if let Some(revision) = row["charter"]["revision"].as_u64() {
            lines.push(format!("  项目章程 v{revision}"));
        }
        if let Ok(check) = serde_json::from_value::<portfolio::SiteCheck>(row["siteCheck"].clone())
        {
            lines.push(format!("  {}", check.summary()));
        }
        if row["outdated"] == true {
            lines.push("  项目或前置约定已变化。旧结果仅作记录，未执行的委托需重新核对。".into());
        }
        for id in row["after"].as_array().into_iter().flatten() {
            let state = if row["waitingFor"]
                .as_array()
                .is_some_and(|ids| ids.contains(id))
            {
                "等待前置验收"
            } else {
                "前置已通过"
            };
            lines.push(format!("  {state}  {}", id.as_str().unwrap_or_default()));
        }
        let results = &row["receipt"]["progress"]["checkResults"];
        for (i, check) in row["acceptanceCriteria"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let label = results
                .get(i)
                .and_then(|r| {
                    serde_json::from_value::<kiana_session::acceptance::AcceptanceStatus>(
                        r["status"].clone(),
                    )
                    .ok()
                })
                .map_or_else(
                    || "验收条件".to_owned(),
                    |s| format!("第 {} 项 · {}", i + 1, s.label()),
                );
            lines.push(format!("  {label}  {}", check.as_str().unwrap_or_default()));
        }
        if let Some(id) = row["receipt"]["workId"].as_i64() {
            lines.push(format!(
                "  Work {id} · {} · 证据数 {}",
                row["receipt"]["lifecycle"].as_str().unwrap_or_default(),
                row["receipt"]["evidence"]
            ));
            let progress = &row["receipt"]["progress"];
            if progress["escalated"] == true
                && row["state"] == "needs_review"
                && row["outdated"] != true
            {
                lines.push(format!(
                    "  在项目 PM 首页查看问题  :work decision {}",
                    row["id"].as_str().unwrap_or_default()
                ));
            }
            if let Some(candidate) = progress["workspaceRevision"].as_str() {
                lines.push(format!("  候选版本 {candidate}"));
            }
            if let Some(revision) = progress["revision"].as_u64() {
                let worker = if progress["escalated"] == true {
                    serde_json::from_value::<kiana_session::work_context::ProjectBlocker>(
                        progress["blocker"].clone(),
                    )
                    .unwrap_or_default()
                    .label()
                } else {
                    progress["workerStatus"].as_str().unwrap_or("尚无执行记录")
                };
                lines.push(format!(
                    "  账本版本 {revision} · {worker} · 检查 {}",
                    progress["checks"].as_str().unwrap_or("暂无")
                ));
            }
        }
    }
    lines.join("\n")
}

fn charter(root: &Path, cwd: &Path, alias: &str, args: &[&str]) -> Result<String, String> {
    let usage = "Use work charter <alias> [--json] or --revision <n> followed by --goal <text> [--constraint <rule>] [--must-not <rule>] [--protect <path>] or --clear.";
    let mut value = match args {
        [] | ["--json"] => portfolio::project_charter(root, alias)?,
        ["--revision", revision, action @ ..] => {
            let revision = revision.parse().map_err(|_| usage)?;
            let mut constraints = Vec::new();
            let mut must_not = Vec::new();
            let goal = match action {
                ["--clear"] => None,
                ["--goal", goal, fields @ ..] => {
                    for pair in fields.chunks(2) {
                        match pair {
                            ["--constraint", value] => constraints.push(value.trim().to_owned()),
                            ["--protect", path] => must_not
                                .push(kiana_session::work_d0::control::protection::clause(path)?),
                            ["--must-not", value] => must_not.push(value.trim().to_owned()),
                            _ => return Err(usage.into()),
                        }
                    }
                    Some(goal.trim().to_owned())
                }
                _ => return Err(usage.into()),
            };
            portfolio::revise_charter(root, cwd, alias, revision, goal, constraints, must_not)?
        }
        _ => return Err(usage.into()),
    };
    sanitize(&mut value);
    if args == ["--json"] {
        return Ok(stringify(&value));
    }
    let project = value["project"].as_str().unwrap_or_default();
    let revision = value["revision"].as_u64().unwrap_or_default();
    let goal = value["goal"].as_str().unwrap_or("未设置");
    let mut lines = vec![
        format!("{project} · 项目章程 v{revision}"),
        format!("长期目标  {goal}"),
    ];
    for (key, label) in [("constraints", "约定"), ("mustNot", "禁止")] {
        for rule in value[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            lines.push(format!("{label}  {rule}"));
        }
    }
    Ok(lines.join("\n"))
}
