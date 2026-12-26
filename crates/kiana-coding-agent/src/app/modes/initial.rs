//! 把命令行参数、文件和管道输入拼成第一条消息。
use crate::cli::args::Args;
use crate::cli::file_processor::{ProcessFileOptions, process_file_arguments};
use crate::cli::initial_message::{
    InitialMessageInput, InitialMessageResult, build_initial_message,
};
use crate::cli::setup::{CliExit, CliResult, Output};

pub(super) async fn prepare_initial_message(
    parsed: &mut Args,
    stdin_content: Option<String>,
    available_tools: Vec<String>,
    output: &Output,
) -> CliResult<InitialMessageResult> {
    let (file_text, file_images) = if parsed.file_args.is_empty() {
        (None, None)
    } else {
        let processed = process_file_arguments(
            &parsed.file_args,
            ProcessFileOptions {
                auto_resize_images: Some(false),
            },
        )
        .await?;
        (Some(processed.text), Some(processed.images))
    };
    let result = build_initial_message(
        parsed,
        InitialMessageInput {
            file_text,
            file_images,
            stdin_content,
            available_tools,
            remote_workspace: parsed.remote.is_some(),
        },
    )
    .map_err(|error| {
        output.write_line_stderr(&format!("Error: {error}"));
        CliExit::new(1)
    })?;
    if let Some(path) = &result.external_stdin_file {
        output.write_line_stderr(&format!(
            "Note: only the first and last excerpts of piped stdin were included in the prompt; the complete input is saved at {} for the model to read with tools.",
            path.display()
        ));
    }
    Ok(result)
}
