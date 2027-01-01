use crate::file_tools_test_support;

use std::cell::RefCell;
use std::fs;
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;

use file_tools_test_support::{TestContext, execute, image_blocks, text_output};
use kiana_agent_core::AgentToolResult;
use kiana_ai::types::{Tool, ToolCall};
use kiana_ai::utils::validation::validate_tool_arguments;
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_tools::read::{
    FILE_UNCHANGED_STUB, PriorReadStatus, ReadStateRegistry, ReadTextSettings, ReadToolOptions,
    create_read_tool_definition, fingerprint_bytes,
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

/// #375 固定的 `read` 参数声明文案。
fn fixed_read_parameters() -> Value {
    json!({
        "type": "object",
        "required": ["path"],
        "properties": {
            "path": { "type": "string", "description": "Path to the file to read (relative to the project root or absolute)" },
            "offset": { "type": "number", "description": "Line number to start reading from (1-indexed)" },
            "limit": { "type": "number", "description": "Maximum number of lines to read" },
            "previewVersion": { "type": "string", "description": "Local preview version from a folded range hint. Pass unchanged with offset and limit." },
            "byteStart": { "type": "number", "description": "Start byte offset within the selected line (0-based, inclusive). Requires offset, limit=1, and byteEnd." },
            "byteEnd": { "type": "number", "description": "End byte offset within the selected line (0-based, exclusive). Requires offset, limit=1, and byteStart." },
            "pages": { "type": "string", "description": "Page range for PDF files only (e.g. \"5\", \"1-5\", or \"3-\"). Maximum 20 pages per read." },
            "pdfImage": { "type": "boolean", "description": "Render the explicitly selected PDF pages as images to inspect charts, colors, or layout." }
        }
    })
}

/// 只把顶层 `properties` 键顺序倒过来，其它内容原样复制。
fn reversed_properties(schema: &Value) -> Value {
    let mut reordered = schema.clone();
    let object = reordered.as_object_mut().expect("schema object");
    let properties = object
        .get("properties")
        .and_then(Value::as_object)
        .expect("properties object");
    let mut entries: Vec<(String, Value)> = properties
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    entries.reverse();
    let reversed: serde_json::Map<String, Value> = entries.into_iter().collect();
    object.insert("properties".into(), Value::Object(reversed));
    reordered
}

fn property_keys(schema: &Value) -> Vec<String> {
    schema["properties"]
        .as_object()
        .expect("properties object")
        .keys()
        .cloned()
        .collect()
}

/// 递归排序对象键，用来忽略键顺序比较两份 schema 的内容。
fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map
                .iter()
                .map(|(key, value)| (key.clone(), canonical_json(value)))
                .collect();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            Value::Object(entries.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical_json).collect()),
        other => other.clone(),
    }
}

/// 两份声明是否只差顶层 `properties` 的键顺序（倒序），内容完全相同。
fn only_properties_order_differs(left: &Value, right: &Value) -> bool {
    if canonical_json(left) != canonical_json(right) {
        return false;
    }
    let (Some(left_props), Some(right_props)) = (
        left.get("properties").and_then(Value::as_object),
        right.get("properties").and_then(Value::as_object),
    ) else {
        return false;
    };
    let left_keys: Vec<&String> = left_props.keys().collect();
    let right_keys: Vec<&String> = right_props.keys().collect();
    let mut reversed = left_keys.clone();
    reversed.reverse();
    left_keys != right_keys && reversed == right_keys
}

fn read_declaration(definition: &ToolDefinition) -> Tool {
    Tool {
        name: definition.name.clone(),
        description: definition.description.clone(),
        parameters: definition.parameters.clone(),
        constrained_sampling: definition.constrained_sampling.clone(),
    }
}

fn read_args(entries: &[(&str, Value)]) -> Value {
    Value::Object(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect(),
    )
}

fn read_call(args: &Value) -> ToolCall {
    ToolCall {
        name: "read".into(),
        id: "call-read".into(),
        arguments: args
            .as_object()
            .expect("arguments object")
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
        ..Default::default()
    }
}

fn expected_lines(start: usize, count: usize) -> String {
    (start..start + count)
        .map(|line| format!("{line}\tline {line:02}"))
        .collect::<Vec<_>>()
        .join("\n")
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
        let name = if little_endian {
            encoding_rs::UTF_16LE.name()
        } else {
            encoding_rs::UTF_16BE.name()
        };
        assert_eq!(
            text_output(&read(&auto, &temp, params.clone()).await),
            format!("{unicode}\n\n[Encoding: {name}，按 UTF-8 显示]")
        );
    }

    let chinese = "中文𠮷";
    let (gb_bytes, _, replaced) = encoding_rs::GB18030.encode(chinese);
    assert!(!replaced);
    fs::write(&path, gb_bytes.as_ref()).unwrap();
    let result = read(&auto, &temp, params.clone()).await;
    assert_eq!(result.is_error, None);
    assert_eq!(
        text_output(&result),
        format!(
            "{chinese}\n\n[Encoding: {}，按 UTF-8 显示]",
            encoding_rs::GB18030.name()
        )
    );
    let gb = definition(
        &temp,
        settings(json!({"lineNumbers": false, "encoding": "gb18030"})),
    );
    assert_eq!(
        text_output(&read(&gb, &temp, params.clone()).await),
        format!(
            "{chinese}\n\n[Encoding: {}，按 UTF-8 显示]",
            encoding_rs::GB18030.name()
        )
    );

    let diagnostics = RefCell::new(Vec::new());
    let bad_config = json!({"lineNumbers": false, "encoding": "bogus"});
    let fallback = || {
        ReadTextSettings::from_json(&bad_config, |message| {
            diagnostics.borrow_mut().push(message)
        })
    };
    let fallback_settings = fallback();
    let utf8 = definition(&temp, fallback_settings);
    assert_eq!(
        fallback_settings.encoding,
        kiana_tools::read::ReadEncoding::Auto
    );
    assert_eq!(diagnostics.borrow().len(), 1);
    assert!(diagnostics.borrow()[0].contains("bogus"));
    assert_eq!(
        text_output(&read(&utf8, &temp, params.clone()).await),
        format!(
            "{chinese}\n\n[Encoding: {}，按 UTF-8 显示]",
            encoding_rs::GB18030.name()
        )
    );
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

/// #375：固定 `read` 声明，只倒序 `properties` 键，核对参数校验和实际读出的行。
///
/// 六个范围 × 两种具名参数顺序，两份声明逐对相同；漏传 `path` 两边都拒绝；
/// 同时反证 `offset=21, limit=20` 互换后会多读第 20 行，测试能发现语义差异。
#[tokio::test]
async fn property_order_does_not_change_read_validation_or_lines() {
    let temp = TempDir::new().unwrap();
    let source: String = (1..=56).map(|line| format!("line {line:02}\n")).collect();
    fs::write(temp.path().join("range.txt"), source).unwrap();

    // 关闭重复读取折叠，避免同一范围第二次读到 FILE_UNCHANGED_STUB，影响逐对比较。
    let base = definition(&temp, settings(json!({"unchangedStub": false})));
    assert_eq!(base.parameters, fixed_read_parameters());
    let reversed_schema = reversed_properties(&base.parameters);
    assert!(only_properties_order_differs(
        &base.parameters,
        &reversed_schema
    ));
    assert_eq!(
        property_keys(&base.parameters),
        vec![
            "path".to_string(),
            "offset".to_string(),
            "limit".to_string(),
            "previewVersion".to_string(),
            "byteStart".to_string(),
            "byteEnd".to_string(),
            "pages".to_string(),
            "pdfImage".to_string(),
        ]
    );
    assert_eq!(
        property_keys(&reversed_schema),
        vec![
            "pdfImage".to_string(),
            "pages".to_string(),
            "byteEnd".to_string(),
            "byteStart".to_string(),
            "previewVersion".to_string(),
            "limit".to_string(),
            "offset".to_string(),
            "path".to_string(),
        ]
    );

    // 排除说明串错和增加必填的变体：它们不是“只差键顺序”。
    let mut swapped_description = reversed_schema.clone();
    swapped_description["properties"]["path"]["description"] =
        json!("Line number to start reading from (1-indexed)");
    assert!(!only_properties_order_differs(
        &base.parameters,
        &swapped_description
    ));
    let mut extra_required = reversed_schema.clone();
    extra_required["required"] = json!(["path", "offset"]);
    assert!(!only_properties_order_differs(
        &base.parameters,
        &extra_required
    ));

    let mut reversed = base.clone();
    reversed.parameters = reversed_schema;
    let base_tool = read_declaration(&base);
    let reversed_tool = read_declaration(&reversed);
    let context = TestContext::new(temp.path());

    let ranges = [
        (1usize, 1usize),
        (1, 20),
        (11, 20),
        (21, 20),
        (37, 20),
        (41, 16),
    ];
    for (offset, limit) in ranges {
        for order in 0..2 {
            let entries = if order == 0 {
                vec![
                    ("path", json!("range.txt")),
                    ("offset", json!(offset)),
                    ("limit", json!(limit)),
                ]
            } else {
                vec![
                    ("path", json!("range.txt")),
                    ("limit", json!(limit)),
                    ("offset", json!(offset)),
                ]
            };
            let args = read_args(&entries);
            let call = read_call(&args);
            let base_validated =
                validate_tool_arguments(&base_tool, &call).unwrap_or_else(|error| {
                    panic!(
                        "原声明校验失败 offset={offset} limit={limit} order={order}: {}",
                        error.message
                    )
                });
            let reversed_validated =
                validate_tool_arguments(&reversed_tool, &call).unwrap_or_else(|error| {
                    panic!(
                        "倒序声明校验失败 offset={offset} limit={limit} order={order}: {}",
                        error.message
                    )
                });
            assert_eq!(base_validated, reversed_validated);
            assert_eq!(base_validated["offset"], json!(offset));
            assert_eq!(base_validated["limit"], json!(limit));

            let base_result = execute(&base, base_validated, &context)
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "原声明读取失败 offset={offset} limit={limit} order={order}: {}",
                        error.message
                    )
                });
            let reversed_result = execute(&reversed, reversed_validated, &context)
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "倒序声明读取失败 offset={offset} limit={limit} order={order}: {}",
                        error.message
                    )
                });
            assert_eq!(base_result, reversed_result);
            let text = text_output(&base_result);
            assert_eq!(text, expected_lines(offset, limit));
            assert_eq!(text_output(&reversed_result), text);
        }
    }

    // 漏传 path：参数校验和读取工具两边都拒绝，且错误信息一致。
    for args in [
        read_args(&[("offset", json!(21)), ("limit", json!(20))]),
        read_args(&[("limit", json!(20)), ("offset", json!(21))]),
    ] {
        let call = read_call(&args);
        let base_error =
            validate_tool_arguments(&base_tool, &call).expect_err("原声明漏传 path 必须被拒绝");
        let reversed_error = validate_tool_arguments(&reversed_tool, &call)
            .expect_err("倒序声明漏传 path 必须被拒绝");
        assert_eq!(base_error.message, reversed_error.message);
        assert!(
            base_error.message.contains("path"),
            "{}",
            base_error.message
        );

        let base_exec = execute(&base, args.clone(), &context)
            .await
            .expect_err("原声明漏传 path 执行必须失败");
        let reversed_exec = execute(&reversed, args, &context)
            .await
            .expect_err("倒序声明漏传 path 执行必须失败");
        assert_eq!(base_exec.message, reversed_exec.message);
        assert!(base_exec.message.contains("path"), "{}", base_exec.message);
    }

    // 反证：offset=21, limit=20 读第 21-40 行；互换后 offset=20, limit=21 读第
    // 20-40 行，两边都能读且多读一行，证明上面的逐对比较确实能发现语义差异。
    let target_args = read_args(&[
        ("path", json!("range.txt")),
        ("offset", json!(21)),
        ("limit", json!(20)),
    ]);
    let swapped_args = read_args(&[
        ("path", json!("range.txt")),
        ("offset", json!(20)),
        ("limit", json!(21)),
    ]);
    let target = execute(&base, target_args, &context)
        .await
        .expect("目标范围读取");
    assert_eq!(text_output(&target), expected_lines(21, 20));
    assert!(!text_output(&target).contains("20\tline 20"));
    for definition in [&base, &reversed] {
        let swapped = execute(definition, swapped_args.clone(), &context)
            .await
            .expect("互换范围读取");
        assert_eq!(text_output(&swapped), expected_lines(20, 21));
        assert!(text_output(&swapped).contains("20\tline 20"));
        assert_eq!(
            text_output(&swapped).lines().count(),
            text_output(&target).lines().count() + 1
        );
    }
}

fn line_version(line: &str) -> String {
    format!("{:016x}", fingerprint_bytes(line.as_bytes()))
}

#[tokio::test]
async fn read_byte_range_returns_fragment_with_context() {
    let temp = TempDir::new().unwrap();
    let tool = definition(&temp, ReadTextSettings::default());
    let line = format!("{}needle{}", "a".repeat(100), "b".repeat(500));
    fs::write(temp.path().join("long.txt"), format!("{line}\n")).unwrap();

    let result = read(
        &tool,
        &temp,
        json!({
            "path": "long.txt",
            "offset": 1,
            "limit": 1,
            "byteStart": 100,
            "byteEnd": 106,
            "previewVersion": line_version(&line),
        }),
    )
    .await;

    assert_eq!(result.is_error, None);
    assert_eq!(result.details, json!(null));
    let text = text_output(&result);
    assert_eq!(result.structured_content, Some(json!(text.clone())));
    let shown_end = 106 + 200;
    assert_eq!(
        text,
        format!(
            "long.txt:1 [bytes 0..{shown_end} of {}; hit 100..106; left truncated=false, right truncated=true]\n{}",
            line.len(),
            &line[..shown_end]
        )
    );
    assert!(text.contains("needle"));
}

#[tokio::test]
async fn read_byte_range_snaps_utf8_boundaries_and_clamps() {
    let temp = TempDir::new().unwrap();
    let tool = definition(&temp, ReadTextSettings::default());
    let emoji_line = format!("{}😀{}", "a".repeat(300), "b".repeat(300));
    fs::write(temp.path().join("emoji.txt"), format!("{emoji_line}\n")).unwrap();

    let result = read(
        &tool,
        &temp,
        json!({
            "path": "emoji.txt",
            "offset": 1,
            "limit": 1,
            "byteStart": 301,
            "byteEnd": 303,
            "previewVersion": line_version(&emoji_line),
        }),
    )
    .await;
    let shown_body = format!("{}😀{}", "a".repeat(200), "b".repeat(200));
    assert_eq!(
        text_output(&result),
        format!(
            "emoji.txt:1 [bytes 100..504 of 604; hit 300..304; left truncated=true, right truncated=true]\n{shown_body}"
        )
    );

    let mixed_line = format!("{}中文{}", "a".repeat(10), "b".repeat(10));
    fs::write(temp.path().join("mixed.txt"), format!("{mixed_line}\n")).unwrap();
    let result = read(
        &tool,
        &temp,
        json!({
            "path": "mixed.txt",
            "offset": 1,
            "limit": 1,
            "byteStart": 12,
            "byteEnd": 14,
            "previewVersion": line_version(&mixed_line),
        }),
    )
    .await;
    assert_eq!(
        text_output(&result),
        format!(
            "mixed.txt:1 [bytes 0..26 of 26; hit 10..16; left truncated=false, right truncated=false]\n{mixed_line}"
        )
    );

    let clamp_line = "x".repeat(50);
    fs::write(temp.path().join("clamp.txt"), format!("{clamp_line}\n")).unwrap();
    let result = read(
        &tool,
        &temp,
        json!({
            "path": "clamp.txt",
            "offset": 1,
            "limit": 1,
            "byteStart": 40,
            "byteEnd": 999,
            "previewVersion": line_version(&clamp_line),
        }),
    )
    .await;
    assert_eq!(
        text_output(&result),
        format!(
            "clamp.txt:1 [bytes 0..50 of 50; hit 40..50; left truncated=false, right truncated=false]\n{clamp_line}"
        )
    );

    let result = read(
        &tool,
        &temp,
        json!({
            "path": "clamp.txt",
            "offset": 1,
            "limit": 1,
            "byteStart": 999,
            "byteEnd": 1000,
        }),
    )
    .await;
    assert_eq!(
        text_output(&result),
        format!(
            "clamp.txt:1 [bytes 0..50 of 50; hit 50..50; left truncated=false, right truncated=false]\n{clamp_line}"
        )
    );
}

#[tokio::test]
async fn read_byte_range_preview_version_is_checked_against_the_line() {
    let temp = TempDir::new().unwrap();
    let tool = definition(&temp, ReadTextSettings::default());
    let line = format!("{}needle{}", "a".repeat(100), "b".repeat(500));
    fs::write(temp.path().join("notes.txt"), format!("{line}\n")).unwrap();
    let version = line_version(&line);

    // 不带 byte range 时，非 .rs 文件仍走旧的 previewVersion 校验。
    let result = read(
        &tool,
        &temp,
        json!({
            "path": "notes.txt",
            "offset": 1,
            "limit": 1,
            "previewVersion": version,
        }),
    )
    .await;
    assert_eq!(
        assert_failure(&result),
        "Use a local Rust preview version with positive integer offset and limit."
    );
    assert_eq!(result.details["code"], json!("invalid_preview_range"));

    // 带 byte range 时，任意本地文本文件都可以用行级 previewVersion。
    let result = read(
        &tool,
        &temp,
        json!({
            "path": "notes.txt",
            "offset": 1,
            "limit": 1,
            "byteStart": 100,
            "byteEnd": 106,
            "previewVersion": version,
        }),
    )
    .await;
    assert_eq!(result.is_error, None);

    // 行内容变化后旧版本失效；不带 previewVersion 仍可读取当前片段。
    let changed = line.replace("needle", "needed");
    fs::write(temp.path().join("notes.txt"), format!("{changed}\n")).unwrap();
    let result = read(
        &tool,
        &temp,
        json!({
            "path": "notes.txt",
            "offset": 1,
            "limit": 1,
            "byteStart": 100,
            "byteEnd": 106,
            "previewVersion": version,
        }),
    )
    .await;
    assert_eq!(
        assert_failure(&result),
        "File changed after the preview. Read it again without previewVersion to locate current ranges."
    );
    assert_eq!(result.details["code"], json!("stale_preview"));

    let result = read(
        &tool,
        &temp,
        json!({
            "path": "notes.txt",
            "offset": 1,
            "limit": 1,
            "byteStart": 100,
            "byteEnd": 106,
        }),
    )
    .await;
    assert_eq!(result.is_error, None);
    assert!(text_output(&result).contains("needed"));
}

#[tokio::test]
async fn read_byte_range_validates_parameters() {
    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join("data.txt"), "0123456789\n").unwrap();
    let tool = definition(&temp, ReadTextSettings::default());

    let cases = [
        (
            json!({ "byteStart": 0 }),
            "invalid_byte_range",
            "byteStart and byteEnd must be provided together.",
        ),
        (
            json!({ "byteEnd": 1 }),
            "invalid_byte_range",
            "byteStart and byteEnd must be provided together.",
        ),
        (
            json!({ "byteStart": -1, "byteEnd": 1 }),
            "invalid_byte_range",
            "byteStart and byteEnd must be non-negative integers.",
        ),
        (
            json!({ "byteStart": 0.5, "byteEnd": 1 }),
            "invalid_byte_range",
            "byteStart and byteEnd must be non-negative integers.",
        ),
        (
            json!({ "byteStart": "0", "byteEnd": 1 }),
            "invalid_byte_range",
            "byteStart and byteEnd must be non-negative integers.",
        ),
        (
            json!({ "byteStart": 2, "byteEnd": 1 }),
            "invalid_byte_range",
            "byteStart must be less than or equal to byteEnd.",
        ),
        (
            json!({ "byteStart": 0, "byteEnd": 1, "offset": 1 }),
            "invalid_byte_range",
            "byteStart and byteEnd require a positive integer offset and limit=1.",
        ),
        (
            json!({ "byteStart": 0, "byteEnd": 1, "offset": 1, "limit": 2 }),
            "invalid_byte_range",
            "byteStart and byteEnd require a positive integer offset and limit=1.",
        ),
        (
            json!({ "byteStart": 0, "byteEnd": 1, "offset": 0, "limit": 1 }),
            "invalid_byte_range",
            "byteStart and byteEnd require a positive integer offset and limit=1.",
        ),
        (
            json!({ "byteStart": 0, "byteEnd": 1, "offset": 1.5, "limit": 1 }),
            "invalid_byte_range",
            "byteStart and byteEnd require a positive integer offset and limit=1.",
        ),
        (
            json!({
                "byteStart": 0,
                "byteEnd": 1,
                "offset": 1,
                "limit": 1,
                "previewVersion": "zzzzzzzzzzzzzzzz",
            }),
            "invalid_preview_range",
            "Use previewVersion from a byte range hint with positive integer offset, limit=1, byteStart, and byteEnd.",
        ),
    ];
    for (extra, code, message) in cases {
        let mut params = json!({ "path": "data.txt" });
        for (key, value) in extra.as_object().unwrap() {
            params[key.as_str()] = value.clone();
        }
        let result = read(&tool, &temp, params).await;
        assert_eq!(assert_failure(&result), message, "{extra}");
        assert_eq!(result.details["code"], json!(code), "{extra}");
    }
}

#[tokio::test]
async fn read_byte_range_does_not_store_a_full_line_read() {
    let temp = TempDir::new().unwrap();
    let line = format!("{}needle{}", "a".repeat(100), "b".repeat(500));
    let path = temp.path().join("fragment.txt");
    fs::write(&path, format!("{line}\n")).unwrap();
    let state = Arc::new(ReadStateRegistry::new());
    let tool = create_read_tool_definition(
        temp.path().to_string_lossy(),
        Some(ReadToolOptions {
            text: ReadTextSettings::default(),
            read_state: Some(Arc::clone(&state)),
            ..ReadToolOptions::default()
        }),
    );
    let fragment_params = json!({
        "path": "fragment.txt",
        "offset": 1,
        "limit": 1,
        "byteStart": 100,
        "byteEnd": 106,
        "previewVersion": line_version(&line),
    });
    let first = read(&tool, &temp, fragment_params.clone()).await;
    let first_text = text_output(&first);
    let second = read(&tool, &temp, fragment_params.clone()).await;
    assert_eq!(text_output(&second), first_text);
    assert!(!first_text.contains(FILE_UNCHANGED_STUB));
    assert!(matches!(
        state.check_prior_read(&path),
        PriorReadStatus::Missing
    ));

    let full_params = json!({ "path": "fragment.txt", "offset": 1, "limit": 1 });
    let full = read(&tool, &temp, full_params.clone()).await;
    assert_eq!(text_output(&full), format!("1\t{line}"));
    let repeat = read(&tool, &temp, full_params).await;
    assert_eq!(text_output(&repeat), FILE_UNCHANGED_STUB);

    let after_full = read(&tool, &temp, fragment_params).await;
    assert_eq!(text_output(&after_full), first_text);
}

#[tokio::test]
async fn read_byte_range_hashes_the_line_without_crlf() {
    let temp = TempDir::new().unwrap();
    let tool = definition(&temp, ReadTextSettings::default());
    let body = format!("{}needle{}", "a".repeat(100), "b".repeat(400));
    fs::write(temp.path().join("crlf.txt"), format!("{body}\r\n")).unwrap();
    let result = read(
        &tool,
        &temp,
        json!({
            "path": "crlf.txt",
            "offset": 1,
            "limit": 1,
            "byteStart": 100,
            "byteEnd": 106,
            "previewVersion": line_version(&body),
        }),
    )
    .await;
    assert_eq!(result.is_error, None);
    let text = text_output(&result);
    assert_eq!(
        text,
        format!(
            "crlf.txt:1 [bytes 0..306 of {}; hit 100..106; left truncated=false, right truncated=true]\n{}",
            body.len(),
            &body[..306]
        )
    );
    assert!(!text.contains('\r'));
}
