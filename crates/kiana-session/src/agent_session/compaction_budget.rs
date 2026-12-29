//! Runtime compaction policy. Both manual and automatic requests use
//! the same scoped input and safe tool-pair boundaries.
use super::*;

type WorkInput = (Option<String>, Vec<String>, HashSet<String>);

pub(super) fn prepare_history(
    entries: &[SessionEntry],
    work: Option<&WorkInput>,
    settings: &CompactionSettings,
    config: &PruneConfig,
) -> (PruneOutcome, Option<CompactionPreparation>) {
    let attempt = |limits: &CompactionSettings, pruning: &PruneConfig| match work {
        Some((previous, _, included)) => {
            let preparation =
                prepare_compaction_scoped(entries, included, previous.clone(), limits);
            (
                PruneOutcome {
                    entries: entries.to_vec(),
                    pruned: Vec::new(),
                    tokens_saved: 0,
                    applied: false,
                },
                preparation,
            )
        }
        None => prepare_with_pruning(entries, limits, pruning),
    };
    let prepare = |limits: &CompactionSettings, pruning: &PruneConfig| {
        let (outcome, mut candidate) = attempt(limits, pruning);
        // A cut right between a user question and its reply has no tool
        // chain to split. Do not issue a second summary for one question.
        if let Some(prep) = &mut candidate
            && prep.is_split_turn
            && matches!(prep.turn_prefix_messages.as_slice(), [request] if request.role() == "user" && estimate_tokens(request) <= limits.keep_recent_tokens)
            && !prep.messages_to_summarize.is_empty()
        {
            prep.messages_to_summarize
                .append(&mut prep.turn_prefix_messages);
            prep.is_split_turn = false;
        }
        (outcome, candidate)
    };
    let initial = prepare(settings, config);
    if initial.1.is_some() || settings.keep_recent_tokens == 0 {
        return initial;
    }
    let active = entries
        .iter()
        .rev()
        .take_while(|entry| entry.kind() != "compaction")
        .filter(|entry| work.is_none_or(|(_, _, ids)| ids.contains(entry.id())))
        .filter_map(|entry| entry.message());
    let mut tokens = 0u64;
    let mut requests = 0;
    let mut has_tool = false;
    for message in active {
        // System state is not summary input and cannot consume the fallback retention budget.
        if message.role() == "system" {
            continue;
        }
        has_tool |= message.role() == "toolResult";
        if message.role() == "user" {
            requests += 1;
        }
        tokens = tokens.saturating_add(estimate_tokens(message));
    }
    if (requests < 2 && !has_tool) || tokens < 512 {
        return initial;
    }
    // Give older, unprotected tool results a chance to shrink before
    // declaring a no-op. The pipeline only commits edits with the summary.
    // Never apply global pruning to a Work checkpoint.
    let mut fallback = config.clone();
    fallback.protect_tokens = fallback.protect_tokens.min(tokens / 8);
    fallback.minimum_savings = fallback.minimum_savings.min(256);
    let limits = CompactionSettings {
        keep_recent_tokens: settings.keep_recent_tokens.min(tokens / 3),
        ..settings.clone()
    };
    let (outcome, mut candidate) = prepare(&limits, &fallback);
    if has_tool && let Some(prep) = &mut candidate {
        compact_older_tools(entries, work, &fallback, prep);
    }
    (outcome, candidate)
}

/// Work uses a checkpoint, so global edits would change another task's
/// projection. Only shorten the old, authorized summary input in memory.
/// Preserve the actual call/result pair and every protected tool.
fn compact_older_tools(
    entries: &[SessionEntry],
    work: Option<&WorkInput>,
    config: &PruneConfig,
    preparation: &mut CompactionPreparation,
) {
    use kiana_session_core::compaction::pruning::prune_tool_outputs;
    let visible: Vec<_> = entries
        .iter()
        .filter(|e| work.is_none_or(|(_, _, ids)| ids.contains(e.id())))
        .cloned()
        .collect();
    let view = prune_tool_outputs(&visible, config);
    if !view.applied {
        return;
    }
    for message in &mut preparation.messages_to_summarize {
        if message.role() != "toolResult" {
            continue;
        }
        if let Some(replacement) = visible
            .iter()
            .zip(&view.entries)
            .find(|(old, _)| old.message() == Some(message))
            .and_then(|(_, new)| new.message())
        {
            *message = replacement.clone();
        }
    }
}

/// On a small window, the fixed prompt and tool definitions can by
/// themselves fill the target. Re-summarizing a handful of new tokens then
/// costs more than it could save. Hard overflow and manual runs still win.
pub(super) fn negligible_followup(prep: &CompactionPreparation, window: u64) -> bool {
    prep.previous_summary.is_some()
        && prep.tokens_before < window
        && prep
            .messages_to_summarize
            .iter()
            .chain(&prep.turn_prefix_messages)
            .map(estimate_tokens)
            .fold(0, u64::saturating_add)
            < 128
}

/// Threshold work belongs at turn boundaries. Tool results continue
/// the current turn, even after the last call has left the scheduler.
pub(super) fn tool_chain(messages: &[AgentMessage]) -> bool {
    messages
        .iter()
        .rev()
        .find(|m| matches!(m.role(), "user" | "toolResult" | "assistant"))
        .is_some_and(|m| {
            m.role() == "toolResult"
                || as_assistant(m).is_some_and(|m| m.stop_reason == StopReason::ToolUse)
        })
}

/// Save the visible text that would be lost behind the summary. Only use
/// the prepared scope and its original archive target. Never recover omitted
/// entries, reasoning blocks, tool arguments, or the raw pre-redaction row.
pub(super) fn retain_and_archive(
    projection: &SessionProjection,
    work: Option<&WorkInput>,
    result: &mut CompactionResult,
    from_extension: bool,
    remaining: u64,
    config: &PruneConfig,
) -> Result<HashSet<String>, AgentSessionError> {
    let retained = retain_requests(projection, work, result, from_extension, remaining);
    let Some(archive) = config.archive.as_ref().filter(|_| !from_extension) else {
        return Ok(retained);
    };
    let mut text = String::new();
    let mut first = None;
    let mut last = None;
    if let Some((Some(previous), _, _)) = work {
        for reference in previous
            .lines()
            .filter(|line| line.starts_with("[archive artifact://"))
        {
            text.push_str(reference);
            text.push('\n');
        }
    }
    for entry in &projection.entries {
        let id = entry.source_entry.id();
        if id == result.first_kept_entry_id {
            break;
        }
        if retained.contains(id) || work.is_some_and(|(_, _, included)| !included.contains(id)) {
            continue;
        }
        for message in &entry.messages {
            if !matches!(
                message,
                AgentMessage::Standard(
                    Message::User(_) | Message::Assistant(_) | Message::ToolResult(_)
                )
            ) {
                continue;
            }
            let body = agent_message_text(message);
            if body.is_empty() {
                continue;
            }
            first.get_or_insert(id);
            last = Some(id);
            let source = match message {
                AgentMessage::Standard(Message::ToolResult(tool)) => {
                    format!("tool {}:{}", tool.tool_name, tool.tool_call_id)
                }
                _ => message.role().to_owned(),
            };
            text.push_str(&format!("[{source} {id}]\n{body}\n"));
        }
    }
    if let (Some(first), Some(last)) = (first, last) {
        let source = format!("history:{first}..{last}");
        let uri = archive
            .snapshot(&source, &text, true)
            .map_err(AgentSessionError::other)?;
        result.summary.push_str("\n\n");
        result
            .summary
            .push_str(&kiana_core::artifact_store::archive_notice(&uri, &source));
    }
    Ok(retained)
}

/// Preserve requests independently of their potentially very large tool results
/// and replies. Store only entry ids, never a second copy of the user data.
fn retain_requests(
    projection: &SessionProjection,
    work: Option<&WorkInput>,
    result: &mut CompactionResult,
    from_extension: bool,
    mut remaining: u64,
) -> HashSet<String> {
    if from_extension {
        return HashSet::new();
    }
    let candidates: Vec<_> = projection
        .entries
        .iter()
        .rev()
        .filter(|e| {
            work.is_none_or(|(_, _, included)| included.contains(e.source_entry.id()))
                && e.source_entry.message().is_some_and(|m| {
                    m.role() == "user" && e.messages.as_slice() == std::slice::from_ref(m)
                })
        })
        .take(3)
        .collect();
    // #475: the most recent user message is never summarized away by compaction,
    // regardless of keepRecentTokens. Older requests still respect that budget.
    let mut ids: Vec<String> = Vec::new();
    if let Some(latest) = candidates.first() {
        ids.push(latest.source_entry.id().to_owned());
    }
    for entry in candidates.iter().skip(1) {
        let cost = estimate_tokens(&entry.messages[0]);
        let Some(left) = remaining.checked_sub(cost) else {
            break;
        };
        remaining = left;
        ids.push(entry.source_entry.id().to_owned());
    }
    if work.is_none()
        && !ids.is_empty()
        && let Some(details) = result.details.as_mut().and_then(|d| d.as_object_mut())
    {
        details.insert("keptUserEntryIds".into(), serde_json::json!(ids));
    }
    ids.into_iter().collect()
}

impl Core {
    /// Reuse loader discovery so disabled files, project trust and escaping
    /// are identical on cold start and after each successful compaction.
    pub(super) fn refresh_after_compaction(&self) {
        *lock(&self.request_notes) = Default::default();
        self.reset_prompt_snapshot();
        if let Some(loader) = self.resource_loader_id.and_then(lookup_loader) {
            loader.refresh_project_instructions();
            if !self.refresh_memory_after_compaction()
                && let Some(options) = self.rebuild_system_prompt(&self.get_active_tool_names())
            {
                *lock(&self.run_system_prompt_options) = Some(options);
            }
        } else {
            self.refresh_memory_after_compaction();
        }
    }
}

impl Core {
    /// Reuse only a prefix that exactly matches the current authorized projection.
    /// PM, split, pruned or transformed turns use the windowed summarizer.
    pub(super) fn summary_prefix(
        &self,
        preparation: &CompactionPreparation,
        model: &Model,
    ) -> Option<TranscriptContext> {
        if preparation.is_split_turn
            || self.is_pm()
            || model.provider == kiana_ai::providers::faux::DEFAULT_PROVIDER
        {
            return None;
        }
        let projection = self.projection();
        let scope = self.resolve_scope_sync(&projection).ok()?;
        if !matches!(
            scope.status,
            crate::work_context::ScopeStatus::Unfocused
                | crate::work_context::ScopeStatus::LegacyChat
        ) {
            return None;
        }
        let mut context = self.scoped_request_copy(&scope);
        let mut expected = preparation.messages_to_summarize.iter();
        let mut end = 0;
        for (i, message) in context.messages.iter().enumerate() {
            if !matches!(message.role(), "system" | "compactionSummary") {
                if expected.next() != Some(message) {
                    return None;
                }
                if expected.len() == 0 {
                    end = i + 1;
                    break;
                }
            }
        }
        if end == 0 {
            return None;
        }
        context.messages.truncate(end);
        // 截断后的前缀会作为新的摘要请求上下文发送；提前清掉旧思考块和签名，
        // 不让被截断的绑定关系触发 400。
        super::fallback_models::strip_replay_signatures(&mut context.messages);
        self.replay_summary_notes(&scope, &mut context.messages);
        let messages = self.visible_declarations(context.messages);
        // Tool declarations are part of the projected system history. Using
        // the raw execution registry here would re-introduce hidden tools.
        Some(normalize_context(&Context {
            system_prompt: None,
            messages: (self.agent.convert_to_llm())(messages),
            tools: None,
        }))
    }
}

impl Core {
    /// Plans are session-wide. Restore their text only for legacy chat or
    /// when the same revision was actually written in this Agent segment.
    pub(super) fn recovery_plan_for(
        &self,
        scope: Option<&crate::work_context::ScopedProjection>,
        history: &[SessionEntry],
    ) -> PlanRecovery {
        let mut plan = self.plan_recovery();
        let Some(scope) = scope else {
            return plan;
        };
        if scope.status == crate::work_context::ScopeStatus::Unfocused {
            let start = history
                .iter()
                .rposition(|e| crate::work_context::focus_work_id(e).is_some())
                .map_or(0, |i| i + 1);
            let segment = plan_state::fold(&history[start..]);
            let current = self.plan_state_snapshot();
            if segment.plan_id.is_some()
                && segment.plan_id == current.plan_id
                && segment.revision == current.revision
            {
                plan.steps = segment.recovery().steps;
                return plan;
            }
        }
        plan.content = None;
        plan.steps.clear();
        plan
    }

    /// A scoped checkpoint is a custom entry, so the global compaction
    /// invalidation rule cannot see it. Ignore a retained assistant bill until
    /// the active conversation receives a new answer beyond this checkpoint.
    pub(super) fn scoped_token_count(
        &self,
        scope: &crate::work_context::ScopedProjection,
        history: &[SessionEntry],
    ) -> u64 {
        let estimate = estimate_context_tokens(&scope.messages);
        let Some(index) = estimate.last_usage_index else {
            return estimate.tokens;
        };
        let Some((checkpoint_id, _)) = scope.latest_checkpoint(history, &self.session_id()) else {
            return estimate.tokens;
        };
        let fresh = history
            .iter()
            .rev()
            .take_while(|e| e.id() != checkpoint_id)
            .any(|e| {
                e.message() == scope.messages.get(index)
                    && scope.included_entry_ids.iter().any(|id| id == e.id())
            });
        if fresh {
            estimate.tokens
        } else {
            estimate_messages_tokens(&scope.messages)
        }
    }
}

impl AgentSession {
    /// Counts are scoped to the current chat. Work checkpoints are not
    /// global compaction entries and do not clear any other transcript.
    pub fn compaction_counts(&self) -> (usize, usize) {
        let requests = self
            .core
            .scoped_request_projection()
            .1
            .messages
            .iter()
            .filter(|m| m.role() == "user")
            .count();
        let checkpoints = self
            .foreground_entries()
            .iter()
            .filter(|e| {
                e.kind() == "compaction" || crate::work_context::work_checkpoint(e).is_some()
            })
            .count();
        (requests, checkpoints)
    }
}

impl Core {
    pub(super) fn exceeds_compaction_threshold(
        &self,
        model: &Model,
        projection: &SessionProjection,
    ) -> bool {
        let context_window = model.context_window.unwrap_or(0);
        if context_window == 0 {
            return false;
        }
        let settings = self.compaction_settings(Some(model));
        let branch = self.with_session(SessionManager::current_branch_shared);
        // Applied 下按当前 Work 的视图估算：其它 Work 的片段不会推高阈值。
        let (tokens, in_chain) = match self.resolve_scope_sync(projection) {
            Ok(mut scope) if scope.status.is_filtered() => {
                self.select_desk_history(projection, &mut scope);
                (
                    self.scoped_token_count(&scope, &branch),
                    tool_chain(&scope.messages),
                )
            }
            Ok(_) => (
                estimate_projected_context_tokens(projection, &branch).tokens,
                tool_chain(&projection.messages),
            ),
            Err(_) => return false,
        };
        self.compaction_threshold_reached(tokens, in_chain, context_window, &settings)
    }

    /// 与 [`Self::exceeds_compaction_threshold`] 相同，但复用同一请求里已经算好的
    /// `scoped`，避免重复解析 Work 作用域。
    pub(super) fn exceeds_compaction_threshold_with_scoped(
        &self,
        model: &Model,
        projection: &SessionProjection,
        scoped: &crate::work_context::ScopedProjection,
    ) -> bool {
        let context_window = model.context_window.unwrap_or(0);
        if context_window == 0 {
            return false;
        }
        let settings = self.compaction_settings(Some(model));
        let branch = self.with_session(SessionManager::current_branch_shared);
        let (tokens, in_chain) = if scoped.status.is_filtered() {
            (
                self.scoped_token_count(scoped, &branch),
                tool_chain(&scoped.messages),
            )
        } else {
            (
                estimate_projected_context_tokens(projection, &branch).tokens,
                tool_chain(&projection.messages),
            )
        };
        self.compaction_threshold_reached(tokens, in_chain, context_window, &settings)
    }

    fn compaction_threshold_reached(
        &self,
        tokens: u64,
        in_chain: bool,
        context_window: u64,
        settings: &CompactionSettings,
    ) -> bool {
        // A normal threshold crossing waits until the chain finishes. An
        // unsendable continuation still needs preflight overflow recovery.
        if in_chain
            && tokens.saturating_add(kiana_ai::request_policy::OUTPUT_RESERVE_TOKENS)
                < context_window
        {
            return false;
        }
        should_compact(tokens, context_window, settings)
    }

    pub(super) fn compaction_settings(&self, model: Option<&Model>) -> CompactionSettings {
        let resolved = match model {
            Some(model) => self.settings_manager.compaction_for_model(model),
            None => self.settings_manager.get_compaction_settings(None),
        };
        match resolved {
            Ok(settings) => CompactionSettings {
                enabled: settings.enabled,
                reserve_tokens: settings.reserve_tokens as u64,
                keep_recent_tokens: settings.keep_recent_tokens as u64,
            },
            Err(_) => CompactionSettings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_budget_excludes_system_messages_in_chat_and_work() {
        let mut manager = SessionManager::in_memory("/", None, None).unwrap();
        manager
            .append_message(AgentMessage::Standard(Message::System(SystemMessage {
                role: SystemRole::System,
                content: SystemContent::Text("system ".repeat(20_000)),
                sections: None,
                tools_added: None,
                tools_removed: None,
                timestamp: 1,
            })))
            .unwrap();
        for n in 0..3 {
            manager
                .append_message(AgentMessage::Standard(Message::User(UserMessage {
                    role: UserRole::User,
                    content: UserContent::Text(format!("request {n}: {}", "detail ".repeat(300))),
                    timestamp: n + 2,
                })))
                .unwrap();
        }
        let entries = manager.current_branch_shared();
        let settings = CompactionSettings::default();
        let config = PruneConfig::default();
        let ids = entries.iter().map(|entry| entry.id().to_owned()).collect();
        let work = (None, Vec::new(), ids);
        for scope in [None, Some(&work)] {
            let (_, candidate) = prepare_history(&entries, scope, &settings, &config);
            let candidate = candidate.expect("older conversation should be summarized");
            assert!(!candidate.messages_to_summarize.is_empty());
            assert!(
                candidate
                    .messages_to_summarize
                    .iter()
                    .all(|m| m.role() != "system")
            );
            assert!(
                candidate
                    .messages_to_summarize
                    .iter()
                    .any(|m| m.role() == "user")
            );
        }
    }
}
