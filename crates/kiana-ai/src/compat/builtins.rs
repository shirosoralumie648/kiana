//! Registration order shared by initial startup and provider resets.
use super::{Arc, ProviderStreams};

/// `BUILTIN_APIS`（顺序固定，`docs/wiki/reference/spec/ai-core.md` §2.1.11）。
///
/// 顺序是外部可见契约：`register_builtins` 按此顺序首次插入，[`super::get_api_providers`] 的
/// 返回顺序与测试 `builtin_apis_are_registered_in_the_fixed_order` 都依赖它。
///
/// 每次调用都会重新执行各 `*_api()` 工厂，返回的 `Arc` 不保证指针相等（若干工厂是
/// `lazy_api` 包装，`bedrock_converse_stream_api` 还可能返回 `set_bedrock_provider_module`
/// 注册的覆盖模块）。因此只在初始化/重置/显式注册内置 API 时调用它。
pub(super) fn builtin_apis() -> Vec<(&'static str, Arc<dyn ProviderStreams>)> {
    vec![
        (
            "anthropic-messages",
            crate::api::anthropic_messages::anthropic_messages_api(),
        ),
        (
            "openai-completions",
            crate::api::openai_completions::openai_completions_api(),
        ),
        (
            "openai-responses",
            crate::api::openai_responses::openai_responses_api(),
        ),
        #[cfg(not(target_arch = "wasm32"))]
        (
            "openai-codex-responses",
            crate::api::openai_codex_responses::openai_codex_responses_api(),
        ),
        (
            "azure-openai-responses",
            crate::api::azure_openai_responses::azure_openai_responses_api(),
        ),
        (
            "google-generative-ai",
            crate::api::google_generative_ai::google_generative_ai_api(),
        ),
        (
            "google-vertex",
            crate::api::google_vertex::google_vertex_api(),
        ),
        (
            "mistral-conversations",
            crate::api::mistral_conversations::mistral_conversations_api(),
        ),
        (
            "bedrock-converse-stream",
            crate::api::bedrock_converse_stream::bedrock_converse_stream_api(),
        ),
        (
            "kiana-messages",
            crate::api::kiana_messages::kiana_messages_api(),
        ),
    ]
}
