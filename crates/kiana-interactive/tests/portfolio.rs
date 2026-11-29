use kiana_interactive::workbench::operations;

use kiana_session_core::work_protocol::{
    errors::ErrorCode,
    partitions::{PortfolioParams, ReadPage, WorkRelation},
};
use operations::{
    i18n::Locale,
    portfolio::{PortfolioView, ReadGap},
};
use serde_json::json;

fn page(items: serde_json::Value) -> ReadPage<WorkRelation> {
    serde_json::from_value(json!({"items": items, "as_of_seq": 7, "etag": "x"})).unwrap()
}

#[test]
fn readonly_projection_carries_watermarks_and_relationships() {
    let page =
        page(json!([{"source_work_uid": "w1", "target_work_uid": "w2", "relation": "depends_on"}]));
    let output = PortfolioView::Page {
        page: &page,
        watermarks: [("work", 6)].into(),
        computed_at_ms: Some(9),
        incomplete: vec![],
    }
    .render(Locale::En);
    assert!(output.contains("w1 → w2 · depends_on"));
    assert!(output.contains("Computed at 9 ms"));
    assert!(output.contains("Watermark portfolio.list: 7"));
    assert!(output.contains("Watermark work: 6"));
    let params = PortfolioParams {
        principal_id: None,
        page: Default::default(),
    };
    let foreign = PortfolioParams {
        principal_id: Some("other".into()),
        ..params.clone()
    };
    assert_eq!(
        PortfolioView::read("id", &foreign),
        Err(ErrorCode::CapabilityDenied)
    );
    let request = PortfolioView::read("id", &params).unwrap();
    assert_eq!(request.method, "portfolio.list");
    assert_eq!(request.decode_params::<PortfolioParams>().unwrap(), params);
    assert_eq!(
        kiana_session_core::work_protocol::manifest()["methods"]["portfolio.list"]["access"],
        "read"
    );
}

#[test]
fn deferred_and_incomplete_do_not_render_as_empty() {
    let page = page(json!([]));
    let partial = PortfolioView::Page {
        page: &page,
        watermarks: Default::default(),
        computed_at_ms: None,
        incomplete: vec![ReadGap {
            partition: "work",
            code: ErrorCode::Timeout,
        }],
    }
    .render(Locale::En);
    assert!(partial.contains("Read gap (work · E_TIMEOUT)"));
    let denied = PortfolioView::read_error(ErrorCode::CapabilityDenied).render(Locale::En);
    let deferred = PortfolioView::read_error(ErrorCode::FeatureDeferred).render(Locale::En);
    assert!(denied.contains("Read gap"));
    assert!(deferred.contains("Unconnected · S5"));
    for output in [partial, denied, deferred] {
        assert!(!output.contains("No entries"));
    }
}
