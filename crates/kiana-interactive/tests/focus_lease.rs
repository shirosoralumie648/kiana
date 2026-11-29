use kiana_interactive::workbench::operations;

use std::collections::HashSet;

use kiana_session_core::work_protocol::{
    commands::{FOCUS_RENEW_MS, FOCUS_TTL_MS, FocusLease, FocusRenew, FocusUse},
    errors::ErrorCode,
    foreground::{FocusCandidate, FocusResolution},
    sanitize::LinkResolution,
};
use operations::{focus::FocusLeaseManager, i18n::Locale};

fn select(epoch: u64) -> FocusUse {
    FocusUse {
        work_uid: "w1".into(),
        expected_focus_epoch: epoch,
        idempotency_key: Some("idem".into()),
    }
}

#[test]
fn lease_ttl_10min() {
    let slot = FocusLease::default()
        .apply("a", &select(0), true, 100)
        .unwrap();
    assert_eq!(FOCUS_TTL_MS, 600_000);
    assert_eq!(slot.lease_expires_at_ms, 600_100);
    let mut manager = FocusLeaseManager::new("a".into());
    manager
        .sync(FocusResolution::Applied(slot), 1, 100, false)
        .unwrap();
    assert_eq!(manager.steering_epoch("w1", 600_099), Some(1));
    assert_eq!(manager.steering_epoch("w1", 600_100), None);
    manager.disconnected();
    assert_eq!(manager.steering_epoch("w1", 500_000), None);
}

#[test]
fn heartbeat_60s() {
    let mut lease = FocusLease::default();
    let slot = lease.apply("a", &select(0), true, 100).unwrap();
    let mut manager = FocusLeaseManager::new("a".into());
    manager
        .sync(FocusResolution::Applied(slot), 1, 100, false)
        .unwrap();
    assert_eq!(FOCUS_RENEW_MS, 60_000);
    assert!(manager.renew_if_due("renew", 60_099).unwrap().is_none());
    let request = manager.renew_if_due("renew", 60_100).unwrap().unwrap();
    assert_eq!(request.method, "focus.renew");
    let renew: FocusRenew = request.decode_params().unwrap();
    let updated = lease.renew("a", &renew, 60_100).unwrap();
    manager
        .sync(FocusResolution::Applied(updated), 1, 60_100, false)
        .unwrap();
    assert!(manager.renew_if_due("renew2", 120_099).unwrap().is_none());
    assert!(manager.renew_if_due("renew2", 120_100).unwrap().is_some());
    manager.disconnected();
    assert!(manager.renew_if_due("renew3", 180_100).unwrap().is_none());
}

#[test]
fn expired_epoch_rejected() {
    let mut lease = FocusLease::default();
    lease.apply("a", &select(0), true, 0).unwrap();
    let error = lease
        .renew(
            "a",
            &FocusRenew {
                expected_focus_epoch: 1,
                idempotency_key: None,
            },
            FOCUS_TTL_MS,
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(error.data.unwrap()["current"]["focus_epoch"], 1);
    assert_eq!(
        lease
            .apply("a", &select(0), true, FOCUS_TTL_MS)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
}

#[test]
fn concurrent_use_one_winner() {
    let lease = std::sync::Mutex::new(FocusLease::default());
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let results = ["a", "b"].map(|client| {
            scope.spawn(|| {
                start.wait();
                lease.lock().unwrap().apply(client, &select(0), true, 0)
            })
        });
        let results = results.map(|thread| thread.join().unwrap());
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        let error = results.into_iter().find_map(Result::err).unwrap();
        assert_eq!(error.code, ErrorCode::Conflict);
        let current = &error.data.as_ref().unwrap()["current"];
        assert_eq!(current["focus_epoch"], 1);
        assert!(current["owner_client_id"].is_string());
    });
}

#[test]
fn explicit_takeover_waits_for_release_and_checks_epoch() {
    let mut lease = FocusLease::default();
    let slot = lease.apply("a", &select(0), true, 0).unwrap();
    let mut manager = FocusLeaseManager::new("b".into());
    manager
        .sync(FocusResolution::Applied(slot), 1, 0, false)
        .unwrap();
    let original = manager.prepare_takeover("w1", true, 0).unwrap();
    assert_eq!(
        manager
            .confirm_takeover(original, "use", 0, "idem-b")
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let after_expiry = manager.prepare_takeover("w1", true, 0).unwrap();
    let wire = manager
        .confirm_takeover(after_expiry, "use", FOCUS_TTL_MS, "idem-b")
        .unwrap();
    assert_eq!(wire.method, "focus.use");
    let acquired = lease
        .apply("b", &wire.decode_params().unwrap(), true, FOCUS_TTL_MS)
        .unwrap();
    assert_eq!(acquired.focus_epoch, 2);
    assert_eq!(acquired.owner_client_id, "b");
    assert_eq!(
        manager
            .select("child", "child", false, 0, "idem")
            .unwrap_err()
            .code,
        ErrorCode::InvalidParams
    );
}

#[test]
fn view_pin_local_only() {
    let mut manager = FocusLeaseManager::new("a".into());
    manager.set_pin(Some("w2".into()));
    assert_eq!(manager.pin(), Some("w2"));
    assert_eq!(manager.resolution(), &FocusResolution::None);
    manager.set_pin(None);
    assert_eq!(manager.resolution(), &FocusResolution::None);
}

#[test]
fn deep_link_preselects() {
    let mut manager = FocusLeaseManager::new("a".into());
    manager
        .sync(FocusResolution::Required, 4, 0, false)
        .unwrap();
    for state in LinkResolution::ALL {
        let result = manager.preselect("kiana://w/w1/r/r1?n=n2&as_of=8", |_| *state);
        assert_eq!(result, *state);
        assert!(!FocusLeaseManager::link_label(Locale::En, result).is_empty());
        assert_eq!(
            manager.preselection().map(|link| link.work_uid.as_str()),
            (*state == LinkResolution::Valid).then_some("w1")
        );
        assert_eq!(manager.resolution(), &FocusResolution::Required);
    }
    assert_eq!(
        manager.preselect("kiana://w/w1/r/r1?n=x&n=y", |_| unreachable!()),
        LinkResolution::NotFound
    );
    assert_eq!(manager.resolution(), &FocusResolution::Required);
}

#[test]
fn shortcuts_only_show_root_candidates_when_required() {
    let mut manager = FocusLeaseManager::new("a".into());
    let candidates = (0..12)
        .map(|n| FocusCandidate {
            work_uid: format!("w{n}"),
            reference: format!("{n}"),
        })
        .collect::<Vec<_>>();
    let child: HashSet<_> = ["w0"].into();
    assert!(manager.shortcuts(&candidates, &child).is_empty());
    manager
        .sync(FocusResolution::Required, 0, 0, false)
        .unwrap();
    let visible = manager.shortcuts(&candidates, &child);
    assert_eq!(visible.len(), 9);
    assert_eq!(visible[0].work_uid, "w1");
    manager.disconnected();
    assert!(manager.shortcuts(&candidates, &child).is_empty());
}
