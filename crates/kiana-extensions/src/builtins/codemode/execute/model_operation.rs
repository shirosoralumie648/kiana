use super::*;
use kiana_agent_core::types::{AgentToolCall, AgentToolExecute, BoxFuture};

#[derive(Clone, Copy)]
pub(super) enum ModelOperation {
    Classify,
    GenerateImages,
}

impl ModelOperation {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Classify => "models.classify",
            Self::GenerateImages => "models.generateImages",
        }
    }

    fn model_type(self) -> ModelType {
        match self {
            Self::Classify => ModelType::Classifier,
            Self::GenerateImages => ModelType::Image,
        }
    }
}

#[derive(Clone)]
pub(super) struct ModelOperationHost {
    pub(super) ctx: Arc<dyn ExtensionToolContextApi>,
    pub(super) scope: Option<ToolExecutionScope>,
    pub(super) limiter: Arc<ModelCallLimiter>,
    pub(super) add_usage: Arc<dyn Fn(Usage) + Send + Sync>,
    pub(super) add_generated_images: Arc<dyn Fn(usize) + Send + Sync>,
    pub(super) cancellation: Arc<ScriptCancellation>,
}

impl ModelOperationHost {
    pub(super) async fn run(
        self,
        operation: ModelOperation,
        id: String,
        model: JsonValue,
        context: JsonValue,
        signal: CancellationToken,
    ) -> (Result<JsonValue, String>, ModelCallResult) {
        let result = self.dispatch(operation, id, model, context, &signal).await;
        match result {
            Ok((value, record)) => (Ok(value), record),
            Err(error) => (
                Err(error.clone()),
                ModelCallResult {
                    stop_reason: if signal.is_cancelled() {
                        StopKind::Aborted
                    } else {
                        StopKind::Error
                    },
                    error_message: Some(error),
                    usage: None,
                },
            ),
        }
    }

    async fn dispatch(
        self,
        operation: ModelOperation,
        id: String,
        model: JsonValue,
        context: JsonValue,
        signal: &CancellationToken,
    ) -> Result<(JsonValue, ModelCallResult), String> {
        let scope = self.scope.clone().ok_or_else(|| {
            "Session tool policy is unavailable for this model operation".to_string()
        })?;
        let call = AgentToolCall {
            id,
            name: operation.name().to_string(),
            arguments: IndexMap::from([
                ("model".to_string(), model),
                ("context".to_string(), context),
            ]),
            ..Default::default()
        };
        let record = Arc::new(Mutex::new(None));
        let cancellation = Arc::clone(&self.cancellation);
        let tool = AgentTool {
            name: call.name.clone(),
            label: call.name.clone(),
            description: "Run a model operation from a codemode script".to_string(),
            parameters: JsonValue::Object(Map::from_iter([(
                "type".to_string(),
                JsonValue::String("object".to_string()),
            )])),
            constrained_sampling: None,
            output_schema: None,
            prepare_arguments: None,
            execution_mode: None,
            replay: None,
            execute: Arc::new(ModelOperationExecutor {
                operation,
                host: self,
                record: Arc::clone(&record),
            }),
        };
        let outcome = scope.run_synthetic_tool(call, tool, signal.clone()).await?;
        cancellation.observe(&outcome);
        let Some(value) = outcome.result.structured_content else {
            let message = text_of(&outcome.result);
            return Err(if message.is_empty() {
                format!("{} was blocked", operation.name())
            } else {
                message
            });
        };
        let provider_record = record
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
            .ok_or_else(|| format!("{} returned no model result", operation.name()))?;
        Ok((value, provider_record))
    }
}

struct ModelOperationExecutor {
    operation: ModelOperation,
    host: ModelOperationHost,
    record: Arc<Mutex<Option<ModelCallResult>>>,
}

impl AgentToolExecute for ModelOperationExecutor {
    fn execute<'a>(
        &'a self,
        _id: &'a str,
        input: JsonValue,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            let _permit = self.host.limiter.acquire().await;
            let (value, result) = self
                .invoke(&input, signal.cloned().unwrap_or_default())
                .await
                .map_err(input_type_error)?;
            let usage = result.usage.clone();
            if let Some(usage) = &usage {
                if let Some(scope) = &self.host.scope {
                    scope.record_model_usage(usage);
                }
                (self.host.add_usage)(usage.clone());
            }
            let content = result
                .error_message
                .clone()
                .map(text_block)
                .into_iter()
                .collect();
            let is_error = (result.stop_reason != StopKind::Stop).then_some(true);
            *self
                .record
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Some(result);
            Ok(AgentToolResult {
                content,
                details: JsonValue::Null,
                structured_content: Some(value),
                usage,
                is_error,
                terminate: None,
            })
        })
    }
}

impl ModelOperationExecutor {
    async fn invoke(
        &self,
        input: &JsonValue,
        signal: CancellationToken,
    ) -> Result<(JsonValue, ModelCallResult), String> {
        if signal.is_cancelled() {
            return Err("Operation aborted".to_string());
        }
        if let Some(reason) = self
            .host
            .scope
            .as_ref()
            .and_then(ToolExecutionScope::additional_model_call_stop_reason)
        {
            return Err(format!(
                "{} cannot start: the {} budget is exhausted.",
                self.operation.name(),
                reason.as_str()
            ));
        }
        let model = resolve_model(
            self.operation.name(),
            self.operation.model_type(),
            input.get("model"),
            &self.host.ctx,
        )?;
        let models = self.host.ctx.model_registry();
        match self.operation {
            ModelOperation::Classify => {
                let context = check_classifier_context(input.get("context"))?;
                let result = models
                    .classify(
                        &model,
                        &context,
                        ModelsClassifierOptions {
                            base: ClassifierOptions {
                                signal: Some(signal),
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                    )
                    .await;
                Ok((
                    serde_json::to_value(&result).unwrap_or(JsonValue::Null),
                    ModelCallResult {
                        stop_reason: result.stop_reason.into(),
                        error_message: result.error_message,
                        usage: result.usage,
                    },
                ))
            }
            ModelOperation::GenerateImages => {
                let context = check_images_context(input.get("context"))?;
                let result = models
                    .generate_images(
                        &model,
                        &context,
                        ModelsImagesOptions {
                            base: ImagesOptions {
                                signal: Some(signal),
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                    )
                    .await;
                (self.host.add_generated_images)(
                    result
                        .output
                        .iter()
                        .filter(|block| matches!(block, UserContentBlock::Image(_)))
                        .count(),
                );
                Ok((
                    serde_json::to_value(&result).unwrap_or(JsonValue::Null),
                    ModelCallResult {
                        stop_reason: result.stop_reason.into(),
                        error_message: result.error_message,
                        usage: result.usage,
                    },
                ))
            }
        }
    }
}

/// 解析脚本给的模型（只按 provider + id），解析失败时的错误文本。
///
/// 第一个参数是模型信息对象（通常来自 `models.getModelOfType`）；这里只读 `provider` 与
/// `id`，忽略对象里的其它字段。解析不到时区分两种文案：该 provider/id 存在但类型不同
/// （“是 X 模型，不是 Y 模型”），或完全未知（附 `getAvailableOfType` 提示）。传 `undefined`
/// 时额外提示 `getModelOfType()` 对未知 provider/id 返回 undefined。
fn resolve_model(
    name: &str,
    model_type: ModelType,
    model: Option<&JsonValue>,
    ctx: &Arc<dyn ExtensionToolContextApi>,
) -> Result<Model, String> {
    let type_name = model_type_str(model_type);
    let list_hint = format!(
        "List the {type_name} models you can use with models.getAvailableOfType(\"{type_name}\")."
    );
    let given = model.and_then(JsonValue::as_object);
    let provider = given
        .and_then(|given| given.get("provider"))
        .and_then(JsonValue::as_str);
    let id = given
        .and_then(|given| given.get("id"))
        .and_then(JsonValue::as_str);
    let (Some(provider), Some(id)) = (provider, id) else {
        let undefined_hint = if matches!(model, None | Some(JsonValue::Null)) {
            " models.getModelOfType() returns undefined for an unknown provider or id."
        } else {
            ""
        };
        return Err(format!(
            "{name}() expects {} model as its first argument, got {}.{undefined_hint} {list_hint}",
            with_article(type_name),
            describe_value(model)
        ));
    };
    let reference = format!("{provider}/{id}");
    let models = ctx.model_registry();
    if let Some(resolved) = models.get_model_of_type(model_type, provider, id) {
        return Ok(resolved);
    }
    let actual_type = [ModelType::Chat, ModelType::Image, ModelType::Classifier]
        .into_iter()
        .find(|other| {
            *other != model_type && models.get_model_of_type(*other, provider, id).is_some()
        });
    Err(match actual_type {
        Some(actual) => format!(
            "\"{reference}\" is {} model, not {} model. {list_hint}",
            with_article(model_type_str(actual)),
            with_article(type_name)
        ),
        None => format!("Unknown {type_name} model \"{reference}\". {list_hint}"),
    })
}

fn model_type_str(model_type: ModelType) -> &'static str {
    match model_type {
        ModelType::Chat => "chat",
        ModelType::Image => "image",
        ModelType::Classifier => "classifier",
    }
}
