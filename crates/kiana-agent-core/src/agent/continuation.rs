//! Only the in-process composer can opt its own prompt into one extra text request.
//! An RPC id by itself never enables this, and no flag goes on the wire.
use super::*;

tokio::task_local! {
    static PROMPT: Mutex<Option<Permission>>;
}

pub(super) struct Permission {
    id: String,
    text: String,
    owner: Weak<AgentInner>,
    enabled: Arc<dyn Fn() -> bool + Send + Sync>,
}

pub(crate) struct Allowance {
    active: Arc<AtomicBool>,
    enabled: Arc<dyn Fn() -> bool + Send + Sync>,
}

pub(crate) struct Guard(Arc<AtomicBool>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Allowance {
    pub(crate) fn start(self) -> Option<Guard> {
        (self.enabled)().then(|| {
            self.active.store(true, Ordering::Release);
            Guard(self.active)
        })
    }
}

impl Agent {
    /// Associate a local, revocable continuation allowance with one foreground prompt.
    pub fn allow_text_continuation(
        &self,
        id: &str,
        text: &str,
        enabled: impl Fn() -> bool + Send + Sync + 'static,
    ) {
        *lock(&self.inner.continuation) = Some(Permission {
            id: id.to_owned(),
            text: text.to_owned(),
            owner: Arc::downgrade(&self.inner),
            enabled: Arc::new(enabled),
        });
    }

    /// Consume the allowance even if preflight rejects the prompt or the task is cancelled.
    pub async fn with_prompt_id<F: Future>(&self, id: &str, prompt: F) -> F::Output {
        let permission = lock(&self.inner.continuation).take_if(|permission| permission.id == id);
        PROMPT.scope(Mutex::new(permission), prompt).await
    }

    /// Session preparation must not start a paid compaction on behalf of this request.
    pub fn is_continuing_text(&self) -> bool {
        self.inner.continuing_text.load(Ordering::Acquire)
    }

    pub(super) fn take_text_continuation(&self, messages: &[AgentMessage]) -> Option<Allowance> {
        PROMPT
            .try_with(|pending| {
                lock(pending)
                    .take_if(|permission| permission.owner.ptr_eq(&Arc::downgrade(&self.inner)))
                    .filter(|permission| matches_input(messages, &permission.text))
                    .map(|permission| Allowance {
                        enabled: permission.enabled,
                        active: Arc::clone(&self.inner.continuing_text),
                    })
            })
            .ok()
            .flatten()
    }
}

fn matches_input(messages: &[AgentMessage], original: &str) -> bool {
    let mut users = messages.iter().filter(|m| m.role() == "user");
    let Some(AgentMessage::Standard(Message::User(user))) = users.next() else {
        return false;
    };
    if users.next().is_some() {
        return false;
    }
    match &user.content {
        UserContent::Text(text) => text == original,
        UserContent::Blocks(blocks) => {
            matches!(blocks.as_slice(), [UserContentBlock::Text(block)] if block.text == original)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_prompt_and_extra_input_cannot_inherit_permission() {
        let original = normalize_prompt_input("first".into(), Vec::new());
        let other = normalize_prompt_input("other".into(), Vec::new());
        assert!(matches_input(std::slice::from_ref(&original), "first"));
        assert!(!matches_input(std::slice::from_ref(&other), "first"));
        assert!(!matches_input(&[original, other], "first"));
    }

    #[test]
    fn permission_is_revocable_and_the_session_flag_scoped() {
        let active = Arc::new(AtomicBool::new(false));
        let allowance = |enabled| Allowance {
            active: Arc::clone(&active),
            enabled: Arc::new(move || enabled),
        };
        assert!(allowance(false).start().is_none());
        assert!(!active.load(Ordering::Acquire));
        let guard = allowance(true).start().expect("enabled");
        assert!(active.load(Ordering::Acquire));
        drop(guard);
        assert!(!active.load(Ordering::Acquire));
    }
}
