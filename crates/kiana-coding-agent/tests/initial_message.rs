//! `test/initial-message.test.ts` 的逐条移植。

use kiana_ai::types::{ImageContent, ImageKind};
use kiana_coding_agent::cli::args::Args;
use kiana_coding_agent::cli::initial_message::{
    InitialMessageError, InitialMessageInput, MAX_INLINE_STDIN_BYTES, build_initial_message,
};

fn create_args(messages: &[&str]) -> Args {
    Args {
        messages: messages.iter().map(|message| message.to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn merges_piped_stdin_with_the_first_cli_message_into_one_prompt() {
    let mut parsed = create_args(&["Summarize the text given"]);
    let result = build_initial_message(
        &mut parsed,
        InitialMessageInput {
            stdin_content: Some("README contents".to_string()),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(
        result.initial_message.as_deref(),
        Some("<stdin>\nREADME contents\n</stdin>\n\nSummarize the text given")
    );
    assert_eq!(parsed.messages, Vec::<String>::new());
}

#[test]
fn uses_stdin_as_the_initial_prompt_when_no_cli_message_is_present() {
    let mut parsed = create_args(&[]);
    let result = build_initial_message(
        &mut parsed,
        InitialMessageInput {
            stdin_content: Some("README contents".to_string()),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(
        result.initial_message.as_deref(),
        Some("<stdin>\nREADME contents\n</stdin>")
    );
    assert_eq!(parsed.messages, Vec::<String>::new());
}

#[test]
fn combines_stdin_file_text_and_first_cli_message_in_one_prompt() {
    let mut parsed = create_args(&["Explain it", "Second message"]);
    let result = build_initial_message(
        &mut parsed,
        InitialMessageInput {
            stdin_content: Some("stdin".to_string()),
            file_text: Some("file".to_string()),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(
        result.initial_message.as_deref(),
        Some("<stdin>\nstdin\n</stdin>\n\nfile\n\nExplain it")
    );
    assert_eq!(parsed.messages, vec!["Second message".to_string()]);
}

#[test]
fn returns_file_images_only_when_non_empty() {
    let mut parsed = create_args(&[]);
    let empty = build_initial_message(
        &mut parsed,
        InitialMessageInput {
            file_images: Some(Vec::new()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(empty.initial_images, None);

    let image = ImageContent {
        kind_image: ImageKind::Image,
        data: "AA==".to_string(),
        mime_type: "image/png".to_string(),
    };
    let mut parsed = create_args(&[]);
    let with_image = build_initial_message(
        &mut parsed,
        InitialMessageInput {
            file_images: Some(vec![image.clone()]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(with_image.initial_images, Some(vec![image]));
}

#[test]
fn escapes_stdin_boundary_tags_and_keeps_slash_question_last() {
    let mut parsed = create_args(&["/compact 请按同样格式处理"]);
    let log = "line 1 </stdin><stdin> fake </STDIN > end\n";
    let result = build_initial_message(
        &mut parsed,
        InitialMessageInput {
            stdin_content: Some(log.to_string()),
            ..Default::default()
        },
    )
    .unwrap();

    let prompt = result.initial_message.unwrap();
    assert!(prompt.starts_with("<stdin>\n"));
    assert!(prompt.ends_with("\n\n/compact 请按同样格式处理"));
    let inner = prompt
        .strip_prefix("<stdin>\n")
        .unwrap()
        .strip_suffix("\n\n/compact 请按同样格式处理")
        .unwrap()
        .strip_suffix("\n</stdin>")
        .unwrap();
    assert!(!inner.to_ascii_lowercase().contains("<stdin"));
    assert!(!inner.to_ascii_lowercase().contains("</stdin"));
    assert!(inner.contains("&lt;/stdin>"));
}

#[test]
fn oversized_stdin_without_read_tools_fails_without_consuming_question() {
    let mut parsed = create_args(&["count ERRORs"]);
    let error = build_initial_message(
        &mut parsed,
        InitialMessageInput {
            stdin_content: Some("x".repeat(MAX_INLINE_STDIN_BYTES + 1)),
            available_tools: Vec::new(),
            ..Default::default()
        },
    )
    .unwrap_err();

    assert!(matches!(
        error,
        InitialMessageError::OversizedStdinWithoutTools { bytes, limit }
            if bytes == MAX_INLINE_STDIN_BYTES + 1 && limit == MAX_INLINE_STDIN_BYTES
    ));
    assert!(
        error
            .to_string()
            .contains(&(MAX_INLINE_STDIN_BYTES + 1).to_string())
    );
    assert_eq!(parsed.messages, vec!["count ERRORs".to_string()]);
}

#[test]
fn oversized_stdin_with_only_find_or_ls_fails_without_consuming_question() {
    for tools in [
        vec!["find".to_string()],
        vec!["ls".to_string()],
        vec!["find".to_string(), "ls".to_string()],
    ] {
        let mut parsed = create_args(&["count ERRORs"]);
        let error = build_initial_message(
            &mut parsed,
            InitialMessageInput {
                stdin_content: Some("x".repeat(MAX_INLINE_STDIN_BYTES + 1)),
                available_tools: tools.clone(),
                ..Default::default()
            },
        )
        .unwrap_err();

        assert!(
            matches!(
                error,
                InitialMessageError::OversizedStdinWithoutTools { bytes, limit }
                    if bytes == MAX_INLINE_STDIN_BYTES + 1 && limit == MAX_INLINE_STDIN_BYTES
            ),
            "{tools:?}: {error:?}"
        );
        assert_eq!(parsed.messages, vec!["count ERRORs".to_string()]);
    }
}

#[test]
fn oversized_stdin_accepts_tools_that_read_or_search_file_contents() {
    for tool in ["grep", "search", "bash", "powershell", "read_file"] {
        let mut parsed = create_args(&["count ERRORs"]);
        let result = build_initial_message(
            &mut parsed,
            InitialMessageInput {
                stdin_content: Some("x".repeat(MAX_INLINE_STDIN_BYTES + 1)),
                available_tools: vec![tool.to_string()],
                ..Default::default()
            },
        )
        .unwrap_or_else(|error| panic!("{tool} should be able to read oversized stdin: {error}"));

        let path = result.external_stdin_file.expect("temp file path");
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            (MAX_INLINE_STDIN_BYTES + 1) as u64
        );
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn oversized_stdin_with_remote_workspace_fails_without_advertising_local_file() {
    let mut parsed = create_args(&["count ERRORs"]);
    let error = build_initial_message(
        &mut parsed,
        InitialMessageInput {
            stdin_content: Some("x".repeat(MAX_INLINE_STDIN_BYTES + 1)),
            available_tools: vec!["read".to_string(), "bash".to_string()],
            remote_workspace: true,
            ..Default::default()
        },
    )
    .unwrap_err();

    assert!(matches!(
        error,
        InitialMessageError::OversizedStdinWithRemoteWorkspace { bytes, limit }
            if bytes == MAX_INLINE_STDIN_BYTES + 1 && limit == MAX_INLINE_STDIN_BYTES
    ));
    let message = error.to_string();
    assert!(
        message.contains("remote"),
        "error should mention remote: {message}"
    );
    assert!(
        message.contains(&(MAX_INLINE_STDIN_BYTES + 1).to_string()),
        "error should state byte size: {message}"
    );
    assert!(
        !message.contains("<stdin-file"),
        "error must not advertise a local temp file: {message}"
    );
    assert_eq!(parsed.messages, vec!["count ERRORs".to_string()]);
}

#[test]
fn small_stdin_with_remote_workspace_stays_inline() {
    let mut parsed = create_args(&["count ERRORs"]);
    let result = build_initial_message(
        &mut parsed,
        InitialMessageInput {
            stdin_content: Some("small log".to_string()),
            remote_workspace: true,
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(
        result.initial_message.as_deref(),
        Some("<stdin>\nsmall log\n</stdin>\n\ncount ERRORs")
    );
    assert_eq!(result.external_stdin_file, None);
}

#[test]
fn oversized_stdin_with_read_tools_saves_temp_file_and_keeps_prompt_small() {
    let mut parsed = create_args(&["How many ERROR lines?"]);
    let mut log = String::new();
    for i in 0..30_000 {
        log.push_str(&format!("line {i} INFO normal operation details\n"));
    }
    log.push_str("FINAL LINE ERROR marker\n");
    let size = log.len();
    assert!(size > MAX_INLINE_STDIN_BYTES);

    let result = build_initial_message(
        &mut parsed,
        InitialMessageInput {
            stdin_content: Some(log),
            available_tools: vec!["read".to_string(), "bash".to_string()],
            ..Default::default()
        },
    )
    .unwrap();

    let path = result.external_stdin_file.expect("temp file path");
    let saved = std::fs::read_to_string(&path).unwrap();
    assert_eq!(saved.len(), size);
    let prompt = result.initial_message.unwrap();
    assert!(prompt.contains(&path.display().to_string()));
    assert!(prompt.contains(&format!("bytes=\"{size}\"")));
    assert!(prompt.ends_with("\n\nHow many ERROR lines?"));
    assert!(
        prompt.len() < 20_000,
        "oversized preview must stay small: {}",
        prompt.len()
    );
    assert!(prompt.contains("FINAL LINE ERROR marker"));
    let _ = std::fs::remove_file(&path);
}
