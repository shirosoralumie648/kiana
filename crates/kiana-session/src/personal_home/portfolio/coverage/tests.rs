use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    objective: String,
    criteria: Vec<String>,
    results: Vec<AcceptanceStatus>,
    stale: bool,
    confirmed: bool,
    expected: Vec<String>,
}

// The input labels are independent of the mapping. Each case has its own
// receipt and order, including counter-examples where all listed checks pass.
#[test]
fn independently_labelled_requirements() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("coverage_cases.json")).unwrap();
    let (mut rows, mut covered, mut missed, mut false_positive, mut claims) = (0, 0, 0, 0, 0);
    for c in &cases {
        assert_eq!(c.criteria.len(), c.results.len());
        let leaves = c
            .criteria
            .iter()
            .zip(&c.results)
            .map(|(criterion, status)| CheckResult {
                family: crate::acceptance::criterion_target(criterion).unwrap().0,
                status: *status,
            })
            .collect::<Vec<_>>();
        let table = compare(
            &c.objective,
            &[],
            &c.criteria,
            None,
            None,
            Evidence {
                manual_review: false,
                stale: c.stale,
                preview: !c.confirmed,
                accepted: c.confirmed
                    && !c.stale
                    && c.results.iter().all(|s| *s == AcceptanceStatus::Passed),
                leaves: &leaves,
                findings: &[],
            },
        );
        let got: Vec<_> = table
            .iter()
            .map(|r| serde_json::to_value(r.status).unwrap())
            .collect();
        rows += got.len();
        covered += got.iter().filter(|s| **s == "verified").count();
        missed += c.expected.len().saturating_sub(got.len());
        false_positive += got
            .iter()
            .zip(&c.expected)
            .filter(|(a, b)| **a == "verified" && *b != "verified")
            .count();
        if got.iter().all(|s| *s == "verified") && c.expected.iter().any(|s| s != "verified") {
            claims += 1;
        }
        assert_eq!(got, c.expected, "{}", c.objective);
    }
    println!(
        "cases={} requirements={rows} verified={covered} missed={missed} false_positive={false_positive} false_completion={claims}",
        cases.len()
    );
    assert!(cases.len() >= 18);
    assert_eq!((false_positive, missed, claims), (0, 0, 0));
}

#[test]
fn a_passed_leaf_from_another_family_or_an_unaccepted_run_is_not_proof() {
    let criteria = vec!["file:manifest.json exists".to_string()];
    let objective = "生成 manifest.json 文件。";
    for (accepted, family) in [
        (false, AcceptanceFamily::FileExists),
        (true, AcceptanceFamily::TestsPassed),
    ] {
        let leaves = [CheckResult {
            family,
            status: AcceptanceStatus::Passed,
        }];
        let table = compare(
            objective,
            &[],
            &criteria,
            None,
            None,
            Evidence {
                manual_review: false,
                stale: false,
                preview: false,
                accepted,
                leaves: &leaves,
                findings: &[],
            },
        );
        assert_eq!(table[0].status, Status::Unavailable);
    }
}

#[test]
fn matching_is_conservative_about_names_negation_and_evidence_order() {
    let criteria = vec![
        "file:manifest.json exists".to_string(),
        r#"file:manifest.json json-exact:{"ready":true}"#.to_string(),
    ];
    let table = preview(
        "生成 manifest.json，ready 必须为 true。",
        &[],
        &criteria,
        None,
        None,
    );
    assert_eq!(table[0].check_number, Some(1));
    assert_eq!(table[1].check_number, Some(2));
    for text in [
        "manifest.json 中 ready 不得为 true",
        "不要生成 manifest.json",
        "other.json 中 ready 必须为 true",
        "不要覆盖原配置",
        "修改前复现、修改后复测",
    ] {
        assert!(
            preview(text, &[], &criteria, None, None)
                .iter()
                .all(|row| row.status == Status::Uncovered),
            "{text}"
        );
    }
    let other = preview(
        "生成 manifest.json。生成 second.json。ready 必须为 true。",
        &[],
        &criteria,
        None,
        None,
    );
    assert_eq!(other[2].status, Status::Uncovered);
}

#[test]
fn evaluator_result_and_delivery_table_do_not_modify_the_frozen_checks() {
    use crate::acceptance::{AcceptanceContext, evaluate_acceptance};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("manifest.json");
    let inspect = |criterion: &str| {
        let checks = vec![
            "file:manifest.json exists".to_string(),
            criterion.to_string(),
        ];
        let original = checks.clone();
        let context = AcceptanceContext::new(dir.path(), &[]);
        let report = evaluate_acceptance(&checks, &context);
        let leaves = super::super::checks::summarize(&report, &checks);
        let rows = compare(
            "生成 manifest.json。ready 必须为 true。",
            &[],
            &checks,
            None,
            None,
            Evidence {
                manual_review: false,
                stale: false,
                preview: false,
                accepted: report.status == AcceptanceStatus::Passed,
                leaves: &leaves,
                findings: &[],
            },
        );
        assert_eq!(original, checks);
        (report.status, rows[0].status, rows[1].status)
    };
    let exact = r#"file:manifest.json json-exact:{"ready":true}"#;
    assert_eq!(inspect(exact).1, Status::Failed);
    std::fs::write(&path, r#"{"ready":false}"#).unwrap();
    assert_eq!(
        inspect("file:manifest.json json-valid"),
        (
            AcceptanceStatus::Passed,
            Status::Verified,
            Status::Uncovered
        )
    );
    assert_eq!(inspect(exact).2, Status::Failed);
    std::fs::write(&path, r#"{"ready":true}"#).unwrap();
    assert_eq!(
        inspect(exact),
        (AcceptanceStatus::Passed, Status::Verified, Status::Verified)
    );
}

#[test]
fn origin_sentences_are_checked_against_matching_criteria() {
    let criteria = vec![
        "file:manifest.json exists".to_string(),
        r#"file:manifest.json json-exact:{"ready":true}"#.to_string(),
    ];
    let quote = Quote {
        at_ms: 1,
        source: "entry".into(),
        text: "ready 必须为 true。顺便检查 README".into(),
        excerpt: None,
    };
    let rows = preview("整理 manifest.json 配置", &[quote], &criteria, None, None);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].requirement, "整理 manifest.json 配置");
    assert_eq!(rows[0].check_number, None);
    assert_eq!(rows[0].status, Status::Uncovered);
    assert_eq!(rows[1].requirement, "ready 必须为 true");
    assert_eq!(rows[1].check_number, Some(2));
    assert_eq!(rows[1].status, Status::Pending);
    assert_eq!(rows[2].requirement, "顺便检查 README");
    assert_eq!(rows[2].check_number, None);
    assert_eq!(rows[2].status, Status::Uncovered);

    let implicit = Quote {
        at_ms: 2,
        source: "entry-2".into(),
        text: "manifest.json 中 ready 必须为 true。".into(),
        excerpt: None,
    };
    let rows = preview("整理配置", &[implicit], &criteria, None, None);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].requirement, "整理配置");
    assert_eq!(rows[0].check_number, None);
    assert_eq!(rows[0].status, Status::Uncovered);
    assert_eq!(rows[1].requirement, "manifest.json 中 ready 必须为 true");
    assert_eq!(rows[1].check_number, Some(2));
    assert_eq!(rows[1].status, Status::Pending);
}

#[test]
fn for_ticket_compares_origin_sentences_after_queueing() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    super::super::link(root, project.path(), "photos").unwrap();
    let quote = Quote {
        at_ms: 7,
        source: "entry".into(),
        text: "ready 必须为 true。顺便检查 README".into(),
        excerpt: None,
    };
    let id = super::super::queue::queue_request(
        root,
        super::super::queue::Request {
            delivery: None,
            device: None,
            alias: "photos",
            objective: "整理 manifest.json 配置",
            checks: vec![
                "file:manifest.json exists".into(),
                r#"file:manifest.json json-exact:{"ready":true}"#.into(),
            ],
            incoming: None,
            after: vec![],
            view: None,
            team: None,
            origin: vec![quote],
        },
    )
    .unwrap();
    let state = super::super::projection::snapshot(root).unwrap();
    let ticket = state.tickets.iter().find(|t| t.id == id).unwrap();
    let rows = for_ticket(&state, ticket);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].requirement, "ready 必须为 true");
    assert_eq!(rows[1].check_number, Some(2));
    assert_eq!(rows[1].status, Status::Pending);
    assert_eq!(rows[2].requirement, "顺便检查 README");
    assert_eq!(rows[2].status, Status::Uncovered);
}

#[test]
fn repeated_suite_requests_keep_one_row_per_sentence_and_bind_the_actual_check() {
    let criteria = vec![
        "file:inventory.py exists".into(),
        "tests_passed:pytest -q".into(),
    ];
    let quote = Quote {
        at_ms: 1,
        source: "entry".into(),
        text: "让测试通过，修完跑一遍 pytest。".into(),
        excerpt: None,
    };
    let rows = preview(
        "让测试通过。修完跑一遍 pytest",
        &[quote],
        &criteria,
        None,
        None,
    );
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row.check_number == Some(2) && row.status == Status::Pending)
    );
    let leaves = [
        CheckResult {
            family: AcceptanceFamily::FileExists,
            status: AcceptanceStatus::Passed,
        },
        CheckResult {
            family: AcceptanceFamily::TestsPassed,
            status: AcceptanceStatus::Failed,
        },
    ];
    let rows = compare(
        "跑一遍 pytest",
        &[],
        &criteria,
        None,
        None,
        Evidence {
            manual_review: false,
            stale: false,
            preview: false,
            accepted: false,
            leaves: &leaves,
            findings: &[],
        },
    );
    assert_eq!(rows[0].status, Status::Failed);
}

#[test]
fn an_ambiguous_or_narrower_test_run_is_not_suite_coverage() {
    for command in [
        "pytest test_one.py",
        "pytest -k unit",
        "pytest || true",
        "echo pytest",
        "npm test",
    ] {
        let checks = vec![format!("tests_passed:{command}")];
        assert_eq!(
            preview("跑一遍 pytest", &[], &checks, None, None)[0].check_number,
            None,
            "{command}"
        );
    }
    let mut checks = vec!["tests_passed:pytest".into()];
    for text in [
        "不要运行 pytest",
        "修完跑一遍 pytest -q",
        "文档里写运行 pytest",
        "改前运行 pytest",
        "4 条测试全部通过",
    ] {
        assert_eq!(
            preview(text, &[], &checks, None, None)[0].check_number,
            None,
            "{text}"
        );
    }
    assert_eq!(
        preview("跑一遍 pytest", &[], &checks, None, None)[0].check_number,
        Some(1)
    );
    checks.push("tests_passed:npm test".into());
    assert_eq!(
        preview("让测试通过", &[], &checks, None, None)[0].check_number,
        None
    );
}

#[test]
fn identical_fields_in_distinct_sources_keep_their_own_file_targets() {
    let criteria = vec![
        r#"file:a.json json-exact:{"ready":true}"#.into(),
        "file:b.json exists".into(),
    ];
    let quote = Quote {
        at_ms: 1,
        source: "entry".into(),
        text: "生成 b.json，ready 必须为 true".into(),
        excerpt: None,
    };
    let rows = preview(
        "生成 a.json，ready 必须为 true",
        &[quote],
        &criteria,
        None,
        None,
    );
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[1].check_number, Some(1));
    assert_eq!(rows[3].status, Status::Uncovered);
    let rows = preview(
        "生成 a.json，生成 b.json，ready 必须为 true",
        &[],
        &criteria,
        None,
        None,
    );
    assert_eq!(rows[2].status, Status::Uncovered);
    let rows = preview(
        "生成 a.json，ready 必须为 true。生成 b.json，ready 必须为 true",
        &[],
        &criteria,
        None,
        None,
    );
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[1].status, Status::Uncovered);
    assert_eq!(rows[3].status, Status::Uncovered);
}

#[test]
fn the_same_sentence_in_a_punctuated_deliverable_is_counted_once() {
    let proposal = super::super::plan::Proposal::parse(serde_json::json!({
        "project":"demo", "objective":"修完跑一遍 pytest。", "deliverable":"修完跑一遍 pytest。",
        "out_of_scope":[], "acceptanceCriteria":["tests_passed:pytest"]
    }), "修完跑一遍 pytest").unwrap();
    let rows = preview(
        &proposal.objective,
        &[],
        &proposal.acceptance_criteria,
        None,
        Some(&proposal.delivery),
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].check_number, Some(1));
}
