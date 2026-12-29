//! Provider registry generations. Call `advance` while the provider table is locked.
use std::sync::{Arc, atomic::Ordering};

use super::{ModelsState, Provider};

pub(super) fn get(state: &ModelsState, id: &str) -> Option<Arc<dyn Provider>> {
    state
        .providers
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .cloned()
}

pub(super) fn snapshot(state: &ModelsState, id: &str) -> Option<(Arc<dyn Provider>, u64)> {
    let providers = state.providers.lock().unwrap_or_else(|e| e.into_inner());
    let provider = providers.get(id)?.clone();
    let epoch = state.provider_epoch.load(Ordering::SeqCst);
    (epoch != u64::MAX).then_some((provider, epoch))
}

pub(super) fn insert(state: &ModelsState, provider: Arc<dyn Provider>) {
    let mut providers = state.providers.lock().unwrap_or_else(|e| e.into_inner());
    providers.insert(provider.id().to_owned(), provider);
    advance(state);
}

pub(super) fn remove(state: &ModelsState, id: &str) {
    let mut providers = state.providers.lock().unwrap_or_else(|e| e.into_inner());
    providers.shift_remove(id);
    advance(state);
}

pub(super) fn clear(state: &ModelsState) {
    let mut providers = state.providers.lock().unwrap_or_else(|e| e.into_inner());
    providers.clear();
    advance(state);
}

fn advance(state: &ModelsState) {
    // Once exhausted the counter remains MAX, and snapshot() fails closed.
    if state
        .provider_epoch
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |value| {
            value.checked_add(1)
        })
        .is_err()
    {
        tracing::warn!("provider generation exhausted; attestation disabled");
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;

    #[test]
    fn provider_snapshot_generation_detects_replacement_and_restoration() {
        let models = create_models(CreateModelsOptions::default());
        let original = crate::providers::openai::openai_provider();
        let replacement = crate::providers::openai::openai_provider();
        models.set_provider(original.clone());
        let (before, generation) = models.provider_snapshot("openai").unwrap();
        assert!(Arc::ptr_eq(&before, &original));
        models.set_provider(replacement);
        models.set_provider(original.clone());
        let (after, later) = models.provider_snapshot("openai").unwrap();
        assert!(Arc::ptr_eq(&after, &original));
        assert_ne!(generation, later);
    }

    #[test]
    fn exhausted_generation_cannot_produce_a_snapshot() {
        let models = ModelsImpl::new(CreateModelsOptions::default());
        models
            .state
            .provider_epoch
            .store(u64::MAX - 1, std::sync::atomic::Ordering::SeqCst);
        models.set_provider(crate::providers::openai::openai_provider());
        assert!(models.provider_snapshot("openai").is_none());
        models.set_provider(crate::providers::openai::openai_provider());
        assert!(models.provider_snapshot("openai").is_none());
    }
}
