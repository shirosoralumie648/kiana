//! WP09-AC18 plan file publication and editor readback.

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::{
    Harness, HarnessOptions, create_harness, faux_text_response, faux_tool_response,
    get_tool_result, run, settings_from_json,
};
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message, faux_tool_call};
use kiana_ai::types::{Message, StopReason, UserContent, UserContentBlock};
use kiana_config::settings::SettingsManager;
use kiana_session::agent_session::{PlanStep, PlanStepStatus, PromptOptions};
use kiana_session_core::session_manager::SessionEntry;
use serde_json::json;

async fn harness(directory: Option<&str>) -> Harness {
    let root = tempfile::tempdir().unwrap();
    let agent_dir = root.path().join("agent");
    let settings =
        SettingsManager::create(root.path().to_str().unwrap(), agent_dir.to_str().unwrap());
    settings.apply_overrides(settings_from_json(json!({
        "planning": {"planMode": "advisory", "plansDirectory": directory}
    })));
    create_harness(HarnessOptions {
        temp_dir: Some(root),
        settings_manager: Some(settings),
        ..Default::default()
    })
    .await
}

fn draft(harness: &Harness, title: Option<&str>) {
    harness.session.enter_plan_mode().unwrap();
    let mut state = harness.session.plan_state();
    state.content = title.map(|title| format!("# {title}\n\nImplementation notes."));
    state.steps = [
        ("Review requirements", PlanStepStatus::Completed),
        ("Build the change", PlanStepStatus::InProgress),
        ("Run tests", PlanStepStatus::Pending),
        ("Release", PlanStepStatus::Blocked),
    ]
    .into_iter()
    .map(|(label, status)| PlanStep {
        step: label.into(),
        status,
        active_form: None,
    })
    .collect();
    harness.session.set_plan_state(state);
}

fn plan_entries(harness: &Harness) -> Vec<serde_json::Value> {
    harness
        .session_entries()
        .into_iter()
        .filter_map(|entry| match entry {
            SessionEntry::Custom(custom) if custom.custom_type == "kiana.plan.state" => custom.data,
            _ => None,
        })
        .collect()
}

fn assert_files(directory: &Path, expected: &[&str]) {
    let mut names: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, expected);
}

async fn request_exit(harness: &Harness, response: FauxResponseStep) -> String {
    harness.set_responses(vec![
        faux_tool_response(
            faux_tool_call("ExitPlanMode", Default::default()),
            StopReason::ToolUse,
        ),
        response,
    ]);
    harness
        .session
        .prompt("Approve this plan".into(), PromptOptions::default())
        .await
        .unwrap();
    let result = get_tool_result(harness, "ExitPlanMode");
    assert!(!result.is_error);
    let [UserContentBlock::Text(text)] = &result.content[..] else {
        panic!("expected one text result");
    };
    text.text.clone()
}

#[tokio::test]
async fn approved_plan_file_has_exact_frontmatter_and_checklist() {
    run(async {
        let harness = harness(None).await;
        draft(&harness, Some("../Ship: / Updates?!"));
        assert_eq!(
            harness.session.exit_plan_mode(None).await.unwrap(),
            "Exited plan mode"
        );
        let state = harness.session.plan_state();
        let path = harness
            .settings_manager
            .agent_dir()
            .join("plans/ship-updates.md");
        assert_eq!(state.path.as_deref(), path.to_str());
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text.lines().take(6).collect::<Vec<_>>(),
            [
                "---",
                "kianaPlan: 1",
                &format!("planId: {}", state.plan_id.unwrap()),
                &format!("revision: {}", state.revision),
                "approved: true",
                "---",
            ]
        );
        assert_eq!(
            text.lines().skip(6).collect::<Vec<_>>(),
            [
                "",
                "# ../Ship: / Updates?!",
                "",
                "Implementation notes.",
                "",
                "- [x] Review requirements",
                "- [~] Build the change",
                "- [ ] Run tests",
                "- [!] Release",
            ]
        );
        assert_files(path.parent().unwrap(), &["ship-updates.md"]);
        assert_eq!(
            plan_entries(&harness).last().unwrap()["path"],
            path.to_str().unwrap()
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn plan_file_replace_is_atomic_for_concurrent_readers() {
    run(async {
        let harness = harness(Some("artifacts/plans")).await;
        draft(&harness, None);
        let mut state = harness.session.plan_state();
        // The larger body makes a partial in-place write observable by the reader.
        state.steps.last_mut().unwrap().step = "z".repeat(256 * 1024);
        harness.session.set_plan_state(state.clone());
        let path = harness.session.ensure_plan_file_for_edit().unwrap();
        assert_eq!(
            path,
            harness
                .temp_dir
                .path()
                .join("artifacts/plans/review-requirements.md")
        );
        let before = fs::read_to_string(&path).unwrap();
        let after = before.replacen(
            &format!("revision: {}\napproved: false", state.revision),
            &format!("revision: {}\napproved: true", state.revision + 1),
            1,
        );
        assert_ne!(before, after);
        let (ready, reader_ready) = mpsc::channel();
        let reader_path = path.clone();
        let reader = thread::spawn(move || {
            assert_eq!(fs::read_to_string(&reader_path).unwrap(), before);
            ready.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let observed = fs::read_to_string(&reader_path).unwrap();
                if observed == after {
                    break;
                }
                assert_eq!(observed, before, "reader saw an incomplete plan file");
                assert!(
                    Instant::now() < deadline,
                    "reader did not see the approved plan"
                );
                thread::yield_now();
            }
        });
        reader_ready.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            harness.session.exit_plan_mode(None).await.unwrap(),
            "Exited plan mode"
        );
        reader.join().unwrap();
        assert_files(path.parent().unwrap(), &["review-requirements.md"]);
        harness.cleanup();
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn read_only_plan_directory_does_not_block_approval() {
    use std::os::unix::fs::PermissionsExt;

    run(async {
        let harness = harness(Some("readonly")).await;
        let directory = harness.temp_dir.path().join("readonly");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o555)).unwrap();
        draft(&harness, None);
        let text = request_exit(&harness, faux_text_response("Finished")).await;
        assert!(text.contains("plan file was not written"), "{text}");
        let state = harness.session.plan_state();
        assert!(state.approved);
        assert!(!state.plan_mode);
        assert_eq!(state.path, None);
        assert!(plan_entries(&harness).last().unwrap()["path"].is_null());
        assert_files(&directory, &[]);
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn approval_injects_plan_file_instruction_into_one_model_request() {
    run(async {
        let harness = harness(Some("plans")).await;
        draft(&harness, None);
        let path = harness.temp_dir.path().join("plans/review-requirements.md");
        let expected = format!(
            "Read the approved plan at {} and implement it.",
            path.display()
        );
        let capture = Arc::new(Mutex::new(Vec::new()));
        let follow_up = capture_request(Arc::clone(&capture));
        assert_eq!(request_exit(&harness, follow_up).await, "Exited plan mode");
        harness.set_responses(vec![capture_request(Arc::clone(&capture))]);
        harness
            .session
            .prompt("Continue".into(), PromptOptions::default())
            .await
            .unwrap();
        let requests = capture.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[0].iter().filter(|text| **text == expected).count(),
            1
        );
        assert!(requests[1].iter().all(|text| !text.contains(&expected)));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn approval_publishes_edited_plan_body() {
    run(async {
        let harness = harness(Some("plans")).await;
        draft(&harness, Some("Draft"));
        let edited =
            "# Revised plan\n\n1. Change `src/lib.rs`.\n\nVerify with `cargo test -p demo`.";
        assert!(
            harness
                .session
                .save_plan_content_edit(None, edited.to_owned())
                .unwrap()
        );
        let path = harness.temp_dir.path().join("plans/revised-plan.md");
        let capture = Arc::new(Mutex::new(Vec::new()));
        assert_eq!(
            request_exit(&harness, capture_request(Arc::clone(&capture))).await,
            "Exited plan mode"
        );
        let state = harness.session.plan_state();
        assert_eq!(state.content.as_deref(), Some(edited));
        assert_eq!(state.path.as_deref(), path.to_str());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("approved: true\n"));
        assert!(text.contains("# Revised plan"));
        assert!(text.contains("1. Change `src/lib.rs`."));
        assert!(text.contains("Verify with `cargo test -p demo`."));
        assert!(!text.contains("Implementation notes."));
        let expected = format!(
            "Read the approved plan at {} and implement it.",
            path.display()
        );
        let requests = capture.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].iter().any(|text| text == &expected));
        harness.cleanup();
    })
    .await;
}

fn capture_request(requests: Arc<Mutex<Vec<Vec<String>>>>) -> FauxResponseStep {
    FauxResponseStep::message_factory(move |input| {
        let requests = Arc::clone(&requests);
        let texts = input
            .context
            .as_context()
            .messages
            .iter()
            .filter_map(|message| {
                let Message::User(user) = message else {
                    return None;
                };
                match &user.content {
                    UserContent::Text(text) => Some(text.clone()),
                    UserContent::Blocks(blocks) => Some(
                        blocks
                            .iter()
                            .filter_map(|block| match block {
                                UserContentBlock::Text(text) => Some(text.text.as_str()),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                }
            })
            .collect();
        async move {
            requests.lock().unwrap().push(texts);
            faux_assistant_message("Finished", Default::default())
        }
    })
}

#[tokio::test]
async fn plan_file_editor_readback_tracks_changes_only() {
    run(async {
        let harness = harness(None).await;
        draft(&harness, None);
        harness.session.exit_plan_mode(None).await.unwrap();
        let before = harness.session.plan_state();
        let entries = plan_entries(&harness);
        let path = harness.session.ensure_plan_file_for_edit().unwrap();
        assert_eq!(Some(path.clone()), before.path.map(PathBuf::from));
        let unmodified = fs::read_to_string(&path).unwrap();
        assert!(
            !harness
                .session
                .apply_plan_file_edit(&path, &unmodified)
                .unwrap()
        );
        assert_eq!(plan_entries(&harness), entries);

        let edited = format!("{unmodified}\nUpdated by the editor.\n");
        fs::write(&path, &edited).unwrap();
        let read_back = fs::read_to_string(&path).unwrap();
        assert!(
            harness
                .session
                .read_back_plan_file_edit(&path, &unmodified)
                .unwrap()
        );
        let updated = harness.session.plan_state();
        assert_eq!(updated.content.as_deref(), Some(edited.as_str()));
        assert_eq!(updated.path.as_deref(), path.to_str());
        assert_eq!(updated.revision, before.revision + 1);
        let saved = plan_entries(&harness);
        assert_eq!(saved.len(), entries.len() + 1);
        assert_eq!(saved.last().unwrap()["content"], edited);
        assert!(
            !harness
                .session
                .apply_plan_file_edit(&path, &read_back)
                .unwrap()
        );
        assert_eq!(plan_entries(&harness), saved);

        fs::write(&path, "Updated before opening the editor").unwrap();
        let editor_path = harness.session.ensure_plan_file_for_edit().unwrap();
        let original = fs::read_to_string(&editor_path).unwrap();
        assert!(
            !harness
                .session
                .read_back_plan_file_edit(&editor_path, &original)
                .unwrap()
        );
        assert_eq!(plan_entries(&harness), saved);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn plan_file_directory_falls_back_when_outside_roots() {
    run(async {
        let harness = harness(Some("../outside")).await;
        draft(&harness, Some("?!"));
        let mut before = harness.session.plan_state();
        before.steps.clear();
        harness.session.set_plan_state(before.clone());
        harness.session.exit_plan_mode(None).await.unwrap();
        let path = PathBuf::from(harness.session.plan_state().path.unwrap());
        assert_eq!(
            path.parent().unwrap(),
            harness.settings_manager.agent_dir().join("plans")
        );
        assert!(
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(&format!("plan-{}", &before.plan_id.unwrap()[..8]))
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn plan_file_collision_cleans_up_without_clobbering_other_files() {
    run(async {
        let harness = harness(Some("plans")).await;
        draft(&harness, Some("Review"));
        let mut state = harness.session.plan_state();
        state.plan_id = Some("123456789abc-example".into());
        harness.session.set_plan_state(state);
        let directory = harness.temp_dir.path().join("plans");
        fs::create_dir(&directory).unwrap();
        let existing = directory.join("review.md");
        fs::write(&existing, "Existing file").unwrap();
        let alternate = harness.session.ensure_plan_file_for_edit().unwrap();
        assert_eq!(alternate, directory.join("review-123456789abc.md"));
        assert_eq!(fs::read_to_string(&existing).unwrap(), "Existing file");

        fs::write(&alternate, "Another existing file").unwrap();
        let result = harness.session.exit_plan_mode(None).await.unwrap();
        assert!(result.contains("plan file was not written"));
        assert_eq!(harness.session.plan_state().path, None);
        assert_eq!(
            fs::read_to_string(alternate).unwrap(),
            "Another existing file"
        );
        assert_files(&directory, &["review-123456789abc.md", "review.md"]);
        harness.cleanup();
    })
    .await;
}
