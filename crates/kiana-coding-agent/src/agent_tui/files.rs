//! Browse the local project. A preview stays local. Only an explicitly
//! inserted line range can attach source text to a prompt.
mod attach;
mod controller;
mod preview;
mod source;
use super::*;
pub(super) use attach::{Attached, accepts_images, check_images, expand, has_inline_mention};
use kiana_tui::autocomplete::CombinedAutocompleteProvider;
pub(super) use source::Reference;
use std::path::{Component, Path};

#[derive(Default)]
pub(super) struct FileMenu {
    pub(super) dir: String,
    pub(super) choices: Vec<Choice>,
    preview: preview::Preview,
}

impl FileMenu {
    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.preview
            .job
            .as_ref()
            .map(|_| now + Duration::from_millis(25))
    }
}

/// Only a user action can open a diagnostic. No reference is inserted
/// until they confirm the selected lines inside the preview.
pub(super) fn location(output: &str) -> Option<(String, usize)> {
    static LOCATION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?:^|[\s(\x60])([\p{L}\p{N}_./\\-]+):([1-9]\d{0,7})(?:[:)\s\x60,]|$)")
            .expect("the file location pattern is a valid static regex")
    });
    let cap = LOCATION.captures(output)?;
    Some((cap[1].to_owned(), cap[2].parse().ok()?))
}

fn list(cwd: &str, dir: &str) -> Result<Vec<Choice>, String> {
    let root = Path::new(cwd);
    if dir.starts_with(['~', '\\', '"'])
        || Path::new(dir).components().any(|part| match part {
            Component::Normal(piece) => piece == ".git",
            Component::CurDir => false,
            _ => true,
        })
    {
        return Err("请选择当前项目内的目录。".into());
    }
    let base = root.canonicalize().map_err(|e| e.to_string())?;
    let folder = root.join(dir).canonicalize().map_err(|e| e.to_string())?;
    if !folder.starts_with(&base) {
        return Err("此目录位于项目之外。".into());
    }
    let provider = CombinedAutocompleteProvider::new(vec![], cwd, None);
    let entries = provider.get_file_suggestions(&format!("@{dir}"));
    Ok(entries
        .into_iter()
        .filter_map(|entry| {
            if crate::terminal_ui::clean(&entry.label) != entry.label
                || entry.label.chars().any(char::is_control)
                || entry.label.contains('"')
                || entry.label == ".git/"
            {
                return None;
            }
            let is_dir = entry.label.ends_with('/');
            let hint = if is_dir {
                "进入目录"
            } else {
                "插入路径"
            };
            Some(Choice::new(entry.value, &entry.label, hint))
        })
        .collect())
}

impl Ui {
    pub(super) async fn files(&mut self, dir: String, query: String) -> Result<(), String> {
        let cwd = self.cwd.clone();
        let next = dir.clone();
        let choices = tokio::task::spawn_blocking(move || list(&cwd, &next))
            .await
            .map_err(|e| e.to_string())??;
        self.files = FileMenu {
            dir,
            choices,
            ..FileMenu::default()
        };
        self.pick(Picker::Files);
        self.query = Editor::new(query);
        self.selected = 0;
        Ok(())
    }
    pub(super) async fn start_files(&mut self) -> Result<(), String> {
        let token = self.draft.reference().unwrap_or_default();
        let (dir, query) = token
            .rfind('/')
            .map(|i| token.split_at(i + 1))
            .unwrap_or(("", token));
        self.files(dir.into(), query.into()).await
    }
    pub(super) async fn choose_path(&mut self, entry: &Choice) -> Result<(), String> {
        if entry.label.ends_with('/') {
            self.files(format!("{}{}", self.files.dir, entry.label), String::new())
                .await?;
        } else {
            self.draft.insert_reference(&entry.id);
            self.close_picker();
            self.files = FileMenu::default();
        }
        Ok(())
    }
    pub(super) async fn file_parent(&mut self) -> Result<(), String> {
        let here = self.files.dir.trim_end_matches('/');
        let parent = here.rfind('/').map(|i| &here[..=i]).unwrap_or_default();
        self.files(parent.into(), String::new()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn insert_at_cursor_keeps_surrounding_draft_and_handles_spaces() {
        let mut editor = Editor::new("看看 @REA 吧");
        editor.key("\x1b[D");
        editor.key("\x1b[D");
        assert_eq!(editor.reference(), Some("REA"));
        editor.insert_reference("@\"READ ME\"");
        assert_eq!(editor.text, "看看 @\"READ ME\" 吧");
        let mut editor = Editor::new("dev@me");
        assert_eq!(editor.reference(), None);
        editor.insert_reference("@src/lib.rs");
        assert_eq!(editor.text, "dev@me @src/lib.rs ");
    }

    #[test]
    fn picker_rejects_parent_traversal() {
        assert!(list(".", "../").is_err());
    }
}
