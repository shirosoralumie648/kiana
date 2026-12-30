//! Discovers and loads session summaries with bounded concurrency and progress callbacks.

use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use kiana_ai::utils::abort::AbortScope;

use super::discovery::mtime_ms;
use super::listing_info::build_session_info;
use super::paths::path_join;
use super::{
    CURRENT_SESSION_LIST_PUBLISH_INTERVAL, MAX_CONCURRENT_SESSION_DISCOVERY_LOADS,
    MAX_CONCURRENT_SESSION_INFO_LOADS, SessionInfo, SessionListError, SessionSelection,
    throw_if_aborted,
};

// ---------------------------------------------------------------------------
// 会话信息与发现
// ---------------------------------------------------------------------------

/// 进度回调：`(loaded, total, partialSessions?)`。
///
/// 类型要求 `Send + Sync`：多个并发 worker 会同时调用它，实现必须自行处理并发（例如
/// 内部加锁）。回调在 worker 任务中**同步**执行（执行期间阻塞该 worker），因此实现应保持
/// 轻量。`partialSessions` 是已加载会话的快照（按 `modified` 降序），只在发布点给出
/// `Some`。
///
/// 取消不是即时的：已开始的文件解析会在下一个检查点返回错误，中止后仍可能有回调发生。
///
/// TS: `session-manager.ts#SessionListProgress`
pub type SessionListProgress = Arc<dyn Fn(u64, u64, Option<Vec<SessionInfo>>) + Send + Sync>;

/// 会话文件候选（可选 stat 结果）。
#[derive(Debug, Clone)]
pub(super) struct SessionFileCandidate {
    pub(super) path: String,
    pub(super) mtime: Option<f64>,
}

/// 按有效活动时间降序，无效时间排最后；并列按路径倒序稳定区分。
pub(super) fn sort_session_infos(mut sessions: Vec<SessionInfo>) -> Vec<SessionInfo> {
    sessions.sort_by(compare_session_infos);
    sessions
}

fn compare_session_infos(a: &SessionInfo, b: &SessionInfo) -> std::cmp::Ordering {
    match (a.modified.is_finite(), b.modified.is_finite()) {
        (true, true) => b.modified.total_cmp(&a.modified),
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (false, false) => std::cmp::Ordering::Equal,
    }
    .then_with(|| kiana_ai::model_catalog::locale_compare(&b.path, &a.path))
    .then_with(|| b.path.cmp(&a.path))
}
pub(super) fn sort_session_selections(
    mut sessions: Vec<SessionSelection>,
) -> Vec<SessionSelection> {
    sessions.sort_by(|a, b| compare_session_infos(a, b));
    sessions
}

/// 一个映射任务（`Pin<Box<dyn Future>>`，避免给本 crate 引入 `futures`）。
pub(super) type MapFuture<T> =
    Pin<Box<dyn std::future::Future<Output = Result<T, SessionListError>> + Send>>;

/// `mapWithConcurrency(items, limit, map, signal?)`。
///
/// TS 的语义：固定 `min(limit, n)` 个 worker，每个 worker 取任务前
/// `signal.throwIfAborted()`；已启动的任务不会被打断（完成后再检查）。
///
/// 实现要点（并发约束见 COMMENT_STYLE 的并发要求）：
/// - 任务索引由 `AtomicUsize` 领取，worker 数固定为 `min(limit, total)`；结果写入按索引
///   预分配的 `Vec<Option<R>>`，最后按原输入顺序收集——**输出顺序与完成顺序无关**；
/// - `signal` 只在每个任务开始前检查，因此取消不是即时的；已启动任务会跑完或在下一次
///   内部检查点失败；
/// - 任一任务返回错误或 worker panic，都会让本次调用返回第一个观察到的错误（panic 被
///   转换成 `SessionListError { name: "Error" }`）；其余 worker 不会被主动中止，但结果
///   会被丢弃。Mutex 中毒通过 `into_inner` 恢复，错误不会因此丢失。
pub(super) async fn map_with_concurrency<T, R>(
    items: Vec<T>,
    limit: usize,
    map: Arc<dyn Fn(T, usize) -> MapFuture<R> + Send + Sync>,
    signal: Option<AbortScope>,
) -> Result<Vec<R>, SessionListError>
where
    T: Clone + Send + Sync + 'static,
    R: Send + 'static,
{
    let total = items.len();
    if total == 0 {
        return Ok(Vec::new());
    }
    let items = Arc::new(items);
    let next_index = Arc::new(AtomicUsize::new(0));
    let results: Arc<Mutex<Vec<Option<R>>>> =
        Arc::new(Mutex::new((0..total).map(|_| None).collect()));
    let mut join_set = tokio::task::JoinSet::new();

    for _ in 0..limit.min(total) {
        let items = Arc::clone(&items);
        let next_index = Arc::clone(&next_index);
        let results = Arc::clone(&results);
        let map = Arc::clone(&map);
        let signal = signal.clone();
        join_set.spawn(async move {
            loop {
                throw_if_aborted(signal.as_ref())?;
                let index = next_index.fetch_add(1, Ordering::SeqCst);
                if index >= total {
                    return Ok(());
                }
                let item = items[index].clone();
                let value = map(item, index).await?;
                let mut guard = results.lock().unwrap_or_else(|e| e.into_inner());
                guard[index] = Some(value);
            }
        });
    }

    let mut first_error: Option<SessionListError> = None;
    while let Some(joined) = join_set.join_next().await {
        match joined {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
            Err(_join_error) => {
                if first_error.is_none() {
                    first_error = Some(SessionListError {
                        name: "Error".to_string(),
                        message: "session listing task failed".to_string(),
                    });
                }
            }
        }
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    let mut results = results.lock().unwrap_or_else(|e| e.into_inner());
    Ok(results.drain(..).flatten().collect())
}

/// `listSessionsFromDir(dir, onProgress?, signal?)`。
///
/// 流程：目录不存在 → 空列表；`read_dir` 失败或任一条目读取失败 → 空列表（先检查是否
/// 因取消导致，若是则返回 `AbortError`）；只收 `.jsonl`，按文件名 locale 倒序后以
/// `MAX_CONCURRENT_SESSION_INFO_LOADS`（10）并发解析。
///
/// 进度发布点：第 1 个完成、每完成 10 个、以及全部完成时，`onProgress` 收到
/// `(loaded, total, Some(按 modified 降序的快照))`；其余时刻 `partialSessions` 为 `None`。
/// `total` 是候选文件数，包含随后会被 cwd 过滤掉的会话（过滤在 `SessionManager::list`
/// 的包装层完成）。
pub(super) async fn list_sessions_from_dir(
    dir: &str,
    on_progress: Option<SessionListProgress>,
    signal: Option<&AbortScope>,
) -> Result<Vec<SessionSelection>, SessionListError> {
    throw_if_aborted(signal)?;
    // 目录可能挂在慢盘/网络盘上：`exists` + `read_dir` + 收集文件名一起放进阻塞线程池。
    // 闭包拥有目录路径和 signal，遍历每个条目时检查取消。
    let dir_owned = dir.to_owned();
    let scan_signal = signal.cloned();
    let scanned = tokio::task::spawn_blocking(move || -> Result<Vec<String>, ()> {
        if scan_signal.as_ref().is_some_and(AbortScope::is_aborted) {
            return Err(());
        }
        if !Path::new(&dir_owned).exists() {
            return Ok(Vec::new());
        }
        let read_dir = match std::fs::read_dir(&dir_owned) {
            Ok(read_dir) => read_dir,
            Err(_) => {
                return if scan_signal.as_ref().is_some_and(AbortScope::is_aborted) {
                    Err(())
                } else {
                    Ok(Vec::new())
                };
            }
        };
        let mut files: Vec<String> = Vec::new();
        for entry in read_dir {
            let Ok(entry) = entry else {
                return if scan_signal.as_ref().is_some_and(AbortScope::is_aborted) {
                    Err(())
                } else {
                    Ok(Vec::new())
                };
            };
            if scan_signal.as_ref().is_some_and(AbortScope::is_aborted) {
                return Err(());
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".jsonl") {
                files.push(path_join(&[&dir_owned, &name]));
            }
        }
        Ok(files)
    })
    .await;
    let mut files = match scanned {
        Ok(Ok(files)) => files,
        Ok(Err(())) => {
            throw_if_aborted(signal)?;
            return Ok(Vec::new());
        }
        Err(join_error) => {
            return Err(SessionListError {
                name: "Error".to_string(),
                message: format!("session listing task failed: {join_error}"),
            });
        }
    };
    files.sort_by(|a, b| kiana_ai::model_catalog::locale_compare(b, a));

    let total = files.len() as u64;
    let loaded = Arc::new(AtomicUsize::new(0));
    let partial_sessions: Arc<Mutex<Vec<SessionInfo>>> = Arc::new(Mutex::new(Vec::new()));
    let progress_loaded = Arc::clone(&loaded);
    let progress_partial = Arc::clone(&partial_sessions);
    let progress = on_progress.clone();
    let signal_owned = signal.cloned();

    let map: Arc<dyn Fn(String, usize) -> MapFuture<Option<SessionSelection>> + Send + Sync> =
        Arc::new(move |path: String, _index: usize| {
            let progress_loaded = Arc::clone(&progress_loaded);
            let progress_partial = Arc::clone(&progress_partial);
            let progress = progress.clone();
            let signal = signal_owned.clone();
            Box::pin(async move {
                let info = build_session_info(&path, signal.as_ref(), None).await?;
                let loaded_now = progress_loaded.fetch_add(1, Ordering::SeqCst) as u64 + 1;
                let partial_snapshot = {
                    let mut partial = progress_partial.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(info) = &info {
                        partial.push(info.info.clone());
                    }
                    let publish = loaded_now == 1
                        || loaded_now.is_multiple_of(CURRENT_SESSION_LIST_PUBLISH_INTERVAL)
                        || loaded_now == total;
                    publish.then(|| sort_session_infos(partial.clone()))
                };
                if let Some(progress) = &progress {
                    progress(loaded_now, total, partial_snapshot);
                }
                Ok(info)
            })
        });

    let results = map_with_concurrency(
        files,
        MAX_CONCURRENT_SESSION_INFO_LOADS,
        map,
        signal.cloned(),
    )
    .await?;
    Ok(results.into_iter().flatten().collect())
}

/// 统计会话信息（并发 10），通过 `on_loaded` 上报进度。
///
/// `on_loaded(info, index)` 在对应项解析完成后调用；`info` 为 `None` 表示该文件不可读
/// （坏文件不终止整个列表）。返回值与输入候选同序，`None` 位保留。
pub(super) async fn build_session_infos_with_concurrency(
    files: Vec<SessionFileCandidate>,
    on_loaded: Arc<dyn Fn(Option<SessionInfo>, usize) + Send + Sync>,
    signal: Option<&AbortScope>,
) -> Result<Vec<Option<SessionSelection>>, SessionListError> {
    let signal_owned = signal.cloned();
    let map: Arc<
        dyn Fn(SessionFileCandidate, usize) -> MapFuture<Option<SessionSelection>> + Send + Sync,
    > = Arc::new(move |file: SessionFileCandidate, index: usize| {
        let on_loaded = Arc::clone(&on_loaded);
        let signal = signal_owned.clone();
        Box::pin(async move {
            let info = build_session_info(&file.path, signal.as_ref(), file.mtime).await?;
            on_loaded(info.as_ref().map(|selected| selected.info.clone()), index);
            Ok(info)
        })
    });
    map_with_concurrency(
        files,
        MAX_CONCURRENT_SESSION_INFO_LOADS,
        map,
        signal.cloned(),
    )
    .await
}

/// `stat` 文件候选（失败只保留 path）。
///
/// `metadata` 失败时 `mtime = None`（排序时视为 `-inf`，排在最后）；每个任务开始前检查
/// 取消，因此中止后不再发起新的 stat。
pub(super) async fn stat_candidates(
    paths: Vec<String>,
    signal: Option<&AbortScope>,
) -> Result<Vec<SessionFileCandidate>, SessionListError> {
    let signal_owned = signal.cloned();
    let map: Arc<dyn Fn(String, usize) -> MapFuture<SessionFileCandidate> + Send + Sync> =
        Arc::new(move |path: String, _index: usize| {
            let signal = signal_owned.clone();
            Box::pin(async move {
                throw_if_aborted(signal.as_ref())?;
                // 一次 stat 也可能在慢盘上阻塞，放进阻塞线程池；失败仍保留 path、mtime=None。
                let stat_path = path.clone();
                let mtime = tokio::task::spawn_blocking(move || {
                    std::fs::metadata(&stat_path)
                        .ok()
                        .map(|metadata| mtime_ms(&metadata))
                })
                .await
                .map_err(|join_error| SessionListError {
                    name: "Error".to_string(),
                    message: format!("session stat task failed: {join_error}"),
                })?;
                Ok(SessionFileCandidate { path, mtime })
            })
        });
    map_with_concurrency(
        paths,
        MAX_CONCURRENT_SESSION_DISCOVERY_LOADS,
        map,
        signal.cloned(),
    )
    .await
}

/// `readdir` 一个目录并返回 `.jsonl` 文件（失败为空）。
///
/// 目录读取失败视为空列表（与 TS 的 `catch { return [] }` 一致），单个目录的结果在
/// 展平后合并；这里借用 `map_with_concurrency` 得到任务级的取消检查点。
pub(super) async fn read_jsonl_files(
    dir: String,
    signal: Option<&AbortScope>,
) -> Result<Vec<String>, SessionListError> {
    let signal_owned = signal.cloned();
    let map: Arc<dyn Fn(String, usize) -> MapFuture<Vec<String>> + Send + Sync> =
        Arc::new(move |dir: String, _index: usize| {
            let signal = signal_owned.clone();
            Box::pin(async move {
                throw_if_aborted(signal.as_ref())?;
                // 子目录枚举放进阻塞线程池，遍历时检查取消；读取失败仍视为空列表。
                let scan_signal = signal.clone();
                let scan_dir = dir.clone();
                let files = tokio::task::spawn_blocking(move || -> Vec<String> {
                    let Ok(read_dir) = std::fs::read_dir(&scan_dir) else {
                        return Vec::new();
                    };
                    let mut files = Vec::new();
                    for entry in read_dir.flatten() {
                        if scan_signal.as_ref().is_some_and(AbortScope::is_aborted) {
                            break;
                        }
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if name.ends_with(".jsonl") {
                            files.push(path_join(&[&scan_dir, &name]));
                        }
                    }
                    files
                })
                .await
                .map_err(|join_error| SessionListError {
                    name: "Error".to_string(),
                    message: format!("session directory scan task failed: {join_error}"),
                })?;
                Ok(files)
            })
        });
    map_with_concurrency(
        vec![dir],
        MAX_CONCURRENT_SESSION_DISCOVERY_LOADS,
        map,
        signal.cloned(),
    )
    .await
    .map(|lists| lists.into_iter().flatten().collect())
}
