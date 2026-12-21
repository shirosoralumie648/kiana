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
        let mut tail = VecDeque::new();
        let handle = self.store.save_spool(&id, tool, file, |line| {
            tokens = tokens.saturating_add(estimate_plain_text_tokens(line));
            lines += 1;
            let bounded = line.len().min(16 * 1024);
            if lines <= 40 {
                head.push_str(&line[..line.floor_char_boundary(bounded)]);
            } else {
                if tail.len() == 40 {
                    tail.pop_front();
                }
                tail.push_back(line[line.ceil_char_boundary(line.len() - bounded)..].to_owned());
            }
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
        for line in tail {
            head.push_str(&line);
        }
        let preview = preview::render_lines(&head, Some(&handle), self.limit, lines);
        publish(result, preview, Some(handle), lines, tokens);
        true
    }
}
