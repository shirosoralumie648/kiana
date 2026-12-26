use super::*;

fn command_card(id: &str, dangerous: bool) -> Dialog {
    let packet = json!({
        "method":"item/commandExecution/requestApproval","id":id,
        "params":{"command":"printf APPROVED","cwd":"/project","reason":"需要确认"}
    });
    let source = json!({
        "toolName":"bash","args":{"command":"printf APPROVED"},
        "dangerous":dangerous,"allowSession":true,"cwd":"/project"
    });
    Dialog::new(
        &packet,
        &source,
        &Feed::default(),
        "/project",
        Locale::default(),
    )
    .unwrap()
}

fn shown_at(id: &str, dangerous: bool, now: Instant) -> Dialog {
    let mut dialog = command_card(id, dangerous);
    dialog.render(Theme::Plain, 90, 29, 1);
    // `render` stamps wall time on first paint; pin it to the simulated clock.
    dialog.guard.start = Some(now);
    dialog
}

fn type_burst(
    dialog: &mut Dialog,
    draft: &mut Editor,
    last_typed: &mut Option<Instant>,
    start: Instant,
    text: &str,
) {
    for (i, chunk) in text.chars().map(|c| c.to_string()).enumerate() {
        let now = start + Duration::from_millis(20 * (i as u64 + 1));
        let route = dialog.deferred_route(&chunk, *last_typed, now);
        assert_eq!(
            route,
            DraftRoute::Draft,
            "key {chunk:?} must go to the draft"
        );
        type_draft_key(draft, &chunk);
        *last_typed = Some(now);
    }
}

#[test]
fn typing_during_a_popup_keeps_every_character_and_decides_nothing() {
    for text in ["also why do they say", "use port 100", "next message"] {
        let t0 = Instant::now();
        let mut dialog = shown_at("req-type", false, t0);
        let mut draft = Editor::new("前缀 ");
        let mut last_typed = Some(t0);

        type_burst(&mut dialog, &mut draft, &mut last_typed, t0, text);
        assert_eq!(draft.text, format!("前缀 {text}"));
        dialog.note_draft(&draft.text);
        let frame = dialog.render(Theme::Plain, 90, 29, 1);
        assert!(frame.contains("有一条等你批准"), "{frame}");
        assert!(frame.contains(&draft.text), "{frame}");

        // Still typing right after the card appeared: Enter and y must not touch it.
        let typed_until = t0 + Duration::from_millis(20 * text.chars().count() as u64);
        let during = typed_until + Duration::from_millis(50);
        assert_eq!(
            dialog.deferred_route("\r", last_typed, during),
            DraftRoute::Swallow
        );
        assert_eq!(
            dialog.deferred_route("y", last_typed, during),
            DraftRoute::Draft
        );
        assert!(dialog.key_at("y", 29, during).is_none());

        // Pausing past IDLE_HOLD hands keys back to the card.
        let after_idle = during + IDLE_HOLD + Duration::from_millis(10);
        assert_eq!(
            dialog.deferred_route("\r", last_typed, after_idle),
            DraftRoute::Card
        );
        // Explicit Tab switch also engages immediately without opening feedback.
        assert_eq!(
            dialog.deferred_route("\t", last_typed, during),
            DraftRoute::Engage
        );
        dialog.engage(after_idle);
        assert!(
            !dialog.feedback,
            "Tab used to engage must not open feedback"
        );
        assert!(dialog.key_at("y", 29, after_idle).is_none());
        let answer = dialog
            .key_at("\r", 29, after_idle + Duration::from_millis(5))
            .unwrap();
        assert_eq!(answer["result"]["decision"], "accept");
        assert_eq!(draft.text, format!("前缀 {text}"));
    }
}

#[test]
fn ime_commit_and_kitty_printable_keys_stay_in_the_draft() {
    let mut dialog = command_card("req-ime", false);
    let t0 = Instant::now();
    dialog.render(Theme::Plain, 90, 29, 1);
    let mut draft = Editor::default();
    let mut last_typed = Some(t0);

    for chunk in ["y", "\x1b[121u", "iyang", "也一样的"] {
        let now = t0 + Duration::from_millis(30);
        assert_eq!(
            dialog.deferred_route(chunk, last_typed, now),
            DraftRoute::Draft,
            "chunk {chunk:?}"
        );
        type_draft_key(&mut draft, chunk);
    }
    assert_eq!(draft.text, "yyiyang也一样的");
}

#[test]
fn paste_and_trailing_enter_never_approve_a_card() {
    let t0 = Instant::now();
    let mut dialog = shown_at("req-paste", false, t0);
    // Well past the appearance cooldown: paste still cannot select or confirm.
    let paste_at = t0 + Duration::from_secs(2);
    assert!(
        dialog
            .key_at("\x1b[200~y 1\ny\x1b[201~", 29, paste_at)
            .is_none()
    );
    assert_eq!(dialog.selected, 0);
    assert!(dialog.input.text.is_empty());
    // The \r that follows pasted text in the same write must not confirm either.
    assert!(
        dialog
            .key_at("\r", 29, paste_at + Duration::from_millis(10))
            .is_none()
    );
    // After both paste hold and cooldown have elapsed, Enter works again.
    let answer = dialog
        .key_at("\r", 29, paste_at + Duration::from_millis(300))
        .unwrap();
    assert_eq!(answer["result"]["decision"], "accept");
}

#[test]
fn popup_cooldown_and_select_before_confirm_on_every_risk_level() {
    // Ordinary card: an immediate Enter after appearing is ignored.
    let t0 = Instant::now();
    let mut normal = shown_at("req-normal", false, t0);
    assert!(
        normal
            .key_at("\r", 29, t0 + Duration::from_millis(30))
            .is_none()
    );
    let answer = normal
        .key_at("\r", 29, t0 + APPROVE_COOLDOWN + Duration::from_millis(20))
        .unwrap();
    assert_eq!(answer["result"]["decision"], "accept");

    // High-risk card: defaults to decline; one key never approves it.
    let t1 = t0 + Duration::from_secs(1);
    let mut risky = shown_at("req-risky", true, t1);
    assert_eq!(risky.selected, risky.count() - 1);
    // During the cooldown even the select keys are ignored.
    assert!(risky.key_at("y", 29, t1).is_none());
    assert_eq!(risky.selected, risky.count() - 1);
    let after = t1 + APPROVE_COOLDOWN + Duration::from_millis(10);
    assert!(risky.key_at("y", 29, after).is_none());
    assert_eq!(risky.selected, 0);
    // Steps to approve once when not typing: press y to select, then Enter. (1 + 1)
    let answer = risky
        .key_at("\r", 29, after + Duration::from_millis(10))
        .unwrap();
    assert_eq!(answer["result"]["decision"], "accept");

    // Session scope via 2 likewise selects only; prefix is carried on Enter.
    let mut scoped = shown_at("req-session", false, t1);
    assert!(scoped.key_at("2", 29, after).is_none());
    let end = scoped.count() - 1;
    if end == 2 {
        assert_eq!(scoped.selected, 1);
        let answer = scoped
            .key_at("\r", 29, after + Duration::from_millis(10))
            .unwrap();
        assert_eq!(answer["result"]["decision"], "acceptForSession");
    }
}

#[test]
fn a_second_card_is_not_approved_by_a_rapid_y_burst() {
    let t0 = Instant::now();
    let mut first = shown_at("req-1", false, t0);
    let done = t0 + APPROVE_COOLDOWN + Duration::from_millis(50);
    assert!(first.key_at("y", 29, done).is_none());
    assert!(
        first
            .key_at("\r", 29, done + Duration::from_millis(10))
            .is_some()
    );

    let t1 = done + Duration::from_millis(20);
    let mut second = shown_at("req-2", true, t1);
    for offset in [5, 25, 45] {
        assert!(
            second
                .key_at("y", 29, t1 + Duration::from_millis(offset))
                .is_none()
        );
    }
    assert!(
        second
            .key_at("\r", 29, t1 + Duration::from_millis(60))
            .is_none()
    );
    assert!(
        second
            .key_at("y", 29, t1 + APPROVE_COOLDOWN + Duration::from_millis(20))
            .is_none()
    );
    // Only a deliberate Enter after the cooldown confirms the selected option.
    let answer = second
        .key_at("\r", 29, t1 + APPROVE_COOLDOWN + Duration::from_millis(30))
        .unwrap();
    assert_eq!(answer["result"]["decision"], "accept");
}

#[test]
fn escape_and_decline_reason_are_never_blocked_by_approval_guards() {
    let mut dialog = command_card("req-esc", false);
    let t0 = Instant::now();
    dialog.render(Theme::Plain, 90, 29, 1);
    assert_eq!(
        dialog.deferred_route("\x1b", Some(t0), t0 + Duration::from_millis(5)),
        DraftRoute::Card
    );
    let answer = dialog
        .key_at("\x1b", 29, t0 + Duration::from_millis(6))
        .unwrap();
    assert_eq!(answer["error"]["message"], "cancelled");

    let mut dialog = command_card("req-feedback", false);
    dialog.render(Theme::Plain, 90, 29, 1);
    assert!(
        dialog
            .key_at("\t", 29, t0 + Duration::from_millis(10))
            .is_none()
    );
    assert!(dialog.feedback);
    assert!(
        dialog
            .key_at(
                "\x1b[200~Allow once\x1b[201~",
                29,
                t0 + Duration::from_millis(20)
            )
            .is_none()
    );
    let answer = dialog
        .key_at("\r", 29, t0 + Duration::from_millis(30))
        .unwrap();
    assert_eq!(answer["result"]["decision"], "decline");
    assert_eq!(answer["result"]["reason"], "Allow once");
}
