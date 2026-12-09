use kiana_interactive::workbench::review;

use kiana_session_core::work_protocol::commands::WorkCommand;
use review::contract::{CONTRACT_COMMANDS, ContractView};

#[test]
fn unconnected_entries_have_phase_and_help() {
    assert_eq!(
        CONTRACT_COMMANDS.each_ref().map(|entry| entry.name),
        ["clarify", "approve", "change"]
    );
    for command in CONTRACT_COMMANDS {
        assert_eq!(command.phase, "S4");
        assert_eq!(
            command.doc_url,
            "docs/guide/interactive-mode.md#work-工作台"
        );
        assert!(
            ContractView
                .describe(command.name)
                .unwrap()
                .contains("Unconnected")
        );
    }
    assert!(ContractView.describe("other").is_none());
    insta::assert_snapshot!("contract_unconnected", ContractView.render());
}

#[test]
fn contract_entries_offer_descriptions_only() {
    for command in CONTRACT_COMMANDS {
        let output = ContractView.describe(command.name).unwrap();
        assert!(!output.contains("[Approve]"));
        assert!(!output.contains("work.command"));
        assert!(
            !WorkCommand::ALL
                .iter()
                .any(|wire| wire.as_str() == format!("contract.{}", command.name))
        );
    }
}
