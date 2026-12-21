//! One-turn request hint after a run of unverified edits.
use kiana_ai::types::ToolResultMessage;

#[derive(Default)]
pub(super) struct EditReminder {
    edits: usize,
    pending: bool,
}

impl EditReminder {
    pub(super) fn observe(&mut self, threshold: Option<usize>, results: &[ToolResultMessage]) {
        let Some(threshold) = threshold.filter(|limit| *limit > 0) else {
            return;
        };
        for result in results {
            if result.is_error
                || !matches!(
                    result.tool_name.as_str(),
                    "edit" | "write" | "apply_patch" | "notebook_edit"
                )
            {
                self.edits = 0;
            } else {
                self.edits = self.edits.saturating_add(1);
                self.pending |= self.edits >= threshold;
            }
        }
    }

    pub(super) fn take(&mut self) -> bool {
        if std::mem::take(&mut self.pending) {
            self.edits = 0;
            return true;
        }
        false
    }
}
