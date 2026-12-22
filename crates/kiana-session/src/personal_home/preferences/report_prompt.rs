//! Opt-in, local post-report presentation prompts. No project or report content.
use super::*;

const MIN_REPORTS: u8 = 3;
const COOLDOWN_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const MESSAGE: &str = "你已经查看过几份项目简报。要为以后选择精简、均衡或详细版吗？只影响本机展示。可跳过、拒绝，或用 :work profile reset 重置。";
const STALE: &str = "偏好提示已失效，请用 :work profile 查看或更新。";

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PromptState {
    enabled: bool,
    declined: bool,
    reports: u8,
    last_prompt_ms: Option<u64>,
    sequence: u64,
    pending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReportPreferencePrompt {
    pub revision: u64,
    pub message: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportPreferenceAnswer {
    Save(ReportStyle),
    Skip,
    Decline,
}

impl PromptState {
    pub(super) fn state(&self) -> &'static str {
        if self.declined {
            "已拒绝"
        } else if self.enabled {
            "已参加"
        } else {
            "未开启"
        }
    }

    pub(super) fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub(super) fn valid(&self) -> bool {
        self.reports <= MIN_REPORTS
            && (!self.pending || self.enabled && !self.declined && self.last_prompt_ms.is_some())
            && self
                .last_prompt_ms
                .is_none_or(|value| value > 0 && self.sequence > 0)
            && (!self.declined || !self.enabled)
    }

    pub(super) fn opt_in(&mut self, enabled: bool) {
        if self.enabled != enabled || enabled && self.declined {
            self.pending = false;
            self.reports = 0;
            self.declined = false;
            self.enabled = enabled;
        }
    }

    pub(super) fn reset(&mut self) {
        *self = Self {
            sequence: self.sequence,
            ..Self::default()
        };
    }

    pub(super) fn after_manual_choice(&mut self) {
        self.pending = false;
    }

    fn record(&mut self, now: u64) -> io::Result<Option<ReportPreferencePrompt>> {
        if !self.enabled || self.declined {
            return Ok(None);
        }
        self.reports = self.reports.saturating_add(1).min(MIN_REPORTS);
        if self.reports < MIN_REPORTS
            || self
                .last_prompt_ms
                .is_some_and(|last| now.saturating_sub(last) < COOLDOWN_MS)
        {
            return Ok(None);
        }
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("提醒偏好提示版本已达上限。"))?;
        self.last_prompt_ms = Some(now);
        self.pending = true;
        Ok(Some(ReportPreferencePrompt {
            revision: self.sequence,
            message: MESSAGE,
        }))
    }
}

fn verify_owner(current: &PersonalPmIdentity, owner: &str) -> io::Result<()> {
    if current.profile_id != owner {
        return Err(io::Error::other(STALE));
    }
    Ok(())
}

/// Call from the host only after the user has received a successful report
/// and when the interface can display the optional follow-up.
pub fn report_brief_completed(
    root: &Path,
    owner: &str,
) -> io::Result<Option<ReportPreferencePrompt>> {
    completed_at(root, owner, timestamp)
}

fn completed_at(
    root: &Path,
    owner: &str,
    now: impl FnOnce() -> u64,
) -> io::Result<Option<ReportPreferencePrompt>> {
    let mut offer = None;
    update(root, |current| {
        verify_owner(current, owner)?;
        let mut next = current.preferences.clone();
        if !next.has_report_choice() {
            offer = next.report_prompt.record(now())?;
        }
        Ok(next)
    })?;
    Ok(offer)
}

pub fn resolve_report_preference_prompt(
    root: &Path,
    owner: &str,
    revision: u64,
    answer: ReportPreferenceAnswer,
) -> io::Result<PersonalPmIdentity> {
    resolve_at(root, owner, revision, answer, timestamp)
}

fn resolve_at(
    root: &Path,
    owner: &str,
    revision: u64,
    answer: ReportPreferenceAnswer,
    now: impl FnOnce() -> u64,
) -> io::Result<PersonalPmIdentity> {
    update(root, |current| {
        verify_owner(current, owner)?;
        let now = now();
        let mut next = current.preferences.clone();
        let prompt = &mut next.report_prompt;
        if !prompt.pending
            || revision != prompt.sequence
            || prompt
                .last_prompt_ms
                .is_none_or(|last| now.saturating_sub(last) >= COOLDOWN_MS)
        {
            return Err(io::Error::other(STALE));
        }
        prompt.pending = false;
        match answer {
            ReportPreferenceAnswer::Save(style) => {
                next.set_report(style);
                current.preferences.versioned(next, now)
            }
            ReportPreferenceAnswer::Skip => Ok(next),
            ReportPreferenceAnswer::Decline => {
                prompt.opt_in(false);
                prompt.declined = true;
                Ok(next)
            }
        }
    })
}

#[cfg(test)]
mod tests;
