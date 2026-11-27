# WP13 headless/SDK 契约

## 目标与范围（含明确不做的内容）

### 目标

把 `kiana` 从“能 `--print` 跑一次”提升为可脚本化、可嵌入、可长期依赖的**进程契约**：

1. 一条命令支持 `--output-format text|json|stream-json`、`--input-format text|stream-json`、`--json-schema`、`--permission-prompt-tool`、`-o/--output-last-message`。
2. 每个 prompt 结束时输出固定键序的 `result` 对象；JSON 模式下退出码与 `result.subtype/is_error/stop_reason` 严格一致。
3. `--mode json` 继续保持现有事件流字节不变，只在末尾追加 `result`；`--mode json` 等价于 `--output-format stream-json`。
4. `--json-schema` 通过合成工具 `StructuredOutput` 实现结构化输出，含校验失败重试、提醒重试与上限。
5. `--permission-prompt-tool stdio|mcp__server__tool` 把权限询问外包给 SDK 宿主，支持 allow/deny+interrupt/updatedInput，并与 abort 竞态。
6. `stream-json` 输入支持多轮 user 消息、control_request/control_response、interrupt、end_session、keep_alive、EOF。
7. 预算与 loopGuard 真正按“CLI > session > settings > 默认”逐字段合并，并在 help/docs 可见；预算耗尽产出 `error_budget` result。
8. 新增叶子 crate `kiana-headless-protocol`（协议类型 + JSONL reader）与 `kiana-sdk`（子进程客户端），SDK 不依赖 `kiana-coding-agent`/`kiana-session`。

### 交付面（全部要可验收）

- CLI：5 个新 flag + 6 个预算/loopGuard flag 进 help；参数组合校验；`--mode rpc` 冲突报错。
- 输出：`PrintOutputMode::{Text, Json, JsonResult}`；`Json` 是现有事件流，`JsonResult` 只输出 result。
- 结果对象：固定键序、固定 subtype 枚举、固定 exit 不变量、权限拒绝聚合、stats 增量。
- 结构化输出：会话级 schema、工具注册、内部校验、5 次上限、提醒重试、schema 不落盘。
- 权限回调：`ExternalPermissionHandler` trait、stdio 控制桥、MCP 工具桥、updatedInput 写回、abort 竞态、隐藏宿主专用工具。
- 输入流：复用 `JsonlLineReader`，逐条处理 user 消息，逐条产出 result；处理 interrupt/end_session/EOF。
- 预算：逐字段合并修复；`error_budget`；四类 cap 到 `budget.kind` 的映射。
- `-o`：启动时绑定、仅成功轮写入、无尾随换行、拒绝 symlink/hardlink/非普通文件/路径替换。
- SDK：`KianaClient`/`KianaSession`/`Query`，事件流、result、结构化输出、权限回调、interrupt/close。
- 文档：`docs/guide/headless.md`、`docs/guide/cli.md`、`ARCHITECTURE.md`、`CLAUDE.md` crate 数、help 黄金文件。

### 明确不做

- `--include-partial-messages`、`--replay-user-messages`、`--sdk-url`、WebSocket/SSE 传输。
- `--settings`、`--agents`、`--sandbox`、`--fork-session` 等其它 WP 的 flag。
- `result` 中的 `duration_ms`、`duration_api_ms`、`modelUsage`、`fast_mode_state`、`uuid`、`errors[]`（按审计的窄 schema，见开放问题 2）。
- 应用 `updatedPermissions`（只解析、校验后忽略；权限持久化归 WP04）。
- `permission_denials` 附带 `tool_use_id`/`tool_input`（Kiana 权限事件目前没有 tool_use_id；见开放问题 7）。
- stream-json 输入中的图片/非文本 content（明确报错）；输出中的 partial stream_event。
- JSON-RPC 2.0 兼容层；`--mode rpc` 的 33 命令改动（归 WP21，WP13 只共享协议类型）。
- TS/Python SDK 包；`kiana-evals` 迁移到 `kiana-sdk`（后续 WP）。
- `kiana-sdk` 上 crates.io 发布（workspace 根 `publish = false`；见开放问题 1）。
- daemon/headless 的离线字段、hooks 严格 schema 等审计列出的其它缺陷（归对应 WP）。

## 现状（证据）

### 已有能力（可直接复用，不要重写）

1. 三种非交互面：`--mode text`、`--mode json`（事件 JSONL）、`--mode rpc`（33 命令 JSONL）。`resolve_app_mode` 在 `crates/kiana-coding-agent/src/app.rs:1103`，优先级 rpc > json > print/非 TTY > interactive；`to_print_output_mode` 在 `app.rs:1126`。
2. 现有输出模式只有两种：`crates/kiana-rpc-print/src/print_mode.rs:108-114` 的 `PrintOutputMode { Text, Json }`；`PrintModeOptions` 在 `:121-132`；`PrintSession` trait 在 `:145-218`；生产适配器在 `:390-402`（只覆盖 `agent_session`/`agent`/`set_auto_approve_ask`）。
3. 现有 JSON 分支的退出码恒为 0：`print_mode.rs:739-838` 的 `try_body` 在 `:834-836` 走 `else { 0 }`；错误/取消/预算只在 text 分支由 `standard_assistant_exit_code`（`:845`）转成 stderr + 1。`docs/guide/headless.md:97` 与 `:325-340` 明确记录了这个限制。
4. JSONL 序列化已统一走 `kiana-json`：`crates/kiana-rpc-print/src/jsonl.rs:78-82` 的 `serialize_json_line`；事件值由 `json_event.rs:244-274` 的 `to_wire_value`/`serialize_wire_line`/`serialize_event_line` 生成，键序由 `reorder_wire_keys`（`json_event.rs:97` 重导出）固定。`kiana-json` 模块文档说明 workspace 打开 `serde_json` 的 `preserve_order`，磁盘/网络/模型 JSON 必须用 `js_object::stringify`。
5. 结构化校验器已存在：`crates/kiana-ai/src/utils/validation.rs` 的 `check_json_schema`（`:3133`）、`collect_json_schema_errors`（`:3148`）、`collect_json_schema_errors_with_root`（`:3156`）、`format_validation_path`（`:590`）、`validate_tool_arguments`（`:5983`）；`ValidationError`（`:476-485`）含 `keyword`、`instance_path: String`、`message`、`params`，`MAX_ERRORS`（`:466`）有上限。
6. 预算引擎已存在：`crates/kiana-agent-core/src/budget.rs` 的 `BudgetConfig`（`:115-126`）、`BudgetSnapshot`（`:265-284`）、`record_usage`（`:389-405`）、`BudgetStopReason`（`:66-75`，字符串 `turnCapped/tokenCapped/costCapped/timeCapped`）、`BudgetKind`（`:40-49`，`turn/token/cost/wallClock`）；`Agent::budget()`/`set_budget` 在 `crates/kiana-agent-core/src/agent.rs:1225-1231`，budget handle 只在有 model 时创建（`crates/kiana-session/src/sdk.rs:749-751`）。
7. settings 里已有 `budget`/`loopGuard` 原始键；解析入口在 `crates/kiana-session/src/agent_session_services.rs:499`（`loop_guard_from_settings_or_default`）与 `:589`（`budget_config_from_settings`）。
8. 权限三层顺序（PreToolUse hook -> extension `tool_call` hook -> permission）已固定在 `crates/kiana-session/src/agent_session/tool_policy.rs:9-55`；`permission_before_tool_call` 在 `:216-237`；Ask 分支在 `:592-705`，当前无 UI 且未 `auto_approve` 时直接 `PermissionDenied`，reason 为 `"{reason} No interactive UI is available to approve this action."`（`:626`）。
9. 会话统计已存在：`SessionStats`/`SessionStatsTokens` 在 `crates/kiana-session/src/agent_session/types.rs:563-602`；`get_session_stats_inner` 在 `core_model.rs:346-413` 遍历整个会话。`get_last_assistant_text` 在 `navigation.rs:420`，inner 在 `core_model.rs:415+`（跳过空 aborted assistant、拼接 Text、js_trim、非空才 Some）。
10. 自定义工具通路已存在：`AgentSessionConfig.custom_tools: Vec<ToolDefinition>`（`types.rs:684`）、`allowed_tool_names`（`:696`）、`excluded_tool_names`（`:698`）；注册在 `tool_registry.rs:78-91`，激活过滤 `is_allowed_tool` 在 `tool_loadout.rs:51-66`。生产路径总会构造 `ExtensionRunner`（`session_init.rs:121-140`），因此 runner 为 Some，自定义工具可执行。
11. 运行时工具刷新范式已存在：`rebuild_builtin_tool_definitions`（`builtin_tools.rs:159-180`）演示“运行中置 pending refresh，空闲时 `refresh_tool_registry(None, false)`”。
12. 可复用的流式输入循环已存在：`crates/kiana-rpc-print/src/rpc_mode.rs:1078-1124` 的 `run_with_input<R: AsyncRead + Unpin>`/`run_input_loop`，配 `JsonlLineReader`（`jsonl.rs:84+`，Node StringDecoder 语义，64 KiB `READ_CHUNK`）。
13. 测试栈：`cargo nextest run -p <crate>`、`insta`、`tests/print_mode_parity.rs`（MockSession）、`tests/cli_smoke.rs`（真实二进制 `env!("CARGO_BIN_EXE_kiana")` + `env_clear` 隔离目录）、`tests/product_e2e.rs`（MockProvider 本地 HTTP + 真实二进制 + 请求捕获）、`tests/permission_cli.rs`、`tests/stdout_cleanliness.rs`；help 黄金文件 `tests/golden/help.txt` 与 `help_with_extensions.txt`。
14. `kiana-json` 是叶子 crate；`serde_json` 用 `preserve_order`（IndexMap），结构体字段顺序就是 JSON 键顺序。
15. `CancellationToken` 已在 `Agent::signal()`（`agent.rs:2386`）暴露，`Core::request_abort()`（`run.rs:637-651`）可 abort。

### 差距与缺陷（WP13 必须修）

- **G1 没有新 flag**：`crates/kiana-coding-agent/src/cli/args.rs:173-184` 只有预算/loopGuard 字段；help 选项列表 `:753-809` 没有 `--output-format`、`--input-format`、`--json-schema`、`--permission-prompt-tool`、`-o/--output-last-message`，也没有预算 flag（审计 :25/:35-46）。
- **G2 输出模式不足**：`PrintOutputMode` 只有 `Text`/`Json`；`--mode json` 只是事件流，没有“只输出一个 result”的模式；`--output-format` 不存在。
- **G3 没有 result 对象**：JSON 模式只有事件行；没有终态 `{"type":"result",...}`；审计 :179 给出目标形状。
- **G4 JSON 模式退出码恒 0**：`print_mode.rs:820-835` 的 `else { 0 }`；错误/abort/length/预算只在 text 分支生效；`headless.md:97` 是用户可见的已知限制。
- **G5 结构化输出缺失**：只有工具参数的 JSON schema 校验，没有 `--json-schema` / `StructuredOutput` 合成工具 / 重试 / 提醒。
- **G6 权限外包缺失**：Ask 分支没有外部 handler；无 UI 直接拒绝；没有 stdio 控制协议；没有 MCP 权限工具。
- **G7 stream-json 输入缺失**：只有 RPC 的 `run_with_input` 可复用；`app.rs:736`/`:1000` 的 `read_piped_stdin` 会把 stdin 当纯文本 prompt 读走，必须跳过。
- **G8 预算合并有缺陷**：`agent_session_services.rs:465-470` 用 `option.or_else(settings)` 整结构体覆盖；CLI 只给 `--max-turns` 时会丢掉 settings 的 `maxTokens`/`maxCostUsd`。`app.rs:1938-1961` 在只有部分 CLI flag 时构造“新鲜”的 `BudgetConfig`/`LoopGuardConfig`，同样丢字段。`--no-loop-guard` 的显式 false 与“未指定”无法区分。
- **G9 没有 `-o`**：没有任何“最后一条消息写文件”的实现。
- **G10 SDK 不是轻量 API**：`crates/kiana-coding-agent/src/sdk_exports.rs`（527 行 re-export facade）配合 `lib.rs:110,120` 再导出；`kiana-evals/Cargo.toml:20` 直接依赖 `kiana-coding-agent`。这不是可独立演进、可给外部用的 SDK。
- **G11 没有宿主工具执行入口**：`execute_nested_tool_call` 是 `Core` 的 `pub(super)`（`core_model.rs:8`），没有公开的 `execute_tool_for_host`；`excluded_tool_names` 在 `is_allowed_tool` 里**先**过滤（`tool_loadout.rs:51-66`），导致“隐藏但可执行”无法表达；`ToolExposure`（`kiana-ext-api/src/tool_types.rs:66-83`）也不解决该需求。
- **G12 stats 是会话累计值**：`get_session_stats_inner` 遍历全会话，`num_turns`/`usage`/`cost` 不能直接当“本次调用”的值；必须在每次 invocation 前快照、后做差。
- **G13 `structured_content` 在映射到 `ToolResultMessage` 时被丢弃**：合成输出不能依赖 `AgentToolResult.structured_content`，必须放在工具 `details` 或会话状态里。
- **G14 权限拒绝没有聚合**：只有 `PermissionDenied` 事件（`types.rs:343-350`，字段 `tool_name`/`reason`/`target`，无 `tool_use_id`），没有按 invocation 收集给 result 用的列表。

### 关键接口事实（决定实现方式，codex 不要绕）

- `AgentTool`/`AgentToolExecute` 的 `execute` **没有** ctx 参数（`kiana-agent-core/src/types.rs:377-459`）；`ToolDefinitionExecute::execute` **有** `ctx: Arc<dyn ExtensionToolContextApi>`（`kiana-ext-api/src/tool_types.rs:363-384`）；`wrap_tool_definition` 在 `kiana-tools/src/definition.rs:95-114`，可用 `missing_tool_context()` 单例。MCP 工具忽略 ctx。
- `BeforeToolCallResult { block, reason, terminate }` **不能**携带新 args（`types.rs:665-677`）；要把外部 handler 的 `updatedInput` 写回，必须拿到 `ToolArguments` newtype（`types.rs:726-761`，内部 `Arc<Mutex<JsonValue>>`，用 `get()/set()/update()`），即 `context.args.set(...)`。`tool_policy.rs:216-237` 从 `context.args.get()` 构造请求，`:592-705` 的 Ask 分支需要 `Option<&ToolArguments>` 才能写回。
- `AgentSession` 是 `Clone`（`Arc<Core>`），`Core` 是 Send+Sync；新增 handler/状态放 `Arc`，不要 `Rc`。handler trait 及其 future 必须是 `Send + Sync`（`Core` 的字段约束）；需要 LocalSet 的工作（扩展 UI/MCP 客户端）只能经 `dispatch_local`/`spawn_local` 进入，不能把 `Rc`/`RefCell` 跨进 `Core` 字段。
- `ToolDefinitionExecute::execute` 的返回是 `AgentToolResult`；`terminate: Option<bool>`，批量终止要求同一批每个调用都 terminate（`types.rs:256-301`）。
- `get_tool_definition` 是公开的并会 flush pending refresh（`accessors.rs:247-254`）；`set_active_tools_by_name` 在 `:257`；`session_id` 在 `:292`。
- `refresh_tool_registry` 只在 `!had_active_tool_names` 或 `include_all_extension_tools` 时自动激活新注册工具（`tool_registry.rs:57`、`:237-264`），所以 `StructuredOutput` 必须显式加入 active names。
- `PromptOptions.streaming_behavior`（`crates/kiana-session/src/agent_session/types.rs:501-512`）与 `StreamingBehavior::{Steer, FollowUp}`（`crates/kiana-ext-api/src/events.rs:533-541`）；`Core::prompt` 在 `run.rs:13`，排队分支在 `run.rs:169-183`（match 在 `:175-179`）；不指定 behavior 的排队会返回 `AgentSessionError::StreamingBehaviorRequired`。stream-json 输入**不要**用 run 内 steer，按“顺序处理 + 缓冲队列”实现。
- `PrintSession` 是 trait，`MockSession` 依赖它；新增方法必须给默认实现，否则 `print_mode_parity.rs` 全挂。
- `PrintModeOptions` 必须保持 `Clone + Debug + Default`；stream 输入通过新的入口参数/独立结构传，不要塞进 options 破坏构造点。

## 可抄来源

路径均相对 `/home/ctyun/code/kiana/reference_project`（Kiana 自身行另注）。许可证按仓库记录；“无”表示仓库没有 LICENSE 文件，按用户要求照抄，不影响采用。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/entrypoints/sdk/coreSchemas.ts:1399-1455` | 无 | `SDKResultSuccessSchema`/`SDKResultErrorSchema`/`SDKPermissionDenialSchema` 的字段与键序 | 只取审计窄 schema；去 `duration_*`/`modelUsage`/`fast_mode_state`/`uuid`/`errors`；`permission_denials` 改为 `{tool_name,reason,target}`；全部经 kiana-json 输出 | `crates/kiana-headless-protocol/src/result.rs` |
| `ClaudeCode/src/QueryEngine.ts:618-640` | 无 | success result：`num_turns = messages.length - 1`、`stop_reason`、`total_cost_usd`、`usage` | `num_turns` 改用 `SessionStats.assistant_messages` 增量；`result` 用 `get_last_assistant_text()`；`session_id` 用 `AgentSession::session_id` | `kiana-rpc-print/src/print_mode.rs`、`result.rs` |
| `ClaudeCode/src/QueryEngine.ts:848-872,983-1000,1024-1045,1078-1150` | 无 | `error_max_turns`/`error_max_budget_usd`/`error_max_structured_output_retries`/`error_during_execution` 的判定与文案 | 四类本地 cap 统一映射 `error_budget`（Kiana 更细）；结构化上限文案用 `Failed to provide valid structured output after 5 attempts`；`errors[]` 不输出 | `result.rs`、`print_mode.rs` |
| `ClaudeCode/src/cli/print.ts:917-974` | 无 | `outputFormat` switch、`json` 只写最后 result、text 的 error 文案、按最后 result `is_error` 退出 | 映射到 `PrintOutputMode`；text 分支保留 Kiana 现有文案；json 分支只写 result 行；统一 exit 不变量 | `print_mode.rs` |
| `ClaudeCode/src/cli/structuredIO.ts:330-465` | 无 | NDJSON 输入：空行跳过、`keep_alive`、`control_response` 解析/孤儿、未知类型忽略、`Missing request`/role/解析错误文案与 exit 1 | 用 serde + kiana-json 重写；错误文案逐字保留；`requestId` 归一化；只接受 `user`/`control_request`/`control_response`/`keep_alive` | `crates/kiana-headless-protocol/src/stream_input.rs`、`crates/kiana-rpc-print/src/headless_stream.rs` |
| `ClaudeCode/src/cli/structuredIO.ts:470-535` | 无 | `sendRequest`：pending map、abort 时发 `control_cancel_request` | 用 `HashMap<RequestId, oneshot>` + 取消 token；abort 时发 cancel 并 reject | `crates/kiana-rpc-print/src/stdio_control.rs` |
| `ClaudeCode/src/cli/structuredIO.ts:540-655`、`print.ts:4140-4266` | 无 | `createCanUseTool`：发 `can_use_tool` 请求、allow/deny、abort 竞态（`Permission prompt was aborted.`）、非法结果文案、`Tool permission request failed: ${error}` | trait 化；future 与 `Agent::signal()` select；allow 写回 `ToolArguments`；deny+interrupt 调 `request_abort` | `kiana-session`（Ask 分支）、`stdio_control.rs` |
| `ClaudeCode/src/cli/print.ts:4267-4330` | 无 | `getCanUseToolFn`：`stdio`、惰性 MCP 查找、缺工具/非 MCP 精确错误、`gracefulShutdownSync(1)` | MCP 工具通过 `execute_tool_for_host` 调用；错误文案逐字保留；找不到时 exit 1 | `stdio_control.rs`、`mcp_permission.rs` |
| `ClaudeCode/src/utils/permissions/PermissionPromptToolResultSchema.ts:1-127` | 无 | 输入 `{tool_name,input,tool_use_id?}`；allow `{behavior:'allow',updatedInput,updatedPermissions?,toolUseID?}`；deny `{behavior:'deny',message,interrupt?,toolUseID?}`；空 `updatedInput` = 原参数 | `updatedInput` 线格式必填、空对象归一为 None；`updatedPermissions` 解析后忽略；未知字段容忍 | `crates/kiana-headless-protocol/src/permission.rs` |
| `ClaudeCode/src/entrypoints/sdk/controlSchemas.ts:100-140,580-640`、`src/cli/print.ts:2831-2861` | 无 | `control_request`/`control_response`/`control_cancel_request`/`keep_alive` 形状；`can_use_tool` 字段；interrupt/end_session | 只保留 WP13 需要的子集；注意 **end_session 不在 controlSchemas**，而在 print.ts 的输入循环里处理；`request_id` + `requestId` alias；success/error response | `crates/kiana-headless-protocol/src/control.rs` |
| `ClaudeCode/src/utils/controlMessageCompat.ts:13-32` | 无 | `requestId` -> `request_id` 兼容 | 在反序列化前统一归一化（递归或仅顶层） | `stream_input.rs`、`control.rs` |
| `ClaudeCode/src/main.tsx:982-994,1826-1905` | 无 | flag 集合、`Invalid input format`/`requires stream-json` 文案、`--json-schema` 只在非交互生效 | flag 名用 Kiana 风格；Claude 原文只有 `Error: Invalid input format "xml".`（无 “Valid values”），Kiana 的合法值列表属于扩展文案；其余文案逐字保留；启动期 schema 校验比 Claude 更严格（Kiana fail-fast） | `crates/kiana-coding-agent/src/cli/args.rs`、`app.rs` |
| `ClaudeCode/src/tools/SyntheticOutputTool/SyntheticOutputTool.ts:1-163`、`src/utils/hooks/hookHelpers.ts:70-83` | 无 | 工具名 `StructuredOutput`、description/prompt、schema 校验、错误 `Output does not match required schema: ...`、成功 data、提醒文案 | `parameters` 用宽松 object（内部校验掌控错误文案）；schema 写进 description/prompt snippet；`terminate=true`；提醒文案逐字保留 | `crates/kiana-session` 的合成工具模块 |
| `codex/codex-rs/exec/src/cli.rs:79,99-104` | Apache-2.0 | `--output-schema <FILE>`、`-o/--output-last-message <FILE>` | Kiana 的 `--json-schema` 同时接受内联 JSON 与文件；`-o` 语义照抄 | `args.rs` |
| `codex/codex-rs/exec/src/lib.rs:1057-1068`、`exec-server/src/no_follow/mod.rs:24-90`、`exec/src/event_processor.rs:37-50`、`event_processor_with_jsonl_output.rs:643-650` | Apache-2.0 | 启动时绑定输出文件；只接受普通路径文件/继承流；拒绝多硬链；写前截断、写后校验路径；无尾随换行；空内容警告；失败轮不覆盖旧内容 | 去掉继承流/NUL 支持；用 std + libc `O_NOFOLLOW`（不引入 rustix）；保留“写前截断 + 写后校验 + 失败不写” | `crates/kiana-rpc-print/src/last_message.rs` |
| `gemini-cli/packages/core/src/output/json-formatter.ts:1-58` | Apache-2.0 | result 用 snake_case 字段（`session_id` 等） | 只借鉴命名；输出仍走 kiana-json | `result.rs` |
| `qwen-code/packages/sdk-typescript/src/transport/ProcessTransport.ts:13-150,332-339` | Apache-2.0 | SDK 子进程传输：spawn `--input-format stream-json --output-format stream-json`、逐行解析、stderr、abort/kill 升级 | Rust 版用 `tokio::process`；kill 用 terminate->等待->kill；stderr 单独 task 收集 | `crates/kiana-sdk/src/process.rs` |
| `qwen-code/packages/sdk-typescript/src/query/Query.ts:120-130,877-920,1000-1015,1045-1047,501-521,534-600` | Apache-2.0 | pending control map、close/finalize 与 result 的兑现（`1000-1015` 才是 result 等待；`280-300` 是 MCP server response，不是 result promise）、dispatch、interrupt | Rust 版用 oneshot pending map + mpsc 事件流；close 发 end_session | `crates/kiana-sdk/src/query.rs`、`client.rs` |
| `goose/crates/goose/src/providers/claude_code.rs:140-155,256-345,419-433,719,965-1002` | Apache-2.0 | **Rust/tokio** 子进程传输：`--input-format stream-json --output-format stream-json` 常驻子进程、stdin/stdout/stderr 三路、stderr 收集 task、`can_use_tool` 的 oneshot pending + `control_response` 写回、Drop 时 `start_kill` | 最贴近 Kiana 的现成 Rust 骨架；但 goose 直接 `serde_json::to_string` 写协议行，移植时必须换成 `kiana_json::stringify`；把 `ClaudeCodeProvider` 的 provider 语义剥离，只留进程/协议层 | `crates/kiana-sdk/src/{process,query}.rs` |
| Kiana 自身 `crates/kiana-rpc-print/src/jsonl.rs:84+`、`rpc_mode.rs:1078-1124` | MIT | `JsonlLineReader` 与 `run_with_input` 循环 | 把 reader 下沉到 `kiana-headless-protocol`，rpc-print 重导出；测试一起搬 | `crates/kiana-headless-protocol/src/jsonl.rs` |

### 无可抄源、自写

- 预算/loopGuard 的**逐字段合并**与 `--no-loop-guard` 显式覆盖：没有外部实现可抄；按 `Option<T>` overrides + settings 默认实现，行为见 AC20/AC22。
- `num_turns`/`usage`/`cost` 的**每次 invocation 增量**：外部 SDK 都没有 Kiana 的会话累计 stats 问题；用 `begin_invocation` 快照 + 差。
- `host_only_tool_names` 与 `reserved_tool_names`：Kiana 的 `is_allowed_tool`/`ToolExposure` 特有；自写过滤与 `execute_tool_for_host` 旁路。
- `-o` 的 libc `O_NOFOLLOW` + hardlink 拒绝：codex 用 rustix，Kiana 不新增依赖，按 `libc` 重写等价规则。
- `kiana-sdk` 的 Rust API（`KianaClient`/`KianaSession`/`Query`）：按 qwen 的行为仿写，类型自定。

## 验收条件

### 0. 契约冻结（所有 AC 的规范源）

#### 0.1 CLI flag 矩阵

| flag | 取值 | 语义 | 冲突/前置 |
|---|---|---|---|
| `--output-format <FORMAT>` | `text`、`json`、`stream-json` | 显式指定输出格式；隐含非交互（print） | 与 `--mode rpc` 冲突；显式值优先于 `--mode json` |
| `--input-format <FORMAT>` | `text`、`stream-json` | `stream-json` 从 stdin 逐行读 user/control 消息 | 需 effective output = `stream-json`；不能与位置 prompt/`@file` 同用；与 rpc 冲突 |
| `--json-schema <SCHEMA\|FILE>` | 内联 JSON 或 `@path`/路径 | 结构化输出 schema；注册 `StructuredOutput` | effective output 必须是 `json` 或 `stream-json`；与 rpc 冲突 |
| `--permission-prompt-tool <TOOL>` | `stdio` 或 `mcp__<server>__<tool>` | 把 Ask 外包；隐含非交互 | `stdio` 需 `--input-format stream-json`；与 rpc 冲突 |
| `-o, --output-last-message <FILE>` | 路径 | 成功后写最后一条 assistant 文本 | 与 rpc 冲突；启动时绑定 |
| `--max-turns <n>` | 正整数 | turn 预算 | 已在 `args.rs:173`，只是 help 缺失 |
| `--max-tokens <n>` | 正整数 | token 预算 | 同上 |
| `--max-cost-usd <usd>` | 正有限数 | cost 预算 | 同上 |
| `--max-wall-clock-ms <ms>` | 正整数 | 墙钟预算 | 同上 |
| `--no-loop-guard` | 布尔 | 显式关闭 loopGuard | 覆盖 settings 的 enabled |
| `--loop-guard-stop` | 布尔 | 命中即硬停 | 与 settings 的 stopOnDetection 逐字段合并 |

参数错误文案（Kiana **没有 clap**：`cli/args.rs` 的手写 `parse_args` 只往 `Args.diagnostics` 推裸消息，`app::main`（`app.rs:364-380`）统一加 `Error: `/`Warning: ` 前缀写 stderr；存在 error diagnostic 即 exit 1。下表给最终 stderr 文本，代码里只写裸消息）：

- `Error: Invalid output format "{value}". Valid values: text, json, stream-json`
- `Error: Invalid input format "{value}". Valid values: text, stream-json`
- `Error: --output-format requires text, json, or stream-json`（沿用 `--mode` 的缺值句式）
- `Error: --input-format requires text or stream-json`
- `Error: --json-schema requires a value`
- `Error: --permission-prompt-tool requires a value`
- `Error: -o/--output-last-message requires a value`
- `Error: --input-format=stream-json requires output-format=stream-json.`
- `Error: --permission-prompt-tool stdio requires --input-format=stream-json.`
- `Error: --json-schema requires output-format json or stream-json.`
- `Error: --output-format cannot be used with --mode rpc.`
- `Error: --input-format cannot be used with --mode rpc.`
- `Error: --permission-prompt-tool cannot be used with --mode rpc.`
- `Error: -o/--output-last-message cannot be used with --mode rpc.`
- `Error: --input-format=stream-json cannot be combined with positional prompt arguments.`
- `Error: --json-schema must be a JSON object`
- `Error: Failed to parse --json-schema: {detail}`
- `Error: Failed to read --json-schema file {path}: {detail}`
- `Error: Invalid JSON schema: {detail}`
- `Error: Failed to open --output-last-message file {path}: {detail}`

`--output-format` 的 effective 值优先级：显式 flag > `--mode json`（=stream-json）> `--mode rpc`（不允许输出格式）> 默认 text。任何新 flag 及 `--json-schema`/`-o` 都隐含非交互，不再进入 TUI。

#### 0.2 输出模式

- `PrintOutputMode::Text`：现有行为，stdout 打印 assistant 文本；错误/取消/预算写 stderr 并 exit 1。
- `PrintOutputMode::Json`（现有 `--mode json`，等价 `--output-format stream-json`）：先写 header，再写事件，每个 prompt 处理完追加一行 `result`。
- `PrintOutputMode::JsonResult`（`--output-format json`）：不写 header、不写事件，只写 `result`；单 prompt 进程写一行，stream 输入每处理一条 user 消息写一行。
- `JsonResult` 下 `/permissions` 等 panel command 不触发模型；其文本作为 `result.result`，`subtype=success`，不写额外行。现状 `try_panel_command`（`print_mode.rs:716-735`）只在 `Text` 生效（`:722` 注释明确 JSON 模式写裸文本会破坏协议）；S4 必须为 `JsonResult` 单独走 result 行，`Json` 模式保持不执行 panel command。
- 所有行用 `serialize_json_line` 的同一实现，行尾单个 `\n`；stdout 不得混入日志（现有 `stdout_cleanliness.rs` 继续通过）。

#### 0.3 `result` 对象（固定键序）

成功：

```json
{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"019...","num_turns":2,"total_cost_usd":0.12,"usage":{"input":10,"output":20,"cacheRead":0,"cacheWrite":0,"totalTokens":30,"cost":0.12},"stop_reason":"stop","permission_denials":[],"structured_output":null}
```

预算耗尽（只在 `subtype=error_budget` 时追加 `budget`，永远在最后）：

```json
{"type":"result","subtype":"error_budget","is_error":true,"result":"...","session_id":"019...","num_turns":3,"total_cost_usd":2.03,"usage":{"input":10,"output":20,"cacheRead":0,"cacheWrite":0,"totalTokens":30,"cost":2.03},"stop_reason":"costCapped","permission_denials":[],"structured_output":null,"budget":{"kind":"cost","limit":2.0,"used":2.03}}
```

规则：

1. 顶层键序固定为 `type, subtype, is_error, result, session_id, num_turns, total_cost_usd, usage, stop_reason, permission_denials, structured_output`，可选 `budget` 最后。`usage` 内固定 `input, output, cacheRead, cacheWrite, totalTokens, cost`。`permission_denials[]` 固定 `tool_name, reason, target`。
2. `subtype ∈ {success, error_during_execution, error_budget, error_max_structured_output_retries}`。`is_error == (subtype != "success")`。
3. `result` = 最后一次 assistant 文本（`get_last_assistant_text()`，已 trim），没有则 `""`；不把错误消息塞进 `result`。
4. `session_id` = 当前会话 id。`num_turns` = 本次 invocation 的 `assistant_messages` 增量（stream 输入按每条 user 消息分别计）。`total_cost_usd` = cost 增量；`usage.*` = token 增量，`usage.cost` 与 `total_cost_usd` 同值。
5. `stop_reason` = 最后一条 assistant 的 `StopReason` serde 名（camelCase：`pending/stop/length/toolUse/error/aborted/deferred/turnCapped/tokenCapped/costCapped/timeCapped`），无 assistant 则 `null`。`pending` 是初始态、理论上不应出现在终态；若出现则原样输出 `"pending"` 并按 `error_during_execution` 处理（防御性分支，AC14 覆盖）。
6. `permission_denials` = 本次 invocation 内所有被拒绝的权限请求（规则拒绝、hook 拒绝、外部 handler 拒绝、abort 拒绝），去重按发生顺序；`target` 为空时写 `""`。
7. `structured_output` 始终存在：成功时为工具参数对象，否则 `null`。
8. 数字用 kiana-json 的 JS 数字格式：整数不带 `.0`，非有限值不允许（预算/成本未知时 `0`，并靠 `budget`/`stop_reason` 表达）。

#### 0.4 退出码

| 情况 | 退出码 | result |
|---|---|---|
| `subtype=success` | 0 | 有（json/stream-json） |
| `error_during_execution`（prompt error/abort/`stop_reason=error|aborted|length`） | 1 | 有 |
| `error_budget`（四类 cap 任一） | 1 | 有 + `budget` |
| `error_max_structured_output_retries` | 1 | 有 |
| 启动/参数/输入行解析错误 | 1 | 无（已输出的行保留） |
| SIGTERM | 143 | 无（沿用现状，不 flush result） |
| SIGHUP | 129 | 无（沿用现状） |
| stream 输入里最后一条 result 是 error | 1 | 最后一条 |
| stream 输入无任何 user 消息 | 0 | 无 |

不变量：进程最终退出码只由**最后一条已写出的 result** 决定；文本模式继续沿用现有 stderr 文案与码。

#### 0.5 结构化输出

- schema 必须是 JSON 对象（`type` 可缺省但整体是 object）；启动期做语法 + 本地 schema 校验（正则、类型、必填、enum、`$ref` 仅本地）；不通过则 exit 1，不启动会话。
- 工具名固定 `StructuredOutput`；description 固定 `Return structured output in the requested format`；prompt snippet 固定 `Use this tool to return your final response in the requested structured format. You MUST call this tool exactly once at the end of your response to provide the structured output.`；description/prompt 里附上用户 schema 的 kiana-json 序列化文本。
- 工具 `parameters` 固定为宽松对象 `{"type":"object","additionalProperties":true}`，内部用 `collect_json_schema_errors` + `format_validation_path` 校验；错误文案 `Output does not match required schema: {path}: {message}, ...`（`path` 为 `format_validation_path` 结果，多错误逗号分隔）。
- 成功返回 data 固定 `Structured output provided successfully`，`terminate=Some(true)`，会话状态记录 `structured_output`。
- 单次 invocation 最多 5 次**非法** `StructuredOutput` 调用；第 5 次非法后返回错误并终止，打印层产出 `error_max_structured_output_retries`，stderr 固定 `Error: Failed to provide valid structured output after 5 attempts`。
- 模型未调用工具就停止时，打印层追加提醒 prompt（内容固定 `You MUST call the StructuredOutput tool to complete this request. Call this tool now.`），最多 5 轮；仍无有效输出则同上错误。
- schema 不写入会话文件；旧会话（无 schema）照常加载；新会话重开不带 flag 时工具不存在。

#### 0.6 权限回调协议

stdio（仅 `--input-format stream-json`）：

- CLI -> 宿主（stdout，和事件流混排）：
  `{"type":"control_request","request_id":"req_1","request":{"subtype":"can_use_tool","tool_name":"Write","input":{...},"tool_use_id":null,"permission_suggestions":[],"blocked_path":null,"decision_reason":"...","title":"...","display_name":"...","description":"..."}}`
  其中 `subtype/tool_name/input` 必填，其余可选省略；`requestId` 作为 `request_id` 的 alias 接受。
- 宿主 -> CLI（stdin）allow：
  `{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{"behavior":"allow","updatedInput":{"path":"/tmp/x","content":"y"},"updatedPermissions":[],"toolUseID":null}}}`
  `updatedInput` 线格式必填，`{}` 表示沿用原参数；`updatedPermissions` 解析后忽略（WP04 再实现）。
- deny：
  `{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{"behavior":"deny","message":"no","interrupt":true,"toolUseID":null}}}`
  `interrupt=true` 时调用 `Core::request_abort()`，本轮终止。
- error：
  `{"type":"control_response","response":{"subtype":"error","request_id":"req_1","error":"..."}}` -> deny，reason `Tool permission request failed: {error}`。
- abort：CLI 发 `{"type":"control_cancel_request","request_id":"req_1"}`，同时以 reason `Permission prompt was aborted.` deny；宿主的迟到 response 被忽略。
- 顺序：规则/hook 拒绝不询问；只有 permission 引擎返回 Ask 才询问；外部 handler > `--yes`/`auto_approve_ask` > 无 UI 拒绝。
- MCP：`--permission-prompt-tool mcp__server__tool` 用 `execute_tool_for_host` 调用；该工具必须从模型可见工具列表隐藏。缺工具文案 `Error: MCP tool {name} (passed via --permission-prompt-tool) not found. Available MCP tools: {list or none}`；非 MCP 文案 `Error: tool {name} (passed via --permission-prompt-tool) must be an MCP tool`；两者 stderr + exit 1。工具返回非文本/非法 JSON/不合 schema：`Permission prompt tool returned an invalid result. Expected a single text block param with type="text" and a string text value.` 或 `Tool permission request failed: {error}`。

#### 0.7 stream-json 输入

- 只接受 `user`、`control_request`、`control_response`、`keep_alive`；其它类型静默忽略（debug 日志）。
- 空行跳过；每行先 `normalize requestId -> request_id`，再用 `kiana_json::js_parse::parse`（严格 JSON.parse 语义）解析。
- user 消息必须是 `{"type":"user","message":{"role":"user","content":...}}`；role 非 user -> `Error: Expected message role 'user', got '{role}'` + exit 1；content 只支持文本块，图片/其它类型 -> `Error: stream-json input only supports text content.` + exit 1。
- 解析失败 -> `Error parsing streaming input line: {line}: {error}` + exit 1；`control_request` 缺 `request` -> `Error: Missing request on control_request` + exit 1。
- 处理模型：reader task 把行送入 channel；driver 维护 FIFO 队列；当前 prompt 未完成时收到的 user 消息只入队，不 steer；每条处理完写一行 result（`JsonResult` 或 `Json` 模式）。
- interrupt：空闲时回 success，无 result；运行中 abort 当前 prompt，写 error_during_execution result，回 success，继续。
- end_session：abort 当前，写当前 result，回 success，退出（退出码按最后 result）。
- EOF：空闲直接 exit 0；运行中让当前 prompt 收尾（未决权限按 abort 拒绝），写 result 后 exit；不等待新输入。
- `--input-format stream-json` 时不读 piped stdin 作为 prompt；位置 prompt 参数直接报错（0.1）。

#### 0.8 `-o/--output-last-message`

- 启动时 open：`O_WRONLY|O_CREAT|O_CLOEXEC|O_NOFOLLOW`，新建文件 mode 0600；拒绝 symlink、hardlink（`nlink > 1`）、目录、FIFO、设备；失败 stderr + exit 1。
- 只在**成功轮**（result.subtype=success）写：写前 `set_len(0)`（仅普通文件），`write_all`，flush，再 `fstat` 与路径 `stat` 比对（dev/ino）确认未被替换；不写尾随换行。
- 失败轮/abort/预算耗尽不写，旧内容保留。
- 内容：`get_last_assistant_text()`；为空则 `structured_output` 的 kiana-json 紧凑文本；仍为空则写空内容到 stderr 固定 `Warning: no last agent message; wrote empty content to {path}`。
- 写失败 -> stderr `Error: Failed to write --output-last-message file {path}: {detail}` + exit 1（即使 result 已输出）。

#### 0.9 SDK API（`kiana-sdk`）

```rust
pub struct KianaOptions {
    pub executable: PathBuf,              // 默认 "kiana"
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub model: Option<String>,
    pub json_schema: Option<serde_json::Value>,
    pub extra_args: Vec<String>,
    pub permission_handler: Option<Arc<dyn PermissionHandler>>,
}
pub trait PermissionHandler: Send + Sync {
    fn decide(&self, request: PermissionPromptRequest, cancel: CancellationToken)
        -> BoxFuture<'_, Result<PermissionPromptOutcome, PermissionError>>;
}
pub struct KianaClient;
impl KianaClient {
    pub async fn connect(options: KianaOptions) -> Result<KianaSession, SdkError>;
}
impl KianaSession {
    pub async fn query(&self, prompt: impl Into<String>) -> Result<Query, SdkError>;
    pub async fn interrupt(&self) -> Result<(), SdkError>;
    pub async fn close(self) -> Result<(), SdkError>;
}
impl Query {
    pub async fn next_event(&mut self) -> Option<Result<ProtocolEvent, SdkError>>;
    pub async fn result(&mut self) -> Result<ResultObject, SdkError>;
}
```

- 固定 spawn 参数含 `--print --input-format stream-json --output-format stream-json`；有 schema 时加 `--json-schema <compact json>`；有 handler 时加 `--permission-prompt-tool stdio`。schema 的 argv 序列化必须用 `kiana_json::stringify`（不得用 `serde_json::to_string`）；SDK 内部可以用 `serde_json::Value` 承载数据，但任何写出的行/argv JSON 都走 kiana-json。
- `Query::next_event` 把 CLI 的 header/事件/result/control_request 映射为 `ProtocolEvent`；`result()` 消费到 `type=result` 并返回；非零退出映射 `SdkError::Exit { code, stderr }`。
- `close` 发 end_session，等待退出（超时 5s），超时 terminate，再 2s kill，必须 `wait` 回收；Drop 兜底 kill。
- SDK 不得依赖 `kiana-coding-agent`/`kiana-session`/`kiana-ai`/`kiana-tools`；所有写出行用 `kiana-json`。

### 1. 验收条件清单

每条均为 Given/When/Then；`验证` 给出可执行命令与测试名；`通过标准` 为机器可判定断言。

#### A. CLI 与模式

**WP13-AC01 输出格式参数解析**
- Given：`crates/kiana-coding-agent/tests/args.rs` 新增参数解析用例。
- When：分别传 `--output-format text`、`json`、`stream-json`、非法值 `xml`、缺值。
- Then：三个合法值进入 `Args.output_format`；非法值的诊断消息为 `Invalid output format "xml". Valid values: text, json, stream-json`，`app::main` 加 `Error: ` 后写 stderr 且 exit 1；缺值为 `--output-format requires text, json, or stream-json` 诊断。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/args_.*output_format/)'`（`args_accepts_output_format_values`、`args_rejects_output_format_value`）。
- 通过标准：3 个合法用例 `Some(...)`，非法用例退出码 1 且 stderr 精确匹配；无 panic。

**WP13-AC02 输入格式参数解析**
- Given：同上测试文件。
- When：传 `--input-format text`、`stream-json`、非法 `xml`。
- Then：合法值进入 `Args.input_format`；非法值使用 0.1 精确文案 + exit 1。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/args_.*input_format/)'`。
- 通过标准：字段值与错误文案精确匹配；`stream-json` 且未给 output 时后续组合校验报错（AC03）。

**WP13-AC03 参数组合校验**
- Given：参数解析后的校验函数（`Args.diagnostics` 追加 error，或 `app::main` 的启动前校验）。
- When：构造 8 组组合：stream 输入 + text 输出；stdio 权限 + text 输入；`--json-schema` + text 输出；`--output-format` + `--mode rpc`；`--input-format` + rpc；`--permission-prompt-tool` + rpc；`-o` + rpc；stream 输入 + 位置 prompt。
- Then：每组都 stderr 精确匹配 0.1 对应文案并 exit 1；合法组合（stream 输入 + stream 输出 + stdio 权限 + schema）通过。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/args_rejects_.*headless/)'`（新增 8 个用例）。
- 通过标准：8 个非法组合全部 exit 1 且文案精确；合法组合 exit 0 并进入 print 模式。

**WP13-AC04 `--json-schema` 读取与启动校验**
- Given：临时目录下合法 schema 文件、非法正则 schema、顶层数组 schema、坏 JSON 文件、不存在的文件。
- When：分别以 `--json-schema '<json>'`、`--json-schema @file`、`--json-schema path` 启动。
- Then：合法 schema 解析为对象并进入配置；坏 JSON -> `Error: Failed to parse --json-schema: ...`；坏文件 -> `Error: Failed to read --json-schema file {path}: ...`；顶层数组 -> `Error: --json-schema must be a JSON object`；坏正则 -> `Error: Invalid JSON schema: ...`；均 exit 1。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/json_schema_/)'`（`json_schema_inline_and_file`、`json_schema_rejects_non_object`、`json_schema_rejects_bad_regex`）。
- 通过标准：5 类输入的结果/文案/退出码全部精确；合法 schema 在启动前即完成校验（不创建会话文件）。

**WP13-AC05 权限工具与 `-o` 参数校验**
- Given：参数解析。
- When：`--permission-prompt-tool stdio` 无 stream 输入；`--permission-prompt-tool ''`；`-o ''`；`-o` 指向目录（启动期）；`--permission-prompt-tool mcp__x__y` + text 输出（应允许）。
- Then：前三种按 0.1 报错；目录在启动期 open 失败并 exit 1；MCP + text 允许。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/permission_prompt_tool_|last_message_arg/)'`。
- 通过标准：错误文案/退出码精确；MCP + text 能进入 print 模式。

**WP13-AC06 help/usage 黄金**
- Given：`tests/golden/help.txt`、`tests/golden/help_with_extensions.txt`。
- When：运行 `kiana --help` 与带扩展的 help。
- Then：输出包含 `--output-format`、`--input-format`、`--json-schema`、`--permission-prompt-tool`、`-o, --output-last-message`、`--max-turns`、`--max-tokens`、`--max-cost-usd`、`--max-wall-clock-ms`、`--no-loop-guard`、`--loop-guard-stop`；黄金文件更新后逐字节匹配。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/help/)'`。
- 通过标准：两个黄金文件与二进制输出完全一致；无多余/缺失行。

**WP13-AC07 输出模式映射与优先级**
- Given：`resolve_app_mode`/`to_print_output_mode`。
- When：组合 `--mode json`、`--output-format text/json/stream-json`、`--print`、无 TTY、`--json-schema`。
- Then：`--mode json` -> `Json`；显式 `--output-format text` 覆盖 `--mode json` -> `Text`；`--output-format json` -> `JsonResult`；`--json-schema` 隐含非交互但模式仍由输出格式决定；无 TTY 默认 text。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/output_format_.*mode|mode_.*output_format/)'`。
- 通过标准：映射表 8 组全部匹配；不进入 interactive/TUI（无 TTY 也能直接返回）。

**WP13-AC08 result 固定键序与字节稳定**
- Given：`kiana-headless-protocol` 的 `ResultObject`。
- When：构造 AC0.3 的成功对象并序列化；再构造 `error_budget` 对象。
- Then：输出行与 `tests/golden/result_success.jsonl`、`result_budget.jsonl` 逐字节相同；键序按 0.3；`totalTokens` 为整数时无 `.0`；末尾恰好一个 `\n`；用 `kiana_json::js_parse::parse` 反解后对象键序一致。
- 验证：`cargo nextest run -p kiana-headless-protocol -E 'test(/result_.*exact|result_key_order/)'`。
- 通过标准：两个黄金文件逐字节相等；`serde_json::to_string`/`to_value` 在 `src/` 中零出现（grep 检查）。

**WP13-AC09 subtype/is_error/stop_reason/退出码矩阵**
- Given：真实二进制 + MockProvider，构造 9 个用例（按 subtype 归成 6 类）：正常 stop、length、abort、provider error、四类预算 cap（turn/token/cost/wallClock）、结构化重试上限。
- When：分别以 `--output-format json` 运行。
- Then：subtype 分别为 `success`、`error_during_execution`、`error_during_execution`、`error_during_execution`、`error_budget`、`error_max_structured_output_retries`；`is_error` 与 subtype 一致；`stop_reason` 对应 `stop/length/aborted/error/{cap}/stop`；退出码只由最后 result 决定（success 0，其余 1）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/result_error_exit_codes|result_stop_reason_matrix/)'`。
- 通过标准：9×4 表（9 个用例 × subtype/is_error/stop_reason/exit）全部精确；无任何用例出现“subtype=success 但 exit 1”。

**WP13-AC10 `--output-format json` 只输出单对象**
- Given：MockProvider 一次正常回答，stdout 捕获；另跑一个 `/permissions` panel command。
- When：`kiana --print --output-format json "hi"`；以及 `kiana --print --output-format json "/permissions"`。
- Then：普通 prompt 的 stdout 只有一行，`type=result`；没有 header/init/assistant/tool 事件；行尾一个 `\n`；stderr 为空（除 debug）。panel command 的 stdout 也只有一行 result，`subtype=success`、`result.result` 等于 panel 文本、模型 mock 零请求；`--output-format stream-json` 下 panel command 不执行（事件流里无 panel 输出）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/output_format_json_single_result/)'`。
- 通过标准：两种 prompt 的行数都为 1、JSON 可解析、`stdout.matches('\n').count() == 1`；panel 用例模型请求数 0；stream-json 用例无 panel 文本。

**WP13-AC11 `--mode json` 追加 result 且旧事件字节不变**
- Given：S4 开始时从未修改的二进制录制 `tests/golden/json_mode_prefix.jsonl`（header + 至少一个 assistant 事件），再实现 result。
- When：同一 prompt 用 `--mode json` 重跑。
- Then：新 stdout 的前 N 行与 golden 逐字节相同；第 N+1 行是 `type=result`；result 是最后一行；没有额外空行。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/mode_json_appends_result/)'`；同时 `cargo nextest run -p kiana-rpc-print -E 'test(/print_mode/)'`。
- 通过标准：前缀字节相等；result 行数恰好 1；现有 parity 测试零失败。

**WP13-AC12 stats 增量**
- Given：会话先跑一轮（assistant/tokens/cost 非零），再跑第二轮；MockProvider 两轮 token 固定。
- When：只检查第二轮 result。
- Then：`num_turns` 只等于第二轮 assistant 数；`usage.input/output/cacheRead/cacheWrite/totalTokens` 与 `total_cost_usd` 都只含第二轮增量；与 `SessionStats` 总和不等（若第一轮非零）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/result_usage_delta/)'`。
- 通过标准：两轮 result 的 usage 差值等于第二轮实际；`num_turns=1` 而非累计值。

**WP13-AC13 `permission_denials` 聚合**
- Given：MockProvider 触发两次工具调用：一次被规则拒绝，一次被外部 handler 拒绝（或 no-UI 拒绝）。
- When：运行 `--output-format json`。
- Then：result 的 `permission_denials` 长度 2，顺序为发生顺序，条目键固定 `tool_name, reason, target`；文本模式不受影响。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/result_permission_denials/)'`。
- 通过标准：2 条记录、字段/顺序精确；同一 invocation 结束后状态清零（下一轮 result 为空）。

**WP13-AC14 stop_reason 映射**
- Given：协议单元测试 + e2e。
- When：对 `StopReason` 的 11 个变体（含 `pending`）`pending/stop/length/toolUse/error/aborted/deferred/turnCapped/tokenCapped/costCapped/timeCapped` 与无 assistant 构造 result。
- Then：输出字符串与 serde 名一致；无 assistant 为 `null`；`pending` 原样输出且 subtype 被降级为 `error_during_execution`；`toolUse` 只可能出现在中间轮，不进入最终 result（最终轮没有 toolUse 时）。
- 验证：`cargo nextest run -p kiana-headless-protocol -E 'test(/stop_reason/)'`。
- 通过标准：11 个映射 + null 全部精确；未知值不可能构造（枚举封闭）。

**WP13-AC15 无 assistant 文本的 result**
- Given：MockProvider 返回只有工具调用、没有 Text 的 assistant，且工具成功。
- When：`--output-format json`。
- Then：`result=""`，`subtype=success`，`stop_reason` 为最后 assistant 的 stop；不 panic、不把 tool 输出当 result。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/result_without_assistant_text/)'`。
- 通过标准：`result` 字段存在且为空串；其余字段完整。

**WP13-AC16 JSON 模式错误退出码**
- Given：MockProvider 返回 provider error（HTTP 500 或错误事件）。
- When：`--output-format json` 与 `--output-format stream-json`。
- Then：两者都有 `subtype=error_during_execution`、`is_error=true`，退出码 1；运行时错误不再额外写 stderr（只有 result）；启动错误仍 stderr + 无 result。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/json_error_exit_codes/)'`。
- 通过标准：两种模式退出码均为 1；stdout 最后一行是 error result；stderr 不含 `Error:`（除可选 debug）。

**WP13-AC17 text 模式回归**
- Given：现有 `print_mode_parity.rs`、`cli_smoke.rs`、`stdout_cleanliness.rs`。
- When：跑 `--mode text` 的现有用例与预算耗尽用例。
- Then：stdout/stderr 与改动前一致；预算文案仍是 `Request stopped: the {kind} budget was exhausted.`；退出码仍是 1；不出现 result JSON。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(/print_mode/)'` 与 `cargo nextest run -p kiana-coding-agent -E 'test(/cli_smoke|stdout_cleanliness|product_e2e/)'`。
- 通过标准：现有测试零失败；text 模式 stdout 不含 `"type":"result"`。

**WP13-AC18 信号退出码**
- Given：真实二进制在 stream-json 事件输出中。
- When：分别发 SIGTERM/SIGHUP。
- Then：退出码 143/129；不写 result 行；不 panic；会话清理沿用现状。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(/signal/)' --run-ignored`（Unix only；真实 OS 信号用例在 `crates/kiana-rpc-print/tests/signal_exit_codes.rs` 且全部 `#[ignore]`，先 `cargo build -p kiana-coding-agent` 供其定位 `kiana` 二进制）。
- 通过标准：seam/映射用例与 `--run-ignored` 的真实信号用例全部通过；`ExitStatus::code()` 精确 143/129；stdout 无 `"type":"result"`。

#### B. 预算与 loopGuard

**WP13-AC19 预算 flag 进 help/docs**
- Given：help 黄金与文档。
- When：检查 `--help` 与 `docs/guide/cli.md`、`docs/guide/headless.md`。
- Then：6 个预算/loopGuard flag 都有说明、默认值和“CLI > session > settings”优先级；headless 文档有 result/exit/预算样例。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/help/)'` + `grep -n "max-turns\|max-tokens\|max-cost-usd\|max-wall-clock-ms\|no-loop-guard\|loop-guard-stop" docs/guide/cli.md docs/guide/headless.md`。
- 通过标准：help 黄金匹配；两个文档各至少命中 6 个 flag 名称。

**WP13-AC20 budget settings 与 CLI 逐字段合并**
- Given：settings 含 `{"budget":{"maxTurns":40,"maxTokens":1000,"maxCostUsd":2.0}}`；CLI 只给 `--max-turns 5`。
- When：构建 `AgentSessionOptions`/`SessionServices`。
- Then：effective `BudgetConfig` 为 `max_turns=5, max_tokens=1000, max_cost_usd=2.0`；CLI 未给 `--max-cost-usd` 不丢 settings 值；CLI 给 `--max-cost-usd 3.0` 时覆盖。
- 验证：`cargo nextest run -p kiana-session -E 'test(/budget_settings_cli_field_merge/)'`（新文件 `crates/kiana-session/tests/budget_config_merge.rs`）。
- 通过标准：3 组 effective 值精确；旧 `or_else` 整结构覆盖的行为不再存在。

**WP13-AC21 预算耗尽 result**
- Given：MockProvider 无限工具循环；`--max-turns 1`；以及 `--max-cost-usd` 低价模型。
- When：`--output-format json`。
- Then：result `subtype=error_budget`、`is_error=true`、`stop_reason=turnCapped/costCapped/tokenCapped/timeCapped`、`budget.kind` 对应 `turn/cost/token/wallClock`、`budget.limit`/`used` 为 JS 数字、退出码 1；四类 cap 的映射单元测试全通过。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/budget_exhaustion_result/)'` 与 `cargo nextest run -p kiana-agent-core -E 'test(/budget/)'`。
- 通过标准：turn/cost 两个 e2e + token/wallClock 两个单元映射全部精确；`is_error` 与 subtype 一致。

**WP13-AC22 loopGuard 合并与优先级**
- Given：settings `{"loopGuard":{"enabled":true,"stopAt":5}}`；CLI `--loop-guard-stop`；另一组 CLI `--no-loop-guard`。
- When：构建 effective config。
- Then：第一组 `enabled=true, stopAt=5, stopOnDetection=true`；第二组 `enabled=false` 且保留其它字段；无 CLI 时完全用 settings；无 settings 时用默认。
- 验证：`cargo nextest run -p kiana-session -E 'test(/loop_guard_settings_cli_merge/)'`。
- 通过标准：4 组 effective 值精确；`--no-loop-guard` 的显式 false 不被 `or_else` 吃掉。

#### C. 结构化输出

**WP13-AC23 StructuredOutput 工具注册**
- Given：会话配置 `structured_output_schema=Some({...})`。
- When：`get_tool_definition("StructuredOutput")`、检查 prompt snippets、检查 `allowed_tool_names`/`excluded_tool_names` 过滤。
- Then：工具存在、`parameters` 是宽松 object、description/prompt 含 schema 文本；没有 schema 时不存在；设置 `allowed_tool_names=["Bash"]` 或 `excluded_tool_names=["StructuredOutput"]` 时仍可见/可执行（保留名优先）；不会出现在普通 `--tools` 列表的“用户可选”集合里。
- 验证：`cargo nextest run -p kiana-session -E 'test(/structured_tool_registration/)'`（新文件 `crates/kiana-session/tests/structured_output.rs`）。
- 通过标准：上述 5 个断言全部通过；工具描述包含 AC0.5 的固定文本。

**WP13-AC24 结构化输出成功**
- Given：MockProvider 第一轮调用 `StructuredOutput`，参数满足 schema，`terminate=true`。
- When：`--json-schema <schema> --output-format json`。
- Then：`structured_output` 等于参数；工具结果 data 为 `Structured output provided successfully`；循环在该工具后终止；result subtype success、exit 0；`result` 可为空串。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/structured_output_success/)'`。
- 通过标准：`structured_output` 深比较相等；工具结果文本精确；exit 0。

**WP13-AC25 非法后重试成功**
- Given：MockProvider 第一次调用缺必填字段，第二次合法。
- When：同上。
- Then：第一次工具返回错误，文本以 `Output does not match required schema: ` 开头且包含 `root:`/字段路径；第二次成功；`structured_output` 为第二次参数；exit 0；attempts 计数为 2。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/structured_output_retry_success/)'`。
- 通过标准：错误前缀精确、路径含 `root` 或字段名；最终成功；无额外提醒轮。

**WP13-AC26 连续非法达到上限**
- Given：MockProvider 连续 5 次调用 `StructuredOutput` 且都非法。
- When：同上。
- Then：第 5 次后不再重试；result `subtype=error_max_structured_output_retries`、`is_error=true`；stderr 精确 `Error: Failed to provide valid structured output after 5 attempts`；exit 1；`structured_output=null`。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/structured_output_max_retries/)'`。
- 通过标准：模型调用次数恰好 5（第 5 次后 terminate）；文案/退出码精确。

**WP13-AC27 未调用工具的提醒重试**
- Given：MockProvider 第一轮只回文本、不调用工具，第二轮在收到提醒后调用合法工具。
- When：同上。
- Then：第二轮请求消息中包含精确提醒 `You MUST call the StructuredOutput tool to complete this request. Call this tool now.`；最终 success、`structured_output` 非空；提醒轮数 1；若连续 5 轮仍不调用则产出 AC26 同类错误。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/structured_output_reminder_retry/)'`。
- 通过标准：MockProvider 捕获的第二次请求包含提醒原文；最终 exit 0；上限分支测试 exit 1。

**WP13-AC28 非法 schema 启动失败**
- Given：`--json-schema` 传坏 JSON、顶层数组、坏正则、远程 `$ref`。
- When：启动。
- Then：坏 JSON/文件/非对象/坏正则按 AC04 文案 exit 1；远程 `$ref` 报 `Error: Invalid JSON schema: only local $ref is supported`；不创建会话文件、不发起模型请求。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/structured_output_invalid_schema/)'`。
- 通过标准：4 类均 exit 1 且无会话文件；模型 mock 零请求。

**WP13-AC29 schema 不持久化与旧会话兼容**
- Given：带 schema 跑一轮，检查 session JSON；再用同一 session 重开不带 schema；另用改造前生成的旧 session 文件。
- When：`--resume`。
- Then：session 文件中没有 schema 字段；重开时 `StructuredOutput` 不存在；旧 session 正常加载、可继续对话；不迁移、不报错。
- 验证：`cargo nextest run -p kiana-session -E 'test(/structured_schema_not_persisted/)'` 与 `cargo nextest run -p kiana-coding-agent -E 'test(/session_compat/)'`。
- 通过标准：session JSON grep 不到 schema；旧文件加载成功；无新增迁移版本。

#### D. 权限回调

**WP13-AC30 stdio 权限允许**
- Given：真实二进制 + MockProvider 返回 `Write` 工具调用；测试宿主读写 stdin/stdout；启动参数 `--input-format stream-json --output-format stream-json --permission-prompt-tool stdio --yes`。
- When：宿主读到 `control_request`，回复 allow `updatedInput={}`。
- Then：request 含 `subtype=can_use_tool`、`tool_name=Write`、`input`；即使有 `--yes` handler 仍被调用；工具执行成功；result success；退出 0。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/permission_stdio_allow/)'`（新文件 `tests/headless_permission.rs`）。
- 通过标准：handler 调用次数 1；request 字段正确；文件被写入；exit 0。

**WP13-AC31 updatedInput 生效**
- Given：同 AC30，request 的 input 为 `{"file_path":".../a.txt","content":"old"}`。
- When：allow 回复 `updatedInput={"file_path":".../b.txt","content":"new"}`。
- Then：实际执行使用 b.txt/new；a.txt 不存在；工具结果对应 b；result success。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/permission_stdio_updated_input/)'`。
- 通过标准：b.txt 内容为 `new`；a.txt 不存在；handler 只调用一次。

**WP13-AC32 拒绝并中断**
- Given：同 AC30。
- When：回复 deny `{"behavior":"deny","message":"not allowed","interrupt":true}`。
- Then：工具不执行；reason 为 `not allowed`；本轮 abort；result `error_during_execution`、`stop_reason=aborted`；后续模型调用不发生；exit 1。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/permission_stdio_deny_interrupt/)'`。
- 通过标准：目标文件不存在；模型请求数停在 1；result 字段/退出码精确。

**WP13-AC33 abort 竞态**
- Given：权限请求 pending。
- When：分别（a）宿主发 `control_cancel_request`；（b）stream 输入发 `interrupt`；（c）进程收到取消 token（SIGTERM 之外的会话 abort）。
- Then：三种都立即以 reason 精确 `Permission prompt was aborted.` deny；迟到 response 被忽略；不 panic；根据场景写 result 并继续/退出。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/permission_stdio_abort_race/)'`。
- 通过标准：延迟 response 不改变结果；denial reason 精确；无死锁（测试 10s 超时内完成）。

**WP13-AC34 control 协议容错**
- Given：协议单元测试 + e2e 宿主。
- When：输入空行、`keep_alive`、未知 `type`、`requestId` alias、孤儿 `control_response`、重复 response、缺 `request` 的 control_request。
- Then：前五类不崩溃、不产生 result、exit 0；缺 request 精确 `Error: Missing request on control_request` + exit 1；`requestId` 被当作 `request_id` 正确解析。
- 验证：`cargo nextest run -p kiana-headless-protocol -E 'test(/control_protocol_tolerance/)'` 与 `cargo nextest run -p kiana-coding-agent -E 'test(/stream_input_invalid_lines/)'`。
- 通过标准：7 类行为精确；无 panic/死锁。

**WP13-AC35 MCP 权限工具 allow/deny 与隐藏**
- Given：WP17 的 node MCP fixture 提供 `mcp__perm__decide` 工具；MockProvider 捕获模型工具列表；写一个会 Ask 的 `Write` 调用。
- When：`--permission-prompt-tool mcp__perm__decide --mcp-config ... --output-format json`。
- Then：模型工具列表不含 `mcp__perm__decide`；工具被调用一次；allow 时写文件、deny 时不写；result 对应 success/denial。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/permission_mcp_allow_deny_hidden/)'`（node 缺失时 skip 并打印原因）。
- 通过标准：隐藏断言、调用次数、文件存在性、result 全部精确。

**WP13-AC36 MCP 权限工具错误**
- Given：不存在的 MCP 工具名、内建工具名 `Bash`、返回非文本块的 fixture、返回非法 JSON 的 fixture。
- When：启动并触发 Ask。
- Then：前两者 stderr 精确 `Error: MCP tool {name} (passed via --permission-prompt-tool) not found. Available MCP tools: none` / `Error: tool Bash (passed via --permission-prompt-tool) must be an MCP tool` 且 exit 1；非文本 -> 精确 invalid result 文案；非法 JSON -> `Tool permission request failed: {error}`；工具不执行。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/permission_mcp_tool_errors/)'`。
- 通过标准：4 类文案/退出码精确；目标文件不存在。

#### E. stream-json 输入

**WP13-AC37 两条 user 消息**
- Given：stdio 写入两条 `{"type":"user","message":{"role":"user","content":[{"type":"text","text":"one"}]}}`；MockProvider 固定回复。
- When：`--input-format stream-json --output-format stream-json`，stdin 关闭。
- Then：处理两条，各自产出一行 result；`num_turns` 各为 1；session 消息顺序 one -> reply -> two -> reply；exit 0。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/stream_input_two_turns/)'`（新文件 `tests/headless_stream_input.rs`）。
- 通过标准：result 行数 2；请求文本顺序正确；exit 0。

**WP13-AC38 排队顺序**
- Given：一次性写入三条 user 消息，不等待。
- When：同上。
- Then：按 FIFO 顺序处理，不交错；三条 result 顺序对应；模型请求数 3；session 消息顺序正确。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/stream_input_ordering/)'`。
- 通过标准：请求/结果顺序与输入一致；无 `StreamingBehaviorRequired` 错误。

**WP13-AC39 interrupt/end_session/EOF**
- Given：三种场景：运行中 interrupt、运行中 end_session、空闲 EOF、运行中 EOF。
- When：分别注入。
- Then：interrupt -> 当前 result `error_during_execution`/aborted，回 success，继续；end_session -> 当前 result + success response + 退出；空闲 EOF -> exit 0 无 result；运行中 EOF -> 当前 turn 收尾并写 result 后退出；EOF 时 pending 权限按 abort 拒绝。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/stream_input_interrupt_end_eof/)'`。
- 通过标准：4 个场景的 result 数/response/退出码/denial reason 全部精确。

**WP13-AC40 输入行校验错误**
- Given：坏 JSON 行、`role=assistant`、缺 `request`、图片 content。
- When：逐条注入。
- Then：坏 JSON -> `Error parsing streaming input line: {line}: {error}`；role -> `Error: Expected message role 'user', got 'assistant'`；缺 request -> `Error: Missing request on control_request`；图片 -> `Error: stream-json input only supports text content.`；均 exit 1。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/stream_input_invalid_lines/)'` 与 `cargo nextest run -p kiana-headless-protocol -E 'test(/stream_input_parse/)'`。
- 通过标准：4 类文案/退出码精确；已输出的 result 保留。

**WP13-AC41 stream 输入不混用 piped stdin/位置参数**
- Given：stdin 先写一条 stream user 消息，再写纯文本；命令行同时给位置 prompt。
- When：`--input-format stream-json`。
- Then：位置 prompt 直接报 0.1 文案 exit 1；去掉位置 prompt 后，纯文本行被当 JSON 解析失败（或忽略？按 0.7 只读 JSONL，纯文本 -> 解析错误）并 exit 1；`read_piped_stdin` 未把纯文本拼进 prompt。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/stream_input_excludes_piped_stdin/)'`。
- 通过标准：位置参数报错精确；无 `read_piped_stdin` 产生的初始消息；模型请求数符合预期。

#### F. `-o/--output-last-message`

**WP13-AC42 成功写入**
- Given：目标文件已有旧内容；MockProvider 正常回答 `final answer`。
- When：`-o /tmp/.../out.txt --output-format text`。
- Then：文件内容精确 `final answer`，无尾随换行；旧内容被截断；权限位保持；exit 0。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/last_message_success/)'`（新文件 `tests/headless_last_message.rs`）。
- 通过标准：`fs::read` 字节等于 `b"final answer"`；无 `\n`。

**WP13-AC43 失败/空内容**
- Given：目标文件已有 `old`；两种场景：provider error、assistant 只有 tool_use 无文本。
- When：`-o` 运行。
- Then：失败轮文件仍为 `old`；空内容轮文件被截断为 0，stderr 精确 `Warning: no last agent message; wrote empty content to {path}`；退出码按 result（失败 1，空成功 0）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/last_message_failure_empty/)'`。
- 通过标准：失败后内容不变；空内容 warning 精确；文件存在且长度 0。

**WP13-AC44 路径安全**
- Given：symlink、hardlink、目录、FIFO、写前替换路径。
- When：`-o` 启动/写入。
- Then：symlink/hardlink/目录/FIFO 都在启动期 exit 1，stderr 含 `Error: Failed to open --output-last-message file {path}:` 及 `symbolic link`/`multiple hard links`/`must be a regular file`；替换路径在写入时 exit 1 且含 `output path was replaced`；原目标不被写入。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/last_message_path_safety/)'`（Unix only）。
- 通过标准：5 类路径全部拒绝；链接目标内容不变；无 panic。

#### G. SDK

**WP13-AC45 SDK 轻量依赖与文档**
- Given：`crates/kiana-sdk/Cargo.toml`、`src/lib.rs`。
- When：`cargo tree -p kiana-sdk -e normal`；`cargo test --doc -p kiana-sdk`；`cargo doc -p kiana-sdk --no-deps`。
- Then：依赖树不含 `kiana-coding-agent`、`kiana-session`、`kiana-ai`、`kiana-tools`；lib.rs 有可编译的 `no_run` 示例；rustdoc 无 broken link/警告。
- 验证：`cargo tree -p kiana-sdk -e normal | grep -E 'kiana-(coding-agent|session|ai|tools)'` 必须无输出；`cargo test --doc -p kiana-sdk`。
- 通过标准：grep 退出非零（无匹配）；doctest 通过；doc 无警告。

**WP13-AC46 SDK 基本查询/事件/错误**
- Given：`tests/fixtures/fake-kiana.sh`（Unix）模拟 CLI：读 stdin、回 header/assistant/result；另一模式回非零退出 + stderr。
- When：`KianaClient::connect` + `query("hi")` + `next_event` 到 result。
- Then：spawn 参数包含 `--print --input-format stream-json --output-format stream-json`；事件顺序正确；`result.result` 正确；非零退出映射 `SdkError::Exit { code, stderr }`；可执行文件不存在 -> `SdkError::Spawn`。
- 验证：`cargo nextest run -p kiana-sdk -E 'test(/sdk_query_events_errors/)'`（新文件 `tests/client.rs`）。
- 通过标准：参数/事件/错误三类断言精确；无子进程泄漏。

**WP13-AC47 SDK 结构化输出与多轮**
- Given：fake CLI 支持两次查询；Options 带 `json_schema`。
- When：连续两次 `query`，第二次带不同 prompt。
- Then：spawn 参数含 `--json-schema` 的紧凑 JSON；两条 result 分别返回；`structured_output` 被正确反序列化；第二次查询不受第一次 result 影响。
- 验证：`cargo nextest run -p kiana-sdk -E 'test(/sdk_structured_multi_turn/)'`。
- 通过标准：两次 result 独立且字段正确；schema 参数精确。

**WP13-AC48 SDK 权限回调**
- Given：fake CLI 在收到 user 消息后发 `control_request can_use_tool`。
- When：handler 返回 Allow（带 updatedInput）、Deny（interrupt）、handler 返回 Err。
- Then：SDK 写出正确 `control_response`（成功/错误）；Allow 的 updatedInput 原样透传；Deny 的 message/interrupt 透传；handler 错误 -> `control_response error`；`requestId` alias 兼容。
- 验证：`cargo nextest run -p kiana-sdk -E 'test(/sdk_permission_callback/)'`。
- 通过标准：三种 response 的行字节精确；fake CLI 记录到的 request_id 匹配。

**WP13-AC49 SDK 中断/关闭/回收**
- Given：fake CLI 在收到 interrupt 后回 success 并继续；close 后退出；另造一个不响应 close 的 fake。
- When：`interrupt()`、`close()`、Drop。
- Then：interrupt 写 `control_request interrupt`；close 写 `end_session` 并等待；超时 terminate，再超时 kill；`child.wait()` 被调用；不留下进程；Drop 兜底 kill。
- 验证：`cargo nextest run -p kiana-sdk -E 'test(/sdk_interrupt_close/)'`。
- 通过标准：三种路径都在超时内完成；`ps` 中无 fake 进程；返回码/错误符合定义。

#### H. 收口

**WP13-AC50 文档与全量门禁**
- Given：所有切片完成。
- When：执行 DoD 命令。
- Then：文档/help/crate 数全部更新；受影响 crate 测试零失败；clippy/fmt 干净；无 `serde_json::to_string/to_value` 写入协议路径；无对 `reference_project` 的修改。
- 验证：见 DoD。
- 通过标准：DoD 每一条都通过。

**WP13-AC51 kill -9 崩溃恢复**
- Given：MockProvider 延迟响应（≥5s）的进行中 turn；session 目录已有至少一条完整写入的记录；`-o old.txt` 已有 `old`。另造一个被 `kill -9` 的 `kiana-sdk` 子进程。
- When：运行中 `kill -9` CLI；随后 `--resume` 同一 session；SDK 侧 `child.kill()` 后 `wait()`。
- Then：崩溃前不写 result 行；session 文件最多只允许最后一行不完整，`--resume` 不 panic、丢弃不完整尾行、保留此前全部消息并可继续一轮；`-o` 内容仍为 `old`（失败轮不写）；SDK 观察到非零/信号退出并回收子进程，无僵尸、无挂起。
- 验证：`cargo nextest run -p kiana-session -E 'test(/truncated_session_tail/)'` + `cargo nextest run -p kiana-coding-agent -E 'test(/kill9_session_recovery/)'`（Unix only）+ `cargo nextest run -p kiana-sdk -E 'test(/sdk_child_killed/)'`。
- 通过标准：resume 后消息数等于崩溃前完整记录数；不完整尾行被忽略且不产生错误事件；`old.txt` 字节不变；子进程已被 `wait` 回收（`ps` 无残留）。

**WP13-AC52 headless 无 UI 拒绝路径**
- Given：MockProvider 触发一次 `Write`；无 `--permission-prompt-tool`、无 `--yes`、stdin 关闭、无 TTY；`--output-format json`。
- When：运行到 Ask。
- Then：不发起任何交互等待（10s 内结束）；工具不执行、目标文件不存在；`permission_denials` 恰 1 条，`tool_name=Write`、`target=""`、`reason` 以精确后缀 ` No interactive UI is available to approve this action.` 结尾；退出码按 0.4 由最后 result 决定。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(/headless_no_ui_denial/)'`。
- 通过标准：文件不存在；denial 条数/字段/后缀精确；无 panic/超时。

**WP13-AC53 会话格式无版本变更（回滚安全）**
- Given：改造前生成的 legacy session fixture（`crates/kiana-session/tests/fixtures/sessions/legacy_v1.json`）；新二进制跑一轮带 `--json-schema` 的会话。
- When：用当前代码加载 legacy fixture 并继续一轮；检查新 session 文件的格式版本与字段。
- Then：session 格式版本常量与 base commit 相同（无新迁移版本）；session 文件不含 schema/StructuredOutput 状态字段；legacy fixture 加载成功、消息完整、可继续；新文件只含旧二进制已知字段。
- 验证：`cargo nextest run -p kiana-session -E 'test(/session_format_rollback/)'`。
- 通过标准：版本常量等于 base 值；两种文件都可加载；diff 中没有新增 migration 分支。

### 2. DoD（WP13 完成定义）

1. WP13-AC01 至 WP13-AC53 全部通过；除 AC35/AC36 这类显式标注 node/MCP 平台前置的用例外，测试输出无 failed/skipped；`#[ignore]` 只允许 AC18 的真实信号用例（以 `--run-ignored` 单独跑）；node 缺失导致的 skip 必须在 PR 说明。
2. 指定 crate 零失败：
   `cargo nextest run -p kiana-headless-protocol -p kiana-sdk -p kiana-session -p kiana-rpc-print -p kiana-coding-agent`
3. `cargo clippy -p kiana-headless-protocol -p kiana-sdk -p kiana-session -p kiana-rpc-print -p kiana-coding-agent --all-targets -- -D warnings` 无新增 warning。
4. `cargo fmt --check -p kiana-headless-protocol -p kiana-sdk -p kiana-session -p kiana-rpc-print -p kiana-coding-agent` 通过（只允许 `--check`，禁止格式化改文件）。
5. `cargo test --doc -p kiana-sdk` 通过；`cargo doc -p kiana-sdk --no-deps` 无警告。
6. 协议路径检查：`crates/kiana-headless-protocol/src`、`crates/kiana-sdk/src`、`crates/kiana-rpc-print/src/print_mode.rs`、`last_message.rs`、`stdio_control.rs`、`headless_stream.rs` 中 grep 不到 `serde_json::to_string`、`serde_json::to_value`、`serde_json::to_vec`（测试除外）。
7. help 黄金：`crates/kiana-coding-agent/tests/golden/help.txt`、`help_with_extensions.txt` 更新并与二进制逐字节一致。
8. 文档：
   - `docs/guide/headless.md`：输出模式、result schema + 样例、exit 码、stream 输入、权限回调、结构化输出、`-o`、预算。
   - `docs/guide/cli.md`：11 个 flag 的说明/默认/优先级。
   - `ARCHITECTURE.md`：§1 crate 数 32 -> 34；§5 加两个 crate 的模块树；§4.3 注明 result 也走 kiana-json；附录 A 不新增外部依赖（libc/tokio 已在 workspace）。
   - `CLAUDE.md`：`32 个 crate` -> `34 个 crate`。
   - 新增 `docs/implementation/kiana-v1/ADR-017-HEADLESS-CONTRACT.md`：记录 result 窄 schema、`--mode json` 退出码 breaking change、host-only/reserved 工具、SDK 子进程边界。
9. 兼容性：
   - 旧会话文件可加载（AC29），会话格式版本不变、可回滚（AC53）。
   - `--mode json` 旧事件前缀字节不变（AC11）。
   - text 模式 stdout/stderr 不变（AC17）。
   - kill -9 后会话可恢复、不写失败轮 `-o`（AC51）。
   - RPC 模式不受影响（`cargo nextest run -p kiana-rpc-print -E 'test(/rpc/)'`）。
10. 工作区只改允许范围：不修改 `reference_project`；不新增外部 crate 版本；不升级 pin。
11. 手工 e2e（记录在 PR，不纳入 CI）：
    - `printf '%s\n' '{"type":"user","message":{"role":"user","content":[{"type":"text","text":"用一句话回答"}]}}' | cargo run -q -p kiana-coding-agent -- --input-format stream-json --output-format json`
    - 同上加 `--json-schema '{"type":"object","properties":{"answer":{"type":"string"}},"required":["answer"]}'`
    - 同上加 `--permission-prompt-tool stdio`，手工回 allow。
    - `cargo run -q -p kiana-coding-agent -- --print --output-format text -o /tmp/last.txt "hi"`，检查无尾随换行。

## 任务切片

每个切片 ≤2 天，按顺序可执行；标注抄写来源、落点、AC、前置。S6/S9/S13 可在 S4 后并行。

### S1 协议 crate 与类型下沉（1.5 天）

- 目标：新建 `crates/kiana-headless-protocol`（`publish = false`），放 result/control/stream_input/permission/jsonl 五组类型；把 `JsonlLineReader` 从 `kiana-rpc-print` 下沉并在原处 re-export。
- 依赖边界：`kiana-headless-protocol` 只依赖 `kiana-json`/`serde`/`tokio`（按需），**不得**依赖 `kiana-ai`/`kiana-session`/`kiana-tools`/`kiana-coding-agent`；`StopReason` 等枚举在协议层用字符串/自有枚举定义，与 `kiana-ai` 的映射留在 `kiana-rpc-print`，否则 AC45 的 `cargo tree` 断言必挂。
- 抄：ClaudeCode `coreSchemas.ts:1399-1455`、`controlSchemas.ts:100-140,580-640`、`PermissionPromptToolResultSchema.ts:1-127`、`structuredIO.ts:330-465`；Kiana `jsonl.rs:84+`。
- 改：根 `Cargo.toml` members/workspace.dependencies；`crates/kiana-headless-protocol/**`；`crates/kiana-rpc-print/src/jsonl.rs`（re-export）；`ARCHITECTURE.md` 附录 A。
- AC：AC08（序列化基础）、AC34（类型）、AC40（解析类型）。
- 前置：无。验收：`cargo nextest run -p kiana-headless-protocol -p kiana-rpc-print`。

### S2 CLI flags、校验、help（1.5 天）

- 目标：`CliArgs` 加 `output_format/input_format/json_schema/permission_prompt_tool/output_last_message`；实现 0.1 文案与组合校验；help 与两个黄金文件更新。
- 抄：`main.tsx:982-994,1826-1905`、`print.ts:917-974`；codex `cli.rs:79,99-104`。
- 改：`crates/kiana-coding-agent/src/cli/args.rs`、`src/app.rs`（解析入口）、`tests/args.rs`、`tests/golden/help*.txt`。
- AC：AC01-06、AC19（help 部分）。
- 前置：S1（schema 类型可选，不阻塞）。验收：`cargo nextest run -p kiana-coding-agent -E 'test(/args|help/)'`。

### S3 应用模式映射与 stdin 跳过（1 天）

- 目标：effective output 优先级；`JsonResult` 接入 `PrintOutputMode`；`--input-format stream-json` 时跳过 `read_piped_stdin`；位置参数拒绝。
- 抄：`main.tsx:1826-1831`；Kiana `app.rs:1103,1126`。
- 改：`app.rs`、`crates/kiana-rpc-print/src/print_mode.rs`（枚举/分支占位）。
- AC：AC07、AC41（前半）。
- 前置：S2。验收：`cargo nextest run -p kiana-coding-agent -E 'test(/output_format_.*mode|stream_input_excludes/)'`。

### S4 result 聚合、输出与退出码（2 天）

- 目标：`InvocationBaseline` 快照；`PrintSession` 新增默认方法（`session_stats`/`budget_snapshot`/`last_assistant_text`/`last_stop_reason`/`permission_denials`/`structured_output`/`begin_invocation`）；result 组装；`Json` 追加、`JsonResult` 单行；exit 不变量；权限拒绝收集；text 分支不动。
- 抄：`QueryEngine.ts:618-640,848-1150`、`print.ts:917-974`、`coreSchemas.ts:1399-1455`。
- 改：`crates/kiana-rpc-print/src/print_mode.rs`、`json_event.rs`（如需要）、`crates/kiana-headless-protocol/src/result.rs`、`crates/kiana-session/src/agent_session/{types,core_model,accessors}.rs`（denial 记录/默认方法支撑）。
- AC：AC08-18。
- 前置：S1、S3。验收：`cargo nextest run -p kiana-rpc-print -p kiana-coding-agent -E 'test(/result_|mode_json_appends|print_mode|cli_smoke|stdout/)'`。
- 注意：S4 第一步先用未修改二进制录 `json_mode_prefix.jsonl`，再改代码；`try_panel_command`（`:716-735`）现只在 Text 生效，`JsonResult` 需要新分支，且 `Json` 模式不得执行 panel command。

### S5 预算/loopGuard 逐字段合并与文档（1.5 天）

- 目标：`BudgetOverrides`/`LoopGuardOverrides`（每字段 Option + 显式 enabled）；settings 默认 + CLI 覆盖逐字段合并；help/文档更新；`error_budget` 映射。
- 抄：无外部可抄；按 0.3/0.4 自写；预算类型见 `budget.rs:40-145`。
- 改：`crates/kiana-session/src/agent_session_services.rs:465-470`、`crates/kiana-session/src/sdk.rs`（options）、`crates/kiana-coding-agent/src/app.rs:1938-1961`、`crates/kiana-coding-agent/src/cli/args.rs:753-809`。
- AC：AC19-22（AC21 的 e2e 与 S4 联调）。
- 前置：S4（result 字段）。验收：`cargo nextest run -p kiana-session -E 'test(/budget_|loop_guard/)'` + `cargo nextest run -p kiana-coding-agent -E 'test(/budget_exhaustion/)'`。

### S6 StructuredOutput 工具与状态（2 天）

- 目标：会话级 schema 配置/状态；合成工具注册（保留名、宽松参数、schema 文本、`terminate`）；内部校验与错误文案；schema 启动校验（含本地 `$ref`）；不落盘。
- 抄：`SyntheticOutputTool.ts:1-180`；校验用 Kiana `validation.rs:3133-3156,590`。
- 改：`crates/kiana-session/src/agent_session/{types,session_init,tool_registry,builtin_tools,core_model}.rs`、新增 `structured_output.rs`、`crates/kiana-session/src/sdk.rs`、`crates/kiana-coding-agent/src/app.rs`。
- AC：AC23、AC24、AC28、AC29、AC53。
- 前置：S1、S4。验收：`cargo nextest run -p kiana-session -E 'test(/structured_/)'` + `cargo nextest run -p kiana-coding-agent -E 'test(/structured_output_(success|invalid_schema)/)'`。

### S7 结构化重试/提醒/终态（1.5 天）

- 目标：非法 attempt 计数与 5 次上限；未调用工具的 5 轮提醒；`error_max_structured_output_retries` 与精确 stderr；`structured_output` 提取。
- 抄：`QueryEngine.ts:1024-1045`、`hookHelpers.ts:70-83`、`SyntheticOutputTool.ts:149`。
- 改：`crates/kiana-rpc-print/src/print_mode.rs`（重试驱动）、`crates/kiana-session/src/agent_session/structured_output.rs`（attempt 状态）。
- AC：AC25、AC26、AC27。
- 前置：S6。验收：`cargo nextest run -p kiana-coding-agent -E 'test(/structured_output_(retry|max_retries|reminder)/)'`。

### S8 宿主工具执行与隐藏 seam（1 天）

- 目标：`AgentSession::execute_tool_for_host(name, args)`（flush refresh、查定义、`definition.execute(..., missing_tool_context())`）；`AgentSessionConfig.host_only_tool_names`；`is_allowed_tool` 对 host-only 返回 false；reserved 名绕过 allowed/excluded；`get_tool_definition` 仍能拿到 host-only 定义（供宿主）。
- 抄：无外部可抄；按 `tool_registry.rs:78-91`、`tool_loadout.rs:51-66`、`accessors.rs:247-254`、`kiana-tools/src/definition.rs:95-114` 自写。
- 改：`crates/kiana-session/src/agent_session/{types,tool_loadout,tool_registry,accessors}.rs`、`crates/kiana-session/src/agent_session/mod.rs`。
- AC：AC35（隐藏）、AC36（执行入口）。
- 前置：S6。验收：`cargo nextest run -p kiana-session -E 'test(/host_tool|host_only|reserved/)'`。

### S9 外部权限 handler 与 Ask 集成（2 天）

- 目标：`ExternalPermissionHandler` 存储在 Core；Ask 分支顺序 external > auto_approve > no-UI；handler future vs `Agent::signal()` select；allow 写回 `ToolArguments`；deny+interrupt 调 `request_abort`；错误文案；denial 记录。
- 抄：`structuredIO.ts:540-655`、`print.ts:4140-4266`、`PermissionPromptToolResultSchema.ts:1-127`。
- 改：`crates/kiana-session/src/agent_session/{core_model,tool_policy,types,run}.rs`、`crates/kiana-session/src/sdk.rs`、`crates/kiana-headless-protocol/src/permission.rs`。
- AC：AC30-33（不含 stdio 传输）、AC13（denial）、AC52（无 UI 拒绝）。
- 前置：S4、S8。验收：`cargo nextest run -p kiana-session -E 'test(/permission_prompt|external_permission/)'`。

### S10 stdio 控制桥（1.5 天）

- 目标：`StdioControl`：pending map、写 `control_request`、读 `control_response`、abort 发 `control_cancel_request`、`requestId` alias、孤儿/重复忽略、超时无（靠 abort）。
- 抄：`structuredIO.ts:330-535,540-655`、`controlSchemas.ts`。
- 改：`crates/kiana-rpc-print/src/stdio_control.rs`（新）、`crates/kiana-coding-agent/src/app.rs`（构造 handler）。
- AC：AC30-34（stdio 部分）。
- 前置：S9。验收：`cargo nextest run -p kiana-coding-agent -E 'test(/permission_stdio|control_protocol)/'`。

### S11 stream-json 输入驱动（2 天）

- 目标：复用 `JsonlLineReader` 的 reader task + 顺序队列；中断/结束/EOF；跳过 piped stdin；每条 result；输入校验文案。
- 抄：`structuredIO.ts:330-465`、Kiana `rpc_mode.rs:1078-1124`。
- 改：新增 `crates/kiana-rpc-print/src/headless_stream.rs`；`crates/kiana-coding-agent/src/app.rs`（入口分支）；`crates/kiana-rpc-print/src/lib.rs`。
- AC：AC37-41、AC51（kill -9 尾行恢复；session 侧 `truncated_session_tail` 与 S4/S6 共用）。
- 前置：S3、S4、S10。验收：`cargo nextest run -p kiana-coding-agent -E 'test(/stream_input_)/'`。

### S12 MCP 权限工具（1 天）

- 目标：惰性解析 MCP 工具；用 `execute_tool_for_host` 调用；解析文本结果到 allow/deny；隐藏工具；缺工具/非 MCP/非法结果文案。
- 抄：`print.ts:4267-4330`、`PermissionPromptToolResultSchema.ts`、`kiana-mcp/tests/fixtures/stdio-server.mjs` 的 node fixture 模式。
- 改：`crates/kiana-rpc-print/src/mcp_permission.rs`（新）、`crates/kiana-coding-agent/tests/fixtures/mcp-permission-server.mjs`、`crates/kiana-coding-agent/src/app.rs`。
- AC：AC35、AC36。
- 前置：S8、S10。验收：`cargo nextest run -p kiana-coding-agent -E 'test(/permission_mcp)/'`（node 必需）。

### S13 `-o` 绑定写入（1.5 天）

- 目标：`LastMessageWriter::open/write`；O_NOFOLLOW、hardlink/非普通文件拒绝；成功轮才写；无尾随换行；空内容警告；路径替换校验；错误文案。
- 抄：codex `no_follow/mod.rs:24-90`、`unix.rs`（规则）、`event_processor.rs:37-50`、`event_processor_with_jsonl_output.rs:643-650`。
- 改：`crates/kiana-rpc-print/src/last_message.rs`（新）、`crates/kiana-rpc-print/src/print_mode.rs`、`crates/kiana-coding-agent/src/app.rs`。
- AC：AC42-44。
- 前置：S4。验收：`cargo nextest run -p kiana-coding-agent -E 'test(/last_message)/'`。

### S14 SDK 核心（2 天）

- 目标：新 crate `kiana-sdk`；spawn 固定参数；NDJSON 写/读；事件映射；`Query::result`；错误映射；docs 示例。
- 抄：qwen `ProcessTransport.ts:13-150,332-339`、`Query.ts:120-130,1000-1015`；Rust/tokio 骨架优先参照 goose `claude_code.rs:256-345,419-433,965-1002`（写协议行改走 kiana-json）。
- 改：`crates/kiana-sdk/**`、根 `Cargo.toml`、`ARCHITECTURE.md`。
- AC：AC45-47。
- 前置：S1、S11（协议行为稳定）。验收：`cargo nextest run -p kiana-sdk` + `cargo test --doc -p kiana-sdk`。

### S15 SDK 权限/中断/关闭（1.5 天）

- 目标：`PermissionHandler` 桥；control_request -> handler -> control_response；interrupt；close/terminate/kill/wait；Drop 兜底。
- 抄：qwen `Query.ts:501-521,534-600`、`ProcessTransport.ts:332-339`；Claude `structuredIO.ts:470-535`。
- 改：`crates/kiana-sdk/src/{query,permission,process}.rs`。
- AC：AC48、AC49。
- 前置：S14。验收：`cargo nextest run -p kiana-sdk -E 'test(/sdk_permission|sdk_interrupt)/'`。

### S16 文档、e2e、DoD 收口（1.5 天）

- 目标：更新 4 份文档 + ADR；跑全量门禁；补手工 e2e；修 clippy/fmt；确认 crate 数/help 黄金。
- 抄：无（按 DoD 自检）。
- 改：`docs/guide/headless.md`、`docs/guide/cli.md`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/kiana-v1/ADR-017-HEADLESS-CONTRACT.md`。
- AC：AC50-53 + 全量回归。
- 前置：S1-S15。验收：DoD 全部命令。

## 依赖与开放问题

### 依赖（按 WP 编号）

- **WP01 配置单一真相源**：settings 的 `budget`/`loopGuard` 解析与优先级必须与 WP13 的合并实现共用一份 effective config；否则 AC20/AC22 会两套逻辑。
- **WP02 CLI/profiles**：新 flag 要进入 profile/env 归一化；`--output-format` 与 profile 的默认模型/权限设置不能互相覆盖。
- **WP04 权限规则**：Ask 的判定边界、`updatedPermissions` 的最终落点、规则拒绝与外部 handler 的优先级；WP13 只做“Ask 时外包”，不重做规则引擎。
- **WP06 hooks**：PreToolUse/extension hook 先于 permission 且可改写 args（`tool_policy.rs:7-52`）；AC31 的 updatedInput 是 hook 之后的最终参数，WP13 不改变 hook 顺序。
- **WP17 MCP**：MCP 工具的注册、调用、`mcp__server__tool` 命名、node fixture 与配置 flag；AC35/AC36 依赖其稳定接口。
- **WP20 集成**：真实二进制 e2e harness、MockProvider、stdout 洁净度、CI 门禁；AC09/AC16/AC30-AC44 都在其框架内跑。
- **WP21 控制面协议**：control_request/control_response/control_cancel_request 的形状与 `requestId` 兼容；WP13 产出 `kiana-headless-protocol` 作为共享类型源，WP21 不应再定义一份。
- 反向依赖（供编排参考）：WP22/WP23 桌面端、WP24 Work 产品化、未来的 TS/Python SDK 都会消费 `kiana-sdk`/`kiana-headless-protocol`；WP14 的 session 恢复需兼容 AC29。

### 开放问题（需要用户/架构决策）

1. **发布策略**：根 `Cargo.toml` 是 `publish = false`，`kiana-sdk`/`kiana-headless-protocol` 是否要 `publish = true`、独立 semver、crates.io 发布？本计划默认 `publish = false`，先内部使用；发布需要改根配置和版本策略（不阻塞 AC）。
2. **result schema 宽窄**：审计 :179 是窄 schema（本计划采用）；Claude 还有 `duration_ms/duration_api_ms/modelUsage/fast_mode_state/uuid/errors`。是否要兼容 Claude 的超集？若需要，应作为可选字段追加在 `structured_output` 之后，保持现有键序不变。
3. **`--mode json` 退出码 breaking change**：现状恒 0（`headless.md:97` 已文档化），WP13 改为 error 时 1。是否接受？若担心破坏现有脚本，可加 `--legacy-exit-codes`（本计划不做，默认改）。
4. **`--json-schema` 输入形式**：本计划同时接受内联 JSON 与文件（`@path`/路径）；若只想保留一种，需要在 AC04 删对应分支。
5. **结构化重试上限**：固定 5 次；是否要环境变量/flag 覆盖（如 `KIANA_STRUCTURED_OUTPUT_RETRIES`）？本计划固定 5，便于字节级测试。
6. **`updatedPermissions`**：本计划解析后忽略，权限持久化归 WP04；若 SDK 宿主依赖它立即生效，需要提前与 WP04 合并。
7. **`permission_denials` 字段**：本计划 `{tool_name,reason,target}`（Kiana 事件无 tool_use_id）；Claude 是 `{tool_name,tool_use_id,tool_input}`。是否需要补 tool_use_id？需要先让权限事件携带 tool_use_id（跨 WP13/WP04）。
8. **stream-json 图片**：本计划明确非目标并报错；若 SDK 需要发图，需要扩展 content 解析与 provider 适配（另开 WP）。
9. **`-o` 空内容行为**：本计划按 codex：空内容也截断并警告；若希望“无内容不创建文件”，需要改 AC43。
10. **MCP e2e 的 node 前置**：AC35/AC36 需要 node；CI 是否保证？若不保证，测试标记 skip 并在 PR 记录，不能算“通过”。
11. **`--include-partial-messages`**：审计建议项，本计划明确不做；若 SDK 需要 token 级流，另开 WP。
12. **SDK 传输边界**：本计划只做子进程 + NDJSON；不做 in-process 嵌入（会破坏 LocalSet/`!Send` 约束）。若桌面端希望嵌入，需要单独设计。
13. **`kiana-sdk` 与 `sdk_exports.rs` 的关系**：本计划保留 `sdk_exports.rs` 作为 `kiana-coding-agent` 的内部 facade，不迁移 `kiana-evals`；是否要让 `kiana-evals` 切到新 SDK 需要另评估（会引入子进程开销）。
14. **`--output-format` 短别名**：`-o` 已被 last message 占用；本计划不给 output-format 短别名，避免歧义。

### 建议执行顺序

S1 -> S2 -> S3 -> S4 -> {S5, S6} -> S7 -> S8 -> S9 -> S10 -> S11 -> {S12, S13} -> S14 -> S15 -> S16。S4 是分水岭：S4 完成后所有 result/exit 契约冻结，后续切片只填能力，不再改键序与不变量。
