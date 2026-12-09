use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use kiana_ai::http::reqwest_client::ReqwestHttpClient;
use reqwest::dns::{Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use reqwest::{Client, ClientBuilder, Proxy};

use super::{
    DEFAULT_HTTP_IDLE_TIMEOUT_MS, HttpDispatcherError, HttpDispatcherErrorCode, MAX_REDIRECTS,
    ProxyEnv, ResolvedProxy, TlsEnvInput, TlsFingerprint, TlsOptions, TlsSettingsInput,
    build_client, resolve_tls_options,
};

/// Update the shared HTTP idle timeout while retaining the installed TLS configuration.
///
/// The shared clients start rejecting new requests if the proxy or TLS configuration is
/// invalid. Callers that already hold a client can finish their requests on its pool.
pub fn configure_http_dispatcher(timeout_ms: i64) -> Result<(), HttpDispatcherError> {
    configure_shared_client(shared_slot(), timeout_ms, ProxyEnv::read, None).map(|_| ())
}

/// Reuse the shared client while idle timeout, proxy configuration and TLS files match.
pub fn configure_http_dispatcher_with_tls(
    timeout_ms: i64,
    tls: &TlsOptions,
) -> Result<Arc<Client>, HttpDispatcherError> {
    configure_shared_client(shared_slot(), timeout_ms, ProxyEnv::read, Some(tls))
}

pub(super) fn configure_shared_client(
    slot: &RwLock<DispatcherSlot>,
    timeout_ms: i64,
    proxy: impl FnOnce() -> ProxyEnv,
    tls: Option<&TlsOptions>,
) -> Result<Arc<Client>, HttpDispatcherError> {
    let timeout = u64::try_from(timeout_ms).map_err(|_| {
        HttpDispatcherError::with_code(
            HttpDispatcherErrorCode::InvalidTimeout,
            format!("Invalid HTTP idle timeout: {timeout_ms}"),
        )
    })?;
    let read_timeout = (timeout > 0).then(|| Duration::from_millis(timeout));
    let mut guard = slot.write().unwrap_or_else(|error| error.into_inner());
    let client = Arc::clone(&guard.configure(read_timeout, proxy(), tls)?.client);
    ReqwestHttpClient::set_default_read_timeout(read_timeout);
    Ok(client)
}

/// Read the idle timeout for clients that implement response decoding themselves.
pub fn http_idle_read_timeout() -> Option<Duration> {
    ReqwestHttpClient::default_read_timeout()
}

/// Return the shared client or the configuration error preventing network access.
pub fn try_shared_http_client() -> Result<Arc<Client>, HttpDispatcherError> {
    with_clients(|result| {
        result
            .map(|shared| Arc::clone(&shared.client))
            .map_err(|rejected| rejected.error.clone())
    })
}

/// Acquire a client and the matching proxy policy for request diagnostics.
pub(crate) fn try_shared_http_client_with_proxy()
-> Result<(Arc<Client>, ResolvedProxy), HttpDispatcherError> {
    with_clients(|result| {
        result
            .map(|shared| (Arc::clone(&shared.client), shared.proxy.clone()))
            .map_err(|rejected| rejected.error.clone())
    })
}

/// Return the shared client. When configuration fails, its requests return the configuration
/// error in the reqwest error chain. Use [`try_shared_http_client`] for a direct typed result.
pub fn shared_http_client() -> Arc<Client> {
    with_clients(|result| match result {
        Ok(shared) => Arc::clone(&shared.client),
        Err(rejected) => Arc::clone(rejected.client.get_or_init(|| {
            Arc::new(
                block_network(Client::builder(), &rejected.error)
                    .redirect(Policy::none())
                    .tls_certs_only([])
                    .build()
                    .expect("fixed rejecting HTTP client configuration is valid"),
            )
        })),
    })
}

/// Use the same proxy, trusted roots and identity as the shared HTTP client, with redirects
/// disabled so callers can inspect their `Location` headers.
pub fn redirect_manual_http_client() -> Result<Client, HttpDispatcherError> {
    with_clients(|result| {
        result
            .map(|shared| shared.manual.clone())
            .map_err(|rejected| rejected.error.clone())
    })
}

/// Acquire the manual-redirect client and its matching proxy policy.
pub(crate) fn redirect_manual_http_client_with_proxy()
-> Result<(Client, ResolvedProxy), HttpDispatcherError> {
    with_clients(|result| {
        result
            .map(|shared| (shared.manual.clone(), shared.proxy.clone()))
            .map_err(|rejected| rejected.error.clone())
    })
}

/// Configure a separate protocol client with the dispatcher’s trusted roots and identity.
pub fn with_shared_tls(builder: ClientBuilder) -> ClientBuilder {
    with_clients(|result| match result {
        Ok(shared) => shared.tls.apply_to(builder),
        Err(rejected) => block_network(builder, &rejected.error),
    })
}

fn shared_slot() -> &'static RwLock<DispatcherSlot> {
    static SLOT: RwLock<DispatcherSlot> = RwLock::new(DispatcherSlot {
        shared: None,
        rejected: None,
    });
    &SLOT
}

fn with_clients<T>(read: impl FnOnce(Result<&SharedClient, &RejectedClient>) -> T) -> T {
    let slot = shared_slot();
    {
        let guard = slot.read().unwrap_or_else(|error| error.into_inner());
        if let Some(snapshot) = guard.snapshot() {
            return read(snapshot);
        }
    }
    let mut guard = slot.write().unwrap_or_else(|error| error.into_inner());
    if guard.snapshot().is_none() {
        let timeout = Some(Duration::from_millis(DEFAULT_HTTP_IDLE_TIMEOUT_MS as u64));
        let _ = guard.configure(timeout, ProxyEnv::read(), None);
    }
    read(
        guard
            .snapshot()
            .expect("dispatcher initialization recorded a result"),
    )
}

#[derive(Default)]
pub(super) struct DispatcherSlot {
    shared: Option<SharedClient>,
    rejected: Option<RejectedClient>,
}

impl DispatcherSlot {
    fn snapshot(&self) -> Option<Result<&SharedClient, &RejectedClient>> {
        if let Some(rejected) = &self.rejected {
            return Some(Err(rejected));
        }
        self.shared.as_ref().map(Ok)
    }

    fn configure(
        &mut self,
        read_timeout: Option<Duration>,
        proxy: ProxyEnv,
        tls: Option<&TlsOptions>,
    ) -> Result<&SharedClient, HttpDispatcherError> {
        match self.build_if_changed(read_timeout, proxy, tls) {
            Ok(new) => {
                if let Some(new) = new {
                    self.shared = Some(new);
                }
                self.rejected = None;
            }
            Err(error) => {
                self.rejected = Some(RejectedClient {
                    error: error.clone(),
                    client: OnceLock::new(),
                });
                return Err(error);
            }
        }
        Ok(self
            .shared
            .as_ref()
            .expect("dispatcher has a configured client"))
    }

    fn build_if_changed(
        &self,
        read_timeout: Option<Duration>,
        proxy: ProxyEnv,
        tls: Option<&TlsOptions>,
    ) -> Result<Option<SharedClient>, HttpDispatcherError> {
        let environment_tls;
        let tls = match (tls, &self.shared) {
            (Some(tls), _) => tls,
            (None, Some(shared)) => &shared.tls,
            (None, None) => {
                environment_tls =
                    resolve_tls_options(&TlsSettingsInput::default(), &TlsEnvInput::from_env())?;
                &environment_tls
            }
        };
        let config = ClientConfig {
            read_timeout,
            proxy,
            tls: tls.fingerprint().clone(),
            merges_platform_roots: tls.merges_platform_roots,
        };
        if tls.covers_tls_material()
            && self
                .shared
                .as_ref()
                .is_some_and(|shared| shared.config == config)
        {
            return Ok(None);
        }
        SharedClient::build(config, tls).map(Some)
    }
}

#[derive(PartialEq, Eq)]
struct ClientConfig {
    read_timeout: Option<Duration>,
    proxy: ProxyEnv,
    tls: TlsFingerprint,
    merges_platform_roots: bool,
}

struct SharedClient {
    client: Arc<Client>,
    manual: Client,
    tls: TlsOptions,
    proxy: ResolvedProxy,
    config: ClientConfig,
}

impl SharedClient {
    fn build(config: ClientConfig, tls: &TlsOptions) -> Result<Self, HttpDispatcherError> {
        let proxy = ResolvedProxy::parse(&config.proxy)?;
        let client = build_client(
            config.read_timeout,
            Policy::limited(MAX_REDIRECTS),
            &proxy,
            tls,
        )?;
        let manual = build_client(config.read_timeout, Policy::none(), &proxy, tls)?;
        Ok(Self {
            client: Arc::new(client),
            manual,
            tls: tls.clone(),
            proxy,
            config,
        })
    }
}

struct RejectedClient {
    error: HttpDispatcherError,
    client: OnceLock<Arc<Client>>,
}

fn block_network(builder: ClientBuilder, error: &HttpDispatcherError) -> ClientBuilder {
    // Always route HTTP(S), including IP literals, through a proxy hostname that our
    // resolver rejects before any DNS or socket activity can occur.
    let proxy =
        Proxy::all("http://dispatcher-unavailable.invalid").expect("fixed proxy URL is valid");
    builder
        .http1_only()
        .no_proxy()
        .proxy(proxy)
        .dns_resolver(RejectResolution(error.clone()))
}

struct RejectResolution(HttpDispatcherError);

impl Resolve for RejectResolution {
    fn resolve(&self, _name: Name) -> Resolving {
        let error = self.0.clone();
        Box::pin(async move { Err(error.into()) })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::CLIENT_BUILDS;
    use super::*;

    #[test]
    fn matching_dispatcher_configuration_reuses_clients() {
        let slot = RwLock::new(DispatcherSlot::default());
        let tls = resolve_tls_options(
            &TlsSettingsInput {
                ca_file: Some(
                    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tls/ca.pem"),
                ),
                ..TlsSettingsInput::default()
            },
            &TlsEnvInput::default(),
        )
        .unwrap();
        let proxy = || ProxyEnv {
            http: None,
            https: None,
            no_proxy: String::new(),
        };
        let before = CLIENT_BUILDS.get();
        let first = configure_shared_client(&slot, DEFAULT_HTTP_IDLE_TIMEOUT_MS, proxy, Some(&tls))
            .unwrap();
        let second =
            configure_shared_client(&slot, DEFAULT_HTTP_IDLE_TIMEOUT_MS, proxy, None).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(CLIENT_BUILDS.get(), before + 2);
    }
}
