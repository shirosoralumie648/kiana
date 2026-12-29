//! 把命令行参数、文件和管道输入拼成第一条消息。
use crate::cli::args::Args;
use crate::cli::file_processor::{ProcessFileOptions, process_file_arguments};
use crate::cli::initial_message::{
    InitialMessageInput, InitialMessageResult, build_initial_message,
};
use crate::cli::inline_references;
use crate::cli::setup::{CliExit, CliResult, Output};

pub(super) async fn prepare_initial_message(
    parsed: &mut Args,
    stdin_content: Option<String>,
    available_tools: Vec<String>,
    output: &Output,
) -> CliResult<InitialMessageResult> {
    let mut file_text = String::new();
    let mut file_images = Vec::new();
    if !parsed.file_args.is_empty() {
        let processed = process_file_arguments(
            &parsed.file_args,
            ProcessFileOptions {
                auto_resize_images: Some(false),
            },
        )
        .await?;
        file_text = processed.text;
        file_images = processed.images;
    }
    let inline = inline_references::expand(parsed.messages.get(..1).unwrap_or_default());
    if !inline.missing.is_empty() {
        output.write_line_stderr(&format!(
            "Note: 没找到 {}，已按原文发送。",
            inline.missing.join("、")
        ));
    }
    if !inline.skipped.is_empty() {
        output.write_line_stderr(&format!(
            "Note: 没附上 {}，已按原文发送。",
            inline.skipped.join("、")
        ));
    }
    file_text.push_str(&inline.text);
    file_images.extend(inline.images);
    let result = build_initial_message(
        parsed,
        InitialMessageInput {
            file_text: (!file_text.is_empty()).then_some(file_text),
            file_images: Some(file_images),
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

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_1X1: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5,
        1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    fn write_temp(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[tokio::test(flavor = "current_thread")]
    async fn prepare_initial_message_expands_inline_references_and_notes_missing_and_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let small = write_temp(dir.path(), "small.txt", b"hello\nworld\n");
        let subdir = dir.path().join("subdir");
        std::fs::create_dir_all(&subdir).unwrap();
        let missing = dir.path().join("missing.txt");

        let prompt = format!(
            "看 @{} @{} @{}",
            small.display(),
            missing.display(),
            subdir.display()
        );
        let mut parsed = Args {
            messages: vec![prompt.clone()],
            ..Default::default()
        };
        let output = Output::capture();

        let result = prepare_initial_message(&mut parsed, None, vec![], &output)
            .await
            .unwrap();

        let message = result.initial_message.unwrap();
        assert!(message.contains("hello\nworld\n"));
        assert!(message.contains(&format!("<file name=\"{}\"", small.display())));
        assert!(message.contains(&prompt));
        assert!(result.initial_images.is_none());
        let stderr = output.captured_stderr();
        assert!(stderr.contains(&format!(
            "Note: 没找到 @{}，已按原文发送。",
            missing.display()
        )));
        assert!(stderr.contains(&format!(
            "Note: 没附上 @{}（不是普通文件），已按原文发送。",
            subdir.display()
        )));
        assert!(parsed.messages.is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn prepare_initial_message_adds_inline_images_to_the_initial_images() {
        let dir = tempfile::tempdir().unwrap();
        let png = write_temp(dir.path(), "pic.png", PNG_1X1);
        let prompt = format!("看 @{}", png.display());
        let mut parsed = Args {
            messages: vec![prompt.clone()],
            ..Default::default()
        };
        let output = Output::capture();

        let result = prepare_initial_message(&mut parsed, None, vec![], &output)
            .await
            .unwrap();

        let images = result.initial_images.unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].mime_type, "image/png");
        let message = result.initial_message.unwrap();
        assert!(message.contains(&prompt));
        assert!(!message.contains("iVBOR"));
        assert!(output.captured_stderr().is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn prepare_initial_message_expands_only_the_first_positional_message() {
        let dir = tempfile::tempdir().unwrap();
        let first = write_temp(dir.path(), "first.txt", b"first content\n");
        let second = write_temp(dir.path(), "second.txt", b"second content\n");
        let mut parsed = Args {
            messages: vec![
                format!("看 @{}", first.display()),
                format!("看 @{}", second.display()),
            ],
            ..Default::default()
        };
        let output = Output::capture();

        let result = prepare_initial_message(&mut parsed, None, vec![], &output)
            .await
            .unwrap();

        let message = result.initial_message.unwrap();
        assert!(message.contains("first content"));
        assert!(!message.contains("second content"));
        assert_eq!(parsed.messages, vec![format!("看 @{}", second.display())]);
    }
}
