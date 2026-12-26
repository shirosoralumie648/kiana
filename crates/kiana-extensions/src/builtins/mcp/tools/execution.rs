use super::*;
use kiana_agent_core::ConcurrencySafety;

/// 执行一个 MCP 工具定义。
///
/// `ToolDefinition::execute` 是 `Arc<dyn ToolDefinitionExecute>`，需要一个自持有的结构体
/// 保存全部选项；每次执行都通过 [`McpGetClientFn`] 重新取连接，拿到的是当前连接而不是
/// 注册时的快照。
pub(super) struct McpToolExecutable {
    pub(super) options: McpToolDefinitionOptions,
    pub(super) effect_contract: effects::EffectContract,
    pub(super) resolve_read: Option<effects::ResolveRead>,
    pub(super) effects: effects::Effects,
    pub(super) recovery_entrypoint: Option<recovery::RecoveryEntrypoint>,
}

impl ToolDefinitionExecute for McpToolExecutable {
    fn concurrency_safety(&self, _params: &JsonValue) -> Option<ConcurrencySafety> {
        (self
            .options
            .tool
            .annotations
            .as_ref()
            .and_then(|annotations| annotations.read_only_hint)
            == Some(true))
        .then_some(ConcurrencySafety::Shared)
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
        ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            // 阶段 1：取当前连接。服务器被禁用、仍在启动、工具已下架都在这里失败
            // （错误由 mcp/index.rs 的 get_client 闭包构造），消息原样交给上层。
            let options = &self.options;
            let client = match (options.get_client)().await {
                Ok(client) => client,
                Err(error) => return self.transport_error(error, &*ctx),
            };
            // 阶段 2：参数归一化。TS 的 `params ?? {}`：模型没给参数时发送空对象而不是 null。
            let args = if params.is_null() {
                Value::Object(Map::new())
            } else {
                params
            };
            // 阶段 3：把服务器的进度通知转成一条文本更新。没有 on_update 时什么都不做，
            // 但仍返回 Ok——“没人接收进度”不是传输错误。
            let on_progress = self.progress_callback(on_update);
            // 取消令牌是共享句柄（Clone 不复制状态）；signal_reason 保持 None，对应裸 abort。
            // timeout_ms 是单次请求的截止时间，收到进度通知会把它重置为“现在 + 同一个值”。
            let request_options = McpRequestOptions {
                signal: signal.cloned(),
                signal_reason: None,
                timeout_ms: Some(options.timeout_ms),
                on_progress: Some(on_progress),
            };
            let hints = options.tool.annotations.as_ref();
            let read_only = hints.and_then(|value| value.read_only_hint) == Some(true);
            let idempotent = hints.and_then(|value| value.idempotent_hint) == Some(true);
            let key_field = self.effect_contract.idempotency_argument.as_deref();
            let track = !read_only && (!idempotent || key_field.is_some());
            if signal.is_some_and(CancellationToken::is_cancelled) {
                return Err(agent_error("MCP request was cancelled before dispatch."));
            }
            let (attempt, send_args) = if track {
                match self.effects.begin(
                    ctx.session_manager().get_session_id(),
                    args.clone(),
                    key_field,
                ) {
                    Ok((attempt, arguments)) => (Some(attempt), arguments),
                    Err(reason) => {
                        return Ok(effects::unknown(
                            &options.server,
                            &options.tool.name,
                            reason,
                        ));
                    }
                }
            } else {
                (None, args.clone())
            };
            let remote_started = std::sync::atomic::AtomicBool::new(false);
            let dispatched = || {
                remote_started.store(true, std::sync::atomic::Ordering::Relaxed);
                if let Some(attempt) = &attempt {
                    attempt.dispatched();
                }
            };
            let result = client
                .call_tool_tracked(&options.tool.name, send_args, &request_options, &dispatched)
                .await;
            let result = match result {
                Ok(result) => result,
                Err(error) => {
                    let ambiguous = !read_only
                        && effects::ambiguous(&error)
                        && remote_started.load(std::sync::atomic::Ordering::Relaxed);
                    if let Some(attempt) = attempt {
                        attempt.settle(ambiguous, false);
                    }
                    if ambiguous {
                        let reason = if idempotent || key_field.is_some() {
                            "The MCP write may have executed or still be in flight. Outcome unknown. Consult the declared idempotency or status contract before retrying."
                        } else {
                            "The MCP write may have executed or still be in flight. Outcome unknown. Do not repeat it. Check with the service or ask the user."
                        };
                        return Ok(effects::unknown(
                            &options.server,
                            &options.tool.name,
                            reason,
                        ));
                    }
                    return self.transport_error(error, &*ctx);
                }
            };
            self.convert(
                result,
                attempt,
                read_only,
                idempotent,
                tool_call_id,
                &args,
                &*ctx,
            )
            .await
        })
    }
}

impl McpToolExecutable {
    fn progress_callback(
        &self,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> kiana_mcp::client::ProgressCallback {
        let options = &self.options;
        let progress_server = options.server.clone();
        let progress_tool = options.tool.name.clone();
        let progress_update = on_update;
        Arc::new(move |progress: &Value| {
            if let Some(on_update) = &progress_update {
                let mut details = details_json(&progress_server, &progress_tool, None);
                details["workProgress"] = work_progress(progress);
                on_update(AgentToolResult {
                    content: vec![text_block(progress_text(progress))],
                    details,
                    structured_content: None,
                    usage: None,
                    is_error: None,
                    terminate: None,
                });
            }
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn convert(
        &self,
        result: CallToolResult,
        attempt: Option<effects::Attempt>,
        read_only: bool,
        idempotent: bool,
        tool_call_id: &str,
        args: &Value,
        ctx: &dyn ExtensionToolContextApi,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        let options = &self.options;
        // 阶段 4：转换前取一次“资源可读”快照（只影响 resource_link 的提示文本）。
        let readable_resources = options
            .readable_resources
            .as_ref()
            .map(|readable| readable())
            .unwrap_or(false);
        // 阶段 5：转换。save_output 为 None → 需要落盘时用默认临时文件。
        let server_success = result.is_error != Some(true)
            && !kiana_json::js_string::is_truthy(result.extra.get("isError"));
        let converted = convert_mcp_result_with_schema(
            &options.server,
            &options.tool.name,
            result,
            ConvertMcpResultOptions {
                save_output: None,
                readable_resources,
            },
            options
                .tool
                .output_schema
                .clone()
                .map(Value::Object)
                .or_else(|| options.tool.extra.get("outputSchema").cloned()),
            read_only,
        )
        .await;
        let validated_success = converted
            .as_ref()
            .is_ok_and(|value| value.is_error != Some(true));
        let uncertain_result = server_success && !validated_success;
        if let Some(attempt) = attempt {
            attempt.settle(uncertain_result, validated_success);
        }
        if !read_only && uncertain_result {
            let mut guarded = effects::unknown(
                &options.server,
                &options.tool.name,
                "The MCP write responded but the result could not be verified. Its effect may already have occurred. Check with the service or ask the user before retrying.",
            );
            return Ok(match converted {
                Ok(mut original) => {
                    original.details["remoteEffect"] = guarded.details["remoteEffect"].clone();
                    original.content.splice(0..0, guarded.content);
                    original
                }
                Err(error) => {
                    let diagnostic = kiana_core::artifact_store::redact_secrets(&error.message).0;
                    guarded.content.push(text_block(diagnostic));
                    guarded
                }
            });
        }

        let mut converted = converted?;
        if converted.is_error == Some(true)
            && let Some(recommendation) = self.effect_contract.recovery.structured(
                converted.structured_content.as_ref(),
                read_only || idempotent,
            )
        {
            recovery::append(
                &mut converted,
                recommendation,
                ctx.mode(),
                ctx.ui().supports_mcp_recovery_commands(),
                self.recovery_entrypoint.as_ref(),
            );
        }
        if !read_only && validated_success {
            if let (Some(readback), Some(resolve)) =
                (&self.effect_contract.readback, &self.resolve_read)
            {
                effects::observe(readback, resolve, ctx, tool_call_id, args, &mut converted).await;
            } else if options
                .tool
                .annotations
                .as_ref()
                .and_then(|value| value.read_only_hint)
                == Some(false)
            {
                effects::reported_only(tool_call_id, &mut converted);
            }
        }
        Ok(converted)
    }

    fn transport_error(
        &self,
        error: McpTransportError,
        ctx: &dyn ExtensionToolContextApi,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        let diagnostic = if error.name() == "McpHostSignInRequired" {
            // The legacy runtime message embeds a command intended for interactive callers.
            // Tool results get a current entrypoint only when the host confirms one.
            "This MCP connection requires sign-in.".to_owned()
        } else {
            kiana_core::artifact_store::redact_secrets(&error.to_string()).0
        };
        let Some(recommendation) = recovery::transport(&error) else {
            return Err(agent_error(diagnostic));
        };
        let mut output = AgentToolResult {
            content: vec![text_block(diagnostic)],
            details: details_json(&self.options.server, &self.options.tool.name, None),
            structured_content: None,
            usage: None,
            is_error: Some(true),
            terminate: None,
        };
        recovery::append(
            &mut output,
            recommendation,
            ctx.mode(),
            ctx.ui().supports_mcp_recovery_commands(),
            self.recovery_entrypoint.as_ref(),
        );
        Ok(output)
    }
}

/// A tool notice shares only typed counts and closed-set phases with Work.
/// The ordinary tool view still displays the original progress message.
fn work_progress(update: &Value) -> Value {
    const LIMIT: u64 = 1_000_000_000;
    let count = |key: &str| {
        let value = update[key].as_f64()?;
        (value.is_finite() && value >= 0.0 && value <= LIMIT as f64 && value.fract() == 0.0)
            .then_some(value as u64)
    };
    let phase = match update["message"].as_str() {
        Some("setup" | "queued" | "starting") => "starting",
        Some("finalizing" | "teardown" | "finishing") => "finalizing",
        _ => "running",
    };
    serde_json::json!({
        "source":"mcp", "phase":phase, "current":count("progress"), "total":count("total")
    })
}
