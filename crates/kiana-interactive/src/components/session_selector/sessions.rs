use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use kiana_ai::utils::abort::AbortScope;
use kiana_config::keybindings::KeybindingsManager;
use kiana_json::js_trim;
use kiana_session_core::{SessionInfo, SessionListError, SessionListProgress};
use kiana_tui::components::input::Input;
use kiana_tui::tui::{Component, Focusable};
use kiana_tui::ui_kit::keybinding_hints::{format_key_text, key_text};
use tokio::sync::oneshot::error::TryRecvError;

use super::Locale;
use super::session_data::{Load, Preview, canonical, session_age, session_threads, trash_session};
use super::{
    List, binding, edit_input, edit_lines, hints, hints_with, list_motion, submit, title, tr,
};
use crate::components::fit_line;
use crate::components::session_selector_search::{NameFilter, SortMode, filter_and_sort_sessions};

pub type RequestRenderFn = Arc<dyn Fn() + Send + Sync>;
pub type SessionLoaderFuture =
    Pin<Box<dyn Future<Output = Result<Vec<SessionInfo>, SessionListError>> + Send + 'static>>;
pub type SessionsLoader = Arc<
    dyn Fn(Option<SessionListProgress>, Option<AbortScope>) -> SessionLoaderFuture + Send + Sync,
>;
pub type RenameSessionFn = Box<dyn FnMut(&str, &str)>;
pub type StringCallback = Box<dyn FnMut(&str)>;
pub type VoidCallback = Box<dyn FnMut()>;

#[derive(Default)]
pub struct SessionSelectorOptions {
    pub rename_session: Option<RenameSessionFn>,
    pub show_rename_hint: Option<bool>,
    pub keybindings: Option<KeybindingsManager>,
}

enum Prompt {
    Rename(String, Box<Input>),
    Delete(String),
}

/// The history browser shared by the cockpit and the standalone CLI session picker.
pub struct SessionSelectorComponent {
    loaders: [SessionsLoader; 2],
    load: Option<Load>,
    sessions: Vec<SessionInfo>,
    other_scope: Option<Vec<SessionInfo>>,
    depth: HashMap<usize, usize>,
    request_render: RequestRenderFn,
    select: StringCallback,
    cancel: VoidCallback,
    rename: Option<RenameSessionFn>,
    rename_hint: bool,
    current: Option<PathBuf>,
    origin: usize,
    sort: SortMode,
    names: NameFilter,
    show_paths: bool,
    keys: KeybindingsManager,
    prompt: Option<Prompt>,
    progress: Option<(u64, u64)>,
    status: Option<String>,
    preview: Preview,
    list: List,
    locale: Locale,
    focused: bool,
    settled: bool,
    preferred_path: Option<String>,
}

impl SessionSelectorComponent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        current: SessionsLoader,
        all: SessionsLoader,
        select: StringCallback,
        cancel: VoidCallback,
        _on_exit: VoidCallback,
        request_render: RequestRenderFn,
        options: SessionSelectorOptions,
        current_session_path: Option<String>,
    ) -> Self {
        let locale = Locale::default();
        let load = Some(Load::start(&current, &request_render));
        Self {
            loaders: [current, all],
            load,
            sessions: Vec::new(),
            other_scope: None,
            depth: HashMap::new(),
            request_render,
            select,
            cancel,
            rename_hint: options
                .show_rename_hint
                .unwrap_or(options.rename_session.is_some()),
            rename: options.rename_session,
            current: current_session_path.as_deref().map(canonical),
            origin: 0,
            sort: SortMode::Threaded,
            names: NameFilter::All,
            show_paths: false,
            keys: options
                .keybindings
                .unwrap_or_else(KeybindingsManager::create_default),
            prompt: None,
            progress: None,
            status: None,
            preview: Preview::default(),
            list: List::new(17, locale),
            locale,
            focused: false,
            settled: false,
            preferred_path: None,
        }
    }

    /// Set the language and row budget for a standalone picker.
    pub fn with_display(mut self, language: &str, height: usize) -> Self {
        let locale = match language {
            "zh" | "zh-CN" => Locale::ZhCn,
            _ => Locale::En,
        };
        self.list = List::new(height, locale);
        self.locale = locale;
        self
    }

    fn selected(&self) -> Option<&SessionInfo> {
        self.list
            .current()
            .and_then(|index| self.sessions.get(index))
    }

    fn refresh(&mut self, selected: Option<&str>) {
        let query = self.list.input.get_value();
        let indices: HashMap<_, _> = self
            .sessions
            .iter()
            .enumerate()
            .map(|(index, item)| (std::ptr::from_ref(item), index))
            .collect();
        let mut entries: Vec<_> =
            filter_and_sort_sessions(&self.sessions, query, self.sort, self.names)
                .iter()
                .map(|session| indices[&std::ptr::from_ref(*session)])
                .collect();
        self.depth.clear();
        if self.sort == SortMode::Threaded && js_trim(query).is_empty() {
            let threads = session_threads(&self.sessions, &entries);
            entries = threads.iter().map(|&(index, _)| index).collect();
            self.depth.extend(threads);
        }
        self.list.replace(
            entries,
            selected.and_then(|path| self.sessions.iter().position(|item| item.path == path)),
        );
    }

    fn replace_sessions(&mut self, sessions: Vec<SessionInfo>) {
        let path = self
            .preferred_path
            .clone()
            .or_else(|| self.selected().map(|session| session.path.clone()));
        self.sessions = sessions;
        self.refresh(path.as_deref());
    }

    fn reload(&mut self, preserve: bool) {
        if preserve {
            self.preferred_path = self.selected().map(|session| session.path.clone());
        } else {
            self.preferred_path = None;
            self.replace_sessions(Vec::new());
            self.preview.loaded = None;
        }
        self.progress = None;
        self.load = Some(Load::start(
            &self.loaders[self.origin],
            &self.request_render,
        ));
    }

    fn switch_scope(&mut self) {
        let cached = self.other_scope.take();
        let complete = self.load.is_none();
        let previous = std::mem::take(&mut self.sessions);
        self.other_scope = (complete && self.status.is_none()).then_some(previous);
        self.origin = 1 - self.origin;
        self.status = None;
        self.progress = None;
        self.preferred_path = None;
        self.preview.loaded = None;
        if let Some(cached) = cached {
            self.load = None;
            self.sessions = cached;
            self.refresh(None);
        } else {
            self.reload(false);
        }
    }

    fn sync(&mut self) {
        if let Some(load) = &mut self.load {
            match load.result.try_recv() {
                Ok(result) => {
                    self.progress = None;
                    self.load = None;
                    match result {
                        Ok(sessions) => self.replace_sessions(sessions),
                        Err(error) => self.status = Some(error.to_string()),
                    }
                    self.preferred_path = None;
                }
                Err(TryRecvError::Closed) => {
                    self.progress = None;
                    self.load = None;
                    self.status =
                        Some(tr(self.locale, "Could not load sessions", "无法加载会话").to_owned());
                }
                Err(TryRecvError::Empty) => {
                    let progress = load
                        .progress
                        .lock()
                        .expect("session progress lock poisoned")
                        .take();
                    if let Some((done, total, partial)) = progress {
                        self.progress = Some((done, total));
                        if let Some(sessions) = partial {
                            self.replace_sessions(sessions);
                        }
                    }
                }
            }
        }
        let selected = self
            .list
            .current()
            .and_then(|index| self.sessions.get(index));
        self.preview.sync(selected, &self.request_render);
    }

    fn app_key(&self, data: &str, key: &str) -> bool {
        self.keys.matches(data, key)
    }

    fn active(&self, path: &str) -> bool {
        self.current
            .as_ref()
            .is_some_and(|current| path == current.to_string_lossy() || *current == canonical(path))
    }

    fn toggle_preview(&mut self) {
        if self.selected().is_some() {
            self.preview.open = !self.preview.open;
            self.preview.loaded = None;
        }
    }

    fn begin_delete(&mut self) {
        let Some(path) = self.selected().map(|session| session.path.clone()) else {
            return;
        };
        if self.active(&path) {
            self.status = Some(
                tr(
                    self.locale,
                    "Cannot delete the currently active session",
                    "无法删除正在使用的会话",
                )
                .to_owned(),
            );
        } else {
            self.prompt = Some(Prompt::Delete(path));
        }
    }

    fn handle_prompt(&mut self, data: &str) {
        if binding(data, "tui.select.cancel") {
            self.prompt = None;
            return;
        }
        if !submit(data) {
            if let Some(Prompt::Rename(_, input)) = &mut self.prompt {
                input.handle_input(data);
            }
            return;
        }
        match self.prompt.take() {
            Some(Prompt::Rename(path, input)) => {
                let name = js_trim(input.get_value());
                if name.is_empty() {
                    self.prompt = Some(Prompt::Rename(path, input));
                } else if let Some(rename) = &mut self.rename {
                    rename(&path, name);
                    self.other_scope = None;
                    self.reload(true);
                }
            }
            Some(Prompt::Delete(path)) => {
                if self.active(&path) {
                    self.status = Some(
                        tr(
                            self.locale,
                            "Cannot delete the currently active session",
                            "无法删除正在使用的会话",
                        )
                        .to_owned(),
                    );
                    return;
                }
                self.status = Some(match trash_session(&path) {
                    Ok(()) => {
                        self.other_scope = None;
                        self.sessions.retain(|session| session.path != path);
                        self.refresh(None);
                        self.reload(false);
                        tr(self.locale, "Session deleted", "会话已删除").to_owned()
                    }
                    Err(error) => format!(
                        "{} · {error}",
                        tr(self.locale, "Could not delete session", "无法删除会话")
                    ),
                });
            }
            None => {}
        }
    }

    fn heading(&self) -> String {
        let heading = tr(self.locale, "Switch session", "切换会话");
        let scope = if self.origin == 0 {
            tr(self.locale, "Current folder", "当前目录")
        } else {
            tr(self.locale, "All sessions", "所有会话")
        };
        let order = match self.sort {
            SortMode::Threaded => tr(self.locale, "Threaded", "按分支"),
            SortMode::Recent => tr(self.locale, "Recent", "按时间"),
            SortMode::Relevance => tr(self.locale, "Relevance", "按相关度"),
        };
        let named = if self.names == NameFilter::Named {
            tr(self.locale, " · Named only", " · 仅命名")
        } else {
            ""
        };
        format!("{heading} · {scope} · {order}{named}")
    }

    fn render_prompt(&mut self, width: usize) -> Option<Vec<String>> {
        match self.prompt.as_mut()? {
            Prompt::Rename(_, input) => Some(edit_lines(
                input,
                tr(self.locale, "Rename Session", "重命名会话"),
                width,
                self.locale,
            )),
            Prompt::Delete(path) => {
                let heading = tr(self.locale, "Delete session?", "删除会话？");
                let mut lines = vec![title(heading, width), fit_line(path, width)];
                lines.extend(hints(
                    &[(
                        "tui.select.confirm/tui.select.cancel",
                        tr(self.locale, "confirm/cancel", "确认/取消"),
                    )],
                    width,
                ));
                Some(lines)
            }
        }
    }

    fn render_hints(&self, width: usize) -> Vec<String> {
        let locale = self.locale;
        let mut items = vec![
            ("tui.input.tab", tr(locale, "scope", "范围")),
            ("app.session.toggleSort", tr(locale, "sort", "排序")),
            (
                "app.session.toggleNamedFilter",
                tr(locale, "named", "仅命名"),
            ),
            ("app.session.togglePath", tr(locale, "paths", "路径")),
            (
                "app.session.preview/tui.editor.cursorRight",
                tr(locale, "preview", "预览"),
            ),
            ("app.session.delete", tr(locale, "delete", "删除")),
        ];
        if self.rename_hint {
            items.push(("app.session.rename", tr(locale, "rename", "重命名")));
        }
        hints_with(&items, width, |key| {
            if key.starts_with("app.") {
                format_key_text(&self.keys.get_keys(key).join("/"), Default::default())
            } else {
                key_text(key)
            }
        })
    }
}

impl Component for SessionSelectorComponent {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.sync();
        if let Some(prompt) = self.render_prompt(width) {
            return prompt;
        }
        let heading = self.heading();
        let narrow_preview = self.preview.open && width < 80;
        let mut lines = if narrow_preview {
            vec![title(&heading, width)]
        } else {
            let page = if self.preview.open {
                self.list.page.saturating_sub(5).max(1)
            } else {
                self.list.page
            };
            let sessions = &self.sessions;
            let depth = &self.depth;
            let show_paths = self.show_paths;
            let show_cwd = self.origin == 1;
            let current = self.current.as_ref();
            let active = tr(self.locale, " (active)", "（当前）");
            let now = chrono::Utc::now().timestamp_millis() as f64;
            self.list.render(width, &heading, page, |index| {
                let session = &sessions[index];
                let indent = depth.get(&index).copied().unwrap_or(0);
                let tree = if indent == 0 {
                    String::new()
                } else {
                    format!(
                        "{}└ ",
                        "  ".repeat(indent.saturating_sub(1).min(width.saturating_sub(20) / 2))
                    )
                };
                let label = session
                    .name
                    .as_deref()
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&session.first_message);
                let mut line = format!("{tree}{label}");
                if current.is_some_and(|current| session.path == current.to_string_lossy()) {
                    line.push_str(active);
                }
                if show_paths {
                    line.push_str(&format!(" · {}", session.path));
                } else if show_cwd && !session.cwd.is_empty() {
                    line.push_str(&format!(" · {}", session.cwd));
                }
                if width >= 45 {
                    let metadata = format!(
                        "{} · {}",
                        session.message_count,
                        session_age(session.modified, now)
                    );
                    let metadata_width = kiana_tui::text::visible_width(&metadata);
                    let label = fit_line(&line, width.saturating_sub(metadata_width + 4));
                    format!("{label}  {metadata}")
                } else {
                    line
                }
            })
        };
        if self.load.is_some() {
            let mut status = tr(self.locale, "Loading sessions…", "正在加载会话…").to_owned();
            if let Some((done, total)) = self.progress {
                status.push_str(&format!(" {done}/{total}"));
            }
            lines.push(fit_line(&status, width));
        } else if self.list.entries.is_empty() {
            lines.push(fit_line(
                tr(self.locale, "No matching sessions", "没有匹配会话"),
                width,
            ));
        }
        if let Some(status) = &self.status {
            lines.push(fit_line(status, width));
        }
        lines.extend(self.preview.lines(self.selected(), width, self.locale));
        lines.extend(self.render_hints(width));
        if !narrow_preview {
            lines.push(fit_line(
                tr(
                    self.locale,
                    "re:<pattern> regex · \"phrase\" exact",
                    "re:<表达式> 正则 · \"短语\" 精确匹配",
                ),
                width,
            ));
        }
        lines
    }

    fn handle_input(&mut self, data: &str) {
        if self.settled {
            return;
        }
        self.sync();
        if self.prompt.is_some() {
            self.handle_prompt(data);
            return;
        }
        if binding(data, "tui.input.tab") {
            self.switch_scope();
        } else if self.app_key(data, "app.session.toggleSort") {
            self.sort = match self.sort {
                SortMode::Threaded => SortMode::Recent,
                SortMode::Recent => SortMode::Relevance,
                SortMode::Relevance => SortMode::Threaded,
            };
            self.refresh(None);
        } else if self.app_key(data, "app.session.toggleNamedFilter") {
            self.names = if self.names == NameFilter::All {
                NameFilter::Named
            } else {
                NameFilter::All
            };
            self.refresh(None);
        } else if self.app_key(data, "app.session.togglePath") {
            self.show_paths = !self.show_paths;
        } else if self.app_key(data, "app.session.rename") && self.rename.is_some() {
            if let Some(session) = self.selected() {
                self.prompt = Some(Prompt::Rename(
                    session.path.clone(),
                    Box::new(edit_input(
                        session.name.as_deref().unwrap_or(""),
                        self.focused,
                    )),
                ));
            }
        } else if self.app_key(data, "app.session.delete") {
            self.begin_delete();
        } else if self.app_key(data, "app.session.deleteNoninvasive") {
            if self.list.input.get_value().is_empty() {
                self.begin_delete();
            } else if self.list.search(data) {
                self.refresh(None);
            }
        } else if binding(data, "tui.editor.cursorRight")
            && (self.list.input.get_value().is_empty() || self.preview.open)
        {
            self.toggle_preview();
        } else if let Some((offset, _)) = list_motion(data, self.list.page) {
            self.list.move_selection(offset, false);
        } else if binding(data, "tui.select.cancel") {
            self.load = None;
            self.settled = true;
            (self.cancel)();
        } else if submit(data) {
            if let Some(path) = self.selected().map(|session| session.path.clone()) {
                self.load = None;
                self.settled = true;
                (self.select)(&path);
            }
        } else if self.app_key(data, "app.session.preview") {
            self.toggle_preview();
        } else if self.list.search(data) {
            self.refresh(None);
        }
        self.sync();
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

impl Focusable for SessionSelectorComponent {
    fn focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.list.input.set_focused(focused);
        if let Some(Prompt::Rename(_, input)) = &mut self.prompt {
            input.set_focused(focused);
        }
    }
}
