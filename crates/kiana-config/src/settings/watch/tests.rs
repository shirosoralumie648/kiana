#![cfg(test)]

use super::*;
use crate::settings::permissions::project_settings_path;

#[test]
fn internal_replacement_clears_pending_events_and_preserves_external_edits() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let path = dir.join("settings.json");
    let paths = ConfigPaths {
        system_dir: dir.join("system"),
        managed_settings: dir.join("managed.json"),
        enterprise_settings: dir.join("enterprise.json"),
        user_settings: path.clone(),
    };
    let dark = br#"{"settingsVersion":1,"theme":"dark"}"#;
    let light = br#"{"settingsVersion":1,"theme":"light"}"#;
    fs::write(&path, dark).unwrap();
    let project = project_settings_path(dir);
    fs::create_dir(project.parent().unwrap()).unwrap();
    fs::write(&project, br#"{"settingsVersion":1}"#).unwrap();
    let mut watcher = SettingsWatcher::start(dir, dir, &paths);
    let raw = |kind| RawEvent {
        dir: fs::canonicalize(dir).unwrap(),
        filename: Some("settings.json".into()),
        kind,
    };
    let writes = global_internal_writes();

    let mark = writes.mark_contents(&path, light);
    watcher.on_raw_event(raw(WatchEventType::Change));
    assert_eq!(watcher.debouncer.pending_len(), 1);

    let replacement = dir.join("replacement");
    fs::write(&replacement, light).unwrap();
    fs::rename(replacement, &path).unwrap();
    watcher.on_raw_event(raw(WatchEventType::Rename));
    watcher.on_raw_event(raw(WatchEventType::Change));
    assert!(!writes.discard(mark));
    assert_eq!(watcher.debouncer.pending_len(), 0);

    fs::write(&path, dark).unwrap();
    watcher.on_raw_event(raw(WatchEventType::Change));
    let [event] = watcher
        .debouncer
        .poll(Instant::now() + Duration::from_millis(DEBOUNCE_MS))
        .try_into()
        .unwrap();
    let change = watcher.reload(event);
    assert_eq!(change.kind, WatchKind::Modify);
    assert_eq!(change.keys, ["theme"]);
    assert_eq!(
        change.fingerprint.as_deref(),
        Some(load_merged(dir, &paths).unwrap().fingerprint())
    );

    fs::write(
        &project,
        br#"{"settingsVersion":1,"hideThinkingBlock":true}"#,
    )
    .unwrap();
    watcher.on_raw_event(RawEvent {
        dir: fs::canonicalize(project.parent().unwrap()).unwrap(),
        filename: project
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        kind: WatchEventType::Change,
    });
    write_settings_atomic(&path, light).unwrap();
    watcher.on_raw_event(raw(WatchEventType::Rename));
    let [event] = watcher
        .debouncer
        .poll(Instant::now() + Duration::from_millis(DEBOUNCE_MS))
        .try_into()
        .unwrap();
    let change = watcher.reload(event);
    assert_eq!(change.file, project);
    assert!(change.keys.iter().any(|key| key == "hideThinkingBlock"));

    let mark = writes.mark_contents(&path, dark);
    fs::write(&path, br#"{"settingsVersion":1,"theme":"blue"}"#).unwrap();
    watcher.on_raw_event(raw(WatchEventType::Change));
    assert!(writes.discard(mark));
    assert_eq!(watcher.debouncer.pending_len(), 1);
}

fn isolated_watcher(dir: &Path) -> SettingsWatcher {
    let paths = ConfigPaths {
        system_dir: dir.join("system"),
        managed_settings: dir.join("managed.json"),
        enterprise_settings: dir.join("enterprise.json"),
        user_settings: dir.join("settings.json"),
    };
    let mut watcher = SettingsWatcher::start(dir, dir, &paths);
    // Inject events directly so the test never depends on platform notification timing.
    watcher.handles.clear();
    (watcher.raw_tx, watcher.raw_rx) = mpsc::channel(watcher.raw_rx.max_capacity());
    watcher
}

#[tokio::test(start_paused = true)]
async fn idle_watcher_sleeps_until_a_real_deadline_or_receiver_close() {
    use std::task::{Context, Wake, Waker};

    #[derive(Default)]
    struct WakeFlag(AtomicBool);
    impl Wake for WakeFlag {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::Release);
        }
    }

    let root = tempfile::tempdir().unwrap();
    let watcher = isolated_watcher(root.path());
    let (sink, receiver) = mpsc::channel(1);
    let mut task = Box::pin(watcher.run(sink, CancellationToken::new()));
    let flag = Arc::new(WakeFlag::default());
    let waker = Waker::from(flag.clone());
    let mut poll = || task.as_mut().poll(&mut Context::from_waker(&waker));
    assert!(poll().is_pending());
    time::sleep(Duration::from_millis(DEBOUNCE_MS)).await;
    assert!(
        !flag.0.load(Ordering::Acquire),
        "idle watcher woke without a file event"
    );
    drop(receiver);
    assert!(flag.0.load(Ordering::Acquire));
    assert!(poll().is_ready());
}

#[tokio::test(start_paused = true)]
async fn full_sink_keeps_the_entire_ready_batch_in_order() {
    let root = tempfile::tempdir().unwrap();
    let mut watcher = isolated_watcher(root.path());
    let mut paths: Vec<_> = watcher.files.keys().cloned().collect();
    paths.sort();
    assert!(paths.len() >= 3);
    let now = Instant::now();
    let mut expected = Vec::new();
    for path in paths.into_iter().take(3) {
        expected.push(watcher.files[&path].standard.clone());
        watcher.debouncer.on_change(now, path);
    }
    let (sink, mut receiver) = mpsc::channel(1);
    let cancel = CancellationToken::new();
    let task = tokio::spawn(watcher.run(sink, cancel.clone()));
    for path in expected {
        let change = time::timeout(Duration::from_secs(1), receiver.recv())
            .await
            .expect("full channel dropped a ready change")
            .unwrap();
        assert_eq!(change.file, path);
    }
    cancel.cancel();
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn internal_write_while_full_preserves_the_earlier_project_diff() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let project = project_settings_path(dir);
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(&project, br#"{"settingsVersion":1}"#).unwrap();
    let mut watcher = isolated_watcher(dir);
    let user = watcher.paths.user_settings.clone();
    let raw = watcher.raw_tx.clone();
    let (sink, mut receiver) = mpsc::channel(1);
    let project_event = DebouncedEvent {
        path: fs::canonicalize(&project).unwrap(),
        kind: WatchKind::Modify,
    };
    sink.try_send(watcher.reload(project_event.clone()))
        .unwrap();
    fs::write(
        &project,
        br#"{"settingsVersion":1,"hideThinkingBlock":true}"#,
    )
    .unwrap();
    watcher
        .debouncer
        .on_change(Instant::now(), project_event.path);
    let cancel = CancellationToken::new();
    let mut run = Box::pin(watcher.run(sink, cancel.clone()));
    assert!(futures::poll!(&mut run).is_pending());
    time::sleep(Duration::from_millis(DEBOUNCE_MS + 1)).await;
    assert!(futures::poll!(&mut run).is_pending());

    write_settings_atomic(&user, br#"{"settingsVersion":1,"theme":"light"}"#).unwrap();
    raw.try_send(RawEvent {
        dir: fs::canonicalize(dir).unwrap(),
        filename: Some("settings.json".into()),
        kind: WatchEventType::Rename,
    })
    .unwrap();
    assert!(futures::poll!(&mut run).is_pending());
    receiver.try_recv().unwrap();
    assert!(futures::poll!(&mut run).is_pending());
    let change = receiver.try_recv().unwrap();
    assert_eq!(change.file, project);
    assert!(change.keys.iter().any(|key| key == "hideThinkingBlock"));
    cancel.cancel();
    run.await;
}

#[tokio::test(start_paused = true)]
async fn full_sink_preserves_a_removal_if_recreated_after_grace() {
    let root = tempfile::tempdir().unwrap();
    let canonical = fs::canonicalize(root.path()).unwrap();
    let dir = canonical.as_path();
    let user = dir.join("settings.json");
    fs::write(&user, br#"{"settingsVersion":1}"#).unwrap();
    let mut watcher = isolated_watcher(dir);
    let raw = watcher.raw_tx.clone();
    let (sink, mut receiver) = mpsc::channel(1);
    let first = DebouncedEvent {
        path: watcher.paths.managed_settings.clone(),
        kind: WatchKind::Modify,
    };
    sink.try_send(watcher.reload(first.clone())).unwrap();
    watcher.debouncer.on_change(Instant::now(), first.path);
    fs::remove_file(&user).unwrap();
    watcher.debouncer.on_remove(Instant::now(), user.clone());
    let cancel = CancellationToken::new();
    let mut run = Box::pin(watcher.run(sink, cancel.clone()));
    assert!(futures::poll!(&mut run).is_pending());
    for delay in [DEBOUNCE_MS, DELETION_GRACE_MS] {
        time::sleep(Duration::from_millis(delay + 1)).await;
        assert!(futures::poll!(&mut run).is_pending());
    }

    fs::write(&user, br#"{"settingsVersion":1,"theme":"light"}"#).unwrap();
    raw.try_send(RawEvent {
        dir: dir.to_path_buf(),
        filename: Some("settings.json".into()),
        kind: WatchEventType::Rename,
    })
    .unwrap();
    assert!(futures::poll!(&mut run).is_pending());
    time::sleep(Duration::from_millis(DEBOUNCE_MS + 1)).await;
    receiver.try_recv().unwrap();
    for expected in [WatchKind::Modify, WatchKind::Remove, WatchKind::Modify] {
        assert!(futures::poll!(&mut run).is_pending());
        assert_eq!(receiver.try_recv().unwrap().kind, expected);
    }
    cancel.cancel();
    run.await;
}
