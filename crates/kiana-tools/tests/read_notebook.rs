use crate::file_tools_test_support;

use std::fs;
use std::sync::Arc;

use file_tools_test_support::{TestContext, execute, image_blocks, text_output};
use kiana_tools::read::{
    FILE_UNCHANGED_STUB, PriorReadStatus, ReadStateRegistry, ReadToolOptions,
    create_read_tool_definition,
};
use serde_json::{Value, json};
use tempfile::TempDir;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAX+XDSwAAAABJRU5ErkJggg==";

#[tokio::test]
async fn read_notebook() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("sample.ipynb");
    let state = Arc::new(ReadStateRegistry::new());
    let definition = create_read_tool_definition(
        temp.path().to_string_lossy(),
        Some(ReadToolOptions {
            read_state: Some(Arc::clone(&state)),
            ..ReadToolOptions::default()
        }),
    );
    let context = TestContext::new(temp.path());
    let read = || execute(&definition, json!({"path": "sample.ipynb"}), &context);
    let write = |notebook: Value| fs::write(&path, kiana_json::stringify(&notebook)).unwrap();

    write(json!({
        "metadata": {"kernelspec": {"language": "julia"}},
        "cells": [
            {"cell_type": "markdown", "source": ["# Results\n", "Notebook introduction."]},
            {"cell_type": "code", "id": "greeting", "source": "println(\"hello\")", "outputs": [
                {"output_type": "stream", "text": ["hello", ", notebook"]}
            ]},
            {"cell_type": "code", "source": "missing_name", "outputs": [
                {"output_type": "error", "ename": "UndefVarError", "evalue": "missing_name",
                 "traceback": ["Stacktrace:", "[1] top-level scope"]}
            ]}
        ]
    }));
    let result = read().await.unwrap();
    assert_eq!(result.is_error, None);
    let rendering = text_output(&result);
    assert!(rendering.contains("<cell id=\"cell-0\"><cell_type>markdown</cell_type>"));
    assert!(rendering.contains("<cell id=\"greeting\"><language>julia</language>"));
    assert!(rendering.contains("UndefVarError: missing_name\nStacktrace:\n[1] top-level scope"));
    insta::assert_snapshot!("rendering", rendering);
    assert!(matches!(
        state.check_prior_read(&path),
        PriorReadStatus::Fresh(_)
    ));
    assert_eq!(text_output(&read().await.unwrap()), FILE_UNCHANGED_STUB);

    let oversized = "é".repeat(10_001);
    write(json!({
        "metadata": {"language_info": {"name": "python"}},
        "cells": [
            {"cell_type": "code", "source": "values", "outputs": [
                {"output_type": "execute_result", "data": {"text/plain": "discarded text", "image/png": PNG}},
                {"output_type": "stream", "text": oversized}
            ]},
            {"cell_type": "code", "source": "plot()", "outputs": [
                {"output_type": "display_data", "data": {"text/plain": ["a ", "plot"],
                 "image/png": format!(" {}\n{}", &PNG[..40], &PNG[40..])}}
            ]}
        ]
    }));
    assert!(matches!(
        state.check_prior_read(&path),
        PriorReadStatus::Changed(_)
    ));
    let result = read().await.unwrap();
    assert_eq!(result.is_error, None);
    let text = text_output(&result);
    assert!(text.contains("jq '.cells[0].outputs'"));
    assert!(text.contains("a plot"));
    assert!(!text.contains('é'));
    assert!(!text.contains("discarded text"));
    assert!(!text.contains("<language>"));
    let images = image_blocks(&result);
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].data, PNG);
    assert_eq!(images[0].mime_type, "image/png");
    assert!(matches!(
        state.check_prior_read(&path),
        PriorReadStatus::Fresh(_)
    ));

    state.clear();
    fs::write(&path, b"{ invalid").unwrap();
    let result = read().await.unwrap();
    assert_eq!(result.is_error, Some(true));
    assert_eq!(result.structured_content, Some(Value::Null));
    assert_eq!(result.details["code"], "invalid_notebook");
    assert!(text_output(&result).contains("Invalid notebook JSON"));
    assert_eq!(state.check_prior_read(&path), PriorReadStatus::Missing);
}
