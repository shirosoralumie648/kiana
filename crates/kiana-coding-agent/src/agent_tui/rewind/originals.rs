use super::*;
use kiana_ai::types::{Message, UserContent, UserContentBlock};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use sha2::{Digest, Sha256};

/// Original composer data stays in memory only. It is associated with a turn
/// only after an unambiguous matching user entry appears in the session.
#[derive(Clone)]
struct Original {
    text: String,
    images: Vec<Value>,
    references: Vec<files::Reference>,
    path_images: bool,
    keep_text_path: Option<String>,
}

struct PendingOriginal {
    session: String,
    before: Option<String>,
    digest: [u8; 32],
    original: Original,
}

#[derive(Default)]
pub(in crate::agent_tui) struct Originals {
    pub(in crate::agent_tui) recall: Recall,
    pending: Option<PendingOriginal>,
    by_turn: VecDeque<(String, String, Original)>,
}

#[derive(Default)]
pub(in crate::agent_tui) struct Recall {
    pending: Vec<Displaced>,
    last: Option<String>,
    displaced: Option<Displaced>,
}

impl Recall {
    pub(in crate::agent_tui) fn steer_usage(&self) -> (usize, usize) {
        self.pending
            .iter()
            .chain(&self.displaced)
            .filter(|draft| draft.recovered_steer)
            .fold((0, 0), |(count, bytes), draft| {
                (count + 1, bytes + turn::snapshot_bytes(&draft.images))
            })
    }

    pub(in crate::agent_tui) fn has_data(&self) -> bool {
        !self.pending.is_empty() || self.displaced.is_some()
    }
}

struct Displaced {
    draft: Editor,
    images: Vec<Value>,
    references: Vec<files::Reference>,
    reclaim_paths: bool,
    recovered_steer: bool,
    keep_text_path: Option<String>,
}

fn digest_parts<'a>(text: &str, images: impl IntoIterator<Item = (&'a str, &'a str)>) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in
        std::iter::once(text).chain(images.into_iter().flat_map(|(mime, data)| [mime, data]))
    {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hash.finalize().into()
}

fn user_digest(message: &kiana_agent_core::types::AgentMessage) -> Option<[u8; 32]> {
    let Message::User(user) = message.as_standard()? else {
        return None;
    };
    let mut text = String::new();
    let mut images = Vec::new();
    match &user.content {
        UserContent::Text(value) => text.push_str(value),
        UserContent::Blocks(blocks) => {
            for block in blocks {
                match block {
                    UserContentBlock::Text(part) => text.push_str(&part.text),
                    UserContentBlock::Image(image) => {
                        images.push((image.mime_type.as_str(), image.data.as_str()))
                    }
                }
            }
        }
    }
    Some(digest_parts(&text, images))
}

// Walk only the new suffix. A changed branch or repeated match cannot
// establish which input the checkpoint belongs to.
fn matching_turn(
    manager: &SessionManager,
    before: Option<&str>,
    digest: [u8; 32],
) -> Option<String> {
    let mut cursor = manager.get_leaf_id();
    let mut seen = HashSet::new();
    let mut found = None;
    while cursor != before {
        let id = cursor?;
        if !seen.insert(id) {
            return None;
        }
        let entry = manager.get_entry(id)?;
        if let SessionEntry::Message(message) = entry
            && user_digest(&message.message) == Some(digest)
            && found.replace(id).is_some()
        {
            return None;
        }
        cursor = entry.parent_id();
    }
    found.map(str::to_owned)
}

impl From<Original> for Displaced {
    fn from(original: Original) -> Self {
        Self {
            draft: Editor::new(original.text),
            images: original.images,
            references: original.references,
            reclaim_paths: original.path_images,
            recovered_steer: false,
            keep_text_path: original.keep_text_path,
        }
    }
}

impl Original {
    fn bytes(&self) -> usize {
        self.text.len() + turn::snapshot_bytes(&self.images)
    }
}

impl Originals {
    fn remember(&mut self, session: String, id: String, original: Original) {
        const MAX_BYTES: usize = 96 * 1024 * 1024;
        if original.bytes() > MAX_BYTES {
            return;
        }
        let mut bytes = original.bytes()
            + self
                .by_turn
                .iter()
                .map(|(_, _, item)| item.bytes())
                .sum::<usize>();
        while self.by_turn.len() >= 32 || bytes > MAX_BYTES {
            let Some((_, _, old)) = self.by_turn.pop_front() else {
                return;
            };
            bytes -= old.bytes();
        }
        self.by_turn.push_back((session, id, original));
    }

    fn lookup(&self, session: &str, id: &str) -> Option<&Original> {
        self.by_turn
            .iter()
            .rev()
            .find(|(scope, key, _)| scope == session && key == id)
            .map(|(_, _, item)| item)
    }
}

impl Ui {
    fn begin_original(&mut self, text: &str, expanded: &str, path_images: &[Value]) {
        let before = self
            .session
            .session_manager()
            .get_leaf_id()
            .map(str::to_owned);
        self.originals.pending = Some(PendingOriginal {
            session: self.session.session_id(),
            before,
            digest: digest_parts(
                expanded,
                self.images.iter().chain(path_images).map(|image| {
                    (
                        image["mimeType"].as_str().unwrap_or_default(),
                        image["data"].as_str().unwrap_or_default(),
                    )
                }),
            ),
            original: Original {
                text: text.to_owned(),
                images: self
                    .images
                    .iter()
                    .cloned()
                    .chain(path_images.iter().cloned())
                    .collect(),
                path_images: !path_images.is_empty(),
                keep_text_path: self.keep_text_path.clone().filter(|path| path == text),
                references: self
                    .references
                    .iter()
                    .filter(|reference| reference.included(text))
                    .cloned()
                    .collect(),
            },
        });
    }

    pub(in crate::agent_tui) async fn send_recorded(
        &mut self,
        rpc: &mut Rpc,
        request: &Value,
        original: Option<(&str, &str, &[Value])>,
    ) -> Result<(), String> {
        let capture = original.filter(|_| {
            self.local_project
                && !self.work
                && self.session.active_work().is_none()
                && !self.session.on_pm_home()
        });
        if let Some((text, expanded, paths)) = capture {
            self.begin_original(text, expanded, paths);
        }
        if let Err(error) = rpc.send(request).await {
            if capture.is_some() {
                self.originals.pending = None;
            }
            return Err(error.to_string());
        }
        Ok(())
    }

    pub(in crate::agent_tui) fn bind_original(&mut self) {
        let Some(pending) = self.originals.pending.take() else {
            return;
        };
        // Borrow the live manager only for this synchronous read. The public
        // session snapshot retains a permanent clone for each get_entry().
        let id = self.session.with_session_manager_mut(|manager| {
            if manager.get_session_id() != pending.session {
                return None;
            }
            matching_turn(manager, pending.before.as_deref(), pending.digest)
        });
        if let Some(id) = id {
            self.originals
                .remember(pending.session, id, pending.original);
        }
    }
}

impl Ui {
    fn latest_rewound(&self) -> Option<&Original> {
        let id = self.originals.recall.last.as_deref()?;
        self.originals.lookup(&self.session.session_id(), id)
    }

    pub(in crate::agent_tui) fn rewound_choice(&self) -> Option<Choice> {
        let text = if let Some(saved) = self.originals.recall.pending.last() {
            &saved.draft.text
        } else {
            &self.latest_rewound()?.text
        };
        let label = if text.is_empty() {
            self.locale.text("native.rewind.image")
        } else {
            text.clone()
        };
        Some(Choice::new(
            "rewound",
            &label,
            &self.locale.text("native.rewind.label"),
        ))
    }

    // Clearing the editor cancels an in-place queue edit. Deleting its text
    // character by character keeps the queue slot reserved until Enter.
    fn editing_queue_item(&mut self) -> bool {
        self.queue.sync_edit(self.draft.was_cleared());
        self.queue.is_editing()
    }

    pub(in crate::agent_tui) fn pick_rewound(&mut self) -> Result<(), String> {
        if self.editing_queue_item() {
            return Err(self.locale.text("native.rewind.editing"));
        }
        if self.originals.recall.displaced.is_some() {
            return Err(self.locale.text("native.rewind.restore_first"));
        }
        if self.originals.recall.pending.is_empty() {
            let original = self
                .latest_rewound()
                .cloned()
                .ok_or_else(|| self.locale.text("native.rewind.expired"))?;
            self.originals.recall.pending.push(original.into());
        }
        self.close_picker();
        self.recall_rewound(true);
        Ok(())
    }

    fn apply_rewound_original(&mut self, original: Option<Original>) {
        if let Some(original) = original {
            let editing = self.editing_queue_item();
            if !editing
                && self.draft.text.is_empty()
                && !self.draft.rejected
                && self.images.is_empty()
                && self.references.is_empty()
                && !self.recovered_steer
            {
                self.swap_rewound(original.into());
                if self.reclaim_paths {
                    self.feed
                        .note(false, self.locale.text("native.rewind.images"));
                }
            } else {
                let pending = &mut self.originals.recall.pending;
                let bytes = pending
                    .iter()
                    .map(|d| turn::snapshot_bytes(&d.images) + d.draft.text.len())
                    .sum::<usize>();
                if pending.len() >= 32 || bytes + original.bytes() > 96 * 1024 * 1024 {
                    self.feed
                        .note(false, self.locale.text("native.rewind.full"));
                    return;
                }
                pending.push(original.into());
                let key = if editing {
                    "native.rewind.editing"
                } else {
                    "native.rewind.preserved"
                };
                self.feed.note(false, self.locale.text(key));
            }
        } else {
            self.feed
                .note(false, self.locale.text("native.rewind.missing"));
        }
    }

    fn swap_rewound(&mut self, mut other: Displaced) -> Displaced {
        use std::mem::swap;
        swap(&mut self.draft, &mut other.draft);
        swap(&mut self.images, &mut other.images);
        swap(&mut self.references, &mut other.references);
        swap(&mut self.reclaim_paths, &mut other.reclaim_paths);
        swap(&mut self.recovered_steer, &mut other.recovered_steer);
        swap(&mut self.keep_text_path, &mut other.keep_text_path);
        self.recalled = None;
        other
    }

    pub(in crate::agent_tui) fn recall_rewound(&mut self, up: bool) -> bool {
        if self.originals.recall.has_data() && self.editing_queue_item() {
            self.notice = self.locale.text("native.rewind.editing");
            return true;
        }
        if !up {
            let Some(saved) = self.originals.recall.displaced.take() else {
                return false;
            };
            let edited = self.swap_rewound(saved);
            self.originals.recall.pending.push(edited);
            self.notice = self.locale.text("native.rewind.again");
            return true;
        }
        if self.originals.recall.displaced.is_some() {
            self.notice = self.locale.text("native.rewind.send_first");
            return true;
        }
        let Some(original) = self.originals.recall.pending.pop() else {
            return false;
        };
        self.originals.recall.displaced = Some(self.swap_rewound(original));
        self.notice = if self.reclaim_paths {
            self.locale.text("native.rewind.recall_images")
        } else {
            self.locale.text("native.rewind.recall")
        };
        true
    }

    pub(in crate::agent_tui) fn restore_displaced_after_send(&mut self) {
        if let Some(saved) = self.originals.recall.displaced.take() {
            self.swap_rewound(saved);
            self.notice = self.locale.text("native.rewind.restored");
        }
    }

    pub(super) fn restore_input(&mut self, request: &Value, result: &Value) {
        if result["conversation"] != true
            || result["cancelled"] == true
            || request["mode"] == "code"
        {
            return;
        }
        let scope = self.scope();
        if request["sessionId"].as_str() != Some(scope.0.as_str())
            || request["entryId"] != result["entryId"]
        {
            return;
        }
        self.reset_conversation(scope);
        self.originals.recall.last = result["entryId"].as_str().map(str::to_owned);
        let original = self.latest_rewound().cloned();
        self.apply_rewound_original(original);
    }
}

#[cfg(test)]
mod tests;
