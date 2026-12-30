//! 将请求缓存的命中情况和未命中原因汇成只读快照，供会话诊断使用。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use kiana_agent_core::agent::{Subscription, WeakAgent};
use kiana_agent_core::types::TransformContextFn;
use kiana_agent_core::{Agent, AgentContext, AgentEvent, AgentMessage};
use kiana_ai::request_policy::prompt_cache_lifetime_seconds;
use kiana_ai::types::{Message, Model, PromptCacheTier, SystemMessage, Usage, UserContent};
use kiana_ai::utils::text::get_system_message_text;
use kiana_ai::utils::transcript::get_current_system_message;
use kiana_resources::system_prompt::DYNAMIC_BOUNDARY;
pub use kiana_session_core::cache_stats::CacheMissReason;
use kiana_session_core::messages::{
    COMPACTION_SUMMARY_PREFIX, COMPACTION_SUMMARY_SUFFIX, CompactionSummaryMessage,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::lock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CacheMissCount {
    pub requests: u64,
    pub tokens: u64,
}

/// Cumulative provider-observed input misses for one bound agent. A request with uncached input
/// contributes to one cause. The latest reason refers to the most recent request with a miss.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CacheLedgerSnapshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_reason: Option<CacheMissReason>,
    pub normal_suffix_growth: CacheMissCount,
    pub compaction_repay: CacheMissCount,
    pub upstream_ttl_expired: CacheMissCount,
    pub model_or_prefix_changed: CacheMissCount,
    pub provider_miss: CacheMissCount,
}

impl CacheLedgerSnapshot {
    pub(super) fn record(&mut self, reason: CacheMissReason, tokens: u64) {
        if tokens == 0 {
            return;
        }
        self.latest_reason = Some(reason);
        let count = match reason {
            CacheMissReason::NormalSuffixGrowth => &mut self.normal_suffix_growth,
            CacheMissReason::CompactionRepay => &mut self.compaction_repay,
            CacheMissReason::UpstreamTtlExpired => &mut self.upstream_ttl_expired,
            CacheMissReason::ModelOrPrefixChanged => &mut self.model_or_prefix_changed,
            CacheMissReason::ProviderMiss => &mut self.provider_miss,
        };
        count.requests = count.requests.saturating_add(1);
        count.tokens = count.tokens.saturating_add(tokens);
    }
}

pub(super) fn missed_tokens(usage: &Usage) -> u64 {
    usage.input.saturating_add(usage.cache_write)
}

pub(super) struct CacheObserver {
    ledger: Arc<Mutex<CacheLedger>>,
    active: Arc<AtomicBool>,
    subscription: Subscription,
    agent: WeakAgent,
    installed_transform: Option<TransformContextFn>,
    previous_transform: Option<TransformContextFn>,
}

impl CacheObserver {
    pub(super) fn bind(agent: &Agent) -> Self {
        let ledger = Arc::new(Mutex::new(CacheLedger::default()));
        let active = Arc::new(AtomicBool::new(true));
        let (installed_transform, previous_transform) =
            observe_final_prompt(agent, &ledger, &active);
        let observed = Arc::clone(&ledger);
        let subscription_active = Arc::clone(&active);
        let subscription = agent.subscribe(Arc::new(move |event, _| {
            let observed = Arc::clone(&observed);
            let subscription_active = Arc::clone(&subscription_active);
            Box::pin(async move {
                if !subscription_active.load(Ordering::Acquire) {
                    return;
                }
                match event {
                    AgentEvent::MessageEnd { message } => {
                        if let Some(assistant) = message.as_assistant() {
                            lock(&observed).finish(&assistant.usage);
                        }
                    }
                    AgentEvent::AgentEnd { .. } => lock(&observed).pending = None,
                    _ => {}
                }
            })
        }));
        Self {
            ledger,
            active,
            subscription,
            agent: agent.downgrade(),
            installed_transform,
            previous_transform,
        }
    }

    pub(super) fn prepare(
        &self,
        context: &AgentContext,
        model: &Model,
        system: Option<&SystemMessage>,
    ) -> (TrackedCacheRequest, Option<CacheLedgerSnapshot>) {
        let request = RequestCacheContext::new(context, model, system);
        let mut ledger = lock(&self.ledger);
        ledger.sequence += 1;
        let id = ledger.sequence;
        ledger.pending = Some(request);
        (
            TrackedCacheRequest {
                ledger: Arc::clone(&self.ledger),
                id,
            },
            ledger.snapshot(),
        )
    }
}

fn observe_final_prompt(
    agent: &Agent,
    ledger: &Arc<Mutex<CacheLedger>>,
    active: &Arc<AtomicBool>,
) -> (Option<TransformContextFn>, Option<TransformContextFn>) {
    let Some(previous) = agent.transform_context() else {
        return (None, None);
    };
    let previous_for_hook = Arc::clone(&previous);
    let ledger = Arc::downgrade(ledger);
    let active = Arc::clone(active);
    let installed: TransformContextFn = Arc::new(move |messages, signal| {
        let previous = Arc::clone(&previous_for_hook);
        let ledger = ledger.clone();
        let active = Arc::clone(&active);
        Box::pin(async move {
            let messages = previous(messages, signal.clone()).await;
            if active.load(Ordering::Acquire)
                && !signal.as_ref().is_some_and(CancellationToken::is_cancelled)
                && let Some(ledger) = ledger.upgrade()
                && let Some(pending) = &mut lock(&ledger).pending
            {
                let systems: Vec<_> = messages
                    .iter()
                    .filter_map(|message| match message.as_standard()? {
                        system @ Message::System(_) => Some(system.clone()),
                        _ => None,
                    })
                    .collect();
                let system = get_current_system_message(&systems);
                // Keep prepare-time reports intact and use the transformed prefix for usage.
                pending.prefix = static_prefix_digest(system.as_ref());
                pending.started = Instant::now();
            }
            messages
        })
    });
    agent.set_transform_context(Some(Arc::clone(&installed)));
    (Some(installed), Some(previous))
}

impl Drop for CacheObserver {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        self.subscription.unsubscribe();
        if let Some(installed) = self.installed_transform.take()
            && let Some(agent) = self.agent.upgrade()
            && agent
                .transform_context()
                .is_some_and(|current| Arc::ptr_eq(&current, &installed))
        {
            agent.set_transform_context(self.previous_transform.take());
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct TrackedCacheRequest {
    ledger: Arc<Mutex<CacheLedger>>,
    id: u64,
}

impl TrackedCacheRequest {
    pub(super) fn finish(&self, usage: &Usage) -> Option<CacheLedgerSnapshot> {
        let mut ledger = lock(&self.ledger);
        if self.id != ledger.sequence {
            return None;
        }
        // Legacy report consumers may apply the same usage after the assistant event.
        ledger.finish(usage);
        ledger.snapshot()
    }
}

#[derive(Debug, Default)]
struct CacheLedger {
    sequence: u64,
    pending: Option<RequestCacheContext>,
    previous: Option<SettledCacheRequest>,
    counts: CacheLedgerSnapshot,
}

impl CacheLedger {
    fn finish(&mut self, usage: &Usage) {
        let Some(request) = self.pending.take() else {
            return;
        };
        let missed = missed_tokens(usage);
        if missed == 0 && usage.cache_read == 0 {
            return;
        }
        let reason = self
            .previous
            .as_ref()
            .map_or(CacheMissReason::NormalSuffixGrowth, |previous| {
                previous.classify(&request, usage)
            });
        self.counts.record(reason, missed);
        let tier = self.effective_tier(&request, usage);
        let ttl_seconds = request.ttl_seconds(tier);
        self.previous = Some(SettledCacheRequest {
            context: request,
            completed: Instant::now(),
            cached_tokens: usage.cache_read.saturating_add(usage.cache_write),
            tier,
            ttl_seconds,
        });
    }

    fn effective_tier(
        &self,
        request: &RequestCacheContext,
        usage: &Usage,
    ) -> Option<PromptCacheTier> {
        if usage.cache_write != 0 {
            return usage.cache_write1h.map(|long_tokens| {
                if long_tokens > 0 {
                    PromptCacheTier::Long
                } else {
                    PromptCacheTier::Short
                }
            });
        }
        self.previous
            .as_ref()
            .filter(|previous| {
                usage.cache_read != 0
                    && previous.context.same_prefix(request)
                    && previous.context.compaction == request.compaction
            })
            .and_then(|previous| previous.tier)
    }

    fn snapshot(&self) -> Option<CacheLedgerSnapshot> {
        self.previous.as_ref().map(|_| self.counts)
    }
}

#[derive(Debug)]
struct RequestCacheContext {
    started: Instant,
    model: [u8; 32],
    prefix: [u8; 32],
    compaction: Option<[u8; 32]>,
    short_ttl_seconds: Option<f64>,
    long_ttl_seconds: Option<f64>,
}

impl RequestCacheContext {
    fn new(context: &AgentContext, model: &Model, system: Option<&SystemMessage>) -> Self {
        let identity = digest(&[&model.provider, &model.id, &model.api, &model.base_url]);
        let compaction = context.messages.iter().rev().find_map(compaction_marker);
        Self {
            started: Instant::now(),
            model: identity,
            prefix: static_prefix_digest(system),
            compaction,
            short_ttl_seconds: prompt_cache_lifetime_seconds(model, PromptCacheTier::Short),
            long_ttl_seconds: prompt_cache_lifetime_seconds(model, PromptCacheTier::Long),
        }
    }

    fn same_prefix(&self, other: &Self) -> bool {
        self.model == other.model && self.prefix == other.prefix
    }

    fn ttl_seconds(&self, tier: Option<PromptCacheTier>) -> Option<f64> {
        match tier {
            Some(PromptCacheTier::Short) => self.short_ttl_seconds,
            Some(PromptCacheTier::Long) => self.long_ttl_seconds,
            // Without provider tier evidence, require all declared tiers to have expired.
            None => self
                .short_ttl_seconds
                .into_iter()
                .chain(self.long_ttl_seconds)
                .reduce(f64::max),
        }
    }
}

#[derive(Debug)]
struct SettledCacheRequest {
    context: RequestCacheContext,
    completed: Instant,
    cached_tokens: u64,
    tier: Option<PromptCacheTier>,
    ttl_seconds: Option<f64>,
}

impl SettledCacheRequest {
    fn classify(&self, request: &RequestCacheContext, usage: &Usage) -> CacheMissReason {
        if !self.context.same_prefix(request) {
            return CacheMissReason::ModelOrPrefixChanged;
        }
        if request.compaction.is_some() && request.compaction != self.context.compaction {
            return CacheMissReason::CompactionRepay;
        }
        if usage.cache_read < self.cached_tokens {
            if self.ttl_seconds.is_some_and(|seconds| {
                request
                    .started
                    .saturating_duration_since(self.completed)
                    .as_secs_f64()
                    >= seconds
            }) {
                return CacheMissReason::UpstreamTtlExpired;
            }
            return CacheMissReason::ProviderMiss;
        }
        CacheMissReason::NormalSuffixGrowth
    }
}

fn static_prefix_digest(system: Option<&SystemMessage>) -> [u8; 32] {
    let prompt = system.map(get_system_message_text).unwrap_or_default();
    let prefix = prompt
        .split_once(DYNAMIC_BOUNDARY)
        .map_or(prompt.as_str(), |(prefix, _)| prefix);
    Sha256::digest(prefix).into()
}

fn compaction_marker(message: &AgentMessage) -> Option<[u8; 32]> {
    if let Some(summary) = CompactionSummaryMessage::from_agent_message(message) {
        return Some(digest(&[
            &(summary.timestamp as i64).to_string(),
            &summary.summary,
        ]));
    }
    // The same compacted history can also be inspected after projection to provider messages.
    let Message::User(user) = message.as_standard()? else {
        return None;
    };
    let UserContent::Text(content) = &user.content else {
        return None;
    };
    let summary = content
        .strip_prefix(COMPACTION_SUMMARY_PREFIX)?
        .strip_suffix(COMPACTION_SUMMARY_SUFFIX)?;
    Some(digest(&[&user.timestamp.to_string(), summary]))
}

fn digest(segments: &[&str]) -> [u8; 32] {
    let mut digest = Sha256::new();
    for segment in segments {
        digest.update((segment.len() as u64).to_le_bytes());
        digest.update(segment);
    }
    digest.finalize().into()
}
