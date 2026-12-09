use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kiana_agent_core::types::StreamFn;
use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_ai::models::ProviderStreams;
use kiana_ai::providers::mock::{
    MockLlmAdmin, MockModelOptions, MockResponse, MockStep, MockTrajectory,
};
use kiana_ai::types::{Model, ModelCost, ModelThinkingLevel, ThinkingLevel};
use kiana_coding_agent::sdk_exports::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use serde::Serialize;

use super::{NativeError, TaskSpec};

/// Model backend for the native suite.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub enum ModelBackend {
    /// Use the offline script declared by each task.
    #[default]
    Mock,
    /// Use the selected model from Kiana's Rust model runtime.
    Live {
        /// Model catalog provider ID.
        provider: String,
        /// Model catalog ID.
        model: String,
        /// Optional environment variable carrying the provider API key.
        api_key_env: Option<String>,
        /// Model reasoning effort.
        thinking: ModelThinkingLevel,
    },
}

impl ModelBackend {
    pub(super) fn label(&self, suite: &str) -> String {
        match self {
            Self::Mock => format!("mock:{suite}"),
            Self::Live {
                provider, model, ..
            } => format!("{provider}/{model}"),
        }
    }
}

pub(super) struct AttemptModel {
    pub(super) config: Model,
    pub(super) stream: StreamFn,
    pub(super) thinking: Option<ThinkingLevel>,
    pub(super) calls: Arc<AtomicU64>,
}

pub(super) async fn live_model(
    backend: &ModelBackend,
) -> Result<Option<AttemptModel>, NativeError> {
    let ModelBackend::Live {
        provider,
        model,
        api_key_env,
        thinking,
    } = backend
    else {
        return Ok(None);
    };
    let api_key = api_key_env
        .as_ref()
        .map(|name| {
            std::env::var(name)
                .ok()
                .filter(|key| !key.trim().is_empty())
                .ok_or_else(|| NativeError::message(format!("missing API key in `{name}`")))
        })
        .transpose()?;
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(InMemoryCredentialStore::new())),
        models_path: ModelsPathOption::Disabled,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .map_err(|error| NativeError::message(error.to_string()))?;
    let config = runtime.get_model(provider, model).ok_or_else(|| {
        NativeError::message(format!("unknown Kiana catalog model `{provider}/{model}`"))
    })?;
    let calls = Arc::new(AtomicU64::new(0));
    let stream_calls = calls.clone();
    let stream: StreamFn = Arc::new(move |model, context, options| {
        stream_calls.fetch_add(1, Ordering::Relaxed);
        let mut options = options.unwrap_or_default();
        options.base.api_key.clone_from(&api_key);
        let stream = runtime.stream_simple(&model, context.as_context(), options.into());
        Box::pin(async move { Ok(stream) })
    });
    Ok(Some(AttemptModel {
        config,
        stream,
        thinking: match thinking {
            ModelThinkingLevel::Off => None,
            ModelThinkingLevel::Minimal => Some(ThinkingLevel::Minimal),
            ModelThinkingLevel::Low => Some(ThinkingLevel::Low),
            ModelThinkingLevel::Medium => Some(ThinkingLevel::Medium),
            ModelThinkingLevel::High => Some(ThinkingLevel::High),
            ModelThinkingLevel::Xhigh => Some(ThinkingLevel::Xhigh),
            ModelThinkingLevel::Max => Some(ThinkingLevel::Max),
        },
        calls,
    }))
}

pub(super) fn mock_model(
    admin: &MockLlmAdmin,
    task: &TaskSpec,
    model_cost: &ModelCost,
) -> Result<AttemptModel, NativeError> {
    let spec = task.meta.mock.clone().ok_or_else(|| {
        NativeError::task(
            &task.id,
            "task has no deterministic `mock` trajectory; add meta.mock",
        )
    })?;
    let step = MockStep::dynamic(move |request| {
        if !request.changed_files.is_empty() {
            return MockResponse::text(spec.final_text.clone());
        }
        let content = if request.prompt_text.contains("Test failed") {
            spec.repair.clone()
        } else {
            spec.initial.clone()
        };
        MockResponse::tool_call(
            "write_file",
            [
                (
                    "path".to_string(),
                    serde_json::Value::String(spec.path.clone()),
                ),
                ("content".to_string(), serde_json::Value::String(content)),
            ]
            .into_iter()
            .collect(),
        )
    });
    admin.register(&task.id, MockTrajectory::from_steps(vec![step; 32]));
    let provider = admin
        .provider(
            &task.id,
            MockModelOptions {
                id: Some(format!("mock-{}", task.id)),
                cost: Some(model_cost.clone()),
                ..Default::default()
            },
        )
        .map_err(|error| NativeError::task(&task.id, error.to_string()))?;
    let calls = Arc::new(AtomicU64::new(0));
    let stream_calls = calls.clone();
    let stream: StreamFn = Arc::new(move |model, context, options| {
        stream_calls.fetch_add(1, Ordering::Relaxed);
        let stream = provider
            .core
            .stream_simple(&model, &context, options.unwrap_or_default());
        Box::pin(async move { Ok(stream) })
    });
    Ok(AttemptModel {
        config: provider.model,
        stream,
        thinking: None,
        calls,
    })
}
