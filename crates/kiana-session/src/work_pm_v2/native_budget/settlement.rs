//! Reconcile one metered transport attempt with its own completed response.
//! Unfinished streams, ambiguous retries and partial usage keep the quote.

use futures::FutureExt;
use kiana_ai::AssistantMessageEventStream;
use kiana_ai::models::calculate_cost;
use kiana_ai::types::{AssistantMessage, StopReason};

use super::{Admission, Arc, Model, Mutex, RequestBudget};

pub(super) enum Grant {
    Unmetered,
    FullWindow,
    Measured(Arc<Ticket>),
}

pub(super) struct Ticket {
    pub worker: String,
    pub model: Model,
    attempts: Mutex<Attempts>,
}

#[derive(Default)]
enum Attempts {
    #[default]
    None,
    One(u64, f64),
    Multiple,
}

impl Ticket {
    pub fn new(worker: &str, model: &Model) -> Arc<Self> {
        Arc::new(Self {
            worker: worker.into(),
            model: model.clone(),
            attempts: Mutex::default(),
        })
    }

    pub fn sent(&self, sequence: u64, quote: f64) {
        let mut attempts = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        *attempts = match *attempts {
            Attempts::None => Attempts::One(sequence, quote),
            _ => Attempts::Multiple,
        };
    }

    fn reconcile(&self, response: AssistantMessage) -> Option<(u64, f64, f64)> {
        let Attempts::One(sequence, quote) = *self.attempts.lock().ok()? else {
            return None;
        };
        if response.provider != self.model.provider
            || response.api != self.model.api
            || response.model != self.model.id
            || response.error_message.is_some()
            || !matches!(
                response.stop_reason,
                StopReason::Stop | StopReason::ToolUse | StopReason::Length
            )
        {
            return None;
        }
        let mut usage = response.usage;
        let input = usage
            .input
            .checked_add(usage.cache_read)?
            .checked_add(usage.cache_write)?;
        if input == 0
            || usage.output == 0
            || usage.total_tokens != input.checked_add(usage.output)?
        {
            return None;
        }
        let reported = usage.cost.total;
        let catalog = calculate_cost(&self.model, &mut usage).total;
        if !reported.is_finite() || reported < 0.0 || !catalog.is_finite() || catalog <= 0.0 {
            return None;
        }
        Some((sequence, quote, reported.max(catalog)))
    }
}

pub(super) struct Pending {
    ticket: Arc<Ticket>,
    stream: AssistantMessageEventStream,
}

impl Admission {
    pub(super) fn observe(&self, ticket: Arc<Ticket>, stream: &AssistantMessageEventStream) {
        let mut budgets = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(budget) = budgets.get_mut(&ticket.worker)
            && !budget.sealed
        {
            // Keep at most one handle per worker. If two calls overlap, a
            // displaced call stays fully reserved rather than being refunded.
            budget.pending = Some(Pending {
                ticket,
                stream: stream.clone(),
            });
        }
    }
}

impl RequestBudget {
    pub(super) fn settle(&mut self) {
        // result() reads the terminal slot without draining any UI events.
        // Never await a provider while holding the admission mutex.
        if let Some(Pending { ticket, stream }) = self.pending.take()
            && let Some(Ok(message)) = stream.result().now_or_never()
            && let Some((sequence, quote, cost)) = ticket.reconcile(message)
        {
            self.admitted_usd = (self.admitted_usd - quote).max(0.0) + cost;
            self.activity.settled = self.activity.settled.saturating_add(1);
            if let Some(attempt) = self
                .activity
                .recent
                .iter_mut()
                .find(|row| row.sequence == sequence)
            {
                attempt.state = super::RequestState::Settled;
                attempt.settled_usd = Some(cost);
            }
        }
    }
}
