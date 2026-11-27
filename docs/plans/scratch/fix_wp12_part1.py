import io, sys
p = "/tmp/kplan/plan/WP12-work-multiagent.md"
s = io.open(p, encoding="utf-8").read()
reps = []

def rep(old, new):
    reps.append((old, new))

# --- 现状 line 40 ---
rep("；`tool_registry.rs:237` `had_active_tool_names = active_tool_names.is_some()`，`:240-274` 分支只在 `!had_active_tool_names` 时用 `is_activated_on_registration` 追加",
    "；`tool_registry.rs:237` `had_active_tool_names = active_tool_names.is_some()`，`:237-274` 分支只在 `!had_active_tool_names` 时用 `is_activated_on_registration` 追加")

# --- 现状 line 44 ---
rep("`restore_tools_from_transcript`（实现约 `:690-720`）",
    "`restore_tools_from_transcript`（实现 `:671-721`，函数一直到文件末尾）")

# --- 现状 line 46 ---
rep("`crates/kiana-session/src/subagent/work.rs:94-107` `WorkApproval { Interactive, Headless, … }`",
    "`crates/kiana-session/src/subagent/work.rs:94-103` `WorkApproval { Headless（`#[default]`）, Interactive }`（只有这两个变体）")

# --- 现状 line 48 ---
rep("`crates/kiana-session/src/approval_broker.rs:448-565` `request(input, signal: Option<CancellationToken>)`",
    "`crates/kiana-session/src/approval_broker.rs:452-565` `request(input, signal: Option<CancellationToken>)`")

# --- 现状 line 54 ---
rep("| Sink 注入现状 | 全仓 `event_sink` 只在 `crates/kiana-session/src/subagent/*` 的测试里被设置 | 生产路径零投影，审计报告「WorkEventSink 对外 🟡」成立 |",
    "| Sink 注入现状 | `WorkOptions.event_sink` 在生产代码里只被透传（`agent_session/work_stages.rs:623/636/757`、`work_lifecycle.rs:318/325`）；全仓唯一设置点是 `crates/kiana-session/tests/subagent_work.rs:156` | 生产入口从未注入 sink → 生产路径零投影，审计报告「WorkEventSink 对外 🟡」成立 |")

# --- 现状 line 55 + 新增过滤 row ---
rep("`:259-282` `spawn_subagent_with_work`、`:298+` `spawn_subagent_with_work_in_background`（要求 background manager + durable store，拒绝外来 store，`:283` 注释：取消是协作式，靠 `cancel_background_task`） | 三个入口都要挂 sink 与 control handle；后台入口已具备 Work 身份 |",
    "`:253-282` `spawn_subagent_with_work`、`:298+` `spawn_subagent_with_work_in_background`（要求 background manager + durable store，拒绝外来 store，`:283` 注释：取消是协作式，靠 `cancel_background_task`） | 三个入口都要挂 sink 与 control handle；后台入口已具备 Work 身份 |\n| 子代理工具池过滤 | `crates/kiana-session/src/agent_session/subagent.rs:33-39`：构造父上下文时用 `task_tool::is_delegation_tool_name` 过滤可调用工具；`crates/kiana-session/src/subagent/task_tool.rs:403-405` 该函数当前只匹配 `TASK_TOOL_NAME` | 「子代理不能再调 `task`」目前只靠这一个过滤器；新增 `task_send`/`task_wait`/`task_interrupt`/`task_resume` 后必须把四个名字一并纳入，否则子代理会继承控制工具去操作父会话或兄弟任务（AC33） |")

# --- 现状 line 57 ---
rep("`:203` `recover_work`、`:407` `reconcile_background_work`",
    "`:203` `recover_work`、`:421` `reconcile_background_work`")

# --- 现状 line 59 ---
rep("`:2309+` `WeakAgent`（`:2324` upgrade、`:2330` steer、`:2335` follow_up、`:2377` abort）",
    "`:2313` `WeakAgent`（`:2319` upgrade、`:2324` steer、`:2331` follow_up、`:2377` abort）")

# --- 现状 line 61 ---
rep("`crates/kiana-session/src/subagent/runner.rs:43-54` `SubagentRunOptions`；`:222` 附近 `AgentInitialState { thinking_level: None }`",
    "`crates/kiana-session/src/subagent/runner.rs:43-54` `SubagentRunOptions`；`:210` `AgentInitialState { thinking_level: None }`")

# --- 现状 line 72 ---
rep("`:641` `enqueue_approval`、`:695` `resolve_active`、`:704` `active_approval_mut`",
    "`:641` `enqueue_approval`、`:688` `resolve_active`、`:704` `active_approval_mut`")

# --- 现状 line 73 ---
rep("`:143-182` `execute_headless`、`:184+` `execute_work`",
    "`:143-182` `execute_headless`、`:176+` `execute_work`")

# --- 现状 line 76 ---
rep("| 协议投影 | `crates/kiana-rpc-print/src/json_event.rs:130-140` `event_type_from_value`、`:153+` `to_json_event`（仅 `message_update` 特判，其余 `serde_json::to_value`）、`:270+` `serialize_event_line`（→ `reorder_wire_keys` → `serialize_json_line`） | 新事件若走现有 `to_json_event`，会绕过 `kiana-json` 的稳定数字/转义；`work_event` 必须显式编码 |",
    "| 协议投影 | `crates/kiana-rpc-print/src/json_event.rs:135` `event_type_from_value`、`:153` `to_json_event`（仅 `message_update` 特判，其余 `serde_json::to_value` 克隆）、`:270` `serialize_event_line`（→ `reorder_wire_keys` → `serialize_json_line`，最终由 `kiana_json::js_object::stringify` 产出字节） | 数字/转义已统一走 kiana-json；真正的风险是 `WorkEvent` 的 wire 键序与 `type` 值没有 golden 钉住。`work_event` 分支要显式定义投影并加字节 golden，仍不得直接 `serde_json::to_string` |")

# --- 可抄来源 line 90 ---
rep("`waitForTaskCompletion`（120-144）", "`waitForTaskCompletion`（118-144）")

# --- 可抄来源 line 92 ---
rep("| `ClaudeCode/src/tools/AgentTool/resumeAgent.ts`（`resumeAgent`、`runAsyncAgentLifecycle`） | 无 | 子代理 resume：读 agent metadata/transcript、重建、再跑生命周期 |",
    "| `ClaudeCode/src/tools/AgentTool/resumeAgent.ts:42`（`resumeAgentBackground`；`runAsyncAgentLifecycle` 在 `:232` 调用） | 无 | 子代理 resume：读 agent metadata/transcript、重建、再跑生命周期 |")

# --- 可抄来源 line 94 ---
rep("| `ClaudeCode/src/commands/agents/agents.tsx`、`src/commands/agents/index.ts` | 无 | `/agents` 命令入口：列出 agent（来源、模型、工具、是否可用）、支持查看详情 |",
    "| `ClaudeCode/src/components/agents/AgentsMenu.tsx`、`AgentsList.tsx`、`AgentDetail.tsx`；入口 `src/commands/agents/agents.tsx`（11 行薄壳，转调 `AgentsMenu`）、`src/commands/agents/index.ts` | 无 | `/agents` 列表/详情 UI：来源、模型、工具、可用性、编辑入口 |")

# --- 可抄来源 line 96 ---
rep("| `ClaudeCode/src/utils/sessionRestore.ts:249-280` | 无 | 恢复会话时恢复活动 agent 列表 |",
    "| `ClaudeCode/src/utils/sessionRestore.ts:200-242`（`restoreAgentFromSession`） | 无 | 恢复会话时的活动 agent 恢复，以及「定义已不存在」时退回默认行为的判定 |")

# --- 可抄来源 line 100 ---
rep("| `codex/codex-rs/core/src/session/multi_agents.rs` | Apache-2.0 | 活动子代理注册表：id → handle，状态枚举与清理 | 抄「按 id 注册、完成/取消后保留一段时间可查」的生命周期；Kiana 用 `RefCell<HashMap<..>>`（LocalSet 单线程，OK） | `crates/kiana-session/src/agent_session/control_registry.rs`（新增） |",
    "| `codex/codex-rs/core/src/agent/registry.rs:29-45`（`AgentRegistry { active_agents: Mutex<ActiveAgents>, total_count }`、`ActiveAgents { agent_tree: HashMap<String, AgentMetadata>, thread_paths, used_agent_nicknames }`）、`core/src/agent/status.rs`、`core/src/agent/control.rs` | Apache-2.0 | 活动子代理注册表：agent id → metadata、thread id → agent、昵称去重、总数上限；状态由事件推导；控制面在 `control.rs`。注意 `core/src/session/multi_agents.rs` 只是 usage hint 选择，不是注册表 | 抄「按 id 注册、状态从事件推导、完成/取消后保留一段时间可查」的生命周期；Kiana 用 `RefCell<HashMap<..>>`（LocalSet 单线程，OK） | `crates/kiana-session/src/agent_session/control_registry.rs`（新增） |")

# --- 可抄来源 line 103 ---
rep("| `codex/codex-rs/agent-roles/src/{agent_role_config,loader,discovery}.rs` | Apache-2.0 | agent role 配置全字段（model/effort/tools/skills/memory/hooks 等）与发现顺序 | 抄字段到运行时的映射表（尤其 effort→reasoning 档位、skills 实体注入）；Kiana 的解析层已有，抄映射语义 |",
    "| `codex/codex-rs/agent-roles/src/{agent_role_config,loader,discovery}.rs` | Apache-2.0 | `AgentRoleConfig { description, config_file, nickname_candidates }`；其余全字段来自 `RawAgentRoleFileToml` 的 `#[serde(flatten)] config: ConfigToml`（`deny_unknown_fields`）；`loader.rs` 合并配置层，`discovery.rs` 递归收集 `.toml` 并排序 | 抄「role 文件 = 元数据 + flatten 的完整 config 层」的组织方式与发现顺序；Kiana 已是强类型 `AgentDefinition`，只抄运行时映射语义（effort→thinking 档位、skills 实体注入、memory 路径） |")

# --- 目标 5 ---
rep("5. agent frontmatter 全字段生效：`model`/`effort`/`mcpServers`/`hooks`/`skills`/`memory`/`background`/`tools`/`disallowedTools`/`stages`/`maxTurns`/`omitClaudeMd`/`description`/`prompt`。",
    "5. agent frontmatter 全字段生效：已生效的 `tools`/`disallowedTools`/`stages`/`maxTurns`/`omitClaudeMd`/`permissionMode`/`isolation`/`initialPrompt` 保持并纳入回归；本 WP 补齐执行语义的是 `model`/`effort`/`mcpServers`/`hooks`/`skills`/`memory`/`background`/`description`/`prompt`。")

missing = []
for i, (old, new) in enumerate(reps):
    c = s.count(old)
    if c != 1:
        missing.append((i, c, old[:80]))
        continue
    s = s.replace(old, new)

if missing:
    print("FAILED")
    for m in missing:
        print(m)
    sys.exit(1)
io.open(p, "w", encoding="utf-8").write(s)
print("part1 OK", len(reps))
