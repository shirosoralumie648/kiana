//! Comprehensive tests for Kiana Radiance Phase 1B-Motion:
//! - Deterministic `FakeClock` advancement & zero-flake sampling
//! - Zero idle wakeups (`next_deadline() == None`, `next_deadline_ms() == None`)
//! - Global & per-animation visibility gating
//! - Automatic unregistration of all finite animations (`CodeSpark`, `AgentFlow`, `ContextBloom`, `StateMorph`)
//! - 4 intensity tiers (`Static | Minimal | Dynamic | Cinematic`), SSH/tmux/dumb/NoColor/reduced-motion
//!   auto-degradation, and explicit user overrides (`KIANA_MOTION` / `set_explicit_override`)
//! - Backpressure frame dropping & cadence backoff
//! - Dirty region & `DirtyArea` coalescing
//! - Pure rendering helpers (`render_aurora_progress`, `render_agent_flow`, `render_radiant_spinner`,
//!   `interpolate_rgb`) under TrueColor, `NoColor`, and `ascii_only`
//! - Backward-compatible `Loader`, `CountdownTimer`, and `AltScreenFlashContainer` motion integration

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use kiana_tui::alt_screen::{TuiAltScreen, TuiAltScreenOptions};
use kiana_tui::components::text_component::StyleFn;
use kiana_tui::flash::AltScreenFlashContainer;
use kiana_tui::main_screen::TuiMainScreen;
use kiana_tui::motion::{
    AnimationKind, AnimationRepeat, AnimationSpec, DirtyArea, FakeClock, MotionClock,
    MotionColorMode, MotionEnvironment, MotionIntensity, MotionKind, MotionRegion,
    MotionRenderContext, MotionSample, MotionScheduler, RADIANCE_PRISM_STOPS, RealClock,
    TransportEnvironment, ease_out_cubic, ease_pulse_sine, interpolate_context_bloom,
    interpolate_rgb, render_agent_flow, render_aurora_progress, render_code_spark,
    render_radiant_pulse_glyph, render_radiant_spinner, render_state_morph, sample_prism_gradient,
};
use kiana_tui::terminal_colors::{ProgramStatus, Terminal};
use kiana_tui::tui::{RenderDecision, Tui, TuiBase, TuiStopOptions};
use kiana_tui::ui_kit::CountdownTimer;
use kiana_tui::{
    Component, Loader, LoaderIndicatorOptions, RgbColor, strip_terminal_sequences, visible_width,
};

fn env_from(vars: &[(&str, &str)]) -> MotionEnvironment {
    MotionEnvironment::from_env(|name| {
        vars.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| OsString::from(value))
    })
}

fn identity_style() -> StyleFn {
    Arc::new(|text: &str| text.to_string())
}

#[test]
fn fake_clock_advances_deterministically_with_duration_and_ms() {
    let clock = FakeClock::new(0.0);
    let scheduler = MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    );

    let handle = scheduler.start(AnimationSpec::radiant_pulse());
    assert_eq!(clock.now_ms(), 0.0);
    let s0 = handle.sample();
    assert_eq!(s0.progress, 0.0);
    assert_eq!(s0.cycle, 0);
    assert!(!s0.completed);
    assert_eq!(s0.effective_intensity, MotionIntensity::Dynamic);

    // Advance by Duration (400ms / 1600ms = 0.25)
    clock.advance(Duration::from_millis(400));
    let s1 = handle.sample();
    assert!((s1.progress - 0.25).abs() < 1e-6);
    assert_eq!(s1.cycle, 0);

    // Advance by float ms (400.0ms -> total 800ms = 0.5)
    clock.advance(400.0);
    let s2 = handle.sample();
    assert!((s2.progress - 0.5).abs() < 1e-6);
    assert_eq!(s2.cycle, 0);

    // Rollover past 1600ms -> cycle 1, progress 0.25 (2000ms)
    clock.advance(Duration::from_millis(1200));
    let s3 = handle.sample();
    assert_eq!(s3.cycle, 1);
    assert!((s3.progress - 0.25).abs() < 1e-6);

    // RealClock smoke check
    let real = RealClock::new();
    assert!(real.now_ms() >= 0.0);
}

#[test]
fn idle_scheduler_returns_no_deadline_and_emits_zero_spurious_redraws() {
    let clock = FakeClock::at_zero();
    let scheduler = MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    );

    assert_eq!(scheduler.active_count(), 0);
    assert_eq!(scheduler.next_deadline(), None);
    assert_eq!(scheduler.next_deadline_ms(), None);
    assert!(!scheduler.tick());
    assert!(!scheduler.has_dirty());

    // Advance arbitrarily while idle -> still zero wakeups.
    clock.advance(Duration::from_secs(60));
    assert_eq!(scheduler.next_deadline(), None);
    assert_eq!(scheduler.next_deadline_ms(), None);
    assert!(!scheduler.tick());

    // RAII drop immediately restores idle zero-wakeup state.
    {
        let _handle = scheduler.start(AnimationSpec::radiant_pulse());
        assert_eq!(scheduler.active_count(), 1);
        assert!(scheduler.next_deadline().is_some());
        assert!(scheduler.next_deadline_ms().is_some());
    }
    assert_eq!(scheduler.active_count(), 0);
    assert_eq!(scheduler.next_deadline(), None);
    assert_eq!(scheduler.next_deadline_ms(), None);
    assert!(!scheduler.tick());
}

#[test]
fn global_and_per_animation_visibility_pause_emit_zero_redraws() {
    let clock = FakeClock::at_zero();
    let scheduler = MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    );

    let pulse = scheduler.start_in_region(AnimationSpec::radiant_pulse(), MotionRegion::PulseBar);
    let progress =
        scheduler.start_in_region(AnimationSpec::aurora_progress(), MotionRegion::ContextXRay);
    let _ = scheduler.take_dirty_regions();

    // Advance 200ms while both visible.
    clock.advance(Duration::from_millis(200));
    assert!(scheduler.tick());
    let pulse_at_200 = pulse.sample().progress;
    assert!((pulse_at_200 - (200.0 / 1600.0)).abs() < 1e-5);
    let _ = scheduler.take_dirty_regions();

    // Hide ONLY `pulse` (per-animation visibility gating): `progress` continues ticking,
    // `pulse` stays frozen and never dirties `PulseBar`.
    assert!(scheduler.set_animation_visible(pulse.id(), false));
    assert_eq!(scheduler.is_animation_visible(pulse.id()), Some(false));
    assert_eq!(scheduler.visible_active_count(), 1);

    clock.advance(Duration::from_millis(500));
    assert!(scheduler.tick());
    let dirty = scheduler.take_dirty_regions();
    assert_eq!(dirty, vec![MotionRegion::ContextXRay]);
    assert!(
        (pulse.sample().progress - pulse_at_200).abs() < 1e-6,
        "hidden animation phase must remain frozen"
    );

    // Hide the second animation as well -> ZERO deadlines, ZERO ticks!
    progress.set_visible(false);
    assert_eq!(scheduler.visible_active_count(), 0);
    assert_eq!(scheduler.next_deadline(), None);
    assert_eq!(scheduler.next_deadline_ms(), None);
    clock.advance(Duration::from_secs(10));
    assert!(!scheduler.tick());
    assert!(scheduler.take_dirty_regions().is_empty());

    // Resume `pulse`: continues smoothly from frozen phase without jumping!
    assert!(scheduler.set_animation_visible(pulse.id(), true));
    assert!((pulse.sample().progress - pulse_at_200).abs() < 1e-6);
    assert!(scheduler.next_deadline().is_some());

    // Global visibility pause (`set_visible(false)`) freezes everything and stops wakeups.
    scheduler.set_visible(false);
    assert!(!scheduler.is_visible());
    assert_eq!(scheduler.next_deadline(), None);
    clock.advance(Duration::from_secs(5));
    assert!(!scheduler.tick());
    assert!((pulse.sample().progress - pulse_at_200).abs() < 1e-6);

    // Resume global visibility -> continues smoothly from same phase.
    scheduler.set_visible(true);
    assert!((pulse.sample().progress - pulse_at_200).abs() < 1e-6);
    assert!(scheduler.next_deadline().is_some());

    // SPEC §2.4: `Once` effects paused older than 2s settle immediately on resume.
    let spark = scheduler.start(AnimationSpec::code_spark());
    clock.advance(Duration::from_millis(100));
    scheduler.set_visible(false);
    clock.advance(Duration::from_millis(2500));
    scheduler.set_visible(true);
    assert!(
        !spark.is_active(),
        "Once animation older than 2s must settle immediately on resume"
    );
    assert!(spark.sample().completed);
}

#[test]
fn finite_animations_auto_unregister_upon_expiry() {
    let clock = FakeClock::at_zero();
    let scheduler = MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    );

    // All 4 canonical finite Radiance animations:
    let finite_kinds = [
        (MotionKind::CodeSpark, 450u64),
        (MotionKind::AgentFlow, 1200u64),
        (MotionKind::ContextBloom, 500u64),
        (MotionKind::StateMorph, 300u64),
    ];

    for (kind, expected_duration_ms) in finite_kinds {
        assert!(kind.is_finite_by_default(), "{kind:?} should be finite");
        let spec = kind.default_spec();
        assert_eq!(
            spec.repeat,
            AnimationRepeat::Once {
                duration_ms: expected_duration_ms
            }
        );

        let handle = scheduler.start(spec);
        assert_eq!(scheduler.active_count(), 1);
        assert!(handle.is_active());
        assert!(scheduler.next_deadline().is_some());

        // Halfway through: still active, progress ~ 0.5.
        clock.advance(Duration::from_millis(expected_duration_ms / 2));
        assert!(scheduler.tick());
        assert_eq!(scheduler.active_count(), 1);
        let mid = handle.sample();
        assert!(!mid.completed);
        assert!((mid.progress - 0.5).abs() < 0.05);

        // Advance past expiry: tick retires and auto-unregisters immediately!
        clock.advance(Duration::from_millis(expected_duration_ms));
        assert!(scheduler.tick());
        assert_eq!(
            scheduler.active_count(),
            0,
            "{kind:?} must auto-unregister upon expiry"
        );
        assert!(!handle.is_active());
        assert!(handle.sample().completed);
        assert_eq!(scheduler.sample(handle.id()), None);
        assert_eq!(scheduler.next_deadline(), None);
        assert!(!scheduler.tick());
    }

    // `CodeSpark` custom duration clamps strictly to 300..=800ms.
    assert_eq!(
        AnimationSpec::code_spark_with_duration(100).repeat,
        AnimationRepeat::Once { duration_ms: 300 }
    );
    assert_eq!(
        AnimationSpec::code_spark_with_duration(2000).repeat,
        AnimationRepeat::Once { duration_ms: 800 }
    );

    // `trigger_once` accepts `Once` and rejects `WhileAlive` (never leaks infinite loops).
    assert!(
        scheduler
            .trigger_once(AnimationSpec::radiant_pulse())
            .is_none()
    );
    let spark_id = scheduler
        .trigger_once(AnimationSpec::code_spark())
        .expect("Once spec accepted by trigger_once");
    assert_eq!(scheduler.active_count(), 1);
    assert!(scheduler.sample(spark_id).is_some());
    clock.advance(Duration::from_millis(450));
    assert!(scheduler.tick());
    assert_eq!(scheduler.active_count(), 0);
    assert_eq!(scheduler.next_deadline(), None);
}

#[test]
fn intensity_modes_serde_parsing_and_live_switching() {
    assert_eq!(MotionIntensity::default(), MotionIntensity::Dynamic);
    for (raw, expected, label) in [
        ("static", MotionIntensity::Static, "Static"),
        ("Minimal", MotionIntensity::Minimal, "Minimal"),
        (" DYNAMIC ", MotionIntensity::Dynamic, "Dynamic"),
        ("cinematic", MotionIntensity::Cinematic, "Cinematic"),
    ] {
        assert_eq!(raw.parse::<MotionIntensity>().unwrap(), expected);
        assert_eq!(expected.label(), label);
        assert_eq!(expected.to_string(), expected.as_str());
        let value = serde_json::to_value(expected).expect("to_value");
        let json = kiana_json::stringify(&value);
        assert_eq!(json, format!("\"{}\"", expected.as_str()));
        let decoded: MotionIntensity = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, expected);
    }
    assert!("turbo".parse::<MotionIntensity>().is_err());

    let clock = FakeClock::at_zero();
    let scheduler = MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    );

    // Use no preferred interval so we observe raw tier FPS caps directly.
    let raw_spec = AnimationSpec {
        kind: AnimationKind::AuroraProgress,
        repeat: AnimationRepeat::WhileAlive { period_ms: 1000 },
        min_intensity: MotionIntensity::Minimal,
        preferred_interval_ms: None,
    };
    let handle = scheduler.start(raw_spec);

    // Dynamic (LocalTrueColor) -> 20 FPS = 50ms interval.
    assert_eq!(scheduler.next_deadline(), Some(Duration::from_millis(50)));

    // Live switch to Cinematic -> 30 FPS = 33.33ms interval without restart.
    scheduler.set_intensity(MotionIntensity::Cinematic);
    assert_eq!(scheduler.effective_intensity(), MotionIntensity::Cinematic);
    let cinematic_ms = scheduler.next_deadline_ms().expect("cinematic deadline");
    assert!((cinematic_ms - (1000.0 / 30.0)).abs() < 0.01);

    // Live switch to Minimal -> 8 FPS = 125ms interval.
    scheduler.set_intensity(MotionIntensity::Minimal);
    assert_eq!(scheduler.effective_intensity(), MotionIntensity::Minimal);
    assert_eq!(scheduler.next_deadline(), Some(Duration::from_millis(125)));

    // ContextBloom requires min_intensity = Dynamic -> zero wakeups in Minimal mode.
    let bloom = scheduler.start(AnimationSpec::context_bloom());
    assert_eq!(bloom.sample().progress, 0.0);

    // Live switch to Static -> ZERO wakeups, progress always 0.0.
    scheduler.set_intensity(MotionIntensity::Static);
    assert_eq!(scheduler.effective_intensity(), MotionIntensity::Static);
    assert_eq!(scheduler.next_deadline(), None);
    assert_eq!(scheduler.next_deadline_ms(), None);
    clock.advance(Duration::from_millis(300));
    assert!(!scheduler.tick());
    assert_eq!(handle.sample().progress, 0.0);

    // Live switch back to Dynamic -> resumes without needing handle recreation!
    scheduler.set_intensity(MotionIntensity::Dynamic);
    assert!(scheduler.next_deadline().is_some());
    assert!(scheduler.tick());
    assert!(handle.sample().progress > 0.0);
}

#[test]
fn env_degradation_for_ssh_tmux_dumb_nocolor_reduced_motion_and_user_override() {
    // 1. SSH auto-degrades Dynamic/Cinematic to Minimal (8 FPS = 125ms, no gradient sweeps).
    let ssh_env = env_from(&[
        ("SSH_CONNECTION", "10.0.0.1 52222 10.0.0.2 22"),
        ("TERM", "xterm-256color"),
        ("COLORTERM", "truecolor"),
    ]);
    assert_eq!(ssh_env.transport, TransportEnvironment::SshRemote);
    let ssh_budget = ssh_env.resolve(MotionIntensity::Cinematic);
    assert_eq!(ssh_budget.effective_intensity, MotionIntensity::Minimal);
    assert_eq!(ssh_budget.max_fps, 8);
    assert_eq!(ssh_budget.min_interval_ms, Some(125.0));
    assert!(!ssh_budget.allow_gradient);
    assert!(!ssh_budget.overridden);

    // 2. tmux auto-degrades to Minimal (10 FPS = 100ms), or Dynamic (16 FPS) with KIANA_MOTION_ALLOW_MUX=1.
    let tmux_env = env_from(&[
        ("TMUX", "/tmp/tmux-1000/default,123,0"),
        ("TERM", "tmux-256color"),
    ]);
    assert_eq!(tmux_env.transport, TransportEnvironment::Multiplexer);
    let tmux_budget = tmux_env.resolve(MotionIntensity::Dynamic);
    assert_eq!(tmux_budget.effective_intensity, MotionIntensity::Minimal);
    assert_eq!(tmux_budget.max_fps, 10);
    assert_eq!(tmux_budget.min_interval_ms, Some(100.0));

    let tmux_allow = env_from(&[
        ("TMUX", "/tmp/tmux-1000/default,123,0"),
        ("TERM", "tmux-256color"),
        ("KIANA_MOTION_ALLOW_MUX", "1"),
    ]);
    let tmux_allow_budget = tmux_allow.resolve(MotionIntensity::Cinematic);
    assert_eq!(
        tmux_allow_budget.effective_intensity,
        MotionIntensity::Dynamic
    );
    assert_eq!(tmux_allow_budget.max_fps, 16);

    // 3. Explicit user override (`KIANA_MOTION=dynamic` / `cinematic`) beats SSH & tmux auto-degradation!
    let ssh_override_env = env_from(&[
        ("SSH_CONNECTION", "10.0.0.1 52222 10.0.0.2 22"),
        ("TERM", "xterm-256color"),
        ("KIANA_MOTION", "dynamic"),
    ]);
    let ssh_override = ssh_override_env.resolve(MotionIntensity::Dynamic);
    assert_eq!(ssh_override.effective_intensity, MotionIntensity::Dynamic);
    assert_eq!(ssh_override.max_fps, 20);
    assert!(ssh_override.overridden);

    // Programmatic explicit override on MotionScheduler also beats SSH auto-degradation.
    let clock = FakeClock::at_zero();
    let ssh_scheduler = MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::SshRemote,
    );
    assert_eq!(
        ssh_scheduler.effective_intensity(),
        MotionIntensity::Minimal
    );
    ssh_scheduler.set_explicit_override(Some(MotionIntensity::Dynamic));
    assert_eq!(
        ssh_scheduler.effective_intensity(),
        MotionIntensity::Dynamic
    );
    ssh_scheduler.set_explicit_override(None);
    assert_eq!(
        ssh_scheduler.effective_intensity(),
        MotionIntensity::Minimal
    );

    // 4. TERM=dumb forces Static even with KIANA_MOTION=cinematic.
    let dumb_env = env_from(&[("TERM", "dumb"), ("KIANA_MOTION", "cinematic")]);
    let dumb_budget = dumb_env.resolve(MotionIntensity::Cinematic);
    assert_eq!(dumb_budget.effective_intensity, MotionIntensity::Static);
    assert_eq!(dumb_budget.max_fps, 0);
    assert!(dumb_budget.ascii_only);
    assert!(!dumb_budget.allow_color);

    // 5. KIANA_REDUCED_MOTION / KIANA_ACCESSIBLE force Static even with KIANA_MOTION=cinematic.
    for (var, val) in [
        ("KIANA_REDUCED_MOTION", "1"),
        ("KIANA_ACCESSIBLE", "1"),
        ("PREFERS_REDUCED_MOTION", "true"),
        ("REDUCED_MOTION", "1"),
    ] {
        let reduced_env = env_from(&[
            (var, val),
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("KIANA_MOTION", "cinematic"),
        ]);
        let budget = reduced_env.resolve(MotionIntensity::Cinematic);
        assert_eq!(
            budget.effective_intensity,
            MotionIntensity::Static,
            "{var}={val} must force Static"
        );
        assert_eq!(budget.max_fps, 0);
    }

    // 6. NO_COLOR on TTY keeps monochrome glyph cadence at Minimal (8 FPS) with allow_color = false.
    let nocolor_env = env_from(&[("NO_COLOR", "1"), ("TERM", "xterm-256color")]);
    let nocolor_budget = nocolor_env.resolve(MotionIntensity::Dynamic);
    assert_eq!(nocolor_budget.effective_intensity, MotionIntensity::Minimal);
    assert_eq!(nocolor_budget.max_fps, 8);
    assert!(!nocolor_budget.allow_color);
    assert!(!nocolor_budget.allow_gradient);

    // 7. Local256Or16 caps Cinematic to Dynamic (16 FPS).
    let local256 = env_from(&[("TERM", "xterm-256color")]);
    assert_eq!(local256.transport, TransportEnvironment::Local256Or16);
    let local256_budget = local256.resolve(MotionIntensity::Cinematic);
    assert_eq!(
        local256_budget.effective_intensity,
        MotionIntensity::Dynamic
    );
    assert_eq!(local256_budget.max_fps, 16);
}

#[test]
fn backpressure_drops_stale_frames_and_backs_off_cadence() {
    let clock = FakeClock::at_zero();
    let scheduler = MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    );

    let spec = AnimationSpec {
        kind: AnimationKind::AuroraProgress,
        repeat: AnimationRepeat::WhileAlive { period_ms: 1000 },
        min_intensity: MotionIntensity::Minimal,
        preferred_interval_ms: Some(50),
    };
    let handle = scheduler.start(spec);
    assert_eq!(scheduler.next_deadline(), Some(Duration::from_millis(50)));

    // Simulate event loop stall of 500ms (10 frames elapsed at 50ms cadence).
    // Must coalesce into a SINGLE tick, drop 9 stale intermediate frames, and NEVER queue a burst!
    clock.advance(Duration::from_millis(500));
    assert!(scheduler.tick(), "single catch-up tick fires");
    assert_eq!(
        scheduler.dropped_frames(),
        9,
        "9 expired intermediate frames must be dropped"
    );
    assert!(
        !scheduler.tick(),
        "immediate second tick must return false (no burst queue)"
    );
    assert!(
        (handle.sample().progress - 0.5).abs() < 1e-6,
        "phase stays analytically locked to wall clock with zero drift"
    );
    assert_eq!(scheduler.next_deadline_ms(), Some(550.0));

    // Measured flush backpressure (SPEC §2.4): 2 slow flushes (>12ms) double interval;
    // 3 fast flushes (<8ms) recover normal cadence.
    assert!(!scheduler.is_backpressured());
    scheduler.record_frame_flush(18.0);
    assert!(!scheduler.is_backpressured());
    scheduler.record_frame_flush(20.0);
    assert!(scheduler.is_backpressured());
    // 50ms * 2 = 100ms from last_tick_ms (500.0) -> 600.0ms!
    assert_eq!(scheduler.next_deadline_ms(), Some(600.0));

    // 3 consecutive fast flushes restore 50ms interval.
    scheduler.record_frame_flush(4.0);
    scheduler.record_frame_flush(3.0);
    assert!(scheduler.is_backpressured());
    scheduler.record_frame_flush(2.0);
    assert!(!scheduler.is_backpressured());
    assert_eq!(scheduler.next_deadline_ms(), Some(550.0));

    // Explicit `notify_backpressure()` engages backoff immediately.
    scheduler.notify_backpressure();
    assert!(scheduler.is_backpressured());
    assert_eq!(scheduler.next_deadline_ms(), Some(600.0));
}

#[test]
fn dirty_regions_and_areas_coalesce_cleanly() {
    let clock = FakeClock::at_zero();
    let scheduler = MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    );

    let a1 = DirtyArea::new(2, 1, 10, 1);
    let a2 = DirtyArea::new(8, 2, 12, 2);
    let _h1 = scheduler.start_with_area(AnimationSpec::radiant_pulse(), a1);
    let _h2 = scheduler.start_with_area(AnimationSpec::aurora_progress(), a2);
    let _h3 = scheduler.start_in_region(AnimationSpec::code_spark(), MotionRegion::PulseBar);
    let _h4 = scheduler.start_in_region(AnimationSpec::state_morph(), MotionRegion::PulseBar);

    // Duplicate logical regions coalesce into a single entry.
    let regions = scheduler.dirty_regions();
    assert_eq!(
        regions
            .iter()
            .filter(|r| **r == MotionRegion::PulseBar)
            .count(),
        1
    );

    // Rect areas coalesce into minimal bounding box (x: 2..20 => w=18, y: 1..4 => h=3).
    let coalesced = scheduler.take_dirty_area().expect("coalesced rect area");
    assert_eq!(coalesced, DirtyArea::new(2, 1, 18, 3));
    assert_eq!(scheduler.take_dirty_area(), None);

    // Non-rect logical regions remain available for take_dirty_regions.
    assert_eq!(scheduler.take_dirty_regions(), vec![MotionRegion::PulseBar]);
    assert!(!scheduler.has_dirty());
}

#[test]
fn aurora_progress_agent_flow_spinner_and_color_helpers_respect_ascii_and_nocolor() {
    // 1. interpolate_rgb & 4-stop Radiance Prism gradient
    let violet = RADIANCE_PRISM_STOPS[0].1;
    let mint = RADIANCE_PRISM_STOPS[3].1;
    assert_eq!(interpolate_rgb(violet, mint, 0.0), violet);
    assert_eq!(interpolate_rgb(violet, mint, 1.0), mint);
    assert_eq!(
        interpolate_rgb(
            RgbColor {
                r: 0,
                g: 100,
                b: 200
            },
            RgbColor {
                r: 100,
                g: 200,
                b: 0
            },
            0.5
        ),
        RgbColor {
            r: 50,
            g: 150,
            b: 100
        }
    );
    assert_eq!(sample_prism_gradient(0.0), RADIANCE_PRISM_STOPS[0].1);
    assert_eq!(sample_prism_gradient(1.0), RADIANCE_PRISM_STOPS[3].1);
    assert!((ease_out_cubic(0.0) - 0.0).abs() < 1e-6);
    assert!((ease_out_cubic(1.0) - 1.0).abs() < 1e-6);
    assert!((ease_pulse_sine(0.5) - 1.0).abs() < 1e-6);

    let dynamic_sample = MotionSample {
        progress: 0.25,
        cycle: 0,
        completed: false,
        effective_intensity: MotionIntensity::Dynamic,
    };
    let static_sample = MotionSample {
        progress: 0.0,
        cycle: 0,
        completed: false,
        effective_intensity: MotionIntensity::Static,
    };

    // 2. AuroraProgress: determinate (total known) vs indeterminate (unknown, NEVER fabricates %)
    let ctx_truecolor = MotionRenderContext {
        intensity: MotionIntensity::Dynamic,
        color_mode: MotionColorMode::Truecolor,
        ascii_only: false,
    };
    let ctx_nocolor = MotionRenderContext {
        intensity: MotionIntensity::Dynamic,
        color_mode: MotionColorMode::NoColor,
        ascii_only: false,
    };
    let ctx_ascii_nocolor = MotionRenderContext {
        intensity: MotionIntensity::Dynamic,
        color_mode: MotionColorMode::NoColor,
        ascii_only: true,
    };

    // Determinate 50% at width 8
    let det_tc = render_aurora_progress(Some(0.5), dynamic_sample, 8, ctx_truecolor);
    assert!(det_tc.contains("\x1b[38;2;"), "TrueColor 4-stop RGB SGR");
    assert_eq!(visible_width(&det_tc), 8);
    assert_eq!(strip_terminal_sequences(&det_tc), "━━━━────");

    let det_nc = render_aurora_progress(Some(0.5), dynamic_sample, 8, ctx_nocolor);
    assert!(!det_nc.contains('\x1b'), "NoColor must emit zero ANSI");
    assert_eq!(det_nc, "━━━━────");

    let det_ascii = render_aurora_progress(Some(0.5), dynamic_sample, 8, ctx_ascii_nocolor);
    assert!(det_ascii.is_ascii());
    assert!(!det_ascii.contains('\x1b'));
    assert_eq!(det_ascii, "####----");

    // Indeterminate (total unknown): NEVER fabricates `%`, moves smoothly with phase!
    let indet_0 = render_aurora_progress(
        None,
        MotionSample {
            progress: 0.0,
            ..dynamic_sample
        },
        12,
        ctx_nocolor,
    );
    let indet_mid = render_aurora_progress(
        None,
        MotionSample {
            progress: 0.5,
            ..dynamic_sample
        },
        12,
        ctx_nocolor,
    );
    assert_eq!(visible_width(&indet_0), 12);
    assert_eq!(visible_width(&indet_mid), 12);
    assert!(
        !indet_0.contains('%'),
        "indeterminate bar must NEVER fabricate %"
    );
    assert!(!indet_mid.contains('%'));
    assert_ne!(
        indet_0, indet_mid,
        "indeterminate indicator advances with phase"
    );

    let indet_ascii = render_aurora_progress(None, dynamic_sample, 12, ctx_ascii_nocolor);
    assert!(indet_ascii.is_ascii());
    assert!(!indet_ascii.contains('%'));
    assert_eq!(visible_width(&indet_ascii), 12);
    assert!(indet_ascii.contains('='));

    // 3. AgentFlow: `PM ───✦─────› Worker` (Unicode) and `PM ---*-----> Worker` (ASCII)
    let flow_unicode = render_agent_flow(
        "PM",
        "Worker",
        MotionSample {
            progress: 0.375,
            ..dynamic_sample
        },
        10,
        ctx_nocolor,
    );
    assert_eq!(flow_unicode, "PM ───✦─────› Worker");

    let flow_ascii = render_agent_flow(
        "PM",
        "Worker",
        MotionSample {
            progress: 0.375,
            ..dynamic_sample
        },
        10,
        ctx_ascii_nocolor,
    );
    assert!(flow_ascii.is_ascii());
    assert_eq!(flow_ascii, "PM ---*-----> Worker");

    // Completed AgentFlow settles cleanly with no in-flight particle.
    let flow_done = render_agent_flow(
        "PM",
        "Worker",
        MotionSample {
            progress: 1.0,
            completed: true,
            ..dynamic_sample
        },
        10,
        ctx_nocolor,
    );
    assert_eq!(flow_done, "PM ─────────› Worker");
    assert!(!flow_done.contains('✦'));

    // 4. RadiantSpinner & PulseGlyph: never whole-screen blink (`\x1b[5m`), respects Static/NoColor/ASCII.
    let spinner_tc = render_radiant_spinner(dynamic_sample, violet, mint, ctx_truecolor);
    assert!(!spinner_tc.contains("\x1b[5m"), "must never emit blink SGR");
    assert!(spinner_tc.contains("\x1b[38;2;"));

    let spinner_static = render_radiant_spinner(
        static_sample,
        violet,
        mint,
        MotionRenderContext {
            intensity: MotionIntensity::Static,
            color_mode: MotionColorMode::NoColor,
            ascii_only: false,
        },
    );
    assert_eq!(spinner_static, "◌");

    let spinner_static_ascii = render_radiant_spinner(
        static_sample,
        violet,
        mint,
        MotionRenderContext {
            intensity: MotionIntensity::Static,
            color_mode: MotionColorMode::NoColor,
            ascii_only: true,
        },
    );
    assert_eq!(spinner_static_ascii, "*");

    let pulse_ascii = render_radiant_pulse_glyph(dynamic_sample, violet, mint, ctx_ascii_nocolor);
    assert!(pulse_ascii.is_ascii());
    assert!(!pulse_ascii.contains('\x1b'));

    // 5. CodeSpark, ContextBloom, StateMorph helpers
    let spark_nc = render_code_spark("main.rs", dynamic_sample, violet, mint, ctx_nocolor);
    assert_eq!(spark_nc, "main.rs");
    let spark_tc = render_code_spark("main.rs", dynamic_sample, violet, mint, ctx_truecolor);
    assert!(spark_tc.contains("main.rs") && spark_tc.contains("\x1b[38;2;"));

    let bloom_mid = interpolate_context_bloom(0.2, 0.8, dynamic_sample);
    assert!(bloom_mid > 0.2 && bloom_mid < 0.8);
    assert_eq!(interpolate_context_bloom(0.2, 0.8, static_sample), 0.8);

    let morph_settled = render_state_morph(
        "▶",
        "✓",
        violet,
        mint,
        MotionSample {
            progress: 1.0,
            completed: true,
            ..dynamic_sample
        },
        ctx_nocolor,
    );
    assert_eq!(morph_settled, "✓");
}

#[test]
fn loader_integrates_with_motion_scheduler_fake_clock_and_intensity() {
    let clock = FakeClock::at_zero();
    let scheduler = MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    );

    let mut loader = Loader::new(
        None,
        identity_style(),
        identity_style(),
        "Thinking...",
        Some(LoaderIndicatorOptions {
            frames: Some(vec!["A".into(), "B".into(), "C".into(), "D".into()]),
            interval_ms: Some(100.0),
        }),
    );
    loader.attach_motion_scheduler(scheduler.clone());
    assert_eq!(scheduler.active_count(), 1);
    assert!(loader.has_active_motion_handle());
    assert_eq!(loader.get_rendered_indicator(), "A");

    // Advance FakeClock deterministically without thread::sleep!
    clock.advance(Duration::from_millis(100));
    assert!(loader.tick_motion());
    assert_eq!(loader.get_rendered_indicator(), "B");

    clock.advance(Duration::from_millis(200));
    assert_eq!(loader.get_rendered_indicator(), "D");

    // Live switch scheduler to Static -> zero wakeups, loader freezes cleanly!
    scheduler.set_intensity(MotionIntensity::Static);
    assert_eq!(loader.motion_intensity(), MotionIntensity::Static);
    assert_eq!(scheduler.next_deadline(), None);

    // Direct set_motion_intensity(Static) on default spinner loader renders static `◌` and cancels handle.
    let mut default_loader =
        Loader::new(None, identity_style(), identity_style(), "Loading...", None);
    scheduler.set_intensity(MotionIntensity::Dynamic);
    default_loader.attach_motion_scheduler(scheduler.clone());
    default_loader.set_motion_intensity(MotionIntensity::Static);
    assert!(!default_loader.has_active_motion_handle());
    assert_eq!(default_loader.get_rendered_indicator(), "◌");

    // Stopping loader immediately cancels its scheduler handle -> zero idle wakeups!
    loader.stop();
    assert_eq!(scheduler.active_count(), 0);
    assert_eq!(scheduler.next_deadline(), None);
}

#[test]
fn countdown_timer_and_flash_integrate_with_motion_scheduler_and_fake_clock() {
    let clock = FakeClock::at_zero();
    let scheduler = MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    );

    // 1. CountdownTimer deterministic progression + zero lingering handles after expiry.
    let ticks: Rc<RefCell<Vec<f64>>> = Rc::new(RefCell::new(Vec::new()));
    let expired = Rc::new(Cell::new(false));
    let t_sink = Rc::clone(&ticks);
    let e_sink = Rc::clone(&expired);

    let mut countdown = CountdownTimer::new(
        2000.0,
        None,
        Box::new(move |secs| t_sink.borrow_mut().push(secs)),
        Box::new(move || e_sink.set(true)),
    );
    countdown.attach_motion_scheduler(scheduler.clone());
    assert_eq!(scheduler.active_count(), 1);
    assert_eq!(countdown.next_deadline_ms(), Some(1000.0));

    clock.advance(Duration::from_millis(500));
    assert!(!countdown.poll_motion());
    assert_eq!(countdown.remaining_seconds(), 2.0);

    clock.advance(Duration::from_millis(500));
    assert!(countdown.poll_motion());
    assert_eq!(countdown.remaining_seconds(), 1.0);
    assert!(!expired.get());

    // Switching to Static removes decorative scheduler handle while functional expiry still works!
    countdown.set_motion_intensity(MotionIntensity::Static);
    assert_eq!(scheduler.active_count(), 0);
    clock.advance(Duration::from_millis(1000));
    assert!(countdown.poll_motion());
    assert!(expired.get());
    assert!(countdown.is_disposed());
    assert_eq!(countdown.next_deadline_ms(), None);
    assert_eq!(*ticks.borrow(), vec![2.0, 1.0, 0.0]);

    // 2. AltScreenFlashContainer deterministic expiry + auto-unregistering Once handles.
    let renders = Rc::new(Cell::new(0));
    let r_sink = Rc::clone(&renders);
    let mut flash = AltScreenFlashContainer::with_scheduler(
        Rc::new(move || r_sink.set(r_sink.get() + 1)),
        scheduler.clone(),
    );

    flash.flash("Copied to clipboard", Some(500.0));
    assert_eq!(renders.get(), 1);
    assert_eq!(flash.len(), 1);
    assert_eq!(scheduler.active_count(), 1);
    assert_eq!(flash.next_deadline_ms(), Some(clock.now_ms() + 500.0));
    assert_eq!(flash.render(40).len(), 1);

    // Advance 499ms -> still visible.
    clock.advance(Duration::from_millis(499));
    assert!(!flash.settle_expired());
    assert_eq!(flash.len(), 1);

    // Advance 1ms -> expired, removed on render, scheduler Once handle retired!
    clock.advance(Duration::from_millis(1));
    assert!(scheduler.tick());
    assert_eq!(scheduler.active_count(), 0);
    assert_eq!(scheduler.next_deadline(), None);
    assert!(flash.render(40).is_empty());
    assert!(flash.is_empty());

    // In Static mode, flash still displays and expires without scheduling motion wakeups.
    flash.set_motion_intensity(MotionIntensity::Static);
    flash.flash("Static notice", Some(300.0));
    assert_eq!(scheduler.active_count(), 0);
    assert_eq!(scheduler.next_deadline(), None);
    assert_eq!(flash.render(40).len(), 1);
    clock.advance(Duration::from_millis(300));
    assert!(flash.settle_expired());
    assert!(flash.is_empty());
}

/// Deterministic mock terminal that advances an injected `FakeClock` by `write_delay_ms`
/// whenever `write()` flushes a frame, enabling zero-sleep backpressure verification.
struct TimedMockTerminal {
    columns: usize,
    rows: usize,
    clock: FakeClock,
    write_delay_ms: Rc<Cell<f64>>,
    writes: Rc<RefCell<Vec<String>>>,
}

impl TimedMockTerminal {
    fn new(
        columns: usize,
        rows: usize,
        clock: FakeClock,
    ) -> (Self, Rc<Cell<f64>>, Rc<RefCell<Vec<String>>>) {
        let write_delay_ms = Rc::new(Cell::new(0.0));
        let writes = Rc::new(RefCell::new(Vec::new()));
        (
            Self {
                columns,
                rows,
                clock,
                write_delay_ms: Rc::clone(&write_delay_ms),
                writes: Rc::clone(&writes),
            },
            write_delay_ms,
            writes,
        )
    }
}

impl Terminal for TimedMockTerminal {
    fn start(&mut self, _on_input: Box<dyn FnMut(&str)>, _on_resize: Box<dyn FnMut()>) {}
    fn stop(&mut self) {}
    fn drain_input(
        &mut self,
        _max_ms: u64,
        _idle_ms: u64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'static>> {
        Box::pin(async {})
    }
    fn write(&mut self, data: &str) {
        let delay = self.write_delay_ms.get();
        if delay > 0.0 {
            self.clock.advance_ms(delay);
        }
        self.writes.borrow_mut().push(data.to_string());
    }
    fn columns(&self) -> usize {
        self.columns
    }
    fn rows(&self) -> usize {
        self.rows
    }
    fn kitty_protocol_active(&self) -> bool {
        false
    }
    fn move_by(&mut self, _lines: isize) {}
    fn hide_cursor(&mut self) {}
    fn show_cursor(&mut self) {}
    fn clear_line(&mut self) {}
    fn clear_from_cursor(&mut self) {}
    fn clear_screen(&mut self) {}
    fn set_title(&mut self, _title: &str) {}
    fn set_progress(&mut self, _active: bool) {}
    fn set_program_status(&mut self, _status: &ProgramStatus) {}
}

struct FrameCounterComponent {
    clock: FakeClock,
}

impl Component for FrameCounterComponent {
    fn render(&mut self, _width: usize) -> Vec<String> {
        vec![format!("frame@{:.1}ms", self.clock.now_ms())]
    }
}

#[test]
fn tui_base_integrates_motion_scheduler_deadlines_and_idle_gating() {
    let clock = FakeClock::at_zero();
    let (terminal, _write_delay, _writes) = TimedMockTerminal::new(80, 24, clock.clone());
    let mut base = TuiBase::new(Box::new(terminal), None, None);

    // Default scheduler starts idle with zero wakeups.
    assert_eq!(base.motion_scheduler().active_count(), 0);
    assert_eq!(base.motion_next_deadline_ms(), None);

    let scheduler = Rc::new(MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    ));
    base.set_motion_scheduler(Rc::clone(&scheduler));
    assert!(Rc::ptr_eq(&base.motion_scheduler(), &scheduler));

    base.start();
    base.begin_render_now(false);

    // Idle state: zero spurious deadlines or redraws.
    assert_eq!(base.motion_next_deadline_ms(), None);
    assert_eq!(base.render_decision(), RenderDecision::Idle);
    assert!(!base.take_render_decision_now());

    // Start a visible 50ms animation -> exact deadline and RenderDecision::Wait(50.0).
    let spec = AnimationSpec {
        kind: AnimationKind::RadiantPulse,
        repeat: AnimationRepeat::WhileAlive { period_ms: 1000 },
        min_intensity: MotionIntensity::Minimal,
        preferred_interval_ms: Some(50),
    };
    let handle = scheduler.start(spec);
    assert_eq!(base.motion_next_deadline_ms(), Some(50));
    assert_eq!(base.render_decision(), RenderDecision::Wait(50.0));
    assert!(!base.take_render_decision_now());

    // Partial clock advance updates remaining deadline deterministically.
    clock.advance(Duration::from_millis(20));
    assert_eq!(base.motion_next_deadline_ms(), Some(30));
    assert_eq!(base.render_decision(), RenderDecision::Wait(30.0));

    // Hidden scheduler -> None deadline & Idle decision (zero spurious redraws).
    scheduler.set_visible(false);
    assert_eq!(base.motion_next_deadline_ms(), None);
    assert_eq!(base.render_decision(), RenderDecision::Idle);
    clock.advance(Duration::from_secs(5));
    assert_eq!(base.motion_next_deadline_ms(), None);
    assert_eq!(base.render_decision(), RenderDecision::Idle);

    // Resuming visibility restores exact remaining deadline (30ms).
    scheduler.set_visible(true);
    assert_eq!(base.motion_next_deadline_ms(), Some(30));
    assert_eq!(base.render_decision(), RenderDecision::Wait(30.0));

    // Reaching deadline -> 0ms remaining and RenderDecision::Now.
    clock.advance(Duration::from_millis(30));
    assert_eq!(base.motion_next_deadline_ms(), Some(0));
    assert_eq!(base.render_decision(), RenderDecision::Now);

    // Consuming render decision ticks scheduler and advances to next 50ms frame.
    assert!(base.take_render_decision_now());
    assert_eq!(base.motion_next_deadline_ms(), Some(50));
    assert_eq!(base.render_decision(), RenderDecision::Wait(50.0));

    // Stopping TuiBase suppresses wakeups even while handle is still alive.
    base.stop(TuiStopOptions::default());
    assert_eq!(base.motion_next_deadline_ms(), None);
    assert_eq!(base.render_decision(), RenderDecision::Idle);

    // Dropping handle leaves scheduler completely idle.
    drop(handle);
    assert_eq!(scheduler.active_count(), 0);
    assert_eq!(scheduler.next_deadline_ms(), None);
}

#[test]
fn tui_alt_screen_integrates_motion_deadlines_visibility_and_flush_backpressure() {
    let clock = FakeClock::at_zero();
    let (terminal, write_delay_ms, _writes) = TimedMockTerminal::new(40, 10, clock.clone());
    let mut tui = TuiAltScreen::new(
        Box::new(terminal),
        None,
        None,
        TuiAltScreenOptions::default(),
    );
    let scheduler = Rc::new(MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    ));
    tui.set_motion_scheduler(Rc::clone(&scheduler));
    tui.add_child(Box::new(FrameCounterComponent {
        clock: clock.clone(),
    }));
    tui.start();
    tui.render_now(false);

    // Idle alt-screen: no motion deadline, RenderDecision::Idle.
    assert_eq!(tui.motion_next_deadline_ms(), None);
    assert_eq!(tui.render_decision(), RenderDecision::Idle);

    // Active visible 50ms animation -> exact 50ms wakeup in TuiAltScreen::render_decision().
    let spec = AnimationSpec {
        kind: AnimationKind::AuroraProgress,
        repeat: AnimationRepeat::WhileAlive { period_ms: 1000 },
        min_intensity: MotionIntensity::Minimal,
        preferred_interval_ms: Some(50),
    };
    let handle = scheduler.start(spec);
    assert_eq!(tui.motion_next_deadline_ms(), Some(50));
    assert_eq!(tui.render_decision(), RenderDecision::Wait(50.0));

    // Terminal focus loss pauses motion scheduling (zero wakeups while unfocused).
    tui.handle_terminal_input("\x1b[O");
    assert_eq!(tui.motion_next_deadline_ms(), None);
    assert_eq!(tui.render_decision(), RenderDecision::Idle);
    tui.handle_terminal_input("\x1b[I");
    assert_eq!(tui.motion_next_deadline_ms(), Some(50));
    assert_eq!(tui.render_decision(), RenderDecision::Wait(50.0));

    // Simulate slow terminal flush (20ms > 12ms threshold) on 2 consecutive frames:
    // Frame 1 at t=50ms -> writes 20ms (t -> 70ms), records flush (1/2 slow).
    write_delay_ms.set(20.0);
    clock.advance(Duration::from_millis(50));
    assert_eq!(tui.render_decision(), RenderDecision::Now);
    assert!(tui.take_render_decision_now());
    tui.render_now(false);
    assert!(!scheduler.is_backpressured());
    // last_tick_ms = 50.0, interval = 50.0, now = 70.0 -> 30ms remaining.
    assert_eq!(tui.motion_next_deadline_ms(), Some(30));

    // Frame 2 at t=100ms -> writes 20ms (t -> 120ms), records 2nd slow flush -> backpressure engaged!
    clock.advance(Duration::from_millis(30));
    assert_eq!(tui.render_decision(), RenderDecision::Now);
    assert!(tui.take_render_decision_now());
    tui.render_now(false);
    assert!(
        scheduler.is_backpressured(),
        "2 consecutive slow alt-screen flushes (>12ms) must engage backpressure backoff"
    );
    // Interval doubled 50ms -> 100ms: last_tick_ms = 100.0, deadline = 200.0, now = 120.0 -> 80ms remaining.
    assert_eq!(scheduler.next_deadline_ms(), Some(200.0));
    assert_eq!(tui.motion_next_deadline_ms(), Some(80));
    assert_eq!(tui.render_decision(), RenderDecision::Wait(80.0));

    // Simulate a severe terminal stall (350ms flush) followed by catch-up frame:
    // Expired intermediate frames must be dropped cleanly without queueing bursts!
    write_delay_ms.set(350.0);
    clock.advance(Duration::from_millis(80)); // t = 200ms
    assert!(tui.take_render_decision_now());
    tui.render_now(false); // flushes 350ms -> t = 550ms, last_tick_ms = 200ms, deadline = 300ms <= 550ms
    assert_eq!(tui.render_decision(), RenderDecision::Now);

    write_delay_ms.set(2.0);
    assert!(tui.take_render_decision_now());
    tui.render_now(false);
    assert!(
        scheduler.dropped_frames() >= 2,
        "stalled terminal flush must drop expired intermediate frames, got {}",
        scheduler.dropped_frames()
    );
    // No queued burst: immediately after catch-up frame, decision is Wait (not Now).
    assert!(matches!(tui.render_decision(), RenderDecision::Wait(_)));

    // After the 350ms spike, EWMA takes 2 fast flushes to decay below 12ms and then
    // 3 consecutive fast flushes (<8ms) clear backpressure (5 fast flushes total; 1 already ran).
    for _ in 0..4 {
        let wait_ms = tui.motion_next_deadline_ms().expect("active wait");
        clock.advance(Duration::from_millis(wait_ms));
        assert!(tui.take_render_decision_now());
        tui.render_now(false);
    }
    assert!(
        !scheduler.is_backpressured(),
        "fast flushes (<8ms) after EWMA recovery must clear backpressure"
    );
    // Cadence restored to 50ms: last_tick_ms + 50ms minus the 2ms flush => 48ms remaining.
    assert_eq!(tui.motion_next_deadline_ms(), Some(48));

    // Dropping animation handle restores zero idle wakeups.
    drop(handle);
    assert_eq!(tui.motion_next_deadline_ms(), None);
    assert_eq!(tui.render_decision(), RenderDecision::Idle);
    tui.stop(TuiStopOptions::default());
}

#[test]
fn tui_main_screen_integrates_motion_scheduling_and_flush_backpressure() {
    let clock = FakeClock::at_zero();
    let (terminal, write_delay_ms, _writes) = TimedMockTerminal::new(40, 10, clock.clone());
    let mut tui = TuiMainScreen::new(Box::new(terminal));
    let scheduler = Rc::new(MotionScheduler::new(
        clock.as_motion_clock(),
        MotionIntensity::Dynamic,
        TransportEnvironment::LocalTrueColor,
    ));
    tui.set_motion_scheduler(Rc::clone(&scheduler));
    tui.add_child(Box::new(FrameCounterComponent {
        clock: clock.clone(),
    }));
    tui.start();
    tui.render_now(false);

    // Idle main-screen: zero deadlines, flush_pending_render is a no-op.
    assert_eq!(tui.motion_next_deadline_ms(), None);
    assert_eq!(tui.render_decision(), RenderDecision::Idle);
    assert!(!tui.flush_pending_render());

    let spec = AnimationSpec {
        kind: AnimationKind::RadiantPulse,
        repeat: AnimationRepeat::WhileAlive { period_ms: 1000 },
        min_intensity: MotionIntensity::Minimal,
        preferred_interval_ms: Some(50),
    };
    let handle = scheduler.start(spec);
    assert_eq!(tui.motion_next_deadline_ms(), Some(50));
    assert_eq!(tui.render_decision(), RenderDecision::Wait(50.0));
    assert!(!tui.flush_pending_render());

    // Two slow main-screen flushes (25ms each) engage backpressure backoff automatically.
    write_delay_ms.set(25.0);
    clock.advance(Duration::from_millis(50)); // t = 50ms
    assert_eq!(tui.render_decision(), RenderDecision::Now);
    assert!(tui.flush_pending_render()); // t -> 75ms
    assert!(!scheduler.is_backpressured());

    clock.advance(Duration::from_millis(25)); // t = 100ms
    assert_eq!(tui.render_decision(), RenderDecision::Now);
    assert!(tui.flush_pending_render()); // t -> 125ms
    assert!(
        scheduler.is_backpressured(),
        "2 consecutive slow main-screen flushes must trigger backpressure"
    );
    // Backed-off cadence: 100ms from last_tick_ms=100.0 -> deadline=200.0 (75ms left from t=125ms).
    assert_eq!(scheduler.next_deadline_ms(), Some(200.0));
    assert_eq!(tui.motion_next_deadline_ms(), Some(75));

    // Stall past multiple intervals -> single flush drops stale frames with no burst queue.
    write_delay_ms.set(0.0);
    clock.advance(Duration::from_millis(375)); // t = 500ms (400ms since last_tick_ms=100ms => 4 steps => 3 dropped)
    assert!(tui.flush_pending_render());
    assert_eq!(scheduler.dropped_frames(), 3);
    assert!(!tui.flush_pending_render());

    // Dropping animation handle restores zero idle wakeups.
    drop(handle);
    assert_eq!(tui.motion_next_deadline_ms(), None);
    assert_eq!(tui.render_decision(), RenderDecision::Idle);
    tui.stop(TuiStopOptions::default());
}
