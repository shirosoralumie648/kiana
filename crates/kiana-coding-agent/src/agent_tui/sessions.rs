//! Only the RPC host can replace an Agent session. Reload every projection
//! from its new handle, including the catalog, before accepting another turn.
use super::*;
use kiana_session_core::session_manager::SessionManager;
use std::collections::HashMap;

pub(super) type Scope = (String, Option<i64>);

#[derive(Default)]
pub(super) struct Inputs {
    draft: Editor,
    stash: Option<Editor>,
    images: Vec<Value>,
    queue: Queue,
    references: Vec<files::Reference>,
}

#[derive(Default)]
pub(super) struct Sessions {
    drafts: HashMap<Scope, Inputs>,
    listing: Option<tokio::task::JoinHandle<Result<Vec<Choice>, String>>>,
    pub(super) navigated: bool,
    pub(super) renaming: Option<String>,
}

impl Drop for Sessions {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Sessions {
    pub(super) fn cancel(&mut self) {
        if let Some(job) = self.listing.take() {
            job.abort();
        }
    }

    pub(super) fn loading(&self) -> bool {
        self.listing.is_some()
    }
}

impl Ui {
    pub(super) async fn finish_screen(&self, screen: &mut Screen, benchmark: bool) {
        if benchmark {
            return;
        }
        if screen.active() && !matches!(self.exit, Some(Exit::Desk)) {
            let command = self.work.then_some(if self.can_return_to_desk {
                "kiana work"
            } else {
                "kiana --app work"
            });
            screen.leave(crate::terminal_ui::exit::output(
                &self.session,
                command,
                self.feed.conversation(),
            ));
        }
        screen.drain().await;
    }

    pub(super) fn scope(&self) -> Scope {
        (
            self.session.session_id(),
            self.session.active_work().map(|w| w.0),
        )
    }

    /// Restore drafts only in their original session and focused Work.
    pub(super) fn reset_conversation(&mut self, old: Scope) {
        if !self.draft.text.is_empty()
            || self.draft.rejected
            || self.stash.is_some()
            || !self.images.is_empty()
            || !self.queue.is_empty()
        {
            self.queue.pause();
            self.sessions.drafts.insert(
                old,
                Inputs {
                    draft: std::mem::take(&mut self.draft),
                    stash: self.stash.take(),
                    images: std::mem::take(&mut self.images),
                    queue: std::mem::take(&mut self.queue),
                    references: std::mem::take(&mut self.references),
                },
            );
        }
        let scope = self.scope();
        let inputs = self.sessions.drafts.remove(&scope).unwrap_or_default();
        self.draft = inputs.draft;
        self.stash = inputs.stash;
        self.images = inputs.images;
        self.queue = inputs.queue;
        self.references = inputs.references;
        self.feed = Feed::load(&self.session, self.work);
        self.history = self.feed.history();
        self.bash.mode = false;
        self.bash.running = None;
        self.bash.recall = None;
        self.bash.history = self.feed.bash_commands();
        self.recalled = None;
        self.scroll = 0;
        self.context_percent.take();
        self.steering.clear();
        self.retry = Default::default();
        self.files = files::FileMenu::default();
        self.follower = Default::default();
    }

    pub(super) fn can_browse(&self) -> Result<(), String> {
        if self.work {
            return Err("请用 /work 切换工作。".into());
        }
        if self.session.session_file().is_none() {
            return Err("临时会话无法恢复。请在持久会话中切换。".into());
        }
        Ok(())
    }

    pub(super) fn can_switch(&self) -> Result<(), String> {
        self.can_browse()?;
        if self.events.active()
            || self.approval.is_some()
            || !self.events.pending_ids().is_empty()
            || !self.dialogs.is_empty()
            || self.session.is_compacting()
            || self.session.is_streaming()
            || !self.steering.is_empty()
            || self.bash.running.is_some()
        {
            return Err("当前会话仍有请求在处理，稍后再切换。".into());
        }
        Ok(())
    }

    // It is safe to read the list while waiting. The actual switch checks
    // for outstanding turns and approvals again when the user confirms.
    pub(super) fn session_picker(&mut self, kind: Picker, query: &str) -> Result<(), String> {
        self.can_browse()?;
        self.sessions.cancel();
        self.sessions.navigated = false;
        self.sessions.renaming = None;
        self.pick(kind);
        self.query = Editor::new(query);
        if kind == Picker::Fork {
            self.picker_rows = self
                .session
                .get_user_messages_for_forking()
                .into_iter()
                .rev()
                .map(|(id, text)| Choice::new(id, &text, ""))
                .collect();
            return Ok(());
        }
        let dir = self.session.session_manager().get_session_dir().to_owned();
        let current = self.session.session_id();
        let cwd = self.cwd.clone();
        self.sessions.listing = Some(tokio::task::spawn_local(async move {
            let list = SessionManager::list(&cwd, Some(&dir), None, None)
                .await
                .map_err(|e| e.message)?;
            tokio::task::spawn_blocking(move || {
                list.into_iter()
                    .map(|s| {
                        let title = s
                            .name
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(&s.first_message);
                        let prefix = if current == s.id { "✓ 当前  " } else { "" };
                        let short = s.id.chars().take(8).collect::<String>();
                        let (last, model) = session_preview(&s.path);
                        let detail = format!(
                            "{prefix}{} · {} · {} · {short}",
                            relative_time(s.modified),
                            model,
                            last
                        );
                        Choice::new(s.id, title, &detail)
                    })
                    .collect()
            })
            .await
            .map_err(|_| "读取会话预览失败。".to_string())
        }));
        Ok(())
    }

    pub(super) async fn poll_sessions(&mut self) -> bool {
        if !self
            .sessions
            .listing
            .as_ref()
            .is_some_and(|job| job.is_finished())
        {
            return false;
        }
        let job = self.sessions.listing.take().unwrap();
        match job
            .await
            .unwrap_or_else(|_| Err("读取会话列表失败。".into()))
        {
            Ok(items) => self.picker_rows = items,
            Err(e) => self.notice = e,
        }
        self.selected = 0;
        true
    }

    pub(super) fn rename_session(&mut self) -> Result<(), String> {
        let id = self.sessions.renaming.clone().ok_or("未选择会话。")?;
        let name = self.query.text.trim().to_owned();
        if name.is_empty() || name.contains(['\n', '\r']) {
            return Err("请输入单行会话名称。".into());
        }
        if id == self.session.session_id() {
            self.ensure_writable()?;
            self.session.set_session_name(&name);
            if self.session.session_name().as_deref() != Some(name.as_str()) {
                return Err("会话名称保存失败。".into());
            }
        } else {
            let dir = self.session.session_manager().get_session_dir().to_owned();
            let path = SessionManager::find_by_id(&self.cwd, &id, Some(&dir))
                .map_err(|e| e.to_string())?
                .ok_or("会话已变更，请重新打开列表。")?;
            // Opening a manager loads the session. Bound the operation for very
            // large files; the existing /rename command can rename after resume.
            let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
            if size > 16 * 1024 * 1024 {
                return Err("会话过大，请恢复会话后使用 /rename。".into());
            }
            let mut manager = SessionManager::open(&path, Some(&dir), None).map_err(|e| {
                if e.is_session_busy() {
                    "会话正在另一个窗口使用，当前窗口为只读，不能改名。请先接手这个会话。"
                        .to_string()
                } else {
                    e.to_string()
                }
            })?;
            manager.append_session_info(&name).map_err(|e| {
                if e.is_session_busy() {
                    "会话正在另一个窗口使用，当前窗口为只读，不能改名。请先接手这个会话。"
                        .to_string()
                } else {
                    e.to_string()
                }
            })?;
        }
        self.session_picker(Picker::Sessions, "")?;
        self.notice = "已更新会话名称".into();
        Ok(())
    }

    pub(super) async fn switch_to(
        &mut self,
        rpc: &mut Rpc,
        choice: Option<&Choice>,
    ) -> Result<(), String> {
        self.can_switch()?;
        let old = self.scope();
        let (request, label) = match (self.picker, choice) {
            (Some(Picker::Sessions), Some(item)) => {
                if old.0 == item.id {
                    self.close_picker();
                    self.notice = "已在当前会话".into();
                    return Ok(());
                }
                // Revalidate the selected ID against this project's headers.
                // A typed path or another project's ID cannot bypass the list.
                let dir = self.session.session_manager().get_session_dir().to_owned();
                let path = SessionManager::find_by_id(&self.cwd, &item.id, Some(&dir))
                    .map_err(|e| e.to_string())?
                    .ok_or("会话已变更，请重新打开 /resume。")?;
                (
                    json!({"type":"switch_session","sessionPath":path}),
                    "已恢复会话",
                )
            }
            (Some(Picker::Fork), Some(item)) => (
                json!({"type":"fork", "entryId":item.id}),
                "已创建分支，编辑原问题后再发送。项目文件保持原状。",
            ),
            (None, None) => (json!({"type":"new_session"}), "已新建会话"),
            _ => return Err("请选择一个会话或分支起点。".into()),
        };
        if self
            .session
            .session_file()
            .is_none_or(|path| !std::path::Path::new(&path).is_file())
            && (!self.draft.text.is_empty()
                || self.draft.rejected
                || self.stash.is_some()
                || !self.images.is_empty()
                || !self.queue.is_empty())
        {
            return Err("当前会话尚未保存，未发送的草稿或附件会丢失。请先处理再切换。".into());
        }
        let mut updates = Vec::new();
        let result = rpc
            .call_observing(request, |event| updates.push(event))
            .await
            .map_err(|e| {
                let text = e.to_string();
                if text.contains("Session file is busy") {
                    "会话正在另一个窗口使用，未能切换，请稍后再试。".to_string()
                } else {
                    text
                }
            })?;
        if result["cancelled"] == true {
            return Err("已取消切换，仍在原会话。".into());
        }
        self.close_picker();
        self.session = rpc.current_session();
        self.approvals.rebind(&self.session);
        self.fast = None;
        self.ultra_mode = false;
        self.catalog = Default::default();
        self.reset_conversation(old);
        self.events = Events::default();
        self.events.set_cwd(&self.cwd);
        self.resources.clear();
        if let Some(text) = result["text"].as_str() {
            self.draft = Editor::new(text);
        }
        let commands = rpc
            .call_observing(json!({"type":"get_commands"}), |event| updates.push(event))
            .await;
        for event in updates {
            self.feed.extension_update(&event);
        }
        self.resources =
            commands::resources(&commands.map_err(|e| format!("{label}，读取命令失败 · {e}"))?);
        self.notice = if self.session.is_read_only() {
            "已打开会话 · 正在另一个窗口使用，当前只读跟随".into()
        } else {
            label.into()
        };
        Ok(())
    }
}

pub(super) fn rename_shortcut(key: &str, navigated: bool, query: &str) -> bool {
    matches_key(key, "ctrl+r") || matches_key(key, "r") && navigated && query.is_empty()
}

// Read a bounded tail; incomplete or exceptionally large records are ignored.
fn session_preview(path: &str) -> (String, String) {
    use std::io::{Read, Seek, SeekFrom};
    const LIMIT: u64 = 128 * 1024;
    let mut last = None;
    let mut model = None;
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::open(path)?;
        let size = file.metadata()?.len();
        let start = size.saturating_sub(LIMIT);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(LIMIT).read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let text = if start > 0 {
            text.split_once('\n').map_or("", |(_, tail)| tail)
        } else {
            &text
        };
        for line in text.lines().rev() {
            let Ok(entry) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let message = &entry["message"];
            if last.is_none() && message["role"] == "user" {
                let content = &message["content"];
                let text = content.as_str().map(str::to_owned).or_else(|| {
                    content.as_array().map(|blocks| {
                        blocks
                            .iter()
                            .filter_map(|b| {
                                (b["type"] == "text").then(|| b["text"].as_str()).flatten()
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                });
                if let Some(text) = text.filter(|s| !s.trim().is_empty()) {
                    last = Some(
                        text.split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(30)
                            .collect::<String>(),
                    );
                }
            }
            if model.is_none() {
                model = entry["modelId"]
                    .as_str()
                    .filter(|_| entry["type"] == "model_change")
                    .or_else(|| message["model"].as_str())
                    .map(str::to_owned);
            }
            if last.is_some() && model.is_some() {
                break;
            }
        }
        Ok(())
    })();
    let _ = result;
    (
        last.unwrap_or_else(|| "无最近消息".into()),
        model.unwrap_or_else(|| "模型未知".into()),
    )
}

fn relative_time(timestamp_ms: f64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
        * 1000.0;
    if !timestamp_ms.is_finite() || timestamp_ms <= 0.0 {
        return "时间未知".into();
    }
    let seconds = ((now - timestamp_ms).max(0.0) / 1000.0) as u64;
    if seconds < 60 {
        "刚刚".into()
    } else if seconds < 3600 {
        format!("{} 分钟前", seconds / 60)
    } else if seconds < 86400 {
        format!("{} 小时前", seconds / 3600)
    } else {
        format!("{} 天前", seconds / 86400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_shortcut_keeps_r_available_for_search() {
        assert!(!rename_shortcut("r", false, ""));
        assert!(!rename_shortcut("r", true, "rust"));
        assert!(rename_shortcut("r", true, ""));
        assert!(rename_shortcut("\x12", false, "rust"));
    }

    #[test]
    fn preview_reads_latest_user_and_model_and_limits_text() {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, r#"{{"type":"model_change","modelId":"test-model"}}"#).unwrap();
        writeln!(
            file,
            r#"{{"type":"message","message":{{"role":"user","content":"旧消息"}}}}"#
        )
        .unwrap();
        writeln!(file, r#"{{"type":"message","message":{{"role":"user","content":[{{"type":"text","text":"最新消息"}}]}}}}"#).unwrap();
        let (last, model) = session_preview(file.path().to_str().unwrap());
        assert_eq!(last, "最新消息");
        assert_eq!(model, "test-model");
        assert_eq!(relative_time(f64::NAN), "时间未知");
    }

    #[test]
    fn preview_bounds_tail_and_skips_incomplete_entry() {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        write!(file, "{}\n", "x".repeat(140_000)).unwrap();
        writeln!(
            file,
            r#"{{"type":"message","message":{{"role":"user","content":"末尾"}}}}"#
        )
        .unwrap();
        assert_eq!(session_preview(file.path().to_str().unwrap()).0, "末尾");
    }
}
