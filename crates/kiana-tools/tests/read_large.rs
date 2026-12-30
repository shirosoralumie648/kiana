use crate::file_tools_test_support;

use std::fs;
use std::sync::Arc;

use file_tools_test_support::{TestContext, execute, text_output};
use kiana_tools::read::{
    PriorReadStatus, ReadStateRegistry, ReadTextSettings, ReadToolOptions,
    create_read_tool_definition,
};
use serde_json::json;
use tempfile::TempDir;

#[tokio::test]
async fn large_text_pages_keep_line_numbers_and_exact_edit_coverage() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("build.log");
    let log: String = (1..=4_000)
        .map(|line| format!("match {line:04} {}\r\n", "中".repeat(48)))
        .collect();
    assert!(log.len() > 300 * 1024);
    fs::write(&path, log).unwrap();

    let registry = Arc::new(ReadStateRegistry::new());
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions {
            read_state: Some(Arc::clone(&registry)),
            ..Default::default()
        }),
    );
    let context = TestContext::new(directory.path());
    let page = text_output(
        &execute(
            &read,
            json!({"path": "build.log", "offset": 3100, "limit": 2}),
            &context,
        )
        .await
        .unwrap(),
    );
    assert!(page.starts_with(&format!(
        "3100\tmatch 3100 {}\n3101\tmatch 3101 ",
        "中".repeat(48)
    )));
    assert!(!page.contains("match 3102"));
    assert!(!page.contains('\r'));
    let PriorReadStatus::Fresh(record) = registry.check_prior_read(&path) else {
        panic!("the page must record a fresh digest for the entire file");
    };
    assert!(record.covers(3100, 3101));
    assert!(!record.covers(3099, 3101));
    assert!(!record.covers(3100, 3102));
}

#[tokio::test]
async fn large_source_outline_returns_signatures_without_authorizing_folded_lines() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("large.rs");
    let mut source = String::from("pub struct First;\n\npub fn hidden() {\n");
    source.push_str(&"    let _hidden_value = 7;\n".repeat(13_000));
    source.push_str("}\n\npub fn target() {\n    println!(\"visible target\");\n}\n");
    assert!(source.len() > 300 * 1024);
    fs::write(&path, source).unwrap();

    let registry = Arc::new(ReadStateRegistry::new());
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions {
            text: ReadTextSettings {
                max_output_bytes: 600,
                ..Default::default()
            },
            read_state: Some(Arc::clone(&registry)),
            ..Default::default()
        }),
    );
    let context = TestContext::new(directory.path());
    let result = execute(&read, json!({"path": "large.rs"}), &context)
        .await
        .unwrap();
    let content = text_output(&result);
    assert_eq!(result.is_error, None);
    assert!(content.len() <= 600);
    assert!(content.contains("pub struct First"));
    assert!(content.contains("pub fn hidden()"));
    assert!(content.contains("pub fn target()"));
    assert!(content.contains("lines omitted"));
    assert!(content.contains("Source outline of "));
    assert!(content.contains("lines. Use offset=1 and limit=2000 to read a continuous page."));
    assert!(!content.contains("_hidden_value"));
    let PriorReadStatus::Fresh(record) = registry.check_prior_read(&path) else {
        panic!("an AST preview must retain a verified digest");
    };
    assert!(record.covers(1, 1));
    assert!(!record.covers(4, 4));
}

#[tokio::test]
async fn folded_ranges_disambiguate_functions_and_pin_the_current_local_source() {
    use kiana_tools::read::fingerprint_bytes;

    let directory = TempDir::new().unwrap();
    let path = directory.path().join("folds.rs");
    let function = |scope: &str, n: u32| {
        format!(
            "mod {scope} {{\n    fn calculate_total() {{\n{}    }}\n}}\n",
            (0..14)
                .map(|index| format!("        let _n{index} = \"字符{n}\";\n"))
                .collect::<String>(),
        )
    };
    let mut contents = function("first", 1);
    contents.push_str(&function("second", 2));
    contents.push_str(&"fn extra() { let _ = 1; }\n".repeat(100));
    fs::write(&path, &contents).unwrap();
    let registry = Arc::new(ReadStateRegistry::new());
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions {
            text: ReadTextSettings {
                max_output_bytes: 1100,
                ..Default::default()
            },
            read_state: Some(registry.clone()),
            ..Default::default()
        }),
    );
    let ctx = TestContext::new(directory.path());
    let full = execute(&read, json!({"path": "folds.rs"}), &ctx)
        .await
        .unwrap();
    let text = text_output(&full);
    let version = format!("{:016x}", fingerprint_bytes(contents.as_bytes()));
    assert!(
        text.contains(&format!("previewVersion={version}")),
        "{text}"
    );
    assert!(
        text.contains("first::calculate_total: lines 2-17, offset=2, limit=16"),
        "{text}"
    );
    assert!(
        text.contains("second::calculate_total: lines 20-35, offset=20, limit=16"),
        "{text}"
    );
    assert!(!text.contains("字符2"));
    let PriorReadStatus::Fresh(record) = registry.check_prior_read(&path) else {
        panic!("preview should create a baseline");
    };
    assert!(!record.covers(20, 35));
    let args = json!({"path":"folds.rs", "offset":20, "limit":16, "previewVersion":version});
    let exact = execute(&read, args.clone(), &ctx).await.unwrap();
    let text = text_output(&exact);
    let shown: Vec<_> = text
        .lines()
        .map(|line| line.split_once('\t').unwrap().1)
        .collect();
    assert_eq!(
        shown,
        contents.lines().skip(19).take(16).collect::<Vec<_>>()
    );
    assert!(!text.contains("previewVersion"));
    let PriorReadStatus::Fresh(record) = registry.check_prior_read(&path) else {
        panic!("range should record fresh coverage");
    };
    assert!(record.covers(20, 35));
    fs::write(&path, format!("// inserted\n{contents}")).unwrap();
    let stale = execute(&read, args, &ctx).await.unwrap();
    assert_eq!(stale.is_error, Some(true));
    assert!(text_output(&stale).contains("File changed after the preview"));
    assert!(!matches!(
        registry.check_prior_read(&path),
        PriorReadStatus::Fresh(_)
    ));
}

#[tokio::test]
async fn folded_preview_patch_replay_compares_location_and_verified_bytes() {
    use kiana_tools::edit::{EditToolOptions, create_edit_tool_definition};

    let fixture = [
        ("first", "既有规则", "existing", 19_u32),
        ("second", "待改规则", "target", 37_u32),
    ];
    let mut original = String::new();
    for (module, label, role, number) in fixture {
        original.push_str(&format!(
            "mod {module} {{\n    fn calculate_total() -> (&'static str, u32) {{\n        // {role}\n        (\"{label}\", {number})\n    }}\n}}\n",
        ));
    }
    original.push_str(&"fn filler() { let _ = 1; }\n".repeat(160));
    let byte_limit = 1100;
    let expected = original.replace("(\"待改规则\", 37)", "(\"待改规则\", 41)");
    for with_hint in [false, true] {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("trial.rs");
        fs::write(&path, &original).unwrap();
        let registry = Arc::new(ReadStateRegistry::new());
        let context = TestContext::new(directory.path());
        let read = create_read_tool_definition(
            directory.path().to_string_lossy(),
            Some(ReadToolOptions {
                text: ReadTextSettings {
                    max_output_bytes: byte_limit,
                    ..Default::default()
                },
                read_state: Some(registry.clone()),
                ..Default::default()
            }),
        );
        let preview = if with_hint {
            text_output(
                &execute(&read, json!({"path":"trial.rs"}), &context)
                    .await
                    .unwrap(),
            )
        } else {
            // Captured with the original outline renderer at the same 1,100-byte budget.
            include_str!("fixtures/outline-without-ranges.txt").to_owned()
        };
        let mut total_input_bytes = preview.len();
        let mut args = json!({"path":"trial.rs", "offset":2, "limit":4});
        // The same deterministic procedure takes an exact context match when
        // present, otherwise it tries the first visible candidate.
        if let Some(hint) = preview
            .lines()
            .find(|line| line.starts_with("second::calculate_total:"))
        {
            let (_, range) = hint.split_once("offset=").unwrap();
            let (offset, limit) = range.split_once(", limit=").unwrap();
            let version = preview
                .split_once("previewVersion=")
                .unwrap()
                .1
                .split(']')
                .next()
                .unwrap();
            args = json!({"path":"trial.rs", "offset":offset.parse::<u64>().unwrap(),
                "limit":limit.parse::<u64>().unwrap(), "previewVersion":version});
        }
        let params_size = serde_json::to_vec(&args).unwrap().len();
        let excerpt = text_output(&execute(&read, args, &context).await.unwrap());
        total_input_bytes += excerpt.len() + params_size;
        let old = excerpt.lines().find_map(|line| {
            let (_, raw) = line.split_once('\t')?;
            raw.trim().starts_with("(\"").then_some(raw)
        });
        let mut applied = false;
        if let Some(old) = old {
            let (prefix, _) = old.rsplit_once(',').unwrap();
            let edit = create_edit_tool_definition(
                directory.path().to_string_lossy(),
                Some(EditToolOptions {
                    read_state: Some(registry.clone()),
                    ..Default::default()
                }),
            );
            let edited = execute(
                &edit,
                json!({
                    "path":"trial.rs", "edits":[{"oldText":old, "newText":format!("{prefix}, 41)")}]
                }),
                &context,
            )
            .await;
            applied = edited.is_ok_and(|result| result.is_error != Some(true));
        }
        let actual = fs::read_to_string(&path).unwrap();
        let wrong_edit = !actual.contains("(\"既有规则\", 19)");
        let passed = actual == expected;
        println!(
            "FOLDED_PATCH hint={with_hint} applied={applied} wrong_edit={wrong_edit} input_bytes={total_input_bytes} passed={passed}"
        );
        assert!(applied);
        assert_eq!(wrong_edit, !with_hint);
        assert_eq!(passed, with_hint);
    }
}

#[tokio::test]
async fn read_page_is_not_rearchived_into_a_head_tail_preview() {
    use kiana_core::artifact_store::ArtifactStore;
    use kiana_tools::definition::archive::{ArchiveProvider, OutputArchive, wrap};
    use kiana_tools::definition::{create_tool_definition_from_agent_tool, wrap_tool_definition};

    let directory = TempDir::new().unwrap();
    let log: String = (1..=1200)
        .map(|line| format!("row {line:04} abcdefghijklmnopqrstuvwxyz01\n"))
        .collect();
    assert!(log.len() > 44_000 && log.len() < 47_000);
    fs::write(directory.path().join("page.log"), log).unwrap();

    let store = Arc::new(ArtifactStore::new(&directory.path().join("store"), "session").unwrap());
    let archive = OutputArchive::new(store, "scope".into(), 1000);
    let provider: ArchiveProvider = Arc::new(move || Some(archive.clone()));
    let read = wrap(
        wrap_tool_definition(
            create_read_tool_definition(
                directory.path().to_string_lossy(),
                Some(ReadToolOptions::default()),
            ),
            None,
        ),
        true,
        provider,
        None,
    );
    let read = create_tool_definition_from_agent_tool(read);
    let context = TestContext::new(directory.path());
    let result = execute(&read, json!({"path": "page.log"}), &context)
        .await
        .unwrap();
    let content = text_output(&result);

    assert!(content.contains("1\trow 0001 abcdefghijklmnopqrstuvwxyz01"));
    assert!(content.contains("1200\trow 1200 abcdefghijklmnopqrstuvwxyz01"));
    assert_eq!(content.lines().count(), 1200);
    assert!(!content.contains("完整输出已存档"));
    assert!(result.details["outputArchive"].is_null());
}

#[tokio::test]
async fn large_log_page_reports_total_range_and_next_offset() {
    let directory = TempDir::new().unwrap();
    let log: String = (1..=40_000).map(|line| format!("{line:05} x\n")).collect();
    assert!(log.len() > 256 * 1024);
    fs::write(directory.path().join("large.log"), log.clone()).unwrap();
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions::default()),
    );
    let context = TestContext::new(directory.path());
    let mut offset = 1;
    let mut pages = 0;
    let mut assembled = String::new();

    loop {
        let result = execute(
            &read,
            json!({"path": "large.log", "offset": offset}),
            &context,
        )
        .await
        .unwrap();
        assert!(!text_output(&result).contains("完整输出已存档"));
        let content = text_output(&result);
        let (body, footer) = content
            .split_once("\n\n[Showing lines ")
            .map_or((content.as_str(), None), |(body, rest)| (body, Some(rest)));
        for row in body.lines() {
            let (_, text) = row.split_once('\t').expect("numbered row");
            assembled.push_str(text);
            assembled.push('\n');
        }
        pages += 1;
        let Some(footer) = footer else { break };
        let first_line = body.lines().next().expect("first numbered row");
        let last_line = body.lines().last().expect("last numbered row");
        let first_number = first_line.split_once('\t').expect("first row number").0;
        let last_number = last_line.split_once('\t').expect("last row number").0;
        let range = footer.split_once(" of 40000").expect("total line count").0;
        assert_eq!(range, format!("{first_number}-{last_number}"));
        if pages == 1 {
            assert!(footer.starts_with("1-"));
            assert!(footer.contains(" of 40000 (50.0KB limit). Use offset="));
        }
        offset = footer
            .split_once("Use offset=")
            .and_then(|(_, rest)| rest.split_once(' '))
            .and_then(|(value, _)| value.parse().ok())
            .expect("next offset");
    }

    assert!(pages > 1);
    let mismatch = assembled
        .bytes()
        .zip(log.bytes())
        .position(|(left, right)| left != right);
    assert_eq!(
        mismatch,
        None,
        "byte mismatch: assembled={} expected={} page_end={:?} expected_around={:?}",
        assembled.len(),
        log.len(),
        mismatch.map(|at| &assembled[at.saturating_sub(40)..(at + 40).min(assembled.len())]),
        mismatch.map(|at| &log[at.saturating_sub(40)..(at + 40).min(log.len())]),
    );
}

#[tokio::test]
async fn byte_limit_on_a_complete_line_boundary_reports_the_last_shown_line() {
    let directory = TempDir::new().unwrap();
    let log: String = (1..=4).map(|_| format!("{}\n", "x".repeat(118))).collect();
    fs::write(directory.path().join("boundary.log"), log).unwrap();
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions {
            text: ReadTextSettings {
                max_output_bytes: 482,
                ..Default::default()
            },
            ..Default::default()
        }),
    );
    let context = TestContext::new(directory.path());
    let result = execute(&read, json!({"path": "boundary.log"}), &context)
        .await
        .unwrap();
    let content = text_output(&result);

    assert!(content.len() <= 482);
    assert!(
        content.contains("\n\n[Showing lines 1-3 of 4 (482B limit). Use offset=4 to continue.]")
    );
    assert!(!content.contains("Showing lines 1-4"));
}

#[tokio::test]
async fn oversized_single_line_reports_its_size_and_byte_slice_guidance() {
    let directory = TempDir::new().unwrap();
    fs::write(directory.path().join("minified.js"), "x".repeat(100_000)).unwrap();
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions::default()),
    );
    let context = TestContext::new(directory.path());
    let result = execute(&read, json!({"path": "minified.js"}), &context)
        .await
        .unwrap();
    let content = text_output(&result);

    assert!(content.starts_with("1\txxxxxxxx"));
    assert!(content.contains("Showing lines 1-1 of 1 (50.0KB limit)."));
    assert!(content.contains("Read another byte slice of line 1 before offset=2."));
    assert!(content.contains("Line 1 is 97.7KB. This page showed its first 51198 bytes"));
    assert!(content.contains("bash with sed and byte offsets"));
}

#[tokio::test]
async fn offset_hints_reassemble_a_large_text_without_gaps_or_duplicates() {
    let directory = TempDir::new().unwrap();
    let source = (1..=200)
        .map(|line| format!("line {line:03} abcdefghijklmnopqrstuvwxyz 0123456789"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(directory.path().join("pages.txt"), &source).unwrap();
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions {
            text: ReadTextSettings {
                max_output_bytes: 2048,
                ..Default::default()
            },
            ..Default::default()
        }),
    );
    let context = TestContext::new(directory.path());
    let mut offset = 1;
    let mut pages = 0;
    let mut assembled = Vec::new();

    loop {
        let result = execute(
            &read,
            json!({"path": "pages.txt", "offset": offset}),
            &context,
        )
        .await
        .unwrap();
        assert_eq!(result.is_error, None);
        let text = text_output(&result);
        let (body, footer) = text
            .split_once("\n\n[Showing lines ")
            .map_or((text.as_str(), None), |(body, rest)| (body, Some(rest)));
        for row in body.lines() {
            let (number, content) = row.split_once('\t').expect("numbered row");
            assert_eq!(number.parse::<usize>().unwrap(), assembled.len() + 1);
            assembled.push(content.to_owned());
        }
        pages += 1;
        let Some(footer) = footer else { break };
        assert!(footer.contains(" of 200 "), "{footer}");
        offset = footer
            .split_once("Use offset=")
            .and_then(|(_, rest)| rest.split_once(' '))
            .and_then(|(value, _)| value.parse().ok())
            .expect("next offset");
    }

    assert!(pages > 1);
    assert_eq!(assembled.join("\n"), source);
}

async fn read_all_pages(
    read: &kiana_ext_api::tool_types::ToolDefinition,
    context: &Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
    name: &str,
) -> (usize, Vec<String>, String) {
    let mut offset = 1;
    let mut pages = 0;
    let mut lines = Vec::new();
    let mut first_page = String::new();
    loop {
        let result = execute(read, json!({"path": name, "offset": offset}), context)
            .await
            .unwrap();
        assert_eq!(result.is_error, None, "{:?}", result.details);
        let content = text_output(&result);
        if pages == 0 {
            first_page = content.clone();
        }
        let (body, footer) = content
            .split_once("\n\n[Showing lines ")
            .map_or((content.as_str(), None), |(body, rest)| (body, Some(rest)));
        for row in body.lines() {
            let (number, text) = row.split_once('\t').expect("numbered row");
            assert_eq!(number.parse::<usize>().unwrap(), lines.len() + 1);
            lines.push(text.to_owned());
        }
        pages += 1;
        let Some(footer) = footer else { break };
        offset = footer
            .split_once("Use offset=")
            .and_then(|(_, rest)| rest.split_once(' '))
            .and_then(|(value, _)| value.parse().ok())
            .expect("next offset");
    }
    (pages, lines, first_page)
}

#[tokio::test]
async fn continuous_pages_reassemble_across_file_shapes() {
    let directory = TempDir::new().unwrap();
    let context = TestContext::new(directory.path());
    let read = create_read_tool_definition(
        directory.path().to_string_lossy(),
        Some(ReadToolOptions::default()),
    );

    let source = (1..=1800)
        .map(|line| format!("let x_{line:04} = {line};"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(source.len() < 50_000);
    fs::write(directory.path().join("small.rs"), &source).unwrap();
    let (pages, lines, _) = read_all_pages(&read, &context, "small.rs").await;
    assert_eq!(pages, 1);
    assert_eq!(lines.join("\n"), source);

    let markdown = (1..=500)
        .map(|line| format!("- item {line:03} {}", "word ".repeat(20)))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(directory.path().join("notes.md"), &markdown).unwrap();
    let (pages, lines, _) = read_all_pages(&read, &context, "notes.md").await;
    assert!(pages > 1);
    assert_eq!(lines.join("\n"), markdown);

    let longer = (1..=900)
        .map(|line| format!("- item {line:03} {}", "word ".repeat(12)))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(directory.path().join("long.md"), &longer).unwrap();
    let (pages, lines, _) = read_all_pages(&read, &context, "long.md").await;
    assert!(pages > 1);
    assert_eq!(lines.join("\n"), longer);

    let short = (1..=5000)
        .map(|line| format!("{line:04} xyz"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(directory.path().join("short.log"), &short).unwrap();
    // 首页脚注直接取自分页结果的第一页：对同一 offset 再读一次会拿到 FILE_UNCHANGED_STUB。
    let (pages, lines, first) = read_all_pages(&read, &context, "short.log").await;
    assert!(
        first.contains("\n\n[Showing lines 1-2000 of 5000. Use offset=2001 to continue.]"),
        "{first}"
    );
    assert!(pages > 1);
    assert_eq!(lines.join("\n"), short);
}

#[tokio::test]
async fn byte_range_is_rejected_when_the_file_must_stream() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("huge.log");
    let mut content = String::new();
    for line in 1..=4_000 {
        content.push_str(&format!("line {line:04} {}\n", "x".repeat(60)));
    }
    assert!(content.len() > 256 * 1024);
    fs::write(&path, content).unwrap();
    let read = create_read_tool_definition(directory.path().to_string_lossy(), None);
    let result = execute(
        &read,
        json!({
            "path": "huge.log",
            "offset": 1,
            "limit": 1,
            "byteStart": 0,
            "byteEnd": 10,
        }),
        &TestContext::new(directory.path()),
    )
    .await
    .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert_eq!(result.structured_content, Some(json!(null)));
    assert_eq!(result.details["code"], json!("invalid_byte_range"));
    assert_eq!(
        text_output(&result),
        "byteStart and byteEnd are not supported when the file is too large to buffer."
    );
}
