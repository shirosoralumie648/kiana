//! The dispatcher resolves an alias twice (at registration and admission).
//! No workspace path, environment variable or command comes from the relay.
use super::journal::Entry;
use super::*;
use kiana_protocol::mesh_sync::relay::work::WorkDispatch;
use kiana_server::daemon::dispatch_approvals;
use sha2::{Digest, Sha256};

pub(super) struct Active {
    pub child: tokio::process::Child,
    pub project: String,
    pub ticket: String,
    pub inbox: ApprovalInbox,
    pub cards: Vec<WorkApproval>,
    pub invalid_cards: std::collections::BTreeSet<String>,
    pub sent_cards: std::collections::BTreeSet<String>,
    pub expires: u64,
}

impl Active {
    pub fn running(&self) -> WorkMessage {
        WorkMessage::TaskStatus {
            state: WorkState::Running,
            ticket_id: self.ticket.clone(),
            project: self.project.clone(),
        }
    }

    pub async fn approvals(&mut self) -> Vec<WorkMessage> {
        let current = dispatch_approvals::pending(&self.inbox)
            .await
            .into_iter()
            .filter(|c| {
                c.ticket_id == self.ticket && c.project == self.project && c.expires_at > now_ms()
            })
            .collect::<Vec<_>>();
        merge_observed(
            &mut self.cards,
            &mut self.invalid_cards,
            &mut self.sent_cards,
            current,
            now_ms(),
        )
    }

    pub async fn decide(
        &self,
        request_id: &str,
        decision: kiana_protocol::mesh_sync::relay::work::WorkDecision,
        reason: Option<String>,
    ) -> bool {
        if self
            .cards
            .iter()
            .find(|card| card.request_id == request_id)
            .is_none_or(|card| card.instance_id.as_ref().is_none_or(|id| id.is_empty()))
        {
            return false;
        }
        if self.invalid_cards.contains(request_id) {
            return false;
        }
        let Some(card) = self.cards.iter().find(|c| c.request_id == request_id) else {
            return false;
        };
        if self.expires <= now_ms() || card.expires_at <= now_ms() {
            return false;
        }
        dispatch_approvals::decide(&self.inbox, card, decision, reason)
            .await
            .is_ok()
    }
}

// A failed poll also appears as an empty page. It cannot prove closure.
fn merge_observed(
    cards: &mut Vec<WorkApproval>,
    invalid: &mut std::collections::BTreeSet<String>,
    sent: &mut std::collections::BTreeSet<String>,
    current: Vec<WorkApproval>,
    now: u64,
) -> Vec<WorkMessage> {
    cards.retain(|card| card.expires_at > now);
    let mut updates = Vec::new();
    for card in current {
        if invalid.contains(&card.request_id) {
            continue;
        }
        match cards.iter().find(|old| old.request_id == card.request_id) {
            Some(old) if old != &card => {
                invalid.insert(card.request_id.clone());
                updates.push(WorkMessage::ApprovalClosed {
                    request_id: card.request_id,
                });
            }
            Some(_) => {
                if sent.insert(card.request_id.clone()) {
                    updates.push(WorkMessage::ApprovalRequest(card));
                }
            }
            None => {
                sent.insert(card.request_id.clone());
                updates.push(WorkMessage::ApprovalRequest(card.clone()));
                cards.push(card);
            }
        }
    }
    updates
}

pub(super) struct Plan {
    input: WorkDispatch,
    path: PathBuf,
    scope: portfolio::DeviceScope,
}

impl Config {
    pub fn plan(&self, task: &MeshTaskDispatch, device: &str) -> Result<Plan, &'static str> {
        let alias = task
            .payload
            .as_ref()
            .and_then(|p| p.get("project"))
            .and_then(Value::as_str)
            .ok_or("invalid_dispatch")?;
        let path = self
            .projects
            .get(alias)
            .ok_or("project_not_registered_or_outside_root")?;
        let live = portfolio::terminal_location(&self.root, alias)
            .map_err(|_| "project_binding_changed")?;
        if path != &live {
            return Err("project_binding_changed");
        }
        let (input, access) = self
            .ceiling
            .admit_work(task, device, now_ms(), path)
            .map_err(|e| match e {
                MeshClientError::PermissionDenied => "permission_ceiling",
                MeshClientError::PathOutsideCeiling | MeshClientError::InvalidPath => {
                    "outside_root"
                }
                _ => "invalid_dispatch",
            })?;
        Ok(Plan {
            input,
            path: live,
            scope: portfolio::DeviceScope {
                write: access.write,
                execute: access.execute,
                network: access.network,
            },
        })
    }
}

impl Plan {
    pub fn project(&self) -> &str {
        &self.input.project
    }

    pub fn reserve(
        &self,
        config: &Config,
        entry: &mut Entry,
        owner: &str,
    ) -> Result<(), &'static str> {
        // Namespacing prevents two accounts from aliasing a local ticket.
        // The consumed offer stays in the protected ledger beyond spool GC.
        let hash = Sha256::digest(format!("work-device-v1\0{owner}\0{}", entry.task_id));
        let offer = uuid::Uuid::from_slice(&hash[..16])
            .map_err(|_| "invalid_dispatch")?
            .to_string();
        let project = self.input.project.clone();
        let ticket = portfolio::enqueue_relay(
            &config.root,
            &project,
            &self.input.objective,
            self.input.acceptance_criteria.clone(),
            &offer,
            self.scope,
        )
        .map_err(|_| "duplicate_or_invalid_contract")?;
        entry.ticket_id = Some(ticket.clone());
        entry.project = Some(project.clone());
        kiana_core::tracing::info!(
            target: "kiana::executor",
            "executor_ticket_reserved task_id={} ticket_id={ticket} project={project}",
            entry.task_id
        );
        Ok(())
    }
    pub fn launch(self, config: &Config, entry: &Entry) -> Result<Active, &'static str> {
        let project = self.input.project;
        let ticket = entry.ticket_id.clone().ok_or("no_ticket")?;
        let launch = || {
            let step = portfolio::review_batch(&config.root, &[(&ticket, self.path.as_path())])
                .map_err(|_| "review_failed")?
                .into_iter()
                .next()
                .ok_or("review_failed")?;
            if step.project != project || step.wave != 1 || !step.source_projects.is_empty() {
                return Err("review_failed");
            }
            crate::work_cli::batch::card::launch_executor(
                &ticket,
                self.path,
                step,
                &config.agent,
                config.custom.as_deref(),
            )
        };
        let child = launch().inspect_err(|error| {
            kiana_core::tracing::warn!(
                target: "kiana::executor",
                "executor_launch_failed task_id={} ticket_id={ticket} project={project} error={error}",
                entry.task_id
            );
            let _ = portfolio::cancel(&config.root, &ticket);
        })?;
        let inbox = ApprovalInbox::for_ticket(config.root.clone(), ticket.clone());
        Ok(Active {
            child,
            project,
            ticket,
            inbox,
            cards: Vec::new(),
            invalid_cards: std::collections::BTreeSet::new(),
            sent_cards: std::collections::BTreeSet::new(),
            expires: entry.expires_at,
        })
    }
}

pub(super) fn reject(id: String, code: &str) -> Frame {
    Frame::TaskResult {
        task_id: id,
        status: MeshTaskStatus::Failed,
        output: None,
        error_message: Some(code.into()),
    }
}

/// An exit status cannot attest a verdict. Only the frozen contract's
/// checked ledger row can signal success. Never forward Work output, paths,
/// evidence text, local settings, tool arguments or chat here.
pub(super) fn verdict(config: &Config, entry: &Entry, interrupted: Option<&str>) -> Frame {
    let (Some(ticket), Some(project)) = (&entry.ticket_id, &entry.project) else {
        return reject(entry.task_id.clone(), "interrupted");
    };
    let view = portfolio::inspect_filtered(&config.root, Some(project)).ok();
    let row = view
        .as_ref()
        .and_then(|v| v["tickets"].as_array())
        .and_then(|rows| rows.iter().find(|r| r["id"] == *ticket));
    let accepted = row.is_some_and(|r| {
        r["state"] == "accepted" && r["outdated"] == false && r["receipt"].is_object()
    });
    let mut error = interrupted;
    if row.is_some_and(|r| r["state"] == "queued") {
        // A policy, budget, trust, charter or lease check prevented claim.
        let _ = portfolio::cancel(&config.root, ticket);
        error = error.or(Some("project_did_not_claim"));
    }
    let reason_code = row
        .and_then(|r| r["receipt"]["progress"]["reasonCode"].as_str())
        .filter(|code| kiana_pm_core::reasons::is_known(code));
    let receipt = row.filter(|r| r["receipt"].is_object()).map(|r| {
        let receipt = &r["receipt"];
        let progress = &receipt["progress"];
        let mut receipt = json!({"workId":receipt["workId"],"runId":receipt["runId"],
            "phase":receipt["phase"],"evidence":receipt["evidence"],
            "checks":progress["checks"],"toolCalls":progress["toolCalls"],
            "checkResults":progress["checkResults"],"revision":progress["revision"]});
        // 只转发已知的固定原因类别，不转发进度里的任何原始报错文本。
        if let Some(code) = reason_code {
            receipt["reasonCode"] = json!(code);
        }
        receipt
    });
    let result = WorkResult {
        ticket_id: ticket.clone(),
        state: if accepted {
            WorkState::Accepted
        } else {
            WorkState::NeedsReview
        },
        receipt,
    };
    Frame::TaskResult {
        task_id: entry.task_id.clone(),
        status: if accepted {
            MeshTaskStatus::Completed
        } else if error == Some("cancelled") {
            MeshTaskStatus::Cancelled
        } else {
            MeshTaskStatus::Failed
        },
        output: Some(json!(result)),
        error_message: (!accepted)
            .then(|| error.or(reason_code).unwrap_or("needs_review").to_owned()),
    }
}

#[cfg(test)]
mod observed_tests {
    use super::*;
    #[test]
    fn empty_poll_does_not_close_an_observed_card() {
        let card = WorkApproval {
            request_id: "r".into(),
            instance_id: None,
            ticket_id: "t".into(),
            project: "p".into(),
            work_id: 1,
            run_id: "run".into(),
            tool: "tool".into(),
            summary: "summary".into(),
            reason: "request".into(),
            expires_at: 100,
            allow_once: true,
            allow_ticket: false,
        };
        let mut cards = vec![card.clone()];
        let mut invalid = std::collections::BTreeSet::new();
        let mut sent = std::collections::BTreeSet::from(["r".to_owned()]);
        assert!(merge_observed(&mut cards, &mut invalid, &mut sent, vec![], 50).is_empty());
        assert_eq!(cards, vec![card.clone()]);
        assert!(
            merge_observed(&mut cards, &mut invalid, &mut sent, vec![card.clone()], 60).is_empty()
        );
        let mut changed = card;
        changed.summary = "different".into();
        assert!(matches!(
            &merge_observed(
                &mut cards,
                &mut invalid,
                &mut sent,
                vec![changed.clone()],
                70
            )[..],
            [WorkMessage::ApprovalClosed { .. }]
        ));
        assert!(invalid.contains("r"));
        assert!(merge_observed(&mut cards, &mut invalid, &mut sent, vec![changed], 80).is_empty());
        assert!(merge_observed(&mut cards, &mut invalid, &mut sent, vec![], 100).is_empty());
        assert!(cards.is_empty());
    }
}
