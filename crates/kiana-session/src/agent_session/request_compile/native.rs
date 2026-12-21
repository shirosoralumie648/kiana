//! Adapter from D2 zones to a native transcript. Opaque group handles avoid
//! round-tripping image blocks, signatures or tool arguments through text.
use super::*;
use crate::work_d2::{
    CompletionCap, ContextStrategy, EffectiveThinking, InputStamp, ModelTierProfile,
    PhysicalEndpointId,
    compiler::{
        self, CompileError, CompileInput, EpochState, FinalizedContext, HistoryEntry, HistoryItem,
        PrefixInput, ProviderCodec, ProviderEnvelope, Scoped, StrategyHistory,
    },
    concord::{ConcordState, TrustedFileSnapshot, reconcile},
};
use kiana_ai::request_policy::OUTPUT_RESERVE_TOKENS;
use kiana_tools::definition::archive::OutputArchive;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use tokio_util::sync::CancellationToken;

pub(super) struct Projection {
    binding: Binding,
    finalized: FinalizedContext,
    rendered: Rendered,
    before: u64,
    shared_prefix: Digest,
    reserve: u64,
}

impl Projection {
    /// Recheck the current grant and the exact typed request passed to
    /// StreamFn. A second conversion or a changed tool schema is a mismatch.
    pub(super) fn finish(self, current: &Binding) -> Result<(TranscriptContext, Report), String> {
        if &self.binding != current {
            return Err("Work 或权限在编译期间发生了变化。".into());
        }
        let stamp = InputStamp {
            work: current.work.clone(),
            workspace: current.workspace.clone(),
            authority: current.authority.clone(),
            epoch: current.epoch,
            evidence: EvidenceRevision(current.contract.revision),
            intent: current
                .contract
                .locked
                .as_ref()
                .map(GoalContract::revision)
                .unwrap_or_default(),
        };
        let bytes = encode(&self.rendered.context).map_err(|e| e.to_string())?;
        let valid = self
            .finalized
            .with_attestation(&stamp, |rendered| rendered == bytes)
            .map_err(|err| err.to_string())?;
        if !valid
            || self.finalized.context().envelope_digest != Digest::from_bytes(bytes.as_bytes())
        {
            return Err("最终消息或工具定义与编译结果不一致。".into());
        }
        let report = Report::new(
            current,
            self.finalized.context(),
            self.before,
            self.shared_prefix,
            self.finalized.input_tokens(),
            self.rendered.masked,
            self.reserve,
        );
        Ok((self.rendered.context, report))
    }
}

// A usage sample refers to a different projection after C1 masks an
// observation. Recount the actual messages, including the tool schemas.
pub(super) fn estimate_input_tokens(request: &TranscriptContext) -> u64 {
    request
        .as_context()
        .messages
        .iter()
        .map(|m| {
            kiana_session_core::compaction::estimate_tokens(&AgentMessage::Standard(m.clone()))
        })
        .fold(0, u64::saturating_add)
}

fn encode(request: &TranscriptContext) -> Result<String, CompileError> {
    serde_json::to_value(request.as_context())
        .map(|value| kiana_json::stringify_native(&value))
        .map_err(|_| CompileError::Render("invalid transcript".into()))
}

struct Rendered {
    context: TranscriptContext,
    masked: u32,
}

struct Codec<'a> {
    /// Shared prefix holds only the authorized leading system message.
    prefix: Vec<Message>,
    groups: Vec<Vec<Message>>,
    archive: Option<OutputArchive>,
    persist: bool,
    zone_a: &'a str,
    rendered: RefCell<Option<Rendered>>,
}

fn note(text: String) -> Message {
    Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text),
        timestamp: 0,
    })
}

/// Only complete, text-only, successful old observations can be replaced.
/// A missing store (including ephemeral sessions) preserves the original.
fn mask(result: &mut ToolResultMessage, store: &OutputArchive, persist: bool) -> bool {
    if result.is_error || result.content.is_empty() {
        return false;
    }
    let Some(parts) = result
        .content
        .iter()
        .map(|block| match block {
            UserContentBlock::Text(value) => Some(value.text.as_str()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let body = parts.join("\n");
    if body.len() <= 200 {
        return false;
    }
    let source = format!("{}:{}", result.tool_name, result.tool_call_id);
    let Ok(uri) = store.snapshot(&source, &body, persist) else {
        return false;
    };
    let source: String = source
        .chars()
        .filter(|c| c.is_ascii_graphic())
        .take(64)
        .collect();
    let text = format!("[archive {uri} source={source}]");
    result.content = vec![UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text,
        text_signature: None,
    })];
    result.details = None;
    result.nested_calls = None;
    true
}

impl ProviderCodec for Codec<'_> {
    fn render(&self, envelope: &ProviderEnvelope<'_>) -> Result<String, CompileError> {
        if envelope.zone_a_bytes() != self.zone_a {
            return Err(CompileError::SnapshotMismatch {
                field: "system prefix",
            });
        }
        let mut messages = self.prefix.clone();
        // Private goals, corrections and management notes are user data.
        // Never mix them into the account-wide system prompt or tool list.
        for attachment in envelope.work_attachments {
            messages.push(note((*attachment).to_owned()));
        }
        let mut masked = 0u32;
        let mut next = 0;
        for item in envelope
            .zone_c
            .entries
            .iter()
            .chain(&envelope.zone_d.recent_turns)
        {
            let HistoryEntry::NativeGroup {
                index,
                mask: hidden,
            } = item
            else {
                return Err(CompileError::Render("unexpected history format".into()));
            };
            if *index != next {
                // Older turns require a real checkpoint. Never let D2's
                // optional-history budget erase a user instruction.
                return Err(CompileError::Render(
                    "历史仍超出预算，需要先压缩会话。".into(),
                ));
            }
            next += 1;
            let group = &self.groups[*index];
            let old = complete(group)
                && (*hidden
                    || (*index < envelope.zone_c.entries.len()
                        && envelope.zone_c.strategy != ContextStrategy::C1Masking));
            for mut message in group.iter().cloned() {
                if old
                    && let Some(store) = self.archive.as_ref()
                    && let Message::ToolResult(result) = &mut message
                    && mask(result, store, self.persist)
                {
                    masked += 1;
                }
                messages.push(message);
            }
        }
        if next != self.groups.len() {
            return Err(CompileError::Render("缺少近期消息，请先压缩会话。".into()));
        }
        let context = TranscriptContext::from_normalized(Context {
            system_prompt: None,
            messages,
            tools: None,
        });
        let rendered = encode(&context)?;
        self.rendered.replace(Some(Rendered { context, masked }));
        Ok(rendered)
    }

    fn input_tokens(&self, _: &str) -> Option<u64> {
        self.rendered
            .borrow()
            .as_ref()
            .map(|r| estimate_input_tokens(&r.context))
    }
}

/// Split at an assistant boundary. Every parallel call and its results
/// belong to one group. A partial batch always remains in the active tail.
fn groups(messages: Vec<Message>) -> Vec<Vec<Message>> {
    let mut groups: Vec<Vec<Message>> = Vec::new();
    for message in messages {
        if let Message::ToolResult(result) = &message
            && let Some(batch) = groups.last_mut()
            && let Some(Message::Assistant(reply)) = batch.first()
            && reply.content.iter().any(
                |b| matches!(b, AssistantContentBlock::ToolCall(c) if c.id == result.tool_call_id),
            )
        {
            batch.push(message);
        } else {
            groups.push(vec![message]);
        }
    }
    groups
}

fn complete(batch: &[Message]) -> bool {
    let Some(Message::Assistant(reply)) = batch.first() else {
        return false;
    };
    let calls = reply
        .content
        .iter()
        .filter_map(|b| match b {
            AssistantContentBlock::ToolCall(c) => Some(c.id.as_str()),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let results = batch
        .iter()
        .filter_map(|m| match m {
            Message::ToolResult(r) => Some(r.tool_call_id.as_str()),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    !calls.is_empty() && calls == results && results.len() + 1 == batch.len()
}

/// Count exchanges instead of individual results. A parallel batch must
/// never be divided by the retention boundary.
fn recent_boundary(batches: &[Vec<Message>], strategy: ContextStrategy) -> usize {
    let keep = match strategy {
        ContextStrategy::C1Masking | ContextStrategy::C2ReFold => 3,
        ContextStrategy::C3Sch => 1,
    };
    batches
        .iter()
        .enumerate()
        .rev()
        .filter_map(|(i, group)| complete(group).then_some(i))
        .nth(keep - 1)
        .unwrap_or(0)
}

fn prefix_and_notes(
    request: &TranscriptContext,
    binding: &Binding,
) -> (Vec<Message>, Vec<String>, Vec<Vec<Message>>) {
    let mut messages = request.as_context().messages.clone();
    let mut prefix = Vec::new();
    if matches!(messages.first(), Some(Message::System(_))) {
        let mut head = messages.remove(0);
        if let Message::System(m) = &mut head {
            m.timestamp = 0;
        }
        prefix.push(head);
    }
    let mut private = Vec::new();
    if let Some(hash) = &binding.attachment
        && let Some(at) = messages.iter().rposition(|m| {
            matches!(
            m, Message::User(UserMessage { content: UserContent::Text(text), .. })
                if &Digest::from_bytes(text.as_bytes()) == hash)
        })
        && let Message::User(UserMessage {
            content: UserContent::Text(text),
            ..
        }) = messages.remove(at)
    {
        private.push(text);
    }
    if !binding.contract.facts.is_empty()
        || binding.contract.locked.is_some()
        || !binding.contract.objective.is_empty()
    {
        let fields = serde_json::json!({
            "objective": binding.contract.objective,
            "locked": binding.contract.locked.as_ref().map(|goal| serde_json::json!({
                "must": goal.clauses().values().collect::<Vec<_>>(),
                "must_not": goal.must_not().values().collect::<Vec<_>>(),
            })),
            "corrections": binding.contract.facts,
        });
        private.insert(
            0,
            format!(
                "<work-goal source=\"user_data\">\n{}\n</work-goal>",
                kiana_json::stringify_native(&fields).replace('<', "\\u003c")
            ),
        );
    }
    (prefix, private, groups(messages))
}

fn profile(
    core: &Core,
    model: &Model,
    binding: &Binding,
) -> Result<(ModelTierProfile, ContextStrategy), CompileError> {
    let window = model
        .context_window
        .filter(|w| *w != 0)
        .ok_or(CompileError::UnknownMetering)?;
    let endpoint = PhysicalEndpointId(format!("{}/{}", model.provider, model.id));
    let thinking = match core.agent.thinking_level() {
        ModelThinkingLevel::Off => EffectiveThinking::Off,
        ModelThinkingLevel::Minimal => EffectiveThinking::Minimal,
        ModelThinkingLevel::Low => EffectiveThinking::Low,
        ModelThinkingLevel::Medium => EffectiveThinking::Medium,
        ModelThinkingLevel::High => EffectiveThinking::High,
        ModelThinkingLevel::Xhigh | ModelThinkingLevel::Max => EffectiveThinking::Xhigh,
    };
    if let Some((tier, choice)) = &binding.tier
        && tier.endpoint == endpoint
        && tier.thinking == thinking
        && tier.admitted.contains(choice)
    {
        let mut tier = tier.clone();
        tier.context_window = tier.context_window.min(window);
        return Ok((tier, *choice));
    }
    Ok((
        ModelTierProfile {
            endpoint,
            thinking,
            admitted: BTreeSet::from([ContextStrategy::C1Masking]),
            context_window: window,
            completion: CompletionCap::Shared(window),
            max_thinking_reserve: 0,
            min_visible_output: OUTPUT_RESERVE_TOKENS.saturating_add(1),
        },
        ContextStrategy::C1Masking,
    ))
}

/// Project an already filtered request. D2's file evidence table is empty
/// for native messages: a tool result is not a freshly verified observation.
pub(super) fn compile(
    core: &Core,
    model: &Model,
    request: &TranscriptContext,
    binding: &Binding,
) -> Result<Projection, CompileError> {
    let (tier, strategy) = profile(core, model, binding)?;
    let (head, private, batches) = prefix_and_notes(request, binding);
    let base = serde_json::to_value(&head)
        .map_err(|_| CompileError::Render("invalid system prompt".into()))?;
    let tools = head
        .first()
        .and_then(|m| match m {
            Message::System(s) => s.tools_added.as_deref(),
            _ => None,
        })
        .unwrap_or_default();
    // A shared system prompt may only contain shared invariants. A private
    // Work contract is frozen separately and placed directly behind it.
    let prefix = EpochState::new(
        binding.epoch,
        PrefixInput {
            work: &binding.work,
            authority: &binding.authority,
            system_prefix: &kiana_json::stringify_native(&base),
            authorized_tools: tools,
            objective: &binding.contract.objective,
            goal: binding
                .contract
                .locked
                .as_ref()
                .unwrap_or(&GoalContract::default()),
        },
    )?;
    let revision = binding.contract.revision;
    let state = ConcordState::new(
        binding.work.clone(),
        EvidenceRevision(revision),
        revision,
        [],
    )
    .map_err(|e| CompileError::Render(e.to_string()))?;
    let evidence = reconcile(
        state.scoped_evidence(&BTreeMap::new()),
        TrustedFileSnapshot {
            work: &binding.work,
            workspace: &binding.workspace,
            authority: &binding.authority,
            files: &BTreeMap::new(),
        },
    )
    .map_err(|e| CompileError::Render(e.to_string()))?;
    let cut = recent_boundary(&batches, strategy);
    let history = (0..batches.len())
        .map(|index| Scoped {
            work: binding.work.clone(),
            dependencies: vec![],
            value: HistoryItem::NativeGroup { index },
        })
        .collect::<Vec<_>>();
    let (older, recent) = history.split_at(cut);
    let attachments = private
        .into_iter()
        .map(|value| Scoped {
            work: binding.work.clone(),
            dependencies: vec![],
            value,
        })
        .collect::<Vec<_>>();
    let codec = Codec {
        prefix: head,
        groups: batches,
        zone_a: prefix.prefix_bytes(),
        archive: core.output_archive(),
        persist: binding.mode == Mode::On,
        rendered: RefCell::default(),
    };
    let input = CompileInput {
        prefix: &prefix,
        evidence: &evidence,
        endpoint: &tier.endpoint,
        profile: Some(&tier),
        fallback_limits: None,
        requested_strategy: strategy,
        facts: &[],
        history: older,
        strategy_history: (strategy != ContextStrategy::C1Masking).then_some(StrategyHistory {
            strategy,
            entries: older,
            fold_boundary: Some(cut as u64),
        }),
        recent_turns: recent,
        current_user_input: "",
        unresolved_failures: &[],
        pending_items: &[],
        attachments: &attachments,
        required_evidence: &BTreeSet::new(),
    };
    let finalized = compiler::compile(&input, &codec, &CancellationToken::new())?;
    let rendered = codec
        .rendered
        .into_inner()
        .ok_or(CompileError::UnknownMetering)?;
    Ok(Projection {
        binding: binding.clone(),
        finalized,
        rendered,
        before: estimate_input_tokens(request),
        shared_prefix: Digest::from_bytes(kiana_json::stringify_native(&base).as_bytes()),
        reserve: tier.max_thinking_reserve,
    })
}
