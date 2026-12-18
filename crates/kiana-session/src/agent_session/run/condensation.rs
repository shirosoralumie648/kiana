//! Manual compaction observation ends at the committed turn. A subscriber
//! may submit another prompt as soon as CompactionEnd is delivered.
use super::*;

impl Core {
    pub(super) async fn observe_manual_commit(
        &self,
        run: u64,
        baseline: u64,
        committed: u64,
        started: std::time::Instant,
        cancel: &CancellationToken,
        config: CondensationConfig,
    ) -> CondensationEvent {
        if committed >= baseline && !cancel.is_cancelled() {
            return CondensationEvent {
                phase: CondensationPhase::Failed,
                before_tokens: baseline,
                after_tokens: committed,
                saved_tokens: 0,
                elapsed_ms: started.elapsed().as_millis() as u64,
                error: Some(format!(
                    "compaction did not reduce context tokens ({baseline} -> {committed})"
                )),
            };
        }
        let parent = self.with_session(|m| m.get_leaf_id().map(str::to_owned));
        let session = self.session_id();
        observe_condensation_with_signal(
            baseline,
            || async {
                // Do not measure an unrelated prompt or a different branch.
                let unchanged = self.run_sequence.load(Ordering::SeqCst) == run
                    && self.with_session(|m| {
                        m.get_session_id() == session && m.get_leaf_id() == parent.as_deref()
                    });
                Some(if unchanged {
                    self.estimate_messages_tokens()
                } else {
                    committed
                })
            },
            config,
            Some(cancel),
        )
        .await
    }
}
