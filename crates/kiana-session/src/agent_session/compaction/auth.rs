//! Authentication for compaction and summarization requests.

use super::*;

impl Core {
    pub(in crate::agent_session) async fn summarization_request_auth(
        &self,
        selected_model: Model,
        signal: Option<CancellationToken>,
    ) -> Result<SummarizationAuth, AgentSessionError> {
        if self.account_bound {
            return Err(AgentSessionError::other(
                "固定账号请求已暂停：当前不支持模型生成摘要。请缩短输入或开始新会话。",
            ));
        }
        // 虚拟模型先路由：摘要的输入/输出按实际模型计算。
        let (model, thinking_level) = if is_virtual_model(&selected_model) {
            let route = self
                .model_runtime
                .resolve_model(
                    &selected_model,
                    &convert_to_llm(&self.agent.messages()),
                    ResolveModelOptions {
                        reason: ModelRouteReason::Direct,
                        thinking_level: self.agent.thinking_level(),
                        signal: signal.as_ref().map(abort_scope_from_token),
                        failed: None,
                        state: None,
                    },
                )
                .await
                .map_err(|error| AgentSessionError::other(error.message()))?;
            (route.model, route.thinking_level)
        } else {
            (selected_model, self.agent.thinking_level())
        };
        // TS：只有 agent 的 streamFunction 是内建 `streamSimple` 时才强制认证；自定义
        // 流函数自行处理认证，`getAuth` 缺失或失败（且未 abort）时用裸模型继续。
        let current_stream = self.agent.stream_function();
        let replacement_builtin = *lock(&self.stream_replacement_builtin);
        let builtin_stream = if Arc::ptr_eq(&current_stream, &self.standard_stream_function) {
            // 宿主没有替换流函数：按构造时的原始函数判断。
            self.builtin_stream_function
        } else if let Some(builtin) = replacement_builtin {
            // 守卫记录了宿主替换进来的原始函数是否为规范 `streamSimple`。
            builtin
        } else {
            // 没有守卫记录（例如旧路径）：TS 的 `streamFunction === streamSimple`
            // 此时看的是新函数本身。
            Arc::ptr_eq(&current_stream, &stream_simple_stream_fn())
        };
        let auth = if builtin_stream {
            self.required_request_auth(&model, signal.clone()).await?
        } else {
            match self
                .model_runtime
                .get_auth_for_model(
                    &model,
                    ModelRuntimeAuthOverrides {
                        signal: signal.as_ref().map(abort_scope_from_token),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(Some(result)) => {
                    let request_model = match &result.auth.base_url {
                        Some(base_url) => {
                            let mut request_model = model.clone();
                            request_model.base_url = base_url.clone();
                            request_model
                        }
                        None => model.clone(),
                    };
                    Some(RequestAuth {
                        model: request_model,
                        api_key: result.auth.api_key,
                        headers: without_deleted_headers(result.auth.headers),
                        env: result.env,
                    })
                }
                Ok(None) => None,
                Err(error) => {
                    if signal.as_ref().is_some_and(|token| token.is_cancelled()) {
                        return Err(AgentSessionError::other(error.message.clone()));
                    }
                    None
                }
            }
        };
        match auth {
            Some(auth) => Ok(SummarizationAuth {
                model: auth.model,
                api_key: auth.api_key,
                headers: auth.headers,
                env: auth.env,
                thinking_level,
            }),
            None => Ok(SummarizationAuth {
                model,
                api_key: None,
                headers: None,
                env: None,
                thinking_level,
            }),
        }
    }

    async fn required_request_auth(
        &self,
        model: &Model,
        signal: Option<CancellationToken>,
    ) -> Result<Option<RequestAuth>, AgentSessionError> {
        let result = match self
            .model_runtime
            .get_auth_for_model(
                model,
                ModelRuntimeAuthOverrides {
                    signal: signal.as_ref().map(abort_scope_from_token),
                    ..Default::default()
                },
            )
            .await
        {
            Ok(result) => result,
            Err(error) => {
                // TS `_getRequiredRequestAuth` 的 catch：`error.cause.message` 是
                // `authHeader requires a resolved API key` 时改抛
                // `formatNoApiKeyFoundMessage(provider)`（含登录帮助）。
                if let Some(details) = &error.details
                    && let Some(cause) = &details.cause
                    && cause.message == "authHeader requires a resolved API key"
                {
                    return Err(AgentSessionError::NoApiKey {
                        provider: model.provider.clone(),
                    });
                }
                return Err(AgentSessionError::other(error.message.clone()));
            }
        };
        if let Some(result) = result
            && (result.auth.api_key.is_some() || result.auth.headers.is_some())
        {
            let request_model = match &result.auth.base_url {
                Some(base_url) => {
                    let mut request_model = model.clone();
                    request_model.base_url = base_url.clone();
                    request_model
                }
                None => model.clone(),
            };
            return Ok(Some(RequestAuth {
                model: request_model,
                api_key: result.auth.api_key,
                headers: without_deleted_headers(result.auth.headers),
                env: result.env,
            }));
        }
        if self.model_runtime.is_using_oauth(&model.provider) {
            return Err(AgentSessionError::AuthenticationFailed {
                provider: model.provider.clone(),
            });
        }
        Err(AgentSessionError::NoApiKey {
            provider: model.provider.clone(),
        })
    }
}
