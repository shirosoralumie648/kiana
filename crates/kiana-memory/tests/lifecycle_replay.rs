//! End-to-end storage, retrieval and rendered prompt observations on fixed fake inputs.
//! No user directory, remote selector or model is accessed by this test.
use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryScope, MemoryService, MemoryStore, MemoryType,
    RecallConfig, RecallSession, ScopePaths, WriteBatch, WriteSource,
};
use serde_json::{Value, json};

fn service(root: &std::path::Path) -> MemoryService {
    let scope = ScopePaths::at_root(MemoryScope::Project, root);
    MemoryService::trusted(MemoryStore::open(scope, MemoryConfig::default()).unwrap())
}

fn apply(writer: &MemoryService, op: &Value) {
    let row = &op[1];
    let id = row["id"].as_str().unwrap();
    if op[0] == "forget" {
        writer
            .forget(
                id,
                "synthetic withdrawal",
                kiana_memory::now_millis(),
                WriteSource::User,
            )
            .unwrap();
        return;
    }
    assert_eq!(op[0], "put");
    let source = row["source"].as_str().unwrap();
    let mut draft = MemoryEntryDraft::new(
        id,
        row["fact"].as_str().unwrap(),
        MemoryType::User,
        format!(
            "{} = {}",
            row["fact"].as_str().unwrap(),
            row["value"].as_str().unwrap()
        ),
    );
    if let Some(parent) = source.strip_prefix("derived:") {
        draft.derived_from = vec![parent.into()];
    } else {
        draft.source_key = Some(source.into());
    }
    let batch = if writer
        .store()
        .list_entries()
        .unwrap()
        .iter()
        .any(|item| item.id == id)
    {
        WriteBatch::new().replace(id, draft)
    } else {
        WriteBatch::new().add(draft)
    };
    writer.apply(batch, WriteSource::User).unwrap();
}

fn read_back(store: &MemoryStore) -> Vec<Value> {
    let mut topics: Vec<_> = store
        .list_entries()
        .unwrap()
        .into_iter()
        .map(|row| {
            let (fact, value) = row.body.trim().split_once(" = ").unwrap();
            let source = row.source_key.unwrap_or_else(|| {
                assert_eq!(row.derived_from.len(), 1);
                format!("derived:{}", row.derived_from[0])
            });
            json!({"layer":store.paths().layer(),"id":row.id,"source":source,
               "fact":fact,"value":value,"version":row.revision})
        })
        .collect();
    topics.sort_by_key(|row| row["id"].as_str().unwrap().to_owned());
    topics
}

#[tokio::test]
async fn lifecycle_replay_from_reopened_storage() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../evals/fixtures/memory-lifecycle.json"
    ))
    .unwrap();
    let cases = fixture.as_array().unwrap();
    assert_eq!(cases.len(), 7);
    for case in cases {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("memory");
        let mut checkpoints = vec![];
        for (i, step) in case["writes"].as_array().unwrap().iter().enumerate() {
            apply(&service(&root), step);
            let actual = read_back(service(&root).store());
            let mut expected = case["checkpoints"][i].as_array().unwrap().clone();
            expected.sort_by_key(|row| row["id"].as_str().unwrap().to_owned());
            assert_eq!(actual, expected, "{} step {}", case["id"], i + 1);
            checkpoints.push(actual);
        }
        let noise = service(&dir.path().join("unrelated"));
        apply(
            &noise,
            &json!(["put", {"id":"synthetic-noise","source":"noise","fact":"colour","value":"purple"}]),
        );
        let question = case["question"].as_str().unwrap();
        let main = service(&root);
        let empty = service(&dir.path().join("empty"));
        for (condition, selected, query) in [
            ("correct", &main, question),
            ("empty", &empty, question),
            ("unrelated", &noise, "colour"),
        ] {
            let report = RecallSession::new()
                .recall(selected.store(), query, None, &RecallConfig::default())
                .await
                .unwrap();
            let mut receipt = json!(report.receipt());
            for item in receipt["recalled"].as_array_mut().unwrap() {
                item.as_object_mut().unwrap().remove("title");
            }
            let context = report.message.map(|msg| msg.content).unwrap_or_default();
            for topic in case["absent"].as_array().unwrap() {
                assert!(!context.contains(topic.as_str().unwrap()));
            }
            if condition == "correct" {
                for required in case["required"].as_array().unwrap() {
                    assert!(
                        context.contains(required["value"].as_str().unwrap()),
                        "{question}: {context}"
                    );
                }
            }
            if std::env::var_os("KIANA_TEST_EXPORT_MEMORY_FIXTURES").is_some() {
                let row = json!({"case":case["id"],"condition":condition,"checkpoints":checkpoints,
                    "stored":checkpoints.last().unwrap(),"receipt":receipt,"synthetic_context":context});
                println!("KIANA_LIFECYCLE {}", kiana_json::stringify_native(&row));
            }
        }
    }
}
