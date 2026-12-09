# Kiana 更新日志

本文件记录 Kiana 面向用户的重要变更。日志格式遵循 [Keep a Changelog 1.1.0]，发布版本遵循 [语义化版本 2.0.0]。

[Keep a Changelog 1.1.0]: https://keepachangelog.com/en/1.1.0/
[语义化版本 2.0.0]: https://semver.org/spec/v2.0.0.html
[Unreleased]: docs/release/RELEASE_ROADMAP_AND_GOVERNANCE.md
[1.0.0]: docs/release/RELEASE_ROADMAP_AND_GOVERNANCE.md
[0.1.0-alpha]: docs/release/v0.1.0-alpha.md

## [Unreleased]

- `v1.1` 计划提供 SSH 远端守护进程 `kiana-env` 的独立发行包，在 crates.io、npm 和 PyPI 发布三语言 SDK，并推进 PTC 盘缓存、原生分层增量折叠引擎、双向 ACP、Docker 守护支持、分层记忆和原生 WASM 插件。详见 [发布路线图与治理规范](docs/release/RELEASE_ROADMAP_AND_GOVERNANCE.md)。

## [1.0.0] - 2026-12-07

Kiana v1.0 首个稳定版本涵盖动态模型与推理强度、Agent 集群与实时工作流、Desktop IDE 与 TUI 驾驶舱、脱敏诊断及三语言 SDK。

### Added

- **动态模型与推理强度（M0）**：
  - 三层模型配置体系：内置目录、远端/本地网关 `/v1/models` 动态发现（内置 Ollama / LM Studio / vLLM / OpenAI 兼容端点预设），以及 `<agentDir>/models.json` 与 `models.d/*.json`（数组与映射叠加，条目级校验与诊断，不再因单条损坏丢弃整份目录）。
  - Desktop 模型设置页与 TUI `/model` 共用模型管理能力。TUI 可用 `Ctrl+D` 发现模型，使用 `Ctrl+P` 预检工具调用和推理能力。支持 `off` 和 `minimal` 至 `max` 六档推理强度，超出模型能力时自动调整到支持的档位。`/model` 的 Ultra 开关选择模型支持的最高 `xhigh` 或 `max` 档位。
- **Agent 集群、工作流与分层提示词（AF）**：
  - 支持可编辑的 `RoleCharter` 角色定义、Git Worktree 隔离的多代理集群调度，以及运行期可热编辑与重跑失败节点的 DAG 工作流。
  - Work 统一复用 Agent 执行底座与工作流调度，并保留四层透明验收结果展示（Run terminal / `ReceiptStatus` / `Verdict` + `GateOutcome` / `WorkLifecycle`）。
  - 主会话与 Work/Fleet 全角色切换至 7 层 `DYNAMIC_BOUNDARY` 系统提示词架构：英文提示词正文保持静态前缀稳定缓存，动态区透传 `output_language`（默认 `auto`）；引入洁净室 Rust 压缩摘要工艺（防旧指令复燃、`Open objectives` 跨代透传、丢弃大块输出功能摘要、源语言保持）及 Context X-Ray 展示层中英文 i18n 与 4 类 Cache Miss 归因。
- **Desktop IDE 与 TUI 透明驾驶舱（U0–U3）**：
  - Tauri Desktop 壳运行 SolidJS `LiveWorkbench`，由本地 `kiana-host --protocol http` 驱动。工作台集成目录信任与模型检测、Monaco Editor 和共享 `kiana-lsp` 诊断与跳转、全局搜索、`@pierre/diffs` 逐块 Accept/Revert 与撤销、`ghostty-web` 嵌入式终端，以及 Glass-Box Cockpit 四层视图。
  - TUI 默认在终端主屏（`regular`）运行并保留滚动历史，按需切入全屏叠加层。`Alt+B` 打开 Inspector Drawer（Plan / Changes / Acceptance / Context X-Ray），`Alt+W` 切换抽屉焦点，`Alt+K` 打开 Command Palette，`Alt+O` 展开 ExecCell，`Alt+S` 纠偏。首启提供统一向导，`/hotkeys` 显示当前键位。
- **远端执行、MCP 与项目维护**
  - SSH 远端执行提供源码预览。`kiana --remote ssh://user@host/path` 通过 SSH 启动 `kiana-env`，在远端工作区运行文件和 shell 工具。v1.1 计划提供守护进程的独立发行包。
  - MCP Elicitation 支持服务端向用户收集输入，MCP Sampling 支持用户批准后由当前模型执行服务端发起的推理请求。
  - `edit`、`write` 和 `apply_patch` 在本地写入成功后附上可用的 LSP 错误和警告。
  - 四层记忆架构启用 `User` 和 `Project` 两个持久层，可用 TUI `/dream` 整理已保存的记忆。`DeviceLocal`、`EphemeralMemory`、`MemorySyncEngine` 以及 `wasm_host` 原生 `.wasm` 插件发现是面向 v1.1 的库预览 API。
- **诊断、配置 CLI 与三语言 SDK（REL）**：
  - CLI 提供 `kiana doctor --bundle <path.zip>` 与 `--bundle-preview` 脱敏诊断归档导出，Desktop 提供等价导出入口。
  - CLI 提供 `kiana config get|set|unset|explain|validate|schema|backups|rollback` 与 `--ephemeral` 零落盘运行模式。Cloud Mesh 预览通过 `kiana connect` 和 `kiana sync` 使用。
  - v1.0.0 平台归档包含 `kiana`、`kiana-rpc`、`kiana-host`。Unix 和 Windows 安装脚本为三个程序提供命令入口。
  - 仓库内的 Rust（`crates/kiana-sdk`）、TypeScript（`sdks/typescript`）和 Python（`sdks/python`）SDK 已接入真实 CLI 二进制端到端测试。v1.1 计划分别发布到 crates.io、npm 和 PyPI。
  - 三种无头 SDK 均可在 `initialize.host_tools` 注册宿主工具，并通过 `call_host_tool` 回调处理模型发起的工具调用。

### Changed

- Rust 实现整合到一个工作区，28 个 crate 统一继承 `1.0.0`。独立的 Desktop 壳、UI 和三语言 SDK 也统一使用 `1.0.0` 的包版本。
- Desktop 与 TUI 统一采用 Glass-Box Cockpit 语义：可折叠工具执行单元（ExecCell）、内联审批卡、上下文 X-Ray 与四层验收状态条保持同构。
- 交互式 TUI 在未显式配置 `tuiMode` 时默认采用 `regular` 主屏模式，仅在打开侧栏抽屉或命令面板时无缝切换备用屏并保持草稿与焦点。
- `kiana`、`kiana-host` 与 Desktop 对齐 `protocol_schema = 3` 与 IDE Daemon HTTP API `v1`。CLI 与 SDK 使用 `kiana-protocol` 中的无头协议 `1.x`。
- `kiana-ai` 库通过 `UpstreamGatewayPool` 为四个模型适配器提供网关端点选择与策略回退。其余六个适配器收到网关配置时立即报错。

### Fixed

- 修复首次冷启动被 Work 选择界面阻断、事件序号停在 `0` 以及 Desktop 断连重启后会话无法续传同步的问题。
- 修复 `xhigh` / `max` 推理档位被错误压成 `high` 的问题，并在界面同时呈现请求档位与模型实际生效档位。
- 编辑器检测到磁盘并发变更时提示合并冲突，保护用户未保存修改。
- 修复 `@kiana/sdk` TypeScript 打包导出（编译输出 `dist/*.js` + `dist/*.d.ts`）以及 CLI `--help` / `kiana config --help` 与运行期行为漂移。

### Security

- `kiana-host --protocol http` 仅在回环地址监听，校验请求 Origin 与会话 Bearer Token，并将文件读写、LSP 与终端限制在已信任工作区内。
- `permissions.authorization` 支持配置 Cedar 策略与 OAP 护照校验，参与工具调用的授权判定。
- `kiana doctor --bundle` 导出前支持预览与自动脱敏，屏蔽 API Key、会话令牌、代理凭据与用户主目录隐私路径。
- CLI 自更新验证发布清单的 Ed25519 签名和归档的 SHA-256 摘要，任一校验失败即拒绝安装。Desktop 主进程提供候选安装包的 Ed25519 签名与摘要验证入口。
- 归属清单（`NOTICE`）补充第三方设计参考与开源依赖署名，包括 `billion-context`。

## [0.1.0-alpha] - 2026-11-08

本地 Linux x86_64 预览。工作区包版本为 `0.1.0`，该预览的二进制会报告历史兼容版本 `1.4.0`。

### Added

- 提供独立的 `kiana` 和 `kiana-rpc` 二进制及 `SHA256SUMS` 文件。
- 通过 `kiana --serve` 启动本地 Daemon，并提供健康检查与事件读取端点。

### Security

- Daemon 默认绑定回环地址，事件读取需要 Bearer Token。该预览已在 Linux 本机验证二进制校验和与未授权事件请求的拒绝行为。
