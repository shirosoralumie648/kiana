//! WP11-AC12 的会话记忆快照刷新。

use crate::common;

use std::path::Path;

use common::{Harness, HarnessOptions, create_harness, run};
use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryScope, MemoryService, MemoryStore, MemoryType,
    ScopePaths, WriteBatch, WriteSource,
};
use kiana_session::memory_wiring::MemoryWiringOptions;

const NEW_ID: &str = "deploy-rule2";

fn write_entry(root: &Path, id: &str) {
    let paths = ScopePaths::at_root(MemoryScope::Project, root);
    let store = MemoryStore::open(paths, MemoryConfig::default()).unwrap();
    MemoryService::trusted(store)
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                id,
                "Deploy guidance",
                MemoryType::User,
                "Deploy on Mondays.",
            )),
            WriteSource::User,
        )
        .unwrap();
}

async fn session_with_memory(root: &Path) -> Harness {
    write_entry(root, "deploy-rule");
    create_harness(HarnessOptions {
        memory: Some(MemoryWiringOptions {
            enabled: true,
            root: Some(root.to_path_buf()),
            ..Default::default()
        }),
        ..Default::default()
    })
    .await
}

#[tokio::test]
async fn refresh_memory_reloads_snapshot() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let harness = session_with_memory(dir.path()).await;
        let session = &harness.session;
        let before = session.memory_prompt_index().unwrap();
        assert!(before.contains("deploy-rule"));

        write_entry(dir.path(), NEW_ID);
        assert_eq!(
            session.memory_prompt_index().as_deref(),
            Some(before.as_str())
        );
        assert!(session.refresh_memory());
        assert!(session.memory_prompt_index().unwrap().contains(NEW_ID));
        assert!(session.system_prompt().contains(NEW_ID));
        assert!(!session.refresh_memory());
    })
    .await;
}

#[tokio::test]
async fn reload_refreshes_memory_before_no_runner_return() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        // No extension bindings are installed. The constructor still creates a runner.
        let harness = session_with_memory(dir.path()).await;
        let session = &harness.session;
        write_entry(dir.path(), NEW_ID);
        assert!(!session.memory_prompt_index().unwrap().contains(NEW_ID));

        session.reload(None).await.unwrap();

        assert!(session.memory_prompt_index().unwrap().contains(NEW_ID));
    })
    .await;
}
