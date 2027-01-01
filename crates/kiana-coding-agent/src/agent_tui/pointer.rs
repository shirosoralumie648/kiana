//! Controls mapped by the currently displayed Agent view.
use super::*;
use crate::terminal_ui::{
    Caret,
    mouse::{self, Gesture},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Key(&'static str),
    Command(&'static str),
    Choice(usize),
    Upstream(usize),
    Scope(bool),
    Effort(usize),
    DialogChoice(usize),
    DialogBody,
    Diff,
    DiffFile(usize),
    Preview(usize),
    DialogList,
    Input(Caret),
    Compose(ComposeAction),
    Picker,
    Path(usize),
    PathMenu,
    Transcript,
    Tool(usize, usize),
    Latest,
    IdleWait,
    IdleRetry,
    IdleModel,
    ExitChoice(usize),
    PendingQuestion(usize),
}

/// Keep a click on a stable, local control if another area changed between
/// mouse down and up. Never transfer a click to a different command or turn.
pub(super) fn stable(before: &Hits<Target>, after: &Hits<Target>, p: mouse::Pointer) -> bool {
    if let Some((target, _)) = after.target(p)
        && matches!(
            target,
            Target::Tool(..)
                | Target::Input(_)
                | Target::Latest
                | Target::Compose(ComposeAction::Take(_))
                | Target::Key("\x0f" | "\x1c")
        )
    {
        return before.target(p) == after.target(p);
    }
    false
}

pub(super) fn shortcut(key: &str) -> Option<Target> {
    Some(match key {
        "Shift+Drag" | "Shift+拖动" => Target::Key("\x1c"),
        "PgDn" | "End" => Target::Latest,
        "Ctrl+↑" => Target::Key("\x1b[1;5A"),
        "Y" => Target::Key("y"),
        "c" => Target::Key("c"),
        "u" => Target::Key("u"),
        "Y/N" => Target::Key("n"),
        _ => Target::Key(mouse::key(key)?),
    })
}

impl Ui {
    pub(super) async fn pointer(
        &mut self,
        rpc: &mut Rpc,
        target: Target,
        x: usize,
        gesture: Gesture,
        rows: usize,
    ) -> Result<(), String> {
        let up = gesture == Gesture::Up;
        match target {
            Target::Upstream(i) => self.upstream_click(i).await,
            Target::DiffFile(index) => return self.diff_preview(Some(index)).await,
            Target::Preview(i) => self.preview_click(i),
            Target::Diff => {
                if let Some(view) = &mut self.diff {
                    view.scroll(up, 3);
                }
            }
            Target::Compose(action) => return self.compose_action(action),
            Target::Input(row) => {
                self.feed.unfocus();
                self.recalled = None;
                let editor = if let Some(dialog) = self.dialogs.front_mut() {
                    &mut dialog.input
                } else if let Some(edit) = &mut self.plan_editor {
                    &mut edit.text
                } else if self.picker.is_some() {
                    &mut self.query
                } else {
                    &mut self.draft
                };
                editor.seek(row, x);
            }
            Target::Key(key) => return self.key(rpc, key, rows).await,
            Target::Command(cmd) => {
                self.notice.clear();
                return self.command(rpc, cmd).await;
            }
            Target::Scope(save) => self.selection.set_scope(save),
            Target::Effort(index) => self.select_effort(Some(index), true)?,
            Target::Choice(i) => {
                if self.query.rejected || i >= self.choices().len() {
                    return Ok(());
                }
                if self.picker == Some(Picker::Panel(Panel::Key)) && i == 1 {
                    return self.copy_key_page().await;
                }
                if !self.work
                    && self.picker == Some(Picker::Models)
                    && self.selected != i
                    && self.selection.preview_before_click(&self.choices()[i].id)
                {
                    // Inspect the model and its supported levels before applying it.
                    self.selected = i;
                    self.selection.focus_effort = false;
                    return Ok(());
                }
                if self.picker == Some(Picker::Files) {
                    self.preview_leave();
                }
                // A click on the editor row selects the full command. Keep keyboard
                // completion and confirmation for actions such as plan approval.
                if !self.work
                    && self.picker == Some(Picker::Actions)
                    && self.choices()[i].id == "plan edit"
                {
                    self.close_picker();
                    return self.command(rpc, "/plan edit").await;
                }
                self.selected = i;
                // The typed /q alias takes precedence on keyboard Enter.
                // A click always addresses the visible row, including for /q.
                if self.picker == Some(Picker::Actions)
                    && matches!(self.query.text.trim(), "q" | "exit")
                {
                    return self.key(rpc, "\t", rows).await;
                }
                return self.key(rpc, "\r", rows).await;
            }
            Target::Path(i) => self.insert_path(i),
            Target::PathMenu => self.step_path(!up),
            Target::Picker if self.picker == Some(Picker::Panel(Panel::Authorize)) => {
                return self
                    .authorization_input(if up { "\x1b[A" } else { "\x1b[B" })
                    .await;
            }
            Target::Picker => {
                self.selected = mouse::step(self.selected, self.choices().len(), up);
                self.selection.focus_effort = false;
            }
            Target::DialogChoice(_) | Target::DialogBody | Target::DialogList => {
                if let Some(dialog) = self.dialogs.front_mut() {
                    dialog.pointer(target, up);
                }
            }
            Target::Tool(id, row) => self.feed.toggle_tool(id, row),
            Target::Transcript => {
                self.scroll = if up {
                    self.scroll.saturating_add(3)
                } else {
                    self.scroll.saturating_sub(3)
                }
            }
            Target::Latest => {
                self.feed.unfocus();
                self.scroll = 0;
            }
            Target::IdleWait => self.idle_wait(),
            Target::IdleRetry => return self.idle_retry(rpc).await,
            Target::IdleModel => return self.idle_model(rpc).await,
            Target::ExitChoice(index) => {
                if self.exit_prompt.is_some() {
                    self.exit_prompt_click(index);
                    return self.exit_prompt_key(rpc, "\r").await;
                }
            }
            Target::PendingQuestion(index) => return self.open_pending_question(rpc, index).await,
        }
        Ok(())
    }

    async fn open_pending_question(&mut self, rpc: &mut Rpc, index: usize) -> Result<(), String> {
        let Some((packet, source)) = self.events.open_pending_question(index) else {
            return Ok(());
        };
        if let Some(mut dialog) = Dialog::new(&packet, &source, &self.feed, &self.cwd, self.locale)
        {
            if self
                .last_typed
                .is_some_and(|t| t.elapsed() < super::dialog::IDLE_HOLD)
            {
                dialog.note_draft(&self.draft.text);
            }
            self.notifier.approval(&self.session);
            self.dialogs.push_back(dialog);
            self.pause_auto_resume(true);
        } else if let Some(reply) = self
            .events
            .answer(&json!({"id": packet["id"], "error": "unsupported"}))
        {
            rpc.send(&reply).await.map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
