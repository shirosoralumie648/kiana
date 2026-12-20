//! The local IDE reads this projection over v3. User defaults are written
//! only by the trusted native client after a native confirmation dialog.
//! The loopback bearer never acquires the Administer capability.
use super::{
    FingerprintExpectation, SettingsManager, SettingsScope, schema_meta::settings_schema_fields,
};
use kiana_policy::PermissionMode;
use serde_json::{Value, json};

/// Keep the numeric token within JavaScript's safe integer range. The write
/// also compares the full SHA-256 fingerprint under the storage lock.
pub fn version(fingerprint: Option<&str>) -> u64 {
    fingerprint.map_or(0, |digest| {
        u64::from_str_radix(&digest[..13], 16).expect("settings fingerprint is SHA-256") + 1
    })
}

fn description(name: &str) -> &'static str {
    settings_schema_fields()
        .iter()
        .find(|field| field.key == name)
        .map_or("", |field| field.description)
}

/// Project only displayable controls. No arbitrary config paths or user secrets.
pub fn descriptors(settings: &SettingsManager, mode: Option<PermissionMode>, plan: bool) -> Value {
    let modes: Vec<_> = PermissionMode::DISPLAY_ORDER
        .into_iter()
        .map(|choice| {
            json!({
                "value": choice.as_str(),
                "label": choice.ui_label(),
                "description": choice.ui_summary(),
                // Full bypass requires the terminal's separate confirmation.
                "disabled": plan || choice.is_bypass(),
            })
        })
        .collect();
    json!([
        {"key":"auto_compaction", "label":"自动压缩", "description":description("compaction"),
         "value":settings.get_compaction_enabled()},
        {"key":"auto_retry", "label":"自动重试", "description":description("retry"),
         "value":settings.get_retry_enabled()},
        {"key":"permission_mode", "label":"默认权限", "description":description("permissions"),
         "value":mode, "options":modes, "disabled":plan}
    ])
}

/// Save one allowlisted personal default. Never copy merged project settings
/// into the personal profile or replace sibling rules under permissions.
pub fn save_default(
    settings: &SettingsManager,
    key: &str,
    value: Value,
    expected: u64,
) -> Result<(), &'static str> {
    let scope = SettingsScope::Global;
    let path = match key {
        "auto_compaction" if value.is_boolean() => "compaction.enabled",
        "auto_retry" if value.is_boolean() => "retry.enabled",
        "permission_mode"
            if PermissionMode::DISPLAY_ORDER
                .into_iter()
                .any(|mode| !mode.is_bypass() && value == mode.as_str()) =>
        {
            "permissions.mode"
        }
        _ => return Err("此选项无法在编辑器内修改。"),
    };
    let fingerprint = settings
        .fingerprint_of_file(scope)
        .map_err(|_| "无法读取用户设置。")?;
    if version(fingerprint.as_deref()) != expected {
        return Err("用户设置已变更，请刷新后重试。");
    }
    let expectation = fingerprint.map_or(
        FingerprintExpectation::Absent,
        FingerprintExpectation::Sha256,
    );
    settings
        .set_value(scope, path, value, &expectation)
        .map_err(|_| "无法保存，请检查设置文件、管理策略和并发修改。")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_uses_policy_labels_and_keeps_other_rules_and_concurrent_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let path = dir.path().join("settings.json");
        let manager = SettingsManager::create(root, root);
        let choices = descriptors(&manager, Some(PermissionMode::Workspace), false);
        assert_eq!(
            choices[2]["options"][0]["label"],
            PermissionMode::Workspace.ui_label()
        );
        assert!(!choices[0]["description"].as_str().unwrap().is_empty());
        assert!(save_default(&manager, "permission_mode", json!("bypass"), 0).is_err());
        assert!(save_default(&manager, "hook", json!(true), 0).is_err());
        save_default(&manager, "auto_retry", json!(false), 0).unwrap();
        assert!(save_default(&manager, "auto_retry", json!(true), 0).is_err());
        std::fs::write(
            &path,
            r#"{"permissions":{"mode":"default","rules":[{"tool":"write","decision":"deny"}]}}"#,
        )
        .unwrap();
        let token = version(
            manager
                .fingerprint_of_file(SettingsScope::Global)
                .unwrap()
                .as_deref(),
        );
        save_default(&manager, "permission_mode", json!("read-only"), token).unwrap();
        let raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["permissions"]["rules"][0]["decision"], "deny");
        assert_eq!(raw["permissions"]["mode"], "read-only");
    }
}
