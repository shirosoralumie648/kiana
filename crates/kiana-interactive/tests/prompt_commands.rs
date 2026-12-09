mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use kiana_ai::providers::faux::FauxResponseStep;
use kiana_ai::types::{Message, UserContent, UserContentBlock};
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

fn clean_status(cwd: &Path) {
    let output = std::process::Command::new("git")
        .args(["--no-optional-locks", "status", "--porcelain"])
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
}

async fn captured_prompt(command: &str, existing: bool) -> String {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let repo = tempfile::tempdir().unwrap();
        let git = repo.path().join(".git");
        for subdir in ["objects", "refs", "info"] {
            std::fs::create_dir_all(git.join(subdir)).unwrap();
        }
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        if existing {
            std::fs::write(git.join("info/exclude"), "/AGENTS.md\n").unwrap();
            std::fs::write(repo.path().join("AGENTS.md"), "# Existing guidance\n").unwrap();
        }
        clean_status(repo.path());
        let host = common::runtime_host(common::RuntimeHostOptions {
            cwd: Some(repo.path().to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await;
        let request = Arc::new(Mutex::new(None));
        let capture = Arc::clone(&request);
        host.set_responses(vec![FauxResponseStep::factory(move |input| {
            let capture = Arc::clone(&capture);
            async move {
                let context = input.context.as_context();
                let user = context
                    .messages
                    .iter()
                    .rev()
                    .find_map(|message| match message {
                        Message::User(user) => Some(&user.content),
                        _ => None,
                    })
                    .unwrap();
                let prompt = match user {
                    UserContent::Text(text) => text.clone(),
                    UserContent::Blocks(blocks) => blocks
                        .iter()
                        .filter_map(|block| match block {
                            UserContentBlock::Text(text) => Some(text.text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                };
                *capture.lock().unwrap() = Some(prompt);
                let kiana_agent_core::types::AgentMessage::Standard(Message::Assistant(reply)) =
                    common::assistant_msg("OK")
                else {
                    unreachable!()
                };
                Ok(reply)
            }
        })]);
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                ..Default::default()
            },
        );
        mode.test_dispatch_submit(command);
        let (text, images) = mode.test_get_user_input_with_images().await;
        assert!(images.is_empty());
        mode.session()
            .prompt(text, Default::default())
            .await
            .unwrap();
        assert_eq!(host.faux.state().call_count(), 1);
        clean_status(repo.path());
        if existing {
            assert_eq!(
                std::fs::read_to_string(repo.path().join("AGENTS.md")).unwrap(),
                "# Existing guidance\n"
            );
        }
        let prompt = request.lock().unwrap().take().unwrap();
        assert!(!prompt.contains("$ARGUMENTS"));
        assert!(!prompt.contains("create CLAUDE.md"));
        prompt
    })
    .await
}

#[tokio::test]
async fn init_prompt_shape() {
    let prompt = captured_prompt("/init", false).await;
    assert!(prompt.contains("AGENTS.md") && prompt.contains("AGENTS.override.md"));
    insta::assert_snapshot!(prompt);
}

#[tokio::test]
async fn init_prompt_existing_file() {
    let prompt = captured_prompt("/init", true).await;
    assert!(prompt.contains("improve the existing AGENTS.md"));
    insta::assert_snapshot!(prompt);
}

#[tokio::test]
async fn init_prompt_arguments() {
    let prompt = captured_prompt("/init 关注测试", false).await;
    assert!(prompt.contains("关注测试"));
    insta::assert_snapshot!(prompt);
}

#[tokio::test]
async fn review_prompt_shape() {
    let prompt = captured_prompt("/review 123", false).await;
    for expected in ["gh pr view 123", "gh pr diff 123", "git diff"] {
        assert!(prompt.contains(expected));
    }
    insta::assert_snapshot!(prompt);
}

#[tokio::test]
async fn review_prompt_no_args() {
    let prompt = captured_prompt("/review", false).await;
    assert!(prompt.contains("gh pr list") && prompt.contains("git diff"));
    insta::assert_snapshot!(prompt);
}
