import io, re, sys
p = "/tmp/kplan/plan/WP12-work-multiagent.md"
s = io.open(p, encoding="utf-8").read()
reps = []
def rep(old, new):
    reps.append((old, new))

# 通用约定：nextest 过滤语法
rep("- 测试筛选：`cargo nextest run -p <crate> -E 'test(<name>)'` 或 `-E 'binary(<file_stem>)'`；「零失败」= 进程退出码 0 且输出含 `0 failed`。",
    "- 测试筛选：`cargo nextest run -p <crate> -E 'test(<name>)'` 或 `-E 'binary(<file_stem>)'`；多个名字用 `|` 连接（`-E 'test(a) | test(b)'`），nextest 不支持 `a / b` 写法；「零失败」= 进程退出码 0 且输出含 `0 failed`。")

# AC01
rep("""- 场景：Given 无任何工具相关 CLI/settings；When 构建新会话；Then `DEFAULT_TOOL_NAMES` 含 `"task"`（长度 8），`get_callable_tools()` 含 `task`，`task` 的工具定义存在且 `default_active == Some(false)`（语义不变，由默认 active 名单激活）。
- 验证：`cargo nextest run -p kiana-config -E 'test(default_tools_include_task)'`；`cargo nextest run -p kiana-session -E 'test(default_session_activates_task)'`
- 通过：两个用例各 `1 passed`；断言 `active_tools()` 集合包含 `task`、不包含 `task_send`（族展开前）或包含全族（S7 后按 AC25 断言全族）。""",
    """- 场景：Given 无任何工具相关 CLI/settings；When 构建新会话；Then `DEFAULT_TOOL_NAMES` 含 `"task"`（长度 8），`get_callable_tools()` 含 `task`，`task` 的工具定义存在且 `default_active == Some(false)`（语义不变，由默认 active 名单激活），且 `task` 的 `description` 与 `prompt_snippet` 不再宣称 "(opt-in)"。
- 验证：`cargo nextest run -p kiana-config -E 'test(default_tools_include_task)'`；`cargo nextest run -p kiana-session -E 'test(default_session_activates_task)'`
- 通过：两个用例各 `1 passed`；断言 `active_tools()` 含 `task`；断言 `task` 定义的描述文本不含子串 `opt-in`。控制工具族的激活由 AC25 单独断言，本 AC 不依赖 S7 是否已落地。""")

# AC02 验证
rep("`cargo nextest run -p kiana-session -E 'test(task_opt_out_exclude / task_opt_out_settings / task_opt_out_explicit_tools)'`（一个测试文件内 3 个用例）",
    "`cargo nextest run -p kiana-session -E 'test(task_opt_out)'`（新文件 `crates/kiana-session/tests/task_default_activation.rs` 内 3 个用例）")

# AC04
rep("""- 场景：Given continuity 关闭（settings 无 continuity 键）且 `task` 激活；When 启动（TUI 与 `-p` headless 各一次）；Then 产生一条 warning 诊断 `work.task_background_unavailable`，文案说明「子代理将以前台运行，无法并行；启用 continuity 以使用后台任务」；Given continuity 开启，Then 无该诊断。
- 验证：`cargo nextest run -p kiana-session -E 'test(task_background_unavailable_diagnostic / no_diagnostic_when_continuity_on)'`；手工：`cargo run -p kiana-coding-agent -- -p "hi" 2>&1 | grep work.task_background_unavailable`
- 通过：关闭时诊断恰好 1 条且 code 正确；开启时 0 条；TUI 状态区显示一次且可滚动查看，不阻塞输入。""",
    """- 场景：Given `AgentSessionConfig.continuity = None`（或 `KIANA_CONTINUITY` 与 `KIANA_CONTINUITY_BACKGROUND` 均未开启）且 `task` 激活；When 构建会话（TUI 与 `-p` headless 各一次）；Then 产生一条 warning 诊断 `work.task_background_unavailable`，文案说明「子代理将以前台运行，无法并行；启用 continuity 以使用后台任务」；Given `continuity = Some(ContinuityOptions::new(tmp))`（`background = true`），Then 无该诊断。
- 验证：`cargo nextest run -p kiana-session -E 'test(task_background_unavailable)'`（两个用例）；手工：`KIANA_CONTINUITY=0 KIANA_CONTINUITY_BACKGROUND=0 cargo run -p kiana-coding-agent -- -p "hi" 2>&1 | grep -m1 work.task_background_unavailable`（只看启动日志，grep 命中即退出）
- 通过：关闭时诊断恰好 1 条且 code 正确；开启时 0 条；TUI 状态区显示一次且可滚动查看，不阻塞输入（`TestBackend` 快照断言进入状态区）。""")

# AC05 验证/通过
rep("""- 验证：`cargo nextest run -p kiana-session -E 'test(resume_legacy_default_tools_gains_task / resume_modified_tools_kept)'`
- 通过：两个 fixture（`tests/fixtures/legacy_session/`）分别断言集合相等；第二次启动同一会话不重复追加名单变更条目（幂等，`cargo nextest ... -E 'test(resume_default_tools_idempotent)'`）。""",
    """- 验证：`cargo nextest run -p kiana-session -E 'test(resume_legacy_default_tools) | test(resume_modified_tools)'`
- 通过：两个新 fixture（`crates/kiana-session/tests/fixtures/legacy_session/{legacy_tools.jsonl,tools_modified.jsonl}`；仓库当前没有 `tests/fixtures/`，由本切片新增）分别断言恢复后的 active 集合相等；第二次启动同一会话不重复追加名单变更条目（幂等，`cargo nextest run -p kiana-session -E 'test(resume_default_tools_idempotent)'`）。""")

# AC06
rep("`task(agent=\"reviewer\")` 可解析", "`task(subagent_type=\"reviewer\")` 可解析")
rep("`cargo nextest run -p kiana-coding-agent -E 'test(cli_agents_inline_json / cli_agents_at_file / cli_agents_invalid_json / cli_agents_missing_file)'`",
    "`cargo nextest run -p kiana-coding-agent -E 'test(cli_agents_)'`（新用例放进既有 `crates/kiana-coding-agent/tests/args.rs`）")

# AC07
rep("`cargo nextest run -p kiana-session -E 'test(flag_overrides_user_agent / catalog_survives_session_rebuild)'`",
    "`cargo nextest run -p kiana-session -E 'test(flag_overrides_user_agent) | test(catalog_survives_session_rebuild)'`")

# AC09
rep("（`task(agent=\"local\")` 返回 unknown agent，并列出可用项）", "（`task(subagent_type=\"local\")` 返回 unknown subagent，并列出可用项）")
rep("`cargo nextest run -p kiana-session -E 'test(project_agents_require_trust / project_agents_visible_when_trusted / untrusted_agent_listed_as_not_loaded)'`",
    "`cargo nextest run -p kiana-session -E 'test(project_agents_) | test(untrusted_agent_listed_as_not_loaded)'`")
rep("- 通过：未信任时 spawn 错误含 `progress` 与可用列表但**不含** `local`；`/agents` 快照含 `未加载` 与原因；信任后 `agent_names()` 含 `local`。",
    "- 通过：未信任时 spawn 错误文案形如 `unknown subagent `local`; available: ...`，可用列表**不含** `local`；`/agents` 快照含 `未加载` 与原因；信任后 `agent_names()` 含 `local`。")

# AC10 路径与通过
rep("Given 会话启动后修改了 `~/.kiana/agents/reviewer.md`", "Given 会话启动后修改了 `<get_agent_dir()>/agents/reviewer.md`（默认 `~/.kiana/agent/agents/reviewer.md`）")
rep("`cargo nextest run -p kiana-session -E 'test(catalog_snapshot_no_reload / catalog_refresh_after_edit / catalog_refresh_survives_missing_dir)'`",
    "`cargo nextest run -p kiana-session -E 'test(catalog_snapshot_no_reload) | test(catalog_refresh_after_edit) | test(catalog_refresh_survives_missing_dir)'`")
rep("通过：3 用例断言「同一会话两次 spawn 的 system prompt 字节」相等/不等；`load_subagent_definition` 不再每次新建 loader（可用 `AgentDefinitionLoader` 构造计数探针断言只构造 1 次）。",
    "通过：3 用例断言「同一会话两次 spawn 的 system prompt 字节」相等/不等——这即「不每次新建 loader」的可观察判据；不为构造计数引入测试专用全局状态。")

# AC11
rep("`cargo nextest run -p kiana-session -E 'test(work_approval_transport_tui / work_approval_transport_headless / work_approval_transport_rpc)'`",
    "`cargo nextest run -p kiana-session -E 'test(work_approval_transport_)'`")

# AC12
rep("`cargo nextest run -p kiana-session -E 'test(approve_work_resumes_run)'`", "`cargo nextest run -p kiana-session -E 'test(approve_work_resumes_run)'`")
rep("`work.result.terminal == \"completed\"`", "`matches!(outcome.result.terminal, WorkTerminal::Success { .. })`")

# AC13
rep("`cargo nextest run -p kiana-session -E 'test(deny_work_fails_run_no_execution)'`", "`cargo nextest run -p kiana-session -E 'test(deny_work_fails_run_no_execution)'`")

# AC15
rep("`cargo nextest run -p kiana-interactive -E 'test(multiple_approvals_fifo / approval_focus_after_resolve)'`",
    "`cargo nextest run -p kiana-interactive -E 'test(multiple_approvals_fifo) | test(approval_focus_after_resolve)'`")

# AC16
rep("通过：断言 `card.focused == Reject`（或选中键位）且 Enter 路径调用 `deny_work`；快照 `work_approval_dangerous`。",
    "通过：断言 `card.focused_suggestion().map(|s| &s.kind) == Some(&ApprovalSuggestionKind::Reject)`，且 Enter 路径调用 `deny_work`；快照 `work_approval_dangerous`。")

# AC17
rep("（Created→Started→…→Completed）", "（`Created` → `Started{profile}` → `AcceptanceEvaluated{status}` → `Terminal{status}`）")
rep("`cargo nextest run -p kiana-session -E 'test(work_event_sink_sequence / work_event_not_persisted)'`",
    "`cargo nextest run -p kiana-session -E 'test(work_event_sink_sequence) | test(work_event_not_persisted)'`")

# AC18
rep("`cargo nextest run -p kiana-rpc-print -E 'test(work_event_wire_line / work_event_wire_stable)'`",
    "`cargo nextest run -p kiana-rpc-print -E 'test(work_event_wire_)'`（放进既有 `crates/kiana-rpc-print/tests/json_event_parity.rs`）")
rep("通过：golden 文件逐字节 diff 为空；`assert_eq!(a, a)` 100 次。",
    "通过：golden 文件逐字节 diff 为空；循环 100 次 `serialize_event_line` 的输出收集进 `Vec<String>`，断言 `iter().all(|line| line == golden)`。")

# AC19
rep("`cargo nextest run -p kiana-session -E 'test(sink_after_session_drop_no_panic / sink_closed_channel_is_noop)'`",
    "`cargo nextest run -p kiana-session -E 'test(sink_after_session_drop_no_panic) | test(sink_closed_channel_is_noop)'`")
rep("事件被静默丢弃（或计入 drop 计数）", "事件被静默丢弃（接收端已关闭时 `emit` 直接返回 `()`）")

# AC20
rep("`cargo nextest run -p kiana-session -E 'test(task_send_steer / task_send_follow_up / task_send_default_mode)'`",
    "`cargo nextest run -p kiana-session -E 'test(task_send_steer) | test(task_send_follow_up) | test(task_send_default_mode)'`")

# AC21
rep("`cargo nextest run -p kiana-session -E 'test(task_send_unknown_id / task_send_empty_message / task_send_cancelled / task_send_double_follow_up)'`",
    "`cargo nextest run -p kiana-session -E 'test(task_send_unknown_id) | test(task_send_empty_message) | test(task_send_cancelled) | test(task_send_double_follow_up)'`")

# AC22
rep("`cargo nextest run -p kiana-session -E 'test(task_wait_success / task_wait_timeout / task_wait_not_found / task_wait_bounds)'`",
    "`cargo nextest run -p kiana-session -E 'test(task_wait_)'`")

# AC23
rep("""- 场景：Given 后台子代理（协作式取消 token）运行中；When `task_interrupt(task_id)`；Then 任务在 2s 内进入 cancelled，Work 终态 cancelled，返回 `{task_id, cancelled:true}`；Given 该子代理有一条 Pending 审批；When interrupt 后再查询；Then `pending_approvals(false)` 不含它（状态为 denied/abandoned，reason 指明 run cancelled），随后 `resume_work` 不再因 pending approval 被拒；Given 未知 id，Then `No task found with ID`；Given 已结束任务，Then 幂等返回 `{cancelled:false, already_terminal:true}`。
- 验证：`cargo nextest run -p kiana-session -E 'test(task_interrupt_cancels / task_interrupt_clears_pending_approval / task_interrupt_unknown / task_interrupt_idempotent)'`
- 通过：4 用例全过；`pending_approvals(false).is_empty()`；`resume_work` 错误不再是 `pending approval`（若仍拒绝，必须是 store/resumable 类原因）。""",
    """- 场景：Given 后台子代理（协作式取消 token）运行中；When `task_interrupt(task_id)`；Then 任务在 2s 内进入 cancelled，Work 终态 `WorkTerminal::Cancelled`，返回 `{task_id, cancelled:true}`；Given 该子代理有一条 Pending 审批；When interrupt 后再查询；Then `pending_approvals(false)` 不含它，记录状态为 `ApprovalStatus::Denied`（不新增 `Abandoned` 变体，旧账本/旧二进制仍可解析），`ApprovalDecisionKind::Denied` 的 reason 指明 `run cancelled`；随后 `resume_work` 不再因审批被拒；Given 未知 id，Then `No task found with ID`；Given 已结束任务，Then 幂等返回 `{cancelled:false, already_terminal:true}`。
- 验证：`cargo nextest run -p kiana-session -E 'test(task_interrupt_)'`
- 通过：4 用例全过；`pending_approvals(false).is_empty()`；`resume_work` 错误不再含 `awaiting approval`（若仍拒绝，必须是 store/resumable/stages 类原因）。""")

# AC24
rep("`cargo nextest run -p kiana-session -E 'test(task_resume_refusals / task_resume_success)'`",
    "`cargo nextest run -p kiana-session -E 'test(task_resume_)'`")

# AC25
rep("`cargo nextest run -p kiana-session -E 'test(control_tool_family_activation / control_tool_family_disabled)'`",
    "`cargo nextest run -p kiana-session -E 'test(control_tool_family_)'`")

# AC26
rep("`effort: max`/`tokens` 按 `AgentEffort` 既有变体映射（Tokens 映射为 token budget，不设 thinking level）",
    "`effort: xhigh`/`max`/`tokens`（正整数）按 `AgentEffort` 既有变体（`Low`/`Medium`/`High`/`XHigh`/`Max`/`Tokens(u32)`）映射：`Tokens` 映射为 token budget，不设 thinking level")
rep("`cargo nextest run -p kiana-session -E 'test(agent_effort_mapping / agent_effort_invalid / agent_model_override)'`",
    "`cargo nextest run -p kiana-session -E 'test(agent_effort_mapping) | test(agent_effort_invalid) | test(agent_model_override)'`")

# AC27
rep("`cargo nextest run -p kiana-session -E 'test(agent_mcp_reference_filter / agent_mcp_unknown_server / agent_mcp_inline_rejected)'`",
    "`cargo nextest run -p kiana-session -E 'test(agent_mcp_)'`")

# AC28
rep("`cargo nextest run -p kiana-session -E 'test(agent_hooks_wired / agent_skills_bodies / agent_omit_claude_md / agent_unknown_field_still_error)'`",
    "`cargo nextest run -p kiana-session -E 'test(agent_hooks_wired) | test(agent_skills_bodies) | test(agent_omit_claude_md) | test(agent_unknown_field_still_error)'`")

# AC29
rep("""- 场景：Given `<agent_dir>/agent-memory/reviewer/MEMORY.md` 存在；When spawn `reviewer`；Then 子代理 system prompt 含该文件内容（按行/字节上限截断），并在 Work 的 profile hash 或 metadata 中记录 memory 路径；Given 文件不存在，Then 无错误、无 memory 段；Given 定义 `memory: none`，Then 不加载。
- 验证：`cargo nextest run -p kiana-session -E 'test(agent_memory_prompt / agent_memory_missing_ok / agent_memory_disabled)'`
- 通过：prompt 断言含独特行；缺失用例 0 错误；`kiana-memory::MemoryScope` 枚举未新增变体（编译期断言/match 穷尽）。""",
    """- 场景：Given `memory: user` 且 `<get_agent_dir()>/agent-memory/reviewer/MEMORY.md` 存在（默认 `~/.kiana/agent/agent-memory/reviewer/MEMORY.md`）；When spawn `reviewer`；Then 子代理 system prompt 含该文件内容（按行/字节上限截断），并在 Work 的 profile hash 或 metadata 中记录 memory 路径；Given `memory: project`，Then 读 `<cwd>/.kiana/agent-memory/reviewer/MEMORY.md`；Given `memory: local`，Then 读 `<cwd>/.kiana/agent-memory-local/reviewer/MEMORY.md`；Given 文件不存在，Then 无错误、无 memory 段；Given 未提供 `memory` 字段（`AgentDefinition.memory == None`），Then 不加载。
- 验证：`cargo nextest run -p kiana-session -E 'test(agent_memory_)'`
- 通过：prompt 断言含独特行；缺失用例 0 错误；`kiana-memory::MemoryScope` 枚举未新增变体（编译期断言/match 穷尽），`AgentMemoryScope` 仍为 User/Project/Local 三档。""")

# AC30
rep("When `task(agent=..)` 不带 `background` 参数", "When `task(subagent_type=..)` 不带 `run_in_background` 参数")
rep("Given 调用方显式 `background=false`", "Given 调用方显式 `run_in_background=false`")
rep("Then 工具返回明确错误「background execution requires continuity」，不回退前台且不静默。",
    "Then 工具返回明确错误 `background work requires continuity.background`（既有文案），不回退前台且不静默。")
rep("`cargo nextest run -p kiana-session -E 'test(agent_background_default / agent_background_override / agent_background_requires_continuity)'`",
    "`cargo nextest run -p kiana-session -E 'test(agent_background_)'`")

# AC31
rep("`cargo nextest run -p kiana-interactive -E 'test(agents_dialog_rows / agents_dialog_untrusted_row)'`",
    "`cargo nextest run -p kiana-interactive -E 'test(agents_dialog_)'`")
rep("`cargo nextest run -p kiana-session -E 'test(agents_headless_text / agents_unknown_subcommand)'`",
    "`cargo nextest run -p kiana-session -E 'test(agents_headless_text) | test(agents_unknown_subcommand)'`")

# AC32
rep("`cargo nextest run -p kiana-session -E 'test(startup_recovery_pending_approval / legacy_settings_no_change)'`",
    "`cargo nextest run -p kiana-session -E 'test(startup_recovery_pending_approval) | test(legacy_settings_no_change)'`")
rep("（c）审批挂起时 kill 进程", "（c）审批挂起时 `kill -9` 进程")

missing = []
for i, (old, new) in enumerate(reps):
    c = s.count(old)
    if c != 1:
        missing.append((i, c, old[:90]))
        continue
    s = s.replace(old, new)
if missing:
    print("FAILED")
    for m in missing:
        print(m)
    sys.exit(1)
io.open(p, "w", encoding="utf-8").write(s)
print("part2 OK", len(reps))
