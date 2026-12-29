//! 管理权限模式、权限规则、工作区目录、memory 和配置诊断。
//! 会话前端通过这些方法查看或更新会话配置。

use super::*;
use setup::workspace_paths;

type PermissionEvaluator = dyn Fn(&kiana_policy::PermissionRequest) -> Option<kiana_policy::PermissionDecision>
    + Send
    + Sync;

impl AgentSession {
    // -- permissions --------------------------------------------------------

    /// settings/env 是否显式关闭了权限检查。
    ///
    /// 为真时 CLI 的 `--allow`/`--deny`/`--add-dir` 不应创建权限引擎；
    /// 只有 `--permission-mode` 能重新启用。
    pub fn permissions_disabled(&self) -> bool {
        self.core.permissions_disabled
    }

    /// 返回绑定当前会话动态权限引擎的只读评估器（供 `web_fetch` 重定向复核等调用）。
    pub fn permission_evaluator(&self) -> Arc<PermissionEvaluator> {
        let core = lock(&self.core.self_ref).clone();
        Arc::new(move |request| {
            let core = core.upgrade()?;
            let engine = lock(&core.permissions).clone()?;
            Some(engine.evaluate(request))
        })
    }

    /// 设置是否把“没有交互式 UI 时的 `Ask`”按 `Allow once` 处理（CLI `--yes` / `-y`）。
    ///
    /// 只影响 `Ask` 的无 UI 回退路径：`Deny` 决策（规则、灾难性命令、只读模式）永远
    /// 优先，`--yes` 不放宽它们。自动批准会照常发出 `permission_requested` 与
    /// `permission_decided`（`decision: "allow-once"`），audit 通道与人工批准一致。
    pub fn set_auto_approve_ask(&self, enabled: bool) {
        self.core.auto_approve_ask.store(enabled, Ordering::SeqCst);
    }

    /// 标记本会话是否为无人值守运行（print/headless）。
    ///
    /// 无人值守时不给模型提供会等待用户回答的工具，系统提示也会说明信息不全时按最合理
    /// 理解继续；权限被拒时给模型的说明改用非交互文案。默认关闭，交互界面、RPC、ACP
    /// 以及测试夹具不受影响。
    pub fn set_unattended(&self, enabled: bool) {
        self.core.unattended.store(enabled, Ordering::SeqCst);
        self.core.refresh_tool_registry(None, false);
        if self.core.runner().is_none() {
            let active = self.core.get_active_tool_names();
            self.core.set_active_tools_by_name(&active);
        }
        if let Some(options) = self
            .core
            .rebuild_system_prompt(&self.core.get_active_tool_names())
        {
            *lock(&self.core.run_system_prompt_options) = Some(options);
        }
    }

    /// 当前会话是否为无人值守运行。
    pub fn is_unattended(&self) -> bool {
        self.core.is_unattended()
    }

    /// 设置会话级「拒绝后继续」开关。
    ///
    /// 默认关闭：用户拒绝且没写理由时停本轮、跳过同批后续非只读调用。开启后拒绝不跳过、
    /// 不停本轮，只把拒绝和理由交回模型。只影响当前会话，不写入设置文件。
    pub fn set_continue_after_reject(&self, enabled: bool) {
        self.core
            .continue_after_reject
            .store(enabled, Ordering::SeqCst);
    }

    /// 当前会话是否开启「拒绝后继续」。
    pub fn continue_after_reject(&self) -> bool {
        self.core.continue_after_reject.load(Ordering::SeqCst)
    }

    /// 运行期切换权限模式。
    ///
    /// 模式在下一个工具调用立即生效；切换会清空本会话的「总是允许」记录。引擎尚未启用
    /// 时（settings/env 都没有配置）会创建一个默认策略的引擎。
    pub fn set_permission_mode(&self, mode: PermissionMode) {
        self.core.set_permission_mode(mode);
    }

    /// 替换全部权限规则。
    pub fn set_permission_rules(&self, rules: Vec<PermissionRule>) {
        self.core.set_permission_rules(rules);
    }

    /// 追加权限规则（保留 settings/env 已有的规则）。
    pub fn add_permission_rules(&self, rules: impl IntoIterator<Item = PermissionRule>) {
        self.core.add_permission_rules(rules);
    }

    /// 追加一个可写工作区根（CLI `--add-dir`）。
    pub fn add_permission_directory(&self, path: impl Into<PathBuf>) {
        self.core.add_permission_directory(path);
    }

    /// 批量追加可写工作区根；只重建一次工具定义。
    pub fn add_permission_directories(&self, paths: impl IntoIterator<Item = PathBuf>) {
        self.core.add_permission_directories(paths);
    }

    /// 显式允许当前会话的沙箱读取单个宿主路径（例如超大 stdin 的临时文件）。
    pub fn add_sandbox_readable_path(&self, path: impl Into<PathBuf>) {
        self.core.add_sandbox_readable_path(path);
    }

    /// Settings and CLI sources retained from the active session configuration.
    pub fn workspace_directory_sources(&self) -> Vec<(ConfigLayerSource, PathBuf)> {
        let cwd = Path::new(&self.core.cwd);
        let mut sources = Vec::new();
        {
            let layers = lock(&self.core.workspace_config_layers);
            for layer in layers.layers() {
                if let Some(permissions) = layer.value.get("permissions") {
                    sources
                        .extend(workspace_paths(cwd, permissions).map(|path| (layer.source, path)));
                }
            }
        }
        sources.extend(
            lock(&self.core.additional_writable_roots)
                .iter()
                .map(|path| {
                    (
                        ConfigLayerSource::CliFlag,
                        kiana_policy::resolve_permission_path(cwd, &path.to_string_lossy()),
                    )
                }),
        );
        sources
    }

    /// Validate that the proposed layer edit changes the effective settings grant for this root.
    pub fn validate_workspace_directory_edit(
        &self,
        source: ConfigLayerSource,
        root: &Path,
        permissions: &JsonValue,
        add: bool,
    ) -> Result<(), String> {
        if self.permission_mode().is_none() {
            return Err("Permission checks are disabled. Change the mode first.".to_string());
        }
        if !matches!(
            source,
            ConfigLayerSource::User | ConfigLayerSource::Project | ConfigLayerSource::Local
        ) || (source != ConfigLayerSource::User
            && !self.core.settings_manager.is_project_trusted())
        {
            return Err("This settings source is read-only.".to_string());
        }
        let cwd = Path::new(&self.core.cwd);
        let engine_roots = self
            .permission_policy()
            .map(|policy| policy.workspace_roots)
            .unwrap_or_default();
        let canonical = std::fs::canonicalize(root).ok();
        let same_root = |path: &Path| {
            path == root
                || canonical.as_ref().is_some_and(|target| {
                    std::fs::canonicalize(path).is_ok_and(|path| &path == target)
                })
        };
        if engine_roots.first().is_some_and(|cwd| same_root(cwd)) {
            return Err("The working directory cannot be removed.".to_string());
        }
        let sources = self.workspace_directory_sources();
        if sources
            .iter()
            .any(|(candidate, path)| *candidate != source && same_root(path))
        {
            return Err(
                "This directory is granted by another settings source or the CLI.".to_string(),
            );
        }
        let layers = lock(&self.core.workspace_config_layers);
        let other_roots = |permissions: &JsonValue| -> std::collections::BTreeSet<PathBuf> {
            workspace_paths(cwd, permissions)
                .filter(|path| !same_root(path))
                .collect()
        };
        let previous = layers
            .layers()
            .iter()
            .find(|layer| layer.source == source)
            .and_then(|layer| layer.value.get("permissions"))
            .map(other_roots)
            .unwrap_or_default();
        if previous != other_roots(permissions) {
            return Err(
                "Workspace settings changed outside this session. Restart to load them."
                    .to_string(),
            );
        }
        let changed = Self::workspace_layers_with_edit(&layers, source, permissions);
        let effective = changed.resolve().map_err(|error| error.to_string())?;
        let remains = effective
            .value()
            .get("permissions")
            .is_some_and(|permissions| {
                workspace_paths(cwd, permissions).any(|path| same_root(&path))
            });
        if remains != add {
            return Err(
                "A higher-priority settings layer prevents this workspace change.".to_string(),
            );
        }
        if add && engine_roots.iter().any(|path| same_root(path)) {
            return Err("This directory is already in the workspace.".to_string());
        }
        Ok(())
    }

    fn workspace_layers_with_edit(
        layers: &ConfigLayers,
        source: ConfigLayerSource,
        permissions: &JsonValue,
    ) -> ConfigLayers {
        let mut layer = layers
            .layers()
            .iter()
            .find(|layer| layer.source == source)
            .cloned()
            .unwrap_or_else(|| ConfigLayer::new(source, serde_json::json!({})));
        layer.value["permissions"] = permissions.clone();
        layers.with_replaced_source(layer)
    }

    /// Apply a persisted workspace grant to the engine and rebuild sandboxed tools.
    pub fn apply_workspace_directory_edit(
        &self,
        source: ConfigLayerSource,
        root: &Path,
        permissions: &JsonValue,
        add: bool,
    ) {
        let _workspace_edit = lock(&self.core.workspace_edit_lock);
        let cwd = Path::new(&self.core.cwd);
        let previous_roots = {
            let mut layers = lock(&self.core.workspace_config_layers);
            let roots = layers
                .layers()
                .iter()
                .find(|layer| layer.source == source)
                .and_then(|layer| layer.value.get("permissions"))
                .map(|permissions| workspace_paths(cwd, permissions).collect::<Vec<_>>())
                .unwrap_or_default();
            *layers = Self::workspace_layers_with_edit(&layers, source, permissions);
            roots
        };
        let engine = lock(&self.core.permissions).clone();
        if let Some(engine) = engine {
            if add {
                if !engine
                    .policy()
                    .workspace_roots
                    .iter()
                    .any(|existing| existing == root)
                {
                    engine.add_workspace_root(root);
                }
            } else {
                // The source snapshot is updated only after persistence. Recheck every
                // independent source here, including runtime roots added during the write.
                let retained = self.workspace_directory_sources();
                let revoked: Vec<_> = previous_roots
                    .into_iter()
                    .filter(|path| !retained.iter().any(|(_, active)| active == path))
                    .collect();
                if !revoked.is_empty() {
                    engine.remove_workspace_roots(&revoked);
                }
            }
            self.core.refresh_execution_policy_and_tools();
        }
    }

    /// 当前权限模式；权限引擎未启用时返回 `None`。
    pub fn permission_mode(&self) -> Option<PermissionMode> {
        lock(&self.core.permissions)
            .as_ref()
            .map(|engine| engine.mode())
    }

    /// 当前有效权限策略的克隆；权限引擎未启用时返回 `None`。
    ///
    /// 返回的是引擎合并后的结果（settings 分层、CLI flags、managed policy 都已应用），
    /// 供 `/permissions` 面板与 headless 文本输出组装只读快照；不要在 UI 里自行读取
    /// settings 文件重做合并。
    pub fn permission_policy(&self) -> Option<PermissionPolicy> {
        lock(&self.core.permissions)
            .as_ref()
            .map(|engine| engine.policy())
    }

    /// managed policy 是否禁用了 `bypass` 模式；权限引擎未启用时为 `false`。
    pub fn bypass_permissions_disabled(&self) -> bool {
        lock(&self.core.permissions)
            .as_ref()
            .is_some_and(|engine| engine.bypass_permissions_disabled())
    }

    /// Whether the user has explicitly allowed local shell networking in this workspace.
    pub fn permission_shell_network_allowed(&self) -> bool {
        let cwd = std::path::Path::new(self.core.workspace_execution_cwd());
        lock(&self.core.permissions)
            .as_ref()
            .is_some_and(|engine| engine.shell_network_allowed(cwd))
    }

    /// Live grants for the current session, with IDs suitable for revocation.
    pub fn session_permission_rules(&self) -> Vec<(u64, String)> {
        lock(&self.core.permissions)
            .as_ref()
            .map(|engine| {
                let domains: std::collections::BTreeMap<u64, String> = engine
                    .session_network_domain_grants()
                    .into_iter()
                    .map(|(id, patterns, created_ms)| {
                        (
                            id,
                            format!(
                                "本会话允许网站 · {} · 范围: 本会话 · 时间: {}",
                                patterns.join("、"),
                                crate::agent_session::network_panel::format_time(created_ms)
                            ),
                        )
                    })
                    .collect();
                engine
                    .session_rules()
                    .into_iter()
                    .map(|(id, label)| (id, domains.get(&id).cloned().unwrap_or(label)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Revoke a displayed grant. Stale IDs never select a different row.
    pub fn revoke_session_permission(&self, id: u64) -> bool {
        lock(&self.core.permissions)
            .as_ref()
            .is_some_and(|engine| engine.revoke_session_rule(id))
    }

    /// 本会话「总是允许」记录数；权限引擎未启用时为 0。
    pub fn permission_session_allow_count(&self) -> usize {
        lock(&self.core.permissions)
            .as_ref()
            .map(|engine| engine.session_allow_count())
            .unwrap_or(0)
    }

    /// 按会话列出后台任务记录（运行中与终态都包含，按 `created_at_ms` 升序）。
    ///
    /// manager 未启用（continuity 关闭）时返回空列表；调用方若需要区分“未启用”与
    /// “没有任务”，先用 [`Self::background_task_manager`] 判断。
    pub async fn list_background_tasks(
        &self,
    ) -> Result<Vec<crate::background::BackgroundTaskRecord>, crate::background::BackgroundTaskError>
    {
        match self.background_task_manager() {
            Some(manager) => manager.list(self.session_id().as_str()).await,
            None => Ok(Vec::new()),
        }
    }

    // -- memory -------------------------------------------------------------

    /// 只在同一受信项目的 Agent 中处理用户明确要求的历史会话预览。
    pub async fn memory_history_command(&self, args: &str) -> Result<String, String> {
        if !self.is_idle() || self.core.is_pm() || !self.core.settings_manager.is_project_trusted()
        {
            return Err("请在空闲且受信的项目 Agent 中查找旧会话。".into());
        }
        let memory = self.core.active_memory().ok_or("请先启用项目记忆。")?;
        let destination = self.core.history_destination();
        let args = args.to_owned();
        tokio::task::spawn_blocking(move || memory.history_command(&destination, &args))
            .await
            .map_err(|_| "历史查询未完成。".to_string())?
    }

    /// 当前会话的持久记忆管理入口，禁用记忆时也可查看已有数据。
    pub fn memory_admin(&self) -> crate::memory_admin::MemoryAdmin {
        crate::memory_admin::MemoryAdmin::for_session(
            self.core.memory_resolution_now(),
            &self.core.cwd,
            self.core.active_memory(),
        )
    }

    /// Execute a user's explicit one-time confirmation after inspecting a
    /// local match. Rebuild from cached indexes, without probing other scopes.
    pub fn forget_confirmed_memory(
        &self,
        selected: &crate::memory_admin::literal_search::MemoryLiteralMatch,
    ) -> Result<usize, crate::memory_admin::MemoryAdminError> {
        if self.permission_mode() == Some(kiana_policy::PermissionMode::ReadOnly) {
            return Err(crate::memory_admin::MemoryAdminError::Io(
                "Read-only session".into(),
            ));
        }
        let removed = self.memory_admin().forget_confirmed(selected)?;
        let names = self.core.get_active_tool_names();
        if let Some(options) = self.core.rebuild_system_prompt(&names) {
            *lock(&self.core.run_system_prompt_options) = Some(options);
        }
        Ok(removed)
    }

    /// 第 10 周：持久记忆是否启用。
    pub fn memory_enabled(&self) -> bool {
        self.core.active_memory().is_some()
    }

    /// `/memory on` / `/memory off`：持久切换记忆开关并立即刷新工具与提示。
    pub fn set_memory_enabled(&self, enabled: bool) -> Result<String, String> {
        self.core.set_memory_enabled(enabled)
    }

    /// `/memory undo`：撤销本会话最近一次保存并刷新快照。
    pub fn undo_last_memory(&self) -> Result<String, String> {
        self.core.undo_last_memory()
    }

    /// 最近召回用到的记忆名称。
    pub fn memory_recent_used(&self) -> Vec<String> {
        self.core.recent_memory_names()
    }

    /// 从磁盘刷新记忆快照，快照变化时更新 system prompt 并返回 `true`。
    pub fn refresh_memory(&self) -> bool {
        self.core.refresh_memory_after_compaction()
    }

    /// 当前 load-time 记忆索引（诊断/测试；不含 topic 正文）。
    pub fn memory_prompt_index(&self) -> Option<String> {
        self.core
            .active_memory()
            .and_then(|memory| memory.system_prompt_index())
    }

    /// 配置层合并后的整体指纹（`sha256:<hex>`）；可用于会话/缓存版本判断。
    pub fn settings_config_fingerprint(&self) -> String {
        self.core.config_fingerprint()
    }

    /// 会话创建时选中的 profile 名称。
    pub fn config_profile(&self) -> Option<&str> {
        self.core
            .config_profile
            .as_ref()
            .map(|(name, _)| name.as_str())
    }

    /// 定义会话所选 profile 的配置层。
    pub fn config_profile_defined_in(&self) -> Option<ConfigLayerSource> {
        self.core.config_profile.as_ref().map(|(_, source)| *source)
    }

    /// 某个 key path 的胜出来源（例如 `permissions.mode`）；容器 key 返回其后代里
    /// 优先级最高的来源。
    pub fn settings_config_origin(&self, key_path: &str) -> Option<ConfigLayerSource> {
        self.core.config_origin(key_path)
    }

    /// 会话启动时解析的记忆设置，禁用记忆时也可读取。
    pub fn memory_resolution(&self) -> MemoryResolution {
        self.core.memory_resolution_now()
    }

    /// Prepare an optional local preview for the active project prompt.
    pub async fn prepare_memory_preview(
        &self,
        query: &str,
    ) -> Result<crate::memory_wiring::RecallPreview, String> {
        self.preview_memory()?
            .prepare_preview(query, self.core.history_destination())
            .await
    }

    /// Amend a selection without writing memory.
    pub fn edit_memory_preview(
        &self,
        change: &str,
    ) -> Result<crate::memory_wiring::RecallPreview, String> {
        self.preview_memory()?
            .edit_preview(&self.core.history_destination(), change)
    }

    /// Confirm the frozen local preview and return the exact prompt to send.
    pub fn confirm_memory_preview(&self) -> Result<String, String> {
        self.preview_memory()?
            .confirm_preview(&self.core.history_destination())
    }

    /// Abandon preview without sending or editing memory.
    pub fn discard_memory_preview(&self) {
        if let Some(memory) = self.core.active_memory() {
            memory.discard_preview();
        }
    }

    fn preview_memory(&self) -> Result<std::sync::Arc<SessionMemory>, String> {
        if !self.is_idle() || self.on_pm_home() || !self.settings_manager().is_project_trusted() {
            return Err("记忆预览只用于受信项目中空闲的对话。".into());
        }
        self.core
            .active_memory()
            .ok_or_else(|| "此会话未启用记忆。".into())
    }

    /// 配置层加载、严格校验和权限规则诊断，含适用的文件位置与配置键路径。
    pub fn settings_config_diagnostics(&self) -> Vec<String> {
        self.core.config_diagnostics()
    }
}

impl Core {
    /// 无人值守运行的系统提示段。不写死“所有权限都没人批准”：规则、`--yes` 或外部
    /// 审批处理器仍可能放行部分操作。
    const UNATTENDED_MODE_PROMPT: &'static str = "\
This run is non-interactive: no interactive user is available to answer questions. The AskUserQuestion tool is not available.
- Do not ask the user questions or wait for an answer. When noncritical information is missing, proceed with the most reasonable default, chosen conservatively. If a critical decision is missing, deliver the verified partial work, identify what is missing and how to resume. At the end of your final response, list every decision you made on your own under the heading `我替你决定了什么`, one per line: what you decided and the default you chose, what it affects, and how the user can change it if they disagree.
- Never take a dangerous action on your own: deleting data, spending money, or anything else that cannot be undone. Stop and list it in your final response instead.
- Approval rules, `--yes`, or an external approval handler may still allow some actions, but when an action is denied because no one can approve it, do not retry the same command or tool call or try the same action with different arguments. Use an approach that does not require approval, or skip it and list in your final response what was not done and why, including any `--allow` parameter suggested by the denial.";

    pub(super) fn is_unattended(&self) -> bool {
        self.unattended.load(Ordering::SeqCst)
    }

    pub(super) fn update_unattended_section(&self, sections: &mut IndexMap<String, String>) {
        sections.shift_remove("unattended_mode");
        if self.is_unattended() {
            sections.insert(
                "unattended_mode".to_string(),
                Self::UNATTENDED_MODE_PROMPT.to_string(),
            );
        }
    }

    pub(super) fn history_destination(&self) -> String {
        self.with_session(|manager| {
            format!(
                "{}:{}",
                manager.get_session_id(),
                manager.get_leaf_id().unwrap_or_default()
            )
        })
    }

    pub(super) async fn recall_for_turn(
        &self,
        memory: &Arc<SessionMemory>,
        query: Option<&str>,
    ) -> Result<Option<String>, AgentSessionError> {
        let Some(query) = query else {
            // Replays, custom notifications and PM transitions cannot receive an
            // excerpt the user approved for an ordinary interactive message.
            memory.discard_history();
            memory.discard_preview();
            return Ok(None);
        };
        let destination = self.history_destination();
        if let Some(preview) = memory
            .take_preview(query, &destination)
            .map_err(AgentSessionError::Other)?
        {
            memory.discard_history();
            return Ok(preview);
        }
        let recalled = memory.recall(query).await;
        if !memory.has_confirmed_history() {
            memory.discard_history();
            return Ok(recalled);
        }
        let trusted = !self.is_pm() && self.settings_manager.is_project_trusted();
        let memory = Arc::clone(memory);
        let history =
            tokio::task::spawn_blocking(move || memory.take_history(&destination, trusted))
                .await
                .map_err(|_| AgentSessionError::Other("历史材料核对未完成。".into()))?
                .map_err(AgentSessionError::Other)?;
        Ok(match (recalled, history) {
            (Some(regular), Some(archive)) => Some(format!("{regular}\n{archive}")),
            (left, right) => left.or(right),
        })
    }
}
