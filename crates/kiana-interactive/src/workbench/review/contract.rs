use crate::workbench::WORK_GUIDE;

pub struct UnconnectedContractCommand {
    pub name: &'static str,
    pub phase: &'static str,
    pub doc_url: &'static str,
}

pub const CONTRACT_COMMANDS: [UnconnectedContractCommand; 3] = [
    UnconnectedContractCommand {
        name: "clarify",
        phase: "S4",
        doc_url: WORK_GUIDE,
    },
    UnconnectedContractCommand {
        name: "approve",
        phase: "S4",
        doc_url: WORK_GUIDE,
    },
    UnconnectedContractCommand {
        name: "change",
        phase: "S4",
        doc_url: WORK_GUIDE,
    },
];

pub struct ContractView;

impl ContractView {
    pub fn render(&self) -> String {
        CONTRACT_COMMANDS
            .iter()
            .map(UnconnectedContractCommand::render)
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn describe(&self, subcommand: &str) -> Option<String> {
        CONTRACT_COMMANDS
            .iter()
            .find(|command| command.name == subcommand)
            .map(UnconnectedContractCommand::render)
    }
}

impl UnconnectedContractCommand {
    fn render(&self) -> String {
        format!(
            "/work contract {} · Unconnected / 未接入 · {} · {}",
            self.name, self.phase, self.doc_url
        )
    }
}
