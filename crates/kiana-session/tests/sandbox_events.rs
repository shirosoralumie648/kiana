#[cfg(target_os = "linux")]
use crate::session_support;

use std::path::Path;

use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
use kiana_policy::PermissionMode;
use kiana_sandbox::{SandboxDegradation, SandboxType};
use kiana_session::agent_session::AgentSessionEvent;
use kiana_session::agent_session::sandbox_config::{
    SandboxDegradationEvents, SandboxEnvSnapshot, SandboxPlatform, SandboxProbe, SandboxResolution,
    SandboxResolveInputs, SandboxSessionOverride, resolve_sandbox,
    sandbox_degradation_event_payload,
};
use serde_json::json;

fn degradation() -> SandboxDegradation {
    SandboxDegradation {
        policy: "workspace-write",
        expected: SandboxType::LinuxBubblewrap,
        actual: SandboxType::LinuxLandlock,
        unprotected_subpaths: vec!["/ws/.git".into(), "/ws/.kiana".into()],
    }
}

fn resolve(cwd: &Path, config: Option<(ConfigLayerSource, &str)>) -> SandboxResolution {
    let mut layers = ConfigLayers::new();
    if let Some((source, mode)) = config {
        layers = layers.with_layer(ConfigLayer::new(source, json!({"sandbox":{"mode":mode}})));
    }
    resolve_sandbox(
        &layers,
        PermissionMode::Workspace,
        &SandboxResolveInputs {
            cwd: cwd.to_path_buf(),
            workspace_roots: vec![cwd.to_path_buf()],
            additional_roots: Vec::new(),
            session_override: SandboxSessionOverride::default(),
            env: SandboxEnvSnapshot::default(),
            platform: SandboxPlatform::Linux,
            probe: SandboxProbe {
                landlock_supported: true,
                ..SandboxProbe::default()
            },
        },
    )
}

#[test]
fn sandbox_degraded_json_golden() {
    let event =
        AgentSessionEvent::SandboxDegraded(sandbox_degradation_event_payload(&degradation()));
    let value = serde_json::to_value(&event).unwrap();
    let encoded = kiana_json::stringify(&value);
    assert_eq!(
        encoded.as_bytes(),
        include_bytes!("fixtures/events/sandbox_degraded.json"),
    );
    assert_eq!(
        serde_json::from_value::<AgentSessionEvent>(kiana_json::parse(&encoded).unwrap()).unwrap(),
        event,
    );
}

#[test]
fn event_only_for_explicit_config() {
    let cwd = tempfile::tempdir().unwrap();
    let default = resolve(cwd.path(), None);
    assert!(default.manager.degradation().is_some());
    let mut events = SandboxDegradationEvents::default();
    assert_eq!(events.next_event(&default), None);

    for source in [ConfigLayerSource::User, ConfigLayerSource::CliFlag] {
        let explicit = resolve(cwd.path(), Some((source, "auto")));
        assert!(explicit.manager.degradation().is_some());
        let mut events = SandboxDegradationEvents::default();
        assert!(matches!(
            events.next_event(&explicit),
            Some(AgentSessionEvent::SandboxDegraded(_))
        ));
        assert_eq!(events.next_event(&explicit), None);
    }
}

#[test]
fn event_deduped_per_resolution() {
    let cwd = tempfile::tempdir().unwrap();
    let resolution = |mode| resolve(cwd.path(), Some((ConfigLayerSource::User, mode)));
    let mut events = SandboxDegradationEvents::default();
    let workspace = events.next_event(&resolution("workspace-write")).unwrap();
    assert_eq!(events.next_event(&resolution("workspace-write")), None);
    assert_eq!(events.next_event(&resolution("danger-full-access")), None);
    assert_eq!(events.next_event(&resolution("workspace-write")), None);
    let changed = events.next_event(&resolution("read-only")).unwrap();
    let AgentSessionEvent::SandboxDegraded(payload) = &changed else {
        panic!("unexpected event {changed:?}");
    };
    assert_ne!(changed, workspace);
    assert_eq!(payload.policy, "read-only");
    assert!(payload.unprotected_subpaths.is_empty());
    assert_eq!(events.next_event(&resolution("read-only")), None);
    assert_eq!(
        events.next_event(&resolution("workspace-write")),
        Some(workspace.clone())
    );

    let mut second_session = SandboxDegradationEvents::default();
    assert_eq!(
        second_session.next_event(&resolution("workspace-write")),
        Some(workspace)
    );
}

#[test]
fn event_payload_projection_is_lossless() {
    let source = degradation();
    let payload = sandbox_degradation_event_payload(&source);
    assert_eq!(payload.policy, source.policy);
    assert_eq!(payload.expected, source.expected.as_str());
    assert_eq!(payload.actual, source.actual.as_str());
    assert_eq!(
        payload
            .unprotected_subpaths
            .iter()
            .map(Path::new)
            .collect::<Vec<_>>(),
        source
            .unprotected_subpaths
            .iter()
            .map(|path| path.as_path())
            .collect::<Vec<_>>(),
    );

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        let mut source = source;
        source.unprotected_subpaths = [b"/ws/\xff".as_slice(), b"/ws/\xfe"]
            .into_iter()
            .map(|path| Path::new(std::ffi::OsStr::from_bytes(path)).to_path_buf())
            .collect();
        let paths = sandbox_degradation_event_payload(&source).unprotected_subpaths;
        assert_ne!(paths[0], paths[1]);
        for (encoded, path) in paths.iter().zip(source.unprotected_subpaths) {
            let bytes = encoded
                .strip_prefix("\0[")
                .unwrap()
                .strip_suffix(']')
                .unwrap();
            let decoded = bytes
                .split(", ")
                .map(|byte| u8::from_str_radix(byte, 16).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(decoded, path.as_os_str().as_bytes());
        }
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn event_is_not_persisted() {
    use std::fs;
    use std::process::Command;
    use std::sync::{Arc, Mutex};

    use kiana_config::settings::{SettingsManager, schema::Settings};
    use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
    use kiana_session_core::session_manager::SessionManager;

    const WORKER: &str = "KIANA_TEST_SANDBOX_EVENT_PERSISTENCE";
    if std::env::var_os(WORKER).is_none() {
        let empty_path = tempfile::tempdir().unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name!("event_is_not_persisted")])
            .env(WORKER, "1")
            .env("PATH", empty_path.path())
            .env_remove("KIANA_SANDBOX")
            .env_remove("KIANA_SANDBOX_POLICY")
            .env_remove("KIANA_BWRAP")
            .output()
            .unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr),
        );
        return;
    }

    session_support::run(async {
        let _engine = session_support::install_engine();
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_str().unwrap();
        let session_file = temp.path().join("old-session.jsonl");
        let manager = SessionManager::in_memory(cwd, None, None).unwrap();
        fs::write(
            &session_file,
            format!("{}\n", kiana_json::stringify(&manager.get_header_json())),
        )
        .unwrap();
        let manager =
            SessionManager::open(session_file.to_str().unwrap(), None, Some(cwd)).unwrap();
        assert!(manager.get_entries().is_empty());

        let settings = SettingsManager::in_memory(Settings::default());
        settings.set_cli_overrides(
            json!({"sandbox":{"mode":"workspace-write","network":{"enabled":true}}}),
        );
        let resources = session_support::empty_loader(cwd, cwd, &settings).await;
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.to_owned()),
            agent_dir: Some(cwd.to_owned()),
            model: Some(kiana_ai::compat::get_model("anthropic", "claude-sonnet-4-5").unwrap()),
            settings_manager: Some(settings),
            session_manager: Some(manager),
            resource_loader: Some(resources),
            ..CreateAgentSessionOptions::default()
        })
        .await
        .unwrap()
        .session;
        if !session.sandbox_status().available {
            eprintln!("skipping live broadcast on a host without Landlock");
            return;
        }
        assert!(session.sandbox_status().degradation.is_some());
        let before = fs::read(&session_file).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&events);
        let _subscription = session.subscribe(Arc::new(move |event| {
            if let AgentSessionEvent::SandboxDegraded(payload) = event {
                observed.lock().unwrap().push(payload.clone());
            }
        }));

        session.emit_sandbox_degradation();
        session.emit_sandbox_degradation();
        assert_eq!(events.lock().unwrap().len(), 1);
        assert_eq!(fs::read(&session_file).unwrap(), before);
        drop(session);
        let replay = SessionManager::open(session_file.to_str().unwrap(), None, Some(cwd)).unwrap();
        assert!(replay.get_entries_json().iter().all(|entry| {
            entry.get("type").and_then(serde_json::Value::as_str)
                != Some(SandboxDegradation::EVENT_NAME)
        }));
    })
    .await;
}
