# Hooks 与自动化钩子

> 审计范围：`kiana-hooks` crate、会话侧接线（`kiana-session/src/agent_session/hooks.rs`、`tool_policy.rs`）、settings 分层与信任、交互层入口。证据路径相对仓库根 `/home/ctyun/code/kiana`；结论以代码为准，`docs/guide/hooks.md` 仅作线索。状态：✅完整 = 有用户入口且调用链打通；🟡部分 = 链路通了但缺关键子能力；⚪stub = 只有库级脚手架；❌缺失。
>
> 优先级：P0 = 没有就不算可用的编码 agent；P1 = 达到 Claude Code / Codex 现有水平；P2 = 差异化或锦上添花。工作量：S（≤1 天）/ M（2–5 天）/ L（>1 周或跨 crate/协议改动）。

## 现状

Kiana 的 hooks 内核（`kiana-hooks`）成熟度较高：固定 10 个事件的闭集（PreToolUse / PostToolUse / PostToolUseFailure / PermissionDenied / UserPromptSubmit / SessionStart / SessionEnd / Stop / PreCompact / PostCompact，`crates/kiana-hooks/src/event.rs:12-48`），command 与 http 两类 handler，完整的退出码（0/2/其它）与 JSON 输出契约（`decision`、`permissionDecision`、`updatedInput`、`additionalContext`、`continue`、`suppressOutput`、`systemMessage`、`retry`），deny > ask > allow 的决策合并，`local > project > user` 的来源顺序与项目信任门控，command hook 的 env_clear + 白名单 + 独立进程组 + 64KB 截断，HTTP hook 的 SSRF 防护与 URL/header 白名单，256 条会话内审计环形缓冲，以及 `updatedInput` 的顺序链式改写（`crates/kiana-hooks/src/runner.rs:391-474`、`820-855`）。主会话链路是完整的：PreToolUse → 扩展 `tool_call` → 权限 → 执行，PostToolUse 在副作用记录之后运行（`crates/kiana-session/src/agent_session/tool_policy.rs:13-38`、`771-785`），扩展 JS 发起的嵌套工具调用也经过 hook（`crates/kiana-session/src/agent_session/nested_host.rs:308-342`）。

但它的产品化程度明显落后于 Claude Code / Codex：**事件面只有 10 个**（Claude Code 还有 SubagentStart/SubagentStop/Notification/PermissionRequest/UserPromptExpansion/PostToolBatch/Setup/InstructionsLoaded/MessageDisplay/Task*/ConfigChange/CwdChanged/DirectoryAdded/FileChanged/Worktree*/Pre/PostModelSwitch/StopFailure/Elicitation* 等，Codex 另有 PreModelRequest/PostModelRequest/Interrupt）；**handler 只有 command/http**，缺 prompt/agent/mcp_tool，command 的 `args`、`shell`、`statusMessage`、`once`、`asyncRewake`、`onFailure` 与 `if` 参数级过滤全部被静默忽略；**执行模型是串行**且无去重；**配置治理缺位**（无 managed hook 来源、无逐 hook hash 审查、无 `disableAllHooks`、无 `/hooks` 界面、无热重载）。最严重的单点缺口是**子代理工具调用完全绕过 hooks**：`crates/kiana-session/src/subagent/runtime.rs:1258` 直接 `execute.execute(...)`，`crates/kiana-session/src/subagent/nested_scope.rs:100-150` 自行评估权限并在拒绝时不触发 PermissionDenied，意味着项目里配置的 PreToolUse 策略、审计与权限拒绝反馈在子代理内全部失效。

## 功能清单

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 事件 · PreToolUse | 有：deny/ask/allow、updatedInput、additionalContext、exit 2 阻断 | 有 | 🟡部分 | `crates/kiana-hooks/src/event.rs:12-33`；`crates/kiana-session/src/agent_session/hooks.rs:108-174`；绕过点 `subagent/runtime.rs:1258`、`nested_scope.rs:147`、`tool_policy.rs:439-453`（bash RPC）、`tool_policy.rs:241-258`（扩展直连） | P0 | M | 收敛出唯一 ToolInvocation 管道（主会话/子代理/扩展直连/`!`/RPC 共用），管道最前调用 before_tool_call；子代理 Run 继承父 hook runner 与 turn state |
| 事件 · PostToolUse | 有：feedback/additionalContext 影响后续步骤 | 有 | 🟡部分 | `crates/kiana-session/src/agent_session/hooks.rs:193-225`；`tool_policy.rs:771-785`；子代理/直连路径同上 | P1 | M | 随统一管道接入；`tool_response` 改为工具原始返回值而不是再包一层 `{content,details,isError}` |
| 事件 · PostToolUseFailure | 有独立事件 | 事件表未列 | 🟡部分 | `hooks.rs:197-216`（is_error 切换；error 仅拼接 Text 块） | P1 | S | 随管道接入；error 保留图像等非文本块的占位摘要，避免丢信息 |
| 事件 · PermissionDenied | 有：retry 提示、exit 2 反馈 | 未列 | 🟡部分 | `tool_policy.rs:477-500`、`505-523`；`hooks.rs:228-239`；缺口 `nested_scope.rs:100-150` | P1 | S | 嵌套作用域的 Deny 与 NeedsApproval 分支调用同一 permission_denied_hook，feedback 以工具错误文本回给子代理 |
| 事件 · UserPromptSubmit | 有 | 有 | ✅完整 | `hooks.rs:242-252`；`agent_session/run.rs:91-110`；`event.rs:113-123` | P1 | — | 保持；补 `prompt_id` 便于关联 |
| 事件 · Stop | 有：阻止停止、stop_hook_active | 有 | ✅完整 | `agent_session/post_run.rs:52-156`；`hooks.rs:255-258` | P1 | S | 保持；补 `stop_hook_active` 与 `last_assistant_message` 输入（见输入行） |
| 事件 · SessionStart | 有：startup/resume/clear/compact、initialUserMessage | 有 | 🟡部分 | `agent_session/mod.rs:3752-3759`；`hooks.rs:293-298`；source 枚举 `kiana-ext-api/src/events.rs:416-428` | P1 | S | 增加 clear/compact 两个 source；支持 `initialUserMessage` 写入首条用户消息 |
| 事件 · SessionEnd | 有：reason clear/logout/prompt_input_exit/other，且不可阻塞 | 有 | 🟡部分 | `hooks.rs:301-304`；`agent_session_runtime.rs:1167-1172` 仅 dispose 传 shutdown；`teardown_current`（同文件 543-570）不触发 | P1 | S | 在统一 teardown 里触发 SessionEnd，reason 按退出路径（quit/switch/new/fork/logout/clear）取值；保持只审计不阻塞 |
| 事件 · PreCompact | 有：matcher=manual/auto、可阻断、注入摘要指令 | 有 | ✅完整 | `hooks.rs:261-271`；`agent_session/run.rs:793-805`；`compaction.rs:584-599` | P1 | — | 保持 |
| 事件 · PostCompact | 有：不可阻止、注入上下文 | 有 | ✅完整 | `hooks.rs:275-288`；`run.rs:976`；`compaction.rs:790-791` | P1 | — | 保持 |
| 事件 · SubagentStart | 有：可向子代理注入上下文，matcher 为 agent 类型 | 有（待确认） | ❌缺失 | 事件闭集 `event.rs:12-48`；子代理代码无 `kiana_hooks` 引用（`subagent/runtime.rs`、`agent_session/subagent.rs`） | P1 | M | 新增事件；在 subagent Run 启动处触发，输入带 agent_id/agent_type，additionalContext 注入子代理首条消息 |
| 事件 · SubagentStop | 有：可阻止子代理停止，输入含 stop_hook_active | 有（待确认） | ❌缺失 | `event.rs:12-48`（`subagent/result.rs:71` 的 `SubagentStopReason` 是终止原因枚举，不是 hook） | P1 | M | 新增事件；子代理结束前调用，deny 受每轮 deny 上限保护，输入带 last_assistant_message/stop_hook_active |
| 事件 · Notification | 有：需要用户注意时触发，带 message 字段 | 未列 | ❌缺失 | `event.rs:12-48`；`interactive_mode/events.rs:229-239` 是内建 OSC 9，不是可配置 hook | P2 | S | 新增事件；在审批等待、输入空闲、回合结束等节点触发，与内建终端通知并存 |
| 事件 · PermissionRequest | 有：决策 behavior allow/deny | 有（字段待确认） | ❌缺失 | `event.rs:12-48`；权限判断在 `tool_policy.rs:216` 内部完成，无 hook 点 | P1 | M | 在审批 UI 出现前触发，允许返回 allow/deny/updatedPermissions；安全地板仍优先，不能把 deny 改 allow |
| 事件 · UserPromptExpansion | 有：斜杠命令/模板展开前触发，可阻断 | 未列 | ❌缺失 | `event.rs:12-48`；`run.rs:81-91` 展开后直接交给 UserPromptSubmit | P2 | S | 在模板展开前触发，输入原始文本；deny 阻止展开，updatedPrompt 可改写 |
| 事件 · PostToolBatch | 有：一批工具全部结束后触发一次 | 未列 | ❌缺失 | `event.rs:12-48`；`tool_policy.rs:771` 逐个工具触发 PostToolUse | P2 | S | 在批次解析结束时触发一次，输入该批 tool_use_id 与汇总结果 |
| 事件 · Setup | 有：初始化/维护操作时触发 | 参照细节待确认 | ❌缺失 | `event.rs:12-48`；初始化路径无 `kiana_hooks` 调用 | P2 | S | 增加 `--init-only`/维护模式触发点，不与 SessionStart 混用 |
| 事件 · InstructionsLoaded | 有：CLAUDE.md/规则文件加载时触发（session_start、path_glob_match 等 matcher） | 未列 | ❌缺失 | `event.rs:12-48`；上下文/指令加载路径无 hook 调用 | P2 | S | 在 AGENTS.md/KIANA.md/规则文件载入时触发，输入 path 与 glob |
| 事件 · MessageDisplay | 有：展示前可改写（超时细节待确认） | 未列 | ❌缺失 | `event.rs:12-48`；交互层直接渲染流式消息（`interactive_mode/events.rs`） | P2 | M | 渲染前触发，可改写展示文本；必须非阻塞且短超时，失败用原文 |
| 事件 · TaskCreated | 有：任务创建时触发 | 未列 | ❌缺失 | `event.rs:12-48`；Work 生命周期无 hook 调用 | P2 | S | 在 Work/任务创建时触发，输入任务摘要与 id |
| 事件 · TaskCompleted | 有：任务完成时触发 | 未列 | ❌缺失 | `event.rs:12-48`；Work 生命周期无 hook 调用 | P2 | S | 在 Work/任务完成时触发，输入状态与产物引用 |
| 事件 · TeammateIdle | 有：teammate 即将空闲，可阻止空闲 | 未列 | ❌缺失 | `event.rs:12-48`；Kiana 无 teammate 概念 | P2 | S | 先映射为“子代理无待办、即将结束”，等 agent-team 落地后再对齐 |
| 事件 · ConfigChange | 有：配置变更时触发 | 未列 | ❌缺失 | `event.rs:12-48`；`interactive_mode/reload.rs:92-105` 的 /reload 不触发 hook | P2 | S | settings 文件变化或 /reload 时触发，输入来源与变更键（脱敏） |
| 事件 · CwdChanged | 有：工作目录变更时触发 | 未列 | ❌缺失 | `event.rs:12-48`；hook cwd 恒为项目根（`runner.rs:409-410`） | P2 | S | 先支持会话级 cwd 与 per-hook cwd，再引入事件 |
| 事件 · DirectoryAdded | 有：/add-dir 加目录时触发 | 未列 | ❌缺失 | `event.rs:12-48`；`additional_writable_roots` 无 hook 调用 | P2 | S | 在 add_permission_directory / `/add-dir` 成功后触发 |
| 事件 · FileChanged | 有：被监视文件变更时触发 | 未列 | ❌缺失 | `event.rs:12-48`；仓库无 hook 侧文件监视 | P2 | M | 先支持显式路径/glob 监听，再考虑全项目 watch |
| 事件 · WorktreeCreate | 有：可替换默认 git worktree 行为 | 未列 | ❌缺失 | `event.rs:12-48`；`subagent/isolation.rs` 的 worktree 创建无 hook | P2 | M | 创建隔离 worktree 前触发，可返回自定义路径；失败回退默认行为 |
| 事件 · WorktreeRemove | 有：worktree 删除时触发 | 未列 | ❌缺失 | `event.rs:12-48`；`subagent/isolation.rs` 无 hook | P2 | S | 删除时触发，不可阻塞（只审计/清理） |
| 事件 · PreModelSwitch | 有：/model 切换前，输入 from/to，可拦截或追加 context，默认 30s（待确认） | 未列 | ❌缺失 | `event.rs:12-48`；`interactive_mode/commands/mod.rs` 的 /model 无 hook | P2 | S | /model 前触发，deny 保持原模型，additionalContext 注入下一次请求 |
| 事件 · PostModelSwitch | 有：/model 切换后触发，默认 30s（待确认） | 未列 | ❌缺失 | `event.rs:12-48`；/model 无 hook | P2 | S | 切换成功后触发，输入 from/to 与原因 |
| 事件 · StopFailure | 有：API 错误结束回合时触发，terminalSequence 仍生效 | 未列 | ❌缺失 | `event.rs:12-48`；API 错误路径不调用 hook | P2 | S | 在 provider 错误终止回合时触发；terminalSequence 作为唯一副作用字段 |
| 事件 · Elicitation | 有：MCP elicitation 请求时触发，可自动应答 | MCP 协议层有（不是 hook 事件） | ❌缺失 | `event.rs:12-48`；仓库无 MCP elicitation 流程 | P2 | M | 先落 MCP elicitation，再暴露请求前 hook |
| 事件 · ElicitationResult | 有：elicitation 结果返回时触发 | 未列 | ❌缺失 | `event.rs:12-48` | P2 | S | 结果返回后触发，用于审计与后续自动化 |
| 事件 · PreModelRequest | 未列 | 有：每次模型请求前 | ❌缺失 | `event.rs:12-48`；`agent_session/run.rs` 请求循环无 hook | P2 | M | provider 请求前触发；高频事件必须有短超时与采样/开关 |
| 事件 · PostModelRequest | 未列 | 有：每次模型请求后 | ❌缺失 | `event.rs:12-48`；请求循环无 hook | P2 | M | 请求后触发，输入 usage/错误摘要；避免泄漏完整 prompt |
| 事件 · Interrupt | 未列 | 有：用户中断时触发 | ❌缺失 | `event.rs:12-48`；中断路径无 hook | P2 | S | 用户中断时触发，短超时，不能阻塞取消 |
| matcher · 空/`*`/`.*` 匹配全部 | 省略或 `*` 全匹配 | 省略即全匹配 | ✅完整 | `crates/kiana-hooks/src/matcher.rs:43-48` | P0 | — | 保持 |
| matcher · 精确名与竖线多值 | 有 | 有 | ✅完整 | `matcher.rs:55-72`（简单字符集 → Exact，按竖线拆分） | P0 | — | 保持 |
| matcher · 逗号分隔多值 | 文档称逗号与竖线等价（参照细节待确认） | 未确认 | ❌缺失 | `matcher.rs:55-66`（允许字符集不含逗号，`Bash,Read` 落到整体正则，永不匹配且无诊断） | P2 | S | 先核实参照语法；若确认，加入逗号拆分并在同时含逗号与竖线时给歧义诊断 |
| matcher · 未锚定正则与加载期编译 | 有（JS 正则） | 有（正则） | ✅完整 | `matcher.rs:74-82`；`config.rs:175-233` | P1 | — | 保持；文档标注 Rust regex 与 JS 方言差异（lookaround/反向引用不支持） |
| matcher · MCP 工具名 | 有（完整名 `mcp__server__tool`） | 有 | ✅完整 | `crates/kiana-hooks/src/input.rs:142-154`；`hooks.rs:112-114` | P1 | — | 保持 |
| matcher · handler 的 `if` 参数级过滤 | 有：权限规则语法（如 `Bash(git commit:*)`），非工具事件配了永不运行 | 未确认 | ❌缺失 | `config.rs:175-233` 只读 matcher/hooks；`config.rs:235-286` 无 if 字段，未知键静默忽略 | P1 | M | 解析 `if`，复用与权限规则统一的 parser；运行时用最终 tool_input 判定；非法表达式给诊断 |
| matcher · 无主体事件的处理 | 有 matcher 也全匹配 | 未确认 | ✅完整 | `matcher.rs:95-100`（`matches(None)=true`）；`event.rs:78-89` | P1 | — | 保持 |
| matcher · 非法 matcher 诊断 | 配置错误 | 有 | ✅完整 | `matcher.rs:74-82`（InvalidRegex）；`config.rs:175-233` | P1 | — | 保持；在 `/hooks` 面板展示 |
| handler · 组/handler 宽松校验 | schema 错误该条不可用 | 该条被拒 | ✅完整 | `config.rs:81-296`；`agent_session/core_init.rs:266-273` | P1 | — | 保持 |
| handler · command（shell 形式） | 有：走 bash，Windows 可 powershell | 有：走 shell | ✅完整 | `config.rs:235-296`；`command.rs:141`、`269-282`（`/bin/sh -c` / `cmd /C`） | P0 | — | 保持 |
| handler · command 的 exec 形式 `args` | 有：带 args 时直接 spawn，不经 shell | 未确认 | ❌缺失 | `config.rs:235-286` 只接受 command 字符串；`command.rs:269-282` 固定 shell | P2 | S | `args` 存在时 argv 直接 spawn；与 command 字符串互斥校验，避免 shell 二次解释 |
| handler · command 的 `shell` | 有：bash/powershell | 未确认 | ❌缺失 | `config.rs:235-286` 不读取 shell | P2 | S | 解析 shell，Windows 支持 powershell/pwsh；非 Windows 只允许 sh/bash |
| handler · `statusMessage` | 有：运行中 spinner 文案 | 未确认 | ❌缺失 | `config.rs:235-286`；runner 无状态消息通道 | P2 | S | 解析并通过状态行/HookNotification 展示运行中文本 |
| handler · `once` | 有：仅 skill frontmatter 有效 | 未确认 | ❌缺失 | `config.rs:235-286` | P2 | S | 记录会话内已运行集合，按 (来源,handler hash) 去重；只对 frontmatter/skill 来源生效 |
| handler · http | 有：POST JSON、headers、URL 白名单 | 未确认 | ✅完整 | `crates/kiana-hooks/src/http.rs:170-230`；`config.rs:35-44` | P1 | — | 保持 |
| handler · mcp_tool | 有：把 hook 输入作为参数调用 MCP 工具 | 未确认 | ❌缺失 | `config.rs:284` 返回 unsupported hook type | P1 | M | 通过 MCP 客户端调用，输入 JSON 作为参数；受服务器权限、超时与工具输出上限约束 |
| handler · prompt（LLM 判定） | 有：默认 30s | 未确认 | ❌缺失 | `config.rs:284` 返回 unsupported | P1 | L | 旁路模型调用，输出同一 JSON 契约；需要成本上限、递归深度与并发限制 |
| handler · agent（子代理执行） | 有：默认 60s | 未确认 | ❌缺失 | `config.rs:284` 返回 unsupported | P2 | L | 起受限子代理执行判定/操作；复用子代理隔离与权限，加 hook 深度上限 |
| handler · async | 有：后台执行，asyncRewake 另有语义 | 未确认 | ✅完整 | `config.rs:31-32`；`runner.rs:857-949` | P1 | S | 保持；async 结果只进审计的语义与参照一致，补全局并发上限与退出时审计丢失的处理 |
| handler · asyncRewake | 有：exit 2 唤醒模型，stderr 作为 system reminder | 未确认 | ❌缺失 | `config.rs:235-286` 不认该字段；`runner.rs:857-949` 异步结果只进审计 | P1 | M | 后台 hook exit 2 时向当前 run 注入 system reminder 并唤醒；需要 run 可被唤醒的通道与去重 |
| handler · onFailure | 有：continue/block | 未确认 | ❌缺失 | `config.rs:235-286` 忽略；`runner.rs:494-628` 失败策略固定 | P1 | M | 每 handler 配置失败策略；默认保持 fail-open + 警告，PreToolUse 与托管 hook 可设 block |
| 输入 · 公共字段 | session_id/transcript_path/cwd/permission_mode/hook_event_name | 类似 | ✅完整 | `input.rs:13-53`、`156-165`；`hooks.rs:14-24` | P1 | — | 保持；补 prompt_id |
| 输入 · permission_mode 取值 | default/plan/acceptEdits/auto/dontAsk | 自有 | 🟡部分 | `crates/kiana-permissions/src/mode.rs:50-57`；`hooks.rs:19-22` 发送 `read-only/workspace/default/accept-edits/bypass` | P1 | S | 增加兼容字段（如 `permission_mode_cc`）或在文档给映射表；不要改现有稳定值 |
| 输入 · 工具字段 | tool_name/tool_input；PostToolUse 的 tool_response 为原始响应 | 类似 | 🟡部分 | `input.rs:13-53`；`event.rs:140-148`；`hooks.rs:202-223`（再包一层 `{content,details,isError}`） | P1 | S | 保持字段；tool_response 改为原始返回值（与 PostToolUse 行一起改） |
| 输入 · tool_use_id | 有：所有工具事件带，用于关联 Pre/Post | 待确认 | ❌缺失 | `input.rs:13-53` 无该字段；`hooks.rs:112-114` 只传 tool_name/tool_input | P0 | S | HookInput 增 `tool_use_id`，从 ToolCall.id 透传；子代理与嵌套调用也填 |
| 输入 · prompt | 有：UserPromptSubmit 带原文 | 有 | ✅完整 | `hooks.rs:242-252`；`run.rs:91` 传展开后文本 | P1 | — | 保持；可另加 `prompt_raw` 区分展开前后 |
| 输入 · source | startup/resume/clear/compact | 有 | 🟡部分 | `mod.rs:3752-3759` 只产出 startup/reload/new/resume/fork | P1 | S | 增加 clear/compact；文档列全枚举 |
| 输入 · reason | PermissionDenied 原因；SessionEnd 退出原因 | 有 | ✅完整 | `hooks.rs:228-239`、`301-304`；`input.rs` 的 with_reason | P2 | — | 保持；SessionEnd 取值待事件行修复 |
| 输入 · trigger | manual/auto | 有 | ✅完整 | `hooks.rs:261-288`；`run.rs:793`、`976` | P2 | — | 保持 |
| 输入 · custom_instructions | 有 | 有 | ✅完整 | `hooks.rs:261-288` | P2 | — | 保持 |
| 输入 · agent_id | 有：子代理/teammate 内事件带 | 未确认 | ❌缺失 | `input.rs:13-53` 无该字段；子代理不触发 hook | P1 | S | 随 SubagentStart/Stop 与子代理工具事件一起加 |
| 输入 · agent_type | 有：如 Explore，可作 matcher | 未确认 | ❌缺失 | `input.rs:13-53`；子代理不触发 hook | P1 | S | 子代理类型名，作为 SubagentStart/Stop 的 matcher 主体 |
| 输入 · stop_hook_active | 有：Stop/SubagentStop 防无限续跑 | 待确认 | ❌缺失 | `input.rs:13-53`；`hooks.rs:255-258` 无该字段 | P1 | S | Stop/SubagentStop 输入带“本轮是否已由 stop hook 续跑” |
| 输入 · last_assistant_message | 有：Stop/SubagentStop 带，避免读滞后 transcript | 待确认 | ❌缺失 | `input.rs:13-53` | P1 | S | Stop/SubagentStop 输入带最后一条助手文本 |
| 输入 · prompt_id | 有：UUID，对齐 OTel prompt.id | 未确认 | ❌缺失 | `input.rs:13-53` | P2 | S | 每个用户 prompt 生成稳定 id，OTel 与 hook 共用；Stop 等事件沿用同一 id |
| 输入 · scratchpad_dir | 有 | 未确认 | ❌缺失 | `input.rs:13-53`；`command.rs:20-40` 环境白名单无等价物 | P2 | S | 提供会话临时目录，hook 可写中间产物；清理策略随会话结束 |
| 输入 · model | 有：SessionStart 等事件可能带 | 未确认 | ❌缺失 | `input.rs:13-53` | P2 | S | 输入带当前 provider/model id |
| 输入 · effort | 有：工具上下文事件带对象 | 未确认 | ❌缺失 | `input.rs:13-53` | P2 | S | 输入带思考/努力级别；与 `CLAUDE_EFFORT` 等价环境变量一起做 |
| 输入 · 序列化格式 | JSON 对象；字节格式未承诺 | JSON | ✅完整 | `input.rs:156-165`（kiana_json::stringify） | P1 | — | 保持 |
| 输出 · 退出码 0/2/其它 | 0 成功、2 阻塞、其它非阻塞错误 | 同 | ✅完整 | `runner.rs:494-630` | P0 | — | 保持 |
| 输出 · exit 2 按事件分类 | 有：仅部分事件可阻断 | 有 | ✅完整 | `event.rs:92-108`；`runner.rs:525-600` | P0 | — | 保持 |
| 输出 · decision approve/allow/block/deny | 有旧式 decision | 未确认 | ✅完整 | `runner.rs:700-725`；`hooks.rs:170-172` | P1 | — | 保持 |
| 输出 · permissionDecision | allow/deny/ask（defer 待确认）+ reason | 未确认 | ✅完整 | `output.rs:11-24`；`runner.rs:745-764`、`820-855` | P1 | S | 先核实 `defer` 是否属于参照契约；属于则补，否则明确不支持的诊断 |
| 输出 · updatedInput | 有：顺序合并 | 未确认 | ✅完整 | `runner.rs:405-414`、`768-783`；`hooks.rs:166-169` | P1 | — | 保持；补 10k 上限与对象校验（已校验对象） |
| 输出 · additionalContext | 有：多数事件，单串 10k | 有 | ✅完整 | `event.rs:126-137`；`runner.rs:753-766`；`hooks.rs:88-94` | P1 | — | 保持；加 10k 上限与超限落盘 |
| 输出 · continue/stopReason | 有：停止后续处理并展示原因 | 未确认 | ✅完整 | `runner.rs:704-710`；`hooks.rs:58-85` | P1 | — | 保持 |
| 输出 · suppressOutput | 有：隐藏 stdout/展示 | 未确认 | 🟡部分 | `output.rs:35`；`hooks.rs:58-85` 只隐藏 systemMessage，warning 始终展示；标志按事件合并，会压掉同事件其他 hook | P2 | S | 明确生效范围（systemMessage + 纯文本展示）；按 hook 而非按事件合并 |
| 输出 · systemMessage | 有：展示给用户，不进模型上下文 | 未确认 | ✅完整 | `hooks.rs:60-68`；`interactive_mode/events.rs:981-992` | P1 | — | 保持 |
| 输出 · retry（PermissionDenied） | 有：提示模型可重试 | 未确认 | ✅完整 | `runner.rs:785-797`；`tool_policy.rs:477-500` | P2 | — | 保持；绝不自动重放调用 |
| 输出 · 纯文本 stdout 作为上下文 | 有：部分事件，10k 上限 | 未确认 | ✅完整 | `event.rs:113-123`；`runner.rs:494-630` | P1 | — | 保持；补上限与落盘 |
| 输出 · 非法 JSON/未知决策/hookEventName 不匹配 | 非阻塞错误 | 有诊断 | ✅完整 | `output.rs:56-100`；`runner.rs:725-753` | P1 | — | 保持 |
| 输出 · 大小上限与 additionalContext 落盘 | 10k 字符上限，超限落盘+2k 预览，resume 重放 | 有 additionalContextLimit | 🟡部分 | `command.rs:43`、`73-79`（64KiB/流）；`http.rs:348-374`；`hooks.rs:88-98` 仅内存 | P1 | M | 增加 10k 字符上限；超限写会话 scratchpad 并回传路径+2k 预览；pending context 持久化以支持 resume |
| 输出 · terminalSequence | 有：向终端写 OSC 序列，副作用字段 | 未确认 | ❌缺失 | `output.rs:29-44` 无该字段；`interactive_mode/events.rs:229-239` 内建 OSC 9 | P2 | S | 解析 terminalSequence；仅 TTY 写终端，非 TTY 忽略；不要进模型上下文 |
| 输出 · 多 hook 决策合并 | deny 优先于 allow，reason 汇总 | 有 | ✅完整 | `runner.rs:820-855`；`event.rs` 的 HookDecision::merge | P0 | — | 保持 |
| 输出 · 多 hook context/告警累积 | 全部送达 | 有 | ✅完整 | `runner.rs:422-473`、`753-766` | P1 | — | 保持 |
| 执行 · timeout | 默认 600s，按事件有 10/30/60s 特例 | 默认 600s（待确认） | ✅完整 | `config.rs:17-22`、`331+`；`runner.rs` timeout 分支 | P2 | S | 默认值对齐 600s，或保留 30s 但在文档/`/hooks` 高亮；按事件提供默认上限 |
| 执行 · 并行执行 | 同一事件所有匹配 hook 并行 | 并行 | 🟡部分 | `runner.rs:391-474`（串行 for 循环）；async 可后台并发但不回灌 | P1 | M | 同组 handler 默认并行；存在 updatedInput 时两阶段（先收集改写再执行），或对改写链显式串行；加 `maxParallel` |
| 执行 · hook 去重 | 同 handler 在多个 settings 只运行一次 | 未确认 | ❌缺失 | `runner.rs:114-152` 的 add_source 直接 push；`156-172` 只排序 | P2 | S | 按 (event, matcher, handler 内容, 来源类别) 去重；插件副本保留独立身份 |
| 执行 · 来源顺序 | user/project/local 叠加 | /etc、$CODEX_HOME、项目（层级待确认） | ✅完整 | `runner.rs:114-172`；`event.rs` 的 HookSource::priority | P1 | — | 保持 |
| 执行 · 递归深度防护 | 未描述（参照细节待确认） | 未描述 | ✅完整 | `runner.rs:25-30`、`178-219`、`396-400`；`command.rs` 注入 KIANA_HOOK_DEPTH | P1 | — | 保持（Kiana 独有） |
| 执行 · 每轮 deny 上限 | 未描述（参照细节待确认） | 未描述 | ✅完整 | `runner.rs:28`、`820-840`；`hooks.rs:26-49` | P1 | — | 保持（Kiana 独有） |
| 安全 · 环境变量注入 | CLAUDE_PROJECT_DIR/PLUGIN_ROOT/PLUGIN_DATA/EFFORT，其余大多继承 | 自有 | 🟡部分 | `command.rs:20-40`（约 19 项白名单）、`113-138`、`149-163`；无 CLAUDE_PROJECT_DIR，白名单不可配置 | P1 | M | 同时输出 CLAUDE_PROJECT_DIR（或可配 `projectDirEnv`）；允许 settings 扩展 env 白名单；补 model/effort |
| 安全 · 工作目录 cwd | 调用时 cwd，可随 cd 变化 | 有 | 🟡部分 | `runner.rs:409-410` 强制项目根；`command.rs:175-177` | P2 | M | 默认项目根，允许 per-hook `cwd` 覆盖；子代理 hook 用子代理 cwd；为 CwdChanged 铺路 |
| 安全 · stdin 传 JSON | 有 | 有 | ✅完整 | `command.rs:212-216`；`runner.rs:414` | P0 | — | 保持 |
| 安全 · 进程组与超时清理 | 终止 hook 进程（树细节待确认） | 有（待确认） | ✅完整 | `command.rs:184`、`237`、`345-362` | P0 | — | 保持 |
| 安全 · HTTP SSRF/重定向策略 | 仅 http/https + 白名单；重定向细节待确认 | 未确认 | ✅完整 | `ssrf.rs:81-83`、`99-140`；`http.rs:68-74`、`176-233` | P1 | — | 保持 |
| 安全 · HTTP URL/header 白名单 | allowedHttpHookUrls / httpHookAllowedEnvVars | 未确认 | ✅完整 | `agent_session/setup.rs:330-359`；`http.rs` 的 HttpHookPolicy | P1 | — | 保持；在 `/hooks` 面板展示策略 |
| 配置 · 用户/项目/本地层 | user/project/local 三层合并 | /etc、$CODEX_HOME、.codex（层级待确认） | ✅完整 | `kiana-config/src/settings/layers.rs:154-174`；`setup.rs:271-319` | P0 | — | 保持 |
| 配置 · 系统/托管/企业层 | managed settings | requirements.toml 管策略 + hooks.json（细节待确认） | 🟡部分 | `layers.rs:1153-1170` 会合并托管 hooks；`setup.rs:271-322` 只映射 User/Project/Local，其余 `_ => continue` | P1 | M | 增加 HookSource::Managed，setup 映射 System/Managed/Enterprise；托管 hook 不受项目信任限制 |
| 配置 · allowManagedHooksOnly | 有：仅托管 hooks | 有：requirements.toml（键名待确认） | 🟡部分 | `strict.rs:284-300`；`layers.rs:1026-1030`、`1153-1170`；`setup.rs:279-285` 直接 return None（全禁） | P1 | M | 随 Managed 来源一起实现“仅托管来源”；没有托管来源时应保留用户 hooks 还是拒绝启动，需要显式产品决策并给诊断 |
| 配置 · 项目信任门控 | 未受信项目不加载项目 hooks | 首次 trust | ✅完整 | `runner.rs:123-135`；`setup.rs:271-319` | P1 | — | 保持 |
| 配置 · 逐 hook 信任审查（hash） | 有：改动后在 /hooks 审查（hash 细节待确认） | 待确认 | ❌缺失 | `setup.rs:271-322` 只有项目级 trust；`runner.rs:123-135` 整层丢弃 | P1 | M | 维护 hook trust store（handler 内容 hash→approved）；settings 改动后未审核的 hook 不执行并提示 `/hooks` |
| 配置 · disableAllHooks | 有：临时禁用非托管 hooks | 有：feature 开关（键名待确认） | ❌缺失 | `strict.rs:289` 仅把 hooks 声明为 object_any；全仓库无该键 | P1 | S | 增加顶层布尔；只过滤非托管来源；与 allowManagedHooksOnly 组合有明确优先级 |
| 配置 · /hooks 管理界面 | 有：只读浏览/查看 | 待确认 | ❌缺失 | `interactive_mode/commands/mod.rs` 无 hooks 命令（只有 /model、/compact、/reload） | P1 | M | 加 `/hooks` 面板：事件/来源/matcher/handler/审计/诊断/trust，支持重载提示 |
| 配置 · hooks 热重载 | 启动时捕获，修改需重启/审查 | 待确认 | ❌缺失 | `core_init.rs:266-272` 只构建一次；`mod.rs` 的 reload 只重建 runtime，不重建 hook runner | P2 | M | `/reload` 或 `/hooks reload` 重建 runner；保持“启动时快照”语义以免运行中配置漂移 |
| 配置 · 插件/skill/subagent frontmatter hooks | 有：插件 hooks/hooks.json、skill/subagent frontmatter | 未确认 | ❌缺失 | `setup.rs:297` 只读 settings 层；`kiana_hooks` 仅被 kiana-hooks 与 kiana-session 引用 | P1 | L | 扩展包 manifest/`hooks/hooks.json` 与 skill/subagent frontmatter 支持 hooks，注册为 Plugin/Skill 来源；`once` 仅 frontmatter 生效 |
| 配置 · schema 与诊断 | 错误有提示 | 待确认 | ✅完整 | `strict.rs:289`；`config.rs:81-296`；`core_init.rs:266-273` | P1 | — | 保持；诊断在 `/hooks` 面板展示 |
| 配置 · 多层 hooks 合并 | 叠加，不互相移除 | 多层 hooks.json | ✅完整 | `layers.rs:238`（ConcatDedup）；`setup.rs:271-319` | P1 | — | 保持；注意“合并后的有效配置”与“逐层注册”语义不同，诊断要说明 |
| UX · HookNotification 展示 | 有：systemMessage/警告展示 | 有 | ✅完整 | `agent_session/types.rs:219-226`；`interactive_mode/events.rs:981-992` | P1 | — | 保持 |
| UX · hook 审计库 | 无公开等价（参照细节待确认） | 无公开等价（待确认） | ✅完整 | `crates/kiana-hooks/src/audit.rs:1-90`；`setup.rs:233-260` | P2 | — | 保持；可导出 JSON/落盘 |
| UX · 审计记录的用户入口 | /hooks 查看 | /hooks 查看 | ⚪stub | `agent_session/mod.rs:3719-3721` 暴露 API；消费方只有测试（`tests/hooks_wiring.rs:166/227/501/958`、`tests/porting_e2e.rs:682`） | P1 | S | 随 `/hooks` 面板展示最近记录、筛选与复制 |
| UX · Codex legacy notify | 无 | 有：config.toml 的 `notify` 数组，回合结束以 argv+JSON 调用（具体键形待确认） | ❌缺失 | 无 notify 键；`interactive_mode/events.rs:105`、`229-239` 只是内建 OSC 9 | P2 | S | 增加 `notify` 数组配置，payload 与 hooks 的 turn-complete 事件共用；注意 argv 不经 shell |
| UX · Codex hooks.json 配置位置 | 无 | 有：系统/用户/项目多层 hooks.json（具体路径待确认） | ❌缺失 | `setup.rs:297` 只读 settings 的 hooks 键 | P2 | M | 支持 `<cwd>/.kiana/hooks.json` 与扩展 `hooks/hooks.json`，解析为同一 HooksConfig |
| UX · Codex requirements.toml allow_managed_hooks_only | 无 | 有 | ❌缺失 | 只有 settings 级 allowManagedHooksOnly；无 requirements 加载路径 | P2 | M | 若做企业策略，增加只读 policy 文件；否则明确用 managed settings 表达 |
| UX · Codex hooks 功能开关 | 无 | 有：`[features] hooks`（默认值待确认） | ❌缺失 | 无功能开关；只能删配置或 allowManagedHooksOnly | P2 | S | 合并进 `disableAllHooks` / 统一 feature flags |
| 覆盖 · 子代理工具调用的 hooks | 有：子代理内工具事件与 SubagentStart/Stop | 有 | ❌缺失 | `subagent/runtime.rs:1258` 直接 execute；`nested_scope.rs:100-150` 自评估权限、147 执行；`agent_session/subagent.rs`、`tool_bridge.rs` 无 kiana_hooks | P0 | L | 统一 ToolInvocation 管道：子代理 Runner 接收父 hook runner/turn state；nested_scope 在 evaluate 前跑 PreToolUse、拒绝后跑 PermissionDenied、执行后跑 PostToolUse |
| 覆盖 · 非交互模式 hooks | 有：-p 同样执行 | 有 | ✅完整 | `core_init.rs:266-273`（runner 与宿主模式无关）；`agent_session/mod.rs:842`（唯一构造入口，print/RPC/interactive 共用）；`hooks.rs:177-190`（无 UI 时 ask fail-closed） | P1 | — | 保持 |
| 覆盖 · 扩展嵌套工具调用 hooks | 无完全对应（可视为工具调用一律过 hook） | 无完全对应 | ✅完整 | `agent_session/nested_host.rs:308-342`（before/after_tool_call，带 parentToolCallId） | P1 | — | 保持；把同样的入口复用到子代理 |

参照细节待确认（未编造）：Claude Code `suppressOutput` 的完整生效范围与跨 settings 去重实现；hooks 被外部修改后 `/hooks` 审查的精确触发条件；Claude 各事件是否都携带 model/effort/scratchpad_dir；Codex 的 handler 类型集合（prompt/agent/mcp_tool/http）、Subagent 与 PermissionRequest 事件细节、`[features] hooks` 的默认值；matcher 逗号语法在 qwen/Codex 文档中未确认；Setup/Worktree/Notification/Task*/ConfigChange/FileChanged/Pre/PostModelSwitch 等事件的引入版本与字段未逐一核实。

## 用户现在怎么配置

### 1. 配置文件与层级

| 层 | 路径 | hooks 是否生效 | 证据 |
|---|---|---|---|
| User | `~/.kiana/agent/settings.json`（`KIANA_CODING_AGENT_DIR` 可改 agent 目录） | 是 | `crates/kiana-config/src/settings/layers.rs:154-174`；`setup.rs:271-319` |
| Project | `<cwd>/.kiana/settings.json` | 是，但项目需受信 | 同上；`runner.rs:123-135` |
| Local | `<cwd>/.kiana/settings.local.json` | 是，但项目需受信 | 同上 |
| System | `/etc/kiana/settings.json`（Windows `%ProgramData%\kiana\settings.json`） | 否：`build_hook_runner` 只映射 User/Project/Local | `setup.rs:271-322`；`layers.rs:154-174` |
| Managed | `/etc/kiana/managed-settings.json` | 否：hooks 会被 layers 合并进有效配置，但 runner 不读取 | `layers.rs:1153-1170`；`setup.rs:271-285` |
| Enterprise | `/etc/kiana/enterprise-settings.json` | 否：同 Managed | 同上 |

项目信任记录在 `<agentDir>/trust.json`（`crates/kiana-config/src/settings/mod.rs:1363` 的 `is_project_trusted`）；未受信时 project/local 的 hooks 整层丢弃并写诊断。

### 2. 配置格式（当前唯一入口：settings 的顶层 `hooks`）

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "bash|write",
        "hooks": [
          {
            "type": "command",
            "command": "$KIANA_PROJECT_DIR/.kiana/hooks/guard.sh",
            "timeout": 30,
            "async": false
          },
          {
            "type": "http",
            "url": "https://policy.example.com/hook",
            "headers": { "Authorization": "Bearer $HOOK_TOKEN" },
            "allowedEnvVars": ["HOOK_TOKEN"],
            "timeout": 30
          }
        ]
      }
    ]
  }
}
```

- `hooks.<Event>`：matcher 组数组；事件名大小写不敏感（`event.rs:66-75`）。
- `matcher`：省略/空/`*`/`.*` 全匹配；简单字符集（字母数字、空白、`_`、`-`、`.`、`:`）与竖线列表走精确名；其它按 Rust regex 未锚定匹配；编译在加载期完成（`matcher.rs:41-82`）。
- handler：`type` 省略时默认 `command`；command 只读 `command`/`timeout`/`async`；http 只读 `url`/`headers`/`allowedEnvVars`/`timeout`（`config.rs:235-296`）。
- `timeout`：秒，默认 30，必须 > 0 且 ≤ 3600（`config.rs:17-22`、`331+`）。
- 全局 HTTP 白名单：settings 顶层或 `security.*` 的 `allowedHttpHookUrls` / `httpHookAllowedEnvVars`；缺省不限制，`[]` 表示全禁（`setup.rs:330-359`）。
- 托管开关：顶层或 `permissions.*` 的 `allowManagedHooksOnly`（camelCase/snake_case 均可）。

### 3. 运行时注入的环境变量

command hook 子进程 `env_clear` 后只保留固定白名单（约 19 项，含 `HOME`/`PATH`），并注入（`crates/kiana-hooks/src/command.rs:20-40`、`113-163`）：

- `KIANA_PROJECT_DIR`：项目根（也是 hook 进程 cwd 与 stdin `cwd`）。
- `KIANA_HOOK_EVENT`：当前事件名。
- `KIANA_HOOK_SOURCE`：`user` / `project` / `local`。
- `KIANA_HOOK_DEPTH`：当前递归深度 + 1（上限 5）。

没有 `CLAUDE_PROJECT_DIR`，白名单也不能由用户扩展。

### 4. CLI 与交互入口

- `--approve/-a`、`--no-approve/-na`：本次运行信任/忽略项目本地文件（`crates/kiana-coding-agent/src/cli/args.rs:665-668`、帮助 `802-803`）。没有 hooks 专用 CLI 参数。
- `/reload`：只重载 keybindings/extensions/skills/prompts/themes/context，不重建 hook runner（`interactive_mode/reload.rs:92-105`；`docs/guide/hooks.md:358-359`）。改 hooks 必须重启会话。
- 没有 `/hooks` 命令或面板；审计与解析诊断只能通过会话 API `hook_audit_records()` 与 `settings_config_diagnostics()` 读取（`agent_session/mod.rs:3719-3721`）。

### 5. 当前问题

1. **子代理完全绕过 hooks（最严重）**：`subagent/runtime.rs:1258` 直接执行工具；`nested_scope.rs:147` 直接执行扩展嵌套调用。项目级 PreToolUse 策略、审计、PermissionDenied 反馈在子代理内失效，等于存在一条不受 hook 约束的执行旁路。
2. **配置字段静默忽略**：`if`、`args`、`shell`、`statusMessage`、`once`、`asyncRewake`、`onFailure` 全部被 `parse_group`/`parse_handler` 当作未知键丢弃，不产生任何诊断（`config.rs:175-286`）。从 Claude Code/Codex 迁来的配置会“看起来生效、实际语义不同”。
3. **settings schema 对 hooks 内部无约束**：`strict.rs:289` 只把 `hooks` 声明为 `object_any`，handler 字段类型、未知字段只能靠宽松解析器兜底。
4. **managed hooks 不可用且开关语义反转**：System/Managed/Enterprise 的 hooks 被静默跳过（`setup.rs:271-322`）；`allowManagedHooksOnly: true` 直接禁用全部 hooks 并给一条诊断（`setup.rs:279-285`），不是“只允许托管”。
5. **无逐 hook 信任**：项目一旦受信，项目 hooks 的后续修改不再需要审查；Codex 的 per-hook hash trust 在 Kiana 没有对应物。
6. **无 `disableAllHooks`**：用户只能删配置或用 `allowManagedHooksOnly`（副作用全禁）。
7. **无 `/hooks` 与热重载**：查看、审查、调试 hooks 只能读源码/JSON 和调用会话 API；修改需重启。
8. **handler 类型少**：只有 command/http；prompt/agent/mcp_tool 全部 unsupported（`config.rs:284`）。
9. **matcher 逗号静默失效**：`Bash,Read` 不在精确字符集内，被当作整体 regex，永不匹配且无诊断（`matcher.rs:55-66`）。
10. **默认值与命名与参照不同**：timeout 默认 30s（参照 600s）；`permission_mode` 发 `read-only/workspace/default/accept-edits/bypass`（参照 `default/plan/acceptEdits/...`）；无 `CLAUDE_PROJECT_DIR`。
11. **输出缺少上限与落盘**：只有每流 64KiB 截断，没有 10k 字符上下文上限、超限落盘+预览、resume 重放；pending context 只在内存（`hooks.rs:88-98`）。
12. **扩展/插件/skill 无 hooks 来源**：`kiana_hooks` 只被 kiana-hooks 与 kiana-session 引用；扩展包、skill/subagent frontmatter 无法声明 hooks。

## 建议的配置形态

原则：继续使用 settings 的顶层 `hooks` 与现有 `{ Event: [{ matcher, hooks: [...] }] }` 结构，不新建平行配置系统；所有新增字段均为可选，旧配置保持有效。事件名取 Claude Code ∪ Codex ∪ Kiana 现有值的并集，Kiana 已有的 `reload/new/fork` source 保留并补 `clear/compact`。

### 1. 扩展后的 hooks 配置（同一文件、同一结构）

```jsonc
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "bash|write|edit",
        "if": "Bash(git commit:*)",            // 新增：复用统一权限规则 parser，按最终 tool_input 过滤
        "hooks": [
          {
            "type": "command",
            "command": "$KIANA_PROJECT_DIR/.kiana/hooks/guard.sh",
            "args": ["--policy", "strict"],    // 新增：有 args 时 argv 直接 spawn，不经 shell
            "shell": "bash",                   // 新增：bash | sh | powershell
            "timeout": 600,
            "statusMessage": "checking policy",// 新增：运行中状态文案
            "asyncRewake": true,               // 新增：后台执行，exit 2 唤醒模型
            "onFailure": "block"               // 新增：continue | block
          },
          {
            "type": "prompt",                  // 新增：LLM 判定
            "prompt": "Decide whether this tool call is safe. Return JSON.",
            "timeout": 30
          }
        ]
      }
    ],
    "SubagentStart": [
      {
        "matcher": "Explore|Plan",             // 新增事件，matcher 为 agent type
        "hooks": [
          { "type": "command", "command": "$KIANA_PROJECT_DIR/.kiana/hooks/subagent-context.sh" }
        ]
      }
    ],
    "SubagentStop": [
      { "hooks": [ { "type": "command", "command": "$KIANA_PROJECT_DIR/.kiana/hooks/subagent-check.sh" } ] }
    ],
    "Notification": [
      { "hooks": [ { "type": "command", "command": "notify-send 'kiana' \"$KIANA_HOOK_EVENT\"" } ] }
    ],
    "PermissionRequest": [
      { "matcher": "bash", "hooks": [ { "type": "http", "url": "https://policy.example.com/approve" } ] }
    ]
  },
  "disableAllHooks": false,
  "allowedHttpHookUrls": ["https://policy.example.com/*", "https://*.example.com/*"],
  "httpHookAllowedEnvVars": ["HOOK_TOKEN"]
}
```

字段语义：

- `if`：只对带工具输入的组生效；语法与 `permissions.rules` 共用（`Bash(git commit:*)`、`Read(src/**)`、`mcp__github__*`）。非工具事件配了 `if` 视为永不运行并给诊断，与参照一致。
- `args`：存在时 `command` 必须是可执行文件，直接 spawn；不允许再用 shell。已有 `command` 字符串（无 args）行为不变。
- `onFailure`：`continue`（默认，现状）| `block`（仅 PreToolUse/PermissionRequest/Stop 等可阻断事件；其它事件降级为警告）。
- `asyncRewake`：仅 command/http；后台执行且不强制 timeout；exit 2 时把 stderr（空则 stdout）作为 system reminder 注入当前 run 并唤醒，同一 handler 每轮最多唤醒一次。
- `once`：只在 skill/subagent frontmatter 来源生效，按 handler 内容 hash 记录会话内已运行集合。
- `PermissionRequest` 的 decision：`hookSpecificOutput.permissionDecision = allow|deny` + `permissionDecisionReason`；后续 `updatedPermissions` 用与权限审批写回相同的规则结构。安全地板先于该 hook，hook 不能把地板拒绝改成 allow。
- 新增事件中，SubagentStart 的 matcher 主体为 `agent_type`，SubagentStop 同；Notification 的 matcher 主体可先留空（全匹配）。

### 2. 来源扩展（仍用同一 handler schema）

- 扩展包：`<extension>/hooks/hooks.json`，内容就是上面的 `{ "PreToolUse": [...] }` 顶层对象（不再套一层 `hooks`），注册为 `HookSource::Plugin`。
- skill/subagent frontmatter：

```yaml
---
name: release
hooks:
  PreToolUse:
    - matcher: "bash"
      hooks:
        - type: command
          command: "$KIANA_PROJECT_DIR/.kiana/hooks/release-guard.sh"
          once: true
---
```

- managed：`/etc/kiana/managed-settings.json` 的 `hooks` 注册为 `HookSource::Managed`；`allowManagedHooksOnly: true` 时只保留 managed 来源，且 managed hooks 不受 `disableAllHooks` 影响。

### 3. 信任与开关

在 user settings 增加 `hookTrust`（仅 User 层读取，其它层忽略；它是状态不是策略）：

```json
{
  "hookTrust": {
    "version": 1,
    "approved": [
      { "hash": "sha256:…", "event": "PreToolUse", "summary": "$KIANA_PROJECT_DIR/.kiana/hooks/guard.sh", "approvedAt": "2026-11-25T10:00:00Z" }
    ]
  }
}
```

- 项目/本地/插件来源的 hook 首次出现或内容 hash 变化时，不执行，写诊断并提示在 `/hooks` 中审查；审查后写入 `hookTrust.approved`。
- 不采用独立 trust 文件是为了沿用现有配置合并/诊断链路；若日后需要机器级共享，再迁移到 `<agentDir>/hook-trust.json`（需版本化迁移）。

### 4. UI 与命令

- `/hooks`：只读列表（事件/来源/matcher/`if`/handler 类型/超时/async），可展开查看解析诊断与最近审计；对未信任项提供 Trust 操作；提供 `r` 重载 hooks。
- `/reload`：增加“重建 hook runner”步骤，或在 `/hooks` 内提供显式重载，避免每次改 hook 都重启会话。
- `--disable-hooks` 或 `KIANA_DISABLE_HOOKS=1`：临时全禁（托管 hooks 除外），等价 `disableAllHooks` 的 CLI 覆盖。

## Kiana 独有能力

- **每轮 deny 上限（默认 8）**：超过后后续 deny 降级为 ask 并记 `deny_cap_reached`，`HookTurnState` 跨 PreToolUse/Stop/PreCompact 共享，防止 hook 把会话卡死（`crates/kiana-hooks/src/runner.rs:28`、`820-840`；`crates/kiana-session/src/agent_session/hooks.rs:26-49`）。
- **递归深度防护**：子进程拿到 `KIANA_HOOK_DEPTH=depth+1`，超过 `max_depth`（默认 5）返回 `HookError::RecursionLimit`，PreToolUse 对此 fail-closed（`runner.rs:25-30`、`178-219`、`396-400`；`command.rs` 注入）。
- **命令 hook 的环境白名单 + env_clear**：只保留约 19 项（HOME/PATH 等），再注入 `KIANA_PROJECT_DIR`/`KIANA_HOOK_EVENT`/`KIANA_HOOK_SOURCE`/`KIANA_HOOK_DEPTH`；API key 默认不可见（`command.rs:20-40`、`113-163`）。
- **Unix 独立进程组 + 超时/Drop 时 SIGKILL(-pid)**：杀整组，Windows 退化为 `kill_on_drop`（`command.rs:184`、`237`、`345-362`）。
- **stdout/stderr 每流 64KiB 上限与截断标记**：上限读取防止孙进程持有管道导致挂起（`command.rs:43`、`73-95`、`212-216`）。
- **HTTP hook 的 SSRF 防护**：仅 http/https；初始 URL 与每一跳重定向都校验（含 DNS 解析结果），loopback 允许、私网/链路本地/云元数据拒绝；禁环境代理；跨源清 header 并降级 GET，最多 5 跳（`crates/kiana-hooks/src/ssrf.rs:81-83`；`http.rs:68-74`、`176-233`）。
- **会话内 hook 审计**：256 条环形缓冲 + `HookAuditSink` 异步上报，记录事件/来源/退出码/HTTP 状态/耗时/async/警告（`crates/kiana-hooks/src/audit.rs:1-90`；`agent_session/setup.rs:233-260`）。
- **additionalContext 的 XML 转义与信任标注**：转义 `& < >`，包成 `<hook-context source="extension" trust="untrusted">`，防止 hook 伪造系统标签（`crates/kiana-hooks/src/output.rs` 的 escape_additional_context；`hooks.rs:88-94`）。
- **串行 updatedInput 链**：后一个 hook 的 stdin 能看到前一个的改写，最终参数再交权限层；`updatedInput` 整体替换，不 merge（`runner.rs:405-414`、`420-433`；`tests/hooks_integration.rs`）。
- **PermissionDenied 的 retry/feedback 只作提示**：绝不把 deny 改成 allow，也不自动重放工具调用（`tool_policy.rs:477-500`）。
- **hook 解析/初始化失败不阻断会话**：只并入 `config_diagnostics`，会话照常启动（`core_init.rs:266-273`）。
- **无交互 UI 时 hook 的 ask fail-closed**；有 UI 时复用权限审批对话框（`hooks.rs:177-190`）。
- **扩展 JS 嵌套工具调用同样经过 PreToolUse/PostToolUse**（带 `parentToolCallId`），比子代理路径覆盖更完整（`agent_session/nested_host.rs:308-342`）。
- **内建终端通知通道（OSC 9，`notifications.enabled` 默认开）**：Codex legacy notify 的产品内替代，但不执行外部程序（`interactive_mode/events.rs:105`、`229-239`；`components/settings_selector.rs:352`）。
