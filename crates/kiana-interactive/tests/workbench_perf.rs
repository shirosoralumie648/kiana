use kiana_interactive::workbench::operations;

use std::time::{Duration, Instant};

use kiana_session_core::work_protocol::{
    envelope::EventEnvelope,
    foreground::{ForegroundReplay, ForegroundSnapshot},
    hello::SNAPSHOT_MAX_WORKS,
};
use operations::{
    capability::{TerminalCapabilityMatrix, TerminalProbe, TerminalSize},
    i18n::Locale,
};

#[test]
fn snapshot_200_first_frame_and_steady_state_fit_budget() {
    let first = include_str!("../../../protocol/fixtures/replay/normal.jsonl")
        .lines()
        .next()
        .unwrap();
    let event: EventEnvelope = serde_json::from_str(first).unwrap();
    let mut snapshot: ForegroundSnapshot = event.decode_payload().unwrap();
    let prototype = snapshot.work_views[0].clone();
    snapshot.work_views = (0..SNAPSHOT_MAX_WORKS)
        .map(|i| {
            let mut work = prototype.clone();
            work.work_uid = format!("work-{i:03}");
            work
        })
        .collect();
    assert_eq!(snapshot.work_views.len(), 200);
    let start = Instant::now();
    let mut replay = ForegroundReplay::default();
    replay.install_snapshot(snapshot).unwrap();
    let mut terminal = TerminalCapabilityMatrix::detect(
        TerminalProbe {
            term: "xterm-256color",
            colorterm: "truecolor",
            tty: true,
            alternate_screen: true,
            ..Default::default()
        },
        TerminalSize::new(120, 40),
    );
    let rows = replay
        .snapshot()
        .unwrap()
        .work_views
        .iter()
        .map(|work| work.work_uid.as_str())
        .collect::<Vec<_>>();
    let first = terminal.render_text(Locale::En, &rows, &[], &[], &[]);
    assert!(first.contains("work-000"));
    assert!(start.elapsed() <= Duration::from_millis(150));
    let mut frames = (0..100)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(terminal.render_text(
                Locale::En,
                &rows,
                &["Inbox"],
                &["Evidence"],
                &[],
            ));
            start.elapsed()
        })
        .collect::<Vec<_>>();
    frames.sort_unstable();
    assert!(
        frames[94] <= Duration::from_millis(16),
        "p95 frame time {:?}",
        frames[94]
    );
    for frame in 0..100 {
        terminal.resize(TerminalSize::new(40 + frame, 15 + frame % 25));
        std::hint::black_box(terminal.render_text(Locale::En, &rows, &[], &[], &["Approval a1"]));
    }
}

#[test]
fn long_lists_only_render_visible_rows() {
    let terminal = TerminalCapabilityMatrix::detect(
        TerminalProbe {
            term: "xterm-256color",
            tty: true,
            ..Default::default()
        },
        TerminalSize::new(120, 40),
    );
    let rows = ["first work"; 10_000];
    let start = Instant::now();
    let rendered = terminal.render_text(Locale::En, &rows, &rows, &rows, &[]);
    assert_eq!(rendered.lines().count(), 40);
    assert!(rendered.contains("[truncated]"));
    assert!(start.elapsed() < Duration::from_millis(50));
}
