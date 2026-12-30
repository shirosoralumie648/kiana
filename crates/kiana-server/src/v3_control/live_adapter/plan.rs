//! Read graph versions from the same authorized Work and journal cursor as
//! the header. v2 has no journal, so its reducer saves the last graph on edit.
use super::*;
use kiana_session::work_d0::control::{PlanDisposition, PlanVersion};
use kiana_session_core::work_protocol::partitions::{
    PlanDiff, PlanFrontier, PlanNodeState, PlanNodeView, ProgressView,
};

impl LiveAdapter {
    pub(super) async fn plan_diff(
        &self,
        session: &AgentSession,
        work: &LiveWork,
        request: &Request,
        token: &CancellationToken,
    ) -> ProtocolResult<ReadData> {
        let latest = work.control().graph_revision;
        let revision = |name: &str, default: u64| -> ProtocolResult<u64> {
            match request.params.get(name) {
                None => Ok(default),
                Some(v) => v
                    .as_u64()
                    .ok_or_else(|| wire_error(ErrorCode::InvalidParams)),
            }
        };
        let to = revision("to_revision", latest)?;
        let from = revision("from_revision", to.saturating_sub(1))?;
        if from > latest || to > latest {
            return Err(wire_error(ErrorCode::NotFound));
        }
        let mut versions = HashMap::new();
        if let Some(legacy) = &work.legacy {
            for key in [from, to] {
                if let Some(plan) = legacy.control.plan_versions.get(&key) {
                    versions.insert(key, plan.clone());
                }
            }
            versions.insert(legacy.control.graph_revision, legacy.control.plan_version());
        }
        if let Some(active) = &work.current {
            let ledger = Self::ledger(session).ok_or_else(|| wire_error(ErrorCode::SessionBusy))?;
            let snapshot = ledger
                .snapshot()
                .await
                .map_err(commit_error)?
                .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
            check_cancelled(token)?;
            for entry in snapshot
                .journal
                .into_iter()
                .take_while(|e| e.journal_seq <= active.journal_cursor)
            {
                for state in entry.states {
                    let rev = state.control.graph_revision;
                    if state.work_uid == active.work_uid
                        && state.owner == active.owner
                        && (rev == from || rev == to)
                    {
                        versions.insert(rev, state.control.plan_version());
                    }
                }
            }
        }
        versions.insert(latest, work.control().plan_version());
        let graph = |revision| {
            versions
                .get(&revision)
                .map(|p| work.graph(revision, p))
                .ok_or_else(|| wire_error(ErrorCode::NotFound))
        };
        Ok(ReadData::View(value(compare(graph(from)?, graph(to)?))?))
    }
}

impl LiveWork {
    pub(super) fn plan_frontier(&self) -> PlanFrontier {
        self.graph(
            self.control().graph_revision,
            &self.control().plan_version(),
        )
    }

    fn graph(&self, revision: u64, plan: &PlanVersion) -> PlanFrontier {
        let objective = plan
            .objective
            .clone()
            .or_else(|| self.legacy.as_ref().map(|l| l.objective.clone()))
            .unwrap_or_default();
        let mut identity = json!([self.uid, revision, objective, plan.disposition]);
        if let Some(steps) = &plan.steps {
            identity
                .as_array_mut()
                .expect("the plan identity is an array literal")
                .push(json!(steps));
        }
        let state = match plan.disposition {
            PlanDisposition::Approved => PlanNodeState::Ready,
            PlanDisposition::Rejected => PlanNodeState::Blocked,
            PlanDisposition::Pending => PlanNodeState::Pending,
        };
        let mut nodes = Vec::new();
        if let Some(steps) = &plan.steps {
            for step in steps {
                let status = if state == PlanNodeState::Ready && !step.prerequisites.is_empty() {
                    PlanNodeState::Pending
                } else {
                    state
                };
                nodes.push(PlanNodeView {
                    node_id: step.node_id.clone(),
                    title: step.title.clone(),
                    state: status.into(),
                    prerequisites: step.prerequisites.clone(),
                    child_work_uid: None,
                });
            }
        } else if !objective.is_empty() {
            nodes.push(PlanNodeView {
                node_id: self.uid.clone(),
                title: objective,
                state: state.into(),
                prerequisites: Vec::new(),
                child_work_uid: None,
            });
        }
        let total = nodes.len() as u32;
        PlanFrontier {
            work_uid: self.uid.clone(),
            graph_rev: revision,
            graph_hash: digest(&identity),
            nodes,
            progress: ProgressView {
                completed: 0,
                total,
                blocked: if state == PlanNodeState::Blocked {
                    total
                } else {
                    0
                },
            },
        }
    }
}

fn compare(old: PlanFrontier, new: PlanFrontier) -> PlanDiff {
    let prior: HashMap<_, _> = old.nodes.iter().map(|node| (&node.node_id, node)).collect();
    let mut result = PlanDiff {
        from_revision: old.graph_rev,
        to_revision: new.graph_rev,
        added: vec![],
        removed: vec![],
        changed: vec![],
        truncated: false,
        summary_ref: None,
    };
    let ids: HashSet<_> = new.nodes.iter().map(|node| node.node_id.as_str()).collect();
    result.removed = old
        .nodes
        .iter()
        .filter(|node| !ids.contains(node.node_id.as_str()))
        .map(|node| node.node_id.clone())
        .collect();
    for node in new.nodes {
        match prior.get(&node.node_id) {
            None => result.added.push(node),
            Some(previous) if **previous != node => result.changed.push(node),
            _ => {}
        }
    }
    result
}
