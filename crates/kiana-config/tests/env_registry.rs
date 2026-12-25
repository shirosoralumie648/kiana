use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use kiana_config::settings::env_registry::{
    EnvAliasResolver, EnvClass, EnvVarSpec, bounded_int, env_internal_family, env_registry,
    resolve_alias,
};

const SYNTHETIC_SPEC: EnvVarSpec = EnvVarSpec {
    name: "KIANA_TEST_CANONICAL",
    aliases: &["KIANA_TEST_OLD", "KIANA_TEST_OLDER"],
    class: EnvClass::A,
    settings_key: Some("example"),
    project_allowed: false,
    secret: false,
    wired: false,
    deferred: false,
    default: Some("3"),
};

#[test]
fn alias_deprecation_warns_once() {
    let specs = [SYNTHETIC_SPEC];
    let mut resolver = EnvAliasResolver::with_specs(&specs);
    let (spec, warning) = resolver.resolve("KIANA_TEST_OLD");
    assert_eq!(spec.unwrap().name, "KIANA_TEST_CANONICAL");
    assert_eq!(
        warning.as_deref(),
        Some("environment variable KIANA_TEST_OLD is deprecated; use KIANA_TEST_CANONICAL")
    );
    let (spec, warning) = resolver.resolve("KIANA_TEST_OLD");
    assert_eq!(spec.unwrap().name, "KIANA_TEST_CANONICAL");
    assert!(warning.is_none());
    assert!(resolver.resolve("KIANA_TEST_CANONICAL").1.is_none());
    assert!(resolver.resolve("KIANA_TEST_UNKNOWN").0.is_none());
    assert!(resolver.resolve("KIANA_TEST_OLDER").1.is_some());
    assert!(
        EnvAliasResolver::with_specs(&specs)
            .resolve("KIANA_TEST_OLD")
            .1
            .is_some()
    );
}

#[test]
fn bounded_int_clamps_and_falls_back() {
    let spec = &SYNTHETIC_SPEC;
    assert_eq!(bounded_int(spec, None, 2, 8), (Some(3), None));
    assert_eq!(bounded_int(spec, Some(""), 2, 8), (Some(3), None));
    assert_eq!(
        bounded_int(spec, Some(" \u{feff}+4tail"), 2, 8),
        (Some(4), None)
    );
    for raw in ["sensitive-marker", "-3", "0", " "] {
        let (value, warning) = bounded_int(spec, Some(raw), 2, 8);
        assert_eq!(value, Some(3));
        let warning = warning.unwrap();
        assert!(warning.contains("using default 3"));
        assert!(!warning.contains("sensitive-marker"));
    }
    for (raw, expected) in [("1", 2), ("9", 8), ("9223372036854775808", 8)] {
        let (value, warning) = bounded_int(spec, Some(raw), 2, 8);
        assert_eq!(value, Some(expected));
        assert!(warning.unwrap().contains(&format!("capped to {expected}")));
    }
}

const INJECTED_NAMES: &[&str] = &[
    "AI_AGENT",
    "KIANA_CODING_AGENT",
    "KIANA_HOOK_DEPTH",
    "KIANA_HOOK_EVENT",
    "KIANA_HOOK_SOURCE",
    "KIANA_MODEL",
    "KIANA_PROJECT_DIR",
    "KIANA_PROVIDER",
    "KIANA_REASONING_LEVEL",
    "KIANA_SESSION_FILE",
    "KIANA_SESSION_ID",
];

const NON_ENV_MARKERS: &[&str] = &["KIANA_SYSTEM_PROMPT_DYNAMIC_BOUNDARY"];

#[test]
fn every_kiana_env_literal_is_registered() {
    let specs = env_registry();
    assert!(specs.windows(2).all(|pair| pair[0].name < pair[1].name));
    assert!(
        specs
            .iter()
            .filter(|spec| spec.class == EnvClass::Credential)
            .all(|spec| spec.secret)
    );
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates");
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(crates).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            scan_dir(&src, &mut names);
        }
    }
    let missing: Vec<_> = names
        .into_iter()
        .filter(|name| {
            !INJECTED_NAMES.contains(&name.as_str())
                && !NON_ENV_MARKERS.contains(&name.as_str())
                && !name.starts_with("KIANA_TEST_")
                && !name.starts_with("KIANA_E2E_")
                && env_internal_family(name).is_none()
                && (name.ends_with('_') || resolve_alias(name).is_none())
        })
        .collect();
    assert!(
        missing.is_empty(),
        "Unregistered KIANA environment names:\n{}\n\
         Add each one to ENV_REGISTRY in crates/kiana-config/src/settings/env_registry.rs, in \
         alphabetical order. Public names also need a new doctor_env snapshot:\n\
         INSTA_UPDATE=always cargo test --locked -p kiana-coding-agent --tests -- config_env_e2e::",
        missing.join("\n")
    );
}

fn scan_dir(dir: &Path, names: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            scan_dir(&path, names);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            collect_literals(&fs::read_to_string(path).unwrap(), names);
        }
    }
}

fn collect_literals(mut source: &str, names: &mut BTreeSet<String>) {
    while !source.is_empty() {
        if let Some(comment) = source.strip_prefix("//") {
            source = comment.find('\n').map_or("", |end| &comment[end..]);
        } else if let Some(comment) = source.strip_prefix("/*") {
            source = skip_block_comment(comment);
        } else if let Some((body, hashes)) = raw_string(source) {
            let closing = format!("\"{}", "#".repeat(hashes));
            let end = body.find(&closing).expect("terminated raw string");
            collect_names(&body[..end], names);
            source = &body[end + closing.len()..];
        } else if let Some(body) = source.strip_prefix('"') {
            let mut chars = body.char_indices();
            loop {
                let (at, ch) = chars.next().expect("terminated string");
                match ch {
                    '\\' => {
                        chars.next();
                    }
                    '"' => {
                        collect_names(&body[..at], names);
                        source = &body[at + 1..];
                        break;
                    }
                    _ => {}
                }
            }
        } else if let Some(rest) = char_literal_remainder(source) {
            source = rest;
        } else {
            let end = source
                .find(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                .unwrap_or(source.len());
            let consumed = end.max(source.chars().next().unwrap().len_utf8());
            source = &source[consumed..];
        }
    }
}

fn skip_block_comment(mut source: &str) -> &str {
    let mut depth = 1;
    while depth > 0 {
        let delimiter = source.find(['/', '*']).expect("terminated block comment");
        source = &source[delimiter..];
        if source.starts_with("/*") {
            depth += 1;
            source = &source[2..];
        } else if source.starts_with("*/") {
            depth -= 1;
            source = &source[2..];
        } else {
            source = &source[1..];
        }
    }
    source
}

fn raw_string(source: &str) -> Option<(&str, usize)> {
    let raw = source
        .strip_prefix('r')
        .or_else(|| source.strip_prefix("br"))
        .or_else(|| source.strip_prefix("cr"))?;
    let hashes = raw.bytes().take_while(|byte| *byte == b'#').count();
    Some((raw[hashes..].strip_prefix('"')?, hashes))
}

fn char_literal_remainder(source: &str) -> Option<&str> {
    let body = source.strip_prefix('\'')?;
    let rest = if let Some(escape) = body.strip_prefix('\\') {
        match escape.as_bytes().first()? {
            b'u' => escape.strip_prefix("u{")?.split_once('}')?.1,
            b'x' => escape.get(3..)?,
            _ => escape.get(escape.chars().next()?.len_utf8()..)?,
        }
    } else {
        body.get(body.chars().next()?.len_utf8()..)?
    };
    rest.strip_prefix('\'')
}

fn collect_names(literal: &str, names: &mut BTreeSet<String>) {
    for token in
        literal.split(|ch: char| !(ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_'))
    {
        // A bare namespace marker tells the S5 prefix filter what to reject.
        if token
            .strip_prefix("KIANA_")
            .is_some_and(|tail| !tail.is_empty())
        {
            names.insert(token.to_string());
        }
    }
}

#[test]
fn a_class_only_fills_absent_keys() {
    use kiana_config::settings::env::EnvSnapshot;
    use kiana_config::settings::layers::{
        ConfigLayer, ConfigLayerSource, ConfigLayers, LayerLoadMode,
    };

    let snapshot = EnvSnapshot::from_map(indexmap::indexmap! {
        "KIANA_OUTPUT_LANGUAGE".to_owned() => "fr".to_owned(),
        "KIANA_HARDWARE_CURSOR".to_owned() => "1".to_owned(),
    });
    let layers = ConfigLayers::new().with_env_defaults(&snapshot);
    let env_only = layers.resolve().unwrap();
    assert_eq!(layers.layers().len(), 1);
    assert!(layers.layers()[0].path.is_none());
    assert_eq!(
        env_only.value(),
        &serde_json::json!({"output_language": "fr"})
    );
    assert_eq!(
        env_only.origins()["output_language"],
        ConfigLayerSource::EnvDefault
    );

    let settings = serde_json::json!({
        "output_language": "zh",
        "ui": {"outputLanguage": "de", "output_language": "it"}
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, kiana_json::stringify(&settings)).unwrap();
    for source in ConfigLayerSource::ALL
        .into_iter()
        .filter(|source| source.precedence() >= 10)
    {
        let layer = if source.is_policy_source() {
            ConfigLayer::load_file(source, &path, LayerLoadMode::Strict)
                .unwrap()
                .unwrap()
        } else {
            ConfigLayer::new(source, settings.clone())
        };
        let resolved = layers.clone().with_layer(layer).resolve().unwrap();
        assert_eq!(resolved.value()["output_language"], "zh");
        assert_eq!(resolved.origins()["output_language"], source);
        assert_eq!(resolved.origins()["ui.outputLanguage"], source);
        assert_eq!(resolved.origins()["ui.output_language"], source);
    }

    for value in ["", " \t\n"] {
        let blank = EnvSnapshot::from_map(indexmap::indexmap! {
            "KIANA_OUTPUT_LANGUAGE".to_owned() => value.to_owned(),
        });
        assert!(
            ConfigLayers::new()
                .with_env_defaults(&blank)
                .layers()
                .is_empty()
        );
    }
}

fn telemetry_settings(enabled: bool) -> kiana_config::settings::SettingsManager {
    use kiana_config::settings::{Settings, SettingsManager};

    SettingsManager::in_memory(Settings {
        enable_install_telemetry: Some(enabled),
        ..Settings::default()
    })
}

#[test]
fn b_class_beats_settings() {
    use kiana_config::defaults::is_install_telemetry_enabled_from;
    use kiana_config::settings::env::EnvSnapshot;

    let snapshot = |value: &str| {
        EnvSnapshot::from_map(indexmap::indexmap! {
            "KIANA_TELEMETRY".to_owned() => value.to_owned(),
        })
    };
    assert!(!is_install_telemetry_enabled_from(
        &snapshot("0"),
        &telemetry_settings(true)
    ));
    assert!(is_install_telemetry_enabled_from(
        &snapshot("1"),
        &telemetry_settings(false)
    ));
    assert!(!is_install_telemetry_enabled_from(
        &snapshot(""),
        &telemetry_settings(true)
    ));
}

#[test]
fn telemetry_empty_overrides_settings() {
    use kiana_config::defaults::is_install_telemetry_enabled_with_env;

    let enabled = telemetry_settings(true);
    let disabled = telemetry_settings(false);
    for value in [Some(""), Some("0")] {
        assert!(!is_install_telemetry_enabled_with_env(&enabled, value));
    }
    assert!(is_install_telemetry_enabled_with_env(&disabled, Some("1")));
    assert!(is_install_telemetry_enabled_with_env(&enabled, None));
    assert!(!is_install_telemetry_enabled_with_env(&disabled, None));
}

#[test]
fn terminal_launch_settings_are_process_only() {
    use kiana_config::settings::env::{EffectiveEnv, EnvSnapshot};
    use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};

    let names = [
        "KIANA_CODEX_BIN",
        "KIANA_IDE_PROJECT_APPROVALS",
        "KIANA_TERMINAL_CLIENT",
        "KIANA_TUI_MOUSE",
        "KIANA_UI_APP",
        "KIANA_UI_TOKEN",
    ];
    assert!(resolve_alias("KIANA_UI_TOKEN").unwrap().secret);
    // Include a case variant to exercise the Windows path on every host.
    let mut env = serde_json::json!({});
    for name in names {
        env[name.to_ascii_lowercase()] = serde_json::json!("synthetic-value");
    }
    for source in ConfigLayerSource::ALL {
        let mut layers = ConfigLayers::new();
        layers.push(ConfigLayer::new(source, serde_json::json!({"env": env})));
        let effective = EffectiveEnv::from_layers(
            &layers,
            Some(ConfigLayerSource::User),
            &EnvSnapshot::default(),
        );
        assert!(effective.child_env().is_empty());
        assert!(effective.auth_overlay().is_empty());
        assert_eq!(effective.diagnostics().len(), names.len());
        for diagnostic in effective.diagnostics() {
            assert!(diagnostic.message.contains("process environment"));
            assert!(!diagnostic.message.contains("synthetic-value"));
        }
    }
}

#[test]
fn reviewed_dispatch_limits_are_private_to_the_take_process() {
    use kiana_config::settings::env::{EffectiveEnv, EnvSnapshot};
    use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};

    let spec = resolve_alias("KIANA_INTERNAL_DISPATCH_LIMITS").unwrap();
    assert_eq!(spec.class, EnvClass::Internal);
    assert!(spec.secret);
    assert!(!spec.project_allowed);

    for source in ConfigLayerSource::ALL {
        let mut layers = ConfigLayers::new();
        layers.push(ConfigLayer::new(
            source,
            serde_json::json!({"env": {"kiana_internal_dispatch_limits": "fake-digest"}}),
        ));
        let env = EffectiveEnv::from_layers(
            &layers,
            Some(ConfigLayerSource::User),
            &EnvSnapshot::default(),
        );
        assert!(env.child_env().is_empty());
        assert!(env.auth_overlay().is_empty());
        assert_eq!(env.diagnostics().len(), 1);
        let warning = &env.diagnostics()[0].message;
        assert!(warning.contains("reserved"));
        assert!(!warning.contains("fake-digest"));
    }
}

#[test]
fn settings_cannot_set_b_class() {
    use kiana_config::settings::env::{EffectiveEnv, EnvSnapshot};
    use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
    use kiana_config::settings::strict::Severity;

    let mut layers = ConfigLayers::new();
    for source in ConfigLayerSource::ALL {
        layers.push(ConfigLayer::new(
            source,
            serde_json::json!({"env": {"KIANA_TELEMETRY": "1"}}),
        ));
    }
    let effective = EffectiveEnv::from_layers(
        &layers,
        Some(ConfigLayerSource::User),
        &EnvSnapshot::default(),
    );
    assert!(effective.child_env().is_empty());
    assert!(effective.auth_overlay().is_empty());
    assert!(effective.origins().is_empty());

    let diagnostics = effective.diagnostics();
    assert_eq!(diagnostics.len(), ConfigLayerSource::ALL.len());
    for diagnostic in diagnostics {
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert_eq!(diagnostic.key_path, "env.KIANA_TELEMETRY");
    }

    let body = diagnostics
        .iter()
        .map(|diagnostic| format!("{}: {}", diagnostic.key_path, diagnostic.message))
        .collect::<Vec<_>>()
        .join("\n");
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots/env_registry__b_class_dropped.snap");
    let actual = format!(
        "---\nsource: crates/kiana-config/tests/env_registry.rs\nexpression: b_class_dropped\n---\n{body}\n"
    );
    let expected = fs::read_to_string(&path).unwrap_or_default();
    // Keep the same insta review format as the earlier config snapshots.
    if actual != expected {
        fs::write(path.with_extension("snap.new"), &actual).unwrap();
    }
    assert_eq!(actual, expected, "review with cargo insta review");
}
