use crate::components::hooks_dialog::inspection_rows;

use super::super::InteractiveMode;

impl InteractiveMode {
    pub(crate) fn show_hooks_selector(&mut self) {
        self.show_inspection("Hooks", inspection_rows(&self.session()));
    }
}
