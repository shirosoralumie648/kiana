//! Settings source selection and write access for a manager instance.

/// Controls which settings files a manager loads and whether it can update them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SettingsLoadPolicy {
    /// Skip User, Project and Local files while retaining administrator layers.
    pub skip_user_project_local: bool,
    /// Reject persistent edits while retaining in-memory CLI and session overrides.
    pub read_only: bool,
}

pub(super) const READ_ONLY_SETTINGS_MESSAGE: &str = "settings are read-only (--no-config)";
