//! 定义导出主题选项，并转换扩展提供商配置与资源路径。
//! AgentSession 和 Core 在导出会话、注册提供商和加载扩展资源时使用这些项。

use super::*;

/// `exportToHtml` 的演示选项。
#[derive(Debug, Clone, Default)]
pub struct ExportThemeOptions {
    /// 主题名。
    pub theme_name: Option<String>,
}

/// 把 `ProviderConfig` 转成 kiana-config 的 `ProviderConfigInput`（尽力而为字段映射）。
pub(super) fn provider_config_to_input(
    config: kiana_ext_api::types::ProviderConfig,
) -> kiana_config::models::composer::ProviderConfigInput {
    // 与 kiana-extensions 的 `provider_config_input` 等价：TS 原样转发整个 config，
    // 因此 models / streamSimple / refreshModels / images / classifiers 都必须保留。
    kiana_config::models::composer::ProviderConfigInput {
        name: config.name.clone(),
        base_url: config.base_url.clone(),
        api_key: config.api_key.clone(),
        api: config.api.as_ref().map(|api| api.to_string()),
        stream_simple: config.stream_simple.as_ref().map(|stream| {
            let stream = Arc::clone(stream);
            Arc::new(
                move |model: &kiana_ai::types::Model,
                      context: &kiana_ai::types::TranscriptContext,
                      options: kiana_ai::types::SimpleStreamOptions|
                      -> kiana_ai::event_stream::AssistantMessageEventStream {
                    stream(model, context, options)
                },
            ) as Arc<kiana_config::models::composer::ExtensionStreamSimpleFn>
        }),
        images: config.images.clone().unwrap_or_default(),
        images_defined: config.images.is_some(),
        classifiers: config.classifiers.clone().unwrap_or_default(),
        classifiers_defined: config.classifiers.is_some(),
        headers: config.headers.clone(),
        auth_header: config.auth_header,
        oauth: config
            .oauth
            .as_ref()
            .map(kiana_extensions::runner::extension_oauth_config),
        models: config
            .models
            .as_ref()
            .map(|models| models.iter().map(provider_model_config).collect::<Vec<_>>()),
        refresh_models: config.refresh_models.as_ref().map(|refresh| {
            let refresh = Arc::clone(refresh);
            let future_fn = move |context: kiana_ai::models::RefreshModelsContext| {
                let refresh = Arc::clone(&refresh);
                let future: kiana_ext_api::BoxFuture<
                    'static,
                    Result<
                        Vec<kiana_config::models::composer::ProviderModelConfig>,
                        kiana_ai::AiError,
                    >,
                > = Box::pin(async move {
                    refresh(context)
                        .await
                        .map(|models| models.iter().map(provider_model_config).collect())
                        .map_err(|error| {
                            kiana_ai::AiError::new(kiana_ai::AiErrorKind::Other, error.to_string())
                        })
                });
                future
            };
            Arc::new(future_fn) as Arc<kiana_config::models::composer::ExtensionRefreshModelsFn>
        }),
    }
}

/// 扩展 `ProviderModelConfig`（线格式）→ kiana-config 的组合器模型配置。TS 侧是
/// 直接转发同一个对象；Rust 两边是不同的具体类型，因此逐字段物化（三种变体各自映射）。
fn provider_model_config(
    model: &kiana_ext_api::ProviderModelConfig,
) -> kiana_config::models::composer::ProviderModelConfig {
    use kiana_config::models::composer::{
        ProviderChatModelConfig, ProviderClassifierModelConfig, ProviderImageModelConfig,
        ProviderModelConfigBase,
    };
    #[allow(clippy::too_many_arguments)]
    fn base(
        id: &str,
        name: &str,
        api: &Option<kiana_ai::types::Api>,
        base_url: &Option<String>,
        input: &[kiana_ai::types::ModelInputModality],
        input_limits: &Option<kiana_ai::types::ModelInputLimits>,
        cost: &kiana_ai::types::ModelCost,
        headers: &Option<IndexMap<String, String>>,
        model_type: kiana_ai::types::ModelType,
    ) -> ProviderModelConfigBase {
        ProviderModelConfigBase {
            id: id.to_owned(),
            name: name.to_owned(),
            api: api.as_ref().map(|api| api.to_string()),
            base_url: base_url.clone(),
            input: input.to_vec(),
            input_limits: input_limits.clone(),
            cost: cost.clone(),
            headers: headers.clone(),
            declared_type: Some(model_type),
        }
    }
    match model {
        kiana_ext_api::ProviderModelConfig::Chat(chat) => {
            kiana_config::models::composer::ProviderModelConfig::Chat(ProviderChatModelConfig {
                base: base(
                    &chat.id,
                    &chat.name,
                    &chat.api,
                    &chat.base_url,
                    &chat.input,
                    &chat.input_limits,
                    &chat.cost,
                    &chat.headers,
                    kiana_ai::types::ModelType::Chat,
                ),
                reasoning: chat.reasoning,
                thinking_level_map: chat.thinking_level_map.clone(),
                prompt_cache: chat.prompt_cache.clone(),
                context_window: chat.context_window as f64,
                max_tokens: chat.max_tokens as f64,
                sampling_params: chat.sampling_params.clone(),
                sampling_params_by_thinking_level: None,
                compat: chat.compat.clone(),
            })
        }
        kiana_ext_api::ProviderModelConfig::Image(image) => {
            kiana_config::models::composer::ProviderModelConfig::Image(ProviderImageModelConfig {
                base: base(
                    &image.id,
                    &image.name,
                    &image.api,
                    &image.base_url,
                    &image.input,
                    &image.input_limits,
                    &image.cost,
                    &image.headers,
                    kiana_ai::types::ModelType::Image,
                ),
                output: image.output.clone(),
            })
        }
        kiana_ext_api::ProviderModelConfig::Classifier(classifier) => {
            kiana_config::models::composer::ProviderModelConfig::Classifier(
                ProviderClassifierModelConfig {
                    base: base(
                        &classifier.id,
                        &classifier.name,
                        &classifier.api,
                        &classifier.base_url,
                        &classifier.input,
                        &classifier.input_limits,
                        &classifier.cost,
                        &classifier.headers,
                        kiana_ai::types::ModelType::Classifier,
                    ),
                    context_window: classifier.context_window as f64,
                    compat: None,
                },
            )
        }
    }
}

/// 把 `resources_discover` 事件返回的路径包装成资源加载器的扩展路径：来源标签取
/// 扩展名（合成路径去掉尖括号），非合成路径再带上父目录作为 `base_dir`；scope 固定
/// `Temporary`、origin 固定 `TopLevel`。
pub(super) fn build_extension_resource_paths(
    entries: &[kiana_extensions::runner::ResourcePathEntry],
) -> Vec<ResourceExtensionPath> {
    entries
        .iter()
        .map(|entry| {
            let source = get_extension_source_label(&entry.extension_path);
            let base_dir = if is_synthetic_path(&entry.extension_path) {
                None
            } else {
                std::path::Path::new(&entry.extension_path)
                    .parent()
                    .map(|parent| parent.to_string_lossy().into_owned())
            };
            ResourceExtensionPath {
                path: entry.path.clone(),
                metadata: kiana_core::source_info::PathMetadata {
                    source,
                    scope: kiana_core::source_info::SourceScope::Temporary,
                    origin: kiana_core::source_info::SourceOrigin::TopLevel,
                    base_dir,
                    package_root: None,
                },
            }
        })
        .collect()
}

/// 扩展资源的来源标签（`SourceInfo.source`）：合成路径输出 `extension:<name>`（去尖括号），
/// 否则同样输出 `extension:<去后缀文件名>`（取路径文件名并剥掉 `.ts`/`.js` 后缀）——
/// 两个分支都以 `extension:` 为前缀。
fn get_extension_source_label(extension_path: &str) -> String {
    if is_synthetic_path(extension_path) {
        return format!("extension:{}", extension_path.replace(['<', '>'], ""));
    }
    let name = std::path::Path::new(extension_path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = name
        .strip_suffix(".ts")
        .or_else(|| name.strip_suffix(".js"))
        .unwrap_or(&name);
    format!("extension:{name}")
}
