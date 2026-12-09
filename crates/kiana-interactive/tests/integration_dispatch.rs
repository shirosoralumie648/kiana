mod common;

use std::fs;

use kiana_ai::providers::faux::faux_assistant_message;
use kiana_config::settings::TuiMode;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

#[tokio::test]
async fn integration_output_stays_in_chat_and_commit_prompt_uses_normal_input() {
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(Default::default()).await;
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                tui_mode: Some(TuiMode::Regular),
                ..Default::default()
            },
        );

        mode.test_set_editor_text("/ide status");
        mode.test_dispatch_submit("/ide\tstatus");
        common::wait_until(|| mode.chat_render_text().contains("IDE: not connected")).await;
        assert_eq!(mode.test_editor_text(), "");

        mode.test_dispatch_submit("/worktree list");
        common::wait_until(|| mode.chat_render_text().contains("Not a git repository")).await;
        assert_eq!(mode.test_pending_user_input_count(), 0);
        assert_eq!(host.faux.state().call_count(), 0);

        let cwd = std::path::Path::new(&host.cwd);
        fs::create_dir_all(cwd.join(".git/objects")).unwrap();
        fs::create_dir_all(cwd.join(".git/refs")).unwrap();
        fs::write(cwd.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(cwd.join("change.txt"), "user change\n").unwrap();

        host.faux.set_responses(vec![
            faux_assistant_message("Commit prompt received", Default::default()).into(),
        ]);
        mode.test_dispatch_submit("/commit");
        let prompt = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            mode.test_get_user_input(),
        )
        .await
        .unwrap();
        assert!(prompt.starts_with("Create a Git commit for the requested changes."));
        assert!(prompt.contains("?? change.txt"));
        mode.session()
            .prompt(prompt, Default::default())
            .await
            .unwrap();
        assert_eq!(host.faux.state().call_count(), 1);
    })
    .await;
}
