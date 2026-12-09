# Kiana Desktop

Kiana Desktop 是 Kiana 的本地 IDE。产品窗口统一渲染 SolidJS `<LiveWorkbench />`。Tauri 2 主进程由独立的 `desktop/Cargo.toml` 工作区构建，包名为 `kiana-desktop-shell`。前端包含 Monaco Editor、共享 LSP 诊断与跳转、Git 差异、PTY 终端和会话工作台。见 [前端入口](../../../desktop/ui/src/main.tsx)和[工作台实现](../../../desktop/ui/src/ide/LiveWorkbench.tsx)。

## 宿主和传输

`LiveHostBackend` 通过根工作区中不依赖 Tauri 的 `kiana-desktop-core::HttpSidecarSupervisor` 启动和监管 `kiana-host --protocol http`。宿主绑定 `127.0.0.1:0`，在 stdout 输出一条就绪记录。壳校验记录后向 WebView 提供 HTTP、WebSocket 端点和会话令牌。WebView 通过本地 HTTP 读写工作区、会话、Git、模型和 Work，经 WebSocket 接收事件、连接 LSP 和终端。宿主校验 Origin 与令牌，请求 WebSocket 前使用短时票据。见 [Tauri 启动](../../../desktop/src-tauri/src/live_backend.rs)、[HTTP sidecar 监管](../../../crates/kiana-desktop-core/src/sidecar/http.rs)和[前端客户端](../../../desktop/ui/src/api/kianaClient.ts)。

宿主的 `LocalSet` 承载会话运行时，依赖闭包不包含 `kiana-tui`、`kiana-interactive` 或 `kiana-coding-agent`。它通过同一个 `kiana-session::WorkEngine` 处理 TUI 与桌面共用的 Work 焦点、集群、工作流和授权书。Work 有独立身份与运行历史，切换当前会话的 Work 焦点由宿主处理。审批决定、工具执行回执、候选提交和验收结论分别有自己的记录。见 [WorkEngine](../../../crates/kiana-session/src/work_engine.rs)和 [Work 运维手册](../kiana-v1/WORK-OPERATIONS.md)。

宿主还保留 WP21 v3 stdio 和 ACP 入口。原 WP22/WP23 工作台的对象和控制面设计可追溯到 [协议消费规范](PROTOCOL-WP22.md)、[WP22 v2](../../plans/plan/v2/WP22-desktop-mvp.v2.md)和 [WP23 v2](../../plans/plan/v2/WP23-desktop-v1.v2.md)。

## 七个原生 IPC

| 命令 | 用途 |
|---|---|
| `get_daemon_endpoint` | 获取已就绪的 HTTP 和 WebSocket 端点及令牌 |
| `pick_folder` | 显示系统目录选择器 |
| `host_status` | 查询 sidecar 状态、启动次数和失败信息 |
| `host_restart` | 重启受监管的 sidecar |
| `logs_tail` | 读取有界的宿主 stderr 尾部 |
| `get_sync_status` | 读取本地 Cloud Mesh Sync 设置和状态 |
| `verify_update_package` | 按发布信任配置验证更新包 |

`main` 窗口的 Tauri capability 与 Rust 命令表限定原生调用，工作区 I/O、提示、审批与其他会话操作走宿主协议。见 [命令注册](../../../desktop/src-tauri/src/commands.rs)和[窗口 capability](../../../desktop/src-tauri/capabilities/main.json)。

[本地构建与发布](BUILD.md)
