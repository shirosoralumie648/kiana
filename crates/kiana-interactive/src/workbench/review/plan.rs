use kiana_session_core::work_protocol::{
    commands::{WorkCommand, WorkCommandRequest},
    envelope::Request,
    errors::{ErrorCode, ProtocolError},
    hello::Limits,
    partitions::{PlanDiff, PlanDiffParams, PlanFrontier, PlanNodeState, PlanNodeView, WorkHeader},
};
use serde_json::{Value, json};

use super::{Confirmation, ReviewAction, command, conflict_current, line, list, request, state};

pub const PLAN_ACTIONS: [WorkCommand; 4] = [
    WorkCommand::PlanApprove,
    WorkCommand::PlanReject,
    WorkCommand::PlanForceAccept,
    WorkCommand::PlanChangeGoal,
];
pub const MAX_REVISIONS: u32 = 8;

pub struct PlanView<'a> {
    pub frontier: &'a PlanFrontier,
    pub limits: &'a Limits,
}

impl PlanView<'_> {
    pub fn render_frontier(&self) -> String {
        let frontier = self.frontier;
        let hash = line(&frontier.graph_hash);
        let mut rows = vec![format!(
            "Plan frontier · Work {} · graph_rev: {} · graph_hash: {hash}\nNodes: {}/{} complete · {} blocked",
            line(&frontier.work_uid),
            frontier.graph_rev,
            frontier.progress.completed,
            frontier.progress.total,
            frontier.progress.blocked,
        )];
        rows.extend(frontier.nodes.iter().map(|node| {
            format!(
                "{} · graph_rev: {} · graph_hash: {hash}",
                render_node(node),
                frontier.graph_rev,
            )
        }));
        rows.join("\n")
    }

    pub fn diff_request(&self, id: &str, params: &PlanDiffParams) -> Result<Request, ErrorCode> {
        if params.work_uid != self.frontier.work_uid || params.from_revision > params.to_revision {
            return Err(ErrorCode::InvalidParams);
        }
        request(id, "plan.diff", params)
    }

    pub fn render_diff(&self, diff: &PlanDiff) -> String {
        let mut body = String::new();
        let mut truncated = diff.truncated;
        let entries = diff
            .added
            .iter()
            .map(|node| format!("+ {}\n", render_node(node)))
            .chain(diff.removed.iter().map(|id| format!("- {}\n", line(id))))
            .chain(
                diff.changed
                    .iter()
                    .map(|node| format!("~ {}\n", render_node(node))),
            );
        let limit = self.limits.diff_bytes;
        for entry in entries {
            let remaining = limit - body.len();
            let end = entry.floor_char_boundary(remaining.min(entry.len()));
            body.push_str(&entry[..end]);
            if end < entry.len() {
                truncated = true;
                break;
            }
        }
        let mut heading = format!(
            "Plan diff · r{} → r{}\nSummary: {} added, {} removed, {} changed{}",
            diff.from_revision,
            diff.to_revision,
            diff.added.len(),
            diff.removed.len(),
            diff.changed.len(),
            if diff.truncated {
                " in this response"
            } else {
                ""
            },
        );
        if truncated {
            heading.push_str(&format!("\nDiff truncated · diff_bytes: {limit}"));
        }
        if let Some(reference) = &diff.summary_ref {
            heading.push_str(&format!("\nsummary_ref: {}", line(reference)));
        }
        if !body.is_empty() {
            heading.push('\n');
            heading.push_str(&body);
        }
        heading
    }

    pub fn begin_action(
        &self,
        action: WorkCommand,
        header: &WorkHeader,
        mut payload: Value,
        idempotency_key: &str,
    ) -> Result<ReviewAction<WorkCommandRequest>, ErrorCode> {
        if !PLAN_ACTIONS.contains(&action)
            || header.work_uid != self.frontier.work_uid
            || self.frontier.graph_hash.trim().is_empty()
            || line(&self.frontier.graph_hash) != self.frontier.graph_hash
            || idempotency_key.trim().is_empty()
            || !payload.is_object()
        {
            return Err(ErrorCode::InvalidParams);
        }
        let effect = match action {
            WorkCommand::PlanForceAccept => {
                payload["confirm"] = json!(true);
                payload["max_revisions"] = json!(MAX_REVISIONS);
                "Force plan approval with max_revisions=8"
            }
            WorkCommand::PlanChangeGoal => {
                payload["confirm"] = json!(true);
                "Change the Work goal"
            }
            _ => "",
        };
        let mut request = command(header, action, payload, idempotency_key);
        request.expected_graph_rev = Some(self.frontier.graph_rev);
        request.graph_hash = Some(self.frontier.graph_hash.clone());
        request.validate()?;

        if effect.is_empty() {
            return Ok(ReviewAction::Ready(request));
        }
        let prompt = format!(
            "{} · Work {} · revision {} · graph_rev {} · graph_hash {}\n{effect}",
            action.as_str(),
            line(&header.work_uid),
            header.revision,
            self.frontier.graph_rev,
            line(&self.frontier.graph_hash),
        );
        Ok(ReviewAction::Confirm(Confirmation::new(request, prompt)))
    }

    pub fn confirm(
        &self,
        confirmation: &mut Confirmation<WorkCommandRequest>,
        header: &WorkHeader,
    ) -> Result<Option<WorkCommandRequest>, ErrorCode> {
        let Some(request) = &confirmation.command else {
            return Ok(None);
        };
        if !matches!(
            request.command,
            WorkCommand::PlanForceAccept | WorkCommand::PlanChangeGoal
        ) || request.work_uid != header.work_uid
            || request.work_uid != self.frontier.work_uid
            || request.expected_revision != Some(header.revision)
            || request.expected_owner_epoch != Some(header.owner_epoch)
            || request.expected_graph_rev != Some(self.frontier.graph_rev)
            || request.graph_hash.as_deref() != Some(self.frontier.graph_hash.as_str())
        {
            confirmation.cancel();
            return Err(ErrorCode::Conflict);
        }
        Ok(confirmation.confirm())
    }

    pub fn render_conflict(error: &ProtocolError) -> Option<String> {
        let current = conflict_current(error)?;
        let mut fields = vec!["E_CONFLICT · Reload the current plan before deciding again".into()];
        for key in ["revision", "owner_epoch", "graph_rev"] {
            if let Some(value) = current.get(key).and_then(Value::as_u64) {
                fields.push(format!("current.{key}: {value}"));
            }
        }
        if let Some(hash) = current.get("graph_hash").and_then(Value::as_str) {
            fields.push(format!("current.graph_hash: {}", line(hash)));
        }
        Some(fields.join("\n"))
    }
}

fn render_node(node: &PlanNodeView) -> String {
    format!(
        "{} · {} · {} · prerequisites: {} · child_work_uid: {}",
        line(&node.node_id),
        line(&node.title),
        state(&node.state, PlanNodeState::as_str),
        list(&node.prerequisites),
        node.child_work_uid
            .as_deref()
            .map(line)
            .unwrap_or_else(|| "—".into()),
    )
}
