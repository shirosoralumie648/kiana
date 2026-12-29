//! Conservative provider admission for governed Work using the native Fleet executor.

mod review_transport;
mod settlement;
mod text_request;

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
    AgentId, Fleet, FleetAuthority, FleetContext, FleetError, FleetExecutor, FleetRead,
    ProviderActivity, RequestActivity, RequestState, SessionFleetExecutor,
};
use settlement::{Grant, Pending};

const DECLINED: &str =
    "Work budget cannot cover this provider request at the configured model limits";

/// Classify the host executor's fixed diagnostics. The caller must never
/// forward a provider error body or candidate output to the public workflow.
pub(super) fn budget_declined(read: &FleetRead) -> bool {
    read.receipt.as_ref().is_some_and(|receipt| {
        receipt.conclusion == "Failed"
            && receipt.unknowns_and_risks.iter().any(|reason| {
                reason == "agent budget exhausted"
                    || reason.contains(DECLINED)
                    || reason.ends_with("fleet agent budget exhausted")
            })
    })
}

#[derive(Default)]
struct RequestBudget {
    /// Never return an in-flight reservation to the balance. A cancelled provider
    /// call may have incurred billable work without emitting usage.
    admitted_usd: f64,
    limit_usd: f64,
    unpriced: bool,
    attempts_started: u64,
    sealed: bool,
    pending: Option<Pending>,
    activity: ProviderActivity,
}

#[derive(Default, Clone)]
struct Admission(Arc<Mutex<BTreeMap<String, RequestBudget>>>, bool);

struct WorkFleetExecutor {
    session: SessionFleetExecutor,
    admission: Admission,
}

impl AgentSession {
    /// Construct AF-S2 Fleet with native Work request admission. The executor's
    /// agent loop, tools, permission gates, and lifecycle remain the shared ones.
    pub fn work_fleet(&self, authority: FleetAuthority) -> Fleet {
        self.work_fleet_with_limit(authority, None, None)
    }

    /// Evaluation-only Fleet that permits at most one provider attempt per reviewer.
    #[cfg(feature = "eval-review")]
    #[doc(hidden)]
    pub fn work_fleet_for_review_trial(
        &self,
        authority: FleetAuthority,
    ) -> Result<Fleet, FleetError> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_gzip()
            .no_deflate()
            .no_brotli()
            .no_zstd()
            .build()
            .map_err(|_| FleetError::Executor("cannot create isolated review transport".into()))?;
        let client =
            kiana_ai::http::reqwest_client::ReqwestHttpClient::from_client(client).shared();
        Ok(self.work_fleet_with_limit(authority, Some(client), self.model()))
    }

    fn work_fleet_with_limit(
        &self,
        authority: FleetAuthority,
        trial_client: Option<kiana_ai::http::SharedHttpClient>,
        expected_model: Option<Model>,
    ) -> Fleet {
        let admission = Admission(Default::default(), trial_client.is_some());
        let guard = admission.clone();
        let models = self.model_runtime().clone();
        let stream: StreamFn = Arc::new(move |model, context, options| {
            let mut options = options.unwrap_or_default();
            if let Some(client) = &trial_client {
                if expected_model.as_ref() != Some(&model) {
                    return Box::pin(async {
                        Err(AiError::new(
                            AiErrorKind::Request,
                            "review trial model changed",
                        ))
                    });
                }
                if options.base.fetch.is_some() || options.base.upstream_gateway.is_some() {
                    return Box::pin(async {
                        Err(AiError::new(
                            AiErrorKind::Request,
                            "review trial requires its isolated transport",
                        ))
                    });
                }
                options.base.fetch = Some(review_transport::once(client.clone()));
                let Some(max) = model.max_tokens.filter(|max| (1..=512).contains(max)) else {
                    return Box::pin(async {
                        Err(AiError::new(
                            AiErrorKind::Request,
                            "review trial requires a bounded output",
                        ))
                    });
                };
                if options.base.max_tokens == Some(0) {
                    return Box::pin(async {
                        Err(AiError::new(
                            AiErrorKind::Request,
                            "review trial requires a bounded output",
                        ))
                    });
                }
                options.base.max_tokens = Some(options.base.max_tokens.unwrap_or(max).min(max));
            }
            let grant = match guard.admit_request(&model, &mut options.base) {
                Ok(grant) => grant,
                Err(message) => {
                    return Box::pin(
                        async move { Err(AiError::new(AiErrorKind::Request, message)) },
                    );
                }
            };
            // Worker-level retries go through admission once per attempt.
            if !matches!(grant, Grant::Unmetered) {
                options.base.max_retries = Some(0);
            }
            let stream = models.stream_simple(&model, context.as_context(), options.into());
            if let Grant::Measured(ticket) = grant {
                guard.observe(ticket, &stream);
            }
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
                    ..Default::default()
                });
            budget.limit_usd = budget.limit_usd.min(limit_usd);
        }
        let id = context.agent_id().to_string();
        Box::pin(async move {
            let result = self.session.run(context).await;
            // Settle the final turn before Fleet saves its terminal checkpoint.
            if let Some(budget) = self
                .admission
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&id)
            {
                budget.settle();
            }
            result
        })
    }

    fn drains_on_cancel(&self) -> bool {
        self.session.drains_on_cancel()
    }

    fn seal_request_budget(&self, agent: AgentId) -> Option<f64> {
        self.admission.seal(&agent.to_string())
    }

    fn tighten_request_budget(&self, agent: AgentId, limit_usd: f64) {
        self.admission.tighten(&agent.to_string(), limit_usd);
    }

    fn provider_activity(&self, agent: AgentId) -> Option<ProviderActivity> {
        let budgets = self.admission.0.lock().ok()?;
        let budget = budgets.get(&agent.to_string())?;
        Some(ProviderActivity {
            committed_usd: budget.admitted_usd,
            ..budget.activity.clone()
        })
    }
}

impl Admission {
    fn tighten(&self, id: &str, limit_usd: f64) {
        let mut budgets = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(budget) = budgets.get_mut(id) {
            budget.limit_usd = budget.limit_usd.min(limit_usd);
        }
    }

    fn seal(&self, id: &str) -> Option<f64> {
        let mut budgets = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let budget = budgets.get_mut(id)?;
        budget.sealed = true;
        budget.settle();
        (!budget.unpriced).then_some(budget.admitted_usd)
    }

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
        budget.reserve(maximum_request_cost(model, requested_output)?)?;
        Ok(true)
    }
}

impl RequestBudget {
    fn reserve(&mut self, charge: f64) -> Result<u64, &'static str> {
        let total = self.admitted_usd + charge;
        if self.sealed || !total.is_finite() || charge < 0.0 {
            return Err(DECLINED);
        }
        let declined = total > self.limit_usd;
        let activity = &mut self.activity;
        let sequence = activity
            .admitted
            .saturating_add(activity.declined)
            .saturating_add(1);
        if activity.recent.len() >= 8 {
            activity.recent.remove(0);
        }
        activity.recent.push(RequestActivity {
            sequence,
            at_ms: crate::approval_broker::now_ms(),
            estimate_usd: charge,
            available_usd: (self.limit_usd - self.admitted_usd).max(0.0),
            state: if declined {
                RequestState::Declined
            } else {
                RequestState::Reserved
            },
            settled_usd: None,
        });
        if declined {
            activity.declined = activity.declined.saturating_add(1);
            return Err(DECLINED);
        }
        activity.admitted = activity.admitted.saturating_add(1);
        self.unpriced |= charge == 0.0;
        self.admitted_usd = total;
        Ok(sequence)
    }
}

pub(super) fn maximum_request_cost(
    model: &Model,
    requested_output: Option<u64>,
) -> Result<f64, &'static str> {
    let output = model
        .max_tokens
        .or(model.context_window)
        .map(|bound| bound.max(requested_output.unwrap_or_default()));
    request_cost(model, model.context_window, output)
}

fn request_cost(
    model: &Model,
    input: Option<u64>,
    output: Option<u64>,
) -> Result<f64, &'static str> {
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
    let input = quote(input, input_rate)?;
    let output = quote(output, output_rate)?;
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
                ..Default::default()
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
