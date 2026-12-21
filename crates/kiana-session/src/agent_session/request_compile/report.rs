//! Durable, non-content projection for compile.report. Cache usage is read
//! from the actual terminal response, never inferred from an estimate.
use super::*;
use crate::work_d2::{CompiledContext, ContextStrategy};
use kiana_session_core::work_protocol::partitions::{
    CompileItem, CompileItemState, CompileReport, CompileStrategy, ConcordCounts,
    InvalidationCounts,
};

pub(in crate::agent_session) struct Report {
    binding: Option<Binding>,
    applied: Option<String>,
    session: String,
    purpose: RequestPurpose,
    mode: Mode,
    input: u64,
    before: u64,
    prefix: String,
    work_prefix: String,
    masked: u32,
    archives: Vec<String>,
    view: CompileReport,
}

impl Report {
    pub(super) fn new(
        binding: &Binding,
        plan: &CompiledContext,
        before: u64,
        shared_prefix: Digest,
        input: u64,
        archives: Vec<String>,
        reserve: u64,
    ) -> Self {
        let masked = archives.len() as u32;
        let strategy = match plan.strategy {
            ContextStrategy::C1Masking => CompileStrategy::C1,
            ContextStrategy::C2ReFold => CompileStrategy::C2ReFold,
            ContextStrategy::C3Sch => CompileStrategy::C3Sch,
        };
        let run_id = binding
            .contract
            .run
            .clone()
            .unwrap_or_else(|| format!("turn-{}", &plan.envelope_digest.0[..24]));
        let items = vec![CompileItem {
            id: "context".into(),
            state: if masked == 0 {
                CompileItemState::Fresh
            } else {
                CompileItemState::Patched
            }
            .into(),
            reason: Some(format!("{}: masked {masked}", binding.mode.as_str())),
        }];
        let view = CompileReport {
            work_uid: binding.work.0.clone(),
            run_id,
            strategy: strategy.into(),
            cached_input_tokens: 0,
            uncached_input_tokens: 0,
            thinking_reserve: reserve,
            concord: ConcordCounts {
                fresh: plan.included.len() as u32,
                patched: 0,
                suppressed: plan.excluded.len() as u32,
            },
            invalidation_counts: InvalidationCounts {
                checked: (plan.included.len() + plan.excluded.len()) as u32,
                invalidated: plan.excluded.len() as u32,
            },
            items,
            attestation_ref: Some(plan.envelope_digest.0.clone()),
        };
        Self {
            binding: binding.controls.enabled().then(|| binding.clone()),
            applied: None,
            session: binding.session.clone(),
            purpose: binding.purpose,
            mode: binding.mode,
            input,
            before,
            prefix: shared_prefix.0,
            work_prefix: plan.prefix_digest.0.clone(),
            masked,
            archives: if binding.mode == Mode::On && binding.purpose == RequestPurpose::MainTurn {
                archives
            } else {
                Vec::new()
            },
            view,
        }
    }

    /// Only focused, user-enabled MainTurn requests have an edit binding.
    pub(in crate::agent_session) async fn prepare_edits(
        &mut self,
        owner: &Weak<Core>,
        model: &Model,
        request: TranscriptContext,
    ) -> Result<TranscriptContext, String> {
        let Some(binding) = self.binding.as_ref() else {
            return Ok(request);
        };
        let core = owner.upgrade().ok_or("会话已关闭。")?;
        let (request, applied) = Box::pin(edits::prepare(&core, model, request, binding)).await?;
        if let Some((id, diff)) = applied {
            self.applied = Some(id);
            self.input = native::estimate_input_tokens(&request);
            self.view.attestation_ref = Some(diff.after);
            self.view.items.push(CompileItem {
                id: "pm-context-edit".into(),
                state: CompileItemState::Patched.into(),
                reason: Some(format!("{} checked changes", diff.changes.len())),
            });
            if let Some(revision) = lock(&core.last_context_revision).as_mut() {
                revision.set_final_digest(crate::work_context::wire_digest(
                    &request.as_context().messages,
                ));
                revision.token_estimate = self.input;
            }
        }
        Ok(request)
    }

    pub(in crate::agent_session) fn observe(
        mut self,
        stream: &kiana_ai::event_stream::AssistantMessageEventStream,
        owner: Weak<Core>,
    ) {
        if let Some(id) = self.applied.take()
            && let Some(core) = owner.upgrade()
        {
            core.compiler.edits.sent(&id);
        }
        stream.on_usage(move |usage| {
            let Some(core) = owner.upgrade() else { return };
            self.view.cached_input_tokens = usage.cache_read;
            self.view.uncached_input_tokens = usage.input.saturating_add(usage.cache_write);
            let event = serde_json::json!({
                "sessionId":self.session, "workUid":self.view.work_uid,"runId":self.view.run_id,
                "purpose":format!("{:?}",self.purpose),"mode":self.mode.as_str(),
                "archiveIds": self.archives,
                "estimatedBefore": self.before, "estimatedAfter":self.input,
                "prefixDigest":self.prefix,"workPrefixDigest":self.work_prefix,"masked":self.masked,"report":self.view
            });
            if let Err(reason) =
                core.append_work_control(&self.session, "kiana.work.compile", event)
                && let Some(runtime) = &core.continuity
            {
                runtime.push_diagnostic(format!("Work compile report: {reason}"));
            }
        });
    }
}
