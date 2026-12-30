//! A recorded local session passes through both provider parsers, with no
//! network client, real project or persisted user configuration involved.
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use kiana_policy::{PermissionMode, PermissionPolicy};

struct Bridge(AtomicUsize);

impl MemoryModelBridge for Bridge {
    fn complete<'a>(
        &'a self,
        _: &'static str,
        system: &'a str,
        user: &'a str,
        _: u64,
        _: Option<tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            assert!(!user.contains("先通知值班人") && !user.contains("工作日发布"));
            if system.contains("Consolidate") {
                assert!(system.contains("amend") && user.contains("部署安排"));
                assert!(user.contains("晚上不要发布"));
                Ok(json!({"operations": [
                    {"action":"amend","name":"部署安排","add":["晚上不要发布"]}
                ]})
                .to_string())
            } else {
                assert!(user.contains("user (spoken_at: 2026-01-01T00:00:01Z): 晚上不要发布"));
                Ok(json!({"memories": [
                    {"name":"部署安排","description":"安排","type":"user","body":"晚上不要发布"}
                ]})
                .to_string())
            }
        })
    }
}

#[tokio::test]
async fn persisted_update_uses_only_two_calls_and_keeps_original_body_local() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path();
    let sessions = cwd.join("sessions");
    std::fs::create_dir(&sessions).unwrap();
    let session = json!({"type":"session","version":3,"id":"new","timestamp":"2026-01-01T00:00:00Z","cwd":cwd});
    let message = json!({"type":"message","id":"u","parentId":null,"timestamp":"2026-01-01T00:00:01Z",
        "message":{"role":"user","content":[{"type":"text","text":"晚上不要发布"}],"timestamp":1}});
    std::fs::write(
        sessions.join("new.jsonl"),
        format!("{session}\n{message}\n"),
    )
    .unwrap();
    let memory = SessionMemory::new(
        &MemoryWiringOptions {
            enabled: true,
            auto_extract: true,
            root: Some(cwd.join("memory")),
            user_scope: false,
            user_root: None,
            session_dir: Some(sessions),
        },
        cwd.to_str().unwrap(),
        Some(Arc::new(PermissionEngine::new(PermissionPolicy::new(
            PermissionMode::BypassPermissions,
            cwd,
        )))),
        false,
        true,
    )
    .unwrap()
    .unwrap();
    let old = MemoryEntryDraft::new(
        "部署安排",
        "发布约定",
        MemoryType::User,
        "工作日发布，先通知值班人",
    );
    memory
        .apply(
            MemoryScope::Project,
            WriteBatch::new().add(old),
            WriteSource::User,
        )
        .unwrap();
    let bridge = Arc::new(Bridge(AtomicUsize::new(0)));
    memory.set_model_bridge(bridge.clone());
    let report = memory
        .run_extraction_at(now_millis() + 25_200_000, None, &NoHooks)
        .await
        .unwrap();
    assert_eq!(bridge.0.load(Ordering::SeqCst), 2);
    assert_eq!(report.entries_written, 1, "{report:?}");
    let entries = memory.list_entries(MemoryScope::Project).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].body.trim(),
        "工作日发布，先通知值班人\n晚上不要发布"
    );
}

#[test]
fn existing_line_keeps_full_name_and_description() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let store = kiana_memory::MemoryStore::open(
        ScopePaths::at_root(MemoryScope::Project, root),
        MemoryConfig::default(),
    )
    .unwrap();
    let service = MemoryService::trusted(store);
    let name = "部署安排".to_string();
    let description = format!("{}尾", "说".repeat(249));
    service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                name.clone(),
                description.clone(),
                MemoryType::User,
                "Rule: 工作日发布。\nWhy: 值班安排。\nHow to apply: 提前通知。",
            )),
            WriteSource::User,
        )
        .unwrap();
    let manifest = service.store().scan_manifest().unwrap();
    let line = consolidation_existing_line(&manifest.entries[0]);
    assert!(line.contains(&name), "{line}");
    assert!(line.contains(&description), "{line}");
}
