# 非交互模式、SDK 与协议

> 审计范围：`kiana-coding-agent`（`app.rs`、`cli/args.rs`、`sdk_exports.rs`）、`kiana-rpc-print`（`print_mode` / `rpc_mode` / `rpc_client` / `rpc_types` / `json_event` / `daemon` / `event_feed` / `signal`）、`kiana-session` 的会话与面板命令、`kiana-config` 设置分层、`kiana-env` / `kiana-env-client`。证据路径相对仓库根 `/home/ctyun/code/kiana`；结论以代码为准，`docs/guide/headless.md`、`docs/guide/cli.md` 只作线索。行号来自本次审计时的工作树，`crates/kiana-session/src/agent_session/` 正被另一个任务拆分，该目录内只按符号名引用。
>
> 状态定义：✅完整 = 有用户入口且调用链打通；🟡部分 = 链路通了但缺关键子能力；⚪stub = 只有类型/脚手架；❌缺失 = 无入口或明确不支持。
>
> 优先级：P0 = 没有就不算可用的编码 agent；P1 = 达到 Claude Code / Codex 现有水平；P2 = 差异化或锦上添花。工作量：S（≤1 天）/ M（2–5 天）/ L（>1 周或跨 crate/协议改动）。

## 现状

Kiana 的非交互面已经形成三层，且共用同一套输出内核：`kiana -p` / `--print` 文本模式、`--mode json` 的 JSONL 事件流、`--mode rpc`（同一 crate 另有独立入口 `kiana-rpc`）的自定义 JSONL RPC。三条路径都经过 `to_json_event` → `reorder_wire_keys` → `serialize_json_line` / `kiana_json::js_object::stringify`（`crates/kiana-rpc-print/src/json_event.rs`，`serialize_event_line` / `serialize_wire_line`），数字格式、键序与转义按字节稳定，这是本子系统最扎实的部分。入口能力也基本齐备：模式优先级（rpc > json > print/非 TTY > 交互，`crates/kiana-coding-agent/src/app.rs` 的 `resolve_app_mode`，约 :1103）、管道 stdin 与 `@file`（`read_piped_stdin` 约 :1000、`process_file_arguments`）、非交互缺模型直接退 1（`app.rs:784-789`）、`--no-session` / `--continue` / `--resume` / `--session-id` / `--fork`、隐藏的预算四件套（`--max-turns` / `--max-tokens` / `--max-cost-usd` / `--max-wall-clock-ms`，`app.rs` 的 `BudgetConfig` 接线约 :1940-1945）、工具白/黑名单、5 档权限模式、`--yes` 无头审批、10 事件 hooks、三档 OS 沙箱、`--list-models`、`--export`。RPC 面有 33 个命令、extension UI 的 9 方法/3 应答、prompt 的 handled/queued/started 处置与完整的 EOF/信号关闭语义；daemon 有 SSE/WS/REST 事件面、Bearer 鉴权、durable 回放与 15s 心跳。**成熟度判断：P0 门槛（能跑、能拿文本、能拿事件流、能授权、能脚本化调用）已经过了；差距集中在「机器可消费的终态结果」和「可编程多轮输入」——缺单结果 JSON 对象、`--json-schema` 结构化输出、`-o/--output-last-message`、`--input-format stream-json`，也没有任何可发布的 SDK 包（`crates/kiana-coding-agent/src/sdk_exports.rs` 只是 Rust 进程内门面，`Cargo.toml` 里 `publish = false`）。** 此外有四个实现级缺陷可直接修：JSON 模式退出码恒 0（`print_mode.rs:819-836` 的 `else { 0 }`）、daemon 用 `serde_json::to_value` 绕过 wire 投影（`app.rs:2767`）、`--serve` 排在 stdin 读取与模型检查之后（`app.rs:736` / :784 / :897）、`RpcClient::send` 私有且没有 UI 应答 API（`rpc_client.rs:1138`）。

## 功能清单

### 执行入口与运行控制

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 单次执行入口 | `-p` / `--print` | `codex exec` | ✅完整 | `app.rs` `resolve_app_mode`；`--print` / `-p` 与 `--mode text` 同义（`cli/args.rs`） | P0 | — | 保持；`--mode text` 只是输出模式、不强制非交互，这一点已在 `docs/guide/headless.md:44,330` 写明 |
| 模式优先级与非 TTY 自动降级 | 管道 stdin 时以 print 语义运行（细节待确认） | exec 为显式子命令 | ✅完整 | `app.rs` `resolve_app_mode`（rpc > json > print/任一标准流非 TTY > 交互）；单测 `resolve_app_mode_matches_ts_precedence` | P0 | — | 保持；把该优先级表放进 `--help` |
| 管道 stdin 与 `@file` 输入 | 支持管道 stdin；文件用重定向 | `codex exec` 提示词可由 stdin 提供（待确认） | ✅完整 | `app.rs` `read_piped_stdin`（`spawn_blocking` + `read_to_end`，`PipedStdin::ClosedByPrompt` → 0）、`process_file_arguments`；RPC 下 `@file` 明确报错（`app.rs:442-445`） | P0 | S | 加 10MB 上限与 `@file` 个数上限（当前无上限，见 `read_piped_stdin`）；RPC 模式复用同一展开逻辑 |
| 无可用模型时明确失败 | 有默认模型/登录指引 | 有默认模型 | ✅完整 | `app.rs:784-789` → `format_no_models_available_message()` + 退出 1；`crates/kiana-config/src/auth_guidance.rs` | P1 | — | 保持 |
| 无状态执行（不写会话文件） | 有会话持久化；关闭细节待确认 | `--ephemeral` | ✅完整 | `app.rs` `create_session_manager`：`--no-session` → `SessionManager::in_memory` | P1 | — | 保持 |
| 会话恢复 / 继续 / fork | `--continue` / `--resume` / `--session-id` / `--fork-session` | `codex exec resume`（待确认） | ✅完整 | `app.rs` `create_session_manager`：`--continue` / `--resume` / `--session` / `--session-id` / `--fork`；跨项目 `--session` 在无头下的确认行为见 `prompt_confirm` | P1 | — | 保持；文档补一句「非交互跨项目会话会被拒绝」 |
| 回合 / token / 成本 / 墙钟预算 | `--max-turns`、`--max-budget-usd` | 无直接对应 | ✅完整 | `app.rs` `BudgetConfig` 接线；`--max-turns` / `--max-tokens` / `--max-cost-usd` / `--max-wall-clock-ms`（`cli/args.rs` 解析与诊断）；耗尽走 `Request stopped: the ... budget was exhausted.` + 退 1（`print_mode.rs` `standard_assistant_exit_code`） | P1 | S | **在 `--help` 暴露这四个 flag**（当前 `cli/args.rs` 帮助文本未列，等于隐藏功能）；guide 写明优先级 CLI > 会话配置 > 默认关闭 |
| 循环失控保护 | 无直接对应 | 无直接对应 | ✅完整 | `crates/kiana-agent-core/src/loop_guard.rs` 模块文档：12 种检测器、`reminder_at` / `stop_at` 两阈值；`--no-loop-guard` / `--loop-guard-stop` | P2 | — | 差异化能力；在 headless guide 与 help 中加一句说明 |
| 模型目录枚举 | 无 `--list-models`（交互 `/model`） | `codex models`（待确认） | ✅完整 | `app.rs` `--list-models` 分支（约 :716-740） | P2 | — | 保持；`--json` 化便于脚本消费 |

### 输出协议与退出语义

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 文本输出（最后一条 assistant） | `--output-format text` | 默认 | ✅完整 | `crates/kiana-rpc-print/src/print_mode.rs` 模块文档与 `standard_assistant_exit_code`（:845）：只写最后一条 assistant 的 Text 块，逐块尾随 `\n` | P0 | — | 保持；文档已声明中间工具调用/思考不出现 |
| JSONL 事件流 | `--output-format stream-json` | `--json` | ✅完整 | `print_mode.rs` `header_json`（:167）先写 header；事件走 `serialize_event_line`（`json_event.rs:270`）；`message_update` 手工投影（`to_json_event` :153） | P0 | — | 保持；新增 `--output-format` 时把 `--mode json` 映射为 `stream-json` 以兼容既有脚本 |
| 会话头事件 | stream-json 首条 `system/init`，含 model、tools、mcp_servers、permissionMode、skills | `--json` 首条含 thread id（待确认） | 🟡部分 | `print_mode.rs:167` `header_json` → `SessionManager::get_header_json`（`crates/kiana-session-core/src/session_manager.rs:6909`）；`SessionHeader` 只有 `type/version/id/timestamp/cwd/parentSession` | P1 | S | 在 header 追加运行时清单（model、provider、permissionMode、tools、mcpServers、skills、sessionId），作为**新键追加**，不改旧键序 |
| 单结果 JSON 对象 | `--output-format json` 输出一个 `result` 对象（result、session_id、total_cost_usd、num_turns、is_error） | `--json` 流末尾的 `turn.completed` 汇总，`-o` 另存最后消息 | ❌缺失 | `cli/args.rs` 全量 flag 无 `output-format`；`PrintOutputMode` 只有 `Text` / `Json`（`print_mode.rs:108`），JSON 即事件流，没有终态对象 | P0 | M | 新增 `--output-format json`：结束（`agent_settled`）时写一个 `{"type":"result",...}`，字段含 `result`、`session_id`、`num_turns`、`total_cost_usd`、`usage`、`stop_reason`、`is_error`、`permission_denials`、可选 `structured_output`；失败时退出码同步 |
| 部分消息增量 | `--include-partial-messages`（仅 stream-json） | 事件流天然含增量 | ✅完整 | `json_event.rs` `to_json_assistant_message_event`（:209）删除内层 `partial`、`toolcall_start` 补 `id` / `toolName` | P1 | S | 增开关 `--include-partial-messages`；为不破坏字节契约，默认值保持现状（开），关闭时只发 start/end |
| 最后消息写入文件 | 无（用重定向） | `-o` / `--output-last-message` | ❌缺失 | 全仓 grep `output_last_message` / `output-last-message` 无命中；`cli/args.rs` 无该字段 | P1 | S | 加 `-o` / `--output-last-message <file>`，与文本分支共用「最后一条 assistant 文本块」提取逻辑（`standard_assistant_exit_code` 已具备） |
| 结构化最终输出 | `--json-schema`（结果对象里的 `structured_output`） | `--output-schema <file>` | ❌缺失 | `crates/kiana-agent-core/src/types.rs:388-390`：`output_schema` 是**工具结果** JSON schema，注释明确「agent loop does not read it」；`kiana-ai` 的 json_schema/constrained sampling 只作用于工具参数 | P1 | L | 用最后一次请求的 response_format / forced tool call 实现；schema 校验失败带错误重试一次；结果对象返回 `structured_output` 并在 `is_error` 上体现校验失败 |
| 流式 JSON 输入（编程式多轮） | `--input-format stream-json` | `codex app-server` 的 `turn.create` | ❌缺失 | `cli/args.rs` 无 `input-format`；RPC 是自定义 `{type:...}` 协议（`rpc_types.rs`），不是 Claude Code 兼容格式 | P1 | M | 二选一：实现 `--input-format stream-json` 薄适配层（内部复用 RPC handler），或明确文档化为「用 `--mode rpc`」；前者才能接现成的 Claude Code 工具链 |
| 退出码语义 | 0 成功 / 1 错误（`is_error`） | 非零失败 | 🟡部分 | 文本模式按 `stopReason` 与预算区分并退 1（`print_mode.rs:819-836`、:845）；**JSON 分支 `else { 0 }`（:833-835），assistant error 不退非零**；信号 143/129（`print_signal_exit_code`） | P1 | S | JSON 模式在 run 结束时按 `stopReason` / `is_error` / 预算耗尽退 1；文档 `docs/guide/headless.md:332` 当前把「JSON 退出码不反映模型错误」写成了已知限制，应改为已修 |
| 错误与预算耗尽文案 | — | — | ✅完整 | `print_mode.rs:845` `standard_assistant_exit_code`：`Error` / `Aborted` / `Length` / `TurnCapped` / `TokenCapped` / `CostCapped` / `TimeCapped` 分别 stderr + 退 1 | P1 | — | 保持；新增 `length` 的 JSON 结果字段 |
| HTML 导出 | 无 | 无 | ✅完整 | `app.rs` `--export` 分支（:397 起）；RPC `export_html`（`rpc_mode.rs:425`，内存会话报 `Cannot export in-memory session to HTML`） | P2 | — | 差异化；可在结果对象里返回导出路径 |

### RPC 与外部协议

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| RPC 模式 | 无（用 SDK / stream-json） | `codex app-server` JSON-RPC | ✅完整 | `rpc_mode.rs` 模块文档（:1-70）；`crates/kiana-coding-agent/Cargo.toml` 的 `[[bin]] kiana-rpc` | P0 | — | 保持；协议加 `protocolVersion` 字段 |
| 应答契约 | — | JSON-RPC response | ✅完整 | `rpc_types.rs` `RpcResponse`（:533）：`{id, type:"response", command, success, data?, error?}`；`data:null` 与缺省区分、`error:""` 保留、`id` 最后 | P1 | — | 保持；把契约表纳入版本化文档 |
| prompt 处置（handled / queued / started） | — | `turn.create` 返回 turn id | ✅完整 | `rpc_mode.rs` `disposition_data`（:3334）与 `queued_disposition_data`（:3345）；prompt 分支先做 preflight | P1 | — | 保持 |
| 扩展 UI 子协议 | SDK `canUseTool` 回调 | app-server 的审批请求 | ✅完整 | `rpc_types.rs` 模块文档：9 个 UI 方法 / 3 个应答；`rpc_mode.rs` `RpcUiContext`（:2224）与 `impl ExtensionUiContext`（:2427）；`kiana-ext-api/src/ui.rs` 说明 print/json 安装 no-op UI | P1 | — | 保持；SDK 侧暴露同名回调 |
| 类型化 RPC 客户端 | Agent SDK client | 官方 app-server 客户端（待确认） | 🟡部分 | `rpc_client.rs`：`RpcClient`（:425）33 个 typed helper，但 `send` 私有（:1138）、**无 extension UI 应答方法**、`handle_line`（:1716）把非 response 一律广播为原始 `Value`、30s 超时、无重连 | P1 | M | 增加 `respond_extension_ui`、把事件解析成 typed enum（至少 `message_update` / `agent_settled`）、公开通用 `request`、加断线重启与 `CancellationToken` |
| RPC 关闭与退出语义 | — | — | ✅完整 | `rpc_mode.rs` 模块文档：EOF → 0、shutdownHandler → 0、SIGTERM 143（不 flush）、SIGHUP 129（flush）、启动失败 1 | P1 | — | 保持 |
| JSON-RPC 2.0 / Codex app-server 兼容 | — | ✅ `initialize` / `thread.start` / `turn.create` | ❌缺失 | `rpc_types.rs` 使用自定义 `{type:"response"}`；全仓无 `jsonrpc` 字段 | P2 | L | 若要做 IDE / 第三方集成，加 `--mode rpc --protocol jsonrpc` 适配层，不要改现有协议 |
| RPC 的 `@file` 支持 | — | — | ❌缺失 | `app.rs:442-445` 直接报 `Error: @file arguments are not supported in RPC mode` | P2 | S | 复用 `process_file_arguments` 在 prompt 前展开；注意 RPC 的 stdin 是命令通道 |
| RPC 命令面 | SDK 方法集 | app-server 方法集 | ✅完整 | `rpc_types.rs` `RpcCommandType`（:84）33 个命令；含 Kiana 独有的 `work.approvals` / `work.approve` / `work.deny` | P2 | — | 命令表按版本冻结，废弃命令保留别名 |

### 事件服务（daemon）

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| `--serve` 事件守护 | 无对应公开能力（待确认） | 无（app-server 是前台进程） | 🟡部分 | `app.rs` `run_daemon_mode`（约 :2751-2827）；`daemon.rs` 仅 `GET /events`（SSE/WS）、`/events/latest?limit=`、`/healthz`，其余 405/404；**只读，无 prompt / abort / 审批写入口** | P2 | M | 增加 `POST /prompt`、`POST /abort`、`POST /approve`（复用 RPC handler 与 `work.approve`），否则 daemon 只能看不能干 |
| daemon 鉴权 | — | — | ✅完整 | `daemon.rs` `DaemonConfig`（:51）`auth_token`；`constant_time_eq`（:341）；接受 `Authorization: Bearer` 或 `?token=`；token 由 `--serve-token` 或 `generate_daemon_token`（/dev/urandom 32 字节 hex） | P1 | — | 修正 `daemon.rs` 模块文档「daemon 没有内建鉴权」的过期表述 |
| daemon 事件 wire 形态 | — | — | 🟡部分 | `app.rs:2767` 用 `serde_json::to_value(event)` 后直接 `feed.publish`，**绕过 `to_json_event` / `reorder_wire_keys`**：与 print/rpc 的键序和 `message_update` 投影不一致；`json_event.rs` 模块文档明确要求走 `serialize_event_line` | P2 | S | 改为 `to_wire_value` + `serialize_*` 同源投影；加「daemon 与 print 同事件同字节」快照测试 |
| daemon 启动顺序 | — | — | 🟡部分 | `app.rs`：stdin 读取 :736、非交互模型检查 :784-789，`--serve` 分发在 :897。管道 stdin 或无模型会让 daemon 根本起不来 | P2 | S | 把 `parsed.serve` 判断提前到 step 32 之前；daemon 不读 stdin、不要求模型即可监听（首次 prompt 再校验） |
| 回放、心跳与最新页 | 无 | 无 | ✅完整 | `event_feed.rs`：`DEFAULT_QUEUE_CAPACITY` / `DEFAULT_DURABLE_CAPACITY` 4096、`MAX_AHEAD` 1024、`HEARTBEAT_INTERVAL_SECS` 15、`server.connected` / `server.heartbeat`；`EventChannel::{Durable,Volatile}`；`latest_page` | P2 | — | 差异化；给 replay 落盘加保留策略（当前 append-only 无上限） |

### SDK、配置与扩展入口

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 进程内 Rust SDK | TS/Python Agent SDK | Codex SDK（待确认） | 🟡部分 | `crates/kiana-coding-agent/src/sdk_exports.rs`：`AgentSession` / `AgentSessionConfig` / `PromptOptions` / `SessionStats`、`create_agent_session`（别名 `createAgentSession`）、工具工厂、session-manager 与 settings 类型；下游 `kiana-evals` 真实使用；但 `Cargo.toml` `publish = false`，无版本契约与 rustdoc 示例 | P1 | L | 拆出可发布的 `kiana-sdk` crate（semver），`sdk_exports` 只做门面；补齐 rustdoc 与别名测试覆盖 |
| TS / Python SDK 包 | ✅ `@anthropic-ai/claude-agent-sdk` / `claude-agent-sdk` | ✅（包名待确认） | ❌缺失 | 仓库无 `package.json` / `pyproject.toml`；`publish = false` | P1 | L | 若不做多语言 SDK，至少提供由 RPC 协议生成的客户端；要做就基于 `--mode rpc` 做语言绑定，不复制内核 |
| 自定义工具注册 | SDK `tool()` / in-process MCP | 无对等能力 | ✅完整 | `crates/kiana-ext-api/src/types.rs` `ExtensionApi::register_tool`；`sdk_exports.rs` 工具工厂 | P2 | — | 保持；补一个「headless + 自定义工具」的 SDK 示例 |
| 权限回调 / 外部审批 | `canUseTool` 回调、`--permission-prompt-tool` | app-server 审批请求 | 🟡部分 | `crates/kiana-permissions/src/mode.rs` 5 档；headless 下 `Ask` 无 UI 时 fail-closed；`--yes` 把它变 Allow once（`cli/args.rs:195-199`，仅 print/json 生效）；无回调桥 | P1 | M | 加 `--permission-prompt-tool <mcp tool>` 或 `--approval-channel rpc`，把审批请求作为事件/回调暴露；`work.approve` 已有雏形 |
| 非交互 hooks | settings `hooks`（多种事件） | 无对等（待确认） | ✅完整 | `crates/kiana-hooks/src/event.rs` 10 个事件；`crates/kiana-session/src/agent_session/setup.rs` `build_hook_runner`（:271-320）分层加载 User/Project/Local，项目信任门控；`allowManagedHooksOnly` 整体停用并写诊断 | P1 | — | 保持；headless guide 补 `PreToolUse` 阻止危险命令的例子 |
| 声明式子代理 `--agents` | `--agents '<json>'` 与 settings `agents` | 无（`AGENTS.md` 是指令文件，不是子代理定义） | 🟡部分 | `crates/kiana-session/src/agent_definition/mod.rs`：`AgentDefinitionSource`（:48）、`with_default_roots`（:469-484）已含 `~/.kiana/agent/agents`、`<cwd>/.kiana/agents`、`/etc/kiana/agents`，`add_flag_json`（:499）、`parse_json_definition`（:651）已实现；`agent_session/subagent.rs` 的 `load_subagent_definition` / `spawn_named_subagent` 已接通。**但 `add_flag_json` / `add_plugin_dir` 没有生产调用方，CLI 与 settings 都没有 `agents` 入口，且 `strict_settings_schema()` 不含 `agents`（写了会被报 unknown-field）** | P1 | M | 加 `--agents <file 或 JSON>` 与 settings 顶层 `agents` 对象（同时加入 `Settings::known_keys` 或 strict 白名单）；目录来源已就绪，只缺入口、文档与一个端到端测试 |
| 工具白名单 / 黑名单 | `--allowedTools` / `--disallowedTools` | `--sandbox` + 配置 | ✅完整 | `cli/args.rs` 帮助文本：`--tools`（支持 `+tool`、`mcp__server__*`）、`--exclude-tools`、`--no-tools`、`--no-builtin-tools` | P0 | — | 保持；`--tools` 的 glob 语法写进 headless guide（现在只在 help 示例里） |
| 系统提示词控制 | `--system-prompt` / `--append-system-prompt`（含 *-file） | `-c` / `AGENTS.md` | ✅完整 | `cli/args.rs`：`--system-prompt`、`--append-system-prompt`（可重复）、`--no-context-files` | P1 | — | 保持；如需从文件读，用 `@file` 或新增 `--system-prompt-file` |
| `--settings` 外部设置文件 | `--settings <file-or-json>`、`--setting-sources` | `-c key=value`、`--profile` | ❌缺失 | 全仓 grep 无 `--settings`；只能改固定路径文件 | P2 | S | 加 `--settings <file 或 JSON>`，落到已有的 `ConfigLayerSource::CliFlag`（`layers.rs:154-166` 已有该来源，`standard_path` 为 None，无需新机制） |
| `--fallback-model` | ✅ | 无（有 `--profile` 切换） | ❌缺失 | 全仓 grep 无 `fallback-model` | P2 | S | 在 model runtime 上做有序回退链，重试与限流错误才触发 |
| 沙箱策略选择 | 权限模式 + 沙箱设置 | `--sandbox read-only / workspace-write / danger-full-access` | 🟡部分 | `crates/kiana-sandbox/src/execution_policy.rs` `from_env`：`KIANA_SANDBOX=none` → danger_full_access；`KIANA_SANDBOX_POLICY` 未设 → **danger_full_access（默认不沙箱）**；三档已实现；`setup.rs` `execution_context_for`（:147-204）把 ReadOnly/Bypass/Workspace 映射到策略，但**无 CLI 与 settings 入口** | P1 | M | 加 `--sandbox <mode>` 与 settings `sandbox`（policy、network、writableRoots）；headless 默认对齐 Codex 的 `workspace-write`，环境变量保留为覆盖 |
| 权限模式集合 | 约 6 档（default / acceptEdits / plan / bypassPermissions / dontAsk 等） | `approval_policy` + `sandbox_mode` 两维 | 🟡部分 | `kiana-permissions/src/mode.rs` `PermissionMode` 5 档；`parse` 提供别名 `plan` → ReadOnly、`ask` → Default、`workspace-write` → AcceptEdits、`danger-full-access` → Bypass；无 `dontAsk`，无独立审批维度 | P1 | S | 保留 5 档名与别名映射表；补 `dontAsk`（全 Deny 不询问）与真正的 `plan`（只读 + 计划产物）；在 guide 给 CC/Codex 对照表 |
| 无头审批 `--yes` | `--permission-prompt-tool` / bypass 开关 | `--dangerously-bypass-approvals-and-sandbox` | ✅完整 | `cli/args.rs:195-199` 与帮助 :781；仅 `-p` / `--mode json` 路径生效，Deny 规则、灾难性命令检查、权限模式继续生效；审计 `permission_decided` 记 `allow-once` 与原因 | P1 | — | 保持；文档强调不是 bypass |
| `--add-dir` | ✅ | `--add-dir` | ✅完整 | `cli/args.rs` `--add-dir`；`app.rs` 的 add_dirs 接线（:2414-2527）；`setup.rs` `workspace_paths`（:99-107）与 `execution_context_for` 把 roots 同时喂给权限层与沙箱 | P1 | — | 保持 |
| `kiana-env` 远程执行守护 | 无 | 无 | ✅完整（自包含，未接线） | `crates/kiana-env/src/main.rs`：`serve --token`、`KIANA-ENV <token>`、frame 协议 v1、16 MiB 帧上限、5s ping、30s 静默退出 0、op exec/pty/watch/fs/list；`crates/kiana-env-client/src/lib.rs` 模块文档明确其它 crate 不依赖它 | P2 | L | 差异化：把 `RemoteExecutionEnv` 接进 `--sandbox` 或 `--serve`，做「远程沙箱执行」 |
| cron 无人值守调度 | 无 | 无 | ✅完整 | `app.rs` 的 cron 启动（约 :836-862）与 `cron_startup_config`（约 :2660-2703）：`KIANA_CRON=1` 或 settings `cron`；默认目录 `<agentDir>/cron`、30s tick；settings 显式配置优先于环境变量 | P2 | — | 差异化；与 `--serve` 组合成常驻 agent，需补鉴权与并发上限 |

## 用户现在怎么配置

### 配置文件与路径

| 入口 | 路径 | 格式与字段 |
|---|---|---|
| 用户 settings | `<agentDir>/settings.json`，默认 `~/.kiana/agent/settings.json`；`KIANA_CODING_AGENT_DIR` 可改整个 agent 目录 | JSON。59 个类型化顶层键（模型默认、`sessionDir`、`retry`、`compaction`、`ui`、`extensions`、`skills`…）加 `extra` 原样保留的未知键；headless 相关的是 `permissions`、`hooks`、`cron`、`continuity` |
| 项目 settings | `<cwd>/.kiana/settings.json` | 同上；**项目未受信时不加载**（`setup.rs` `load_session_config_layers` :48-95） |
| 本地 settings | `<cwd>/.kiana/settings.local.json` | 同上；项目未受信时跳过；交互里选「总是允许」时权限规则写这里（`kiana-config/src/settings/permissions.rs` `local_settings_path` :31、`append_permission_rule`） |
| 管理/系统层 | `/etc/kiana/settings.json`、`/etc/kiana/managed-settings.json`、`/etc/kiana/enterprise-settings.json`（Windows 为 `%ProgramData%\kiana`） | JSON；只有这三层走 `LayerLoadMode::Strict` 校验（`kiana-config/src/settings/strict.rs`） |
| 模型与凭据 | `<agentDir>/models.json`、`<agentDir>/auth.json` | 模型目录覆盖；OAuth/API key 凭据 |
| MCP | `<agentDir>/mcp.json`；项目受信时再读 `<cwd>/.kiana/mcp.json`（`docs/guide/cli.md` MCP 段） | `{ "mcpServers": { ... } }`；`kiana mcp add/list/login/...` 维护 |
| 子代理定义 | `<agentDir>/agents`、`<cwd>/.kiana/agents`、`/etc/kiana/agents` | Markdown（frontmatter + prompt）或 JSON；`AgentDefinitionSource::with_default_roots`。**当前没有任何 CLI/settings 入口指向它** |
| 会话存储 | `<agentDir>/sessions`；`--session-dir` 或 `KIANA_CODING_AGENT_SESSION_DIR` 覆盖 | JSONL 会话文件（首行 `SessionHeader`，其后 entry） |
| cron 任务 | `<agentDir>/cron`（默认） | settings `cron` 可改 `dir` / `intervalSecs` |
| SDK | `crates/kiana-coding-agent/src/sdk_exports.rs` | Rust 进程内 API，`publish = false`；下游按 path 依赖 |

### CLI

```bash
# 文本单次
kiana -p "解释 src/lib.rs" --permission-mode read-only --tools read,grep
# JSONL 事件流（首行 header，之后逐事件）
kiana --mode json "修复失败的测试" --allow 'bash(cargo test*)'
# 机器人：预算 + 自动批准（四个预算 flag 目前不在 --help 里）
kiana -p "跑通 CI" --max-turns 40 --max-tokens 200000 --max-cost-usd 2 --max-wall-clock-ms 900000 --yes
# RPC（两条等价入口）
kiana --mode rpc
kiana-rpc
# daemon
kiana --serve --serve-addr 127.0.0.1:8080
# 其他
kiana --list-models
kiana --export ~/.kiana/agent/sessions/--repo--/session.jsonl out.html
kiana auth print-api-key --provider openai
kiana mcp add myserver -- /path/to/server
```

### 环境变量

- `KIANA_CODING_AGENT_DIR`：agent 目录（settings、models、auth、sessions、cron 全跟着走）。
- `KIANA_CODING_AGENT_SESSION_DIR`：会话目录；被 `--session-dir` 覆盖。
- `KIANA_SANDBOX` / `KIANA_SANDBOX_POLICY`：`none` / `read-only` / `workspace-write` / `danger-full-access`；**不设即 danger-full-access**（`execution_policy.rs` `from_env`）。
- `KIANA_API_BASE_URL`、`KIANA_INSTALLER_API_BASE`、`KIANA_PACKAGE_DIR`、`KIANA_OFFLINE`、`KIANA_TELEMETRY`、`KIANA_SHARE_VIEWER_URL`（`docs/guide/cli.md` 与 `cli/args.rs` 帮助的环境变量段）。
- `KIANA_CRON`：`1/true/yes/on` 开启无人值守 cron；settings 里显式 `cron` 时以 settings 为准。
- `KIANA_IDE`：`0/false/no/off` 关闭 IDE 连接；`KIANA_IDE_DIR` 覆盖 `~/.kiana/ide`。
- `KIANA_STARTUP_BENCHMARK`：非交互模式下设置会直接报错退 1（`app.rs` 对应步骤）。
- Provider 凭据：`ANTHROPIC_API_KEY` / `ANTHROPIC_AUTH_TOKEN` / `OPENAI_API_KEY` / `DEEPSEEK_API_KEY` / `GEMINI_API_KEY` / `OPENROUTER_API_KEY` 等一长串（`cli/args.rs` 帮助）。

### 现有配置方式的问题

1. **四个预算 flag 是隐藏的**：`--max-turns` / `--max-tokens` / `--max-cost-usd` / `--max-wall-clock-ms` 已实现（`app.rs` 的 `BudgetConfig` 接线），但 `cli/args.rs` 帮助文本与 `docs/guide/cli.md:394-397` 之外没有任何发现路径；`--help` 里看不到，等于没有。
2. **没有机器可消费的终态结果**：`--mode json` 只有事件流，脚本必须自己归约；退出码又恒 0（`print_mode.rs:833-835`），失败会被当成成功。`docs/guide/headless.md:332` 把这条写成已知限制而不是缺陷。
3. **没有 `--output-format`**：`--mode` 同时承担「是否交互」和「输出协议」，无法表达「非交互 + 单结果 JSON」；也无法关闭增量消息。
4. **结构化输出只能靠工具参数 schema**：`kiana-agent-core/src/types.rs:388-390` 的 `output_schema` 与 agent loop 无关，用户无法约束最终答案形状。
5. **沙箱默认最危险且无入口**：`KIANA_SANDBOX_POLICY` 未设时 `danger_full_access`；`--permission-mode read-only` 能兜底，但 "workspace 可写 + 网络禁用" 这类常用组合只能靠环境变量，CI 里容易漏配。
6. **子代理定义目录形同虚设**：`~/.kiana/agents` 有加载器，但没有 CLI/settings/插件调用方（`add_flag_json` / `add_plugin_dir` 无生产调用），settings 写 `agents` 还会被 strict 校验报 unknown-field。
7. **`--yes` 的作用域容易误解**：只在 `-p` / `--mode json` 的 print/json 路径生效（`cli/args.rs:195-199`）；RPC 与 daemon 路径不适用，脚本切到 RPC 后审批行为会变。
8. **RPC 客户端不完整**：`RpcClient::send` 私有、无 UI 应答方法、事件只有原始 `Value`、无重连（`rpc_client.rs:1138`、`handle_line` :1716）；用扩展 UI 的应用只能自己拼 JSON。
9. **daemon 三个实现问题**：事件绕过 wire 投影（`app.rs:2767`）、`--serve` 在 stdin/模型检查之后（`app.rs:736` / :784 / :897）、只读没有写入口；`daemon.rs` 模块文档还写着「没有内建鉴权」，与 `run_daemon_mode` 已传 token 的事实相反。
10. **`--args.offline` 字段是死字段**：`cli/args.rs:230-231` 注释已标明 main 不读它；`app.rs:246` 直接扫描原始 argv 实现功能。功能可用，但配置层与实现脱节，容易在重构时丢。
11. **hooks 的两个白名单键不在 strict schema 里**：`setup.rs` `http_hook_policy_from_settings` 读顶层 `allowedHttpHookUrls` / `httpHookAllowedEnvVars`，但 `strict_settings_schema()` 未收录；managed 文件用它们会被报 unknown-field（普通 settings 走宽松层，只是静默进 `extra`）。

## 建议的配置形态

原则：**在现有 settings 三层 + `ConfigLayerSource` 上扩展，不新建配置系统**。`layers.rs:154-166` 已经有 `Builtin` / `CliFlag` / `Session` 三个无文件来源，`--settings`、`--agents` 都应落到这里。新增键必须先进入 `Settings::known_keys`（当前 59 项，被 `tests/config_schemas.rs` 锁定）并同步 `strict_settings_schema()`，否则管理文件会误报；wire 侧新增字段只允许追加，不改既有键序（`kiana-json` 字节契约）。

### 1. 输出协议：新增 `output` 段与 `--output-format`

```json
{
  "output": {
    "format": "stream-json",
    "includePartialMessages": true,
    "lastMessageFile": ".kiana/last-message.txt"
  }
}
```

```bash
kiana -p "总结这次改动" --output-format json -o last.txt
kiana -p "按 schema 输出" --output-format json --json-schema ./answer.schema.json
kiana -p "..." --output-format stream-json --include-partial-messages
```

- `--mode text|json|rpc` 保留；`--mode json` 固定映射为 `stream-json`，保证现有脚本字节不变。
- `--output-format json` 的终态对象固定键序：

```json
{"type":"result","subtype":"success","is_error":false,"result":"...","session_id":"019...","num_turns":7,"total_cost_usd":0.12,"usage":{"input":1,"output":2,"cacheRead":0,"cacheWrite":0,"totalTokens":3,"cost":0.12},"stop_reason":"stop","permission_denials":[],"structured_output":null}
```

- 退出码：`is_error` 或 `stopReason ∈ {error, aborted, length}` 或预算耗尽 → 1；信号仍为 143/129。
- `--input-format stream-json`：首条 `{"type":"user","message":{...}}`，可连续追加 user 消息；内部复用 RPC 的 prompt 处置（`disposition_data`），这样 Claude Code 的包装脚本可以原样迁移。

### 2. 预算与循环守护变成一等配置

```json
{
  "budget": {"maxTurns": 40, "maxTokens": 200000, "maxCostUsd": 2.0, "maxWallClockMs": 900000},
  "loopGuard": {"enabled": true, "stopAt": 5}
}
```

CLI 已有同名 flag，补进 `--help` 与 `docs/guide/cli.md`；优先级 CLI > session > settings > 默认关闭。预算耗尽时在结果对象里写 `{"subtype":"error_budget","budget":{"kind":"cost","limit":2.0,"used":2.03}}`。

### 3. 沙箱与审批：两维配置

```json
{
  "sandbox": {"mode": "workspace-write", "network": "deny", "writableRoots": ["/repo/.cache"]},
  "permissions": {
    "mode": "default",
    "allow": ["read", "bash(git status)", "bash(cargo test*)"],
    "ask": ["bash(git push*)"],
    "deny": ["bash(rm -rf *)"],
    "additionalDirectories": ["/repo/shared"]
  }
}
```

- `--sandbox read-only / workspace-write / danger-full-access` 与 `--permission-mode` 正交：前者管 OS 层（`ExecutionPolicy`），后者管工具审批；映射逻辑集中在 `setup.rs` `execution_context_for`。
- headless 默认 `workspace-write`（对齐 Codex），`KIANA_SANDBOX_POLICY` 仍可覆盖；`--permission-mode bypass` 时显式 `danger-full-access` 并写审计。
- 外部审批：`--permission-prompt-tool <mcp_tool>`（MCP 工具返回 allow/deny）与 RPC/daemon 的审批事件二选一；`work.approve` / `work.deny` 已是现成语义，优先复用。
- `PermissionMode` 补 `dontAsk`；`plan` 从 `read-only` 别名升为独立模式（只读 + 计划产物 + 不落盘修改）。

### 4. 声明式子代理

```json
{
  "agents": {
    "reviewer": {
      "description": "只读代码评审",
      "prompt": "你是严格的评审者……",
      "tools": ["read", "grep", "find", "ls"],
      "model": "provider/model-id"
    }
  }
}
```

```bash
kiana -p "review this PR" --agents ./agents.json
```

实现只需接两条已有线：`AgentDefinitionSource::add_flag_json`（`agent_definition/mod.rs:499`）与 settings 层；目录来源 `with_default_roots`（:469-484）已经包含 user/project/policy 三处。同时把 `agents` 加入 `Settings::known_keys` 与 `strict_settings_schema()`。

### 5. `--settings`、`--fallback-model` 与 profile

```bash
kiana -p "..." --settings ./ci-settings.json
kiana -p "..." --settings '{"permissions":{"mode":"read-only"}}'
kiana -p "..." --fallback-model <provider/model>
```

`--settings` 走 `ConfigLayerSource::CliFlag`（最高优先，低于 `Session`），`--setting-sources` 可先不做。`--fallback-model` 在 model runtime 层做有序回退，只在可重试错误（限流/5xx）触发。

### 6. RPC / daemon 协议收敛

- `RpcClient` 补 `respond_extension_ui`、typed 事件、重连；把 30s 超时改为可配置并带 `CancellationToken`。
- daemon 事件改走 `serialize_event_line` 同源投影；启动提前到 stdin/模型检查之前；新增 `POST /prompt`、`POST /abort`、`POST /approve`，请求体与 RPC 命令一一对应。
- 若要对齐 Codex app-server，增加 `--mode rpc --protocol jsonrpc` 适配层（`initialize` / `thread.start` / `turn.create`），现有协议保持不变。

### 7. SDK 发布

- 把 `sdk_exports.rs` 提升为独立 `kiana-sdk` crate（`publish = true`，semver，rustdoc 示例），`kiana-evals` 改为依赖它，避免下游依赖 `kiana-coding-agent` 的整棵依赖树。
- TS/Python 绑定只做 RPC 协议客户端（`kiana-rpc` 的 33 命令 + extension UI），不复制内核；这样协议演进一处生效。

## Kiana 独有能力

- **daemon 的 durable 事件回放**：`EventFeed` 双通道（durable/volatile）+ append-only 日志 + `seq` 补放 + `/events/latest?limit=` + 15s 心跳，Claude Code 与 Codex 都没有对等的「会话事件服务」。
- **headless 的面板命令**：`/permissions`、`/tasks`、`/work`、`/restore` 在 print 文本模式下直接输出稳定文本、不触发模型请求（`crates/kiana-session/src/panel_commands.rs` `execute_headless` :143；`print_mode.rs` `try_panel_command` :716-735）。两家都没有把权限/后台任务/Work 账本做成无头文本面。
- **Work / 子代理阶段流水线**：`Work` 账本、阶段管线（`agent_session/work_stages.rs`）、隔离与后台子代理（`subagent.rs`、`subagent/` 目录）是 Kiana 的架构核心；目前阶段入口只在会话内部，产品化后是明显的差异化面。
- **循环失控保护**：12 种检测器、两级阈值、在下一次请求前注入提醒而不是插在工具调用之间（`kiana-agent-core/src/loop_guard.rs` 模块文档），比两家的「最大回合数」更细。
- **字节稳定的 wire 契约**：`kiana-json` + `reorder_wire_keys` 把 JS 数字/键序/转义固定下来，快照测试可按字节锁定；这对 SDK 与回放是长期资产。
- **预算四件套**：turn / token / cost / wall-clock 四种预算统一成 `BudgetConfig`，并在无头模式下有固定错误文案与退出码；两家只有回合数与美元预算的子集。
- **cron 无人值守**：`KIANA_CRON` / settings `cron` 让会话按 tick 执行任务，可与 `--serve` 组合成常驻 agent。
- **`kiana-env` 远程执行协议**：frame 协议 v1（exec/pty/watch/fs/list、4096 句柄、16 MiB 帧、ping/静默超时），自带守护进程与客户端；目前未接入产品（`kiana-env-client` 无依赖方），接上就是「远程沙箱」。
- **多 provider 模型运行时 + `--list-models`**：同一套 provider 抽象覆盖 Anthropic/OpenAI/Gemini/DeepSeek 等，headless 下可直接枚举。
- **HTML 导出**：`--export` 与 RPC `export_html` 把会话导出成自包含 HTML，两家的无头模式没有对应能力。
