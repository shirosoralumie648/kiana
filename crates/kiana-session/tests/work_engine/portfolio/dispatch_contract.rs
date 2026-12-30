//! The PM is scripted. The tool schema, draft, confirmation, persistent
//! queue and batch review all use the same path as the Work desk.
use super::*;
#[path = "../../common/large_stack.rs"]
mod large_stack;
use serde_json::Value;

async fn desk(state: &Path, base: &Path) -> Harness {
    std::fs::create_dir_all(base).unwrap();
    let temp = tempfile::Builder::new()
        .prefix("personal-workspace")
        .rand_bytes(0)
        .tempdir_in(base)
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    personal_home::prepare_desk(base).unwrap();
    let h = open(base, state, temp).await;
    h.session
        .set_permission_mode(kiana_policy::PermissionMode::Workspace);
    h
}
fn brief(alias: &str) -> Value {
    json!({"project":alias,"objective":format!("Edit only the {alias} project"),
        "deliverable":"patch","out_of_scope":["publish","change other projects"],"sources":["README.md"],
        "acceptance_criteria":["file:README.md exists"]})
}
async fn offer(h: &Harness, user: &str, proposal: Value) {
    h.set_responses(vec![
        pm::call("dispatch_project", proposal),
        faux_text_response("review"),
    ]);
    h.session.prompt_at_desk(user.into()).await.unwrap();
}

#[test]
fn missing_contract_fields_cannot_make_a_card_and_an_ordered_goal_stays_serial() {
    large_stack::run(|| async {
        let state = tempfile::tempdir().unwrap();
        let base = root(state.path(), None);
        let h = desk(state.path(), &base).await;
        let repo = tempfile::tempdir().unwrap();
        portfolio::link(&base, repo.path(), "api").unwrap();
        for field in [
            "deliverable",
            "out_of_scope",
            "acceptance_criteria",
            "objective",
        ] {
            let mut proposal = brief("api");
            proposal.as_object_mut().unwrap().remove(field);
            offer(&h, "请派给 api", proposal).await;
            assert!(!h.session.has_dispatch_card(), "{field}");
            assert!(pm::results(&h, "dispatch_project").last().unwrap().0);
        }
        let task = "api 先迁移数据库，再改依赖它的接口";
        let mut proposal = brief("api");
        proposal["objective"] = json!(task);
        offer(&h, task, proposal).await;
        let card = h.session.dispatch_card().unwrap();
        let snapshot = serde_json::to_value(&card).unwrap();
        assert_eq!(snapshot["origin"][0]["text"], task);
        assert!(
            snapshot["origin"][0]["source"]
                .as_str()
                .is_some_and(|source| !source.is_empty())
        );
        assert!(snapshot["origin"][0]["atMs"].as_u64().unwrap() > 0);
        assert!(snapshot["origin"][0].get("excerpt").is_none());
        assert_eq!(snapshot["delivery"]["shape"], "sequential");
        assert!(
            snapshot["delivery"]["explanation"]
                .as_str()
                .unwrap()
                .contains("一名")
        );
        assert!(snapshot["parallel"].is_null());
        h.session.resolve_dispatch_card(card, true, false).unwrap();
        let board = portfolio::inspect(&base).unwrap();
        let tickets = board["tickets"].as_array().unwrap();
        assert_eq!(tickets.len(), 1);
        assert_eq!(tickets[0]["origin"][0]["text"], task);
        assert_eq!(tickets[0]["deliverySpec"]["outOfScope"][0], "publish");
        assert_eq!(tickets[0]["deliverySpec"]["sources"], json!(["README.md"]));
        h.cleanup();
    });
}

#[test]
fn independent_projects_queue_atomically_and_schedule_in_one_wave() {
    large_stack::run(|| async {
        let state = tempfile::tempdir().unwrap();
        let base = root(state.path(), None);
        let h = desk(state.path(), &base).await;
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        // The machine's temporary directory can itself live inside a checkout.
        for project in [&a, &b] {
            std::fs::create_dir(project.path().join(".git")).unwrap();
        }
        portfolio::link(&base, a.path(), "frontend").unwrap();
        portfolio::link(&base, b.path(), "docs").unwrap();
        let mut plan = brief("frontend");
        plan["shape"] = json!("parallel");
        plan["parallel"] = json!([brief("docs")]);
        offer(&h, "先完成 frontend，再修改 docs", plan.clone()).await;
        assert!(!h.session.has_dispatch_card());
        offer(&h, "分别改 frontend 和 docs 两个独立项目", plan).await;
        let card = h.session.dispatch_card().unwrap();
        assert!(card.waits_for_review());
        let snapshot = serde_json::to_value(&card).unwrap();
        assert!(
            snapshot["delivery"]["explanation"]
                .as_str()
                .unwrap()
                .contains("不重叠")
        );
        assert_eq!(snapshot["parallel"][0]["project"], "docs");
        assert_eq!(portfolio::inspect(&base).unwrap()["tickets"], json!([]));
        let confirmed = h
            .session
            .resolve_dispatch_card(card, true, true)
            .unwrap()
            .unwrap();
        assert!(confirmed.review_key.is_none());
        assert_eq!(confirmed.parallel_ids.len(), 1);
        let jobs = portfolio::review_batch(
            &base,
            &[
                (&confirmed.id, a.path()),
                (&confirmed.parallel_ids[0], b.path()),
            ],
        )
        .unwrap();
        assert_eq!(jobs.len(), 2);
        assert!(
            jobs.iter()
                .all(|j| j.wave == 1 && j.predecessors.is_empty())
        );
        h.cleanup();
    });
}

#[test]
fn existing_tickets_without_a_delivery_block_still_load_and_can_be_reviewed() {
    let state = tempfile::tempdir().unwrap();
    let base = root(state.path(), None);
    let project = tempfile::tempdir().unwrap();
    portfolio::link(&base, project.path(), "legacy").unwrap();
    let id = portfolio::enqueue_after(
        &base,
        "legacy",
        "read fixture",
        vec!["file:foo exists".into()],
        vec![],
    )
    .unwrap();
    let snapshot = portfolio::inspect(&base).unwrap();
    assert!(snapshot["tickets"][0]["delivery"].is_string());
    assert!(snapshot["tickets"][0]["deliverySpec"].is_null());
    let steps = portfolio::review_batch(&base, &[(&id, project.path())]).unwrap();
    assert_eq!(steps.len(), 1);
}

pub(super) async fn check_performance(project: &Harness, run: &str) {
    use kiana_session::panel_commands::execute_work;
    let session = &project.session;
    let export = execute_work(session, "team history export").await.unwrap();
    assert!(!export.contains("PRIVATE_WORKER"));
    assert!(!export.contains(&project.temp_dir.path().to_string_lossy().to_string()));
    let rows: Value = serde_json::from_str(&export).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1, "{export}");
    assert_eq!(rows[0]["runId"], run);
    assert_eq!(rows[0]["passed"], true, "{export}");
    assert!(rows[0]["receipt"].is_string() && rows[0]["model"].is_string());
    let recent = execute_work(session, "team history").await.unwrap();
    assert!(
        recent.contains("1/1") && recent.contains("样本不足"),
        "{recent}"
    );
    assert!(execute_work(session, "team history clear").await.is_err());
    execute_work(session, "team history clear confirm")
        .await
        .unwrap();
    assert_eq!(
        execute_work(session, "team history export").await.unwrap(),
        "[]"
    );
    assert_eq!(
        session.work_headers().await.unwrap()[0]
            .tip_run()
            .unwrap()
            .run_id
            .0,
        run
    );
}
