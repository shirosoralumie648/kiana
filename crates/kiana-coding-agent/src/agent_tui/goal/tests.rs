use super::*;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::{Settings, SettingsManager};
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use kiana_session::agent_session_services::AgentSessionServices;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use std::path::Path;
use std::rc::Rc;
use tokio::task::LocalSet;

fn launch_for(cwd: &str) -> Launch {
    Launch {
        cwd: cwd.to_owned(),
        work: false,
        local_project: true,
        messages: Vec::new(),
        images: Vec::new(),
        benchmark: false,
        inline: false,
    }
}

async fn test_models(agent: &Path) -> ModelRuntime {
    ModelRuntime::create(CreateModelRuntimeOptions {
        auth_path: Some(agent.join("auth.json").to_string_lossy().into_owned()),
        models_path: ModelsPathOption::Path(
            agent.join("models.json").to_string_lossy().into_owned(),
        ),
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
}

fn no_continuity(root: &Path) -> ContinuityOptions {
    let mut continuity = ContinuityOptions::new(root.join("state"));
    continuity.execution = false;
    continuity.checkpoints = false;
    continuity.background = false;
    continuity
}

async fn open_goal_session(root: &Path) -> AgentSession {
    let cwd = root.join("ws");
    let agent = root.join("agent");
    let sessions = root.join("sessions");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::create_dir_all(&agent).unwrap();
    let cwd_str = cwd.to_str().unwrap();
    let agent_str = agent.to_str().unwrap();
    let sessions_str = sessions.to_str().unwrap();
    let models = test_models(&agent).await;
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd_str.into()),
        agent_dir: Some(agent_str.into()),
        model_runtime: Some(models),
        session_manager: Some(SessionManager::create(cwd_str, Some(sessions_str), None).unwrap()),
        settings_manager: Some(SettingsManager::in_memory(Settings::default())),
        continuity: Some(no_continuity(root)),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
    .session
}

#[test]
fn both_output_limits_pause_the_goal_before_environment_diagnosis() {
    let mut state = State::default();
    for reason in [
        crate::terminal_ui::events::OUTPUT_LIMIT_WARNING,
        "模型拒答，输出达到长度上限",
    ] {
        state.note_turn(&json!({"status":"failed","error":{"message":reason}}));
        assert!(state.output_limited());
    }
    state.note_turn(&json!({"status":"failed","error":{"message":"configuration error"}}));
    assert!(!state.output_limited());
    state.note_turn(&json!({"status":"interrupted"}));
    assert!(!state.output_limited());
}

#[test]
fn paused_turn_settles_cost_once_before_resume_checks_the_remaining_budget() {
    let mut state = SessionGoalState::new("目标", 100);
    state.max_cost_usd = 1.0;
    state.set_cost_baseline(10.0);
    state.add_aux_cost(0.1);
    state.record_spent(10.8);
    assert!((state.spent_usd - 0.9).abs() < 1e-9);
    assert!(state.budget_exhausted_before_round(101).is_none());
    settle_paused_turn(&mut state, 11.0);
    assert_eq!(state.status, GoalStatus::Paused);
    assert!((state.spent_usd - 1.1).abs() < 1e-9);
    state.status = GoalStatus::Active;
    assert_eq!(
        state.budget_exhausted_before_round(102),
        Some(GoalStopReason::Cost)
    );
    settle_paused_turn(&mut state, 11.0);
    assert!((state.spent_usd - 1.1).abs() < 1e-9);
}

#[test]
fn parse_goal_command_reads_subcommands() {
    assert_eq!(parse_goal_command(""), GoalCommand::Status);
    assert_eq!(parse_goal_command("  status "), GoalCommand::Status);
    assert_eq!(parse_goal_command("pause"), GoalCommand::Pause);
    assert_eq!(parse_goal_command("resume"), GoalCommand::Resume);
    assert_eq!(parse_goal_command("cancel"), GoalCommand::Cancel);
    assert_eq!(parse_goal_command("off"), GoalCommand::Cancel);
    assert_eq!(
        parse_goal_command("edit 换个目标"),
        GoalCommand::Edit("换个目标".into())
    );
    assert_eq!(
        parse_goal_command("修好 5 个失败的测试"),
        GoalCommand::Start("修好 5 个失败的测试".into())
    );
    assert_eq!(
        parse_goal_command("status of things"),
        GoalCommand::Start("status of things".into())
    );
}

#[test]
fn goal_status_text_follows_status() {
    let mut state = SessionGoalState::new("修好测试", 100);
    assert_eq!(
        goal_status_text(&state).as_deref(),
        Some("目标 修好测试 · 第 1/12 轮 · $0.00")
    );

    let long = SessionGoalState::new("修复所有错误并更新全部文档", 100);
    assert_eq!(
        goal_status_text(&long).as_deref(),
        Some("目标 修复所有错误并… · 第 1/12 轮 · $0.00")
    );

    state.status = GoalStatus::Paused;
    assert_eq!(
        goal_status_text(&state).as_deref(),
        Some("目标 修好测试 · 已暂停 · 第 1/12 轮 · $0.00")
    );
    state.status = GoalStatus::AwaitingConfirmation;
    assert!(goal_status_text(&state).unwrap().contains("等待确认"));
    state.status = GoalStatus::Completed;
    assert!(goal_status_text(&state).unwrap().contains("已完成"));
    state.status = GoalStatus::Cancelled;
    assert!(goal_status_text(&state).is_none());
    assert!(goal_status_text(&SessionGoalState::default()).is_none());
    let mut stopped = SessionGoalState::new("修好 5 个失败的测试", 100);
    stopped.status = GoalStatus::Stopped;
    stopped.stop_reason = Some(GoalStopReason::Cost);
    assert!(goal_status_text(&stopped).unwrap().contains("花费到上限"));
}

#[tokio::test(flavor = "current_thread")]
async fn restore_goal_downgrades_active_to_awaiting_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = open_goal_session(dir.path()).await;
            session
                .save_goal_state(SessionGoalState::new("修好 5 个失败的测试", 1))
                .unwrap();
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.restore_goal();
            assert_eq!(
                session.goal_state().status,
                GoalStatus::AwaitingConfirmation
            );
            assert!(ui.draft.text.is_empty());
            assert!(ui.goal.next_round.is_none());
            assert!(ui.goal_awaiting_confirmation());
            ui.restore_goal();
            assert_eq!(
                session.goal_state().status,
                GoalStatus::AwaitingConfirmation
            );
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn goal_ready_blocks_while_busy_or_overlay_open() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = open_goal_session(dir.path()).await;
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            assert!(ui.goal_ready());
            ui.events.start("session-under-test", "turn-1");
            assert!(!ui.goal_ready());
            ui.events = Events::default();
            assert!(ui.goal_ready());
            ui.picker = Some(Picker::Actions);
            assert!(!ui.goal_ready());
            ui.picker = None;
            ui.exit = Some(Exit::Quit);
            assert!(!ui.goal_ready());
            ui.exit = None;
            ui.queue.push_for_test("s", "x").unwrap();
            assert!(!ui.goal_ready());
            ui.queue = Queue::default();
            ui.work = true;
            assert!(!ui.goal_ready());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn goal_status_item_only_when_goal_exists() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = open_goal_session(dir.path()).await;
            let ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            let base = ui.footer_status().len();
            assert!(ui.goal_status_item().is_none());
            session
                .save_goal_state(SessionGoalState::new("修好 5 个失败的测试", 1))
                .unwrap();
            let ui2 = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            assert!(ui2.goal_status_item().is_some());
            assert_eq!(ui2.footer_status().len(), base + 1);
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn pause_and_cancel_update_goal_state() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = open_goal_session(dir.path()).await;
            session
                .save_goal_state(SessionGoalState::new("修好 5 个失败的测试", 1))
                .unwrap();
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.pause_goal().unwrap();
            assert_eq!(session.goal_state().status, GoalStatus::Paused);
            assert!(ui.pause_goal().is_ok());
            ui.cancel_goal().unwrap();
            let state = session.goal_state();
            assert_eq!(state.status, GoalStatus::Cancelled);
            assert!(state.final_report.is_some());
            session.dispose();
        })
        .await;
}

#[test]
fn goal_confirmation_text_lists_checks() {
    let mut state = SessionGoalState::new("测试通过 [check: python3 -m pytest -q]", 100);
    let text = goal_confirmation_text(&state);
    assert!(text.contains("将运行以下检查"), "{text}");
    assert!(text.contains("python3 -m pytest -q"), "{text}");
    assert!(text.contains("Enter"), "{text}");
    state.requirements[0].check = None;
    assert!(goal_confirmation_text(&state).contains("没有自动检查"));
}

#[tokio::test(flavor = "current_thread")]
async fn poll_goal_harvests_finished_job_before_last_turn() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = open_goal_session(dir.path()).await;
            session
                .save_goal_state(SessionGoalState::new("修好 5 个失败的测试", goal_now()))
                .unwrap();
            let services = AgentSessionServices {
                cwd: session.session_cwd(),
                agent_dir: dir.path().join("agent").to_string_lossy().into_owned(),
                model_runtime: session.model_runtime().clone(),
                settings_manager: session.settings_manager(),
                effective_env: None,
                resource_loader: session.resource_loader(),
                diagnostics: Vec::new(),
            };
            let runtime = Rc::new(AgentSessionRuntime::new(
                session.clone(),
                services,
                std::sync::Arc::new(|_| unreachable!()),
                Vec::new(),
                None,
            ));
            let mut rpc = Rpc::detached_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            let job: tokio::task::JoinHandle<(Vec<GoalEvidence>, f64)> =
                tokio::task::spawn_local(async { (Vec::new(), 0.0) });
            tokio::task::yield_now().await;
            assert!(job.is_finished());
            ui.goal.job = Some(job);
            ui.goal.last_turn = Some("completed".to_string());
            assert!(ui.poll_goal(&mut rpc).await.unwrap());
            assert!(ui.goal.job.is_none());
            assert_eq!(session.goal_state().round, 2);
            assert_eq!(ui.goal.next_round, Some(2));
            session.dispose();
        })
        .await;
}
