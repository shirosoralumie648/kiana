use kiana_ai::types::ModelThinkingLevel;
use kiana_tui::keys::matches_key;

#[derive(Clone, Copy)]
pub(crate) struct ThinkingDraft {
    pub(crate) level: ModelThinkingLevel,
    pub(crate) before_ultra: Option<ModelThinkingLevel>,
}

pub(crate) enum EffortChange {
    Next,
    Previous,
    Ultra,
}

impl EffortChange {
    pub(crate) fn from_key(data: &str) -> Option<Self> {
        if matches_key(data, "tab") {
            Some(Self::Next)
        } else if matches_key(data, "shift+tab") {
            Some(Self::Previous)
        } else if matches_key(data, "alt+u") {
            Some(Self::Ultra)
        } else {
            None
        }
    }

    pub(crate) fn apply(self, draft: &mut ThinkingDraft, levels: &[ModelThinkingLevel]) {
        match self {
            Self::Ultra => {
                let Some(ultra) = ultra_effort(levels) else {
                    return;
                };
                if draft.level == ultra {
                    draft.level = draft
                        .before_ultra
                        .filter(|level| *level != ultra && levels.contains(level))
                        .or_else(|| levels.iter().rev().find(|level| **level != ultra).copied())
                        .unwrap_or(ultra);
                    draft.before_ultra = None;
                } else {
                    draft.before_ultra = Some(draft.level);
                    draft.level = ultra;
                }
            }
            Self::Next | Self::Previous => {
                if let Some(index) = levels.iter().position(|level| *level == draft.level) {
                    let step = if matches!(self, Self::Next) {
                        1
                    } else {
                        levels.len() - 1
                    };
                    draft.level = levels[(index + step) % levels.len()];
                    draft.before_ultra = None;
                }
            }
        }
    }
}

pub(super) fn ultra_effort(levels: &[ModelThinkingLevel]) -> Option<ModelThinkingLevel> {
    levels
        .last()
        .copied()
        .filter(|level| matches!(level, ModelThinkingLevel::Max | ModelThinkingLevel::Xhigh))
}
