//! 登录、模型和思考等级补全使用的候选文案与筛选。

use indexmap::IndexMap;
use kiana_ai::types::ModelThinkingLevel;
use kiana_tui::autocomplete::AutocompleteItem;

use crate::components::oauth_selector::AuthSelectorProvider;

use super::{LoginProviderCompletionOption, auth_type_order};

/// `createFuzzyAutocompleteItems(items, prefix, getSearchText, toAutocompleteItem)`。
///
/// 用 `kiana_tui::fuzzy_filter` 过滤后映射为补全项；过滤结果为空时返回 `None`
/// （TS 的 `undefined`，调用方据此不显示补全列表），而不是空数组。
pub(crate) fn create_fuzzy_autocomplete_items<T>(
    items: Vec<T>,
    prefix: &str,
    get_search_text: impl Fn(&T) -> String,
    to_autocomplete_item: impl Fn(&T) -> AutocompleteItem,
) -> Option<Vec<AutocompleteItem>> {
    let filtered = kiana_tui::fuzzy_filter(items, prefix, get_search_text);
    if filtered.is_empty() {
        return None;
    }
    Some(filtered.iter().map(to_autocomplete_item).collect())
}

/// `prefixAutocompleteDescription` 的纯逻辑（不含 sourceInfo → tag 的解析）。
///
/// `tag = None` 表示 built-in 来源（TS 返回原 `description`）；否则按 JS 真值拼接：
/// 空描述也返回 `[tag]`。
pub(crate) fn prefix_autocomplete_description_with(
    tag: Option<&str>,
    description: Option<&str>,
) -> Option<String> {
    match tag {
        None => description.map(str::to_string),
        Some(tag) => Some(match description {
            Some(description) if !description.is_empty() => {
                format!("[{tag}] {description}")
            }
            _ => format!("[{tag}]"),
        }),
    }
}

/// `getLoginProviderCompletionOptions(providerOptions)`。
pub(crate) fn get_login_provider_completion_options(
    provider_options: &[AuthSelectorProvider],
) -> Vec<LoginProviderCompletionOption> {
    let mut by_id: IndexMap<String, LoginProviderCompletionOption> = IndexMap::new();
    for provider in provider_options {
        if let Some(existing) = by_id.get_mut(&provider.id) {
            if !existing.auth_types.contains(&provider.auth_type) {
                existing.auth_types.push(provider.auth_type);
                existing
                    .auth_types
                    .sort_by_key(|auth_type| auth_type_order(*auth_type));
            }
            continue;
        }
        by_id.insert(
            provider.id.clone(),
            LoginProviderCompletionOption {
                id: provider.id.clone(),
                name: provider.name.clone(),
                auth_types: vec![provider.auth_type],
                subscription: provider.subscription,
            },
        );
    }
    let mut values: Vec<LoginProviderCompletionOption> = by_id.into_values().collect();
    // TS：`sort((a, b) => a.name.localeCompare(b.name))`——locale 感知（大小写不敏感的主权重），
    // 不是码点序。
    values.sort_by(|a, b| kiana_ai::model_catalog::locale_compare(&a.name, &b.name));
    values
}

/// `getLoginProviderSearchText(provider)`。
pub(crate) fn get_login_provider_search_text(provider: &LoginProviderCompletionOption) -> String {
    let auth_types = provider
        .auth_types
        .iter()
        .map(|auth_type| {
            format!(
                "{} {}",
                auth_type_literal(*auth_type),
                crate::components::oauth_selector::format_auth_selector_provider_type(
                    *auth_type,
                    provider.subscription
                )
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!("{} {} {}", provider.id, provider.name, auth_types)
}

/// `formatLoginProviderCompletionDescription(provider)`。
pub(crate) fn format_login_provider_completion_description(
    provider: &LoginProviderCompletionOption,
) -> String {
    let auth_types = provider
        .auth_types
        .iter()
        .map(|auth_type| {
            crate::components::oauth_selector::format_auth_selector_provider_type(
                *auth_type,
                provider.subscription,
            )
        })
        .collect::<Vec<_>>()
        .join("/");
    if provider.name == provider.id {
        auth_types
    } else {
        format!("{} · {}", provider.name, auth_types)
    }
}

fn auth_type_literal(auth_type: kiana_ai::auth::types::AuthType) -> &'static str {
    match auth_type {
        kiana_ai::auth::types::AuthType::OAuth => "oauth",
        kiana_ai::auth::types::AuthType::ApiKey => "api_key",
    }
}

/// `ThinkingLevel` 的字面量。
pub(crate) fn thinking_level_literal(level: ModelThinkingLevel) -> &'static str {
    match level {
        ModelThinkingLevel::Off => "off",
        ModelThinkingLevel::Minimal => "minimal",
        ModelThinkingLevel::Low => "low",
        ModelThinkingLevel::Medium => "medium",
        ModelThinkingLevel::High => "high",
        ModelThinkingLevel::Xhigh => "xhigh",
        ModelThinkingLevel::Max => "max",
    }
}
