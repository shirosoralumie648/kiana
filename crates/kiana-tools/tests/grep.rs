//! `core/tools/grep.ts` 的移植测试。
//!
//! TS 参考：`test/tools.test.ts` 的 "grep tool" 段（单文件文件名、context+limit、
//! RIPGREP_CONFIG_PATH、flag-like pattern）与 "tool cwd resolution" 的 grep 用例。
//! Unix 上的外部 `rg` 由 `with_fake_tool` 放进 `KIANA_CODING_AGENT_DIR/bin`；黄金文件由 TS
//! 参考生成（`tests/fixtures/search-shell/behavior.golden.json`）。

use crate::search_shell_test_support;

#[cfg(unix)]
use std::path::Path;
use std::sync::Arc;

#[cfg(unix)]
use async_trait::async_trait;
#[cfg(unix)]
use kiana_ai::types::JsonValue;
#[cfg(unix)]
use kiana_ext_api::tool_types::GrepToolDetails;
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_tools::grep::{
    GrepOperations, GrepToolOptions, LocalGrepOperations, create_grep_tool_definition,
    grep_tool_system_prompt_contribution,
};
#[cfg(unix)]
use kiana_tools::read::{ToolOperationError, create_read_tool_definition, fingerprint_bytes};
use serde_json::json;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use search_shell_test_support::{TestContext, execute_with_signal};
#[cfg(unix)]
use search_shell_test_support::{execute, golden, text_output, with_fake_tool};

/// 假的 `rg`：`$last` 是工具传入的搜索路径（argv 以 `-- PATTERN PATH` 结尾）。
#[cfg(unix)]
const FAKE_RG: &str = r#"#!/bin/sh
for last; do :; done
if [ -n "$FAKE_RG_ARGV_FILE" ]; then
  printf '%s\n' "$@" > "$FAKE_RG_ARGV_FILE"
fi
mode="${FAKE_RG_MODE:-match}"
path="${FAKE_RG_EVENT_PATH:-$last}"
case "$mode" in
  none) exit 1 ;;
  error) echo "fake rg failure" >&2; exit 2 ;;
  error-silent) exit 2 ;;
  argv) exit 1 ;;
  context)
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"match one\\n"},"line_number":2,"absolute_offset":0,"submatches":[]}}\n' "$path"
    exit 0 ;;
  two)
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"match one\\n"},"line_number":2,"absolute_offset":0,"submatches":[]}}\n' "$path"
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"match two\\n"},"line_number":5,"absolute_offset":0,"submatches":[]}}\n' "$path"
    exit 0 ;;
  filtered)
    printf '{"type":"match","data":{"path":{"text":"%s/secrets/key"},"lines":{"text":"private match\\n"},"line_number":1}}\n' "$last"
    printf '{"type":"match","data":{"path":{"text":"%s/public.txt"},"lines":{"text":"public match\\n"},"line_number":1}}\n' "$last"
    exit 0 ;;
  long)
    long=$(printf 'x%.0s' $(seq 1 600))
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"%s\\n"},"line_number":1,"absolute_offset":0,"submatches":[]}}\n' "$path" "$long"
    exit 0 ;;
  bytes)
    i=1
    while [ "$i" -le 3000 ]; do
      printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"%04d yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy\\n"},"line_number":%d,"absolute_offset":0,"submatches":[]}}\n' "$path" "$i" "$i"
      i=$((i+1))
    done
    exit 0 ;;
  bytes-path)
    # rg 对非 UTF-8 文件名只给 `path.bytes`（没有 `text`）。
    printf '{"type":"match","data":{"path":{"bytes":[98,97,100]},"lines":{"text":"match line\\n"},"line_number":2,"absolute_offset":0,"submatches":[]}}\n'
    exit 0 ;;
  bytes-then-match)
    printf '{"type":"match","data":{"path":{"bytes":[98,97,100]},"lines":{"text":"match line\\n"},"line_number":2,"absolute_offset":0,"submatches":[]}}\n'
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"match two\\n"},"line_number":2,"absolute_offset":0,"submatches":[]}}\n' "$path"
    exit 0 ;;
  no-path)
    printf '{"type":"match","data":{"line_number":2,"lines":{"text":"match line\\n"}}}\n'
    exit 0 ;;
  raw-bytes-then-match)
    # 包装过的 rg 可能输出非 UTF-8 字节；Node readline 替换为 U+FFFD 后继续。
    printf 'garbage:\377\n'
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"match two\\n"},"line_number":2,"absolute_offset":0,"submatches":[]}}\n' "$path"
    exit 0 ;;
  line4)
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"l4\\n"},"line_number":4,"absolute_offset":0,"submatches":[]}}\n' "$path"
    exit 0 ;;
  many-long)
    long=$(printf 'y%.0s' $(seq 1 600))
    i=1
    while [ "$i" -le 100 ]; do
      printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"%s\\n"},"line_number":%d,"absolute_offset":0,"submatches":[]}}\n' "$path" "$long" "$i"
      i=$((i+1))
    done
    exit 0 ;;
  short-hit)
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"match line\\n"},"line_number":1,"absolute_offset":0,"submatches":[{"match":{"text":"match"},"start":0,"end":5}]}}\n' "$path"
    exit 0 ;;
  hits)
    prefix=$(printf 'a%.0s' $(seq 1 120))
    middle=$(printf 'b%.0s' $(seq 1 100))
    suffix=$(printf 'c%.0s' $(seq 1 300))
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"%sneedle%sneedle%s\\n"},"line_number":1,"absolute_offset":0,"submatches":[{"match":{"text":"needle"},"start":120,"end":126},{"match":{"text":"needle"},"start":226,"end":232},{"match":{"text":"needle"},"start":120,"end":126},{"match":{"text":"needle"},"start":600,"end":900}]}}\n' "$path" "$prefix" "$middle" "$suffix"
    exit 0 ;;
  context-hit)
    prefix=$(printf 'a%.0s' $(seq 1 120))
    suffix=$(printf 'b%.0s' $(seq 1 400))
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"%sneedle%s\\n"},"line_number":2,"absolute_offset":0,"submatches":[{"match":{"text":"needle"},"start":120,"end":126}]}}\n' "$path" "$prefix" "$suffix"
    exit 0 ;;
  crlf-hit)
    prefix=$(printf 'x%.0s' $(seq 1 120))
    suffix=$(printf 'y%.0s' $(seq 1 400))
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"%sneedle%s\\r\\n"},"line_number":1,"absolute_offset":0,"submatches":[{"match":{"text":"needle"},"start":120,"end":126}]}}\n' "$path" "$prefix" "$suffix"
    exit 0 ;;
  many-hits)
    prefix=$(printf 'm%.0s' $(seq 1 10))
    suffix=$(printf 'z%.0s' $(seq 1 590))
    i=1
    while [ "$i" -le 10 ]; do
      printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"%sneedle%s\\n"},"line_number":%d,"absolute_offset":0,"submatches":[{"match":{"text":"needle"},"start":10,"end":16}]}}\n' "$path" "$prefix" "$suffix" "$i"
      i=$((i+1))
    done
    exit 0 ;;
  supplemental)
    is_files=0
    for arg in "$@"; do
      if [ "$arg" = "--files" ]; then is_files=1; fi
    done
    if [ "$is_files" -eq 1 ]; then
      find "$last" -type f -print | sort
      exit 0
    fi
    printf '{"type":"summary","data":{"elapsed_total":{"human":"0.000s","nanos":0,"secs":0},"stats":{"bytes_searched":0,"bytes_printed":0,"matched_lines":0,"matches":0}}}\n'
    exit 0 ;;
  *)
    printf '{"type":"match","data":{"path":{"text":"%s"},"lines":{"text":"match line\\n"},"line_number":2,"absolute_offset":0,"submatches":[]}}\n' "$path"
    exit 0 ;;
esac
"#;

fn grep_definition(
    cwd: impl Into<String>,
    operations: Option<Arc<dyn GrepOperations>>,
) -> ToolDefinition {
    create_grep_tool_definition(
        cwd,
        Some(GrepToolOptions {
            operations,
            ..Default::default()
        }),
    )
}

#[cfg(unix)]
fn details(result: &kiana_agent_core::AgentToolResult<JsonValue>) -> JsonValue {
    result.details.clone()
}

#[cfg(unix)]
#[tokio::test]
async fn grep_path_filter_hides_contents_and_preserves_the_match_limit() {
    let temp = TempDir::new().unwrap();
    let secrets = temp.path().join("secrets");
    std::fs::create_dir(&secrets).unwrap();
    std::fs::write(secrets.join("key"), "private match\nprivate context\n").unwrap();
    std::fs::write(
        temp.path().join("public.txt"),
        "public match\npublic context\n",
    )
    .unwrap();
    let definition = create_grep_tool_definition(
        temp.path().to_string_lossy(),
        Some(GrepToolOptions {
            path_filter: Some(Arc::new(move |path| !path.starts_with(&secrets))),
            ..Default::default()
        }),
    );
    let ctx = TestContext::new(temp.path());
    with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "filtered".to_string())],
        || async {
            let result = execute(
                &definition,
                json!({ "pattern": "match", "path": ".", "limit": 1, "context": 1 }),
                &ctx,
            )
            .await
            .unwrap();
            let text = text_output(&result);
            assert!(text.contains("public.txt:1: public match"));
            assert!(text.contains("public.txt-2- public context"));
            assert!(!text.contains("secrets"));
            assert!(!text.contains("private"));

            let error = execute(
                &definition,
                json!({ "pattern": "match", "path": "secrets/key" }),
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
#[tokio::test]
async fn should_include_filename_when_searching_a_single_file() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("example.txt");
    std::fs::write(&file, "first line\nmatch line\nlast line").expect("write");
    let definition = grep_definition("/", None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "match".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "match", "path": file.to_string_lossy() }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let expected = &golden()["grep_file_match"];
    assert_eq!(text_output(&result), expected["text"].as_str().unwrap());
    assert_eq!(details(&result), expected["details"]);
}

#[cfg(unix)]
#[tokio::test]
async fn should_respect_global_limit_and_include_context_lines() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("context.txt");
    std::fs::write(
        &file,
        [
            "before",
            "match one",
            "after",
            "middle",
            "match two",
            "after two",
        ]
        .join("\n"),
    )
    .expect("write");
    let definition = grep_definition("/", None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "context".to_string())],
        || async {
            execute(
                &definition,
                json!({
                    "pattern": "match",
                    "path": file.to_string_lossy(),
                    "limit": 1,
                    "context": 1
                }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let expected = &golden()["grep_context_limit"];
    assert_eq!(text_output(&result), expected["text"].as_str().unwrap());
    assert_eq!(details(&result), expected["details"]);
    assert!(!text_output(&result).contains("match two"));
}

#[cfg(unix)]
#[tokio::test]
async fn no_matches_is_a_successful_empty_result() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("example.txt");
    std::fs::write(&file, "first line\nmatch line\nlast line").expect("write");
    let definition = grep_definition(temp.path().to_string_lossy(), None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "none".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "zzz", "path": file.to_string_lossy() }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let expected = &golden()["grep_no_matches"];
    assert_eq!(text_output(&result), expected["text"].as_str().unwrap());
    assert_eq!(details(&result), expected["details"]);
    assert_eq!(result.is_error, None);
}

#[cfg(unix)]
#[tokio::test]
async fn truncates_long_lines_and_reports_it() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("example.txt");
    std::fs::write(&file, "first line\nmatch line\nlast line").expect("write");
    let definition = grep_definition("/", None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "long".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "x", "path": file.to_string_lossy() }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let expected = &golden()["grep_long_line"];
    assert_eq!(text_output(&result), expected["text"].as_str().unwrap());
    assert_eq!(details(&result), expected["details"]);
}

#[cfg(unix)]
#[tokio::test]
async fn stops_at_the_match_limit_without_reading_the_rest() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("example.txt");
    std::fs::write(&file, "first line\nmatch line\nlast line").expect("write");
    let definition = grep_definition("/", None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "two".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "match", "path": file.to_string_lossy(), "limit": 1 }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let expected = &golden()["grep_two_limit"];
    assert_eq!(text_output(&result), expected["text"].as_str().unwrap());
    assert_eq!(details(&result), expected["details"]);
}

#[cfg(unix)]
#[tokio::test]
async fn passes_no_config_and_a_double_dash_before_the_pattern() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("target.txt");
    std::fs::write(&file, "target\n").expect("write");
    let argv_file = temp.path().join("argv.txt");
    let config_file = temp.path().join("rg-config");
    std::fs::write(&config_file, "--fixed-strings\n").expect("write config");

    let definition = grep_definition(temp.path().to_string_lossy(), None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[
            ("FAKE_RG_MODE", "argv".to_string()),
            (
                "FAKE_RG_ARGV_FILE",
                argv_file.to_string_lossy().into_owned(),
            ),
            (
                "RIPGREP_CONFIG_PATH",
                config_file.to_string_lossy().into_owned(),
            ),
        ],
        || async {
            execute(
                &definition,
                json!({
                    "pattern": "--pre=/tmp/payload.sh",
                    "path": file.to_string_lossy(),
                    "literal": false
                }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    assert_eq!(text_output(&result), "No matches found in target.txt");

    let argv: Vec<String> = std::fs::read_to_string(&argv_file)
        .expect("argv file")
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(argv[0], "--no-config");
    assert!(argv.contains(&"--json".to_string()));
    assert!(argv.contains(&"--line-number".to_string()));
    let separator = argv
        .iter()
        .position(|arg| arg == "--")
        .expect("-- separator");
    assert_eq!(argv[separator + 1], "--pre=/tmp/payload.sh");
    assert_eq!(argv[separator + 2], file.to_string_lossy());
}

#[cfg(unix)]
#[tokio::test]
async fn passes_ignore_case_fixed_strings_and_glob() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("target.txt");
    std::fs::write(&file, "target\n").expect("write");
    let argv_file = temp.path().join("argv.txt");
    let definition = grep_definition("/", None);
    with_fake_tool(
        "rg",
        FAKE_RG,
        &[
            ("FAKE_RG_MODE", "argv".to_string()),
            (
                "FAKE_RG_ARGV_FILE",
                argv_file.to_string_lossy().into_owned(),
            ),
        ],
        || async {
            execute(
                &definition,
                json!({
                    "pattern": "A.B",
                    "path": file.to_string_lossy(),
                    "ignoreCase": true,
                    "literal": true,
                    "glob": "*.txt"
                }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let argv = std::fs::read_to_string(&argv_file).expect("argv file");
    assert!(argv.contains("--ignore-case\n"));
    assert!(argv.contains("--fixed-strings\n"));
    assert!(argv.contains("--glob\n*.txt\n"));
}

#[cfg(unix)]
async fn capture_grep_argv(temp: &TempDir, search_path: &Path) -> Vec<String> {
    let argv_file = temp.path().join("argv.txt");
    let definition = grep_definition("/", None);
    with_fake_tool(
        "rg",
        FAKE_RG,
        &[
            ("FAKE_RG_MODE", "argv".to_string()),
            (
                "FAKE_RG_ARGV_FILE",
                argv_file.to_string_lossy().into_owned(),
            ),
        ],
        || async {
            execute(
                &definition,
                json!({ "pattern": "needle", "path": search_path.to_string_lossy() }),
                &TestContext::new(search_path),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    std::fs::read_to_string(&argv_file)
        .expect("argv file")
        .lines()
        .map(str::to_string)
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn grep_argv_applies_no_require_git_outside_a_git_repository() {
    let temp = TempDir::new().expect("temp");
    let nested = temp.path().join("nested");
    std::fs::create_dir(&nested).expect("mkdir");
    for search_path in [temp.path(), nested.as_path()] {
        let argv = capture_grep_argv(&temp, search_path).await;
        assert_eq!(argv[0], "--no-config");
        let separator = argv
            .iter()
            .position(|arg| arg == "--")
            .expect("-- separator");
        let flag = argv
            .iter()
            .position(|arg| arg == "--no-require-git")
            .expect("--no-require-git");
        assert!(flag < separator, "{argv:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn grep_argv_omits_no_require_git_inside_a_git_repository() {
    let temp = TempDir::new().expect("temp");
    std::fs::create_dir(temp.path().join(".git")).expect("mkdir .git");
    std::fs::write(temp.path().join(".git/HEAD"), "ref: refs/heads/main\n").expect("git HEAD");
    let nested = temp.path().join("nested");
    std::fs::create_dir(&nested).expect("mkdir");
    for search_path in [temp.path(), nested.as_path()] {
        let argv = capture_grep_argv(&temp, search_path).await;
        assert_eq!(argv[0], "--no-config");
        assert!(
            !argv.iter().any(|arg| arg == "--no-require-git"),
            "{argv:?}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn reports_path_not_found_before_spawning_rg() {
    let temp = TempDir::new().expect("temp");
    let definition = grep_definition("/", None);
    let missing = temp.path().join("missing");
    let error = with_fake_tool("rg", FAKE_RG, &[], || async {
        execute(
            &definition,
            json!({ "pattern": "x", "path": missing.to_string_lossy() }),
            &TestContext::new(temp.path()),
        )
        .await
        .expect_err("must fail")
    })
    .await;
    assert_eq!(
        error.message,
        format!("Path not found: {}", missing.to_string_lossy())
    );
}

#[cfg(unix)]
#[tokio::test]
async fn surfaces_rg_stderr_and_exit_code_errors() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("target.txt");
    std::fs::write(&file, "target\n").expect("write");
    let definition = grep_definition("/", None);

    let error = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "error".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "x", "path": file.to_string_lossy() }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect_err("must fail")
        },
    )
    .await;
    assert_eq!(error.message, "fake rg failure");

    let error = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "error-silent".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "x", "path": file.to_string_lossy() }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect_err("must fail")
        },
    )
    .await;
    assert_eq!(error.message, "ripgrep exited with code 2");
}

#[cfg(unix)]
#[tokio::test]
async fn reports_the_50kb_limit_and_uses_max_safe_integer_for_max_lines() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("target.txt");
    std::fs::write(&file, "target\n").expect("write");
    let definition = grep_definition("/", None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "bytes".to_string())],
        || async {
            execute(
                &definition,
                json!({
                    "pattern": "x",
                    "path": file.to_string_lossy(),
                    "limit": 5000
                }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let output = text_output(&result);
    assert!(output.contains("[50.0KB limit reached]"));
    let details: GrepToolDetails =
        serde_json::from_value(details(&result)).expect("details deserialize");
    let truncation = details.truncation.expect("truncation");
    assert!(truncation.truncated);
    assert_eq!(truncation.max_lines, 9_007_199_254_740_991);
    assert_eq!(details.match_limit_reached, None);
}

#[cfg(unix)]
#[tokio::test]
async fn resolves_relative_to_project_root_not_context_cwd() {
    let temp = TempDir::new().expect("temp");
    let project = temp.path().join("project");
    let sub = project.join("sub");
    std::fs::create_dir_all(&sub).expect("mkdir");
    let file = project.join("ctx-cwd-grep.txt");
    std::fs::write(&file, "match in project root").expect("write");
    let argv_file = temp.path().join("argv.txt");
    let definition = grep_definition(project.to_string_lossy(), None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[
            ("FAKE_RG_MODE", "match".to_string()),
            ("FAKE_RG_EVENT_PATH", file.to_string_lossy().into_owned()),
            (
                "FAKE_RG_ARGV_FILE",
                argv_file.to_string_lossy().into_owned(),
            ),
        ],
        || async {
            execute(
                &definition,
                json!({ "pattern": "match" }),
                &TestContext::new(&sub),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    assert!(
        text_output(&result).contains("ctx-cwd-grep.txt:2: match line"),
        "output: {}",
        text_output(&result)
    );
    let argv: Vec<String> = std::fs::read_to_string(&argv_file)
        .expect("argv file")
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(
        argv.last().map(String::as_str),
        Some(project.to_string_lossy().as_ref())
    );
}

#[cfg(unix)]
#[tokio::test]
async fn formats_directory_results_as_relative_paths() {
    let temp = TempDir::new().expect("temp");
    let nested = temp.path().join("sub");
    std::fs::create_dir_all(&nested).expect("mkdir");
    let file = nested.join("file.txt");
    std::fs::write(&file, "match\n").expect("write");
    let definition = grep_definition("/", None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[
            ("FAKE_RG_MODE", "match".to_string()),
            ("FAKE_RG_EVENT_PATH", file.to_string_lossy().into_owned()),
        ],
        || async {
            execute(
                &definition,
                json!({ "pattern": "match", "path": temp.path().to_string_lossy() }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    assert_eq!(text_output(&result), "sub/file.txt:2: match line");
}

#[cfg(unix)]
#[derive(Clone)]
struct FixedOps {
    is_directory: bool,
}

#[cfg(unix)]
#[async_trait]
impl GrepOperations for FixedOps {
    async fn is_directory(&self, _absolute_path: &Path) -> Result<bool, ToolOperationError> {
        Ok(self.is_directory)
    }

    async fn read_file(&self, absolute_path: &Path) -> Result<String, ToolOperationError> {
        std::fs::read_to_string(absolute_path).map_err(|error| ToolOperationError {
            message: error.to_string(),
            code: None,
        })
    }
}

#[cfg(unix)]
#[tokio::test]
async fn custom_operations_supply_directory_and_filesystem_reads() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("context.txt");
    std::fs::write(&file, "before\nmatch one\nafter").expect("write");
    let definition = grep_definition(
        "/",
        Some(Arc::new(FixedOps {
            is_directory: false,
        })),
    );
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[
            ("FAKE_RG_MODE", "context".to_string()),
            ("FAKE_RG_EVENT_PATH", file.to_string_lossy().into_owned()),
        ],
        || async {
            execute(
                &definition,
                json!({
                    "pattern": "match",
                    "path": file.to_string_lossy(),
                    "context": 1
                }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    assert_eq!(
        text_output(&result),
        "context.txt-1- before\ncontext.txt:2: match one\ncontext.txt-3- after"
    );
}

#[tokio::test]
async fn aborted_signal_fails_before_spawning() {
    let temp = TempDir::new().expect("temp");
    let definition = grep_definition("/", None);
    let signal = CancellationToken::new();
    signal.cancel();
    let error = execute_with_signal(
        &definition,
        json!({ "pattern": "x" }),
        &signal,
        &TestContext::new(temp.path()),
    )
    .await
    .expect_err("must abort");
    assert_eq!(error.message, "Operation aborted");
}

/// 在 `isDirectory()`（spawn 之前）里取消 token 的操作。
#[cfg(unix)]
struct CancellingOps {
    signal: CancellationToken,
}

#[cfg(unix)]
#[async_trait]
impl GrepOperations for CancellingOps {
    async fn is_directory(&self, _absolute_path: &Path) -> Result<bool, ToolOperationError> {
        self.signal.cancel();
        Ok(false)
    }

    async fn read_file(&self, absolute_path: &Path) -> Result<String, ToolOperationError> {
        Ok(std::fs::read_to_string(absolute_path).unwrap_or_default())
    }
}

/// 回归：TS 只在 spawn 之后注册 abort 监听器（`grep.ts:194`），而 `addEventListener`
/// 在已经 aborted 的 signal 上不会触发。因此在 `ensureTool` / `isDirectory` 期间到达
/// 的取消被忽略，rg 跑完并正常返回匹配结果（而不是 "Operation aborted"）。
#[cfg(unix)]
#[tokio::test]
async fn abort_before_the_child_is_spawned_is_ignored_like_ts() {
    let temp = TempDir::new().expect("temp");
    let signal = CancellationToken::new();
    let definition = grep_definition(
        "/",
        Some(Arc::new(CancellingOps {
            signal: signal.clone(),
        })),
    );
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[
            ("FAKE_RG_MODE", "match".to_string()),
            ("FAKE_RG_EVENT_PATH", "whatever-file.txt".to_string()),
        ],
        || async {
            execute_with_signal(
                &definition,
                json!({ "pattern": "match", "path": "/whatever-file.txt" }),
                &signal,
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    assert!(signal.is_cancelled());
    assert_eq!(text_output(&result), "whatever-file.txt:2: match line");
}

/// 回归：`rg` 对非 UTF-8 文件名输出 `path.bytes`（没有 `text`）。TS 先 `matchCount++`，
/// 再把不可格式化的匹配跳过；只要计数 > 0 就不返回 "No matches found"。
#[cfg(unix)]
#[tokio::test]
async fn match_events_without_utf8_path_text_are_counted_but_not_formatted() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("sample.txt");
    std::fs::write(&file, "first\nmatch\n").expect("write");
    let definition = grep_definition("/", None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "bytes-path".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "match", "path": file.to_string_lossy() }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    assert_eq!(text_output(&result), "");
    assert_eq!(details(&result), JsonValue::Null);

    // 没有 `path` 的 match 事件同样只计数。
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "no-path".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "match", "path": file.to_string_lossy() }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    assert_eq!(text_output(&result), "");
    assert_eq!(details(&result), JsonValue::Null);
}

/// 回归：无法格式化的匹配也占用 limit（TS 的 `matchCount++` 在检查 path 之前）。
#[cfg(unix)]
#[tokio::test]
async fn unformattable_matches_still_consume_the_limit() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("sample.txt");
    std::fs::write(&file, "first\nmatch\n").expect("write");
    let definition = grep_definition("/", None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[
            ("FAKE_RG_MODE", "bytes-then-match".to_string()),
            ("FAKE_RG_EVENT_PATH", file.to_string_lossy().into_owned()),
        ],
        || async {
            execute(
                &definition,
                json!({ "pattern": "match", "path": file.to_string_lossy(), "limit": 1 }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    // TS（真实 rg）实测：text 只剩 limit 通知，details 为 { matchLimitReached: 1 }。
    assert_eq!(
        text_output(&result),
        "\n\n[1 matches limit reached. Use limit=2 for more, or refine pattern; 1 more match not shown]"
    );
    assert_eq!(details(&result), json!({ "matchLimitReached": 1 }));
}

/// 回归：rg 的 stdout 出现非法 UTF-8 时不能终止读取（`BufReader::lines()` 会返回错误）。
/// Node 的 readline 用 `StringDecoder` 替换为 U+FFFD 后继续，后续事件仍要解析。
#[cfg(unix)]
#[tokio::test]
async fn invalid_utf8_on_rg_stdout_does_not_stop_the_event_stream() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("sample.txt");
    std::fs::write(&file, "first\nmatch\n").expect("write");
    let definition = grep_definition("/", None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[
            ("FAKE_RG_MODE", "raw-bytes-then-match".to_string()),
            ("FAKE_RG_EVENT_PATH", file.to_string_lossy().into_owned()),
        ],
        || async {
            execute(
                &definition,
                json!({ "pattern": "match", "path": file.to_string_lossy() }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    assert_eq!(text_output(&result), "sample.txt:2: match two");
}

/// 回归：`if (glob)` 的假值判断——空字符串不追加 `--glob`。
#[cfg(unix)]
#[tokio::test]
async fn empty_glob_is_not_forwarded_to_rg() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("target.txt");
    std::fs::write(&file, "target\n").expect("write");
    let argv_file = temp.path().join("argv.txt");
    let definition = grep_definition("/", None);
    with_fake_tool(
        "rg",
        FAKE_RG,
        &[
            ("FAKE_RG_MODE", "argv".to_string()),
            (
                "FAKE_RG_ARGV_FILE",
                argv_file.to_string_lossy().into_owned(),
            ),
        ],
        || async {
            execute(
                &definition,
                json!({ "pattern": "x", "path": file.to_string_lossy(), "glob": "" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let argv: Vec<String> = std::fs::read_to_string(&argv_file)
        .expect("argv file")
        .lines()
        .map(str::to_string)
        .collect();
    assert!(!argv.iter().any(|arg| arg == "--glob"));
}

/// 回归：`context` 是未取整的 number。TS 用小数做循环变量，`lines[current - 1]` 因此是
/// `undefined`（`?? ""`），匹配行本身也不会出现。用真实 rg 跑 TS 参考得到的输出逐字对比。
#[cfg(unix)]
#[tokio::test]
async fn fractional_context_keeps_ts_number_semantics() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("f.txt");
    std::fs::write(&file, "l1\nl2\nl3\nl4\nl5\n").expect("write");
    let definition = grep_definition("/", None);

    for (context, expected) in [
        (1.5, "f.txt-2.5- \nf.txt-3.5- \nf.txt-4.5- \nf.txt-5.5- "),
        (0.5, "f.txt-3.5- \nf.txt-4.5- "),
    ] {
        let result = with_fake_tool(
            "rg",
            FAKE_RG,
            &[
                ("FAKE_RG_MODE", "line4".to_string()),
                ("FAKE_RG_EVENT_PATH", file.to_string_lossy().into_owned()),
            ],
            || async {
                execute(
                    &definition,
                    json!({ "pattern": "l4", "path": file.to_string_lossy(), "context": context }),
                    &TestContext::new(temp.path()),
                )
                .await
                .expect("execute")
            },
        )
        .await;
        assert_eq!(text_output(&result), expected, "context {context}");
    }
}

/// 回归：details 的键序须与 TS 的赋值顺序一致（matchLimitReached → truncation →
/// linesTruncated），而不是 `GrepToolDetails` 的结构体字段序。
#[cfg(unix)]
#[tokio::test]
async fn details_key_order_matches_ts_for_all_three_notices() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("target.txt");
    std::fs::write(&file, "target\n").expect("write");
    let definition = grep_definition("/", None);
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[
            ("FAKE_RG_MODE", "many-long".to_string()),
            ("FAKE_RG_EVENT_PATH", file.to_string_lossy().into_owned()),
        ],
        || async {
            execute(
                &definition,
                json!({ "pattern": "x", "path": file.to_string_lossy() }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let output = text_output(&result);
    assert!(output.contains("100 matches limit reached"));
    assert!(output.contains("50.0KB limit reached"));
    assert!(output.contains("Some lines truncated to 500 chars"));
    let details = result.details.as_object().expect("details object");
    assert_eq!(
        details.keys().map(String::as_str).collect::<Vec<_>>(),
        ["matchLimitReached", "truncation", "linesTruncated"]
    );
    assert_eq!(details["matchLimitReached"], json!(100));
    assert_eq!(details["linesTruncated"], json!(true));
}

#[test]
fn contribution_and_schema_match_ts() {
    let contribution = grep_tool_system_prompt_contribution();
    assert_eq!(
        contribution.snippet,
        "Search file contents for patterns (respects .gitignore)"
    );
    let schema = kiana_tools::grep::grep_parameters_schema();
    assert_eq!(schema["required"], json!(["pattern"]));
    let definition = create_grep_tool_definition("/", None);
    assert_eq!(definition.name, "grep");
    assert_eq!(
        definition.prompt_snippet.as_deref(),
        Some(contribution.snippet)
    );
    assert_eq!(definition.constrained_sampling, None);
    #[cfg(feature = "tui")]
    assert!(definition.render_call.is_some());
    assert_eq!(
        grep_definition("/", Some(Arc::new(LocalGrepOperations))).name,
        "grep"
    );
}

#[cfg(unix)]
mod issue_418 {
    use super::*;
    use kiana_core::config::OfflineOverride;
    use kiana_core::tools_manager::ToolsManagerEnv;
    use std::os::unix::fs::PermissionsExt;

    fn fake_rg_definition(
        root: &Path,
        script: &str,
        filtered: bool,
    ) -> (TempDir, std::path::PathBuf, ToolDefinition) {
        let dir = TempDir::new().expect("temp bin dir");
        let bin_dir = dir.path().join("bin");
        std::fs::create_dir(&bin_dir).unwrap();
        let rg_path = bin_dir.join("rg");
        std::fs::write(&rg_path, script).unwrap();
        std::fs::set_permissions(&rg_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = ToolsManagerEnv {
            bin_dir: Some(bin_dir),
            command_exists: Some(Arc::new(|_| false)),
            ..Default::default()
        };
        let path_filter = if filtered {
            Some(
                Arc::new(move |path: &Path| !path.to_string_lossy().contains("hidden-name"))
                    as Arc<dyn Fn(&Path) -> bool + Send + Sync>,
            )
        } else {
            None
        };
        let definition = create_grep_tool_definition(
            root.to_string_lossy(),
            Some(GrepToolOptions {
                path_filter,
                tools_env: Some(env),
                ..Default::default()
            }),
        );
        (dir, rg_path, definition)
    }

    fn write_mode(rg_path: &Path, template: &str, mode: &str) {
        let script = template.replacen("mode=\"$W418_MODE\"", &format!("mode=\"{mode}\""), 1);
        std::fs::write(rg_path, script).unwrap();
    }

    #[tokio::test]
    async fn regex_errors_report_reason_and_fix_even_with_a_path_filter() {
        let script = r#"#!/bin/sh
mode="$W418_MODE"
case "$mode" in
  unclosed)
    printf 'rg: regex parse error:\n    (?:foo()\n       ^\nerror: unclosed group\n' >&2
    exit 2 ;;
  lookaround)
    printf 'rg: regex parse error:\n    (?:value_1_(?!3))\n           ^^^\nerror: look-around, including look-ahead and look-behind, is not supported\n\nConsider enabling PCRE2 with the --pcre2 flag.\n' >&2
    exit 2 ;;
  multiline)
    printf 'rg: the literal "\\n" is not allowed in a regex\n\nConsider enabling multiline mode with the --multiline flag (or -U for short).\nWhen multiline mode is enabled, new line characters can be matched.\n' >&2
    exit 2 ;;
  io-hidden)
    printf 'rg: /private/hidden-name.txt: IO error for operation on /private/hidden-name.txt: Permission denied (os error 13)\n' >&2
    exit 2 ;;
esac
exit 1
"#;
        let temp = TempDir::new().unwrap();
        let (_guard, rg_path, definition) = fake_rg_definition(temp.path(), script, true);
        let _offline = OfflineOverride::enable();
        let ctx = TestContext::new(temp.path());

        for (mode, pattern, reason, hint) in [
            ("unclosed", "foo(", "unclosed group", "literal"),
            ("lookaround", "value_1_(?!3)", "look-around", "read tool"),
            (
                "multiline",
                "foo\\nbar",
                "not allowed in a regex",
                "read tool",
            ),
        ] {
            write_mode(&rg_path, script, mode);
            let error = execute(&definition, json!({ "pattern": pattern }), &ctx)
                .await
                .expect_err("rg exits 2");
            assert!(
                error.message.contains(reason),
                "mode={mode}: {}",
                error.message
            );
            assert!(
                error.message.contains(hint),
                "mode={mode}: {}",
                error.message
            );
            assert_ne!(error.message, "ripgrep exited with code 2");
        }

        write_mode(&rg_path, script, "io-hidden");
        let error = execute(&definition, json!({ "pattern": "foo" }), &ctx)
            .await
            .expect_err("rg exits 2");
        assert!(
            error.message.contains("ripgrep exited with code 2"),
            "{}",
            error.message
        );
        assert!(
            error.message.contains("permission denied"),
            "{}",
            error.message
        );
        assert!(!error.message.contains("hidden-name"), "{}", error.message);
        assert!(!error.message.contains("/private/"), "{}", error.message);
    }

    #[tokio::test]
    async fn newline_filenames_cannot_spoof_regex_diagnostics_with_path_filter() {
        let script = r#"#!/bin/sh
mode="$W418_MODE"
case "$mode" in
  newline-error-line)
    printf 'rg: /srv/workspace/blocked\nerror: hidden-name.txt: Permission denied (os error 13)\n' >&2
    exit 2 ;;
  spoofed-header-with-io)
    printf 'rg: /srv/workspace/blocked\nrg: regex parse error:\n    (?:x)\nerror: hidden-name.txt: Permission denied (os error 13)\n' >&2
    exit 2 ;;
  spoofed-header-no-io-text)
    printf 'rg: /srv/workspace/blocked\nrg: regex parse error:\n    (?:x)\nerror: hidden-name.txt\n' >&2
    exit 2 ;;
  missing-newline-file)
    printf 'rg: /srv/workspace/blocked\nerror: hidden-name.txt: No such file or directory (os error 2)\n' >&2
    exit 2 ;;
  bare-error-no-header)
    printf 'error: hidden-name.txt\n' >&2
    exit 2 ;;
  real-unclosed)
    printf 'rg: regex parse error:\n    (?:foo()\n       ^\nerror: unclosed group\n' >&2
    exit 2 ;;
esac
exit 1
"#;
        let temp = TempDir::new().unwrap();
        let (_guard, rg_path, filtered_def) = fake_rg_definition(temp.path(), script, true);
        let (_unfiltered_guard, unfiltered_rg, unfiltered_def) =
            fake_rg_definition(temp.path(), script, false);
        let _offline = OfflineOverride::enable();
        let ctx = TestContext::new(temp.path());

        for (mode, category) in [
            ("newline-error-line", "permission denied; file paths hidden"),
            (
                "spoofed-header-with-io",
                "permission denied; file paths hidden",
            ),
            ("spoofed-header-no-io-text", "file paths hidden"),
            (
                "missing-newline-file",
                "file or directory not found; file paths hidden",
            ),
            ("bare-error-no-header", "file paths hidden"),
        ] {
            write_mode(&rg_path, script, mode);
            let error = execute(&filtered_def, json!({ "pattern": "foo" }), &ctx)
                .await
                .expect_err("rg exits 2");
            assert!(
                error.message.contains("ripgrep exited with code 2"),
                "mode={mode}: {}",
                error.message
            );
            assert!(
                error.message.contains(category),
                "mode={mode}: {}",
                error.message
            );
            assert!(
                !error.message.contains("regex error"),
                "mode={mode}: {}",
                error.message
            );
            assert!(
                !error.message.contains("hidden-name"),
                "mode={mode}: {}",
                error.message
            );
            assert!(
                !error.message.contains("/srv/"),
                "mode={mode}: {}",
                error.message
            );
            assert!(
                !error.message.contains("blocked"),
                "mode={mode}: {}",
                error.message
            );
        }

        // 真正的正则语法错误即使开启路径过滤也仍然给出原因与提示。
        write_mode(&rg_path, script, "real-unclosed");
        let error = execute(&filtered_def, json!({ "pattern": "foo(" }), &ctx)
            .await
            .expect_err("rg exits 2");
        assert!(
            error.message.contains("unclosed group"),
            "{}",
            error.message
        );
        assert!(error.message.contains("literal"), "{}", error.message);
        assert!(
            !error.message.contains("file paths hidden"),
            "{}",
            error.message
        );

        // 未开启路径过滤时保持原有行为（直接回显 stderr）。
        write_mode(&unfiltered_rg, script, "bare-error-no-header");
        let error = execute(&unfiltered_def, json!({ "pattern": "foo(" }), &ctx)
            .await
            .expect_err("rg exits 2");
        assert!(
            error.message.contains("hidden-name.txt"),
            "unfiltered stderr is preserved: {}",
            error.message
        );
    }

    #[tokio::test]
    async fn argv_sorts_by_path_and_limit_notice_counts_unshown_matches() {
        let script = r#"#!/bin/sh
for arg in "$@"; do last="$arg"; done
if [ -n "$W418_UNUSED" ]; then :; fi
mode="argv"
case "$mode" in
  argv)
    i=1
    while [ "$i" -le 5 ]; do
      printf '{"type":"match","data":{"path":{"text":"%s/a.txt"},"lines":{"text":"hit %d\\n"},"line_number":%d}}\n' "$last" "$i" "$i"
      i=$((i+1))
    done
    exit 0 ;;
esac
"#;
        // Record argv to a fixed path passed inside the script text (no env vars needed).
        let temp = TempDir::new().unwrap();
        let record = temp.path().join("argv.txt");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n{}",
            record.display(),
            script.trim_start_matches("#!/bin/sh\n")
        );
        let (_guard, _rg_path, definition) = fake_rg_definition(temp.path(), &script, true);
        let _offline = OfflineOverride::enable();
        let ctx = TestContext::new(temp.path());
        let result = execute(
            &definition,
            json!({ "pattern": "hit", "path": ".", "limit": 2 }),
            &ctx,
        )
        .await
        .unwrap();
        let text = text_output(&result);
        let body = text.split("\n\n[").next().unwrap_or("");
        assert_eq!(body.lines().count(), 2, "{text}");
        assert!(text.contains("; 3 more matches not shown"), "{text}");
        assert_eq!(result.details, json!({ "matchLimitReached": 2 }));

        let argv = std::fs::read_to_string(&record).unwrap();
        let args: Vec<&str> = argv.lines().collect();
        assert!(args.contains(&"--sort=path"), "{args:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn grep_searches_gbk_and_utf16_files_and_reports_skipped_files() {
    let temp = TempDir::new().unwrap();
    let gbk = temp.path().join("gbk.txt");
    let (encoded, _, had_errors) = encoding_rs::GBK.encode("第一行\n目标行\n");
    assert!(!had_errors);
    std::fs::write(&gbk, encoded.as_ref()).unwrap();
    let utf16 = temp.path().join("utf16.txt");
    let mut utf16_bytes = vec![0xFF, 0xFE];
    for unit in "第一行\n目标行\n".encode_utf16() {
        utf16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::write(&utf16, utf16_bytes).unwrap();
    std::fs::write(temp.path().join("binary.bin"), [0x00u8, 0xFF, 0x61]).unwrap();

    let definition = grep_definition(temp.path().to_string_lossy(), None);
    let ctx = TestContext::new(temp.path());
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "supplemental".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "目标行", "path": "." }),
                &ctx,
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let text = text_output(&result);
    assert!(text.contains("gbk.txt:2: 目标行"), "{text}");
    assert!(text.contains("utf16.txt:2: 目标行"), "{text}");
    assert!(
        text.contains("Skipped 1 file that could not be decoded as text"),
        "{text}"
    );
}

/// 快路径不读文件：短行和长行都只用 rg 事件里的 `lines.text` 和 `submatches`。
#[cfg(unix)]
struct NoReadOps;

#[cfg(unix)]
#[async_trait]
impl GrepOperations for NoReadOps {
    async fn is_directory(&self, _absolute_path: &Path) -> Result<bool, ToolOperationError> {
        Ok(false)
    }

    async fn read_file(&self, absolute_path: &Path) -> Result<String, ToolOperationError> {
        panic!("grep fast path must not read {}", absolute_path.display());
    }
}

/// 从通知里的逐条入口拼出 `read` 参数，验证模型可以照抄。
#[cfg(unix)]
async fn read_from_hint(temp: &TempDir, hint: &str) -> String {
    let hint = hint.trim_end_matches(']');
    let (path, _) = hint.split_once(':').expect("path:line hint");
    let mut params = serde_json::Map::new();
    params.insert("path".to_string(), json!(path));
    for token in hint.split_whitespace() {
        let Some((key, value)) = token.split_once('=') else {
            continue;
        };
        match key {
            "offset" | "limit" | "byteStart" | "byteEnd" => {
                params.insert(
                    key.to_string(),
                    json!(value.parse::<u64>().expect("numeric hint value")),
                );
            }
            "previewVersion" => {
                params.insert(key.to_string(), json!(value));
            }
            _ => {}
        }
    }
    let definition = create_read_tool_definition(temp.path().to_string_lossy(), None);
    let result = execute(
        &definition,
        JsonValue::Object(params),
        &TestContext::new(temp.path()),
    )
    .await
    .expect("read from hint");
    text_output(&result)
}

#[cfg(unix)]
#[tokio::test]
async fn truncated_line_hints_can_be_copied_into_read() {
    let temp = TempDir::new().expect("temp");
    let line = format!(
        "{}needle{}needle{}",
        "a".repeat(120),
        "b".repeat(100),
        "c".repeat(300)
    );
    let file = temp.path().join("example.txt");
    std::fs::write(&file, format!("{line}\n")).expect("write");
    let definition = grep_definition(temp.path().to_string_lossy(), Some(Arc::new(NoReadOps)));
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "hits".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "needle", "path": "example.txt" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let output = text_output(&result);
    let version = format!("{:016x}", fingerprint_bytes(line.as_bytes()));
    let hints: Vec<&str> = output
        .lines()
        .filter(|line| line.contains("previewVersion="))
        .collect();
    assert_eq!(hints.len(), 4, "{output}");
    assert_eq!(
        hints[0],
        format!(
            "example.txt:1 offset=1 limit=1 byteStart=120 byteEnd=126 previewVersion={version} (hit 1/4)"
        )
    );
    assert_eq!(
        hints[1],
        format!(
            "example.txt:1 offset=1 limit=1 byteStart=226 byteEnd=232 previewVersion={version} (hit 2/4)"
        )
    );
    assert_eq!(
        hints[2],
        format!(
            "example.txt:1 offset=1 limit=1 byteStart=120 byteEnd=126 previewVersion={version} (hit 3/4)"
        )
    );
    assert_eq!(
        hints[3].trim_end_matches(']'),
        format!(
            "example.txt:1 offset=1 limit=1 byteStart=532 byteEnd=532 previewVersion={version} (hit 4/4)"
        )
    );
    assert_eq!(details(&result), json!({ "linesTruncated": true }));

    let fragment = read_from_hint(&temp, hints[0]).await;
    assert_eq!(
        fragment,
        format!(
            "example.txt:1 [bytes 0..326 of 532; hit 120..126; left truncated=false, right truncated=true]\n{}",
            &line[..326]
        )
    );
    assert!(fragment.contains("needle"));
}

#[cfg(unix)]
#[tokio::test]
async fn crlf_truncated_line_hint_matches_the_read_line_version() {
    let temp = TempDir::new().expect("temp");
    let body = format!("{}needle{}", "x".repeat(120), "y".repeat(400));
    let file = temp.path().join("example.txt");
    std::fs::write(&file, format!("{body}\r\n")).expect("write");
    let definition = grep_definition(temp.path().to_string_lossy(), Some(Arc::new(NoReadOps)));
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "crlf-hit".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "needle", "path": "example.txt" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let output = text_output(&result);
    let hint = output
        .lines()
        .find(|line| line.contains("previewVersion="))
        .expect("hint line");
    let version = format!("{:016x}", fingerprint_bytes(body.as_bytes()));
    assert_eq!(
        hint.trim_end_matches(']'),
        format!(
            "example.txt:1 offset=1 limit=1 byteStart=120 byteEnd=126 previewVersion={version} (hit 1/1)"
        )
    );
    let fragment = read_from_hint(&temp, hint).await;
    assert_eq!(
        fragment,
        format!(
            "example.txt:1 [bytes 0..326 of {}; hit 120..126; left truncated=false, right truncated=true]\n{}",
            body.len(),
            &body[..326]
        )
    );
    assert!(!fragment.contains('\r'));
}

#[cfg(unix)]
#[tokio::test]
async fn short_line_hits_do_not_add_hints_or_read_the_file() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("example.txt");
    std::fs::write(&file, "match line\n").expect("write");
    let definition = grep_definition(temp.path().to_string_lossy(), Some(Arc::new(NoReadOps)));
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "short-hit".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "match", "path": "example.txt" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    assert_eq!(text_output(&result), "example.txt:1: match line");
    assert_eq!(details(&result), json!(null));
}

#[cfg(unix)]
#[tokio::test]
async fn truncated_line_hints_are_capped_with_an_omitted_count() {
    let temp = TempDir::new().expect("temp");
    let file = temp.path().join("example.txt");
    std::fs::write(&file, "placeholder\n").expect("write");
    let definition = grep_definition(temp.path().to_string_lossy(), Some(Arc::new(NoReadOps)));
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "many-hits".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "needle", "path": "example.txt" }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let output = text_output(&result);
    assert_eq!(output.matches("previewVersion=").count(), 8, "{output}");
    assert_eq!(output.matches("offset=").count(), 8, "{output}");
    assert!(
        output.ends_with(
            "... 2 more truncated line hits not shown; narrow the pattern or use read with byteStart/byteEnd.]"
        ),
        "{output}"
    );
    assert_eq!(details(&result), json!({ "linesTruncated": true }));
}

#[cfg(unix)]
#[tokio::test]
async fn truncated_line_hints_work_with_context_blocks() {
    let temp = TempDir::new().expect("temp");
    let line = format!("{}needle{}", "a".repeat(120), "b".repeat(400));
    let file = temp.path().join("example.txt");
    std::fs::write(&file, format!("first\n{line}\nlast\n")).expect("write");
    let definition = grep_definition(
        temp.path().to_string_lossy(),
        Some(Arc::new(FixedOps {
            is_directory: false,
        })),
    );
    let result = with_fake_tool(
        "rg",
        FAKE_RG,
        &[("FAKE_RG_MODE", "context-hit".to_string())],
        || async {
            execute(
                &definition,
                json!({ "pattern": "needle", "path": "example.txt", "context": 1 }),
                &TestContext::new(temp.path()),
            )
            .await
            .expect("execute")
        },
    )
    .await;
    let output = text_output(&result);
    assert!(output.contains("example.txt-1- first"), "{output}");
    assert!(output.contains("example.txt-3- last"), "{output}");
    let hint = output
        .lines()
        .find(|line| line.contains("previewVersion="))
        .expect("hint line");
    let version = format!("{:016x}", fingerprint_bytes(line.as_bytes()));
    assert_eq!(
        hint.trim_end_matches(']'),
        format!(
            "example.txt:2 offset=2 limit=1 byteStart=120 byteEnd=126 previewVersion={version} (hit 1/1)"
        )
    );
    let fragment = read_from_hint(&temp, hint).await;
    assert_eq!(
        fragment,
        format!(
            "example.txt:2 [bytes 0..326 of {}; hit 120..126; left truncated=false, right truncated=true]\n{}",
            line.len(),
            &line[..326]
        )
    );
}
