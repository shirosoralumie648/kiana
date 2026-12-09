//! View and input primitives for the single interactive slot.

use kiana_tui::components::input::Input;
use kiana_tui::keys::{decode_printable_key, parse_key};
use kiana_tui::theme::{ThemeBg, ThemeColor};
use kiana_tui::tui::{Component, Focusable};

pub(crate) use super::model_manager::{CockpitModelSelector, stage_model_manager_host};

use crate::cockpit::{fit_line, paint_bg, paint_fg};
use crate::program_status_reporter::BlockedStatus;
use crate::render_core::approval::{ApprovalCard, ApprovalDecision, ApprovalSuggestionKind};
use crate::render_core::modal::ModalKey;
use crate::workbench::operations::i18n::{Locale, MessageKey};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum BottomMode {
    Composer,
    Steer,
    Clarification,
    Approval,
    FirstRun,
}

impl BottomMode {
    pub(crate) fn extension_dialog(blocked: Option<&BlockedStatus>) -> Self {
        use kiana_tui::terminal_colors::ProgramStatusKind;

        match blocked.map(|status| status.kind) {
            Some(ProgramStatusKind::Permission) => Self::Approval,
            Some(ProgramStatusKind::Question | ProgramStatusKind::Auth) => Self::Clarification,
            None => Self::Composer,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ApprovalInput {
    Choose,
    Always,
    Deny,
    DenyWithReason,
    Confirm,
    Navigate(ModalKey),
}

pub(crate) fn approval_key(data: &str) -> Option<ApprovalInput> {
    use ApprovalInput::{Always, Choose, Confirm, Deny, DenyWithReason, Navigate};

    match parse_key(data).as_deref() {
        Some("tab") => return Some(DenyWithReason),
        Some("ctrl+enter" | "shift+y") => return Some(Confirm),
        Some("enter") => return Some(Navigate(ModalKey::Enter)),
        Some("escape" | "ctrl+c") => return Some(Navigate(ModalKey::Escape)),
        Some("up") => return Some(Navigate(ModalKey::Up)),
        Some("down") => return Some(Navigate(ModalKey::Down)),
        _ => {}
    }
    let printable = decode_printable_key(data);
    match printable.as_deref().unwrap_or(data) {
        "y" => Some(Choose),
        "Y" => Some(Confirm),
        "a" => Some(Always),
        "n" => Some(Deny),
        "\t" => Some(DenyWithReason),
        "\x1b[27;5;13~" | "\x1b[13;5u" | "\x1b[13;5~" | "\x1b[13;5" => Some(Confirm),
        "\r" | "\n" => Some(Navigate(ModalKey::Enter)),
        "k" => Some(Navigate(ModalKey::Up)),
        "j" => Some(Navigate(ModalKey::Down)),
        key if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() => {
            Some(Navigate(ModalKey::Char(char::from(key.as_bytes()[0]))))
        }
        _ => None,
    }
}

pub(crate) fn direct_approval(
    card: &mut ApprovalCard,
    input: ApprovalInput,
) -> Option<ApprovalDecision> {
    match input {
        ApprovalInput::Choose if !card.dangerous => card
            .focus_kind(ApprovalSuggestionKind::AllowOnce)
            .then(|| card.confirm_dangerous())
            .flatten(),
        ApprovalInput::Always if !card.dangerous => {
            let kind = always_suggestion(card)?.kind;
            card.focus_kind(kind);
            card.confirm_dangerous()
        }
        ApprovalInput::Choose | ApprovalInput::Always => None,
        ApprovalInput::Deny => Some(ApprovalDecision::Reject { reason: None }),
        ApprovalInput::Confirm => card.confirm_dangerous(),
        ApprovalInput::DenyWithReason | ApprovalInput::Navigate(_) => None,
    }
}

fn always_suggestion(
    card: &ApprovalCard,
) -> Option<&crate::render_core::approval::ApprovalSuggestion> {
    let is_always = |suggestion: &&crate::render_core::approval::ApprovalSuggestion| {
        matches!(suggestion.kind, ApprovalSuggestionKind::AllowAlways(_))
    };
    card.focused_suggestion()
        .filter(is_always)
        .or_else(|| card.suggestions.iter().find(is_always))
}

pub(crate) fn approval_hints(card: &ApprovalCard, locale: Locale, width: usize) -> Vec<String> {
    if card.dangerous {
        return vec![heading(
            &locale.format(MessageKey::CockpitApprovalDangerKeys, &[]),
            width,
            ThemeColor::VerifyPending,
        )];
    }
    let mut hints = vec![heading(
        &locale.format(MessageKey::CockpitApprovalKeys, &[]),
        width,
        ThemeColor::VerifyPending,
    )];
    if let Some(always) = always_suggestion(card) {
        hints.push(heading(
            &locale.format(MessageKey::CockpitApprovalAlways, &[&always.label]),
            width,
            ThemeColor::VerifyPending,
        ));
    }
    hints
}

pub(crate) fn heading(label: &str, width: usize, foreground: ThemeColor) -> String {
    paint_bg(
        ThemeBg::IslandBg,
        &paint_fg(foreground, &fit_line(label, width)),
    )
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LineAction {
    Pending,
    Submit(String),
    Cancel,
}

#[derive(Default)]
pub(crate) struct PaneInput(Input);

impl PaneInput {
    pub(crate) fn render(&mut self, width: usize) -> Vec<String> {
        self.0.render(width)
    }

    pub(crate) fn set_focused(&mut self, focused: bool) {
        self.0.set_focused(focused);
    }

    pub(crate) fn focused(&self) -> bool {
        self.0.focused()
    }

    pub(crate) fn handle(&mut self, data: &str) -> LineAction {
        match parse_key(data).as_deref() {
            Some("escape" | "ctrl+c") => LineAction::Cancel,
            Some("enter") => self.submit(),
            _ if data == "\n" => self.submit(),
            _ => {
                self.0.handle_input(data);
                LineAction::Pending
            }
        }
    }

    fn submit(&self) -> LineAction {
        let text = self.0.get_value().trim();
        if text.is_empty() {
            LineAction::Pending
        } else {
            LineAction::Submit(text.to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render_core::approval::ApprovalRequest;

    #[test]
    fn priority_matches_the_bottom_slot_order() {
        assert!(BottomMode::FirstRun > BottomMode::Approval);
        assert!(BottomMode::Approval > BottomMode::Clarification);
        assert!(BottomMode::Clarification > BottomMode::Steer);
        assert!(BottomMode::Steer > BottomMode::Composer);
    }

    #[test]
    fn dangerous_card_blocks_bare_y_and_a_and_requires_deliberate_confirmation() {
        let request = ApprovalRequest::new("bash", serde_json::Value::Null).with_dangerous(true);
        let mut card = ApprovalCard::build(&request);
        assert_eq!(approval_key("\t"), Some(ApprovalInput::DenyWithReason));
        assert_eq!(
            approval_key("\r"),
            Some(ApprovalInput::Navigate(ModalKey::Enter))
        );
        assert_eq!(approval_key("Y"), Some(ApprovalInput::Confirm));
        assert_eq!(
            approval_key("y").and_then(|key| direct_approval(&mut card, key)),
            None
        );
        assert_eq!(
            approval_key("a").and_then(|key| direct_approval(&mut card, key)),
            None
        );
        assert_eq!(
            card.focused_suggestion().map(|suggestion| suggestion.kind),
            Some(ApprovalSuggestionKind::Reject)
        );
        // Confirming while default Reject is focused still rejects safely.
        assert_eq!(
            approval_key("Y").and_then(|key| direct_approval(&mut card, key)),
            Some(ApprovalDecision::Reject { reason: None })
        );
        // Deliberately focusing AllowOnce then pressing uppercase Y or Ctrl+Enter approves.
        assert!(card.focus_kind(ApprovalSuggestionKind::AllowOnce));
        assert_eq!(
            approval_key("Y").and_then(|key| direct_approval(&mut card, key)),
            Some(ApprovalDecision::AllowOnce)
        );
        assert_eq!(
            approval_key("\x1b[27;5;13~").and_then(|key| direct_approval(&mut card, key)),
            Some(ApprovalDecision::AllowOnce)
        );
        assert_eq!(
            approval_key("n").and_then(|key| direct_approval(&mut card, key)),
            Some(ApprovalDecision::Reject { reason: None })
        );
        for (locale, expected) in [
            (Locale::En, "[Ctrl+Enter / Y]"),
            (Locale::ZhCn, "[Ctrl+Enter / 大写 Y]"),
        ] {
            let hints = approval_hints(&card, locale, 120).join("\n");
            assert!(hints.contains(expected), "{hints}");
            assert!(!hints.contains("[y]"), "{hints}");
            assert!(!hints.contains("[a]"), "{hints}");
        }
    }

    #[test]
    fn non_dangerous_card_keeps_y_and_a_shortcuts() {
        let request = ApprovalRequest::new("read", serde_json::Value::Null);
        let mut card = ApprovalCard::build(&request);
        assert_eq!(
            approval_key("y").and_then(|key| direct_approval(&mut card, key)),
            Some(ApprovalDecision::AllowOnce)
        );
        assert!(matches!(
            approval_key("a").and_then(|key| direct_approval(&mut card, key)),
            Some(ApprovalDecision::AllowAlways(_))
        ));
        let hints = approval_hints(&card, Locale::En, 120).join("\n");
        assert!(hints.contains("[y]"), "{hints}");
        assert!(hints.contains("[a]"), "{hints}");
    }

    #[test]
    fn reason_input_stays_open_for_blank_enter_and_preserves_unicode() {
        let mut input = PaneInput::default();
        assert_eq!(input.handle("\r"), LineAction::Pending);
        assert_eq!(input.handle("审阅范围"), LineAction::Pending);
        assert_eq!(input.handle("\x7f"), LineAction::Pending);
        assert_eq!(input.handle("\r"), LineAction::Submit("审阅范".into()));
        assert_eq!(input.handle("\x1b"), LineAction::Cancel);
    }
}
