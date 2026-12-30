use super::*;
use kiana_config::settings::env::EnvSnapshot;

#[test]
fn environment_escapes_values_and_reports_internal_families() {
    let snapshot = EnvSnapshot::from_map(
        [
            (
                "KIANA_OUTPUT_LANGUAGE".to_owned(),
                "a\nb\t\u{1b}".to_owned(),
            ),
            ("KIANA_EVAL_DOCTOR".to_owned(), "".to_owned()),
            (
                "KIANA_INTERNAL_DISPATCH_LIMITS".to_owned(),
                "reviewed-digest".to_owned(),
            ),
        ]
        .into_iter()
        .collect(),
    );
    let report = render_environment(&snapshot);

    assert!(report.contains("KIANA_EVAL_DOCTOR Internal process ***\n"));
    assert!(report.contains("KIANA_INTERNAL_DISPATCH_LIMITS Internal process ***\n"));
    assert!(!report.contains("reviewed-digest"));
    assert!(report.contains("KIANA_OUTPUT_LANGUAGE A process a\\nb\\t\\u{1b}\n"));
    assert!(!report.contains("KIANA_SESSION_ID "));
}

#[test]
fn status_labels_and_prefixes_are_stable() {
    assert_eq!(CheckStatus::Ok.label(), "OK");
    assert_eq!(CheckStatus::Warn.label(), "WARN");
    assert_eq!(CheckStatus::Fail.label(), "FAIL");
    assert_eq!(CheckStatus::Ok.prefix().len(), 7);
    assert_eq!(CheckStatus::Warn.prefix().len(), 7);
    assert_eq!(CheckStatus::Fail.prefix().len(), 7);
}

#[test]
fn version_check_uses_the_package_version() {
    let check = version_check();
    assert_eq!(check.name, "version");
    assert_eq!(check.status, CheckStatus::Ok);
    assert!(check.detail.contains(env!("CARGO_PKG_VERSION")));
    assert!(check.detail.contains(std::env::consts::OS));
    assert!(check.detail.contains(std::env::consts::ARCH));
}

#[test]
fn terminal_warns_only_on_a_tty_with_limited_term() {
    let base = TerminalInfo {
        term: Some("xterm-256color".to_string()),
        colorterm: Some("truecolor".to_string()),
        stdin_is_tty: true,
        stdout_is_tty: true,
    };
    assert_eq!(evaluate_terminal(&base).status, CheckStatus::Ok);

    let missing = TerminalInfo {
        term: None,
        ..base.clone()
    };
    assert_eq!(evaluate_terminal(&missing).status, CheckStatus::Warn);

    let dumb = TerminalInfo {
        term: Some("dumb".to_string()),
        ..base.clone()
    };
    assert_eq!(evaluate_terminal(&dumb).status, CheckStatus::Warn);

    let redirected = TerminalInfo {
        stdout_is_tty: false,
        ..dumb
    };
    assert_eq!(evaluate_terminal(&redirected).status, CheckStatus::Ok);
}

#[test]
fn report_lists_every_check_with_status_and_summary() {
    let checks = vec![
        Check::ok("version", "1.0.0 (linux x86_64)"),
        Check::warn("auth", "not configured", "set an API key"),
        Check::fail("settings.global", "invalid", "fix the file"),
    ];
    let report = render_report(&checks, &ConfigLayerView::empty());
    assert!(report.starts_with("Kiana doctor (read-only)\n\n"));
    assert!(report.contains("[OK]   version: 1.0.0"));
    assert!(report.contains("[WARN] auth: not configured"));
    assert!(report.contains("       hint: set an API key"));
    assert!(report.contains("[FAIL] settings.global: invalid"));
    assert!(report.ends_with("Summary: 1 OK, 1 WARN, 1 FAIL"));
}

#[test]
fn json_report_marks_missing_audit_check_as_warn() {
    let report = render_json_report(&[], &ConfigLayerView::empty());
    assert!(!report.contains('\n'));
    let report = kiana_json::parse(&report).unwrap();
    assert_eq!(
        report,
        json!({
            "ok": true,
            "checks": [],
            "config": {
                "fingerprint": "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                "layers": [],
                "watch": {
                    "status": "warn",
                    "detail": "config watch check was not collected",
                },
                "audit": {
                    "status": "warn",
                    "detail": "config audit check was not collected",
                },
                "inactive": {
                    "status": "ok",
                    "detail": "所检查的配置层中未发现已知无作用的设置",
                },
            },
        })
    );
}

#[test]
fn json_report_serializes_status_and_null_hint() {
    let checks = [
        Check::warn(CONFIG_AUDIT_CHECK, "unreadable", "check permissions"),
        Check::ok("version", "available"),
    ];
    let report = render_json_report(&checks, &ConfigLayerView::empty());
    let report = kiana_json::parse(&report).unwrap();
    assert_eq!(
        report["checks"],
        json!([
            {
                "name": "config.audit",
                "status": "warn",
                "detail": "unreadable",
                "hint": "check permissions",
            },
            {
                "name": "version",
                "status": "ok",
                "detail": "available",
                "hint": null,
            },
        ])
    );
    assert_eq!(
        report["config"]["audit"],
        json!({ "status": "warn", "detail": "unreadable" })
    );
}

#[test]
fn exit_code_is_one_only_when_something_fails() {
    let ok = vec![Check::ok("a", "ok"), Check::warn("b", "warn", "hint")];
    assert_eq!(exit_code(&ok), 0);
    let failed = vec![Check::fail("c", "fail", "hint")];
    assert_eq!(exit_code(&failed), 1);
}

#[test]
fn long_details_are_single_line_and_truncated() {
    let long = format!("first line\n{}", "x".repeat(400));
    let detail = one_line(&long);
    assert!(!detail.contains('\n'));
    assert!(detail.ends_with("..."));
    assert!(detail.chars().count() <= 300);
}
