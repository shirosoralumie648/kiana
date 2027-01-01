//! Anchor live plan and PM snapshots to an authorized request prefix. They
//! are derived state, never additional messages in the human transcript.
//! A compaction, branch change or permission binding change starts a new log.
use super::plan_tools::{plan_prompt, plan_reminder};
use super::*;
use crate::work_context::ScopedProjection;

#[derive(Default)]
pub(super) struct Notes {
    owner: String,
    ids: Vec<String>,
    snapshot: Option<String>,
    plan: Option<String>,
    history: Vec<(usize, AgentMessage)>,
    pub(super) reminder: plan_reminder::State,
}

fn user_note(text: String, timestamp: i64) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text),
        timestamp,
    }))
}

struct NotesUpdate<'a> {
    scope: &'a ScopedProjection,
    owner: String,
    messages: &'a mut Vec<AgentMessage>,
    home: Option<String>,
    plan: Option<String>,
    extra: Option<String>,
    before_input: bool,
}

impl Notes {
    fn reanchor(
        &mut self,
        scope: &ScopedProjection,
        owner: &str,
        message_count: usize,
        home: Option<&str>,
    ) {
        // A truncated or forked timeline must not see notes from a later turn.
        if self.owner != owner
            || !scope.included_entry_ids.starts_with(&self.ids)
            || self.history.iter().any(|(at, _)| *at > message_count)
            || (self.snapshot.is_some() && home.is_none())
        {
            *self = Self {
                owner: owner.to_owned(),
                ..Default::default()
            };
        }
    }

    fn update(&mut self, update: NotesUpdate<'_>) {
        self.reanchor(
            update.scope,
            &update.owner,
            update.messages.len(),
            update.home.as_deref(),
        );
        let NotesUpdate {
            scope,
            owner: _,
            messages,
            home,
            plan,
            extra,
            before_input,
        } = update;
        self.ids.clone_from(&scope.included_entry_ids);
        let end = messages.len();
        if let Some(next) = home
            && self.snapshot.as_ref() != Some(&next)
        {
            let command = self
                .snapshot
                .as_ref()
                .map_or_else(|| next.clone(), |old| delta(old, &next));
            // Keep the latest user/tool exchange contiguous for PM providers.
            // A task may also change during a tool cycle. Never insert its
            // change before an already transmitted question or split a pair.
            let at = if before_input
                && matches!(
                    messages.last(),
                    Some(AgentMessage::Standard(Message::User(_)))
                ) {
                end.saturating_sub(1)
            } else {
                end
            };
            self.history.push((at, user_note(command, now_ms())));
            self.snapshot = Some(next);
        }
        if self.plan != plan {
            let text = plan.clone().unwrap_or_else(|| "<plan-state active=\"false\">Plan mode is off. Earlier plan reminders are no longer active.</plan-state>".to_owned());
            self.history.push((end, user_note(text, now_ms())));
            self.plan = plan;
        }
        if let Some(extra) = extra {
            self.history.push((end, user_note(extra, now_ms())));
        }
        // Reverse replay keeps multiple reminders on the same boundary in
        // insertion order. Never change a saved message or tool result.
        for (index, note) in self.history.iter().rev() {
            messages.insert(*index, note.clone());
        }
    }
}

/// Changes in bounded inbox lines are data. The PM can tell removed items
/// from new ones without another full inventory or private project history.
fn delta(old: &str, new: &str) -> String {
    let old_lines = old.lines().collect::<HashSet<_>>();
    let new_lines = new.lines().collect::<HashSet<_>>();
    let mut text = String::from("<pm-home-delta source=\"user_data\">\n");
    for line in old.lines().filter(|s| !new_lines.contains(s)) {
        text.push_str(&format!("- {line}\n"));
    }
    for line in new.lines().filter(|s| !old_lines.contains(s)) {
        text.push_str(&format!("+ {line}\n"));
    }
    text.push_str("</pm-home-delta>");
    text
}

// Only plan markers affect plan_state::fold. Check the current branch index
// before loading history. A marker in a different Work must still be filtered.
fn branch_with_plan(manager: &SessionManager) -> Option<Arc<Vec<SessionEntry>>> {
    manager.current_branch_custom_entries().any(|entry| {
        matches!(entry, SessionEntry::Custom(custom) if plan_state::is_plan_entry(&custom.custom_type))
    }).then(|| manager.current_request_branch())
}

impl Core {
    fn request_note_owner(&self, scope: &ScopedProjection) -> String {
        let desk = self.desk_view();
        let binding = desk
            .as_ref()
            .and_then(|v| v.scope.as_ref())
            .map(|s| s.key.as_str());
        // Resetting a profile or reducing the visible inbox revokes the
        // old snapshot. A delta would replay the removed values verbatim,
        // including during compaction. Reanchor on local or synced edits.
        let preferences = self.is_pm().then(|| {
            self.with_session(crate::personal_home::session_root)
                .and_then(|root| crate::personal_home::load(&root).ok().flatten())
                .map(|profile| profile.preferences.revision)
        });
        kiana_json::stringify_native(&serde_json::json!([
            self.session_id(),
            preferences,
            scope.work_uid,
            scope.work_id,
            scope.status,
            binding,
            desk.as_ref().map(|v| (v.review, v.facts))
        ]))
    }

    /// Rebuild only the reminders previously sent inside the selected
    /// history. A summary may end before the most recent plan update.
    /// Never create a new reminder or change the live request log here.
    pub(super) fn replay_summary_notes(
        &self,
        scope: &ScopedProjection,
        messages: &mut Vec<AgentMessage>,
    ) {
        preserve_skill_updates(messages);
        let owner = self.request_note_owner(scope);
        let notes = lock(&self.request_notes);
        if notes.owner != owner || !scope.included_entry_ids.starts_with(&notes.ids) {
            return;
        }
        let end = messages.len();
        for (index, note) in notes.history.iter().rev() {
            if *index <= end {
                messages.insert(*index, note.clone());
            }
        }
    }

    fn request_plan(
        &self,
        scope: &ScopedProjection,
    ) -> (SessionPlanState, plan_reminder::Relevance) {
        let scoped = scope.status.is_filtered() && scope.marker_found;
        let (mut plan, branch) = if scoped {
            (
                SessionPlanState::default(),
                self.with_session(branch_with_plan),
            )
        } else {
            let plan = self.plan_state_snapshot();
            let branch = plan
                .plan_id
                .as_ref()
                .map(|_| self.with_session(SessionManager::current_request_branch));
            (plan, branch)
        };
        let entries = branch.as_ref().map_or_else(Vec::new, |history| {
            crate::work_context::projection::scoped_history(history, scope)
        });
        if scoped {
            plan = plan_state::fold(entries.iter().copied());
        }
        let relevance = plan_reminder::branch_relevance(entries, &plan, &scope.messages);
        (plan, relevance)
    }

    pub(super) fn append_request_notes(
        &self,
        context: &mut AgentContext,
        scope: &ScopedProjection,
        home: Option<String>,
    ) {
        preserve_skill_updates(&mut context.messages);
        let owner = self.request_note_owner(scope);
        let (plan, relevance) = self.request_plan(scope);
        let settings = self.settings_manager.get_planning_settings();
        let mut notes = lock(&self.request_notes);
        notes.reanchor(scope, &owner, context.messages.len(), home.as_deref());
        let (reminder, extra) = {
            let declared = |name: &str| {
                context
                    .tools
                    .as_ref()
                    .is_some_and(|t| t.iter().any(|tool| tool.name == name))
            };
            let reminder = plan_prompt::reminder(
                &settings,
                &plan,
                declared,
                relevance == plan_reminder::Relevance::Active,
                self.is_unattended(),
            );
            let user_messages = plan_reminder::human_user_message_count(&scope.messages);
            let extra = notes.reminder.observe_request(
                &settings,
                &plan,
                declared,
                user_messages,
                relevance,
            );
            (reminder, extra)
        };
        let before_input = self.in_personal_workspace();
        notes.update(NotesUpdate {
            scope,
            owner,
            messages: &mut context.messages,
            home,
            plan: reminder,
            extra,
            before_input,
        });
    }
}

/// Gateways that allow one system message otherwise fold late skill
/// additions/removals into the original directory. Replay only the skill
/// section as data at its point of change. Other system policy, including
/// permissions, keeps its original role, and actual tool access is unchanged.
/// Do not insert a reminder between a tool call and any of its results.
fn preserve_skill_updates(messages: &mut Vec<AgentMessage>) {
    let mut started = false;
    let mut inserts = Vec::new();
    for (index, message) in messages.iter_mut().enumerate() {
        match message {
            AgentMessage::Standard(Message::System(system)) if started => {
                if let Some(section) = system
                    .sections
                    .as_mut()
                    .and_then(|s| s.shift_remove("skills"))
                {
                    let text = section.as_deref().unwrap_or("No skills available.");
                    inserts.push((index, system.timestamp, format!(
                        "<skill-directory-update source=\"user_data\">\nThis replaces the previous skill list. Do not use removed skills.\n{text}\n</skill-directory-update>"
                    )));
                }
            }
            AgentMessage::Standard(Message::User(_)) => started = true,
            _ => {}
        }
    }
    for (mut at, timestamp, text) in inserts.into_iter().rev() {
        while matches!(
            messages.get(at),
            Some(AgentMessage::Standard(
                Message::System(_) | Message::ToolResult(_)
            ))
        ) {
            at += 1;
        }
        messages.insert(at, user_note(text, timestamp));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_context::ScopeStatus;

    #[test]
    fn request_plan_checks_current_and_legacy_markers_only_on_the_selected_branch() {
        let mut manager = SessionManager::in_memory(".", None, None).unwrap();
        let base = manager.append_custom_entry("unrelated", None).unwrap();
        for timestamp in 0..160 {
            manager
                .append_message(user_note("still no plan".into(), timestamp))
                .unwrap();
        }
        assert!(branch_with_plan(&manager).is_none());
        for kind in [plan_state::PLAN_STATE_ENTRY, "plan-mode"] {
            manager.append_custom_entry(kind, None).unwrap();
            let retained = branch_with_plan(&manager).expect("must check the marker in scope");
            assert!(Arc::ptr_eq(&retained, &manager.current_request_branch()));
            manager.branch(&base).unwrap();
            assert!(branch_with_plan(&manager).is_none());
        }
    }

    fn home_scope(id: &str) -> ScopedProjection {
        ScopedProjection {
            messages: vec![user_note(id.to_owned(), 1)],
            included_entry_ids: vec![id.to_owned()],
            excluded_entries: 0,
            focus_applied: false,
            work_id: None,
            work_uid: None,
            degraded_reason: None,
            marker_found: true,
            status: ScopeStatus::PersonalHome,
        }
    }

    fn texts(messages: &[AgentMessage]) -> Vec<&str> {
        messages
            .iter()
            .filter_map(|message| match message {
                AgentMessage::Standard(Message::User(user)) => match &user.content {
                    UserContent::Text(text) => Some(text.as_str()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn change_emits_only_a_delta_then_reanchors_after_fork_or_new_grant() {
        let mut notes = Notes::default();
        let mut scope = home_scope("first");
        let mut messages = scope.messages.clone();
        let initial = "<pm-home >\nunchanged\noriginal\n</pm-home>";
        let updated = "<pm-home >\nunchanged\nupdated\n</pm-home>";
        notes.update(NotesUpdate {
            scope: &scope,
            owner: "owner".into(),
            messages: &mut messages,
            home: Some(initial.into()),
            plan: None,
            extra: None,
            before_input: true,
        });
        let sent = messages;
        scope.included_entry_ids.push("second".into());
        scope.messages.push(user_note("second".into(), 2));
        let mut messages = scope.messages.clone();
        notes.update(NotesUpdate {
            scope: &scope,
            owner: "owner".into(),
            messages: &mut messages,
            home: Some(updated.into()),
            plan: None,
            extra: None,
            before_input: true,
        });
        assert!(messages.starts_with(&sent));
        let view = texts(&messages);
        assert_eq!(view.len(), 4);
        assert_eq!(view[3], "second");
        assert!(view[2].contains("- original\n+ updated"));
        assert!(!view[2].contains("unchanged"));
        let mut replay = scope.messages.clone();
        notes.update(NotesUpdate {
            scope: &scope,
            owner: "owner".into(),
            messages: &mut replay,
            home: Some(updated.into()),
            plan: None,
            extra: None,
            before_input: true,
        });
        assert_eq!(messages, replay);

        let fork = home_scope("fork");
        let mut messages = fork.messages.clone();
        notes.update(NotesUpdate {
            scope: &fork,
            owner: "owner".into(),
            messages: &mut messages,
            home: Some("fork-state".into()),
            plan: None,
            extra: None,
            before_input: true,
        });
        assert_eq!(texts(&messages), vec!["fork-state", "fork"]);
        let mut messages = fork.messages.clone();
        notes.update(NotesUpdate {
            scope: &fork,
            owner: "new-owner".into(),
            messages: &mut messages,
            home: Some("allowed".into()),
            plan: None,
            extra: None,
            before_input: true,
        });
        assert_eq!(texts(&messages), vec!["allowed", "fork"]);
    }
}
