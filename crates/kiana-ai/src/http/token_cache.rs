//! Per-identity cache for credentials with a known lifetime.

use std::collections::HashMap;
use std::future::Future;
use std::hash::Hash;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::timers::Instant;
use tokio::sync::Mutex as AsyncMutex;

struct CachedToken<V> {
    value: V,
    refresh_at: Instant,
}

type TokenSlot<V> = Arc<AsyncMutex<Option<CachedToken<V>>>>;

/// Coalesces concurrent refreshes for the same credentials while allowing distinct keys
/// to refresh independently. Dropping or failing a refresh allows a waiter to try again.
pub struct ExpiringTokenCache<K, V> {
    entries: Mutex<HashMap<K, TokenSlot<V>>>,
    refresh_ahead: Duration,
}

impl<K: Eq + Hash, V: Clone> ExpiringTokenCache<K, V> {
    /// Refresh credentials this far ahead of their expiration.
    pub fn new(refresh_ahead: Duration) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            refresh_ahead,
        }
    }

    /// Resolve a cached credential or await the supplied refresh future. The successful
    /// refresh returns its remaining lifetime. Use `None` for a value without a known expiry.
    pub async fn get_or_try_refresh<E>(
        &self,
        key: K,
        refresh: impl Future<Output = Result<(V, Option<Duration>), E>>,
    ) -> Result<V, E> {
        let slot = self.slot(key);
        let mut token = slot.lock().await;
        if let Some(cached) = token.as_ref()
            && Instant::now() < cached.refresh_at
        {
            return Ok(cached.value.clone());
        }
        let (value, lifetime) = refresh.await?;
        *token = lifetime
            .and_then(|remaining| remaining.checked_sub(self.refresh_ahead))
            .and_then(|usable| Instant::now().checked_add(usable))
            .map(|refresh_at| CachedToken {
                value: value.clone(),
                refresh_at,
            });
        Ok(value)
    }

    fn slot(&self, key: K) -> TokenSlot<V> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        entries.retain(|_, slot| {
            Arc::strong_count(slot) > 1
                || slot
                    .try_lock()
                    .is_ok_and(|token| token.as_ref().is_some_and(|cached| now < cached.refresh_at))
        });
        Arc::clone(entries.entry(key).or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn coalesces_refreshes_per_key_and_refreshes_before_expiry() {
        let cache = ExpiringTokenCache::new(Duration::from_secs(10));
        let first = cache.get_or_try_refresh("one", async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            Ok::<_, ()>(("first", Some(Duration::from_secs(60))))
        });
        let second = cache.get_or_try_refresh("one", async { panic!("duplicate refresh") });
        let other = cache.get_or_try_refresh("two", async {
            Ok::<_, ()>(("other", Some(Duration::from_secs(60))))
        });
        let (first, second, other): (_, Result<_, ()>, _) = tokio::join!(first, second, other);
        assert_eq!(first, Ok("first"));
        assert_eq!(second, first);
        assert_eq!(other, Ok("other"));
        tokio::time::advance(Duration::from_secs(50)).await;
        assert_eq!(
            cache
                .get_or_try_refresh("one", async { Ok::<_, ()>(("next", None)) })
                .await,
            Ok("next")
        );
        assert_eq!(
            cache
                .get_or_try_refresh("one", async { Err::<(&str, _), _>("refresh failed") })
                .await,
            Err("refresh failed")
        );
        assert_eq!(
            cache
                .get_or_try_refresh("one", async { Ok::<_, ()>(("recovered", None)) })
                .await,
            Ok("recovered")
        );
    }
}
