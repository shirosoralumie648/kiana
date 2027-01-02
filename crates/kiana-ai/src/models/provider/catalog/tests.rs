use super::*;
use serde_json::json;

fn model(id: &str, name: &str) -> Model {
    Model {
        id: id.into(),
        name: name.into(),
        provider: "fixture".into(),
        ..Model::default()
    }
}

#[test]
fn static_chat_selection_borrows_entries_and_returns_independent_models() {
    let chat = model("same", "chat");
    let catalog = Catalog::new(vec![
        AnyModel::Image(model("same", "image")),
        AnyModel::Chat(chat.clone()),
        AnyModel::Classifier(model("same", "classifier")),
    ]);
    let mut rows = catalog.baseline.iter();
    let borrowed = catalog.project(|entry| {
        Some(std::ptr::eq(
            entry,
            rows.next().expect("one visit per entry"),
        ))
    });
    assert_eq!(borrowed, [true; 3]);
    let mut copy = catalog.chat();
    assert_eq!(copy.as_slice(), std::slice::from_ref(&chat));
    copy[0].name.clear();
    assert_eq!(catalog.chat(), [chat]);
}

#[test]
fn replacements_keep_order_type_and_remote_metadata() {
    let image = AnyModel::Image(model("a", "image"));
    let tail = AnyModel::Chat(model("b", "tail"));
    let catalog = Catalog::new(vec![
        AnyModel::Chat(model("a", "first")),
        image.clone(),
        tail.clone(),
    ]);
    let last = AnyModel::Remote {
        model: model("a", "last"),
        json: json!({"id": "a", "future": {"unknown": true}}),
    };
    let extra = AnyModel::Chat(model("c", "extra"));
    let mut other_type = model("a", "classifier");
    other_type.model_type = Some(ModelType::Classifier);
    let classifier = AnyModel::Remote {
        model: other_type,
        json: json!({"id":"a","type":"classifier"}),
    };
    catalog.replace(vec![
        AnyModel::Chat(model("a", "interim")),
        extra.clone(),
        last.clone(),
        classifier.clone(),
    ]);
    assert_eq!(
        catalog.chat(),
        [model("a", "last"), model("b", "tail"), model("c", "extra")]
    );
    assert_eq!(catalog.all(), [last, image, tail, extra, classifier]);
    catalog.replace(Vec::new());
    assert_eq!(catalog.chat(), [model("a", "first"), model("b", "tail")]);
}

#[test]
fn refresh_replaces_only_the_first_matching_baseline_slot() {
    let catalog = Catalog::new(vec![
        AnyModel::Chat(model("a", "original")),
        AnyModel::Chat(model("a", "alias")),
    ]);
    catalog.replace(vec![AnyModel::Chat(model("a", "updated"))]);
    assert_eq!(catalog.chat(), [model("a", "updated"), model("a", "alias")]);
}

#[test]
fn publication_during_selection_takes_effect_on_the_next_read() {
    let catalog = Catalog::new(vec![AnyModel::Chat(model("a", "base"))]);
    catalog.replace(vec![AnyModel::Chat(model("b", "old"))]);
    let mut swapped = false;
    let first = catalog.project(|entry| {
        if !swapped {
            assert!(
                catalog.dynamic.try_lock().is_ok(),
                "selection holds the publication lock"
            );
            swapped = true;
            catalog.replace(vec![AnyModel::Chat(model("b", "new"))]);
        }
        Some(entry.model().name.clone())
    });
    assert_eq!(first, ["base", "old"]);
    assert_eq!(catalog.chat(), [model("a", "base"), model("b", "new")]);
}
