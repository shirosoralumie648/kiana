# WP12 Work/多代理默认可用

> **实施边界（Stage B）**：[路线图](../ROADMAP.md)与[动态修订单](../design/work-design/00-DYNAMIC-AMENDMENT.md)已用 [WP-D0](WP-D0-domain-contracts.md)–[WP-D2](WP-D2-context-compiler-invalidation.md) 取代本文的多代理 Work 语义。
> 本文工程细节继续作为实施参考。[WP-D1](WP-D1-dynamic-orchestration-repair.md) 吸收 `task` 默认激活、`task_send` / `task_wait` / `task_interrupt` / `task_resume`、`WorkEventSink` 生产接线及 `--agents` / `/agents` 与 frontmatter；[WP-D4](WP-D4-local-trust-approval.md) 吸收 TUI Work 审批卡接线并提供定义加载信任门禁。

> 执行者：codex（gpt-6.2-sol）。除特别注明外，路径均相对 `/home/ctyun/code/kiana`。
> 本计划只允许改代码与本文档列出的 Markdown；不得用 `cargo fmt` 修改文件（只能 `--check`）。
> 用户已明确：来源是否为禁抄项（ClaudeCode、BSL 等）不用管，能抄就抄；本文只如实记录许可事实。

## 目标与范围（含明确不做的内容）

### 目标

把「Work/多代理」从「能力存在但产品上摸不到」变成**默认可用**：

1. `task` 工具在新会话默认激活（可用 `--exclude-tools task`/`defaultTools` 退出），并在后台能力不可用时给出可读的启动诊断。
2. Work 审批在 TUI 可操作：审批卡片带 Work 上下文与选项、`approve_work`/`deny_work` 回填、决定后留收据、过期/拒绝/取消都有终态。
3. 子代理的 `WorkEvent` 从生产侧真正接入会话事件流（`WorkEventSink` 不再只有测试在用），TUI/RPC/print 可观察。
4. 子代理控制面：`task_send`（steer/follow_up）、`task_wait`（带超时）、`task_interrupt`（取消 + 清挂起审批）、`task_resume`（复用 `resume_work`），并且与 `task` 作为同一工具族一起激活；子代理工具池过滤整族控制工具（不做嵌套委派，见 AC33）。
5. agent frontmatter 全字段生效：已生效的 `tools`/`disallowedTools`/`stages`/`maxTurns`/`omitClaudeMd`/`permissionMode`/`isolation`/`initialPrompt` 保持并纳入回归；本 WP 补齐执行语义的是 `model`/`effort`/`mcpServers`/`hooks`/`skills`/`memory`/`background`/`description`/`prompt`。
6. `--agents <json|@file>` 与 `/agents` 面板可用；项目级 `.kiana/agents` 受信任门禁约束，未信任时明确显示「未加载」而不是静默忽略。

### 明确不做

- 不做 agent 编辑器/向导（创建、编辑、删除 agent 的 TUI 表单）；`/agents` 只读。
- 不做 Work 审批的「永久允许 / 本会话总是允许」规则持久化（需要与 WP04 permission rules 统一设计，见开放问题）。
- 不做 `/work` 的完整 TUI 面板（本 WP 只做审批卡与收据；`/work` 仍走 headless 文本 + `work.*` RPC）。
- 不做嵌套委派（子代理再调 `task`）、不做远程/云端子代理、不做多级 team/swarm。
- 不做每 agent 独立 MCP 连接（`mcpServers` 只做 Reference 过滤；Inline 显式报错，连接归 WP17）。
- 不做插件 agent 目录发现（`add_plugin_dir` 保持无调用方，归 WP20）。
- 不做 `--agent <file>` 主线程代理切换（只做 `--agents` 定义注入；见开放问题）。
- 不做子代理逐工具的内联进度渲染（TUI 只显示任务级状态与事件流）。
- 不把 `WorkEvent` 写入 transcript/会话文件（只内存投影，避免旧版本读新数据失败）。
- 不接 FirstTimeSetup 向导（不新增首启交互；默认值 + 诊断已覆盖可发现性）。

## 现状（证据）

以下行号均在本仓库当前 `integration-hardening` 分支上实际核对过；`agent_session` 已拆为目录模块。

| 区域 | 证据 | 结论 |
|---|---|---|
| 默认工具清单 | `crates/kiana-config/src/settings/tools.rs:32`：`pub const DEFAULT_TOOL_NAMES: [&str; 7] = ["read","bash","edit","write","grep","find","ls"]`；`crates/kiana-config/src/settings/mod.rs:3334` `get_default_tools()` | `task` 不在默认清单，是「默认不可用」的第一层原因 |
| 工具激活机制 | `crates/kiana-session/src/agent_session/session_init.rs:157-166`：`base_active = active_tool_names.unwrap_or(default_active_tool_names)` 后无条件 `refresh_tool_registry(Some(base_active), …)`；`tool_registry.rs:237` `had_active_tool_names = active_tool_names.is_some()`，`:237-274` 分支只在 `!had_active_tool_names` 时用 `is_activated_on_registration` 追加 | **只把 `default_active` 翻成 true 不会激活 `task`**；必须进入 `DEFAULT_TOOL_NAMES` 或显式 active 名单 |
| `default_active` 语义 | `crates/kiana-session/src/agent_session/tool_loadout.rs:112-119`：`is_activated_on_registration = declarable && default_active.unwrap_or(true)`；`builtin_tools.rs:148-154` `task_tool_definition()` 无 delegator 时返回 `None`；`default_active: Some(false)` 定义在 `task_tool.rs:156+` 的 `create_task_tool_definition` | 语义保留；`task` 定义仍声明 `default_active=false`，但由默认 active 名单激活 |
| 会话内重建定义 | `crates/kiana-session/src/agent_session/builtin_tools.rs:159-180` `rebuild_builtin_tool_definitions`：插入 task 定义后在无 active run 时 `refresh_tool_registry(None,false)` | 重建路径依赖 previous active 名单，默认名单变化后需保证不被回退 |
| SDK 工具选择 | `crates/kiana-session/src/sdk.rs:494-545`（`get_default_tools()`、`--tools` 修饰符、`create_tool_name_matcher`、`initial_active_tool_names` 构建）；`:786-815` 写入 `AgentSessionConfig` | `--tools read,bash` 会得到精确名单（不含 task）→ 天然 opt-out；`--exclude-tools task` 走 exclude 过滤 |
| 旧会话恢复 | `crates/kiana-session/src/agent_session/session_init.rs:57-58` `restore_tools_from_transcript`（实现 `:671-721`，函数一直到文件末尾） | 旧 transcript 里没有 `task` 的 active 名单会在 resume 时覆盖默认值 → 需要兼容规则（AC05） |
| 委派固定 Headless | `crates/kiana-session/src/subagent/task_tool.rs:245-364`，`:260` `work_options.approval = WorkApproval::Headless`（带 P3 注释）；`:263` `work_id = session.active_work()`；`:265` `RequirePassed` | 产品路径上 Work 审批**永远不会**走 Interactive，TUI 无卡可弹 |
| 审批模式定义 | `crates/kiana-session/src/subagent/work.rs:94-103` `WorkApproval { Headless（`#[default]`）, Interactive }`（只有这两个变体）；`work_lifecycle.rs` 中 Interactive 会 `ApprovalBinding{work_uid,work_id,run_id,profile_hash}` 并绑定 broker，Headless 会清 broker | 切换点只需改 `task_tool.rs` 的取值，前置条件（broker 注入）已具备 |
| 能力探测过宽 | `crates/kiana-session/src/agent_session/session_admin.rs:75-77` `has_interactive_ui()` = `extension_ui_context.is_some()`；TUI 在 `crates/kiana-interactive/src/interactive_mode/extension_ui/mod.rs:2290` 创建；RPC 在 `crates/kiana-rpc-print/src/rpc_mode.rs:756` 也创建 | 不能用 `has_interactive_ui()` 决定审批模式（print 与 RPC 都算「交互」）；需要显式 transport 能力位 |
| 审批 Broker | `crates/kiana-session/src/approval_broker.rs:452-565` `request(input, signal: Option<CancellationToken>)`：select { decision, TTL → `expire_approval`, signal 取消 → `Unavailable{reason:"approval wait was cancelled"}` }；常量 `DEFAULT_APPROVAL_TTL_MS = 600_000`；`ApprovalRecord 39-70`、`ApprovalStatus 115-141` | 取消只会让等待方返回，**不会**把审批条目标记为已决 → 残留 Pending 会阻塞 `resume_work`（P3 缺口） |
| 审批写入与事件 | `crates/kiana-session/src/agent_session/approval.rs:251-310` `begin_approval`（`:304` 发 `PermissionRequested{approval_id: Some(..)}`）；`:320-430` `decide_approval`（approved → Run Running；denied/expired → Work failed；`:423` 发 `PermissionDecided`）；`:440-451` `expire_approval` | 后端事件与收据材料齐全，TUI 只是没接 |
| 会话公开审批 API | `crates/kiana-session/src/agent_session/session_admin.rs:87-97` `pending_approvals`、`:100-113` `approve_work`、`:116-130` `deny_work`、`:80` `set_approval_ttl_ms` | TUI/RPC 可直接调用，无需新 API（只需「取消时清挂起」的新方法） |
| 会话事件枚举 | `crates/kiana-session/src/agent_session/types.rs:154` `AgentSessionEvent`（`#[serde(tag="type", rename_all_fields="camelCase")]`）；`:307-321` `PermissionRequested`；`:324+` `PermissionDecided`（均带 `approval_id: Option<String>`，`skip_if_none`）；`:670-722` `AgentSessionConfig` | 事件形状够用；`AgentSessionConfig` **没有** `agent_dir`/`agents` 字段，`--agents` 需新增穿透字段 |
| 事件发射 | `crates/kiana-session/src/agent_session/core_init.rs:904-909` `Core::emit`：锁 `event_listeners` 逐个调用 | `WorkEventSink` 的桥接可以安全地在这里进入（同步回调内不能再 await） |
| WorkEventSink | `crates/kiana-session/src/subagent/work.rs:650-667` `WorkEvent`、`:627-648` `WorkEventKind`、`:670-673` `pub trait WorkEventSink: Send + Sync { fn emit(&self,event:&WorkEvent); }`、`:1071` `WorkOptions.event_sink`、`:1141` `with_event_sink`；`encode_work_event` 走 kiana-json | trait 要求 `Send+Sync`，会话侧 `Rc<RefCell<..>>` 不能直接实现；需要 `mpsc::UnboundedSender` + `spawn_local` 转发器 |
| Sink 注入现状 | `WorkOptions.event_sink` 在生产代码里只被透传（`agent_session/work_stages.rs:623/636/757`、`work_lifecycle.rs:318/325`）；全仓唯一设置点是 `crates/kiana-session/tests/subagent_work.rs:156` | 生产入口从未注入 sink → 生产路径零投影，审计报告「WorkEventSink 对外 🟡」成立 |
| 委派入口 | `crates/kiana-session/src/agent_session/subagent.rs:165-197` `spawn_subagent`、`:236-251` `spawn_named_subagent`、`:253-282` `spawn_subagent_with_work`、`:298+` `spawn_subagent_with_work_in_background`（要求 background manager + durable store，拒绝外来 store，`:283` 注释：取消是协作式，靠 `cancel_background_task`） | 三个入口都要挂 sink 与 control handle；后台入口已具备 Work 身份 |
| 子代理工具池过滤 | `crates/kiana-session/src/agent_session/subagent.rs:33-39`：构造父上下文时用 `task_tool::is_delegation_tool_name` 过滤可调用工具；`crates/kiana-session/src/subagent/task_tool.rs:403-405` 该函数当前只匹配 `TASK_TOOL_NAME` | 「子代理不能再调 `task`」目前只靠这一个过滤器；新增 `task_send`/`task_wait`/`task_interrupt`/`task_resume` 后必须把四个名字一并纳入，否则子代理会继承控制工具去操作父会话或兄弟任务（AC33） |
| resume 路径 | `crates/kiana-session/src/agent_session/subagent.rs:504-520` `resume_work`、`:524+` `resume_work_with_options`（执行中拒绝、store 校验、pending-approval 拒绝、resumable/session file/alive 检查、定义重载、stages 拒绝、profile-hash 门禁、新记录 resumedFrom/attempts+1） | `task_resume` 直接薄封装；「pending-approval 拒绝」正是 AC23 要解掉的阻塞 |
| 取消后台任务 | `crates/kiana-session/src/agent_session/startup_recovery.rs:545-…` `cancel_background_task`（无 manager → `TaskNotFound`）；`:203` `recover_work`、`:421` `reconcile_background_work` | interrupt 复用 cancel；启动恢复可做崩溃场景（AC32） |
| 后台管理器 | `crates/kiana-session/src/background/mod.rs:497` `start`、`:583` `start_local`、`:774` `cancel`、`:833` `finish_task`、`:932` `task`、`:944` `list`、`:955/966` usage；`DEFAULT_BACKGROUND_CONCURRENCY = 8` | **没有 wait/subscribe API**；`task_wait` 必须新增 watch 通道（在 `finish_task` 处广播） |
| 弱句柄控制能力 | `crates/kiana-agent-core/src/agent.rs:856` `downgrade`；`:1277` `steer`、`:1282` `follow_up`、`:1294` `enqueue_tracked_message`、`:1417` `abort`、`:1430` `wait_for_idle`；`:2313` `WeakAgent`（`:2319` upgrade、`:2324` steer、`:2331` follow_up、`:2377` abort） | `task_send`/`task_interrupt` 的能力已存在，缺「task_id → WeakAgent」注册表与工具壳 |
| 运行时选项 | `crates/kiana-session/src/subagent/runtime.rs:174-224` `SubagentRuntimeOptions`（session_dir/session_id/sidechain_id/depth/approval/token_budget/fork/share_prompt_cache/isolation/yield_contract/acceptance_criteria/approval_broker/approval_binding；**无** effort/mcp/hooks/memory/background）；`:576-583` `definition.tools`/`disallowed_tools` 强制；`:664-674` 只把 skill 名字写入 system prompt；`:676-680` `omit_claude_md`；`:1114-1220` broker 审批流（重校验 digest/scope/policy/profile/mode） | frontmatter 的 tools/disallowed/omit_claude_md 已生效；model 以外的 effort/mcp/hooks/skills 实体/memory/background 未接 |
| 子代理构造 | `crates/kiana-session/src/subagent/runner.rs:43-54` `SubagentRunOptions`；`:210` `AgentInitialState { thinking_level: None }` | effort 的挂点就是这里；也是注册 `WeakAgent` 到父会话控制表的挂点 |
| 定义加载 | `crates/kiana-session/src/agent_session/subagent.rs:213-232` `load_subagent_definition`：**每次调用新建** `AgentDefinitionLoader::with_default_roots(&self.core.cwd)`；未知名字会列出可用项 | 解析正确但无会话级缓存/来源视图 → `/agents` 与「未加载」展示无处取数 |
| 加载器根目录 | `crates/kiana-session/src/agent_definition/mod.rs:469-486` `with_default_roots`（`kiana_core::config::get_agent_dir().join("agents")`、项目 `.kiana/agents`、`/etc/kiana/agents` **无条件**加入）；`:489` `add_root`、`:494` `add_plugin_dir`（无调用方）、`:499-510` `add_flag_json`（错误文案 `` `--agents` must be an object keyed by agent name ``）；`:521+` `load`（纯函数，按来源排序，只收 `.md`，flag 定义最后合并） | 项目目录**没有信任门禁**；`agent_dir` 选项未使用；插件目录 API 未接线 |
| 字段与错误语义 | `crates/kiana-session/src/agent_definition/mod.rs:1-41` 字段表「未列出的字段视为错误」；`:48-75` `AgentDefinitionSource`；`:77-95` `AgentModel`；`:100-132` `AgentEffort`；`:140-158` `AgentMemoryScope`；`:163-176` `AgentMcpServer`；`:252-303` `AgentDefinition`（`:282` `hooks: Option<JsonValue>`）；`:419-435` `AgentDefinitionLoadReport`；`:1274-1400` `builtin_agent_definitions` | 全字段解析已存在（`hooks` 仅存值）；落地的是「执行语义」而非解析 |
| 项目信任 | `crates/kiana-config/src/settings/mod.rs:1363` `is_project_trusted()`（状态在 `:1048`） | 门禁开关可用，只是加载器没用 |
| CLI 参数 | `crates/kiana-coding-agent/src/cli/args.rs:131+` `Args`；`:170` `tools`、`:172` `exclude_tools`、`:174-182` `max_turns/max_tokens/max_cost_usd/max_wall_clock_ms/no_loop_guard`；`:424-433` 解析 `--tools/-t`、`--exclude-tools/-xt`；**无** `--agent`/`--agents` | 需新增参数与 `kiana_json::parse` 解析（`@file` 读文件） |
| 会话工厂 | `crates/kiana-coding-agent/src/app.rs:1795-1810` `BuiltSessionOptions`；`:2355-2375` 工厂调用 `create_agent_session_from_services`；`:2386-2391` 已有先例注释：权限覆盖「`/new`、`/fork`、会话切换/导入都会经过这里重建会话，必须在工厂内应用」 | `--agents` 必须同样穿透工厂，否则 `/new` 后丢失 |
| services 选项 | `crates/kiana-session/src/agent_session_services.rs:181-211` `CreateAgentSessionFromServicesOptions` | 第二个需要穿透的结构 |
| 启动诊断通道 | `crates/kiana-coding-agent/src/app.rs:467-478` 启动设置诊断；`:692-702` 合并诊断；`:702/715/769` `report_diagnostics`；`:922` 传给 TUI；`:2579` `settings_diagnostics_to_runtime` | 「task 激活但后台不可用」诊断复用该通道，headless 与 TUI 都能看到 |
| TUI 事件分发 | `crates/kiana-interactive/src/interactive_mode/events.rs:270-281` `handle_event`；各分支至 `:995`；`:1014` 兜底 `_ => {}`；**无** `PermissionRequested`/`PermissionDecided` 分支 | 新事件当前被兜底静默丢弃 → 卡片永远不出现 |
| 审批卡组件 | `crates/kiana-interactive/src/render_core/approval.rs:137-163` `ApprovalRequest`（id/tool_name/args: serde_json::Value/cwd/decision_reason/always_scopes/dangerous + with_* 构造）；`:296-340` `ApprovalCard`（`build` 按工具名分派、dangerous 默认聚焦 Reject）；`:623` `ApprovalCardComponent` | 可复用为 Work 卡：新增 tool_name=`work` 的 body 分支，不需要新组件族 |
| 模态队列 | `crates/kiana-interactive/src/render_core/modal.rs:567` `ModalArbiter`、`:570` `approvals: VecDeque<ApprovalCard>`、`:641` `enqueue_approval`、`:688` `resolve_active`、`:704` `active_approval_mut` | FIFO 与焦点语义现成，AC15 直接验证 |
| 面板命令 | `crates/kiana-session/src/panel_commands.rs:81-108` `PANEL_COMMANDS`（permissions/tasks 为 `tui:true`，work/restore `tui:false` + usage 提示）、`:111` `WORK_COMMAND_USAGE`、`:143-182` `execute_headless`、`:176+` `execute_work`、`:403-437` `format_work_approvals`；`crates/kiana-interactive/src/interactive_mode/commands/panels.rs:12-60` 面板分派 | `/agents` 按 `permissions`/`tasks` 的形态登记即可；headless 文本与 TUI 面板双路径 |
| TUI 面板模板 | `crates/kiana-interactive/src/components/tasks_dialog.rs` `TasksDialog`/`TasksDialogSnapshot`（列表+详情+取消+刷新+共享快照+dump 模式） | `/agents` 对话框直接照此结构 |
| RPC 面 | `crates/kiana-rpc-print/src/rpc_mode.rs:1392` `work.approvals`、`:1406` `work.approve`、`:1419` `work.deny`、`:1438` `work.verify`、`:1451` `work.accept`、`:1498` `work.reject`；无 `work.send/wait/list`、无 `agents.*` | RPC 已能审批；控制面与 `/agents` 是否需要 RPC 命令见开放问题 |
| 协议投影 | `crates/kiana-rpc-print/src/json_event.rs:135` `event_type_from_value`、`:153` `to_json_event`（仅 `message_update` 特判，其余 `serde_json::to_value` 克隆）、`:270` `serialize_event_line`（→ `reorder_wire_keys` → `serialize_json_line`，最终由 `kiana_json::js_object::stringify` 产出字节） | 数字/转义已统一走 kiana-json；真正的风险是 `WorkEvent` 的 wire 键序与 `type` 值没有 golden 钉住。`work_event` 分支要显式定义投影并加字节 golden，仍不得直接 `serde_json::to_string` |

## 可抄来源

> 用户已明确：不按许可/禁抄清单过滤，能抄就抄；下表只如实记录许可事实。
> ClaudeCode 仓库内没有 LICENSE 文件（`reference_project/ClaudeCode/` 根目录仅有 README 等），因此记为「无」。
> codex 为 Apache-2.0；Kiana 自身 MIT。表内所有路径均已实际打开确认。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/tools/AgentTool/loadAgentsDir.ts:168-560` | 无 | agent 定义发现与合并：`isBuiltInAgent/isCustomAgent/isPluginAgent`（168/174/180）、`getActiveAgentsFromList`（193）、`hasRequiredMcpServers`/`filterAgentsByMcpRequirements`（229/250）、`getAgentDefinitionsWithOverrides`（296）、`clearAgentDefinitionsCache`（395）、`parseAgentFromJson`（445）、`parseAgentsFromJson`（521）、`parseAgentFromMarkdown`（541） | 只抄「来源优先级 + 按 MCP 要求过滤 + 解析 into 定义 + 缓存失效」的骨架；字段名换成 Kiana 的 `AgentDefinition`（已是 camelCase 风格）；信任门禁替换为 `is_project_trusted()` | `crates/kiana-session/src/agent_definition/catalog.rs`（新增）、`agent_definition/mod.rs` |
| `ClaudeCode/src/main.tsx:1006`、`:2039` | 无 | `--agent` / `--agents <json>` 的声明与解析（JSON 字符串 → agent 定义集合） | 只抄 `--agents`；解析改用 `kiana_json::parse`，增加 `@path` 读文件；重复 flag 合并策略按本文（后者覆盖并告警） | `crates/kiana-coding-agent/src/cli/args.rs` |
| `ClaudeCode/src/tools/AgentTool/agentMemory.ts:13-160` | 无 | agent memory：`AgentMemoryScope`（13）、`getAgentMemoryDir`（52）、`isAgentMemoryPath`（68）、`getAgentMemoryEntrypoint`（109-113）、`loadAgentMemoryPrompt`（138） | 目录改为 `<agent_dir>/agent-memory/<agent>/MEMORY.md`；只读加载进子代理 prompt，不扩展 `kiana-memory::MemoryScope`（保持 User/Project 两档） | `crates/kiana-session/src/agent_definition/memory.rs`（新增）、`subagent/runtime.rs` |
| `ClaudeCode/src/tools/SendMessageTool/SendMessageTool.ts:67-85`、`:520` | 无 | 向子代理发消息的输入形状：`to`（含 `"*"` 广播）、`summary`、`message`（string 或结构化）；工具导出 | 只抄 `to/message` 两字段与「消息内容非空」校验；`message` 收窄为字符串（结构化消息 Kiana 没有对应模型）；`"*"` 广播不做（无 team 语义） | `crates/kiana-session/src/subagent/control.rs`（新增） |
| `ClaudeCode/src/tools/TaskOutputTool/TaskOutputTool.tsx:33-260` | 无 | 等待子任务输出：`timeout` 0..600000 默认 30000（33）、`retrieval_status: success/timeout/not_ready`（51-52）、`waitForTaskCompletion`（118-144）、`call`（208+）、success/not_ready 分支（229/236） | 保留三态语义并新增 `not_found`；`not_ready` 映射为 `running`；轮询改为 watch 通道（Kiana 后台管理器无 subscribe） | `crates/kiana-session/src/subagent/control.rs`、`background/mod.rs` |
| `ClaudeCode/src/tools/TaskStopTool/TaskStopTool.ts:30-110` | 无 | 停止任务：`task_id`/`shell_id`、输出 schema、错误文案 `No task found with ID` | 只保留 `task_id`；停止 = `cancel_background_task` + `WeakAgent.abort` + 清该 run 的挂起审批（Kiana 新增部分） | `crates/kiana-session/src/subagent/control.rs`、`approval_broker.rs` |
| `ClaudeCode/src/tools/AgentTool/resumeAgent.ts:42`（`resumeAgentBackground`；`runAsyncAgentLifecycle` 在 `:232` 调用） | 无 | 子代理 resume：读 agent metadata/transcript、重建、再跑生命周期 | 只抄「先读 metadata 再决定 capability/模型」的顺序与拒绝条件文案；实际续跑直接调 `resume_work_with_options`（Kiana 已有完整门禁） | `crates/kiana-session/src/subagent/control.rs`、`agent_session/subagent.rs` |
| `ClaudeCode/src/components/permissions/`（目录：审批卡与选项组件） | 无 | 审批卡片布局、选项列表（允许/拒绝/总是允许）、dangerous 默认聚焦拒绝、决定后的收据样式 | 只抄交互形态与文案层级；不移植 React 组件；Kiana 侧复用 `ApprovalRequest`/`ApprovalCard`（`render_core/approval.rs:137-163/296-340`）新增 `work` body 分支 | `crates/kiana-interactive/src/render_core/approval.rs`、`interactive_mode/events.rs` |
| `ClaudeCode/src/components/agents/AgentsMenu.tsx`、`AgentsList.tsx`、`AgentDetail.tsx`；入口 `src/commands/agents/agents.tsx`（11 行薄壳，转调 `AgentsMenu`）、`src/commands/agents/index.ts` | 无 | `/agents` 列表/详情 UI：来源、模型、工具、可用性、编辑入口 | 抄信息层级（name/source/model/tools/描述/last run）；Kiana 增加 trust 与 stages 列；未信任显示「未加载（项目未信任）」 | `crates/kiana-session/src/panel_commands.rs`、`crates/kiana-interactive/src/components/agents_dialog.rs`（新增） |
| `ClaudeCode/src/tasks/LocalAgentTask/LocalAgentTask.tsx` | 无 | 本地子代理任务的状态快照与输出读取 | 抄状态集合（running/completed/failed/cancelled）与「输出截断」展示；数据源换成 `SubagentControlHandle` + background snapshot | `crates/kiana-session/src/subagent/control.rs`、`components/agents_dialog.rs` |
| `ClaudeCode/src/utils/sessionRestore.ts:200-242`（`restoreAgentFromSession`） | 无 | 恢复会话时的活动 agent 恢复，以及「定义已不存在」时退回默认行为的判定 | 只抄判定顺序：先读 transcript 的 active 集合，若与「旧默认集」相等则允许套用新默认；否则保持原样（AC05） | `crates/kiana-session/src/agent_session/session_init.rs`（restore 段） |
| `codex/codex-rs/core/src/tools/handlers/multi_agents_spec.rs:14-330` | Apache-2.0 | 控制工具 schema 全集：`MULTI_AGENT_V1_NAMESPACE`（14）、`SpawnAgentToolOptions`（27）、`WaitAgentTimeoutOptions`（56）、`create_send_input_tool_v1`（172）、`create_send_message_tool`（210）、`create_followup_task_tool`（242）、`create_resume_agent_tool`（271）、`create_wait_agent_tool_v1/v2`（293/309）、`create_list_agents_tool`（321） | 抄 schema 字段与默认值（尤其 wait 的 timeout 上下界）；工具名换 Kiana 风格 `task_send/task_wait/task_interrupt/task_resume`；`v1/v2` 只留一套 | `crates/kiana-session/src/subagent/control.rs`（工具定义） |
| `codex/codex-rs/core/src/tools/handlers/multi_agents/{send_input,wait,resume_agent,close_agent}.rs` | Apache-2.0 | 各控制工具的参数校验、目标查找、错误文案 | 抄「目标不存在 / 已完成 / 已关闭」的判定顺序与错误分层（模型可自纠）；底层调用换成 `WeakAgent`/`resume_work` | `crates/kiana-session/src/subagent/control.rs` |
| `codex/codex-rs/core/src/tools/handlers/multi_agents_v2.rs` 及 `multi_agents_v2/` | Apache-2.0 | v2 语义：`emit_sub_agent_activity`、`interrupt_agent`、`list_agents`、`wait`；活动条目 | 抄 activity 事件字段（agent id、状态、最新消息摘要）作为 `WorkEvent`/TUI 状态喂料；Kiana 用 `AgentSessionEvent` 承载 | `crates/kiana-session/src/subagent/control.rs`、`types.rs` |
| `codex/codex-rs/core/src/agent/registry.rs:29-45`（`AgentRegistry { active_agents: Mutex<ActiveAgents>, total_count }`、`ActiveAgents { agent_tree: HashMap<String, AgentMetadata>, thread_paths, used_agent_nicknames }`）、`core/src/agent/status.rs`、`core/src/agent/control.rs` | Apache-2.0 | 活动子代理注册表：agent id → metadata、thread id → agent、昵称去重、总数上限；状态由事件推导；控制面在 `control.rs`。注意 `core/src/session/multi_agents.rs` 只是 usage hint 选择，不是注册表 | 抄「按 id 注册、状态从事件推导、完成/取消后保留一段时间可查」的生命周期；Kiana 用 `RefCell<HashMap<..>>`（LocalSet 单线程，OK） | `crates/kiana-session/src/agent_session/control_registry.rs`（新增） |
| `codex/codex-rs/protocol/src/items.rs`（`CollabAgentToolCallItem`/`SubAgentActivityItem`） | Apache-2.0 | 子代理活动/工具调用在协议层的条目形状 | 抄字段命名与可选性设计；Kiana 的 `WorkEvent` 已是 canonical 形状，只借「activity 与 tool call 分开」的划分 | `crates/kiana-session/src/agent_session/types.rs`、`kiana-rpc-print/src/json_event.rs` |
| `codex/codex-rs/tui/src/bottom_pane/approval_overlay.rs`、`tui/src/history_cell/approvals.rs` | Apache-2.0 | 审批浮层：选项键盘选择、决定后写入历史收据 | 抄「批准/拒绝两键 + 危险项默认拒绝 + 决定后一行收据」的交互与文案结构；Kiana 用 ModalArbiter + transcript 行 | `crates/kiana-interactive/src/interactive_mode/events.rs`、`render_core/approval.rs` |
| `codex/codex-rs/agent-roles/src/{agent_role_config,loader,discovery}.rs` | Apache-2.0 | `AgentRoleConfig { description, config_file, nickname_candidates }`；其余全字段来自 `RawAgentRoleFileToml` 的 `#[serde(flatten)] config: ConfigToml`（`deny_unknown_fields`）；`loader.rs` 合并配置层，`discovery.rs` 递归收集 `.toml` 并排序 | 抄「role 文件 = 元数据 + flatten 的完整 config 层」的组织方式与发现顺序；Kiana 已是强类型 `AgentDefinition`，只抄运行时映射语义（effort→thinking 档位、skills 实体注入、memory 路径） | `crates/kiana-session/src/agent_definition/mod.rs`、`subagent/runtime.rs`、`subagent/runner.rs` |
| `codex/codex-rs/prompts/src/multi_agent_instructions.rs` | Apache-2.0 | 给模型的多代理工具说明（何时 send、何时 wait、interrupt 的语义） | 抄说明文本结构与「先 wait 再 send」的口径，按 Kiana 工具名改写；控制工具默认激活时要出现在 system prompt 工具说明里 | `crates/kiana-session/src/subagent/control.rs`（工具 description）、`session_init.rs` |

**无可抄源、自写**（行为参照审计报告与既有实现，不移植代码）：

- `task` 默认激活与 opt-out 组合（S3）：Kiana 自身 `DEFAULT_TOOL_NAMES` + `restore_tools_from_transcript`。
- `WorkEventSink → AgentSessionEvent` 的 LocalSet 桥接（S6 转发器）：trait 为 `Send+Sync`，必须 `mpsc` + `spawn_local`，无同类可抄。
- `--agents` 穿透会话工厂（S2）：Kiana 特有链路（`BuiltSessionOptions` → services → `AgentSessionConfig`）。
- 审批 transport 能力位（S4）：Kiana 的 `has_interactive_ui()` 语义不适用，需自写显式能力开关。
- 「取消运行 → 清挂起审批」（S4）：broker 未提供，需在 `approval_broker.rs` 新增 `abandon_pending_for_run`。

## 验收条件

### 通用约定

- 路径相对 `/home/ctyun/code/kiana`；所有命令在该目录执行。
- 落盘/进协议流的 JSON 必须走 `kiana-json`（`stringify`/`js_object::parse`/`format_js_number`/`sort_js_keys`）；**禁止** `serde_json::to_string` 直出。`--agents` 输入解析用 `kiana_json::parse`（`js_parse` 模块，根部 `pub use` 重导出）。
- 测试筛选：`cargo nextest run -p <crate> -E 'test(<name>)'` 或 `-E 'binary(<file_stem>)'`；多个名字用 `|` 连接（`-E 'test(a) | test(b)'`），nextest 不支持 `a / b` 写法；「零失败」= 进程退出码 0 且输出含 `0 failed`。
- 快照用 insta；快照名写死在 AC 中；验收时 `*.snap` 必须已提交，不允许遗留 `*.snap.new`。
- 所有 TUI/协议快照必须固定 locale/宽度（测试用 `TestBackend` 宽 100、`LANG=C.UTF-8`），避免中文字宽漂移。
- 测试不得打真实模型：子代理用既有 fake provider/`stream_fn` 注入；`task` 的委派用测试专用 delegator。
- 性能/时长：单条 AC 的 nextest 用例 ≤ 10s；`task_wait` 类用例用 `tokio::time::pause`/短 TTL。

#### WP12-AC01 新会话默认激活 `task`

- 场景：Given 无任何工具相关 CLI/settings；When 构建新会话；Then `DEFAULT_TOOL_NAMES` 含 `"task"`（长度 8），`get_callable_tools()` 含 `task`，`task` 的工具定义存在且 `default_active == Some(false)`（语义不变，由默认 active 名单激活），且 `task` 的 `description` 与 `prompt_snippet` 不再宣称 "(opt-in)"。
- 验证：`cargo nextest run -p kiana-config -E 'test(default_tools_include_task)'`；`cargo nextest run -p kiana-session -E 'test(default_session_activates_task)'`
- 通过：两个用例各 `1 passed`；断言 `active_tools()` 含 `task`；断言 `task` 定义的描述文本不含子串 `opt-in`。控制工具族的激活由 AC25 单独断言，本 AC 不依赖 S7 是否已落地。

#### WP12-AC02 opt-out 三条路径都生效

- 场景：Given 三种配置，When 构建会话；Then（a）`--exclude-tools task` → 无 `task`；（b）settings `defaultTools` 显式给出不含 task 的数组 → 无 `task`；（c）`--tools read,bash`（纯名单，无 `+` 修饰符）→ 仅 `read,bash`。三者都不得因默认名单被「补回」task。
- 验证：`cargo nextest run -p kiana-session -E 'test(task_opt_out)'`（新文件 `crates/kiana-session/tests/task_default_activation.rs` 内 3 个用例）
- 通过：3 用例全过；`assert!(!names.contains("task"))`；且（S7 落地后）`task_send` 等控制工具也不在（族随 task 关闭）；S3 阶段先断言 `task` 本身不在。

#### WP12-AC03 无 delegator 时不暴露 `task`

- 场景：Given 会话未启用委派（无 delegator / `create_task_tool_definition()` 返回 `None`）；When 构建会话；Then 工具注册表与 active 名单都不含 `task`，且不产生启动告警；模型侧看不到工具。
- 验证：`cargo nextest run -p kiana-session -E 'test(no_delegator_hides_task)'`
- 通过：`tool_definition("task").is_none()`；active 名单不含；`AgentSessionEvent` 流中无错误事件。

#### WP12-AC04 默认激活但后台不可用 → 启动诊断

- 场景：Given `AgentSessionConfig.continuity = None`（或 `KIANA_CONTINUITY` 与 `KIANA_CONTINUITY_BACKGROUND` 均未开启）且 `task` 激活；When 构建会话（TUI 与 `-p` headless 各一次）；Then 产生一条 warning 诊断 `work.task_background_unavailable`，文案说明「子代理将以前台运行，无法并行；启用 continuity 以使用后台任务」；Given `continuity = Some(ContinuityOptions::new(tmp))`（`background = true`），Then 无该诊断。
- 验证：`cargo nextest run -p kiana-session -E 'test(task_background_unavailable)'`（两个用例）；手工：`KIANA_CONTINUITY=0 KIANA_CONTINUITY_BACKGROUND=0 cargo run -p kiana-coding-agent -- -p "hi" 2>&1 | grep -m1 work.task_background_unavailable`（只看启动日志，grep 命中即退出）
- 通过：关闭时诊断恰好 1 条且 code 正确；开启时 0 条；TUI 状态区显示一次且可滚动查看，不阻塞输入（`TestBackend` 快照断言进入状态区）。

#### WP12-AC05 旧会话恢复的兼容规则

- 场景：Given 一个在 WP12 之前创建的会话（transcript 中 active 名单 = 旧 7 件套，无工具自定义条目）；When resume；Then active 名单 = 新默认 8 件套（含 task）；Given transcript 中用户曾手动改过工具（存在工具状态 custom entry 或名单 ≠ 旧默认集），Then resume 后保持该名单，不补 task。
- 验证：`cargo nextest run -p kiana-session -E 'test(resume_legacy_default_tools) | test(resume_modified_tools)'`
- 通过：两个新 fixture（`crates/kiana-session/tests/fixtures/legacy_session/{legacy_tools.jsonl,tools_modified.jsonl}`；仓库当前没有 `tests/fixtures/`，由本切片新增）分别断言恢复后的 active 集合相等；第二次启动同一会话不重复追加名单变更条目（幂等，`cargo nextest run -p kiana-session -E 'test(resume_default_tools_idempotent)'`）。

#### WP12-AC06 `--agents` 解析：内联 JSON 与 `@file`

- 场景：Given `--agents '{"reviewer":{"description":"d","prompt":"p","tools":["read"]}}'`；When 启动；Then 会话目录中存在来源为 Flag 的 `reviewer`，`task(subagent_type="reviewer")` 可解析（spawn 前无「unknown agent」错误）；Given `--agents @/tmp/x.json` 且文件内容相同；Then 行为一致；Given 非法 JSON（缺花括号）/文件不存在；Then CLI 退出码 2，stderr 含 `--agents` 与具体解析位置，**不进入交互**。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(cli_agents_)'`（新用例放进既有 `crates/kiana-coding-agent/tests/args.rs`）；`cargo nextest run -p kiana-session -E 'test(flag_agent_definition_visible)'`
- 通过：`cli_agents_` 覆盖本 AC 的 4 个用例（内联/`@file`/非法 JSON/缺文件）与 AC08 的 shape 用例全部通过，另加 1 个会话用例；非法输入时进程未创建会话文件（断言 tmp 目录为空）。

#### WP12-AC07 `--agents` 的优先级与跨 `/new` 存活

- 场景：Given 用户目录与 `--agents` 都有 `reviewer`；When 列出定义；Then 只保留 Flag 版（`AgentDefinitionSource::Flag`），且加载报告含一条「被更高优先级覆盖」的信息；When 执行 `/new` 或 `/fork`（经工厂重建会话）；Then `reviewer` 仍为 Flag 版、`/agents` 仍可见。
- 验证：`cargo nextest run -p kiana-session -E 'test(flag_overrides_user_agent) | test(catalog_survives_session_rebuild)'`；`cargo nextest run -p kiana-coding-agent -E 'test(factory_reapplies_agents_flag)'`
- 通过：来源枚举断言相等；重建后 `agent_names()` 与重建前一致；`/fork` 后 transcript 新会话文件不含 agents JSON 原文（定义从配置重建，不写盘）。

#### WP12-AC08 `--agents` 结构校验

- 场景：Given 以下输入，When 解析；Then 全部为**加载错误**（不是静默忽略）：（a）顶层为数组；（b）`reviewer` 不是对象；（c）未知字段 `color`；（d）缺 `description` 或 `prompt`；（e）名字含空格/路径分隔符（`../x`）；（f）`tools` 不是字符串数组。合法输入 `{"a":{...},"b":{...}}` 正常。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(cli_agents_shape_errors)'`；`cargo nextest run -p kiana-session -E 'test(flag_agent_unknown_field_rejected)'`
- 通过：每个错误用例断言 error 文案包含 `agent '<name>'` 与 offending 字段名；退出码 2；合法用例 0。

#### WP12-AC09 项目 agent 目录的信任门禁

- 场景：Given 项目根有 `.kiana/agents/local.md`：When 项目**未信任**；Then 该定义不被加载（`task(subagent_type="local")` 返回 unknown subagent，并列出可用项），但 `/agents` 有一条 `local` 状态为「未加载（项目未信任）」；When 信任后重启/刷新；Then 定义可用、来源为 Project。
- 验证：`cargo nextest run -p kiana-session -E 'test(project_agents_) | test(untrusted_agent_listed_as_not_loaded)'`
- 通过：未信任时 spawn 错误文案形如 `unknown subagent `local`; available: ...`，可用列表**不含** `local`；`/agents` 快照含 `未加载` 与原因；信任后 `agent_names()` 含 `local`。

#### WP12-AC10 会话级定义目录：缓存、刷新与来源视图

- 场景：Given 会话启动后修改了 `<get_agent_dir()>/agents/reviewer.md`（默认 `~/.kiana/agent/agents/reviewer.md`）；When 不刷新直接 `task(subagent_type="reviewer")`；Then 使用启动时快照（旧 prompt），并记录一次 `AgentDefinitionLoadReport`；When `/agents refresh`；Then 目录重建，下一次 spawn 使用新 prompt；Given 目录被删除，Then `refresh` 不 panic，未知 agent 错误列出剩余项。
- 验证：`cargo nextest run -p kiana-session -E 'test(catalog_snapshot_no_reload) | test(catalog_refresh_after_edit) | test(catalog_refresh_survives_missing_dir)'`
- 通过：3 用例断言「同一会话两次 spawn 的 system prompt 字节」相等/不等——这即「不每次新建 loader」的可观察判据；不为构造计数引入测试专用全局状态。

#### WP12-AC11 审批 transport 能力位决定 Interactive/Headless

- 场景：Given 会话由 TUI 创建（transport=Interactive）；When `task` 委派触发一次需要审批的工具；Then `WorkApproval::Interactive`，broker 出现 Pending 记录，发出 `PermissionRequested{approval_id: Some}`；Given print/headless 创建（transport=Headless，默认）；Then 仍 `Headless`，无 broker 记录；Given RPC 创建（transport=Interactive）；Then 同 TUI。
- 验证：`cargo nextest run -p kiana-session -E 'test(work_approval_transport_)'`
- 通过：三种构造分别断言 `task_tool` 收到的 approval 值（测试探针记录 `WorkOptions.approval`）；headless 用例断言 `pending_approvals(false)` 为空。

#### WP12-AC12 批准后 Run 继续、工具真正执行

- 场景：Given 子代理已发出审批请求（fake 工具 `fs.write`）；When `approve_work(approval_id)`；Then `PermissionDecided{decision:"approved"}`，Work run 回到 Running 并完成，fake 工具执行记录恰 1 次，Work 终态为完成且验收通过（`RequirePassed` 满足）。
- 验证：`cargo nextest run -p kiana-session -E 'test(approve_work_resumes_run)'`；`cargo nextest run -p kiana-interactive -E 'test(approval_enter_calls_approve_work)'`
- 通过：工具执行计数 == 1；`matches!(outcome.result.terminal, WorkTerminal::Success { .. })`；TUI 用例断言调用了一次 `approve_work` 且卡片出队。

#### WP12-AC13 拒绝：Work 失败、工具不执行、留收据

- 场景：Given 挂起审批；When TUI 按 Esc 并输入原因「不要改这个文件」→ `deny_work(id, Some(reason))`；Then `PermissionDecided{decision:"denied", reason}`，工具执行计数 0，Work 终态 failed，TUI transcript 出现一行收据（含 work 短 id、工具名、denied、reason）。
- 验证：`cargo nextest run -p kiana-session -E 'test(deny_work_fails_run_no_execution)'`；`cargo nextest run -p kiana-interactive -E 'test(approval_esc_deny_receipt)'`，快照 `work_approval_receipt_denied`
- 通过：执行计数 0；收据快照逐字节相等（insta）；卡片不再出现在 `pending_approvals`。

#### WP12-AC14 TTL 过期与迟到决定

- 场景：Given `set_approval_ttl_ms(100)` + 挂起审批；When 等待 > TTL；Then 审批状态 `Expired`，发 `PermissionDecided{decision:"expired"}`，Work 终态 `WorkTerminal::Failed{stop_reason: Some("approval_expired")}`，卡片从队列移除（TUI 显示过期收据）；When 过期后再 `approve_work(id)`；Then 返回 `Ok` 但 `status` 仍为 `Expired`（既有决定幂等返回，不追加第二条决定、不复活 run），Work 仍 failed，工具执行计数 0。
- 验证：`cargo nextest run -p kiana-session -E 'test(approval_expires_and_late_approve_idempotent)'`；`cargo nextest run -p kiana-interactive -E 'test(expired_card_removed)'`
- 通过：late approve 返回 `Ok`，`view.status == ApprovalStatus::Expired`；transcript 中该 approval 的 `ApprovalDecisionRecord` 条目数仍为 1；执行计数 0。

#### WP12-AC15 多条挂起审批的 FIFO 与焦点

- 场景：Given 同一会话两个子代理各发出 1 条审批；When 事件到达顺序为 A→B；Then ModalArbiter 队列为 [A,B]，只显示 A；按 Enter 批准 A 后，B 成为焦点；再按 Esc 拒绝 B；Then 两次决定分别绑定正确 approval_id（A approved、B denied），无串号。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(multiple_approvals_fifo) | test(approval_focus_after_resolve)'`，快照 `work_approval_queue`
- 通过：决定回调参数断言 id 相等；队列快照匹配；`ModalArbiter::active_approval_mut()` 返回 None 在两者都决后。

#### WP12-AC16 危险工具默认聚焦拒绝

- 场景：Given 审批请求标记 `dangerous=true`（如 `bash` 含 `rm -rf`）；When 卡片构建；Then 默认焦点在「拒绝」，直接 Enter 产生 deny 而非 approve；Given 非危险请求，Then 默认焦点在「批准」。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(dangerous_defaults_to_reject) | test(safe_defaults_to_approve)'`
- 通过：断言 `card.focused_suggestion().map(|s| &s.kind) == Some(&ApprovalSuggestionKind::Reject)`，且 Enter 路径调用 `deny_work`；快照 `work_approval_dangerous`。

#### WP12-AC17 WorkEvent 生产投影：序列、单调、非落盘

- 场景：Given 一次前台委派（fake 工具两步）；When 执行完成；Then 会话事件流收到 `WorkEvent` 序列（`Created` → `Started{profile}` → `AcceptanceEvaluated{status}` → `Terminal{status}`），每个事件 `work_id` 一致、`seq` 严格递增；序列经 `encode_work_event` 后字节与 golden 一致；会话文件（transcript JSONL）**不新增**任何 WorkEvent 条目。
- 验证：`cargo nextest run -p kiana-session -E 'test(work_event_sink_sequence) | test(work_event_not_persisted)'`，insta 快照 `work_event_sequence`（JSON 内容，`assert_json_snapshot!`）
- 通过：`seq` 断言 `windows(2).all(|w| w[0].seq < w[1].seq)`；落盘条目类型集合与委派前相同。

#### WP12-AC18 RPC/print 线协议投影字节稳定

- 场景：Given 会话事件流含 `WorkEvent`；When `serialize_event_line`；Then 输出一行 `{"type":"work_event",...}`，键序按 `reorder_wire_keys`、数字/转义按 kiana-json，与 golden 字节相等；同一输入重复 100 次输出完全相同。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(work_event_wire_)'`（放进既有 `crates/kiana-rpc-print/tests/json_event_parity.rs`）
- 通过：golden 文件逐字节 diff 为空；循环 100 次 `serialize_event_line` 的输出收集进 `Vec<String>`，断言 `iter().all(|line| line == golden)`。

#### WP12-AC19 Sink 生命周期安全（负例）

- 场景：Given 会话被 drop 而子代理任务在后台仍尝试 emit；When 后台完成；Then 无 panic、无 `RefCell already borrowed`、用例进程在 nextest 超时前正常退出；事件被静默丢弃（接收端已关闭时 `emit` 直接返回 `()`）；Given `UnboundedSender` 关闭，Then emit 不阻塞（同步非阻塞发送）。
- 验证：`cargo nextest run -p kiana-session -E 'test(sink_after_session_drop_no_panic) | test(sink_closed_channel_is_noop)'`
- 通过：用例 panic hook 未触发；耗时 < 1s（断言不阻塞）。

#### WP12-AC20 `task_send`：steer 与 follow_up

- 场景：Given 后台子代理运行中；When `task_send(task_id, "改用方案 B", mode="steer")`；Then 子代理下一轮上下文含该消息（fake provider 断言），返回 `{task_id, delivered:"steer"}`；Given 子代理已 completed；When `task_send(..., mode="follow_up")`；Then 子代理被唤起新回合并最终 completed；Given 省略 mode，Then 运行中默认 steer、已完成默认 follow_up。
- 验证：`cargo nextest run -p kiana-session -E 'test(task_send_steer) | test(task_send_follow_up) | test(task_send_default_mode)'`
- 通过：fake provider 记录的消息序列断言；返回 JSON 字段齐全且经 kiana-json 解析。

#### WP12-AC21 `task_send` 错误面（负例）

- 场景：Given 未知 task_id → 错误文案含 `No task found with ID`；Given 空 message / 全空白 → schema 校验失败（`message` 必填非空）；Given 已 cancelled 的任务 + steer → 明确错误「task already cancelled」而不是静默；Given 同一 task 连续两次 follow_up，Then 第二个返回「already queued」类错误而非重复入队。
- 验证：`cargo nextest run -p kiana-session -E 'test(task_send_unknown_id) | test(task_send_empty_message) | test(task_send_cancelled) | test(task_send_double_follow_up)'`
- 通过：4 个错误用例均返回 `Err`/工具 `is_error=true`，且不影响其他任务（另一 task 仍可 send）。

#### WP12-AC22 `task_wait`：成功、超时、未找到、边界

- 场景：Given 后台任务在 50ms 内完成；When `task_wait(task_ids=[id], timeout_ms=1000)`；Then `retrieval_status:"success"`，含 output 与 `status:"completed"`；Given 任务永不完成且 `timeout_ms=100`，Then `retrieval_status:"timeout"`，`status:"running"`，不报错；Given 未知 id，Then `retrieval_status:"not_found"`；Given `timeout_ms=-1` 或 `700000`，Then schema 拒绝（0..=600000）；省略时默认 30000。
- 验证：`cargo nextest run -p kiana-session -E 'test(task_wait_)'`
- 通过：4 用例断言字段值；超时用例实际耗时 < 1s（不挂死）；默认值用 schema 元数据断言。

#### WP12-AC23 `task_interrupt`：取消与清挂起审批

- 场景：Given 后台子代理（协作式取消 token）运行中；When `task_interrupt(task_id)`；Then 任务在 2s 内进入 cancelled，Work 终态 `WorkTerminal::Cancelled`，返回 `{task_id, cancelled:true}`；Given 该子代理有一条 Pending 审批；When interrupt 后再查询；Then `pending_approvals(false)` 不含它，记录状态为 `ApprovalStatus::Denied`（不新增 `Abandoned` 变体，旧账本/旧二进制仍可解析），`ApprovalDecisionKind::Denied` 的 reason 指明 `run cancelled`；随后 `resume_work` 不再因审批被拒；Given 未知 id，Then `No task found with ID`；Given 已结束任务，Then 幂等返回 `{cancelled:false, already_terminal:true}`。
- 验证：`cargo nextest run -p kiana-session -E 'test(task_interrupt_)'`
- 通过：4 用例全过；`pending_approvals(false).is_empty()`；`resume_work` 错误不再含 `awaiting approval`（若仍拒绝，必须是 store/resumable/stages 类原因）。

#### WP12-AC24 `task_resume` 拒绝路径与成功路径

- 场景：Given 以下既有拒绝条件之一，When `task_resume(work_id)`，Then 返回对应既有文案（不得新造一套）：（a）无 durable store → `work resume requires a durable work store`；（b）记录不存在 → `work {id} does not exist`；（c）挂起审批 → `... is awaiting approval (...)`；（d）`resumable=false` → `work {id} is not resumable`；（e）无 session file → `work {id} has no session file to resume`；（f）Run 仍存活 → `work {id} is still running`；（g）定义声明 stages → `cannot be resumed: agent ... declares stages`；（h）profile hash 变化 → `agent profile ... changed since the work was created`。Given 合法失败 Work；Then 新 run `resumedFrom` 指向原 run、`attempts` +1，返回新 task_id，可被 `task_wait` 跟踪。
- 验证：`cargo nextest run -p kiana-session -E 'test(task_resume_)'`
- 通过：至少 8 个拒绝用例逐一 `assert!(error.contains(<上述文案>))`；成功用例断言 durable store 新记录字段。

#### WP12-AC25 控制工具与 `task` 同族激活

- 场景：Given `task` 在 active 名单（默认或显式 `--tools +task`）；When 构建工具注册表；Then `task_send/task_wait/task_interrupt/task_resume` 同时 active 且已注册；Given `task` 被 exclude 或默认名单不含 task；Then 四个控制工具均不 active、不可调用（模型调用报 unknown tool）；Given `--tools read,task`，Then 族展开为 5 个。
- 验证：`cargo nextest run -p kiana-session -E 'test(control_tool_family_)'`；`cargo nextest run -p kiana-config -E 'test(expand_tool_family_task)'`
- 通过：active 集合断言；`tool_definition()` 存在性断言；族展开函数对未知工具名原样返回。

#### WP12-AC26 frontmatter `model`/`effort` 生效

- 场景：Given 定义 `effort: high`；When spawn；Then 子代理 `AgentInitialState.thinking_level == High`；`effort: low` → Low；`effort: xhigh`/`max`/`tokens`（正整数）按 `AgentEffort` 既有变体（`Low`/`Medium`/`High`/`XHigh`/`Max`/`Tokens(u32)`）映射：`Tokens` 映射为 token budget，不设 thinking level；Given `effort: ultra`（非法），Then 加载错误列出允许值；`model` 覆盖父会话模型（fake provider 断言实际使用的 model id）。
- 验证：`cargo nextest run -p kiana-session -E 'test(agent_effort_mapping) | test(agent_effort_invalid) | test(agent_model_override)'`
- 通过：3 用例断言 `AgentInitialState` 与 provider 记录；非法 effort 不影响其他 agent 加载（逐定义报错）。

#### WP12-AC27 frontmatter `mcpServers`

- 场景：Given 父会话已有 MCP server `github`；定义 `mcpServers: ["github"]`（Reference）；When spawn；Then 子代理工具池含 `mcp__github__*`、不含其他 `mcp__*`；Given 引用不存在的 server；Then spawn 明确错误「unknown mcp server 'x'」，不静默；Given Inline 连接配置（对象形式）；Then 明确错误「per-agent MCP servers are not supported; use a reference」，不建立连接。
- 验证：`cargo nextest run -p kiana-session -E 'test(agent_mcp_)'`
- 通过：工具名集合断言；错误文案断言；无网络/进程副作用（用 fake MCP 工具池）。

#### WP12-AC28 frontmatter `hooks`/`skills`/`omitClaudeMd`/未知字段

- 场景：Given 定义含 `hooks`（与 WP06 同 schema 的子集）与 `skills: ["s1"]`；When spawn；Then 子代理的 HookRuntime 含该 hook（触发时 fake hook 执行一次），system prompt 中出现 `s1` 的**正文**（不只是名字）；`omitClaudeMd: true` 时 prompt 不含 CLAUDE.md 内容；未知字段 `foo: 1` 仍为硬错误（逐定义报错且不加载该定义）。
- 验证：`cargo nextest run -p kiana-session -E 'test(agent_hooks_wired) | test(agent_skills_bodies) | test(agent_omit_claude_md) | test(agent_unknown_field_still_error)'`
- 通过：4 用例；skills 正文断言用 fixture 的独特字符串；未知字段错误包含 agent 名与字段名。

#### WP12-AC29 frontmatter `memory`

- 场景：Given `memory: user` 且 `<get_agent_dir()>/agent-memory/reviewer/MEMORY.md` 存在（默认 `~/.kiana/agent/agent-memory/reviewer/MEMORY.md`）；When spawn `reviewer`；Then 子代理 system prompt 含该文件内容（按行/字节上限截断），并在 Work 的 profile hash 或 metadata 中记录 memory 路径；Given `memory: project`，Then 读 `<cwd>/.kiana/agent-memory/reviewer/MEMORY.md`；Given `memory: local`，Then 读 `<cwd>/.kiana/agent-memory-local/reviewer/MEMORY.md`；Given 文件不存在，Then 无错误、无 memory 段；Given 未提供 `memory` 字段（`AgentDefinition.memory == None`），Then 不加载。
- 验证：`cargo nextest run -p kiana-session -E 'test(agent_memory_)'`
- 通过：prompt 断言含独特行；缺失用例 0 错误；`kiana-memory::MemoryScope` 枚举未新增变体（编译期断言/match 穷尽），`AgentMemoryScope` 仍为 User/Project/Local 三档。

#### WP12-AC30 frontmatter `background` 三态

- 场景：Given 定义 `background: true` 且 continuity 开启；When `task(subagent_type=..)` 不带 `run_in_background` 参数；Then 任务后台运行（立即返回 task_id，可 `task_wait`）；Given 调用方显式 `run_in_background=false`，Then 前台执行（覆盖定义）；Given 定义 `background: true` 但 continuity 关闭；Then 工具返回明确错误 `background work requires continuity.background`（既有文案），不回退前台且不静默。
- 验证：`cargo nextest run -p kiana-session -E 'test(agent_background_)'`
- 通过：后台用例断言 `spawn_subagent_with_work_in_background` 被调用（探针）；错误用例断言 `is_error=true` 且文案精确匹配既有错误。

#### WP12-AC31 `/agents` 面板（TUI 与 headless）

- 场景：Given 目录含 builtin 1 个、user 1 个、project 1 个（未信任）、flag 1 个；When TUI 执行 `/agents`；Then 对话框列出 4 行，列为 name/source/model/effort/tools/stages/last run，project 行显示「未加载（项目未信任）」；按 `r` 刷新、Esc 关闭、Enter 查看详情（含 prompt 摘要与 memory 路径）；When headless 执行 `-p '/agents'`；Then 输出稳定文本（同上信息，无 ANSI），`/agents refresh` 与 `/agents reviewer` 子命令可用；`/agents nope` 报未知子命令。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(agents_dialog_)'`，快照 `agents_dialog`；`cargo nextest run -p kiana-session -E 'test(agents_headless_text) | test(agents_unknown_subcommand)'`，快照 `agents_headless`
- 通过：两张 insta 快照字节相等；headless 输出不含 `\x1b[`；TUI 用例断言 4 行且 trust 文案正确。

#### WP12-AC32 兼容、崩溃恢复与全量收口

- 场景：（a）旧 settings（无 `agents`、无新键）加载零行为变化；（b）旧会话文件 resume 成功（AC05 已覆盖，此处复跑）；（c）审批挂起时 `kill -9` 进程，重启后 `recover_work` 将该 Work 标记失败/可恢复，审批不再显示为 Pending，`/agents` 中该 agent 的 last run 为 failed；（d）`work_event` 新事件不进入旧 transcript；旧版本读取新会话文件不因 WorkEvent 失败（人工用上一提交版二进制读一次）。
- 验证：`cargo nextest run -p kiana-session -E 'test(startup_recovery_pending_approval) | test(legacy_settings_no_change)'`；手工：`cargo build -p kiana-coding-agent` 后 tmux 中触发审批 → `kill -9 $(pgrep -f kiana-coding-agent)` → 重启 → `kiana -p '/work status'`
- 通过：恢复用例断言 Work 终态与 `pending_approvals(false).is_empty()`；手工步骤截图/输出附任务记录（kill 命令：`kill -9 $(pgrep -f kiana-coding-agent)`）；旧二进制读取无解析错误。

#### WP12-AC33 子代理工具池不含控制面工具族（防越级）

- 场景：Given `task` 与控制面工具族（`task_send`/`task_wait`/`task_interrupt`/`task_resume`）在 active 名单；When 子代理构建 `get_callable_tools()`；Then 整个族都不在其中（`is_delegation_tool_name` 覆盖全族，不再只匹配 `TASK_TOOL_NAME`）；Given 子代理尝试调用 `task_send`，Then 返回 unknown tool，且父会话 control registry 与任务记录无任何变更（无 steer/follow_up 入队）。
- 验证：`cargo nextest run -p kiana-session -E 'test(subagent_tool_pool_excludes_task_family) | test(subagent_cannot_send_to_parent)'`
- 通过：两个用例；第一个对 5 个名字（`task` + 4 控制工具）断言 `is_delegation_tool_name(name) == true` 且均不在子代理工具池；第二个断言错误为 unknown tool，且调用前后 `control_registry` 句柄数与任务记录不变。

### 完成定义（DoD）

- 上述 33 条 AC 全部通过，证据（nextest 输出、快照文件、手工 tmux 记录）附在任务记录中。
- `cargo nextest run -p kiana-config`、`-p kiana-session`、`-p kiana-interactive`、`-p kiana-rpc-print`、`-p kiana-coding-agent`、`-p kiana-tools` 零失败；全部 `*.snap` 已提交；`find crates -name '*.snap.new' | wc -l` 输出 `0`（有待审快照即失败）。
- `cargo clippy -p kiana-config -p kiana-session -p kiana-interactive -p kiana-rpc-print -p kiana-coding-agent -p kiana-tools --all-targets` 无新增 warning（改动前先落 `/tmp/clippy-before.txt`，用 `diff` 断言新增行 0）；`cargo fmt --check -p <crate>` 对改动 crate 全部通过，且**未**运行 `cargo fmt` 改文件。
- 文档更新：新增 `docs/agents.md`（定义来源/优先级/信任/frontmatter 全字段/控制面工具/`--agents`/`/agents`）；更新 `ARCHITECTURE.md` §4（事件与 `kiana-json` 约定、WorkEvent 非落盘）、§5 模块树（`agent_definition/catalog.rs`、`subagent/control.rs`、`agent_session/control_registry.rs`）；`docs/EXECUTION_FLOW.md` 增「委派审批」时序；`docs/START_HERE.md` 索引一行；`docs/GLOSSARY.md` 增 `SubagentControlHandle`/`WorkEvent`；`docs/agents.md` 明确「子代理工具池过滤整族控制工具」（AC33）。
- 新增依赖仅限已 pin 的 workspace 条目（预计 1 个：`insta` dev-dependency 加入 `kiana-interactive`，workspace 已 pin `=1.43.2`；`tokio::sync::watch` 由既有 tokio 提供，不算新增）；不得升级任何版本。
- 不修改 `reference_project/`；不提交任何 `/tmp` 下文件。

## 任务切片

每个切片 ≤2 人日，按 S1→S10 顺序；S3 依赖 S1（都与 `session_init.rs` restore 段相关），不可并行；S2 可与 S1 并行（除消费目录 API 外无共享文件），S7/S8 必须在 S6 之后（共用 control registry），S9 依赖 WP06 的 hook 契约。每片先用 `cargo check -p <crate>`，再跑本片 AC。

| 切片 | 目标 | 抄源（路径:行号） | Kiana 落点 | 覆盖 AC | 前置 |
|---|---|---|---|---|---|
| S1（2d） | `AgentDefinitionCatalog`：来源优先级、项目目录信任门禁、会话级快照与 `/agents refresh` 重建；替换 `load_subagent_definition` 的每次新建 loader | `ClaudeCode/src/tools/AgentTool/loadAgentsDir.ts:168-560`；`ClaudeCode/src/utils/sessionRestore.ts:200-242`（`restoreAgentFromSession` 的判定顺序） | `crates/kiana-session/src/agent_definition/catalog.rs`（新增）、`agent_definition/mod.rs`、`agent_session/subagent.rs:213-232`、`session_init.rs:671-721`（restore 段） | AC09, AC10 | 无（WP07 仅影响信任 API 稳定性） |
| S2（1.5d） | `--agents <json>` 与 `--agents @file`：CLI 解析 + 穿透 `BuiltSessionOptions` → services → `AgentSessionConfig`，工厂内应用；重复 flag 合并与覆盖告警 | `ClaudeCode/src/main.tsx:1006`、`:2039`；`loadAgentsDir.ts:521-560`（parseAgentsFromJson） | `crates/kiana-coding-agent/src/cli/args.rs`、`app.rs:1795-1810`/`:2355-2391`；`crates/kiana-session/src/agent_session_services.rs:181-211`、`sdk.rs:786-815`、`types.rs:670-722` | AC06, AC07, AC08 | S1（flag 定义要并入目录） |
| S3（1.5d） | `task` 默认激活：`DEFAULT_TOOL_NAMES` 加 `task`（`[&str; 8]`）、三条 opt-out、旧 transcript 兼容、后台不可用诊断；不引入首启向导 | 无可抄源，自写（行为参照 `/tmp/kplan/feature-gap/21-platform.md` P0 结论） | `crates/kiana-config/src/settings/tools.rs:32`；`crates/kiana-session/src/agent_session/session_init.rs:157-166`（默认 active 名单计算）、`:671-721`（restore）；`crates/kiana-session/src/subagent/task_tool.rs:163`（删 "(opt-in)" 文案）；`crates/kiana-coding-agent/src/app.rs:467-478`/`:2579`（诊断合并点） | AC01, AC02, AC03, AC04, AC05 | S1（同改 `session_init.rs`，须串行） |
| S4（2d） | 审批 transport 能力位（Headless 默认）与 Interactive 切换；`abandon_pending_for_run` 修复「取消后残留 Pending 阻塞 resume」 | 无可抄源，自写；判定顺序参照 `codex/codex-rs/core/src/tools/handlers/multi_agents/close_agent.rs` | `crates/kiana-session/src/subagent/task_tool.rs:245-364`（`:260` 取值）、`approval_broker.rs:452-565`（新增 abandon）、`agent_session/approval.rs`、`session_admin.rs`；`sdk.rs`/`agent_session_services.rs`（transport 字段） | AC11, AC14 | S3（task 默认开启后才有意义） |
| S5（2d） | TUI Work 审批卡与收据：新事件分支、`work` 卡 body、FIFO/焦点、危险默认拒绝、决定后收据行；过期/拒绝卡片移除 | `ClaudeCode/src/components/permissions/`（交互形态）；`codex/codex-rs/tui/src/bottom_pane/approval_overlay.rs`、`tui/src/history_cell/approvals.rs` | `crates/kiana-interactive/src/interactive_mode/events.rs:270-1014`（新增两 arm）、`render_core/approval.rs:137-163/296-340`（`work` body）、`render_core/modal.rs`（复用）；新增 `crates/kiana-interactive/tests/work_approval_card.rs`（需在 `crates/kiana-interactive/Cargo.toml` 增 `insta` dev-dependency，workspace 已 pin） | AC12, AC13, AC15, AC16 | S4 |
| S6（2d） | `WorkEventSink` 生产投影：`AgentSessionEvent::WorkEvent`、`SessionWorkEventSink`（mpsc+spawn_local+Weak<Core>）、三个委派入口注入、RPC/print 线协议显式编码、非落盘 | `codex/codex-rs/protocol/src/items.rs`（条目形状）；`codex/codex-rs/core/src/tools/handlers/multi_agents_v2.rs`（activity 语义） | `crates/kiana-session/src/agent_session/types.rs:154+`、`core_init.rs:904-909`；新增 `agent_session/work_event_sink.rs`；`subagent/task_tool.rs`、`agent_session/subagent.rs:165/253/298`（三个委派入口）；`subagent/work.rs:1300`（`encode_work_event`）；`crates/kiana-rpc-print/src/json_event.rs:135/153/270` | AC17, AC18, AC19 | S3（需要默认任务路径） |
| S7（2d） | 控制面一半：`SubagentControlHandle` + 注册表 + `task_send`（steer/follow_up）+ `task_interrupt`（cancel/abort/清挂起）+ 工具族展开 | `ClaudeCode/src/tools/SendMessageTool/SendMessageTool.ts:67-85`、`:520`；`TaskStopTool/TaskStopTool.ts:30-110`；`codex/codex-rs/core/src/tools/handlers/multi_agents_spec.rs:172-242`；`multi_agents/{send_input,close_agent}.rs`；`codex/codex-rs/core/src/agent/registry.rs:29-45`（`AgentRegistry`/`ActiveAgents`）、`agent/{status,control}.rs` | 新增 `crates/kiana-session/src/subagent/control.rs`、`agent_session/control_registry.rs`；`subagent/runner.rs:43-54`（注册句柄）；`agent_session/subagent.rs`（三入口）；`kiana-config/src/settings/tools.rs`（`expand_tool_family`）；`subagent/task_tool.rs:403-405`（`is_delegation_tool_name` 扩到全族，AC33） | AC20, AC21, AC23, AC25, AC33 | S6（事件流可观察）, S4（清挂起） |
| S8（2d） | 控制面另一半：background `watch` 状态通道 + `task_wait`（超时/三态）+ `task_resume`（薄封装 `resume_work`） | `ClaudeCode/src/tools/TaskOutputTool/TaskOutputTool.tsx:33-260`；`ClaudeCode/src/tools/AgentTool/resumeAgent.ts`；`codex/codex-rs/core/src/tools/handlers/multi_agents_spec.rs:56/271-330`；`multi_agents/{wait,resume_agent}.rs` | `crates/kiana-session/src/background/mod.rs`（现状没有 subscribe/wait API：`finish_task` :833 与 `task` :932-943 是状态写入/读取点，需新增 `watch` 发送端供 `task_wait`）；`subagent/control.rs`；`agent_session/subagent.rs:504-520`；新增 `crates/kiana-session/tests/subagent_control_wait.rs` | AC22, AC24 | S7 |
| S9（2d） | frontmatter 全字段落地：effort/model、mcpServers Reference/Inline、hooks、skills 正文、memory、background 三态；未知字段仍硬错 | `codex/codex-rs/agent-roles/src/{agent_role_config,loader,discovery}.rs`；`ClaudeCode/src/tools/AgentTool/agentMemory.ts:13-160`；`ClaudeCode/src/tools/AgentTool/loadAgentsDir.ts:229-250`（MCP 过滤） | `crates/kiana-session/src/subagent/runtime.rs:174-224/664-680`、`subagent/runner.rs:210`（`thinking_level` 赋值点）、`agent_definition/mod.rs:252-303`、新增 `agent_definition/memory.rs`；`agent_session/subagent.rs`（background 解析） | AC26, AC27, AC28, AC29, AC30 | S1；WP06（hooks 契约）；WP17（MCP 工具池形态，软） |
| S10（1.5d） | `/agents` 面板（TUI dialog + headless 文本 + 子命令）、兼容/崩溃恢复收口、文档与 DoD | `ClaudeCode/src/components/agents/{AgentsMenu,AgentsList,AgentDetail}.tsx`；`ClaudeCode/src/commands/agents/agents.tsx:1-11`（薄壳入口，仅注册）；`ClaudeCode/src/tasks/LocalAgentTask/LocalAgentTask.tsx`（状态列）；模板 `crates/kiana-interactive/src/components/tasks_dialog.rs` | `crates/kiana-session/src/panel_commands.rs:81-108/143-182`（需放宽「除 `/work` 外面板命令不接受参数」的既有约束，支持 `/agents refresh` 与 `/agents <name>`，见 `:39/:142` 文档注释）；新增 `crates/kiana-interactive/src/components/agents_dialog.rs`；`interactive_mode/commands/panels.rs:12-60`；新增 `docs/agents.md` | AC31, AC32 | S1, S2, S5, S8, S9；WP15（面板注册约定） |

切片验收口径：每片结束时本片覆盖的 AC 必须能单独跑通；跨片 AC（AC32、AC33）在最后一片复跑一次全量。S2 与 S1 除目录 API 外无共享文件，可并行；S3 必须晚于 S1；S7/S8 与 S5 无共享文件，可并行。

## 依赖与开放问题

### 依赖

| WP | 依赖内容 | 影响切片 |
|---|---|---|
| WP01 config-single-source | settings schema 与合并规则的唯一归属：新增 `agents` 子树的 schema/校验/诊断（`paths`/`enabled`/`disabled`）；`defaultTools` 语义确认 | S2（settings `agents` 部分，软）；S3（`defaultTools`）；S10 |
| WP03 config-diagnostics-hotreload | 统一诊断通道与 warning 展示位置；`work.task_background_unavailable` 要进入同一列表；settings 热重载后 agent 目录是否重建 | S3（硬依赖）；AC04 |
| WP04 permission-rules | `approve/deny` 与 permission rules 的关系；后续「always allow」Work 审批若要落规则，接口归属 | S4（软）；开放问题 3 |
| WP06 hooks | 子代理 hooks 的执行契约：`tool_use_id`/`agent_id` 关联、SubagentStart/Stop 事件、hook 配置 schema | S9（硬依赖）；AC28 |
| WP07 project-trust | `is_project_trusted()` 的稳定 API、信任存储与「信任后热生效」路径 | S1（硬依赖）；AC09 |
| WP09 planning/stages | Work 的 stages 定义与 `resume_work` 的 stages 拒绝语义（`task_resume` 错误分层） | S8（软）；AC24 |
| WP13 headless-sdk | SDK 新选项（transport、agents）是否需要进入公开 SDK 文档；headless 事件流是否暴露 `work_event` | S6（软）；AC18 |
| WP15 commands-tui | slash 命令/面板注册约定、`try_dispatch_panel_command` 扩展点、对话框共享快照写法 | S10（硬依赖）；AC31 |
| WP17 mcp-governance | 父子 MCP 工具池形态（`mcp__server__tool`）与继承方式；Inline 拒绝文案与未来连接 API | S9（软）；AC27 |
| WP20 extension/plugin | 插件 agent 目录的发现与信任（`add_plugin_dir` 的调用方） | S1（软，本 WP 只留 API） |
| WP21 control-plane-protocol | `work_event` 通知与 `agents.*` RPC 命令是否进入协议及版本号；桌面端消费方式 | S6/S10（软）；AC18 |

### 开放问题

1. **`task` 默认开启 vs 首启提示**：本方案选默认开启 + 后台不可用诊断（审计报告 P0）。若产品坚持「首启询问」，需要 FirstTimeSetup 向导（本 WP 不做），且要处理非交互/CI 的默认值。
2. **控制工具命名**：本方案 `task_send/task_wait/task_interrupt/task_resume`；codex 为 `send_input/followup_task/wait/resume_agent/interrupt_agent`。若未来要与 codex 生态对齐可改名，但会破坏 prompt 与快照。
3. **Work 审批的「本会话总是允许」**：本方案不做；若要做，需与 WP04 的 permission rules 共用存储与匹配语义，并处理 profile hash 失效。
4. **`agents` settings 键归属**：本方案假设 WP01 承接 schema，WP12 只消费；若 WP01 不做，WP12 需自带（会超出 2 人日，需拆片）。
5. **`--agent <file>` 主线程代理**：审计报告只要求 `--agents`；是否同时支持单文件形式（ClaudeCode 两者都有）待定。
6. **后台 Work 的 resume 语义**：`resume_work` 会新建 run 并重新执行；对「已部分产生副作用」的子代理是否需要「续跑而非重跑」的 checkpoint 语义，属于 Work 抽象的产品决策。
7. **`work_event` 协议命名**：事件名 `work_event` 与字段集是否与 WP21 的 `work.*` 通知统一（例如 `work.event`）需在 WP21 定稿；本 WP 先按 `work_event` 出 golden，改名需同步快照。
8. **`effort` 的 `tokens` 变体**：Kiana 的 `AgentEffort` 若含 token 预算语义，映射为 `token_budget` 还是 thinking level 需产品确认；本方案按「budget 不设 thinking level」实现。
9. **审批 TTL 对委派的适用值**：默认 600s 对子代理可能过长（人不在时阻塞后台并发）；是否给委派单独 TTL（如 120s）待定，本方案沿用 600s。
10. **RPC 是否暴露 `agents.*` 与 `work.send/wait`**：本 WP 只保证事件可见与 TUI 可用；RPC 命令是否补齐（供桌面端）需与 WP21/WP22 对齐。
11. **`/agents` 的 last run 数据源**：本方案用 durable store 中该 agent 名下最近 Work；若 store 未按 agent 名索引，需要额外索引或降级为「本会话最近一次」。
12. **`hooks` 字段的子代理作用域**：定义里的 hooks 是否允许覆盖父会话 hooks、还是只追加；需与 WP06 的合并语义对齐（本方案按「追加，不覆盖」）。
