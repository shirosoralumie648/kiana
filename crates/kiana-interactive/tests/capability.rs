use kiana_interactive::workbench::operations;

use operations::{
    capability::{
        ColorDepth, LayoutMode, TerminalCapabilityMatrix, TerminalLevel, TerminalProbe,
        TerminalSize,
    },
    i18n::Locale,
};
use unicode_width::UnicodeWidthStr;

#[test]
fn capability_levels_match_rendered_badges() {
    let base = TerminalProbe {
        term: "xterm",
        tty: true,
        ..Default::default()
    };
    let truecolor = TerminalProbe {
        colorterm: "truecolor",
        ..base
    };
    let size = TerminalSize::new(120, 40);
    for (probe, level, colors) in [
        (
            TerminalProbe {
                term: "dumb",
                ..base
            },
            TerminalLevel::L0,
            ColorDepth::None,
        ),
        (base, TerminalLevel::L1, ColorDepth::Ansi8),
        (
            TerminalProbe {
                term: "xterm-256color",
                ..base
            },
            TerminalLevel::L2,
            ColorDepth::Ansi256,
        ),
        (truecolor, TerminalLevel::L3, ColorDepth::TrueColor),
        (
            TerminalProbe {
                alternate_screen: true,
                ..base
            },
            TerminalLevel::L4,
            ColorDepth::Ansi8,
        ),
        (
            TerminalProbe {
                alternate_screen: true,
                tmux: true,
                tmux_passthrough: true,
                ..base
            },
            TerminalLevel::L5,
            ColorDepth::Ansi8,
        ),
        (
            TerminalProbe {
                alternate_screen: true,
                ..truecolor
            },
            TerminalLevel::L6,
            ColorDepth::TrueColor,
        ),
    ] {
        let cap = TerminalCapabilityMatrix::detect(probe, size);
        assert_eq!((cap.level(), cap.colors()), (level, colors));
        assert!(cap.badge(Locale::En).contains(level.as_str()));
    }
}

#[test]
fn unknown_and_too_small_have_conservative_fallback() {
    let mut cap = TerminalCapabilityMatrix::detect(
        TerminalProbe {
            term: "not-a-terminal",
            tty: true,
            alternate_screen: true,
            osc9: true,
            ..Default::default()
        },
        TerminalSize::new(19, 9),
    );
    assert_eq!(cap.level(), TerminalLevel::L0);
    assert_eq!(cap.layout(), LayoutMode::Text);
    assert!(!cap.alternate_screen());
    assert!(cap.osc9("Kiana", "Safe").is_none());
    let output = cap.render_text(Locale::En, &[], &[], &[], &[]);
    assert!(output.starts_with("Termin"));
    assert!(output.width() <= 19);
    assert!(cap.take_degradation_notice(Locale::En).is_some());
    assert!(cap.take_degradation_notice(Locale::En).is_none());
}

#[test]
fn resize_preserves_dialog_and_no_color() {
    let mut cap = TerminalCapabilityMatrix::detect(
        TerminalProbe {
            term: "tmux-256color",
            tty: true,
            alternate_screen: true,
            no_color: true,
            ssh: true,
            ..Default::default()
        },
        TerminalSize::new(120, 40),
    );
    assert!(cap.is_remote());
    for size in [
        TerminalSize::new(120, 40),
        TerminalSize::new(40, 15),
        TerminalSize::new(80, 24),
    ] {
        cap.resize(size);
        assert_eq!(cap.colors(), ColorDepth::None);
        let text = cap.render_text(Locale::En, &["Work w1"], &[], &[], &["> Approval a1"]);
        assert!(text.contains("> Approval a1"));
        assert!(
            text.lines()
                .all(|line| line.width() <= usize::from(size.columns))
        );
    }
}

#[test]
fn pseudo_localized_and_wide_graphemes_fit() {
    let cap = TerminalCapabilityMatrix::detect(
        TerminalProbe {
            term: "xterm-256color",
            tty: true,
            ..Default::default()
        },
        TerminalSize::new(40, 15),
    );
    let item = "迁移 👩‍💻👩‍💻 ".repeat(10);
    let output = cap.render_text(Locale::Pseudo, &[item.as_str(); 20], &[], &[], &[]);
    assert!(output.lines().all(|line| line.width() <= 40));
    assert_eq!(output.lines().count(), 15);
    assert!(output.contains("[truncated]"));
}
