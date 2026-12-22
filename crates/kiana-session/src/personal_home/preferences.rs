//! Cross-project preferences are explicit, bounded choices. No free-form
//! prompt text, inferred traits or project notes can become shared memory.

use super::*;

mod report_prompt;
use report_prompt::PromptState;
pub use report_prompt::{
    ReportPreferenceAnswer, ReportPreferencePrompt, report_brief_completed,
    resolve_report_preference_prompt,
};

pub(crate) const MAX_INBOX: u8 = 24;
const DEFAULT_INBOX: u8 = 8;
const USAGE: &str = "用法 :work profile [report brief|balanced|detailed | inbox 1..24 | report-prompt on|off | reset]";

/// A user preference for the Personal PM's reporting style.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReportStyle {
    Brief,
    #[default]
    Balanced,
    Detailed,
}

impl ReportStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Brief => "brief",
            Self::Balanced => "balanced",
            Self::Detailed => "detailed",
        }
    }
}

/// A small, revisioned snapshot. Reset removes previous choices and preserves
/// only the revision and timestamp, so stale clients can detect a change.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HomePreferences {
    pub report: ReportStyle,
    pub inbox: u8,
    pub revision: u64,
    pub updated_at_ms: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    report_explicit: bool,
    #[serde(default, skip_serializing_if = "PromptState::is_default")]
    report_prompt: PromptState,
}

impl Default for HomePreferences {
    fn default() -> Self {
        Self {
            report: ReportStyle::default(),
            inbox: DEFAULT_INBOX,
            revision: 0,
            updated_at_ms: 0,
            report_explicit: false,
            report_prompt: PromptState::default(),
        }
    }
}

impl HomePreferences {
    pub(crate) fn valid(&self) -> bool {
        (1..=MAX_INBOX).contains(&self.inbox)
            && self.report_prompt.valid()
            && ((self.revision > 0 && self.updated_at_ms > 0) || self == &Self::default())
    }

    fn changed(&self, parts: &[&str]) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, USAGE);
        let mut next = self.clone();
        match parts {
            ["report", style] => {
                next.set_report(match *style {
                    "brief" => ReportStyle::Brief,
                    "balanced" => ReportStyle::Balanced,
                    "detailed" => ReportStyle::Detailed,
                    _ => return Err(invalid()),
                });
            }
            ["inbox", count] => {
                next.inbox = count
                    .parse::<u8>()
                    .ok()
                    .filter(|value| (1..=MAX_INBOX).contains(value))
                    .ok_or_else(invalid)?;
            }
            ["report-prompt", mode @ ("on" | "off")] => next.report_prompt.opt_in(*mode == "on"),
            ["reset"] => {
                next.report = ReportStyle::default();
                next.inbox = DEFAULT_INBOX;
                next.report_explicit = false;
                next.report_prompt.reset();
            }
            _ => return Err(invalid()),
        }
        self.versioned(next, timestamp())
    }

    fn set_report(&mut self, style: ReportStyle) {
        self.report = style;
        self.report_explicit = true;
        self.report_prompt.after_manual_choice();
    }

    pub(crate) fn public_view(&self) -> Self {
        Self {
            report_prompt: PromptState::default(),
            ..self.clone()
        }
    }

    fn has_report_choice(&self) -> bool {
        self.report_explicit || self.report != ReportStyle::Balanced
    }

    fn versioned(&self, mut next: Self, now: u64) -> io::Result<Self> {
        if !(1..=MAX_INBOX).contains(&next.inbox) {
            return Err(io::Error::other("首页条数超出范围。"));
        }
        if &next != self {
            next.revision = self
                .revision
                .checked_add(1)
                .ok_or_else(|| io::Error::other("Personal preference revision exhausted"))?;
            next.updated_at_ms = now;
        }
        Ok(next)
    }
}

impl PersonalPmIdentity {
    /// Human-readable output for clients. This includes local-only identity.
    pub fn display(&self) -> String {
        format!(
            "Personal PM · 本机档案 {} · 各项目独立保存会话\n汇报风格 {}（{}） · 首页最多 {} 项 · 偏好版本 {}\n简报样式提示 {}\n{}",
            self.profile_id,
            self.preferences.report.as_str(),
            if self.preferences.has_report_choice() {
                "已设置"
            } else {
                "未设置"
            },
            self.preferences.inbox,
            self.preferences.revision,
            self.preferences.report_prompt.state(),
            USAGE
        )
    }
}

/// Re-read after acquiring the shared lock. Editing the report style in one
/// project cannot silently undo an inbox size change in another.
pub(crate) fn change(root: &Path, parts: &[&str]) -> io::Result<PersonalPmIdentity> {
    update(root, |current| current.preferences.changed(parts))
}

/// A reviewed remote snapshot can only change presentation. The sending
/// device's revision, identity and timestamp never replace this profile's.
pub(crate) fn apply_shared(
    root: &Path,
    owner: &str,
    expected: u64,
    report: ReportStyle,
    inbox: u8,
) -> io::Result<PersonalPmIdentity> {
    update(root, |current| {
        if current.profile_id != owner || current.preferences.revision != expected {
            return Err(io::Error::other(
                "本机偏好已更新。请用 :work profile shared 重新核对。",
            ));
        }
        let mut next = current.preferences.clone();
        if next.report != report {
            next.set_report(report);
        }
        next.inbox = inbox;
        current.preferences.versioned(next, timestamp())
    })
}

fn update(
    root: &Path,
    edit: impl FnOnce(&PersonalPmIdentity) -> io::Result<HomePreferences>,
) -> io::Result<PersonalPmIdentity> {
    let missing = || io::Error::other("当前会话未连接持久化 Personal PM 档案。");
    let id = load(root)?.ok_or_else(missing)?.profile_id;
    let dir = directory(root);
    let _lock = FileLock::acquire_with_timeout(dir.join("profile.lock"), Duration::from_secs(5))?;
    let mut profile = load(root)?
        .filter(|p| p.profile_id == id)
        .ok_or_else(missing)?;
    let next = edit(&profile)?;
    if next != profile.preferences {
        profile.preferences = next;
        let bytes = private_json(&profile)?;
        write_atomic(&dir.join(PROFILE_FILE), &bytes, AtomicWriteMode::Private)?;
    }
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_are_bounded_and_reset_forgets_the_previous_value() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let original = prepare(root).unwrap();
        for bad in [["inbox", "25"], ["inbox", "0"], ["report", "freeform"]] {
            assert!(change(root, &bad).is_err());
        }
        assert_eq!(load(root).unwrap(), Some(original.clone()));
        let edits = [["inbox", "3"], ["report", "brief"]];
        std::thread::scope(|scope| {
            for edit in edits {
                scope.spawn(move || change(root, &edit).unwrap());
            }
        });
        let edited = change(root, &["inbox", "3"]).unwrap();
        assert_eq!(edited.preferences.revision, 2);
        assert_eq!(edited.preferences.report, ReportStyle::Brief);
        assert_eq!(edited.preferences.inbox, 3);
        let reset = change(root, &["reset"]).unwrap();
        assert_eq!(reset.profile_id, original.profile_id);
        assert_eq!(reset.preferences.revision, 3);
        assert_eq!(reset.preferences.inbox, DEFAULT_INBOX);
        assert!(
            !fs::read_to_string(directory(root).join(PROFILE_FILE))
                .unwrap()
                .contains("brief")
        );
    }
}
