//! Shared chat bindings. Modal editors get first refusal. Work sections and
//! the idle Ultra shortcut are fallbacks, never substitutes for chat input.
use super::matches_key;
use kiana_policy::PermissionMode as Mode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Send,
    CompleteOrQueue,
    Permissions,
    Cancel,
    ClearOrQuit,
    Conversations,
    ToggleTools,
    NextTool,
    PreviousTool,
    Commands,
    History,
    Stash,
    Pause,
}
use Action::*;

const CHAT: &[(&str, Action)] = &[
    ("enter", Send),
    ("tab", CompleteOrQueue),
    ("shift+tab", Permissions),
    ("escape", Cancel),
    ("ctrl+c", ClearOrQuit),
    ("ctrl+g", Conversations),
    ("ctrl+o", ToggleTools),
    ("ctrl+up", PreviousTool),
    ("ctrl+down", NextTool),
    ("ctrl+p", Commands),
    ("alt+k", Commands),
    ("ctrl+r", History),
    ("ctrl+s", Stash),
    ("ctrl+q", Pause),
];

pub(crate) fn resolve(key: &str) -> Option<Action> {
    CHAT.iter()
        .find_map(|&(name, action)| matches_key(key, name).then_some(action))
}

pub(crate) fn section(key: &str, current: usize) -> Option<usize> {
    if key == "\x18" || matches_key(key, "ctrl+x") {
        return Some((current + 1) % 3);
    }
    [
        ("alt+1", "ctrl+1"),
        ("alt+2", "ctrl+2"),
        ("alt+3", "ctrl+3"),
    ]
    .iter()
    .position(|(alt, ctrl)| matches_key(key, alt) || matches_key(key, ctrl))
}
pub(crate) fn next_permission(mode: Option<Mode>) -> Mode {
    match mode {
        Some(Mode::Workspace) => Mode::AcceptEdits,
        Some(Mode::AcceptEdits) => Mode::ReadOnly,
        Some(Mode::ReadOnly) => Mode::Default,
        Some(Mode::Default | Mode::BypassPermissions) | None => Mode::Workspace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agent_and_desk_chat_bindings_share_raw_terminal_input() {
        for (key, expected) in [
            ("\r", Send),
            ("\t", CompleteOrQueue),
            ("\x1b[Z", Permissions),
            ("\x1b", Cancel),
            ("\x03", ClearOrQuit),
            ("\x07", Conversations),
            ("\x0f", ToggleTools),
            ("\x1b[1;5A", PreviousTool),
            ("\x1b[1;5B", NextTool),
            ("\x10", Commands),
            ("\x12", History),
            ("\x13", Stash),
            ("\x11", Pause),
        ] {
            assert_eq!(resolve(key), Some(expected), "{key:?}");
            assert_eq!(section(key, 0), None);
        }
        assert_eq!(resolve("\n"), None);
        for (i, key) in ["\x1b1", "\x1b2", "\x1b3"].iter().enumerate() {
            assert_eq!(section(key, 0), Some(i));
            assert_eq!(section("\x18", i), Some((i + 1) % 3));
        }
    }
}
