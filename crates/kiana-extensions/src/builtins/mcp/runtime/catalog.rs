//! MCP 目录初始化和变更通知。

use super::*;

impl McpServerConnection {
    /// 当前错误（快照）。
    pub fn error(&self) -> Option<String> {
        let other = read_lock(&self.fields.error).clone();
        let refresh = self
            .inner
            .tool_refresh_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let refresh = refresh.as_ref().map(|(error, recovered)| {
            let label = if self.state() != ServerState::Connected {
                "历史记录，连接未就绪"
            } else if *recovered {
                "历史记录，工具列表已恢复"
            } else {
                "工具列表未更新，暂用上次结果"
            };
            (label, error)
        });
        match (other, refresh) {
            (Some(other), Some((label, error))) => Some(format!("{label}\n{other}\n{error}")),
            (None, Some((label, error))) => Some(format!("{label}：{error}")),
            (other, None) => other,
        }
    }

    /// 连接之后的初始化与状态记录。
    ///
    /// 顺序：`connect`（启动传输 + initialize 握手）→ 注册工具变更/关闭监听 → 按 capabilities
    /// 决定是否 `tools/list` → 再次确认连接仍有效 → 一次性发布 tools/has_resources/
    /// instructions/state → 通知回调。
    pub(super) async fn setup_connected_client(
        &self,
        client: &Arc<McpClient>,
        transport: &Arc<dyn McpTransport>,
        stdio: Option<&Arc<StdioTransport>>,
    ) -> Result<(), McpTransportError> {
        // 1) 启动传输并完成 initialize 握手；失败（传输、协议、超时）由调用方关闭 client。
        client.connect(Arc::clone(transport)).await?;
        self.install_catalog_listeners(client, stdio);
        // 没有 tools capability 的服务器（只有 prompts 或 resources）不回答 tools/list。
        let capabilities = client.server_capabilities();
        let has_tools = capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.has_tools());
        // prompts capability 按类型化字段判断，未声明时不发列表请求。
        let has_prompts = capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.prompts.is_some());
        // 监听器已经安装，但此时客户端尚未登记；期间的刷新可能先完成并被丢弃。
        // 用通知代次包住初始读取，若期间发生变化则重新读取，再与登记原子提交。
        let (tools, prompts, generation) = loop {
            let (tools_generation, prompts_generation) = {
                let generation = self
                    .inner
                    .tools_refresh_generation
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                (
                    *generation,
                    self.inner.prompts_refresh_generation.load(Ordering::SeqCst),
                )
            };
            let tools = if has_tools {
                client.list_tools(&McpRequestOptions::new()).await
            } else {
                Ok(Vec::new())
            };
            let prompts = if has_prompts {
                client.list_prompts(&McpRequestOptions::new()).await
            } else {
                Ok(Vec::new())
            };
            let mut generation = self
                .inner
                .tools_refresh_generation
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.check_ready_to_publish(client)?;
            if *generation == tools_generation
                && self.inner.prompts_refresh_generation.load(Ordering::SeqCst)
                    == prompts_generation
            {
                // 过期的错误也不能中止连接，只有当前代的结果可以生效。
                let tools = tools?;
                let prompts = prompts?;
                // 连接期间的刷新即使晚于这里返回，也不能覆盖这次补查。
                *generation += 1;
                self.inner
                    .prompts_refresh_generation
                    .fetch_add(1, Ordering::SeqCst);
                break (tools, prompts, generation);
            }
            drop(generation);
        };
        // 4) 先登记 current_client（后续请求才能复用），再发布其余字段。
        self.set_current_client(Some(Arc::clone(client)));
        self.set_tools(tools);
        if has_tools {
            if let Some((_, recovered)) = self
                .inner
                .tool_refresh_error
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_mut()
            {
                *recovered = true;
            }
        }
        self.set_prompts(prompts);
        // TS: `client.serverCapabilities?.resources !== undefined` —— **存在性**，不是真值：
        // `resources: null`/`false`/`[]` 也算有 resources。宽松解析把非对象值（含显式 `null`，
        // 由 `patch_nulls` 补回）留在 `extra` 里，所以两处都要看。
        let has_resources = capabilities.as_ref().is_some_and(|capabilities| {
            capabilities.resources.is_some() || capabilities.extra.contains_key("resources")
        });
        self.fields
            .has_resources
            .store(has_resources, Ordering::SeqCst);
        self.set_instructions(
            client
                .instructions()
                .map(sanitize_instructions)
                .filter(|instructions| !instructions.is_empty()),
        );
        self.set_state(ServerState::Connected);
        self.set_error(None);
        drop(generation);
        (self.inner.on_tools)(self);
        self.changed();
        Ok(())
    }

    fn install_catalog_listeners(
        &self,
        client: &Arc<McpClient>,
        stdio: Option<&Arc<StdioTransport>>,
    ) {
        // 2) 工具/prompt 列表变化通知：异步刷新，不阻塞通知分发。
        let connection_inner = Arc::downgrade(&self.inner);
        let connection_fields = Arc::downgrade(&self.fields);
        let entry = self.entry.clone();
        let tools_client = Arc::downgrade(client);
        client.on_notification(
            "notifications/tools/list_changed",
            Arc::new(move |_params: Option<&Value>| {
                let (Some(inner), Some(fields), Some(client)) = (
                    connection_inner.upgrade(),
                    connection_fields.upgrade(),
                    tools_client.upgrade(),
                ) else {
                    return Ok(());
                };
                let connection = McpServerConnection {
                    entry: entry.clone(),
                    inner,
                    fields,
                };
                let generation = {
                    let mut generation = connection
                        .inner
                        .tools_refresh_generation
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if connection.closed()
                        || connection
                            .current_client()
                            .is_some_and(|current| !transport_ptr_eq(&current, &client))
                    {
                        return Ok(());
                    }
                    *generation += 1;
                    *generation
                };
                tokio::spawn(async move {
                    connection.refresh_tools(client, generation).await;
                });
                Ok(())
            }),
        );
        let connection_inner = Arc::downgrade(&self.inner);
        let connection_fields = Arc::downgrade(&self.fields);
        let entry = self.entry.clone();
        let prompts_client = Arc::downgrade(client);
        client.on_notification(
            "notifications/prompts/list_changed",
            Arc::new(move |_params: Option<&Value>| {
                let (Some(inner), Some(fields), Some(client)) = (
                    connection_inner.upgrade(),
                    connection_fields.upgrade(),
                    prompts_client.upgrade(),
                ) else {
                    return Ok(());
                };
                let connection = McpServerConnection {
                    entry: entry.clone(),
                    inner,
                    fields,
                };
                let generation = {
                    let _guard = connection
                        .inner
                        .tools_refresh_generation
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if connection.closed()
                        || connection
                            .current_client()
                            .is_some_and(|current| !transport_ptr_eq(&current, &client))
                    {
                        return Ok(());
                    }
                    connection
                        .inner
                        .prompts_refresh_generation
                        .fetch_add(1, Ordering::SeqCst)
                        + 1
                };
                tokio::spawn(async move {
                    connection.refresh_prompts(client, generation).await;
                });
                Ok(())
            }),
        );
        // 3) 传输关闭：只处理“当前客户端且未关闭”的情况，见 handle_client_close。
        let connection_inner = Arc::downgrade(&self.inner);
        let connection_fields = Arc::downgrade(&self.fields);
        let entry = self.entry.clone();
        let close_client = Arc::downgrade(client);
        let close_stdio = stdio.cloned();
        client.on_close(Arc::new(move || {
            if let (Some(inner), Some(fields), Some(client)) = (
                connection_inner.upgrade(),
                connection_fields.upgrade(),
                close_client.upgrade(),
            ) {
                McpServerConnection {
                    entry: entry.clone(),
                    inner,
                    fields,
                }
                .handle_client_close(&client, close_stdio.clone());
            }
            Ok(())
        }));
    }

    /// `notifications/tools/list_changed` 的处理：重新 `tools/list`。
    ///
    /// 只有当前客户端的最新刷新可以更新工具或错误。回调在释放锁后触发。
    async fn refresh_tools(&self, client: Arc<McpClient>, generation: u64) {
        if self.require_project_access().is_err() {
            return;
        }

        let result = client.list_tools(&McpRequestOptions::new()).await;
        let tools_changed = {
            let latest = self
                .inner
                .tools_refresh_generation
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let current = self
                .inner
                .client
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *latest != generation
                || self.closed()
                || !current
                    .as_ref()
                    .is_some_and(|current| transport_ptr_eq(current, &client))
            {
                return;
            }
            match result {
                Ok(tools) => {
                    self.set_tools(tools);
                    if let Some((_, recovered)) = self
                        .inner
                        .tool_refresh_error
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .as_mut()
                    {
                        *recovered = true;
                    }
                    true
                }
                Err(error) => {
                    *self
                        .inner
                        .tool_refresh_error
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        Some((format!("Failed to refresh tools: {error}"), false));
                    false
                }
            }
        };
        if tools_changed {
            (self.inner.on_tools)(self);
        }
        self.changed();
    }

    /// `notifications/prompts/list_changed` 的处理：重新 `prompts/list`。
    ///
    /// 与 [`Self::refresh_tools`] 相同：失败只写 `error`（`Failed to refresh prompts: ...`）
    /// 不改 state；成功后复用 `on_tools` 回调，让扩展重新注册 prompt 命令（命令按名字覆盖，
    /// 已删除的 prompt 由命令处理器在调用时判定“不再可用”）。
    async fn refresh_prompts(&self, client: Arc<McpClient>, generation: u64) {
        if self.require_project_access().is_err() {
            return;
        }

        let result = client.list_prompts(&McpRequestOptions::new()).await;
        let prompts_changed = {
            let _guard = self
                .inner
                .tools_refresh_generation
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let current = self
                .inner
                .client
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self.inner.prompts_refresh_generation.load(Ordering::SeqCst) != generation
                || self.closed()
                || !current
                    .as_ref()
                    .is_some_and(|current| transport_ptr_eq(current, &client))
            {
                return;
            }
            match result {
                Ok(prompts) => {
                    self.set_prompts(prompts);
                    true
                }
                Err(error) => {
                    self.set_error(Some(format!("Failed to refresh prompts: {error}")));
                    false
                }
            }
        };
        if prompts_changed {
            (self.inner.on_tools)(self);
        }
        self.changed();
    }
}
