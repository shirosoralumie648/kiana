use super::*;

fn run() -> (tempfile::TempDir, Run) {
    let home = tempfile::tempdir().unwrap();
    super::super::super::prepare(home.path()).unwrap();
    let mut team = templates().remove(2);
    let flow = &mut team.flows[0];
    flow.steps[0].name = "同名材料".into();
    flow.steps[1].name = "同名材料".into();
    flow.steps[2].instruction.push_str("\n[team-evidence]");
    let run = Run::create(
        home.path(),
        &team,
        team.flows[0].clone(),
        "核对",
        "测试".into(),
    )
    .unwrap();
    (home, run)
}

fn span(input: &str, version: u32, start: usize, end: usize) -> Span {
    Span {
        input: input.into(),
        version,
        start,
        end,
    }
}

fn claim(id: &str, value: &str, scope: &str, source: Span) -> Observation {
    Observation {
        id: id.into(),
        object: "timeout".into(),
        version: "r1".into(),
        scope: scope.into(),
        value: value.into(),
        stance: Stance::Supports,
        source,
        origin: None,
        revises: None,
        output: None,
    }
}

fn delivered(r: &mut Run, i: usize, body: &str, declarations: Declarations) {
    let (_, handoff) = r.evidence_inputs(i).unwrap();
    let mut text = format!(
        "{body}{MARKER}{}\n```",
        kiana_json::stringify_native(&json!(declarations))
    );
    let evidence = capture(&mut text, handoff);
    r.start(i).unwrap();
    r.deliver_with_evidence(i, text, 0, "draft", Some(evidence))
        .unwrap();
}

#[test]
fn identifies_common_origin_independent_values_and_corrections() {
    let (_, mut run) = run();
    let report = "Cold +30%; warm +0%. Independent test +30%. Screenshot +30%.";
    let correction = "Erratum: claim only applies to cold.";
    delivered(&mut run, 0, report, Declarations::default());
    delivered(&mut run, 1, correction, Declarations::default());
    let [r, c, join] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    let source = span(&r, 1, 0, 10);
    let independent_start = report.find("Independent").unwrap();
    let mut observations = vec![
        claim("first", "30%", "all starts", source.clone()),
        claim("reprint", "30%", "all starts", source.clone()),
        claim(
            "independent",
            "30%",
            "cold",
            span(&r, 1, independent_start, independent_start + 20),
        ),
        claim(
            "screenshot",
            "30%",
            "unverified",
            span(&r, 1, report.find("Screenshot").unwrap(), report.len()),
        ),
        claim("erratum", "30%", "cold", span(&c, 1, 0, correction.len())),
    ];
    for o in &mut observations[..3] {
        o.origin = Some(o.source.clone());
    }
    observations[4].stance = Stance::Correction;
    observations[4].revises = Some("first".into());
    delivered(
        &mut run,
        2,
        "Only cold +30%.",
        Declarations {
            observations,
            ..Default::default()
        },
    );
    let view = run.evidence_view(&join, Some(1)).unwrap();
    assert_eq!(view["declaredOrigins"][0][1], json!(["first", "reprint"]));
    assert_eq!(view["declaredOrigins"][1][1], json!(["independent"]));
    assert_eq!(
        view["sourceRelationshipsUnverified"],
        json!(["screenshot", "erratum"])
    );
    assert_eq!(view["corrections"][0]["revision"]["scope"], "cold");
    assert_eq!(view["corrections"][0]["previous"]["scope"], "all starts");
    for (id, text) in [(&r, report), (&c, correction)] {
        assert_eq!(
            run.evidence_quote(&join, 1, id, 1, 0, text.len()).unwrap(),
            text
        );
    }
    // A plain aggregation counts both reposts and the independent record.
    let raw_reports = view["observations"].as_array().unwrap();
    let baseline_count = raw_reports
        .iter()
        .filter(|o| o["value"] == "30%" && o["origin"].is_object() && o["stance"] == "supports")
        .count();
    let grouped_count = view["declaredOrigins"].as_array().unwrap().len();
    assert_eq!((baseline_count, grouped_count), (3, 2));
    println!(
        "origin_replay ungrouped_confirmations={baseline_count} located_groups={grouped_count} located_citations=5/5 correction_scope=cold provider_calls=0 billed_usd=0"
    );
}

#[test]
fn keeps_an_official_single_source_without_corroboration() {
    let (_, mut run) = run();
    let body = "Official specification: production timeout 60 s.";
    delivered(&mut run, 0, body, Declarations::default());
    delivered(
        &mut run,
        1,
        "No additional source.",
        Declarations::default(),
    );
    let mut official = claim(
        "spec",
        "60 s",
        "production",
        span(&run.stages[0].id, 1, 0, body.len()),
    );
    official.origin = Some(official.source.clone());
    delivered(
        &mut run,
        2,
        body,
        Declarations {
            observations: vec![official],
            ..Default::default()
        },
    );
    assert_eq!(
        run.evidence_view(&run.stages[2].id, None).unwrap()["declaredOrigins"][0][1],
        json!(["spec"])
    );
}

#[test]
fn carries_conflicts_without_comparing_environments_and_localizes_reported_use() {
    for (upstream_value, downstream_value, verified, scope, same_member, correction, expected) in [
        (
            "30 s",
            "30 s",
            "60 s",
            "production",
            false,
            false,
            "recheckSource",
        ),
        (
            "60 s",
            "30 s",
            "60 s",
            "production",
            false,
            false,
            "recheckHandoff",
        ),
        (
            "30 s",
            "60 s",
            "60 s",
            "production",
            false,
            true,
            "correctionRecorded",
        ),
        (
            "30 s",
            "30 s",
            "60 s",
            "staging",
            false,
            false,
            "recheckSource",
        ),
        (
            "30 s",
            "30 s",
            "60 s",
            "production",
            true,
            false,
            "recheckSource",
        ),
        (
            "30 s",
            "45 s",
            "60 s",
            "production",
            false,
            false,
            "needsHumanReview",
        ),
    ] {
        let (_, mut run) = run();
        let ids = [
            run.stages[0].id.clone(),
            run.stages[1].id.clone(),
            run.stages[2].id.clone(),
        ];
        run.source = Some(Source {
            run: "fixture-original".into(),
            step: "original".into(),
            attempt: 1,
            title: "Attached timeout notes".into(),
            author: "Owner".into(),
            text: format!("{upstream_value}\n90 s"),
        });
        let a = format!("Timeout {upstream_value}.");
        let second_start = a.len() + 1;
        let both = format!("{a} Timeout 90 s.");
        let first_body = if same_member {
            both.as_str()
        } else {
            a.as_str()
        };
        for (i, body, value, scope) in [
            (0, first_body, upstream_value, scope),
            (1, "Timeout 90 s.", "90 s", "production"),
        ] {
            let mut observations = Vec::new();
            if i == 0 || !same_member {
                let mut o = claim(
                    "initial",
                    value,
                    scope,
                    span("@reference", 1, 0, value.len()),
                );
                o.output = Some([0, if i == 0 { a.len() } else { body.len() }]);
                observations.push(o);
            }
            if same_member && i == 0 {
                let mut o = claim(
                    "other",
                    "90 s",
                    "production",
                    span(
                        "@reference",
                        1,
                        upstream_value.len() + 1,
                        upstream_value.len() + 5,
                    ),
                );
                o.output = Some([second_start, both.len()]);
                observations.push(o);
            }
            delivered(
                &mut run,
                i,
                body,
                Declarations {
                    observations,
                    ..Default::default()
                },
            );
        }
        let preview = run.evidence_preview(&ids[2]).unwrap();
        let baseline = run.inputs(2, INPUT_BYTES).unwrap();
        let (projected, notes) = run.evidence_inputs(2).unwrap();
        println!(
            "handoff_replay same_member={same_member} scope={scope} base_bytes={} projected_bytes={} evidence_bytes={} follow_up={expected}",
            size(&baseline).unwrap(),
            size(&projected).unwrap(),
            size(&notes.overview()).unwrap()
        );
        assert_eq!(
            preview["incoming"]["observationPairs"]
                .as_array()
                .unwrap()
                .len(),
            usize::from(scope == "production")
        );
        let rendered = format!("Final timeout {downstream_value}.");
        let mut selected = claim(
            "final",
            downstream_value,
            scope,
            span(&ids[0], 1, 0, a.len()),
        );
        selected.output = Some([0, rendered.len()]);
        if correction {
            selected.stance = Stance::Correction;
        }
        delivered(
            &mut run,
            2,
            &rendered,
            Declarations {
                observations: vec![selected],
                ..Default::default()
            },
        );
        let trace = run
            .evidence_recheck(&ids[2], 1, ["timeout", "r1", scope], verified)
            .unwrap();
        assert_eq!(trace["paths"][0]["suggestion"], expected);
        assert_eq!(
            run.evidence_quote(&ids[2], 1, &ids[0], 1, 0, a.len())
                .unwrap(),
            a
        );
    }
}

#[test]
fn records_real_truncation_and_retains_pinned_versions_and_missing_receipts() {
    let (_, mut run) = run();
    let [table, rule, join] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    let long = format!("Sales: 100\n{}", "界".repeat(10_900));
    let correction = "Refund: 30";
    delivered(&mut run, 0, &long, Declarations::default());
    delivered(&mut run, 1, correction, Declarations::default());
    // Pin the short input at v2 and provide a small explicit table allowance.
    run.stages[1].attempt = 2;
    run.stages[1].deliveries[0].attempt = 2;
    run.flow.steps[2]
        .instruction
        .push_str(&format!("\n[team-evidence-bytes] {table} 1024"));
    let preview = run.evidence_preview(&join).unwrap();
    assert_eq!(preview["inputs"][0]["totalBytes"], long.len());
    assert_eq!(preview["inputs"][1]["sentBytes"], correction.len());
    let provided = run.evidence_inputs(2).unwrap().0;
    fn amount(material: &Value) -> i64 {
        material["text"]
            .as_str()
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .split_once(": ")
            .unwrap()
            .1
            .parse()
            .unwrap()
    }
    let output = format!("Net: {}", amount(&provided[0]) - amount(&provided[1]));
    assert_eq!(output, "Net: 70");
    let receipts = vec![
        Receipt {
            input: rule.clone(),
            version: 2,
            disposition: Disposition::Adopted,
            source: Some(span(&rule, 2, 0, correction.len())),
            output: Some([0, output.len()]),
            note: "应用退款。".into(),
        },
        Receipt {
            input: "unrelated-step".into(),
            version: 1,
            disposition: Disposition::Missing,
            source: None,
            output: None,
            note: "目录外来源。".into(),
        },
    ];
    delivered(
        &mut run,
        2,
        &output,
        Declarations {
            inputs: receipts,
            ..Default::default()
        },
    );
    let view = run.evidence_view(&join, Some(1)).unwrap();
    assert_eq!(view["inputs"][0]["state"], "notDeclared");
    assert_eq!(view["inputs"][1]["state"], "declared");
    assert_eq!(view["unknownInputs"], json!(["unrelated-step"]));
    let n = preview["inputs"][0]["sentBytes"].as_u64().unwrap() as usize;
    assert_eq!(
        run.evidence_quote(&join, 1, &table, 1, 0, n).unwrap(),
        &long[..n]
    );
    assert!(run.evidence_quote(&join, 1, &table, 1, 0, n + 1).is_err());
    assert!(
        run.evidence_quote(&join, 1, &rule, 1, 0, correction.len())
            .is_err()
    );
    let mut newer = run.stages[1].deliveries[0].clone();
    newer.attempt = 3;
    newer.text = "Refund: 50".into();
    run.stages[1].deliveries.push(newer);
    run.stages[1].attempt = 3;
    assert_eq!(
        run.evidence_quote(&join, 1, &rule, 2, 0, correction.len())
            .unwrap(),
        correction
    );
    assert!(
        run.evidence_quote(&join, 1, &rule, 3, 0, correction.len())
            .is_err()
    );
    // Old records read without the newly optional field.
    let bare = serde_json::to_value(&run.stages[1].deliveries[1]).unwrap();
    let mut legacy = bare.as_object().unwrap().clone();
    legacy.remove("evidence");
    assert!(
        serde_json::from_value::<Delivery>(Value::Object(legacy))
            .unwrap()
            .evidence
            .is_none()
    );
}

#[test]
fn input_preview_comparison_measures_disclosed_bytes_and_independent_arithmetic() {
    use std::time::Instant;
    let (_, mut run) = run();
    let sales = format!("sales=100\n{}", "row a\n".repeat(4000));
    // The short companion carries a late correction that the equal split can
    // truncate when legitimate surrounding notes are longer than half of the budget.
    let policy = format!("refund=10\n{}refund=30\n", "note\n".repeat(3600));
    delivered(&mut run, 0, &sales, Declarations::default());
    delivered(&mut run, 1, &policy, Declarations::default());
    let policy_id = run.stages[1].id.clone();
    let sales_id = run.stages[0].id.clone();
    run.flow.steps[2].instruction.push_str(&format!(
        "\n[team-evidence-bytes] {sales_id} 10000\n[team-evidence-bytes] {policy_id} {}",
        policy.len()
    ));
    let plain = run.inputs(2, INPUT_BYTES).unwrap();
    let checked = run.evidence_inputs(2).unwrap().0;
    let evaluated = [
        ("current", &plain, false),
        ("reminder", &plain, true),
        ("itemized", &checked, true),
    ];
    let number = |input: &Value, field: &str, reconsider: bool| {
        let values = input["text"]
            .as_str()
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix(field)?.parse::<i32>().ok());
        if reconsider {
            values.last()
        } else {
            values.into_iter().next()
        }
    };
    for (name, inputs, reconsider) in evaluated {
        let start = Instant::now();
        let net = number(&inputs[0], "sales=", false).unwrap()
            - number(&inputs[1], "refund=", reconsider).unwrap();
        println!(
            "{name} net={net} delivery_error={} input_bytes={} evaluation_us={} provider_calls=0 billed_usd=0",
            usize::from(net != 70),
            size(inputs).unwrap(),
            start.elapsed().as_micros()
        );
        if name == "itemized" {
            assert_eq!(net, 70);
        } else {
            assert_eq!(net, 90);
        }
    }
}

#[test]
fn owner_commands_preview_view_quote_and_recheck_persisted_handoff() {
    let (home, mut run) = run();
    let [source, peer, join] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    run.source = Some(Source {
        run: "fixture-material".into(),
        step: "original".into(),
        attempt: 1,
        title: "Original timeout".into(),
        author: "Owner".into(),
        text: "30 s".into(),
    });
    let mut original = claim("first", "30 s", "production", span("@reference", 1, 0, 4));
    original.output = Some([0, 4]);
    delivered(
        &mut run,
        0,
        "30 s",
        Declarations {
            observations: vec![original],
            ..Default::default()
        },
    );
    delivered(
        &mut run,
        1,
        "No other observation.",
        Declarations::default(),
    );
    let run_id = run.id.clone();
    let root = home.path();
    Board::update(root, None, |board| {
        board.teams.push(templates().remove(2));
        board.runs.push(run);
        Ok(())
    })
    .unwrap();
    let path = directory(root).join("teams.json");
    let loaded = |args: &[&str]| -> Value {
        serde_json::from_str(&local_command(root, args).unwrap()).unwrap()
    };
    let before = fs_bytes(&path);
    let preview = loaded(&["evidence-preview", &run_id, &join]);
    assert_eq!(preview["inputs"][1]["id"], peer);
    assert_eq!(
        preview["incoming"]["observations"][0]["source"]["input"],
        source
    );
    assert_eq!(fs_bytes(&path), before);

    Board::update(root, None, |board| {
        let run = board.run_mut(&run_id)?;
        let mut changed = claim("later", "45 s", "production", span(&source, 1, 0, 4));
        changed.output = Some([0, 4]);
        delivered(
            run,
            2,
            "45 s",
            Declarations {
                observations: vec![changed],
                ..Default::default()
            },
        );
        Ok(())
    })
    .unwrap();
    let before = fs_bytes(&path);
    assert_eq!(loaded(&["evidence", &run_id, &join, "1"])["attempt"], 1);
    assert_eq!(
        local_command(
            root,
            &["evidence", &run_id, &join, "1", &source, "1", "0", "4"]
        )
        .unwrap(),
        "30 s"
    );
    assert!(
        local_command(
            root,
            &["evidence", &run_id, &join, "1", "@reference", "1", "0", "4"]
        )
        .is_err()
    );
    let checked = loaded(&[
        "evidence-recheck",
        &run_id,
        &join,
        "1",
        "timeout",
        "r1",
        "production",
        "30 s",
    ]);
    assert_eq!(checked["paths"][0]["suggestion"], "recheckHandoff");
    assert_eq!(fs_bytes(&path), before);
}

const SNAPSHOT_TEXT: &str = "售价表：v7 100 元，v8 120 元。";
const SNAPSHOT_AGREE: &str = "\n[team-agree] {\"steps\":[\"plan\",\"cost\"],\"object\":\"sales-snapshot\",\"scope\":\"production\"}";

fn agreement(run: &Run, step: &str) -> Result<Value> {
    run.agreement_view(run.index(step)?)
}

fn agree_run() -> (tempfile::TempDir, Run) {
    agree_run_with(false)
}

fn agree_run_with(extra: bool) -> (tempfile::TempDir, Run) {
    let home = tempfile::tempdir().unwrap();
    super::super::super::prepare(home.path()).unwrap();
    let mut team = templates().remove(2);
    let flow = &mut team.flows[0];
    flow.steps[0].name = "同名材料".into();
    flow.steps[1].name = "同名材料".into();
    flow.steps[2].instruction.push_str("\n[team-evidence]");
    flow.steps[2].instruction.push_str(SNAPSHOT_AGREE);
    if extra {
        flow.steps.push(Step {
            id: "extra".into(),
            name: "额外资料".into(),
            role: "plan".into(),
            instruction: "补充说明。".into(),
            after: vec![],
            review: false,
            project: String::new(),
            checks: vec![],
            return_to: String::new(),
        });
    }
    let run = Run::create(
        home.path(),
        &team,
        team.flows[0].clone(),
        "核对售价表",
        "测试".into(),
    )
    .unwrap();
    (home, run)
}

fn attach_source(run: &mut Run) {
    run.source = Some(Source {
        run: "fixture-sales".into(),
        step: "original".into(),
        attempt: 1,
        title: "售价表".into(),
        author: "Owner".into(),
        text: SNAPSHOT_TEXT.into(),
    });
}

fn snapshot_observation(
    id: &str,
    version: &str,
    scope: &str,
    value: &str,
    output: Option<[usize; 2]>,
) -> Observation {
    Observation {
        id: id.into(),
        object: "sales-snapshot".into(),
        version: version.into(),
        scope: scope.into(),
        value: value.into(),
        stance: Stance::Supports,
        source: span("@reference", 1, 0, SNAPSHOT_TEXT.len()),
        origin: None,
        revises: None,
        output,
    }
}

fn deliver_observation(run: &mut Run, step: usize, body: &str, observations: Vec<Observation>) {
    delivered(
        run,
        step,
        body,
        Declarations {
            observations,
            ..Default::default()
        },
    );
}

fn deliver_snapshot(
    run: &mut Run,
    step: usize,
    id: &str,
    version: &str,
    scope: &str,
    value: &str,
) -> String {
    let body = format!("结论 {value}");
    let observation = snapshot_observation(id, version, scope, value, Some([0, body.len()]));
    deliver_observation(run, step, &body, vec![observation]);
    body
}

#[test]
fn matching_shared_versions_agree_and_join_can_read_both_inputs() {
    let (_, mut run) = agree_run();
    attach_source(&mut run);
    let [plan, cost, list] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    let plan_body = deliver_snapshot(&mut run, 0, "plan-obs", "v7", "production", "100");
    let cost_body = deliver_snapshot(&mut run, 1, "cost-obs", "v7", "production", "100");
    let view = agreement(&run, &list).unwrap();
    assert_eq!(view["state"], "agreed");
    assert_eq!(view["ready"], true);
    let check = &view["checks"][0];
    assert_eq!(check["object"], "sales-snapshot");
    assert_eq!(check["scope"], "production");
    assert_eq!(check["steps"], json!(["plan", "cost"]));
    assert_eq!(check["state"], "agreed");
    assert_eq!(check["ready"], true);
    assert_eq!(check["sources"].as_array().unwrap().len(), 2);
    assert!(check["pending"].as_array().unwrap().is_empty());
    assert_eq!(check["sources"][0]["step"], plan.as_str());
    assert_eq!(check["sources"][0]["version"], "v7");
    assert_eq!(check["sources"][1]["step"], cost.as_str());
    assert_eq!(check["sources"][1]["version"], "v7");
    assert_eq!(view["stats"]["savedCompositions"], json!(0));
    assert!(run.ready(2));
    let (request, handoff) = run.evidence_inputs(2).unwrap();
    assert_eq!(request[0]["id"], plan.as_str());
    assert_eq!(request[0]["text"], plan_body.as_str());
    assert_eq!(request[1]["id"], cost.as_str());
    assert_eq!(request[1]["text"], cost_body.as_str());
    assert_eq!(handoff.sent.len(), 2);
    delivered(&mut run, 2, "最终 100", Declarations::default());
    assert_eq!(run.stages[2].phase, Phase::Review);
}

#[test]
fn mismatched_shared_versions_block_join_and_list_both_sources() {
    let (home, mut run) = agree_run_with(true);
    attach_source(&mut run);
    let [plan, cost, list, extra] = std::array::from_fn::<_, 4, _>(|i| run.stages[i].id.clone());
    let plan_body = deliver_snapshot(&mut run, 0, "plan-obs", "v7", "production", "100");
    let cost_body = deliver_snapshot(&mut run, 1, "cost-obs", "v8", "production", "120");
    deliver_snapshot(&mut run, 3, "extra-obs", "v9", "production", "999");
    let view = agreement(&run, &list).unwrap();
    assert_eq!(view["state"], "mismatch");
    assert_eq!(view["ready"], false);
    let check = &view["checks"][0];
    assert_eq!(check["state"], "mismatch");
    assert_eq!(check["ready"], false);
    assert_eq!(check["object"], "sales-snapshot");
    assert_eq!(check["scope"], "production");
    assert_eq!(check["steps"], json!(["plan", "cost"]));
    assert_eq!(
        check["versions"],
        json!([{"step": "cost", "version": "v8"}, {"step": "plan", "version": "v7"}])
    );
    assert!(check["pending"].as_array().unwrap().is_empty());
    let sources = check["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0]["step"], plan.as_str());
    assert_eq!(sources[0]["input"], plan.as_str());
    assert_eq!(sources[0]["observationId"], "plan-obs");
    assert_eq!(sources[0]["version"], "v7");
    assert_eq!(sources[0]["inputVersion"], json!(1));
    assert_eq!(sources[0]["source"]["input"], plan.as_str());
    assert_eq!(sources[0]["source"]["version"], json!(1));
    assert_eq!(sources[0]["source"]["start"], json!(0));
    assert_eq!(sources[0]["source"]["end"], json!(plan_body.len()));
    assert_eq!(
        sources[0]["sourceSha256"],
        crate::subagent::result::sha256_hex(plan_body.as_bytes()).as_str()
    );
    assert_eq!(sources[1]["step"], cost.as_str());
    assert_eq!(sources[1]["input"], cost.as_str());
    assert_eq!(sources[1]["observationId"], "cost-obs");
    assert_eq!(sources[1]["version"], "v8");
    assert_eq!(sources[1]["inputVersion"], json!(1));
    assert_eq!(sources[1]["source"]["input"], cost.as_str());
    assert_eq!(sources[1]["source"]["version"], json!(1));
    assert_eq!(sources[1]["source"]["start"], json!(0));
    assert_eq!(sources[1]["source"]["end"], json!(cost_body.len()));
    assert_eq!(
        sources[1]["sourceSha256"],
        crate::subagent::result::sha256_hex(cost_body.as_bytes()).as_str()
    );
    assert!(sources.iter().all(|row| {
        row["step"].as_str() != Some(extra.as_str())
            && row["observationId"].as_str() != Some("extra-obs")
    }));
    assert_eq!(view["stats"]["savedCompositions"], json!(1));
    assert!(!run.ready(2));
    assert!(run.start(2).unwrap_err().contains("共同资料版本待核对"));
    let root = home.path();
    let run_id = run.id.clone();
    Board::update(root, None, |board| {
        board.teams.push(templates().remove(2));
        board.runs.push(run);
        Ok(())
    })
    .unwrap();
    let board = Board::read(root).unwrap();
    let view = board.view();
    let row = &view["runs"][0];
    assert!(row.get("agreement").is_none());
    let listed = &row["agreementChecks"][list.as_str()];
    assert_eq!(listed["state"], "mismatch");
    assert_eq!(listed["ready"], false);
    assert_eq!(listed["checks"][0]["sources"].as_array().unwrap().len(), 2);
    assert_eq!(listed["checks"][0]["sources"][0]["version"], "v7");
    assert_eq!(listed["checks"][0]["sources"][1]["version"], "v8");
    assert_eq!(row["agreementStats"]["savedCompositions"], json!(1));
    assert_eq!(row["agreementStats"]["falseBlocks"], json!(0));
    let mut board = board;
    let claimed = board.claim(root, 4).unwrap();
    assert!(claimed.is_empty());
    assert_eq!(board.run(&run_id).unwrap().stages[2].phase, Phase::Queued);
    assert_eq!(board.run(&run_id).unwrap().agreement.saved_compositions, 1);
}

fn pending_case(build: impl FnOnce(&mut Run)) -> Value {
    let (_, mut run) = agree_run();
    attach_source(&mut run);
    build(&mut run);
    let [plan, cost, list] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    let view = agreement(&run, &list).unwrap();
    assert_eq!(view["state"], "pending");
    assert_eq!(view["ready"], false);
    let check = &view["checks"][0];
    assert_eq!(check["state"], "pending");
    assert_eq!(check["ready"], false);
    let sources = check["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0]["step"], cost.as_str());
    assert_eq!(sources[0]["version"], "v8");
    let pending = check["pending"].as_array().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["step"], plan.as_str());
    assert!(!run.ready(2));
    view
}

#[test]
fn unverifiable_sources_stay_pending_instead_of_agreeing_or_mismatching() {
    let view = pending_case(|run| {
        let body = "结论 100";
        let observation =
            snapshot_observation("plan-obs", "", "production", "100", Some([0, body.len()]));
        deliver_observation(run, 0, body, vec![observation]);
        deliver_snapshot(run, 1, "cost-obs", "v8", "production", "120");
    });
    assert_eq!(view["checks"][0]["pending"][0]["reason"], "invalidLabels");

    let view = pending_case(|run| {
        let body = "结论 100";
        let mut observation =
            snapshot_observation("plan-obs", "v7", "production", "100", Some([0, body.len()]));
        observation.source = span("unknown", 1, 0, 3);
        deliver_observation(run, 0, body, vec![observation]);
        deliver_snapshot(run, 1, "cost-obs", "v8", "production", "120");
    });
    assert_eq!(view["checks"][0]["pending"][0]["reason"], "unlocatedSource");

    let view = pending_case(|run| {
        let observation = snapshot_observation("plan-obs", "v7", "production", "100", None);
        deliver_observation(run, 0, "结论 100", vec![observation]);
        deliver_snapshot(run, 1, "cost-obs", "v8", "production", "120");
    });
    assert_eq!(view["checks"][0]["pending"][0]["reason"], "missingOutput");
}

#[test]
fn truncated_observation_stays_pending() {
    let (_, mut run) = agree_run();
    attach_source(&mut run);
    let [plan, _, list] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    run.flow.steps[2]
        .instruction
        .push_str(&format!("\n[team-evidence-bytes] {plan} 1024"));
    let body = format!("结论 100\n{}", "x".repeat(2000));
    let observation =
        snapshot_observation("plan-obs", "v7", "production", "100", Some([0, body.len()]));
    deliver_observation(&mut run, 0, &body, vec![observation]);
    deliver_snapshot(&mut run, 1, "cost-obs", "v8", "production", "120");
    let view = agreement(&run, &list).unwrap();
    assert_eq!(view["state"], "pending");
    assert_eq!(view["ready"], false);
    let check = &view["checks"][0];
    assert_eq!(check["state"], "pending");
    assert_eq!(check["sources"].as_array().unwrap().len(), 1);
    assert_eq!(check["pending"][0]["step"], plan.as_str());
    assert_eq!(check["pending"][0]["reason"], "truncated");
    assert!(!run.ready(2));
}

#[test]
fn same_object_in_another_scope_does_not_participate() {
    let (_, mut run) = agree_run();
    attach_source(&mut run);
    let [plan, cost, list] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    let plan_body = "生产 100；测试 100";
    deliver_observation(
        &mut run,
        0,
        plan_body,
        vec![
            snapshot_observation(
                "prod",
                "v7",
                "production",
                "100",
                Some([0, plan_body.len()]),
            ),
            snapshot_observation("stage", "v7", "staging", "100", Some([0, plan_body.len()])),
        ],
    );
    let cost_body = "生产 120；测试 130";
    deliver_observation(
        &mut run,
        1,
        cost_body,
        vec![
            snapshot_observation(
                "prod",
                "v7",
                "production",
                "120",
                Some([0, cost_body.len()]),
            ),
            snapshot_observation("stage", "v9", "staging", "130", Some([0, cost_body.len()])),
        ],
    );
    let view = agreement(&run, &list).unwrap();
    assert_eq!(view["state"], "agreed");
    assert_eq!(view["ready"], true);
    let check = &view["checks"][0];
    assert_eq!(check["state"], "agreed");
    assert_eq!(check["ready"], true);
    let sources = check["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0]["step"], plan.as_str());
    assert_eq!(sources[0]["scope"], "production");
    assert_eq!(sources[1]["step"], cost.as_str());
    assert_eq!(sources[1]["scope"], "production");
    assert!(
        sources
            .iter()
            .all(|row| row["scope"].as_str() == Some("production"))
    );
    assert_eq!(check["versions"].as_array().unwrap().len(), 2);
    assert!(
        check["versions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["version"].as_str() == Some("v7"))
    );
    assert!(run.ready(2));

    let (_, mut other) = agree_run();
    attach_source(&mut other);
    let [_, _, other_list] = std::array::from_fn::<_, 3, _>(|i| other.stages[i].id.clone());
    let stage_body = "测试 100";
    deliver_observation(
        &mut other,
        0,
        stage_body,
        vec![snapshot_observation(
            "stage",
            "v8",
            "staging",
            "100",
            Some([0, stage_body.len()]),
        )],
    );
    deliver_snapshot(&mut other, 1, "prod", "v7", "production", "120");
    let view = agreement(&other, &other_list).unwrap();
    assert_eq!(view["state"], "pending");
    assert_eq!(view["ready"], false);
    let check = &view["checks"][0];
    assert_eq!(check["pending"][0]["reason"], "differentScope");
    assert_eq!(check["pending"][0]["step"], other.stages[0].id.as_str());
    assert_eq!(check["sources"].as_array().unwrap().len(), 1);
    assert!(!other.ready(2));
}

#[test]
fn flows_without_agreement_declaration_keep_working() {
    let (_, mut run) = run();
    attach_source(&mut run);
    let [_, _, list] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    deliver_snapshot(&mut run, 0, "plan-obs", "v7", "production", "100");
    deliver_snapshot(&mut run, 1, "cost-obs", "8", "production", "120");
    assert!(run.ready(2));
    let view = agreement(&run, &list).unwrap();
    assert_eq!(view["state"], "none");
    assert_eq!(view["ready"], true);
    assert!(view["checks"].as_array().unwrap().is_empty());
    assert_eq!(view["stats"]["savedCompositions"], json!(0));
    assert_eq!(view["stats"]["falseBlocks"], json!(0));
    let preview = run.evidence_preview(&list).unwrap();
    assert_eq!(
        preview["incoming"]["observations"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let stored = kiana_json::stringify_native(&json!(run));
    assert!(!stored.contains("\"agreement\""));
}

#[test]
fn same_version_different_values_still_use_conflict_checks() {
    let (_, mut run) = agree_run();
    attach_source(&mut run);
    let [plan, cost, list] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    let plan_body = deliver_snapshot(&mut run, 0, "plan-obs", "v7", "production", "100");
    let cost_body = deliver_snapshot(&mut run, 1, "cost-obs", "v7", "production", "120");
    let view = agreement(&run, &list).unwrap();
    assert_eq!(view["state"], "agreed");
    assert_eq!(view["ready"], true);
    let check = &view["checks"][0];
    assert_eq!(check["state"], "agreed");
    assert_eq!(check["valueConflicts"].as_array().unwrap().len(), 1);
    assert!(run.ready(2));
    let preview = run.evidence_preview(&list).unwrap();
    assert_eq!(
        preview["incoming"]["observationPairs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        run.waive_agreement(&list, "", "", "审核人")
            .unwrap_err()
            .contains("当前没有版本不符可放行")
    );
    let body = "最终 110，参考 100 与 120";
    let mut first =
        snapshot_observation("final-a", "v7", "production", "100", Some([0, body.len()]));
    first.source = span(&plan, 1, 0, plan_body.len());
    let mut second =
        snapshot_observation("final-b", "v7", "production", "120", Some([0, body.len()]));
    second.source = span(&cost, 1, 0, cost_body.len());
    deliver_observation(&mut run, 2, body, vec![first, second]);
    let evidence = run.evidence_view(&list, Some(1)).unwrap();
    assert_eq!(evidence["conflicts"].as_array().unwrap().len(), 1);
    assert_eq!(evidence["conflicts"][0], json!(["final-a", "final-b"]));
    let after = agreement(&run, &list).unwrap();
    assert_eq!(
        after["checks"][0]["valueConflicts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(after["stats"]["waivers"].as_array().unwrap().is_empty());
}

#[test]
fn owner_can_return_only_the_lagging_branch_and_new_version_restores_ready() {
    let (home, mut run) = agree_run();
    attach_source(&mut run);
    let [plan, cost, list] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    deliver_snapshot(&mut run, 0, "plan-obs", "v9", "production", "100");
    deliver_snapshot(&mut run, 1, "cost-obs", "v10", "production", "120");
    let root = home.path();
    let run_id = run.id.clone();
    Board::update(root, None, |board| {
        board.teams.push(templates().remove(2));
        board.runs.push(run);
        Ok(())
    })
    .unwrap();
    let revision = Board::read(root).unwrap().revision;
    let wrong = json!({
        "revision": revision,
        "run": &run_id,
        "step": &list,
        "upstream": &cost,
    });
    let payload = kiana_json::stringify_native(&wrong);
    let err = local_command(root, &["agree-rework", &payload]).unwrap_err();
    assert!(err.contains("只能退回落后的上游支路"));
    let request = json!({
        "revision": revision,
        "run": &run_id,
        "step": &list,
    });
    let payload = kiana_json::stringify_native(&request);
    let response = local_command(root, &["agree-rework", &payload]).unwrap();
    assert!(response.contains("已退回落后"));
    let board = Board::read(root).unwrap();
    let work = board.run(&run_id).unwrap();
    assert_eq!(work.stages[0].phase, Phase::Queued);
    assert_eq!(work.stages[1].phase, Phase::Done);
    assert_eq!(work.stages[2].phase, Phase::Queued);
    assert_eq!(work.stages[0].deliveries.len(), 1);
    assert!(work.stages[0].deliveries[0].superseded);
    assert!(!work.stages[1].deliveries[0].superseded);
    assert!(work.stages[0].feedback.contains("共同资料版本不一致"));
    assert!(!work.ready(2));
    assert_eq!(agreement(&work, &list).unwrap()["state"], "pending");

    Board::update(root, None, |board| {
        let run = board.run_mut(&run_id)?;
        let body = "结论 120";
        let observation = snapshot_observation(
            "plan-v10",
            "v10",
            "production",
            "120",
            Some([0, body.len()]),
        );
        deliver_observation(run, 0, body, vec![observation]);
        Ok(())
    })
    .unwrap();
    let board = Board::read(root).unwrap();
    let work = board.run(&run_id).unwrap();
    assert_eq!(work.stages[0].phase, Phase::Done);
    assert_eq!(work.stages[0].deliveries.len(), 2);
    assert!(work.stages[0].deliveries[0].superseded);
    assert!(!work.stages[0].deliveries[1].superseded);
    assert_eq!(work.stages[0].deliveries[1].attempt, 2);
    assert!(work.ready(2));
    let view = agreement(&work, &list).unwrap();
    assert_eq!(view["state"], "agreed");
    assert_eq!(view["ready"], true);
    let check = &view["checks"][0];
    assert_eq!(check["state"], "agreed");
    let sources = check["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0]["step"], plan.as_str());
    assert_eq!(sources[0]["version"], "v10");
    assert_eq!(sources[0]["inputVersion"], json!(2));
    assert_eq!(sources[1]["step"], cost.as_str());
    assert_eq!(sources[1]["version"], "v10");
    assert_eq!(sources[1]["inputVersion"], json!(1));
    assert_eq!(view["stats"]["savedCompositions"], json!(1));
}

#[test]
fn owner_can_compare_and_continue_with_recorded_versions_and_counts() {
    let (home, mut run) = agree_run();
    attach_source(&mut run);
    let [_, _, list] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    deliver_snapshot(&mut run, 0, "plan-obs", "v7", "production", "100");
    deliver_snapshot(&mut run, 1, "cost-obs", "v8", "production", "120");
    let root = home.path();
    let run_id = run.id.clone();
    Board::update(root, None, |board| {
        board.teams.push(templates().remove(2));
        board.runs.push(run);
        Ok(())
    })
    .unwrap();
    let revision = Board::read(root).unwrap().revision;
    let request = json!({
        "revision": revision,
        "run": &run_id,
        "step": &list,
        "operator": "审核人",
    });
    let payload = kiana_json::stringify_native(&request);
    let response = local_command(root, &["agree-waive", &payload]).unwrap();
    assert!(response.contains("对照两版继续"));
    let board = Board::read(root).unwrap();
    let work = board.run(&run_id).unwrap();
    assert!(work.ready(2));
    let view = agreement(&work, &list).unwrap();
    assert_eq!(view["state"], "waived");
    assert_eq!(view["ready"], true);
    let check = &view["checks"][0];
    assert_eq!(check["state"], "waived");
    assert_eq!(check["ready"], true);
    let sources = check["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0]["version"], "v7");
    assert_eq!(sources[1]["version"], "v8");
    let waiver = &check["waiver"];
    assert_eq!(waiver["step"], list.as_str());
    assert_eq!(waiver["object"], "sales-snapshot");
    assert_eq!(waiver["scope"], "production");
    assert_eq!(waiver["steps"], json!(["plan", "cost"]));
    assert_eq!(
        waiver["versions"],
        json!([{"step": "cost", "version": "v8"}, {"step": "plan", "version": "v7"}])
    );
    assert_eq!(waiver["operator"], "审核人");
    assert!(waiver["at"].as_u64().unwrap() > 0);
    assert_eq!(view["stats"]["savedCompositions"], json!(1));
    assert_eq!(view["stats"]["falseBlocks"], json!(1));
    assert_eq!(view["stats"]["waivers"].as_array().unwrap().len(), 1);
    assert_eq!(view["stats"]["blocked"].as_array().unwrap().len(), 1);
    let listed = board.view();
    let row = &listed["runs"][0];
    assert!(row.get("agreement").is_none());
    assert_eq!(row["agreementChecks"][list.as_str()]["state"], "waived");
    assert_eq!(
        row["agreementChecks"][list.as_str()]["checks"][0]["sources"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(row["agreementStats"]["savedCompositions"], json!(1));
    assert_eq!(row["agreementStats"]["falseBlocks"], json!(1));
    assert_eq!(
        row["agreementStats"]["waivers"].as_array().unwrap().len(),
        1
    );

    let repeat = json!({
        "revision": board.revision,
        "run": &run_id,
        "step": &list,
        "operator": "审核人",
    });
    let payload = kiana_json::stringify_native(&repeat);
    let err = local_command(root, &["agree-waive", &payload]).unwrap_err();
    assert!(err.contains("无需重复操作"));
    Board::update(root, None, |board| {
        let run = board.run_mut(&run_id)?;
        delivered(run, 2, "最终 120", Declarations::default());
        Ok(())
    })
    .unwrap();
    let board = Board::read(root).unwrap();
    assert_eq!(board.run(&run_id).unwrap().stages[2].phase, Phase::Review);
    let after = agreement(board.run(&run_id).unwrap(), &list).unwrap();
    assert_eq!(after["state"], "waived");
    assert_eq!(after["checks"][0]["sources"].as_array().unwrap().len(), 2);
}

#[test]
fn agreement_declaration_validates_direct_unique_upstreams_and_labels() {
    let (_, run) = agree_run();
    let base = &run.flow;
    super::super::agreement::validate(base).unwrap();
    let list_agree = |line: &str| -> Flow {
        let mut flow = base.clone();
        flow.steps[2].instruction = flow.steps[2]
            .instruction
            .lines()
            .filter(|line| !line.trim().starts_with("[team-agree]"))
            .collect::<Vec<_>>()
            .join("\n");
        flow.steps[2]
            .instruction
            .push_str(&format!("\n[team-agree] {line}"));
        flow
    };
    for line in [
        r#"{"steps":[],"object":"sales-snapshot","scope":"production"}"#,
        r#"{"steps":["plan","plan"],"object":"sales-snapshot","scope":"production"}"#,
        r#"{"steps":["missing"],"object":"sales-snapshot","scope":"production"}"#,
        r#"{"steps":["plan"],"object":"","scope":"production"}"#,
        r#"{"steps":["plan"],"object":"sales-snapshot","scope":"  "}"#,
        r#"{not json}"#,
    ] {
        assert!(super::super::agreement::validate(&list_agree(line)).is_err());
    }
    let mut duplicate = base.clone();
    duplicate.steps[2].instruction.push_str(SNAPSHOT_AGREE);
    assert!(super::super::agreement::validate(&duplicate).is_err());
    let mut cost_agree = base.clone();
    cost_agree.steps[1].instruction.push_str(
        "\n[team-agree] {\"steps\":[\"plan\"],\"object\":\"sales-snapshot\",\"scope\":\"production\"}",
    );
    assert!(super::super::agreement::validate(&cost_agree).is_err());
    let mut project = base.clone();
    project.steps[2].project = "demo".into();
    assert!(super::super::agreement::validate(&project).is_err());
}

#[test]
fn agreement_line_alone_opts_the_join_into_evidence() {
    let (_, mut run) = agree_run();
    let flow = &mut run.flow;
    flow.steps[2].instruction = flow.steps[2]
        .instruction
        .lines()
        .filter(|line| line.trim() != "[team-evidence]")
        .collect::<Vec<_>>()
        .join("\n");
    attach_source(&mut run);
    let [_, _, list] = std::array::from_fn::<_, 3, _>(|i| run.stages[i].id.clone());
    assert!(run.evidence_enabled(0));
    assert!(run.evidence_enabled(1));
    assert!(run.evidence_enabled(2));
    deliver_snapshot(&mut run, 0, "plan-obs", "v7", "production", "100");
    deliver_snapshot(&mut run, 1, "cost-obs", "v7", "production", "100");
    let view = agreement(&run, &list).unwrap();
    assert_eq!(view["state"], "agreed");
    assert!(run.evidence_preview(&list).is_ok());
}

fn fs_bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}
