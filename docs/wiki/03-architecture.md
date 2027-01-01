# 系统架构与 crate 所有权

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 根 Cargo workspace 分层、30 个 crate 的职责和跨层依赖规则 |
| 负责维护者 | 根 workspace 维护者与各 crate 源码维护者 |
| 最后核对 | 2026-12-20，核对账号管家、执行者和网页入口 |
| 权威性 | crate 成员与依赖以根 `Cargo.toml` 为准；业务所有权以 crate 源码入口为准 |

## 独立工作台与项目执行的边界

`kiana work desk` 进入独立目录。`kiana work desk --web` 在同一会话上挂载[本机网页](../../crates/kiana-server/src/daemon/desk.rs)。浏览器使用受限的对话、设置和项目操作接口。查看答复时只传对话版本、委派编号与 Run，不能指定路径或会话。可选的[接单适配器](../../crates/kiana-coding-agent/src/work_cli/batch/browser.rs)保留启动时选定的目录。Personal PM 的工具不能调用这个适配器。用户确认后，[批量执行器](../../crates/kiana-coding-agent/src/work_cli/batch.rs)按依赖在本机启动普通项目进程。每个进程用[本地账本](../../crates/kiana-session/src/personal_home/portfolio/execution.rs)核对、认领和裁决。自动回执只含摘要。原项目回应的规划问题可从已授权的网页单独请求或从原项目查看。[执行者答复](user/agent-and-work.md#查看执行者答复)也可在独立终端工作台打开工单后按当前本机登记只读查询。网页仍需授权目录且限已验收答复。

[团队模块](../../crates/kiana-session/src/personal_home/team/mod.rs)拥有分工、流程和任务状态。CLI 命令、[原生 TUI](../../crates/kiana-coding-agent/src/app/work_tui/mod.rs)和[网页](../../crates/kiana-server/src/daemon/desk/work.rs)调用同一套动作。打开终端里的 `/web` 时，两个视图共享 [DeskClient](../../crates/kiana-server/src/daemon/desk/local.rs) 中的对话状态和 Office。项目工单只通过已有的项目组合授权和验收。[数据流与恢复约定](16-work-teams.md)列出各层责任。

## 运行期分层

依赖关系整体从基础值类型、平台能力向业务装配和产品入口增长。对外入口不能反向成为底层 crate 的业务依赖。

```mermaid
flowchart BT
    json[kiana-json / sandbox]
    base[kiana-core / telemetry / protocol / mcp / env]
    ai[kiana-ai / memory / sdk / codemode]
    agent[kiana-agent-core / session-core / policy / tui]
    config[kiana-config / ext-api / desktop-core]
    tools[kiana-tools]
    ext[kiana-extensions / resources]
    session[kiana-session]
    surfaces[kiana-selectors / kiana-server / kiana-host]
    cli[kiana-coding-agent / kiana-evals]
    json --> base --> ai --> agent --> config --> tools --> ext --> session --> surfaces --> cli
```

图用于表达职责增长的方向，不代替精确编译依赖。部分 crate 有多类依赖，新增依赖前以 manifest 与 architecture gate 检查为准。

## crate 职责表

| crate | 所有权范围 | 常见改动入口 |
| --- | --- | --- |
| `kiana-json` | 与 JavaScript 兼容的 JSON 数值、字符串、truthy 和键顺序语义 | `crates/kiana-json/src/` |
| `kiana-sandbox` | 命令进程的文件系统/网络隔离及平台后端 | `crates/kiana-sandbox/src/` |
| `kiana-core` | 共享基础设施、路径、配置、存储、进程、Git、HTTP 和通用工具 | `crates/kiana-core/src/` |
| `kiana-telemetry` | Span、Metrics、Propagation、Store 等遥测契约与实现 | `crates/kiana-telemetry/src/` |
| `kiana-pm-core` | 管家对话、设备选择、派工、审批与验收规则，原生和 WASM 共用 | `crates/kiana-pm-core/src/` |
| `kiana-protocol` | Headless 输入、结果、权限回调和增量 JSONL 协议 | `crates/kiana-protocol/src/` |
| `kiana-mcp` | MCP 协议、stdio/HTTP/in-memory 传输和认证 | `crates/kiana-mcp/src/` |
| `kiana-env` | 远端工作区的独立执行守护进程 | `crates/kiana-env/src/` |
| `kiana-ai` | Provider、请求/响应流、消息类型和模型元数据种子 | `crates/kiana-ai/src/`、`data/` |
| `kiana-memory` | 用户与项目持久记忆的抽取、存储、召回和整合 | `crates/kiana-memory/src/` |
| `kiana-sdk` | Rust 子进程 SDK 客户端 | `crates/kiana-sdk/src/` |
| `kiana-codemode` | 受限 WASM/QuickJS 编程式工具调用 | `crates/kiana-codemode/src/` |
| `kiana-agent-core` | Agent 状态机、流、循环、事件、预算和工具调度 | `crates/kiana-agent-core/src/` |
| `kiana-session-core` | 消息、会话索引/持久化、投影、统计和格式演进 | `crates/kiana-session-core/src/` |
| `kiana-policy` | 工具调用授权策略与生命周期 Hooks | `crates/kiana-policy/src/` |
| `kiana-tui` | 终端输入/渲染、主题、排版、动效和共用控件 | `crates/kiana-tui/src/` |
| `kiana-config` | 配置、认证、模型合成、ModelRuntime、信任和键位 | `crates/kiana-config/src/` |
| `kiana-ext-api` | 扩展、工具、Hook 和提示词的公开类型定义 | `crates/kiana-ext-api/src/` |
| `kiana-desktop-core` | 由 [Kiana IDE](decisions/ADR-021-KIANA-IDE.md) 的 Node-API 模块复用的 Host 进程管理与事件恢复库 | `crates/kiana-desktop-core/src/` |
| `kiana-tools` | 内建文件、搜索、shell、远端环境和工具结果 | `crates/kiana-tools/src/` |
| `kiana-resources` | Skills、项目指令、提示词模板、资源包和加载器 | `crates/kiana-resources/src/` |
| `kiana-extensions` | 扩展加载、QuickJS 运行时、事件派发和内置扩展 | `crates/kiana-extensions/src/` |
| `kiana-session` | AgentSession 装配、业务会话 API 与 Work Engine | `crates/kiana-session/src/` |
| `kiana-lsp` | 连接外部 LSP server 的 JSON-RPC 客户端生命周期 | `crates/kiana-lsp/src/` |
| `kiana-server` | Print、JSONL、RPC 服务模式和客户端适配 | `crates/kiana-server/src/` |
| `kiana-selectors` | 首次设置、会话和配置选择、扩展输入、外部编辑器。组件只处理局部输入和渲染 | `crates/kiana-selectors/src/` |
| `kiana-host` | 本机控制面、多客户端协议和 ACP 宿主 | `crates/kiana-host/src/` |
| `kiana-coding-agent` | CLI、启动编排、模式分发、Agent 和 Work 原生终端、可选兼容客户端、升级和 SDK 导出 | `crates/kiana-coding-agent/src/` |
| `kiana-evals` | 私有 Docker/native 任务评测运行器与报告生成 | `crates/kiana-evals/src/` |

根 workspace 有 30 个成员。`ide/native/` 单独锁定 Node-API 依赖，由 `ide/` 随 Linux 编辑器打包。`desktop/` VS Code 扩展目录独立维护且从 Cargo workspace 排除。Codex 上游源码在 `third_party/codex/`，不属于 Kiana crate。

## 代码在用、迁移与退出主路径的状态

- **正在用**：CLI 与终端装配在 `crates/kiana-coding-agent/src/`（入口分派在 `app/`，Agent 会话界面在 `agent_tui/`，个人工作台 PM Home 在 `app/work_tui/`，共用终端事件与组件在 `terminal_ui/` 和 `crates/kiana-tui/`）；详见 [Kiana 终端界面](09-terminal-ui.md) 与 `lib.rs` 模块说明。
- **正在迁移**：常规终端正往“Agent 标签 + Work 标签”的合一终端（`app/modes/unified.rs`）收敛，项目 Work 会话视图、`kiana work --classic` 仍并存；终端文案与组件仍在迁移（见 `09-terminal-ui.md` 的在做项）。
- **已退出主路径 / 仅作可选兼容**：`crates/kiana-coding-agent/src/codex_ui/` 是可选外部兼容客户端桥接，原生终端不启动它，也不把输入和凭据交给它（`crates/kiana-coding-agent/src/codex_ui/mod.rs` 头注释）；上游参考源码在 `third_party/codex/`，不属于 Kiana crate，不要在里面改产品逻辑。

## 云端核心库的运行边界

[同一个管家与多台设备](17-account-pm.md)说明账号服务与自托管宿主如何装配同一个 PM 核心。

`wasm32-unknown-unknown` 上的模型请求通过 [FetchClient](../../crates/kiana-ai/src/http/fetch.rs) 进入宿主的 `fetch`。`HttpClient` 返回状态、响应头和有界字节流，SSE 解析继续使用原生版本的适配器。读取超时、整条请求的截止时间和调用方取消都能终止网络请求。主机传来的错误不拷贝请求 URL 的路径、查询参数或密钥。WebSocket 握手通过 [WebSocketTransport](../../crates/kiana-ai/src/http/socket.rs) 建立，当前模型 WebSocket 适配器只在原生端启用。

原生端用 Tokio 驱动网络、计时器和后台任务。Worker 用宿主事件循环、定时器和显式传入的配置。`kiana-session-core` 在两端提供消息、迁移和会话投影。会话文件、进程内代理、浏览器登录回调和 OTLP 网络导出器仅在原生端装配。这样 Worker 可以用自己的存储和账号提供方，无法通过这些模块访问项目目录或运行命令。复现方法见[可移植性验证](12-validation.md#验证-wasm-核心库)。

## 所有权规则

- `kiana-agent-core` 拥有 Agent loop，不拥有磁盘会话格式或 UI 布局。
- `kiana-session-core` 拥有会话数据模型和读写；`kiana-session` 拥有上层会话操作、执行运行时和业务工作流。
- `kiana-policy` 决定操作授权；`kiana-sandbox` 实施进程限制；`kiana-tools` 执行工具。不要把三种职责合并到其中一层。
- `kiana-config` 合成当前配置与运行时模型；`kiana-ai` 实现 provider 协议。不要让界面直接保存密钥或调用 provider HTTP。
- `kiana-ext-api` 是扩展类型和公开接口的唯一所有者；加载与执行属于 `kiana-extensions`。
- `kiana-coding-agent` 是 CLI 装配层，不能成为通用业务规则的旁路实现。
- `kiana-host`、RPC、可选客户端桥接和 SDK 是接口适配层。业务判定仍委托拥有状态的 session/runtime。

## 跨 crate 的传递边界

跨层状态以明确结构、事件或命令传递。共享数据库或全局可变对象不是层间 API。对业务操作应保留请求身份、所属会话/工作、决策来源和结果状态。对 UI 摘要应使用只读投影，避免 UI 通过重新解释账本改变业务状态。

## 定位改动

先从页面目录选择领域，再用 `rg` 搜索类型和调用点。新增模块前检查现有 owner crate、公开导出和依赖 DAG。若功能横跨 Agent、Work、协议和 UI，在 PR 中列出每一段链路与状态归属，不要只按修改文件数估算责任。

## 维护本页

workspace 成员、依赖 DAG、职责或程序集成改变时由相应 crate 维护者更新。本表适合做入口导航，不含每个 crate 的完整模块树；详细模块契约归各专页。

工具结果图文协议：Responses 保留原始图文块顺序；Chat Completions 的工具消息仅支持文本，使用块位置关联后续图片，不重复正文或图片。纯文本保持原行为；不支持图片的模型沿用图片省略占位。Anthropic 正常工具结果保留图文顺序，空文本块不发出。错误结果的图片按协议限制移到后续消息。

错误工具结果多图关联：Anthropic 和 Bedrock Claude 将错误结果的图片移到工具结果后，使用对应序号区分每张图片。

Gemini 和 Mistral 工具结果保留多图与文字的原始关联，错误状态保持可识别；纯文字和不支持图片的降级保持原行为。Gemini 3 以函数结果引用关联图片，较旧模型以文本位置标记关联后续图片。
