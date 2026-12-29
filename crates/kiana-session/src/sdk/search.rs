use super::*;

/// 是否在 `web.search` 里配置了 Kiana 本地搜索引擎的凭据（Brave、Bing 或成对的 Google CSE）。
fn local_web_search_configured(settings_manager: &SettingsManager) -> bool {
    let Some(search) = settings_manager
        .get_settings()
        .web
        .and_then(|web| web.search)
    else {
        return false;
    };
    let non_empty =
        |value: &Option<String>| value.as_deref().is_some_and(|text| !text.trim().is_empty());
    non_empty(&search.brave_api_key)
        || non_empty(&search.bing_api_key)
        || (non_empty(&search.google_cse_api_key) && non_empty(&search.google_cse_cx))
}

fn changes_mode(model: &Model) -> bool {
    if model.provider != "openai" || model.api != "openai-responses" {
        return false;
    }
    let compat = kiana_ai::api::openai_responses::get_compat(model);
    compat.supports_mid_convo_system_messages && compat.supports_additional_tools
}

pub(super) fn allow_auto_search(model: &Model, settings: &SettingsManager) -> bool {
    !changes_mode(model) && !local_web_search_configured(settings)
}

pub(super) fn request_options(
    args: (&SettingsManager, &SdkExtensionBridge, &Model),
    context: &kiana_ai::types::Context,
    options: Option<SimpleStreamOptions>,
) -> Result<kiana_ai::models::ModelsSimpleStreamOptions, kiana_ai::AiError> {
    let (settings, extensions, model) = args;
    build_request_options(
        settings,
        extensions,
        model,
        prepare_session_search(model, context, options)?,
    )
}

pub(super) fn prepare_session_search(
    model: &Model,
    context: &kiana_ai::types::Context,
    mut options: Option<SimpleStreamOptions>,
) -> Result<Option<SimpleStreamOptions>, kiana_ai::AiError> {
    let Some(request) = options.as_mut() else {
        return Ok(options);
    };
    if changes_mode(model) && request.base.extra.get("webSearch") == Some(&Value::Bool(true)) {
        let local = kiana_ai::utils::transcript::get_current_tools(&context.messages)
            .iter()
            .any(|tool| tool.name == "web_search");
        if local {
            request
                .base
                .extra
                .insert("webSearch".into(), Value::Bool(false));
        } else {
            return Err(kiana_ai::AiError::new(
                kiana_ai::AiErrorKind::Other,
                "此会话暂不支持该模型的服务端搜索：无法安全保存搜索声明。关闭 webSearch 后可继续普通对话。",
            ));
        }
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_do_not_auto_enable_and_explicit_search_is_rejected() {
        let settings =
            SettingsManager::in_memory(serde_json::from_value(serde_json::json!({})).unwrap());
        let model = Model {
            provider: "openai".into(),
            api: "openai-responses".into(),
            compat: Some(
                serde_json::json!({"supportsMidConvoSystemMessages": true, "supportsAdditionalTools": true}),
            ),
            ..Default::default()
        };
        assert!(!allow_auto_search(&model, &settings));
        let extensions = SdkExtensionBridge::new(Arc::new(Mutex::new(None)));
        let absent = build_request_options(&settings, &extensions, &model, None).unwrap();
        assert!(!absent.base.base.extra.contains_key("webSearch"));
        let mut explicit = SimpleStreamOptions::default();
        explicit
            .base
            .extra
            .insert("webSearch".into(), Value::Bool(true));
        let error = prepare_session_search(&model, &Default::default(), Some(explicit))
            .err()
            .expect("Changes search must be rejected");
        assert!(error.message.contains("关闭 webSearch"));
        let message: Message = serde_json::from_value(serde_json::json!({
            "role": "system", "content": "", "timestamp": 0,
            "toolsAdded": [{"name": "web_search", "description": "local", "parameters": {}}]
        }))
        .unwrap();
        let context = kiana_ai::types::Context {
            messages: vec![message],
            ..Default::default()
        };
        let mut explicit = SimpleStreamOptions::default();
        explicit
            .base
            .extra
            .insert("webSearch".into(), Value::Bool(true));
        let prepared = prepare_session_search(&model, &context, Some(explicit))
            .unwrap()
            .unwrap();
        assert_eq!(
            prepared.base.extra.get("webSearch"),
            Some(&Value::Bool(false))
        );
        let mut ordinary = model.clone();
        ordinary.compat = None;
        assert!(allow_auto_search(&ordinary, &settings));
    }
}
