use super::*;
use crate::SandboxPolicy;

const FAILED: ExecutionStatus = ExecutionStatus::ConfirmedExit {
    code: 1,
    signal: None,
};

#[test]
fn write_denial_requests_only_the_immediate_existing_parent() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("package output");
    let policy = ExecutionPolicy::new(
        SandboxPolicy::workspace_write(workspace.path()),
        workspace.path(),
    );
    let stderr = format!(
        "touch: cannot touch '{}': Read-only file system",
        target.display()
    );
    let mut input = DenialInput::new(&FAILED, &stderr);
    input.command = Some("touch package output");

    let card = classify_denial(SandboxType::LinuxBubblewrap, &policy, input).unwrap();

    assert_eq!(
        card.kind,
        SandboxViolationKind::WriteDenied { path: target }
    );
    assert_eq!(card.evidence, DenialEvidence::Stderr);
    assert_eq!(
        card.suggested_retry,
        Some(SuggestedRetry {
            permission: RetryPermission::WriteDirectory(outside.path().canonicalize().unwrap()),
        })
    );
    assert!(card.to_string().contains("for one retry"));
    assert!(card.to_string().contains("touch package output"));
}

#[test]
fn recognizes_shell_redirection_failure_with_an_unquoted_absolute_path() {
    let workspace = tempfile::tempdir().unwrap();
    let target = workspace.path().join("mixed Case output");
    let policy = ExecutionPolicy::new(SandboxPolicy::read_only(), workspace.path());
    let stderr = format!("/bin/sh: 1: cannot create {}: EACCES", target.display());
    let card = classify_denial(
        SandboxType::LinuxBubblewrap,
        &policy,
        DenialInput::new(&FAILED, &stderr),
    )
    .unwrap();
    assert_eq!(
        card.kind,
        SandboxViolationKind::WriteDenied { path: target }
    );
}

#[test]
fn recognizes_protected_reads_and_preserves_hard_denials() {
    let workspace = tempfile::tempdir().unwrap();
    let secret = workspace.path().join("project credentials");
    let policy = ExecutionPolicy::new(
        SandboxPolicy::workspace_write(workspace.path())
            .with_unreadable_paths(vec![secret.clone()]),
        workspace.path(),
    );
    let mut stderr = format!("cat: '{}': 权限不够", secret.display());
    let card = classify_denial(
        SandboxType::MacosSeatbelt,
        &policy,
        DenialInput::new(&FAILED, &stderr),
    )
    .unwrap();
    assert_eq!(card.kind, SandboxViolationKind::ReadDenied { path: secret });
    assert_eq!(card.suggested_retry, None);

    let hook = workspace.path().join(".git/hooks/pre-commit");
    stderr = format!("touch: cannot touch '{}': EROFS", hook.display());
    let card = classify_denial(
        SandboxType::LinuxBubblewrap,
        &policy,
        DenialInput::new(&FAILED, &stderr),
    )
    .unwrap();
    assert_eq!(card.kind, SandboxViolationKind::WriteDenied { path: hook });
    assert_eq!(card.suggested_retry, None);
    assert!(
        classify_denial(
            SandboxType::LinuxLandlock,
            &policy,
            DenialInput::new(&FAILED, &stderr)
        )
        .is_none()
    );
}

#[test]
fn records_the_observed_os_error_for_a_relative_path() {
    let workspace = tempfile::tempdir().unwrap();
    let policy = ExecutionPolicy::new(SandboxPolicy::read_only(), workspace.path());
    let error = io::Error::from(io::ErrorKind::ReadOnlyFilesystem);
    let mut input = DenialInput::new(&FAILED, "build: ./output");
    input.os_error = Some(&error);
    let card = classify_denial(SandboxType::LinuxLandlock, &policy, input).unwrap();
    assert_eq!(
        card.kind,
        SandboxViolationKind::WriteDenied {
            path: workspace.path().join("output")
        }
    );
    assert_eq!(
        card.evidence,
        DenialEvidence::OsError(io::ErrorKind::ReadOnlyFilesystem)
    );
}

#[test]
fn does_not_blame_sandbox_for_acl_or_unconfirmed_results() {
    let workspace = tempfile::tempdir().unwrap();
    let policy = ExecutionPolicy::new(
        SandboxPolicy::workspace_write(workspace.path()),
        workspace.path(),
    );
    let stderr = "touch: cannot touch 'output': Permission denied";
    assert!(
        classify_denial(
            SandboxType::LinuxBubblewrap,
            &policy,
            DenialInput::new(&FAILED, stderr)
        )
        .is_none()
    );

    let disabled = ExecutionPolicy::new(SandboxPolicy::read_only(), workspace.path());
    let unconfirmed = ExecutionStatus::Unconfirmed {
        reason: "relay stopped".into(),
    };
    let succeeded = ExecutionStatus::ConfirmedExit {
        code: 0,
        signal: None,
    };
    for status in [&unconfirmed, &succeeded] {
        assert!(
            classify_denial(
                SandboxType::LinuxBubblewrap,
                &disabled,
                DenialInput::new(status, stderr)
            )
            .is_none()
        );
    }
    assert!(
        classify_denial(
            SandboxType::None,
            &disabled,
            DenialInput::new(&FAILED, stderr)
        )
        .is_none()
    );
}

#[test]
fn distinguishes_network_policy_from_other_connectivity_errors() {
    let workspace = tempfile::tempdir().unwrap();
    let disabled = ExecutionPolicy::new(SandboxPolicy::read_only(), workspace.path());
    let enabled = ExecutionPolicy::new(SandboxPolicy::read_only_with_network(), workspace.path());
    let stderr = "curl: (6) Could not resolve host: crates.io";
    let input = DenialInput::new(&FAILED, stderr);
    let card = classify_denial(SandboxType::LinuxBubblewrap, &disabled, input).unwrap();
    assert_eq!(
        card.kind,
        SandboxViolationKind::NetworkDisabled {
            domain: Some("crates.io".into()),
            port: None
        }
    );
    assert_eq!(card.suggested_retry, None);
    assert!(classify_denial(SandboxType::LinuxBubblewrap, &enabled, input).is_none());
}

#[test]
fn uses_host_proxy_evidence_and_only_suggests_missing_allow_rules() {
    let workspace = tempfile::tempdir().unwrap();
    let proxy_only = SandboxPolicy::read_only().with_network_policy(NetworkPolicy::ProxyOnly {
        endpoint: "127.0.0.1:30000".parse().unwrap(),
        host_addresses: Vec::new(),
    });
    let policy = ExecutionPolicy::new(proxy_only, workspace.path());
    let stderr = "curl: (56) CONNECT tunnel failed, response 403";
    let mut input = DenialInput::new(&FAILED, stderr);
    assert!(classify_denial(SandboxType::LinuxBubblewrap, &policy, input).is_none());

    let mut denial = ProxyDenial {
        domain: Some("api.example.com".into()),
        port: Some(443),
        reason: ProxyDenialReason::NotAllowed,
    };
    input.proxy_denial = Some(&denial);
    let card = classify_denial(SandboxType::LinuxBubblewrap, &policy, input).unwrap();
    assert_eq!(card.evidence, DenialEvidence::ManagedProxy);
    assert_eq!(
        card.kind,
        SandboxViolationKind::NetworkDomainDenied {
            domain: Some("api.example.com".into()),
            port: Some(443),
            reason: ProxyDenialReason::NotAllowed,
        }
    );
    assert_eq!(
        card.suggested_retry,
        Some(SuggestedRetry {
            permission: RetryPermission::ConnectDomain {
                domain: "api.example.com".into(),
                port: 443,
            }
        })
    );

    for reason in [
        ProxyDenialReason::ExplicitlyDenied,
        ProxyDenialReason::IneligibleDestination,
        ProxyDenialReason::BlockedProtocol,
    ] {
        denial.reason = reason;
        let input = DenialInput {
            proxy_denial: Some(&denial),
            ..DenialInput::new(&FAILED, stderr)
        };
        let card = classify_denial(SandboxType::LinuxBubblewrap, &policy, input).unwrap();
        assert_eq!(card.suggested_retry, None);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn kernel_signal_counts_as_syscall_denial_without_a_retry() {
    let workspace = tempfile::tempdir().unwrap();
    let policy = ExecutionPolicy::new(SandboxPolicy::read_only(), workspace.path());
    let status = ExecutionStatus::ConfirmedExit {
        code: 128 + libc::SIGSYS,
        signal: Some(libc::SIGSYS),
    };
    let input = DenialInput::new(&status, "");
    let card = classify_denial(SandboxType::LinuxLandlock, &policy, input).unwrap();
    assert_eq!(card.kind, SandboxViolationKind::SyscallDenied);
    assert_eq!(card.evidence, DenialEvidence::ExitSignal);
    assert_eq!(card.suggested_retry, None);
}

#[cfg(unix)]
#[test]
fn reports_a_symlink_escape_without_suggesting_access_to_the_destination() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = workspace.path().join("link/output");
    std::os::unix::fs::symlink(outside.path(), workspace.path().join("link")).unwrap();
    let policy = ExecutionPolicy::new(
        SandboxPolicy::workspace_write(workspace.path()),
        workspace.path(),
    );
    let stderr = "touch: cannot touch 'link/output': Permission denied";
    let card = classify_denial(
        SandboxType::LinuxBubblewrap,
        &policy,
        DenialInput::new(&FAILED, stderr),
    )
    .unwrap();
    assert_eq!(
        card.kind,
        SandboxViolationKind::SymlinkEscape {
            path: target,
            resolved: outside.path().canonicalize().unwrap().join("output")
        }
    );
    assert_eq!(card.suggested_retry, None);
}

#[test]
fn git_128_read_only_diagnostic_is_not_a_retry_grant() {
    let workspace = tempfile::tempdir().unwrap();
    let target = workspace.path().join(".git/index.lock");
    let policy = ExecutionPolicy::new(
        SandboxPolicy::workspace_write(workspace.path()),
        workspace.path(),
    );
    let status = ExecutionStatus::ConfirmedExit {
        code: 128,
        signal: None,
    };
    let output = format!(
        "fatal: Unable to create '{}': Read-only file system",
        target.display()
    );
    let denial = classify_denial(
        SandboxType::LinuxBubblewrap,
        &policy,
        DenialInput::new(&status, &output),
    )
    .unwrap();
    assert_eq!(
        denial.kind,
        SandboxViolationKind::WriteDenied { path: target }
    );
    assert_eq!(denial.suggested_retry, None);
    assert!(
        classify_denial(
            SandboxType::LinuxBubblewrap,
            &policy,
            DenialInput::new(&status, "fatal: not a git repository")
        )
        .is_none()
    );
}
