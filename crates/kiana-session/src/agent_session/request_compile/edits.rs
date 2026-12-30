//! Focused PM edits are a reversible overlay on D2. It is never installed
//! in the agent history, worker inputs, background turns, or PM Home.
use super::*;
use crate::context_edits::{Change, EditDiff, EditStatus, ManagerUsage, Peek, ShadowEdit};
use journal::{Entry, Head, Scope, Stage};
use kiana_config::settings::WorkContextEdits as Edits;
use serde::{Deserialize, Serialize};

mod journal;
mod model;
mod tool;

#[derive(Default)]
pub(super) struct State {
    // Only manual opt-in retains the last typed request and the user's
    // currently inspected snapshot. They are never written to the ledger.
    last: Mutex<Option<Snapshot>>,
    inspected: Mutex<Option<Snapshot>>,
    status: Mutex<Option<(Scope, EditStatus)>>,
    attempted: Mutex<Option<(Scope, String)>>,
}

#[derive(Clone)]
struct Snapshot {
    scope: Scope,
    turn: String,
    request: Arc<TranscriptContext>,
}

impl State {
    pub(super) fn sent(&self, id: &str) {
        if let Some((_, status)) = lock(&self.status).as_mut()
            && status.entry_id.as_deref() == Some(id)
            && status.status == "recorded"
        {
            status.enforced = true;
            status.status = "enforced".into();
        }
    }

    fn publish(&self, scope: &Scope, status: EditStatus) {
        *lock(&self.status) = Some((scope.clone(), status));
    }

    fn current(&self, scope: &Scope) -> Option<EditStatus> {
        lock(&self.status)
            .as_ref()
            .filter(|(s, _)| s == scope)
            .map(|(_, view)| view.clone())
    }

    fn cache(&self, scope: &Scope, turn: &str, request: &TranscriptContext) {
        *lock(&self.last) = Some(Snapshot {
            scope: scope.clone(),
            turn: turn.into(),
            request: Arc::new(request.clone()),
        });
        let mut inspected = lock(&self.inspected);
        if inspected
            .as_ref()
            .is_some_and(|s| s.scope != *scope || s.turn != turn)
        {
            *inspected = None;
        }
    }

    fn first_attempt(&self, scope: &Scope, turn: &str) -> bool {
        let mut attempted = lock(&self.attempted);
        if attempted
            .as_ref()
            .is_some_and(|(s, t)| s == scope && t == turn)
        {
            return false;
        }
        *attempted = Some((scope.clone(), turn.to_owned()));
        true
    }
}

impl Core {
    /// Drop the old inspection immediately on a focus marker. Recompute the
    /// PM-only tool loadout lazily before either the UI or the next request
    /// reads it, just as for a registration change.
    pub(in crate::agent_session) fn context_focus_changed(&self) {
        self.invalidate_prompt_snapshot();
        lock(&self.pending_instruction_overlays)
            .retain(|pending| !pending.message_key.starts_with("prompt-note:"));
        let state = &self.compiler.edits;
        let had_snapshot = lock(&state.last).take().is_some();
        *lock(&state.inspected) = None;
        *lock(&state.status) = None;
        *lock(&state.attempted) = None;
        if had_snapshot || self.settings_manager.get_work_context_controls().edits != Edits::Off {
            self.pending_tool_refresh
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

type Prepared = (TranscriptContext, Option<(String, EditDiff)>);

/// Confirm a pending proposal against the *new* envelope. A completed
/// peek/tool pair may have been appended since the proposal. Resolve every
/// target again by position and content hash, and fully re-attest the bytes.
fn apply(
    core: &Core,
    model: &Model,
    binding: &Binding,
    head: &Head,
    request: TranscriptContext,
    mut entry: Entry,
) -> Result<Prepared, String> {
    let peek = Peek::inspect(&request)?;
    let candidate = ShadowEdit::preview(&request, &peek.base, &entry.changes, entry.limit);
    let Ok(shadow) = candidate else {
        core.compiler.edits.publish(
            &entry.scope,
            EditStatus {
                entry_id: head.current.as_ref().map(|(id, _)| id.clone()),
                manager: entry.manager,
                status: "rejected".into(),
                usage: entry.usage,
                diff: None,
                enforced: false,
            },
        );
        head.check(core, binding)?;
        return Ok((request, None));
    };
    let edited = shadow.enforce(&request)?;
    precheck_input_with_defaults(&edited, model).map_err(|_| "编辑后的输入超限。")?;
    entry.stage = Stage::Applied;
    entry.diff = Some(shadow.diff().clone());
    let id = head.append(core, binding, &entry)?;
    core.compiler
        .edits
        .publish(&entry.scope, entry.view(id.clone()));
    if core.compile_binding(RequestPurpose::MainTurn).as_ref() != Some(binding)
        || !core.with_session(|m| m.get_leaf_id() == Some(id.as_str()))
    {
        return Err("发送前上下文记录已变化。".into());
    }
    Ok((edited, Some((id, shadow.diff().clone()))))
}

fn restored(core: &Core, binding: &Binding, head: &Head, scope: &Scope) -> Result<bool, String> {
    let Some((id, entry)) = &head.current else {
        return Ok(false);
    };
    if entry.stage == Stage::Undo {
        let restored = Entry::cleared(
            scope.clone(),
            Stage::Restored,
            head.turn.clone(),
            id.clone(),
        );
        let restored_id = head.append(core, binding, &restored)?;
        core.compiler
            .edits
            .publish(scope, restored.view(restored_id));
        return Ok(true);
    }
    Ok(entry.stage == Stage::Restored && entry.turn == head.turn)
}

fn replay(head: &Head, binding: &Binding, pm: &Model) -> Option<Entry> {
    let (id, entry) = head.current.as_ref()?;
    if !entry.active() {
        return None;
    }
    if entry.manager {
        let limit = binding
            .controls
            .intervention(&format!("{}/{}", pm.provider, pm.id))
            .limit();
        if binding.controls.manager_model.is_none()
            || entry.turn != head.turn
            || entry.limit > limit
            || entry
                .changes
                .iter()
                .any(|c| c.op == crate::context_edits::Operation::Pin)
        {
            return None;
        }
    } else if binding.controls.edits != Edits::Enforce {
        return None;
    }
    Some(Entry {
        prior: Some(id.clone()),
        turn: head.turn.clone(),
        ..entry.clone()
    })
}

pub(super) async fn prepare(
    core: &Core,
    pm: &Model,
    request: TranscriptContext,
    binding: &Binding,
) -> Result<Prepared, String> {
    let state = &core.compiler.edits;
    let scope = Scope::new(binding);
    let head = Head::read(core, &scope)?;
    if binding.controls.edits != Edits::Off {
        state.cache(&scope, &head.turn, &request);
    }
    if restored(core, binding, &head, &scope)? {
        return Ok((request, None));
    }
    if let Some(entry) = replay(&head, binding, pm) {
        return apply(core, pm, binding, &head, request, entry);
    }
    if binding.controls.manager_model.is_none()
        || head.turn.is_empty()
        || !state.first_attempt(&scope, &head.turn)
    {
        return Ok((request, None));
    }
    let peek = Peek::inspect(&request)?;
    head.check(core, binding)?;
    let outcome = model::propose(core, pm, binding, &peek).await;
    head.check(core, binding)?;
    if core
        .agent
        .signal()
        .is_some_and(|signal| signal.is_cancelled())
        || core.current_model().is_none_or(|model| {
            model.id != pm.id
                || model.provider != pm.provider
                || model.api != pm.api
                || model.base_url != pm.base_url
        })
    {
        return Err("整理期间请求已取消或切换了模型。".into());
    }
    if outcome.changes.is_empty() {
        state.publish(
            &scope,
            EditStatus {
                entry_id: None,
                manager: true,
                enforced: false,
                status: outcome.status.into(),
                diff: None,
                usage: outcome.usage,
            },
        );
        return Ok((request, None));
    }
    let entry = Entry {
        scope,
        stage: Stage::Proposed,
        prior: None,
        manager: true,
        turn: head.turn.clone(),
        changes: outcome.changes,
        limit: outcome.limit,
        diff: None,
        usage: outcome.usage,
    };
    apply(core, pm, binding, &head, request, entry)
}

/// Rebuild a dry request from today's authorized projection. No new
/// inference, archive writes, grant consumption or history changes.
fn inspection(core: &Core) -> Result<TranscriptContext, String> {
    let model = core.current_model().ok_or("请选择模型。")?;
    let (_, scoped) = core.scoped_request_projection();
    let raw = transcript_for_context(&core.scoped_request_copy(&scoped));
    let Some(mut binding) = core.compile_binding(RequestPurpose::MainTurn) else {
        return Ok(raw);
    };
    if binding.mode != Mode::On {
        return Ok(raw);
    }
    binding.mode = Mode::Shadow;
    let draft = native::compile(core, &model, &raw, &binding, core.output_archive())
        .map_err(|e| e.to_string())?;
    let (request, _) = draft.finish(&binding)?;
    Ok(request)
}

impl AgentSession {
    /// Load the current session's Work contract when inspecting an opted-in
    /// edit immediately after reopening, before the first PM turn.
    pub async fn refresh_context_edit_scope(&self) {
        if !self.is_streaming()
            && !self.is_compacting()
            && self.core.is_pm()
            && self.core.settings_manager.get_work_context_compiler() == Mode::On
            && self
                .core
                .settings_manager
                .get_work_context_controls()
                .enabled()
        {
            self.core.refresh_work_scope().await;
        }
    }

    /// Local dry projection of the next request, before any future
    /// user input or extension transform. Never call the side model here.
    pub fn peek_context(&self) -> Result<Peek, String> {
        let core = &self.core;
        let binding = core.compile_binding(RequestPurpose::MainTurn);
        let request = inspection(core)?;
        if core.compile_binding(RequestPurpose::MainTurn) != binding {
            return Err("查看期间工作或权限发生变化，请重试。".into());
        }
        let mut peek = Peek::inspect(&request)?;
        let Some(binding) = binding.filter(|b| b.controls.enabled()) else {
            for segment in &mut peek.segments {
                segment.editable = false;
                segment.excerpt = None;
            }
            return Ok(peek);
        };
        if let Ok(head) = Head::read(core, &Scope::new(&binding))
            && let Some(pm) = core.current_model()
            && let Some(overlay) = replay(&head, &binding, &pm)
            && let Ok(shadow) =
                ShadowEdit::preview(&request, &peek.base, &overlay.changes, overlay.limit)
        {
            return Peek::inspect(&shadow.enforce(&request)?);
        }
        Ok(peek)
    }

    /// Last scoped diff or attempt. An old session record alone does not
    /// prove a provider accepted a stream in this process.
    pub fn context_edit_status(&self) -> Option<EditStatus> {
        let binding = self.core.compile_binding(RequestPurpose::MainTurn)?;
        if !binding.controls.enabled() {
            return None;
        }
        let scope = Scope::new(&binding);
        let head = Head::read(&self.core, &scope).ok()?;
        let cached = self.core.compiler.edits.current(&scope);
        if let Some(view) = cached
            && (view.entry_id.is_none()
                || view.entry_id.as_deref() == head.current.as_ref().map(|(id, _)| id.as_str()))
        {
            return Some(view);
        }
        head.current.map(|(id, entry)| entry.view(id))
    }

    /// Undo the selected overlay. Durable history is append-only, so the
    /// next dispatch uses the original projection, including after reopen.
    pub fn undo_context_edit(&self, expected: Option<&str>) -> Result<String, String> {
        if self.is_streaming()
            || self.is_compacting()
            || self
                .core
                .is_agent_run_active
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err("请先等待本次请求结束。".into());
        }
        let core = &self.core;
        let binding = core
            .compile_binding(RequestPurpose::MainTurn)
            .filter(|b| b.controls.enabled())
            .ok_or("当前 Work 没有启用上下文编辑。")?;
        let scope = Scope::new(&binding);
        let head = Head::read(core, &scope)?;
        let (id, entry) = head
            .current
            .as_ref()
            .filter(|(_, e)| e.active())
            .ok_or("当前没有可撤销的上下文编辑。")?;
        if expected.is_some_and(|e| e != id) || entry.scope != scope {
            return Err("编辑记录已变化，请重新查看。".into());
        }
        let undo = Entry::cleared(scope.clone(), Stage::Undo, head.turn.clone(), id.clone());
        let undo_id = head.append(core, &binding, &undo)?;
        core.compiler.edits.publish(&scope, undo.view(undo_id));
        Ok(id.clone())
    }
}
