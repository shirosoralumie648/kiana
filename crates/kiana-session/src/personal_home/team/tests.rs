use super::*;
use tempfile::{TempDir, tempdir};

fn home() -> TempDir {
    let tmp = tempdir().unwrap();
    super::super::prepare(tmp.path()).unwrap();
    tmp
}

fn task(root: &Path, idx: usize) -> Run {
    let t = templates().remove(idx);
    Run::create(root, &t, t.flows[0].clone(), "任务", "测试".into()).unwrap()
}

#[test]
fn templates_are_installable_and_validation_rejects_bad_graphs() {
    for t in templates() {
        t.validate().unwrap();
    }
    let mut t = templates().remove(0);
    t.flows[0].steps[0].after = vec!["solution".into()];
    assert!(t.validate().is_err());
    t.flows[0].steps[0].after.clear();
    t.flows[0].steps[2].return_to = "journey".into();
    assert!(t.validate().is_err());
    t.flows[0].steps[2].return_to.clear();
    t.roles[1].tools = vec!["*".into()];
    assert!(t.validate().is_err());
    t.roles[1].tools.clear();
    t.roles.remove(1);
    assert!(t.validate().is_err());
}

#[test]
fn joining_parallel_work_and_revising_one_input_preserves_the_other() {
    let tmp = home();
    let root = tmp.path();
    let mut r = task(root, 2);
    assert!(r.ready(0) && r.ready(1) && !r.ready(2));
    r.start(0).unwrap();
    r.start(1).unwrap();
    r.deliver(1, "费用".into(), 1, "draft").unwrap();
    assert!(!r.ready(2));
    r.deliver(0, "行程".into(), 2, "draft").unwrap();
    r.start(2).unwrap();
    r.deliver(2, "整理".into(), 3, "draft").unwrap();
    assert_eq!(r.status(), Status::Waiting);
    r.review(root, "list", false, "考虑雨天", "plan", None)
        .unwrap();
    assert!(r.ready(0) && !r.ready(1) && !r.ready(2));
    assert_eq!(r.stages[1].output().unwrap().content(), "费用");
    assert!(r.stages[0].deliveries[0].superseded && r.stages[2].deliveries[0].superseded);
    r.start(0).unwrap();
    r.deliver(0, "新路线".into(), 2, "draft").unwrap();
    assert_eq!(r.inputs(2, 256).unwrap()[0]["text"], "新路线");
    r.start(2).unwrap();
    r.deliver(2, "新计划".into(), 3, "draft").unwrap();
    r.review(root, "list", true, "", "", Some("周末计划".into()))
        .unwrap();
    assert_eq!(r.status(), Status::Completed);
    let artifact = r.stages[2].output().unwrap();
    assert_eq!(artifact.content(), "周末计划");
    assert_eq!(artifact.text, "新计划");
    assert!(r.cancel(root).is_err());
}

#[test]
fn automatic_rework_is_bounded_and_a_human_can_close_the_last_draft() {
    let tmp = home();
    let mut r = task(tmp.path(), 1);
    assert!(r.flow.steps[2].review);
    r.start(0).unwrap();
    r.deliver(0, "提纲".into(), 1, "draft").unwrap();
    for _ in 0..MAX_ATTEMPTS {
        r.start(1).unwrap();
        r.deliver(1, "稿件".into(), 4, "draft").unwrap();
        r.start(2).unwrap();
        r.deliver(2, "请补正".into(), 2, "revise").unwrap();
    }
    assert_eq!(r.status(), Status::Waiting);
    assert_eq!(r.stages[2].attempt, MAX_ATTEMPTS);
    assert_eq!(r.stages[2].phase, Phase::Review);
    r.review(tmp.path(), "review", true, "", "", Some("最终稿".into()))
        .unwrap();
    assert_eq!(r.status(), Status::Completed);
}

#[test]
fn stale_edits_do_not_change_a_running_team_or_publish_its_library() {
    let tmp = home();
    let root = tmp.path();
    let mut team = templates().remove(0);
    team.roles[0].knowledge.push(Resource {
        name: "背景".into(),
        text: "private-example".into(),
    });
    let id = Board::update(root, Some(0), |b| {
        b.apply(root, Action::SaveTeam { team: team.clone() })
    })
    .unwrap();
    assert!(
        Board::update(root, Some(0), |b| b
            .apply(root, Action::DeleteTeam { team: id.clone() }))
        .is_err()
    );
    Board::update(root, Some(1), |b| {
        b.apply(
            root,
            Action::Start {
                team: id,
                flow: "main".into(),
                goal: "demo".into(),
            },
        )
    })
    .unwrap();
    team.roles[0].name = "新的负责人".into();
    team.roles[0].knowledge.clear();
    Board::update(root, Some(2), |b| b.apply(root, Action::SaveTeam { team })).unwrap();
    let board = Board::read(root).unwrap();
    assert_eq!(board.runs[0].roles[0].name, "产品经理");
    assert!(!board.view().to_string().contains("private-example"));
    assert!(
        !attachment(root, "团队进展")
            .unwrap()
            .contains("private-example")
    );
    assert!(attachment(root, "私事 团队进展").is_none());
    assert!(!board.view().to_string().contains("profile"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(directory(root).join("teams.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o077,
            0
        );
    }
}

#[test]
fn team_status_resolves_the_full_current_name_and_never_an_ambiguous_prefix() {
    let tmp = home();
    let root = tmp.path();
    let (short, long) = Board::update(root, Some(0), |b| {
        let mut start = |id: &str, name: &str| {
            let mut team = templates().remove(0);
            team.id = id.into();
            team.name = name.into();
            let flow = team.flows[0].clone();
            b.apply(root, Action::SaveTeam { team })?;
            b.launch(root, id, flow, "sensitive goal")
        };
        Ok((start("west", "Project")?, start("east", "Project East")?))
    })
    .unwrap();
    let query = |name: &str| attachment(root, &format!("团队进展 {name}")).unwrap();
    let first = query("Project East？");
    assert!(first.contains(&long));
    assert!(!first.contains(&short));
    assert!(!first.contains("sensitive goal"));
    assert!(!query("Project unknown").contains(&short));
    assert!(query(&short).contains(&short));

    Board::update(root, None, |b| {
        b.teams[1].name = "New Name".into();
        b.teams[0].name = "east".into();
        Ok(())
    })
    .unwrap();
    assert!(query("New Name").contains(&long));
    assert!(!query("Project East").contains(&long));
    assert!(query("east").contains("unavailable"));
    assert!(!query("east").contains(&long));
    assert!(!query("east").contains(&short));
}

#[test]
fn a_project_reservation_is_idempotent_and_cancellation_reaches_the_queue() {
    let tmp = home();
    let root = tmp.path();
    let checkout = tempdir().unwrap();
    portfolio::link(root, checkout.path(), "demo").unwrap();
    let mut t = templates().remove(0);
    t.projects.push("demo".into());
    t.roles[0].tools = vec!["read".into()];
    let mut f = t.flows[0].clone();
    f.steps[0].project = "demo".into();
    f.steps[0].checks = vec!["file:hello exists".into()];
    let mut r = Run::create(root, &t, f, "查看 hello", "测试".into()).unwrap();
    r.start(0).unwrap();
    assert_eq!(r.stages[0].phase, Phase::Project);
    let mut replay = r.clone();
    r.advance_project(root, 0).unwrap();
    replay.advance_project(root, 0).unwrap();
    let snap = portfolio::inspect(root).unwrap();
    let tickets = snap["tickets"].as_array().unwrap();
    assert_eq!(tickets.len(), 1);
    assert_eq!(tickets[0]["assignment"]["tools"], json!(["read"]));
    assert_eq!(tickets[0]["id"], r.stages[0].ticket.as_deref().unwrap());
    assert!(!r.ready(1));
    assert!(r.review(root, "scope", true, "", "", None).is_err());
    r.cancel(root).unwrap();
    let brief = r.checkpoint(&r.stages[0].id).unwrap();
    assert!(brief.contains("团队不再安排后续步骤"));
    assert!(!brief.contains("被接走"));
    assert_eq!(
        portfolio::inspect(root).unwrap()["tickets"][0]["state"],
        "cancelled"
    );
    assert!(replay.advance_project(root, 0).is_err());
}

#[test]
fn stopped_claimed_handoff_survives_serialization() {
    let tmp = home();
    let root = tmp.path();
    let checkout = tempdir().unwrap();
    portfolio::link(root, checkout.path(), "demo").unwrap();
    let other = tempdir().unwrap();
    portfolio::link(root, other.path(), "other").unwrap();
    let mut team = templates().remove(0);
    team.projects.extend(["demo".into(), "other".into()]);
    for role in &mut team.roles {
        role.tools = vec!["read".into()];
    }
    let mut flow = team.flows[0].clone();
    flow.steps[0].project = "demo".into();
    flow.steps[0].checks = vec!["file:hello exists".into()];
    flow.steps[1].project = "other".into();
    flow.steps[1].checks = vec!["file:hello exists".into()];
    flow.steps[1].after.clear();
    let mut run = Run::create(root, &team, flow, "查看 hello", "测试".into()).unwrap();
    run.start(0).unwrap();
    run.advance_project(root, 0).unwrap();
    run.start(1).unwrap();
    run.advance_project(root, 1).unwrap();
    let queued_id = run.stages[1].ticket.clone().unwrap();
    let id = run.stages[0].ticket.clone().unwrap();
    portfolio::replay::claim_for_team_test(root, &id).unwrap();
    run.cancel(root).unwrap();
    let ledger = portfolio::inspect(root).unwrap();
    let rows = ledger["tickets"].as_array().unwrap();
    assert_eq!(
        rows.iter().find(|t| t["id"] == id).unwrap()["state"],
        "running"
    );
    assert_eq!(
        rows.iter().find(|t| t["id"] == queued_id).unwrap()["state"],
        "cancelled"
    );
    let bytes = private_json(&run).unwrap();
    let reopened: Run = serde_json::from_slice(&bytes).unwrap();
    let brief = reopened.checkpoint(&reopened.stages[0].id).unwrap();
    assert!(brief.contains("停止时已有 1 张单被接走"));
    assert!(brief.contains(&id));
    assert!(brief.contains("项目 demo"));
    assert!(brief.contains("尚未确认停止"));
    assert!(!brief.contains(&queued_id));
}

#[test]
fn dates_do_not_replay_on_duplicate_ticks_or_team_edits() {
    let tmp = home();
    let root = tmp.path();
    let mut t = templates().remove(0);
    t.flows[0].trigger = Trigger::Daily { at: "00:00".into() };
    let mut b = Board::read(root).unwrap();
    b.apply(root, Action::SaveTeam { team: t.clone() }).unwrap();
    let now = chrono::Local::now();
    assert!(!b.fire(root, now));
    let tomorrow = now + chrono::Duration::days(1);
    assert!(b.fire(root, tomorrow));
    assert!(!b.fire(root, tomorrow));
    t.name.push('甲');
    b.apply(root, Action::SaveTeam { team: t }).unwrap();
    assert!(!b.fire(root, tomorrow));
    assert_eq!(b.runs.len(), 1);
}

#[test]
fn a_mentor_must_confirm_rework_across_an_already_approved_gate() {
    let root = home();
    let mut r = task(root.path(), 1);
    r.flow.steps[1].review = true;
    for i in [0, 1] {
        r.start(i).unwrap();
        r.deliver(i, "正文".into(), 1, "draft").unwrap();
    }
    r.review(root.path(), "draft", true, "", "", None).unwrap();
    r.start(2).unwrap();
    r.deliver(2, "补充引文".into(), 1, "revise").unwrap();
    assert_eq!(r.stages[1].phase, Phase::Done);
    assert_eq!(r.stages[2].phase, Phase::Review);
    assert!(r.review(root.path(), "review", true, "", "", None).is_err());
    r.review(root.path(), "review", false, "批准返工", "draft", None)
        .unwrap();
    assert_eq!(r.stages[1].phase, Phase::Queued);
    assert_eq!(r.stages[0].phase, Phase::Done);
    r.validate_stage(2).unwrap();
}

#[test]
fn preflight_recognizes_only_complete_and_portable_project_checks() {
    let good = [
        "file:你好.md exists",
        "file:docs/file name.md non-empty",
        "file:result.json json-valid",
        "file:result.json json-exact:{\"x\":1}",
        "file:table.csv csv-columns:[\"id\",\"age\"]",
        "file_written:file",
        "tests_passed:cargo test",
    ];
    let bad = [
        "",
        "file:",
        "file:README.md",
        "file:../file exists",
        "file:/absolute exists",
        "file:dir\\..\\file exists",
        "file:answer.json json-exact:{",
        "file:table csv-columns:[]",
        "file_written:",
        "tests_passed: ",
        "tests_passed:x\ny",
        "ok",
        "file:out nonempty",
    ];
    for c in good {
        assert!(crate::acceptance::portable_criterion(c), "{c}");
    }
    for c in bad {
        assert!(!crate::acceptance::portable_criterion(c), "{c}");
    }
}

#[test]
fn automatic_jobs_pause_on_changed_project_and_only_explicit_rearm_rebinds() {
    let tmp = home();
    let root = tmp.path();
    let checkout = tempdir().unwrap();
    portfolio::link(root, checkout.path(), "demo").unwrap();
    let mut t = templates().remove(0);
    t.projects.push("demo".into());
    t.roles[0].tools = vec!["read".into()];
    let f = &mut t.flows[0];
    f.trigger = Trigger::Daily { at: "00:00".into() };
    f.steps[0].project = "demo".into();
    f.steps[0].checks = vec!["file:x exists".into()];
    f.steps[0].review = true;
    let mut b = Board::read(root).unwrap();
    b.apply(root, Action::SaveTeam { team: t.clone() }).unwrap();
    portfolio::revise_charter(
        root,
        checkout.path(),
        "demo",
        0,
        Some("新约定".into()),
        vec![],
        vec![],
    )
    .unwrap();
    let tomorrow = chrono::Local::now() + chrono::Duration::days(1);
    assert!(b.fire(root, tomorrow));
    assert!(b.runs.is_empty());
    assert!(b.trigger_alert("product", "main").is_some());
    t.roles[1].standard = "独立改动".into();
    b.apply(root, Action::SaveTeam { team: t.clone() }).unwrap();
    assert!(b.trigger_alert("product", "main").is_some());
    assert!(!b.fire(root, tomorrow));
    b.apply(
        root,
        Action::Rearm {
            team: "product".into(),
            flow: "main".into(),
        },
    )
    .unwrap();
    assert!(b.trigger_alert("product", "main").is_none());
    assert!(b.fire(root, tomorrow));
    assert_eq!(b.runs.len(), 1);
    assert_eq!(
        b.runs[0].projects["demo"],
        portfolio::team_pin(root, "demo").unwrap()
    );
}

#[test]
fn malformed_recovered_runs_cannot_unblock_their_descendants() {
    let root = home();
    let mut r = task(root.path(), 0);
    r.start(0).unwrap();
    r.deliver(0, "原始".into(), 10, "draft").unwrap();
    r.validate_stage(0).unwrap();
    r.start(1).unwrap();
    r.stages[0].phase = Phase::Queued;
    assert!(r.validate_stage(0).is_err());
    assert!(r.validate_stage(1).is_err());
    r.stages[0].phase = Phase::Done;
    r.stages[0].deliveries[0].ticket = Some(uuid::Uuid::new_v4().to_string());
    assert!(r.validate_stage(0).is_err());
    r.stages[0].deliveries[0].ticket = None;
    r.stages[0].deliveries[0].superseded = true;
    assert!(r.validate_stage(0).is_err());
}

#[cfg(unix)]
#[test]
fn polling_cache_observes_replacements_and_permission_changes() {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;
    let tmp = home();
    let root = tmp.path();
    let mut cache = snapshot::Snapshots::default();
    local_command(root, &["new", "product"]).unwrap();
    let first = cache.read(root).unwrap();
    assert!(std::rc::Rc::ptr_eq(&first, &cache.read(root).unwrap()));
    local_command(root, &["new", "personal"]).unwrap();
    let second = cache.read(root).unwrap();
    assert_eq!(first.teams.len(), 1);
    assert_eq!(second.teams.len(), 2);
    fs::set_permissions(
        directory(root).join("teams.json"),
        Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(cache.read(root).is_err());
}

#[test]
fn a_fresh_local_listing_does_not_create_a_profile_or_touch_the_network() {
    let root = tempdir().unwrap();
    assert!(
        local_command(root.path(), &["list"])
            .unwrap()
            .contains("team new product")
    );
    let value: Value =
        serde_json::from_str(&local_command(root.path(), &["--json"]).unwrap()).unwrap();
    assert_eq!(value["revision"], 0);
    assert_eq!(value["teams"], json!([]));
    assert!(!directory(root.path()).exists());
}

#[test]
fn space_pressure_still_allows_explicit_cleanup_and_cancellation() {
    let tmp = home();
    let root = tmp.path();
    let mut board = Board::read(root).unwrap();
    let team = templates().remove(0);
    let id = board.apply(root, Action::SaveTeam { team }).unwrap();
    let action = Action::Start {
        team: id.clone(),
        flow: "main".into(),
        goal: "test".into(),
    };
    let run = board.apply(root, action.clone()).unwrap();
    board.bytes_on_disk = MAX_FILE - 1024;
    assert!(board.apply(root, action).unwrap_err().contains("接近"));
    board
        .apply(root, Action::Cancel { run: run.clone() })
        .unwrap();
    board.apply(root, Action::DeleteRun { run }).unwrap();
    board.apply(root, Action::DeleteTeam { team: id }).unwrap();
    assert!(board.teams.is_empty() && board.runs.is_empty());
}

fn project_with_two_sources(root: &Path) -> Run {
    let checkout = root.join("checkout");
    std::fs::create_dir_all(&checkout).unwrap();
    portfolio::link(root, &checkout, "demo").unwrap();
    let mut team = templates().remove(2);
    team.projects.push("demo".into());
    let target = 2;
    let owner = team.flows[0].steps[target].role.clone();
    team.roles
        .iter_mut()
        .find(|role| role.id == owner)
        .unwrap()
        .tools = vec!["read".into()];
    let flow = &mut team.flows[0];
    flow.steps[0].name = "相同步骤😀".into();
    flow.steps[1].name = "相同步骤😀".into();
    flow.steps[target].project = "demo".into();
    flow.steps[target].checks = vec!["file:result exists".into()];
    let mut run = Run::create(
        root,
        &team,
        team.flows[0].clone(),
        "核对结果",
        "测试".into(),
    )
    .unwrap();
    for i in [0, 1] {
        run.start(i).unwrap();
        run.deliver(i, format!("上游{i}结果…"), 1, "draft").unwrap();
    }
    run.start(target).unwrap();
    run
}

#[test]
fn project_brief_identifies_same_name_versions_and_literal_ellipsis() {
    let home = home();
    let mut run = project_with_two_sources(home.path());
    run.stages[1].attempt = 2;
    run.stages[1].deliveries[0].attempt = 2;
    let brief = run.objective(2).unwrap();
    let first = &run.stages[0].id;
    let second = &run.stages[1].id;
    assert!(brief.contains(&format!(
        "相同步骤😀（{first}） · 第 1 次交付 · 未截断\n上游0结果…"
    )));
    assert!(brief.contains(&format!(
        "相同步骤😀（{second}） · 第 2 次交付 · 未截断\n上游1结果…"
    )));
    run.stages[0].deliveries[0].text = "生产验证通过".into();
    run.stages[1].deliveries[0].text = "仅限测试环境".into();
    let conflicts = run.objective(2).unwrap();
    assert!(conflicts.contains("生产验证通过") && conflicts.contains("仅限测试环境"));
    assert!(brief.contains("来源可能存在分歧，请分别核对"));
    assert!(brief.contains("截断时须索取对应版本全文"));
}

#[test]
fn project_brief_reserves_metadata_and_reports_real_utf8_truncation() {
    let home = home();
    let mut run = project_with_two_sources(home.path());
    run.flow.steps[2].after.truncate(1);
    run.stages[0].deliveries[0].text = "a".repeat(5000);
    let short = run.objective(2).unwrap();
    let id = run.stages[0].id.clone();
    assert!(short.len() <= 4096);
    let mark = format!("（{id}） · 第 1 次交付 · 已截断\n");
    let visible = short.split_once(&mark).unwrap().1.len();
    assert_eq!(short.len(), 4096);
    // Names are removed before content gets truncated.
    assert!(!short.contains("相同步骤😀"));
    run.stages[0].deliveries[0].text = "a".repeat(visible);
    let exact = run.objective(2).unwrap();
    assert_eq!(exact.len(), 4096);
    assert!(exact.contains(&format!("（{id}） · 第 1 次交付 · 未截断\n")));
    run.stages[0].deliveries[0].text.push('a');
    let over = run.objective(2).unwrap();
    assert_eq!(over.len(), 4096);
    assert!(over.contains(&mark));
    run.stages[0].deliveries[0].text = format!("{}😀", "a".repeat(visible - 4));
    let exact_emoji = run.objective(2).unwrap();
    assert_eq!(exact_emoji.len(), 4096);
    assert!(exact_emoji.ends_with('😀'));
    assert!(exact_emoji.contains("未截断"));
    run.stages[0].deliveries[0].text.push('界');
    let over_emoji = run.objective(2).unwrap();
    assert!(over_emoji.len() <= 4096 && over_emoji.contains(&mark));
    assert!(over_emoji.ends_with('😀'));
    run.stages[0].deliveries[0].text = format!("{}😀仅限测试环境", "测".repeat(2000));
    let unicode = run.objective(2).unwrap();
    assert!(unicode.len() <= 4096 && unicode.contains(&mark));
    assert!(!unicode.contains("仅限测试环境"));
    assert!(unicode.contains("须索取对应版本全文"));
    // Mandatory source metadata cannot silently disappear when the instruction fills the budget.
    run.flow.steps[2].instruction = "x".repeat(4090);
    assert!(run.objective(2).unwrap_err().contains("来源"));
}

#[test]
fn in_flight_legacy_ticket_matches_old_brief_and_new_ticket_uses_new_version() {
    let home = home();
    let root = home.path();
    let run = project_with_two_sources(root);
    let old = run.legacy_objective(2).unwrap();
    let new = run.objective(2).unwrap();
    assert_ne!(old, new);
    let step = &run.flow.steps[2];
    let id = portfolio::enqueue_team(
        root,
        &step.project,
        &old,
        step.checks.clone(),
        vec![],
        run.ticket(2).unwrap(),
    )
    .unwrap();
    // The old serialized state contains no new format/version field.
    let saved = serde_json::to_value(&run).unwrap();
    let mut run: Run = serde_json::from_value(saved).unwrap();
    run.advance_project(root, 2).unwrap();
    assert_eq!(run.stages[2].problem, "待项目接单");
    assert_eq!(
        portfolio::inspect(root).unwrap()["tickets"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(run.stages[2].ticket.as_deref(), Some(id.as_str()));
    // Changed upstream content cannot be accepted against the original old ticket.
    run.stages[0].deliveries[0].text = "更新后的上游".into();
    assert!(run.advance_project(root, 2).is_err());
    assert_ne!(run.objective(2).unwrap(), new);
}

#[test]
fn project_brief_uses_new_delivery_version_after_upstream_rework() {
    let home = home();
    let mut run = project_with_two_sources(home.path());
    let before = run.objective(2).unwrap();
    let source_id = run.stages[0].id.clone();
    assert!(before.contains(&format!("（{source_id}） · 第 1 次交付")));
    run.stages[0].phase = Phase::Queued;
    run.stages[0].started = None;
    run.stages[0].deliveries[0].superseded = true;
    run.start(0).unwrap();
    run.deliver(0, "第二次交付，仅限测试环境".into(), 1, "draft")
        .unwrap();
    let after = run.objective(2).unwrap();
    assert!(after.contains(&format!("（{source_id}） · 第 2 次交付")));
    assert!(after.contains("第二次交付，仅限测试环境"));
    assert!(!after.contains("上游0结果…"));
}

#[test]
fn new_project_ticket_persists_the_source_aware_brief() {
    let home = home();
    let root = home.path();
    let mut run = project_with_two_sources(root);
    let brief = run.objective(2).unwrap();
    run.advance_project(root, 2).unwrap();
    let snap = portfolio::inspect(root).unwrap();
    assert_eq!(snap["tickets"][0]["objective"], brief);
    assert!(
        snap["tickets"][0]["objective"]
            .as_str()
            .unwrap()
            .contains("未截断")
    );
    run.advance_project(root, 2).unwrap();
    assert_eq!(
        portfolio::inspect(root).unwrap()["tickets"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}
