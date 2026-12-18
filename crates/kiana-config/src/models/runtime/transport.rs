//! Reuse a configured provider connection pool per redirect policy.
//! The same transport can be wrapped with a final request admission check.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_ai::AiError;
use kiana_ai::http::HttpClient;
use kiana_ai::http::reqwest_client::ReqwestHttpClient;
use kiana_core::http_dispatcher::http_idle_read_timeout;

/// Shared provider transport for callers that wrap the final HTTP request
/// with a local admission check. Retains the configured idle timeout.
pub fn runtime_http_client(no_redirects: bool) -> Result<Arc<dyn HttpClient>, AiError> {
    type CachedClient = Mutex<Option<(Option<Duration>, Arc<dyn HttpClient>)>>;
    static CLIENT: CachedClient = Mutex::new(None);
    static NO_REDIRECT_CLIENT: CachedClient = Mutex::new(None);
    let cache = if no_redirects {
        &NO_REDIRECT_CLIENT
    } else {
        &CLIENT
    };
    let mut cached = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let read_timeout = http_idle_read_timeout();
    if let Some((timeout, client)) = cached.as_ref()
        && *timeout == read_timeout
    {
        return Ok(Arc::clone(client));
    }
    let client = if no_redirects {
        ReqwestHttpClient::with_read_timeout_no_redirects(read_timeout)
    } else {
        ReqwestHttpClient::with_read_timeout(read_timeout)
    }?
    .shared();
    *cached = Some((read_timeout, Arc::clone(&client)));
    Ok(client)
}
