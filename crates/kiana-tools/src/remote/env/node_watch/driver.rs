use super::*;

/// 新旧快照的差异：新增、字段变化、删除都算。
///
/// 返回的路径不带 `reported` 归并，顺序来自 `HashMap` 遍历、不稳定；调用方负责归并并在
/// 投递前排序。
pub(super) fn diff(
    previous: &HashMap<String, Entry>,
    next: &HashMap<String, Entry>,
) -> Vec<String> {
    let mut changed = Vec::new();
    for (path, entry) in next {
        match previous.get(path) {
            None => changed.push(path.clone()),
            Some(before) if !same_entry(before, entry) => changed.push(path.clone()),
            Some(_) => {}
        }
    }
    for path in previous.keys() {
        if !next.contains_key(path) {
            changed.push(path.clone());
        }
    }
    changed
}

/// 安装 watcher 时可以忽略的错误：路径在安装前消失，或没有权限。
///
/// 其他错误（watch 配额耗尽、后端不支持等）让调用方降级为轮询。
pub(super) fn is_ignorable_watch_error(error: &notify::Error) -> bool {
    match &error.kind {
        notify::ErrorKind::PathNotFound => true,
        notify::ErrorKind::Io(io) => matches!(
            io.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
        ),
        _ => false,
    }
}

/// `fs.watch`（libuv）订阅的事件种类：Create/Modify/Remove。notify 额外订阅 IN_OPEN 与
/// IN_CLOSE_WRITE 并映射成 `Access`；这些必须丢弃，否则每次重扫的 `readdir` 都会打开被监视
/// 目录、产生 `Access(Open)`，让 watcher 永远不静止。
///
/// `EventKind::Other` + `Flag::Rescan` 是后端丢弃事件后的重扫请求（FSEvents 的
/// MUST_SCAN_SUBDIRS/USER_DROPPED/KERNEL_DROPPED，inotify 的 IN_Q_OVERFLOW）；TS 的
/// `fs.watch` 回调也会收到这种通知，`#onEvent` 照常安排去抖重扫。
pub(super) fn is_watched_event(event: &notify::Event) -> bool {
    match event.kind {
        notify::EventKind::Create(_)
        | notify::EventKind::Modify(_)
        | notify::EventKind::Remove(_) => true,
        notify::EventKind::Other => event.need_rescan(),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// driver
// ---------------------------------------------------------------------------

/// driver 主循环：等待 notify 事件或定时器到期，串行执行扫描与回调。
///
/// 最多同时存在三个定时器：
/// - `flush_at`：去抖后的重扫（首个相关事件后 50 ms）；
/// - `poll_at`：polling 模式的下一次快照；
/// - `settle_at`：macOS 安装 watcher 后 500 ms 的补偿重扫。
///
/// 每轮取最早的一个作为 `sleep_until` 的截止时间，并同时等待关闭令牌与 notify 消息。醒来后
/// 依次处理到期定时器（settle → flush → poll）：扫描与回调都在本任务内同步执行，因此同一
/// 时刻只有一次 flush。最后消费 `settle_requested`，并按当前模式重置定时器：
/// polling 下清掉去抖/settle 并确保 `poll_at` 已武装。
///
/// 退出路径：关闭令牌、通道关闭（所有 sender 被 drop；正常由 `keepalive` 防止）、或循环
/// 顶部/底部的 `is_closed()`。无论哪条路径，退出前都会 `state.stop()` 释放 watcher；
/// `close` 通过等待 `JoinHandle` 来保证这一点。
pub(super) async fn run_driver(
    mut state: State,
    mut receiver: mpsc::Receiver<DriverMessage>,
    // 保持通道打开：见 `NodeFileWatcher::open`。
    _keepalive: mpsc::Sender<DriverMessage>,
) {
    let mut flush_at: Option<Instant> = None;
    let mut settle_at: Option<Instant> = None;
    let mut poll_at: Option<Instant> = if state.mode == WatchMode::Polling {
        Some(Instant::now() + state.poll_interval)
    } else {
        None
    };
    loop {
        if state.is_closed() {
            break;
        }
        // 没有定时器时用永不完成的 future 占位，只等事件或关闭。
        let deadline = [flush_at, poll_at, settle_at].into_iter().flatten().min();
        let sleep = async {
            match deadline {
                Some(at) => {
                    tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            _ = state.shared.shutdown.cancelled() => break,
            message = receiver.recv() => {
                let Some(message) = message else { break };
                match message {
                    DriverMessage::Fs(result) => {
                        // 消息分支只处理事件并设置去抖时间；扫描留到 select 之后统一执行。
                        let wanted = state.handle_event(result);
                        if wanted && flush_at.is_none() && !state.is_closed() {
                            flush_at = Some(Instant::now() + Duration::from_millis(DEBOUNCE_MS));
                        }
                    }
                }
            }
            _ = sleep => {}
        }
        // 队列满时丢弃的事件由 `overflow` 标志补一次去抖重扫。
        if state.shared.overflow.swap(false, Ordering::SeqCst)
            && flush_at.is_none()
            && !state.is_closed()
        {
            flush_at = Some(Instant::now() + Duration::from_millis(DEBOUNCE_MS));
        }
        let now = Instant::now();
        // 多个定时器可能同时到期；flush 本身幂等（没有新变化就不回调），重复执行无害。
        if settle_at.is_some_and(|at| at <= now) {
            settle_at = None;
            state.flush();
        }
        if flush_at.is_some_and(|at| at <= now) {
            flush_at = None;
            state.flush();
        }
        if poll_at.is_some_and(|at| at <= now) {
            poll_at = None;
            state.flush();
            // 若本轮回调没有降级/关闭，继续按固定间隔轮询。
            if state.mode == WatchMode::Polling && !state.is_closed() {
                poll_at = Some(Instant::now() + state.poll_interval);
            }
        }
        if state.take_settle_request() {
            settle_at = Some(Instant::now() + Duration::from_millis(FSEVENTS_SETTLE_MS));
        }
        // 切换到 polling（watcher 创建失败）后清掉去抖/settle 定时器并开始轮询。
        if state.mode == WatchMode::Polling {
            flush_at = None;
            settle_at = None;
            if poll_at.is_none() && !state.is_closed() {
                poll_at = Some(Instant::now() + state.poll_interval);
            }
        }
        if state.is_closed() {
            break;
        }
    }
    // 释放 watcher 与安装记录；`close` 正在等待这个任务结束。
    state.stop();
}

// ---------------------------------------------------------------------------
// anyUnreliable
// ---------------------------------------------------------------------------

/// 是否有任一被监视根（或最近的已存在祖先）位于不报告远端变化的文件系统上。
///
/// 每个路径按"路径本身 → 由近到远的祖先"尝试 `statfs`：第一个成功的候选决定文件系统
/// 类型（失败就继续向上），命中 `UNRELIABLE_FILE_SYSTEMS` 立即返回 `true`。非
/// Linux/Android 直接返回 `false`；`open` 只在没有强制模式时调用它。
pub(super) fn any_unreliable(paths: &[String]) -> bool {
    if !cfg!(any(target_os = "linux", target_os = "android")) {
        return false;
    }
    for path in paths {
        let mut candidates = vec![path.clone()];
        candidates.extend(ancestors_of(path));
        for candidate in candidates {
            match statfs_type(&candidate) {
                Some(file_system) => {
                    if UNRELIABLE_FILE_SYSTEMS.contains(&file_system) {
                        return true;
                    }
                    break;
                }
                None => continue,
            }
        }
    }
    false
}

/// Linux/Android 的 `statfs().f_type`；路径含 NUL 或调用失败时返回 `None`。
#[cfg(any(target_os = "linux", target_os = "android"))]
fn statfs_type(path: &str) -> Option<u64> {
    let path = std::ffi::CString::new(path).ok()?;
    // SAFETY: an all-zero statfs is valid output storage.
    let mut buffer: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` 是有效的 NUL 结尾字符串，`buffer` 指向有效的 `statfs`。
    let result = unsafe { libc::statfs(path.as_ptr(), &mut buffer) };
    if result == 0 {
        Some(buffer.f_type as u64)
    } else {
        None
    }
}

/// 其他平台没有实现 `statfs` 探测，`any_unreliable` 也因此在非 Linux/Android 上直接返回
/// `false`，不会走这里。
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn statfs_type(_path: &str) -> Option<u64> {
    None
}
