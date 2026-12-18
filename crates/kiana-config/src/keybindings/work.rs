//! Default Workbench chords and their equivalent slash commands.

use super::AppKeybinding;

/// A Workbench action and the slash command available for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkKeybinding {
    pub id: AppKeybinding,
    pub default_chord: &'static str,
    pub slash_equivalent: &'static str,
}

impl WorkKeybinding {
    const fn new(
        id: AppKeybinding,
        default_chord: &'static str,
        slash_equivalent: &'static str,
    ) -> Self {
        Self {
            id,
            default_chord,
            slash_equivalent,
        }
    }
}

const WORK_KEYBINDINGS: [WorkKeybinding; 17] = [
    WorkKeybinding::new("app.work.board", "f2", "/work board"),
    WorkKeybinding::new("app.work.inbox", "f4", "/work inbox"),
    WorkKeybinding::new("app.work.approvals", "f5", "/work approvals"),
    WorkKeybinding::new("app.work.receipts", "f6", "/work receipts"),
    WorkKeybinding::new("app.work.evidence", "f7", "/work evidence"),
    WorkKeybinding::new("app.work.budget", "f8", "/work budget"),
    WorkKeybinding::new("app.work.decisions", "f9", "/work decisions"),
    WorkKeybinding::new("app.work.memory", "f10", "/work memory"),
    WorkKeybinding::new("app.work.focus.1", "alt+1", "/work use"),
    WorkKeybinding::new("app.work.focus.2", "alt+2", "/work use"),
    WorkKeybinding::new("app.work.focus.3", "alt+3", "/work use"),
    WorkKeybinding::new("app.work.focus.4", "alt+4", "/work use"),
    WorkKeybinding::new("app.work.focus.5", "alt+5", "/work use"),
    WorkKeybinding::new("app.work.focus.6", "alt+6", "/work use"),
    WorkKeybinding::new("app.work.focus.7", "alt+7", "/work use"),
    WorkKeybinding::new("app.work.focus.8", "alt+8", "/work use"),
    WorkKeybinding::new("app.work.focus.9", "alt+9", "/work use"),
];

pub fn work_keybinding_slash_equivalents() -> &'static [WorkKeybinding] {
    &WORK_KEYBINDINGS
}
