use std::fs;
use std::process::Command;

use serde_json::{Value, json};

use crate::event_feed::EventFeed;

use super::super::{Ide, Route, tests::TempDir};

struct Workspace {
    directory: TempDir,
    feed: EventFeed,
    ide: Ide,
}

impl Workspace {
    fn new() -> Self {
        let directory = TempDir::new();
        let ide = Ide::new(directory.path()).unwrap();
        Self {
            directory,
            ide,
            feed: EventFeed::new(),
        }
    }

    fn post(&self, route: &str, body: Value) -> Result<Value, super::IdeError> {
        let path = format!(
            "/api/v1/spaces/{}/review/{route}",
            self.ide.default_space_id()
        );
        let route = Route::from_request(&hyper::Method::POST, &path).unwrap();
        let body = kiana_json::js_object::stringify(&body);
        self.ide.dispatch(route, None, body.as_bytes(), &self.feed)
    }

    fn start(&self) -> String {
        self.post("start", json!({})).unwrap()["turn"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn put(&self, path: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.directory.path().join(path), bytes).unwrap();
    }

    fn bytes(&self, path: &str) -> Vec<u8> {
        fs::read(self.directory.path().join(path)).unwrap()
    }
}

#[test]
fn in_a_git_project_snapshot_reviews_root_nested_and_command_writes() {
    let w = Workspace::new();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(w.directory.path())
            .status()
            .unwrap();
        assert!(status.success());
    };
    git(&["init", "-q"]);
    w.put("note.txt", b"original\n");
    w.put("hidden.bin", [0, 5, 7]);
    w.put(".gitignore", b"ignored\n");
    git(&["add", "--", "."]);
    git(&[
        "-c",
        "user.name=Kiana Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "base",
    ]);
    w.put("note.txt", b"local edit\n");
    let turn = w.start();
    let cwd = w.directory.path();
    let nested = "outer/inner/new.ts";
    assert_eq!(
        w.ide
            .agent_path(w.ide.default_space_id(), nested, cwd.to_str().unwrap())
            .as_deref(),
        Some(nested)
    );
    fs::create_dir_all(cwd.join("outer/inner")).unwrap();
    w.put(nested, b"nested\n");
    w.put("flat.ts", b"root\n");
    w.put("ignored", b"do not report\n");
    w.put("note.txt", b"local edit\nmore\n");
    #[cfg(unix)]
    assert!(
        Command::new("cp")
            .args(["note.txt", "copied.txt"])
            .current_dir(cwd)
            .status()
            .unwrap()
            .success()
    );
    #[cfg(not(unix))]
    fs::copy(cwd.join("note.txt"), cwd.join("copied.txt")).unwrap();
    fs::rename(cwd.join("hidden.bin"), cwd.join("renamed.bin")).unwrap();
    let outcome = w.post("finish", json!({ "turn": turn })).unwrap();
    assert_eq!(outcome["preexisting"]["note.txt"], "modified");
    let files = outcome["files"].as_array().unwrap();
    assert_eq!(files.len(), 6);
    assert!(files.iter().any(|item| item["path"] == nested));
    assert!(files.iter().any(|item| item["path"] == "copied.txt"));
    assert!(files.iter().any(|item| item["path"] == "hidden.bin"
        && item["kind"] == "binary"
        && item["paired_path"] == "renamed.bin"));
    for item in files {
        let path = item["path"].as_str().unwrap();
        w.post(
            "restore",
            json!({ "turn": turn, "path": path, "action": "revert" }),
        )
        .unwrap();
    }
    assert_eq!(w.bytes("note.txt"), b"local edit\n");
    assert_eq!(w.bytes("hidden.bin"), vec![0, 5, 7]);
    assert!(!cwd.join("renamed.bin").exists());
    assert!(!cwd.join(nested).exists());
    assert!(!cwd.join("flat.ts").exists());
    assert!(!cwd.join("copied.txt").exists());
}

#[test]
fn staged_only_changes_are_visible_without_reverting_the_index() {
    let w = Workspace::new();
    let root = w.directory.path();
    let run = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(root)
                .status()
                .unwrap()
                .success()
        );
    };
    run(&["init", "-q"]);
    w.put("note.txt", b"before");
    run(&["add", "--", "note.txt"]);
    run(&[
        "-c",
        "user.name=Kiana Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "base",
    ]);
    w.put("note.txt", b"edited");
    let turn = w.start();
    run(&["add", "--", "note.txt"]);
    let done = w.post("finish", json!({"turn":turn})).unwrap();
    assert_eq!(done["files"][0]["path"], "note.txt");
    assert_eq!(done["files"][0]["status"], "source_control_only");
    assert_eq!(done["files"][0]["restorable"], false);
    assert!(
        w.post(
            "restore",
            json!({"turn":turn, "path":"note.txt", "action":"revert"})
        )
        .is_err()
    );
    assert_eq!(w.bytes("note.txt"), b"edited");
}

#[test]
fn without_git_hunk_revert_preserves_a_later_edit_and_undo_is_guarded() {
    let w = Workspace::new();
    let stable = "stable\n".repeat(8);
    let before = format!("before\n{stable}end\n");
    let after = format!("changed\n{stable}end\n");
    w.put("note.txt", &before);
    let turn = w.start();
    w.put("note.txt", &after);
    w.post("finish", json!({ "turn": turn })).unwrap();
    let later = format!("{after}user edit\n");
    w.put("note.txt", &later);
    assert!(
        w.post(
            "restore",
            json!({ "turn": turn, "path": "note.txt", "action": "revert" })
        )
        .is_err()
    );
    let preview = w
        .post("file", json!({ "turn": turn, "path": "note.txt" }))
        .unwrap();
    let hunk = &preview["hunks"][0]["hunk_id"];
    let act = w
        .post(
            "restore",
            json!({ "turn": turn, "path": "note.txt", "action": "revert", "hunk": hunk }),
        )
        .unwrap();
    assert_eq!(
        w.bytes("note.txt"),
        format!("{before}user edit\n").as_bytes()
    );
    w.post("restore", json!({ "undo": act["undo"], "action": "undo" }))
        .unwrap();
    assert_eq!(w.bytes("note.txt"), later.as_bytes());
}

#[test]
fn two_hundred_paths_are_listed_without_per_file_preview_requests() {
    let w = Workspace::new();
    let turn = w.start();
    for i in 0..200 {
        w.put(&format!("{i}.txt"), b"changed\n");
    }
    let timer = std::time::Instant::now();
    let outcome = w.post("finish", json!({ "turn": turn })).unwrap();
    eprintln!("200-file review prepared in {:?}", timer.elapsed());
    assert_eq!(outcome["files"].as_array().unwrap().len(), 200);
    assert_eq!(outcome["incomplete"], false);
}

#[cfg(unix)]
#[test]
fn replaced_parent_links_never_read_or_restore_an_outside_file() {
    use std::os::unix::fs::symlink;
    let w = Workspace::new();
    let outside = TempDir::new();
    let local = w.directory.path().join("sub");
    fs::create_dir(&local).unwrap();
    w.put("sub/note", "before");
    let turn = w.start();
    w.put("sub/note", "after");
    w.post("finish", json!({ "turn": turn })).unwrap();
    fs::rename(&local, w.directory.path().join("old")).unwrap();
    fs::write(outside.path().join("note"), "after").unwrap();
    symlink(outside.path(), &local).unwrap();
    assert!(
        w.post(
            "restore",
            json!({ "turn": turn, "path": "sub/note", "action": "revert" })
        )
        .is_err()
    );
    assert_eq!(fs::read(outside.path().join("note")).unwrap(), b"after");
}

#[test]
fn checkpoint_undo_validates_every_file_before_writing_and_restores_original_bytes() {
    use kiana_session::checkpoint::{RestoreUndoFile, RestoredFileRevision};
    let workspace = Workspace::new();
    workspace.put("one", b"rewound");
    workspace.put("two", b"user's newer edit");
    let after = b"rewound";
    let record = |path: &str| RestoreUndoFile {
        path: path.to_owned(),
        previous_bytes: Some(text_before(path)),
        previous_mode: None,
        installed: Some(RestoredFileRevision {
            size: after.len() as u64,
            sha256: kiana_session::subagent::result::sha256_hex(after),
            mode: None,
        }),
        retained_original: None,
    };
    let mut files = vec![record("one"), record("two")];
    let restore = |files: &mut Vec<_>| {
        workspace.ide.undo_checkpoint_files(
            workspace.ide.default_space_id(),
            files,
            &workspace.feed,
        )
    };
    assert!(restore(&mut files).is_err());
    assert_eq!(workspace.bytes("one"), after);
    assert_eq!(workspace.bytes("two"), b"user's newer edit");
    assert_eq!(files.len(), 2);
    workspace.put("two", after);
    restore(&mut files).unwrap();
    assert_eq!(workspace.bytes("one"), text_before("one"));
    assert_eq!(workspace.bytes("two"), text_before("two"));
    assert!(files.is_empty());
}

fn text_before(path: &str) -> Vec<u8> {
    format!("before rewind\0{path}").into_bytes()
}
