use kiana_config::cloud_sync::{
    ConfigLayer, DeviceSyncConfig, SharingScope, TelemetryPipeline, TelemetryPrivacyTier,
    classify_setting_key, is_pipeline_enabled,
};

#[test]
fn telemetry_admission_matches_every_tier_and_pipeline() {
    use TelemetryPipeline::{AgentAudit, CrashDiagnostics, ProductMetrics, UsageBilling};
    use TelemetryPrivacyTier::{Diagnostics, Essential, Full, Off};

    let pipelines = [ProductMetrics, CrashDiagnostics, UsageBilling, AgentAudit];
    for (tier, expected) in [
        (Off, [false, false, false, false]),
        (Essential, [false, true, true, false]),
        (Diagnostics, [true, true, true, false]),
        (Full, [true, true, true, true]),
    ] {
        for (pipeline, enabled) in pipelines.into_iter().zip(expected) {
            assert_eq!(
                is_pipeline_enabled(tier, pipeline),
                enabled,
                "{tier:?}/{pipeline:?}"
            );
        }
    }
    assert_eq!(TelemetryPrivacyTier::default(), Essential);
}

#[test]
fn configuration_classification_only_allows_known_portable_fields() {
    for key in [
        "model",
        "modelPreference",
        "defaultModel",
        "defaultProvider",
        "defaultThinkingLevel",
        "enabledModels",
        "theme",
        "colorScheme",
        "fontSize",
        "ui.locale",
        "keybindings",
        "shortcuts",
        "keyboardShortcuts",
        "markdown.mermaid",
        "prompt",
        "generalPrompt",
        "systemPrompt",
        "appendSystemPrompt",
    ] {
        assert_eq!(
            classify_setting_key(key),
            ConfigLayer::PortableProfile,
            "{key}"
        );
    }

    for key in [
        "sessionDir",
        "extensions",
        "themes",
        "prompts",
        "sandbox",
        "sandbox.filesystem.writableRoots",
        "ssh.configPath",
        "httpProxy",
        "http.proxy",
        "http.caFile",
        "http.clientCert",
        "http.clientKey",
        "shellPath",
        "tools.bash.binaryPath",
        "externalEditor",
        "defaultProjectTrust",
        "projectTrust.allowedProjects",
        "hookTrust",
        "credentials",
        "profiles.local.theme",
        "theme.path",
        "theme/absolute/path",
        "/home/user/.kiana/theme.json",
        r"C:\Users\user\theme.json",
        "theme ",
        "markdown",
        "markdown\\.mermaid",
        "prompt.path",
        "systemPrompt.file",
        "keybindings.shellPath",
        "futureUnknownSetting",
        "",
    ] {
        assert_eq!(
            classify_setting_key(key),
            ConfigLayer::MachineLocal,
            "{key}"
        );
    }
}

#[test]
fn private_account_sync_requires_opt_in_and_machine_local_keys_cannot_sync() {
    let default = DeviceSyncConfig::default();
    assert_eq!(
        default.telemetry_privacy_tier,
        TelemetryPrivacyTier::Essential
    );
    assert_eq!(default.sharing_scope, SharingScope::PrivateDevice);

    for (sharing_scope, allowed) in [
        (SharingScope::PrivateDevice, false),
        (SharingScope::AccountSync, true),
        (SharingScope::TeamShared, false),
        (SharingScope::EphemeralOnly, false),
    ] {
        let config = DeviceSyncConfig {
            sharing_scope,
            ..default
        };
        assert_eq!(config.can_sync_setting_key("theme"), allowed);
        assert!(!config.can_sync_setting_key("shellPath"));
        assert!(!config.can_sync_setting_key("projectTrust.allowedProjects"));
    }
}

#[test]
fn device_policy_round_trips_through_canonical_kiana_json() {
    let default = DeviceSyncConfig::default();
    let default_json = r#"{"telemetryPrivacyTier":"essential","sharingScope":"private_device"}"#;
    assert_eq!(default.to_json().unwrap(), default_json);
    assert_eq!(DeviceSyncConfig::from_json(default_json).unwrap(), default);
    assert_eq!(DeviceSyncConfig::from_json("{}").unwrap(), default);

    let opted_in = DeviceSyncConfig {
        telemetry_privacy_tier: TelemetryPrivacyTier::Diagnostics,
        sharing_scope: SharingScope::AccountSync,
    };
    let input = r#"{ "sharingScope": "account_sync", "telemetryPrivacyTier": "diagnostics" }"#;
    let canonical = r#"{"telemetryPrivacyTier":"diagnostics","sharingScope":"account_sync"}"#;
    assert_eq!(DeviceSyncConfig::from_json(input).unwrap(), opted_in);
    assert_eq!(opted_in.to_json().unwrap(), canonical);
    assert_eq!(DeviceSyncConfig::from_json(canonical).unwrap(), opted_in);

    let partial = DeviceSyncConfig::from_json(r#"{"telemetryPrivacyTier":"off"}"#).unwrap();
    assert_eq!(partial.telemetry_privacy_tier, TelemetryPrivacyTier::Off);
    assert_eq!(partial.sharing_scope, SharingScope::PrivateDevice);
}

#[test]
fn invalid_device_policies_are_rejected() {
    for json in [
        "{",
        "null",
        r#"["full","team_shared"]"#,
        r#"{"sharingScope":"public"}"#,
        r#"{"sharingScope":null}"#,
        r#"{"telemetryPrivacyTier":"unknown","sharingScope":"account_sync"}"#,
        r#"{"sharingScope":"team_shared","unknownField":true}"#,
    ] {
        assert!(DeviceSyncConfig::from_json(json).is_err(), "{json}");
    }
}
