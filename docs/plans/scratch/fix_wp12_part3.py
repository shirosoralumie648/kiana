import io, sys
p = "/tmp/kplan/plan/WP12-work-multiagent.md"
s = io.open(p, encoding="utf-8").read()
reps = []
def rep(old, new):
    reps.append((old, new))

# --- 插入 AC33 ---
rep("""- 通过：恢复用例断言 Work 终态与 `pending_approvals(false).is_empty()`；手工步骤截图/输出附任务记录；旧二进制读取无解析错误。

### 完成定义（DoD）""",
    """- 通过：恢复用例断言 Work 终态与 `pending_approvals(false).is_empty()`；手工步骤截图/输出附任务记录（kill 命令：`kill -9 $(pgrep -f kiana-coding-agent)`）；旧二进制读取无解析错误。

#### WP12-AC33 子代理工具池不含控制面工具族（防越级）

- 场景：Given `task` 与控制面工具族（`task_send`/`task_wait`/`task_interrupt`/`task_resume`）在 active 名单；When 子代理构建 `get_callable_tools()`；Then 整个族都不在其中（`is_delegation_tool_name` 覆盖全族，不再只匹配 `TASK_TOOL_NAME`）；Given 子代理尝试调用 `task_send`，Then 返回 unknown tool，且父会话 control registry 与任务记录无任何变更（无 steer/follow_up 入队）。
- 验证：`cargo nextest run -p kiana-session -E 'test(subagent_tool_pool_excludes_task_family) | test(subagent_cannot_send_to_parent)'`
- 通过：两个用例；第一个对 5 个名字（`task` + 4 控制工具）断言 `is_delegation_tool_name(name) == true` 且均不在子代理工具池；第二个断言错误为 unknown tool，且调用前后 `control_registry` 句柄数与任务记录不变。

### 完成定义（DoD）""")

# --- DoD ---
rep("- 上述 32 条 AC 全部通过", "- 上述 33 条 AC 全部通过")
rep("全部 `*.snap` 已提交，无遗留 `*.snap.new`。",
    "全部 `*.snap` 已提交；`find crates -name '*.snap.new' | wc -l` 输出 `0`（有待审快照即失败）。")
rep("`cargo clippy --all-targets` 无新增 warning（改动前先落 `/tmp/clippy-before.txt`，用 `diff` 断言新增行 0）；`cargo fmt --check` 通过且**未**运行 `cargo fmt` 改文件。",
    "`cargo clippy -p kiana-config -p kiana-session -p kiana-interactive -p kiana-rpc-print -p kiana-coding-agent -p kiana-tools --all-targets` 无新增 warning（改动前先落 `/tmp/clippy-before.txt`，用 `diff` 断言新增行 0）；`cargo fmt --check -p <crate>` 对改动 crate 全部通过，且**未**运行 `cargo fmt` 改文件。")
rep("新增依赖仅限已 pin 的 workspace 条目（预计 0 新增；若需 `tokio::sync::watch` 已有 tokio）；不得升级任何版本。",
    "新增依赖仅限已 pin 的 workspace 条目（预计 1 个：`insta` dev-dependency 加入 `kiana-interactive`，workspace 已 pin `=1.43.2`；`tokio::sync::watch` 由既有 tokio 提供，不算新增）；不得升级任何版本。")
rep("`docs/START_HERE.md` 索引一行；`docs/GLOSSARY.md` 增 `SubagentControlHandle`/`WorkEvent`。",
    "`docs/START_HERE.md` 索引一行；`docs/GLOSSARY.md` 增 `SubagentControlHandle`/`WorkEvent`；`docs/agents.md` 明确「子代理工具池过滤整族控制工具」（AC33）。")

# --- 切片顺序说明 ---
rep("每个切片 ≤2 人日，按 S1→S10 顺序；S3 可与 S1/S2 并行（互不依赖），S7/S8 必须在 S6 之后（共用 control registry），S9 依赖 WP06 的 hook 契约。",
    "每个切片 ≤2 人日，按 S1→S10 顺序；S3 依赖 S1（都与 `session_init.rs` restore 段相关），不可并行；S2 可与 S1 并行（除消费目录 API 外无共享文件），S7/S8 必须在 S6 之后（共用 control registry），S9 依赖 WP06 的 hook 契约。")
rep("切片验收口径：每片结束时本片覆盖的 AC 必须能单独跑通；跨片 AC（AC32）在最后一片复跑一次全量。S3 与 S1/S2 无共享文件，可并行；S7/S8 与 S5 无共享文件，可并行。",
    "切片验收口径：每片结束时本片覆盖的 AC 必须能单独跑通；跨片 AC（AC32、AC33）在最后一片复跑一次全量。S2 与 S1 除目录 API 外无共享文件，可并行；S3 必须晚于 S1；S7/S8 与 S5 无共享文件，可并行。")

# --- S1 ---
rep("`ClaudeCode/src/utils/sessionRestore.ts:249-280`（判定顺序）", "`ClaudeCode/src/utils/sessionRestore.ts:200-242`（`restoreAgentFromSession` 的判定顺序）")
rep("`agent_session/subagent.rs:213-232`、`session_init.rs`（restore 段）", "`agent_session/subagent.rs:213-232`、`session_init.rs:671-721`（restore 段）")

# --- S3 ---
rep("`crates/kiana-config/src/settings/tools.rs:32`；`crates/kiana-session/src/agent_session/session_init.rs:159-166`（族展开）、`:690-720`（restore）；`crates/kiana-coding-agent/src/app.rs:467-478`/`:2579`（诊断） | AC01, AC02, AC03, AC04, AC05 | 无 |",
    "`crates/kiana-config/src/settings/tools.rs:32`；`crates/kiana-session/src/agent_session/session_init.rs:157-166`（默认 active 名单计算）、`:671-721`（restore）；`crates/kiana-session/src/subagent/task_tool.rs:163`（删 \"(opt-in)\" 文案）；`crates/kiana-coding-agent/src/app.rs:467-478`/`:2579`（诊断合并点） | AC01, AC02, AC03, AC04, AC05 | S1（同改 `session_init.rs`，须串行） |")

# --- S4 ---
rep("`approval_broker.rs:448-565`（新增 abandon）", "`approval_broker.rs:452-565`（新增 abandon）")

# --- S5 insta ---
rep("新增 `crates/kiana-interactive/tests/work_approval_card.rs` | AC12, AC13, AC15, AC16 | S4 |",
    "新增 `crates/kiana-interactive/tests/work_approval_card.rs`（需在 `crates/kiana-interactive/Cargo.toml` 增 `insta` dev-dependency，workspace 已 pin） | AC12, AC13, AC15, AC16 | S4 |")

# --- S6 ---
rep("`subagent/task_tool.rs`、`agent_session/subagent.rs:259-298`；`crates/kiana-rpc-print/src/json_event.rs:130-140/270+` | AC17, AC18, AC19 | S3（需要默认任务路径） |",
    "`subagent/task_tool.rs`、`agent_session/subagent.rs:165/253/298`（三个委派入口）；`subagent/work.rs:1300`（`encode_work_event`）；`crates/kiana-rpc-print/src/json_event.rs:135/153/270` | AC17, AC18, AC19 | S3（需要默认任务路径） |")

# --- S7 ---
rep("`multi_agents/{send_input,close_agent}.rs`；`core/src/session/multi_agents.rs` |",
    "`multi_agents/{send_input,close_agent}.rs`；`codex/codex-rs/core/src/agent/registry.rs:29-45`（`AgentRegistry`/`ActiveAgents`）、`agent/{status,control}.rs` |")
rep("`subagent/runner.rs:43-54`（注册句柄）；`agent_session/subagent.rs`（三入口）；`kiana-config/src/settings/tools.rs`（`expand_tool_family`） | AC20, AC21, AC23, AC25 | S6（事件流可观察）, S4（清挂起） |",
    "`subagent/runner.rs:43-54`（注册句柄）；`agent_session/subagent.rs`（三入口）；`kiana-config/src/settings/tools.rs`（`expand_tool_family`）；`subagent/task_tool.rs:403-405`（`is_delegation_tool_name` 扩到全族，AC33） | AC20, AC21, AC23, AC25, AC33 | S6（事件流可观察）, S4（清挂起） |")

# --- S8 ---
rep("`crates/kiana-session/src/background/mod.rs:833`（广播）/`:932-943`；`subagent/control.rs`；",
    "`crates/kiana-session/src/background/mod.rs`（现状没有 subscribe/wait API：`finish_task` :833 与 `task` :932-943 是状态写入/读取点，需新增 `watch` 发送端供 `task_wait`）；`subagent/control.rs`；")

# --- S9 ---
rep("`subagent/runner.rs:222`", "`subagent/runner.rs:210`（`thinking_level` 赋值点）")

# --- S10 ---
rep("`ClaudeCode/src/commands/agents/agents.tsx`、`src/commands/agents/index.ts`；",
    "`ClaudeCode/src/components/agents/{AgentsMenu,AgentsList,AgentDetail}.tsx`；`ClaudeCode/src/commands/agents/agents.tsx:1-11`（薄壳入口，仅注册）；")

missing = []
for i, (old, new) in enumerate(reps):
    c = s.count(old)
    if c != 1:
        missing.append((i, c, old[:100]))
        continue
    s = s.replace(old, new)
if missing:
    print("FAILED")
    for m in missing: print(m)
    sys.exit(1)
io.open(p, "w", encoding="utf-8").write(s)
print("part3 OK", len(reps))
