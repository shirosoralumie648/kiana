use kiana_interactive::workbench::core as workbench;

use std::cell::RefCell;
use std::rc::Rc;

use kiana_session_core::work_protocol::{
    errors::{ErrorCode, ProtocolError},
    foreground::ForegroundSnapshot,
    partitions::{DetailKind, DetailReadParams},
};
use serde_json::{Value, json};
use workbench::{
    local_source::LocalForegroundSource,
    return_view::ReturnViewPanel,
    store::{Workbench, WorkbenchStore},
};

fn snapshot() -> ForegroundSnapshot {
    let frame: Value = serde_json::from_str(
        include_str!("../../../protocol/fixtures/replay/normal.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    serde_json::from_value(frame["payload"].clone()).unwrap()
}

#[tokio::test]
async fn official_methods_fixture_drives_return_view() {
    let source = LocalForegroundSource::in_memory(snapshot())
        .with_recorded_reads(include_bytes!(
            "../../../protocol/fixtures/methods/methods.jsonl"
        ))
        .unwrap();
    let bench = Workbench::new(Rc::new(source), WorkbenchStore::default().shared());
    let panel = ReturnViewPanel::load(&bench, "example").await.unwrap();
    assert_eq!(panel.wire().work.work_uid, "example");
    assert_eq!(panel.wire().objective, "example");
    assert_eq!(panel.wire().last_decision, None);
    assert_eq!(
        serde_json::to_value(panel.wire())
            .unwrap()
            .as_object()
            .unwrap()
            .len(),
        7
    );
    assert!(
        matches!(ReturnViewPanel::load(&bench, "missing").await, Err(error) if error.code == ErrorCode::NotFound)
    );
}

#[tokio::test]
async fn evidence_drilldown_adds_observed_version_without_changing_wire_or_calling_model() {
    let evidence = json!({
        "evidence_id":"ev_1","status":"Stale","source_version":"committed-v2",
        "observed_version":"observed-v1","verdict":"Verified"
    });
    let wire = json!({
        "work":{"work_uid":"w_01","evidence_staleness":[evidence.clone()]},
        "objective":"Resolve regression", "acceptance":[], "last_decision":null,
        "unseen_receipts":[], "stale_facts":[], "generated_at_ms":42000,
    });
    let calls = Rc::new(RefCell::new(Vec::new()));
    let provider_calls = Rc::new(std::cell::Cell::new(0));
    let source = LocalForegroundSource::in_memory(snapshot()).with_reads({
        let calls = calls.clone();
        let wire = wire.clone();
        move |request| {
            calls.borrow_mut().push(request.method.clone());
            match request.method.as_str() {
                "return_view.get" => Ok(json!({"view":wire,"as_of_seq":0,"etag":"rv-1"})),
                "detail.read" => {
                    let request: DetailReadParams = request.decode_params().unwrap();
                    assert_eq!(request.kind, DetailKind::Evidence);
                    assert_eq!(request.id, "ev_1");
                    let mut current = evidence.clone();
                    current["observed_version"] = json!("observed-now");
                    Ok(json!({"view":{"kind":"evidence","data":{"evidence":current,"preview":null}},"as_of_seq":1,"source_version":"v2"}))
                }
                _ => Err(ProtocolError::new(ErrorCode::MethodNotFound)),
            }
        }
    }).with_commands({
        let provider_calls = provider_calls.clone();
        move |_| {
            provider_calls.set(provider_calls.get() + 1);
            Err(ProtocolError::new(ErrorCode::MethodNotFound))
        }
    });
    let bench = Workbench::new(Rc::new(source), WorkbenchStore::default().shared());
    bench.reload_snapshot().await.unwrap();
    let mut panel = ReturnViewPanel::load(&bench, "w_01").await.unwrap();
    let before = panel.render().join("\n");
    assert!(before.contains("Observed observed-v1 · Source committed-v2"));
    assert_eq!(
        panel
            .inspect_evidence(&bench, "missing")
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    panel.inspect_evidence(&bench, "ev_1").await.unwrap();
    assert!(
        panel
            .render()
            .join("\n")
            .contains("Detail observed observed-now")
    );
    assert_eq!(serde_json::to_value(panel.wire()).unwrap(), wire);
    assert_eq!(&*calls.borrow(), &["return_view.get", "detail.read"]);
    assert_eq!(provider_calls.get(), 0);
}

#[test]
fn first_work_keeps_snapshot_priority_order() {
    let mut snapshot = snapshot();
    let base = snapshot.work_views.remove(0);
    let mut high = base.clone();
    high.work_uid = "w_z".into();
    high.attention_summary.blocking = 2;
    let mut second = base.clone();
    second.work_uid = "w_a".into();
    second.attention_summary.blocking = 1;
    snapshot.work_views = vec![high, second, base];
    assert_eq!(
        ReturnViewPanel::first_work(&snapshot).unwrap().work_uid,
        "w_z"
    );
    snapshot.work_views.swap(0, 1);
    assert_eq!(
        ReturnViewPanel::first_work(&snapshot).unwrap().work_uid,
        "w_a"
    );
}
