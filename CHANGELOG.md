# Kiana 更新日志

本文件记录 Kiana 面向用户的重要变更。日志格式遵循 [Keep a Changelog 1.1.0]，发布版本遵循 [语义化版本 2.0.0]。

[Keep a Changelog 1.1.0]: https://keepachangelog.com/en/1.1.0/
[语义化版本 2.0.0]: https://semver.org/spec/v2.0.0.html
[Unreleased]: docs/wiki/13-release-and-compatibility.md
[0.2.0]: https://github.com/shirosoralumie648/kiana/releases/tag/v0.2.0
[0.1.0]: https://github.com/shirosoralumie648/kiana/releases/tag/v0.1.0

## [Unreleased]

## [0.2.0] - 2027-01-02

本机 Agent 和 Work 无需登录 Kiana 账号。要在多台设备之间接着工作，请使用发行包的默认账号服务，或按[自托管指南](https://github.com/shirosoralumie648/kiana/blob/v0.2.0/docs/wiki/user/cloud.md#从零部署)运行 `kiana cloud deploy`。已有服务可用 `KIANA_API_BASE_URL` 指定地址。

### 账号与多设备

- **设备配对** 在每台电脑上运行 `kiana login --device-code`，通过浏览器授权后，用 `kiana devices list` 查看设备和在线状态。可单独撤销不再使用的设备。
- **多设备管家** 在工作电脑上登记项目并启动 `kiana daemon --executor`，就能从其他设备派工、审批和跟进结果。项目命令仍在获准接单的电脑上执行。
- **跨浏览器接着写** 在管家输入框下选择同一账号的另一台已登录浏览器，核对后再交接。只有主动交接的文字会以明文暂存在账号云数据库。30 分钟后不能领取，到期清理每 15 分钟尝试一次，故障时可能延迟。可在发送前撤销。领取不会自动发送，接收方要重新核对项目、设备和权限。
- **提醒** 在网页上给单条审批设置在线提醒。提醒不延长审批期限。免打扰时段支持地区时区，普通进展邮件可合并。
- **自托管自检** 在解压后的账号服务包目录运行 `node scripts/doctor.mjs`。自定义 Worker 请加上部署时的 `--name` 和名称。自检显示最近 15 分钟的 CPU P99，在达到上限的 80% 和达到上限时分别提示。读不到分析数据时会写明原因。
- **加密备份** 默认关闭。启用后可按项目备份会话。换机前请[导出并妥善保存恢复密钥](https://github.com/shirosoralumie648/kiana/blob/v0.2.0/docs/wiki/user/backup.md)，在新设备上用 `kiana backup restore --dry-run` 预览恢复范围。
- **托管模型与控制台** 管理员配置模型后，可使用 OpenAI Chat Completions、OpenAI Responses、Anthropic Messages 和 Gemini 四种接口。登录网页控制台可查看用量、请求记录，管理设备、通知和备份。

### 安装与日常使用

- **安装包** CLI、RPC 和 Host 共享一个主程序。需要兼容客户端时再单独下载 `kiana-codex`。发行附件另含 VS Code 扩展 `kiana-vscode-0.2.0.vsix`、Kiana IDE 安装包和自托管包 `kiana-cloud-0.2.0.tar.gz`。
- **Agent** 支持在任务运行中用 `Shift+Tab` 切换权限。`/permissions` 可设默认档位，`/permissions report` 查看权限与沙箱。`/model` 可一起选择并保存模型和推理强度。
- **撤销与重开** 终端 Agent 用 `/undo` 或 `/rewind` 回退对话后，可编辑取回的原话。只退代码不会改写输入。重开会话可查看记录完整的工具次数和成功改动的文件数，无须为此调用模型。
- **回答被截断** 在本机 Agent 终端直接发送普通消息时，如果回答只有文字且预算足够，Kiana 最多自动续写一次。续写会产生额外的模型用量。设置 `retry.enabled=false` 或 `retry.maxRetries=0` 可关闭。脚本可从退出码识别截断并保留已有内容。
- **文件与图表** 文件搜索会标明结果不完整的原因。要核对 PDF 图表，可让 Agent 用 `read` 指定 `pages` 并设置 `pdfImage=true`，只查看选中页的原图。
- **共用会话** 第二个终端可选择「继续只看」，跟随另一个窗口的进展。用 `/takeover` 接手后，原窗口转为只读。
- **命令与设置** 输入 `/model ad` 后按 Enter 补全，再按一次打开添加上游的表单。`kiana config set` 会提示当前用不到的设置，用 `kiana doctor` 可查看来源和替代项。
- **IDE 工单** 在受信任的本机项目里，可从 Agent 面板的「进行中」点开 Work 工单，查看对应的卡片。
- **模型选择** 没有设置默认模型时，优先按配置顺序选择可用的自定义对话模型。有多个可用的自定义对话模型时，会提示选中了哪一个。
- **终端** Work 栏目切换时标签保持原位，窄屏优先保留关键操作和当前权限。为 `ui.locale` 设置 `zh` 或 `en` 后重开终端，可切换已翻译的主要界面。
- **MCP** 原生 Agent 终端可执行恢复提示中的重连和登录命令。恢复后不会自动重发原工具调用。读取 MCP 资源时会提示模型把返回内容当作外部资料。
- **IDE** 启动时输入的文字会随上次的对话一起恢复。上次留有草稿时，新输入会接在旧稿后面。手动切换对话仍各自保留草稿。消息没能发出或没能开始处理时，原文放回输入框并写明原因，重连后原因仍在。读取审批失败会自动重试，不再停着没有反应。
- **Work** 按 `F2` 查看分组进展，优先处理「等你」和「待你看」。空格预览任务，按 `R` 回答现场问题或给正在工作的助手追加要求。确认后的追加要求在助手下一步生效。
- **Work 对话首页** 运行 `kiana config set work.conversationHome true` 后重开，可用单栏首页。在全屏对话中等回复结束并清空草稿，按 `Ctrl+]` 可切换到终端原生滚动。
- **个人收下** 派工卡分开显示你的禁止事项和管家建议。若自动检查通过、工具记录可核对，且只剩文字约定需要你判断，可在详情按 `D` 核对后个人收下。项目仍需独立验收，依赖它的后续任务会继续等待。
- **派工卡** 终端和网页分开列出本次派工上限、工单总额度与会话共享限制。在终端按 `?` 可查看当前卡片的全部操作。需要等待前置工单时，按 `Enter` 即可排队。
- **账号管家** 聊天时直接显示管家的回答。没有时间要求的任务可以跳过时间设置。
- **后台任务** 收尾时分开列出排队和运行中的任务。取消排队中的助手无需等待运行名额，取消结果会记入工单。
- **技能与扩展** 当前会话可使用新启用的技能。撤销项目信任后再刷新，会取消该项目技能的激活。扩展监听工具调用时，命令的工作目录、后台运行选项和分段读取参数不再丢失。
- **审批通知** 手机浏览器正在显示审批时，执行设备补上编号也不会让同一条更新重复推送。
- **审批** 工单因审批过期而失败时，会显示“审批过期，未及时处理”。请核对工单后重新派工。
- **检查点** 保存检查点时，如果私有 Git 仓库的 `exclude` 文件是符号链接，Kiana 会停止保存，不改写链接指向的文件。

### 已知限制

启动终端 Work 前显式配置 `permissions.mode=default` 时，对话派工可能提示没有可用的审批界面。先用 `kiana work portfolio` 确认没有重复工单。只读检查可参考[手动派工](https://github.com/shirosoralumie648/kiana/blob/v0.2.0/docs/wiki/user/agent-and-work.md)，先用 `kiana work dispatch` 排队，核对后再到项目目录用 `kiana work take` 接单。

### 从 v0.1.0 升级

**先退出共用档案的所有客户端，备份本机项目组合、项目日志和会话。** 默认备份 `~/.kiana/agent/` 下的 `http-daemon/` 和 `sessions/`。如果改过配置或会话目录，备份实际目录，包含隐藏的 `.kiana-work/`。v0.1.0 最多能读取 v5 的项目组合。回退前请退出新版，另存升级后的工作，再恢复升级前的备份。

**使用定时任务时，还要备份整个 `~/.kiana/agent/cron/` 或 `cron.dir` 指定的目录。** 新版可为未派发的任务写入旧版不认识的退还记录。回退后请对照新旧账本核对已执行的任务，再恢复调度，以免跳过或重复执行。详见[定时任务](https://github.com/shirosoralumie648/kiana/blob/v0.2.0/docs/wiki/user/background-tasks.md#定时任务)。

用 `kiana work portfolio` 查看清单不会改写项目组合。v0.2.0 新建的组合从 v8 开始。旧组合按写入的内容升级，派工活动至少需要 v7，用户原话至少需要 v8，带执行证据的回执至少需要 v11，带审批过期原因的当前或历史回执需要 v12。

**普通派工也可能升到 v13。** 保存用户禁止事项列表或个人收下记录会升级项目组合。即使没有禁止事项，保存空数组也会升级。旧程序不能打开 v13，请保留升级前的备份。详见[本机数据兼容说明](https://github.com/shirosoralumie648/kiana/blob/v0.2.0/docs/wiki/13-release-and-compatibility.md#personal-pm-本地数据兼容)。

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
