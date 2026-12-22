use super::AgentSession;
use crate::work_context::ScopeStatus;
use kiana_ai::request_policy::{
    CacheSemantics, has_known_prompt_cache_lifetime, prompt_cache_lifetime_seconds,
};
use kiana_ai::types::{Model, PromptCacheTier};
use kiana_config::models::runtime::FieldSource;
use kiana_session_core::cache_stats::{
    QuoteCache, QuoteModel, SwitchQuote, recent_switch_usage, switch_quote,
};
use std::time::{SystemTime, UNIX_EPOCH};

impl AgentSession {
    /// Estimate locally from the authorized request view and configured prices.
    /// No provider is contacted and the current model is not changed.
    pub fn model_switch_quote(&self, next: &Model) -> Option<SwitchQuote> {
        let current = self.model()?;
        let (_, scope) = self.core.scoped_request_projection();
        let usage = (scope.status != ScopeStatus::Degraded)
            .then(|| recent_switch_usage(&scope.messages, &current))
            .flatten();
        let observed_cache = usage.is_some_and(|usage| {
            let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
                return false;
            };
            let retention = if usage.long_cache_writes {
                PromptCacheTier::Long
            } else {
                PromptCacheTier::Short
            };
            let Some(ttl) = prompt_cache_lifetime_seconds(&current, retention) else {
                return false;
            };
            u128::try_from(usage.last_request_ms)
                .ok()
                .and_then(|then| now.as_millis().checked_sub(then))
                .is_some_and(|elapsed| (elapsed as f64) < ttl * 1000.0)
                && (usage.cache_read > 0 || usage.last_cache_write > 0)
        });
        let profile = |model: &Model| {
            let origins = self.model_runtime().model_profile(model).origins;
            origins.cost != FieldSource::Unknown && origins.context_window != FieldSource::Unknown
        };
        Some(switch_quote(
            usage,
            QuoteModel {
                model: &current,
                price_known: profile(&current),
                cache: quote_cache(&current, observed_cache),
            },
            QuoteModel {
                model: next,
                price_known: profile(next),
                cache: quote_cache(next, has_known_prompt_cache_lifetime(next)),
            },
        ))
    }
}

fn quote_cache(model: &Model, has_evidence: bool) -> QuoteCache {
    if !CacheSemantics::for_model(&model.provider, &model.id).is_cached() {
        QuoteCache::Uncached
    } else if has_evidence {
        QuoteCache::Available
    } else {
        QuoteCache::Unknown
    }
}
