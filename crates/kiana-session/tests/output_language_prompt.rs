//! Output language overrides and settings are reflected in the dynamic system prompt.

use crate::common;

use common::*;

#[tokio::test]
async fn chinese_output_language_is_in_the_system_prompt() {
    run(async {
        let harness = create_harness(HarnessOptions {
            output_language: Some("zh".to_string()),
            ..Default::default()
        })
        .await;
        let prompt = harness.session.system_prompt();
        assert!(
            prompt.contains("Always respond in Chinese (简体中文)"),
            "prompt: {prompt}"
        );
        assert!(prompt.contains("<output_language>"), "prompt: {prompt}");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn english_output_language_is_locked() {
    run(async {
        let harness = create_harness(HarnessOptions {
            output_language: Some("en".to_string()),
            ..Default::default()
        })
        .await;
        let prompt = harness.session.system_prompt();
        assert!(
            prompt.contains("Always respond in English"),
            "prompt: {prompt}"
        );
        assert!(prompt.contains("<output_language>"), "prompt: {prompt}");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn output_language_setting_is_used() {
    run(async {
        let settings: kiana_config::settings::Settings =
            serde_json::from_value(serde_json::json!({"ui": {"outputLanguage": "zh"}}))
                .expect("settings");
        let harness = create_harness(HarnessOptions {
            settings: Some(settings),
            ..Default::default()
        })
        .await;
        let prompt = harness.session.system_prompt();
        assert!(
            prompt.contains("Always respond in Chinese (简体中文)"),
            "prompt: {prompt}"
        );
        harness.cleanup();
    })
    .await;
}
