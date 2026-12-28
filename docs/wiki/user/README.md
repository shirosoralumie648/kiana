# Kiana 用户文档

本页讲什么：整套 Kiana 用户文档的总索引。按“入门 / 配置 / 安全与权限 / 能力 / 运行方式 / 运维”分组列出全部页面，给出 5 分钟阅读路径，并说明主题重叠时应该先看哪一页。

## 选一个入口

| 你打算做什么 | 从哪里开始 |
| --- | --- |
| 不配置模型，先试用两个项目和一份待办 | 在构建过的源码仓库运行[临时工作台](personal-desk-web.md#先用临时档案体验) |
| 直接让 Agent 修改、测试一个项目 | 在项目目录运行 [`kiana --app agent`](agent-and-work.md#直接让-agent-做事) |
| 让个人管家跟进不同项目、安排私事 | 在任意目录运行 [`kiana work`](agent-and-work.md#从个人工作台管理不同项目) |
| 组建团队、并行分工、返工和验收 | [Work 团队](work-teams.md)从 `F7` 创建团队开始，`F4` 看流程，`F2` 跟进任务，`F3` 复用产物 |
| 在 Linux 编辑器里对话、审批、逐块审查改动 | [安装 Kiana IDE](kiana-ide.md)，在项目目录运行 `kiana-ide .` |
| 在浏览器使用同一个本机管家 | 运行 [`kiana work --web`](personal-desk-web.md)。第一次可先查看项目、了解模型配置 |
| 查看已经验收的委托实际回答了什么 | 在原项目运行 [`kiana work result <派工编号>`](agent-and-work.md#查看执行者答复)，或[从网页按需查看](personal-desk-web.md#查看执行者答复) |
| 处理项目端的审批、执行和对账 | 在项目中运行 [`kiana --app work`](agent-and-work.md#让个人-pm-跟进一项目标) |

[VS Code 扩展](ide.md)也可打开这些终端入口。命令行选项以当前二进制的 `kiana --help=full` 和对应子命令的帮助为准。

跨设备使用 Work 前请先阅读[账号与设备](cloud.md)，再[让多台设备共用一个管家](account-pm.md)。换设备继续对话时请参阅[加密备份与跨设备恢复](backup.md)。

Kiana 管理模型与会话。模型回答语言和终端界面语言相互独立，详见[国际化](i18n.md)。

安装好的 Kiana 已经内置整套用户文档（与本套文档同源、随程序版本一起编译进去），断网也能查。问 Agent「怎么添加 MCP 服务器」「怎么改快捷键」「怎么设成只读」这类关于 Kiana 自身用法的问题时，它会先用内置的 `internal_docs` 工具离线查询，再按查到的命令或设置名回答；你也可以直接说「用 internal_docs 查 keybindings」指定主题（如 `mcp`、`keybindings`、`permissions`）。

首次阅读前，可以先确认本机二进制和可用选项：

```bash
# 查看版本号
kiana --version

# 查看完整帮助，包括启动选项和默认内建工具
kiana --help=full

# 运行只读环境自检
kiana doctor
```

## 5 分钟阅读路径

按下面的顺序熟悉安装、交互、权限与配置。

| 顺序 | 页面 | 读完能做什么 |
| --- | --- | --- |
| 1 | [快速开始](getting-started.md) | 准备 Kiana，配置模型，运行 `kiana doctor --bundle` |
| 2 | [交互模式（TUI）](interactive-mode.md) | 了解 Agent 的输入、工具审批和 Work 的任务导航 |
| 3 | [Kiana IDE](kiana-ide.md) 或 [VS Code 扩展与外部 IDE 集成](ide.md) | 安装独立编辑器，或从已有编辑器打开 Agent 和 Work |
| 4 | [CLI 参考](cli.md) | 查清所有 flag、`kiana config` / `doctor` / `connect` / `sync` 子命令、`kiana-host --protocol http` 与退出码 |
| 5 | [权限与审批](permissions.md) | 弄清一次工具调用何时被放行、询问或拒绝，以及工作区信任边界 |

## 全部页面

下面按主题列出 `docs/wiki/user/` 下当前实际存在的全部 `.md` 文件（本索引 `README.md` 除外），顺序是推荐阅读顺序，不按字母排序。

### 入门

| 页面 | 这页讲什么 |
| --- | --- |
| [浏览器工作台](personal-desk-web.md) | 在同一个个人会话对话、查看章程和回执、确认一批本机委托 |
| [Work 团队与交付](work-teams.md) | 原生终端、角色带教、可复用流程、项目交付和本机邀请 |
| [Agent 与 Work](agent-and-work.md) | 两个入口、个人 PM、工作流比较、独立核验、项目记忆及可选的跨设备对话 |
| [快速开始](getting-started.md) | 安装 CLI 和 VS Code 扩展，认证模型，检查运行环境。 |
| [CLI 参考](cli.md) | 查询 `kiana` 与 `kiana-host` 的启动选项、子命令、退出码和标准输入输出约定。 |
| [交互模式（TUI）](interactive-mode.md) | 使用 Kiana 的 Agent 会话和 Work 工作台。 |
| [终端快捷键表](keybindings.md) | 对照 Agent 和 Work 的输入、会话、权限与导航按键。 |
| [Kiana IDE](kiana-ide.md) | 安装 Linux 编辑器，核对审批、Git 差异和会话恢复。 |
| [VS Code 扩展与外部 IDE 集成](ide.md) | 使用集成终端，了解可选的 MCP 集成。 |
| [JetBrains IDE 接入（ACP）](jetbrains.md) | 在 PyCharm、IntelliJ IDEA、WebStorm 里通过 ACP 使用 Kiana。 |
| [网页控制台](cloud-console.md) | 登录账号服务，在浏览器完成设备配对引导或查看托管模型用量。 |
| [会话、分支与恢复](sessions.md) | 会话保存在哪里，如何继续/恢复/分叉会话，`/tree`、`/fork`、`/compact` 和本地导出。 |

### 配置

| 页面 | 这页讲什么 |
| --- | --- |
| [设置（settings）](settings.md) | settings 文件与配置层级、`kiana config` 的结构化编辑方式、交互会话的模型选择，以及顶层/嵌套键参考。 |
| [模型与 provider](models-and-providers.md) | M0 三层动态模型配置（内置目录、`/v1/models` 动态发现 Ollama/LM Studio/vLLM/OpenAI 兼容网关、`models.json` 与 `models.d/*.json` 叠加）、关闭思考（`off`）与 6 档思考级别（`minimal` 至 `max`）、按模型能力收窄档位，以及 `kiana auth`。 |
| [账号与设备](cloud.md) | 登录账号、配对设备及配置自托管账号服务。 |
| [为脚本和编辑器签发 API 密钥](cloud-api-keys.md) | 用控制台创建受限密钥，配置可用模型与请求上限，以及轮换或停用密钥。 |
| [国际化（i18n）](i18n.md) | `ui.locale` 展示层语言与动态区 `output_language` 模型回答语言两套机制，以及内置与自定义语言包的加载和回退。 |

### 安全与权限

| 页面 | 这页讲什么 |
| --- | --- |
| [权限与审批](permissions.md) | 权限模式、工具动作分类、规则语法、审批交互、规则持久化与项目信任；回答“这次调用允不允许”。 |
| [凭据与执行安全](security.md) | 选择本地凭据后端，了解诊断脱敏和执行环境边界。 |
| [账号和登录会话](account-security.md) | 查看、续期或撤销浏览器会话，以及导出账号数据和申请注销。 |
| [沙箱与执行隔离](sandbox.md) | 沙箱策略与后端（bubblewrap / Landlock / seatbelt）、`workspace-write` / `read-only`、网络限制与 fail-closed 行为；回答“允许之后在什么环境里执行”。 |
| [Hooks（钩子）](hooks.md) | 配置生命周期事件的命令、HTTP 或 Prompt 处理器，用 `/hooks` 查看来源和状态。 |

### 能力

| 页面 | 这页讲什么 |
| --- | --- |
| [内置工具](tools.md) | `read`、`bash`、`powershell`、`edit`、`write`、`grep`、`find`、`ls` 的行为与默认激活状态，工具选择和过滤规则，Web 工具，以及工具审批与沙箱的关系。 |
| [MCP 服务器](mcp.md) | 用 `kiana mcp` 管理 MCP 服务器、`mcp.json` 的字段与作用域、stdio 与 Streamable HTTP 两种传输、OAuth 登录，以及 MCP 子进程的沙箱与环境变量规则。 |
| [MCP 写入结果与读回](mcp-write-outcomes.md) | 核对结果未知的写入，配置幂等键、只读回查与恢复提示。 |
| [Skills 与扩展](skills-and-extensions.md) | Markdown 技能、prompt 模板、主题，以及扩展与包的安装、启用、禁用和排查；`kiana install` 如何把包写进 settings。 |
| [IDE、Git 与审查集成](integrations.md) | 在 Agent 会话读取编辑器上下文，核对 Git 差异、工作树和审查结果。 |
| [子代理](subagents.md) | 子代理集群、可编辑 `RoleCharter`、Git Worktree 隔离、运行期热编辑 DAG 工作流与后台任务权限收窄边界。 |
| [Fleet 交接中的代码定位清单](fleet-localization.md) | 从搜索与读取回执生成候选位置，供接手成员核对源码和版本。 |
| [团队文字步骤的必需输入](team-required-inputs.md) | 声明步骤依赖的数据范围、版本和字段，查看阻塞与超时。 |
| [团队文字交付的证据与交接](team-evidence.md) | 追查合稿采用了哪些材料及版本，核对尚未解决的冲突。 |
| [团队文字步骤的资料写作](team-evidence.md#资料写作) | 用 `[team-source]` 先选要点再起草，段落跳回原文并按版本重核。 |
| [关注前置验收](work-ticket-watch.md) | 关注排队工单，在前置验收通过后复核派工。 |
| [Work 返工交接](work-rework-handoff.md) | 查看待处理验收条件、旧测试证据以及需要重查的结果。 |
| [Work 执行历史和并排比较](work-run-history.md) | 按运行回查工具记录、证据原件与终态对照。 |
| [用同一条样例核对 Work 修复前后的行为](work-paired-check.md) | 冻结一个样例，再比较两个独立运行的回执。 |
| [观察 Work 的间歇故障是否复发](work-recurrence.md) | 为已验收的运行导入已有 CI 结果，跟踪原错误是否复现。 |
| [项目指令](project-instructions.md) | `AGENTS.md` / `CLAUDE.md` 的加载顺序、设置、导入与子目录行为，以及 `/init`、`/context` 与 Context X-Ray。 |
| [持久记忆](memory.md) | 作用域、召回与写入审批。用 `memory.enabled` 或 `--memory` 启用，用 `/memory` 或 `kiana memory` 管理已有条目。 |
| [Web 抓取与搜索](web.md) | `web_fetch` 和 `web_search` 的用法、搜索凭据与权限规则。 |

### 运行方式

| 页面 | 这页讲什么 |
| --- | --- |
| [无头模式与三语言 SDK](headless.md) | 在脚本和 CI 使用文本输出、JSON 事件流、RPC 或 ACP，了解权限回调与退出码。 |
| [GitHub Action](github-action.md) | 在 GitHub Actions 里用官方 Action 审查 PR、分析 CI 失败和按点名修问题，以及 `/setup-github` 生成工作流。 |
| [Daemon 事件服务（`--serve`）](daemon.md) | 用 `kiana --serve` 或 `kiana-host --protocol http` 把会话事件暴露成本机回环服务：启动参数、Bearer Token、SSE/WebSocket/REST 端点与控制面安全边界。 |
| [在多台设备上使用同一个管家](account-pm.md) | 登记接单设备，从另一台设备安排项目任务、审批和查看回执。 |
| [用手机接着聊电脑上的 Agent 对话](phone-continue.md) | 在终端用 `/phone` 出一次性二维码，手机浏览器扫码后加密接续当前对话。 |

### 运维

| 页面 | 这页讲什么 |
| --- | --- |
| [遥测、离线与外部服务](telemetry-and-offline.md) | Kiana 会访问哪些外部服务、安装遥测与 `enableAnalytics` 分别控制什么，以及离线模式与 OpenTelemetry 导出。 |
| [加密备份与跨设备恢复](backup.md) | 按项目保存和恢复会话，管理恢复密钥与备份范围。 |
| [Cloud 设备、用量与请求记录](cloud-usage-devices.md) | 核对已登记设备、请求记录、模型用量和费用。 |
| [通知中心和邮件](notification-center.md) | 在控制台管理通知、浏览器推送和邮件设置。 |
| [故障排查](troubleshooting.md) | 按“现象 → 原因 → 处理”整理启动、权限、沙箱、MCP、外部 Host、IDE 与磁盘/日志问题，以及 `kiana doctor --bundle` 诊断包流程。 |

## 能力状态速览

产品能力的当前状态和验收范围集中在[产品验收](../product/acceptance.md)。本页只负责用户操作入口，不重复维护另一份能力状态表。

## 主题重叠与合并指引

有些主题会跨多页出现。为避免重复维护，下表给出“先看哪页、再看哪页”的顺序；各页面仍然保留，不合并删除。

| 你可能在找 | 先看（权威页） | 再看（细节或交叉主题） |
| --- | --- | --- |
| 所有 flag、子命令、退出码 | [CLI 参考](cli.md) | 各专题页只给常用示例，不重复完整清单 |
| 设置键、文件优先级、项目信任 | [设置](settings.md) | [权限](permissions.md)、[Hooks](hooks.md)、[模型与 provider](models-and-providers.md) 只讲本主题键的语义 |
| 权限规则与沙箱边界 | [权限与审批](permissions.md) | [沙箱与执行隔离](sandbox.md)；两者独立，推荐同时开启 |
| 内置工具行为与工具审批 | [内置工具](tools.md) | [权限与审批](permissions.md) 负责动作分类与规则；[MCP](mcp.md) 负责 `mcp` 类工具 |
| 终端与会话 | [交互模式](interactive-mode.md) | [会话、分支与恢复](sessions.md)介绍会话的存储与恢复 |
| VS Code 和外部编辑器 | [IDE 集成](ide.md) | [MCP 服务器](mcp.md)提供通用 MCP 配置 |
| 非交互运行、事件协议与 SDK | [无头模式](headless.md) | [Daemon 事件服务](daemon.md) 讲 `--serve` 的端点和通道；SDK 细则见各语言 README |
| 在 GitHub Actions 里跑 Kiana | [GitHub Action](github-action.md) | [无头模式](headless.md) 讲 `kiana -p` 的 JSON 输出、预算参数和退出码 |
| `/export` 的导出内容与会话行为 | [会话、分支与恢复](sessions.md) | [遥测、离线与外部服务](telemetry-and-offline.md) 讲离线模式与外部服务端点 |
| 上下文压缩 | [会话、分支与恢复](sessions.md) | [Hooks](hooks.md) 介绍压缩钩子 |
| 遥测、离线与外部服务 | [遥测、离线与外部服务](telemetry-and-offline.md) | [设置](settings.md) 提供相关键的索引，[CLI 参考](cli.md) 提供 `--offline` 等 flag |
| 出问题时的症状排查与诊断包 | [故障排查](troubleshooting.md) | [快速开始](getting-started.md) 与 [CLI 参考](cli.md#诊断) 讲 `kiana doctor --bundle` |

## 限制与排查

- **文档与程序不一致**：命令行 flag、settings key、环境变量和斜杠命令均以当前代码与 `kiana --help` 为准。
- **沙箱平台差异**：Linux 使用 bubblewrap / Landlock，macOS 支持 seatbelt 后端验证路径，Windows 无原生 OS 沙箱后端时按 fail-closed 报告 `Unsupported`；详情见 [沙箱与执行隔离](sandbox.md)。
- **离线与品牌隔离**：未配置 `KIANA_API_BASE_URL` 时不会访问任何外部托管域名；本地模型（如 Ollama / LM Studio / vLLM）可完全离线运行。

## 相关页面

- [快速开始](getting-started.md)
- [交互模式（TUI）](interactive-mode.md)
- [Kiana IDE](kiana-ide.md)
- [VS Code 扩展与外部 IDE 集成](ide.md)
- [CLI 参考](cli.md)
- [模型与 provider](models-and-providers.md)
- [故障排查](troubleshooting.md)
