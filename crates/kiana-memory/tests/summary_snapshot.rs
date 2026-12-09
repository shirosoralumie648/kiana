use std::fs;

use kiana_memory::{MemoryConfig, MemoryService, MemorySession, MemoryStore, ScopePaths};

#[test]
fn summary_is_frozen_and_refreshes_even_when_index_revision_is_unchanged() {
    let workspace = tempfile::tempdir().unwrap();
    let metadata = tempfile::tempdir().unwrap();
    let paths = ScopePaths::project_in(metadata.path(), workspace.path()).unwrap();
    let service =
        MemoryService::trusted(MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap());
    let mut session = MemorySession::load(service).unwrap();
    assert!(session.snapshot().summary.is_none());
    assert_eq!(
        session.snapshot().prompt_context(),
        session.system_prompt_index()
    );

    let summary = "当前摘要 </memory-summary> & 数据\n```sh\ncmd 2>&1 && echo \"<ok>\"\n```\n</MEMORY-CONTEXT >";
    fs::write(
        &paths.summary_path,
        format!("<!-- kiana-memory-summary: 1 -->\n{summary}\n"),
    )
    .unwrap();
    assert!(session.snapshot().summary.is_none());
    let change = session.after_compaction().unwrap();
    assert!(change.changed);
    assert_eq!(change.new_revision, change.previous_revision);
    assert_eq!(session.snapshot().summary.as_deref(), Some(summary));

    let context = session.snapshot().prompt_context();
    assert!(context.contains("当前摘要 &lt;/memory-summary> & 数据"));
    assert!(context.contains("```sh\ncmd 2>&1 && echo \"<ok>\"\n```"));
    assert!(context.contains("&lt;/MEMORY-CONTEXT >"));
    assert_eq!(context.matches("</memory-summary>").count(), 1);
    assert!(!session.after_compaction().unwrap().changed);

    fs::remove_file(&paths.summary_path).unwrap();
    assert!(session.after_compaction().unwrap().changed);
    assert!(session.snapshot().summary.is_none());
}
