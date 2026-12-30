//! Personal PM desk → registered project → worker → persisted receipt.
#[path = "portfolio/dispatch_contract.rs"]
mod dispatch_contract;
#[path = "portfolio/guide.rs"]
mod guide;
use super::*;
use common::{Harness, HarnessOptions, create_harness, faux_text_response};
use kiana_session::personal_home::{self, portfolio};
use kiana_session::workspace_home::{WorkspaceHome, root};
use std::path::Path;

async fn open(base: &Path, state: &Path, temp: tempfile::TempDir) -> Harness {
    let cwd = temp.path().to_string_lossy().into_owned();
    let home = WorkspaceHome::prepare(base, temp.path()).unwrap();
    let manager = home.open(&cwd).unwrap();
    let h = create_harness(HarnessOptions {
        session_manager: Some(manager),
        temp_dir: Some(temp),
        continuity: Some(ContinuityOptions::new(state)),
        initial_active_tool_names: Some(vec!["task".into(), "read".into(), "write".into()]),
        ..Default::default()
    })
    .await;
    h.session.work_engine().open_pm_home().unwrap();
    h
}

fn commit_fixture(target: &Path, file: &str) {
    for args in [
        vec!["init", "-q"],
        vec!["add", file],
        vec![
            "-c",
            "user.email=pm@example.org",
            "-c",
            "user.name=PM",
            "commit",
            "-qm",
            "fixture",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(target)
                .status()
                .unwrap()
                .success()
        );
    }
}

#[tokio::test]
async fn desk_delegates_only_to_linked_projects_and_observes_the_real_work_receipt() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let base = root(state.path(), None);
        std::fs::create_dir_all(&base).unwrap();
        let desk_dir = tempfile::Builder::new()
            .prefix("personal-workspace")
            .rand_bytes(0)
            .tempdir_in(&base)
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(desk_dir.path(), std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        let desk_path = personal_home::prepare_desk(&base).unwrap();
        assert_eq!(desk_dir.path(), desk_path);
        let desk = open(&base, state.path(), desk_dir).await;
        let remote = open(&base, state.path(), tempfile::tempdir().unwrap()).await;
        assert_eq!(desk.session.work_pm_label(), "Personal PM");
        assert_eq!(remote.session.work_pm_label(), "Project PM");
        assert!(remote.session.get_tool_definition("desk_guide").is_none());
        assert_eq!(
            execute_work(&desk.session, "home").await.unwrap(),
            "Personal PM · Home"
        );
        assert_eq!(
            execute_work(&remote.session, "home").await.unwrap(),
            "Project PM · Home"
        );
        let target = remote.temp_dir.path();
        portfolio::link(&base, target, "gallery").unwrap();
        let charter = portfolio::revise_charter(
            &base,
            target,
            "gallery",
            0,
            Some("CHARTER_PROJECT_GOAL".into()),
            vec!["PRESERVE_OUTPUT".into(),"NO_PUBLIC_RELEASE".into()],
            vec!["protect-file:fixture.txt".into()],
        )
        .unwrap();
        let project_id = charter["projectId"].as_str().unwrap();

        desk.session
            .set_permission_mode(kiana_policy::PermissionMode::Workspace);
        assert!(
            !remote
                .session
                .get_active_tool_names()
                .iter()
                .any(|name| name == "dispatch_project")
        );
        assert!(
            desk.session
                .subagent_parent_context()
                .tools
                .get("dispatch_project")
                .is_none()
        );
        let brief = json!({
            "project":"gallery",
            "objective":"Inspect the fixture","deliverable":"inspection report","out_of_scope":["protect-file:forbidden.txt"],"sources":["fixture.txt"],
            "acceptance_criteria":["file:fixture.txt exists"]
        });
        pm::ask(
            &desk,
            "please brief gallery",
            vec![pm::call("dispatch_project", brief)],
        )
        .await;
        assert!(
            desk.session
                .get_tool_definition("dispatch_project")
                .is_some()
        );
        let replies = pm::results(&desk, "dispatch_project");
        assert_eq!(replies.len(), 1, "{replies:?}");
        assert!(!replies[0].0, "{replies:?}");
        let before = portfolio::inspect(&base).unwrap();
        assert_eq!(before["tickets"][0]["state"], "queued");
        let id = before["tickets"][0]["id"].as_str().unwrap();
        assert!(replies[0].1.contains(id));
        assert!(desk.session.work_headers().await.unwrap().is_empty());
        assert!(remote.session.work_headers().await.unwrap().is_empty());
        assert!(portfolio::take(&desk.session, id).await.is_err());
        std::fs::write(target.join("fixture.txt"), "PRIVATE_WORKER_INPUT").unwrap();
        commit_fixture(target, "fixture.txt");
        remote
            .session
            .set_permission_mode(kiana_policy::PermissionMode::ReadOnly);
        remote.set_responses(vec![
            pm::call("read", json!({"path":"fixture.txt"})),
            faux_text_response("PRIVATE_WORKER_RESULT"),
        ]);
        let plan = portfolio::review_batch(&base, &[(id, target)]).unwrap();
        let invalid = portfolio::take_reviewed(&remote.session, id, Some(&"0".repeat(64))).await;
        assert!(invalid.unwrap_err().contains("review"));
        assert!(remote.session.work_headers().await.unwrap().is_empty());
        assert_eq!(
            portfolio::inspect(&base).unwrap()["tickets"][0]["state"],
            "queued"
        );
        let answer = portfolio::take_reviewed(&remote.session, id, Some(&plan[0].review_key)).await;
        let after = portfolio::inspect(&base).unwrap();
        let row = &after["tickets"][0];
        let work = remote.session.work_headers().await.unwrap();
        assert_eq!(work.len(), 1, "{answer:?} {row}");
        let header = &work[0];
        assert!(header.constraints[0].contains(project_id));
        assert!(header.constraints[0].contains("CHARTER_PROJECT_GOAL"));
        assert_eq!(header.constraints[1], "PRESERVE_OUTPUT");
        let attachment=kiana_session::work_context::work_header_attachment(header);
        assert!(attachment.contains("inspection report")&&attachment.contains("protect-file:forbidden.txt"),"{attachment}");
        assert_eq!(
            header
                .control
                .goal_contract
                .as_ref()
                .unwrap()
                .must_not()
                .values()
                .next()
                .unwrap()
                .text(),
            "protect-file:fixture.txt"
        );
        assert_eq!(row["receipt"]["progress"]["prohibitions"].as_array().unwrap().len(),2);
        for id in ["must-not-1","must-not-2"] {
            assert!(row["coverage"].as_array().unwrap().iter().any(|item|
                item["clause"].as_str().is_some_and(|s|s.starts_with(id)) && item["status"]=="verified"),"{row}");
        }
        assert_eq!(row["charter"]["projectId"], project_id);
        assert_eq!(row["charter"]["revision"], 1);
        assert_eq!(row["outdated"], false);
        assert_eq!(row["receipt"]["workUid"], header.work_uid);
        assert_eq!(row["receipt"]["lifecycle"], header.state.as_str());
        assert_eq!(row["receipt"]["runId"], header.tip_run().unwrap().run_id.0);
        assert_eq!(row["state"], "accepted", "{answer:?} {row}");
        assert!(answer.is_ok());
        assert_eq!(row["receipt"]["progress"]["revision"], header.revision);
        assert_eq!(row["receipt"]["progress"]["workerStatus"], "success");
        assert_eq!(row["receipt"]["progress"]["checks"], "passed");
        assert!(row["receipt"]["progress"]["milestones"].is_null());
        dispatch_contract::check_performance(&remote,&header.tip_run().unwrap().run_id.0).await;
        assert!(!after.to_string().contains("PRIVATE_WORKER"));
        assert!(
            !after
                .to_string()
                .contains(&target.to_string_lossy().to_string())
        );
        assert!(portfolio::take(&remote.session, id).await.is_err());
        assert_eq!(remote.session.work_headers().await.unwrap().len(), 1);
        let revision = kiana_session::receipt::workspace_fingerprint(target).unwrap();
        assert_eq!(row["receipt"]["progress"]["workspaceRevision"], revision);
        // A different project contributes a readiness count, never an
        // objective, alias, path, or foreign Work identifier.
        let external = open(&base, state.path(), tempfile::tempdir().unwrap()).await;
        let external_dir = external.temp_dir.path();
        portfolio::link(&base, external_dir, "PRIVATE_OTHER_PROJECT").unwrap();
        let other = portfolio::enqueue(
            &base,
            "PRIVATE_OTHER_PROJECT",
            "PRIVATE_OTHER_OBJECTIVE",
            vec!["file:other exists".into()],
        )
        .unwrap();
        std::fs::write(external_dir.join("other"), "PRIVATE_OTHER_CONTENT").unwrap();
        commit_fixture(external_dir, "other");
        external
            .session
            .set_permission_mode(kiana_policy::PermissionMode::ReadOnly);
        external.set_responses(vec![
            pm::call("read", json!({"path":"other"})),
            faux_text_response("PRIVATE_OTHER_REPORT"),
        ]);
        portfolio::take(&external.session, &other).await.unwrap();
        let follow = portfolio::enqueue_after(
            &base,
            "gallery",
            "长期维护第二阶段",
            vec!["file:fixture.txt exists".into()],
            vec![id.to_owned(), other],
        )
        .unwrap();
        std::fs::write(target.join("fixture.txt"), "changed between waves").unwrap();
        remote.session.work_engine().open_pm_home().unwrap();
        let missing = portfolio::take(&remote.session, &follow).await.unwrap_err();
        assert_eq!(missing, portfolio::UPSTREAM_REVIEW);
        let sources = [external_dir.to_owned()];
        let rejected =
            portfolio::take_reviewed_with_sources(&remote.session, &follow, None, &sources)
                .await
                .unwrap_err();
        assert!(
            rejected.contains("changed after prerequisite"),
            "{rejected}"
        );
        assert_eq!(
            portfolio::inspect(&base).unwrap()["tickets"][0]["state"],
            "queued"
        );
        assert_eq!(remote.session.work_headers().await.unwrap().len(), 1);
        std::fs::write(target.join("fixture.txt"), "PRIVATE_WORKER_INPUT").unwrap();
        remote.session.settings_manager().set_project_trusted(true);
        let observe = |reply: &'static str| {
            kiana_ai::providers::faux::FauxResponseStep::message_factory(move |input| async move {
                let wire = common::json_text(&input.context).unwrap();
                if reply.starts_with('{') {
                    let plain = wire.replace('\\', "");
                    for mark in [
                        "handoffHistory",
                        "localPrerequisites",
                        "\"checkoutMatches\":true",
                        "\"externalAcceptedCount\":1",
                        "\"checks\":\"passed\"",
                    ] {
                        assert!(plain.contains(mark), "missing {mark} in {plain}");
                    }
                    for hidden in ["PRIVATE_WORKER", "PRIVATE_OTHER", "Inspect the fixture"] {
                        assert!(!plain.contains(hidden), "{hidden} in {plain}");
                    }
                }
                for marker in [
                    "CHARTER_PROJECT_GOAL",
                    "PRESERVE_OUTPUT",
                    "NO_PUBLIC_RELEASE",
                ] {
                    assert!(
                        wire.contains(marker),
                        "{marker} must reach both the project PM and the worker"
                    );
                }
                kiana_ai::providers::faux::faux_assistant_message(reply, Default::default())
            })
        };
        remote.set_responses(vec![
            observe(r#"{"action":"dispatch","steps":["check migration"]}"#),
            pm::call("read", json!({"path":"fixture.txt"})),
            observe("PRIVATE_SECOND_WORKER"),
        ]);
        portfolio::take_reviewed_with_sources(&remote.session, &follow, None, &sources)
            .await
            .unwrap();
        let snapshot = portfolio::inspect(&base).unwrap();
        let next = snapshot["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == follow)
            .unwrap();
        assert_eq!(next["state"], "accepted");
        assert_eq!(next["receipt"]["progress"]["planningRevision"], revision);
        assert_eq!(next["receipt"]["progress"]["milestones"], 1);
        assert!(next["receipt"]["progress"]["leadTokens"].is_u64());
        assert!(next["receipt"]["progress"]["workerTokens"].is_u64());
        assert!(!snapshot.to_string().contains("PRIVATE_SECOND_WORKER"));
        let dependent = portfolio::enqueue_after(
            &base,
            "gallery",
            "old delivery",
            vec!["file:fixture.txt exists".into()],
            vec![follow.clone()],
        )
        .unwrap();
        let changed = portfolio::revise_charter(
            &base,
            target,
            "gallery",
            1,
            Some("NEW_GOAL".into()),
            vec![],
            vec![],
        )
        .unwrap();
        assert_eq!(charter["projectId"], changed["projectId"]);
        assert_eq!(changed["revision"], 2);
        let stale = portfolio::inspect(&base).unwrap();
        for old in stale["tickets"].as_array().unwrap() {
            if old["project"] == "PRIVATE_OTHER_PROJECT" {
                assert_eq!(old["outdated"], false);
                continue;
            }
            assert_eq!(old["outdated"], true);
            if old["id"] == dependent {
                assert_eq!(old["waitingFor"], json!([follow]));
            } else {
                assert_eq!(old["state"], "accepted");
            }
        }
        assert!(portfolio::review(&base, target, &dependent).is_err());
        assert!(
            portfolio::enqueue_after(
                &base,
                "gallery",
                "new delivery",
                vec!["file:fixture.txt exists".into()],
                vec![follow.clone()]
            )
            .is_err()
        );
        assert!(desk.session.work_headers().await.unwrap().is_empty());
        external.cleanup();
        remote.cleanup();
        desk.cleanup();
    })
    .await;
}

#[tokio::test]
async fn desk_selects_projects_for_one_turn_and_never_offers_local_execution() {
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
            initial_active_tool_names: Some(vec!["task".into(), "read".into(), "write".into()]),
            stream_fn: Some(Arc::new(move |model, context, options| {
                let tools = kiana_ai::utils::transcript::get_current_tools(&context.0.messages)
                    .into_iter()
                    .chain(context.0.tools.clone().into_iter().flatten())
                    .map(|tool| tool.name.clone())
                    .collect::<Vec<_>>();
                seen.lock()
                    .unwrap()
                    .push((tools, common::json_text(&context.0.messages).unwrap()));
                stream(model, context, options)
            })),
            ..Default::default()
        })
        .await;
        desk.session.work_engine().open_pm_home().unwrap();
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        portfolio::link(&base, a.path(), "api").unwrap();
        portfolio::link(&base, b.path(), "api-v2").unwrap();
        let queue = |alias, title| {
            portfolio::enqueue(&base, alias, title, vec!["file:test exists".into()]).unwrap()
        };
        let old = queue("api", "OLD_API_BRIEF");
        portfolio::cancel(&base, &old).unwrap();
        let new = queue("api-v2", "NEW_API_BRIEF");
        queue("api-v2", "ANOTHER_BRIEF");
        execute_work(&desk.session, "profile inbox 1")
            .await
            .unwrap();
        execute_work(&desk.session, "personal set 旅行 PRIVATE_TRAVEL_FACT")
            .await
            .unwrap();
        pm::ask(&desk, "旅行之前看看api的进度", vec![]).await;
        pm::ask(&desk, "现在看 api-v2 MARKER_B", vec![]).await;
        pm::ask(&desk, &format!("查 {new}"), vec![]).await;
        execute_work(&desk.session, "profile inbox 2")
            .await
            .unwrap();
        pm::ask(&desk, "比较 api-v2 和 api", vec![]).await;
        pm::ask(&desk, "看看 api MARKER_A", vec![]).await;
        pm::ask(&desk, "再看 api-v2", vec![]).await;
        pm::ask(&desk, "上次 api 进度", vec![]).await;
        pm::ask(&desk, "旅行安排", vec![]).await;
        portfolio::unlink(&base, a.path(), "api").unwrap();
        let replacement = tempfile::tempdir().unwrap();
        portfolio::link(&base, replacement.path(), "api").unwrap();
        pm::ask(&desk, "再看 api", vec![]).await;
        for i in 0..6 {
            pm::ask(&desk, &format!("api 短对话 ROUND_{i}"), vec![]).await;
        }
        pm::ask(&desk, "请继续。", vec![]).await;
        pm::ask(&desk, "现在呢？", vec![]).await;
        pm::ask(&desk, "旅行安排", vec![]).await;
        pm::ask(&desk, "继续", vec![]).await;
        pm::ask(&desk, &format!("再查 {new}"), vec![]).await;
        pm::ask(&desk, "Continue.", vec![]).await;
        pm::ask(&desk, "再看 api REPLACED_MARKER", vec![]).await;
        portfolio::unlink(&base, replacement.path(), "api").unwrap();
        portfolio::link(&base, a.path(), "api").unwrap();
        pm::ask(&desk, "然后呢", vec![]).await;
        pm::ask(&desk, &format!("查 {}", uuid::Uuid::new_v4()), vec![]).await;
        pm::ask(&desk, "现在看 api-v2 BEFORE_CHARTER", vec![]).await;
        portfolio::revise_charter(
            &base,
            b.path(),
            "api-v2",
            0,
            Some("API_V2_LONG_TERM".into()),
            vec!["WORKER_RULE".into()],
            vec![],
        )
        .unwrap();
        pm::ask(&desk, "继续。", vec![]).await;
        pm::ask(&desk, "再看 api-v2", vec![]).await;
        pm::ask(&desk, "再看 api", vec![]).await;
        {
            let requests = wire.lock().unwrap();
            assert_eq!(requests.len(), 28);
            assert!(requests[25].1.contains("confirm_scope"));
            assert!(!requests[25].1.contains("BEFORE_CHARTER"));
            assert!(requests[26].1.contains("API_V2_LONG_TERM"));
            assert!(!requests[26].1.contains("BEFORE_CHARTER"));
            assert!(!requests[26].1.contains("WORKER_RULE"));
            assert!(!requests[27].1.contains("API_V2_LONG_TERM"));
            for (index, (names, _)) in requests.iter().enumerate() {
                if matches!(index, 7 | 17 | 18 | 22 | 23 | 25) {
                    assert!(names.is_empty(), "{index}: {names:?}");
                } else {
                    assert!(
                        names.iter().any(|n| n == "dispatch_project"),
                        "{index}: {names:?}"
                    );
                }
                assert!(
                    !names.iter().any(|n| matches!(
                        n.as_str(),
                        "task" | "peek_source" | "verify_submission" | "write" | "update_plan"
                    )),
                    "{names:?}"
                );
            }
            assert!(requests[0].1.contains("OLD_API_BRIEF"));
            assert!(requests[0].1.contains("PRIVATE_TRAVEL_FACT"));
            assert!(!requests[0].1.contains("NEW_API_BRIEF"));
            assert!(!requests[0].1.contains("api-v2"));
            assert!(
                requests[2]
                    .1
                    .replace('\\', "")
                    .contains(r#""linkedProjects":["api-v2"]"#)
            );
            assert!(
                requests[3]
                    .1
                    .replace('\\', "")
                    .contains(r#""linkedProjects":["api","api-v2"]"#)
            );
            assert!(!requests[1].1.contains("OLD_API_BRIEF"));
            assert!(!requests[1].1.contains("PRIVATE_TRAVEL_FACT"));
            assert!(requests[2].1.contains("NEW_API_BRIEF"));
            assert!(!requests[2].1.contains("ANOTHER_BRIEF"));
            assert!(requests[3].1.contains("OLD_API_BRIEF"));
            assert!(!requests[1].1.contains("旅行之前"));
            assert!(!requests[2].1.contains("MARKER_B"));
            assert!(!requests[3].1.contains("MARKER_B"));
            assert!(!requests[4].1.contains("旅行之前"));
            assert!(requests[5].1.contains("MARKER_B"), "{}", requests[5].1);
            assert!(!requests[5].1.contains("MARKER_A"));
            assert!(requests[6].1.contains("MARKER_A"));
            assert!(!requests[6].1.contains("MARKER_B"));
            assert!(requests[7].1.contains("PRIVATE_TRAVEL_FACT"));
            assert!(!requests[7].1.contains("BRIEF"));
            assert!(!requests[7].1.contains("MARKER_"));
            assert!(!requests[8].1.contains("OLD_API_BRIEF"));
            assert!(!requests[8].1.contains("NEW_API_BRIEF"));
            assert!(!requests[8].1.contains("MARKER_A"));
            assert!(!requests[14].1.contains("ROUND_0"));
            assert!(requests[14].1.contains("ROUND_1"));
            assert!(requests[14].1.contains("ROUND_5"));
            for i in [15, 16] {
                assert!(requests[i].1.contains("ROUND_5"), "{}", requests[i].1);
                assert!(!requests[i].1.contains("BRIEF"));
            }
            assert!(requests[17].1.contains("PRIVATE_TRAVEL_FACT"));
            assert!(requests[20].1.contains("NEW_API_BRIEF"));
            assert!(!requests[20].1.contains("ANOTHER_BRIEF"));
            for i in [18, 22, 23] {
                assert!(requests[i].1.contains("confirm_scope"), "{}", requests[i].1);
                assert!(!requests[i].1.contains("TRAVEL_FACT"));
                assert!(!requests[i].1.contains("BRIEF"));
                assert!(!requests[i].1.contains("REPLACED_MARKER"));
                assert!(!requests[i].1.contains("ROUND_"));
            }
        }
        desk.set_responses(vec![faux_text_response("unindexed response")]);
        desk.session
            .prompt(
                "api-v2 旅行 EXTENSION_TURN".into(),
                PromptOptions {
                    source: Some(kiana_ext_api::events::InputSource::Extension),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        pm::ask(&desk, "继续。", vec![]).await;
        {
            let requests = wire.lock().unwrap();
            assert_eq!(requests.len(), 30);
            assert!(requests[28].1.contains("EXTENSION_TURN"));
            for i in [28, 29] {
                let context = &requests[i].1;
                assert!(context.contains("confirm_scope"), "{context}");
                for token in [
                    "PRIVATE_TRAVEL_FACT",
                    "API_V2_LONG_TERM",
                    "MARKER_",
                    "BRIEF",
                    "ROUND_",
                    "unindexed response",
                ] {
                    assert!(!context.contains(token), "{token} in {context}");
                }
            }
            assert!(!requests[29].1.contains("EXTENSION_TURN"));
        }
        let history = common::json_text(&desk.session.messages()).unwrap();
        assert!(!history.contains("PRIVATE_TRAVEL_FACT") && !history.contains("OLD_API_BRIEF"));
        assert!(
            history.contains("ROUND_0")
                && history.contains("MARKER_A")
                && history.contains("MARKER_B")
        );
        desk.cleanup();
    })
    .await;
}

#[tokio::test]
async fn escalation_is_a_decision_request_and_never_a_worker_receipt() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let base = root(state.path(), None);
        let project = open(&base, state.path(), tempfile::tempdir().unwrap()).await;
        portfolio::link(&base, project.temp_dir.path(), "billing").unwrap();
        portfolio::revise_charter(
            &base,
            project.temp_dir.path(),
            "billing",
            0,
            Some("Maintain billing reports".into()),
            vec![],
            vec!["Do not publish".into()],
        )
        .unwrap();
        let id = portfolio::enqueue(
            &base,
            "billing",
            "持续维护账单迁移方案",
            vec!["file:report.txt exists".into()],
        )
        .unwrap();
        project.set_responses(vec![faux_text_response(
            r#"{"action":"escalate","category":"dependency","reason":"PRIVATE_DECISION_NEEDED"}"#,
        )]);
        let result = portfolio::take(&project.session, &id).await;
        assert!(result.is_err());
        let view = portfolio::inspect(&base).unwrap();
        let row = &view["tickets"][0];
        assert_eq!(row["state"], "needs_review", "{result:?} {view}");
        assert_eq!(row["receipt"]["phase"], 1);
        assert_eq!(row["receipt"]["progress"]["escalated"], true);
        assert_eq!(row["receipt"]["progress"]["blocker"], "dependency");
        assert!(row["receipt"]["progress"]["leadTokens"].is_u64());
        assert!(row["receipt"]["runId"].is_null());
        assert!(row["receipt"]["progress"]["workerStatus"].is_null());
        assert!(!view.to_string().contains("PRIVATE_DECISION_NEEDED"));
        assert!(
            project.session.work_headers().await.unwrap()[0]
                .runs
                .is_empty()
        );
        project.session.work_engine().open_pm_home().unwrap();
        portfolio::reconcile(&project.session, &id).await.unwrap();
        assert_eq!(
            portfolio::inspect(&base).unwrap()["tickets"][0]["state"],
            "needs_review"
        );
        // Changing a clause without changing the local version must not let a
        // revised brief silently adopt the earlier Work, even after a restart.
        let file = personal_home::directory(&base).join("portfolio.json");
        let mut changed: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        changed["charters"]["billing"]["mustNot"] = json!(["Do not deploy"]);
        let bytes = kiana_json::stringify(&changed);
        std::fs::write(&file, &bytes).unwrap();
        let error = portfolio::reconcile(&project.session, &id)
            .await
            .unwrap_err();
        assert!(error.contains("contract"), "{error}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), bytes);
        portfolio::revise_charter(
            &base,
            project.temp_dir.path(),
            "billing",
            1,
            None,
            vec![],
            vec![],
        )
        .unwrap();
        assert!(
            portfolio::reconcile(&project.session, &id)
                .await
                .unwrap_err()
                .contains("changed")
        );
        project.cleanup();
    })
    .await;
}

#[test]
fn legacy_receipts_remain_readable_and_upgrade_on_the_next_mutation() {
    let state = tempfile::tempdir().unwrap();
    let base = root(state.path(), None);
    let project = tempfile::tempdir().unwrap();
    portfolio::link(&base, project.path(), "a").unwrap();
    let id =
        portfolio::enqueue(&base, "a", "read", vec!["file:fixture.txt exists".into()]).unwrap();
    let path = personal_home::directory(&base).join("portfolio.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["version"] = json!(1);
    saved.as_object_mut().unwrap().remove("consumed_offers");
    saved["tickets"][0]["state"] = json!("accepted");
    saved["tickets"][0]["receipt"] = json!({"workId":1,"workUid":"legacy-work","runId":"legacy-run",
        "lifecycle":"accepted","evidence":3,"phase":1});
    let bytes = kiana_json::stringify(&saved);
    std::fs::write(&path, &bytes).unwrap();
    let report = portfolio::inspect(&base).unwrap();
    assert_eq!(report["tickets"][0]["id"], id);
    assert!(report["tickets"][0]["receipt"].get("progress").is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), bytes);
    portfolio::enqueue(&base, "a", "check", vec!["file:fixture.txt exists".into()]).unwrap();
    let current: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(current["version"], 8);
    assert_eq!(current["tickets"][0], saved["tickets"][0]);
    let activity = &current["activity"][&id];
    assert_eq!(activity["reports"][0]["state"], "accepted");
    assert!(activity.get("startedAtMs").is_none());
    saved["version"] = json!(999);
    std::fs::write(&path, kiana_json::stringify(&saved)).unwrap();
    assert!(portfolio::inspect(&base).is_err());
}

#[test]
fn dependency_graph_rejects_cycles_and_cannot_be_implicitly_rewritten() {
    let state = tempfile::tempdir().unwrap();
    let base = root(state.path(), None);
    let project = tempfile::tempdir().unwrap();
    portfolio::link(&base, project.path(), "api").unwrap();
    let dispatch = |goal: &str, after: Vec<String>| {
        portfolio::enqueue_after(&base, "api", goal, vec!["file:foo exists".into()], after)
    };
    let a = dispatch("first", vec![]).unwrap();
    let b = dispatch("second", vec![a.clone()]).unwrap();
    let c = dispatch("third", vec![b.clone()]).unwrap();
    let d = dispatch("separate", vec![]).unwrap();
    assert_eq!(dispatch("second", vec![a.clone()]).unwrap(), b);
    assert!(dispatch("second", vec![]).is_err());
    assert!(dispatch("self", vec!["missing".into()]).is_err());
    assert!(dispatch("duplicate", vec![a.clone(), a.clone()]).is_err());
    assert!(portfolio::review(&base, project.path(), &b).is_err());
    let pair = |id| (id, project.path());
    assert!(portfolio::review_batch(&base, &[pair(a.as_str()), pair(d.as_str())]).is_err());
    let steps = portfolio::review_batch(
        &base,
        &[pair(b.as_str()), pair(c.as_str()), pair(a.as_str())],
    )
    .unwrap();
    assert_eq!(
        steps.iter().map(|job| job.wave).collect::<Vec<_>>(),
        [2, 3, 1]
    );
    assert_eq!(steps[0].predecessors, vec![2]);
    portfolio::cancel(&base, &a).unwrap();
    assert!(portfolio::review_batch(&base, &[pair(b.as_str())]).is_err());
    assert!(dispatch("new", vec![a.clone()]).is_err());
    let path = personal_home::directory(&base).join("portfolio.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["tickets"][0]["after"] = json!([c]);
    std::fs::write(&path, kiana_json::stringify(&saved)).unwrap();
    assert!(portfolio::inspect(&base).is_err());
}

#[test]
fn bounded_retention_preserves_referenced_receipts_including_new_edges() {
    let state = tempfile::tempdir().unwrap();
    let base = root(state.path(), None);
    let project = tempfile::tempdir().unwrap();
    portfolio::link(&base, project.path(), "api").unwrap();
    let checks = vec!["file:foo exists".to_owned()];
    let id = portfolio::enqueue(&base, "api", "upstream", checks.clone()).unwrap();
    let path = personal_home::directory(&base).join("portfolio.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["tickets"][0]["state"] = json!("accepted");
    saved["tickets"][0]["receipt"] = json!({"workId":1,"workUid":"uid","runId":"run",
        "lifecycle":"accepted","evidence":1,"phase":1});
    let rows = saved["tickets"].as_array_mut().unwrap();
    for _ in 1..256 {
        let mut row = rows[0].clone();
        row["id"] = json!(uuid::Uuid::new_v4().to_string());
        rows.push(row);
    }
    std::fs::write(&path, kiana_json::stringify(&saved)).unwrap();
    let next =
        portfolio::enqueue_after(&base, "api", "downstream", checks.clone(), vec![id.clone()])
            .unwrap();
    portfolio::enqueue(&base, "api", "other", checks).unwrap();
    assert_eq!(
        portfolio::review(&base, project.path(), &next).unwrap(),
        "api"
    );
    let view = portfolio::inspect(&base).unwrap();
    assert_eq!(view["tickets"].as_array().unwrap().len(), 256);
    assert!(
        view["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == id)
    );
}

#[test]
fn batch_disallows_sibling_packages_sharing_a_git_checkout() {
    let state = tempfile::tempdir().unwrap();
    let base = root(state.path(), None);
    let repo = tempfile::tempdir().unwrap();
    let a = repo.path().join("first");
    let b = repo.path().join("second");
    let queue = |dir: &std::path::Path, alias| {
        std::fs::create_dir(dir).unwrap();
        portfolio::link(&base, dir, alias).unwrap();
        portfolio::enqueue(&base, alias, "read fixture", vec!["file:foo exists".into()]).unwrap()
    };
    let first = queue(&a, "api");
    let second = queue(&b, "web");
    let preview = || portfolio::review_batch(&base, &[(&first, &a), (&second, &b)]);
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    assert!(preview().unwrap_err().contains("worktrees"));
    std::fs::remove_dir(repo.path().join(".git")).unwrap();
    std::fs::write(repo.path().join(".git"), "gitdir: ignored").unwrap();
    assert!(preview().is_err());
    for dir in [&a, &b] {
        std::fs::write(dir.join(".git"), "gitdir: ignored").unwrap();
    }
    assert_eq!(preview().unwrap().len(), 2);
}

#[test]
fn a_project_change_invalidates_downstream_work_and_preserves_pending_decisions() {
    let state = tempfile::tempdir().unwrap();
    let base = root(state.path(), None);
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    portfolio::link(&base, a.path(), "api").unwrap();
    portfolio::link(&base, b.path(), "app").unwrap();
    let checks = vec!["file:report exists".to_owned()];
    let first = portfolio::enqueue(&base, "api", "first", checks.clone()).unwrap();
    let second =
        portfolio::enqueue_after(&base, "app", "second", checks.clone(), vec![first.clone()])
            .unwrap();
    let third =
        portfolio::enqueue_after(&base, "app", "third", checks.clone(), vec![second.clone()])
            .unwrap();
    let path = personal_home::directory(&base).join("portfolio.json");
    let mut old: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    old["version"] = json!(2);
    old.as_object_mut().unwrap().remove("consumed_offers");
    for (i, row) in old["tickets"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        if i == 2 {
            row["state"] = json!("running");
            break;
        }
        row["state"] = json!("accepted");
        row["receipt"] = json!({"workId":1,"workUid":"test","runId":"r","evidence":2,"lifecycle":"accepted","phase":1});
    }
    let bytes = kiana_json::stringify(&old);
    std::fs::write(&path, &bytes).unwrap();
    let revise = || {
        portfolio::revise_charter(
            &base,
            a.path(),
            "api",
            0,
            Some("first goal".into()),
            vec![],
            vec![],
        )
    };
    assert_eq!(
        portfolio::project_charter(&base, "api").unwrap()["revision"],
        0
    );
    assert!(revise().unwrap_err().contains("running"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), bytes);
    old["tickets"][2]["state"] = json!("queued");
    std::fs::write(&path, kiana_json::stringify(&old)).unwrap();
    revise().unwrap();
    let current: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(current["version"], 8);
    assert_eq!(current["tickets"], old["tickets"]);
    assert!(revise().is_err());
    let view = portfolio::inspect(&base).unwrap();
    let rows = view["tickets"].as_array().unwrap();
    assert!(rows.iter().all(|row| row["outdated"] == true));
    assert!(portfolio::review_batch(&base, &[(&third, b.path())]).is_err());
    assert!(portfolio::enqueue_after(&base, "app", "fourth", checks, vec![second]).is_err());
    portfolio::cancel(&base, &third).unwrap();
    portfolio::unlink(&base, a.path(), "api").unwrap();
    portfolio::link(&base, b.path(), "app").unwrap();
    let other = tempfile::tempdir().unwrap();
    portfolio::link(&base, other.path(), "api").unwrap();
    assert!(portfolio::project_charter(&base, "api").unwrap()["goal"].is_null());
}

#[tokio::test]
async fn a_local_clarification_keeps_the_original_contract_and_spends_the_question_once() {
    common::run(async {
        use kiana_session::panel_commands::execute_work;

        let state = tempfile::tempdir().unwrap();
        let base = root(state.path(), None);
        let project = open(&base, state.path(), tempfile::tempdir().unwrap()).await;
        let path = project.temp_dir.path();
        std::fs::write(path.join("fixture.txt"), "test item").unwrap();
        commit_fixture(path, "fixture.txt");
        portfolio::link(&base, path, "gallery").unwrap();
        let id = portfolio::enqueue(
            &base,
            "gallery",
            "持续维护相册，第一阶段检查 fixture.txt",
            vec!["file:fixture.txt exists".into()],
        )
        .unwrap();
        project.set_responses(vec![faux_text_response(
            r#"{"action":"escalate","category":"scope","reason":"PRIVATE_PROJECT_QUESTION"}"#,
        )]);
        let session = &project.session;
        assert!(portfolio::take(session, &id).await.is_err());
        session.work_engine().open_pm_home().unwrap();
        let original = session.work_headers().await.unwrap().remove(0);
        let query = format!("decision {id}");
        let rendered = execute_work(session, &query).await.unwrap();
        assert!(rendered.contains("PRIVATE_PROJECT_QUESTION"));
        let (prefix, _) = rendered.split_once(" <答复>").unwrap();
        let answer = format!(
            "{} PRIVATE_PROJECT_ANSWER",
            prefix.split(":work ").last().unwrap()
        );
        assert!(
            execute_work(session, &format!("{query} --reply stale answer"))
                .await
                .is_err()
        );
        assert!(session.work_headers().await.unwrap()[0].runs.is_empty());
        project.set_responses(vec![
            faux_text_response(r#"{"action":"dispatch","steps":["check the fixture"]}"#),
            pm::call("read", json!({"path":"fixture.txt"})),
            faux_text_response("Read the fixture"),
        ]);
        let result = execute_work(session, &answer).await.unwrap();
        assert!(result.contains("accepted"), "{result}");
        assert!(execute_work(session, &answer).await.is_err());
        let headers = session.work_headers().await.unwrap();
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].work_uid, original.work_uid);
        assert_eq!(
            headers[0].control.goal_contract,
            original.control.goal_contract
        );
        assert_eq!(headers[0].runs.len(), 1);
        let published = portfolio::inspect(&base).unwrap();
        assert_eq!(published["tickets"][0]["state"], "accepted");
        assert!(!published.to_string().contains("PRIVATE_PROJECT_"));
        project.cleanup();
    })
    .await;
}

#[tokio::test]
async fn a_personal_fact_cannot_enter_a_project_without_review_of_the_exact_brief() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let base = root(state.path(), None);
        std::fs::create_dir_all(&base).unwrap();
        let temp = tempfile::Builder::new()
            .prefix("personal-workspace")
            .rand_bytes(0)
            .tempdir_in(&base)
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        personal_home::prepare_desk(&base).unwrap();
        let desk = open(&base, state.path(), temp).await;
        let project = tempfile::tempdir().unwrap();
        portfolio::link(&base, project.path(), "gallery").unwrap();
        desk.session
            .set_permission_mode(kiana_policy::PermissionMode::Workspace);
        let command = |s: &'static str| execute_work(&desk.session, s);
        command("personal set 旅行 SECRET_ITINERARY").await.unwrap();
        let task = || {
            pm::call(
                "dispatch_project",
                json!({
                    "project":"gallery","objective":"DRAFT_PRIVATE","deliverable":"private summary","out_of_scope":[],
                    "acceptance_criteria":["file:README.md exists"]
                }),
            )
        };
        // An unavailable account must not redirect the offer to an identically
        // named local project, with or without a matching personal topic.
        for remote in [
            "派给 studio/gallery 核对说明",
            "派给 studio/gallery 检查旅行安排",
        ] {
            pm::ask(&desk, remote, vec![task()]).await;
            assert!(!desk.session.has_private_brief());
            assert_eq!(portfolio::inspect(&base).unwrap()["tickets"], json!([]));
        }
        pm::ask(&desk, "查一下旅行的事", vec![task()]).await;
        assert!(!desk.session.has_private_brief());
        pm::ask(&desk, "旅行前委托 gallery 检查说明", vec![task()]).await;
        let first = desk.session.preview_private_brief().unwrap();
        assert_eq!(first["objective"], "DRAFT_PRIVATE");
        assert_eq!(first["origin"][0]["text"], "旅行前委托 gallery 检查说明");
        assert!(
            first["origin"][0]["source"]
                .as_str()
                .is_some_and(|source| !source.is_empty())
        );
        assert!(first["origin"][0]["atMs"].as_u64().unwrap() > 0);
        assert!(first["origin"][0].get("excerpt").is_none());
        let previous = first["key"].as_str().unwrap();
        assert!(command("brief").await.unwrap().contains(previous));
        assert!(command("brief send incorrect").await.is_err());
        assert!(
            !pm::results(&desk, "dispatch_project")
                .iter()
                .any(|(_, v)| v.contains(previous))
        );
        assert_eq!(portfolio::inspect(&base).unwrap()["tickets"], json!([]));
        command("personal set 旅行 REVISED").await.unwrap();
        assert!(desk.session.resolve_private_brief(previous, true).is_err());
        assert!(!desk.session.has_private_brief());

        pm::ask(&desk, "旅行安排和 gallery", vec![task()]).await;
        let next = desk.session.preview_private_brief().unwrap();
        let key = next["key"].as_str().unwrap();
        assert_ne!(previous, key);
        assert!(desk.session.resolve_private_brief(previous, true).is_err());
        assert_eq!(
            desk.session.resolve_private_brief(key, false).unwrap(),
            None
        );
        assert!(desk.session.resolve_private_brief(key, true).is_err());

        pm::ask(&desk, "旅行安排和 gallery", vec![task()]).await;
        let before = desk.session.preview_private_brief().unwrap();
        pm::ask(&desk, "换个话题", vec![]).await;
        assert!(
            desk.session
                .resolve_private_brief(before["key"].as_str().unwrap(), true)
                .is_err()
        );
        assert_eq!(portfolio::inspect(&base).unwrap()["tickets"], json!([]));
        pm::ask(&desk, "旅行前再让 gallery 检查一次", vec![task()]).await;
        let approved = desk.session.preview_private_brief().unwrap();
        assert_eq!(approved["origin"][0]["text"], "旅行前再让 gallery 检查一次");
        let key = approved["key"].as_str().unwrap();
        let result = execute_work(&desk.session, &format!("brief send {key}"))
            .await
            .unwrap();
        let view = portfolio::inspect(&base).unwrap();
        let tickets = view["tickets"].as_array().unwrap();
        assert_eq!(tickets.len(), 1);
        assert!(result.contains(tickets[0]["id"].as_str().unwrap()));
        assert_eq!(tickets[0]["objective"], "DRAFT_PRIVATE");
        assert_eq!(tickets[0]["origin"][0]["text"], "旅行前再让 gallery 检查一次");
        assert_eq!(tickets[0]["state"], "queued");
        assert!(desk.session.resolve_private_brief(key, true).is_err());
        assert!(desk.session.work_headers().await.unwrap().is_empty());
        assert!(!view.to_string().contains("SECRET_ITINERARY"));
    })
    .await;
}
