mod common;

use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use serde_json::json;

#[tokio::test]
async fn toggle_roundtrip() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let baseline = json!({"settingsVersion": 1, "compaction":{"reserveTokens": 4200}});
        let host = common::runtime_host(common::RuntimeHostOptions {
            agent_settings: Some(baseline.clone()),
            ..Default::default()
        })
        .await;
        let path = std::path::Path::new(&host.agent_dir).join("settings.json");
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                ..Default::default()
            },
        );
        mode.test_dispatch_submit("/autocompact");
        assert!(mode.test_last_status_message().contains("auto-compact: on"));
        mode.test_dispatch_submit("/autocompact off");
        assert!(!mode.session().auto_compaction_enabled());
        let off =
            kiana_tui::text::strip_terminal_sequences(&mode.test_footer_render(80).join("\n"));
        assert!(!off.contains("(auto)"));
        let placeholder = format!("<cwd>{}", " ".repeat(host.cwd.len().saturating_sub(5)));
        let normalized = off
            .replace(&host.cwd, &placeholder)
            .lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n");
        insta::with_settings!({snapshot_path => "snapshots", prepend_module_to_snapshot => false}, {
            insta::assert_snapshot!("footer__no_auto", normalized);
        });
        let mut expected = baseline;
        expected["compaction"]["enabled"] = json!(false);
        assert_eq!(
            kiana_json::parse(&std::fs::read_to_string(&path).unwrap()).unwrap(),
            expected
        );
        let off_bytes = std::fs::read(&path).unwrap();
        mode.test_dispatch_submit("/autocompact bogus");
        assert_eq!(std::fs::read(&path).unwrap(), off_bytes);
        mode.test_dispatch_submit("/autocompact on");
        assert!(mode.session().auto_compaction_enabled());
        assert!(mode.test_footer_render(80).join("\n").contains("(auto)"));
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[tokio::test]
async fn corrupt_disk_preserves_runtime_and_file() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(Default::default()).await;
        let path = std::path::Path::new(&host.agent_dir).join("settings.json");
        let mut mode = InteractiveMode::new(host.runtime, InteractiveModeOptions::default());
        std::fs::write(&path, b"{").unwrap();
        mode.test_dispatch_submit("/autocompact off");
        assert!(mode.session().auto_compaction_enabled());
        assert_eq!(std::fs::read(path).unwrap(), b"{");
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn read_only_settings_are_preserved() {
    use std::os::unix::fs::PermissionsExt;
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(common::RuntimeHostOptions {
            agent_settings: Some(json!({"settingsVersion":1})),
            ..Default::default()
        })
        .await;
        let path = std::path::Path::new(&host.agent_dir).join("settings.json");
        let mut mode = InteractiveMode::new(host.runtime, InteractiveModeOptions::default());
        let before = std::fs::read(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
        mode.test_dispatch_submit("/autocompact off");
        assert!(mode.session().auto_compaction_enabled());
        assert_eq!(std::fs::read(path).unwrap(), before);
    })
    .await;
}
