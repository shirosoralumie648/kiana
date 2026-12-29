//! Visible text and refusal deltas in a Chat Completions stream.

use indexmap::IndexMap;
use serde_json::{Map, Value};

use super::CompletionsStreamState;
use crate::model_refusal::MODEL_REFUSAL_DIAGNOSTIC;
use crate::types::{
    AssistantContentBlock, AssistantMessageDiagnostic, AssistantMessageEvent, TextContent,
};

impl CompletionsStreamState<'_> {
    pub(super) fn append_text_deltas(&mut self, delta: &Map<String, Value>) {
        for (field, refusal) in [("content", false), ("refusal", true)] {
            if let Some(text) = delta
                .get(field)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            {
                self.append_text(text, refusal);
            }
        }
    }

    /// Keep the two delta channels in separate blocks, including when they interleave.
    /// The heading travels in the text event so existing renderers and older readers display it.
    fn append_text(&mut self, text: &str, refusal: bool) {
        let (index, prefix) = match self.text_block {
            Some((index, same_channel)) if same_channel == refusal => (index, ""),
            previous => {
                let index = self.output.content.len();
                self.output
                    .content
                    .push(AssistantContentBlock::Text(TextContent::default()));
                self.text_block = Some((index, refusal));
                let prefix = if refusal {
                    self.output.diagnostics.get_or_insert_with(Vec::new).push(
                        AssistantMessageDiagnostic {
                            kind: MODEL_REFUSAL_DIAGNOSTIC.into(),
                            timestamp: self.output.timestamp,
                            details: Some(IndexMap::from([(
                                "contentIndex".into(),
                                Value::from(index),
                            )])),
                            ..Default::default()
                        },
                    );
                    if previous.is_some() {
                        "\n\n模型拒答："
                    } else {
                        "模型拒答："
                    }
                } else if previous.is_some() {
                    "\n\n"
                } else {
                    ""
                };
                self.push(AssistantMessageEvent::TextStart {
                    content_index: index,
                    partial: self.partial(),
                });
                (index, prefix)
            }
        };
        let delta = format!("{prefix}{text}");
        if let Some(AssistantContentBlock::Text(block)) = self.output.content.get_mut(index) {
            block.text.push_str(&delta);
        }
        self.push(AssistantMessageEvent::TextDelta {
            content_index: index,
            delta,
            partial: self.partial(),
        });
    }
}
