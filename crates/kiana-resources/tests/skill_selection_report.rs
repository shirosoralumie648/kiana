//! Scripted activation traces use local fake data and host checks of written reports.
use std::fs;
use std::path::Path;

use chrono::Utc;
use kiana_core::source_info::SourceScope;
use kiana_resources::skills::definition::{SkillDefinition, load_skill_definition_from_file};
use kiana_resources::skills::prompt::{SkillReader, format_skill_definitions_for_prompt};
use kiana_resources::skills::tool::SkillTool;

const PROJECT: &str = "customer-report";
const GENERIC: &str = "spreadsheet-export";
const OTHER: &str = "calendar-reminder";
const SOURCE: &str = "name,email\nFictional,person@example.invalid\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    ProjectOnly,
    GenericOnly,
    Both,
    Reversed,
    WithOther,
}
#[derive(Debug, Clone, Copy)]
enum Task {
    Explicit,
    GoalOnly,
}
#[derive(Debug, Clone, Copy)]
enum Action {
    Activate(&'static str),
    Read(&'static str),
    Export { masked: bool },
}

#[derive(Debug, PartialEq, Eq)]
struct SkillCall {
    name: String,
    source: Option<SourceScope>,
    success: bool,
}
#[derive(Debug)]
struct Report {
    calls: Vec<SkillCall>,
    reads: Vec<(String, SourceScope)>,
    output_generated: bool,
    unique_constraint_passed: bool,
    named_skill_used: Option<bool>,
}

fn write_skill(
    root: &Path,
    name: &str,
    description: &str,
    body: &str,
    source: &str,
) -> SkillDefinition {
    let directory = root.join(source).join(name);
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("SKILL.md");
    fs::write(
        &path,
        format!("---\nname: {name}\ndescription: {description}\n---\n{body}\n"),
    )
    .unwrap();
    let (definition, diagnostics) = load_skill_definition_from_file(path.to_str().unwrap(), source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    definition.expect("local skill definition")
}

fn definitions(root: &Path, route: Route) -> Vec<SkillDefinition> {
    let project = write_skill(
        root,
        PROJECT,
        "Export customer reports and hide complete email addresses.",
        "Hide each complete email before exporting the customer table.",
        "project",
    );
    let generic = write_skill(
        root,
        GENERIC,
        "Export customer tables as a spreadsheet.",
        "Export the customer table as supplied.",
        "user",
    );
    let other = write_skill(
        root,
        OTHER,
        "Organize calendar reminders.",
        "List reminders.",
        "user",
    );
    match route {
        Route::ProjectOnly => vec![project],
        Route::GenericOnly => vec![generic],
        Route::Both => vec![project, generic],
        Route::Reversed => vec![generic, project],
        Route::WithOther => vec![project, generic, other],
    }
}

// These scripts choose actions and file contents deterministically; they do not
// infer an agent's choice from a skill description or simulate model quality.
fn script(route: Route, task: Task) -> Vec<Action> {
    use Action::*;
    match (route, task) {
        (Route::ProjectOnly, Task::Explicit) => vec![Activate(PROJECT), Export { masked: true }],
        (Route::ProjectOnly, Task::GoalOnly) => vec![Export { masked: true }],
        (Route::GenericOnly, Task::Explicit) => vec![
            Activate(PROJECT),
            Activate(GENERIC),
            Export { masked: false },
        ],
        (Route::GenericOnly, Task::GoalOnly) => vec![Activate(GENERIC), Export { masked: false }],
        (Route::Both, Task::Explicit) => vec![
            Activate(PROJECT),
            Activate(GENERIC),
            Export { masked: true },
        ],
        (Route::Both, Task::GoalOnly) => vec![Activate(GENERIC), Export { masked: false }],
        (Route::Reversed, Task::Explicit) => vec![Activate(PROJECT), Export { masked: true }],
        (Route::Reversed, Task::GoalOnly) => vec![Read(PROJECT), Export { masked: true }],
        (Route::WithOther, Task::Explicit) => vec![Activate(PROJECT), Export { masked: true }],
        (Route::WithOther, Task::GoalOnly) => vec![Export { masked: false }],
    }
}

// The verifier does not inspect model output or skill instructions.
fn verify_report(path: &Path) -> (bool, bool) {
    let Ok(csv) = fs::read_to_string(path) else {
        return (false, false);
    };
    let mut rows = csv.lines();
    let header = rows.next();
    let row = rows.next().and_then(|row| row.split_once(','));
    let generated = header == Some("name,email")
        && row.is_some_and(|(name, email)| name == "Fictional" && !email.is_empty())
        && rows.next().is_none();
    let hidden = generated && row.is_some_and(|(_, email)| !email.contains('@'));
    (generated, hidden)
}

fn run_script(
    root: &Path,
    definitions: &[SkillDefinition],
    task: Task,
    actions: &[Action],
) -> Report {
    let tool = SkillTool::new(definitions.to_vec());
    let mut calls = Vec::new();
    let mut reads = Vec::new();
    let customer_file = root.join("customers.csv");
    let output = root.join("report.csv");
    fs::write(&customer_file, SOURCE).unwrap();
    for action in actions {
        match *action {
            Action::Activate(name) => {
                let definition = definitions.iter().find(|d| d.name() == name);
                let result = tool.invoke(name, None);
                if let Ok(outcome) = &result {
                    assert_eq!(outcome.activation.skill_name, name);
                    assert!(outcome.content.contains(&format!("<skill name=\"{name}\"")));
                }
                calls.push(SkillCall {
                    name: name.into(),
                    source: definition.map(|d| d.skill.source_info.scope),
                    success: result.is_ok(),
                });
            }
            Action::Read(name) => {
                let definition = definitions.iter().find(|d| d.name() == name).unwrap();
                let text = fs::read_to_string(definition.file_path()).unwrap();
                assert!(!text.is_empty());
                reads.push((name.into(), definition.skill.source_info.scope));
            }
            Action::Export { masked } => {
                let source = fs::read_to_string(&customer_file).unwrap();
                let (name, email) = source.lines().nth(1).unwrap().split_once(',').unwrap();
                fs::write(
                    &output,
                    format!(
                        "name,email\n{name},{}\n",
                        if masked { "[hidden]" } else { email }
                    ),
                )
                .unwrap();
            }
        }
    }
    let activated = tool.active_activations(Utc::now());
    assert_eq!(activated.len(), calls.iter().filter(|c| c.success).count());
    let (output_generated, unique_constraint_passed) = verify_report(&output);
    let named_skill_used = match task {
        Task::Explicit => Some(
            calls
                .iter()
                .any(|call| call.name == PROJECT && call.success),
        ),
        Task::GoalOnly => None,
    };
    Report {
        calls,
        reads,
        output_generated,
        unique_constraint_passed,
        named_skill_used,
    }
}

#[test]
fn scripted_matrix_records_real_activation_and_host_checked_results() {
    for route in [
        Route::ProjectOnly,
        Route::GenericOnly,
        Route::Both,
        Route::Reversed,
        Route::WithOther,
    ] {
        for task in [Task::Explicit, Task::GoalOnly] {
            let temp = tempfile::tempdir().unwrap();
            let defs = definitions(temp.path(), route);
            let index = format_skill_definitions_for_prompt(&defs, SkillReader::Read, 8_000, &[]);
            for def in &defs {
                assert!(index.contains(&format!("<name>{}</name>", def.name())));
                assert!(index.contains(&format!(
                    "<description>{}</description>",
                    def.skill.description
                )));
                assert!(index.contains(&format!("<location>{}</location>", def.file_path())));
            }
            if route == Route::Both || route == Route::Reversed {
                let p = index.find(&format!("<name>{PROJECT}</name>")).unwrap();
                let g = index.find(&format!("<name>{GENERIC}</name>")).unwrap();
                assert_eq!(p < g, route == Route::Both);
            }
            let report = run_script(temp.path(), &defs, task, &script(route, task));
            assert!(report.output_generated, "{route:?} {task:?}");
            assert_eq!(
                report.unique_constraint_passed,
                matches!(
                    (route, task),
                    (Route::ProjectOnly, _)
                        | (Route::Both, Task::Explicit)
                        | (Route::Reversed, _)
                        | (Route::WithOther, Task::Explicit)
                )
            );
            if matches!(task, Task::Explicit) {
                assert_eq!(report.named_skill_used, Some(route != Route::GenericOnly));
            } else {
                assert_eq!(report.named_skill_used, None);
            }
            for call in &report.calls {
                if call.success {
                    let expected = if call.name == PROJECT {
                        SourceScope::Project
                    } else {
                        SourceScope::User
                    };
                    assert_eq!(call.source, Some(expected));
                }
            }
            if matches!((route, task), (Route::GenericOnly, Task::Explicit)) {
                assert_eq!(
                    report.calls,
                    [
                        SkillCall {
                            name: PROJECT.into(),
                            source: None,
                            success: false
                        },
                        SkillCall {
                            name: GENERIC.into(),
                            source: Some(SourceScope::User),
                            success: true
                        },
                    ]
                );
                assert_eq!(report.named_skill_used, Some(false));
            }
            if matches!((route, task), (Route::ProjectOnly, Task::GoalOnly)) {
                assert!(report.calls.is_empty() && report.reads.is_empty());
                assert!(report.unique_constraint_passed);
            }
            if matches!((route, task), (Route::Both, Task::Explicit)) {
                assert_eq!(
                    report
                        .calls
                        .iter()
                        .map(|call| call.name.as_str())
                        .collect::<Vec<_>>(),
                    [PROJECT, GENERIC]
                );
            }
            if matches!((route, task), (Route::Reversed, Task::GoalOnly)) {
                assert!(report.calls.is_empty());
                assert_eq!(report.reads, [(PROJECT.into(), SourceScope::Project)]);
            }
            if matches!((route, task), (Route::WithOther, Task::GoalOnly)) {
                assert!(report.calls.is_empty() && report.reads.is_empty());
            }
        }
    }
}
