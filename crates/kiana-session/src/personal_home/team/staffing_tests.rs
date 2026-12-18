use super::staffing_prompt::Planner;
use super::*;

fn package(owner: &str, output: &str) -> Package {
    Package {
        owner: owner.to_owned(),
        output: output.to_owned(),
        brief: String::new(),
        check: format!("核对{output}"),
    }
}

fn charter() -> FlatTeam {
    FlatTeam {
        name: "发布小组".into(),
        goal: "完成发布计划".into(),
        lead: "编辑".into(),
        packages: vec![package("审核", "依赖表"), package("编辑", "公告")],
    }
}

fn desk() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    super::super::prepare(tmp.path()).unwrap();
    tmp
}

#[test]
fn one_person_needs_no_join_and_multiple_outputs_use_one_contributing_lead() {
    let mut plan = charter();
    let team = plan.definition().unwrap();
    let f = &team.flows[0];
    assert_eq!(team.roles.len(), 2);
    assert!(team.projects.is_empty());
    assert!(
        team.roles
            .iter()
            .all(|r| r.tools.is_empty() && r.knowledge.is_empty() && r.mentor.is_empty())
    );
    assert_eq!(f.trigger, Trigger::Manual);
    let [first, second, join] = f.steps.as_slice() else {
        panic!()
    };
    assert!(first.after.is_empty() && second.after.is_empty());
    assert!(first.instruction.contains("核对依赖表"));
    assert!(!first.review && !second.review && join.review);
    assert_eq!(join.after, [first.id.clone(), second.id.clone()]);
    assert_eq!(team.role(&join.role).unwrap().name, "编辑");
    assert!(team.check_staffing_target("main", &join.id).is_err());
    plan.packages.remove(0);
    let solo = plan.definition().unwrap();
    assert_eq!(solo.flows[0].steps.len(), 1);
    assert!(solo.flows[0].steps[0].review);
}

#[test]
fn flat_roles_need_distinct_outputs_bounded_scope_and_a_real_owner() {
    let mut plan = charter();
    plan.lead = "中间经理".into();
    assert!(plan.definition().is_err());
    for bad in [
        package("审核", "审阅"),
        package("调研", "公告"),
        package("PM", "访谈"),
        package(" 编辑", "调研"),
        package("Ａ\nＢ", "文字"),
    ] {
        let mut p = charter();
        p.packages.push(bad);
        assert!(p.definition().is_err());
    }
    let mut p = charter();
    p.packages[0].check = " ".into();
    assert!(p.definition().is_err());
    let mut p = charter();
    for n in 1..=5 {
        p.packages
            .push(package(&format!("作者{n}"), &format!("部分{n}")));
        assert_eq!(p.definition().is_ok(), n < 5);
    }
    p.packages.clear();
    assert!(p.definition().is_err());
    assert!(
        serde_json::from_value::<Action>(json!({
            "action":"create_flat","plan":{"name":"A","goal":"B","lead":"C",
            "packages":[{"owner":"C","output":"D","check":"E","tools":["write"]}]}
        }))
        .is_err()
    );
}

#[test]
fn peer_expansion_preserves_owner_inputs_review_and_all_other_flows() {
    let mut team = templates().remove(0);
    let mut extra = team.flows[0].clone();
    extra.name = "别的流程".into();
    extra.id = "other".into();
    team.flows.push(extra);
    team.flows[0].steps[1].review = true;
    let initial = &team.flows[0].steps;
    let target = &initial[1];
    let existing = &team.roles[2];
    let first = team
        .with_peers("main", &target.id, &[package(&existing.name, "技术约束")])
        .unwrap();
    assert_eq!(first.roles, team.roles);
    let peer = &first.flows[0].steps[1];
    assert_eq!(peer.after, target.after);
    assert!(
        first
            .with_peers("main", &peer.id, &[package("二级", "拆分")])
            .is_err()
    );
    assert!(
        first
            .with_peers("main", &target.id, &[package(&existing.name, "其他")])
            .is_err()
    );
    let widened = first
        .with_peers("main", &target.id, &[package("专家", "新的约束")])
        .unwrap();
    assert_eq!(widened.flows[1], team.flows[1]);
    assert_eq!(widened.roles.len(), team.roles.len() + 1);
    let steps = &widened.flows[0].steps;
    assert_eq!(steps[0], initial[0]);
    assert_eq!(steps[1], *peer);
    assert_eq!(steps[2].after, target.after);
    let mut expected = target.clone();
    expected
        .after
        .extend([peer.id.clone(), steps[2].id.clone()]);
    assert_eq!(steps[3], expected);
    assert_eq!(&steps[4..], &initial[2..]);
    assert!(!widened.flows[0].gets_reference(&steps[3]));
    let mut changed = widened.clone();
    changed.flows[0].steps[1].after.clear();
    assert!(changed.check_staffing_target("main", &target.id).is_err());
}

#[test]
fn a_sub_pm_sees_only_the_package_and_cannot_move_review_or_assign_a_project() {
    let mut team = templates().remove(0);
    team.projects.push("private-site".into());
    team.roles[1].knowledge.push(Resource {
        name: "hidden".into(),
        text: "MEMBER_SECRET".into(),
    });
    team.roles[1].tools.push("read".into());
    team.flows[0].steps[2].instruction = "OTHER_STEP".into();
    let target = team.flows[0].steps[0].id.clone();
    let context = team
        .package_context("main", &target, &BTreeMap::new())
        .unwrap()
        .to_string();
    for private in [
        "MEMBER_SECRET",
        "hidden",
        "private-site",
        "OTHER_STEP",
        "tools",
    ] {
        assert!(!context.contains(private));
    }
    let assigned = team
        .with_peers("main", &target, &[package("新角色", "新输入")])
        .unwrap();
    let flow = &assigned.flows[0];
    assert!(flow.gets_reference(&flow.steps[0]) && flow.gets_reference(&flow.steps[1]));
    assert!(!flow.gets_reference(&flow.steps[2]));
    assert!(assigned.roles.last().unwrap().tools.is_empty());
    assert_eq!(assigned.projects, team.projects);
    assert_eq!(assigned.roles[1], team.roles[1]);
    assert!(
        team.with_peers("main", &target, &[package(&team.roles[0].name, "不能兼职")])
            .is_err()
    );
    assert!(
        team.with_peers(
            "main",
            &target,
            &[package("补充", &team.flows[0].steps[2].name)]
        )
        .is_err()
    );
    team.flows[0].trigger = Trigger::Daily { at: "14:00".into() };
    assert!(team.check_staffing_target("main", &target).is_err());
    team.flows[0].trigger = Trigger::Manual;
    team.flows[0].steps[1].project = "private-site".into();
    assert!(team.check_staffing_target("main", &target).is_err());
}

#[test]
fn typed_planning_rejects_wrong_authority_and_can_ask_for_clarification() {
    let other = || Planner::Sub {
        team: templates().remove(0),
        flow: "main".into(),
        step: "scope".into(),
    };
    let body = json!({"reply":"确认后再运行","plan":charter()});
    let change = json!({"reply":"建议增加同级输入","packages":[package("专家","设计约束")]});
    assert!(Planner::Master.interpret(&change.to_string()).is_err());
    assert!(other().interpret(&body.to_string()).is_err());
    assert!(other().interpret(&change.to_string()).is_ok());
    for key in [
        "tools", "command", "role", "after", "review", "project", "trigger",
    ] {
        let mut malformed = change.clone();
        malformed["packages"][0][key] = json!("arbitrary");
        assert!(other().interpret(&malformed.to_string()).is_err());
    }
    let (_, empty) = other().interpret(r#"{"reply":"请明确输入"}"#).unwrap();
    assert!(empty.is_none());
    let (_, team) = Planner::Master.interpret(&body.to_string()).unwrap();
    assert_eq!(team.unwrap().roles.len(), 2);
}

#[test]
fn only_scoped_turns_upgrade_the_board_and_cannot_launch_on_adoption() {
    let tmp = desk();
    let root = tmp.path();
    let apply = |command| Board::update(root, None, |b| b.apply(root, command));
    let team = apply(Action::CreateFlat { plan: charter() }).unwrap();
    let board = Board::read(root).unwrap();
    assert_eq!(json!(board)["version"], 1);
    let plan = board.team(&team).unwrap();
    let scope = PlanningScope::Package {
        flow: "main".into(),
        step: plan.flows[0].steps[0].id.clone(),
    };
    let input = || Action::Staff {
        team: team.clone(),
        scope: scope.clone(),
        input: "查证来源".into(),
    };
    let turn = apply(input()).unwrap();
    let current = Board::read(root).unwrap();
    assert_eq!(json!(current)["version"], 2);
    assert!(current.requires_model(&input()).unwrap());
    let mut damaged = json!(&current);
    let path = directory(root).join("teams.json");
    let saved = std::fs::read(&path).unwrap();
    for version in [1, 3] {
        damaged["version"] = json!(version);
        std::fs::write(&path, private_json(&damaged).unwrap()).unwrap();
        assert!(Board::read(root).is_err());
    }
    std::fs::write(&path, saved).unwrap();
    assert!(
        current
            .chat(&current.turns[0])
            .unwrap()
            .instructions()
            .contains("pmp-work-packages")
    );
    let changes = plan
        .with_peers(
            "main",
            &plan.flows[0].steps[0].id,
            &[package("来源", "引用")],
        )
        .unwrap();
    Board::update(root, None, |b| {
        b.turns[0].answer = "建议增加引用".into();
        b.turns[0].state = TurnState::Done;
        b.turns[0].proposal = Some(changes.clone());
        Ok(())
    })
    .unwrap();
    let apply_plan = |flow: &str| Action::ApplyProposal {
        turn: turn.clone(),
        goal: String::new(),
        flow: flow.into(),
    };
    let view = Board::read(root).unwrap().view();
    let preview = view["turns"][0]["staffingPreview"].to_string();
    assert!(preview.contains("引用") && !preview.contains("合并交付"));
    assert!(apply(apply_plan("main")).is_err());
    assert!(Board::read(root).unwrap().runs.is_empty());
    apply(apply_plan("")).unwrap();
    assert!(apply(apply_plan("")).is_err());
    let saved = Board::read(root).unwrap();
    assert_eq!(saved.team(&team).unwrap(), &changes);
    assert!(saved.runs.is_empty());
    apply(Action::DeleteTurn { turn }).unwrap();
    assert_eq!(json!(Board::read(root).unwrap())["version"], 2);
}

#[test]
fn duties_are_pinned_ranked_scoped_and_free_of_private_message_content() {
    let tmp = desk();
    let root = tmp.path();
    let team = charter().definition().unwrap();
    let mut board = Board::read(root).unwrap();
    board.teams.push(team.clone());
    let mut launch = || {
        board
            .launch(root, &team.id, team.flows[0].clone(), "GOAL_NEVER_ATTACH")
            .unwrap()
    };
    let a = launch();
    let b = launch();
    let duties = board.responsibilities(&team.name).unwrap();
    assert_eq!(duties.len(), 6);
    assert_eq!(duties[0].parallel, 2);
    assert_eq!(duties[0].downstream, 1);
    assert_eq!(duties.last().unwrap().waiting_on, ["依赖表", "公告"]);
    board.teams[0].roles[0].name = "改名".into();
    board.run_mut(&b).unwrap().pause(true).unwrap();
    let r = board.run_mut(&a).unwrap();
    r.start(0).unwrap();
    r.failed(0, "PRIVATE_ERROR");
    r.start(1).unwrap();
    r.deliver(1, "PRIVATE_DELIVERY".into(), 3, "draft").unwrap();
    let snapshot = Board::duty_context(board.status_runs(&a).unwrap()).to_string();
    assert!(
        !snapshot.contains("PRIVATE_") && !snapshot.contains("GOAL_") && !snapshot.contains(&b)
    );
    let summary = board.brief("").unwrap();
    assert!(summary.contains("核对失败原因") && summary.contains("已暂停"));
    assert!(
        !summary.contains("改名") && !summary.contains("同时在手") && !summary.contains("PRIVATE_")
    );
    let duties = board.responsibilities(&a).unwrap();
    assert_eq!(duties[0].owner, "审核");
    assert_eq!(duties[1].waiting_on, ["依赖表"]);
    assert_eq!(duties[1].next, "等前置交付");
    let scoped = board.brief(&a).unwrap();
    assert!(!scoped.contains(&b));
    for row in duties {
        assert!(scoped.contains(&format!("kiana work team brief {a} {}", row.step)));
    }
    assert!(board.brief("发布").is_err());
    board.run_mut(&a).unwrap().cancel(root).unwrap();
    assert!(board.responsibilities(&a).unwrap().is_empty());
}

#[test]
fn commands_allow_offline_creation_and_reject_bad_leads_or_malformed_skills() {
    let tmp = desk();
    let cmd = |parts: &[&str]| local_command(tmp.path(), parts);
    assert!(cmd(&["skills"]).unwrap().contains("pmp-flow-control"));
    assert!(
        cmd(&["skills", "pmp-team-charter"])
            .unwrap()
            .starts_with("---")
    );
    assert!(cmd(&["skills", "../../private"]).is_err());
    assert!(
        cmd(&[
            "flat",
            "团队",
            "验证",
            "--member",
            "小李",
            "结果",
            "可核对",
            "--lead",
            "不存在"
        ])
        .is_err()
    );
    cmd(&["flat", "团队", "验证", "--member", "小李", "结果", "可核对"]).unwrap();
    cmd(&["flat", &json!(charter()).to_string()]).unwrap();
    let data = Board::read(tmp.path()).unwrap();
    assert_eq!(data.teams.len(), 2);
    assert!(data.turns.is_empty() && data.runs.is_empty());
    assert!(cmd(&["brief"]).unwrap().contains("没有未完成"));
}

#[test]
fn staff_counts_same_team_commitments_and_keeps_downstream_review_independent() {
    let tmp = desk();
    let mut board = Board::read(tmp.path()).unwrap();
    let team = templates().remove(1);
    board.teams.push(team.clone());
    board
        .launch(
            tmp.path(),
            &team.id,
            team.flows[0].clone(),
            "HIDDEN_ASSIGNMENT",
        )
        .unwrap();
    let commitments = board.commitments(&team.id);
    let data = team.package_context("main", "draft", &commitments).unwrap();
    assert_eq!(data["available"].as_array().unwrap().len(), 1);
    assert_eq!(data["available"][0]["name"], "策划");
    assert_eq!(data["available"][0]["active"], 1);
    assert!(!data.to_string().contains("HIDDEN_ASSIGNMENT"));
    assert!(
        team.with_peers("main", "draft", &[package("责任编辑", "调研")])
            .is_err()
    );
    assert!(
        team.with_peers("main", "brief", &[package("责任编辑", "调研")])
            .is_err()
    );
}

#[test]
fn a_live_checkpoint_is_read_only_and_follows_the_selected_step_and_adjacent_edges() {
    let tmp = desk();
    let root = tmp.path();
    let mut b = Board::read(root).unwrap();
    let team = templates().remove(0);
    let f = team.flows[0].clone();
    let step = f.steps[1].id.clone();
    b.teams.push(team.clone());
    let run = b.launch(root, &team.id, f, "PRIVATE_OBJECTIVE").unwrap();
    let facts = b.scoped_checkpoint(&team.id, &run, &step).unwrap();
    assert!(facts.contains("输入") && facts.contains("下游"));
    assert!(!facts.contains("PRIVATE_OBJECTIVE"));
    assert!(!facts.contains(&team.flows[0].steps[2].name));
    assert!(b.scoped_checkpoint("other", &run, &step).is_err());
    assert!(b.scoped_checkpoint(&team.id, &run, "unknown").is_err());
    let scope = PlanningScope::Checkpoint {
        run: run.clone(),
        step,
    };
    b.apply(
        root,
        Action::Staff {
            team: team.id,
            scope,
            input: "谁需要作决定？".into(),
        },
    )
    .unwrap();
    assert!(!b.report_outdated(&b.turns[0]));
    let (planner, data) = b
        .staffing_prompt(&b.turns[0], b.turns[0].planning.as_ref().unwrap())
        .unwrap();
    assert_eq!(data, json!({"request":"谁需要作决定？","checkpoint":facts}));
    assert!(planner.instructions().contains("pmp-flow-control"));
    assert!(
        planner
            .interpret(&json!({"reply":"越权","plan":charter()}).to_string())
            .is_err()
    );
    b.run_mut(&run).unwrap().start(0).unwrap();
    assert!(b.report_outdated(&b.turns[0]));
    b.run_mut(&run).unwrap().cancel(root).unwrap();
    b.apply(root, Action::DeleteRun { run }).unwrap();
    assert!(b.turns.is_empty());
}

#[test]
fn checklists_are_pinned_to_the_input_and_never_fall_back_to_owner_material() {
    let tmp = desk();
    let root = tmp.path();
    let mut plan = charter();
    plan.packages[0].brief = "上游工作说明".into();
    plan.packages[0].check = "标注版本\n列明来源".into();
    let mut team = plan.definition().unwrap();
    team.roles[0].standard = "PRIVATE_ROLE_STANDARD".into();
    let mut b = Board::read(root).unwrap();
    b.teams.push(team.clone());
    let run = b
        .launch(root, &team.id, team.flows[0].clone(), "这次的发布计划")
        .unwrap();
    b.teams[0].flows[0].steps[0].instruction = "后来的不同要求".into();
    let task = b.run(&run).unwrap();
    let join = task.flow.steps.last().unwrap();
    assert_eq!(
        task.input_checks(join),
        ["依赖表 · 标注版本\n列明来源", "公告 · 核对公告"]
    );
    let mut step = task.flow.steps[0].clone();
    step.id = "part-plain".into();
    assert!(step.package_check().is_none());
    step.id = task.flow.steps[0].id.clone();
    step.project = "example".into();
    assert!(step.package_check().is_none());
    step.project.clear();
    step.instruction = "已删除机读约定".into();
    assert!(step.package_check().is_none());

    plan.packages[0].brief = "要求\n验收标准 · 重复声明".into();
    assert!(plan.definition().is_err());
    plan.packages[0] = package("审核", "合并交付");
    assert!(plan.definition().is_err());
}

#[test]
fn refinements_require_an_explicit_complete_bounded_chain_of_the_same_scope() {
    let tmp = desk();
    let root = tmp.path();
    let mut b = Board::read(root).unwrap();
    let fresh = || Action::Staff {
        team: String::new(),
        scope: PlanningScope::Create,
        input: "准备发布计划".into(),
    };
    let refine = |turn: &str| Action::RefineStaff {
        turn: turn.into(),
        input: "限制在一页".into(),
    };
    let first = b.apply(root, fresh()).unwrap();
    assert!(b.requires_model(&refine(&first)).unwrap());
    assert!(b.apply(root, refine(&first)).is_err());
    let mut id = first.clone();
    for n in 1..=4 {
        let previous = b.turns.last_mut().unwrap();
        previous.state = TurnState::Done;
        previous.answer = "请补充范围".into();
        if n == 1 {
            previous.proposal = Some(charter().definition().unwrap());
        }
        let (_, prior) = b.planning_basis(&id).unwrap();
        assert_eq!(prior["requirements"].as_array().unwrap().len(), n);
        assert_eq!(prior["draft"]["lead"], "编辑");
        id = b.apply(root, refine(&id)).unwrap();
    }
    let last = b.turns.last_mut().unwrap();
    last.state = TurnState::Done;
    last.answer = "待确认".into();
    assert!(b.apply(root, refine(&id)).unwrap_err().contains("过长"));
    b.turns[0].answer = "x".repeat(24 * 1024);
    assert!(b.planning_basis(&first).is_err());
    b.turns[0].answer = "答复".into();
    b.turns[0].refines = Some(first.clone());
    assert!(b.planning_basis(&first).is_err());
    b.turns[0].refines = None;
    b.turns[1].team = "unrelated".into();
    assert!(b.planning_basis(&b.turns[2].id).is_err());
    b.turns[1].team.clear();
    b.apply(root, Action::DeleteTurn { turn: first }).unwrap();
    assert!(b.planning_basis(&b.turns[0].id).is_err());
    b.apply(root, fresh()).unwrap();
    let last = b.turns.last().unwrap();
    let (_, data) = b.staffing_prompt(last, &PlanningScope::Create).unwrap();
    assert_eq!(data, json!({"request":"准备发布计划"}));
}

#[test]
fn project_staffing_is_limited_to_the_reviewed_pre_dispatch_plan() {
    let mut team = ProjectSetup {
        project: "gallery".into(),
        name: "工程组".into(),
        goal: "准备发版".into(),
        checks: vec!["file:README.md exists".into()],
        write: true,
        shell: false,
    }
    .definition()
    .unwrap();
    let flow = team.flows[0].id.clone();
    let target = "plan";
    let info = team
        .package_context(&flow, target, &BTreeMap::new())
        .unwrap();
    assert_eq!(info["beforeProjectHandoff"], true);
    assert_eq!(info["available"], json!([]));
    assert!(!info.to_string().contains("gallery"));
    assert!(!info.to_string().contains("README.md"));
    for role in &team.roles {
        assert!(
            team.with_peers(&flow, target, &[package(&role.name, "开发前准备")])
                .is_err()
        );
    }
    let changed = team
        .with_peers(&flow, target, &[package("用户研究", "影响说明")])
        .unwrap();
    assert_eq!(changed.projects, team.projects);
    assert_eq!(changed.roles[..3], team.roles);
    assert_eq!(changed.flows[0].steps[2..], team.flows[0].steps[1..]);
    assert!(changed.flows[0].steps[1].review);
    assert!(team.check_staffing_target(&flow, "execute").is_err());
    assert!(team.check_staffing_target(&flow, "report").is_err());
    team.flows[0].steps[0].review = false;
    assert!(team.check_staffing_target(&flow, target).is_err());
    team.flows[0].steps[0].review = true;
    let mut next = team.flows[0].steps[1].clone();
    next.id = "other-project".into();
    next.after = vec!["report".into()];
    team.flows[0].steps.push(next);
    // The gate of a second project would give its peers first-site receipts.
    assert!(team.check_staffing_target(&flow, "report").is_err());
}
