use super::Ui;

impl Ui {
    pub(super) fn sync_chat(&mut self) -> bool {
        if self.chat_revision != self.client.revision() {
            self.chat_revision = self.client.revision();
            let (history, waiting) = self.client.snapshot();
            let changed = update_chat(&mut self.history, &mut self.waiting, history, waiting);
            self.shortcut = None;
            return changed;
        }
        false
    }
}

fn update_chat(
    history: &mut Vec<(String, String)>,
    waiting: &mut String,
    next_history: Vec<(String, String)>,
    next_waiting: String,
) -> bool {
    let changed = *history != next_history || *waiting != next_waiting;
    (*history, *waiting) = (next_history, next_waiting);
    changed
}

#[cfg(test)]
mod refresh_tests {
    use super::update_chat;

    #[test]
    fn chat_changes_include_replacement_and_clearing_but_not_identical_snapshots() {
        let mut history = vec![("a".into(), "b".into())];
        let mut waiting = String::from("pending");
        assert!(!update_chat(
            &mut history,
            &mut waiting,
            vec![("a".into(), "b".into())],
            "pending".into()
        ));
        assert!(update_chat(
            &mut history,
            &mut waiting,
            vec![("c".into(), "d".into())],
            "pending".into()
        ));
        assert!(update_chat(
            &mut history,
            &mut waiting,
            vec![],
            String::new()
        ));
        assert!(!update_chat(
            &mut history,
            &mut waiting,
            vec![],
            String::new()
        ));
    }
}
