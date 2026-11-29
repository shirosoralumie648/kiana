//! 维护会话工具表、ToolLoadout、记忆工具及 system prompt。
//! 会话配置和请求准备使用这些方法构建工具和提示词。

use super::plan_tools::plan_prompt;
use super::*;

impl Core {
    // -- 工具注册表 ---------------------------------------------------------

    pub(super) fn get_active_tool_names(&self) -> Vec<String> {
        self.flush_pending_tool_refresh();
        self.agent
            .tools()
            .into_iter()
            .map(|tool| tool.name)
            .collect()
    }

    /// `edit` 槽当前实际的模型可见工具名（`edit` 或 `apply_patch`）。
    fn edit_tool_name(&self) -> String {
        lock(&self.edit_tool_name).clone()
    }

    /// 把配置/系统提示里的 `edit` 映射到当前实际的工具名。
    pub(super) fn canonical_tool_name(&self, name: &str) -> String {
        let edit_name = self.edit_tool_name();
        if edit_name != "edit" && name == "edit" {
            edit_name
        } else {
            name.to_string()
        }
    }

    /// 允许/排除列表里的等价名字。
    ///
    /// 配置可以用 `edit`（内建槽位）或路由后的 `apply_patch` 指代同一个编辑工具；
    /// 两个方向都要接受，否则 `--tools apply_patch` 或 `--tools edit` 会把工具过滤掉。
    fn allowlist_alias(&self, name: &str) -> Option<String> {
        let edit_name = self.edit_tool_name();
        if edit_name == "edit" {
            return None;
        }
        if name == "edit" {
            Some(edit_name)
        } else if name == kiana_tools::index::APPLY_PATCH_TOOL_NAME {
            Some("edit".to_string())
        } else {
            None
        }
    }

    pub(super) fn is_host_only_tool(&self, name: &str) -> bool {
        let alias = self.allowlist_alias(name);
        let names = lock(&self.host_only_tool_names);
        names.contains(name) || alias.as_ref().is_some_and(|alias| names.contains(alias))
    }

    pub(super) fn is_reserved_tool(&self, name: &str) -> bool {
        name == STRUCTURED_OUTPUT_TOOL_NAME && self.structured_output_schema.is_some()
    }

    pub(super) fn is_allowed_tool(&self, name: &str) -> bool {
        if self.is_host_only_tool(name) {
            return false;
        }
        if self.is_reserved_tool(name) {
            return true;
        }
        let alias = self.allowlist_alias(name);
        if let Some(excluded) = &self.excluded_tools
            && (excluded(name) || alias.as_deref().is_some_and(|alias| excluded(alias)))
        {
            return false;
        }
        match &self.allowed_tools {
            None => true,
            Some(allowed) => {
                allowed(name)
                    || alias.as_deref().is_some_and(|alias| allowed(alias))
                    || (!self.allowlist_filters_mcp && is_mcp_tool_name(name))
            }
        }
    }

    fn is_activatable(&self, name: &str) -> bool {
        match &self.allowed_tools {
            None => true,
            Some(allowed) => {
                allowed(name)
                    || !is_mcp_tool_name(name)
                    || (self.tool_exposure(name) != ToolExposure::Direct
                        && lock(&self.tool_registry).contains_key("tool_search"))
            }
        }
    }

    pub(super) fn tool_exposure(&self, name: &str) -> ToolExposure {
        lock(&self.tool_definitions)
            .get(name)
            .and_then(|entry| entry.definition.exposure)
            .unwrap_or(ToolExposure::Direct)
    }

    fn get_callable_tools_for(&self, active: &HashSet<String>) -> Vec<AgentTool> {
        lock(&self.tool_registry)
            .values()
            .filter(|tool| match self.tool_exposure(&tool.name) {
                ToolExposure::Codemode | ToolExposure::Deferred => true,
                ToolExposure::Direct => active.contains(&tool.name),
                _ => false,
            })
            .cloned()
            .collect()
    }

    pub(super) fn get_callable_tools(&self) -> Vec<AgentTool> {
        self.flush_pending_tool_refresh();
        let active: HashSet<String> = self.get_active_tool_names().into_iter().collect();
        self.get_callable_tools_for(&active)
    }

    pub(super) fn is_declarable(&self, name: &str) -> bool {
        matches!(
            self.tool_exposure(name),
            ToolExposure::Direct | ToolExposure::ModelOnly
        )
    }

    pub(super) fn is_activated_on_registration(&self, name: &str) -> bool {
        self.is_declarable(name)
            && lock(&self.tool_definitions)
                .get(name)
                .and_then(|entry| entry.definition.default_active)
                .unwrap_or(true)
    }

    pub(super) fn normalize_prompt_snippet(text: Option<&String>) -> Option<String> {
        let text = text?;
        if text.is_empty() {
            return None;
        }
        static LINE_BREAKS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        static WHITESPACE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let line_breaks =
            LINE_BREAKS.get_or_init(|| regex::Regex::new(r"[\r\n]+").expect("valid regex"));
        // TS 用 JS 的 `/\s+/g`：该字符类**包含** U+FEFF 而**不包含** U+0085（NEL）；
        // Rust regex 的 Unicode `\s` 是 White_Space 属性，两者恰好相反，因此显式列出
        // ECMAScript 的 WhiteSpace + LineTerminator 集合。
        let whitespace = WHITESPACE.get_or_init(|| {
            regex::Regex::new(
                r"[\t\n\x{000B}\x{000C}\r \x{00A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}]+",
            )
            .expect("valid regex")
        });
        let one_line = line_breaks.replace_all(text, " ");
        let one_line = whitespace.replace_all(&one_line, " ");
        let one_line = js_trim(&one_line).to_string();
        (!one_line.is_empty()).then_some(one_line)
    }

    pub(super) fn normalize_prompt_guidelines(guidelines: Option<&Vec<String>>) -> Vec<String> {
        let Some(guidelines) = guidelines else {
            return Vec::new();
        };
        let mut unique = HashSet::new();
        let mut result = Vec::new();
        for guideline in guidelines {
            let normalized = js_trim(guideline).to_string();
            if !normalized.is_empty() && unique.insert(normalized.clone()) {
                result.push(normalized);
            }
        }
        result
    }

    /// `_applyToolLoadout`：按激活名单从注册表取工具（过滤 Hidden 与不可激活项），
    /// 对声明了 `prepare_loadout` 的工具派发 loadout hook —— hook 可以改描述或把声明
    /// 标记为隐藏（panic 按扩展错误上报，不中断其它 hook）；隐藏集写入
    /// `hidden_declarations`，最终把声明的工具写回 `agent.set_tools`。
    fn apply_tool_loadout(&self, tool_names: &[String]) -> Vec<AgentTool> {
        let mut seen = HashSet::new();
        let mut tools: Vec<AgentTool> = Vec::new();
        let reserved = self
            .is_reserved_tool(STRUCTURED_OUTPUT_TOOL_NAME)
            .then(|| STRUCTURED_OUTPUT_TOOL_NAME.to_string());
        for name in tool_names.iter().chain(reserved.iter()) {
            // 调用方可能仍传配置里的 `edit`；注册表键是当前实际名字。
            let name = self.canonical_tool_name(name);
            if !seen.insert(name.clone()) {
                continue;
            }
            let tool = lock(&self.tool_registry).get(&name).cloned();
            if let Some(tool) = tool
                && !self.is_host_only_tool(&name)
                && self.tool_exposure(&name) != ToolExposure::Hidden
                && self.is_activatable(&name)
            {
                tools.push(tool);
            }
        }
        let hooks: Vec<ToolDefinitionEntry> = tools
            .iter()
            .filter_map(|tool| {
                lock(&self.tool_definitions)
                    .get(&tool.name)
                    .filter(|entry| entry.definition.prepare_loadout.is_some())
                    .cloned()
            })
            .collect();
        let mut hidden: HashSet<String> = HashSet::new();
        let mut declared = tools.clone();
        if !hooks.is_empty() {
            let callable =
                self.get_callable_tools_for(&tools.iter().map(|tool| tool.name.clone()).collect());
            let registered: Vec<AgentTool> = lock(&self.tool_registry).values().cloned().collect();
            // TS 的 `getNamespace`/`getPromptGuidelines` 读 live 表；loadout 只在本次
            // prepareLoadout 派发期间存活，快照与 live 读取等价，且避免为返回引用而泄漏。
            let namespaces: HashMap<String, kiana_ext_api::tool_types::ToolNamespace> =
                lock(&self.tool_definitions)
                    .iter()
                    .filter_map(|(name, entry)| {
                        entry
                            .definition
                            .namespace
                            .clone()
                            .map(|namespace| (name.clone(), namespace))
                    })
                    .collect();
            let prompt_guidelines: HashMap<String, Vec<String>> =
                lock(&self.tool_prompt_guidelines)
                    .clone()
                    .into_iter()
                    .collect();
            let loadout = SessionToolLoadout {
                declared: tools.clone(),
                callable,
                registered,
                namespaces,
                prompt_guidelines,
                core: self,
            };
            let mut descriptions: IndexMap<String, String> = IndexMap::new();
            for entry in &hooks {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    entry
                        .definition
                        .prepare_loadout
                        .as_ref()
                        .and_then(|hook| hook(&loadout))
                }));
                match result {
                    Ok(Some(changes)) => {
                        if let Some(descriptions_changes) = &changes.descriptions {
                            for (name, description) in descriptions_changes {
                                descriptions.insert(name.clone(), description.clone());
                            }
                        }
                        if let Some(hidden_declarations) = &changes.hidden_declarations {
                            hidden.extend(hidden_declarations.iter().cloned());
                        }
                    }
                    Ok(None) => {}
                    Err(payload) => {
                        let message = payload
                            .downcast_ref::<String>()
                            .cloned()
                            .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                            .unwrap_or_default();
                        if let Some(runner) = self.runner() {
                            runner.emit_error(ExtensionError {
                                extension_path: entry.source_info.path.clone(),
                                event: "prepare_loadout".to_string(),
                                error: message,
                                stack: None,
                            });
                        }
                    }
                }
            }
            declared = tools
                .iter()
                .map(|tool| match descriptions.get(&tool.name) {
                    Some(description) => {
                        let mut tool = tool.clone();
                        tool.description = description.clone();
                        tool
                    }
                    None => tool.clone(),
                })
                .collect();
        }
        *lock(&self.hidden_declarations) = hidden;
        self.agent.set_tools(declared.clone());
        declared
    }

    pub(super) fn set_active_tools(&self, tool_names: &[String]) {
        let tools = self.apply_tool_loadout(tool_names);
        {
            let mut pending = lock(&self.pending_tool_names);
            for tool in &tools {
                pending.shift_remove(&tool.name);
            }
        }
        let names: Vec<String> = tools.iter().map(|tool| tool.name.clone()).collect();
        let _ = self.rebuild_system_prompt(&names);
    }

    pub(super) fn set_active_tools_by_name(&self, tool_names: &[String]) {
        let previous = self.get_active_tool_names();
        self.set_active_tools(tool_names);
        let active: HashSet<String> = self.get_active_tool_names().into_iter().collect();
        if previous.iter().any(|name| !active.contains(name)) {
            lock(&self.pending_tool_names).clear();
        }
    }

    /// 第 10 周：把当前模型接进记忆 side query，并在 `auto_extract=true` 时启动后台抽取。
    ///
    /// 必须在 `Arc<Core>` 建立后调用（模型 getter 通过 `Weak<Core>` 读取会话当前模型）。
    pub(super) fn initialize_memory_runtime(self: &Arc<Self>) {
        let Some(memory) = self.memory.clone() else {
            return;
        };
        let weak = Arc::downgrade(self);
        let model: Arc<dyn Fn() -> Option<kiana_ai::types::Model> + Send + Sync> =
            Arc::new(move || weak.upgrade().map(|core| core.agent.model()));
        let bridge: Arc<dyn MemoryModelBridge> =
            Arc::new(ProviderMemoryModel::new(self.model_runtime.clone(), model));
        memory.set_model_bridge(bridge);
        let current_session_id = lock(&self.session_manager).get_session_id().to_string();
        memory.spawn_background_extraction(Some(current_session_id));
    }

    /// 第 11 周：清理上次进程崩溃遗留的隔离工作区 ownership 记录。
    ///
    /// 扫描默认目录（`<cwd>/.kiana/subagents`）、本会话见过的自定义
    /// `IsolationOptions.state_dir`，以及调用方从 Work 账本/子会话 header 推导出的
    /// 目录；损坏记录会被隔离，清理失败（目录仍被占用/权限不足）的记录保留给下一次
    /// 启动重试。
    pub(super) fn sweep_subagent_workspaces(
        &self,
        keep_pids: &[u32],
        extra_state_dirs: &[std::path::PathBuf],
    ) {
        let mut state_dirs = std::collections::BTreeSet::new();
        state_dirs.insert(
            std::path::Path::new(&self.cwd)
                .join(".kiana")
                .join("subagents"),
        );
        state_dirs.extend(lock(&self.isolation_state_dirs).iter().cloned());
        state_dirs.extend(extra_state_dirs.iter().cloned());
        for state_dir in state_dirs {
            let _ = crate::subagent::sweep_ownership_records_with_keep(state_dir, keep_pids);
        }
    }

    /// 记录一个准备子代理时使用的隔离状态目录。
    pub(super) fn register_isolation_state_dir(&self, state_dir: Option<&std::path::Path>) {
        let Some(state_dir) = state_dir else {
            return;
        };
        lock(&self.isolation_state_dirs).insert(state_dir.to_path_buf());
    }

    /// 刷新 load-time 记忆快照，返回快照是否变化。
    ///
    /// 由压缩成功或显式刷新触发。快照变化时同时重建 base/run options，下一次
    /// `prepareNextTurn` 的 `diff_system_prompt_sections` 会把新的 `memory` section 推给模型。
    pub(super) fn refresh_memory_after_compaction(&self) -> bool {
        let Some(memory) = &self.memory else {
            return false;
        };
        if let Ok(change) = memory.after_compaction()
            && change.changed
        {
            // 压缩后允许重新召回（已注入集合只对旧上下文有效）。
            memory.reset_recall();
            let names = self.get_active_tool_names();
            if let Some(options) = self.rebuild_system_prompt(&names) {
                *lock(&self.run_system_prompt_options) = Some(options);
            }
            return true;
        }
        false
    }

    /// `_rebuildSystemPrompt(toolNames)`：需要资源加载器，由 `AgentSession` 注入技能/上下文。
    pub(super) fn rebuild_system_prompt(
        &self,
        tool_names: &[String],
    ) -> Option<NormalizedBuildSystemPromptOptions> {
        self.flush_pending_tool_refresh();
        // TS `_rebuildSystemPrompt` 每次从 live `ResourceLoader` 读取技能/上下文/系统提示。
        self.refresh_command_sources_from_loader();
        let valid: Vec<String> = tool_names
            .iter()
            .filter(|name| lock(&self.tool_registry).contains_key(*name))
            .cloned()
            .collect();
        let mut tool_snippets: IndexMap<String, String> = IndexMap::new();
        for name in lock(&self.tool_registry).keys() {
            if let Some(snippet) = lock(&self.tool_prompt_snippets).get(name) {
                tool_snippets.insert(name.clone(), snippet.clone());
            }
        }
        let (skills, context_files, system_prompt, append_system_prompt) = {
            let sources = lock(&self.commands);
            (
                sources.skills.clone(),
                sources.context_files.clone(),
                sources.system_prompt.clone(),
                if sources.append_system_prompt.is_empty() {
                    String::new()
                } else {
                    sources.append_system_prompt.join("\n\n")
                },
            )
        };
        // 第 5 周：技能索引改为「扩展定义 + 模型窗口 1% 预算 + paths 可见性」。
        // `format_skill_definitions_for_prompt` 为空时回退到默认 `format_skills_for_prompt`
        // （老路径仍应用 8000 字符预算/250 字符上限）。
        let mut sections = IndexMap::new();
        self.update_git_status_section(&mut sections);
        // 有定义时必须走新索引（空字符串表示“全部被 paths/disable-model-invocation
        // 隐藏”），不能回退到旧的 `format_skills_for_prompt` —— 旧格式会忽略 paths。
        let skills = match self.skill_prompt_section(skill_reader_for_tools(&valid)) {
            Some(text) => {
                if !text.trim().is_empty() {
                    sections.insert("skills".to_string(), text);
                }
                Vec::new()
            }
            None => skills,
        };
        // 使用 load-time 记忆快照。压缩成功或显式刷新后，本 section 才能看到会话期间的写入。
        if let Some(memory) = &self.memory
            && let Some(index) = memory.system_prompt_index()
        {
            sections.insert("memory".to_string(), index);
        }
        // 第 12 周：output language 只影响模型回答语言，与 UI locale 无关。
        if let Some(rule) = self
            .output_language
            .as_deref()
            .and_then(kiana_resources::system_prompt::output_language_system_rule)
        {
            sections.insert("output_language".to_string(), rule);
        }
        let mut options = normalize_build_system_prompt_options(&BuildSystemPromptOptions {
            cwd: self.cwd.clone(),
            skills: Some(skills),
            context_files: Some(context_files),
            custom_prompt: system_prompt,
            append_system_prompt: Some(append_system_prompt),
            selected_tools: Some(valid),
            hidden_tools: Some(lock(&self.hidden_declarations).iter().cloned().collect()),
            tool_snippets: Some(tool_snippets),
            tool_guidelines: Some(lock(&self.tool_prompt_guidelines).clone()),
            sections: Some(sections),
            ..Default::default()
        });
        self.update_planning_section(&mut options);
        *lock(&self.base_system_prompt_options) = Some(options.clone());
        Some(options)
    }

    pub(super) fn update_git_status_section(&self, sections: &mut IndexMap<String, String>) {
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

    /// `_preparePromptAndToolLoadout(options, messages)`。
    pub(super) fn prepare_prompt_and_tool_loadout(
        &self,
        options: &NormalizedBuildSystemPromptOptions,
        messages: &[AgentMessage],
    ) -> Option<SystemMessage> {
        let mut options = options.clone();
        options.selected_tools = self
            .apply_tool_loadout(&options.selected_tools)
            .into_iter()
            .map(|tool| tool.name)
            .collect();
        options.hidden_tools = lock(&self.hidden_declarations).iter().cloned().collect();
        self.update_planning_section(&mut options);
        // 每一轮都按当前已触达路径重建技能索引：`paths` 技能在第一次 read 之后的
        // 下一轮系统提示增量里出现。定义/预算本身不变时输出确定，diff 为空。
        // 有定义时总是清空旧格式列表（即使本轮没有任何可见技能），避免回退路径忽略 paths。
        if let Some(text) =
            self.skill_prompt_section(skill_reader_for_tools(&options.selected_tools))
        {
            options.skills = Vec::new();
            if !text.trim().is_empty() {
                options.sections.insert("skills".to_string(), text);
            }
        }
        let llm: Vec<Message> = convert_to_llm(messages);
        let previous = get_current_system_message(&llm)
            .and_then(|message| message.sections)
            .unwrap_or_default();
        let current = build_system_prompt_sections(&BuildSystemPromptOptions {
            custom_prompt: options.custom_prompt.clone(),
            force_system_prompt: options.force_system_prompt.clone(),
            selected_tools: Some(options.selected_tools.clone()),
            hidden_tools: Some(options.hidden_tools.clone()),
            tool_snippets: Some(options.tool_snippets.clone()),
            tool_guidelines: Some(options.tool_guidelines.clone()),
            prompt_guidelines: Some(options.prompt_guidelines.clone()),
            append_system_prompt: Some(options.append_system_prompt.clone()),
            sections: Some(options.sections.clone()),
            cwd: options.cwd.clone(),
            context_files: Some(options.context_files.clone()),
            skills: Some(options.skills.clone()),
        })
        .ok()?;
        let sections = diff_system_prompt_sections(&previous, &current)?;
        Some(SystemMessage {
            role: SystemRole::System,
            content: SystemContent::Text(String::new()),
            sections: Some(sections),
            tools_added: None,
            tools_removed: None,
            timestamp: now_ms(),
        })
    }

    pub(super) fn normalize_build_options(
        &self,
        options: &NormalizedBuildSystemPromptOptions,
        tool_names: Vec<String>,
    ) -> NormalizedBuildSystemPromptOptions {
        let base = lock(&self.base_system_prompt_options).clone();
        let mut tool_snippets = base
            .as_ref()
            .map(|base| base.tool_snippets.clone())
            .unwrap_or_default();
        for (name, snippet) in &options.tool_snippets {
            tool_snippets.insert(name.clone(), snippet.clone());
        }
        let mut tool_guidelines = base
            .as_ref()
            .map(|base| base.tool_guidelines.clone())
            .unwrap_or_default();
        for (name, value) in &options.tool_guidelines {
            tool_guidelines.insert(name.clone(), value.clone());
        }
        let mut options = normalize_build_system_prompt_options(&BuildSystemPromptOptions {
            custom_prompt: options.custom_prompt.clone(),
            force_system_prompt: options.force_system_prompt.clone(),
            selected_tools: Some(tool_names),
            hidden_tools: Some(options.hidden_tools.clone()),
            tool_snippets: Some(tool_snippets),
            tool_guidelines: Some(tool_guidelines),
            prompt_guidelines: Some(options.prompt_guidelines.clone()),
            append_system_prompt: Some(options.append_system_prompt.clone()),
            sections: Some(options.sections.clone()),
            cwd: options.cwd.clone(),
            context_files: Some(options.context_files.clone()),
            skills: Some(options.skills.clone()),
        });
        self.update_planning_section(&mut options);
        options
    }

    fn update_planning_section(&self, options: &mut NormalizedBuildSystemPromptOptions) {
        let settings = self.settings_manager.get_planning_settings();
        plan_prompt::update_section(options, &settings, &lock(&self.plan_state));
    }

    pub(super) fn refresh_base_planning_section(&self, state: &SessionPlanState) {
        let settings = self.settings_manager.get_planning_settings();
        if let Some(options) = lock(&self.base_system_prompt_options).as_mut() {
            plan_prompt::update_section(options, &settings, state);
        }
    }
}

/// `ToolLoadout` 的会话实现。
struct SessionToolLoadout<'a> {
    declared: Vec<AgentTool>,
    callable: Vec<AgentTool>,
    registered: Vec<AgentTool>,
    /// `_toolDefinitions.get(name)?.definition.namespace` 的 loadout 快照。
    namespaces: HashMap<String, kiana_ext_api::tool_types::ToolNamespace>,
    /// `_toolPromptGuidelines` 的 loadout 快照。
    prompt_guidelines: HashMap<String, Vec<String>>,
    core: &'a Core,
}

impl ToolLoadout for SessionToolLoadout<'_> {
    fn declared(&self) -> &[AgentTool] {
        &self.declared
    }
    fn callable(&self) -> &[AgentTool] {
        &self.callable
    }
    fn registered(&self) -> &[AgentTool] {
        &self.registered
    }
    fn get_exposure(&self, name: &str) -> ToolExposure {
        self.core.tool_exposure(name)
    }
    fn get_namespace(&self, name: &str) -> Option<&kiana_ext_api::tool_types::ToolNamespace> {
        self.namespaces.get(name)
    }
    fn get_prompt_guidelines(&self, name: &str) -> &[String] {
        self.prompt_guidelines
            .get(name)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}
