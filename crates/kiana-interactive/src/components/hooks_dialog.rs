//! Interactive listing and approval of configured hooks.

use kiana_session::agent_session::AgentSession;
use kiana_tui::keybindings::get_keybindings;
use kiana_tui::keys::decode_printable_key;
use kiana_tui::text::{strip_terminal_sequences, truncate_to_width_default, wrap_text_with_ansi};
use kiana_tui::tui::Component;

const LIST_ROWS: usize = 10;

struct HookRow {
    listing: String,
    details: Vec<String>,
    pending_hash: Option<String>,
}

enum Row {
    Event(&'static str, bool),
    Hook(HookRow),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    List,
    Details,
    ConfirmApproval,
}

/// The /hooks selector mounted in the editor slot.
pub struct HooksDialog {
    session: AgentSession,
    on_close: Box<dyn Fn()>,
    rows: Vec<Row>,
    selected: usize,
    view: View,
    switch_label: String,
    user_disabled: bool,
    read_only: bool,
    managed_only: bool,
    notice: Option<String>,
}

impl HooksDialog {
    /// Open a panel from the current session settings.
    pub fn new(session: AgentSession, on_close: impl Fn() + 'static) -> Self {
        let mut dialog = Self {
            session,
            on_close: Box::new(on_close),
            rows: Vec::new(),
            selected: 0,
            view: View::List,
            switch_label: String::new(),
            user_disabled: false,
            read_only: false,
            managed_only: false,
            notice: None,
        };
        dialog.refresh();
        dialog
    }

    fn refresh(&mut self) {
        let snapshot = self.session.hook_listing_snapshot();
        self.user_disabled = snapshot.user_disable_all_hooks;
        self.read_only = snapshot.disable_all_hooks_read_only;
        self.managed_only = snapshot.allow_managed_hooks_only;
        self.switch_label = format!(
            "Disable all hooks: {}",
            if self.user_disabled || self.read_only {
                "on"
            } else {
                "off"
            },
        );
        if self.read_only {
            self.switch_label.push_str(" (read-only · policy)");
        } else if let Some(source) = snapshot.disable_all_hooks_origin
            && matches!(source.as_str(), "project" | "local")
        {
            let effective = if snapshot.disable_all_hooks {
                "on"
            } else {
                "off"
            };
            self.switch_label
                .push_str(&format!(" (effective: {effective} · {source})"));
        }

        self.rows.clear();
        for (event, entries) in snapshot.events {
            self.rows
                .push(Row::Event(event.as_str(), entries.is_empty()));
            for entry in entries {
                let status = entry
                    .disabled_reason
                    .map_or("enabled", |reason| reason.as_str());
                let source = entry.source.as_str();
                let matcher = clean_text(entry.matcher.as_deref().unwrap_or("*"));
                let kind = clean_text(&entry.handler_type);
                let summary = clean_text(&entry.display_text);
                let listing = format!("{source} · {matcher} · {kind} · {status} · {summary}");
                let mut details = vec![
                    format!("{} · {source} · {status}", event.as_str()),
                    format!(
                        "Matcher: {}",
                        entry.matcher.as_deref().unwrap_or("*").escape_debug()
                    ),
                    format!("Handler: {kind}"),
                ];
                if let Some(condition) = entry.condition.as_deref() {
                    details.push(format!("Condition: {}", condition.escape_debug()));
                }
                if let Some(payload) = entry.payload.as_deref() {
                    details.push(payload.escape_debug().to_string());
                }
                if let Some(rejection) = entry.rejection.as_deref() {
                    details.push(format!("Error: {}", clean_text(rejection)));
                }
                if let Some(hash) = &entry.hash {
                    details.push(format!("SHA-256: {hash}"));
                }
                let pending_hash = entry.pending_approval_hash().map(str::to_owned);
                self.rows.push(Row::Hook(HookRow {
                    listing,
                    details,
                    pending_hash,
                }));
            }
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
    }

    fn selected_hook(&self) -> Option<&HookRow> {
        match self.rows.get(self.selected) {
            Some(Row::Hook(hook)) => Some(hook),
            _ => None,
        }
    }

    fn pending_hash(&self) -> Option<&str> {
        self.selected_hook()
            .and_then(|hook| hook.pending_hash.as_deref())
    }

    fn approve(&mut self) {
        if let Some(hash) = self.pending_hash() {
            match self.session.approve_hook_hash(hash) {
                Ok(()) => {
                    self.refresh();
                    self.view = View::List;
                    self.notice = Some("Hook approved.".to_owned());
                }
                Err(error) => {
                    self.notice = Some(format!("Error: {}", clean_text(&error.to_string())))
                }
            }
        }
    }

    fn toggle(&mut self) {
        let disabled = !self.user_disabled;
        match self.session.set_disable_all_hooks(disabled) {
            Ok(()) => {
                self.refresh();
                self.notice = Some("User settings saved.".to_owned());
            }
            Err(error) => self.notice = Some(format!("Error: {}", clean_text(&error.to_string()))),
        }
    }

    /// Render the panel within a list viewport of the given size.
    pub fn render_at(&self, width: usize, list_rows: usize) -> Vec<String> {
        let mut lines = vec!["Hooks".to_owned(), self.switch_label.clone()];
        if self.managed_only {
            lines.push("Managed-only policy is active. Only managed hooks are shown.".to_owned());
        }
        if self.view == View::List {
            let list_rows = list_rows.max(1);
            let start = self
                .selected
                .saturating_sub(list_rows / 2)
                .min(self.rows.len().saturating_sub(list_rows));
            for (index, row) in self.rows.iter().enumerate().skip(start).take(list_rows) {
                let cursor = if index == self.selected { ">" } else { " " };
                match row {
                    Row::Event(event, true) => lines.push(format!("{cursor} {event} · no hooks")),
                    Row::Event(event, false) => lines.push(format!("{cursor} {event}")),
                    Row::Hook(hook) => lines.push(format!("{cursor}   {}", hook.listing)),
                }
            }
            if self.rows.len() > list_rows {
                let end = (start + list_rows).min(self.rows.len());
                lines.push(format!("Rows {}–{end} of {}", start + 1, self.rows.len()));
            }
            let mut hints = vec!["↑↓ navigate", "Enter details"];
            if self.pending_hash().is_some() {
                hints.push("a approve");
            }
            if !self.read_only {
                hints.push("d toggle");
            }
            hints.push("Esc close");
            lines.push(hints.join(" · "));
        } else if let Some(hook) = self.selected_hook() {
            for detail in &hook.details {
                lines.extend(wrap_text_with_ansi(detail, width.max(1)));
            }
            if self.view == View::ConfirmApproval {
                lines.push("Approve this exact hook content? Enter approve · Esc back".to_owned());
            } else if hook.pending_hash.is_some() {
                lines.push("a approve · Esc back".to_owned());
            } else {
                lines.push("Esc back".to_owned());
            }
        }
        if let Some(notice) = &self.notice {
            lines.extend(wrap_text_with_ansi(notice, width.max(1)));
        }
        lines
            .into_iter()
            .map(|line| truncate_to_width_default(&line, width))
            .collect()
    }
}

impl Component for HooksDialog {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.render_at(width, LIST_ROWS)
    }

    fn handle_input(&mut self, key: &str) {
        let bindings = get_keybindings();
        let cancel = bindings.matches(key, "tui.select.cancel");
        let confirm = bindings.matches(key, "tui.select.confirm") || matches!(key, "\r" | "\n");
        let decoded = decode_printable_key(key);
        let letter = decoded.as_deref().unwrap_or(key);
        if cancel {
            self.notice = None;
            match self.view {
                View::List => (self.on_close)(),
                View::Details => self.view = View::List,
                View::ConfirmApproval => self.view = View::Details,
            }
        } else if self.view == View::ConfirmApproval {
            if confirm {
                self.approve();
            }
        } else if letter == "a" && self.pending_hash().is_some() {
            self.notice = None;
            self.view = View::ConfirmApproval;
        } else if self.view == View::List {
            if confirm && self.selected_hook().is_some() {
                self.view = View::Details;
            } else if letter == "d" {
                self.toggle();
            } else if bindings.matches(key, "tui.select.up") {
                self.selected = self.selected.saturating_sub(1);
            } else if bindings.matches(key, "tui.select.down") {
                self.selected = (self.selected + 1).min(self.rows.len().saturating_sub(1));
            } else if bindings.matches(key, "tui.select.pageUp") {
                self.selected = self.selected.saturating_sub(LIST_ROWS);
            } else if bindings.matches(key, "tui.select.pageDown") {
                self.selected = (self.selected + LIST_ROWS).min(self.rows.len().saturating_sub(1));
            }
        }
    }
}

pub(crate) fn clean_text(value: &str) -> String {
    strip_terminal_sequences(value)
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

/// Read-only projection of the same effective hook listing used by the configuration view.
pub(crate) fn inspection_rows(session: &AgentSession) -> Vec<String> {
    let rows: Vec<_> = session
        .hook_listing_snapshot()
        .events
        .into_iter()
        .flat_map(|(event, entries)| {
            entries.into_iter().map(move |entry| {
                clean_text(&format!(
                    "{} · {} · {}",
                    event.as_str(),
                    entry.matcher.as_deref().unwrap_or("*"),
                    entry.display_text,
                ))
            })
        })
        .collect();
    if rows.is_empty() {
        vec!["No hooks found".to_owned()]
    } else {
        rows
    }
}
