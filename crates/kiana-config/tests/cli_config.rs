use std::fmt::Write;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

use kiana_config::settings::cli_overrides::{
    CliConfigInput, CliConfigSource, apply_assignment, build_cli_layer, parse_config_assignment,
};
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::permissions::{append_rule_to_permissions, local_settings_path};
use kiana_config::settings::{
    ConfigPaths, PROJECT_NOT_TRUSTED_WRITE_MESSAGE, SettingsManager, SettingsManagerCreateOptions,
    SettingsScope,
};
use kiana_json::{parse, stringify};
use sha2::{Digest, Sha256};

const TRUSTED_PROJECT: SettingsManagerCreateOptions = SettingsManagerCreateOptions {
    project_trusted: Some(true),
};

fn config(raw: &str) -> CliConfigInput {
    CliConfigSource::Config { raw: raw.into() }.into()
}

fn config_json(raw: &str) -> CliConfigInput {
    CliConfigSource::ConfigJson { raw: raw.into() }.into()
}

fn settings(raw: &str) -> CliConfigInput {
    CliConfigSource::Settings { raw: raw.into() }.into()
}

#[test]
fn parse_table_matches_design() {
    let cases: &[(&[&str], &str)] = &[
        (&["theme=dark"], r#"{"theme":"dark"}"#),
        (&[r#"theme:="123""#], r#"{"theme":"123"}"#),
        (&["theme=123"], r#"{"theme":123}"#),
        (&["quietStartup=true"], r#"{"quietStartup":true}"#),
        (
            &["modelThinkingLevels.x=null"],
            r#"{"modelThinkingLevels":{"x":null}}"#,
        ),
        (
            &[r#"defaultTools=["read"]"#],
            r#"{"defaultTools":["read"]}"#,
        ),
        (
            &[r#"permissions.rules[0]={"command":["git","status"],"decision":"allow"}"#],
            r#"{"permissions":{"rules":[{"command":["git","status"],"decision":"allow"}]}}"#,
        ),
        (&["a.b.c=1"], r#"{"a":{"b":{"c":1}}}"#),
        (&["a[0]=x", "a[1]=y"], r#"{"a":["x","y"]}"#),
        (&["theme=dark", "theme=light"], r#"{"theme":"light"}"#),
        (&["x=1e21"], r#"{"x":1e+21}"#),
        (&["x=-0"], r#"{"x":-0}"#),
    ];
    let mut snapshot = String::from(
        "---\nsource: crates/kiana-config/tests/cli_config.rs\nexpression: parse_table\n---\n",
    );
    for &(assignments, expected) in cases {
        let inputs: Vec<_> = assignments.iter().map(|raw| config(raw)).collect();
        let layer = build_cli_layer(&inputs, Path::new("."), io::empty()).unwrap();
        assert_eq!(layer.source, ConfigLayerSource::CliFlag);
        let expected = parse(expected).unwrap();
        assert_eq!(layer.value, expected, "{assignments:?}");
        writeln!(
            snapshot,
            "{} => {}",
            assignments.join(" ; "),
            stringify(&layer.value)
        )
        .unwrap();

        let mut layers = ConfigLayers::new();
        layers.push(ConfigLayer::from_value(layer.source, layer.value));
        let resolved = layers.resolve().unwrap();
        // Resolution elides null object members. The CLI layer retains the parsed null.
        let expected = if assignments == ["modelThinkingLevels.x=null"] {
            parse(r#"{"modelThinkingLevels":{}}"#).unwrap()
        } else {
            expected
        };
        assert_eq!(resolved.value(), &expected, "{assignments:?}");
    }

    // Use cargo insta review for updates and compare the bytes without a new dev-dependency.
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/cli_config__parse_table.snap");
    let expected = match fs::read_to_string(&path) {
        Ok(expected) => expected,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => panic!("read {}: {error}", path.display()),
    };
    if snapshot != expected {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path.with_extension("snap.new"), &snapshot).unwrap();
    }
    assert_eq!(snapshot, expected, "review with cargo insta review");
}

#[test]
fn assignments_merge_in_argv_order() {
    let cwd = tempfile::tempdir().unwrap();
    let settings_file = parse(
        r#"{"theme":"file","permissions":{"allow":["read"],"mode":"default"},"nested":{"x":1}}"#,
    )
    .unwrap();
    fs::write(cwd.path().join("settings.json"), stringify(&settings_file)).unwrap();
    let inputs = [
        config("theme=first"),
        settings("settings.json"),
        settings(r#"  {"theme":"inline","permissions":{"allow":["read","edit"]}}  "#),
        config_json(
            r#"{"theme":"json","nested":{"y":2},"permissions":{"allow":["edit","write"]}}"#,
        ),
        config("nested.x=3"),
        settings("-"),
        config("nested.z=6"),
        settings("-"),
        config("theme=last"),
    ];
    let stdin = br#"{"theme":"stdin","nested":{"y":4,"z":5}}"#;
    let layer = build_cli_layer(&inputs, cwd.path(), stdin.as_slice()).unwrap();
    assert_eq!(
        layer.value,
        parse(
            r#"{"theme":"last","permissions":{"allow":["read","edit","write"],"mode":"default"},"nested":{"x":3,"y":4,"z":5}}"#,
        )
        .unwrap()
    );
}

#[test]
fn array_index_creates_and_replaces() {
    let inputs = [
        config("a[0]=x"),
        config("a[1].name=y"),
        config("a[2][0]=z"),
        config("a[0]=replacement"),
        config("a[1].name=new"),
    ];
    let layer = build_cli_layer(&inputs, Path::new("."), io::empty()).unwrap();
    assert_eq!(
        layer.value,
        parse(r#"{"a":["replacement",{"name":"new"},["z"]]}"#).unwrap()
    );
}

#[test]
fn array_index_is_layer_local() {
    let user = ConfigLayer::from_value(
        ConfigLayerSource::User,
        parse(r#"{"permissions":{"allow":["read","edit"]}}"#).unwrap(),
    );
    let cli = build_cli_layer(
        &[config("permissions.allow[0]=write")],
        Path::new("."),
        io::empty(),
    )
    .unwrap();
    assert_eq!(
        cli.value,
        parse(r#"{"permissions":{"allow":["write"]}}"#).unwrap()
    );
    let mut layers = ConfigLayers::new();
    layers.push(user).push(cli);
    assert_eq!(
        layers.resolve().unwrap().value(),
        &parse(r#"{"permissions":{"allow":["read","edit","write"]}}"#).unwrap()
    );
    let error = build_cli_layer(
        &[config("permissions.allow[2]=write")],
        Path::new("."),
        io::empty(),
    )
    .unwrap_err();
    assert!(error.to_string().starts_with("invalid --config"));
}

#[test]
fn raw_string_escape_hatch() {
    for (raw, expected) in [
        (r#"a:="123""#, "123"),
        ("a:=true", "true"),
        ("a:=null", "null"),
        (r#"a:={"b":1}"#, r#"{"b":1}"#),
        (r#"a:=["x"]"#, r#"["x"]"#),
        (r#"a:="a\nb""#, r"a\nb"),
        (r#"a="a\nb""#, "a\nb"),
        ("a='a=b'", "a=b"),
        ("a=", ""),
    ] {
        let assignment = parse_config_assignment(raw).unwrap();
        assert_eq!(assignment.value.as_str(), Some(expected), "{raw}");
    }
}

#[test]
fn numbers_are_formatted_by_js_rules() {
    for (raw, expected) in [("x=1e21", "1e+21"), ("x=-0", "0")] {
        let assignment = parse_config_assignment(raw).unwrap();
        assert!(assignment.value.is_number(), "{raw}");
        assert_eq!(stringify(&assignment.value).as_bytes(), expected.as_bytes());
    }
}

#[test]
fn invalid_assignments_are_errors() {
    let cwd = Path::new(".");
    for raw in [
        "=x",
        "theme",
        "a[]=1",
        "a[x]=1",
        "a[-1]=1",
        "a[2]=1",
        "a[999999999999999999999999999999]=1",
        "a..b=1",
        "a[0]b=1",
        "a[0=1",
        "a.[0]=1",
    ] {
        let error = build_cli_layer(&[config(raw)], cwd, io::empty()).unwrap_err();
        assert!(
            error.to_string().starts_with("invalid --config:"),
            "{raw}: {error}"
        );
    }
    let error = build_cli_layer(&[config("a=0"), config("a.b=1")], cwd, io::empty()).unwrap_err();
    assert!(
        error.to_string().starts_with("invalid --config:"),
        "{error}"
    );

    let initial = parse(r#"{"a":0,"retained":{"key":1}}"#).unwrap();
    let mut value = initial.clone();
    for raw in ["a.b=1", "new.array[2]=1"] {
        let assignment = parse_config_assignment(raw).unwrap();
        let error = apply_assignment(&mut value, assignment).unwrap_err();
        assert!(
            error.to_string().starts_with("invalid --config:"),
            "{error}"
        );
        assert_eq!(value, initial, "{raw}");
    }
}

#[test]
fn config_json_must_be_object() {
    for (raw, prefix) in [
        ("[]", "--config-json must be a JSON object"),
        ("true", "--config-json must be a JSON object"),
        ("{bad", "invalid --config-json:"),
    ] {
        let error = build_cli_layer(&[config_json(raw)], Path::new("."), io::empty()).unwrap_err();
        assert!(error.to_string().starts_with(prefix), "{raw}: {error}");
    }
}

#[test]
fn settings_inputs_must_be_objects() {
    let cwd = tempfile::tempdir().unwrap();
    fs::write(
        cwd.path().join("array.json"),
        stringify(&parse("[]").unwrap()),
    )
    .unwrap();
    for (raw, stdin, prefix) in [
        ("[]", "", "--settings must be a JSON object"),
        ("array.json", "", "--settings must be a JSON object"),
        ("-", "[]", "--settings must be a JSON object"),
        ("-", "", "Invalid JSON provided to --settings"),
        ("{bad", "", "Invalid JSON provided to --settings"),
        ("{bad}", "", "Invalid JSON provided to --settings"),
        ("/nonexistent.json", "", "Settings file not found:"),
    ] {
        let error = build_cli_layer(&[settings(raw)], cwd.path(), stdin.as_bytes()).unwrap_err();
        assert!(error.to_string().starts_with(prefix), "{raw}: {error}");
    }
}

#[test]
fn settings_inputs_merge_in_order() {
    let cwd = tempfile::tempdir().unwrap();
    let first = serde_json::json!({
        "defaultModel": "e2e-model",
        "permissions": {"rules": [{"tool": "read", "decision": "allow"}]},
    });
    let second = serde_json::json!({
        "defaultModel": "e2e-model-b",
        "permissions": {"rules": [
            {"tool": "read", "decision": "allow"},
            {"tool": "bash", "decision": "deny"},
        ]},
    });
    fs::write(cwd.path().join("first.json"), stringify(&first)).unwrap();
    fs::write(cwd.path().join("second.json"), stringify(&second)).unwrap();
    let inline = stringify(&serde_json::json!({"defaultModel": "inline"}));
    let stdin = stringify(&serde_json::json!({"defaultModel": "stdin"}));
    let inputs = [
        settings(&inline),
        settings("-"),
        settings("first.json"),
        settings("second.json"),
        config("defaultModel=last"),
    ];
    for (length, model) in [
        (1, "inline"),
        (2, "stdin"),
        (3, "e2e-model"),
        (4, "e2e-model-b"),
        (5, "last"),
    ] {
        let layer = build_cli_layer(&inputs[..length], cwd.path(), stdin.as_bytes()).unwrap();
        let mut layers = ConfigLayers::new();
        layers.push(layer);
        let resolved = layers.resolve().unwrap();
        assert_eq!(resolved.value()["defaultModel"], model);
        if length >= 4 {
            assert_eq!(
                resolved.value()["permissions"]["rules"],
                second["permissions"]["rules"]
            );
        }
    }
}

const NO_CONFIG: SettingsLoadPolicy = SettingsLoadPolicy {
    skip_user_project_local: true,
    read_only: true,
};

#[test]
fn no_config_skips_user_project_local() {
    let root = tempfile::tempdir().unwrap();
    let agent = root.path().join("agent");
    let project = root.path().join("project");
    fs::create_dir_all(&agent).unwrap();
    fs::create_dir_all(project.join(".kiana")).unwrap();
    for (path, model) in [
        (agent.join("settings.json"), "user-model"),
        (project.join(".kiana/settings.json"), "project-model"),
        (project.join(".kiana/settings.local.json"), "local-model"),
    ] {
        let settings =
            serde_json::json!({"defaultModel": model, "httpProxy": "http://127.0.0.1:9"});
        fs::write(path, stringify(&settings)).unwrap();
    }
    let project = project.to_str().unwrap();
    let agent = agent.to_str().unwrap();
    let baseline = SettingsManager::create_with_options(project, agent, TRUSTED_PROJECT).resolved();
    let manager =
        SettingsManager::create_with_policy_and_options(project, agent, NO_CONFIG, TRUSTED_PROJECT);
    let resolved = manager.resolved();
    for source in [
        ConfigLayerSource::User,
        ConfigLayerSource::Project,
        ConfigLayerSource::Local,
    ] {
        assert!(
            baseline
                .layer_fingerprints()
                .iter()
                .any(|f| f.source == source)
        );
        assert!(
            !resolved
                .layer_fingerprints()
                .iter()
                .any(|f| f.source == source)
        );
    }
    assert!(manager.get_global_settings().http_proxy.is_none());
    assert!(manager.get_project_settings().default_model.is_none());
}

#[test]
fn no_config_keeps_policy_layers() {
    let root = tempfile::tempdir().unwrap();
    let system_dir = root.path().join("system");
    fs::create_dir(&system_dir).unwrap();
    let paths = ConfigPaths {
        managed_settings: system_dir.join("managed-settings.json"),
        enterprise_settings: system_dir.join("enterprise-settings.json"),
        system_dir,
        user_settings: root.path().join("agent/settings.json"),
    };
    for (path, settings) in [
        (
            paths.system_dir.join("settings.json"),
            serde_json::json!({"defaultProvider": "e2e"}),
        ),
        (
            paths.managed_settings.clone(),
            serde_json::json!({"permissions": {"disableBypassPermissionsMode": true}}),
        ),
        (
            paths.enterprise_settings.clone(),
            serde_json::json!({"defaultModel": "enterprise-model"}),
        ),
    ] {
        fs::write(path, stringify(&settings)).unwrap();
    }
    let manager = SettingsManager::create_with_config_paths_and_policy(
        root.path().to_str().unwrap(),
        root.path().join("agent").to_str().unwrap(),
        SettingsManagerCreateOptions::default(),
        &paths,
        NO_CONFIG,
    );
    let resolved = manager.resolved();
    for source in [
        ConfigLayerSource::System,
        ConfigLayerSource::Managed,
        ConfigLayerSource::Enterprise,
    ] {
        assert!(
            resolved
                .layer_fingerprints()
                .iter()
                .any(|f| f.source == source && f.applied)
        );
    }
    assert_eq!(resolved.value()["defaultProvider"], "e2e");
    assert_eq!(resolved.value()["defaultModel"], "enterprise-model");
    assert_eq!(
        resolved.value()["permissions"]["disableBypassPermissionsMode"],
        true
    );
}

#[tokio::test(flavor = "current_thread")]
async fn no_config_write_is_refused() {
    const READ_ONLY: &str = "settings are read-only (--no-config)";

    let root = tempfile::tempdir().unwrap();
    let agent = root.path().join("agent");
    let project = root.path().join("project");
    fs::create_dir_all(&agent).unwrap();
    fs::create_dir_all(project.join(".kiana")).unwrap();
    let files = [
        agent.join("settings.json"),
        project.join(".kiana/settings.json"),
    ];
    let configured = stringify(&serde_json::json!({"theme": "original"}));
    for file in &files {
        fs::write(file, &configured).unwrap();
    }
    let before = files.each_ref().map(|file| fs::read(file).unwrap());
    let manager = SettingsManager::create_with_policy(
        project.to_str().unwrap(),
        agent.to_str().unwrap(),
        NO_CONFIG,
    );
    let resolved = manager.resolved();
    let next = serde_json::json!({"rules": [{"tool": "bash", "decision": "deny"}]});
    for scope in [SettingsScope::Global, SettingsScope::Project] {
        let error = manager
            .commit_permissions(scope, None, next.clone())
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), READ_ONLY);
    }
    assert_eq!(
        manager
            .update_global_permissions(|_| next.clone())
            .unwrap_err()
            .to_string(),
        READ_ONLY
    );
    assert_eq!(
        manager
            .update_project_permissions(|_| next)
            .unwrap_err()
            .to_string(),
        READ_ONLY
    );
    assert_eq!(
        manager
            .set_compaction_enabled(false)
            .unwrap_err()
            .to_string(),
        READ_ONLY
    );
    assert_eq!(
        manager
            .set_http_idle_timeout_ms(5000.0)
            .unwrap_err()
            .to_string(),
        READ_ONLY
    );
    manager.set_theme("unsaved".into());
    manager.flush().await;
    assert_eq!(manager.resolved().value(), resolved.value());

    for (file, before) in files.iter().zip(before) {
        let after = fs::read(file).unwrap();
        assert_eq!(Sha256::digest(&after), Sha256::digest(&before));
        assert_eq!(after, before);
    }
}

#[test]
fn no_config_rejects_local_permission_write() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().to_str().unwrap();
    let agent = root.path().join("agent");
    let path = local_settings_path(root.path());
    let manager = SettingsManager::create_with_policy(cwd, agent.to_str().unwrap(), NO_CONFIG);
    let write = || {
        manager
            .update_local_permissions(|_| panic!("read-only manager ran the update"))
            .unwrap_err()
    };

    assert_eq!(write().to_string(), "settings are read-only (--no-config)");
    assert!(!path.parent().unwrap().exists());

    let before = stringify(&serde_json::json!({"permissions": {"mode": "default"}}));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, &before).unwrap();
    assert_eq!(write().to_string(), "settings are read-only (--no-config)");
    assert_eq!(fs::read(&path).unwrap(), before.as_bytes());
}

#[test]
fn local_permission_write_requires_trust() {
    let root = tempfile::tempdir().unwrap();
    let path = local_settings_path(root.path());
    let agent = root.path().join("agent");
    let manager = SettingsManager::create_with_options(
        root.path().to_str().unwrap(),
        agent.to_str().unwrap(),
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );
    let error = manager
        .update_local_permissions(|_| panic!("untrusted manager ran the update"))
        .unwrap_err();
    assert_eq!(error.to_string(), PROJECT_NOT_TRUSTED_WRITE_MESSAGE);
    assert!(!path.parent().unwrap().exists());
}

#[test]
fn local_permission_write_appends() {
    let root = tempfile::tempdir().unwrap();
    let agent = root.path().join("agent");
    let path = local_settings_path(root.path());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = serde_json::json!({
        "theme": "original",
        "permissions": {"mode": "default", "rules": [{"tool": "read", "decision": "allow"}]},
    });
    fs::write(&path, stringify(&original)).unwrap();
    let manager = SettingsManager::create_with_options(
        root.path().to_str().unwrap(),
        agent.to_str().unwrap(),
        TRUSTED_PROJECT,
    );
    let before = manager.resolved();
    let rule = serde_json::json!({"tool": "bash", "decision": "deny"});
    let append = || {
        manager
            .update_local_permissions(|permissions| {
                let previous = permissions.clone();
                append_rule_to_permissions(permissions, &rule)?;
                Ok(*permissions != previous)
            })
            .unwrap();
    };

    append();
    let mut expected = original;
    expected["permissions"]["rules"]
        .as_array_mut()
        .unwrap()
        .push(rule.clone());
    let saved = fs::read_to_string(&path).unwrap();
    assert_eq!(parse(&saved).unwrap(), expected);
    assert_eq!(
        manager.resolved().value()["permissions"]["rules"],
        expected["permissions"]["rules"]
    );
    assert_ne!(
        before.value()["permissions"]["rules"],
        manager.resolved().value()["permissions"]["rules"]
    );

    append();
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);
}
