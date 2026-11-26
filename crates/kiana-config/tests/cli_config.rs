use std::fmt::Write;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

use kiana_config::settings::cli_overrides::{
    CliConfigInput, CliConfigSource, apply_assignment, build_cli_layer, parse_config_assignment,
};
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers};
use kiana_json::{parse, stringify};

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
