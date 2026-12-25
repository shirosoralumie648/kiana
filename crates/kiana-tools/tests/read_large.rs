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
