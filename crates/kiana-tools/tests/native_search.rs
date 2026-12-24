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
