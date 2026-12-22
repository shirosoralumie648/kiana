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

fn fs_bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}
