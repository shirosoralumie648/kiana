//! Recover only the active branch's audited decisions. Ledger-backed goal and
//! acceptance stay authoritative even when the UI reconnects or changes sessions.
use super::*;

#[derive(Default)]
pub(super) struct WorkProjections {
    pub routing: Option<DynamicRouting>,
    pub local_repair: Option<LocalRepair>,
    pub deadlock: Option<DeadlockDetected>,
    pub failure: Option<FailureEvent>,
    pub compile_reports: HashMap<String, CompileReport>,
    pub latest_compile: Option<String>,
}

impl WorkProjections {
    pub(super) fn from_branch(session: &AgentSession) -> HashMap<String, Self> {
        let owner = session.session_id();
        let mut all = HashMap::<String, Self>::new();
        for entry in session.session_manager().get_branch(None) {
            let SessionEntry::Custom(entry) = entry else {
                continue;
            };
            let Some(data) = entry.data else { continue };
            let Some(uid) = data["workUid"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            if data.get("sessionId").is_some_and(|v| v != &owner) {
                continue;
            }
            match entry.custom_type.as_str() {
                "kiana.work.engagement_route" if data["event"] == "planned" => {
                    if let Some(route) = routing(&data) {
                        all.entry(uid.to_owned()).or_default().routing = Some(route);
                    }
                }
                "kiana.work.compile" if data["sessionId"] == owner => {
                    if let Ok(report) =
                        serde_json::from_value::<CompileReport>(data["report"].clone())
                        && report.work_uid == uid
                        && !report.run_id.is_empty()
                        && data["runId"] == report.run_id
                    {
                        let view = all.entry(uid.to_owned()).or_default();
                        view.latest_compile = Some(report.run_id.clone());
                        view.compile_reports.insert(report.run_id.clone(), report);
                    }
                }
                _ => {}
            }
        }
        all
    }
}

fn routing(data: &Value) -> Option<DynamicRouting> {
    let strategy = match data["effectiveRoute"].as_str()? {
        "project_governance" => RoutingStrategy::PmWorkers,
        "direct_worker" | "agent_delegation" => RoutingStrategy::SingleAgent,
        _ => return None,
    };
    let fallback_reason = (strategy == RoutingStrategy::SingleAgent)
        .then(|| {
            data["reasons"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|value| {
                    value.len() <= 64
                        && value
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                .take(8)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|text| !text.is_empty());
    Some(DynamicRouting {
        strategy: strategy.into(),
        fallback_reason,
    })
}
