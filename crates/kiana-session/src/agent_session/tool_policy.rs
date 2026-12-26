//! 处理工具调用前后的 hook、扩展回调、权限判定与审计。

mod authorization;
mod confinement;
mod direct;
mod pm;
mod prompt;
mod read_prompt;

use super::*;
use crate::provenance::{ToolCapture, WorkspaceProvenanceTracker};
use kiana_agent_core::ConcurrencySafety;
use kiana_agent_core::agent_loop::ToolHookLease;
use kiana_extensions::builtins::mcp::tools::report_basis::ReportBasisCheck;

pub(super) struct ProvenanceSink {
    session_id: String,
    storage: Option<PathBuf>,
    tracker: Arc<WorkspaceProvenanceTracker>,
}
use kiana_agent_core::types::{
    AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
    ToolArguments,
};
use kiana_protocol::result::PermissionDenial;

impl AgentSession {
    /// Resolve tool paths and arguments without keeping the session alive in callbacks.
    pub fn permission_request_resolver(
        &self,
    ) -> impl Fn(&str, JsonValue, bool) -> Option<PermissionRequest> + use<> {
        let core = Arc::downgrade(&self.core);
        move |tool, args, resolved_command| {
            let core = core.upgrade()?;
            Some(if resolved_command && tool == "bash" {
                PermissionRequest::from_tool_call(tool, &args, core.bash_cwd_for_spawn())
            } else {
                core.tool_permission_request(tool, args)
            })
        }
    }
}

impl Core {
    // -- 工具钩子 -----------------------------------------------------------

    /// 工具参数先经过安全地板和 PreToolUse。扩展改写参数后，两项检查重新运行，
    /// 最终权限判断基于改写后的请求。
    pub(super) async fn before_tool_call(
        &self,
        context: BeforeToolCallContext,
        parent_tool_call_id: Option<String>,
        signal: Option<&CancellationToken>,
        lease: Option<&ToolHookLease>,
    ) -> Option<BeforeToolCallResult> {
        if self.side_active() {
            return Some(blocked_tool_result(side::SIDE_TOOLS_DENIED.to_string()));
        }
        if let Some(reason) = self.check_pm_call(&context) {
            return Some(blocked_tool_result(reason));
        }
        if let Some(reason) = self.admit_pm_tool(&context) {
            return Some(blocked_tool_result(reason));
        }
        let mut hook_allow = match self.pre_tool_hook_with_safety_floor(&context).await {
            Ok(allow) => allow,
            Err(result) => return Some(result),
        };
        let mut guarded_args = context.args.get();
        if parent_tool_call_id.is_none()
            && let Some(reason) =
                self.interrupted_repeat_block(&context.tool_call.name, &guarded_args)
        {
            return Some(blocked_tool_result(reason));
        }

        let pre_extension_args = guarded_args.clone();
        let provenance_parent = parent_tool_call_id.clone();
        let extension_result = self
            .extension_before_tool_call(&context, parent_tool_call_id.clone())
            .await;
        if extension_result
            .as_ref()
            .is_some_and(|result| result.block == Some(true))
        {
            return extension_result;
        }
        if context.args.get() != pre_extension_args {
            hook_allow = false;
            if let Err(result) = self.pre_tool_hook_with_safety_floor(&context).await {
                return Some(result);
            }
        }
        if parent_tool_call_id.is_none()
            && let Some(result) =
                self.recheck_rewritten_interruption_args(&context, &mut guarded_args)
        {
            return Some(result);
        }

        if let Some(result) = self
            .permission_before_tool_call(&context, hook_allow, signal)
            .await
        {
            return Some(result);
        }
        if parent_tool_call_id.is_none()
            && let Some(result) =
                self.recheck_rewritten_interruption_args(&context, &mut guarded_args)
        {
            return Some(result);
        }
        if let Some(reason) =
            self.workspace_tool_confinement_refusal(&context.tool_call.name, context.args.get())
        {
            return Some(blocked_tool_result(reason));
        }
        // Hooks and interactive approval can replace arguments. Reapply the host
        // role ceiling to the final input, even under a permissive tool profile.
        if let Some(reason) = self.check_pm_call(&context) {
            return Some(blocked_tool_result(reason));
        }
        if provenance_parent.is_none()
            && let Some(reason) =
                self.record_tool_dispatch(&context.tool_call.id, &context.tool_call.name)
        {
            return Some(blocked_tool_result(reason));
        }

        // 第 11 周后半：权限层放行后、真正执行前做私有 git checkpoint（每 turn/目录
        // 最多一次）。只读工具与非 mutating 工具由 is_mutating_tool 过滤。
        self.checkpoint_before_mutating_tool(&context);
        if let Some(lease) = lease {
            self.begin_tool_provenance(&context, provenance_parent.as_deref(), lease)
                .await;
        }

        extension_result
    }

    /// Recheck the interruption repeat guard after a hook, extension, or approval
    /// rewrites arguments. Unchanged invocations were already checked and must not
    /// consume another unknown-operation attempt.
    fn recheck_rewritten_interruption_args(
        &self,
        context: &BeforeToolCallContext,
        guarded_args: &mut JsonValue,
    ) -> Option<BeforeToolCallResult> {
        let args = context.args.get();
        if args == *guarded_args {
            return None;
        }
        *guarded_args = args.clone();
        self.interrupted_repeat_block(&context.tool_call.name, &args)
            .map(blocked_tool_result)
    }

    async fn pre_tool_hook_with_safety_floor(
        &self,
        context: &BeforeToolCallContext,
    ) -> Result<bool, BeforeToolCallResult> {
        let request = self.tool_permission_request(&context.tool_call.name, context.args.get());
        if let Some(reason) = self.outer_tool_confinement_refusal(&request) {
            return Err(blocked_tool_result(reason));
        }
        if let Some(reason) = self.safety_floor_refusal(&request).await {
            self.record_touched_paths(&request);
            return Err(blocked_tool_result(reason));
        }
        self.run_pre_tool_hook(
            &context.tool_call.name,
            &context.tool_call.id,
            &context.args,
        )
        .await
    }

    async fn run_pre_tool_hook(
        &self,
        tool_name: &str,
        tool_call_id: &str,
        args: &ToolArguments,
    ) -> Result<bool, BeforeToolCallResult> {
        match self.pre_tool_use_hook(tool_name, tool_call_id, args).await {
            PreToolUseHookEffect::Block(result) => Err(result),
            PreToolUseHookEffect::Continue {
                allow,
                additional_context,
            } => {
                if let Some(text) = additional_context {
                    lock(&self.pending_hook_contexts)
                        .push(format!("<hook-context>{text}</hook-context>"));
                }
                Ok(allow)
            }
        }
    }

    /// mutating tool 前的 checkpoint 入口（continuity 关闭时是 no-op）。
    fn checkpoint_before_mutating_tool(&self, context: &BeforeToolCallContext) {
        let Some(continuity) = &self.continuity else {
            return;
        };
        let session_id = self.session_id();
        let turn_id = format!(
            "{session_id}:{}:{}",
            self.run_sequence.load(Ordering::SeqCst),
            self.turn_index.load(Ordering::SeqCst)
        );
        if let Some(crate::checkpoint::CheckpointOutcome::Created(metadata)) = continuity
            .checkpoint_before_tool(Path::new(&self.cwd), &turn_id, &context.tool_call.name)
        {
            self.queue_checkpoint_mapping(session_id, metadata, &context.tool_call);
        }
    }

    /// 为当前会话构造宿主签发的溯源上下文（绝不信任模型工具参数中的身份字段）。
    fn host_provenance_context(
        &self,
        tool_name: &str,
        tool_call_id: &str,
        parent_tool_call_id: Option<&str>,
    ) -> crate::provenance::ProvenanceContext {
        let session_id = self.session_id();
        let work_uid = self
            .active_work_id()
            .and_then(|work_id| self.known_work_uid(work_id))
            .or_else(|| {
                lock(&self.last_context_revision)
                    .as_ref()
                    .and_then(|revision| revision.work_uid.clone())
            });
        let run_id = self.active_work_run_id().unwrap_or_else(|| {
            format!("{session_id}:{}", self.run_sequence.load(Ordering::SeqCst))
        });
        let agent_id = match parent_tool_call_id {
            Some(parent) => format!("subagent:{parent}"),
            None => format!("session:{session_id}"),
        };
        crate::provenance::ProvenanceContext {
            space_id: None,
            session_id: Some(session_id),
            work_uid,
            run_id: Some(run_id),
            agent_id: Some(agent_id),
            task_id: None,
            workflow_node_id: None,
            tool_name: Some(tool_name.to_owned()),
            tool_call_id: Some(tool_call_id.to_owned()),
            decision_id: None,
            evidence_id: None,
            worktree_id: None,
        }
    }

    /// 获取当前工作区的溯源跟踪器；严格遵守 Ephemeral 零落盘约束。
    fn provenance_tracker_for(
        &self,
        workdir: &Path,
    ) -> Arc<crate::provenance::WorkspaceProvenanceTracker> {
        let persisted = self.with_session(SessionManager::is_persisted)
            && self.settings_manager.get_credentials_store()
                != kiana_config::settings::schema::CredentialsStoreMode::Ephemeral
            && !crate::provenance::is_ephemeral_env();
        let storage = persisted.then(|| {
            let state_dir = self
                .continuity
                .as_ref()
                .map(|continuity| continuity.options().state_dir.clone())
                .unwrap_or_else(|| self.settings_manager.agent_dir().join("continuity"));
            crate::provenance::FileProvenanceLedger::default_storage_path(&state_dir, workdir)
        });
        let session_id = self.session_id();
        let mut current = lock(&self.provenance_sink);
        if let Some(sink) = current.as_ref()
            && sink.session_id == session_id
            && sink.storage == storage
            && sink.tracker.workdir() == workdir
        {
            return sink.tracker.clone();
        }
        let tracker = match &storage {
            Some(path) => WorkspaceProvenanceTracker::new(workdir, path, true, Default::default()),
            None => WorkspaceProvenanceTracker::new_in_memory(workdir),
        };
        *current = Some(ProvenanceSink {
            session_id,
            storage,
            tracker: tracker.clone(),
        });
        tracker
    }

    /// 工具执行前的溯源快照钩子（远程工具不扫描本地目录）。
    async fn begin_tool_provenance(
        &self,
        context: &BeforeToolCallContext,
        parent_tool_call_id: Option<&str>,
        lease: &ToolHookLease,
    ) {
        if self.remote_tools.is_some() && self.tool_is_builtin(&context.tool_call.name) {
            return;
        }
        let workdir = self.bash_cwd_for_spawn();
        let tracker = self.provenance_tracker_for(&workdir);
        let identity = self.host_provenance_context(
            &context.tool_call.name,
            &context.tool_call.id,
            parent_tool_call_id,
        );
        let args = context.args.get();
        let name = context.tool_call.name.clone();
        if !crate::provenance::is_structured_file_tool(&name)
            && !crate::provenance::is_black_box_mutating_tool(&name)
        {
            return;
        }
        match tokio::task::spawn_blocking(move || {
            ToolCapture::start(tracker, &name, &args, identity)
        })
        .await
        {
            Ok(capture) => {
                lease.retain(capture);
            }
            Err(error) => kiana_config::logging::log(
                kiana_config::logging::LogLevel::Warn,
                "provenance",
                &format!("workspace capture failed: {error}"),
            ),
        }
    }

    // The matching guard retains the original workspace and identity even if
    // another session has become active before the result arrives.
    async fn finish_tool_provenance(
        context: &AfterToolCallContext,
        lease: Option<&ToolHookLease>,
    ) -> Vec<crate::provenance::FileProvenanceRecord> {
        let Some(lease) = lease
            .filter(|lease| lease.get::<ToolCapture>().is_some())
            .cloned()
        else {
            return Vec::new();
        };
        let (name, args, details, error) = (
            context.tool_call.name.clone(),
            context.args.clone(),
            context.result.details.clone(),
            context.is_error,
        );
        tokio::task::spawn_blocking(move || {
            lease
                .get::<ToolCapture>()
                .map(|capture| capture.finish(&name, &args, &details, error))
                .unwrap_or_default()
        })
        .await
        .unwrap_or_else(|error| {
            kiana_config::logging::log(
                kiana_config::logging::LogLevel::Warn,
                "provenance",
                &format!("workspace delta failed: {error}"),
            );
            Vec::new()
        })
    }

    /// 工具完成后记录账本与验收证据。关闭 continuity 时仍保留文件溯源。
    async fn record_tool_effects(
        &self,
        context: &AfterToolCallContext,
        lease: Option<&ToolHookLease>,
    ) {
        let provenance_records = Self::finish_tool_provenance(context, lease).await;
        let Some(continuity) = &self.continuity else {
            return;
        };
        let output = tool_result_text(&context.result.content);
        let workdir = self.bash_cwd_for_spawn();
        continuity.record_execution_with_receipt(
            &context.tool_call.name,
            context.args.clone(),
            output,
            receipt_status(context.is_error),
            |record| {
                if self.tool_is_builtin(&context.tool_call.name) {
                    match crate::receipt::ReceiptSigner::load_or_create(
                        &self.settings_manager.agent_dir(),
                    ) {
                        Ok(signer) => {
                            let session_id = self.session_id();
                            let receipt_context = crate::receipt::ReceiptContext::for_session(
                                &session_id,
                                &session_id,
                                &workdir,
                            );
                            record.sign(&signer, &receipt_context, &context.tool_call.id);
                        }
                        Err(error) => continuity
                            .push_diagnostic(format!("tool receipt signing failed: {error}")),
                    }
                }
            },
        );
        let black_box = self.tool_is_builtin(&context.tool_call.name)
            && !crate::provenance::is_structured_file_tool(&context.tool_call.name)
            && crate::provenance::is_black_box_mutating_tool(&context.tool_call.name);
        if context.is_error && !black_box {
            return;
        }
        if !context.is_error {
            self.record_write_ledger(continuity, &workdir, context, &provenance_records);
        }
        if black_box {
            let changes = observed_black_box_changes(&provenance_records);
            continuity.record_observed_tool_changes(&workdir, changes);
        }
    }

    fn record_write_ledger(
        &self,
        continuity: &crate::continuity::ContinuityRuntime,
        workdir: &Path,
        context: &AfterToolCallContext,
        provenance_records: &[crate::provenance::FileProvenanceRecord],
    ) {
        let mut ledger_paths = written_paths_from_args(&context.tool_call.name, &context.args);
        for extra in crate::provenance::extract_mutated_paths_from_args(
            &context.tool_call.name,
            &context.args,
        ) {
            if !ledger_paths.iter().any(|existing| existing == &extra) {
                ledger_paths.push(extra);
            }
        }
        for record in provenance_records {
            if record.source == crate::provenance::AttributionSource::RecordedTool
                && record.kind.is_mutation()
                && record.kind != crate::provenance::FileChangeKind::Delete
                && !ledger_paths.iter().any(|existing| existing == &record.path)
            {
                ledger_paths.push(record.path.clone());
            }
        }
        for relative in ledger_paths {
            let path = if Path::new(&relative).is_absolute() {
                PathBuf::from(&relative)
            } else {
                workdir.join(&relative)
            };
            continuity.record_agent_write(&workdir, &path);
        }
        if self.tool_is_builtin(&context.tool_call.name) {
            continuity.record_agent_removals(&workdir, &context.tool_call.name, &context.args);
        }
    }

    /// 工具是否可按“内建”分类。宿主通过 `base_tools_override` 接管的工具名不算内建：
    /// 授权决策不能只看名字，未经信任的覆盖实现不得继承内建工具特权。
    /// `internal_docs` 是扩展工厂注册的，只有确认来自内置扩展的注册才算内建；
    /// SDK/扩展注册的同名工具按普通自定义工具处理。
    fn tool_is_builtin(&self, tool_name: &str) -> bool {
        if self
            .base_tools_override
            .as_ref()
            .is_some_and(|overrides| overrides.contains_key(tool_name))
        {
            return false;
        }
        if tool_name == "internal_docs" {
            return lock(&self.bundled_extension_tools).contains(tool_name);
        }
        !lock(&self.custom_tool_names).contains(tool_name)
    }

    /// 按实际工具启动目录解析权限请求中的相对路径。
    pub(super) fn tool_permission_request(
        &self,
        tool_name: &str,
        args: JsonValue,
    ) -> PermissionRequest {
        let builtin = self.tool_is_builtin(tool_name);
        // A PM excerpt inherits every read rule, including paths marked
        // sensitive. The excerpt reader is bound to the original workspace.
        if builtin && tool_name == "peek_source" {
            return PermissionRequest::from_tool_call("read", &args, PathBuf::from(&self.cwd));
        }
        let shell_prefix = (builtin && tool_name == "bash")
            .then(|| self.settings_manager.get_shell_command_prefix())
            .flatten();
        let args = Self::tool_permission_args(tool_name, builtin, args, shell_prefix.as_deref());
        if let Some(remote) = self.remote_tools.as_ref().filter(|_| builtin) {
            let mut request =
                PermissionRequest::from_tool_call_with(tool_name, &args, remote.cwd(), true);
            if matches!(
                tool_name,
                "read" | "write" | "edit" | "ls" | "find" | "grep"
            ) {
                let path = args.get("path").and_then(JsonValue::as_str).unwrap_or(".");
                request.paths = vec![remote.permission_path(path)];
            }
            return request.with_remote();
        }
        let cwd = if builtin {
            kiana_extensions::current_cwd_override().unwrap_or_else(|| self.bash_cwd_for_spawn())
        } else {
            PathBuf::from(&self.cwd)
        };
        PermissionRequest::from_tool_call_with(tool_name, &args, cwd, builtin)
    }

    /// 权限层：`Allow` 放行，`Deny` 阻止，`Ask` 通过交互式 UI 确认（无 UI 时失败关闭）。
    async fn permission_before_tool_call(
        &self,
        context: &BeforeToolCallContext,
        hook_allowed: bool,
        signal: Option<&CancellationToken>,
    ) -> Option<BeforeToolCallResult> {
        let request = self.tool_permission_request(&context.tool_call.name, context.args.get());
        // `paths` 技能可见性也使用钩子改写后的权限请求，即使会话未启用权限引擎。
        self.record_touched_paths(&request);
        if let Some(reason) = self.outer_tool_confinement_refusal(&request) {
            return Some(blocked_tool_result(reason));
        }
        // ADR-005 Stage 1：凭据路径地板先于权限引擎，也先于“没有引擎”的早退。
        if let Some(reason) = self.safety_floor_refusal(&request).await {
            return Some(blocked_tool_result(reason));
        }
        let Some(engine) = lock(&self.permissions).clone() else {
            return self
                .space_no_engine_refusal(&request)
                .map(blocked_tool_result);
        };
        crate::agent_session::network_approval::refresh_project_domains(self, &engine);
        self.refusal_for(
            &engine,
            &request,
            hook_allowed,
            Some((&context.tool_call.id, &context.args)),
            signal,
        )
        .await
        .map(blocked_tool_result)
    }

    /// 运行期切换权限模式。
    ///
    /// 引擎尚未启用时新建一个（默认使用会话 cwd 作为工作区根）；这样 CLI 的
    /// `--permission-mode` 不依赖 settings 必须存在。
    pub(super) fn set_permission_mode(&self, mode: PermissionMode) {
        let _workspace_edit = lock(&self.workspace_edit_lock);
        // 先取额外根再锁 permissions，避免与 `add_permission_directory` 的锁顺序相反。
        let additional = lock(&self.additional_writable_roots).clone();
        let created = {
            let mut guard = lock(&self.permissions);
            match guard.as_ref() {
                Some(engine) => {
                    engine.set_mode(mode);
                    None
                }
                None => {
                    let mut policy = PermissionPolicy::new(mode, self.workspace_execution_cwd());
                    policy.workspace_roots.extend(additional);
                    let engine = Arc::new(PermissionEngine::new(policy));
                    *guard = Some(Arc::clone(&engine));
                    Some(engine)
                }
            }
        };
        // 记忆写入门禁在 Core::new 时可能因为权限层未启用而拿到 deny-all；CLI 的
        // `--permission-mode` 到此时才创建引擎，必须同步接线。
        if let Some(engine) = created
            && let Some(memory) = self.active_memory()
        {
            memory.enable_permission_gate(engine, &self.cwd);
        }
        // 工具定义的写入门禁与 bash 沙箱共用执行策略，切换权限模式时一起刷新。
        self.refresh_execution_policy_and_tools();
    }

    /// 替换全部权限规则。
    pub(super) fn set_permission_rules(&self, rules: Vec<PermissionRule>) {
        // settings/env 明确关闭权限层时，只有 `set_permission_mode` 可以重新启用；
        // 规则注入不能顺手把引擎带回来。
        let _workspace_edit = lock(&self.workspace_edit_lock);
        if self.permissions_disabled && lock(&self.permissions).is_none() {
            return;
        }
        let additional = lock(&self.additional_writable_roots).clone();
        let mut created: Option<Arc<PermissionEngine>> = None;
        {
            let mut guard = lock(&self.permissions);
            match guard.as_ref() {
                Some(engine) => engine.set_rules(rules),
                None => {
                    let mut policy = PermissionPolicy::new(
                        PermissionMode::Default,
                        self.workspace_execution_cwd(),
                    );
                    policy.workspace_roots.extend(additional);
                    policy.rules = rules;
                    let engine = Arc::new(PermissionEngine::new(policy));
                    created = Some(Arc::clone(&engine));
                    *guard = Some(engine);
                }
            }
        }
        // 与 `set_permission_mode` 一致：权限层在 `Core::new` 之后才由规则创建时，
        // 记忆写入门禁仍指向 deny-all，必须重新接线。
        if let Some(engine) = created
            && let Some(memory) = self.active_memory()
        {
            memory.enable_permission_gate(engine, &self.cwd);
        }
        self.refresh_execution_policy_and_tools();
    }

    /// 追加权限规则（不覆盖 settings/env 已有的规则）。
    pub(super) fn add_permission_rules(&self, rules: impl IntoIterator<Item = PermissionRule>) {
        let rules: Vec<PermissionRule> = rules.into_iter().collect();
        if rules.is_empty() {
            return;
        }
        let _workspace_edit = lock(&self.workspace_edit_lock);
        if self.permissions_disabled && lock(&self.permissions).is_none() {
            return;
        }
        let additional = lock(&self.additional_writable_roots).clone();
        let mut created: Option<Arc<PermissionEngine>> = None;
        {
            let mut guard = lock(&self.permissions);
            match guard.as_ref() {
                Some(engine) => engine.add_rules(rules),
                None => {
                    let mut policy = PermissionPolicy::new(
                        PermissionMode::Default,
                        self.workspace_execution_cwd(),
                    );
                    policy.workspace_roots.extend(additional);
                    policy.rules = rules;
                    let engine = Arc::new(PermissionEngine::new(policy));
                    created = Some(Arc::clone(&engine));
                    *guard = Some(engine);
                }
            }
        }
        if let Some(engine) = created
            && let Some(memory) = self.active_memory()
        {
            memory.enable_permission_gate(engine, &self.cwd);
        }
        self.refresh_execution_policy_and_tools();
    }

    /// 追加一个可写工作区根（CLI `--add-dir`）。
    pub(super) fn add_permission_directory(&self, path: impl Into<PathBuf>) {
        self.add_permission_directories([path.into()]);
    }

    /// 批量追加可写工作区根；只触发一次工具重建。
    pub(super) fn add_permission_directories(&self, paths: impl IntoIterator<Item = PathBuf>) {
        // 相对路径统一按会话 cwd 解析：权限引擎用会话 cwd，而沙箱的
        // `canonical_or_lexical` 用进程 cwd；不归一化时两层会指向不同目录。
        let cwd = Path::new(&self.cwd);
        let mut normalized: Vec<PathBuf> = Vec::new();
        for path in paths {
            let path = if path.is_absolute() {
                path
            } else {
                cwd.join(path)
            };
            if !normalized.contains(&path) {
                normalized.push(path);
            }
        }
        if normalized.is_empty() {
            return;
        }
        let _workspace_edit = lock(&self.workspace_edit_lock);
        let mut changed = false;
        {
            let mut extra = lock(&self.additional_writable_roots);
            for path in &normalized {
                if !extra.contains(path) {
                    extra.push(path.clone());
                    changed = true;
                }
            }
        }
        {
            let guard = lock(&self.permissions);
            if let Some(engine) = guard.as_ref() {
                for path in &normalized {
                    engine.add_workspace_root(path.clone());
                }
            }
            // 权限层关闭时不创建引擎（那等于重新启用）；额外根由
            // `refresh_execution_policy` 直接并入沙箱策略。
        }
        if !changed {
            return;
        }
        // addDirs 只在 workspace-write 策略下改变可写根；README 的 `--add-dir` 语义
        // 要求工具立即看到新的根，所以同样重建定义。
        self.refresh_execution_policy_and_tools();
    }

    /// 显式允许当前会话的沙箱读取单个宿主路径（例如超大 stdin 的临时文件）。
    pub(super) fn add_sandbox_readable_path(&self, path: impl Into<PathBuf>) {
        let path = path.into();
        let path = if path.is_absolute() {
            path
        } else {
            Path::new(&self.cwd).join(path)
        };
        let _workspace_edit = lock(&self.workspace_edit_lock);
        {
            let mut readable = lock(&self.additional_readable_paths);
            if readable.contains(&path) {
                return;
            }
            readable.push(path);
        }
        self.refresh_execution_policy_and_tools();
    }

    /// 为父会话和子代理派生权限检查参数，执行器继续使用原始参数。
    pub(crate) fn tool_permission_args(
        tool_name: &str,
        builtin: bool,
        mut args: JsonValue,
        shell_prefix: Option<&str>,
    ) -> JsonValue {
        // 权限层只信任自己派生的路径：任何来自模型/客户端的
        // `kiana_permission_paths` 都先删除；apply_patch 分支会从补丁重新注入。
        if let Some(object) = args.as_object_mut() {
            object.remove(PERMISSION_PATHS_ARG);
        }
        if builtin
            && tool_name == "bash"
            && let Some(prefix) = shell_prefix
            && !prefix.is_empty()
        {
            return with_shell_command_prefix(&args, prefix);
        }
        if builtin && tool_name == "apply_patch" {
            return with_apply_patch_permission_paths(args);
        }
        args
    }

    /// 直接执行 bash（`execute_bash` / RPC `user_bash`）的权限检查。
    ///
    /// 返回拒绝/未确认时的提示文本。
    pub(super) async fn bash_refusal(&self, command: &str, cwd: &Path) -> Option<String> {
        if self.side_active() {
            return Some(side::SIDE_TOOLS_DENIED.to_string());
        }
        let args = serde_json::json!({"command": command});
        let request = PermissionRequest::from_tool_call("bash", &args, cwd);
        if let Some(reason) = self.confinement_refusal(&request) {
            return Some(reason);
        }
        if let Some(reason) = self.bash_sandbox_disabled_refusal(&request) {
            return Some(reason);
        }
        if let Some(reason) = self.safety_floor_refusal(&request).await {
            return Some(reason);
        }
        let Some(engine) = lock(&self.permissions).clone() else {
            return self.space_no_engine_refusal(&request);
        };
        crate::agent_session::network_approval::refresh_project_domains(self, &engine);
        self.refusal_for(&engine, &request, false, None, None).await
    }

    /// 在拒绝原因后追加 `PermissionDenied` hook 的提示；hook 不能把拒绝改成允许。
    pub(super) async fn permission_denied_message(
        &self,
        request: &PermissionRequest,
        reason: String,
    ) -> String {
        let Some(outcome) = self
            .permission_denied_hook(&request.tool_name, &request.args, &reason)
            .await
        else {
            return reason;
        };
        let mut message = reason;
        if outcome.retry == Some(true) {
            message.push_str(
                "\nA PermissionDenied hook indicates this action may be retried once with different arguments.",
            );
        }
        for feedback in outcome.model_feedback {
            message.push('\n');
            message.push_str(&feedback);
        }
        message
    }

    /// ADR-005 Stage 1 安全地板：凭据路径先于权限引擎与会话批准拒绝。
    ///
    /// 显式 `bypass` 模式是用户关闭全部检查的授权；没有权限引擎的默认会话仍受地板
    /// 保护。地板的拒绝同样运行 `PermissionDenied` hook 并写结构化审计。
    async fn safety_floor_refusal(&self, request: &PermissionRequest) -> Option<String> {
        let allow_bypass = lock(&self.permissions)
            .as_ref()
            .is_some_and(|engine| engine.mode().is_bypass());
        let roots = self.bash_cwd_roots();
        let reason = kiana_policy::request_floor_denial(request, &roots, allow_bypass)?;
        self.report_permission_denial(request, "safety-floor", &reason)
            .await;
        Some(self.permission_denied_message(request, reason).await)
    }

    pub(super) async fn report_permission_denial(
        &self,
        request: &PermissionRequest,
        source: &str,
        reason: &str,
    ) {
        self.report_permission_denial_with_target(
            request,
            source,
            reason,
            Some(request.target_summary()),
        )
        .await;
    }

    async fn report_permission_denial_with_target(
        &self,
        request: &PermissionRequest,
        source: &str,
        reason: &str,
        target: Option<String>,
    ) {
        self.record_permission_denial_event(request, reason, target);
        self.record_permission_audit(request, source, reason).await;
    }

    fn record_permission_denial_event(
        &self,
        request: &PermissionRequest,
        reason: &str,
        target: Option<String>,
    ) {
        {
            let denial = PermissionDenial {
                tool_name: request.tool_name.clone(),
                reason: reason.to_owned(),
                target: target.clone().unwrap_or_default(),
            };
            let mut state = lock(&self.invocation);
            if !state.permission_denials.contains(&denial) {
                state.permission_denials.push(denial);
            }
        }
        self.emit(AgentSessionEvent::PermissionDenied {
            tool_name: request.tool_name.clone(),
            reason: reason.to_owned(),
            target: target.unwrap_or_else(|| request.target_summary()),
        });
    }

    /// 追加一条结构化权限审计记录（best effort；失败只写诊断）。
    async fn record_permission_audit(
        &self,
        request: &PermissionRequest,
        source: &str,
        reason: &str,
    ) {
        let Some(session_file) = lock(&self.session_manager)
            .get_session_file()
            .map(PathBuf::from)
        else {
            return;
        };
        let record = serde_json::json!({
            "timestampMs": now_ms(),
            "sessionId": self.session_id(),
            "toolName": request.tool_name,
            "action": request.action.as_str(),
            "decision": "deny",
            "source": source,
            "reason": reason,
            "target": request.target_summary(),
            "argsSummary": request.redacted_args_summary(),
        });
        crate::permission_audit::append_async(session_file, record).await;
    }

    pub(super) fn tool_permission_decision(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
    ) -> PermissionDecision {
        // 活动技能的规则在权限引擎内评估，MCP annotations 再应用工具提示。
        let decision = match lock(&self.skill_tool).as_ref() {
            Some(tool) => {
                let now = now_utc();
                tool.activations().prune_expired(now);
                evaluate_with_activations(engine, tool.activations(), request, now)
            }
            None => engine.evaluate(request),
        };
        let decision = if request.action == kiana_policy::ActionKind::Mcp {
            let annotations = self.tool_annotations(&request.tool_name);
            let explicit_deny = engine.policy().rules.iter().any(|rule| {
                rule.decision() == kiana_policy::RuleDecision::Deny && rule.matches(request)
            });
            engine.enforce_prompt_policy(apply_mcp_annotations(
                annotations.as_ref(),
                engine.mode(),
                decision,
                explicit_deny,
            ))
        } else {
            decision
        };
        self.space_decision(engine, request, decision)
    }

    async fn permission_refusal_inner(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        decision: PermissionDecision,
        tool_call: Option<(&str, &ToolArguments)>,
        signal: Option<&CancellationToken>,
    ) -> Option<String> {
        let refusal = match decision {
            PermissionDecision::Allow { .. } => None,
            PermissionDecision::Deny { reason } => {
                self.report_permission_denial(request, "policy", &reason)
                    .await;
                Some(reason)
            }
            PermissionDecision::Ask { prompt, reason } => {
                let call_id = tool_call.map(|(id, _)| id);
                if let Some(id) = call_id
                    && let Err(error) = self.record_approval_wait(id, "begin")
                {
                    return Some(error);
                }
                let outcome = self
                    .ask_tool_permission(engine, request, prompt, reason, tool_call, signal)
                    .await;
                if let Some(id) = call_id
                    && let Err(error) = self.record_approval_wait(id, "end")
                    && outcome.is_none()
                {
                    return Some(error);
                }
                return outcome;
            }
        }?;
        Some(self.permission_denied_message(request, refusal).await)
    }

    /// 扩展层的 `tool_call` 钩子。
    async fn extension_before_tool_call(
        &self,
        context: &BeforeToolCallContext,
        parent_tool_call_id: Option<String>,
    ) -> Option<BeforeToolCallResult> {
        let runner = self.runner()?;
        if !runner.has_handlers("tool_call") {
            return None;
        }
        let input = context.args.get();
        let input = if input.is_object() {
            input
        } else {
            serde_json::Value::Object(Default::default())
        };
        let mut value = serde_json::json!({
            "type": "tool_call",
            "toolName": &context.tool_call.name,
            "toolCallId": &context.tool_call.id,
            "input": input,
        });
        if let Some(parent) = &parent_tool_call_id
            && let Some(object) = value.as_object_mut()
        {
            object.insert(
                "parentToolCallId".to_string(),
                serde_json::Value::String(parent.clone()),
            );
        }
        let mut event = tool_call_event_from_json(value)?;
        match runner.emit_tool_call(&mut event).await {
            Ok(result) => {
                // handler 的就地修改写回共享参数（TS 的 event.input 就是同一个对象）。
                if let Ok(serde_json::Value::Object(object)) = serde_json::to_value(&event)
                    && let Some(input) = object.get("input")
                {
                    context.args.set(input.clone());
                }
                result.map(|result| BeforeToolCallResult {
                    block: result.block,
                    reason: result.reason,
                    terminate: result.terminate,
                })
            }
            // TS `_beforeToolCall`：Error 实例原样 rethrow（agent-loop 取 `err.message`），
            // 只有非 Error 的抛出值才加 "Extension failed, blocking execution: " 前缀。
            Err(error) => Some(BeforeToolCallResult {
                block: Some(true),
                reason: Some(match &error {
                    kiana_extensions::runner::DispatchError::Js { message, .. }
                        if js_thrown_value_is_error(&error) =>
                    {
                        message.clone()
                    }
                    other => format!("Extension failed, blocking execution: {}", other.message()),
                }),
                terminate: Some(false),
            }),
        }
    }

    pub(super) async fn after_tool_call(
        &self,
        context: AfterToolCallContext,
        parent_tool_call_id: Option<String>,
        lease: Option<&ToolHookLease>,
    ) -> Option<AfterToolCallResult> {
        // 第 11 周后半：先按运行时看到的完整结果采集验收证据并记录 agent 写入，
        // 再做 PostToolUse / 扩展钩子（钩子只影响反馈，不能撤销副作用）。
        self.record_tool_effects(&context, lease).await;
        // PostToolUse / PostToolUseFailure：在扩展 `tool_result` 之前看到执行结果，
        // 其结果只做反馈合并（不能撤销已执行的副作用）。
        let post_hook = self
            .post_tool_use_hook(
                &context.tool_call.name,
                &context.tool_call.id,
                &context.args,
                &context.result,
                context.is_error,
            )
            .await;
        let runner = self.runner();
        let hook_result = match &runner {
            Some(runner) if runner.has_handlers("tool_result") => {
                let value = tool_result_payload(&context, parent_tool_call_id);
                match tool_result_event_from_json(value) {
                    Some(event) => runner.emit_tool_result(event).await.ok().flatten(),
                    None => None,
                }
            }
            _ => None,
        };

        let mut content = match &hook_result {
            Some(result) => match &result.content {
                kiana_ext_api::events::OptionalPatch::Value(content) => content.clone(),
                _ => context.result.content.clone(),
            },
            None => context.result.content.clone(),
        };
        let (post_hook_denied, post_hook_terminate, feedback) =
            self.post_tool_hook_feedback(post_hook);
        let hook_added = feedback.is_some();
        content.extend(feedback.map(text_content));
        let report_check = self.report_basis_check(&context);
        let report_message = report_check
            .as_ref()
            .and_then(ReportBasisCheck::model_message);
        let report_added = report_message.is_some();
        content.extend(report_message.map(text_content));
        let resize_options = self
            .limits_model()
            .and_then(|model| model.input_limits)
            .and_then(|limits| limits.images)
            .and_then(|images| images.resize);
        let normalized = kiana_core::image_process::normalize_tool_result_images(
            &content,
            Some(
                kiana_core::image_process::NormalizeToolResultImagesOptions {
                    auto_resize_images: Some(self.settings_manager.get_image_auto_resize()),
                    resize_options,
                },
            ),
        );
        let changed = matches!(normalized, std::borrow::Cow::Owned(_));
        if hook_result.is_none()
            && !changed
            && !hook_added
            && !post_hook_denied
            && !post_hook_terminate
            && report_check.is_none()
        {
            return None;
        }
        let content_patch =
            hook_result.is_some() || changed || hook_added || post_hook_denied || report_added;
        let normalized = normalized.into_owned();
        let mut patch = AfterToolCallResult {
            content: content_patch.then_some(normalized),
            details: hook_result
                .as_ref()
                .and_then(|result| match &result.details {
                    kiana_ext_api::events::OptionalPatch::Value(value) => Some(value.clone()),
                    _ => None,
                }),
            structured_content: match &hook_result {
                Some(result) => match &result.structured_content {
                    kiana_ext_api::events::OptionalPatch::Value(value) => Some(value.clone()),
                    _ => None,
                },
                None => context.result.structured_content.clone(),
            },
            is_error: Some(
                hook_result
                    .as_ref()
                    .and_then(|result| match &result.is_error {
                        kiana_ext_api::events::OptionalPatch::Value(value) => Some(*value),
                        // TS `hookResult?.isError ?? isError`：null 与缺省都回退到执行结果。
                        _ => None,
                    })
                    .unwrap_or(context.is_error)
                    || post_hook_denied,
            ),
            usage: hook_result.as_ref().and_then(|result| match &result.usage {
                kiana_ext_api::events::OptionalPatch::Value(value) => Some(value.clone()),
                _ => None,
            }),
            terminate: post_hook_terminate.then_some(true),
        };
        if let Some(check) = &report_check {
            apply_report_basis_patch(&context, check, &mut patch);
        }
        self.archive_hook_patch(&context.tool_call.name, &mut patch)
            .await;
        Some(patch)
    }

    /// 对当前激活技能声明的报表口径做离线复验；没有匹配声明时返回 `None`。
    fn report_basis_check(&self, context: &AfterToolCallContext) -> Option<ReportBasisCheck> {
        if context.is_error {
            return None;
        }
        let Some(tool) = lock(&self.skill_tool).clone() else {
            return None;
        };
        let active: HashSet<String> = tool
            .active_activations(now_utc())
            .into_iter()
            .map(|activation| activation.skill_name)
            .collect();
        if active.is_empty() {
            return None;
        }
        let tool_name = context.tool_call.name.as_str();
        let structured = context.result.structured_content.as_ref();
        let mut consistent = false;
        let mut insufficient = None;
        for definition in tool.definitions() {
            let Some(basis) =
                definition.metadata.report_basis.as_ref().filter(|basis| {
                    active.contains(definition.name()) && basis.applies_to(tool_name)
                })
            else {
                continue;
            };
            let check = basis.check_tool_result(structured);
            if check.pending_review() {
                return Some(check);
            }
            if check.status() == "equation_consistent" {
                consistent = true;
            } else if insufficient.is_none() {
                insufficient = Some(check);
            }
        }
        consistent
            .then_some(ReportBasisCheck::EquationConsistent)
            .or(insufficient)
    }

    fn post_tool_hook_feedback(
        &self,
        outcome: Option<HookOutcome>,
    ) -> (bool, bool, Option<String>) {
        let Some(outcome) = outcome else {
            return (false, false, None);
        };
        let mut text = String::new();
        let mut append = |part: &str| {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(part);
        };
        let denied = outcome.is_denied();
        if denied && let Some(reason) = outcome.blocking_error() {
            append(reason);
        }
        for feedback in &outcome.model_feedback {
            append(feedback);
        }
        if let Some(context) = outcome.additional_context_xml() {
            append(&format!("<hook-context>{context}</hook-context>"));
        }
        // 工具的副作用已经发生，stopReason 只影响反馈与是否继续运行。
        let terminate = !outcome.continue_execution;
        if terminate {
            append(
                outcome
                    .stop_reason
                    .as_deref()
                    .unwrap_or("Execution was stopped by a PostToolUse hook"),
            );
            self.agent_run_abort_requested.store(true, Ordering::SeqCst);
        }
        (denied, terminate, (!text.is_empty()).then_some(text))
    }
}

struct DirectToolPermission {
    task: tokio::task::Id,
    core_id: usize,
    tool_name: String,
    args: JsonValue,
}

thread_local! {
    static DIRECT_TOOL_PERMISSION: std::cell::RefCell<Option<DirectToolPermission>> =
        const { std::cell::RefCell::new(None) };
}

pub(super) fn wrap_registered_tools(
    registered_tools: &[RegisteredTool],
    runner: &Arc<ExtensionRunner>,
) -> Vec<AgentTool> {
    registered_tools
        .iter()
        .map(|registered| {
            let tool = kiana_extensions::wrapper::wrap_registered_tool(registered, runner);
            if registered.source_info.path.starts_with(BUILTIN_PATH_PREFIX) {
                wrap_direct_tool_hooks(tool)
            } else {
                tool
            }
        })
        .collect()
}

pub(super) fn bridge_custom_tool_execute(tool: AgentTool) -> AgentTool {
    wrap_direct_tool_hooks(tool_bridge::bridge_custom_tool_execute(tool))
}

fn wrap_direct_tool_hooks(mut tool: AgentTool) -> AgentTool {
    tool.execute = Arc::new(DirectToolHookExecute {
        tool_name: tool.name.clone(),
        inner: tool.execute,
    });
    tool
}

struct DirectToolHookExecute {
    tool_name: String,
    inner: Arc<dyn AgentToolExecute>,
}

impl AgentToolExecute for DirectToolHookExecute {
    fn concurrency_safety(&self, params: &JsonValue) -> Option<ConcurrencySafety> {
        self.inner.concurrency_safety(params)
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            let core_id = DIRECT_TOOL_PERMISSION.with(|slot| {
                let task = tokio::task::try_id()?;
                if slot.borrow().as_ref().is_some_and(|permit| {
                    permit.task == task
                        && permit.tool_name == self.tool_name
                        && permit.args == params
                }) {
                    return slot.take().map(|permit| permit.core_id);
                }
                None
            });
            let Some(core_id) = core_id else {
                return self
                    .inner
                    .execute(tool_call_id, params, signal, on_update)
                    .await;
            };
            let cwd = kiana_extensions::current_cwd_override();
            let tool_name = self.tool_name.clone();
            let id = tool_call_id.to_owned();
            let inner = Arc::clone(&self.inner);
            let signal = signal.cloned();
            let run = async move {
                let Some(core) = lookup_core(core_id) else {
                    return Err(direct_tool_error("Session is disposed".to_string()));
                };
                core.execute_direct_tool_with_hooks(
                    &tool_name,
                    &id,
                    params,
                    &*inner,
                    signal.as_ref(),
                    on_update,
                )
                .await
            };
            dispatch_local_abortable(async move {
                match cwd {
                    Some(cwd) => kiana_extensions::with_cwd_override(cwd, run).await,
                    None => run.await,
                }
            })
            .await
            .unwrap_or_else(|error| Err(direct_tool_error(error.to_string())))
        })
    }
}

impl Core {
    async fn execute_direct_tool_with_hooks(
        &self,
        tool_name: &str,
        tool_call_id: &str,
        params: JsonValue,
        inner: &dyn AgentToolExecute,
        signal: Option<&CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        if self.side_active() {
            return Err(direct_tool_error(side::SIDE_TOOLS_DENIED.to_string()));
        }
        let args = ToolArguments::new(params.clone());
        let allow = self
            .run_pre_tool_hook(tool_name, tool_call_id, &args)
            .await
            .map_err(|result| {
                direct_tool_error(
                    result
                        .reason
                        .unwrap_or_else(|| "Tool execution was blocked".to_string()),
                )
            })?;
        let args = args.get();
        if args != params
            && let Some(reason) = self
                .direct_tool_permission_refusal(tool_name, args.clone(), allow, None)
                .await
        {
            return Err(direct_tool_error(reason));
        }
        if let Some(reason) = self.workspace_tool_confinement_refusal(tool_name, args.clone()) {
            return Err(direct_tool_error(reason));
        }
        if signal.is_some_and(CancellationToken::is_cancelled) {
            return Err(direct_tool_error("Operation aborted".to_string()));
        }
        let mut executed = inner
            .execute(tool_call_id, args.clone(), signal, on_update)
            .await;
        let failed;
        let (result, is_error) = match &executed {
            Ok(result) => (result, result.is_error.unwrap_or(false)),
            Err(error) => {
                failed = AgentToolResult {
                    content: vec![text_content(error.message.clone())],
                    details: JsonValue::Null,
                    structured_content: None,
                    usage: None,
                    is_error: Some(true),
                    terminate: None,
                };
                (&failed, true)
            }
        };
        let outcome = self
            .post_tool_use_hook(tool_name, tool_call_id, &args, result, is_error)
            .await;
        let (denied, terminate, feedback) = self.post_tool_hook_feedback(outcome);
        match &mut executed {
            Ok(result) => {
                if denied {
                    result.is_error = Some(true);
                }
                if terminate {
                    result.terminate = Some(true);
                }
                result.content.extend(feedback.map(text_content));
            }
            Err(error) => {
                if let Some(text) = feedback {
                    error.message.push('\n');
                    error.message.push_str(&text);
                }
            }
        }
        executed
    }
}

fn apply_report_basis_patch(
    context: &AfterToolCallContext,
    check: &ReportBasisCheck,
    patch: &mut AfterToolCallResult,
) {
    let base = patch
        .details
        .take()
        .unwrap_or_else(|| context.result.details.clone());
    patch.details = Some(details_with_report_basis(base, check));
    if patch.structured_content.is_none() {
        patch.structured_content = context.result.structured_content.clone();
    }
}

fn details_with_report_basis(base: JsonValue, check: &ReportBasisCheck) -> JsonValue {
    let mut object = match base {
        JsonValue::Object(object) => object,
        JsonValue::Null => serde_json::Map::new(),
        other => {
            let mut object = serde_json::Map::new();
            object.insert("originalDetails".to_string(), other);
            object
        }
    };
    object.insert("reportBasisCheck".to_string(), check.details());
    JsonValue::Object(object)
}

fn direct_tool_error(message: String) -> AgentToolError {
    AgentToolError {
        message,
        name: None,
        stack: None,
    }
}

/// Changes a black-box tool call may claim in the restore ledger. Only records the
/// tracker attributed to this call count: `UnknownConcurrent` belongs to a concurrent
/// actor, so recording it would make this session's checkpoints treat someone else's
/// writes as agent writes.
pub(super) fn observed_black_box_changes(
    records: &[crate::provenance::FileProvenanceRecord],
) -> Vec<(crate::provenance::FileChangeKind, String, Option<String>)> {
    use crate::provenance::{AttributionSource, FileChangeKind};
    records
        .iter()
        .filter_map(|record| {
            if !matches!(record.source, AttributionSource::RecordedTool)
                || !matches!(
                    record.kind,
                    FileChangeKind::Create | FileChangeKind::Modify | FileChangeKind::Delete
                )
            {
                return None;
            }
            Some((
                record.kind,
                record.path.clone(),
                record.before_sha256.clone(),
            ))
        })
        .collect()
}

fn tool_result_payload(
    context: &AfterToolCallContext,
    parent_tool_call_id: Option<String>,
) -> JsonValue {
    let mut value = serde_json::json!({
        "type": "tool_result",
        "toolName": context.tool_call.name,
        "toolCallId": context.tool_call.id,
        "input": context.args,
        "content": context.result.content,
        "isError": context.is_error,
    });
    if let Some(object) = value.as_object_mut() {
        if let Some(parent) = &parent_tool_call_id {
            object.insert(
                "parentToolCallId".to_string(),
                serde_json::Value::String(parent.clone()),
            );
        }
        if !context.result.details.is_null() {
            object.insert("details".to_string(), context.result.details.clone());
        }
        if let Some(structured) = &context.result.structured_content {
            object.insert("structuredContent".to_string(), structured.clone());
        }
        if let Some(usage) = &context.result.usage {
            object.insert(
                "usage".to_string(),
                serde_json::to_value(usage).unwrap_or(serde_json::Value::Null),
            );
        }
    }
    value
}
