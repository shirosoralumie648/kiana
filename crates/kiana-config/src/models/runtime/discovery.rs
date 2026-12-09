//! Inference gateway catalog integration with the active model runtime.

use std::net::{IpAddr, Ipv4Addr};

use futures::future::join_all;
use url::{Host, Url};

use super::{
    Arc, IndexMap, ModelAuth, ModelConfig, ModelRuntime, ModelsStore, Mutex, lock,
    runtime_http_client,
};
use crate::models::config_file::ModelsJsonProvider;
use crate::models::remote_catalog::gateway::{DEFAULT_PROBE_TIMEOUT_MS, GatewayCatalog};
use crate::models::remote_catalog::{DiscoveryError, DiscoveryResult, ModelCatalogSource};
use kiana_ai::api::google_shared::{
    self, GoogleClientConfig, GoogleParamsOptions, GoogleStreamState, GoogleThinkingOption,
};
use kiana_ai::api::google_vertex;
use kiana_ai::api::simple_options::{
    clamp_max_tokens_to_context, clamp_thinking_budget_to_answer_room,
    thinking_budget_for_model_level,
};
use kiana_ai::error::AiError;
use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::http::HttpClient;
use kiana_ai::models::{ModelsRequestTransforms, Provider, merge_headers};
use kiana_ai::types::{
    AnyModel, AssistantMessage, AssistantMessageEvent, Context, DoneReason, ErrorReason, Model,
    SimpleStreamOptions, StopReason, StreamOptions, ThinkingLevel, ToolChoice, TranscriptContext,
};
use kiana_ai::utils::transcript::normalize_context;
use serde_json::{Map, Value};

pub(super) fn model_config_path(path: Option<&(String, bool)>) -> (Option<&str>, bool) {
    path.map_or((None, false), |(path, trusted)| {
        (Some(path.as_str()), *trusted)
    })
}

pub(super) struct GatewayCatalogs {
    store: Arc<dyn ModelsStore>,
    models: Mutex<IndexMap<String, Arc<[AnyModel]>>>,
    /// Serialize reloading the config and publishing a network refresh.
    update: tokio::sync::Mutex<()>,
}

impl GatewayCatalogs {
    pub fn new(store: Arc<dyn ModelsStore>) -> Self {
        Self {
            store,
            models: Mutex::new(IndexMap::new()),
            update: tokio::sync::Mutex::new(()),
        }
    }

    pub fn models(&self, provider_id: &str) -> Arc<[AnyModel]> {
        lock(&self.models)
            .get(provider_id)
            .cloned()
            .unwrap_or_default()
    }
}

impl ModelRuntime {
    /// Path used by the active model runtime to load writable user overlays.
    pub fn models_json_path(&self) -> Option<&str> {
        self.inner
            .models_path
            .as_ref()
            .map(|(path, _)| path.as_str())
    }

    /// Merged configuration for the provider, including models.d overlays.
    pub fn model_provider_config(&self, provider_id: &str) -> Option<Arc<ModelsJsonProvider>> {
        lock(&self.inner.config).get_provider(provider_id)
    }

    /// IDs with a model configuration entry, even if they have no effective models.
    pub fn model_config_provider_ids(&self) -> Vec<String> {
        lock(&self.inner.config).get_provider_ids()
    }

    /// Provenance of an effective catalog model.
    pub fn model_catalog_source(&self, provider_id: &str, model_id: &str) -> ModelCatalogSource {
        if let Some(config) = self.model_provider_config(provider_id) {
            if config
                .model_overrides
                .as_ref()
                .is_some_and(|models| models.contains_key(model_id))
            {
                return ModelCatalogSource::Override;
            }
            if config
                .models
                .iter()
                .flatten()
                .any(|model| model.id == model_id)
            {
                return ModelCatalogSource::Define;
            }
        }
        if self
            .inner
            .gateway_catalogs
            .models(provider_id)
            .iter()
            .any(|model| model.model().id == model_id)
        {
            ModelCatalogSource::Discovered
        } else {
            ModelCatalogSource::Seed
        }
    }

    /// Discover models at the provider endpoint and publish them below model patches.
    pub async fn discover_models(
        &self,
        provider_id: &str,
    ) -> Result<DiscoveryResult, DiscoveryError> {
        let state = &self.inner.gateway_catalogs;
        let _update = state.update.lock().await;
        let base = self.gateway_base(provider_id);
        let target = self.gateway_target(provider_id, base.as_deref())?;
        let seed = base
            .as_ref()
            .map(|provider| provider.get_all_models())
            .unwrap_or_default();
        let auth = if self.model_probes_online() {
            self.gateway_auth(provider_id).await
        } else {
            Err(DiscoveryError::Offline)
        };
        let result = target.refresh(state.store.as_ref(), &seed, auth).await?;
        lock(&state.models).insert(provider_id.to_owned(), Arc::from(result.models.clone()));
        self.recompose_provider(provider_id);
        self.update_model_snapshot();
        Ok(result)
    }

    pub(in crate::models) fn model_probes_online(&self) -> bool {
        self.inner.model_network_enabled && !kiana_core::config::is_offline_mode_enabled()
    }

    pub(in crate::models) fn model_probe_timeout_ms(&self, provider_id: &str) -> u64 {
        self.model_provider_config(provider_id)
            .and_then(|config| config.timeout_ms)
            .unwrap_or(DEFAULT_PROBE_TIMEOUT_MS)
            .clamp(1, 60_000)
    }

    pub(in crate::models) fn model_probe_no_redirect_http(
        &self,
    ) -> Result<Arc<dyn HttpClient>, AiError> {
        runtime_http_client(true)
    }

    /// Stream a preflight request, using the explicit no-redirect `fetch` even for Google adapters.
    pub(in crate::models) fn stream_preflight(
        &self,
        model: &Model,
        context: &Context,
        options: SimpleStreamOptions,
    ) -> AssistantMessageEventStream {
        if !matches!(model.api.as_str(), "google-generative-ai" | "google-vertex") {
            return self.stream_simple(model, context, options.into());
        }
        let stream = AssistantMessageEventStream::new();
        let stream_for_task = stream.clone();
        let runtime = Self {
            inner: Arc::clone(&self.inner),
        };
        let model = model.clone();
        let transcript = normalize_context(context);
        tokio::spawn(async move {
            let mut output = AssistantMessage {
                api: model.api.clone(),
                provider: model.provider.clone(),
                model: model.id.clone(),
                stop_reason: StopReason::Pending,
                ..AssistantMessage::default()
            };
            match runtime
                .run_google_preflight(&model, &transcript, options, &stream_for_task, &mut output)
                .await
            {
                Ok(()) => {
                    let _ = stream_for_task.push(AssistantMessageEvent::Done {
                        reason: DoneReason::Stop,
                        message: Box::new(output),
                    });
                }
                Err(()) => {
                    output.stop_reason = StopReason::Error;
                    let _ = stream_for_task.push(AssistantMessageEvent::Error {
                        reason: ErrorReason::Error,
                        error: Box::new(output),
                    });
                }
            }
            stream_for_task.end_without_result();
        });
        stream
    }

    async fn run_google_preflight(
        &self,
        model: &Model,
        transcript: &TranscriptContext,
        options: SimpleStreamOptions,
        event_stream: &AssistantMessageEventStream,
        output: &mut AssistantMessage,
    ) -> Result<(), ()> {
        let SimpleStreamOptions {
            base,
            tool_choice,
            reasoning,
            ..
        } = options;
        let prepared = self
            .prepare_request_core(model, base, &ModelsRequestTransforms::default(), None)
            .await
            .map_err(|_| ())?;
        let (request_model, stream_options) = (prepared.model, prepared.options);
        let client = google_probe_client(&request_model, &stream_options)?;
        let params = build_google_probe_params(
            &request_model,
            transcript,
            tool_choice,
            reasoning,
            &stream_options,
        )
        .await?;
        let body = google_shared::request_stream(&client, &params, &stream_options)
            .await
            .map_err(|_| ())?;
        consume_google_probe_body(&request_model, body, &stream_options, event_stream, output).await
    }

    pub(in crate::models) fn validate_probe_url(url: &Url) -> Result<(), &'static str> {
        const METADATA_HOSTS: &str = "metadata metadata.google.internal metadata.goog metadata.azure.internal metadata.aws.internal metadata.tencentyun.com metadata.aliyun.com instance-data instance-data.ec2.internal";
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("Provider endpoint must be an HTTP or HTTPS URL without credentials");
        }
        match url.host() {
            Some(Host::Ipv4(ip)) => check_probe_ip(IpAddr::V4(ip), true),
            Some(Host::Ipv6(ip)) => check_probe_ip(IpAddr::V6(ip), true),
            Some(Host::Domain(host)) => {
                let host = host.trim_end_matches('.').to_ascii_lowercase();
                if host.is_empty() {
                    return Err("Provider endpoint is missing a host");
                }
                if let Ok(ip) = host.parse::<IpAddr>() {
                    return check_probe_ip(ip, true);
                }
                let blocked = METADATA_HOSTS.split(' ').any(|m| m == host)
                    || host.ends_with(".metadata.google.internal")
                    || host.ends_with(".metadata.goog");
                if blocked {
                    Err("Provider endpoint targets a restricted metadata host")
                } else {
                    Ok(())
                }
            }
            None => Err("Provider endpoint is missing a host"),
        }
    }

    pub(in crate::models) async fn ensure_safe_probe_url(url: &Url) -> Result<(), &'static str> {
        Self::validate_probe_url(url)?;
        let Some(Host::Domain(host)) = url.host() else {
            return Ok(());
        };
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        if host == "localhost" || host.ends_with(".localhost") {
            return Ok(());
        }
        let port = url.port_or_known_default().unwrap_or(443);
        let Ok(addrs) = tokio::net::lookup_host((host.as_str(), port)).await else {
            return Ok(());
        };
        for addr in addrs {
            check_probe_ip(addr.ip(), false)?;
        }
        Ok(())
    }

    async fn gateway_auth(&self, provider_id: &str) -> Result<ModelAuth, DiscoveryError> {
        let provider = self
            .get_provider(provider_id)
            .ok_or(DiscoveryError::UnknownProvider)?;
        let resolution = tokio::time::timeout(
            std::time::Duration::from_millis(self.model_probe_timeout_ms(provider_id)),
            self.get_auth_for_provider(provider_id, Default::default()),
        )
        .await
        .map_err(|_| DiscoveryError::Timeout)?;
        let mut auth = resolution
            .map_err(|_| DiscoveryError::Auth)?
            .map_or_else(ModelAuth::default, |result| result.auth);
        auth.headers = merge_headers(provider.headers().cloned(), auth.headers);
        Ok(auth)
    }

    fn gateway_base(&self, provider_id: &str) -> Option<Arc<dyn Provider>> {
        lock(&self.inner.native_extension_providers)
            .get(provider_id)
            .cloned()
            .or_else(|| lock(&self.inner.builtins).get(provider_id).cloned())
    }

    fn gateway_target(
        &self,
        provider_id: &str,
        base: Option<&dyn Provider>,
    ) -> Result<GatewayCatalog, DiscoveryError> {
        let config = self.model_provider_config(provider_id);
        let extension = self.get_registered_provider_config(provider_id);
        if config.is_none() && extension.is_none() && base.is_none() {
            return Err(DiscoveryError::UnknownProvider);
        }
        if config.as_ref().and_then(|config| config.discover_models) == Some(false) {
            return Err(DiscoveryError::Disabled);
        }
        let builtin_model = base.and_then(|base| base.get_models().into_iter().next());
        let base_url = extension
            .as_ref()
            .and_then(|config| config.base_url.as_deref())
            .or_else(|| {
                config
                    .as_ref()
                    .and_then(|config| config.base_url.as_deref())
            })
            .or_else(|| base.and_then(Provider::base_url))
            .or_else(|| builtin_model.as_ref().map(|model| model.base_url.as_str()))
            .ok_or(DiscoveryError::Endpoint)?;
        let api = extension
            .as_ref()
            .and_then(|config| config.api.as_deref())
            .or_else(|| config.as_ref().and_then(|config| config.api.as_deref()))
            .or_else(|| builtin_model.as_ref().map(|model| model.api.as_str()))
            .unwrap_or("openai-completions");
        GatewayCatalog::new(
            provider_id,
            api,
            base_url,
            config.as_ref().and_then(|config| config.timeout_ms),
        )
    }

    pub(super) async fn reload_model_catalogs(&self, providers: Option<&[String]>) {
        let state = &self.inner.gateway_catalogs;
        let _update = state.update.lock().await;
        let (path, user_path) = model_config_path(self.inner.models_path.as_ref());
        let config = ModelConfig::load_overlays_with_authority(path, user_path).await;
        *lock(&self.inner.config) = config;
        self.configure_radius_providers();

        let ids = providers.map_or_else(|| self.provider_ids(), <[String]>::to_vec);
        let restored = join_all(ids.iter().map(|id| async move {
            let target = self.gateway_target(id, self.gateway_base(id).as_deref());
            match target {
                Ok(target) => target
                    .restore(state.store.as_ref())
                    .await
                    .ok()
                    .flatten()
                    .map(|entry| entry.models),
                Err(_) => None,
            }
        }))
        .await;
        {
            let mut models = lock(&state.models);
            if providers.is_none() {
                models.clear();
            }
            for (id, models_result) in ids.into_iter().zip(restored) {
                if let Some(restored) = models_result.filter(|models| !models.is_empty()) {
                    models.insert(id, Arc::from(restored));
                } else {
                    models.shift_remove(&id);
                }
            }
        }
        if let Some(providers) = providers {
            for provider_id in providers {
                self.recompose_provider(provider_id);
            }
            self.update_model_snapshot();
        } else {
            self.rebuild_providers();
        }
    }
}

async fn build_google_probe_params(
    model: &Model,
    transcript: &TranscriptContext,
    tool_choice: Option<ToolChoice>,
    reasoning: Option<ThinkingLevel>,
    options: &StreamOptions,
) -> Result<Value, ()> {
    let thinking = google_probe_thinking(model, transcript, reasoning, options.max_tokens)?;
    let mut params = google_shared::build_params(
        model,
        transcript,
        &GoogleParamsOptions {
            temperature: options.temperature,
            max_tokens: options.max_tokens,
            tool_choice: tool_choice.map(|choice| match choice {
                ToolChoice::Auto => "auto".to_owned(),
                ToolChoice::None => "none".to_owned(),
            }),
            thinking: Some(thinking),
            signal_aborted: options
                .signal
                .as_ref()
                .is_some_and(tokio_util::sync::CancellationToken::is_cancelled),
        },
    )
    .map_err(|_| ())?;
    if let Some(extra) = &model.sampling_params
        && !extra.is_empty()
    {
        let map: Map<String, Value> = extra.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        params["config"]["httpOptions"]["extraBody"] = Value::Object(map);
    }
    Ok(options
        .apply_on_payload(params.clone(), model)
        .await
        .unwrap_or(params))
}

async fn consume_google_probe_body(
    model: &Model,
    body: kiana_ai::http::ByteStream,
    options: &StreamOptions,
    event_stream: &AssistantMessageEventStream,
    output: &mut AssistantMessage,
) -> Result<(), ()> {
    let on_event = options.on_provider_stream_event.clone();
    let mut state = GoogleStreamState::default();
    let mut chunk_failed = false;
    google_shared::read_google_events(body, options.signal.clone(), |chunk| {
        if let Some(callback) = &on_event {
            callback(chunk.clone(), model);
        }
        if google_shared::handle_google_chunk(model, output, event_stream, &mut state, &chunk)
            .is_err()
        {
            chunk_failed = true;
            return Ok(true);
        }
        Ok(false)
    })
    .await
    .map_err(|_| ())?;
    if let Some(kind) = state.current_block {
        google_shared::finish_google_block(kind, output, event_stream);
    }
    if chunk_failed
        || matches!(
            output.stop_reason,
            StopReason::Pending | StopReason::Aborted | StopReason::Error
        )
    {
        return Err(());
    }
    Ok(())
}

fn google_probe_client(model: &Model, options: &StreamOptions) -> Result<GoogleClientConfig, ()> {
    if model.api == "google-generative-ai" {
        let api_key = options
            .api_key
            .as_deref()
            .filter(|key| !key.is_empty())
            .ok_or(())?;
        return Ok(google_shared::create_gemini_client(
            model,
            Some(api_key),
            options.headers.as_ref(),
            options.identity.as_ref(),
        ));
    }
    let base = StreamOptions {
        api_key: options.api_key.clone(),
        env: options.env.clone(),
        ..Default::default()
    };
    let vertex = google_vertex::GoogleVertexOptions {
        base,
        ..Default::default()
    };
    if let Some(api_key) = google_vertex::resolve_api_key(&vertex) {
        return Ok(google_vertex::create_client_with_api_key(
            model,
            &api_key,
            options.headers.as_ref(),
            options.identity.as_ref(),
        ));
    }
    let project = google_vertex::resolve_project(&vertex).map_err(|_| ())?;
    let location = google_vertex::resolve_location(&vertex).map_err(|_| ())?;
    Ok(google_vertex::create_client(
        model,
        &project,
        &location,
        options.headers.as_ref(),
        options.env.as_ref(),
        options.identity.as_ref(),
    ))
}

fn google_probe_thinking(
    model: &Model,
    transcript: &TranscriptContext,
    reasoning: Option<ThinkingLevel>,
    max_tokens: Option<u64>,
) -> Result<GoogleThinkingOption, ()> {
    let Some(reasoning) = reasoning else {
        return Ok(GoogleThinkingOption::default());
    };
    if google_shared::uses_google_thinking_level(model) {
        let resolved =
            google_shared::resolve_google_thinking_level(model, reasoning).map_err(|_| ())?;
        return Ok(GoogleThinkingOption {
            enabled: true,
            level: Some(google_shared::to_google_thinking_level(resolved)),
            budget_tokens: None,
        });
    }
    let mut budget = thinking_budget_for_model_level(model, reasoning, None);
    if model.id.contains("gemini-2.5-pro") {
        budget = budget.min(32_768);
    } else if model.id.contains("gemini-2.5-flash") {
        budget = budget.min(24_576);
    }
    let ceiling = max_tokens
        .into_iter()
        .chain(model.max_tokens)
        .min()
        .unwrap_or(u64::MAX);
    let budget = clamp_thinking_budget_to_answer_room(
        budget,
        clamp_max_tokens_to_context(model, transcript, ceiling),
    );
    Ok(GoogleThinkingOption {
        enabled: budget > 0,
        budget_tokens: Some(budget as f64),
        level: None,
    })
}

fn check_probe_ip(ip: IpAddr, allow_loopback: bool) -> Result<(), &'static str> {
    if ip.is_loopback() {
        return allow_loopback
            .then_some(())
            .ok_or("Provider endpoint resolves to a restricted loopback address");
    }
    if ip.is_unspecified() || ip.is_multicast() {
        return Err("Provider endpoint targets a restricted network address");
    }
    match ip {
        IpAddr::V4(ip) if ip.is_link_local() || ip.octets() == [100, 100, 100, 200] => {
            Err("Provider endpoint targets a restricted link-local or metadata address")
        }
        IpAddr::V4(ip) if ip.octets()[0] == 0 || ip.is_broadcast() => {
            Err("Provider endpoint targets a restricted network address")
        }
        IpAddr::V4(_) => Ok(()),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            if s == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254] || (s[0] & 0xffc0) == 0xfe80 {
                return Err(
                    "Provider endpoint targets a restricted link-local or metadata address",
                );
            }
            let embedded = v6
                .to_ipv4_mapped()
                .or_else(|| v6.to_ipv4())
                .or_else(|| match s {
                    [0x0064, 0xff9b, 0, 0, 0, 0, hi, lo]
                    | [0x0064, 0xff9b, 1, _, _, _, hi, lo]
                    | [0x2002, hi, lo, ..] => {
                        Some(Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo)))
                    }
                    _ => None,
                });
            embedded.map_or(Ok(()), |v4| check_probe_ip(IpAddr::V4(v4), allow_loopback))
        }
    }
}
