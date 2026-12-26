//! Carry the accumulator's own file descriptor through an individual call.
//! A tool result may contain arbitrary paths and is not proof of ownership.
use super::*;
use std::{cell::RefCell, collections::VecDeque, fs::File};

tokio::task_local! {
    static CAPTURE: RefCell<Option<File>>;
}

pub(crate) fn remember_spool(file: &File) {
    let _ = CAPTURE.try_with(|slot| *slot.borrow_mut() = file.try_clone().ok());
}

pub(super) async fn capture<T>(execute: impl Future<Output = T>) -> (T, Option<File>) {
    CAPTURE
        .scope(RefCell::new(None), async move {
            let result = execute.await;
            (result, CAPTURE.with(RefCell::take))
        })
        .await
}

impl OutputArchive {
    pub(super) fn archive_spool(
        &self,
        tool: &str,
        file: File,
        result: &mut AgentToolResult<JsonValue>,
    ) -> bool {
        let id = format!("{}-{}", self.scope, uuid::Uuid::new_v4().simple());
        let mut tokens = 0u64;
        let mut lines = 0usize;
        let mut head = String::new();
        let mut head_tokens = 0u64;
        let mut tail: VecDeque<(String, u64)> = VecDeque::new();
        let mut tail_tokens = 0u64;
        let handle = self.store.save_spool(&id, tool, file, |line| {
            tokens = tokens.saturating_add(estimate_plain_text_tokens(line));
            lines += 1;
            let prefix = preview::clip(line, self.limit, false);
            let prefix_tokens = estimate_plain_text_tokens(prefix);
            if head_tokens.saturating_add(prefix_tokens) <= self.limit {
                head.push_str(prefix);
                head_tokens += prefix_tokens;
            }
            let suffix = preview::clip(line, self.limit, true);
            let suffix_tokens = estimate_plain_text_tokens(suffix);
            if suffix_tokens > self.limit {
                return;
            }
            while tail_tokens.saturating_add(suffix_tokens) > self.limit {
                let Some((_, removed)) = tail.pop_front() else {
                    return;
                };
                tail_tokens = tail_tokens.saturating_sub(removed);
            }
            tail.push_back((suffix.to_owned(), suffix_tokens));
            tail_tokens += suffix_tokens;
        });
        let Ok(handle) = handle else {
            result
                .content
                .push(block("\n[完整输出存档失败，保留工具原有截断提示]".into()));
            return false;
        };
        if tokens <= self.limit {
            let _ = self.store.remove(&handle.id);
            return false;
        }
        let tail_text = tail.into_iter().map(|(line, _)| line).collect::<String>();
        let preview =
            preview::render_lines(&head, &tail_text, Some(&handle), self.limit, lines, true);
        publish(result, preview, Some(handle), lines, tokens, true);
        true
    }
}
