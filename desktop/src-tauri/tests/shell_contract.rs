use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

use kiana_desktop_shell::{
    commands::{Backend, CommandName},
    security::{CSP, TAURI_CONFIG, WindowRole, allows_external_url, validate_csp},
    smoke::{validate_capabilities, validate_operation_map},
};
use kiana_session_core::work_protocol::{
    MAX_SAFE_SEQ,
    commands::ApprovalDecision,
    errors::{ErrorCode, ProtocolError},
};
use serde_json::{Value, json};

#[test]
fn config_matches_golden_and_grants_only_scoped_ipc() {
    validate_csp(TAURI_CONFIG).unwrap();
    let config: Value = serde_json::from_str(TAURI_CONFIG).unwrap();
    assert_eq!(
        config["app"]["security"]["capabilities"],
        json!(["main", "mini"])
    );
    assert!(!CSP.contains("unsafe-inline"));
    assert!(!CSP.contains("unsafe-eval"));
    assert!(
        validate_csp(&TAURI_CONFIG.replace("http://ipc.localhost", "https://example.com")).is_err()
    );
    validate_capabilities().unwrap();
}

#[test]
fn operation_map_matches_registry_and_wire_envelope() {
    validate_operation_map().unwrap();
    let args = json!({"work_uid": "w-1", "command": "run.pause", "payload": {},
        "idempotency_key": "key-1"});
    let command = CommandName::WorkCommand
        .decode(WindowRole::Main, args.clone())
        .unwrap();
    let frame = command.wire_json(WindowRole::Main, "c-1").unwrap().unwrap();
    assert!(frame.ends_with('\n'));
    assert_eq!(frame.lines().count(), 1);
    let wire: Value = serde_json::from_str(&frame).unwrap();
    assert_eq!(wire["v"], 1);
    assert_eq!(wire["schema_version"], 3);
    assert_eq!(wire["kind"], "command");
    assert_eq!(wire["method"], "work.command");
    assert_eq!(wire["id"], "c-1");
    assert_eq!(wire["params"]["command"], "run.pause");
    assert_eq!(wire["params"]["idempotency_key"], "key-1");

    let mut injected = args.clone();
    let extra = ["operation", "id"].join("_");
    injected[&extra] = json!("pause");
    assert!(wire["params"].get(&extra).is_none());
    assert_eq!(
        CommandName::WorkCommand
            .decode(WindowRole::Main, injected)
            .unwrap_err(),
        ErrorCode::InvalidParams
    );

    let mut injected = args.clone();
    injected["payload"][&extra] = json!("pause");
    let command = CommandName::WorkCommand
        .decode(WindowRole::Main, injected)
        .unwrap();
    assert_eq!(
        command.wire_json(WindowRole::Main, "c-1"),
        Err(ErrorCode::InvalidParams)
    );

    for (disallowed, expected) in [
        ("context.expand", ErrorCode::CapabilityDenied),
        ("work.verify", ErrorCode::DeprecatedMethod),
        ("unknown", ErrorCode::MethodNotFound),
        ("pause", ErrorCode::MethodNotFound),
    ] {
        let mut input = args.clone();
        input["command"] = json!(disallowed);
        let result = CommandName::WorkCommand
            .decode(WindowRole::Main, input)
            .and_then(|call| call.wire_json(WindowRole::Main, "c-1"));
        assert_eq!(result, Err(expected), "{disallowed}");
    }
    let mut missing_work = args;
    missing_work["work_uid"] = json!(" ");
    let command = CommandName::WorkCommand
        .decode(WindowRole::Main, missing_work)
        .unwrap();
    assert_eq!(
        command.wire_json(WindowRole::Main, "c-1"),
        Err(ErrorCode::InvalidParams)
    );
}

#[test]
fn mini_grants_only_open_view_reads() {
    assert_eq!(
        WindowRole::from_label("unknown"),
        Err(ErrorCode::CapabilityDenied)
    );
    for &name in CommandName::ALL {
        if name != CommandName::DetailRead {
            assert_eq!(
                name.decode(WindowRole::Mini, json!({})).unwrap_err(),
                ErrorCode::CapabilityDenied,
                "{}",
                name.invoke()
            );
        }
    }
    let open = CommandName::DetailRead
        .decode(
            WindowRole::Mini,
            json!({"kind": "return_view", "id": "work-1"}),
        )
        .unwrap();
    assert!(open.wire_json(WindowRole::Mini, "c-1").unwrap().is_some());
    let approval = CommandName::DetailRead
        .decode(
            WindowRole::Mini,
            json!({"kind": "approval", "id": "approval-1"}),
        )
        .unwrap();
    assert_eq!(
        approval.wire_json(WindowRole::Mini, "c-1"),
        Err(ErrorCode::CapabilityDenied)
    );
}

#[test]
fn only_deny_is_valid_for_batches_and_sequences_are_checked() {
    let frame = |decision| {
        let args = json!({"items": [{"approval_id": "a-1", "decision_seq": 0}],
            "reason": "user declined", "decision": decision});
        CommandName::ApprovalDecideBatch
            .decode(WindowRole::Main, args)
            .and_then(|call| call.wire_json(WindowRole::Main, "c-1"))
    };
    let wire: Value =
        serde_json::from_str(&frame(ApprovalDecision::Deny).unwrap().unwrap()).unwrap();
    assert_eq!(wire["method"], "approval.decide_batch");
    assert_eq!(
        wire["params"]["items"][0],
        json!({"approval_id": "a-1", "decision_seq": 0})
    );
    assert!(wire["params"].get("decision").is_none());
    for decision in [ApprovalDecision::AllowOnce, ApprovalDecision::AllowAlways] {
        assert_eq!(frame(decision), Err(ErrorCode::InvalidParams));
    }
    let nested_decision = json!({
        "items": [{"approval_id": "a-1", "decision_seq": 0, "decision": ApprovalDecision::AllowAlways}],
        "reason": "user declined",
    });
    assert_eq!(
        CommandName::ApprovalDecideBatch
            .decode(WindowRole::Main, nested_decision)
            .unwrap_err(),
        ErrorCode::InvalidParams,
    );
    for args in [
        json!({"approval_id": "", "decision_seq": 0, "decision": ApprovalDecision::Deny}),
        json!({"approval_id": "a-1", "decision_seq": MAX_SAFE_SEQ + 1, "decision": ApprovalDecision::Deny}),
        json!({"approval_id": "a-1", "decision": ApprovalDecision::Deny}),
    ] {
        let result = CommandName::ApprovalDecide
            .decode(WindowRole::Main, args)
            .and_then(|call| call.wire_json(WindowRole::Main, "c-1"));
        assert_eq!(result, Err(ErrorCode::InvalidParams));
    }
}

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "kiana-shell-contract-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => panic!("{err}"),
            }
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct EvidenceBackend {
    root: PathBuf,
    opened: AtomicUsize,
}

impl Backend for EvidenceBackend {
    fn resolve_evidence(&self, id: &str) -> Result<(PathBuf, PathBuf), ProtocolError> {
        Ok((self.root.clone(), PathBuf::from(id)))
    }

    fn open_evidence(&self, path: &Path) -> Result<(), ProtocolError> {
        assert_eq!(path, self.root.join("ok.txt").canonicalize().unwrap());
        self.opened.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

#[test]
fn evidence_dispatch_checks_the_jail_before_opening() {
    let sandbox = Sandbox::new();
    let root = sandbox.0.join("workspace");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("ok.txt"), "ok").unwrap();
    let outside = sandbox.0.join("outside.txt");
    fs::write(&outside, "outside").unwrap();
    let backend = EvidenceBackend {
        root,
        opened: AtomicUsize::new(0),
    };

    let open = |id: &str| {
        CommandName::EvidenceOpen
            .decode(WindowRole::Main, json!({"evidence_id": id}))
            .unwrap()
            .dispatch(WindowRole::Main, "c-1", &backend)
    };

    assert_eq!(
        open("../outside.txt").unwrap_err().code,
        ErrorCode::InvalidParams
    );
    assert_eq!(
        open(outside.to_str().unwrap()).unwrap_err().code,
        ErrorCode::InvalidParams
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, backend.root.join("escape.txt")).unwrap();
        assert_eq!(
            open("escape.txt").unwrap_err().code,
            ErrorCode::CapabilityDenied
        );
    }
    assert_eq!(backend.opened.load(Ordering::Relaxed), 0);
    assert_eq!(open("ok.txt").unwrap(), json!({"opened": true}));
    assert_eq!(backend.opened.load(Ordering::Relaxed), 1);
}

#[test]
fn only_http_and_https_are_external_urls() {
    for url in [
        "file:///tmp/evidence",
        "javascript:alert(1)",
        "data:text/plain,test",
        "https://",
        "https:///example.com",
        "https://example.com\n",
    ] {
        assert!(!allows_external_url(url), "{url:?}");
    }
    assert!(allows_external_url("https://example.com/work?id=1"));
    assert!(allows_external_url("http://example.com"));
}

#[test]
fn smoke_binary_runs_headless_and_emits_deterministic_json() {
    let bin = env!("CARGO_BIN_EXE_kiana-desktop-shell");
    let output = Command::new(bin)
        .arg("--smoke")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report,
        json!({"ok": true, "schema_version": 3, "host_schema_checked": false})
    );

    let sandbox = Sandbox::new();
    let output = Command::new(bin)
        .args(["--smoke", "--host-bin"])
        .arg(sandbox.0.join("missing-host"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], false);
}
