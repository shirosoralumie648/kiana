//! Interactive management of pending steering and follow-up messages.

use kiana_session::agent_session::{PendingMessageId, PendingMessageKind};

use super::super::{CompactionQueueMode, InteractiveMode};

struct QueueEntry {
    id: PendingMessageId,
    kind: PendingMessageKind,
    text: String,
    waiting_for_compaction: bool,
}

impl InteractiveMode {
    pub(super) fn show_queue_selector(&mut self) {
        let weak = self.downgrade();
        tokio::task::spawn_local(async move {
            if let Some(inner) = weak.upgrade() {
                InteractiveMode { inner }.manage_queue().await;
            }
        });
    }

    fn queue_entries(&self) -> Vec<QueueEntry> {
        let (steering, follow_up) = self.session().queued_user_messages();
        let inner = self.inner.borrow();
        let mut entries = Vec::new();
        for (kind, messages, mode) in [
            (
                PendingMessageKind::Steering,
                steering,
                CompactionQueueMode::Steer,
            ),
            (
                PendingMessageKind::FollowUp,
                follow_up,
                CompactionQueueMode::FollowUp,
            ),
        ] {
            entries.extend(messages.into_iter().map(|message| QueueEntry {
                id: message.id,
                kind,
                text: message.text,
                waiting_for_compaction: false,
            }));
            entries.extend(
                inner
                    .compaction_queued_messages
                    .iter()
                    .filter(|message| message.mode == mode)
                    .map(|message| QueueEntry {
                        id: message.id,
                        kind,
                        text: message.text.clone(),
                        waiting_for_compaction: true,
                    }),
            );
        }
        entries
    }

    async fn manage_queue(&mut self) {
        let session_id = self.session().session_id();
        let translator = self.inner.borrow().render_core_host.translator();
        let entries = self.queue_entries();
        if entries.is_empty() {
            self.show_status(&translator.t("queue.empty", &[]));
            return;
        }

        let labels: Vec<String> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let kind = translator.t(
                    match entry.kind {
                        PendingMessageKind::Steering => "queue.steering",
                        PendingMessageKind::FollowUp => "queue.follow_up",
                    },
                    &[],
                );
                let line: String = entry
                    .text
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or_default()
                    .trim()
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(120)
                    .collect();
                let summary = if line.is_empty() {
                    translator.t("queue.no_text", &[])
                } else {
                    line
                };
                format!("{}. {kind} · {summary}", index + 1)
            })
            .collect();
        let Some(selection) = self
            .show_extension_selector(&translator.t("queue.title", &[]), &labels, None)
            .await
        else {
            return;
        };
        let Some(index) = labels.iter().position(|label| *label == selection) else {
            return;
        };
        let entry = &entries[index];
        let edit = translator.t("queue.edit", &[]);
        let delete = translator.t("queue.delete", &[]);
        let actions = [edit.clone(), delete.clone()];
        let Some(action) = self
            .show_extension_selector(&labels[index], &actions, None)
            .await
        else {
            return;
        };
        let replacement = if action == edit {
            let title = translator.t("queue.edit_title", &[]);
            let Some(text) = self.show_prefilled_editor(&title, &entry.text).await else {
                return;
            };
            if text.trim().is_empty() {
                self.show_warning(&translator.t("queue.blank", &[]));
                return;
            }
            if self.is_extension_command(&text) {
                self.show_warning(&translator.t("queue.command", &[]));
                return;
            }
            Some(text)
        } else if action == delete {
            None
        } else {
            return;
        };

        let session = self.session();
        if session.session_id() != session_id {
            return;
        }
        let editing = replacement.is_some();
        let updated = match (replacement, entry.waiting_for_compaction) {
            (Some(text), true) => {
                let mut inner = self.inner.borrow_mut();
                if let Some(message) = inner
                    .compaction_queued_messages
                    .iter_mut()
                    .find(|message| message.id == entry.id)
                {
                    message.text = text;
                    true
                } else {
                    false
                }
            }
            (None, true) => {
                let mut inner = self.inner.borrow_mut();
                let queue = &mut inner.compaction_queued_messages;
                let before = queue.len();
                queue.retain(|message| message.id != entry.id);
                queue.len() != before
            }
            (Some(text), false) => {
                match session.edit_queued_user_message(entry.kind, entry.id, text) {
                    Ok(updated) => updated,
                    Err(error) => {
                        self.show_warning(&error.to_string());
                        return;
                    }
                }
            }
            (None, false) => session.remove_queued_user_message(entry.kind, entry.id),
        };
        self.update_pending_messages_display();
        if updated {
            let key = if editing {
                "queue.edited"
            } else {
                "queue.deleted"
            };
            self.show_status(&translator.t(key, &[]));
        } else {
            self.show_warning(&translator.t("queue.expired", &[]));
        }
        self.request_render();
    }
}
