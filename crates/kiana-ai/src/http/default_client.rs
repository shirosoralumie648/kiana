//! Process-wide default reqwest connection pool.

use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use super::HttpError;
use super::reqwest_client::ReqwestHttpClient;

struct DefaultClient {
    read_timeout: Option<Duration>,
    client: OnceLock<Arc<ReqwestHttpClient>>,
}

static DEFAULT_CLIENT: RwLock<DefaultClient> = RwLock::new(DefaultClient {
    read_timeout: Some(Duration::from_secs(300)),
    client: OnceLock::new(),
});

/// Returns the shared HTTP client for the current default read timeout.
pub fn default_reqwest_client() -> Arc<ReqwestHttpClient> {
    try_default_reqwest_client().expect("Failed to build the default HTTP client")
}

pub(crate) fn try_default_reqwest_client() -> Result<Arc<ReqwestHttpClient>, HttpError> {
    if let Some(client) = DEFAULT_CLIENT
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .client
        .get()
        .cloned()
    {
        return Ok(client);
    }
    let mut default = DEFAULT_CLIENT
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let read_timeout = default.read_timeout;
    let client = match default.client.get_mut() {
        Some(client) => Arc::clone(client),
        None => {
            let client = Arc::new(ReqwestHttpClient::with_read_timeout(read_timeout)?);
            let _ = default.client.set(Arc::clone(&client));
            client
        }
    };
    Ok(client)
}

pub(super) fn read_timeout() -> Option<Duration> {
    DEFAULT_CLIENT
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .read_timeout
}

pub(super) fn set_read_timeout(read_timeout: Option<Duration>) {
    let mut default = DEFAULT_CLIENT
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if default.read_timeout != read_timeout {
        default.read_timeout = read_timeout;
        default.client.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_the_same_pool_between_callers() {
        let first = default_reqwest_client();
        let second = try_default_reqwest_client().unwrap();
        assert!(Arc::ptr_eq(&first, &second));
    }
}
