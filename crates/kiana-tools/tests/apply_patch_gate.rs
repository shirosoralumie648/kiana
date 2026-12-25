use crate::file_tools_test_support;

use std::fs;
use std::sync::Arc;

use file_tools_test_support::{TestContext, execute};
use kiana_sandbox::{ExecutionPolicy, SandboxPolicy};
use kiana_tools::apply_patch::{
    ApplyPatchSettings, ApplyPatchToolOptions, create_apply_patch_tool_definition,
};
use kiana_tools::index::{create_all_tool_definitions_for_model, should_expose_apply_patch};
use kiana_tools::read::{ReadStateRegistry, ReadToolOptions, create_read_tool_definition};
use serde_json::json;
use tempfile::TempDir;

#[test]
fn apply_patch_gate_parses_camel_case_settings_and_matches_models_case_insensitively() {
    let config = json!({
        "tools": { "applyPatch": { "models": ["GPT-5*"], "requireRead": true } }
    });
    let settings = ApplyPatchSettings::from_config_with_diagnostics(&config);
    assert_eq!(settings, ApplyPatchSettings::from_config(&config));
    assert_eq!(settings.models, ["GPT-5*"]);
    assert!(settings.require_read);
    assert!(settings.diagnostics.is_empty());
    assert!(should_expose_apply_patch(Some("gpt-5.2"), &settings));
    assert!(!should_expose_apply_patch(Some("gpt-4"), &settings));
}

#[test]
fn apply_patch_gate_parses_legacy_snake_case_object() {
    let settings = ApplyPatchSettings::from_config_with_diagnostics(&json!({
        "tools": { "apply_patch": { "models": ["gpt-5*"] } }
    }));
    assert!(settings.diagnostics.is_empty());
    assert!(should_expose_apply_patch(Some("gpt-5.2"), &settings));
}

#[test]
fn apply_patch_gate_parses_legacy_model_array() {
    let settings = ApplyPatchSettings::from_config_with_diagnostics(&json!({
        "tools": { "applyPatch": ["gpt-5*"] }
    }));
    assert!(settings.diagnostics.is_empty());
    assert!(should_expose_apply_patch(Some("gpt-5.2"), &settings));
}

#[test]
fn apply_patch_gate_diagnoses_invalid_models_type() {
    let settings = ApplyPatchSettings::from_config_with_diagnostics(&json!({
        "tools": { "applyPatch": { "models": "gpt-5*" } }
    }));
    let [diagnostic] = settings.diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {:?}", settings.diagnostics);
    };
    assert!(diagnostic.contains("tools.applyPatch.models"));
    assert!(diagnostic.contains("array of strings"));
    assert!(!should_expose_apply_patch(Some("gpt-5.2"), &settings));
}

#[test]
fn apply_patch_gate_freeform_produces_one_diagnostic_and_retains_patch_schema() {
    let settings = ApplyPatchSettings::from_config_with_diagnostics(&json!({
        "tools": { "applyPatch": { "models": ["gpt-5*"], "freeform": true } }
    }));
    let [diagnostic] = settings.diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {:?}", settings.diagnostics);
    };
    assert!(diagnostic.contains("tools.applyPatch.freeform"));
    assert!(diagnostic.contains("not implemented yet"));
    assert!(settings.freeform);
    let options = ApplyPatchToolOptions::default().with_settings(&settings);
    assert_eq!(options.freeform, Some(true));
    let definition = create_apply_patch_tool_definition(".", Some(options));
    assert_eq!(
        definition.parameters,
        create_apply_patch_tool_definition(".", None).parameters
    );
}

#[test]
fn apply_patch_gate_model_routing_keeps_edit_and_apply_patch_mutually_exclusive() {
    for (models, expose_apply_patch) in [(json!(["GPT-5*"]), true), (json!([]), false)] {
        let settings = ApplyPatchSettings::from_config(&json!({
            "tools": { "applyPatch": { "models": models } }
        }));
        assert!(settings.diagnostics.is_empty());
        assert_eq!(
            should_expose_apply_patch(Some("gpt-5.2"), &settings),
            expose_apply_patch
        );
        let definitions =
            create_all_tool_definitions_for_model(".", None, Some("gpt-5.2"), &settings, None);
        let names: Vec<_> = definitions
            .values()
            .map(|definition| definition.name.as_str())
            .collect();
        assert_eq!(names.contains(&"apply_patch"), expose_apply_patch);
        assert_eq!(names.contains(&"edit"), !expose_apply_patch);
    }
}

#[tokio::test]
async fn apply_patch_gate_requires_a_prior_read_to_update_or_delete_existing_files() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    fs::write(root.join("update.txt"), "before\n").unwrap();
    fs::write(root.join("delete.txt"), "remove\n").unwrap();
    let ctx = TestContext::new(root);
    let settings = ApplyPatchSettings::from_config(&json!({
        "tools": { "applyPatch": { "models": ["gpt-5*"], "requireRead": true } }
    }));
    let read_state = Arc::new(ReadStateRegistry::new());
    let policy = Arc::new(ExecutionPolicy::new(
        SandboxPolicy::danger_full_access(),
        root,
    ));
    let apply_patch = create_apply_patch_tool_definition(
        root.to_string_lossy(),
        Some(
            ApplyPatchToolOptions {
                execution_policy: Some(policy),
                read_state: Some(Arc::clone(&read_state)),
                ..Default::default()
            }
            .with_settings(&settings),
        ),
    );
    let read = create_read_tool_definition(
        root.to_string_lossy(),
        Some(ReadToolOptions {
            read_state: Some(read_state),
            ..Default::default()
        }),
    );
    let patch = json!({
        "patch": "*** Begin Patch\n*** Update File: update.txt\n@@\n-before\n+after\n*** Delete File: delete.txt\n*** Add File: added.txt\n+new\n*** End Patch"
    });

    for unread in ["delete.txt", "update.txt"] {
        let error = execute(&apply_patch, patch.clone(), &ctx)
            .await
            .unwrap_err();
        assert_eq!(error.name.as_deref(), Some("ReadBeforeEdit"));
        assert!(error.message.contains(unread));
        assert_eq!(
            fs::read_to_string(root.join("update.txt")).unwrap(),
            "before\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("delete.txt")).unwrap(),
            "remove\n"
        );
        assert!(!root.join("added.txt").exists());
        execute(&read, json!({ "path": unread }), &ctx)
            .await
            .unwrap();
    }

    fs::write(root.join("delete.txt"), "changed after read\n").unwrap();
    let error = execute(&apply_patch, patch.clone(), &ctx)
        .await
        .unwrap_err();
    assert_eq!(error.name.as_deref(), Some("FileChangedSinceRead"));
    assert!(error.message.contains("delete.txt"));
    execute(&read, json!({ "path": "delete.txt" }), &ctx)
        .await
        .unwrap();

    execute(&apply_patch, patch, &ctx).await.unwrap();
    assert_eq!(
        fs::read_to_string(root.join("update.txt")).unwrap(),
        "after\n"
    );
    assert!(!root.join("delete.txt").exists());
    assert_eq!(fs::read_to_string(root.join("added.txt")).unwrap(), "new\n");
}
