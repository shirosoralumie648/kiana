use kiana_interactive::workbench::core as workbench;

use std::cell::RefCell;
use std::rc::Rc;

use kiana_session_core::work_protocol::{
    commands::{
        ATTENTION_HEARTBEAT_MS, ATTENTION_TTL_MS, AttentionClaim, AttentionClaimed, AttentionLease,
    },
    errors::{ErrorCode, ProtocolError},
};
use serde_json::{Value, json};
use workbench::{
    inbox::AttentionClaimView,
    local_source::LocalForegroundSource,
    store::{Workbench, WorkbenchStore, project_error},
};

struct Backend {
    lease: AttentionLease,
    owner: Option<String>,
    current: Option<AttentionClaimed>,
    now: u64,
    requests: usize,
}

fn bench(client: &'static str, backend: Rc<RefCell<Backend>>) -> Workbench {
    let initial: Value = serde_json::from_str(
        include_str!("../../../protocol/fixtures/replay/normal.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let source = LocalForegroundSource::in_memory(
        serde_json::from_value(initial["payload"].clone()).unwrap(),
    )
    .with_commands(move |request| {
        assert_eq!(request.method, "attention.claim");
        let claim: AttentionClaim = request.decode_params().unwrap();
        let mut state = backend.borrow_mut();
        state.requests += 1;
        let now = state.now;
        match state.lease.claim(client, &claim, now) {
            Ok(lease) => {
                state.owner = Some(client.into());
                state.current = Some(lease.clone());
                Ok(serde_json::to_value(lease).unwrap())
            }
            Err(code) => {
                let owner = state
                    .current
                    .as_ref()
                    .filter(|lease| now < lease.expires_at_ms)
                    .and(state.owner.as_ref());
                Err(ProtocolError::with_data(
                    code,
                    json!({"current":{
                        "owner_client_id":owner,
                        "claim_epoch":state.current.as_ref().map(|lease|lease.claim_epoch),
                    }}),
                ))
            }
        }
    });
    Workbench::new(Rc::new(source), WorkbenchStore::default().shared())
}

fn backend() -> Rc<RefCell<Backend>> {
    Rc::new(RefCell::new(Backend {
        lease: AttentionLease::new("attention-42".into()),
        owner: None,
        current: None,
        now: 0,
        requests: 0,
    }))
}

fn view(client: &str) -> AttentionClaimView {
    AttentionClaimView::new("attention-42".into(), client.into())
}

#[tokio::test]
async fn claim_ttl_and_heartbeat_keep_same_epoch() {
    let backend = backend();
    let bench = bench("first", backend.clone());
    bench.reload_snapshot().await.unwrap();
    let mut view = view("first");
    assert_eq!((ATTENTION_TTL_MS, ATTENTION_HEARTBEAT_MS), (60_000, 20_000));
    view.acquire(&bench, 0, "open".into()).await.unwrap();
    let initial = view.lease().unwrap().clone();
    assert_eq!(initial.expires_at_ms, ATTENTION_TTL_MS);
    assert!(
        !view
            .heartbeat(&bench, 19_999, "too-early".into())
            .await
            .unwrap()
    );
    assert_eq!(backend.borrow().requests, 1);
    backend.borrow_mut().now = 20_000;
    assert!(
        view.heartbeat(&bench, 20_000, "heartbeat".into())
            .await
            .unwrap()
    );
    assert_eq!(view.lease().unwrap().claim_epoch, initial.claim_epoch);
    assert_eq!(view.lease().unwrap().expires_at_ms, 80_000);
    assert!(!view.heartbeat_due(80_000));
}

#[tokio::test]
async fn stale_claim_shows_current_owner_and_never_queues() {
    let backend = backend();
    let first = bench("first", backend.clone());
    let second = bench("second\x1b]52;bad\x07", backend.clone());
    first.reload_snapshot().await.unwrap();
    second.reload_snapshot().await.unwrap();
    let mut one = view("first");
    let mut two = view("second\x1b]52;bad\x07");
    one.acquire(&first, 0, "first".into()).await.unwrap();
    let conflict = two
        .acquire(&second, 0, "second-conflict".into())
        .await
        .unwrap_err();
    assert_eq!(conflict.code, ErrorCode::Conflict);
    assert_eq!(two.owner(), Some("first"));
    assert!(two.lease().is_none());
    assert!(!two.heartbeat_due(20_000));

    backend.borrow_mut().now = 60_000;
    two.acquire(&second, 60_000, "explicit-takeover".into())
        .await
        .unwrap();
    assert_eq!(two.lease().unwrap().claim_epoch, 2);
    let stale = one
        .heartbeat(&first, 20_000, "old-epoch".into())
        .await
        .unwrap_err();
    assert_eq!(stale.code, ErrorCode::StaleClaim);
    assert!(project_error(&stale, "trace").message_args.len() == 1);
    assert_eq!(one.render(60_000), "Attention owner: second");
    assert!(one.lease().is_none());
    assert!(
        !one.heartbeat(&first, 80_000, "unsent".into())
            .await
            .unwrap()
    );
    assert_eq!(backend.borrow().requests, 4);
    assert_eq!(backend.borrow().current.as_ref().unwrap().claim_epoch, 2);
}

#[tokio::test]
async fn disconnected_claim_is_rejected_without_backend_request() {
    let backend = backend();
    let bench = bench("first", backend.clone());
    bench.reload_snapshot().await.unwrap();
    bench.store.borrow_mut().disconnect();
    let mut view = view("first");
    assert_eq!(
        view.acquire(&bench, 0, "offline".into())
            .await
            .unwrap_err()
            .code,
        ErrorCode::CapabilityDenied
    );
    assert!(view.lease().is_none());
    assert_eq!(backend.borrow().requests, 0);
}
