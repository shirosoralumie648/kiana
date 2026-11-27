# WP21 控制面协议：kiana-host sidecar、stdio JSONL 协议 v1、daemon 可写路由、本地 Web 安全、协议 schema 进 CI

> 执行者：codex（gpt-6.2-sol）。除特别注明外，路径均相对 `/home/ctyun/code/kiana`。
> 本 WP 只做「控制面」这一条竖线：协议、host 二进制、daemon 的写入口与本地 Web 鉴权、协议契约进 CI。
> 桌面 UI 本身归 WP22/WP23；work 写操作归 WP23/WP24；本 WP 只提供它们要调的方法与事件。
> 所有进入协议流的 JSON 必须走 `kiana-json`（`stringify` / `format_js_number` / `sort_js_keys`）；协议层的每一行都要能逐字节快照。
> 不改 `EventFeed` 已落盘的字节格式（daemon-events 的既有 JSONL 必须继续可读）；新 host 事件流用独立目录与新帧类型。

## 目标与范围（含明确不做的内容）

### 目标（可验收的终态）

1. **协议 v1 信封**：stdio JSONL，一行一个 JSON 对象（UTF-8、`\n` 结尾、无 BOM）。三类帧：请求 `{"v":1,"id","method","params"}`、响应 `{"v":1,"id","result"}` / `{"v":1,"id","error":{code,message,retryable,data?}}`、事件 `{"v":1,"seq","type","payload"}`。服务端发起的交互请求 `{"v":1,"id":"srv-<n>","method":"permission_card"|"ui.request","params"}`。**不是 JSON-RPC 2.0**（不带 `jsonrpc` 字段），与 codex 的口径一致。
2. **`hello` 握手**：必须是 stdio 连接的第一条请求；协商 `protocol:{min,max}`，回带 `server/agentDir/cwd/features/limits`。版本不兼容时明确报错并退出。
3. **方法面**：
   - `sessions.list|get|messages|subscribe|unsubscribe`（读）、`sessions.open|new|prompt|interrupt`（写）；
   - `work.list|get`（只读，v1 不做写）；
   - `config.get|list|set|reload`，以及热加载后的 `config.changed` 事件；
   - `auth.status`（只读；登录流程归 WP18）；
   - `respond_ui`：客户端回答所有服务端交互请求（审批卡与扩展 UI 共用一条通道）；
   - `hello` / `shutdown`。
4. **审批卡 `permission_card`**：`HostUiContext` 覆写 `ExtensionUiContext::permission_card`，把 `PermissionCardRequest` 投影成结构化卡片（含 `approvalId/toolCallId/alwaysScopes/dangerous/expiresAtMs`），用户选择经 `respond_ui` 回到 `PermissionCardChoice`，再走既有的 `permission_card_choice_to_decision`。600s TTL、first-wins、过期/重复/晚到一律 fail-closed。
5. **seq 与重放**：非 `server.connected` / `server.heartbeat` 的每条事件带单调递增 `seq`，落 append-only JSONL（`<agent_dir>/host-events/<session_id>.jsonl`）；`sessions.subscribe{since}` 先补放再转直播；`since` 早于最老保留 seq 时返回 `E_SEQ_GAP` 并带 `oldestSeq`；进程被 `SIGKILL` 后重启，`seq` 从日志尾部继续，尾部半行被跳过。
6. **daemon 可写路由**：`POST /rpc` 接受**同一个信封**，默认只读方法白名单；写方法（`sessions.prompt|interrupt|open|new`、`config.set|reload`、`respond_ui`、`shutdown`）需 `--serve-allow-writes`，否则 HTTP 403 + `E_WRITES_DISABLED`。既有 GET 路由（`/healthz`、`/events`、`/events/latest`）**字节不变**。
7. **本地 Web 安全**：一次性配对码（16 字节 base64url、5 分钟、单次）→ `set-cookie` 会话票据（`<expires>.<HMAC>`、30 天、HttpOnly、SameSite=Lax、cookie 名带端口）；cookie 只在 `Origin == Host` 时被接受；WebSocket 升级带跨源 `Origin` 一律拒绝；**拒绝通配/非回环绑定**，除非同时显式给 `--serve-allow-remote` 且配置了 token。
8. **协议 schema 进 CI**：手写方法表生成 `protocol/manifest.json` 与 `protocol/protocol.d.ts`（不引入 schemars），逐字节快照 + 每个方法一对 fixture；CI 新增「schema 与提交文件一致」步骤（`git diff --exit-code -- protocol/`）。
9. **`kiana-host` 二进制**：与 `kiana-rpc` 同构的入口（current-thread tokio + `LocalSet` + `ExtensionHost`），强制 `--mode host`；stdout 只允许出现协议行，日志全部走 stderr。
10. **向后兼容**：33 条既有 RPC 命令、`extension_ui_response`、旧版本已落盘的会话文件与 `daemon-events` 日志都继续可用。

### 明确不做

- **不做桌面 GUI**：工作区选择、侧栏、聊天渲染、审批卡片渲染全部归 WP22；本 WP 只交付协议与可被 WP22 消费的 `protocol.d.ts`。
- **不做远程主机 / TLS / 多用户**：v1 只服务本机进程（stdio 或 loopback HTTP）。非回环绑定需要显式开关，但本 WP 不提供 TLS，也不做账号体系。
- **不做 JSON-RPC 2.0，也不做 ACP**：不引入 `jsonrpc` 字段、不做 ACP 的方法名（goose 只作 Rust 服务端结构参考）。
- **不做 work 写方法**：`work.create|submit|verify|accept|reject|close|fork|recover` 归 WP23/WP24；v1 只有 `work.list` / `work.get`。
- **不做扩展富 UI / 插件自定义协议**：`ui.request` 只承载现有的 9 个扩展 UI 方法（select/confirm/input/editor/notify/setStatus/setWidget/setTitle/set_editor_text）。
- **不做多活跃会话并发**：一个 host 进程只有一个活跃会话，`sessions.open` 走 `AgentSessionRuntime::switch_session` 替换。跨 cwd 的 `E_CWD_MISMATCH` 是 **host 层自选策略**，不是 runtime 行为（`switch_session` 本身支持跨 cwd，见现状 §`agent_session_runtime.rs:606`）；桌面按工作区各起一个 sidecar。
- **不改 `EventFeed` 的落盘字节**：现有 `daemon-events/*.jsonl` 的 `{seq,channel,type,data}` 帧不动；host 事件流是新的目录与新帧，daemon 仍读旧帧。
- **不做协议 v2**：桌面 v1 的多窗口/多客户端增强归 WP23；本 WP 冻结 `v=1`。
- **不新增第三方依赖**：不加 `schemars` / `axum` / `tower` / `jsonwebtoken`；`base64`、`sha2`、`hmac`、`getrandom`、`rand`、`hyper`、`tokio-tungstenite` 已在 workspace 依赖里（`Cargo.toml:103-113` 等）。

## 现状（证据）

### RPC 协议面

- `crates/kiana-rpc-print/src/rpc_types.rs:84`：`pub enum RpcCommandType`（33 个变体）；`:159` `pub const ALL: [RpcCommandType; 33]`。文档明确：新增命令要同步改 `ALL`/`as_str`/`RpcCommand`，否则 `command_types_cover_33_literals` 失败。
- `crates/kiana-rpc-print/src/rpc_types.rs:533`：`RpcResponse` 只有 `id, type:"response", command, success, data, error: Option<String>`。**没有 `v`、没有错误码、没有 `retryable`、没有 `result` 键**——错误只有一段自由文本，客户端无法按类型分支。
- `crates/kiana-rpc-print/src/rpc_types.rs:776`：`RpcExtensionUIRequestType`（9 个方法）；`:807` `RpcExtensionUIRequest`，键序固定，`timeout: f64` 以保留 JS 数字形态。
- `crates/kiana-rpc-print/src/rpc_mode.rs:1207`：`pub async fn handle_input_line`（`js_parse::parse`；解析失败回 `command:"parse"`；`null` 行什么都不做）；`:1268`：`handle_command`，33 条命令是字符串 if-chain 分发；`:1392-1512` 是 6 条 `work.*` 命令（`work.approvals|approve|deny|verify|accept|reject`）。
- `crates/kiana-rpc-print/src/rpc_mode.rs:2224`：`RpcUiContext { io: Arc<dyn RawStdout>, pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>> }`；`:2244` `dialog()` 在 response / timeout / signal 三者最先到达者上解析。`:2427` `impl ExtensionUiContext for RpcUiContext` **没有覆写 `permission_card`**，因此审批退化成 `select()` 文案（`crates/kiana-ext-api/src/ui.rs:565-640` 的默认实现）。
- 证据：`crates/kiana-coding-agent/tests/product_e2e.rs:1057` `e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect`，注释在 `:1075` 写「approval must surface as a permission select」——这正是缺结构化审批卡的现状。
- `crates/kiana-rpc-print/src/rpc_mode.rs:2879`：`value_line_on_large_stack`，64 MiB 栈线程上构造 + `reorder_wire_keys` + `serialize_json_line`。v1 的深嵌套响应必须复用这套做法，不能在主线程直接 `serde_json::to_value`。

### 事件流与 seq

- `crates/kiana-rpc-print/src/event_feed.rs:44-54`：`DEFAULT_QUEUE_CAPACITY=4096`、`DEFAULT_DURABLE_CAPACITY=4096`、`MAX_AHEAD=1024`、`HEARTBEAT_INTERVAL_SECS=15`、`CONNECTED_EVENT="server.connected"`、`HEARTBEAT_EVENT="server.heartbeat"`。
- `crates/kiana-rpc-print/src/event_feed.rs`：`EventFeed::with_log(path)` 重启时从 JSONL 恢复 durable 队列与 `next_seq`，跳过损坏/半行；`publish()` 构造 `WireEvent {seq, channel, type, data}` 并用 `kiana_json::js_object::stringify` 编码；`subscribe(since)` 先推 `server.connected`（不消耗 seq）再补放；`latest_page()` 返回 `{events, since, has_more}`。
- `crates/kiana-coding-agent/src/app.rs:2751`：`run_daemon_mode`；`:2767` 的订阅闭包用 `serde_json::to_value(event)` 再 `feed.publish(...)`——**绕过了 `json_event::to_wire_value` 的键序重排**，与硬约束 #3 不符，是 v1 必须一并修掉的地方（`json_event.rs:244` 的 `to_wire_value<T: Serialize>` 可直接接 `&AgentSessionEvent`）。修掉后**新写入**的 `daemon-events` 行的 `data` 键序会变化（旧行不重写、仍按 JSON 可读，消费方不依赖键序）；AC17 的 golden 必须用 `publish_json` 直接发布固定事件生成，**不经过这条订阅闭包**，以免把这次修正误判成 GET 路由回归。

### daemon

- `crates/kiana-rpc-print/src/daemon.rs:25`：模块文档写「daemon 没有内建鉴权」——**已过期**；实际 `DaemonConfig`（`:51`）有 `auth_token: Option<String>`（`:66`），`handle()`（`:146`）先对非 GET 一律 405，再对 `/healthz` 之外做鉴权，路由只有 `/healthz`、`/events/latest`、`/events`。
- `crates/kiana-rpc-print/src/daemon.rs:186`：`authorized()` 接受 `Authorization: Bearer` 或 `?token=`，比较走 `constant_time_eq`（`:341`）。
- `crates/kiana-rpc-print/src/daemon.rs:418`：`serve_daemon`；`:439` `channel_for_event_type`；`:449` `publish_json`。测试在 `:459+`：`health_and_latest_page_are_served_over_real_http`、`auth_token_is_required_and_accepts_header_or_query`、`sse_replays_durable_events_and_emits_connected`、`websocket_handshake_and_since_replay_work`。
- `crates/kiana-coding-agent/src/app.rs:2781-2800`：`--serve-token` 为空则 `generate_daemon_token()`（32 字节 hex，`/dev/urandom` 失败时退回时间+pid+计数器；函数本体在 `:2836`）；`--serve-addr` 解析失败打印 `Error: invalid --serve-addr ...` 并返回 1；**默认 `127.0.0.1:0`，但 `--serve-addr 0.0.0.0:1234` 没有任何拒绝逻辑**。

### 审批 UI 与扩展 UI

- `crates/kiana-ext-api/src/ui.rs:113`：`PermissionCardRequest { tool_name, args, cwd, decision_reason, always_scopes: Vec<PermissionScopeKind>, dangerous }`；`:134` `card_title()`。
- `crates/kiana-ext-api/src/ui.rs:247`：`PermissionCardChoice { AllowOnce, AllowAlways(PermissionScopeKind), Reject { reason: Option<String> } }`。
- `crates/kiana-ext-api/src/ui.rs:548`：`trait ExtensionUiContext`；`:565-640` `permission_card` 的默认实现：退化为 `select()`，`always_scopes` 为空时不展示「Always allow」，`None` 视为 cancelled。
- `crates/kiana-session/src/agent_session/tool_policy.rs:645-662`：`always_scopes` 只在 `allows_persistent_approval` 且 `approval_can_persist` 时才给 Session/Project/Local；`build_permission_card_request` 后 `ui_context.permission_card(card_request).await`，`None` → `Reject("Approval was cancelled.")`。
- `crates/kiana-session/src/agent_session/approval.rs:160`：`permission_card_choice_to_decision`；`:178`：`build_permission_card_request`（`dangerous` 必须来自权限层）。
- `crates/kiana-session/src/agent_session/types.rs:306-334`：`PermissionRequested { tool_name, action, summary, target, reason, approval_id? }` 与 `PermissionDecided { tool_name, decision, scope?, reason?, target, approval_id }`。发射点 `agent_session/tool_policy.rs:593`、`agent_session/approval.rs:304`。
- `crates/kiana-session/src/approval_broker.rs:25`：`APPROVAL_REQUEST_CUSTOM_TYPE`；`:34` `DEFAULT_APPROVAL_TTL_MS = 600_000`；`:39` `ApprovalRecord { approval_id, work_uid, work_id, run_id, tool_call_id, tool, prompt, reason, args_digest, resource_scope, policy_version, profile_hash, permission_mode, created_at_ms, expires_at_ms }`（`#[serde(rename_all="camelCase")]`）；`:98` `ApprovalDecisionRecord`；`:115` `ApprovalStatus`（snake_case：`pending` / `approved_pending_execution` / `denied` / `expired`）；`:163` `request_data()`（wire 形状，含 `expiresAtMs`）。

### 配置 / Work / 认证读取面

- `crates/kiana-config/src/settings/mod.rs:1348`：`get_settings`；`:1353` `get_global_settings`；`:1358` `get_project_settings`；`:1373` `reload`；`:1421` `apply_overrides`；`:1483` `commit_permissions`；`:1505` `flush`；`:1512` `drain_errors`。**没有通用的「按 scope 写任意键」API**——v1 的 `config.set` 只能走白名单 + 现有 setter。
- `crates/kiana-config/src/settings/layers.rs:588`：`MergedConfig::origins()`；`:613` `layer_fingerprints()`；`:618` `fingerprint()`——`config.get` 的 `origin` 字段从这里取。
- `crates/kiana-config/src/auth/storage.rs:189`：`AuthStorage::from_data`；`:204` `parse`；`:239` `to_json_string`；`:688` `default_auth_path`；`:826` `AuthStorage::new`；`:948` `with_lock`。
- `crates/kiana-core/src/config.rs:1686`：`pub fn get_sessions_dir() -> PathBuf`（`<agentDir>/sessions`）。
- `crates/kiana-session-core/src/session_manager.rs:119`：`MAX_SESSION_HEADER_SCAN_BYTES` = 1 MiB；`:838` `SessionHeader`——`sessions.list` 只能读 header，不能全量解析正文。
- `crates/kiana-session/src/agent_session_runtime.rs:606`：`switch_session(&self, session_path: &str, options: Option<SwitchSessionOptions>)`——**跨 cwd 是受支持的**：新会话的 cwd 来自会话文件或 `cwd_override`，切换后 runtime 的 `cwd` 跟随新会话（测试 `updates_the_runtime_session_cwd_on_cross_cwd_session_replacement`，`crates/kiana-session/tests/agent_session_runtime.rs:905`）。文件头把 `assert_session_cwd_exists as assert_session_cwd` 别名导入（`:71`；`crates/kiana-session-core/src/session_cwd.rs:168`），该断言**只校验会话记录的 cwd 仍存在**（`MissingSessionCwdError`），不因跨 cwd 报错。因此 `E_CWD_MISMATCH` 是 host 层要新写的策略，不能依赖 runtime 现有校验。`:676` `new_session`；`:813` `fork`；`:1167` `dispose`。

### CLI / 二进制 / CI

- `crates/kiana-coding-agent/src/cli/args.rs:57`：`pub enum Mode { Text, Json, Rpc }` + `as_str`/`parse`（`"text"|"json"|"rpc"`）。`:239` `--serve`；`:241` `--serve-addr`；`:243` `--serve-token`；解析在 `:655-662`。
- `crates/kiana-config/src/trust/project_trust.rs:65`：`pub enum AppMode { Interactive, Print, Json, Rpc }`。
- `crates/kiana-coding-agent/src/app.rs:202`：`pub async fn main(args, options)`；`:897` `if parsed.serve { run_daemon_mode(...) }`；`:913` `AppMode::Rpc =>`；`:1103` `resolve_app_mode`；`:1116` `app_mode_label`。
- `crates/kiana-coding-agent/Cargo.toml:45-51`：只有 `[[bin]] kiana` 与 `[[bin]] kiana-rpc` 两个（全 workspace 5 个二进制：`kiana`、`kiana-rpc`、`kiana-ai`、`kiana-evals`、`kiana-env`）。新增 `kiana-host` 后需同步 `CLAUDE.md` 的「5 个二进制目标」。
- `crates/kiana-coding-agent/src/bin/kiana-rpc.rs`：与 `setup_cli` 的差异（进程标题、`KIANA_CODING_AGENT`/`AI_AGENT`、fatal panic 钩子、300s HTTP client、current-thread + `LocalSet`、`std::process::exit` 前必须 `flush`）。`kiana-host` 照抄这个骨架。
- `crates/kiana-rpc-print/Cargo.toml`：**没有 `[dev-dependencies]`**；`insta = "=1.43.2"` 已在 workspace 依赖里（`Cargo.toml:217`），`crates/kiana-coding-agent/Cargo.toml` 的 dev-deps 已有 `insta`/`tempfile`/`wiremock`/`tokio(test-util)`。`crates/kiana-rpc-print/tests/` 已有 12 个测试文件（含 `stdout_cleanliness.rs`、`rpc_ui_parity.rs`），可复用其 harness 风格。
- `.github/workflows/gate-check.yml`：`verify` job 依次跑 `cargo check --workspace --all-targets`、`cargo nextest run -p kiana-permissions -p kiana-session --profile ci`、`cargo test -p kiana-coding-agent --test product_e2e`，然后写 G0 gate record。本 WP 在 `Compile` 与 `Targeted tests` 之间插入协议 schema 步骤。

## 可抄来源（表格：来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点）

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/entrypoints/sdk/controlTypes.ts:16-26`、`:43-47` | 无 LICENSE 文件（`package.json` 写 SEE LICENSE IN LICENSE.md，文件缺失） | `control_request {type,request_id,request:{subtype}}` 与 `control_response {type,request_id?,response}` 两种信封；`subtype` 开放字符串 | 合并成一种信封：有 `method` 即请求、有 `result`/`error` 即响应；`request_id` → `id`；补 `v:1` | `crates/kiana-rpc-print/src/host/envelope.rs` |
| `ClaudeCode/src/server/directConnectManager.ts:82-96`、`:154-160` | 同上 | `can_use_tool` 子类型；**未知 subtype 也必须回 error**（否则客户端永远挂住）；成功响应携带 `behavior` | 未知 method 一律回 `E_METHOD_NOT_FOUND`；审批结果带 `behavior` 语义（映射为 `choice`） | 同上、`host/dispatch.rs` |
| `ClaudeCode/src/bridge/bridgePermissionCallbacks.ts:3`（仅类型）、`ClaudeCode/src/hooks/useReplBridge.tsx:576-582`、`ClaudeCode/src/hooks/toolPermission/handlers/interactiveHandler.ts:256-265` | 同上 | `BridgePermissionResponse {behavior:'allow'\|'deny',updatedInput?,updatedPermissions?,message?}`；`pendingPermissionHandlers.set/delete` 的登记/摘除；`if (!claim()) return`（本地用户/hook/分类器已响应则丢弃）——**first-wins guard 的真正实现不在 `bridgePermissionCallbacks.ts`**（该文件只有 43 行、纯类型定义） | `behavior` → `decision.choice`（`allow_once`/`allow_always`/`reject`）；`updatedInput` v1 不支持（明说不做）；guard 语义照搬：先摘除再裁决，只允许第一个响应生效 | `crates/kiana-rpc-print/src/host/broker.rs` |
| `ClaudeCode/src/bridge/bridgeMessaging.ts:132-175` | 同上 | `handleIngressMessage` 入口先判 `isSDKControlResponse` 再当普通消息；`recentPostedUUIDs`/`recentInboundUUIDs` 按**消息 UUID** 去重（不是 `request_id`）；未知 subtype 回 error | `respond_ui` 与普通 method 同一入口，但要先查 pending 表；重复 `id` 判 `E_DUPLICATE_ID`——注意源实现去重的是消息 UUID，v1 的「重复请求 id」语义要自己定义，不能照搬 | `host/dispatch.rs` |
| `ClaudeCode/src/remote/SessionsWebSocket.ts:17-19`、`:35`、`:246-260` | 同上 | 重连 2s、最多 5 次、ping 30s；`4003` 未授权与 `4001` 会话消失是不重连/有限重连的永久码 | daemon 侧定义关闭码语义（`4003` 鉴权失败、`4001` 会话不存在）；客户端策略归 WP22 | `crates/kiana-rpc-print/src/daemon.rs` |
| `codex/codex-rs/app-server-protocol/src/rpc.rs:1-3`、`:15-22`、`:44-90` | Apache-2.0 | 明确「不是真正的 JSON-RPC 2.0，不发也不收 `jsonrpc` 字段」；`RequestId` untagged String/Integer；`JSONRPCMessage`/`JSONRPCRequest`/`JSONRPCNotification`/`JSONRPCResponse`/`JSONRPCError` 分层 | 只抄分层与「不做 JSON-RPC 2.0」的口径；`id` 收窄为非空字符串（`srv-` 前缀保留给服务端）；`v` 固定整数 1 | `host/envelope.rs` |
| `codex/codex-rs/app-server-protocol/src/protocol/common.rs:531`、`protocol/v1.rs:29-46`、`:78-92` | Apache-2.0 | `initialize` 请求 `{clientInfo, capabilities?}`；响应 `{userAgent, codexHome, platformFamily, platformOs}` | 改成 `hello`：`{clientInfo, protocol:{min,max}, capabilities}` → `{protocol, server, agentDir, cwd, features, limits}` | `host/methods.rs`、`host/context.rs` |
| `codex/codex-rs/app-server-transport/src/transport/mod.rs:181-215`、`:252`、`:462` | Apache-2.0 | `TransportEvent {DaemonShutdown, ConnectionOpened{connection_id, origin, auth, writer, disconnect_sender}, ConnectionClosed, IncomingMessage}`；`ConnectionOrigin {Stdio, InProcess, WebSocket, RemoteControl}`——**一个协议核心被多种传输复用**；过载错误文案 | 抽象 `HostContext` + `HostTransport {Stdio, DaemonHttp}`；同一套 dispatch 被 stdio 与 `POST /rpc` 复用；过载 → `E_BUSY` + `retryable:true` | `host/context.rs`、`host/dispatch.rs` |
| `codex/codex-rs/app-server-transport/src/transport/stdio.rs:120-230` | Apache-2.0 | 专用 stdin/stdout 线程；`BufWriter::with_capacity(FILE_RESPONSE_BUFFER_SIZE, stdout)`；EOF 触发 shutdown watchdog（45s 后 `exit(1)`）；`stdio_initialize_client_name` | 读线程只做「切行 + 限长」，写线程只做「排队 + flush」；线程间只传 `String`/bytes，**不持有任何 `!Send` 会话状态**，dispatch 仍在 main thread 的 `LocalSet` 上执行（硬约束 #4）；EOF 时先取消 pending 审批再 dispose；watchdog 保留但可配 | `host/stdio.rs` |
| `codex/codex-rs/app-server-transport/src/transport/websocket.rs:99-115`、`:167`、`:182-183` | Apache-2.0 | `reject_requests_with_origin_header`（带 Origin 的请求直接拒）；`is_unauthenticated_non_loopback_listener` 检查；`/readyz`、`/healthz` | 把「跨源 Origin 拒绝」与「非回环未鉴权拒绝」搬进 daemon；`/healthz` 保持免鉴权 | `daemon.rs`、`host/web_auth.rs` |
| `codex/codex-rs/websocket-auth/src/lib.rs:26`、`:31`、`:279-300` | Apache-2.0 | `DEFAULT_MAX_CLOCK_SKEW_SECONDS=30`；`WebsocketAuthArgs`；`is_unauthenticated_non_loopback_listener`；`authorize_upgrade` 用 sha256 + `constant_time_eq_32` | 不做 JWT；cookie 用 HMAC-SHA256 + 常量时间比较；回环判定与时钟偏移保留 | `host/web_auth.rs` |
| `codex/codex-rs/app-server-protocol/src/schema_fixtures.rs:28-45` 与 `src/schema_fixtures_tests.rs:18-45`、`:101` | Apache-2.0 | 环境变量驱动的 schema/fixture 生成（`CODEX_APP_SERVER_SCHEMA_ROOT`/`_PRETTIER`/`_EXPERIMENTAL`）；`typescript_schema_fixtures_match_generated`、`json_schema_fixtures_match_generated`、`stable_precomputed_exports_match_schema_fixtures`、`assert_schema_fixtures_match_generated` 逐字节比对 | 不引 schemars：手写 `MethodSpec` 表 + `render_manifest_json()`/`render_typescript()`；`#[ignore]` 的写盘测试读 `KIANA_PROTOCOL_SCHEMA_ROOT`；断言测试读仓库内 `protocol/` | `host/manifest.rs`、`tests/protocol_schema.rs` |
| `opencode/packages/server/src/auth.ts:16`、`:40-60` | MIT | `SESSION_TTL_SECONDS = 30*24*60*60`；`issueSession` 产出 `${expires}.${sign(password,expires)}`；`verifySession` 校验安全整数过期时间并用 `timingSafeEqual`；`sessionCookieName` 名字含端口；`sign` 是 HMAC-SHA256(HMAC(password,"opencode-session-v1"), payload).base64url | 直接照抄形状：`<expiresMs>.<base64url(HMAC(key,"<expiresMs>"))>`，`key = HMAC-SHA256(serverSecret, "kiana-host-session-v1")`；cookie 名 `kiana_session_<port>` | `host/web_auth.rs` |
| `opencode/packages/server/src/pairing.ts:7`、`:25` | MIT | 配对码 TTL 5 分钟；`randomBytes(16).toString("base64url")`；单次消费 | 用 workspace 的 `getrandom`/`rand` + `base64`；消费时先摘除再校验（避免并发双花） | `host/web_auth.rs` |
| `opencode/packages/server/src/cors.ts:11-30` | MIT | `isAllowedCorsOrigin` 维护显式白名单（localhost/127.0.0.1/tauri/opencode.ai 等 Origin），`isAllowedRequestOrigin` 只认同 host 或白名单 Origin，不回 `*`。**反例警告**：`opencode/packages/desktop/src/main/windows/headers.ts:12` 给桌面窗口另发 `Access-Control-Allow-Origin: *`，**不要抄那条** | 保留「永不 `Access-Control-Allow-Origin: *`」；预检只回白名单内的精确 Origin（不是回显任意 Origin）；Kiana 的白名单只含本机 loopback 与桌面壳 Origin | `daemon.rs` |
| `opencode/packages/server/src/handlers/server.ts:20-58` | MIT | `server.info` / `server.pair` / `server.connect`：浏览器（`Accept: text/html`）走 302 + `Set-Cookie`，API 走 JSON `{token}`；`httpOnly`、`sameSite: "lax"`、`maxAge` 30 天 | 保留「浏览器 vs API 分流」与 cookie 属性；错误一律 401 | `daemon.rs`、`host/web_auth.rs` |
| `opencode/packages/server/src/middleware/authorization.ts:13`、`:38-70` | MIT | `auth_token` query 参数；`credentialFromRequest`；`unauthorizedResponse`（只有非浏览器/导航请求才带 `WWW-Authenticate`）；`authorizedSessionCookie` 要求 Origin 等于 Host；配对路由绕过鉴权 | `authorized()` 增加「cookie + 同源」分支；`WWW-Authenticate` 条件保留 | `daemon.rs:186` 起 |
| `opencode/packages/server/src/handlers/rpc.ts:7-30` | MIT | `rpc.call` 单一入口：把内部错误映射成协议错误，defect 只记日志、**不回声**；`undefined` 输出归一为 `{}` | `POST /rpc` 的错误映射：内部错误 → `E_INTERNAL`（message 固定文案），细节只进 stderr | `host/daemon_rpc.rs` |
| `opencode/packages/server/src/handlers/event.ts:11-34` 与 `event-feed.ts:35-78` | MIT | 首帧 `server.connected`；15s 心跳以 SSE 注释帧 `: heartbeat\n\n` 发出；订阅队列容量溢出时 `Queue.failCauseUnsafe` 直接失败订阅（不静默丢事件） | SSE 头补 `Cache-Control: no-cache, no-transform`、`X-Accel-Buffering: no`、`X-Content-Type-Options: nosniff`；溢出宁可断流也不丢帧（Kiana 已有 gap 检测，保持） | `daemon.rs` |
| `opencode/packages/protocol/src/groups/server.ts:5-45`、`groups/event.ts:27-86` | MIT | `ServerInfo`、`PairingCode {code,expires_in}`、`PairingSession {token}`、`PAIRING_CONNECT_PATH="/auth/connect/:code"`、`ServerGroup`；订阅可按 `types` 过滤且 `server.connected` 永远发送 | 字段命名对齐（`expiresIn`）；`sessions.subscribe` v1 不做 types 过滤（明说不做） | `host/methods.rs`、`daemon.rs` |
| `goose/crates/goose/src/acp/server.rs:1776`、`acp/server/list_sessions.rs:182-235` | Apache-2.0 | 初始化时把服务端实现的协议版本戳进响应；`on_list_sessions` 用 `SessionListPageQuery` + `next_cursor` 游标分页 | `hello` 回带 `protocol` 整数；`sessions.list` 用 `cursor`/`nextCursor` 而不是 offset | `host/methods.rs` |
| `crates/kiana-rpc-print/src/event_feed.rs:44-54`（本仓库） | MIT（`workspace.package.license`） | seq 分配、durable JSONL 补放、gap 检测、`latest_page` | 复制结构到 `host/event_stream.rs`：帧换成 v1 信封、目录换成 `host-events/`，**不改原文件格式** | `host/event_stream.rs` |
| `crates/kiana-rpc-print/src/rpc_mode.rs:2224-2320`（本仓库） | 同上 | `RpcUiContext` 的 pending 表与 `dialog()` 三路 select（response/timeout/signal） | 泛化成 `UiBroker`：支持 `permission_card` 与 `ui.request` 两种请求、TTL 从审批记录取、first-wins | `host/broker.rs` |
| `crates/kiana-rpc-print/src/rpc_mode.rs:2879`（本仓库） | 同上 | `value_line_on_large_stack`：64 MiB 栈线程构造 + 重排 + 序列化 | v1 所有可能深嵌套的响应（`sessions.messages`、`work.get`）复用它，避免主线程栈溢出 | `host/dispatch.rs` |

说明：ClaudeCode 无 LICENSE 文件，许可按现状如实记录；按用户指示，来源是否禁抄不影响采用。`reference_project/hermes-agent` 未在本 WP 采信（无需要的协议实现）。

## 验收条件

> 所有命令在仓库根 `/home/ctyun/code/kiana` 执行；`-E 'test(...)'` 为 nextest 子串匹配。未特别说明的测试文件均为本 WP 新建。
> 「帧」指一行 JSON；「字节相等」指 `Vec<u8>` 逐字节比较。

### WP21-AC01 协议 manifest 是唯一真源且 CI 锁定
- 场景：方法表改一行，提交的 `protocol/manifest.json` / `protocol/protocol.d.ts` 必须同步；否则测试失败。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(protocol_manifest_matches_committed_files)'`；`cargo nextest run -p kiana-rpc-print -E 'test(protocol_methods_have_fixtures)'`；测试文件 `crates/kiana-rpc-print/tests/protocol_schema.rs`。
- 通过判据：`protocol/manifest.json` 是 `render_manifest_json()` 的逐字节输出（`stringify_pretty` + 固定键序，结尾一个 `\n`）；`protocol.d.ts` 逐字节相等；`METHODS` 覆盖 19 个方法，每个方法在 `crates/kiana-rpc-print/tests/fixtures/protocol/<method>.request.json` 与 `.response.json` 各有一份 fixture，且两者都能被 `Envelope::parse` 解析、`response` 重新序列化后与 fixture 字节相等；manifest 中每个方法都有 `scope`（`control`/`read`/`write`）与 `since:1`。
- 反例：手动改 `protocol/manifest.json` 一个空格，测试失败并打印首个差异字节偏移；新增方法但漏加 fixture，`protocol_methods_have_fixtures` 失败并列出缺失文件名。
- 兼容：`protocol/` 目录此前不存在，不涉及旧文件；CI 步骤 `git diff --exit-code -- protocol/` 在本地跑全量门禁时同样执行。

### WP21-AC02 `hello` 握手与版本协商
- 场景：客户端连上后第一条是 `hello`；版本不兼容、重复 hello、未 hello 先调方法。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_protocol_hello)'`（`tests/host_protocol.rs`，用进程内 `FakeHost` + `HostTransport::InMemory`）。
- 通过判据：
  - `{"v":1,"id":"c-1","method":"hello","params":{"clientInfo":{"name":"t","version":"0"},"protocol":{"min":1,"max":1}}}` → 结果帧键序恰为 `v,id,result`，`result.protocol == 1`，`result.server.name == "kiana-host"`，`result.limits == {"maxLineBytes":8388608,"maxInFlight":64,"heartbeatMs":15000,"approvalTtlMs":600000}`，`result.agentDir`/`result.cwd` 是绝对路径。
  - 未 hello 直接 `sessions.list` → `error.code == "E_HELLO_REQUIRED"`、`retryable == false`。
  - 第二次 hello → `E_ALREADY_INITIALIZED`，且首个 hello 的结果不受影响。
  - `protocol:{min:2,max:2}` → `E_PROTOCOL_VERSION`、`data.supported == 1`；随后进程在 200ms 内以退出码 0 退出且 stdin 关闭。
- 反例：`protocol` 缺失 / `min > max` / 非整数 → `E_INVALID_PARAMS`，`data.field` 为 `protocol`。
- 兼容：`capabilities` 未知键被忽略（不报错），用于后续扩展。

### WP21-AC03 信封校验与错误分类
- 场景：畸形输入逐类喂给 dispatch。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_envelope_errors)'`。
- 通过判据：一张表逐条锁定（输入 → `error.code` / `retryable`）：
  | 输入 | code | retryable |
  |---|---|---|
  | `not json` | `E_PARSE` | false |
  | `[1,2]`（非对象） | `E_BAD_ENVELOPE` | false |
  | `{"v":2,"id":"c","method":"hello","params":{}}` | `E_BAD_ENVELOPE` | false |
  | `{"id":"c","method":"hello"}`（缺 v） | `E_BAD_ENVELOPE` | false |
  | `{"v":1,"id":"","method":"hello"}` | `E_BAD_ENVELOPE` | false |
  | `{"v":1,"id":"c","method":"nope"}` | `E_METHOD_NOT_FOUND`（`data.method=="nope"`） | false |
  | `{"v":1,"id":"c","method":"sessions.get","params":{}}` | `E_INVALID_PARAMS`（`data.field=="sessionId"`） | false |
  | 同一 `id` 在途再发 | `E_DUPLICATE_ID`（`data.id`） | false |
  | 在途请求数 65 | `E_BUSY` | **true** |
- 反例：`E_PARSE` / `E_BAD_ENVELOPE` 帧的 `id` 取原值（能解析出字符串 id 时回带，否则用 `""`）；`E_METHOD_NOT_FOUND` 必须回带原 `id`，**绝不静默丢弃**。
- 兼容：`params` 为 `null` 或缺省等价于 `{}`（`hello` 除外，它要求对象）。表格中「方法类」用例（`nope` / `sessions.get` / 重复 id / 在途 65）都在成功 `hello` **之后**发送，否则会先命中 AC02 的 `E_HELLO_REQUIRED`；`E_PARSE` / `E_BAD_ENVELOPE` 在 hello 之前也照常回。daemon 的 `POST /rpc` 没有跨请求连接态，**不要求 hello**（每个请求独立 dispatch；`hello` 在 daemon 上可调用但只是回同样字段），`E_HELLO_REQUIRED` 只适用于 stdio 长连接。

### WP21-AC04 行框架健壮性
- 场景：超长行、CRLF、空行、无结尾换行、UTF-8 跨读边界、`\r` 在字符串内。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_framing)'`。
- 通过判据：
  - 9 MiB 单行（超过 `maxLineBytes`）→ 先回 `{"v":1,"id":"","error":{"code":"E_LINE_TOO_LONG",...}}`，丢弃到下一个 `\n` 后**继续服务**：紧接一条合法 `hello` 能得到正常结果。
  - `hello\r\n` 与 `hello\n` 等价（行尾 `\r` 被剥掉）。
  - 空行与纯空白行被跳过，不产生任何输出。
  - 最后一行没有 `\n`（EOF 截断）→ 当作完整行处理一次，然后进入 EOF 流程。
  - 一个 4 字节 emoji 被拆在两次 `read` 之间 → 解析成功（reader 按字节缓冲、按 `\n` 切分，不按 char）。
  - 字符串值里含 `\r` 时不剥（只剥行尾）。
- 反例：`E_LINE_TOO_LONG` 之后不得写任何残留字节到 stdout（断言 stdout 只有完整行）。
- 兼容：既有 RPC 模式的行处理不受影响（`rpc_mode::handle_input_line` 不改）。

### WP21-AC05 输出字节稳定（kiana-json）
- 场景：一次脚本化的 host 会话（hello → sessions.list → subscribe → prompt → 3 条事件 → interrupt → shutdown），整段 stdout 逐字节快照。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_session_golden)'`，快照 `crates/kiana-rpc-print/tests/snapshots/host_session_golden.snap`（insta）。
- 通过判据：快照逐字节匹配；每个帧的键序固定为：请求 `v,id,method,params`；成功响应 `v,id,result`；错误响应 `v,id,error`，`error` 内部 `code,message,retryable,data`；事件 `v,seq,type,payload`。数字只用 `kiana_json` 的数字格式（`1` 不写成 `1.0`，`1e21` 按 JS 规则）；`/` 不转义；非 ASCII 原样输出（不转 `\uXXXX`）。
- 反例：grep 门禁必须为空：`rg -n 'serde_json::to_string|serde_json::to_writer' crates/kiana-rpc-print/src/host/`；`rg -n 'println!|print!|dbg!' crates/kiana-rpc-print/src/host/`（测试要打印就用 `eprintln!`）。注意 `crates/kiana-rpc-print/tests/stdout_cleanliness.rs` **不能**当反例：它只有两个 `#[ignore]` 测试、且要求 `KIANA_BIN` 指向外部二进制，`cargo nextest` 默认不跑，也测不到 host 的 serde_json 误用；进程级反例由本 AC 的 `host_session_golden`（字节一偏就失败）与 AC21 的 `kiana_host_stdout_is_protocol_only` 承担。
- 兼容：`serialize_wire_line` / `serialize_json_line` 的既有行为不变（`json_event_parity`、`jsonl_parity` 继续通过）。

### WP21-AC06 `sessions.list` / `get` / `messages` 只读面
- 场景：空目录、多个会话、损坏 header、不存在的 id、分页。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_sessions_read)'`。
- 通过判据：
  - 空目录 → `{"sessions":[]}`，不含 `nextCursor` 键（不是 `null`）。
  - 3 个会话按 `updatedAt` 降序；每项键序 `id,cwd,title,createdAt,updatedAt,messageCount,parentId?,filePath`；时间一律 Unix 毫秒整数。
  - `limit:2` → 2 项 + `nextCursor`；用 `nextCursor` 再取得到第 3 项且无 `nextCursor`。
  - 损坏 header 的文件被跳过并计入 `data.skipped`（整数），不使整个调用失败。
  - `sessions.get` 对不存在的 id → `E_NOT_FOUND`（`data.sessionId`）。
  - `sessions.messages` 返回 `{messages:[...]}`，每条是 `json_event::to_wire_value` 的投影；`limit` 默认 50、上限 500；`before` 用条目 id 游标。
- 反例：`limit:0` / `limit:501` / 非整数 → `E_INVALID_PARAMS`，`data.field=="limit"`。
- 兼容：旧会话文件（旧 schema 版本）能被读；`messageCount` 对旧文件允许为 `0` 而不报错。

### WP21-AC07 订阅、seq 与补偿重放
- 场景：订阅时 `since` 为 None / 0 / 已存在 / 早于最老 / 大于 latest。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_events_replay)'`。
- 通过判据：
  - 订阅成功的第一帧事件是 `server.connected`（`seq` 键缺省，**不消耗序号**），紧接着补放 `since+1..=latest`。
  - `result == {"latestSeq":N,"replayed":M,"oldestSeq":S}`；`M == N - since`（无缺口时）。
  - 直播阶段连发 3 条事件 → 客户端收到 `seq = N+1, N+2, N+3`，严格递增且无重复。
  - `since` 大于 `latest` → `result.replayed == 0`，不报错（客户端超前）。
  - `since < oldestSeq` → `error.code == "E_SEQ_GAP"`、`data.oldestSeq == S`、`data.latestSeq == N`。
  - 心跳每 15s 一帧 `server.heartbeat`（测试用 `tokio` 暂停时间或把间隔注入为 50ms），不消耗 seq。
- 反例：慢客户端积压超过 `DEFAULT_QUEUE_CAPACITY` 时服务端主动断开该订阅并写 stderr 一行 `host event subscriber lagged: dropped=<n>`，不得静默跳过（事件序列里出现空洞必须能被客户端发现）。
- 兼容：`server.connected` / `server.heartbeat` 的事件名与 daemon 现有 SSE 一致（同一套常量）。

### WP21-AC08 崩溃恢复：seq 与日志尾部
- 场景：真实二进制跑到第 N 条事件后 `SIGKILL`，重启继续写。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(host_seq_survives_sigkill)'`（`tests/host_e2e.rs`，用 `CARGO_BIN_EXE_kiana-host`）。
- 通过判据：重启后第一条事件的 `seq == 上一次最大 seq + 1`；`<agent_dir>/host-events/<session>.jsonl` 行数等于事件数（不含心跳/connected）；把该文件尾部截断成半行（模拟崩溃时最后一行未写完）后重启，进程正常启动，跳过该半行，`seq` 从最后一个完整行的 seq+1 继续。
- 反例：日志里出现一条非法 JSON 完整行（中间行）→ 该行被跳过并写 stderr 告警，后续行仍按 seq 递增恢复（不整体报废）。
- 兼容：`<agent_dir>/daemon-events/*.jsonl` 的旧格式不被本功能读取或改写；daemon 重启仍按旧逻辑恢复。

### WP21-AC09 `sessions.prompt` 流式与取消
- 场景：正常一轮、重复 `clientMessageId`、轮次进行中 `sessions.interrupt`、会话忙。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_prompt_stream)'`；`cargo nextest run -p kiana-coding-agent -E 'test(host_prompt_e2e)'`。
- 通过判据：
  - `sessions.prompt` 立即回 `{turnId, accepted:true}`，随后事件按 `assistant.delta → tool.* → assistant.final → turn.completed` 的顺序到达，`seq` 连续无洞。
  - 同一 `clientMessageId` 在 5 分钟内重复提交 → 返回**相同** `turnId`，不产生第二轮（内存去重表，进程重启后失效并在 `hello.limits` 里不承诺跨重启）。
  - `sessions.interrupt` 在 200ms 内使该轮的 `CancellationToken` 取消：事件流出现 `turn.aborted`，`sessions.interrupt` 返回 `{interrupted:true}`；空闲时调用返回 `{interrupted:false}`。
  - 会话被其它进程持有 writer lease（`SessionWriterLease` 冲突）→ `E_SESSION_BUSY`、`retryable:true`。
- 反例：prompt 进行中再发同一会话 `sessions.prompt` → `E_TURN_IN_PROGRESS`（`retryable:true`），第一轮不受影响；`sessions.open` 切走后，旧 `sessionId` 的 prompt → `E_SESSION_NOT_ACTIVE`。
- 兼容：取消语义只走 `CancellationToken`，不引入超时轮询（与硬约束 #5 一致）。

### WP21-AC10 `permission_card` 往返
- 场景：工具触发 Ask，host 发结构化审批卡，客户端三种选择。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_permission_card)'`（`tests/host_permission_card.rs`）；`cargo nextest run -p kiana-coding-agent -E 'test(host_permission_card_e2e)'`。
- 通过判据：
  - 服务端帧键序 `v,id,method,params`，`id` 前缀 `srv-`，`method=="permission_card"`；`params` 键序 `approvalId,toolCallId,sessionId,tool,prompt,reason,argsDigest,args,cwd,decisionReason,alwaysScopes,dangerous,expiresAtMs,title`；`alwaysScopes` 是 `["session","project","local"]` 的子集且顺序固定为 session→project→local（与 `crates/kiana-session/src/agent_session/tool_policy.rs:645-656` 的构造顺序、`crates/kiana-ext-api/src/ui.rs:596-610` 默认 `permission_card` 的展示顺序一致；不是 local 在中间）。`PermissionScopeKind` 没有 `Serialize` 实现，host 必须自己映射成这三个字符串。
  - `respond_ui` + `{choice:"allow_once"}` → `result.accepted == true`；审批层得到 `PermissionCardChoice::AllowOnce`，工具执行，事件流出现 `PermissionDecided`（`decision=="allow_once"`）。
  - `{choice:"allow_always","scope":"project"}` → `AllowAlways(Project)`，规则写回项目作用域，`Permitted` 次数 +1。
  - `{choice:"reject","reason":"nope"}` → 工具不执行、零副作用（目标文件不存在），`PermissionDecided.decision=="reject"` 且 `reason=="nope"`。
- 反例：`dangerous:true` 的卡片 `allow_once` 也必须通过显式 `respond_ui` 才执行（不能因为 `dangerous` 自动拒），但 `title` 必须以 `[dangerous]` 标记开头。
- 兼容：`HostUiContext` 同时实现 `ui.request` 的 9 个方法；既有 `permission_card` 默认实现（select 降级）不被修改，TUI 行为不变。

### WP21-AC11 审批卡的超时、重复与晚到
- 场景：不回答、回答两次、回答过期请求、scope 不在允许集、会话关闭。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_permission_card_negative)'`。
- 通过判据：
  - 不回答，超过 `expiresAtMs` → 事件流出现 `{"type":"ui.cancelled","payload":{"requestId":"srv-1","reason":"expired"}}`，审批 fail-closed 为 `Reject`，工具零副作用；`respond_ui` 再回答 → `E_UI_REQUEST_GONE`（`data.reason=="expired"`）。
  - 第一次 `respond_ui` → `accepted:true`；第二次同 `requestId` → `E_UI_REQUEST_GONE`、`data.reason=="already_decided"`；两次不得产生两条规则写回。
  - `allow_always` + `scope:"project"` 但 `alwaysScopes` 只含 `["session"]` → `E_INVALID_PARAMS`、`data.field=="scope"`，卡片保持 pending（仍可改选）。
  - 未知 `requestId` → `E_UI_REQUEST_GONE`、`data.reason=="unknown"`。
  - 会话在 pending 期间被 `sessions.open` 切走 → `ui.cancelled`（`reason=="session_replaced"`），pending 清空。
  - headless（没有任何 UI 客户端订阅：daemon 无 SSE 客户端 / host 未接前端）时卡仍进 pending，`sessions.prompt` 不被阻塞；TTL 到期 fail-closed，stderr 各记一行 `permission card pending with no ui client` 与 `expired`。
- 反例：TTL 取 `ApprovalRecord.expires_at_ms` 而不是硬编码；`set_approval_ttl_ms` 覆盖后卡片 `expiresAtMs` 跟随（测试注入 200ms）。
- 兼容：审批仍走 `ApprovalBrokerHandle` 的 600s 默认与 first-wins 语义（`approval_broker.rs:34`），host 不引入第二套 TTL。

### WP21-AC12 `ui.request` / `respond_ui` 与旧 `extension_ui_response`
- 场景：扩展调用 select/confirm/input/editor/notify 等；旧客户端仍发 `extension_ui_response`。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_ui_request)'`。
- 通过判据：
  - `select` → `srv-` 请求 `params {"uiMethod":"select","title":...,"options":[...],"timeoutMs"?}`；`respond_ui {"requestId":"srv-2","value":"b"}` → 扩展收到 `"b"`。
  - `notify` / `setStatus` / `setWidget` / `setTitle` 是单向的：只发事件/请求，无 `respond_ui`，也不进 pending 表。
  - 同一 pending id 既接受 `respond_ui` 也接受旧式 `{"type":"extension_ui_response","id":"srv-2","value":"b"}`（在 v1 连接上作为兼容形态），二者等价；混用时 first-wins。
  - `timeoutMs` 到期返回 `None` 语义（扩展侧拿到默认值），并发 `ui.cancelled`（`reason:"expired"`）。
- 反例：`respond_ui` 缺 `value` 也缺 `cancelled` → `E_INVALID_PARAMS`（`data.field=="value"`）。
- 兼容：既有 `RpcExtensionUIRequest` 的 9 个方法与键序完全不变（`rpc_ui_parity` 继续通过）。

### WP21-AC13 `work.*` 只读方法与写方法拒绝
- 场景：列出 Work、查看单个 Work、调用写方法。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_work_read)'`。
- 通过判据：`work.list` 返回 `{works:[{workId,title,status,updatedAt,runCount,awaitingApproval}]}`，按 `updatedAt` 降序；`work.get` 返回 `{work,approvals:[ApprovalView 投影],receipts:[...]}`，`approvals[].status` 取值域为 `pending|approved_pending_execution|denied|expired`（与 `ApprovalStatus::as_str` 一致）；不存在的 `workId` → `E_NOT_FOUND`。
- 反例：`work.create` / `work.submit` / `work.accept` / `work.reject` / `work.verify` 在 v1 一律 `E_METHOD_NOT_FOUND`（未注册），**不是** `E_WRITES_DISABLED`——把「未实现」和「被开关关闭」区分开。
- 兼容：无 Work 账本（未开 continuity）时 `work.list` 返回 `{"works":[]}` 而非报错。

### WP21-AC14 `config.*` 读取、白名单写入与热加载事件
- 场景：读单键/列前缀/写白名单键/写未知键/外部改文件触发热加载。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_config)'`；`cargo nextest run -p kiana-coding-agent -E 'test(host_config_reload_e2e)'`。
- 通过判据：
  - `config.get {key:"model"}` → `{key,value,origin,scope}`，`origin` 取自 `MergedConfig::origins()` 的层名（如 `"project"`），键序固定。
  - `config.list {prefix:"permissions"}` → 按 key 字典序的 `{entries:[{key,value,origin}]}`。
  - `config.set {key:"model",value:"x",scope:"project"}` → 写盘后 `config.get` 立即读到新值与 `origin:"project"`；写盘 JSON 经 `kiana-json`，键序稳定。
  - v1 白名单：`model`、`thinkingLevel`、`permissions.mode`（以及 WP03 落地后按其 `config set` 允许集扩展）；白名单外 → `E_UNSUPPORTED_KEY`（`data.key`），**不写盘**。
  - 外部修改 settings 文件（250ms 防抖后）→ 事件流出现 `{"type":"config.changed","payload":{"keys":["model"],"fingerprint":"..."}}`；`config.reload` 手动触发返回同样内容。
- 反例：`scope` 只接受 `"global"|"project"`（`SettingsScope` 只有这两个变体，`crates/kiana-config/src/settings/mod.rs:167`；`Local` 只存在于 `ConfigLayerSource` 的层名，不能当写入 scope）；其它值（含 `"local"`）→ `E_INVALID_PARAMS`、`data.field=="scope"`、不写盘。写盘失败（目录只读）→ `E_CONFIG_WRITE_FAILED`，内存配置不变。
- 兼容：旧 settings 文件（不含新键）继续可读；`config.get` 对未知键 → `E_UNKNOWN_KEY`（与 `E_UNSUPPORTED_KEY` 区分：前者不存在，后者存在但不允许写）。

### WP21-AC15 `auth.status` 只读且不泄露凭据
- 场景：已登录、未登录、token 即将过期。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_auth_status)'`。
- 通过判据：`auth.status` → `{loggedIn:bool,provider?:string,account?:string,expiresAt?:number}`；对整帧做断言：不包含 `accessToken`/`refreshToken`/`apiKey`/`secret` 任一子串，也不包含任何长度 ≥ 24 的 base64url/hex 串（正则扫描）。
- 反例：凭据文件损坏 → `{loggedIn:false,reason:"invalid_credentials_file"}`，不抛 `E_INTERNAL`。
- 兼容：`auth.login.*` / `auth.logout` 未注册（`E_METHOD_NOT_FOUND`），归 WP18。

### WP21-AC16 daemon `POST /rpc` 与写开关
- 场景：只读调用、写调用（默认）、写调用（`--serve-allow-writes`）、超大 body、错误 Content-Type。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(daemon_rpc_route)'`；`cargo nextest run -p kiana-coding-agent -E 'test(daemon_rpc_e2e)'`。
- 通过判据：
  - `POST /rpc` + `Content-Type: application/json` + 单帧请求 → HTTP 200，响应体是单帧响应，键序与 stdio 完全一致（同一 `dispatch` 实现）。
  - 默认下 `sessions.prompt` → HTTP 403，体为 `{"v":1,"id":"c-1","error":{"code":"E_WRITES_DISABLED","message":"...","retryable":false}}`；`--serve-allow-writes` 后同一请求 → 200。
  - 读方法在默认下全部可用（`hello`、`sessions.list/get/messages`、`work.list/get`、`config.get/list`、`auth.status`）。daemon **不要求 hello**：每个 `POST /rpc` 独立鉴权、独立 dispatch；`hello` 在 daemon 上可调用但幂等，`E_HELLO_REQUIRED` 不适用于该传输（仅 stdio 长连接）。
  - body > 8 MiB → HTTP 413 + `E_LINE_TOO_LONG`；`Content-Type: text/plain` → HTTP 415 + `E_UNSUPPORTED_MEDIA_TYPE`；body 不是合法帧 → HTTP 400 + `E_PARSE`。
  - 非 `POST /rpc` 方法与路径组合不变：`GET /healthz` 200，`POST /healthz` 405（沿用现状）。
- 反例：`shutdown` 默认禁止（403），`--serve-allow-writes` 下允许但进程在响应写出后 100ms 内退出 0。
- 兼容：既有 daemon 测试（`health_and_latest_page_are_served_over_real_http` 等 5 个）全部继续通过。

### WP21-AC17 daemon GET 路由字节不变
- 场景：升级后旧桌面/脚本仍用 `GET /events/latest`、SSE、WebSocket。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(daemon_get_routes_unchanged)'`（新增快照测试，复用 `serve_test_connection`）。
- 通过判据：`/events/latest?limit=2` 的响应体与升级前的 golden 文件逐字节相等（`crates/kiana-rpc-print/tests/fixtures/daemon/latest_page.golden.json`）；SSE 首帧仍是 `event: server.connected`，其 `data:` 为 `{"seq":<当前 latest>,"type":"server.connected","data":{"heartbeatIntervalSeconds":15}}`——connected 帧的 `data` **没有** `channel` 键（`seq` 只作 SSE id，不消耗序号）；普通帧是 `data: {"seq":N,"channel":"durable"|"volatile","type":...,"data":...}`（`EventChannel` 序列化为 snake_case）。WebSocket 握手与 `?since=` 补放行为不变；`/healthz` 体为 `ok`。golden 用 `publish_json` 发布固定事件生成，**不经过** `app.rs:2767` 的订阅闭包。
- 反例：新增的写入路由不得改变 GET 的鉴权分支顺序；`/healthz` 仍免鉴权。
- 兼容：`daemon-events/*.jsonl` 的 `{seq,channel,type,data}` 帧格式不变，旧日志可被新进程恢复。

### WP21-AC18 配对码 → 会话 cookie
- 场景：浏览器打开配对链接、API 用 token、错码、过期码、重复用码、篡改 cookie、跨源。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(web_pairing)'`（`tests/web_auth.rs`）。
- 通过判据：
  - 启动后 stderr 与状态文件各出现一次 `Pairing code: <22 字符 base64url>`（16 字节）；码 5 分钟后失效（注入 TTL 50ms 测试）。
  - `GET /auth/connect/<code>`（`Accept: text/html`）→ 302 到 `/`，`Set-Cookie: kiana_session_<port>=<expires>.<sig>; HttpOnly; SameSite=Lax; Max-Age=2592000; Path=/`。
  - 同一码第二次使用 → 401；错码 → 401；过期码 → 401。
  - 带 cookie 且 `Origin == http://127.0.0.1:<port>` 访问 `/events` → 200；`Origin: http://evil.example` → 403。
  - 篡改 cookie 的 `sig` 任意一字节 → 401；把 `expires` 改成过去 → 401；`expires` 不是安全整数（超 `2^53`）→ 401。
  - `Authorization: Bearer <token>` 仍可用（API 客户端不受影响）。
- 反例：cookie 名端口与监听端口不一致的旧 cookie → 401（不会跨实例复用）。
- 兼容：`?token=` 查询参数仍被接受（现状 `authorized()` 行为保留），但记录一条 stderr 弃用告警。

### WP21-AC19 拒绝通配与非回环绑定
- 场景：`--serve-addr 0.0.0.0:0`、`[::]:0`、非回环具体 IP、`127.0.0.1:0`。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(serve_bind_guard)'`（`tests/host_security.rs`）。
- 通过判据：
  - `kiana --serve --serve-addr 0.0.0.0:0` → 退出码 1，stderr 恰含 `Error: refusing to bind non-loopback address 0.0.0.0:0; pass --serve-allow-remote with --serve-token to override`，且不监听任何端口。
  - `[::]:0` 同上（`IsWildcard` 判定覆盖 IPv6）。
  - `--serve-addr 192.168.1.5:0`（非回环具体 IP）→ 同上。
  - `--serve-allow-remote` 但没给 `--serve-token` → 退出码 1，stderr 含 `--serve-allow-remote requires --serve-token`。
  - `--serve-allow-remote --serve-token t --serve-addr 0.0.0.0:0` → 启动成功，`/healthz` 返回 200。
  - `127.0.0.1:0` / `[::1]:0` → 正常启动。
- 反例：通配拒绝发生在 bind **之前**（不产生「先监听再关闭」的时间窗）。
- 兼容：不传 `--serve-addr` 时默认 `127.0.0.1:0` 行为不变。

### WP21-AC20 daemon 上的审批卡往返
- 场景：浏览器订阅 SSE 后收到审批卡，用 `POST /rpc` 回答。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(daemon_permission_card_e2e)'`。
- 通过判据：`--serve-allow-writes` 下 SSE 收到 `permission_card` 帧（`id` 为 `srv-<n>`）；`POST /rpc` 发 `respond_ui` → 工具执行；不回答则 TTL 到期后 SSE 收到 `ui.cancelled`。默认（无 `--serve-allow-writes`）下 `respond_ui` → 403 `E_WRITES_DISABLED`，且 pending 保持（浏览器可在开启写后重试）。
- 反例：两个 SSE 客户端同时收到同一张卡，先回答者生效，后回答者 `E_UI_REQUEST_GONE`、`data.reason=="already_decided"`。
- 兼容：stdio host 与 daemon 共用同一个 `UiBroker` 与同一份错误码。

### WP21-AC21 `kiana-host` 二进制与 stdout 纪律
- 场景：`kiana-host` 与 `kiana --mode host` 等价；stdout 只有协议行。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(kiana_host_stdout_is_protocol_only)'`。
- 通过判据：
  - `cargo build -p kiana-coding-agent` 产出 `kiana-host`；`kiana-host --help` 退出 0 且 stdout 含 `--mode host` 说明之外的 host 参数（`--session`、`--cwd` 若引入）。
  - 喂入 `hello` + `sessions.list` + `shutdown`，stdout 的每一行都能被 `Envelope::parse` 解析（零解析失败），stderr 含启动日志；把 stdout 重定向到文件后 `wc -l` 等于响应帧数。
  - `kiana --mode host` 与 `kiana-host` 对同一输入的 stdout 逐字节相等。
  - `kiana-host --serve` → 退出码 1，stderr 含 `Error: --serve 与 host 模式互斥`。
  - `Mode::parse("host")` 返回 `Some(Mode::Host)`，`as_str()=="host"`；`resolve_app_mode` 在 `--mode host` 时优先于 `--print` 与 TTY 探测。
- 反例：扩展加载告警、模型回退提示不得出现在 stdout（走 stderr）。
- 兼容：`kiana` / `kiana-rpc` 两个入口的行为与退出码不变。

### WP21-AC22 向后兼容
- 场景：升级后旧客户端与旧数据继续工作。
- 验证：`cargo nextest run -p kiana-rpc-print --test rpc_dispatch_parity`；`cargo nextest run -p kiana-rpc-print --test rpc_ui_parity`；`cargo nextest run -p kiana-rpc-print -E 'test(command_types_cover_33_literals)'`；`cargo test -p kiana-coding-agent --test product_e2e -- --test-threads=2 e2e_c_rpc_approval`（与 gate-check 的 `--test-threads=2` 一致）。
- 通过判据：33 条 RPC 命令仍全部可用且响应字节不变；`extension_ui_response` 仍能解析出结果；旧会话文件可被 `sessions.list/get/messages` 读出；旧 `daemon-events` 日志可被 daemon 恢复；`e2e_c` 仍观察到 permission select（因为 RPC 模式没改）。
- 反例：新增 `--mode host` 不改变 `Mode::parse` 对 `"rpc"`/`"json"`/`"text"` 的返回值；`--serve` 的既有默认（token 必生成、stderr 三行提示）不变（新增行只追加在末尾，旧行文本不改）。
- 兼容：`crates/kiana-rpc-print/tests/export_surface.rs` **确实锁定了** crate 根公开导出清单（18 个名字）与 `index` 模块清单（13 个名字），新增 `host` 模块需同步该清单（只增不改）。回滚：旧二进制不认识 `host-events/` 与 `protocol/`，二者均为纯新增路径，旧版本不读取也不改写；`daemon-events/` 旧行不重写。新二进制写下的新键序 `daemon-events` 行仍可被旧版本按 JSON 读取（旧版本不按字节比较日志）。

### WP21-AC23 关闭语义
- 场景：`shutdown` 方法、stdin EOF（空闲/轮次进行中/有 pending 审批）、SIGTERM、SIGINT。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(host_shutdown)'`。
- 通过判据：
  - `shutdown` → 回 `{ok:true}` 后 flush，退出码 0；退出前 `AgentSessionRuntime::dispose()` 被调用（SessionEnd hook 触发，stderr 有 `host disposing` 一行）。
  - stdin EOF 且空闲 → 5s 内退出 0。
  - stdin EOF 且轮次进行中 → 取消 `CancellationToken`，5s 内退出 0。
  - stdin EOF 且有 pending 审批 → 先发 `ui.cancelled`（`reason:"shutdown"`）再退出 0。
  - SIGTERM → 143（与 `kiana-rpc` 的 `RunSignal::Term` 一致，`rpc_mode.rs:580-594`）；SIGINT → 130 是**本 WP 新增的自选语义**（现状 `kiana-rpc` 的 `RunSignal` 只有 Term/Hup，不处理 SIGINT；daemon 的 `tokio::signal::ctrl_c` 分支返回退出码 0）——host 要显式用 `SignalKind::interrupt` 映射 130，并由测试锁定。
  - 退出前 stdout 的最后一个字节是 `\n`（不写半行）。
- 反例：dispose 卡住超过 30s → 进程写 stderr `host shutdown watchdog fired` 并 `exit(1)`（codex 45s watchdog 的缩短版，可注入缩短）。
- 兼容：`kiana-rpc` 的 EOF/SIGTERM 退出码语义不变。

### WP21-AC24 安全不变量
- 场景：静态扫描 + 运行时断言。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(web_security_invariants)'`；静态门禁 `rg -n 'Access-Control-Allow-Origin: \*' crates/kiana-rpc-print/src/` 必须为空；`rg -n 'Access-Control-Allow-Origin' crates/kiana-rpc-print/src/` 的每条命中都必须由测试断言其值是白名单内的精确 Origin（不接受「人工复核」作为通过条件）。
- 通过判据：
  - 代码里不存在 `Access-Control-Allow-Origin: *`；预检只回同源 `Origin`。
  - 所有 token/cookie 比较走常量时间函数（`constant_time_eq` 或新增的等长比较）；`rg -n '== *expected|expected *==' crates/kiana-rpc-print/src/host/web_auth.rs` 为空。
  - 协议帧、stderr 日志、错误 message 中不出现 bearer token 原文、会话 cookie 原文、配对码原文（用启动时注入的哨兵值在整段输出里搜索，0 命中）；配对码只在启动时打印一次。
  - 错误响应的 `message` 对 `E_INTERNAL` 固定为 `"internal error"`，细节只进 stderr（opencode `rpc.ts` 的 defect 不回声）。
- 反例：`--serve-token` 传入的 token 也不得出现在 `hello` 结果里。
- 兼容：`constant_time_eq`（`daemon.rs:341`）复用，不另写一份。

### WP21-AC25 并发与背压
- 场景：慢客户端、多客户端同时订阅、大量事件。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(host_backpressure)'`。
- 通过判据：
  - 订阅者读得慢（每 100ms 读 1 帧）时，主会话的 turn 完成时间不受影响（< 基线 + 500ms）；慢订阅者最终收到 `E_SUBSCRIBER_LAGGED`（服务端主动断流）或完整的连续序列，二选一且可观测。
  - 两个客户端同时订阅，各自 `seq` 序列独立完整（广播，不竞争）。
  - 64 个在途请求后第 65 个 → `E_BUSY`（`retryable:true`）；前 64 个正常完成。
  - 10k 条事件压入 durable 日志，`sessions.subscribe{since:0}` 补放不丢帧（或按 `E_SEQ_GAP` 明确报缺口，不得静默跳过）。
- 反例：慢客户端不得阻塞写线程（写队列满时先降级为断流，不无条件 `await`）。
- 兼容：现有 SSE/WS 的 `MAX_AHEAD` 与 gap 语义沿用。

### WP21-AC26 DoD：文档与全量门禁
- 场景：合入前的最终检查。
- 验证：按下述命令逐条执行并保留输出。
- 通过判据：
  1. 本 WP 全部 AC 通过。
  2. `cargo nextest run -p kiana-rpc-print` 0 failed；`cargo nextest run -p kiana-coding-agent` 0 failed（已知 flake 重试两次并记录，`FLAKY` 需在 PR 说明中确认）。
  3. `cargo clippy -p kiana-rpc-print -p kiana-coding-agent --all-targets` 无新增 warning。
  4. `cargo fmt --check -p kiana-rpc-print -p kiana-coding-agent` 通过（**只允许 `--check`**）。
  5. `python3 scripts/comment_audit.py` 通过。
  6. 文档更新：`ARCHITECTURE.md`（§4 新增「控制面协议 v1」小节：信封、方法表位置、字节规则；§5 模块树加 `kiana-rpc-print/src/host/`；附录 A 注明「无新增依赖」）；新增 `protocol/PROTOCOL.md`（人读版，方法表由 `manifest.json` 派生）；新增 `docs/guide/host-protocol.md`（`kiana-host` 与 `--serve` 用法、安全默认）；`docs/GLOSSARY.md` 加 `sidecar`/`envelope`/`seq`/`pairing code`；`CLAUDE.md` 的「5 个二进制目标」改为 6 并列出 `kiana-host`。
  7. `.github/workflows/gate-check.yml` 的 `verify` job 新增「Protocol schema is in sync」步骤：`cargo nextest run -p kiana-rpc-print -E 'test(protocol_manifest_matches_committed_files) or test(protocol_methods_have_fixtures)'` 后接 `git diff --exit-code -- protocol/`。
- 反例：`protocol/` 有未提交改动时 CI 失败并打印 diff。
- 兼容：gate record 的 G0 命令串同步追加协议 schema 步骤（`scripts/write_gate_record.py --command`）。

## 任务切片

> 每个切片 ≤2 天；「可抄」栏给出可直接对照的文件与行号；「落点」是 Kiana 目标文件。

### S1 信封、方法表、manifest 生成与 CI 锁（2 天）
- 目标：`Envelope` 三类帧 + 错误分类 + `MethodSpec` 表 + `render_manifest_json()`/`render_typescript()` + fixture 框架 + CI 步骤。
- 可抄：`codex/codex-rs/app-server-protocol/src/rpc.rs:1-3,15-22,44-90`；`codex/codex-rs/app-server-protocol/src/schema_fixtures.rs:28-45`；`codex/codex-rs/app-server-protocol/src/schema_fixtures_tests.rs:18-45,101`。
- 落点：`crates/kiana-rpc-print/src/host/{mod,envelope,methods,manifest}.rs`；`protocol/{manifest.json,protocol.d.ts,PROTOCOL.md}`；`crates/kiana-rpc-print/tests/{protocol_schema.rs,fixtures/protocol/*}`；`.github/workflows/gate-check.yml`。
- AC：AC01、AC03、AC04（AC03/AC04 里涉及 hello 握手判定的行在 S2 落地后复跑；AC05 的进程级 golden 依赖 S3-S6 的方法面，归 S8）。
- 前置：无。`insta` 需加到 `crates/kiana-rpc-print/Cargo.toml` 的 `[dev-dependencies]`（workspace 已有，非新依赖）。

### S2 握手与生命周期（1.5 天）
- 目标：`hello`/`shutdown`、`HostTransport` 抽象、stdio 读写线程、shutdown watchdog、错误码表补全。
- 可抄：`codex/codex-rs/app-server-protocol/src/protocol/common.rs:531`、`protocol/v1.rs:29-46,78-92`；`codex/codex-rs/app-server-transport/src/transport/stdio.rs:120-230`；`ClaudeCode/src/server/directConnectManager.ts:89-96`。
- 落点：`host/{context,dispatch,stdio}.rs`。
- AC：AC02、AC23（stdio 部分）。
- 前置：S1。

### S3 Host 事件流：seq / 补放 / 崩溃恢复（2 天）
- 目标：v1 事件帧 + durable JSONL（`host-events/`）+ `sessions.subscribe` + `E_SEQ_GAP` + 尾部半行容错。
- 可抄：`crates/kiana-rpc-print/src/event_feed.rs:44-54`（结构）；`opencode/packages/server/src/handlers/event.ts:11-34`、`event-feed.ts:35-78`（首帧/心跳/溢出失败）。
- 落点：`host/event_stream.rs`；`host/methods.rs`（subscribe/unsubscribe）。
- AC：AC07、AC08、AC25。
- 前置：S2。

### S4 会话只读面（2 天）
- 目标：`HostContext` + `FakeHost` + `sessions.list/get/messages`（header 扫描、时间排序、游标）。
- 可抄：`goose/crates/goose/src/acp/server/list_sessions.rs:182-235`（游标）；`crates/kiana-session-core/src/session_manager.rs:119,838`（只用 header）。
- 落点：`host/context.rs`、`host/methods.rs`。
- AC：AC06。
- 前置：S2。

### S5 prompt 流式、取消与幂等（2 天）
- 目标：`sessions.prompt/interrupt`、`clientMessageId` 去重、`E_TURN_IN_PROGRESS`、lease 冲突映射。
- 可抄：`ClaudeCode/src/bridge/bridgeMessaging.ts:132-175`（入口先判 `control_response` 再分流；注意源实现按消息 UUID 去重，不是 request_id）；`crates/kiana-rpc-print/src/rpc_mode.rs:2879`（大栈响应）。
- 落点：`host/{dispatch,context}.rs`、`host/stdio.rs`。
- AC：AC09；AC25 的在途上限。
- 前置：S3、S4。

### S6 UI broker、审批卡与 respond_ui（2 天）
- 目标：`UiBroker`（pending/TTL/first-wins）、`permission_card`、`ui.request`、`respond_ui`、旧 `extension_ui_response` 兼容、`HostUiContext`。
- 可抄：`ClaudeCode/src/hooks/useReplBridge.tsx:576-582` + `ClaudeCode/src/hooks/toolPermission/handlers/interactiveHandler.ts:256-265`（first-wins guard 的真正实现；`bridgePermissionCallbacks.ts` 只有类型）；`crates/kiana-rpc-print/src/rpc_mode.rs:2224-2320`；`crates/kiana-ext-api/src/ui.rs:113,247,565-640`；`crates/kiana-session/src/agent_session/approval.rs:160-200`。
- 落点：`host/broker.rs`、`host/ui_context.rs`、`host/methods.rs`。
- AC：AC10、AC11、AC12。
- 前置：S5；`HostUiContext` 必须在 `AgentSession` 构造时注入（与 `RpcUiContext` 同一注入点）。

### S7 config / work / auth 方法（1.5 天）
- 目标：`config.get/list/set/reload` + `config.changed`、`work.list/get`、`auth.status`。
- 可抄：`crates/kiana-config/src/settings/{mod.rs:1348-1512,layers.rs:588-618}`、`crates/kiana-config/src/auth/storage.rs:189-239`；无外部可抄源的部分自写。
- 落点：`host/{config_api,work_api,auth_api}.rs`、`host/methods.rs`。
- AC：AC13、AC14、AC15。
- 前置：S4；WP01（合并结果与 origins）、WP03（`config set` 与热加载）、WP18（auth 存储）。

### S8 `kiana-host` 二进制与 host 模式（2 天）
- 目标：`Mode::Host`/`AppMode::Host`、`host_mode.rs`、`[[bin]] kiana-host`、stdout 纪律、`--serve` 互斥。
- 可抄：`crates/kiana-coding-agent/src/bin/kiana-rpc.rs`（骨架逐段）；`crates/kiana-coding-agent/src/app.rs:893-920`（dispatch）；`crates/kiana-rpc-print/tests/stdout_cleanliness.rs`（测试形态）。
- 落点：`crates/kiana-coding-agent/src/bin/kiana-host.rs`、`src/host_mode.rs`、`src/cli/args.rs:57`、`src/app.rs:897,913,1103-1119`、`Cargo.toml:45-51`。
- AC：AC05、AC21、AC23；AC02 的进程级复核。
- 前置：S2-S7。

### S9 daemon 写入口（2 天）
- 目标：`POST /rpc`、`--serve-allow-writes`、读白名单、413/415/403、GET 回归 golden、daemon 上的审批卡。
- 可抄：`opencode/packages/server/src/handlers/rpc.ts:7-30`；`crates/kiana-rpc-print/src/daemon.rs:146-200`（现有路由结构）。
- 落点：`crates/kiana-rpc-print/src/host/daemon_rpc.rs`、`daemon.rs`、`crates/kiana-coding-agent/src/app.rs:2751-2820`、`cli/args.rs:239-243`。
- AC：AC16、AC17、AC20。
- 前置：S5、S6。

### S10 本地 Web 安全（2 天）
- 目标：配对码 + 会话 cookie + Origin/Host 校验 + 通配绑定拒绝 + 安全不变量。
- 可抄：`opencode/packages/server/src/{pairing.ts:7,25,auth.ts:16,40-60,cors.ts:11-30}`、`handlers/server.ts:20-58`、`middleware/authorization.ts:13,38-70`；`codex/codex-rs/app-server-transport/src/transport/websocket.rs:99-115,167`、`websocket-auth/src/lib.rs:279-300`。
- 落点：`host/web_auth.rs`、`daemon.rs`、`cli/args.rs`（`--serve-allow-remote`）、`app.rs`（bind 前 guard）。
- AC：AC18、AC19、AC24。
- 前置：S9。

### S11 兼容、文档与全量门禁（1 天）
- 目标：AC22 回归、AC26 文档与 CI、flake 记录。
- 可抄：无（自写）。
- 落点：`ARCHITECTURE.md`、`protocol/PROTOCOL.md`、`docs/guide/host-protocol.md`、`docs/GLOSSARY.md`、`CLAUDE.md`、`.github/workflows/gate-check.yml`。
- AC：AC22、AC26。
- 前置：S1-S10。

## 依赖与开放问题

### 依赖

- **WP01（配置单一来源）**：`config.get/list` 读的是合并后的单一真源与 `origins()`；若 WP01 把层名或 `MergedConfig` API 改名，S7 与 AC14 的 `origin` 取值域按 WP01 为准。
- **WP02（CLI 配置与 profiles）**：`--serve-allow-writes`、`--serve-allow-remote`、`--mode host` 三个参数挂在哪个解析层由 WP02 的顶层路由决定；本 WP 不改 `parse_args` 的整体结构，只按现有 if-chain 追加分支。
- **WP03（配置诊断与热加载）**：`config.set` 的原子写、指纹冲突、250ms 防抖与 `config.changed` 事件直接复用 WP03；若 WP03 未先落，S7 只实现 `config.get/list/reload`，`config.set` 先只支持「读取当前值并返回 `E_UNSUPPORTED_KEY` 的显式拒绝」，在 PR 中标注待 WP03 解锁。
- **WP04（权限规则）**：`permission_card.alwaysScopes` 的取值与「写回哪个作用域」的语义必须与 WP04 的规则解析一致；本 WP 只做投影，不重新裁决。
- **WP07（项目信任）**：host 模式的 cwd 可能是未受信仓库；信任提示的形态与 headless 行为按 WP07。v1 在未受信目录下 `sessions.prompt` 返回 `E_PROJECT_UNTRUSTED` 并带 `data.cwd`，不自动放行。
- **WP12（Work/多代理）**：`work.list/get` 的数据来自 WP12 的 `WorkEventSink` 与审批账本；`work.event` 的载荷形状以 WP12 的投影为准。
- **WP13（headless/SDK 契约）**：`sessions.messages` 与 `--output-format json` 的消息投影必须同源；若 WP13 定义了自己的 wire 消息类型，v1 直接复用它，不另造一套。
- **WP14（会话）**：`sessions.list` 的字段（title/messageCount/parentId）与 `kiana sessions list --json` 对齐；`host-events/` 是否纳入 retention 由 WP14 的 GC 白名单决定。
- **WP18（模型与认证）**：`auth.status` 的字段与 keyring 后端能力对齐；`auth.login.*` 在 WP18 落地后作为 v1.x 追加（`since:2` 的 manifest 字段预留）。
- **下游**：WP22 消费 `protocol.d.ts` 与 `kiana-host`；WP23 在本 WP 的 `v1` 上做协议演进（多客户端/多窗口）；WP24 的 `work.*` 写方法需要本 WP 的写白名单机制先就位。

### 开放问题

1. **`protocol/` 放仓库根还是 crate 内**：本 WP 取仓库根（`protocol/`），便于 WP22 的 TS 工程直接引用；若仓库规范要求产物跟 crate 走，改为 `crates/kiana-rpc-print/protocol/` 并同步 CI 的 `git diff` 路径。
2. **`protocol.d.ts` 是否要求 TS 类型检查通过**：本 WP 只做字节快照，不引入 `tsc` 到 CI（避免 Node 工具链进 Rust 仓库）。WP22 若需要，可在桌面端加一条 `tsc --noEmit`。
3. **daemon 会话 cookie 的 TTL 与刷新**：取 opencode 的 30 天且不刷新（简单、可预测）。是否需要滑动续期（每次请求续 30 天）待产品决定。
4. **配对码的交付通道**：当前设计是 stderr 一行 + 状态文件（`<agent_dir>/daemon/<addr>.json`）；无头 CI 场景是否需要 `--serve-pairing-code-file` 或环境变量 `KIANA_PAIRING_CODE`？v1 只做 stderr + 状态文件。
5. **`--serve-allow-remote` 是否必须配套 TLS**：v1 明确「无 TLS，远程绑定只用于受信内网 + token」，文档需写明风险。若要求 TLS，需要新增依赖（rustls 系列），属于依赖变更，需单独立项。
6. **`kiana-host` 的参数面**：v1 只加 `--cwd`（若已有则复用）。是否需要一个「一次只服务一个会话、由 `sessions.open` 切换」之外的「每个工作区一个进程」约定，交 WP22 确认（本 WP 已按后者设计，跨 cwd `E_CWD_MISMATCH` 是 host 层策略，见「明确不做」）。
7. **`sessions.prompt` 的 `images` 载荷**：是否允许 base64 data URL（体积大、走 8 MiB 行上限）还是必须给文件路径？v1 只接受路径（`{"path":"/abs/x.png"}`），base64 留给 v1.x。
8. **`work.get.receipts` 的字段**：依赖 WP24 的审计导出格式；v1 先返回 `[]` 并在 manifest 里标 `unstable: true`，WP24 落地后转正。
9. **`config.set` 的完整白名单**：v1 只有 `model`/`thinkingLevel`/`permissions.mode` 三项；是否要在 WP03 之后扩到「schema 里所有标量键」需要 WP01/WP03 先给出「可写键」元数据。
10. **`host-events` 的保留与清理**：目前 append-only 无上限。是否纳入 WP14 的 retention（按大小/天数）或跟随会话删除，需与 WP14 对齐；v1 先不做自动清理，文档标注。
11. **`ui.request` 的 `timeoutMs` 由谁决定**：扩展传的 `opts.timeout` 与 host 的默认 TTL 谁优先？v1 取「扩展给的 timeout 优先，缺省用 600_000」。
12. **协议错误码是否需要稳定编号**：v1 只用字符串码（`E_*`），不做数值编号。若桌面端需要按数值分支，再在 `manifest.json` 里加 `code:number`（`since:2`）。
