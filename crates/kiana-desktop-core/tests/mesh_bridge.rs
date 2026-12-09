use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Barrier,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use kiana_desktop_core::{
    DesktopStateV1,
    mesh_bridge::{
        CeilingDenialReason, DesktopLocalCeiling, DesktopMeshConfig, DesktopStepUpQueue,
        EphemeralDesktopGuard, RemoteDispatchRequest, StepUpError, evaluate_remote_dispatch,
    },
};
use serde_json::json;

const HEARTBEAT: Duration = Duration::from_secs(20);
const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(7);

fn config_result(url: &str) -> bool {
    DesktopMeshConfig::new(
        url,
        HEARTBEAT,
        INITIAL_BACKOFF,
        MAX_BACKOFF,
        DesktopLocalCeiling::default(),
    )
    .is_ok()
}

#[test]
fn control_url_allows_wss_and_literal_ipv4_loopback_ws() {
    for url in [
        "wss://mesh.example",
        "wss://mesh.example:443/control?protocol=3",
        "wss://[2001:db8::1]:8443/control",
        "ws://127.0.0.1",
        "ws://127.0.0.1:8765/control?protocol=3",
    ] {
        assert!(config_result(url), "{url:?}");
    }
}

#[test]
fn control_url_rejects_plaintext_remote_and_malformed_authorities() {
    for url in [
        "https://mesh.example/control",
        "ws://mesh.example/control",
        "ws://localhost/control",
        "ws://127.0.0.2/control",
        "ws://127.1/control",
        "ws://[::1]/control",
        "ws://127.0.0.1.mesh.example/control",
        "ws://127.0.0.1@mesh.example/control",
        "ws://mesh.example@127.0.0.1/control",
        "ws://%31%32%37.0.0.1/control",
        "ws://127.0.0.1\\@mesh.example/control",
        "ws://127.0.0.1:65536/control",
        "ws://127.0.0.1:+80/control",
        "ws://127.0.0.1:/control",
        "ws://127.0.0.1/control#fragment",
        "wss://mesh.example\n/control",
        "wss://user:password@mesh.example/control",
        "wss://[invalid]/control",
        "wss:///control",
        "wss://?missing=host",
        "wss://",
    ] {
        assert!(!config_result(url), "{url:?}");
    }
}

#[test]
fn mesh_timing_requires_positive_intervals_and_caps_reconnect_backoff() {
    let policy = DesktopLocalCeiling {
        allow_write: true,
        ..DesktopLocalCeiling::default()
    };
    let config = DesktopMeshConfig::new(
        "wss://mesh.example",
        HEARTBEAT,
        INITIAL_BACKOFF,
        MAX_BACKOFF,
        policy,
    )
    .unwrap();

    assert_eq!(config.control_url(), "wss://mesh.example");
    assert_eq!(config.heartbeat_interval(), HEARTBEAT);
    assert!(config.local_ceiling().allow_write);
    for (attempt, low_ms, high_ms) in [
        (0, 1_000, 1_250),
        (1, 1_500, 2_500),
        (2, 3_000, 5_000),
        (3, 5_250, 7_000),
        (u32::MAX, 5_250, 7_000),
    ] {
        let bounds = Duration::from_millis(low_ms)..=Duration::from_millis(high_ms);
        let samples: [Duration; 16] = std::array::from_fn(|_| config.reconnect_delay(attempt));
        assert!(samples.iter().all(|delay| bounds.contains(delay)));
        assert!(samples.windows(2).any(|pair| pair[0] != pair[1]));
    }

    let fixed = DesktopMeshConfig::new(
        "wss://mesh.example",
        HEARTBEAT,
        INITIAL_BACKOFF,
        INITIAL_BACKOFF,
        DesktopLocalCeiling::default(),
    )
    .unwrap();
    assert_eq!(fixed.reconnect_delay(u32::MAX), INITIAL_BACKOFF);
    let extreme = DesktopMeshConfig::new(
        "wss://mesh.example",
        HEARTBEAT,
        Duration::from_nanos(1),
        Duration::MAX,
        DesktopLocalCeiling::default(),
    )
    .unwrap();
    let bounds = (Duration::MAX - Duration::MAX / 4)..=Duration::MAX;
    assert!(bounds.contains(&extreme.reconnect_delay(u32::MAX)));

    for (heartbeat, initial, maximum) in [
        (Duration::ZERO, INITIAL_BACKOFF, MAX_BACKOFF),
        (HEARTBEAT, Duration::ZERO, MAX_BACKOFF),
        (HEARTBEAT, INITIAL_BACKOFF, INITIAL_BACKOFF / 2),
    ] {
        assert!(
            DesktopMeshConfig::new(
                "wss://mesh.example",
                heartbeat,
                initial,
                maximum,
                DesktopLocalCeiling::default(),
            )
            .is_err()
        );
    }
}

fn ceiling(root: &Path) -> DesktopLocalCeiling {
    DesktopLocalCeiling {
        workspace_roots: vec![root.to_owned()],
        allow_write: true,
        allow_shell: true,
        max_concurrent_tasks: 2,
        require_e2ee: true,
    }
}

fn dispatch(workspace: &Path) -> RemoteDispatchRequest {
    RemoteDispatchRequest {
        workspace_paths: vec![workspace.to_owned()],
        requests_write: false,
        requests_shell: false,
        sandbox_enabled: true,
        active_remote_tasks: 0,
        authenticated_e2ee: true,
    }
}

#[test]
fn dispatch_requires_each_workspace_under_an_allowed_root() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let nested = workspace.join("nested");
    let other_root = temp.path().join("another-root");
    let similar_name = temp.path().join("workspace-sibling");
    let regular_file = workspace.join("file");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir(&other_root).unwrap();
    fs::create_dir(&similar_name).unwrap();
    fs::write(&regular_file, b"").unwrap();

    let mut policy = ceiling(&workspace);
    policy.workspace_roots.push(other_root.clone());
    let mut request = dispatch(&workspace);
    assert_eq!(evaluate_remote_dispatch(&policy, &request), Ok(()));
    request.workspace_paths = vec![nested, other_root];
    assert_eq!(evaluate_remote_dispatch(&policy, &request), Ok(()));

    request.workspace_paths.push(similar_name);
    assert_eq!(
        evaluate_remote_dispatch(&policy, &request),
        Err(CeilingDenialReason::WorkspaceOutsideCeiling)
    );
    for invalid in [
        PathBuf::from("relative"),
        workspace.join("nested").join("..").join("nested"),
        temp.path().join("workspace").join(".."),
    ] {
        assert_eq!(
            evaluate_remote_dispatch(&policy, &dispatch(&invalid)),
            Err(CeilingDenialReason::InvalidWorkspacePath),
            "{invalid:?}"
        );
    }
    assert!(evaluate_remote_dispatch(&policy, &dispatch(&regular_file)).is_err());
    assert!(evaluate_remote_dispatch(&policy, &dispatch(&workspace.join("missing"))).is_err());

    request.workspace_paths.clear();
    assert!(evaluate_remote_dispatch(&policy, &request).is_err());
    assert_eq!(
        evaluate_remote_dispatch(&DesktopLocalCeiling::default(), &dispatch(&workspace)),
        Err(CeilingDenialReason::RemoteDispatchDisabled)
    );
}

#[cfg(unix)]
#[test]
fn dispatch_resolves_symlinks_before_admitting_a_workspace() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let inside = workspace.join("inside");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&inside).unwrap();
    fs::create_dir(&outside).unwrap();
    let safe_alias = workspace.join("safe");
    let escape = workspace.join("escape");
    let dangling = workspace.join("dangling");
    symlink(&inside, &safe_alias).unwrap();
    symlink(&outside, &escape).unwrap();
    symlink(temp.path().join("missing"), &dangling).unwrap();

    let policy = ceiling(&workspace);
    assert_eq!(
        evaluate_remote_dispatch(&policy, &dispatch(&safe_alias)),
        Ok(())
    );
    assert_eq!(
        evaluate_remote_dispatch(&policy, &dispatch(&escape)),
        Err(CeilingDenialReason::WorkspaceOutsideCeiling)
    );
    assert!(evaluate_remote_dispatch(&policy, &dispatch(&dangling)).is_err());
}

#[test]
fn dispatch_hard_denies_excess_permissions_and_capacity() {
    let temp = tempfile::tempdir().unwrap();
    let local_root = temp.path();
    let mut policy = ceiling(local_root);
    policy.allow_write = false;
    policy.allow_shell = false;
    let mut request = dispatch(local_root);
    assert_eq!(evaluate_remote_dispatch(&policy, &request), Ok(()));

    request.requests_write = true;
    assert_eq!(
        evaluate_remote_dispatch(&policy, &request),
        Err(CeilingDenialReason::WriteDenied)
    );
    policy.allow_write = true;
    assert_eq!(evaluate_remote_dispatch(&policy, &request), Ok(()));

    request.requests_write = false;
    request.requests_shell = true;
    assert_eq!(
        evaluate_remote_dispatch(&policy, &request),
        Err(CeilingDenialReason::ShellDenied)
    );
    policy.allow_shell = true;
    assert_eq!(evaluate_remote_dispatch(&policy, &request), Ok(()));

    request.sandbox_enabled = false;
    assert_eq!(
        evaluate_remote_dispatch(&policy, &request),
        Err(CeilingDenialReason::SandboxRequired)
    );
    request.sandbox_enabled = true;
    request.authenticated_e2ee = false;
    assert_eq!(
        evaluate_remote_dispatch(&policy, &request),
        Err(CeilingDenialReason::E2eeRequired)
    );
    policy.require_e2ee = false;
    assert_eq!(evaluate_remote_dispatch(&policy, &request), Ok(()));

    request.active_remote_tasks = 1;
    assert_eq!(evaluate_remote_dispatch(&policy, &request), Ok(()));
    for active in [2, 3, usize::MAX] {
        request.active_remote_tasks = active;
        assert_eq!(
            evaluate_remote_dispatch(&policy, &request),
            Err(CeilingDenialReason::ConcurrencyLimitReached { limit: 2 })
        );
    }
    request.active_remote_tasks = 0;
    policy.max_concurrent_tasks = 0;
    assert_eq!(
        evaluate_remote_dispatch(&policy, &request),
        Err(CeilingDenialReason::ConcurrencyLimitReached { limit: 0 })
    );
}

#[test]
fn ceiling_denial_json_is_structured_and_deterministic() {
    assert_eq!(
        CeilingDenialReason::RemoteDispatchDisabled
            .to_json()
            .unwrap(),
        r#"{"reason":"remote_dispatch_disabled"}"#
    );
    assert_eq!(
        CeilingDenialReason::ConcurrencyLimitReached { limit: 2 }
            .to_json()
            .unwrap(),
        r#"{"reason":"concurrency_limit_reached","limit":2}"#
    );
    assert_eq!(
        CeilingDenialReason::E2eeRequired.to_json().unwrap(),
        r#"{"reason":"e2ee_required"}"#
    );
}

#[test]
fn step_up_checks_monotonic_expiry_at_the_exact_deadline() {
    let start = Instant::now();
    let clock = Arc::new(AtomicU64::new(0));
    let queue = DesktopStepUpQueue::with_clock({
        let clock = clock.clone();
        move || start + Duration::from_millis(clock.load(Ordering::Relaxed))
    });
    let temp = tempfile::tempdir().unwrap();
    let mut request = dispatch(temp.path());
    request.requests_write = true;
    let ttl = Duration::from_millis(10);
    let live = queue
        .enqueue_guest_write("live".into(), request.clone(), ttl)
        .unwrap();
    let expiring = queue
        .enqueue_guest_write("expiring".into(), request, ttl)
        .unwrap();

    clock.store(9, Ordering::Relaxed);
    let approval = queue.decide(live, true).unwrap().unwrap();
    assert_eq!(approval.task_id, "live");
    assert!(approval.request.requests_write);
    assert_eq!(approval.request.workspace_paths, [temp.path().to_owned()]);
    assert!(matches!(
        queue.decide(live, true),
        Err(StepUpError::ExpiredOrConsumed)
    ));

    clock.store(10, Ordering::Relaxed);
    for _ in 0..2 {
        assert!(matches!(
            queue.decide(expiring, true),
            Err(StepUpError::ExpiredOrConsumed)
        ));
    }
}

#[test]
fn step_up_only_queues_write_requests_and_rejection_is_final() {
    let start = Instant::now();
    let queue = DesktopStepUpQueue::with_clock(move || start);
    let temp = tempfile::tempdir().unwrap();
    let mut request = dispatch(temp.path());
    assert!(matches!(
        queue.enqueue_guest_write("read".into(), request.clone(), HEARTBEAT),
        Err(StepUpError::InvalidRequest)
    ));
    request.requests_write = true;
    assert!(matches!(
        queue.enqueue_guest_write("expired".into(), request.clone(), Duration::ZERO),
        Err(StepUpError::InvalidLifetime)
    ));
    let id = queue
        .enqueue_guest_write("write".into(), request, HEARTBEAT)
        .unwrap();
    assert!(queue.decide(id, false).unwrap().is_none());
    assert!(matches!(
        queue.decide(id, true),
        Err(StepUpError::ExpiredOrConsumed)
    ));
}

#[test]
fn step_up_bounds_admission_and_releases_expired_slots() {
    let start = Instant::now();
    let clock = Arc::new(AtomicU64::new(0));
    let max_ttl = Duration::from_millis(20);
    let queue = DesktopStepUpQueue::with_clock_and_limits(
        {
            let clock = Arc::clone(&clock);
            move || start + Duration::from_millis(clock.load(Ordering::Relaxed))
        },
        2,
        max_ttl,
    );
    let temp = tempfile::tempdir().unwrap();
    let mut request = dispatch(temp.path());
    request.requests_write = true;
    let enqueue = |task: &str, ttl| queue.enqueue_guest_write(task.into(), request.clone(), ttl);

    assert_eq!(
        enqueue("overlong", max_ttl + Duration::from_nanos(1)),
        Err(StepUpError::InvalidLifetime)
    );
    let later = enqueue("later", max_ttl).unwrap();
    let earlier = enqueue("earlier", max_ttl / 2).unwrap();
    assert_eq!(
        enqueue("full", max_ttl),
        Err(StepUpError::QueueFull { limit: 2 })
    );

    let entries = queue.list_pending().unwrap();
    assert_eq!(
        entries.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [earlier, later]
    );
    assert_eq!(queue.peek(earlier).unwrap().as_ref(), Some(&entries[0].1));
    assert_eq!(queue.peek(later).unwrap().as_ref(), Some(&entries[1].1));
    assert_eq!(queue.cancel_by_task("missing").unwrap(), 0);
    clock.store(10, Ordering::Relaxed);
    let replacement = enqueue("replacement", max_ttl).unwrap();
    assert!(queue.peek(earlier).unwrap().is_none());
    assert!(queue.peek(replacement).unwrap().is_some());
    assert_eq!(
        queue.decide(later, true).unwrap(),
        Some(entries[1].1.clone())
    );
}

#[test]
fn step_up_default_queue_limits_guest_requests() {
    let queue = DesktopStepUpQueue::default();
    let temp = tempfile::tempdir().unwrap();
    let mut request = dispatch(temp.path());
    request.requests_write = true;
    let ttl = Duration::from_secs(5 * 60);
    assert_eq!(
        queue.enqueue_guest_write("long".into(), request.clone(), ttl + Duration::from_secs(1)),
        Err(StepUpError::InvalidLifetime)
    );
    for index in 0..64 {
        queue
            .enqueue_guest_write(format!("task-{index}"), request.clone(), ttl)
            .unwrap();
    }
    assert_eq!(
        queue.enqueue_guest_write("full".into(), request, ttl),
        Err(StepUpError::QueueFull { limit: 64 })
    );
}

#[test]
fn step_up_cancels_all_live_requests_for_the_task_only() {
    let start = Instant::now();
    let clock = Arc::new(AtomicU64::new(0));
    let queue = DesktopStepUpQueue::with_clock({
        let clock = Arc::clone(&clock);
        move || start + Duration::from_millis(clock.load(Ordering::Relaxed))
    });
    let temp = tempfile::tempdir().unwrap();
    let mut request = dispatch(temp.path());
    request.requests_write = true;
    let enqueue = |task: &str, millis| {
        queue
            .enqueue_guest_write(task.into(), request.clone(), Duration::from_millis(millis))
            .unwrap()
    };
    let expired = enqueue("cancel", 1);
    let first = enqueue("cancel", 5);
    let second = enqueue("cancel", 10);
    let keep = enqueue("keep", 10);

    clock.store(1, Ordering::Relaxed);
    assert_eq!(queue.cancel_by_task("cancel").unwrap(), 2);
    assert_eq!(queue.cancel_by_task("cancel").unwrap(), 0);
    assert!(queue.peek(expired).unwrap().is_none());
    for id in [expired, first, second] {
        assert_eq!(queue.decide(id, true), Err(StepUpError::ExpiredOrConsumed));
    }
    let mut remaining = queue.list_pending().unwrap();
    assert_eq!(remaining.len(), 1);
    let (id, approval) = remaining.pop().unwrap();
    assert_eq!(id, keep);
    assert_eq!(queue.decide(keep, true).unwrap(), Some(approval));
    assert!(queue.list_pending().unwrap().is_empty());
}

#[test]
fn step_up_allows_only_one_concurrent_consumer() {
    let start = Instant::now();
    let queue = DesktopStepUpQueue::with_clock(move || start);
    let temp = tempfile::tempdir().unwrap();
    let mut request = dispatch(temp.path());
    request.requests_write = true;
    let id = queue
        .enqueue_guest_write("concurrent".into(), request, HEARTBEAT)
        .unwrap();
    let barrier = Barrier::new(3);

    let outcomes = thread::scope(|scope| {
        let decisions = std::array::from_fn::<_, 2, _>(|_| {
            scope.spawn(|| {
                barrier.wait();
                queue.decide(id, true)
            })
        });
        barrier.wait();
        decisions.map(|decision| decision.join().unwrap())
    });
    let mut approved = 0;
    for result in outcomes {
        match result {
            Ok(Some(approval)) => {
                assert_eq!(approval.task_id, "concurrent");
                approved += 1;
            }
            Err(StepUpError::ExpiredOrConsumed) => {}
            other => panic!("unexpected decision: {other:?}"),
        }
    }
    assert_eq!(approved, 1);
}

#[test]
fn ephemeral_session_keeps_all_three_sinks_in_memory_until_exit() {
    let temp = tempfile::tempdir().unwrap();
    let desktop_path = temp.path().join("desktop.json");
    let history_path = temp.path().join("history").join("sessions.json");
    fs::write(&desktop_path, br#"{"version":1,"locale":"existing"}"#).unwrap();

    let mut guard = EphemeralDesktopGuard::from_args(["kiana", "--ephemeral"]);
    assert!(guard.is_ephemeral());
    let state = DesktopStateV1 {
        recent_works: vec!["temporary-work".into()],
        ..DesktopStateV1::default()
    };
    let index = json!({"sessions":["temporary-session"]});
    let credential = json!({"token":"temporary-token"});
    guard
        .save_desktop_state(&desktop_path, state.clone())
        .unwrap();
    guard
        .save_history_index(&history_path, index.clone())
        .unwrap();
    guard
        .set_credential("guest".into(), Some(credential.clone()), |_, _| {
            panic!("ephemeral credential reached the persistent backend")
        })
        .unwrap();
    assert_eq!(guard.desktop_state(), Some(&state));
    assert_eq!(guard.history_index(), Some(&index));
    assert_eq!(guard.credential("guest"), Some(&credential));
    guard
        .set_credential("guest".into(), None, |_, _| {
            panic!("ephemeral credential deletion reached the persistent backend")
        })
        .unwrap();
    assert!(guard.credential("guest").is_none());
    guard
        .set_credential("guest".into(), Some(credential), |_, _| {
            panic!("ephemeral credential reached the persistent backend")
        })
        .unwrap();
    drop(guard);

    assert_eq!(
        fs::read(&desktop_path).unwrap(),
        br#"{"version":1,"locale":"existing"}"#
    );
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    assert!(!history_path.parent().unwrap().exists());
    let next_guard = EphemeralDesktopGuard::new(true);
    assert!(next_guard.desktop_state().is_none());
    assert!(next_guard.history_index().is_none());
    assert!(next_guard.credential("guest").is_none());
}

#[test]
fn persistent_session_uses_normal_backends_and_canonical_json() {
    let temp = tempfile::tempdir().unwrap();
    let desktop_path = temp.path().join("desktop.json");
    let history_path = temp.path().join("session-index.json");
    let credential_path = temp.path().join("credential-callback");
    let mut guard = EphemeralDesktopGuard::from_args(["kiana", "--", "--ephemeral"]);
    assert!(!guard.is_ephemeral());

    let state = DesktopStateV1 {
        locale: "en-US".into(),
        ..DesktopStateV1::default()
    };
    guard
        .save_desktop_state(&desktop_path, state.clone())
        .unwrap();
    assert_eq!(DesktopStateV1::load(&desktop_path).unwrap(), state);

    let index = json!({
        "z": { "11": 0.000001, "2": -0.0, "fraction": 1e-7 },
        "10": "ten",
        "2": "two"
    });
    guard.save_history_index(&history_path, index).unwrap();
    assert_eq!(
        fs::read_to_string(&history_path).unwrap(),
        r#"{"2":"two","10":"ten","z":{"2":0,"11":0.000001,"fraction":1e-7}}"#
    );

    let credential = json!({"token":"persistent-token"});
    guard
        .set_credential("owner".into(), Some(credential.clone()), |key, value| {
            assert_eq!(key, "owner");
            assert_eq!(value, Some(&credential));
            fs::write(&credential_path, key)
        })
        .unwrap();
    assert_eq!(fs::read_to_string(&credential_path).unwrap(), "owner");
    guard
        .set_credential("owner".into(), None, |key, value| {
            assert_eq!(key, "owner");
            assert!(value.is_none());
            fs::remove_file(&credential_path)
        })
        .unwrap();
    assert!(!credential_path.exists());
}
