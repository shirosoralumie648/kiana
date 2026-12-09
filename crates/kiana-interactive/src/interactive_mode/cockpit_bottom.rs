//! The interactive editor slot is shared by setup, permission, question and steering views.

use std::cell::RefCell;
use std::rc::Rc;

use kiana_ext_api::events::StreamingBehavior;
use kiana_session::agent_session::PromptOptions;
use kiana_tui::layout_node::SharedComponent;
use kiana_tui::terminal_colors::ProgramStatusKind;
use kiana_tui::theme::theme_tokens::ThemeColor;
use kiana_tui::tui::{Component, Focusable};
use tokio::sync::oneshot;

use crate::cockpit::bottom_pane::{BottomMode, LineAction, PaneInput, heading};
use crate::program_status_reporter::BlockedStatus;
use crate::workbench::operations::i18n::{Locale, MessageKey};

use super::InteractiveMode;

#[path = "cockpit_first_run.rs"]
mod first_run;

#[derive(Default)]
pub(in crate::interactive_mode) struct BottomSlots {
    first_run: Option<SharedComponent>,
    steer: Option<SharedComponent>,
}

impl BottomSlots {
    fn slot_mut(&mut self, mode: BottomMode) -> &mut Option<SharedComponent> {
        match mode {
            BottomMode::FirstRun => &mut self.first_run,
            BottomMode::Steer => &mut self.steer,
            _ => unreachable!("extensions own approvals and clarifications"),
        }
    }

    pub(super) fn clear(&mut self) {
        self.first_run = None;
        self.steer = None;
    }
}

impl InteractiveMode {
    pub(super) fn active_bottom_dialog(&self) -> Option<(SharedComponent, Option<BlockedStatus>)> {
        let inner = self.inner.borrow();
        let slots = &inner.render_core_host.bottom_slots;
        if let Some(first_run) = &slots.first_run {
            return Some((
                Rc::clone(first_run),
                Some(BlockedStatus {
                    kind: ProgramStatusKind::Auth,
                    message: Locale::from_tag(inner.render_core_host.locale())
                        .format(MessageKey::CockpitSetupTitle, &[]),
                }),
            ));
        }
        let dialog = inner
            .extension_dialogs
            .iter()
            .max_by_key(|dialog| BottomMode::extension_dialog(dialog.blocked.as_ref()));
        if let Some(steer) = &slots.steer
            && dialog.is_none_or(|dialog| {
                BottomMode::extension_dialog(dialog.blocked.as_ref()) < BottomMode::Steer
            })
        {
            return Some((Rc::clone(steer), None));
        }
        dialog.map(|dialog| (Rc::clone(&dialog.component), dialog.blocked.clone()))
    }

    pub(in crate::interactive_mode) fn cockpit_bottom_is_blocking(&self) -> bool {
        self.active_bottom_dialog().is_some()
    }

    fn bottom_locale(&self) -> Locale {
        Locale::from_tag(self.inner.borrow().render_core_host.locale())
    }

    fn mount_cockpit_input(&mut self, mode: BottomMode, component: SharedComponent) {
        *self
            .inner
            .borrow_mut()
            .render_core_host
            .bottom_slots
            .slot_mut(mode) = Some(component);
        self.show_top_extension_dialog();
    }

    fn finish_cockpit_input(&mut self, mode: BottomMode, component: &SharedComponent) {
        let mut inner = self.inner.borrow_mut();
        let slot = inner.render_core_host.bottom_slots.slot_mut(mode);
        if slot
            .as_ref()
            .is_some_and(|active| Rc::ptr_eq(active, component))
        {
            slot.take();
            drop(inner);
            self.show_top_extension_dialog();
        }
    }

    pub(in crate::interactive_mode) fn open_cockpit_steer(&mut self, target: &str) {
        if self.cockpit_bottom_is_blocking() {
            return;
        }
        let locale = self.bottom_locale();
        let target = target.to_owned();
        let (sender, receiver) = oneshot::channel();
        let component: SharedComponent = Rc::new(RefCell::new(SteerInput {
            title: locale.format(MessageKey::CockpitSteerTitle, &[&target]),
            input: PaneInput::default(),
            locale,
            sender: Some(sender),
        }));
        self.mount_cockpit_input(BottomMode::Steer, Rc::clone(&component));
        let component = Rc::downgrade(&component);
        let weak = self.downgrade();
        let session = self.session();
        tokio::task::spawn_local(async move {
            let answer = receiver.await.ok().flatten();
            let (Some(inner), Some(component)) = (weak.upgrade(), component.upgrade()) else {
                return;
            };
            let mut mode = Self { inner };
            mode.finish_cockpit_input(BottomMode::Steer, &component);
            if let Some(answer) = answer
                && mode.session().session_id() == session.session_id()
            {
                let text = locale.format(MessageKey::CockpitSteerMessage, &[&target, &answer]);
                mode.submit_cockpit_steer(text).await;
            }
        });
    }

    async fn submit_cockpit_steer(&mut self, text: String) {
        let session = self.session();
        let session_id = session.session_id();
        let result = if session.is_idle() {
            session
                .prompt(
                    text.clone(),
                    PromptOptions {
                        streaming_behavior: Some(StreamingBehavior::Steer),
                        ..PromptOptions::default()
                    },
                )
                .await
        } else {
            session.steer(text.clone(), None, None).await.map(|_| ())
        };
        if self.session().session_id() != session_id {
            return;
        }
        match result {
            Ok(()) => {
                self.record_cockpit_steering(&text);
                self.update_pending_messages_display();
            }
            Err(error) => self.show_error(&error.to_string()),
        }
    }
}

struct SteerInput {
    title: String,
    input: PaneInput,
    locale: Locale,
    sender: Option<oneshot::Sender<Option<String>>>,
}

impl Focusable for SteerInput {
    fn focused(&self) -> bool {
        self.input.focused()
    }

    fn set_focused(&mut self, focused: bool) {
        self.input.set_focused(focused);
    }
}

impl Component for SteerInput {
    fn render(&mut self, width: usize) -> Vec<String> {
        let mut lines = vec![heading(&self.title, width, ThemeColor::DecisionAccent)];
        lines.extend(self.input.render(width));
        lines.push(heading(
            &self.locale.format(MessageKey::CockpitSteerKeys, &[]),
            width,
            ThemeColor::Muted,
        ));
        lines
    }

    fn handle_input(&mut self, data: &str) {
        let reply = match self.input.handle(data) {
            LineAction::Pending => return,
            LineAction::Submit(text) => Some(text),
            LineAction::Cancel => None,
        };
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(reply);
        }
    }

    fn handles_input(&self) -> bool {
        true
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}
