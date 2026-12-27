# 维护者入门

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 产品心智模型、源码阅读路线、模块责任和新改动的落点 |
| 负责维护者 | 仓库维护者协调；领域维护者维护所属代码和对应 Wiki 页面 |
| 权威性 | 当前行为以代码、公开 schema、迁移定义和 CI 为准；设计记录不自动等同于已交付功能 |

## Kiana 的两个产品入口

工作区包含 29 个 crate。建议先读下面两条入口，再按[一次请求的执行路径](../04-runtime-flow.md)找到负责状态和持久化的模块。

**Agent** 直接接收用户的编程请求并使用已授权工具执行。**Work** 是由个人 PM 管理的工作入口，负责澄清目标、组织 Work、派发执行、跟踪证据并交付结果。两者有不同的界面、上下文和责任，共用模型、工具、安全策略和会话运行时。

Work 的个人 PM 是普通 Agent 执行基础设施上的受约束角色。它负责组织和监督任务，不因自身职责而获得直接写入权限。子 Agent 或 Worker 依照显式派工和独立权限执行工作。具体生命周期见[产品模式](../02-product-modes.md)和[Work 与 PM 生命周期](../06-work-pm-lifecycle.md)。

VS Code 扩展在集成终端中启动 Kiana。独立 Agent、项目 Work 和 `--classic` 使用 `agent_tui`，个人 PM 首页进入 `app/work_tui` 的团队工作台。两者共用 `terminal_ui`。参阅[终端界面](../09-terminal-ui.md)和[产品验收](../product/acceptance.md)。

### 先核对执行环境

在首次执行命令前运行 `kiana doctor`，在会话里用 `/sandbox status` 确认实际后端。Linux 可选 bubblewrap 或 Landlock，macOS 使用 Seatbelt。Windows 原生环境在需要隔离时会拒绝执行这类命令，可在 WSL2 内安装 Linux 版本。调试 MCP 或项目派工时，给每个工作区单独的项目目录。把整个系统临时目录设为可写根可能覆盖其他用户数据或凭据路径，导致后端拒绝启动。参阅[沙箱指南](../user/sandbox.md)。

## 先建立代码地图

| 领域 | 主要所有者 | 适合从这里开始 |
| --- | --- | --- |
| 命令、启动和产品入口 | `kiana-coding-agent` | `src/main.rs`、`src/app/`、`src/cli/` |
| Agent 循环和模型请求 | `kiana-agent-core`、`kiana-ai` | `agent_loop.rs`、`api/`、`providers/` |
| 会话、Work、PM 和派工 | `kiana-session`、`kiana-session-core` | `agent_session/`、`work_engine/`、`work_pm_v2/` |
| 模型、配置和认证 | `kiana-config`、`kiana-ai` | `models/`、`settings/`、`auth/` |
| 工具、权限和沙箱 | `kiana-tools`、`kiana-policy`、`kiana-sandbox` | 工具注册、授权决策和执行策略 |
| 协议、Host 和 SDK | `kiana-protocol`、`kiana-server`、`kiana-host`、`kiana-sdk`、`sdks/` | schema、dispatch、协议适配和客户端 |
| 终端和 VS Code | `kiana-tui`、`agent_tui/`、`app/work_tui/`、`terminal_ui/`、`desktop/` | 输入、审批、团队导航与扩展命令 |
| 文档门禁和发布 | `scripts/`、`.github/workflows/` | 检查器和实际自动化定义 |

这是领域责任的导航，不是 GitHub 审批名单。当前文件责任和跨领域路由见[工程 Wiki 总目录](../00-README.md)。

## 按任务阅读

| 任务 | 阅读顺序 |
| --- | --- |
| 理解完整运行时 | [系统架构](../03-architecture.md) → [一次请求的运行路径](../04-runtime-flow.md) → [理解指南](code-reading-guide.md) |
| 改 Agent 或模型 | [Agent、模型与工具](../05-agent-model-and-tools.md) → 对应 crate 与 provider 测试 |
| 改 Work、PM 或验收 | [Work 与 PM 生命周期](../06-work-pm-lifecycle.md) → [产品验收](../product/acceptance.md) → Work API 和事件实现 |
| 改授权或协议 | [安全与协议边界](../07-safety-and-protocol.md) → [协议 schema](../../../protocol/manifest.json) → 生产者和消费者 |
| 改持久化或记忆 | [数据、会话与记忆](../08-data-and-memory.md) → 迁移、读写路径与恢复用例 |
| 改终端或 VS Code | [Kiana 终端界面](../09-terminal-ui.md) → `terminal_ui/`、`agent_tui/`、`app/work_tui/` 和 `desktop/` |
| 改扩展或 SDK | [扩展与 SDK](../11-extensions-and-sdk.md) → 目标 SDK 或协议消费者 |
| 改验证或发布 | [验证矩阵](../12-validation.md) → [发布与兼容性](../13-release-and-compatibility.md) → CI 实际定义 |

## 一次改动的责任边界

先读[开发规则](../../../AGENTS.md)，每个克隆运行一次 `python3 scripts/precheck.py --install-hooks`（`scripts/lane.py` 新开或复用的工作树会自动装好）。开始前检查分支、当前目录和 `git status --short --branch`。在已有未提交变化上工作时，只修改本任务范围内的文件。不要重置整个工作树、清除未知产物或格式化无关代码。

为跨领域功能明确以下责任，再开始实现。

1. **入口维护者**确认 CLI、TUI、VS Code、SDK 或协议入口如何触发行为。
2. **状态所有者**确认哪个模块拥有事实状态、校验规则和并发写入权。
3. **执行维护者**确认模型、Worker、工具或外部进程如何运行及取消。
4. **安全维护者**确认权限、信任、审批和沙箱如何沿路径传递。
5. **集成负责人**确认错误、事件、持久化、恢复和用户可观察结果闭合。

同一个业务状态机只应有一个权威所有者。跨层通过清晰类型和窄接口连接，不能用 UI、缓存或遥测补写权威状态。

## 验证与文档更新

根据改动的边界选择验证，并在交付说明中记录命令、结果、平台和仍未验证的部分。mock、单元测试、真实二进制、真实模型服务和跨平台验收证明的范围不同，不能互相替代。详细口径见[验证矩阵](../12-validation.md)。

行为、设置、协议、持久化格式、用户入口或所有权发生变化时，同一改动更新相应 Wiki 页面。保持页面目录、负责模块、事实级别和代码路径同步。历史计划与验收记录不得作为当前功能已交付的证据。
