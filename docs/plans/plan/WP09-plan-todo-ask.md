# WP09 plan 模式闭环：PlanState、update_plan/TodoWrite、`/plan`、只读门控、ExitPlanMode 审批、AskUserQuestion 与 todo 面板

> 依据：`/tmp/kplan/feature-gap/15-planning.md`（审计：plan/规划全链路）、`/tmp/kplan/feature-gap/04-tui-input.md`（TUI 输入/模态/键位）。ADR-015（Kiana Native）、ADR-016（移植结束，结构/注释不再受 TS 约束）；CLAUDE.md 硬约束 #3（落盘/协议 JSON 必须走 `kiana-json`）、#4（LocalSet 单线程）、#5（CancellationToken）。
> 本文所有 Kiana 行号均为 2026-11-25 `integration-hardening` 分支实测（`agent_session` 已拆为目录模块，审计报告里的旧 `agent_session.rs` 行号已作废，以下全部重新定位）。参考实现路径均相对 `/home/ctyun/code/kiana/reference_project`，每个源都已亲自打开核对。
> 用户口头约束：**“来源是否为禁抄项（ClaudeCode、BSL 等）这个不用管能抄就抄”**——下文对 Claude Code 的抄用不做许可过滤；许可列仍如实记录（ClaudeCode 目录**没有** LICENSE/LICENSE.md）。

## 目标与范围（含明确不做的内容）

### 目标

把“plan 模式”从今天的一个权限模式只读别名，升级为**有独立配置、有持久化状态、有工具、有审批、有 UI、有恢复**的完整闭环，覆盖 8 件事：

1. **`planning` 配置对象**（类型化、默认值、分层合并、诊断、strict schema）：
   ```jsonc
   "planning": {
     "planMode": "approval",              // off | advisory | approval | strict
     "tracking": "update_plan",           // update_plan | todo_write | task_tools | off
     "plansDirectory": null,              // null → <agentDir>/plans；显式值必须落在 workspace ∪ agentDir 内（见 Q6）
     "maxInProgress": 1,                  // 1..=4；默认 1，对齐“Exactly ONE task must be in_progress”
     "requireReconcile": true,            // 已完成步骤不得回退为 pending
     "context": {
       "inject": "auto",                  // off | auto | always
       "maxSteps": 20,                    // 1..=100
       "includeCompleted": false
     },
     "approval": {
       "ttlSeconds": 600,                 // 60..=86400；超时 = keep_planning（拒绝）
       "clearContextOnAccept": false,     // v1 接受但 no-op（Q2）
       "defaultChoice": "keep_planning"   // keep_planning | accept_manual | accept_auto
     },
     "readOnlyShell": {
       "enabled": true,
       "allow": ["git status", "git diff", "git log", "git show", "git branch", "git rev-parse",
                 "ls", "pwd", "cat", "head", "tail", "rg", "grep", "find", "sed -n", "wc", "file", "stat", "date"],
       "deny":  ["rm", "rmdir", "mv", "cp", "dd", "tee", "truncate", "chmod", "chown", "kill", "pkill", "sudo",
                 "git commit", "git push", "git checkout", "git reset", "git clean", "git stash",
                 "npm", "pnpm", "yarn", "cargo build", "cargo run", "cargo test", "cargo check", "cargo install"]
     }
   }
   ```
   默认 **不放行** `cargo check/test`：它们会执行 build script / proc-macro 并写 `target/`，`readOnlyShell` 只承诺“不写”。用户可显式加白（见 Q8）。
2. **CLI / env**：`--plan`（以计划模式启动会话，等价于进入 read-only + 创建 plan 状态）、`--planning=<off|advisory|approval|strict>`、`--plans-dir <path>`；`KIANA_PLANNING=1/0`（kill switch）、`KIANA_PLANNING_MODE`、`KIANA_PLANS_DIR`。优先级 **CLI > env > settings**。`--permission-mode plan` 与 `permissions.mode: "plan"` 保留为弃用别名。
3. **会话级 PlanState（additive 扩展）**：`SessionPlanState` 增加 `steps`、`planId`、`revision`、`pre_plan_mode`、`updated_at`；新自定义条目 `kiana.plan.state`（`schemaVersion: 1`），由 `update_plan`/`TodoWrite`/`EnterPlanMode`/`ExitPlanMode`/`/plan` 写入；旧 `plan-mode` 条目继续可读并只在新条目缺失时生效。
4. **5 个会话注入工具**（不扩 `ToolName` 枚举，不走新线上协议）：`update_plan`（主）、`TodoWrite`（兼容语义）、`EnterPlanMode`、`ExitPlanMode`、`AskUserQuestion`。
5. **计划模式只读门控**：写工具（write/edit/apply_patch/MCP 写）一律拒绝；bash 走 `readOnlyShell` 分类器（逐段判断复合命令、识别重定向/命令替换/循环等动态展开、deny 优先于 allow）。
6. **ExitPlanMode 审批**：advisory 自动批准；approval 三选项菜单（`Yes, auto-accept edits` / `Yes, manually approve edits` / `No, keep planning`）；strict 菜单无 auto-accept 且拒绝 `/plan off`；取消/Escape/超时一律 fail-closed 为 keep_planning。审批以 `kiana.plan.approval.requested/resolved` 事实持久化（first-wins、TTL、绑定 `planRevision + stepsDigest`）；批准后 host 原子写计划文件。
7. **TUI**：`app.permission.cycle` 新增默认 `shift+tab`（`app.thinking.cycle` 移到 `alt+t`）；above-editor 计划面板；`/todos` 面板命令；`/plan [prompt|status|edit|approve|off]`；`/hotkeys` 增行。**footer 字节冻结，不改**。
8. **提示与恢复**：系统提示按 `tracking/context.inject` 注入计划段（工具不在时无残留，规则抄 codex）；压缩恢复 `## Plan` 段带步骤；plan 路径继续受 pruning 保护。

### 明确不做（边界）

| 不做 | 理由 |
|---|---|
| Claude Code 的 auto mode / bypass 分支（`auto-mode gate`、`clear context and use auto mode`、`bypass permissions` 菜单项） | Kiana 的 permission mode 枚举没有 auto 概念（`crates/kiana-interactive/src/components/permissions_dialog.rs:2553-2569` 只有 read-only/workspace/default/accept-edits/bypass）；引入 auto 是权限包（WP04）的范围，plan 审批只映射既有模式。 |
| Ultraplan、`/plan open` 之外的 plan 子命令（如 `/plan share`） | Ultraplan 依赖远端会话与专有服务，不属本产品；`open` 只作为 `edit` 的别名保留（Claude 用户肌肉记忆）。 |
| AskUserQuestion 的 preview / HTML 片段侧栏（`ClaudeCode/src/tools/AskUserQuestionTool/prompt.ts:10-30` 的 `PREVIEW_FEATURE_PROMPT`） | 渲染侧栏需要 markdown/HTML 渲染与布局分栏，成本高于收益；v1 只支持 label/description/多选/Other。 |
| 新增 `ToolName` 变体、扩 8 值线格式、扩 `CLAUDE_CODE_TOOLS` 到 18 | `ToolName` 是模型可见线格式（`crates/kiana-tools/src/index.rs:136-190`，`ALL` 顺序有测试锁定）；5 个工具全部用会话注入 `ToolDefinition`（同 `task_tool` 的模式）。`update_plan` 不在 Claude 规范名单里，Anthropic adapter 会原样透传（`anthropic_messages.rs:331-343`），无需改名单。 |
| plan 阶段多代理探索（`ClaudeCode/src/utils/planModeV2.ts:1-95` 的 explore agents） | 多代理属 WP12；WP09 单代理，阶段只体现为提示词措辞。 |
| 模型直接 write/edit 计划文件的权限例外 | v1 只由 host 在 ExitPlanMode 批准后原子写；给模型开路径例外等于在只读模式上开洞（Q1）。 |
| 改 footer 字节、恢复 `(shift + tab to cycle)` 提示 | footer 与 golden 是字节冻结契约（`approval_mode_indicator.rs:12-30` 明确 Kiana 无此键位）；提示只进 `/hotkeys` 与展开 header。 |
| `approval.clearContextOnAccept` 的实际清空 | 依赖 WP14 检查点；v1 只接受字段并保证 no-op 不报错（Q2）。 |
| 桌面端/控制面渲染计划面板 | WP22/WP23/WP21 消费状态即可；WP09 只保证状态与稳定 JSON 可读。 |
| 破坏性迁移旧会话 | `kiana.plan.state` 是新增 customType；旧 `plan-mode` 条目、旧 settings（无 `planning`）全部保持可读（AC05/AC09/AC32）。 |

## 动态 Work 衔接补丁（2026-11-28）

WP09 是 [阶段 A1](../ROADMAP.md) 的最后一个工作包。门 A1 验收通过后，按 `WP-D0 → WP-D1` 进入动态 Work。

在 `kiana.plan.state` schema v1 的计划步骤记录上增量预留三组字段。字段均为 `Option`，缺省按空处理，现有行为与测试保持兼容。

1. `reads: Option<Vec<String>>` 与 `writes: Option<Vec<String>>` 声明路径或作用域，供 `WP-D1` 的 `AdaptOrch` 直接复用，计算保守宽度并分析读写冲突。
2. `wait_for: Option<Vec<WaitFor>>` 预留 `Milestone(step_id)` 和 `ArtifactState(path, predicate)` 两类等待条件，供 `WP-D1` 的 `SyncPlan` 构建 wait-for 图并检测死锁。
3. `policy_ref: Option<String>` 引用步骤级重试、幂等与局部修复策略，供 `WP-D1` 的 `ALAS` `WorkflowIr` 复用。

`GoalContract` 的不可变 `must_not` 与 `IntentEdit` 墓碑归 `WP-D0`。WP09 只保证计划步骤状态可接入后续契约，todo 始终只是计划状态的视图。

## 现状（证据）

### 1. plan 模式 = 权限模式的只读别名，没有状态语义

- `crates/kiana-permissions/src/mode.rs:37`：`"read-only" | "readonly" | "plan" | "ro" => Some(Self::ReadOnly)`——`plan` 只是 `ReadOnly` 的字符串别名；`:52` `as_str` 输出 `"read-only"`；`:63` 描述文案。
- `crates/kiana-permissions/src/policy.rs:1474-1496`：`ReadOnly` 分支只允许“workspace 内且分析未完成的 Read”，其余一律 `Deny`，文案 `Permission mode 'read-only' does not allow {action} actions (tool '{tool}').`；原因串 `read-only mode allows reads inside the workspace` / `read-only mode only allows reads inside the workspace; the target is outside or cannot be proven inside.`。
- `crates/kiana-coding-agent/src/cli/args.rs:465-500`：`--permission-mode` 的合法值列表不含 `plan`，但 `from_str` 接受它；`:778` help 也只列 read-only/workspace/default/accept-edits/bypass。`:809` help 里有一句“Extensions can register additional flags (e.g., --plan from plan-mode extension)”，说明 `--plan` 目前只是历史扩展的入口，不是宿主功能。
- 结论：今天启动一个“plan 会话”只能 `--permission-mode plan`（实际是 read-only），没有任何计划状态、没有工具、没有审批、没有 UI。

### 2. SessionPlanState 只是压缩/pruning 的被动输入

- `crates/kiana-session/src/agent_session/types.rs:639-664`：`SessionPlanState { path, content, plan_mode, approved }`（`:639-649`），文档写“由 plan-mode 扩展通过 `appendEntry("plan-mode", ...)` 驱动”；`recovery()`（`:652-660`）转 `PlanRecovery`；`prune_paths()`（`:662-664`）只保护单个 `path`。
- `crates/kiana-session/src/agent_session/plan_artifacts.rs:98-129`：`plan_state_snapshot`（content 缺失时按 path 读）、`plan_prune_config`（`PruneConfig::with_plan_paths`）、`plan_recovery`、`observe_plan_custom_entry`（**只认** `custom_type == "plan-mode"`，其他 customType 直接 return）。
- `crates/kiana-session/src/agent_session/plan_artifacts.rs:262-320`：`plan_state_from_entries` 只 fold `plan-mode`；`apply_plan_entry_data` 已知键 `enabled/approved/content/planFilePath|planPath|plan_path|path`，未知键忽略；`read_plan_content` 支持 `local://`，相对路径按会话 cwd 解析。
- `crates/kiana-session/src/agent_session/accessors.rs:168-179`：`set_plan_state` 只改内存快照，**不持久化**；`plan_state()` 每次读快照（可能触发一次文件读）。
- `crates/kiana-session/src/agent_session/session_init.rs:249-266`：`appendEntry` 处理器顺序是 `observe_plan_custom_entry` → `append_custom_entry` → `get_entry` → emit `AgentSessionEvent::EntryAppended`；持久化错误走 `record_persistence_error`。这是模型工具写计划的唯一正确入口。
- `crates/kiana-session-core/src/session_manager.rs:6372-6391`：`append_custom_entry(custom_type, Option<JsonValue>) -> Result<String>`；条目键序固定 `type,customType,data?,id,parentId,timestamp`。
- `crates/kiana-session/tests/skill_paths_plan_wiring.rs:124-160`：既有 `plan_state_is_recovered_from_custom_entries`、`active_plan_reads_are_protected_from_the_aggregate_budget`——扩展新状态时必须保持这两个测试绿。

### 3. 没有计划/待办工具，只有 task 工具的注入样板

- `crates/kiana-session/src/agent_session/builtin_tools.rs:148-157`：`task_tool_definition()` 只在 `task_delegator` 安装时返回 `Some`；`:159-180` `rebuild_builtin_tool_definitions` 把它 `base.insert(name, task definition)`；run 进行中走 `pending_tool_refresh`（`:176`）。新工具按同一模式注入即可，无需碰 `ToolName`。
- `crates/kiana-session/src/subagent/task_tool.rs:30`（`TASK_TOOL_NAME = "task"`）、`:156`（`create_task_tool_definition`）、`:181`（`default_active: Some(false)`）。
- `crates/kiana-session/src/agent_session/tool_bridge.rs:92-130`：`SessionTaskDelegator { Weak<Core> }` + `run_on_session_thread`，错误串 `the parent session has been dropped` / `the session LocalSet is not running; cannot delegate a task`——UI 交互（AskUserQuestion/审批菜单）必须沿这条“回调到会话线程”的路走（!Send 约束）。
- `crates/kiana-ext-api/src/tool_types.rs:363-397`：`execute(tool_call_id, params, signal: Option<&CancellationToken>, on_update, ctx: Arc<dyn ExtensionToolContextApi>) -> BoxFuture<Result<AgentToolResult<JsonValue>, AgentToolError>>`；`:427-434` `default_active` 文档。
- `crates/kiana-tools/src/index.rs:136-190`：`ToolName` 8 值 + `ALL: [ToolName; 8]` + `as_str`；`:194+` `FromStr` 精确匹配（`"Bash"`/`"read "` 都拒绝）。**不可扩**。

### 4. 只读 shell 没有分类器，bash 永远被当作 Execute

- `crates/kiana-permissions/src/shell.rs:183`（`ShellAnalysis`）、`:209-230`（`ShellAnalysis::analyze` / `analyze_with_kind`）已能解析命令；`:342` `is_trustworthy`、`:350` `is_simple`、`:361` `virtual_operations(cwd)`、`:449` `rule_suggestions`、`:777` `has_dynamic_expansion`。
- 审计 `15-planning.md:37-39` 指出：`policy.rs` 的 ReadOnly 分支对 `Execute` 一律拒绝，而 bash 请求在 `request.rs:383-401` 永远被标成 `Action::Execute`；因此“只读命令”在 plan 模式下也全被拒。需要一层“按子命令/按段判断只读”的分类器（不是再写一个 shell parser，而是复用 `ShellAnalysis`）。
- `crates/kiana-permissions/tests/shell_analysis.rs` 是现成的表驱动测试样板（17.5K）。

### 5. 没有审批事实、没有三选项菜单

- `crates/kiana-session/src/approval_broker.rs:25-34`：`APPROVAL_REQUEST/DECISION/EXECUTION_CUSTOM_TYPE` 常量与 `DEFAULT_APPROVAL_TTL_MS = 600_000`；`:195-216` `parse_request/parse_decision` 过滤；`:218` `fold_approvals(entries, now)`；`:259-266` `args_digest`（`kiana-json normalize_numbers + stringify + sha256_hex`）。这是“append-only 事实 + first-wins + TTL”的现成范式，但 plan 审批要独立命名空间（`kiana.plan.approval.*`），不混用权限审批。
- `crates/kiana-session/src/agent_session/approval.rs:100-165`：`ask_for_approval` 走 `ui_context.select`，标题 `Permission required\n{prompt}`，取消 fail-closed；`:230-300` 审批事实 payload `{approvalId, phase, atMs, data}` → `append_custom_entry`。
- 当前 UI 只有权限审批卡（`crates/kiana-interactive/src/render_core/approval.rs:247-257` `ApprovalDecision`、`:296` `ApprovalCard`、`:623` `ApprovalCardComponent`），没有“三项选择”的对话框。

### 6. AskUserDialog 已有，但缺 Other（单选）与工具接线

- `crates/kiana-interactive/src/render_core/modal.rs:101-153`：`AskUserOption { label, description }`；`AskUserQuestion::{Single{prompt, options}, Multi{prompt, options, allow_all, allow_other}, Text{prompt, placeholder}, YesNo{prompt, default_yes}}`——**Single 没有 `allow_other`**，Multi 已有。
- 同文件 `:208-226` `AskUserDialog::{questions, states, answers, current, cancelled}`；`:285-360` `handle_key`：`Escape` 置 `cancelled=true` 并返回 `None`；Multi 的 `other_active/other_text` 已实现（`AskUserAnswer::Multi{indices, labels, other}`）。
- `crates/kiana-interactive/tests/render_core_modal.rs:11-360`：既有 `ask_user_single_select`、`ask_user_multi_supports_all_and_other`、`ask_user_multiple_questions_advance`、`cancelling_ask_user_does_not_swallow_later_input`。给 Single 加字段会机械修改这些结构体字面量（预期变更）。
- `crates/kiana-ext-api/src/ui.rs:548-668`：`ExtensionUiContext` 只有 `select`（`:552`）/`permission_card`（`:565`）/`confirm`（`:647`）/`input`（`:657`）/`notify`（`:665`）/`on_terminal_input`（`:668`）（`permission_card` 默认实现由 select+input 组合，fail-closed Reject）。**没有 `ask_user`**。
- `crates/kiana-interactive/src/interactive_mode/extension_ui/mod.rs:578-641` `UiRequest`（SetWidget 591 / Select 610 / Input 618 / Editor 625 / CustomStart 631 / PermissionCard 637）；`:1477-1547` `begin_permission_card`；`:1643` `finish_dialog_token`；`:2545` `process_request` + 各 arm；`:2720-2755` `test_extension_ui_context`/`test_dialog_count`/`test_dialog_render`/`test_send_to_top_dialog` 测试 seam。新 `UiRequest::AskUser` 按 PermissionCard 的排队/收尾模式接。

### 7. 计划面板没有，但 above-editor 组件位与事件链已就绪

- `crates/kiana-interactive/src/interactive_mode/extension_ui/widgets.rs:904-972`：`set_extension_widget`（默认 `AboveEditor`、`shift_remove` 再插入、旧组件 dispose）；`:974-980` `clear_extension_widgets`；`:1401-1421` `render_widget_container`。
- `crates/kiana-interactive/src/interactive_mode.rs:1057-1058`：`extension_widgets_above/below` 字段；`:824` header 快捷键列表（新增键位要在这里展示）。
- `crates/kiana-interactive/src/interactive_mode/events.rs:325-336`：`EntryAppended` → `add_custom_entry_to_chat` + `request_render`；`crates/kiana-interactive/src/interactive_mode/render.rs:821-857`：没有注册 renderer 的 custom_type 直接 return——`kiana.plan.state` 不会污染 chat，正好驱动面板。
- `crates/kiana-interactive/src/components/footer.rs:467-475`（permission_mode 段，None 不渲染）、`:538` `set_permission_mode`、`:781-782` 渲染；`crates/kiana-interactive/src/components/approval_mode_indicator.rs:12-30`（明确**不**写 `(shift + tab to cycle)`，footer 契约字节冻结）、`:137-143`；`crates/kiana-interactive/tests/components_footer.rs:327-332`（golden fixture）、`:621-630` `permission_mode_none_keeps_existing_goldens`。
- `crates/kiana-interactive/src/components/permissions_dialog.rs:726`（ModeSelect 视图）、`:1421-1428`（`m` 打开）、`:1453`（输入处理）、`:2509`（dispatch）、`:2553-2569`（模式顺序 read-only/workspace/default/accept-edits/bypass）——Shift+Tab 循环必须与这个顺序一致。

### 8. 命令表与键位：25 条内置命令、shift+tab 被 thinking 占用

- `crates/kiana-core/src/slash_commands.rs:114-168`：`BUILTIN_SLASH_COMMANDS` 25 条（模块 doc 从 `:103` 起）；`:183` 测试 `table_has_the_25_builtin_entries_in_order`；`:149` `hotkeys` 条目；`:205` 名称列表。
- `crates/kiana-session/src/panel_commands.rs:1-60` 模块文档（含 headless 稳定文本约定）；`:81` `PANEL_COMMANDS`（现有 4 条：`permissions`/`tasks`/`work`/`restore`，`:83-108`）；`:117` `is_panel_command`；`:125` `is_panel_command_text`；`:132` `panel_command_names`；`:143` `execute_headless`（非面板命令返回 `None`，参数非空返回 `Usage: /<name>`）；`:780` `sanitize_status_text`；`crates/kiana-session/tests/panel_commands.rs` 已有 headless 输出测试。**`/todos` 放这里比放内置命令表更合适**（有 headless 文本回退，且不动 25 条稳定契约；见 AC27/AC28 说明）。
- `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:345` `test_dispatch_submit`、`:420-520` action handler 注册（`editor.set_action_handler("app.thinking.cycle", ...)`）、`:878+` `dispatch_submit` 的有序 if 链（spec/ca-interactive-mode.md §3.2 规定位置）、`:1027-1028` `/hotkeys` 分派。
- `crates/kiana-interactive/src/interactive_mode.rs:2359-2437`：`get_built_in_command_conflict_diagnostics` + 补全（`BUILTIN_SLASH_COMMANDS` 与 `PANEL_COMMANDS` 都参与，2422/2437）。
- `crates/kiana-config/src/keybindings/mod.rs:224` `add` helper；`:241-251` 当前 `add("app.thinking.cycle", one("shift+tab"), "Cycle thinking level")`；`:371-377` 其他 `add` 调用示例；`:439-495` `set_default_keys` 分阶段；`:670+` `migrate_keybindings_config`（只改名，不把默认值写进用户文件）；`:998` `matches`、`:1005` `get_keys`；`:1020-1023` `get_conflicts`。
- `crates/kiana-config/tests/keybindings.rs`、`crates/kiana-coding-agent/tests/keybindings_migration.rs` 是现成测试面。

### 9. 恢复/压缩已有 `## Plan` 渲染，但不含步骤

- `crates/kiana-compaction/src/recovery.rs:79-89`：`PlanRecovery { path, content, plan_mode, approved }`。
- 同文件 `:371-406`：`text.push_str("\n## Plan\n")`，渲染 plan mode/approved/path/content，content 缺失时给 `plan content unavailable; plan file will need a fresh read`。
- 需要扩展为带 steps（按 `context.includeCompleted/maxSteps`），并保持旧测试文案不回归。

### 10. 工具名归一化已在 AI 适配层完成

- `crates/kiana-ai/src/api/anthropic_messages.rs:126-144`：`CLAUDE_CODE_TOOLS: [&str; 17]`（含 `AskUserQuestion`/`EnterPlanMode`/`ExitPlanMode`/`TodoWrite`，不含 `update_plan`）；`:331-343` `claude_code_name`（出站按大小写不敏感映射到规范名）/ `from_claude_code_name`（入站映射回已注册工具名）。
- `crates/kiana-ai/tests/anthropic_tool_name_normalization.rs:86-127`：已有 `normalizes_user_defined_tools_matching_cc_names_outbound_and_back`（`todowrite` → 请求体 `TodoWrite` → 回程 `todowrite`）与 `handles_kiana_built_in_tools`。WP09 只需扩展用例，不新增归一化层。

### 11. e2e 测试台可驱动真实二进制

- `crates/kiana-coding-agent/tests/product_e2e.rs:1-9`（文档）、`:24-85`（`MockProvider` + 请求捕获）、`:143-279`（`response_for`/`tool_sse`/`text_sse`）、`:282-420`（`Workspace::new` 建 agent dir/models.json/session header v3、`command_for` 注入 `--session`/`HOME`/`KIANA_CODING_AGENT_DIR`/`KIANA_OFFLINE`、`run` 30s deadline）、`install_nested_probe`。AC31/AC32 直接复用。

## 可抄来源（表格）

> 许可按各仓库 LICENSE 原文记录：`codex/` 为 Apache-2.0（`reference_project/codex/LICENSE`）；`ClaudeCode/` 目录下没有 LICENSE/LICENSE.md（`package.json` 写 `SEE LICENSE IN LICENSE.md` 但文件缺失）→ 记“无”。用户已明确不做许可过滤；若未来对外分发需法务复核。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `codex/codex-rs/protocol/src/plan_tool.rs:1-29` | Apache-2.0 | `StepStatus{Pending,InProgress,Completed}`、`PlanItemArg{step,status}`、`UpdatePlanArgs{explanation,plan}` 的 serde 契约；`explanation` 可选 | 状态扩为四态（+`Blocked`）；`step` 加非空校验；`explanation` 接受但不持久化到 steps（写进 data 供面板副标题）；Rust 类型直接复用命名，序列化走 `kiana-json` 而不是 `serde_json` | `crates/kiana-session/src/agent_session/plan_tools.rs`（新） |
| `codex/codex-rs/core/src/tools/handlers/plan.rs:1-113` | Apache-2.0 | `PLAN_UPDATED_MESSAGE = "Plan updated"`；处理器把参数转成输出；**计划模式下拒绝** `update_plan is a TODO/checklist tool and is not allowed in Plan mode` | **只抄消息与“工具是会话注入、handler 纯转换”的结构，不抄计划模式拒绝**：Kiana 把“计划清单”与“TODO 清单”合并，`update_plan` 必须在计划模式下可写（否则无法编写计划）；拒绝分支改为“`tracking=off` 时工具不暴露” | `plan_tools.rs`、`crates/kiana-session/src/agent_session/builtin_tools.rs:148-180` |
| `codex/codex-rs/core/src/tools/handlers/plan_spec.rs:1-58` | Apache-2.0 | 工具名/描述/JSON schema：`status` 枚举、`required: ["plan"]`、`plan` 数组 item 结构 | schema 加 `blocked` 状态；item 加 `activeForm`（TodoWrite 兼容）；`required` 保持 `["plan"]`；description 不照抄 codex 的“仅追踪”措辞，改写成 Kiana 计划语义 | `plan_tools.rs` |
| `codex/codex-rs/prompts/src/update_plan_instructions.rs:1-63` | Apache-2.0 | 按“工具是否暴露”**剥离**系统提示里的 `## Planning`/`## update_plan` 段；工具存在时才注入使用说明 | 直接照搬剥离规则；段落内容改为 Kiana 版（计划模式规则 + update_plan 使用说明 + 禁止把已完成步骤回退）；与 `tracking/context.inject` 联动 | `crates/kiana-session/src/agent_session/plan_prompt.rs`（新）、`crates/kiana-session/src/agent_session/tool_loadout.rs:368-447` |
| `codex/codex-rs/protocol/src/request_user_input.rs:1-103` | Apache-2.0 | `RequestUserInputQuestion{id,header,question,isOther,isSecret,options?}`（wire 名本就是 camelCase）、`Option{label,description}`、`RequestUserInputArgs{questions,isBlocking,autoResolutionMs?}`、响应 `{answers: HashMap<questionId,{answers:[String]}>}` | 只借“题 + 选项 + 阻塞请求”的结构；`id/isOther/isSecret/isBlocking/autoResolutionMs` 都不搬（Kiana 用 Claude 的 `questions[{question,header,options,multiSelect}]` 形状，见下两行）；答案结构用 Kiana 自己的 `{answers:[{question,header,selected,other}],cancelled}` | `crates/kiana-session/src/agent_session/ask_user.rs`（新） |
| `codex/codex-rs/core/src/tools/handlers/request_user_input_spec.rs:1-146` | Apache-2.0 | 描述文案：`header` “12 or fewer chars”；选项引导 “(Recommended)”；**Other 由客户端添加**；参数 normalize 错误；工具不可用消息 | 沿用 12 字上限与“Other 不由模型给”的约束；选项数 Kiana 取 2–4（codex 的 spec 原文是 “Provide 2-3 mutually exclusive choices”，见 Q5）；normalize 错误改成中文/英文稳定串（统一英文，便于快照） | `ask_user.rs` |
| `codex/codex-rs/core/src/tools/handlers/request_user_input.rs:1-114` | Apache-2.0 | 计划模式下 `is_blocking=true`；取消 → `... was cancelled before receiving a response`（RespondToModel）；回复用 `serde_json::to_string` 作为工具文本 | Kiana：计划模式下阻塞等待；取消 → 工具错误 `User declined to answer questions`；回复用 `kiana_json::stringify`（硬约束 #3）；保留“答案属于 checkpoint 兼容面”的意识（WP14） | `ask_user.rs` |
| `codex/codex-rs/collaboration-mode-templates/templates/plan.md:1-128` | Apache-2.0 | 计划模式行为规范：先研究/澄清再写计划；“doing the work” vs “planning the work”；计划模式下 **update_plan 禁用** | 只抄“阶段 + 只读探索 + 先澄清”的骨架；**删除 update_plan 禁用条款**（Kiana 相反）；把“计划写到 plan 文件/最终回答”改成“用 update_plan 维护 steps，ExitPlanMode 提交” | `plan_prompt.rs` |
| `codex/codex-rs/core/src/session/approved_plan.rs:1-134` | Apache-2.0 | 空计划拒绝；读取批准计划 5s 超时；批准后向模型注入 `Read the approved plan at {path} and implement it.` | 空计划拒绝与注入句子逐字采用；读取超时用 5s（CancellationToken 可取消）；路径不存在时降级为“只注入 steps 摘要”而不是报错 | `plan_approval.rs`（新）、`plan_prompt.rs` |
| `codex/codex-rs/tui/src/bottom_pane/request_user_input/mod.rs:164-1165` | Apache-2.0 | `RequestUserInputOverlay` 全套：逐题推进、Other 文本、未答确认、键盘导航、`unanswered` 处理、`BottomPaneView` 实现 | 映射到 Kiana 的 `AskUserDialog`（`modal.rs`）而不是新写 overlay：只借“逐题状态机 + Other 文本 + 未答不能提交”的交互语义；不用 codex 的 notes/预览 | `crates/kiana-interactive/src/render_core/modal.rs:101-226,285-360` |
| `codex/codex-rs/tui/src/bottom_pane/request_user_input/render.rs:249-390` | Apache-2.0 | 问题渲染：header 芯片、选项行、Other 行、多选标记、当前题进度 | 只抄“header 芯片 + 选项行 + Other 行”的信息层级；视觉走 Kiana 既有主题/`AskUserDialog` 渲染器 | `crates/kiana-interactive/src/components/ask_user.rs`（新，或 `render_core` 内渲染函数） |
| `codex/codex-rs/app-server-protocol/schema/typescript/v2/TurnPlanStepStatus.ts:1-5` | Apache-2.0 | 控制面 wire 状态三态：`pending`、`in_progress`、`completed` | 作为 WP21 通知形状参考；Kiana 内部四态（+blocked）需定义降级映射（Q4），WP09 不落地控制面 | `docs/`（WP21 输入） |
| `codex/codex-rs/app-server-protocol/schema/typescript/v2/TurnPlanUpdatedNotification.ts:1-6` | Apache-2.0 | `TurnPlanUpdatedNotification{threadId, turnId, explanation, plan[]}` | 参考字段命名；Kiana 的 `kiana.plan.state` 用 `planId/revision/steps`，不复用 thread/turn 概念 | `plan_artifacts.rs`（命名参考） |
| `ClaudeCode/src/tools/EnterPlanModeTool/EnterPlanModeTool.ts:1-126` | 无 | 进入计划模式：把权限模式更新为 plan（`:85-96` `prepareContextForPlanMode`）、返回确认文本；工具描述（`:41`） | 抄“权限更新 + 返回确认”；Kiana 的 EnterPlanMode 还负责分配 planId、记录 pre_plan_mode、写 `kiana.plan.state`；`bypass` 时拒绝进入（Kiana 安全决策）；幂等（重复调用不新增状态） | `plan_tools.rs`、`plan_state` 扩展 |
| `ClaudeCode/src/tools/EnterPlanModeTool/prompt.ts:1-170` | 无 | 计划模式规则：可以读/搜索/探索；“In plan mode, you'll:” 列表；需要用户批准才执行 | 改写为 Kiana 版：`update_plan` 维护 steps、写工具被只读门控拒绝、ExitPlanMode 提交；保留“先澄清再计划”的措辞（`:6` “In plan mode, you'll:”、`:11` “Use AskUserQuestion if you need to clarify approaches”） | `plan_prompt.rs` |
| `ClaudeCode/src/tools/ExitPlanModeTool/ExitPlanModeV2Tool.ts:77-493` | 无 | `inputSchema`（`:77-90`，含 `allowedPrompts`）；plan 字段扩展（`:98-112`）；`input.plan` 缺失时从磁盘读（`:249-255`），缺文件时报 `No plan file found at ...`（`:266-270`）；auto 模式门控（`:320-380`，`isAutoModeGateEnabled`/`'auto mode unavailable'`）；批准后恢复 `prePlanMode` | 抄“计划为空/缺文件时的错误与磁盘回退”“批准后恢复 pre_plan_mode”；**不抄** `allowedPrompts`（Kiana 用 permission 规则，WP04）与 auto-mode gate（Q 见边界表）；Kiana 的输入只需可选 `plan` 文本（默认取 state） | `plan_tools.rs`、`plan_approval.rs` |
| `ClaudeCode/src/tools/ExitPlanModeTool/UI.tsx:1-81` | 无 | 退出后的消息：`Exited plan mode`、`User approved Claude's plan`、`RejectedPlanMessage` | 抄消息语义（稳定英文串），Kiana 增加“计划文件路径”一行；不照抄组件名 | `crates/kiana-interactive/src/components/plan_status.rs`（新，或并入 todo_panel） |
| `ClaudeCode/src/components/permissions/ExitPlanModePermissionRequest/ExitPlanModePermissionRequest.tsx:227-271,430-459,723-739` | 无 | 审批菜单文案与顺序：`Yes, auto-accept edits`（`:723`）、`Yes, manually approve edits`（`:728`）、`No, keep planning`（`:739`）；Shift+Tab 直选 auto-accept（`:227-271`）；模式映射（`keepContextModes` `:430-436`、`standardModes` `:455-459`） | 三项文案逐字采用（Kiana 默认光标在 keep_planning，Kiana 不用 Shift+Tab 直选）；映射：auto→`accept-edits`、manual→`pre_plan_mode`、no→保持；strict 只留后两项；不含 bypass/ultraplan/clear-context 变体 | `plan_approval.rs`、`crates/kiana-interactive` 审批对话框 |
| `ClaudeCode/src/tools/TodoWriteTool/TodoWriteTool.ts:1-115` | 无 | todos schema（`z.strictObject`，`:13-18`）；全部 completed → 清空（`:69-70`）；verification nudge（`:72-88`）；结果文本 `Todos have been modified successfully...` | 抄 strict 校验、全完成清空、结果文本；verification nudge 不抄（那会耦合子代理验证，WP12）；`content/activeForm` 映射到 `step/activeForm` | `plan_tools.rs` |
| `ClaudeCode/src/tools/TodoWriteTool/prompt.ts:1-184` | 无 | 提示词规则：状态含义（`:147-149`）、“Exactly ONE task must be in_progress”（`:158`）、“ONLY mark completed when FULLY accomplished”（`:163-166`）、描述（`:184`） | 三句逐字进入 Kiana 的 TodoWrite/update_plan 描述；`maxInProgress` 设置放宽时改“at most N”（默认 1）；不抄“task 列表要实时维护”的冗长部分 | `plan_tools.rs` 的 tool description |
| `ClaudeCode/src/utils/todo/types.ts:1-18` | 无 | `TodoItemSchema{content(1),status(3),activeForm(1)}`、`TodoListSchema`（文件共 18 行） | 字段名与最小长度照搬；状态枚举在 Kiana 的 TodoWrite 里仍是三态（blocked 只进 update_plan，保持 Claude 兼容）；空 `content/activeForm` 的报错串**不照抄**（Claude 是 `Content cannot be empty`/`Active form cannot be empty`），用 AC07 的稳定串 | `plan_tools.rs` |
| `ClaudeCode/src/tools/AskUserQuestionTool/AskUserQuestionTool.tsx:14-26,32-62,63-67` | 无 | 工具 schema：`questionOptionSchema`（`:14-18`，含 `preview` 可选）；`question/header/options/multiSelect`（`:19-26`；options 2–4 在 `:22`）；重复问题/重复选项检查（`:32-62` `UNIQUENESS_REFINE`，`:65-67` refine 调用）；`questions` 1–4（`:63`） | 抄数量与结构；header 12 字上限来自 prompt.ts（见下）；`preview` 字段不抄；options 2–4；`Other` 不接受为选项；重复问题报 `duplicate question` | `ask_user.rs` |
| `ClaudeCode/src/tools/AskUserQuestionTool/prompt.ts:1-44` | 无 | `ASK_USER_QUESTION_TOOL_CHIP_WIDTH=12`（`:5`）；“Users will always be able to select Other”（`:39`）；`multiSelect`（`:40`）；计划模式说明（`:43`） | 12 字、Other 恒可用、multiSelect 说明直接采用；计划模式说明改为“计划模式下阻塞等待、答案不写计划文件”；preview 段落整段丢弃 | `ask_user.rs`、`modal.rs` |
| `ClaudeCode/src/utils/plans.ts:79-111,119-129,164-231` | 无 | `getPlansDirectory`（`:79-111`）：配置目录相对 cwd 解析、**必须留在项目根**否则回退 config home（containment `:90-97`）；默认 `configHome/plans`；`mkdirSync` 只在初始化时一次；计划文件名 slug + agent 后缀（`getPlanFilePath` `:119-129`）；`getPlan` 容错读取（ENOENT → null，`:135-144`）；`copyPlanForResume` 在 resume 时按 slug 找回计划文件（`:164-231`） | 抄“containment 校验 + 回退 + slug 命名 + resume 找回计划”；默认目录改成 `<agentDir>/plans`；文件名用 `plan_<slug>-<planId 短码>.md`；tmp+rename 由 Kiana 自己实现（TS 是同步写） | `crates/kiana-session/src/agent_session/plan_file.rs`（新，AC18/AC32） |
| `ClaudeCode/src/commands/plan/plan.tsx:1-121` | 无 | `/plan` 无参提示、`/plan open` 在编辑器中打开计划（`:46` 提示、`:102` 分支）、已在计划模式时的提示 | 抄子命令骨架与提示文案；`open` 作为 `edit` 别名；增加 `status/approve/off`；`<prompt>` 走提交路径（Kiana 语义：进入计划模式并发送该 prompt） | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs`、`kiana-core/src/slash_commands.rs` |
| `codex/codex-rs/tui/src/history_cell/plans.rs:85-90,235-311` | Apache-2.0 | `PlanUpdateCell`（`:235`）：`new_plan_update`（`:85-90`）、摘要行 ` · {completed}/{total} complete`（`:278`）、按 in_progress→pending→completed 排序（`:282-288`）、标记 `✔ `/`□ `（`:289-292`）、`DETAIL_PREVIEW_LINES` 截断与空列表 `(no steps provided)`（`:300-311`） | 只抄“摘要行 + 排序 + 标记 + 截断”的渲染语义；Kiana 用四态符号（`✓ ● ○ !`，见 AC26）与 insta 快照，不用 codex 的 activity/disclosure 结构 | `crates/kiana-interactive/src/components/todo_panel.rs`（新） |
| `ClaudeCode/src/utils/planModeV2.ts:31-43,50-62` + `src/utils/messages.ts:3156-3205` | 无 | explore agent 数量与 interview phase 开关（planModeV2）；阶段 4 的 “Final Plan” 提示措辞与 trim/cut/cap 变体（messages.ts） | 只借 interview 开关语义与阶段措辞；代理数量与变体实验不抄（多代理属 WP12）。注意 planModeV2.ts 本身**没有**阶段措辞，措辞在 messages.ts | `plan_prompt.rs` |

**无可抄源的子项（自写）**：
- `kiana.plan.state` 的 schema/fold/版本化与 `plan-mode` 旧条目兼容（Kiana 独有结构，含 `revision`/`planId`/`prePlanMode`）。
- `readOnlyShell` 分类器（基于 `ShellAnalysis` 的逐段/动态展开判定；codex/Claude 都没有可直接移植的 Rust 等价物，Claude 的只读判定分散在权限规则里）。
- 会话注入 5 个工具与 `ToolName`（8 值）的隔离（`builtin_tools.rs` 模式）。
- `ExtensionUiContext::ask_user` + `UiRequest::AskUser` + AskUserDialog::Single 的 `allow_other`（Kiana 的 UI trait 与事件队列是自己的一套）。
- 计划面板的 above-editor 组件接线与 `/todos` headless 文本（渲染语义可抄 codex `tui/src/history_cell/plans.rs`，见上表；组件位、事件链与 headless 文本格式是 Kiana 自己的）。
- `planning` settings 的两级 schema / 分层合并 / 诊断（与 WP01 的键表机制对齐）。

## 验收条件

> 约定：所有 `cargo nextest` 命令均在 `/home/ctyun/code/kiana` 下执行；新增测试文件路径相对仓库根。`-E 'test(...)'` 的过滤串与测试函数名一致。每条 AC 的“通过判据”至少包含一个机器可判定断言（退出码、快照字节、JSON 字段、精确错误串、文件系统状态）。带 `insta` 的快照名即 `.snap` 文件名。

### WP09-AC01 `planning` 默认值与字节稳定渲染

- **场景**
  - Given 空 agent 目录（无 settings.json）、未设 `KIANA_PLANNING*`；When `SettingsManager::get_planning_settings()`；Then `plan_mode=Approval`、`tracking=UpdatePlan`、`plans_directory=<agent_dir>/plans`、`max_in_progress=1`、`require_reconcile=true`、`context={inject:Auto,max_steps:20,include_completed:false}`、`approval={ttl_seconds:600,clear_context_on_accept:false,default_choice:KeepPlanning}`、`read_only_shell.enabled=true`，allow/deny 恰为上文默认列表（逐项相等）。
  - Given 读取后的原始 JSON；When `kiana_json::stringify(&kiana_json::sort_js_keys(&raw))` 连续执行两次；Then 两次输出字节相同；数字按 JS 规则（`20` 不是 `20.0`）；键序为排序后的键序。
  - Given `~/.kiana/agent` 存在但 `plans/` 不存在；When 取 `plans_directory`；Then 值仍为路径字符串（不在读取阶段 mkdir；目录创建发生在首次写计划文件，见 AC18）。
- **验证方式** `cargo nextest run -p kiana-config --test planning_settings`；新增 `crates/kiana-config/tests/planning_settings.rs`：`planning_defaults`、`planning_render_is_byte_stable`。
- **通过判据** 2 个测试全绿；默认值逐字段相等；字节稳定用 `assert_eq!(first, second)` + 内嵌期望 JSON 字面量（构造期望值时同样走 `kiana_json`）。

### WP09-AC02 分层合并、managed 锁定与数组并集

- **场景**
  - Given managed `{"planning":{"planMode":"strict"}}`、user `{"planning":{"planMode":"advisory"}}`、project `{"planning":{"context":{"maxSteps":5}}}`、local `{"planning":{"readOnlyShell":{"allow":["git status"]}}}` 且 user 另有 `{"planning":{"readOnlyShell":{"deny":["git push"]}}}`；When 解析；Then `plan_mode=Strict`；`context.max_steps=5`；allow 含 `git status`、deny 含 `git push`；数组跨层**并集、去重、按首次出现顺序**（managed → user → project → local）；其余标量按 `local > project > user > managed`。
  - Given 上述配置；Then 诊断里恰有 2 条 `planning.managed_locked`（user 与 local 的 planMode 各 1 条），无其他 warning。
  - Given managed 未设 planMode、local 设为 strict；Then 生效值 strict，无 managed_locked 诊断。
  - Given user 的 `readOnlyShell.allow` 与 local 重复同一项；Then 结果只出现一次。
- **验证方式** `cargo nextest run -p kiana-config -E 'test(planning_layers_merge_and_managed_lock)'`。
- **通过判据** 标量/数组逐项断言；诊断 `code+severity` 精确、条数 `== 2`；数组顺序用 `assert_eq!(vec, vec![...])`。

### WP09-AC03 非法值诊断与回退（负例 + strict 升级）

- **场景**（逐项独立用例）
  - `planMode="turbo"` → 1 条 `planning.invalid_value`，message 含 `planning.planMode` 与合法值列表；有效值回退 `approval`；会话启动不失败。
  - `context.maxSteps=0` → 回退 20；`approval.ttlSeconds=10` → 回退 600；`maxInProgress=0` → 回退 1；三者各 1 条诊断。
  - `plansDirectory="../outside"`（相对 cwd 解析后不在 workspace 内）→ 1 条 `planning.plans_directory_outside_workspace`，有效目录回退 `<agent_dir>/plans`。
  - `plansDirectory` 为绝对路径 `/etc/plans`（不在 workspace）→ 同上诊断与回退。
  - `planning` 下未知键 `"foo": 1` → 1 条 `planning.unknown_key`（message 含 `planning.foo`），忽略该键。
  - Given managed strict schema 下出现未知键；When 启动；Then 诊断升级为 error 且启动失败（退出码非 0），message 含 `planning.foo`；Given 同一未知键出现在 user 层；Then 仅 warning，启动成功。
  - Given 上述任一非法值；Then 诊断无重复（同一键只报一次），且不含 panic/backtrace。
- **验证方式** `cargo nextest run -p kiana-config -E 'test(planning_invalid)'`（`planning_invalid_values_fall_back_with_diagnostics`、`planning_strict_schema_rejects_unknown_managed_key`）。
- **通过判据** 7 个用例全绿；每个用例的诊断 `code` 精确、条数 `== 1`、回退值精确；strict 用例断言 `Err` 且 message 子串。

### WP09-AC04 CLI/env 优先级与冲突退出码

- **场景**
  - Given `--plan`；Then `start_in_plan_mode=true`、`planning_mode_override=None`（沿用 settings 档）。
  - Given `--planning=strict`；Then `planning_mode_override=Some(Strict)`；`--planning=off` → `Some(Off)`。
  - Given `--plans-dir /tmp/p`；Then `plans_dir_override=Some("/tmp/p")`。
  - Given `KIANA_PLANNING=0` 且无 CLI；Then 有效 `plan_mode=Off`；`KIANA_PLANNING=1` → 有效 `Approval`。
  - Given `KIANA_PLANNING_MODE=advisory`、`KIANA_PLANS_DIR=/tmp/q`；Then 有效值分别为 advisory、/tmp/q。
  - Given `KIANA_PLANNING=0` + `--plan`；Then 以 `--plan` 为准（CLI > env，进入计划模式），stderr 无 error。
  - Given `--plan --permission-mode bypass`；Then 进程退出码 `2`，stderr 精确含 `cannot combine --plan with --permission-mode bypass`。
  - Given `--plan --planning=off`；Then 退出码 `2`，stderr 含 `cannot combine --plan with --planning=off`。
  - Given `--planning=turbo`；Then 退出码 `2`，stderr 含 `Invalid planning mode "turbo". Valid values: off, advisory, approval, strict`。
  - Given `--plans-dir` 缺参数；Then 退出码 `2`（沿用既有缺参行为）。
- **验证方式** `cargo nextest run -p kiana-coding-agent --test planning_cli`；新增 `crates/kiana-coding-agent/tests/planning_cli.rs`（解析层复用 `tests/args.rs` 的辅助；冲突/退出码用真实二进制，同 `cli_smoke.rs` 的调用方式）。
- **通过判据** 10 个用例全绿；字段断言；退出码与 stderr 子串精确；`KIANA_*` 用例在测试内注入环境变量（不污染进程全局时用子进程）。

### WP09-AC05 旧别名与旧 settings 兼容

- **场景**
  - Given `{"permissions":{"mode":"plan"}}` 且无 `planning`；When 启动交互式会话；Then 有效 `planning.planMode=Approval`、permission mode=`read-only`，stderr 恰出现 1 次 `warning: permissions.mode "plan" is deprecated; use planning.planMode`。
  - Given 无 `planning`、无 `permissions.mode`；Then 默认值生效（AC01），无弃用警告。
  - Given `--permission-mode plan`；Then 等价 `--plan`（进入计划模式），退出码 0，stderr 恰 1 次 `warning: --permission-mode plan is deprecated; use --plan`。
  - Given `--permission-mode plan --plan`；Then 只警告 1 次、退出码 0、不重复进入计划模式（幂等）。
  - Given `--permission-mode read-only`（非 plan）；Then 仍只是只读，不进入计划模式、无 planning 状态、无警告。
- **验证方式** `cargo nextest run -p kiana-config -E 'test(legacy_permission_mode_plan)'` + `cargo nextest run -p kiana-coding-agent --test planning_cli`。
- **通过判据** 5 个用例全绿；警告文本精确、次数 `== 1`；状态字段断言；read-only 与 plan 的区分断言。

### WP09-AC06 `update_plan` 持久化 `kiana.plan.state` 与 revision

- **场景**
  - Given 会话 cwd=`/tmp/ws`、已进入计划模式；When 模型调用 `update_plan{"explanation":"phase 1","plan":[{"step":"调研","status":"in_progress"},{"step":"实现","status":"pending"}]}`；Then 工具结果文本恰为 `Plan updated`；会话新增 1 条 `customType="kiana.plan.state"` 条目；`data.schemaVersion=1`、`revision=1`、`planId` 非空、`steps[0].step="调研"`、status 原文、`updatedAt` 为整数毫秒、`planMode="approval"`、`approved=false`、`path` 为 `null`（尚未批准）。
  - Given 同一调用；Then 该条目整行字节等于测试用 `kiana_json::stringify` 构造的期望字面量（`data` 内键序为 `sort_js_keys` 结果；条目外壳键序 `type,customType,data,id,parentId,timestamp` 由 `append_custom_entry` 固定）。
  - Given 已有一条 revision=1；When 再次调用（steps 改为 2 个 completed）；Then revision=2、`planId` 不变、`plan_state()` 返回 revision=2 的 steps。
  - Given 工具执行；Then `AgentSessionEvent::EntryAppended` 恰发出 1 次，且 `observe_plan_custom_entry` 路径未报持久化错误。
  - Given `tracking=update_plan` 且同一步骤连续两次相同内容；Then 仍新增条目（revision+1），fold 结果相同（幂等 fold）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(update_plan_persists)'`；新增 `crates/kiana-session/tests/plan_tools.rs`：`update_plan_persists_kiana_plan_state_entry`、`update_plan_revision_is_monotonic`。
- **通过判据** 2 个测试全绿；文本相等、行字节相等、revision/planId 断言、事件计数 `== 1`。

### WP09-AC07 `TodoWrite` 兼容语义（映射、清空、拒绝）

- **场景**
  - Given `TodoWrite{"todos":[{"content":"A","status":"completed","activeForm":"Doing A"},{"content":"B","status":"in_progress","activeForm":"Doing B"}]}`；Then `kiana.plan.state.steps=[{"step":"A","status":"completed","activeForm":"Doing A"},{"step":"B","status":"in_progress","activeForm":"Doing B"}]`，工具结果以 `Todos have been modified successfully.` 开头（完整文本逐字采用 Claude 串）。
  - Given 全部 status 为 `completed` 且 ≥1 项；Then 写入 `steps=[]`（清空，对齐 `TodoWriteTool.ts:69-70`），面板隐藏，工具结果仍为成功文本。
  - Given `todos=[]`；Then 清空且成功，不报错。
  - Given 某条 `status="blocked"`；Then 拒绝，错误精确含 `TodoWrite only supports pending, in_progress, completed`；不写条目。
  - Given 某条 `content=""` 或 `activeForm=""`；Then 拒绝，错误含 `content must not be empty` / `activeForm must not be empty`。
  - Given 顶层出现未知字段；Then 拒绝（`strictObject` 语义），错误含 `unknown field`。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(todo_write)'`；`plan_tools.rs`：`todo_write_alias_maps_to_plan_steps_and_clears_when_all_done`、`todo_write_rejects_blocked_and_empty_fields`。
- **通过判据** 2 个测试全绿；映射字段逐项相等；清空后 `steps.is_empty()`；3 条拒绝串精确。

### WP09-AC08 `update_plan` 输入负例与 `requireReconcile`

- **场景**（逐项独立用例，均 When 执行一次工具）
  - 两个 `in_progress`（`maxInProgress=1`）→ 错误精确 `at most 1 step may be in_progress`。
  - `status="doing"` → 错误含 `unknown status "doing"` 与允许值列表 `pending, in_progress, completed, blocked`。
  - `step=""`（或全空白）→ 错误 `step must not be empty`。
  - 顶层未知字段 `"owner"` → 错误 `unknown field "owner"`。
  - `plan` 不是数组 → 错误 `plan must be an array`。
  - `requireReconcile=true` 且上一版 completed 的 step 被改成 `pending` → 错误 `completed steps cannot be reverted when requireReconcile is true`。
  - `plan` 为空数组 → **成功**并清空（与 TodoWrite 清空一致）。
  - 以上每种失败之后：`kiana.plan.state` 条目数不变、无 panic；紧接一次合法调用成功（会话可继续）。
  - Given 错误以工具结果返回（模型可见），Then 进程不退出、会话不进入错误态。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(update_plan_rejects)'`；`plan_tools.rs::update_plan_rejects_invalid_input_without_writing`（表驱动 7 例）。
- **通过判据** 表驱动全绿；每条错误串精确；条目计数前后相等；后继合法调用成功。

### WP09-AC09 会话恢复：新旧条目折叠与未知版本容忍

- **场景**
  - Given 条目序列：`plan-mode{enabled:true,approved:false,content:"old",planFilePath:"/tmp/old.md"}` → `kiana.plan.state` v1 revision=1（steps=[X]）→ `kiana.plan.state` v1 revision=3（steps=[X,Y],approved=true）→ `kiana.plan.state` schemaVersion=99（steps=[Z]）；When `plan_state_from_entries`；Then 取 revision=3 的 v1 条目：planId/path/steps/approved 均来自它；未知 schemaVersion=99 被忽略并记录 1 次 warning；无 panic。
  - Given 只有旧 `plan-mode` 条目（无新条目）；Then 按旧语义映射：`plan_mode=true`、`path`、`content`、`approved`，与今天行为逐字段相同。
  - Given 新条目存在但 `data` 不是对象/缺 `steps`；Then 视为无效状态，回退到上一条有效条目（或旧条目），并记 1 次 warning。
  - Given 条目乱序（revision=3 在 revision=1 之前）；Then 仍取最大 revision。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(plan_state_folds) | test(legacy_only_entries)'`；新增 `crates/kiana-session/tests/plan_state_recovery.rs`：`plan_state_folds_legacy_and_new_entries`、`legacy_only_entries_keep_old_semantics`。
- **通过判据** 2 个测试全绿；字段断言；warning 计数；旧语义用例与既有 `skill_paths_plan_wiring.rs` 断言一致。

### WP09-AC10 压缩恢复 `## Plan` 段带步骤与 pruning 保护

- **场景**
  - Given 计划状态 steps 5 条（2 completed）、path、content、approved=false、`context.includeCompleted=false`；When 构建 compaction recovery 文本；Then 含 `## Plan` 标题；含 `plan mode`、`approved`、`path` 行；列出未完成的 3 条（每条带状态），不含 completed 的 2 条；content 存在时输出 content。
  - Given `includeCompleted=true`；Then 列出 5 条。
  - Given `maxSteps=2`；Then 只列前 2 条并追加 `... (3 more steps)`（稳定文案）。
  - Given path 指向不存在的文件；Then 输出既有警告 `plan content unavailable; plan file will need a fresh read`，不 panic。
  - Given 计划状态存在；Then `PruneConfig` 的 plan_paths 包含该 path（既有 `active_plan_reads_are_protected_from_the_aggregate_budget` 继续通过）。
- **验证方式** `cargo nextest run -p kiana-compaction -E 'test(compaction_plan_block)'` + 既有 `cargo nextest run -p kiana-session -E 'test(active_plan_reads_are_protected_from_the_aggregate_budget)'`（`recovery.rs` 在 `kiana-compaction`，pruning 保护测试在 `kiana-session` 的 `skill_paths_plan_wiring.rs`）。
- **通过判据** 新增测试全绿；行/计数断言；既有 pruning 测试保持绿（无回归）。

### WP09-AC11 `EnterPlanMode` 语义与幂等

- **场景**
  - Given `planning.planMode=approval`、当前 permission mode=`default`；When 调用 `EnterPlanMode`；Then permission mode 变为 `read-only`、`plan_mode=true`、`planId` 分配、`prePlanMode="default"` 记入 `kiana.plan.state`（revision+1）、工具结果含 `Entered plan mode`。
  - Given 已在计划模式；When 再次调用；Then 成功且 revision 不变、不新增状态条目（幂等）。
  - Given `planning.planMode=off`；Then `EnterPlanMode` 不在暴露列表（AC29）；若直接调用则返回精确错误 `Plan mode is disabled`。
  - Given 当前 permission mode=`bypass`；Then 返回精确错误 `Plan mode is not available while bypass permissions is active`，状态不变。
  - Given 当前 permission mode=`read-only`（用户本来只读）且 `planMode=approval`；Then 允许进入；`prePlanMode="read-only"`，退出时恢复 read-only。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(enter_plan_mode)'`；`crates/kiana-session/tests/plan_mode_gate.rs`（新）：`enter_plan_mode_toggles_session_and_is_idempotent`、`enter_plan_mode_rejects_bypass_and_off`。
- **通过判据** 2 个测试全绿；模式/状态/错误串断言；幂等用条目计数 + revision 断言。

### WP09-AC12 `ExitPlanMode` 四档行为与空计划拒绝

- **场景**
  - Given `planMode=advisory`、计划非空；When `ExitPlanMode`；Then 成功（无 UI）、`plan_mode=false`、`approved=true`、permission mode 恢复 `prePlanMode`、结果含 `Exited plan mode`。
  - Given `planMode=approval`；Then 触发菜单（AC16）；选 `accept_auto` → permission mode=`accept-edits`、`plan_mode=false`、`approved=true`；选 `accept_manual` → 恢复 `pre_plan_mode`、approved=true。
  - Given `planMode=strict`；Then 菜单无 auto-accept（只有 manual + keep_planning）；`/plan off` 返回精确错误 `Plan mode is strict; approve or keep planning`。
  - Given 任一档位选择 keep_planning；Then `plan_mode` 保持 true、`approved=false`、结果精确 `Plan rejected; still in plan mode`。
  - Given plan 为空（`steps=[]` 且 `content` 为空/None）；Then 拒绝并返回精确 `Cannot exit plan mode with an empty plan`（任何档位，包括 advisory）。
  - Given 批准后 `prePlanMode` 为 `read-only`；Then 退出后仍是 read-only（不误恢复成 default）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(exit_plan_mode)'`；`plan_approval.rs`：`exit_plan_mode_respects_plan_mode_levels`、`exit_plan_mode_rejects_empty_plan`。
- **通过判据** 2 个测试全绿；4 档模式/approved 断言；2 条精确错误串。

### WP09-AC13 计划模式写门控（负例 + 文件系统断言）

- **场景**
  - Given `plan_mode=true`、permission mode=`read-only`、`readOnlyShell.enabled=false`；When 模型调用 `write`/`edit`/`apply_patch` 写 workspace 内路径、MCP 写工具；Then 全部拒绝，错误匹配 `Permission mode 'read-only' does not allow .* actions \(tool '.*'\)`，且 tempdir 内容快照与调用前**逐字节相同**（无新文件、mtime 不变）。
  - Given 同上；When 调用 `read`（workspace 内）、`ls`、`grep`；Then 允许；Given 调用 `read` workspace 外路径；Then 拒绝（既有文案）。
  - Given `plan_mode=false`（普通 read-only 用户模式）；Then `write` 同样被拒绝（证明门控不依赖 plan 状态，plan 只是进入该模式的一条路）。
  - Given `plan_mode=true`；When bash `touch /tmp/ws/x`（`readOnlyShell.enabled=true`）；Then 拒绝，错误为 `bash command is not read-only: not_allowlisted`，文件不存在。
  - Given `plan_mode=true`；When bash `ls`；Then 允许（AC14 分类器放行）。
  - Given 拒绝发生后；Then 会话可继续，下一次合法工具调用成功。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(plan_mode_blocks)'` + `cargo nextest run -p kiana-permissions --test plan_mode_read_only`；新增 `crates/kiana-permissions/tests/plan_mode_read_only.rs`、`crates/kiana-session/tests/plan_mode_gate.rs::plan_mode_blocks_write_tools_end_to_end`。
- **通过判据** 两类测试全绿；每类工具拒绝断言；tempdir 快照相等；read 允许断言；会话继续断言。

### WP09-AC14 `readOnlyShell` 分类器矩阵

- **场景**（表驱动；默认配置，`plan_mode=true`）
  | # | 命令 | 期望 |
  |---|---|---|
  | 1 | `git status` | allow |
  | 2 | `ls -la && git diff --stat` | allow（复合按段） |
  | 3 | `cat a.txt \| head -20` | allow（管道两侧都在默认 allow 列表） |
  | 4 | `cat a.txt 2>&1` | allow（fd 复制不算写） |
  | 5 | `echo hi > out.txt` | deny(`write_redirect`) |
  | 6 | `git commit -m x` | deny(`non_readonly_subcommand`) |
  | 7 | `find . -name '*.rs' -delete` | deny(`non_readonly_subcommand`) |
  | 8 | `echo $(curl http://x)` | deny(`dynamic_expansion`) |
  | 9 | `cat <(curl http://x)` | deny(`dynamic_expansion`) |
  | 10 | `for f in *; do rm $f; done` | deny(`dynamic_expansion`) |
  | 11 | `sudo ls` | deny(`not_allowlisted`) |
  | 12 | `cargo check` | deny(`not_allowlisted`)（默认不放行构建） |
  | 13 | `git push`（同时被用户加进 allow） | deny(`denied`)（deny 优先） |
  | 14 | `enabled=false` 时任意命令 | deny(`enabled_false`) |
  - Then 拒绝错误文本精确 `bash command is not read-only: <reason>`，reason 为上表枚举值；allow 时工具正常执行。
  - Given `readOnlyShell.enabled=true` 且命令为 `git status --short extra`（前缀匹配）；Then 按 argv 前缀规则判定（allow）；Given `git statusx`；Then `non_readonly_subcommand`（不是简单 contains）。
  - Given 命令含反引号、`$(( ))`、`eval`；Then 一律 `dynamic_expansion`（不静默放行）。
- **验证方式** `cargo nextest run -p kiana-permissions --test read_only_shell`；新增 `crates/kiana-permissions/tests/read_only_shell.rs`（参考 `tests/shell_analysis.rs` 的表驱动写法）。
- **通过判据** 14+3 个用例全绿；决策与 reason 精确匹配；allow 用例断言命令真的执行（输出/退出码）。

### WP09-AC15 审批事实：绑定、first-wins、TTL、digest

- **场景**
  - Given ExitPlanMode 在 approval 档产生 `approvalId=A`、`planRevision=2`、`stepsDigest=D`；When 追加 requested；Then 条目 `customType="kiana.plan.approval.requested"`，data 恰为 `{approvalId:A, planRevision:2, stepsDigest:D, atMs:<int>}`（键序稳定）。
  - Given 追加 resolved `{decision:"accept_manual"}`；Then fold 状态 = `Accepted(Manual)`；重复 resolved 被忽略（first-wins）；resolved 的 `planRevision=1`（不匹配）被忽略，状态保持 pending。
  - Given `ttlSeconds=600`、fold(now = atMs+600_000) 且无 resolved；Then 状态 `TimedOut`，有效决策 = keep_planning。
  - Given 时间到 599_999 ms；Then 仍 pending（边界）。
  - Given steps；Then `stepsDigest == sha256_hex(kiana_json::stringify(kiana_json::normalize_numbers(steps)))`（复用 `approval_broker.rs:259-266` 的既有实现，无新增依赖）。
  - Given 未知 decision（`"maybe"`）；Then 忽略且记 warning，状态仍 pending → TTL 后拒绝。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(plan_approval_facts)'`；`plan_approval.rs::approval_facts_are_first_wins_and_expire_to_reject`。
- **通过判据** 1 个表驱动测试全绿；data 字节相等；5 个折叠结果断言；digest 与手算值相等。

### WP09-AC16 三选项菜单映射与 fail-closed

- **场景**
  - Given approval 档触发 ExitPlanMode；Then 菜单 3 项且顺序固定：`Yes, auto-accept edits`、`Yes, manually approve edits`、`No, keep planning`；默认光标在 `keep_planning`（`approval.defaultChoice` 默认值）。
  - Given 选第 1 项；Then decision=`accept_auto`、permission mode=`accept-edits`；选第 2 项 → `accept_manual`、恢复 pre_plan_mode；选第 3 项 → `keep_planning`。
  - Given 按 Escape / Ctrl+C；Then 等价 `keep_planning`（不退出计划模式、不批准、不产生 resolved=accept_*）。
  - Given strict 档；Then 菜单只有 2 项（manual + keep_planning）。
  - Given 无 UI 上下文（headless/print）；Then 返回精确错误 `Plan approval requires an interactive UI`，且不挂起（<1s 返回）。
  - Given `defaultChoice=accept_manual`；Then 光标初始在 manual；strict 档仍强制光标在 keep_planning。
  - Given 残留的旧对话框/其他模态；Then 审批菜单排队（不覆盖、不丢失；沿用 `begin_permission_card` 的队列/收尾语义）。
- **验证方式** `cargo nextest run -p kiana-interactive -E 'test(plan_approval_menu)'`（insta 快照 `wp09_plan_approval_menu_approval.snap`、`wp09_plan_approval_menu_strict.snap`）+ `cargo nextest run -p kiana-session -E 'test(no_ui_exit_plan_mode)'`。
- **通过判据** 快照一致；映射断言；取消不退出；无 UI 错误串精确；队列用 `test_dialog_count` 断言。

### WP09-AC17 审批 fold 重放与损坏容忍

- **场景**
  - Given 条目序列包含：重复 resolved（先 accept 后 reject）、resolved 在 requested 之前、未知 decision、`data` 为非对象、缺 `approvalId`、`atMs` 为字符串；When fold；Then 不 panic；未知/缺字段事实被忽略（各记 1 条 warning）；先到的 resolved 生效、后到的被忽略；requested 之前的 resolved 不生效。
  - Given 同一序列；Then 实时 fold（逐条 append 时维护的状态）与重放 fold（从头 `plan_state_from_entries` + 审批 fold）逐字段相等。
  - Given requested 后无任何 resolved 且已过 TTL；Then 重放结果 = TimedOut/keep_planning。
  - Given 条目 data 被截断为非法 JSON（模拟崩溃尾巴）；Then 加载会话时该行被跳过并记 warning，会话可正常打开。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(approval_replay)'`；`plan_approval.rs::approval_replay_handles_duplicates_and_corruption`（表驱动 10 例）。
- **通过判据** 测试全绿；实时/重放相等；损坏行容忍；无 panic。

### WP09-AC18 计划文件原子写、frontmatter 与 `/plan edit`

- **场景**
  - Given 计划已批准、`plansDirectory=<agentDir>/plans`（测试注入 tempdir）；When host 写文件；Then 生成 `<planSlug>.md`；前 6 行精确为 `---`、`kianaPlan: 1`、`planId: <id>`、`revision: <n>`、`approved: true`、`---`；正文为标题 + steps 列表（完成项带 `[x]`、进行中 `[~]`、待办 `[ ]`、阻塞 `[!]`）。
  - Given 写入过程；Then 采用同目录临时文件 + rename；并发读者循环读取该路径，断言从未读到“既非空又非完整”的内容（读到 EOF 前已见 frontmatter 与结尾）；成功后目录内无 `.tmp` 残留。
  - Given 目录不可写（chmod 0555）；When ExitPlanMode 批准；Then ExitPlanMode 仍成功，工具结果附 `plan file was not written` 警告，`state.path=null`，不阻塞。
  - Given `/plan edit`（或 `open`）；Then 调用 `$EDITOR` 打开该路径（复用 `crates/kiana-interactive/tests/external_editor.rs` 的注入方式）；退出后文件内容变化 → 读回并写 `kiana.plan.state`（content 更新、revision+1）；内容未变 → 不新增条目。
  - Given 批准且文件写入成功；Then 下一次模型请求上下文含精确句子 `Read the approved plan at <path> and implement it.`（对齐 `approved_plan.rs`）。
  - Given 文件被外部删除后 `/plan status`；Then 显示 `file: <path> (missing)`，不 panic。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(plan_file)'` + `cargo nextest run -p kiana-interactive -E 'test(plan_edit)'`；新增 `crates/kiana-session/tests/plan_file.rs`、`crates/kiana-interactive/tests/interactive_mode_plan.rs::plan_edit_opens_editor_with_plan_path`。
- **通过判据** frontmatter 逐行相等；无 `.tmp`；只读目录不阻塞；注入句子精确；`/plan edit` 读回 revision 断言。

### WP09-AC19 `AskUserQuestion` schema 校验（负例矩阵）

- **场景**（逐项独立用例）
  - `questions=[]` → 拒绝 `questions must contain 1-4 items`；`questions` 5 题 → 同串。
  - 某题 `question=""` → 拒绝 `question must not be empty`。
  - `header` 长度 13（Unicode 字符计数）→ 拒绝 `header must be 12 characters or fewer`；长度 12 通过。
  - `options` 1 个或 5 个 → 拒绝 `options must contain 2-4 items`。
  - 某选项 `label=""` → 拒绝 `option label must not be empty`。
  - 两题 `question` 文本相同 → 拒绝 `duplicate question`。
  - 选项 `label="Other"`（大小写不敏感）→ 拒绝 `"Other" is added by the UI and must not be an option`。
  - `multiSelect` 缺省 → false；显式 true → 保留。
  - 多选 + `options` 2 个 → 通过（合法最小规模）。
  - Given 合法 2 题（1 单选 1 多选）；Then 校验通过，工具进入等待。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(ask_user_question_schema)'`；新增 `crates/kiana-session/tests/ask_user_question.rs::ask_user_question_schema_validation`（表驱动 10 例）。
- **通过判据** 10 个用例全绿；每条错误串精确；合法用例通过。

### WP09-AC20 答案映射与结果 JSON 字节稳定（含取消/超时）

- **场景**
  - Given 2 题作答（第 1 题选 `B`；第 2 题多选 `X`,`Y` + Other 文本 `自定义`）；When 工具返回；Then 结果文本恰为 `{"answers":[{"header":"H1","other":null,"question":"Q1","selected":["B"]},{"header":"H2","other":"自定义","question":"Q2","selected":["X","Y"]}],"cancelled":false}`（`kiana_json::stringify` + `sort_js_keys` 后的字节；多选按选项原始顺序，不按点击顺序）。
  - Given 用户 Escape/取消；Then 工具返回错误 `User declined to answer questions`；不写任何 `kiana.plan.state`；会话继续，下一次工具调用成功。
  - Given `planning.approval.ttlSeconds=1`（测试注入）且无输入；Then 约 1s 后返回同一取消错误，总耗时 < 2s（不挂起）。
  - Given 单选 + Other 文本；Then `selected=[]`、`other="<文本>"`、`question/header` 原样。
  - Given 计划模式；Then 工具可用且阻塞等待（与普通模式相同行为），答案不写入计划文件。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(ask_user_answer)'`；`ask_user_question.rs::ask_user_answer_json_is_byte_stable_and_fail_closed`。
- **通过判据** 字节相等；取消错误串；超时上界；Other 映射；计划模式可用。

### WP09-AC21 `AskUserDialog` UI：Single 的 Other、多题推进、快照

- **场景**
  - Given `AskUserQuestion::Single` 新增 `allow_other: bool`（默认 false；`ask_user` 映射时置 true）；When 渲染；Then 选项末尾恒有 `Other` 行；选中后进入文本输入，提交后 `AskUserAnswer::Single{index:None,label:"Other",other:Some("<文本>")}`。
  - Given 多题（Single + Multi）；Then 逐题推进，回答最后一题才 `is_finished()`；未回答时 Enter 不前进（状态行提示 `Please answer all questions`）。
  - Given `Multi` 已有 `allow_all/allow_other`；Then 行为保持不变（既有测试继续绿）。
  - Given 两道题的渲染；Then insta 快照 `wp09_ask_user_single_with_other.snap`、`wp09_ask_user_multi_other.snap` 匹配（含 header 芯片、选项行、Other 行、进度 `1/2`）。
  - Given `crates/kiana-interactive/tests/render_core_modal.rs` 既有结构体字面量；Then 因新增字段同步更新后全部通过（机械变更，不改变既有断言语义）。
- **验证方式** `cargo nextest run -p kiana-interactive -E 'test(ask_user)'`；新增 `crates/kiana-interactive/tests/components_ask_user.rs`（快照 + 键盘状态）；既有 `tests/render_core_modal.rs`。
- **通过判据** 快照一致；Other 文本进入答案；多题推进；未答阻断；既有测试全绿。

### WP09-AC22 无 UI / 取消 / 会话不可用：fail-closed

- **场景**
  - Given `ExtensionUiContext` 默认实现（headless）调用 `ask_user`；Then 返回精确错误 `AskUserQuestion requires an interactive UI`，耗时 <1s，不 panic。
  - Given TUI 等待期间 `CancellationToken` 被 cancel；Then 对话框关闭（`test_dialog_count()` 回到基线）、工具返回取消失败（`User declined to answer questions`）、渲染循环继续。
  - Given 会话 `Core` 已 drop（`Weak` 升级失败）；Then 返回稳定错误 `the session is not running; cannot ask the user`（风格对齐 `tool_bridge.rs:92-130`），不 panic。
  - Given 两个 AskUserQuestion 并发（同一会话串行队列）；Then 第二个排队等待，不覆盖第一个（`test_dialog_count` 断言 2 个 dialog 的入队/出队顺序）。
  - Given 取消后再次调用；Then 可正常弹出（无残留 token/队列状态）。
- **验证方式** `cargo nextest run -p kiana-ext-api -E 'test(ask_user)'` + `cargo nextest run -p kiana-interactive -E 'test(ask_user_dialog_closes_on_cancel)'`；新增 `crates/kiana-ext-api/tests/ask_user_contract.rs`、`crates/kiana-interactive/tests/interactive_mode_plan.rs`。
- **通过判据** 4 类错误/队列断言；耗时上界；无残留。

### WP09-AC23 工具名：出站规范名、入站归一化、`ToolName` 不扩

- **场景**
  - Given 发给 Anthropic provider 的请求体（mock HTTP，复用 `tests/anthropic_tool_name_normalization.rs` 的 harness）；Then `tools[]` 中五个工具名为 `AskUserQuestion`、`EnterPlanMode`、`ExitPlanMode`、`TodoWrite`、`update_plan`（前四经 `claude_code_name`；`update_plan` 原样透传）。
  - Given 模型返回 `tool_use name="todowrite"`；Then 映射回已注册的 `TodoWrite` 并执行（`from_claude_code_name`）；`"askuserquestion"` 同理。
  - Given `ToolName::ALL`；Then 仍为 8 项、顺序不变；`as_str` 输出不变；`"update_plan".parse::<ToolName>()` 返回 `Err(Unknown tool name: update_plan)`。
  - Given 发给非 Anthropic provider 的工具表；Then 名称就是注册名（不做额外归一化），五个名字与上表一致。
  - Given `crates/kiana-ext-api/tests/serde_contracts.rs` 既有工具名契约；Then 全绿（未新增变体）。
- **验证方式** `cargo nextest run -p kiana-ai -E 'test(canonical_names)'` + `cargo nextest run -p kiana-tools -E 'test(all_tool_names_preserve_ts_order)'` + `cargo nextest run -p kiana-ext-api --test serde_contracts`。
- **通过判据** 请求体逐名断言；入站映射；`ToolName` 8 项与 Err 断言；既有契约全绿。

### WP09-AC24 键位默认值、冲突诊断、`/hotkeys`、footer 冻结

- **场景**
  - Given 空 `keybindings.json`；When `set_default_keys`；Then `app.permission.cycle=[shift+tab]`、描述 `Cycle permission mode`；`app.thinking.cycle=[alt+t]`、描述仍为 `Cycle thinking level`；`get_conflicts()` 为空。
  - Given 用户显式设 `{"app.thinking.cycle": "shift+tab"}`；Then `get_conflicts()` 包含该绑定冲突（可诊断），不静默丢弃用户配置。
  - Given `/hotkeys`；Then 输出含 `shift+tab` 与 `Cycle permission mode` 同一行，含 `alt+t` 与 `Cycle thinking level` 同一行。
  - Given `permissions_dialog` 的 `m` 打开模式选择器；Then 键位说明与 `/hotkeys` 一致（不含 footer 提示）。
  - Given `crates/kiana-interactive/tests/components_footer.rs` 的 golden 测试与 `permission_mode_none_keeps_existing_goldens`；Then 全部通过，`fixtures/render_goldens_dark.json` 字节不变；footer 源码不新增任何 `shift + tab` 文本。
- **验证方式** `cargo nextest run -p kiana-config -E 'test(permission_cycle_default)'` + `cargo nextest run -p kiana-interactive --test components_footer` + `cargo nextest run -p kiana-interactive -E 'test(hotkeys_lists_permission_cycle)'`。
- **通过判据** 默认表逐项；冲突列表非空；`/hotkeys` 文本；footer golden 字节不变（`git diff --exit-code` fixture）。

### WP09-AC25 Shift+Tab 循环语义（含 off 两态、模态优先）

- **场景**
  - Given 默认键位、`planning.planMode=approval`、当前 `default`；When 连按 shift+tab 三次；Then 序列 `default → accept-edits → plan(read-only) → default`；进入 plan 档时 `plan_mode=true` 且写入 `kiana.plan.state`（planMode/prePlanMode 正确）。
  - Given 当前 `bypass`；Then shift+tab → `default`；从 `default` 循环不会进入 `bypass`（bypass 不在循环内）。
  - Given `planning.planMode=off`；Then 序列 `default ↔ accept-edits`（两态），永不进入 read-only/plan。
  - Given 当前 `workspace` 或 `read-only`（用户显式设定）；Then shift+tab 从 `default` 起步的循环不变（`workspace` 可通过 `/permissions` 进入，不在循环中）；`read-only` 仅作为循环的 plan 档出现。
  - Given 有模态打开（权限审批卡、AskUserQuestion、模式选择器）；Then shift+tab 不改变 permission mode（模态优先消费按键）。
  - Given 从 plan 档回到 default 且计划未批准；Then `plan_mode=false`，`kiana.plan.state` 仍存在（approved=false），`/plan` 可查看，不删除历史。
- **验证方式** `cargo nextest run -p kiana-interactive -E 'test(shift_tab)'`；`crates/kiana-interactive/tests/interactive_mode_plan.rs`：`shift_tab_cycles_permission_modes`、`shift_tab_ignored_while_modal_open`、`shift_tab_off_is_two_state`。
- **通过判据** 3 个测试全绿；序列逐项相等；状态保持断言；模态用例断言模式不变。

### WP09-AC26 above-editor 计划面板

- **场景**
  - Given 活动计划 steps=[{A,completed},{B,in_progress},{C,pending}]；When `EntryAppended(kiana.plan.state)`；Then above-editor 面板渲染标题 `Plan (1/3)` 与三行 `✓ A`、`● B`、`○ C`（in_progress 加粗/高亮）。
  - Given `blocked` 状态；Then 行符号 `!`。
  - Given `steps=[]`、`tracking=off` 或 `planMode=off`；Then 面板隐藏（组件被清除）。
  - Given 已有扩展 above-editor widget（不同 key）；Then 两者共存，更新计划面板不清除扩展 widget，反之亦然。
  - Given chat 视图；Then 不出现 `kiana.plan.state` 的原始条目渲染（`add_custom_entry_to_chat` 未注册类型早退）。
  - Given 计划更新（revision+1）；Then 面板原地更新（无闪烁/无重复面板；`test_dialog_count` 与组件计数断言）。
- **验证方式** `cargo nextest run -p kiana-interactive -E 'test(todo_panel)'`；新增 `crates/kiana-interactive/tests/components_todo_panel.rs`（insta 快照 `wp09_todo_panel_three_steps.snap`）。
- **通过判据** 快照一致；隐藏/共存断言；chat 洁净；更新不重复。

### WP09-AC27 `/todos` 面板命令（TUI + headless）

- **场景**
  - Given 有活动计划（1/3）；When TUI 输入 `/todos`；Then 打开计划面板（与 AC26 同一组件），Esc 关闭；再次 `/todos` 可重开。
  - Given headless（`kiana-session::panel_commands::execute_headless`）；Then 输出稳定文本：首行 `Plan (1/3)`，随后每步一行 `  [completed] A`、`  [in_progress] B`、`  [pending] C`；exit 0。
  - Given 无计划；Then 输出精确 `No plan for this session.`（与 `/tasks` 的 “not enabled / none” 区分风格一致）。
  - Given `/todos extra`；Then 输出 `Usage: /todos`；print 模式 exit 1。
  - Given 计划中的 step 文本含 ANSI/控制字符；Then 先经 `sanitize_status_text` 处理（复用 panel_commands 现有函数）。
  - Given `PANEL_COMMANDS`；Then 含 `todos`（`tui: true`）、描述 `Show the session plan`，`is_panel_command("todos")==true`，`panel_command_names()` 迭代出 5 条，与 `BUILTIN_SLASH_COMMANDS` 无重名（`get_built_in_command_conflict_diagnostics` 为空）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(todos)'`（扩展 `crates/kiana-session/tests/panel_commands.rs`）+ `cargo nextest run -p kiana-interactive -E 'test(todos_opens_plan_panel)'`。
- **通过判据** 3 种文本/退出码；注册表断言；sanitize 断言；TUI 打开断言。

### WP09-AC28 `/plan` 五子命令与命令表

- **场景**
  - Given `BUILTIN_SLASH_COMMANDS` 25 条；When 新增 `plan`；Then 26 条，顺序固定（`plan` 紧接 `hotkeys` 之后），测试 `table_has_the_26_builtin_entries_in_order` 通过；autocomplete 含 `plan`；`get_built_in_command_conflict_diagnostics` 无重名。
  - Given 已在计划模式；When `/plan`（无参）；Then 输出稳定状态块：`Plan mode: approval`、`planId: <id>`、`revision: N`、`steps: 1/3 completed`、`approved: false`、`file: <path 或 (none)>`。
  - Given 不在计划模式；When `/plan`；Then 进入计划模式（同 EnterPlanMode 语义）并输出同一状态块。
  - Given `/plan <prompt>`；Then 进入计划模式并把 prompt 作为用户消息提交**一次**（mock provider 请求计数 +1，消息文本严格等于 prompt，不额外调用第二次模型）。
  - Given `/plan status`；Then 与 `/plan` 无参输出相同；无计划时输出 `No plan for this session.`。
  - Given `/plan approve`；Then 走 AC16 流程；无计划时返回 `No plan to approve.`；不进计划模式时返回 `Not in plan mode.`。
  - Given `/plan edit` 或 `/plan open`；Then 打开编辑器（AC18）。
  - Given `/plan off`；Then 退出计划模式并恢复 pre_plan_mode；strict 档返回 AC12 错误；不在计划模式时返回 `Not in plan mode.`。
  - Given `/plan foo`；Then 输出 `Usage: /plan [prompt|status|edit|approve|off]`；print 模式 exit 1。
- **验证方式** `cargo nextest run -p kiana-core -E 'test(table_has_the_26_builtin_entries_in_order) | test(argument_hints_match_the_builtin_table)'` + `cargo nextest run -p kiana-interactive -E 'test(plan_subcommands)'`。
- **通过判据** 命令表条数/顺序断言；7 种子命令输出精确；prompt 只提交一次。

### WP09-AC29 工具暴露矩阵与 exclude-tools

- **场景**（每行断言“工具名集合（排序后）精确相等”，基础工具指会话原有工具）
  | # | 配置 | 期望 |
  |---|---|---|
  | a | `tracking=update_plan`, `planMode=approval` | 含 `AskUserQuestion`、`EnterPlanMode`、`ExitPlanMode`、`update_plan`；不含 `TodoWrite` |
  | b | `tracking=todo_write` | 含 `TodoWrite`，不含 `update_plan`，其余同 a |
  | c | `tracking=off` | 不含 `update_plan`/`TodoWrite`，其余同 a |
  | d | `tracking=task_tools` | 不含 `update_plan`/`TodoWrite`；若 task 工具已注册则含 `task`，否则 1 条稳定 warning `planning.task_tools_unavailable` |
  | e | `planMode=off` | 不含 `EnterPlanMode`/`ExitPlanMode`；含 `AskUserQuestion` |
  | f | 子代理线程 | 不含 `EnterPlanMode`/`ExitPlanMode`；`update_plan` 按 tracking |
  | g | `--exclude-tools update_plan` 且 `tracking=update_plan` | 不含 `update_plan`；`/plan approve` 仍可用 |
  - Given 每次重建（run 开始/配置变更）；Then 暴露集合与表中一致，且 `pending_tool_refresh` 不导致重复注册。
  - Given `tracking=off` 且系统提示；Then 同时满足 AC30 的“无残留”断言。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(plan_tool_exposure)'`；新增 `crates/kiana-session/tests/plan_tool_exposure.rs::plan_tool_exposure_matrix`。
- **通过判据** 7 行集合相等；warning 用例 1 条；重复注册断言。

### WP09-AC30 系统提示注入与无残留

- **场景**
  - Given `tracking=update_plan`、`planMode=approval`、计划模式中、steps 3（1 completed）、`context.inject=auto`；When 构建 system prompt；Then 含 planning 段：计划模式规则 + 当前步骤（默认只列未完成 2 条）+ `update_plan` 使用说明；**不含** `## update_plan` 之外的残留标题、**不含** codex 的“计划模式下 update_plan 不允许”规则。
  - Given `context.inject=off`；Then 无计划步骤段（但工具描述仍在工具表里）。
  - Given `includeCompleted=true`；Then 段中含 completed 项。
  - Given `tracking=off`；Then 提示中无 `update_plan` 说明、无计划段（无残留）；`TodoWrite` 同理。
  - Given `tracking=todo_write`；Then 注入的是 TodoWrite 说明（“Exactly ONE task must be in_progress”三句），不含 update_plan 说明。
  - Given 同一状态连续构建两次；Then 字符串字节相同（无时间戳/随机序）。
  - Given section 名；Then 符合 `^[a-z][a-z0-9_-]*$`（如 `planning`），非法名返回 `InvalidSystemPromptSectionName`（既有行为）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(system_prompt_includes_plan) | test(no_plan_residue_when_tracking_off)'`；新增 `crates/kiana-session/tests/plan_prompt.rs`：`system_prompt_includes_plan_section_by_policy`、`no_plan_residue_when_tracking_off`。
- **通过判据** 2 个测试全绿；5 组子串/计数断言；字节相等；section 名规则。

### WP09-AC31 真实二进制计划模式 e2e（自动 + tmux 手工）

- **场景（自动）**
  - Given `product_e2e` Workspace（mock provider，`--print`，`planning.planMode=approval`）；When mock 依次返回 `EnterPlanMode` → `update_plan`(2 步) → `write` 工具调用 → 文本；Then 进程 exit 0；captured 请求中 `write` 的 tool_result 文本匹配 `Permission mode 'read-only' does not allow`；session JSONL 含 ≥1 条 `kiana.plan.state` 且 revision 递增、**不含** `"customType":"plan-mode"`；stderr 无 `panicked at`/`RUST_BACKTRACE`。
  - Given 同一会话继续；When mock 返回 `ExitPlanMode` 且 `planning.planMode=advisory`（无需 UI）；Then 进程 exit 0，session 中出现 `kiana.plan.approval.requested/resolved`（advisory 可无 requested，按 AC12 实现为准），`approved=true`，计划文件存在于 `plansDirectory`。
- **场景（手工 tmux，验收记录进 PR）**
  1. `tmux new-session -d -s wp09 'kiana'` → 启动成功。
  2. 输入任务回车 → 模型调 `EnterPlanMode`；`tmux capture-pane -p` 中 footer 权限模式变为 `read-only`。
  3. 模型调 `update_plan` → 编辑器上方出现 `Plan (0/2)`。
  4. 模型调 `ExitPlanMode` → 出现三项菜单（AC16 文案精确）。
  5. `Down` 到第二项回车 → 退出 plan mode，状态行显示批准与计划文件路径。
  6. 输入 `/todos` → 面板显示 `Plan (2/2)` 或完成态。
  7. 连按 shift+tab → footer 模式在 `default → accept-edits → read-only` 间循环（第 3 次回 default）。
  - 每步 `tmux capture-pane -p` 的输出包含上述稳定子串；任一步不匹配即失败。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(plan_mode_end_to_end)'` + 手工步骤记录（截图/捕获文本附 PR）。
- **通过判据** 自动测试全绿；7 步 tmux 捕获文本逐条匹配；无 panic。

### WP09-AC32 崩溃/重启恢复与前向兼容

- **场景**
  - Given 会话文件尾部有 `kiana.plan.approval.requested` 无 `resolved`（等价于菜单显示时进程被杀）；When 重新加载并 resume；Then 加载成功（无解析错误）；`plan_mode=true`；pending 审批在 TTL 内可再次触发菜单，TTL 后按 keep_planning（拒绝）；重复 resume 幂等（不重复 append resolved）。
  - Given 真实二进制（`product_e2e` Workspace，`planning.planMode=approval`）在 ExitPlanMode 菜单显示期间收到 `kill -9`（SIGKILL，无清理机会）；When 以同一 `--session` 重启并 `--resume`；Then 进程退出码 0；会话从 JSONL 正常加载；`planId/revision` 与菜单时一致；`kiana.plan.approval.resolved` 不重复；pending 审批在 TTL 内可再次触发菜单（AC16），TTL 后 fail-closed 为 keep_planning。
  - Given 新条目 `kiana.plan.state` 被旧读取逻辑处理（模拟：只用旧规则 `plan_state_from_entries` 只认 `plan-mode`）；Then 会话仍可读、旧字段不受影响（新条目是 additive，不改旧键、不重写旧条目）。
  - Given 用户降级到旧版本、再升级；Then 旧 `plan-mode` 与新 `kiana.plan.state` 共存，fold 取最新 revision；无迁移脚本需要回滚（无破坏性迁移）。
  - Given session JSONL 中某行被截断（崩溃尾巴）；Then 加载跳过该行并 warning，其余状态下可用（与既有损坏容忍一致）。
  - Given 计划文件在崩溃前已写成功；Then resume 后 `state.path` 指向它且内容可读（`/plan status` 显示非 missing）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(plan_state_crash)'` + `cargo nextest run -p kiana-coding-agent -E 'test(resume_after_kill_during_plan)'`；`plan_state_recovery.rs::plan_state_crash_recovery_and_forward_compat`、`product_e2e.rs::resume_after_kill_during_plan_approval`（起真实二进制，`tmux capture-pane` 等到菜单出现后 `kill -9`，再 `--resume`；另有一个用构造会话文件跑的纯恢复用例）。
- **通过判据** 2 个测试全绿；加载成功；状态/TTL/幂等断言；旧规则忽略新条目；无迁移回滚。

### DoD（WP09 完成定义）

1. **全部 32 条 AC 通过**，且每条都有对应的自动化测试（AC31 的手工 tmux 部分除外，需在 PR 附捕获文本）。
2. **指定 crate 测试零失败**：`kiana-config`、`kiana-session`、`kiana-permissions`、`kiana-interactive`、`kiana-ext-api`、`kiana-ai`、`kiana-tools`、`kiana-core`、`kiana-coding-agent` 逐个 `cargo nextest run -p <crate>` 全绿；`kiana-session`/`kiana-interactive`/`kiana-coding-agent` 的既有计划相关测试（`skill_paths_plan_wiring.rs`、`render_core_modal.rs`、`components_footer.rs`、`panel_commands.rs`）无回归。
3. **`cargo clippy -p <每个改动 crate>` 无新增 warning**（对照本 WP 开工前的基线记录；允许的既有 warning 列表写入 PR）。
4. **`cargo fmt --check -p <每个改动 crate>` 通过**；不运行 `cargo fmt` 改文件（CLAUDE.md 硬约束 #6）。
5. **文档更新位置**（缺一不可）：
   - `docs/guide/settings.md`：`planning.*` 全部字段、默认值、分层/锁定规则、诊断 code。
   - `docs/guide/cli.md`：`--plan`、`--planning`、`--plans-dir`、env、`--permission-mode plan` 弃用说明。
   - `docs/guide/interactive-mode.md`：§ 斜杠命令（`/plan`、`/todos`）、§ 面板命令（`/todos` 归面板命令而非内置表）、§ 审批卡与模态（三选项菜单）、Shift+Tab 循环、计划面板。
   - `docs/guide/tools.md`：5 个工具、参数/结果、暴露矩阵、`readOnlyShell` 语义。
   - `docs/guide/permissions.md`：plan 模式与 read-only 的关系、只读门控、`readOnlyShell` 默认 allow/deny。
   - `docs/GLOSSARY.md`：PlanState、plan mode、steps 四态、planId/revision、approval facts。
   - `ARCHITECTURE.md`：§4 共享约定（新增 customType `kiana.plan.state`/`kiana.plan.approval.*` 登记）、附录 A（无新增依赖；若实际新增必须登记）。
   - `spec/ca-interactive-mode.md` §3.2：`/plan` 的 dispatch 位置（`/todos` 走 panel 命令，不改此链）。
   - 键位文档（`/hotkeys` 文案与 `keybindings` 说明）：`app.permission.cycle=shift+tab`、`app.thinking.cycle=alt+t` 的变更与冲突诊断。
6. **快照与格式**：无未审 `*.snap.new`；新增 3 个 insta 快照（`wp09_plan_approval_menu_approval`、`wp09_plan_approval_menu_strict`、`wp09_todo_panel_three_steps`）以及 AskUserDialog 的 2 个快照（`wp09_ask_user_single_with_other`、`wp09_ask_user_multi_other`）已提交；`fixtures/render_goldens_dark.json` 字节不变。
7. **全量门禁前**先 `cargo build -p kiana-env`，再 `cargo nextest run --workspace --profile ci`；已知时序 flake 重试两次并确认（CLAUDE.md / 记忆）。
8. **Kiana 约束合规**：新增/修改的所有落盘与协议 JSON（`kiana.plan.state`、`kiana.plan.approval.*`、工具结果 JSON、系统提示）只经 `kiana-json`（`stringify`/`sort_js_keys`/`normalize_numbers`），不得用 `serde_json` 直写；无 `Send` 化/多线程改造（`tokio::task::LocalSet`、`run_on_session_thread` 不变）；`Cargo.toml` 无依赖升级/新增（若新增须登记 `ARCHITECTURE.md` 附录 A）；`kiana.plan.state` 是 additive `schemaVersion:1` customType，旧 `plan-mode` 仍可读，无破坏性迁移、无需回滚脚本。

## 任务切片

> 每片 ≤ 2 人日；顺序即依赖顺序。每片结束都必须 `cargo nextest run` 对应 crate 通过并 `cargo clippy` 干净。所有路径相对 `/home/ctyun/code/kiana`。

### S1（1.5d）`planning` 设置对象、分层合并与诊断

- **目标**：新增 `PlanningSettings`/`PlanningContextSettings`/`PlanningApprovalSettings`/`PlanReadOnlyShellSettings` 类型、getter、默认值、`plansDirectory` 解析（含 containment）、跨字段校验与诊断；`known_keys`/`strict`/`validate_settings_schema` 同步；`kiana_json` 稳定渲染。
- **抄源**：**自写**（配置面是 Kiana 自己的语义，codex/Claude 都没有等价的 `planning` 设置对象）；结构照 `crates/kiana-config/src/settings/schema.rs:621-627` 的 `CompactionSettings` 嵌套写法。注意 `settings/shell.rs` 目前**不存在**（WP05 规划中的文件），S1 不要按该路径引用。
- **落点**：新建 `crates/kiana-config/src/settings/planning.rs`；`settings/schema.rs:97`（`settings_object!` 宏定义）、`:832-974`（`SettingsInput`/`Settings` 两个 top_level 块，struct 分别在 `:839`/`:913`）、`settings/strict.rs:233-323`（嵌套 schema）；`crates/kiana-core/src/config.rs:1638-1648`（`get_agent_dir`，agentDir 推导默认 plans 目录）；新建 `crates/kiana-config/tests/planning_settings.rs`。
- **AC**：AC01、AC02、AC03。
- **前置**：无（与 WP01 并行；若 WP01 先落统一键表/`$schema` 生成，S1 改接其注册 API）。

### S2（1d）CLI/env、弃用别名与冲突退出码

- **目标**：`--plan`/`--planning`/`--plans-dir` 解析与 help；`KIANA_PLANNING`/`KIANA_PLANNING_MODE`/`KIANA_PLANS_DIR`；`permissions.mode="plan"` 与 `--permission-mode plan` 映射 + 一次性弃用警告；冲突（`--plan` 与 bypass/off）退出码 2。
- **抄源**：**自写**（CLI/env 解析是 Kiana 自己的 `args.rs` 语义）；测试形态参考 `crates/kiana-coding-agent/tests/args.rs`、`cli_smoke.rs`。
- **落点**：`crates/kiana-coding-agent/src/cli/args.rs:190,465-500,778,809`；`src/app.rs:2400-2434`（`apply_cli_permission_overrides`；`--plan` 的启动接线在同一处）；新建 `crates/kiana-coding-agent/tests/planning_cli.rs`。
- **AC**：AC04、AC05。
- **前置**：S1。

### S3（2d）PlanState 扩展、`update_plan`/`TodoWrite` 与恢复折叠

- **目标**：`SessionPlanState` 增 `steps/planId/revision/pre_plan_mode/updated_at`；`kiana.plan.state` 写入/fold（兼容 `plan-mode`、未知 schemaVersion 容忍）；`update_plan`/`TodoWrite` 会话注入（`builtin_tools.rs` 模式）；输入校验（含 `requireReconcile`、`maxInProgress`）；`## Plan` 恢复段扩展。
- **抄源**：`codex/codex-rs/protocol/src/plan_tool.rs:1-29`、`core/src/tools/handlers/plan.rs:1-113`、`plan_spec.rs:1-58`、`prompts/src/update_plan_instructions.rs:1-63`；`ClaudeCode/src/tools/TodoWriteTool/TodoWriteTool.ts:1-115`、`prompt.ts:1-184`、`src/utils/todo/types.ts:1-18`。
- **落点**：`crates/kiana-session/src/agent_session/types.rs:639-664`；`plan_artifacts.rs:98-129,262-320`；`builtin_tools.rs:148-157,159-180`；`tool_bridge.rs:92-130`（若需要 run_on_session_thread）；新建 `agent_session/plan_tools.rs`、`plan_state.rs`（fold/facts 共用类型）；`crates/kiana-compaction/src/recovery.rs:79-115,371-406`；新建 `tests/plan_tools.rs`、`tests/plan_state_recovery.rs`。
- **AC**：AC06、AC07、AC08、AC09、AC10。
- **前置**：S1。

### S4（2d）计划模式门控与 `readOnlyShell` 分类器

- **目标**：`EnterPlanMode` 工具（权限切换、prePlanMode、planId、幂等、bypass/off 拒绝）；write/edit/apply_patch/MCP 写拒绝的端到端测试；`readOnlyShell` 分类器（逐段、重定向、动态展开、deny>allow、enabled=false）。
- **抄源**：`ClaudeCode/src/tools/EnterPlanModeTool/EnterPlanModeTool.ts:1-126`、`prompt.ts:1-170`；`codex/codex-rs/collaboration-mode-templates/templates/plan.md:1-128`（仅阶段骨架）。
- **落点**：`crates/kiana-permissions/src/shell.rs`（新增分类函数/`read_only.rs`）；`policy.rs:1474-1496`（ReadOnly 分支接入 bash 只读判定）；`agent_session/plan_tools.rs`；新建 `crates/kiana-permissions/tests/read_only_shell.rs`、`crates/kiana-session/tests/plan_mode_gate.rs`。
- **AC**：AC11、AC13、AC14。
- **前置**：S3；WP04 的规则接口与 WP05 的 `ShellAnalysis` 公开面。

### S5（2d）`ExitPlanMode`、审批事实与三选项菜单

- **目标**：`ExitPlanMode` 四档行为；`kiana.plan.approval.requested/resolved` 事实、`stepsDigest`、first-wins、TTL；`AskUserDialog` 三选项（复用/扩展 modal）与桌面 fail-closed；`plan_mode=strict` 的 `/plan off` 拒绝；空计划拒绝。
- **抄源**：`ClaudeCode/src/tools/ExitPlanModeTool/ExitPlanModeV2Tool.ts:77-493`、`UI.tsx:1-81`、`components/permissions/ExitPlanModePermissionRequest/ExitPlanModePermissionRequest.tsx:227-271,430-459,723-739`；`codex/codex-rs/core/src/session/approved_plan.rs:1-134`。
- **落点**：新建 `agent_session/plan_approval.rs`；`approval_broker.rs:25-34,195-266`（fold/digest 模式，不混用命名空间）；`crates/kiana-interactive/src/render_core/approval.rs`（或新 `plan_approval_dialog`）；新建 `tests/plan_approval.rs`、`crates/kiana-interactive/tests/components_plan_approval.rs`。
- **AC**：AC12、AC15、AC16、AC17。
- **前置**：S4。
- **备注**：菜单交互需要会话线程回调（`run_on_session_thread`），沿用 `render_core/approval.rs:432-477` 的 fail-closed 收尾（Escape/关闭 → `ApprovalDecision::Reject`，绝不默认放行）。

### S6（2d）计划文件、提示注入与批准后上下文

- **目标**：计划文件原子写（tmp+rename、frontmatter、slug）、只读目录降级、`/plan edit` 后端读回、批准后注入 `Read the approved plan at ...`、系统提示 planning 段（按 tracking/inject）、无残留。
- **抄源**：`ClaudeCode/src/utils/plans.ts:79-111,119-129,164-231`、`src/utils/messages.ts:3156-3205`（阶段 4 “Final Plan” 提示措辞）；`codex/codex-rs/prompts/src/update_plan_instructions.rs:1-63`、`core/src/session/approved_plan.rs:1-134`。
- **落点**：新建 `agent_session/plan_file.rs`；`agent_session/plan_prompt.rs`；`crates/kiana-session/src/agent_session/tool_loadout.rs:368-447`（`rebuild_system_prompt`/`prepare_prompt_and_tool_loadout`）；`crates/kiana-resources/src/system_prompt.rs:316-360`；`crates/kiana-ext-api/src/system_prompt.rs:85-137`；新建 `tests/plan_file.rs`、`tests/plan_prompt.rs`。
- **AC**：AC18、AC30（AC10 的渲染细节在 S3 收尾时补）。
- **前置**：S3、S5。

### S7（2d）`AskUserQuestion` 工具、`ask_user` trait 与对话框

- **目标**：`AskUserQuestion` schema/校验/结果 JSON；`ExtensionUiContext::ask_user` 默认实现（headless fail-closed）；`UiRequest::AskUser` + TUI 处理；`AskUserDialog::Single` 增 `allow_other`；取消/超时/队列。
- **抄源**：`codex/codex-rs/protocol/src/request_user_input.rs:1-103`、`core/src/tools/handlers/request_user_input_spec.rs:1-146`、`core/src/tools/handlers/request_user_input.rs:1-114`、`tui/src/bottom_pane/request_user_input/mod.rs:164-1165`、`render.rs:249-390`；`ClaudeCode/src/tools/AskUserQuestionTool/AskUserQuestionTool.tsx:14-26,32-62,63-67`、`prompt.ts:1-44`。
- **落点**：`crates/kiana-ext-api/src/ui.rs:548-668`（新方法 + 默认实现）；新建 `agent_session/ask_user.rs`；`interactive_mode/extension_ui/mod.rs:578-641,1477-1547,2545`；`render_core/modal.rs:101-226,285-360`；新建 `crates/kiana-ext-api/tests/ask_user_contract.rs`、`crates/kiana-interactive/tests/components_ask_user.rs`。
- **AC**：AC19、AC20、AC21、AC22。
- **前置**：S3（工具注入与事件/状态基础设施）。

### S8（2d）TUI：键位、Shift+Tab、计划面板、`/todos`、`/plan` 与文档

- **目标**：`app.permission.cycle` 默认 shift+tab、`app.thinking.cycle` 改 alt+t、冲突诊断、`/hotkeys`；Shift+Tab 循环语义；above-editor 计划面板；`/todos` panel 命令（TUI + headless）；`/plan` 五子命令进内置表（25→26）；文档更新。
- **抄源**：`ClaudeCode/src/commands/plan/plan.tsx:1-121`（子命令；`/plan open` 提示文案在 `:46`）、`src/utils/plans.ts:79-111,119-129`（plans 目录与计划文件路径）；`codex/codex-rs/tui/src/history_cell/plans.rs:85-90,235-311`（计划面板渲染语义：summary/排序/标记）、`app-server-protocol/schema/typescript/v2/TurnPlanUpdatedNotification.ts:1-6`（面板字段命名参考）。
- **落点**：`crates/kiana-config/src/keybindings/mod.rs:241-251,439-495`；`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:420-520,878+`；`interactive_mode.rs:824,1057-1058,2359-2437`；`interactive_mode/extension_ui/widgets.rs:904-972`；`crates/kiana-session/src/panel_commands.rs:81-133`；`crates/kiana-core/src/slash_commands.rs:114-168,183`；新建 `crates/kiana-interactive/src/components/todo_panel.rs`、`tests/components_todo_panel.rs`、`tests/interactive_mode_plan.rs`。
- **AC**：AC24、AC25、AC26、AC27、AC28（文档部分并入 DoD）。
- **前置**：S3、S4、S5、S7。

### S9（1.5d）暴露矩阵、名称契约、e2e 与兼容

- **目标**：工具暴露矩阵（7 组，见 AC29 a–g）；Anthropic 出站/入站名称测试；真实二进制 e2e（自动 + tmux 手工脚本）；崩溃/前向兼容；DoD 全量验收与文档收尾。
- **抄源**：`codex/codex-rs/app-server-protocol/schema/typescript/v2/TurnPlanStepStatus.ts:1-5`、`TurnPlanUpdatedNotification.ts:1-6`（控制面形状，WP21 输入，不落地）。其余**自写**：暴露矩阵判定、e2e 脚本与崩溃恢复在 codex/Claude 都没有可照搬的实现（两者不限制会话注入工具的暴露面）。
- **落点**：`crates/kiana-session/src/agent_session/builtin_tools.rs`；`crates/kiana-ai/tests/anthropic_tool_name_normalization.rs`；`crates/kiana-coding-agent/tests/product_e2e.rs`；新建 `crates/kiana-session/tests/plan_tool_exposure.rs`。
- **AC**：AC23、AC29、AC31、AC32。
- **前置**：S1–S8。

## 依赖与开放问题

### 依赖（其他工作包）

| 工作包 | 依赖内容 | 阻塞程度 |
|---|---|---|
| WP01 配置真源 | `planning` 对象需要 `SettingsInput`/`Settings`/`known_keys`/`strict` 的注册机制；若 WP01 先落地统一键表与 `$schema` 生成，S1 改读其注册 API，不手改 4 处；分层/别名/`$schema` 元数据归 WP01。 | 中：S1 可独立完成，合入时需一次对齐（键表重复声明会冲突）。 |
| WP02 CLI/profiles | `--plan`/`--planning`/`--plans-dir` 与 profile 覆盖、`kiana config get planning.planMode` 的读取路径。 | 中：S2 的解析位置与 WP02 的 CLI 重构会碰同一文件，必须先合一方。 |
| WP03 配置诊断热加载 | `planning.*` 的 warning 进入启动诊断与 `ConfigChange` 热重载；热重载后 plan 策略（readOnlyShell、plansDirectory）生效；`planning.managed_locked`/`invalid_value` 的展示归 WP03。 | 中：WP09 返回 `Vec<SettingsDiagnostic>`，WP03 负责汇聚/展示。 |
| WP04 权限规则 | read-only 门控、`workspace_roots` 的公开读取、`pre_plan_mode` 的恢复语义；计划模式是否允许 `web_fetch/web_search`（见 Q10）。 | 高：AC13/AC25 依赖规则引擎的 action 分类；WP04 未定时按现有 `policy.rs` 行为实现，落地后对齐。 |
| WP05 shell | `ShellAnalysis` 的公开面（`analyze/is_simple/has_dynamic_expansion/virtual_operations`）与只读分类器的接线点；bash 请求的 action 标注可能需要 WP05 提供“只读命令”标记（见 Q10）。 | 高：AC14 直接建立在 `shell.rs` 之上。 |
| WP13 headless/SDK | `ask_user` 默认实现的无 UI 行为、`/todos` 的 headless 文本、`--print` 下的 `--plan` 行为（Q9）。 | 中：AC20/AC22/AC27 需要 headless 通道；现有 `kiana-rpc-print` 已够用，WP13 只需确认语义。 |
| WP15 命令与 TUI | `/plan` 的 dispatch 顺序（spec §3.2）、`/todos` 的 panel 注册、计划面板的 above-editor 组件位、键位冲突诊断展示。 | 高：S8 直接改其文件。 |
| WP12 Work/多代理 | `tracking=task_tools` 复用 `task` 工具；计划阶段与 Work 的 acceptance 关系；多代理探索（WP09 明确不做）。 | 低：AC29(d) 允许 `task_tools_unavailable` 的稳定降级。 |
| WP14 会话检查点 | `approval.clearContextOnAccept` 的实际清空语义（v1 no-op）；AskUserQuestion 答案与 checkpoint 的兼容。 | 低：字段先接受，语义后补。 |
| WP06 hooks | 计划模式进入/退出、计划更新是否需要触发 hook 事件（如 `PlanModeChanged`）。 | 低：WP09 只在状态变更点留出可观察事件（EntryAppended 已足够）。 |
| WP08 沙箱 | `readOnlyShell` 放行的命令在沙箱内是否仍受限；计划文件写入目录是否在 writable roots。 | 低：沙箱默认关闭时全部 AC 可验收；组合留 WP20。 |
| WP16 工具与 web | 计划模式对 `web_fetch/web_search` 的放行策略（Q10）；MCP 写工具的分类。 | 中：AC13 的 MCP 写工具负例需要 WP16 的工具清单。 |
| WP20 集成 | 全量门禁、daemon 多会话、桌面/控制面交叉；e2e 与 flake 处理。 | 中。 |
| WP21 控制面协议 | `TurnPlanUpdatedNotification` 形状参考；`blocked` 状态的三态降级（Q4）。 | 低：WP09 只保证状态可读。 |
| WP22/WP23 桌面 | 计划面板的桌面渲染消费 `kiana.plan.state`。 | 低。 |

### 开放问题（需用户决策）

1. **Q1 模型能否直接写计划文件**：Claude/Codex 都允许模型通过 `write`/`apply_patch` 写 plan 文件；Kiana v1 由 host 在批准后原子写（模型只通过 `update_plan` 改 steps）。若开放给模型，需要在 WP04 增加“计划文件路径例外”，等于在只读模式上开一个写洞。建议保持 host-only（本文做法），并在 `/plan edit` 里给用户手动编辑通道。
2. **Q2 `approval.clearContextOnAccept` 是否 v1 实现**：字段已接受但 no-op；真正的“清空上下文”依赖 WP14 检查点与压缩策略，且与用户预期强相关。建议 v1 不实现、文档标注 no-op；若必须先有行为，则改为“接受后插入一条摘要消息”而不是真清空。
3. **Q3 默认跟踪工具选 `update_plan` 还是 `TodoWrite`**：Anthropic 官方客户端对 `TodoWrite` 更熟（提示词与训练分布），Codex 客户端只认 `update_plan`。Kiana 统一默认 `update_plan`、`TodoWrite` 作兼容别名；是否要按 provider 自动切换（Anthropic OAuth → TodoWrite，其余 → update_plan）？建议不切（同一会话两套语义会让历史混乱）。
4. **Q4 `blocked` 状态是否进控制面/兼容协议**：Kiana 内部四态；codex 的 `TurnPlanStepStatus` 只有三态（`pending|in_progress|completed`）。WP21 通知需要降级映射（`blocked → pending` 还是 `in_progress`？）。建议映射为 `pending` + 附加 `kianaBlocked: true` 扩展字段。
5. **Q5 AskUserQuestion 选项上限 4 vs 3**：Claude 是 2–4，codex 是 2–3。Kiana 统一 2–4；若需要严格兼容 codex 客户端，可按 provider 下发不同 schema（成本是两套校验）。建议统一 4，文档注明与 codex 的差异。
6. **Q6 `plansDirectory` 的合法根**：Claude 要求配置目录在项目根内，否则回退 config home。Kiana 默认目录在 `<agentDir>/plans`（通常不在 workspace 内），若仍按“必须在 workspace 内”校验，用户显式设到 agent 目录也会被拒。建议合法根 = `workspace roots ∪ {agentDir}`（默认值天然合法）；若坚持只允许 workspace，则默认值必须改成 `<workspace>/.kiana/plans`（会污染仓库）。本文暂按“workspace ∪ agentDir”，AC03 的越界用例据此判定。
7. **Q7 Shift+Tab 从 plan 档退出是否需要先审批**：本文 AC25 定义为直接退出（等价 `/plan off`），未批准计划保留可查；strict 档下 `/plan off` 被拒绝，但 shift+tab 是否也应被拦？建议：approval/advisory 直接退出；strict 下 shift+tab 退出同样返回 `Plan mode is strict; approve or keep planning`（与 `/plan off` 一致），需要确认是否接受“strict 下无法用键盘离开计划模式”。
8. **Q8 `readOnlyShell` 默认不放行 `cargo check/test`**：它们会跑 build script 并写 `target/`，与“只读”承诺冲突；但计划阶段做代码调研时 `cargo metadata`/`cargo tree` 往往够用。是否接受默认拒绝、需要用户显式 allow？建议接受（本文做法），文档给出示例 `"readOnlyShell": {"allow": ["cargo check", "cargo test --no-run"]}`。
9. **Q9 `--plan` 在 headless/print 模式的行为**：print 模式没有 UI，`ExitPlanMode` 在 approval 档必然失败（AC16）。是否让 print 模式自动降级为 advisory（可自动退出）？建议：`--plan` + print/`--print` ⇒ 强制 advisory 并打一条 warning；交互式才用 settings 档。需与 WP13 对齐。
10. **Q10 计划模式是否放行 `web_fetch/web_search`**：今天 `ReadOnly` 只允许 `Read` action，web 工具会被拒；但“查文档再规划”是计划模式的核心场景。需要 WP04/WP16 决定 action 分类（把只读网络请求归为 `Read` 还是新 `NetworkRead`）。建议给 `web_fetch/web_search` 单独归类为只读（受 workspace/网络策略约束），否则计划模式体验明显劣于竞品。
11. **Q11 AskUserQuestion 的超时是否与审批共用 `approval.ttlSeconds`**：问题可能需要用户思考很久（默认 600s 可能太短）。建议独立 `planning.askUser.ttlSeconds`（默认 1800s），或允许 `0 = 永不超时`（但有挂起风险）；本文 v1 共用 600s，等产品反馈再拆。
