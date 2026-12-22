use super::*;

#[test]
fn revisions_are_atomic_scoped_and_recoverable() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let uid = WorkUid::new("history-work").unwrap();
    let mut note = HistoryNote {
        location: HistoryLocation {
            run_id: "first".into(),
            sequence: 2,
        },
        goals: vec!["export".into()],
        explanation: "failure while building".into(),
    };
    assert_eq!(persist(root, "owner", &uid, 0, note.clone()).unwrap(), 1);
    note.explanation = "failure downloading metadata".into();
    assert!(persist(root, "owner", &uid, 0, note.clone()).is_err());
    assert_eq!(persist(root, "owner", &uid, 1, note).unwrap(), 2);
    let saved = load_overlay(root, "owner", &uid).unwrap();
    assert_eq!(
        saved.notes(Some(1)).unwrap()[0].explanation,
        "failure while building"
    );
    assert_eq!(
        saved.notes(Some(2)).unwrap()[0].explanation,
        "failure downloading metadata"
    );
    assert!(
        load_overlay(root, "other", &uid)
            .unwrap()
            .notes(None)
            .unwrap()
            .is_empty()
    );
    assert!(
        load_overlay(root, "owner", &WorkUid::new("another-work").unwrap())
            .unwrap()
            .notes(None)
            .unwrap()
            .is_empty()
    );
}
