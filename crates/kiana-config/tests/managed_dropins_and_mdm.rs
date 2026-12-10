use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::time::Duration;

use kiana_config::settings::layers::{
    ConfigLayer, ConfigLayerSource, ConfigLayers, ConfigPaths, McpServerDecision, MergedConfig,
};
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::managed_mdm::{
    MACOS_MDM_DOMAIN, MDM_PROBE_TIMEOUT_MS, MdmPolicyReader, MdmProbe, MdmSourceKind,
    PlatformMdmPolicyReader, WINDOWS_MDM_REGISTRY_KEY,
};
use kiana_config::settings::schema::DefaultProjectTrust;
use kiana_config::settings::{DiagnosticKind, SettingsManager, SettingsManagerCreateOptions};
use serde_json::json;

struct Fixture {
    root: tempfile::TempDir,
    paths: ConfigPaths,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths = ConfigPaths {
            system_dir: root.path().join("host"),
            managed_settings: root.path().join("host/managed.json"),
            enterprise_settings: root.path().join("host/enterprise.json"),
            user_settings: root.path().join("user/settings.json"),
        };
        Self { root, paths }
    }

    fn write(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.root.path().join(relative);
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent).unwrap();
        fs::write(&path, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut dir = Some(parent);
            while let Some(current) = dir {
                if !current.starts_with(self.root.path()) {
                    break;
                }
                let _ = fs::set_permissions(current, fs::Permissions::from_mode(0o755));
                dir = current.parent();
            }
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        }
        path
    }

    fn load(&self, reader: &dyn MdmPolicyReader) -> MergedConfig {
        let (layers, errors) =
            ConfigLayers::with_paths_and_mdm(self.root.path(), &self.paths, reader);
        assert!(errors.is_empty(), "{errors:?}");
        layers.resolve().unwrap()
    }

    fn manager(&self, reader: Arc<dyn MdmPolicyReader>) -> SettingsManager {
        SettingsManager::create_with_config_paths_and_mdm(
            self.root.path().to_str().unwrap(),
            self.root.path().join("agent").to_str().unwrap(),
            SettingsManagerCreateOptions::default(),
            &self.paths,
            SettingsLoadPolicy::default(),
            reader,
        )
    }
}

#[derive(Default)]
struct FakeReader {
    primary: Vec<MdmSourceKind>,
    fallback: Option<MdmSourceKind>,
    payloads: Vec<(MdmSourceKind, &'static str)>,
    failures: Vec<(MdmSourceKind, io::ErrorKind)>,
    calls: Mutex<Vec<MdmSourceKind>>,
}

impl MdmPolicyReader for FakeReader {
    fn primary_sources(&self) -> Vec<MdmSourceKind> {
        self.primary.clone()
    }

    fn fallback_source(&self) -> Option<MdmSourceKind> {
        self.fallback.clone()
    }

    fn probe(&self, source: &MdmSourceKind) -> io::Result<Option<MdmProbe>> {
        self.calls.lock().unwrap().push(source.clone());
        if let Some((_, error)) = self.failures.iter().find(|(kind, _)| kind == source) {
            return Err(io::Error::from(*error));
        }
        Ok(self.payloads.iter().find_map(|(kind, payload)| {
            (kind == source).then(|| MdmProbe::Json((*payload).to_owned()))
        }))
    }
}

#[test]
fn managed_dropins_merge_order_and_filters() {
    let fixture = Fixture::new();
    let base = fixture.write(
        "host/managed.json",
        r#"{"theme":"base","env":{"BASE":"1"},"extensions":["base"]}"#,
    );
    let later = fixture.write(
        "host/managed.d/20-z.json",
        r#"{"theme":"later","env":{"LATEST":"3"},"extensions":["base","z"]}"#,
    );
    let earlier = fixture.write(
        "host/managed.d/10-A.json",
        r#"{"theme":"earlier","env":{"EARLIER":"2"},"extensions":["a","base"]}"#,
    );
    fixture.write("host/managed.d/.hidden.json", "invalid");
    fixture.write("host/managed.d/ignored.txt", "invalid");
    fixture.write("host/managed.d/ignored.JSON", "invalid");

    let merged = fixture.load(&FakeReader::default());
    assert_eq!(
        kiana_json::js_object::stringify(merged.value()),
        include_str!("fixtures/managed_dropins_resolved.json").trim_end()
    );
    assert!(
        merged.diagnostics().is_empty(),
        "{:?}",
        merged.diagnostics()
    );
    let managed_paths: Vec<&Path> = merged
        .layer_fingerprints()
        .iter()
        .filter(|layer| layer.source == ConfigLayerSource::Managed)
        .map(|layer| layer.path.as_deref().unwrap())
        .collect();
    assert_eq!(managed_paths, [base, earlier, later]);

    fixture.write("host/enterprise.json", r#"{"theme":"enterprise"}"#);
    let enterprise = fixture.write(
        "host/enterprise-settings.d/05-legacy.json",
        r#"{"theme":"legacy","env":{"LEGACY":"yes"}}"#,
    );
    let dropin = fixture.write(
        "host/enterprise.d/10-a.json",
        r#"{"theme":"enterprise-drop"}"#,
    );
    let merged = fixture.load(&FakeReader::default());
    assert_eq!(merged.value()["theme"], "enterprise-drop");
    assert_eq!(merged.value()["env"]["LEGACY"], "yes");
    let paths: Vec<_> = merged
        .layer_fingerprints()
        .iter()
        .filter(|layer| layer.source == ConfigLayerSource::Enterprise)
        .filter_map(|layer| layer.path.as_ref())
        .collect();
    assert_eq!(paths[1..], [&enterprise, &dropin]);
}

#[test]
fn managed_dropins_invalid_json_is_diagnostic() {
    let fixture = Fixture::new();
    fixture.write(
        "host/managed.json",
        r#"{"theme":"base","allowedMcpServers":[{"serverName":"safe"}]}"#,
    );
    let syntax = fixture.write("host/managed.d/15-bad.json", "{");
    let schema = fixture.write(
        "host/managed.d/16-schema.json",
        r#"{"theme":7,"planning":{"unknownSetting":true},"deniedMcpServers":[{"serverName":"evil"}]}"#,
    );
    fixture.write("host/managed.d/20-good.json", r#"{"theme":"good"}"#);
    let merged = fixture.load(&FakeReader::default());
    assert_eq!(merged.value()["theme"], "good");
    assert!(
        merged
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.file == syntax && diagnostic.code == "parse-error")
    );
    assert!(
        merged
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.file == schema && diagnostic.key_path == "theme")
    );
    assert_eq!(
        merged.policy().mcp_server_decision("evil", None, None),
        McpServerDecision::Denied
    );
    assert!(
        merged
            .layer_fingerprints()
            .iter()
            .any(|layer| layer.path.as_ref() == Some(&schema) && !layer.applied)
    );

    let manager = fixture.manager(Arc::new(FakeReader::default()));
    assert_eq!(manager.resolved().value()["theme"], "good");
    let diagnostics = manager.policy_source_diagnostics();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == DiagnosticKind::Error
                && diagnostic.message.contains("16-schema.json"))
    );
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("15-bad.json"))
    );
    assert!(
        !manager
            .layer_load_diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.contains("15-bad.json"))
    );
}

#[test]
fn managed_settings_precedence_and_policy() {
    let fixture = Fixture::new();
    fixture.write("host/managed.json", r#"{"theme":"base","allowedMcpServers":[{"serverName":"base"}],"permissions":{"allow":["Bash"],"deny":["Edit"]}}"#);
    fixture.write("host/managed.d/10-rules.json", r#"{"theme":"managed","allowedMcpServers":[{"serverName":"next"}],"permissions":{"deny":["Bash"]}}"#);
    fixture.write(
        "host/enterprise.json",
        r#"{"theme":"enterprise","permissions":{"deny":["Write"]}}"#,
    );
    let merged = fixture.load(&FakeReader::default());
    assert_eq!(merged.value()["theme"], "enterprise");
    assert_eq!(
        merged.policy().mcp_server_decision("next", None, None),
        McpServerDecision::Allowed
    );
    assert_eq!(
        merged.policy().mcp_server_decision("base", None, None),
        McpServerDecision::Denied
    );
    assert_eq!(
        merged.value()["permissions"]["deny"],
        json!(["Edit", "Bash", "Write"])
    );

    fixture.write(
        "user/settings.json",
        r#"{"theme":"user","permissions":{"deny":[]}}"#,
    );
    fixture.write(
        ".kiana/settings.json",
        r#"{"theme":"project","permissions":{"deny":[]}}"#,
    );
    let reader = FakeReader {
        primary: vec![MdmSourceKind::WindowsHklm],
        payloads: vec![(
            MdmSourceKind::WindowsHklm,
            r#"{"theme":"mdm","permissions":{"deny":["Read"],"disableBypassPermissionsMode":true}}"#,
        )],
        ..FakeReader::default()
    };
    let merged = fixture.load(&reader);
    assert_eq!(merged.value()["theme"], "project");
    assert_eq!(
        merged.value()["permissions"]["deny"],
        json!(["Read", "Write"])
    );
    assert!(merged.policy().disable_bypass_permissions_mode);
    assert!(
        merged
            .layer_fingerprints()
            .iter()
            .any(|layer| layer.path.as_deref() == Some(Path::new(WINDOWS_MDM_REGISTRY_KEY)))
    );
    assert_eq!(
        fixture.manager(Arc::new(reader)).resolved().value()["permissions"]["deny"],
        json!(["Read", "Write"])
    );
}

#[test]
fn managed_security_settings_override_every_ordinary_layer_and_enterprise_wins() {
    use ConfigLayerSource::{CliFlag, Enterprise, Local, Managed, Profile, Project, Session, User};

    let fixture = Fixture::new();
    fixture.write("host/managed.json", r#"{
        "credentials":{"store":"keyring"},"defaultProjectTrust":"ask","hooksRequireApproval":true,
        "http":{"caFile":null},"telemetry":{"enabled":false},"planning":{"planMode":"advisory"},
        "defaultModel":"mandated","enabledModels":["mandated"],"shellPath":"managed-shell",
        "sandbox":{"mode":"read-only","network":{"enabled":false},"filesystem":{"writableRoots":[]}},
        "web":{"fetch":{"preapprovedHosts":[]}},"updates":{"allowSelfUpdate":false},
        "permissions":{"defaultMode":"read-only","allow":[]},"allowedMcpServers":[{"serverName":"managed"}]
    }"#);
    fixture.write("host/enterprise.json", r#"{
        "defaultProjectTrust":"never","planning":{"planMode":"strict"},"enabledModels":[],"allowedMcpServers":[]
    }"#);
    fixture.write("user/settings.json", r#"{"defaultProjectTrust":"always"}"#);
    let manager = fixture.manager(Arc::new(FakeReader::default()));
    assert_eq!(
        manager.get_default_project_trust(),
        DefaultProjectTrust::Never
    );
    assert!(manager.get_shell_path().unwrap().ends_with("managed-shell"));

    let (mut layers, errors) = ConfigLayers::with_paths_and_mdm(
        fixture.root.path(),
        &fixture.paths,
        &FakeReader::default(),
    );
    assert!(errors.is_empty(), "{errors:?}");
    for source in [User, Project, Local, Profile, CliFlag, Session] {
        layers.push(ConfigLayer::new(source, json!({
            "theme": "ordinary", "credentials":{"store":"file"}, "defaultProjectTrust":"always",
            "hooksRequireApproval":false, "http":{"caFile":"ordinary-ca"}, "telemetry":{"enabled":true},
            "planning":{"planMode":"off"}, "defaultModel":"ordinary", "enabledModels":["ordinary"],
            "sandbox":{"mode":"danger-full-access","network":{"enabled":true},"filesystem":{"writableRoots":["ordinary"]}},
            "shell":{"path":"ordinary-shell"}, "web":{"fetch":{"preapprovedHosts":["example.com"]}},
            "updates":{"allowSelfUpdate":true}, "permissions":{"mode":"bypassPermissions","defaultMode":"bypassPermissions","allow":["Edit"],"allowedMcpServers":[{"serverName":"nested"}]},
            "allowedMcpServers":[{"serverName":"ordinary"}]
        })));
    }
    let merged = layers.resolve().unwrap();
    let value = merged.value();
    assert_eq!(value["theme"], "ordinary");
    assert_eq!(value["credentials"]["store"], "keyring");
    assert_eq!(value["defaultProjectTrust"], "never");
    assert_eq!(value["hooksRequireApproval"], true);
    assert_eq!(value["http"]["caFile"], serde_json::Value::Null);
    assert_eq!(value["telemetry"]["enabled"], false);
    assert_eq!(value["planning"]["planMode"], "strict");
    assert_eq!(value["defaultModel"], "mandated");
    assert_eq!(value["enabledModels"], json!([]));
    assert_eq!(value["sandbox"]["mode"], "read-only");
    assert_eq!(value["sandbox"]["network"]["enabled"], false);
    assert_eq!(value["sandbox"]["filesystem"]["writableRoots"], json!([]));
    assert_eq!(value["shell"]["path"], "managed-shell");
    assert_eq!(value["web"]["fetch"]["preapprovedHosts"], json!([]));
    assert_eq!(value["updates"]["allowSelfUpdate"], false);
    assert_eq!(value["permissions"]["mode"], "read-only");
    assert_eq!(value["permissions"]["defaultMode"], "read-only");
    assert_eq!(value["permissions"]["allow"], json!([]));
    assert!(value["permissions"].get("allowedMcpServers").is_none());
    assert_eq!(value["allowed_mcp_servers"], json!([]));
    assert_eq!(merged.origin("credentials.store"), Some(Managed));
    assert_eq!(merged.origin("planning.planMode"), Some(Enterprise));
}

#[cfg(unix)]
#[test]
fn managed_dropins_refuse_unsafe_paths_without_losing_siblings() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let fixture = Fixture::new();
    let safe = fixture.write("host/managed.d/10-good.json", r#"{"theme":"safe"}"#);
    let unsafe_file = fixture.write("host/managed.d/20-writable.json", r#"{"theme":"unsafe"}"#);
    fs::set_permissions(&unsafe_file, fs::Permissions::from_mode(0o666)).unwrap();
    let link = safe.with_file_name("30-link.json");
    symlink(&safe, &link).unwrap();
    let sub = safe.with_file_name("40-directory.json");
    fs::create_dir(&sub).unwrap();
    let fifo = safe.with_file_name("50-fifo.json");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let directory = fixture.root.path().join("host/enterprise.d");
    symlink(safe.parent().unwrap(), &directory).unwrap();
    let writable_dir = fixture.write(
        "host/enterprise-settings.d/10-a.json",
        r#"{"theme":"unsafe"}"#,
    );
    fs::set_permissions(
        writable_dir.parent().unwrap(),
        fs::Permissions::from_mode(0o777),
    )
    .unwrap();

    let merged = fixture.load(&FakeReader::default());
    assert_eq!(merged.value()["theme"], "safe");
    for path in [
        &unsafe_file,
        &link,
        &sub,
        &fifo,
        &directory,
        &writable_dir.parent().unwrap().to_path_buf(),
    ] {
        assert!(
            merged
                .diagnostics()
                .iter()
                .any(|diagnostic| &diagnostic.file == path),
            "{path:?}"
        );
    }
    assert_eq!(merged.diagnostics().len(), 6);
}

#[cfg(unix)]
#[test]
fn managed_dropins_unreadable_is_diagnostic() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    fixture.write("host/managed.d/10-good.json", r#"{"theme":"good"}"#);
    let expected = fixture.load(&FakeReader::default());
    let unreadable = fixture.write("host/managed.d/20-unreadable.json", r#"{"theme":"bad"}"#);
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    let merged = fixture.load(&FakeReader::default());
    assert_eq!(merged.value(), expected.value());
    assert_eq!(merged.fingerprint(), expected.fingerprint());
    assert_eq!(merged.diagnostics().len(), 1);
    assert_eq!(merged.diagnostics()[0].file, unreadable);
    assert_eq!(merged.diagnostics()[0].code, "permission_denied");
}

#[test]
fn managed_mdm_macos_first_source_wins() {
    assert_eq!(MACOS_MDM_DOMAIN, "com.kiana.agent");
    let fixture = Fixture::new();
    fixture.write("host/managed.json", r#"{"theme":"file"}"#);
    let user = MdmSourceKind::MacPlist(PathBuf::from("/managed/user/com.kiana.agent.plist"));
    let device = MdmSourceKind::MacPlist(PathBuf::from("/managed/com.kiana.agent.plist"));
    for (payloads, theme, calls) in [
        (
            vec![
                (user.clone(), r#"{"theme":"user-mdm"}"#),
                (device.clone(), r#"{"theme":"device-mdm"}"#),
            ],
            "user-mdm",
            vec![user.clone()],
        ),
        (
            vec![(device.clone(), r#"{"theme":"device-mdm"}"#)],
            "device-mdm",
            vec![user.clone(), device.clone()],
        ),
        (vec![], "file", vec![user.clone(), device.clone()]),
    ] {
        let reader = FakeReader {
            primary: vec![user.clone(), device.clone()],
            payloads,
            ..FakeReader::default()
        };
        let merged = fixture.load(&reader);
        assert_eq!(merged.value()["theme"], theme);
        assert_eq!(*reader.calls.lock().unwrap(), calls);
    }
}

#[test]
fn managed_mdm_windows_first_source_wins() {
    assert_eq!(WINDOWS_MDM_REGISTRY_KEY, r"HKLM\SOFTWARE\Policies\Kiana");
    use MdmSourceKind::{WindowsHkcu, WindowsHklm};

    for (machine, file, expected, calls) in [
        (true, true, "machine", vec![WindowsHklm]),
        (false, true, "file", vec![WindowsHklm]),
        (false, false, "user-mdm", vec![WindowsHklm, WindowsHkcu]),
    ] {
        let fixture = Fixture::new();
        if file {
            fixture.write("host/managed.d/10-policy.json", r#"{"theme":"file"}"#);
        }
        let mut reader = FakeReader {
            primary: vec![WindowsHklm],
            fallback: Some(WindowsHkcu),
            payloads: vec![(WindowsHkcu, r#"{"theme":"user-mdm"}"#)],
            ..FakeReader::default()
        };
        if machine {
            reader
                .payloads
                .push((WindowsHklm, r#"{"theme":"machine"}"#));
        }
        assert_eq!(fixture.load(&reader).value()["theme"], expected);
        assert_eq!(*reader.calls.lock().unwrap(), calls);
    }
}

#[test]
fn managed_mdm_malformed_payload_applies_the_failure_policy() {
    let fixture = Fixture::new();
    fixture.write("host/managed.json", r#"{"theme":"file"}"#);
    let expected = fixture.load(&FakeReader::default());
    let source = MdmSourceKind::MacPlist(PathBuf::from("/managed/com.kiana.agent.plist"));
    for text in ["{", "[]", " ", "\u{feff}", r#"{"theme":false}"#] {
        let reader = FakeReader {
            primary: vec![source.clone()],
            payloads: vec![(source.clone(), text)],
            ..FakeReader::default()
        };
        let merged = fixture.load(&reader);
        assert_eq!(merged.value()["theme"], "file", "{text}");
        assert_ne!(merged.fingerprint(), expected.fingerprint());
        assert_mdm_failure_policy(&merged);
        assert_eq!(merged.diagnostics()[0].severity.as_str(), "error");
        assert_eq!(
            merged.diagnostics()[0].file,
            Path::new("/managed/com.kiana.agent.plist")
        );
    }
    for text in ["{}", r#"{"settingsVersion":1}"#] {
        let reader = FakeReader {
            primary: vec![source.clone()],
            payloads: vec![(source.clone(), text)],
            ..FakeReader::default()
        };
        assert_eq!(fixture.load(&reader), expected, "{text}");
    }
}

fn assert_mdm_failure_policy(config: &MergedConfig) {
    assert_eq!(config.value()["permissions"]["mode"], "read-only");
    assert_eq!(config.value()["disableAllHooks"], true);
    assert_eq!(config.value()["allowed_mcp_servers"], json!([]));
    for key in ["allowedHttpHookUrls", "httpHookAllowedEnvVars"] {
        assert_eq!(config.value()[key], json!([]));
        assert_eq!(config.origin(key), Some(ConfigLayerSource::Managed));
        assert!(config.value()["security"].get(key).is_none());
    }
    assert_eq!(config.value()["sandbox"]["network"]["enabled"], false);
    assert!(config.policy().disable_bypass_permissions_mode);
    assert_eq!(
        config.policy().mcp_server_decision("example", None, None),
        McpServerDecision::Denied
    );
    assert!(
        config.value()["permissions"]["deny"]
            .as_array()
            .unwrap()
            .contains(&json!("*"))
    );
}

#[test]
fn managed_mdm_http_hook_allowlists_are_validated_and_fail_closed() {
    let fixture = Fixture::new();
    fixture.write(
        "user/settings.json",
        r#"{"allowedHttpHookUrls":["*"],"security":{"httpHookAllowedEnvVars":["SECRET"]}}"#,
    );
    let source = MdmSourceKind::WindowsHklm;
    let load = |payload| {
        fixture.load(&FakeReader {
            primary: vec![source.clone()],
            payloads: vec![(source.clone(), payload)],
            ..FakeReader::default()
        })
    };
    let valid = load(
        r#"{"allowedHttpHookUrls":["https://safe.example/*"],"security":{"httpHookAllowedEnvVars":["SAFE"]}}"#,
    );
    assert!(valid.diagnostics().is_empty(), "{:?}", valid.diagnostics());
    assert_eq!(
        valid.value()["allowedHttpHookUrls"],
        json!(["https://safe.example/*"])
    );
    assert_eq!(valid.value()["httpHookAllowedEnvVars"], json!(["SAFE"]));
    for payload in [
        r#"{"allowedHttpHookUrls":["*",false]}"#,
        r#"{"security":{"httpHookAllowedEnvVars":"SECRET"}}"#,
        r#"{"security":{"unknown":true}}"#,
    ] {
        let invalid = load(payload);
        assert_mdm_failure_policy(&invalid);
        assert!(
            invalid
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.code == "invalid_mdm_payload")
        );
    }
}

#[test]
fn managed_mdm_schema_failure_keeps_restrictions_and_blocks_fallback() {
    use MdmSourceKind::{WindowsHkcu, WindowsHklm};

    let fixture = Fixture::new();
    fixture.write(
        "host/enterprise.json",
        r#"{"permissions":{"mode":"workspace"},"sandbox":{"network":{"enabled":true}}}"#,
    );
    fixture.write(
        "user/settings.json",
        r#"{"permissions":{"mode":"bypassPermissions"},"defaultProjectTrust":"always"}"#,
    );
    let reader = Arc::new(FakeReader {
        primary: vec![WindowsHklm],
        fallback: Some(WindowsHkcu),
        payloads: vec![
            (
                WindowsHklm,
                r#"{"futurePolicy":true,"permissions":{"deny":["Read"],"ask":["Edit"],"rules":[{"tool":"write","decision":"deny"},{"tool":"edit","decision":"allow"}]},"deniedMcpServers":[{"serverName":"blocked"}]}"#,
            ),
            (WindowsHkcu, r#"{"theme":"personal"}"#),
        ],
        ..FakeReader::default()
    });
    let manager = fixture.manager(reader.clone());
    let merged = manager.resolved();
    assert_mdm_failure_policy(&merged);
    assert_eq!(merged.value()["defaultProjectTrust"], "never");
    assert_eq!(
        manager.get_default_project_trust(),
        DefaultProjectTrust::Never
    );
    assert_eq!(merged.value()["permissions"]["deny"], json!(["Read", "*"]));
    assert_eq!(merged.value()["permissions"]["ask"], json!(["Edit"]));
    assert_eq!(
        merged.value()["permissions"]["rules"],
        json!([{"tool":"write","decision":"deny"}])
    );
    assert!(
        merged
            .policy()
            .denied_mcp_servers
            .iter()
            .any(|rule| rule.server_name.as_deref() == Some("blocked"))
    );
    assert!(
        manager
            .policy_source_diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.kind == DiagnosticKind::Error
                && diagnostic.message.contains("futurePolicy"))
    );
    assert_eq!(*reader.calls.lock().unwrap(), [WindowsHklm]);
}

#[test]
fn managed_mdm_probe_error_without_disk_policy_keeps_restrictions() {
    use MdmSourceKind::{WindowsHkcu, WindowsHklm};

    let fixture = Fixture::new();
    let reader = FakeReader {
        primary: vec![WindowsHklm],
        fallback: Some(WindowsHkcu),
        failures: vec![(WindowsHklm, io::ErrorKind::PermissionDenied)],
        ..FakeReader::default()
    };
    let merged = fixture.load(&reader);
    assert_mdm_failure_policy(&merged);
    assert_eq!(merged.diagnostics()[0].code, "probe_failed");
    assert_eq!(merged.diagnostics()[0].severity.as_str(), "error");
    assert_eq!(*reader.calls.lock().unwrap(), [WindowsHklm]);
}

#[test]
fn managed_mdm_probe_error_publishes_denials_even_when_disk_policy_is_invalid() {
    let fixture = Fixture::new();
    fixture.write(
        "host/enterprise.json",
        r#"{"planning":{"futurePlanningSetting":true}}"#,
    );
    let reader = FakeReader {
        primary: vec![MdmSourceKind::WindowsHklm],
        failures: vec![(MdmSourceKind::WindowsHklm, io::ErrorKind::PermissionDenied)],
        ..FakeReader::default()
    };
    let manager = fixture.manager(Arc::new(reader));
    let merged = manager.resolved();
    assert_mdm_failure_policy(&merged);
    assert!(
        merged
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code == "probe_failed")
    );
    assert!(
        merged
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.key_path == "planning.futurePlanningSetting")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn managed_mdm_linux_is_noop() {
    let reader = PlatformMdmPolicyReader;
    assert!(reader.primary_sources().is_empty());
    assert!(reader.fallback_source().is_none());
    assert!(reader.probe(&MdmSourceKind::WindowsHklm).unwrap().is_none());
    let fixture = Fixture::new();
    fixture.write("host/managed.d/10-good.json", r#"{"theme":"good"}"#);
    assert_eq!(fixture.load(&reader), fixture.load(&FakeReader::default()));
}

#[cfg(unix)]
#[test]
fn managed_mdm_probe_timeout_reaps_child_and_applies_the_failure_policy() {
    use std::process::Command;
    use std::time::Instant;

    struct SlowReader<'a>(&'a Path);

    impl MdmPolicyReader for SlowReader<'_> {
        fn primary_sources(&self) -> Vec<MdmSourceKind> {
            vec![MdmSourceKind::MacPlist(PathBuf::from(
                "/managed/slow.plist",
            ))]
        }

        fn probe(&self, _: &MdmSourceKind) -> io::Result<Option<MdmProbe>> {
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", r#"echo "$$" > "$1"; exec sleep 30"#, "probe"])
                .arg(self.0);
            Ok(Some(MdmProbe::Command(command)))
        }

        fn timeout(&self) -> Duration {
            Duration::from_millis(200)
        }
    }

    assert_eq!(MDM_PROBE_TIMEOUT_MS, 5000);
    assert_eq!(FakeReader::default().timeout(), Duration::from_millis(5000));
    let fixture = Fixture::new();
    fixture.write("host/managed.d/10-a.json", r#"{"theme":"file"}"#);
    let baseline = fixture.load(&FakeReader::default());
    let pid_file = fixture.root.path().join("probe.pid");
    let start = Instant::now();
    let merged = fixture.load(&SlowReader(&pid_file));
    assert!(start.elapsed() < Duration::from_millis(1050));
    assert_eq!(merged.value()["theme"], baseline.value()["theme"]);
    assert_ne!(merged.fingerprint(), baseline.fingerprint());
    assert_mdm_failure_policy(&merged);
    assert_eq!(merged.diagnostics()[0].code, "probe_timeout");
    assert_eq!(
        merged.diagnostics()[0].file,
        Path::new("/managed/slow.plist")
    );
    let pid: libc::pid_t = fs::read_to_string(pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // MDM 子进程必须在回退前退出并被回收。
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
}

#[tokio::test]
async fn manager_reload_removes_deleted_dropins_and_stale_diagnostics() {
    let fixture = Fixture::new();
    fixture.write("host/managed.json", r#"{"theme":"base"}"#);
    let dropin = fixture.write("host/managed.d/10-good.json", r#"{"theme":"drop"}"#);
    let bad = fixture.write("host/managed.d/20-bad.json", "{");
    let manager = fixture.manager(Arc::new(FakeReader::default()));
    assert_eq!(manager.resolved().value()["theme"], "drop");
    assert_eq!(manager.policy_source_diagnostics().len(), 1);
    fs::remove_file(dropin).unwrap();
    fs::remove_file(bad).unwrap();
    manager.reload().await;
    assert_eq!(manager.resolved().value()["theme"], "base");
    assert!(manager.policy_source_diagnostics().is_empty());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn watcher_reports_dropin_file_changes_and_doctor_attributes_layers() {
    use kiana_config::settings::ConfigLayerView;
    use kiana_config::settings::watch::SettingsWatcher;
    use tokio_util::sync::CancellationToken;

    let fixture = Fixture::new();
    fixture.write("host/managed.json", r#"{"theme":"base"}"#);
    let dropin = fixture.write("host/managed.d/10-good.json", r#"{"theme":"drop"}"#);
    let bad = fixture.write("host/enterprise.d/05-bad.json", "{");
    let view = ConfigLayerView::collect_with_paths(fixture.root.path(), &fixture.paths);
    assert!(view.layers().iter().any(|entry| {
        entry.path.as_ref() == Some(&dropin)
            && entry.source == ConfigLayerSource::Managed
            && entry.applied
    }));
    assert!(view.layers().iter().any(|entry| {
        entry.path.as_ref() == Some(&bad)
            && entry.source == ConfigLayerSource::Enterprise
            && !entry.applied
            && entry.diagnostics[0].code == "parse-error"
    }));

    let watcher = SettingsWatcher::start(
        fixture.root.path(),
        &fixture.root.path().join("agent"),
        &fixture.paths,
    );
    let manager = fixture.manager(Arc::new(FakeReader::default()));
    let cancel = CancellationToken::new();
    let (sink, mut changes) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(watcher.run(sink, cancel.clone()));
    fs::write(&dropin, r#"{"theme":"updated"}"#).unwrap();
    let change = tokio::time::timeout(Duration::from_secs(3), changes.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change.file, dropin);
    assert_eq!(change.scope, ConfigLayerSource::Managed);
    assert_eq!(change.keys, ["theme"]);
    assert!(manager.apply_external_change(&change).await.applied);
    assert_eq!(manager.resolved().value()["theme"], "updated");
    cancel.cancel();
    task.await.unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn managed_mdm_native_plutil_decodes_a_managed_plist() {
    let fixture = Fixture::new();
    let plist = fixture.write(
        "managed/com.kiana.agent.plist",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>theme</key><string>dark</string></dict></plist>"#,
    );
    struct PlistReader(PathBuf);
    impl MdmPolicyReader for PlistReader {
        fn primary_sources(&self) -> Vec<MdmSourceKind> {
            vec![MdmSourceKind::MacPlist(self.0.clone())]
        }
        fn probe(&self, source: &MdmSourceKind) -> io::Result<Option<MdmProbe>> {
            PlatformMdmPolicyReader.probe(source)
        }
    }
    assert_eq!(fixture.load(&PlistReader(plist)).value()["theme"], "dark");
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "requires an administrator-provisioned HKLM Kiana Settings value"]
fn managed_mdm_native_registry_reads_machine_policy() {
    let fixture = Fixture::new();
    let merged = fixture.load(&PlatformMdmPolicyReader);
    assert!(merged.layer_fingerprints().iter().any(|layer| {
        layer.applied && layer.path.as_deref() == Some(Path::new(WINDOWS_MDM_REGISTRY_KEY))
    }));
}
