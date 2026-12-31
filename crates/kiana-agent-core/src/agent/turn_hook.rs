//! The public loop and existing hooks take owned turns. Session hooks can instead
//! share the snapshot retained for prepare_next_turn.
use super::{AgentLoopConfig, Arc, BoxFuture, CancellationToken, FinishTurnFn};
use crate::types::{AgentTurnContext, AgentTurnDecision};

/// Read the completed turn without copying the history for the next turn.
pub type SharedFinishTurnFn = Arc<
    dyn Fn(
            Arc<AgentTurnContext>,
            Option<CancellationToken>,
        ) -> BoxFuture<'static, Option<AgentTurnDecision>>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub(super) enum FinishTurn {
    Owned(FinishTurnFn),
    Shared(SharedFinishTurnFn),
}

impl FinishTurn {
    pub(super) fn into_owned(self) -> FinishTurnFn {
        match self {
            Self::Owned(hook) => hook,
            Self::Shared(hook) => Arc::new(move |turn, signal| hook(Arc::new(turn), signal)),
        }
    }

    pub(super) fn into_shared(self) -> SharedFinishTurnFn {
        match self {
            Self::Owned(hook) => {
                Arc::new(move |turn, signal| hook(Arc::unwrap_or_clone(turn), signal))
            }
            Self::Shared(hook) => hook,
        }
    }
}

/// Capture the finish hook together with all other settings at run start.
pub(crate) struct RunConfig {
    pub(crate) settings: AgentLoopConfig,
    pub(crate) finish_turn: Option<SharedFinishTurnFn>,
}

impl From<AgentLoopConfig> for RunConfig {
    fn from(mut settings: AgentLoopConfig) -> Self {
        Self {
            finish_turn: settings
                .finish_turn
                .take()
                .map(|hook| FinishTurn::Owned(hook).into_shared()),
            settings,
        }
    }
}
