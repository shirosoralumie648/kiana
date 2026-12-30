//! This is the terminal parser. Emitting the enum and the parser together keeps
//! aliases and the exhaustive dispatch in sync without falling back to a prompt.
macro_rules! routes {
    ($($variant:ident => $($name:literal)|+),* $(,)?) => {
        #[derive(Clone, Copy)]
        pub(super) enum Action { $($variant),* }
        impl Action {
            pub(super) fn parse(name: &str) -> Option<Self> {
                match name {
                    $($($name)|+ => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

routes! {
    Quit => "/quit" | "/exit" | "/q",
    Help => "/help" | "/hotkeys" | "/?" | "/",
    Init => "/init",
    SetupGithub => "/setup-github",
    Trust => "/trust",
    Login => "/login" | "/logout",
    Compact => "/compact",
    Rewind => "/rewind" | "/undo" | "/redo" | "/checkpoint",
    Config => "/settings" | "/config" | "/hooks" | "/theme" | "/scoped-models" | "/reload" | "/autocompact" | "/fast",
    New => "/new",
    Resume => "/resume",
    Fork => "/fork",
    Tree => "/tree",
    Tools => "/tools",
    Files => "/files",
    Diff => "/diff",
    Mcp => "/mcp",
    Browse => "/skills" | "/history",
    Approvals => "/approvals",
    Model => "/model",
    Effort => "/effort" | "/thinking",
    Plan => "/plan",
    Goal => "/goal",
    Rename => "/rename" | "/name",
    Home => "/home",
    Work => "/work" | ":work",
    Flow => "/flow" | "/workflow",
    Ultra => "/ultra",
    LocalReport => "/doctor" | "/stats" | "/worktree" | "/release-notes" | "/changelog",
    Integration => "/ide" | "/review" | "/security-review" | "/commit" | "/pr",
    Memory => "/memory" | "/dream",
    Export => "/export",
    Bug => "/bug",
    Attach => "/attach",
    Detach => "/detach",
    Copy => "/copy",
    Phone => "/phone",
    Report => "/session" | "/runtime" | ":runtime" | "/status" | "/cost" | "/usage" | "/context"
        | "/permissions" | "/tasks" | "/todos" | "/agents" | "/requirements",
}

impl Action {
    pub(super) fn needs_project(self) -> bool {
        matches!(
            self,
            Self::Files | Self::Diff | Self::Ultra | Self::Integration | Self::Flow
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_registered_builtin_routes_to_an_exhaustive_terminal_action() {
        for item in kiana_core::slash_commands::builtin_slash_commands() {
            let name = format!("/{}", item.name);
            assert!(Action::parse(&name).is_some(), "{name}");
        }
        assert!(Action::parse("/not-a-real-thing").is_none());
    }
}
