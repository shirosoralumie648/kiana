//! Kiana's model catalog is public and uses the regular ETag store. The
//! device bearer is *not* a provider credential. Adapters see a marker and
//! a transport which attaches the real credential only to the final, pinned
//! request. No plugin, catalog response, model override or redirect chooses
//! the host to which a device credential will be sent.
use super::remote_catalog::with_remote_catalog;
use crate::cloud::{CLOUD_PROVIDER, DeviceSession, load_device_session};
use async_trait::async_trait;
use kiana_ai::{
    api::{
        anthropic_messages::anthropic_messages_api,
        google_generative_ai::google_generative_ai_with_transport,
        openai_completions::openai_completions_api, openai_responses::openai_responses_api,
    },
    auth::types::{
        ApiKeyAuth, ApiKeyAuthInput, AuthCheck, AuthError, AuthResult, AuthType, ModelAuth,
        ProviderAuth,
    },
    event_stream::AssistantMessageEventStream,
    http::{
        BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse,
        reqwest_client::ReqwestHttpClient,
    },
    models::provider::{
        CreateProviderOptions, Provider, ProviderApiImpl, ProviderStreams, create_provider,
    },
    types::{Model, SimpleStreamOptions, StreamOptions, TranscriptContext},
};
use kiana_protocol::hosted::{self, GEMINI, MESSAGES, OPENAI, RESPONSES};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// The ETag store is indexed by provider. When the account service
/// changes, ignore its old catalog before either TTL or If-None-Match can
/// suppress a fresh request. Empty hosted listings have no origin proof.
pub(super) fn cached(
    provider: &str,
    origin: Option<&str>,
    entry: Option<&kiana_ai::models::ModelsStoreEntry>,
) -> Option<kiana_ai::models::ModelsStoreEntry> {
    entry
        .filter(|e| {
            provider != CLOUD_PROVIDER
                || (!e.models.is_empty() && current_catalog(provider, origin, &e.models))
        })
        .cloned()
}

pub(super) fn invalid_catalog() -> kiana_ai::error::AiError {
    kiana_ai::error::AiError::new(
        kiana_ai::error::AiErrorKind::Other,
        "托管模型目录包含未授权的服务地址或协议。",
    )
}

pub(super) fn current_catalog(
    provider: &str,
    origin: Option<&str>,
    models: &[kiana_ai::types::AnyModel],
) -> bool {
    if provider != CLOUD_PROVIDER {
        return true;
    }
    let Some(origin) = origin else {
        return false;
    };
    models.iter().map(|m| m.model()).all(|m| {
        m.provider == CLOUD_PROVIDER
            && hosted::base_url(origin, &m.api).is_some_and(|url| url == m.base_url)
            && (m.api != GEMINI || hosted::valid_gemini_id(&m.id))
    })
}

const MARKER: &str = "kiana-device-session";

struct Device {
    origin: String,
    id: String,
}
impl Device {
    fn session(&self) -> Option<DeviceSession> {
        load_device_session()
            .ok()
            .flatten()
            .filter(|s| s.device_id == self.id && s.origin == self.origin)
    }
}

#[async_trait]
impl ApiKeyAuth for Device {
    fn name(&self) -> &str {
        "Kiana 云端账号"
    }
    fn has_check(&self) -> bool {
        true
    }
    async fn check(&self, _: ApiKeyAuthInput<'_>) -> Result<Option<AuthCheck>, AuthError> {
        Ok(self.session().map(|_| AuthCheck {
            source: Some(self.name().into()),
            r#type: AuthType::ApiKey,
        }))
    }
    async fn resolve(&self, _: ApiKeyAuthInput<'_>) -> Result<Option<AuthResult>, AuthError> {
        Ok(self.session().map(|_| AuthResult {
            auth: ModelAuth {
                api_key: Some(MARKER.into()),
                ..Default::default()
            },
            source: Some(self.name().into()),
            env: None,
        }))
    }
}

impl HttpClient for Device {
    fn execute_model<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        self.execute(request, signal)
    }

    fn execute<'a>(
        &'a self,
        mut request: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            if kiana_core::config::is_offline_mode_enabled() {
                return Err(HttpError::new("离线模式不能使用托管模型。"));
            }
            let session = self
                .session()
                .ok_or_else(|| HttpError::new("设备登录已变更，请重新打开 Kiana。"))?;
            let target = request.url.strip_prefix(&self.origin).unwrap_or("");
            if request.method != "POST" || hosted::route(target).is_none() {
                return Err(HttpError::new("已阻止向非账号网关发送请求。"));
            }
            request.headers.retain(|(k, _)| {
                matches!(
                    k.to_ascii_lowercase().as_str(),
                    "content-type" | "accept" | "anthropic-version"
                )
            });
            request.headers.push((
                "authorization".into(),
                format!("Bearer {}", session.access_token()),
            ));
            ReqwestHttpClient::with_read_timeout_no_redirects(
                ReqwestHttpClient::default_read_timeout(),
            )?
            .execute_model(request, signal)
            .await
        })
    }
}

struct HostedStreams {
    adapter: Arc<dyn ProviderStreams>,
    device: Arc<Device>,
}
impl HostedStreams {
    fn bind(&self, options: &mut StreamOptions) {
        options.fetch = Some(self.device.clone());
        options.api_key = Some(MARKER.into());
        options.upstream_gateway = None;
        options.max_retries = Some(0);
    }
}
impl ProviderStreams for HostedStreams {
    fn stream(
        &self,
        model: &Model,
        context: &TranscriptContext,
        mut options: StreamOptions,
    ) -> AssistantMessageEventStream {
        self.bind(&mut options);
        self.adapter.stream(model, context, options)
    }
    fn stream_simple(
        &self,
        model: &Model,
        context: &TranscriptContext,
        mut options: SimpleStreamOptions,
    ) -> AssistantMessageEventStream {
        self.bind(&mut options.base);
        self.adapter.stream_simple(model, context, options)
    }
}

pub(super) fn provider() -> Option<Arc<dyn Provider>> {
    let session = load_device_session().ok().flatten()?;
    let device = Arc::new(Device {
        origin: session.origin.clone(),
        id: session.device_id.clone(),
    });
    let adapters = [
        (OPENAI, openai_completions_api()),
        (MESSAGES, anthropic_messages_api()),
        (RESPONSES, openai_responses_api()),
        (GEMINI, google_generative_ai_with_transport(device.clone())),
    ]
    .into_iter()
    .map(|(key, adapter)| {
        let streams: Arc<dyn ProviderStreams> = Arc::new(HostedStreams {
            adapter,
            device: device.clone(),
        });
        (key.to_owned(), streams)
    })
    .collect();
    let provider = create_provider(CreateProviderOptions {
        id: CLOUD_PROVIDER.into(),
        name: Some("Kiana".into()),
        auth: ProviderAuth {
            api_key: Some(device),
            oauth: None,
        },
        api: Some(ProviderApiImpl::ByApi(adapters)),
        ..Default::default()
    })
    .ok()?;
    Some(with_remote_catalog(provider, Some(&session.origin), None))
}
