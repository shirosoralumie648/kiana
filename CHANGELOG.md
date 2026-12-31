# Kiana 更新日志

本文件记录 Kiana 面向用户的重要变更。日志格式遵循 [Keep a Changelog 1.1.0]，发布版本遵循 [语义化版本 2.0.0]。

[Keep a Changelog 1.1.0]: https://keepachangelog.com/en/1.1.0/
[语义化版本 2.0.0]: https://semver.org/spec/v2.0.0.html
[Unreleased]: docs/wiki/13-release-and-compatibility.md
[0.2.0]: https://github.com/shirosoralumie648/kiana/releases/tag/v0.2.0
[0.1.0]: https://github.com/shirosoralumie648/kiana/releases/tag/v0.1.0

## [Unreleased]

## [0.2.0] - 2026-12-31

本机 Agent 和 Work 无需登录 Kiana 账号。要在多台设备之间接着工作，请使用发行包的默认账号服务，或按[自托管指南](https://github.com/shirosoralumie648/kiana/blob/v0.2.0/docs/wiki/user/cloud.md#从零部署)运行 `kiana cloud deploy`。已有服务可用 `KIANA_API_BASE_URL` 指定地址。

### 账号与多设备

- **设备配对** 在每台电脑上运行 `kiana login --device-code`，通过浏览器授权后，用 `kiana devices list` 查看设备和在线状态。可单独撤销不再使用的设备。
- **多设备管家** 在工作电脑上登记项目并启动 `kiana daemon --executor`，就能从其他设备派工、审批和跟进结果。项目命令仍在获准接单的电脑上执行。
- **加密备份** 默认关闭。启用后可按项目备份会话。换机前请[导出并妥善保存恢复密钥](https://github.com/shirosoralumie648/kiana/blob/v0.2.0/docs/wiki/user/backup.md)，在新设备上用 `kiana backup restore --dry-run` 预览恢复范围。
- **托管模型与控制台** 管理员配置模型后，可使用 OpenAI Chat Completions、OpenAI Responses、Anthropic Messages 和 Gemini 四种接口。登录网页控制台可查看用量、请求记录，管理设备、通知和备份。

### 安装与日常使用

- **安装包** CLI、RPC 和 Host 共享一个主程序。需要兼容客户端时再单独下载 `kiana-codex`。发行附件另含 VS Code 扩展 `kiana-vscode-0.2.0.vsix`、Kiana IDE 安装包和自托管包 `kiana-cloud-0.2.0.tar.gz`。
- **Agent** 支持在任务运行中用 `Shift+Tab` 切换权限。`/permissions` 可设默认档位，`/permissions report` 查看权限与沙箱。`/model` 可一起选择并保存模型和推理强度。
- **模型选择** 没有设置默认模型时，优先按配置顺序选择可用的自定义对话模型。有多个可用的自定义对话模型时，会提示选中了哪一个。
- **终端** Work 栏目切换时标签保持原位，窄屏优先保留关键操作和当前权限。为 `ui.locale` 设置 `zh` 或 `en` 后重开终端，可切换已翻译的主要界面。
- **MCP** 原生 Agent 终端可执行恢复提示中的重连和登录命令。恢复后不会自动重发原工具调用。
- **IDE** 消息没能发出或没能开始处理时，原文放回输入框并写明原因，重连后原因仍在。读取审批失败会自动重试，不再停着没有反应。
- **Work** 支持在终端和网页核对派工卡，确认后在项目目录后台接单。F2 汇总项目工单与团队任务，系统汇报可以收下、返工或重试。
- **派工卡** 在终端按 `?` 可查看当前卡片的全部操作。需要等待前置工单时，按 `Enter` 即可排队。
- **账号管家** 聊天时直接显示管家的回答。没有时间要求的任务可以跳过时间设置。
- **后台任务** 收尾时分开列出排队和运行中的任务。取消排队中的助手无需等待运行名额，取消结果会记入工单。
- **技能与扩展** 当前会话可使用新启用的技能。撤销项目信任后再刷新，会取消该项目技能的激活。扩展监听工具调用时，命令的工作目录、后台运行选项和分段读取参数不再丢失。
- **审批** 工单因审批过期而失败时，会显示“审批过期，未及时处理”。请核对工单后重新派工。
- **检查点** 保存检查点时，如果私有 Git 仓库的 `exclude` 文件是符号链接，Kiana 会停止保存，不改写链接指向的文件。

### 从 v0.1.0 升级

**先退出旧客户端，备份本机 `personal-pm` 档案和会话。** 默认备份 `~/.kiana/agent/` 下的 `http-daemon/` 和 `sessions/`。使用自定义会话目录时请一并备份其中的 `.kiana-work/`。v0.1.0 最多能读取 v5 的项目组合。回退前请退出新版，另存升级后的工作，再恢复升级前的备份。

用 `kiana work portfolio` 查看清单不会改写项目组合。v0.2.0 新建的组合从 v8 开始。旧组合按写入的内容升级，派工活动至少需要 v7，用户原话至少需要 v8，带执行证据的回执至少需要 v11，带审批过期原因的当前或历史回执需要 v12。详见[本机数据兼容说明](https://github.com/shirosoralumie648/kiana/blob/v0.2.0/docs/wiki/13-release-and-compatibility.md#personal-pm-本地数据兼容)。

旧项目在原目录再次执行 `kiana work link <别名>` 可恢复终端目录提示。

- **Rust 兼容性** 移除 `kiana-coding-agent::sdk_widgets` 和旧界面组件的根级再导出。使用这些兼容组件的嵌入方可参阅 [迁移说明](https://github.com/shirosoralumie648/kiana/blob/v0.2.0/docs/wiki/decisions/ADR-022-LEGACY-WIDGETS.md)。独立的 `kiana-tui` 共用控件保留。
- **Rust 调用方** 穷举匹配后台助手的停止原因时，请补上 `SubagentStopReason::ApprovalExpired`。构造内置工具输入和 `ReplaceEdit` 的完整结构体字面量时需补 `extra`，可用 `..Default::default()`。测试代码直接构造 `MockStep::Respond` 时改传 `Box::new(response)`。详见[兼容性说明](https://github.com/shirosoralumie648/kiana/blob/v0.2.0/docs/wiki/13-release-and-compatibility.md)。

## [0.1.0] - 2026-12-19

Kiana 首个公开发行版。可在同一个终端程序里直接处理代码，也可以把跨项目的工作交给个人 PM。

### 开始使用

1. 下载与系统和架构对应的 `kiana-v0.1.0-*` 压缩包，按[安装指南](https://github.com/shirosoralumie648/kiana/blob/v0.1.0/docs/wiki/user/getting-started.md)核验后解压。需要 VS Code 集成时另装 `kiana-vscode-0.1.0.vsix`。
2. 运行 `kiana --version` 核对版本。用 `kiana --list-models` 查看目录，在终端输入 `/model` 选择或配置模型。
3. 在项目目录运行 `kiana --app agent`，或用 `kiana work` 打开个人工作台。输入 `/web` 可以从 Work 打开本机网页。

### 本版重点

- **Agent** 支持多行编辑、路径补全、历史搜索、审阅差异和审批。执行中可按 Enter 补充要求，按 Tab 将独立任务放入队列。
- **Work** 可以拆分交付、建立团队、委派项目 PM、核对成果并跟踪返工。个人工作台与项目工作目录分开管理，项目端仍负责实际执行和权限检查。
- **模型** 可以从服务端发现账号可用的模型。用户可指定接口类型、上下文窗口和推理设置。手动配置、远端声明和实际请求观察值各有来源。
- **开发集成** 包含 `kiana-rpc`、`kiana-host` 和 VS Code 扩展。Rust、Python 和 TypeScript SDK 的源码随此标签提供。

### 升级和限制

- 若用过标为 `1.0.0` 的开发构建，请先退出旧客户端并备份 `personal-pm` 和会话目录，按版本显式安装。旧程序可能无法读取新版团队记录。详见[数据兼容说明](https://github.com/shirosoralumie648/kiana/blob/v0.1.0/docs/wiki/13-release-and-compatibility.md)。
- Linux x86_64 预编译包需要 glibc 2.35 或更新版本。Windows x64 缺少 `VCRUNTIME140.dll` 时，请先按[运行环境说明](https://github.com/shirosoralumie648/kiana/blob/v0.1.0/docs/wiki/user/getting-started.md#运行环境)安装 Visual C++ 运行库。
- 同一项目中的会话可能共用文件。并行修改前请先隔离工作目录。终端草稿和未发出的排队消息不会跨进程保存。
- 本版提供 GitHub 构建证明、SHA256 清单与 SBOM，未做 Apple Developer ID 公证或 Windows Authenticode 签名。原生自更新需要独立的 Ed25519 密钥，本版请通过发布页或安装脚本更新。

## [0.1.0-alpha] - 2026-11-08

本地 Linux x86_64 预览。工作区包版本为 `0.1.0`，该预览的二进制会报告历史兼容版本 `1.4.0`。

### Added

- 提供独立的 `kiana` 和 `kiana-rpc` 二进制及 `SHA256SUMS` 文件。
- 通过 `kiana --serve` 启动本地 Daemon，并提供健康检查与事件读取端点。

### Security

- Daemon 默认绑定回环地址，事件读取需要 Bearer Token。该预览已在 Linux 本机验证二进制校验和与未授权事件请求的拒绝行为。
