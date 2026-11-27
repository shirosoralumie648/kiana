# Kiana 功能差距总览与实施路线

> 审计对象：`/home/ctyun/code/kiana`，分支 `integration-hardening`，基线 2026-11-25。
> 方法：只读静态阅读（grep/sed），未构建、未测试；以代码为准，`docs/` 只作线索。
> 证据路径相对仓库根；`17-config.md` 等指 `/tmp/kplan/feature-gap/` 下的分节审计。
> 优先级：P0 = 没有它就不是一个可用的编码 agent；P1 = 对齐 Claude Code/Codex 主干；P2 = 差异化与长尾。
> 工作量：S ≤ 1 天，M 2–5 天，L > 1 周或跨 crate/协议。
> 状态词：complete（有用户入口且调用链通）/ partial（接通但缺关键子能力）/ stub（只有类型/测试替身/默认关闭）/ missing。

## 一、总体成熟度

Kiana 的现状是「成熟的执行内核 + 未接完的产品线 + 几个安全缺口」。底座明显强于一个原型：32 个 crate 的五抽象、42 个 builtin provider（`crates/kiana-ai/src/providers/mod.rs:1`）与多家 API 适配器（`crates/kiana-ai/src/api/`）、带基线校验的压缩提交（`crates/kiana-session/src/agent_session/compaction.rs:674` 在历史已变化时拒绝提交）、带三层兜底与九层策略的权限引擎（`crates/kiana-permissions/src/policy.rs`）、Linux 上 bwrap+relay 的沙箱（`crates/kiana-sandbox/src/lib.rs`）、Work 账本/验收/隔离（`crates/kiana-session/src/subagent/work.rs`）、机器格式记忆（`crates/kiana-memory/src/index.rs` 的 `MEMORY.md` 渲染/解析，格式头见 `INDEX_FORMAT_HEADER`）与 11 项 doctor 检查（`crates/kiana-coding-agent/src/doctor.rs`）。但产品表面大量「写了不生效」或「默认关着」：配置有两条互不相通的管线，`settings.local.json` 与管理层类型化键事实上无效（`crates/kiana-config/src/settings/layers.rs`、`crates/kiana-session/src/agent_session/setup.rs:40-100`）；task 工具默认不激活（`crates/kiana-session/src/subagent/task_tool.rs:181`），Work 审批在无 UI 路径固定 Deny（同文件 `:260`），多代理等于不存在；即便开启 memory 自动提取，写入受保护路径产生的 Ask 也没有 UI 完成批准，`NeedsApproval` 直接变 `PermissionDenied`（`crates/kiana-session/src/memory_wiring.rs:1297-1300`；权限层被显式关闭时更早失败于 `:711`）；plan 模式只有可被扩展驱动的会话级状态（`crates/kiana-session/src/agent_session/plan_artifacts.rs:262`），没有原生工具、命令入口与只读门禁（`crates/kiana-core/src/slash_commands.rs:114` 25 项中无 plan）；子代理绕过 hooks；Claude 风格的 `Bash(git status:*)` 字符串规则不被解析（settings 只认结构化对象、CLI 只认前缀语法，`crates/kiana-permissions/src/policy.rs:1696/1811`）；bash 没有默认超时（`crates/kiana-tools/src/bash.rs:164` 的 `None` 直接返回 None，上限是 Node 的 2^31 ms）；macOS Seatbelt 未实现、Windows 无后端（均 fail-closed）；headless 没有单结果 JSON。结论：substrate 与 Claude Code/Codex 同代，工具/上下文/模型层不落后；差距集中在交互工作流、安全接线、配置真源与可交付性；Work/验收/审计是唯一潜在领先项，但必须先被接上并能被用户看见。

## 二、跨子系统路线图

### P0：可用性门槛（11 项）

| 功能 | 所属子系统 | 现状 | 工作量 | 依赖 |
|---|---|---|---|---|
| 配置单一真源：九层合并 + Builtin 预填 + 所有类型化键从合并结果读取 | 配置 | partial。`ConfigLayers` 九层与优先级已实现（`crates/kiana-config/src/settings/layers.rs:17/108-116`），但只供 permissions/hooks/workspace roots/fingerprint 使用；`SettingsManager` 另有一条 Global+Project 管线（`crates/kiana-config/src/settings/mod.rs:1348/1421`）；`settings.local.json` 与 System/Managed/Enterprise 的类型化键不被读取（`crates/kiana-session/src/agent_session/setup.rs:40-100`） | L | 无（一切的地基） |
| CLI 配置覆盖：`--settings <path|json>`、`--config key=value` | 配置 | missing。`-c` 被 `--continue` 占用（`crates/kiana-coding-agent/src/cli/args.rs:144-145/374-375/761`），无 `--settings`/`--config`；`CliFlag` 仅作为 `--add-dir` 的来源标签，从未作为配置层 push（`crates/kiana-session/src/agent_session/permissions_api.rs:68-77`） | S | 配置单一真源 |
| 统一权限规则解析：Claude 括号语法/argv/路径 glob/域名，非法规则 fail-closed 且可见 | 权限 | partial。内部有类型化 `PermissionRule`（`crates/kiana-permissions/src/policy.rs:39`）；CLI 有文本解析器但只认 `tool:`/`command:`/`path:` 前缀与裸 token（`policy.rs:1696`）；settings 规则只认结构化对象 tool/command/argv/path/exact/wildcard（`rule_from_settings_value`，`policy.rs:1811`）。Claude 的 `Bash(git status:*)`/`Read(./src/**)` 字符串语法无解析器，形状不符的规则被 `Option` 静默丢弃 | M | 配置单一真源 |
| shell 默认与最大超时（120s/600s） | shell/工具 | missing。`resolve_timeout_ms(None)` 返回 None（`crates/kiana-tools/src/bash.rs:164-180/1802`），未传 timeout 的命令可无限运行；上限是 2^31 ms | S | 配置单一真源 |
| hooks 全链路：子代理也经过 PreToolUse/PostToolUse，事件带 `tool_use_id` | 权限/hooks | partial。主会话有 10 事件与合并规则，但子代理运行路径不调用统一 hook 管线（`crates/kiana-session/src/subagent/runtime.rs` 无 hook 引用），子代理成为策略绕过点 | M | 权限规则解析 |
| 项目 agent 信任门：未受信仓库的 `.kiana/agents` 不加载 | 多代理/信任 | missing。`with_default_roots` 无条件加入 Project `cwd/.kiana/agents`（`crates/kiana-session/src/agent_definition/mod.rs:469-483`），路径不经过 `is_project_trusted()` | S | 无 |
| plan 模式闭环：PlanState + update_plan/TodoWrite + `/plan`/`--plan`/Shift+Tab + 只读门禁 + ExitPlanMode 审批 + todo UI | 规划 | partial。会话级 `SessionPlanState` 已接线：从 `plan-mode` 自定义条目恢复、pruning 保护与压缩恢复、宿主 `set_plan_state`（`crates/kiana-session/src/agent_session/types.rs:632`、`plan_artifacts.rs:120-129/262`、`accessors.rs:168-172`）；但驱动它的 plan-mode 扩展只有测试 corpus（`crates/kiana-extensions/tests/fixtures/corpus/extensions/plan-mode/index.ts`），无原生 update_plan/TodoWrite（8 个内建工具 `crates/kiana-tools/src/index.rs:136-152`；两者只作隐身工具名 `crates/kiana-ai/src/api/anthropic_messages.rs:135/141`）；仅 `PermissionMode::ReadOnly` 接受 "plan" 别名（`crates/kiana-permissions/src/mode.rs:37`）；25 个内建命令无 plan（`crates/kiana-core/src/slash_commands.rs:114`）；无只读门禁与审批 UI | L | 权限规则解析、配置 |
| memory 可用：自动提取走批准或可信门、memory 配置块、`/memory`、指令预算/转义/导入 | 记忆 | partial。记忆格式/工具/账本完整；`auto_extract` 默认 false（`crates/kiana-session/src/memory_wiring.rs:81`）；受保护路径 `NeedsApproval→PermissionDenied`，提取任务没有 UI 完成批准（同文件 `:1297-1300`；权限层显式关闭时更早失败于 `:711`）；无 `/memory` | M | 权限规则解析 |
| Work/多代理默认可用：task 默认激活、审批 TUI、进度投影 | 多代理/Work | stub。Work 运行时、账本、验收 `RequirePassed` 已实现（`crates/kiana-session/src/subagent/task_tool.rs:265`），但 `default_active=false`（同文件 `:181`），无 UI 时审批被固定为 Headless→Deny（同文件 `:260`），`WorkEventSink` 无生产调用方（`crates/kiana-session/src/subagent/work.rs:670/1141`） | L | plan 闭环、hooks、配置 |
| headless 单结果契约：`--output-format json|stream-json`、固定键序 result 对象、stream-json 输入、稳定退出码 | headless/SDK | partial。`--mode json` 流式事件可用（`crates/kiana-coding-agent/src/cli/args.rs:356-361`），但没有单一 result 对象、无输出格式选择、无结构化输入 | L | 配置单一真源、Work |
| 沙箱跨平台可判定：macOS Seatbelt 实装或明确失败，Windows 明确不支持，配置面与 doctor 一致 | sandbox | partial。Linux bwrap+relay 完整，Landlock 回退带结构化降级事件（`crates/kiana-sandbox/src/lib.rs:6-25`）；非 Linux 一律 `SandboxError::Unavailable`/`Unsupported` fail-closed（`lib.rs:297/399`），doctor 对「已配置但后端不可用」已能 FAIL（`crates/kiana-coding-agent/src/doctor.rs:985-991`）；但 macOS 无实现、schema 无任何 sandbox 键，用户唯一入口是 `KIANA_SANDBOX`/`KIANA_SANDBOX_POLICY`（`lib.rs:40-49`） | L | 配置单一真源、sandbox 设置命名空间 |

### P1：对齐参照实现（21 项）

| 功能 | 所属子系统 | 现状 | 工作量 | 依赖 |
|---|---|---|---|---|
| 配置诊断与热加载：发布 schema、未知/弃用键告警、`kiana config get/set/explain/validate`、`/config`、ConfigChange、doctor 层级视图 | 配置 | partial。手写校验器 `validate_settings_schema` 只被测试调用（`crates/kiana-config/src/settings/schema.rs:1046`），运行时无校验；无 watcher/hot reload；`kiana config` 是包资源命令（`crates/kiana-coding-agent/src/package_manager_cli.rs:2078-2086`） | M | 配置单一真源 |
| 凭据与 profiles：keyring 后端、`profiles.<name>`、`env` 注入、`$!command` 限制 | 配置/认证 | partial。`auth.json` 0700/0600 可用，无 keyring、无 profiles、无 `env` 键 | M | 配置单一真源 |
| 工具面补齐：Read 图片/PDF/notebook、NotebookEdit、LSP、Glob/LS 语义、apply_patch 模型门槛 | 工具 | partial。8 个内建工具（`crates/kiana-tools/src/index.rs:136-152`），缺 LSP/NotebookEdit，媒体支持有限 | L | 无 |
| 原生 WebFetch/WebSearch：域规则、缓存、代理、内容提取 | 工具/网络 | missing。当前 web 能力主要靠 MCP 或外部命令，无内建抓取工具 | M | 权限规则解析 |
| MCP 本地作用域与治理：`mcp.local.json`、项目 server 批准 UI、凭据脱敏、instructions、`allowedMcpServers` | MCP | partial。global/project 两作用域已通（`crates/kiana-builtin-extensions/src/mcp/config.rs:158/556-580`），无 local 作用域、无批准 UI、无企业 allow/deny 执行 | M | 配置单一真源 |
| hooks 扩展：`if`/argv/asyncRewake/once/prompt handler、SubagentStart/Stop/Notification/PermissionRequest、插件 hooks、hookTrust、`/hooks` | 权限/扩展 | partial。10 事件闭集与 command/http 可用，缺上述字段与事件 | L | hooks 全链路 |
| shell/background 设置命名空间：login、persistCwd、maxOutputChars、快照、并发/保留期 | shell | partial。存在 `shellPath` 等旧键，参数分散；background 已有 manager 但无完整配置面 | M | 配置单一真源 |
| sandbox 命名空间：mode/backend/filesystem/network/credentials、`/sandbox`、降级事件、`--sandbox` | sandbox | partial。后端与策略在代码中可用，用户配置面只有 `KIANA_SANDBOX`/`KIANA_SANDBOX_POLICY` 环境变量（`crates/kiana-sandbox/src/lib.rs:40-49`），settings schema 无 sandbox 键 | L | 沙箱跨平台可判定 |
| 会话检查点/rewind/undo + 会话管理/GC/retention | 会话 | partial。checkpoint/continuity 机制完整（`crates/kiana-session/src/continuity.rs`、`crates/kiana-session/src/checkpoint/`），但设置与环境变量都缺省时关闭（`crates/kiana-session/src/sdk.rs:787-792`），且无 `/rewind`/`/undo` 用户入口、无会话 GC | L | headless 契约、配置 |
| TUI 输入/渲染：队列编辑、粘贴折叠、图片、diff、主题、渲染性能 | TUI | partial。基础 TUI 完整；多项精修缺失（见 04/05 分节） | L | 无 |
| 命令表面：`/help` `/init` `/review` `/usage` `/cost` `/status` `/context` `/doctor` `/autocompact` `/agents` `/skills` `/hooks` `/mcp` `/sandbox` | 命令 | partial。25 项内建（`crates/kiana-core/src/slash_commands.rs:114`）缺上述一半以上 | M | 各子系统只读快照 |
| AskUserQuestion 工具：questions[]、待答队列、超时继续 | 工具/交互 | stub。TUI `AskUserDialog` 完整（`crates/kiana-interactive/src/render_core/modal.rs:122/208/647`），只被测试调用；无 9 号工具 | M | plan 闭环（共享待答队列） |
| 子代理控制面：send_message/followup/wait/interrupt/resume、进度投影、暂停、并发上限 | 多代理 | missing。只有父子回报与进程级并发；无控制面工具 | L | Work/多代理默认可用 |
| agent frontmatter 全字段 + `/agents` + `--agents` | 多代理 | stub。effort/mcpServers/hooks/memory/background 被解析后丢弃（`agent_definition/mod.rs`）；`add_flag_json` 存在但 CLI 未接 | M | 项目 agent 信任门 |
| Work 事件投影与 RPC：`/work` 面板、`kiana work list/show`、daemon 查询 | Work | stub。`WorkEventSink` 有 trait 无生产调用方（`crates/kiana-session/src/subagent/work.rs:670/1141`），前端拿不到实时进度 | L | Work/多代理默认可用 |
| 模型能力面：fallbackModels、fastMode、CA/mTLS、textVerbosity、alwaysThinking | 模型/认证 | partial。协议已读 `text_verbosity`（`crates/kiana-ai/src/api/openai_codex_responses.rs:174-176`），用户无入口；无模型回退链 | M | 配置单一真源 |
| IDE/Git/review 集成：`/ide` `/review` `/commit` `/pr` `/worktree`、`ide_diagnostics`、`git_status/diff` | 集成 | missing。有 IDE lockfile 与 reviewer 子代理，无用户命令与工具 | L | 命令表面、Work |
| headless 输入/预算：`--input-format stream-json`、budget/loopGuard 一等配置、`kiana-sdk` crate | headless/SDK | partial。budget/loopGuard 有运行时实现，无公开配置契约与 SDK | L | headless 单结果契约 |
| 运维面：OTel 全信号、statusLine、updates、`/usage` `/cost` `/stats` `/status` `/doctor` | 运维 | partial。有日志与部分 usage 统计，无 OTel 导出器、无 statusLine、无更新检查 | M | 配置单一真源 |
| 分发与安装：版本检查、安装器、release-notes、企业部署 | 发布 | partial。有版本检查（`doctor.rs` 11 项含版本）与二进制构建，无自动更新/安装器策略 | M | 运维面 |
| 权限边界细粒度键：blockReads/blockWritesOutsideWorkingDirectories、denyInsteadOfPrompting | 权限 | partial。workspace/read-only 模式已能区分越界读写（`crates/kiana-permissions/src/policy.rs:1477-1540`），但无独立开关 | M | 权限规则解析 |

### P2：差异化与长尾（15 项）

| 功能 | 所属子系统 | 现状 | 工作量 | 依赖 |
|---|---|---|---|---|
| 会话内定时任务：`/loop` + CronCreate/List/Delete + ScheduleWakeup | 调度 | missing。只有宿主级 cron（`crates/kiana-coding-agent/src/cron/scheduler.rs:120`），模型与命令不能创建会话内任务 | M | 命令表面 |
| 跨会话消息：SendMessage 寻址、ListAgents、crossSessionInbound | 多代理 | missing。无会话注册表与列表工具 | M | 子代理控制面 |
| Agent Teams：队友邮箱、共享任务列表、teammateMode | 多代理 | missing | L | plan 闭环、子代理控制面 |
| Remote Control：云端/移动端接管本机会话 | 远程 | partial。`--serve` 暴露本地 SSE/WS/REST（`crates/kiana-coding-agent/src/cli/args.rs:239-245`、`crates/kiana-coding-agent/src/app.rs:897`），无配对/中继/移动端 | L | daemon 稳定 |
| 动态 Workflow 工具：模型写脚本编排子代理 | 多代理 | missing。agent 定义只支持声明式 stage 顺序执行（`crates/kiana-session/src/agent_definition/mod.rs:233`） | L | Work/多代理默认可用、rquickjs 沙箱 |
| `/side` 临时侧聊 | 会话 | missing | M | 会话检查点 |
| shell 补全生成 `kiana completion` | CLI | missing。纯 flag 解析，无子命令 | S | 无 |
| `/security-review` | 命令/安全 | missing。有 reviewer 子代理，无安全专项入口 | M | `/review` |
| 模型侧通知/文件/结束/等待 MCP 工具 | 工具 | missing。OSC 9 通知已实现但无工具（`crates/kiana-tui/src/terminal.rs:336-339`） | S | 工具面补齐 |
| 桌面 GUI 设置页 | GUI | missing。当前只有 TUI 与文件编辑 | L | `/config` 投影 |
| 企业面：`managed-settings.d`、MDM、companyAnnouncements | 配置/企业 | missing。有三份管理文件，无目录式与公告 | M | 配置诊断 |
| memory 增强：主题检索、跨项目共享、冲突合并 UI | 记忆 | partial。有 topic 文件与审计，无检索/共享界面 | M | memory 可用 |
| 独立验收器与虚拟模型路由 UI | Work/模型 | partial。`verify_work` 只复核证据（`crates/kiana-session/src/subagent/verify.rs:137`），不是独立复跑；虚拟模型路由在内部可用但无 UI | L | Work 事件投影 |
| 插件市场与签名分发 | 扩展 | partial。有 packages/extensions 安装，无市场/签名信任链 | L | 分发与安装 |
| 显示类长尾键：spinnerVerbs、verbose/viewMode、reasoning 三态、file_opener、review_model、paste burst | UI/配置 | partial。多数有底层能力无设置入口（见 22-addendum） | S | 配置诊断 |

## 三、建议实施顺序（前 8 步）

排序原则：先修「一处定义、处处生效」的地基，再修会静默失效的安全接线；先让单 agent 的工作流闭环，再放大到多 agent；先冻结对外契约（headless/SDK），再做 UI 精修；差异化叙事放在最后，因为它的证据来自前五步。

### 第 1 步：配置单一真源 + CLI 覆盖 + schema + 版本化迁移

- 为什么在这里：五个 P0（权限、hooks、shell、sandbox、plan/memory）的配置提案都要落在一个目前有两条管线的系统里；今天新增一个键就可能「写了不生效」。先做功能只会在每个功能里复制同一个 bug。它也是唯一阻塞所有其它 P0 的项。
- 交付：`ConfigLayers::resolve()` 成为唯一读取路径；Builtin 预填；`settings.local.json`/管理层类型化键生效；`--settings`/`--config`；`settingsVersion` + 备份/回滚；未知键告警。
- 验证：`kiana config explain --json` 快照显示每个键的胜出来源；在 `settings.local.json` 设 `theme`/`defaultModel` 能生效；表驱动测试遍历每个类型化键的 getter 都读合并层；迁移 fixture 与 rollback 演练；旧配置文件迁移后逐字节 diff 仅含预期改动。

### 第 2 步：安全与运行时基线（权限解析、shell 超时、hooks 覆盖、agent 信任、沙箱平台判定）

- 为什么在这里：这些是静默失败或策略绕过；后续每个能力（plan、memory、多代理）都踩在权限与 hook 管线上，子代理里的绕过会被放大成 N 份。必须在「增加 agent 数量」之前修完。
- 交付：统一规则解析（括号语法/argv/路径 glob/域名）+ 非法规则 fail-closed 且有诊断；`shell.defaultTimeoutMs=120000`/`maxTimeoutMs=600000`；hooks 统一 ToolInvocation 管线含子代理与 `tool_use_id`；项目 agent 信任门；沙箱在非 Linux 平台启动时可见（doctor 已有 FAIL 路径，补启动提示与 typed 设置键）。
- 验证：Claude 语法规则语料库逐条对照（allow/deny/ask 与路径相对/绝对）且非法规则产生可见警告；e2e：子代理执行 bash 触发 PreToolUse 且 deny 能阻断；假时钟下 120s 默认超时；未受信仓库的 `.kiana/agents` 不出现；非 Linux 平台启用 sandbox 时 doctor FAIL 且文案给出可执行建议。

### 第 3 步：计划模式闭环 + todo + AskUserQuestion

- 为什么在这里：这是最大的交互工作流缺口，且依赖第 2 步的只读门禁与第 1 步的 `planning` 配置。它同时产出通用的任务/步骤状态，后面 Agent Teams 与 Work UI 都要复用。
- 交付：复用并冻结现有 `plan-mode` 自定义 entry（已接 pruning 与压缩恢复，`crates/kiana-session/src/agent_session/plan_artifacts.rs:262`）、`update_plan`/TodoWrite、`/plan`、`--plan`、Shift+Tab、工具策略里的 plan gate、`kiana.plan.approval.*` 进 broker、plan 面板与 todo 组件、`ask_user` 工具复用待答队列。
- 验证：临时仓库验收脚本：进入 plan → 编辑被拒 → 批准 → 编辑放行；PlanState 修订快照；批准超时变 denied 且保持 plan 模式；headless `--plan` 产出 plan 文件且零写入；AskUserDialog 在真实 TUI 里被工具调用弹出。

### 第 4 步：记忆与项目指令

- 为什么在这时：它是 P0 坏项，但不阻塞其它工作；修复依赖第 2 步的权限门（自动提取要能安全批准）与第 1 步的 `memory`/`instructions` 配置。前两步完成后这是低成本高感知项。
- 交付：提取任务走 TrustedGate/autoApproveSources；`memory`/`instructions` 配置块；`/memory`；指令大小上限、转义、`@import`、子目录加载、子代理继承。
- 验证：开启权限层后自动提取成功一次并落 topic 文件；超限指令文件截断且有诊断；`@import` 环检测；子代理系统提示包含项目指令；`/memory` 能列/删/审。

### 第 5 步：Work/多代理默认可用 + 审批 TUI

- 为什么在这时：它是 Kiana 的差异化，但今天用户看不到（task 默认关）。它需要第 3 步的审批机制与任务状态、第 2 步的安全管线。放在第 5 步能让前四步的成果直接变成「一个 Work 多个 agent」的可见价值。
- 交付：task 默认开启或首启引导；Work 审批 TUI（选项与收据）；子代理进度内联；`WorkEventSink` 投影；`--agents`、`/agents`。
- 验证：给一个带 acceptance_criteria 的两文件重构任务，审批卡出现且收据入账；`kill -9` 后重启清理并标注需人工核对；`kiana work list --json` 能列出 work/run/验收/证据；子代理进度实时可见。

### 第 6 步：headless/SDK 契约

- 为什么在这时：CI 是最快触达真实用户的路径，且契约必须在外部 SDK 出现前冻结；它依赖第 1 步的配置与第 5 步的 Work 结果，但不依赖 TUI。
- 交付：`--output-format json|stream-json`、固定键序 result 对象、stream-json 输入、稳定退出码、`--json-schema`、`--permission-prompt-tool`、daemon POST 端点、`kiana-sdk`。
- 验证：result JSON 的字节级 golden 快照；退出码矩阵测试；用一段 Claude Code 包装脚本迁移到 Kiana；SDK 示例编译进 doctest。

### 第 7 步：会话与命令表面

- 为什么在这时：这些每天被用户摸到，但要有稳定配置、权限模式与 plan 状态才有意义；`/rewind` 依赖检查点，`/context` 依赖上下文报告接线。早做只会做出语义不稳的 UI。
- 交付：`/help` `/init` `/review` `/usage` `/cost` `/status` `/context` `/doctor` `/autocompact` `/rewind` `/undo`；会话 GC/retention；`kiana sessions list|doctor|repair`；`/agents` `/skills` `/hooks` `/mcp` `/sandbox`；可自定义 statusline 与通知。
- 验证：命令清单测试（每个内建命令有帮助文本与 headless 行为）；rewind 场景；retention dry-run；`/doctor` 在 CI 中可跑。

### 第 8 步：差异化产品化（Work 审计闭环、隔离、企业面、跨平台）

- 为什么最后：它依赖第 1–5 步，且应该在前面的核心回路可信之后打包；这里也是营销叙事获得证据的地方。
- 交付：`/work` 面板与 RPC/SDK；验收门与审计导出；worktree/CoW 隔离暴露为 `--worktree`/`/worktree`；macOS Seatbelt；企业 `managed-settings.d`/MDM；演示与文档。
- 验证：端到端演示「一个 Work、三个 agent、隔离 worktree、review gate 拦下一次失败改动」；审计导出包含批准/收据/证据；CI 门禁示例；macOS doctor 沙箱通过。

可并行的轨道：第 2 步的 macOS Seatbelt 与 Linux 治理可并行；第 6 步可与第 7 步并行；第 8 步的企业配置可与第 7 步并行。不要提前做：Agent Teams、Remote Control、动态 Workflow、桌面 GUI——它们都依赖尚未存在的控制面/任务状态/配置投影，先做面板会得到空壳。

## 四、把 Work/Agent 平台差异化变成卖点

**电梯陈述**：Kiana 把每个非平凡任务变成一张可验收、可恢复、可审计的工单（Work），而不是一次聊天。模型只是执行者，交付物有验收标准、有证据、有账本。

四个可售卖的支柱，每个都必须落到用户能点到的表面：

1. **可验收的交付**：Work 有 id、acceptance_criteria、`RequirePassed`、证据与 git revision（`crates/kiana-session/src/subagent/task_tool.rs:265`、`crates/kiana-session/src/subagent/work.rs` 的 ledger）。卖点句：「每个任务都带验收标准；没通过验收的改动不会被当作完成。」表面：`/work` 面板的验收清单、headless 的 work 结果对象、CI 里的 work 报告。诚实边界：当前 `verify_work` 只复核持久化证据（`crates/kiana-session/src/subagent/verify.rs:137`），不是独立复跑；对外说「证据可复核」，不要说「独立验证」。
2. **可恢复，不靠猜**：单写者账本、启动清扫、NeedsManualReconciliation、耐久后台 journal（`work_store.rs`、`background/durable.rs`）。卖点句：「进程崩了、机器重启了，Work 还在；恢复时会明确告诉你哪些已确认、哪些需要人工核对。」表面：启动恢复面板、`kiana work show` 的状态时间线。
3. **并行但隔离**：worktree/CoW clone 隔离、有界队列、至少一次通知（`subagent/isolation.rs`、`work.rs`）。卖点句：「多个 agent 并行改代码，各自在隔离工作区；合并前必须过验收门。」表面：`/agents` 实时 transcript、`kiana work list` 的隔离路径、diff 预览。
4. **可审计的交付链**：追加式批准事实、收据、review gate、审计日志、OTel 追踪到 shell 命令（`approval.rs`、`audit`、`20-ops` 提案）。卖点句：「谁批准了什么、命令跑了什么、证据从哪来，都能导出。」这是企业采购的真正差异点，不是「多代理」本身。

包装规则：
- 头条永远不是「multi-agent」（已是商品），而是「可交付的工单」。多代理只是实现手段。
- 每个卖点旁必须有一个可复现 demo；第 5、8 步完成前不要把 Work 当卖点，只当内测能力。
- 把验收结果做成 CI 工件（work report JSON + 人类可读摘要），让差异点进入用户已有的工作流，而不是只存在于 TUI。
- 公开指标只报可测的：验收通过率、崩溃恢复率、审批时延、每个 Work 的成本；不要报「agent 数量」这类虚荣指标。
- 企业叙事按「策略锁定 + 审计导出 + 隔离」三件套讲，配置层用第 1 步的 policy 锁保证管理员能证明它生效（`kiana config explain` 的 origin/lock 输出就是证据）。
