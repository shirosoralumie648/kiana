use std::path::Path;

use kiana_core::config::get_changelog_path;
use kiana_core::release_notes::{
    ReleaseNotes, ReleaseNotesQuery, ReleaseNotesQueryError, read_cached_release,
};

use super::InteractiveMode;

impl InteractiveMode {
    pub(super) fn handle_release_notes_command(&mut self, args: &str) {
        let version = self.inner.borrow().version.clone();
        let agent_dir = self.settings_manager().agent_dir();
        match release_notes_command(&agent_dir, &get_changelog_path(), &version, args) {
            Ok(text) => self.show_panel_text(&text),
            Err(error) => self.show_warning(&format!(
                "{error}. Usage: /release-notes [version|all] [--json]"
            )),
        }
    }
}

fn release_notes_command(
    agent_dir: &Path,
    changelog: &Path,
    version: &str,
    args: &str,
) -> Result<String, ReleaseNotesQueryError> {
    let args: Vec<_> = args.split_whitespace().collect();
    let query = ReleaseNotesQuery::parse(&args)?;
    let release = read_cached_release(agent_dir);
    let notes = ReleaseNotes::read(changelog, version, &query.selection, release.as_ref());
    Ok(query.render(&notes))
}

#[doc(hidden)]
pub fn test_release_notes_command(
    agent_dir: &Path,
    changelog: &Path,
    version: &str,
    args: &str,
) -> Result<String, ReleaseNotesQueryError> {
    release_notes_command(agent_dir, changelog, version, args)
}
