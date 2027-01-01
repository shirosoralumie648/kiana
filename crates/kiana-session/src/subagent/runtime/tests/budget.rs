use super::*;
use crate::subagent::WorkExecutionEvidence;

#[test]
fn budget_exhaustion_sets_token_capped_terminal_once() {
    let parent = parent(vec![tool("read")]);
    let runtime = SubagentRuntime::prepare(
        definition(Some("read")),
        parent,
        SubagentRuntimeOptions {
            token_budget: Some(10),
            ..Default::default()
        },
    )
    .expect("prepare");
    let first = runtime.record_chunk(&SubagentStreamChunk::Usage {
        input_tokens: 20,
        output_tokens: 0,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cost: 0.0,
    });
    assert!(first, "budget writer wins");
    let state = runtime.terminal().expect("terminal");
    assert_eq!(state.terminal, SubagentTerminal::Failed);
    assert_eq!(state.stop_reason, Some(SubagentStopReason::TokenCapped));
    let late = runtime.try_set_terminal(SubagentTerminalState::completed("late"));
    assert!(!late);
    assert_eq!(
        runtime.terminal().expect("terminal").terminal,
        SubagentTerminal::Failed
    );
}

fn limited() -> SubagentRuntime {
    SubagentRuntime::prepare(
        definition(Some("read")),
        parent(vec![tool("read")]),
        SubagentRuntimeOptions {
            token_budget: Some(10),
            ..Default::default()
        },
    )
    .expect("prepare")
}

fn usage() -> SubagentStreamChunk {
    SubagentStreamChunk::Usage {
        input_tokens: 2,
        output_tokens: 1,
        cache_read_tokens: 2,
        cache_write_tokens: 1,
        cost: 0.0,
    }
}

#[test]
fn independent_budget_freezes_started_turns_and_cached_tokens_at_the_winning_stop() {
    let runtime = limited();
    assert!(!runtime.record_turn());
    assert!(!runtime.record_chunk(&usage()));
    assert!(!runtime.record_turn());
    assert!(runtime.record_chunk(&usage()));
    assert!(!runtime.record_chunk(&usage()));
    assert_eq!(
        runtime.token_budget_stop(),
        Some(WorkExecutionEvidence::TokenBudget {
            limit: 10,
            used: 12,
            step: 2
        })
    );
    assert_eq!(runtime.terminal().unwrap().usage.total_tokens, 12);
}

#[test]
fn the_independent_limit_counts_cache_but_not_provider_only_extras() {
    let runtime = limited();
    assert!(!runtime.record_turn());
    assert!(!runtime.record_usage(&Usage {
        input: 2,
        output: 1,
        cache_read: 4,
        cache_write: 2,
        total_tokens: 14,
        ..Default::default()
    }));
    assert_eq!(runtime.budget().remaining(), Some(1));
    assert!(!runtime.record_turn());
    assert!(runtime.record_usage(&Usage {
        output: 1,
        total_tokens: 1,
        ..Default::default()
    }));
    assert_eq!(runtime.usage_snapshot().total_tokens, 15);
    assert_eq!(
        runtime.token_budget_stop(),
        Some(WorkExecutionEvidence::TokenBudget {
            limit: 10,
            used: 10,
            step: 2
        })
    );
}

#[test]
fn late_usage_does_not_claim_a_shared_cap_or_cancellation() {
    for terminal in [
        SubagentTerminalState::failed("shared budget")
            .with_stop_reason(SubagentStopReason::TokenCapped),
        SubagentTerminalState::with_terminal(SubagentTerminal::Cancelled, None),
        SubagentTerminalState::with_terminal(SubagentTerminal::TimedOut, None),
    ] {
        let runtime = limited();
        assert!(!runtime.record_turn());
        assert!(runtime.try_set_terminal(terminal));
        assert!(!runtime.record_chunk(&usage()));
        assert!(!runtime.record_chunk(&usage()));
        assert_eq!(runtime.token_budget_stop(), None);
    }
}
