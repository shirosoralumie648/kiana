//! Project filename completion. Search on a blocking worker so a large tree
//! never holds up typing, approval or interrupt. A result owns its query.
use super::*;
use kiana_tui::fuzzy::fuzzy_match;
use kiana_tui::text::get_grapheme_segmenter;
use std::{path::Path, sync::Arc};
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

    fn search(&self, query: &str, kind: Kind) -> Vec<Choice> {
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
                let id = match kind {
                    Kind::Reference => {
                        if path.contains(char::is_whitespace) {
                            format!("@\"{path}\"")
                        } else {
                            format!("@{path}")
                        }
                    }
                    Kind::Command => shell_word(path),
                };
                Choice::new(id, path, "")
            })
            .collect()
    }
}

struct ResultSet {
    query: String,
    kind: Kind,
    index: Arc<Index>,
    choices: Vec<Choice>,
}

#[derive(Default)]
pub(super) struct Paths {
    cache: Option<Arc<Index>>,
    pending: Option<JoinHandle<ResultSet>>,
    query: Option<String>,
    kind: Option<Kind>,
    since: Option<Instant>,
    items: Vec<Choice>,
    selected: usize,
}

impl Paths {
    pub(super) fn dismiss(&mut self) {
        self.since = None;
        self.items.clear();
        self.selected = 0;
    }

    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        if self.pending.is_some() {
            return Some(now + Duration::from_millis(25));
        }
        self.since.map(|t| t + Duration::from_millis(70))
    }

    pub(super) fn active(&self, editor: &Editor, kind: Kind) -> bool {
        !self.items.is_empty()
            && self.kind == Some(kind)
            && self.query.as_deref() == token(editor, kind)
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
            state.since = state.query.as_ref().map(|_| Instant::now());
        }
        if state.pending.as_ref().is_some_and(|job| job.is_finished())
            && let Ok(result) = state.pending.take().unwrap().await
        {
            state.cache = Some(result.index);
            if state.query.as_deref() == Some(&result.query)
                && state.kind == Some(result.kind)
                && state.since.is_some()
            {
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
            let search_kind = state.kind.unwrap_or(Kind::Reference);
            let cache = state
                .cache
                .clone()
                .filter(|c| c.loaded.elapsed() < Duration::from_secs(15));
            state.pending = Some(tokio::task::spawn_blocking(move || {
                let index = cache.unwrap_or_else(|| Arc::new(Index::build(Path::new(&cwd))));
                let choices = index.search(&query, search_kind);
                ResultSet {
                    query,
                    kind: search_kind,
                    index,
                    choices,
                }
            }));
        }
        changed
    }

    pub(super) fn path_cap(&self, rows: usize) -> usize {
        if rows < 9 || !self.paths.active(&self.draft, self.path_kind()) {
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
mod tests {
    use super::*;

    #[test]
    fn bash_token_only_completes_path_arguments_at_end() {
        assert_eq!(bash_token(&Editor::new("cat src/ma")), Some("src/ma"));
        assert_eq!(bash_token(&Editor::new("cat ")), None);
        assert_eq!(bash_token(&Editor::new("git")), None);
        assert_eq!(bash_token(&Editor::new("./scr")), Some("./scr"));
        let mut moved = Editor::new("cat src/ma");
        moved.key("left");
        assert_eq!(bash_token(&moved), None);
    }

    #[test]
    fn shell_word_quotes_paths_with_spaces() {
        assert_eq!(shell_word("src/main.rs"), "src/main.rs");
        assert_eq!(shell_word("my file.txt"), "'my file.txt'");
        assert_eq!(shell_word("it's.txt"), "'it'\\''s.txt'");
    }
}
