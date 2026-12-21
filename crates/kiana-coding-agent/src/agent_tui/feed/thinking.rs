//! Display only the plain text returned by the provider. Signatures, encrypted
//! replay data and redacted blocks are never a fallback for missing text.
//! Timing is local to this run and never added to the saved conversation.
use super::*;
use kiana_config::settings::schema::ThinkingDisplay;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Thinking {
    pub(super) display: ThinkingDisplay,
    by_index: BTreeMap<usize, usize>,
}

pub(super) struct Block {
    start: Instant,
    elapsed: Option<Duration>,
    pub(super) body: String,
    pub(super) expanded: bool,
    redacted: bool,
    restored: bool,
}

impl Block {
    fn new(display: ThinkingDisplay) -> Self {
        Self {
            body: String::new(),
            start: Instant::now(),
            elapsed: None,
            expanded: display == ThinkingDisplay::Expanded,
            redacted: false,
            restored: false,
        }
    }

    pub(super) fn visible(&self) -> bool {
        !self.redacted && (self.elapsed.is_none() || !self.body.trim().is_empty())
    }

    fn finish(&mut self) {
        self.elapsed.get_or_insert_with(|| self.start.elapsed());
    }

    pub(super) fn lines(&self, t: Theme, width: usize) -> Vec<String> {
        let width = width.saturating_sub(3);
        let Some(elapsed) = self.elapsed else {
            let label = match self.start.elapsed().as_secs() {
                0 => "思考中".to_owned(),
                secs => format!("思考中 · {secs} 秒"),
            };
            let last = self
                .body
                .lines()
                .rev()
                .find(|line| !line.trim().is_empty())
                .unwrap_or_default();
            let mut lines = vec![format!("   {}", t.ink(Hint, &label))];
            if !last.is_empty() {
                lines.push(format!("   {}", t.ink(Hint, &clip(last, width))));
            }
            return lines;
        };
        let title = if self.restored {
            "思考内容".to_string()
        } else if elapsed.as_secs() == 0 {
            "思考了 <1 秒".to_string()
        } else {
            format!("思考了 {} 秒", elapsed.as_secs())
        };
        let arrow = if self.expanded { "▾" } else { "▸" };
        let mut lines = vec![format!("   {}", t.ink(Hint, &format!("{title} {arrow}")))];
        if self.expanded {
            for line in wrap(&self.body, width) {
                lines.push(format!("   {}", t.ink(Text, &line)));
            }
        }
        lines
    }
}

impl Feed {
    /// Each response can return several blocks interleaved with text. Their
    /// provider indices only identify blocks within this assistant message.
    pub(in crate::agent_tui) fn thinking_packet(&mut self, packet: &Value) -> bool {
        if self.thinking.display == ThinkingDisplay::Hidden {
            return false;
        }
        match text(&packet["type"]) {
            "message_update" => self.thinking_delta(&packet["assistantMessageEvent"]),
            "message_end" if packet["message"]["role"] == "assistant" => {
                self.thinking_message(&packet["message"], false);
                self.end_thinking();
                false
            }
            "message_start" | "agent_settled" => {
                self.end_thinking();
                false
            }
            _ => false,
        }
    }

    fn block_at(&mut self, index: usize) -> &mut Block {
        let id = *self.thinking.by_index.entry(index).or_insert_with(|| {
            let id = self.rows.len();
            self.rows
                .push(Entry::Thinking(Block::new(self.thinking.display)));
            id
        });
        let Entry::Thinking(block) = &mut self.rows[id] else {
            unreachable!()
        };
        block
    }

    fn thinking_delta(&mut self, change: &Value) -> bool {
        let event = text(&change["type"]);
        if !matches!(event, "thinking_start" | "thinking_delta" | "thinking_end") {
            return false;
        }
        let index = change["contentIndex"].as_u64().unwrap_or_default() as usize;
        let partial = &change["partial"]["content"][index];
        let block = self.block_at(index);
        if partial["redacted"] == true || block.redacted {
            block.redacted = true;
            block.body.clear();
            return false;
        }
        match event {
            "thinking_delta" => block.body.push_str(text(&change["delta"])),
            "thinking_end" => {
                if let Some(full) = change["content"].as_str().filter(|s| !s.is_empty()) {
                    block.body = full.to_owned();
                }
                block.finish();
            }
            _ => {}
        }
        true
    }

    pub(super) fn thinking_message(&mut self, message: &Value, restored: bool) {
        if self.thinking.display == ThinkingDisplay::Hidden {
            return;
        }
        for (index, value) in message["content"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if value["type"] != "thinking" {
                continue;
            }
            let block = self.block_at(index);
            block.redacted |= value["redacted"] == true;
            if block.redacted {
                block.body.clear();
            } else if let Some(full) = value["thinking"].as_str().filter(|s| !s.is_empty()) {
                block.body = full.to_string();
            }
            block.restored = restored;
            block.finish();
        }
    }

    pub(super) fn end_thinking(&mut self) {
        for (_, row) in std::mem::take(&mut self.thinking.by_index) {
            if let Entry::Thinking(block) = &mut self.rows[row] {
                block.finish();
            }
        }
    }
}
