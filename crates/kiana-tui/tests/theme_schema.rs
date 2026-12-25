//! `config-schemas.test.ts` 中主题相关的唯一用例
//! （`accepts $schema in themes and rejects malformed themes`）。
//!
//! 其余 12 个用例由 `kiana-config` 的设置与认证测试覆盖。

use crate::theme_common;

use kiana_tui::theme::{ThemeJson, load_theme_from_path, validate_theme_json};
use serde_json::{Value, json};
use theme_common::{
    builtin_json, install_default_validator, lock, reset_theme_state, write_theme_file,
};

fn schema_url(name: &str) -> String {
    format!("https://kiana.dev/schemas/{name}.schema.json")
}

fn with(mut value: Value, edit: impl FnOnce(&mut serde_json::Map<String, Value>)) -> Value {
    if let Value::Object(object) = &mut value {
        edit(object);
    }
    value
}

#[test]
fn accepts_schema_in_themes_and_rejects_malformed_themes() {
    let _guard = lock();
    let built_in = builtin_json("dark");

    let accepted: ThemeJson = validate_theme_json(
        "custom",
        &with(built_in.clone(), |object| {
            object.insert("$schema".to_string(), json!(schema_url("theme")));
            object.insert("name".to_string(), json!("custom"));
        }),
    )
    .expect("$schema is accepted");
    assert_eq!(accepted.name.as_deref(), Some("custom"));

    let error = validate_theme_json(
        "invalid",
        &with(built_in.clone(), |object| {
            object.insert("name".to_string(), json!("invalid/name"));
        }),
    )
    .expect_err("slash names are rejected");
    assert!(
        error.to_string().contains("theme names cannot contain"),
        "{error}"
    );

    let error = validate_theme_json(
        "invalid",
        &with(built_in.clone(), |object| {
            object.insert("colors".to_string(), json!({}));
        }),
    )
    .expect_err("missing colors are rejected");
    assert!(
        error.to_string().contains("Missing required color tokens"),
        "{error}"
    );

    let invalids = [
        with(built_in.clone(), |object| {
            object.insert("unexpected".to_string(), json!(true));
        }),
        with(built_in.clone(), |object| {
            let colors = object
                .get_mut("colors")
                .and_then(Value::as_object_mut)
                .expect("colors");
            colors.insert("scrollbarThmb".to_string(), json!(""));
        }),
        with(built_in, |object| {
            object.insert("export".to_string(), json!({ "unexpected": "" }));
        }),
    ];
    for (invalid, expected) in invalids.into_iter().zip([
        "unexpected: unknown theme field.",
        "colors.scrollbarThmb: unknown color token. Did you mean \"scrollbarThumb\"?",
        "export.unexpected: unknown export field.",
    ]) {
        let error = validate_theme_json("invalid", &invalid).expect_err("additional properties");
        assert_eq!(
            error.to_string(),
            format!("Invalid theme \"invalid\":\n  - {expected}")
        );
    }
}

#[test]
fn loading_custom_themes_identifies_invalid_colors_and_variable_chains() {
    let _guard = lock();
    reset_theme_state();
    install_default_validator();
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            r#"{"name":"custom","colors":{"accent":"rgb(100, 149, 237)"}}"#,
            "colors.accent: invalid color \"rgb(100, 149, 237)\". Expected #RGB",
        ),
        (
            r#"{"name":"custom","colors":{"accent":"red"}}"#,
            "colors.accent: variable \"red\" is not defined in \"vars\".",
        ),
        (
            r#"{"name":"custom","vars":{"ink":"brand","brand":"ink"},"colors":{"accent":"ink"}}"#,
            "colors.accent: circular variable reference: ink -> brand -> ink",
        ),
    ];
    for (json, diagnostic) in cases {
        let path = write_theme_file(dir.path(), "invalid.json", json);
        let error = load_theme_from_path(&path, None).unwrap_err();
        assert!(error.to_string().starts_with(diagnostic), "{error}");
    }
    reset_theme_state();
}
