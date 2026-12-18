const REFERENCE: &str = include_str!("../../../docs/wiki/reference/sandbox.md");
const GUIDE: &str = include_str!("../../../docs/wiki/user/sandbox.md");
const TROUBLESHOOTING: &str = include_str!("../../../docs/wiki/user/troubleshooting.md");
const START_HERE: &str = include_str!("../../../docs/wiki/maintainer/onboarding.md");
const ARCHITECTURE: &str = include_str!("../../../docs/wiki/reference/ARCHITECTURE.md");
const ADR: &str = include_str!("../../../docs/wiki/decisions/ADR-017-SANDBOX-PLATFORM.md");

#[test]
fn docs_sandbox_retires_stale_platform_claims() {
    for (name, document) in [
        ("SANDBOX", REFERENCE),
        ("sandbox guide", GUIDE),
        ("troubleshooting", TROUBLESHOOTING),
        ("START_HERE", START_HERE),
        ("ARCHITECTURE", ARCHITECTURE),
        ("ADR-017", ADR),
    ] {
        for obsolete in ["seatbelt 尚未实现", "后端尚未实现", "bubblewrap + Landlock"] {
            assert!(!document.contains(obsolete), "{name}: {obsolete}");
        }
    }
}

#[test]
fn docs_sandbox_covers_configuration_and_cli() {
    for document in [REFERENCE, GUIDE] {
        for term in [
            "sandbox.mode",
            "sandbox.backend",
            "sandbox.bwrapPath",
            "sandbox.filesystem.writableRoots",
            "sandbox.filesystem.readOnlySubpaths",
            "sandbox.filesystem.protectDefaults",
            "sandbox.network.enabled",
            "--sandbox",
            "--sandbox-backend",
            "--no-sandbox",
            "/sandbox",
        ] {
            assert!(document.contains(term), "missing {term}");
        }
    }
}

#[test]
fn docs_sandbox_names_the_runtime_event() {
    for document in [REFERENCE, GUIDE, TROUBLESHOOTING, ADR] {
        assert!(document.contains("sandbox_degraded"));
        assert!(!document.contains("sandbox.degraded"));
        assert!(document.contains("JSONL"));
    }
}

#[test]
fn docs_sandbox_covers_each_platform() {
    for document in [REFERENCE, GUIDE, TROUBLESHOOTING, START_HERE, ADR] {
        for term in ["Linux", "macOS", "Windows", "WSL2", "Seatbelt"] {
            assert!(document.contains(term), "missing {term}");
        }
    }
}

#[test]
fn docs_sandbox_records_seatbelt_provenance_and_shared_scratch() {
    for term in [
        "Apache-2.0",
        "codex-rs/sandboxing",
        "/private/tmp",
        "/private/var/tmp",
    ] {
        assert!(ADR.contains(term), "missing {term}");
    }
    assert!(REFERENCE.contains("/private/tmp"));
    assert!(GUIDE.contains("/private/tmp"));
}
