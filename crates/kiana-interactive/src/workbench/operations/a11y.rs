use kiana_config::settings::SettingsManager;
use kiana_tui::sanitizer::sanitize_single_line;

use super::i18n::{Locale, MessageKey as Key, append_line};

#[derive(Debug, Default)]
pub struct WorkbenchRegions<'a> {
    pub notifications: &'a [&'a str],
    pub footer: &'a [&'a str],
    pub main_content: &'a [&'a str],
    pub dialog: &'a [&'a str],
    pub composer: &'a [&'a str],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibleStatus {
    DiffAdded,
    DiffRemoved,
    ApprovalPending,
    HighApprovalRisk,
    Accepted,
    Rejected,
    Unverified,
    Unknown,
}

impl VisibleStatus {
    pub const ALL: [Self; 8] = [
        Self::DiffAdded,
        Self::DiffRemoved,
        Self::ApprovalPending,
        Self::HighApprovalRisk,
        Self::Accepted,
        Self::Rejected,
        Self::Unverified,
        Self::Unknown,
    ];

    pub const fn encoding(self) -> (&'static str, Key) {
        match self {
            Self::DiffAdded => ("+", Key::DiffAdded),
            Self::DiffRemoved => ("−", Key::DiffRemoved),
            Self::ApprovalPending => ("?", Key::ApprovalPending),
            Self::HighApprovalRisk => ("!", Key::ApprovalRisk),
            Self::Accepted => ("✓", Key::Accepted),
            Self::Rejected => ("×", Key::Rejected),
            Self::Unverified => ("~", Key::Unverified),
            Self::Unknown => ("·", Key::Unknown),
        }
    }
}

pub struct A11yRenderer {
    pub linear_mode: bool,
    pub no_color: bool,
}

impl A11yRenderer {
    pub fn from_settings(settings: &SettingsManager) -> Self {
        Self {
            linear_mode: settings.get_accessibility_settings().linear_mode,
            no_color: std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()),
        }
    }

    pub const fn allows_alternate_screen(&self) -> bool {
        !self.linear_mode
    }

    pub const fn allows_color(&self) -> bool {
        !self.no_color && !self.linear_mode
    }

    pub fn status(&self, locale: Locale, status: VisibleStatus) -> String {
        let (symbol, key) = status.encoding();
        format!("{symbol} {}", locale.text(key))
    }

    pub fn render(&self, locale: Locale, regions: &WorkbenchRegions<'_>) -> String {
        let mut output = String::new();
        let mut ordered = [
            (Key::A11yNotifications, regions.notifications),
            (Key::A11yFooter, regions.footer),
            (Key::A11yMain, regions.main_content),
            (Key::A11yDialog, regions.dialog),
            (Key::A11yComposer, regions.composer),
        ];
        if !self.linear_mode {
            ordered.swap(1, 2);
        }
        for (label, lines) in ordered {
            if lines.is_empty() {
                continue;
            }
            if self.linear_mode {
                append_line(&mut output, &locale.text(label));
            }
            for line in lines {
                append_line(&mut output, &sanitize_single_line(line));
            }
        }
        output
    }

    pub fn selected(&self, locale: Locale, line: &str) -> String {
        locale.format(Key::Selected, &[line])
    }
}
