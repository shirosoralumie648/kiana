# Kiana 工程 Wiki

**从 v0.1.0 开始**　[下载安装](user/getting-started.md) · [直达 Agent](user/interactive-mode.md) · [打开 Work](user/agent-and-work.md) · [选择模型](user/models-and-providers.md) · [本版改动](../../CHANGELOG.md) · [发布核验](13-release-and-compatibility.md#首版发布记录)

如果只想验证本机环境，先运行 `kiana --version` 和 `kiana --list-models`。想看一次请求怎样从输入到交付，读[运行路径](04-runtime-flow.md)和[团队交付](16-work-teams.md)。维护者可直接查看[发布步骤与故障恢复](13-release-and-compatibility.md)和[注释规范](maintainer/comment-standards.md)。

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 仓库开发、运行架构、产品模式、接口、安全、数据、验证和发布的唯一维护型工程知识库 |
| 总维护责任 | 变更所属模块的代码维护者负责技术事实；仓库维护者负责页面结构、交叉链接和过期内容清理 |
| 最后核对 | 2026-12-26 |
| 权威性 | 本 Wiki 说明仓库当前实现和明确的产品约束。源代码、公开协议与持久化迁移定义是事实依据。页面里标为“目标”或“未实现”的内容不能当作已交付功能 |

## 先读这些

1. [开发原则与协作流程](01-development.md) 说明如何划分改动、记录决定、验证和更新页面。
2. [产品模式与边界](02-product-modes.md) 说明 Agent 与 Work 的职责差异、共享能力与当前落差。
3. [系统架构与 crate 所有权](03-architecture.md) 说明模块依赖、数据所有权与改动落点。
4. [进程启动与一次请求](04-runtime-flow.md) 跟踪启动、交互、RPC、工具执行和收尾。
5. [Personal PM 与 Work 产品架构](15-personal-pm-and-work-architecture.md) 说明长期个人 PM、Project PM、Worker 和跨设备产品边界。
6. [Agent 研究与 Work 落地](reference/research-agent-work.md) 记录论文、参考项目和可执行机制的映射。
7. [Personal Agent 如何管理多个项目](product/personal-agent-operating-model.md) 用一个跨项目场景说明用户、管理和执行的职责，以及下一阶段验收。
8. [候选检索与离线目录](reference/agent-survey.md)记录检索范围和复核方法。[论文选读与对照实验](reference/agent-paper-index.md)按九个产品问题检查研究思路。
9. [独立 Agent 能力对照](reference/agent-capability-matrix.md)从 Codex、Claude Code 的用户操作追踪到 Kiana 的代码和本机验证。
10. [团队、任务和项目交付](16-work-teams.md)描述管理层如何拆分任务、执行流程、处理退回并核验项目。直接体验可看[组队和交付](user/work-teams.md)。

## 页面目录与维护责任

| 页面 | 权威范围 | 主要维护模块 |
| --- | --- | --- |
| [开发原则与协作流程](01-development.md) | 仓库工作方式、改动边界、页面更新规则 | 根目录、`.github/`、`scripts/` |
| [产品模式与边界](02-product-modes.md) | Agent、个人 PM、Work 的产品职责及实现状态 | `kiana-coding-agent`、`kiana-session` |
| [Personal PM 与 Work 产品架构](15-personal-pm-and-work-architecture.md) | 账号级 Personal PM、Project PM、Worker、路由、记忆和跨设备边界 | `kiana-session`、continuity、Work Engine、客户端集成 |
| [使用浏览器工作台](user/personal-desk-web.md) | 打开个人对话，查看章程、确认委托、读取答复与检查版本 | Work 用户和客户端维护者 |
| [给谁用，怎样算好用](product/users-and-experience.md) | 两类用户、他们要走的几条路、好用的标准和取舍的原则 | 产品方向由用户定，仓库维护者更新 |
| [Personal Agent 管理多个项目](product/personal-agent-operating-model.md) | 角色、工作台、任务与交接流程 | Personal PM 与 Work Engine 维护者 |
| [个人管家与执行 Agent 的本地模型试验](reference/desk-model-probe.md) | 检查真实工具调用、回执误报、个人话题和项目切换 | Agent、Work 和评估维护者 |
| [独立 Agent 能力对照](reference/agent-capability-matrix.md) | 参考工具的用户行为、Kiana 的实现与差距 | Agent、工具与 CLI 维护者 |
| [论文选读与对照实验](reference/agent-paper-index.md) | 研究主题、来源与可检验的问题 | Agent、Work 和评估维护者 |
| [系统架构与 crate 所有权](03-architecture.md) | 依赖分层、crate 职责和跨层边界 | 根 `Cargo.toml`、各 crate manifest |
| [进程启动与一次请求](04-runtime-flow.md) | CLI 启动、运行时组装、会话和任务生命周期 | `kiana-coding-agent`、`kiana-session`、`kiana-server` |
| [Agent、模型与工具执行](05-agent-model-and-tools.md) | Agent loop、模型目录/provider、工具注册与执行 | `kiana-agent-core`、`kiana-ai`、`kiana-config`、`kiana-session`、`kiana-tools` |
| [Agent Core Rust API](reference/kiana-agent-core-api.md) | `kiana-agent-core` 工作区 API 的接入示例、事件、工具、队列和诊断接口 | `crates/kiana-agent-core/` |
| [Work 与 PM 生命周期](06-work-pm-lifecycle.md) | Work、PM、执行者、工作流、运行、证据、验收与恢复 | `kiana-session`、`kiana-session-core`、`kiana-host` |
| [安全与协议边界](07-safety-and-protocol.md) | 权限、审批、沙箱、信任、RPC 和集成协议 | `kiana-policy`、`kiana-sandbox`、`kiana-protocol`、`kiana-server`、`kiana-host` |
| [数据、会话与记忆](08-data-and-memory.md) | 会话文件、Work 持久化、配置、迁移、项目记忆 | `kiana-session-core`、`kiana-core`、`kiana-config`、`kiana-memory` |
| [Work 团队、任务和项目交付](16-work-teams.md) | 角色、个人工作台调度、产物、项目验收及本机协作 | `kiana-session/src/personal_home/team`、`app/work_tui`、`daemon/desk` |
| [Kiana 终端界面](09-terminal-ui.md) | Agent 会话、个人工作台、终端编辑与审批 | `agent_tui`、`app/work_tui`、`terminal_ui`、`kiana-tui` |
| [工程与运维](10-engineering-operations.md) | 开发环境、配置、集成、遥测、测试、构建和发布 | `scripts/`、`.github/`、`kiana-config`、`kiana-telemetry` |
| [扩展与公开 SDK](11-extensions-and-sdk.md) | 扩展 API、插件运行时、MCP、PTC、SDK 与 LSP | `kiana-ext-api`、`kiana-extensions`、`kiana-mcp`、`kiana-sdk`、`sdks/` |
| [验证矩阵与产品验收](12-validation.md) | 验证命令、证据口径、当前缺口和验收记录 | `crates/*/tests`、`evals/`、`artifacts/gates/` |
| [三方评测现状与可追溯结论](reference/three-way-evaluation.md) | 三方正式评测（900 席）与 Kiana Work 对照（360 席）的设计口径、冻结身份、本机原始结果现状、不可比边界与离线复算方法 | `evals/` |
| [版本、发布与兼容性](13-release-and-compatibility.md) | 版本化文件、发行工件、升级与兼容保证 | `.github/workflows/`、`scripts/`、`Cargo.toml` |
| [术语表](14-glossary.md) | 项目内术语的单一解释 | Wiki 总维护责任 |
| [Agent 研究与 Work 落地](reference/research-agent-work.md) | 论文和参考项目到 Kiana 机制的映射及实施顺序 | Agent Core、Work Engine、记忆和验证维护者 |

## 历史与实现参考

[2026-12-07 开发构建记录](reference/development-build-2026-12-07.md)保留旧工作区编号和原型说明。公开标签见[变更记录](../../CHANGELOG.md)。

| 页面 | 用途 | 当前状态依据 |
| --- | --- | --- |
| [TypeScript 移植规格](reference/spec/README.md) | 解释移植时的行为来源与代码注释引用；不是当前产品契约 | 对应产品页、当前源码和测试 |
| [V1.1 移植期实现记录](reference/implementation/README.md) | 保留旧设计裁决和验证快照；旧状态不得用于当前验收 | 当前主题页、源码和 [验证矩阵](12-validation.md) |
| [架构细节参考](reference/ARCHITECTURE.md) | 跨 crate 的历史实现约定与迁移背景 | [当前架构页](03-architecture.md) 和源码 |
| [架构概览](reference/ARCHITECTURE_OVERVIEW.md) | 线程、进程和主要运行边界的补充导览 | 当前启动与运行路径 |

## 专题索引

| 索引或页面 | 内容 | 维护责任 |
| --- | --- | --- |
| [用户文档索引](user/README.md) | 入门、配置、权限、功能入口、CLI、IDE 和故障排查 | 用户路径变化时，由对应模块维护者核对 |
| [产品契约](product/agent-and-work-contract.md) 与[本地验收](product/acceptance.md) | Agent 与 Work 的职责、差距、验收状态和历史证据边界 | `kiana-coding-agent`、`kiana-session`、`kiana-host`、界面集成 |
| [架构决策记录](decisions/README.md) | 已接受的 ADR、Work 历史决策和 Durable 设计记录 | 决策提出者维护状态，受影响模块维护者核对实现 |
| [维护者索引](maintainer/README.md) | 新成员导览、代码阅读、调试、常见陷阱和注释标准 | 仓库维护者及对应模块维护者 |
| [Cloud 账号服务](../../cloud/README.md)、[使用云端](user/cloud.md)与[控制台](user/cloud-console.md) | 账号、设备绑定、模型网关与云端入口 | `cloud/`、账号与设备维护者 |
| [账号和登录会话](user/account-security.md)与[通知中心和邮件](user/notification-center.md) | 登录状态、数据处理和通知设置 | `cloud/web/`、账号服务 |
| [Cloud 发布与运维](maintainer/cloud-operations.md) | 探针、日志、状态页、预览与恢复 | `cloud/`、发布运维维护者 |
| [Fleet 交接中的代码定位](user/fleet-localization.md) | 源码定位清单和版本复核 | `crates/kiana-session/src/fleet/` |
| [团队交付证据](user/team-evidence.md)、[团队文字步骤的资料写作](user/team-evidence.md#资料写作)与[团队步骤的必需输入](user/team-required-inputs.md) | 合稿证据、资料写作、来源和步骤阻塞条件 | Work 团队维护者 |
| [Work 返工交接](user/work-rework-handoff.md)与[运行历史](user/work-run-history.md) | 失败证据回查与运行结果对照 | Work Engine 维护者 |

## 仓库现状快照

跨设备派工请参阅[账号管家架构](17-account-pm.md)、[设计决定](decisions/ADR-020-ACCOUNT-PM.md)和[双机与手机操作](user/account-pm.md)。

- 根 Cargo workspace 有 30 个 crate。开发入口是 `kiana-coding-agent`，它装配配置、模型运行时、会话、工具、资源和接口。
- 原生终端同时提供 Agent 和 Work 两个标签。两者共用模型和安全基础，各自维护对话与任务数据。
- `kiana` 默认打开当前目录的 Agent 对话。`kiana work` 默认打开私人管家和团队工作台，`/web` 同时打开同一管家的本机网页。项目 Work 和 `kiana work --classic` 复用 Kiana 会话视图。
- [Kiana IDE](user/kiana-ide.md) 提供独立的 Linux 编辑器，内置 Agent、Work、审批和 Git 差异审查。另有 [VS Code 集成终端扩展](user/ide.md)和[本机浏览器工作台](user/personal-desk-web.md)。
- Work 个人首页提供团队、成员、任务、产物、工作流程与项目进展。文字交付由工作台调度，项目委托在登记目录接单、执行和验收。
- 模型元数据包含编译时离线目录、运行时发现/目录缓存以及用户配置。遥测与模型目录是两个独立接口。

Work 命令和协议的历史回归映射保存在[命令映射参考](reference/work-command-matrix.md)，其 UI 状态不表示当前视图已交付。

这些是代码核对结果，不等于所有平台和所有真实模型渠道都已验收。验证证据只在注明平台、提交、程序版本和模拟/真实服务的记录范围内成立。

## Wiki 的事实分级

页面中的陈述使用以下含义。

| 标记 | 含义 |
| --- | --- |
| 已实现 | 由当前源码路径支持；如提及实测，还需有当前构建或可复现记录 |
| 部分实现 | 核心数据或后端存在，用户路径、适配器或生命周期仍不完整 |
| 目标 | 产品约束或验收标准，不表示当前已经交付 |
| 未验证 | 当前资料不足以证明实际运行行为或跨平台结果 |
| 已移除 | 旧入口或旧实现已不在当前产品路径中 |

无标签的页面章节描述当前实现，不可从旧计划推断功能已经完成。

## 更新规则

- 代码行为、配置字段、协议、持久化格式或用户可见入口变化时，同一变更必须更新本 Wiki 对应页面。
- 页面的“维护模块”是责任分配。一次改动触及多个边界时，各模块维护者分别核对自己拥有的部分，集成负责人检查端到端路径。
- 每页引用实际文件或稳定接口，避免只引用会移动的行号。必要时补上可搜索的函数、类型或命令名称。
- 每页记录核对日期。重要的行为性结论应附可复现命令或引用对应源代码与协议定义。
- 设计提案要先写清当前状态、期望状态、迁移步骤、兼容影响和验证条件。批准提案不会自动改变“已实现”状态。
- 不把临时评测日志、逐任务执行单、模型原文、自动生成的目录或第三方项目手册复制成规范页面。
