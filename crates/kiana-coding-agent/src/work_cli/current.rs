//! Merge legacy display metadata with the authoritative v3 Work projection.

use kiana_session::work_d0::ledger::WorkLedgerV3;
use kiana_session::work_engine::WorkEngineRecord;
use serde_json::{Value, json};

pub(super) fn state(record: &WorkEngineRecord) -> &'static str {
    if let Some(current) = &record.current {
        current.lifecycle.as_str()
    } else {
        record.legacy.as_ref().expect("Work record").state.as_str()
    }
}

pub(super) fn summarize(record: &WorkEngineRecord) -> Value {
    let mut data = record.legacy.as_ref().map_or_else(
        || {
            json!({
                "workId": null,
                "workUid": record.uid.0,
                "objective": "",
                "createdAtMs": null,
                "updatedAtMs": null,
                "runCount": 0,
                "referenceOnly": false,
                "forkedFrom": null,
            })
        },
        super::summary,
    );
    if let Some(current) = &record.current {
        let legacy = record.legacy.as_ref();
        let new_runs = [
            current.run_terminal.as_ref().map(|run| &run.run_id),
            current.active_run.as_ref(),
        ]
        .into_iter()
        .flatten()
        .filter(|id| legacy.is_none_or(|legacy| !legacy.runs.contains_key(&id.0)))
        .count();
        data["state"] = json!(current.lifecycle.as_str());
        data["detached"] = json!(current.detached);
        data["activeRunId"] = json!(current.active_run);
        data["runCount"] = json!(legacy.map_or(0, |legacy| legacy.runs.len()) + new_runs);
        if let Some(objective) = &current.control.objective {
            data["objective"] = json!(objective);
        }
        if let Some(change) = &current.control.last_change {
            data["updatedAtMs"] = json!(change.at_ms);
        }
    }
    data
}

pub(super) fn show_record(record: &WorkEngineRecord) -> Value {
    let Some(current) = &record.current else {
        return super::show(record.legacy.as_ref().expect("Work record"));
    };
    let mut data = summarize(record);
    let legacy = record.legacy.as_ref().map(super::show);
    data["schemaVersion"] = json!(1);
    data["acceptance"] = legacy
        .as_ref()
        .map_or_else(|| json!([]), |legacy| legacy["acceptance"].clone());
    if let Some(proof) = &current.control.acceptance.proof {
        data["acceptanceVerdict"] = json!({
            "verdict": proof.verdict,
            "workspaceRevision": proof.workspace_revision,
            "evidenceRefs": current.control.acceptance.evidence_refs,
            "reasons": proof.reasons,
        });
    }
    let mut runs = legacy
        .and_then(|mut legacy| legacy["runs"].take().as_array().cloned())
        .unwrap_or_default();
    for projection in run_projections(current) {
        let id = &projection["runId"];
        if let Some(existing) = runs.iter_mut().find(|run| &run["runId"] == id) {
            if existing["terminal"] != projection["terminal"]
                || existing["result"]["status"] != projection["result"]["status"]
            {
                *existing = projection;
            }
        } else {
            runs.push(projection);
        }
    }
    data["runs"] = json!(runs);
    data
}

fn run_projections(current: &WorkLedgerV3) -> impl Iterator<Item = Value> {
    let terminal = current
        .run_terminal
        .as_ref()
        .map(|run| run_projection(&run.run_id.0, Some(run.outcome.as_str())));
    terminal.into_iter().chain(
        current
            .active_run
            .as_ref()
            .map(|run| run_projection(&run.0, None)),
    )
}

fn run_projection(run_id: &str, status: Option<&str>) -> Value {
    json!({
        "runId": run_id,
        "terminal": status.is_some(),
        "startedAtMs": null,
        "finishedAtMs": null,
        "evidenceCount": 0,
        "acceptanceStatus": null,
        "result": status.map(|status| json!({"status": status, "evidence": []})),
    })
}
