//! 从设置的原始 JSON 校验指令配置的默认值、合法值和逐字段回退。

use kiana_config::settings::schema::Settings;
use kiana_resources::diagnostics::DiagnosticKind;
use kiana_resources::loader::instructions::{InstructionEscape, InstructionsConfig};

fn parse_settings(text: &str) -> Settings {
    serde_json::from_value(kiana_json::parse(text).expect("parse settings")).expect("read settings")
}

#[test]
fn instructions_config_defaults_and_tolerance() {
    let defaults = InstructionsConfig {
        enabled: true,
        files: [
            "AGENTS.override.md",
            "AGENTS.md",
            "AGENTS.MD",
            "CLAUDE.md",
            "CLAUDE.MD",
        ]
        .map(str::to_owned)
        .into(),
        project_files: Vec::new(),
        managed_file: None,
        max_bytes: 32_768,
        max_file_bytes: 4_194_304,
        max_import_files: 64,
        imports: true,
        max_import_depth: 5,
        include_subdirectories: true,
        additional_directories: false,
        exclude: Vec::new(),
        require_trust: true,
        escape: InstructionEscape::Xml,
    };
    for json in ["{}", r#"{"instructions":{"futureKey":1}}"#] {
        let raw = parse_settings(json).raw("instructions");
        assert_eq!(
            InstructionsConfig::from_raw(raw.as_ref()),
            (defaults.clone(), Vec::new())
        );
    }

    let valid = parse_settings(
        r#"{"instructions":{
            "enabled":false,"files":["RULES.md"],"projectFiles":[".kiana/RULES.md"],
            "managedFile":"/managed/RULES.md","maxBytes":0,"maxFileBytes":123,"maxImportFiles":4,
            "imports":false,"maxImportDepth":0,"includeSubdirectories":false,
            "additionalDirectories":true,"exclude":["vendor/**"],"requireTrust":false,"escape":"off"
        }}"#,
    );
    let (config, diagnostics) = InstructionsConfig::from_raw(valid.raw("instructions").as_ref());
    assert!(diagnostics.is_empty());
    assert_eq!(
        config,
        InstructionsConfig {
            enabled: false,
            files: vec!["RULES.md".into()],
            project_files: vec![".kiana/RULES.md".into()],
            managed_file: Some("/managed/RULES.md".into()),
            max_bytes: 0,
            max_file_bytes: 123,
            max_import_files: 4,
            imports: false,
            max_import_depth: 0,
            include_subdirectories: false,
            additional_directories: true,
            exclude: vec!["vendor/**".into()],
            require_trust: false,
            escape: InstructionEscape::Off,
        }
    );

    let invalid = parse_settings(
        r#"{"instructions":{
            "maxBytes":"x","imports":"yes","files":[1],"escape":"bogus",
            "maxImportDepth":-1,"maxImportFiles":-1,"exclude":[1],"managedFile":null
        }}"#,
    );
    let (config, diagnostics) = InstructionsConfig::from_raw(invalid.raw("instructions").as_ref());
    assert_eq!(config, defaults);
    let keys = [
        "files",
        "maxBytes",
        "maxImportFiles",
        "imports",
        "maxImportDepth",
        "exclude",
        "escape",
    ];
    assert_eq!(diagnostics.len(), keys.len());
    for (diagnostic, key) in diagnostics.iter().zip(keys) {
        assert_eq!(diagnostic.kind, DiagnosticKind::Warning);
        assert_eq!(
            diagnostic.message,
            format!("Invalid instructions.{key} value; using default")
        );
        assert!(diagnostic.path.is_none());
        assert!(diagnostic.collision.is_none());
    }
}

#[test]
fn non_object_instructions_config_falls_back_with_a_warning() {
    for value in ["null", "[]", "42", r#""off""#] {
        let raw = kiana_json::parse(value).expect("parse raw block");
        let (config, diagnostics) = InstructionsConfig::from_raw(Some(&raw));
        assert_eq!(config, InstructionsConfig::default());
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].kind, DiagnosticKind::Warning);
        assert_eq!(
            diagnostics[0].message,
            "Invalid instructions value; using default"
        );
    }
}
