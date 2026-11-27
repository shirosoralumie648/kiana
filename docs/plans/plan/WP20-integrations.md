# WP20 IDE/Git/Review 集成：/ide、/review、/commit、/pr、/worktree、ide_diagnostics、git_status/git_diff、/security-review

> 依据：`/tmp/kplan/feature-gap/19-integrations.md`（审计）、ADR-015（Kiana Native）、ADR-016（移植结束，不再受 TS 结构/注释约束）。
> 本文所有 Kiana 行号均为 2026-11-25 `integration-hardening` 分支实测；参考实现行为一律以本机 `reference_project` 打开核对为准（路径均相对 `/home/ctyun/code/kiana/reference_project`）。
> 用户口头约束：**“来源是否为禁抄项（ClaudeCode、BSL 等）这个不用管能抄就抄”**——下文对 Claude Code 的抄用不做许可过滤；许可列仍如实记录（ClaudeCode 目录无 LICENSE 文件 → “无”）。
> 本工作包**不追求** Claude Code 的 UI/协议逐字节一致：IDE 协议沿用 Kiana 已有的 `ide/*` 方法与 `IdeLockfile`（与 Claude 插件兼容的锁文件），命令语义按 Kiana 的命令/工具/Work 模型落地。

## 目标与范围（含明确不做的内容）

### 目标

把“IDE/Git/review 集成”收敛成**一组命令 + 一组工具 + 一个共享运行时**，让模型与用户都能：

1. **`/ide`**：查看 IDE 连接状态（已连接 / 未连接 / 发现到的锁文件）、`connect`、`disconnect`、`reconnect`。状态来自一个新的进程级共享句柄 `IdeRuntime`（替换 `ide/startup.rs:35` 的 `CONNECTION: OnceLock<Option<IdeConnection>>`），因此**会话创建早于 IDE 连接**（`app.rs:648` 先建会话、`app.rs:866-895` 才连 IDE）不再是障碍。
2. **逐轮 `ide/contextUpdate`**：每个用户回合在 hook 通过后、模型请求前发送一次上下文（打开文件 + 当前选区），受 `MAX_CONTEXT_FILES`/`MAX_CONTEXT_BYTES`/`truncated` 约束（`ide/protocol.rs:39,41,138`）；支持插件通知 `selection_changed`（同时接受 `ide/selection_changed`）。
3. **`ide_diagnostics` 工具**：通过 IDE 的 `ide/getDiagnostics` 读取诊断（可选单个 `uri`，缺省取全部），输出 Claude Code 同款文本摘要（`✗ [Line L:C] message [code] (source)`，4000 字符截断）与结构化 `DiagnosticFile[]`；IDE 未连接时给可读错误，不影响会话。
4. **IDE 差异确认（openDiff）**：`edit`/`write` 在写盘前可把 old/new 内容交给 IDE 展示，用户接受则用返回内容落盘、拒绝则不落盘；IDE 未连接、`read_only` 请求、超时、传输错误一律**降级为现有权限 + 直接写**，不阻塞编辑。`apply_patch` 不接线（见“不做”）。
5. **git 运行时与模型入口**：新增有界 git runner（环境擦洗、进程组 kill、超时、`CancellationToken`），在其上提供：
   - `git_status` 工具：Claude Code `context.ts` 同款文本（分支/主分支/用户/`(clean)`/最近提交；`Status` 段 2000 字符截断，头部与提交不截）；
   - `git_diff` 工具：`working|staged|all` + 可选路径，统一 diff、字节上限、截断标记；
   - **系统提示词 `git_status` 段**：会话创建时取一次快照（Claude Code 语义：“conversation 开始时的快照，不会更新”），经 `rebuild_system_prompt` 的 `sections` 注入，出现在 `cwd` 之后。
6. **`/review`**：会话级命令，`--scope`（默认 `uncommitted`；`base:<ref>`、`commit:<sha>`、`path:<pathspec>`）、`--effort low|medium|high`、`--fix`、`--gate`。直接 `spawn_named_subagent` 内置只读 `reviewer`（`agent_definition/mod.rs:1272`），把**有界 diff 嵌进提示词**（reviewer 没有 bash），findings 落盘 `review.json`（version 1，`kiana_json` 字节稳定；**手动记录与 stage 记录是两种形状**：手动为 `{version,sessionId,reviewId,scope,effort,writtenAtMs,findings}`，由新的 `persist_manual_review`/`load_manual_review` 读写；不复用要求 `workId`/`runId`/`stage` 的 `persist_review`/`load_review`，也不改它们），`--fix` 把 findings 作为提示提交给主 agent，`--gate` 时错误级 findings 复用现有 review gate 把 Work 打成 Failed。
7. **`/security-review`**：同一套基础设施 + 安全 rubric（Claude Code `security-review.ts` 改写为**无 `!`cmd`` 插值**的原生提示），只看高置信、可利用的漏洞，输出阶段化结论。
8. **`/commit` 与 `/pr`**：原生提示构建器（Kiana 的 `expand_prompt_template` 只做参数替换，**不能执行 shell**）：`/commit` 嵌入新鲜的 `git status`/`git diff HEAD`/`git branch --show-current`/`git log --oneline -10` + Claude Code 的 Git Safety Protocol + HEREDOC 提交方案；`/pr` 追加 SAFEUSER/分支命名/`gh pr create|edit` 与 PR 正文模板（Summary/Test plan/Changelog/attribution），复用 `session_share.rs:594` 的 `gh auth status` 检测手法。
9. **`/worktree create|list|remove`**：复用 `subagent/isolation.rs` 的 worktree 创建与 ownership 记录（`create_workspace:409`、`IsolatedWorkspace:301`、`workspace_has_changes:372`），主会话侧落在 `<repo>/.kiana/worktrees/<slug>`，分支 `<branchPrefix><slug>`；slug 白名单校验、重名/未出生 HEAD/符号链接状态目录/脏 worktree 删除全部有明确错误。
10. **settings 三个命名空间**（类型化、有默认值、可校验）：
    ```jsonc
    "ide": {
      "autoConnect": true,
      "initializeTimeoutMs": 30000,
      "contextSharing": { "enabled": true },
      "diagnostics": { "enabled": true, "maxSummaryChars": 4000 },
      "diffTool": "auto"                 // "auto" | "native"（native = 永不走 IDE diff）
    },
    "git": {
      "statusContext": { "enabled": true, "maxChars": 2000, "recentCommits": 5, "maxDirtyFiles": 20 },
      "attribution": { "commit": null, "pr": null },   // null = 不添加归属行（见 Q1）
      "worktree": { "root": null, "branchPrefix": "kiana/" }
    },
    "review": {
      "defaultEffort": "medium",
      "defaultScope": "uncommitted",
      "gate": { "blockOnError": false },
      "fix": { "enabled": true }
    }
    ```
11. **命令三入口一致**：`BUILTIN_SLASH_COMMANDS`（`slash_commands.rs:114`，25 → 31 条）注册、交互式 `dispatch_submit`（`commands/mod.rs:881`）、print 模式 `try_panel_command` 旁新增 `try_integration_command`（`print_mode.rs:716`）。统一由一个 `kiana-session` 的集成命令处理器返回 `Output(text)` / `Prompt(text)`，两个前端只负责展示或转交正常输入路径。

### 明确不做（边界）

| 不做 | 理由 |
|---|---|
| VS Code / JetBrains 插件本体（TypeScript 侧） | Kiana 仓库没有插件工程；本 WP 只消费锁文件与 MCP HTTP 协议。gemini/qwen companion 仅作协议语义参考。 |
| WebSocket 传输的 IDE 连接 | `startup.rs:124-131` 已明确拒绝并给文案；实现 WS 需要新的传输层与重连语义，另立工作包。 |
| 提示词模板里的 `!`cmd`` shell 插值（`promptShellExecution.ts`） | 这是 Claude Code 的模板执行机制，Kiana 的 `expand_prompt_template` 刻意没有执行层；引入等于在提示词里开一条绕过权限的 shell 通道。`/commit`/`/pr`/`/security-review` 用**原生 git runner**取上下文。 |
| `at_mentioned` 插入交互输入框 | 需要在 TUI 输入框里做文本插入与光标定位，属 WP15；本 WP 只保留通知路由的扩展位（`route_ide_notification`）。 |
| LSP / 语言服务器管理、`/terminal-setup` | 审计列为非目标；`ide_diagnostics` 走 IDE 而不是自建 LSP。 |
| GitHub App / Actions / GitLab / Slack / 云端集成 | `integrations` 命名空间整体不做；本 WP 只做本地 git + `gh` CLI 协作。 |
| PR 行内评论（`/review --comment`） | 需要 GitHub API token 管理与评论定位，超出本地命令范围；`/review` 只输出与落盘。 |
| `apply_patch` 接入 openDiff | `ApplyPatchToolOptions`（`crates/kiana-tools/src/apply_patch.rs:326`）与 edit/write 是两套执行器，且一次 patch 涉及多文件；接线成本高、语义不清（多文件逐个确认？），本 WP 明确不接。 |
| 新增内置 `ToolName` | `ToolName` 8 个值保持不动（`kiana-tools/src/index.rs:160,642`）；`ide_diagnostics`/`git_status`/`git_diff` 是 host extension 工具（`InlineExtension::Named`）。 |
| `/worktree enter` 与 `--worktree` CLI 参数（切换主会话 cwd） | `SessionManager.cwd` 构造期不可变（WP05 才引入可变 cwd 单元）；本 WP 只创建/列出/删除，切换依赖 WP05，见依赖表。 |
| 主会话 `/commit --amend`、`--no-verify` 等危险捷径 | Claude Code 的 Git Safety Protocol 明确禁止；命令层直接拒绝并提示。 |
| 会话文件持久化 IDE/git 状态 | IDE 连接是进程态，git 快照是会话启动态；写入会话文件会改变 resume 语义且无收益。 |
| 自动安装/启用 IDE 扩展（`maybeInstallIDEExtension`） | 涉及编辑器插件市场与用户目录写操作，按“不做插件本体”一并排除。 |

## 现状（证据）

### 1. IDE：连接是进程级 OnceLock，会话完全拿不到

- `crates/kiana-coding-agent/src/ide/startup.rs:35` `static CONNECTION: OnceLock<Option<IdeConnection>>`；`:43 install_connection` 只能设置一次（重复调用被忽略），`:48 global_connection` 只读；**没有 disconnect/reconnect**。
- `:111 connect_for_workspace` / `:118 connect_in`：清理过期锁文件 → 发现 → 拒绝 ws → 建 `HttpIdeTransport`（通知 sink 指向 `route_ide_notification`）→ `McpIdeClient::initialize`。`:53 route_ide_notification` **只处理** `ide/diffAccepted`/`ide/diffRejected`。
- `crates/kiana-coding-agent/src/app.rs:866-895`（启动步骤 43）：gate 是 `!offline_mode && ide_startup_enabled()`（`app.rs:2825` 读 `KIANA_IDE`），连接 `session_cwd`，发一次 `IdeContext{trust, ..}` 的 `send_context_update`（失败仅 warning），然后 `install_connection(Some(connection))`。**此后整个会话不再发 `contextUpdate`**。
- `ide/startup.rs:103 IdeConnection::open_diff` 在生产代码中**无调用方**（全仓 grep 仅测试）；`crates/kiana-coding-agent/src/ide/` 只有 `mod.rs`/`lockfile.rs`/`protocol.rs`/`startup.rs`，没有 runtime、没有工具。
- 结论：连接生命周期、逐轮上下文、差异确认、诊断读取四件事在会话侧**全部缺失**，且 `OnceLock` 的“只能连一次”与会话早于连接创建的时序（`app.rs:648` < `app.rs:866`）要求改成**可后填的共享句柄**。

### 2. IDE 协议层已够用：contextUpdate / openDiff / DiffBroker / 通用 request

- `crates/kiana-coding-agent/src/ide/protocol.rs`：`MAX_CONTEXT_FILES = 10`（`:39`）、`MAX_CONTEXT_BYTES = 16 * 1024`（`:41`）；`IdeError`（`:45-61`）含 `NotConnected`/`Transport`/`InvalidResponse`/`Timeout(u64)`/`ReadOnlyDiff`（`:60`，后者文案 “read-only diff is not supported; refusing to write without user confirmation”）；`Position`（`:66`，0-based line + UTF-16 character）与 `Selection`（`:76`）。
- `build_context_update`（`:138`）：≤10 文件、内容从 8 KiB 起逐次减半、丢尾部文件、置 `truncated`。
- `IdeTransport` trait（`:210`，`request` 在 `:212`）→ `HttpIdeTransport`（`:229`，`with_endpoint:249`、`with_notification_sink:268`、`request:314`）；`McpIdeClient`（`:424`，`initialize:439`、`send_context_update:463`）。
- `DiffRequest`（`:490`）`{id,path,old_content,new_content,read_only}`；`DiffOutcome`（`:505`）`Accepted{content}`/`Rejected`；`DiffBroker`（`:517`，`register:528`、`resolve_accepted:538`、`resolve_rejected:551`、`cancel`）；`open_diff`（`:568`）：`read_only` → 立即 `IdeError::ReadOnlyDiff`（**不发请求**），否则 `transport.request("ide/openDiff", params, Duration::from_secs(300))`；`interpret_diff_response`（`:611`）处理 `{accepted,content}` / `{rejected:true}` / `pending`→None；`IdeError::Timeout` 文案为 `IDE request timed out after {0} ms`（`:56`）。
- `IdeContext`（`:100`）与 `ContextUpdatePayload`（`:119`）**已含** `selection: Option<Selection>`（`:111`/`:130`），`build_context_update` 会透传（`:149`）——缺的只是“谁来填”和通知路由，不是字段。
- `McpIdeClient::initialize`（`:439`）的 MCP 握手超时**写死** `Duration::from_secs(10)`（`:452`），`ide.initializeTimeoutMs` 需要把它参数化。
- **硬约束 #3 偏差（本 WP 触碰即修）**：协议流序列化目前直接用 `serde_json`：`protocol.rs:468`/`:481`（contextUpdate payload 的 `to_value`）、`:577`（openDiff params），`post` 的实际请求体 `:292`（`serde_json::to_vec`，所有 `json!` 信封也经它发出去），以及 `build_context_update` 里用来量 `MAX_CONTEXT_BYTES` 的三处 `to_vec`（`:153`/`:168`/`:182`——不一起迁则“发送体字节”与“上限判定字节”两套格式，截断结果不稳定）。`kiana-json` 已是 `kiana-coding-agent` 的依赖（`Cargo.toml:22`），迁到 `kiana_json::stringify`/`sort_js_keys` 不需要新增依赖；新发的 `ide/getDiagnostics` 从第一天就走 `kiana_json`。
- 结论：`ide/getDiagnostics` 可以复用**通用 `request`**；需要新增的是 runtime 状态机、通知路由扩展、以及把 `open_diff` 接到工具执行上。

### 3. lockfile 发现/清理：代码与文档不一致

- `crates/kiana-coding-agent/src/ide/lockfile.rs:62` `IdeLockfile` 字段：`workspacePath`/`workspaceFolders`/`port`/`authToken`/`ppid`/`pid`/`ideName`/`transport`/`runningInWindows`；`parse` 兼容“旧格式：每行一个 workspace 路径”（模块内注释与实现）。
- `:205 discover_ides` **只返回“存活 + workspace 匹配”的条目**（`ide_is_connectable` 在 `:258`：无 pid 一律视为不可连接），按锁文件 mtime 从新到旧排序；`:232 cleanup_stale_locks(base_dir, _workspace)`——**忽略 workspace 参数**，只清理无法解析/死 pid 的锁文件，保留无 pid 的（`workspace_matches:269` 只用于匹配，`process_is_alive:283/:297`）。
- `docs/guide/ide.md:27` 声称清理会删除“与当前 workspace 不匹配”的锁文件；`:91-100`/`:97`/`:100` 的清理行为与警告，`:170`（“`IdeConnection::open_diff` 没有生产调用点”）、`:176`/`:193`（openDiff 未接入工具）、`:174`（只在启动时连接一次）、`:175`（没有持续上下文推送）、`:181`（没有 settings 键）、`:32`（连接存进程级 `OnceLock`）、`:3`（“只完成了哪些接线”）——与本 WP 落地后的真实行为**都会变化**，属于必须修的文档漂移（见 DoD）。
- 结论：`/ide status` **不能只用 `discover_ides`**（它会把 stale、别的 workspace、无 pid 的锁文件全部滤掉，正好是状态命令要报告的对象）；需要新增一个 `scan_lockfiles`（全部可解析条目 + `alive`/`workspace_matches` 标记，顺序与 `discover_ides` 一致的 mtime desc）。连接仍用 `discover_ides`；清理语义按代码现状（只清死 pid/坏文件），文档对齐代码而不是反过来改代码（改代码会误删别的项目的活锁文件，`ide.md:100` 已经警告过）。

### 4. 命令注册：三套入口，五个命令都不存在

- `crates/kiana-core/src/slash_commands.rs:114` `BUILTIN_SLASH_COMMANDS`（`LazyLock<Vec<BuiltinSlashCommand>>`），**恰好 25 条**且测试断言顺序：settings, model, tree, thinking, scoped-models, export, import, share, bug, copy, name, session, diff, changelog, hotkeys, fork, clone, trust, login, logout, new, compact, resume, reload, quit；**没有 ide/review/commit/pr/worktree/security-review**。
- `crates/kiana-session/src/panel_commands.rs:66` `PanelCommandInfo{name,description,argument_hint,tui}`；`PANEL_COMMANDS` = permissions/tasks/work/restore，`:125 is_panel_command_text`，`:143 execute_headless`；注册约束是**不得与 `BUILTIN_SLASH_COMMANDS` 或扩展命令（mcp/llama）重名**。
- `crates/kiana-interactive/src/interactive_mode/commands/panels.rs:61-63`：面板命令统一经 `handle_text_command` → `execute_headless`。
- `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881 dispatch_submit` 是交互式总入口；`/diff` 分支在 **`:1008-1022`**（`text == "/diff" || starts_with("/diff ")`，`slice_chars(text,5)` → `handle_diff_command(path_filter)`），流式期间用 `StreamingBehavior::Steer`，普通路径走 `on_input_callback`/`pending_user_inputs`。
- `crates/kiana-rpc-print/src/print_mode.rs:716 try_panel_command`（仅 `PrintOutputMode::Text` + `is_panel_command_text`，调 `execute_headless` 并原样输出）。
- 结论：新增命令要同时改**静态清单 + 交互分支 + print 分支**，且不能在 `dispatch_submit` 里复制逻辑——需要一个与前端无关的 `IntegrationCommandOutcome` 处理器。

### 5. 提示词模板不能执行 shell → /commit /pr 只能原生构建

- `crates/kiana-session/src/agent_session/run.rs:81` 只做 `expand_prompt_template`（参数替换）；`:91` 才是 `user_prompt_submit_hook`；模板系统没有 `!`cmd`` 执行层（全仓无 `executeShellCommandsInPrompt` 等价物）。
- Claude Code 的 `/commit`、`/commit-push-pr`、`/security-review` 全靠 `promptShellExecution.ts:69` 把 `!`git status`` 等命令替换成实际输出。**直接抄提示词而不抄执行层会得到字面量 `!`git status``**，模型会把它当命令示例而不是上下文。
- 结论：`/commit`/`/pr`/`/security-review` 必须是**原生提示构建器**：命令处理时用 git runner 取上下文，拼成完整提示文本再交给正常 prompt 路径（`session.prompt`），从而保留 hook/权限/流式语义。

### 6. 系统提示词：custom sections 是唯一无痛注入点

- `crates/kiana-resources/src/system_prompt.rs:124 normalize_build_system_prompt_options`（默认 `selected_tools = [read,bash,edit,write]`，`sections` 自定义段，`cwd` 透传）；`:316 build_system_prompt_sections` 校验段名 `^[a-z][a-z0-9_-]*$`、拒绝 `preamble`，构建 tools/rules/docs/project_context/skills，**`:454` 插入 `cwd`**；自定义 `sections` **最后合并**（新键追加、同名覆盖内容但保位置；空值丢弃；非 preamble 段渲染为 `<name>\n...\n</name>`）。
- `crates/kiana-session/src/agent_session/tool_loadout.rs:368 rebuild_system_prompt` 构造 `let mut sections = IndexMap::new();`（skills/memory/output_language），`:429` 调 `normalize_build_system_prompt_options` 并缓存 `base_system_prompt_options`；`:447 prepare_prompt_and_tool_loadout`（逐轮，同步）克隆 options、应用 loadout、重建 skills 进 `options.sections`、取 previous sections、`:474 build_system_prompt_sections`、`:489 diff_system_prompt_sections`。
- 结论：注入 `git_status` 段**不需要改 kiana-resources**——在 `Core` 里保存会话启动时的 git 快照文本，`rebuild_system_prompt` 把 `sections["git_status"]` 塞进去即可，且因自定义段最后合并，它会出现在 `</cwd>` 之后。

### 7. git：footer/diff/checkpoint/worktree 已有，但没有共享 runner 与模型可见入口

- `crates/kiana-resources/src/footer_data_provider.rs:78 find_git_paths(cwd)`（处理 `.git` 文件/gitdir/commondir）；`:586 resolve_git_branch_sync_at`、`:606 resolve_git_branch_async_at`（500 ms 去抖）——**仅 UI footer 使用，不进提示词**。
- `crates/kiana-interactive/src/interactive_mode/commands/diff.rs`：`collect_session_diff_with_runner:197`、`DiffFile:108`、`SessionDiff:139`、`handle_diff_command:321`、`resolve_baseline:665`、`collect_session_diff_async:905`、`run_git_bounded:925`（`GIT_OPTIONAL_LOCKS=0`、`GIT_TERMINAL_PROMPT=0`、`GIT_PAGER=cat`、`LC_ALL=C` 的 bounded 调用）。
- 私有 checkpoint + `/restore`（continuity 门控、默认关闭）；子代理 worktree 隔离 `subagent/isolation.rs:76 IsolationMode`、`:301 IsolatedWorkspace`、`:372 workspace_has_changes`、`:409 create_workspace`（`git worktree add --detach`，状态目录 `<root>/.kiana/subagents`，ownership 记录，拒绝未出生 HEAD、拒绝符号链接状态路径）。
- 结论：git 调用点分散在 interactive（`/diff`）、resources（footer）、session（isolation）三处，**没有可被工具/命令/提示词共用的 runner**；`git_status`/`git_diff` 工具与提示词段都依赖一个稳定的、可注入 fake 的 runner。

### 8. review：gate 与 reviewer agent 已存在，缺手动入口与持久化入口

- `crates/kiana-session/src/subagent/stages.rs:28 REVIEW_RECORD_VERSION = 1`；`:37 ReviewGateSummary`；`artifact_schema(ReviewFindings)`（items 必填 `severity ∈ [info,warning,error]` + `summary`，可选 `file`、`line`）；`:281 review_findings_from_output`；`:327 review_path`（`<cwd>/.kiana/reviews/<session-key>/<workId>/<run-key>/<stage-key>/review.json`）；`:464 persist_review`（`{version,workId,runId,stage,writtenAtMs,findings}` 经 `kiana_json::stringify` + `normalize_numbers`，tmp+rename；严格加载；拒绝符号链接状态目录）。
- `crates/kiana-session/src/agent_session/work_stages.rs:274` 调 `review_findings_from_output`、`:282 review_gate.observe`、`:283 persist_review`；`:523-531` 终态翻转（`review_gate.blocks()` 且 Completed → `SubagentTerminalState::failed(review_gate.blocking_message())`）。
- `crates/kiana-session/src/agent_definition/mod.rs:1272 REVIEWER_AGENT_NAME`：内置 reviewer 只带 read/ls/grep/find，`PermissionMode::ReadOnly`，`omit_claude_md: true`（测试 `:1766-1771` 断言无 write/bash）。
- 结论：review 的**判定/记录/翻转**都已存在，缺的是“手动触发一次 review”“把 diff 喂给 reviewer（它没有 bash）”“把 findings 落盘”的会话级入口。

### 9. 工具扩展：host tool 模式现成

- `crates/kiana-coding-agent/src/web/tools.rs:38 web_tools_extension()` 注册 `web_search`/`web_fetch` 为 `InlineExtension::Named{name:"web-tools", hidden:Some(true)}`；`default_active: Some(search_api_key_configured())`（`:128`）、`web_fetch: Some(true)`（`:168`）；`WebFetchExecutor` 实现 `ToolDefinitionExecute`（`:268`）：`Box::pin(async move { ... AgentToolResult<Value> })`。
- `crates/kiana-ext-api/src/tool_types.rs:363 ToolDefinitionExecute`（`execute(tool_call_id, params, signal: Option<&CancellationToken>, on_update, ctx) -> BoxFuture<...>`）；`:396 ToolDefinition`（含 `default_active`，`:448 execute: Arc<dyn ToolDefinitionExecute>`）；`:430-434` 文档：激活 = `is_declarable(exposure) && default_active.unwrap_or(true)`。
- 会话创建时 `build_runtime(..., include_all_extension_tools = true)`（`agent_session/session_init.rs:56`，相对 `crates/kiana-session/src/`），`refresh_tool_registry` 的扩展分支（`crates/kiana-session/src/agent_session/tool_registry.rs:251` 起的 `include_all_extension_tools` 分桶）会激活 `is_activated_on_registration` 的扩展工具。
- 结论：新增三个工具**不需要动 `kiana-tools` 的内置工具集**，只需在 coding-agent 里新建一个 `InlineExtension::Named` 工厂，并按 `web_tools_extension` 的结构捕获 `Arc<dyn IdeIntegration>` / `GitRunner`。

### 10. 会话创建漏斗与时序：session 先于 IDE 连接创建

- `crates/kiana-session/src/sdk.rs:179-215 CreateAgentSessionOptions` 是唯一 SDK 入口（cwd/agent_dir/model/no_tools/tools/exclude_tools/custom_tools/...）；`:793-822` `AgentSession::new(AgentSessionConfig{...})` 是**唯一生产构造点**；`AgentSessionConfig`（`agent_session/types.rs:670`）没有 ide/git 字段。
- `crates/kiana-session/src/agent_session_services.rs:159 CreateAgentSessionServicesOptions`、`:181 CreateAgentSessionFromServicesOptions`、`:458 create_agent_session_from_services` 用 `..Default::default()` 透传。
- `crates/kiana-session/src/agent_session/core_init.rs:7 Core::new(config, ...)` 解构 `AgentSessionConfig`（新字段必须在此处登记）。
- `crates/kiana-coding-agent/src/app.rs:238-242` 扩展工厂（`builtin_extensions()` + `web_tools_extension()` + caller factories）；`:648 create_agent_session_runtime(...)` 创建会话；`:2041 CreateRuntimeCaptures` / `:2057 create_runtime_factory` / `:2216 create_agent_session_services` / `:2362 create_agent_session_from_services`。
- 结论：IDE 句柄必须在**会话创建之前**（扩展工厂/服务构建阶段）建好并注入；`app.rs:866` 的连接只是往这个句柄里“填值”。git 快照同理，在 `create_runtime_factory` 里算好后经 `CreateAgentSessionOptions` 传入。

### 11. settings：三个命名空间都不存在

- `crates/kiana-config/src/settings/schema.rs:97 settings_object!`；`SettingsInput:839` / `Settings:913`；`crates/kiana-config/src/settings/strict.rs:292` 把 `continuity`、`cron` 当 `FieldSchema::any()`；**没有 `ide`/`git`/`review`/`integrations` 键**。
- `crates/kiana-config/src/settings/tools.rs:32 DEFAULT_TOOL_NAMES`（7 个）。
- 结论：三个对象都要同时进 `SettingsInput`/`Settings`/`known_keys`/`strict`/`validate_settings_schema`，否则 managed settings 会报未知键。

### 12. 测试与兼容面

- 命令清单顺序有测试断言（`slash_commands.rs` 内测试）；`/diff` 分支行为有交互测试。
- `docs/guide/ide.md` 与 `lockfile.rs:232`、`startup.rs:103` 的漂移见第 3 节。
- `crates/kiana-coding-agent/src/cli/args.rs:879` 的 Environment Variables 帮助**没有** `KIANA_IDE`/`KIANA_IDE_DIR`。
- 既有 `review.json` v1 记录、旧 settings（无新键）、旧 session 文件、旧格式 lockfile 都必须保持可读。

## 可抄来源（表格）

> 许可按各仓库 LICENSE 文件原文记录：ClaudeCode 目录无 LICENSE/LICENSE.md → “无”；codex、gemini-cli、qwen-code 均为 Apache-2.0；oh-my-pi（crate `omp-vcs`）为 MIT（`oh-my-pi/LICENSE`，Copyright (c) 2025 Mario Zechner / 2025-2026 Can Bölük / 2026 Stencil Labs, Inc.）。用户已明确不做许可过滤。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/context.ts:20,36-111,85-89,96-103` | 无 | `getGitStatus`：并行取 branch/defaultBranch/`git --no-optional-locks status --short`/`log --oneline -n 5`/`user.name`；**仅 status 段** 2000 字符截断与固定提示语（头部/提交不截）；输出标题 “This is the git status at the start of the conversation…/Current branch/Main branch (usually the base for PRs)/Git user/Status/Recent commits” | 逐字采用文案与截断语（唯一改写：`BashTool` → `bash`，Kiana 的工具名是 `bash`，见 `ToolName::as_str`）；命令改走 Kiana 的 bounded git runner；`(clean)` 分支、空 branch 处理照抄；不抄环境变量开关（用 settings） | `crates/kiana-session/src/integrations/git/status.rs`（新）、`git_status` 工具、系统提示段 |
| `ClaudeCode/src/utils/attribution.ts:52-98` | 无 | `getAttributionTexts()`：commit/PR 默认文案、settings 覆盖、废弃 `includeCoAuthoredBy === false` 双清空 | 只抄**优先级顺序**与“两段独立”结构；默认文案由 Q1 决定（当前默认空），不做 remote session URL 分支 | `kiana-config` 的 `GitAttributionSettings`、`/commit`/`/pr` 提示构建 |
| `ClaudeCode/src/utils/settings/types.ts:337-375`、`utils/gitSettings.ts:13-18` | 无 | `attribution` 对象 schema 与 `includeCoAuthoredBy` 兼容；`shouldIncludeGitInstructions()` 开关 | 对象形状照抄（`commit`/`pr` 可空字符串）；不引入废弃键（Kiana 没有历史包袱），只保留“关闭 = 空串”语义 | `crates/kiana-config/src/settings/integrations.rs`（新） |
| `ClaudeCode/src/services/diagnosticTracking.ts:12-28,135-182,188-283,285-294,352-380,385` | 无 | `Diagnostic`/`DiagnosticFile` 类型；编辑前基线抓取；`getDiagnostics` 全量后与基线 diff；`parseDiagnosticResult`；`formatDiagnosticsSummary` 的 `  ✗ [Line L:C] message [code] (source)` 与 4000 字符截断；severity 符号 | 类型与格式化逐字采用（符号用 ASCII 兜底，见 Q7）；`_claude_fs_right:` 前缀分支**不抄**（Kiana 协议不产出该 URI）；基线 diff 作为可选增强，先只做“当前诊断摘要” | `crates/kiana-coding-agent/src/ide/diagnostics.rs`（新）、`ide_diagnostics` 工具 |
| `ClaudeCode/src/services/mcp/client.ts:568` | 无 | `ALLOWED_IDE_TOOLS = ['mcp__ide__executeCode','mcp__ide__getDiagnostics']`（只暴露白名单） | 只抄“IDE 工具必须白名单”的原则：Kiana 只暴露 `ide_diagnostics`，**不**提供 `executeCode` | `ide_diagnostics` 工具定义 |
| `ClaudeCode/src/hooks/useIdeSelection.ts:15-22,32-53,59-134`、`hooks/useIdeAtMentioned.ts:16-75` | 无 | `selection_changed` 通知参数 `{selection:{start:{line,character},end} 或 null,text?,filePath?}`；`at_mentioned` 参数 `{filePath,lineStart?,lineEnd?}` 且 0-based→1-based | 照抄 `selection_changed` 结构与 null 语义；`at_mentioned` 只登记“不实现”（本 WP 无 UI 插入点）；1-based 转换放在展示/提示层，协议层保持 0-based | `route_ide_notification` 扩展、`IdeContext.selection` |
| `ClaudeCode/src/hooks/useDiffInIDE.ts:285` | 无 | `openDiff` RPC 调用与接受/拒绝后的结果回传流程 | Kiana 的 `DiffBroker`+`open_diff` 已覆盖状态机；只对照“请求参数与结果形状”确认字段名兼容（`path/oldContent/newContent/readOnly` ↔ Kiana camelCase） | `ide/protocol.rs:490-628`（核对，不重写） |
| `ClaudeCode/src/utils/ide.ts:298,522,626,664,852,1154,1179` | 无 | 锁文件排序、过期清理、可用 IDE 查找、`detectIDEs`、扩展安装检测、运行中 IDE 检测、连接名 | 只抄**排序与展示**（按端口/修改时间稳定排序、`ideName` 兜底 `Unknown IDE`）；清理逻辑保持 Kiana 现状（见现状 3）；安装检测不抄 | `/ide status` 的发现列表、`lockfile.rs` 的排序辅助 |
| `ClaudeCode/src/commands/ide/index.ts:1-11`、`commands/ide/ide.tsx:25,107,436,473` | 无 | `/ide` 命令元数据（local-jsx、`[open]` 提示）与 IDEScreen 的“可用/不可用 IDE + 自动连接对话框” | 只抄状态分区（Connected / Available / Not detected）与文案层级；Kiana 输出纯文本，不抄 React 组件 | `/ide` 子命令输出格式 |
| `ClaudeCode/src/commands/commit.ts:6-10,20-25,27-34,36-54,57-90` | 无 | `/commit` 的 `allowedTools`（仅 `git add/status/commit`）、上下文四件套、Git Safety Protocol 六条、HEREDOC 提交配方与 attribution 插入 | 提示词正文**逐字采用**（安全条款尤其）；`allowedTools` 映射成 Kiana 的工具过滤（命令构建时给 `allowed_tool_names` 或提示内声明），上下文改由原生 runner 填充；`progressMessage` 映射为命令状态行 | `crates/kiana-session/src/integrations/commands/commit.rs`（新） |
| `ClaudeCode/src/commands/commit-push-pr.ts:10-24,57-105` | 无 | `/pr`：`gh` 许可工具清单、`SAFEUSER`/`USER`（`process.env`，不执行 `whoami`）、`${defaultBranch}...HEAD` diff、`gh pr view --json number`、分支命名 `<user>/feature-name`、PR 正文 heredoc（Summary/Test plan/Changelog/attribution）、标题 <70 字符、返回 PR URL | 提示词逐字采用；`gh auth status` 复用 `session_share.rs:594` 的检测；不抄 Slack/ToolSearch 工具；`gh pr edit` 与 `gh pr create` 二选一逻辑保留 | `integrations/commands/pr.rs`（新） |
| `ClaudeCode/src/commands/review.ts:9-31,33-43` | 无 | `/review` 的 gh 拉取流程（无编号→`gh pr list`；有编号→`view`+`diff`）与输出结构（Overview/Code quality/Specific suggestions/Risks） | **gh 依赖降级**：Kiana 的 `/review` 默认 review 本地 diff（不依赖 gh、不依赖网络）；仅当用户显式给 PR 编号且 gh 可用时走 PR 分支；输出结构照抄 | `integrations/commands/review.rs`、review rubric |
| `ClaudeCode/src/commands/security-review.ts:6-196` | 无 | 安全 review 的 markdown 模板（`:6` 起，含 frontmatter）：`!`git status/diff/log`` 上下文、高置信可利用、>80% 误报抑制、排除项（DoS/磁盘密钥/限流）、五类漏洞、严重度与置信度分级、Phase 1-3 流程、allowed-tools 清单 | 指令正文逐字采用；把所有 `!`cmd`` 换成“命令输出已嵌入下方”的段落并由 runner 填充；工具白名单改映射为 reviewer 的只读工具集（read/ls/grep/find），**不给 bash** | `kiana-resources/src/prompts/security_review.md`（新模板，仅静态正文）+ `integrations/commands/security_review.rs` |
| `ClaudeCode/src/utils/promptShellExecution.ts:49,56,69,98,110,167` | 无 | `!`cmd`` 的解析（`INLINE_PATTERN`/`BLOCK_PATTERN`）、权限检查、`MalformedCommandError`、错误格式化 | **只作反例**：用于 AC10 断言“提示文本不含 `!``…`` ` 形态”，不实现执行层 | 测试断言、`security_review` 提示构建 |
| `ClaudeCode/src/tools/EnterWorktreeTool/EnterWorktreeTool.ts:25-46,92-95,114-116`（+同目录 `prompt.ts`） | 无 | worktree 工具：`{name?}` schema、`createWorktreeForSession`、`process.chdir` + `setCwd`、返回 `{worktreePath,worktreeBranch?,message}`、提示里“仅当用户明确说 worktree” | 抄 schema 与“名称可选→自动 slug”的行为；**不抄 chdir**（Kiana 主会话 cwd 不可变）；输出结构照抄 | `/worktree create` 的返回格式、`git_worktree` 提示片段 |
| `ClaudeCode/src/utils/worktree.ts:48-49,66,140,204-205,221,702,780,813,902,1058,1144` | 无 | slug 校验正则 `^[a-zA-Z0-9._-]+$`（`:48`，≤64 在 `:49`）、`validateWorktreeSlug`（`:66`，允许 `/` 分段嵌套）、`WorktreeSession`、`.claude/worktrees` 布局、分支名生成、创建/保留/清理、agent worktree、陈旧清理、`hasWorktreeChanges` | slug 字符白名单与 64 长度逐字采用；**但不抄分段嵌套**：Kiana 用单段 slug，含 `/` 直接拒绝（与来源的“每段独立校验”不同，见 AC13）；目录改 `<repo>/.kiana/worktrees`；生命周期复用 Kiana `create_workspace`/ownership 记录；分支名用 settings 的 `branchPrefix` | `integrations/worktree.rs`（新）、`/worktree` 命令 |
| `codex/codex-rs/prompts/src/review_request.rs:9,21,59-99` | Apache-2.0 | `ReviewTarget` → 模板选择（rubric / uncommitted / base branch / commit / custom）与 `{{base_branch}}`/`{{merge_base_sha}}` 替换 | 照抄“目标→提示模板”的映射与占位符替换；Kiana 的 scope 枚举与之对齐（`uncommitted`/`base:`/`commit:`/`path:`） | `integrations/review/prompt.rs` |
| `codex/codex-rs/prompts/templates/review/rubric.md:36-87` | Apache-2.0 | review rubric：只报可操作问题、去重、`[P0]-[P3]` 优先级、overall correctness、JSON findings schema（`title/body/confidence_score/priority/code_location/…`） | rubric 正文采用；**输出 schema 改成 Kiana `ReviewFindings`**（severity info/warning/error + summary + file/line），P0/P1→error、P2→warning、P3→info，见 AC09 | `kiana-session/src/integrations/review/rubric.md`（新） |
| `codex/codex-rs/core/src/tasks/review.rs:98-192` | Apache-2.0 | review 子会话：`WebSearchMode::Disabled`、`base_instructions = REVIEW_PROMPT`、approval `Never`、事件处理与最终输出解析 | 抄“review 子代理配置”：reviewer 用只读权限 + 禁网 + 不弹审批；Kiana 已有 `spawn_named_subagent` + reviewer 定义，只需补禁网（若有开关）与输出解析 | `integrations/review/mod.rs`、`spawn_named_subagent` 调用点 |
| `codex/codex-rs/protocol/src/review_format.rs:14,23,64` | Apache-2.0 | `format_review_findings_block`、`render_review_output_text`、fallback 文案 | 抄“解析失败也有可读输出”的兜底；格式改成 Kiana 文本（severity + 文件:行 + summary） | `integrations/review/output.rs` |
| `codex/codex-rs/git-utils/src/git_process.rs:1-97` | Apache-2.0 | `spawn_git_command`：环境擦洗、`process_group(0)`、`kill_on_drop(true)`、stdin null、piped；`KillGitProcessTreeOnDrop`；`wait_for_git_command_with_timeout_output`（timeout + kill 进程组） | **首选 Rust 结构参考**；照抄进程组/超时/回收；env 擦洗在 Kiana 侧保留 `GIT_*` 必要项并追加 `GIT_OPTIONAL_LOCKS=0`/`GIT_TERMINAL_PROMPT=0`/`GIT_PAGER=cat`/`LC_ALL=C`（与 `diff.rs:925` 一致）；接入 `CancellationToken` | `crates/kiana-session/src/integrations/git/process.rs`（新） |
| `codex/codex-rs/git-utils/src/status.rs:1-228` | Apache-2.0 | `GitWorktreeStatus{head_commit_hash,has_changes}`；`git status --porcelain=v2 --branch --no-ahead-behind --ignore-submodules=dirty`；fsmonitor 覆盖；在途请求去重（`WeakShared`）；`MAX_PROBE_DIRECTORIES` 探测 | 抄 porcelain=v2 解析与 in-flight 去重（用 `Arc`+`OnceCell`/`Mutex<HashMap>`，不引入 `WeakShared` 依赖）；探测目录上限保留 | `integrations/git/status.rs` |
| `codex/codex-rs/git-utils/src/worktree.rs:1-178` | Apache-2.0 | `RepositoryIdentity{common_dir,relative_cwd,primary_root}`；校验 `.git` 目录/文件、gitdir 反链、commondir、worktrees 注册、拒绝符号链接；**不执行 git** | 直接采用纯文件系统判定（比 `find_git_paths` 更严）；与 `footer_data_provider.rs:78` 二选一：新 runner 用 codex 版，footer 不动 | `integrations/git/repo.rs`（新） |
| `codex/codex-rs/git-utils/src/info.rs:85,280,486,814` | Apache-2.0 | `collect_git_info`、`recent_commits`（`%H\x1f%ct\x1f%s` NUL/分隔解析）、`default_branch_name`（含 origin/HEAD 回退）、`current_branch_name` | 抄默认分支解析顺序与 `recent_commits` 字段分隔；Kiana 侧用 `git log -n N --pretty=format:%s` 即可（`git_status` 只要 oneline） | `integrations/git/info.rs` |
| `codex/codex-rs/git-utils/src/branch.rs:15`（`merge_base_with_head`） | Apache-2.0 | `git merge-base` 计算 base branch 与 HEAD 的分叉点 | `/review --scope base:<ref>` 的 `ref...HEAD` 语义直接复用（git 自身即支持三点 diff，可不调 merge-base；保留函数用于“diff 失败时给出解释”） | `integrations/git/info.rs` |
| `oh-my-pi/crates/vcs/src/git/cli.rs:48,193-222,242-244,256-331,387-430` | MIT | `omp-vcs` 的 bounded git 子进程：`OUTPUT_LIMIT_BYTES = 8 MiB`（`:48`）；`apply_env` 擦洗 `GIT_DIR`/`GIT_COMMON_DIR`/`GIT_WORK_TREE`/`GIT_INDEX_FILE`/`GIT_OBJECT_DIRECTORY`/`GIT_ALTERNATE_OBJECT_DIRECTORIES` 与四个 `GIT_*_PATHSPECS`（`:193-206`），并强制 `GIT_OPTIONAL_LOCKS=0`/`GIT_ASKPASS=true`/`GIT_EDITOR=true`/`GIT_TERMINAL_PROMPT=0`/`SSH_ASKPASS=false`/`LC_MESSAGES=C`（`:214-222`）；`detach_from_terminal` 用 `setsid` 脱离控制终端（`:242-244`）；async `run`（`:256`）与 sync `run_sync_capped`（`:414`）双形态，超时 + 输出上限，非零退出以 `CliOutput` 返回而非抛错 | **比 codex `git_process.rs` 更贴近 Kiana 的 Rust 形态**：Kiana 同时有 async `run_git_bounded`（`diff.rs:925`）与 footer 的 sync 调用；照抄 env 擦洗清单（尤其四个 `GIT_*_PATHSPECS` 与 `GIT_INDEX_FILE`，防继承的 pathspec 模式改变匹配）、`setsid` 脱离终端、输出上限；取消改用 `CancellationToken`（硬约束 #5，非 timeout 轮询） | `crates/kiana-session/src/integrations/git/process.rs`（新） |
| `oh-my-pi/crates/vcs/src/git/read.rs:59,67,283,290` | MIT | `current_branch`（detached HEAD → None）、`default_branch`（`refs/remotes/{origin,upstream}/HEAD` 回退链）、`status_porcelain`/`status_porcelain_capped`（`git status --porcelain`，untracked 模式 + `-z`，子进程失败回落 in-process gitoxide） | 抄 branch 回退顺序与 `-z`；status 仍用 porcelain=v2（与 codex `status.rs` 对齐）；**不抄** in-process gitoxide 回落（Kiana 无 gix 依赖，不新增依赖） | `integrations/git/status.rs` |
| `oh-my-pi/crates/vcs/src/git/mod.rs:108,120` | MIT | `linked_worktree`/`is_linked_worktree`：`git_dir != common_dir && git_dir/commondir` 为文件 → linked worktree，附 `primary_root` | 抄 linked/primary 判别（`/worktree list` 需区分主仓库与链接工作树）；与 codex `worktree.rs` 的 `RepositoryIdentity` 互补：codex 给结构、oh-my-pi 给判别 | `integrations/git/repo.rs` |
| `gemini-cli/packages/vscode-ide-companion/src/ide-server.ts:604-624`、`src/diff-manager.ts:52,84,135,156,181-193` | Apache-2.0 | 插件侧 `openDiff`/`closeDiff` 处理；`DiffManager.showDiff/closeDiff/acceptDiff/cancelDiff` 与 `IdeDiffAccepted/Rejected` 通知 | 只作**协议兼容核对**：确认 Kiana 的 `ide/openDiff` 参数与 `ide/diffAccepted/diffRejected` 通知字段能对接此类插件；不移植插件代码 | `ide/protocol.rs` 字段核对、`docs/guide/ide.md` |
| `qwen-code/packages/vscode-ide-companion/src/ide-server.ts:448`、`src/diff-manager.ts:406-450` | Apache-2.0 | 第二份 companion 实现：`openDiff`、按字符串 key 结算 pending diff、权限请求 id 关联 | 同上，仅交叉验证“pending 是正常中间态”（对应 `interpret_diff_response` 返回 None）与拒绝路径 | `ide/protocol.rs:611` 核对 |

**无可抄源的子项（自写）**：

- `IdeRuntime` 共享句柄 + `dyn IdeIntegration` trait（状态机、连接后填、通知路由扩展）——Claude Code 是单例模块 + MCP client，Kiana 是注入式 trait，结构自写（≤400 行）。
- 逐轮 `ide/contextUpdate` 的调用点（`run.rs` hook 之后）与会话层 `IdeContext` 组装。
- `git_status` 系统提示段的注入（利用 `rebuild_system_prompt` 的 `sections`），以及“会话启动快照”语义的存储。
- `/review` 的 scope→`git diff` → reviewer 子代理的接线、findings→`ReviewFindings` 映射、`review.json` 手动记录路径。
- `/worktree` 命令层（列表/删除/ownership 读取）——`isolation.rs` 已有创建/清理原语，但“主会话命令视角”的目录枚举与错误文案自写。
- 三个 settings 命名空间的 schema/默认值/校验接线。
- `IntegrationCommandOutcome` 与交互/print 两个前端的路由（复用 `panel_commands` 的 `execute_headless` 思路，但需要 `Prompt` 分支）。

## 验收条件

> 约定：所有 `cargo nextest` 命令在 `/home/ctyun/code/kiana` 下执行；测试文件路径相对仓库根；`-E 'test(...)'` 过滤串与测试函数名前缀一致。每条 AC 的“通过判据”至少一个机器可判定断言（退出码 / 精确字符串 / JSON 字段 / 快照字节 / 进程是否存在）。所有新 JSON 落盘/协议输出必须走 `kiana_json`。

### WP20-AC01 `/ide status` 状态报告（已连接 / 未连接 / 发现列表）

- **场景**
  - Given `KIANA_IDE_DIR` 指向临时目录且为空、`IdeRuntime` 未连接；When 执行 `/ide status`；Then 输出首行 `IDE: not connected`，随后 `Available IDEs: none`，退出码 0。
  - Given 目录内有 2 个可解析锁文件（`ideName` 分别为 `VS Code`/`Cursor`，端口 10001/10002，workspacePath 指向当前 cwd，pid 为当前测试进程，mtime 依次递增）；When 执行 `/ide status`；Then `Available IDEs` 下列出两项，**按 mtime 从新到旧**（与 `discover_ides` 一致，不是端口序），`workspace: <path>` 正确，`status: available`。
  - Given 其中一个锁文件 pid 为不存在的高位 pid；Then 该项显示 `status: stale`（必须来自新增的 `scan_lockfiles`：`discover_ides` 会把它滤掉，该断言同时证明 status 走独立扫描），且执行一次 status **不删除**该文件（清理只在 connect/启动路径发生，保持现状 3 的“只清死 pid”语义）。
  - Given 已连接（fake transport 注入成功 initialize）；Then 输出含 `Connected: VS Code`、`port: 10001`、`transport: http`、`protocolVersion: <version>`、`workspace: <path>`、`connectedAtMs: <u64>`、`lastContextUpdateMs: null`。
  - Given `--json`；Then 输出单个 JSON 对象（`kiana_json::stringify` + `sort_js_keys`），字段 `{connected, ide, discovered[]}`，与 insta 快照字节一致。
  - Given 锁文件 `transport: "ws"`；Then 该 IDE 在发现列表里标注 `transport: ws (unsupported)`，但 `/ide status` 本身不报错。
  - Given 锁文件是旧格式（每行一个路径，无 JSON）；Then 能被解析为 workspaceFolders 并列出；该格式无 pid，故 `status: not connectable (no pid)`，文件不被清理。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(ide_status)'`；新增 `crates/kiana-coding-agent/tests/ide_status.rs`：`status_without_ide`、`status_lists_lockfiles_sorted`、`status_marks_stale`、`status_connected_fields`、`status_json_is_stable`、`status_ws_lockfile_reported`、`status_legacy_lockfile`；快照 `crates/kiana-coding-agent/tests/snapshots/ide_status.snap`（`cargo insta review` 后提交）。
- **通过判据** 7 个测试全绿；文本断言用 `lines().nth(n)` 精确匹配；JSON 用例 `assert_eq!(string, include_str!("../tests/fixtures/ide_status.golden.json"))`；`status_marks_stale` 断言目录内文件数不变。

### WP20-AC02 `/ide connect|disconnect|reconnect` 状态机（负例：无锁文件 / 死 pid / ws / 初始化超时）

- **场景**
  - Given 空目录；When `/ide connect`；Then 错误文本含 `No IDE lockfile found`，退出码 1，runtime 仍为 `not connected`。
  - Given 死 pid 锁文件；When `/ide connect`；Then 该文件被删除（`cleanup_stale_locks` 语义），错误同“无锁文件”，且**不发送任何 HTTP 请求**（fake transport 记录请求数为 0）。
  - Given `transport: "ws"` 锁文件；Then 错误含 `WebSocket transport, which is not implemented`（与 `startup.rs:124-131` 文案一致），状态不变。
  - Given 一个 initialize 永不返回的 fake connector 且 `ide.initializeTimeoutMs=200`；When connect；Then ≤2 s 内返回错误含 `timed out after 200 ms`，runtime `not connected`，无后台任务泄漏（`tokio` 任务计数回到基线，用 `JoinSet` 或 `AtomicUsize` 断言）。
  - Given 已连接；When `/ide disconnect`；Then 状态 `not connected`，fake transport 的关闭计数 1；再次 disconnect 为幂等成功（输出 `already disconnected`）。
  - Given 已连接且锁文件端口变更；When `/ide reconnect`；Then 先断旧连接再连新端口；`connectedAtMs` 更新；新旧 transport 都有 `close` 调用。
  - Given connect 被调用两次（并发）；Then 只创建一个 transport（fake connector 的 `connect` 计数 1），第二次返回当前状态。
  - Given `KIANA_IDE=0`（等价 `ide.autoConnect=false`）；When 会话启动；Then **不自动连接**，`/ide status` 显示 `autoConnect: false`，手动 `/ide connect` 仍可用。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(ide_connect)'`；`crates/kiana-coding-agent/tests/ide_connect.rs`（8 个用例）；fake connector 通过 `IdeRuntime::with_connector(Arc<dyn IdeConnector>)` 注入（`#[cfg(test)]` 或 `pub(crate)` 构造器）。
- **通过判据** 8 个测试全绿；错误串用 `contains` 精确子串；并发用例断言 connector 调用计数 `== 1`；超时用例断言 `elapsed < Duration::from_secs(2)`。

### WP20-AC03 逐轮 `ide/contextUpdate` 与选区（含截断/关闭/未连接负例）

- **场景**
  - Given 已连接 + `ide.contextSharing.enabled=true`，fake IDE 先后发 `selection_changed`（`/p/a.rs` 选区 4:2–6:8，然后 `/p/b.rs` 选区 2:1–2:5）；When `session.prompt("hi")`；Then fake transport 恰好收到 1 条 `ide/contextUpdate`，params 的 `openFiles` 为 `[{path:"/p/a.rs"},{path:"/p/b.rs"}]`（最近使用在前，`content` 缺省——`OpenFile.content` 的文档语义就是“编辑器按需读取”，不主动读盘）、`currentFile == "/p/b.rs"`、`selection == {start:{line:2,character:1},end:{line:2,character:5}}`（0-based，与 `Position`:66 一致，协议层不做 +1）、`truncated == false`；且该通知在模型请求之前发出（fake 记录调用顺序）。
  - Given 用户回合被 hook 阻断（`user_prompt_submit_hook` 返回 blocking error）；Then **没有** `contextUpdate`（注入点必须在 hook 通过之后）。
  - Given 连续两轮 prompt；Then 每轮各 1 条（共 2 条），不是只在首轮。
  - Given 发过 15 个不同 `filePath` 的 `selection_changed`；Then `openFiles` 恰好 10 个（最近 10 个），`truncated == true`。
  - Given `selection_changed` 的 `selection: null`；Then 下一次 `contextUpdate` 的 `selection` 缺省（`None`），`currentFile` 保留。
  - Given 直接调用 `build_context_update` 喂 2 个 `content: Some(12 KiB)` 的文件（回归既有裁剪逻辑）；Then 序列化后 ≤16 KiB、至少一个内容被减半、`truncated == true`。
  - Given `contextSharing.enabled=false` 或未连接；Then 0 条通知，prompt 正常完成，无 error（日志最多 1 条 debug/warn）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(ide_context_update)'`；新增 `crates/kiana-session/tests/ide_context_update.rs`：`one_update_per_turn`、`blocked_turn_sends_nothing`、`selection_cache_roundtrip`、`open_files_capped_at_ten`、`selection_null_clears`、`content_budget_regression`、`disabled_sends_nothing`、`disconnected_is_silent`；使用 `FakeIde: IdeIntegration`（记录调用序列）。
- **通过判据** 8 个测试全绿；调用序列断言用 `Vec<&str>` 精确相等；`content_budget_regression` 断言 serialize 后 `<= 16 * 1024`；`blocked_turn_sends_nothing` 断言 fake 的 `send_context_update_calls == 0`。

### WP20-AC04 `ide_diagnostics` 工具（连接 / 未连接 / 畸形返回 / 截断）

- **场景**
  - Given 已连接、fake IDE 返回 `[{uri:"file:///p/a.rs",diagnostics:[{message:"unused",severity:"Warning",range:{start:{line:0,character:0},end:{line:0,character:1}},source:"rustc",code:"dead_code"}]}]`；When 模型调用 `ide_diagnostics {"uri":"file:///p/a.rs"}`；Then 请求参数精确为 `{"uri":"file:///p/a.rs"}`，结果 `details.files[0].diagnostics[0].severity == "Warning"`，`content` 含 `a.rs:` 与 `  ⚠ [Line 1:1] unused [dead_code] (rustc)`（符号按 Q7；此处以快照为准）。
  - Given 调用不带 `uri`；Then 请求参数 `{}`，返回全部文件；文件数 > 20 时截断到 20 并在 `content` 末尾加 `…[truncated]`。
  - Given 未连接；Then 工具返回错误（非 panic），文本含 `IDE not connected` 与“启动带 Kiana/Claude 扩展的 IDE”提示；`success=false`。
  - Given IDE 返回非 JSON 文本 / 非法结构；Then 错误含 `IDE returned invalid diagnostics`，不写任何文件。
  - Given 500 条诊断；Then `content` 恰好 4000 字符（含 `…[truncated]` 后缀），`details.files` 仍完整（结构化数据不截断）。
  - Given `ide.diagnostics.enabled=false`；Then 工具未注册（`ToolRegistry` 查询不到 `ide_diagnostics`），其他工具不受影响。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(ide_diagnostics)'`；`crates/kiana-coding-agent/tests/ide_diagnostics.rs`（6 个）；快照 `tests/snapshots/ide_diagnostics_summary.snap`。
- **通过判据** 6 个测试全绿；请求参数用 `assert_eq!(json, expected)`（`kiana_json` 规范化后）；长度断言 `content.chars().count() == 4000`；未注册断言 `registry.get("ide_diagnostics").is_none()`。

### WP20-AC05 openDiff 接线：接受 / 拒绝 / 降级（负例：read_only、超时、传输错误、apply_patch）

- **场景**
  - Given IDE 已连接、`edit` 工具修改 `a.rs`（old 内容已知），fake IDE 对 `ide/openDiff` 回 `{accepted:true,content:"final"}`；Then 落盘内容为 `final`，工具结果 `success=true`，请求参数含 `path`、`oldContent`、`newContent`、`readOnly=false`。
  - Given fake IDE 回 `{rejected:true}`；Then 文件**内容不变**，工具返回错误文本含 `diff rejected by user`，`success=false`。
  - Given fake IDE 回 `{pending:true}` 后 50 ms 再发 `ide/diffAccepted`（通知路由经 `DiffBroker`）；Then 工具等待并最终落盘 accepted 内容（证明 broker 通知路径生效）。
  - Given `ide.diffTool="native"`；Then **不发送** `ide/openDiff`，走现有权限 + 直接写（文件写入成功）。
  - Given IDE 未连接；Then 同上直接写，无错误。
  - Given `read_only` 请求（`IdeError::ReadOnlyDiff`）；Then presenter 返回 Unavailable → 直接写，且 fake 记录**0 个** `ide/openDiff` 请求。
  - Given `kiana-permissions` 拒绝本次 `edit` 调用；Then **不发送** `ide/openDiff`（0 请求），返回权限拒绝错误，文件内容不变（证明“IDE 接受 diff”不构成权限放行，diff 展示在权限判定之后）。
  - Given IDE 请求超时（测试把超时注入为 100 ms）；Then 100 ms 后降级直接写，工具结果 `success=true`，`details.diffFallback == "timeout"`。
  - Given 传输错误（连接被断开）；Then 降级直接写，`details.diffFallback == "transport"`。
  - Given 新建文件（old 内容为空）且 accepted；Then 落盘 accepted 内容，请求 `oldContent == ""`。
  - Given `apply_patch` 工具修改同一文件；Then 不发送 `ide/openDiff`（0 请求），行为与改动前一致。
- **验证方式** `cargo nextest run -p kiana-tools -E 'test(diff_presenter)'` + `cargo nextest run -p kiana-session -E 'test(open_diff_wiring)'`；新增 `crates/kiana-tools/tests/diff_presenter.rs`（5 个，使用 `FakePresenter`）与 `crates/kiana-session/tests/open_diff_wiring.rs`（6 个，使用 `FakeIde` + 真实 `edit`/`write` 工具执行）。
- **通过判据** 11 个测试全绿；请求计数精确断言（0/1）；文件内容用 `std::fs::read_to_string` 精确相等；`details.diffFallback` 精确枚举字符串；权限拒绝用例断言 `ide/openDiff` 计数 0 且返回错误含 `permission`。

### WP20-AC06 `git_status` / `git_diff` 工具（非 git / 干净 / 截断 / 超时 / 大 diff）

- **场景**
  - Given git 仓库（`main` 分支、1 个未跟踪文件、1 个修改文件、user.name 已设）；When `git_status`；Then `content` 依次含 `Current branch: main`、`Main branch (usually the base for PRs): main`、`Git user: <name>`、`Status:` 下两行、`Recent commits:` 下 5 行；以 `This is the git status at the start of the conversation` 开头。
  - Given 干净仓库；Then `Status:\n(clean)`。
  - Given 1000 个脏文件；Then **只有 `Status:` 段**被截到 2000 字符（来源 `MAX_STATUS_CHARS` 只作用于 `git status --short` 的输出，头部与 `Recent commits` 不截），status 文本后紧跟 `\n... (truncated because it exceeds 2k characters. If you need more information, run "git status" using bash)`，且 `details.truncated == true`；不断言 `content` 总长。
  - Given cwd 不是 git 仓库；Then 工具未注册（`git.statusContext.enabled=true` 但启动时 `RepositoryIdentity` 判定失败）；通过 `/ide` 无关路径调用返回 `Tool not found`。
  - Given 仓库在会话中被删除 `.git`；Then 已有工具调用返回错误 `Not a git repository`，不 panic。
  - Given `git_diff {"scope":"working"}`；Then `content` 是 unified diff（含 `diff --git`、`--- a/`、`+++ b/`），`details.files` 数量与 `git status --porcelain` 一致。
  - Given `{"scope":"staged"}` 且无 staged 变更；Then `content == ""`，`details.truncated == false`，`success=true`。
  - Given `{"scope":"all","path":"src"}`；Then 只含 `src/` 下变更；`path` 存在但无匹配 → 空 diff。
  - Given 无效 scope `"bogus"`；Then 参数校验失败，错误含 `scope must be one of`。
  - Given 输出 > 100 KiB（生成 3000 行 diff）；Then 截断到 100 KiB（字符边界），`details.truncated=true`。
  - Given `PATH` 里的 git 被替换为 sleep 60 的假脚本且工具超时 500 ms；Then 500 ms 后错误 `git command timed out`，假进程被杀死（`try_wait()` 为 `Some(_)`）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(git_runner)'` + `cargo nextest run -p kiana-coding-agent -E 'test(git_tools)'`；新增 `crates/kiana-session/tests/git_runner.rs`（7 个，含 fake git 程序注入 `GitRunner::with_program`）与 `crates/kiana-coding-agent/tests/git_tools.rs`（5 个）。
- **通过判据** 12 个测试全绿；文本用 `starts_with`/`ends_with`/`contains` 精确断言；`git_status` 截断断言 `Status:` 段的 status 部分 `chars().count() == 2000 + 1 + 后缀长度`（或按快照固定），`git_diff` 断言 `content.chars().count() <= 100 * 1024`；超时断言 `elapsed < 2s` 且子进程已回收。

### WP20-AC07 `git_status` 系统提示段（快照语义 / 关闭 / 非 git / 兼容）

- **场景**
  - Given git 仓库 + `git.statusContext.enabled=true`；When 创建会话并取系统提示；Then 提示里出现 `<git_status>` 段，位于 `</cwd>` 之后，内容与 `git_status` 工具同一套文本（`Current branch` 等）。
  - Given 同一会话第二轮 prompt 前修改了仓库（新文件）；Then `<git_status>` 内容**不变**（会话启动快照语义），且系统提示其余段不变（无 diff 输出）。
  - Given cwd 不是 git 仓库；Then 无 `<git_status>` 段。
  - Given `git.statusContext.enabled=false`；Then 无该段。
  - Given 脏文件 100 个、`maxDirtyFiles=20`、`maxChars=2000`；Then 段内 Status 恰好列 20 个文件（按 `git status --short` 输出顺序取前 20），其后固定追加一行 `... (truncated to 20 files)`；这 20 行总长 < 2000，故**不**出现 2k 字符后缀（文件数上限与字符上限互不影响）。
  - Given 既有系统提示快照（测试显式把 `cwd` 设为 tempdir，且该目录不是 git 仓库）；Then 改动前后**字节相同**（非 git 路径不产生段）。
  - Given 会话是 fork/新会话（`create_runtime_factory` 重新执行）；Then 新会话取新鲜快照（与旧会话不同）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(git_status_section)'`；新增 `crates/kiana-session/tests/git_status_section.rs`（7 个）；快照 `crates/kiana-session/tests/snapshots/git_status_section.snap`。
- **通过判据** 7 个测试全绿；段定位用 `find("<git_status>") > find("</cwd>")`；快照字节级比较；`enabled=false`/非 git 用例断言 `!prompt.contains("<git_status>")`；`maxDirtyFiles` 用例断言段内 `matches("... (truncated to 20 files)").count() == 1`、不含 `exceeds 2k characters`、且 Status 段非空行数 `== 20`。

### WP20-AC08 `/review` 入口：scope/effort 解析与 reviewer 子代理

- **场景**
  - Given 仓库有未提交修改；When 交互式输入 `/review`；Then 调用 `spawn_named_subagent("reviewer", ...)`（fake/记录器断言 agent 名），reviewer 的工具集恰为 `{read,ls,grep,find}`（无 bash/write/edit），提示词中包含 `git diff` 的实际内容（文件路径出现在提示里）。
  - Given `/review --scope base:main`；Then 送入 reviewer 的 diff 等于 `git diff main...HEAD`（在测试仓库构造两分支，断言含分支独有文件、不含 main 已合入文件）。
  - Given `/review --scope commit:<sha>`；Then diff 等于 `git show <sha>` 的补丁（或 `<sha>^..<sha>`，固定其一）。
  - Given `/review --scope path:src/**`；Then diff 仅含该 pathspec 的变更。
  - Given `/review --scope bogus`；Then 输出用法错误含 `--scope must be one of`，**不**创建子代理（记录器计数 0），退出码 1。
  - Given `/review --effort ultra`；Then 用法错误；`--effort low|medium|high` 写入提示的 rubric 强度行（快照断言）。
  - Given 工作区干净；Then 输出 `No changes to review`，不创建子代理。
  - Given `review.fix.enabled=false`；Then `/review --fix` 拒绝并提示（或忽略并警告），不向主 agent 提交。
  - Given 子代理运行期间 cancel token 被取消；Then 命令返回 `review cancelled`，不落盘 `review.json`（见 AC18）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(review_command)'`；新增 `crates/kiana-session/tests/review_command.rs`（9 个）；使用 `RecordingSubagentFactory`（测试替身）捕获 `SubagentRuntimeOptions` 与提示文本。
- **通过判据** 9 个测试全绿；工具集断言 `BTreeSet` 精确相等；scope 用例用 `assert!(prompt.contains(unified_diff_of_expected))`；用法错误用例断言 factory 调用计数 0。

### WP20-AC09 `/review` findings 持久化与 gate（错误 findings 翻转 Work 状态）

- **场景**
  - Given reviewer 输出 JSON `{findings:[{severity:"error",summary:"panic on empty input",file:"src/a.rs",line:12},{severity:"info",summary:"nit"}]}`；When `/review` 完成；Then `<cwd>/.kiana/reviews/<session-key>/manual/<review-id>/review.json` 存在，字段恰为 `{version:1, sessionId, reviewId, scope:"uncommitted", effort:"medium", writtenAtMs, findings}`，`findings` 2 条且映射正确；文件由 `kiana_json::stringify` + `normalize_numbers` 产生（与 golden 字节相等，`writtenAtMs` 用固定时钟注入）；写入函数是新的 `persist_manual_review`（tmp+rename、严格回读、拒绝符号链接），**不是** `stages.rs::persist_review`（后者要求 `WorkId`/`RunId`/`AgentStage`，手动 review 没有这三者）。
  - Given `/review --gate` 且 `review.gate.blockOnError=true`、存在 error finding、命令在 Work 作用域内执行；Then 该 Work 终态为 `Failed`，消息含 `review blocked: 1 error`（复用 `review_gate.blocking_message()`）。
  - Given 同上但 `blockOnError=false`；Then Work 保持 `Completed`，findings 仍落盘。
  - Given `/review`（无 `--gate`）即便有 error finding；Then 不翻转任何 Work 状态（手动 review 默认不 gate，见 Q6）。
  - Given reviewer 输出无 JSON / JSON 不符合 schema（severity 不在枚举内）；Then 命令输出错误 `reviewer returned no parsable findings`，无 `review.json`，退出码 1。
  - Given 旧的 stage review `review.json`；When 现有 stage gate 读取（`load_review`）；Then 行为与本 WP 之前完全一致（既有测试原样通过，手动记录不写进 stage 目录，也不改 `load_review`）。
  - Given 状态目录被替换为符号链接；Then `persist` 拒绝写入并报错（沿用 `persist_review` 的安全判定）。
  - Given 进程在写完 `review.json.tmp` 后、`rename` 前被 SIGKILL（测试构造：只留 `review.json.tmp`，无 `review.json`）；Then `load_manual_review` 报 `review.json is missing`，不把 `.tmp` 当作记录；目录可被下一次 `/review` 正常覆盖（同一 `review-id` 目录或新目录均不残留半成品）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(review_persist)'`；`crates/kiana-session/tests/review_persist.rs`（8 个）；golden `crates/kiana-session/tests/fixtures/review_manual.golden.json`。
- **通过判据** 8 个测试全绿；`review.json` 字节比较；Work 终态用既有 `SubagentTerminal` 断言；符号链接用例断言 `Err` 且目录内无新文件；崩溃用例断言 `load_manual_review` 返回 `Err` 且不读取 `.tmp`。

### WP20-AC10 `/security-review`（安全 rubric，无 shell 插值）

- **场景**
  - Given 仓库有修改；When `/security-review`；Then 送入 reviewer 的提示包含：`Phase 1`/`Phase 2`/`Phase 3` 段落、五类漏洞清单（输入校验/注入、认证授权、加密与密钥、注入与 RCE、数据暴露）、`high-confidence` 与 `>80%` 误报抑制语句；且**不包含** `!` + 反引号形态（断言无 ``!`git `` 子串），不包含 `executeShellCommandsInPrompt` 字样。
  - Given 提示中嵌入的 `git status`/`git diff` 内容；Then 与 runner 实际输出一致（构造含 `src/auth.rs` 的变更，断言路径出现）。
  - Given 无 `origin/HEAD`（无远程）；Then scope 回退到 `uncommitted`，命令成功，提示里有回退说明。
  - Given 未安装 git；Then 命令错误 `git executable not found`，退出码 1，不创建子代理。
  - Given 无发现；Then 输出 `No high-confidence findings`，`review.json` 仍写入（`findings: []`）。
  - Given `--fix`；Then findings 作为提示提交给主 agent（`Prompt` 分支），且提示里带 file:line。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(security_review)'`；`crates/kiana-session/tests/security_review.rs`（6 个）。
- **通过判据** 6 个测试全绿；反例断言用 `assert!(!prompt.contains("!`"))`；rubric 段落用 `contains` 逐条断言。

### WP20-AC11 `/commit`（原生提示构建器 + 安全协议 + attribution）

- **场景**
  - Given 仓库有 staged + unstaged 修改；When `/commit`；Then 返回 `Prompt` 分支；提示包含 `git status` 实际输出、`git diff HEAD` 实际 diff、`Current branch: <b>`、最近 10 条 log；包含 `Git Safety Protocol` 六条（“never update the git config”“never skip hooks”“always create NEW commits rather than amending”“do not commit secrets”“do not commit empty”“never use -i”），包含 HEREDOC 提交模板。
  - Given `git.attribution.commit = "Co-Authored-By: Kiana <kiana@example.com>"`；Then 提示含该行并指示追加到提交消息末尾；Given `null`（默认）；Then 提示明确“不要添加任何归属行”。
  - Given 工作区干净；Then 输出 `Nothing to commit`，不调用模型（`Prompt` 未产生）。
  - Given 非 git 仓库；Then 错误 `Not a git repository`，退出码 1。
  - Given diff 超过 100 KiB；Then 提示内 diff 截断并带 `... (diff truncated at 102400 bytes)`；`git status` 段与 `Recent commits` 段仍完整出现（不受 diff 配额影响；Status 段自身仍受 2000 字符上限）。
  - Given `/commit --amend` 或 `/commit --no-verify`；Then 拒绝，错误含 `not supported`，不构建提示。
  - Given 交互式提交后；Then `session.prompt(prompt_text)` 被调用一次（记录器断言），因此 hook/权限/流式均走正常路径。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(commit_command)'`；`crates/kiana-session/tests/commit_command.rs`（7 个）。
- **通过判据** 7 个测试全绿；安全条款逐条 `contains`；归属行用例断言 `prompt.contains(attribution)` 与默认用例 `!contains("Co-Authored-By")`；截断用例断言 diff 段 `chars().count() >= 102400` 且 `contains("... (diff truncated at 102400 bytes)")`，并断言 `Current branch:` 与 `Recent commits:` 仍在提示中。

### WP20-AC12 `/pr`（gh 检测、分支命名、PR 正文模板）

- **场景**
  - Given `gh` 在 PATH 且 `gh auth status` 成功（fake gh 脚本）；When `/pr`；Then 提示包含 `gh pr view --json number`、`gh pr create` 与 `gh pr edit`、PR 正文 heredoc（`## Summary`、`## Test plan`、`## Changelog`、attribution 段）、标题 <70 字符要求、`${defaultBranch}...HEAD` 的 diff 实际内容。
  - Given 当前分支为默认分支；Then 提示要求创建 `<user>/<feature-name>` 分支（user 来自环境变量 `SAFEUSER`/`USER`，测试用 `Command::env` 注入；来源同名字段也取自 `process.env`，**不调用 `whoami` 命令**），不直接 `gh pr create` 于默认分支。
  - Given `gh` 不存在；Then 错误 `GitHub CLI (gh) not found`，退出码 1，不调用模型。
  - Given `gh auth status` 退出码 1；Then 错误含 `gh auth login` 提示，退出码 1。
  - Given detached HEAD；Then 错误 `detached HEAD`，退出码 1。
  - Given `/pr --dry-run`；Then 只输出构建好的提示文本（`Output` 分支），不调用 `session.prompt`，退出码 0。
  - Given 已有 PR（fake `gh pr view` 返回 number）；Then 提示指示 `gh pr edit <n>` 而不是 `gh pr create`。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(pr_command)'`；`crates/kiana-session/tests/pr_command.rs`（7 个，fake `gh` 通过 `PATH` 前缀注入）。
- **通过判据** 7 个测试全绿；gh 调用计数断言；`--dry-run` 断言 `prompt_calls == 0`；错误串精确匹配。

### WP20-AC13 `/worktree create|list|remove`（slug / 重名 / 未出生 HEAD / 脏删除 / 符号链接）

- **场景**
  - Given git 仓库（至少 1 次提交）、`git.worktree.branchPrefix="kiana/"`；When `/worktree create feature-x`；Then `<repo>/.kiana/worktrees/feature-x` 存在、`git worktree list` 含该路径、分支 `kiana/feature-x` 存在、ownership 记录写在 `.kiana/worktrees/ownership/feature-x.json`，复用既有 `WorkspaceOwnership` 形状并由 `kiana_json` 序列化（`id`/`mode`/`backend`/`originalRoot`/`workspaceRoot`/`worktreePath`/`branch`/`head`/`stateDir`/`createdAtMs` 齐全；**该结构没有 `version` 字段，本 WP 不新增**——它是所有子代理共用的已落盘格式，擅加字段会波及启动 sweep 的旧记录）；输出含路径与分支名。
  - Given slug `../evil`、`a/b`、64+ 字符、空串；Then 每个都报 `invalid worktree name` 并说明允许字符 `[A-Za-z0-9._-]` 与 ≤64，不创建任何目录。（`a/b` 被拒是 Kiana 的单段策略；来源 `validateWorktreeSlug` 允许按 `/` 分段嵌套，此处明确不照抄，见可抄来源表该行。）
  - Given 同名 worktree 已存在；Then 错误 `worktree already exists: feature-x`。
  - Given 未出生 HEAD（`git init` 后无提交）；Then 错误含 `unborn HEAD`（沿用 `IsolationError` 文案），不创建目录。
  - Given `create` 不带名称；Then 自动生成 slug（如 `wt-<6 hex>`，用 `kiana-session` 已有的 `uuid` v4 截取，**不新增 `rand` 依赖**）并成功。
  - Given 已有 2 个 worktree；When `/worktree list`；Then 输出 2 行，含名称/分支/路径/`dirty: yes|no`；手工删除其中一个目录后 list 显示 `missing` 并跳过（不 panic）。
  - Given 目标 worktree 有未提交修改；When `/worktree remove feature-x`；Then 拒绝，错误 `worktree has uncommitted changes; use --force`；`--force` 后目录与 ownership 记录删除，分支保留（文档说明）。
  - Given 干净 worktree；Then 删除成功，`git worktree list` 不再含该项。
  - Given `.kiana/worktrees` 是符号链接；Then `create` 拒绝（沿用 `reject_symlinked_state_path`），错误含 `symlink`。
  - Given 非 git 仓库；Then 错误 `Not a git repository`，退出码 1。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(worktree_command)'`；`crates/kiana-session/tests/worktree_command.rs`（10 个）。
- **通过判据** 10 个测试全绿；路径用 `Path::exists` 与 `git worktree list --porcelain` 断言；ownership 文件 JSON 字段精确；拒绝用例断言目录数不变。

### WP20-AC14 命令注册与三入口一致（交互 / print / 重名）

- **场景**
  - Given `BUILTIN_SLASH_COMMANDS`；Then 恰好 31 条，新增 6 条按固定顺序（`ide`、`review`、`commit`、`pr`、`worktree`、`security-review`）插在 `diff` 之后、`changelog` 之前；每条有非空 `description` 与 `argument_hint`；既有顺序测试更新后通过。
  - Given 交互式 `dispatch_submit("/ide status")`；Then 不进入模型路径（fake model 请求计数 0），输出 `IDE: not connected`。
  - Given 交互式 `"/commit"`；Then 构建提示后走正常输入路径（fake model 请求计数 1），`StreamingBehavior` 与普通用户输入一致。
  - Given print 模式 `kiana -p "/ide status"`；Then stdout 精确等于交互式同一文本，退出码 0。
  - Given print 模式 `kiana -p "/review --scope bogus"`；Then stderr 含用法错误，退出码 1。
  - Given 扩展注册了名为 `review` 的命令；Then 内置命令优先，且产生一条 warning 诊断 `extension command "review" is shadowed by builtin`。
  - Given `/ide bogus`；Then 输出用法（`status|connect|disconnect|reconnect`），退出码 1。
  - Given `PANEL_COMMANDS`；Then 与 `BUILTIN_SLASH_COMMANDS` 及扩展命令无交集（既有约束测试扩展后仍通过）。
- **验证方式** `cargo nextest run -p kiana-core -E 'test(slash_commands)'` + `cargo nextest run -p kiana-interactive -E 'test(integration_dispatch)'` + `cargo nextest run -p kiana-rpc-print -E 'test(print_integration_commands)'`；新增 `crates/kiana-interactive/tests/integration_dispatch.rs`（3 个）、`crates/kiana-rpc-print/tests/print_integration_commands.rs`（3 个）。
- **通过判据** 全绿；`BUILTIN_SLASH_COMMANDS.len() == 31`；print 用例断言 stdout/stderr 与退出码；shadow 用例断言诊断消息。

### WP20-AC15 settings `ide`/`git`/`review` 命名空间（默认 / 校验 / 写回 / env 优先级）

- **场景**
  - Given 无相关键；Then 默认值精确等于目标节所列（`autoConnect=true`、`initializeTimeoutMs=30000`、`contextSharing.enabled=true`、`diagnostics.enabled=true/maxSummaryChars=4000`、`diffTool="auto"`、`statusContext.enabled=true/maxChars=2000/recentCommits=5/maxDirtyFiles=20`、`attribution.commit/pr=null`、`worktree.root=null/branchPrefix="kiana/"`、`review.defaultEffort="medium"/defaultScope="uncommitted"/gate.blockOnError=false/fix.enabled=true`）。
  - Given 局部覆盖 `{"git":{"statusContext":{"maxChars":500}}}`；Then 只有该项变化。
  - Given 类型错误（`maxChars:"2000"`、`diffTool:123`、`review.defaultEffort:"extreme"`）；Then 每个回落默认并产生 1 条 Warning 诊断，message 含完整键路径；会话仍启动。
  - Given `review.gate.blockOnError` 与 `review.fix.enabled` 为非布尔；Then 同样回落 + 诊断。
  - Given setter 写回；Then 落盘 JSON 由 `kiana_json::stringify`+`sort_js_keys` 产生，与 golden 字节一致，不残留旧扁平键。
  - Given `KIANA_IDE=0` 且 `ide.autoConnect=true`；Then 生效值 `false`（env 只能关闭）；`KIANA_IDE=1` 且 settings false；Then 仍 false（env 不放宽）。
  - Given managed settings 含 `ide/git/review`；Then 不报 unknown-field（`strict.rs` 已登记）。
  - Given 旧 settings 文件（无三键）；Then 无 Error 诊断、无 unknown 字段警告，会话正常启动。
- **验证方式** `cargo nextest run -p kiana-config -E 'test(integration_settings)'`；新增 `crates/kiana-config/tests/integration_settings.rs`（8 个，表驱动校验矩阵）。
- **通过判据** 8 个测试全绿；默认值逐字段相等；诊断数精确；写回 golden 字节比较。

### WP20-AC16 无 IDE / IDE 崩溃的降级（跨功能负例）

- **场景**
  - Given 从启动到退出没有 IDE（空锁文件目录）；When 执行普通 prompt、`/review`、`/commit`、`/worktree list`；Then 全部成功，无 `ide/` 前缀请求（fake 记录 0），日志无 error 级条目。
  - Given 启动时 autoConnect=true 但无 IDE；Then 只做一次发现（`discover` 计数 1），不重试；启动耗时增量 < 200 ms（以测试内 `Instant` 断言或直接跳过计时，仅断言不阻塞）。
  - Given 已连接后 IDE 进程崩溃（fake transport 后续请求全部 `Transport` 错误）；Then 下一条 `contextUpdate` 失败仅产生 1 条 warning，不中断 prompt；`ide_diagnostics` 返回连接错误；`edit` 降级直接写成功；`/ide status` 仍显示 connected 但 `lastError` 非空（或自动置为 disconnected，二选一并由快照固定）。
  - Given 死 pid 锁文件 + autoConnect；Then 锁文件在连接尝试时被清理，之后不再重复连接（第二次 status 的 discover 不包含它）。
  - Given 已连接后 IDE 进程被 `kill -9`（锁文件 pid 指向被杀的假进程）；Then 下一条 `contextUpdate` 收到 `Transport` 错误仅产生 1 条 warning、不中断 prompt；`/ide status` 将该锁文件标为 `stale`，`/ide connect` 清理后报 `No IDE lockfile found`，全程不 panic。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(ide_degrade)'` + `cargo nextest run -p kiana-session -E 'test(no_ide_smoke)'`；`crates/kiana-coding-agent/tests/ide_degrade.rs`（5 个：`no_ide_full_flow`、`auto_connect_single_discovery`、`transport_errors_degrade`、`dead_lockfile_cleanup_once`、`ide_killed_sigkill_becomes_stale`）、`crates/kiana-session/tests/no_ide_smoke.rs`（2 个）。
- **通过判据** 7 个测试全绿；请求计数/错误级别断言；编辑文件内容正确；`kill -9` 用例断言 `/ide status` 输出含 `status: stale` 且 connect 后锁文件不存在。

### WP20-AC17 时序与共享 runtime（会话先建、IDE 后连；多会话）

- **场景**
  - Given 复刻 app 顺序：先创建 `AgentSession`（注入尚未连接的 `IdeRuntime`），再 `runtime.connect()`；When 下一轮 prompt；Then `contextUpdate` 正常发送，`/ide status` 显示 connected（证明后填句柄生效）。
  - Given 两个 session 共享同一 runtime；When 一个 session 触发 disconnect；Then 另一个 session 下一轮不再发送 contextUpdate，无 panic；reconnect 后两者恢复。
  - Given connect 与 prompt 并发（`join!`）；Then 不出现死锁（测试 5 s 超时），结果二选一（connected 后发送 / 未连接跳过）。
  - Given `IdeRuntime` 被 drop 时仍有在途请求；Then 请求返回错误而非 panic（`Arc` 生命周期断言）。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(ide_timing)'`；`crates/kiana-coding-agent/tests/ide_timing.rs`（4 个，使用真实 `AgentSession` + fake connector）。
- **通过判据** 4 个测试全绿；每个测试 `tokio::time::timeout(5s, ...)` 包裹；断言 connected 状态与调用计数。

### WP20-AC18 取消与超时（`CancellationToken` 贯穿）

- **场景**
  - Given `/review` 子代理运行中；When 会话 cancel token 取消；Then 命令在 1 s 内返回 `review cancelled`，子代理任务结束（记录器 terminal 为 cancelled），无 `review.json`。
  - Given `git_status` 执行中取消；Then git 子进程被杀死（进程组 kill），工具返回取消错误，不留孤儿（`kill -0 <pid>` 失败或 `try_wait` 已回收）。
  - Given `ide_diagnostics` 请求中取消；Then 返回取消错误，fake transport 记录 `cancelled`。
  - Given `/worktree create` 的 `git worktree add` 卡住（fake git sleep 60）+ 500 ms 超时；Then 500 ms 后错误，目录不存在（回滚/清理），ownership 记录未写。
  - Given openDiff 等待中取消；Then `DiffBroker` 的 pending 项被移除（后续通知不 panic），编辑不落盘、返回取消错误（固定为取消，不做静默直写）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(integration_cancel)'`；新增 `crates/kiana-session/tests/integration_cancel.rs`（5 个）。
- **通过判据** 5 个测试全绿；耗时 < 2 s；进程存在性断言；`review.json` 不存在。

### WP20-AC19 `kiana-json` 字节稳定（落盘与协议）

- **场景**
  - Given `/ide status --json`、`review.json`、worktree ownership 记录、`ide/contextUpdate` payload、`ide/openDiff` params、`ide/getDiagnostics` params、JSON-RPC 信封；Then 全部经 `kiana_json::stringify`/`sort_js_keys`/`format_js_number` 产生，与内嵌 golden 逐字节相等；`grep -rn "serde_json::to_" crates/kiana-coding-agent/src/ide crates/kiana-session/src/integrations` 在生产代码中无命中（`#[cfg(test)]` 内的测试断言可保留 `serde_json`，或用同一 grep 加 `awk` 剔除测试模块；入站解析允许 `serde_json::from_*`；`build_context_update` 的字节上限计算也改用 `kiana_json::stringify(...).len()`，否则该门禁不成立）。
  - Given 写盘记录含浮点/时间戳；Then 数字格式固定（`writtenAtMs` 为整数，不出现 `1.0`）。
  - Given 同一输入重复序列化 100 次；Then 字节完全相同（键序稳定）。
  - Given 旧 `review.json` v1（由旧代码写）；Then 新代码读取后重写，除新增可选字段外字节语义等价（允许字段顺序按 sort_js_keys 规范化，golden 对照）。
- **验证方式** `cargo nextest run -p kiana-session -E 'test(integration_json_stable)'` + `cargo nextest run -p kiana-coding-agent -E 'test(ide_json_stable)'`；新增 `crates/kiana-session/tests/integration_json_stable.rs`（3 个）、`crates/kiana-coding-agent/tests/ide_json_stable.rs`（2 个）；insta 快照 `review_manual.snap`、`ide_status_json.snap`、`worktree_ownership.snap`。
- **通过判据** 5 个测试全绿；`*.snap.new` 为空；字节断言 `assert_eq!(bytes, GOLDEN.as_bytes())`。

### WP20-AC20 兼容性（旧锁文件 / 旧 review.json / 旧 settings / 旧会话）

- **场景**
  - Given 旧格式锁文件（每行一个 workspace 路径）；Then `IdeLockfile::parse` 产出的 workspaceFolders 与当前 cwd 匹配（`workspace_matches` 为 true），`/ide status` 能列出（走 `scan_lockfiles`）；因无 pid，`discover_ides` 不返回它，`/ide connect` 报 `No IDE lockfile found` 且文件保留。
  - Given 只有 `ppid` 没有 `pid` 的锁文件；Then `liveness_pid` 回退到 `ppid`（现状），`/ide status` 的 `status` 判定与 `ide_is_connectable` 一致（两者都活才算 available）。
  - Given 完全没有 pid 的锁文件；Then 清理时**保留**（现状语义：无法证明死亡，`cleanup_stale_locks:232`），`/ide connect` 不连接、不删除。
  - Given `transport: "ws"` 锁文件；Then 拒绝文案与改动前完全一致（`WebSocket transport, which is not implemented; use HTTP transport or no IDE`）。
  - Given 改动前写出的 `review.json` v1（stage review 路径）；Then 现有 stage gate 读取路径不变、仍生效（既有 `load_review`/`review_findings_from_output` 测试原样通过；手动记录不进入这些路径）。
  - Given 改动前的 settings.json；Then 无新键也能加载，新增默认值不写回（只读默认，除非用户 setter 修改）。
  - Given 改动前的 session 文件；Then resume 正常，系统提示因 `git_status` 段可能变化是**预期**的（有 git 的 cwd），但会话字段/消息回放不变。
  - Given `docs/guide/ide.md` 的旧描述；Then DoD 中已改为与代码一致（文档检查用 grep 关键词，见 AC21）。
  - Given 手动 `review.json` 含未知的未来字段（fixture 手工加入 `"futureField":1`）；Then `load_manual_review` 忽略未知键解析成功（按键读取、不 `deny_unknown_fields`），证明回滚到旧 reader 不会因新增字段失败；且 `version` 仍为 `1`（本 WP 不提升 schema 版本，故无迁移/回滚脚本；旧 stage 记录完全不受影响）。
- **验证方式** `cargo nextest run -p kiana-coding-agent -E 'test(ide_compat)'` + `cargo nextest run -p kiana-session -E 'test(review_compat)'` + `cargo nextest run -p kiana-config -E 'test(settings_compat)'`；新增 `crates/kiana-coding-agent/tests/ide_compat.rs`（3 个）、`crates/kiana-session/tests/review_compat.rs`（3 个）、`crates/kiana-config/tests/settings_compat.rs::old_settings_load`。
- **通过判据** 7 个测试全绿；锁文件用例断言文件仍存在/被删除；错误文案精确相等；未知字段用例断言解析成功且 `version == 1`。

### WP20-AC21 完成定义（DoD）

- **场景**（汇总门禁）
  1. `WP20-AC01` ~ `WP20-AC20` 全部通过。
  2. 指定 crate 测试零失败：`cargo nextest run -p kiana-coding-agent -p kiana-session -p kiana-config -p kiana-core -p kiana-interactive -p kiana-rpc-print -p kiana-tools`。
  3. `cargo clippy -p kiana-coding-agent -p kiana-session -p kiana-config -p kiana-core -p kiana-interactive -p kiana-rpc-print -p kiana-tools` 与基线相比无**新增** warning。
  4. `cargo fmt --check -p kiana-coding-agent -p kiana-session -p kiana-config -p kiana-core -p kiana-interactive -p kiana-rpc-print -p kiana-tools` 通过（**只允许 `--check`**，禁止 `cargo fmt` 改文件）。
  5. 文档更新落点：
     - `docs/guide/ide.md`：改写与 `lockfile.rs:232` 矛盾的“按 workspace 清理”描述（`:27`、`:91-100`、`:97`、`:100`）；`:170`/`:176`/`:193` 的“没有生产调用点/未接入工具”改为已接线的真实语义；`:174`/`:175`（单次连接、无持续上下文）改写为 `/ide reconnect` + 逐轮 contextUpdate；`:181` 的“没有 settings 键”删除并补 `ide` 键表；`:32` 的 `OnceLock` 描述改为 `IdeRuntime`；`:3` 的“只完成了哪些接线”重写；新增 `/ide` 子命令、`ide_diagnostics`、openDiff 降级语义、`KIANA_IDE`/`KIANA_IDE_DIR` 说明。
     - 新增 `docs/guide/integrations.md`：六个命令、三个工具、`ide`/`git`/`review` 全部键与默认值、`review.json` 路径/版本/gate 语义、与 Claude Code 的行为差异（不执行 `!`cmd``、手动 review 默认不 gate 等）。
     - `crates/kiana-coding-agent/src/cli/args.rs:879` 的 Environment Variables 帮助补 `KIANA_IDE`、`KIANA_IDE_DIR`。
     - `ARCHITECTURE.md` §4 补 `IdeRuntime` 所有权与注入路径、git runner 的进程/超时约定；附录 A 确认无新增依赖（预期 `none`，若新增必须登记）。
     - `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` 若有集成章节则同步，无则记录“无需改”。
- **验证方式** 逐条执行上述命令；`git status --porcelain` 仅含 WP20 声明的文件；文档检查命令：`! grep -n "或与当前 workspace 不匹配" docs/guide/ide.md`、`! grep -n "判定条件包含" docs/guide/ide.md`、`! grep -n "没有生产调用点\|没有持续上下文推送\|没有 settings 键" docs/guide/ide.md`、`grep -n "KIANA_IDE" crates/kiana-coding-agent/src/cli/args.rs` 有输出、`test -f docs/guide/integrations.md` 成功。
- **通过判据** 命令退出码全 0；clippy 基线在动手前的干净 HEAD 上用同一条命令采集（`cargo clippy <同上 -p 列表> 2>&1 | grep '^warning' > /tmp/wp20.clippy.base`），落地后重跑 `... > /tmp/wp20.clippy.after` 并 `diff` 为空——“等于基线”指 warning 行清单逐行相同，不是终端总行数；`cargo fmt --check` 无 `Diff in`；三条 grep/ls 检查全部满足。

## 任务切片

> 每片 ≤ 2 人日；顺序即依赖顺序。每片结束都要 `cargo nextest run` 对应 crate 通过、`cargo clippy` 干净。

### S1（1.5d）`IdeRuntime`、`IdeIntegration` trait、`ide` 设置与 `/ide` 命令

- **目标**：`kiana-session` 定义 `IdeIntegration`/`IdeStatus`/`IdeError` 投影与 `IdeRuntimeHandle` 注入字段；coding-agent 用可变 `RwLock` 实现 `IdeRuntime`（`tokio::sync::RwLock`；句柄要装进 `ToolDefinitionExecute: Send + Sync` 的工具，故状态必须 `Send + Sync`——这与既有 `IdeTransport: Send + Sync` 一致，**不新增线程、不把 `!Send` 会话状态跨线程**）（discover/connect/disconnect/reconnect/status/request/send_context_update），替换 `CONNECTION: OnceLock` 的写入路径，保留启动自动连接；新增 `lockfile.rs::scan_lockfiles` 供状态命令报告 stale/unmatched/no-pid 条目；`initialize` 超时参数化；`/ide status|connect|disconnect|reconnect` 文本与 `--json`；`ide.autoConnect`/`initializeTimeoutMs`/`diffTool` 设置与 `KIANA_IDE` kill-switch；`protocol.rs` 的协议流序列化迁到 `kiana_json`（见现状 2）。
- **抄源**：`ClaudeCode/src/utils/ide.ts:298-664`（发现/排序/展示）、`ClaudeCode/src/commands/ide/index.ts:1-11` 与 `ide.tsx:25,107,436,473`（状态分区）、`ClaudeCode/src/utils/settings/types.ts:337-375`（对象式设置的组织方式）。
- **落点**：新建 `crates/kiana-session/src/integrations/ide.rs`（trait/类型）、`crates/kiana-coding-agent/src/ide/runtime.rs`（实现）；改 `ide/startup.rs:35-60,103-152`、`app.rs:238-242,648,866-895`；`sdk.rs:179-215,793-822`、`agent_session_services.rs:159,181,458`、`types.rs:670`、`core_init.rs:7`；`kiana-config/src/settings/schema.rs:839,913` + 新建 `settings/integrations.rs`；`ide/lockfile.rs:205-280`（新增 `scan_lockfiles`）、`ide/protocol.rs`（`initialize` 超时参数化、序列化迁 `kiana_json`）。
- **AC**：AC01、AC02、AC15（ide 部分）、AC17。
- **前置**：无（`ide` 设置先按本片最小集落地，其余键在 S12 补齐）。

### S2（1d）逐轮 `ide/contextUpdate` 与 `selection_changed`

- **目标**：`run.rs` 在 hook 通过后发送一次 contextUpdate；`route_ide_notification` 支持 `selection_changed`/`ide/selection_changed` 并缓存选区；`IdeContext.selection`（`protocol.rs:111`，已存在且被 `build_context_update` 透传到 `:149`）只需填充，不新增字段；`ide.contextSharing.enabled` 生效；未连接静默；runtime 维护最近 10 个 `selection_changed` 的 `filePath` 缓存（最近使用在前，`openFiles` 只带 path、不读盘），`currentFile` 取最后一次通知。
- **抄源**：`ClaudeCode/src/hooks/useIdeSelection.ts:16-134`（参数与 null 语义）、`ClaudeCode/src/hooks/useIdeAtMentioned.ts:16-75`（0→1 based 的处理位置，仅参考）。
- **落点**：`crates/kiana-session/src/agent_session/run.rs:81-115`（插入点）、`crates/kiana-coding-agent/src/ide/protocol.rs:100,138`（`IdeContext.selection`）、`ide/startup.rs:53-75`（通知路由）。
- **AC**：AC03、AC16（IDE 崩溃部分）。
- **前置**：S1。

### S3（1.5d）`ide_diagnostics` 工具

- **目标**：coding-agent 新 `InlineExtension::Named` 工厂注册 `ide_diagnostics`；`Diagnostic`/`DiagnosticFile` 类型与摘要格式化（4000 字符）；`uri` 可选；未连接/畸形返回的可读错误；`ide.diagnostics.enabled` 开关。
- **抄源**：`ClaudeCode/src/services/diagnosticTracking.ts:12-28,285-294,352-380`、`ClaudeCode/src/services/mcp/client.ts:568`。
- **落点**：新建 `crates/kiana-coding-agent/src/ide/diagnostics.rs` 与 `src/ide/tools.rs`；`app.rs:238-242` 注册工厂；`IdeIntegration` trait 增 `request` 方法。
- **AC**：AC04、AC19（诊断 JSON 部分）。
- **前置**：S1（trait 与 request）。

### S4（1.5d）openDiff 接线（edit/write）

- **目标**：`DiffPresenter` trait 落在 `kiana-tools`；`EditToolOptions`/`WriteToolOptions` 增 `diff_presenter`；写盘前调用，Accepted 用返回内容、Rejected 报错、Unavailable/超时/传输错误降级；`ide.diffTool` 控制；`apply_patch` 不动。
- **抄源**：`ClaudeCode/src/hooks/useDiffInIDE.ts:285`（流程核对）、`gemini-cli/packages/vscode-ide-companion/src/diff-manager.ts:52-193`（accepted/rejected 通知形状核对）。
- **落点**：`crates/kiana-tools/src/edit.rs:171,457`、`write.rs:144,288`、新建 `diff_presenter.rs`；`crates/kiana-session/src/agent_session/builtin_tools.rs:73,78`（构造 presenter）；coding-agent 实现 adapter 调 `IdeConnection::open_diff`（`startup.rs:103`）。
- **AC**：AC05。
- **前置**：S1。

### S5（2d）有界 git runner（process / repo / status / info / diff）

- **目标**：`kiana-session` 新 `integrations/git/`：进程组 + 超时 + `CancellationToken` + env 擦洗；`RepositoryIdentity` 纯文件系统判定；`status --porcelain=v2` 解析；branch/default branch/recent commits；`diff` 三种 scope + 100 KiB 上限；`GitRunner::with_program` 供测试注入 fake git。
- **抄源**：`codex/codex-rs/git-utils/src/git_process.rs:1-97`、`status.rs:1-228`、`worktree.rs:1-178`、`info.rs:85,280,486,814`、`branch.rs:15`；`oh-my-pi/crates/vcs/src/git/cli.rs:48,193-222,242-244,256-331,387-430`（Rust env 擦洗/bounded 子进程）、`read.rs:59,67,283,290`（branch/status）、`mod.rs:108,120`（linked worktree 判别）。
- **落点**：新建 `crates/kiana-session/src/integrations/git/{mod,process,repo,status,info,diff}.rs`。
- **AC**：AC06（runner 部分）、AC18（取消部分）。
- **前置**：无（可并行 S1-S4；仅依赖现有 `kiana-session` 依赖）。

### S6（1d）`git_status`/`git_diff` 工具与系统提示段

- **目标**：coding-agent 扩展工厂注册两个工具（`git_status` 在非 git cwd 不注册）；`git.statusContext.*` 生效；会话启动快照注入 `sections["git_status"]`（`rebuild_system_prompt`）；`git.attribution` 设置类型。
- **抄源**：`ClaudeCode/src/context.ts:20,36-111,85-89,96-103`、`ClaudeCode/src/utils/attribution.ts:52-98`（仅优先级结构）。
- **落点**：新建 `crates/kiana-coding-agent/src/git_tools.rs`；`app.rs:238-242,2057,2362`（快照计算与注入）；`crates/kiana-session/src/agent_session/tool_loadout.rs:368-490`（sections 插入）；`types.rs:670`/`core_init.rs`（新字段）。
- **AC**：AC06（工具包装部分）、AC07。
- **前置**：S5。

### S7（2d）`/review`：命令、rubric、findings 映射与落盘

- **目标**：`IntegrationCommandOutcome` 与 review 命令（scope/effort 解析、diff 嵌入、`spawn_named_subagent("reviewer")`、输出解析、`ReviewFindings` 映射、手动 `review.json` v1 原子写（新 `persist_manual_review`/`load_manual_review`，独立于 stage 记录的 `persist_review`/`load_review`）、`--fix` 提交主 agent、`--gate` 复用 review gate、取消）。
- **抄源**：`codex/codex-rs/prompts/src/review_request.rs:9,21,59-99`、`templates/review/rubric.md:36-87`、`core/src/tasks/review.rs:98-192`、`protocol/src/review_format.rs:14,23,64`、`ClaudeCode/src/commands/review.ts:9-31`（输出结构）。
- **落点**：新建 `crates/kiana-session/src/integrations/commands/{mod,review}.rs`、`integrations/review/{prompt,rubric.md,output,store}.rs`；复用 `subagent/stages.rs:281,327,464` 与 `work_stages.rs:274-283,522-531`；`command` 注册待 S12。
- **AC**：AC08、AC09、AC18（review 取消）、AC19（review.json）。
- **前置**：S5（diff）、S1（IdeIntegration 可选，非必需）。

### S8（1d）`/security-review`

- **目标**：安全 rubric 模板（静态 Markdown，无 `!`cmd``）、scope 回退规则、`--fix`、无发现文案。
- **抄源**：`ClaudeCode/src/commands/security-review.ts:6-196`（正文与排除项）、`ClaudeCode/src/utils/promptShellExecution.ts:49-69`（仅作反例，测试断言）。
- **落点**：新建 `crates/kiana-resources/src/prompts/security_review.md`、`crates/kiana-session/src/integrations/commands/security_review.rs`。
- **AC**：AC10。
- **前置**：S7（复用 review 管道）。

### S9（1.5d）`/commit`

- **目标**：原生提示构建（四件套 git 上下文、安全协议、HEREDOC、attribution）、干净树/非 git/危险参数负例、`Prompt` 分支交给正常输入路径。
- **抄源**：`ClaudeCode/src/commands/commit.ts:6-90`（逐字提示）、`ClaudeCode/src/utils/attribution.ts:52-98`。
- **落点**：新建 `crates/kiana-session/src/integrations/commands/commit.rs`。
- **AC**：AC11。
- **前置**：S5（git 上下文）、S6（attribution 设置）。

### S10（1.5d）`/pr`

- **目标**：gh 检测/认证、默认分支与 diff、SAFEUSER 分支命名、PR 正文 heredoc、create/edit 分支、`--dry-run`。
- **抄源**：`ClaudeCode/src/commands/commit-push-pr.ts:10-24,57-105`；`gh auth status` 复用 `crates/kiana-interactive/src/session_share.rs:594`。
- **落点**：新建 `crates/kiana-session/src/integrations/commands/pr.rs`。
- **AC**：AC12。
- **前置**：S9（共享提示构建与 diff 上限）。

### S11（1.5d）`/worktree create|list|remove`

- **目标**：slug 校验、worktree 创建（复用 `create_workspace` 原语与 ownership 记录）、list（含 missing 标记）、remove（脏检查/`--force`）、符号链接状态目录拒绝、非 git 错误。
- **抄源**：`ClaudeCode/src/utils/worktree.ts:48-49,66,140-1144`、`ClaudeCode/src/tools/EnterWorktreeTool/EnterWorktreeTool.ts:25-116`。
- **落点**：新建 `crates/kiana-session/src/integrations/commands/worktree.rs`；复用 `subagent/isolation.rs:301,372,409` 与 ownership 记录格式（新 `integrations/worktree.rs` 包装）。
- **AC**：AC13。
- **前置**：S5（仓库身份）、S12 可后置（命令注册）。

### S12（2d）三入口注册、settings 收尾、兼容性与文档

- **目标**：6 条命令进 `BUILTIN_SLASH_COMMANDS`、交互式 `dispatch_submit` 分支、print `try_integration_command`；`git`/`review` 设置键补齐与校验；重名诊断；旧锁文件/旧 review.json/旧 settings 兼容测试；`docs/guide/ide.md` 漂移修正 + `docs/guide/integrations.md` + `args.rs:879` env 帮助 + `ARCHITECTURE.md` §4/附录 A。
- **抄源**：无（Kiana 路由结构自写）；文案参考 `ClaudeCode/src/commands/*/index.ts` 的 description/argumentHint 风格。
- **落点**：`crates/kiana-core/src/slash_commands.rs:114`、`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881,1008`、`crates/kiana-rpc-print/src/print_mode.rs:716`、`crates/kiana-config/src/settings/{schema,strict,integrations}.rs`、`docs/guide/ide.md`、`docs/guide/integrations.md`、`crates/kiana-coding-agent/src/cli/args.rs:879`。
- **AC**：AC14、AC15（完整）、AC16、AC19、AC20、AC21。
- **前置**：S1–S11。

## 依赖与开放问题

### 依赖（其他工作包）

| 工作包 | 依赖内容 | 阻塞程度 |
|---|---|---|
| WP01 配置真源 | `ide`/`git`/`review` 三个对象要进 `SettingsInput`/`Settings`/`known_keys`/`strict`/`validate_settings_schema`；若 WP01 先落地统一键表/`$schema` 生成，S1/S12 改读其注册 API。 | 中：S1 可先按现有 `settings_object!` 手写，WP01 落地后对齐一次。 |
| WP03 配置诊断与热加载 | 新键的 Warning 诊断要进入启动诊断列表；`ide.autoConnect`/`git.statusContext.enabled` 热重载后的重算点（`refresh_execution_policy_and_tools`，`builtin_tools.rs:32`）。 | 中：WP20 先返回 `Vec<SettingsDiagnostic>`，展示归 WP03。 |
| WP05 shell 运行时 | `persistCwd` 引入可变 cwd 后：git runner 的默认 cwd 应跟随 `session_cwd()`；`/worktree enter`/`--worktree` 才可能实现（本 WP 不做）。 | 高（仅对 `/worktree enter`）：不落地则 `/worktree` 只有 create/list/remove。 |
| WP06 hooks | `ide/contextUpdate` 放在 `user_prompt_submit_hook` 之后（本 WP 已定）；若 hook 需要“IDE 选区”作为输入，需要额外的 hook 事件载荷（本 WP 不做）。 | 低 |
| WP08 沙箱 | git 子进程在沙箱开启时的可执行性（读 `.git`、写 worktree）；`/worktree create` 需要在沙箱内创建目录。 | 中：沙箱默认关闭时全部可验收；组合场景需 WP08 的 writable roots 覆盖 `.kiana/worktrees` 与 git 目录。 |
| WP12 Work/多代理 | `/review --gate` 依赖 Work 作用域与终态语义（已有 `work_stages.rs:522-531`）；reviewer 子代理的预算/审批归 WP12。 | 中：不带 `--gate` 可独立验收。 |
| WP15 命令与 TUI | `/ide` 状态、review 进度的 TUI 展示（本 WP 只输出最终文本）；输入框内 `at_mentioned` 插入归 WP15。 | 低 |
| WP19 运维/发布 | `gh`/git 版本兼容矩阵、发布包是否带 `gh` 检测说明。 | 低 |
| WP02 CLI/profiles | `KIANA_IDE`/`KIANA_IDE_DIR` 与 profile 覆盖的优先级；`kiana config get git.statusContext.enabled`。 | 低 |
| WP04 权限规则 | `/commit` 提示里模型执行 `git add/commit` 时的权限判定；openDiff 的“用户接受”不等于权限放行（仍需现有权限模型）。 | 中：需要确认“IDE 接受 diff”不会绕过 `kiana-permissions`。 |

### 开放问题（需用户决策）

1. **Q1 attribution 默认文案**：Claude Code 默认写 `Co-Authored-By: <model> <noreply@anthropic.com>` 与 `🤖 Generated with [Claude Code](...)`。Kiana 当前默认 `null`（不添加归属）。是否要一个 Kiana 品牌默认（产品 URL、邮箱、模型名来源）？建议：先默认关闭，等品牌文案定了再改默认；`git.attribution.*` 已可显式开启。
2. **Q2 `/review` 执行模型**：直接跑 reviewer 子代理（本 WP 方案，print/RPC 可用、结果确定）还是像 Claude Code 一样把提示交给主 agent（可交互追问、但结果不可复现）？建议：默认直接子代理，`--as-prompt` 需要时再交主 agent。
3. **Q3 diff 体积上限**：`/review`、`/commit`、`git_diff` 共用一个 100 KiB 上限？超大 monorepo 是否需要“按文件截断 + 文件数上限（如 50）”而不是整段截断？建议：100 KiB + 单文件 32 KiB、最多 50 文件，超出在提示里显式说明。
4. **Q4 IDE 自动连接默认**：`ide.autoConnect=true` 默认开启（Claude Code 行为）会启动时探测锁文件；`KIANA_IDE=0` 关闭。是否担心“没装扩展也每次探测”的启动开销？建议：默认开，探测本身是 O(锁文件数) 的目录读，<10 ms。
5. **Q5 worktree 根目录与分支前缀**：`<repo>/.kiana/worktrees`（与 `.kiana/reviews` 同根，便于清理）还是 `~/.kiana/worktrees`（不污染仓库、但 `git worktree` 允许）？分支 `kiana/<slug>` 是否合适？建议：仓库内 + `kiana/` 前缀，`.kiana` 加入 `.gitignore` 的提示由文档给出。
6. **Q6 手动 review 是否默认 gate**：本 WP 默认 `blockOnError=false`，`--gate` 才翻转 Work。若产品希望“review 有 error 就阻断”，改为默认 true，但会让 `/review` 变成一个可能失败的 Work 操作。建议：保持默认 false。
7. **Q7 诊断符号与语言**：Claude Code 用 `figures` 的 `✗/⚠/ℹ/★/•`。Kiana 终端是否统一 UTF-8 符号，还是提供 ASCII 兜底（`x/!/i/*/-`）？建议：默认 UTF-8，`KIANA_ASCII=1`/设置项兜底（本 WP 先按 UTF-8 + 快照固定）。
8. **Q8 openDiff 用户拒绝的语义**：拒绝 diff 时是“编辑失败、模型重试”（本 WP 方案）还是“模型可看到拒绝原因并继续”（需要把用户备注回传，协议里没有备注字段）？建议：先失败并返回明确错误，备注能力留给插件协议扩展。
9. **Q9 `ide_diagnostics` 是否常驻工具列表**：无 IDE 时也注册（调用报错）还是启动时探测后不注册？建议：常驻（连接可能后建立），错误文案引导；`ide.diagnostics.enabled=false` 才不注册。若用户更在意 token 占用，改为启动探测。
10. **Q10 `/security-review` 的默认 scope**：`origin/HEAD...`（Claude Code 方案，需要远程）还是 `uncommitted`（本 WP 回退）？以及是否默认把 findings 写进 `review.json`（建议写，`findings: []` 也写）。建议：有 `origin/HEAD` 用之，否则 `uncommitted`；始终落盘。
