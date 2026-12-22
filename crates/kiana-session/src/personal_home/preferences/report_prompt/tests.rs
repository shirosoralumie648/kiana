use super::*;

#[test]
fn opt_in_completion_cooldown_decline_reset_and_balanced_are_distinct() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let at = |now| completed_at(root, &owner, || now).unwrap();
    let selected = || load(root).unwrap().unwrap().preferences;
    assert_eq!(at(1), None);
    change(root, &["report-prompt", "on"]).unwrap();
    assert_eq!(at(2), None);
    assert_eq!(at(3), None);
    let first = at(4).unwrap();
    assert_eq!(at(5), None);
    let resolve = |revision, answer, now| resolve_at(root, &owner, revision, answer, || now);
    assert!(
        resolve_at(
            root,
            "other",
            first.revision,
            ReportPreferenceAnswer::Save(ReportStyle::Brief),
            || 5
        )
        .is_err()
    );
    resolve(first.revision, ReportPreferenceAnswer::Skip, 5).unwrap();
    assert!(!selected().has_report_choice());
    assert!(resolve(first.revision, ReportPreferenceAnswer::Skip, 6).is_err());
    assert_eq!(at(COOLDOWN_MS + 3), None);
    let next = at(COOLDOWN_MS + 4).unwrap();
    resolve(
        next.revision,
        ReportPreferenceAnswer::Decline,
        COOLDOWN_MS + 5,
    )
    .unwrap();
    assert_eq!(at(COOLDOWN_MS * 3), None);
    assert!(!selected().has_report_choice());
    change(root, &["reset"]).unwrap();
    assert_eq!(at(COOLDOWN_MS * 4), None);
    change(root, &["report-prompt", "on"]).unwrap();
    assert_eq!(at(COOLDOWN_MS * 4 + 1), None);
    assert_eq!(at(COOLDOWN_MS * 4 + 2), None);
    let after_reset = at(COOLDOWN_MS * 4 + 3).unwrap();
    assert!(after_reset.revision > next.revision);
    resolve(
        after_reset.revision,
        ReportPreferenceAnswer::Save(ReportStyle::Balanced),
        COOLDOWN_MS * 4 + 4,
    )
    .unwrap();
    assert!(selected().has_report_choice());
    assert_eq!(selected().report, ReportStyle::Balanced);
    assert_eq!(at(COOLDOWN_MS * 6), None);
    assert!(
        load(root)
            .unwrap()
            .unwrap()
            .display()
            .contains("balanced（已设置）")
    );
}

#[test]
fn persisted_state_has_only_bounded_counts_and_no_project_information() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    change(root, &["report-prompt", "on"]).unwrap();
    let notices: usize = (1..=25)
        .filter(|now| completed_at(root, &owner, || *now).unwrap().is_some())
        .count();
    assert_eq!(notices, 1);
    let profile = load(root).unwrap().unwrap();
    assert_eq!(profile.preferences.report_prompt.reports, MIN_REPORTS);
    assert_eq!(profile.preferences.revision, 1);
    assert_eq!(profile.preferences.report_prompt.last_prompt_ms, Some(3));
    let profile_json = fs::read_to_string(directory(root).join(PROFILE_FILE)).unwrap();
    let json: serde_json::Value = serde_json::from_str(&profile_json).unwrap();
    let mut keys = json["preferences"]["reportPrompt"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    keys.sort();
    assert_eq!(
        keys,
        [
            "declined",
            "enabled",
            "lastPromptMs",
            "pending",
            "reports",
            "sequence"
        ]
    );
}

#[derive(Clone, Copy)]
enum Policy {
    Never,
    Fixed,
    Reuse,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Metrics {
    offers: u8,
    overrides: u8,
    skipped: u8,
    declined: u8,
    revoked: u8,
    blocked: u8,
}

fn replay(policy: Policy) -> Metrics {
    // Ten weeks are not required to learn a style. Each row is a synthetic
    // profile, each visit a report at least a week later than its predecessor.
    let histories = [
        (1, None, ReportStyle::Detailed, None, false),
        (5, None, ReportStyle::Brief, None, true),
        (
            5,
            Some(ReportStyle::Balanced),
            ReportStyle::Balanced,
            None,
            false,
        ),
        (4, None, ReportStyle::Detailed, None, false),
        (
            7,
            Some(ReportStyle::Brief),
            ReportStyle::Detailed,
            Some(2),
            true,
        ),
    ];
    let mut totals = Metrics::default();
    for (visits, initial, want, reset_at, save) in histories {
        let mut user_style = initial;
        let mut prompt = PromptState::default();
        prompt.opt_in(true);
        for visit in 1..=visits {
            if Some(visit) == reset_at {
                totals.revoked += u8::from(user_style.take().is_some());
                prompt.reset();
                prompt.opt_in(true); // explicit re-enrollment after reset
            }
            // Finish current briefing before considering an offer.
            totals.overrides += u8::from(user_style.unwrap_or_default() != want);
            if totals.offers >= 4 || user_style.is_some() || prompt.declined {
                continue;
            }
            let offer = match policy {
                Policy::Never => false,
                Policy::Fixed => visit % 2 == 0,
                Policy::Reuse => prompt
                    .record(u64::from(visit as u32) * COOLDOWN_MS)
                    .unwrap()
                    .is_some(),
            };
            if !offer {
                continue;
            }
            totals.offers += 1;
            if save {
                user_style = Some(want);
            } else if visit >= 3 {
                totals.declined += 1;
                prompt.opt_in(false);
                prompt.declined = true;
            } else {
                totals.skipped += 1;
            }
        }
    }
    totals
}

#[test]
fn same_interruption_cap_replays_never_fixed_and_reuse_after_completion() {
    let [never, fixed, reuse] = [Policy::Never, Policy::Fixed, Policy::Reuse].map(replay);
    assert_eq!(never.offers, 0);
    assert_eq!(never.overrides, 17);
    assert_eq!(
        (fixed.offers, fixed.overrides, fixed.skipped, fixed.declined),
        (4, 9, 1, 1)
    );
    assert_eq!(
        (reuse.offers, reuse.overrides, reuse.skipped, reuse.declined),
        (3, 12, 0, 1)
    );
    for row in [never, fixed, reuse] {
        assert_eq!(row.revoked, 1);
        assert_eq!(row.blocked, 0);
    }
}
