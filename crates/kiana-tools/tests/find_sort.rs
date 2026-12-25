use crate::search_shell_test_support;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use filetime::{FileTime, set_file_mtime};
#[cfg(unix)]
use kiana_tools::find::parse_find_sort;
use kiana_tools::find::{
    FindGlobOptions, FindOperations, FindSortOrder, FindToolOptions, create_find_tool_definition,
};
use kiana_tools::read::ToolOperationError;
#[cfg(unix)]
use search_shell_test_support::with_fake_tool;
use search_shell_test_support::{TestContext, execute, text_output};
#[cfg(unix)]
use serde_json::Value;
use serde_json::json;
use tempfile::TempDir;

#[cfg(unix)]
const FAKE_FD: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$FIND_SORT_ARGV"
limit=3
while [ "$1" != "--" ]; do
  if [ "$1" = "--max-results" ]; then
    limit="$2"
    shift
  fi
  shift
done
for name in a-old.txt z-new.txt b-new.txt; do
  [ "$limit" -gt 0 ] || break
  printf '%s/%s\n' "$3" "$name"
  limit=$((limit-1))
done
"#;

fn files() -> TempDir {
    let temp = TempDir::new().unwrap();
    for (name, seconds) in [
        ("a-old.txt", 1_700_000_000),
        ("b-new.txt", 1_700_000_100),
        ("z-new.txt", 1_700_000_100),
    ] {
        let path = temp.path().join(name);
        fs::write(&path, name).unwrap();
        set_file_mtime(&path, FileTime::from_unix_time(seconds, 0)).unwrap();
    }
    temp
}

#[cfg(unix)]
async fn find_with_fd(
    options: FindToolOptions,
    params: Value,
    repeat: bool,
) -> (String, Vec<String>) {
    let temp = files();
    let argv = temp.path().join("fd.argv");
    let definition = create_find_tool_definition(temp.path().to_string_lossy(), Some(options));
    let ctx = TestContext::new(temp.path());
    let text = with_fake_tool(
        "fd",
        FAKE_FD,
        &[("FIND_SORT_ARGV", argv.to_string_lossy().into_owned())],
        || async {
            let first = execute(&definition, params.clone(), &ctx).await.unwrap();
            if repeat {
                let second = execute(&definition, params, &ctx).await.unwrap();
                assert_eq!(
                    text_output(&first).as_bytes(),
                    text_output(&second).as_bytes()
                );
                assert_eq!(first.details, second.details);
            }
            text_output(&first)
        },
    )
    .await;
    let argv = fs::read_to_string(argv)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    (text, argv)
}

#[cfg(unix)]
#[tokio::test]
async fn find_sort_defaults_to_mtime_with_path_tiebreak_and_stable_bytes() {
    let (text, _) = find_with_fd(
        FindToolOptions::default(),
        json!({ "pattern": "*.txt" }),
        true,
    )
    .await;
    assert_eq!(text, "b-new.txt\nz-new.txt\na-old.txt");
}

#[cfg(unix)]
#[tokio::test]
async fn find_sort_mtime_sorts_before_limit_and_omits_fd_max_results() {
    let (text, argv) = find_with_fd(
        FindToolOptions::default(),
        json!({ "pattern": "*.txt", "limit": 2 }),
        false,
    )
    .await;
    assert_eq!(
        text,
        "b-new.txt\nz-new.txt\n\n[2 results limit reached. Use limit=4 for more, or refine pattern]"
    );
    assert!(!argv.iter().any(|arg| arg == "--max-results"));
}

#[cfg(unix)]
#[tokio::test]
async fn find_sort_path_uses_lexical_order_and_passes_fd_max_results() {
    let (sort, diagnostic) = parse_find_sort(Some("path"));
    assert_eq!(sort, FindSortOrder::Path);
    assert!(diagnostic.is_none());
    let (text, argv) = find_with_fd(
        FindToolOptions {
            sort,
            ..Default::default()
        },
        json!({ "pattern": "*.txt" }),
        false,
    )
    .await;
    assert_eq!(text, "a-old.txt\nb-new.txt\nz-new.txt");
    assert!(
        argv.windows(2)
            .any(|args| args == ["--max-results", "1000"])
    );
}

#[cfg(unix)]
#[tokio::test]
async fn find_sort_scan_overflow_uses_path_order_and_one_diagnostic() {
    let (text, argv) = find_with_fd(
        FindToolOptions {
            max_scan_entries: 1,
            ..Default::default()
        },
        json!({ "pattern": "*.txt", "limit": 2 }),
        false,
    )
    .await;
    assert!(text.starts_with("a-old.txt\nb-new.txt\n\n["));
    assert_eq!(text.matches("tools.find.maxScanEntries (1)").count(), 1);
    assert!(!argv.iter().any(|arg| arg == "--max-results"));
}

#[cfg(unix)]
#[tokio::test]
async fn find_sort_invalid_value_reports_one_diagnostic_and_falls_back_to_mtime() {
    assert_eq!(parse_find_sort(None), (FindSortOrder::Mtime, None));
    assert_eq!(parse_find_sort(Some("mtime")), (FindSortOrder::Mtime, None));
    let (sort, diagnostic) = parse_find_sort(Some("bogus"));
    let diagnostic = diagnostic.unwrap();
    assert!(diagnostic.contains("tools.find.sort"));
    assert!(diagnostic.contains("\"bogus\""));
    assert!(diagnostic.contains("Using \"mtime\""));
    let (text, _) = find_with_fd(
        FindToolOptions {
            sort,
            ..Default::default()
        },
        json!({ "pattern": "*.txt" }),
        false,
    )
    .await;
    assert_eq!(text, "b-new.txt\nz-new.txt\na-old.txt");
}

struct UnsortedOperations;

#[async_trait]
impl FindOperations for UnsortedOperations {
    async fn exists(&self, _path: &Path) -> Result<bool, ToolOperationError> {
        Ok(true)
    }

    async fn glob(
        &self,
        _pattern: &str,
        cwd: &Path,
        options: FindGlobOptions,
    ) -> Result<Vec<String>, ToolOperationError> {
        assert_eq!(options.limit, f64::INFINITY);
        Ok(vec![
            "a-old.txt".to_string(),
            cwd.join("z-new.txt").to_string_lossy().into_owned(),
            "b-new.txt".to_string(),
        ])
    }
}

#[tokio::test]
async fn find_sort_custom_operations_sort_before_limiting_in_both_modes() {
    let temp = files();
    let ctx = TestContext::new(temp.path());
    for (sort, expected) in [
        (FindSortOrder::Mtime, "b-new.txt\nz-new.txt"),
        (FindSortOrder::Path, "a-old.txt\nb-new.txt"),
    ] {
        let definition = create_find_tool_definition(
            temp.path().to_string_lossy(),
            Some(FindToolOptions {
                operations: Some(Arc::new(UnsortedOperations)),
                sort,
                ..Default::default()
            }),
        );
        let result = execute(&definition, json!({ "pattern": "*.txt", "limit": 2 }), &ctx)
            .await
            .unwrap();
        assert_eq!(text_output(&result).split_once("\n\n").unwrap().0, expected);
    }
}
