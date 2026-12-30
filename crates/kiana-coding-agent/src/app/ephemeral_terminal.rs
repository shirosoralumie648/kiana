//! Terminal prompt loop for a RAM-only session.

use kiana_ai::types::ImageContent;
use kiana_server::print_mode::{
    MODELS_CONFIG_UNAVAILABLE_HELP, NO_MODELS_HELP, models_config_error_for_runtime,
};
use kiana_session::agent_session::{AgentSession, PromptOptions};
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::cli::initial_message::InitialMessageResult;
use crate::cli::setup::Output;

pub(super) async fn run(
    runtime: AgentSessionRuntime,
    initial: InitialMessageResult,
    messages: Vec<String>,
    output: &Output,
) -> i32 {
    let session = runtime.session();
    let config_error = models_config_error_for_runtime(session.model_runtime());
    let code = if kiana_session::readonly_commands::selected_model_id(&session).is_none() {
        if let Some(error) = &config_error {
            output.write_line_stderr(error);
            output.write_line_stderr(MODELS_CONFIG_UNAVAILABLE_HELP);
        } else {
            let hint = kiana_config::models::resolver::model_selection_hint(
                &runtime.session().model_runtime().get_available_snapshot(),
            );
            output.write_line_stderr(hint.as_deref().unwrap_or(NO_MODELS_HELP));
        }
        1
    } else {
        tokio::select! {
            code = prompt_loop(&session, initial, messages, output) => code,
            signal = tokio::signal::ctrl_c() => {
                if let Err(error) = signal {
                    output.write_line_stderr(&format!("Error: could not listen for Ctrl-C: {error}"));
                    1
                } else {
                    session.abort().await;
                    130
                }
            }
        }
    };
    runtime.dispose().await;
    code
}

async fn prompt_loop(
    session: &AgentSession,
    initial: InitialMessageResult,
    messages: Vec<String>,
    output: &Output,
) -> i32 {
    output.write_line_stdout("Temporary session. Use /exit to leave.");
    if let Some(message) = initial.initial_message {
        run_prompt(session, message, initial.initial_images, output).await;
    }
    for message in messages {
        run_prompt(session, message, None, output).await;
    }
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        output.write_stdout("> ");
        match lines.next_line().await {
            Ok(None) => return 0,
            Ok(Some(line)) if line.trim() == "/exit" => return 0,
            Ok(Some(line)) if line.trim().is_empty() => continue,
            Ok(Some(line)) => run_prompt(session, line, None, output).await,
            Err(error) => {
                output.write_line_stderr(&format!("Error: {error}"));
                return 1;
            }
        }
    }
}

async fn run_prompt(
    session: &AgentSession,
    message: String,
    images: Option<Vec<ImageContent>>,
    output: &Output,
) {
    let before = session.message_count();
    match session
        .prompt(
            message,
            PromptOptions {
                images,
                ..Default::default()
            },
        )
        .await
    {
        Ok(()) if session.message_count() > before => {
            if let Some(text) = session.get_last_assistant_text() {
                output.write_line_stdout(&text);
            }
        }
        Ok(()) => {}
        Err(error) => output.write_line_stderr(&format!(
            "Error: {}",
            kiana_server::print_mode::terminal_prompt_error(&error)
        )),
    }
}
