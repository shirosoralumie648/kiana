//! 实现 Core 的工具注册、暴露状态、提示词转换与相关更新。
//! 会话与扩展宿主用这些方法读取工具列表和准备下一轮运行。

use kiana_resources::system_prompt::OutputLanguage;

use super::*;

mod environment_prompt;
mod prompt;
mod prompt_note;
pub(super) mod prompt_snapshot;

impl Core {
    pub(super) fn tool_output_budget_options(&self) -> Option<OutputBudgetOptions> {
        let store = self.artifact_store()?;
        let shell_max_output_chars = self
            .settings_manager
            .get_shell_settings()
            .max_output_chars
            .try_into()
            .ok();
        Some(OutputBudgetOptions {
            store,
            shell_max_output_chars,
        })
    }

    pub(super) fn output_language(&self) -> String {
        output_language_from(
            self.output_language_override.clone(),
            &self.settings_manager.resolved(),
        )
        .unwrap_or_else(|| "auto".into())
    }

    pub(super) fn update_output_language_section(&self, sections: &mut IndexMap<String, String>) {
        sections.insert(
            "output_language".into(),
            OutputLanguage::from(self.output_language().as_str()).system_rule(),
        );
    }

    pub(super) fn update_dynamic_prompt_sections(&self, sections: &mut IndexMap<String, String>) {
        self.update_output_language_section(sections);
        self.update_project_environment_section(sections);
        if let Some(index) = self
            .active_memory()
            .and_then(|memory| memory.system_prompt_index())
        {
            sections.insert("memory".into(), index);
        } else {
            sections.shift_remove("memory");
        }
        self.update_environment_section(sections);
        if self
            .settings_manager
            .get_git_settings()
            .status_context
            .enabled
            && let Some(snapshot) = lock(&self.git_status_snapshot).clone()
            && !snapshot.trim().is_empty()
        {
            sections.shift_insert(0, "git_status".to_string(), snapshot);
        } else {
            sections.shift_remove("git_status");
        }
    }

    pub(super) fn update_environment_section(&self, sections: &mut IndexMap<String, String>) {
        sections.insert(
            "environment".into(),
            environment_prompt::environment_prompt_section(self),
        );
    }

    pub(super) fn update_project_environment_section(
        &self,
        sections: &mut IndexMap<String, String>,
    ) {
        let trusted = self.settings_manager.is_project_trusted();
        let text = if trusted {
            let workspace = std::path::PathBuf::from(self.workspace_execution_cwd());
            let cwd = self.bash_cwd_for_spawn();
            kiana_core::project_environment::ProjectEnvironment::resolve(&workspace, &cwd, true)
                .prompt_section()
        } else {
            None
        };
        match text {
            Some(text) => {
                sections.insert("project_environment".into(), text);
            }
            None => {
                sections.shift_remove("project_environment");
            }
        }
    }

    pub(super) fn prompt_hidden_tools(&self) -> Vec<String> {
        let mut hidden = lock(&self.hidden_declarations).clone();
        hidden.extend(lock(&self.host_only_tool_names).iter().cloned());
        hidden.extend(
            lock(&self.tool_definitions)
                .iter()
                .filter(|(_, entry)| entry.definition.exposure == Some(ToolExposure::Hidden))
                .map(|(name, _)| name.clone()),
        );
        hidden.into_iter().collect()
    }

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
            .filter(|(name, _)| !self.is_host_only_tool(name) && self.visible_in_tool_catalog(name))
            .map(|(name, mut entry)| {
                self.apply_dynamic_tool_definition(&mut entry.definition);
                ToolInfo {
                    exposure: self.tool_exposure(&name),
                    name: entry.definition.name.clone(),
                    description: entry.definition.description.clone(),
                    parameters: entry.definition.parameters.clone(),
                    prompt_guidelines: entry.definition.prompt_guidelines.clone(),
                    reaches_tools: entry.definition.reaches_tools.clone(),
                    namespace: entry.definition.namespace.clone(),
                    annotations: entry.definition.annotations.clone(),
                    source_info: entry.source_info.clone(),
                }
            })
            .collect()
    }

    pub(super) fn get_tool_output_schema(&self, name: &str) -> Option<kiana_ai::types::JsonValue> {
        self.flush_pending_tool_refresh();
        if self.is_host_only_tool(name)
            || !self.visible_in_tool_catalog(name)
            || self.tool_exposure(name) == ToolExposure::Hidden
        {
            return None;
        }
        lock(&self.tool_definitions)
            .get(name)
            .and_then(|entry| entry.definition.output_schema.clone())
    }

    /// `_rebuildSystemPrompt` 的 Core 版本（技能/上下文来自命令快照）。
    pub(super) fn system_prompt_inner(&self) -> String {
        let options = lock(&self.run_system_prompt_options)
            .clone()
            .or_else(|| lock(&self.base_system_prompt_options).clone());
        match options {
            Some(options) => self.forced_system_prompt(&options).unwrap_or_else(|| {
                self.compile_main_system_prompt(&options)
                    .map(|prompt| prompt.content)
                    .unwrap_or_default()
            }),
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
        self.append_sdk_tools(&mut all_custom_tools);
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
                definition: self.scoped_skill_tool(skill_tool),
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
                    ToolDefinitionEntry::new(
                        definition.clone(),
                        create_synthetic_source_info(
                            &format!("{BUILTIN_PATH_PREFIX}{visible_name}"),
                            kiana_core::source_info::SyntheticSourceInfoOptions {
                                source: "builtin".to_string(),
                                ..Default::default()
                            },
                        ),
                        self.builtin_plan_tool_identity_for(&visible_name),
                    ),
                );
            }
        }
        for tool in &all_custom_tools {
            definition_registry.insert(
                tool.definition.name.clone(),
                ToolDefinitionEntry::new(tool.definition.clone(), tool.source_info.clone(), None),
            );
        }
        let structured_output = self.structured_output_schema.as_ref().map(|schema| {
            let definition = structured_output::create_structured_output_definition(
                schema,
                lock(&self.self_ref).clone(),
            );
            definition_registry.insert(
                definition.name.clone(),
                ToolDefinitionEntry::new(
                    definition.clone(),
                    create_synthetic_source_info(
                        &format!("{BUILTIN_PATH_PREFIX}{STRUCTURED_OUTPUT_TOOL_NAME}"),
                        kiana_core::source_info::SyntheticSourceInfoOptions {
                            source: "builtin".to_string(),
                            ..Default::default()
                        },
                    ),
                    None,
                ),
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
        let apply_output_budget = self.output_budget_wrapper();
        // 必须在 `wrap_registered_tools` 之后套：扩展包装负责工具上下文与注册，
        // 输出预算层是执行后的纯文本适配器，重复套会重复落盘。
        all_custom_tools.retain(|tool| self.is_allowed_tool(&tool.definition.name));
        // 只有确认来自内置扩展工厂（`builtin:<name>`）且最终生效的工具才保留内置来源。
        // SDK/扩展/override 可以注册同名工具；同名后注册者覆盖前一个，因此按最终生效的
        // 定义判断，不能只看名字。
        let bundled_extension_tools = self.verified_bundled_extension_tools(&all_custom_tools);
        let wrapped_extension_tools: Vec<AgentTool> =
            wrap_registered_tools(&all_custom_tools, &runner)
                .into_iter()
                .map(bridge_custom_tool_execute)
                .map(|tool| apply_output_budget(tool, false))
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
                .map(|tool| {
                    let builtin = !self
                        .base_tools_override
                        .as_ref()
                        .is_some_and(|o| o.contains_key(&tool.name));
                    apply_output_budget(tool, builtin)
                })
                .collect();
        // `bash background=true`：工具层不依赖会话，由这里注入后台任务能力。continuity
        // 关闭时仍包装，让 `background=true` 得到明确错误而不是静默前台执行。
        let background_manager = self
            .continuity
            .as_ref()
            .and_then(|continuity| continuity.background_manager())
            .cloned();
        let parent_session_id = self.session_id();
        let scope_core = Arc::clone(&self.self_ref);
        let scope_provider: crate::background::tool::BackgroundScopeProvider =
            Arc::new(move || {
                lock(&scope_core)
                    .upgrade()
                    .map(|core| core.active_notification_scope())
                    .unwrap_or((None, None))
            });
        let timeout_policy = kiana_tools::bash::TimeoutPolicy::from_shell_settings(
            &self.settings_manager.get_shell_settings(),
        );
        for tool in &mut wrapped_builtin_tools {
            if tool.name == "bash" {
                let wrapped = crate::background::wrap_bash_background_scoped_with_timeout_policy(
                    tool.clone(),
                    background_manager.clone(),
                    parent_session_id.clone(),
                    Some(Arc::clone(&scope_provider)),
                    timeout_policy,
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
        *lock(&self.bundled_extension_tools) = bundled_extension_tools;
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

    /// 按最终生效的扩展工具定义筛选确认来自内置扩展工厂的工具名，并排除被宿主
    /// `base_tools_override` 覆盖的同名工具。
    fn verified_bundled_extension_tools(
        &self,
        all_custom_tools: &[RegisteredTool],
    ) -> HashSet<String> {
        let mut bundled_by_name: IndexMap<String, bool> = IndexMap::new();
        for tool in all_custom_tools {
            let expected_path = match tool.definition.name.as_str() {
                "internal_docs" => Some("builtin:internal-docs"),
                "git_diff" | "git_status" => Some("builtin:git-tools"),
                _ => None,
            };
            let verified = expected_path.is_some_and(|expected| {
                tool.source_info.source == "builtin" && tool.source_info.path == expected
            });
            bundled_by_name.insert(tool.definition.name.clone(), verified);
        }
        let mut bundled_extension_tools: HashSet<String> = bundled_by_name
            .into_iter()
            .filter_map(|(name, verified)| verified.then_some(name))
            .collect();
        if let Some(overrides) = &self.base_tools_override {
            for name in overrides.keys() {
                bundled_extension_tools.remove(name);
            }
        }
        bundled_extension_tools
    }

    /// 返回子代理继承的工具分类快照：扩展/SDK 工具名与确认来自内置扩展的工具名。
    pub(super) fn subagent_tool_names(&self) -> (Vec<String>, Vec<String>) {
        let custom_tools: Vec<String> = lock(&self.custom_tool_names).iter().cloned().collect();
        let bundled_extension_tools: Vec<String> = lock(&self.bundled_extension_tools)
            .iter()
            .cloned()
            .collect();
        (custom_tools, bundled_extension_tools)
    }

    pub(super) fn should_register_tool(&self, name: &str) -> bool {
        !self.is_reserved_tool(name) && (self.is_allowed_tool(name) || self.is_host_only_tool(name))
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
