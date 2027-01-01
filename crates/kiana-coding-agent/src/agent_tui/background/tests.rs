use super::*;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_session::background::{BackgroundTaskSpec, TaskOutcome};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use kiana_tui::text::{strip_terminal_sequences, visible_width};

#[test]
fn both_locales_fit_without_internal_ids_or_unwarranted_cost_warnings() {
    for locale in [Locale::Chinese, Locale::English] {
        for cols in [80, 120] {
            let line = running_line(locale, 1, 0, "sleep 40", false);
            assert!(line.contains("sleep 40") && line.contains("/tasks"));
            assert!(!line.contains("费用") && !line.contains("cost"));
            assert!(visible_width(&line) + 4 <= cols);
            let paid = running_line(locale, 1, 0, "codex exec", true);
            assert!(paid.contains("费用") || paid.contains("cost"));
            assert!(visible_width(&paid) + 4 <= cols);
            let mixed = running_line(locale, 1, 2, "生产服务器上的很长的命令", true);
            assert!(visible_width(&mixed) + 4 <= cols, "{mixed}");
            let text = result_line(locale, Status::Failed, "cargo test", 42_300, false);
            assert!(text.contains("42.3") && (text.contains("失败") || text.contains("Failed")));
            assert!(visible_width(&text) + 4 <= cols);
        }
    }
}

async fn open_ui(root: &std::path::Path) -> Ui {
    let cwd = root.to_string_lossy().into_owned();
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        auth_path: Some(root.join("auth.json").to_string_lossy().into_owned()),
        models_path: ModelsPathOption::Path(
            root.join("models.json").to_string_lossy().into_owned(),
        ),
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.clone()),
        agent_dir: Some(cwd.clone()),
        model_runtime: Some(runtime),
        session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
        settings_manager: Some(SettingsManager::in_memory(Default::default())),
        continuity: Some(ContinuityOptions {
            background: true,
            execution: false,
            checkpoints: false,
            work: false,
            ..ContinuityOptions::new(root.join("state"))
        }),
        no_tools: Some(NoTools::All),
        skip_default_model_discovery: true,
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    Ui::new(
        session,
        Launch {
            cwd,
            work: false,
            local_project: true,
            messages: vec![],
            images: vec![],
            benchmark: false,
            inline: false,
        },
        false,
    )
}

fn in_process_rpc(ui: &Ui, root: &std::path::Path) -> (Rpc, tokio::io::DuplexStream) {
    let session = &ui.session;
    let services = kiana_session::agent_session_services::AgentSessionServices {
        cwd: session.session_cwd(),
        agent_dir: root.to_string_lossy().into_owned(),
        model_runtime: session.model_runtime().clone(),
        settings_manager: session.settings_manager(),
        effective_env: None,
        resource_loader: session.resource_loader(),
        diagnostics: Vec::new(),
    };
    let runtime = kiana_session::agent_session_runtime::AgentSessionRuntime::new(
        session.clone(),
        services,
        std::sync::Arc::new(|_| unreachable!()),
        Vec::new(),
        None,
    );
    Rpc::duplex_for_test(std::rc::Rc::new(runtime))
}

#[tokio::test]
async fn terminal_shows_each_receipt_once_and_keeps_delivery_queued_while_typing() {
    tokio::task::LocalSet::new()
        .run_until(async {
            for locale in [Locale::Chinese, Locale::English] {
                let root = tempfile::tempdir().unwrap();
                let mut ui = open_ui(root.path()).await;
                ui.locale = locale;
                assert!(!ui.background.enabled());
                ui.settings_command("background.followUp on").await.unwrap();
                let (release, gate) = tokio::sync::oneshot::channel();
                let (started, running) = tokio::sync::oneshot::channel();
                let job = ui
                    .session
                    .start_background_task(
                        BackgroundTaskSpec::new(ui.session.session_id(), "turn", "bash")
                            .with_description("cargo test"),
                        move |_| async move {
                            started.send(()).unwrap();
                            gate.await.unwrap();
                            TaskOutcome::completed("result")
                        },
                    )
                    .await
                    .unwrap();
                tokio::time::timeout(Duration::from_secs(5), running)
                    .await
                    .unwrap()
                    .unwrap();
                let (mut rpc, _reader)=in_process_rpc(&ui,root.path());
                ui.events.start(&ui.session.session_id(),"turn");
                ui.receive(&mut rpc,
                    json!({"type":"tool_execution_end", "toolName":"bash", "result":{"details":{
                        "taskId":job.task_id,"outputPath":"output","chargeSource":"unknown"
                    }}}),
                ).await.unwrap();
                assert!(ui.poll_background().await);
                ui.background.refresh = true;
                assert!(!ui.poll_background().await);
                ui.receive(&mut rpc,json!({"type":"tool_execution_start","toolName":"wait","args":{"task_id":job.task_id}})).await.unwrap();
                ui.receive(&mut rpc,json!({"type":"tool_execution_end","toolName":"wait","isError":true,"result":{"details":{"taskId":job.task_id,"action":"wait","terminal":false}}})).await.unwrap();
                assert!(ui.background.waiting.is_empty());
                ui.draft = Editor::new("draft");
                release.send(()).unwrap();
                ui.background.version = tokio::time::timeout(
                    Duration::from_secs(5),
                    ui.session.wait_for_background_change(0),
                )
                .await
                .unwrap();
                ui.background.refresh = true;
                assert!(ui.poll_background().await);
                assert!(ui.background.ready.is_none(),"a description or failed wait is insufficient");
                ui.receive(&mut rpc,json!({"type":"tool_execution_end","toolName":"wait","result":{"details":{"taskId":job.task_id,"action":"wait","terminal":false}}})).await.unwrap();
                assert!(!ui.poll_background().await);
                assert_eq!(ui.background.ready, Some((job.task_id.clone(), 1)));
                assert!(!ui.dispatch_background(&rpc));
                ui.receive(&mut rpc,json!({"type":"agent_settled","aborted":false})).await.unwrap();
                assert!(ui.background.enabled());
                assert!(!ui.dispatch_background(&rpc));
                assert_eq!(ui.session.pending_agent_commands().len(), 1);
                assert!(!ui.can_review());
                ui.background.refresh = true;
                assert!(!ui.poll_background().await);
                for cols in [80, 120] {
                    ui.hits = Hits::new(cols - 1, 32);
                    let frame = strip_terminal_sequences(&ui.render(cols, 32, false));
                    assert_eq!(frame.matches("cargo test").count(), 2, "{frame}");
                    let status = if locale == Locale::Chinese {
                        "成功"
                    } else {
                        "Succeeded"
                    };
                    assert!(frame.contains(status) && frame.contains("/tasks"));
                    assert!(!frame.contains(&job.task_id) && !frame.contains("收尾检查"));
                }
                assert_eq!(ui.draft.text, "draft");
                ui.draft = Editor::default();
                ui.events.start(&ui.session.session_id(),"next");
                ui.receive(&mut rpc,
                    json!({"type":"tool_execution_end","toolName":"wait","result":{"details":{
                        "taskId":job.task_id, "terminal":true, "action":"wait"
                    }}}),
                ).await.unwrap();
                ui.receive(&mut rpc,json!({"type":"agent_settled","aborted":false})).await.unwrap();
                assert!(ui.background.ready.is_none());
                ui.background.ready = Some((job.task_id.clone(), 1));
                ui.settings_command("background.followUp off")
                    .await
                    .unwrap();
                assert!(ui.background.ready.is_none());

                assert_eq!(ui.session.pending_agent_commands().len(), 1);
            }
        })
        .await;
}

#[tokio::test]
async fn quitting_with_a_paid_task_asks_and_finish_never_opens_new_requests() {
    tokio::task::LocalSet::new()
        .run_until(async {
            use kiana_session::background::{CloseoutScope, PermissionWindow};
            let root = tempfile::tempdir().unwrap();
            let mut ui = open_ui(root.path()).await;
            let sid = ui.session.session_id();
            let (release, gate) = tokio::sync::oneshot::channel();
            let (started, running) = tokio::sync::oneshot::channel();
            let job = ui
                .session
                .start_background_task(
                    BackgroundTaskSpec::new(&sid, "turn", "agent")
                        .with_charge_source(ChargeSource::MeteredChannel),
                    move |_| async move {
                        started.send(()).unwrap();
                        gate.await.unwrap();
                        TaskOutcome::completed("done")
                    },
                )
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(5), running)
                .await
                .unwrap()
                .unwrap();
            let manager = ui.session.background_task_manager().unwrap().clone();
            let scope = CloseoutScope::Session {
                parent_session_id: sid,
            };
            manager.begin_closeout(scope.clone()).await.unwrap();
            ui.background.refresh = true;
            assert!(ui.poll_background().await);
            let (mut rpc, _reader) = in_process_rpc(&ui, root.path());
            Box::pin(ui.key(&mut rpc, "\x04", 32)).await.unwrap();
            assert!(ui.exit_prompt.is_some() && ui.exit.is_none());
            Box::pin(ui.key(&mut rpc, "\x1b", 32)).await.unwrap();
            assert!(ui.exit_prompt.is_none() && ui.exit.is_none());
            Box::pin(ui.key(&mut rpc, "\x03", 32)).await.unwrap();
            assert!(ui.exit_prompt.is_none() && ui.exit.is_none());
            Box::pin(ui.key(&mut rpc, "\x03", 32)).await.unwrap();
            assert!(ui.exit_prompt.is_some() && ui.exit.is_none());
            for locale in [Locale::Chinese, Locale::English] {
                ui.locale = locale;
                for cols in [80, 120] {
                    ui.hits = Hits::new(cols - 1, 32);
                    let frame = strip_terminal_sequences(&ui.render(cols, 32, false));
                    for label in ui.closeout_labels() {
                        assert!(frame.contains(label), "{frame}");
                    }
                    assert!(frame.contains("Esc") && !frame.contains(&job.task_id));
                }
            }
            assert_eq!(ui.exit_prompt.as_ref().unwrap().choice, 1);
            Box::pin(ui.key(&mut rpc, "\r", 32)).await.unwrap();
            assert!(ui.exit_prompt.is_none());
            let summary = manager.closeout_summary(scope).await.unwrap();
            assert_eq!(summary.permission, PermissionWindow::AwaitingChoice);
            assert!(
                summary
                    .notice
                    .contains(&format!("任务 {}：许可：仅做完已开始", job.task_id))
            );
            assert!(ui.exit.is_none());
            release.send(()).unwrap();
            tokio::time::timeout(
                Duration::from_secs(5),
                ui.session.wait_for_background_change(0),
            )
            .await
            .unwrap();
        })
        .await;
}

#[tokio::test]
async fn changing_conversations_does_not_renew_the_three_turn_limit() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let a = tempfile::tempdir().unwrap();
            let b = tempfile::tempdir().unwrap();
            let mut ui = open_ui(a.path()).await;
            let other = open_ui(b.path()).await;
            let first = ui.session.clone();
            let old = ui.scope();
            ui.background.usage.insert(first.session_id(), 3);
            ui.session = other.session.clone();
            ui.reset_conversation(old);
            ui.settings_command("background.followUp on").await.unwrap();
            assert!(ui.background.enabled());
            let old = ui.scope();
            ui.session = first;
            ui.reset_conversation(old);
            assert!(!ui.background.enabled());
            ui.settings_command("background.followUp on").await.unwrap();
            assert!(!ui.background.enabled());
        })
        .await;
}

async fn reply_to_card(ui: &mut Ui, request: Value, keys: &[&str]) -> Value {
    use tokio::io::{AsyncBufReadExt, BufReader};

    let (mut rpc, reader) = in_process_rpc(ui, std::path::Path::new(&ui.cwd));
    ui.events.start(&ui.session.session_id(), "turn");
    if request["method"] == "permission_card" && request["worker"] != true {
        ui.receive(
            &mut rpc,
            json!({
                "type":"tool_execution_start","toolName":"bash","toolCallId":"live-command",
                "args":request["args"]
            }),
        )
        .await
        .unwrap();
    }
    ui.receive(&mut rpc, request).await.unwrap();
    assert_eq!(ui.dialogs.len(), 1);
    ui.hits = Hits::new(79, 24);
    assert!(ui.render(80, 24, false).contains("pwd"));
    for key in keys {
        Box::pin(ui.key(&mut rpc, key, 24)).await.unwrap();
    }
    assert!(ui.dialogs.is_empty());
    let mut line = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(5),
        BufReader::new(reader).read_until(b'\n', &mut line),
    )
    .await
    .unwrap()
    .unwrap();
    serde_json::from_slice(&line).unwrap()
}

fn command_approval(worker: bool) -> Value {
    json!({
        "type":"extension_ui_request","method":"permission_card","id":"run",
        "worker":worker,"toolName":"bash","args":{"command":"pwd"},"cwd":"/project"
    })
}

#[tokio::test]
async fn declining_with_feedback_disarms_result_review_even_when_the_turn_can_continue() {
    tokio::task::LocalSet::new()
        .run_until(async {
            for keep_going in [false, true] {
                let root = tempfile::tempdir().unwrap();
                let mut ui = open_ui(root.path()).await;
                ui.session.set_continue_after_reject(keep_going);
                ui.settings_command("background.followUp on").await.unwrap();
                ui.background.ready = Some(("task".into(), 1));
                let reply = reply_to_card(
                    &mut ui,
                    command_approval(false),
                    &["\t", "do not run", "\r"],
                )
                .await;
                assert_eq!(reply["value"], "Reject");
                assert_eq!(reply["reason"], "do not run");
                assert!(!ui.stopped_by_reject);
                assert!(!ui.background.enabled());
                assert!(ui.background.ready.is_none());
                assert!(ui.background.cancel.is_cancelled());
            }
        })
        .await;
}

#[tokio::test]
async fn only_current_agent_approval_rejection_or_cancellation_disarms_review() {
    tokio::task::LocalSet::new()
        .run_until(async {
            for (request, key, current) in [
                (command_approval(false), "\x1b", true),
                (command_approval(false), "\x03", true),
                (command_approval(true), "\x1b", false),
                (command_approval(true), "\x03", false),
                (json!({"type":"extension_ui_request","method":"confirm","id":"other","title":"pwd"}), "\x03", false),
            ] {
                let root = tempfile::tempdir().unwrap();
                let mut ui = open_ui(root.path()).await;
                ui.session.set_continue_after_reject(false);
                ui.settings_command("background.followUp on").await.unwrap();
                let pending = Some(("task".to_owned(), 1));
                ui.background.ready.clone_from(&pending);
                let reply = reply_to_card(&mut ui, request, &[key]).await;
                if key == "\x03" {
                    assert_eq!(reply["cancelled"], true);
                } else {
                    assert_eq!(reply["value"], "Reject");
                }
                assert_eq!(ui.stopped_by_reject, current && key == "\x1b");
                assert_eq!(ui.background.enabled(), !current);
                assert_eq!(ui.background.ready, if current { None } else { pending });
                assert_eq!(ui.background.cancel.is_cancelled(), current);
            }
        })
        .await;
}

#[tokio::test]
async fn busy_double_ctrl_c_keeps_its_force_quit_behavior() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let mut ui = open_ui(root.path()).await;
            let (mut rpc, _reader) = in_process_rpc(&ui, root.path());
            ui.background.paid.push("pending".into());
            ui.events.start(&ui.session.session_id(), "busy");
            for _ in 0..2 {
                Box::pin(ui.key(&mut rpc, "\x03", 32)).await.unwrap();
            }
            assert!(matches!(ui.exit, Some(Exit::Quit)));
            assert!(ui.exit_prompt.is_none());
        })
        .await;
}

#[tokio::test]
async fn slash_picker_reaches_provider_setup_and_task_receipts_without_a_model() {
    tokio::task::LocalSet::new()
        .run_until(async {
            for locale in [Locale::Chinese, Locale::English] {
                let root = tempfile::tempdir().unwrap();
                let mut ui = open_ui(root.path()).await;
                let (mut rpc, _reader) = in_process_rpc(&ui, root.path());
                ui.session.settings_manager().set_project_trusted(true);
                ui.locale = locale;
                ui.key(&mut rpc, "/", 24).await.unwrap();
                let expected = [
                    "model add",
                    "model all",
                    "model info",
                    "model refresh",
                    "plan status",
                    "permissions report",
                    "theme light",
                    "diff staged",
                    "skills check",
                    "skills compare",
                    "skills copies",
                    "context check",
                    "context history",
                    "context peek",
                    "context undo",
                    "memory list",
                    "memory show",
                    "tasks closeout",
                    "tasks closeout finish",
                    "tasks closeout continue",
                    "tasks closeout stop",
                    "tasks closeout cancel",
                ];
                for id in expected {
                    assert_eq!(
                        ui.choices().iter().filter(|row| row.id == id).count(),
                        1,
                        "{id}"
                    );
                }
                for id in ["memory edit", "mcp login", "sandbox status"] {
                    assert!(!ui.choices().iter().any(|row| row.id == id));
                }
                ui.query = Editor::new("tasks closeout st");
                ui.key(&mut rpc, "\r", 24).await.unwrap();
                assert_eq!(ui.query.text, "tasks closeout stop");
                assert!(ui.picker == Some(Picker::Actions));
                ui.query = Editor::new("tasks closeout");
                ui.key(&mut rpc, "\r", 24).await.unwrap();
                assert!(ui.picker.is_none());
                ui.key(&mut rpc, "/", 24).await.unwrap();
                let prompt = if locale == Locale::Chinese {
                    "请补齐参数"
                } else {
                    "Complete the arguments"
                };
                for text in [
                    "skills compare first",
                    r#"context history "my docs/file.md""#,
                    "skills check",
                    "memory show",
                    "tasks closeout continue",
                    "tasks closeout cancel",
                ] {
                    ui.query = Editor::new(text);
                    let lines = ui.picker_lines(Picker::Actions, 80, 9, &mut Hits::new(80, 24), 0);
                    assert!(
                        lines
                            .iter()
                            .any(|line| line.contains(prompt) && line.contains('<')),
                        "{text}"
                    );
                    assert!(
                        lines
                            .iter()
                            .all(|line| !line.contains("Enter") && visible_width(line) <= 80)
                    );
                    ui.key(&mut rpc, "\r", 24).await.unwrap();
                    assert_eq!(ui.query.text, format!("{text} "));
                    assert!(ui.picker == Some(Picker::Actions));
                }
                ui.query = Editor::new("skills compare first second");
                assert!(
                    ui.picker_lines(Picker::Actions, 80, 9, &mut Hits::new(80, 24), 0)
                        .iter()
                        .all(|line| !line.contains(prompt))
                );
                let searches = if locale == Locale::Chinese {
                    ["添加", "密钥", "中转", "key", "api"]
                } else {
                    ["add", "provider", "proxy", "key", "api"]
                };
                for text in searches {
                    ui.query = Editor::new(text);
                    assert!(
                        ui.choices()
                            .iter()
                            .take(3)
                            .any(|item| item.id == "model add"),
                        "{text}"
                    );
                }
                ui.query = Editor::new("model ");
                let lines = ui.picker_lines(Picker::Actions, 80, 9, &mut Hits::new(80, 24), 0);
                let hint = if locale == Locale::Chinese {
                    "添加模型渠道"
                } else {
                    "Add a model provider"
                };
                assert!(
                    lines
                        .iter()
                        .any(|line| line.contains("/model add") && line.contains(hint))
                );
                assert!(lines.iter().all(|line| visible_width(line) <= 80));
                ui.key(&mut rpc, "a", 24).await.unwrap();
                ui.key(&mut rpc, "d", 24).await.unwrap();
                ui.key(&mut rpc, "\r", 24).await.unwrap();
                assert_eq!(ui.query.text, "model add");
                assert!(ui.upstream.is_none());
                ui.key(&mut rpc, "\r", 24).await.unwrap();
                assert!(ui.upstream.is_some());
                ui.local_project = false;
                ui.pick(Picker::Actions);
                assert!(ui.choices().iter().all(|row| !matches!(
                    row.id.as_str(),
                    "diff staged" | "ide connect" | "context history" | "skills check"
                )));
                ui.work = true;
                ui.pick(Picker::Actions);
                assert!(ui.choices().iter().all(|row| !matches!(
                    row.id.as_str(),
                    "model add" | "model all" | "tasks closeout"
                )));
                ui.session.dispose();
            }
        })
        .await;
}

#[tokio::test]
async fn rpc_overload_cancels_and_joins_a_new_plan_approval_without_draining() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = kiana_test_support::temp::TempProject::new();
            let mut ui = open_ui(root.project_dir()).await;
            let (mut rpc, _reader) = in_process_rpc(&ui, root.project_dir());
            ui.approve_plan();
            let (cancel, job) = ui.approval.as_ref().unwrap().observe_job();
            assert!(!cancel.is_cancelled() && !job.is_finished());
            rpc.output.overload_for_test();
            let error = ui.poll_updates(&mut rpc).await.unwrap_err();
            assert!(error.to_string().contains("输出积压"));
            // This is the same cleanup finish_open performs on poll errors.
            tokio::time::timeout(Duration::from_secs(5), ui.finish_requests(&mut rpc))
                .await
                .expect("an overloaded terminal must not wait for another poll");
            assert!(cancel.is_cancelled());
            assert!(job.is_finished());
            assert!(ui.approval.is_none());
            assert!(!rpc.output.is_closed(), "frames remain queued");
        })
        .await;
}
