//! A local, read-only snapshot. No patch text enters the transcript or a model request.
use super::{Hits, Target, Theme, Ui, matches_key};
use crate::terminal_ui::style::*;
use kiana_session::integrations::git::{
    GitDiff, GitDiffScope, GitError, GitOutput, GitRunner, SystemGitRunner, collect_git_diff,
};
use kiana_tui::text::visible_width;
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const SCOPES: [(GitDiffScope, &str, &str); 3] = [
    (GitDiffScope::All, "1", "全部"),
    (GitDiffScope::Working, "2", "未暂存"),
    (GitDiffScope::Staged, "3", "已暂存"),
];

// Keep Unicode file names readable in the panel only. Use the same runner
// and limits as the Git tools, without changing repository configuration.
struct ReviewGit;

#[async_trait::async_trait]
impl GitRunner for ReviewGit {
    async fn run(
        &self,
        cwd: &Path,
        args: &[&str],
        max_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<GitOutput, GitError> {
        let mut display = vec!["-c", "core.quotePath=false"];
        display.extend_from_slice(args);
        SystemGitRunner::default()
            .run(cwd, &display, max_bytes, cancel)
            .await
    }
}

pub(super) struct View {
    scope: usize,
    cancel: CancellationToken,
    job: Option<JoinHandle<Result<GitDiff, GitError>>>,
    patch: String,
    note: String,
    width: usize,
    rows: Vec<(Ink, String)>,
    files: Vec<usize>,
    targets: Vec<Option<(String, usize)>>,
    offset: usize,
    page: usize,
}

impl Drop for View {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl View {
    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.job.as_ref().map(|_| now + Duration::from_millis(25))
    }

    fn start(cwd: String, scope: usize) -> Self {
        let cancel = CancellationToken::new();
        let signal = cancel.clone();
        let job = tokio::task::spawn_local(async move {
            collect_git_diff(
                &ReviewGit,
                Path::new(&cwd),
                SCOPES[scope].0,
                Some("."),
                None,
                &signal,
            )
            .await
        });
        Self {
            scope,
            cancel,
            job: Some(job),
            patch: String::new(),
            note: "正在读取 Git 改动…".into(),
            width: 0,
            rows: Vec::new(),
            files: Vec::new(),
            targets: Vec::new(),
            offset: 0,
            page: 1,
        }
    }

    pub(super) async fn poll(&mut self) -> bool {
        let Some(job) = self.job.take_if(|job| job.is_finished()) else {
            return false;
        };
        let result = job.await;
        self.note = match result {
            Ok(Ok(diff)) => {
                self.patch = diff.text;
                if diff.truncated {
                    "差异过长，仅显示开头".into()
                } else if self.patch.is_empty() {
                    "当前范围没有已跟踪文件的改动".into()
                } else {
                    String::new()
                }
            }
            Ok(Err(GitError::NotARepository)) => "当前目录不在 Git 仓库中".into(),
            Ok(Err(GitError::TimedOut)) => "读取 Git 差异超时，按 R 重试".into(),
            _ => "无法读取差异，请检查 Git 和仓库权限".into(),
        };
        self.width = 0;
        true
    }

    fn layout(&mut self, width: usize) {
        if self.width == width {
            return;
        }
        let mut rows = Vec::new();
        self.files.clear();
        self.targets.clear();
        for line in self.patch.lines() {
            let header = line.starts_with("diff --git ");
            if header {
                self.files.push(rows.len());
                self.targets.push(None);
            } else if let Some(last) = self.targets.last_mut() {
                if last.is_none()
                    && let Some(path) = line.strip_prefix("+++ b/")
                {
                    *last = Some((path.trim_end_matches('\t').to_owned(), 0));
                } else if line.starts_with("@@ ")
                    && let Some((_, num)) = last
                    && *num == 0
                {
                    *num = line
                        .split_whitespace()
                        .nth(2)
                        .and_then(|s| s.strip_prefix('+'))
                        .and_then(|s| s.split(',').next()?.parse().ok())
                        .unwrap_or(1)
                        .max(1);
                }
            }
            let tone = match line.chars().next() {
                _ if header => Strong,
                Some('+') => Mint,
                Some('-') => Red,
                Some('@') => Blue,
                Some(' ') => Text,
                _ => Hint,
            };
            rows.extend(wrap(line, width).into_iter().map(|s| (tone, s)));
        }
        if rows.is_empty() {
            rows.push((Hint, self.note.clone()));
        }
        self.width = width;
        self.rows = rows;
    }

    pub(super) fn scroll(&mut self, up: bool, count: usize) {
        self.offset = if up {
            self.offset.saturating_sub(count)
        } else {
            self.offset
                .saturating_add(count)
                .min(self.offset.max(self.rows.len().saturating_sub(self.page)))
        };
    }

    fn jump(&mut self, next: bool) {
        if next {
            if let Some(at) = self.files.iter().find(|&&at| at > self.offset) {
                self.offset = *at;
            }
        } else {
            self.offset = self
                .files
                .iter()
                .rev()
                .copied()
                .find(|&at| at < self.offset)
                .unwrap_or(0);
        }
    }

    fn body(&self, t: Theme) -> impl Iterator<Item = String> + '_ {
        self.rows
            .iter()
            .skip(self.offset)
            .take(self.page)
            .map(move |(tone, line)| format!(" {}", t.ink(*tone, line)))
    }

    fn render(
        &mut self,
        t: Theme,
        cols: usize,
        height: usize,
        mouse: bool,
        activity: &str,
        hits: &mut Hits<Target>,
    ) -> String {
        let w = cols.saturating_sub(1);
        let full = height >= 6;
        let extra = usize::from(full && height >= 8);
        self.page = height.saturating_sub(2 + usize::from(full) + extra).max(1);
        self.layout(w.saturating_sub(2).max(2));
        self.offset = self.offset.min(self.rows.len().saturating_sub(1));
        hits.wheel(0, 0, w, height, Target::Diff);
        let mut lines = Vec::new();
        if full {
            let mut title = format!(" {}  ·  当前目录已跟踪文件", t.ink(Strong, "Git 改动"));
            if !self.patch.is_empty() && !self.note.is_empty() {
                title = format!(
                    " {}  ·  {}",
                    t.ink(Strong, "Git 改动"),
                    t.ink(Peach, &self.note)
                );
            }
            let count = if self.files.is_empty() {
                String::new()
            } else {
                format!(
                    "{} 个文件   {}/{} ",
                    self.files.len(),
                    (self.offset + self.page).min(self.rows.len()),
                    self.rows.len()
                )
            };
            lines.push(pair(&title, &t.ink(Hint, &count), w));
        }
        let mut tabs = String::new();
        for (index, (_, key, label)) in SCOPES.iter().enumerate() {
            let name = format!(" {key} {label} ");
            let button = if self.scope == index {
                t.paper(Accent, &t.ink(Inverse, &format!("[{key} {label}]")))
            } else {
                t.ink(Hint, &name)
            };
            hits.row(
                visible_width(&tabs),
                lines.len(),
                visible_width(&button),
                Target::Key(key),
            );
            tabs.push_str(&button);
        }
        lines.push(pair(&tabs, &t.ink(Peach, activity), w));
        if extra != 0 {
            lines.push(t.rule(w))
        }
        for (index, &at) in self.files.iter().enumerate() {
            if (self.offset..self.offset + self.page).contains(&at) && self.targets[index].is_some()
            {
                hits.row(
                    0,
                    lines.len() + at - self.offset,
                    w,
                    Target::DiffFile(index),
                );
            }
        }
        lines.extend(self.body(t));
        lines.resize(height.saturating_sub(1), String::new());
        let mut bar = String::new();
        let mut add = |key, label, value| {
            let button = t.key(key, label);
            let x = visible_width(&bar);
            let length = visible_width(&button);
            if x + length <= w {
                hits.row(x, lines.len(), length, Target::Key(value));
                bar.push_str(&button);
                bar.push_str("   ");
            }
        };
        add("Esc", "返回", "\x1b");
        add("R", "刷新", "r");
        add("Ctrl+\\", if mouse { "选字" } else { "恢复点击" }, "\x1c");
        if self.files.len() > 1 {
            add("P", "上一文件", "p");
            add("N", "下一文件", "n");
        }
        add("Enter", "预览", "\r");
        lines.push(pair(&bar, &t.ink(Hint, "↑↓ 滚动   Tab 切换范围 "), w));
        t.frame(&lines, cols, height, None)
    }
}

impl Ui {
    pub(super) fn render_diff(
        &mut self,
        cols: usize,
        rows: usize,
        mouse_enabled: bool,
    ) -> Option<String> {
        let view = self.diff.as_mut()?;
        let activity = if self.events.active() || !self.steering.is_empty() {
            "任务进行中  ·  R 刷新快照 "
        } else if !self.queue.is_empty() {
            "排队消息未发送 "
        } else {
            ""
        };
        Some(view.render(
            self.theme,
            cols,
            rows,
            mouse_enabled,
            activity,
            &mut self.hits,
        ))
    }

    pub(super) fn show_diff(&mut self, arg: &str) -> Result<(), String> {
        let scope = match arg {
            "" | "all" => 0,
            "working" => 1,
            "staged" => 2,
            _ => return Err("用法  /diff [all | working | staged]".into()),
        };
        self.diff = Some(View::start(self.cwd.clone(), scope));
        Ok(())
    }

    pub(super) async fn diff_preview(&mut self, index: Option<usize>) -> Result<(), String> {
        let view = self.diff.as_mut().ok_or("差异未打开。")?;
        let index = index.unwrap_or_else(|| {
            view.files
                .partition_point(|&at| at <= view.offset)
                .saturating_sub(1)
        });
        let Some((path, line)) = view.targets.get(index).and_then(Clone::clone) else {
            view.note = "无法预览已删除文件或二进制差异。".into();
            return Ok(());
        };
        if let Err(note) = self.open_location(&path, line).await
            && let Some(view) = &mut self.diff
        {
            view.note = note;
        }
        Ok(())
    }

    pub(super) fn diff_key(&mut self, key: &str) {
        let view = self
            .diff
            .as_mut()
            .expect("input dispatch checked that the diff is open");
        let is = |k| matches_key(key, k);
        let selected = if is("tab") || is("right") {
            Some((view.scope + 1) % 3)
        } else if is("left") || is("shift+tab") {
            Some((view.scope + 2) % 3)
        } else if matches!(key, "r" | "R") {
            Some(view.scope)
        } else {
            SCOPES.iter().position(|(_, digit, _)| key == *digit)
        };
        if let Some(index) = selected {
            self.diff = Some(View::start(self.cwd.clone(), index));
        } else if is("escape") || is("ctrl+c") || key == "q" {
            self.diff = None;
        } else if is("up") || is("down") {
            view.scroll(is("up"), 1);
        } else if is("pageUp") || is("pageDown") {
            view.scroll(is("pageUp"), view.page);
        } else if is("home") || is("end") {
            view.scroll(is("home"), usize::MAX)
        } else if matches!(key, "n" | "p" | "N" | "P") {
            view.jump(key.eq_ignore_ascii_case("n"));
        }
    }
}
