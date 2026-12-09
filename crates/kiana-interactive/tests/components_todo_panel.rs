use kiana_interactive::components::todo_panel::TodoPanel;
use kiana_session::agent_session::{PlanStep, PlanStepStatus};
use kiana_tui::text::{strip_terminal_sequences, visible_width};
use kiana_tui::tui::Component;

#[test]
fn todo_panel_three_steps() {
    kiana_tui::theme::init_theme(Some("dark"), false);
    let mut panel = TodoPanel::new(
        [
            ("A", PlanStepStatus::Completed),
            ("B", PlanStepStatus::InProgress),
            ("C", PlanStepStatus::Pending),
        ]
        .into_iter()
        .map(|(step, status)| PlanStep {
            step: step.into(),
            status,
            active_form: None,
        })
        .collect(),
    );

    let lines = panel.render(80);
    assert!(lines[2].contains("\x1b[1m"), "{}", lines[2]);
    assert!(lines[2].contains("\x1b["), "{}", lines[2]);
    let visible = lines
        .iter()
        .map(|line| strip_terminal_sequences(line))
        .collect::<Vec<_>>()
        .join("\n");
    insta::with_settings!({ prepend_module_to_snapshot => false }, {
        insta::assert_snapshot!("wp09_todo_panel_three_steps", visible);
    });

    panel.set_steps(vec![PlanStep {
        step: "Wait\x1b]0;injected\x07\nfor review".into(),
        status: PlanStepStatus::Blocked,
        active_form: None,
    }]);
    let lines = panel.render(80);
    assert_eq!(strip_terminal_sequences(&lines[1]), "! Wait for review");
    assert!(panel.render(8).iter().all(|line| visible_width(line) <= 8));
    panel.set_steps(vec![]);
    assert_eq!(
        strip_terminal_sequences(&panel.render(80)[0]),
        "No plan for this session."
    );
}
