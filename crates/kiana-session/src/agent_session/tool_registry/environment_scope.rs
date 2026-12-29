//! Restrict environment facts to execution contexts.

use super::*;

impl Core {
    pub(in crate::agent_session) fn update_environment_section(
        &self,
        sections: &mut IndexMap<String, String>,
    ) {
        if self.on_pm_home() || (self.is_pm() && self.in_personal_workspace()) {
            sections.shift_remove("environment");
            return;
        }
        sections.insert(
            "environment".into(),
            environment_prompt::environment_prompt_section(self),
        );
    }
}
