//! `core/tools/find.ts` 的移植测试。
//!
//! TS 参考：`test/tools.test.ts` 的 "find tool" 与 "tool cwd resolution" 段、
//! `test/suite/regressions/6104-find-root-relativization.test.ts`（表驱动）、
//! `3302-find-path-glob.test.ts` / `3303-find-nested-gitignore.test.ts` 的 argv 形状
//! （真实 `fd` 的 gitignore 行为由外部二进制的黄金用例覆盖）。
//! 黄金文件由 TS 参考生成（`tests/fixtures/search-shell/behavior.golden.json`）。

use crate::search_shell_test_support;

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use kiana_ai::types::JsonValue;
#[cfg(unix)]
use kiana_ext_api::events::FindToolResultEvent;
use kiana_ext_api::tool_types::ToolDefinition;
#[cfg(unix)]
use kiana_tools::find::FindSortOrder;
use kiana_tools::find::{
    FindGlobOptions, FindOperations, FindToolOptions, POSIX_PATH, WINDOWS_PATH,
    create_find_tool_definition, find_tool_system_prompt_contribution, relativize_find_result_path,
};
use kiana_tools::read::ToolOperationError;
use serde_json::json;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

#[cfg(unix)]
use search_shell_test_support::with_fake_tool;
use search_shell_test_support::{TestContext, execute, execute_with_signal, golden, text_output};

/// 假的 `fd`：`$last` 是工具传入的搜索目录。
#[cfg(unix)]
const FAKE_FD: &str = r#"#!/bin/sh
for last; do :; done
if [ -n "$FAKE_FD_ARGV_FILE" ]; then
  printf '%s\n' "$@" > "$FAKE_FD_ARGV_FILE"
fi
max_results=0
previous=""
for arg in "$@"; do
  if [ "$previous" = "--max-results" ]; then
    max_results="${arg%.*}"
  fi
  previous="$arg"
done
mode="${FAKE_FD_MODE:-files}"
case "$mode" in
  error) echo "fake fd failure" >&2; exit 2 ;;
  partial) echo "alpha.txt"; echo "fake fd failure" >&2; exit 2 ;;
  signalled) echo "alpha.txt"; kill -KILL "$$" ;;
  partial-sensitive) printf '%s\000%s\000' "$last/secrets/hidden.txt" "$last/public.txt"; echo "fake fd failure at $last/secrets/private.txt" >&2; exit 2 ;;
  filtered)
    printf '%s\000' "$last/secrets/hidden
fragment.txt" "$last/public.txt"
    exit 0 ;;
  non-utf8)
    # 非 UTF-8 文件名（Linux 上合法）：fd 原样打印路径字节。后面跟足够多的输出，
    # 任何提前停止读取的实现都会让 fd 阻塞在写端（管道容量约 64 KiB）。
    printf 'bad\377.txt\n'
    i=1
    while [ "$i" -le 10000 ]; do
      printf 'ok-%05d.txt\n' "$i"
      i=$((i+1))
    done
    exit 0 ;;
  big-lines)
    i=1
    while [ "$i" -le 10 ]; do
      printf '%s-%d.txt\n' "$(printf 'z%.0s' $(seq 1 6000))" "$i"
      i=$((i+1))
    done
    exit "${FAKE_FD_EXIT:-0}" ;;
esac
if [ -n "$FAKE_FD_OUTPUT" ]; then
  count=0
  printf '%s\n' "$FAKE_FD_OUTPUT" | while IFS= read -r line; do
    if [ "$max_results" -gt 0 ] && [ "$count" -ge "$max_results" ]; then
      break
    fi
    printf '%s\n' "$line"
    count=$((count+1))
  done
  exit "${FAKE_FD_EXIT:-0}"
fi
printf '%s\n' "alpha.txt" "beta.txt"
"#;

fn find_definition(
    cwd: impl Into<String>,
    operations: Option<Arc<dyn FindOperations>>,
) -> ToolDefinition {
    create_find_tool_definition(
        cwd,
        Some(FindToolOptions {
            operations,
            ..Default::default()
        }),
    )
}

fn details(result: &kiana_agent_core::AgentToolResult<JsonValue>) -> JsonValue {
    result.details.clone()
}

#[cfg(unix)]
#[tokio::test]
async fn find_path_filter_hides_denied_paths_before_the_result_limit() {
    let temp = TempDir::new().unwrap();
    let secrets = temp.path().join("secrets");
    let definition = create_find_tool_definition(
        temp.path().to_string_lossy(),
        Some(FindToolOptions {
            path_filter: Some(Arc::new(move |path| !path.starts_with(&secrets))),
            ..Default::default()
        }),
    );
    let ctx = TestContext::new(temp.path());
    with_fake_tool(
        "fd",
        FAKE_FD,
        &[("FAKE_FD_MODE", "filtered".to_string())],
        || async {
            let result = execute(
                &definition,
                json!({ "pattern": "*", "path": ".", "limit": 1 }),
                &ctx,
            )
            .await
            .unwrap();
            let text = text_output(&result);
            assert!(text.starts_with("public.txt\n"));
            assert!(!text.contains("secrets"));
            assert!(!text.contains("fragment.txt"));

            let error = execute(
                &definition,
                json!({ "pattern": "*", "path": "secrets" }),
                &ctx,
            )
            .await
            .unwrap_err();
            assert_eq!(error.message, "Permission denied: search path is blocked.");
        },
    )
    .await;
}

#[cfg(unix)]
fn argv(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .expect("argv file")
        .lines()
        .map(str::to_string)
        .collect()
}

/// issue #6104 的表驱动用例（`node:path` 的 posix/win32 两个实现）。
#[test]
fn relativizes_root_search_paths_like_ts() {
    let win32 =
        |result: &str, search: &str| relativize_find_result_path(result, search, &WINDOWS_PATH);
    let posix =
        |result: &str, search: &str| relativize_find_result_path(result, search, &POSIX_PATH);

    // Windows drive root。
    assert_eq!(
        win32("I:\\AI\\Models\\TextGen\\gemma4\\", "I:\\"),
        "AI/Models/TextGen/gemma4/"
    );
    assert_eq!(
        win32("I:/AI/Models/TextGen/gemma4/", "I:\\"),
        "AI/Models/TextGen/gemma4/"
    );
    assert_eq!(win32("I:\\AI\\Models\\", "I:\\AI"), "Models/");
    assert_eq!(
        win32("I:\\AI\\Models2\\file.txt", "I:\\AI\\Models"),
        "../Models2/file.txt"
    );
    assert_eq!(
        win32("AI\\Models\\TextGen\\gemma4\\", "I:\\"),
        "AI/Models/TextGen/gemma4/"
    );

    // POSIX root。
    assert_eq!(posix("/home/user/file.txt", "/"), "home/user/file.txt");
    assert_eq!(posix("/home/user/project/", "/"), "home/user/project/");
    assert_eq!(posix("/home/user/file\\", "/home/user"), "file\\");

    // 搜索路径之外的绝对结果回落到 path.relative。
    assert_eq!(
        posix("/tmp/results/file.txt", "/workspace/project"),
        "../../tmp/results/file.txt"
    );
    assert_eq!(
        posix("/tmp/results/dir/", "/workspace/project"),
        "../../tmp/results/dir/"
    );
}

/// 回归：win32 UNC 路径的 root 是 `\\server`（Node 的 `win32.relative` 去掉前导
/// `\\` 后按组件比较）。不同 server 是不同 root，返回绝对目标；同一 server 的不同
/// share 仍按段计算相对路径。黄金文件由 `node:path.win32` 逐字生成。
#[test]
fn win32_unc_relativization_matches_node() {
    let fixture: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("fixtures/search-shell/win32-relativize.json"))
            .expect("valid win32 fixture");
    assert!(fixture.len() > 400);
    for case in fixture {
        let result_path = case["result"].as_str().expect("result");
        let search_path = case["search"].as_str().expect("search");
        let expected = case["expected"].as_str().expect("expected");
        assert_eq!(
            relativize_find_result_path(result_path, search_path, &WINDOWS_PATH),
            expected,
            "relativize({result_path:?}, {search_path:?})"
        );
    }
}

#[derive(Clone, Default)]
struct FixedOps {
    paths: Vec<String>,
    exists: bool,
    glob_error: Option<String>,
}

#[async_trait]
impl FindOperations for FixedOps {
    async fn exists(&self, _absolute_path: &Path) -> Result<bool, ToolOperationError> {
        Ok(self.exists)
    }

    async fn glob(
        &self,
        _pattern: &str,
        _cwd: &Path,
        _options: FindGlobOptions,
    ) -> Result<Vec<String>, ToolOperationError> {
        match &self.glob_error {
            Some(message) => Err(ToolOperationError {
                message: message.clone(),
                code: None,
            }),
            None => Ok(self.paths.clone()),
        }
    }
}

#[tokio::test]
async fn relativizes_custom_glob_results_against_a_root_search_path() {
    let definition = find_definition(
        "/",
        Some(Arc::new(FixedOps {
            exists: true,
            paths: vec![
                "/home/user/project/".to_string(),
                "/home/user/project/file.txt".to_string(),
            ],
            glob_error: None,
        })),
    );
    // TS 的回归测试传 `{} as ctx`；Rust 用空 cwd 的上下文等价。
    let result = execute(
        &definition,
        json!({ "pattern": "**" }),
        &TestContext::new(""),
    )
    .await
    .expect("execute");
    let expected = &golden()["find_custom_glob_root"];
    assert_eq!(text_output(&result), expected["text"].as_str().unwrap());
    assert_eq!(details(&result), expected["details"]);
}

#[tokio::test]
async fn custom_operations_enforce_the_result_limit() {
    let temp = TempDir::new().expect("temp");
    let definition = find_definition(
        temp.path().to_string_lossy().into_owned(),
        Some(Arc::new(FixedOps {
            exists: true,
            paths: vec![
                "a.txt".to_string(),
                "b.txt".to_string(),
                "c.txt".to_string(),
            ],
            glob_error: None,
        })),
    );
    let result = execute(
        &definition,
        json!({ "pattern": "*.txt", "limit": 2 }),
        &TestContext::new(temp.path()),
    )
    .await
    .expect("execute");
    assert_eq!(
        text_output(&result),
        "a.txt\nb.txt\n\n[2 results limit reached. Use limit=4 for more, or refine pattern]"
    );
    assert_eq!(details(&result), json!({ "resultLimitReached": 2 }));
}

#[tokio::test]
async fn custom_operations_report_path_not_found() {
    let temp = TempDir::new().expect("temp");
    let definition = find_definition(
        temp.path().to_string_lossy().into_owned(),
        Some(Arc::new(FixedOps {
            exists: false,
            ..FixedOps::default()
        })),
    );
    let missing = temp.path().join("missing");
    let error = execute(
        &definition,
        json!({ "pattern": "*.txt", "path": missing.to_string_lossy() }),
        &TestContext::new(temp.path()),
    )
    .await
    .expect_err("must fail");
    assert_eq!(
        error.message,
        format!("Path not found: {}", missing.to_string_lossy())
    );
}

#[tokio::test]
async fn custom_operations_errors_propagate() {
    let temp = TempDir::new().expect("temp");
    let definition = find_definition(
        temp.path().to_string_lossy().into_owned(),
        Some(Arc::new(FixedOps {
            exists: true,
            glob_error: Some("glob exploded".to_string()),
            ..FixedOps::default()
        })),
    );
    let error = execute(
        &definition,
        json!({ "pattern": "*.txt" }),
        &TestContext::new(temp.path()),
    )
    .await
    .expect_err("must fail");
    assert_eq!(error.message, "glob exploded");
}

#[tokio::test]
async fn custom_operations_reject_abort_at_each_checkpoint() {
    let temp = TempDir::new().expect("temp");
    let definition = find_definition(
        temp.path().to_string_lossy().into_owned(),
        Some(Arc::new(FixedOps {
            exists: true,
            ..FixedOps::default()
        })),
    );
    let signal = CancellationToken::new();
    signal.cancel();
    let error = execute_with_signal(
        &definition,
        json!({ "pattern": "*.txt" }),
        &signal,
        &TestContext::new(temp.path()),
    )
    .await
    .expect_err("must abort");
    assert_eq!(error.message, "Operation aborted");
}

#[cfg(unix)]
#[tokio::test]
async fn fd_branch_relativizes_absolute_output() {
    let temp = TempDir::new().expect("temp");
    let definition = find_definition(temp.path().to_string_lossy().into_owned(), None);
    let output = format!(
        "{}/alpha.txt\n{}/beta.txt",
        temp.path().to_string_lossy(),
        temp.path().to_string_lossy()
    );
    let result = with_fake_tool(
        "fd",
        FAKE_FD,
        &[
            ("FAKE_FD_MODE", "files".to_string()),
            ("FAKE_FD_OUTPUT", output),
        ],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let expected = &golden()["find_fd"];
    assert_eq!(text_output(&result), expected["text"].as_str().unwrap());
    assert_eq!(details(&result), expected["details"]);
}

#[cfg(unix)]
#[tokio::test]
async fn fd_branch_reports_the_limit_with_a_hint() {
    let temp = TempDir::new().expect("temp");
    let definition = find_definition(temp.path().to_string_lossy().into_owned(), None);
    let output = format!(
        "{0}/alpha.txt\n{0}/beta.txt\n{0}/gamma.txt",
        temp.path().to_string_lossy()
    );
    let result = with_fake_tool(
        "fd",
        FAKE_FD,
        &[
            ("FAKE_FD_MODE", "files".to_string()),
            ("FAKE_FD_OUTPUT", output),
        ],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt", "limit": 2 }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    assert_eq!(
        text_output(&result),
        "alpha.txt\nbeta.txt\n\n[2 results limit reached. Use limit=4 for more, or refine pattern]"
    );
    assert_eq!(details(&result), json!({ "resultLimitReached": 2 }));
}

#[cfg(unix)]
#[tokio::test]
async fn fd_argv_uses_full_path_and_double_star_for_slash_patterns() {
    let temp = TempDir::new().expect("temp");
    let search = temp.path().join("project");
    std::fs::create_dir_all(&search).expect("mkdir");
    let argv_file = temp.path().join("argv.txt");
    let definition = find_definition(search.to_string_lossy().into_owned(), None);
    with_fake_tool(
        "fd",
        FAKE_FD,
        &[(
            "FAKE_FD_ARGV_FILE",
            argv_file.to_string_lossy().into_owned(),
        )],
        || async {
            execute(
                &definition,
                json!({ "pattern": "src/**/*.spec.ts" }),
                &TestContext::new(&search),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let mut expected: Vec<String> = [
        "--glob",
        "--color=never",
        "--hidden",
        "--no-require-git",
        "--full-path",
        "--",
        "**/src/**/*.spec.ts",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    expected.push(search.to_string_lossy().into_owned());
    assert_eq!(argv(&argv_file), expected);
}

#[cfg(unix)]
#[tokio::test]
async fn fd_argv_does_not_early_limit_path_sorted_basename_matches() {
    let temp = TempDir::new().expect("temp");
    let argv_file = temp.path().join("argv.txt");
    let definition = create_find_tool_definition(
        temp.path().to_string_lossy(),
        Some(FindToolOptions {
            sort: FindSortOrder::Path,
            ..Default::default()
        }),
    );
    with_fake_tool(
        "fd",
        FAKE_FD,
        &[(
            "FAKE_FD_ARGV_FILE",
            argv_file.to_string_lossy().into_owned(),
        )],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt", "limit": 2.5 }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let mut expected: Vec<String> = [
        "--glob",
        "--color=never",
        "--hidden",
        "--no-require-git",
        "--",
        "*.txt",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    expected.push(temp.path().to_string_lossy().into_owned());
    assert_eq!(argv(&argv_file), expected);
}

#[cfg(unix)]
#[tokio::test]
async fn path_sort_orders_oversubscribed_results_before_applying_output_limit() {
    let temp = TempDir::new().expect("temp");
    let definition = create_find_tool_definition(
        temp.path().to_string_lossy(),
        Some(FindToolOptions {
            sort: FindSortOrder::Path,
            max_scan_entries: 4,
            ..Default::default()
        }),
    );
    let result = with_fake_tool(
        "fd",
        FAKE_FD,
        &[(
            "FAKE_FD_OUTPUT",
            "z.txt\ny.txt\nf.txt\nb.txt\na.txt\ne.txt".to_string(),
        )],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt", "limit": 2 }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;

    let output = text_output(&result);
    assert!(
        output.starts_with("a.txt\nb.txt\n\n[2 results limit reached"),
        "{output}"
    );
    assert!(output.contains("maxScanEntries (4)"), "{output}");
    assert_eq!(result.details["resultLimitReached"], json!(2));
}

#[cfg(unix)]
#[tokio::test]
async fn path_sort_preserves_all_matches_when_output_limit_exceeds_scan_cap() {
    let temp = TempDir::new().expect("temp");
    let definition = create_find_tool_definition(
        temp.path().to_string_lossy(),
        Some(FindToolOptions {
            sort: FindSortOrder::Path,
            max_scan_entries: 4,
            ..Default::default()
        }),
    );
    let result = with_fake_tool(
        "fd",
        FAKE_FD,
        &[(
            "FAKE_FD_OUTPUT",
            "z.txt\ny.txt\nf.txt\nb.txt\na.txt\ne.txt".to_string(),
        )],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt", "limit": 10 }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;

    assert_eq!(
        text_output(&result),
        "a.txt\nb.txt\ne.txt\nf.txt\ny.txt\nz.txt\n\n[Find exceeded tools.find.maxScanEntries (4). Applied path order before the requested result limit]"
    );
    assert_eq!(result.details, json!(null));
}

#[cfg(unix)]
#[tokio::test]
async fn fd_argv_drops_no_require_git_inside_a_git_repository() {
    let temp = TempDir::new().expect("temp");
    std::fs::create_dir_all(temp.path().join(".git")).expect("mkdir .git");
    std::fs::write(temp.path().join(".git/HEAD"), "ref: refs/heads/main\n").expect("git HEAD");
    let argv_file = temp.path().join("argv.txt");
    let definition = find_definition(temp.path().to_string_lossy().into_owned(), None);
    with_fake_tool(
        "fd",
        FAKE_FD,
        &[(
            "FAKE_FD_ARGV_FILE",
            argv_file.to_string_lossy().into_owned(),
        )],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let argv = argv(&argv_file);
    assert!(!argv.iter().any(|arg| arg == "--no-require-git"));
    assert_eq!(&argv[..3], ["--glob", "--color=never", "--hidden"]);
}

#[cfg(unix)]
#[tokio::test]
async fn fd_error_without_output_is_an_error() {
    let temp = TempDir::new().expect("temp");
    let definition = find_definition(temp.path().to_string_lossy().into_owned(), None);
    let error = with_fake_tool(
        "fd",
        FAKE_FD,
        &[("FAKE_FD_MODE", "error".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "[" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect_err("must fail")
        },
    )
    .await;
    assert_eq!(error.message, "fake fd failure");
}

#[cfg(unix)]
#[tokio::test]
async fn fd_error_with_output_keeps_the_results() {
    let temp = TempDir::new().expect("temp");
    let definition = find_definition(temp.path().to_string_lossy().into_owned(), None);
    let complete = with_fake_tool(
        "fd",
        FAKE_FD,
        &[("FAKE_FD_OUTPUT", "alpha.txt".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("successful search")
        },
    )
    .await;
    assert_eq!(text_output(&complete), "alpha.txt");
    assert_eq!(complete.details, JsonValue::Null);
    assert!(complete.structured_content.is_none());

    let result = with_fake_tool(
        "fd",
        FAKE_FD,
        &[("FAKE_FD_MODE", "partial".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    assert_eq!(
        text_output(&result),
        "alpha.txt\n\n[Search failed after finding results; results may be incomplete]"
    );
    assert_eq!(result.details, json!({ "isPartial": true }));
    assert_eq!(
        result.structured_content,
        Some(json!({ "isPartial": true }))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn fd_partial_error_preserves_path_sort_scan_cap_and_limit_count() {
    let temp = TempDir::new().expect("temp");
    let definition = create_find_tool_definition(
        temp.path().to_string_lossy(),
        Some(FindToolOptions {
            sort: FindSortOrder::Path,
            max_scan_entries: 4,
            ..Default::default()
        }),
    );
    let result = with_fake_tool(
        "fd",
        FAKE_FD,
        &[
            (
                "FAKE_FD_OUTPUT",
                "z.txt\ny.txt\nf.txt\nb.txt\na.txt\ne.txt".to_string(),
            ),
            ("FAKE_FD_EXIT", "2".to_string()),
        ],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt", "limit": 2 }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("keep and sort matches before reporting a partial result")
        },
    )
    .await;
    let output = text_output(&result);
    assert!(
        output.starts_with("a.txt\nb.txt\n\n[2 results limit reached"),
        "{output}"
    );
    assert!(output.contains("maxScanEntries (4)"), "{output}");
    assert!(output.contains("results may be incomplete"), "{output}");
    assert_eq!(result.details["resultLimitReached"], json!(2));
    assert_eq!(result.details["isPartial"], json!(true));
    assert_eq!(result.structured_content, Some(result.details.clone()));

    let typed_event: FindToolResultEvent = serde_json::from_value(json!({
        "type": "tool_result",
        "toolCallId": "partial-find",
        "input": { "pattern": "*.txt", "limit": 2 },
        "content": result.content.clone(),
        "structuredContent": result.structured_content.clone(),
        "isError": false,
        "toolName": "find",
        "details": result.details.clone()
    }))
    .expect("typed find result event accepts partial metadata");
    assert_eq!(typed_event.structured_content, Some(result.details.clone()));
    assert_eq!(
        typed_event.details.as_ref().unwrap().result_limit_reached,
        Some(2.0)
    );
    let round_trip = serde_json::to_value(typed_event).expect("serialize typed find event");
    assert_eq!(round_trip["structuredContent"], result.details);
    assert_eq!(round_trip["details"], json!({ "resultLimitReached": 2 }));
}

#[cfg(unix)]
#[tokio::test]
async fn fd_partial_error_does_not_expose_filtered_stderr_paths() {
    let temp = TempDir::new().expect("temp");
    let secret_root = temp.path().join("secrets");
    let definition = create_find_tool_definition(
        temp.path().to_string_lossy(),
        Some(FindToolOptions {
            path_filter: Some(Arc::new(move |path| !path.starts_with(&secret_root))),
            ..Default::default()
        }),
    );
    let result = with_fake_tool(
        "fd",
        FAKE_FD,
        &[("FAKE_FD_MODE", "partial-sensitive".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("retain allowed match without displaying filtered stderr path")
        },
    )
    .await;
    let output = text_output(&result);
    assert!(output.starts_with(
        "public.txt\n\n[Search failed after finding results; results may be incomplete]"
    ));
    assert!(!output.contains("secrets"));
    assert!(!output.contains("private.txt"));
    assert_eq!(result.details["isPartial"], json!(true));
    assert_eq!(result.structured_content, Some(result.details.clone()));
}

#[cfg(unix)]
#[tokio::test]
async fn fd_failure_with_all_paths_blocked_hides_stderr_and_stays_an_error() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_owned();
    let definition = create_find_tool_definition(
        temp.path().to_string_lossy(),
        Some(FindToolOptions {
            path_filter: Some(Arc::new(move |path| path == root.as_path())),
            ..Default::default()
        }),
    );
    let error = with_fake_tool(
        "fd",
        FAKE_FD,
        &[("FAKE_FD_MODE", "partial-sensitive".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect_err("no allowed matches")
        },
    )
    .await;
    assert_eq!(error.message, "fd exited with code 2");
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_while_accepting_a_match_takes_priority_over_fd_failure() {
    let temp = TempDir::new().unwrap();
    let signal = CancellationToken::new();
    let cancel = signal.clone();
    let definition = create_find_tool_definition(
        temp.path().to_string_lossy(),
        Some(FindToolOptions {
            path_filter: Some(Arc::new(move |path| {
                if path.ends_with("public.txt") {
                    cancel.cancel();
                }
                true
            })),
            ..Default::default()
        }),
    );
    let error = with_fake_tool(
        "fd",
        FAKE_FD,
        &[("FAKE_FD_MODE", "partial-sensitive".to_string())],
        || async {
            execute_with_signal(
                &definition,
                json!({ "pattern": "*.txt" }),
                &signal,
                &TestContext::new(temp.path()),
            )
            .await
            .expect_err("cancelled after receiving matches")
        },
    )
    .await;
    assert_eq!(error.message, "Operation aborted");
}

/// 回归：`fd` 会原样打印非 UTF-8 文件名（Linux 上合法）。TS 的 readline 用 `StringDecoder`
/// 把非法字节替换为 U+FFFD 后继续；`BufReader::lines()` 会在第一行直接报错，若据此停止读取，
/// 后续结果丢失，且 `fd` 写满管道后 `child.wait()` 永久阻塞。
#[cfg(unix)]
#[tokio::test]
async fn fd_output_with_invalid_utf8_is_decoded_lossily_and_fully_read() {
    let temp = TempDir::new().expect("temp");
    let definition = find_definition(temp.path().to_string_lossy().into_owned(), None);
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        with_fake_tool(
            "fd",
            FAKE_FD,
            &[("FAKE_FD_MODE", "non-utf8".to_string())],
            || async {
                execute(
                    &definition,
                    json!({ "pattern": "*.txt", "limit": 6000 }),
                    &TestContext::new(temp.path()),
                )
                .await
            },
        ),
    )
    .await
    .expect("find must not deadlock on non-UTF-8 output")
    .expect("execute");

    let output = text_output(&result);
    assert!(
        output.starts_with("bad\u{FFFD}.txt\nok-00001.txt\n"),
        "output: {}",
        &output[..output.len().min(120)]
    );
    assert!(
        output.contains("50.0KB limit reached"),
        "len={} tail={:?}",
        output.len(),
        &output[output.len().saturating_sub(200)..]
    );
    assert!(output.contains("tools.find.maxScanEntries (10000)"));
}

/// 回归：details 的键序须与 TS 的赋值顺序一致（`resultLimitReached` → `truncation`），
/// 而不是 `FindToolDetails` 的结构体字段序。
#[cfg(unix)]
#[tokio::test]
async fn details_key_order_matches_ts_when_limit_and_truncation_both_hit() {
    let temp = TempDir::new().expect("temp");
    let definition = find_definition(temp.path().to_string_lossy().into_owned(), None);
    let result = with_fake_tool(
        "fd",
        FAKE_FD,
        &[("FAKE_FD_MODE", "big-lines".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt", "limit": 9 }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let details = result.details.as_object().expect("details object");
    assert_eq!(
        details.keys().map(String::as_str).collect::<Vec<_>>(),
        ["resultLimitReached", "truncation"]
    );
    assert_eq!(details["resultLimitReached"], json!(9));
}

#[cfg(unix)]
#[tokio::test]
async fn failed_fd_keeps_byte_truncation_and_appends_the_partial_notice() {
    let temp = TempDir::new().unwrap();
    let definition = find_definition(temp.path().to_string_lossy().into_owned(), None);
    let result = with_fake_tool(
        "fd",
        FAKE_FD,
        &[
            ("FAKE_FD_MODE", "big-lines".to_string()),
            ("FAKE_FD_EXIT", "2".to_string()),
        ],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt", "limit": 9 }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("keep truncated matches")
        },
    )
    .await;
    let output = text_output(&result);
    let truncation = &result.details["truncation"];
    assert_eq!(truncation["truncated"], json!(true));
    assert_eq!(truncation["maxBytes"], json!(51200));
    assert_eq!(truncation["outputLines"], json!(8));
    assert!(output.starts_with(truncation["content"].as_str().unwrap()));
    assert!(output.contains("50.0KB limit reached"));
    assert!(output.ends_with("[Search failed after finding results; results may be incomplete]"));
    assert_eq!(result.details["resultLimitReached"], json!(9));
    assert_eq!(result.details["isPartial"], json!(true));
    assert_eq!(result.structured_content, Some(result.details.clone()));
}

#[cfg(unix)]
#[tokio::test]
async fn fd_killed_by_signal_after_output_is_partial_without_user_cancellation() {
    let temp = TempDir::new().unwrap();
    let definition = find_definition(temp.path().to_string_lossy().into_owned(), None);
    let result = with_fake_tool(
        "fd",
        FAKE_FD,
        &[("FAKE_FD_MODE", "signalled".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "*.txt" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("signal without cancellation keeps visible matches")
        },
    )
    .await;
    assert_eq!(
        text_output(&result),
        "alpha.txt\n\n[Search failed after finding results; results may be incomplete]"
    );
    assert_eq!(result.details, json!({ "isPartial": true }));
    assert_eq!(result.structured_content, Some(result.details.clone()));
}

/// 自定义操作还 pending 时中止必须立即 reject（TS 在 execute 开头就注册 onAbort）。
struct SlowOps;

#[async_trait]
impl FindOperations for SlowOps {
    async fn exists(&self, _absolute_path: &Path) -> Result<bool, ToolOperationError> {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        Ok(true)
    }

    async fn glob(
        &self,
        _pattern: &str,
        _cwd: &Path,
        _options: FindGlobOptions,
    ) -> Result<Vec<String>, ToolOperationError> {
        Ok(Vec::new())
    }
}

#[tokio::test]
async fn abort_interrupts_pending_custom_operations() {
    let temp = TempDir::new().expect("temp");
    let definition = find_definition(
        temp.path().to_string_lossy().into_owned(),
        Some(Arc::new(SlowOps)),
    );
    let signal = CancellationToken::new();
    let canceller = signal.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        canceller.cancel();
    });
    let error = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        execute_with_signal(
            &definition,
            json!({ "pattern": "*.txt" }),
            &signal,
            &TestContext::new(temp.path()),
        ),
    )
    .await
    .expect("abort must be observed while exists() is pending")
    .expect_err("must abort");
    assert_eq!(error.message, "Operation aborted");
}

#[cfg(unix)]
#[tokio::test]
async fn resolves_relative_to_project_root_not_context_cwd() {
    let temp = TempDir::new().expect("temp");
    let project = temp.path().join("project");
    let sub = project.join("sub");
    std::fs::create_dir_all(&sub).expect("mkdir");
    let argv_file = temp.path().join("argv.txt");
    let definition = find_definition(project.to_string_lossy(), None);
    with_fake_tool(
        "fd",
        FAKE_FD,
        &[(
            "FAKE_FD_ARGV_FILE",
            argv_file.to_string_lossy().into_owned(),
        )],
        || async {
            execute(
                &definition,
                json!({ "pattern": "ctx-cwd-find.txt" }),
                &TestContext::new(&sub),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let argv = argv(&argv_file);
    assert_eq!(
        argv.last().map(String::as_str),
        Some(project.to_string_lossy().as_ref())
    );
    // 默认输出（alpha.txt/beta.txt）相对搜索目录展示。
    assert_eq!(argv[argv.len() - 3], "--");
}

#[test]
fn contribution_schema_and_definition_match_ts() {
    let contribution = find_tool_system_prompt_contribution();
    assert_eq!(
        contribution.snippet,
        "Find files by glob pattern (respects .gitignore)"
    );
    let definition = create_find_tool_definition("/", None);
    assert_eq!(definition.name, "find");
    assert_eq!(definition.label, "find");
    assert_eq!(
        definition.prompt_snippet.as_deref(),
        Some(contribution.snippet)
    );
    assert_eq!(definition.constrained_sampling, None);
    assert_eq!(definition.parameters["required"], json!(["pattern"]));
    // TS 的 find 定义没有 promptGuidelines 属性（`undefined`）；contribution 常量是空数组。
    assert_eq!(definition.prompt_guidelines, None);
}

#[cfg(unix)]
mod issue_418 {
    use super::*;
    use kiana_core::config::OfflineOverride;
    use kiana_core::tools_manager::ToolsManagerEnv;
    use std::os::unix::fs::PermissionsExt;

    fn write_bin(dir: &Path, name: &str, script: &str) -> std::path::PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn find_with_tools_env(root: &Path, bin_dir: &Path) -> ToolDefinition {
        create_find_tool_definition(
            root.to_string_lossy(),
            Some(FindToolOptions {
                sort: FindSortOrder::Path,
                tools_env: Some(ToolsManagerEnv {
                    bin_dir: Some(bin_dir.to_path_buf()),
                    command_exists: Some(Arc::new(|_| false)),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        )
    }

    #[tokio::test]
    async fn find_uses_ripgrep_when_fd_is_missing_and_reports_both_when_absent() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        std::fs::write(root.join("a.ts"), "x").unwrap();
        std::fs::write(root.join("b.txt"), "x").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/c.ts"), "x").unwrap();

        let rg_script = r#"#!/bin/sh
for last; do :; done
printf '%s\n' "$last/b.txt" "$last/sub/c.ts" "$last/.git/config" "$last/a.ts"
"#;
        let fd_script = r#"#!/bin/sh
pattern=""
prev=""
for arg in "$@"; do
  pattern="$prev"
  prev="$arg"
done
last="$prev"
case "$pattern" in
  *.ts) printf '%s\n' "$last/sub/c.ts" "$last/a.ts" ;;
  *.txt) printf '%s\n' "$last/b.txt" ;;
esac
"#;
        let with_rg = temp.path().join("bin-rg-only");
        write_bin(&with_rg, "rg", rg_script);
        let with_fd = temp.path().join("bin-both");
        write_bin(&with_fd, "fd", fd_script);
        write_bin(&with_fd, "rg", rg_script);
        let empty_bin = temp.path().join("bin-empty");
        std::fs::create_dir(&empty_bin).unwrap();

        let _offline = OfflineOverride::enable();
        let ctx = TestContext::new(root);
        let no_fd_def = find_with_tools_env(root, &with_rg);
        let fd_def = find_with_tools_env(root, &with_fd);
        let neither_def = find_with_tools_env(root, &empty_bin);

        let rg_result = execute(&no_fd_def, json!({ "pattern": "*.ts" }), &ctx)
            .await
            .unwrap();
        assert_eq!(text_output(&rg_result), "a.ts\nsub/c.ts");

        for pattern in ["*.ts", "*.txt"] {
            let with_fd_out = text_output(
                &execute(&fd_def, json!({ "pattern": pattern }), &ctx)
                    .await
                    .unwrap(),
            );
            let without_fd_1 = execute(&no_fd_def, json!({ "pattern": pattern }), &ctx)
                .await
                .unwrap();
            let without_fd_2 = execute(&no_fd_def, json!({ "pattern": pattern }), &ctx)
                .await
                .unwrap();
            assert_eq!(with_fd_out, text_output(&without_fd_1));
            assert_eq!(text_output(&without_fd_1), text_output(&without_fd_2));
            assert_eq!(without_fd_1.details, without_fd_2.details);
        }

        let error = execute(&neither_def, json!({ "pattern": "*.ts" }), &ctx)
            .await
            .expect_err("both missing must fail");
        assert_ne!(
            error.message,
            "fd is not available and could not be downloaded"
        );
        for needle in ["fd", "ripgrep", "apt", "ls tool"] {
            assert!(
                error.message.contains(needle),
                "missing {needle}: {}",
                error.message
            );
        }
    }

    #[tokio::test]
    async fn ripgrep_fallback_honours_path_filter_and_limit_notice() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let secrets = root.join("secrets");
        std::fs::create_dir(&secrets).unwrap();
        let rg_script = format!(
            "#!/bin/sh\nprintf '%s\\0' '{}' '{}' '{}'\n",
            root.join("secrets/secret.ts\nbypass.ts").display(),
            root.join("b.ts").display(),
            root.join("a.ts").display(),
        );
        let bin_dir = root.join("bin-rg");
        write_bin(&bin_dir, "rg", &rg_script);
        let secret_filter_root = secrets.clone();
        let definition = create_find_tool_definition(
            root.to_string_lossy(),
            Some(FindToolOptions {
                sort: FindSortOrder::Path,
                path_filter: Some(Arc::new(move |path| !path.starts_with(&secret_filter_root))),
                tools_env: Some(ToolsManagerEnv {
                    bin_dir: Some(bin_dir),
                    command_exists: Some(Arc::new(|_| false)),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        );
        let _offline = OfflineOverride::enable();
        let result = execute(
            &definition,
            json!({ "pattern": "*.ts", "limit": 1 }),
            &TestContext::new(root),
        )
        .await
        .unwrap();
        let text = text_output(&result);
        assert!(!text.contains("secret.ts"), "{text}");
        assert!(
            text.starts_with("a.ts\n\n[1 results limit reached"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn ripgrep_fallback_treats_exit_one_without_stderr_as_empty_result_only() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("empty")).unwrap();

        let empty_rg_bin = root.join("bin-empty-rg");
        write_bin(&empty_rg_bin, "rg", "#!/bin/sh\nexit 1\n");

        let _offline = OfflineOverride::enable();
        let ctx = TestContext::new(root);
        let rg_def = find_with_tools_env(root, &empty_rg_bin);
        let result = execute(&rg_def, json!({ "pattern": "*.ts" }), &ctx)
            .await
            .expect("ripgrep exit 1 with empty stderr means no files found");
        assert_eq!(text_output(&result), "No files found matching pattern in .");
        assert_eq!(result.details, json!(null));

        // 路径过滤开启时同样按空结果处理。
        let filtered_def = create_find_tool_definition(
            root.to_string_lossy(),
            Some(FindToolOptions {
                sort: FindSortOrder::Path,
                path_filter: Some(Arc::new(|_: &Path| true)),
                tools_env: Some(ToolsManagerEnv {
                    bin_dir: Some(empty_rg_bin.clone()),
                    command_exists: Some(Arc::new(|_| false)),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        );
        let filtered_result = execute(&filtered_def, json!({ "pattern": "*.ts" }), &ctx)
            .await
            .expect("filtered rg exit 1 with empty stderr is also an empty result");
        assert_eq!(
            text_output(&filtered_result),
            "No files found matching pattern in ."
        );

        // fd 退出码 1 即使 stderr 为空仍然报错，不能跟着放宽。
        let fd_bin = root.join("bin-fd-exit1");
        write_bin(&fd_bin, "fd", "#!/bin/sh\nexit 1\n");
        write_bin(&fd_bin, "rg", "#!/bin/sh\nexit 1\n");
        let fd_def = find_with_tools_env(root, &fd_bin);
        let fd_error = execute(&fd_def, json!({ "pattern": "*.ts" }), &ctx)
            .await
            .expect_err("fd exit 1 must still fail");
        assert!(
            fd_error.message.contains("exited with code 1"),
            "{fd_error}"
        );

        // rg 退出码 1 但 stderr 有错误内容时仍然报错。
        let noisy_rg_bin = root.join("bin-noisy-rg");
        write_bin(
            &noisy_rg_bin,
            "rg",
            "#!/bin/sh\nprintf 'some ripgrep failure\\n' >&2\nexit 1\n",
        );
        let noisy_def = find_with_tools_env(root, &noisy_rg_bin);
        let noisy_error = execute(&noisy_def, json!({ "pattern": "*.ts" }), &ctx)
            .await
            .expect_err("rg exit 1 with stderr must still fail");
        assert!(
            noisy_error.message.contains("some ripgrep failure"),
            "{noisy_error}"
        );

        // rg 退出码 2（真正错误）必须报错。
        let broken_rg_bin = root.join("bin-broken-rg");
        write_bin(
            &broken_rg_bin,
            "rg",
            "#!/bin/sh\nprintf 'rg: /private/broken: Permission denied (os error 13)\\n' >&2\nexit 2\n",
        );
        let broken_def = find_with_tools_env(root, &broken_rg_bin);
        let broken_error = execute(&broken_def, json!({ "pattern": "*.ts" }), &ctx)
            .await
            .expect_err("rg exit 2 must fail");
        assert!(
            broken_error.message.contains("Permission denied"),
            "{broken_error}"
        );
    }

    #[tokio::test]
    async fn ripgrep_fallback_uses_fd_smart_case_rules() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        for dir in ["", "sub", ".git"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let all_files = [
            "UPPER.TS",
            "lower.ts",
            "Mixed.Ts",
            "note.txt",
            "sub/DEEP.TS",
            "sub/inner.ts",
            ".git/config",
        ];
        for file in all_files {
            std::fs::write(root.join(file), "x").unwrap();
        }

        // rg 只负责列出文件，glob 过滤在本地 Override 完成。
        let rg_script = format!(
            "#!/bin/sh\nfor last; do :; done\nprintf '%s\\n' {}\n",
            all_files
                .iter()
                .map(|file| format!("\"$last/{file}\""))
                .collect::<Vec<_>>()
                .join(" ")
        );
        // 与真实 fd 输出一致的假 fd（已用 fd 10.5.1 核对）。
        let fd_script = r#"#!/bin/sh
for last; do :; done
prev=""
pattern=""
for arg in "$@"; do
  pattern="$prev"
  prev="$arg"
done
case "$pattern" in
  "*.ts") printf '%s\n' "$last/UPPER.TS" "$last/lower.ts" "$last/Mixed.Ts" "$last/sub/DEEP.TS" "$last/sub/inner.ts" ;;
  "*.TS") printf '%s\n' "$last/UPPER.TS" "$last/sub/DEEP.TS" ;;
  "**/sub/*.ts") printf '%s\n' "$last/sub/DEEP.TS" "$last/sub/inner.ts" ;;
esac
"#;
        let rg_only_bin = root.join("bin-rg-only");
        write_bin(&rg_only_bin, "rg", &rg_script);
        let both_bin = root.join("bin-both");
        write_bin(&both_bin, "fd", fd_script);
        write_bin(&both_bin, "rg", &rg_script);

        let _offline = OfflineOverride::enable();
        let ctx = TestContext::new(root);
        let fd_def = find_with_tools_env(root, &both_bin);
        let rg_def = find_with_tools_env(root, &rg_only_bin);

        for (pattern, expected) in [
            (
                "*.ts",
                "Mixed.Ts\nUPPER.TS\nlower.ts\nsub/DEEP.TS\nsub/inner.ts",
            ),
            ("*.TS", "UPPER.TS\nsub/DEEP.TS"),
            ("sub/*.ts", "sub/DEEP.TS\nsub/inner.ts"),
        ] {
            let rg_out = text_output(
                &execute(&rg_def, json!({ "pattern": pattern }), &ctx)
                    .await
                    .unwrap(),
            );
            let fd_out = text_output(
                &execute(&fd_def, json!({ "pattern": pattern }), &ctx)
                    .await
                    .unwrap(),
            );
            assert_eq!(rg_out, expected, "pattern={pattern}");
            assert_eq!(fd_out, expected, "fd fixture pattern={pattern}");
        }
    }

    #[tokio::test]
    async fn ripgrep_fallback_matches_absolute_globs_against_full_paths() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("src/nested")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        for file in [
            "src/main.rs",
            "src/lib.rs",
            "src/nested/deep.rs",
            "other/readme.md",
        ] {
            std::fs::write(root.join(file), "x").unwrap();
        }

        let rg_script = r#"#!/bin/sh
for last; do :; done
printf '%s\n' "$last/src/main.rs" "$last/src/lib.rs" "$last/src/nested/deep.rs" "$last/other/readme.md"
"#;
        let bin_dir = root.join("bin-rg");
        write_bin(&bin_dir, "rg", rg_script);

        let _offline = OfflineOverride::enable();
        let ctx = TestContext::new(root);
        let definition = find_with_tools_env(root, &bin_dir);

        let direct = format!("{}/src/*.rs", root.display());
        let result = execute(&definition, json!({ "pattern": direct }), &ctx)
            .await
            .unwrap();
        assert_eq!(text_output(&result), "src/lib.rs\nsrc/main.rs");

        let recursive = format!("{}/src/**/*.rs", root.display());
        let result = execute(&definition, json!({ "pattern": recursive }), &ctx)
            .await
            .unwrap();
        assert_eq!(
            text_output(&result),
            "src/lib.rs\nsrc/main.rs\nsrc/nested/deep.rs"
        );

        let missing = format!("{}/missing/*.rs", root.display());
        let result = execute(&definition, json!({ "pattern": missing }), &ctx)
            .await
            .unwrap();
        assert_eq!(text_output(&result), "No files found matching pattern in .");
    }

    #[tokio::test]
    async fn ripgrep_fallback_matches_bang_and_hash_prefixed_literal_filenames() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let all_files = [
            "!note.txt",
            "#note.txt",
            "note.txt",
            "other.txt",
            "sub/!note.txt",
            "sub/#note.txt",
        ];
        for file in all_files {
            std::fs::write(root.join(file), "x").unwrap();
        }

        let rg_script = format!(
            "#!/bin/sh\nfor last; do :; done\nprintf '%s\\n' {}\n",
            all_files
                .iter()
                .map(|file| format!("\"$last/{file}\""))
                .collect::<Vec<_>>()
                .join(" ")
        );
        let bin_dir = root.join("bin-rg");
        write_bin(&bin_dir, "rg", &rg_script);

        let _offline = OfflineOverride::enable();
        let ctx = TestContext::new(root);
        let definition = find_with_tools_env(root, &bin_dir);

        for (pattern, expected) in [
            ("!note.txt", "!note.txt\nsub/!note.txt"),
            ("#note.txt", "#note.txt\nsub/#note.txt"),
        ] {
            let result = execute(&definition, json!({ "pattern": pattern }), &ctx)
                .await
                .unwrap();
            assert_eq!(text_output(&result), expected, "pattern={pattern}");
        }
    }

    #[tokio::test]
    async fn ripgrep_fallback_lists_symlinked_files_without_following_symlinked_dirs() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("dir_target")).unwrap();
        std::fs::write(root.join("target.txt"), "x").unwrap();
        std::fs::write(root.join("dir_target/secret.json"), "x").unwrap();
        std::os::unix::fs::symlink("target.txt", root.join("config.json")).unwrap();
        std::os::unix::fs::symlink("target.txt", root.join("link.txt")).unwrap();
        std::os::unix::fs::symlink("../target.txt", root.join("dir_target/nested_link.json"))
            .unwrap();
        std::os::unix::fs::symlink("dir_target", root.join("linked_dir")).unwrap();

        // 真实 `rg --files` 不列出符号链接条目，也不会进入符号链接目录。
        let rg_script = r#"#!/bin/sh
for last; do :; done
printf '%s\n' "$last/target.txt" "$last/dir_target/secret.json"
"#;
        let bin_dir = root.join("bin-rg");
        write_bin(&bin_dir, "rg", rg_script);

        let _offline = OfflineOverride::enable();
        let ctx = TestContext::new(root);
        let definition = find_with_tools_env(root, &bin_dir);

        let result = execute(&definition, json!({ "pattern": "*.json" }), &ctx)
            .await
            .unwrap();
        assert_eq!(
            text_output(&result),
            "config.json\ndir_target/nested_link.json\ndir_target/secret.json"
        );

        // rg 没有任何常规文件输出时以 1 退出，补充扫描到的符号链接仍要返回。
        let exit_one_bin = root.join("bin-rg-exit1");
        write_bin(&exit_one_bin, "rg", "#!/bin/sh\nexit 1\n");
        let exit_one_def = find_with_tools_env(root, &exit_one_bin);
        let exit_one_result = execute(&exit_one_def, json!({ "pattern": "*.json" }), &ctx)
            .await
            .unwrap();
        assert_eq!(
            text_output(&exit_one_result),
            "config.json\ndir_target/nested_link.json"
        );
        assert_eq!(exit_one_result.details, json!(null));

        // rg 已输出路径后以 1 退出，即使 stderr 为空也必须保留结果并标为不完整。
        let partial_bin = root.join("bin-rg-partial-exit1");
        write_bin(
            &partial_bin,
            "rg",
            "#!/bin/sh\nfor last; do :; done\nprintf '%s\\n' \"$last/target.txt\"\nexit 1\n",
        );
        let partial_def = find_with_tools_env(root, &partial_bin);
        // rg 输出了文件，glob 未命中时也不能以符号链接补充结果掩盖异常。
        let error = execute(&partial_def, json!({ "pattern": "*.json" }), &ctx)
            .await
            .expect_err("nonempty rg output with exit 1 is a failure");
        assert_eq!(error.message, "ripgrep exited with code 1");
        let partial_result = execute(&partial_def, json!({ "pattern": "*.txt" }), &ctx)
            .await
            .unwrap();
        assert_eq!(
            text_output(&partial_result),
            "target.txt\n\n[Search failed after finding results; results may be incomplete]"
        );
        assert_eq!(partial_result.details["isPartial"], json!(true));
        assert_eq!(
            partial_result.structured_content,
            Some(partial_result.details.clone())
        );
    }
}
