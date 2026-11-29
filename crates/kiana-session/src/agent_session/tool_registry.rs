//! 实现 Core 的工具注册、暴露状态、提示词转换与相关更新。
//! 会话与扩展宿主用这些方法读取工具列表和准备下一轮运行。

use super::*;

impl Core {
    /// `getAllTools()`。
    pub(super) fn get_all_tools(&self) -> Vec<ToolInfo> {
        self.flush_pending_tool_refresh();
        // 先复制，避免在持有 `tool_definitions` 锁时调用 `tool_exposure`（同一把锁）。
        let definitions: Vec<(String, ToolDefinitionEntry)> = lock(&self.tool_definitions)
            .iter()
            .map(|(name, entry)| (name.clone(), entry.clone()))
            .collect();
        definitions
            .into_iter()
            .filter(|(name, _)| !self.is_host_only_tool(name))
            .map(|(name, entry)| ToolInfo {
                exposure: self.tool_exposure(&name),
                name: entry.definition.name.clone(),
                description: entry.definition.description.clone(),
                parameters: entry.definition.parameters.clone(),
                prompt_guidelines: entry.definition.prompt_guidelines.clone(),
                reaches_tools: entry.definition.reaches_tools.clone(),
                namespace: entry.definition.namespace.clone(),
                annotations: entry.definition.annotations.clone(),
                source_info: entry.source_info.clone(),
            })
            .collect()
    }

    /// `_rebuildSystemPrompt` 的 Core 版本（技能/上下文来自命令快照）。
    pub(super) fn system_prompt_inner(&self) -> String {
        let options = lock(&self.run_system_prompt_options)
            .clone()
            .or_else(|| lock(&self.base_system_prompt_options).clone());
        match options {
            Some(options) => {
                build_system_prompt(&normalized_to_build_options(&options)).unwrap_or_default()
            }
            None => String::new(),
        }
    }

    /// `_refreshToolRegistry`。
    pub(super) fn flush_pending_tool_refresh(&self) {
        if self.pending_tool_refresh.swap(false, Ordering::SeqCst) {
            self.refresh_tool_registry(None, false);
        }
    }

    /// 把工具注册表的变更落到 agent：重算定义表（内建 + SDK + 扩展，先过 allow/exclude
    /// 过滤）、归一化 snippet/guidelines、包装内建与扩展工具进 `tool_registry`，再按
    /// `active_tool_names` / allowlist / `include_all_extension_tools` / 待激活名单算出
    /// 下一个激活集合并调用 `set_active_tools`（其内部还会重建系统提示）。
    /// 注意与 `flush_pending_tool_refresh` 的关系：扩展派发期间的 `refreshTools()` 只置
    /// 标志（regression #5109），真正的重建推迟到这里的读取点。
    pub(super) fn refresh_tool_registry(
        &self,
        active_tool_names: Option<Vec<String>>,
        include_all_extension_tools: bool,
    ) {
        self.pending_tool_refresh.store(false, Ordering::SeqCst);
        let previous_activated_on_registration: HashSet<String> = lock(&self.tool_registry)
            .keys()
            .filter(|name| self.is_activated_on_registration(name))
            .cloned()
            .collect();
        let previous_active_tool_names = self.get_active_tool_names();

        let registered_tools = self
            .runner()
            .map(|runner| runner.get_all_registered_tools())
            .unwrap_or_default();
        let mut all_custom_tools: Vec<RegisteredTool> = registered_tools
            .into_iter()
            .filter(|tool| self.should_register_tool(&tool.definition.name))
            .collect();
        for definition in &self.custom_tools {
            if self.should_register_tool(&definition.name) {
                all_custom_tools.push(RegisteredTool {
                    definition: definition.clone(),
                    source_info: create_synthetic_source_info(
                        &format!("<sdk:{}>", definition.name),
                        kiana_core::source_info::SyntheticSourceInfoOptions {
                            source: "sdk".to_string(),
                            ..Default::default()
                        },
                    ),
                });
            }
        }
        // 第 5 周：注册会话级 `skill` 工具。`SkillTool::invoke` 内部登记激活，
        // `permission_refusal_inner` 读取同一份台账应用 `allowed-tools`。
        // 扩展/SDK 已注册同名工具时不覆盖（扩展优先）。
        // 没有技能定义时不注册 `skill` 工具：避免给每个无技能会话的系统提示/tools
        // schema 增加无用的 token（也保持既有会话快照稳定）。
        if !lock(&self.skill_definitions).is_empty()
            && self.should_register_tool(SKILL_TOOL_NAME)
            && !all_custom_tools
                .iter()
                .any(|tool| tool.definition.name == SKILL_TOOL_NAME)
        {
            let skill_tool = self.ensure_skill_tool();
            all_custom_tools.push(RegisteredTool {
                definition: create_skill_tool_definition(skill_tool),
                source_info: create_synthetic_source_info(
                    &format!("{BUILTIN_PATH_PREFIX}{SKILL_TOOL_NAME}"),
                    kiana_core::source_info::SyntheticSourceInfoOptions {
                        source: "builtin".to_string(),
                        ..Default::default()
                    },
                ),
            });
        }

        let mut definition_registry: IndexMap<String, ToolDefinitionEntry> = IndexMap::new();
        for (name, definition) in lock(&self.base_tool_definitions).iter() {
            if self.should_register_tool(name) && !self.is_reserved_tool(&definition.name) {
                // 表的键用模型可见名字（apply_patch 替换 edit 时不能再用键 `edit`），
                // 否则 `tool_exposure` / `is_declarable` 等按名字查找会落空。
                let visible_name = definition.name.clone();
                definition_registry.insert(
                    visible_name.clone(),
                    ToolDefinitionEntry {
                        definition: definition.clone(),
                        source_info: create_synthetic_source_info(
                            &format!("{BUILTIN_PATH_PREFIX}{visible_name}"),
                            kiana_core::source_info::SyntheticSourceInfoOptions {
                                source: "builtin".to_string(),
                                ..Default::default()
                            },
                        ),
                    },
                );
            }
        }
        for tool in &all_custom_tools {
            definition_registry.insert(
                tool.definition.name.clone(),
                ToolDefinitionEntry {
                    definition: tool.definition.clone(),
                    source_info: tool.source_info.clone(),
                },
            );
        }
        let structured_output = self.structured_output_schema.as_ref().map(|schema| {
            let definition = structured_output::create_structured_output_definition(
                schema,
                lock(&self.self_ref).clone(),
            );
            definition_registry.insert(
                definition.name.clone(),
                ToolDefinitionEntry {
                    definition: definition.clone(),
                    source_info: create_synthetic_source_info(
                        &format!("{BUILTIN_PATH_PREFIX}{STRUCTURED_OUTPUT_TOOL_NAME}"),
                        kiana_core::source_info::SyntheticSourceInfoOptions {
                            source: "builtin".to_string(),
                            ..Default::default()
                        },
                    ),
                },
            );
            definition
        });
        *lock(&self.tool_definitions) = definition_registry.clone();
        *lock(&self.tool_prompt_snippets) = definition_registry
            .values()
            .filter(|entry| !self.is_host_only_tool(&entry.definition.name))
            .filter_map(|entry| {
                // 会话会持久化系统提示和工具声明。schema 只在发送模型请求时加入。
                if self.is_reserved_tool(&entry.definition.name) {
                    return Some((
                        entry.definition.name.clone(),
                        STRUCTURED_OUTPUT_PROMPT_SNIPPET.to_string(),
                    ));
                }
                Self::normalize_prompt_snippet(entry.definition.prompt_snippet.as_ref())
                    .map(|snippet| (entry.definition.name.clone(), snippet))
            })
            .collect();
        *lock(&self.tool_prompt_guidelines) = definition_registry
            .values()
            .filter(|entry| !self.is_host_only_tool(&entry.definition.name))
            .filter_map(|entry| {
                let guidelines =
                    Self::normalize_prompt_guidelines(entry.definition.prompt_guidelines.as_ref());
                (!guidelines.is_empty()).then(|| (entry.definition.name.clone(), guidelines))
            })
            .collect();

        let Some(runner) = self.runner() else {
            return;
        };
        // 重建注册表时读取 shell 输出上限，转换溢出时使用工具的默认预算。
        let shell_max_output_chars = self
            .settings_manager
            .get_shell_settings()
            .max_output_chars
            .try_into()
            .ok();
        let budget = self.artifact_store().map(|store| OutputBudgetOptions {
            store,
            shell_max_output_chars,
        });
        let apply_output_budget = |tool: AgentTool| match &budget {
            Some(budget) => wrap_agent_tool_with_output_budget(tool, budget.clone()),
            None => tool,
        };
        // 必须在 `wrap_registered_tools` 之后套：扩展包装负责工具上下文与注册，
        // 输出预算层是执行后的纯文本适配器，重复套会重复落盘。
        all_custom_tools.retain(|tool| self.is_allowed_tool(&tool.definition.name));
        let wrapped_extension_tools: Vec<AgentTool> =
            wrap_registered_tools(&all_custom_tools, &runner)
                .into_iter()
                .map(bridge_custom_tool_execute)
                .map(apply_output_budget)
                .collect();
        let builtin_registered: Vec<RegisteredTool> = lock(&self.base_tool_definitions)
            .iter()
            .filter(|(name, definition)| {
                self.is_allowed_tool(name) && !self.is_reserved_tool(&definition.name)
            })
            .map(|(_, definition)| RegisteredTool {
                definition: definition.clone(),
                source_info: create_synthetic_source_info(
                    &format!("{BUILTIN_PATH_PREFIX}{}", definition.name),
                    kiana_core::source_info::SyntheticSourceInfoOptions {
                        source: "builtin".to_string(),
                        ..Default::default()
                    },
                ),
            })
            .collect();
        let mut wrapped_builtin_tools: Vec<AgentTool> =
            wrap_registered_tools(&builtin_registered, &runner)
                .into_iter()
                .map(apply_output_budget)
                .collect();
        // `bash background=true`：工具层不依赖会话，由这里注入后台任务能力。continuity
        // 关闭时仍包装，让 `background=true` 得到明确错误而不是静默前台执行。
        let background_manager = self
            .continuity
            .as_ref()
            .and_then(|continuity| continuity.background_manager())
            .cloned();
        let parent_session_id = self.session_id();
        for tool in &mut wrapped_builtin_tools {
            if tool.name == "bash" {
                let wrapped = crate::background::wrap_bash_background(
                    tool.clone(),
                    background_manager.clone(),
                    parent_session_id.clone(),
                );
                *tool = wrapped;
            }
        }
        let mut custom_names: HashSet<String> = wrapped_extension_tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        // SEC-01-05：宿主 override 的工具实现不是内建能力，必须同样按非内建分类；
        // 否则模型可以借同名 `read`/`bash` 继承内建特权。
        if let Some(overrides) = &self.base_tools_override {
            custom_names.extend(overrides.keys().cloned());
        }
        *lock(&self.custom_tool_names) = custom_names;
        let mut registry: IndexMap<String, AgentTool> = wrapped_builtin_tools
            .into_iter()
            .map(|tool| (tool.name.clone(), tool))
            .collect();
        for tool in &wrapped_extension_tools {
            registry.insert(tool.name.clone(), tool.clone());
        }
        if let Some(mut definition) = structured_output
            && self.is_allowed_tool(&definition.name)
        {
            definition.description = STRUCTURED_OUTPUT_DESCRIPTION.to_string();
            let tool = kiana_tools::definition::wrap_tool_definition(definition, None);
            registry.insert(tool.name.clone(), tool);
        }
        *lock(&self.tool_registry) = registry;

        let had_active_tool_names = active_tool_names.is_some();
        let mut next_active_tool_names: Vec<String> = active_tool_names
            .unwrap_or_else(|| previous_active_tool_names.clone())
            .into_iter()
            .map(|name| self.canonical_tool_name(&name))
            .filter(|name| self.is_allowed_tool(name))
            .collect();
        if let Some(allowed) = &self.allowed_tools {
            let names: Vec<String> = lock(&self.tool_registry).keys().cloned().collect();
            for name in names {
                if allowed(&name) && self.is_declarable(&name) {
                    next_active_tool_names.push(name);
                }
            }
        } else if include_all_extension_tools {
            for tool in &wrapped_extension_tools {
                if self.is_activated_on_registration(&tool.name) {
                    next_active_tool_names.push(tool.name.clone());
                }
            }
        } else if !had_active_tool_names {
            let names: Vec<String> = lock(&self.tool_registry).keys().cloned().collect();
            for name in names {
                if !previous_activated_on_registration.contains(&name)
                    && self.is_activated_on_registration(&name)
                {
                    next_active_tool_names.push(name);
                }
            }
        }
        next_active_tool_names.extend(
            lock(&self.pending_tool_names)
                .iter()
                .map(|name| self.canonical_tool_name(name)),
        );
        let mut seen = HashSet::new();
        next_active_tool_names.retain(|name| seen.insert(name.clone()));
        self.set_active_tools(&next_active_tool_names);
    }

    fn should_register_tool(&self, name: &str) -> bool {
        !self.is_reserved_tool(name) && (self.is_allowed_tool(name) || self.is_host_only_tool(name))
    }

    /// `prepareNextTurn` 钩子：turn 之间先做阈值压缩检查，再跑前一层 prepare 钩子，
    /// 然后按当前激活工具重建 run 级系统提示选项并生成增量 system 消息（追加到
    /// `messages` 返回，供 agent-core 插入下一轮上下文）。
    pub(super) async fn prepare_next_turn(
        &self,
        turn: PrepareNextTurnContext,
        signal: Option<CancellationToken>,
        previous: Option<kiana_agent_core::agent::AgentPrepareNextTurnWithContextFn>,
    ) -> Option<AgentLoopTurnUpdate> {
        let context = self
            .compact_before_next_assistant_response(turn.context)
            .await;
        let previous_snapshot = match &previous {
            Some(previous) => {
                previous(
                    PrepareNextTurnContext {
                        context: context.clone(),
                        ..turn
                    },
                    signal,
                )
                .await
            }
            None => None,
        };
        let next_context = previous_snapshot
            .as_ref()
            .and_then(|update| update.context.clone())
            .unwrap_or(context);
        let run_options = lock(&self.run_system_prompt_options)
            .clone()
            .or_else(|| lock(&self.base_system_prompt_options).clone());
        let Some(run_options) = run_options else {
            return previous_snapshot;
        };
        let options = self.normalize_build_options(&run_options, self.get_active_tool_names());
        let update_message = self.prepare_prompt_and_tool_loadout(&options, &next_context.messages);
        *lock(&self.run_system_prompt_options) = Some(options);
        let state = self.agent.state();
        Some(AgentLoopTurnUpdate {
            context: Some(AgentContext {
                messages: next_context.messages,
                tools: Some(state.tools),
            }),
            messages: match update_message {
                Some(message) => {
                    let mut messages = previous_snapshot
                        .as_ref()
                        .and_then(|update| update.messages.clone())
                        .unwrap_or_default();
                    messages.push(AgentMessage::Standard(Message::System(message)));
                    Some(messages)
                }
                None => previous_snapshot
                    .as_ref()
                    .and_then(|update| update.messages.clone()),
            },
            model: state.model,
            thinking_level: Some(state.thinking_level),
        })
    }

    /// `transformContext` 投影一：把 `hidden_declarations`（loadout hook 标记为隐藏的工具）
    /// 从 system 消息的 `tools_added`/`tools_removed` 里剔除，列表变空时键整体移除。
    pub(super) async fn transform_hidden_declarations(
        &self,
        messages: Vec<AgentMessage>,
        signal: Option<CancellationToken>,
        previous: Option<kiana_agent_core::types::TransformContextFn>,
    ) -> Vec<AgentMessage> {
        let transformed = match &previous {
            Some(previous) => previous(messages, signal).await,
            None => messages,
        };
        let hidden = lock(&self.hidden_declarations).clone();
        let host_only = lock(&self.host_only_tool_names).clone();
        let structured_output_description = self
            .structured_output_schema
            .as_ref()
            .map(structured_output::structured_output_description);
        if hidden.is_empty() && host_only.is_empty() && structured_output_description.is_none() {
            return transformed;
        }
        let visible = |name: &str| {
            !hidden.contains(name) && !host_only.contains(name) && !self.is_host_only_tool(name)
        };
        transformed
            .into_iter()
            .map(|message| match message {
                AgentMessage::Standard(Message::System(mut system))
                    if system.tools_added.is_some() || system.tools_removed.is_some() =>
                {
                    if let Some(added) = system.tools_added.as_mut() {
                        added.retain(|tool| visible(&tool.name));
                        if let Some(description) = &structured_output_description {
                            for tool in added
                                .iter_mut()
                                .filter(|tool| self.is_reserved_tool(&tool.name))
                            {
                                tool.description.clone_from(description);
                            }
                        }
                    }
                    if let Some(removed) = system.tools_removed.as_mut() {
                        removed.retain(|tool| visible(&tool.name));
                    }
                    if system.tools_added.as_ref().is_some_and(Vec::is_empty) {
                        system.tools_added = None;
                    }
                    if system.tools_removed.as_ref().is_some_and(Vec::is_empty) {
                        system.tools_removed = None;
                    }
                    AgentMessage::Standard(Message::System(system))
                }
                other => other,
            })
            .collect()
    }

    /// `transformContext` 投影二（在隐藏声明投影之后安装）：run 选项带 `force_system_prompt`
    /// 时，把强制提示作为首条 system 消息（沿用现有 system 的 `tools_added`/时间戳），
    /// 其余 system 消息全部丢弃。
    pub(super) async fn transform_forced_prompt(
        &self,
        messages: Vec<AgentMessage>,
        signal: Option<CancellationToken>,
        previous: Option<kiana_agent_core::types::TransformContextFn>,
    ) -> Vec<AgentMessage> {
        let transformed = match &previous {
            Some(previous) => previous(messages, signal).await,
            None => messages,
        };
        let forced = lock(&self.run_system_prompt_options)
            .as_ref()
            .and_then(|options| options.force_system_prompt.clone());
        let Some(forced) = forced else {
            let llm = (self.agent.convert_to_llm())(transformed.clone());
            self.mint_main_attestation(&llm);
            return transformed;
        };
        let llm: Vec<Message> = convert_to_llm(&transformed);
        let current = get_current_system_message(&llm);
        let head = SystemMessage {
            role: SystemRole::System,
            content: SystemContent::Text(forced),
            sections: None,
            tools_added: current
                .as_ref()
                .and_then(|current| current.tools_added.clone()),
            tools_removed: None,
            timestamp: current
                .as_ref()
                .map(|current| current.timestamp)
                .unwrap_or_else(now_ms),
        };
        let mut result = vec![AgentMessage::Standard(Message::System(head))];
        result.extend(
            transformed
                .into_iter()
                .filter(|message| message.role() != "system"),
        );
        let llm = (self.agent.convert_to_llm())(result.clone());
        self.mint_main_attestation(&llm);
        result
    }

    pub(super) fn set_session_name_inner(&self, name: &str) {
        if let Err(error) = self.with_session_mut(|manager| manager.append_session_info(name)) {
            self.record_persistence_error(error);
            return;
        }
        let event = AgentSessionEvent::SessionInfoChanged {
            name: self.session_name(),
        };
        self.emit(event.clone());
        if let AgentSessionEvent::SessionInfoChanged { name } = event
            && let Some(runner) = self.runner()
        {
            spawn_local_event(
                runner,
                ExtensionEvent::Session(SessionEvent::InfoChanged(SessionInfoChangedEvent {
                    event_type: SessionInfoChangedEventType::SessionInfoChanged,
                    name,
                })),
            );
        }
    }

    pub(super) fn refresh_current_model_from_registry(&self) {
        let Some(current) = self.current_model() else {
            return;
        };
        let refreshed = self.model_runtime.get_model(&current.provider, &current.id);
        if let Some(refreshed) = refreshed
            && refreshed != current
        {
            self.agent.set_model(refreshed);
        }
    }
}
