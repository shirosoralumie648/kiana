use std::fs;

use super::super::tests::TempDir;
use super::*;

#[test]
fn replaces_all_files_after_preflight_and_undo_checks_every_revision() {
    let temp = TempDir::new();
    let root = temp.path();
    let space = Space::open(root).unwrap();
    let feed = EventFeed::default();
    fs::write(root.join("one.txt"), "old old\r\n").unwrap();
    fs::write(root.join("two.txt"), "old\n").unwrap();
    fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(root.join("ignored.txt"), "old\n").unwrap();

    let request = |dry_run: bool, two: &str| ReplaceRequest {
        q: "old".to_owned(),
        replacement: "new".to_owned(),
        files: None,
        expected_etags: if dry_run {
            BTreeMap::new()
        } else {
            BTreeMap::from([
                ("one.txt".to_owned(), files::etag(b"old old\r\n")),
                ("two.txt".to_owned(), files::etag(two.as_bytes())),
            ])
        },
        dry_run,
    };
    let dry_run = replace(&space, request(true, ""), &feed).unwrap();
    assert_eq!(dry_run["dry_run"], true);
    assert_eq!(dry_run["replacements"], 3);
    assert!(dry_run.get("undo_token").is_none());
    assert!(
        dry_run["files"][0]["patch"]
            .as_str()
            .unwrap()
            .contains("+new new")
    );

    let stale = replace(&space, request(false, "obsolete"), &feed).unwrap_err();
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.body["code"], "E_ETAG_CONFLICT");
    assert_eq!(stale.body["disk_content"], "old\n");
    assert_eq!(
        fs::read_to_string(root.join("one.txt")).unwrap(),
        "old old\r\n"
    );
    assert!(feed.latest_page(8).events.is_empty());

    let saved = replace(&space, request(false, "old\n"), &feed).unwrap();
    assert_eq!(saved["files"][0]["etag"], files::etag(b"new new\r\n"));
    assert_eq!(
        fs::read_to_string(root.join("one.txt")).unwrap(),
        "new new\r\n"
    );
    assert_eq!(fs::read_to_string(root.join("two.txt")).unwrap(), "new\n");
    assert_eq!(
        fs::read_to_string(root.join("ignored.txt")).unwrap(),
        "old\n"
    );
    let undo_request = || UndoRequest {
        undo_token: saved["undo_token"].as_str().unwrap().to_owned(),
    };

    fs::write(root.join("two.txt"), "unrelated edit\n").unwrap();
    let stale = undo(&space, undo_request(), &feed).unwrap_err();
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.body["disk_content"], "unrelated edit\n");
    assert_eq!(
        fs::read_to_string(root.join("one.txt")).unwrap(),
        "new new\r\n"
    );
    assert_eq!(feed.latest_page(8).events.len(), 2);

    fs::write(root.join("two.txt"), "new\n").unwrap();
    assert_eq!(undo(&space, undo_request(), &feed).unwrap()["ok"], true);
    assert_eq!(
        fs::read_to_string(root.join("one.txt")).unwrap(),
        "old old\r\n"
    );
    assert_eq!(fs::read_to_string(root.join("two.txt")).unwrap(), "old\n");
    assert_eq!(feed.latest_page(8).events.len(), 4);
    assert_eq!(
        undo(&space, undo_request(), &feed).unwrap_err().status,
        StatusCode::NOT_FOUND
    );
}

#[test]
fn replace_rejects_missing_etags_and_escaping_paths() {
    let temp = TempDir::new();
    let root = temp.path();
    let space = Space::open(root).unwrap();
    fs::write(root.join("file.txt"), "old\n").unwrap();
    let request = |path: &str| ReplaceRequest {
        q: "old".to_owned(),
        replacement: "new".to_owned(),
        files: Some(vec![path.to_owned()]),
        expected_etags: BTreeMap::new(),
        dry_run: false,
    };
    let feed = EventFeed::default();
    assert_eq!(
        replace(&space, request("file.txt"), &feed)
            .unwrap_err()
            .status,
        StatusCode::CONFLICT
    );
    let denied = replace(&space, request("../outside.txt"), &feed).unwrap_err();
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    assert_eq!(denied.body["code"], "E_PATH_OUTSIDE_WORKSPACE");
    assert_eq!(fs::read_to_string(root.join("file.txt")).unwrap(), "old\n");
}
