use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::Message;
use kiana_ai::utils::text::content_text_user_content;
use kiana_session::agent_session::rewind::{RewindError, RewindMode, RewindReport};
use kiana_session_core::session_manager::SessionEntry;

use crate::components::rewind_selector::RewindSelector;
use crate::components::user_message_selector::UserMessageItem;

use super::{InteractiveMode, SelectorCreation, SelectorFocus, shared_component};

const NO_CHECKPOINTS: &str = "No checkpoints available";
const USAGE: &str = "Usage: /rewind [list|show]";

impl InteractiveMode {
    pub(super) fn handle_rewind_command(&mut self, args: &str) {
        let result = match args {
            "" => {
                self.show_rewind_selector();
                return;
            }
            "list" => self.session().list_checkpoints().map(|checkpoints| {
                checkpoints
                    .into_iter()
                    .map(|entry| {
                        format!(
                            "{} {} {} snapshots",
                            entry.short_sha, entry.created_at_ms, entry.snapshots
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }),
            "show" => {
                let session = self.session();
                let Some(manager) = session.checkpoint_manager() else {
                    self.show_status(NO_CHECKPOINTS);
                    return;
                };
                manager
                    .latest_checkpoint(self.session_manager().get_cwd())
                    .map(|metadata| {
                        metadata.map_or_else(String::new, |metadata| {
                            let value = serde_json::to_value(metadata)
                                .expect("checkpoint metadata contains only JSON values");
                            kiana_json::js_object::stringify_pretty(&value, 2)
                        })
                    })
            }
            _ => {
                self.show_warning(USAGE);
                return;
            }
        };
        match result {
            Ok(text) if text.is_empty() => self.show_status(NO_CHECKPOINTS),
            Ok(text) => self.show_panel_text(&text),
            Err(error) => self.show_error(&error.to_string()),
        }
    }

    pub(super) fn show_rewind_selector(&mut self) {
        if self.inner.borrow().active_selector_token.is_some() {
            return;
        }
        let session = self.session();
        if session.is_streaming() || session.is_compacting() {
            self.show_warning("Cannot rewind while the session is active");
            return;
        }
        if session.side_session_state().is_some() {
            self.show_warning("Rewind is unavailable in a side conversation");
            return;
        }
        let items: Vec<_> = self
            .session_manager()
            .get_branch(None)
            .into_iter()
            .filter_map(|entry| {
                let SessionEntry::Message(entry) = entry else {
                    return None;
                };
                let AgentMessage::Standard(Message::User(user)) = entry.message else {
                    return None;
                };
                let text = content_text_user_content(&user.content, " ");
                Some(UserMessageItem {
                    id: entry.id,
                    text: if text.trim().is_empty() {
                        "(attachment)".into()
                    } else {
                        text
                    },
                    timestamp: Some(entry.timestamp),
                })
            })
            .collect();
        if items.is_empty() {
            self.show_status(NO_CHECKPOINTS);
            return;
        }
        let session_id = session.session_id();
        self.show_selector(move |mode, done| {
            let weak = mode.downgrade();
            let selector = RewindSelector::new(
                items,
                Box::new(move |selection| {
                    done.finish();
                    if let Some((entry_id, action)) = selection
                        && let Some(inner) = weak.upgrade()
                    {
                        let mut mode = InteractiveMode { inner };
                        tokio::task::spawn_local(async move {
                            if mode.session().session_id() == session_id {
                                mode.rewind_turn(&entry_id, action, false).await;
                            }
                        });
                    }
                }),
            );
            SelectorCreation {
                component: shared_component(selector),
                focus: SelectorFocus::Component,
                dispose: None,
            }
        });
    }

    pub(super) fn handle_undo_command(&mut self, args: &str) {
        if !args.is_empty() {
            self.show_warning("Usage: /undo");
            return;
        }
        let Some(turn) = self
            .session_manager()
            .get_branch(None)
            .into_iter()
            .rev()
            .find_map(|entry| match entry {
                SessionEntry::Message(entry) if entry.message.role() == "user" => Some(entry.id),
                _ => None,
            })
        else {
            self.show_status("No user turn to undo");
            return;
        };
        let session_id = self.session().session_id();
        let mut mode = self.clone();
        tokio::task::spawn_local(async move {
            if mode.session().session_id() == session_id {
                mode.rewind_turn(&turn, RewindMode::CodeAndConversation, true)
                    .await;
            }
        });
    }

    async fn rewind_turn(&mut self, turn: &str, action: RewindMode, undo: bool) {
        let session = self.session();
        let session_id = session.session_id();
        let branch = self.session_manager().get_branch(None);
        let messages = branch
            .iter()
            .rev()
            .take_while(|entry| entry.id() != turn)
            .filter(|entry| matches!(entry, SessionEntry::Message(_)))
            .count()
            + 1;
        let result = match session.rewind(turn, action).await {
            Err(RewindError::MissingMapping(_) | RewindError::CheckpointsDisabled) if undo => {
                session
                    .rewind(turn, RewindMode::ConversationOnly)
                    .await
                    .map(|mut report| {
                        report.warning = Some(
                            "No code checkpoint for this turn. Only the conversation was reverted.",
                        );
                        report
                    })
            }
            result => result,
        };
        if self.session().session_id() != session_id {
            return;
        }
        match result {
            Ok(report) => self.show_rewind_result(report, messages),
            Err(error) => self.show_error(&error.to_string()),
        }
    }

    fn show_rewind_result(&mut self, report: RewindReport, messages: usize) {
        if let Some(conversation) = &report.conversation {
            if conversation.cancelled || conversation.aborted == Some(true) {
                self.show_status("Rewind cancelled");
                return;
            }
            self.rebuild_chat_from_messages();
            let inner = self.inner.borrow();
            if let Some(text) = &conversation.editor_text
                && kiana_json::js_trim(&inner.editor.get_text()).is_empty()
            {
                inner.editor.set_text(text);
            }
        }
        if let Some(warning) = report.warning {
            self.show_warning(warning);
        }
        if let Some(code) = report.code {
            self.show_panel_text(&format!(
                "Restored {} file(s). Skipped {} user edit(s), {} without a ledger entry, {} unsupported.",
                code.restored.len(), code.skipped_user_edits.len(), code.skipped_no_ledger.len(),
                code.skipped_unsupported.len()
            ));
        }
        if report.conversation.is_some() {
            self.show_status(&format!(
                "{} message{} reverted",
                messages,
                if messages == 1 { "" } else { "s" }
            ));
        }
    }
}
