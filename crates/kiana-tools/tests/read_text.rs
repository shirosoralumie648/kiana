use crate::file_tools_test_support;

use std::cell::RefCell;
use std::fs;
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;

use file_tools_test_support::{TestContext, execute, image_blocks, text_output};
use kiana_agent_core::AgentToolResult;
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_tools::read::{
    FILE_UNCHANGED_STUB, PriorReadStatus, ReadStateRegistry, ReadTextSettings, ReadToolOptions,
    create_read_tool_definition,
};
use kiana_tools::truncate::{DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES};
use serde_json::{Value, json};
use tempfile::TempDir;

fn definition(temp: &TempDir, text: ReadTextSettings) -> ToolDefinition {
    create_read_tool_definition(
        temp.path().to_string_lossy(),
        Some(ReadToolOptions {
            text,
            ..ReadToolOptions::default()
        }),
    )
}

fn settings(raw: Value) -> ReadTextSettings {
    ReadTextSettings::from_json(&raw, |diagnostic| panic!("{diagnostic}"))
}

async fn read(tool: &ToolDefinition, temp: &TempDir, params: Value) -> AgentToolResult {
    execute(tool, params, &TestContext::new(temp.path()))
        .await
        .expect("read result")
}

fn assert_failure(result: &AgentToolResult) -> String {
    assert_eq!(result.is_error, Some(true));
    assert_eq!(result.structured_content, Some(Value::Null));
    let wire = serde_json::to_value(result).unwrap();
    assert_eq!(wire.get("structuredContent"), Some(&Value::Null));
    assert_eq!(wire["isError"], true);
    assert_eq!(result.content.len(), 1);
    let message = text_output(result);
    assert!(!message.contains('\u{fffd}'));
    message
}

#[tokio::test]
async fn read_line_numbers() {
    let temp = TempDir::new().unwrap();
    let source = "alpha\nbeta\ngamma\n";
    fs::write(temp.path().join("lines.txt"), source).unwrap();
    let numbered = definition(&temp, ReadTextSettings::default());
    let plain = definition(&temp, settings(json!({"lineNumbers": false})));
    let legacy = create_read_tool_definition(temp.path().to_string_lossy(), None);
    assert!(numbered.description.contains("after the first TAB"));
    assert!(!plain.description.contains("row number"));
    assert_eq!(plain.description, legacy.description);
    let params = json!({"path": "lines.txt"});

    let all = read(&numbered, &temp, params.clone()).await;
    assert_eq!(text_output(&all), "1\talpha\n2\tbeta\n3\tgamma");
    insta::assert_snapshot!("read_line_numbers", text_output(&all));
    let status = ReadStateRegistry::global().check_prior_read(&temp.path().join("lines.txt"));
    assert!(matches!(status, PriorReadStatus::Fresh(record) if record.covers_all_lines()));
    assert_eq!(
        text_output(&read(&plain, &temp, params.clone()).await).as_bytes(),
        source.as_bytes()
    );

    let range = json!({"path": "lines.txt", "offset": 2, "limit": 1});
    let one = read(&numbered, &temp, range.clone()).await;
    assert_eq!(text_output(&one), "2\tbeta");
    assert_eq!(one.structured_content, Some(json!("2\tbeta")));
    assert_eq!(
        text_output(&read(&plain, &temp, range.clone()).await).as_bytes(),
        text_output(&read(&legacy, &temp, range).await).as_bytes()
    );
}

#[test]
fn read_description_uses_the_selected_text_limits() {
    let temp = TempDir::new().unwrap();
    let default = definition(&temp, ReadTextSettings::default());
    assert!(default.description.contains(&format!(
        "{DEFAULT_MAX_LINES} lines or {}KB",
        DEFAULT_MAX_BYTES / 1024
    )));
    for numbers in [false, true] {
        let options = settings(json!({"lineNumbers": numbers, "maxOutputBytes": 8192}));
        let tool = definition(&temp, options);
        assert!(tool.description.contains("2000 lines or 8192 bytes"));
        assert!(!tool.description.contains("50KB"));
        assert_eq!(tool.description.contains("after the first TAB"), numbers);
    }
    let token_limited = definition(&temp, settings(json!({"maxOutputTokens": 2})));
    assert!(token_limited.description.contains("2000 lines or 8 bytes"));
    assert!(!token_limited.description.contains("50KB"));
}

#[tokio::test]
async fn read_line_limit_page_reports_total_and_next_offset() {
    let temp = TempDir::new().unwrap();
    let source = (1..=2001)
        .map(|line| format!("line {line:04}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(temp.path().join("many.txt"), &source).unwrap();
    let tool = definition(&temp, ReadTextSettings::default());
    let first = text_output(&read(&tool, &temp, json!({"path": "many.txt"})).await);
    assert!(first.starts_with("1\tline 0001"));
    assert!(
        first.ends_with("\n\n[Showing lines 1-2000 of 2001. Use offset=2001 to continue.]"),
        "{first}"
    );
    let last = text_output(&read(&tool, &temp, json!({"path": "many.txt", "offset": 2001})).await);
    assert_eq!(last, "2001\tline 2001");
}

#[tokio::test]
async fn read_unchanged_stub() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("repeat.txt");
    let state = Arc::new(ReadStateRegistry::new());
    let tool = create_read_tool_definition(
        temp.path().to_string_lossy(),
        Some(ReadToolOptions {
            text: ReadTextSettings::default(),
            read_state: Some(Arc::clone(&state)),
            ..ReadToolOptions::default()
        }),
    );
    let source = "one\ntwo\nthree";
    let original = "1\tone\n2\ttwo\n3\tthree";
    let params = json!({"path": "repeat.txt"});
    fs::write(&path, source).unwrap();
    assert_eq!(
        text_output(&read(&tool, &temp, params.clone()).await),
        original
    );
    let repeat = read(&tool, &temp, json!({"path": "./repeat.txt"})).await;
    assert_eq!(repeat.content.len(), 1);
    assert_eq!(text_output(&repeat), FILE_UNCHANGED_STUB);
    assert_eq!(repeat.structured_content, Some(json!(FILE_UNCHANGED_STUB)));

    let mtime =
        fs::metadata(&path).unwrap().modified().unwrap() - std::time::Duration::from_secs(60);
    let set_mtime = || {
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(mtime))
            .unwrap();
    };
    set_mtime();
    assert_eq!(
        text_output(&read(&tool, &temp, params.clone()).await),
        original
    );
    assert_eq!(
        text_output(&read(&tool, &temp, params.clone()).await),
        FILE_UNCHANGED_STUB
    );

    // Preserve both size and mtime to exercise the content hash.
    let new_source = "six\ntwo\nthree";
    let updated = "1\tsix\n2\ttwo\n3\tthree";
    fs::write(&path, new_source).unwrap();
    set_mtime();
    assert_eq!(
        text_output(&read(&tool, &temp, params.clone()).await),
        updated
    );

    for (offset, limit, expected) in [
        (1, 1, "1\tsix"),
        (2, 1, "2\ttwo"),
        (2, 2, "2\ttwo\n3\tthree"),
    ] {
        let range = json!({"path": "repeat.txt", "offset": offset, "limit": limit});
        assert_eq!(
            text_output(&read(&tool, &temp, range.clone()).await),
            expected
        );
        assert_eq!(
            text_output(&read(&tool, &temp, range).await),
            FILE_UNCHANGED_STUB
        );
    }
    assert_eq!(
        text_output(&read(&tool, &temp, params.clone()).await),
        updated
    );
    state.clear();
    assert_eq!(
        text_output(&read(&tool, &temp, params.clone()).await),
        updated
    );

    let disabled = definition(&temp, settings(json!({"unchangedStub": false})));
    for _ in 0..2 {
        assert_eq!(
            text_output(&read(&disabled, &temp, params.clone()).await),
            updated
        );
    }
}

#[tokio::test]
async fn read_size_limits() {
    let temp = TempDir::new().unwrap();
    let tool = definition(&temp, ReadTextSettings::default());
    let path = temp.path().join("size.txt");
    let range = json!({"path": "size.txt", "offset": 2, "limit": 1});
    let prefix = "first\nvisible\n";
    let exact = format!("{prefix}{}", "x".repeat(262_144 - prefix.len()));
    fs::write(&path, &exact).unwrap();
    let result = read(&tool, &temp, range.clone()).await;
    assert_eq!(result.is_error, None);
    assert_eq!(text_output(&result), "2\tvisible");
    fs::write(&path, format!("{exact}x")).unwrap();
    let page = read(&tool, &temp, range).await;
    assert_eq!(page.is_error, None);
    assert_eq!(text_output(&page), "2\tvisible");
    let head = read(&tool, &temp, json!({"path": "size.txt"})).await;
    assert_eq!(head.is_error, None);
    assert!(text_output(&head).starts_with("1\tfirst\n2\tvisible"));
    assert!(text_output(&head).len() <= 51_200);
    assert_eq!(head.details["truncation"]["truncatedBy"], "bytes");

    // 341 CJK code points fit in 1024 bytes. The next one must stay intact.
    fs::write(&path, "中".repeat(400)).unwrap();
    let bytes = definition(
        &temp,
        settings(json!({"lineNumbers": false, "maxOutputBytes": 1024})),
    );
    let result = read(&bytes, &temp, json!({"path": "size.txt"})).await;
    assert_eq!(result.is_error, None);
    let text = text_output(&result);
    assert!(text.starts_with(&"中".repeat(341)));
    assert!(text.contains(
        "Showing lines 1-1 of 1 (1.0KB limit). Read another byte slice of line 1 before offset=2."
    ));
    assert!(
        text.contains("Line 1 is 1.2KB. This page showed its first 1023 bytes"),
        "{text}"
    );
    assert_eq!(result.details["truncation"]["maxBytes"], 1024);
    assert_eq!(result.details["truncation"]["outputBytes"], 1023);
    assert_eq!(result.details["truncation"]["truncatedBy"], "bytes");

    fs::write(&path, "1234\n中").unwrap();
    let tokens = definition(
        &temp,
        settings(json!({"lineNumbers": false, "maxOutputBytes": 1, "maxOutputTokens": 1})),
    );
    let params = json!({"path": "size.txt"});
    let message = assert_failure(&read(&tokens, &temp, params.clone()).await);
    assert!(message.contains("estimated 2 tokens"));
    assert!(message.contains("maximum of 1 tokens"));
    let limit = json!({"path": "size.txt", "limit": 1});
    assert_eq!(read(&tokens, &temp, limit).await.is_error, None);

    let default_limits = definition(&temp, settings(json!({"lineNumbers": false})));
    fs::write(&path, "x".repeat(100_000)).unwrap();
    let at_limit = read(&default_limits, &temp, params.clone()).await;
    assert_eq!(at_limit.is_error, None);
    assert_eq!(at_limit.details["truncation"]["maxBytes"], 51_200);
    fs::write(&path, "x".repeat(100_001)).unwrap();
    let over_limit = assert_failure(&read(&default_limits, &temp, params).await);
    assert!(over_limit.contains("estimated 25001 tokens"));
    assert!(over_limit.contains("maximum of 25000 tokens"));
}

#[tokio::test]
async fn read_binary_and_encoding() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("fake.png");
    let params = json!({"path": "fake.png"});
    let auto = definition(
        &temp,
        settings(json!({"lineNumbers": false, "encoding": "auto"})),
    );

    fs::write(&path, [0x00, 0xff, 0x61]).unwrap();
    assert!(assert_failure(&read(&auto, &temp, params.clone()).await).contains("binary"));

    let original = "原样 UTF-8\r\n";
    for bom in [b"".as_slice(), b"\xef\xbb\xbf"] {
        fs::write(&path, [bom, original.as_bytes()].concat()).unwrap();
        let result = read(&auto, &temp, params.clone()).await;
        assert_eq!(result.is_error, None);
        assert_eq!(text_output(&result), original);
        assert!(image_blocks(&result).is_empty());
    }

    let unicode = "中文 😀\n下一行";
    for little_endian in [true, false] {
        let mut bytes = if little_endian {
            vec![0xff, 0xfe]
        } else {
            vec![0xfe, 0xff]
        };
        for unit in unicode.encode_utf16() {
            bytes.extend(if little_endian {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            });
        }
        fs::write(&path, bytes).unwrap();
        assert_eq!(
            text_output(&read(&auto, &temp, params.clone()).await),
            unicode
        );
    }

    let chinese = "中文𠮷";
    let (gb_bytes, _, replaced) = encoding_rs::GB18030.encode(chinese);
    assert!(!replaced);
    fs::write(&path, gb_bytes.as_ref()).unwrap();
    let result = read(&auto, &temp, params.clone()).await;
    assert_eq!(result.details["code"], "invalid_utf8");
    let invalid = assert_failure(&result);
    assert!(invalid.starts_with("invalid_utf8:"));
    assert!(invalid.contains("tools.read.encoding"));
    let gb = definition(
        &temp,
        settings(json!({"lineNumbers": false, "encoding": "gb18030"})),
    );
    assert_eq!(
        text_output(&read(&gb, &temp, params.clone()).await),
        chinese
    );

    let diagnostics = RefCell::new(Vec::new());
    let bad_config = json!({"lineNumbers": false, "encoding": "bogus"});
    let fallback = || {
        ReadTextSettings::from_json(&bad_config, |message| {
            diagnostics.borrow_mut().push(message)
        })
    };
    let utf8 = definition(&temp, fallback());
    assert_eq!(
        fallback().encoding,
        kiana_tools::read::ReadEncoding::Explicit(encoding_rs::UTF_8)
    );
    assert_eq!(diagnostics.borrow().len(), 1);
    assert!(diagnostics.borrow()[0].contains("bogus"));
    assert!(assert_failure(&read(&utf8, &temp, params.clone()).await).starts_with("invalid_utf8:"));
    fs::write(&path, original).unwrap();
    assert_eq!(text_output(&read(&utf8, &temp, params).await), original);
}

#[tokio::test]
async fn read_token_env_override() {
    const CHILD: &str = "READ_TEXT_TOKEN_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                test_name!("read_token_env_override"),
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("KIANA_FILE_READ_MAX_OUTPUT_TOKENS", "1")
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        return;
    }

    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join("tokens.txt"), "12345").unwrap();
    let params = json!({"path": "tokens.txt"});
    let env_only = definition(&temp, settings(json!({"lineNumbers": false})));
    let explicit = definition(
        &temp,
        settings(json!({"lineNumbers": false, "maxOutputTokens": 2})),
    );
    assert!(
        assert_failure(&read(&env_only, &temp, params.clone()).await)
            .contains("maximum of 1 tokens")
    );
    assert_eq!(text_output(&read(&explicit, &temp, params).await), "12345");
}

#[cfg(unix)]
#[tokio::test]
async fn read_blocks_devices_and_aliases() {
    let temp = TempDir::new().unwrap();
    let tool = definition(&temp, ReadTextSettings::default());
    std::os::unix::fs::symlink("/dev/zero", temp.path().join("zero-alias")).unwrap();
    for path in [
        "/dev/zero",
        "/dev/random",
        "/dev/urandom",
        "/dev/stdin",
        "zero-alias",
    ] {
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            read(&tool, &temp, json!({"path": path})),
        )
        .await
        .expect("device read must complete promptly");
        assert!(assert_failure(&result).contains("blocked device"), "{path}");
    }
}
