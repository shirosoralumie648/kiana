use std::collections::HashMap;
use std::future::Future;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kiana_ai::utils::abort::AbortScope;
use kiana_session_core::{SessionInfo, SessionListError, SessionListProgress};
use tokio::sync::oneshot::{self, error::TryRecvError};

use super::{title, tr};
use crate::cockpit::fit_line;
use crate::workbench::operations::i18n::Locale;

use super::sessions::{RequestRenderFn, SessionsLoader};

type Progress = (u64, u64, Option<Vec<SessionInfo>>);
type SessionResult = Result<Vec<SessionInfo>, SessionListError>;

pub(super) struct Load {
    abort: AbortScope,
    pub(super) progress: Arc<Mutex<Option<Progress>>>,
    pub(super) result: oneshot::Receiver<SessionResult>,
}

impl Load {
    pub(super) fn start(loader: &SessionsLoader, render: &RequestRenderFn) -> Self {
        let abort = AbortScope::new();
        let progress = Arc::new(Mutex::new(None::<Progress>));
        let render_progress = Arc::downgrade(render);
        let progress_update = Arc::clone(&progress);
        let signal = abort.clone();
        let callback: SessionListProgress = Arc::new(move |done, total, partial| {
            if signal.is_aborted() {
                return;
            }
            let mut slot = progress_update
                .lock()
                .expect("session progress lock poisoned");
            let partial = partial.or_else(|| slot.as_mut().and_then(|last| last.2.take()));
            *slot = Some((done, total, partial));
            drop(slot);
            if let Some(render) = render_progress.upgrade() {
                render();
            }
        });
        let (send, result) = oneshot::channel();
        let task = loader(Some(callback), Some(abort.clone()));
        let render = Arc::downgrade(render);
        spawn(async move {
            if send.send(task.await).is_ok()
                && let Some(render) = render.upgrade()
            {
                render();
            }
        });
        Self {
            abort,
            progress,
            result,
        }
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

fn spawn(future: impl Future<Output = ()> + Send + 'static) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(future);
    } else {
        let _ = std::thread::Builder::new().spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                runtime.block_on(future);
            }
        });
    }
}

/// Appends a forest in display order. A seen bit also handles corrupt parent cycles.
pub(super) fn session_threads(sessions: &[SessionInfo], indices: &[usize]) -> Vec<(usize, usize)> {
    let by_path: HashMap<_, _> = indices
        .iter()
        .map(|&index| (canonical(&sessions[index].path), index))
        .collect();
    let mut children = HashMap::<usize, Vec<usize>>::new();
    let mut roots = Vec::new();
    for &index in indices {
        let parent = sessions[index]
            .parent_session_path
            .as_deref()
            .filter(|path| !path.is_empty())
            .and_then(|path| by_path.get(&canonical(path)));
        if let Some(&parent) = parent {
            children.entry(parent).or_default().push(index);
        } else {
            roots.push(index);
        }
    }
    let first_walk = walk_threads(sessions.len(), roots.iter().copied(), &children);
    let mut activity: Vec<_> = sessions.iter().map(|session| session.modified).collect();
    for &(index, _) in first_walk.iter().rev() {
        if let Some(branches) = children.get(&index) {
            for &child in branches {
                activity[index] = if activity[index].is_nan() || activity[child].is_nan() {
                    f64::NAN
                } else {
                    activity[index].max(activity[child])
                };
            }
        }
    }
    let compare = |&left: &usize, &right: &usize| {
        activity[right]
            .partial_cmp(&activity[left])
            .unwrap_or(std::cmp::Ordering::Equal)
    };
    roots.sort_by(compare);
    for branches in children.values_mut() {
        branches.sort_by(compare);
    }
    walk_threads(
        sessions.len(),
        roots.into_iter().chain(indices.iter().copied()),
        &children,
    )
}

fn walk_threads(
    total: usize,
    starts: impl IntoIterator<Item = usize>,
    children: &HashMap<usize, Vec<usize>>,
) -> Vec<(usize, usize)> {
    let mut display = Vec::new();
    let mut seen = vec![false; total];
    let mut stack = Vec::new();
    for start in starts {
        stack.push((start, 0));
        while let Some((index, depth)) = stack.pop() {
            if std::mem::replace(&mut seen[index], true) {
                continue;
            }
            display.push((index, depth));
            if let Some(branches) = children.get(&index) {
                stack.extend(branches.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
    }
    display
}

pub(super) fn session_age(modified: f64, now: f64) -> String {
    let elapsed = ((now - modified) / 60_000.0).max(0.0);
    let units = [
        (525_600.0, "y"),
        (43_200.0, "mo"),
        (10_080.0, "w"),
        (1_440.0, "d"),
        (60.0, "h"),
        (1.0, "m"),
    ];
    units
        .iter()
        .find_map(|&(minutes, unit)| {
            (elapsed >= minutes).then(|| format!("{:.0}{unit}", (elapsed / minutes).floor()))
        })
        .unwrap_or_else(|| "0m".to_owned())
}

pub(super) fn canonical(path: &str) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path))
}

pub(super) fn trash_session(path: &str) -> std::io::Result<()> {
    use kiana_core::child_process::{SpawnSyncOptions, spawn_process_sync_bytes};

    match std::fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() && !metadata.is_symlink() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Session path is not a file",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let mut arguments = Vec::new();
    if path.starts_with('-') {
        arguments.push("--".to_owned());
    }
    arguments.push(path.to_owned());
    let result = spawn_process_sync_bytes("trash", &arguments, &SpawnSyncOptions::default());
    if result.status == Some(0) {
        return Ok(());
    }
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[derive(Default)]
pub(super) struct Preview {
    pub(super) open: bool,
    pending: Option<(String, oneshot::Receiver<Vec<String>>)>,
    pub(super) loaded: Option<(String, Vec<String>)>,
}

impl Preview {
    pub(super) fn sync(&mut self, selected: Option<&SessionInfo>, render: &RequestRenderFn) {
        if let Some((path, result)) = self.pending.as_mut() {
            let lines = match result.try_recv() {
                Ok(lines) => lines,
                Err(TryRecvError::Closed) => Vec::new(),
                Err(TryRecvError::Empty) => return,
            };
            self.loaded = Some((path.clone(), lines));
            self.pending = None;
        }
        let Some(session) = selected.filter(|_| self.open) else {
            return;
        };
        if self
            .loaded
            .as_ref()
            .is_none_or(|(path, _)| *path != session.path)
        {
            self.loaded = None;
            let path = session.path.clone();
            let fallback: String = session
                .all_messages_text
                .chars()
                .rev()
                .take(200)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            self.pending = Some((path.clone(), start_preview(path, fallback, render)));
        }
    }

    pub(super) fn lines(
        &self,
        selected: Option<&SessionInfo>,
        width: usize,
        locale: Locale,
    ) -> Vec<String> {
        let Some(session) = selected.filter(|_| self.open) else {
            return Vec::new();
        };
        let mut lines = vec![title(tr(locale, "Preview", "会话预览"), width)];
        match &self.loaded {
            Some((path, preview)) if *path == session.path && !preview.is_empty() => {
                lines.extend(preview.iter().map(|line| fit_line(line, width)));
            }
            Some((path, _)) if *path == session.path => {
                lines.push(fit_line(
                    tr(locale, "No preview available", "没有可用预览"),
                    width,
                ));
            }
            _ => lines.push(fit_line(
                tr(locale, "Loading preview…", "正在加载预览…"),
                width,
            )),
        }
        lines
    }
}

fn start_preview(
    path: String,
    fallback: String,
    render: &RequestRenderFn,
) -> oneshot::Receiver<Vec<String>> {
    let (send, receive) = oneshot::channel();
    let render = Arc::downgrade(render);
    let preview = move || {
        if send.is_closed() {
            return;
        }
        let lines = read_preview(Path::new(&path)).unwrap_or_default();
        let lines = if lines.is_empty() && !fallback.is_empty() {
            vec![fallback]
        } else {
            lines
        };
        if send.send(lines).is_ok()
            && let Some(render) = render.upgrade()
        {
            render();
        }
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(preview);
    } else {
        let _ = std::thread::Builder::new().spawn(preview);
    }
    receive
}

fn read_preview(path: &Path) -> std::io::Result<Vec<String>> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    let start = length.saturating_sub(1024 * 1024);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(1024 * 1024).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let complete = if start > 0 {
        text.split_once('\n').map_or("", |(_, complete)| complete)
    } else {
        text.as_ref()
    };
    let mut lines: Vec<_> = complete
        .lines()
        .rev()
        .filter_map(preview_line)
        .take(5)
        .collect();
    lines.reverse();
    Ok(lines)
}

fn preview_line(line: &str) -> Option<String> {
    let entry = kiana_json::parse(line).ok()?;
    if entry.get("type")?.as_str()? != "message" {
        return None;
    }
    let message = entry.get("message")?;
    let role = message.get("role")?.as_str()?;
    if !matches!(role, "user" | "assistant" | "toolResult") {
        return None;
    }
    let content = message.get("content")?;
    let summarize = |text: &str| text.chars().take(200).collect::<String>();
    let text = if let Some(text) = content.as_str() {
        summarize(text)
    } else {
        let parts: Vec<_> = content
            .as_array()?
            .iter()
            .filter_map(|block| match block.get("type")?.as_str()? {
                "text" => Some(summarize(block.get("text")?.as_str()?)),
                "toolCall" => Some(format!("[{}]", block.get("name")?.as_str()?)),
                _ => None,
            })
            .collect();
        summarize(&parts.join(" "))
    };
    (!text.trim().is_empty()).then(|| format!("{role} · {text}"))
}
