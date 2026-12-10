//! 验证配置 watcher 的防抖、内部写抑制、目录恢复与心跳。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, FixedOffset, SecondsFormat, Utc};
use kiana_config::settings::audit::audit_path;
use kiana_config::settings::layers::{ConfigLayerSource, ConfigLayers};
use kiana_config::settings::permissions::{local_settings_path, project_settings_path};
use kiana_config::settings::watch::{
    ConfigChange, DEBOUNCE_MS, DELETION_GRACE_MS, DebouncedEvent, Debouncer, HEARTBEAT_INTERVAL_MS,
    HeartbeatStatus, INTERNAL_WRITE_WINDOW_MS, InternalWrites, POLL_INTERVAL_MS, SettingsWatcher,
    WATCH_RETRY_MS, WatchKind, armed_internal_writes, heartbeat_path, inspect_heartbeat,
    write_heartbeat,
};
use kiana_config::settings::{
    ConfigPaths, FingerprintExpectation, SettingsManager, SettingsManagerCreateOptions,
    SettingsScope,
};
use kiana_json::{parse, stringify};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::task::JoinHandle;
use tokio::time::{Instant, advance, interval, sleep, timeout};
use tokio_util::sync::CancellationToken;

// 这些测试在 libtest 下共同观察进程级内部写注册表，需要串行执行。
static INTERNAL_WRITE_TEST_LOCK: Mutex<()> = Mutex::const_new(());

struct TestPaths {
    root: tempfile::TempDir,
    cwd: PathBuf,
    agent: PathBuf,
    config: ConfigPaths,
}

impl TestPaths {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("project");
        let agent = root.path().join("agent");
        fs::create_dir(&cwd).unwrap();
        fs::create_dir(&agent).unwrap();
        let config = ConfigPaths {
            system_dir: root.path().join("system"),
            managed_settings: root.path().join("managed.json"),
            enterprise_settings: root.path().join("enterprise.json"),
            user_settings: agent.join("settings.json"),
        };
        Self {
            root,
            cwd,
            agent,
            config,
        }
    }

    fn manager(&self) -> SettingsManager {
        SettingsManager::create_with_config_paths(
            self.cwd.to_str().unwrap(),
            self.agent.to_str().unwrap(),
            SettingsManagerCreateOptions {
                project_trusted: Some(true),
            },
            &self.config,
        )
    }

    fn start(&self) -> RunningWatcher {
        let watcher = SettingsWatcher::start(&self.cwd, &self.agent, &self.config);
        let cancel = CancellationToken::new();
        let (sink, changes) = mpsc::unbounded_channel();
        let task = tokio::spawn(watcher.run(sink, cancel.clone()));
        RunningWatcher {
            cancel,
            changes,
            task,
        }
    }
}

struct RunningWatcher {
    cancel: CancellationToken,
    changes: UnboundedReceiver<ConfigChange>,
    task: JoinHandle<()>,
}

impl RunningWatcher {
    async fn next_change(&mut self) -> ConfigChange {
        timeout(Duration::from_secs(2), self.changes.recv())
            .await
            .expect("watcher did not deliver a change within two seconds")
            .expect("watcher closed the change channel")
    }

    async fn assert_quiet(&mut self, duration: Duration) {
        let result = timeout(duration, self.changes.recv()).await;
        assert!(
            result.is_err(),
            "expected an open, idle watcher: {result:?}"
        );
    }

    async fn stop(self) {
        self.cancel.cancel();
        timeout(Duration::from_secs(1), self.task)
            .await
            .expect("watcher did not stop on cancellation")
            .expect("watcher task panicked");
    }
}

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn write_settings(path: &Path, value: Value) {
    fs::write(path, stringify(&value)).unwrap();
}

fn write_theme(path: &Path, theme: &str) {
    write_settings(path, json!({"settingsVersion": 1, "theme": theme}));
}

fn set_global_theme(manager: &SettingsManager, theme: &str) {
    let result = manager
        .set_value(
            SettingsScope::Global,
            "theme",
            json!(theme),
            &FingerprintExpectation::Any,
        )
        .unwrap();
    assert!(result.modified);
}

async fn assert_internal_write_suppressed(watcher: &mut RunningWatcher) {
    assert!(armed_internal_writes() > 0);
    timeout(Duration::from_secs(2), async {
        while armed_internal_writes() != 0 {
            tokio::select! {
                result = watcher.changes.recv() => {
                    panic!("internal write reached sink: {result:?}");
                }
                () = sleep(ms(10)) => {}
            }
        }
    })
    .await
    .expect("watcher did not consume the internal write marker");
    watcher.assert_quiet(ms(2 * DEBOUNCE_MS)).await;
}

fn assert_change(change: &ConfigChange, path: &Path, scope: ConfigLayerSource, kind: WatchKind) {
    assert_eq!(change.kind, kind);
    assert_eq!(change.file, std::path::absolute(path).unwrap());
    assert_eq!(change.scope, scope);
}

#[tokio::test(start_paused = true)]
async fn debounces_burst_into_single_change() {
    let mut debouncer = Debouncer::new();
    let path = PathBuf::from("settings.json");
    let start = Instant::now();
    for offset in [0, 50, 100, 150, 200] {
        advance(start + ms(offset) - Instant::now()).await;
        debouncer.on_change(Instant::now(), path.clone());
    }
    assert_eq!(debouncer.pending_len(), 1);
    advance(ms(249)).await;
    assert!(debouncer.poll(Instant::now()).is_empty());
    advance(ms(1)).await;
    assert_eq!(
        debouncer.poll(Instant::now()),
        [DebouncedEvent {
            path: path.clone(),
            kind: WatchKind::Modify,
        }]
    );
    advance(ms(1)).await;
    assert!(debouncer.poll(Instant::now()).is_empty());

    debouncer.on_change(Instant::now(), path.clone());
    advance(ms(50)).await;
    debouncer.on_change(Instant::now(), PathBuf::from("settings.local.json"));
    advance(ms(200)).await;
    assert_eq!(
        debouncer.poll(Instant::now()),
        [DebouncedEvent {
            path,
            kind: WatchKind::Modify,
        }]
    );
    assert_eq!(debouncer.pending_len(), 1);
}

#[tokio::test(start_paused = true)]
async fn duplicate_removals_keep_the_original_deadline() {
    let mut debouncer = Debouncer::new();
    let first = PathBuf::from("a/settings.json");
    let second = PathBuf::from("b/settings.json");
    debouncer.on_change(Instant::now(), first.clone());
    advance(ms(10)).await;
    debouncer.on_remove(Instant::now(), second.clone());
    debouncer.on_remove(Instant::now(), first.clone());
    advance(ms(DEBOUNCE_MS)).await;
    debouncer.on_remove(Instant::now(), first.clone());
    assert!(debouncer.poll(Instant::now()).is_empty());
    advance(ms(DELETION_GRACE_MS - DEBOUNCE_MS)).await;
    assert_eq!(
        debouncer.poll(Instant::now()),
        [
            DebouncedEvent {
                path: first,
                kind: WatchKind::Remove,
            },
            DebouncedEvent {
                path: second,
                kind: WatchKind::Remove,
            },
        ]
    );
    assert_eq!(debouncer.pending_len(), 0);
}

#[tokio::test(start_paused = true)]
async fn internal_write_markers_expire_and_are_consumed_once() {
    let paths = TestPaths::new();
    let file = &paths.config.user_settings;
    write_theme(file, "dark");
    let writes = InternalWrites::new();
    writes.mark(file);
    advance(ms(INTERNAL_WRITE_WINDOW_MS)).await;
    assert!(writes.consume(file));
    assert!(!writes.consume(file));
    assert_eq!(writes.armed_len(), 0);

    writes.mark(file);
    advance(ms(INTERNAL_WRITE_WINDOW_MS + 1)).await;
    assert!(!writes.consume(file));
    assert_eq!(writes.armed_len(), 0);

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let alias = paths.agent.join("alias.json");
        symlink(file, &alias).unwrap();
        writes.mark(&alias);
        assert!(writes.consume(file));
        assert!(!writes.consume(&alias));
        writes.mark(file);
        assert!(writes.consume(&alias));
        assert!(!writes.consume(file));
    }
}

#[tokio::test]
async fn emits_change_with_file_scope_keys_fingerprint() {
    let paths = TestPaths::new();
    let file = project_settings_path(&paths.cwd);
    fs::create_dir(file.parent().unwrap()).unwrap();
    write_theme(&file, "dark");
    let mut watcher = paths.start();

    let written_at = Instant::now();
    write_theme(&file, "light");
    let change = watcher.next_change().await;
    let elapsed = written_at.elapsed();
    // 设计窗口是 250 ms 加上最多一个 25 ms 轮询周期；精确截止时间由暂停时钟的用例单独验证。
    assert!(elapsed >= ms(DEBOUNCE_MS - POLL_INTERVAL_MS), "{elapsed:?}");
    assert!(elapsed <= Duration::from_secs(1), "{elapsed:?}");
    assert_change(
        &change,
        &file,
        ConfigLayerSource::Project,
        WatchKind::Modify,
    );
    assert_eq!(change.keys, ["theme"]);
    let fingerprint = change.fingerprint.as_deref().unwrap();
    assert!(fingerprint.starts_with("sha256:"));
    assert_eq!(fingerprint.len(), 71);

    let value = change.to_json();
    assert_eq!(value["kind"], "modify");
    assert_eq!(value["file"], file.to_string_lossy().as_ref());
    assert_eq!(value["scope"], "project");
    assert_eq!(value["keys"], json!(["theme"]));
    assert_eq!(value["fingerprint"], fingerprint);
    assert_eq!(
        value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["kind", "file", "scope", "keys", "fingerprint"]
    );
    let line = change.to_line();
    assert_eq!(line, stringify(&value));
    assert_eq!(line, stringify(&parse(&line).unwrap()));
    watcher.assert_quiet(ms(2 * DEBOUNCE_MS)).await;
    watcher.stop().await;
}

#[tokio::test]
async fn malformed_reload_clears_the_baseline_until_repaired() {
    let paths = TestPaths::new();
    let file = project_settings_path(&paths.cwd);
    fs::create_dir(file.parent().unwrap()).unwrap();
    write_theme(&file, "dark");
    write_settings(
        &paths.config.user_settings,
        json!({"settingsVersion": 1, "hideThinkingBlock": true}),
    );
    let (layers, errors) = ConfigLayers::with_paths(&paths.cwd, &paths.config);
    assert!(errors.is_empty(), "{errors:?}");
    let merged = layers.resolve().unwrap();
    let mut keys: Vec<_> = merged
        .value()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    keys.sort_unstable();
    assert!(keys.iter().any(|key| key == "theme"));
    assert!(keys.iter().any(|key| key == "hideThinkingBlock"));
    let mut watcher = paths.start();

    fs::write(&file, b"{").unwrap();
    let broken = watcher.next_change().await;
    assert_change(
        &broken,
        &file,
        ConfigLayerSource::Project,
        WatchKind::Modify,
    );
    assert_eq!(broken.keys, keys);
    assert_eq!(broken.fingerprint, None);
    assert_eq!(broken.to_json()["fingerprint"], Value::Null);

    write_theme(&file, "dark");
    let repaired = watcher.next_change().await;
    assert_change(
        &repaired,
        &file,
        ConfigLayerSource::Project,
        WatchKind::Modify,
    );
    assert_eq!(repaired.keys, keys);
    assert_eq!(repaired.fingerprint.as_deref(), Some(merged.fingerprint()));
    watcher.stop().await;
}

#[tokio::test]
async fn suppresses_internal_write_within_window() {
    let _guard = INTERNAL_WRITE_TEST_LOCK.lock().await;
    let paths = TestPaths::new();
    let file = &paths.config.user_settings;
    write_theme(file, "dark");
    let manager = paths.manager();
    let mut watcher = paths.start();

    set_global_theme(&manager, "light");
    assert_internal_write_suppressed(&mut watcher).await;
    watcher.stop().await;
}

#[tokio::test]
async fn external_change_after_suppressed_event_emits() {
    let _guard = INTERNAL_WRITE_TEST_LOCK.lock().await;
    let paths = TestPaths::new();
    let file = &paths.config.user_settings;
    write_theme(file, "dark");
    let manager = paths.manager();
    let mut watcher = paths.start();

    let internal_write_at = Instant::now();
    set_global_theme(&manager, "light");
    assert_internal_write_suppressed(&mut watcher).await;
    for theme in ["blue", "green"] {
        assert!(internal_write_at.elapsed() < ms(INTERNAL_WRITE_WINDOW_MS));
        write_theme(file, theme);
        let change = watcher.next_change().await;
        assert_change(&change, file, ConfigLayerSource::User, WatchKind::Modify);
        assert_eq!(change.keys, ["theme"]);
    }
    watcher.assert_quiet(ms(2 * DEBOUNCE_MS)).await;
    watcher.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_global_settings_matches_internal_mark() {
    use std::os::unix::fs::symlink;

    let _guard = INTERNAL_WRITE_TEST_LOCK.lock().await;
    let paths = TestPaths::new();
    let target = paths.root.path().join("real/settings.json");
    fs::create_dir(target.parent().unwrap()).unwrap();
    write_theme(&target, "dark");
    let file = &paths.config.user_settings;
    symlink(&target, file).unwrap();
    let manager = paths.manager();
    let mut watcher = paths.start();

    set_global_theme(&manager, "light");
    assert_internal_write_suppressed(&mut watcher).await;
    assert!(fs::symlink_metadata(file).unwrap().is_symlink());
    let content = fs::read_to_string(&target).unwrap();
    assert_eq!(parse(&content).unwrap()["theme"], "light");

    write_theme(&target, "blue");
    let change = watcher.next_change().await;
    assert_change(&change, file, ConfigLayerSource::User, WatchKind::Modify);
    assert_eq!(change.keys, ["theme"]);
    watcher.assert_quiet(ms(2 * DEBOUNCE_MS)).await;
    watcher.stop().await;
}

#[tokio::test]
async fn deletion_within_grace_is_coalesced_with_recreate() {
    let paths = TestPaths::new();
    let file = local_settings_path(&paths.cwd);
    fs::create_dir(file.parent().unwrap()).unwrap();
    write_theme(&file, "dark");
    let mut watcher = paths.start();

    fs::remove_file(&file).unwrap();
    watcher.assert_quiet(ms(500)).await;
    write_settings(
        &file,
        json!({"settingsVersion": 1, "theme": "light", "hideThinkingBlock": true}),
    );
    let change = watcher.next_change().await;
    assert_change(&change, &file, ConfigLayerSource::Local, WatchKind::Modify);
    assert_eq!(change.keys, ["hideThinkingBlock", "theme"]);
    watcher.assert_quiet(ms(DELETION_GRACE_MS)).await;
    watcher.stop().await;
}

#[tokio::test]
async fn deletion_after_grace_emits_removal_change() {
    let paths = TestPaths::new();
    let project = project_settings_path(&paths.cwd);
    let file = local_settings_path(&paths.cwd);
    fs::create_dir(file.parent().unwrap()).unwrap();
    write_theme(&project, "dark");
    write_settings(
        &file,
        json!({"settingsVersion": 1, "theme": "light", "hideThinkingBlock": true}),
    );
    let mut watcher = paths.start();

    let removed_at = Instant::now();
    fs::remove_file(&file).unwrap();
    let change = watcher.next_change().await;
    let elapsed = removed_at.elapsed();
    assert!(elapsed >= ms(DELETION_GRACE_MS - 100), "{elapsed:?}");
    assert!(elapsed <= ms(DELETION_GRACE_MS + 500), "{elapsed:?}");
    assert_change(&change, &file, ConfigLayerSource::Local, WatchKind::Remove);
    assert_eq!(change.keys, ["hideThinkingBlock", "theme"]);

    let (layers, errors) = ConfigLayers::with_paths(&paths.cwd, &paths.config);
    assert!(errors.is_empty(), "{errors:?}");
    let merged = layers.resolve().unwrap();
    assert_eq!(change.fingerprint.as_deref(), Some(merged.fingerprint()));
    watcher.assert_quiet(ms(2 * DEBOUNCE_MS)).await;
    watcher.stop().await;
}

async fn receive_after_repeated_writes(watcher: &mut RunningWatcher, file: &Path) -> ConfigChange {
    timeout(Duration::from_secs(6), async {
        let mut writes = interval(ms(DEBOUNCE_MS));
        // 跨过一个重试周期再写一次，然后让防抖窗口到期。
        for n in 0..=(WATCH_RETRY_MS / DEBOUNCE_MS + 1) {
            tokio::select! {
                change = watcher.changes.recv() => return change.expect("watcher stopped"),
                _ = writes.tick() => write_theme(file, if n % 2 == 0 { "dark" } else { "light" }),
            }
        }
        watcher.changes.recv().await.expect("watcher stopped")
    })
    .await
    .expect("watcher did not recover within six seconds")
}

#[tokio::test]
async fn missing_directory_is_retried_without_panic() {
    let paths = TestPaths::new();
    let file = project_settings_path(&paths.cwd);
    let directory = file.parent().unwrap();
    assert!(!directory.exists());
    let mut watcher = paths.start();
    watcher.assert_quiet(ms(WATCH_RETRY_MS + 500)).await;

    fs::create_dir(directory).unwrap();
    let change = receive_after_repeated_writes(&mut watcher, &file).await;
    assert_change(
        &change,
        &file,
        ConfigLayerSource::Project,
        WatchKind::Modify,
    );
    watcher.stop().await;
}

#[tokio::test]
async fn recreates_watch_after_directory_returns() {
    let paths = TestPaths::new();
    let file = project_settings_path(&paths.cwd);
    let directory = file.parent().unwrap();
    fs::create_dir(directory).unwrap();
    let mut watcher = paths.start();

    // 预先分配替换目录，保证重建后的目录标识不同。
    let replacement = paths.root.path().join("replacement");
    fs::create_dir(&replacement).unwrap();
    fs::remove_dir(directory).unwrap();
    #[cfg(not(unix))]
    watcher.assert_quiet(ms(WATCH_RETRY_MS + 500)).await;
    fs::rename(replacement, directory).unwrap();
    let change = receive_after_repeated_writes(&mut watcher, &file).await;
    assert_change(
        &change,
        &file,
        ConfigLayerSource::Project,
        WatchKind::Modify,
    );
    watcher.stop().await;
}

fn timestamp(value: &Value) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(value.as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn heartbeat_is_fresh_while_idle() {
    let paths = TestPaths::new();
    let file = heartbeat_path(&paths.agent);
    let mut watcher = paths.start();

    let line = fs::read_to_string(&file).unwrap();
    let initial = parse(&line).unwrap();
    assert_eq!(line, stringify(&initial));
    assert_eq!(
        initial
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["version", "pid", "startedAt", "lastEventAt"]
    );
    assert_eq!(initial["version"], 1);
    assert_eq!(initial["pid"], std::process::id());
    let started_at = timestamp(&initial["startedAt"]);
    let initial_event_at = timestamp(&initial["lastEventAt"]);
    assert_eq!(
        inspect_heartbeat(&paths.agent).status,
        HeartbeatStatus::Running
    );

    watcher.assert_quiet(ms(HEARTBEAT_INTERVAL_MS + 500)).await;
    let refreshed = parse(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(timestamp(&refreshed["startedAt"]), started_at);
    assert!(
        timestamp(&refreshed["lastEventAt"]) - initial_event_at >= chrono::TimeDelta::seconds(4)
    );
    assert_eq!(
        inspect_heartbeat(&paths.agent).status,
        HeartbeatStatus::Running
    );
    watcher.stop().await;

    let expired =
        (Utc::now() - chrono::TimeDelta::seconds(60)).to_rfc3339_opts(SecondsFormat::Millis, true);
    write_heartbeat(
        &paths.agent,
        initial["startedAt"].as_str().unwrap(),
        &expired,
    )
    .unwrap();
    assert_eq!(
        inspect_heartbeat(&paths.agent).status,
        HeartbeatStatus::Stale
    );

    fs::write(&file, b"{broken").unwrap();
    assert_eq!(
        inspect_heartbeat(&paths.agent).status,
        HeartbeatStatus::Malformed
    );
    fs::remove_file(&file).unwrap();
    assert_eq!(
        inspect_heartbeat(&paths.agent).status,
        HeartbeatStatus::Unavailable
    );
    assert!(!file.exists());
    fs::create_dir(&file).unwrap();
    assert_eq!(
        inspect_heartbeat(&paths.agent).status,
        HeartbeatStatus::Malformed
    );
    assert!(file.is_dir());
}

#[cfg(unix)]
#[test]
fn heartbeat_atomically_replaces_existing_file_with_mode_0600() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    use kiana_config::logging::timestamp_now;

    let paths = TestPaths::new();
    let file = heartbeat_path(&paths.agent);
    let now = timestamp_now();
    write_heartbeat(&paths.agent, &now, &now).unwrap();
    let original = fs::File::open(&file).unwrap();
    let metadata = original.metadata().unwrap();
    assert_eq!(metadata.mode() & 0o7777, 0o600);

    original
        .set_permissions(fs::Permissions::from_mode(0o644))
        .unwrap();
    write_heartbeat(&paths.agent, &now, &now).unwrap();
    let replaced = fs::metadata(&file).unwrap();
    assert_ne!(replaced.ino(), metadata.ino());
    assert_eq!(replaced.mode() & 0o7777, 0o600);
}

#[cfg(unix)]
#[test]
fn heartbeat_for_exited_pid_is_stale() {
    use std::process::{Command, Stdio};

    use kiana_config::logging::timestamp_now;

    let paths = TestPaths::new();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    assert!(child.wait().unwrap().success());
    let now = timestamp_now();
    write_heartbeat(&paths.agent, &now, &now).unwrap();
    let file = heartbeat_path(&paths.agent);
    let mut heartbeat = parse(&fs::read_to_string(&file).unwrap()).unwrap();
    heartbeat["pid"] = json!(pid);
    write_settings(&file, heartbeat);
    let inspection = inspect_heartbeat(&paths.agent);
    assert_eq!(inspection.status, HeartbeatStatus::Stale);
    assert!(inspection.detail.contains(&pid.to_string()));
}

#[test]
fn watch_source_reports_file_backend_paths() {
    let paths = TestPaths::new();
    let manager = paths.manager();
    let source = manager
        .watch_source()
        .expect("file backend exposes a watch source");
    assert_eq!(source.cwd, paths.cwd);
    assert_eq!(source.agent_dir, paths.agent);
    assert_eq!(source.paths, paths.config);
    assert_eq!(manager.agent_dir(), paths.agent);
    assert!(
        SettingsManager::in_memory(Default::default())
            .watch_source()
            .is_none()
    );
}

#[tokio::test]
async fn apply_external_change_skips_untrusted_project() {
    let paths = TestPaths::new();
    let manager = paths.manager();
    manager.set_project_trusted(false);
    let file = project_settings_path(&paths.cwd);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    write_settings(&file, json!({ "theme": "dark" }));
    let change = ConfigChange {
        kind: WatchKind::Modify,
        file,
        scope: ConfigLayerSource::Project,
        keys: vec!["theme".into()],
        fingerprint: None,
    };

    let outcome = manager.apply_external_change(&change).await;
    let reason = "project settings changed but the project is not trusted";
    assert!(!outcome.applied);
    assert_eq!(outcome.block_reason.as_deref(), Some(reason));
    assert!(outcome.audit_warning.is_none());

    let entries = fs::read_to_string(audit_path(&paths.agent)).unwrap();
    let entries: Vec<Value> = entries
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let entry = entries.last().unwrap();
    assert_eq!(entry["action"], "skipped");
    assert_eq!(entry["result"], "skipped");
    assert_eq!(entry["actor"], "session");
    assert_eq!(entry["scope"], "project");
    assert_eq!(entry["detail"]["reason"], reason);
}

#[tokio::test]
async fn apply_external_change_applies_user_change() {
    let paths = TestPaths::new();
    let manager = paths.manager();
    write_theme(&paths.config.user_settings, "dark");
    let change = ConfigChange {
        kind: WatchKind::Modify,
        file: paths.config.user_settings.clone(),
        scope: ConfigLayerSource::User,
        keys: vec!["theme".into()],
        fingerprint: None,
    };

    let outcome = manager.apply_external_change(&change).await;
    assert!(outcome.applied);
    assert!(outcome.block_reason.is_none());
    assert!(outcome.audit_warning.is_none());
    assert_eq!(manager.get_theme().as_deref(), Some("dark"));
}
