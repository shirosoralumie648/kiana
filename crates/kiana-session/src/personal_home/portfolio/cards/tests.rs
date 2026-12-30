//! The desktop and browser share these trust and receipt boundaries.
use super::super::origin;
use super::super::queue::{Request, queue_request};
use super::*;
use crate::subagent::follow_up::FollowUpInbox;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn edits_follow_stable_items_through_reorder_and_deletion() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    link(home.path(), project.path(), "photos").unwrap();
    let id = enqueue(
        home.path(),
        "photos",
        "修改数据库",
        vec!["file:a exists".into(), "file:b exists".into()],
    )
    .unwrap();
    let mut card = DispatchCard::existing(home.path(), &id, None).unwrap();
    // Exercise the editable proposal contract without launching a worker.
    card.ticket = None;
    card.draft = Some("fixture".into());
    let objective = card.objective_item.id.clone();
    let first = card.check_items[0].id.clone();
    let second = card.check_items[1].id.clone();
    card.edit_objective(&objective, "先复用现有字段").unwrap();
    card.note_check(&first, "检查迁移文件").unwrap();
    card.move_check(&first, None).unwrap();
    card.edit_check(&second, "file:c exists").unwrap();
    card.delete_check(&first).unwrap();
    assert_eq!(card.check_items[0].id, second);
    assert_eq!(card.opinions[1].item_id, first);
    assert_eq!(card.opinions[2].item_id, second);
    assert_eq!(card.opinions[3].item_id, first);
    assert_eq!(card.opinions[3].after, None);
    assert!(opinions::valid(
        Some(&card.objective_item),
        &card.objective,
        &card.check_items,
        &card.opinions,
        &card.checks
    ));
    assert!(card.delete_check(&second).is_err()); // The final criterion cannot be removed.
    assert!(card.note_check(&second, " ").is_err());
    card.add_check("file:new exists").unwrap();
    assert_eq!(
        card.opinions.last().unwrap().item_id,
        card.check_items.last().unwrap().id
    );
}

#[test]
fn edits_are_written_with_a_version_and_survive_reloading() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(root, "photos", "复用字段", vec!["file:a exists".into()]).unwrap();
    let mut card = DispatchCard::existing(root, &id, None).unwrap();
    card.ticket = None;
    card.draft = Some("fixture".into());
    let item_id = card.objective_item.id.clone();
    card.note_objective(&item_id, "不要创建迁移").unwrap();
    update(root, |state| {
        editing::persist(
            state,
            &BTreeSet::new(),
            &id,
            &card.objective,
            card.objective_item,
            card.check_items,
            card.opinions,
        )
    })
    .unwrap();
    let loaded = projection::snapshot(root).unwrap();
    assert_eq!(loaded.version, opinions::VERSION);
    assert_eq!(loaded.tickets[0].opinions[0].item_id, item_id);
    assert_eq!(loaded.tickets[0].opinions[0].note, "不要创建迁移");
    assert!(
        opinions::append_prompt(String::new(), &loaded.tickets[0].opinions)
            .contains("不要创建迁移")
    );
}

#[test]
fn reorder_without_comments_keeps_identifiers_when_reloaded() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(
        root,
        "photos",
        "复用字段",
        vec!["file:a exists".into(), "file:b exists".into()],
    )
    .unwrap();
    let mut card = DispatchCard::existing(root, &id, None).unwrap();
    card.ticket = None;
    card.draft = Some("fixture".into());
    let first = card.check_items[0].id.clone();
    card.move_check(&first, None).unwrap();
    update(root, |state| {
        // Simulate the enqueue transaction freezing the edited order.
        state.tickets[0].acceptance_criteria = card.checks.clone();
        editing::persist(
            state,
            &BTreeSet::new(),
            &id,
            &card.objective,
            card.objective_item,
            card.check_items,
            card.opinions,
        )
    })
    .unwrap();
    let loaded = projection::snapshot(root).unwrap();
    assert_eq!(loaded.tickets[0].check_items[1].id, first);
    assert!(loaded.tickets[0].opinions.is_empty());
    assert_eq!(loaded.version, opinions::VERSION);
}

#[test]
fn comparison_requires_complete_sources_and_no_work_only_obligations() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "gallery").unwrap();
    let mut view = DeskView {
        scope: projection::desk_scope(root, "gallery"),
        facts: false,
        topic: None,
        review: false,
    };
    let user = "请交给 gallery 核对说明 COMPARE_CARD";
    let mut proposal = plan::Proposal::parse(
        json!({
            "project":"gallery", "objective":"修复相册", "deliverable":"修复补丁",
            "out_of_scope":[], "acceptanceCriteria":["file:README.md exists"]
        }),
        user,
    )
    .unwrap();
    let review = |p: &plan::Proposal, desk: &DeskView| {
        DispatchCard::proposal(root, p, "draft", desk).unwrap()
    };
    assert!(!review(&proposal, &view).allows_comparison());
    proposal
        .origin
        .push(origin::capture(1, "message", user, "修复相册").unwrap());
    assert!(review(&proposal, &view).allows_comparison());
    let mut missing = review(&proposal, &view);
    missing.delivery = None;
    assert!(!missing.allows_comparison());
    let mut excerpt = proposal.clone();
    excerpt
        .origin
        .push(origin::capture(2, "long", &"说明。".repeat(1000), "说明").unwrap());
    assert!(excerpt.origin[1].excerpt.is_some());
    assert!(!review(&excerpt, &view).allows_comparison());
    for rule in ["不要改入口", "protect-file:README.md", "protect-tests:v1"] {
        let mut protected = proposal.clone();
        protected.delivery.out_of_scope.push(rule.into());
        assert!(!review(&protected, &view).allows_comparison());
    }
    let mut manual = proposal.clone();
    manual
        .request
        .acceptance_criteria
        .push("manual_review: 核对截图".into());
    assert!(!review(&manual, &view).allows_comparison());
    let mut edited = review(&proposal, &view);
    let id = edited.check_items[0].id.clone();
    edited.note_check(&id, "不要修改测试").unwrap();
    assert!(!edited.allows_comparison());
    revise_charter(
        root,
        project.path(),
        "gallery",
        0,
        Some("修复相册".into()),
        vec![],
        vec!["protect-file:README.md".into()],
    )
    .unwrap();
    view.scope = projection::desk_scope(root, "gallery");
    assert!(!review(&proposal, &view).allows_comparison());
    assert!(projection::snapshot(root).unwrap().tickets.is_empty());
}

#[test]
fn comparison_distinguishes_user_exclusions_from_manager_guidance() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "gallery").unwrap();
    let view = DeskView {
        scope: projection::desk_scope(root, "gallery"),
        facts: false,
        topic: None,
        review: false,
    };
    let draft = |user: &str, exclusions: &[&str]| {
        let mut proposal = plan::Proposal::parse(
            json!({
                "project":"gallery", "objective":"核对说明", "deliverable":"报告",
                "out_of_scope":exclusions, "acceptanceCriteria":["file:README.md exists"]
            }),
            user,
        )
        .unwrap();
        proposal
            .attach_quote(origin::capture(1, "message", user, "核对说明").unwrap())
            .unwrap();
        proposal
    };
    let eligible = |p: &plan::Proposal| {
        DispatchCard::proposal(root, p, "draft", &view)
            .unwrap()
            .allows_comparison()
    };
    let plain = "请交给 gallery 核对说明";
    assert!(eligible(&draft(plain, &[])));
    let mut guidance = draft(plain, &["不要提交代码"]);
    assert!(eligible(&guidance));
    guidance.delivery.user_exclusions = None;
    assert!(!eligible(&guidance));
    for rule in ["protect-file:README.md", "protect-tests:v1"] {
        assert!(!eligible(&draft(plain, &[rule])));
    }
    for user in ["核对说明，别加无关功能", "核对说明，不要改测试文件"] {
        let mut protected = draft(user, &[]);
        assert!(!eligible(&protected));
        // Even a superficially empty contract cannot drop a quoted restriction.
        protected.delivery.user_exclusions = Some(Vec::new());
        assert!(!eligible(&protected));
    }
    assert!(projection::snapshot(root).unwrap().tickets.is_empty());
}

#[test]
fn desk_recheck_preserves_only_the_same_drafts_item_identities() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "gallery").unwrap();
    let mut view = DeskView {
        scope: projection::desk_scope(root, "gallery"),
        facts: false,
        topic: None,
        review: false,
    };
    let mut proposal = plan::Proposal::parse(
        json!({
            "project": "gallery", "objective": "修复相册", "deliverable": "修复补丁",
            "out_of_scope": [], "acceptanceCriteria": ["file:README.md exists", "file:a exists"]
        }),
        "gallery",
    )
    .unwrap();
    let items = ProposalItems::new(&proposal);
    let mut original =
        DispatchCard::review_proposal(root, &proposal, "draft", &view, &items).unwrap();
    let fresh = DispatchCard::review_proposal(root, &proposal, "draft", &view, &items).unwrap();
    assert_eq!(json!(original), json!(fresh));
    let replacement = DispatchCard::review_proposal(
        root,
        &proposal,
        "new",
        &view,
        &ProposalItems::new(&proposal),
    )
    .unwrap();
    assert_ne!(fresh.objective_item.id, replacement.objective_item.id);
    for (old, new) in fresh.check_items.iter().zip(&replacement.check_items) {
        assert_ne!(old.id, new.id);
    }
    let first = original.check_items[0].id.clone();
    original.move_check(&first, None).unwrap();
    assert_ne!(json!(original), json!(fresh));
    proposal.request.acceptance_criteria.swap(0, 1);
    assert!(DispatchCard::review_proposal(root, &proposal, "draft", &view, &items).is_err());
    proposal.request.acceptance_criteria.swap(0, 1);
    view.review = true;
    assert!(DispatchCard::review_proposal(root, &proposal, "draft", &view, &items).is_err());
    view.review = false;
    unlink(root, project.path(), "gallery").unwrap();
    let other = tempfile::tempdir().unwrap();
    link(root, other.path(), "gallery").unwrap();
    assert!(DispatchCard::review_proposal(root, &proposal, "draft", &view, &items).is_err());
    assert!(projection::snapshot(root).unwrap().tickets.is_empty());
}

#[test]
fn reviewed_proposal_freezes_user_edits_with_the_ticket() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let view = DeskView {
        scope: projection::desk_scope(root, "photos"),
        facts: false,
        topic: None,
        review: false,
    };
    let proposal = plan::Proposal::parse(json!({"project":"photos", "objective":"修改字段", "deliverable":"代码", "out_of_scope":[], "acceptanceCriteria":["file:a exists", "file:b exists"]}), "photos").unwrap();
    let mut card = DispatchCard::proposal(root, &proposal, "draft", &view).unwrap();
    let item = card.objective_item.id.clone();
    let first = card.check_items[0].id.clone();
    card.edit_objective(&item, "先复用现有字段").unwrap();
    card.note_check(&first, "不要创建迁移").unwrap();
    card.move_check(&first, None).unwrap();
    let outcome = card.confirm(root, Some(&view), false).unwrap();
    let loaded = projection::snapshot(root).unwrap();
    let ticket = loaded.tickets.iter().find(|t| t.id == outcome.id).unwrap();
    assert_eq!(ticket.objective, "先复用现有字段");
    assert_eq!(ticket.check_items[1].id, first);
    assert_eq!(ticket.opinions[1].item_id, first);
    assert_ne!(ticket.opinions[0].id, ticket.opinions[1].id);
}

#[test]
fn duplicate_active_ticket_does_not_absorb_unreviewed_opinions() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let view = DeskView {
        scope: projection::desk_scope(root, "photos"),
        facts: false,
        topic: None,
        review: false,
    };
    let proposal = plan::Proposal::parse(json!({"project":"photos", "objective":"修改字段", "deliverable":"代码", "out_of_scope":[], "acceptanceCriteria":["file:a exists"]}), "photos").unwrap();
    let original = DispatchCard::proposal(root, &proposal, "draft", &view)
        .unwrap()
        .confirm(root, Some(&view), false)
        .unwrap();
    let mut duplicate = DispatchCard::proposal(root, &proposal, "draft", &view).unwrap();
    let item = duplicate.objective_item.id.clone();
    duplicate.note_objective(&item, "不要创建迁移").unwrap();
    assert!(duplicate.confirm(root, Some(&view), false).is_err());
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets.len(), 1);
    assert_eq!(state.tickets[0].id, original.id);
    assert!(state.tickets[0].opinions.is_empty());
}

#[test]
fn a_local_hint_never_confers_a_new_binding_or_enters_the_desk() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let project = root.join("local-only-dir");
    fs::create_dir(&project).unwrap();
    link(root, &project, "photos").unwrap();
    let file = directory(root).join("project-paths.json");
    let index = fs::read(&file).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0);
    }
    assert_eq!(
        terminal_location(root, "photos").unwrap(),
        project.canonicalize().unwrap()
    );
    for view in [inspect(root).unwrap(), overview(root, false).unwrap()] {
        assert!(!kiana_json::stringify(&view).contains("local-only-dir"));
    }
    // Older profiles have just the opaque binding. Explicit re-link restores it.
    fs::remove_file(&file).unwrap();
    assert!(terminal_location(root, "photos").is_err());
    link(root, &project, "photos").unwrap();
    assert_eq!(fs::read(&file).unwrap(), index);
    let original = root.join("saved");
    fs::rename(&project, &original).unwrap();
    fs::create_dir(&project).unwrap();
    assert!(terminal_location(root, "photos").is_err());
    fs::remove_dir(&project).unwrap();
    fs::rename(original, &project).unwrap();
    unlink(root, &project, "photos").unwrap();
    assert!(terminal_location(root, "photos").is_err());
    assert!(!fs::read_to_string(file).unwrap().contains("local-only-dir"));
}

#[test]
fn a_rejected_review_key_never_replaces_the_users_contract() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    let card = DispatchCard::existing(root, &id, None).unwrap();
    let original = card.confirm(root, None, true).unwrap().review_key.unwrap();
    let stale = DispatchCard::existing(root, &id, None).unwrap();
    let batch = || review_batch(root, &[(&id, project.path())]).unwrap();
    assert_eq!(batch()[0].review_key, original);
    // Simulate another writer changing the reviewed contract before launch.
    update(root, |state| {
        state.tickets[0].objective = "Check something else".into();
        Ok(())
    })
    .unwrap();
    assert_ne!(batch()[0].review_key, original);
    assert!(stale.confirm(root, None, true).is_err());
    let row = &overview(root, false).unwrap()["tickets"][0];
    assert_eq!(row["activity"]["confirmRequested"], true);
    assert_eq!(row["state"], "queued");
}

#[test]
fn failure_acknowledgement_and_retry_never_rewrite_the_original_verdict() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    for state in [State::Running, State::Failed] {
        update(root, |data| {
            let t = &mut data.tickets[0];
            t.state = state;
            t.updated_at_ms += 1;
            Ok(())
        })
        .unwrap();
    }
    let original = projection::snapshot(root).unwrap().tickets[0].clone();
    let view = || inspect(root).unwrap()["tickets"][0]["activity"].clone();
    let activity = view();
    assert!(activity["startedAtMs"].is_number());
    assert_eq!(
        activity["reports"],
        json!([{"state":"failed","read":false,"atMs":original.updated_at_ms}])
    );
    assert_eq!(view(), activity);
    assert!(acknowledge(root, &id, "accepted").is_err());
    acknowledge(root, &id, "failed").unwrap();
    acknowledge(root, &id, "failed").unwrap();
    assert_eq!(view()["reports"][0]["read"], true);
    let card = DispatchCard::existing(root, &id, Some("Try again")).unwrap();
    let card_json = serde_json::to_value(&card).unwrap();
    assert!(card_json["ticket"].is_null());
    assert_eq!(card_json["parent"], id);
    assert!(
        card_json["objective"]
            .as_str()
            .unwrap()
            .contains("Try again")
    );
    assert_eq!(card_json["origin"][0]["source"], "follow-up");
    assert_eq!(card_json["origin"][0]["text"], "Try again");
    assert!(card_json["origin"][0]["atMs"].as_u64().unwrap() > 0);
    assert!(card_json["origin"][0].get("excerpt").is_none());
    assert_eq!(projection::snapshot(root).unwrap().tickets.len(), 1);
    let retry = card.confirm(root, None, false).unwrap();
    assert_ne!(retry.id, id);
    assert!(retry.review_key.is_some());
    assert!(retry.parallel_ids.is_empty());
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets.len(), 2);
    assert_eq!(state.tickets[0], original);
    let ticket = &state.tickets[1];
    assert_eq!(ticket.state, State::Queued);
    assert_eq!(ticket.acceptance_criteria, original.acceptance_criteria);
    assert_eq!(ticket.origin[0].text, "Try again");
    assert_eq!(state.activity[&retry.id].parent.as_ref(), Some(&id));
    let activity = view();
    assert_eq!(
        activity["reports"],
        json!([{"state":"failed","read":true,"atMs":original.updated_at_ms}])
    );
    assert!(activity.get("confirmRequested").is_none());
}

#[test]
fn completed_rework_preserves_each_original_until_confirmation() {
    for status in [State::Accepted, State::NeedsReview, State::Failed] {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = home.path();
        link(root, project.path(), "photos").unwrap();
        let id = enqueue(
            root,
            "photos",
            "Check",
            vec!["file:index.txt exists".into()],
        )
        .unwrap();
        if status == State::Accepted {
            // An accepted ticket must have a recorded accepted run. A failed
            // write must not persist an unsupported verdict.
            let before = projection::snapshot(root).unwrap().tickets;
            assert!(
                update(root, |state| {
                    state.tickets[0].state = State::Accepted;
                    Ok(())
                })
                .is_err()
            );
            assert_eq!(projection::snapshot(root).unwrap().tickets, before);
        }
        update(root, |state| {
            state.tickets[0].state = status;
            if status == State::Accepted {
                state.tickets[0].receipt = Some(Receipt {
                    work_id: 1,
                    work_uid: "work-uid".into(),
                    run_id: Some("run-1".into()),
                    lifecycle: "accepted".into(),
                    evidence: 0,
                    phase: None,
                    progress: None,
                });
            }
            state.tickets[0].device = Some(DeviceScope {
                write: false,
                execute: false,
                network: false,
            });
            Ok(())
        })
        .unwrap();
        let original = projection::snapshot(root).unwrap().tickets[0].clone();
        let discarded = DispatchCard::existing(root, &id, Some("Try again")).unwrap();
        drop(discarded);
        assert_eq!(
            projection::snapshot(root).unwrap().tickets,
            vec![original.clone()]
        );
        let card = DispatchCard::existing(root, &id, Some("Try again")).unwrap();
        let duplicate = DispatchCard::existing(root, &id, Some("Try again")).unwrap();
        let retry = card.confirm(root, None, false).unwrap();
        assert!(duplicate.confirm(root, None, false).is_err());
        let state = projection::snapshot(root).unwrap();
        assert_eq!(state.tickets.len(), 2);
        assert_eq!(state.tickets[0], original);
        assert_eq!(state.tickets[1].device, original.device);
        assert_eq!(state.activity[&retry.id].parent.as_ref(), Some(&id));
    }
}

#[test]
fn change_summary_counts_only_builtin_successes_without_private_arguments() {
    let evidence = |tool, host, status| {
        serde_json::from_value(json!({
            "seq":1,"tool":tool,"hostBuiltin":host,"status":status,"arguments":{"path":"private"},
            "argsSha256":"a","outputSha256":"b"
        }))
        .unwrap()
    };
    let summary = activity::Operations::from_evidence(&[
        evidence("write", true, "succeeded"),
        evidence("edit", false, "succeeded"),
        evidence("bash", true, "failed"),
        evidence("bash", true, "succeeded"),
    ]);
    assert_eq!(
        json!(summary),
        json!({"writes":1,"edits":0,"commands":1,"failed":1})
    );
    assert!(summary.valid(4));
    assert!(!summary.valid(2));
}

#[test]
fn budget_preview_distinguishes_the_work_pool_from_the_first_assignment() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    link(home.path(), project.path(), "photos").unwrap();
    let id = enqueue(
        home.path(),
        "photos",
        "修改字段",
        vec!["file:a exists".into()],
    )
    .unwrap();
    let mut card = DispatchCard::existing(home.path(), &id, None).unwrap();
    let direct = card.budget_summary("auto", 16_000, "无额外限制");
    assert!(direct.contains("直接派给助手，上限 16000 token"));
    assert!(direct.contains("工单总上限 16000 token · 10 轮"));
    assert!(direct.contains("会话共享限制 · 无额外限制"));
    let forced = card.budget_summary("project", 20_000, "7000 token");
    assert!(forced.contains("规划和执行共享 20000 token"));
    assert!(forced.contains("工单总上限 20000 token"));
    assert!(forced.contains("会话共享限制 · 7000 token"));

    // The quoted request influences the delegation but not the Work pool.
    let follow = DispatchCard::existing(home.path(), &id, Some("改成多阶段交付")).unwrap();
    let preview = follow.budget_summary("auto", 16_000, "无额外限制");
    assert!(preview.contains("规划和执行共享 16000 token"));
    assert!(preview.contains("工单总上限 16000 token"));

    card.ticket = None;
    card.draft = Some("fixture".into());
    card.add_check("file:b exists").unwrap();
    card.add_check("file:c exists").unwrap();
    let auto = card.budget_summary("auto", 16_000, "无额外限制");
    assert!(auto.contains("规划和执行共享 16000 token"));
    assert!(auto.contains("工单总上限 64000 token · 40 轮"));
    assert!(
        card.budget_summary("direct", 16_000, "无额外限制")
            .contains("直接派给助手，上限 64000 token")
    );
}

#[test]
fn queued_follow_up_appends_only_the_new_quote_and_rejects_a_stale_card() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    let original = projection::snapshot(root).unwrap().tickets[0].clone();
    let card = DispatchCard::existing(root, &id, Some("同时检查 README")).unwrap();
    let stale = DispatchCard::existing(root, &id, Some("顺便跑测试")).unwrap();
    let confirmed = card.confirm(root, None, false).unwrap();
    assert_eq!(confirmed.id, id);
    assert!(confirmed.review_key.is_some());
    assert!(confirmed.parallel_ids.is_empty());
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets.len(), 1);
    let ticket = &state.tickets[0];
    assert_eq!(ticket.state, State::Queued);
    assert_eq!(ticket.objective, original.objective);
    assert_eq!(ticket.acceptance_criteria, original.acceptance_criteria);
    assert_eq!(ticket.created_at_ms, original.created_at_ms);
    assert_eq!(ticket.origin.len(), 1);
    assert_eq!(ticket.origin[0].source, "follow-up");
    assert_eq!(ticket.origin[0].text, "同时检查 README");
    assert!(ticket.origin[0].at_ms > 0);
    assert!(stale.confirm(root, None, false).is_err());
    assert_eq!(
        projection::snapshot(root).unwrap().tickets[0].origin.len(),
        1
    );
}

#[test]
fn running_follow_up_appends_only_and_does_not_launch() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    update(root, |state| {
        let ticket = &mut state.tickets[0];
        ticket.state = State::Running;
        ticket.updated_at_ms += 1;
        Ok(())
    })
    .unwrap();
    let before = projection::snapshot(root).unwrap().tickets[0].clone();
    let card = DispatchCard::existing(root, &id, Some("继续处理边界情况")).unwrap();
    assert_eq!(
        card.budget_summary("auto", 16_000, "无额外限制"),
        "只追加要求，沿用执行中的预算，不增加额度。"
    );
    let confirmed = card.confirm(root, None, true).unwrap();
    assert_eq!(confirmed.id, id);
    assert!(confirmed.review_key.is_none());
    assert!(confirmed.parallel_ids.is_empty());
    assert_eq!(confirmed.follow_up_origin_len, Some(1));
    assert!(!confirmed.follow_up_duplicate);
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets.len(), 1);
    let ticket = &state.tickets[0];
    assert_eq!(ticket.state, State::Running);
    assert_eq!(ticket.objective, before.objective);
    assert_eq!(ticket.origin.len(), 1);
    assert_eq!(ticket.origin[0].source, "follow-up");
    assert_eq!(ticket.origin[0].text, "继续处理边界情况");
    assert!(ticket.updated_at_ms >= before.updated_at_ms);
    let row = &inspect(root).unwrap()["tickets"][0];
    assert!(row["activity"].get("confirmRequested").is_none());
}

#[tokio::test]
async fn running_follow_up_reaches_running_worker() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    update(root, |state| {
        let ticket = &mut state.tickets[0];
        ticket.state = State::Running;
        ticket.updated_at_ms += 1;
        Ok(())
    })
    .unwrap();
    let seen = projection::snapshot(root).unwrap().tickets[0].origin.len();
    let wake = Arc::new(tokio::sync::Notify::new());
    let woken = Arc::clone(&wake);
    let inbox = Arc::new(FollowUpInbox::new().with_ack(move |_| woken.notify_one()));
    let watcher = super::super::follow_up::watch(
        root.to_path_buf(),
        id.clone(),
        seen,
        Arc::clone(&inbox),
        None,
    );
    let confirmed = DispatchCard::existing(root, &id, Some("继续处理边界情况"))
        .unwrap()
        .confirm(root, None, true)
        .unwrap();
    assert_eq!(confirmed.follow_up_origin_len, Some(1));
    assert!(!confirmed.follow_up_duplicate);
    let messages = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let messages = inbox.drain();
            if !messages.is_empty() {
                break messages;
            }
            wake.notified().await;
        }
    })
    .await
    .expect("follow-up never reached the running worker");
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("用户追加要求"));
    assert!(messages[0].contains("继续处理边界情况"));
    assert!(inbox.drain().is_empty());
    watcher.stop().await;
}

#[test]
fn follow_up_dedupes_the_same_text_across_timestamps() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    let quote = |at_ms: u64, text: &str| Quote {
        at_ms,
        source: "follow-up".into(),
        text: text.into(),
        excerpt: None,
    };
    // Queued：时间戳不同的同一句话不重复添加。
    assert!(matches!(
        update(root, |state| apply_follow_up(
            state,
            0,
            quote(1, "排队时追加要求")
        ))
        .unwrap(),
        FollowUp::Appended
    ));
    assert!(matches!(
        update(root, |state| apply_follow_up(
            state,
            0,
            quote(2, "排队时追加要求")
        ))
        .unwrap(),
        FollowUp::Appended
    ));
    assert_eq!(
        projection::snapshot(root).unwrap().tickets[0].origin.len(),
        1
    );
    // Running：返回 duplicate 而不是再加一条。
    update(root, |state| {
        state.tickets[0].state = State::Running;
        Ok(())
    })
    .unwrap();
    match update(root, |state| {
        apply_follow_up(state, 0, quote(3, "运行中追加要求"))
    })
    .unwrap()
    {
        FollowUp::Running {
            origin_len,
            duplicate,
        } => {
            assert_eq!(origin_len, 2);
            assert!(!duplicate);
        }
        FollowUp::Appended => panic!("running follow-up must report the running branch"),
    }
    match update(root, |state| {
        apply_follow_up(state, 0, quote(4, "运行中追加要求"))
    })
    .unwrap()
    {
        FollowUp::Running {
            origin_len,
            duplicate,
        } => {
            assert_eq!(origin_len, 2);
            assert!(duplicate);
        }
        FollowUp::Appended => panic!("running follow-up must report the running branch"),
    }
    assert_eq!(
        projection::snapshot(root).unwrap().tickets[0].origin.len(),
        2
    );
    // 旧卡在工单结束后不能把结果重新排队。
    update(root, |state| {
        state.tickets[0].state = State::NeedsReview;
        Ok(())
    })
    .unwrap();
    assert!(
        update(root, |state| apply_follow_up(
            state,
            0,
            quote(5, "运行中追加要求")
        ))
        .is_err()
    );
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets[0].state, State::NeedsReview);
    assert_eq!(state.tickets[0].origin.len(), 2);
}

#[test]
fn cancelled_follow_up_is_rejected() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let id = enqueue(
        root,
        "photos",
        "Check",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    cancel(root, &id).unwrap();
    let error = DispatchCard::existing(root, &id, Some("再试一次"))
        .err()
        .unwrap();
    assert!(error.contains("取消"), "{error}");
    assert!(
        projection::snapshot(root).unwrap().tickets[0]
            .origin
            .is_empty()
    );
}

#[test]
fn queued_handoffs_store_origin_quotes_and_reject_invalid_ones() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "photos").unwrap();
    let request = |origin: Vec<Quote>| Request {
        delivery: None,
        device: None,
        alias: "photos",
        objective: "Check",
        checks: vec!["file:index.txt exists".into()],
        incoming: None,
        after: vec![],
        view: None,
        team: None,
        origin,
    };
    let quote = Quote {
        at_ms: 123,
        source: "entry-1".into(),
        text: "把标题改成蓝色".into(),
        excerpt: None,
    };
    let id = queue_request(root, request(vec![quote.clone()])).unwrap();
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.version, origin::VERSION);
    assert_eq!(state.tickets[0].origin, vec![quote.clone()]);

    let same = queue_request(root, request(vec![quote.clone()])).unwrap();
    assert_eq!(same, id);
    assert_eq!(projection::snapshot(root).unwrap().tickets.len(), 1);
    let extra = Quote {
        at_ms: 456,
        source: "entry-2".into(),
        text: "同时把宽度设为 10".into(),
        excerpt: None,
    };
    let same = queue_request(root, request(vec![quote.clone(), extra.clone()])).unwrap();
    assert_eq!(same, id);
    let state = projection::snapshot(root).unwrap();
    assert_eq!(state.tickets.len(), 1);
    assert_eq!(state.tickets[0].origin, vec![quote, extra]);

    let path = crate::personal_home::directory(root).join("portfolio.json");
    let before = fs::read(&path).unwrap();
    let invalid = Quote {
        at_ms: 1,
        source: "".into(),
        text: "x".into(),
        excerpt: None,
    };
    assert!(queue_request(root, request(vec![invalid])).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn origin_quotes_keep_time_source_redaction_and_verbatim_excerpts() {
    let timestamp = "2026-12-26T08:30:00+08:00";
    let at = origin::message_time(timestamp);
    assert_eq!(
        at,
        u64::try_from(
            chrono::DateTime::parse_from_rfc3339(timestamp)
                .unwrap()
                .timestamp_millis()
        )
        .unwrap()
    );
    assert_eq!(origin::message_time("not a timestamp"), 0);

    let quote = origin::capture(
        at,
        "entry-1",
        "  请修好登录，token=sk-xyz123，然后跑测试  ",
        "修复登录",
    )
    .unwrap();
    assert_eq!(quote.at_ms, at);
    assert_eq!(quote.source, "entry-1");
    assert_eq!(quote.excerpt, None);
    assert!(quote.text.starts_with("请修好登录"));
    assert!(quote.text.ends_with("然后跑测试"));
    assert!(quote.text.contains("[redacted]"));
    assert!(!quote.text.contains("sk-xyz123"));
    assert_eq!(quote.text, quote.text.trim());

    assert!(origin::capture(at, "entry-1", " \n\t ", "task").is_none());
    assert!(origin::capture(at, "", "hello", "task").is_none());
    assert!(origin::capture(at, "bad\nsource", "hello", "task").is_none());

    let filler = "这是一段与任务无关的说明文字。".repeat(300);
    let target = "manifest.json 的 ready 字段必须为 true。";
    let long = format!("{filler}{target}{filler}");
    let selected = origin::capture(
        at,
        "entry-2",
        &long,
        "生成 manifest.json，ready 必须为 true",
    )
    .unwrap();
    let before = filler.chars().count();
    let target_chars = target.chars().count();
    let expected = format!(
        "截取第 {}–{} 个字符（原文共 {} 个字符）",
        before + 1,
        before + target_chars,
        before * 2 + target_chars
    );
    assert_eq!(selected.text, target);
    assert_eq!(selected.excerpt.as_deref(), Some(expected.as_str()));
    assert!(long.contains(&selected.text));
    assert!(selected.text.len() <= 4096);

    let plain = "甲".repeat(5000);
    let fallback = origin::capture(at, "entry-3", &plain, "zzz").unwrap();
    assert_eq!(fallback.text, "甲".repeat(1365));
    assert_eq!(
        fallback.excerpt.as_deref(),
        Some("截取第 1–1365 个字符（原文共 5000 个字符）")
    );
}

#[test]
fn execution_prompt_appends_verbatim_quotes_with_conflict_rule() {
    assert_eq!(origin::append_prompt("任务".into(), &[]), "任务");
    let quote = Quote {
        at_ms: 0,
        source: "entry-1".into(),
        text: "原文内容".into(),
        excerpt: Some("截取第 1–4 个字符（原文共 8 个字符）".into()),
    };
    let prompt = origin::append_prompt("任务书".into(), &[quote]);
    assert!(prompt.starts_with("任务书\n\n用户原话"));
    assert!(prompt.contains("以原话为准"));
    assert!(prompt.contains("在结果中指出"));
    assert!(prompt.contains("时间：时间未知"));
    assert!(prompt.contains("出处：entry-1"));
    assert!(prompt.contains("截取第 1–4 个字符（原文共 8 个字符）"));
    assert!(prompt.ends_with("\n原文内容"));
    let timed = origin::append_prompt(
        "任务书".into(),
        &[Quote {
            at_ms: 1,
            source: "s".into(),
            text: "x".into(),
            excerpt: None,
        }],
    );
    assert!(timed.contains("时间："));
    assert!(!timed.contains("时间未知"));
}
