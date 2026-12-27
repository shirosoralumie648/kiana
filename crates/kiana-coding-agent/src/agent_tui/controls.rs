//! Shared model, reasoning and permission controls for the Work desk.
//! Reuse Agent's selection, authorization, catalog and rendering logic.
//! There is no prompt channel here. A key cannot start a conversation.
use super::*;
use crate::terminal_ui::mouse::{self, Gesture, Input, Pointer};

pub(crate) struct Controls(Box<Ui>);
impl Controls {
    pub(crate) async fn open(
        session: AgentSession,
        command: &str,
        args: &str,
        locale: Locale,
    ) -> Result<Self, String> {
        let opts = Launch {
            cwd: session.session_cwd(),
            work: false,
            local_project: false,
            inline: false,
            messages: Vec::new(),
            images: Vec::new(),
            benchmark: false,
        };
        let mut ui = Box::new(Ui::new(session, opts, false));
        ui.locale = locale;
        match command {
            "settings" => ui.settings_command(args).await?,
            "model" => ui.model(args).await?,
            "effort" => ui.effort(args)?,
            "permissions" => ui.permission_panel(args)?,
            _ => return Err("无法打开设置。".into()),
        }
        Ok(Self(ui))
    }
    pub(crate) fn detail_title(&self) -> &'static str {
        if self.0.picker == Some(Picker::Models) {
            "模型详情"
        } else {
            "权限和沙箱"
        }
    }
    pub(crate) fn finished(&self) -> Option<String> {
        let ui = &self.0;
        (ui.picker.is_none() && ui.upstream.is_none() && !ui.model_quote_pending())
            .then(|| ui.notice.clone())
    }
    pub(crate) fn render(&mut self, cols: usize, rows: usize, mouse: bool) -> String {
        self.0.hits = Hits::new(cols.saturating_sub(1), rows);
        self.0.render(cols, rows, mouse)
    }
    pub(crate) async fn poll(&mut self) -> bool {
        let ui = &mut self.0;
        if let Some(w) = &mut ui.upstream {
            return w.poll().await;
        }
        ui.poll_catalog().await
    }
    pub(crate) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        if let Some(wizard) = &self.0.upstream {
            return wizard.next_deadline(now);
        }
        self.0.catalog.next_deadline(now)
    }
    pub(crate) async fn input(&mut self, input: Input) -> Option<String> {
        let result = match input {
            Input::Key(key) => self.key(&key).await,
            Input::Pointer(pointer) => self.point(pointer).await,
            Input::Capture(on) => {
                self.0.notice = mouse::notice(on).into();
                Ok(None)
            }
        };
        result.unwrap_or_else(|reason| {
            self.0.notice = reason;
            None
        })
    }
    async fn key(&mut self, key: &str) -> Result<Option<String>, String> {
        let ui = &mut self.0;
        ui.notice.clear();
        if ui.upstream.is_some() {
            ui.upstream_input(key).await;
            return Ok(None);
        }
        if ui.model_quote_pending() {
            ui.model_quote_key(key).await?;
            return Ok(None);
        }
        let Some(kind) = ui.picker else {
            return Ok(None);
        };
        if kind == Picker::Panel(Panel::Settings) {
            ui.preferences_key(key).await?;
            return Ok(None);
        }
        if matches_key(key, "ctrl+o") && !ui.selection.confirming() {
            let detail = if kind == Picker::Models {
                let id = ui
                    .choices()
                    .get(ui.selected)
                    .ok_or("没有选中的模型。")?
                    .id
                    .clone();
                if let Some(tier) = model_list::tier_from_id(&id) {
                    ui.notice = format!("「{}」按当前任务推荐，按 Enter 选择。", tier.label());
                    return Ok(None);
                }
                model_catalog::details(&ui.session, &id)?
            } else {
                format!(
                    "{}\n\n{}",
                    panel_commands::format_permissions(&ui.session),
                    panel_commands::format_sandbox_status(&ui.session.sandbox_status())
                )
            };
            return Ok(Some(detail));
        }
        ui.preference_key(kind, key).await?;
        Ok(None)
    }

    async fn point(&mut self, p: Pointer) -> Result<Option<String>, String> {
        let ui = &mut self.0;
        let Some((target, x)) = ui.hits.target(p) else {
            return Ok(None);
        };
        match *target {
            Target::Key(key) => return self.key(key).await,
            Target::Input(row) => ui.query.seek(row, x),
            Target::Scope(save) => ui.selection.set_scope(save),
            Target::Effort(index) => ui.select_effort(Some(index), true)?,
            Target::Upstream(index) => ui.upstream_click(index).await,
            Target::Picker => {
                ui.selected =
                    mouse::step(ui.selected, ui.choices().len(), p.gesture == Gesture::Up);
                ui.selection.focus_effort = false;
            }
            Target::Choice(index) if !ui.query.rejected && index < ui.choices().len() => {
                let preview = ui.picker == Some(Picker::Models)
                    && ui.selected != index
                    && ui.selection.preview_before_click(&ui.choices()[index].id);
                ui.selected = index;
                if !preview {
                    return self.key("\r").await;
                }
                ui.selection.focus_effort = false;
            }
            _ => {}
        }
        Ok(None)
    }
}
impl Ui {
    /// No RPC dependency. Both views use the same confirmation and save
    /// scope rules even if the Work session was opened first.
    pub(super) async fn preference_key(&mut self, kind: Picker, key: &str) -> Result<(), String> {
        let is = |name| matches_key(key, name);
        if self.query.rejected && (is("enter") || is("tab")) {
            return Err(Editor::TOO_LONG.into());
        }
        if self.setting_key(kind, key).await? || kind == Picker::Models && self.catalog_key(key)? {
            return Ok(());
        }
        if self.cancel_picker(key) {
            self.close_picker();
        } else if is("up") || is("down") {
            self.selected = menu::cycle(self.selected, self.choices().len(), is("down"));
        } else {
            self.query.key(key);
            self.selected = 0;
            if kind == Picker::Models && self.query.text.eq_ignore_ascii_case("all") {
                self.set_all_models(!self.feed.model_list.all);
            }
        }
        Ok(())
    }
}
