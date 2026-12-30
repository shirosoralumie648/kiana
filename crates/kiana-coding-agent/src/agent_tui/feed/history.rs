//! Join only adjacent parts of a bounded text continuation when restoring history.
use super::*;

impl Feed {
    pub(super) fn history_answer(
        &mut self,
        value: &Value,
        body: String,
        previous_length: Option<(i64, usize)>,
    ) -> Option<(i64, usize)> {
        if body.trim().is_empty() {
            return None;
        }
        if let Some((timestamp, index)) = previous_length
            && crate::terminal_ui::events::continued_from(value) == Some(timestamp)
            && let Some(Entry::Message(_, text)) = self.rows.get_mut(index)
        {
            text.push_str(&body);
            return None;
        }
        let index = self.rows.len();
        self.rows.push(Entry::Message(String::new(), body));
        if value["stopReason"] == "length" {
            return value["timestamp"].as_i64().map(|t| (t, index));
        }
        None
    }
}
