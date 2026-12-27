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

#[test]
fn rules_endpoint_lists_effective_rules_and_saves_a_rule_file() {
    let directory = TempDir::new();
    let agent = TempDir::new();
    fs::create_dir_all(directory.path().join(".kiana/rules")).unwrap();
    fs::create_dir_all(directory.path().join(".claude/rules")).unwrap();
    fs::create_dir_all(agent.path().join("rules")).unwrap();
    let migrations_text = "---\npaths:\n  - \"migrations/**\"\n---\nuse reversible migrations";
    fs::write(
        directory.path().join(".kiana/rules/migrations.md"),
        migrations_text,
    )
    .unwrap();
    fs::write(
        directory.path().join(".claude/rules/frontend.md"),
        "---\npaths: \"src/**/*.ts\"\n---\nfrontend rule",
    )
    .unwrap();
    fs::write(
        agent.path().join("rules/global.md"),
        "---\npaths: \"**/*.rs\"\n---\nglobal rule",
    )
    .unwrap();

    let ide = Ide::with_agent_dir(directory.path(), agent.path()).unwrap();
    let feed = EventFeed::default();
    let space = format!("/api/v1/spaces/{}", ide.default_space_id());
    let get = || {
        let route = Route::from_request(&hyper::Method::GET, &format!("{space}/rules")).unwrap();
        ide.dispatch(route, None, &[], &feed)
    };
    let post = |path: &str, body: serde_json::Value| {
        let route = Route::from_request(&hyper::Method::POST, &format!("{space}/{path}")).unwrap();
        let body = kiana_json::js_object::stringify(&body);
        ide.dispatch(route, None, body.as_bytes(), &feed)
    };
    post("trust", json!({"trusted": true})).unwrap();

    let listed = get().unwrap();
    let rules = listed["rules"].as_array().unwrap();
    let find = |suffix: &str| {
        rules
            .iter()
            .find(|rule| rule["path"].as_str().unwrap().ends_with(suffix))
            .unwrap_or_else(|| panic!("missing rule {suffix}"))
    };
    let migrations = find(".kiana/rules/migrations.md");
    assert_eq!(migrations["origin"], "project");
    assert_eq!(migrations["patterns"], json!(["migrations/**"]));
    assert_eq!(migrations["eager"], false);
    assert_eq!(migrations["bytes"], migrations_text.len());
    let claude = find(".claude/rules/frontend.md");
    assert_eq!(claude["origin"], "claude");
    assert_eq!(claude["patterns"], json!(["src/**/*.ts"]));
    let global = find("rules/global.md");
    assert_eq!(global["origin"], "global");
    assert_eq!(global["patterns"], json!(["**/*.rs"]));
    assert_eq!(listed["diagnostics"], json!([]));

    let saved = post(
        "rules",
        json!({
            "name": "naming",
            "content": "use descriptive names",
            "paths": ["src/**/*.ts", "src/**/*.tsx"],
        }),
    )
    .unwrap();
    assert_eq!(saved["path"], ".kiana/rules/naming.md");
    let naming_text =
        "---\npaths:\n  - \"src/**/*.ts\"\n  - \"src/**/*.tsx\"\n---\nuse descriptive names";
    assert_eq!(
        fs::read_to_string(directory.path().join(".kiana/rules/naming.md")).unwrap(),
        naming_text
    );
    let listed = get().unwrap();
    let naming = listed["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rule| {
            rule["path"]
                .as_str()
                .unwrap()
                .ends_with(".kiana/rules/naming.md")
        })
        .unwrap();
    assert_eq!(naming["origin"], "project");
    assert_eq!(naming["patterns"], json!(["src/**/*.ts", "src/**/*.tsx"]));
    assert_eq!(naming["eager"], false);
    assert_eq!(naming["bytes"], naming_text.len());

    let saved = post(
        "rules",
        json!({"name": "always", "content": "always applies", "paths": []}),
    )
    .unwrap();
    assert_eq!(saved["path"], ".kiana/rules/always.md");
    assert_eq!(
        fs::read_to_string(directory.path().join(".kiana/rules/always.md")).unwrap(),
        "always applies"
    );
    let listed = get().unwrap();
    let always = listed["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rule| {
            rule["path"]
                .as_str()
                .unwrap()
                .ends_with(".kiana/rules/always.md")
        })
        .unwrap();
    assert_eq!(always["eager"], true);
    assert_eq!(always["patterns"], json!([]));

    let conflict = post(
        "rules",
        json!({"name": "naming", "content": "changed", "paths": []}),
    )
    .unwrap_err();
    assert_eq!(conflict.status, StatusCode::CONFLICT);
    assert_eq!(conflict.body["code"], "E_RULE_EXISTS");
    assert_eq!(
        fs::read_to_string(directory.path().join(".kiana/rules/naming.md")).unwrap(),
        naming_text
    );

    for name in ["../escape", "a/b", "/absolute", ".."] {
        let invalid =
            post("rules", json!({"name": name, "content": "x", "paths": []})).unwrap_err();
        assert_eq!(invalid.status, StatusCode::BAD_REQUEST, "{name}");
        assert_eq!(invalid.body["code"], "E_INVALID_RULE_NAME", "{name}");
    }
    let bad_glob = post(
        "rules",
        json!({"name": "bad-glob", "content": "x", "paths": ["src/**", "["]}),
    )
    .unwrap_err();
    assert_eq!(bad_glob.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_glob.body["code"], "E_INVALID_RULE_PATH");
    assert!(
        bad_glob.body["message"]
            .as_str()
            .unwrap()
            .contains("position 2"),
        "{}",
        bad_glob.body
    );
    assert!(!directory.path().join(".kiana/rules/bad-glob.md").exists());
}

#[test]
fn rules_endpoint_requires_trust_and_untrusted_lists_only_global_rules() {
    let directory = TempDir::new();
    let agent = TempDir::new();
    fs::create_dir_all(directory.path().join(".kiana/rules")).unwrap();
    fs::create_dir_all(agent.path().join("rules")).unwrap();
    fs::write(
        directory.path().join(".kiana/rules/project.md"),
        "---\npaths: \"**/*.rs\"\n---\nproject rule",
    )
    .unwrap();
    fs::write(directory.path().join("AGENTS.md"), "project instructions").unwrap();
    fs::write(
        agent.path().join("rules/global.md"),
        "---\npaths: \"**/*.rs\"\n---\nglobal rule",
    )
    .unwrap();

    let ide = Ide::with_agent_dir(directory.path(), agent.path()).unwrap();
    let feed = EventFeed::default();
    let space = format!("/api/v1/spaces/{}", ide.default_space_id());
    let get = || {
        let route = Route::from_request(&hyper::Method::GET, &format!("{space}/rules")).unwrap();
        ide.dispatch(route, None, &[], &feed)
    };
    let post = |path: &str, body: serde_json::Value| {
        let route = Route::from_request(&hyper::Method::POST, &format!("{space}/{path}")).unwrap();
        let body = kiana_json::js_object::stringify(&body);
        ide.dispatch(route, None, body.as_bytes(), &feed)
    };

    let listed = get().unwrap();
    let rules = listed["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 1, "{listed}");
    assert!(
        rules[0]["path"]
            .as_str()
            .unwrap()
            .ends_with("rules/global.md")
    );
    assert_eq!(rules[0]["origin"], "global");
    assert!(
        listed["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| {
                diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .starts_with("Project rules skipped because the project is not trusted: ")
            })
    );

    let denied = post(
        "rules",
        json!({"name": "new-rule", "content": "x", "paths": []}),
    )
    .unwrap_err();
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    assert_eq!(denied.body["code"], "E_WORKSPACE_UNTRUSTED");
    assert!(!directory.path().join(".kiana/rules/new-rule.md").exists());

    post("trust", json!({"trusted": true})).unwrap();
    let listed = get().unwrap();
    assert!(listed["rules"].as_array().unwrap().iter().any(|rule| {
        rule["path"]
            .as_str()
            .unwrap()
            .ends_with(".kiana/rules/project.md")
    }));
    post(
        "rules",
        json!({"name": "new-rule", "content": "x", "paths": []}),
    )
    .unwrap();
    assert!(directory.path().join(".kiana/rules/new-rule.md").is_file());
}

#[test]
fn rules_endpoint_reports_invalid_rule_path_diagnostics_with_file_and_line() {
    let directory = TempDir::new();
    let agent = TempDir::new();
    fs::create_dir_all(directory.path().join(".kiana/rules")).unwrap();
    let bad_text =
        "---\npaths:\n  - \"migrations/**\"\n  - \"[\"\n---\nstill loads for valid patterns";
    let bad = directory.path().join(".kiana/rules/bad-pattern.md");
    fs::write(&bad, bad_text).unwrap();

    let ide = Ide::with_agent_dir(directory.path(), agent.path()).unwrap();
    let feed = EventFeed::default();
    let space = format!("/api/v1/spaces/{}", ide.default_space_id());
    let post = |path: &str, body: serde_json::Value| {
        let route = Route::from_request(&hyper::Method::POST, &format!("{space}/{path}")).unwrap();
        let body = kiana_json::js_object::stringify(&body);
        ide.dispatch(route, None, body.as_bytes(), &feed)
    };
    post("trust", json!({"trusted": true})).unwrap();

    let route = Route::from_request(&hyper::Method::GET, &format!("{space}/rules")).unwrap();
    let listed = ide.dispatch(route, None, &[], &feed).unwrap();
    let diagnostic = listed["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| {
            diagnostic["message"]
                .as_str()
                .unwrap()
                .starts_with("Invalid rule path pattern \"[\" in ")
        })
        .expect("invalid rule path diagnostic");
    assert!(
        diagnostic["file"]
            .as_str()
            .unwrap()
            .replace('\\', "/")
            .ends_with(".kiana/rules/bad-pattern.md")
    );
    assert_eq!(diagnostic["line"], 4);

    let rule = listed["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rule| {
            rule["path"]
                .as_str()
                .unwrap()
                .ends_with(".kiana/rules/bad-pattern.md")
        })
        .expect("rule with a valid pattern is still listed");
    assert_eq!(rule["patterns"], json!(["migrations/**", "["]));
}
