use kiana_interactive::workbench::review;

use std::{fs, path::Path};

use kiana_session_core::work_protocol::commands::WorkCommand;
use review::acceptance::ACCEPTANCE_ACTIONS;

#[test]
fn tui_never_calls_finish() {
    fn check(directory: &Path) -> usize {
        let mut files = 0;
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files += check(&path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files += 1;
                let source = fs::read_to_string(&path).unwrap();
                assert!(
                    !source.contains("finish_work_verification"),
                    "{}",
                    path.display()
                );
            }
        }
        files
    }
    let review = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/workbench/review");
    assert!(check(&review) >= 9);
}

#[test]
fn no_bare_accept_or_reject_action_builders() {
    let allowed = [
        "acceptance.submit",
        "acceptance.prove",
        "acceptance.replan",
        "acceptance.close_or_reconcile",
        "acceptance.accept_unverified",
    ];
    assert_eq!(ACCEPTANCE_ACTIONS.map(WorkCommand::as_str), allowed);
    for bare in [
        "accept",
        "reject",
        "acceptance.accept",
        "acceptance.reject",
        "work.accept",
        "work.reject",
    ] {
        assert!(
            !WorkCommand::ALL
                .iter()
                .any(|command| command.as_str() == bare)
        );
        assert!(serde_json::from_value::<WorkCommand>(serde_json::json!(bare)).is_err());
    }
    let source = include_str!("../src/workbench/review/acceptance.rs");
    for forbidden in [
        "pub fn accept(",
        "pub fn reject(",
        "\"/work accept\"",
        "\"/work reject\"",
        "\"acceptance.accept\"",
        "\"acceptance.reject\"",
        "\"work.accept\"",
        "\"work.reject\"",
    ] {
        assert!(!source.contains(forbidden), "found bare action {forbidden}");
    }
}
