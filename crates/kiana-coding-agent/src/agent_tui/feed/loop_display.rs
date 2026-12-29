//! Loop-stop display without treating it as a provider failure.
use super::*;

impl Feed {
    pub(super) fn loop_failure(&mut self, summary: &str, detail: &str) {
        self.note(true, summary);
        let id = format!("loop-failure-{}", self.rows.len());
        self.rows.push(Entry::Tool(
            json!({"type":"providerFailure", "id":id, "status":"failed", "detail":detail}),
        ));
    }
}
