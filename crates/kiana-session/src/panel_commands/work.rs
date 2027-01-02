//! Work queries are the only handlers shared with strict headless sessions.
//! Mutating handlers require an explicit command in a write-capable session.

use super::*;
mod batch_review;
mod manual_review;
mod run_log;
use crate::work_engine::WorkEngine;
use batch_review::batch_review_command;

/// `/work` 的用法错误文本（print 模式写 stderr，TUI 显示在状态区）。
pub const WORK_COMMAND_USAGE: &str = concat!(
    "Usage: /work [home | team [history [export | clear confirm]|list|show|--json|templates|skills|flat|brief|advise|evidence-preview|evidence|evidence-recheck|new|delivery|export|import|run|apply]",
    " | share <note> | offer <device> <project> <goal> --accept <criterion> | incoming | outbox | receive <id> | share-result <id>",
    " | personal [set <topic> <text> | until <days> <topic> <text> | forget <topic>]",
    " | watch <ticket> | unwatch <ticket> | watches | pr-watch <owner/repo> <number> | pr-unwatch <owner/repo> <number> | pr-watches | pr-notices | pr-open <event> | pr-dismiss <event> | paired <freeze|verify|show> <work> [JSON] | observe <mark|import|show> <work> <run> [JSON] | agenda [add <date> <text> | change <id> <date> <text> | done <id> | reopen <id> | remove <id> | remind <id> <YYYY-MM-DD HH:MM|off>]",
    " | brief [send <key> | share <key> | discard <key>]",
    " | portfolio [<project-or-handoff>] | take <id> | reconcile <id> | result <id> | decision <id> [--reply <key> <answer>]",
    " | profile [report brief|balanced|detailed | inbox 1..24 | report-prompt on|off | reset | share | shared | apply <id> <local-revision>]",
    " | set-budget <id> <turns> <tokens> | skills [audit [id] | cases|diff|eval|replan|together|approve|rollback|review <id> | protect <id> <rounds> <case[,case]>] | timeline | bench | list | memory [approve <id> confirm | discard <id>]",
    " | create <objective> [--accept <criterion>]... [--protect <path>] [--must-not <rule>] | unprotect <id> <clause> <intent> confirm | focus [id] | use <id>",
    " | status [id] | runs <id> | run-log <work> [revision] | run-original <work> <run> <sequence> | run-compare <work> <JSON> | run-annotate <work> <revision> <JSON> | rework-brief <work> | submit <id> | verify <id>",
    " | review-delivery <id> | accept-reviewed <id> <revision> <reason> | rework <id> [reason] | close <id> | archive <id> | fork <id>",
    " | batch preview <manifest> [--concurrency N] [--max-cost USD] [--max-tokens N] | batch run <batch-id> [--only-failed [--index N]] [--role <role>] | batch status <batch-id> | batch export <batch-id> [path] | batch pause|resume <batch-id> | batch recheck <batch-id> <manifest> | batch review <batch-id> <index> <receipt-id> <null|missing> confirm | batch manual-review <batch-id> <index> <attempt> <receipt-id> <null|missing> confirm | batch settle <batch-id> <index> <attempt> <agent-id> <cost-usd> <tokens> <source> stopped confirm | batch source-review <batch-id> <index> <receipt-id> retry confirm",
    " | approvals [--all] | approve <approvalId>",
    " | deny <approvalId> [--reason <text>] | legacy on|off | clear]",
);

/// User-only desk operations and project handoffs. Called after the
/// read-only handler and never from the strict headless path.
pub(super) async fn execute_desk_command(
    session: &AgentSession,
    args: &str,
    parts: &[&str],
) -> Option<Result<String, String>> {
    Some(match parts {
        ["team","history",rest @ ..]=>session.performance_command(rest).await,
        ["team", ..]=>crate::personal_home::team::command(session,args).await,
        ["profile", "share" | "shared" | "apply", ..] => {
            session.desk_preferences(&parts[1..]).await
        }
        ["unprotect", id, clause, intent, "confirm"] => relax(session,id,clause,intent).await,
        ["set-budget", id, turns, tokens] => change_budget(session,id,turns,tokens).await,
        ["skills", rest @ ..] => session.pmp_skills_command(rest).await,
        ["profile", rest @ ..] => session.update_pm_preferences(rest),
        ["personal", rest @ ..] => session.personal_facts(rest),
        ["agenda", rest @ ..] => session.personal_agenda(rest),
        ["watch" | "unwatch" | "watches", ..] => session.ticket_watch_command(parts),
        ["pr-watch" | "pr-unwatch" | "pr-watches", ..] => session.pr_watch_command(parts),
        ["observe", ..] => observe(session, args).await,
        ["paired", ..] => paired(session, args).await,
        ["brief", rest @ ..] => session.private_brief_command(rest).await,
        ["offer" | "receive" | "share-result", ..] => session.desk_transfer(parts).await,
        ["share", _, ..] => {
            session
                .share_desk_note(args.trim_start()["share".len()..].trim())
                .await
        }
        ["take", id] => crate::personal_home::portfolio::take(session, id).await,
        ["reconcile", id] => crate::personal_home::portfolio::reconcile(session, id).await,
        ["result", id] => crate::personal_home::portfolio::project_reply(session, id)
            .await
            .map(|reply| format!(
                "{} · Work {} · 执行者答复{}\n仅本次委托的验收条件已通过，答复内容仍需核对。\n\n{}",
                reply.project, reply.work_id, if reply.truncated { "（已截断）" } else { "" }, reply.text
            )),
        ["decision", id, rest @ ..] => {
            crate::personal_home::portfolio::decision(session, id, rest).await
        }
        [operation @ ("review-delivery" | "accept-reviewed"), id, rest @ ..] => {
            manual_review::execute(&session.work_engine(), operation, id, rest).await
        }
        ["batch", rest @ ..] => batch_command(session, rest).await,
        _ => return None,
    })
}

/// Per-workspace batch storage under the session's agent data directory.
fn batch_store(session: &AgentSession) -> Result<crate::workflow::batch::BatchStore, String> {
    let root = std::path::Path::new(session.session_manager().get_cwd())
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let workspace_id = crate::subagent::result::sha256_hex(root.as_os_str().as_encoded_bytes());
    let root = session
        .settings_manager()
        .agent_dir()
        .join("local-fleet")
        .join(workspace_id)
        .join("batches");
    Ok(crate::workflow::batch::BatchStore::new(root))
}

async fn batch_command(session: &AgentSession, parts: &[&str]) -> Result<String, String> {
    use crate::workflow::batch::{
        BatchControl, BatchRun, FleetBatchWorker, RunMode, export_to_path, format_preview,
        format_recheck, format_run_report, format_status, import_manifest, parse_limits,
        parse_run_options,
    };
    use std::rc::Rc;

    let store = batch_store(session)?;
    match parts {
        ["preview", manifest, rest @ ..] => {
            let limits = parse_limits(rest)?;
            let spec = import_manifest(&store, std::path::Path::new(manifest), limits)
                .map_err(|error| error.to_string())?;
            Ok(format_preview(&spec))
        }
        ["run", batch_id, rest @ ..] => {
            let options = parse_run_options(rest)?;
            let claim = store
                .claim(batch_id)
                .ok_or_else(|| format!("Batch {batch_id} 正在后台运行。"))?;
            let spec = store
                .load_spec(batch_id)
                .map_err(|error| error.to_string())?;
            let worker = FleetBatchWorker::for_session(session, &options.role)?;
            let mode = if let Some(index) = options.index {
                RunMode::FailedIndex(index)
            } else if options.only_failed {
                RunMode::FailedOnly
            } else {
                RunMode::Pending
            };
            let control = BatchControl::bound_to(session.lifetime());
            let run = BatchRun::new(store, spec, Rc::new(worker), control);
            session.run_beside_conversation("work_batch", async move {
                let report = run.execute(mode).await;
                drop(claim);
                match report {
                    Ok(report) => (format_run_report(&report), "info"),
                    Err(error) => (format!("Batch 没有跑完：{error}"), "warning"),
                }
            });
            Ok(format!(
                "Batch {batch_id} 已在后台开始，可以继续别的事。\n/work batch status {batch_id} 看进度，/work batch pause {batch_id} 暂停，跑完会在这里说一声。"
            ))
        }
        ["status", batch_id] => format_status(&store, batch_id).map_err(|error| error.to_string()),
        ["export", batch_id] => {
            export_to_path(&store, batch_id, None).map_err(|error| error.to_string())
        }
        ["export", batch_id, path] => {
            export_to_path(&store, batch_id, Some(std::path::Path::new(path)))
                .map_err(|error| error.to_string())
        }
        ["pause", batch_id] => {
            store
                .load_spec(batch_id)
                .map_err(|error| error.to_string())?;
            store
                .set_paused(batch_id, true)
                .map_err(|error| error.to_string())?;
            Ok(format!("Batch {batch_id} 已暂停，不再派发新任务。"))
        }
        ["resume", batch_id] => {
            store
                .load_spec(batch_id)
                .map_err(|error| error.to_string())?;
            store
                .set_paused(batch_id, false)
                .map_err(|error| error.to_string())?;
            Ok(format!("Batch {batch_id} 已恢复。"))
        }
        ["recheck", batch_id, manifest] => {
            let _claim = store
                .claim(batch_id)
                .ok_or_else(|| format!("Batch {batch_id} 正在运行或复核。"))?;
            let spec = store
                .load_spec(batch_id)
                .map_err(|error| error.to_string())?;
            let result = store
                .recheck(&spec, std::path::Path::new(manifest))
                .map_err(|error| error.to_string())?;
            Ok(format_recheck(&result))
        }
        _ => batch_review_command(&store, parts),
    }
}

/// Only the explicit, write-capable panel command can raise a Work's totals.
async fn change_budget(
    session: &AgentSession,
    id: &str,
    turns: &str,
    tokens: &str,
) -> Result<String, String> {
    use crate::work_d0::control::management::Update;
    let id = parse_work_id(id)?;
    let update = Update::Limits {
        turns: turns.parse().map_err(|_| WORK_COMMAND_USAGE)?,
        tokens: tokens.parse().map_err(|_| WORK_COMMAND_USAGE)?,
    };
    let header = session.work_engine().status(id).await?;
    let written = session
        .durable_work_store()
        .ok_or("No durable store available")?
        .change_management(&session.session_id(), &header, update)
        .await
        .map_err(|e| e.to_string())?;
    Ok(format_work_header(&written, session.active_work()))
}

pub(super) async fn execute_log_json(
    session: &AgentSession,
    args: &str,
    parts: &[&str],
) -> Result<String, String> {
    // Both Work routers await this wrapper. Keep run-report state behind
    // the selected command so unrelated Work commands carry a small future.
    Box::pin(run_log::with_json(session, args, parts)).await
}

pub(super) async fn execute_work_read(
    session: &AgentSession,
    parts: &[&str],
) -> Result<String, String> {
    let engine = session.work_engine();
    match parts {
        ["run-log" | "run-original" | "rework-brief", ..] => run_log::read(session, parts).await,
        [] | ["status"] => format_work_status(session).await,
        ["team"] => {
            let base = Box::pin(crate::personal_home::team::command(session, "team")).await?;
            let history = session.performance_command(&[]).await.unwrap_or_else(|e| e);
            Ok(format!("{base}\n\n{history}"))
        }
        ["portfolio"] => session.desk_summary(),
        ["portfolio", target] => session.desk_summary_for(Some(target)),
        ["incoming"] => Box::pin(session.desk_transfer(parts)).await,
        ["outbox"] => session.desk_outbox().await,
        ["personal"] => session.personal_facts(&[]),
        ["agenda"] => session.personal_agenda(&[]),
        ["profile"] => Ok(
            match session.personal_pm_identity().map_err(|e| e.to_string())? {
                Some(profile) => profile.display(),
                None => "当前会话未连接持久化 Personal PM 档案。".into(),
            },
        ),
        ["list"] => Box::pin(format_work_list(session)).await,
        ["bench"] => engine.pm_workbench().await.map(|(_, text)| text),
        ["timeline"] => {
            let timeline = session.pm_timeline().await;
            let mut lines = vec![format!("PM Home · {:?}", timeline.state)];
            for entry in timeline.entries {
                lines.push(format!(
                    "#{} · {} · {}",
                    entry.seq,
                    sanitize_status_text(&entry.device),
                    sanitize_status_text(&entry.text)
                ));
            }
            Ok(lines.join("\n"))
        }
        ["memory"] => {
            let uid = engine
                .active_work_uid()
                .await?
                .ok_or("Select a Work to review its memory candidates.")?;
            let record = engine.status_uid(&uid).await?;
            Ok(record.memory_review_lines().join("\n"))
        }
        ["status", raw] => {
            if let Ok(work_id) = parse_work_id(raw) {
                match engine.status_id(work_id).await {
                    Ok(record) => return format_work_record_status(session, &record),
                    Err(crate::work_engine::WorkEngineError::WorkNotFound(_)) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            let record = engine
                .status_uid(&crate::work_d0::WorkUid::new(*raw)?)
                .await?;
            format_work_record_status(session, &record)
        }
        ["runs", raw] => {
            let work_id = parse_work_id(raw)?;
            let work = engine.status(work_id).await?;
            let approvals = engine.run_approvals(&work).await;
            Ok(super::work_format::format_runs(&work, &approvals))
        }
        ["focus"] => Ok(match engine.active_work() {
            Some(id) => format!("Active work: {}", id.0),
            None => engine.active_work_uid().await?.map_or_else(
                || "Active work: (none)".to_string(),
                |uid| format!("Active work: {uid}"),
            ),
        }),
        ["approvals"] => format_work_approvals(session, false).await,
        ["approvals", "--all"] => format_work_approvals(session, true).await,
        _ => Err(WORK_COMMAND_USAGE.to_string()),
    }
}

pub(super) async fn review_memory(
    engine: &WorkEngine,
    operation: &str,
    id: &str,
    rest: &[&str],
) -> Result<String, String> {
    use crate::work_d0::control::WorkControlChange;
    use kiana_session_core::work_protocol::commands::WorkCommand;
    let approve = operation == "approve";
    if (approve && rest != ["confirm"]) || (!approve && !rest.is_empty()) {
        return Err(
            "Use /work memory approve <candidate> confirm or /work memory discard <candidate>."
                .into(),
        );
    }
    let uid = engine
        .active_work_uid()
        .await?
        .ok_or("Select the Work that owns this candidate.")?;
    let work = engine.status_uid(&uid).await?;
    if engine.active_work_uid().await?.as_ref() != Some(&uid) {
        return Err("Work focus changed. Review the candidate again.".into());
    }
    let change = WorkControlChange {
        command: if approve {
            WorkCommand::MemoryCandidatePromote
        } else {
            WorkCommand::MemoryCandidateDiscard
        },
        payload: serde_json::json!({"candidate_id":id, "confirm":approve}),
        actor: "local_user".into(),
        at_ms: crate::approval_broker::now_ms(),
        command_id: uuid::Uuid::new_v4().to_string(),
        submission: None,
    };
    engine
        .apply_control_record(&work, change)
        .await
        .map_err(|e| e.to_string())?;
    Ok(if approve {
        "Saved to project memory."
    } else {
        "Memory candidate discarded."
    }
    .into())
}

pub(super) async fn create_and_focus(engine: &WorkEngine, rest: &[&str]) -> Result<String, String> {
    let Creation {
        objective,
        criteria,
        must_not,
    } = parse_work_create(rest)?;
    let header = engine
        .create_with_contract(objective, criteria, vec![], must_not)
        .await?;
    engine.focus(header.work_id).await.map_err(|error| {
        format!(
            "Created Work {}, but could not focus it: {error}. Use /work use {}.",
            header.work_id.0, header.work_id.0
        )
    })?;
    if !restrictions(&header.control).is_empty() {
        return Ok(format_work_header(&header, engine.active_work()));
    }
    Ok(format!(
        "Created work {} ({})\n  uid: {}\n  state: {}",
        header.work_id.0,
        sanitize_status_text(&header.objective),
        header.work_uid,
        header.state.as_str()
    ))
}

pub(super) struct Creation {
    pub objective: String,
    pub criteria: Vec<String>,
    pub must_not: Vec<String>,
}

pub(super) fn restrictions(control: &crate::work_d0::control::WorkControl) -> Vec<String> {
    let Some(goal) = control.goal_contract.as_ref() else {
        return vec![];
    };
    goal.must_not()
        .values()
        .map(|item| {
            format!(
                "  {} · 意图 v{} · {}",
                sanitize_status_text(item.id.as_str()),
                control.intent_revision,
                sanitize_status_text(item.text())
            )
        })
        .collect()
}

// Only this user command can retire a prohibition. Never grant this
// capability to a worker or infer permission from a planner response.
async fn relax(
    session: &AgentSession,
    id: &str,
    clause: &str,
    intent: &str,
) -> Result<String, String> {
    use crate::work_d0::{
        ConversationId,
        ledger::{DurableWorkLedgerV3, LedgerChange, LedgerRequest},
    };
    let intent = intent.parse::<u64>().map_err(|_| WORK_COMMAND_USAGE)?;
    let id = parse_work_id(id)?;
    let engine = session.work_engine();
    let record = engine.status_id(id).await?;
    let store = session
        .durable_work_store()
        .ok_or("No durable store available")?;
    let owner = session.session_id();
    if let Some(current) = record.current {
        let ledger = DurableWorkLedgerV3::new(store.root(), &owner);
        ledger
            .commit_async(
                current.revision,
                LedgerChange::RelaxProhibition {
                    request: LedgerRequest {
                        work_uid: current.work_uid,
                        caller: ConversationId(owner),
                        expected: current.revision,
                    },
                    clause: clause.to_string(),
                    intent,
                },
            )
            .await
            .map_err(|e| e.to_string())?;
    } else {
        let header = record.legacy.ok_or("Work has no header")?;
        store
            .relax_prohibition(&owner, &header, clause.to_owned(), intent)
            .await
            .map_err(|e| e.to_string())?;
    }
    session.invalidate_work_control_scope();
    let updated = engine.status_id(id).await?;
    Ok(format!(
        "{}\n已撤销 {}。请按新约定重新验收。",
        format_work_record_status(session, &updated)?,
        sanitize_status_text(clause)
    ))
}

// Keep the original word-based parser for commands with spaces and reject
// empty flags so that a missing protected path never drops a restriction.
fn parse_work_create(rest: &[&str]) -> Result<Creation, String> {
    use crate::work_d0::control::protection;
    let flag = |word: &&str| matches!(*word, "--accept" | "--protect" | "--must-not");
    let end = rest.iter().position(flag).unwrap_or(rest.len());
    if end == 0 {
        return Err(WORK_COMMAND_USAGE.into());
    }
    let mut result = Creation {
        objective: rest[..end].join(" "),
        criteria: vec![],
        must_not: vec![],
    };
    let mut rest = &rest[end..];
    while let Some((option, tail)) = rest.split_first() {
        let end = tail.iter().position(flag).unwrap_or(tail.len());
        if end == 0 {
            return Err(WORK_COMMAND_USAGE.into());
        }
        let value = tail[..end].join(" ");
        match *option {
            "--protect" => result.must_not.push(protection::clause(&value)?),
            "--must-not" => result.must_not.push(value),
            _ => result.criteria.push(value),
        }
        rest = &tail[end..];
    }
    Ok(result)
}

/// Strip only the command prefix. Splitting the payload on whitespace
/// would silently rewrite test names, error signatures and receipt IDs.
fn argument<'a>(args: &mut &'a str) -> Result<&'a str, String> {
    let text = args.trim_start();
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let word = &text[..end];
    if word.is_empty() {
        return Err(WORK_COMMAND_USAGE.into());
    }
    *args = text[end..].trim_start();
    Ok(word)
}

async fn observe(session: &AgentSession, mut args: &str) -> Result<String, String> {
    argument(&mut args)?;
    let mode = argument(&mut args)?;
    let work = parse_work_id(argument(&mut args)?)?;
    let run = crate::subagent::RunId::new(argument(&mut args)?);
    let view = match mode {
        "mark" => {
            let request = serde_json::from_str(args)
                .map_err(|_| "请提供测试、环境、原错误、来源、截止条件和样本量的 JSON 对象。")?;
            session.mark_work_recurrence(work, &run, request).await?
        }
        "import" => {
            let samples =
                serde_json::from_str(args).map_err(|_| "请提供已有 CI 观察记录的 JSON 数组。")?;
            session.import_work_recurrence(work, &run, samples).await?
        }
        "show" if args.is_empty() => session.show_work_recurrence(work, &run).await?,
        _ => {
            return Err("用法 /work observe mark|import|show <Work 编号> <Run 编号> [JSON]".into());
        }
    };
    Ok(view.render())
}

async fn paired(session: &AgentSession, mut args: &str) -> Result<String, String> {
    argument(&mut args)?;
    let mode = argument(&mut args)?;
    let work = parse_work_id(argument(&mut args)?)?;
    let view = match mode {
        "freeze" => {
            let plan = serde_json::from_str(args)
                .map_err(|_| "请提供包含基线、样例、实现路径和断言的 JSON 对象。")?;
            session.freeze_work_paired_check(work, plan).await?
        }
        "verify" => {
            let receipts =
                serde_json::from_str(args).map_err(|_| "请提供基线和候选回执引用的 JSON 对象。")?;
            session.verify_work_paired_check(work, receipts).await?
        }
        "show" if args.is_empty() => session.show_work_paired_check(work).await?,
        _ => return Err("用法 /work paired freeze|verify|show <Work 编号> [JSON]".into()),
    };
    Ok(view.render())
}
