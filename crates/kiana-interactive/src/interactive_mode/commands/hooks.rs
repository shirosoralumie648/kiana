//! Mounts the hooks selector in the interactive editor slot.

use crate::components::hooks_dialog::HooksDialog;

use super::super::InteractiveMode;
use super::{SelectorCreation, SelectorFocus, shared_component};

impl InteractiveMode {
    pub(crate) fn show_hooks_selector(&mut self) {
        self.show_selector(|mode, done| SelectorCreation {
            component: shared_component(HooksDialog::new(mode.session(), move || done.finish())),
            focus: SelectorFocus::Component,
            dispose: None,
        });
    }
}
