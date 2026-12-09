mod common;

#[allow(
    dead_code,
    reason = "the separate integration exercises the runtime path diagnostics"
)]
#[path = "../src/components/skills_dialog.rs"]
mod skills_dialog;

use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_resources::loader::SkillsResult;
use kiana_resources::skills::{LoadSkillsFromDirOptions, load_skills_from_dir};

#[tokio::test]
async fn reports_empty_and_unreadable_paths() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(common::RuntimeHostOptions {
            agent_settings: Some(serde_json::json!({"skills":["cyclic"]})),
            ..Default::default()
        })
        .await;
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                ..Default::default()
            },
        );
        mode.test_dispatch_submit("/skills");
        insta::assert_snapshot!("empty", mode.test_selector_render_text());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("cyclic", std::path::Path::new(&host.cwd).join("cyclic"))
                .unwrap();
            mode.test_dispatch_submit("/skills");
            assert!(mode.test_selector_render_at(200).contains("cyclic"));
        }
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[test]
fn reports_scope_and_model_invocation() {
    let dir = tempfile::tempdir().unwrap();
    for (name, disabled) in [("read-docs", false), ("run-checks", true)] {
        let skill = dir.path().join(name);
        std::fs::create_dir(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), format!(
            "---\nname: {name}\ndescription: Test skill\ndisable-model-invocation: {disabled}\n---\nInstructions\n"
        )).unwrap();
    }
    let loaded = load_skills_from_dir(LoadSkillsFromDirOptions {
        dir: dir.path().to_string_lossy().into_owned(),
        source: "user".to_owned(),
    });
    let mut rows = skills_dialog::skill_rows(SkillsResult {
        skills: loaded.skills,
        diagnostics: loaded.diagnostics,
    });
    rows.sort();
    assert!(
        rows.iter()
            .any(|row| row.contains("run-checks") && row.contains("disabled"))
    );
    insta::assert_snapshot!("configured", rows.join("\n"));
}
