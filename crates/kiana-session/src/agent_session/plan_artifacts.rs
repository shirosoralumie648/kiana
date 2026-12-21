//! 刷新命令和技能定义，处理计划、artifact 与工具结果预算。
//! 会话构造、请求准备和会话门面使用这里的状态和辅助函数。

use super::*;
use kiana_session_core::compaction::pruning::{
    DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS, DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS,
    plan_aggregate_tool_result_budget_hysteresis,
};

impl Core {
    /// TS 的 `this._resourceLoader.get*()` 读取：每次使用都从 live 加载器重新取快照。
    ///
    /// 加载器不在 `Core` 里（不是 `Send`），按 thread-local 注册 id 取回。
    pub(super) fn refresh_command_sources_from_loader(&self) {
        let Some(loader) = self.resource_loader_id.and_then(lookup_loader) else {
            return;
        };
        let prompts = loader.get_prompts().prompts;
        let skills = loader.get_skills().skills;
        let context_files = loader.get_agents_files().agents_files;
        let system_prompt = loader.get_system_prompt();
        let append_system_prompt = loader.get_append_system_prompt();
        self.sync_skill_definitions(&skills, false);
        let mut sources = lock(&self.commands);
        sources.prompts = prompts;
        sources.skills = skills;
        sources.context_files = context_files;
        sources.system_prompt = system_prompt;
        sources.append_system_prompt = append_system_prompt;
    }

    /// 用 loader 的技能快照同步扩展定义。
    ///
    /// `force = false` 时只在技能集合（路径/名字）变化时重新读正文：系统提示每轮重建
    /// 都会调用本函数，不能每轮都做 N 次文件读取。显式 reload/build_runtime 用
    /// `force = true` 保证正文变更也会刷新。
    pub(super) fn sync_skill_definitions(&self, skills: &[Skill], force: bool) {
        let current = lock(&self.skill_definitions);
        if !force && skill_definitions_match(&current, skills) {
            return;
        }
        let definitions = skill_definitions_from_skills(skills);
        drop(current);
        *lock(&self.skill_definitions) = definitions;
    }

    /// 懒构造会话级 `skill` 工具；已存在时用最新定义更新。
    pub(super) fn ensure_skill_tool(&self) -> Arc<SkillTool> {
        let definitions = lock(&self.skill_definitions).clone();
        let ttl = self.skill_activation_ttl();
        let mut guard = lock(&self.skill_tool);
        match guard.as_ref() {
            Some(tool) => {
                tool.update_definitions(definitions);
                tool.set_ttl(ttl);
                Arc::clone(tool)
            }
            None => {
                let tool = Arc::new(SkillTool::new(definitions));
                tool.set_ttl(ttl);
                *guard = Some(Arc::clone(&tool));
                tool
            }
        }
    }

    /// 技能激活 TTL（settings `skills.activationTtlSeconds` / `skills.activationTtl`）。
    ///
    /// 配置为 0/负数/非数字时视为不自动过期（`None`），保持旧行为。
    fn skill_activation_ttl(&self) -> Option<std::time::Duration> {
        let settings = self.settings_manager.get_settings();
        // 顶层键是迁移后的稳定入口（对象形式的 `skills.activationTtlSeconds` 会被
        // `migrate_skills` 搬到这里）；未走迁移的直接 serde 调用仍兼容嵌套对象。
        let top_level = settings
            .raw("skillActivationTtlSeconds")
            .or_else(|| settings.raw("skillActivationTtl"))
            .and_then(|value| value.as_u64());
        let nested = settings.raw("skills").and_then(|raw| {
            raw.get("activationTtlSeconds")
                .or_else(|| raw.get("activationTtl"))
                .and_then(serde_json::Value::as_u64)
        });
        let seconds = top_level.or(nested).filter(|seconds| *seconds > 0)?;
        Some(std::time::Duration::from_secs(seconds))
    }

    /// 读取工具定义的 annotations（MCP 服务器可能在 `tools/list_changed` 后更新）。
    pub(super) fn tool_annotations(&self, tool_name: &str) -> Option<ToolAnnotations> {
        self.flush_pending_tool_refresh();
        lock(&self.tool_definitions)
            .get(tool_name)
            .and_then(|entry| entry.definition.annotations.clone())
    }

    /// 记录一次工具调用会触达的路径（`paths` 技能可见性）。
    pub(super) fn record_touched_paths(&self, request: &PermissionRequest) {
        let mut touched = lock(&self.touched_paths);
        touched.extend(request.paths.iter().cloned());
        touched.extend(request.read_paths.iter().cloned());
    }

    /// 当前 plan 状态；`content` 缺失时按 `path` 读取（读取失败只保留路径）。
    pub(super) fn plan_state_snapshot(&self) -> SessionPlanState {
        let mut state = lock(&self.plan_state).clone();
        if state.content.is_none()
            && let Some(path) = state.path.clone()
        {
            state.content = read_plan_content(&self.cwd, &path);
        }
        state
    }

    /// 供 pruning 使用的配置：默认保护器 + 当前 active plan 路径。
    pub(super) fn plan_prune_config(&self) -> PruneConfig {
        let state = lock(&self.plan_state).clone();
        let mut config = PruneConfig::default().with_plan_paths(state.prune_paths());
        config.archive = self.output_archive().map(|a| a.projection());
        config
    }

    /// 压缩恢复输入里的 plan 段。
    pub(super) fn plan_recovery(&self) -> PlanRecovery {
        let context = self.settings_manager.get_planning_settings().context;
        let mut plan = self.plan_state_snapshot().recovery();
        plan.include_completed = context.include_completed;
        plan.max_steps = context.max_steps as usize;
        // Work 作用域压缩只恢复会话计划的元数据，步骤与正文同属会话级内容。
        if !plan.steps.is_empty()
            && self
                .resolve_scope_sync(&self.projection())
                .is_ok_and(|scope| scope.status.is_filtered())
        {
            plan.steps.clear();
        }
        plan
    }

    /// 观察扩展追加的新版或旧版计划条目。
    pub(super) fn observe_plan_custom_entry(
        &self,
        custom_type: &str,
        data: Option<&serde_json::Value>,
    ) {
        if !plan_state::is_plan_entry(custom_type) {
            return;
        }
        plan_state::observe_entry(&mut lock(&self.plan_state), custom_type, data);
    }

    /// 本会话当前模型窗口（token）；未知时 `None`。
    fn current_model_context_window(&self) -> Option<u64> {
        self.current_model()
            .and_then(|model| model.context_window)
            .filter(|window| *window > 0)
    }

    /// 按当前模型窗口与已触达路径生成技能索引段。
    ///
    /// 返回 `None` 表示没有可用定义（调用方保持 `sources.skills` 的默认路径）。
    pub(super) fn skill_prompt_section(&self, reader: SkillReader) -> Option<String> {
        let definitions = lock(&self.skill_definitions).clone();
        if definitions.is_empty() {
            return None;
        }
        let budget = skill_index_budget_chars(self.current_model_context_window());
        let touched: Vec<PathBuf> = lock(&self.touched_paths).iter().cloned().collect();
        Some(format_skill_definitions_for_prompt_with_cwd(
            &definitions,
            reader,
            budget,
            &touched,
            Some(Path::new(&self.cwd)),
        ))
    }

    /// 会话结束/重置：撤销所有技能激活。
    pub(super) fn end_skill_session(&self) {
        if let Some(tool) = lock(&self.skill_tool).as_ref() {
            tool.end_session();
        }
    }

    /// 会话级 artifact 存储；目录不可用（内存会话）时返回 `None`。
    pub(super) fn artifact_store(&self) -> Option<Arc<ArtifactStore>> {
        let (dir, session_id) = self.with_session(|manager| {
            (
                manager.get_session_dir().to_string(),
                manager.get_session_id().to_string(),
            )
        });
        if dir.is_empty() || session_id.is_empty() {
            return None;
        }
        // A long-lived client can start a new session or resume another file.
        // Never retain the previous conversation's storage namespace.
        let mut cached = lock(&self.artifact_store);
        if let Some(store) = cached.as_ref()
            && store.session_id() == session_id
            && store.root().parent() == Some(Path::new(&dir))
        {
            return Some(Arc::clone(store));
        }
        let store = Arc::new(ArtifactStore::new(dir, &session_id).ok()?);
        *cached = Some(Arc::clone(&store));
        Some(store)
    }

    /// 本分支的压缩边界（`first_kept_entry_id`），供聚合预算跳过已不在上下文里的条目。
    fn compaction_boundary_id(&self) -> Option<String> {
        let branch = self.branch();
        kiana_session_core::session_manager::get_latest_compaction_entry(&branch)
            .map(|entry| entry.first_kept_entry_id.clone())
    }

    /// 聚合 tool-result 预算：超过 120k token 时批量清除最旧结果，目标为 40k，
    /// 完整内容落 artifact。水位之间保留原投影，以便复用缓存前缀。
    ///
    /// 清除只改 content、不删消息、不拆 tool pair；占位符带原始来源和归档 URI，压缩后
    /// 仍能解析到同一文件。已清除的条目通过分支上的 `context_edit` 识别（原始内容
    /// 不变，只改投影），不会在每次请求前被重复落盘/重复追加编辑。
    pub(super) async fn enforce_aggregate_tool_result_budget(&self) {
        let mut branch = self.branch();
        let origin = self.active_notification_scope();
        let owner = self.session_id();
        let Ok(scope) = self.resolve_scope_sync(&self.projection()) else {
            return;
        };
        if scope.status.is_filtered() {
            let ids: HashSet<_> = scope.included_entry_ids.into_iter().collect();
            branch.retain(|e| match e {
                SessionEntry::ContextEdit(edit) => ids.contains(&edit.target_id),
                _ => ids.contains(e.id()),
            });
        }
        let store = self.artifact_store();
        let config = self
            .plan_prune_config()
            .with_boundary(self.compaction_boundary_id());
        // 分支上的 context_edit（同一 target 后者覆盖前者），供预算计划按投影内容计数
        // 并跳过已清除条目。
        let mut replacements = std::collections::HashMap::new();
        for entry in &branch {
            if let kiana_session_core::session_manager::SessionEntry::ContextEdit(edit) = entry {
                let content = edit
                    .replacement
                    .as_ref()
                    .map(|replacement| replacement.content.clone())
                    .unwrap_or(JsonValue::Null);
                replacements.insert(edit.target_id.clone(), content);
            }
        }
        // 热路径只需要“清除哪些条目”，不要复制整段历史（每次 provider 请求前都跑）。
        let Ok(plan) = tokio::task::spawn_blocking(move || {
            plan_aggregate_tool_result_budget_hysteresis(
                &branch,
                &replacements,
                DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS,
                DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS,
                store.as_deref(),
                &config,
            )
        })
        .await
        else {
            return;
        };
        if plan.cleared.is_empty()
            || origin != self.active_notification_scope()
            || owner != self.session_id()
        {
            return;
        }
        let mut changed = false;
        for record in &plan.cleared {
            let edit = self.with_session_mut(|manager| {
                manager.append_context_edit(
                    &record.entry_id,
                    Some(ContextEditReplacement {
                        content: JsonValue::String(record.notice.clone()),
                    }),
                )
            });
            // 目标不在活跃分支/会话正在切换：预算只是优化，不能阻断请求。
            if let Ok(edit_id) = edit {
                changed = true;
                if let Some(entry) =
                    self.with_session(|manager| manager.get_entry(&edit_id).cloned())
                {
                    self.emit(AgentSessionEvent::EntryAppended { entry });
                }
            }
        }
        if changed {
            self.refresh_finalized_context();
        }
    }
}

/// 技能集合是否与定义一致（只比较名字与路径，不读磁盘）。
fn skill_definitions_match(definitions: &[SkillDefinition], skills: &[Skill]) -> bool {
    definitions.len() == skills.len()
        && definitions.iter().zip(skills).all(|(definition, skill)| {
            definition.skill.name == skill.name && definition.skill.file_path == skill.file_path
        })
}

/// 从会话条目恢复计划快照。
pub(super) fn plan_state_from_entries(entries: &[SessionEntry]) -> SessionPlanState {
    plan_state::fold(entries)
}

/// 读取 plan 文件（`local://` 前缀按会话 cwd 解析）；缺失/不可读时返回 `None`。
fn read_plan_content(cwd: &str, path: &str) -> Option<String> {
    let raw = path.trim();
    let raw = raw
        .strip_prefix("local://")
        .or_else(|| raw.strip_prefix("local:/"))
        .unwrap_or(raw);
    let candidate = Path::new(raw);
    let resolved = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        Path::new(cwd).join(candidate)
    };
    std::fs::read_to_string(resolved).ok()
}

pub(super) fn transcript_for_context(context: &AgentContext) -> TranscriptContext {
    // 工具声明在 provider 请求里同样占用输入 token；只估算 messages 会低估实际请求。
    // 会话历史可能已通过 system 消息声明过这些工具，不能把完整工具表再算一次：
    // 与 agent loop 一样先回放工具状态，只把尚未声明或声明已变化的差量折叠进初始消息。
    let messages = convert_to_llm(&context.messages);
    let previous = get_current_tools(&messages);
    let current = context
        .tools
        .as_ref()
        .map(|tools| {
            tools
                .iter()
                .map(|tool| kiana_ai::types::Tool {
                    name: tool.name.clone(),
                    description: tool.description.clone(),
                    parameters: tool.parameters.clone(),
                    constrained_sampling: tool.constrained_sampling.clone(),
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let changes = get_tool_state_changes(&previous, &current);
    let tools = (!changes.tools_added.is_empty()).then_some(changes.tools_added);
    normalize_context(&Context {
        system_prompt: None,
        messages,
        tools,
    })
}

/// `StopReason` 的稳定低基数字面量（遥测标签）。
/// 从 provider 错误文本里提取 HTTP 状态码（适配器写成 `API error (429): …` / JSON
/// `"status": 429` 两类）。消息里没有可识别状态时返回 `None`。
///
/// 只接受完整的三位 4xx/5xx 数字边界，避免把 token 计数（`4000 tokens`）误判成状态码。
pub(super) fn provider_status_from_message(raw: &str) -> Option<u16> {
    fn is_boundary(byte: Option<u8>) -> bool {
        !matches!(byte, Some(byte) if byte.is_ascii_digit())
    }
    let bytes = raw.as_bytes();
    for (index, window) in bytes.windows(3).enumerate() {
        let candidate = &window;
        if !candidate.iter().all(u8::is_ascii_digit) {
            continue;
        }
        if !is_boundary(index.checked_sub(1).map(|previous| bytes[previous]))
            || !is_boundary(bytes.get(index + 3).copied())
        {
            continue;
        }
        let status = (candidate[0] - b'0') as u16 * 100
            + (candidate[1] - b'0') as u16 * 10
            + (candidate[2] - b'0') as u16;
        if (400..=599).contains(&status) {
            return Some(status);
        }
    }
    None
}

/// 失败 assistant 消息是否可重试（第 9 周：状态码 + `request_policy` 单一事实来源）。
///
/// 顺序：
/// 1. 上下文溢出不可重试（压缩路径处理）；
/// 2. 从错误文本提取 HTTP 状态，构造 typed error；`Auth/Quota/ContextWindow/
///    InvalidRequest` 一律不重试；
/// 3. `request_policy::is_retryable_provider_error` 正向判定（含 425/529 与 typed
///    `isRetryable` 的口径）；命中即重试；
/// 4. 文本兜底（旧正则），只在没有结构化结论时使用。
pub(super) fn assistant_error_is_retryable(
    message: &AssistantMessage,
    context_window: u64,
) -> bool {
    if is_context_overflow(message, Some(context_window)) {
        return false;
    }
    let raw = message.error_message.as_deref();
    // A connection that consumed its entire time budget should be reported
    // now. Retrying here would multiply that budget before the user sees it.
    if raw.is_some_and(|v| {
        v.contains("The network request timed out. Target endpoint ")
            || kiana_ai::http::HttpError::unreachable_endpoint(v)
    }) {
        return false;
    }
    let status = raw.and_then(provider_status_from_message);
    let typed = TypedProviderError {
        status,
        message: raw,
        ..TypedProviderError::default()
    };
    let value = serde_json::json!({ "message": raw.unwrap_or_default() });
    let class = classify_provider_error_with_typed(Some(&typed), &value);
    if matches!(
        class,
        ProviderErrorClass::Auth
            | ProviderErrorClass::Quota
            | ProviderErrorClass::ContextWindow
            | ProviderErrorClass::InvalidRequest
    ) {
        return false;
    }
    if kiana_ai::request_policy::is_retryable_provider_error(Some(&typed), &value) {
        return true;
    }
    is_retryable_assistant_error(message)
}

pub(super) fn stop_reason_label(reason: StopReason) -> String {
    match reason {
        StopReason::Pending => "pending",
        StopReason::Stop => "stop",
        StopReason::Length => "length",
        StopReason::ToolUse => "tool_use",
        StopReason::Error => "error",
        StopReason::Aborted => "aborted",
        StopReason::Deferred => "deferred",
        StopReason::TurnCapped => "turn_capped",
        StopReason::TokenCapped => "token_capped",
        StopReason::CostCapped => "cost_capped",
        StopReason::TimeCapped => "time_capped",
    }
    .to_string()
}

/// 按当前激活工具选择技能索引里引用的读取工具。
pub(super) fn skill_reader_for_tools(tools: &[String]) -> SkillReader {
    if tools.iter().any(|tool| tool == "read") {
        SkillReader::Read
    } else if tools.iter().any(|tool| tool == "bash") {
        SkillReader::Bash
    } else {
        SkillReader::Indirect
    }
}

/// 从 loader 的 `Skill` 记录加载扩展定义（正文/frontmatter）。
///
/// 与 `kiana_resources::skills::load_skill_definitions` 的逐技能逻辑一致；这里复用
/// loader 已完成的发现/冲突处理，避免再走一遍目录扫描。
fn skill_definitions_from_skills(skills: &[Skill]) -> Vec<SkillDefinition> {
    skills
        .iter()
        .map(|skill| {
            let source = if skill.source_info.source == "local" {
                match skill.source_info.scope {
                    kiana_core::source_info::SourceScope::User => "user",
                    kiana_core::source_info::SourceScope::Project => "project",
                    kiana_core::source_info::SourceScope::Temporary => "path",
                }
            } else {
                skill.source_info.source.as_str()
            };
            let (definition, _diagnostics) =
                load_skill_definition_from_file(&skill.file_path, source);
            definition.unwrap_or_else(|| SkillDefinition {
                skill: skill.clone(),
                metadata: Default::default(),
                content: String::new(),
            })
        })
        .collect()
}
