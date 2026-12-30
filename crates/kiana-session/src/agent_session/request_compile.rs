//! Bind preparation to the dispatch that consumes it. D2 sees the provider's
//! normalized transcript after extension transforms and before the transport.
//! Shadow is intentionally a dry run, including for the archive writer.
use super::*;
use crate::work_context::{ContextScopeError, RequestAttestation, RequestPurpose};
use crate::work_d0::{Digest, WorkUid, intent::GoalContract};
use crate::work_d1_shared::WorkspaceDigest;
use crate::work_d2::{AuthorityDigest, ContextEpoch, EvidenceRevision};
use kiana_ai::{AiError, AiErrorKind};
use kiana_config::settings::WorkContextCompiler as Mode;

use kiana_tools::definition::archive::OutputArchive;
mod edits;
mod native;
mod report;
use report::Report;

pub(super) const WORK_COMPILE_ENTRY: &str = "kiana.work.compile";

pub(super) struct Pending {
    pub attestation: RequestAttestation,
    pub binding: Option<Binding>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Contract {
    writable_owner: Option<String>,
    revision: u64,
    intent: u64,
    run: Option<String>,
    objective: String,
    locked: Option<GoalContract>,
    facts: Vec<String>,
}

impl Contract {
    pub(super) fn from_record(record: &crate::work_engine::WorkEngineRecord) -> Self {
        let header = record.projected_header();
        let Some(control) = record
            .current
            .as_ref()
            .map(|w| &w.control)
            .or_else(|| header.as_ref().map(|h| &h.control))
        else {
            return Self::default();
        };
        let revision = record.current.as_ref().map_or_else(
            || header.as_ref().map_or(0, |h| h.revision),
            |w| w.revision.0,
        );
        let run = record
            .current
            .as_ref()
            .and_then(|w| w.active_run.as_ref())
            .or_else(|| header.as_ref().and_then(|h| h.active_run_id.as_ref()))
            .map(|run| run.0.clone());
        let objective = control
            .objective
            .clone()
            .or_else(|| header.as_ref().map(|h| h.objective.clone()))
            .unwrap_or_default();
        let locked = control.goal_contract.clone().or_else(|| {
            header.as_ref().and_then(|h| {
                GoalContract::from_work_spec(
                    &objective,
                    &h.acceptance_criteria,
                    &h.constraints,
                    &[],
                )
                .ok()
            })
        });
        let facts = control
            .facts
            .values()
            .map(|f| f.correction.clone())
            .collect();
        let writable_owner = record
            .current
            .as_ref()
            .map(|w| &w.owner.0)
            .or_else(|| header.as_ref().map(|h| &h.owner_conversation_id))
            .filter(|owner| record.is_writable_by(owner))
            .cloned();
        Self {
            writable_owner,
            revision,
            run,
            intent: control.intent_revision,
            objective,
            locked,
            facts,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Binding {
    session: String,
    work: WorkUid,
    contract: Contract,
    attachment: Option<Digest>,
    tier: Option<(
        crate::work_d2::ModelTierProfile,
        crate::work_d2::ContextStrategy,
    )>,
    authority: AuthorityDigest,
    workspace: WorkspaceDigest,
    epoch: ContextEpoch,
    mode: Mode,
    controls: kiana_config::settings::WorkContextControls,
    purpose: RequestPurpose,
}

impl Core {
    /// A raw history may overflow before C1 is applied. Only defer the
    /// compaction fallback when a write-free projection fits the same
    /// provider check. Dispatch always rechecks the final transformed input.
    pub(super) fn compiled_history_fits(&self, model: &Model, request: &TranscriptContext) -> bool {
        let Some(mut binding) = self.compile_binding(RequestPurpose::MainTurn) else {
            return false;
        };
        if binding.mode != Mode::On {
            return false;
        }
        binding.mode = Mode::Shadow;
        binding.attachment = None;
        native::compile(self, model, request, &binding, self.output_archive())
            .ok()
            .and_then(|plan| plan.finish(&binding).ok())
            .is_some_and(|(projected, _)| precheck_input_with_defaults(&projected, model).is_ok())
    }

    pub(super) fn compile_binding(&self, purpose: RequestPurpose) -> Option<Binding> {
        if !self.is_pm() && purpose != RequestPurpose::SubagentTurn {
            return None;
        }
        let mode = self.settings_manager.get_work_context_compiler();
        if mode == Mode::Off {
            return None;
        }
        let session = self.session_id();
        let (id, uid) = self.active_notification_scope();
        let work = WorkUid(uid.unwrap_or_else(|| format!("session-{session}-{}", id.unwrap_or(0))));
        let mut contract = lock(&self.work_scope)
            .contracts
            .get(&work.0)
            .cloned()
            .unwrap_or_default();
        // A child receives only its own assigned task and tool list, never
        // the parent Work's private facts, constraints or project notes.
        if purpose != RequestPurpose::MainTurn {
            contract.objective.clear();
            contract.locked = None;
            contract.facts.clear();
        }
        let (marker, pinned_uid) = self.with_session(|manager| {
            crate::work_context::work_branch_rev(manager)
                .find(|e| crate::work_context::focus_work_id(e).is_some())
                .map(|e| {
                    (
                        Some(e.id().to_owned()),
                        crate::work_context::focus_work_uid(e) == Some(work.as_str()),
                    )
                })
                .unwrap_or_default()
        });
        let permission = lock(&self.permissions)
            .as_ref()
            .map(|engine| format!("{:?} {:?}", engine.mode(), engine.policy()));
        let desk = self.desk_view();
        let scope = desk
            .as_ref()
            .map(|d| (d.scope.as_ref().map(|s| &s.key), d.review, d.facts));
        let bytes = kiana_json::stringify_native(&serde_json::json!([
            session,
            work,
            marker,
            contract.run,
            permission,
            scope,
            format!("{purpose:?}")
        ]));
        let authority = AuthorityDigest::from_bytes(bytes.as_bytes());
        let workspace = WorkspaceDigest::from_bytes(self.cwd.as_bytes());
        let epoch = ContextEpoch(contract.intent);
        let attachment = lock(&self.compiler.attachment)
            .as_ref()
            .filter(|(uid, _)| uid == work.as_str() && purpose == RequestPurpose::MainTurn)
            .map(|(_, digest)| digest.clone());
        let tier = lock(&self.compiler.tier).clone();
        let controls = if purpose == RequestPurpose::MainTurn
            && mode == Mode::On
            && id.is_some()
            && pinned_uid
            && self.is_pm()
            && contract.writable_owner.as_ref() == Some(&session)
        {
            self.settings_manager.get_work_context_controls()
        } else {
            Default::default()
        };
        Some(Binding {
            controls,
            session,
            work,
            authority,
            workspace,
            epoch,
            mode,
            contract,
            purpose,
            attachment,
            tier,
        })
    }
}

pub(super) fn denied(message: impl std::fmt::Display) -> AiError {
    AiError::new(
        AiErrorKind::Request,
        format!("Work 上下文编译失败，请求未发送。{message}"),
    )
    .with_name("WorkContextCompilationFailed")
}

/// Consume only a matching, single-use grant for the correct request class.
/// Scripted providers keep their previous test seam unless enforcement is on.
fn project_for_model(model: &Model, context: TranscriptContext) -> TranscriptContext {
    kiana_ai::api::input_projection::project_transcript_for_model(model, context)
}

#[allow(clippy::result_large_err)]
pub(super) fn verify_dispatch_attestation(
    weak: &Weak<Core>,
    model: &Model,
    context: TranscriptContext,
    attestations: &Mutex<Vec<Pending>>,
    last_scope_error: &Mutex<Option<ContextScopeError>>,
    child: bool,
    worker_archive: Option<OutputArchive>,
) -> Result<(TranscriptContext, Option<Report>), AiError> {
    let core = weak.upgrade().ok_or_else(|| denied("会话已关闭。"))?;
    let digest = core.wire_digest_cached(&context.as_context().messages);
    let internal = fast_mode::INTERNAL_REQUEST.try_with(|()| ()).is_ok();
    let matches_role = |p| match p {
        RequestPurpose::MainTurn => !child && !internal,
        RequestPurpose::SubagentTurn => child,
        _ => !child && internal,
    };
    let pending = {
        let mut slot = lock(attestations);
        if let Some(index) = slot
            .iter()
            .rposition(|p| p.attestation.digest == digest && matches_role(p.attestation.purpose))
        {
            slot.remove(index)
        } else {
            if model.provider == kiana_ai::providers::faux::DEFAULT_PROVIDER
                && core.settings_manager.get_work_context_compiler() != Mode::On
            {
                return Ok((project_for_model(model, context), None));
            }
            let error = match slot
                .iter()
                .rev()
                .find(|p| matches_role(p.attestation.purpose))
            {
                None => ContextScopeError::ContextAttestationMissing,
                Some(previous) => ContextScopeError::ContextAttestationMismatch {
                    expected: previous.attestation.digest.chars().take(16).collect(),
                    actual: digest.chars().take(16).collect(),
                },
            };
            drop(slot);
            *lock(last_scope_error) = Some(error.clone());
            return Err(error.to_ai_error());
        }
    };
    let purpose = pending.attestation.purpose;
    let current = core.compile_binding(purpose);
    if current != pending.binding {
        return Err(denied("授权、焦点或工作版本已变化，请重新发起请求。"));
    }
    let Some(binding) = current else {
        return Ok((project_for_model(model, context), None));
    };
    // The attestation above covers the raw transcript. Budgets must see the
    // request the model will actually receive, so project images first.
    let context = project_for_model(model, context);
    let store = if child {
        worker_archive
    } else {
        core.output_archive()
    };
    let projection = match native::compile(&core, model, &context, &binding, store) {
        Ok(projection) => projection,
        Err(error) if binding.mode == Mode::Shadow => {
            if let Some(runtime) = &core.continuity {
                runtime.push_diagnostic(format!("Work shadow compilation: {error}"));
            }
            return Ok((project_for_model(model, context), None));
        }
        Err(error) => return Err(denied(error)),
    };
    let latest = core
        .compile_binding(purpose)
        .ok_or_else(|| denied("焦点已变化。"))?;
    let (compiled, report) = projection.finish(&latest).map_err(denied)?;
    let request = if binding.mode == Mode::On {
        compiled
    } else {
        context
    };
    let request = project_for_model(model, request);
    if purpose == RequestPurpose::MainTurn
        && let Some(revision) = lock(&core.last_context_revision).as_mut()
    {
        revision.set_final_digest(core.wire_digest_cached(&request.as_context().messages));
        revision.token_estimate = native::estimate_input_tokens(&request);
    }
    Ok((request, (!internal).then_some(report)))
}

#[derive(Default)]
pub(super) struct Runtime {
    edits: edits::State,
    attachment: Mutex<Option<(String, Digest)>>,
    pub(super) tier: Mutex<
        Option<(
            crate::work_d2::ModelTierProfile,
            crate::work_d2::ContextStrategy,
        )>,
    >,
}

impl Runtime {
    /// A user can quote a workbench tag. Only move the message actually
    /// attached by this host, with the matching authorized Work identity.
    pub(super) fn pin_work_attachment(
        &self,
        scoped: &crate::work_context::ScopedProjection,
        extras: &[AgentMessage],
    ) {
        *lock(&self.attachment) = match (scoped.work_uid.as_ref(), extras.last()) {
            (Some(uid), Some(AgentMessage::Standard(Message::User(user)))) => match &user.content {
                UserContent::Text(text)
                    if text.starts_with("<pm-workbench ") || text.starts_with("<work-context ") =>
                {
                    Some((uid.clone(), Digest::from_bytes(text.as_bytes())))
                }
                _ => None,
            },
            _ => None,
        };
    }
}

impl Core {
    pub(super) fn wire_digest_cached(&self, messages: &[kiana_ai::types::Message]) -> String {
        self.telemetry.wire_digest_cached(messages)
    }

    /// A separate, single-use grant per dispatch keeps concurrent workers
    /// with identical prompts from consuming one another's authorization.
    pub(super) fn attested_child_stream(
        &self,
        inner: StreamFn,
        apply_policy: bool,
        archive: Option<OutputArchive>,
    ) -> StreamFn {
        let owner = lock(&self.self_ref).clone();
        let session = self.session_id();
        let origin = self.active_notification_scope();
        Arc::new(move |model, context, mut options| {
            let owner = owner.clone();
            let archive = archive.clone();
            let inner = Arc::clone(&inner);
            let session = session.clone();
            let origin = origin.clone();
            Box::pin(async move {
                let core = owner.upgrade().ok_or_else(|| denied("会话已关闭。"))?;
                let purpose = RequestPurpose::SubagentTurn;
                let binding = core.compile_binding(purpose);
                let moved =
                    core.session_id() != session || origin != core.active_notification_scope();
                if moved && binding.as_ref().is_some_and(|b| b.mode == Mode::On) {
                    return Err(denied("子任务已离开原 Work，不能跨范围发送。"));
                }
                let grants = Mutex::new(vec![Pending {
                    attestation: RequestAttestation {
                        digest: core.wire_digest_cached(&context.as_context().messages),
                        purpose,
                        created_at_ms: now_ms().max(0) as u64,
                    },
                    binding,
                }]);
                let (context, report) = verify_dispatch_attestation(
                    &owner,
                    &model,
                    context,
                    &grants,
                    &core.last_context_error,
                    true,
                    archive,
                )?;
                if apply_policy {
                    let mut simple = options.take().unwrap_or_default();
                    apply_session_request_policy(&model, &context, &mut simple)?;
                    options = Some(simple);
                }
                let stream = inner(model, context, options).await?;
                if !moved && let Some(report) = report {
                    report.observe(&stream, owner);
                }
                Ok(stream)
            })
        })
    }
}

impl AgentSession {
    /// Fleet's native transport owns budget settlement and request policy.
    /// Give it the final compiled request, including when the host injects
    /// its own transport through SessionFleetExecutor::with_stream.
    pub(crate) fn attested_fleet_stream(
        &self,
        inner: StreamFn,
        archive: Option<OutputArchive>,
    ) -> StreamFn {
        self.core.attested_child_stream(inner, false, archive)
    }

    /// Install an independently admitted profile for a provider/model pair.
    /// Absent, nonmatching and unadmitted strategies always fall back to C1.
    /// Passing None clears the host override for subsequent requests.
    pub fn set_work_context_profile(
        &self,
        admission: Option<(
            crate::work_d2::ModelTierProfile,
            crate::work_d2::ContextStrategy,
        )>,
    ) {
        *lock(&self.core.compiler.tier) = admission;
    }
}
