# 桌面端 GUI 方案

核对时间：2026-11-25。仓库只读核对：只用 `grep`/`find`/`sed -n` 读片段，未修改任何文件，未运行 cargo、构建或测试。`crates/kiana-session/src/agent_session/` 正被另一任务拆分，本文对该目录只引用符号名，不依赖行号。产品资料只用产品名与功能词检索；版本是公开页面当日值，会随发布变化；查不到或来源冲突处写「待确认」。

**结论摘要**

- 推荐 **Tauri 2.12.7 壳 + React/TypeScript WebView + `kiana-host` sidecar**；MVP 用 stdio JSONL，协议复用并扩展既有 RPC，TUI/headless/GUI/daemon 共用一份 schema 与 `kiana-json` 投影。
- 真正的成本不在 GUI 框架，而在 host 协议：客户端审批回包、权限卡、会话列表、Work 类型化命令与事件、配置读写、checkpoint diff/restore 目前都缺。
- MVP 2–4 周（2–3 人）：会话侧栏、流式对话、内联审批卡、停止、模型/密钥/权限设置、Work 只读；验收看「能审批、能取消、能恢复」，不看截图数量。
- Work/Agent 是差异化：把 Work 做成带证据、验证、生命周期、Run 和审批轨迹的一等对象，而不是只展示聊天记录。
- 最大风险：Linux WebKitGTK 兼容、sidecar 签名/更新、协议字节兼容、审批参数泄漏，以及 DeepSeek Harness 公开资料之间的口径冲突（待确认）。

## 参照产品对比

| 产品 | 技术栈 | GUI↔核心通信 | 布局 | 亮点 | 来源 |
|---|---|---|---|---|---|
| DeepSeek Harness Desktop | Electron + Node「Desktop Host」+ Web 前端；Cordis 插件内核；profiles（web/headless/sdk/sdk-minimal/acp） | 官方文档：Desktop 默认监听系统分配端口、绑定 127.0.0.1，Web 层承载 RPC 与流；Node IPC 只承载生命周期 | 40 DIP 顶栏 + 可折叠侧栏；Welcome 600×700 填 API Key；设置/插件/账户/更新；无终端面板 | 任务时间线、会话状态面板、代码审阅页（GitHub PR/GitLab MR）、Git worktree、插件市场、连接器、ComputerUse、MCP 按需加载 | [官方架构文档](https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/docs/architecture.zh.md)、[桌面端 README](https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/apps/desktop/README.zh.md)、[新闻（第三方）](https://www.163.com/dy/article/LCEAAT4E05568W0A.html) |
| Claude Code Desktop | 闭源，技术栈未公开（待确认） | 未公开（待确认） | 会话侧栏、可拖拽分栏、内嵌终端/编辑器、diff 审阅、应用预览、PR 监控 | 并行会话 + git 隔离、worktree、side chat、connectors、桌面通知 | [官方文档](https://docs.anthropic.com/en/docs/claude-code/desktop)、[桌面改版博客](https://claude.com/blog/claude-code-desktop-redesign)、[审阅/合并博客](https://claude.com/blog/preview-review-and-merge-with-claude-code) |
| Codex（OpenAI） | Rust CLI + app-server；多前端（CLI/TUI、IDE 扩展、桌面、Web） | app-server 走 stdio 上的 JSON-RPC；server→client 审批请求；Thread/Turn/Item 模型 | 桌面端具体布局待确认 | 一套协议覆盖多个 surface；审批双向；schema 生成 | [官方 harness 文章](https://openai.com/index/unlocking-the-codex-harness)、[app-server 指南（第三方，细节待确认）](https://codex.danielvaughan.com/2026/04/15/codex-app-server-complete-guide) |
| OpenCode | Electron + SolidJS（第三方文档口径） | utilityProcess sidecar 跑本地 HTTP server，仅绑 127.0.0.1；Node IPC 管生命周期 | 待确认 | 零配置 sidecar、崩溃隔离、loopback | [DeepWiki（第三方）](https://deepwiki.com/sst/opencode/6.7-desktop-applications) |
| Goose | Rust core + Tauri 2 桌面壳（官方博客；具体版本待确认）+ ACP | ACP JSON-RPC over stdio；远程传输在推进中 | 聊天 + 扩展；细节待确认 | 一个 ACP server 统一 TUI/桌面/IDE；Tauri 降低包体与内存（官方口径） | [Goose ACP/TUI 博客](https://goose-docs.ai/blog/2026/04/08/goose-acp-and-new-tui)、[ACP 总览](https://agentclientprotocol.com/overview/introduction) |
| Zed | 原生 Rust + GPUI | ACP over JSON-RPC stdio；agent 作为子进程 | Agent Panel + Threads Sidebar | 编辑器原生 agent、ACP Registry、多 agent | [Zed 外部 agent 文档](https://zed.dev/docs/ai/external-agents)、[ACP 总览](https://agentclientprotocol.com/overview/introduction) |
| Kiana 现状 | Rust workspace（32 crate，edition 2024）+ ratatui TUI + stdio RPC + GET-only daemon | 进程内 `AgentSession` + 事件广播；RPC JSONL 33 命令；daemon SSE/WS 只读 | TUI 终端布局；无 GUI | Work/Agent/Run/Context/Event、审批 broker、Work 账本/验证、checkpoint | 仓库路径见下一节 |

### DeepSeek Harness 桌面版（详写）

#### 版本与发行

- 公开资料出现 **0.2.2-rc.2** 与 **0.2.3-alpha.1** 两个口径：前者来自安装包/README 线索，后者来自 2026 年新闻页；两者可能不是同一渠道或同一时间点，具体以官方发布页为准，**待确认**。
- 下载页出现 `deepseekdsh.com` 与 `deepseekagent.io` 两个社区/分发页；它们是否为官方渠道、是否校验签名，**待确认**。方案不应绑定任何单一域名，只把「签名安装包 + 自动更新」作为要求。
- 架构描述以官方仓库 `docs/architecture.zh.md` 为主；镜像/分叉文档只作旁证。

#### 进程与通信

- Cordis 插件内核；profiles 至少包括 `web`、`headless`、`sdk`、`sdk-minimal`、`acp`；桌面端使用私有 `DSH_HOME/profiles/desktop`，与 Web/CLI profile 隔离。
- Electron 渲染进程之外有 Desktop Host；Node IPC 承载生命周期（启动、退出、窗口隐藏），Web 层用 HTTP/WebSocket 承载 RPC 与流。
- 官方文档写「Desktop 默认监听系统分配的端口，profile 配置可覆盖」，绑定 `127.0.0.1`；Web UI 默认 `127.0.0.1:3080`。
- **冲突**：某镜像/分叉文档写的是 framed byte pipes、明确不占用 loopback 端口。两者不能同时成立，本文以官方仓库为准，镜像说法标「待确认/版本漂移」，不作为设计依据。

#### 界面

- 顶部 40 DIP 的 title bar；左侧可折叠侧栏；Welcome 页 600×700，要求填 API Key；设置页、插件页、账户与更新状态集中在侧栏底部。
- 会话列表、草稿、滚动位置在窗口隐藏后保留；说明它把「关窗」当隐藏而不是退出，后台任务继续跑。
- 没有终端面板。这是一个有意的简化：它把执行细节收进工具卡/时间线，而不是给用户一个 PTY。对 coding agent 来说这是取舍，Kiana 不应照搬。
- 0.2.3-alpha.1 的公开介绍提到任务时间线、会话状态面板、Auto review、面向 GitHub PR/GitLab MR 的 Code Review 页、Git worktree、插件市场、7 个连接器、Windows 上的 ComputerUse、MCP 按需加载；这些属于版本相关功能，是否已进入稳定版**待确认**。

#### 可借鉴 / 不照搬

| 借鉴 | 原因 | Kiana 的做法 |
|---|---|---|
| 会话侧栏 + 任务时间线 | 长任务需要「现在在做什么」的稳定视图，聊天流不够 | 侧栏会话 + Work 分组；主区顶部计划/todo 条；Work 详情页时间线 |
| 只读 Code Review 页 | 把 diff、PR/MR 状态、审阅意见放在一个可回看的页面 | v1 做 checkpoint diff 审阅页；不依赖 GitHub 才能用 |
| Git worktree 隔离 | 并行任务不互相污染工作区 | 复用现有 Work isolation 字段；GUI 显示每个 Run 的隔离目录与分支 |
| 插件市场 | 扩展发现与安装的产品化 | v2 做声明式插件面板与市场；不在 MVP |
| 关窗隐藏 + 后台继续 | 长任务不应因关窗被杀 | 托盘 + host 生命周期；明确「退出」与「关窗」 |
| 不照搬 |  |  |
| Electron 体积/内存 | 与 Rust 核心集成差，安全面更大 | Tauri 2；sidecar 隔离核心 |
| 无终端 | coding agent 需要跑测试、看输出、交互式命令 | v1 提供 host 侧 PTY + xterm.js |
| 本地 HTTP 大面 | 端口、Origin、CSRF、token 管理复杂 | MVP 只走 stdio；WS 仅在 v1 后按需开启，绑 127.0.0.1 + token |
| Cordis 级插件内核 | 学习/维护成本高，GUI 与核心耦合深 | 先做稳定协议与声明式 UI，不把插件内核搬进 GUI |

#### 对 Kiana 的结论

DeepSeek Harness 值得学的是**信息架构**（会话/任务/审阅三件事）和**生命周期**（关窗不杀任务、后台继续），不是它的 Electron 实现或插件内核。Kiana 用 Tauri + sidecar 能得到更小的包体、更清晰的 Rust 边界；用 Work 账本还能提供它没有的「证据 + 验证 + 审批轨迹」。

### 主要来源

- DeepSeek Harness 官方架构：<https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/docs/architecture.zh.md>
- DeepSeek Harness 桌面端 README：<https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/master/apps/desktop/README.zh.md>
- DeepSeek Harness 桌面介绍（社区页，待确认）：<https://deepseekdsh.com/desktop>、<https://deepseekagent.io/dsh-desktop>
- DeepSeek Harness 0.2.3-alpha.1 报道（第三方）：<https://www.163.com/dy/article/LCEAAT4E05568W0A.html>
- Claude Code Desktop：<https://docs.anthropic.com/en/docs/claude-code/desktop>、<https://claude.com/blog/claude-code-desktop-redesign>、<https://claude.com/blog/preview-review-and-merge-with-claude-code>
- Codex：<https://openai.com/index/unlocking-the-codex-harness>、<https://codex.danielvaughan.com/2026/04/15/codex-app-server-complete-guide>
- OpenCode 桌面（第三方）：<https://deepwiki.com/sst/opencode/6.7-desktop-applications>
- Goose：<https://goose-docs.ai/blog/2026/04/08/goose-acp-and-new-tui>
- Zed / ACP：<https://zed.dev/docs/ai/external-agents>、<https://agentclientprotocol.com/overview/introduction>

## Kiana 现有可复用接口与缺口（证据路径）

以下为仓库核对结果。`crates/kiana-session/src/agent_session/mod.rs` 正在被拆分，行号会漂移，故只写符号名；其余文件给符号名与行号。

### 接口盘点核对

| 盘点说法 | 核对结果 | 结论 |
|---|---|---|
| `crates/kiana-session/src/agent_session/agent_session_runtime.rs` | 实际是 `crates/kiana-session/src/agent_session_runtime.rs`，`AgentSessionRuntime` L374 | 路径修正 |
| `RpcCommand` 是 L262 的 struct | 实际是 `pub enum RpcCommand` L262 | 类型修正 |
| `RpcServer` 在 L1068 | `pub struct RpcServer` L623；L1068 是 `pub async fn run` | 行号修正 |
| `RpcUiContext` 在 L635 | 实际 L2224 | 行号修正 |
| `crates/kiana-session/src/subagent.rs` | 实际是 `crates/kiana-session/src/subagent/` 目录（`work.rs`、`work_store.rs`、`work_graph.rs`、`verify.rs`），会话侧入口在 `agent_session/subagent.rs` | 路径修正 |
| RPC 不支持 `extension_ui_response` | 服务端 `handle_input_line` L1227-1232 已处理并按 id 解析 pending oneshot；缺的是 `RpcClient` 的公开发送 API（`send` 是私有 L1138） | 结论修正：服务端有，客户端 SDK 缺 |
| daemon 违反 `kiana-json` 硬约束 | `EventFeed::publish` L356 最终仍走 `kiana_json::js_object::stringify` L374；但 `app.rs` `run_daemon_mode` L2751 在 L2767 用 `serde_json::to_value(event)` 且绕过 `to_json_event` 投影/键序重排 | 降级为「事件 schema/键序分叉」，不是字符串序列化违规 |
| `SessionManager` 在 kiana-session | 实际在 `crates/kiana-session-core/src/session_manager.rs`，`SessionManager` L4960 | 路径修正 |

### 可复用接口

| 能力 | 证据（路径 + 符号） | GUI 用法 |
|---|---|---|
| 会话事件流 | `crates/kiana-session/src/agent_session/types.rs` `AgentSessionEvent` L154（约 30 个变体，含 `PermissionRequested` L307、`PermissionDecided`、`PermissionDenied`、`TurnStart/End`、`MessageStart/Update/End`、`ToolExecutionStart/Update/End`） | GUI 主事件源；Work/后台/子 agent 事件需要新增桥接 |
| 事件桥模式 | `crates/kiana-interactive/src/interactive_mode/events.rs` `subscribe_to_agent` L193 用 `tokio::sync::mpsc::unbounded_channel`，`recv_many` L206 批量消费 | 可直接复制到 host：`!Send` 侧发送，Send 侧接收 |
| RPC 服务端框架 | `crates/kiana-rpc-print/src/rpc_mode.rs` `RpcServer` L623、`handle_command` L1268；`AgentSessionFacade` trait L143；`RpcSessionHost` trait L539 | 扩展命令的落点；host 与 TUI 共用 facade |
| RPC 客户端 | `crates/kiana-rpc-print/src/rpc_client.rs` `RpcClient` L425；`start` L481、`prompt` L693、`abort` L746、`get_state` L770、`switch_session` L912、`collect_events` L1039 | 协议行为的参考实现；缺审批回包 API |
| wire 投影 | `crates/kiana-rpc-print/src/json_event.rs` `to_json_event` L153、`to_wire_value` L244、`serialize_wire_line` L259、`serialize_event_line` L270、`reorder_wire_keys` L97 | GUI/daemon/TUI 必须共用；禁止 raw `serde_json` 写协议流 |
| 事件日志/重放 | `crates/kiana-rpc-print/src/event_feed.rs` `EventFeed` L244、`publish` L356；`DEFAULT_QUEUE_CAPACITY=4096` L44、`MAX_AHEAD=1024`、`HEARTBEAT_INTERVAL_SECS=15`；durable log 带 `seq`、`since` 重放、`latest_page`、`SeqCursor` | GUI 断线重连/补事件的现成机制；RPC stdio 目前没有 |
| 会话管理 | `crates/kiana-session-core/src/session_manager.rs` `SessionManager` L4960、`list` L5525、`list_all` L5588、`list_all_in` L5706 | 侧栏会话列表的后端；需要新 RPC 命令暴露 |
| 审批 broker | `crates/kiana-session/src/approval_broker.rs` `ApprovalStatus` L115、`ApprovalView` L145、`ApprovalRequestInput` L339、`ApprovalOutcome` L360、`fold_approvals` L218、`ApprovalBrokerHandle` L396；TTL `DEFAULT_APPROVAL_TTL_MS=600_000` L34；custom entry 类型 L25-29 | 审批卡的数据模型；TTL 与 first-wins 语义已定 |
| 权限卡类型 | `crates/kiana-ext-api/src/ui.rs` `PermissionCardRequest` L113（tool_name/args/cwd/decision_reason/always_scopes/dangerous；args 可能含密钥，只能 UI 展示）、`card_title`、`PermissionCardChoice` L247（AllowOnce/AllowAlways(scope)/Reject(reason)）、`PermissionScopeKind`（Session/Local/Project）、`trait ExtensionUiContext` L548、默认 `permission_card` L565 | GUI 审批卡的字段与三种选择直接复用；RPC 侧未覆盖 `permission_card` |
| Work 账本/生命周期 | `crates/kiana-session/src/subagent/work_store.rs` `WorkState` L741（仅 Running/Terminal）、`WorkRecord` L765、`WorkLifecycle` L898（open/running/awaiting_approval/submitted/accepted/user_accepted_unverified/needs_manual_reconciliation/rejected/closed/archived）、`WorkHeader` L980（Work v2 状态唯一权威，runs 按 runId 索引）；`WorkStore`/`DurableWorkStore` | Work 看板/详情页的数据源；GUI 只读展示即可先落地 |
| Work 结果/验证 | `crates/kiana-session/src/subagent/work.rs` `WorkResult` L458、`WorkEventKind` L627、`WorkEvent` L650、`WorkEventSink` L670、`emit_work_event` L1267、`encode_work_event` L1300；`crates/kiana-session/src/subagent/verify.rs` `WorkVerification` L61、`WorkVerdict` L88、`WorkAcceptanceDecision` L110、`verify_work` L137 | Evidence/Verification/Verdict 面板；注意 `WorkEventSink` 是库内 best-effort，不是 wire |
| checkpoint | `crates/kiana-session/src/checkpoint/mod.rs` `CheckpointManager` L237、`ensure_checkpoint` L271、`take_checkpoint` L309、`latest_checkpoint` L346、`ledger` L356、`restore` L371、`prune` L537、`RestoreTransaction` L970、`RetentionPolicy` L911；私有 git dir，按 workdir ref/index/metadata，不碰用户 `.git` | diff 审阅/还原的引擎；当前无公开 diff 函数、无 RPC |
| 设置 | `crates/kiana-config/src/settings/mod.rs` `SettingsManager` L1162、`create` L1180、`get_settings` L1348、`reload` L1373、`update_project_permissions` L1435、`flush` L1505、typed setters；layers/`origins`/`diagnostics`/`fingerprint` | 设置页唯一写入者；GUI 不另建配置存储 |
| 权限/沙箱 | `crates/kiana-permissions/src/mode.rs` `PermissionMode` L10（ReadOnly/Workspace/Default/AcceptEdits/BypassPermissions）；`crates/kiana-sandbox/src/execution_policy.rs` 从环境变量 `KIANA_SANDBOX_POLICY` 读 read-only/workspace-write/danger-full-access | 权限模式选择；沙箱不是 settings.json，GUI 只能展示/要求重启 |
| 扩展 UI 抽象 | `crates/kiana-ext-api/src/ui.rs` `ExtensionUiContext` L548（9 个方法：select/confirm/input/editor/notify/setStatus/setWidget/setTitle/set_editor_text）；`crates/kiana-interactive/src/interactive_mode/extension_ui/mod.rs` `InteractiveUiContext` L769、`permission_card` L872、`UiMessage` mpsc + oneshot | GUI 实现同一 trait；TUI 是参考实现 |
| 本地认证模式 | `crates/kiana-coding-agent/src/ide/lockfile.rs` `authToken` 字段、`connect_for_workspace`；`crates/kiana-env/src/frame.rs` REQUEST=1/RESULT=2/ERROR=3/EVENT=4/CANCEL=5/PING=6、`MAX_FRAME=16MiB` | host lockfile + 本地 token 的参考；frame 协议只作旁证，不复用为会话协议 |
| 打包入口 | `crates/kiana-coding-agent/src/cli/args.rs` `--serve`/`--serve-addr`（默认 127.0.0.1:0）/`--serve-token` L238-243；`crates/kiana-coding-agent/src/bin/kiana-rpc.rs` 强制 `--mode rpc`，current-thread tokio + LocalSet | MVP 可先复用 `kiana-rpc` 作为 host 二进制，稳定后再抽 crate |

### 缺口

| # | 缺口 | 证据 | 对 GUI 的影响 | 建议 |
|---|---|---|---|---|
| 1 | `RpcClient` 不能发 `extension_ui_response` | 服务端 `handle_input_line` L1227-1232 已处理；`send` 私有 L1138；`handle_line` L1716 只解析 `type=="response"` 的已知 id，其余广播 | GUI SDK 无法回答审批/对话框 | P0：加 `respond_ui(request_id, value)`；补 typed 模型与测试 |
| 2 | `RpcUiContext` 没有覆盖 `permission_card` | 只有 `InteractiveUiContext` 覆盖（`extension_ui/mod.rs` L872）；RPC 落到 trait 默认 select | 审批只能退化成下拉框，无法展示 tool/target/cwd/reason/scope/danger | P0：实现结构化 `permission_card` 请求/响应 |
| 3 | UI 请求只有 9 个标准方法 | `RpcExtensionUIRequestType` L776、`RpcExtensionUIRequest` L807；`custom()` 返回 `Box::new(())` L2550；`get_editor_component()` None L2584；`get_all_themes()` 空 L2592；`set_theme` 直接报错 L2600 | 扩展的自定义 UI、主题选择在 GUI 不可用 | MVP 只做 9 个标准方法 + 权限卡；自定义组件 P2 用声明式协议 |
| 4 | `dialog` 没有默认超时 | `RpcUiContext::dialog` L2244；`(None, None)` 分支只 `receiver.await.ok()`，无默认 timeout；broker 有 600s TTL | 客户端不答会挂住审批链 | P0：对话框默认超时 + 失败关闭；审批以 broker TTL 为准 |
| 5 | 没有会话列表命令 | `RpcCommandType::ALL` L159 只有 33 项，无 sessions.list；`SessionManager::list` 未暴露 | 侧栏无法列历史会话 | P0：`sessions.list/get/resume` |
| 6 | Work 只有 6 个字符串分发命令 | `rpc_mode.rs` L1392-1512 仅 `work.approvals/approve/deny/verify/accept/reject`；无 create/list/get/runs/graph/recover/close/fork；不是 typed enum | 做不出 Work 看板/详情/操作 | P0 只读：`work.list/get/runs/graph`；P1 写操作全部 typed |
| 7 | Work 事件不在 wire 上 | `WorkEventSink` L670 只是库内非阻塞回调；`AgentSessionEvent` L154 无 Work 变体 | Work 状态只能轮询，无法实时 | P1：host 桥接 `work.event` + `work.get` 对账；WorkStore 是权威 |
| 8 | 后台任务没有命令/事件 | `AgentSession::list_background_tasks` 存在；`AgentSessionEvent` 无后台变体 | 后台任务面板无法做 | P1：`background.list/stop/output` + 事件 |
| 9 | 没有配置/认证/MCP/记忆/快捷键命令 | 33 个命令里均没有；`SettingsManager` 只在进程内 | GUI 设置页无法安全写入，直接改文件会与 SettingsManager 竞争 | P0：`config.get/set/reload/origins/diagnostics`、`auth.*`；P1：`mcp.*`、`memory.*`、`keybindings.*` |
| 10 | checkpoint 没有 RPC | `CheckpointManager::restore` L371 等存在，但无 diff/restore 命令 | diff 审阅/回滚做不了 | P1：`checkpoint.list/diff/restore`，带确认与审计 |
| 11 | daemon 只读且事件 schema 分叉 | `daemon.rs` 模块文档 L5-9（GET `/events` SSE/WS、`/events/latest`、`/healthz`）；非 GET 405 L147-149；`app.rs` L2767 raw `serde_json::to_value`，绕过 `to_json_event`/`reorder_wire_keys` | GUI 若接 daemon 会看到与 RPC 不同的事件形状/键序 | 先修投影再谈 GUI 接 daemon；写通道留 v2 |
| 12 | RPC 没有 seq/replay/snapshot | `EventFeed` 有 `seq`/`since`/`latest_page`/`SeqCursor`，stdio RPC 事件没有 | 断线/重连/重启会丢事件 | P1：协议 v2 加 `seq` + `events.replay` + `session.snapshot` |
| 13 | `RpcSessionState` 字段不够 | `RpcSessionState` L659 只有 model/thinkingLevel/isStreaming/isCompacting/steeringMode/followUpMode/sessionFile/sessionId/sessionName/autoCompactionEnabled/messageCount/pendingMessageCount | 计划、Work、后台、审批摘要都要额外请求 | P1：加字段或 `session.snapshot` |
| 14 | `custom()` 返回 `Box<dyn Any>` | `rpc_mode.rs` L2550 | 无法跨进程序列化扩展自定义组件 | P2：声明式 UI schema；MVP 明确不支持 |
| 15 | 没有 GUI crate / 打包 | `Cargo.toml` 32 workspace members、5 个 bin；无 GUI crate；`kiana-ui-kit/src/lib.rs` 86 行，只有 9 个终端渲染 helper | 要从零建前端与打包流水线 | P0：新前端目录 + `kiana-host`；Rust 依赖变更同步 `ARCHITECTURE.md` 附录 A |
| 16 | 多客户端写同一会话的语义未定义 | `SessionManager`/`AgentSession` 是进程内 `&mut` 风格；RPC/TUI/daemon 没有统一写锁 | GUI + TUI 同时写会损坏会话 | P0：host 单写者 + lockfile；其他 attach 只读；语义待确认 |
| 17 | RPC 的主题/header/footer 是 no-op | `set_theme` 报错 L2600-2605、`get_all_themes` 空 L2592 | TUI 主题与 GUI 主题无法共用 | GUI 自己做主题；P2 定义映射，不强行统一 |

## 技术选型

评估日期 2026-11-25。版本以 crates.io API 与官方 release 页为准；未注明日期的具体小版本在实现时 pin，不在本文编造。

| 方案 | 当前版本 | 发布日 | 备注 |
|---|---|---|---|
| Tauri 2 | 2.12.7 | 2026-11-18 | 核心 crate；插件版本独立，不要拿插件版本当 Tauri 版本 |
| Electron | 45.2.2 | 2026-11-04 | 官方 stable release |
| egui | 0.37.0 | 2026-10-15 | immediate mode |
| iced | 0.14.0 | 2025-12-07 | retained/Elm 风格 |
| Slint | 1.19.1 | 2026-11-24 | DSL；许可证按分发方式确认 |
| gpui | 0.2.2 | 2026-10-30 | Zed 的 GPUI；crates.io 包与 Zed 主干的同步关系待确认，生态早期 |

来源：<https://crates.io/api/v1/crates/tauri>、<https://releases.electronjs.org/release/v45.2.2>、<https://crates.io/api/v1/crates/egui>、<https://crates.io/api/v1/crates/iced>、<https://crates.io/api/v1/crates/slint>、<https://crates.io/api/v1/crates/gpui>。

| 维度 | Tauri 2（Rust 壳 + Web 前端） | Electron | 原生 Rust GUI（egui/iced/gpui/slint） | 本地 Web UI（daemon + 浏览器） |
|---|---|---|---|---|
| 与 Rust 核心集成 | 强：壳是 Rust，可直接依赖 workspace crate；但 UI 逻辑在 WebView，核心仍不能跑在 Tauri 的 async runtime 上 | 弱：Rust 核心要 sidecar 或 Node native addon；主进程是 JS | 最强：同进程直接调用，无序列化；但 GUI 与 tokio LocalSet 的事件循环仍要桥接 | 强：daemon 已有；但当前只读，写通道要新做 |
| `!Send`/`LocalSet` 约束 | 不能把 `AgentSession` 放进 Tauri `State` 或跨 await 持有；必须专用 std 线程 + current-thread runtime + LocalSet，或 sidecar | 必须 sidecar；Electron 无法安全承载 `!Send` 核心 | egui/iced 可在主线程或专用线程；gpui/slint 的线程模型需逐项确认；核心仍建议专用线程，GUI 线程只收事件 | 天然隔离：HTTP/WS 边界；daemon 进程内自己跑 LocalSet |
| 包体与内存 | 小到中：用系统 WebView（Win WebView2 / macOS WKWebView / Linux WebKitGTK）；无统一基准，待实测 | 大：自带 Chromium；通常显著大于 Tauri，待实测 | 最小：无 WebView；但富文本/diff/终端要自己写 | 客户端零安装；daemon 常驻，浏览器内存另计 |
| 跨平台（Win/macOS/Linux deb） | 三平台；Linux 出 deb/rpm/AppImage/Snap/Flatpak/AUR；Linux 依赖 `libwebkit2gtk-4.1-dev` 等，发行版 WebKitGTK 差异是主要风险 | 三平台一致（自带 Chromium）；Linux 打包 deb/AppImage/rpm 成熟 | 三平台可编译；字体、输入法、无障碍、Wayland 要逐项测 | 浏览器跨平台；无桌面集成（托盘/通知/文件对话框弱） |
| 前端生态与开发速度 | 快：React/Vue/Svelte 任选；markdown、diff、xterm.js、虚拟滚动都有成熟库 | 最快：生态最大、招聘容易 | 慢：复杂文本、富媒体、diff、终端组件要自研；gpui 文档仍早期 | 最快：Web 技术栈；但产品形态是网页，不是桌面应用 |
| 自动更新与签名 | 内置 updater，签名是强制项；Linux deb/rpm 通常交给包管理器，内置 updater 主要覆盖 AppImage（具体分发策略待确认） | Squirrel 覆盖 macOS/Windows；Linux 官方教程不覆盖，需 electron-builder/第三方，待确认 | 自建更新器与签名；工作量大 | 无桌面自动更新；靠包管理器/容器/部署系统 |

来源：<https://tauri.app/start/prerequisites/>、<https://tauri.app/distribute/>、<https://tauri.app/plugin/updater/>、<https://www.electronjs.org/docs/latest/tutorial/updates>。

### 推荐

**Tauri 2.12.7 壳 + React/TypeScript WebView + `kiana-host` sidecar。**

理由：

1. **边界最干净**：Tauri 只负责窗口、WebView、更新、文件对话框、通知、托盘；agent 核心在独立 host 进程里跑 current-thread tokio + LocalSet。`!Send` 不会被 Tauri 的多线程 runtime 破坏，host 崩溃也不会带走 UI。
2. **开发速度**：会话流、markdown、thinking、diff、文件树、xterm.js 在 Web 生态里都是成熟件；用原生 GUI 在 2–4 周内做不出同等完成度。
3. **包体与安全面**：比 Electron 小，不需要在渲染进程开 Node；本地默认只走 stdio，不暴露端口。
4. **协议复用**：host 可以复用 `AgentSessionFacade`、`RpcServer` 的 dispatch 结构、`kiana-json` 投影和 `EventFeed` 的 seq/replay 思路；TUI/headless 不需要另写一套。
5. **可撤退**：如果 Linux WebKitGTK 阻塞，协议不变，壳可以在一周内换 Electron 做 spike；这是把 GUI 框架当可替换层，而不是把产品绑死在 Tauri 上。

不选 Electron 作为首选：包体/内存/Node 安全面不划算，且 Rust 核心仍要 sidecar，等于多一层。只有「WebKitGTK 在目标 Linux 发行版上不可用」且「必须立刻出货」时才切。

不选原生 Rust GUI 作为首选：egui 的富文本/输入法/无障碍弱，iced 生态小，gpui 仍早期，Slint 的 DSL 与许可证要额外评估；它们适合做轻量启动器/托盘/性能面板，不适合做首版主界面。

本地 Web UI 不作为主形态：当前 daemon 只读，浏览器也拿不到托盘、通知、文件对话框、自动更新。它可以作为 v2 的观察端/远程端，与桌面端共用协议。

**前提**：团队里要有前端；如果没有，Tauri 的优势减半，务实的选择是先做本地 Web UI + daemon 写通道，或先招一个前端。Rust 侧新增依赖必须 pin 版本并同步 `ARCHITECTURE.md` 附录 A；前端依赖用 lockfile 固定并做供应链审计。

## 架构

### 进程模型

| 方案 | 做法 | 优点 | 缺点 | 结论 |
|---|---|---|---|---|
| A. 同进程 | Tauri 壳内起一个 std 线程，线程里 current-thread tokio + LocalSet 持有 `AgentSession`，用 mpsc 与 Tauri command 通信 | 少一个进程；部署简单 | 壳崩溃/升级会带走 agent；`!Send` 容易误传；Tauri 生命周期与 host 耦合 | 只作为单窗口应急方案 |
| B. sidecar（推荐） | 每个工作区一个 `kiana-host` 子进程，Tauri 启动/监管；stdio JSONL 通信 | 崩溃隔离；可多窗口 attach；TUI/headless 可复用同一 host；易做单写者 | 多一个进程；要处理签名、生命周期、僵尸进程 | **MVP/v1 采用** |
| C. daemon attach | GUI 连已有 daemon 的 SSE/WS | 远程/多客户端天然 | 当前只读；事件 schema 分叉；写通道与鉴权未做 | v2 远程方向，不作为首版 |

推荐 B 的具体约定：

- `kiana-host` 先作为 `kiana-rpc` 的一个 profile/参数落地（复用 current-thread + LocalSet），稳定后抽成独立 crate/binary；不要第一天就大重构。
- 启动参数带工作区路径；**token 不走 argv**（`ps` 可见），用继承的环境变量或 stdin 握手。建议 `KIANA_HOST_TOKEN` + 一次性 nonce。
- 一个工作区一个 host；多窗口连同一个 host；host 内单写者，其他 attach 只读。
- host 持有：`AgentSession`、`WorkStore`/`WorkLifecycle`、`CheckpointManager`、`SettingsManager`、MCP、memory；壳持有：窗口、WebView、更新、托盘、通知、文件对话框。
- v1 的终端 PTY 放 host：与 cwd/env/权限/审计一致；壳只渲染 xterm.js。MVP 不做终端。
- 生命周期：关窗默认隐藏，host 继续跑；托盘显示运行中 Work/后台任务数；显式「退出」才停 host。host 崩溃时 UI 保留，提示重启并从 `sessions.resume` 恢复。
- lockfile：`~/.kiana/desktop/hosts/<workspace-key>.json`，0600，含 pid、启动时间、协议版本、可选端口；参考 `ide/lockfile.rs` 的 `authToken` 模式。stale lock 要能检测并清理。
- 默认不监听 TCP。v1 若加 WebSocket，只绑 `127.0.0.1:0`，token + Origin 校验 + CSP；不默认开远程。

### 协议

**原则：复用现有 RPC 的 JSONL 帧与命令命名，新增版本化 envelope 和 typed 方法；不另造一套 transport。** 所有进入协议流/磁盘的 JSON 必须走 `kiana-json`；事件必须经 `to_json_event`/`serialize_event_line`（或等价的统一投影），禁止 raw `serde_json` 写 wire。

MVP 直接在 `kiana-rpc-print` 里加类型与方法（最快）；v1 抽 `kiana-protocol` crate，TUI/headless/host/daemon 共用。不要先做大而全的 schema 再写功能。

| 能力 | MVP 方法（新增标 +） | 说明 |
|---|---|---|
| 握手 | `+ hello` | `v`、客户端名/版本、capabilities、`lastSeq` |
| 会话 | `+ sessions.list`、`+ sessions.get`、`+ sessions.resume`；复用 `new_session`/`switch_session`/`fork`/`clone` | 列表分页；返回 id/title/cwd/updatedAt/model/messageCount/isStreaming/workCount |
| 对话 | 复用 `prompt`/`steer`/`follow_up`/`abort`/`clear_queue`/`bash`/`abort_bash` | 现有 33 命令里已覆盖 |
| 审批/对话框 | 复用 `extension_ui_response`（服务端已有 L1227-1232）+ `+ permission_card` 请求类型 | 客户端要有公开 `respond_ui`；权限卡三种选择 |
| Work 读 | `+ work.list`、`+ work.get`、`+ work.runs`、`+ work.graph` | 只读展示；字段对齐 `WorkHeader`/`WorkResult`/`WorkVerification` |
| Work 写 | `+ work.create/submit/verify/accept/reject/close/fork/recover` | 全部 typed；替代现有 6 个字符串分发；accept 的 force 必须带 reason |
| Work 事件 | `+ work.event` 通知 | host 桥接 `WorkEventSink`；丢失时用 `work.get` 对账 |
| 配置 | `+ config.get/set/reload/origins/diagnostics` | `set` 带 `expectedFingerprint`/scope；返回新 fingerprint |
| 认证 | `+ auth.list/set/delete` | 密钥 write-only；返回值只给是否存在/掩码 |
| MCP | `+ mcp.list/upsert/remove/reload` | 写 `mcp.json`；项目级需 trust |
| 记忆 | `+ memory.list/search/delete` | user/project 两个 scope |
| 快捷键 | `+ keybindings.get/set` | 写 `keybindings.json` |
| Checkpoint | `+ checkpoint.list/diff/restore` | diff 按 turn/workdir；restore 要确认与审计 |
| 后台任务 | `+ background.list/stop/output` | MVP 只读可选；v1 完整 |
| 事件恢复 | `+ events.replay`、`+ session.snapshot` | v1 完整；MVP 可先 `lastSeq` 内存重放 |
| 取消 | 复用 `abort`；host 内沿链传 `CancellationToken` | 不用轮询/超时替代取消语义 |

**Envelope（v1）**

```json
{"v":1,"id":"c-42","method":"work.get","params":{"workId":"w-..."}}
{"v":1,"id":"c-42","result":{"...": "..."}}
{"v":1,"id":"c-42","error":{"code":"work_not_found","message":"...","retryable":false}}
{"v":1,"seq":1024,"type":"session.event","event":{"type":"message_update","..." : "..."}}
{"v":1,"seq":1025,"type":"work.event","event":{"workId":"w-...","event":{"type":"terminal"}}}
{"v":1,"id":"srv-7","method":"approval.request","params":{"approvalId":"a-...","expiresAt":0}}
```

说明：

- 一行一个 JSON 记录，UTF-8，`\n` 结尾；字符串内的换行由 `kiana-json` 转义，不会破坏分帧。WebSocket 用同样的 JSON 文本帧。
- `id` 客户端生成，服务端原样回；服务端主动请求用 `srv-` 前缀，客户端回 `{"id":"srv-7","result":...}`。
- `seq` 由 host 单调递增；只有需要重放的事件带 `seq`。增量 `message_update` 可合并，审批/`turn_end`/`agent_settled` 不可丢。
- `error.code` 稳定、可枚举；`message` 只给人看；`details` 可选且必须脱敏。
- 时间统一毫秒；id 统一字符串；枚举用 snake_case 稳定字符串。
- `work.create` 带 `clientRequestId` 做幂等去重，防止 GUI 重试建出两个 Work。
- 未知方法/事件：方法报 `method_not_found`；事件忽略但计数，便于版本协商。

**审批往返**

1. 工具策略进入 Ask，`ApprovalBrokerHandle` 建请求，发出 `PermissionRequested`；host 转成 `approval.request`，带 `approvalId`、`toolCallId`、`toolName`、目标（命令/路径/URL）、`cwd`、`decisionReason`、`alwaysScopes`、`dangerous`、`expiresAt`。
2. GUI 渲染内联卡：标题用 `PermissionCardRequest::card_title` 的口径；`args` 只在 UI 显示，不写日志、不进 transcript、不进 telemetry。
3. 用户选 `AllowOnce` / `AllowAlways(scope)` / `Reject(reason)`；host 校验 id，first-wins。
4. host 写 `kiana.approval.decision` custom entry，发 `PermissionDecided`；允许则继续执行，拒绝则把错误返回给模型/工具。
5. 600s TTL 到期、客户端断开、host 退出：一律失败关闭（denied/expired），发 `PermissionDenied`/resolved 事件；迟到的决定返回 `approval_expired`，不改状态。
6. UI 必须能显示「已过期/已被其他窗口处理」，避免用户以为还在等。

**取消**

1. GUI 发 `abort`（带 turn id 更好）；host 把 `CancellationToken` 传到 agent/tool。
2. 工具被杀、流停止；host 发 `turn_end` 和 `agent_settled`。
3. GUI 收到 `agent_settled` 才解锁输入框；若工具不响应取消，host 报 `cancel_timeout`，不要伪造 settled。

**配置读写**

1. GUI `config.get` 拿到值、每项 `origin`、`diagnostics`、`fingerprint`。
2. GUI `config.set {scope, patch, expectedFingerprint}`；host 交给 `SettingsManager` 校验/合并/原子写（`kiana-json`），返回新 fingerprint。
3. fingerprint 不匹配 → `config_conflict`，GUI 提示重新加载，不覆盖。
4. 密钥走 `auth.set`，只写不读；UI 只显示「已配置/掩码」。
5. 外部编辑文件 → `SettingsManager::reload` 检测；GUI 监听文件变化并提示。

**重连**

1. 客户端 `hello {lastSeq}`。
2. host 有日志则 `events.replay {since:lastSeq}`；没有或 gap 太大则 `session.snapshot`。
3. gap 后必须 `work.get`/`sessions.get` 对账，UI 标记「已重新同步」。
4. 未决审批在重连后重发 `approval.request`；已决的只发 resolved。

**事件与背压**

- `message_update` 以 16–33ms 合并；队列上限参考 `EventFeed::DEFAULT_QUEUE_CAPACITY=4096`。
- 可丢：纯增量文本；不可丢：审批、`turn_end`、`agent_settled`、Work 终态、错误。
- 丢弃后发 `resyncRequired`，GUI 用 snapshot 修复；不要让 UI 自己猜。
- 大 transcript 用 `sessions.get` 分页 + 前端虚拟滚动；不要一次性把整段历史塞进首帧。

### 与 TUI/headless 共用同一协议

- `AgentSessionFacade`（`rpc_mode.rs` L143）已经是现成的抽象：TUI 进程内直接实现/调用，host 通过 JSONL 暴露，headless 用同一投影输出。
- TUI 不需要「自己跟自己说话」走 JSONL；它用 in-process adapter 实现同一组方法。**共享的是 schema/方法/事件语义，不是传输层。**
- headless/print 与 GUI host 都必须经过 `to_json_event`/`serialize_event_line`；daemon 目前 `app.rs` L2767 的 raw `serde_json` 路径必须先改成同一投影，否则 GUI 接 daemon 会看到两套事件。
- 配置只有一个来源：`SettingsManager`。TUI 与 GUI 读写同一份 `settings.json`/`mcp.json`/`auth.json`/`keybindings.json`；GUI 只是编辑器。
- 测试：一份 golden fixture 同时喂 TUI adapter、host JSONL、print 输出；断言字节级一致（`kiana-json`）。新增命令必须同时更新 `RpcCommandType::ALL`、`as_str`、`RpcCommand` 分支（`rpc_types.rs` 的注释已写明，否则 `command_types_cover_33_literals` 会失败）。

### ASCII 架构图

```text
┌────────────────────────────────────────────────────────────────────┐
│ Tauri shell 进程                                                   │
│  ┌────────────────────────────┐      ┌──────────────────────────┐  │
│  │ WebView（React/TS）        │◄────►│ Rust shell               │  │
│  │ 侧栏/对话/diff/设置        │ IPC  │ 窗口/托盘/更新/通知/对话框│  │
│  │ 无 Node、无直接文件访问    │      │                          │  │
│  └────────────────────────────┘      └────────────┬─────────────┘  │
└───────────────────────────────────────────────────┼────────────────┘
                     stdio JSONL（MVP） / loopback WS（v1 可选）
┌───────────────────────────────────────────────────┼────────────────┐
│ kiana-host 进程（current-thread tokio + LocalSet，!Send）          │
│  ┌───────────────┐  ┌──────────────────┐  ┌─────────────────────┐  │
│  │ AgentSession  │  │ WorkStore /      │  │ CheckpointManager / │  │
│  │ 事件/审批     │  │ WorkLifecycle    │  │ Settings / MCP /    │  │
│  │               │  │                  │  │ Memory              │  │
│  └───────┬───────┘  └────────┬─────────┘  └──────────┬──────────┘  │
│          └───────────────────┼───────────────────────┘             │
│                 kiana-protocol（共享 schema + kiana-json）         │
└────────────────────────────────────────────────────────────────────┘
        ▲ stdio JSONL                         ▲ GET SSE/WS（只读）
┌───────┴────────┐                   ┌────────┴─────────┐
│ TUI / headless │                   │ daemon 观察端     │
│ 同进程 LocalSet│                   │ 浏览器/监控       │
└────────────────┘                   └──────────────────┘
```

### 关键时序（文字版）

1. **启动/恢复**：GUI 启动 → 读最近工作区 → spawn host → `hello` 协商 → `sessions.list` → `sessions.resume` → `session.snapshot` → 渲染；host 已在跑则直接 attach。
2. **提示/流式**：`prompt` → `agent_start` → `message_start`/合并的 `message_update` → 工具卡 `tool_execution_start/update/end` → `turn_end` → `agent_settled`。
3. **审批**：`approval.request` → 用户选择 → `extension_ui_response` → `PermissionDecided` → 继续/拒绝 → transcript 留痕。
4. **取消**：`abort` → `CancellationToken` → 工具退出 → `turn_end`/`agent_settled` → UI 解锁；超时单独报。
5. **配置**：`config.get`（fingerprint）→ `config.set`（expectedFingerprint）→ `SettingsManager` 原子写 → 新 fingerprint/origins。
6. **Work**：`work.list` → `work.get` → 订阅 `work.event` → 终态后 `work.get` 对账；审批走同一审批链。

## 界面与功能清单

### 布局

```text
┌ 标题栏：工作区 / 分支 / 运行中 Work / 搜索 / 通知 / 账户 ────────────────┐
├───────────────┬──────────────────────────────────┬───────────────────────┤
│ 侧栏          │ 对话区                           │ 右坞                  │
│ 项目切换      │ 面包屑：会话 / Work / Run        │ [审阅][文件][终端]    │
│ [会话][Work]  │ 计划 / todo 条                   │ [Work][子agent][后台] │
│ 搜索          │ 消息流（markdown/thinking/工具） │                       │
│ 会话列表      │ 审批卡（内联）                   │ diff / 文件树         │
│ Work 列表     │ 输入区（模型/思考/权限/发送）    │ 证据/验证/任务        │
│ 账户/设置     │                                  │                       │
├───────────────┴──────────────────────────────────┴───────────────────────┤
│ 状态栏：模型 · token/费用 · 沙箱 · 后台任务 · 连接状态                    │
└──────────────────────────────────────────────────────────────────────────┘
```

- **侧栏**：工作区切换器；Sessions/Work 分段；搜索；会话项显示状态点、模型、更新时间；Work 项显示生命周期徽章（`awaiting_approval`/`submitted`/`needs_manual_reconciliation` 要显眼）；底部账户、当前模型、用量、设置。
- **对话区**：面包屑（工作区/会话/Work/Run）；计划/todo 折叠条；消息流（markdown、thinking 折叠、工具卡、错误卡）；审批卡内联在触发它的工具调用下方；输入区有模型、thinking、权限模式、附件、发送/停止。
- **右坞**：审阅（checkpoint diff）、文件（树 + 只读预览/编辑器）、终端（v1）、Work（详情/证据/验证/图）、子 agent（树/状态）、后台任务（列表/输出）。
- **设置**：整页 modal，左侧分组；不要做成侧栏里的一个小抽屉。
- **全局**：命令面板（Cmd/Ctrl+K）、快捷键、通知、托盘、深浅色、空状态、首次信任对话框。

### 功能清单与工作量

估算假设：1 人日 = 1 pd；含前后端与测试，不含一次性设计系统建设（另加 5–8 pd）；误差约 ±30%。P0 以 2–3 人、2–4 周为前提；单人需 6–8 周并砍掉 Work 只读页。

| # | 功能 | 说明 | 优先级 | 人日 | 依赖/备注 |
|---|---|---|---|---|---|
| 1 | 应用壳/窗口/单实例/深链 | Tauri 壳、单实例锁、`kiana://` 深链、崩溃提示 | P0 | 3–4 | 托盘可后置 |
| 2 | 工作区选择/最近项目/信任 | 目录选择、最近列表、项目 trust 提示 | P0 | 2–3 | trust 规则复用现有 |
| 3 | 会话侧栏/列表/新建/切换/搜索 | `sessions.list/get/resume`；分页；状态点 | P0 | 4–5 | 新协议命令 |
| 4 | 对话流/markdown/thinking/工具卡/虚拟滚动 | 流式渲染、代码高亮、折叠、复制、错误态 | P0 | 8–10 | 前端大头 |
| 5 | 审批卡 | 权限卡字段、三种选择、TTL、过期/他窗已决 | P0 | 5–7 | 含 `permission_card` 与 `respond_ui` |
| 6 | 停止/取消/队列/错误态 | 停止按钮、队列、`agent_settled` 解锁、cancel_timeout | P0 | 2–3 | `CancellationToken` |
| 7 | 模型/思考级别/权限模式切换 | 现有 RPC 命令 + UI 状态 | P0 | 2–3 | 无新后端 |
| 8 | 设置：模型与密钥 | provider/model 列表、默认模型、auth 写入、连通性测试 | P0 | 4–5 | `config.*`/`auth.*` |
| 9 | 设置：权限与沙箱基础 | 权限模式、规则表、沙箱只读展示、重启提示 | P0 | 2–3 | 沙箱是 env，不写 settings |
| 10 | 设置页框架/导航/诊断 | 分组导航、origin 展示、diagnostics、打开文件、重载 | P0 | 3–4 | 所有设置页的壳 |
| 11 | Work 列表/详情（只读） | 生命周期、runs、result、verification、approvals | P0 | 4–6 | `work.list/get`；selling point |
| 12 | 打包/CI/开发构建 | macOS arm64、Windows x64、Ubuntu deb；签名占位 | P0 | 3–5 | 签名在 P1 完成 |
| 13 | diff 审阅（只读） | 逐 turn/workdir、文件树、并排/统一、跳过原因 | P1 | 6–8 | 有余量可提前到 MVP |
| 14 | diff 还原/回滚 | 单文件/全部、确认、审计、失败回滚 | P1 | 4–6 | `RestoreTransaction` |
| 15 | 文件树/只读预览 | 工作区树、搜索、语法高亮 | P1 | 3–4 | 不做写文件 |
| 16 | 编辑器 | CodeMirror 6；保存/冲突提示 | P1 | 5–7 | 默认只读更安全 |
| 17 | 终端 | host PTY + xterm.js；多标签；权限 | P1 | 5–7 | 与审批/审计打通 |
| 18 | 计划/todo 面板 | `SessionPlanState` 渲染、勾选、折叠 | P1 | 3–5 | plan-mode 扩展 |
| 19 | 后台任务面板 | 列表/输出/停止/通知 | P1 | 3–4 | 新 `background.*` |
| 20 | 子 agent 视图 | 树、状态、消息、耗时/用量 | P1 | 4–6 | 需要事件桥 |
| 21 | Work 操作 | create/submit/verify/accept/reject/fork/recover/close | P1 | 8–12 | 全部 typed；force 需 reason |
| 22 | Work 图 | 依赖/父子/运行状态 | P1 | 5–7 | `WorkGraph` |
| 23 | 设置：MCP | 列表、增删改、env、OAuth、测试、reload | P1 | 4–5 | `mcp.json` + trust |
| 24 | 设置：扩展/插件 | 安装、启用、权限、市场占位 | P1 | 5–7 | 不在 MVP |
| 25 | 设置：记忆 | user/project、搜索、删除、开关 | P1 | 3–4 | `~/.kiana/memory` |
| 26 | 设置：快捷键 | 录制、冲突检测、重置 | P1 | 2–3 | `keybindings.json` |
| 27 | 通知/托盘/后台运行 | 完成/审批/错误通知；关窗隐藏 | P1 | 3–4 | 生命周期 |
| 28 | 多窗口 | 同一 host attach；只读/写者标识 | P1 | 4–6 | 单写者 |
| 29 | 自动更新/签名 | 签名、渠道、回滚、失败提示 | P1 | 6–8 | Tauri updater |
| 30 | 协议 v2 | capabilities、seq/replay、snapshot、错误码 | P1 | 8–12 | 与 #31 一起 |
| 31 | daemon 只读接入 | 观察端/远程预览 | P1 | 3–4 | 先修投影 |
| 32 | 远程 host | SSH/WS、TLS、token、断线重连 | P2 | 10–15 | 安全评审 |
| 33 | 插件声明式 GUI 面板 | schema 渲染、沙箱、权限 | P2 | 10–15 | 不执行任意 JS |
| 34 | 团队共享审阅/多用户 | 只读分享、评论、审计 | P2 | 15–20 | 产品决策 |
| 35 | 主题/i18n/无障碍 | 主题、语言、键盘导航、屏幕阅读器 | P2 | 5–8 | 设计系统 |
| 36 | 成本/用量分析 | 按会话/Work/Run 聚合、导出 | P2 | 5–8 | 数据已有 |
| 37 | 浏览器 companion | 本地 Web UI 只读/轻交互 | P2 | 5–8 | 与 daemon 共用 |

**汇总**：P0 约 42–58 pd；P1 约 84–119 pd；P2 约 50–74 pd。P0 在 2–3 人下 3–4 周，P1 在 3–4 人下 6–10 周。

### Work/Agent 平台的卖点

聊天式 coding agent 的同质化严重；Kiana 的差异在 Work，不在「也能聊天」。GUI 要把这一点做成默认可见，而不是藏进二级页。

- **Work 是一等对象**：侧栏有 Work 分组，主区有 Work 详情；每个 Work 显示生命周期、Run、结果、证据、验证结论、审批记录。用户看到的不是「一段对话」，而是「一件有状态的工作」。
- **证据与验证**：`WorkEvidence` 的逐条哈希复核、`WorkVerification` 的 verified/mismatch/unverifiable 三态、`WorkVerdict` 的 accepted/rejected/unverified 三态，直接做成面板。明确显示「unverified 不等于通过」，不做过度承诺。
- **审批轨迹**：每次 `AllowOnce/AllowAlways(scope)/Reject(reason)` 进入 Work 时间线；谁在什么时候批准了什么，可审计。`needs_manual_reconciliation` 用独立颜色和操作引导，不混在「失败」里。
- **Run 与隔离**：一个 Work 多个 Run；每个 Run 显示 isolation 目录/分支、session file、usage、耗时。并行任务用 worktree 隔离，GUI 用颜色区分。
- **恢复与关闭**：`work.recover`、`work.close`、`work.fork` 在 GUI 有明确入口；关闭/归档不删除证据。
- **子 agent**：Work 里的 subagent 树、父子关系、每个子任务的状态；这是「Agent 平台」而不是「单 agent 聊天」的可见证据。
- **跨端接力**：TUI 里启动的 Work，GUI 里审阅 diff/证据；headless/CI 里跑完的 Work，GUI 里验收。协议与账本同源，不靠导出导入。
- **渐进披露**：默认 Simple 模式（聊天 + 审批），用户打开 Work 模式才显示看板/图/证据；避免首屏像企业后台。设置里可以设默认模式。
- **文案建议**：中文「每个 Work 都有证据、验证和审批轨迹」；英文「Every Work has evidence, verification, and an approval trail.」不要写「保证正确」这类无法兑现的话。

## 用户在 GUI 里怎么配置

**核心原则：GUI 只是配置文件的编辑器，不是第二套配置存储。** 唯一写入者是 host 里的 `SettingsManager`；TUI、headless、GUI 读写同一份文件，同一份配置在 TUI 和 GUI 都生效。

| 配置域 | 文件/来源 | GUI 位置 | 写入与生效 | TUI 是否一致 |
|---|---|---|---|---|
| 模型目录/默认模型 | `models.json`（JSONC）、settings 的 default provider/model | 设置 → 模型与提供商 | `config.set`；新会话生效，当前会话可 `set_model` | 是 |
| API Key/凭据 | `auth.json` | 设置 → 模型与提供商 → 密钥 | `auth.set/delete`，只写不读；显示掩码/是否存在 | 是 |
| 权限模式/规则 | `<agent-dir>/settings.json`、项目 `.kiana/settings.json`、`.kiana/settings.local.json`、managed/enterprise | 设置 → 权限与沙箱；输入区权限模式 | `config.set` + scope；`update_project_permissions`/`update_global_permissions`；多数即时生效 | 是 |
| 沙箱 | 环境变量 `KIANA_SANDBOX_POLICY`（read-only/workspace-write/danger-full-access） | 设置 → 权限与沙箱 → 沙箱（只读展示） | 不写 settings；改 env 需重启 host；GUI 明确提示 | 是（同一 host env） |
| 项目信任 | `trust.json`、`defaultProjectTrust` | 首次打开项目的信任对话框；设置 → 信任 | 复用 trust manager；项目级 MCP/扩展/主题需 trust | 是 |
| MCP | `mcp.json` | 设置 → MCP | `mcp.upsert/remove/reload`；OAuth 走浏览器；项目级需 trust | 是，reload 后 |
| 扩展/插件 | settings 的 `extensions` + 包管理器 | 设置 → 扩展；右侧插件页 | 安装/启用/禁用；权限清单；不静默执行 | 是 |
| 记忆 | 用户 `~/.kiana/memory`、项目 `<cwd>/.kiana/memory` | 设置 → 记忆 | `memory.list/search/delete`；按 scope 展示 | 是 |
| 快捷键 | `keybindings.json` | 设置 → 快捷键 | `keybindings.get/set`；冲突检测 | 部分：TUI 键位与 GUI 键位语义不同，见风险 |
| 外观/语言 | settings 的 theme/ui.locale | 设置 → 外观 | `config.set`；GUI 主题独立实现 | 主题不完全一致 |
| 高级/诊断 | settings 路径、origins、diagnostics、fingerprint | 设置 → 高级 | `config.get/origins/diagnostics`；打开文件/重载 | 是 |

### 设置页结构

1. **模型与提供商**：provider 卡片、默认模型、thinking 级别、自定义模型（`models.json`）、密钥、连通性测试、用量。
2. **权限与沙箱**：权限模式、允许/拒绝规则、可写目录、网络、沙箱只读展示、重启按钮。
3. **MCP**：server 列表、transport（stdio/HTTP）、env、OAuth、测试连接、启用/禁用、reload。
4. **扩展/插件**：已安装、市场、权限清单、启用/禁用、更新。
5. **记忆**：用户级/项目级、搜索、逐条删除、自动记忆开关。
6. **外观与快捷键**：主题、语言、字号、键位录制/冲突。
7. **高级**：配置文件路径、每项 origin、diagnostics、fingerprint、打开文件、重载、导出诊断。
8. **项目信任**：项目资源（MCP/扩展/主题/SYSTEM.md 等）的信任状态；未信任时禁用相关项。

### 写入与冲突规则

- **Scope**：User/Project/Local 三档；System/Managed/Enterprise 只读展示，标「由管理员锁定」，GUI 不可改。
- **Origin**：每个键显示来自哪一层；同名覆盖要能看懂，不要只显示最终值。
- **Fingerprint**：`config.get` 返回 fingerprint；`config.set` 必须带 `expectedFingerprint`，不匹配返回 `config_conflict`，不静默覆盖。
- **外部编辑**：TUI/手改文件后，GUI 监听变化并提示「已重新加载」；未保存的 GUI 修改要提示冲突。
- **原子写**：`SettingsManager` 串行 flush；JSON 走 `kiana-json`，保证字节稳定；不要 GUI 自己 `serde_json::to_string_pretty` 写盘。
- **校验**：schema + diagnostics 内联报错；非法值不落盘；不要「保存后才发现不生效」。
- **生效时机**：标注「即时 / 新会话 / 重启 host」；沙箱与部分 MCP/扩展需要重启，给出明确按钮。
- **审计**：谁改了哪个 scope、什么时候、旧值/新值（密钥只记「已更新」，不记值）。

### 密钥与敏感信息

- `auth.json` 只写不读；GUI 不回显完整 key，只显示掩码和「已配置」。
- `PermissionCardRequest.args` 可能含密钥（`ui.rs` 注释明确说只能 UI 展示，不能持久化/日志）；GUI 渲染时要按工具类型做脱敏，复制按钮也要谨慎。
- 错误上报/telemetry 默认关闭或严格脱敏；审批参数、环境变量、MCP env 不进入日志。
- 导出诊断时剔除 token/key/密码；提供预览。

### 沙箱与权限的边界

- 权限模式是 `PermissionMode`（ReadOnly/Workspace/Default/AcceptEdits/BypassPermissions）；沙箱策略来自 `KIANA_SANDBOX_POLICY`，不是 settings.json。GUI 不要把两者混成一个开关。
- 切换 BypassPermissions 要二次确认，并显示当前沙箱；在 managed/enterprise 锁定下不可用。
- 沙箱变更要求重启 host；GUI 显示「重启后生效」，不要假装即时。

### JSONC 与模型文件

- `models.json` 是 JSONC，可能带注释；GUI 直接重写会丢注释。MVP 建议只读展示 + 「打开文件编辑」，或写入前保留注释（实现成本高，**待确认**）。不要悄悄把用户注释删掉。

## 分阶段落地

| 阶段 | 目标 | 时间（2–3 人起） | 人力 | 验收关键词 |
|---|---|---|---|---|
| MVP | 可用的桌面 coding agent：会话、流式、审批、停止、基础设置、Work 只读 | 2–4 周 | 2–3 人（1 Rust + 1 前端 + 0.5 设计） | 能审批、能取消、能恢复 |
| v1 | 完整工作台：Work 操作、diff、终端、MCP/扩展/记忆、更新签名 | 6–10 周 | 3–4 人 | 可审计、可回滚、可重连 |
| v2 | 远程与团队：远程 host、插件 GUI、共享审阅、分析 | 1–2 个季度 | 4–6 人 | 多客户端、安全评审通过 |

### MVP（2–4 周）

**范围（只做 P0）**

- `kiana-host`：复用 `kiana-rpc` 的 current-thread + LocalSet，新增 `hello`、`sessions.list/get/resume`、`work.list/get`、`config.get/set`、`auth.list/set/delete`、`respond_ui`、`permission_card` 请求类型；审批沿用 `extension_ui_response`。
- Tauri 壳 + React：单窗口、工作区选择、会话侧栏、流式对话、工具卡、内联审批卡、停止、模型/thinking/权限模式、模型与密钥设置、权限与沙箱基础设置、Work 列表/详情只读。
- 打包：macOS arm64、Windows x64、Ubuntu 22.04 deb 的未签名开发构建；签名流程文档化。
- 协议：所有 wire JSON 走 `kiana-json`；golden tests；不接 daemon。

**不做**：终端、编辑器、diff 还原、Work 写操作、MCP/扩展/记忆设置、多窗口、自动更新、远程、插件自定义 UI。

**验收标准（可测）**

1. 启动 → 选工作区 → 列会话 → 恢复 → 发 prompt → 看到流式文本/thinking/工具卡；10k 条消息的会话滚动不卡死。
2. 审批卡显示 tool/target/cwd/reason/alwaysScopes/dangerous；AllowOnce/AllowAlways/Reject 三选一生效；决定进入 transcript；TTL 到期或断连失败关闭；迟到决定不改变状态。
3. 点停止后 2s 内收到 `agent_settled`（或明确 `cancel_timeout`），无孤儿工具；UI 解锁。
4. 杀掉 host 后 UI 存活，能重启并恢复会话；不重复消息、不丢最后一条用户消息。
5. Work 列表/详情与 `work.get` 一致；生命周期徽章正确；只读，不提供写按钮。
6. 改默认模型/密钥/权限模式后，重启 TUI 能看到同一配置；密钥不出现在日志/transcript。
7. 协议测试：新增命令有 golden fixture；`serialize_event_line` 输出字节稳定；`RpcCommandType::ALL` 测试通过。
8. Ubuntu 22.04/24.04 能装 deb 并启动；macOS/Windows 开发构建可运行；已知问题列在 README。

**裁剪线**：如果只有 1 个前端 + 1 个 Rust，砍掉 Work 只读页和权限设置页，保留会话/对话/审批/停止/模型密钥；交付时间改为 6–8 周。不要为了「看起来完整」牺牲审批正确性。

### v1（6–10 周）

**范围**

- Work 全操作：create/submit/verify/accept/reject/close/fork/recover；accept force 必须 reason；`needs_manual_reconciliation` 引导。
- diff 审阅 + 还原/回滚：checkpoint 列表、逐 turn diff、单文件/全部恢复、跳过原因、审计。
- 文件树/只读预览/CodeMirror 编辑器；host PTY + xterm.js 终端；计划/todo；后台任务；子 agent 视图。
- 设置：MCP、扩展、记忆、快捷键；origins/locked/fingerprint 全量；外部编辑检测。
- 多窗口/托盘/通知；关窗隐藏；后台运行。
- 协议 v2：capabilities、seq/replay、snapshot、错误码；daemon 只读接入（先修投影）。
- 自动更新 + 签名；崩溃重启与恢复。

**验收标准**

1. Work 全生命周期在 GUI 可操作；每步有审计条目；GUI 状态与 `work.get` 一致；force accept 无 reason 被拒。
2. diff 能显示每个 turn 的变更与跳过原因；恢复单文件/全部后 `git status` 符合预期；用户 `.git` 未被改写；失败能回滚。
3. 杀 host/断网后重连：从 `lastSeq` 重放，无丢失/重复；gap 时 snapshot + 对账；未决审批重发。
4. 设置每个键显示 origin；managed 锁定只读；手改文件后 GUI 提示重载；TUI/GUI 共享键一致。
5. 扩展的 9 个标准 UI 方法 + permission_card 可用；自定义组件降级为声明式/不支持提示，不执行任意 JS。
6. 终端能跑测试、交互式命令；输出进入会话审计；权限/沙箱与主 agent 一致。
7. 签名更新：签名错误被拒；可回滚；更新失败不损坏安装。
8. 性能基线：10k 消息滚动流畅；renderer 内存目标 <300MB（以实测为准）；host 崩溃不丢已落盘 Work。

### v2（1–2 个季度）

**范围**

- 远程 host：SSH/WS、TLS、token、离线重放、延迟指示；本地单写者，多客户端只读 attach。
- 插件声明式 GUI 面板：schema 渲染、沙箱、权限；不执行任意 JS。
- 团队共享审阅：只读分享、评论、审计导出；按 Work/Run 聚合成本与用量。
- 浏览器 companion / 本地 Web UI：只读观察与轻交互。
- 主题/i18n/无障碍完善。

**验收标准**

1. 远程连接经过认证/加密；断线可重放；多客户端不互相覆盖；单写者冲突有明确错误。
2. 插件面板只能渲染声明式组件；越权访问被拒；插件权限清单可见。
3. 共享审阅有访问控制与审计；撤销分享生效。
4. 安全评审：威胁模型、密钥处理、本地端口、依赖供应链、签名链路全部过一遍；无高危未决项。

## 风险与待确认项

| # | 风险/待确认 | 说明 | 缓解/下一步 |
|---|---|---|---|
| 1 | DeepSeek Harness 传输口径冲突 | 官方文档说 127.0.0.1 端口 + HTTP/WS；镜像/分叉文档说 framed pipes、不占端口 | 以官方仓库为准；镜像说法标「待确认/版本漂移」；不照搬其传输 |
| 2 | DeepSeek Harness 版本/渠道冲突 | 0.2.2-rc.2 与 0.2.3-alpha.1 两个口径；两个社区下载域名 | 不在方案中绑定版本/域名；需要时以官方发布页 + 签名验证为准，**待确认** |
| 3 | Linux WebKitGTK 兼容 | Tauri Linux 依赖 `libwebkit2gtk-4.1-dev` 等；发行版 WebKitGTK 版本/渲染/输入法差异 | 建 Ubuntu 22.04/24.04 测试矩阵；必要时 Fedora/Arch 抽测；预备 Electron spike |
| 4 | Tauri updater 在 Linux 的覆盖 | deb/rpm 通常交给包管理器；内置 updater 主要覆盖 AppImage（具体以官方文档为准，**待确认**） | 明确分发策略：AppImage 自更新或 apt 仓库；不要承诺 deb 自动更新 |
| 5 | Electron 兜底的 Linux 更新 | 官方更新教程覆盖 macOS/Windows；Linux 需 electron-builder/第三方 | 若切 Electron，先定 Linux 更新方案，**待确认** |
| 6 | sidecar 签名/公证 | macOS hardened runtime、Windows 签名、Linux 包签名；host 是独立二进制 | CI 统一签名；host 与壳同版本号；安装包校验；文档化未签名开发构建 |
| 7 | `!Send` 泄漏 | `AgentSession`/`AgentSessionRuntime` 是 `!Send`，Tauri 多线程 runtime 会编译失败或运行期 panic | host 进程边界 + `HostHandle: Send` 只暴露 channel；禁止把 session 放进 Tauri `State`；加 compile-fail 测试 |
| 8 | 协议字节兼容 | 现有 33 命令与事件有字节级 golden；新增字段/键序可能破坏 | 只做加法；所有 wire JSON 走 `kiana-json`；共享 fixture；版本协商；禁止 raw `serde_json` |
| 9 | daemon 事件 schema 分叉 | `app.rs` L2767 raw `serde_json::to_value` 绕过 `to_json_event`/`reorder_wire_keys` | 先改成 `to_json_event` + `serialize_event_line`；再让 GUI 接 daemon |
| 10 | 审批参数泄密 | `PermissionCardRequest.args` 可能含 token/密码；UI 只应展示 | 脱敏渲染；不写日志/transcript/telemetry；复制需确认；错误上报剔除 |
| 11 | 本地 IPC 鉴权 | 若 v1 开 WS：端口、Origin、CSRF、token 文件权限 | 默认只 stdio；WS 只绑 127.0.0.1:0；token 0600；Origin/CSP；远程默认关闭 |
| 12 | Work 事件 best-effort | `WorkEventSink` 是非阻塞库内回调，不保证送达 | WorkStore 为权威；GUI 定期/终态 `work.get` 对账；事件丢失不算状态丢失 |
| 13 | 多客户端写同一会话 | 现有进程内 `&mut` 语义，没有跨进程写锁 | host 单写者 + lockfile；其他 attach 只读；写者标识；语义**待确认** |
| 14 | checkpoint 还原边界 | 符号链接、Windows dev/ino、超大仓库、跳过规则可能导致「看起来还原了但没」 | 显示 `CheckpointSkip` 原因；还原后校验；`RestoreTransaction` 失败回滚；不静默成功 |
| 15 | `custom()` 跨进程 | `Box<dyn Any>` 无法序列化 | MVP 只支持 9 个标准方法 + 权限卡；P2 声明式 UI；文档明确限制 |
| 16 | TUI/ GUI 主题与快捷键不一致 | RPC `set_theme` 报错、`get_all_themes` 空；键位语义不同 | GUI 独立主题；快捷键按 GUI 语义映射并标注差异；不强行共用一份键位 |
| 17 | `models.json` JSONC 注释 | GUI 重写会丢注释 | MVP 只读 + 打开文件；写入前保留注释成本高，**待确认** |
| 18 | 前端供应链 | npm 依赖多、postinstall 风险 | lockfile、审计、禁用不必要 postinstall、CI 固定 Node 版本；Rust 依赖 pin 并同步附录 A |
| 19 | 性能/IME/无障碍 | 长 transcript、中文输入法、屏幕阅读器 | 虚拟滚动；输入法专项测试；键盘导航；性能预算与实测 |
| 20 | 法务/商标 | 参考产品 UI/资产不能直接复制 | 只做功能对比；不使用对方图标/文案/截图；产品名仅作比较 |
| 21 | macOS 沙箱/entitlements | 壳 spawn 子进程、访问工作区、网络 | 开发阶段先不沙箱；上架前补 entitlements；**待确认** App Store 策略 |
| 22 | Windows stdio/路径 | 换行、编码、长路径、 Defender 误报 | 集成测试；统一 UTF-8；签名；路径规范 |
| 23 | 磁盘占用 | 会话/checkpoint/事件日志增长 | 设置页显示占用；复用 `RetentionPolicy`/`prune`；默认保留策略 |

### 开工前必须确认的 10 件事

1. 目标 Linux 最低版本与 WebKitGTK 版本；是否接受 AppImage 作为主要分发。
2. Tauri updater 的分发策略：AppImage 自更新，还是 deb + apt 仓库。
3. MVP 是否包含 Work 只读页（建议包含，这是差异化的最小可见证据）。
4. 终端放 host 还是壳（建议 host，v1 再做）。
5. 多客户端写同一会话是否允许（建议首版只允许一个写者）。
6. `auth.json` 的密钥是否允许 GUI 写入，还是只允许「打开文件编辑」。
7. 扩展自定义 UI 是否在 v1 就必须支持（建议不，P2 声明式）。
8. 协议 schema 的 owner 与 golden fixture 的评审流程。
9. 是否有前端人力；没有则先做本地 Web UI + daemon 写通道。
10. 法务对「参考 DeepSeek Harness/Claude Code 界面」的边界确认（只借鉴信息架构，不复制资产）。
