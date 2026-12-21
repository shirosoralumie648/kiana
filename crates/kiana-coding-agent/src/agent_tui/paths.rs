//! Project filename completion. Search on a blocking worker so a large tree
//! never holds up typing, approval or interrupt. A result owns its query.
use super::*;
use kiana_tui::fuzzy::fuzzy_match;
use std::{path::Path, sync::Arc};
use tokio::task::JoinHandle;

struct Index {
    loaded: Instant,
    paths: Vec<String>,
}

impl Index {
    fn build(root: &Path) -> Self {
        let loaded = Instant::now();
        let mut paths = Vec::new();
        let mut bytes = 0usize;
        let walker = ignore::WalkBuilder::new(root)
            .follow_links(false)
            .require_git(false)
            .hidden(false)
            .filter_entry(|entry| {
                entry.depth() == 0
                    || !matches!(
                        entry.file_name().to_str(),
                        Some(".git" | "node_modules" | "target" | ".venv" | "__pycache__")
                    )
            })
            .build();
        for entry in walker.flatten() {
            if paths.len() >= 40_000
                || bytes >= 4 * 1024 * 1024
                || loaded.elapsed() >= Duration::from_secs(2)
            {
                break;
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let Some(path) = entry.path().strip_prefix(root).ok().and_then(Path::to_str) else {
                continue;
            };
            if path.contains('"')
                || path.chars().any(char::is_control)
                || crate::terminal_ui::clean(path) != path
            {
                continue;
            }
            bytes += path.len();
            paths.push(path.replace(std::path::MAIN_SEPARATOR, "/"));
        }
        Self { loaded, paths }
    }

    fn search(&self, query: &str) -> Vec<Choice> {
        let query = query.to_lowercase();
        let mut ranked = Vec::new();
        for path in &self.paths {
            let file = path.rsplit('/').next().unwrap_or(path).to_lowercase();
            let level = if file == query {
                0
            } else if file.starts_with(&query) {
                1
            } else if file.contains(&query) {
                2
            } else if path.to_lowercase().contains(&query) {
                3
            } else if query.len() >= 2 && fuzzy_match(&query, path).matches {
                4
            } else {
                continue;
            };
            ranked.push((level, path.len(), path));
        }
        ranked.sort_unstable();
        ranked
            .into_iter()
            .take(12)
            .map(|(_, _, path)| {
                let reference = if path.contains(char::is_whitespace) {
                    format!("@\"{path}\"")
                } else {
                    format!("@{path}")
                };
                Choice::new(reference, path, "")
            })
            .collect()
    }
}

struct ResultSet {
    query: String,
    index: Arc<Index>,
    choices: Vec<Choice>,
}

#[derive(Default)]
pub(super) struct Paths {
    cache: Option<Arc<Index>>,
    pending: Option<JoinHandle<ResultSet>>,
    query: Option<String>,
    since: Option<Instant>,
    items: Vec<Choice>,
    selected: usize,
}

impl Paths {
    fn dismiss(&mut self) {
        self.since = None;
        self.items.clear();
        self.selected = 0;
    }

    fn active(&self, editor: &Editor) -> bool {
        !self.items.is_empty() && self.query.as_deref() == editor.reference()
    }
}

impl Ui {
    pub(super) async fn poll_paths(&mut self) -> bool {
        if !self.local_project {
            return false;
        }
        let query = self.draft.reference().filter(|s| {
            !self.overlay_open()
                && !self.draft.rejected
                && !s.is_empty()
                && s.len() <= 160
                && !s.starts_with(['~', '/', '\\', '"'])
                && !s.split('/').any(|v| v == "..")
        });
        let state = &mut self.paths;
        let mut changed = false;
        if state.query.as_deref() != query {
            changed = !state.items.is_empty();
            state.dismiss();
            state.query = query.map(str::to_owned);
            state.since = query.map(|_| Instant::now());
        }
        if state.pending.as_ref().is_some_and(|job| job.is_finished())
            && let Ok(result) = state.pending.take().unwrap().await
        {
            state.cache = Some(result.index);
            if state.query.as_ref() == Some(&result.query) && state.since.is_some() {
                state.items = result.choices;
                state.since = None;
                changed = true;
            }
        }
        if state.pending.is_none()
            && state
                .since
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(70))
            && let Some(query) = state.query.clone()
        {
            let cwd = self.cwd.clone();
            let cache = state
                .cache
                .clone()
                .filter(|c| c.loaded.elapsed() < Duration::from_secs(15));
            state.pending = Some(tokio::task::spawn_blocking(move || {
                let index = cache.unwrap_or_else(|| Arc::new(Index::build(Path::new(&cwd))));
                let choices = index.search(&query);
                ResultSet {
                    query,
                    index,
                    choices,
                }
            }));
        }
        changed
    }

    pub(super) fn path_cap(&self, rows: usize) -> usize {
        if rows < 9 || !self.paths.active(&self.draft) {
            return 0;
        }
        (rows / 5).clamp(1, 4).min(self.paths.items.len())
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
        let menu = menu::choices(self.theme, &state.items, state.selected, w, cap);
        hits.choices(
            before.len(),
            state.selected,
            state.items.len(),
            menu.len(),
            Target::Path,
        );
        hits.wheel(0, before.len(), w, menu.len(), Target::PathMenu);
        before.extend(menu);
    }

    pub(super) fn insert_path(&mut self, i: usize) {
        if self.paths.active(&self.draft)
            && let Some(choice) = self.paths.items.get(i)
        {
            self.draft.insert_reference(&choice.id);
            self.paths.dismiss();
            self.recalled = None;
        }
    }

    pub(super) fn step_path(&mut self, forward: bool) {
        let s = &mut self.paths;
        s.selected = menu::cycle(s.selected, s.items.len(), forward);
    }

    pub(super) fn path_key(&mut self, key: &str, rows: usize) -> bool {
        if rows < 9 || !self.paths.active(&self.draft) {
            return false;
        }
        if matches_key(key, "escape") {
            self.paths.dismiss();
        } else if matches_key(key, "up") || matches_key(key, "down") {
            self.step_path(matches_key(key, "down"));
        } else if matches_key(key, "enter")
            || matches_key(key, "tab")
            || matches_key(key, "right") && self.draft.at_end()
        {
            self.insert_path(self.paths.selected);
        } else {
            return false;
        }
        true
    }

    pub(super) fn path_hint(&self, w: usize, hits: &mut Hits<Target>, y: usize) -> String {
        let keys = if self.paths.active(&self.draft) && self.draft.at_end() && w >= 43 {
            "Enter / Tab / → 插入   ↑↓ 选择   Esc 收起"
        } else {
            "Enter / Tab 插入"
        };
        hits.shortcuts(0, y, keys, pointer::shortcut);
        self.theme.ink(crate::terminal_ui::style::Hint, keys)
    }
}
