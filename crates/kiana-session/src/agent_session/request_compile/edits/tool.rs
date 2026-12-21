//! Only admitted PM calls arrive here, after focused_header and check_scope.
//! Bind the proposal to the snapshot that this PM actually inspected.
use super::*;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Peek {},
    Propose { base: String, changes: Vec<Change> },
}

impl Core {
    pub(in crate::agent_session) fn context_edits_available(&self) -> bool {
        self.is_pm()
            && self.active_work_id().is_some()
            && self.settings_manager.get_work_context_compiler() == Mode::On
            && self.settings_manager.get_work_context_controls().edits != Edits::Off
    }

    pub(in crate::agent_session) fn propose_context_edit(
        &self,
        args: JsonValue,
    ) -> Result<String, String> {
        let binding = self
            .compile_binding(RequestPurpose::MainTurn)
            .filter(|b| b.controls.edits != Edits::Off && self.context_edits_available())
            .ok_or("当前 PM 未启用上下文编辑。")?;
        let action: Action = serde_json::from_value(args)
            .map_err(|_| "请使用 peek 或携带 base 和 changes 的 propose。")?;
        let scope = Scope::new(&binding);
        let state = &self.compiler.edits;
        let head = Head::read(self, &scope)?;
        let snapshot = match action {
            Action::Peek {} => lock(&state.last).clone(),
            Action::Propose { .. } => lock(&state.inspected).clone(),
        }
        .filter(|snapshot| snapshot.scope == scope && snapshot.turn == head.turn)
        .ok_or("当前请求没有可用的预览，请先调用 peek。")?;
        let peek = Peek::inspect(&snapshot.request)?;
        let Action::Propose { base, changes } = action else {
            head.check(self, &binding)?;
            *lock(&state.inspected) = Some(snapshot);
            // Include older editable candidates even on long tool threads.
            let candidates: Vec<_> = peek
                .segments
                .iter()
                .filter(|s| s.editable)
                .take(12)
                .collect();
            return Ok(kiana_json::stringify_native(&serde_json::json!({
                "base":peek.base,"source":"rule-compiler","segments":peek.segments.len(),
                "editable":candidates,"protected":peek.segments.iter().filter(|s|!s.editable).count(),
                "limit":4,"mode":if binding.controls.edits==Edits::Shadow{"shadow"}else{"enforce"}
            })));
        };
        // An unadvertised ID, even if guessed, cannot be selected.
        let shown: Vec<_> = peek
            .segments
            .iter()
            .filter(|s| s.editable)
            .take(12)
            .map(|s| &s.id)
            .collect();
        if changes
            .iter()
            .flat_map(|c| &c.targets)
            .any(|id| !shown.contains(&id))
        {
            return Err("只能选择本次预览列出的可编辑片段。".into());
        }
        let shadow = ShadowEdit::preview(&snapshot.request, &base, &changes, 4)?;
        head.check(self, &binding)?;
        let diff = shadow.diff().clone();
        let status = if binding.controls.edits == Edits::Shadow {
            EditStatus {
                entry_id: None,
                manager: false,
                status: "shadow".into(),
                diff: Some(diff),
                usage: None,
                enforced: false,
            }
        } else {
            let entry = Entry {
                scope: scope.clone(),
                stage: Stage::Proposed,
                turn: head.turn.clone(),
                prior: head.current.as_ref().map(|(id, _)| id.clone()),
                manager: false,
                limit: 4,
                changes,
                diff: Some(diff),
                usage: None,
            };
            let id = head.append(self, &binding, &entry)?;
            entry.view(id)
        };
        lock(&state.inspected).take();
        let result = kiana_json::stringify_native(
            &serde_json::to_value(&status).map_err(|_| "无法编码上下文差异。")?,
        );
        state.publish(&scope, status);
        Ok(result)
    }
}
