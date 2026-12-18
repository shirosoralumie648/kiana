//! Separate PM Home marker, checkpoint ownership and bounded Work inventory.

use super::*;
use crate::subagent::work_store::WorkLifecycle;

pub(super) fn home_marker(entry: &SessionEntry) -> bool {
    let SessionEntry::Custom(marker) = entry else {
        return false;
    };
    engine_focus(entry) == Some(None)
        && focus_work_uid(entry).is_none()
        && marker
            .data
            .as_ref()
            .and_then(|data| data.get("pmHome"))
            .and_then(JsonValue::as_bool)
            == Some(true)
}

pub(crate) fn personal_home<'a>(mut newest_first: impl Iterator<Item = &'a SessionEntry>) -> bool {
    newest_first
        .find(|entry| focus_work_id(entry).is_some())
        .is_some_and(home_marker)
}

pub(crate) fn home_checkpoint_uid(conversation_id: &str) -> String {
    format!("pm-home:{conversation_id}")
}

/// A bounded, data-only inbox. Never include another Work's messages, tool
/// output, credentials or unredacted transcripts in the PM's Home context.
pub(crate) fn home_attachment(
    mut headers: Vec<WorkHeader>,
    manager: &SessionManager,
    engagement: kiana_config::settings::WorkEngagementSettings,
    view: Option<&crate::personal_home::portfolio::DeskView>,
) -> String {
    let preferences = crate::personal_home::session_root(manager)
        .and_then(|root| crate::personal_home::load(&root).ok().flatten())
        .map(|profile| profile.preferences)
        .unwrap_or_default();
    let limit = usize::from(preferences.inbox);
    // Actionable decisions must survive a burst of newer completed work.
    headers.sort_by_key(|item| {
        let priority = match item.state {
            WorkLifecycle::AwaitingApproval | WorkLifecycle::NeedsManualReconciliation => 0,
            WorkLifecycle::Submitted | WorkLifecycle::Rejected => 1,
            WorkLifecycle::Running | WorkLifecycle::Open => 2,
            _ => 3,
        };
        (
            priority,
            std::cmp::Reverse((item.updated_at_ms, item.work_id.0)),
        )
    });
    let mut text = format!(
        "<pm-home source=\"user_data\" total=\"{}\" omitted=\"{}\" route-policy=\"{}\" project-pm-budget=\"{}\" report-style=\"{}\">\n",
        headers.len(),
        headers.len().saturating_sub(limit),
        engagement.policy.as_str(),
        engagement.project_pm_budget,
        preferences.report.as_str(),
    );
    for item in headers.into_iter().take(limit) {
        text.push_str(&format!(
            "Work {} [{}] runs={}: {}\n",
            item.work_id.0,
            item.state.as_str(),
            item.runs.len(),
            escape_xml(&bound(&item.objective, 160))
        ));
        if item.state.as_str() == "submitted"
            && let Some(run) = item.tip_run()
        {
            text.push_str(&format!(
                "submitted run_id: {}\n",
                escape_xml(&run.run_id.0)
            ));
        }
        if let Some(report) = project_report(manager, &item) {
            text.push_str(&report.render());
            text.push('\n');
        }
    }
    if let Some(view) = crate::personal_home::portfolio::desk_attachment(manager, limit, view) {
        text.push_str(&view);
        text.push('\n');
    }
    text.push_str("</pm-home>");
    text
}
