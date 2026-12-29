//! Project filename completion. Search on a blocking worker so a large tree
//! never holds up typing, approval or interrupt. A result owns its query.
use super::path_scan::{Index, ResultSet};
use super::*;
use kiana_tui::text::get_grapheme_segmenter;
use std::path::Path;
use std::sync::Arc;
use tokio::task::JoinHandle;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Reference,
    Command,
}

/// 把路径变成 shell 里能直接用的一个词。
fn shell_word(path: &str) -> String {
    let safe = !path.is_empty()
        && path.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '_' | '.' | '/' | '-' | '+' | '=' | ':' | '@' | '%' | ',')
        });
    if safe {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

/// 命令里正在输入的路径词元；只补全光标在末尾时的参数。
fn bash_token(editor: &Editor) -> Option<&str> {
    if !editor.at_end() {
        return None;
    }
    let text = editor.text.as_str();
    if text.is_empty() || text.ends_with(char::is_whitespace) {
        return None;
    }
    let token = text.rsplit(char::is_whitespace).next()?;
    if token.is_empty() {
        return None;
    }
    // 第一个词是命令本身，不补全路径，除非它明确写了路径前缀。
    if text.trim_start() == token && !token.contains('/') {
        return None;
    }
    Some(token)
}

fn token(editor: &Editor, kind: Kind) -> Option<&str> {
    match kind {
        Kind::Reference => editor.reference(),
        Kind::Command => bash_token(editor),
    }
}

fn valid_reference(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && !s.starts_with(['~', '/', '\\', '"'])
        && !s.split('/').any(|v| v == "..")
}

fn valid_command(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && !s.starts_with(['~', '/', '\\', '"', '\'', '-'])
        && !s.chars().any(char::is_control)
        && !s.split('/').any(|v| v == "..")
}

pub(super) fn choice_for(path: &str, kind: Kind) -> Choice {
    let id = match kind {
        Kind::Reference if path.contains(char::is_whitespace) => format!("@\"{path}\""),
        Kind::Reference => format!("@{path}"),
        Kind::Command => shell_word(path),
    };
    Choice::new(id, path, "")
}
#[derive(Default)]
pub(super) struct Paths {
    pub(super) index: Option<Arc<Index>>,
    pub(super) pending: Option<JoinHandle<ResultSet>>,
    pub(super) query: Option<String>,
    pub(super) kind: Option<Kind>,
    pub(super) since: Option<Instant>,
    pub(super) items: Vec<Choice>,
    pub(super) selected: usize,
    pub(super) dismissed: bool,
    pub(super) searched: usize,
    seen: Option<(Option<String>, bool, usize)>,
}

impl Paths {
    pub(super) fn dismiss(&mut self) {
        self.since = None;
        self.items.clear();
        self.selected = 0;
        self.dismissed = true;
        self.seen = None;
    }

    pub(super) fn status(&self) -> Option<String> {
        self.index.as_deref().and_then(Index::status)
    }

    /// 菜单看得见的三种状态：状态行、是否激活、条目数。用来判断一次 poll 是否改了画面。
    pub(super) fn visibility(&self, editor: &Editor, kind: Kind) -> (Option<String>, bool, usize) {
        (self.status(), self.active(editor, kind), self.items.len())
    }

    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        if self.pending.is_some() {
            return Some(now + Duration::from_millis(25));
        }
        if let Some(since) = self.since {
            return Some(since + Duration::from_millis(70));
        }
        let index = self.index.as_ref()?;
        if self.dismissed || self.query.is_none() {
            return None;
        }
        if index.scanned_count() > self.searched || !index.is_finished() {
            return Some(now + Duration::from_millis(50));
        }
        None
    }

    pub(super) fn active(&self, editor: &Editor, kind: Kind) -> bool {
        self.kind == Some(kind)
            && self.query.as_deref() == token(editor, kind)
            && !self.dismissed
            && (!self.items.is_empty() || self.status().is_some())
    }
}

impl Drop for Paths {
    fn drop(&mut self) {
        if let Some(index) = self.index.take() {
            index.cancel();
        }
    }
}

impl Ui {
    fn path_kind(&self) -> Kind {
        if self.bash.mode {
            Kind::Command
        } else {
            Kind::Reference
        }
    }

    pub(super) async fn poll_paths(&mut self) -> bool {
        if !self.local_project {
            return false;
        }
        let kind = self.path_kind();
        let before = self
            .paths
            .seen
            .clone()
            .unwrap_or_else(|| self.paths.visibility(&self.draft, kind));
        let query = (!self.overlay_open() && !self.draft.rejected)
            .then(|| match kind {
                Kind::Reference => self.draft.reference().filter(|s| valid_reference(s)),
                Kind::Command => bash_token(&self.draft).filter(|s| valid_command(s)),
            })
            .flatten()
            .map(str::to_owned);
        let state = &mut self.paths;
        let mut changed = false;
        let next_kind = query.as_ref().map(|_| kind);
        if state.query != query || state.kind != next_kind {
            changed = !state.items.is_empty();
            state.dismiss();
            state.query = query;
            state.kind = next_kind;
            state.dismissed = false;
            state.searched = 0;
            state.since = state.query.as_ref().map(|_| Instant::now());
        }
        if state.query.is_some()
            && state
                .index
                .as_ref()
                .is_none_or(|index| index.root != self.cwd)
        {
            if let Some(old) = state.index.take() {
                old.cancel();
            }
            state.index = Some(Index::spawn(Path::new(&self.cwd)));
            state.searched = 0;
            state.since = Some(Instant::now());
        }
        if state.pending.as_ref().is_some_and(|job| job.is_finished())
            && let Ok(result) = state.pending.take().unwrap().await
        {
            let same_index = state
                .index
                .as_ref()
                .is_some_and(|index| Arc::ptr_eq(index, &result.index));
            if same_index
                && state.query.as_deref() == Some(result.query.as_str())
                && state.kind == Some(result.kind)
                && !state.dismissed
            {
                state.items = result.choices;
                state.searched = result.scanned;
                state.since = None;
                changed = true;
            }
        }
        if state.pending.is_none()
            && !state.dismissed
            && let (Some(query), Some(index)) = (state.query.clone(), state.index.clone())
        {
            let debounced = state
                .since
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(70));
            let grew = index.scanned_count() > state.searched;
            if debounced || (state.since.is_none() && grew) {
                let search_kind = state.kind.unwrap_or(Kind::Reference);
                let scanned = index.scanned_count();
                state.since = None;
                state.pending = Some(tokio::task::spawn_blocking(move || {
                    let choices = index.search(&query, search_kind);
                    ResultSet {
                        query,
                        kind: search_kind,
                        index,
                        choices,
                        scanned,
                    }
                }));
            }
        }
        let after = self.paths.visibility(&self.draft, kind);
        let changed = changed || before != after;
        self.paths.seen = Some(after);
        changed
    }

    pub(super) fn path_cap(&self, rows: usize) -> usize {
        if rows < 9 || !self.paths.active(&self.draft, self.path_kind()) {
            return 0;
        }
        let status = usize::from(self.paths.status().is_some());
        let menu = (rows / 5).clamp(1, 4).min(self.paths.items.len());
        (menu + status).max(1)
    }

    pub(super) fn path_rows(
        &self,
        w: usize,
        cap: usize,
        before: &mut Vec<String>,
        hits: &mut Hits<Target>,
    ) {
        let state = &self.paths;
        if cap == 0 {
            return;
        }
        let mut left = cap;
        if let Some(status) = state.status() {
            let line = crate::terminal_ui::style::clip(&status, w);
            before.push(self.theme.ink(crate::terminal_ui::style::Hint, &line));
            left -= 1;
        }
        if left == 0 || state.items.is_empty() {
            return;
        }
        let top = before.len();
        let menu = menu::choices(self.theme, &state.items, state.selected, w, left);
        hits.choices(
            top,
            state.selected,
            state.items.len(),
            menu.len(),
            Target::Path,
        );
        hits.wheel(0, top, w, menu.len(), Target::PathMenu);
        before.extend(menu);
    }

    pub(super) fn insert_path(&mut self, i: usize) {
        let kind = self.path_kind();
        if !self.paths.active(&self.draft, kind) {
            return;
        }
        let Some(choice) = self.paths.items.get(i).cloned() else {
            return;
        };
        match kind {
            Kind::Reference => self.draft.insert_reference(&choice.id),
            Kind::Command => {
                if let Some(token) = bash_token(&self.draft).map(str::to_owned) {
                    let count = get_grapheme_segmenter().segment(&token).count();
                    for _ in 0..count {
                        self.draft.key("backspace");
                    }
                }
                let settings = self.session.settings_manager().get_paste_settings();
                self.draft.paste_chat(&format!("{} ", choice.id), settings);
            }
        }
        self.paths.dismiss();
        self.recalled = None;
    }

    pub(super) fn step_path(&mut self, forward: bool) {
        let s = &mut self.paths;
        s.selected = menu::cycle(s.selected, s.items.len(), forward);
    }

    pub(super) fn path_key(&mut self, key: &str, rows: usize) -> bool {
        let kind = self.path_kind();
        if rows < 9 || !self.paths.active(&self.draft, kind) {
            return false;
        }
        if matches_key(key, "escape") {
            self.paths.dismiss();
        } else if self.paths.items.is_empty() {
            return false;
        } else if matches_key(key, "up") || matches_key(key, "down") {
            self.step_path(matches_key(key, "down"));
        } else if matches_key(key, "tab")
            || matches_key(key, "right") && self.draft.at_end()
            || kind == Kind::Reference && matches_key(key, "enter")
        {
            self.insert_path(self.paths.selected);
        } else {
            return false;
        }
        true
    }

    pub(super) fn path_hint(&self, w: usize, hits: &mut Hits<Target>, y: usize) -> String {
        let keys =
            if self.paths.active(&self.draft, self.path_kind()) && self.draft.at_end() && w >= 43 {
                "Enter / Tab / → 插入   ↑↓ 选择   Esc 收起"
            } else {
                "Enter / Tab 插入"
            };
        hits.shortcuts(0, y, keys, pointer::shortcut);
        self.theme.ink(crate::terminal_ui::style::Hint, keys)
    }
}

#[cfg(test)]
mod tests;
