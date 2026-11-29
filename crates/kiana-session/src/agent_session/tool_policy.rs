//! 处理工具调用前后的 hook、扩展回调、权限判定与审计。
//! 会话工具执行流程和权限配置入口使用这里的方法。

use super::*;
use kiana_agent_core::types::{
    AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
    ToolArguments,
};
use kiana_headless_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_headless_protocol::result::PermissionDenial;

impl Core {
    // -- 工具钩子 -----------------------------------------------------------

    /// 先检查原始参数的安全地板，再运行 PreToolUse、扩展回调和最终权限判断。
    ///
    /// 顺序很重要：hook 与扩展都可以改写 `args`，权限层必须看到最终参数；任何一层的
    /// deny 都优先，hook 的 `Allow` 不能跳过权限判断。
    pub(super) async fn before_tool_call(
        &self,
        context: BeforeToolCallContext,
        parent_tool_call_id: Option<String>,
    ) -> Option<BeforeToolCallResult> {
        if self.side_active() {
            return Some(blocked_tool_result(side::SIDE_TOOLS_DENIED.to_string()));
        }
        let request = self.tool_permission_request(&context.tool_call.name, context.args.get());
        if let Some(reason) = self.safety_floor_refusal(&request).await {
            self.record_touched_paths(&request);
            return Some(blocked_tool_result(reason));
        }
        let hook_allow = match self
            .run_pre_tool_hook(
                &context.tool_call.name,
                &context.tool_call.id,
                &context.args,
            )
            .await
        {
            Ok(allow) => allow,
            Err(result) => return Some(result),
        };

        let extension_result = self
            .extension_before_tool_call(&context, parent_tool_call_id)
            .await;
        if extension_result
            .as_ref()
            .is_some_and(|result| result.block == Some(true))
        {
            return extension_result;
        }

        if let Some(result) = self.permission_before_tool_call(&context, hook_allow).await {
            return Some(result);
        }

        // 第 11 周后半：权限层放行后、真正执行前做私有 git checkpoint（每 turn/目录
        // 最多一次）。只读工具与非 mutating 工具由 is_mutating_tool 过滤。
        self.checkpoint_before_mutating_tool(&context);

        extension_result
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

    /// 工具完成后的账本与验收采集（continuity 关闭时是 no-op）。
    fn record_tool_effects(&self, context: &AfterToolCallContext) {
        let Some(continuity) = &self.continuity else {
            return;
        };
        let output = tool_result_text(&context.result.content);
        continuity.record_execution(
            &context.tool_call.name,
            context.args.clone(),
            output,
            receipt_status(context.is_error),
        );
        if context.is_error {
            return;
        }
        // 只对能枚举路径的文件工具记 ledger；bash 的任意写入无法枚举。
        let workdir = self.bash_cwd_for_spawn();
        for relative in written_paths_from_args(&context.tool_call.name, &context.args) {
            let path = if Path::new(&relative).is_absolute() {
                PathBuf::from(&relative)
            } else {
                workdir.join(&relative)
            };
            continuity.record_agent_write(&workdir, &path);
        }
    }

    /// 把待投递的后台任务 terminal 通知转成下一轮请求里的自定义消息。
    ///
    /// 通知来自 durable journal 的进程内投递队列（见 `background::durable`）；这里取走
    /// 后由 agent 的 MessageEnd 持久化为 `kiana.background-task` 自定义条目，因此父会话
    /// 之后的轮次仍能在 canonical 里看到它。
    pub(super) fn take_background_notification_messages(&self) -> Vec<CustomMessage> {
        if self.side_active() {
            return Vec::new();
        }
        let Some(continuity) = &self.continuity else {
            return Vec::new();
        };
        let notifications = continuity.take_background_notifications(&self.session_id());
        let mut hook_inputs = Vec::with_capacity(notifications.len());
        let messages = notifications
            .into_iter()
            .map(|notification| {
                let summary = match (&notification.reason, notification.exit_code) {
                    (Some(reason), _) => reason.clone(),
                    (None, Some(code)) => format!("exit code {code}"),
                    (None, None) => "no reason recorded".to_string(),
                };
                // `content` 必须是字符串：custom-role 投影把非 string/array 内容
                // 转成空 user turn，模型只看到一条空消息。结构化字段放进 details，
                // ack 也从 details 读取。
                let status = notification.status.as_str();
                let truncated = if notification.output_truncated {
                    ", truncated"
                } else {
                    ""
                };
                let content = format!(
                    "Background task {} finished: status={status}, summary={summary}, output={} ({} bytes{truncated}).",
                    notification.task_id, notification.output_path, notification.output_bytes,
                );
                hook_inputs.push(self.hook_input(HookEvent::Notification).with_notification(
                    "background_task_completed",
                    content.clone(),
                    "Background task finished",
                ));
                CustomMessage {
                    role: kiana_session_core::messages::CustomRole::Custom,
                    custom_type: "kiana.background-task".to_string(),
                    content: serde_json::Value::String(content),
                    display: true,
                    details: Some(serde_json::json!({
                        "taskId": notification.task_id,
                        "terminalSeq": notification.terminal_seq,
                        "status": status,
                        "reason": notification.reason,
                        "exitCode": notification.exit_code,
                        "outputPath": notification.output_path,
                        "outputBytes": notification.output_bytes,
                        "outputTruncated": notification.output_truncated,
                        "summary": summary,
                        "parentSessionId": notification.parent_session_id,
                        "parentTurnId": notification.parent_turn_id,
                        "tool": notification.tool,
                    })),
                    timestamp: now_ms() as f64,
                }
            })
            .collect();
        if !hook_inputs.is_empty() {
            // 只为本次取走的通知派发 hook，模型消息的投递与确认照常进行。
            self.spawn_notification_hooks(hook_inputs);
        }
        messages
    }

    /// `kiana.background-task` 自定义消息落盘后确认对应的 durable 投递。
    pub(super) fn ack_background_notification_message(&self, custom: &CustomMessage) {
        if custom.custom_type != "kiana.background-task" {
            return;
        }
        let details = custom.details.as_ref();
        let task_id = details
            .and_then(|details| details.get("taskId"))
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                custom
                    .content
                    .get("taskId")
                    .and_then(serde_json::Value::as_str)
            });
        let Some(task_id) = task_id else {
            return;
        };
        let terminal_seq = details
            .and_then(|details| details.get("terminalSeq"))
            .and_then(serde_json::Value::as_u64)
            .or_else(|| {
                custom
                    .content
                    .get("terminalSeq")
                    .and_then(serde_json::Value::as_u64)
            });
        let Some(terminal_seq) = terminal_seq else {
            return;
        };
        // take 已按父会话过滤；这里再防御一次，避免持久化旧格式消息时误 ack 兄弟会话。
        if details
            .and_then(|details| details.get("parentSessionId"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|parent| parent != self.session_id())
        {
            return;
        }
        if let Some(continuity) = self.continuity.as_ref() {
            continuity.ack_background_notification(task_id, terminal_seq);
        }
    }

    /// 工具是否可按“内建”分类。宿主通过 `base_tools_override` 接管的工具名不算内建：
    /// 授权决策不能只看名字，未经信任的覆盖实现不得继承内建工具特权。
    fn tool_is_builtin(&self, tool_name: &str) -> bool {
        !lock(&self.custom_tool_names).contains(tool_name)
            && !self
                .base_tools_override
                .as_ref()
                .is_some_and(|overrides| overrides.contains_key(tool_name))
    }

    /// 按实际工具启动目录解析权限请求中的相对路径。
    fn tool_permission_request(&self, tool_name: &str, args: JsonValue) -> PermissionRequest {
        let builtin = self.tool_is_builtin(tool_name);
        let shell_prefix = (builtin && tool_name == "bash")
            .then(|| self.settings_manager.get_shell_command_prefix())
            .flatten();
        let args = Self::tool_permission_args(tool_name, builtin, args, shell_prefix.as_deref());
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
    ) -> Option<BeforeToolCallResult> {
        let request = self.tool_permission_request(&context.tool_call.name, context.args.get());
        // `paths` 技能可见性也使用钩子改写后的权限请求，即使会话未启用权限引擎。
        self.record_touched_paths(&request);
        // ADR-005 Stage 1：凭据路径地板先于权限引擎，也先于“没有引擎”的早退。
        if let Some(reason) = self.safety_floor_refusal(&request).await {
            return Some(blocked_tool_result(reason));
        }
        let engine = lock(&self.permissions).clone()?;
        self.refusal_for(
            &engine,
            &request,
            hook_allowed,
            Some((&context.tool_call.id, &context.args)),
        )
        .await
        .map(blocked_tool_result)
    }

    /// 扩展**直接**执行工具（`ctx.tools[i].execute` / `create*Tool().execute`）时的权限
    /// 检查。这两条路径不经过 `before_tool_call`，必须由扩展宿主回调到这里。
    pub(super) async fn tool_permission_refusal(
        &self,
        tool_name: String,
        args: JsonValue,
    ) -> Option<String> {
        let reason = self
            .direct_tool_permission_refusal(&tool_name, args.clone(), false)
            .await;
        if reason.is_none()
            && self.hook_runtime.has_tool_hooks()
            && lock(&self.tool_registry).contains_key(&tool_name)
            && let Some(task) = tokio::task::try_id()
        {
            // 扩展权限回调不含调用 ID。宿主在同一个 LocalSet 任务内立即进入工具包装，
            // 由包装取走这次许可并使用实际执行 ID。独立工具实例没有会话包装。
            let core_id = self.registry_id.load(Ordering::SeqCst) as usize;
            DIRECT_TOOL_PERMISSION.with(|slot| {
                slot.replace(Some(DirectToolPermission {
                    task,
                    core_id,
                    tool_name,
                    args,
                }));
            });
            tokio::task::spawn_local(async move {
                DIRECT_TOOL_PERMISSION.with(|slot| {
                    if slot
                        .borrow()
                        .as_ref()
                        .is_some_and(|permit| permit.task == task)
                    {
                        slot.take();
                    }
                });
            });
        }
        reason
    }

    async fn direct_tool_permission_refusal(
        &self,
        tool_name: &str,
        args: JsonValue,
        hook_allowed: bool,
    ) -> Option<String> {
        if self.side_active() {
            return Some(side::SIDE_TOOLS_DENIED.to_string());
        }
        let mut request = self.tool_permission_request(tool_name, args);
        if request.builtin && request.cwd != Path::new(&self.cwd) {
            // 扩展直调可能执行会话工具或同名的独立工具，两种执行目录的路径都需检查。
            let from_startup =
                PermissionRequest::from_tool_call(tool_name, &request.args, self.cwd.as_str());
            request.paths.extend(from_startup.paths);
            request.paths.sort();
            request.paths.dedup();
            request.read_paths.extend(from_startup.read_paths);
            request.read_paths.sort();
            request.read_paths.dedup();
        }
        self.record_touched_paths(&request);
        if let Some(reason) = self.safety_floor_refusal(&request).await {
            return Some(reason);
        }
        let engine = lock(&self.permissions).clone()?;
        self.refusal_for(&engine, &request, hook_allowed, None)
            .await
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
                    let mut policy = PermissionPolicy::new(mode, self.cwd.as_str());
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
            && let Some(memory) = self.memory.as_ref()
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
                    let mut policy =
                        PermissionPolicy::new(PermissionMode::Default, self.cwd.as_str());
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
            && let Some(memory) = self.memory.as_ref()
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
                    let mut policy =
                        PermissionPolicy::new(PermissionMode::Default, self.cwd.as_str());
                    policy.workspace_roots.extend(additional);
                    policy.rules = rules;
                    let engine = Arc::new(PermissionEngine::new(policy));
                    created = Some(Arc::clone(&engine));
                    *guard = Some(engine);
                }
            }
        }
        if let Some(engine) = created
            && let Some(memory) = self.memory.as_ref()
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
        if self
            .sandbox_manager()
            .as_deref()
            .is_some_and(super::setup::shell_sandbox_is_disabled)
        {
            return Some(super::setup::SHELL_SANDBOX_DISABLED.to_string());
        }
        let args = JsonValue::Object(
            [(
                "command".to_string(),
                JsonValue::String(command.to_string()),
            )]
            .into_iter()
            .collect(),
        );
        let request = PermissionRequest::from_tool_call("bash", &args, cwd);
        if let Some(reason) = self.safety_floor_refusal(&request).await {
            return Some(reason);
        }
        let engine = lock(&self.permissions).clone()?;
        self.refusal_for(&engine, &request, false, None).await
    }

    /// 权限引擎的共用决策（含 PermissionDenied hook 接线）。
    ///
    /// `Allow` 返回 `None`；`Deny` 返回拒绝原因并发出 `permission_denied`；`Ask` 通过
    /// 结构化审批（[`ApprovalDecision`]）询问用户。没有交互式 UI 时 fail-closed。
    ///
    /// 拒绝原因产生后运行 `PermissionDenied` hook：`retry: true` 只追加“可以重试”的
    /// 提示，feedback 追加为模型可见文本；**绝不**把 deny 改成 allow，也不会自动重放
    /// 工具调用。
    async fn refusal_for(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        hook_allowed: bool,
        tool_call: Option<(&str, &ToolArguments)>,
    ) -> Option<String> {
        let decision = self.tool_permission_decision(engine, request);
        if matches!(decision, PermissionDecision::Ask { .. }) {
            if hook_allowed {
                return None;
            }
            if let Some((tool_use_id, args)) = tool_call {
                let outcome = self
                    .permission_request_hook(engine, request, tool_use_id, args.get())
                    .await;
                if let Some(outcome) = outcome {
                    if let Some(reason) = outcome.blocking_error().or_else(|| {
                        (!outcome.continue_execution)
                            .then(|| outcome.stop_reason.as_deref().unwrap_or("Stopped by hook"))
                    }) {
                        let reason = format!("Permission denied by hook: {reason}");
                        self.report_permission_denial(request, "permission-request-hook", &reason);
                        return Some(self.permission_denied_message(request, reason).await);
                    }
                    if outcome.decision == kiana_hooks::HookDecision::Allow {
                        return self
                            .apply_permission_hook_allow(
                                engine,
                                request,
                                args,
                                outcome.updated_input,
                            )
                            .await;
                    }
                }
            }
            // 会话内建 `memory` 工具对每条写入意图有独立的门状态机（autoApproveSources、
            // requireApproval、Session 级 AllowAlways、无 UI 拒绝文案），因此通用入口保留
            // 安全地板、显式 `Deny` 与 hook，把 `Ask` 交给 `MemoryToolExecute` 精细审批。
            if self.memory.is_some() && request.tool_name == "memory" {
                return None;
            }
        }
        self.permission_refusal_inner(engine, request, decision, tool_call)
            .await
    }

    async fn apply_permission_hook_allow(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        args: &ToolArguments,
        updated_input: Option<JsonValue>,
    ) -> Option<String> {
        let rewritten = updated_input.as_ref().map(|input| {
            let request = self.tool_permission_request(&request.tool_name, input.clone());
            self.record_touched_paths(&request);
            request
        });
        let candidate = rewritten.as_ref().unwrap_or(request);
        if let Some(reason) = self.safety_floor_refusal(candidate).await {
            return Some(reason);
        }
        if let PermissionDecision::Deny { reason } =
            self.tool_permission_decision(engine, candidate)
        {
            self.report_permission_denial(candidate, "policy", &reason);
            return Some(self.permission_denied_message(candidate, reason).await);
        }
        if let Some(input) = updated_input {
            args.set(input);
        }
        None
    }

    /// 在拒绝原因后追加 `PermissionDenied` hook 的提示；hook 不能把拒绝改成允许。
    async fn permission_denied_message(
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
        let reason = kiana_permissions::request_floor_denial(request, &roots, allow_bypass)?;
        self.report_permission_denial(request, "safety-floor", &reason);
        Some(self.permission_denied_message(request, reason).await)
    }

    fn report_permission_denial(&self, request: &PermissionRequest, source: &str, reason: &str) {
        self.report_permission_denial_with_target(
            request,
            source,
            reason,
            Some(request.target_summary()),
        );
    }

    fn report_permission_denial_with_target(
        &self,
        request: &PermissionRequest,
        source: &str,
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
        self.record_permission_audit(request, source, reason);
    }

    /// 追加一条结构化权限审计记录（best effort；失败只写诊断）。
    fn record_permission_audit(&self, request: &PermissionRequest, source: &str, reason: &str) {
        let Some(session_file) = lock(&self.session_manager)
            .get_session_file()
            .map(std::path::PathBuf::from)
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
        if let Err(error) = crate::permission_audit::append(&session_file, &record) {
            eprintln!("kiana: failed to append permission audit record: {error}");
        }
    }

    fn tool_permission_decision(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
    ) -> PermissionDecision {
        // 顺序：引擎（deny 永远优先）→ 技能激活只把 `Ask` 放行 → MCP annotations
        // 只对 MCP 工具做额外收紧/read-only 放宽。任何一层都不会把 deny 改成 allow。
        let decision = match lock(&self.skill_tool).as_ref() {
            Some(tool) => {
                let now = now_utc();
                tool.activations().prune_expired(now);
                evaluate_with_activations(engine, tool.activations(), request, now)
            }
            None => engine.evaluate(request),
        };
        if request.action == kiana_permissions::ActionKind::Mcp {
            let annotations = self.tool_annotations(&request.tool_name);
            let explicit_deny = engine.policy().rules.iter().any(|rule| {
                rule.decision() == kiana_permissions::RuleDecision::Deny && rule.matches(request)
            });
            engine.enforce_prompt_policy(apply_mcp_annotations(
                annotations.as_ref(),
                engine.mode(),
                decision,
                explicit_deny,
            ))
        } else {
            decision
        }
    }

    async fn permission_refusal_inner(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        decision: PermissionDecision,
        tool_call: Option<(&str, &ToolArguments)>,
    ) -> Option<String> {
        let refusal = match decision {
            PermissionDecision::Allow { .. } => None,
            PermissionDecision::Deny { reason } => {
                self.report_permission_denial(request, "policy", &reason);
                Some(reason)
            }
            PermissionDecision::Ask { prompt, reason } => {
                let target = request.target_summary();
                self.emit(AgentSessionEvent::PermissionRequested {
                    tool_name: request.tool_name.clone(),
                    action: request.action.as_str().to_string(),
                    summary: request.redacted_args_summary(),
                    target: target.clone(),
                    reason: reason.clone(),
                    approval_id: None,
                });
                let handler = lock(&self.external_permission_handler).clone();
                if let Some(handler) = handler {
                    return self
                        .external_permission_refusal(
                            handler.as_ref(),
                            engine,
                            request,
                            reason,
                            tool_call,
                        )
                        .await;
                }
                let ui_context = lock(&self.extension_ui_context).clone();
                let Some(ui_context) = ui_context else {
                    // `--yes`：无交互式 UI 且没有外部审批处理器时，把 `Ask` 当作本次允许。
                    if self.auto_approve_ask.load(Ordering::SeqCst) {
                        self.emit(AgentSessionEvent::PermissionDecided {
                            tool_name: request.tool_name.clone(),
                            decision: ApprovalDecision::AllowOnce.as_str().to_string(),
                            scope: None,
                            reason: Some(AUTO_APPROVE_REASON.to_string()),
                            target,
                            approval_id: None,
                        });
                        return None;
                    }
                    let message = format!(
                        "{prompt}\n\nNo interactive UI is available to approve this action."
                    );
                    // 工具收到完整提示；结果对象记录决策原因，目标留空。
                    self.report_permission_denial_with_target(
                        request,
                        "no-interactive-ui",
                        &format!("{reason} No interactive UI is available to approve this action."),
                        None,
                    );
                    return Some(self.permission_denied_message(request, message).await);
                };
                // 第 12 周：per-tool 审批卡。默认 trait 实现退化为 select；TUI 覆盖后
                // 可以拿到完整 args 渲染 diff/命令/域名。`args` 只存在于这个请求里，
                // 不进入 `PermissionRequested` 事件。
                // destructive/open-world MCP 工具只能“本次批准”，与 `persist_approval` 的
                // 规则一致；其余工具提供三个持久作用域。`.git`/`.kiana` 安全确认属于
                // “必须每次重新询问”的类别（引擎会先于任何批准返回 Ask），因此不提供
                // 「总是允许」——否则用户会以为规则已记住，但重启/下一次仍然询问。
                let annotations = self.tool_annotations(&request.tool_name);
                let always_scopes = if allows_persistent_approval(annotations.as_ref())
                    && engine.approval_can_persist(request)
                {
                    vec![
                        PermissionScopeKind::Session,
                        PermissionScopeKind::Project,
                        PermissionScopeKind::Local,
                    ]
                } else {
                    Vec::new()
                };
                let card_request =
                    build_permission_card_request(request, reason.clone(), always_scopes);
                self.permission_prompt_notification(&request.tool_name)
                    .await;
                let decision =
                    dispatch_local(async move { ui_context.permission_card(card_request).await })
                        .await
                        .flatten()
                        .map(permission_card_choice_to_decision)
                        .unwrap_or_else(|| ApprovalDecision::Reject {
                            reason: Some("Approval was cancelled.".to_string()),
                        });
                self.emit(AgentSessionEvent::PermissionDecided {
                    tool_name: request.tool_name.clone(),
                    decision: decision.as_str().to_string(),
                    scope: decision.scope().map(|scope| scope.as_str().to_string()),
                    reason: decision.reject_reason().map(str::to_string),
                    target: target.clone(),
                    approval_id: None,
                });
                match decision {
                    ApprovalDecision::AllowOnce => None,
                    ApprovalDecision::AllowAlways { scope } => {
                        match self.persist_approval(engine, request, scope) {
                            Ok(()) => None,
                            Err(error) => {
                                self.report_permission_denial(request, "persist-approval", &error);
                                Some(error)
                            }
                        }
                    }
                    ApprovalDecision::Reject { reason } => {
                        let message = match reason.as_deref().map(str::trim) {
                            Some(reason) if !reason.is_empty() => {
                                format!("Permission denied by the user: {reason}")
                            }
                            _ => "Permission denied by the user.".to_string(),
                        };
                        self.report_permission_denial(request, "user-reject", &message);
                        Some(message)
                    }
                }
            }
        }?;
        Some(self.permission_denied_message(request, refusal).await)
    }

    async fn external_permission_refusal(
        &self,
        handler: &dyn ExternalPermissionHandler,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        reason: String,
        tool_call: Option<(&str, &ToolArguments)>,
    ) -> Option<String> {
        let prompt_request = PermissionPromptRequest {
            tool_name: request.tool_name.clone(),
            input: tool_call.map_or_else(|| request.args.clone(), |(_, args)| args.get()),
            tool_use_id: tool_call.map(|(id, _)| id.to_string()),
            permission_suggestions: Vec::new(),
            blocked_path: request.paths.first().map(|path| path.display().to_string()),
            decision_reason: Some(reason),
            title: None,
            display_name: None,
            description: None,
        };
        let signal = self
            .agent
            .signal()
            .unwrap_or_else(|| self.config_watch_cancel.clone());
        let child_cancel = signal.child_token();
        let outcome = tokio::select! {
            biased;
            _ = signal.cancelled() => {
                child_cancel.cancel();
                Err(ExternalPermissionError::Aborted)
            }
            outcome = handler.decide(prompt_request, child_cancel.clone()) => outcome,
        };
        let (reason, interrupt) = match outcome {
            Ok(PermissionPromptOutcome::Allow {
                updated_input: None,
                ..
            }) => return None,
            Ok(PermissionPromptOutcome::Allow { updated_input, .. }) => {
                if let Some((_, args)) = tool_call {
                    return self
                        .apply_permission_hook_allow(engine, request, args, updated_input)
                        .await;
                }
                (
                    "Tool permission request failed: updated input cannot be applied to this tool call."
                        .to_string(),
                    false,
                )
            }
            Ok(PermissionPromptOutcome::Deny {
                message, interrupt, ..
            }) => (message, interrupt),
            Err(error) => (error.to_string(), false),
        };
        self.report_permission_denial(request, "external-permission", &reason);
        if interrupt {
            lock(&self.invocation).permission_interrupted = true;
            self.request_abort();
        }
        Some(self.permission_denied_message(request, reason).await)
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
    ) -> Option<AfterToolCallResult> {
        // 第 11 周后半：先按运行时看到的完整结果采集验收证据并记录 agent 写入，
        // 再做 PostToolUse / 扩展钩子（钩子只影响反馈，不能撤销副作用）。
        self.record_tool_effects(&context);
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
        {
            return None;
        }
        let normalized = normalized.into_owned();
        Some(AfterToolCallResult {
            content: if hook_result.is_some() || changed || hook_added || post_hook_denied {
                Some(normalized)
            } else {
                None
            },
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
        })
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
            .unwrap_or_else(|| {
                Err(direct_tool_error(
                    "Session runtime dispatch failed".to_string(),
                ))
            })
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
                .direct_tool_permission_refusal(tool_name, args.clone(), allow)
                .await
        {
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

fn direct_tool_error(message: String) -> AgentToolError {
    AgentToolError {
        message,
        name: None,
        stack: None,
    }
}
