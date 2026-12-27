use super::*;
use crate::memory_config::MemoryWritePolicy;
use crate::memory_wiring::MemoryWiringOptions;
use kiana_memory::MemoryConfig;

fn options(root: &std::path::Path) -> MemoryWiringOptions {
    MemoryWiringOptions {
        enabled: true,
        auto_extract: false,
        root: Some(root.to_path_buf()),
        user_scope: false,
        user_root: None,
        session_dir: None,
    }
}

fn memory_at(root: &std::path::Path) -> Arc<SessionMemory> {
    SessionMemory::new_with_config(
        &options(root),
        &MemoryConfig {
            auto_extract: false,
            ..MemoryConfig::default()
        },
        &MemoryWritePolicy::default(),
        root.to_string_lossy().as_ref(),
        None,
        true,
        true,
    )
    .expect("memory")
    .expect("enabled")
}

#[test]
fn explicit_save_persists_and_undo_removes_it_from_next_prompt() {
    let dir = tempfile::tempdir().expect("temp");
    let memory = memory_at(dir.path());
    let receipt = memory
        .save_explicit("提交信息写英文")
        .expect("explicit save");
    assert!(receipt.contains("已记住：提交信息写英文"));
    assert!(
        memory
            .system_prompt_index()
            .unwrap_or_default()
            .contains("提交信息写英文"),
        "保存后快照应立即包含这条内容"
    );

    // 新对话（新的 SessionMemory 实例）也能读到。
    let reopened = memory_at(dir.path());
    assert!(
        reopened
            .system_prompt_index()
            .unwrap_or_default()
            .contains("提交信息写英文"),
        "重开新对话仍能用上"
    );

    let undone = memory.undo_last_save().expect("undo");
    assert!(undone.contains("已撤销"));
    let snapshot = memory.system_prompt_index().unwrap_or_default();
    assert!(!snapshot.contains("提交信息写英文"), "撤销后快照不再出现");
    assert!(
        memory
            .list_entries(MemoryScope::Project)
            .unwrap()
            .iter()
            .all(|e| !e.body.contains("提交信息写英文"))
    );
}

#[test]
fn secret_content_is_rejected_and_not_written() {
    let dir = tempfile::tempdir().expect("temp");
    let memory = memory_at(dir.path());
    let err = memory
        .save_explicit("我的密码是 password=SuperSecret123456")
        .expect_err("must reject secret");
    assert!(err.to_string().contains("疑似密钥"));
    assert!(
        memory
            .list_entries(MemoryScope::Project)
            .unwrap()
            .is_empty(),
        "密钥不得落盘"
    );
}

#[test]
fn three_choice_mapping_and_fallback_prompt_cover_all_choices() {
    assert_eq!(
        decision_from_answers(&[AskUserPromptAnswer {
            selected_indices: vec![0],
            other: None,
        }]),
        Some(SaveDecision::Approved)
    );
    assert_eq!(
        decision_from_answers(&[AskUserPromptAnswer {
            selected_indices: vec![1],
            other: Some("改好的内容".to_string()),
        }]),
        Some(SaveDecision::Edited("改好的内容".to_string()))
    );
    assert_eq!(
        decision_from_answers(&[AskUserPromptAnswer {
            selected_indices: vec![2],
            other: None,
        }]),
        None
    );
    assert_eq!(decision_from_answers(&[]), None);
}

#[test]
fn batch_preview_and_body_edit_cover_editable_operation() {
    let mut batch = WriteBatch::new().add(MemoryEntryDraft::new(
        "title",
        "desc",
        MemoryType::User,
        "original body",
    ));
    let (preview, index) = batch_preview(&batch);
    assert_eq!(preview, "original body");
    let index = index.expect("editable");
    replace_body_at(&mut batch, index, "edited body");
    assert_eq!(batch_preview(&batch).0, "edited body");
    assert_eq!(batch.operations.len(), 1);
}
