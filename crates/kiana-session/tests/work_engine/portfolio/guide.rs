//! Exercise the existing desk harness and inspect the normalized provider input.
use super::*;
use kiana_ai::types::{Context, Message};
use kiana_ai::utils::transcript::get_current_tools;
use kiana_resources::system_prompt::pmp::{ALL, Skill};
use kiana_session::agent_session::AgentSessionEvent;

const GUIDE: &str = "desk_guide";

fn check_fixed_cost(request: &Context) {
    // Compare the very same request without the added directory, tool listing
    // and declaration. Preserve all timestamps, other tools and section tags.
    assert!(
        get_current_tools(&request.messages)
            .iter()
            .any(|tool| tool.name == GUIDE)
    );
    let mut baseline = request.clone();
    for message in &mut baseline.messages {
        let Message::System(system) = message else {
            continue;
        };
        if let Some(tools) = &mut system.tools_added {
            tools.retain(|tool| tool.name != GUIDE);
        }
        if let Some(sections) = &mut system.sections {
            if let Some(Some(contract)) = sections.get_mut("mode_contract")
                && let Some(start) = contract.find("\n\n勿复述目录")
            {
                let end = contract.find("\n</mode_contract>").unwrap();
                contract.replace_range(start..end, "");
            }
            if let Some(Some(tools)) = sections.get_mut("tools") {
                *tools = tools
                    .lines()
                    .filter(|line| !line.starts_with("- desk_guide"))
                    .collect::<Vec<_>>()
                    .join("\n");
            }
        }
    }
    let full = common::json_text(request).unwrap();
    let before = common::json_text(&baseline).unwrap();
    assert!(full.contains("勿复述目录") && full.contains(GUIDE));
    assert!(!before.contains("勿复述目录") && !before.contains(GUIDE));
    let bytes = full.len() - before.len();
    assert!(bytes <= 1024, "serialized desk overhead: {bytes} bytes");
}

#[tokio::test]
async fn desk_guide_stays_in_the_selected_request_and_never_enters_history() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let base = root(state.path(), None);
        let path = personal_home::prepare_desk(&base).unwrap();
        let manager = WorkspaceHome::prepare(&base, &path)
            .unwrap()
            .open(path.to_str().unwrap())
            .unwrap();
        let wire = Arc::new(Mutex::new(Vec::new()));
        let seen = wire.clone();
        let stream = kiana_session::agent_session::stream_simple_stream_fn();
        let desk = create_harness(HarnessOptions {
            session_manager: Some(manager),
            continuity: Some(ContinuityOptions::new(state.path())),
            initial_active_tool_names: Some(vec!["task".into()]),
            stream_fn: Some(Arc::new(move |model, context, options| {
                seen.lock().unwrap().push(context.0.clone());
                stream(model, context, options)
            })),
            ..Default::default()
        })
        .await;
        let session = &desk.session;
        session.work_engine().open_pm_home().unwrap();
        session.set_permission_mode(kiana_policy::PermissionMode::Workspace);
        let choose = |skill: Skill| pm::call(GUIDE, json!({"title":skill.title()}));
        pm::ask(
            &desk,
            "请为发布评估风险",
            vec![choose(Skill::RiskRegister), choose(Skill::Retro)],
        )
        .await;
        let results = pm::results(&desk, GUIDE);
        assert_eq!(results.len(), 2);
        assert!(!results[0].0 && results[1].0, "{results:?}");
        assert!(session.subagent_parent_context().tools.get(GUIDE).is_none());
        pm::ask(&desk, "你好", vec![]).await;
        pm::ask(&desk, "只读，核对进度", vec![]).await;
        {
            let requests = wire.lock().unwrap();
            assert_eq!(requests.len(), 5);
            check_fixed_cost(&requests[0]);
            assert!(get_current_tools(&requests[4].messages).is_empty());
            for (index, request) in requests.iter().enumerate() {
                let text = common::json_text(request).unwrap();
                for skill in ALL {
                    let expected = matches!(index, 1 | 2) && *skill == Skill::RiskRegister;
                    assert_eq!(text.contains(skill.rule()), expected, "{index}: {skill:?}");
                }
            }
        }
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = cancelled.clone();
        let active = session.clone();
        let unsubscribe = session.subscribe(Arc::new(move |event| {
            if let AgentSessionEvent::ToolExecutionEnd {
                tool_name,
                is_error: false,
                ..
            } = event
                && tool_name == GUIDE
            {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                active.request_abort();
            }
        }));
        pm::ask(&desk, "总结此次交付", vec![choose(Skill::Retro)]).await;
        unsubscribe();
        assert!(cancelled.load(std::sync::atomic::Ordering::SeqCst));
        let work = session
            .work_engine()
            .create("私人事项", vec![])
            .await
            .unwrap();
        session.work_engine().focus(work.work_id).await.unwrap();
        pm::ask(&desk, "讨论安排", vec![]).await;
        session.work_engine().open_pm_home().unwrap();
        pm::ask(&desk, "再聊聊", vec![]).await;
        let history = common::json_text(&session.messages()).unwrap();
        let requests = wire.lock().unwrap();
        let after = &requests[requests.len() - 2..];
        assert!(
            !get_current_tools(&after[0].messages)
                .iter()
                .any(|t| t.name == GUIDE)
        );
        for skill in ALL {
            assert!(!history.contains(skill.rule()));
            assert!(!common::json_text(after).unwrap().contains(skill.rule()));
        }
        drop(requests);
        desk.cleanup();
    })
    .await;
}
