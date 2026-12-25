//! WP17 S2 本机 MCP 作用域的读写兼容性回归测试。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;

use kiana_config::auth::lock::acquire_lock_sync_with_retry;
use kiana_config::models::registry::ModelRegistry;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_core::mcp_servers::validate_mcp_server_config;
use kiana_ext_api::events::{
    ExtensionEvent, ExtensionEventKind, ExtensionHandler, SessionEvent, SessionStartEvent,
    SessionStartEventType, SessionStartReason,
};
use kiana_extensions::builtins::mcp::cli::{McpCommandOptions, run_mcp_command};
use kiana_extensions::builtins::mcp::config::{
    LoadMcpConfigOptions, LoadedMcpConfig, McpServerConfig, McpServerScope, add_mcp_server_config,
    load_mcp_config, remove_local_server, upsert_local_server,
};
use kiana_extensions::builtins::mcp::index::{McpExtensionOptions, create_mcp_extension};
use kiana_extensions::{loader, runner::ExtensionRunner};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};

use crate::mcp_extension_support;

struct Project {
    _root: tempfile::TempDir,
    agent_dir: PathBuf,
    cwd: PathBuf,
}

impl Project {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let agent_dir = root.path().join("agent");
        let cwd = root.path().join("project");
        fs::create_dir(&agent_dir).unwrap();
        fs::create_dir_all(cwd.join(".kiana")).unwrap();
        Self {
            _root: root,
            agent_dir,
            cwd,
        }
    }

    fn global(&self) -> PathBuf {
        self.agent_dir.join("mcp.json")
    }

    fn shared(&self) -> PathBuf {
        self.cwd.join(".kiana/mcp.json")
    }

    fn local(&self) -> PathBuf {
        self.agent_dir.join("mcp.local.json")
    }

    fn key(&self) -> String {
        self.cwd
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
            .to_string()
    }

    fn load(&self, project_trusted: bool) -> LoadedMcpConfig {
        self.load_at(&self.cwd, project_trusted)
    }

    fn load_at(&self, cwd: &Path, project_trusted: bool) -> LoadedMcpConfig {
        load_mcp_config(LoadMcpConfigOptions {
            agent_dir: self.agent_dir.clone(),
            cwd: cwd.to_path_buf(),
            project_trusted,
        })
    }

    fn upsert(&self, name: &str, config: &McpServerConfig) -> bool {
        upsert_local_server(&self.agent_dir, &self.cwd, name, config).unwrap()
    }
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, kiana_json::stringify(value)).unwrap();
}

fn read_json(path: &Path) -> Value {
    kiana_json::js_parse::parse(&fs::read_to_string(path).unwrap()).unwrap()
}

fn command() -> McpServerConfig {
    validate_mcp_server_config("test", &json!({"command": "echo"})).unwrap()
}

fn names(loaded: &LoadedMcpConfig) -> Vec<&str> {
    loaded
        .servers
        .iter()
        .map(|entry| entry.name.as_str())
        .collect()
}

fn temp_files(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .contains(".tmp.")
        })
        .collect()
}

#[allow(clippy::arc_with_non_send_sync)] // 扩展的注册与事件处理器都在 LocalSet 上运行。
async fn assert_session_loads(project: &Project, expected: &LoadedMcpConfig) {
    let loaded = Arc::new(Mutex::new(None));
    let session_config = loaded.clone();
    let agent_dir = project.agent_dir.clone();
    let factory = create_mcp_extension(McpExtensionOptions {
        load_config: Some(Arc::new(move |context| {
            let config = load_mcp_config(LoadMcpConfigOptions {
                agent_dir: agent_dir.clone(),
                cwd: context.cwd().to_path_buf(),
                project_trusted: context.is_project_trusted(),
            });
            *session_config.lock().unwrap() = Some(config.clone());
            config
        })),
        ..Default::default()
    });
    let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        auth_path: Some(project.agent_dir.join("auth.json").to_str().unwrap().into()),
        models_path: ModelsPathOption::Disabled,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let api = Arc::new(mcp_extension_support::FakeExtensionApi::new());
            factory(api.clone()).await;
            let Some(ExtensionHandler::Standard(start)) =
                api.handler(ExtensionEventKind::SessionStart)
            else {
                panic!("MCP session start handler was not registered");
            };
            let runner = ExtensionRunner::new(
                Vec::new(),
                loader::create_extension_runtime(),
                project.cwd.clone(),
                Arc::new(
                    SessionManager::in_memory(project.cwd.to_str().unwrap(), None, None).unwrap(),
                ),
                Arc::new(ModelRegistry::new(Arc::new(model_runtime))),
            );
            let event = ExtensionEvent::Session(SessionEvent::Start(SessionStartEvent {
                event_type: SessionStartEventType::SessionStart,
                reason: SessionStartReason::Startup,
                previous_session_file: None,
            }));
            assert!(
                start(event, runner.create_context())
                    .await
                    .unwrap()
                    .is_none()
            );
        })
        .await;
    assert_eq!(loaded.lock().unwrap().as_ref(), Some(expected));
}

#[test]
fn local_scope_loads_and_merges() {
    let project = Project::new();
    write_json(
        &project.global(),
        &json!({"mcpServers": {"a": {"command": "a"}}}),
    );
    write_json(
        &project.shared(),
        &json!({"mcpServers": {"b": {"command": "b"}}}),
    );
    write_json(
        &project.local(),
        &json!({project.key(): {"mcpServers": {
            "c": {"url": "https://local.example/mcp", "headers": {"Authorization": "Bearer local"},
                  "oauth": {"clientId": "local-id", "clientSecret": "local-secret"}}
        }}}),
    );
    let before = fs::read(project.local()).unwrap();
    let mtime = fs::metadata(project.local()).unwrap().modified().unwrap();

    let loaded = project.load(true);
    assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
    assert_eq!(
        loaded
            .servers
            .iter()
            .map(|entry| { (entry.name.as_str(), entry.scope, Path::new(&entry.source)) })
            .collect::<Vec<_>>(),
        [
            (
                "a",
                Some(McpServerScope::Global),
                project.global().as_path()
            ),
            (
                "b",
                Some(McpServerScope::Project),
                project.shared().as_path()
            ),
            ("c", Some(McpServerScope::Local), project.local().as_path()),
        ]
    );
    let entry = serde_json::to_value(&loaded.servers[2]).unwrap();
    assert_eq!(entry["scope"], "local");
    assert_eq!(entry["config"]["headers"]["Authorization"], "Bearer local");
    assert_eq!(entry["config"]["oauth"]["clientSecret"], "local-secret");
    assert_eq!(fs::read(project.local()).unwrap(), before);
    assert_eq!(
        fs::metadata(project.local()).unwrap().modified().unwrap(),
        mtime
    );

    #[cfg(unix)]
    {
        let alias = project._root.path().join("project-link");
        std::os::unix::fs::symlink(&project.cwd, &alias).unwrap();
        assert_eq!(names(&project.load_at(&alias, true)), ["a", "b", "c"]);
    }
}

#[test]
fn local_scope_replaces_the_whole_entry() {
    let project = Project::new();
    write_json(
        &project.global(),
        &json!({"mcpServers": {
            "a": {"url": "https://global.example/mcp", "headers": {"Authorization": "global"}, "enabled": false}
        }}),
    );
    let local_entry = json!({"command": "node", "args": ["srv.mjs"], "env": {"TOKEN": "local"}});
    write_json(
        &project.local(),
        &json!({project.key(): {"mcpServers": {"a": local_entry}}}),
    );
    let loaded = project.load(true);
    assert!(loaded.errors.is_empty());
    assert_eq!(names(&loaded), ["a"]);
    let entry = &loaded.servers[0];
    assert_eq!(entry.scope, Some(McpServerScope::Local));
    assert_eq!(Path::new(&entry.source), project.local());
    assert_eq!(
        entry.override_.as_deref().map(Path::new),
        Some(project.global().as_path())
    );
    assert!(matches!(entry.config, McpServerConfig::Stdio(_)));
    assert_eq!(serde_json::to_value(&entry.config).unwrap(), local_entry);

    write_json(
        &project.shared(),
        &json!({"mcpServers": {"a": {"command": "project"}}}),
    );
    let loaded = project.load(true);
    assert_eq!(
        loaded.servers[0].override_.as_deref().map(Path::new),
        Some(project.shared().as_path())
    );
}

#[test]
fn local_scope_ignores_other_projects_and_untrusted_project_layer() {
    let project = Project::new();
    write_json(
        &project.global(),
        &json!({"mcpServers": {"global": {"command": "echo"}}}),
    );
    write_json(
        &project.shared(),
        &json!({"mcpServers": {"shared": {"command": "echo"}}}),
    );
    write_json(
        &project.local(),
        &json!({
            project.key(): {"mcpServers": {"local": {"command": "echo"}}},
            "/other/proj": {"mcpServers": {"leak": {"command": "x", "oauth": {"clientSecret": "s"}}, "broken": 42}},
            "/another/proj": false
        }),
    );
    let loaded = project.load(false);
    assert!(loaded.errors.is_empty());
    assert_eq!(names(&loaded), ["global", "local"]);
    assert_eq!(loaded.project_config, None);
}

#[test]
fn local_scope_file_is_private_and_written_atomically() {
    let project = Project::new();
    let local = project.local();
    let config = command();
    assert!(!project.upsert("docs", &config));
    assert_eq!(
        read_json(&local)[project.key()]["mcpServers"],
        json!({"docs": {"command": "echo"}})
    );
    assert!(temp_files(&project.agent_dir).is_empty());
    assert!(fs::read(&local).unwrap().ends_with(b"}\n"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&local), 0o600);
        fs::set_permissions(&local, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(mode(&local), 0o644);
        let old_file = fs::File::open(&local).unwrap();
        let old_metadata = old_file.metadata().unwrap();

        let stale = project.agent_dir.join("mcp.local.json.tmp.999.123");
        fs::write(&stale, b"{interrupted").unwrap();
        let loaded = project.load(true);
        assert!(loaded.errors.is_empty());
        assert_eq!(names(&loaded), ["docs"]);
        assert!(!project.upsert("added", &config));
        assert_eq!(mode(&local), 0o600);
        assert_ne!(fs::metadata(&local).unwrap().ino(), old_metadata.ino());
        assert_eq!(
            read_json(&local)[project.key()]["mcpServers"],
            json!({
                "docs": {"command": "echo"}, "added": {"command": "echo"}
            })
        );
        assert_eq!(temp_files(&project.agent_dir), std::slice::from_ref(&stale));
        assert_eq!(fs::read(stale).unwrap(), b"{interrupted");

        let shared = project.shared();
        assert!(!add_mcp_server_config(&shared, "docs", &config).unwrap());
        assert_eq!(mode(&shared), 0o644);
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(add_mcp_server_config(&shared, "docs", &config).unwrap());
        assert_eq!(mode(&shared), 0o640);

        let global = project.global();
        assert!(!add_mcp_server_config(&global, "docs", &config).unwrap());
        assert_eq!(mode(&global), 0o600);
        fs::set_permissions(&global, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(add_mcp_server_config(&global, "docs", &config).unwrap());
        assert_eq!(mode(&global), 0o640);

        let target = project.agent_dir.join("target.json");
        fs::rename(&local, &target).unwrap();
        let before = fs::read(&target).unwrap();
        symlink(&target, &local).unwrap();
        let error =
            upsert_local_server(&project.agent_dir, &project.cwd, "rejected", &config).unwrap_err();
        assert!(error.to_string().contains("symbolic link"));
        assert!(remove_local_server(&project.agent_dir, &project.cwd, "docs").is_err());
        assert!(fs::symlink_metadata(&local).unwrap().is_symlink());
        assert_eq!(fs::read(target).unwrap(), before);

        fs::remove_file(&shared).unwrap();
        symlink(project.agent_dir.join("missing.json"), &shared).unwrap();
        assert!(add_mcp_server_config(&shared, "rejected", &config).is_err());
        assert!(fs::symlink_metadata(&shared).unwrap().is_symlink());
        assert!(!project.agent_dir.join("missing.json").exists());
    }
}

#[test]
fn local_scope_preserves_other_projects() {
    let project = Project::new();
    let local = project.local();
    let other = json!({"mcpServers": {"x": {"command": "y", "env": {"TOKEN": "abc"}}}});
    write_json(
        &local,
        &json!({
            "/other": other,
            "metadata": ["keep", 1, false],
            project.key(): {"extra": {"enabled": true}, "mcpServers": {"keep": {"command": "echo"}}}
        }),
    );
    let original = read_json(&local);
    assert!(!project.upsert("docs", &command()));
    assert!(project.upsert("docs", &command()));
    let after_upsert = read_json(&local);
    assert_eq!(after_upsert["/other"], original["/other"]);
    assert_eq!(after_upsert["metadata"], original["metadata"]);
    assert_eq!(
        after_upsert[project.key()]["extra"],
        original[project.key()]["extra"]
    );
    assert!(remove_local_server(&project.agent_dir, &project.cwd, "docs").unwrap());
    let after_remove = fs::read_to_string(&local).unwrap();
    assert!(after_remove.contains("\"TOKEN\": \"abc\""));
    assert_eq!(read_json(&local), original);
    assert!(!remove_local_server(&project.agent_dir, &project.cwd, "docs").unwrap());
    assert_eq!(fs::read_to_string(&local).unwrap(), after_remove);

    let unresolved = project.cwd.join("missing/../not-created/");
    upsert_local_server(&project.agent_dir, &unresolved, "lexical", &command()).unwrap();
    let normalized = project.cwd.join("not-created");
    assert_eq!(
        read_json(&local)[normalized.to_str().unwrap()]["mcpServers"],
        json!({
            "lexical": {"command": "echo"}
        })
    );
    assert_eq!(names(&project.load_at(&unresolved, false)), ["lexical"]);
    assert_eq!(names(&project.load_at(&normalized, false)), ["lexical"]);
}

#[test]
fn local_scope_corrupt_file_is_reported_without_echoing_content() {
    let project = Project::new();
    write_json(
        &project.global(),
        &json!({"mcpServers": {"global": {"command": "echo"}}}),
    );
    write_json(
        &project.shared(),
        &json!({"mcpServers": {"shared": {"command": "echo"}}}),
    );
    let local = project.local();
    let invalid = br#"{"clientSecret": "do-not-echo-this", }"#;
    fs::write(&local, invalid).unwrap();
    let loaded = project.load(true);
    assert_eq!(names(&loaded), ["global", "shared"]);
    assert_eq!(
        loaded.errors,
        [format!("{}: invalid JSON", local.display())]
    );
    let error =
        upsert_local_server(&project.agent_dir, &project.cwd, "new", &command()).unwrap_err();
    assert_eq!(error.to_string(), loaded.errors[0]);
    assert_eq!(fs::read(&local).unwrap(), invalid);

    write_json(
        &local,
        &json!({project.key(): {"mcpServers": {
            "do-not-echo-this": {"url": "https://local.example/mcp", "oauth": {"clientSecret": []}},
            "valid": {"command": "echo"}
        }}}),
    );
    let loaded = project.load(true);
    assert_eq!(names(&loaded), ["global", "shared", "valid"]);
    assert_eq!(loaded.errors.len(), 1);
    assert!(loaded.errors[0].contains(local.to_str().unwrap()));
    assert!(!loaded.errors[0].contains("clientSecret"));
    assert!(!loaded.errors[0].contains("do-not-echo-this"));
}

#[test]
fn local_scope_concurrent_adds_do_not_lose_entries() {
    const WRITERS: usize = 10;
    let project = Project::new();
    write_json(&project.local(), &json!({}));
    let barrier = Barrier::new(WRITERS);

    thread::scope(|scope| {
        for index in 0..WRITERS {
            let project = &project;
            let barrier = &barrier;
            scope.spawn(move || {
                let name = format!("server-{index}");
                let config = command();
                barrier.wait();
                assert!(!project.upsert(&name, &config));
            });
        }
    });

    let written = read_json(&project.local());
    let servers = written[project.key()]["mcpServers"].as_object().unwrap();
    assert_eq!(servers.len(), WRITERS);
    for index in 0..WRITERS {
        assert_eq!(
            servers[&format!("server-{index}")],
            json!({"command": "echo"})
        );
    }
    let loaded = project.load(true);
    assert!(loaded.errors.is_empty());
    assert_eq!(loaded.servers.len(), WRITERS);
    assert!(temp_files(&project.agent_dir).is_empty());
}

#[test]
fn local_scope_lock_contention_fails_without_corruption() {
    let project = Project::new();
    assert!(!project.upsert("old", &command()));
    let local = project.local();
    let before = fs::read(&local).unwrap();
    let lock = acquire_lock_sync_with_retry(&local).unwrap();
    let error = thread::scope(|scope| {
        scope
            .spawn(|| upsert_local_server(&project.agent_dir, &project.cwd, "blocked", &command()))
            .join()
            .unwrap()
            .unwrap_err()
    });
    assert!(
        error
            .to_string()
            .contains("could not acquire MCP config lock")
    );
    assert!(error.to_string().contains(local.to_str().unwrap()));
    assert_eq!(fs::read(&local).unwrap(), before);
    assert!(temp_files(&project.agent_dir).is_empty());
    drop(lock);
    assert!(!project.upsert("unblocked", &command()));
}

#[tokio::test]
async fn legacy_two_scope_config_is_unchanged() {
    let project = Project::new();
    let settings = project.agent_dir.join("settings.json");
    let settings_before = b"{\n  \"theme\": \"dark\"\n}\n";
    fs::write(&settings, settings_before).unwrap();
    write_json(
        &project.global(),
        &json!({"mcpServers": {
            "a": {"command": "echo", "env": {"KEEP": "global"}}
        }}),
    );
    write_json(
        &project.shared(),
        &json!({"mcpServers": {
            "a": {"enabled": false}, "b": {"command": "echo", "enabled": false}
        }}),
    );

    let loaded = project.load(true);
    let mcp_config_legacy_compat = json!({
        "servers": [
            {"name": "a", "scope": "global", "source": project.global(), "override": project.shared(),
             "config": {"command": "echo", "env": {"KEEP": "global"}, "enabled": false}},
            {"name": "b", "scope": "project", "source": project.shared(),
             "config": {"command": "echo", "enabled": false}}
        ],
        "projectConfig": project.shared(),
        "errors": []
    });
    assert_eq!(
        serde_json::to_value(&loaded).unwrap(),
        mcp_config_legacy_compat
    );

    ProjectTrustStore::new(project.agent_dir.to_str().unwrap())
        .set(project.cwd.to_str().unwrap(), Some(true))
        .unwrap();
    let output = Arc::new(Mutex::new(Vec::new()));
    let sink = output.clone();
    let log: Arc<dyn Fn(&str) + Send + Sync> =
        Arc::new(move |line| sink.lock().unwrap().push(line.to_string()));
    let status = run_mcp_command(
        vec!["list".into()],
        McpCommandOptions {
            cwd: project.cwd.clone(),
            agent_dir: project.agent_dir.clone(),
            credentials: None,
            open_url: None,
            log: Some(log.clone()),
            error: Some(log),
        },
    )
    .await;
    assert_eq!(status, 0);
    let listing = output.lock().unwrap().join("\n");
    assert_eq!(
        listing,
        format!(
            "a: disabled (codemode, global)\n  echo\n  env: {{\"KEEP\":\"global\"}}\n  project override: {}\nb: disabled (codemode, project)\n  echo",
            project.shared().display()
        )
    );
    assert_session_loads(&project, &loaded).await;
    assert!(!project.local().exists());
    assert_eq!(fs::read(settings).unwrap(), settings_before);
}

#[tokio::test]
async fn rollback_deleting_local_file_restores_two_scope_behavior() {
    let project = Project::new();
    let approval = project.cwd.join(".kiana/settings.local.json");
    write_json(
        &approval,
        &json!({"permissions": {"enabledMcpjsonServers": ["shared"]}}),
    );
    let approval_before = fs::read(&approval).unwrap();
    let disabled = json!({"command": "echo", "enabled": false});
    write_json(
        &project.global(),
        &json!({"mcpServers": {"global": disabled}}),
    );
    write_json(
        &project.shared(),
        &json!({"mcpServers": {"shared": disabled}}),
    );
    let legacy = project.load(true);
    assert!(legacy.errors.is_empty());
    assert_eq!(names(&legacy), ["global", "shared"]);
    let config = validate_mcp_server_config("test", &disabled).unwrap();
    assert!(!project.upsert("global", &config));
    assert!(!project.upsert("local", &config));
    let local = project.local();
    let saved = fs::read(&local).unwrap();
    let with_local = project.load(true);
    assert!(with_local.errors.is_empty());
    assert_eq!(names(&with_local), ["global", "shared", "local"]);
    assert_eq!(with_local.servers[0].scope, Some(McpServerScope::Local));
    assert_session_loads(&project, &with_local).await;

    fs::remove_file(&local).unwrap();
    assert_eq!(project.load(true), legacy);
    assert_session_loads(&project, &legacy).await;
    assert!(!local.exists());

    fs::write(&local, saved).unwrap();
    assert_eq!(project.load(true), with_local);
    assert_session_loads(&project, &with_local).await;
    assert_eq!(fs::read(&approval).unwrap(), approval_before);
}
