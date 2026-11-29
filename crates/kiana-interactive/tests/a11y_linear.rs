use kiana_interactive::workbench::operations;

use kiana_config::settings::{Settings, SettingsManager};
use operations::{
    a11y::{A11yRenderer, WorkbenchRegions},
    i18n::Locale,
};

#[test]
fn linear_reading_order_is_stable() {
    let renderer = A11yRenderer {
        linear_mode: true,
        no_color: true,
    };
    let regions = WorkbenchRegions {
        notifications: &["Work needs attention"],
        footer: &["Read-only"],
        main_content: &["Work w1\u{202e}\x1b]0;untrusted\x07", "Receipt: Partial"],
        dialog: &["Approval pending"],
        composer: &["> /work approvals"],
    };
    let linear = renderer.render(Locale::En, &regions);
    assert!(linear.find("Notifications").unwrap() < linear.find("Footer").unwrap());
    assert!(!linear.contains("untrusted"));
    assert!(!linear.contains('\u{202e}'));
    assert!(!renderer.allows_alternate_screen());
    insta::assert_snapshot!("reading_order", linear);
}

#[test]
fn configured_linear_mode_and_visible_focus() {
    let settings: Settings =
        serde_json::from_value(serde_json::json!({"accessibility":{"linearMode":true}})).unwrap();
    let manager = SettingsManager::in_memory(settings);
    let renderer = A11yRenderer::from_settings(&manager);
    assert!(
        manager
            .get_accessibility_settings_with_env(None)
            .linear_mode
    );
    assert!(
        manager
            .get_accessibility_settings_with_env(Some("1"))
            .linear_mode
    );
    assert!(
        !manager
            .get_accessibility_settings_with_env(Some("0"))
            .linear_mode
    );
    assert_eq!(
        renderer.selected(Locale::En, "Work one\x1b[31m"),
        "> Work one"
    );
}
