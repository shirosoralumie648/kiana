mod common;

use std::path::Path;

use kiana_config::trust::manager::ProjectTrustStore;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_tui::text::strip_terminal_sequences;
use serde_json::json;

fn footer(mode: &InteractiveMode, cwd: &str) -> String {
    // Preserve right-edge alignment regardless of host TMPDIR length.
    let placeholder = format!("<cwd>{}", " ".repeat(cwd.len().saturating_sub(5)));
    strip_terminal_sequences(&mode.test_footer_render(100).join("\n"))
        .replace(cwd, &placeholder)
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn items_render_in_order() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(common::RuntimeHostOptions {
            agent_settings: Some(json!({"statusLine":{"type":"items","items":["context-used","model","git-branch","ops"],"includeOps":true},"updates":{"check":false},"telemetry":{"enabled":false}})),
            ..Default::default()
        }).await;
        let mode = InteractiveMode::new(host.runtime, InteractiveModeOptions::default());
        let text = footer(&mode, &host.cwd);
        assert!(text.lines().last().unwrap().contains("faux-1 · Updates"));
        insta::assert_snapshot!("items", text);
    }).await;
}

#[tokio::test]
async fn terminal_title_template() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(common::RuntimeHostOptions {
            agent_settings: Some(json!({"terminalTitle":{"template":"{app} · {model} · {cwd}"}})),
            ..Default::default()
        })
        .await;
        let terminal = common::TestTerminal::new();
        let output = terminal.output_handle();
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(terminal)),
                ..Default::default()
            },
        );
        mode.test_update_terminal_title();
        assert!(
            output
                .borrow()
                .contains(&format!("Kiana · faux-1 · {}\x07", host.cwd))
        );
    })
    .await;
}

#[tokio::test]
async fn default_footer_and_legacy_title() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(Default::default()).await;
        let terminal = common::TestTerminal::new();
        let output = terminal.output_handle();
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(terminal)),
                ..Default::default()
            },
        );
        insta::assert_snapshot!("none", footer(&mode, &host.cwd));
        mode.test_update_terminal_title();
        let basename = Path::new(&host.cwd).file_name().unwrap().to_string_lossy();
        assert!(output.borrow().contains(&format!("Kiana - {basename}\x07")));
    })
    .await;
}

#[cfg(unix)]
async fn command_fixture(
    trusted: bool,
    include_ops: bool,
) -> (InteractiveMode, String, tempfile::TempDir) {
    kiana_tui::theme::init_theme(Some("dark"), false);
    let host = common::runtime_host(common::RuntimeHostOptions {
        agent_settings: Some(json!({"statusLine":{
            "type":"command","command":"exec sh status.sh","timeoutMs":400,"refreshIntervalMs":100,
            "includeOps": include_ops
        }})),
        ..Default::default()
    })
    .await;
    if trusted {
        ProjectTrustStore::new(&host.agent_dir)
            .set(&host.cwd, Some(true))
            .unwrap();
    }
    write_script(
        &host.cwd,
        "cat > status-input.json\nprintf '\\nframe one\\n\\nframe two\\nframe three\\nframe four\\n'",
    );
    let mode = InteractiveMode::new(host.runtime, InteractiveModeOptions::default());
    (mode, host.cwd, host.temp_dir)
}

#[cfg(unix)]
fn write_script(cwd: &str, text: &str) {
    std::fs::write(Path::new(cwd).join("status.sh"), text).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn command_stdin_json() {
    common::run_local(async {
        for include_ops in [false, true] {
            let (mut mode, cwd, _temp) = command_fixture(true, include_ops).await;
            mode.test_status_line_refresh();
            common::wait_until(|| footer(&mode, &cwd).contains("frame three")).await;
            let input = std::fs::read_to_string(Path::new(&cwd).join("status-input.json")).unwrap();
            let input = kiana_json::parse(&input).unwrap();
            let mut keys = vec![
                "model",
                "provider",
                "cwd",
                "sessionId",
                "contextUsedPercent",
            ];
            if include_ops {
                keys.push("ops");
            }
            assert_eq!(
                input
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                keys
            );
            assert_eq!(input["model"], "faux-1");
            assert_eq!(input["sessionId"], mode.session().session_id());
            assert_eq!(input["cwd"], cwd);
            let text = footer(&mode, &cwd);
            assert!(!text.contains("frame four"));
            if !include_ops {
                insta::assert_snapshot!("command", text);
            }
        }
    })
    .await;
}

#[cfg(unix)]
async fn assert_last_frame(after: &str) {
    common::run_local(async {
        let (mut mode, cwd, _temp) = command_fixture(true, false).await;
        mode.test_status_line_refresh();
        common::wait_until(|| footer(&mode, &cwd).contains("frame three")).await;
        let before = footer(&mode, &cwd);
        write_script(&cwd, after);
        tokio::time::sleep(std::time::Duration::from_millis(110)).await;
        mode.test_status_line_refresh();
        tokio::time::sleep(std::time::Duration::from_millis(550)).await;
        assert!(Path::new(&cwd).join("started").exists());
        assert!(!Path::new(&cwd).join("finished").exists());
        assert_eq!(footer(&mode, &cwd), before);
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn command_timeout_keeps_last_frame() {
    assert_last_frame("touch started; sleep 1.0; touch finished").await;
}

#[cfg(unix)]
#[tokio::test]
async fn command_failure_keeps_last_frame() {
    assert_last_frame("touch started; echo failed; exit 1").await;
}

#[cfg(unix)]
#[tokio::test]
async fn untrusted_workspace_does_not_execute() {
    common::run_local(async {
        let (mut mode, cwd, _temp) = command_fixture(false, false).await;
        mode.test_status_line_refresh();
        common::wait_until(|| mode.chat_render_text().contains("untrusted workspace")).await;
        for _ in 0..3 {
            tokio::time::sleep(std::time::Duration::from_millis(110)).await;
            mode.test_status_line_refresh();
        }
        assert_eq!(
            mode.chat_render_text()
                .matches("untrusted workspace")
                .count(),
            1
        );
        assert!(!Path::new(&cwd).join("status-input.json").exists());
    })
    .await;
}
