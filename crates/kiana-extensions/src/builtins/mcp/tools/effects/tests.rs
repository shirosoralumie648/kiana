use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use super::*;

#[derive(Default)]
struct FakeWriteService {
    commits: Cell<usize>,
    delayed: Cell<usize>,
    accepted_keys: RefCell<HashSet<String>>,
}

enum Failure {
    BeforeDispatch,
    LostResponse,
    DelayedCommit,
}

impl FakeWriteService {
    fn call(&self, attempt: Attempt, args: &Value, failure: Option<Failure>) {
        if matches!(failure, Some(Failure::BeforeDispatch)) {
            attempt.settle(false, false);
            return;
        }
        attempt.dispatched();
        let new = args["key"]
            .as_str()
            .is_none_or(|key| self.accepted_keys.borrow_mut().insert(key.to_owned()));
        if new {
            if matches!(failure, Some(Failure::DelayedCommit)) {
                self.delayed.set(self.delayed.get() + 1);
            } else {
                self.commits.set(self.commits.get() + 1);
            }
        }
        attempt.settle(failure.is_some(), failure.is_none());
    }

    fn settle_delayed(&self) {
        self.commits
            .set(self.commits.get() + self.delayed.replace(0));
    }
}

#[test]
fn pre_dispatch_failure_allows_recovery_and_dropped_in_flight_stays_unknown() {
    let service = FakeWriteService::default();
    let effects = Effects::default();
    let (attempt, args) = effects
        .begin("session", json!({"record":42}), None)
        .unwrap();
    service.call(attempt, &args, Some(Failure::BeforeDispatch));
    let (attempt, args) = effects
        .begin("session", json!({"record":42}), None)
        .unwrap();
    service.call(attempt, &args, None);
    assert_eq!(service.commits.get(), 1);
    let (attempt, _) = effects
        .begin("session", json!({"record":42}), None)
        .unwrap();
    attempt.dispatched();
    drop(attempt);
    assert!(
        effects
            .begin("session", json!({"record":42}), None)
            .is_err()
    );
    assert!(effects.begin("session", json!({"record":43}), None).is_ok());
    assert!(
        effects
            .begin("another-session", json!({"record":42}), None)
            .is_ok()
    );
}

#[test]
fn ambiguous_commits_are_blocked_or_use_the_declared_key() {
    for keyed in [false, true] {
        for failure in [Failure::LostResponse, Failure::DelayedCommit] {
            let service = FakeWriteService::default();
            let effects = Effects::default();
            let args = json!({"record": 42, "owner": "new"});
            let key = keyed.then_some("key");
            let (attempt, original) = effects.begin("session", args, key).unwrap();
            assert!(
                effects
                    .begin("session", json!({"owner":"new","record":42}), key)
                    .is_err()
            );
            service.call(attempt, &original, Some(failure));
            let retry = effects.begin("session", json!({"owner":"new","record":42}), key);
            if keyed {
                let (attempt, reused) = retry.unwrap();
                assert_eq!(reused["key"], original["key"]);
                service.call(attempt, &reused, None);
            } else {
                assert!(retry.is_err());
            }
            service.settle_delayed();
            assert_eq!(service.commits.get(), 1);
        }
    }
}

fn readback() -> Readback {
    serde_json::from_value(json!({
        "tool": "ticket_get",
        "objectId": "id",
        "readObjectArgument": "id",
        "scope": {"project":"project"},
        "readVersion": "version",
        "writeVersion": "version",
        "writeSuccessField": "saved",
        "expectedArgument": "owner",
        "observedField": "owner",
        "timeoutMs": 500
    }))
    .unwrap()
}

#[test]
fn compares_target_scope_version_and_field_independently() {
    let rule = readback();
    assert!(rule.valid());
    let args = json!({"project":"P","owner":"new"});
    let write = json!({"id":7,"version":2,"saved":true});
    let request = rule.request(&args, &write).unwrap();
    for (read, expected) in [
        (
            json!({"id":7,"project":"P","version":2,"owner":"new"}),
            "observed",
        ),
        (
            json!({"id":8,"project":"P","version":2,"owner":"new"}),
            "unverified",
        ),
        (
            json!({"id":7,"project":"Q","version":2,"owner":"new"}),
            "unverified",
        ),
        (
            json!({"id":7,"project":"P","version":1,"owner":"old"}),
            "unverified",
        ),
        (
            json!({"id":7,"project":"P","version":"v3","owner":"new"}),
            "unverified",
        ),
        (
            json!({"id":7,"project":"P","version":3,"owner":"other"}),
            "conflict",
        ),
        (json!({"id":7,"project":"P","version":3}), "unverified"),
    ] {
        assert_eq!(rule.compare(&request, &read).0, expected);
    }
    assert!(rule.request(&args, &json!({"version":2})).is_none());
    assert!(rule.request(&json!({"owner":"new"}), &write).is_none());
}

#[test]
fn transport_errors_are_typed_and_unknown_is_not_a_success_receipt() {
    assert!(ambiguous(&McpTransportError::timed_out()));
    assert!(!ambiguous(&McpTransportError::new("timeout")));
    let result = unknown("fake", "write", "Outcome unknown.");
    assert_eq!(result.details["remoteEffect"]["status"], "unknown");
    assert_eq!(result.is_error, Some(true));
    assert!(result.structured_content.is_none());
}

#[tokio::test]
async fn readback_is_opt_in_bounded_and_never_calls_a_writer() {
    let mut rule = readback();
    rule.timeout_ms = 5;
    let args = json!({"project":"P","owner":"new"});
    let mut output = unknown("fake", "ticket_set_owner", "fixture");
    output.is_error = None;
    output.structured_content =
        Some(json!({"structuredContent":{"saved":true,"id":7,"version":2}}));
    let missing: ResolveRead = Arc::new(|_| None);
    observe_with(
        &rule,
        &missing,
        "write",
        &args,
        &mut output,
        |_, _, _| {
            panic!("unavailable reader must not dispatch");
        },
        None,
    )
    .await;
    assert_eq!(
        output.details["remoteEffect"]["reason"],
        "read_tool_unavailable"
    );

    let resolve: ResolveRead =
        Arc::new(|tool| (tool == "ticket_get").then(|| "read_only_host_name".to_owned()));
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let query_calls = Arc::clone(&calls);
    observe_with(
        &rule,
        &resolve,
        "write",
        &args,
        &mut output,
        move |tool, arguments, _| {
            assert_eq!(tool, "read_only_host_name");
            assert_eq!(arguments, json!({"project":"P", "id":7}));
            query_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Box::pin(std::future::pending())
        },
        None,
    )
    .await;
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!(output.details["remoteEffect"]["reason"], "read_timeout");
    assert_eq!(output.details["remoteEffect"]["writeCallId"], "write");
    assert_eq!(output.is_error, None);

    output.structured_content =
        Some(json!({"structuredContent":{"saved":false,"id":7,"version":2}}));
    observe_with(
        &rule,
        &resolve,
        "write",
        &args,
        &mut output,
        |_, _, _| {
            panic!("a negative write result must not dispatch a reader");
        },
        None,
    )
    .await;
    assert_eq!(
        output.details["remoteEffect"]["reason"],
        "write_response_unconfirmed"
    );
}
