//! Exposes session discovery and listing through the session manager.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use kiana_ai::utils::abort::AbortScope;

use super::super::discovery::{
    read_session_header_for_discovery, resolve_session_dir, session_cwd_matches,
};
use super::super::listing::{
    MapFuture, build_session_infos_with_concurrency, list_sessions_from_dir, map_with_concurrency,
    read_jsonl_files, sort_session_infos, sort_session_selections, stat_candidates,
};
use super::super::paths::{path_basename, path_join, resolve_path_default};
use super::super::{
    ALL_SESSION_LIST_PUBLISH_INTERVAL, MAX_CONCURRENT_SESSION_DISCOVERY_LOADS, SessionInfo,
    SessionListError, SessionListProgress, SessionManagerError, SessionSelection,
    listing_call_probe, throw_if_aborted,
};
use super::SessionManager;

/// 扫描默认 sessions 根目录的直接子项，返回项目子目录（含符号链接）的路径。
///
/// 根目录可能有很多项目子目录：`exists` + `read_dir` + `file_type` 一起放进阻塞线程池，
/// 遍历时检查取消；根目录不可读仍按空列表处理。
async fn scan_session_root_dirs(
    sessions_dir: &str,
    signal: Option<&AbortScope>,
) -> Result<Vec<String>, SessionListError> {
    let scan_dir = sessions_dir.to_owned();
    let scan_signal = signal.cloned();
    let scanned = tokio::task::spawn_blocking(move || -> Result<Vec<String>, ()> {
        if scan_signal.as_ref().is_some_and(AbortScope::is_aborted) {
            return Err(());
        }
        if !Path::new(&scan_dir).exists() {
            return Ok(Vec::new());
        }
        let Ok(read_dir) = std::fs::read_dir(&scan_dir) else {
            return Ok(Vec::new());
        };
        let mut dirs: Vec<String> = Vec::new();
        for entry in read_dir.flatten() {
            if scan_signal.as_ref().is_some_and(AbortScope::is_aborted) {
                return Err(());
            }
            let file_type = entry.file_type();
            let is_dir = file_type
                .as_ref()
                .map(|file_type| file_type.is_dir())
                .unwrap_or(false);
            let is_symlink = file_type
                .as_ref()
                .map(|file_type| file_type.is_symlink())
                .unwrap_or(false);
            if is_dir || is_symlink {
                dirs.push(path_join(&[
                    &scan_dir,
                    &entry.file_name().to_string_lossy(),
                ]));
            }
        }
        Ok(dirs)
    })
    .await;
    match scanned {
        Ok(Ok(dirs)) => Ok(dirs),
        Ok(Err(())) => {
            throw_if_aborted(signal)?;
            Ok(Vec::new())
        }
        Err(join_error) => Err(SessionListError {
            name: "Error".to_string(),
            message: format!("session root scan task failed: {join_error}"),
        }),
    }
}

impl SessionManager {
    /// `SessionManager.findById(cwd, id, sessionDir?)`。
    ///
    /// 按精确 id 查找会话文件，不构建完整会话列表、也不解析消息体。只扫描
    /// `session_dir`（缺省为 cwd 的默认目录）下的直接 `.jsonl` 文件并读取 header；
    /// 所有目录都验证 header 中的 cwd，因为默认目录名也可能发生冲突。
    ///
    /// 目录不可读或没有匹配返回 `Ok(None)`；只有目录解析/创建失败才返回 `Err`。返回顺序
    /// 取决于底层 `read_dir`，同 id 的多个文件会返回先遇到的那个。
    ///
    /// TS: session-manager.ts#SessionManager.findById
    ///
    /// 注意：这是同步公开函数，内部 `read_dir` 与 header 读取仍是同步磁盘操作；调用方
    /// 在异步路径上应放进 `spawn_blocking`（见 issue #525 遗留项：改造调用方或新增异步版本）。
    pub fn find_by_id(
        cwd: &str,
        id: &str,
        session_dir: Option<&str>,
    ) -> Result<Option<String>, SessionManagerError> {
        let dir = resolve_session_dir(cwd, session_dir)?;
        let resolved_cwd = resolve_path_default(cwd);
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            return Ok(None);
        };
        for entry in read_dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".jsonl") {
                continue;
            }
            let path = path_join(&[&dir, &name]);
            let Some(header) = read_session_header_for_discovery(&path) else {
                continue;
            };
            if header.id != id {
                continue;
            }
            if !session_cwd_matches(header.cwd_string(), &resolved_cwd) {
                continue;
            }
            return Ok(Some(path));
        }
        Ok(None)
    }

    /// `SessionManager.list(cwd, sessionDir?, onProgress?, signal?)`。
    ///
    /// 列出 cwd 对应的会话，按 `modified` 降序返回。header 的 cwd 必须解析后等于 `cwd`，进度快照也会
    /// 被同样过滤；但 `loaded`/`total` 仍统计全部候选文件，不扣除被过滤项。
    ///
    /// 取消：`signal` 中止时返回 `SessionListError`，`name` 通常为 `"AbortError"`；若 abort
    /// reason 自带 `name`/`message` 则原样沿用（见 `throw_if_aborted` 与 `SessionListError`）。
    /// 目录解析/创建失败包装成 `name: "Error"`（TS 在 try/catch 之外计算目录，失败会让
    /// promise reject）。单个文件的读取/解析错误被吞掉（该会话只是不出现在结果里）。
    ///
    /// 本方法会触发 `listing_call_probe::LIST` 计数（test hook，见模块内说明）。
    ///
    /// TS: session-manager.ts#SessionManager.list
    pub async fn list(
        cwd: &str,
        session_dir: Option<&str>,
        on_progress: Option<SessionListProgress>,
        signal: Option<&AbortScope>,
    ) -> Result<Vec<SessionInfo>, SessionListError> {
        Ok(Self::list_selected(cwd, session_dir, on_progress, signal)
            .await?
            .into_iter()
            .map(|selected| selected.info)
            .collect())
    }

    /// 列表与扫描时身份，供后续安全打开使用。
    pub async fn list_selected(
        cwd: &str,
        session_dir: Option<&str>,
        on_progress: Option<SessionListProgress>,
        signal: Option<&AbortScope>,
    ) -> Result<Vec<SessionSelection>, SessionListError> {
        listing_call_probe::LIST.fetch_add(1, Ordering::SeqCst);
        // TS 在 try/catch 之外计算 `dir`：目录解析/创建失败会让 list() 的 promise 拒绝，
        // 而不是返回空列表。默认目录解析可能 `create_dir_all`，放进阻塞线程池。
        let dir = {
            let cwd_owned = cwd.to_owned();
            let session_dir_owned = session_dir.map(str::to_owned);
            tokio::task::spawn_blocking(move || {
                resolve_session_dir(&cwd_owned, session_dir_owned.as_deref())
            })
            .await
            .map_err(|join_error| SessionListError {
                name: "Error".to_string(),
                message: format!("session dir resolution task failed: {join_error}"),
            })?
            .map_err(|error| SessionListError {
                name: "Error".to_string(),
                message: error.to_string(),
            })?
        };
        let resolved_cwd = resolve_path_default(cwd);
        let include_cwd = resolved_cwd.clone();
        let include = move |session: &SessionInfo| -> bool {
            session_cwd_matches(Some(session.cwd.as_str()), &include_cwd)
        };
        let progress: Option<SessionListProgress> = on_progress.map(|callback| {
            let resolved_cwd = resolved_cwd.clone();
            Arc::new(
                move |loaded: u64, total: u64, partial: Option<Vec<SessionInfo>>| {
                    let partial = partial.map(|sessions| {
                        sessions
                            .into_iter()
                            .filter(|session| {
                                session_cwd_matches(Some(session.cwd.as_str()), &resolved_cwd)
                            })
                            .collect::<Vec<_>>()
                    });
                    callback(loaded, total, partial);
                },
            ) as SessionListProgress
        });
        let sessions = list_sessions_from_dir(&dir, progress, signal).await?;
        let sessions = sessions
            .into_iter()
            .filter(|session| include(session))
            .collect();
        Ok(sort_session_selections(sessions))
    }

    /// `SessionManager.listAll(onProgress?, signal?)`。
    ///
    /// 列出默认 sessions 根目录下所有项目子目录中的会话，按 `modified` 降序返回。只扫描
    /// 根目录的直接子项：目录与符号链接都算（不解析链接目标，是否可读由后续 `read_dir`
    /// 决定）。收集完所有子目录的 `.jsonl` 后，全部候选按 mtime 降序（mtime 缺失排最后，
    /// 同值按文件名 locale 倒序）排序，再以 10 并发解析。
    ///
    /// 进度：只有在索引 0 的候选完成后才开始发布；发布点为“首个候选”“每 100 个”“最后
    /// 一个”。取消与错误语义同 [`SessionManager::list`]；根目录读取失败返回空列表，单个
    /// 子目录读取失败按空目录处理（不终止其它子目录的扫描），因此最终结果仍可能包含其它
    /// 子目录的会话。
    ///
    /// 本方法会触发 `listing_call_probe::LIST_ALL` 计数（test hook）。
    ///
    /// TS: session-manager.ts#SessionManager.listAll
    pub async fn list_all(
        on_progress: Option<SessionListProgress>,
        signal: Option<&AbortScope>,
    ) -> Result<Vec<SessionInfo>, SessionListError> {
        Ok(Self::list_all_selected(on_progress, signal)
            .await?
            .into_iter()
            .map(|selected| selected.info)
            .collect())
    }

    /// 跨项目列表和扫描时身份，供安全恢复使用。
    pub async fn list_all_selected(
        on_progress: Option<SessionListProgress>,
        signal: Option<&AbortScope>,
    ) -> Result<Vec<SessionSelection>, SessionListError> {
        listing_call_probe::LIST_ALL.fetch_add(1, Ordering::SeqCst);
        throw_if_aborted(signal)?;
        let sessions_dir = kiana_core::config::get_sessions_dir()
            .to_string_lossy()
            .into_owned();
        let dirs = scan_session_root_dirs(&sessions_dir, signal).await?;

        let mut all_files: Vec<String> = Vec::new();
        let signal_owned = signal.cloned();
        let read_dirs: Arc<dyn Fn(String, usize) -> MapFuture<Vec<String>> + Send + Sync> =
            Arc::new(move |dir: String, _index: usize| {
                let signal = signal_owned.clone();
                Box::pin(async move {
                    throw_if_aborted(signal.as_ref())?;
                    read_jsonl_files(dir, signal.as_ref()).await
                })
            });
        let dir_files = map_with_concurrency(
            dirs,
            MAX_CONCURRENT_SESSION_DISCOVERY_LOADS,
            read_dirs,
            signal.cloned(),
        )
        .await?;
        for files in dir_files {
            all_files.extend(files);
        }

        let mut candidates = stat_candidates(all_files, signal).await?;
        // mtime 降序；无 stat 的（None）当作 -inf 排最后；mtime 相同则按文件名 locale 倒序。
        candidates.sort_by(|a, b| {
            let a_mtime = a.mtime.unwrap_or(f64::NEG_INFINITY);
            let b_mtime = b.mtime.unwrap_or(f64::NEG_INFINITY);
            let delta = b_mtime - a_mtime;
            if delta.is_nan() || delta == 0.0 {
                kiana_ai::model_catalog::locale_compare(
                    &path_basename(&b.path),
                    &path_basename(&a.path),
                )
            } else if delta < 0.0 {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            }
        });

        let total_files = candidates.len() as u64;
        let loaded = Arc::new(AtomicUsize::new(0));
        let first_candidate_loaded = Arc::new(AtomicBool::new(false));
        let partial_sessions: Arc<Mutex<Vec<SessionInfo>>> = Arc::new(Mutex::new(Vec::new()));
        let progress = on_progress;
        let loaded_for_callback = Arc::clone(&loaded);
        let first_for_callback = Arc::clone(&first_candidate_loaded);
        let partial_for_callback = Arc::clone(&partial_sessions);
        // 进度发布策略（与 TS 相同）：先等索引 0 的候选完成（`first_candidate_loaded`），
        // 之后在“首个候选”“每 100 个”“最后一个”发布排序后的部分快照。
        let on_loaded: Arc<dyn Fn(Option<SessionInfo>, usize) + Send + Sync> =
            Arc::new(move |info: Option<SessionInfo>, index: usize| {
                let loaded_now = loaded_for_callback.fetch_add(1, Ordering::SeqCst) as u64 + 1;
                if index == 0 {
                    first_for_callback.store(true, Ordering::SeqCst);
                }
                let publish_partial = first_for_callback.load(Ordering::SeqCst)
                    && (index == 0
                        || loaded_now.is_multiple_of(ALL_SESSION_LIST_PUBLISH_INTERVAL)
                        || loaded_now == total_files);
                let partial_snapshot = {
                    let mut partial = partial_for_callback
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if let Some(info) = &info {
                        partial.push(info.clone());
                    }
                    publish_partial.then(|| sort_session_infos(partial.clone()))
                };
                if let Some(progress) = &progress {
                    progress(loaded_now, total_files, partial_snapshot);
                }
            });

        let results = build_session_infos_with_concurrency(candidates, on_loaded, signal).await?;
        Ok(sort_session_selections(
            results.into_iter().flatten().collect(),
        ))
    }

    /// `SessionManager.listAll(sessionDir?, onProgress?, signal?)`。
    ///
    /// 列出指定目录（非递归）中的会话，按 `modified` 降序返回；对应 TS `listAll` 的显式
    /// 目录分支。进度发布规则与 `list_sessions_from_dir` 相同（第 1 个、每 10 个、最后
    /// 一个）。同样触发 `listing_call_probe::LIST_ALL` 计数。
    ///
    /// TS: session-manager.ts#SessionManager.listAll
    pub async fn list_all_in(
        session_dir: &str,
        on_progress: Option<SessionListProgress>,
        signal: Option<&AbortScope>,
    ) -> Result<Vec<SessionInfo>, SessionListError> {
        Ok(Self::list_all_selected_in(session_dir, on_progress, signal)
            .await?
            .into_iter()
            .map(|selected| selected.info)
            .collect())
    }

    /// 指定目录的列表和扫描时身份。
    pub async fn list_all_selected_in(
        session_dir: &str,
        on_progress: Option<SessionListProgress>,
        signal: Option<&AbortScope>,
    ) -> Result<Vec<SessionSelection>, SessionListError> {
        listing_call_probe::LIST_ALL.fetch_add(1, Ordering::SeqCst);
        throw_if_aborted(signal)?;
        let dir = kiana_core::paths::normalize_path(session_dir, &Default::default());
        let sessions = list_sessions_from_dir(&dir, on_progress, signal).await?;
        Ok(sort_session_selections(sessions))
    }
}
