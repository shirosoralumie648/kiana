use crate::AgentSession;
use crate::work_d0::WorkUid;
use crate::work_engine::{ComparisonRequest, HistoryLocation, HistoryNote, WorkEngine};
use serde::Serialize;

const HELP: &str = "Usage: /work run-log <work> [revision] | /work run-log <work> goal <goal> [revision] | /work run-original <work> <run> <sequence> | /work run-compare <work> <JSON request> | /work rework-brief <work> | /work run-annotate <work> <view revision> <JSON note>";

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
