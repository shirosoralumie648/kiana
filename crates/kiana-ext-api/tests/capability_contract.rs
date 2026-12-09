use std::error::Error;
use std::path::{Path, PathBuf};

use kiana_ext_api::{
    ExtensionApiError, ExtensionCapabilities, ExtensionCapability, ExtensionCapabilityManifest,
    check_capability,
};

#[test]
fn missing_manifest_grants_nothing() {
    use ExtensionCapability::*;

    let manifest: ExtensionCapabilityManifest = serde_json::from_str("{}").unwrap();
    assert_eq!(manifest, ExtensionCapabilityManifest::default());
    for (operation, name) in [
        (ShellExec, "shell_exec"),
        (FsRead(Path::new("file")), "fs_read_roots"),
        (FsWrite(Path::new("file")), "fs_write_roots"),
        (NetworkHost("api.example.test"), "allowed_hosts"),
        (ProviderIntercept, "provider_intercept"),
        (ProviderRegister, "provider_register"),
        (McpRegister, "mcp_register"),
        (TerminalRawInput, "terminal_raw_input"),
        (SessionMutate, "session_mutate"),
        (EnvRead, "env_read"),
        (MemoryPages(1), "memory_max_pages"),
        (Fuel(1), "fuel"),
        (TimeoutMs(1), "timeout_ms"),
    ] {
        assert!(matches!(
            check_capability(&manifest.capabilities, operation),
            Err(ExtensionApiError::CapabilityDenied { capability }) if capability == name
        ));
    }

    let manifest: ExtensionCapabilityManifest =
        serde_json::from_str(r#"{"capabilities":{"providerIntercept":true}}"#).unwrap();
    assert!(manifest.capabilities.provider_intercept);
    assert!(!manifest.capabilities.provider_register);
    assert!(!manifest.capabilities.shell_exec);
}

#[test]
fn granted_paths_distinguish_read_write_and_path_components() {
    use ExtensionCapability::{FsRead, FsWrite};

    let base = std::env::current_dir().unwrap();
    let root = base.join("project");
    let write_root = root.join("out");
    let grant = ExtensionCapabilities {
        fs_read_roots: vec![root.clone(), PathBuf::from("relative")],
        fs_write_roots: vec![write_root.clone()],
        ..ExtensionCapabilities::default()
    };
    assert!(check_capability(&grant, FsRead(&root)).is_ok());
    assert!(check_capability(&grant, FsRead(&root.join("in"))).is_ok());
    assert!(check_capability(&grant, FsWrite(&write_root.join("file"))).is_ok());
    assert!(check_capability(&grant, FsWrite(&root.join("in"))).is_err());
    assert!(check_capability(&grant, FsRead(&root.join("../secret"))).is_err());
    assert!(check_capability(&grant, FsRead(&base.join("project-extra/file"))).is_err());
    assert!(check_capability(&grant, FsRead(Path::new("relative/file"))).is_err());
}

#[test]
fn granted_hosts_are_exact_and_budgets_have_positive_limits() {
    use ExtensionCapability::{Fuel, MemoryPages, NetworkHost, TimeoutMs};

    let grant = ExtensionCapabilities {
        allowed_hosts: vec!["API.EXAMPLE.TEST.".into(), "::1".into(), "*.test".into()],
        memory_max_pages: 2,
        fuel: 8,
        timeout_ms: 100,
        ..ExtensionCapabilities::default()
    };
    for host in ["api.example.test", "0:0:0:0:0:0:0:1"] {
        assert!(
            check_capability(&grant, NetworkHost(host)).is_ok(),
            "{host}"
        );
    }
    for host in [
        "api.example.test.evil.test",
        "https://api.example.test",
        "api.example.test:443",
        "sub.api.example.test",
        "api.example.test..",
        "*.test",
        "[::1]",
    ] {
        assert!(
            check_capability(&grant, NetworkHost(host)).is_err(),
            "{host}"
        );
    }
    for operation in [MemoryPages(2), Fuel(8), TimeoutMs(100)] {
        assert!(check_capability(&grant, operation).is_ok());
    }
    for operation in [MemoryPages(0), MemoryPages(3), Fuel(9), TimeoutMs(101)] {
        assert!(check_capability(&grant, operation).is_err());
    }
}

#[test]
fn manifest_typos_fail_and_serialization_keeps_the_original_error() {
    let error: ExtensionApiError = serde_json::from_str::<ExtensionCapabilityManifest>(
        r#"{"capabilities":{"shellExce":true}}"#,
    )
    .unwrap_err()
    .into();
    assert!(matches!(&error, ExtensionApiError::Serialization(_)));
    assert!(error.source().unwrap().to_string().contains("shellExce"));
}
