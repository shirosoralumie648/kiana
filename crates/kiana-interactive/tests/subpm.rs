use kiana_interactive::workbench::operations;

use kiana_session_core::work_protocol::{
    errors::ErrorCode,
    foreground::{BudgetSummary, WorkLifecycle},
    partitions::{DecisionRecord, SubPmSummary, SubPmTree, WorkReadParams},
};
use operations::{
    i18n::Locale,
    subpm::{ChildDetails, SUB_PM_PAGE_SIZE, SubPmTreeView},
};

fn tree(count: usize) -> SubPmTree {
    SubPmTree {
        work_uid: "root".into(),
        children: (0..count)
            .map(|i| SubPmSummary {
                work_uid: format!("child-{i}"),
                lifecycle: WorkLifecycle::Open.into(),
                output_ref: Some(format!("output-{i}")),
            })
            .collect(),
    }
}

#[test]
fn capability_missing_gates_data_and_read() {
    let tree = tree(1);
    let mut view = SubPmTreeView::new(false, Some(&tree));
    view.toggle();
    assert!(view.open_drawer(0).is_none());
    assert_eq!(
        view.read(
            "id",
            &WorkReadParams {
                work_uid: "root".into(),
                page: Default::default()
            }
        ),
        Err(ErrorCode::FeatureDeferred)
    );
    let output = view.render(Locale::En);
    assert!(output.starts_with("Unconnected · S5 · "));
    assert!(!output.contains("child-0"));
}

#[test]
fn depth_one_paginates_and_drawer_is_local() {
    let tree = tree(SUB_PM_PAGE_SIZE + 1);
    let mut view = SubPmTreeView::new(true, Some(&tree));
    assert!(view.visible_children().is_empty());
    view.toggle();
    assert_eq!(view.visible_children().len(), SUB_PM_PAGE_SIZE);
    assert_eq!(view.open_drawer(0).unwrap().work_uid, "child-0");
    view.set_page(1);
    assert!(view.drawer().is_none());
    assert_eq!(view.visible_children().len(), 1);
    assert!(view.render(Locale::En).contains("Page 2 / 2"));
    view.set_page(usize::MAX);
    assert_eq!(view.visible_children().len(), 1);
}

#[test]
fn distinguishes_work_run_and_related_metadata() {
    let tree = tree(1);
    let mut view = SubPmTreeView::new(true, Some(&tree));
    let decision = DecisionRecord {
        decision_id: "d-1".into(),
        work_uid: "root".into(),
        round: 1,
        reason_code: "parallel-tests".into(),
        selected_refs: vec![],
        evidence_refs: vec![],
        decided_at_ms: 0,
    };
    let budget = BudgetSummary {
        used_micro_usd: 10,
        limit_micro_usd: Some(100),
    };
    view.set_child_details(
        "child-0",
        ChildDetails {
            run_id: Some("run-1"),
            decision: Some(&decision),
            budget_ref: Some("budget-1"),
            budget: Some(&budget),
            receipt_id: Some("receipt-1"),
        },
    );
    view.toggle();
    let output = view.render(Locale::En);
    for part in [
        "Child Work child-0",
        "Child Run run-1",
        "TeamDecision d-1 · delegation reason parallel-tests",
        "Budget reference: budget-1",
        "μUSD: used 10 / limit 100",
        "Receipt or output reference: receipt-1",
        "Depth 1",
    ] {
        assert!(output.contains(part), "{part}\n{output}");
    }
}
