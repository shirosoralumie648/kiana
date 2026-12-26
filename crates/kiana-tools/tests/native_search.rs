//! Exercises the local tools against the installed fd and ripgrep executables.

use crate::search_shell_test_support;

use std::fs;
use std::sync::Arc;

use filetime::{FileTime, set_file_mtime};
use kiana_core::tools_manager::get_tool_path;
use kiana_tools::find::{FindSortOrder, FindToolOptions, create_find_tool_definition};
use kiana_tools::grep::{GrepToolOptions, create_grep_tool_definition};
use search_shell_test_support::{TestContext, execute, text_output};
use serde_json::json;

fn native_tool_available(tool: &str) -> bool {
    if get_tool_path(tool).is_some() {
        return true;
    }
    assert!(
        !cfg!(windows) || std::env::var_os("CI").is_none(),
        "{tool} is required by the Windows CI search tests"
    );
    eprintln!("Skipping native search coverage because {tool} is unavailable");
    false
}

#[tokio::test]
async fn native_find_filters_then_sorts_and_limits_results() {
    if !native_tool_available("fd") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("notes")).unwrap();
    fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
    for (name, seconds) in [
        ("a-old.txt", 1_700_000_000),
        ("b-new.txt", 1_700_000_100),
        ("notes/z-new.txt", 1_700_000_100),
        ("blocked.txt", 1_700_000_200),
        ("ignored.txt", 1_700_000_300),
    ] {
        let path = root.join(name);
        fs::write(&path, "").unwrap();
        set_file_mtime(&path, FileTime::from_unix_time(seconds, 0)).unwrap();
    }
    let ctx = TestContext::new(root);

    for (sort, expected) in [
        (FindSortOrder::Mtime, "b-new.txt\nnotes/z-new.txt"),
        (FindSortOrder::Path, "a-old.txt\nb-new.txt"),
    ] {
        let definition = create_find_tool_definition(
            root.join("unused").to_string_lossy(),
            Some(FindToolOptions {
                path_filter: Some(Arc::new(|path| {
                    !path.file_name().is_some_and(|name| name == "blocked.txt")
                })),
                sort,
                ..Default::default()
            }),
        );
        let result = execute(&definition, json!({ "pattern": "*.txt", "limit": 2 }), &ctx)
            .await
            .unwrap();
        assert_eq!(
            text_output(&result),
            format!(
                "{expected}\n\n[2 results limit reached. Use limit=4 for more, or refine pattern]"
            )
        );
        assert_eq!(result.details, json!({ "resultLimitReached": 2 }));
    }
}

#[tokio::test]
async fn native_grep_keeps_visible_matches_and_context_in_directory_and_file_searches() {
    if !native_tool_available("rg") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("notes")).unwrap();
    fs::write(root.join("notes/public.txt"), "before\nMATCH one\nafter\n").unwrap();
    fs::write(root.join("blocked.txt"), "match private\n").unwrap();
    let ctx = TestContext::new(root);
    let definition = create_grep_tool_definition(
        root.join("unused").to_string_lossy(),
        Some(GrepToolOptions {
            path_filter: Some(Arc::new(|path| {
                !path.file_name().is_some_and(|name| name == "blocked.txt")
            })),
            ..Default::default()
        }),
    );
    for (path, display) in [
        (".", "notes/public.txt"),
        ("notes/public.txt", "public.txt"),
    ] {
        let result = execute(
            &definition,
            json!({ "path": path, "pattern": "match", "ignoreCase": true, "context": 1 }),
            &ctx,
        )
        .await
        .unwrap();
        assert_eq!(
            text_output(&result),
            format!("{display}-1- before\n{display}:2: MATCH one\n{display}-3- after")
        );
        assert_eq!(result.details, json!(null));
    }
}

#[cfg(unix)]
mod issue_418 {
    use super::*;
    use kiana_core::tools_manager::ToolsManagerEnv;

    fn env_with_links(bin_dir: &std::path::Path, names: &[&str]) -> ToolsManagerEnv {
        fs::create_dir_all(bin_dir).unwrap();
        for name in names {
            if let Some(real) = get_tool_path(name) {
                let target = bin_dir.join(name);
                if !target.exists() {
                    std::os::unix::fs::symlink(real, target).unwrap();
                }
            }
        }
        ToolsManagerEnv {
            bin_dir: Some(bin_dir.to_path_buf()),
            command_exists: Some(Arc::new(|_| false)),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn native_find_matches_with_and_without_fd_across_globs() {
        if !native_tool_available("fd") || !native_tool_available("rg") {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("sub/deep")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(root.join(".gitignore"), "ignored.ts\n").unwrap();
        for name in [
            "b.ts",
            "a.ts",
            "sub/c.ts",
            "sub/deep/d.ts",
            "sub/note.txt",
            "read.me.json",
            "UPPER.TS",
            "Mixed.Ts",
            "ignored.ts",
            "node_modules/pkg/skip.ts",
        ] {
            fs::write(root.join(name), "content\n").unwrap();
        }
        // Make a git repo so gitignore applies through normal repository semantics too.
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();

        let with_fd_env = env_with_links(&root.join("bin-fd"), &["fd", "rg"]);
        let no_fd_env = env_with_links(&root.join("bin-no-fd"), &["rg"]);
        let ctx = TestContext::new(root);

        for sort in [FindSortOrder::Path, FindSortOrder::Mtime] {
            for pattern in ["*.ts", "*.TS", "*.json", "sub/*.ts"] {
                for limit in [100, 2] {
                    let mut results = Vec::new();
                    for env in [&with_fd_env, &no_fd_env, &no_fd_env] {
                        let definition = create_find_tool_definition(
                            root.to_string_lossy(),
                            Some(FindToolOptions {
                                sort,
                                tools_env: Some(env.clone()),
                                ..Default::default()
                            }),
                        );
                        let result = execute(
                            &definition,
                            json!({ "pattern": pattern, "limit": limit }),
                            &ctx,
                        )
                        .await
                        .unwrap();
                        results.push((text_output(&result), result.details));
                    }
                    assert_eq!(
                        results[0], results[1],
                        "fd vs rg fallback mismatch for pattern={pattern} sort={sort:?}"
                    );
                    assert_eq!(
                        results[1], results[2],
                        "repeated rg fallback runs differ for pattern={pattern} sort={sort:?}"
                    );
                    if limit == 100 {
                        // smart-case：`*.ts` 匹配 UPPER.TS，而含大写的 `*.TS` 不匹配小写扩展名。
                        assert_eq!(
                            results[1].0.contains("UPPER.TS"),
                            pattern == "*.ts" || pattern == "*.TS",
                            "UPPER.TS expectation for pattern={pattern}: {}",
                            results[1].0
                        );
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn native_grep_order_is_identical_across_repeated_searches() {
        if !native_tool_available("rg") {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for index in (0..300).rev() {
            fs::write(
                root.join(format!("file-{index:03}.txt")),
                format!("needle line {index}\n"),
            )
            .unwrap();
        }
        let ctx = TestContext::new(root);
        let definition =
            create_grep_tool_definition(root.to_string_lossy(), Some(GrepToolOptions::default()));
        let mut outputs = Vec::new();
        for _ in 0..4 {
            let result = execute(
                &definition,
                json!({ "pattern": "needle", "limit": 100 }),
                &ctx,
            )
            .await
            .unwrap();
            outputs.push((text_output(&result), result.details));
        }
        assert!(
            outputs[0].0.contains("more matches not shown"),
            "{}",
            outputs[0].0
        );
        for other in &outputs[1..] {
            assert_eq!(outputs[0], *other);
        }
    }

    #[tokio::test]
    async fn native_grep_regex_errors_with_path_filter_explain_the_cause() {
        if !native_tool_available("rg") {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("notes.txt"), "value_1_4\nfoo(bar\n").unwrap();
        let ctx = TestContext::new(root);
        let root_owned = root.to_path_buf();
        let definition = create_grep_tool_definition(
            root.to_string_lossy(),
            Some(GrepToolOptions {
                path_filter: Some(Arc::new(move |path| path.starts_with(&root_owned))),
                ..Default::default()
            }),
        );
        for (pattern, reason, hint) in [
            ("foo(", "unclosed group", "literal"),
            ("value_1_(?!3)", "look-around", "read tool"),
            ("foo\\nbar", "not allowed in a regex", "read tool"),
        ] {
            let error = execute(&definition, json!({ "pattern": pattern }), &ctx)
                .await
                .expect_err("invalid pattern must fail");
            assert!(
                error.message.contains(reason),
                "{pattern}: {}",
                error.message
            );
            assert!(error.message.contains(hint), "{pattern}: {}", error.message);
        }
    }
}
