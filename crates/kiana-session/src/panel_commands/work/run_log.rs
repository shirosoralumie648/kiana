use crate::AgentSession;
use crate::work_d0::WorkUid;
use crate::work_engine::rework_handoff::{
    CheckSampleCandidate, CheckSampleDraft, CheckSampleSaveRequest, FollowupConfirm,
    FollowupTarget, UiFeedbackConfirmation, UiFeedbackTarget, UsageFeedbackRequest,
};
use crate::work_engine::{ComparisonRequest, HistoryLocation, HistoryNote, WorkEngine};
use serde::Serialize;

const HELP: &str = "Usage: /work run-log <work> [revision] | /work run-log <work> goal <goal> [revision] | /work run-original <work> <run> <sequence> | /work run-compare <work> <JSON request> | /work rework-brief <work> | /work rework-brief <work> usage | /work rework-brief <work> usage <run> [delivery-version] | /work rework-brief <work> samples | /work run-annotate <work> <view revision> <JSON note> | /work run-annotate <work> usage <JSON feedback> | /work run-annotate <work> followup preview <JSON target> | /work run-annotate <work> followup confirm <JSON confirmation> | /work run-annotate <work> sample preview <JSON draft> | /work run-annotate <work> sample save <JSON {previewId,sample,consent}> | /work run-annotate <work> sample delete <sample-id> | /work run-annotate <work> sample retest <sample-id> <JSON candidate>";

fn output(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_value(value)
        .map(|value| kiana_json::stringify_native(&value))
        .map_err(|error| error.to_string())
}

async fn uid(engine: &WorkEngine, raw: &str) -> Result<WorkUid, String> {
    if let Ok(work) = super::super::parse_work_id(raw) {
        return WorkUid::new(engine.status(work).await?.work_uid);
    }
    WorkUid::new(raw)
}

fn rev(raw: Option<&&str>) -> Result<Option<usize>, String> {
    raw.map(|value| {
        value
            .parse()
            .map_err(|_| "Expected a numeric view revision.".into())
    })
    .transpose()
}

pub(super) async fn read(session: &AgentSession, parts: &[&str]) -> Result<String, String> {
    let engine = session.work_engine();
    match parts {
        ["run-log"] | ["run-log", "help" | "--help"] => Ok(HELP.into()),
        ["run-log", raw] | ["run-log", raw, _] => {
            let view = engine
                .annotated_history(&uid(&engine, raw).await?, rev(parts.get(2))?)
                .await?;
            output(&serde_json::json!({
                "workUid":view.work_uid,"revision":view.revision,
                "groups":view.goals.iter().map(|goal|serde_json::json!({
                    "id":goal.id,"title":goal.title,"events":goal.events.len()
                })).collect::<Vec<_>>(),
                "timeline":view.timeline,"unresolvedNotes":view.unresolved_notes,
            }))
        }
        ["run-log", raw, "goal", group] | ["run-log", raw, "goal", group, _] => {
            let view = engine
                .annotated_history(&uid(&engine, raw).await?, rev(parts.get(4))?)
                .await?;
            let id = if *group == "unclassified" { "" } else { *group };
            let goal = view
                .goals
                .iter()
                .find(|goal| goal.id == id)
                .ok_or("Unknown goal.")?;
            let timeline: Vec<_> = view
                .timeline
                .iter()
                .filter(|entry| entry.groups.iter().any(|name| name == id))
                .collect();
            output(
                &serde_json::json!({"workUid":view.work_uid,"revision":view.revision,"goal":goal,"timeline":timeline}),
            )
        }
        ["run-original", raw, run, sequence] => {
            let sequence = sequence
                .parse()
                .map_err(|_| "Expected a numeric receipt sequence.".to_owned())?;
            let value = engine
                .history_original(
                    &uid(&engine, raw).await?,
                    &HistoryLocation {
                        run_id: (*run).into(),
                        sequence,
                    },
                )
                .await?;
            output(&value)
        }
        ["rework-brief", raw] => {
            let view = engine
                .rework_handoff(&uid(&engine, raw).await?)
                .await?
                .ok_or("No owner change request is pending for this Work.")?;
            output(&view)
        }
        ["rework-brief", raw, "usage"] => {
            output(&engine.usage_feedback(&uid(&engine, raw).await?).await?)
        }
        ["rework-brief", raw, "usage", run] | ["rework-brief", raw, "usage", run, _] => {
            let version = parts.get(4).copied();
            output(
                &engine
                    .preview_usage_feedback(&uid(&engine, raw).await?, run, version)
                    .await?,
            )
        }
        ["rework-brief", raw, "samples"] => {
            let samples = engine.list_check_samples(&uid(&engine, raw).await?).await?;
            output(&serde_json::json!({"samples": samples}))
        }
        _ => Err(HELP.into()),
    }
}

fn remainder(input: &str, fields: usize) -> &str {
    let mut input = input.trim_start();
    for _ in 0..fields {
        let Some((_, rest)) = input.split_once(char::is_whitespace) else {
            return "";
        };
        input = rest.trim_start();
    }
    input
}

pub(super) async fn with_json(
    session: &AgentSession,
    args: &str,
    parts: &[&str],
) -> Result<String, String> {
    let engine = session.work_engine();
    match parts {
        ["run-compare", raw, ..] => {
            let request: ComparisonRequest = serde_json::from_str(remainder(args, 2))
                .map_err(|_| format!("Invalid comparison JSON. {HELP}"))?;
            output(
                &engine
                    .compare_history(&uid(&engine, raw).await?, &request)
                    .await?,
            )
        }
        ["run-annotate", raw, "followup", "preview", ..] => {
            let request: FollowupTarget = serde_json::from_str(remainder(args, 4))
                .map_err(|_| format!("Invalid follow-up target JSON. {HELP}"))?;
            output(
                &engine
                    .preview_feedback_followup(&uid(&engine, raw).await?, request)
                    .await?,
            )
        }
        ["run-annotate", raw, "followup", "confirm", ..] => {
            let request: FollowupConfirm = serde_json::from_str(remainder(args, 4))
                .map_err(|_| format!("Invalid follow-up confirmation JSON. {HELP}"))?;
            output(
                &engine
                    .confirm_feedback_followup(&uid(&engine, raw).await?, request)
                    .await?,
            )
        }
        ["run-annotate", raw, "usage-ui-preview", ..] => {
            let target: UiFeedbackTarget = serde_json::from_str(remainder(args, 3))
                .map_err(|_| "Invalid feedback preview request.".to_owned())?;
            output(
                &engine
                    .preview_ui_feedback(&uid(&engine, raw).await?, target)
                    .await?,
            )
        }
        ["run-annotate", raw, "usage-ui-confirm", ..] => {
            let confirmation: UiFeedbackConfirmation = serde_json::from_str(remainder(args, 3))
                .map_err(|_| "Invalid feedback confirmation.".to_owned())?;
            output(
                &engine
                    .confirm_ui_feedback(&uid(&engine, raw).await?, confirmation)
                    .await?,
            )
        }
        ["run-annotate", raw, "usage" | "feedback", ..] => {
            let request: UsageFeedbackRequest = serde_json::from_str(remainder(args, 3))
                .map_err(|_| format!("Invalid usage feedback JSON. {HELP}"))?;
            output(
                &engine
                    .submit_usage_feedback(&uid(&engine, raw).await?, request)
                    .await?,
            )
        }
        ["run-annotate", raw, "sample", "preview", ..] => {
            let draft: CheckSampleDraft = serde_json::from_str(remainder(args, 4))
                .map_err(|_| format!("Invalid check sample draft JSON. {HELP}"))?;
            output(
                &engine
                    .preview_check_sample(&uid(&engine, raw).await?, draft)
                    .await?,
            )
        }
        ["run-annotate", raw, "sample", "save", ..] => {
            let request: CheckSampleSaveRequest = serde_json::from_str(remainder(args, 4))
                .map_err(|_| format!("Invalid check sample save JSON. {HELP}"))?;
            output(
                &engine
                    .save_check_sample(&uid(&engine, raw).await?, request)
                    .await?,
            )
        }
        ["run-annotate", raw, "sample", "delete", sample_id, ..] => {
            let deleted = engine
                .delete_check_sample(&uid(&engine, raw).await?, sample_id)
                .await?;
            output(&serde_json::json!({"deleted": deleted, "sampleId": *sample_id}))
        }
        ["run-annotate", raw, "sample", "retest", sample_id, ..] => {
            let candidate: CheckSampleCandidate = serde_json::from_str(remainder(args, 5))
                .map_err(|_| format!("Invalid check sample candidate JSON. {HELP}"))?;
            output(
                &engine
                    .retest_check_sample(&uid(&engine, raw).await?, sample_id, candidate)
                    .await?,
            )
        }
        ["run-annotate", raw, revision, ..] => {
            let expected = revision
                .parse()
                .map_err(|_| "Expected a numeric view revision.".to_owned())?;
            let note: HistoryNote = serde_json::from_str(remainder(args, 3))
                .map_err(|_| format!("Invalid annotation JSON. {HELP}"))?;
            let next = engine
                .annotate_history(&uid(&engine, raw).await?, expected, note)
                .await?;
            output(&serde_json::json!({"revision":next}))
        }
        _ => Err(HELP.into()),
    }
}

#[cfg(test)]
#[path = "run_log_tests.rs"]
mod tests;
