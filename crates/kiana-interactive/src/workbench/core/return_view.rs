use std::collections::HashMap;

use kiana_session_core::work_protocol::{
    errors::{ErrorCode, ProtocolError},
    foreground::{ForegroundSnapshot, WorkForegroundView},
    manifest,
    partitions::{
        AcceptanceSnapshot, DetailKind, DetailReadParams, DetailReadResponse, DetailView,
        EvidenceHandle, FactVersion, ReadParams, ReadResult, Receipt, ReturnView,
        ReturnViewResponse, WorkReadParams,
    },
};
use kiana_tui::sanitizer::sanitize_single_line;

use super::label;
use super::source::request;
use super::store::Workbench;

pub enum ReturnSegment<'a> {
    UnseenReceipts(&'a [Receipt]),
    Acceptance(&'a [AcceptanceSnapshot]),
    Environment(&'a [EvidenceHandle]),
    StaleFacts(&'a [FactVersion]),
}

pub struct ReturnViewPanel {
    wire: ReturnView,
    details: HashMap<String, EvidenceHandle>,
}

impl ReturnViewPanel {
    pub fn new(wire: ReturnView) -> Self {
        Self {
            wire,
            details: HashMap::new(),
        }
    }

    pub fn wire(&self) -> &ReturnView {
        &self.wire
    }

    /// Preserve the server's ordering when choosing which Work to return to.
    pub fn first_work(snapshot: &ForegroundSnapshot) -> Option<&WorkForegroundView> {
        snapshot.work_views.first()
    }

    pub async fn load(workbench: &Workbench, work_uid: &str) -> Result<Self, ProtocolError> {
        let params = WorkReadParams {
            work_uid: work_uid.into(),
            page: ReadParams::default(),
        };
        let value = workbench
            .read(request(
                format!("return:{work_uid}"),
                "return_view.get",
                &params,
            )?)
            .await?;
        // WP21 recordings may omit last_decision when there is no decision.
        if has_extra_fields("ReturnView", &value["view"])
            || has_extra_fields("ReturnWorkRef", &value["view"]["work"])
        {
            return Err(ProtocolError::new(ErrorCode::InvalidParams));
        }
        let response: ReturnViewResponse = serde_json::from_value(value)
            .map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))?;
        match response {
            ReadResult::View(result) if result.view.work.work_uid == work_uid => {
                Ok(Self::new(result.view))
            }
            _ => Err(ProtocolError::new(ErrorCode::InvalidParams)),
        }
    }

    pub async fn inspect_evidence(
        &mut self,
        workbench: &Workbench,
        evidence_id: &str,
    ) -> Result<&EvidenceHandle, ProtocolError> {
        if !self
            .wire
            .work
            .evidence_staleness
            .iter()
            .any(|item| item.evidence_id == evidence_id)
        {
            return Err(ProtocolError::new(ErrorCode::NotFound));
        }
        let params = DetailReadParams {
            kind: DetailKind::Evidence,
            id: evidence_id.into(),
            view: None,
            page: ReadParams::default(),
        };
        let result = workbench
            .read(request(
                format!("return-evidence:{evidence_id}"),
                "detail.read",
                &params,
            )?)
            .await?;
        let detail: DetailReadResponse = serde_json::from_value(result)
            .map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))?;
        if let DetailReadResponse::Detail(detail) = detail
            && let DetailView::Evidence(preview) = detail.view
            && preview.evidence.evidence_id == evidence_id
        {
            return Ok(self
                .details
                .entry(evidence_id.into())
                .insert_entry(preview.evidence)
                .into_mut());
        }
        Err(ProtocolError::new(ErrorCode::InvalidParams))
    }

    pub fn segments(&self) -> [ReturnSegment<'_>; 4] {
        [
            ReturnSegment::UnseenReceipts(&self.wire.unseen_receipts),
            ReturnSegment::Acceptance(&self.wire.acceptance),
            ReturnSegment::Environment(&self.wire.work.evidence_staleness),
            ReturnSegment::StaleFacts(&self.wire.stale_facts),
        ]
    }

    pub fn render(&self) -> Vec<String> {
        let mut lines = vec![
            format!("Return to {}", self.wire.work.work_uid),
            format!("Objective · {}", self.wire.objective),
        ];
        if let Some(decision) = &self.wire.last_decision {
            lines.push(format!(
                "Last decision · {} · {}",
                decision.decision_id, decision.reason_code
            ));
        }
        for segment in self.segments() {
            let (heading, empty, rows): (_, _, Vec<String>) = match segment {
                ReturnSegment::UnseenReceipts(items) => (
                    "① Unseen receipts",
                    "No unseen receipts",
                    items
                        .iter()
                        .map(|item| {
                            format!(
                                "{} · {}",
                                item.receipt_id,
                                label(&item.status, |status| status.as_str())
                            )
                        })
                        .collect(),
                ),
                ReturnSegment::Acceptance(items) => (
                    "② Acceptance obligations",
                    "No acceptance obligations",
                    items
                        .iter()
                        .map(|item| {
                            let mut fields =
                                vec![super::layout::acceptance_label(&item.acceptance)];
                            fields.extend(
                                item.reasons
                                    .iter()
                                    .map(|reason| label(reason, |reason| reason.as_str())),
                            );
                            for finding in &item.findings {
                                fields.push(
                                    format!(
                                        "{} {}",
                                        finding.message_key,
                                        finding.message_args.join(" ")
                                    )
                                    .trim_end()
                                    .to_owned(),
                                );
                            }
                            fields.join(" · ")
                        })
                        .collect(),
                ),
                ReturnSegment::Environment(items) => (
                    "③ Environment diff",
                    "No evidence staleness reported",
                    items
                        .iter()
                        .map(|item| {
                            let mut text = format!(
                                "{} · {} · Observed {} · Source {}",
                                item.evidence_id,
                                label(&item.status, |status| status.as_str()),
                                item.observed_version,
                                item.source_version
                            );
                            if let Some(detail) = self.details.get(&item.evidence_id) {
                                text.push_str(&format!(
                                    " · Detail observed {}",
                                    detail.observed_version
                                ));
                            }
                            text
                        })
                        .collect(),
                ),
                ReturnSegment::StaleFacts(items) => (
                    "④ Stale facts",
                    "No stale facts reported",
                    items
                        .iter()
                        .map(|item| {
                            format!(
                                "{} · v{} · {}{}",
                                item.fact_id,
                                item.version,
                                label(&item.state, |state| state.as_str()),
                                if item.needs_review {
                                    " · Review required"
                                } else {
                                    ""
                                }
                            )
                        })
                        .collect(),
                ),
            };
            lines.push(heading.into());
            if rows.is_empty() {
                lines.push(empty.into());
            } else {
                lines.extend(rows);
            }
        }
        lines
            .into_iter()
            .map(|line| sanitize_single_line(&line))
            .collect()
    }
}

fn has_extra_fields(shape: &str, value: &serde_json::Value) -> bool {
    let properties = &manifest()["types"][shape]["properties"];
    value
        .as_object()
        .is_some_and(|fields| fields.keys().any(|key| properties.get(key).is_none()))
}
