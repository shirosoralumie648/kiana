//! The public loop and existing hooks take owned turns. Session hooks can instead
//! share the snapshot retained for prepare_next_turn.
use super::{AgentLoopConfig, Arc, BoxFuture, CancellationToken, FinishTurnFn};
use crate::types::{
    AfterToolCallFn, AgentContext, AgentTurnContext, AgentTurnDecision, BeforeToolCallFn,
    PrepareRequestFn,
};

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

/// Most hosts inspect the full transcript. The session has its own canonical
/// projection and can opt out for individual callbacks that never read it.
#[derive(Clone, Copy, Default)]
pub(crate) enum HookContext {
    #[default]
    Full,
    Empty,
}

impl HookContext {
    pub(crate) fn select(self, context: &AgentContext) -> &AgentContext {
        static EMPTY: AgentContext = AgentContext {
            messages: Vec::new(),
            tools: None,
        };
        match self {
            Self::Full => context,
            Self::Empty => &EMPTY,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct HookContexts {
    pub(crate) prepare: HookContext,
    pub(crate) before: HookContext,
    pub(crate) after: HookContext,
}

impl super::Agent {
    /// Append material to a prepared request, keeping the installed hook's
    /// input policy. Never run the callback while holding the agent lock.
    pub fn on_prepared_context(&self, append: impl Fn(&mut AgentContext) + Send + Sync + 'static) {
        let append = Arc::new(append);
        let mut config = super::lock(&self.inner.config);
        let previous = config.prepare_request.take();
        config.prepare_request = Some(Arc::new(move |request, signal| {
            let previous = previous.clone();
            let append = Arc::clone(&append);
            Box::pin(async move {
                let mut update = previous?(request, signal.clone()).await?;
                if let Some(context) = &mut update.context
                    && !signal.as_ref().is_some_and(CancellationToken::is_cancelled)
                {
                    append(context);
                }
                Some(update)
            })
        }));
    }

    /// Install the session callbacks for top-level requests and tool calls.
    /// They receive an empty AgentContext. The session rebuilds the request
    /// from the active Work and checks calls using its own live state.
    /// Replacing any callback through its ordinary setter restores that
    /// callback's full context. Tool execution itself always sees the full scope.
    pub fn set_context_free_session_hooks(
        &self,
        before: Option<BeforeToolCallFn>,
        after: Option<AfterToolCallFn>,
        prepare: PrepareRequestFn,
    ) {
        let mut config = super::lock(&self.inner.config);
        config.before_tool_call = before;
        config.after_tool_call = after;
        config.prepare_request = Some(prepare);
        config.hook_contexts = HookContexts {
            prepare: HookContext::Empty,
            before: HookContext::Empty,
            after: HookContext::Empty,
        };
    }
}

/// Capture the finish hook together with all other settings at run start.
pub(crate) struct RunConfig {
    pub(crate) settings: AgentLoopConfig,
    pub(crate) hook_contexts: HookContexts,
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
            hook_contexts: HookContexts::default(),
        }
    }
}
