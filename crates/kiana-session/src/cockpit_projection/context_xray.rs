//! 按上下文来源分组展示提示与消息占用，让调用方能追查请求内容来自哪一层。

use kiana_agent_core::{AgentContext, AgentMessage};
use kiana_ai::types::{
    Message, Model, SystemContent, Usage, UserContent, UserContentBlock, UserMessage,
};
use kiana_ai::utils::estimate::{estimate_message_tokens, estimate_text_tokens};
use kiana_ai::utils::transcript::get_current_system_message;
use kiana_resources::system_prompt::{CacheTier, DYNAMIC_BOUNDARY, order_layered_prompt_sections};
use serde::Serialize;

use super::cache_ledger::{
    CacheLedgerSnapshot, CacheMissReason, CacheObserver, TrackedCacheRequest, missed_tokens,
};
use super::{MEMORY_CLOSE, MEMORY_OPEN, PIN_OPEN, memory_index_id, recalled_heading};

/// The request projection sent on the cockpit wire.
pub type ContextXRaySnapshot = ContextXRay;

#[derive(Clone, Debug, Serialize)]
pub struct ContextXRay {
    pub context_revision: u64,
    pub window_limit: u64,
    pub total_tokens: u64,
    pub cache_hit_ratio: f64,
    pub buckets: [ContextBucket; 5],
    pub system_prompt_layers: [SystemPromptLayer; 7],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_ledger: Option<CacheLedgerSnapshot>,
    #[serde(skip)]
    cache_request: Option<TrackedCacheRequest>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ContextBucket {
    pub kind: &'static str,
    pub tokens: u64,
    pub items: Vec<ContextItem>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ContextItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excludable: Option<bool>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SystemPromptLayer {
    pub layer: usize,
    pub cache: &'static str,
    pub tokens: u64,
    pub sections: Vec<String>,
}

impl ContextXRay {
    pub fn from_request(context: &AgentContext, model: &Model) -> Self {
        Self::from_tracked_request(context, model, None)
    }

    pub(super) fn from_tracked_request(
        context: &AgentContext,
        model: &Model,
        cache: Option<&CacheObserver>,
    ) -> Self {
        let messages: Vec<_> = context
            .messages
            .iter()
            .filter_map(AgentMessage::as_standard)
            .cloned()
            .collect();
        let mut view = Self {
            context_revision: 0,
            window_limit: model.context_window.unwrap_or(128_000).max(1),
            total_tokens: 0,
            cache_hit_ratio: 0.0,
            buckets: ["rules", "plan", "memory", "files", "history"].map(|kind| ContextBucket {
                kind,
                tokens: 0,
                items: Vec::new(),
            }),
            system_prompt_layers: std::array::from_fn(|index| SystemPromptLayer {
                layer: index + 1,
                cache: if index < 3 {
                    "CACHED_PREFIX"
                } else {
                    "DYNAMIC_SUFFIX"
                },
                tokens: 0,
                sections: Vec::new(),
            }),
            cache_ledger: None,
            cache_request: None,
        };
        let mut system = get_current_system_message(&messages);
        if let Some(sections) = system.as_mut().and_then(|system| system.sections.as_mut())
            && sections.contains_key("mode_contract")
        {
            order_layered_prompt_sections(sections);
        }
        if let Some(cache) = cache {
            let (request, ledger) = cache.prepare(context, model, system.as_ref());
            view.cache_request = Some(request);
            view.cache_ledger = ledger;
        }
        if let Some(system) = system {
            let system_tokens = estimate_message_tokens(&Message::System(system.clone()));
            let base = match system.content {
                SystemContent::Text(text) => estimate_text_tokens(&text),
                SystemContent::Blocks(blocks) => blocks
                    .into_iter()
                    .map(|block| estimate_text_tokens(&block.text))
                    .sum(),
            };
            if base > 0 {
                view.add_section("preamble", base);
            }
            for (name, text) in system.sections.into_iter().flatten() {
                if let Some(text) = text {
                    if name == "memory" {
                        view.add_memory_index(&text);
                    }
                    view.add_section(&name, estimate_text_tokens(&text));
                }
            }
            let counted: u64 = view.buckets.iter().map(|bucket| bucket.tokens).sum();
            view.buckets[0].tokens += system_tokens.saturating_sub(counted);
        }
        for message in &messages {
            let tokens = estimate_message_tokens(message);
            match message {
                Message::System(_) => {}
                Message::User(user) => view.add_user(user, tokens),
                Message::ToolResult(result) if result.tool_name == "read" => {
                    view.buckets[3].tokens += tokens
                }
                _ => view.buckets[4].tokens += tokens,
            }
        }
        view.total_tokens = view.buckets.iter().map(|bucket| bucket.tokens).sum();
        view
    }

    pub fn apply_usage(&mut self, usage: &Usage) {
        let missed = missed_tokens(usage);
        let input = missed.saturating_add(usage.cache_read);
        if input == 0 {
            return;
        }
        self.cache_hit_ratio = usage.cache_read as f64 / input as f64;
        if let Some(request) = &self.cache_request {
            if let Some(snapshot) = request.finish(usage) {
                self.cache_ledger = Some(snapshot);
            }
        } else {
            let mut snapshot = CacheLedgerSnapshot::default();
            snapshot.record(CacheMissReason::NormalSuffixGrowth, missed);
            self.cache_ledger = Some(snapshot);
        }
    }

    fn add_section(&mut self, name: &str, tokens: u64) {
        if name == DYNAMIC_BOUNDARY {
            return;
        }
        let layer = match name {
            "mode_contract" => 1,
            "truth_and_cockpit" => 2,
            "preamble" | "tools" | "rules" | "docs" => 3,
            "role_template" | "role_charter" | "workflow_node" | "addendum" | "output_language" => {
                4
            }
            "project_context" => 5,
            "skills" => 6,
            _ => 7,
        };
        let layer = &mut self.system_prompt_layers[layer - 1];
        layer.tokens += tokens;
        layer.sections.push(name.to_owned());
        let bucket = &mut self.buckets[match name {
            "planning" | "workflow_node" => 1,
            "memory" => 2,
            "project_context" => 3,
            _ => 0,
        }];
        bucket.tokens += tokens;
        bucket.items.push(ContextItem {
            id: Some(name.to_owned()),
            tokens,
            pinned: Some(matches!(
                CacheTier::for_section(name),
                Some(CacheTier::GlobalStatic | CacheTier::SessionStatic)
            )),
            ..Default::default()
        });
    }

    fn add_user(&mut self, user: &UserMessage, tokens: u64) {
        match &user.content {
            UserContent::Text(text) if user.timestamp == 0 && text.starts_with(PIN_OPEN) => {
                self.buckets[3].tokens += tokens;
                if let Some((path, _)) = text[PIN_OPEN.len()..].split_once("\">\n") {
                    self.buckets[3].items.push(ContextItem {
                        path: Some(
                            path.replace("&quot;", "\"")
                                .replace("&lt;", "<")
                                .replace("&gt;", ">")
                                .replace("&amp;", "&"),
                        ),
                        tokens,
                        pinned: Some(true),
                        ..Default::default()
                    });
                }
            }
            UserContent::Blocks(blocks) if matches!(blocks.as_slice(), [UserContentBlock::Text(text)] if text.text.starts_with(MEMORY_OPEN) && text.text.ends_with(MEMORY_CLOSE)) =>
            {
                self.buckets[2].tokens += tokens;
                if let [UserContentBlock::Text(text)] = blocks.as_slice() {
                    self.add_recalled(&text.text);
                }
            }
            _ => self.buckets[4].tokens += tokens,
        }
    }

    fn add_recalled(&mut self, text: &str) {
        let mut current: Option<ContextItem> = None;
        for line in text.lines() {
            if let Some((id, scope)) = recalled_heading(line) {
                if let Some(item) = current.take() {
                    self.buckets[2].items.push(item);
                }
                current = Some(ContextItem {
                    id: Some(id.to_owned()),
                    scope,
                    stale: Some(false),
                    excludable: Some(true),
                    ..Default::default()
                });
            } else if line == MEMORY_CLOSE {
                self.buckets[2].items.extend(current.take());
            }
            if let Some(item) = &mut current {
                item.tokens += estimate_text_tokens(line);
                if line.starts_with("[STALE") {
                    item.stale = Some(true);
                }
            }
        }
        self.buckets[2].items.extend(current);
    }

    fn add_memory_index(&mut self, text: &str) {
        let mut scope = None;
        for line in text.lines() {
            match line {
                "## User memory" => scope = Some("UserGlobal"),
                "## Project memory" => scope = Some("ProjectShared"),
                _ => {}
            }
            if let Some(id) = memory_index_id(line) {
                self.buckets[2].items.push(ContextItem {
                    id: Some(id.to_owned()),
                    scope,
                    tokens: estimate_text_tokens(line),
                    excludable: Some(true),
                    ..Default::default()
                });
            }
        }
    }
}
