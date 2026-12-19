//! The desktop and browser share these trust and receipt boundaries.
use super::*;
use serde_json::json;

#[test]
fn a_local_hint_never_confers_a_new_binding_or_enters_the_desk() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let project = root.join("local-only-dir");
    fs::create_dir(&project).unwrap();
    link(root, &project, "photos").unwrap();
    let file = directory(root).join("project-paths.json");
    let index = fs::read(&file).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0);
    }
    assert_eq!(
        terminal_location(root, "photos").unwrap(),
        project.canonicalize().unwrap()
    );
    for view in [inspect(root).unwrap(), overview(root).unwrap()] {
        assert!(!kiana_json::stringify(&view).contains("local-only-dir"));
    }
    // Older profiles have just the opaque binding. Explicit re-link restores it.
    fs::remove_file(&file).unwrap();
    assert!(terminal_location(root, "photos").is_err());
    link(root, &project, "photos").unwrap();
    assert_eq!(fs::read(&file).unwrap(), index);
    let original = root.join("saved");
    fs::rename(&project, &original).unwrap();
    fs::create_dir(&project).unwrap();
    assert!(terminal_location(root, "photos").is_err());
    fs::remove_dir(&project).unwrap();
    fs::rename(original, &project).unwrap();
    unlink(root, &project, "photos").unwrap();
    assert!(terminal_location(root, "photos").is_err());
    assert!(!fs::read_to_string(file).unwrap().contains("local-only-dir"));
}

#[test]
fn a_rejected_review_key_never_replaces_the_users_contract() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    let card = DispatchCard::existing(root, &id, None).unwrap();
    let original = card.confirm(root, None, true).unwrap().review_key.unwrap();
    let stale = DispatchCard::existing(root, &id, None).unwrap();
    let batch = || review_batch(root, &[(&id, project.path())]).unwrap();
    assert_eq!(batch()[0].review_key, original);
    // Simulate another writer changing the reviewed contract before launch.
    update(root, |state| {
        state.tickets[0].objective = "Check something else".into();
        Ok(())
    })
    .unwrap();
    assert_ne!(batch()[0].review_key, original);
    assert!(stale.confirm(root, None, true).is_err());
    let row = &overview(root).unwrap()["tickets"][0];
    assert_eq!(row["activity"]["confirmRequested"], true);
    assert_eq!(row["state"], "queued");
}

#[test]
fn failure_acknowledgement_and_retry_never_rewrite_the_original_verdict() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    for state in [State::Running, State::Failed] {
        update(root, |data| {
            let t = &mut data.tickets[0];
            t.state = state;
            t.updated_at_ms += 1;
            Ok(())
        })
        .unwrap();
    }
    let original = projection::snapshot(root).unwrap().tickets[0].clone();
    let view = || inspect(root).unwrap()["tickets"][0]["activity"].clone();
    let activity = view();
    assert!(activity["startedAtMs"].is_number());
    assert_eq!(
        activity["reports"],
        json!([{"state":"failed","read":false,"atMs":original.updated_at_ms}])
    );
    assert_eq!(view(), activity);
    assert!(acknowledge(root, &id, "accepted").is_err());
    acknowledge(root, &id, "failed").unwrap();
    acknowledge(root, &id, "failed").unwrap();
    assert_eq!(view()["reports"][0]["read"], true);
    let card = DispatchCard::existing(root, &id, Some("Try again")).unwrap();
    assert_eq!(projection::snapshot(root).unwrap().tickets.len(), 1);
    let retry = card.confirm(root, None, false).unwrap();
    assert_ne!(retry.id, id);
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets[0], original);
    assert_eq!(state.tickets[1].state, State::Queued);
    assert_eq!(state.activity[&retry.id].parent.as_ref(), Some(&id));
}

#[test]
fn change_summary_counts_only_builtin_successes_without_private_arguments() {
    let evidence = |tool, host, status| {
        serde_json::from_value(json!({
            "seq":1,"tool":tool,"hostBuiltin":host,"status":status,"arguments":{"path":"private"},
            "argsSha256":"a","outputSha256":"b"
        }))
        .unwrap()
    };
    let summary = activity::Operations::from_evidence(&[
        evidence("write", true, "succeeded"),
        evidence("edit", false, "succeeded"),
        evidence("bash", true, "failed"),
        evidence("bash", true, "succeeded"),
    ]);
    assert_eq!(
        json!(summary),
        json!({"writes":1,"edits":0,"commands":1,"failed":1})
    );
    assert!(summary.valid(4));
    assert!(!summary.valid(2));
}
