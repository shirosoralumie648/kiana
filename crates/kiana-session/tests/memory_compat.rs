mod common;

use common::{HarnessOptions, create_harness, run};
use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryScope, MemoryService, MemoryStore, MemoryType,
    ScopePaths, WriteBatch, WriteSource,
};
use kiana_session::memory_wiring::MemoryWiringOptions;

async fn memory_prompt(root: &std::path::Path) -> String {
    let harness = create_harness(HarnessOptions {
        memory: Some(MemoryWiringOptions {
            enabled: true,
            root: Some(root.to_path_buf()),
            ..Default::default()
        }),
        ..Default::default()
    })
    .await;
    harness.session.memory_prompt_index().expect("memory index")
}

#[tokio::test]
async fn system_prompt_bytes_unchanged_without_summary() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let paths = ScopePaths::at_root(MemoryScope::Project, dir.path());
        let store = MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap();
        MemoryService::trusted(store)
            .apply(
                WriteBatch::new().add(MemoryEntryDraft::new(
                    "deploy-rule",
                    "never deploy on Fridays",
                    MemoryType::User,
                    "Schedule production deployments on other weekdays.",
                )),
                WriteSource::Test,
            )
            .unwrap();

        // Captured on the pre-change prompt implementation with
        // INSTA_UPDATE=always cargo nextest run -p kiana-session --test memory_compat.
        let baseline = memory_prompt(dir.path()).await;
        insta::assert_snapshot!("memory_prompt_without_summary", baseline);
        // Insta normalizes trailing newlines. Keep the byte-level assertion too.
        assert_eq!(
            baseline.as_bytes(),
            b"<!-- kiana-memory-format: 1 -->\n<!-- revision: 1 -->\n- [deploy-rule](topics/deploy-rule.md) \xe2\x80\x94 never deploy on Fridays\n",
        );

        std::fs::write(&paths.summary_path, " \n\t").unwrap();
        assert_eq!(memory_prompt(dir.path()).await.as_bytes(), baseline.as_bytes());

        let summary = "Schedule deployments Monday through Thursday.\n- Confirm on-call coverage.";
        std::fs::write(
            &paths.summary_path,
            format!("<!-- kiana-memory-summary: 1 -->\n\n{summary}\n"),
        )
        .unwrap();
        let with_summary = memory_prompt(dir.path()).await;
        insta::assert_snapshot!("memory_prompt_with_summary", with_summary);
        assert_eq!(
            with_summary.strip_prefix(&baseline),
            Some(format!("\n<memory-summary>\n{summary}\n</memory-summary>").as_str()),
        );
    })
    .await;
}
