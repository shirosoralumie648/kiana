//! Hand the current conversation to the terminal's native scrollback.
use super::*;

impl Ui {
    pub(super) fn add_scrollback_hint(
        &self,
        hints: &mut Vec<crate::terminal_ui::footer::Shortcut<'_>>,
    ) {
        if self.scrollback_key("\x1d") {
            hints.insert(
                hints.len().min(2),
                crate::terminal_ui::footer::Shortcut::new(
                    "Ctrl+]",
                    self.locale.text("native.key.scrollback"),
                ),
            );
        }
    }

    pub(super) fn scrollback_key(&self, k: &str) -> bool {
        self.fullscreen
            && matches_key(k, "ctrl+]")
            && self.extension_keys.handler(k).is_none()
            && !kiana_tui::keys::is_key_repeat(k)
            && self.page.chat()
            && self.exit_prompt.is_none()
            && !self.approvals.active()
            && self.controls.is_none()
            && self.form.is_none()
            && self.cmd.is_none()
            && self.find.is_none()
            && self.search.is_none()
            && self.shortcut.is_none()
            && self.help.is_none()
            && !self.ultra.visible()
            && !self.nav.link.as_ref().is_some_and(|link| link.confirming())
            && self.pending.is_none()
            && self.waiting.is_empty()
            && self
                .drafts
                .get(&self.draft_key())
                .is_none_or(|e| e.text.is_empty() && !e.rejected)
    }

    fn scrollback_text(&self) -> String {
        let mut out = String::new();
        if self.page == Page::Home {
            for (question, answer) in &self.history {
                out.push_str(&format!("> {question}\n\n{answer}\n\n"));
            }
        } else {
            for turn in self.active_turns() {
                if matches!(turn.state, TurnState::Done | TurnState::Failed) {
                    out.push_str(&format!("> {}\n\n{}\n\n", turn.input, turn.answer));
                }
            }
        }
        out
    }

    // Returning true requests a repaint and ends this batch. No following
    // keystroke may approve a prompt or send text behind the transcript.
    pub(super) fn scrollback(&mut self, screen: &mut Screen) -> bool {
        if !self.scrollback_key("\x1d") {
            return true;
        }
        self.quit_confirmation = None;
        self.message.clear();
        let text = self.scrollback_text();
        if text.trim().is_empty() {
            self.message = self.locale.text("native.scrollback.empty");
        } else {
            screen.scrollback(&format!(
                "{text}{}",
                self.locale.text("native.scrollback.return")
            ));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_config::settings::SettingsManager;
    use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use kiana_session::workspace_home::{self, WorkspaceHome};

    #[tokio::test(flavor = "current_thread")]
    async fn native_scroll_key_preserves_draft_and_modal_input() {
        let dir = tempfile::tempdir().unwrap();
        let root = workspace_home::root(dir.path(), None);
        let desk = kiana_session::personal_home::prepare_desk(&root).unwrap();
        let home = WorkspaceHome::prepare(&root, &desk).unwrap();
        let cwd = desk.to_string_lossy().into_owned();
        tokio::task::LocalSet::new()
            .run_until(async {
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.clone()),
                    agent_dir: Some(dir.path().join("agent").to_string_lossy().into_owned()),
                    settings_manager: Some(SettingsManager::in_memory(Default::default())),
                    session_manager: Some(home.open(&cwd).unwrap()),
                    no_tools: Some(NoTools::All),
                    memory_enabled_override: Some(false),
                    skip_default_model_discovery: true,
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                session.work_engine().open_pm_home().unwrap();
                let mut ui = Ui::new(session.clone(), projects::Local::new(None)).unwrap();
                assert!(!ui.scrollback_key("\x1d"));
                assert!(!ui.render(120, 40, true).contains("Ctrl+]"));
                ui.fullscreen = true;
                assert!(ui.scrollback_key("\x1d"));
                ui.theme = Theme::Plain;
                let rendered = ui.render(120, 40, true);
                assert!(rendered.contains("Ctrl+]"));
                assert!((0..40).any(|y| (0..120).any(|x| {
                    let pointer = mouse::Pointer::click_at(x, y);
                    ui.hits
                        .target(pointer)
                        .is_some_and(|(target, _)| target == &Target::Key("\x1d"))
                })));
                assert!(ui.scrollback_text().is_empty());
                check_conversation_scope(&mut ui);
                let now = Instant::now();
                ui.reminders.owner = Some("owner".into());
                assert_eq!(ui.notice_deadline(now, None), None);
                assert!(!ui.poll_notices(None).await);
                assert_eq!(ui.notice_deadline(now, Some((120, 40))), Some(now));
                ui.waiting = "still replying".into();
                assert!(!ui.scrollback_key("\x1d"));
                assert!(!ui.render(120, 40, false).contains("Ctrl+]"));
                ui.waiting.clear();
                ui.page = Page::Staff(PlanningScope::Create);
                ui.locale = crate::terminal_ui::locale::Locale::English;
                let english = ui.render(120, 40, false);
                assert!(english.contains("Ctrl+]"));
                assert!(english.contains("Native scroll"));
                assert_eq!(
                    ui.locale.text("native.scrollback.empty"),
                    "There is no conversation to scroll."
                );
                assert_eq!(
                    ui.locale.text("native.scrollback.return"),
                    "Press any key to return to Work."
                );
                ui.page = Page::Home;
                assert!(!ui.scrollback_key("["));
                ui.key("[").await.unwrap();
                assert_eq!(ui.draft().text, "[");
                assert!(!ui.scrollback_key("\x1d"));
                ui.clear_home_draft();
                ui.shortcut = Some("teams");
                assert!(!ui.scrollback_key("\x1d"));
                assert!(!ui.render(120, 40, false).contains("Ctrl+]"));
                ui.shortcut = None;
                ui.key("\x07").await.unwrap();
                assert!(ui.search.is_some());
                assert!(!ui.scrollback_key("\x1d"));
                session.dispose();
            })
            .await;
    }

    fn check_conversation_scope(ui: &mut Ui) {
        ui.history = vec![("desk only".into(), "desk reply".into())];
        let mut turn = Turn {
            id: "one".into(),
            team: ui.team.clone(),
            role: "one".into(),
            key: "turn-one".into(),
            input: "member only".into(),
            answer: "member reply".into(),
            state: TurnState::Done,
            created: 0,
            configure: false,
            planning: None,
            refines: None,
            proposal: None,
            suggestion: None,
            tokens: 0,
        };
        let turns = &mut Rc::make_mut(&mut ui.board).turns;
        turns.push(turn.clone());
        turn.role = "other".into();
        turns.push(turn.clone());
        turn.role = "one".into();
        turn.state = TurnState::Cancelled;
        turns.push(turn.clone());
        turn.role.clear();
        turn.team.clear();
        turn.state = TurnState::Done;
        turns.push(turn);
        assert_eq!(ui.scrollback_text(), "> desk only\n\ndesk reply\n\n");
        ui.page = Page::Thread("one".into());
        assert_eq!(ui.scrollback_text(), "> member only\n\nmember reply\n\n");
        ui.page = Page::Progress;
        assert!(!ui.scrollback_key("\x1d"));
        ui.page = Page::Home;
        ui.history.clear();
    }
}
