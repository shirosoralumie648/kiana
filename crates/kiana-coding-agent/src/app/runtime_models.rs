//! 解析临时密钥、模型作用域和会话选项。命令行密钥取出后清除参数副本，避免随运行时配置传播。

use super::support::{abort_scope_with_timeout, js_truthy};
use crate::cli::args::Args;
use crate::cli::setup::{Output, Style};
use crate::ephemeral::{
    ReadApiKeyError, SecretString, clear_api_key_args, read_api_key_from_stdin,
};
use kiana_ai::auth::types::AuthOperationOptions;
use kiana_ai::types::{Model, ModelType};
use kiana_config::models::resolver::{
    ResolveCliModelOptions, find_exact_model_reference_match, resolve_cli_model,
    resolve_model_scope_with_diagnostics,
};
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::settings::SettingsManager;
use kiana_config::settings::diagnostics::DiagnosticKind;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::trust::project_trust::AppMode;
use kiana_session::agent_session::ScopedModel as SessionScopedModel;
use kiana_session::agent_session_runtime::AgentSessionRuntimeError;
use kiana_session::agent_session_services::AgentSessionRuntimeDiagnostic;
use kiana_session::sdk::NoTools;
use std::sync::Arc;

pub(super) struct TemporaryApiKey(SecretString);

impl TemporaryApiKey {
    pub(super) fn take_from_args(parsed: &mut Args, args: &mut [String]) -> Option<Arc<Self>> {
        clear_api_key_args(args);
        parsed.api_key.take().map(|key| Arc::new(Self(key)))
    }

    pub(super) async fn read_stdin() -> Result<Arc<Self>, ReadApiKeyError> {
        read_api_key_from_stdin()
            .await
            .map(|key| Arc::new(Self(key)))
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

/// `buildSessionOptions` 的产物。
pub(super) struct BuiltSessionOptions {
    pub(super) model: Option<Model>,
    pub(super) thinking_level: Option<kiana_ai::types::ModelThinkingLevel>,
    pub(super) scoped_models: Vec<SessionScopedModel>,
    pub(super) tools: Option<Vec<String>>,
    pub(super) exclude_tools: Option<Vec<String>>,
    pub(super) no_tools: Option<NoTools>,
    pub(super) cli_thinking_from_model: bool,
    /// 交互模式下面向用户的模型暂时不可用：保留空模型让用户在界面里选，
    /// 不让 SDK 再按设置或偏好模型兜底悄悄换掉。
    pub(super) defer_model_selection: bool,
    pub(super) diagnostics: Vec<AgentSessionRuntimeDiagnostic>,
}

/// `buildSessionOptions(parsed, scopedModels, hasExistingSession, modelRuntime, settingsManager)`。
///
/// 决定本次会话的模型、思考级别与工具过滤。模型来源的优先级：
/// 1. `--model`（可带 `--provider`）交给 `resolve_cli_model`，其 warning/error 直接作为
///    诊断返回；
/// 2. 新会话没有 `--model` 时，在 scope 内优先选默认模型，其次选 scope 第一项。
///    `CliFlag` 层指定 `defaultModel` 且没有默认 provider 时，从可用模型中精确匹配，
///    无 scope 时可直接使用匹配结果；
/// 3. 显式 `--thinking` 最后覆盖以上任何来源的思考级别。
///
/// `cli_thinking_from_model` 记录思考级别是否由模型解析带出，调用方据此决定是否在创建
/// 会话后再应用一次；`has_existing_session` 为真时跳过第 2 步，即不用 scope/默认模型
/// 覆盖已有会话的模型选择。
pub(super) fn build_session_options(
    parsed: &Args,
    scoped_models: &[kiana_config::models::resolver::ScopedModel],
    has_existing_session: bool,
    inline_api_key: bool,
    key_provider: Option<&str>,
    model_runtime: &ModelRuntime,
    settings_manager: &SettingsManager,
) -> BuiltSessionOptions {
    let mut model: Option<Model> = None;
    let mut thinking_level = None;
    let mut diagnostics = Vec::new();
    let mut cli_thinking_from_model = false;
    let information_only = parsed.help || parsed.version;

    if js_truthy(parsed.provider.as_deref()).is_some()
        && js_truthy(parsed.model.as_deref()).is_none()
        && parsed.list_models.is_none()
    {
        let provider = parsed.provider.clone().unwrap_or_default();
        diagnostics.push(AgentSessionRuntimeDiagnostic::new(
            DiagnosticKind::Error,
            format!(
                "--provider requires --model (for example: --provider {provider} --model <pattern>)"
            ),
        ));
    }

    if !information_only
        && let Some(cli_model) = js_truthy(parsed.model.as_deref()).map(str::to_string)
    {
        let resolved = resolve_cli_model(&ResolveCliModelOptions {
            cli_provider: key_provider
                .map(str::to_owned)
                .or_else(|| parsed.provider.clone()),
            cli_model: Some(cli_model),
            cli_thinking: parsed.thinking,
            inline_api_key,
            model_runtime,
        });
        if let Some(warning) = resolved.warning {
            diagnostics.push(AgentSessionRuntimeDiagnostic::new(
                DiagnosticKind::Warning,
                warning,
            ));
        }
        if let Some(error) = resolved.error {
            diagnostics.push(AgentSessionRuntimeDiagnostic::new(
                DiagnosticKind::Error,
                error,
            ));
        }
        if let Some(resolved_model) = resolved.model {
            model = Some(resolved_model);
            if parsed.thinking.is_none()
                && let Some(resolved_thinking) = resolved.thinking_level
            {
                thinking_level = Some(resolved_thinking);
                cli_thinking_from_model = true;
            }
        }
    }

    if !information_only
        && model.is_none()
        && !has_existing_session
        && js_truthy(parsed.model.as_deref()).is_none()
    {
        model = default_session_model(
            parsed,
            scoped_models,
            model_runtime,
            settings_manager,
            &mut thinking_level,
        );
    }

    if let Some(cli_thinking) = parsed.thinking {
        thinking_level = Some(cli_thinking);
    }

    let session_scoped_models = if scoped_models.is_empty() {
        Vec::new()
    } else {
        scoped_models
            .iter()
            .map(|scoped| SessionScopedModel {
                model: scoped.model.clone(),
                thinking_level: scoped.thinking_level,
            })
            .collect()
    };

    let no_tools = if parsed.no_tools {
        Some(NoTools::All)
    } else if parsed.no_builtin_tools {
        Some(NoTools::Builtin)
    } else {
        None
    };

    BuiltSessionOptions {
        model,
        thinking_level,
        scoped_models: session_scoped_models,
        tools: parsed.tools.clone(),
        exclude_tools: parsed.exclude_tools.clone(),
        no_tools,
        cli_thinking_from_model,
        defer_model_selection: false,
        diagnostics,
    }
}

/// `modelsAreEqual`（type + id + provider）。
fn same_model(left: &Model, right: &Model) -> bool {
    model_type(left) == model_type(right) && left.id == right.id && left.provider == right.provider
}

/// `getModelType(model)`：`model.type ?? "chat"`。
fn model_type(model: &Model) -> ModelType {
    model.model_type.unwrap_or(ModelType::Chat)
}

fn default_session_model(
    parsed: &Args,
    scoped_models: &[kiana_config::models::resolver::ScopedModel],
    model_runtime: &ModelRuntime,
    settings_manager: &SettingsManager,
    thinking_level: &mut Option<kiana_ai::types::ModelThinkingLevel>,
) -> Option<Model> {
    let saved_provider = settings_manager.get_default_provider();
    let saved_model_id = settings_manager.get_default_model();
    let saved_model = match (
        js_truthy(saved_provider.as_deref()),
        saved_model_id.as_deref(),
    ) {
        (Some(provider), Some(model_id)) if !scoped_models.is_empty() => {
            model_runtime.get_model(provider, model_id)
        }
        (None, Some(model_id))
            if matches!(
                settings_manager.resolved().origin("defaultModel"),
                Some(ConfigLayerSource::Profile | ConfigLayerSource::CliFlag)
            ) =>
        {
            find_exact_model_reference_match(model_id, &model_runtime.get_available_snapshot())
        }
        _ => None,
    };
    let saved_in_scope = saved_model.as_ref().and_then(|saved| {
        scoped_models
            .iter()
            .find(|scoped| same_model(&scoped.model, saved))
    });
    if let Some(scoped) = saved_in_scope.or_else(|| scoped_models.first()) {
        if parsed.thinking.is_none()
            && let Some(scoped_thinking) = scoped.thinking_level
        {
            *thinking_level = Some(scoped_thinking);
        }
        Some(scoped.model.clone())
    } else {
        saved_model
    }
}

pub(super) fn named_provider(runtime: &ModelRuntime, id: &str) -> Option<String> {
    runtime
        .get_providers()
        .iter()
        .find(|p| p.id().eq_ignore_ascii_case(id))
        .map(|p| p.id().to_owned())
}

pub(super) fn provider_prefix<'a>(
    runtime: &ModelRuntime,
    reference: &'a str,
) -> Option<(String, &'a str)> {
    // Provider names may themselves contain slashes. Use the longest match.
    reference.rmatch_indices('/').find_map(|(i, _)| {
        let name = reference[i + 1..].trim();
        if name.is_empty() {
            return None;
        }
        named_provider(runtime, reference[..i].trim()).map(|id| (id, name))
    })
}

/// Resolve account-visible IDs before matching --model, saved defaults and scopes.
/// Only the selected provider receives a request when a channel was specified.
pub(super) async fn discover_startup_models(
    parsed: &Args,
    runtime: &ModelRuntime,
    inline_provider: Option<&str>,
    app_mode: AppMode,
    output: &Output,
) {
    if parsed.offline || parsed.help || parsed.version || parsed.ephemeral {
        return;
    }
    let listing = parsed.list_models.is_some();
    let provider = inline_provider
        .map(str::to_owned)
        .or_else(|| {
            parsed
                .provider
                .as_deref()
                .map(|id| named_provider(runtime, id).unwrap_or_else(|| id.to_owned()))
        })
        .or_else(|| {
            if parsed.models.is_some() {
                return None;
            }
            provider_prefix(runtime, parsed.model.as_deref()?).map(|(id, _)| id)
        });
    let due = (app_mode == AppMode::Interactive
        && !listing
        && provider.is_none()
        && parsed.model.is_none()
        && parsed.models.is_none()
        && parsed.messages.is_empty()
        && parsed.file_args.is_empty())
    .then(|| runtime.providers_without_recent_catalog());
    let ids = provider
        .as_ref()
        .map(std::slice::from_ref)
        .or(due.as_deref());
    let pending = runtime.discover_configured_models(ids, false);
    // On first use of an explicit model, allow the full listing timeout.
    let first_use = provider
        .as_deref()
        .zip(parsed.model.as_deref())
        .is_some_and(|(provider, reference)| {
            let id = reference
                .strip_prefix(provider)
                .and_then(|s| s.strip_prefix('/'))
                .unwrap_or(reference);
            !runtime.has_account_catalog(provider) && runtime.get_model(provider, id).is_none()
        });
    let budget =
        std::time::Duration::from_millis(if listing || first_use { 15_000 } else { 2_500 });
    let result = tokio::time::timeout(budget, pending).await;
    if listing {
        match result {
            Ok(reports) => {
                for report in reports {
                    if let Some(reason) = report.warning {
                        let source = if report.cached {
                            "cached list"
                        } else {
                            "local configuration"
                        };
                        output.write_line_stderr(&format!(
                            "Model discovery for {} failed ({reason}). Using {source}.",
                            report.provider
                        ));
                    }
                }
            }
            Err(_) => {
                output.write_line_stderr("Model discovery timed out. Showing available local data.")
            }
        }
    }
}

pub(super) async fn resolve_runtime_model_scope(
    parsed: &Args,
    settings_manager: &SettingsManager,
    model_runtime: &ModelRuntime,
    output: &Output,
) -> Result<Vec<kiana_config::models::resolver::ScopedModel>, AgentSessionRuntimeError> {
    // 阶段 5：解析 model scope。`--models` 优先于设置里的 `enabledModels`；没有模式时
    // 不做 scope 解析，`scoped_models` 保持为空。scope 解析的 warning 直接写 stderr。
    let model_patterns = parsed
        .models
        .clone()
        .or_else(|| settings_manager.get_enabled_models());
    let scoped_models = match model_patterns {
        Some(patterns) if !patterns.is_empty() => {
            let resolved = resolve_model_scope_with_diagnostics(
                &patterns,
                model_runtime,
                AuthOperationOptions {
                    signal: Some(abort_scope_with_timeout(15_000)),
                },
            )
            .await
            .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
            let style = Style::detect();
            for diagnostic in &resolved.diagnostics {
                output
                    .write_line_stderr(&style.yellow(&format!("Warning: {}", diagnostic.message)));
            }
            resolved.scoped_models
        }
        _ => Vec::new(),
    };

    Ok(scoped_models)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_and_wipes_both_api_key_argument_forms() {
        let mut args = [
            "--ephemeral",
            "--api-key",
            "earlier-fixture",
            "--api-key=final-fixture",
            "--",
            "--api-key=literal-prompt",
        ]
        .map(str::to_owned);
        let mut parsed = crate::cli::args::parse_args(&args);
        assert!(!format!("{parsed:?}").contains("final-fixture"));

        let key = TemporaryApiKey::take_from_args(&mut parsed, &mut args).unwrap();
        assert_eq!(key.as_str(), "final-fixture");
        assert!(parsed.api_key.is_none());
        for value in &args[2..=3] {
            assert!(value.is_empty());
            // SAFETY: clear_api_key_args initialized this whole allocation before clearing its length.
            let allocation =
                unsafe { std::slice::from_raw_parts(value.as_ptr(), value.capacity()) };
            assert!(allocation.iter().all(|byte| *byte == 0));
        }
        assert_eq!(args[5], "--api-key=literal-prompt");
    }

    #[test]
    fn api_key_stdin_rejects_other_consumers_before_reading() {
        for option in [
            ["--api-key", "fixture-key"],
            ["--mode", "rpc"],
            ["--mode", "acp"],
            ["--settings", "-"],
        ] {
            let args = ["--api-key-stdin", option[0], option[1]].map(str::to_owned);
            let parsed = crate::cli::args::parse_args(&args);
            assert!(parsed.diagnostics.iter().any(|diagnostic| {
                diagnostic.kind == crate::cli::args::DiagnosticKind::Error
                    && diagnostic.message.contains("--api-key-stdin cannot")
            }));
        }
    }
}
