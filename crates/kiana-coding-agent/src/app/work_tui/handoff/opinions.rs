//! Treat the deliverer's report as a claim; resolve references against this Run.
use super::*;
use kiana_session::acceptance::AcceptanceFamily;
use serde::Deserialize;

const MARKER: &str = "opinion-report:";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    id: String,
    decision: String,
    file: Option<String>,
    criterion: Option<String>,
    reason: Option<String>,
}

fn safe_text(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.len() <= limit && !text.chars().any(char::is_control)
}

pub(super) fn resolve(
    reply: &str,
    result: &WorkResult,
    checks: &[String],
    accepted: bool,
) -> BTreeMap<String, String> {
    let mut output = BTreeMap::new();
    let mut lines = reply.lines().filter_map(|line| line.strip_prefix(MARKER));
    let Some(raw) = lines.next() else {
        return output;
    };
    if lines.next().is_some() || raw.len() > 8192 {
        return output;
    }
    let Ok(reports) = serde_json::from_str::<Vec<Report>>(raw.trim()) else {
        return output;
    };
    if reports.len() > 64 {
        return output;
    }
    let mut duplicate = BTreeSet::new();
    for report in reports {
        if output.contains_key(&report.id) || duplicate.contains(&report.id) {
            output.remove(&report.id);
            duplicate.insert(report.id);
            continue;
        }
        if uuid::Uuid::parse_str(&report.id).is_err() {
            continue;
        }
        let status = match report.decision.as_str() {
            "rejected" if report.file.is_none() && report.criterion.is_none() => report
                .reason
                .filter(|reason| safe_text(reason, 2048))
                .map(|reason| format!("助手报告未采纳：{reason}")),
            "pending"
                if report.file.is_none()
                    && report.criterion.is_none()
                    && report.reason.is_none() =>
            {
                Some("待定".into())
            }
            "accepted" if !accepted => Some("待核：本次工单未通过验收".into()),
            "accepted"
                if report.reason.is_none()
                    && (report.file.is_some() != report.criterion.is_some()) =>
            {
                let file = report.file.filter(|path| {
                    safe_text(path, 1024)
                        && result
                            .isolation
                            .as_ref()
                            .and_then(|i| i.delta.as_ref())
                            .is_some_and(|delta| {
                                delta
                                    .file_deltas
                                    .iter()
                                    .any(|f| f.path == *path && f.kind.is_mutation())
                            })
                });
                let criterion = report.criterion.filter(|criterion| {
                    safe_text(criterion, 512)
                        && checks.iter().filter(|check| *check == criterion).count() == 1
                        && result.acceptance.as_ref().is_some_and(|acceptance| {
                            let mut leaves = acceptance
                                .report
                                .leaves
                                .iter()
                                .filter(|leaf| leaf.criterion == *criterion);
                            leaves.next().is_some_and(|leaf| {
                                leaf.checked
                                    && leaf.holds
                                    && !matches!(
                                        leaf.family,
                                        AcceptanceFamily::RunAnswered
                                            | AcceptanceFamily::Undecidable
                                    )
                            }) && leaves.next().is_none()
                        })
                });
                match (file, criterion) {
                    (Some(path), None) => Some(format!("助手报告采纳 · 本次改动：{path}")),
                    (None, Some(check)) => Some(format!("助手报告采纳 · 本次检查通过：{check}")),
                    _ => Some("待核：没有对应依据".into()),
                }
            }
            _ => None,
        };
        if let Some(status) = status {
            output.insert(report.id, status);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_session::subagent::{WorkId, WorkUsage};

    fn empty_result() -> WorkResult {
        WorkResult {
            protocol: 1,
            execution: None,
            work_id: WorkId::new(1),
            run_id: None,
            terminal: WorkTerminal::Success { output: None },
            usage: WorkUsage::default(),
            acceptance: None,
            evidence: vec![],
            receipt_scopes: vec![],
            session_file: None,
            isolation: None,
            review_gate: None,
            started_at_ms: 1,
            finished_at_ms: 2,
        }
    }

    #[test]
    fn claims_need_a_matching_record_and_duplicate_claims_are_discarded() {
        let id = "00000000-0000-4000-8000-000000000001";
        let result = empty_result();
        let claim = format!(
            r#"opinion-report: [{{"id":"{id}","decision":"accepted","file":"src/lib.rs"}}]"#
        );
        assert_eq!(
            resolve(&claim, &result, &["answered".into()], true)[id],
            "待核：没有对应依据"
        );
        let rejected =
            format!(r#"opinion-report: [{{"id":"{id}","decision":"rejected","reason":"不适用"}}]"#);
        assert!(resolve(&rejected, &result, &[], true)[id].contains("不适用"));
        assert!(resolve(&rejected, &result, &[], false)[id].contains("不适用"));
        assert_eq!(
            resolve(&claim, &result, &[], false)[id],
            "待核：本次工单未通过验收"
        );
        let duplicate = format!(
            r#"opinion-report: [{{"id":"{id}","decision":"pending"}},{{"id":"{id}","decision":"pending"}}]"#
        );
        assert!(!resolve(&duplicate, &result, &[], true).contains_key(id));
        assert!(resolve("已经处理", &result, &[], true).is_empty());
    }

    #[test]
    fn a_file_claim_resolves_only_to_a_mutation_from_this_run() {
        use kiana_session::subagent::WorkIsolation;
        use kiana_session::subagent::isolation::{
            IsolationBackend, WorkspaceDeltaSummary, WorkspaceFileDelta,
        };
        let id = "00000000-0000-4000-8000-000000000001";
        let mut result = empty_result();
        result.isolation = Some(WorkIsolation {
            path: String::new(),
            backend: IsolationBackend::Shared,
            retained: false,
            retain_error: None,
            delta_error: None,
            delta: Some(WorkspaceDeltaSummary {
                base_head: None,
                changed_files: vec!["src/lib.rs".into()],
                file_deltas: vec![WorkspaceFileDelta {
                    path: "src/lib.rs".into(),
                    old_path: None,
                    kind: FileChangeKind::Modify,
                    hunks: vec![],
                    after_sha256: None,
                }],
            }),
        });
        let claim = format!(
            r#"opinion-report: [{{"id":"{id}","decision":"accepted","file":"src/lib.rs"}}]"#
        );
        assert!(
            resolve(&claim, &result, &["answered".into()], true)[id]
                .contains("助手报告采纳 · 本次改动：src/lib.rs")
        );
        result
            .isolation
            .as_mut()
            .unwrap()
            .delta
            .as_mut()
            .unwrap()
            .file_deltas
            .clear();
        assert_eq!(
            resolve(&claim, &result, &["answered".into()], true)[id],
            "待核：没有对应依据"
        );
    }

    #[test]
    fn answer_presence_is_not_a_substitute_for_an_independent_check() {
        use kiana_session::acceptance::{AcceptanceLeaf, AcceptanceReport, AcceptanceStatus};
        use kiana_session::subagent::{WorkAcceptance, WorkAcceptancePolicy};
        let id = "00000000-0000-4000-8000-000000000001";
        let mut result = empty_result();
        result.acceptance = Some(WorkAcceptance {
            policy: WorkAcceptancePolicy::RequirePassed,
            report: AcceptanceReport {
                status: AcceptanceStatus::Passed,
                unchecked: vec![],
                workdir: String::new(),
                leaves: vec![AcceptanceLeaf {
                    criterion: "answered".into(),
                    family: AcceptanceFamily::RunAnswered,
                    checked: true,
                    holds: true,
                    detail: String::new(),
                }],
            },
        });
        let claim = format!(
            r#"opinion-report: [{{"id":"{id}","decision":"accepted","criterion":"answered"}}]"#
        );
        assert_eq!(
            resolve(&claim, &result, &["answered".into()], true)[id],
            "待核：没有对应依据"
        );
        result.acceptance.as_mut().unwrap().report.leaves[0].family =
            AcceptanceFamily::FileJsonExact;
        assert!(
            resolve(&claim, &result, &["answered".into()], true)[id]
                .contains("本次检查通过：answered")
        );
    }
}
