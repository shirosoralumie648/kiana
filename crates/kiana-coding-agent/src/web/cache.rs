//! 进程内抓取缓存，按最近访问顺序淘汰，以写入时间计算有效期。

use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use url::Url;

use super::fetch::FetchedPage;
use super::http::WebTransport;

const CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const CACHE_MAX_BYTES: usize = 50 * 1024 * 1024;
const CACHE_MAX_ENTRIES: usize = 256;

#[derive(Clone)]
pub(super) struct CachedPage {
    pub page: FetchedPage,
    pub redirects: Vec<Url>,
}

#[derive(PartialEq, Eq, Hash)]
pub(super) struct CacheKey {
    url: String,
    transport_id: usize,
    max_chars: usize,
}

impl CacheKey {
    pub fn new(url: &Url, transport: &Arc<dyn WebTransport>, max_chars: usize) -> Self {
        Self {
            url: url.to_string(),
            transport_id: Arc::as_ptr(transport).cast::<()>() as usize,
            max_chars,
        }
    }
}

struct Entry {
    transport: Weak<dyn WebTransport>,
    value: CachedPage,
    inserted_at: Instant,
    bytes: usize,
}

#[derive(Default)]
struct State {
    entries: IndexMap<CacheKey, Entry>,
    bytes: usize,
}

pub(super) struct FetchCache {
    state: Mutex<State>,
    max_entries: usize,
    max_bytes: usize,
    ttl: Duration,
    now: Box<dyn Fn() -> Instant + Send + Sync>,
}

impl FetchCache {
    fn new(
        max_entries: usize,
        max_bytes: usize,
        ttl: Duration,
        now: impl Fn() -> Instant + Send + Sync + 'static,
    ) -> Self {
        Self {
            state: Mutex::default(),
            max_entries,
            max_bytes,
            ttl,
            now: Box::new(now),
        }
    }

    pub fn shared() -> &'static Self {
        static CACHE: OnceLock<FetchCache> = OnceLock::new();
        CACHE.get_or_init(|| Self::new(CACHE_MAX_ENTRIES, CACHE_MAX_BYTES, CACHE_TTL, Instant::now))
    }

    pub fn get(&self, key: &CacheKey) -> Option<CachedPage> {
        let mut state = self.state.lock().expect("web fetch cache lock");
        let (key, entry) = state.entries.shift_remove_entry(key)?;
        if (self.now)().saturating_duration_since(entry.inserted_at) >= self.ttl
            || entry.transport.strong_count() == 0
        {
            state.bytes -= entry.bytes;
            return None;
        }
        let value = entry.value.clone();
        state.entries.insert(key, entry);
        Some(value)
    }

    pub fn insert(&self, key: CacheKey, transport: &Arc<dyn WebTransport>, value: CachedPage) {
        let bytes = key.url.len()
            + value.page.url.len()
            + value.page.final_url.len()
            + value.page.content_type.len()
            + value.page.content.len()
            + value
                .redirects
                .iter()
                .map(|url| url.as_str().len())
                .sum::<usize>();
        if self.max_entries == 0 || bytes > self.max_bytes {
            return;
        }
        let mut state = self.state.lock().expect("web fetch cache lock");
        if let Some(entry) = state.entries.shift_remove(&key) {
            state.bytes -= entry.bytes;
        }
        let now = (self.now)();
        let mut expired_bytes = 0;
        state.entries.retain(|_, entry| {
            let keep = now.saturating_duration_since(entry.inserted_at) < self.ttl
                && entry.transport.strong_count() != 0;
            if !keep {
                expired_bytes += entry.bytes;
            }
            keep
        });
        state.bytes -= expired_bytes;
        while state.entries.len() >= self.max_entries || state.bytes + bytes > self.max_bytes {
            let (_, entry) = state.entries.shift_remove_index(0).expect("cached entry");
            state.bytes -= entry.bytes;
        }
        state.bytes += bytes;
        state.entries.insert(
            key,
            Entry {
                transport: Arc::downgrade(transport),
                value,
                inserted_at: now,
                bytes,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::fetch::{FetchOptions, fetch_one, fetch_urls};
    use super::super::test_support::{ScriptedTransport, redirect, response};
    use super::*;

    const A: &str = "https://93.184.216.34/cache-a";
    const B: &str = "https://93.184.216.34/cache-b";
    const C: &str = "https://93.184.216.34/cache-c";

    #[tokio::test]
    async fn web_fetch_cache_reuses_a_page_and_normalizes_http() {
        let transport = ScriptedTransport::new(vec![Ok(response(A, "text/plain", "cached"))]);
        let options = FetchOptions::new(transport.clone());
        let http = A.replacen("https://", "http://", 1);
        for url in [&http, &http, A] {
            let batch = fetch_urls(&[url.to_owned()], &options).await;
            assert!(batch.failures.is_empty(), "{:?}", batch.failures);
            assert_eq!(batch.pages[0].url, url);
            assert_eq!(batch.pages[0].final_url, A);
            assert_eq!(batch.pages[0].content, "cached");
        }
        assert_eq!(transport.requests().len(), 1);
        assert_eq!(transport.requests()[0].url, A);
    }

    #[tokio::test]
    async fn web_fetch_cache_expires_without_waiting_or_extending_ttl_on_hit() {
        let start = Instant::now();
        let elapsed = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let clock = Arc::clone(&elapsed);
        let cache = FetchCache::new(2, 4096, CACHE_TTL, move || {
            start + Duration::from_secs(clock.load(std::sync::atomic::Ordering::Relaxed))
        });
        let transport = ScriptedTransport::new(vec![
            Ok(response(A, "text/plain", "old")),
            Ok(response(A, "text/plain", "new")),
        ]);
        let options = FetchOptions::new(transport.clone());
        assert_eq!(fetch_one(A, &options, &cache).await.unwrap().content, "old");
        elapsed.store(
            CACHE_TTL.as_secs() - 1,
            std::sync::atomic::Ordering::Relaxed,
        );
        assert_eq!(fetch_one(A, &options, &cache).await.unwrap().content, "old");
        assert_eq!(transport.requests().len(), 1);
        elapsed.store(CACHE_TTL.as_secs(), std::sync::atomic::Ordering::Relaxed);
        assert_eq!(fetch_one(A, &options, &cache).await.unwrap().content, "new");
        assert_eq!(transport.requests().len(), 2);
    }

    #[tokio::test]
    async fn web_fetch_cache_evicts_the_least_recently_used_entry() {
        let cache = FetchCache::new(2, 4096, CACHE_TTL, Instant::now);
        let transport = ScriptedTransport::new(vec![
            Ok(response(A, "text/plain", "a")),
            Ok(response(B, "text/plain", "b")),
            Ok(response(C, "text/plain", "c")),
        ]);
        let options = FetchOptions::new(transport.clone());
        for url in [A, B, A, C] {
            fetch_one(url, &options, &cache).await.unwrap();
        }
        let key = |url| {
            CacheKey::new(
                &Url::parse(url).unwrap(),
                &options.transport,
                options.max_chars,
            )
        };
        assert!(cache.get(&key(A)).is_some());
        assert!(cache.get(&key(B)).is_none());
        assert!(cache.get(&key(C)).is_some());
        assert_eq!(transport.requests().len(), 3);
    }

    #[tokio::test]
    async fn web_fetch_cache_never_stores_urls_rejected_by_ssrf() {
        let cache = FetchCache::new(2, 4096, CACHE_TTL, Instant::now);
        let transport = ScriptedTransport::new(vec![]);
        let options = FetchOptions::new(transport.clone());
        for _ in 0..2 {
            let failure = fetch_one("http://127.0.0.1/cache", &options, &cache)
                .await
                .unwrap_err();
            assert!(failure.reason.contains("blocked private"));
        }
        assert!(cache.state.lock().unwrap().entries.is_empty());
        assert!(transport.requests().is_empty());
    }

    #[tokio::test]
    async fn web_fetch_cache_rechecks_redirect_permissions_in_the_current_session() {
        let cache = FetchCache::new(2, 4096, CACHE_TTL, Instant::now);
        let transport = ScriptedTransport::new(vec![
            Ok(redirect(A, 301, B)),
            Ok(response(B, "text/plain", "redirected")),
        ]);
        let mut options = FetchOptions::new(transport.clone());
        assert_eq!(
            fetch_one(A, &options, &cache).await.unwrap().content,
            "redirected"
        );
        options.redirect_url_check = Some(Arc::new(|target| {
            assert_eq!(target.as_str(), B);
            Err("Redirect denied by current session".to_owned())
        }));
        let failure = fetch_one(A, &options, &cache).await.unwrap_err();
        assert!(
            failure
                .reason
                .contains("Redirect denied by current session")
        );
        assert_eq!(transport.requests().len(), 2);
    }
}
