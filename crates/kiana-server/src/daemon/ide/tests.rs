use std::fs;
use std::path::{Path, PathBuf};

use hyper::StatusCode;
use serde_json::json;

use crate::event_feed::EventFeed;

#[cfg(target_os = "linux")]
use super::paths::Directory;
#[cfg(unix)]
use super::paths::{relative_path, resolve};
use super::{Ide, Route};

#[test]
fn cockpit_context_controls_validate_space_paths_and_memory_ids() {
    let directory = TempDir::new();
    fs::write(directory.path().join("source.rs"), "fn main() {}\n").unwrap();
    let other = TempDir::new();
    fs::write(other.path().join("source.rs"), "private\n").unwrap();
    let ide = Ide::new(directory.path()).unwrap();
    let feed = EventFeed::new();
    let post = |uri: &str, body: serde_json::Value| {
        let route = Route::from_request(&hyper::Method::POST, uri).unwrap();
        let body = kiana_json::js_object::stringify(&body);
        ide.dispatch(route, None, body.as_bytes(), &feed)
    };
    let space = format!("/api/v1/spaces/{}", ide.default_space_id());
    let change = format!("{space}/context/pin");
    assert_eq!(
        post(&change, json!({"path":"source.rs"})).unwrap()["pinned"],
        true
    );
    assert_eq!(
        post(&change, json!({"path":"source.rs", "pinned":false})).unwrap()["pinned"],
        false
    );
    assert_eq!(
        post(&change, json!({"path":"../source.rs"}))
            .unwrap_err()
            .status,
        StatusCode::FORBIDDEN
    );
    let exclude = format!("{space}/context/exclude-memory");
    assert_eq!(
        post(&exclude, json!({"memory_id":"outdated"})).unwrap()["excluded"],
        true
    );
    assert_eq!(
        post(&exclude, json!({"memory_id":"../../other"}))
            .unwrap_err()
            .status,
        StatusCode::BAD_REQUEST
    );
    let opened = post("/api/v1/spaces/open", json!({"path":other.path()})).unwrap();
    let other_pin = format!(
        "/api/v1/spaces/{}/context/pin",
        opened["space_id"].as_str().unwrap()
    );
    assert_eq!(
        post(&other_pin, json!({"path":"source.rs"}))
            .unwrap_err()
            .body["code"],
        "E_SPACE_SESSION_UNAVAILABLE"
    );
}

pub(super) struct TempDir(PathBuf);

impl TempDir {
    pub(super) fn new() -> Self {
        let path = std::env::temp_dir().join(format!("kiana-ide-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn write_uses_the_current_revision_and_publishes_only_successful_mutations() {
    let directory = TempDir::new();
    let path = directory.path().join("file name.rs");
    fs::write(&path, "fn old() {}\r\n").unwrap();
    let ide = Ide::new(directory.path()).unwrap();
    let feed = EventFeed::default();
    let route = |method: &hyper::Method| {
        Route::from_request(
            method,
            &format!("/api/v1/spaces/{}/file", ide.default_space_id()),
        )
        .unwrap()
    };
    let value = ide
        .dispatch(
            route(&hyper::Method::GET),
            Some("path=file+name.rs"),
            &[],
            &feed,
        )
        .unwrap();
    assert_eq!(value["language_id"], "rust");
    assert_eq!(value["eol"], "crlf");
    let write = |source: &str, expected| {
        let body = kiana_json::js_object::stringify(&json!({
            "content": source, "path": "file name.rs", "expected_etag": expected,
        }));
        ide.dispatch(route(&hyper::Method::PUT), None, body.as_bytes(), &feed)
    };
    let new = write("updated\n", value["etag"].clone()).unwrap();
    let stale = write("stale\n", value["etag"].clone()).unwrap_err();
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(
        stale.body,
        json!({
            "code": "E_ETAG_CONFLICT", "disk_content": "updated\n", "disk_etag": new["etag"],
        })
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "updated\n");
    let events = feed.latest_page(5).events;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event_type(), "workspace.fs_changed");
}

#[test]
fn rejects_parent_components_and_git_metadata() {
    let directory = TempDir::new();
    let ide = Ide::new(directory.path()).unwrap();
    for path in [
        "../outside",
        "/outside",
        "a/../../outside",
        "C:\\outside",
        ".git/config",
    ] {
        let error = ide
            .validate_anchor_path(ide.default_space_id(), path)
            .unwrap_err();
        assert_eq!(error.status, StatusCode::FORBIDDEN);
        assert_eq!(error.body["code"], "E_PATH_OUTSIDE_WORKSPACE");
    }
}

#[cfg(unix)]
#[test]
fn rejects_existing_and_dangling_symlinks_outside_the_root() {
    use std::os::unix::fs::symlink;

    let outside = TempDir::new();
    let directory = TempDir::new();
    symlink(outside.path(), directory.path().join("external")).unwrap();
    symlink(
        outside.path().join("missing"),
        directory.path().join("dangling"),
    )
    .unwrap();
    for path in ["external", "external/new_file", "dangling"] {
        let path = relative_path(path).unwrap();
        let error = resolve(directory.path(), &path, true).unwrap_err();
        assert_eq!(error.status, StatusCode::FORBIDDEN);
        assert_eq!(error.body["code"], "E_PATH_OUTSIDE_WORKSPACE");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn pinned_directory_does_not_follow_a_replacement_symlink() {
    use std::os::unix::fs::symlink;

    let outside = TempDir::new();
    let directory = TempDir::new();
    let child = directory.path().join("child");
    let renamed = directory.path().join("renamed");
    fs::create_dir(&child).unwrap();
    fs::write(child.join("contents"), "workspace").unwrap();
    fs::write(outside.path().join("contents"), "outside").unwrap();
    let anchored = Directory::pin(&child).unwrap();
    fs::rename(&child, &renamed).unwrap();
    symlink(outside.path(), &child).unwrap();
    assert_eq!(
        fs::read_to_string(anchored.path().join("contents")).unwrap(),
        "workspace"
    );
    assert!(matches!(Directory::pin(&child), Err(error) if error.status == StatusCode::FORBIDDEN));
}

#[test]
fn environment_endpoint_requires_trust_and_remembers_choices() {
    let directory = TempDir::new();
    let agent = TempDir::new();
    let bin = directory.path().join(".venv").join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("python"), b"fixture").unwrap();
    fs::write(
        directory.path().join(".venv").join("pyvenv.cfg"),
        "version = 3.12.1\n",
    )
    .unwrap();
    fs::write(directory.path().join(".nvmrc"), "18").unwrap();
    let ide = Ide::with_agent_dir(directory.path(), agent.path()).unwrap();
    let feed = EventFeed::default();
    let space = format!("/api/v1/spaces/{}", ide.default_space_id());
    let get = || {
        let route =
            Route::from_request(&hyper::Method::GET, &format!("{space}/environment")).unwrap();
        ide.dispatch(route, None, &[], &feed)
    };
    let post = |path: &str, body: serde_json::Value| {
        let route = Route::from_request(&hyper::Method::POST, &format!("{space}/{path}")).unwrap();
        let body = kiana_json::js_object::stringify(&body);
        ide.dispatch(route, None, body.as_bytes(), &feed)
    };
    let untrusted = get().unwrap();
    assert_eq!(untrusted["trusted"], false);
    assert_eq!(untrusted["summary"], json!([]));
    assert_eq!(untrusted["choices"], json!([]));
    assert_eq!(
        post(
            "environment/select",
            json!({"runtime":"python","choice":"venv:.venv"})
        )
        .unwrap_err()
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post("trust", json!({"trusted":true})).unwrap()["trusted"],
        true
    );
    let trusted = get().unwrap();
    assert_eq!(trusted["trusted"], true);
    assert!(
        trusted["choices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|choice| choice["id"] == "venv:.venv")
    );
    let selected = post(
        "environment/select",
        json!({"runtime":"python","choice":"venv:.venv"}),
    )
    .unwrap();
    assert!(
        selected["summary"]
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line.as_str().unwrap().contains(".venv"))
    );
    assert!(
        directory
            .path()
            .join(".kiana/project-environment.json")
            .is_file()
    );
    let missing = post(
        "environment/select",
        json!({"runtime":"python","choice":"venv:missing"}),
    )
    .unwrap_err();
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert_eq!(missing.body["code"], "E_INVALID_ENV_CHOICE");
}
