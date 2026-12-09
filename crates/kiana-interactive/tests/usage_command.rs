mod common;

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::Message;
use kiana_interactive::interactive_mode::commands::session::test_format_cost_lines;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

fn strip_ansi(text: &str) -> String {
    let mut result = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.next() == Some('[') {
            for parameter in chars.by_ref() {
                if ('@'..='~').contains(&parameter) {
                    break;
                }
            }
        } else {
            result.push(ch);
        }
    }
    result
}

#[tokio::test(flavor = "current_thread")]
async fn cost_command_uses_usage_summary() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(Default::default()).await;
        let session = host.runtime.session();
        session.with_session_manager_mut(|manager| {
            manager
                .append_message(common::user_msg("Price this turn"))
                .unwrap();
            let AgentMessage::Standard(Message::Assistant(mut reply)) =
                common::assistant_msg("Done")
            else {
                panic!("expected an assistant message");
            };
            reply.usage.input = 11;
            reply.usage.output = 2;
            reply.usage.total_tokens = 13;
            reply.usage.cost.total = 0.125;
            manager
                .append_message(AgentMessage::Standard(Message::Assistant(reply)))
                .unwrap();
        });
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                ..Default::default()
            },
        );

        let summary = mode.test_usage_summary();
        assert_eq!(summary.total_cost_usd, 0.125);
        assert_eq!(summary.total_tokens, 13);
        mode.test_dispatch_submit("/cost");
        let raw = mode.chat_render_raw();
        assert!(raw.contains('\x1b'));
        let actual: Vec<_> = strip_ansi(&raw)
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| line.strip_prefix(' ').unwrap_or(line).trim_end().to_owned())
            .collect();
        assert_eq!(actual, test_format_cost_lines(&summary));
        insta::assert_snapshot!("cost", actual.join("\n"));
    })
    .await;
}
