//! Conservative provider admission for governed Work using the native Fleet executor.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use futures::future::LocalBoxFuture;
use kiana_agent_core::types::StreamFn;
use kiana_ai::types::Model;
use kiana_ai::{AiError, AiErrorKind};

use crate::agent_session::AgentSession;
use crate::fleet::registry::RoleRegistry;
use crate::fleet::{
    Fleet, FleetAuthority, FleetContext, FleetError, FleetExecutor, FleetRead, SessionFleetExecutor,
};

struct RequestBudget {
    /// Never return an in-flight reservation to the balance. A cancelled provider
    /// call may have incurred billable work without emitting usage.
    admitted_usd: f64,
    limit_usd: f64,
}

#[derive(Default, Clone)]
struct Admission(Arc<Mutex<BTreeMap<String, RequestBudget>>>);

struct WorkFleetExecutor {
    session: SessionFleetExecutor,
    admission: Admission,
}

impl AgentSession {
    /// Construct AF-S2 Fleet with native Work request admission. The executor's
    /// agent loop, tools, permission gates, and lifecycle remain the shared ones.
    pub fn work_fleet(&self, authority: FleetAuthority) -> Fleet {
        let admission = Admission::default();
        let guard = admission.clone();
        let models = self.model_runtime().clone();
        let stream: StreamFn = Arc::new(move |model, context, options| {
            let mut options = options.unwrap_or_default();
            match options
                .base
                .session_id
                .as_deref()
                .ok_or("Fleet provider request has no agent identity")
                .and_then(|id| guard.reserve(id, &model, options.base.max_tokens))
            {
                // Worker-level resilient retries go through admission once per
                // attempt. Avoid unaccounted retries inside the provider adapter.
                Ok(true) => options.base.max_retries = Some(0),
                Ok(false) => {}
                Err(message) => {
                    return Box::pin(
                        async move { Err(AiError::new(AiErrorKind::Request, message)) },
                    );
                }
            }
            let stream = models.stream_simple(&model, context.as_context(), options.into());
            Box::pin(async move { Ok(stream) })
        });
        let cwd = self.subagent_parent_context().cwd;
        let registry =
            RoleRegistry::for_workspace(&cwd, true).with_session_trust(self.settings_manager());
        let executor = WorkFleetExecutor {
            session: SessionFleetExecutor::with_stream(self.clone(), stream),
            admission,
        };
        Fleet::new(registry, cwd, authority, Rc::new(executor))
    }
}

impl FleetExecutor for WorkFleetExecutor {
    fn run(&self, context: FleetContext) -> LocalBoxFuture<'_, Result<FleetRead, FleetError>> {
        if let Some(limit_usd) = context.configuration().max_budget_usd {
            let mut budgets = self
                .admission
                .0
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let budget = budgets
                .entry(context.agent_id().to_string())
                .or_insert(RequestBudget {
                    admitted_usd: context.usage().1,
                    limit_usd,
                });
            budget.limit_usd = budget.limit_usd.min(limit_usd);
        }
        self.session.run(context)
    }

    fn drains_on_cancel(&self) -> bool {
        self.session.drains_on_cancel()
    }
}

impl Admission {
    fn reserve(
        &self,
        id: &str,
        model: &Model,
        requested_output: Option<u64>,
    ) -> Result<bool, &'static str> {
        let mut budgets = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let Some(budget) = budgets.get_mut(id) else {
            return Ok(false);
        };
        let charge = maximum_request_cost(model, requested_output)?;
        if budget.admitted_usd + charge > budget.limit_usd {
            return Err(
                "Work budget cannot cover this provider request at the configured model limits",
            );
        }
        budget.admitted_usd += charge;
        Ok(true)
    }
}

fn maximum_request_cost(model: &Model, requested_output: Option<u64>) -> Result<f64, &'static str> {
    // Both the provider's cache rates and any input price tier can apply to a
    // request. The metered catalog bound covers the worst of those rates.
    let prices = std::iter::once((
        model.cost.input,
        model.cost.output,
        model.cost.cache_read,
        model.cost.cache_write,
    ))
    .chain(
        model
            .cost
            .tiers
            .iter()
            .flatten()
            .map(|tier| (tier.input, tier.output, tier.cache_read, tier.cache_write)),
    );
    let mut input_rate = 0.0_f64;
    let mut output_rate = 0.0_f64;
    for (input, output, cache_read, cache_write) in prices {
        if [input, output, cache_read, cache_write]
            .into_iter()
            .any(|rate| !rate.is_finite() || rate < 0.0)
        {
            return Err("Work budget requires valid model pricing");
        }
        input_rate = input_rate.max(input * 2.0).max(cache_read).max(cache_write);
        output_rate = output_rate.max(output);
    }
    let input = quote(model.context_window, input_rate)?;
    let output_max = model.max_tokens.or(model.context_window);
    let output = quote(
        output_max.map(|bound| bound.max(requested_output.unwrap_or_default())),
        output_rate,
    )?;
    Ok(input + output)
}

fn quote(tokens: Option<u64>, rate: f64) -> Result<f64, &'static str> {
    if rate == 0.0 {
        return Ok(0.0);
    }
    let tokens = tokens
        .filter(|&limit| limit > 0)
        .ok_or("Work budget requires finite model token limits for priced requests")?;
    Ok(tokens as f64 * (rate / 1_000_000.0))
}

#[cfg(test)]
mod tests {
    use kiana_ai::types::{ModelCost, ModelCostTier};

    use super::*;

    #[test]
    fn maw_04_native_admission_prices_full_input_and_output_at_the_highest_rates() {
        let model = Model {
            context_window: Some(100_000),
            max_tokens: Some(10_000),
            cost: ModelCost {
                input: 1.0,
                output: 2.0,
                tiers: Some(vec![ModelCostTier {
                    input_tokens_above: 50_000.0,
                    input: 4.0,
                    output: 20.0,
                    cache_read: 3.0,
                    cache_write: 2.0,
                }]),
                ..Default::default()
            },
            ..Default::default()
        };
        let guard = Admission::default();
        guard.0.lock().unwrap().insert(
            "worker".into(),
            RequestBudget {
                admitted_usd: 0.0,
                limit_usd: 1.5,
            },
        );
        assert!((maximum_request_cost(&model, None).unwrap() - 1.0).abs() < 1e-12);
        assert!(guard.reserve("worker", &model, None).unwrap());
        assert!(guard.reserve("worker", &model, None).is_err());
        assert!(!guard.reserve("ordinary", &model, None).unwrap());
        assert!(
            maximum_request_cost(
                &Model {
                    context_window: None,
                    ..model
                },
                None
            )
            .is_err()
        );
    }
}
