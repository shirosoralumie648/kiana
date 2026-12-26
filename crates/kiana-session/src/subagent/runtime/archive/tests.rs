use super::*;
use kiana_ai::types::UserContentBlock;
use kiana_core::artifact_store::ArtifactStore;
use kiana_tools::definition::archive::{OutputArchive, scope_id};
use serde_json::json;

fn transcript(cwd: &str, child: &str, sidechain: &str) -> SubagentTranscript {
    let link = SubagentLink::new("parent-session", child, sidechain, "worker", 1);
    SubagentTranscript::create_in_memory(cwd, link).unwrap()
}

async fn read_uri(pool: &ToolPool, uri: &str) -> Result<String, String> {
    let result = pool
        .get("read")
        .expect("read is allowed")
        .execute
        .execute(
            "read-call",
            json!({"path":uri,"offset":1,"limit":20}),
            None,
            None,
        )
        .await
        .map_err(|error| error.to_string())?;
    if result.is_error == Some(true) {
        return Err("read tool returned an error".into());
    }
    match result.content.as_slice() {
        [UserContentBlock::Text(text)] => Ok(text.text.clone()),
        _ => Err("unexpected read output".into()),
    }
}

#[tokio::test]
async fn binding_respects_read_permissions_and_separates_worker_archives() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().to_str().unwrap();
    let store = Arc::new(ArtifactStore::new(temp.path(), "parent-session").unwrap());
    let parent_archive = OutputArchive::new(
        store,
        scope_id("parent-session", cwd, Some(1), Some("parent-work")),
        100,
    );
    let parent_uri = parent_archive
        .snapshot("parent", "parent private output", true)
        .unwrap();
    let read = kiana_tools::index::create_read_tool(cwd.to_owned(), None);
    let original_pool = ToolPool::new([read]);
    let child_a = transcript(cwd, "worker-a", "side-a");
    let child_b = transcript(cwd, "worker-b", "side-b");

    // Exercise the same ToolPool filter used by runtime before bind.
    let denied =
        ToolPermissionSet::from_ids(std::iter::empty::<crate::subagent::CanonicalToolId>());
    let filtered = original_pool.filter(&denied, &[]);
    assert!(filtered.get("read").is_none());
    let mut disabled = SubagentParentContext::new("parent-session", cwd, original_pool.clone());
    disabled.archive = Some(parent_archive.clone());
    let disabled_pool = bind(&mut disabled, filtered, &child_a);
    assert!(disabled_pool.get("read").is_none());
    assert!(disabled_pool.get_checked("read", &denied, &[]).is_err());
    assert!(disabled.archive.is_none());

    let mut a = SubagentParentContext::new("parent-session", cwd, original_pool.clone());
    a.archive = Some(parent_archive.clone());
    let pool_a = bind(&mut a, original_pool.clone(), &child_a);
    let a_archive = a.archive.as_ref().expect("worker archive bound");
    let a_uri = a_archive
        .snapshot("worker-a", "worker A private output", true)
        .unwrap();

    let mut b = SubagentParentContext::new("parent-session", cwd, original_pool.clone());
    b.archive = Some(parent_archive.clone());
    let pool_b = bind(&mut b, original_pool, &child_b);
    let b_archive = b.archive.as_ref().expect("worker archive bound");
    let b_uri = b_archive
        .snapshot("worker-b", "worker B private output", true)
        .unwrap();
    assert_ne!(a_uri, b_uri);
    assert_ne!(a_uri, parent_uri);

    assert!(
        read_uri(&pool_a, &a_uri)
            .await
            .unwrap()
            .contains("worker A private output")
    );
    assert!(
        read_uri(&pool_b, &b_uri)
            .await
            .unwrap()
            .contains("worker B private output")
    );
    assert!(read_uri(&pool_a, &b_uri).await.is_err());
    assert!(read_uri(&pool_b, &a_uri).await.is_err());
    assert!(read_uri(&pool_a, &parent_uri).await.is_err());
    assert!(read_uri(&pool_b, &parent_uri).await.is_err());
    assert!(parent_archive.page(&a_uri, 1, 20, 4096).is_err());
    assert!(parent_archive.page(&b_uri, 1, 20, 4096).is_err());
    assert!(
        parent_archive
            .page(&parent_uri, 1, 20, 4096)
            .unwrap()
            .text
            .contains("parent private output")
    );
}
