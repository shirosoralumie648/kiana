use super::*;
use crate::terminal_ui::mouse::Pointer;
use kiana_agent_core::AgentMessage;
use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::{Settings, SettingsManager};
use kiana_session::agent_session::InterruptedStep;
use kiana_session::agent_session_services::AgentSessionServices;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use std::path::{Path, PathBuf};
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

fn step(tool: &str, state: InterruptedState, summary: &str) -> InterruptedStep {
    InterruptedStep::new(tool, state, summary)
}

fn task_with_steps(steps: Vec<InterruptedStep>) -> InterruptedTask {
    InterruptedTask {
        session: "session-under-test".into(),
        user_id: "u1".into(),
        last_message: "m1".into(),
        original: "把周报写完".into(),
        has_images: false,
        steps,
    }
}

fn plain_text(frame: &str) -> String {
    let mut out = String::with_capacity(frame.len());
    let mut chars = frame.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(next) = chars.next() {
                    if next == '\x07' {
                        break;
                    }
                    if next == '\x1b' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[test]
fn describe_labels_partial_and_summary_sanitization() {
    let task = task_with_steps(vec![
        step(
            "read\nfile",
            InterruptedState::Completed,
            "ok\nline1\rline2\u{7}",
        ),
        step("edit", InterruptedState::Failed, ""),
        step("write", InterruptedState::NotExecuted, "   "),
        step(
            "bash",
            InterruptedState::Unknown,
            &"很长的命令输出摘要".repeat(20),
        ),
    ]);
    let long_partial = format!("已流出的半截回答\n第二行{}", "甲".repeat(200));
    let text = describe(&task, Some(&long_partial));
    let lines: Vec<&str> = text.split('\n').collect();
    assert_eq!(lines[0], "上次在这里中断。尚未重新发送。");
    assert_eq!(lines[1], "readfile · ok line1 line2 · 已有成功回执");
    assert_eq!(lines[2], "edit · 工具报错");
    assert_eq!(lines[3], "write · 未执行");
    assert!(lines[4].ends_with(" · 结果未知，请核对") && lines[4].chars().count() < 90);
    let partial_line = lines
        .iter()
        .find(|line| line.contains("中断前已收到的内容（未落盘）"))
        .expect("partial line");
    assert!(partial_line.contains("已流出的半截回答 第二行"));
    assert!(!partial_line.contains("第二行\n") && !partial_line.contains('\r'));
    assert_eq!(
        partial_line.chars().count(),
        "中断前已收到的内容（未落盘）：".chars().count() + 120
    );
    assert_eq!(
        *lines.last().unwrap(),
        "/recover continue 继续 · /recover restart 取回草稿 · /recover discard 不用了"
    );
    let many = task_with_steps(vec![
        InterruptedStep::new("t", InterruptedState::Unknown, "");
        15
    ]);
    let overflow = describe(&many, None);
    assert!(overflow.contains("\n还有 3 步，请查看原对话。\n/recover continue"));
    assert!(!overflow.contains("没有记录到工具执行"));
    assert!(describe(&task_with_steps(Vec::new()), Some("  \n")).contains("没有记录到工具执行。"));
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

async fn open_interrupted_session(root: &Path) -> (AgentSession, PathBuf) {
    let cwd = root.join("ws");
    let agent = root.join("agent");
    let sessions = root.join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::create_dir_all(&agent).unwrap();
    let cwd_str = cwd.to_str().unwrap();
    let agent_str = agent.to_str().unwrap();
    let sessions_str = sessions.to_str().unwrap();
    let models = test_models(&agent).await;
    let settings = SettingsManager::in_memory(Settings::default());
    settings.set_resume_interrupted(false);
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd_str.into()),
        agent_dir: Some(agent_str.into()),
        model_runtime: Some(models),
        session_manager: Some(SessionManager::create(cwd_str, Some(sessions_str), None).unwrap()),
        settings_manager: Some(settings),
        continuity: Some(no_continuity(root)),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    let file = PathBuf::from(session.session_file().unwrap());
    session.with_session_manager_mut(|m| {
        m.append_message(user_msg("把周报写完", 1)).unwrap();
    });
    assert!(session.interrupted_task().is_some());
    (session, file)
}

fn user_msg(text: &str, timestamp: i64) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.to_owned()),
        timestamp,
    }))
}

#[tokio::test(flavor = "current_thread")]
async fn narrow_36x9_and_36x7_show_and_hit_all_three_buttons() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (session, _file) = open_interrupted_session(dir.path()).await;
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.theme = Theme::Plain;
            ui.show_interruption();
            assert!(ui.interruption.is_some());
            for (w, h) in [(36usize, 9usize), (36, 7), (100, 29)] {
                ui.hits = Hits::new(w.saturating_sub(1), h);
                let frame = plain_text(&ui.render(w, h, true));
                for label in ["继续", "重新来", "不用了"] {
                    assert!(frame.contains(label), "{w}x{h} missing {label}: {frame:?}");
                }
                let mut found = HashSet::new();
                for y in 0..h {
                    for x in 0..w {
                        if let Some((Target::Command(cmd), _)) =
                            ui.hits.target(Pointer::click_at(x, y))
                        {
                            found.insert(*cmd);
                        }
                    }
                }
                for cmd in ["/recover continue", "/recover restart", "/recover discard"] {
                    assert!(found.contains(cmd), "{w}x{h} missing hit {cmd}: {found:?}");
                }
            }
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn turn_completion_clears_stopping_notice_only() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (session, _file) = open_interrupted_session(dir.path()).await;
            let services = AgentSessionServices {
                cwd: session.session_cwd(),
                agent_dir: dir.path().join("agent").to_string_lossy().into_owned(),
                model_runtime: session.model_runtime().clone(),
                settings_manager: session.settings_manager(),
                effective_env: None,
                resource_loader: session.resource_loader(),
                diagnostics: Vec::new(),
            };
            let runtime = Rc::new(
                kiana_session::agent_session_runtime::AgentSessionRuntime::new(
                    session.clone(),
                    services,
                    std::sync::Arc::new(|_| unreachable!()),
                    Vec::new(),
                    None,
                ),
            );
            let mut rpc = Rpc::detached_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );

            ui.events.start("session-under-test", "turn-1");
            ui.notice = "正在停止…".into();
            ui.receive(&mut rpc, json!({"type":"agent_settled","aborted":true}))
                .await
                .unwrap();
            assert!(
                ui.notice.is_empty(),
                "stopping notice was not cleared: {}",
                ui.notice
            );

            ui.events.start("session-under-test", "turn-2");
            ui.notice = "别的提示".into();
            ui.receive(&mut rpc, json!({"type":"agent_settled","aborted":true}))
                .await
                .unwrap();
            assert_eq!(ui.notice, "别的提示");
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn auto_resume_ready_respects_pause_draft_and_elapsed() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (session, _file) = open_interrupted_session(dir.path()).await;
            let task = session.interrupted_task().unwrap();
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            let services = AgentSessionServices {
                cwd: session.session_cwd(),
                agent_dir: dir.path().join("agent").to_string_lossy().into_owned(),
                model_runtime: session.model_runtime().clone(),
                settings_manager: session.settings_manager(),
                effective_env: None,
                resource_loader: session.resource_loader(),
                diagnostics: Vec::new(),
            };
            let runtime = Rc::new(
                kiana_session::agent_session_runtime::AgentSessionRuntime::new(
                    session.clone(),
                    services,
                    std::sync::Arc::new(|_| unreachable!()),
                    Vec::new(),
                    None,
                ),
            );
            let mut rpc = Rpc::detached_for_test(runtime);

            ui.interruption = Some(Pending {
                task,
                automatic: Some(Instant::now()),
            });
            assert!(!ui.auto_resume_ready());
            ui.interruption.as_mut().unwrap().automatic =
                Some(Instant::now() - Duration::from_secs(3));
            assert!(ui.auto_resume_ready());

            // A dialog that opens and closes in the same batch must still cancel auto-resume.
            ui.events.start("session-under-test", "turn-1");
            ui.receive(
                &mut rpc,
                json!({
                    "type":"extension_ui_request","id":"req-1","method":"confirm",
                    "title":"批准？","message":"继续？"
                }),
            )
            .await
            .unwrap();
            ui.receive(
                &mut rpc,
                json!({
                    "type":"extension_ui_closed","id":"req-1"
                }),
            )
            .await
            .unwrap();
            assert!(
                ui.dialogs.is_empty(),
                "dialog opened and closed in one batch"
            );
            assert_eq!(ui.interruption.as_ref().unwrap().automatic, None);
            assert!(!ui.auto_resume_ready());
            ui.events = Events::default();
            assert!(!ui.events.active());

            ui.interruption.as_mut().unwrap().automatic =
                Some(Instant::now() - Duration::from_secs(3));
            ui.draft = Editor::new("用户草稿");
            assert!(!ui.auto_resume_ready());
            ui.draft = Editor::default();
            ui.picker = Some(Picker::Actions);
            assert!(!ui.auto_resume_ready());
            ui.picker = None;
            ui.exit = Some(Exit::Quit);
            assert!(!ui.auto_resume_ready());
            ui.exit = None;
            assert!(ui.auto_resume_ready());
            ui.pause_auto_resume(true);
            assert!(!ui.resume_after_paint(&mut rpc).await);
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn restart_draft_prefills_once_without_card_or_autosend() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (session, file) = open_interrupted_session(dir.path()).await;
            let session_id = session.session_id();
            let task = session.interrupted_task().unwrap();
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.show_interruption();
            assert!(ui.interruption.is_some());
            assert!(session.restart_interrupted_task(&task).is_ok());
            assert!(!PathBuf::from(format!("{}.partial", file.display())).exists());
            assert!(session.interrupted_restart_draft().is_some());
            drop(ui);
            session.dispose();
            drop(session);

            let cwd_str = dir.path().join("ws").to_string_lossy().into_owned();
            let agent_str = dir.path().join("agent").to_string_lossy().into_owned();
            let reopened = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd_str.clone()),
                agent_dir: Some(agent_str.clone()),
                model_runtime: Some(test_models(&dir.path().join("agent")).await),
                session_manager: Some(
                    SessionManager::open(
                        file.to_str().unwrap(),
                        dir.path().join("sessions").to_str(),
                        None,
                    )
                    .unwrap(),
                ),
                settings_manager: Some(SettingsManager::in_memory(Settings::default())),
                continuity: Some(no_continuity(&dir.path().join("state2"))),
                no_tools: Some(NoTools::All),
                memory_enabled_override: Some(false),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            assert_eq!(reopened.session_id(), session_id);
            assert_eq!(reopened.interrupted_task(), None);
            let mut ui2 = Ui::new(reopened.clone(), launch_for(&cwd_str), false);
            ui2.show_interruption();
            assert!(ui2.interruption.is_none());
            assert!(ui2.restart_draft);
            assert_eq!(ui2.draft.text, "把周报写完");
            assert_eq!(ui2.notice, "已取回原问题，请核对已完成的操作再发送。");

            reopened.with_session_manager_mut(|m| {
                m.append_message(user_msg("用户随后手动发了新问题", 2))
                    .unwrap();
            });
            let mut ui3 = Ui::new(reopened.clone(), launch_for(&cwd_str), false);
            ui3.show_interruption();
            assert!(reopened.interrupted_restart_draft().is_none());
            assert!(
                !ui3.interruption
                    .as_ref()
                    .is_some_and(|p| p.task.original == "把周报写完")
            );
            assert!(!ui3.restart_draft);
            assert!(ui3.draft.text.is_empty());
            reopened.dispose();
        })
        .await;
}
