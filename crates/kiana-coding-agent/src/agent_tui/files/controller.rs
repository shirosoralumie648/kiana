//! Keep keyboard, mouse and transcript entry points on the same preview.
use super::*;
use preview::{Page, Preview};

impl Ui {
    pub(in crate::agent_tui) fn preview_active(&self) -> bool {
        self.files.preview.focus
    }
    pub(in crate::agent_tui) fn preview_leave(&mut self) {
        self.files.preview.focus = false;
    }
    pub(in crate::agent_tui) fn preview_click(&mut self, line: usize) {
        let p = &mut self.files.preview;
        if line < p.len() {
            p.focus = true;
            p.cursor = line;
            p.anchor = None;
        }
    }
    pub(in crate::agent_tui) async fn poll_preview(&mut self) -> bool {
        // A deleted reference must not attach source when the user later
        // pastes a matching diagnostic. Preserve queued and stashed drafts.
        self.references.retain(|r| {
            self.draft.text.contains(&r.token)
                || self
                    .stash
                    .as_ref()
                    .is_some_and(|e| e.text.contains(&r.token))
                || self.queue.contains_reference(&r.token)
        });
        if self.picker != Some(Picker::Files) {
            return false;
        }
        let path = self
            .choices()
            .get(self.selected)
            .filter(|entry| !entry.label.ends_with('/'))
            .map(|entry| format!("{}{}", self.files.dir, entry.label))
            .unwrap_or_default();
        let p = &mut self.files.preview;
        if p.path != path {
            *p = Preview::default();
            p.path = path.clone();
            if !path.is_empty() && self.local_project {
                let session = self.session.clone();
                let cwd = self.cwd.clone();
                let t = self.theme;
                p.job = Some(tokio::task::spawn_blocking(move || {
                    Page::load(&session, &cwd, &path, t)
                }));
            }
            return true;
        }
        if p.job.as_ref().is_some_and(|job| job.is_finished()) {
            p.page = Some(
                p.job
                    .take()
                    .unwrap()
                    .await
                    .unwrap_or_else(|_| Err("预览失败。".into())),
            );
            p.cursor = p.cursor.min(p.len().saturating_sub(1));
            return true;
        }
        false
    }

    pub(in crate::agent_tui) async fn open_location(
        &mut self,
        raw: &str,
        line: usize,
    ) -> Result<(), String> {
        if !self.local_project {
            return Err("仅本地项目支持预览。".into());
        }
        let path = Path::new(raw);
        let relative = if path.is_absolute() {
            path.strip_prefix(&self.cwd)
                .map_err(|_| "不能预览项目外的文件。")?
        } else {
            path
        };
        let relative = relative
            .to_str()
            .ok_or("路径无效。")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let relative = relative.strip_prefix("./").unwrap_or(&relative);
        source::validate(relative)?;
        let (dir, name) = relative
            .rfind('/')
            .map_or(("", relative), |i| relative.split_at(i + 1));
        self.files(dir.to_owned(), String::new()).await?;
        let Some(index) = self.picker_rows.iter().position(|c| c.label == name) else {
            self.close_picker();
            return Err("文件已忽略、删除或不可用。".into());
        };
        self.selected = index;
        self.poll_preview().await;
        self.files.preview.focus = true;
        self.files.preview.cursor = line.saturating_sub(1);
        Ok(())
    }

    pub(in crate::agent_tui) async fn file_key(&mut self, key: &str) -> Result<bool, String> {
        let is = |s| matches_key(key, s);
        if is("tab") {
            self.poll_preview().await;
            if !self.files.preview.path.is_empty() {
                self.files.preview.focus = !self.files.preview.focus;
                return Ok(true);
            }
            return Ok(false);
        }
        let p = &mut self.files.preview;
        if !p.focus {
            return Ok(false);
        }
        if is("escape") || is("ctrl+c") {
            return Ok(false);
        }
        if is("up") || is("down") || is("shift+up") || is("shift+down") {
            p.select(
                is("up") || is("shift+up"),
                1,
                is("shift+up") || is("shift+down"),
            );
        } else if is("pageUp") || is("pageDown") {
            p.select(is("pageUp"), 6, false);
        } else if is("home") || is("end") {
            p.select(is("home"), usize::MAX, false);
        } else if is("enter") {
            let reference = p.reference()?;
            if self.references.len() >= 32
                && !self.references.iter().any(|r| r.token == reference.token)
            {
                return Err("待发引用已满，请先发送或移除部分引用。".into());
            }
            self.draft.insert_reference(&reference.token);
            if self.draft.rejected {
                return Err(Editor::TOO_LONG.into());
            }
            self.references.retain(|r| r.token != reference.token);
            self.references.push(reference);
            self.close_picker();
            self.diff = None;
            self.feed.unfocus();
        }
        Ok(true)
    }

    pub(in crate::agent_tui) async fn expand_references(
        &self,
        text: &str,
    ) -> Result<Attached, String> {
        let refs: Vec<_> = self
            .references
            .iter()
            .filter(|r| r.included(text))
            .cloned()
            .collect();
        if !self.local_project {
            return if refs.is_empty() {
                Ok(Attached::text_only(text.to_owned()))
            } else {
                Err("仅本地项目支持行引用。".into())
            };
        }
        let session = self.session.clone();
        let cwd = self.cwd.clone();
        let body = text.to_owned();
        tokio::task::spawn_blocking(move || expand(&session, &cwd, refs, body))
            .await
            .map_err(|_| "无法读取选中的行。")?
    }
}
