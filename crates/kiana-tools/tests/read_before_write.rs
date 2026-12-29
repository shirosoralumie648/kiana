//! 第 2 周：read-before-write 门禁的集成测试。
//!
//! 覆盖计划里的行为契约：
//! - 没读过文件就 edit/write 返回 `ReadBeforeEdit`；
//! - 读后外部修改返回 `FileChangedSinceRead` / `FILE_CHANGED_SINCE_READ`；
//! - 截断读只能改看到过的行；
//! - 两个并行写同一文件被串行化；
//! - 成功写入后旧快照失效（按写出的字节重建基线）。

use crate::file_tools_test_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use file_tools_test_support::{TestContext, execute};
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_sandbox::{ExecutionPolicy, SandboxPolicy};
use kiana_tools::apply_patch::{ApplyPatchToolOptions, create_apply_patch_tool_definition};
use kiana_tools::edit::{EditToolOptions, create_edit_tool_definition};
use kiana_tools::read::{
    PriorReadStatus, ReadStateRegistry, ReadToolOptions, create_read_tool_definition,
    fingerprint_bytes,
};
use kiana_tools::write::{WriteToolOptions, create_write_tool_definition};
use serde_json::json;
use tempfile::TempDir;

/// 1x1 红色 PNG（最小合法 PNG）：read 的图片分支会把它记为非文本读取。
const TINY_PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAX+XDSwAAAABJRU5ErkJggg==";

/// 一套隔离的测试环境：独立临时目录、独立读记录表、DangerFullAccess 策略
/// （读后写门禁与路径策略无关，这里只测门禁本身）。
struct Harness {
    _temp: TempDir,
    root: PathBuf,
    registry: Arc<ReadStateRegistry>,
    policy: Arc<ExecutionPolicy>,
}

impl Harness {
    fn new() -> Self {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().to_path_buf();
        let registry = Arc::new(ReadStateRegistry::new());
        let policy = Arc::new(ExecutionPolicy::new(
            SandboxPolicy::danger_full_access(),
            root.clone(),
        ));
        Self {
            _temp: temp,
            root,
            registry,
            policy,
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn read_definition(&self) -> ToolDefinition {
        create_read_tool_definition(
            self.root.to_string_lossy(),
            Some(ReadToolOptions {
                read_state: Some(Arc::clone(&self.registry)),
                ..ReadToolOptions::default()
            }),
        )
    }

    fn write_definition(&self) -> ToolDefinition {
        create_write_tool_definition(
            self.root.to_string_lossy(),
            Some(WriteToolOptions {
                execution_policy: Some(Arc::clone(&self.policy)),
                read_state: Some(Arc::clone(&self.registry)),
                ..WriteToolOptions::default()
            }),
        )
    }

    fn edit_definition(&self) -> ToolDefinition {
        create_edit_tool_definition(
            self.root.to_string_lossy(),
            Some(EditToolOptions {
                execution_policy: Some(Arc::clone(&self.policy)),
                read_state: Some(Arc::clone(&self.registry)),
                ..EditToolOptions::default()
            }),
        )
    }

    fn apply_patch_definition(&self) -> ToolDefinition {
        create_apply_patch_tool_definition(
            self.root.to_string_lossy(),
            Some(ApplyPatchToolOptions {
                execution_policy: Some(Arc::clone(&self.policy)),
                read_state: Some(Arc::clone(&self.registry)),
                ..ApplyPatchToolOptions::default()
            }),
        )
    }

    fn ctx(&self) -> Arc<dyn kiana_ext_api::types::ExtensionToolContextApi> {
        TestContext::new(&self.root)
    }

    fn write_file(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.file(name);
        fs::write(&path, contents).expect("fixture");
        path
    }
}

fn write_params(path: &Path, content: &str) -> serde_json::Value {
    json!({ "path": path.to_string_lossy(), "content": content })
}

fn edit_params(path: &Path, old: &str, new: &str) -> serde_json::Value {
    json!({
        "path": path.to_string_lossy(),
        "edits": [{ "oldText": old, "newText": new }],
    })
}

async fn read(harness: &Harness, _path: &Path, params: serde_json::Value) -> String {
    let result = execute(&harness.read_definition(), params, &harness.ctx())
        .await
        .expect("read");
    file_tools_test_support::text_output(&result)
}

#[tokio::test]
async fn write_to_an_existing_file_requires_a_prior_read() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "original\n");

    let error = execute(
        &harness.write_definition(),
        write_params(&path, "new\n"),
        &harness.ctx(),
    )
    .await
    .expect_err("unread file must be rejected");
    assert!(
        error.message.contains("ReadBeforeEdit"),
        "{}",
        error.message
    );
    assert_eq!(fs::read_to_string(&path).expect("read"), "original\n");
}

#[tokio::test]
async fn edit_requires_a_prior_read() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "original\n");

    let error = execute(
        &harness.edit_definition(),
        edit_params(&path, "original", "changed"),
        &harness.ctx(),
    )
    .await
    .expect_err("unread file must be rejected");
    assert!(
        error.message.contains("ReadBeforeEdit"),
        "{}",
        error.message
    );
    assert_eq!(fs::read_to_string(&path).expect("read"), "original\n");
}

#[tokio::test]
async fn reading_records_device_inode_fingerprint_and_ranges() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "one\ntwo\nthree\n");

    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    match harness.registry.check_prior_read(&path) {
        PriorReadStatus::Fresh(record) => {
            assert_ne!(record.ino, 0, "Linux should expose inode identity");
            assert_eq!(record.size, fs::metadata(&path).expect("stat").len());
            assert_eq!(
                record.content_hash,
                fingerprint_bytes(fs::read(&path).expect("read").as_slice())
            );
            assert_eq!(record.ranges.len(), 1);
            assert_eq!((record.ranges[0].start, record.ranges[0].end), (1, 4));
            assert!(record.text);
        }
        other => panic!("expected a fresh read record, got {other:?}"),
    }
}

#[tokio::test]
async fn reading_with_the_read_tool_unlocks_edit_and_write() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "one\ntwo\n");

    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    execute(
        &harness.edit_definition(),
        edit_params(&path, "two", "TWO"),
        &harness.ctx(),
    )
    .await
    .expect("edit after read");
    assert_eq!(fs::read_to_string(&path).expect("read"), "one\nTWO\n");

    execute(
        &harness.write_definition(),
        write_params(&path, "rewritten\n"),
        &harness.ctx(),
    )
    .await
    .expect("write after read");
    assert_eq!(fs::read_to_string(&path).expect("read"), "rewritten\n");
}

#[tokio::test]
async fn external_modification_after_read_returns_file_changed_since_read() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "original\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    // 外部进程改写：mtime/size/内容哈希都会变。
    fs::write(&path, "changed elsewhere\n").expect("external write");

    let error = execute(
        &harness.edit_definition(),
        edit_params(&path, "changed", "mine"),
        &harness.ctx(),
    )
    .await
    .expect_err("stale read must be rejected");
    assert!(
        error.message.contains("FileChangedSinceRead"),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("FILE_CHANGED_SINCE_READ"),
        "{}",
        error.message
    );
    assert_eq!(
        fs::read_to_string(&path).expect("read"),
        "changed elsewhere\n"
    );
}

#[tokio::test]
async fn external_modification_with_same_size_and_mtime_is_caught_by_the_content_hash() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "aaaa\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;
    let original_mtime = fs::metadata(&path)
        .expect("stat")
        .modified()
        .expect("mtime");

    // 同长度替换；把 mtime 恢复成读记录时的值，只有内容哈希能发现。
    fs::write(&path, "bbbb\n").expect("external write");
    let file = fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open");
    file.set_modified(original_mtime).expect("restore mtime");

    let error = execute(
        &harness.edit_definition(),
        edit_params(&path, "bbbb", "CCCC"),
        &harness.ctx(),
    )
    .await
    .expect_err("hash mismatch must be rejected");
    assert!(
        error.message.contains("FileChangedSinceRead"),
        "{}",
        error.message
    );
}

#[tokio::test]
async fn truncated_read_only_allows_editing_the_seen_lines() {
    let harness = Harness::new();
    let path = harness.write_file("big.txt", "line1\nline2\nline3\nline4\nline5\nline6\n");

    // 只读前两行。
    read(
        &harness,
        &path,
        json!({ "path": path.to_string_lossy(), "limit": 2 }),
    )
    .await;

    // 未看到的第 5 行不能被修改。
    let error = execute(
        &harness.edit_definition(),
        edit_params(&path, "line5", "LINE5"),
        &harness.ctx(),
    )
    .await
    .expect_err("unseen lines must stay read-only");
    assert!(
        error.message.contains("READ_RANGE_NOT_SEEN"),
        "{}",
        error.message
    );
    assert!(fs::read_to_string(&path).expect("read").contains("line5"));

    // 看到过的第 1 行可以修改。
    execute(
        &harness.edit_definition(),
        edit_params(&path, "line1", "LINE1"),
        &harness.ctx(),
    )
    .await
    .expect("seen line is editable");
    assert!(
        fs::read_to_string(&path)
            .expect("read")
            .starts_with("LINE1\n")
    );
}

#[tokio::test]
async fn truncated_read_cannot_overwrite_the_whole_file() {
    let harness = Harness::new();
    let path = harness.write_file("big.txt", "a\nb\nc\n");
    read(
        &harness,
        &path,
        json!({ "path": path.to_string_lossy(), "limit": 1 }),
    )
    .await;

    let error = execute(
        &harness.write_definition(),
        write_params(&path, "x\n"),
        &harness.ctx(),
    )
    .await
    .expect_err("partial read must not unlock a full overwrite");
    assert!(
        error.message.contains("ReadBeforeEdit"),
        "{}",
        error.message
    );
    assert_eq!(fs::read_to_string(&path).expect("read"), "a\nb\nc\n");
}

#[tokio::test]
async fn parallel_edits_on_the_same_file_are_serialized_and_both_apply() {
    let harness = Harness::new();
    let path = harness.write_file("parallel.txt", "alpha\nbeta\ngamma\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    let definition = harness.edit_definition();
    let ctx = harness.ctx();
    let (first, second) = tokio::join!(
        execute(&definition, edit_params(&path, "alpha", "ALPHA"), &ctx,),
        execute(&definition, edit_params(&path, "beta", "BETA"), &ctx)
    );
    first.expect("first edit");
    second.expect("second edit");
    assert_eq!(
        fs::read_to_string(&path).expect("read"),
        "ALPHA\nBETA\ngamma\n"
    );
}

#[tokio::test]
async fn parallel_writes_on_the_same_file_are_serialized() {
    let harness = Harness::new();
    let path = harness.write_file("parallel-write.txt", "seed\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    let definition = harness.write_definition();
    let ctx = harness.ctx();
    let (first, second) = tokio::join!(
        execute(&definition, write_params(&path, "first\n"), &ctx),
        execute(&definition, write_params(&path, "second\n"), &ctx)
    );
    first.expect("first write");
    second.expect("second write");
    let final_content = fs::read_to_string(&path).expect("read");
    assert!(
        final_content == "first\n" || final_content == "second\n",
        "one complete write must win, not a torn mixture: {final_content:?}"
    );
}

#[tokio::test]
async fn invalidating_the_record_forces_a_re_read() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "hello\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;
    harness.registry.invalidate(&path);

    let error = execute(
        &harness.edit_definition(),
        edit_params(&path, "hello", "bye"),
        &harness.ctx(),
    )
    .await
    .expect_err("invalidated record must not authorize a write");
    assert!(
        error.message.contains("ReadBeforeEdit"),
        "{}",
        error.message
    );
}

#[tokio::test]
async fn writing_a_new_file_needs_no_prior_read() {
    let harness = Harness::new();
    let path = harness.file("brand-new.txt");
    execute(
        &harness.write_definition(),
        write_params(&path, "seed\n"),
        &harness.ctx(),
    )
    .await
    .expect("new file");
    assert_eq!(fs::read_to_string(&path).expect("read"), "seed\n");
}

#[tokio::test]
async fn edit_and_write_agree_on_read_before_write() {
    let harness = Harness::new();
    let path = harness.write_file("shared.txt", "one\ntwo\n");

    let write_error = execute(
        &harness.write_definition(),
        write_params(&path, "x"),
        &harness.ctx(),
    )
    .await
    .expect_err("write needs a read");
    let edit_error = execute(
        &harness.edit_definition(),
        edit_params(&path, "one", "1"),
        &harness.ctx(),
    )
    .await
    .expect_err("edit needs a read");
    assert!(write_error.message.contains("ReadBeforeEdit"));
    assert!(edit_error.message.contains("ReadBeforeEdit"));
}

#[tokio::test]
async fn re_reading_after_an_external_change_unlocks_the_write() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "one\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    fs::write(&path, "two\n").expect("external write");
    let error = execute(
        &harness.edit_definition(),
        edit_params(&path, "two", "TWO"),
        &harness.ctx(),
    )
    .await
    .expect_err("stale read must be rejected");
    assert!(
        error.message.contains("FileChangedSinceRead"),
        "{}",
        error.message
    );

    // 错误文案要求重新 read；重新读取后同一个 edit 应该成功。
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;
    execute(
        &harness.edit_definition(),
        edit_params(&path, "two", "TWO"),
        &harness.ctx(),
    )
    .await
    .expect("edit after re-read");
    assert_eq!(fs::read_to_string(&path).expect("read"), "TWO\n");
}

#[tokio::test]
async fn a_non_text_read_does_not_unlock_edit_or_write() {
    let harness = Harness::new();
    let path = harness.file("picture.png");
    let png = kiana_core::base64_decode(TINY_PNG_BASE64);
    fs::write(&path, &png).expect("fixture");

    // read 的图片分支：内容被当作附件，记录为 text=false。
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    let edit_error = execute(
        &harness.edit_definition(),
        edit_params(&path, "not-there", "x"),
        &harness.ctx(),
    )
    .await
    .expect_err("an image read must not unlock edit");
    assert!(
        edit_error.message.contains("READ_NOT_TEXT"),
        "{}",
        edit_error.message
    );

    let write_error = execute(
        &harness.write_definition(),
        write_params(&path, "text"),
        &harness.ctx(),
    )
    .await
    .expect_err("an image read must not unlock write");
    assert!(
        write_error.message.contains("READ_NOT_TEXT"),
        "{}",
        write_error.message
    );

    assert_eq!(
        fs::read(&path).expect("read"),
        png,
        "image must be untouched"
    );
}

/// apply_patch 不要求先 read，因此修改已有文件只能按“部分覆盖”记录；后续 edit 落到
/// 补丁未出现的行时，仍必须被 read-before-write 拒绝。
#[tokio::test]
async fn apply_patch_does_not_mark_unseen_lines_as_read() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "alpha\nbeta\ngamma\n");
    let patch = format!(
        "*** Begin Patch\n*** Update File: {}\n@@\n-alpha\n+ALPHA\n*** End Patch\n",
        path.display()
    );
    execute(
        &harness.apply_patch_definition(),
        json!({ "patch": patch }),
        &harness.ctx(),
    )
    .await
    .expect("apply_patch works without a prior read");

    let error = execute(
        &harness.edit_definition(),
        edit_params(&path, "beta", "BETA"),
        &harness.ctx(),
    )
    .await
    .expect_err("editing a region the patch never showed must be rejected");
    assert_eq!(error.name.as_deref(), Some("ReadRangeNotSeen"), "{error:?}");
}

/// 补丁里真正新增的行属于模型刚写过的内容，apply_patch 后可以直接 edit；
/// 同一文件里补丁没覆盖的行仍被门禁拦住（见上一个测试）。
#[tokio::test]
async fn apply_patch_marks_patched_lines_as_read() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "alpha\nbeta\ngamma\n");
    let patch = format!(
        "*** Begin Patch\n*** Update File: {}\n@@\n-alpha\n+ALPHA\n*** End Patch\n",
        path.display()
    );
    execute(
        &harness.apply_patch_definition(),
        json!({ "patch": patch }),
        &harness.ctx(),
    )
    .await
    .expect("apply_patch works without a prior read");

    execute(
        &harness.edit_definition(),
        edit_params(&path, "ALPHA", "ALPHA2"),
        &harness.ctx(),
    )
    .await
    .expect("the patched line was written by the model itself");
}

/// 新建文件由模型提供全文，apply_patch 后可以直接 edit。
#[tokio::test]
async fn apply_patch_add_file_can_be_edited_immediately() {
    let harness = Harness::new();
    let path = harness.file("created.txt");
    let patch = format!(
        "*** Begin Patch\n*** Add File: {}\n+first\n+second\n*** End Patch\n",
        path.display()
    );
    execute(
        &harness.apply_patch_definition(),
        json!({ "patch": patch }),
        &harness.ctx(),
    )
    .await
    .expect("add file");

    execute(
        &harness.edit_definition(),
        edit_params(&path, "second", "SECOND"),
        &harness.ctx(),
    )
    .await
    .expect("full content was supplied by the model");
}

/// 文件只被 touch（内容没变）时 edit 可以直接改，不需要重新读一遍。
#[tokio::test]
async fn touching_a_read_file_does_not_require_reading_it_again() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "one\ntwo\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    let mtime = fs::metadata(&path)
        .expect("stat")
        .modified()
        .expect("mtime");
    let file = fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open");
    file.set_modified(mtime + std::time::Duration::from_secs(60))
        .expect("touch mtime");
    drop(file);

    let result = execute(
        &harness.edit_definition(),
        edit_params(&path, "two", "TWO"),
        &harness.ctx(),
    )
    .await
    .expect("a touch alone must not force a re-read");
    assert_eq!(fs::read_to_string(&path).expect("read"), "one\nTWO\n");
    let output = file_tools_test_support::text_output(&result);
    assert!(
        output.contains("Successfully replaced 1 block(s)"),
        "{output}"
    );
    assert!(!output.contains("文件在外面变过"), "{output}");
    assert!(result.details.get("externalChange").is_none());
}

/// 文件别处被外部改动、目标段仍然唯一匹配时继续应用，外部改动保留并提示。
#[tokio::test]
async fn external_change_outside_the_target_is_preserved_and_reported() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "alpha\nbeta\ngamma\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    fs::write(&path, "alpha changed\nbeta\ngamma\nadded\n").expect("external write");

    let result = execute(
        &harness.edit_definition(),
        edit_params(&path, "beta", "BETA"),
        &harness.ctx(),
    )
    .await
    .expect("the target block is still uniquely matched");
    assert_eq!(
        fs::read_to_string(&path).expect("read"),
        "alpha changed\nBETA\ngamma\nadded\n"
    );
    let output = file_tools_test_support::text_output(&result);
    assert!(output.contains("文件在外面变过"), "{output}");
    assert!(output.contains("changed on disk outside"), "{output}");
    assert!(!output.contains("不是精确匹配"), "{output}");
    assert_eq!(result.details["externalChange"], json!(true));
}

/// 要改的那段本身被外部改过时仍然拒绝，不覆盖别人的改动。
#[tokio::test]
async fn external_change_inside_the_target_is_still_rejected() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "alpha\nbeta\ngamma\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    fs::write(&path, "alpha\nbeta changed\ngamma\n").expect("external write");

    let error = execute(
        &harness.edit_definition(),
        edit_params(&path, "beta\ngamma", "BETA\ngamma"),
        &harness.ctx(),
    )
    .await
    .expect_err("the edited region itself changed");
    assert!(
        error.message.contains("FileChangedSinceRead"),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("FILE_CHANGED_SINCE_READ"),
        "{}",
        error.message
    );
    assert_eq!(
        fs::read_to_string(&path).expect("read"),
        "alpha\nbeta changed\ngamma\n"
    );
}

/// A near match must not replace a different middle line in an otherwise matching block.
#[tokio::test]
async fn fuzzy_edit_rejects_substantive_difference_on_middle_line() {
    let harness = Harness::new();
    let original = "if ready:\n    preserve_value()\n    finish()\n";
    let path = harness.write_file("fixture.py", original);
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;
    let error = execute(
        &harness.edit_definition(),
        edit_params(
            &path,
            "if ready:\n    preserve_valuE()\n    finish()",
            "if ready:\n    replacement()\n    finish()",
        ),
        &harness.ctx(),
    )
    .await
    .expect_err("the middle line differs in a non-whitespace character");
    assert!(
        error.message.contains("preserve_value()"),
        "{}",
        error.message
    );
    assert_eq!(fs::read_to_string(&path).expect("read"), original);
}

/// Internal spaces can be string data and must not be ignored by loose matching.
#[tokio::test]
async fn fuzzy_edit_rejects_changed_whitespace_inside_string() {
    let harness = Harness::new();
    let original = "if ready:\n    print(\"a b\")\n    finish()\n";
    let path = harness.write_file("fixture.py", original);
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;
    execute(
        &harness.edit_definition(),
        edit_params(
            &path,
            "if ready:\n    print(\"ab\")\n    finish()",
            "if ready:\n    print(\"new\")\n    finish()",
        ),
        &harness.ctx(),
    )
    .await
    .expect_err("internal whitespace is not indentation");
    assert_eq!(fs::read_to_string(&path).expect("read"), original);
}

/// NFKC-equivalent spaces must not be silently replaced inside a string.
#[tokio::test]
async fn fuzzy_edit_rejects_unicode_whitespace_changes_in_string() {
    for whitespace in ['\u{00a0}', '\u{3000}'] {
        let harness = Harness::new();
        let original = format!("if ready:\n    print(\"a{whitespace}b\")\n    finish()\n");
        let path = harness.write_file("fixture.py", &original);
        read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;
        execute(
            &harness.edit_definition(),
            edit_params(
                &path,
                "if ready:\n    print(\"a b\")\n    finish()",
                "if ready:\n    print(\"new\")\n    finish()",
            ),
            &harness.ctx(),
        )
        .await
        .expect_err("compatibility normalization cannot erase internal whitespace");
        assert_eq!(fs::read(&path).expect("read"), original.as_bytes());
        execute(
            &harness.edit_definition(),
            edit_params(
                &path,
                "if ready:\n    print(\"a b\")\n    finish()",
                "if ready:\n    print(\"a c\")\n    finish()",
            ),
            &harness.ctx(),
        )
        .await
        .expect("unchanged equivalent space can be safely restored");
        assert_eq!(
            fs::read_to_string(&path).expect("read"),
            format!("if ready:\n    print(\"a{whitespace}c\")\n    finish()\n")
        );
    }
}

/// Many equivalent spaces in a long common prefix are retained.
#[tokio::test]
async fn long_fuzzy_edit_preserves_many_equivalent_spaces() {
    let harness = Harness::new();
    let original = format!("{}end\n", "word\u{00a0}".repeat(300));
    let old = format!("{}end", "word ".repeat(300));
    let new = format!("{}finish", "word ".repeat(300));
    let path = harness.write_file("spaces.txt", &original);
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;
    execute(
        &harness.edit_definition(),
        edit_params(&path, &old, &new),
        &harness.ctx(),
    )
    .await
    .expect("common-prefix whitespace can be safely restored");
    assert_eq!(
        fs::read_to_string(&path).expect("read"),
        format!("{}finish\n", "word\u{00a0}".repeat(300))
    );
}

/// Large alignment falls back to prefix/suffix; ambiguous middle punctuation must not be lost.
#[tokio::test]
async fn long_fuzzy_edit_rejects_unmapped_middle_punctuation() {
    let harness = Harness::new();
    let filler = "a".repeat(1100);
    let original = format!("start {filler} “quoted” {filler} end\n");
    let old = format!("start {filler} \"quoted\" {filler} end");
    let new = format!("begin {filler} \"quoted\" {filler} finish");
    let path = harness.write_file("large.txt", &original);
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;
    execute(
        &harness.edit_definition(),
        edit_params(&path, &old, &new),
        &harness.ctx(),
    )
    .await
    .expect_err("unmapped middle punctuation cannot be safely restored");
    assert_eq!(fs::read_to_string(&path).expect("read"), original);

    let safe_new = format!("start {filler} \"quoted\" {filler} finish");
    execute(
        &harness.edit_definition(),
        edit_params(&path, &old, &safe_new),
        &harness.ctx(),
    )
    .await
    .expect("punctuation in the common prefix can be safely mapped");
    assert_eq!(
        fs::read_to_string(&path).expect("read"),
        format!("start {filler} “quoted” {filler} finish\n")
    );
}

/// 宽松匹配成功时说明不是精确匹配，并附上改完的那几行；原文弯引号保持原样。
#[tokio::test]
async fn loose_match_reports_not_exact_and_changed_lines() {
    let harness = Harness::new();
    let path = harness.write_file("notes.js", "const msg = \u{201c}Hello World\u{201d};\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    let result = execute(
        &harness.edit_definition(),
        edit_params(
            &path,
            "const msg = \"Hello World\";",
            "const msg = \"Goodbye\";",
        ),
        &harness.ctx(),
    )
    .await
    .expect("loose match should apply");
    assert_eq!(
        fs::read_to_string(&path).expect("read"),
        "const msg = \u{201c}Goodbye\u{201d};\n"
    );
    let output = file_tools_test_support::text_output(&result);
    assert!(
        output.contains("Successfully replaced 1 block(s)"),
        "{output}"
    );
    assert!(output.contains("不是精确匹配"), "{output}");
    assert!(output.contains("not an exact match"), "{output}");
    assert!(
        output.contains("const msg = \u{201c}Goodbye\u{201d};"),
        "{output}"
    );
    assert_eq!(result.details["exactMatch"], json!(false));
}

/// oldText 与 newText 相同：直接说明两段内容相同，不写盘。
#[tokio::test]
async fn identical_old_and_new_text_is_reported_without_writing() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "hello\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    let error = execute(
        &harness.edit_definition(),
        edit_params(&path, "hello", "hello"),
        &harness.ctx(),
    )
    .await
    .expect_err("identical text has nothing to change");
    assert_eq!(
        error.name.as_deref(),
        Some("EditAlreadyApplied"),
        "{error:?}"
    );
    assert!(
        error.message.contains("两段内容相同，没有改动"),
        "{}",
        error.message
    );
    assert_eq!(fs::read_to_string(&path).expect("read"), "hello\n");
}

/// 整份覆盖（write）在文件只被 touch 后仍要求重新读，不能借 edit 的放宽绕过。
#[tokio::test]
async fn writing_the_whole_file_still_requires_a_fresh_read_after_touch() {
    let harness = Harness::new();
    let path = harness.write_file("notes.txt", "one\n");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    let mtime = fs::metadata(&path)
        .expect("stat")
        .modified()
        .expect("mtime");
    let file = fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open");
    file.set_modified(mtime + std::time::Duration::from_secs(60))
        .expect("touch mtime");
    drop(file);

    let error = execute(
        &harness.write_definition(),
        write_params(&path, "rewritten\n"),
        &harness.ctx(),
    )
    .await
    .expect_err("whole-file overwrite still needs a fresh read");
    assert!(
        error.message.contains("FileChangedSinceRead"),
        "{}",
        error.message
    );
    assert_eq!(fs::read_to_string(&path).expect("read"), "one\n");
}

fn gbk_bytes(text: &str) -> Vec<u8> {
    let (bytes, _, had_errors) = encoding_rs::GBK.encode(text);
    assert!(!had_errors, "test fixture must be representable in GBK");
    bytes.into_owned()
}

fn utf16_bytes(text: &str, little_endian: bool, bom: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    if bom {
        bytes.extend_from_slice(if little_endian {
            &[0xFF, 0xFE]
        } else {
            &[0xFE, 0xFF]
        });
    }
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        });
    }
    bytes
}

/// GBK 文件按原编码和 CRLF 写回，未改动的行字节不变。
#[tokio::test]
async fn gbk_edit_preserves_encoding_and_line_endings() {
    let harness = Harness::new();
    let path = harness.file("gbk.txt");
    fs::write(&path, gbk_bytes("第一行\r\n第二行\r\n第三行\r\n")).expect("write fixture");

    let output = read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;
    assert!(output.contains("第一行"), "{output}");
    assert!(
        output.contains("[Encoding: GBK，按 UTF-8 显示]"),
        "{output}"
    );

    execute(
        &harness.edit_definition(),
        edit_params(&path, "第二行", "新行"),
        &harness.ctx(),
    )
    .await
    .expect("edit GBK file");

    let expected = gbk_bytes("第一行\r\n新行\r\n第三行\r\n");
    let bytes = fs::read(&path).expect("read");
    assert_eq!(bytes, expected);
    let prefix = gbk_bytes("第一行\r\n");
    let suffix = gbk_bytes("\r\n第三行\r\n");
    assert_eq!(&bytes[..prefix.len()], prefix.as_slice());
    assert_eq!(&bytes[bytes.len() - suffix.len()..], suffix.as_slice());
}

/// UTF-16（LE/BE）带 BOM 读取后按原编码和 BOM 写回。
#[tokio::test]
async fn utf16_edit_preserves_bom_and_encoding() {
    for little_endian in [true, false] {
        let harness = Harness::new();
        let path = harness.file("utf16.txt");
        fs::write(
            &path,
            utf16_bytes("第一行\r\n第二行\r\n", little_endian, true),
        )
        .expect("write fixture");

        let output = read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;
        let name = if little_endian {
            "UTF-16LE"
        } else {
            "UTF-16BE"
        };
        assert!(output.contains("第一行"), "{output}");
        assert!(
            output.contains(&format!("[Encoding: {name}，按 UTF-8 显示]")),
            "{output}"
        );

        execute(
            &harness.edit_definition(),
            edit_params(&path, "第二行", "新行"),
            &harness.ctx(),
        )
        .await
        .expect("edit UTF-16 file");
        assert_eq!(
            fs::read(&path).expect("read"),
            utf16_bytes("第一行\r\n新行\r\n", little_endian, true)
        );
    }
}

/// 无 BOM 的 UTF-16 CJK 也能识别、读取和按原编码写回。
#[tokio::test]
async fn bomless_utf16_cjk_can_be_read_and_edited() {
    for little_endian in [true, false] {
        let harness = Harness::new();
        let path = harness.file("utf16-nobom.txt");
        fs::write(&path, utf16_bytes("第一行\n第二行\n", little_endian, false))
            .expect("write fixture");

        let output = read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;
        let name = if little_endian {
            "UTF-16LE"
        } else {
            "UTF-16BE"
        };
        assert!(output.contains("第一行"), "{output}");
        assert!(
            output.contains(&format!("[Encoding: {name}，按 UTF-8 显示]")),
            "{output}"
        );

        execute(
            &harness.edit_definition(),
            edit_params(&path, "第二行", "新行"),
            &harness.ctx(),
        )
        .await
        .expect("edit BOM-less UTF-16 file");
        assert_eq!(
            fs::read(&path).expect("read"),
            utf16_bytes("第一行\n新行\n", little_endian, false)
        );
    }
}

/// 新内容包含原编码写不出的字符时不写盘，并指出是哪个字。
#[tokio::test]
async fn unmappable_characters_refuse_edit_and_write_without_touching_the_file() {
    let harness = Harness::new();
    let path = harness.file("gbk.txt");
    let original = gbk_bytes("第一行\r\n第二行\r\n");
    fs::write(&path, &original).expect("write fixture");
    read(&harness, &path, json!({ "path": path.to_string_lossy() })).await;

    let edit_error = execute(
        &harness.edit_definition(),
        edit_params(&path, "第二行", "第二行😀"),
        &harness.ctx(),
    )
    .await
    .expect_err("emoji cannot be encoded as GBK");
    assert!(edit_error.message.contains('😀'), "{}", edit_error.message);
    assert!(
        edit_error.message.contains("U+1F600"),
        "{}",
        edit_error.message
    );
    assert!(edit_error.message.contains("GBK"), "{}", edit_error.message);
    assert!(
        edit_error.message.contains("No changes were written"),
        "{}",
        edit_error.message
    );
    assert_eq!(fs::read(&path).expect("read"), original);

    let write_error = execute(
        &harness.write_definition(),
        write_params(&path, "第一行\r\n😀\r\n"),
        &harness.ctx(),
    )
    .await
    .expect_err("emoji cannot be encoded as GBK");
    assert!(
        write_error.message.contains('😀'),
        "{}",
        write_error.message
    );
    assert!(
        write_error.message.contains("U+1F600"),
        "{}",
        write_error.message
    );
    assert!(
        write_error.message.contains("GBK"),
        "{}",
        write_error.message
    );
    assert!(
        write_error.message.contains("No changes were written"),
        "{}",
        write_error.message
    );
    assert_eq!(fs::read(&path).expect("read"), original);
}

/// 编码猜不准时 read 报错说明原因，不拿猜测结果改文件。
#[tokio::test]
async fn ambiguous_encoding_is_reported_and_not_modified() {
    let harness = Harness::new();
    let path = harness.file("ambiguous.txt");
    let bytes = [0xA0u8, 0x4E, 0xA0, 0x4E];
    fs::write(&path, bytes).expect("write fixture");

    let result = execute(
        &harness.read_definition(),
        json!({ "path": path.to_string_lossy() }),
        &harness.ctx(),
    )
    .await
    .expect("read returns a tool result");
    assert_eq!(result.is_error, Some(true));
    let output = file_tools_test_support::text_output(&result);
    assert!(output.contains("encoding_uncertain"), "{output}");
    assert!(output.contains("编码猜不准"), "{output}");
    assert_eq!(fs::read(&path).expect("read"), bytes);

    let error = execute(
        &harness.edit_definition(),
        edit_params(&path, "x", "y"),
        &harness.ctx(),
    )
    .await
    .expect_err("unread ambiguous file must not be edited");
    assert!(
        error.message.contains("ReadBeforeEdit"),
        "{}",
        error.message
    );
    assert_eq!(fs::read(&path).expect("read"), bytes);
}

/// edit 遇到 .ipynb 直接提示改用 notebook_edit，不改文件。
#[tokio::test]
async fn edit_rejects_notebooks_and_points_to_notebook_edit() {
    let harness = Harness::new();
    let path = harness.write_file("sample.ipynb", "{}");

    let error = execute(
        &harness.edit_definition(),
        edit_params(&path, "{}", "{\"cells\":[]}"),
        &harness.ctx(),
    )
    .await
    .expect_err("edit must reject notebooks");
    assert!(error.message.contains("notebook_edit"), "{}", error.message);
    assert!(error.message.contains(".ipynb"), "{}", error.message);
    assert_eq!(fs::read_to_string(&path).expect("read"), "{}");
}
