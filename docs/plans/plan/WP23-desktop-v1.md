# WP23 桌面端 v1：Work 写操作、diff 与回滚、文件树、CodeMirror、PTY 终端、MCP/扩展/记忆设置页、协议 v2 seq/replay、自动更新与签名

> 依据：`/tmp/kplan/feature-gap/24-desktop-gui.md`（下称“审计”）与 `00-overview.md`；架构以 ADR-015、ADR-016 和 `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` 为准。
> 证据时点：2026-11-25，分支 `integration-hardening`（commit `83b10bd`）。所有 Kiana 行号均已对当前工作树核对；参考项目路径均相对 `/home/ctyun/code/kiana/reference_project/`。
> 许可说明：按用户 2026-11-25 指示，**不做禁抄过滤，能抄就抄**；下表“许可”只如实记录，供后续合规判断，不构成施工限制。ClaudeCode 根目录无 LICENSE，记为“无”；`portable-pty` 为第三方依赖（MIT），需按依赖登记。
> 面向 codex：本方案不写长篇设计。每个切片直接给可打开的抄源行号与落点，先抄骨架，再按“改造要点”接 Kiana 接口。重点看验收条件；实现顺序可自行微调，但 AC 编号与判定标准不得改。

## 目标与范围（含明确不做的内容）

在 WP22 桌面 MVP（Tauri 2 壳 + `kiana-host` sidecar + stdio JSONL 协议 v1 + 审批卡片）之上，交付桌面端 v1 的八块能力：

1. **协议 v2**：版本化 envelope（`v`/`id`/`method`/`params` 与 `v`/`seq`/`type`/`event`）、`hello {lastSeq}`、`events.replay`、`session.snapshot`、`resyncRequired`、服务端→客户端请求、稳定错误码；v1 客户端与现有 33 个命令继续可用。
2. **Work 写操作**：Work 列表/详情/运行/图/审批查询；创建（幂等）、`use`/`clear`/`legacy`、submit/verify/accept/reject/close/archive/fork；审批 approve/deny；Work 事件实时推送与重连补发；崩溃后 `needs_manual_reconciliation` 可见。
3. **检查点 diff 与回滚**：`checkpoint.list`、`checkpoint.diff`（名称状态 + 统一 diff 内容，含二进制/大文件/符号链接跳过原因）、`checkpoint.restore`（按路径或全部，默认跳过用户改动）；失败事务回滚；旧元数据可读。
4. **文件树与 CodeMirror 编辑器**：`fs.list`/`fs.read`/`fs.write` 全程工作区 jail；写入用 `expectedSha256` 做冲突检测、原子替换、成功/失败入账；编辑器默认只读、显式开启写，冲突不丢本地缓冲。
5. **PTY 终端**：新 crate `kiana-pty`（移植 codex `utils/pty`，`portable-pty 0.9.0`）；host 提供 `terminal.create/input/resize/kill`；xterm.js 前端；输出有字节序、背压不丢字节；退出/崩溃清理无孤儿进程；cwd 与权限门禁。
6. **设置页**：MCP 服务器增删改查/重载/校验、记忆条目列表/搜索/删除、扩展启用禁用（写入 scope 仅 `SettingsScope::Global`/`Project`；`Local` 只是 `ConfigLayerSource` 的一层，见 WP01）、设置来源/锁定/指纹/外部修改诊断展示；所有写入只经 `SettingsManager`，不新建配置真源。
7. **自动更新与签名**：Tauri updater 插件、stable/beta 通道、版本与 URL 策略、降级拒绝、签名校验失败拒绝安装、安装失败回滚、三平台发布流水线与 `latest.json`。
8. **端到端**：一条 Playwright/tauri-driver 用例覆盖“建 Work→跑→审→接受→看终端→改文件→看 checkpoint diff→回滚→改 MCP→检查更新”。

**明确不做**：

- 不做远程主机接入、多客户端并发编辑、移动端/浏览器版、团队协作/RBAC/审计导出（审计里的 v2 内容）。
- 不做插件声明式 UI、扩展安装/卸载/市场（本包只做已安装扩展的启用禁用）；MCP OAuth 归 WP17，本包只做配置页与重载。
- 不做后台任务面板、子代理拓扑、plan/todo 面板、系统托盘、通知中心、多窗口（更新提示复用主窗口对话框）。
- 不做主题系统深度定制、i18n、无障碍专项；只保证键盘可达与对比度不劣化。
- 不做编辑器 LSP、自动补全语义、三方 merge、多光标高级功能；v1 只做单文件读写 + 冲突检测 + 语法高亮。
- 不做 daemon 写通道；所有桌面写操作走 sidecar，daemon 仍只读 GET/SSE/WS。
- 不新增第二套配置真源；不直接改 settings 文件；不绕过 `SettingsManager` 的指纹与诊断。
- 不搬运参考项目的图标、截图、文案、字体等资产；只抄结构与逻辑，UI 文案自行撰写。
- 不做 Windows/macOS 证书申请与真实签名发布；只落配置、脚本与文档，证书/密钥由用户注入 CI secret。

## 现状（证据）

**协议与事件**

- `crates/kiana-rpc-print/src/rpc_types.rs:84` 定义 `RpcCommandType`，共 33 个命令；`:159-192` 为 `ALL` 与测试 `command_types_cover_33_literals`（长度 33、字面量唯一）。`:262` 的 `RpcCommand` 是 `#[serde(tag = "type")]` 扁平结构；`:659` `RpcSessionState`；`:699` `RpcExtensionUIMethod`。**没有** `v`、`seq`、`lastSeq`、`replay`、`snapshot`、`resync`、服务端→客户端请求类型。
- `crates/kiana-rpc-print/src/rpc_mode.rs:623` `RpcServer`、`:1207` `handle_input_line`、`:1268` `handle_command` 按 `type` 字符串分发；`:1392-1512` 只有 6 个 Work 字符串命令（`work.approvals/approve/deny/verify/accept/reject`），`:1459` 已有 force 必须带 reason 的检查。`:2224` `RpcUiContext`；`:2244` `dialog` 在 `(None, None)` 时无默认超时；`:2427` `ExtensionUiContext` 未覆写 `permission_card`；`:2550` `custom`；`:2592` 主题列表。
- `crates/kiana-rpc-print/src/json_event.rs:135/153/244/259/270` 规定所有协议行经 `event_type_from_value`/`to_json_event`/`to_wire_value`/`serialize_wire_line`/`serialize_event_line` 输出。
- `crates/kiana-rpc-print/src/event_feed.rs:44` 队列 4096、`:48` `MAX_AHEAD=1024`、`:50` 心跳 15s、`:68` `FeedEvent`（`:77` seq）、`:102/:110` SSE/WS 帧、`:244` `EventFeed`、`:356` `publish`（先 `serde_json::to_value` 再 `kiana_json::js_object::stringify`）、`subscribe(since)` 支持 seq > since 回放。这是 v2 replay 的现成地基，但**不是**协议层语义。
- `crates/kiana-rpc-print/src/daemon.rs:5-9` 只暴露 GET `/events`（SSE/WS）、`/events/latest`、`/healthz`；`:147-149` 非 GET 一律 405。
- `crates/kiana-coding-agent/src/app.rs:2751` `run_daemon_mode`、`:2764` `EventFeed::with_log`、`:2767` 直接 `serde_json::to_value(event)`——daemon 与 sidecar 的事件投影存在分叉风险。
- `crates/kiana-rpc-print/src/rpc_client.rs:425` `RpcClient`、`:481` `start`、`:693` `prompt`、`:770` `get_state`、`:1039` `collect_events`、`:1138` 私有 `send`；**没有公开 `respond_ui`**，客户端无法回应 `extension_ui_request`。
- `crates/kiana-coding-agent/src/cli/args.rs:655-662` 已有 `--serve`（655-656）、`--serve-addr`（657-659）、`--serve-token`（660-662）。

**Work / 检查点**

- Work 生命周期与存储已完整：`crates/kiana-session/src/subagent/work_store.rs:741` `WorkState`、`:765` `WorkRecord`、`:898` `WorkLifecycle`（含 `awaiting_approval`、`needs_manual_reconciliation`）、`:980` `WorkHeader`；`subagent/work.rs:682` `WorkStore` trait（`:684` `allocate_work_id`、`:687` `begin`、`:690` `attach_session`、`:703` `release_resume`、`:711` `finish`、`:718` `load`、`:725` `list_recoverable`、`:731` `list_for_session`）、`:627` `WorkEventKind`、`:650` `WorkEvent`、`:670` `WorkEventSink`、`:1267` `emit_work_event`。
- `crates/kiana-session/src/agent_session/work_api.rs:9` `create_work`、`:64` `work_headers`、`:77` `work_runs`、`:93` `submit_work`、`:115` `finish_work_verification`、`:153` `verify_work`、`:357` `force_accept_work`（`:414` 追加 `kiana.work.user_acceptance`）、`:460` `close_work`、`:497` `fork_work`（`:453` 追加 `kiana.work.verification`）；`session_admin.rs:13` `set_active_work`、`:46` `set_work_legacy`；`recovery_api.rs:223` `durable_work_store`、`:238` `work_graph_view`。
- `crates/kiana-session/src/panel_commands.rs:81` `PANEL_COMMANDS`、`:111` `WORK_COMMAND_USAGE`、`:143` `execute_headless`、`:176` `execute_work` 已把 `list/create/use/status/runs/submit/verify/accept/reject/close/archive/fork/approvals/approve/deny/clear/legacy` 映射到上述 API；`:527` `execute_restore`（裸命令只预览、`confirm` 才执行）。RPC 只需把这些语义类型化，不应重写业务。
- 检查点：`crates/kiana-session/src/checkpoint/mod.rs:159` `CheckpointMetadata`（`version`、`workdir`、`ref_name`、`commit`、`tree`、`snapshots`，`:161` version 字段，`:820` 创建时写 1）**每个 workdir 只保留最新一次**；`:237` `CheckpointManager`、`:309` `take_checkpoint`、`:346` `latest_checkpoint`、`:356` ledger、`:371` `restore` 只支持整工作区且跳过“当前 hash ≠ 账本 hash”的用户改动、`:942` `RestoreReport`、`:970` `RestoreTransaction`、`:1025` `RollbackReport`、`:537` `prune`。**没有 list/diff/按路径恢复 API**。
- `crates/kiana-session/src/checkpoint/ledger.rs:107` `AgentWriteLedger`、`:165` `record_agent_write`、`:219` `entry`、`:235` `entries`、`:277` `save`、`:305` `normalize_relative`。
- TUI 的 `/diff` 是 git 基线 vs 工作区，不是检查点 diff：`crates/kiana-interactive/src/interactive_mode/commands/diff.rs:197` `collect_session_diff_with_runner`、`:220` `parse_git_diff`、`:284` `summarize_session_diff`。

**文件 / 终端 / 设置 / 更新**

- workspace 32 个成员（`Cargo.toml`），**无** `desktop/`、`crates/kiana-host`、`crates/kiana-pty`；全 workspace 无 `tauri`/`portable-pty`/`xterm`/`codemirror` 依赖（`grep` 无命中）；`kiana-rpc-print` 无 `respond_ui`（grep 无命中）。
- 路径 jail 可参考现有实现：`crates/kiana-tools/src/file_mutation_queue.rs:332-352` 的 `mutation_key_checked`（NUL 检查 → `realpath`/`canonicalize` → 路径不存在时回退词法绝对路径）；越界判定本身用 `crates/kiana-sandbox/src/execution_policy.rs:249` `ExecutionPolicy`、`:340` `resolve`、`:401` `resolve_write_target`、`:548` `resolve_real_path`，错误码 `OUTSIDE_WORKSPACE`（`:456`）/`PROTECTED_PATH`（`:471`）是契约（`:96`）；权限模式用 `crates/kiana-permissions/src/mode.rs:10` `PermissionMode`（`:12` `ReadOnly`）。
- 可复用的读/列/截断原语：`crates/kiana-tools/src/path_utils.rs:96-113`（`expand_path`/`resolve_to_cwd`/`resolve_read_path`）、`read.rs:119`（2000 行或 50KB 截断语义）、`read.rs:1283,1336`（图片 base64）、`ls.rs:106-113`（500 条目或 50KB）、`truncate.rs:48`（`DEFAULT_MAX_BYTES = 50*1024`）。**注意** `write.rs:108-127` 的 `write_file` 最终走 `read.rs:1154` `write_file_bytes`（`File::create` 截断 + `write_all` + `flush`），**不是原子写**：桌面 `fs.write` 必须新写 temp+rename 实现（AC18），不得复用该默认实现。
- 文件监视已可用：workspace 已 pin `notify = "=8.2.1"`（`Cargo.toml:142`，`kiana-core`/`kiana-durable`/`kiana-env`/`kiana-extensions` 已用）；`fs_watch` 直接复用它，不新增依赖、不改 pin。
- MCP 配置 CRUD 已存在：`crates/kiana-builtin-extensions/src/mcp/config.rs:99` `McpServerScope`（仅 `Global`/`Project`/`Extension` 三值；`Extension` 由 `registerMcpServer()` 注册、不写回文件）、`:111` `McpServerEntry`（`scope: Option<McpServerScope>`，序列化时省略 `None`）、`:132` `LoadedMcpConfig`、`:566` `load_mcp_config`、`:607` `update_mcp_server_config`、`:676` `add_mcp_server_config`、`:708` `remove_mcp_server_config`。
- 记忆：`crates/kiana-memory/src/config.rs:68` `MemoryScope`、`:198` `ScopePaths`、`:246` `user_at`、`:254` `project_at`；`entry.rs:197` `MemoryEntry`；`store.rs:402` `read_entry`、`:439` `list_entries`；`service.rs:174` `MemoryService`、`:205` `apply`、`:231` `forget`、`:305` `stage_replace`、`:357` `approve`、`:411` `rebuild_index`、`:449` `snapshot`；`service.rs:868` `open_project_service`（`lib.rs:89` 只是 re-export）。
- 设置：`crates/kiana-config/src/settings/schema.rs:785/867/941` 的 `extensions: Vec<String>` 分别属于 `PackageSourceObject`/`SettingsInput`/`Settings`，**不是三个 scope**；`crates/kiana-config/src/settings/mod.rs:167` `SettingsScope` 只有 `Global`/`Project` 两值，扩展写入口是 `:2770` `set_extension_paths`（global）与 `:2783` `set_project_extension_paths`（project，未受信报错）。`SettingsManager` `:1162`、`create` `:1180`、`get_settings` `:1348`、`reload` `:1373`、`update_project_permissions` `:1435`、`flush` `:1505`。分层来源见 `layers.rs:70` `ConfigLayerSource`（9 值：Builtin/System/Managed/Enterprise/User/Project/Local/CliFlag/Session）、`:588` `origins`、`:596` `origin`、`:618` `fingerprint`；`SettingsScope::Global` 对应 `ConfigLayerSource::User`。设置写入必须走 `SettingsManager`（WP01/WP03）。
- 更新/签名：Kiana 侧完全空白；qwen 桌面已有可抄的 Tauri 2 配置、窗口状态、updater 与 CI 签名/公证步骤（见下表）。

## 可抄来源

> 路径均相对 `reference_project/`。优先抄 Rust（codex `utils/pty`、qwen `src-tauri`），其次 TS UI；ClaudeCode 仅作交互语义参考（无 LICENSE，按用户指示照抄不设限，但本项目自带文案/组件实现）。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `qwen-code/packages/desktop/src-tauri/src/main.rs:164-256` | Apache-2.0 | `fn main`（164）、Tauri 插件注册、`WindowEvent::CloseRequested` 关闭拦截（203-235） | 只留 single-instance/updater/opener/dialog；关闭时先停 `kiana-host` 再退出；去掉代理/llama 业务 | `desktop/src-tauri/src/main.rs` |
| `qwen-code/packages/desktop/src-tauri/src/main.rs:259-366` | Apache-2.0 | `setup_app`：窗口创建参数、`restore_window` 调用（338）、`on_page_load`/`on_navigation`/`on_new_window`/下载白名单 | 状态改存 `DesktopSettings`，落盘走 `kiana-json`；离屏钳制在 `desktop_state.rs:145-165` | `desktop/src-tauri/src/window_state.rs` |
| `qwen-code/packages/desktop/src-tauri/src/main.rs:487-520,734-750,845-925` | Apache-2.0 | `install_update`（487）、定时 flush 窗口状态（734）、`check_updates_silently`（845）/`check_for_update`（897） | 抽纯策略 `update_policy.rs` 便于单测；channel/URL/版本规则自写；安装走插件 | `desktop/src-tauri/src/updater.rs`、`update_policy.rs` |
| `qwen-code/packages/desktop/src-tauri/src/runtime.rs:31-188,253-281` | Apache-2.0 | 进程内 runtime、sidecar 生命周期、`capture_stdout`/`capture_stderr`（253/270）、ready 检测、`stop_runtime_child` Drop 清理（317-325） | 换成 `kiana-host` stdio JSONL；用 `CancellationToken` 取消；阻塞读留在 OS 线程、只把字节经 channel 送回 LocalSet；不要 HTTP 服务 | `desktop/src-tauri/src/host_process.rs` |
| `qwen-code/packages/desktop/src-tauri/src/desktop_state.rs:25-173` | Apache-2.0 | `DesktopSettings`（25）/`WindowState`（32）/`SettingsStore`（40）、`restore_window` 离屏钳制（145-165）、`default_window_size`（167） | 只留 window+update 字段；读写函数换成 host 侧 `SettingsManager` 之外的纯 UI 状态文件（不碰 Kiana settings） | `desktop/src-tauri/src/desktop_state.rs` |
| `qwen-code/packages/desktop/src-tauri/tauri.conf.json:1-68` + `capabilities/bootstrap.json`、`capabilities/web-shell-external-url.json` | Apache-2.0 | CSP、bundle targets（app/dmg/nsis/appimage/deb）、updater pubkey/endpoints（61-62）、capability 白名单 | 只开 core/window/dialog/opener/updater/shell 所需权限；pubkey 用占位符；CSP 默认 `default-src 'self'` | `desktop/src-tauri/tauri.conf.json`、`capabilities/default.json` |
| `qwen-code/packages/desktop/README.md:69-79` + `qwen-code/.github/workflows/desktop-release.yml:541-612`（全文 1148 行） | Apache-2.0 | `TAURI_SIGNING_PRIVATE_KEY`、macOS 公证、构建 secret 组织 | 改三平台矩阵；密钥只进 CI secrets；增加 `latest.json` 校验步骤 | `.github/workflows/desktop-release.yml`、`docs/guide/desktop-release.md` |
| `qwen-code/packages/web-shell/client/components/terminal/TerminalPanel.tsx:1-541` | Apache-2.0 | xterm 面板、fit/resize、复制粘贴、主题、会话切换 | 接 `terminal.*` RPC；输出 base64 解码后 `term.write`；删掉 web-shell 会话耦合 | `desktop/src/features/terminal/TerminalPanel.tsx` |
| `qwen-code/packages/web-shell/client/components/terminal/terminal-protocol.ts:1-43` + `terminal-runtime.ts:1-11` + `use-terminal-runtime.ts:1-29` | Apache-2.0 | 控制帧前缀 `\x00`、重连退避（500ms–10s）、不可重试关闭码 4000-4004、`xtermTheme` 明暗主题（34-43）；`terminal-runtime.ts` 只 re-export xterm/fit/css；hook 惰性 import | 主题与常量保留、配色自定；web-shell 的 WS 重连码换成 Kiana `terminal.exit` 语义；runtime 保持惰性加载 | `desktop/src/features/terminal/theme.ts`、`runtime.ts` |
| `qwen-code/packages/web-shell/client/hooks/useComposerCore.ts:4507+` + `components/Editor.module.css:1-597` + `Editor.keymap.test.ts:35-108` | Apache-2.0 | CodeMirror 6 实例化、键位、样式、测试夹具 | 抽成受控 `CodeEditor`；只留文件编辑扩展（syntax/history/keymap/search），删 chat composer 逻辑 | `desktop/src/features/files/CodeEditor.tsx`、`editor.test.tsx` |
| `qwen-code/packages/web-shell/client/utils/unifiedDiff.ts:20-130` + `components/dialogs/GitDiffDialog.tsx:364-469` + `components/messages/tools/DiffView.tsx:1-61` | Apache-2.0 | LCS unified diff 构建/解析、diff 对话框、内联 diff | diff 生成放 Rust（`kiana-session`，见下两行）；前端只渲染；保留二进制/跳过原因展示 | `desktop/src/features/review/DiffView.tsx`、`unifiedDiff.ts` |
| `codex/codex-rs/git-utils/src/baseline.rs:458-550` | Apache-2.0 | **Rust 统一 diff 渲染**（首选抄源）：`render_unified_diff`（458）/`render_change_diff`（478），`similar::TextDiff::from_lines(...).unified_diff().context_radius(3).header(a/,b/)`，输出 `diff --git`、`new file mode`/`deleted file mode`、`/dev/null` | 只抄渲染与头部格式；仓库读取换 Kiana `GitRunner`/checkpoint commit（codex 用 `gix`）；二进制/大文件判断沿用 AC14 的 skip 逻辑 | `crates/kiana-session/src/checkpoint/diff.rs` |
| `codex/codex-rs/core/src/turn_diff_tracker.rs:1-414` | Apache-2.0 | 增量 unified diff 追踪：`get_unified_diff`（125）、`render_diff`（319）、`similar::TextDiff::configure().timeout(100ms)`（367-368） | 抄超时保护与“diff 不可用则省略”的退化路径；去掉 codex turn/tool 绑定；diff 输出经 `kiana-json` | `checkpoint/diff.rs` |
| `opencode/packages/session-ui/src/pierre/index.ts:1-338` + `render-machine.ts:1-381` + `selection-machine.ts:1-198` | MIT | 大 diff 虚拟化渲染、折叠/选择状态机（依赖第三方 npm `@pierre/diffs@1.6.1`，`opencode/package.json:67`） | 保留虚拟化与折叠模型；去掉 opencode 主题/会话依赖；输入改成 `checkpoint.diff` 结果；若不想引入 `@pierre/diffs`，按 MIT 语义自写虚拟列表（S17 的树虚拟化可复用），依赖并登记附录 A | `desktop/src/features/review/pierre/` |
| `opencode/packages/app/src/workspaces/files/tree-machine.ts:68-286` + `path.ts:1-143` + `watcher.ts:1-42` + `content-machine.ts:1-243` | MIT | 文件树状态机、路径规范化、watcher 失效、内容加载 | 路径合法性与越界判断以 host 为准；watcher 放 host，前端只消费失效事件 | `desktop/src/features/files/tree.ts`、host 的 `fs_watch` |
| `opencode/packages/app/src/settings/shell.tsx:74-434` + `search-machine.ts:1-308` + `settings.css` | MIT | 设置壳布局、设置搜索状态机、样式 | 页面项换 MCP/记忆/扩展/外观/更新；删 server/project 概念 | `desktop/src/features/settings/SettingsShell.tsx`、`settings-search.ts` |
| `opencode/packages/gui-plugins/src/terminal/machine.ts:1-767` + `terminal.tsx:155-652` | MIT | 终端会话状态机与 reducer（`TERMINAL_REQUEST_TIMEOUT_MS=15_000` 在 `:7`，transition 在 `:214`）、终端组件 | 状态机抄结构；事件映射 `terminal.output`/`terminal.exit`；超时策略与 host 一致（AC22 增加 `terminal_start_timeout`） | `desktop/src/features/terminal/machine.ts` |
| `goose/ui/desktop/src/components/settings/app/UpdateSection.tsx` + `ui/desktop/src/utils/githubUpdater.ts` | Apache-2.0 | 更新检查/下载进度/重启提示/错误展示 | 去 electron 通道；接 Tauri updater 命令；状态机可测 | `desktop/src/features/settings/UpdateSection.tsx` |
| `goose/ui/desktop/src/components/settings/SettingsView.tsx:1-337` + `app/AppSettingsSection.tsx` | Apache-2.0 | 设置分组/导航/表单校验布局 | 只抄布局与校验交互；不抄 provider/agent 配置项 | `SettingsShell` 内页 |
| `codex/codex-rs/utils/pty/src/lib.rs:1-70` + `pty.rs:1-739` + `process.rs:1-482` + `child.rs:1-139` + `child_command.rs:1-393` + `process_group.rs:1-336` + `child_reaper.rs:1-68` + `spawn_helper.rs:1-201` + `posix_child.rs:1-488` + `pipe.rs:1-355` + `linux_fds.rs:1-129` + `unix_io.rs:1-109` + `win/conpty.rs:1-192` + `win/job.rs:1-396` + `win/mod.rs:1-181` + `win/psuedocon.rs:1-387` | Apache-2.0 | 跨平台 PTY 进程、`ProcessHandle`（`stdout_reader`/`resize`/`terminate`）、Windows ConPTY/JobObject、Unix process group、spawn helper、测试（`tests.rs:1-1710`，另有各平台 `*_tests.rs`） | 新建 `kiana-pty`；错误类型换 `thiserror`/`anyhow`；去 codex 遥测；保留测试与 Windows 条件编译；注意 `lib.rs` 只是 `mod` 声明（70 行），实现在上述分文件 | `crates/kiana-pty/` |
| `codex/codex-rs/utils/pty/Cargo.toml` + `codex/codex-rs/Cargo.toml:468,514` | Apache-2.0 | `portable-pty 0.9.0`、`nix 0.28`、`libc`、`filedescriptor 0.8.3` 精确 pin（468）；`similar 2.7.0`（514，diff 用） | 依赖 pin 原样移植并登记 `ARCHITECTURE.md` 附录 A；`winapi`/`shared_library` 仅 Windows；不升级既有 pin | `Cargo.toml`、`crates/kiana-pty/Cargo.toml` |
| `codex/codex-rs/app-server-protocol/src/protocol/common.rs:589-593` + `thread_history.rs:292`（`ThreadHistoryBuilder`，全文 6100 行） | Apache-2.0 | 会话 resume/历史回放的消息形状与 `lastSeq` 思路 | 只取 envelope/resume 语义；方法名换 Kiana v2；不复刻 codex 全量协议，也不整文件搬运 6100 行历史模型 | `crates/kiana-rpc-print/src/protocol_v2.rs` |
| 本仓库现成件（直接复用，不算抄）：`crates/kiana-sandbox/src/execution_policy.rs:249-548`、`crates/kiana-permissions/src/mode.rs:10-12`、`crates/kiana-tools/src/{path_utils.rs:96-113,read.rs:119,1283,ls.rs:106-113,truncate.rs:48}`、`crates/kiana-tools/src/file_mutation_queue.rs:332-352` | 本项目 | 路径 jail/错误码、`PermissionMode::ReadOnly`、路径解析、读/列/截断上限 | `fs.list`/`fs.read` 直接复用；`fs.write` **不得**复用非原子的 `write_file`（`write.rs:108-127`→`read.rs:1154`），另写 temp+rename | `crates/kiana-host/src/fs.rs` |
| `ClaudeCode/src/components/diff/DiffDetailView.tsx:1-280` + `DiffDialog.tsx:1-382` + `DiffFileList.tsx:1-291` | 无 | 变更详情/文件列表、接受/拒绝交互、空态 | 语义参考；UI 用自家组件重写；渲染数据来自 `checkpoint.diff` | `desktop/src/features/review/` |
| `ClaudeCode/src/components/AutoUpdater.tsx:1-197`（`export function AutoUpdater` 23）+ `src/components/Settings/Config.tsx:139-171`（per-source 快照 + `updateSettingsForSource` 的 undefined-deletes-key 语义）+ `src/utils/settings/constants.ts:7-44`（`SETTING_SOURCES`/`getSettingSourceName`；注意其 5 源与 Kiana `ConfigLayerSource` 9 层不同） | 无 | 更新状态机、设置来源写入/回退语义、来源命名 | 只参考状态枚举与信息层级，不复制代码/文案；Kiana 来源标签以 `ConfigLayerSource` 为准（无 locked 展示可抄，需自写） | `UpdateSection.tsx`、settings 来源标签 |
| `ClaudeCode/src/components/mcp/MCPListPanel.tsx`、`MCPSettings.tsx`、`memory/MemoryFileSelector.tsx` | 无 | MCP 列表/编辑、记忆文件选择交互 | 交互参考；数据全部来自 host RPC；不复制文案 | `settings/mcp/`、`settings/memory/` |

## 验收条件

> 所有 AC 均要求可重复、可机器判定。Rust 测试用 nextest；前端用 Vitest；端到端用 tauri-driver + WebDriver（无显示环境走 `xvfb-run`）。测试文件路径为新增文件，测试名可微调但必须在 PR 中锚定；快照提交 `*.snap`。

### 协议 v2

**WP23-AC01 版本协商与 v1 兼容**
- 场景：Given 旧客户端首行不带 `v`，When 发送 `{"type":"get_state","id":1}`，Then 服务端按 v1 回包；新客户端发 `{"v":2,"id":1,"method":"session.get_state"}` 得 v2 回包；`{"v":3,...}` → `error.code="unsupported_version"` 且连接关闭。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(protocol_v2_negotiation)'`（新文件 `crates/kiana-rpc-print/tests/protocol_v2.rs`）。
- 通过：退出码 0；既有 `command_types_cover_33_literals` 仍绿；错误帧含 `id=1,code=unsupported_version`，关闭前最后一行可被解析。

**WP23-AC02 seq、心跳与背压**
- 场景：Given 订阅者，When 连续产生 5000 条事件且消费端暂停，Then `seq` 严格递增且无空洞；每 15s 一条 `{"type":"heartbeat","seq":N}`；队列超 4096/滞后超 1024 时发一次 `resyncRequired`，不静默丢事件；恢复消费后继续递增。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(seq_heartbeat_and_backpressure)'`；fixture 用 fake clock。
- 通过：断言 `seq` 差分全为 1；`resyncRequired` 恰好 1 次且带 `lastSeq`；心跳数量 = 观测窗口/15s；内存中未确认事件 ≤ 4096。

**WP23-AC03 重连 replay 与 snapshot**
- 场景：Given 客户端 `hello {lastSeq:100}`，When 重连，Then `events.replay` 返回 seq>100 的事件且不重复；若 lastSeq 早于保留窗口或 seq 有缺口，Then 返回 `session.snapshot` + `resyncRequired`，快照含 sessions、activeWorkId、workHeaders、latestCheckpoint、terminals、settingsFingerprint。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(replay_snapshot_and_gap)'`；快照 `protocol_v2__snapshot_shape.snap`。
- 通过：`events[].seq` 均 >100 且严格递增；重复 hello 幂等；gap 用例只发 snapshot + resync，不发半截 replay；快照字段齐全且 JSON 经 `kiana-json`。

**WP23-AC04 线格式字节稳定与 daemon 投影统一**
- 场景：Given 同一事件，When 经 sidecar 与 daemon 两路输出，Then 两者 JSON 值完全一致；所有 v2 行经 `serialize_wire_line`/`serialize_event_line`，数字/键序由 `kiana-json` 固定；golden fixture 的 SHA-256 不变。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(wire_bytes_and_daemon_parity)'`；golden 文件 `crates/kiana-rpc-print/tests/fixtures/protocol_v2/golden.jsonl`，测试内固定 sha256；insta 快照 `protocol_v2__wire.snap`。
- 通过：快照逐字节匹配；两路 `serde_json::Value` 相等；删除 `app.rs:2767` 的裸 `serde_json::to_value` 后 daemon 测试仍绿。

**WP23-AC05 错误码、分帧与既有命令兼容**
- 场景：unknown method → `method_not_found`；params 类型错 → `invalid_params`；无 token → `unauthorized`；单行 >8MiB → `line_too_large` 且连接保持；无 UI 客户端（headless，未注册 ui handler）时审批/`extension_ui_request` 按策略立即返回默认拒绝且不挂起，后续命令仍可处理；`ui.timeoutMs` 到期 → `ui_timeout`；原有 33 个命令（含 `extension_ui_response`）行为不变。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(errors_framing_and_legacy_commands)'`；再跑 `cargo nextest run -p kiana-rpc-print`。
- 通过：错误帧都回显 `id` 且 `code` 为上述枚举值；超长行后下一条合法命令仍成功；headless 用例 500ms 内返回且不阻塞事件循环；`ui_timeout` 用例在 fake clock 下按阈值触发；包内全部测试绿。

### Work 写操作

**WP23-AC06 Work 查询**
- 场景：Given 空 store，When `work.list`，Then `{works:[],total:0}` 而非错误；有记录时返回 `WorkHeader`（id/objective/lifecycle/updatedAt/runCount）；`work.get` 未知 id → `work_not_found`；`work.runs` 返回 run 摘要；`work.graph` 返回图视图；旧 `WorkRecord` JSON（缺新可选字段）经 serde default 正常加载。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(work_read_rpc)'`（`crates/kiana-rpc-print/tests/work_rpc_v2.rs`，fake `AgentSessionFacade`）；旧数据用例读取 `tests/fixtures/work/legacy_record.json`。
- 通过：空集字段与类型断言；旧记录加载无错；JSON 快照 `work_rpc_v2__list.snap` 匹配。

**WP23-AC07 创建幂等**
- 场景：Given `clientRequestId="r-1"`，When 连续两次 `work.create`，Then 返回同一 `workId`，store 仅 1 条；缺 `objective` → `invalid_params`；不同 requestId 同 objective 允许创建两条；重启 host 后重放同 requestId 仍返回原 id。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(work_create_idempotent)'`。
- 通过：两次响应 `workId` 相等；`work.list.total==1`；错误码与字段断言；重启用例用临时目录重建 server。

**WP23-AC08 use / clear / legacy**
- 场景：`work.use {id}` 设 active 并追加 `ACTIVE_WORK_CUSTOM_TYPE` 条目、广播事件；`work.legacy {enabled:false}` 后 `work.create` → `legacy_disabled`；`work.clear` 只清 active，不删记录；`work.use` 未知 id → `work_not_found`。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(work_use_clear_legacy)'`。
- 通过：会话自定义条目数量 +1 且内容含 id；禁用后创建被拒；记录数不变。

**WP23-AC09 生命周期写操作与审计**
- 场景：`work.submit`/`work.verify`/`work.accept`/`work.reject` 分别映射 `submit_work`/`finish_work_verification`/`verify_work`/`force_accept_work` 等既有 API；force accept 无 `reason` → `reason_required`；状态不允许 → `invalid_transition`（附当前/期望 lifecycle）；每次成功操作写审计条目（含 actor=`desktop`、workId、action、reason）。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(work_lifecycle_rpc)'`；审计用例 `cargo nextest run -p kiana-session -E 'test(work_audit_actions)'`。
- 通过：生命周期迁移序列与预期一致；错误码断言；审计文件行数 = 成功操作数，字段完整。

**WP23-AC10 close / archive / fork 与非法迁移**
- 场景：`work.fork` 产生新 work 且追加 `kiana.work.verification`；`work.close` 后默认列表不含；`work.archive` 后 `includeArchived:true` 可见；对 closed 记录 submit → `invalid_transition`；对不存在记录 close → `work_not_found`。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(work_close_archive_fork)'`。
- 通过：新 workId 不同且父子关联正确；默认/含归档列表计数差 1；非法迁移不改状态。

**WP23-AC11 Work 事件实时与恢复对账**
- 场景：Given GUI 已订阅，When create→submit→verify，Then 依次收到 `work.event`（含 workId/kind/seq），重连后按 lastSeq 补齐且不重复；模拟 submit 中途 host 被杀，重启后该 Work 呈 `needs_manual_reconciliation` 且 `session.snapshot` 暴露，GUI 显示对账横幅。
- 验证：`cargo nextest run -p kiana-rpc-print -E 'test(work_events_replay_and_reconcile)'`；崩溃用例在 `crates/kiana-host/tests/work_reconcile.rs`；横幅 UI `pnpm -C desktop exec vitest run src/features/work/reconcile-banner.test.tsx`。
- 通过：事件 kind 序列匹配；无重复 seq；重启后 `list` 含该状态；snapshot 字段可断言；进程退出码 0；横幅在 `needs_manual_reconciliation` 时可见、其它状态不可见。

### 检查点 diff 与回滚

**WP23-AC12 检查点列表**
- 场景：Given 同一 workdir 有 N 次 checkpoint，When `checkpoint.list`，Then 按时间倒序返回 `{commit,tree,createdAtMs,message,workdir,snapshots}`；无检查点 → `[]`；`CheckpointMetadata` 损坏 → `checkpoint_corrupt`，不 panic；旧 `version:1` 元数据文件可读。
- 验证：`cargo nextest run -p kiana-session -E 'test(checkpoint_list)'`（新文件 `crates/kiana-session/tests/checkpoint_diff.rs`）。
- 通过：顺序与计数断言；损坏文件用例进程存活且错误码正确；旧 fixture `tests/fixtures/checkpoint/metadata_v1.json` 解析通过。

**WP23-AC13 diff 名称状态与限额**
- 场景：Given 最新 checkpoint → 工作区有新增/修改/删除/重命名，When `checkpoint.diff`，Then 每项返回 `{path,status,additions,deletions,binary,skipped?}`；`../etc/passwd`/绝对路径 → `invalid_params`；越界符号链接 → `skipped:"symlink_escape"`；文件数 >2000 或总字节 >8MiB → `truncated:true` 并带 `totalFiles,totalBytes`；`from`/`to` 可指定任意两个 commit，未知 commit → `checkpoint_not_found`。
- 验证：`cargo nextest run -p kiana-session -E 'test(checkpoint_diff_names_and_limits)'`。
- 通过：状态集合与 `git status --porcelain` 对照一致；路径安全用例无文件读取；限额字段断言。

**WP23-AC14 diff 内容 golden**
- 场景：When 对文本文件取 `includeContent:true`，Then 返回统一 diff 文本（`---/+++`、hunk 头、行号）且字节稳定；二进制 → `binary:true` 无内容；CRLF 原样保留；单文件 >2MiB → `skipped:"too_large"`；内容中的 `\ No newline at end of file` 正确。
- 验证：`cargo nextest run -p kiana-session -E 'test(checkpoint_diff_content_golden)'`；insta 快照 `checkpoint_diff__content.snap`；fixture 在 `crates/kiana-session/tests/fixtures/checkpoint/`。
- 通过：快照逐字节匹配；二进制/大文件字段断言；diff 结果经 `kiana-json` 序列化后两次调用字节相同。

**WP23-AC15 按路径恢复与用户改动保护**
- 场景：Given 两个文件，一个 agent 改、一个用户手改，When `checkpoint.restore {paths:["a.txt"],confirm:true}`，Then 只恢复 `a.txt`；用户改动的 `b.txt` 返回 `skipped_user_modified` 且哈希不变；`paths` 为空 → `invalid_params`；路径越界 → `path_outside_workspace`；不传 `confirm` 只返回预览（restorePlan），不改文件。
- 验证：`cargo nextest run -p kiana-session -E 'test(restore_paths_and_user_edits)'`。
- 通过：文件 SHA-256 前后对照；报告字段 `restored/skipped` 正确；预览模式工作区哈希全不变。

**WP23-AC16 恢复失败回滚与旧数据兼容**
- 场景：Given 恢复途中目标目录只读导致写入失败，When 执行 restore，Then `RestoreTransaction` 回滚，工作区所有文件哈希与恢复前完全一致；嵌套 git 仓库路径 → `nested_repository`；`CheckpointMetadata` 新增可选字段后，旧版文件读取/写回仍成功（version 保持 1 或按迁移规则升 2 并可回滚）。
- 验证：`cargo nextest run -p kiana-session -E 'test(restore_rollback_and_metadata_compat)'`；迁移用例 `-E 'test(checkpoint_metadata_migration_roundtrip)'`。
- 通过：失败前后全树哈希清单相等；错误码断言；旧 fixture 读取后字段值不变，迁移写回可被旧解析器忽略未知字段。

### 文件树与编辑器

**WP23-AC17 fs.list / fs.read 工作区 jail**
- 场景：`fs.list {path:""}` 返回一层/递归条目（含 name/type/size/mtimeMs），忽略 `.git/node_modules/target`；`..`、绝对路径、指向工作区外的符号链接 → `path_outside_workspace`；文件 >2MiB → `file_too_large`；二进制 → `encoding:"base64"`；目录不存在 → `not_found`。
- 验证：`cargo nextest run -p kiana-host -E 'test(fs_list_read_jail)'`（新 crate `crates/kiana-host`，测试文件 `tests/fs_jail.rs`）。
- 通过：所有越界用例均无读取发生（用目录外哨兵文件断言）；编码/大小字段匹配；忽略项不出现。

**WP23-AC18 fs.write 冲突、原子性与审计**
- 场景：Given `expectedSha256` 与磁盘一致，When `fs.write`，Then 写入成功并返回新 `sha256`；不一致 → `conflict` 且附 `currentSha256`，文件不变；磁盘不存在且 `expectedSha256` 省略/为 `null` → 新建成功；磁盘已存在但省略 `expectedSha256` → `conflict`（不静默覆盖）；目标是目录 → `invalid_target`；权限模式 `ReadOnly` → `permission_denied`；写入用临时文件+rename，保留原权限位；每次成功写入在会话账本留 `record_agent_write` 条目；失败无 `.tmp` 残留。
- 验证：`cargo nextest run -p kiana-host -E 'test(fs_write_conflict_atomic_audit)'`。
- 通过：哈希与权限位断言；冲突后内容字节不变；审计条目字段（path/hash/atMs）存在；目录中无临时文件。

**WP23-AC19 CodeMirror 编辑器行为**
- 场景：默认 `fs.write` 未开启时编辑器只读并显示“只读”标识；开启后可编辑，脏标记生效；保存携带打开时 sha256；外部改动导致冲突时显示横幅、保留本地缓冲、允许“重新加载/覆盖”二选一；>2MiB 文件自动只读并提示；语法高亮按扩展名生效。
- 验证：`pnpm -C desktop exec vitest run src/features/files/editor.test.tsx`（Vitest + jsdom）。
- 通过：退出码 0；只读/脏/冲突/大文件四组断言；语言扩展按扩展名映射断言（`.rs`→rust、`.ts`→typescript）；保存请求体含 `expectedSha256`；冲突后本地文本仍在。

**WP23-AC20 大文件树与刷新**
- 场景：Given 10k 文件，When 打开文件树，Then 首屏返回 `truncated:true,total:10000` 且渲染节点 ≤200；watcher 每 workdir 仅 1 个；单文件变化只失效对应路径；展开/折叠不重复全量拉取。
- 验证：`pnpm -C desktop exec vitest run src/features/files/file-tree.test.tsx` + `cargo nextest run -p kiana-host -E 'test(fs_list_large_tree)'`。
- 通过：前端断言渲染节点数与失效路径；Rust 侧断言 `truncated/total` 与 watcher 注册数 =1；无重复 fs.list 调用（mock 计数）。

### PTY 终端

**WP23-AC21 kiana-pty 引擎移植**
- 场景：移植后的 crate 通过 codex 原有测试：`sh -c 'printf hello'` 读取到 `hello` 且退出码 0；`cat` 写入回显；`resize` 后 `stty size` 反映新尺寸；`terminate` 后子进程退出；Windows 分支仅在 `cfg(windows)` 编译。
- 验证：`cargo nextest run -p kiana-pty`；关键用例 `pty_spawn_echo_and_exit`、`pty_resize_reflects_size`、`pty_terminate_kills_child`。
- 通过：全部移植测试绿；Linux CI 无 `#[ignore]` 的 PTY 用例；`cargo check -p kiana-pty --target x86_64-pc-windows-msvc` 在有工具链的 job 通过（可单独 job）。

**WP23-AC22 terminal RPC 生命周期、顺序与背压**
- 场景：`terminal.create {cwd,cols,rows,shell?}` 返回 `terminalId`；`terminal.input` 接受 base64；输出事件 `terminal.output` 带 `terminalId/seq/dataBase64`，字节顺序与写入一致；1MB 突发不丢字节（读端暂停→恢复）；未知 id → `terminal_not_found`；已退出终端 `terminal.input` → `terminal_exited`；shell 启动超时（fake clock >10s）→ `terminal_start_timeout` 且不残留子进程；`terminal.kill` 幂等；`terminal.resize` 后尺寸生效。
- 验证：`cargo nextest run -p kiana-host -E 'test(terminal_lifecycle_and_backpressure)'`（`crates/kiana-host/tests/terminal_rpc.rs`）。
- 通过：输入字节数 = 输出字节数（去掉回显策略差异时按 `cat` 断言）；seq 严格递增；背压期间无 `dropped>0`；未知 id/已退出/启动超时错误码；超时用例后进程表无该 terminal 子进程。

**WP23-AC23 cwd/权限/清理**
- 场景：cwd 在工作区外 → `path_outside_workspace`；权限模式 `ReadOnly` 且未显式 `allowInReadOnly:true` → `permission_denied`；应用退出或 host 被杀后，所有子进程 2s 内终止，`/proc` 无孤儿；terminalId 释放后可复用；重复 create 同一 id 不允许。
- 验证：`cargo nextest run -p kiana-host -E 'test(terminal_cleanup_no_orphans)'`（Linux；Windows 用 JobObject 用例替代）；手动 tmux 步骤记录在 `docs/guide/desktop.md`。
- 通过：越界/权限错误码；退出后 2s 扫描无 ppid=host 的子进程；id 复用计数断言。

### 设置页

**WP23-AC24 MCP 配置 CRUD 与重载**
- 场景：`mcp.list/add/update/remove` 走既有 `load_mcp_config`/`add_mcp_server_config`/`update_mcp_server_config`/`remove_mcp_server_config`；**可写 scope 仅 `McpServerScope::Global`（`<agentDir>/mcp.json`）与 `Project`（`<cwd>/.kiana/mcp.json`）**；`Extension` 条目只读，写入返回 `mcp_scope_readonly`；同名 global+project 按既有覆盖语义（`McpServerEntry.override`）呈现，id 带 scope；新增后 `mcp.reload` 返回新服务器及工具数；非法命令 → `mcp_invalid`；列表只回 `envKeys`，绝不回 env 值。
- 验证：`cargo nextest run -p kiana-host -E 'test(settings_mcp_crud)'`；配置字节经 `kiana-json` 断言（键序/数字格式与现有 `mcp.json` 写法一致）。
- 通过：写入落 `global`/`project` 两个文件，`extension` 条目不可写；重载工具数变化；敏感值不出现于响应（字符串搜索 `secret` 无命中）；错误码正确；写盘前后非目标条目字节不变。

**WP23-AC25 MCP 信任与并发冲突**
- 场景：项目未信任时写 project scope → `trust_required`；外部手改配置后 GUI 用旧指纹写入 → `config_changed` 并附 diagnostics；删除运行中的服务器会先停止；旧配置文件缺 `scope` 字段时 `McpServerEntry.scope = None`（序列化省略该键），加载/写回成功且不改写为其它值。
- 验证：`cargo nextest run -p kiana-host -E 'test(settings_mcp_trust_conflict)'` + `cargo nextest run -p kiana-builtin-extensions -E 'test(mcp_config_backward_compatible)'`。
- 通过：错误码与 diagnostics 字段；旧配置加载成功且 `scope` 保持省略；运行状态停止事件存在。

**WP23-AC26 记忆页**
- 场景：`memory.list {scope}` 返回 `{id,title,path,scope,updatedAt}`；`memory.search` 子串匹配大小写不敏感；`memory.delete` 删除条目并重建 `MEMORY.md` 索引、写 `audit.jsonl`；项目 scope 未信任 → `trust_required`；同名不同 scope 用 scoped id 区分；默认 `auto_extract` 仍为 false（行为不变）。
- 验证：`cargo nextest run -p kiana-host -E 'test(settings_memory)'` + `cargo nextest run -p kiana-memory -E 'test(memory_service_delete_and_index)'`。
- 通过：索引文件字节与 `kiana-json` 快照匹配；审计行 +1；同名两 scope 各自可读。

**WP23-AC27 扩展启用/禁用**
- 场景：`extensions.list` 返回 `{id,enabled,scopes}`，`scopes` 是 `global`/`project` 的子集；`extensions.set_enabled {id,scope,enabled}` 只接受 `SettingsScope::Global|Project`（传 `local` → `invalid_params`），经 `SettingsManager::set_extension_paths`/`set_project_extension_paths` 写入对应 scope 的 `extensions: Vec<String>` 且去重；`enabled` = 出现在任一 scope 数组的并集，禁用 = 从两个 scope 都移除；未知 id → `extension_not_found`；项目 scope 的启用受信任门限制；外部编辑 settings 后 `reload` 返回 `external_change` 诊断，GUI 不覆盖用户改动。
- 验证：`cargo nextest run -p kiana-host -E 'test(settings_extensions)'`；settings 文件用 `kiana-json` 比对。
- 通过：global/project 两 scope 数组内容断言（无 `local` scope）；无重复项；禁用后两处均无该 id；诊断存在且 GUI 只提示；未知 id 错误码。

**WP23-AC28 设置来源、锁定与指纹**
- 场景：`settings.get` 对每个键返回 `{value,origin,locked}`；`origin` ∈ `ConfigLayerSource` 的 9 个 serde 值（kebab-case：`builtin|system|managed|enterprise|user|project|local|cli-flag|session`，`layers.rs:70`），其中 `SettingsScope::Global` 写入落 `user` 文件、`Project` 落 `project` 文件；`Local`（`settings.local.json`）只是配置层，桌面 RPC **不提供** Local 写入；锁定键（Managed/Enterprise 等更高优先层或 WP03 locked 集）经 RPC 写入 → `settings_locked`；非法值 → `settings_invalid` 并带 diagnostics；写入后其他键的语义与字节表示不变（`kiana-json` 键序/数字格式）；旧 settings 文件（无 fingerprint 字段）可读。
- 验证：`cargo nextest run -p kiana-host -E 'test(settings_origins_locked)'` + `cargo nextest run -p kiana-config -E 'test(settings_fingerprint_backward_compatible)'`。
- 通过：`origin` 落在 9 值枚举内且与 fixture 层一致；`local` scope 写入返回 `invalid_params`；锁定/非法值错误码；写入前后除目标键外 diff 为空；旧文件加载成功。

### 自动更新与签名

**WP23-AC29 版本/通道/URL 策略**
- 场景：`stable` 只接受同通道且版本高于当前；`beta` 可降级到 stable 需显式 `allowDowngrade`；semver 非法 → `invalid_manifest`；URL 非 https 或 host 不在 allowlist → `invalid_manifest`；低于最低宿主版本 → `unsupported_host`；检查结果含 `{version,notes,pubDate,channel}`。
- 验证：`cargo nextest run -p kiana-desktop -E 'test(update_policy)'`（`desktop/src-tauri/src/update_policy.rs` 单元测试表驱动）。
- 通过：用例表全部断言；纯函数无网络；错误枚举稳定。

**WP23-AC30 签名校验失败拒绝**
- 场景：Given 清单签名错误/公钥不匹配/内容被篡改，When 校验，Then 拒绝且不下载、不安装；合法 fixture 通过；缺签名 → `signature_missing`。
- 验证：`cargo nextest run -p kiana-desktop -E 'test(update_signature)'`；fixtures `desktop/src-tauri/tests/fixtures/updater/`。
- 通过：返回 `Err(UpdateError::Signature*)`；无网络请求（mock transport 计数 0）；合法 fixture 返回 Ok。

**WP23-AC31 安装失败回滚**
- 场景：Given 注入的 installer 在替换阶段失败，When `update.install`，Then 当前版本仍可启动、无半成品文件、暂存目录清理；再次检查可重试；成功路径只在签名通过后调用 installer。
- 验证：`cargo nextest run -p kiana-desktop -E 'test(update_install_failure_rolls_back)'`（installer trait 注入）。
- 通过：失败标记文件不存在；版本文件未变；重试计数 =2；清理断言。

**WP23-AC32 发布流水线与 manifest**
- 场景：Given 打 tag，When 触发 `desktop-release` workflow，Then 产出 Linux（AppImage + deb）、macOS（dmg，公证）、Windows（nsis，签名）与 `latest.json`；manifest 含 `version/notes/pub_date/signature/platforms` 且平台键含 `signature/url`；`createUpdaterArtifacts:true`；无 secret 时 workflow 明确失败而非产出未签名包。
- 验证：`python3 scripts/check_release_manifest.py desktop/src-tauri/tests/fixtures/updater/latest.json`（新增脚本 + 正/负 fixture）；`gh workflow run desktop-release.yml -f dry_run=true && gh run watch --exit-status`（dry_run 只校验 manifest 与 secret 存在性，不产包）；`cargo tauri build --no-bundle` 在 CI 冒烟。
- 通过：脚本对合法 fixture 退出 0、对缺签名/错平台 fixture 退出非 0；workflow 日志含三平台 artifact 名称；`latest.json` 字段断言。

### 端到端

**WP23-AC33 桌面 v1 全链路**
- 场景：Given 构建好的桌面与 `kiana-host`（mock 模型 fixture），When 依次：新建 Work → 运行 → submit → verify → accept（带 reason 的 force 路径另跑一次）→ 开终端执行 `echo` → 打开文件编辑保存 → 查看 checkpoint diff → 按路径回滚 → 修改 MCP 配置并重载 → 触发本地更新端点检查，Then 每步 UI 状态正确、事件 seq 单调、无未处理错误。
- 验证：`xvfb-run -a pnpm -C desktop e2e`（tauri-driver + WebDriverIO，用例 `desktop/e2e/desktop-v1.spec.ts`）；产物截图 `desktop/e2e/artifacts/`；host 日志 `desktop/e2e/artifacts/host.log`。
- 通过：退出码 0；截图数量与步骤数一致；每步有具体选择器断言（`[data-testid=work-list]` 行数、终端输出含 `echo` 文本、编辑器脏标记消失、diff 列表含目标路径、MCP 列表含新服务器）；`host.log` 中 `seq` 单调且无 `ERROR`；重启应用后 active work 与终端清理断言通过。

### Definition of Done（DoD）

1. WP23-AC01～WP23-AC33 全部通过，PR 中附每条 AC 的执行命令与结果摘要（失败重试需注明）。
2. 指定 crate 测试全绿：`cargo nextest run -p kiana-rpc-print -p kiana-session -p kiana-config -p kiana-memory -p kiana-builtin-extensions -p kiana-pty -p kiana-host -p kiana-desktop`（`desktop/src-tauri` 须以 `kiana-desktop` 加入 workspace members；若团队改为独立 workspace，命令换成 `cargo nextest run --manifest-path desktop/src-tauri/Cargo.toml`，AC 判定不变）；前端 `pnpm -C desktop exec vitest run`；e2e `xvfb-run -a pnpm -C desktop e2e`。
3. `cargo clippy -p kiana-rpc-print -p kiana-session -p kiana-config -p kiana-memory -p kiana-builtin-extensions -p kiana-pty -p kiana-host -p kiana-desktop --all-targets` 无新增 warning（与基线比）；`cargo fmt --check` 全绿（只校验，不自动格式化）。
4. 文档更新落点：`ARCHITECTURE.md` §5 模块树（新增 `crates/kiana-pty`、`crates/kiana-host`、`desktop/`）与附录 A（tauri 2 / 插件 / portable-pty 0.9.0 / `similar 2.7.0`（diff）/ 前端 CodeMirror 6、xterm、若采用的 `@pierre/diffs` 的精确 pin）；`docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` 增补协议 v2 章节；新增 `docs/guide/desktop.md`（构建、运行、终端权限、更新通道）与 `docs/guide/desktop-release.md`（签名/公证/secret）；`docs/EXECUTION_FLOW.md` 增桌面链路；`docs/COMMON_MISTAKES.md` 增“桌面不得直连 daemon 写”“不得绕过 SettingsManager”；`README.md` 增桌面构建说明。
5. 迁移与兼容：`CheckpointMetadata` 变更必须有读旧写新/回滚测试；协议 v1 兼容测试；旧 MCP 配置与旧 settings 文件兼容测试；新增 crate 的落盘/协议 JSON 必须经 `kiana-json`（`rg "serde_json::to_(value|string|vec)" crates/kiana-host crates/kiana-pty desktop/src-tauri/src` 只允许测试或边界处并有注释说明）。
6. 安全：仓库无签名私钥/证书；`.gitignore` 覆盖构建产物与 e2e 截图；CI secret 名称仅在 workflow 引用。
7. 约束核对：不加依赖版本升级（新增 pin 只增不改）；`kiana-pty` 的阻塞读写在 OS 线程/`spawn_blocking`，只经 channel 把字节送回 `LocalSet`，不引入 `Send` 化的会话状态、不改单线程事件循环；取消一律 `CancellationToken`（终端 kill/退出同样）；on-disk 格式（checkpoint/MCP/settings）变更均版本化并可回滚。

## 任务切片

> 每片 ≤2 天，按单工程师节奏估算；设计评审与跨片联调另计。抄源行号可直接打开；落点为新增文件，若与 WP22 实际目录冲突以 WP22 为准并在 PR 说明。

| 切片 | 工期 | 目标 | 抄源（path:line） | Kiana 落点 | AC | 前置 |
|---|---|---|---|---|---|---|
| S1 | 2d | v2 envelope、版本协商、错误码骨架 | `codex/codex-rs/app-server-protocol/src/protocol/common.rs:589-593`；`kiana-rpc-print/src/rpc_types.rs:84-262` | `crates/kiana-rpc-print/src/protocol_v2.rs`、`rpc_types.rs`、`rpc_mode.rs` | AC01,AC05 | WP21,WP22 |
| S2 | 2d | seq 分配、心跳、队列与背压接入 EventFeed | `crates/kiana-rpc-print/src/event_feed.rs:44-110,244-420` | `protocol_v2.rs`、`rpc_mode.rs` | AC02 | S1 |
| S3 | 2d | replay/snapshot/resync 与客户端 lastSeq | `codex/codex-rs/app-server-protocol/src/protocol/thread_history.rs`（resume 结构）；`event_feed.rs:356` `subscribe(since)` | `protocol_v2.rs`、`crates/kiana-rpc-print/src/rpc_client.rs` | AC03 | S2 |
| S4 | 2d | wire 统一投影、daemon 与 sidecar 合流、golden | `crates/kiana-rpc-print/src/json_event.rs:135-270`；`crates/kiana-coding-agent/src/app.rs:2751-2767` | `json_event.rs`、`app.rs`、`tests/fixtures/protocol_v2/` | AC04,AC05 | S1 |
| S5 | 2d | Work 查询 RPC（list/get/runs/graph） | `crates/kiana-session/src/agent_session/work_api.rs:9-77`；`recovery_api.rs:238`（`work_graph_view`） | `rpc_types.rs`、`rpc_mode.rs`、`protocol_v2.rs` | AC06 | S1 |
| S6 | 2d | create 幂等、use/clear/legacy | `crates/kiana-session/src/agent_session/session_admin.rs:13-46`；`panel_commands.rs:176-345`（create 183/use 194/clear 327/legacy 331） | 同上 + `crates/kiana-rpc-print/tests/work_rpc_v2.rs` | AC07,AC08 | S5 |
| S7 | 2d | submit/verify/accept/reject + 审计 | `work_api.rs:93-414`；`panel_commands.rs:246-326`（submit 246/verify 251/accept 256/reject 282/approvals 308） | `rpc_mode.rs`、`kiana-session` 审计写入点 | AC09 | S6 |
| S8 | 2d | close/archive/fork 与非法迁移 | `work_api.rs:357-497`；`panel_commands.rs:287-307`（close 287/archive 292/fork 297）；`work_store.rs:898` | `rpc_mode.rs`、`rpc_types.rs` | AC10 | S7 |
| S9 | 2d | Work 事件、重连补齐、崩溃对账 | `subagent/work.rs:627-670,1267`；`work_store.rs:741-1093` | `protocol_v2.rs`、`crates/kiana-host/tests/work_reconcile.rs` | AC11 | S2,S8 |
| S10 | 2d | checkpoint.list（私用 ref 历史） | `crates/kiana-session/src/checkpoint/mod.rs:159-346,1059-1065`（`GitRunner` struct 1059 / impl 1065） | `checkpoint/mod.rs`、`agent_session/recovery_api.rs` | AC12 | WP14 |
| S11 | 2d | diff 名称状态、路径安全、限额 | `checkpoint/mod.rs:371-537,942-1025`；`ledger.rs:107-305` | `checkpoint/diff.rs`（新）、`recovery_api.rs` | AC13 | S10 |
| S12 | 2d | 统一 diff 内容 + golden | `codex/codex-rs/git-utils/src/baseline.rs:458-550`（Rust，首选）；`codex/codex-rs/core/src/turn_diff_tracker.rs:125-368`；`qwen-code/packages/web-shell/client/utils/unifiedDiff.ts:20-130`；`checkpoint/mod.rs:1059+` | `checkpoint/diff.rs`、`tests/fixtures/checkpoint/` | AC14 | S11 |
| S13 | 2d | 按路径恢复、用户改动保护、预览 | `checkpoint/mod.rs:371-942`；`panel_commands.rs:527` | `checkpoint/mod.rs`、`panel_commands.rs`、`rpc_mode.rs` | AC15 | S10 |
| S14 | 2d | 恢复失败回滚、旧元数据迁移 | `checkpoint/mod.rs:970-1025` | `checkpoint/mod.rs`、`tests/fixtures/checkpoint/` | AC16 | S13 |
| S15 | 2d | host fs.list/fs.read + jail | `opencode/packages/app/src/workspaces/files/path.ts:1-143`；`crates/kiana-sandbox/src/execution_policy.rs:249-548`；`crates/kiana-tools/src/{read.rs:119,ls.rs:106-113,truncate.rs:48}`；`file_mutation_queue.rs:332-352` | `crates/kiana-host/src/fs.rs` | AC17 | WP22 |
| S16 | 2d | fs.write 冲突/原子/审计 | `file_mutation_queue.rs:332-352`；`checkpoint/ledger.rs:165`；**自写** temp+rename（现有 `write_file` 非原子，见现状） | `crates/kiana-host/src/fs.rs`、`kiana-host/tests/fs_jail.rs` | AC18 | S15 |
| S17 | 2d | 文件树 UI、虚拟化、watcher 失效 | `opencode/packages/app/src/workspaces/files/tree-machine.ts:68-286`、`model.tsx:1-412`、`watcher.ts:1-42` | `desktop/src/features/files/tree.ts`、`TreeView.tsx` | AC20 | S15 |
| S18 | 2d | CodeMirror 编辑器与冲突横幅 | `qwen-code/packages/web-shell/client/hooks/useComposerCore.ts:4507+`、`Editor.module.css:1-597`、`Editor.keymap.test.ts:35-108` | `desktop/src/features/files/CodeEditor.tsx`、`editor.test.tsx` | AC19 | S16 |
| S19 | 2d | `kiana-pty` crate 移植与测试 | `codex/codex-rs/utils/pty/src/{lib.rs(70),pty.rs,process.rs,child.rs,child_command.rs,process_group.rs,child_reaper.rs,spawn_helper.rs,posix_child.rs,pipe.rs,unix_io.rs,linux_fds.rs,win/*,*_tests.rs}`；`utils/pty/Cargo.toml`、`codex-rs/Cargo.toml:468` | `crates/kiana-pty/*`、根 `Cargo.toml`、`ARCHITECTURE.md` 附录 A | AC21 | 无（可与 S1 并行） |
| S20 | 2d | host terminal 服务与 RPC | `qwen-code/packages/web-shell/client/components/terminal/TerminalPanel.tsx:1-541` 的协议部分；`crates/kiana-pty` | `crates/kiana-host/src/terminal.rs`、`rpc_mode.rs`/`protocol_v2.rs` | AC22 | S19,S1 |
| S21 | 2d | 终端 UI、权限、清理无孤儿 | `qwen-code/packages/web-shell/client/components/terminal/TerminalPanel.tsx:1-541`；`opencode/packages/gui-plugins/src/terminal/machine.ts:1-767`；`terminal.tsx:155-652` | `desktop/src/features/terminal/*`、`kiana-host/src/terminal.rs` | AC23 | S20 |
| S22 | 2d | 设置壳、来源/锁定/指纹 | `opencode/packages/app/src/settings/shell.tsx:74-434`、`search-machine.ts:1-308`；`goose/ui/desktop/src/components/settings/SettingsView.tsx:1-337` | `desktop/src/features/settings/SettingsShell.tsx`、`crates/kiana-host/src/settings.rs` | AC28 | WP01,WP03 |
| S23 | 2d | MCP 配置页与 CRUD RPC | `crates/kiana-builtin-extensions/src/mcp/config.rs:99-708`；`ClaudeCode/src/components/mcp/MCPListPanel.tsx` | `kiana-host/src/mcp.rs`、`desktop/src/features/settings/mcp/*` | AC24 | S22,WP17 |
| S24 | 2d | MCP 信任/冲突/重载 | `crates/kiana-builtin-extensions/src/mcp/config.rs:566-708`；WP07 接口 | `kiana-host/src/mcp.rs`、`desktop/.../mcp/*` | AC25 | S23,WP07 |
| S25 | 2d | 记忆页 | `crates/kiana-memory/src/service.rs:174-455`、`store.rs:402-439`；`ClaudeCode/src/components/memory/MemoryFileSelector.tsx` | `kiana-host/src/memory.rs`、`desktop/.../settings/memory/*` | AC26 | S22,WP11 |
| S26 | 2d | 扩展启用/禁用与外部编辑诊断 | `crates/kiana-config/src/settings/mod.rs:167`（`SettingsScope`）、`:2770-2790`（`set_extension_paths`/`set_project_extension_paths`）、`:1348-1505`；`schema.rs:867,941` | `kiana-host/src/extensions.rs`、`desktop/.../settings/extensions/*` | AC27 | S22,WP20 |
| S27 | 2d | updater 策略与签名校验 seam | `qwen-code/packages/desktop/src-tauri/src/main.rs:487-520,845-925`；`tauri.conf.json:61-62` | `desktop/src-tauri/src/update_policy.rs`、`updater.rs`、`tauri.conf.json` | AC29,AC30 | WP22 |
| S28 | 2d | 安装失败回滚与更新 UI | `goose/ui/desktop/src/components/settings/app/UpdateSection.tsx`、`utils/githubUpdater.ts` | `desktop/src-tauri/src/updater.rs`、`desktop/.../UpdateSection.tsx` | AC31 | S27 |
| S29 | 2d | 三平台发布流水线、签名/公证、manifest 校验 | `qwen-code/.github/workflows/desktop-release.yml:541-612`、`README.md:69-79` | `.github/workflows/desktop-release.yml`、`scripts/check_release_manifest.py`、`docs/guide/desktop-release.md` | AC32 | S27 |
| S30 | 2d | e2e fixture 与全链路用例 | `qwen-code/packages/desktop/src-tauri/src/runtime.rs:31-188`（sidecar fixture 思路）；`desktop/e2e` 自建 | `desktop/e2e/*`、`desktop/src-tauri/tests/fixtures/` | AC33 | S1-S29 |
| S31 | 1d | 文档、clippy/fmt、迁移与兼容复核 | 本方案 DoD 清单 | `ARCHITECTURE.md`、`SPEC-V1.1-DELTA.md`、`docs/guide/desktop*.md`、`README.md` | DoD | S30 |

## 依赖与开放问题

### 依赖（沿用 WP 编号）

| WP | 关系 | 说明 |
|---|---|---|
| WP22 桌面 MVP | 硬依赖 | 提供 `desktop/` Tauri 壳、`kiana-host` sidecar、stdio JSONL 协议 v1、审批卡片与启动/认证路径。本包所有落点以 WP22 实际目录为准；若 WP22 尚未产出，S1/S15/S19 只能先做 crate 内部件。 |
| WP21 控制面协议 | 硬依赖 | v2 envelope、错误码、方法命名与 daemon 只读约束的 owner；本包不得另立一套协议，需与其评审后冻结 golden。 |
| WP14 会话检查点 | 硬依赖 | 提供 `CheckpointManager`、私用 git dir、`RestoreTransaction`；本包在其上增加 list/diff/按路径恢复。 |
| WP12 Work/多代理 | 硬依赖 | 提供 `WorkStore`/`WorkLifecycle`/`AgentSession` Work API 与事件；本包只做 RPC 类型化与 GUI。 |
| WP17 MCP 治理 | 硬依赖 | MCP 配置模型、校验、信任与 OAuth 边界；本包只做设置页与重载，不实现 OAuth。 |
| WP11 记忆 | 硬依赖 | `MemoryService`/索引/审计；本包只做列表/搜索/删除与 scope 展示。 |
| WP01 配置真源 | 硬依赖 | 设置写入唯一入口 `SettingsManager`；本包不新增配置文件。 |
| WP03 配置诊断热加载 | 硬依赖 | 来源/锁定/指纹/外部修改诊断；设置页直接消费。 |
| WP07 信任门 | 硬依赖 | project scope 的 MCP/扩展/记忆写入门禁。 |
| WP04 权限规则 | 软依赖 | `fs.write` 与终端的 `ReadOnly`/权限模式判断复用其语义；未合入时按现有 `PermissionMode` 实现并在 PR 标注。 |
| WP08 沙箱 | 软依赖 | 终端与文件写入应遵守 `KIANA_SANDBOX_POLICY` 的展示/约束；本包只做门禁，不做沙箱实现。 |
| WP20 集成 | 软依赖 | 发布流水线、版本号与产物命名；AC32 需与其 CI 约定对齐。 |
| WP24 Work 产品化 | 软依赖 | Work 面板的后续扩展；本包只交付写操作与基础列表。 |

### 开放问题（需用户/架构 owner 决策）

1. WP22 的实际落点与包名：本方案假设 `desktop/`（Tauri，包名 `kiana-desktop`）+ 新 crate `crates/kiana-host`；若 WP22 选择 `apps/desktop` 或把 host 放进 `crates/kiana-coding-agent` 的 bin，本方案路径需整体映射（AC 逻辑不变）。
2. 协议 v2 的 owner 与方法命名：是否接受本方案提议的 `session.*`/`work.*`/`checkpoint.*`/`fs.*`/`terminal.*` 命名；WP21 若已冻结命名，以其为准并更新 AC 的字符串断言。
3. 分发与更新渠道：Linux 是否以 AppImage 作为唯一自更新载体（deb 交给包管理器）；stable/beta 的托管地址（GitHub Releases 或自建）；是否允许 beta 降级到 stable。
4. 签名密钥与证书：Windows/macOS 证书由谁提供、CI secret 命名与轮换策略；无证书时是否允许产出“未签名仅内部测试”包（AC32 目前判失败）。
5. 编辑器写入的默认策略：本方案默认只读、显式开启写；是否需要在 v1 默认允许写（影响 AC19 的默认态断言）。
6. 终端输出是否落审计：本方案只审计命令元数据（create/input 摘要/exit），不落完整输出；若需完整录制，需新增存储与脱敏 AC。
7. `ReadOnly` 下终端的例外：是否允许“用户显式勾选后只读模式仍可开终端”；本方案要求 `allowInReadOnly:true` 显式确认。
8. Tauri 2 在目标 Linux 发行版（WebKitGTK 版本）上的最低支持范围；若 WebKitGTK 过旧导致不可用，是否退回 Electron（将推翻 S1/S19 的 Rust 侧假设）。
9. 前端栈与工具链：本方案假设 pnpm + Node 22 + React 19 + Vite + Vitest；若团队统一用 npm/yarn 或 Vue，需改落点但不改 AC。
10. 新增 `kiana-pty` 是否接受为 workspace 成员（而不是 vendored 到 host）；本方案接受，并需在附录 A 登记 `portable-pty 0.9.0`、`nix 0.28`、`similar 2.7.0` 等 pin。
11. 扩展页边界：v1 是否只做启用/禁用（本方案），安装/卸载/市场放 v2；若用户要求 v1 可安装，需补签名/信任/回滚 AC。
12. Work 的强制接受是否需要更细的角色控制：本方案只要求 `reason` 与审计；若引入 manager 审批，需要新的审批模型与 AC。
13. diff 默认基线：本方案默认“最新 checkpoint → 当前工作区”，同时支持任意两 commit；是否要在 UI 默认展示“上次 checkpoint → 本次 checkpoint”。
14. 许可合规：按用户指示未做禁抄过滤；ClaudeCode 无 LICENSE、qwen/codex/goose 为 Apache-2.0、opencode 为 MIT。若后续要开源分发，需单独做一次许可证与 NOTICE 审查（不在本包范围）。
15. 设置写入 scope：Kiana 现有 `SettingsScope` 只有 `Global|Project`（`Local` 仅是 `ConfigLayerSource` 层）。v1 桌面不提供 `settings.local.json` 直写；若产品要求 GUI 编辑 Local，需 WP01 先扩 scope 或新增专用 API，并补迁移/信任 AC。
