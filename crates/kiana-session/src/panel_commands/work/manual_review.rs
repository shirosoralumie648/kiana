//! Interactive Work delivery review. Confirmation uses the revision shown to the user.

use super::*;

pub(super) async fn execute(
    engine: &WorkEngine,
    operation: &str,
    id: &str,
    rest: &[&str],
) -> Result<String, String> {
    let id = parse_work_id(id)?;
    match (operation, rest) {
        ("review-delivery", []) => review_delivery(engine, id).await,
        ("accept-reviewed", [revision, reason @ ..]) => {
            let revision = revision
                .parse()
                .map_err(|_| "Expected the reviewed Work revision.")?;
            accept_reviewed(engine, id, revision, &reason.join(" ")).await
        }
        _ => Err(WORK_COMMAND_USAGE.into()),
    }
}

async fn review_delivery(
    engine: &WorkEngine,
    id: crate::subagent::WorkId,
) -> Result<String, String> {
    let work = engine.status_id(id).await?;
    let proof = engine
        .verify_record(&work, &[], crate::approval_broker::now_ms())
        .await
        .map_err(|error| error.to_string())?;
    let reasons = proof
        .reasons
        .iter()
        .map(|reason| sanitize_status_text(reason))
        .collect::<Vec<_>>()
        .join("\n");
    let Some(review) = proof.manual_review.as_ref() else {
        return Ok(format!(
            "Work {}: {}\n{reasons}",
            id.0,
            proof.verdict.as_str()
        ));
    };
    let latest = engine.status_id(id).await?;
    let header = latest
        .projected_header()
        .ok_or("Work has no retained Run.")?;
    if header.state != crate::subagent::work_store::WorkLifecycle::Submitted
        || header.control.manual_review_key() != Some(&review.key)
        || header.control.acceptance.proof.as_ref() != Some(&proof)
    {
        return Err("The candidate changed. Review the delivery again.".into());
    }
    let answer = header
        .tip_run()
        .and_then(|run| run.terminal_result())
        .and_then(|result| crate::acceptance::terminal_answer(&result.terminal))
        .and_then(|answer| answer.as_str())
        .ok_or("The reviewed reply is unavailable.")?;
    Ok(format!(
        "Work {} · Run {} · revision {}\n{}\n\nWorker reply\n{answer}\n\n{reasons}\n\n/work accept-reviewed {} {} <reason>",
        id.0,
        sanitize_status_text(&review.key.run_id),
        header.revision,
        sanitize_status_text(&header.objective),
        id.0,
        header.revision,
    ))
}

async fn accept_reviewed(
    engine: &WorkEngine,
    id: crate::subagent::WorkId,
    revision: u64,
    reason: &str,
) -> Result<String, String> {
    use crate::work_d0::control::WorkControlChange;
    use kiana_session_core::work_protocol::commands::WorkCommand;
    let record = engine.status_id(id).await?;
    let header = record
        .projected_header()
        .ok_or("Work has no retained Run.")?;
    if header.revision != revision {
        return Err("This Work revision has changed. Review the delivery again.".into());
    }
    let key = header
        .control
        .manual_review_key()
        .ok_or("No eligible manual review for this Work.")?;
    engine
        .apply_control_record(
            &record,
            WorkControlChange {
                command: WorkCommand::AcceptanceAcceptUnverified,
                payload: serde_json::json!({"confirm": true, "reason_code": reason}),
                actor: "local-user".into(),
                at_ms: crate::approval_broker::now_ms(),
                command_id: uuid::Uuid::new_v4().to_string(),
                submission: Some(key.clone()),
            },
        )
        .await
        .map_err(|error| error.to_string())?;
    Ok(format!(
        "Work {}: accepted by you · automatic verification incomplete",
        id.0
    ))
}
