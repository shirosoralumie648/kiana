use super::*;
use serde_json::json;
use std::fs;

fn receipt(tool: &str, id: &str, path: &str, text: &str) -> ToolReceipt {
    ToolReceipt {
        tool: tool.into(),
        tool_call_id: id.into(),
        args_sha256: String::new(),
        output_sha256: String::new(),
        arguments: Some(json!({"path":path})),
        output: Some(json!({"content":[{"type":"text","text":text}]})),
        args_artifact: None,
        output_artifact: None,
        status: ReceiptStatus::Succeeded,
        failure_stage: None,
        host_builtin: Some(true),
        signed_receipt: None,
        seq: 1,
    }
}

fn bundle(rows: &[(&str, &str, &str, &str, bool)]) -> Value {
    json!({"localization": rows.iter().map(|(path, state, call, text, dynamic)| json!({
        "path":path, "state":state,"toolCallId":call,"line":1,"excerpt":text,
        "reason":"Compare value application with the current setting path.", "dynamic":dynamic
    })).collect::<Vec<_>>()})
}

fn candidate<'a>(locations: &'a Localization, path: &str) -> &'a LocationCandidate {
    locations
        .candidates
        .iter()
        .find(|item| item.path == path)
        .unwrap()
}

#[test]
fn production_projection_keeps_same_symbol_candidates_and_bounds_tool_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path();
    fs::create_dir(checkout.join("src")).unwrap();
    let files = [
        ("src/form", "fn save(value) { forward(value) }"),
        ("src/migration", "fn save(value) { use_default() }"),
        ("src/dispatch", "fn save(value) { choose_handler(value) }"),
    ];
    for (path, line) in files {
        fs::write(checkout.join(path), line).unwrap();
    }
    let report = bundle(&[
        (files[0].0, "excluded", "form", files[0].1, false),
        (files[1].0, "supported", "migration", files[1].1, false),
        (files[2].0, "excluded", "dispatch", files[2].1, true),
        ("secrets/key", "supported", "form", files[0].1, false),
    ]);
    let receipts = [
        receipt(
            "grep",
            "search",
            ".",
            "src/form:1:fn save\nsrc/migration:1:fn save\nsrc/dispatch:1:fn save",
        ),
        receipt("read", "form", files[0].0, files[0].1),
        receipt("read", "migration", files[1].0, files[1].1),
        receipt("read", "dispatch", files[2].0, files[2].1),
    ];
    let scope = vec!["src/**".into()];
    let before = collect(
        None,
        "[localization]\nlocation: src/form:1",
        Some(&report),
        &receipts,
        checkout,
        &scope,
    );
    assert_eq!(
        candidate(&before, files[0].0).state,
        LocationState::Excluded
    );
    assert_eq!(
        candidate(&before, files[1].0).state,
        LocationState::Supported
    );
    assert_eq!(candidate(&before, files[2].0).state, LocationState::Unknown);
    assert_eq!(
        candidate(&before, files[1].0).tool_call_id.as_deref(),
        Some("migration")
    );
    assert_eq!(before.candidates.len(), 3);
    let inherited = collect(
        Some(before.clone()),
        "Continue",
        None,
        &[],
        checkout,
        &scope,
    );
    assert_eq!(before, inherited);
    fs::write(
        checkout.join(files[0].0),
        "fn save(value) { use_default() }",
    )
    .unwrap();
    let changed = collect(Some(inherited), "Continue", None, &[], checkout, &scope);
    assert!(candidate(&changed, files[0].0).stale);
    assert_eq!(
        candidate(&changed, files[0].0).state,
        LocationState::Unknown
    );
    let narrowed = collect(
        Some(changed),
        "Continue",
        None,
        &[],
        checkout,
        &[files[1].0.into()],
    );
    assert_eq!(narrowed.candidates.len(), 1);
    let current = fs::read_to_string(checkout.join(files[0].0)).unwrap();
    let fresh = receipt("read", "fresh-form", files[0].0, &current);
    let revised = bundle(&[(files[0].0, "supported", "fresh-form", &current, false)]);
    let restored = collect(
        Some(narrowed),
        "Continue",
        Some(&revised),
        &[fresh],
        checkout,
        &scope,
    );
    let entry = candidate(&restored, files[0].0);
    assert_eq!(entry.state, LocationState::Supported);
    assert!(!entry.stale);
    assert_eq!(entry.line, Some(1));
    assert_eq!(entry.tool_call_id.as_deref(), Some("fresh-form"));
}

#[test]
fn unpromoted_find_results_and_invalid_paths_do_not_exclude_anything() {
    let dir = tempfile::tempdir().unwrap();
    let scope = vec!["**".into()];
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/form"), "form").unwrap();
    fs::write(dir.path().join("src/other"), "other").unwrap();
    let found = receipt("find", "find", "src", "form\n../private\n.git/token\nother");
    let excluded = bundle(&[("src/form", "excluded", "find", "ignored source", false)]);
    let records = [found];
    let refs = collect(
        None,
        "[localization]",
        Some(&excluded),
        &records,
        dir.path(),
        &scope,
    );
    assert_eq!(refs.candidates.len(), 2);
    assert!(
        refs.candidates
            .iter()
            .all(|c| c.state == LocationState::Unknown)
    );
    assert!(collect(None, "Ordinary task", None, &records, dir.path(), &scope).is_empty());
}

fn replay_checkpoint(
    cwd: &Path,
    files: &[&str],
    previously_read: &[&str],
    target: &str,
) -> (usize, usize, bool) {
    let mut reads = 0;
    let mut repeated = 0;
    let mut repair = None;
    for path in files {
        reads += 1;
        repeated += usize::from(previously_read.contains(path));
        let body = fs::read_to_string(cwd.join(path)).unwrap();
        if *path == target && body.contains("save=reset") {
            repair = Some((path, body.replace("save=reset", "save=forward")));
            break;
        }
    }
    let valid = repair.is_some_and(|(selected, fixed)| {
        fs::write(cwd.join(selected), fixed).unwrap();
        let dispatcher = fs::read_to_string(cwd.join("form.mod")).unwrap();
        let destination = dispatcher.split_once(':').unwrap().1;
        let accepted = fs::read_to_string(cwd.join(destination)).unwrap() == "save=forward";
        fs::write(cwd.join(selected), "save=reset").unwrap();
        accepted
    });
    (reads, repeated, valid)
}

#[test]
fn replay_reads_and_repairs_the_actual_fixture_module() {
    for (dynamic, changed) in [(false, false), (true, false), (false, true)] {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path();
        let files = ["form.mod", "migration.mod", "runtime.mod"];
        let scope = vec!["**".into()];
        let selector = if dynamic {
            "save=dispatch:runtime.mod"
        } else {
            "save=dispatch:migration.mod"
        };
        let initial = if dynamic {
            [selector, "save=forward", "save=reset"]
        } else {
            [selector, "save=reset", "save=forward"]
        };
        for (path, text) in files.into_iter().zip(initial) {
            fs::write(cwd.join(path), text).unwrap();
        }
        let target_before = initial[0].split_once(':').unwrap().1;
        let report = bundle(&[
            ("form.mod", "excluded", "form", initial[0], dynamic),
            (
                "migration.mod",
                if dynamic { "unknown" } else { "supported" },
                "migration",
                initial[1],
                dynamic,
            ),
            ("runtime.mod", "excluded", "runtime", initial[2], dynamic),
        ]);
        let receipts = [
            receipt("read", "form", files[0], initial[0]),
            receipt("read", "migration", files[1], initial[1]),
            receipt("read", "runtime", files[2], initial[2]),
        ];
        let before = collect(
            None,
            "[localization]",
            Some(&report),
            &receipts,
            cwd,
            &scope,
        );
        if changed {
            fs::write(cwd.join(files[0]), "save=dispatch:runtime.mod").unwrap();
            fs::write(cwd.join(files[1]), "save=forward").unwrap();
            fs::write(cwd.join(files[2]), "save=reset").unwrap();
        }
        let handoff = collect(Some(before), "Continue", None, &[], cwd, &scope);
        let selector = fs::read_to_string(cwd.join(files[0])).unwrap();
        let target = selector.split_once(':').unwrap().1;
        if changed {
            assert_ne!(target, target_before);
        }
        let baseline = replay_checkpoint(cwd, &files, &files, target);
        let mut advised = files.to_vec();
        advised.sort_by_key(|path| match candidate(&handoff, path).state {
            LocationState::Supported => 0,
            LocationState::Unknown => 1,
            LocationState::Excluded => 2,
        });
        let with_handoff = replay_checkpoint(cwd, &advised, &files, target);
        let false_exclusion = candidate(&handoff, target).state == LocationState::Excluded;
        assert!(!false_exclusion && baseline.2 && with_handoff.2);
        if changed || dynamic {
            assert_eq!(candidate(&handoff, target).state, LocationState::Unknown);
        } else {
            assert!(with_handoff.0 < baseline.0);
        }
        println!(
            "dynamic={dynamic} changed={changed} base_reads={} handoff_reads={} base_repeated={} handoff_repeated={} false_exclusions={} base_repair={} handoff_repair={} provider_calls=0 billed_usd=0",
            baseline.0,
            with_handoff.0,
            baseline.1,
            with_handoff.1,
            usize::from(false_exclusion),
            baseline.2,
            with_handoff.2
        );
    }
}
