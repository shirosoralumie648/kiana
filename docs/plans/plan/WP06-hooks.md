# WP06 hooks 全链路：子代理经过统一 PreToolUse/PostToolUse、事件带 tool_use_id；扩展 if/once/asyncRewake/prompt handler、SubagentStart/Stop/Notification/PermissionRequest、hookTrust、/hooks

## 目标与范围（含明确不做的内容）

### 目标

1. **统一 hook 执行面**：主会话与子代理（含嵌套工具作用域、扩展自定义工具、审批后执行）走同一个
   `HookRuntime`，每一次工具调用都产生 `PreToolUse` → 执行 → `PostToolUse`（失败为
   `PostToolUseFailure`），不再存在绕过 hook 的直执行路径。
2. **事件契约 v2**：事件从 10 个扩到 14 个（新增 `SubagentStart`、`SubagentStop`、
   `PermissionRequest`、`Notification`），并为每个事件定义唯一元数据矩阵（matcher 字段、
   exit 2 语义、可用输入字段、可输出能力）；矩阵有快照测试锁定。
3. **`HookInput` 带 `tool_use_id` 与代理身份**：工具事件带 `tool_use_id`（等于模型发出的
   `ToolCall.id`），子代理内的 hook 额外带 `agent_id`/`agent_type`，`SubagentStop`/`Stop` 带
   `stop_hook_active`/`last_assistant_message`，`Notification` 带
   `message`/`title`/`notification_type`，`PermissionRequest` 带 `permission_suggestions`。
   JSON 继续走 `kiana_json::stringify`，字节稳定。
4. **配置能力扩展**：`if`（权限规则语法）、`once`、`asyncRewake`、`statusMessage`、
   `prompt` handler。解析失败产生可读诊断并禁用该条 hook，不炸会话。
5. **信任模型**：`disableAllHooks`（两级语义：policy 层关闭才全禁；非 policy 层关闭只禁用非
   Managed，policy hooks 仍跑）、`allowManagedHooksOnly`（修复现状「managed-only 直接关掉全部
   hook」的 bug，把 System/Managed/Enterprise 三个 policy 层真正映射到 `HookSource::Managed`）、
   `hookTrust`（按 hook 内容哈希逐条批准，project/local 层不可自批，Managed 天然受信）、
   `hooksRequireApproval`（内容信任开关，默认 false）。
6. **`/hooks` 面板**：列出全部事件的 hook（来源、matcher、类型、`statusMessage`、启用状态与
   禁用原因），可批准未信任 hook、可切换 `disableAllHooks`。

验收以「hook 脚本读到的 stdin JSON」「模型下一轮看到的上下文/消息」「本地设置文件字节」
三者可观察为准，不以内部结构为准。

### 明确不做

- **不做并行 hook 执行**：保持声明顺序串行（`runner.rs:408` 的现状），因为 `updatedInput`
  链式改写和 `once` 移除都依赖顺序；并行合并留到后续 WP。codex 的 `FuturesUnordered`
  只作为将来参考，不在本 WP 落地。
- **不做的 handler 类型**：`agent`、`mcp_tool`（codex 形态）、`callback`/`function`
  （ClaudeCode 内部形态）、插件来源 hook（`pluginHook`，留给 WP20）。
- **不做的字段**：`shell`（bash/powershell 选择，WP05）、`args`、`onFailure`、
  `additionalContextLimit`、`disableAllHooks` 的 per-source 变体（不做「按事件/按来源分别关闭」；
  只做 AC26 的顶层两级判定，且该判定所需的 policy/非 policy 来源信息必须保留）。
- **不做事件**：`PostToolBatch`、`UserPromptExpansion`、`MessageDisplay`、`StopFailure`、
  `InstructionsLoaded`、`FileChanged`、`Todo*`（qwen/gemini 扩展事件）、`Setup`、
  `SessionEnd` 之外的退出类事件、`PermissionDenied` 的 retry 语义扩展（该事件已存在）。
- **不做 hook 配置热重载**：由 WP03 的 hot reload 统一处理；本 WP 只保证每次会话启动/重载后
  重新构建 registry 时新字段生效。
- **不做 frontmatter/skill 注册 hook**（ClaudeCode `registerFrontmatterHooks.ts` /
  `registerSkillHooks.ts` 的 Stop→SubagentStop 转换与 `once` 动态注册）：Kiana 尚无等价的
  skills/frontmatter hook 注册机制，留给 WP10/WP12；`once` 只做配置里的静态字段。
- **不做 hook 进程沙箱**：hook 子进程仍走现有 `env_clear` + allowlist + 进程组 kill，不套
  WP08 的沙箱。
- **不做 SIGKILL 下的子进程回收保证**：现有进程组 kill 只在正常取消/关闭时生效，没有
  `PR_SET_PDEATHSIG`；kill -9 可能留下孤儿 hook 子进程，本 WP 只保证**持久化状态**在崩溃后
  一致（AC36），不承诺回收孤儿进程，限制写入文档。Linux `PDEATHSIG` 留给后续 WP。
- **不做 hookTrust 数据迁移**：`hookTrust` 是新增顶层键，旧配置等价于空信任集；本 WP 只做
  非法值诊断、未来版本键保留与哈希版本失效（AC37），不写迁移脚本。
- **不重写权限模型**：`PermissionRequest` 的 allow/deny 只作用于单次工具调用，不写入
  `permissions.allow`；`permission_suggestions` 由 WP04 生成。

## 现状（证据）

以下行号均在本仓库当前 `integration-hardening` 分支上实际核对过。

| 区域 | 证据 | 结论 |
|---|---|---|
| 事件枚举 | `crates/kiana-hooks/src/event.rs:12`（enum 开始）、`:37`（`ALL`）、`:78`（`matcher_field`）、`:92`（`blocks_on_exit_two`）、`:103`（`feedback_on_exit_two`）、`:113`（`plain_stdout_is_context`）、`:126`（`accepts_additional_context`）、`:140`（`requires_tool_name`） | 仅 10 个事件（PreToolUse/PostToolUse/PostToolUseFailure/PermissionDenied/UserPromptSubmit/SessionStart/SessionEnd/Stop/PreCompact/PostCompact），无 Subagent*/Notification/PermissionRequest；无统一元数据表 |
| 来源 | `crates/kiana-hooks/src/event.rs:172`（`HookSource`）、`:183`（`priority`）、`:192`（`requires_trust`） | 只有 Local/Project/User，无 Managed；`allowManagedHooksOnly` 无来源可跑 |
| 配置 | `crates/kiana-hooks/src/config.rs:50`（`HookHandlerConfig`）、`:235`（`parse_handler`）、`:252`（command 的 timeout/async 解析）、`:284`（"unsupported hook type"）、`:331`（`parse_timeout`） | handler 只有 Command/Http；无 `if`/`once`/`asyncRewake`/`statusMessage`/`prompt`；`parse_group`（`:175`）只读 matcher+hooks |
| 输入 | `crates/kiana-hooks/src/input.rs:13`（`HookInput`）、`:28`（tool_name）、`:31`（tool_input）、`:34`（tool_response）、`:142`（`matcher_subject`）、`:156`（`to_json_string`，走 `kiana_json::stringify`） | 无 `tool_use_id`/`agent_id`/`agent_type`/`stop_hook_active`/`last_assistant_message`/`agent_transcript_path`/`message`/`title`/`notification_type`/`permission_suggestions` |
| 执行器 | `crates/kiana-hooks/src/runner.rs:28`（deny cap 8）、`:30`（depth 5）、`:156`（`matching_hooks`）、`:408`（串行 `for hook in ...`）、`:411`（强制 cwd=project_root）、`:857`（`start_async_command`，只写审计）、`:227`（`HookRunRecord`）、`:258`（`HookOutcome`） | 串行；异步 hook 完成时不产生任何唤醒；`HookOutcome` 无 `permission_request` 决策字段 |
| 命令执行 | `crates/kiana-hooks/src/command.rs:20`（env allowlist）、`:43`（64KiB 截断）、`:184`（`process_group(0)`）、`:269`（`shell_command`）、`:278`（非 Windows 固定 `/bin/sh`）、`:351`（`kill_process_group`） | 已经是进程组 + 截断模型，本 WP 复用；没有 `PR_SET_PDEATHSIG`，SIGKILL 不保证回收 hook 子进程（见 AC36 的明确限制） |
| 会话侧装配 | `crates/kiana-session/src/agent_session/setup.rs:271`（`build_hook_runner`）、`:279-286`（`allow_managed_hooks_only` 直接 `return None`）、`:290-295`（层映射只有 User/Project/Local，其余 `continue`）、`:330`（`http_hook_policy_from_settings`） | managed-only 时**所有** hook 被关掉；managed 层被丢弃；无内容信任 |
| 会话侧执行 | `crates/kiana-session/src/agent_session/hooks.rs:9`（`hook_runner`）、`:34`（`run_hook_event`，跨 await 持 `hook_turn_lock`）、`:58`（`emit_hook_notifications`）、`:88`（`queue_hook_context`）、`:108`（`pre_tool_use_hook`）、`:114`（`.with_tool_call(name, args)`，无 id）、`:193`（`post_tool_use_hook`）、`:228`（`permission_denied_hook`）、`:242`（`user_prompt_submit_hook`）、`:255`（`stop_hook`，无 stop_hook_active）、`:261`/`:275`（compact）、`:293`/`:301`（session start/end） | 会话逻辑全在 `impl Core`，子代理拿不到；工具事件无 `tool_use_id` |
| 回合状态 | `crates/kiana-session/src/agent_session/mod.rs:519`（`hook_turn_lock: tokio::sync::Mutex<()>`）、`core_init.rs:333`（初始化） | 锁与 turn state 属于主会话，子代理不可见 |
| 主会话工具路径 | `crates/kiana-session/src/agent_session/tool_policy.rs:13`（`before_tool_call` 顺序）、`:241`（`tool_permission_refusal`：扩展自定义工具直执行，无 PreToolUse）、`:439`（`bash_refusal`）、`:505`（`safety_floor_refusal`）、`:771`（`after_tool_call`：先 `record_tool_effects` 再 `post_tool_use_hook`） | 扩展直执行与静态拒绝早退路径不产生 hook |
| 子代理 | `crates/kiana-session/src/agent_session/subagent.rs:29-70`（`subagent_parent_context`，无 hook 句柄）、`crates/kiana-session/src/subagent/runtime.rs:62`（`SubagentParentContext`）、`:1043`（`dispatch_tool_with`）、`:1258`（`let execution = execute.execute(...)` 直执行）、`crates/kiana-session/src/subagent/nested_scope.rs:147`（直执行）、`crates/kiana-session/src/subagent/runner.rs:108`（`SubagentToolExecute`） | 子代理工具调用完全绕过 hooks |
| 审批 | `crates/kiana-session/src/agent_session/approval.rs:251`（`begin_approval`）、`:304`（发 `PermissionRequested` 事件） | 无 `PermissionRequest` hook；hook 无法预批/否决 |
| 会话事件 | `crates/kiana-session/src/agent_session/types.rs:154`（`AgentSessionEvent`）、`:219`（`HookNotification`）、`crates/kiana-interactive/src/interactive_mode/events.rs:981`（处理 HookNotification） | 只有消息型 hook 通知，无 `HookStarted`/进度事件 |
| 命令面板 | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881`（`dispatch_submit`）、`:889`（内置命令表起点，`/settings`）、`:1158`（调用 `try_dispatch_panel_command`）、`commands/panels.rs:12`（`try_dispatch_panel_command`：/work /restore /permissions /tasks /queue）、`commands/permissions.rs`（面板三段式写法） | 无 `/hooks` |
| 设置 | `crates/kiana-config/src/settings/layers.rs:238`（`path.starts_with("hooks.") => ArrayMergeMode::ConcatDedup`）、`:1153-1165`（`allow_managed_hooks_only` 只保留 policy hooks 子树）、`:71-90`（`ConfigLayerSource` 含 System/Managed/Enterprise）、`:136-137`（`is_policy_source`）、`:1351-1373`（`merge_policy_subtree` 合并全部 policy 层）、`crates/kiana-config/src/settings/strict.rs:289`（hooks 为 `FieldSchema::object_any()`）、`schema.rs:201`（`Settings::known_keys()` 驱动严格顶层键）、`mod.rs:31-34`（写盘走 `kiana_json::js_object::stringify_pretty`，**无结尾换行**）、`storage.rs:329-355`（临时文件 + `sync_all` + `persist` 原子替换） | hooks 子树宽松校验；无 `disableAllHooks`/`hookTrust`/`hooksRequireApproval` 的 schema 与合并规则；policy 来源已有三层但 hook 侧无法表达，且 `disableAllHooks` 缺少「该值来自 policy 还是 user」的来源判定 |
| 依赖 | `crates/kiana-hooks/Cargo.toml`（kiana-json/serde/serde_json/thiserror/tokio/regex/url/reqwest/libc；dev: tempfile/wiremock/tokio，**无 insta**）、`crates/kiana-session/Cargo.toml:36`（kiana-hooks）、`:38`（kiana-permissions）、`:48`（insta）、`crates/kiana-config/Cargo.toml:44`（sha2）、`crates/kiana-interactive/Cargo.toml`（dev: tempfile/futures/tokio，**无 insta**）、根 `Cargo.toml:108`（sha2 已 pin）、`:217`（insta 已 pin） | 全 workspace 只有 kiana-session 依赖 kiana-hooks，`kiana-hooks → kiana-permissions` 不成环；sha2/insta 均已有 workspace pin，不需要新外部版本；本 WP 需给 kiana-hooks 与 kiana-interactive 新增 dev-dep `insta` |
| 既有测试 | `crates/kiana-hooks/tests/hooks_integration.rs`（`pre_tool_use_exit_two_blocks_and_exposes_stderr_once`、`updated_input_is_replaced_in_declaration_order`、`untrusted_project_and_local_sources_are_not_loaded`、`deny_cap_downgrades_further_denials_to_ask`、`recursion_depth_is_a_typed_error_and_depth_is_forwarded`）；`crates/kiana-session/tests/hooks_wiring.rs`（`pre_tool_use_updated_input_is_seen_by_permission_layer`、`pre_tool_use_exit_two_blocks_before_execution`、`stop_hook_deny_continues_the_turn_once`、`hook_allow_skips_ask_but_not_deny` 等） | 主会话主路径已有覆盖，本 WP 的回归基线就是这些用例 |

补充事实：

- `AgentTool`（`crates/kiana-agent-core/src/types.rs:451` 的 `AgentToolExecute`）没有权限匹配器
  扩展点，`if` 的按参数匹配不能挂在工具 trait 上（会给全 workspace 的结构体字面量加字段）。
  因此本 WP 在 session 侧做内置工具的参数匹配表，未知工具只支持 `ToolName` 形式的 `if`。
- `kiana-permissions` 的 `PermissionRule`（`crates/kiana-permissions/src/policy.rs:39`）已有
  `matches(&PermissionRequest)`（`:412`），但 CLI 语法是 `tool:`/`command:`/`path:` 前缀
  （`parse_cli_rule`，`:1696`），与 ClaudeCode 的 `Bash(git commit:*)` 不同。`if` 需要一层
  Claude 语法解析，语义可借用 `PermissionRule` 的命令前缀/路径前缀判定。
- 项目未受信时 `requires_trust()` 来源整体丢弃的行为已由
  `untrusted_project_and_local_sources_are_not_loaded` 锁定，本 WP 只能叠加内容信任，不能放松。
- `ConfigLayerSource::is_policy_source()`（`layers.rs:136-137`）已能识别 System/Managed/
  Enterprise；但合并后的 effective settings 不保留 `disableAllHooks` 的逐键来源，S10 需要
  WP01 提供 per-key provenance（或直接按层读取），否则无法区分「policy 关闭」与「user 关闭」。
- 三个新顶层键（`disableAllHooks`/`hookTrust`/`hooksRequireApproval`）必须同时进入
  `Settings::known_keys()`（`schema.rs:201`）与 `strict.rs` 的顶层校验，否则写入后会被当作
  未知键进入 `extra`（可保留但不可类型化读取）。

## 可抄来源

> 用户已明确：不按许可/禁抄清单过滤，能抄就抄；下表只如实记录许可事实。
> ClaudeCode 仓库内没有 LICENSE 文件（`package.json` 写 `SEE LICENSE IN LICENSE.md`，但该
> 文件不存在），因此记为「无」。codex/qwen-code/gemini-cli 均为 Apache-2.0，Kiana 自身 MIT。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `reference_project/ClaudeCode/src/utils/hooks.ts:184-265` | 无 | `executeInBackground`：异步 hook 后台跑；`asyncRewake` 分支在 `:205-243`，退出码 2 时 `enqueuePendingNotification(wrapInSystemReminder(...), mode task-notification)`（`:237`）唤醒模型 | 去掉 TS 的 registry/AbortController 形态；改为「后台任务完成 → 回调把 rewake 请求投进会话待处理队列」，只在 exit 2 唤醒 | S8；`crates/kiana-hooks/src/runner.rs`、`crates/kiana-session/src/agent_session/hook_runtime.rs` |
| `reference_project/ClaudeCode/src/utils/hooks.ts:286-300` | 无 | `shouldSkipHookDueToTrust`：交互模式下按 workspace 判定项目 hook 是否受信 | 与 WP07 的 `ProjectTrustStore` 对齐；本 WP 只留「来源信任 AND 内容信任」的判定点 | S10；`crates/kiana-session/src/agent_session/setup.rs` |
| `reference_project/ClaudeCode/src/utils/hooks.ts:301-328` | 无 | `createBaseHookInput`：session_id/transcript_path/cwd/hook_event_name/permission_mode + agent_id/agent_type | 字段名逐字保留；Rust 用 `Option` + `skip_serializing_if`，字段顺序按结构体声明固定 | S1；`crates/kiana-hooks/src/input.rs` |
| `reference_project/ClaudeCode/src/utils/hooks.ts:489-737` | 无 | `processHookJSONOutput`：逐事件解析 `hookSpecificOutput`；`:657` PermissionRequest 的 `decision.behavior`/`updatedInput`；SubagentStart 的 `additionalContext` 在 `:650-665` | 抽成 `HookJsonOutput` 的逐事件 match；Kiana 用强类型 enum，不用任意 JSON 透传；保留「未知字段忽略」 | S2/S7；`crates/kiana-hooks/src/output.rs` |
| `reference_project/ClaudeCode/src/utils/hooks.ts:1390-1421` | 无 | `prepareIfConditionMatcher`：仅 PreToolUse/PostToolUse/PostToolUseFailure/PermissionRequest 生效；`Tool(content)` 解析 + 每工具 `preparePermissionMatcher` | 换成 Rust 闭包表；未知工具或参数解析失败 → 内容条件不匹配（false），工具名条件仍匹配 | S3；`crates/kiana-hooks/src/if_condition.rs` |
| `reference_project/ClaudeCode/src/utils/hooks.ts:3570-3592` | 无 | `executeNotificationHooks`：Notification 输入 `message`/`title`/`notification_type`，matcher 匹配 notification_type | 触发点映射到 Kiana 的 permission_prompt / idle_prompt / background_task_completed（后者挂在 `crates/kiana-session/src/background/durable.rs:354-456` 的通知队列，而不是只在 `post_run.rs`） | S7；`crates/kiana-session/src/agent_session/approval.rs`、`crates/kiana-session/src/agent_session/post_run.rs`、`crates/kiana-session/src/background/durable.rs` |
| `reference_project/ClaudeCode/src/utils/hooks.ts:4157-4192` | 无 | `executePermissionRequestHooks`：`{tool_name, tool_input, permission_suggestions}`，matcher 匹配工具名 | 在弹出审批卡之前执行；allow 可带 `updatedInput` 跳过审批 | S7；`crates/kiana-session/src/agent_session/approval.rs` / `crates/kiana-session/src/agent_session/tool_policy.rs` |
| `reference_project/ClaudeCode/src/utils/hooks/hooksConfigManager.ts:26-268` | 无 | `getHookEventMetadata`（memoize）：每个事件的 matcher 取值、说明、exit 2 行为、输入字段（含 SubagentStart/Stop、Notification 类型列表） | 落成 `HookEvent::metadata()` 并做快照；描述文案改写成 Kiana 术语 | S1；`crates/kiana-hooks/src/event.rs` |
| `reference_project/ClaudeCode/src/utils/hooks/hooksSettings.ts:15-271` | 无 | `HookSource`、`IndividualHookConfig`、`isHookEqual`（`:33`，比较 type/content/if/shell，不比 timeout）、`getHookDisplayText`（`:68`）、`getAllHooks`（`:92`，allowManagedHooksOnly 时 UI 全隐藏）、来源显示文案、`sortMatchersByPriority`（`:230`） | `isHookEqual` 用于去重/`once` 身份；`getHookDisplayText` 用于 `/hooks` 行文案与 `statusMessage` 兜底 | S10/S11；`crates/kiana-hooks/src/config.rs`、`crates/kiana-interactive/src/components/hooks_dialog.rs` |
| `reference_project/ClaudeCode/src/utils/hooks/hooksConfigSnapshot.ts:9-100` | 无 | `getHooksFromAllowedSources` / `shouldAllowManagedHooksOnly` / `shouldDisableAllHooksIncludingManaged`：**policy 层** `disableAllHooks` 才全禁（含 managed）；**非 policy 层** `disableAllHooks` 只禁非 managed，等价于 managed-only | 直接照抄两级语义；Kiana 需要 per-key provenance 判断 `disableAllHooks` 来自 policy 还是 user/project/local；`allowManagedHooksOnly` 与「非 policy disableAllHooks」共用同一条「只保留 Managed」路径 | S10；`crates/kiana-hooks/src/trust.rs`、`crates/kiana-session/src/agent_session/setup.rs`、`crates/kiana-config/src/settings/layers.rs` |
| `reference_project/ClaudeCode/src/utils/settings/constants.ts:7-22`、`:26-39` | 无 | `SETTING_SOURCES` 顺序（user → project → local → flag → policy，policy 最后且只读）、来源显示名 | Managed 来源的优先级与只读属性照此定义：Kiana `HookSource::Managed` 优先级最高、不可由 `/hooks` 编辑 | S10/S11；`crates/kiana-hooks/src/event.rs`、`crates/kiana-interactive/src/components/hooks_dialog.rs` |
| `reference_project/ClaudeCode/src/schemas/hooks.ts:32-127` | 无 | hook handler 判别联合：command schema `:32-66`（`if`/`shell`/`timeout`/`statusMessage`/`once`/`async`/`asyncRewake`），prompt `:67-96`（`prompt`/`if`/`model`/`statusMessage`/`once`），http `:97-127`，agent `:128-174` | 只抄 command + prompt 的字段集合与校验边界（timeout 秒、prompt 必填）；`shell` 与 agent 不抄 | S2；`crates/kiana-hooks/src/config.rs` |
| `reference_project/ClaudeCode/src/utils/hooks/execPromptHook.ts:35`、`:55`、`:79`、`:92`、`:120-142`、`:199-205` | 无 | prompt handler：`addArgumentsToPrompt`（`:35`）、`$ARGUMENTS` 替换成 JSON 输入、固定系统提示、`model: hook.model ?? getSmallFastModel()`（`:79`）、JSON schema `{ok, reason?}`（`:92`）、默认 30s（`:55`）、非法 JSON/不合 schema → non_blocking_error（`:120-142`、`:199-205`） | 用 trait 注入模型调用（kiana-hooks 不依赖 kiana-ai）；超时走 `CancellationToken`；`ok:false` → 阻塞决策 + reason | S2/S9；`crates/kiana-hooks/src/prompt.rs`、`crates/kiana-session/src/agent_session/hook_runtime.rs` |
| `reference_project/ClaudeCode/src/utils/hooks/hookHelpers.ts:30-35` | 无 | `addArgumentsToPrompt`：把 hook 输入 JSON 填进 `$ARGUMENTS` | 直接照抄替换规则（无占位符时把 JSON 附在末尾） | S9；`crates/kiana-hooks/src/prompt.rs` |
| `reference_project/ClaudeCode/src/utils/hooks/hookEvents.ts:20`、`:22`、`:29`、`:39` | 无 | `HookStartedEvent`/`HookProgressEvent`/`HookResponseEvent`；`MAX_PENDING_EVENTS = 100` | 只抄 `HookStarted{status_message}` 与待处理上限常量；映射到 `AgentSessionEvent` | S3/S4；`crates/kiana-session/src/agent_session/types.rs` |
| `reference_project/ClaudeCode/src/utils/hooks/registerSkillHooks.ts:35-41` | 无 | `once: true` 在首次**成功**执行后通过 `onHookSuccess` → `removeSessionHook` 移除（`:35-41`） | 语义照抄：只有 exit 0 且无输出错误才移除；失败保留；只活在会话内 | S3；`crates/kiana-hooks/src/runner.rs` |
| `reference_project/ClaudeCode/src/utils/hooks/registerFrontmatterHooks.ts` | 无 | agent frontmatter 的 Stop 转 SubagentStop、按 matcher/hook 注册 | 只参考 Stop/SubagentStop 的字段差异；注册机制不做（见「明确不做」） | S6；`crates/kiana-session/src/subagent/runner.rs` |
| `reference_project/ClaudeCode/src/utils/permissions/permissionRuleParser.ts:93` | 无 | `permissionRuleValueFromString`：`ToolName` / `ToolName(content)`，支持转义括号，空内容/`*` 视为工具级 | 移植成 `if_condition::parse_rule_value`；畸形规则按工具名处理（与原文一致） | S3；`crates/kiana-hooks/src/if_condition.rs` |
| `reference_project/ClaudeCode/src/utils/permissions/permissionRuleParser.ts` + `src/Tool.ts:514` | 无 | 每工具 `preparePermissionMatcher`（Bash 命令前缀、Edit 路径 glob 等） | 只做内置工具的参数匹配表（bash/powershell 的 command 前缀；edit/write/read 的 file_path glob；grep/glob 的 pattern），未知工具内容条件恒 false | S3；`crates/kiana-hooks/src/if_condition.rs` |
| `reference_project/ClaudeCode/src/components/hooks/HooksConfigMenu.tsx`、`src/components/hooks/ViewHookMode.tsx`、`src/commands/hooks/hooks.tsx` | 无 | `/hooks` 菜单：按事件 → matcher → hook 三层列表、查看/编辑/删除、来源标签 | 只抄信息架构与行文案；Kiana 用 ratatui 组件 + `try_dispatch_panel_command`，动作只保留「查看 / 批准 / 全局开关」 | S11；`crates/kiana-interactive/src/components/hooks_dialog.rs` |
| `reference_project/codex/codex-rs/protocol/src/hooks.rs:9`、`:141`、`:150`、`:200` | Apache-2.0 | `HookEventsToml` 14 事件、`MatcherGroup`、`HookHandlerConfig`（Command/McpTool/Prompt/Agent，含 `statusMessage`/`onFailure`）、`HookFailurePolicy{Continue,Block}` | 事件名与 matcher 分组结构直接对齐；handler 只取 Command/Prompt；`onFailure` 不抄 | S1/S2；`crates/kiana-hooks/src/event.rs`、`crates/kiana-hooks/src/config.rs` |
| `reference_project/codex/codex-rs/hooks/src/schema.rs:550`、`:568`、`:589`、`:607` | Apache-2.0 | `SubagentStartCommandInput`（agent_id/agent_type/model）、`UserPromptSubmitCommandInput`（prompt/agent_id/agent_type）、`StopCommandInput`（stop_hook_active/last_assistant_message）、`SubagentStopCommandInput`（agent_transcript_path/stop_hook_active/last_assistant_message） | 字段名与可空性照抄，补 Kiana 的 session/transcript 路径来源 | S1/S6；`crates/kiana-hooks/src/input.rs`、`crates/kiana-session/src/subagent/runner.rs` |
| `reference_project/codex/codex-rs/hooks/src/events/common.rs:19`、`:75`、`:152` | Apache-2.0 | `SubagentHookContext`、`apply_failure_policy`、`hook_run_for_tool_use`（在 run id 后追加 `:tool_use_id`） | 用 `hook_run_for_tool_use` 的「hook 运行标识带 tool_use_id」思路做审计关联；失败策略用 Block/Continue 两档，不抄 codex 的 enum 形态 | S5；`crates/kiana-hooks/src/runner.rs`、`crates/kiana-hooks/src/audit.rs` |
| `reference_project/codex/codex-rs/hooks/src/events/permission_request.rs:37`、`:55`、`:61` | Apache-2.0 | `PermissionRequestRequest` / `PermissionRequestDecision` / `PermissionRequestOutcome` | 直接映射成 Kiana 的 `HookOutcome.permission_request`；allow 携带 updated_input、deny 携带 message | S7；`crates/kiana-hooks/src/output.rs` |
| `reference_project/codex/codex-rs/hooks/src/engine/dispatcher.rs:41`、`:80`、`:161` | Apache-2.0 | 选择 handler、逐 hook 摘要、FuturesUnordered 并发 | 只抄「选择 + 摘要」；并发不抄（见「明确不做」） | S3；`crates/kiana-hooks/src/runner.rs` |
| `reference_project/codex/codex-rs/hooks/src/engine/dispatcher.rs:155-203`、`engine/command_runner.rs:119-188` | Apache-2.0 | async handler 的调度：`HookExecutionMode::Async` 直接 `schedule_async_hook` 后跳过等待（`:169-180`）；完成后经 `result_sender.try_send` 回投（`:173`）；`schedule_async_task` 有并发上限与 `shutdown` | 只抄「异步分支不阻塞、完成结果回投、队列有界、可 shutdown」四件事；并发执行器不抄（Kiana 保持串行 + 单后台任务） | S8；`crates/kiana-hooks/src/runner.rs`、`crates/kiana-session/src/agent_session/hook_runtime.rs` |
| `reference_project/codex/codex-rs/hooks/src/engine/plugin_trust.rs:28`、`:97` | Apache-2.0 | `PluginHookTrust::verify`：`trusted_hash`/`trusted_content_hash` 不匹配即拒；`migrate_legacy_trust` | 改造成按 hook 内容的 SHA-256 集合（`hookTrust`）；legacy 迁移在本 WP 表现为「旧设置无 hookTrust 时默认不启用内容信任」 | S10；`crates/kiana-hooks/src/trust.rs`、`crates/kiana-config/src/settings/` |
| `reference_project/codex/codex-rs/config/src/hook_config.rs:15`、`:23`、`:31`、`:42` | Apache-2.0 | `HooksFile`/`HooksToml`/`HookStateToml{enabled, trusted_hash, trusted_content_hash}`/`ManagedHooksRequirementsToml` | `HookStateToml` 是「按 hook 存 enabled + 双哈希」的现成形状；Kiana 简化为内容哈希数组 + 全局开关 | S10；`crates/kiana-config/src/settings/schema.rs`、`crates/kiana-hooks/src/trust.rs` |
| `reference_project/codex/codex-rs/app-server-protocol/src/protocol/v2/hook.rs:21-42`、`protocol/v2/plugin.rs:562-620` | Apache-2.0 | 14 事件名（PreModelRequest/PostModelRequest/PreToolUse/PermissionRequest/PostToolUse/PreCompact/PostCompact/SessionStart/SessionEnd/UserPromptSubmit/SubagentStart/SubagentStop/Stop/Interrupt）；`HookSource`（System/User/Project/Mdm/…）；`HookMetadata`（key/eventName/handler/matcher/timeout/statusMessage/source/enabled/isManaged/currentHash/trustStatus） | 事件名与 `/hooks` 行字段直接对齐；`Interrupt`、Mdm/Plugin/Cloud 来源不抄；`isManaged`/`trustStatus` 改名 `source == Managed`/`trust_status` | S11；`crates/kiana-session/src/agent_session/hook_listing.rs`、`crates/kiana-interactive/src/components/hooks_dialog.rs` |
| `reference_project/codex/codex-rs/tui/src/hooks_rpc.rs:26-106`、`tui/src/startup_hooks_review.rs` | Apache-2.0 | TUI 侧 hook 列表拉取（`fetch_hooks_list`）、待审判定（`hook_needs_review`：Untrusted/Modified）、批量写回 `hooks.state`（`write_hook_trusts`）、启动时逐条信任审查 UI | 抄「列表 → 逐条 review → 批量写回」的状态机与写回失败提示；ratatui 布局按 `permissions_dialog.rs` 重写，不抄 codex RPC 层 | S11；`crates/kiana-interactive/src/components/hooks_dialog.rs` |
| `reference_project/codex/codex-rs/config/src/requirements_layers/hooks.rs:1-60` | Apache-2.0 | 多 policy/requirements 层的 hook 配置合并：事件 append-only；managed hook 目录冲突时按当前平台 fail-closed，非当前平台 first-filled | 用于 AC27 的 System/Managed/Enterprise 三层合并顺序与冲突诊断；Kiana 只取「policy 层合并、冲突 fail-closed」原则，不抄目录字段 | S10；`crates/kiana-config/src/settings/layers.rs`、`crates/kiana-session/src/agent_session/setup.rs` |
| `reference_project/qwen-code/packages/core/src/hooks/hooks-listing.ts:26-34`、`:36` | Apache-2.0 | `HooksListingDisabledReason` 枚举（bareMode/safeMode/allHooksDisabled/untrusted/pendingApproval/rejected/registryDisabled）、`HooksListingRow`：eventName/matcher/source/origin/enabled/disabledReason/trustGated/hookType/displayText | `disabledReason` 枚举与行结构直接作为 `/hooks` 与诊断的共用模型；去掉 bareMode/safeMode，保留 allHooksDisabled/untrusted/pendingApproval/rejected | S11；`crates/kiana-session/src/agent_session/hook_listing.rs` |
| `reference_project/qwen-code/packages/core/src/hooks/hookPlanner.ts:23`、`:47`、`:110` | Apache-2.0 | `getToolMatcherTargets`/`getHookMatcherTarget`/`hookEventSupportsMatcher`：哪些事件有 matcher、用哪个字段 | 与 `HookEvent::metadata()` 互相校验，防止两套表漂移 | S1；`crates/kiana-hooks/src/event.rs` |
| `reference_project/qwen-code/packages/core/src/hooks/hookRegistry.ts:24-35` | Apache-2.0 | `hookRegistryIdentity`：同一 source/event/matcher 内的去重身份 = `config.name`，否则 command/url/function id/prompt 的完整内容（**不是** source+event+matcher） | 只抄「身份 = 显式 name 优先，否则内容」的规则；`hookTrust` 哈希仍按 AC28 的规范化字段构造，不直接复用本函数 | S10；`crates/kiana-hooks/src/trust.rs` |
| `reference_project/qwen-code/packages/core/src/hooks/types.ts:91`、`:102`、`:108`、`:117-118` | Apache-2.0 | 事件全集、`CommandHookConfig`（env/shell/statusMessage `:102`）、`HttpHookConfig`（if/statusMessage `:117`/once `:118`）、执行结果聚合类型 | 只取 `statusMessage`/`if`/`once` 的字段命名；事件全集只用于确认 Kiana 不做的边界 | S2；`crates/kiana-hooks/src/config.rs` |
| `reference_project/qwen-code/packages/cli/src/ui/components/hooks/HooksManagementDialog.tsx` | Apache-2.0 | hook 管理对话框：列表、详情、启用/禁用、来源标记 | 交互动作裁剪为「查看 / 批准 / 全局开关」，布局参考 `permissions_dialog.rs` | S11；`crates/kiana-interactive/src/components/hooks_dialog.rs` |
| `reference_project/gemini-cli/packages/core/src/hooks/hookAggregator.ts`、`hookEventHandler.ts`、`hookPlanner.ts` | Apache-2.0 | 多 hook 结果聚合（决策优先级、输出拼接）与执行计划 | 只核对 Kiana 现有 `deny > ask > allow` 合并是否与业界一致；不新增聚合层 | S3；`crates/kiana-hooks/src/runner.rs`（只读核对） |

## 验收条件

通用约定：

- 所有新增/修改的落盘 JSON 与协议 JSON 必须经 `kiana_json`（`stringify`/`format_js_number`/
  `sort_js_keys`）；测试断言的是最终字节，不是 `serde_json::Value` 的 Debug 输出。
- 命令中的 nextest 过滤：文件级用 `-E 'binary(<测试文件名不带 .rs>)'`，用例级用
  `-E 'test(<用例名>)'`；两者都可直接复制执行。
- 「零失败」指 `cargo nextest run ...` 退出码 0 且汇总行 `0 failed`。

#### WP06-AC01 HookInput v2 字段契约与字节稳定

- 场景：Given 一次 PreToolUse（工具 bash、`tool_use_id="call_1"`、子代理内 `agent_id="a1"`、
  `agent_type="general"`），When 调用 `HookInput::to_json_string()`，Then 输出包含
  `tool_use_id`/`agent_id`/`agent_type`，且字段集合与顺序与快照逐字节一致；不适用字段不出现
  （不是 `null`）。
- 验证：新增 `crates/kiana-hooks/tests/hooks_input_v2.rs`，用例
  `pre_tool_use_json_is_byte_stable`、`subagent_stop_json_has_agent_fields`、
  `notification_json_has_message_and_type`、`permission_request_json_has_suggestions`；
  `cargo nextest run -p kiana-hooks -E 'binary(hooks_input_v2)'`。快照
  `hooks_input_v2__pre_tool_use_json_is_byte_stable.snap` 等（insta，需提交）。
  前置：`crates/kiana-hooks/Cargo.toml` 的 `[dev-dependencies]` 增加
  `insta = { workspace = true }`（workspace 已 pin `=1.43.2`，不新增外部版本）。
- 通过：4 个用例全过；快照中 `tool_use_id` 出现在 `tool_input` 之前、`agent_id` 仅在子代理
  输入出现；对 14 个事件分别序列化均不含 `null` 值。

#### WP06-AC02 主会话 tool_use_id 端到端等于 ToolCall.id

- 场景：Given hook 脚本把 stdin 落到临时文件，When 模型发起 `tool_call.id="call_abc"` 的 bash
  调用，Then 落盘 JSON 的 `tool_use_id` 等于 `"call_abc"`，且 PostToolUse 的同名字段相同。
- 验证：新增 `crates/kiana-session/tests/hooks_tool_use_id.rs`，用例
  `pre_and_post_share_tool_call_id`；`cargo nextest run -p kiana-session -E 'binary(hooks_tool_use_id)'`。
- 通过：用例断言两个文件中的 `tool_use_id` 均等于固定字符串 `call_abc`，且与
  `tool_results` 里的 `tool_call_id` 一致；无 hook 改写时两个 id 相同。

#### WP06-AC03 子代理内的 tool_use_id 与 agent 身份

- 场景：Given 父会话派生子代理（`agent_type="general"`），子代理发起工具调用
  `id="sub_call_1"`，When PreToolUse/PostToolUse 触发，Then 输入的 `tool_use_id="sub_call_1"`，
  `agent_id` 非空且在同一次子代理运行内稳定，`agent_type="general"`；不得是父会话的工具调用 id。
- 验证：`crates/kiana-session/tests/hooks_subagent.rs`，用例
  `subagent_hook_input_carries_agent_identity`；`cargo nextest run -p kiana-session -E 'binary(hooks_subagent)'`。
- 通过：断言 `tool_use_id == "sub_call_1"`、`agent_id` 两次事件相同且不等于父 `session_id`、
  `agent_type == "general"`；父会话记录中不存在 `sub_call_1` 的 hook 运行。

#### WP06-AC04 旧字段与旧配置兼容

- 场景：Given 只读 v1 字段的 hook 脚本（`session_id`/`tool_name`/`tool_input`）与不含任何新键的
  旧 settings（hooks 只有 `type/command/timeout/async`），When 会话启动并触发，Then 旧字段
  值/类型不变、新字段只为额外键、旧配置零诊断、hook 正常执行。
- 验证：`hooks_input_v2.rs::v1_field_subset_unchanged`（对 v1 子集做精确断言）；
  `crates/kiana-config/tests/hook_trust_settings.rs::legacy_settings_load_clean`；
  `cargo nextest run -p kiana-hooks -E 'binary(hooks_input_v2)'` 与
  `cargo nextest run -p kiana-config -E 'binary(hook_trust_settings)'`。
- 通过：v1 子集字段名与顺序与改动前快照一致；旧 settings 载入的 diagnostics 为空；
  既有 `crates/kiana-hooks/tests/hooks_integration.rs` 全绿。

#### WP06-AC05 14 事件元数据矩阵快照

- 场景：Given `HookEvent::ALL`，When 读取 `metadata()`（name/matcher_field/
  blocks_on_exit_two/feedback_on_exit_two/plain_stdout_is_context/accepts_additional_context/
  requires_tool_name/required_input_fields），Then 覆盖 14 个事件，且与文档矩阵一致。
- 验证：新增 `crates/kiana-hooks/tests/hooks_event_matrix.rs`，用例
  `event_metadata_matrix_matches_snapshot`、`all_events_roundtrip_names`；快照
  `hooks_event_matrix__event_metadata_matrix_matches_snapshot.snap`；
  `cargo nextest run -p kiana-hooks -E 'binary(hooks_event_matrix)'`。
- 通过：快照含 14 行；`from_name(as_str(e)) == Some(e)` 对全部事件成立；
  `SubagentStart`/`SubagentStop` 的 matcher 为 `agent_type`，`Notification` 为
  `notification_type`，`PermissionRequest` 为 `tool_name`；`blocks_on_exit_two` 在
  `PermissionRequest`/`SubagentStop` 为 true、`Notification`/`SubagentStart` 为 false。

#### WP06-AC06 `if` 解析与诊断（负例）

- 场景：Given handler 配 `"if": "Bash(git commit:*)"` 合法；Given
  `"if": "Bash(git commit"`（缺右括号）、`"if": "NotATool(x)"`（未知工具）、把 `if` 配在
  `SessionStart` 上，When 构建 registry，Then 合法规则生效，非法规则使**该条** hook 被禁用并产生
  `hook_config_invalid_if` 诊断，其他 hook 与会话不受影响。
- 验证：`crates/kiana-hooks/tests/hooks_config_v2.rs`，用例
  `invalid_if_is_disabled_with_diagnostic`、`if_on_unsupported_event_is_diagnostic`、
  `valid_if_compiles`；`cargo nextest run -p kiana-hooks -E 'binary(hooks_config_v2)'`。
- 通过：诊断数量/级别/`hook_index` 与预期一致；禁用 hook 不出现在 `matching_hooks` 结果；
  `valid_if_compiles` 断言编译出的条件对 `bash` + `{"command":"git commit -m x"}` 返回 true；
  不 panic、不返回 `Err` 中断启动。

#### WP06-AC07 `once`/`statusMessage`/`asyncRewake` 配置解析（含类型错误）

- 场景：Given 三个布尔/字符串字段合法，When 解析，Then 结构体字段为对应值；Given
  `"once": "yes"`（字符串）、`"asyncRewake": 1`（数字）、`"statusMessage": 42`，Then 返回带
  字段路径的配置错误（不静默转 false）。
- 验证：`hooks_config_v2.rs::once_status_message_async_rewake_parse`、
  `wrong_types_are_typed_errors_with_field_path`；
  `cargo nextest run -p kiana-hooks -E 'binary(hooks_config_v2)'`。
- 通过：错误 `Display` 含 `hooks.<Event>.<i>.hooks.<j>.once` 形式的路径；合法配置解析后
  `once == true`、`async_rewake == true`、`status_message == Some("linting")`。

#### WP06-AC08 `prompt` handler 解析与校验（负例）

- 场景：Given `{"type":"prompt","prompt":"check $ARGUMENTS"}`，Then 解析为 Prompt 变体且
  默认 timeout 30s；Given 缺 `prompt`、`prompt` 为空串、`timeout: 0`、`timeout: 3601`，Then
  分别返回配置错误；Given `model` 缺省，Then 为 `None`（由会话选默认）。
- 验证：`hooks_config_v2.rs::prompt_handler_requires_prompt`、
  `prompt_handler_timeout_bounds`、`prompt_handler_model_optional`；
  `cargo nextest run -p kiana-hooks -E 'binary(hooks_config_v2)'`。
- 通过：4 个负例均得到 `HookConfigError`（非 panic），正例字段值精确匹配。

#### WP06-AC09 子代理每个工具调用都有 PreToolUse/PostToolUse(Failure)

- 场景：Given 子代理依次调用成功工具 A、失败工具 B、以及经 `NestedToolScope` 执行的工具 C，
  When 统计 hook 运行，Then 顺序为 `Pre(A) → Post(A) → Pre(B) → PostFailure(B) → Pre(C) → Post(C)`，
  每个事件的 `tool_use_id` 与对应调用一致，且不存在「执行了工具但没有 Pre」的记录。
- 验证：`crates/kiana-session/tests/hooks_subagent.rs::subagent_tool_calls_emit_pre_and_post`、
  `subagent_tool_failure_emits_post_tool_use_failure`、
  `nested_scope_tool_emits_pre_and_post`；`cargo nextest run -p kiana-session -E 'binary(hooks_subagent)'`。
- 通过：审计记录按上述顺序排列，数量为 6；每个 `Pre` 与紧随的 `Post/PostFailure` 共享
  `tool_use_id`；失败工具的错误文本出现在 `PostToolUseFailure` 的 `tool_response` 中。

#### WP06-AC10 子代理 deny/updatedInput 的生效顺序

- 场景：Given 子代理 PreToolUse hook 返回 deny，When 调用工具，Then 工具未执行、模型收到
  拒绝原因；Given hook 返回 allow + `updatedInput` 把 `command` 从 `echo a` 改成 `echo b`，
  Then 实际执行的是 `echo b`，执行后再触发 PostToolUse 且其 `tool_input` 为改写后的值。
- 验证：`hooks_subagent.rs::subagent_pre_tool_use_deny_blocks_before_permission`、
  `subagent_updated_input_reaches_tool`；`cargo nextest run -p kiana-session -E 'binary(hooks_subagent)'`。
- 通过：deny 用例中工具执行计数为 0、子代理工具结果为 `is_error=true` 且含 hook 的 reason；
  updatedInput 用例中工具输出为 `b`，PostToolUse 输入 `command == "echo b"`。

#### WP06-AC11 子代理 hook ask 走审批/失败关闭（负例）

- 场景：Given 子代理 PreToolUse 返回 ask，When 配置了 approval broker，Then 向 broker 发起一次
  审批并按其结果执行；When 无 broker（headless 子代理），Then 直接拒绝（fail-closed），不得
  静默执行。
- 验证：`hooks_subagent.rs::subagent_pre_tool_use_ask_uses_broker`、
  `subagent_pre_tool_use_ask_without_broker_is_denied`；
  `cargo nextest run -p kiana-session -E 'binary(hooks_subagent)'`。
- 通过：broker 用例中审批请求数 1、批准后工具执行 1 次；无 broker 用例中工具执行 0 次、
  结果为错误且含 "requires approval" 语义。

#### WP06-AC12 deny cap 与递归深度在父子间共享

- 场景：Given 同一回合计数已到 7，子代理里再触发第 8、9 次 deny，When 合并决策，Then 第 8 次
  仍是 deny、第 9 次降级为 ask（现有 `DEFAULT_MAX_DENIES_PER_TURN=8`）；Given 父会话 hook 深度
  为 4，子代理触发 hook，Then 转发 `KIANA_HOOK_DEPTH=5`，再深一层得到 typed
  `HookError::RecursionLimit`（不 panic）。
- 验证：`hooks_subagent.rs::deny_cap_is_shared_across_subagent_boundary`、
  `hook_depth_includes_subagent_depth`；`cargo nextest run -p kiana-session -E 'binary(hooks_subagent)'`。
- 通过：第 8/9 次决策分别为 deny/ask 且 `deny_cap_reached` 只在第 9 次为 true；深度用例中
  子代理 hook 进程读到的环境变量为 `5`，第二层子代理得到 typed error 且 `runs` 有警告记录。

#### WP06-AC13 主会话早期路径覆盖（含安全地板负例）

- 场景：Given 工具调用需要审批且用户批准后执行，Then 产生 PreToolUse 与 PostToolUse；Given
  扩展自定义工具走 `tool_permission_refusal` 的直执行路径（`tool_policy.rs:241`），Then 在执行前
  产生 PreToolUse、执行后产生 PostToolUse；Given 调用被 `safety_floor_refusal`（`tool_policy.rs:505`）
  静态拒绝，Then **不**产生 PreToolUse（文档化例外），且 hook 无法把它放行。
- 验证：`crates/kiana-session/tests/hooks_coverage.rs::ask_approved_call_emits_pre_tool_use`、
  `extension_tool_emits_pre_tool_use`、`safety_floor_rejected_call_skips_hooks`；
  `cargo nextest run -p kiana-session -E 'binary(hooks_coverage)'`。
- 通过：前两例审计中 `Pre/Post` 各 1 条且 `tool_use_id` 匹配；第三例 hook 运行数 0、工具结果
  为错误、hook 返回 allow 也仍然拒绝。

#### WP06-AC14 SubagentStart 触发与上下文注入

- 场景：Given 配置 SubagentStart hook 输出纯文本 `"be terse"`（exit 0），When 子代理启动，
  Then 事件一次、`agent_id`/`agent_type` 有值、`"be terse"` 作为 additionalContext 进入子代理
  首轮请求；Given hook exit 2，Then 不阻塞子代理启动，只记 warning 与审计。
- 验证：`crates/kiana-session/tests/hooks_events_v2.rs::subagent_start_context_reaches_first_request`、
  `subagent_start_exit_two_is_ignored_with_warning`；
  `cargo nextest run -p kiana-session -E 'binary(hooks_events_v2)'`。
- 通过：首轮请求的消息文本包含 `be terse`；事件计数 1；exit 2 用例中子代理正常运行结束、
  无 deny、审计 outcome 为 warning。

#### WP06-AC15 SubagentStop 反馈重跑与有界终止（负例）

- 场景：Given SubagentStop hook 对第一次结束 exit 2 且 stderr 为 `"add tests"`，Then 子代理收到
  该反馈并再次运行，第二次 hook 输入 `stop_hook_active=true`；Given hook 永远 exit 2，Then 最多
  重跑 3 次后停止并给出警告，不得死循环。
- 验证：`hooks_events_v2.rs::subagent_stop_feedback_reruns_subagent`、
  `subagent_stop_retries_are_bounded`；`cargo nextest run -p kiana-session -E 'binary(hooks_events_v2)'`。
- 通过：第一例中模型请求数 2、第二次请求含 `add tests`、第二次输入 `stop_hook_active == true`；
  第二例总请求数 ≤ 初始 + 3，最终以警告结束，测试 30s 内完成。

#### WP06-AC16 PermissionRequest：预批/否决/改写（含安全地板负例）

- 场景：Given 某工具调用原本需要审批，When PermissionRequest hook 返回
  `allow + updatedInput`，Then 不弹审批卡、按改写参数执行；When hook 返回
  `deny + message` 或 exit 2，Then 不弹审批卡、工具被拒且原因进入模型上下文；Given 工具被
  safety floor 拒绝，Then hook allow 不能放行。
- 验证：`hooks_events_v2.rs::permission_request_allow_skips_prompt_and_rewrites_input`、
  `permission_request_deny_prevents_prompt`、`permission_request_exit_two_denies`、
  `permission_request_allow_cannot_override_safety_floor`；
  `cargo nextest run -p kiana-session -E 'binary(hooks_events_v2)'`。
- 通过：第一例审批卡事件 0 次、执行参数为改写值；第二、三例审批卡事件 0 次、工具结果错误
  且含 message；第四例工具结果仍为安全地板拒绝，hook 的 allow 只出现在审计里。

#### WP06-AC17 Notification 三类触发与不可阻塞（负例）

- 场景：Given 配置 `matcher: "permission_prompt"` 与另一个无 matcher 的 Notification hook，
  When 弹出审批，Then 两个 hook 都收到 `notification_type="permission_prompt"`、
  `message`/`title` 非空，matcher 命中计数各 1；When 回合结算进入空闲，Then
  `idle_prompt` 触发一次；When 后台任务完成，Then `background_task_completed` 触发一次；
  Given Notification hook exit 2，Then 不阻塞、不改变任何工具/审批结果，只记 warning。
- 验证：`hooks_events_v2.rs::notification_fires_on_permission_prompt`、
  `notification_fires_on_idle_prompt`、`notification_fires_on_background_completion`、
  `notification_exit_two_never_blocks`；`cargo nextest run -p kiana-session -E 'binary(hooks_events_v2)'`。
- 通过：三种触发各 1 条审计且 `notification_type` 精确匹配；exit 2 用例中审批/工具结果与无
  hook 基线逐字段相同；每种触发只产生一次（无重复通知）。

#### WP06-AC18 新事件同样受 disableAllHooks 与来源信任约束

- 场景：Given user 层同一份配置同时含 SubagentStart/Stop、PermissionRequest、Notification hook，
  When user settings `disableAllHooks=true`（非 policy 层），Then 四个事件运行数均为 0（四者都
  不是 Managed）；When 项目未受信，Then Project/Local 的这四类 hook 均不运行，User 的仍运行；
  policy 层关闭时连 Managed 也 0（由 AC26 覆盖）。
- 验证：`crates/kiana-session/tests/hooks_trust_wiring.rs::disable_all_hooks_suppresses_new_events`、
  `untrusted_project_new_events_do_not_run`；
  `cargo nextest run -p kiana-session -E 'binary(hooks_trust_wiring)'`。
- 通过：审计中对应事件计数为 0；User 来源计数 ≥1；子代理与会话均正常完成。

#### WP06-AC19 `if` 匹配语义矩阵

- 场景：矩阵（输入 → 期望）：`if="Bash(git commit:*)"` + bash `{"command":"git commit -m x"}` →
  命中；同 if + `{"command":"git status"}` → 不命中；`if="Bash(git commit:*)"` + `matcher:"Read"`
  → 不命中（matcher 与 if 是 AND）；`if="Edit(**/src/**)"` + edit `{"file_path":"/p/src/a.rs"}`
  → 命中，`/p/docs/a.md` → 不命中；`if="mcp__srv__tool"` + 同名工具 → 命中；
  未知工具 + `if="Unknown(x)"` → 不命中；无 `if` → 恒命中。
- 验证：新增 `crates/kiana-hooks/tests/hooks_if.rs`，用例 `if_bash_git_commit_matches_only_commit`、
  `if_and_matcher_are_anded`、`if_edit_path_glob`、`if_tool_name_only`、`if_absent_matches_all`、
  `unknown_tool_content_condition_is_false`；`cargo nextest run -p kiana-hooks -E 'binary(hooks_if)'`。
- 通过：6 个用例全过；矩阵每一行用一条断言表达；复合命令 `git commit -m x && rm -rf /` 对
  `Bash(git commit:*)` 不命中（沿用 kiana-permissions 的复合命令不收窄放行原则）。

#### WP06-AC20 `once` 语义

- 场景：Given `once: true` 的 hook，When 两次命中且第一次 exit 0，Then 只运行 1 次；When 第一次
  exit 2（失败），Then 第二次仍运行；When 同一会话内父子代理并发触发，Then 只运行 1 次
  （由 turn 锁串行化）；When 新会话启动，Then 该 hook 重新可用（未持久化移除）。
- 验证：`crates/kiana-hooks/tests/hooks_once.rs::once_success_removes_hook`、
  `once_failure_keeps_hook`、`once_is_not_persisted`；
  `cargo nextest run -p kiana-hooks -E 'binary(hooks_once)'`；并发用例放
  `crates/kiana-session/tests/hooks_subagent.rs::once_hook_runs_once_across_subagents`。
- 通过：运行计数分别为 1/2/1/1；新会话用例重新构建 registry 后计数为 1；并发用例父+子代理
  共命中 4 次但只运行 1 次。

#### WP06-AC21 `statusMessage` 事件与 TUI 呈现

- 场景：Given hook 配 `"statusMessage": "running linters"`，When 开始执行，Then 发出
  `HookStarted{hook_event, status_message:"running linters"}`，结束后发出 `HookFinished`；
  TUI 状态区显示该文案，结束后消失。
- 验证：`crates/kiana-session/tests/hooks_events_v2.rs::hook_started_carries_status_message`（断言
  两个事件的字段与顺序）；新增 `crates/kiana-interactive/tests/hooks_status_line.rs::status_line_shows_hook_message`
  + insta 快照 `hooks_status_line__status_line_shows_hook_message.snap`；
  `cargo nextest run -p kiana-session -E 'binary(hooks_events_v2)'` 与
  `cargo nextest run -p kiana-interactive -E 'binary(hooks_status_line)'`。
  前置：`crates/kiana-interactive/Cargo.toml` 的 `[dev-dependencies]` 增加
  `insta = { workspace = true }`（该 crate 目前没有 insta）。
- 通过：事件字段精确匹配且 `HookStarted` 在 `HookFinished` 之前；快照缓冲区包含
  `running linters`，`HookFinished` 后的快照不含该文案。

#### WP06-AC22 asyncRewake 唤醒

- 场景：Given `asyncRewake: true` 的 PreToolUse hook 睡眠 300ms 后 exit 2（stderr `"blocked by lint"`），
  When 工具调用继续，Then 工具不被阻塞、hook 先返回；后台完成后会话收到一条 system-reminder
  形式的消息并触发新的模型请求，消息文本包含 `blocked by lint`；Given 后台 exit 0 或 1，Then
  不唤醒；Given 同一 `(event, tool_use_id, hook)` 重复完成，Then 只入队 1 条；待处理队列上限 100。
- 验证：新增 `crates/kiana-session/tests/hooks_async_rewake.rs::async_rewake_exit_two_wakes_agent`、
  `async_rewake_exit_zero_does_not_wake`、`async_rewake_dedupes_and_caps`；
  `cargo nextest run -p kiana-session -E 'binary(hooks_async_rewake)'`。
- 通过：第一例模型请求数从 1 变 2，第二次请求消息含 `<hook-async-rewake>` 包裹与 stderr；
  第二例请求数不变；第三例入队条数 1，发送 101 条时长度保持 100（最旧丢弃）。

#### WP06-AC23 asyncRewake 关闭与取消安全（负例）

- 场景：Given 一个 5s 的后台 hook 正在运行，When 会话被取消/关闭，Then 进程组在 2s 内被杀
  （无孤儿）、会话任务在 5s 内退出、关闭后不再产生唤醒消息；Given hook 超过 timeout，Then
  记 warning、不唤醒、不 panic。
- 验证：`crates/kiana-hooks/tests/hooks_async_rewake.rs::shutdown_kills_process_group`、
  `timeout_does_not_wake`；`cargo nextest run -p kiana-hooks -E 'binary(hooks_async_rewake)'`
  （用例内 `tokio::time::timeout(Duration::from_secs(10), ...)` 兜底）。
- 通过：`ps` 检查进程组无残留（用例在 unix 下读 `/proc/<pid>` 不存在）；会话 join 在 10s 内
  返回；唤醒队列为空；审计 outcome 为 Timeout 且有 warning。

#### WP06-AC24 prompt handler 决策

- 场景：Given `prompt: "Check: $ARGUMENTS"`，When PreToolUse 触发，Then 提供给模型的 prompt 含
  工具输入 JSON；模型回 `{"ok": true}` → 决策 allow；回 `{"ok": false, "reason": "no rm"}` →
  deny 且 reason=`no rm`；`$ARGUMENTS` 无占位符时 JSON 追加到末尾；`model` 指定时用该模型，
  未指定时用会话默认 hook 模型并写入审计。
- 验证：`crates/kiana-hooks/tests/hooks_prompt_handler.rs::prompt_hook_renders_arguments_and_parses_ok_false`
  （用测试内实现的假 executor）；`crates/kiana-session/tests/hooks_prompt_session.rs::prompt_hook_denies_with_reason_from_faux_model`、
  `prompt_hook_selected_model_is_recorded`；`cargo nextest run -p kiana-hooks -E 'binary(hooks_prompt_handler)'`
  与 `cargo nextest run -p kiana-session -E 'binary(hooks_prompt_session)'`。
- 通过：模型请求中的 system/user 文本包含 `Check:` 与输入 JSON；deny reason 逐字进入工具结果；
  审计 `handler` 字段记录 `prompt:<model>`。

#### WP06-AC25 prompt handler 失败降级（负例）

- 场景：Given executor 返回非法 JSON、缺 `ok`、或超时，When PreToolUse 触发，Then 视为
  non-blocking error：记 warning、不产生 allow/deny（工具按原流程继续）、会话不崩；
  对 Stop 事件同理不阻塞回合结束。
- 验证：`hooks_prompt_handler.rs::invalid_prompt_json_is_non_blocking`、
  `prompt_hook_timeout_is_non_blocking`；`hooks_prompt_session.rs::prompt_hook_failure_does_not_change_tool_flow`；
  `cargo nextest run -p kiana-hooks -E 'binary(hooks_prompt_handler)'` 与
  `cargo nextest run -p kiana-session -E 'binary(hooks_prompt_session)'`。
- 通过：三例工具均执行、审计 outcome 为 warning 且带原因；Stop 用例回合正常结束；
  执行器超时在 10s 内返回。

#### WP06-AC26 disableAllHooks 两级语义（policy vs 非 policy）

- 场景：Given user settings `"disableAllHooks": true`，PreToolUse/SessionStart/Notification/
  SubagentStop hook 配在 user/project/local 层，managed 层另有 hook M，When 会话与子代理运行，
  Then 非 Managed 的四个事件运行数 0、M 仍运行（非 policy 设置不能关掉 policy hook）；When
  `disableAllHooks` 改为 false 后同一进程按新配置重建，Then hook 恢复；Given **policy 层
  （System/Managed/Enterprise 任一层）** `"disableAllHooks": true`，Then 包括 M 在内全部为 0。
  `/hooks` 行状态：非 policy 情形下 user/project/local 行 `disabledReason="allHooksDisabled"`、
  Managed 行 enabled；policy 情形下所有行 `allHooksDisabled` 且全局开关只读。
- 验证：`crates/kiana-session/tests/hooks_trust_wiring.rs::non_policy_disable_all_hooks_keeps_managed_running`、
  `policy_disable_all_hooks_blocks_including_managed`、`non_policy_disable_all_hooks_false_restores`；
  `cargo nextest run -p kiana-session -E 'binary(hooks_trust_wiring)'`；`/hooks` 行断言由 AC31 的
  两个快照覆盖（普通关闭与 policy 全禁各一份）。
- 通过：审计计数按 0/≥1/0 三档精确匹配；M 的审计 source=`managed`；`/hooks` 快照逐行匹配；
  policy 态下切换命令不写文件（文件字节与 mtime 均不变，与 AC32 的只读用例交叉验证）。
- 实现约束：`disableAllHooks` 的逐键来源必须可判定（policy vs 非 policy）。若 WP01 未提供
  per-key provenance，S10 需直接遍历 `ConfigLayer` 读取该键；禁止只看合并后的 bool。

#### WP06-AC27 allowManagedHooksOnly 只跑 Managed（修复现状 bug）

- 场景：Given `allowManagedHooksOnly: true`，policy hook A 来自 System 层、A2 来自 Managed 层、
  A3 来自 Enterprise 层，user 层 hook B，project 层 hook C，When 会话运行，Then A/A2/A3 都执行
  （三者审计 source 均为 `managed`，即使项目未受信、即使 B/C 与它们同 event/matcher），B/C 不
  执行；Given false，Then A/A2/A3 + B/C 都执行（B/C 受各自来源信任约束）；Given policy hook 与
  user hook 命中同一 event/matcher，Then `matching_hooks` 的执行顺序为 Local→Project→User→
  Managed（Managed 优先级最高、最后执行，`updatedInput` 链以 policy 层收尾）；Given
  `hooksRequireApproval=true`，Then Managed hook 不进入 `pendingApproval`（管理员内容天然受信）。
- 验证：`hooks_trust_wiring.rs::managed_only_runs_all_policy_layers`、
  `managed_only_ignores_user_project_local`、`managed_source_name_is_stable`、
  `managed_runs_last_in_matching_order`、`managed_hook_never_pending_approval`；
  `cargo nextest run -p kiana-session -E 'binary(hooks_trust_wiring)'`。
- 通过：三例计数分别为 A/A2/A3 各 1 且 B=C=0、五者各 1、顺序断言 source 序列以 `managed` 结尾；
  审计 source 字段为 `managed`；Managed 行 `trustStatus="managed"` 且 `enabled=true`；managed-only
  下 `/hooks` 不显示 user/project/local 行（AC31 快照）。
- 实现约束：`setup.rs:290-295` 的 `match layer.source` 必须把 `System`/`Managed`/`Enterprise`
  都映射到 `HookSource::Managed`（不能只映射 `Managed`）；`HookSource::priority` 增加
  `Managed = 3`（Local 0/Project 1/User 2 不变），`requires_trust` 对 Managed 恒 false。

#### WP06-AC28 hookTrust 哈希规范与 pending 门控（负例）

- 哈希输入（唯一规范）：`kiana_json::stringify` 序列化
  `{"v":1,"event":<event name>,"matcher":<string|null>,"type":<"command"|"prompt"|"http">,
  "if":<string|null>,"payload":<command|prompt|url 原文>}`（键按 `sort_js_keys` 的 JS 顺序），
  对 UTF-8 字节做 SHA-256，存小写 hex。`v` 是哈希版本常量（`TrustHasher::HASH_VERSION`，测试可
  `with_version` 注入）；`timeout`/`statusMessage`/`once`/`async`/`asyncRewake` **不**参与。
  哈希是 < 2 KiB 的同步计算，禁止 `spawn_blocking`/另起线程（LocalSet 约束）。
- 场景：Given `hooksRequireApproval=true` 且 project hook 尚未批准，When 触发，Then 不执行、
  `/hooks` 行 `disabledReason="pendingApproval"`，审计不产生运行；Given 通过 `/hooks` 批准，
  Then 下一回合起执行；Given 批准后把 hook 的 command 改一个字符（重启），Then 新哈希未批准、
  重新 pending；Given 同一 hook 在 user 层与 project 层内容完全相同，Then 一次批准对两者生效；
  Given Managed 来源 hook，Then 不受 `hooksRequireApproval` 门控。
- 验证：`crates/kiana-hooks/tests/hooks_trust.rs::hash_is_stable_and_normalized`、
  `hash_is_key_order_and_whitespace_insensitive`、`hash_excludes_non_security_fields`、
  `changed_content_produces_new_hash`、`identical_content_shares_hash`；
  `hooks_trust_wiring.rs::unapproved_hook_is_pending_and_does_not_run`、
  `approval_unblocks_next_turn`、`content_change_requires_reapproval`、
  `managed_hook_bypasses_content_approval`；
  `cargo nextest run -p kiana-hooks -E 'binary(hooks_trust)'` 与
  `cargo nextest run -p kiana-session -E 'binary(hooks_trust_wiring)'`。
- 通过：同一逻辑 hook 的等价写法（键序/空白不同、无关字段不同）哈希相同；command 任一字符变化
  哈希不同；pending 期间运行数 0、审批后 1；内容变更后再次为 0；跨层同内容只产生 1 个哈希值；
  Managed 在 `hooksRequireApproval=true` 下运行数 1 且无 pendingApproval 诊断。
- 实现约束：`matching_hooks` 返回 `Vec<&RegisteredHook>`，`once` 成功移除与 trust 门控不得在
  借用期间修改 registry；先收集索引/身份，循环结束后统一移除（见 S3/S10）。

#### WP06-AC29 hookTrust 存储与兼容

- 场景：Given 批准一个 user 层 hook，When 读取 user settings 文件，Then 顶层 `hookTrust` 为按
  JS 默认字符串排序、去重的 SHA-256 小写 hex 数组，字节由 `kiana_json` 写出且**无结尾换行**
  （与 `settings/mod.rs:31-34` 的 `stringify_pretty` 写盘一致；fixture 必须是「有内容、末字符
  为 `]`」的精确字节，不能按 JSON 语义比较）；Given Project 或 Local 层 settings 写
  `hookTrust`，Then 两层都被忽略并各产生 `hook_trust_in_project_layer_ignored` 警告（仓库控制
  的文件不能自批，诊断带 layer source）；Given 旧 settings 无 `hookTrust`/`hooksRequireApproval`，
  Then 正常载入、diagnostics 为空、内容信任按默认 false 生效。
- 验证：`crates/kiana-config/tests/hook_trust_settings.rs::hook_trust_is_sorted_array_in_user_settings`、
  `project_and_local_layer_hook_trust_are_ignored_with_warning`、`legacy_settings_load_clean`；
  `cargo nextest run -p kiana-config -E 'binary(hook_trust_settings)'`。
- 通过：`assert_eq!(std::fs::read(path)?, include_bytes!("fixtures/hook_trust_user_settings.json"))`
  逐字节相等，fixture 末字节为 `0x5D`（`]`）而非换行；Project/Local 各 1 条警告且对应 hook 未
  获信任；旧配置 diagnostics 为空且 `hooksRequireApproval == false`。

#### WP06-AC30 来源信任与内容信任是 AND（负例）

- 场景：Given 项目未受信，但 user 层已把某个 project hook 的哈希加入 `hookTrust`（手工写入），
  When 运行，Then 该 project hook 仍不执行（来源信任优先）；Given 项目受信 + 哈希已批准，
  Then 执行。
- 验证：`hooks_trust_wiring.rs::approved_hash_does_not_bypass_project_trust`、
  `trusted_project_and_approved_hash_runs`；
  `cargo nextest run -p kiana-session -E 'binary(hooks_trust_wiring)'`。
- 通过：第一例运行数 0；第二例 1；`/hooks` 第一例行显示 `untrusted` 而非 `pendingApproval`。

#### WP06-AC31 `/hooks` 面板列表（快照）

- 场景：Given 14 个事件各配至少 1 个 hook（含 user/project/local/managed 四来源；user 层
  `disableAllHooks=true` 使一个 user hook 为 `allHooksDisabled`、但 managed 行仍 enabled；
  一个未受信 project hook 为 `untrusted`；一个未批准 hook 为 `pendingApproval`；一个内容非法
  被禁用为 `rejected`），When 执行 `/hooks`，Then 面板按事件分组，每行含来源、matcher、handler
  类型、`statusMessage` 或命令摘要、状态；被禁用行显示 `disabledReason`；`allowManagedHooksOnly`
  时不显示 user/project/local 行；Given policy 层 `disableAllHooks=true`，Then 另有一份快照中
  所有行（含 managed）为 `allHooksDisabled`，全局开关显示只读。
- 验证：`crates/kiana-interactive/tests/components_hooks_dialog.rs::hooks_dialog_lists_events_and_disabled_reasons`
  与 `hooks_dialog_policy_disable_all_is_readonly`，快照
  `components_hooks_dialog__hooks_dialog_lists_events_and_disabled_reasons.snap`、
  `...__hooks_dialog_managed_only.snap`、`...__hooks_dialog_policy_disable_all.snap`；
  `cargo nextest run -p kiana-interactive -E 'binary(components_hooks_dialog)'`。
  前置：`crates/kiana-interactive/Cargo.toml` 加 dev-dep `insta = { workspace = true }`。
- 通过：快照含 14 个事件标题；非 policy 快照中 4 种 `disabledReason` 各出现一次且 managed 行
  enabled；policy 快照每行 `allHooksDisabled`；切到 managed-only 后 user/project/local 行数量为 0。

#### WP06-AC32 `/hooks` 批准与全局开关写回（含失败回滚）

- 场景：Given pending 的 hook，When 在面板确认批准，Then `hookTrust` 写入 **user** settings
  （无论该 hook 来自 project 还是 local）且该 hook 下一回合可执行（无需重启）；When 切换
  `disableAllHooks`，Then user settings 更新且立刻生效；Given policy 层已设 `disableAllHooks=true`，
  Then 开关只读、提示来源为 policy，切换不写任何文件；Given settings 文件只读（模拟写入失败），
  Then 面板显示错误、内存状态与磁盘文件均保持原值（fail-closed），hook 仍不可执行。
- 验证：`components_hooks_dialog.rs::approve_writes_hook_trust_and_enables_hook`、
  `toggle_disable_all_hooks_persists`、`policy_toggle_is_readonly`、
  `write_failure_leaves_state_unchanged`；
  `cargo nextest run -p kiana-interactive -E 'binary(components_hooks_dialog)'`；
  会话侧生效由 `hooks_trust_wiring.rs::approval_unblocks_next_turn` 交叉验证。
- 通过：写后文件字节精确匹配期望（无结尾换行；未修改的顶层键保持原顺序/内容）；只读失败用例中
  读取到的设置与写前一致、错误事件非空、hook 运行数 0；policy 只读用例文件 mtime 与字节不变。

#### WP06-AC33 headless 兼容

- 场景：Given 非交互（headless）会话配置了 PreToolUse/SubagentStop hook，When 运行一次任务，
  Then hook 正常执行且 `tool_use_id` 等字段齐全；Given headless 下 `hooksRequireApproval=true`
  且 project hook 未批准，Then 该 hook 不执行（fail-closed）、产生 pendingApproval 诊断、会话继续
  并以 0 退出（不得因无 UI 卡住或 panic）；`/hooks` 不注册到 headless 命令表，输入 `/hooks` 作为
  普通消息处理且不崩溃；headless 下 Notification 只写审计，不等待用户。
- 验证：新增 `crates/kiana-session/tests/hooks_headless.rs::hooks_run_in_headless_session`、
  `unapproved_hook_is_skipped_in_headless`、`notification_is_audit_only_in_headless`；
  `cargo nextest run -p kiana-session -E 'binary(hooks_headless)'`；
  `! grep -Rq '"/hooks"' crates/kiana-coding-agent/src`（headless 二进制无注册点）且
  `grep -q 'hooks' crates/kiana-interactive/src/interactive_mode/commands/panels.rs`（交互侧有注册）。
- 通过：headless 会话审计中已批准 Pre/SubagentStop 各 ≥1 且字段齐全；未批准用例运行数 0、诊断
  含 pendingApproval、退出码 0；两条 grep 的退出码分别为 1 与 0；headless 无任何等待用户的
  ApprovalRequested 事件。

#### WP06-AC34 文档与依赖登记

- 场景：Given 本 WP 完成，When 检查文档，Then `docs/hooks.md` 存在，含：14 事件矩阵、
  `HookInput` 字段表、exit code 契约、`if`/`once`/`asyncRewake`/`statusMessage`/`prompt` 说明、
  `disableAllHooks` 两级语义/`allowManagedHooksOnly`（含 System/Managed/Enterprise 映射）/
  `hookTrust` 的哈希规范、存储位置（user settings，无结尾换行）与 Managed 免审批、subagent
  行为、SIGKILL 不回收孤儿子进程的限制；`ARCHITECTURE.md` 依赖表（`:131` 附近）把
  `kiana-hooks` 行改成 `kiana-hooks -> kiana-json, kiana-permissions`，§4 记录 `hookTrust` 的
  哈希版本常量 `v1` 与「新增键、无迁移、旧数据=空信任」；`docs/START_HERE.md` 增加指向
  `docs/hooks.md` 的一行。
- 验证：
  - `test -f docs/hooks.md && grep -q "SubagentStart" docs/hooks.md && grep -q "hookTrust" docs/hooks.md && grep -q "tool_use_id" docs/hooks.md && grep -q "SIGKILL" docs/hooks.md && grep -q "docs/hooks.md" docs/START_HERE.md`
  - 依赖边（不能只 grep `kiana-permissions`，因为 kiana-session 行本来就命中）：
    `grep -Eq 'kiana-hooks[[:space:]]*->[[:space:]].*kiana-permissions' ARCHITECTURE.md`
  - 文档矩阵契约测试：新增 `crates/kiana-hooks/tests/hooks_doc.rs::docs_event_matrix_matches_hook_event_all`，
    读取 `../../docs/hooks.md`，解析「事件矩阵」表的首列事件名，与 `HookEvent::ALL` 比较；
    `cargo nextest run -p kiana-hooks -E 'binary(hooks_doc)'`。
- 通过：前两条命令退出码 0；doc 契约测试断言集合相等（14 个，顺序不计），事件多/少/拼错都失败
  （不再用 `grep -c` 人工核对）；文档不含「TS 源：packages/...」式强制溯源要求（ADR-016）。

#### WP06-AC35 既有测试零回归与静态检查

- 场景：Given 全部改动落地，When 跑相关 crate 测试与 clippy，Then 既有 hooks 用例全绿、无新增
  warning、无 `cargo fmt` 改动。
- 验证：
  `cargo nextest run -p kiana-hooks`；`cargo nextest run -p kiana-session`；
  `cargo nextest run -p kiana-config`；`cargo nextest run -p kiana-interactive`；
  `cargo test --doc -p kiana-hooks -p kiana-session`（nextest 不覆盖 doctest，改过公开 API 文档
  示例时必须单独跑）；
  `cargo clippy -p kiana-hooks -p kiana-session -p kiana-config -p kiana-interactive --all-targets`；
  `cargo fmt --check -p kiana-hooks -p kiana-session -p kiana-config -p kiana-interactive`。
- 通过：四个 nextest 命令 `0 failed` 且 doctest `0 failed`；clippy 与改动前基线相比无新增
  warning（保存改动前 `cargo clippy` 输出到 `/tmp/clippy-before.txt` 并用 `diff` 核对新增行数为 0）；
  `fmt --check` 不产生 diff（禁止用 `cargo fmt` 修改文件）。

#### WP06-AC36 崩溃/kill -9 后的设置与信任恢复（负例）

- 场景：Given settings 目录里同时有合法 `settings.json`（含 `hookTrust`）与一个上次写入遗留的
  临时文件 `settings.json.tmp*`（模拟 rename 前进程被 kill -9），When 新进程加载，Then 使用主
  文件内容、diagnostics 为空、临时文件被忽略；When 再保存一次，Then 主文件是完整新内容且目录不
  留本进程的临时文件；Given 主文件被截断为非法 JSON（极端掉电/外部损坏），Then
  `SettingsStore::load` 返回带路径的 typed error、不 panic；会话初始化必须把该错误上报并失败
  （fail-closed），不得用半解析的 trust 继续启动，更不得执行任何 `hooksRequireApproval=true`
  的 hook。
- 明确限制（写入 `docs/hooks.md`）：SIGKILL 不执行 Drop/取消，`command.rs` 只有进程组 kill、
  没有 `PR_SET_PDEATHSIG`，因此本 WP **不承诺**回收已孤儿化的 hook 子进程；重启后也不恢复任何
  后台 hook 或待唤醒消息（队列只在内存、按 session id 隔离）。
- 验证：`crates/kiana-config/tests/hook_trust_settings.rs::stale_temp_file_is_ignored`、
  `invalid_settings_json_is_typed_error`、`successful_write_leaves_no_temp_file`；
  `crates/kiana-session/tests/hooks_trust_wiring.rs::settings_load_error_aborts_session`、
  `killed_session_state_is_not_restored`；
  `cargo nextest run -p kiana-config -E 'binary(hook_trust_settings)'` 与
  `cargo nextest run -p kiana-session -E 'binary(hooks_trust_wiring)'`。
- 通过：加载到的 trust 集合等于主文件内容且 tmp 不参与解析；保存后目录内不存在
  `settings.json.tmp*`；非法 JSON 返回 Err，错误串含文件路径与解析位置；会话构建返回 Err（不
  进入 run loop，hook 运行数 0）；新会话的 pending wake 队列长度 0、无上一会话的 hook 运行记录。

#### WP06-AC37 hookTrust 非法数据、版本与回滚（负例）

- 场景：Given `hookTrust` 不是数组（对象/字符串/null）、元素不是 64 位小写 hex、混入重复项与
  大小写变体，When 载入，Then 产生 `hook_trust_invalid` 诊断（带 layer 与字段路径），非法元素
  被忽略、合法元素仍生效、不 panic；Given settings 里同时存在未知顶层键 `hookTrustV2`（模拟未来
  版本）和 `hookTrust` 条目里的未知对象字段，When 本轮代码保存一次其它设置，Then 未知键/字段
  逐字节保留（选择性持久化），回滚到旧版本不会丢失未来数据；Given 哈希版本常量从 `v1` 升到
  `v2`（`TrustHasher::with_version` 测试注入），Then 旧 v1 条目全部不匹配、hook 重新 pending
  （fail-closed），而不是误信任；Given 旧二进制不认识 `hookTrust`（用只认识旧键的 strict 校验
  模拟），Then 该键作为 unknown 保留且不阻止启动。
- 验证：`hook_trust_settings.rs::invalid_hook_trust_type_is_diagnostic`、
  `invalid_hash_entries_are_ignored_but_valid_ones_apply`、`unknown_future_keys_survive_write`；
  `crates/kiana-hooks/tests/hooks_trust.rs::hash_version_change_invalidates_entries`；
  `cargo nextest run -p kiana-config -E 'binary(hook_trust_settings)'` 与
  `cargo nextest run -p kiana-hooks -E 'binary(hooks_trust)'`。
- 通过：诊断计数/字段路径精确；非法项不进入信任集、合法项仍匹配；保存后 fixture 中
  `hookTrustV2` 与未知字段原样存在（逐字节）；v2 常量下同一 hook 的信任判定为 false 且产生
  `hook_trust_version_mismatch`，无 panic。

### 完成定义（DoD）

- 上述 37 条 AC 全部通过，证据（命令输出、快照文件、fixture 字节）附在任务记录中。
- `cargo nextest run -p kiana-hooks`、`-p kiana-session`、`-p kiana-config`、
  `-p kiana-interactive` 零失败；`cargo test --doc -p kiana-hooks -p kiana-session` 零失败；
  已提交全部 `*.snap`，无遗留 `*.snap.new`。
- `cargo clippy --all-targets` 无新增 warning；`cargo fmt --check` 通过且未运行 `cargo fmt` 改文件。
- 文档更新：新增 `docs/hooks.md`；更新 `ARCHITECTURE.md` §4/依赖表/附录 A（若新增 crate 依赖边）；
  `docs/START_HERE.md` 索引一行。
- 新增依赖仅限已 pin 的 workspace 条目：`kiana-hooks` 增加 `kiana-permissions`、`sha2`；
  `kiana-hooks` 与 `kiana-interactive` 的 **dev-deps** 各增加 `insta = { workspace = true }`
  （`kiana-session`/`kiana-config` 已有或不需要新增）。不得升级任何版本。

## 任务切片

每个切片 ≤2 人日，按 S1→S12 顺序执行；S4 之后 S5/S6/S7 可并行（都以 S4 的 `HookRuntime` 为基座），
S8/S9 可与 S10 并行，S12 在 S10 之后、与 S11 并行，S11/S12 收口。所有切片都要求
`cargo check -p <crate>` 与对应单测先行。

| 切片 | 目标 | 抄源（路径:行号） | Kiana 落点 | 覆盖 AC | 前置 |
|---|---|---|---|---|---|
| S1（2d） | 事件矩阵 + `HookInput` v2 字段与字节契约；新增 4 事件变体与 `metadata()` | `ClaudeCode/src/utils/hooks/hooksConfigManager.ts:26-268`；`hooks.ts:301-328`；`codex/codex-rs/hooks/src/schema.rs:550`、`:568`、`:589`、`:607`；`protocol/src/hooks.rs:9`；`qwen-code/packages/core/src/hooks/hookPlanner.ts:110` | `crates/kiana-hooks/src/event.rs`、`input.rs`；`crates/kiana-hooks/Cargo.toml`（dev-dep `insta`）；新增 `tests/hooks_event_matrix.rs`、`tests/hooks_input_v2.rs` | AC01, AC04, AC05 | 无 |
| S2（2d） | 配置 v2：`if`/`once`/`asyncRewake`/`statusMessage`/prompt handler 的解析、校验、诊断类型 | `ClaudeCode/src/schemas/hooks.ts:32-127`；`codex/codex-rs/protocol/src/hooks.rs:150`；`qwen-code/packages/core/src/hooks/types.ts:91`、`:108`；`ClaudeCode/src/utils/hooks/execPromptHook.ts:35`、`:55`、`:79`、`:92`（字段边界） | `crates/kiana-hooks/src/config.rs`、`error.rs`、新增 `src/if_condition.rs`（解析部分）、`src/prompt.rs`（配置类型）；新增 `tests/hooks_config_v2.rs`；`crates/kiana-hooks/Cargo.toml` 加 `kiana-permissions` | AC06, AC07, AC08 | S1 |
| S3（2d） | `if` 匹配表、`once` 生命周期、`statusMessage` 事件回调；runner 串行语义保持不变；`once` 移除在循环结束后按收集到的索引统一执行，禁止持有 `matching_hooks` 借用时改 registry | `ClaudeCode/src/utils/hooks.ts:1390-1421`；`utils/permissions/permissionRuleParser.ts:93`；`hooksSettings.ts:33`（`isHookEqual`）；`registerSkillHooks.ts:35-41`；`hookEvents.ts:20`、`:22`、`:29`、`:39`（`MAX_PENDING_EVENTS`） | `crates/kiana-hooks/src/if_condition.rs`、`runner.rs`、`crates/kiana-hooks/src/audit.rs`；新增 `tests/hooks_if.rs`、`tests/hooks_once.rs` | AC19, AC20 | S2 |
| S4（2d） | 从 `impl Core` 抽出 `HookRuntime`（runner + turn state + 通知通道 + HookStarted/Finished）；主会话全部工具路径接入（含审批后执行与扩展直执行） | `codex/codex-rs/hooks/src/engine/dispatcher.rs:41`、`:80`（选择与摘要）；`hooks.ts:489-737`（输出解析的挂接位置） | 新增 `crates/kiana-session/src/agent_session/hook_runtime.rs`；改 `hooks.rs`、`tool_policy.rs`、`types.rs`、`mod.rs`、`core_init.rs`；新增 `tests/hooks_tool_use_id.rs`、`tests/hooks_coverage.rs`、`tests/hooks_events_v2.rs`（`statusMessage` 部分，S7 继续追加）；`crates/kiana-session/tests/hooks_events_v2.rs` | AC02, AC13, AC21（会话侧） | S3 |
| S5（2d） | 子代理统一：父上下文携带 hook 句柄，`dispatch_tool_with`/`NestedToolScope`/`SubagentToolExecute` 全部经过 Pre/Post，审批路径接 PermissionRequest 前置 | `codex/codex-rs/hooks/src/events/common.rs:152`（tool_use_id 关联）；`ClaudeCode/src/utils/hooks.ts:301-328`（agent 字段） | `crates/kiana-session/src/subagent/runtime.rs:1043`/`:1258`、`nested_scope.rs:147`、`agent_session/subagent.rs:29-70`；新增 `tests/hooks_subagent.rs` | AC03, AC09, AC10, AC11, AC12 | S4 |
| S6（2d） | `SubagentStart`/`SubagentStop` 生命周期接入（上下文注入、反馈重跑、有界终止） | `codex/codex-rs/hooks/src/schema.rs:550`、`:607`；`ClaudeCode/src/utils/hooks/registerFrontmatterHooks.ts`；`hooks.ts:489-737`（SubagentStart additionalContext） | `crates/kiana-session/src/subagent/runner.rs`、`agent_session/subagent.rs`；新增 `tests/hooks_events_v2.rs`（Subagent 部分） | AC14, AC15 | S5 |
| S7（2d） | `PermissionRequest`（审批前预批/否决/改写）与 `Notification`（三类触发） | `ClaudeCode/src/utils/hooks.ts:4157-4192`、`:3570-3592`；`codex/codex-rs/hooks/src/events/permission_request.rs:37`、`:55`、`:61` | `crates/kiana-session/src/agent_session/approval.rs:251`、`tool_policy.rs`、`post_run.rs`、`crates/kiana-session/src/background/durable.rs:354-456`（background_task_completed）、`agent_session/types.rs`、`crates/kiana-interactive/src/interactive_mode/events.rs`；`crates/kiana-hooks/src/runner.rs`（`HookOutcome` 增加 `permission_request`）、`output.rs`（决策解析）；`tests/hooks_events_v2.rs` | AC16, AC17 | S4 |
| S8（2d） | `asyncRewake`：后台完成回调、待处理队列（上限 100、去重）、唤醒注入、取消/关闭安全；完成回调必须用 `spawn_local`，状态 `Rc/RefCell`，不得把会话状态改成 `Send`/另起线程；入队发生在 turn state 锁内、发送在锁外 | `ClaudeCode/src/utils/hooks.ts:184-265`；`hookEvents.ts:20`（`MAX_PENDING_EVENTS`）；`codex/codex-rs/hooks/src/engine/dispatcher.rs:155-203`、`engine/command_runner.rs:119-188`（异步回投与 shutdown） | `crates/kiana-hooks/src/runner.rs:857`（替换 audit-only）、`command.rs`；`crates/kiana-session/src/agent_session/hook_runtime.rs`、`run.rs`；新增 `crates/kiana-hooks/tests/hooks_async_rewake.rs`、`crates/kiana-session/tests/hooks_async_rewake.rs` | AC22, AC23 | S4 |
| S9（2d） | `prompt` handler：executor trait、`$ARGUMENTS`、JSON `{ok, reason}`、模型选择、超时、失败降级 | `ClaudeCode/src/utils/hooks/execPromptHook.ts:35`、`:55`、`:79`、`:92`、`:120-142`、`:199-205`；`hookHelpers.ts:30-35` | `crates/kiana-hooks/src/prompt.rs`、`runner.rs`；`crates/kiana-session/src/agent_session/hook_runtime.rs`（用 kiana-ai 实现 executor）；新增 `tests/hooks_prompt_handler.rs`、`tests/hooks_prompt_session.rs` | AC24, AC25 | S2, S4 |
| S10（2d） | 信任模型：`Managed` 来源（System/Managed/Enterprise 三层映射）、`disableAllHooks` 两级语义、`allowManagedHooksOnly` 修复、`hookTrust` 哈希/存储/门控；哈希同步计算，不引入线程 | `ClaudeCode/src/utils/hooks/hooksConfigSnapshot.ts:9-100`（两级语义）；`src/utils/settings/constants.ts:7-22`（policy 最后/只读）；`codex/codex-rs/hooks/src/engine/plugin_trust.rs:28`、`:97`；`codex/codex-rs/config/src/hook_config.rs:31`；`codex/codex-rs/config/src/requirements_layers/hooks.rs:1-60`；`ClaudeCode/src/utils/hooks/hooksSettings.ts:92`（managed-only 隐藏规则）；`qwen-code/packages/core/src/hooks/hookRegistry.ts:24-35` | `crates/kiana-hooks/src/event.rs`（`Managed`、priority=3）、新增 `crates/kiana-hooks/src/trust.rs`、`crates/kiana-hooks/Cargo.toml`（sha2）；`crates/kiana-session/src/agent_session/setup.rs:271-330`；`crates/kiana-config/src/settings/schema.rs`（known_keys）、`layers.rs`（policy 映射 + per-key provenance）、`strict.rs`；新增 `crates/kiana-config/tests/hook_trust_settings.rs`、`crates/kiana-session/tests/hooks_trust_wiring.rs` | AC18, AC26, AC27, AC28, AC29, AC30 | S3, WP01, WP07 |
| S11（2d） | `/hooks` 面板、批准/开关写回、headless 兼容、文档与收口 | `ClaudeCode/src/components/hooks/HooksConfigMenu.tsx`、`ViewHookMode.tsx`、`src/commands/hooks/hooks.tsx`；`qwen-code/packages/cli/src/ui/components/hooks/HooksManagementDialog.tsx`；`qwen-code/packages/core/src/hooks/hooks-listing.ts:26-36`；`codex/codex-rs/app-server-protocol/src/protocol/v2/hook.rs:21-42`、`protocol/v2/plugin.rs:562-620`；`codex/codex-rs/tui/src/hooks_rpc.rs:26-106`、`tui/src/startup_hooks_review.rs` | `crates/kiana-session/src/agent_session/hook_listing.rs`；`crates/kiana-interactive/src/interactive_mode/commands/panels.rs`、`commands/hooks.rs`、`components/hooks_dialog.rs`；新增 `tests/components_hooks_dialog.rs`、`tests/hooks_status_line.rs`；`crates/kiana-hooks/tests/hooks_doc.rs`；`crates/kiana-interactive/Cargo.toml`（dev-dep `insta`）；`docs/hooks.md`、`ARCHITECTURE.md`、`docs/START_HERE.md` | AC21（TUI 侧）, AC31, AC32, AC33, AC34, AC35 | S7, S9, S10, WP15 |
| S12（1d） | hookTrust 持久化健壮性：陈旧 tmp 忽略、非法 JSON typed error、未来版本键保留、哈希版本失效；崩溃后不复活后台状态 | 自写为主（复用 `kiana-config` 的 `write_settings_atomic`/选择性持久化与 `migrations.rs` 的未知键保留约定）；`codex/codex-rs/hooks/src/engine/plugin_trust.rs:97`（`migrate_legacy_trust` 的 fail-closed 思路） | `crates/kiana-hooks/src/trust.rs`（测试可注入 `with_version`）；`crates/kiana-config/src/settings/mod.rs`/`storage.rs`（仅错误路径，如需要）；`crates/kiana-config/tests/hook_trust_settings.rs`、`crates/kiana-session/tests/hooks_trust_wiring.rs` | AC36, AC37 | S10 |

切片验收口径：每片结束时该片覆盖的 AC 必须有可执行命令并能单独跑通；跨片 AC 在最后一片
复跑一次全量（AC35）。

## 依赖与开放问题

### 依赖

| WP | 依赖内容 | 影响切片 |
|---|---|---|
| WP01 config-single-source | settings schema/合并规则的唯一归属：`disableAllHooks`、`hooksRequireApproval`、`hookTrust` 三个顶层键的 schema、`hooks.*` 合并（现状 `layers.rs:238` 的 ConcatDedup 需确认对 `if/once` 仍成立）、Managed/policy 层是否存在及其 API；**`disableAllHooks` 需要 per-key provenance**（来自 policy 还是 user/project/local），否则 AC26/AC18 无法判定，S10 只能退回按 `ConfigLayer` 逐层读取 | S10（硬依赖）；S2 的 hooks 子树校验 |
| WP03 config-diagnostics-hotreload | 诊断通道与 warning 展示位置；`invalid_if`/`hook_trust_in_project_layer_ignored` 等诊断要进入统一诊断列表；热重载后 registry 重建 | S2、S10（硬依赖）；AC06/AC08/AC29 |
| WP04 permission-rules | `PermissionRequest` 的 `permission_suggestions` 生成；ask/deny/allow 的既有语义；`if` 的命令前缀/路径前缀匹配语义复用 | S3、S7（硬依赖）；AC16/AC19 |
| WP07 project-trust | `ProjectTrustStore` 与 `requires_trust()` 的接线；来源信任与内容信任的 AND 顺序；`/hooks` 的 untrusted 展示 | S10（硬依赖）；AC30 |
| WP12 work-multiagent | 子代理的 `agent_type` 定义来源、transcript 路径、`SubagentParentContext` 扩展点与生命周期边界 | S5、S6（硬依赖）；AC03/AC14/AC15 |
| WP15 commands-tui | slash 命令注册与 `try_dispatch_panel_command` 的扩展约定；状态区渲染 `HookStarted`；`/permissions` 三段式面板写法 | S11（硬依赖）；AC21/AC31/AC32 |
| WP17 mcp-governance（软） | MCP 工具进入 ToolPool 后的工具名形态（`mcp__server__tool`）与审批顺序；`if` 对 MCP 工具只支持工具名条件 | AC19 的 MCP 行、S7 的审批顺序 |
| WP21 control-plane-protocol（软） | `AgentSessionEvent` 新增变体（`HookStarted`/`HookFinished`/hook 列表快照）是否需要进入宿主协议与版本号 | S4/S11；不影响 AC 判定 |
| WP13 headless-sdk（软） | headless 事件流是否暴露 hook 审计；`/hooks` 在 headless 不注册 | AC33 |

### 开放问题

1. **`hookTrust` 存储与默认值**：本方案定为用户 settings 顶层「十六进制哈希数组」+
   `hooksRequireApproval` 默认 false（保证旧配置零行为变化）。是否在后续版本默认开启、
   是否需要「首次信任项目时批量播种当前 hook 哈希」以免升级后全量 pending，需要产品决策。
2. **prompt handler 的默认模型**：Kiana 当前没有 ClaudeCode 的 `getSmallFastModel()` 角色。
   本方案默认用「会话当前模型」并把实际模型写入审计；是否新增 `hooks.promptModel` 设置
   （或复用某个既有模型档位）待定。
3. **`SubagentStop` exit 2 的最大重跑次数**：本方案取 3 次（用 `stop_hook_active=true` 防重入）。
   ClaudeCode 依赖 `stop_hook_active` 由 hook 自行终止，codex 只有 Continue/Block 两档；上限
   是否可配置需与 WP12 对齐。
4. **`Notification` 的 `notification_type` 取值**：本方案只实现 `permission_prompt`/
   `idle_prompt`/`background_task_completed`；ClaudeCode 的 `auth_success`/`elicitation_*`
   在 Kiana 尚无对应场景，是否保留占位待定。
5. **asyncRewake 的唤醒路径**：本方案用「待处理队列 + system-reminder 消息」注入，空闲会话
   是否立即触发新回合（还是等下一次用户输入）需要在 S8 与 run loop 的现有队列语义对齐后定稿。
6. **`allowManagedHooksOnly` 时 `/hooks` 的可见性**：ClaudeCode 选择「全部隐藏」，qwen 选择
   「显示但标 disabledReason」。本方案采用「不显示 user/project/local、显示 managed 占位说明」，
   若产品要求与 ClaudeCode 完全一致需改快照。
7. **`if` 的语法边界**：是否完整支持 ClaudeCode 的转义括号、`Bash(*)`、`Edit(//abs/path)` 等
   形式；本方案按 `permissionRuleParser.ts:93` 移植并只对内置 6 类工具提供内容匹配，扩展/MCP
   工具仅工具名匹配。
8. **`statusMessage` 是否进入控制面协议**：本方案只做会话事件 + TUI 状态区；桌面端（WP22）
   是否需要在协议里展示 hook 进度待 WP21/WP22 决定。
9. **`hookTrust` 与 `once` 的交互**：`once` hook 批准后执行一次即移除，哈希仍留在 `hookTrust`；
   下个会话重新出现时无需再批。是否需要在移除时清理信任条目（当前不清理，避免抖动）。
10. **`http` handler 是否享受 `if`/`once`/`statusMessage`**：ClaudeCode 的 http schema
   含这些字段，qwen 的 `HttpHookConfig` 也含；本方案先只给 command/prompt，http 保持现状，
    如需一致需扩展 `HttpHookConfig` 并补 AC。

### 风险

- **锁粒度**：`run_hook_event` 现在跨 await 持 `hook_turn_lock`（`hooks.rs:34`）。子代理共用
  同一把锁后，长 hook 会串行化父子会话的 hook 执行；这是为了 `updatedInput` 链与 deny cap
  的确定性，S5 必须加超时/取消测试，避免子代理被父会话长 hook 卡死。
- **现有 `allow_managed_hooks_only` bug**：改动前 `setup.rs:279-286` 直接 `return None`，任何
  依赖该配置的用户目前「所有 hook 都不跑」。修复是行为变更，需要 AC27 的迁移说明与 release note。
- **异步唤醒重复**：后台 hook 与同步重试都可能产生消息；S8 的去重键必须是
  `(event, tool_use_id, hook_identity)` 且入队发生在 turn state 锁内、发送发生在锁外，否则会
  在 `LocalSet` 下自锁。
