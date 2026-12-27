use super::*;
use std::sync::Mutex as StdMutex;

fn temp_root(tag: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "kiana-durable-watch-{tag}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("create temp root");
    path.to_string_lossy().into_owned()
}

fn target(path: &str, recursive: bool) -> ResolvedTarget {
    ResolvedTarget {
        path: path.to_owned(),
        recursive,
        hidden: false,
        names: HashSet::new(),
    }
}

fn collector() -> (WatchCallback, Arc<StdMutex<Vec<WatchChange>>>) {
    let changes: Arc<StdMutex<Vec<WatchChange>>> = Arc::new(StdMutex::new(Vec::new()));
    let sink = Arc::clone(&changes);
    let callback: WatchCallback = Arc::new(move |change| {
        sink.lock().expect("changes lock").push(change);
    });
    (callback, changes)
}

fn state_for(
    mode: WatchMode,
    roots: &[(&str, bool)],
    on_change: WatchCallback,
    watcher: Option<RecommendedWatcher>,
) -> State {
    State {
        shared: Arc::new(Shared {
            mode: AtomicU8::new(mode_to_u8(mode)),
            closed: AtomicBool::new(false),
            overflow: AtomicBool::new(false),
            shutdown: CancellationToken::new(),
        }),
        targets: roots
            .iter()
            .map(|(path, recursive)| target(path, *recursive))
            .collect(),
        on_change,
        poll_interval: Duration::from_millis(20),
        max_directories: 1000,
        mode,
        watcher,
        installed: HashMap::new(),
        snapshot: HashMap::new(),
        linked_files: HashSet::new(),
        events: HashSet::new(),
        settle_requested: false,
    }
}

#[test]
fn only_create_modify_and_remove_events_match_fs_watch() {
    // notify 的 inotify 后端额外订阅 IN_OPEN/IN_CLOSE_WRITE 并映射成 Access；libuv 不订阅。
    let watched = |kind| is_watched_event(&notify::Event::new(kind));
    assert!(!watched(notify::EventKind::Access(
        notify::event::AccessKind::Open(notify::event::AccessMode::Any)
    )));
    assert!(!watched(notify::EventKind::Access(
        notify::event::AccessKind::Close(notify::event::AccessMode::Write)
    )));
    assert!(watched(notify::EventKind::Create(
        notify::event::CreateKind::File
    )));
    assert!(watched(notify::EventKind::Modify(
        notify::event::ModifyKind::Data(notify::event::DataChange::Any)
    )));
    assert!(watched(notify::EventKind::Remove(
        notify::event::RemoveKind::File
    )));
    assert!(!watched(notify::EventKind::Any));
    // 后端丢弃事件后的重扫请求（FSEvents/inotify overflow）必须触发重扫。
    assert!(is_watched_event(
        &notify::Event::new(notify::EventKind::Other).set_flag(notify::event::Flag::Rescan)
    ));
    assert!(!watched(notify::EventKind::Other));
}

#[test]
fn sorts_reported_paths_in_utf16_code_unit_order() {
    let mut paths = vec!["\u{e000}".to_owned(), "\u{1f600}".to_owned()];
    sort_paths_utf16(&mut paths);
    // UTF-8 字节顺序会把 U+E000（EE 80 80）排在 U+1F600（F0 9F 98 80）之前；
    // JS 默认比较看 UTF-16 码元，代理对 D83D 在 E000 之前。
    assert_eq!(paths, vec!["\u{1f600}".to_owned(), "\u{e000}".to_owned()]);
}

#[test]
fn a_missing_native_watcher_switches_to_polling() {
    let root = temp_root("no-watcher");
    std::fs::create_dir_all(format!("{root}/tree")).expect("create tree");
    let (callback, changes) = collector();
    let mut state = state_for(
        WatchMode::Native,
        &[(&format!("{root}/tree"), true)],
        callback,
        None,
    );
    state.sync(false).expect("initial sync");
    // `switchToPolling` 投递一次 overflow，并保持轮询模式。
    assert_eq!(state.mode, WatchMode::Polling);
    assert_eq!(
        changes.lock().expect("changes lock").as_slice(),
        &[WatchChange::Overflow]
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// `#switchToPolling` 会 drop 原生 watcher（notify 线程随之释放 handler 里的 sender）。
/// driver 必须仍然轮询，而不是因为 `recv()` 返回 None 就退出。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_driver_keeps_polling_after_the_native_watcher_is_dropped() {
    let root = temp_root("driver-polling");
    std::fs::create_dir_all(format!("{root}/tree")).expect("create tree");
    let (callback, changes) = collector();
    let mut state = state_for(
        WatchMode::Polling,
        &[(&format!("{root}/tree"), true)],
        callback,
        None,
    );
    state.sync(false).expect("initial sync");
    let shutdown = Arc::clone(&state.shared);

    let (sender, receiver) = mpsc::channel(64);
    let keepalive = sender.clone();
    // 模拟 watcher 被 drop：除 driver 的克隆外没有 sender。
    drop(sender);
    let driver = tokio::spawn(run_driver(state, receiver, keepalive));

    std::fs::write(format!("{root}/tree/new.txt"), "x").expect("write file");
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if changes
                .lock()
                .expect("changes lock")
                .iter()
                .any(|change| matches!(change, WatchChange::Paths(paths) if paths.iter().any(|path| path.ends_with("new.txt"))))
            {
                break;
            }
        assert!(Instant::now() < deadline, "polling driver stopped");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    shutdown.shutdown.cancel();
    driver.await.expect("driver task");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn scan_errors_keep_the_failing_target_path() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_root("scan-error");
        let locked = format!("{root}/locked");
        std::fs::create_dir_all(&locked).expect("create locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let target_path = format!("{locked}/missing");
        let error = Scanner::new(&state_for(
            WatchMode::Polling,
            &[(&target_path, false)],
            Arc::new(|_| {}),
            None,
        ))
        .run()
        .err()
        .expect("a denied target must fail the scan");
        let file_error = scan_error_for_open(error);
        assert_eq!(file_error.code, FileErrorCode::PermissionDenied);
        assert_eq!(file_error.path.as_deref(), Some(target_path.as_str()));
        assert_eq!(
            file_error.message,
            format!("EACCES: permission denied, stat '{target_path}'")
        );
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))
            .expect("chmod back");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn flush_errors_use_node_messages_without_a_path_field() {
    #[cfg(unix)]
    let raw = libc::EACCES;
    #[cfg(windows)]
    let raw = windows_sys::Win32::Foundation::ERROR_ELEVATION_REQUIRED as i32;
    let error = ScanError::io(
        std::io::Error::from_raw_os_error(raw),
        "scandir",
        "/watched",
    );
    let file_error = scan_error_for_flush(error);
    assert_eq!(file_error.code, FileErrorCode::PermissionDenied);
    assert_eq!(
        file_error.message,
        "EACCES: permission denied, scandir '/watched'"
    );
    assert_eq!(file_error.path, None);
}
