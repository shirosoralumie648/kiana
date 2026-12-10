# Kiana 用户文档

本页讲什么：整套 Kiana 用户文档的总索引。按“入门 / 配置 / 安全与权限 / 能力 / 运行方式 / 运维”分组列出全部页面，给出 5 分钟阅读路径，并说明主题重叠时应该先看哪一页。

> **当前状态：Kiana v1.0**。覆盖终端 CLI/TUI 透明驾驶舱（Glass-Box Cockpit）、由 `kiana-host --protocol http` 驱动的本地 Agent-native Desktop IDE、M0 动态模型与思考档位、Agent 集群与实时工作流、`kiana doctor --bundle` 脱敏诊断导出，以及 Rust / TypeScript / Python 三语言官方 SDK。命令行细节与选项以当前二进制的 `kiana --help` 为准。
>
> **国际化与回答语言**：界面语言通过 `ui.locale`（English / 简体中文）在 `/settings` 或 Desktop 设置中即时切换；模型回答语言由动态区 `output_language`（默认 `auto`，跟随用户输入语言并透传至 Work PM 与 Fleet 子代理）控制，不破坏系统提示词前缀缓存。完整说明见 [国际化（i18n）](i18n.md)。

首次阅读前，可以先确认本机二进制和可用选项：

```bash
# 查看版本号
kiana --version

# 查看全部 flag、子命令与内建工具说明
kiana --help

# 运行只读环境自检
kiana doctor
```

## 5 分钟阅读路径

按下面顺序读五页，先跑起来，再熟悉 Desktop / TUI 驾驶舱与安全边界，最后固化自己的配置：

| 顺序 | 页面 | 读完能做什么 |
| --- | --- | --- |
| 1 | [快速开始](getting-started.md) | 启动 Desktop IDE 或 TUI 首次向导，配置模型/本机 Ollama，运行 `kiana doctor --bundle` |
| 2 | [交互模式（TUI）](interactive-mode.md) | 掌握 Glass-Box Cockpit 快捷键（`Alt+B`、`Alt+W`、`Alt+K`、`Alt+O`、`Alt+S`）与 `/model` |
| 3 | [Desktop IDE 与外部 IDE 集成](ide.md) | 使用本地 Agent-native Desktop IDE（Monaco + `kiana-lsp`、`@pierre/diffs`、`ghostty-web`）或接入外部编辑器 |
| 4 | [CLI 参考](cli.md) | 查清所有 flag、`kiana config` / `doctor` / `connect` / `sync` 子命令、`kiana-host --protocol http` 与退出码 |
| 5 | [权限与审批](permissions.md) | 弄清一次工具调用何时被放行、询问或拒绝，以及工作区信任边界 |

## 全部页面

下面按主题列出 `docs/guide/` 下当前实际存在的全部 `.md` 文件（本索引 `README.md` 除外），顺序是推荐阅读顺序，不按字母排序。

### 入门

| 页面 | 这页讲什么 |
| --- | --- |
| [快速开始](getting-started.md) | 安装 `kiana` / `kiana-rpc` / `kiana-host` 与 Desktop IDE，完成冷启动信任与本机 Ollama 检测、TUI 统一首次向导、一次性 `-p` 运行以及 `kiana doctor --bundle` 诊断导出。 |
| [CLI 参考](cli.md) | `kiana` 命令行与 `kiana-host` 的完整参考：全部 flag、`config` / `doctor` / `connect` / `sync` / `auth` / `mcp` / `memory` / `sessions` / `packages` 子命令、`--ephemeral`、退出码与 stdin/stdout 约定。 |
| [交互模式（TUI）](interactive-mode.md) | TUI 透明驾驶舱：默认 `regular` 主屏模式、全屏叠加层、`Alt+B` Inspector Drawer、`Alt+W` 聚焦抽屉、`Alt+K` Command Palette、`Alt+O` ExecCell 展开、`Alt+S` 纠偏、`/model` 发现与预检、`/hotkeys` 与 `output_language`。 |
| [Desktop IDE 与外部 IDE 集成](ide.md) | Kiana Desktop Agent-native IDE（`kiana-host --protocol http`、Monaco + `kiana-lsp`、Glass-Box Cockpit 四层、`@pierre/diffs` 逐块接受/撤销、`ghostty-web` 终端、Workspace Trust），以及外部 IDE 的 `~/.kiana/ide/*.lock` MCP 集成。 |
| [会话、分支与恢复](sessions.md) | 会话保存在哪里，如何继续/恢复/分叉会话，`/tree`、`/fork`、`/clone`、`/compact`、导入导出与分享。 |

### 配置

| 页面 | 这页讲什么 |
| --- | --- |
| [设置（settings）](settings.md) | settings 文件放在哪里、多层配置如何叠加、`kiana config` 与 `/settings` 面板能改什么，以及顶层/嵌套设置键与运行期读取键的参考。 |
| [模型与 provider](models-and-providers.md) | M0 三层动态模型配置（内置目录、`/v1/models` 动态发现 Ollama/LM Studio/vLLM/OpenAI 兼容网关、`models.json` 与 `models.d/*.json` 叠加）、七档思考级别（`off` 至 `max`）与保守收窄、以及 `kiana auth`。 |
| [国际化（i18n）](i18n.md) | `ui.locale` 展示层语言与动态区 `output_language` 模型回答语言两套机制，以及内置与自定义语言包的加载和回退。 |

### 安全与权限

| 页面 | 这页讲什么 |
| --- | --- |
| [权限与审批](permissions.md) | 权限模式、工具动作分类、规则语法、审批交互、规则持久化与项目信任；回答“这次调用允不允许”。 |
| [沙箱与执行隔离](sandbox.md) | 沙箱策略与后端（bubblewrap / Landlock / seatbelt）、`workspace-write` / `read-only`、网络限制与 fail-closed 行为；回答“允许之后在什么环境里执行”。 |
| [Hooks（钩子）](hooks.md) | 如何用 settings 的 `hooks` 配置 15 类生命周期事件的命令、HTTP 或 Prompt handler，并在 TUI 的 `/hooks` 查看执行情况。 |
| [凭据与执行安全](security.md) | 配置凭据存储、HTTP TLS 和执行保护，了解各平台的安全边界。 |

### 能力

| 页面 | 这页讲什么 |
| --- | --- |
| [内置工具](tools.md) | `read`、`bash`、`powershell`、`edit`、`write`、`grep`、`find`、`ls` 的行为与默认激活状态，工具选择和过滤规则，Web 工具，以及工具审批与沙箱的关系。 |
| [MCP 服务器](mcp.md) | 用 `kiana mcp` 管理 MCP 服务器、`mcp.json` 的字段与作用域、stdio 与 Streamable HTTP 两种传输、OAuth 登录，以及 MCP 子进程的沙箱与环境变量规则。 |
| [Skills 与扩展](skills-and-extensions.md) | Markdown 技能、prompt 模板、主题，以及扩展与包的安装、启用、禁用和排查；`kiana install` 如何把包写进 settings。 |
| [子代理](subagents.md) | 子代理集群、可编辑 `RoleCharter`、Git Worktree 隔离、运行期热编辑 DAG 工作流与后台任务权限收窄边界。 |
| [IDE、Git 与审查集成](integrations.md) | 配置外部 IDE、Git 状态和审查，使用相关命令处理差异与诊断。 |
| [项目指令](project-instructions.md) | `AGENTS.md` / `CLAUDE.md` 的加载顺序、设置、导入与子目录行为，以及 `/init`、`/context` 与 Context X-Ray。 |
| [持久记忆](memory.md) | 作用域、召回与写入审批。用 `memory.enabled` 或 `--memory` 启用，用 `/memory` 或 `kiana memory` 管理已有条目。 |
| [Web 抓取与搜索](web.md) | `web_fetch` 和 `web_search` 的用法、搜索凭据与权限规则。 |

### 运行方式

| 页面 | 这页讲什么 |
| --- | --- |
| [无头模式（`-p`、`--mode json`、RPC）](headless.md) | 在脚本、CI 和官方三语言 SDK（Rust / TypeScript / Python）中非交互运行：`-p` 文本输出、`stream-json` JSONL 协议、`--mode rpc`、结构化输出、权限回调与标准化 CI 退出码。 |
| [Daemon 事件服务（`--serve`）](daemon.md) | 用 `kiana --serve` 或 `kiana-host --protocol http` 把会话事件暴露成本机回环服务：启动参数、Bearer Token、SSE/WebSocket/REST 端点与控制面安全边界。 |

### 运维

| 页面 | 这页讲什么 |
| --- | --- |
| [遥测、离线与外部服务](telemetry-and-offline.md) | Kiana 会访问哪些外部服务、安装遥测与 `enableAnalytics` 分别控制什么、`/share` 查看器链接如何生成，以及离线模式与 OpenTelemetry 导出。 |
| [故障排查](troubleshooting.md) | 按“现象 → 原因 → 处理”整理启动、权限、沙箱、MCP、Desktop Host、IDE 与磁盘/日志问题，以及 `kiana doctor --bundle` 诊断包流程。 |

### 内部资料

| 页面 | 这页讲什么 |
| --- | --- |
| [_inventory.md](_inventory.md) | 文档事实底座：写作口径与能力清单的内部参考，不作为终端用户教程阅读。 |

## 能力状态速览

Kiana v1.0 核心能力的当前交付状态如下：

| 能力 | 当前状态 | 详情 |
| --- | --- | --- |
| CLI、TUI 透明驾驶舱、无头模式、RPC | v1.0 已交付（默认 `regular` 主屏 + 全屏抽屉/面板） | [CLI 参考](cli.md)、[交互模式](interactive-mode.md)、[无头模式](headless.md) |
| Desktop Agent-native IDE（`kiana-host --protocol http`） | v1.0 已交付（Monaco + `kiana-lsp`、`@pierre/diffs`、`ghostty-web`、Trust Folder） | [IDE 与 Desktop](ide.md) |
| 动态模型与思考档位（M0） | v1.0 已交付（3 层配置、`/v1/models` 发现、`models.d/*.json`、七档及按模型能力收窄） | [模型与 provider](models-and-providers.md) |
| Agent 集群、DAG 工作流与 7 层提示词（AF） | v1.0 已交付（`RoleCharter`、Worktree 隔离、Context X-Ray、4 类 Cache Miss 归因） | [子代理](subagents.md)、[交互模式](interactive-mode.md) |
| 诊断与脱敏导出（`kiana doctor --bundle`） | v1.0 已交付（CLI 与 Desktop 均支持预览与脱敏 ZIP 导出） | [CLI 参考](cli.md#诊断)、[快速开始](getting-started.md) |
| 官方无头 SDK（Rust / TypeScript / Python） | v1.0 已交付（`kiana-sdk`、`@kiana/sdk`、`kiana-sdk` Python） | [无头模式](headless.md)、[仓库 README](../../README.md) |
| 权限与 OS 沙箱 | 已实现，两层相互独立、默认 `workspace` + `workspace-write` | [权限与审批](permissions.md)、[沙箱](sandbox.md) |
| MCP、Hooks、Skills / 扩展 / 主题 | 已实现 | [MCP](mcp.md)、[Hooks](hooks.md)、[Skills 与扩展](skills-and-extensions.md) |
| 持久记忆 | 默认关闭；用 `memory.enabled` 或 `--memory` 启用 | [持久记忆](memory.md) |
| 国际化与回答语言 | 界面支持 `en` / `zh-CN`；模型回答语言通过 `output_language` 全角色透传 | [国际化（i18n）](i18n.md) |

## 主题重叠与合并指引

有些主题会跨多页出现。为避免重复维护，下表给出“先看哪页、再看哪页”的顺序；各页面仍然保留，不合并删除。

| 你可能在找 | 先看（权威页） | 再看（细节或交叉主题） |
| --- | --- | --- |
| 所有 flag、子命令、退出码 | [CLI 参考](cli.md) | 各专题页只给常用示例，不重复完整清单 |
| 设置键、文件优先级、项目信任 | [设置](settings.md) | [权限](permissions.md)、[Hooks](hooks.md)、[模型与 provider](models-and-providers.md) 只讲本主题键的语义 |
| 权限规则与沙箱边界 | [权限与审批](permissions.md) | [沙箱与执行隔离](sandbox.md)；两者独立，推荐同时开启 |
| 内置工具行为与工具审批 | [内置工具](tools.md) | [权限与审批](permissions.md) 负责动作分类与规则；[MCP](mcp.md) 负责 `mcp` 类工具 |
| 斜杠命令、TUI 驾驶舱与会话语义 | [交互模式](interactive-mode.md) | [会话、分支与恢复](sessions.md) 讲 `/tree`、`/fork`、`/compact` 等命令背后的会话行为 |
| Desktop IDE 与外部编辑器接入 | [IDE 与 Desktop](ide.md) | [CLI 参考](cli.md) 讲 `kiana-host --protocol http` 参数；[MCP 服务器](mcp.md) 讲通用 MCP 配置 |
| 非交互运行、事件协议与 SDK | [无头模式](headless.md) | [Daemon 事件服务](daemon.md) 讲 `--serve` 的端点和通道；SDK 细则见各语言 README |
| `/share` 的导出内容与会话行为 | [会话、分支与恢复](sessions.md) | [遥测、离线与外部服务](telemetry-and-offline.md) 讲查看器 URL 与外部服务端点 |
| 上下文压缩（compaction）与 Context X-Ray | [会话、分支与恢复](sessions.md) | [交互模式](interactive-mode.md) 讲抽屉与 X-Ray 透视；[Hooks](hooks.md) 讲压缩钩子 |
| 遥测、离线与外部服务 | [遥测、离线与外部服务](telemetry-and-offline.md) | [设置](settings.md) 提供相关键的索引，[CLI 参考](cli.md) 提供 `--offline` 等 flag |
| 出问题时的症状排查与诊断包 | [故障排查](troubleshooting.md) | [快速开始](getting-started.md) 与 [CLI 参考](cli.md#诊断) 讲 `kiana doctor --bundle` |

## 限制与排查

- **文档与程序不一致**：命令行 flag、settings key、环境变量和斜杠命令均以当前代码与 `kiana --help` 为准。
- **沙箱平台差异**：Linux 使用 bubblewrap / Landlock，macOS 支持 seatbelt 后端验证路径，Windows 无原生 OS 沙箱后端时按 fail-closed 报告 `Unsupported`；详情见 [沙箱与执行隔离](sandbox.md)。
- **离线与品牌隔离**：未配置 `KIANA_API_BASE_URL` 时不会访问任何外部托管域名；本地模型（如 Ollama / LM Studio / vLLM）可完全离线运行。

## 相关页面

- [快速开始](getting-started.md)
- [交互模式（TUI）](interactive-mode.md)
- [Desktop IDE 与外部 IDE 集成](ide.md)
- [CLI 参考](cli.md)
- [模型与 provider](models-and-providers.md)
- [故障排查](troubleshooting.md)
