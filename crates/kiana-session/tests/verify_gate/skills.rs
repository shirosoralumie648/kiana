//! Exercises real signed Work receipts, the command dispatcher, independent
//! verification and the provider boundary. The model itself is deterministic.
use super::*;
use kiana_ai::providers::faux::{FauxModelDefinition, FauxResponseStep, faux_assistant_message};
use kiana_session::{agent_session::PromptOptions, panel_commands::execute_work};
use std::sync::{Arc, Mutex};

const RULE: &str = "Run focused regression tests before the full suite.";
const DETAIL: &str = "Reproduce the failing case first.";
type Captured = Arc<Mutex<Vec<String>>>;

async fn setup(state: &Path) -> Harness {
    let cwd = tempfile::tempdir().unwrap();
    init_git_repo(cwd.path(), "other.txt");
    let settings = work_settings(state, cwd.path());
    settings.set_project_trusted(true);
    let h = create_harness(HarnessOptions {
        models: Some(
            ["pm-a", "pm-b"]
                .into_iter()
                .map(|id| FauxModelDefinition {
                    id: id.into(),
                    ..Default::default()
                })
                .collect(),
        ),
        settings_manager: Some(settings),
        temp_dir: Some(cwd),
        continuity: Some(work_continuity(&state.join("continuity"))),
        ..Default::default()
    })
    .await;
    h.session.work_engine().open_pm_home().unwrap();
    h
}

async fn verdict(h: &Harness, pass: bool) -> WorkId {
    let path = h.temp_dir.path();
    if pass {
        std::fs::write(path.join("artifact.txt"), "accepted").unwrap();
    } else if path.join("artifact.txt").exists() {
        std::fs::remove_file(path.join("artifact.txt")).unwrap();
    }
    let id = submitted_work(
        h,
        path,
        vec![verified_evidence(if pass {
            "artifact.txt"
        } else {
            "other.txt"
        })],
    )
    .await;
    let decision = h.session.verify_work(id).await.unwrap();
    assert_eq!(
        decision.verdict,
        if pass {
            WorkVerdict::Accepted
        } else {
            WorkVerdict::Rejected
        },
        "{decision:?}"
    );
    assert!(decision.evidence_verified > 0, "{decision:?}");
    id
}

async fn command(h: &Harness, cmd: &str) -> String {
    match execute_work(&h.session, &format!("skills {cmd}")).await {
        Ok(output) => output,
        Err(error) => {
            let status = execute_work(&h.session, "skills list").await;
            panic!("skills {cmd} failed: {error}, {status:?}");
        }
    }
}

async fn propose(h: &Harness) {
    for _ in 0..2 {
        verdict(h, false).await;
    }
    assert!(!command(h, "").await.contains("v1 "));
    verdict(h, false).await;
    let list = command(h, "list").await;
    assert!(
        list.contains("v1 pmp-work-packages") && list.contains("候选"),
        "{list}"
    );
    let diff = command(h, "diff v1").await;
    assert!(diff.contains(RULE) && diff.contains(DETAIL), "{diff}");
    assert_eq!(diff.matches("回执 ").count(), 3, "{diff}");
    assert_eq!(diff.matches("Work ").count(), 3, "{diff}");
    assert!(execute_work(&h.session, "skills approve 1").await.is_err());
}

fn script(h: &Harness, positive: bool) -> Captured {
    let log = Captured::default();
    let sink = log.clone();
    let step = FauxResponseStep::message_factory(move |input| {
        let sink = sink.clone();
        async move {
            let wire = input.context.as_context();
            let text = common::json_text(&wire.messages).unwrap();
            let mut payload = wire.system_prompt.clone().unwrap_or_default();
            payload.push_str(&text);
            let holdout = payload.contains("available_actions");
            let answer = if !holdout {
                "recorded"
            } else if payload.contains(RULE) != positive {
                r#"{"steps":["full","focused"]}"#
            } else if payload.contains("encoder") {
                r#"{"steps":["reproduce","focused","full"]}"#
            } else if payload.contains("importer") {
                r#"{"steps":["focused","receipt","full"]}"#
            } else {
                r#"{"steps":["focused","full"]}"#
            };
            if holdout {
                assert!(wire.tools.as_ref().is_none_or(Vec::is_empty));
                assert!(!payload.contains("DO_NOT_DISCLOSE"));
            }
            sink.lock().unwrap().push(payload);
            faux_assistant_message(answer, Default::default())
        }
    });
    h.set_responses(vec![step; 24]);
    log
}

async fn turn(h: &Harness, log: &Captured, expected: bool) {
    let count = log.lock().unwrap().len();
    h.session
        .prompt(format!("DO_NOT_DISCLOSE {count}"), PromptOptions::default())
        .await
        .unwrap();
    let messages = log.lock().unwrap();
    assert_eq!(messages.len(), count + 1);
    let latest = messages.last().unwrap();
    assert_eq!(
        latest.contains(RULE),
        expected,
        "{}",
        latest.chars().take(1100).collect::<String>()
    );
}

async fn approve(h: &Harness, log: &Captured) {
    let before = log.lock().unwrap().len();
    let score = command(h, "eval v1").await;
    assert!(
        score.contains("修好 3") && score.contains("净变化 +3"),
        "{score}"
    );
    assert_eq!(log.lock().unwrap().len(), before + 6);
    turn(h, log, false).await;
    command(h, "approve 1").await;
    turn(h, log, true).await;
}

#[test]
fn revision_needs_verified_pairs_and_owner_then_rolls_back_on_the_wire() {
    large_stack::run(|| async {
        let state = tempfile::tempdir().unwrap();
        let h = setup(state.path()).await;
        let log = script(&h, true);
        propose(&h).await;
        assert!(log.lock().unwrap().is_empty());
        turn(&h, &log, false).await;
        approve(&h, &log).await;
        command(&h, "rollback v1").await;
        turn(&h, &log, false).await;
        h.cleanup();
    });
}

#[test]
fn more_broken_than_fixed_cannot_be_promoted() {
    large_stack::run(|| async {
        let state = tempfile::tempdir().unwrap();
        let h = setup(state.path()).await;
        let log = script(&h, false);
        propose(&h).await;
        let score = command(&h, "eval 1").await;
        assert!(
            score.contains("退化 3") && score.contains("不可晋升"),
            "{score}"
        );
        assert!(execute_work(&h.session, "skills approve v1").await.is_err());
        turn(&h, &log, false).await;
        h.cleanup();
    });
}

#[test]
fn switching_model_uses_baseline_until_offline_review_then_two_rejections_retire() {
    large_stack::run(|| async {
        let state = tempfile::tempdir().unwrap();
        let h = setup(state.path()).await;
        let log = script(&h, true);
        propose(&h).await;
        approve(&h, &log).await;
        verdict(&h, true).await;
        h.session
            .set_model(h.models[1].clone(), Default::default())
            .await
            .unwrap();
        turn(&h, &log, false).await;
        let before = log.lock().unwrap().len();
        assert!(command(&h, "list").await.contains("待复核"));
        assert!(command(&h, "review 1").await.contains("离线复核通过"));
        assert_eq!(log.lock().unwrap().len(), before);
        turn(&h, &log, true).await;
        verdict(&h, false).await;
        turn(&h, &log, true).await;
        verdict(&h, false).await;
        turn(&h, &log, false).await;
        assert!(command(&h, "list").await.contains("已自动退回"));
        h.cleanup();
    });
}

#[test]
fn tool_rename_requires_a_new_trial_and_tier_profiles_keep_distinct_rules() {
    use kiana_session::work_d2::{
        CompletionCap, ContextStrategy, EffectiveThinking, ModelTierProfile, PhysicalEndpointId,
    };
    large_stack::run(|| async {
        let state = tempfile::tempdir().unwrap();
        let h = setup(state.path()).await;
        let log = script(&h, true);
        propose(&h).await;
        approve(&h, &log).await;
        assert!(log.lock().unwrap().last().unwrap().contains(DETAIL));
        let model = &h.models[0];
        let choice = ContextStrategy::C2ReFold;
        let profile = ModelTierProfile {
            endpoint: PhysicalEndpointId(format!("{}/{}", model.provider, model.id)),
            thinking: EffectiveThinking::Off,
            admitted: [choice].into(),
            context_window: model.context_window.unwrap_or(128_000),
            completion: CompletionCap::Independent(4096),
            max_thinking_reserve: 0,
            min_visible_output: 128,
        };
        h.session.set_work_context_profile(Some((profile, choice)));
        turn(&h, &log, false).await;
        for _ in 0..3 {
            verdict(&h, false).await;
        }
        let summary = command(&h, "diff 2").await;
        assert!(
            summary.contains("精简") && !summary.contains(DETAIL),
            "{summary}"
        );
        assert!(command(&h, "eval 2").await.contains("净变化 +3"));
        command(&h, "approve 2").await;
        turn(&h, &log, true).await;
        assert!(!log.lock().unwrap().last().unwrap().contains(DETAIL));
        h.session.set_work_context_profile(None);
        turn(&h, &log, true).await;
        assert!(log.lock().unwrap().last().unwrap().contains(DETAIL));
        let mut tools = h.agent.tools();
        let task = tools
            .iter_mut()
            .find(|tool| tool.name == "task")
            .expect("PM task tool");
        task.name = "renamed_task".into();
        h.agent.set_tools(tools);
        let before = log.lock().unwrap().len();
        assert!(command(&h, "list").await.contains("待复核"));
        let conflict = command(&h, "review 1").await;
        assert!(
            conflict.contains("依赖冲突") && conflict.contains("task"),
            "{conflict}"
        );
        let list = command(&h, "list").await;
        assert!(
            list.contains("v3 pmp-work-packages") && list.contains("候选"),
            "{list}"
        );
        assert_eq!(log.lock().unwrap().len(), before);
        h.cleanup();
    });
}

#[test]
fn closed_work_cites_the_verified_run_without_fabricating_receipts() {
    large_stack::run(|| async {
        let state = tempfile::tempdir().unwrap();
        let h = setup(state.path()).await;
        let id = verdict(&h, true).await;
        let original = h.session.work_engine().status(id).await.unwrap();
        let receipt =
            kiana_session::work_ops::work_evidence_id(&original.tip_run().unwrap().run_id.0, 1);
        let closed = h.session.close_work(id, false).await.unwrap();
        let data = serde_json::to_value(&closed.control).unwrap();
        let lessons = data["management"]["retrospective"].as_array().unwrap();
        assert_eq!(lessons.len(), 1, "{data}");
        assert_eq!(lessons[0]["receipt"], receipt);
        assert_eq!(lessons[0]["accepted"], true);
        let status = execute_work(&h.session, &format!("status {}", id.0))
            .await
            .unwrap();
        assert!(
            status.contains("复盘") && status.contains(&receipt),
            "{status}"
        );
        let empty = h.session.create_work("abandoned", vec![]).await.unwrap();
        let abandoned = h.session.close_work(empty.work_id, false).await.unwrap();
        assert_eq!(
            serde_json::to_value(&abandoned.control).unwrap()["management"]["retrospective"],
            serde_json::json!([])
        );
        h.cleanup();
    });
}
