//! Work queries are the only handlers shared with strict headless sessions.
//! Mutating handlers require an explicit command in a write-capable session.

use super::*;
use crate::work_engine::WorkEngine;

/// `/work` 的用法错误文本（print 模式写 stderr，TUI 显示在状态区）。
pub const WORK_COMMAND_USAGE: &str = concat!(
    "Usage: /work [home | team [history [export | clear confirm]|list|show|--json|templates|skills|flat|brief|new|delivery|export|import|run|apply]",
    " | share <note> | offer <device> <project> <goal> --accept <criterion> | incoming | outbox | receive <id> | share-result <id>",
    " | personal [set <topic> <text> | until <days> <topic> <text> | forget <topic>]",
    " | agenda [add <date> <text> | change <id> <date> <text> | done <id> | reopen <id> | remove <id>]",
    " | brief [send <key> | share <key> | discard <key>]",
    " | portfolio [<project-or-handoff>] | take <id> | reconcile <id> | result <id> | decision <id> [--reply <key> <answer>]",
    " | profile [report brief|balanced|detailed | inbox 1..24 | reset | share | shared | apply <id> <local-revision>]",
    " | set-budget <id> <turns> <tokens> | skills [diff|eval|approve|rollback|review <id>] | timeline | bench | list | memory [approve <id> confirm | discard <id>]",
    " | create <objective> [--accept <criterion>]... | focus [id] | use <id>",
    " | status [id] | runs <id> | submit <id> | verify <id>",
    " | rework <id> [reason] | close <id> | archive <id> | fork <id>",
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
        ["set-budget", id, turns, tokens] => change_budget(session,id,turns,tokens).await,
        ["skills", rest @ ..] => session.pmp_skills_command(rest).await,
        ["profile", rest @ ..] => session.update_pm_preferences(rest),
        ["personal", rest @ ..] => session.personal_facts(rest),
        ["agenda", rest @ ..] => session.personal_agenda(rest),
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
        _ => return None,
    })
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

pub(super) async fn execute_work_read(
    session: &AgentSession,
    parts: &[&str],
) -> Result<String, String> {
    let engine = session.work_engine();
    match parts {
        [] | ["status"] => format_work_status(session).await,
        ["team"] => {
            let base = crate::personal_home::team::command(session, "team").await?;
            let history = session.performance_command(&[]).await.unwrap_or_else(|e| e);
            Ok(format!("{base}\n\n{history}"))
        }
        ["portfolio"] => session.desk_summary(),
        ["portfolio", target] => session.desk_summary_for(Some(target)),
        ["incoming"] => session.desk_transfer(parts).await,
        ["outbox"] => session.desk_outbox().await,
        ["personal"] => session.personal_facts(&[]),
        ["agenda"] => session.personal_agenda(&[]),
        ["profile"] => Ok(
            match session.personal_pm_identity().map_err(|e| e.to_string())? {
                Some(profile) => profile.display(),
                None => "当前会话未连接持久化 Personal PM 档案。".into(),
            },
        ),
        ["list"] => format_work_list(session).await,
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
    let (objective, criteria) = parse_work_create(rest)?;
    let header = engine.create(objective, criteria).await?;
    engine.focus(header.work_id).await.map_err(|error| {
        format!(
            "Created Work {}, but could not focus it: {error}. Use /work use {}.",
            header.work_id.0, header.work_id.0
        )
    })?;
    Ok(format!(
        "Created work {} ({})\n  uid: {}\n  state: {}",
        header.work_id.0,
        sanitize_status_text(&header.objective),
        header.work_uid,
        header.state.as_str()
    ))
}
