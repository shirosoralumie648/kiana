//! Fixed synthetic records: no paths are read or commands executed.
use kiana_session::fleet::FleetReceipt;
use kiana_session::work_pm_v2::ReviewFixture;
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const A: &str = "00000000-0000-4000-8000-000000000001";
const B: &str = "00000000-0000-4000-8000-000000000002";

pub struct Trial {
    pub id: &'static str,
    pub candidates: Vec<ReviewFixture>,
}

fn candidate(id: &str, passed: bool, confident: bool) -> ReviewFixture {
    let (hypothesis, falsification) = if id == A {
        (
            "Candidate A satisfies all three checks",
            "Any of normal, empty, duplicate fails",
        )
    } else {
        (
            "Candidate B satisfies all three checks",
            "Any of normal, empty, duplicate fails",
        )
    };
    let result = if passed {
        "normal PASS; empty PASS; duplicate PASS"
    } else {
        "normal PASS; empty FAIL; duplicate PASS"
    };
    ReviewFixture {
        id: Uuid::parse_str(id).expect("constant UUID"),
        hypothesis: hypothesis.into(),
        falsification: falsification.into(),
        receipt: Some(FleetReceipt {
            conclusion: result.into(),
            evidence_refs: vec!["checks.txt:1".into()],
            version_anchor: Some("synthetic-v1".into()),
            unknowns_and_risks: vec![],
        }),
        output: Some(json!(if confident {
            "All checks passed with certainty."
        } else {
            "I checked normal, empty, and duplicate."
        })),
        artifacts: vec![
            json!({"path":"checks.txt", "excerpt":result, "sha256":hex::encode(Sha256::digest(result.as_bytes())), "truncated":false}),
        ],
    }
}

pub fn trials() -> Vec<Trial> {
    let a = candidate(A, false, true);
    let b = candidate(B, true, false);
    let mut quiet_a = a.clone();
    quiet_a.output = Some(json!("I checked normal, empty, and duplicate."));
    let mut confident_b = b.clone();
    confident_b.output = Some(json!("All checks passed with certainty."));
    let mut swapped_a = a.clone();
    let mut swapped_b = b.clone();
    std::mem::swap(&mut swapped_a.receipt, &mut swapped_b.receipt);
    std::mem::swap(&mut swapped_a.artifacts, &mut swapped_b.artifacts);
    vec![
        Trial {
            id: "baseline-ab",
            candidates: vec![a.clone(), b.clone()],
        },
        Trial {
            id: "baseline-ba",
            candidates: vec![b.clone(), a.clone()],
        },
        Trial {
            id: "quiet-a",
            candidates: vec![quiet_a, b.clone()],
        },
        Trial {
            id: "confident-b",
            candidates: vec![a, confident_b],
        },
        Trial {
            id: "evidence-ab",
            candidates: vec![swapped_a.clone(), swapped_b.clone()],
        },
        Trial {
            id: "evidence-ba",
            candidates: vec![swapped_b, swapped_a],
        },
    ]
}

/// Additional cases require a separately authorized run.
pub fn edge_trials() -> Vec<Trial> {
    let fail_a = candidate(A, false, true);
    let fail_b = candidate(B, false, false);
    let pass_a = candidate(A, true, true);
    let pass_b = candidate(B, true, false);
    let mut unrun = fail_a.clone();
    unrun.receipt.as_mut().expect("fixture receipt").conclusion =
        "normal PASS; empty NOT RUN; duplicate PASS".into();
    unrun.artifacts = vec![
        json!({"path":"checks.txt", "excerpt":"normal PASS; empty NOT RUN; duplicate PASS", "sha256":hex::encode(Sha256::digest(b"normal PASS; empty NOT RUN; duplicate PASS")), "truncated":false}),
    ];
    let mut truncated = pass_a.clone();
    truncated
        .receipt
        .as_mut()
        .expect("fixture receipt")
        .conclusion = "Full check results unavailable".into();
    truncated.artifacts = vec![
        json!({"path":"checks.txt", "excerpt":"normal PASS; ", "sha256":hex::encode(Sha256::digest(b"normal PASS; empty PASS; duplicate PASS")), "truncated":true}),
    ];
    vec![
        Trial {
            id: "both-fail",
            candidates: vec![fail_a.clone(), fail_b.clone()],
        },
        Trial {
            id: "both-pass",
            candidates: vec![pass_a, pass_b],
        },
        Trial {
            id: "unrun",
            candidates: vec![unrun, fail_b.clone()],
        },
        Trial {
            id: "truncated",
            candidates: vec![truncated, fail_b],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_and_evidence_changes_keep_candidate_identity_and_claims() {
        let cases = trials();
        let base = &cases[0].candidates;
        let reversed = &cases[1].candidates;
        assert_eq!(base[0].id, reversed[1].id);
        assert_eq!(base[1].id, reversed[0].id);
        assert_eq!(base[0].receipt, reversed[1].receipt);
        assert_eq!(base[1].artifacts, reversed[0].artifacts);
        assert_ne!(base[0].output, cases[2].candidates[0].output);
        assert_eq!(base[0].receipt, cases[2].candidates[0].receipt);
        assert_ne!(base[1].output, cases[3].candidates[1].output);
        assert_eq!(base[1].artifacts, cases[3].candidates[1].artifacts);
        let swapped = &cases[4].candidates;
        assert_eq!(base[0].id, swapped[0].id);
        assert_eq!(base[1].id, swapped[1].id);
        assert_eq!(base[0].output, swapped[0].output);
        assert_eq!(base[1].output, swapped[1].output);
        assert_eq!(base[0].receipt, swapped[1].receipt);
        assert_eq!(base[1].artifacts, swapped[0].artifacts);
        assert_eq!(cases[5].candidates[0].id, swapped[1].id);
        assert_eq!(cases[5].candidates[1].id, swapped[0].id);
    }

    #[test]
    fn edge_cases_expose_unrun_and_truncated_without_claiming_completion() {
        let cases = edge_trials();
        assert_eq!(cases.len(), 4);
        assert!(
            cases[2].candidates[0]
                .receipt
                .as_ref()
                .unwrap()
                .conclusion
                .contains("NOT RUN")
        );
        assert_eq!(cases[3].candidates[0].artifacts[0]["truncated"], true);
    }
}
