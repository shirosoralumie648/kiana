use super::*;

fn team(knowledge: Vec<(&str, &str)>) -> Team {
    let mut writer = templates::role("writer", "写手", "写初稿", "引用资料原文");
    writer.knowledge = knowledge
        .into_iter()
        .map(|(name, text)| Resource {
            name: name.into(),
            text: text.into(),
        })
        .collect();
    Team {
        id: "source".into(),
        name: "资料组".into(),
        brief: "按资料写作".into(),
        projects: vec![],
        roles: vec![writer],
        flows: vec![templates::flow(
            "资料写作",
            "写一份有出处的初稿",
            vec![templates::step(
                "draft",
                "起草",
                "writer",
                "只根据勾选的要点写初稿。\n[team-source]",
                &[],
            )],
        )],
    }
}

fn setup(knowledge: Vec<(&str, &str)>) -> (tempfile::TempDir, Team, Run) {
    let home = tempfile::tempdir().unwrap();
    super::super::super::prepare(home.path()).unwrap();
    let t = team(knowledge);
    let run = Run::create(
        home.path(),
        &t,
        t.flows[0].clone(),
        "写一份初稿",
        "测试".into(),
    )
    .unwrap();
    (home, t, run)
}

fn candidate(
    text: &str,
    quote: &str,
    source: &Snapshot,
    start: usize,
    end: usize,
    stance: &str,
) -> Value {
    json!({
        "text": text,
        "quote": quote,
        "source": source.id,
        "version": source.sha256,
        "start": start,
        "end": end,
        "stance": stance,
    })
}

fn extract(run: &mut Run, points: Vec<Value>) {
    run.source_begin(0).unwrap();
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
}

fn deliver(run: &mut Run, body: &str, links: Value) {
    let text = format!(
        "{body}\n```team-source-points\n{}\n```",
        kiana_json::stringify_native(&json!({"links": links}))
    );
    run.deliver(0, text, 0, "draft").unwrap();
}

#[test]
fn only_chosen_source_keeps_exact_version_and_span() {
    let sentence = "同一句话。";
    let a = format!("{sentence}结论：少吃。");
    let b = format!("{sentence}结论：多吃。");
    let (_home, _, mut run) = setup(vec![("A", &a), ("B", &b)]);
    run.source_begin(0).unwrap();
    let sa = run.source_writing.sources[0].clone();
    let sb = run.source_writing.sources[1].clone();
    let points = vec![
        candidate("少吃", sentence, &sa, 0, sentence.len(), "supports"),
        candidate("多吃", sentence, &sb, 0, sentence.len(), "supports"),
    ];
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    assert_eq!(run.source_writing.points.len(), 2);
    let chosen = run.source_writing.points[0].id.clone();
    run.source_choose("draft", &chosen, true).unwrap();
    run.source_confirm("draft").unwrap();
    run.start(0).unwrap();
    let body = "少吃。";
    let link = json!({
        "paragraph": [0, body.len()], "point": chosen, "source": sa.id,
        "version": sa.sha256, "start": 0, "end": sentence.len(),
    });
    deliver(&mut run, body, json!([link]));
    let link = &run.source_writing.links[0];
    assert!(link.verified);
    assert_eq!(link.source, sa.id);
    assert_eq!(link.version, sa.sha256);
    assert_eq!((link.start, link.end), (0, sentence.len()));
    assert_ne!(link.version, sb.sha256);
    let v = view(&run, None).unwrap();
    assert_eq!(v["links"][0]["source"], sa.id.as_str());
    assert_eq!(v["links"][0]["version"], sa.sha256.as_str());
}

#[test]
fn unchosen_and_rewritten_points_shape_the_draft_request() {
    let text = "第一条：葡萄很甜。第二条：柠檬很酸。";
    let (_home, _, mut run) = setup(vec![("A", text)]);
    run.source_begin(0).unwrap();
    let snap = run.source_writing.sources[0].clone();
    let q1 = "葡萄很甜";
    let q2 = "柠檬很酸";
    let s1 = text.find(q1).unwrap();
    let s2 = text.find(q2).unwrap();
    let points = vec![
        candidate("葡萄很甜", q1, &snap, s1, s1 + q1.len(), "supports"),
        candidate("柠檬很酸", q2, &snap, s2, s2 + q2.len(), "supports"),
    ];
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    let ids: Vec<String> = run
        .source_writing
        .points
        .iter()
        .map(|p| p.id.clone())
        .collect();
    run.source_choose("draft", &ids[0], true).unwrap();
    run.source_choose("draft", &ids[1], true).unwrap();
    run.source_choose("draft", &ids[1], false).unwrap();
    run.source_rewrite("draft", &ids[0], "改写后的葡萄要点")
        .unwrap();
    assert!(!run.source_writing.confirmed);
    run.source_confirm("draft").unwrap();
    let req = run.draft(0).unwrap();
    let data = req.data().clone();
    let knowledge = data["member"]["knowledge"].as_array().unwrap();
    assert_eq!(knowledge.len(), 1);
    assert_eq!(knowledge[0]["text"], "改写后的葡萄要点");
    let whole = kiana_json::stringify_native(&data);
    assert!(!whole.contains("柠檬很酸"));
    assert!(!whole.contains(text));
    assert_eq!(data["inputs"], json!([]));
    assert!(req.instructions().contains("team-source-points"));
    assert!(req.instructions().contains("unsourcedUserPoints"));
}

#[test]
fn confirmation_gates_drafting_and_preserves_existing_deliveries() {
    let text = "原文说：结论甲。";
    let (_home, _, mut run) = setup(vec![("A", text)]);
    run.source_begin(0).unwrap();
    let snap = run.source_writing.sources[0].clone();
    let q = "结论甲。";
    let at = text.find(q).unwrap();
    let points = vec![candidate("结论甲", q, &snap, at, at + q.len(), "supports")];
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    let id = run.source_writing.points[0].id.clone();
    assert!(!run.ready(0));
    assert!(run.start(0).is_err());
    run.source_choose("draft", &id, true).unwrap();
    assert!(!run.ready(0));
    run.source_confirm("draft").unwrap();
    assert!(run.ready(0));
    run.start(0).unwrap();
    let body = "结论甲。";
    let link = json!({
        "paragraph": [0, body.len()], "point": id, "source": snap.id,
        "version": snap.sha256, "start": at, "end": at + q.len(),
    });
    deliver(&mut run, body, json!([link]));
    run.stages[0].deliveries[0].edited = Some("编辑后的稿".into());
    let before = (
        run.stages[0].deliveries[0].text.clone(),
        run.stages[0].deliveries[0].edited.clone(),
        run.stages[0].deliveries[0].superseded,
    );
    run.source_choose("draft", &id, false).unwrap();
    assert!(!run.source_writing.confirmed);
    run.source_choose("draft", &id, true).unwrap();
    run.source_confirm("draft").unwrap();
    let after = (
        run.stages[0].deliveries[0].text.clone(),
        run.stages[0].deliveries[0].edited.clone(),
        run.stages[0].deliveries[0].superseded,
    );
    assert_eq!(before, after);
    assert_eq!(before.0, body);
    assert_eq!(before.1.as_deref(), Some("编辑后的稿"));
}

#[test]
fn truncated_source_points_stay_pending_and_never_verify() {
    let head = "开头句子。";
    let tail = "尾句。";
    let text = format!("{head}{}{tail}", "填".repeat(9000));
    let (_home, _, mut run) = setup(vec![("A", &text)]);
    run.source_begin(0).unwrap();
    let snap = run.source_writing.sources[0].clone();
    // 截断到 8 KiB 后回退到 UTF-8 字符边界，最多让出 3 个字节。
    assert!(snap.sent <= SENT_LIMIT && snap.sent > SENT_LIMIT - 3);
    assert!(snap.sent < snap.bytes);
    let tail_at = text.len() - tail.len();
    let points = vec![
        candidate("可核实的开头", head, &snap, 0, head.len(), "supports"),
        candidate("看不到的尾句", tail, &snap, tail_at, text.len(), "supports"),
        json!({"text": "没有引文的说法", "stance": "supports"}),
    ];
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    let head_point = run
        .source_writing
        .points
        .iter()
        .find(|p| p.text == "可核实的开头")
        .unwrap();
    assert!(!head_point.pending && !head_point.full);
    let tail_point = run
        .source_writing
        .points
        .iter()
        .find(|p| p.text == "看不到的尾句")
        .unwrap();
    assert!(tail_point.pending && tail_point.sources.is_empty() && tail_point.quote.is_empty());
    let v = view(&run, None).unwrap();
    assert_eq!(v["pending"], 2);
    let tail_id = tail_point.id.clone();
    run.source_choose("draft", &tail_id, true).unwrap();
    run.source_confirm("draft").unwrap();
    run.start(0).unwrap();
    let body = "尾句。";
    let link = json!({
        "paragraph": [0, body.len()], "point": tail_id, "source": snap.id,
        "version": snap.sha256, "start": tail_at, "end": text.len(),
    });
    deliver(&mut run, body, json!([link]));
    assert!(!run.source_writing.links[0].verified);
    let v = view(&run, None).unwrap();
    assert_eq!(v["links"][0]["verified"], false);
    assert_eq!(v["coverage"]["written"], json!([]));
}

#[test]
fn user_points_stay_separate_and_cannot_claim_a_source() {
    let text = "原文：苹果很甜。";
    let (_home, _, mut run) = setup(vec![("A", text)]);
    run.source_begin(0).unwrap();
    let snap = run.source_writing.sources[0].clone();
    let q = "苹果很甜。";
    let at = text.find(q).unwrap();
    let points = vec![candidate(
        "苹果很甜",
        q,
        &snap,
        at,
        at + q.len(),
        "supports",
    )];
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    let point_id = run.source_writing.points[0].id.clone();
    let uid = run.source_add("draft", "我认为还应该看梨").unwrap();
    assert!(uid.starts_with('u'));
    assert!(run.source_writing.points.iter().all(|p| p.id != uid));
    assert_eq!(run.source_writing.user_points[0].text, "我认为还应该看梨");
    assert!(run.source_writing.user_points[0].chosen);
    assert_eq!(
        user_points(&run),
        vec![json!({"id": uid.clone(), "text": "我认为还应该看梨"})]
    );
    let member = draft_member(&run, 0).unwrap();
    assert!(
        member["knowledge"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["id"].as_str() != Some(uid.as_str()))
    );
    run.source_choose("draft", &point_id, true).unwrap();
    run.source_confirm("draft").unwrap();
    let req = run.draft(0).unwrap();
    let data = req.data().clone();
    assert_eq!(
        data["unsourcedUserPoints"],
        json!([{"id": uid.clone(), "text": "我认为还应该看梨"}])
    );
    assert!(
        data["member"]["knowledge"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["id"].as_str() != Some(uid.as_str()))
    );
    run.start(0).unwrap();
    let body = "苹果很甜。";
    let link = json!({
        "paragraph": [0, body.len()], "point": uid.clone(), "source": snap.id,
        "version": snap.sha256, "start": at, "end": at + q.len(),
    });
    deliver(&mut run, body, json!([link]));
    assert!(!run.source_writing.links[0].verified);
}

#[test]
fn changed_source_version_marks_links_stale_without_rebinding() {
    let old = "原文第一句。结论是甲。";
    let new = "原文第一句。结论是乙。";
    let (_home, mut t, mut run) = setup(vec![("A", old)]);
    run.source_begin(0).unwrap();
    let snap = run.source_writing.sources[0].clone();
    let q = "结论是甲。";
    let at = old.find(q).unwrap();
    let points = vec![candidate("结论甲", q, &snap, at, at + q.len(), "supports")];
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    let id = run.source_writing.points[0].id.clone();
    run.source_choose("draft", &id, true).unwrap();
    run.source_confirm("draft").unwrap();
    run.start(0).unwrap();
    let body = "结论是甲。";
    let link = json!({
        "paragraph": [0, body.len()], "point": id, "source": snap.id,
        "version": snap.sha256, "start": at, "end": at + q.len(),
    });
    deliver(&mut run, body, json!([link]));
    let before = run.source_writing.links[0].clone();
    assert_eq!(view(&run, Some(&t)).unwrap()["stale"], false);
    t.roles[0].knowledge[0].text = new.into();
    let v = view(&run, Some(&t)).unwrap();
    assert_eq!(v["stale"], true);
    assert_eq!(v["links"][0]["source"], before.source.as_str());
    assert_eq!(v["links"][0]["version"], before.version.as_str());
    assert_eq!(v["links"][0]["start"], json!(before.start));
    assert_eq!(v["links"][0]["end"], json!(before.end));
    run.source_recheck(Some(&t), "draft").unwrap();
    assert!(run.source_writing.links[0].stale);
    assert_eq!(run.source_writing.links.len(), 1);
    assert_eq!(run.source_writing.links[0].source, before.source);
    assert_eq!(run.source_writing.links[0].version, before.version);
    assert_eq!(run.source_writing.sources[0].sha256, before.version);
}

#[test]
fn duplicate_claims_merge_opposed_stances_stay_side_by_side() {
    let q = "这个结论成立。";
    let a = format!("研究一：{q}");
    let b = format!("研究二：{q}");
    let (_home, _, mut run) = setup(vec![("A", &a), ("B", &b)]);
    run.source_begin(0).unwrap();
    let sa = run.source_writing.sources[0].clone();
    let sb = run.source_writing.sources[1].clone();
    let at_a = a.find(q).unwrap();
    let at_b = b.find(q).unwrap();
    let points = vec![
        candidate("这个结论成立", q, &sa, at_a, at_a + q.len(), "supports"),
        candidate("这个结论成立", q, &sb, at_b, at_b + q.len(), "supports"),
        candidate("这个结论成立", q, &sa, at_a, at_a + q.len(), "refutes"),
    ];
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    assert_eq!(run.source_writing.points.len(), 2);
    let support = run
        .source_writing
        .points
        .iter()
        .find(|p| p.stance == Stance::Supports)
        .unwrap();
    assert_eq!(support.sources.len(), 2);
    assert!(support.sources.iter().any(|r| r.source == sa.id));
    assert!(support.sources.iter().any(|r| r.source == sb.id));
    let refute = run
        .source_writing
        .points
        .iter()
        .find(|p| p.stance == Stance::Refutes)
        .unwrap();
    assert_eq!(refute.sources.len(), 1);
    let v = view(&run, None).unwrap();
    assert_eq!(v["opposed"].as_array().unwrap().len(), 1);
}

#[test]
fn view_lists_unwritten_points_and_locatable_is_not_support() {
    let text = "原文：甲说支持。乙说反对。";
    let (_home, t, mut run) = setup(vec![("A", text)]);
    run.source_begin(0).unwrap();
    let snap = run.source_writing.sources[0].clone();
    let q1 = "甲说支持。";
    let q2 = "乙说反对。";
    let at1 = text.find(q1).unwrap();
    let at2 = text.find(q2).unwrap();
    let points = vec![
        candidate("甲说支持", q1, &snap, at1, at1 + q1.len(), "supports"),
        candidate("乙说反对", q2, &snap, at2, at2 + q2.len(), "refutes"),
    ];
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    let ids: Vec<String> = run
        .source_writing
        .points
        .iter()
        .map(|p| p.id.clone())
        .collect();
    run.source_choose("draft", &ids[0], true).unwrap();
    run.source_choose("draft", &ids[1], true).unwrap();
    run.source_confirm("draft").unwrap();
    run.start(0).unwrap();
    let body = "甲说支持。";
    let link = json!({
        "paragraph": [0, body.len()], "point": ids[0].clone(), "source": snap.id,
        "version": snap.sha256, "start": at1, "end": at1 + q1.len(),
    });
    deliver(&mut run, body, json!([link]));
    let v = view(&run, Some(&t)).unwrap();
    assert_eq!(v["coverage"]["written"], json!([ids[0].clone()]));
    assert_eq!(v["coverage"]["unwritten"], json!([ids[1].clone()]));
    assert_eq!(v["links"][0]["verified"], true);
    assert!(v["note"].as_str().unwrap().contains("不代表它支持整段结论"));
}

#[test]
fn flows_without_the_tag_are_unchanged() {
    let home = tempfile::tempdir().unwrap();
    let t = templates().remove(2);
    assert!(!enabled(&t.flows[0].steps[0]));
    let run = Run::create(home.path(), &t, t.flows[0].clone(), "任务", "测试".into()).unwrap();
    assert!(run.source_writing.step.is_empty());
    assert!(view(&run, None).is_none());
    assert!(!run.source_extract_needed(0));
    let value = serde_json::to_value(&run).unwrap();
    assert!(value.get("sourceWriting").is_none());
    let mut doubled = t.clone();
    doubled.flows[0].steps[0]
        .instruction
        .push_str("\n[team-source]");
    doubled.flows[0].steps[1]
        .instruction
        .push_str("\n[team-source]");
    assert!(doubled.validate().is_err());
}

#[test]
fn source_grounded_draft_versus_direct_draft_fixture() {
    use std::time::Instant;
    let a = "葡萄含糖约一成。\n柠檬含糖约半成。\n苹果含糖约一成半。";
    let b = "葡萄含糖约一成。\n柠檬含糖约两成。";
    let (home, t, mut run) = setup(vec![("A", a), ("B", b)]);

    let mut plain = t.clone();
    plain.flows[0].steps[0].instruction = "只根据勾选的要点写初稿。".into();
    let direct = Run::create(
        home.path(),
        &plain,
        plain.flows[0].clone(),
        "写一份初稿",
        "测试".into(),
    )
    .unwrap();
    let start = Instant::now();
    let direct_data = direct.draft(0).unwrap().data().clone();
    let direct_bytes = size(&direct_data).unwrap();
    let direct_us = start.elapsed().as_micros();
    let plain_body = "葡萄含糖约一成。柠檬含糖约半成。另据 A 资料，柠檬含糖约两成。";
    let chosen = ["葡萄含糖约一成", "柠檬含糖约半成", "苹果含糖约一成半"];
    let direct_missing = chosen.iter().filter(|q| !plain_body.contains(*q)).count();
    let direct_wrong = if plain_body.contains("另据 A 资料，柠檬含糖约两成") {
        1
    } else {
        0
    };

    run.source_begin(0).unwrap();
    let snap = run.source_writing.sources[0].clone();
    let points: Vec<Value> = chosen
        .iter()
        .map(|q| {
            let at = a.find(*q).unwrap();
            candidate(q, q, &snap, at, at + q.len(), "supports")
        })
        .collect();
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    let ids: Vec<String> = run
        .source_writing
        .points
        .iter()
        .map(|p| p.id.clone())
        .collect();
    let mut source_actions = 0;
    for id in &ids {
        run.source_choose("draft", id, true).unwrap();
        source_actions += 1;
    }
    run.source_confirm("draft").unwrap();
    source_actions += 1;
    let start = Instant::now();
    let source_data = run.draft(0).unwrap().data().clone();
    let source_bytes = size(&source_data).unwrap();
    let source_us = start.elapsed().as_micros();

    run.start(0).unwrap();
    let body = a;
    let links: Vec<Value> = run
        .source_writing
        .points
        .iter()
        .map(|p| {
            let r = &p.sources[0];
            json!({
                "paragraph": [0, body.len()], "point": p.id, "source": r.source,
                "version": r.version, "start": r.start, "end": r.end,
            })
        })
        .collect();
    deliver(&mut run, body, json!(links));
    let v = view(&run, Some(&t)).unwrap();
    let source_missing = v["coverage"]["unwritten"].as_array().unwrap().len();
    let source_wrong = run
        .source_writing
        .links
        .iter()
        .filter(|l| !l.verified)
        .count();
    assert!(direct_bytes > 0 && source_bytes > direct_bytes);
    assert!(source_bytes < direct_bytes * 8);
    assert!(source_data.get("unsourcedUserPoints").is_some());
    assert!(source_data.get("sourcePointsGuidance").is_some());
    assert!(direct_data.get("unsourcedUserPoints").is_none());
    assert_eq!(direct_missing, 1);
    assert_eq!(source_missing, 0);
    assert_eq!(direct_wrong, 1);
    assert_eq!(source_wrong, 0);
    assert_eq!(source_actions, 4);
    println!(
        "direct input_bytes={direct_bytes} missing_chosen={direct_missing} wrong_citations={direct_wrong} manual_actions=0 evaluation_us={direct_us} provider_calls=0 billed_usd=0"
    );
    println!(
        "source input_bytes={source_bytes} missing_chosen={source_missing} wrong_citations={source_wrong} manual_actions={source_actions} evaluation_us={source_us} provider_calls=0 billed_usd=0"
    );
}

#[test]
fn wrong_version_or_span_never_verifies() {
    let sentence = "同一句话。";
    let a = format!("{sentence}结论：少吃。{sentence}");
    let b = format!("{sentence}结论：多吃。");
    let (_home, t, mut run) = setup(vec![("A", &a), ("B", &b)]);
    run.source_begin(0).unwrap();
    let sa = run.source_writing.sources[0].clone();
    let sb = run.source_writing.sources[1].clone();
    let points = vec![
        candidate("少吃", sentence, &sa, 0, sentence.len(), "supports"),
        candidate("多吃", sentence, &sb, 0, sentence.len(), "supports"),
    ];
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    let ids: Vec<String> = run
        .source_writing
        .points
        .iter()
        .map(|p| p.id.clone())
        .collect();
    run.source_choose("draft", &ids[0], true).unwrap();
    run.source_choose("draft", &ids[1], true).unwrap();
    run.source_confirm("draft").unwrap();
    run.start(0).unwrap();
    let body = "少吃。";
    let tail = a.len() - sentence.len();
    let links = json!([
        {"paragraph": [0, body.len()], "point": ids[0].clone(), "source": sa.id,
         "version": sa.sha256, "start": 0, "end": sentence.len()},
        {"paragraph": [0, body.len()], "point": ids[1].clone(), "source": sb.id,
         "version": sa.sha256, "start": 0, "end": sentence.len()},
        {"paragraph": [0, body.len()], "point": ids[0].clone(), "source": sa.id,
         "version": sa.sha256, "start": tail, "end": a.len()},
    ]);
    deliver(&mut run, body, links);
    let flags: Vec<bool> = run
        .source_writing
        .links
        .iter()
        .map(|l| l.verified)
        .collect();
    assert_eq!(flags, vec![true, false, false]);
    let v = view(&run, Some(&t)).unwrap();
    assert_eq!(v["coverage"]["written"], json!([ids[0].clone()]));
    assert_eq!(v["coverage"]["unwritten"], json!([ids[1].clone()]));
    assert_eq!(v["links"][1]["verified"], false);
    assert_eq!(v["links"][2]["verified"], false);
}

#[test]
fn paragraph_ranges_exclude_trailing_newlines() {
    let text = "第一段原文。\n第一段续行。\n\n第二段原文。";
    let (_home, t, mut run) = setup(vec![("A", text)]);
    run.source_begin(0).unwrap();
    let snap = run.source_writing.sources[0].clone();
    let q1 = "第一段原文。";
    let points = vec![candidate("第一段", q1, &snap, 0, q1.len(), "supports")];
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    let id = run.source_writing.points[0].id.clone();
    run.source_choose("draft", &id, true).unwrap();
    run.source_confirm("draft").unwrap();
    run.start(0).unwrap();
    let body = "第一段原文。\n第一段续行。\n\n第二段原文。\n";
    assert_eq!(paragraphs(body), vec![[0, 37], [39, 57]]);
    let links = json!([
        {"paragraph": [0, 37], "point": id.clone(), "source": snap.id,
         "version": snap.sha256, "start": 0, "end": q1.len()},
        {"paragraph": [39, 57], "point": id.clone(), "source": snap.id,
         "version": snap.sha256, "start": 0, "end": q1.len()},
    ]);
    deliver(&mut run, body, links);
    assert!(run.source_writing.links.iter().all(|l| l.verified));
    assert_eq!(run.stages[0].deliveries[0].text, body.trim_end());
}

#[test]
fn source_actions_serialize_with_snake_case_tags_and_reject_unknown_fields() {
    let value = json!({
        "action": "source_choose",
        "run": "r1",
        "step": "draft",
        "point": "p1",
        "chosen": true,
    });
    let action: Action = serde_json::from_value(value.clone()).unwrap();
    assert!(matches!(action, Action::SourceChoose { .. }));
    let back = serde_json::to_value(&action).unwrap();
    assert_eq!(back["action"], "source_choose");
    assert_eq!(back["chosen"], true);
    assert_eq!(back.as_object().unwrap().len(), 5);

    let mut extra = value.clone();
    extra["unknown"] = json!(1);
    assert!(serde_json::from_value::<Action>(extra).is_err());
    let wrong_tag = json!({
        "action": "source-choose",
        "run": "r1",
        "step": "draft",
        "point": "p1",
        "chosen": true,
    });
    assert!(serde_json::from_value::<Action>(wrong_tag).is_err());
    let missing = json!({"action": "source_confirm", "run": "r1"});
    assert!(serde_json::from_value::<Action>(missing).is_err());

    for value in [
        json!({"action": "source_rewrite", "run": "r", "step": "s", "point": "p", "text": "t"}),
        json!({"action": "source_delete", "run": "r", "step": "s", "point": "p"}),
        json!({"action": "source_add", "run": "r", "step": "s", "text": "t"}),
        json!({"action": "source_confirm", "run": "r", "step": "s"}),
        json!({"action": "source_recheck", "run": "r", "step": "s"}),
    ] {
        let action: Action = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(&action).unwrap(), value);
    }

    let change: Change = serde_json::from_value(json!({
        "revision": 7,
        "command": {"action": "source_recheck", "run": "r1", "step": "draft"},
    }))
    .unwrap();
    assert_eq!(change.revision, 7);
    assert!(matches!(change.command, Action::SourceRecheck { .. }));
}

#[test]
fn board_apply_dispatches_source_actions_and_keeps_other_actions() {
    let text = "原文：苹果很甜。";
    let (home, t, run) = setup(vec![("A", text)]);
    let root = home.path();
    let run_id = run.id.clone();
    Board::update(root, None, |b| {
        b.teams.push(t.clone());
        b.runs.push(run.clone());
        Ok(())
    })
    .unwrap();

    let paused = Board::update(root, None, |b| {
        b.apply(
            root,
            Action::Pause {
                run: run_id.clone(),
                paused: true,
            },
        )
    })
    .unwrap();
    assert_eq!(paused, run_id);
    assert!(Board::read(root).unwrap().run(&run_id).unwrap().paused);

    let err = Board::update(root, None, |b| {
        b.apply(
            root,
            Action::SourceConfirm {
                run: run_id.clone(),
                step: "draft".into(),
            },
        )
    })
    .unwrap_err();
    assert_eq!(err, "要点还没有提取完。");

    Board::update(root, None, |b| {
        let r = b.run_mut(&run_id)?;
        r.source_begin(0)?;
        let snap = r.source_writing.sources[0].clone();
        let q = "苹果很甜。";
        let at = text.find(q).unwrap();
        let points =
            json!({"points": [candidate("苹果很甜", q, &snap, at, at + q.len(), "supports")]});
        r.source_extracted(0, &kiana_json::stringify_native(&points))?;
        Ok(())
    })
    .unwrap();
    let id = Board::read(root)
        .unwrap()
        .run(&run_id)
        .unwrap()
        .source_writing
        .points[0]
        .id
        .clone();
    let accepted = Board::update(root, None, |b| {
        b.apply(
            root,
            Action::SourceChoose {
                run: run_id.clone(),
                step: "draft".into(),
                point: id.clone(),
                chosen: true,
            },
        )
    })
    .unwrap();
    assert_eq!(accepted, run_id);
    assert!(
        Board::read(root)
            .unwrap()
            .run(&run_id)
            .unwrap()
            .source_writing
            .points[0]
            .chosen
    );
}

#[test]
fn local_commands_walk_the_source_writing_flow() {
    let text = "原文：苹果很甜。";
    let (home, t, run) = setup(vec![("A", text)]);
    let root = home.path();
    let run_id = run.id.clone();
    Board::update(root, None, |b| {
        b.teams.push(t.clone());
        b.runs.push(run.clone());
        Ok(())
    })
    .unwrap();
    let loaded = |args: &[&str]| -> Value {
        serde_json::from_str(&local_command(root, args).unwrap()).unwrap()
    };
    let preview = loaded(&["source-preview", &run_id, "draft"]);
    assert_eq!(preview["step"], "draft");
    assert_eq!(preview["extracted"], false);

    Board::update(root, None, |b| {
        let r = b.run_mut(&run_id)?;
        r.source_begin(0)?;
        let snap = r.source_writing.sources[0].clone();
        let q = "苹果很甜。";
        let at = text.find(q).unwrap();
        let points =
            json!({"points": [candidate("苹果很甜", q, &snap, at, at + q.len(), "supports")]});
        r.source_extracted(0, &kiana_json::stringify_native(&points))?;
        Ok(())
    })
    .unwrap();
    let preview = loaded(&["source-preview", &run_id, "draft"]);
    let pid = preview["points"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(preview["points"][0]["chosen"], false);

    local_command(root, &["source-choose", &run_id, "draft", &pid, "on"]).unwrap();
    local_command(
        root,
        &["source-rewrite", &run_id, "draft", &pid, "改写后的苹果要点"],
    )
    .unwrap();
    let added = local_command(root, &["source-add", &run_id, "draft", "我的看法"]).unwrap();
    let preview = loaded(&["source-preview", &run_id, "draft"]);
    assert_eq!(preview["points"][0]["text"], "改写后的苹果要点");
    assert_eq!(preview["userPoints"][0]["text"], "我的看法");
    assert_eq!(preview["userPoints"][0]["chosen"], true);
    let uid = preview["userPoints"][0]["id"].as_str().unwrap().to_owned();
    assert!(added.contains(&uid), "{added}");

    local_command(root, &["source-choose", &run_id, "draft", &uid, "off"]).unwrap();
    let preview = loaded(&["source-preview", &run_id, "draft"]);
    assert_eq!(preview["userPoints"][0]["chosen"], false);
    local_command(root, &["source-choose", &run_id, "draft", &uid, "on"]).unwrap();
    local_command(
        root,
        &["source-rewrite", &run_id, "draft", &uid, "改写的个人看法"],
    )
    .unwrap();
    let preview = loaded(&["source-preview", &run_id, "draft"]);
    assert_eq!(preview["userPoints"][0]["text"], "改写的个人看法");
    assert_eq!(preview["confirmed"], false);

    local_command(root, &["source-confirm", &run_id, "draft"]).unwrap();
    let preview = loaded(&["source-preview", &run_id, "draft"]);
    assert_eq!(preview["confirmed"], true);

    let source = preview["points"][0]["sources"][0].clone();
    let body = "苹果很甜。";
    let link = json!({
        "paragraph": [0, body.len()], "point": pid, "source": source["source"],
        "version": source["version"], "start": source["start"], "end": source["end"],
    });
    let text = format!(
        "{body}\n```team-source-points\n{}\n```",
        kiana_json::stringify_native(&json!({"links": [link]}))
    );
    Board::update(root, None, |b| {
        let r = b.run_mut(&run_id)?;
        r.start(0)?;
        r.deliver(0, text, 0, "draft")?;
        Ok(())
    })
    .unwrap();
    let preview = loaded(&["source-links", &run_id, "draft"]);
    assert_eq!(preview["links"][0]["verified"], true);
    assert_eq!(preview["coverage"]["written"], json!([pid]));
    assert_eq!(preview["coverage"]["unwritten"], json!([]));

    Board::update(root, None, |b| {
        b.teams[0].roles[0].knowledge[0].text = "原文：苹果很酸。".into();
        Ok(())
    })
    .unwrap();
    local_command(root, &["source-recheck", &run_id, "draft"]).unwrap();
    let preview = loaded(&["source-links", &run_id, "draft"]);
    assert_eq!(preview["stale"], true);
    assert_eq!(preview["links"][0]["stale"], true);

    local_command(root, &["source-delete", &run_id, "draft", &uid]).unwrap();
    let preview = loaded(&["source-preview", &run_id, "draft"]);
    assert_eq!(preview["userPoints"].as_array().unwrap().len(), 0);
    assert_eq!(preview["confirmed"], false);
}

#[test]
fn user_points_before_extraction_limit_the_room_and_keep_point_ids_from_p1() {
    let text = "原文：苹果很甜。";
    let (_home, _, mut run) = setup(vec![("A", text)]);
    assert_eq!(run.source_add("draft", "先写一条我的看法").unwrap(), "u1");
    run.source_begin(0).unwrap();
    let snap = run.source_writing.sources[0].clone();
    let points: Vec<Value> = (0..MAX_POINTS)
        .map(|n| candidate(&format!("要点{n}"), "", &snap, 0, 0, "supports"))
        .collect();
    run.source_extracted(0, &kiana_json::stringify_native(&json!({"points": points})))
        .unwrap();
    assert_eq!(run.source_writing.user_points.len(), 1);
    assert_eq!(run.source_writing.points.len(), MAX_POINTS - 1);
    assert_eq!(run.source_writing.points[0].id, "p1");
    assert_eq!(
        run.source_writing.points.last().unwrap().id,
        format!("p{}", MAX_POINTS - 1)
    );
    assert_eq!(run.source_writing.seq, 1);
    assert_eq!(
        run.source_writing.points.len() + run.source_writing.user_points.len(),
        MAX_POINTS
    );
    super::validate_ledger(&run).unwrap();
}

#[test]
fn empty_body_after_the_marker_is_rejected_before_the_ledger_changes() {
    let text = "原文：苹果很甜。";
    let (_home, _, mut run) = setup(vec![("A", text)]);
    run.source_begin(0).unwrap();
    let snap = run.source_writing.sources[0].clone();
    let quote = "苹果很甜";
    let at = text.find(quote).unwrap();
    let points =
        json!({"points": [candidate(quote, quote, &snap, at, at + quote.len(), "supports")]});
    run.source_extracted(0, &kiana_json::stringify_native(&points))
        .unwrap();
    let id = run.source_writing.points[0].id.clone();
    run.source_choose("draft", &id, true).unwrap();
    run.source_confirm("draft").unwrap();
    run.start(0).unwrap();
    let err = run
        .deliver(
            0,
            "\n```team-source-points\n{\"links\":[]}\n```".into(),
            0,
            "draft",
        )
        .unwrap_err();
    assert_eq!(err, "交付正文为空。");
    assert!(run.source_writing.links.is_empty());
    assert!(!run.source_writing.invalid);
    assert!(run.stages[0].deliveries.is_empty());
}

#[test]
fn retrying_another_step_keeps_the_source_writing_extraction_state() {
    let text = "原文：苹果很甜。";
    let (home, mut t, _) = setup(vec![("A", text)]);
    t.flows[0] = templates::flow(
        "资料写作",
        "写一份有出处的初稿",
        vec![
            templates::step(
                "draft",
                "起草",
                "writer",
                "只根据勾选的要点写初稿。\n[team-source]",
                &[],
            ),
            templates::step("polish", "润色", "writer", "润色初稿。", &["draft"]),
        ],
    );
    let mut run = Run::create(
        home.path(),
        &t,
        t.flows[0].clone(),
        "写一份初稿",
        "测试".into(),
    )
    .unwrap();
    run.source_begin(0).unwrap();
    run.failed(1, "润色失败");
    run.retry(home.path(), "polish", "").unwrap();
    assert!(run.source_writing.extracting);
    assert_eq!(run.source_writing.tries, 1);
    run.failed(0, "起草失败");
    run.retry(home.path(), "draft", "").unwrap();
    assert!(!run.source_writing.extracting);
    assert_eq!(run.source_writing.tries, 0);
}

#[test]
fn source_interrupt_message_depends_on_remaining_tries() {
    let text = "原文：苹果很甜。";
    let (home, t, mut run) = setup(vec![("A", text)]);
    run.source_begin(0).unwrap();
    let run_id = run.id.clone();
    Board::update(home.path(), None, |b| {
        b.teams.push(t.clone());
        b.runs.push(run.clone());
        Ok(())
    })
    .unwrap();
    let job = runtime::Job::Source(run_id.clone(), 0, 0);
    Board::update(home.path(), None, |b| {
        assert_eq!(
            runtime::interrupt_message(&job, b),
            "工作台已中断，资料要点提取已中止，下次会自动重试。"
        );
        b.run_mut(&run_id)?.source_writing.tries = MAX_TRIES;
        assert_eq!(
            runtime::interrupt_message(&job, b),
            "工作台已中断，资料要点提取已中止且次数已用完，请手动重试。"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn exact_quote_with_surrounding_whitespace_is_verified() {
    let text = "原文： 苹果很甜 。";
    let (_home, _, mut run) = setup(vec![("A", text)]);
    run.source_begin(0).unwrap();
    let snap = run.source_writing.sources[0].clone();
    let quote = " 苹果很甜 ";
    let at = text.find(quote).unwrap();
    let points =
        json!({"points": [candidate("苹果很甜", quote, &snap, at, at + quote.len(), "supports")]});
    run.source_extracted(0, &kiana_json::stringify_native(&points))
        .unwrap();
    assert_eq!(run.source_writing.points.len(), 1);
    assert_eq!(run.source_writing.points[0].quote, quote);
    assert!(!run.source_writing.points[0].pending);
    super::validate_ledger(&run).unwrap();
}

#[test]
fn source_writing_step_rejects_the_evidence_tag() {
    let (_home, mut t, _) = setup(vec![("A", "原文。")]);
    t.flows[0].steps[0]
        .instruction
        .push_str("\n[team-evidence]");
    assert_eq!(
        t.validate().unwrap_err(),
        "资料写作步骤不能同时使用 [team-evidence] 或 [team-agree]。"
    );
}
