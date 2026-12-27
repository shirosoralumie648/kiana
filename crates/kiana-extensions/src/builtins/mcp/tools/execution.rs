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
    pub(super) write_guard: Option<write_contract::WriteGuard>,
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
            let mut args = if params.is_null() {
                Value::Object(Map::new())
            } else {
                params
            };
            // 阶段 3：把服务器的进度通知转成一条文本更新，准备单次请求选项并检查取消。
            let (request_options, read_only, idempotent, track) =
                self.request_setup(on_update, signal)?;
            let key_field = self.effect_contract.idempotency_argument.as_deref();
            // 写合同：条件写在派发前检查读取回执，并把读取时的版本注入条件参数；
            // 缺少回执或回执过期时直接拒绝，不进入 effect 记录也不发请求。
            let session_id = ctx.session_manager().get_session_id().to_owned();
            let mut write_call = None;
            if let Some(guard) = &self.write_guard {
                match guard.prepare_write(&session_id, args) {
                    write_contract::WritePreparation::Skip(same) => args = same,
                    write_contract::WritePreparation::Proceed {
                        args: prepared,
                        call,
                    } => {
                        args = prepared;
                        write_call = Some(*call);
                    }
                    write_contract::WritePreparation::Refused(output) => return Ok(*output),
                }
            }
            let (attempt, send_args) = if track {
                match self.effects.begin(&session_id, args.clone(), key_field) {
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
                if let (Some(guard), Some(call)) = (&self.write_guard, write_call.as_ref()) {
                    guard.record_dispatch(call);
                }
            };
            let result = client
                .call_tool_tracked(&options.tool.name, send_args, &request_options, &dispatched)
                .await;
            let result = match result {
                Ok(result) => result,
                Err(error) => {
                    let remote_started = remote_started.load(std::sync::atomic::Ordering::Relaxed);
                    return self.handle_dispatch_error(
                        error,
                        attempt,
                        read_only,
                        idempotent,
                        key_field,
                        remote_started,
                        write_call.as_ref(),
                        tool_call_id,
                        &*ctx,
                    );
                }
            };
            self.convert(
                result,
                attempt,
                read_only,
                idempotent,
                tool_call_id,
                &args,
                write_call.as_ref(),
                signal,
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

    fn request_setup(
        &self,
        on_update: Option<AgentToolUpdateCallback>,
        signal: Option<&CancellationToken>,
    ) -> Result<(McpRequestOptions, bool, bool, bool), AgentToolError> {
        // 阶段 3：把服务器的进度通知转成一条文本更新。没有 on_update 时什么都不做，
        // 但仍返回 Ok——“没人接收进度”不是传输错误。
        let on_progress = self.progress_callback(on_update);
        // 取消令牌是共享句柄（Clone 不复制状态）；signal_reason 保持 None，对应裸 abort。
        // timeout_ms 是单次请求的截止时间，收到进度通知会把它重置为“现在 + 同一个值”。
        let request_options = McpRequestOptions {
            signal: signal.cloned(),
            signal_reason: None,
            timeout_ms: Some(self.options.timeout_ms),
            on_progress: Some(on_progress),
        };
        let hints = self.options.tool.annotations.as_ref();
        let read_only = hints.and_then(|value| value.read_only_hint) == Some(true);
        let idempotent = hints.and_then(|value| value.idempotent_hint) == Some(true);
        let key_field = self.effect_contract.idempotency_argument.as_deref();
        let track = !read_only && (!idempotent || key_field.is_some());
        if signal.is_some_and(CancellationToken::is_cancelled) {
            return Err(agent_error("MCP request was cancelled before dispatch."));
        }
        Ok((request_options, read_only, idempotent, track))
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_dispatch_error(
        &self,
        error: McpTransportError,
        attempt: Option<effects::Attempt>,
        read_only: bool,
        idempotent: bool,
        key_field: Option<&str>,
        remote_started: bool,
        write_call: Option<&write_contract::WriteCall>,
        tool_call_id: &str,
        ctx: &dyn ExtensionToolContextApi,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        let options = &self.options;
        let ambiguous = !read_only && effects::ambiguous(&error) && remote_started;
        if let Some(attempt) = attempt {
            attempt.settle(ambiguous, false);
        }
        if ambiguous {
            let reason = if idempotent || key_field.is_some() {
                "The MCP write may have executed or still be in flight. Outcome unknown. Consult the declared idempotency or status contract before retrying."
            } else {
                "The MCP write may have executed or still be in flight. Outcome unknown. Do not repeat it. Check with the service or ask the user."
            };
            if let (Some(guard), Some(call)) = (&self.write_guard, write_call) {
                guard.mark_write_stale(call, "write_outcome_unknown");
            }
            let mut output = effects::unknown(&options.server, &options.tool.name, reason);
            if let (Some(guard), Some(call)) = (&self.write_guard, write_call) {
                guard.annotate_unknown(
                    &mut output,
                    call,
                    tool_call_id,
                    "请求超时或连接中断，写入结果不明",
                );
            }
            return Ok(output);
        }
        if !remote_started {
            return self.transport_error(error, ctx);
        }
        if let (Some(guard), Some(call)) = (&self.write_guard, write_call) {
            guard.mark_write_stale(call, "write_transport_error");
        }
        let mut output = self.transport_error(error, ctx)?;
        if let (Some(guard), Some(call)) = (&self.write_guard, write_call) {
            guard.annotate_transport_error(&mut output, call, tool_call_id);
        }
        Ok(output)
    }

    fn uncertain_write_result(
        &self,
        converted: Result<AgentToolResult<JsonValue>, AgentToolError>,
        write_call: Option<&write_contract::WriteCall>,
        tool_call_id: &str,
    ) -> AgentToolResult<JsonValue> {
        if let (Some(guard), Some(call)) = (&self.write_guard, write_call) {
            guard.mark_write_stale(call, "write_outcome_unknown");
        }
        let mut guarded = effects::unknown(
            &self.options.server,
            &self.options.tool.name,
            "The MCP write responded but the result could not be verified. Its effect may already have occurred. Check with the service or ask the user before retrying.",
        );
        match converted {
            Ok(mut original) => {
                original.details["remoteEffect"] = guarded.details["remoteEffect"].clone();
                original.content.splice(0..0, guarded.content);
                if let (Some(guard), Some(call)) = (&self.write_guard, write_call) {
                    guard.annotate_unknown(
                        &mut original,
                        call,
                        tool_call_id,
                        "写入已返回但结果无法验证",
                    );
                }
                original
            }
            Err(error) => {
                let diagnostic = kiana_core::artifact_store::redact_secrets(&error.message).0;
                guarded.content.push(text_block(diagnostic));
                if let (Some(guard), Some(call)) = (&self.write_guard, write_call) {
                    guard.annotate_unknown(
                        &mut guarded,
                        call,
                        tool_call_id,
                        "写入已返回但结果无法验证",
                    );
                }
                guarded
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn convert(
        &self,
        result: CallToolResult,
        mut attempt: Option<effects::Attempt>,
        read_only: bool,
        idempotent: bool,
        tool_call_id: &str,
        args: &Value,
        write_call: Option<&write_contract::WriteCall>,
        signal: Option<&CancellationToken>,
        ctx: &dyn ExtensionToolContextApi,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        let options = &self.options;
        let session_id = ctx.session_manager().get_session_id().to_owned();
        // 阶段 4：转换前取一次“资源可读”快照（只影响 resource_link 的提示文本）。
        let readable_resources = options
            .readable_resources
            .as_ref()
            .map(|readable| readable())
            .unwrap_or(false);
        // 写合同需要转换前的原始结果做冲突识别和读回执快照。
        let raw_result = self.write_guard.as_ref().map(|_| result.clone());
        let server_success = result.is_error != Some(true)
            && !kiana_json::js_string::is_truthy(result.extra.get("isError"));
        // 条件写返回冲突：不重发旧写，先自动重读并展示差异。
        if let Some(output) = self
            .conflict_outcome(
                &mut attempt,
                write_call,
                raw_result.as_ref(),
                tool_call_id,
                signal,
                ctx,
            )
            .await
        {
            return Ok(output);
        }
        // 阶段 5：转换。save_output 为 None → 需要落盘时用默认临时文件。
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
            return Ok(self.uncertain_write_result(converted, write_call, tool_call_id));
        }

        let mut converted = match converted {
            Ok(converted) => converted,
            Err(error) => {
                if let (Some(guard), Some(call)) = (&self.write_guard, write_call) {
                    guard.mark_write_stale(call, "write_conversion_failed");
                }
                return Err(error);
            }
        };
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
        if let (Some(guard), Some(call)) = (&self.write_guard, write_call) {
            if validated_success {
                guard.mark_write_stale(call, "write_succeeded");
                guard.annotate_write_success(&mut converted, call, tool_call_id);
            } else {
                guard.mark_write_stale(call, "write_failed");
                guard.annotate_write_failure(&mut converted, call, tool_call_id);
            }
        }
        if !read_only && validated_success {
            self.observe_write_readback(&mut converted, tool_call_id, args, ctx)
                .await;
        }
        if validated_success
            && let Some(guard) = &self.write_guard
            && let Some(raw) = raw_result.as_ref()
            && guard.has_reads()
        {
            let captures = guard.capture_reads(&session_id, tool_call_id, args, raw);
            let notes = guard.commit_reads(captures);
            guard.annotate_reads(&mut converted, &notes);
        }
        Ok(converted)
    }

    /// 写成功后按效果契约读回；没有读回定义时只报告已观测到写入。
    async fn observe_write_readback(
        &self,
        converted: &mut AgentToolResult<JsonValue>,
        tool_call_id: &str,
        args: &Value,
        ctx: &dyn ExtensionToolContextApi,
    ) {
        if let (Some(readback), Some(resolve)) =
            (&self.effect_contract.readback, &self.resolve_read)
        {
            effects::observe(readback, resolve, ctx, tool_call_id, args, converted).await;
        } else if self
            .options
            .tool
            .annotations
            .as_ref()
            .and_then(|value| value.read_only_hint)
            == Some(false)
        {
            effects::reported_only(tool_call_id, converted);
        }
    }

    /// 写返回冲突时结算效果尝试，并交给写合同自动重读、展示差异。
    #[allow(clippy::too_many_arguments)]
    async fn conflict_outcome(
        &self,
        attempt: &mut Option<effects::Attempt>,
        write_call: Option<&write_contract::WriteCall>,
        raw: Option<&CallToolResult>,
        tool_call_id: &str,
        signal: Option<&CancellationToken>,
        ctx: &dyn ExtensionToolContextApi,
    ) -> Option<AgentToolResult<JsonValue>> {
        let (Some(guard), Some(call), Some(raw)) = (&self.write_guard, write_call, raw) else {
            return None;
        };
        let matched = guard.conflict_match(call, raw)?;
        if let Some(attempt) = attempt.take() {
            attempt.settle(false, false);
        }
        Some(
            guard
                .handle_conflict(call, matched, raw, tool_call_id, signal, ctx)
                .await,
        )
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
