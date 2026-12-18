//! Convert per-event history and Work metadata into timeline views.
use super::*;

pub(super) fn timeline_entry_from_session(
    entry: &SessionEntry,
    base_identity: &ExecutionIdentity,
) -> Option<TimelineEntryView> {
    let id = entry.id().to_owned();
    let timestamp = entry.timestamp().map(str::to_owned);
    let mut identity = base_identity.clone().with_event_id(&id);
    match entry {
        SessionEntry::Message(msg) => match msg.message.as_standard()? {
            Message::User(user) => {
                let summary = match &user.content {
                    UserContent::Text(text) => truncate_utf8(text.trim(), 200),
                    UserContent::Blocks(blocks) => blocks
                        .iter()
                        .find_map(|block| match block {
                            UserContentBlock::Text(text) => {
                                Some(truncate_utf8(text.text.trim(), 200))
                            }
                            UserContentBlock::Image(_) => None,
                        })
                        .unwrap_or_else(|| "[image]".to_owned()),
                };
                Some(TimelineEntryView {
                    id,
                    kind: TimelineEntryKind::UserTurn,
                    timestamp,
                    summary,
                    status: Some("recorded".to_owned()),
                    identity,
                    evidence_refs: Vec::new(),
                    steerable: false,
                })
            }
            Message::Assistant(assistant) => {
                let summary = assistant
                    .content
                    .iter()
                    .find_map(|block| match block {
                        AssistantContentBlock::Text(text) if !text.text.trim().is_empty() => {
                            Some(truncate_utf8(text.text.trim(), 200))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| "Assistant turn".to_owned());
                Some(TimelineEntryView {
                    id,
                    kind: TimelineEntryKind::AssistantTurn,
                    timestamp,
                    summary,
                    status: Some("recorded".to_owned()),
                    identity,
                    evidence_refs: Vec::new(),
                    steerable: false,
                })
            }
            Message::ToolResult(result) => {
                identity = identity.with_tool_call_id(&result.tool_call_id);
                Some(TimelineEntryView {
                    id,
                    kind: TimelineEntryKind::ToolCall,
                    timestamp,
                    summary: result.tool_name.clone(),
                    status: Some(if result.is_error { "failed" } else { "ok" }.to_owned()),
                    identity,
                    evidence_refs: Vec::new(),
                    steerable: false,
                })
            }
            Message::System(_) => None,
        },
        SessionEntry::Compaction(compaction) => Some(TimelineEntryView {
            id,
            kind: TimelineEntryKind::Compaction,
            timestamp,
            summary: truncate_utf8(compaction.summary.trim(), 200),
            status: Some("compacted".to_owned()),
            identity,
            evidence_refs: Vec::new(),
            steerable: false,
        }),
        SessionEntry::Custom(custom) => custom_entry(custom, id, timestamp, identity),
        _ => None,
    }
}

fn custom_entry(
    custom: &kiana_session_core::session_manager::CustomEntry,
    id: String,
    timestamp: Option<String>,
    mut identity: ExecutionIdentity,
) -> Option<TimelineEntryView> {
    let data = custom.data.as_ref();
    if let Some(uid) = data.and_then(|d| d["workUid"].as_str()) {
        identity = identity.with_work_uid(uid);
    }
    if let Some(run_id) = data.and_then(|d| d["runId"].as_str()) {
        identity = identity.with_run_id(run_id);
    }
    let (kind, summary, status, steerable) = match custom.custom_type.as_str() {
        "kiana.work.verification" => (
            TimelineEntryKind::Verification,
            format!(
                "Verification: {}",
                data.and_then(|d| d["verdict"].as_str())
                    .unwrap_or("unverified")
            ),
            data.and_then(|d| d["verdict"].as_str()).map(str::to_owned),
            false,
        ),
        "kiana.work.focus" => (
            TimelineEntryKind::WorkFocus,
            match data.and_then(|d| d["workUid"].as_str()) {
                Some(uid) => format!("Focused Work {uid}"),
                None => "Cleared Work focus".to_owned(),
            },
            Some("applied".to_owned()),
            false,
        ),
        "kiana.work.engagement_route" => (
            TimelineEntryKind::Decision,
            route_summary(data?),
            data.and_then(|d| d["event"].as_str()).map(str::to_owned),
            false,
        ),
        "kiana.work.project-pm.v1" | "kiana.work.sub-pm.v1" => {
            let data = data?;
            let role = if custom.custom_type == "kiana.work.project-pm.v1" {
                "Project PM"
            } else {
                "Sub-PM"
            };
            let action = data["action"].as_str().unwrap_or("unknown");
            let phase = data["phase"].as_u64().unwrap_or(1);
            let mut summary = format!("{role} · phase {phase} · {action}");
            for key in ["workerStatus", "acceptanceStatus", "verificationStatus"] {
                if let Some(value) = data[key].as_str() {
                    summary.push_str(&format!(" · {key}={value}"));
                }
            }
            (
                TimelineEntryKind::Decision,
                summary,
                Some(action.to_owned()),
                false,
            )
        }
        "kiana.approval.request" | "kiana.approval.decision" => (
            TimelineEntryKind::Approval,
            custom.custom_type.clone(),
            data.and_then(|d| d["decision"].as_str()).map(str::to_owned),
            false,
        ),
        "cockpit.decision" => (
            TimelineEntryKind::Decision,
            data.and_then(|d| d["summary"].as_str())
                .unwrap_or("Decision recorded")
                .to_owned(),
            Some("recorded".to_owned()),
            data.and_then(|d| d["steerable"].as_bool()).unwrap_or(false),
        ),
        _ => return None,
    };
    let evidence_refs = data
        .and_then(|d| d.get("evidence_refs"))
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let evidence_id = item
                .as_str()
                .or_else(|| item.get("id").and_then(serde_json::Value::as_str))?;
            Some(crate::projections::TimelineEvidenceLink {
                evidence_id: evidence_id.to_owned(),
                path: item
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                artifact_uri: item
                    .get("artifact_uri")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                source: RelationSource::Recorded,
                stale: false,
            })
        })
        .collect();
    Some(TimelineEntryView {
        id,
        kind,
        timestamp,
        summary,
        status,
        identity,
        evidence_refs,
        steerable,
    })
}

/// Keep historical decisions readable and separate a recommendation from
/// the route selected by user policy and the available worker capabilities.
fn route_summary(data: &serde_json::Value) -> String {
    let suggested = data["recommendation"].as_str();
    let route = data["effectiveRoute"]
        .as_str()
        .or(suggested)
        .unwrap_or("unknown");
    let mut summary = format!("Engagement route · {route}");
    if let Some(original) = suggested.filter(|original| *original != route) {
        summary.push_str(&format!(" (recommended {original})"));
    }
    if let Some(handoff) = data["handoff"].as_str() {
        summary.push_str(&format!(" · {handoff}"));
    }
    summary
}
