# WP22 桌面端 Tauri 2 MVP：工作区选择、会话侧栏、流式对话、工具卡片、内联审批、停止、模型/思考/权限设置、只读 Work 视图；sidecar 生命周期；macOS arm64 / Windows x64 / Ubuntu deb 打包

> 执行者：codex（gpt-6.2-sol）。本方案的用法是「按切片找能抄的代码抄进落点，然后跑验收命令」。
> 本版（2026-11-25）把上一稿的 28 条 AC 重排为 31 条并新增 3 条 MVP 补强（AC32–AC34，共 34 条），并逐条对照当前分支源码更正了旧稿中与实现不符的断言（33→36 条命令、响应键 `choice`、`work.graph` 命令、`list_all_in` 语义、`created`/`modified` 可为 `NaN`、`set_thinking_level` 钳制、`extension_ui_response` 消费语义等）。行号均已实测。
>
> 硬规矩先记住：
> 1. **不许改** `/home/ctyun/code/kiana` 之外的任何东西；`reference_project/` 只读。抄代码 = 复制到 Kiana 落点后按「改造要点」改，不是在原地改。来源是否禁抄不作为筛选条件（用户已明确所有参考项目都能抄，含 ClaudeCode）；但抄来的文件仍要按 §可抄来源 写来源头与 THIRD_PARTY 记录。
> 2. 凡是**写盘 / 进协议流 / 给模型看**的 JSON，一律走 `kiana-json`（`stringify` / `stringify_pretty` / `format_js_number` / `sort_js_keys` / `normalize_numbers`），禁止 `serde_json::to_string` 直接落盘或上线。`kiana-rpc-print` 的协议行必须经 `serialize_wire_line`；`HostLink` 写往 sidecar stdin 的请求行也必须用 `kiana_json::stringify` 生成。Tauri IPC 只传 `String`，前端不接触 Rust 结构体。
> 3. 只能 `cargo fmt --check`，**禁止** `cargo fmt` 改文件；禁止升级任何依赖版本；禁止把 tauri crate 加进根 workspace。**不新增第三方 Rust crate**：`kiana-desktop-core` 只用根 `Cargo.toml` 已 pin 的 `tokio`/`tokio-util`/`libc`/`windows-sys`/`tempfile`/`thiserror`/`serde_json`（仅作 `Value` 容器），以及根 workspace 已有成员 `kiana-json`、`kiana-core`、`kiana-session-core` 的路径依赖；**禁止**依赖 `kiana-session`（Work 数据只经 `work.graph` RPC 获取，不直读账本）。tauri/npm 依赖只存在于独立的 `desktop/` workspace 与 `desktop/ui/package-lock.json`。
> 4. **根 workspace 的 `tokio` 没有 `test-util`**（`Cargo.toml:128` 未开），测试里**禁止** `tokio::time::pause()` / `advance()`。需要时钟的地方注入 trait（`Sleeper`/`Clock`），进程级用例用真实短 sleep（≤1 s）。
> 5. **审批卡 `args` 可能含 secret**：只允许交给 UI 渲染。不得写进 `AgentSessionEvent`、日志、stderr、`host://event`、崩溃报告或测试快照。stderr 的非法选择提示只允许打印 `choice`/`scope` 字面量。
>
> 先读（按顺序，只读需要的部分）：
> - `docs/implementation/kiana-v1/ADR-016-PORT-COMPLETE-OWN-PRODUCT.md`、`ARCHITECTURE.md` §4（共享约定）、§5（模块树）、附录 A（pin 表）
> - `/tmp/kplan/feature-gap/24-desktop-gui.md`（本包的需求来源清单）
> - 本方案 §现状（证据）里点到的每个文件，行号已核实，可直接跳转
> - 注意：`agent_session` 已拆成目录模块 `crates/kiana-session/src/agent_session/`，旧的 `agent_session.rs` 行号全部作废

---

## 目标与范围（含明确不做的内容）

### 交付物

一个可安装、可用的桌面客户端，三平台产物：

| 平台 | 产物 | 验收 |
|---|---|---|
| macOS arm64 | `.app` + `.dmg` | 打包机手动 + 脚本断言（AC30） |
| Windows x64 | NSIS `.exe` 安装包 | 打包机手动 + 脚本断言（AC30） |
| Ubuntu（x64） | `.deb` | `dpkg-deb -c` 断言（AC30） |

功能面（MVP，只做这些）：

1. **工作区选择**：目录选择器（Tauri dialog 插件）、最近工作区列表（最多 10 个）、工作区合法性校验。**不做信任状态展示**（信任决策要跑扩展 `project_trust` handler + 信任存储，`kiana-rpc` 当前根本没有接线，归 WP07）。
2. **会话侧栏**：按当前工作区列出会话（名称、时间、消息数），点击恢复，新建会话。数据来自 `kiana-session-core::session_manager::list_all_in`（见 §3）。
3. **流式对话**：prompt → 增量文本 → 工具调用 → 结束；transcript 虚拟滚动；输入框 Cmd/Ctrl+Enter 发送。
4. **工具卡片**：bash / read / write / edit / task（子代理）五类卡片，输出折叠，diff 视图（只读展示）。
5. **内联审批**：一次审批一张卡（底部 dock），三选项：Allow once / Always allow（作用域）/ Reject（可填原因）；Escape = 拒绝（fail-closed）。宿主侧新增 `permission_card` UI 方法，默认关闭。
6. **停止**：abort 当前回合；停止按钮与发送按钮同位互斥；流式中途 sidecar 崩溃可自动重启并回到同一会话。
7. **设置**：模型、思考级别、权限模式三项，运行期生效；权限模式经新命令 `get_permission_mode` / `set_permission_mode`，不落盘。
8. **只读 Work 视图**：当前工作区所有父会话的 Work 图列表 + 详情（节点、状态、生命周期），数据来自新命令 `work.graph`，**没有任何写操作**。
9. **sidecar 生命周期**：拉起 `kiana-rpc` 子进程（stdio JSONL），就绪握手、崩溃重启（≤3 次，250/500/1000 ms 退避）、幂等停止、日志轮转（8 MiB × 3）、失败时给出结构化错误与最后 16 KiB stderr。
10. **宿主协议最小增补**（落在 `kiana-rpc-print`）：`permission_card` UI 方法（环境变量默认关闭）、`set_permission_mode` / `get_permission_mode` / `work.graph` 三条命令（33 → 36）。
11. **无 UI 冒烟路径**：应用二进制 `--smoke` 在 Tauri builder 初始化之前处理，CI/打包机无显示环境也能跑（AC27）。

### 明确不做（本包写进 PR 描述，防止 codex 自由发挥）

- **不做 Web 版 / 远程连接 / 多客户端**：不开 TCP 监听，`crates/kiana-rpc-print/src/daemon.rs` 一行不改。
- **不做多窗口、多标签、Artifacts 面板、浏览器预览、图片粘贴、语音输入、PTY 终端、CodeMirror**。
- **不做 Work 的接受/拒绝/验证/派发**：Work 视图严格只读（AC25 会把这条锁成测试）。
- **不做设置持久化**：桌面的模型/思考/权限三项只作用于当前 sidecar 进程；持久化归 WP01/WP03 的 `kiana config set`。桌面自己只持久化窗口尺寸、最近工作区、上次会话（`desktop.json` v1，含 v0 迁移，见 AC26）。
- **不做自动更新、签名、公证**：`tauri-plugin-updater` 不接；macOS 产物未公证，README 注明「首次打开需右键→打开」。
- **不做会话检查点/回滚 UI**（WP14）、不做 MCP/插件/记忆管理页（WP23）、不做登录流程 UI（WP18）。
- **不引入 pnpm / bun**：本机只有 `npm 11.20.0`（`node v26.12.1`），前端用 npm + `package-lock.json`。
- **不改 `kiana-session`**：`continuity.rs:254` 的 `work_dir()` 保持私有，不因本包改可见性；Work 数据一律走 `work.graph`。
- **不把前端产物提交进仓库**：`desktop/ui/dist`、`node_modules`、`desktop/target`（独立 workspace 的构建目录，不是 `desktop/src-tauri/target/`）、`desktop/src-tauri/binaries/`（staged sidecar）进 `.gitignore`（当前 `.gitignore` 只有 `/dist/` 一条，见 §8）。

### 固定落点（别改路径，AC 依赖它们）

```
crates/kiana-desktop-core/            新增，根 workspace 第 33 个成员，纯 Rust，无 tauri、无 kiana-session
  Cargo.toml
  src/lib.rs
  src/host_link.rs                    stdio JSONL 客户端（进程内，不经 tauri）
  src/sidecar.rs                      spawn/readiness/monitor/restart/stop/logs
  src/protocol.rs                     extension_ui_response 校验、RPC 请求/响应类型、状态投影
  src/sessions.rs                     会话目录扫描（复用 list_all_in）
  src/desktop_state.rs                desktop.json v1 读写（kiana-json）
  src/workspace.rs                    工作区校验与最近列表（纯函数）
  src/work_snapshot.rs                work.graph 响应的工作区投影（纯函数，只吃 Value）
  tests/{sessions_scan,desktop_state,workspace,work_snapshot,logs,ipc_contract}.rs
desktop/                              新增，独立 cargo workspace（根 Cargo.toml exclude）
  Cargo.toml                          [workspace] members = ["src-tauri"]；tauri 依赖在此 pin
  src-tauri/Cargo.toml                package kiana-desktop
  src-tauri/src/main.rs               tauri builder + 8 个 invoke 命令 + --smoke 分支
  src-tauri/tauri.conf.json
  src-tauri/build.rs                  COMMANDS 常量清单
  src-tauri/capabilities/default.json
  scripts/stage-sidecar.sh
  scripts/headless-smoke.sh
  scripts/smoke.sh
  ui/                                 Vite + React + TS（npm）
    src/components/{Transcript,Composer,ToolCard,PermissionCard,PermissionDock,SessionSidebar,SettingsPanel,WorkView,ConnectionBanner}.tsx
    src/components/__tests__/{PermissionCard,Composer,ToolCard,SessionSidebar,SettingsPanel,ConnectionBanner}.test.tsx
    src/state/{session-store,approval-machine,event-apply,queue-reducer}.ts
    src/state/__tests__/{event-apply,approval-machine,queue-reducer}.test.ts
    src/state/__fixtures__/events.jsonl
    src/state/__fixtures__/expected-state.json   手写金样（AC15），不是快照生成物
    src/work-readonly.test.ts
    scripts/assert-vitest.mjs
crates/kiana-ext-api/src/ui.rs         把默认 permission_card 提成 pub helper（AC05）
crates/kiana-rpc-print/src/rpc_types.rs     新命令/投影/请求字段（AC01、AC06）
crates/kiana-rpc-print/src/rpc_mode.rs      命令分发、UI 覆盖、facade 默认方法（AC01-AC09、AC23）
crates/kiana-rpc-print/Cargo.toml           加 kiana-permissions（workspace 内 path 依赖；facade 权限方法需要 PermissionMode 类型）
crates/kiana-coding-agent/tests/desktop_e2e.rs   进程级 e2e（复用 product_e2e 的 mock provider）
crates/kiana-coding-agent/Cargo.toml   [dev-dependencies] 增加 kiana-desktop-core（path）
desktop/ui/src/**                       前端落点（见上）
```

### WP22 需要的宿主协议 v0（WP21 拥有最终定义，本包只落最小子集）

WP21（控制面协议：kiana-host sidecar、stdio JSONL v1、`respond_ui`、`permission_card`、`sessions.*`、`work.*`）是这条路的正主。WP22 是它的第一个消费者，因此：

- 若 WP21 已合并 `permission_card` / `set_permission_mode` / `work.graph`，**S1/S2/S3/S9 的协议部分降级为对接**：只补快照与前端，不重复实现。判据：`grep -n "permission_card" crates/kiana-rpc-print/src/rpc_mode.rs` 有实现即跳过。
- 本包新增的线格式必须原样写进 `docs/implementation/kiana-desktop/PROTOCOL-WP22.md`，WP21 合并时以该文档为 v0 提案，schema 由 WP21 收口；前端只依赖 `protocol.ts` 里的类型，协议改版只改适配层。

**1）审批卡（新 UI 方法）**，仅当环境变量 `KIANA_RPC_PERMISSION_CARDS=1` 时发出；默认为关闭，走既有 3 段 `select` 回退（AC03 锁死）。

stdout（`type,id,method` 之后紧跟 `permission`，再是 `timeout`）：

```json
{"type":"extension_ui_request","id":"ui-1","method":"permission_card","permission":{"toolName":"bash","args":{"command":"ls"},"cwd":"/w","decisionReason":"default mode asks","alwaysScopes":["session","project"],"dangerous":false},"timeout":600000}
```

超时取 `KIANA_RPC_PERMISSION_CARD_TIMEOUT_MS`，缺省/非法值回落 `600000`；`RpcUiContext::dialog` 本身**没有默认超时**（`rpc_mode.rs:2244`），必须由 `permission_card` 覆盖显式传入。

stdin（复用现有 `RpcExtensionUIResponse` 的 `value` 字段，**不新增字段**）：

```json
{"type":"extension_ui_response","id":"ui-1","value":{"choice":"allow_once"}}
{"type":"extension_ui_response","id":"ui-1","value":{"choice":"allow_always","scope":"project"}}
{"type":"extension_ui_response","id":"ui-1","value":{"choice":"reject","reason":"不要动 .env"}}
```

`choice` 只允许 `allow_once` / `allow_always` / `reject`（**不是** `kind`；旧稿的 `kind` 作废）。`allow_always.scope` ∈ `session|local|project` 且必须出现在该请求的 `alwaysScopes` 里，否则视为非法；任何无法解析的 `value`（含缺键、`null`、未知 `choice`、越权 scope、`choice` 非字符串）一律按「UI 已关闭」处理 → `permission_card` 返回 `None` → 调用方 fail-closed 成 Reject，并在 stderr 打印且只打印一行 `kiana-rpc: invalid permission_card choice`。**不要为了容错去猜用户的意图。**

**2）权限模式与 Work 图命令（33 → 36，`ALL` 保持按线字面量字典序）**

```json
{"type":"set_permission_mode","id":"7","mode":"accept-edits"}
{"id":"7","type":"response","command":"set_permission_mode","success":true,"data":{"mode":"accept-edits","bypassDisabled":false,"permissionsDisabled":false}}
{"type":"get_permission_mode","id":"8"}
{"id":"8","type":"response","command":"get_permission_mode","success":true,"data":{"mode":"default","bypassDisabled":false,"permissionsDisabled":false}}
{"id":"9","type":"response","command":"get_permission_mode","success":true,"data":{"mode":null,"bypassDisabled":false,"permissionsDisabled":true}}
{"type":"work.graph","id":"10"}
{"id":"10","type":"response","command":"work.graph","success":true,"data":{"graphs":[],"skippedSessions":0}}
```

- `mode` 取值即 `kiana-permissions::PermissionMode::as_str()`：`read-only|workspace|default|accept-edits|bypass`。**严格按 `as_str()` 全等匹配**；不接受的别名（`bypass-permissions` 等）一律 `E_INVALID_MODE`——`PermissionMode::parse` 是宽松的，禁止拿它做 RPC 入口校验。
- `data` 的键序固定 `mode`、`bypassDisabled`、`permissionsDisabled`；`mode` 为 `null` 时也必须写出来。
- 非法/缺失/非字符串 `mode` → `success:false`、`error` 以 `E_INVALID_MODE:` 开头（后接原始值），进程不退出。
- `mode:"bypass"` 且 `permissions_disabled()==false` 但 `bypass_permissions_disabled()==true` → `success:false`、`error` 以 `E_BYPASS_DISABLED:` 开头。**必须在调用核心 `set_permission_mode` 之前自己检查**：核心的 `set_mode` 会把 bypass 静默钳成 `default`，不报错，桌面就不知道被降级了（`crates/kiana-session/src/agent_session/tool_policy.rs:263`）。
- settings 里 `permissions.mode:"off"`（显式关闭）时：`permissionsDisabled:true`，`get_permission_mode` 返回 `mode:null`；`set_permission_mode` 返回 `E_PERMISSIONS_DISABLED:`，**不要**调用核心——否则核心会新建一个默认策略引擎，把「关闭」偷偷变成「启用」（`permissions_api.rs:14`/`:31`）。
- 设置后**必须读回**：若 `permission_mode()` 与请求值不一致 → `success:false`、`error` 以 `E_MODE_NOT_APPLIED:` 开头。
- 只影响当前进程的会话，**不写 `settings.json`**（持久化归 WP03）；进程重启后回到 settings 的值。
- `work.graph`：`data` = `normalize_numbers(WorkGraphSet::to_json())`，键序 `graphs` 后 `skippedSessions`；空集必须写作 `{"graphs":[],"skippedSessions":0}`。连续性或 `continuity.work` 关闭时 `agent_session().work_graph_set_view()` 返回 `None`（`recovery_api.rs:244`）→ `success:false`、`error` 以 `E_WORK_DISABLED:` 开头；`refresh()` 本身出错（账本 IO）→ `success:false`、`error` 以 `E_WORK_GRAPH:` 开头（防御分支，不做进程级用例）。

**3）会话列表与 Work 投影不走线协议**

- 会话列表：`kiana-desktop-core::sessions::scan()` 调 `kiana-session-core::session_manager::list_all_in(session_dir, None, None)`（`session_manager.rs:5706`，async），目录路径复用 `get_default_session_dir_path(cwd, agent_dir)`（`:3186`，已 `pub`）。桌面-core 只把 `SessionInfo` 映射成 `SessionEntry`。WP21 合并 `sessions.*` 后替换为宿主调用。
- Work 投影：`work.graph` 返回的数据在 `kiana-desktop-core::work_snapshot` 里按当前工作区会话 id 过滤（`nodes[0].parentSessionId`），纯函数、只吃 `Value`、不读盘。这样 WP22 对线协议只加 1 个 UI 方法 + 3 条命令，冲突面最小。

### 环境前提（已核实）

- `node v26.12.1`、`npm 11.20.0`；无 pnpm。
- 根 `Cargo.toml`：`[workspace]` 在 `:1`，`resolver="3"` 在 `:2`，`members = [` 在 `:3`，成员条目 **`:4-35`（32 个）**，闭合 `]` 在 `:36`；`[workspace.package]` 在 `:38`，`[workspace.dependencies]` 在 `:54`。目前 **没有** `exclude`；本包加 `exclude = ["desktop"]`，成员数 32 → 33（`kiana-desktop-core`）。`desktop/` 是独立 cargo workspace，构建产物在 `desktop/target/`（不是 `desktop/src-tauri/target/`）。
- CI（`.github/workflows/gate-check.yml`）在 ubuntu-latest 跑 `cargo check --workspace --all-targets`（`:52`），**不装 webkit2gtk** → tauri 依赖绝不能进根 workspace；CI 只跑 `kiana-permissions`/`kiana-session`（`:56`）与 `product_e2e`（`:61`）。
- Linux 桌面构建本机需要 `libwebkit2gtk-4.1-dev`、`libgtk-3-dev`、`libayatana-appindicator3-dev`、`librsvg2-dev`；首次构建前写进 `docs/implementation/kiana-desktop/BUILD.md`。
- 根 `serde_json = "=1.0.154"`（`:90`）开了 `preserve_order` + `raw_value`，`Value` 的 map 保留插入顺序；但落盘/wire 仍必须走 `kiana-json`。

### Kiana 硬约束在本包的落法（自查清单）

| 约束 | 本包做法 | 违反判据 |
|---|---|---|
| JSON 走 `kiana-json` | `desktop.json` 用 `stringify_pretty(_,2)`；HostLink 请求行用 `kiana_json::stringify`；协议响应仍走 `serialize_wire_line`；Tauri IPC 只传 `String` | 出现 `serde_json::to_string` 写盘/写管道/回前端 |
| 单线程/`!Send` 状态 | 不改 `kiana-rpc-print` 的 `spawn_local`/`LocalSet` 结构；`desktop-core` 的 HostLink/Sidecar 全部 `Send`，不持 `Rc`/`RefCell`/rquickjs；会话状态只在 sidecar 进程内 | 为「复用」把 `RpcClient` 或会话搬进 Tauri runtime |
| 取消语义 | `dialog` 的 `CancellationToken` 原样传递；`stop()` 幂等并优先于重启；测试用 token 取消而非轮询 | 用超时轮询代替取消 |
| 依赖 | 不升级、不新增第三方；`desktop/` 独立 workspace 自己 pin tauri | 根 `Cargo.toml` 出现 tauri/新增 crate |
| 持久化格式 | 新增 `desktop.json` v1，带 v0→v1 迁移与回滚；`settings.json`/会话文件/Work 账本字节不改 | 改既有格式或写 settings |
| 测试离线 | 全部 `KIANA_OFFLINE=1`，进程测试不触网 | 测试里出现网络请求 |
| 无 `test-util` | 注入 `Sleeper`/`Clock`；进程测试真实短 sleep | 出现 `tokio::time::pause` |

---

## 现状（证据）

行号均为当前分支 `integration-hardening` 实测。

### 1. 桌面/前端：零

- 根 `Cargo.toml`（`[workspace]` `:1`、`resolver` `:2`、`members` `:4-35`、`[workspace.dependencies]` `:54`）无任何 tauri / wry / gtk 依赖；5 个 bin 中 `kiana-rpc` 在 `crates/kiana-coding-agent/src/bin/kiana-rpc.rs`。
- 仓库内唯一含 `tauri` 字样的符号是测试辅助 `crates/kiana-agent-core/tests/util/calculate.rs` 的 `tauri_block_on`，与本包无关。
- 没有 `desktop/`、没有前端工程、没有 `.tsx`。

### 2. 宿主协议：能直接用的（不要重写）

- `crates/kiana-rpc-print/src/rpc_types.rs:74` 的 doc 写「33 个命令」，`:32`/`:154`/`:156`/`:241`/`:526` 也有 33 计数；`:84` `enum RpcCommandType` 33 个变体，**顺序按 wire 字面量字典序**（doc 明说「顺序同 spec 附录 B 的字典序」）；`:159` `pub const ALL: [RpcCommandType; 33]`；`:196` `as_str`；`:262` 手写 `enum RpcCommand`（`#[serde(tag="type", rename_all="snake_case", rename_all_fields="camelCase")]`，id 为 `Option<String>` 且声明在最后）。新增命令必须同步 `ALL`/`as_str`/`RpcCommand` 分支/字典序位置，并改掉所有 33 计数（AC06 列出全部锚点）。
- `rpc_types.rs:533` `RpcResponse { id, kind(type), command, success, data, error, raw_line }`：`id` 声明在最前且 `skip_serializing_if=None`，**有 id 时线格式 id 在前**（`{"id":...,"type":"response",...}`）；`data:null` 与省略 `data` 是两种不同输出；测试 `response_preserves_null_and_empty_error`（`:1174`）锁了既有行。`RpcExtensionUIMethod` 在 `:699`，9 个方法；`RpcExtensionUIRequest` 在 `:807`，字段顺序 `type,id,method,title,options,message,placeholder,timeout,prefill,notifyType,statusKey,statusText,widgetKey,widgetLines,widgetPlacement,text`；`RpcExtensionUIResponse` 在 `:1036`，顺序 `{type,id,value,confirmed,cancelled}`，`value` 已能承载任意 JSON。`RpcSessionState` 在 `:659`，12 个字段（model/thinkingLevel/isStreaming/isCompacting/steeringMode/followUpMode/sessionFile/sessionId/sessionName/autoCompactionEnabled/messageCount/pendingMessageCount），**没有 `permissionMode`**。
- 现有测试：`command_types_cover_33_literals`（`:1106`）只断言 `len()==33` 与去重，**没有断言有序**；`command_serializes_id_last_and_omits_none`（`:1116`）；`command_field_renames_match_ts`；`response_preserves_null_and_empty_error`（`:1174`）；`extension_ui_request_key_order_per_method`（`:1193`）锁了 4 条方法行。新增 3 条命令后要改名/加断言（AC06）。
- `crates/kiana-rpc-print/src/rpc_mode.rs:1207` `handle_input_line`：解析失败 → 无 id 的 `command:"parse"` 错误响应；顶层 `null` → 不记录；**任何**对象只要 `type=="extension_ui_response"` 就进入分支，且**只有字符串 id 才会从 pending map 移除 sender 并投递，随后一律 return**；未知 id、重复 id、缺 id、非字符串 id 都被静默消费，**不会广播**。非对象（如 `42`）→ `Unknown command: undefined`。
- `rpc_mode.rs:1268` `handle_command` 的字符串分发；`steer`（`:1362`）/`follow_up`（`:1376`）用 `required_text_field(command,"message","text",...)`，**规范字段是 `message`**，空串也被接受；`work.approvals`（`:1392`）/`work.approve`（`:1406`）/`work.deny`（`:1419`）/`work.verify`（`:1438`）/`work.accept`（`:1451`）走前缀分发，**不在 `ALL` 里**；`abort`（`:1517`）恒 `success:true`；`clear_queue`（`:1522`）；`set_model`（`:1566`，未知模型错误 `Model not found: {}/{}`）；`set_thinking_level`（`:1619`）恒成功，`parse_thinking_level`（`:3289`）把未知/缺失/非字符串钳成 `off`；`switch_session`（`:1778`）要求字符串 `sessionPath`，否则 `text_field_type_error`（`:3113`），**不存在的路径会新建会话**。
- `rpc_mode.rs:2224` `struct RpcUiContext { io, pending }`；`:2244` `dialog()` 用 `Uuid::new_v4()` 生成 id、`PendingRequest` guard 保证取消时移除 pending、`(None,None) => receiver.await.ok()`（**没有默认超时**）；超时只在 `!=0 && !NaN` 时启用；`signal` 已取消时直接返回默认值。`impl ExtensionUiContext for RpcUiContext` 在 `:2427`（select/confirm/input/notify/on_terminal_input/set_status/set_working_message/set_working_visible/set_working_indicator/set_hidden_thinking_label/set_widget/editor_dialog），`permission_card` 走 trait 默认（`ui.rs:565`），默认实现**不能**被覆盖方法内部复用——必须先提成公开 helper（AC05）。`write_record` 在 `:2856`，`success_response` 在 `:3374`，`error_response` 在 `:3379`，`required_text_field` 在 `:3123`（不拒绝空串）。
- `crates/kiana-rpc-print/src/json_event.rs:153` `to_json_event`、`:244` `to_wire_value`、`:259` `serialize_wire_line`、`:270` `serialize_event_line`；`write_record` 走它们。
- 可复用的宿主积木：`crates/kiana-rpc-print/src/jsonl.rs:88` `JsonlLineReader`（严格 LF 分帧、剥一个尾随 `\r`、空行回调）、`:213` `finish()`（吐出无尾随换行的最后一段）、`:78` `serialize_json_line`、`:299` `pump_jsonl`；`crates/kiana-rpc-print/src/rpc_client.rs:425` `RpcClient`（spawn 当前 exe 并加 `--mode rpc`、supervisor 独占 `Child`、SIGTERM→1s→SIGKILL、stderr 收集、id→pending 配对），模块 doc（`:62-63`、`:423-424`）明确它用 `tokio::task::spawn_local`，**只能在 `LocalSet`/单线程 runtime 上 await**；`crates/kiana-core/src/child_process.rs:139` `SpawnOptions`、`:356` `spawn_process`（**同步**，返回 `io::Result<tokio::process::Child>`；Unix `detached`=`setsid()`，Windows `CREATE_NO_WINDOW`/`DETACHED_PROCESS`/`CREATE_NEW_PROCESS_GROUP`，PATH/PATHEXT 解析，Node 风格 errno 映射）。
- 已有命令可直接用：`get_state`、`get_messages`、`new_session`、`switch_session`、`prompt`、`steer`、`follow_up`、`clear_queue`、`abort`、`set_model`、`get_available_models`、`set_thinking_level`、`get_available_thinking_levels`、`get_session_stats`、`set_session_name`、`compact` 等（`rpc_types.rs:84-157`；分发在 `rpc_mode.rs:1268`）。

### 3. 宿主协议：本包必须补的缺口

| 缺口 | 证据 | 影响 |
|---|---|---|
| `RpcUiContext` 没实现 `permission_card` | `rpc_mode.rs:2427` 只实现 select/confirm/input/notify 等，`permission_card` 走 `ui.rs:565` 的默认三段式 | 桌面只能拿到 3 段 `select`（默认回退），做不出「一张卡 + 三个选项 + 拒绝原因」 |
| `dialog` 无默认超时 | `rpc_mode.rs:2244` | 客户端不响应时工具调用永久挂起；审批必须由宿主显式传超时兜底 |
| 无权限模式命令 | `rpc_types.rs:84` 无 `SetPermissionMode`/`GetPermissionMode`；`AgentSessionFacade`（`rpc_mode.rs:143`，默认方法紧随其后）无权限方法 | 桌面设置面板的「权限模式」没入口；`RpcSessionState` 也读不到 |
| 权限关闭语义与核心不一致 | `permissions_api.rs:14` `permissions_disabled()` 读显式 `off`；`:31` `set_permission_mode` 在引擎缺失时会**新建默认引擎**（doc 明说）；`tool_policy.rs:263` 核心 `set_permission_mode` 同样会建引擎 | RPC 必须先做 `E_PERMISSIONS_DISABLED` 守卫，否则「关闭」被偷偷启用 |
| bypass 被核心静默钳制 | `policy.rs:830` `bypass_disabled`、`:1105` `set_mode` 把 bypass 钳成 default；`permissions_api.rs:250` `bypass_permissions_disabled()`（引擎缺失时返回 `false`） | `set_permission_mode{bypass}` 必须在调用核心前自己检查并发 `E_BYPASS_DISABLED` |
| 现有客户端不能直接进 Tauri | `rpc_client.rs:425` 的泵/监听都用 `spawn_local` | `kiana-desktop-core` 自写 `Send` 的 HostLink（分帧语义复用 `JsonlLineReader` 的知识，但**不依赖** `kiana-rpc-print`），不在 Tauri 多线程 runtime 上跑 `RpcClient` |
| `work.*` 只有写操作 | `rpc_mode.rs:1392`/`:1406`/`:1419`/`:1438`/`:1451` | 没有只读入口；本包新增 `work.graph` |
| 读 Work 账本需要 `kiana-session` | `recovery_api.rs:244` `work_graph_set_view() -> Option<WorkGraphView>`；`work_store.rs:1585` `root()`；`graph_set` 是 `pub(crate)` | desktop-core 不得依赖 kiana-session → 只能经 facade 在 `rpc_mode.rs` 取数据 |

### 4. 审批链路（桌面卡片的数据源）

- `crates/kiana-ext-api/src/ui.rs:87` `ExtensionUIDialogOptions { signal: Option<CancellationToken>, timeout: Option<f64> }`；`:99` `PermissionScopeKind { Session, Local, Project }`；`:113` `PermissionCardRequest { tool_name, args, cwd, decision_reason, always_scopes, dangerous }`，doc 明确：`args` 是完整工具参数，**可能含 secret，只给 UI 渲染，不要写进事件或日志**；`:210` 私有 `redact`（**不要**复用到日志清洗，它是给 UI 文案的）。
- `ui.rs:247` `PermissionCardChoice { AllowOnce, AllowAlways(scope), Reject{reason} }`；`PermissionScopeKind`/`PermissionCardChoice` **都不是 serde 类型** → 线格式必须由 `kiana-rpc-print` 自己定义投影结构体，不能给 ext-api 加 serde。
- `ui.rs:548` `trait ExtensionUiContext: Send + Sync`；`:565` 默认 `permission_card` 的精确语义：标题 `card_title()`；选项 `["Allow once"]` + 仅当 `always_scopes` 非空时追加 `"Always allow"` + `"Reject"`；取消选择 → `Some(Reject{reason:"Approval was cancelled."})`；作用域选择的标签顺序为 `"This session"`/`"This project"`/`"This machine (local)"`（只列 `always_scopes` 里有的，按 Session/Project/Local）；作用域为空 → Reject `"No persistent approval scope is available."`；作用域选择取消 → 同上 `"Approval was cancelled."`；未知标签 → `"Unknown permission scope."`；拒绝原因 `trim` 为空 → `None`；未知选项 → `"Unknown permission choice."`。
- `crates/kiana-session/src/agent_session/tool_policy.rs:659` 调用 `ui_context.permission_card(...)`；请求由 `crates/kiana-session/src/agent_session/approval.rs:178` `build_permission_card_request` 构造，**不带 tool_call_id** → MVP 用底部 dock，不做「卡片挂在工具块里」。
- `crates/kiana-session/src/approval_broker.rs:34` `DEFAULT_APPROVAL_TTL_MS: u64 = 600_000`；`:396` `ApprovalBrokerHandle`。
- 事件：`crates/kiana-session/src/agent_session/types.rs:154` `AgentSessionEvent`；`:306` `permission_requested`、`:323` `permission_decided`、`:342` `permission_denied`（均无 `args` 字段）。

### 5. 会话与事件

- `types.rs:154` `AgentSessionEvent`：agent_start / message_update / turn_start / turn_end / agent_end / agent_settled / queue_update / entry_appended / session_info_changed / thinking_level_changed / compaction_* / condensation / auto_retry_* / bash_execution_update / permission_* / hook_notification。
- `json_event.rs:153` `message_update` 有键序特例（**别改**）；wire 事件 tag 为 `type`、字段 camelCase；`message_update`、`tool_execution_start/update/end`、`queue_update`、`turn_end`、`entry_appended`、`thinking_level_changed` 均已在。
- `crates/kiana-session-core/src/session_manager.rs:3186` `get_default_session_dir_path(cwd, agent_dir)`：目录名 `--<cwd>--`，先绝对化，去掉开头 `/` 或 `\`，把 `/`、`\`、`:` 换成 `-`。
- `session_manager.rs:5706` `pub async fn list_all_in(session_dir:&str, on_progress: Option<SessionListProgress>, signal: Option<&AbortScope>) -> Result<Vec<SessionInfo>, SessionListError>`；`:5726` `set_session_file`（路径不存在 → 新会话；空文件 → 新 header；非空但无 session header → `InvalidSessionFile`，文件不改）。`:336` `SessionListError`；`:4164` `SessionInfo { path, id, cwd, name, parent_session_path, created, modified, message_count, first_message, all_messages_text }`（最后一项桌面不用）；`:4210` `sort_session_infos`（稳定 modified 降序，NaN/相等保持输入顺序）；`:4296` `build_session_info` 把内部错误一律吞成 `Ok(None)`；`:4320` `build_session_info_inner`：坏 JSON 行跳过，第一条 truthy 行必须是 `{"type":"session",...}`，**没有版本检查（v99 也可读）**；非字符串 `name`、message 行缺字段 → 整份丢弃；`message_count` 数所有 `type:"message"` entry；`:4646` `list_sessions_from_dir`（目录缺失/`read_dir`/entry 错误 → `Ok(vec![])`；只收 `.jsonl`；文件名 locale 降序；10 并发）。`created` 与 `modified` 都是 `f64` 毫秒，**两者都可能 `NaN`**（doc 明写）。
- `crates/kiana-ai/src/utils/abort.rs:186` `AbortScope::new()`（`list_all_in` 需要 `Option<&AbortScope>`；不想建就传 `None`）。
- `crates/kiana-core/src/config.rs:1638` `get_agent_dir()`：`KIANA_CODING_AGENT_DIR` 覆盖，默认 `~/.kiana/agent`。
- 订阅模式参考 `crates/kiana-interactive/src/interactive_mode/events.rs:193,206`（`subscribe_to_agent` + `recv_many` 批处理）。

### 6. Work 账本（只读视图的现成入口）

- `crates/kiana-session/src/subagent/work_graph.rs:334` `WorkGraphSet { graphs, skipped_sessions }`（`graphs` 按父会话 id 排序）；`:355` `to_json()` **总是**写 `skippedSessions`，空集是 `{"graphs":[],"skippedSessions":0}`；`:363` `stringify()` = `kiana_json::stringify(&kiana_json::normalize_numbers(self.to_json()))`；`:370` `WorkGraphView`；`:377` `for_session`；`:385` `all_sessions`；`:393` `refresh() -> Result<GraphRefresh, WorkStoreError>`；`:405` `enum GraphRefresh { Graph, Set }`；`:1685` `graph_set()`。`WorkGraph::to_json()` 的节点键序为 `workId, parentSessionId, runId, profile, state{status[,stopReason]}, resumedFrom?, depth, backgroundTaskId?, resumable, planId?, sessionFile?, attempts, createdAtMs, updatedAtMs`；边为 `{from,to,kind:"resumed_from"}`；嵌套 `skippedSessions` 只在 >0 时出现（集合层总是出现）。`WorkGraph::from_records` **只收 tip run**：一个零 run 的 `WorkHeader` 不会产生节点，fixture 必须至少 1 个 run。
- `crates/kiana-session/src/subagent/work_store.rs:813` `WorkRecord::new`、`:898` `WorkLifecycle`、`:980` `WorkHeader`（含 work_uid/work_id/conversation_id/owner_conversation_id/reference_only/forked_from/objective/constraints/acceptance_criteria/default_profile/state/active_run_id/created_at_ms/updated_at_ms/created_by/legacy_resumed_from/detached/runs）、`:1075` `tip_run`、`:1570` `DurableWorkStore::new(root)`（**同步构造，首次操作前不碰 FS**）、`:1579` `with_clock`、`:1585` `root()`、`:1705` `create_work`、`:1796` `list_work_headers`、`:1839` `list_work_runs`（只推 `header.tip_run()`）。
- `crates/kiana-session/src/agent_session/recovery_api.rs:223` `durable_work_store()`（连续性或 `continuity.work` 关闭时返回 `None`）、`:238` `work_graph_view()`、`:244` `work_graph_set_view()`。
- `crates/kiana-session/src/continuity.rs:71` `pub state_dir`、`:109` `from_env()`（`KIANA_CONTINUITY_DIR` 非空 → 否则 `<agentDir>/continuity`）；`fn work_dir(&self) -> PathBuf` 在 `:254` 且**私有**。本包**不改** `kiana-session`：`work.graph` 走 `WorkGraphSet::to_json()`，桌面-core 不推目录。
- `crates/kiana-session/src/durable_store.rs:722` `scan_session_directories`；`:749-753` 符号链接**从不跟随**并计入 `skippedSessions`（AC24 用它做确定性 fixture）。
- `WorkLifecycle` 在 `work_store.rs:898`；验证结果 `verify.rs:47` `EvidenceVerification`、`:61` `WorkVerification`、`:81` `all_verified`、`:137` `verify_work`（本包不调用）。

### 7. 设置

- `crates/kiana-config/src/settings/mod.rs:1162` `SettingsManager`；`:1180` 起的 `create*` 系列；`:1348` `get_settings`；`:1373` `reload`。
- 权限模式：`crates/kiana-permissions/src/mode.rs:35` `parse()`（宽松，接受别名）、`:50` `as_str()`（canonical `read-only|workspace|default|accept-edits|bypass`）；serde 为 kebab-case，`BypassPermissions` rename `"bypass"`、alias `"bypass-permissions"`。`policy.rs:818` `from_settings_and_flags`、`:830` `bypass_disabled`、`:864` `configuration_disables`、`:986` `settings_engine` 的 `off` 分支：**`off && !settings_disable_bypass(value)` → `Some(None)`（权限关闭）；`off` 且 `disableBypassPermissionsMode:true` → 建默认引擎（fail-closed，bypass 禁用）**；`:1105` `set_mode`；`:1115` `bypass_permissions_disabled`；`:1128` `allowed_mode`。`core_init.rs:197-211` 初始化。
- `permissions_api.rs:14` `permissions_disabled()`（显式关闭）、`:31` `set_permission_mode`（**同步，返回 `()`**；doc 明说引擎未启用时会建默认引擎）、`:232` `permission_mode() -> Option<PermissionMode>`、`:250` `bypass_permissions_disabled()`（引擎缺失时 `false`）。
- **注意**：`MergedConfig::origins()` / `layer_fingerprints()` / `fingerprint()` 只在 `crates/kiana-config/src/settings/layers.rs:588/613/618`，`SettingsManager` 没有暴露 —— 本包不需要它们，别去加。
- **信任状态桌面不展示**：可信值来自 `SettingsManagerCreateOptions.project_trusted`（`settings/mod.rs:194`），真正的决策是 `kiana_config::trust::project_trust::resolve_project_trusted`（`:247`，信任存储 + `defaultProjectTrust` 设置 + 扩展 `project_trust` handler，`crates/kiana-extensions/src/project_trust.rs`）；`SettingsManager` 里只有一个私有的 `fn is_project_trusted`（`:1048`，供写入门禁使用），不是可查询状态。当前只在 coding-agent 启动路径接线（`crates/kiana-coding-agent/src/cli/project_trust.rs`），`kiana-rpc` 没有。`kiana-desktop-core` 不跑扩展，算不出可信状态 → MVP 不做信任徽标，归 WP07。

### 8. 构建 / CI / 工具链

- `.github/workflows/gate-check.yml`：`cargo check --workspace --all-targets`（`:52`，ubuntu-latest，无 webkit）、`cargo nextest run -p kiana-permissions -p kiana-session --profile ci`（`:56`）、`cargo test -p kiana-coding-agent --test product_e2e -- --test-threads=2`（`:61`）。
- `.config/nextest.toml`：`fail-fast = false`；`[profile.ci]` retries 2、test-threads 8；文档注明 nextest **不会**构建其它包的 bin。
- 进程级测试样板已有：`crates/kiana-coding-agent/tests/product_e2e.rs` — `MockProvider`（`:25`，OpenAI-compatible SSE；`request_count` `:60`、`wait_for_requests` `:64`、`taken` `:77`）、固定 marker：`E2E-APPROVAL-ALLOW`（`:187` → `bash: printf approved > approval.txt`）、`E2E-APPROVAL-DENY`（`:194`）、`E2E-NESTED`（`:201` → `task` 子代理）、`E2E-READ-INSIDE`（`:221`）、`E2E-WRITE-INSIDE`（`:224`）；`Workspace::new`（`:283`，`project` `:332`）写死 `models.json`（`:294-315`，单一 `e2e/e2e-model`，**没有** `reasoning` → 思考级别用例不需要第二个 fixture）；`Workspace::command_for`（`:337`，`env_clear` + `HOME`/`PATH`/`KIANA_CODING_AGENT_DIR`/`KIANA_PACKAGE_DIR`/`KIANA_CONTINUITY=1`/`KIANA_CONTINUITY_DIR`/`KIANA_OFFLINE=1`/`KIANA_SKIP_VERSION_CHECK=1`/`FORCE_COLOR=0`/`TERM=dumb`，并自动加 `--session <root>/session.jsonl`）、`run`（`:361`）、`install_default_permission_mode`（`:481`，写 `{"permissions":{"mode":"default"}}`）、`spawn_rpc`（`:489`，`env!("CARGO_BIN_EXE_kiana-rpc")`，无额外参数）、`session_text`（`:527`）、`sha256_bytes`（`:543`）、`session_digest`（`:567`）；`RpcProcess`（`:964`，`send` `:972`、`next_value` `:978`、`wait_ui_request` `:999`、`respond` `:1010`、`wait_agent_settled` `:1022`、`shutdown` `:1031`、`drop` `:1049`）。该文件**恰好 6 个测试**（`:623/:689/:765/:848/:922/:1057`），AC31 的「6 个用例全绿」指它们。
- `kiana-rpc` 二进制（`crates/kiana-coding-agent/src/bin/kiana-rpc.rs`）启动时**自动前置** `["--mode","rpc"]`（`:112-117`），因此桌面 spawn 时**不要**再传 `--mode`；恢复会话用 `switch_session`，不要依赖启动参数。
- `crates/kiana-coding-agent/tests/cli_smoke.rs:209`、`:279` 证明同包内 `env!("CARGO_BIN_EXE_kiana-rpc")` 可用；跨包（`kiana-desktop-core`）拿不到，进程级用例必须放 `desktop_e2e.rs`。
- `.gitignore` 当前只有 `/dist/`（`:18`），**没有**任何 desktop 条目。
- 根 `tokio = "=1.54.1"`（`:128`）没有 `test-util`；`kiana-coding-agent` 的 dev-dependency 才开了 `test-util`，但本方案不允许在 desktop-core 里用 `pause`。

### 9. 参考项目可用性（逐个打开确认，见「可抄来源」表）

- qwen-code（Apache-2.0）：Tauri 2 桌面壳 + web-shell，**sidecar 生命周期是现成的**，抄它。
- opencode（MIT，`Copyright (c) 2025 opencode`）：审批状态机与 dock；另有 Rust 的 `packages/cli-rs/crates/service/src/spawn.rs`（进程组、Windows flags、stderr 排空），比 JS 更贴近 Kiana。
- codex（Apache-2.0 + NOTICE）：stdio JSONL 分帧与 app-server 请求/响应形状，抄约定。
- goose（Apache-2.0）：聊天输入框与发送/停止同位，抄布局。
- oh-my-pi（MIT）：`sdk/rust/omp-rpc` 是 Rust 的 JSONL 客户端 + 进程组 teardown + 帧上限，HostLink 直接对照它。
- cline（Apache-2.0）：Tauri 2.12.4 的真实 Rust 桌面应用（builder、单实例插件、窗口事件），作为 qwen Tauri 壳的补充。
- ClaudeCode：根目录无 LICENSE 文件（`package.json` 写 `"SEE LICENSE IN LICENSE.md"` 但文件不存在）。**不是禁抄项**，按用户指示照常可抄；MVP 无 TUI→桌面交接需求，交接源码留给 WP23 的 `kiana --desktop`。

---

## 可抄来源

许可列按各仓库 `LICENSE` 文件原文填写（这是记录事实，不是采纳门槛）。抄进 Kiana 的每个文件必须在文件头写：

```
// 源自 <项目> <上游路径>（<许可>），已修改：<一句话>。
```

并在 `desktop/THIRD_PARTY.md` 与根 `NOTICE` 追加条目（Apache-2.0 需保留 NOTICE 与「已修改」声明；MIT 需保留版权声明全文）。AC31 会检查这两处文件存在且含全部条目。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `reference_project/qwen-code/packages/desktop/src-tauri/src/runtime.rs`（`LISTEN_PREFIX` `:17`、`STARTUP_TIMEOUT` 45s `:18`、`HEALTH_RETRY` 100ms `:19`、`CREATE_NO_WINDOW` `:151-152`、`append_failure_output` `:283`、`stop_runtime_child` `:317`、`stop_runtime_handle` `:325`、`parse_listening_url` `:394-395`、deadline `:434`、健康重试 `:451`/`:517`） | Apache-2.0 | sidecar 进程组 spawn、Windows 无窗口、16 KiB 失败输出、幂等 stop、250 ms 监控循环、45 s 启动超时、100 ms 健康重试、env token 而非 argv 传密钥 | 删掉 `LISTEN_PREFIX` 监听行握手，改为「写一条 `get_state` 并收到配对 `response`」；可执行文件解析顺序 `KIANA_DESKTOP_HOST_BIN` → 当前 exe 同目录 `kiana-rpc[.exe]` → `PATH`；**不要引入 `command-group`**：Unix 用 `std::os::unix::process::CommandExt::process_group(0)` + `libc::kill(-pid, SIGKILL)`（见本仓库 `crates/kiana-hooks/src/command.rs:184`、`:351`、`:357`；`crates/kiana-durable/src/env/node.rs:1766` 同款），Windows 用 Job Object（`crates/kiana-env/src/sys/windows.rs:657` `job()`、`:662` `CreateJobObject`、`:670` `KILL_ON_JOB_CLOSE`；`windows-sys` 已 pin） | `crates/kiana-desktop-core/src/sidecar.rs` |
| `.../src/desktop_state.rs:25-140`（`DesktopSettings` `:25`、`WindowState` `:32`、`SettingsStore` `:40`、`stage_zoom` `:81`、`save_window` `:85`） | Apache-2.0 | 窗口尺寸与最近目录持久化 | 文件改为 `<agentDir>/desktop.json`，`version: 1`，未知字段原样保留（手工 `Value` 构造），序列化走 `kiana_json::stringify_pretty(_, 2)`；原子写（同目录 temp + fsync + rename）；补 v0→v1 迁移与 `.bak` 回滚（AC26） | `crates/kiana-desktop-core/src/desktop_state.rs` |
| `.../src/main.rs:164-490`（`invoke_handler` `:172-189` 列 6 条命令、`app.run` `:190`、`setup_app` `:259`、`bootstrap_state` `:371`、`restart_runtime` `:457`、`open_logs` `:469`） | Apache-2.0 | tauri builder、IPC 命令注册、单实例、窗口事件、日志目录、重启运行时 | 命令收敛为 8 个（见 AC28）；删 updater/zoom 之外 qwen 专属命令；`bootstrap_state` 返回值换成 Kiana 的 `HostStatus` + 会话列表；`--smoke` 分支放在 `tauri::Builder::default()` 之前（AC27） | `desktop/src-tauri/src/main.rs` |
| `.../src-tauri/build.rs`（`COMMANDS` 常量清单 `:5-12`、`app_manifest` `:19`） | Apache-2.0 | 构建期生成 IPC 命令清单 | 保留「清单作为常量」的做法，供 AC25/AC28 断言「无 work 写命令」「8 条命令一致」 | `desktop/src-tauri/build.rs` |
| `.../src-tauri/tauri.conf.json:1-60`（`csp` `:13`、`targets` `:19`、`hardenedRuntime` `:35`、`minimumSystemVersion` `:37`、`deb` `:43`、`nsis` `:52`） | Apache-2.0 | bundle targets（app/dmg/nsis/appimage/deb）、CSP、macOS 加固运行时与最低版本、deb/nsis 段 | `identifier` → `com.kiana.desktop`，`productName` → `Kiana`；加 `bundle.externalBin: ["binaries/kiana-rpc"]`；去掉 appimage 与 updater；CSP 保留 `connect-src ipc: http://ipc.localhost` | `desktop/src-tauri/tauri.conf.json` |
| `.../src-tauri/capabilities/bootstrap.json` + `capabilities/web-shell-external-url.json` | Apache-2.0 | 最小 capability 白名单（core + 指定插件命令） | 只留 `core:default`、`dialog:allow-open`、`opener:allow-open-url`；其余插件命令一律不开 | `desktop/src-tauri/capabilities/default.json` |
| `reference_project/qwen-code/packages/web-shell/client/components/MessageList.tsx:23,119,185,3098,5881-5899` | Apache-2.0 | `useVirtualizer` 导入（`:23`）、`pendingApproval` 置顶（`:119`）、`autoScrollTailIntoView` 属性（`:185`）与使用（`:3098`）、流式尾随滚动（`:5881-5899`） | 消息类型换 Kiana 的 `AgentSessionEvent` 归并结果；删 artifacts/managed-host/任务面板分支；`virtualScrollThreshold` 保留 | `desktop/ui/src/components/Transcript.tsx` |
| `.../components/messages/ToolApproval.tsx:40,42,63,79,111,266,621-650,634,647,826-838` | Apache-2.0 | 审批卡完整交互：`parseTitle`（`:40`）、`onConfirm`（`:42`）、`escapeDismisses`（`:63`）、`isExecKind`（`:79`）、`isRejectOption`（`:111`）、`ToolApproval` 组件（`:266`）、`buildUnifiedDiff`（`:634`/`:647`）、diff 区域（`:621-650`、`:826-838`）、键盘与 aria、危险操作默认聚焦拒绝 | 选项从 qwen 的多选项改为三态 `allow_once`/`allow_always`+scope/`reject`+reason；`args` 只用于渲染，禁止进日志；Escape 必须等于 reject（不是「关闭」） | `desktop/ui/src/components/PermissionCard.tsx` |
| `.../components/messages/ToolGroup.tsx:1299-2397`（`ToolLine` `:1299`、`ToolGroup` `:2063`，文件 2397 行） | Apache-2.0 | 工具行与分组：图标、标题、折叠、shell 输出、子代理面板 | 按 Kiana 工具名（bash/read/write/edit/task）映射图标与摘要；未知工具走通用卡片；删 todo/plan 分支 | `desktop/ui/src/components/ToolCard.tsx` |
| `.../components/sidebar/RecentSessions.tsx:99` + `.../components/sidebar/SessionGroupSection.tsx:41` + `.../components/sidebar/SessionSearchDialog.tsx:47`（装配参考 `.../components/sidebar/WebShellSidebar.tsx:9351` 的 `RecentSessions` 用法与 `:7628` 的 `SessionSearchDialog` 用法） | Apache-2.0 | 会话侧栏：分组头、最近列表、搜索框、选中态、空态 | 数据源换 `bootstrap_state` 返回的 `sessions`（`SessionEntry[]`）；删 daemon/多用户逻辑；`WebShellSidebar.tsx` 有 9599 行，只对照装配方式，不整段抄 | `desktop/ui/src/components/SessionSidebar.tsx` |
| `.../components/dialogs/ModelDialog.tsx:101` + `.../components/dialogs/ApprovalModeDialog.tsx:25` | Apache-2.0 | 模型选择对话框、审批模式对话框（分组标题 + 说明 + 禁用项） | 模式集合换成 Kiana 的 5 种 `PermissionMode`；`bypass` 在 `bypassDisabled` 时禁用并给原因；模型列表来自 `get_available_models.data.models` | `desktop/ui/src/components/SettingsPanel.tsx` |
| `reference_project/opencode/packages/app/src/session/requests/permission-machine.ts:1-105`（`PERMISSION_REPLY_TIMEOUT_MS = 15_000` `:1`、`PERMISSION_REPLIED_LIMIT = 256` `:3`；全文 105 行） | MIT | 审批回复状态机：attempt 代际、回复/超时副作用、dispose、陈旧 attempt 忽略、去重上限 | 移植为纯 TS；**超时不要抄 15 s**，改成宿主 TTL 600 s（其余规则照抄：first-wins、陈旧忽略、dispose 清理）；回复体用 `choice` 而不是 opencode 的 `once/always/reject` 字面量 | `desktop/ui/src/state/approval-machine.ts` |
| `.../session/requests/session-permission-dock.tsx:1-108` + `reference_project/opencode/packages/session-ui/src/components/dock-prompt.tsx:1-29` | MIT | 审批 dock 的按钮顺序（Deny / Always / Once）、args 可滚动区、快捷键 | React 重写；按钮顺序保持「拒绝在左」；`reason` 输入框折叠在拒绝之后 | `desktop/ui/src/components/PermissionDock.tsx` |
| `reference_project/codex/codex-rs/app-server-protocol/src/protocol/common.rs:1674`（`server_request_definitions`）、`:1689` `ServerRequest`（`#[serde(tag="method", rename_all="camelCase")]`）、`:1763` `ServerRequestPayload`、`:1930` `TryFrom<JSONRPCRequest>` | Apache-2.0 | 方法名即 tag、稳定 `request_id`、响应一一对应、未知方法不得崩溃 | 不引入宏；抄「方法名即 tag、id 配对、未知方法不得崩溃」的形状，落到 `extension_ui_response` 与命令 `response` 上 | `crates/kiana-desktop-core/src/protocol.rs` |
| `reference_project/codex/codex-rs/app-server-transport/src/transport/stdio.rs:58,65,68-69,132-140`（写侧追加 `\n` `:58`、`write_all` `:65`、写+flush `:68-69`、专用写线程 `:132-140`） | Apache-2.0 | JSONL 分帧：一行一条、写侧 flush、读侧容忍 `\r\n` | 写侧 `kiana_json::stringify` + `\n` + flush；读侧按 `\n` 切、容忍 `\r\n`、单行超 8 MiB 视为协议错误并断开 | `crates/kiana-desktop-core/src/host_link.rs` |
| `reference_project/goose/ui/desktop/src/components/ChatInput.tsx:206-207`（输入框主体）、`:1529`（`onKeyDown`）、`:1846-1922`（发送/停止同位；文件 1922 行） | Apache-2.0 | 输入框主体、按键处理、发送与停止同位、禁用态 | 删附件/语音/文件拖拽；停止按钮占用发送位（流式中显示方块）；输入框为空或纯空白时禁用发送 | `desktop/ui/src/components/Composer.tsx` |
| `reference_project/qwen-code/packages/desktop/scripts/{smoke-packaged.js:1-350, runtime-smoke-checks.js:1-120, process-liveness.js:1-93, smoke-linux-installers.js:1-332}` | Apache-2.0 | 打包后冒烟：启动产物、断言子进程存活/可退出、检查安装器文件清单 | 改 bash + `dpkg-deb -c`/`hdiutil`；断言思路（进程组无孤儿、退出码 0）照抄 | `desktop/scripts/smoke.sh` |
| `reference_project/oh-my-pi/sdk/rust/omp-rpc/src/client.rs:750-780,1084-1176`（`spawn` `:750`、`process_group(0)` `:755`、shutdown `:1084`、SIGTERM→SIGKILL `:1127-1157`）+ `frame.rs:6-8`（`MAX_FRAME_BYTES` 1 MiB `:6`、`MAX_REASSEMBLED_BYTES` 64 MiB `:8`） | MIT | Rust JSONL 客户端：spawn、进程组、id→waiter 映射、teardown、物理帧上限 | 抄「一行一帧 + id 配对 + 进程组 teardown」的结构；帧上限采用本方案统一的 8 MiB；不要抄 v2 `rpc_chunk` 重组 | `crates/kiana-desktop-core/src/host_link.rs`、`sidecar.rs` |
| `reference_project/opencode/packages/cli-rs/crates/service/src/spawn.rs:10,17,49`（`STDERR_LIMIT` 8 KiB `:10`、`CREATE_NO_WINDOW` `:17`、`process_group(0)` `:49`；stdin/stdout 与 stderr 排空的写法照文件内实现） | MIT | Rust 子进程：Windows flags、进程组、stderr 排空线程并回收 | 作为 omp-rpc 的补充；Windows 的整组回收用 Job Object（只设 `CREATE_NEW_PROCESS_GROUP` 不够） | `crates/kiana-desktop-core/src/sidecar.rs` |
| `reference_project/cline/apps/examples/desktop-app/src-tauri/src/main.rs:1595-1620`（`fn main` `:1595`、`tauri::Builder` `:1607`、`single_instance` `:1613`）+ `src-tauri/Cargo.toml`（tauri-build 2.7.3 `:7`、tauri 2.12.4 `:12`） | Apache-2.0 | 真实 Tauri 2 Rust 应用：builder、单实例插件、窗口事件 | 只作 qwen 壳的补充对照（qwen 的插件版本较旧）；版本以 `desktop/Cargo.lock` 为准 | `desktop/src-tauri/src/main.rs` |
| 本仓库 `crates/kiana-hooks/src/command.rs:184`（`process_group(0)`）、`:351` `kill_process_group`、`:357` `libc::kill(-pid,SIGKILL)` + `crates/kiana-durable/src/env/node.rs:1766`（`process_group(0)`）+ `crates/kiana-env/src/sys/windows.rs:657,662,670` | 本项目 | Unix 进程组 spawn/kill 与 Windows Job Object 的现成 Rust 实现 | 复制**模式**而非文件：Unix `process_group(0)` + `libc::kill(-pid, SIGKILL)`，Windows Job Object；只用已 pin 的 `libc`/`windows-sys` | `crates/kiana-desktop-core/src/sidecar.rs` |
| 本仓库 `crates/kiana-rpc-print/src/jsonl.rs:88-330`（`JsonlLineReader`/`finish` `:213`/`pump_jsonl` `:299`）+ `rpc_client.rs:425-720`（spawn/supervisor/stop/stderr 泵） | 本项目 | 现成的线协议分帧语义（LF-only、剥一个 `\r`、空行回调、EOF 残行处理）与子进程监督形状（独占 `Child`、SIGTERM→1s→SIGKILL、id→pending 配对） | **不要直接依赖 `kiana-rpc-print`**（会把 `spawn_local` 世界带进 Tauri），照语义在 desktop-core 自写 `Send` 版本：① EOF **不要**调 `finish()`——它会把无换行的残行交付出来，而 AC16 要求丢弃残行（但服务端 EOF 自己的最后一行仍会处理，这是 HostLink 需要丢弃残行的原因）；② `JsonlLineReader` 没有行长上限，8 MiB 上限由 HostLink 在收到行后检查；③ supervisor 形状照抄，任务改用 `tauri::async_runtime::spawn`（或调用方 runtime 的 `spawn`）；④ `RpcClient` spawn 当前 exe 并加 `--mode rpc`，本包 spawn 独立 `kiana-rpc` 且**不传** `--mode`（二进制自己前置） | `crates/kiana-desktop-core/src/host_link.rs`、`src/sidecar.rs` |
| 本仓库 `crates/kiana-core/src/child_process.rs:139-440`（`SpawnOptions` `:139`/`spawn_process` `:356`，同步） | 本项目 | Node `spawn` 等价物：Unix `detached`=`setsid()`（新会话+新进程组，`kill(-pid)` 有效）、Windows `CREATE_NO_WINDOW`/`DETACHED_PROCESS`/`CREATE_NEW_PROCESS_GROUP`、PATH/PATHEXT 解析、Node 风格 errno 文本 | 给 `kiana-desktop-core` 加 `kiana-core = { workspace = true }` 直接调 `spawn_process`（`detached:true` + stdin/stdout/stderr 全 Pipe），`spawn <cmd> ENOENT/EACCES` 文本映射成 `E_HOST_NOT_FOUND`/`E_HOST_NOT_EXECUTABLE`；注意它是**同步**函数，调用点放在 `spawn_blocking` 或接受短阻塞 | `crates/kiana-desktop-core/src/sidecar.rs` |
| 本仓库 `crates/kiana-interactive/src/render_core/approval.rs:296-433`（`ApprovalCard` `:296`、`dangerous` `:316`、初始焦点拒绝 `:326`、`handle_key` `:416`、Escape → `Reject{reason:"Approval was cancelled."}` `:433`、组件 `:623`）+ `crates/kiana-interactive/src/interactive_mode/extension_ui/mod.rs:872` | 本项目 | 审批卡的交互语义（dangerous 默认聚焦拒绝、Escape=reject、reason 文案） | 只抄交互语义到 TS；不要把 TUI 组件搬进前端 | `desktop/ui/src/components/PermissionCard.tsx` |
| 本仓库 `crates/kiana-coding-agent/tests/product_e2e.rs:25,283,964`（`MockProvider`/`Workspace`/`RpcProcess`） | 本项目 | 进程级 e2e 的 mock provider、临时工作区、RPC 进程驱动 | 复制三个结构体到 `desktop_e2e.rs`（同包才能拿 `CARGO_BIN_EXE_kiana-rpc`）；`command_for` 的 `env_clear` 环境原样保留 | `crates/kiana-coding-agent/tests/desktop_e2e.rs` |
| `reference_project/ClaudeCode/src/components/DesktopHandoff.tsx:1-192` + `src/commands/desktop/index.ts:1-26` | 无 LICENSE 文件（`package.json` 写 `SEE LICENSE IN LICENSE.md`，文件缺失；README 版权属 Anthropic）。**记录事实，不是禁抄项** | TUI→桌面交接、deep link、平台限制提示 | MVP 无交接需求，本包不落点；WP23 做 `kiana --desktop` 时直接抄。许可事实只用于 THIRD_PARTY 记录，不作为取舍门槛 | 无（WP23 落 `desktop/src-tauri/src/main.rs` 的 deep link 分支） |

前端版本（全部存在于 `reference_project/qwen-code/pnpm-lock.yaml`，`desktop/ui/package.json` 用精确版本，不用 `^`）：react/react-dom `19.2.4`、vite `5.4.21`、vitest `3.2.7`、typescript `5.8.3`、jsdom `26.1.0`、`@vitejs/plugin-react` `4.7.0`、`@tanstack/react-virtual` `3.14.2`、`@types/react` `19.2.10`、`@types/react-dom` `19.2.3`、`@testing-library/react` `16.3.0`。Tauri 侧在 `desktop/Cargo.toml` pin：tauri `2.12.4`、tauri-build `2.7.3`、plugin-dialog `2.7.2`、plugin-opener `2.5.4`、plugin-single-instance `2.4.0`。

---

## 验收条件

### 公共约定（所有 AC 共用）

- **Rust 测试命令**：`cargo nextest run -p <crate> -E 'test(<子串>)'`；`-E` 语法用子串匹配，别用正则斜杠。
- **进程级测试**：一律放 `crates/kiana-coding-agent/tests/desktop_e2e.rs`（nextest 不构建其它包的 bin，只有同包 `env!("CARGO_BIN_EXE_kiana-rpc")` 可靠）。复制 `product_e2e.rs` 的 `MockProvider`/`Workspace`/`RpcProcess` 三个结构体（`:25`/`:283`/`:964`），不要重新发明；`Workspace::command_for` 的 `env_clear` 环境必须原样保留。`kiana-desktop-core` 作为该包的 dev-dependency 供 sidecar/desktop_state 用例使用。
- **进程级用例的固定 prompt 标记**（mock 已有，直接复用）：`E2E-APPROVAL-ALLOW` → `bash: printf approved > approval.txt`；`E2E-APPROVAL-DENY` → `bash: printf denied > denied.txt`；`E2E-WRITE-INSIDE` → `write out.txt`；`E2E-READ-INSIDE`；`E2E-NESTED` → `task`；其余 prompt → `"ok"`。
- **环境变量**（本包新增，全部写进 `docs/implementation/kiana-desktop/README.md`）：
  - `KIANA_RPC_PERMISSION_CARDS`：`1` 时才发 `permission_card`；缺省/其它值 = 关闭。
  - `KIANA_RPC_PERMISSION_CARD_TIMEOUT_MS`：审批卡宿主超时，默认 `600000`，`0`/非法值回落默认。
  - `KIANA_DESKTOP_HOST_BIN`：sidecar 可执行文件覆盖。
  - `KIANA_DESKTOP_LOG_DIR`：日志目录覆盖，默认 `<agentDir>/desktop/logs`。
- **快照**：新快照用 `insta`，`*.snap` 提交、`*.snap.new` 不提交；断言 wire 字节的行必须锁完整字符串（不用 `assert_json_eq`）。
- **禁止**在测试里访问网络；进程测试全部 `KIANA_OFFLINE=1`。
- **禁止** `tokio::time::pause()`（根 tokio 无 `test-util`）；时钟相关单测注入 `Sleeper`/`Clock` trait，进程级用真实短 sleep（≤1 s）。
- **秘密**：任何测试断言 stderr/stdout 时，允许出现 `approval.txt`/`denied.txt` 路径，不允许出现 `args` 内容；用标记串 `sk-SECRET-DO-NOT-LEAK` 做负向断言。

---

### A 组：宿主协议：审批卡（`kiana-rpc-print`）

#### WP22-AC01 `permission_card` 请求的 wire 字节

- Given：`KIANA_RPC_PERMISSION_CARDS=1`，一个 `PermissionCardRequest { tool_name:"bash", args:{"command":"ls"}, cwd:"/w", decision_reason:"default mode asks", always_scopes:[Session,Project], dangerous:false }`。
- When：`RpcUiContext` 实现 `permission_card` 并写出请求（默认超时 600000）。
- Then：序列化输出恰好一行，且**全字节等于**（键序、数字格式、无空格）：
  `{"type":"extension_ui_request","id":"ui-1","method":"permission_card","permission":{"toolName":"bash","args":{"command":"ls"},"cwd":"/w","decisionReason":"default mode asks","alwaysScopes":["session","project"],"dangerous":false},"timeout":600000}`
- 验证：
  - 单测 `crates/kiana-rpc-print/src/rpc_types.rs` 的 `mod tests` 加 `permission_card_request_locks_wire_line`（复用现有 `fn line()` helper，构造 `RpcExtensionUIRequest`）；`cargo nextest run -p kiana-rpc-print -E 'test(permission_card_request_locks_wire_line)'`。
  - 进程级 `crates/kiana-coding-agent/tests/desktop_e2e.rs::desktop_permission_card_is_one_request_with_scope_list`：发 `E2E-APPROVAL-ALLOW`，取第一条 `method=="permission_card"` 的请求，断言 `permission.toolName=="bash"`、`permission.cwd` 等于 `ws.project()` 的绝对路径、`permission.alwaysScopes` 非空且 ⊆ `["session","local","project"]`、`permission.dangerous===false`、`timeout===600000`。
- 通过判据：退出码 0；第一个用例是字符串全等；第二个用例所有断言通过且**没有**任何 `method=="select"` 的请求出现。
- 反例：`always_scopes` 为空时线上必须写 `"alwaysScopes":[]`（不是省略）——同一单测内再断言一次。
- 实现约束：投影类型 `RpcPermissionCard { tool_name→toolName, args, cwd, decision_reason→decisionReason, always_scopes→alwaysScopes, dangerous }` 放在 `rpc_types.rs`，`#[serde(rename_all="camelCase")]`，字段顺序即上表顺序；`RpcExtensionUIRequest` 在 `method` 之后插入 `permission: Option<RpcPermissionCard>`（`skip_serializing_if`），既有 9 个方法的快照必须零变化（见 AC03）。`KIANA_RPC_PERMISSION_CARD_TIMEOUT_MS` 的解析放在 `rpc_mode.rs`，`0`/非数字/负数回落 600000。

#### WP22-AC02 三态解析与 fail-closed

- Given：上一条请求的 `id` 与 `alwaysScopes:["session","project"]`。
- When/Then：八种 `value` 的结果必须是：

| `value` | 期望 |
|---|---|
| `{"choice":"allow_once"}` | `Some(AllowOnce)` |
| `{"choice":"allow_always","scope":"project"}` | `Some(AllowAlways(Project))` |
| `{"choice":"allow_always","scope":"session"}` | `Some(AllowAlways(Session))` |
| `{"choice":"allow_always","scope":"local"}`（不在 alwaysScopes 内） | **`None`** + stderr 一行 `kiana-rpc: invalid permission_card choice` |
| `{"choice":"allow_always","scope":"bypass"}` | **`None`** + 同一行 stderr |
| `{"choice":"reject","reason":"不要动 .env"}` | `Some(Reject{reason:Some("不要动 .env")})` |
| `{"choice":"reject"}` / `{"choice":"reject","reason":"   "}` | `Some(Reject{reason:None})` |
| `null` / `{}` / `{"kind":"allow_once"}`（旧键名）/ 缺 `value` 键 / `{"choice":42}` | **`None`** + 同一行 stderr |

- 验证：`crates/kiana-rpc-print` 单测 `permission_card_choice_parse_matrix`（表驱动，至少 8 行）；进程级 `desktop_permission_card_reject_has_no_side_effect`：发 `E2E-APPROVAL-DENY`，回 `{"choice":"reject","reason":"nope"}`，断言 `denied.txt` 不存在且收到 `permission_denied` 事件。
- 通过判据：退出码 0；`assert!(!ws.project().join("denied.txt").exists())`；stderr 里 `invalid permission_card choice` 出现次数 == 非法用例数（逐条单测时每次一行，进程用例里可用 `stderr.matches(...).count()` 统计）。
- 反例：伪造 `{"choice":"allow_always","scope":"local"}` 而请求只给了 `session` → 必须拒绝执行且 `approval.txt` 不存在。这条单独一个进程级用例 `desktop_permission_card_rejects_scope_escalation`。
- 安全：stderr 只允许打印 `choice` 与 `scope` 字面量，**不得**打印 `args`/`reason`（可能含 secret）。

#### WP22-AC03 默认关闭：既有行为与金样零变化（兼容）

- Given：`KIANA_RPC_PERMISSION_CARDS` 未设置。
- When：同一条 `E2E-APPROVAL-ALLOW`。
- Then：仍然只有 `method=="select"` 的旧三段式交互（选项 → 作用域 → 拒绝原因），没有 `permission_card`；既有 `rpc_types.rs` 里 9 个方法的 key-order 快照与 `command_types_*` 全部不变。
- 验证：
  - `cargo nextest run -p kiana-rpc-print -E 'test(extension_ui_request_key_order)'`（应全部通过且 `git diff --stat` 对 `*.snap` 为空）
  - `cargo nextest run -p kiana-coding-agent -E 'test(e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect)'`（既有用例，必须继续绿）
  - 新增 `desktop_permission_card_flag_off_keeps_select_flow`：收集从 `prompt` 到 `permission_decided` 的全部 stdout 行，断言其中有 `select`、没有任何 `permission_card`（顺序消费即可，不做负向等待）。
- 通过判据：三条命令退出码 0；`git status --porcelain crates/kiana-rpc-print/src/*.snap` 为空。
- 兼容：这是本包对旧客户端的承诺——新增字段/方法全部 opt-in。

#### WP22-AC04 超时与取消：宿主兜底，pending 不泄漏

- Given：`KIANA_RPC_PERMISSION_CARDS=1`、`KIANA_RPC_PERMISSION_CARD_TIMEOUT_MS=200`。
- When：卡片发出后客户端**不**回应；另一轮在卡片发出后立刻关闭 stdin（模拟窗口关闭）。
- Then：① 200 ms 后 `permission_card` 返回 `None`，工具调用按 Reject 收场（无 `approval.txt`）；② 关闭 stdin 后进程在 5 s 内退出码 0 且不 panic；③ 两轮结束后 `pending` map 长度为 0。
- 验证：
  - 单测 `permission_card_times_out_fail_closed`：`RpcUiContext` 增加 `permission_card_timeout_ms: u64` 字段（构造时解析 `KIANA_RPC_PERMISSION_CARD_TIMEOUT_MS`；测试直接传 20），注入 `RawStdout` 替身；断言写出 1 条请求、约 20 ms 后返回 `None`、pending 清空。**禁止** `tokio::time::pause()`；**不要**为共用的 `dialog` 引入 sleeper 抽象（9 个既有方法都走它，改动风险大于收益），用真实短超时即可（≤ 5 s 上限）。
  - 进程级 `desktop_permission_card_timeout_leaves_no_side_effect`（200 ms 超时，断言 `approval.txt` 不存在、stdout 有 `permission_denied`、`shutdown()` 退出码 0）。
- 通过判据：退出码 0；`assert_eq!(pending.lock().len(), 0)`；进程 `shutdown()` 返回值 `== 0`。
- 反例：超时后迟到的 `extension_ui_response`（同一 id）必须被当作坏输入静默消费，不得复活审批、不得 panic、不得广播（AC07 覆盖同一路径）。
- 取消语义：`dialog` 的 `CancellationToken` 被取消时走默认值，`PendingRequest` guard 必须移除 pending；不允许用轮询实现。

#### WP22-AC05 默认审批卡 helper：提取、fail-closed、无 secret 泄漏

- Given：`crates/kiana-ext-api/src/ui.rs` 的默认 `permission_card` 实现（`ui.rs:565`）。
- When：把它提成 `pub fn default_permission_card<C: ExtensionUiContext + ?Sized>(ctx: &C, request: PermissionCardRequest) -> LocalBoxFuture<'_, Option<PermissionCardChoice>>`，trait 默认实现只做委托；`RpcUiContext` 覆盖在开关关闭时调 helper、开启时走 `dialog`。
- Then（单测，用 fake `ExtensionUiContext` 记录调用）：
  1. 取消选择 → `Some(Reject{reason:"Approval was cancelled."})`（**不是** `None`）。
  2. `always_scopes=[]` → 选项只有 `["Allow once","Reject"]`；作用域路径不出现。
  3. `always_scopes=[Session,Local]` → 作用域标签顺序 `["This session","This machine (local)"]`，`"This project"` 不出现。
  4. 作用域为空时若调用方仍走到作用域选择 → `Some(Reject{reason:"No persistent approval scope is available."})`。
  5. 未知作用域标签 → `Some(Reject{reason:"Unknown permission scope."})`；未知选项 → `Some(Reject{reason:"Unknown permission choice."})`。
  6. 拒绝原因 `"   "` → `Reject{reason:None}`。
- 验证：
  - `cargo nextest run -p kiana-ext-api -E 'test(default_permission_card)'`（新单测 `default_permission_card_is_fail_closed`，6 组断言）。
  - `cargo nextest run -p kiana-rpc-print -E 'test(permission_events_exclude_args)'`：构造 `permission_requested`/`permission_decided`/`permission_denied` 事件（若测试模块没有现成构造 helper，新增最小构造），每条 wire 行断言不含 `"args"` 键、不含 `sk-SECRET-DO-NOT-LEAK`。
  - 静态检查：`grep -n "args" crates/kiana-ext-api/src/ui.rs` 只允许数据字段与注释，不允许出现在 `println!`/`eprintln!`/日志格式串里（`grep -nE "(println|eprintln|log).*args"` 为空）。
- 通过判据：三条命令退出码 0；6 组断言全过；`permission_events_exclude_args` 通过。
- 安全：helper 只把 `args` 交给 `ctx`，不落日志、不进事件；AC31 的门禁会再跑一次。
- 兼容：`ExtensionUiContext` 的签名与默认行为不变；只是默认实现搬到公开函数，外部实现者零改动。

---

### B 组：命令表、畸形响应、权限模式（`kiana-rpc-print`）

#### WP22-AC06 命令表 33 → 36，旧 33 条零变化，`ALL` 保持字典序

- Given：`RpcCommandType::ALL`（`rpc_types.rs:159`），当前 33 个变体按 wire 字面量字典序排列。
- When：新增 `GetPermissionMode`（插在 `GetMessages` 之后）、`SetPermissionMode`（插在 `SetModel` 之后）、`WorkGraph`（`"work.graph"`，`w` 开头排最后）；`RpcCommand` 里 `WorkGraph` 必须显式 `#[serde(rename="work.graph")]`。
- Then：`ALL.len() == 36`；`as_str()` 覆盖全部变体且字面量互不重复；`ALL.iter().map(as_str)` **严格升序**；原有 33 条字面量逐字不变；`ALL` 的数组长度 `rpc_types.rs:159` 从 33 改 36；**所有「33 个命令/分支」计数的 doc 与注释**同步改成 36：`rpc_types.rs:32`（模块 doc）、`:74`、`:154`（`ALL` doc）、`:156`（`ALL` 注释）、`:241`（`RpcCommand` doc）、`:526`（`RpcResponse` doc 的「33 个成功分支」）、`:1094`（测试模块注释里提到的旧测试名）、`rpc_mode.rs:12`、`rpc_mode.rs:1264`、`rpc_client.rs:1`、`rpc_client.rs:418`（`RpcClient` 的 33 个类型化方法不变，注释可写「协议 36 条，其中 33 条有类型化方法」）。
- 验证：把 `command_types_cover_33_literals`（`:1106`）改名为 `command_types_cover_36_literals`，加入 `len()==36`、去重、`windows(2).all(|w| w[0] < w[1])`；新增 `command_types_legacy_33_literals_unchanged`（硬编码 33 个字面量数组，逐项 `assert_eq!(as_str())`，并断言每个都在 `ALL` 里恰好一次）；新增 `work_graph_command_serializes_dot_literal`（`RpcCommand::WorkGraph` 序列化含 `"type":"work.graph"`）。
  `cargo nextest run -p kiana-rpc-print -E 'test(command_types|work_graph_command)'`
- 通过判据：退出码 0；三个用例通过；`git diff` 里旧 33 个字面量数组无删改。
- 兼容：这正是「旧客户端照常工作」的机器检查——只增不改；`response_preserves_null_and_empty_error`（`:1174`）继续通过。

#### WP22-AC07 畸形/重复/非字符串 id 响应：静默消费、不广播、不崩溃

- Given：一个活跃的 `permission_card` 请求 id。
- When/Then（逐条喂 `handle_input_line`，读输出行）：
  1. 先发正确响应，再发同一 id 的第二条响应 → 第一条生效；第二条**静默消费**（不广播、不二次审批、不 panic）。
  2. `{"type":"extension_ui_response"}`（无 id）→ 静默消费。
  3. `{"type":"extension_ui_response","id":42}`（非字符串 id）→ 静默消费。
  4. `{"type":"extension_ui_response","id":"不存在"}` → 静默消费（**不再**当作普通事件广播，这与旧稿相反）。
  5. 非 JSON 行 `not json` → 输出一条**无 id** 的 `{"type":"response","command":"parse","success":false,"error":...}`，进程存活。
  6. 顶层 `null` → 不产生输出行，进程存活。
  7. 非对象 `42` → 输出 `Unknown command: undefined` 错误，进程存活。
  8. 有效响应 + 未知键 `"extra":1` → 允许或拒绝均可（以 serde 实际配置为准），但不得 panic、不得留下 pending。
- 验证：`rpc_mode.rs` 单测 `handle_input_line_consumes_bad_ui_responses`（直接喂 8 条输入串并比对输出）+ 进程级 `desktop_duplicate_ui_response_is_ignored`（断言 `approval.txt` 内容为 `approved` 且只执行一次：`mock.request_count()` 与文件 mtime 不变）。
- 通过判据：退出码 0；进程仍能响应其后的 `get_state`；单测里 pending map 为空；`command:"parse"` 行没有 `id` 键。
- 实现约束：不要为「容错」加广播；这一段是既有实现（`rpc_mode.rs:1207` 起），测试只是把它钉住。

#### WP22-AC08 `set_permission_mode` / `get_permission_mode` 正常路径与读回

- Given：`settings.json` 为 `{"permissions":{"mode":"default"}}` 的临时工作区；`KIANA_RPC_PERMISSION_CARDS` 无关。
- When/Then：
  1. `get_permission_mode` → `data` **全字节等于** `{"mode":"default","bypassDisabled":false,"permissionsDisabled":false}`（键序固定）。
  2. `set_permission_mode{mode:"read-only"}` → `success:true`、`data.mode=="read-only"`、`data.permissionsDisabled==false`；随后 `get_permission_mode` 一致；`get_state` 的其它字段不受影响。
  3. read-only 下发 `E2E-WRITE-INSIDE` → 收到 `permission_denied`，`out.txt` 不存在。
  4. 设置回 `default` 后 `E2E-READ-INSIDE` 正常完成（恢复可用）。
  5. 全流程结束后 `agent/settings.json` 的字节与 sha256 与开始时完全相同，且进程重启后 `get_permission_mode` 回到 `default`（内存态，不落盘）。
- 验证：`crates/kiana-coding-agent/tests/desktop_e2e.rs::desktop_permission_mode_roundtrip_and_readonly_denies_writes`（覆盖 1/2/3/5）+ `desktop_permission_mode_restart_forgets`（5 的后半）。
  `cargo nextest run -p kiana-coding-agent -E 'test(desktop_permission_mode)'`
- 通过判据：退出码 0；`data.mode` 字符串逐字相等；`out.txt` 不存在；`sha256(settings.json)` 前后相等（复用 `product_e2e.rs:543` 的 `sha256_bytes`）。
- 兼容：`mode` 缺失/非字符串/别名（如 `"bypass-permissions"`）→ AC09 的 `E_INVALID_MODE:`，不 panic。

#### WP22-AC09 权限模式边界：非法值、关闭、bypass、读回失败

- Given：两个 fixture：A=`{"permissions":{"mode":"default"}}`；B=`{"permissions":{"mode":"off"}}`；C=`{"permissions":{"mode":"off","disableBypassPermissionsMode":true}}`。
- When/Then：
  1. fixture A，`set_permission_mode{mode:"YOLO"}` / 缺 `mode` / `mode:42` / `mode:"bypass-permissions"` → 均 `success:false`、`error` 以 `E_INVALID_MODE:` 开头；进程存活并继续响应 `get_state`。
  2. fixture A′=`{"permissions":{"mode":"read-only","disableBypassPermissionsMode":true}}`：`get_permission_mode` 的 `bypassDisabled==true` 且 `mode=="read-only"`；`set_permission_mode{mode:"bypass"}` → `success:false`、`error` 以 `E_BYPASS_DISABLED:` 开头；**随后**再 `get_permission_mode` 仍为 `{"mode":"read-only",...}`（若错误地调用了核心，`PermissionEngine::set_mode` 会把 bypass 钳成 `default`，模式会变成 `"default"`——这一步因此能证明核心未被调用）。
  3. fixture B（显式关闭）：`get_permission_mode` → `{"mode":null,"bypassDisabled":false,"permissionsDisabled":true}`；`set_permission_mode{any}` → `success:false`、`error` 以 `E_PERMISSIONS_DISABLED:` 开头；**随后**再 `get_permission_mode` 仍为 `mode:null`（若错误地调用核心，核心会新建默认引擎，模式会变成 `"default"`），且 settings.json 的 sha256 不变。
  4. fixture C（off + disableBypass）：`permissionsDisabled==false`、`mode=="default"`、`bypassDisabled==true`（`policy.rs:986` 的 fail-closed 分支）；`set_permission_mode{mode:"default"}` → `success:true`。
  5. 读回不一致（防御分支）：抽成纯函数 `ensure_mode_applied(requested, actual)` 做单测，断言返回 `E_MODE_NOT_APPLIED:` 前缀；核心正常时进程级无法制造不一致，不要求进程级用例。
- 验证：`crates/kiana-rpc-print` 单测 `permission_mode_precheck_matrix`（非法值/bypass 关闭/permissions 关闭三组纯函数矩阵）+ `permission_mode_readback_mismatch_is_error`；进程级 `desktop_permission_mode_invalid_values`（fixture A，4 种非法输入 + 每次失败后 `get_state` 仍响应）、`desktop_permission_mode_bypass_disabled`（fixture A′）、`desktop_permission_mode_disabled_fixture`（fixture B）、`desktop_permission_mode_off_with_disable_bypass`（fixture C）。
  `cargo nextest run -p kiana-rpc-print -E 'test(permission_mode_)'`；`cargo nextest run -p kiana-coding-agent -E 'test(desktop_permission_mode_)'`
- 通过判据：退出码 0；错误前缀逐字相等；每例失败后 `get_permission_mode` 与失败前**逐字节相等**；fixture C 的三个布尔值逐字相等。
- 实现约束：RPC 入口用 `as_str()` 全等白名单，不用 `PermissionMode::parse`；把「校验 → 调核心 → 读回」抽成 `apply_permission_mode(session: &Arc<dyn AgentSessionFacade>, raw_mode: Option<&Value>) -> Result<Value, String>`，其中非法值/bypass 关闭/permissions 关闭/读回不一致的判断做成纯函数供单测；`AgentSessionFacade`（`rpc_mode.rs:143`）加**默认方法**（同步 `permission_mode`/`permissions_disabled`/`bypass_permissions_disabled`/`set_permission_mode`，全部委托 `self.agent_session()`），**不要**去改 `kiana-coding-agent` 里的 `RuntimeSessionFacade` 实现。rpc-print 单测**不要**构造 `AgentSession`（crate 外无法构造，也不存在 fake facade 测试基建）：单测只覆盖纯函数，「核心未被调用」由进程级「失败后模式不变」证明。`crates/kiana-rpc-print/Cargo.toml` 加 `kiana-permissions = { workspace = true }`（`PermissionMode` 类型；根 `Cargo.toml:57` 已 pin，版本不变），并在 S10 同步 `ARCHITECTURE.md` §4 的依赖边。

---

### C 组：sidecar 生命周期（`kiana-desktop-core`）

> 本组全部是纯 Rust，可在 CI（无 GUI）跑。测试统一用 `tempfile` 建 `<tmp>/agent` 与 `<tmp>/project`；`kiana-desktop-core` 拿不到 `CARGO_BIN_EXE_kiana-rpc`，所以真进程用例放 `desktop_e2e.rs`（S4 同时改 `kiana-coding-agent/Cargo.toml` 的 dev-dependency）。单测一律注入 `FakeSpawner`/`FakeSleeper`。

#### WP22-AC10 就绪握手、启动失败诊断、缺失可执行文件

- Given：sidecar 已 spawn，stdin/stdout 管道就绪。
- When：`HostLink::wait_ready(45s)` 写入 `{"id":"__ready__","type":"get_state"}`（写出走 kiana-json，id 在前）。
- Then：收到 `id=="__ready__"` 且 `type=="response"` 的行 → 就绪，返回 `Ok(HostStatus)`；45 s 内无配对响应 → `Err(SidecarError::StartupTimeout { last_stderr })`，`last_stderr` 是最后 ≤16384 字节的 stderr，且子进程组被杀死（无存活 pid）。
- 验证：
  - 单测 `wait_ready_times_out_with_capped_stderr`：注入一个只写 stderr 的假进程（写 40 KiB），断言错误字符串长度 ≤ 16384+固定前缀、以最后一行结尾、`stop()` 被调用。
  - 单测 `missing_binary_maps_to_host_not_found`：`KIANA_DESKTOP_HOST_BIN=/nonexistent/kiana-rpc` → `Err(SidecarError::NotFound)`，`spawn_count==1`（不重试）；路径存在但无 `+x` → `E_HOST_NOT_EXECUTABLE`；路径是目录 → 同前者。
  - 进程级 `desktop_sidecar_reports_startup_failure`：`KIANA_DESKTOP_HOST_BIN=/bin/sh`（立即退出）→ 结构化错误 `kind` 为 `StartupTimeout` 或 `Exited`，`code` 非空，`stop()` 幂等。
- 通过判据：退出码 0；`last_stderr.len() <= 16384`；`assert!(!process_alive(pid))`；`code=="E_HOST_NOT_FOUND"` 且 `spawn_count==1`。
- 安全：`last_stderr` 进错误对象前按 AC12 的规则清洗（`sk-`/`Bearer`/`api key`），但保留最后一行原文供诊断。

#### WP22-AC11 崩溃重启（≤3 次，250/500/1000 ms）与正常停止不重启

- Given：一个会在启动后 300 ms 内 `exit(7)` 的假 sidecar（单测）/ 一个被 `SIGKILL` 的真 `kiana-rpc`（进程级，见 AC16）。
- When：monitor 检测到退出。
- Then：
  - 重启尝试间隔 250 ms、500 ms、1000 ms；第 4 次失败 → 状态 `Failed{attempts:4}`，不再 spawn；状态事件 `{"state":"failed","attempts":4,"code":"..."}`。
  - `HostLink::stop()`/`Drop` 导致的退出**不**触发重启（`stop_requested` 标志优先）。
  - 手动 `restart` 命令重置计数并立即 spawn。
- 验证：
  - 单测 `monitor_restarts_with_backoff_then_gives_up`（`FakeSleeper` 记录请求的时长 + 假 spawner 记录次数，断言三次间隔 = 250/500/1000 ms 且第 4 次不再 spawn；**禁止** `tokio::time::pause()`）。
  - 单测 `stop_does_not_restart`。
  - 进程级重启恢复见 AC16。
- 通过判据：退出码 0；`FakeSleeper` 记录的时长序列 `== [250,500,1000]`；`spawn_count == 4`；状态在 5 s 内不再变化。
- 实现约束：monitor 用 `tokio::select!` 监听 `child.wait()`、`stop_token.cancelled()`、`restart_rx`；退避睡眠走注入的 `Sleeper`，生产实现是 `tokio::time::sleep`。

#### WP22-AC12 幂等停止、无孤儿、日志轮转与清洗

- Given：已启动的 sidecar（进程组 leader）；`KIANA_DESKTOP_LOG_DIR=<tmp>/logs`。
- When/Then：
  1. 连续调用 `stop()` 两次 → 两次都返回 `Ok(())`；进程组内所有 pid 在 5 s 内消失；`Drop` 不 panic。
  2. sidecar 写 20 MiB stderr（用注入 writer 模拟）→ `kiana-rpc.log` ≤ 8 MiB，`kiana-rpc.log.1`、`.2` 存在，`.3` 不存在；每份末行完整（不截断半行）；日志首行含启动时间、可执行文件路径、cwd。
  3. 日志与错误对象里 `sk-SECRET-DO-NOT-LEAK`、`Bearer abc`、`api_key=...` 被替换为 `[REDACTED]`。
- 验证：
  - 单测 `stop_is_idempotent`（假实现计数 kill 调用，第二次不重复发信号）。
  - 单测 `log_rotates_at_8mib_keep_3`（`Vec<u8>` ring 代替真文件，断言轮转调用序列）。
  - 单测 `log_scrubs_secret_patterns`。
  - 进程级 `desktop_sidecar_stop_leaves_no_orphans`（`desktop_e2e.rs`）：`stop()` 后 `kill(pid,0)` 返回 `ESRCH`；再 `assert!(stop().await.is_ok())`；Linux 上额外检查 `/proc/<pid>` 不存在。
  - `cargo nextest run -p kiana-desktop-core -E 'test(stop_|log_)'`
- 通过判据：退出码 0；两次 stop 都 Ok；`!process_alive(pid)`；`log.len() <= 8*1024*1024`；`.3` 不存在；三个 secret 标记都不在输出里。
- 兼容：Windows 走 Job Object（本机不验，代码路径不 `cfg` 掉；编译期必须通过 `cargo check --target x86_64-pc-windows-msvc`，Windows 打包机跑 AC30）。

---

### D 组：会话、流式、停止与崩溃恢复

#### WP22-AC13 会话扫描：`list_all_in` 语义、排序、跳过计数、路径规则

- Given：`<agent>/sessions/--<escaped-cwd>--/` 下四个文件：
  1. 正常会话（`{"type":"session","version":3,"id":"s1",...}` + 2 条 `type:"message"`，mtime 较旧）
  2. 正常会话（mtime 最新，`id:"s2"`）
  3. 首行截断的 JSONL（`{"type":"sess`）
  4. 未知版本 `{"type":"session","version":99,"id":"s99",...}` + 1 条消息
- When：`sessions::scan(agent_dir, cwd)`（内部 `list_all_in(dir, None, None)`）。
- Then：只返回 **3 条**（#3 被 `build_session_info_inner` 丢弃）；按 `modified` 降序；`#4`（v99）**可读**（没有版本检查）；`skipped == 1`（候选 `.jsonl` 文件 4 − 可读 3）；`createdMs`/`modifiedMs` 为 `number|null`，`NaN` 映射为 `null`（不是 `null` 以外的非有限值）；函数不 panic。
- 验证：`crates/kiana-desktop-core/tests/sessions_scan.rs`：
  - `scan_reads_all_in_and_counts_skipped`（4 文件 fixture，断言 id 序列、`skipped==1`、v99 在列、截断文件不在）；
  - `entry_maps_non_finite_timestamps_to_null`（直接调 `SessionEntry::from_info`，构造 `created=NaN, modified=NaN`，断言 JSON 里是 `null`）；
  - `scan_missing_dir_is_empty`（目录不存在 → 空 `Vec` + `skipped==0`）；
  - `scan_uses_default_session_dir_path`（cwd 含 `:` 与空格，目录名与 `get_default_session_dir_path(cwd, agent_dir)` 输出逐字相等）。
  `cargo nextest run -p kiana-desktop-core -E 'test(scan_|entry_)'`
- 通过判据：退出码 0；`ids == ["s2","s1","s99"]`（按 modified 降序）；`skipped==1`；JSON 断言里出现 `"createdMs":null`。
- 兼容：坏 message 行不导致整份文件不可读（fixture #1 里加一条**非法 JSON**行，仍返回 2 条消息；缺字段的 message 行另当别论，以 `build_session_info_inner` 的实际行为为准，不在本 AC 断言）。
- 实现约束：`SessionEntry` 字段 `path,id,cwd,name,parentSessionPath,createdMs,modifiedMs,messageCount,firstMessage`，由 `kiana_json::stringify` 输出；`id` 缺失时用文件名兜底（空字符串也原样保留，不丢条目）。

#### WP22-AC14 恢复会话、幂等、外部追加、非法 header

- Given：一个已有 4 条消息的会话文件；桌面进程用 `--session <path>` 语义启动 sidecar（`current_dir=workspace`）。
- When/Then：
  1. `switch_session{sessionPath}` → `get_messages`：消息条数与文件内 entry 一致；重复 `switch_session` 两次结果相同（幂等）。
  2. 会话文件尾部被外部进程追加 1 条合法 entry 后，**再 `switch_session` 一次** → 多出 1 条且不重复旧条目（`get_messages` 单次调用不会重新读盘）。
  3. 追加一条半行（无结尾换行、JSON 不完整）后再 `switch_session` → 仍只多 1 条（半行被忽略）。
  4. `switch_session{sessionPath:"/不存在"}` → `success:true`（**会新建会话**）；紧接的 `get_messages` 为空（新会话文件首次落盘前可能还不存在，不要断言 `sessionFile` 已指向它）。
  5. `switch_session{sessionPath:42}`（非字符串）→ `success:false`、`error` 非空，进程继续工作。
  6. `switch_session{sessionPath:"<非空但无 header 的文件>"}` → `success:false`、`error` 非空且小写后含 `invalid`，文件 sha256 不变。
- 验证：`crates/kiana-coding-agent/tests/desktop_e2e.rs`：`desktop_reopen_session_is_idempotent_and_sees_external_append`（1/2/3）、`desktop_switch_session_creates_missing_and_rejects_non_string`（4/5）、`desktop_switch_session_headerless_file_is_invalid`（6）。
  `cargo nextest run -p kiana-coding-agent -E 'test(desktop_switch_session|desktop_reopen_session)'`
- 通过判据：退出码 0；两次 `get_messages` 的 `data.messages` 长度相等；追加后长度 = 原长度+1；半行后长度不变；headerless 文件 sha256 前后相等。
- 兼容：`--session` 启动的会话文件就是恢复目标；AC16 的重启恢复复用同一路径。

#### WP22-AC15 流式事件状态机（前端）

- Given：一串按时间顺序的 wire 事件（fixture JSONL，从真实 `kiana-rpc` 抓取后裁剪）。
- When：`applyEvent(state, event)` 逐条应用。
- Then：得到确定的 transcript：assistant 文本增量拼接正确、工具卡进入 `running` 再 `done`、`turn_end` 后 `isStreaming=false`、`agent_settled` 后无 pending 工具；同一事件重复投递不产生重复文本（按 `entry_id`/`message_id` 去重）；未知事件类型忽略但不崩。
- 验证：
  - `desktop/ui/src/state/event-apply.test.ts`（vitest），断言结果与 `desktop/ui/src/state/__fixtures__/expected-state.json`（**手写金样**）深相等。
  - `npm --prefix desktop/ui test -- --run && node desktop/ui/scripts/assert-vitest.mjs`
- 通过判据：`assert-vitest.mjs` 退出码 0，且输出 `passed>=12, failed==0`，且断言了名为 `applyEvent` 的套件存在。
- 进程级对照：`desktop_prompt_streams_message_updates` 断言收到 ≥2 条 `message_update`、1 条 `turn_end`、1 条 `agent_settled`，且 `message_update` 的 `delta` 拼接后等于 `"ok"`（mock 的默认回复）。
- 反例：重复投递同一条 `message_update` 两次 → 文本只出现一次；`tool_execution_end` 先于 `tool_execution_start` 到达 → 不崩、进入 done 态。

#### WP22-AC16 停止（abort）与流式中途崩溃恢复

- Given：一个慢回复的 mock（`text_sse` 分多块、每块间隔 100 ms，测试内自建）；另一个用例在流式中途 `SIGKILL` sidecar 进程组。
- When/Then：
  1. 发出 `prompt` 后 200 ms 发 `abort`：500 ms 内 `get_state.isStreaming == false`；已产生的 assistant 文本保留（不整段丢弃）；被中断的回合有 `turn_end`（或 `agent_end` + `agent_settled`）；abort 后 1 s 内无新的 `message_update`。
  2. 无流式时发 `abort` → `success:true` 且无副作用（不 panic、不清空 transcript）。
  3. 流式中 `SIGKILL` 进程组：宿主在 ≤3 次退避内重启（首次 250 ms）；重启后自动 `switch_session` 到同一 `session_file` 并 `get_messages`；transcript = 磁盘上已落盘的条目（允许比崩溃前 UI 少未落盘的增量，**不允许**出现磁盘上没有的内容）；续发 prompt 成功并收到 `agent_settled`。
- 验证：`desktop_abort_stops_stream_and_keeps_partial_text`、`desktop_abort_without_stream_is_noop`、`desktop_sidecar_restarts_after_kill_and_recovers_session`（用 `kiana-desktop-core` 的 `Sidecar` + 真 `kiana-rpc`，在 `desktop_e2e.rs` 里跑）。
  `cargo nextest run -p kiana-coding-agent -E 'test(desktop_abort|desktop_sidecar_restarts)'`
- 通过判据：退出码 0；`isStreaming==false`；`transcript_text.len() > 0`；abort 后 1 s 内新增 `message_update` 计数 == 0；重启后 `get_state.sessionId` 与崩溃前相同；`session_text()` 条目数 == `get_messages().len()`；重启后 `messages` 数量 ≥ 2。
- 兼容：崩溃时若会话文件尾部是半行，恢复后 `get_messages` 仍成功并忽略坏行（`set_session_file` 的既有行为，AC14.3 已锁）。

---

### E 组：队列、模型、思考、工具卡、审批 UI、连接 banner

#### WP22-AC17 队列：steer / follow_up / clear_queue

- Given：流式中。
- When：发 `steer{message:"S1"}`、`follow_up{message:"F1"}`，随后 `clear_queue`；再发 `steer{message:""}`（空串被接受）与 `steer{}`（缺字段）。
- Then：`queue_update` 事件反映 `steering`/`followUp` 数组；`clear_queue` 后两者为空；被清掉的文本不出现在已发送的模型请求里；`steer{mode:""}` 成功（空串允许）；`steer{}` → `success:false`、`error` 以 `startsWith` 相关文案开头（以实际 `required_text_field` 输出为准，测试只断言非空且不以成功返回）。
- 验证：进程级 `desktop_queue_update_reflects_steer_and_follow_up_then_clear`；前端 `queue-reducer.test.ts` 断言 dock 上排队条数与 `queue_update` 一致。
  `cargo nextest run -p kiana-coding-agent -E 'test(desktop_queue_update)'`
- 通过判据：退出码 0；`clear_queue` 后事件字段 `steering` 与 `followUp` 都为空数组；mock 的请求文本里不含 `S1`/`F1`；空串 steer 返回 `success:true`。
- 实现约束：规范字段是 `message`（`text` 作为兼容别名）；发送端只用 `message`。

#### WP22-AC18 模型切换

- Given：`models.json` 只有一个 provider（mock，`e2e/e2e-model`）。
- When：`get_available_models` → `set_model{provider:"e2e",modelId:"e2e-model"}` → `get_state`。
- Then：`get_state.model` 为所选模型；`set_model` 不存在 id → `success:false` 且 `get_state.model` 不变；切换后下一个 prompt 仍成功（mock 收到第二次请求）。
- 验证：进程级 `desktop_set_model_roundtrip_and_unknown_id_is_rejected`；前端 `settings-panel.test.tsx` 断言空列表显示「未配置模型」空态。
  `cargo nextest run -p kiana-coding-agent -E 'test(desktop_set_model)'`
- 通过判据：退出码 0；`state.model` 字符串相等；`mock.request_count()` 增加 1；未知 id 的 `error` 含 `Model not found:`。
- 兼容：`get_available_models` 返回空列表时 UI 不崩（前端用例）。

#### WP22-AC19 思考级别（钳制语义，别按旧稿写）

- Given：默认配置。
- When/Then：
  1. `get_available_thinking_levels` 返回非空列表；取第一个合法值 `L`，`set_thinking_level{level:L}` → `success:true`，收到 `thinking_level_changed`，`get_state.thinkingLevel == L`。
  2. `set_thinking_level{level:"bogus"}` → **`success:true`**（实现恒成功），状态被钳到 `"off"`，`get_state.thinkingLevel == "off"`。
  3. 缺 `level` / `level:42` → 同样 `success:true` + 钳到 `"off"`。
- 验证：进程级 `desktop_set_thinking_level_clamps_unknown_to_off`（覆盖 1/2/3）。
  `cargo nextest run -p kiana-coding-agent -E 'test(desktop_set_thinking_level)'`
- 通过判据：退出码 0；合法值时事件存在且 `get_state` 字段相等；非法值三次都 `success:true` 且 `get_state.thinkingLevel=="off"`。
- 说明：`parse_thinking_level`（`rpc_mode.rs:3289`）的既有语义是钳制，**不要**为了「更合理」改成报错——那会破坏现有 TUI/脚本的兼容性。

#### WP22-AC20 工具卡片

- Given：五类工具事件（bash / read / write / edit / task）+ 一个未知工具 `mcp__foo` 的 fixture。
- When：`ToolCard` 渲染。
- Then：五类各有图标与摘要（bash 显示命令、read/write/edit 显示路径、task 显示子代理标记）；未知工具走通用卡片；输出默认折叠；edit 的 diff 只读、不可编辑；`task` 的嵌套工具不递归渲染成新卡片组。
- 验证：`desktop/ui/src/components/__tests__/ToolCard.test.tsx`（每类一个快照 + 未知工具用例）；`npm --prefix desktop/ui test -- --run && node desktop/ui/scripts/assert-vitest.mjs`。
- 通过判据：`assert-vitest.mjs` 退出码 0；断言套件 `ToolCard` 存在且 `passed>=6`；快照中 bash 卡片含 `printf approved`、task 卡片含 `subagent` 文案。
- 反例：工具输出含 `</script>` 与 ANSI 转义 → 原样按文本渲染，不注入 DOM。

#### WP22-AC21 审批 UI 与状态机

- Given：`permission_card` 请求（`alwaysScopes=["session","project"]`）与 opencode 风格的 `approval-machine.ts`。
- When/Then：
  1. 卡片恰好三个按钮：`Allow once`、`Always allow`、`Reject`；`alwaysScopes=[]` 时只有两个（无 `Always allow`）。
  2. `Always allow` 展开作用域：顺序 `This session`、`This project`（按 Session/Project/Local，过滤到请求的 scopes）。
  3. Escape = reject（发出 `{"choice":"reject"}`，不是关闭卡片）；`dangerous=true` 时初始焦点在 Reject；拒绝原因输入框只在 Reject 后出现，`trim` 为空时不带 `reason`。
  4. 状态机：first reply wins；陈旧 attempt 的回复被忽略；`dispose()` 清理；去重上限 256；超时常量为 **600000 ms**（不是 opencode 的 15000）。
- 验证：`PermissionCard.test.tsx` + `approval-machine.test.ts`；`assert-vitest.mjs` 断言套件 `PermissionCard`/`approval-machine` 存在；另跑 `grep -n "15000\|15_000" desktop/ui/src/state/approval-machine.ts` 必须无命中、`grep -n "600000\|600_000"` 至少 1 命中。
- 通过判据：`assert-vitest.mjs` 退出码 0；两条 grep 断言如上；Escape 用例断言发出的 `value.choice=="reject"`。
- 安全：`args` 显示在卡片折叠区，测试 DOM 快照里允许出现 `command` 字段，但日志/事件断言里不允许（AC05/AC28）。

#### WP22-AC22 连接 banner 与状态呈现

- Given：`host_status` 的四种状态（starting/ready/restarting/failed）与一个未知状态字符串。
- When：UI 收到 `host://status` 事件。
- Then：`failed` 显示错误码（如 `E_HOST_NOT_FOUND`）与「打开日志」动作；`restarting` 显示「第 n 次重连」；`ready` 隐藏 banner；重启成功后显示一次性「连接已恢复」，下一次 ready 不再重复；未知状态原样显示、不崩。
- 验证：`ConnectionBanner.test.tsx`（四态 + 未知态）；`npm --prefix desktop/ui test -- --run && node desktop/ui/scripts/assert-vitest.mjs`。
- 通过判据：`assert-vitest.mjs` 退出码 0；断言套件 `ConnectionBanner` 存在；`failed` 用例的按钮触发 `logs_open` IPC（mock 调用计数 1）。
- 反例：`host://status` 载荷不是对象 → banner 不崩、按 `failed` 兜底显示 `E_INVALID_STATUS`。

---

### F 组：Work 只读视图

#### WP22-AC23 `work.graph` 命令：字节稳定、空集、未启用

- Given：`KIANA_CONTINUITY=1` 且 `KIANA_CONTINUITY_DIR` 指向的目录下有一个由 `DurableWorkStore`（`work_store.rs:1570`，`with_clock` 固定时钟）写入的父会话 + **至少 1 个 run** 的 Work（零 run 的 `WorkHeader` 不产生节点）；另有空目录 fixture。
- When：发 `{"type":"work.graph","id":"9"}`。
- Then：
  1. `success:true`；响应原始行里包含子串 `"data":` + `WorkGraphSet::stringify()` 的**完整字节**（即 `normalize_numbers(to_json())` 后的规范串）；`data` 的键序先 `graphs` 后 `skippedSessions`。
  2. 空目录 → `data` 全字节等于 `{"graphs":[],"skippedSessions":0}`。
  3. 连续性关闭（不设 `KIANA_CONTINUITY`，`KIANA_CONTINUITY_DIR` 也清掉）→ `success:false`、`error` 以 `E_WORK_DISABLED:` 开头；进程继续响应 `get_state`。
  4. 同一 fixture 连续两次调用 → 两行逐字节相等（固定 `WorkClock`，无随机/时间漂移）。
- 验证：`crates/kiana-coding-agent/tests/desktop_e2e.rs::desktop_work_graph_is_canonical_and_readonly`（1/2/4；同一测试内直接 `WorkGraphView::all_sessions(store).refresh()` 取 `GraphRefresh::Set` 作对照）+ `desktop_work_graph_disabled_without_continuity`（3）。
  `cargo nextest run -p kiana-coding-agent -E 'test(desktop_work_graph)'`
- 通过判据：退出码 0；`assert!(raw_line.contains(&format!("\"data\":{}", set.stringify())))`；空集行包含 `"data":{"graphs":[],"skippedSessions":0}`；两次调用字节相等。
- 实现约束：facade 默认方法 `async fn work_graph_json(&self) -> Result<Option<Value>, String>` 用 `self.agent_session().work_graph_set_view()?.refresh().await`（`agent_session()` 是 `AgentSessionFacade` 的必选方法，返回 `AgentSession`；**不要**假设 facade 上有一个 `work_graph_set_view` 默认方法），取 `GraphRefresh::Set(set)` 后返回 `Ok(Some(kiana_json::normalize_numbers(set.to_json())))`；view 为 `None` → `Ok(None)` → `E_WORK_DISABLED`；`refresh()` 出错 → `Err(format!("E_WORK_GRAPH: {err}"))`。**不要**去 `pub` 化 `work_dir()`，也不要在 desktop-core 里读盘。fixture 若 `DurableWorkStore` 公开 API 不足以追加 run，就把 `kiana-session` 已有测试里的 Work 构造 helper 复制进本测试（不改 `kiana-session`）。

#### WP22-AC24 工作区投影、确定性 `skippedSessions` 与符号链接

- Given：`work.graph` 的 `data`（含两个父会话的 3 个 graph，其中一个父会话不属于当前工作区）与当前工作区的 `SessionEntry.id` 集合。
- When：`work_snapshot::project(data, workspace_session_ids)`。
- Then：只保留 `graphs[i].nodes[0].parentSessionId` 属于当前工作区的 graph；顺序沿用 canonical 顺序；`skippedSessions` 原样保留；没有节点的 graph 被丢弃；两次投影字节相等。
- 验证：
  - `crates/kiana-desktop-core/tests/work_snapshot.rs::projection_filters_to_workspace`（手写 fixture JSON，含外来父会话与空节点 graph）；
  - `projection_preserves_order_and_bytes`（两次调用逐字节相等）；
  - 进程级 `desktop_work_graph_counts_symlinked_roots_as_skipped`：在 work 根目录放一个符号链接目录 → `data.skippedSessions >= 1`，且响应仍是 canonical 字节（`durable_store.rs:749-753` 不跟随符号链接）。
  `cargo nextest run -p kiana-desktop-core -E 'test(projection_|work_)'`
- 通过判据：退出码 0；投影后 `graphs.len()==2`；外来 `parentSessionId` 不在结果里；`skippedSessions` 值与输入一致；符号链接用例 `skippedSessions>=1`。
- 兼容：账本里出现未来新增字段（fixture 加 `"futureField":1`）→ 投影原样带出（前向兼容），不做 schema 过滤。

#### WP22-AC25 只读性：UI 与 IPC 没有任何 Work 写入口

- Given：前端源码 + `desktop/src-tauri/build.rs` 的 `COMMANDS` 清单。
- When：跑 `desktop/ui/src/work-readonly.test.ts` 扫描：`src/**/*.tsx` 与 `src/**/*.ts` 中不得出现 `work.approve|work.deny|work.accept|work.reject|work.verify|work.execute`；`COMMANDS` 清单里不得出现上述名字；`WorkView` 渲染未知 `lifecycle` 时输出原始字符串。
- Then：任何一条命中即失败；Work 详情页只有「刷新」按钮，没有写操作。
- 验证：`npm --prefix desktop/ui test -- --run`（含 `work-readonly.test.ts` 的文件扫描用例）；`node desktop/ui/scripts/assert-vitest.mjs` 断言套件 `work-readonly` 存在。
- 通过判据：`assert-vitest.mjs` 退出码 0；扫描用例 `filesScanned > 10`；未知 lifecycle 用例断言 DOM 含原始字符串。
- 说明：这条不是形式主义——它把「MVP 只读」变成一条会在 CI 变红的约束，防止后续切片顺手加按钮。

---

### G 组：desktop.json、headless、IPC

#### WP22-AC26 `desktop.json` v1：v0 迁移、回滚、未知字段、版本拒绝、损坏兜底

- Given：`<agentDir>/desktop.json` 四种初始状态：
  1. v0：`{"recentFolders":["/a","/b"],"futureField":1}`（无 `version`）；
  2. v1：`{"version":1,...}`；
  3. 未来版本：`{"version":2,...}`；
  4. 损坏：`not json`。
- When：`DesktopState::load(agent_dir)` 与 `save()`。
- Then：
  1. v0 → 自动迁移为 v1（`version:1`、`recentFolders` 保留顺序、`futureField` 原样保留）；迁移前把原始字节写到 `desktop.json.bak`；`.bak` 与原 v0 文件**逐字节相等**且可被 v0 解析（回滚路径：把 `.bak` 拷回去即恢复 v0）。
  2. v1 读取不写盘（mtime 不变）；未知字段保留；`stringify_pretty(_,2)` 输出，两次 `save()` 字节相等。
  3. v2 → 不写盘（文件字节不变），`load` 返回默认值 + `Err(E_DESKTOP_STATE_VERSION)`；UI 显示提示但不崩。
  4. 损坏 → 原文件复制到 `desktop.json.bak`，写入默认 v1；不 panic。
  5. 最近列表：push 到最前、去重、截断到 10。
  6. 原子写：不存在 `desktop.json.tmp` 残留；写过程中崩溃不产生半文件（用注入 writer 模拟 rename 前失败，原文件不变）。
- 验证：`crates/kiana-desktop-core/tests/desktop_state.rs`：`desktop_state_v0_migrates_and_bak_is_byte_identical`、`desktop_state_newer_version_refused_bytes_unchanged`、`desktop_state_corrupt_backed_up_and_defaults_written`、`desktop_state_preserves_unknown_fields`、`desktop_state_recents_dedupe_cap_10`、`desktop_state_atomic_write_leaves_no_temp`。
  `cargo nextest run -p kiana-desktop-core -E 'test(desktop_state_)'`
- 通过判据：退出码 0；v0 迁移后 `fs::read(".bak") == original_bytes`；v2 文件 sha256 不变；损坏用例产生 `.bak` 且新文件可解析；无 `.tmp` 残留。
- 实现约束：解析用 `serde_json::Value`（仅容器），序列化必须 `kiana_json::stringify_pretty(&value, 2)`；**禁止**把 `DesktopState` derive 成 serde 结构体直接 `to_string`（会丢未知字段且绕过 kiana-json）。

#### WP22-AC27 无 UI 冒烟路径（`--smoke`）

- Given：已构建的 `kiana-desktop` 二进制（打包机或本机，需 webkit 链接依赖但**不需要显示服务器**）。
- When：`env -u DISPLAY -u WAYLAND_DISPLAY KIANA_DESKTOP_HOST_BIN=<kiana-rpc> kiana-desktop --smoke`；另一轮 `KIANA_DESKTOP_HOST_BIN=/nonexistent/kiana-rpc kiana-desktop --smoke`。
- Then：
  1. `--smoke` 在 `tauri::Builder::default()` 之前处理，不创建窗口、不初始化 webview；成功时 stdout 只输出一行 JSON（kiana-json）`{"ok":true,"sidecar":"ready","sessions":N}`，退出码 0；stderr 只允许诊断日志。
  2. 失败时一行 JSON `{"ok":false,"code":"E_HOST_NOT_FOUND"}`，退出码 2。
  3. 不写 `desktop.json` 之外的持久化状态（窗口状态不落盘）。
- 验证：
  - 静态顺序测试 `crates/kiana-desktop-core/tests/ipc_contract.rs::smoke_branch_precedes_builder`：读 `desktop/src-tauri/src/main.rs`，断言 `index("--smoke") < index("tauri::Builder")`。
  - `bash desktop/scripts/headless-smoke.sh`（脚本内 `env -u DISPLAY`，断言退出码与 JSON 字段；失败轮断言退出码 2）。
  - `cargo nextest run -p kiana-desktop-core -E 'test(smoke_branch)'`
- 通过判据：脚本退出码 0；`--smoke` 成功输出含 `"ok":true` 与 `"sidecar":"ready"`；失败输出含 `E_HOST_NOT_FOUND`；`DISPLAY` 未设置时也能跑。
- 兼容：`--smoke` 不改变正常启动路径；无参数启动仍走 Tauri 窗口。

#### WP22-AC28 IPC 契约：8 条命令、String→String、秘密不外泄

- Given：`desktop/src-tauri/src/main.rs`、`build.rs`、`capabilities/default.json`。
- When：静态检查 + 单测。
- Then：
  1. `invoke_handler` 恰好注册 8 条命令：`bootstrap_state`、`host_request`、`host_respond_ui`、`host_status`、`host_restart`、`workspace_choose`、`workspace_recent`、`logs_open`；与 `build.rs` 的 `COMMANDS` 清单逐项相等；每条都是 `(payload: String) -> Result<String, String>`。
  2. `host_respond_ui` 只接受 `{"type":"extension_ui_response","id":<string>,"value":<object>}`；非法输入返回 `E_INVALID_UI_RESPONSE` 且**不写** sidecar stdin（单测：fake `UiResponseSink` 计数 0）。
  3. `bootstrap_state` 返回 `status`、`sessions`、`recentWorkspaces`、`lastWorkspace`、`lastSession`；`host_request` 返回 `{"line":"<原样响应行>"}`，当响应是成功的 `work.graph` 时追加 `"work":<投影>`；所有返回值都是 `String`（kiana-json 生成）。
  4. 秘密：`main.rs` 中没有任何把 `payload`、`args`、`reason` 写进 stderr/日志的格式串；`host://event` 只转发 `AgentSessionEvent` 的 wire 行（`permission_*` 无 `args`）。
- 验证：`crates/kiana-desktop-core/tests/ipc_contract.rs`：`ipc_commands_match_build_manifest`、`ipc_signatures_are_string_to_string`、`ipc_no_secret_logging`、`host_respond_ui_validation`（读 `../../desktop/src-tauri/src/main.rs` 与 `build.rs`，正则/字符串断言）；另有 `protocol.rs` 单测 `validate_ui_response_rejects_and_accepts`（fake `UiResponseSink` 计数 0/1）。
  `cargo nextest run -p kiana-desktop-core -E 'test(ipc_|validate_ui_response)'`
- 通过判据：退出码 0；8 条命令集合相等；签名正则全匹配；非法 payload 用例 sink 写入次数 0；`grep -nE "(println|eprintln|log::).*\\b(payload|args|reason)\\b"` 在 `main.rs` 无命中。
- 实现约束：校验放在 `desktop-core::protocol::validate_ui_response(payload: &str) -> Result<String, String>`（只接受 `type=="extension_ui_response"`、`id` 为字符串、`value` 为对象；非法一律 `E_INVALID_UI_RESPONSE`、不回显 payload），转发抽象成 `trait UiResponseSink { fn write_ui_response(&mut self, line: &str) -> Result<(), String>; }`（生产实现是 HostLink，单测用 fake 计数）；`main.rs` 的 `host_respond_ui` 必须先调 `validate_ui_response`、`Err` 直接返回，`Ok(line)` 才传给 sink。静态断言只检查「`validate_ui_response` 出现在 `write_ui_response` 之前」这一顺序。
- 安全：`host_respond_ui` 的非法输入错误只返回错误码，不回显 payload。

---

### H 组：打包、门禁、文档

#### WP22-AC29 CI 不拉 tauri，根 workspace 金样不变

- Given：根 `Cargo.toml` 加 `exclude = ["desktop"]`；`desktop/Cargo.toml` 声明自己的 `[workspace]`。
- When：在干净环境跑 CI 等价命令。
- Then：
  - `cargo metadata --no-deps --format-version 1 | grep -c '"name":"tauri"'` == 0
  - `cargo check --workspace --all-targets` 退出码 0（不含 webkit 的 ubuntu-latest 也能过）
  - `cargo nextest run -p kiana-rpc-print -p kiana-desktop-core --profile ci` 退出码 0
  - `cargo fmt --check -p kiana-rpc-print -p kiana-desktop-core` 退出码 0（**只 check**）
- 验证：直接跑上面四条；`.github/workflows/gate-check.yml` 增加 `cargo check -p kiana-desktop-core --all-targets` 与 `cargo nextest run -p kiana-rpc-print -p kiana-desktop-core --profile ci` 两条（不装 webkit）。
- 通过判据：四条命令退出码均为 0；`cargo metadata` 计数为 0；`git diff --stat` 只包含 `Cargo.toml`、CI 文件与新增 crate/目录。
- 兼容：全量 nextest 行为不变；`desktop/` 不出现在根 workspace 的 metadata 里。

#### WP22-AC30 三平台产物与 sidecar 入包

- Given：三台目标机（本机 Linux + 一台 mac arm64 + 一台 Windows x64）已按 `BUILD.md` 装好依赖。
- When：
  ```bash
  bash desktop/scripts/stage-sidecar.sh            # cargo build --release -p kiana-coding-agent --bin kiana-rpc 并按 target triple 改名到 desktop/src-tauri/binaries/
  npm --prefix desktop/ui ci && npm --prefix desktop/ui run build
  cd desktop && cargo tauri build --bundles deb    # Linux
  cargo tauri build --target aarch64-apple-darwin  # macOS
  cargo tauri build --target x86_64-pc-windows-msvc
  ```
- Then：
  - Linux：`dpkg-deb -c desktop/target/release/bundle/deb/*.deb | grep -E 'kiana-desktop|kiana-rpc'` 至少各 1 行；`kiana-rpc` 有可执行位。
  - macOS：`*.app/Contents/MacOS/` 下同时有主程序与 `kiana-rpc`；`hdiutil attach *.dmg` 成功。
  - Windows：NSIS 安装包存在，安装后 `kiana-rpc.exe` 与主程序同目录。
  - 反例：sidecar 未 stage（`binaries/` 为空）→ 构建必须**失败**并提示「missing binaries/kiana-rpc-<triple>」，而不是打出一个开局即崩的包。
- 验证：`bash desktop/scripts/smoke.sh <平台>`（脚本断言产物存在、`kiana-rpc --version` 退出码 0、`ldd`/`otool -L`/`dumpbin` 无缺失库）；Linux 的 `dpkg-deb -c` 断言在脚本内。
- 通过判据：脚本退出码 0；异常 stage 用例构建退出码非 0 且 stderr 含 `missing binaries/`；三平台产物路径与命令输出贴进 PR（机器可读文本）。

#### WP22-AC31 门禁全绿、文档、许可与注释

- Given：完成 S1-S10。
- When：
  ```bash
  cargo fmt --check -p kiana-rpc-print -p kiana-desktop-core -p kiana-ext-api
  cargo clippy -p kiana-rpc-print -p kiana-desktop-core --all-targets -- -D warnings
  cargo nextest run -p kiana-rpc-print -p kiana-desktop-core
  cargo nextest run -p kiana-rpc-print -p kiana-ext-api -E 'test(permission|default_permission_card)'
  cargo nextest run -p kiana-coding-agent -E 'test(/desktop_|e2e_/)'
  cargo test -p kiana-coding-agent --test product_e2e -- --test-threads=2
  npm --prefix desktop/ui run typecheck
  npm --prefix desktop/ui test -- --run
  node desktop/ui/scripts/assert-vitest.mjs
  ```
  文档/许可：
  ```bash
  test -f docs/implementation/kiana-desktop/README.md
  test -f docs/implementation/kiana-desktop/PROTOCOL-WP22.md
  test -f docs/implementation/kiana-desktop/BUILD.md
  test -f desktop/THIRD_PARTY.md
  grep -c "qwen-code\|opencode\|codex\|goose\|oh-my-pi\|cline" desktop/THIRD_PARTY.md   # >= 6
  grep -n "KIANA_DESKTOP_HOST_BIN\|KIANA_RPC_PERMISSION_CARDS" docs/implementation/kiana-desktop/README.md
  grep -n "kiana-desktop-core\|desktop/" ARCHITECTURE.md | head
  grep -n "tauri" ARCHITECTURE.md
  grep -rl "源自 qwen-code\|源自 opencode\|源自 codex\|源自 goose\|源自 oh-my-pi\|源自 cline" desktop/ | wc -l   # >= 8
  grep -n "desktop/ui/node_modules\|desktop/ui/dist\|desktop/target\|desktop/src-tauri/binaries" .gitignore
  ```
- Then：全部退出码 0；`product_e2e` 的 6 个用例全绿；`clippy` 0 warning（若基线非 0，先在 PR 记录基线数量并要求不增加）；每个抄来的文件头有来源注释。
- 验证：上面命令逐条；`git diff` 确认没有 `cargo fmt` 产生的重排（只 `--check`）。
- 通过判据：9 条测试命令全 0；`THIRD_PARTY.md` 至少 6 个项目；来源头文件数 ≥ 8；`.gitignore` 四个 desktop 条目齐全；`docs/START_HERE.md` 仓库地图加 `desktop/` 一行；根 `Cargo.toml` 有 `exclude = ["desktop"]` 并有 `kiana-desktop-core` 成员与 workspace 依赖条目。

### H 组：MVP 验收补强（性能、停止时限、消息耐久）

> 对应 `feature-gap/24-desktop-gui.md` 的 MVP 8 条验收中此前未被任何 AC 完全覆盖的 3 条。H 组只补缺口，不改变 S1-S10 已冻结的协议与行为。

#### WP22-AC32 万条消息的虚拟滚动与渲染上限

- Given：`desktop/ui` 的 transcript 组件可挂载 10,000 条消息 fixture（user/assistant/tool 混合，含 2,000 字符长文本与代码块）。
- When：
  1. `desktop/ui/src/components/Transcript.test.tsx`（vitest + @testing-library/react，jsdom）挂载 10k fixture 并滚到底部，再以 `scrollTop` 分 20 步跳到顶部、回到底部；
  2. 记录 DOM 中 `[data-testid="transcript-row"]` 数量、总 DOM 节点数与挂载耗时（5 次中位数）；
  3. 对照 1,000 条 fixture 重复测量。
- Then：
  - DOM 行数 ≤ `ceil(viewport/estimatedRow) + 2*overscan`（测试参数 800/80/8 → ≤ 34），而非 10,000；总 DOM 节点数 < 3,000；
  - 10k 与 1k 的挂载耗时比值 < 3（只作相对断言，避免 CI 机器差异）；
  - 20 次滚动每一步，渲染窗口都完整覆盖可见区间（窗口首行 index ≤ 首个可见消息 index，末行 index ≥ 最后可见消息 index），快速滚动无空白洞；
  - 手动验收（Ubuntu 22.04 参考机，`cargo tauri dev`）：DevTools Performance 录制 5 秒脚本化滚动，单帧最长任务 < 50 ms、掉帧 < 5%，录制文件路径与截图附 PR。
- 验证：上述 vitest 用例 + 手动录制；`npm --prefix desktop/ui test -- --run` 全绿。
- 通过判据：虚拟窗口不变量与渲染上限两用例绿；手动数据入 PR；不引入新的虚拟列表依赖（自写窗口算法；若引入须先在 `ARCHITECTURE.md` 附录 A 登记并给出理由）。
- 负向：直接渲染 10k 行 → DOM 行数断言红；`overscan=0` 快速滚动出现空白洞 → 不变量用例红。

#### WP22-AC33 停止的 2 秒落定上限与 cancel_timeout 显式报错

- Given：mock provider 首个响应延迟 5 s；UI 流式状态由 `agent_stream`/`agent_settled` 驱动；Stop 触发 `agent.abort`。
- When：
  1. 发送 prompt，等到首个 delta 后点击 Stop；
  2. 变体 A（合作取消）：mock 在收到 abort 后 200 ms 内关闭 SSE；
  3. 变体 B（不可取消）：mock 忽略关闭继续占用连接。
- Then：
  - A：`agent_settled` 在 Stop 后 ≤ 2000 ms 到达，`isStreaming=false`，composer 解锁，保留已收到的部分文本；下一次 prompt 被接受且 mock 收到第 2 次请求；
  - B：Stop 后 ≤ 2000 ms UI 显示 `E_CANCEL_TIMEOUT`（banner 含该码与「进程仍在收尾」），composer 在真实 `agent_settled` 前保持锁定；若 sidecar 判定需强杀，走 AC16 的重启路径且不重复显示同一条错误；
  - A/B 都不残留 `pending == true` 的审批卡（AC04）。
- 验证：`crates/kiana-coding-agent/tests/desktop_abort_deadline.rs::stop_settles_within_two_seconds`、`::stop_reports_cancel_timeout`；`desktop/ui/src/hooks/useAgentStream.test.ts` 用 `vi.useFakeTimers` 推进 2000 ms 的假时钟用例。
- 通过判据：Rust 两用例 exit 0（计时用 `Instant::elapsed`，阈值 2000 ms + CI 宽限 500 ms）；假时钟用例断言 2000 ms 时状态为 timeout；`npm ... test -- --run` 全绿。
- 负向：阈值改成 5000 ms → 假时钟用例红；超时后静默解锁 composer → 用例红。

#### WP22-AC34 用户消息耐久：应答即落盘，重启恰好一份

- Given：`prompt` 命令返回 success 时，用户消息必须已写入 session JSONL（走 `kiana-json` 序列化）；助手未 flush 的流式增量允许丢失（AC16.3）。
- When：
  1. `crates/kiana-coding-agent/tests/desktop_message_durability.rs::user_message_survives_sigkill`：spawn `kiana-rpc`，发送 `prompt`，收到命令应答后立即 SIGKILL；重启同 `--session` 并重开；
  2. 正常路径：prompt → 等 `agent_settled` → 正常退出 → 重启同一 session；
  3. 连续两次 prompt（第二次在第一次 settled 后）。
- Then：
  - session 文件中的用户消息条数**恰好等于**发送次数（1 或 2），文本逐字节相等（含换行与 Unicode）；
  - 若 `prompt` 应答为 success，该条已完整可解析；若应答为 error，允许不存在但不得出现半行；
  - 重启后 UI transcript 不重复渲染同一条用户消息（按 entry id 去重）；
  - 助手最后一条未 flush 的 delta 允许缺失，但不得出现「用户消息缺失而助手消息存在」的组合。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(desktop_message_durability)'`；`-p kiana-desktop-core -E 'test(resume_dedupes_user_entry)'`。
- 通过判据：三组断言全过；session 文件无解析失败行；重启后 mock 请求数不因重放而增加（已存在的用户消息不被当作新 prompt 重发）。
- 负向：先回 success 再异步写盘（kill 后丢消息）→ 用例红；重启把已存在的用户消息再 append 一次 → 计数为 2，红。

### 验收清单（速查）

| AC | 必跑 | 判据 |
|---|---|---|
| 01 | `cargo nextest run -p kiana-rpc-print -E 'test(permission_card_request_locks_wire_line)'`；`-p kiana-coding-agent -E 'test(desktop_permission_card_is_one_request)'` | 全字节字符串相等；无 `select` 请求 |
| 02 | `-p kiana-rpc-print -E 'test(permission_card_choice_parse_matrix)'`；`-p kiana-coding-agent -E 'test(desktop_permission_card_reject|desktop_permission_card_rejects_scope_escalation)'` | 8 行矩阵；`denied.txt`/`approval.txt` 不存在 |
| 03 | `-p kiana-rpc-print -E 'test(extension_ui_request_key_order)'`；`-p kiana-coding-agent -E 'test(e2e_c_rpc_approval|desktop_permission_card_flag_off)'` | 快照零 diff；旧 e2e 绿 |
| 04 | `-p kiana-rpc-print -E 'test(permission_card_times_out)'`；`-p kiana-coding-agent -E 'test(desktop_permission_card_timeout)'` | pending==0；退出码 0 |
| 05 | `-p kiana-ext-api -E 'test(default_permission_card)'`；`-p kiana-rpc-print -E 'test(permission_events_exclude_args)'` | 6 组断言；无 args/secret |
| 06 | `-p kiana-rpc-print -E 'test(command_types|work_graph_command)'` | len==36；升序；旧 33 不变 |
| 07 | `-p kiana-rpc-print -E 'test(handle_input_line_consumes)'`；`-p kiana-coding-agent -E 'test(desktop_duplicate_ui_response)'` | 进程存活；只执行一次 |
| 08 | `-p kiana-coding-agent -E 'test(desktop_permission_mode_roundtrip|desktop_permission_mode_restart)'` | `data.mode` 相等；settings sha256 不变 |
| 09 | `-p kiana-rpc-print -E 'test(permission_mode_)'`；`-p kiana-coding-agent -E 'test(desktop_permission_mode_)'` | 错误前缀；失败后模式逐字节不变 |
| 10 | `-p kiana-desktop-core -E 'test(wait_ready|missing_binary)'`；`-p kiana-coding-agent -E 'test(desktop_sidecar_reports_startup_failure)'` | stderr ≤16384；E_HOST_NOT_FOUND；spawn 1 次 |
| 11 | `-p kiana-desktop-core -E 'test(monitor_restarts|stop_does_not_restart)'` | 250/500/1000；spawn 4 次 |
| 12 | `-p kiana-desktop-core -E 'test(stop_|log_)'`；`-p kiana-coding-agent -E 'test(desktop_sidecar_stop)'` | 幂等；无孤儿；8 MiB×3；无 secret |
| 13 | `-p kiana-desktop-core -E 'test(scan_|entry_)'` | 3 条、降序、skipped==1、NaN→null |
| 14 | `-p kiana-coding-agent -E 'test(desktop_reopen_session|desktop_switch_session)'` | 幂等；追加 +1；非法路径/非字符串/坏 header |
| 15 | `npm --prefix desktop/ui test -- --run` + `node .../assert-vitest.mjs`；`-p kiana-coding-agent -E 'test(desktop_prompt_streams)'` | 金样全等；≥2 条 delta |
| 16 | `-p kiana-coding-agent -E 'test(desktop_abort|desktop_sidecar_restarts)'` | isStreaming false；保留部分文本；重启同 sessionId；消息 ≥2 |
| 17 | `-p kiana-coding-agent -E 'test(desktop_queue_update)'` | clear 后为空；S1/F1 不进请求 |
| 18 | `-p kiana-coding-agent -E 'test(desktop_set_model)'` | model 相等；mock +1 请求 |
| 19 | `-p kiana-coding-agent -E 'test(desktop_set_thinking_level)'` | 非法值 success:true 且钳到 off |
| 20 | `npm ... test`（ToolCard） | 6 类卡片快照；无注入 |
| 21 | `npm ... test`（PermissionCard/approval-machine）+ 两条 grep | Escape=reject；600000；无 15000 |
| 22 | `npm ... test`（ConnectionBanner） | 四态 + 未知态；logs_open 1 次 |
| 23 | `-p kiana-coding-agent -E 'test(desktop_work_graph)'` | canonical 子串；空集；E_WORK_DISABLED |
| 24 | `-p kiana-desktop-core -E 'test(projection_|work_)'`；`-p kiana-coding-agent -E 'test(desktop_work_graph_counts_symlinked)'` | 过滤/顺序/字节；skippedSessions≥1 |
| 25 | `npm ... test`（work-readonly） | 扫描 >10 文件、零命中 |
| 26 | `-p kiana-desktop-core -E 'test(desktop_state_)'` | v0 迁移/回滚；v2 拒绝；损坏兜底 |
| 27 | `bash desktop/scripts/headless-smoke.sh`；`-p kiana-desktop-core -E 'test(smoke_branch)'` | 无 DISPLAY 通过；--smoke 先于 builder |
| 28 | `-p kiana-desktop-core -E 'test(ipc_)'` | 8 条命令；String→String；无 secret 日志 |
| 29 | `cargo metadata ... \| grep -c tauri`；`cargo check --workspace --all-targets` | 0；退出码 0 |
| 30 | `bash desktop/scripts/smoke.sh <平台>` | 产物与 sidecar 均在包内；缺 sidecar 构建失败 |
| 31 | AC31 的 9 条测试 + 文档 grep | 全 0；product_e2e 6 绿；许可/文档齐全 |
| 32 | `npm ... test`（Transcript 虚拟滚动）+ 手动 Performance 录制 | DOM 行 ≤34；10k/1k 比值 <3；单帧 <50 ms |
| 33 | `-p kiana-coding-agent -E 'test(stop_settles_within_two_seconds\|stop_reports_cancel_timeout)'`；`npm ... test`（useAgentStream 假时钟） | ≤2000 ms settled 或 E_CANCEL_TIMEOUT；composer 状态正确 |
| 34 | `-p kiana-coding-agent -E 'test(desktop_message_durability)'`；`-p kiana-desktop-core -E 'test(resume_dedupes_user_entry)'` | 用户消息数==发送数；无半行；无重放 |

---

## 任务切片

每个切片给 codex 的目标是「抄到哪、改什么、跑哪个 AC」，**不许跨切片重构**。每个切片都标了落点文件与 AC 号；「抄」列写不出来源的写「自写」。

### S1 协议：命令表与畸形响应（1 天，无前置）

- 目标：`GetPermissionMode`/`SetPermissionMode`/`WorkGraph` 三个变体（33→36，保持 `ALL` 字典序）、`as_str`/`RpcCommand` 分支、doc 命令数更新；把 `extension_ui_response` 的静默消费语义钉成测试。
- 抄：`rpc_mode.rs:1268` 现成的 `set_model` 分支当模板（一个字母都不要改风格）；codex `common.rs:1674-1930` 的 tag/id 形状（只抄形状，不引宏）。
- 落点：`crates/kiana-rpc-print/src/rpc_types.rs`、`rpc_mode.rs`、`rpc_types.rs` 的 `mod tests`。
- 覆盖：AC06、AC07。
- 注意：`WorkGraph` 的 serde 字面量必须显式 `"work.graph"`；`ALL` 的有序断言加到测试里；旧 33 条字面量数组不改。

### S2 协议：权限模式命令（1 天，依赖 S1 同文件）

- 目标：`handle_command` 的 `get_permission_mode`/`set_permission_mode` 分支、`AgentSessionFacade`（`rpc_mode.rs:143`）的默认权限方法、错误码 `E_INVALID_MODE:`/`E_BYPASS_DISABLED:`/`E_PERMISSIONS_DISABLED:`/`E_MODE_NOT_APPLIED:`、`data` 三键固定顺序。
- 抄：`rpc_mode.rs:1566` 的 `set_model` 分支（错误处理与 `success_response` 用法）；`permissions_api.rs:14/31/232/250` 与 `policy.rs:986` 的语义（照读，不改）。
- 落点：`crates/kiana-rpc-print/src/rpc_types.rs`、`rpc_mode.rs`、`crates/kiana-rpc-print/Cargo.toml`（加 `kiana-permissions = { workspace = true }`；根 `Cargo.toml:57` 已 pin 该 workspace 依赖，无版本变化）；**不要**改 `crates/kiana-coding-agent` 的 facade 实现（默认方法委托 `agent_session()`）。
- 覆盖：AC08、AC09。
- 前置：无（S1 只是同文件顺序）。

### S3 协议：审批卡（1.5 天，依赖 S1）

- 目标：`RpcExtensionUIMethod::PermissionCard` + `RpcPermissionCard` 投影 + `RpcExtensionUIRequest.permission` + `RpcUiContext::permission_card` 覆盖（开关关闭调 helper，开启走 `dialog` 带显式超时）+ `KIANA_RPC_PERMISSION_CARDS` / `KIANA_RPC_PERMISSION_CARD_TIMEOUT_MS` + `default_permission_card` 公开 helper。
- 抄：本仓库 `ui.rs:548-660` 的默认实现（原样提出，不改文案）；`kiana-interactive/src/render_core/approval.rs:296-433` 的交互语义；codex `common.rs` 的 id 配对形状。
- 落点：`crates/kiana-ext-api/src/ui.rs`、`crates/kiana-rpc-print/src/rpc_types.rs`、`rpc_mode.rs`。
- 覆盖：AC01、AC02、AC03、AC04、AC05。
- 注意：`RpcPermissionCard` 自己 serde，**不要**给 `kiana-ext-api` 的类型加派生；`args` 原样透传，不排序不裁剪；stderr 只打 `choice`/`scope`。

### S4 sidecar + HostLink（2 天，无前置）

- 目标：`kiana-desktop-core` 骨架（进根 workspace，依赖 `kiana-json`/`kiana-core`/`kiana-session-core`/`serde_json`/`tokio`/`tokio-util`/`thiserror`/`libc`/`windows-sys`）+ `HostLink`（stdio JSONL、pending map、`respond_ui`、`wait_ready`、8 MiB 行上限、EOF 残行丢弃）+ `Sidecar`（spawn 进程组、250 ms monitor、3 次退避重启、幂等 stop、16 KiB stderr、日志轮转、secret 清洗）。
- 抄：qwen `runtime.rs:17-517`（锚点见上表）、codex `stdio.rs:58,65,68-69,132-140`、opencode `cli-rs spawn.rs:10,17,49`、omp `client.rs:750,755,1084,1127-1157`+`frame.rs:6-8`；进程组与 Job Object 抄本仓库 `kiana-hooks/src/command.rs:184/351/357`、`kiana-env/src/sys/windows.rs:657/662/670`、`kiana-core/src/child_process.rs:139/356` 的模式（复制模式，不依赖 `kiana-rpc-print`）。
- 落点：`crates/kiana-desktop-core/{Cargo.toml,src/lib.rs,src/host_link.rs,src/sidecar.rs,src/protocol.rs}`、`tests/{logs,workspace}.rs`、根 `Cargo.toml`（成员与依赖）、`crates/kiana-coding-agent/Cargo.toml`（dev-dependency）、`crates/kiana-coding-agent/tests/desktop_e2e.rs`（sidecar 用例）。
- 覆盖：AC10、AC11、AC12。
- 前置：无。若超 2 天，先交 `HostLink`+`wait_ready`+错误类型（AC10），把重启与日志拆成 S4b。

### S5 Tauri 壳、desktop.json、IPC、headless（2 天，依赖 S4）

- 目标：`desktop/` 独立 workspace、根 `Cargo.toml` exclude、`tauri.conf.json`、capabilities、`build.rs` 的 `COMMANDS` 清单、8 个 invoke 命令、`desktop.json` v1（窗口尺寸/最近工作区/上次会话 + v0 迁移/回滚）、单实例、`host://status`/`host://event` 转发、`--smoke` 分支与 `headless-smoke.sh`。
- 抄：qwen `main.rs:164-490`、`desktop_state.rs:25-140`、`tauri.conf.json:1-60`、`capabilities/*`、`build.rs`；cline `main.rs:1595-1620`（单实例/版本对照）。
- 落点：`desktop/src-tauri/**`、`desktop/ui/package.json`（依赖 pin）、`crates/kiana-desktop-core/src/desktop_state.rs`、`crates/kiana-desktop-core/tests/{desktop_state,ipc_contract}.rs`、`desktop/scripts/headless-smoke.sh`、`.gitignore`、`ARCHITECTURE.md`（附录 A）、`docs/START_HERE.md`。
- 覆盖：AC26、AC27、AC28。
- 前置：S4（要用 `Sidecar`/`HostLink` 的类型）。

### S6 会话、恢复、流式前端（2.5 天，依赖 S4、S5）

- 目标：`sessions::scan`（`list_all_in` + `SessionEntry` + skipped 计数 + NaN→null）、`switch_session`/`get_messages` 封装与恢复流程（保留 `session_file` 到重启）、前端骨架（Vite+React+TS、`event-apply`、虚拟滚动 transcript、composer、连接 banner 静态版）。
- 抄：`session_manager.rs:3186/4164/5706` 的语义（不复制实现）；qwen `MessageList.tsx:23,119,185,3098,5881-5899`；goose `ChatInput.tsx:206-207,1529,1846-1922`。
- 落点：`crates/kiana-desktop-core/src/sessions.rs`、`tests/sessions_scan.rs`、`desktop/ui/src/{components/Transcript.tsx,components/Composer.tsx,state/event-apply.ts,state/__fixtures__/*}`、`crates/kiana-coding-agent/tests/desktop_e2e.rs`（会话/流式用例）。
- 覆盖：AC13、AC14、AC15、AC32。
- 前置：S4、S5。

### S7 停止、崩溃恢复、队列、模型、思考（2.5 天，依赖 S6）

- 目标：abort 按钮与部分文本保留、`SIGKILL` 后自动重启并回到同一会话、`queue_update`/`clear_queue`、模型切换、思考级别（钳制语义）、进程级用例与前端 reducer。
- 抄：product_e2e 的 `MockProvider`/`RpcProcess`（`:25`/`:964`）；qwen `MessageList.tsx` 的流式尾随滚动；其余**自写**（没有直接对应的现成实现）。
- 落点：`crates/kiana-coding-agent/tests/desktop_e2e.rs`、`desktop/ui/src/components/Composer.tsx`、`desktop/ui/src/state/queue-reducer.ts`、`desktop/ui/src/components/SettingsPanel.tsx`（模型/思考部分）。
- 覆盖：AC16、AC17、AC18、AC19、AC33、AC34。
- 前置：S6。

### S8 工具卡、审批 UI、banner（2 天，依赖 S6、S3）

- 目标：`ToolCard` 五类 + 未知工具、`PermissionCard`/`PermissionDock`（三态、Escape=reject、dangerous 默认聚焦拒绝、args 折叠滚动）、`approval-machine.ts`（attempt 代际、first-wins、dispose、600 s）、连接 banner 四态与恢复提示。
- 抄：qwen `ToolApproval.tsx:40,42,63,79,111,266,621-650,826-838`、`ToolGroup.tsx:1299-2397`；opencode `permission-machine.ts:1-105`、`session-permission-dock.tsx:1-108`、`dock-prompt.tsx:1-29`；`kiana-interactive/render_core/approval.rs:296-433`。
- 落点：`desktop/ui/src/components/{ToolCard,PermissionCard,PermissionDock,ConnectionBanner}.tsx`、`desktop/ui/src/state/approval-machine.ts`、对应 `__tests__`。
- 覆盖：AC20、AC21、AC22。
- 前置：S6、S3。

### S9 Work 只读视图（1.5 天，依赖 S4、S5、S6）

- 目标：`work.graph` facade 默认方法（`work_graph_set_view()?.refresh()`）+ `handle_command` 分支（`E_WORK_DISABLED`）+ `work_snapshot::project` 工作区过滤 + Work 列表/详情页 + 只读扫描测试 + 前向兼容渲染。
- 抄：数据形状由 `WorkGraphSet::to_json()` 决定（`work_graph.rs:355`）；UI 列表复用 S6 的分组样式；**自写**为主（没有可以直接抄的 Work 视图实现）。
- 落点：`crates/kiana-rpc-print/src/{rpc_types.rs,rpc_mode.rs}`（facade + 命令）、`crates/kiana-desktop-core/src/work_snapshot.rs`、`tests/work_snapshot.rs`、`desktop/ui/src/components/WorkView.tsx`、`desktop/ui/src/work-readonly.test.ts`。
- 覆盖：AC23、AC24、AC25。
- 注意：**不要**把 `continuity.rs:254` 的 `work_dir()` 改 `pub`；`work.graph` 的匹配必须放在 `work.` 前缀写操作分发之外/之前，避免被 `work.approve` 之类的前缀逻辑吞掉。

### S10 打包、冒烟、文档（2 天，依赖 S1-S9）

- 目标：`stage-sidecar.sh`、`tauri.conf.json` 的 `externalBin`、三平台构建、`smoke.sh`、`THIRD_PARTY.md`+`NOTICE`、`docs/implementation/kiana-desktop/{README,PROTOCOL-WP22,BUILD}.md`、`ARCHITECTURE.md`（§4 依赖边：`kiana-rpc-print -> kiana-permissions`、新增 `kiana-desktop-core` 一行；§5 模块树；附录 A）、根 `Cargo.toml` exclude、`.gitignore`、CI 两条新命令、AC30 人工步骤。
- 抄：qwen `desktop/scripts/{smoke-packaged.js,runtime-smoke-checks.js,process-liveness.js,smoke-linux-installers.js}`。
- 落点：`desktop/scripts/**`、文档、`NOTICE`、`desktop/THIRD_PARTY.md`。
- 覆盖：AC29、AC30、AC31。
- 前置：全部。

---

## 依赖与开放问题

### 依赖（强 → 弱）

| WP | 关系 | 说明 |
|---|---|---|
| **WP21 控制面协议**（kiana-host sidecar、stdio JSONL v1、`respond_ui`、`permission_card`、`sessions.*`、`work.*`、`seq/replay`） | **强依赖 / 会被吸收** | WP22 的 S1/S2/S3/S9 协议部分是它的 v0 子集。若 WP21 先合并，这些切片改为对接 + 更新快照，不重复实现。`docs/implementation/kiana-desktop/PROTOCOL-WP22.md` 是交接文件，必须写。 |
| **WP14 会话**（`kiana sessions list`、GC/retention） | 中 | 侧栏最终应走 WP14 的列表语义；MVP 先直调 `list_all_in`，WP14 定了 retention 后要保证「已删除/已归档」会话不出现在侧栏。 |
| **WP03 配置诊断与热加载**（`kiana config get/set`、指纹冲突） | 中 | 桌面设置的持久化走 `config set`，不在桌面里写 `settings.json`。当前 RPC 的 `set_permission_mode` 是会话级，双方语义必须一致（AC08 已锁「不落盘」）。 |
| **WP01 配置单一真源** | 中 | `desktop.json` 不进 settings 体系（它是 UI 本地状态），但窗口/最近工作区若将来要被 CLI 读到，需要走 WP01 的 schema；现在显式不做。 |
| **WP07 项目信任门** | 中 | 工作区信任状态只读展示；未受信仓库的首次提示由 WP07 实现（TUI 与桌面共用）。AC13 的工作区校验不含信任拦截。 |
| **WP12 Work/多代理** | 中 | Work 图里会出现子代理节点；`WorkEventSink` 生产投影在 WP12，MVP 靠打开时 `work.graph` 快照 + 手动刷新，不订阅 Work 事件。 |
| **WP18 模型与认证** | 中 | `get_available_models` 的结果集依赖 keyring/登录；MVP 只渲染宿主返回的列表，不做登录 UI。 |
| **WP04 权限规则** | 弱 | 审批卡上的 `decision_reason` 文案由权限引擎给出（WP04 会改语法与 reason 生成），桌面只透传。 |
| **WP15 命令表面/TUI** | 弱 | `/permissions` 的持久化语义（TUI 会写 settings）与本包的会话级 RPC 是两条路径，需要在文档里写清，避免用户以为桌面切换会持久化。 |
| **WP23 桌面 v1** | 下游 | 本包故意把协议层收在 `protocol.rs`，v1 的 `seq/replay` 只需替换 `HostLink` 的分发，前端不动。 |
| **WP19 运维** | 弱 | 更新检查/崩溃上报在 WP19；本包只落日志。 |
| **WP10 项目指令 / WP06 hooks / WP11 记忆** | 无 | 不涉及。 |
| **WP17 MCP / WP16 工具面** | 弱 | 工具卡需要按工具名渲染；WP16 新增工具（PDF/Notebook/LSP）在 MVP 里落到「通用卡片」分支，不专门做视图。 |

### 开放问题

1. **前端依赖需要 npm registry**：`npm ci` 在本机离线时不可行。若执行环境无网，S6 及之后的切片全部阻塞。备选：把 `desktop/ui` 锁定为「提交 `dist/` 产物 + 只在有网机器上重构建」，但仓库规则反对提交构建产物——需要用户拍板。
2. **macOS / Windows 构建机归属未定**：AC30 需要真机或 CI runner（GitHub macos-14 / windows-2022）。是否给这个仓库加两个平台 job（会增加 CI 成本与 webkit 之外的系统依赖）？
3. **`permission_card` 归属**：本包先落在 `kiana-rpc-print`，WP21 合并后是搬进 `kiana-host` 还是在 `kiana-rpc-print` 保留薄适配？取决于 WP21 是「新 crate」还是「改造 rpc-print」。若 WP21 改 `rpc_mode.rs` 的同几段，S1/S2/S3 会冲突，建议 WP21 先合并或明确 rebase 顺序。
4. **权限模式的持久化语义**：桌面切到 `accept-edits` 关闭应用后是否保留？本包规定「不保留」。若产品希望保留，需要 WP03 的 `config set` 支持 `permissions.mode` 写入 + 桌面读回，本包 AC08 的「settings.json 不变」要改。此项需与 WP03 对齐。
5. **`work.graph` 的命名与归属**：WP21 的 `work.*` 可能定义 `work.list`/`work.get`；本包的 `work.graph` 是只读快照命令，命名需 WP21 确认（若改名，只改 `rpc_types.rs` 的字面量与协议文档，前端走适配层）。
6. **Work 视图的刷新时机**：MVP 打开时读一次 + 手动刷新按钮。是否要在 `agent_settled` 后自动刷新（会频繁读盘）？暂定手动 + 切换会话时刷新。
7. **`args` 里的 secret 与截图**：AC30 的截图可能显示敏感路径。是否统一在截图前用临时假工作区（建议是，AC30 已按 `/tmp/wp22/project` 设计），需要确认截图脱敏规则。
8. **会话侧栏的「未读/运行中」状态**：`SessionInfo` 没有 isRunning；跨进程是否在跑由 `ExecutionLease`（`crates/kiana-session/src/execution.rs`）或锁文件表示，但桌面不持有会话租约。MVP 不显示运行态；WP14 的 `kiana sessions doctor` 落地后再补。
9. **headless 冒烟的门禁位置**：`desktop/` 不在根 workspace，CI 的 ubuntu-latest 不装 webkit，所以 AC27 的脚本只能在本机/打包机跑。是否接受「CI 只做静态顺序检查 + 脚本在发布前手动跑」？本方案按「接受」写。
