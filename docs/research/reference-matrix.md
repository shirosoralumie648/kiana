# 参考资料矩阵（Reference Matrix）

> 生成日期：2026-11-10。
> 范围：`reference_project/`（67 个浅克隆仓库）与 `reference_paper/`（15 篇论文的 arXiv 源码包与 PDF）。
> 用途：为 Kiana 的架构问题研究提供**证据索引**，不是架构决策本身。任何架构变更仍需按问题立项，经过独立研究、Critical Review 与 ADR。

2026-11-24 按更新后的仓库版本核对了 Codex 及其他项目的终端交互、动效和源码入口。见[参考项目的终端界面与动效](tui-reference-survey.md)。

## 目录

- [0. 方法与图例](#sec-0)
- [1. 汇总](#sec-1)
- [2. Kiana 模块映射基准](#sec-2)
- [3. 参考资料总表](#sec-3)
- [4. 仓库条目](#sec-4)
  - [Agent Framework（架构/组合/编排）](#repo-cat-1)
  - [分布式系统与持久执行](#repo-cat-2)
  - [长期记忆与知识组织](#repo-cat-3)
  - [动态上下文与多分支对话](#repo-cat-4)
  - [规划、反思、学习与自主决策](#repo-cat-5)
  - [Agent 间通信与前端交互协议](#repo-cat-6)
  - [工具环境与计算机控制](#repo-cat-7)
  - [安全、授权与可观测性](#repo-cat-8)
  - [评测、Benchmark 与实验框架](#repo-cat-9)
  - [编码 Agent 与自主代理参照实现](#repo-cat-10)
- [5. 论文条目](#sec-5)
  - [Agent Framework（架构/组合/编排）](#paper-cat-1)
  - [动态上下文与多分支对话](#paper-cat-4)
  - [规划、反思、学习与自主决策](#paper-cat-5)
  - [评测、Benchmark 与实验框架](#paper-cat-9)
- [6. 证据与版本风险](#sec-6)
- [7. Kiana v1 问题 → 候选参考（索引筛选，不是架构决策）](#sec-7)
- [8. 后续使用方式](#sec-8)

<a id="sec-0"></a>
## 0. 方法与图例

本矩阵由逐项源码/论文研究生成：每个仓库与论文由独立 Agent 追踪实现或阅读原文，随后由独立 Critical Reviewer 抽查证据、映射与结论，再按审查意见修复，最后做机械完整性审计。

证据等级：

- **source**：参考项目的源码或论文原文直接支持。
- **test**：参考项目测试直接支持。
- **docs**：参考项目文档/README 声明，尚未由源码验证。
- **inference**：研究者的推断，需后续实验或源码确认。

`test` 级证据只表示测试文件存在并断言了该行为；本轮禁止运行参考仓库的测试/构建脚本，除条目明确说明外均未实际执行。

重要限制：

- 多数参考仓库为 `git clone --depth 1` 浅克隆，只有单个快照 commit，不能据此判断完整历史、分支状态或上游最新版本。例外：`letta` 为完整克隆，条目证据取自 `archive` 分支 commit 56ba9c2555（退役 V1，不代表当前 Letta）；`ClaudeCode` 为单提交但非浅克隆。快照日期见每个条目的 commit 行。
- 研究期间禁止访问网络，未核对 GitHub 上游是否已修复条目中记录的问题。
- 论文结论以本地 PDF/arXiv 源码包为准；版本见条目。论文中的 benchmark 结果只在其实验设置下成立，矩阵不将其外推为通用产品收益。
- 参考项目代码不得直接复制进 Kiana：许可证限制见 §6.1，尤其 `ClaudeCode` 为无许可证的非官方还原源码。
- **分类说明**：类别沿用 `reference_project/INDEX.md` 的十批划分；INDEX 表格未列出的既有 Coding Agent 仓库单列为“编码 Agent 与自主代理参照实现”。分类是索引组织方式，不是参考项目自述，也不代表 Kiana 的模块边界。
- **索引约定**：§7 中的 `core_mechanisms[N]` / `[N][M]` 指条目“核心机制”列表的 0 起索引；条目增删机制后需同步核对。

- **Kiana 侧证据时效**：研究期间同一工作树上有另一个 v1 实施会话在修改 `crates/...`（生成时 37 个已修改、26 个未跟踪文件，涉及 8 个 crate）。本矩阵中的 `crates/...:line` 是研究时点快照，可能与冻结 HEAD 或当前工作树不一致；在具体工作包引用前必须重新核对。参考侧（`reference_project/`、`reference_paper/`）未被修改。

<a id="sec-1"></a>
## 1. 汇总

| 类别 | 仓库 | 论文 | high 相关 |
|---|---:|---:|---:|
| Agent Framework（架构/组合/编排） | 9 | 1 | 1 |
| 分布式系统与持久执行 | 8 | 0 | 0 |
| 长期记忆与知识组织 | 8 | 0 | 0 |
| 动态上下文与多分支对话 | 1 | 6 | 3 |
| 规划、反思、学习与自主决策 | 2 | 6 | 0 |
| Agent 间通信与前端交互协议 | 5 | 0 | 0 |
| 工具环境与计算机控制 | 6 | 0 | 0 |
| 安全、授权与可观测性 | 6 | 0 | 0 |
| 评测、Benchmark 与实验框架 | 6 | 2 | 0 |
| 编码 Agent 与自主代理参照实现 | 16 | 0 | 6 |
| **合计** | **67/67** | **15/15** | **10** |

相关性分布：high 10，medium 51，low 21。

高相关条目（10 项，按类别排序）：

- `arXiv-2511.03690v2`（论文）：The OpenHands Software Agent SDK: A Composable and Extensible Foundation for Production Agents
- `arXiv-2510.04618`（论文）：Agentic Context Engineering: Evolving Contexts for Self-Improving Language Models
- `arXiv-2605.30785v1`（论文）：Learning Agent-Compatible Context Management for Long-Horizon Tasks
- `arXiv-2607.23809`（论文）：ACM: Agentic Context Management for Long Horizon Tasks
- `ClaudeCode`（仓库）：从 npm source map 还原的 Claude Code TypeScript 源码树，非官方，仅供行为与文档研究。
- `codex`（仓库）：OpenAI 的本地编码 Agent（Codex CLI），主体是 Rust 的 codex-rs，含会话日志、审批/沙箱执行与执行策略引擎。
- `kilocode`（仓库）：多端编码 Agent（VS Code/JetBrains/CLI）；CLI 核是 opencode 分支，v2 用 Effect+SQLite 重写会话运行时
- `oh-my-pi`（仓库）：pi-mono 分叉的编码 Agent：Rust 核心 + TS/Bun CLI，含 LSP/DAP、子代理、哈希锚点编辑。
- `opencode`（仓库）：终端编码 Agent（opencode v2）：Effect + SQLite 事件溯源会话核心，含持久化输入队列、执行 claim 与崩溃恢复。
- `qwen-code`（仓库）：由 Gemini CLI 分叉演进的 TypeScript 多端编码 Agent，含 TUI、daemon、IDE 与 IM 集成。

<a id="sec-2"></a>
## 2. Kiana 模块映射基准

下表统计参考项声明的 `related_kiana_modules`。它只表示“可能有关”，不表示 Kiana 一定需要引入对应机制；是否引入必须在具体问题下论证。

| Kiana crate | 被引用次数 | 参考项 |
|---|---:|---|
| `kiana-agent-core` | 50 | AutoGPT、ClaudeCode、Guardrails、OSWorld、OpenHands、OpenManus、SWE-agent、actix、ag2、ag2-classic、agent-framework、agent-zero 共 50 项 |
| `kiana-session-core` | 46 | ClaudeCode、CopilotKit、OpenHands、OpenManus、SWE-agent、acon、adk-python、ag-ui、agent-framework、browser-use、cline、codex 共 46 项 |
| `kiana-session` | 44 | A2A、AutoGPT、CopilotKit、Guardrails、LLMLingua、acon、adk-python、ag-ui、ag2、ag2-classic、agent-zero、agentscope 共 44 项 |
| `kiana-compaction` | 32 | ClaudeCode、LLMLingua、OpenManus、SWE-agent、acon、adk-python、ag2、agent-zero、agentscope、aider、browser-use、cline 共 32 项 |
| `kiana-durable` | 29 | A2A、AutoGPT、OSWorld、actix、adk-python、ag2、agent-framework、appworld、controller-rs、dactor、dbos-transact-py、deer-flow 共 29 项 |
| `kiana-tools` | 18 | AutoGPT、BrowserGym、ClaudeCode、Guardrails、SWE-agent、ag2-classic、agent-zero、aider、codex、gvisor、hermes-agent、oh-my-pi 共 18 项 |
| `kiana-permissions` | 16 | CopilotKit、Guardrails、ag-ui、ag2-classic、agent-framework、agentdojo、agentscope、codex、gemini-cli、goose、langfuse、opa 共 16 项 |
| `kiana-memory` | 14 | cognee、gpt-researcher、graphiti、hindsight、langmem、letta、mem0、supermemory、arXiv-2303.11366（论文）、arXiv-2304.03442（论文）、arXiv-2305.16291（论文）、arXiv-2310.08560（论文） 共 14 项 |
| `kiana-evals` | 12 | BrowserGym、OSWorld、SWE-bench、acon、agentdojo、appworld、inspect_ai、tau2-bench、arXiv-2303.11366（论文）、arXiv-2310.04406（论文）、arXiv-2406.12045（论文）、arXiv-2506.07982（论文） |
| `kiana-ai` | 9 | Guardrails、LLMLingua、actix、agentdojo、controller-rs、dspy、arXiv-2406.12045（论文）、arXiv-2407.01476（论文）、arXiv-2511.03690v2（论文） |
| `kiana-mcp` | 9 | A2A、OpenManus、appworld、mcp-agent、nats.rs、rust-sdk、stagehand、supermemory、arXiv-2511.03690v2（论文） |
| `kiana-rpc-print` | 7 | A2A、A2UI、CopilotKit、OpenHands、ag-ui、stagehand、arXiv-2406.12045（论文） |
| `kiana-resources` | 6 | deer-flow、dspy、gemini-cli、supermemory、arXiv-2305.16291（论文）、arXiv-2510.04618（论文） |
| `kiana-env-client` | 5 | OSWorld、OpenHands、nats.rs、open-swe、arXiv-2511.03690v2（论文） |
| `kiana-sandbox` | 5 | SWE-bench、codex、firecracker、gvisor、arXiv-2511.03690v2（论文） |
| `kiana-builtin-extensions` | 4 | gpt-researcher、mcp-agent、rust-sdk、arXiv-2511.03690v2（论文） |
| `kiana-core` | 4 | actix、dbos-transact-py、arXiv-2511.03690v2（论文）、arXiv-2607.23809（论文） |
| `kiana-ext-api` | 4 | A2UI、pydantic-ai、arXiv-2508.04664（论文）、arXiv-2511.03690v2（论文） |
| `kiana-extensions` | 4 | harness-sdk、opa、rust-sdk、stagehand |
| `kiana-codemode` | 3 | BrowserGym、appworld、arXiv-2305.16291（论文） |
| `kiana-hooks` | 3 | Guardrails、browser-use、opa |
| `kiana-chord` | 2 | A2UI、openfga |
| `kiana-coding-agent` | 2 | nats.rs、open-swe |
| `kiana-telemetry` | 2 | opa、opentelemetry-rust |
| `kiana-config` | 1 | arXiv-2605.30785v1（论文） |
| `kiana-tui` | 1 | A2UI |

未被任何参考项映射的 crate：`kiana-env`、`kiana-export`、`kiana-interactive`、`kiana-json`、`kiana-theme`、`kiana-ui-kit`。这不表示它们不需要改进，而是本地参考库对它们的直接证据较少；相关工作应另找参考或以 TS 参照实现为准。

<a id="sec-3"></a>
## 3. 参考资料总表

| 名称 | 类型 | 类别 | 相关性 | 关联模块 | 许可证 / 版本 |
|---|---|---|---|---|---|
| arXiv-2511.03690v2 | 论文 | Agent Framework（架构/组合/编排） | **high** | kiana-agent-core、kiana-session、kiana-session-core、kiana-ext-api | arXiv:2511.03690 v2 |
| adk-python | 仓库 | Agent Framework（架构/组合/编排） | medium | kiana-compaction、kiana-session-core、kiana-session、kiana-durable | Apache-2.0 |
| ag2 | 仓库 | Agent Framework（架构/组合/编排） | medium | kiana-agent-core、kiana-compaction、kiana-session、kiana-durable | Apache-2.0 |
| ag2-classic | 仓库 | Agent Framework（架构/组合/编排） | low | kiana-agent-core、kiana-tools、kiana-permissions、kiana-session | Apache-2.0 |
| agent-framework | 仓库 | Agent Framework（架构/组合/编排） | medium | kiana-agent-core、kiana-session-core、kiana-durable、kiana-permissions | MIT |
| agentscope | 仓库 | Agent Framework（架构/组合/编排） | medium | kiana-agent-core、kiana-compaction、kiana-permissions、kiana-session | Apache-2.0 |
| harness-sdk | 仓库 | Agent Framework（架构/组合/编排） | medium | kiana-agent-core、kiana-compaction、kiana-session-core、kiana-session | Apache-2.0 |
| mastra | 仓库 | Agent Framework（架构/组合/编排） | medium | kiana-session-core、kiana-agent-core、kiana-compaction、kiana-durable | Apache-2.0 + 专有（ee/ 目录另许可） |
| mcp-agent | 仓库 | Agent Framework（架构/组合/编排） | low | kiana-mcp、kiana-builtin-extensions、kiana-agent-core、kiana-durable | Apache-2.0 |
| pydantic-ai | 仓库 | Agent Framework（架构/组合/编排） | low | kiana-agent-core、kiana-compaction、kiana-durable、kiana-ext-api | MIT |
| actix | 仓库 | 分布式系统与持久执行 | low | kiana-agent-core、kiana-core、kiana-durable、kiana-ai | Apache-2.0 OR MIT |
| controller-rs | 仓库 | 分布式系统与持久执行 | medium | kiana-session-core、kiana-durable、kiana-session、kiana-ai | Apache-2.0 |
| dactor | 仓库 | 分布式系统与持久执行 | low | kiana-durable、kiana-session-core、kiana-agent-core | MIT |
| dbos-transact-py | 仓库 | 分布式系统与持久执行 | medium | kiana-durable、kiana-session-core、kiana-core | MIT |
| nats.rs | 仓库 | 分布式系统与持久执行 | medium | kiana-env-client、kiana-mcp、kiana-coding-agent、kiana-durable | Apache-2.0 |
| ractor | 仓库 | 分布式系统与持久执行 | medium | kiana-agent-core、kiana-durable、kiana-tools | MIT |
| restate | 仓库 | 分布式系统与持久执行 | medium | kiana-durable、kiana-session-core、kiana-agent-core、kiana-session | BUSL-1.1（限制托管服务用途） |
| sdk-rust | 仓库 | 分布式系统与持久执行 | medium | kiana-durable、kiana-session-core、kiana-agent-core | MIT |
| LLMLingua | 仓库 | 长期记忆与知识组织 | low | kiana-compaction、kiana-session、kiana-ai | MIT |
| cognee | 仓库 | 长期记忆与知识组织 | medium | kiana-memory、kiana-session、kiana-session-core | Apache-2.0（licenses/ 为第三方许可声明） |
| graphiti | 仓库 | 长期记忆与知识组织 | medium | kiana-memory、kiana-session-core | Apache-2.0 |
| hindsight | 仓库 | 长期记忆与知识组织 | medium | kiana-memory、kiana-session、kiana-durable、kiana-compaction | MIT |
| langmem | 仓库 | 长期记忆与知识组织 | medium | kiana-memory、kiana-compaction、kiana-session、kiana-session-core | MIT |
| letta | 仓库 | 长期记忆与知识组织 | medium | kiana-memory、kiana-compaction、kiana-session、kiana-session-core | Apache-2.0 |
| mem0 | 仓库 | 长期记忆与知识组织 | medium | kiana-memory、kiana-session、kiana-session-core | Apache-2.0 |
| supermemory | 仓库 | 长期记忆与知识组织 | medium | kiana-memory、kiana-session、kiana-mcp、kiana-resources | MIT |
| arXiv-2310.08560 | 论文 | 动态上下文与多分支对话 | medium | kiana-compaction、kiana-memory、kiana-session-core、kiana-agent-core | arXiv:2310.08560 v2（PDF 首页水印 arXiv:2310.08560v2 [cs.AI] 12 Feb 20… |
| arXiv-2508.04664 | 论文 | 动态上下文与多分支对话 | medium | kiana-compaction、kiana-session-core、kiana-session、kiana-tools | arXiv:2508.04664 未标注版本（按提交包）；PDF 页眉：arXiv:2508.04664v2 [cs.CL] 27… |
| arXiv-2510.04618 | 论文 | 动态上下文与多分支对话 | **high** | kiana-compaction、kiana-memory、kiana-session-core、kiana-resources | arXiv:2510.04618 v3（PDF 页脚 arXiv:2510.04618v3 [cs.LG] 29 Mar 2026… |
| arXiv-2605.30785v1 | 论文 | 动态上下文与多分支对话 | **high** | kiana-compaction、kiana-agent-core、kiana-session-core、kiana-session | arXiv:2605.30785 v1 |
| arXiv-2607.23809 | 论文 | 动态上下文与多分支对话 | **high** | kiana-compaction、kiana-session、kiana-core、kiana-tools | arXiv:2607.23809 v1（PDF 首页标注 arXiv:2607.23809v1 [cs.AI], 2026-07-… |
| arXiv-2608.17534v1 | 论文 | 动态上下文与多分支对话 | medium | kiana-session-core、kiana-compaction、kiana-memory、kiana-session | arXiv:2608.17534 v1 |
| acon | 仓库 | 动态上下文与多分支对话 | medium | kiana-compaction、kiana-session-core、kiana-session、kiana-evals | MIT |
| arXiv-2303.11366 | 论文 | 规划、反思、学习与自主决策 | medium | kiana-memory、kiana-session、kiana-agent-core、kiana-evals | arXiv:2303.11366 v4（PDF 首页：arXiv:2303.11366v4 [cs.AI] 10 Oct 2023… |
| arXiv-2304.03442 | 论文 | 规划、反思、学习与自主决策 | medium | kiana-memory、kiana-compaction、kiana-session-core、kiana-agent-core | arXiv:2304.03442 v2（PDF 首页水印 arXiv:2304.03442v2 [cs.HC] 6 Aug 202… |
| arXiv-2305.10601 | 论文 | 规划、反思、学习与自主决策 | medium | kiana-agent-core、kiana-session-core、kiana-session、kiana-compaction | arXiv:2305.10601 v2（PDF 首页：arXiv:2305.10601v2 [cs.CL] 3 Dec 2023；… |
| arXiv-2305.16291 | 论文 | 规划、反思、学习与自主决策 | medium | kiana-resources、kiana-memory、kiana-agent-core、kiana-codemode | arXiv:2305.16291 v2（PDF 首页：arXiv:2305.16291v2 [cs.AI] 19 Oct 2023… |
| arXiv-2310.04406 | 论文 | 规划、反思、学习与自主决策 | medium | kiana-agent-core、kiana-session-core、kiana-session、kiana-tools | arXiv:2310.04406 manifest.version=未标注版本（按提交包）；PDF 页眉为 arXiv:2310.… |
| arXiv-2407.01476 | 论文 | 规划、反思、学习与自主决策 | medium | kiana-agent-core、kiana-session、kiana-permissions、kiana-ai | arXiv:2407.01476 manifest 标注为“未标注版本（按提交包）”；PDF 页眉为 arXiv:2407.014… |
| dspy | 仓库 | 规划、反思、学习与自主决策 | low | kiana-agent-core、kiana-ai、kiana-resources、kiana-session-core | MIT |
| gpt-researcher | 仓库 | 规划、反思、学习与自主决策 | low | kiana-compaction、kiana-memory、kiana-session、kiana-durable | Apache-2.0 |
| A2A | 仓库 | Agent 间通信与前端交互协议 | low | kiana-session、kiana-durable、kiana-rpc-print、kiana-mcp | Apache-2.0 |
| A2UI | 仓库 | Agent 间通信与前端交互协议 | low | kiana-chord、kiana-rpc-print、kiana-tui、kiana-ext-api | Apache-2.0 |
| CopilotKit | 仓库 | Agent 间通信与前端交互协议 | medium | kiana-rpc-print、kiana-session-core、kiana-session、kiana-permissions | MIT |
| ag-ui | 仓库 | Agent 间通信与前端交互协议 | medium | kiana-rpc-print、kiana-session、kiana-session-core、kiana-permissions | MIT |
| rust-sdk | 仓库 | Agent 间通信与前端交互协议 | medium | kiana-mcp、kiana-builtin-extensions、kiana-extensions | Apache-2.0（部分历史贡献仍为 MIT，见 LICENSE 过渡说明） |
| OpenHands | 仓库 | 工具环境与计算机控制 | low | kiana-rpc-print、kiana-session-core、kiana-agent-core、kiana-env-client | MIT |
| agent-zero | 仓库 | 工具环境与计算机控制 | low | kiana-agent-core、kiana-tools、kiana-compaction、kiana-session | MIT |
| browser-use | 仓库 | 工具环境与计算机控制 | low | kiana-agent-core、kiana-compaction、kiana-hooks、kiana-session-core | MIT |
| firecracker | 仓库 | 工具环境与计算机控制 | medium | kiana-sandbox、kiana-session-core、kiana-durable | Apache-2.0 |
| gvisor | 仓库 | 工具环境与计算机控制 | medium | kiana-sandbox、kiana-tools、kiana-session、kiana-durable | Apache-2.0 |
| stagehand | 仓库 | 工具环境与计算机控制 | low | kiana-tools、kiana-mcp、kiana-rpc-print、kiana-agent-core | MIT |
| Guardrails | 仓库 | 安全、授权与可观测性 | medium | kiana-permissions、kiana-hooks、kiana-tools、kiana-agent-core | Apache-2.0（含第三方许可清单 LICENCES-3rd-party） |
| agentdojo | 仓库 | 安全、授权与可观测性 | medium | kiana-evals、kiana-agent-core、kiana-ai、kiana-permissions | MIT |
| langfuse | 仓库 | 安全、授权与可观测性 | medium | kiana-session、kiana-session-core、kiana-durable、kiana-permissions | MIT + 专有（ee/ 等目录另许可） |
| opa | 仓库 | 安全、授权与可观测性 | low | kiana-permissions、kiana-hooks、kiana-telemetry、kiana-extensions | Apache-2.0 |
| openfga | 仓库 | 安全、授权与可观测性 | low | kiana-permissions、kiana-session、kiana-chord | Apache-2.0 |
| opentelemetry-rust | 仓库 | 安全、授权与可观测性 | medium | kiana-telemetry、kiana-agent-core、kiana-session | Apache-2.0 |
| arXiv-2406.12045 | 论文 | 评测、Benchmark 与实验框架 | medium | kiana-evals、kiana-agent-core、kiana-ai、kiana-rpc-print | arXiv:2406.12045 v1（PDF 页眉 arXiv:2406.12045v1 [cs.AI] 17 Jun 2024… |
| arXiv-2506.07982 | 论文 | 评测、Benchmark 与实验框架 | medium | kiana-evals、kiana-agent-core、kiana-session、kiana-permissions | arXiv:2506.07982 v1（PDF 页脚 arXiv:2506.07982v1 [cs.AI] 9 Jun 2025；… |
| BrowserGym | 仓库 | 评测、Benchmark 与实验框架 | low | kiana-evals、kiana-tools、kiana-codemode | Apache-2.0 |
| OSWorld | 仓库 | 评测、Benchmark 与实验框架 | medium | kiana-evals、kiana-durable、kiana-env-client、kiana-agent-core | Apache-2.0 |
| SWE-bench | 仓库 | 评测、Benchmark 与实验框架 | medium | kiana-evals、kiana-sandbox | MIT |
| appworld | 仓库 | 评测、Benchmark 与实验框架 | low | kiana-evals、kiana-codemode、kiana-durable、kiana-mcp | Apache-2.0 |
| inspect_ai | 仓库 | 评测、Benchmark 与实验框架 | medium | kiana-evals、kiana-agent-core、kiana-session、kiana-session-core | MIT |
| tau2-bench | 仓库 | 评测、Benchmark 与实验框架 | low | kiana-session-core、kiana-session、kiana-agent-core、kiana-evals | MIT |
| AutoGPT | 仓库 | 编码 Agent 与自主代理参照实现 | low | kiana-agent-core、kiana-tools、kiana-session、kiana-durable | MIT + Polyform Shield（autogpt_platform/ 为 Polyform Shield） |
| ClaudeCode | 仓库 | 编码 Agent 与自主代理参照实现 | **high** | kiana-agent-core、kiana-compaction、kiana-session-core、kiana-tools | 无许可证（非官方还原源码，版权归 Anthropic；仅限行为/文档研究，禁止复用代码） |
| OpenManus | 仓库 | 编码 Agent 与自主代理参照实现 | low | kiana-agent-core、kiana-compaction、kiana-session-core、kiana-mcp | MIT |
| SWE-agent | 仓库 | 编码 Agent 与自主代理参照实现 | medium | kiana-agent-core、kiana-tools、kiana-compaction、kiana-session-core | MIT |
| aider | 仓库 | 编码 Agent 与自主代理参照实现 | medium | kiana-tools、kiana-agent-core、kiana-session、kiana-compaction | Apache-2.0 |
| cline | 仓库 | 编码 Agent 与自主代理参照实现 | medium | kiana-session-core、kiana-compaction、kiana-agent-core、kiana-session | Apache-2.0 |
| codex | 仓库 | 编码 Agent 与自主代理参照实现 | **high** | kiana-session-core、kiana-tools、kiana-sandbox、kiana-permissions | Apache-2.0 |
| deer-flow | 仓库 | 编码 Agent 与自主代理参照实现 | medium | kiana-session、kiana-durable、kiana-compaction、kiana-resources | MIT |
| gemini-cli | 仓库 | 编码 Agent 与自主代理参照实现 | medium | kiana-agent-core、kiana-permissions、kiana-session-core、kiana-resources | Apache-2.0 |
| goose | 仓库 | 编码 Agent 与自主代理参照实现 | medium | kiana-session-core、kiana-session、kiana-permissions、kiana-agent-core | Apache-2.0 |
| hermes-agent | 仓库 | 编码 Agent 与自主代理参照实现 | medium | kiana-session-core、kiana-compaction、kiana-agent-core、kiana-tools | MIT |
| kilocode | 仓库 | 编码 Agent 与自主代理参照实现 | **high** | kiana-session、kiana-session-core、kiana-agent-core、kiana-durable | MIT |
| oh-my-pi | 仓库 | 编码 Agent 与自主代理参照实现 | **high** | kiana-agent-core、kiana-compaction、kiana-session-core、kiana-tools | MIT |
| open-swe | 仓库 | 编码 Agent 与自主代理参照实现 | medium | kiana-agent-core、kiana-coding-agent、kiana-session-core、kiana-durable | MIT |
| opencode | 仓库 | 编码 Agent 与自主代理参照实现 | **high** | kiana-session-core、kiana-session、kiana-agent-core、kiana-durable | MIT |
| qwen-code | 仓库 | 编码 Agent 与自主代理参照实现 | **high** | kiana-session-core、kiana-compaction、kiana-agent-core | Apache-2.0 |

> 表注：『关联模块』列仅显示前 4 项，完整列表见各条目与 §2；论文『许可证 / 版本』列为摘要，完整版本与证据见 §5 条目。
<a id="sec-4"></a>
## 4. 仓库条目

<a id="repo-cat-1"></a>
### Agent Framework（架构/组合/编排）

#### adk-python

- **路径**：`reference_project/adk-python`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/google/adk-python.git
- **Commit**：`1cb926d5b8d702261ec82a26d3f1c4296e0db7d7`（快照 2026-11-07）
- **许可证**：Apache-2.0
- **分类**：Agent Framework（架构/组合/编排）；**相关性**：medium

**是什么**：Google 的代码优先 Python Agent 框架：图工作流、任务委派、工具与 HITL。

**入口与调用链**：
- `reference_project/adk-python/src/google/adk/runners.py` · `Runner.run_async`：公开运行入口：取/建 Session，按 LlmAgent 或 BaseNode 分派到 _run_node_async，逐个 yield Event；该次 invocation 的事件全部 yield 完后执行 post-invocation compaction（runners.py:1124, 908）。
- `reference_project/adk-python/src/google/adk/workflow/_workflow.py` · `Workflow._run_impl`：图编排主循环：SETUP 编译 Graph 并从事件恢复子节点，LOOP 用 NodeRunner 调度就绪节点，FINALIZE 收集输出与剩余中断（_workflow.py:237-300）。
- `reference_project/adk-python/src/google/adk/sessions/base_session_service.py` · `BaseSessionService.append_event`：会话持久化入口：先应用 temp: 状态并裁掉 temp delta，再应用普通 state_delta 并追加事件（base_session_service.py:165-185）。

**核心机制**：
- **事件溯源会话：state_delta 与 temp: 作用域**：Event.actions.state_delta 按 app:/user:/session:/temp: 前缀分桶。append_event 先把 temp: 写入内存 session.state，供同一 invocation 内后续 agent 读取，再从待落盘 delta 中剔除；普通 delta 更新持久态。InMemorySessionService 还按 (id, 完整相等) 做重投递幂等，并对存储事件深拷贝，避免调用方后续修改污染历史。（证据：`reference_project/adk-python/src/google/adk/sessions/base_session_service.py:165-222; reference_project/adk-python/src/google/adk/sessions/in_memory_session_service.py:343-405; reference_project/adk-python/src/google/adk/events/event_actions.py:110-126`，证据等级：source）
- **区间压缩事件 + 装配时覆盖过滤 + 调用后 best-effort 压缩**：压缩结果写成带 startTimestamp/endTimestamp/compactedContent 的 EventCompaction。请求装配时只保留未被包含的摘要区间，过滤掉落入任一保留区间覆盖的原始事件，部分重叠的摘要各自保留；选取区间时用 _longest_self_contained_prefix 保证不切断未闭合的 function call/response，并把可证明永远不会被回答的 call id 视为 dead 以继续压缩；调用摘要前用 _is_range_worth_compacting 以上一次摘要体积估算收益。Runner 在该次 invocation 全部事件 yield 完后执行压缩，若期间另一 turn 更新了 session 则捕获 StaleSessionError 丢弃旧摘要；装配阶段还会重注入被摘要吞掉但 response 仍存活的原 function call。（证据：`reference_project/adk-python/src/google/adk/events/event_actions.py:90-107; reference_project/adk-python/src/google/adk/flows/llm_flows/context/_compaction.py:109-180; reference_project/adk-python/src/google/adk/apps/compaction.py:231-270,447-472,594-680; reference_project/adk-python/src/google/adk/runners.py:908-969`，证据等级：source）
- **内存 LoopState + 事件回放恢复的 Workflow 运行时**：Workflow 把 edges 编译成 Graph，由 NodeRunner 并发调度就绪节点，节点输出/route/interrupt 写入子 Context 并入队为 Event。运行态 _LoopState 明确不持久化：resume 时 ReplayManager 扫描本 invocation 的 session events，按 node_path 重建子节点 output/error/route/interrupt 与 replay 序列屏障，再据此重新播种 trigger；节点失败有本地重试，但注释明确 retry 次数不跨 resume 持久化。（证据：`reference_project/adk-python/src/google/adk/workflow/_workflow.py:70-80,237-300; reference_project/adk-python/src/google/adk/workflow/utils/_replay_manager.py:341-356; reference_project/adk-python/src/google/adk/workflow/utils/_rehydration_utils.py:304-310; reference_project/adk-python/src/google/adk/workflow/_node_runner.py:150-228`，证据等级：source）
- **两阶段持久化工具确认（HITL）**：工具通过 check_require_confirmation 声明确认；LLM flow 生成 adk_request_confirmation 的合成 function call，args 带 originalFunctionCall，并把 ToolConfirmation 写入 actions.requested_tool_confirmations。用户确认作为普通 function response 回到 Runner，_extract_resume_inputs 以 FC id 建立 resume_inputs；确认处理器把确认 FC id 映射回原始 call id，并对历史中的 name/args/注册状态/是否确需确认逐项校验后才重放原调用；已消费的确认在预扫描阶段去重，避免重复执行。（证据：`reference_project/adk-python/src/google/adk/tools/base_tool.py:201-205; reference_project/adk-python/src/google/adk/tools/function_tool.py:426-450; reference_project/adk-python/src/google/adk/utils/_function_call_names.py:21; reference_project/adk-python/src/google/adk/flows/llm_flows/tools/_confirmation.py:62-240; reference_project/adk-python/src/google/adk/tools/tool_confirmation.py:25-45; reference_project/adk-python/src/google/adk/runners.py:605-618`，证据等级：source）

**关联 Kiana 模块**：`kiana-compaction`、`kiana-session-core`、`kiana-session`、`kiana-durable`

**Kiana 当前状态**：Kiana 已有压缩链路：token 估算/切点/摘要/剪枝/回退/门控，阈值与溢出触发在 AgentSession 中调用 run_auto_compaction，结果作为 compaction 条目经 HistorySnapshot + CommitTransaction 事务落盘；会话是 TS 兼容的 parentId JSONL 条目树，没有 state_delta/temp: 状态桶；恢复按尾部形状分类，对悬挂 tool_call 合成 failed result 且绝不重放工具；durable Harness 用任务记录 + checkpoint phase 恢复（running→pending 并计 restart）；审批是 kiana-session 内经 ExtensionUiContext::select 的会话内 UI 回调（TUI/RPC 实现，fail-closed）。（证据：`crates/kiana-compaction/src/compaction.rs:1037-1046,1490,2360; crates/kiana-session/src/agent_session/approval.rs:100-157,crates/kiana-session/src/agent_session/request.rs:96,231-242,279,crates/kiana-session/src/agent_session/compaction.rs:283,209,422,669-747; crates/kiana-session-core/src/session_manager.rs:5-7,875-884,1004,1301-1330,5619; crates/kiana-session-core/src/compaction_support.rs:28-127; crates/kiana-session-core/src/recovery.rs:9-11; crates/kiana-durable/src/harness/harness.rs:28-30,957-963; crates/kiana-durable/src/harness/compaction.rs:1-50`）

**与 Kiana 问题的契合**：部分吻合，整体不直接对应。ADK 的事件溯源会话与 state_delta 在 Kiana 没有对应物（Kiana 会话是 TS 兼容的条目树），照搬会改落盘格式。压缩方面 Kiana 已有自己的切点/剪枝/门控与提交前并发校验，但 ADK 的“按装配后请求体积判断压缩收益”“调用后压缩遇并发写则丢弃过期摘要”“压缩不切断未闭合 tool call”是可以直接对照验证的细节。Workflow 的 replay-resume 与 kiana-durable 的 checkpoint/task 恢复是两种不同取舍，且 ADK 自身仍有 TODO 与未持久化 retry，不能作为替换方案。持久化 HITL 确认在 Kiana 只有经 ExtensionUiContext 的会话内 UI 审批、没有持久化确认条目/事件协议，是否值得引入取决于远程/durable 场景的真实需求。

**值得研究**：
- 压缩收益定价：在调用摘要模型前，用“当前装配请求体积 − 加入候选摘要后的体积”与上一次摘要体积比较（_prompt_chars_saved/_is_range_worth_compacting）。可在 Kiana 的 CompactionGate/no-op 之上做差分实验：同一历史分别用 token 估算与请求体积差决定是否压缩，统计无收益摘要调用次数。
- 调用后压缩的并发/崩溃窗口：ADK 在 invocation 结束后异步压缩，若 session 被更新的 turn 改写则丢弃结果（StaleSessionError）。对照 Kiana 的 HistorySnapshot/CommitTransaction 与 session_writer_lease，构造“压缩期间另一 turn/另一进程追加”的测试，验证是否会写入过期摘要或重复摘要。
- 事件回放恢复 vs checkpoint 恢复：ADK 从 session events 重建节点 output/route/interrupt，_LoopState 不持久化，且 retry 次数不跨 resume；Kiana durable Harness 用任务记录与 checkpoint phase。可针对“崩溃发生在节点已产生副作用但事件/checkpoint 未落盘”的窗口做对照测试，评估两种恢复模型的重复副作用边界。

**不适合迁移**：
- 整套 Workflow 图运行时与 BaseNode/Processor 回调层次：Kiana 已有 kiana-durable 的 TaskScheduler/任务图与子代理 WorkStore，再引入一套图调度会产生第二个状态拥有者和重复恢复路径，且 Python asyncio 的调度结构不适合单线程 LocalSet/!Send 约束。
- 会话级 state_delta / temp: 状态桶：Kiana 会话文件是 TS 行为保真的 parentId 条目树，增加 state 桶会改变落盘与投影契约，破坏行为保真目标。
- 照搬持久化确认事件协议：Kiana 的审批是经 ExtensionUiContext 的会话内 UI 回调，恢复策略对悬挂 tool_call 合成 failed result 且绝不重放；照搬 adk_request_confirmation 事件会引入新的持久化确认协议、改变恢复语义，只能借鉴“确认与原始 FC id 绑定 + 重放幂等”的约束。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository 返回 true，只有单个 commit（1cb926d，2026-11-07），无法核对历史演进或问题是否已在上游修复；快照日期与 manifest 一致，源码 version.py 标注 2.14.0。
- README 宣称的 Workflow resume/retry 有实现边界：workflow/_workflow.py:251 仍是 'TODO: resume from checkpoint event'，workflow/_node_runner.py:225-227 明说 retry 次数不跨 resume 持久化；不能把 README 的 retry 当作完整持久化恢复。
- 证据以源码与单元/集成测试为主（tests/unittests/apps/test_compaction_runner_e2e.py:229、tests/unittests/workflow/test_workflow_hitl.py:101、tests/unittests/runners/test_run_tool_confirmation.py:432），仓库没有生产负载数据；tests/benchmarks/benchmark_compaction.py 只是确定性 fixture 计时，不能推广为通用性能结论。
- ADK 依赖 pydantic/google-genai/asyncio 的通用框架语义；跨语言迁移到 Rust 前需验证取消（CancellationToken）、单线程与 JSON 保真，不能复制其异步结构。
- 许可证为 Apache-2.0（LICENSE 首行与 pyproject license 字段一致），无特殊限制；但任务约束禁止把参考代码复制进 Kiana，本条目仅用于机制研究。

#### ag2

- **路径**：`reference_project/ag2`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/ag2ai/ag2.git
- **Commit**：`5125cb5dfcc99aa3c31ca248cb734c63628a99dd`（快照 2026-11-08）
- **许可证**：Apache-2.0
- **分类**：Agent Framework（架构/组合/编排）；**相关性**：medium

**是什么**：协议驱动的 Python Agent 框架：事件流回合、工具、压缩、知识与 Network 多代理 hub。

**入口与调用链**：
- `reference_project/ag2/ag2/agent.py` · `Agent.ask`：公开回合入口：打开 AgentRun，进入 _drive_scope 并驱动到 AgentReply（agent.py:1178）。
- `reference_project/ag2/ag2/agent.py` · `Agent._drive_scope`：把模型调用、HITL 与 ToolExecutor 注册为 stream 订阅者，并返回可单次驱动的 drive 闭包（agent.py:1672）。
- `reference_project/ag2/ag2/network/hub/core.py` · `Hub.open / Hub.hydrate`：打开 KnowledgeStore 上的 registry/WAL，重建 passport/channel/task 缓存并按 WAL 重折叠 adapter 状态（core.py:514、569）。

**核心机制**：
- **事件流回合运行时（stream-as-runtime）**：MemoryStream 同时是状态拥有者与传输层：History 落事件；_call_client 订阅 ModelRequest|ToolResultsEvent，ToolExecutor 订阅 ToolCallsEvent，_execute_turn 用 stream.get(ModelResponse) 等待；每 stream 一把 asyncio.Lock 串行化并发 ask，避免两个回合的订阅者互相消费事件。README 的 '裸 Agent 只是模型循环、harness 全部 opt-in' 与代码一致（默认无 middleware）。（证据：`reference_project/ag2/ag2/agent.py:1599; reference_project/ag2/ag2/agent.py:1997`，证据等级：source）
- **工具批次并行执行与确定性结算**：execute_tools 对同一批 ToolCallsEvent 的每个调用 ensure_future 后 gather 并行执行；任一调用抛 HumanInputError/CancelledError 时取消并 drain 所有兄弟任务再向上抛，避免'调用方已收到失败、兄弟仍产生副作用'。final 工具结果不触发下一次模型调用，而是先把整批 ToolResultsEvent 追加进 history 再发 response_force 的 ModelResponse；未被回答的 client call 用合成 ToolResultEvent 关闭。测试覆盖整批保留与 client call 关闭。（证据：`reference_project/ag2/ag2/tools/executor.py:58; reference_project/ag2/test/tools/test_final_tool_history.py:21`，证据等级：test）
- **压缩保留窗口的可重放切点**：CompactStrategy 接收完整事件列表并返回替换历史；CompactTrigger 以 max_events/max_tokens 触发（只统计 conversational 事件）。TailWindowCompact/SummarizeCompact 先 _cut_for_target 从尾部保留 N 条会话事件，再用 snap→is_replayable→_prune 上移切点，保证保留窗口不留下无 ModelResponse 声明的 ToolCallsEvent、无 anchor 的 builtin call、或被切断的 provider-native turn item；配置 KnowledgeStore 时被丢弃事件写入 /log/。测试覆盖 tool cycle 被切在中间时整段压缩。（证据：`reference_project/ag2/ag2/compact.py:99; reference_project/ag2/ag2/_replay.py:185`，证据等级：source）
- **Hub WAL 线性化与 causation 幂等**：Hub 是 registry/channel/task 状态机与 WAL 的唯一拥有者：post_envelope 在 per-channel asyncio.Lock 内完成 validate_send→WAL append→adapter.fold→on_accepted，锁外才 dispatch，因此同 channel 并发发送被线性化。_wal_append 把 (channel_id, sender_id, causation_id) 记入 _causation_index；这本身不做自动去重，而是由 find_envelope_by_causation 供 client handler 在 at-least-once 重投时查回先前接受的 envelope 并跳过重复回合（client/handlers.py:214 的 prior is not None 即 no-op）。hydrate 重新按 WAL fold adapter state，重启后状态可重建。测试覆盖同 channel 并发串行化与不同 channel 锁互不干扰。（证据：`reference_project/ag2/ag2/network/hub/core.py:2128; reference_project/ag2/ag2/network/hub/core.py:2329; reference_project/ag2/ag2/network/hub/core.py:3077; reference_project/ag2/ag2/network/client/handlers.py:214; reference_project/ag2/test/network/test_hub_races.py:236`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-compaction`、`kiana-session`、`kiana-durable`

**Kiana 当前状态**：Kiana 已有与 ag2 对应但路线不同的能力：(1) agent loop 是直接状态机 run_loop，事件单向 emit，不存在 stream 订阅者运行时或 middleware 洋葱；只有 before/after tool call 钩子。(2) 并行工具批次用 join_all_ordered 在单任务内协作式轮询，取消时每个调用产出 'Operation aborted' 结果，避免悬空 tool call。(3) 压缩按 session entry 选切点，toolResult 不是合法切点并在超预算时回退到最后切点；未发现把'保留窗口对 provider 可重放'作为显式谓词的实现。(4) 多代理执行有 WorkRequest/WorkResult/WorkStore（running→terminal CAS）与 kiana-durable TaskScheduler，但没有 hub/typed channel/WAL。检索路径：crates/kiana-agent-core/src/agent_loop.rs、crates/kiana-compaction/src/compaction.rs、crates/kiana-session/src/subagent/*、crates/kiana-durable/src/harness/*。（证据：`crates/kiana-agent-core/src/agent_loop.rs:623; crates/kiana-agent-core/src/agent_loop.rs:2780; crates/kiana-agent-core/src/agent_loop.rs:2136; crates/kiana-compaction/src/compaction.rs:1382; crates/kiana-compaction/src/compaction.rs:1490; crates/kiana-session/src/subagent/work.rs:126; crates/kiana-session/src/subagent/work_store.rs:4`）

**与 Kiana 问题的契合**：ag2 解决的问题与 Kiana 的大部分核心能力重叠：回合循环、工具结算、压缩、子代理/任务持久化在 Kiana 都已有实现。真正有增量的是两个不变量：(a) 压缩后的保留窗口必须能被 provider 重放（对应 Kiana 的 provider 专属 replay 数据，kiana-ai/src/types.rs:382；现有切点只排除 toolResult）；(b) 以 causation 键去重崩溃后的重复投递/副作用（Kiana WorkStore 只做 terminal CAS，未覆盖工具副作用）。二者都是可验证的局部加固，不需要照搬 ag2 架构，因此 relevance=medium。

**值得研究**：
- 压缩后请求的可重放性检查：以 _prune/is_replayable 为对照，给 Kiana 增加测试/调试期断言——发给 provider 的消息必须满足每个 tool result 有对应 call、每个 provider replay 数据有对应 anchor。先复现现有切点（compaction.rs:1382、1490）是否可能丢弃 assistant 消息却留下其 provider 专属 replay 数据（kiana-ai/src/types.rs:382）。
- 崩溃重放去重：研究 Hub 以 (channel_id, sender_id, causation_id) 记忆已接受 envelope 的做法（hub/core.py:2329-2339），对照 WorkStore 的 running→terminal CAS（work_store.rs:4-10），为工具执行设计幂等键，验证同一 tool call 在崩溃重启后不会重复副作用。
- final 工具批次的落盘顺序：ag2 在发送 final ModelResponse 前先把整批 ToolResultsEvent 写入 history（tools/executor.py:113-124），Kiana 用 should_terminate_tool_batch 收束批次（agent_loop.rs:2113、agent_loop.rs:2161）。用崩溃窗口测试验证：assistant tool_calls 已落盘、tool results 未落盘时中断，恢复后的会话是否出现无结果的 tool call。

**不适合迁移**：
- 以 stream 订阅者驱动回合（_drive_scope/_execute_turn）加异步 middleware 洋葱，会替换 Kiana 的 run_loop 状态机，破坏 TS 行为保真与单线程 LocalSet 的事件顺序契约。
- Hub 的 tenant/passport/邀请握手/WebSocket 传输与 Kiana 单进程 LocalSet、文件会话模型不匹配，且会与 kiana-durable TaskScheduler、kiana-session Work 编排重复。
- TailWindowCompact/SummarizeCompact 与 Kiana 现有压缩能力重叠且能力更少：ag2 的两个策略只做尾部窗口保留或一次性摘要，Kiana 已有切分 turn、结构化摘要与文件操作跟踪（compaction.rs:2360 prepare_compaction）；照搬会丢掉这些能力。

**版本 / 证据 / 许可证风险**：
- 仓库是 AG2 v1.0 后的重写版（pyproject v1.3.0）；README 明示 ConversableAgent 等 Classic API 已迁至 ag2-classic，误读 README 的 Classic 段落会得到过期架构结论。
- 多处 API 计划在 1.4.0 移除（TaskConfig、Agent(tasks=)、assembly=、knowledge=，见 agent.py:111-136 的弃用常量），以这些点作为迁移依据存在版本风险。
- NOTICE.md 表明项目 fork 自 microsoft/autogen v0.2.35，部分代码为 MIT；总体 Apache-2.0，再分发需保留归因，但不妨碍只读研究。
- 浅克隆：reference_project/ag2/.git/shallow 存在，git rev-list --count HEAD=1，本地仅有 commit 5125cb5dfcc99aa3c31ca248cb734c63628a99dd（2026-11-08，约 22MB）一个提交；无法用 git log/blame 追溯设计演进、历史归属或确认与 manifest 之外的版本关系，本条目所有结论只对该 commit 负责。
- 证据缺口：受只读约束未运行任何测试，测试存在不等于当前 commit 全部通过；Hub 的 audit/expectations 只读到文档与调用点，未追踪完整失败路径；Python asyncio 的 Lock/gather 与 Kiana 单线程 LocalSet 的取消/所有权模型不可直接类比。

#### ag2-classic

- **路径**：`reference_project/ag2-classic`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/ag2ai/ag2-classic.git
- **Commit**：`86fa5ccb3f9424cee87edb4a9ea58f191ea958ba`（快照 2026-07-09）
- **许可证**：Apache-2.0
- **分类**：Agent Framework（架构/组合/编排）；**相关性**：low

**是什么**：AutoGen 经典版（AG2 Classic）：以 ConversableAgent 为核心的 Python 多代理会话框架，处于维护模式。

**入口与调用链**：
- `reference_project/ag2-classic/autogen/agentchat/conversable_agent.py` · `ConversableAgent.run`：公开运行入口（:1521）：后台线程启动一次聊天并返回 RunResponse；recipient=None 时创建临时 executor agent 走单代理模式，内部仍调用 initiate_chat。RunResponse 以 RunCompletionEvent/ErrorEvent 结束；对话状态只在内存，未找到持久化或崩溃恢复路径。
- `reference_project/ag2-classic/autogen/agentchat/conversable_agent.py` · `ConversableAgent.initiate_chat`：同步核心入口（:1359）：准备双方消息历史与 cache，按 max_turns 循环 send/generate_reply（无 max_turns 时依赖终止条件），最后汇总摘要、成本与人类输入为 ChatResult。
- `reference_project/ag2-classic/autogen/agentchat/group/multi_agent_chat.py` · `run_group_chat`：多代理公开入口（:210）：用 Pattern 准备 GroupChat/GroupChatManager 与 GroupToolExecutor，后台线程运行并把事件推给 RunResponse；主循环实现在 GroupChatManager.run_chat（reference_project/ag2-classic/autogen/agentchat/groupchat.py:1299）。

**核心机制**：
- **可插拔 reply-func 链：trigger 匹配 + (final, reply) 回退**：ConversableAgent 把回复策略组织成有序列表：register_reply 以 position=0 插入，因此后注册的 reply_func 先被检查；generate_reply 遍历列表，用 _match_trigger 按 sender 的类/名字/实例/callable/列表匹配，逐个调用并取 (final, reply)，首个 final=True 即返回，全部不 final 则返回 default_auto_reply。默认注册的 termination/human、function_call、tool_calls、code_execution、OAI 因插入顺序反转，实际检查顺序为 termination/human → function_call → tool_calls → code_execution → OAI；async 版本跳过“存在 async 对应物”的 sync 函数并 await async 版本。（证据：`reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:561（register_reply）；reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:3221（generate_reply 遍历与 final 返回）；reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:3342（_match_trigger）；reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:392（termination/human 默认注册）`，证据等级：source）
- **工具调用批处理：逐调用执行、输入/输出 safeguard、tool_responses 聚合**：generate_tool_calls_reply 对最后一条 assistant 消息里的 tool_calls 逐个执行：__structured_output 特例直接返回 arguments；否则先过 _process_tool_input（钩子可改写调用，返回 None 抛 ValueError），再从 _function_map 查函数并执行（协程经 _run_async_in_thread 在新事件循环中跑），结果过 _process_tool_output；每个结果组成 {tool_call_id, role:"tool", content}，整批合并为一条 role="tool" 消息，带 tool_responses 数组与空行连接的 content。同步版本顺序执行；async 版本 a_generate_tool_calls_reply 用 asyncio.gather 并发。execute_function 把 JSON 解析失败和未知函数变成错误字符串而不是抛出。（证据：`reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:2779（generate_tool_calls_reply）；reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:2795（__structured_output 特例）；reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:2798（输入 safeguard）；reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:2833（tool_responses 聚合）；reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:2864（async gather）；reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:3503（execute_function）`，证据等级：source）
- **Human-in-the-loop 模式与按 sender 计数的自动回复终止**：check_termination_and_human_reply 是 reply 链的一环：human_input_mode=ALWAYS 每收到消息都调用 get_human_input；TERMINATE 仅当 is_termination_msg 为真或该 sender 的连续自动回复达到 max_consecutive_auto_reply 时询问；NEVER 从不询问，达到计数或终止消息即结束。人类输入为空且消息是终止消息、或输入 "exit" 时结束会话。initiate_chat 的 max_turns 是另一套轮次上限，与 max_consecutive_auto_reply 相互独立。（证据：`reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:2876（check_termination_and_human_reply）；reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:2918（ALWAYS 分支）；reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:2932（按 sender 的计数上限）；reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:3376（get_human_input）；reference_project/ag2-classic/autogen/agentchat/user_proxy_agent.py:60（三种模式说明）`，证据等级：source）
- **GroupChat 发言者选择与工具驱动的 handoff**：GroupChatManager.run_chat 每轮把当前消息广播给除 speaker 外的所有 agent（request_reply=False），检查终止消息与 max_round，再调用 groupchat.select_speaker。select_speaker 先按 custom callable、allow_repeat_speaker 与 eligibility_policies 过滤候选，再按 manual/round_robin/random/auto 选择；auto 模式用嵌套两代理对话让 LLM 选名，validate 函数校验名称，失败按 max_retries_for_selecting_speaker 重查，最后回退 next_agent 的轮转。group/ 层用 Pattern 封装初始 agent、handoff target 与 GroupToolExecutor；工具返回 ReplyResult(message, target, context_variables) 时，GroupToolExecutor 记录 next target，由 TransitionTarget.resolve 决定下一次选谁。（证据：`reference_project/ag2-classic/autogen/agentchat/groupchat.py:1299（run_chat）；reference_project/ag2-classic/autogen/agentchat/groupchat.py:676（select_speaker）；reference_project/ag2-classic/autogen/agentchat/groupchat.py:797（auto 选择与重查）；reference_project/ag2-classic/autogen/agentchat/groupchat.py:701（_finalize_speaker 回退）；reference_project/ag2-classic/autogen/agentchat/groupchat.py:403（next_agent 轮转）；reference_project/ag2-classic/autogen/agentchat/group/group_tool_executor.py:346（ReplyResult 转 next_target）；reference_project/ag2-classic/autogen/agentchat/group/targets/transition_target.py:39（TransitionTarget）`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-tools`、`kiana-permissions`、`kiana-session`

**Kiana 当前状态**：Kiana 的对应能力更完整且形态不同：agent 主循环是固定状态机 run_loop（crates/kiana-agent-core/src/agent_loop.rs:623），工具批次按 ToolExecutionMode 顺序/并行执行（同文件:1871、:2020），prepare_tool_call 统一做工具查找、参数改写/校验、beforeToolCall 阻断与 afterToolCall（同文件:2312、:2364、:2608）；kiana-tools 固定注册 8 个内置工具并允许扩展 ToolDefinition（crates/kiana-tools/src/index.rs:136、:461）；权限为模式 + 结构化审批（crates/kiana-permissions/src/mode.rs:10、crates/kiana-permissions/src/approval.rs:60）；多代理由 kiana-session 的 SubagentRuntime/WorkRequest（crates/kiana-session/src/subagent/work.rs:126）与只读 WorkGraph（crates/kiana-session/src/subagent/work_graph.rs:8）承载，入口是 spawn_subagent_with_work（crates/kiana-session/src/agent_session/subagent.rs:253）；会话持久化与崩溃恢复在 kiana-session-core（crates/kiana-session-core/src/session_manager.rs:5531、crates/kiana-session-core/src/recovery.rs:1）。现有实现中未找到 AG2 式可插拔 reply-func 链、GroupChat speaker selection 或 human_input_mode（检索了 crates/kiana-agent-core/src/、crates/kiana-tools/src/、crates/kiana-permissions/src/、crates/kiana-session/src/、crates/kiana-session-core/src/，关键词 register_reply/reply_func/speaker_selection/select_speaker/groupchat/human_input_mode）。（证据：`crates/kiana-agent-core/src/agent_loop.rs:623; crates/kiana-agent-core/src/agent_loop.rs:1871; crates/kiana-agent-core/src/agent_loop.rs:2020; crates/kiana-agent-core/src/agent_loop.rs:2312; crates/kiana-agent-core/src/agent_loop.rs:2364; crates/kiana-agent-core/src/agent_loop.rs:2608; crates/kiana-tools/src/index.rs:136; crates/kiana-tools/src/index.rs:461; crates/kiana-permissions/src/mode.rs:10; crates/kiana-permissions/src/approval.rs:60; crates/kiana-session/src/subagent/work.rs:126; crates/kiana-session/src/subagent/work_graph.rs:8; crates/kiana-session/src/agent_session/subagent.rs:253; crates/kiana-session-core/src/session_manager.rs:5531; crates/kiana-session-core/src/recovery.rs:1`）

**与 Kiana 问题的契合**：无直接对应，relevance=low。AG2 Classic 是 Python 会话式多代理框架，其 reply 链、GroupChat speaker selection 与 human_input_mode 面向“多角色对话编排”；Kiana 是行为对齐 TS 参照的 coding agent，主循环、工具管线、权限审批、子代理 Work 协议与崩溃恢复均已更完整，且 AG2 的线程/事件循环模型与 Kiana 的单线程 LocalSet/CancellationToken 相反。仅能作为“可插拔回复/终止策略”和“多代理下一目标选择”的设计对照，不能作为实现依据。

**值得研究**：
- 研究 GroupToolExecutor 如何把工具返回值 ReplyResult(message, target, context_variables) 变成控制流转移（reference_project/ag2-classic/autogen/agentchat/group/group_tool_executor.py:346-364），对照 Kiana 的 WorkResult/WorkGraph 是否需要在工具结果中表达后继 Work；当前 WorkGraph 只是只读投影且没有调度器（crates/kiana-session/src/subagent/work_graph.rs:8-10）。
- 研究 GroupChat.select_speaker 的失败恢复链：LLM 选名 → _finalize_speaker 名称解析与告警 → 重查 → round_robin 回退（reference_project/ag2-classic/autogen/agentchat/groupchat.py:676-717、reference_project/ag2-classic/autogen/agentchat/groupchat.py:797-878），作为 Kiana 未来在 runnable() 集合上自动推进 Work 时处理非法模型输出的检查清单。
- 研究 register_reply 的 trigger 匹配与 (final, reply) 回退语义（reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:561、reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:3221），用于缺口分析：Kiana 的 AgentTurnDecision + before/after hook 是否存在无法表达的“策略优先级”组合；只做对照，不引入动态插入回复函数的运行时。

**不适合迁移**：
- Python 线程模型：run() 每次起后台 threading.Thread（reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:1654），async 工具通过 _run_async_in_thread 新建事件循环并 t.join()（reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:2704-2716）；与 Kiana 单线程 LocalSet、!Send 状态和 CancellationToken 取消语义不兼容。
- 无取消语义：RunIterResponse 的 break 只调用 StepController.terminate() 解除生产者阻塞（reference_project/ag2-classic/autogen/io/run_response.py:398-400）。inference：后台线程没有收到停止信号，会继续执行到聊天结束，因此不能作为 Kiana CancellationToken 取消设计的参考。
- 消息与错误文案是 AG2 自有契约：tool_responses 聚合、Error: Function ... not found.、遗留 function_call 字段（reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:2833-2837、reference_project/ag2-classic/autogen/agentchat/conversable_agent.py:3559）；Kiana 要求与 TS 参照逐字节对齐，不能借用这些形状。

**版本 / 证据 / 许可证风险**：
- 上游维护模式：reference_project/ag2-classic/README.md:47-49 明确本项目只接收安全与关键 bug 修复、无新功能，活跃版本是 ag2；本快照（commit 86fa5cc，2026-07-09）之后的设计演进不会进入 classic，因此结论可能很快过期（inference）。
- 浅克隆：reference_project/ag2-classic/.git/shallow 存在，仓库仅约 37MB，无法用 git log/blame 追溯设计演进；所有 commit 级证据只能引用 manifest 给定的单个 commit。
- 许可证与来源：LICENSE 首行为 Apache License 2.0；reference_project/ag2-classic/NOTICE.md:7、:10 说明项目 fork 自 microsoft/autogen v0.2.35，部分代码仍为 MIT（reference_project/ag2-classic/license_original/LICENSE_original_MIT）。可自由研究，但如引用代码片段需同时满足 Apache-2.0 与 MIT 的署名要求；本任务未复制代码。
- 无持久化/恢复：在 autogen/ 下 grep 未找到 save_state/load_state；GroupChat.messages_from_string/messages_to_string（reference_project/ag2-classic/autogen/agentchat/groupchat.py:1820、reference_project/ag2-classic/autogen/agentchat/groupchat.py:1836）只是字符串转换且仓库内无调用，对话状态只在内存。不能作为 Kiana 会话恢复/崩溃窗口的设计证据。
- 测试可执行性有限：核心链路测试存在（reference_project/ag2-classic/test/agentchat/test_tool_calls.py:188、reference_project/ag2-classic/test/agentchat/test_groupchat.py:260、reference_project/ag2-classic/test/agentchat/test_conversable_agent.py:71、reference_project/ag2-classic/test/agentchat/test_human_input.py:17），但 reference_project/ag2-classic/test/agentchat/test_tool_calls.py:187 有 skipif(not TOOL_ENABLED)，reference_project/ag2-classic/test/agentchat/test_human_input.py:16 用 run_for_optional_imports("openai") 且依赖 credentials fixture；无 API key 时部分测试不会真正执行。多工具聚合与 reply 触发测试主要用 FakeAgent/lambda，证明的是本地行为而非真实模型交互。
- 版本命名混淆：本仓库同时含 classic 的 ConversableAgent 与较新的 group/Pattern/TransitionTarget 编排层；上游 ag2 文档不能直接当作本快照的行为依据，引用必须落到本仓库具体文件与 commit。

#### agent-framework

- **路径**：`reference_project/agent-framework`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/microsoft/agent-framework.git
- **Commit**：`924a6e50ec0336f3c965ee8b1151c54085888b6e`（快照 2026-11-06）
- **许可证**：MIT
- **分类**：Agent Framework（架构/组合/编排）；**相关性**：medium

**是什么**：微软多语言 Agent 框架：统一 Agent 抽象、三层中间件、带预算的工具循环、会话存储与 Pregel 风格检查点工作流。

**入口与调用链**：
- `reference_project/agent-framework/python/packages/core/agent_framework/_agents.py` · `RawAgent.run`：单 Agent 运行入口：规范化消息/工具/选项，按 session 与 context provider 组装请求，再调用 chat client 的 get_response；Agent 子类只叠加 middleware/telemetry 层。
- `reference_project/agent-framework/python/packages/core/agent_framework/_tools.py` · `FunctionInvocationLayer.get_response`：工具调用循环入口：恢复/初始化预算状态，解析审批响应，循环调用模型并执行工具，最终聚合 usage 与 transcript。
- `reference_project/agent-framework/python/packages/core/agent_framework/_workflows/_workflow.py` · `Workflow.run`：工作流入口：支持初次消息、responses 续跑与 checkpoint_id 恢复；内部按 Pregel superstep 推进，并可在每个 superstep 后写检查点。

**核心机制**：
- **Agent/Chat/Function 三层中间件管线**：三类中间件都以 process(context, call_next) 包裹下游：AgentMiddleware 包整个 run，ChatMiddleware 包模型调用，FunctionMiddleware 包工具执行；数据放在 FunctionInvocationContext/AgentContext/ChatContext 中，MiddlewareTermination 优雅结束、MiddlewareFailure 失败关闭。README 只宣称“flexible middleware”，代码把三类安装点（_middleware.py:860/932/1023）与三条 pipeline（_middleware.py:1393/1512/1613）分别实现。（证据：`reference_project/agent-framework/python/packages/core/agent_framework/_middleware.py:932`，证据等级：source）
- **带多维预算与审批权威的工具调用循环**：FunctionInvocationConfiguration（_tools.py:1950）用 max_iterations 限制 LLM 往返、max_function_calls 限制累计工具执行数、max_duration_seconds 限制累计墙钟、max_consecutive_errors_per_request 限制连续错误；达到上限时把 tool_choice 设为 none 让模型产出最终文本（_tools.py:4931）。预算快照可写入 AgentSession 并在审批暂停后恢复（_tools.py:5265、4821）。审批响应只有匹配 AgentSession 中记录的 pending request 才能授权；调用方历史里的重放/伪造结果会被丢弃（_tools.py:5291、3328）。（证据：`reference_project/agent-framework/python/packages/core/agent_framework/_tools.py:5821`，证据等级：source）
- **Pregel 风格 superstep 检查点与图签名校验**：Runner 每个 superstep 结束先 state.commit()，异常则 state.discard()，随后 create_checkpoint_if_enabled()（_runner.py:167-174）；checkpoint 保存消息、已提交共享状态、executor/edge 状态与 pending request_info，并用 previous_checkpoint_id 形成历史链（_checkpoint.py:35-100）。恢复前比较 graph_signature_hash，工作流拓扑变化直接拒绝（_runner.py:323）。入口 checkpoint 在首个 executor 运行前创建（_workflow.py:767）。文件存储用唯一临时文件 + os.replace，并按目标文件串行化并发写（_checkpoint.py:557、631、716；并发测试见 tests/workflow/test_checkpoint.py:1263）。（证据：`reference_project/agent-framework/python/packages/core/agent_framework/_workflows/_runner.py:167`，证据等级：source）
- **会话快照原子写、并发串行化与损坏隔离**：FileSessionStore（_sessions.py:2004）每个 session 存一个 JSON/MessagePack 快照；set() 写同目录唯一临时文件后 os.replace（_sessions.py:2127），get() 在解码失败且文件内容未变时把文件重命名为 .corrupt 隔离并让重试新建（_sessions.py:2187）。进程内按文件哈希取 stripe lock 串行化，跨进程明确为 last-writer-wins。测试 test_sessions.py:1242/1254 证明原子替换不残留 temp、损坏快照被隔离；同文件并发写串行化另有 FileHistoryProvider 的 test_concurrent_writes_for_same_session_are_locked（test_sessions.py:2129）。（证据：`reference_project/agent-framework/python/packages/core/tests/core/test_sessions.py:1242`，证据等级：test）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-session-core`、`kiana-durable`、`kiana-permissions`

**Kiana 当前状态**：Kiana 已有相近但形态不同的能力：kiana-agent-core 的 BudgetController 管 turn/token/cost/wall-clock（budget.rs:115-175），token/cost 到 100% 会移除工具并强制最终文本（budget.rs:7）；LoopGuard 有 12 种检测器，TurnToolCallLimit 只限制单条 assistant 的工具调用数（loop_guard.rs:23/167），现有实现中未找到跨 iteration 的累计 max_function_calls。kiana-session-core 的 rewrite_file 用 temp+fsync+rename，append 用 create_new/append+fsync，二者都在跨进程 writer lease 与进程内写锁下（session_manager.rs:5306-5355、5415-5478）；损坏 JSON 行走 parse_session_entry_value 静默丢弃、非空但无 header 的文件返回空（session_manager.rs:2361-2432），现有实现中未找到 quarantine。recovery.rs 对中断 turn 做分类修复（recovery.rs:356）。kiana-durable 有文档级 base/delta checkpoint 与 checkpoint_when（transaction.rs:217-237/2629），现有实现中未找到 Pregel superstep/图拓扑指纹。kiana-permissions 的审批是执行期决策（approval.rs:60），不依赖模型消息中的 approval 重放。 检索范围：crates/kiana-agent-core/src/budget.rs、crates/kiana-agent-core/src/loop_guard.rs、crates/kiana-agent-core/src/agent_loop.rs、crates/kiana-session-core/src/session_manager.rs、crates/kiana-session-core/src/recovery.rs、crates/kiana-durable/src/session/transaction.rs、crates/kiana-permissions/src/approval.rs；未找到项均为这些路径内检索后的结论，不代表全 workspace 绝对不存在。（证据：`crates/kiana-agent-core/src/budget.rs:115；crates/kiana-agent-core/src/loop_guard.rs:23；crates/kiana-session-core/src/session_manager.rs:2361；crates/kiana-session-core/src/session_manager.rs:5306；crates/kiana-durable/src/session/transaction.rs:217`）

**与 Kiana 问题的契合**：部分匹配。MAF 是通用 Agent/工作流框架，不是 coding-agent 产品循环，二者在 provider 适配、单线程 LocalSet、TS 行为保真上差异大。可对照的真实问题是：工具循环安全边界（累计工具调用/时长上限与强制收尾）和会话/检查点持久化的损坏恢复语义。Kiana 已有更强的 budget/loop_guard、lease+原子写、文档级 checkpoint，因此不能直接套用其分层；只能借鉴边界语义，并先用 ADR 验证是否值得改。

**值得研究**：
- 对照 FunctionInvocationConfiguration 的 max_function_calls/max_duration_seconds 与“超限后 tool_choice=none 强制最终文本”（_tools.py:1950、4931），检查 Kiana 单次 run 是否只有 turn 预算与单条 assistant 的 TurnToolCallLimit，缺少跨 iteration 的累计工具执行上限；若确认缺口，先在 ADR 中评估对 TS 行为保真的影响。
- 对照 FileSessionStore 的损坏快照 quarantine（_sessions.py:2187；测试 test_sessions.py:1254）与 Kiana 的加载路径（损坏行静默丢弃、无 header 文件返回空，session_manager.rs:2361-2432），研究是否需要在保持 TS 行为保真的前提下引入“保留证据 + 允许重试新建”的隔离，而不是把损坏文件当成空会话。
- 对照 WorkflowCheckpoint 的 graph_signature_hash 拒绝不兼容恢复（_runner.py:323）与 previous_checkpoint_id 链（_checkpoint.py:35-100），评估 Kiana kiana-durable 的 base/delta checkpoint 与 session 版本迁移是否需要一个显式的定义/拓扑指纹来做恢复前校验。

**不适合迁移**：
- 三层 middleware 管线（Agent/Chat/Function）与 Kiana 的 kiana-hooks 外部脚本扩展点重叠；Kiana 强调 TS 行为保真与事件顺序，新增进程内拦截层会改变调用/事件语义，不能整体移植。
- Pregel 风格 superstep 图执行与 pickle+base64 检查点绑定 Python 动态对象模型；Kiana 已有 kiana-durable 的文档事务/任务图与 kiana-session 的 subagent，直接复刻会形成重复 Runtime，且 Rust 无对应 pickle 语义。
- MAF 的审批权威模型把 approval request/response 当作模型可见消息存入 AgentSession；Kiana 的审批是工具执行期的 PermissionEngine + UI 决策（approval.rs:60），移植会改变权限协议。

**版本 / 证据 / 许可证风险**：
- 仓库是 Python/.NET 同仓的 monorepo，本次只审 Python core（manifest language=Python）；.NET/Go 实现未核对，不能把结论外推为全仓库行为。
- 只读约束下未运行任何测试；测试文件存在只能证明设计意图与覆盖点，不能证明当前提交全部通过。
- FileCheckpointStorage 用 pickle 序列化复杂状态并 base64 嵌入 JSON，虽有类型白名单，但这是 Python 特有的不安全管理面，不能作为 Rust 编码参考。
- snapshot 距 2026-11-06 仅 4 天，仓库活跃（core 1.25.0），行号与行为可能移动；结论绑定 commit 924a6e50ec0336f3c965ee8b1151c54085888b6e。
- Kiana 映射证据来自当前工作树：file_lock.rs 与 session_writer_lease.rs 是未提交的新文件（git status 显示 untracked），不是 HEAD 内容，评审时需注明。
- 部分机制（workflow 的 time-travel、durable pause 预算）只有 docstring/测试线索，未做端到端运行验证。

#### agentscope

- **路径**：`reference_project/agentscope`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/agentscope-ai/agentscope.git
- **Commit**：`782bd43f9f61788a1901fcc4e5486758491d387f`（快照 2026-11-04）
- **许可证**：Apache-2.0
- **分类**：Agent Framework（架构/组合/编排）；**相关性**：medium

**是什么**：阿里通义 AgentScope 2.0：Python 通用 Agent 框架，覆盖 ReAct、工具、权限、上下文压缩与多智能体服务。

**入口与调用链**：
- `reference_project/agentscope/src/agentscope/agent/_agent.py` · `Agent.reply_stream / Agent.reply`：公开对话入口（:274 / :318）。reply() 消费 reply_stream() 的事件流并返回最终 Msg；两者进入 _reply 的中间件链，再到 _reply_impl 的 reasoning-acting 循环。
- `reference_project/agentscope/src/agentscope/tool/_toolkit.py` · `Toolkit.call_tool`：工具执行入口（:225）。按 AgentState.tool_context.activated_groups 取可用工具，解析并校验输入后调用 ToolBase.call，把 ToolChunk 流收敛为 ToolResponse；未激活工具返回 ToolGroupInactiveError 并提示先调用 reset_tools（:251 起）。
- `reference_project/agentscope/src/agentscope/agent/_agent.py` · `Agent.compress_context`：上下文压缩公开入口（:372）。按当前 ContextConfig 触发压缩，可被 on_compress_context 中间件包裹；同一实现也注册为模型可调用的压缩工具（_compress_context_tool，:428）。

**核心机制**：
- **带 HITL 停泊与续跑的 ReAct 状态机**：_reply_impl 以 _next_action 的 Reasoning/Acting/Exit 三态驱动循环（_agent.py:3574）。当尾部 assistant 消息还有等待用户确认（ASKING）或外部执行（SUBMITTED 且无结果）的 tool_call 时返回 Exit(exit_events=None) 结束本次调用但不结束 reply，即 parked（:3610）。下一次 reply(UserConfirmResultEvent|ExternalExecutionResultEvent) 先经 _check_incoming_event 校验 agent 确实在等待（:1097），再只执行 state=ALLOWED 或可执行的 PENDING 调用；等待关系完全由 AgentState 从尾部消息的 tool_call/tool_result 配对推导（state/_state.py:328,345,374），不需要额外持久化表。UserInterruptEvent 或 CancelledError 时 _close_unfinished_tool_calls 为未完成调用补 INTERRUPTED 结果（:965），保持上下文成对、下一轮可继续。测试 tests/hitl_user_confirmation_test.py:560/948/1842 覆盖顺序确认、并发确认以及续跑只计一轮。（证据：`reference_project/agentscope/src/agentscope/agent/_agent.py:1030；reference_project/agentscope/src/agentscope/agent/_agent.py:3574；reference_project/agentscope/src/agentscope/agent/_agent.py:965；reference_project/agentscope/src/agentscope/state/_state.py:328`，证据等级：source）
- **六钩子中间件洋葱链与工具级中间件**：MiddlewareBase 定义 on_reply/on_reasoning/on_acting/on_check_permission/on_model_call/on_compress_context 六个 onion 钩子（首注册者最外层），on_system_prompt 则是 pipeline 变换（middleware/_base.py:13,68,101,124,170,213,241,264）。Agent.__init__ 按 is_implemented 预分组中间件（_agent.py:228-250），各入口用递归 execute_chain 包装真实实现，middleware 可改写 input_kwargs、替换结果或短路。on_acting 只包 toolkit.call_tool，权限检查、输入校验与 context 写入都在钩子之外，因此可安全把执行下放到后台任务。ToolBase 另有 ToolMiddlewareBase.on_tool_call 的工具级洋葱链，统一流式与非流式工具的 chunk 流（tool/_base.py:42,195）。测试 tests/middleware_test.py:1488 验证 on_check_permission 洋葱顺序，tests/tool_middleware_test.py:192 验证工具级中间件顺序。（证据：`reference_project/agentscope/src/agentscope/middleware/_base.py:13；reference_project/agentscope/src/agentscope/middleware/_base.py:170；reference_project/agentscope/src/agentscope/agent/_agent.py:228；reference_project/agentscope/src/agentscope/tool/_base.py:42`，证据等级：source）
- **Token 阈值触发、成对切分与 offload 的上下文压缩**：compress_context 先按 max_image_num 裁掉最旧图片，再用 model.count_tokens 估算真实请求（_agent.py:476,504）。超过 trigger_ratio*context_size 时，从尾部向前按 reserve_ratio 找保留边界；_split_context_for_compression 反复调整 boundary message 的 block 级切点，保证 tool_call/tool_result 成对且未完成调用不被压进摘要（:2895）。随后用 generate_structured_output 按 summary_schema 生成摘要写入独立的 state.summary；若压缩请求自身溢出，则逐条丢弃最旧消息重试，仍失败且配置允许时回退为截断（:590-690）。可选 Offloader 把被压缩消息追加到 workspace 的 sessions/<session_id>/context.jsonl，并把路径提醒写进摘要（:705；workspace/_base.py:1049）；同时清理未被保留 Read 调用引用的 read cache。测试 tests/compress_context_test.py:1129 覆盖正常压缩，:2819 覆盖摘要失败回退截断。（证据：`reference_project/agentscope/src/agentscope/agent/_agent.py:476；reference_project/agentscope/src/agentscope/agent/_agent.py:2895；reference_project/agentscope/src/agentscope/workspace/_base.py:1049；reference_project/agentscope/src/agentscope/state/_state.py:216`，证据等级：source）
- **模式化权限引擎：规则优先级与 bypass-immune 安全询问**：PermissionEngine.check_permission 按 PermissionMode(DEFAULT/EXPLORE/ACCEPT_EDITS/BYPASS/DONT_ASK) 分派到独立 _check_<mode>（permission/_engine.py:77）。DEFAULT 的顺序是 deny 规则→ask 规则→只读快速路径→tool.check_permissions（ALLOW/DENY/ASK/PASSTHROUGH；safety ASK 的 bypass_immune 使 allow 规则无法覆盖）→allow 规则→默认 ASK（:117-200）。决策携带 updated_input 与 suggested_rules（permission/_decision.py:11），PermissionContext（模式与 allow/deny/ask 规则）存放在 AgentState.permission_context 中跨 reply 保留（state/_state.py:274）。match_rule 由工具实现：Bash 做子串/前缀通配，Read/Write/Edit 做 glob。测试 tests/permission_engine_test.py:226/544 覆盖 deny 优先级与危险路径拦截。（证据：`reference_project/agentscope/src/agentscope/permission/_engine.py:77；reference_project/agentscope/src/agentscope/permission/_engine.py:117；reference_project/agentscope/src/agentscope/permission/_decision.py:11；reference_project/agentscope/src/agentscope/state/_state.py:274`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-compaction`、`kiana-permissions`、`kiana-session`

**Kiana 当前状态**：四个机制在 Kiana 都有对应实现，且多数更细。agent_loop 按 tool.execution_mode 决定顺序/并行（crates/kiana-agent-core/src/agent_loop.rs:1871-1889），并行批次用 join_all_ordered 保序（:2020,:2102）；工具钩子只有 before_tool_call/after_tool_call（:1681-1683）与外部 command/HTTP hooks（crates/kiana-hooks/src/event.rs:12），没有 on_model_call/on_compress_context 级进程内洋葱链。压缩有 reserve_tokens 触发阈值（crates/kiana-compaction/src/compaction.rs:1037）、合法切点（:1490）与结构化摘要（:1984），由 agent_session 的 compact()（crates/kiana-session/src/agent_session/run.rs:676，公开入口 crates/kiana-session/src/agent_session/session_controls.rs:241）落成 SessionEntry。权限有 ReadOnly/Default/AcceptEdits/Bypass（crates/kiana-permissions/src/mode.rs:10）及 deny→ask→allow 优先级与灾难性命令拦截（policy.rs:1027/1041），但无 DONT_ASK。HITL 采用运行期 inline 询问（agent_session/tool_policy.rs:550 的 permission_refusal_inner，PermissionDecision::Ask 分支 :592-675 经 ui_context.permission_card 询问；hook 的 Ask 走 ask_for_approval :4239），崩溃恢复把未完成 tool_call 合成为 failed 结果（crates/kiana-session-core/src/recovery.rs:233），不保留 parked 调用续跑。工具组/ResetTools 在 Kiana 未见：检索 crates/kiana-tools/src、crates/kiana-mcp/src、crates/kiana-session/src、crates/kiana-durable/src 的 ToolGroup/activated_groups/reset_tools 均无匹配；最接近的是扁平 allowed_tool_names（agent_session/types.rs:696）与 deferred 工具 + BM25 的 tool_search（crates/kiana-durable/src/tool_search/tool_search.rs:197）。（证据：`crates/kiana-agent-core/src/agent_loop.rs:1871；crates/kiana-compaction/src/compaction.rs:1037；crates/kiana-permissions/src/policy.rs:1027；crates/kiana-session/src/agent_session/tool_policy.rs:592；crates/kiana-session-core/src/recovery.rs:233；crates/kiana-durable/src/tool_search/tool_search.rs:197`）

**与 Kiana 问题的契合**：无直接对应一个尚未解决的 Kiana 问题：ReAct/并行工具、压缩、权限、HITL 恢复都已有行为级实现，且 Kiana 以 TS 参照实现为准，替换成 AgentScope 的事件化停泊语义会改变事件顺序、会话文件与 provider 请求。可研究的只是局部机制取舍（工具组渐进披露、DONT_ASK 无人值守策略、parked HITL 的最小持久化），不构成新增模块或重写现有实现的理由。

**值得研究**：
- 工具组渐进披露：ToolGroup + reset_tools 把 activated_groups 写入 AgentState（src/agentscope/tool/_builtin/_meta.py:21,142；src/agentscope/tool/_toolkit.py:251），激活时返回组使用说明。可对照 Kiana 的 deferred tool_search（crates/kiana-durable/src/tool_search/tool_search.rs:197）与扁平 allowed_tool_names（crates/kiana-session/src/agent_session/types.rs:696），用真实工具集规模比较组激活与检索装载的 schema token 成本、可发现性与误激活率。
- 无人值守权限：DONT_ASK 保证永不返回 ASK，把 ASK 与 safety ASK 转成 DENY 并保留 suggested_rules（permission/_engine.py:491-620）。Kiana 的背景任务与 subagent 有权限收窄（crates/kiana-session/src/subagent/permissions.rs:234），但没有该模式；可先实测后台任务遇到 ASK 时的行为，再评估是否需要显式的 never-ASK 策略。
- parked HITL 的最小持久化集合：AgentScope 只用 ToolCallState.ASKING/SUBMITTED/ALLOWED 加尾部消息配对推导 awaiting（state/_state.py:328,345,374），崩溃后仍可从 AgentState 恢复。Kiana 的 durable 恢复目前合成 failed 结果（crates/kiana-session-core/src/recovery.rs:233）；可评估跨进程待批准调用是否值得持久化，以及重复副作用的幂等边界。

**不适合迁移**：
- 事件化 HITL 续跑：Kiana 的审批是运行期 inline 询问（crates/kiana-session/src/agent_session/tool_policy.rs:592），TS 参照实现同构；改成 reply(UserConfirmResultEvent) 的停泊/续跑会改变 AgentSession 事件流与 RPC/print 模式接口，违反行为保真。
- AgentState/Pydantic 整体序列化与 middleware onion：Kiana 是单线程 LocalSet + 强类型 Rust，且已有 kiana-hooks（外部命令/HTTP）与 kiana-ext-api/kiana-extensions 扩展面；照搬会重复扩展层并引入 dyn Future 与状态克隆成本。
- 独立 state.summary + context.jsonl offload 的压缩重放：Kiana 用 SessionEntry::Compaction/branch summary 与 post-compaction recovery attachment（crates/kiana-session/src/agent_session/session_controls.rs:241；crates/kiana-compaction/src/recovery.rs:1），替换会破坏会话文件格式与跨版本恢复。

**版本 / 证据 / 许可证风险**：
- 版本新且 API 演进快：仓库为 2.0.12dev（src/agentscope/_version.py:4），README 的 2026-09/10 功能（A2A、Realtime、SOP、TeamPipeline）多为 Experimental；本条目结论只对 commit 782bd43f 负责。
- 参考是通用多智能体框架而非 coding agent：Bash/Read/Edit/Glob/Grep 只是内置工具子集，README 的 production-ready 声明没有独立 benchmark 证据；不能把其工具、RAG 或服务工作流当作 coding agent 最佳实践的直接证据。
- 测试证据有 mock 边界：压缩/权限/HITL 测试使用 MockModel/MockTool（如 tests/compress_context_test.py:111 的 RecordingStructuredMockModel），未证明真实 provider 的 count_tokens 与 generate_structured_output 在长上下文下的准确性；相关结论属 source+test，真实服务行为未验证。
- 服务与持久化未运行验证：app/storage 需要 SQL/Redis（_base.py:33 为抽象接口，_redis_storage.py:57 为 Redis 实现），按只读约束本次未启动。
- 许可证为 Apache-2.0，LICENSE 首行与 manifest 一致，源码引用无许可证障碍；但不得把参考代码复制进 Kiana。

#### harness-sdk

- **路径**：`reference_project/harness-sdk`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/strands-agents/harness-sdk.git
- **Commit**：`3d32c2269609f235bea121cc2afcb14afeefd670`（快照 2026-11-06）
- **许可证**：Apache-2.0
- **分类**：Agent Framework（架构/组合/编排）；**相关性**：medium

**是什么**：AWS Strands Agents 单体仓库：TypeScript/Python Agent SDK 与开箱即用的 harness。

**入口与调用链**：
- `reference_project/harness-sdk/harness-ts/src/agent.ts` · `createHarness`：异步装配入口：解析模型、内建工具、插件、MCP、session、memory、skills、context manager 与 interventions，最后返回一个普通 SDK Agent（:347）。
- `reference_project/harness-sdk/strands-ts/src/agent/agent.ts` · `Agent.invoke / Agent.stream`：SDK 主入口：async generator 驱动“模型流 → 工具批 → 模型”的循环，产出 AgentStreamEvent 并返回 AgentResult；invoke 只是把 stream 消费到底（invoke :1147，stream :1212）。
- `reference_project/harness-sdk/strands-ts/src/session/session-manager.ts` · `SessionManager`：以 Plugin 形式接入 agent 生命周期的会话快照管理器：InitializedEvent 恢复、MessageAddedEvent/AfterInvocationEvent 按策略保存（:124、:185-204）。

**核心机制**：
- **延迟追加（deferred append）保持历史可重入**：一个工具批次全部执行完成后，才把 assistant(toolUse) 与 user(toolResult) 成对写回 agent.messages；取消发生在工具执行前时会为每个 pending tool call 合成错误结果，执行后取消则先补 result 再以 assistant 消息收尾，因此任何中断点都不会留下无配对的 toolUse（agent.ts:1932-1944、1844-1868）。checkpoint 在 afterModel 暂停时同样不写 assistant 消息，测试断言 messages 里没有 dangling toolUse（agent.checkpoint.test.ts:84-86）。（证据：`reference_project/harness-sdk/strands-ts/src/agent/agent.ts:1932`，证据等级：source）
- **策略管线式 ContextManager + 持久 stash + retrieve_context 回读**：ContextManager 作为 Plugin 挂 BeforeModelCall/AfterModelCall：默认每次模型调用前把超过 1500 token 的 toolResult 截成 750 token 预览，在上下文利用率 85% 时摘要旧消息并保留最近 4 条，策略末尾恒追加 EmergencyTruncateStrategy；溢出重试最多 3 次（context-manager.ts:24-27、75-81、157-180）。被替换的原文写入 Stash（可落到 durable storage），并注册 retrieve_context 工具让模型按引用回读（context-manager.ts:122；retrieval-tool.ts:18）。单测覆盖 emergency truncate、策略抛错与回读（context-manager.test.ts、retrieval-tool.test.ts）。（证据：`reference_project/harness-sdk/strands-ts/src/context-manager/context-manager.ts:75`，证据等级：source）
- **SessionManager 快照保存策略（latest vs 不可变）**：SessionManager 通过 hook 接入生命周期：InitializedEvent 时 restoreSnapshot('latest')；saveLatestOn='message' 时每条 MessageAdded 都覆盖 snapshot_latest，'invocation' 时每次调用结束保存，'trigger' 时只由 snapshotTrigger 决定；trigger 命中时额外写 uuidv7 不可变快照并与 latest 双写（session-manager.ts:50、185-204、305-317、331-338）。stash 数据以 inline entries 或 external storageType 随快照保存/恢复（:350-378）。单测覆盖默认 invocation、初始化恢复与 message 策略（session-manager.test.ts:108、258、340）。（证据：`reference_project/harness-sdk/strands-ts/src/session/session-manager.ts:50`，证据等级：source）
- **Harness 装配：默认集合 + 契约提示词 + 工具名冲突前置校验**：createHarness 一次解析并装配模型、内建工具（shell/read/write/edit/web_fetch/web_search/programmatic_tool_caller/subagent）、插件、MCP 服务器、session、memory、skills、context manager 与 interventions，返回普通 Agent（agent.ts:347；defaults.ts:5-38）。装配前对 built-in/consumer/plugin/memory 四类工具做 '-'→'_' 规范化后的唯一性检查，并按来源给出修复建议（agent.ts:270-293）；测试覆盖多来源冲突与 -/_ 近似冲突（harness-ts/test/agent.test.ts:776-816）。系统提示词由模型中立的 HARNESS_CONTRACT 与消费者 instructions 拼接（prompt.ts:10-50）。（证据：`reference_project/harness-sdk/harness-ts/src/agent.ts:347`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-compaction`、`kiana-session-core`、`kiana-session`、`kiana-extensions`

**Kiana 当前状态**：Kiana 已有同问题域的完整实现：agent loop 在工具批次结束后立即把 tool result 同时写入 context.messages 与 new_messages（不是延迟追加）；会话文件是带 id/parentId 的 append-only JSONL 树，另有 leaf 指针标记当前位置；恢复时把尾部 InterruptedTurn 的悬挂 tool_call 合成为失败 tool_result；压缩用 reserve_tokens/keep_recent_tokens 阈值，并在每次 provider 请求前执行 50k token 聚合 tool-result 预算、把清除内容写入 artifact；系统提示词由结构化 section（preamble/tools/rules/docs…）构建并支持增量 diff。未找到跨 built-in/扩展/MCP 的统一工具名唯一性前置校验：扩展内同名工具后注册者覆盖、跨扩展合并时同名首次注册获胜且不报错；MCP server 名有所有权检查与 mcp_namespace（'-'→'_'）冲突检查，MCP 工具名带 mcp__<server>__ 前缀。（证据：`crates/kiana-agent-core/src/agent_loop.rs:963-967; crates/kiana-session-core/src/session_manager.rs:5-7; crates/kiana-session-core/src/session_manager.rs:875-884; crates/kiana-session-core/src/session_manager.rs:4324-4325; crates/kiana-session-core/src/recovery.rs:232-233; crates/kiana-session-core/src/recovery.rs:296-314; crates/kiana-session-core/src/recovery.rs:501; crates/kiana-session/src/agent_session/core_init.rs:72-84; crates/kiana-compaction/src/compaction.rs:323-333; crates/kiana-compaction/src/compaction.rs:1037-1046; crates/kiana-session/src/agent_session/request.rs:79-94; crates/kiana-session/src/agent_session/request.rs:270; crates/kiana-session/src/agent_session/plan_artifacts.rs:196-249; crates/kiana-compaction/src/pruning.rs:773-775; crates/kiana-resources/src/system_prompt.rs:5-12; crates/kiana-resources/src/system_prompt.rs:501-515; crates/kiana-extensions/src/runner/mod.rs:1533-1541; crates/kiana-extensions/src/loader/mod.rs:1226-1245; crates/kiana-extensions/src/loader/mod.rs:1470-1493; crates/kiana-core/src/mcp_servers.rs:805-807; crates/kiana-builtin-extensions/src/mcp/index.rs:9`）

**与 Kiana 问题的契合**：直接对应同一问题域（agent loop 历史一致性、上下文压缩、会话持久化、装配），但 Strands 没有解决 Kiana 的缺失能力：Kiana 的行为由 TypeScript 参照实现定义，采用“立即追加 + 恢复修复”而非“延迟追加”，会话格式是 append-only JSONL 树而非快照。可借鉴的是对照性设计与局部约束（如装配期工具名唯一性预检、按请求主动截断的阈值取舍），不能据此替换现有实现。

**值得研究**：
- 延迟追加不变量 vs Kiana 恢复修复：量化 crates/kiana-session-core/src/recovery.rs 中 InterruptedTurn/DegradedHistory 分支的复杂度，评估只在“会话持久化边界”保证不写悬挂 toolUse、而不改变内存事件顺序与 JSONL 字节格式的可行性。
- ContextManager 的按请求主动截断（1500 token 阈值 / 750 token 预览）+ 85% 利用率摘要 + 3 次溢出重试，与 Kiana 的 50k 聚合 tool-result 预算 + compaction 阈值策略做长会话对比，重点看工具密集会话中的上下文占用与信息损失。
- 装配期工具名唯一性预检：Strands 对 built-in/consumer/plugin/memory 统一做 '-'→'_' 规范化后查重并按来源给修复建议；Kiana 目前没有统一的跨来源工具名预检（扩展工具同名去重不报错，MCP server 名仅有 mcp_namespace 冲突检查与 mcp__<server>__ 工具前缀隔离），可研究在扩展工具 + MCP 工具合并处引入该检查的成本与兼容性。

**不适合迁移**：
- 快照式 SessionManager 不能替换 Kiana 的 append-only JSONL 树：Kiana 会话文件是跨 TS/Rust 的字节级持久化格式（CURRENT_SESSION_VERSION=3，且需要保留 raw 对象逐字回放与 v1→v3 迁移），快照模型会破坏现有格式、迁移与恢复语义。
- 延迟追加会改变可观察的消息/事件时序（工具批次完成前不产生 MessageAdded 等事件），与 Kiana 的行为保真目标（事件顺序、JSON 键序、落盘格式对齐 TS 参照实现）冲突，只能作为设计对照而不能直接移植。
- Strands 依赖 Node/TS 运行时特性（async generator、AbortSignal、Monty Python sandbox 的 native addon/WASM、S3 storage）；Kiana 是单线程 LocalSet（!Send）+ 显式 CancellationToken，且落盘/协议 JSON 必须走 kiana-json，不能照搬这些实现。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository 返回 true，只有 3d32c226 一个提交，无法追溯机制的设计演进或确认是否近期实验。
- 仓库版本为 0.0.1-development；ContextManager 标注 @experimental（context-manager.ts:59），checkpoint 亦为实验特性（agent.ts:316），默认值与阈值可能变化，不能当稳定契约。
- README 宣称 “benchmarked defaults”（README.md:77）与 “just-in-time context assembly”（harness-ts/README.md:39、harness-py/README.md:40）；仓内有基准结果报告与约 94,000 trials 的分析（site/public/embeds/strands-harness-benchmarks.html、benchmark-run-sep-17-2026.html、strands-harness-terminalbench.html；site/src/content/blog/we-ran-94000-trials-to-measure-the-cost-of-harness-choice.mdx），但未找到原始数据与可复现脚本，故仍不能独立验证；机制描述已按源码核对。
- 只审查了 TypeScript SDK（strands-ts）与 harness-ts；README 声称 Python 与 TS 同接口，但 harness-py/strands-py 未验证，跨语言行为差异未知。
- 测试未实际运行（只读任务）：agent.checkpoint.test.ts:84-86、session-manager.test.ts:108/258/340、context-manager.test.ts、retrieval-tool.test.ts、harness-ts/test/agent.test.ts:776-816 只能证明仓库存在对应断言，不能证明在当前环境通过。
- 许可证 Apache-2.0 与 LICENSE.APACHE 的 Apache License Version 2.0 文本、package.json 的 license 字段一致；NOTICE 要求保留 Amazon 版权声明。本任务不复制代码，但若未来移植实现需保留 NOTICE/归属。

#### mastra

- **路径**：`reference_project/mastra`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/mastra-ai/mastra.git
- **Commit**：`b1f91397d5eb2f34d2d7dfdba988ac286cd1ed6a`（快照 2026-11-08）
- **许可证**：Apache-2.0 + 专有（ee/ 目录另许可）
- **分类**：Agent Framework（架构/组合/编排）；**相关性**：medium

**是什么**：TypeScript AI 应用框架：Agent、图工作流、记忆、工具、MCP 与持久化执行的一体化编排层。

**入口与调用链**：
- `reference_project/mastra/packages/core/src/agent/agent.ts` · `Agent.stream (line 10932)`：公共流式入口：解析 options/内存/workspace 后进入 MastraLLMVNext.stream（llm/model/model.loop.ts:117），由 model.loop.ts:479 调用 loop()（loop/loop.ts:16），再转成 workflowLoopStream（loop/workflows/stream.ts:24）与 AgenticLoopBuilder（loop/loop-builder.ts:99）；每步经 ProcessorRunner，消息由 SaveQueueManager 落库。
- `reference_project/mastra/packages/core/src/agent/durable/create-durable-agent.ts` · `createDurableAgent (line 139)`：推荐入口：把已有 Agent 包装成 DurableAgent（durable-agent.ts:798）；其 stream/resume/recover（durable-agent.ts:3034/:3365/:4244）在开始前调用 ExecutionFence.claim（execution-fence.ts:619），用 storage generation 或 pubsub lease 保证同一 run 只有一个执行者。
- `reference_project/mastra/packages/core/src/agent/save-queue/index.ts` · `SaveQueueManager.flushMessages (line 215)`：线程消息持久化入口：每个 threadId 一条串行 Promise 队列，去抖并在最老未保存消息超过 1s 时强制 flush；tool-call-step 在工具挂起前、工具读取 thread history 前调用它（tool-call-step.ts:424/:684/:983）。

**核心机制**：
- **线程级串行 save queue（去抖、drain/restore、落盘前栅栏）**：每个 threadId 维护一条 Promise 链：enqueueSave 把新任务接在上一个任务之后，保证同一线程同一时刻只有一个 save（save-queue/index.ts:89）；batchMessages 在最早未保存消息超过 MAX_STALENESS_MS=1000ms 时立即 flush，否则用默认 100ms 去抖（:27/:42/:195/:200）；persistUnsavedMessages 先 drain 未保存消息，storage 失败时 restore 把它们重新标记为未保存（:154/:159/:171；message-list.ts:1619）；beforePersist 在真正写库前运行，拒绝则跳过保存并让本次调用失败但不毒化后续队列（save-queue.test.ts:231/:249/:262）。tool-call-step 在工具挂起前以 throwOnError 调用 flush，保证挂起事件不会先于持久化（tool-call-step.ts:424/:684），并把 flushMessages 暴露给需要读 thread history 的工具（:983）。代码没有 WAL：debounce 窗口内崩溃会丢未保存消息。（证据：`reference_project/mastra/packages/core/src/agent/save-queue/index.ts:89`，证据等级：source）
- **Run ownership lease + generation fence（多进程单执行者与陈旧写拒绝）**：ExecutionFence.claim 提供 acquire/recover/takeover 三种模式（execution-fence.ts:619）：优先使用支持 run fencing 的 workflows store（claimRunOwnership 单调递增 generation，写携带 (runId,generation,ownerId) fence，存储侧与写原子校验，冲突抛 RunFenceConflictError，storage/run-fencing.ts:45/:82/:117；inmemory.ts:314/:337/:352），否则退回 pubsub TTL lease（默认 15s TTL/5s 心跳，execution-fence.ts:1141）。每步前后 verify，失去所有权则 abort 且不再写（:917）；settle 把结束分为 owned/orphaned/superseded，分别决定是否执行终态写（:959）。leases.md:23 记录同一套思路还用于 thread lease、thread claim、evented step fence 与 background task lease（:9/:13）。README 宣称 suspend/resume 依赖 storage（README.md:27），但 AgentConfig.durable=true 只配置 resumable stream、不包装 DurableAgent（create-durable-agent.ts:105），真正所有权协调需要 createDurableAgent + workflow snapshot。（证据：`reference_project/mastra/packages/core/src/agent/durable/execution-fence.ts:619`，证据等级：source）
- **可组合 Processor 生命周期管线（上下文/护栏/记忆的统一挂载点）**：Processor 接口把一次 agent run 拆成多个可挂钩阶段：processInput、processOutputStream、processOutputResult、processInputStep、processLLMRequest、processOutputStep、processToolResult、processAPIError（processors/index.ts:637/:712/:719/:728/:740/:783/:824/:848/:864）；ProcessorRunner 按阶段串行执行并维护每个 processor 的 ProcessorState，支持 tripwire abort/retry（runner.ts:395/:1572/:1814/:2401/:2620）。processLLMRequest 的修改只作用于本次 provider 请求、不落消息（index.ts:783）。Observational Memory 是该管线的内建消费者：processInputStep 在 observation 完成后用 cleanupMessages 移除已观察消息，并把 observations 作为 system message 注入（packages/memory/src/processors/observational-memory/processor.ts:160/:193/:274；observation-turn/step.ts:378/:381；observational-memory.ts:2891），processOutputResult 触发观察（processor.ts:505）；阈值由 calculateDynamicThreshold 计算（thresholds.ts:28），getStatus 用 pendingTokens 判定 shouldBuffer/shouldObserve/shouldReflect（observational-memory.ts:3310/:3383/:3396/:3400），并在每次观察/反思时发起独立的 Observer/Reflector 模型调用（observer-runner.ts:377），不是 core 内建逻辑。README 的 context management 宣称（README.md:29）对应的是这个 @mastra/memory processor，而非 core。（证据：`reference_project/mastra/packages/core/src/processors/index.ts:637`，证据等级：source）
- **RunScope：序列化 step I/O 与不可序列化运行态分离**：事件化 workflow 的 step 输入/输出必须经 JSON 快照与 UnixSocketPubSub 传输，因此 RunScope 把 live class、闭包、AbortController、stream transport 等不可序列化对象放在按 runId 索引的类型化 key-value bag 中，永不落盘/发布（mastra/run-scope.ts:1/:39/:93）；step 工厂通过 loop/run-scope-keys.ts 的 branded symbol 读写（run-scope-keys.ts:1），workflowLoopStream 在注册后由 hydrateRunScopeFromInternal 一次性注入（loop/hydrate-run-scope.ts:37）。测试锁定 step schema 不出现 handle 键、SaveQueueManager/BackgroundTaskManager/Memory 等只存在于 RunScope（loop/workflows/serialization-invariants.test.ts:93/:116）。这是 durable 恢复能成立的前提：快照只保存可重建的 JSON 状态。（证据：`reference_project/mastra/packages/core/src/mastra/run-scope.ts:1`，证据等级：source）

**关联 Kiana 模块**：`kiana-session-core`、`kiana-agent-core`、`kiana-compaction`、`kiana-durable`

**Kiana 当前状态**：检索路径：crates/kiana-session-core/src/{session_manager,session_writer_lease}.rs、crates/kiana-agent-core/src/{agent_loop,types}.rs、crates/kiana-compaction/src/compaction.rs、crates/kiana-durable/src/session/{session,transaction}.rs、crates/kiana-hooks/src/event.rs。结论：kiana-session-core 已有 per-file flock 独占 writer lease（进程内 Arc 共享 + Mutex 串行，session_writer_lease.rs:66/:96），append_entry 在修改内存后同步写单条并 fsync（session_manager.rs:5492/:5517/:5520），没有 save queue/去抖/失败 restore；写前只用 (dev,ino,len) 身份校验（:4223/:4236），没有 generation/fence。kiana-agent-core 是直接 async 循环（agent_loop.rs:492），只有 prepare_next_turn 单钩子（:682）与 tool hooks；现有实现中未找到通用 Processor 管线（检索 crates/kiana-agent-core/src 全部 *.rs 与 crates/kiana-hooks/src/event.rs:12，只有 10 个事件 hook）。kiana-compaction 是阈值触发的一次性切点+摘要（compaction.rs:2360/:2522），设置只有 reserve_tokens/keep_recent_tokens（:319），没有观察/反思双模型循环。kiana-durable 的 Session 已有 FIFO 变更线把提交串行（session/session.rs:510/:622/:970），但其对象是 JSON 文档，AgentContext/AgentTool 明确不可序列化、需要落盘时先转 Message（kiana-agent-core/src/types.rs:478）；没有 RunScope 式的 run 级不可序列化状态袋。（证据：`crates/kiana-session-core/src/session_writer_lease.rs:66; crates/kiana-session-core/src/session_manager.rs:5492; crates/kiana-agent-core/src/agent_loop.rs:682; crates/kiana-compaction/src/compaction.rs:2360; crates/kiana-durable/src/session/session.rs:510`）

**与 Kiana 问题的契合**：M1 与 Kiana 当前 ADR-002 的会话写一致性问题最贴近：Kiana 的同步 append+fsync+flock 已覆盖单写者，但“先改内存再落盘、失败不回滚”与 mastra 的 drain/restore、beforePersist 语义形成直接对照，可作为 persist_last_entry 失败路径的决策输入。M2 的 generation fence 解决的是多进程/多 worker 接管后的陈旧写；Kiana 现在用 flock fail-closed，根本不会发生 takeover，因此不是当前问题；只有在 session/Work 元数据迁到 kiana-durable 存储或远端 env 时才 relevant。M3/M4 面向 durable workflow 与可组合上下文，Kiana 单线程 LocalSet、固定 TS 保真 loop 且没有 mid-run 快照，直接迁移会引入第二套 runtime/processor 扩展面，属于低优先级。总体：参考解决的是“分布式 agent 平台”的问题，不是 Kiana 当前产品闭环；只有写入顺序/失败恢复与所有权分级两点值得进入 ADR 比较。

**值得研究**：
- 对照 SaveQueueManager 的 drain/restore 与 beforePersist（save-queue/index.ts:154/:231/:249），检查 SessionManager::persist_last_entry 在内存已 push、写盘失败时是否需要回滚或标记未持久化（session_manager.rs:5492/:5517/:5520），并设计崩溃窗口测试。
- 比较 flock fail-closed 与 TTL lease + generation fence 的故障模型（leases.md:23；execution-fence.ts:619），明确 Kiana 若把会话/Work 元数据放到 kiana-durable 或远端 env，是继续依赖本机内核锁，还是需要 generation 拒绝旧写；需覆盖接管后旧执行器迟到写的测试。
- 以 Processor 阶段清单（processors/index.ts:637/:740/:783/:824）为检查表，盘点 kiana-agent-core 目前散落在 prepare_next_turn/tool hooks/agent_session 的上下文注入点（agent_loop.rs:682；agent_session/agent_events.rs:134），在保真约束下评估是否只抽取内部 phase enum 而不引入可插拔 processor。

**不适合迁移**：
- 多进程 lease 家族依赖 pubsub/storage（Redis/UnixSocket 等）与时钟/续租循环；Kiana 单线程 LocalSet + 本机 flock 已覆盖单写者，直接引入 TTL 租约只会增加时钟偏斜、心跳任务与第二套协调层。
- 通用 Processor 管线会与 kiana-hooks 的事件模型和固定 agent loop 形成两套扩展面；行为保真要求事件顺序/错误文案稳定，新增可插拔阶段会扩大需要跨实现验证的面。
- Observational Memory 在阈值触发时做额外的 Observer/Reflector 模型调用并改写 system message、替换已观察消息（observer-runner.ts:377；processor.ts:274/:442），与 Kiana 对 TS 参照实现的 prompt 形状和成本模型保真目标冲突，且 !Send LocalSet 下后台模型调用需要额外调度。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository=true，无法核对文件历史/作者/引入 commit；所有结论只对应 manifest commit b1f91397d5eb2f34d2d7dfdba988ac286cd1ed6a 的 2026-11-08 快照。
- 许可证：核心是 Apache-2.0，但 ee/ 为 Mastra Enterprise License（ee/LICENSE 首行 'MASTRA ENTERPRISE EDITION LICENSE'，source-available、禁止生产使用与再分发）；本次引用的文件均不在 ee/，但后续若研究 auth/agent-builder/editor 的 ee 实现需单独判断。
- README 与实现有差距：README.md:27 称 storage 记住执行状态、可无限期 resume；代码里 AgentConfig.durable=true 仅配置 resumable stream，不包装 DurableAgent（create-durable-agent.ts:105），且 loop snapshot 只持久化 pending/paused/suspended（loop-builder.ts:329）。
- save queue 不是 WAL：去抖默认 100ms、最老未保存消息超过 1000ms 才强制 flush（save-queue/index.ts:27/:42/:195），崩溃窗口内未保存消息可能丢失；drain/restore 只在内存中恢复。
- 测试证据：save-queue.test.ts:74 证明同线程 save 最大并发=1、:249/:262 证明 beforePersist 拒绝不落库且不毒化后续队列；execution-fence.test.ts:45/:99/:178 证明 acquire 冲突、SUPERSEDED、settle=owned 分类；OM long-session.test.ts:303、mid-loop-observation.test.ts:206、lifecycle-safety.test.ts:216 证明阈值触发与并发 head 提交。这些是单元/内存集成测试，不覆盖真实 Redis/Postgres 的时钟偏斜与网络分区。
- 版本新且为 alpha（@mastra/core 1.83.0-alpha.1，package.json:3），API/行为仍在变动；部分能力依赖 e2e/集成测试而非类型约束，行号会随版本漂移。
- 与现有模块重叠：M1/M2 直接照搬会与 kiana-session-core 的 writer lease、kiana-durable 的 FIFO 变更线（session/session.rs:510/:970）形成第三套写协调层；M3/M4 会与 kiana-hooks、agent loop 的 prepare_next_turn 重叠。

#### mcp-agent

- **路径**：`reference_project/mcp-agent`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/lastmile-ai/mcp-agent.git
- **Commit**：`f62d849350816588b1c6294e7914bbe4d8b84072`（快照 2026-01-25）
- **许可证**：Apache-2.0
- **分类**：Agent Framework（架构/组合/编排）；**相关性**：low

**是什么**：基于 MCP 的可组合 Agent 框架：MCP 连接运行时、Augmented LLM、工作流模式与 Temporal 持久执行。

**入口与调用链**：
- `reference_project/mcp-agent/src/mcp_agent/app.py` · `MCPApp.initialize / MCPApp.run (app.py:282,564)`：应用生命周期入口：initialize_context 构建共享 Context（config、ServerRegistry、Executor、TokenCounter、workflow/task/signal registry），注册全局 workflow task；run() 在进入时 push token 根节点、退出时 pop 并 cleanup。
- `reference_project/mcp-agent/src/mcp_agent/agents/agent.py` · `Agent.initialize / Agent.call_tool (agent.py:260,1072)`：Agent 初始化经 executor 执行 initialize_aggregator_task，由 AgentTasks 按 agent 名创建/复用 MCPAggregator（agent.py:1290-1345、1399）；call_tool 先处理 human_input 与本地 function tool，其余经 executor.execute → call_tool_task → MCPAggregator.call_tool 走持久或临时连接。
- `reference_project/mcp-agent/src/mcp_agent/executor/temporal/__init__.py` · `TemporalExecutor.execute (temporal/__init__.py:240)`：durable 执行入口：仅在 Temporal workflow 上下文内可用；带 is_workflow_task/activity_name 元数据的方法经 context.task_registry 找到 activity，再 workflow.execute_activity 并应用 schedule_to_close_timeout/retry_policy（:185-236）。

**核心机制**：
- **MCP 持久连接生命周期与健康重建**：每个服务器一个 ServerConnection：initialize_session 调 session.initialize() 后置 initialized Event（mcp_connection_manager.py:124-139）；_server_lifecycle_task 在共享 anyio TaskGroup 中持有 transport/session，直到 shutdown Event 被设置（:173-229）。get_server 以 is_healthy()（session 非空且未置 _error，:98-100）为门：健康则复用；不健康则从 running_servers 移除、request_shutdown 并重建（:570-587），随后等待 initialized，失败抛 ServerInitializationError（:589-597）。MCPAggregator 在 Context 上按引用计数共享单个 MCPConnectionManager（mcp_aggregator.py:170-195），最后一个 aggregator close 时才 disconnect_all（:218-270）。reset_error_state（mcp_connection_manager.py:102）在 src 与 tests 中均无调用，_error 置位后不会原地清除；恢复实际依赖 get_server 丢弃旧连接并新建 ServerConnection，该重建路径有测试覆盖（tests/mcp/test_mcp_connection_manager.py:106-123）。所有权上存在两个 manager 实例：ServerRegistry 自建的 connection_manager（mcp_server_registry.py:99）只被 gen_client 的 connect()/disconnect() 引用（gen_client.py:77,99,103），而这两个辅助函数在仓库内没有调用者（作为公开函数仍可能被下游导入）；MCPAggregator 实际使用的是 Context 上另建的 manager。因此可确认的问题是 manager 实例分散、registry 自带实例在本仓库内无调用路径，而不是运行时错误恢复缺失。（证据：`reference_project/mcp-agent/src/mcp_agent/mcp/mcp_connection_manager.py:555-599; reference_project/mcp-agent/src/mcp_agent/mcp/mcp_connection_manager.py:98-107,124-139,173-229; reference_project/mcp-agent/src/mcp_agent/mcp/mcp_aggregator.py:170-195,218-270; reference_project/mcp-agent/src/mcp_agent/mcp/gen_client.py:77,99,103; reference_project/mcp-agent/src/mcp_agent/mcp/mcp_server_registry.py:99; reference_project/mcp-agent/tests/mcp/test_mcp_connection_manager.py:106-123`，证据等级：source）
- **多服务器能力聚合、命名空间与工具过滤**：load_server 把每个服务器的 tool/prompt/resource 以 f"{server}{SEP}{name}" 写入三张索引，SEP 是单下划线 '_'（:45）；call_tool 先用最长 server 前缀拆分名称（:1184-1191），失败再按原名跨服务器搜索。加载时按服务器配置的 allowed_tools 过滤（:352-363），单次 LLM 调用还可传 tool_filter（agent.py:493；:463-477）。测试覆盖重名工具（tests/mcp/test_mcp_aggregator.py:728）与 allowed_tools 过滤（:916），但没有覆盖 server 名或工具名自身含 '_' 的解析边界：单下划线命名只能靠最长前缀试探，歧义无法从名字本身消除。（证据：`reference_project/mcp-agent/src/mcp_agent/mcp/mcp_aggregator.py:370; reference_project/mcp-agent/src/mcp_agent/mcp/mcp_aggregator.py:45,352-363,1184-1191; reference_project/mcp-agent/tests/mcp/test_mcp_aggregator.py:728,916`，证据等级：source）
- **可切换执行引擎与 workflow/activity 装饰器（Temporal 持久执行）**：Executor ABC 统一 execute/execute_many/execute_streaming/signal/wait_for_signal（executor.py:53-243）；AsyncioExecutor 用 asyncio.gather 执行并把异常作为返回值；TemporalExecutor 在 workflow.in_workflow() 外直接 raise（temporal/__init__.py:240-252），workflow 内把带 execution_metadata['activity_name'] 的 workflow_task 经 context.task_registry 取到 activity，再 workflow.execute_activity 并应用 schedule_to_close/retry_policy（:185-236）。app.workflow/workflow_task 按 config.execution_engine 从 DecoratorRegistry 选 temporal 或 asyncio 装饰器（app.py:589,1219；decorator_registry.py:189-214），configure_executor 在 core/context.py:424-441 决定后端。README 宣称“without any API changes”，但 Temporal 路径要求 workflow 上下文、可序列化负载与预先注册的 activity，并非零成本切换。（证据：`reference_project/mcp-agent/src/mcp_agent/executor/temporal/__init__.py:77; reference_project/mcp-agent/src/mcp_agent/executor/executor.py:53-243; reference_project/mcp-agent/src/mcp_agent/executor/decorator_registry.py:189-214; reference_project/mcp-agent/src/mcp_agent/core/context.py:424-445`，证据等级：source）
- **服务端发起的 sampling/elicitation 与人工审批**：MCPAgentClientSession 构造 ClientSession 时注入 sampling_callback/elicitation_callback（mcp_agent_client_session.py:105-126）。sampling 优先把 sampling/createMessage 转发给 context.upstream_session 原样透传；无 upstream 时走 SamplingHandler：先 human_input_handler 审批请求，再用本地 LLM 生成，最后再次审批响应，拒绝/失败都映射为 ErrorData（sampling_handler.py:100-143）。elicitation 同样优先 upstream，否则调用 context.elicitation_handler 并携带 server_name，decline/cancel/超时分别处理（mcp_agent_client_session.py:366-432）。这是 README“Advanced: Sampling/Elicitation”宣称的代码对应物，但 MCP sampling handler 没有专门测试，且无 human_input_handler 时请求会被自动放行（sampling_handler.py:148-149）。（证据：`reference_project/mcp-agent/src/mcp_agent/mcp/sampling_handler.py:121; reference_project/mcp-agent/src/mcp_agent/mcp/mcp_agent_client_session.py:340-432`，证据等级：source）

**关联 Kiana 模块**：`kiana-mcp`、`kiana-builtin-extensions`、`kiana-agent-core`、`kiana-durable`

**Kiana 当前状态**：Kiana 的 MCP 客户端与生命周期已完整实现：McpClient 是 Idle→Connecting→Connected→Closed 状态机（Closed 不可重连），McpServerConnection 维护 connecting/connected/disconnected/needs-auth/failed/closed 六态、单飞 open、按需重连与瞬态重试，工具以 mcp__<server>__<tool> 注册并清洗/哈希去重；kiana-mcp 只承担客户端角色，spec 明确不支持 sampling 与服务端实现。Kiana 的 agent loop 已有 loop guard/budget/顺序或并行工具调用，kiana-durable 用任务记录与 checkpoint 做崩溃恢复，token/成本由 AgentRunSummary 汇总；mcp-agent 的 aggregator/connection manager/executor/token tree 在 Kiana 没有对应需求或已有等价物。（证据：`crates/kiana-mcp/src/lib.rs:36; crates/kiana-builtin-extensions/src/mcp/runtime.rs:134-147,1360,1413; crates/kiana-builtin-extensions/src/mcp/index.rs:147; crates/kiana-builtin-extensions/src/mcp/tools.rs:309-330; crates/kiana-builtin-extensions/tests/mcp_connections.rs:338; crates/kiana-agent-core/src/agent_loop.rs:492,1871; crates/kiana-agent-core/src/budget.rs:110-117; crates/kiana-agent-core/src/run_collector.rs:258; crates/kiana-durable/src/lib.rs:9-27; spec/telemetry-mcp.md:138`）

**与 Kiana 问题的契合**：无直接对应。mcp-agent 的 MCPAggregator/连接管理器与 Kiana 的会话级 MCP registry + McpServerConnection 解决同一问题，但 Kiana 已按 TS 行为保真重写且测试更细（断线重连、session 过期重试、瞬态 HTTP 重试、关闭中断）；其 Temporal 执行模型会与 kiana-durable 的 WorkStore/checkpoint 形成两套持久运行时；MCP server 角色与 sampling 是 Kiana spec 明确不做的范围（spec/telemetry-mcp.md:138、crates/kiana-mcp/src/lib.rs:36）。只有命名空间歧义、崩溃侧效应去重、成本归属三个边界值得做对照研究，不构成引入新架构的理由。

**值得研究**：
- 能力命名歧义边界：mcp-agent 用 SEP='_' + 最长前缀拆分（mcp_aggregator.py:45,1184-1191），Kiana 用 ^mcp__(.+?)__(.+)$ 且工具名清洗后可能碰撞（crates/kiana-builtin-extensions/src/mcp/index.rs:147、tools.rs:309-330）。构造 server 名/工具名含 '__'、'-'、非 ASCII 与超长名字的用例，验证两套命名与 Kiana 的哈希去重是否会把不同 (server, tool) 解析成同名工具，或把同一工具解析到错误服务器。
- 崩溃窗口与重复副作用：mcp-agent 把工具/模型调用建模为 Temporal activity，靠 workflow 重放 + retry_policy 保证至少一次执行（temporal/__init__.py:185-236），但自身没有显式幂等键；Kiana 的 WorkStore 把记录提前到运行前写 running、终态 CAS 写 terminal（crates/kiana-session/src/subagent/work_store.rs:1-12），用于重启 sweep。对照“副作用已发生但记录未落盘”的窗口，评估 Kiana 的 sweep 是否可能重复执行工具，以及是否需要参考实现的 activity 幂等/去重约束。
- 层级成本归属：TokenCounter 用 ContextVar 保存每个并发任务的 scope 栈、共享全局 TokenNode 树，并测试 10 个并发 workflow/agent 的路径隔离（token_counter.py:460-482,95-350；tests/tracing/test_token_counter_concurrency.py:10-73）。对照 Kiana 的 AgentRunSummary 与子代理 usage 汇总（crates/kiana-agent-core/src/run_collector.rs:258、crates/kiana-session/src/subagent/result.rs:97-165），检查并发子代理与 codemode 嵌套调用的成本是否都能归到正确的父子节点，还是只有 per-run 汇总。

**不适合迁移**：
- Temporal 依赖与执行模型：需要外部 Temporal 服务与 Python SDK 的 workflow sandbox/确定性重放，activity 负载必须可序列化；Kiana 单线程 LocalSet 上的 kiana-durable 已用本地任务记录 + checkpoint 承担持久恢复，引入第二套 runtime 会重复状态拥有者并违反最小依赖原则。
- anyio TaskGroup 的跨线程/跨事件循环关闭协调（mcp_connection_manager.py:232-399）：这是 Python asyncio 多线程调用场景的补丁；Kiana 是单线程 LocalSet，关闭语义由 CancellationToken 显式传递，照搬只会增加无意义的状态分支。
- SEP='_' 的命名空间：与 Kiana 既有 mcp__<server>__<tool> 公开契约冲突，且更容易与 server/工具名中的下划线混淆；迁移会改变已注册工具名，破坏行为保真。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository=true，仅 1 个 commit（f62d849，2026-01-25），无法用 history/blame 核对设计演进；快照距 2026-11-10 约 289 天，pyproject 版本 0.2.6，可能落后上游。
- 测试覆盖不均：连接管理器的初始化失败用例在 tests/mcp/test_mcp_connection_manager.py:126-148 被整段注释（TODO）；test_connection_manager_lifecycle.py:13 只验证空 registry 下 enter/exit 不挂起；并发测试只验证 close 不挂起，不证明真实服务器重连；ServerConnection.reset_error_state（mcp_connection_manager.py:102）在 src 与 tests 中均无调用。MCP sampling handler 没有专门测试，elicitation 只有 human_input 层的用例。
- 所有权/默认值不一致：MCPAggregator 的 connection_persistence 类属性默认 False（mcp_aggregator.py:91）、构造器默认 True（:107）、create 默认 False（:279），Agent 默认 True（agent.py:93）；ServerRegistry 自建 connection_manager（mcp_server_registry.py:99），但只被 gen_client 的 connect()/disconnect() 引用（gen_client.py:77,99,103），这两个函数在仓库内无调用者，MCPAggregator 实际使用 Context 上另建的 manager；Context 上的 refcount/manager 用 hasattr 动态属性（mcp_aggregator.py:170-195），不是稳定契约。
- 文档与实现差异：README 宣称 Full MCP support 与 Temporal 'without any API changes'；代码显示 sampling 依赖 human_input_handler/upstream_session（sampling_handler.py:148,177），TemporalExecutor 在 workflow 外直接 raise（temporal/__init__.py:250-252），且 activity 必须预先注册。
- 未执行验证：Temporal/openai/anthropic 等均为 optional extras，本任务也禁止运行参考仓库脚本；本条目全部为源码与测试文件阅读，未运行其测试，结果不能当作运行时行为已验证。
- 许可证：LICENSE 首行为 'Apache License Version 2.0, January 2004'，pyproject classifier 为 'Apache Software License'，判断无误、无 copyleft 限制；但参考代码为 Python，直接复制到 Rust 不适用，本条目只用于机制研究。

#### pydantic-ai

- **路径**：`reference_project/pydantic-ai`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/pydantic/pydantic-ai.git
- **Commit**：`a355f7a80ebcafeea1baa21b005fd91bcd13f58c`（快照 2026-11-08）
- **许可证**：MIT
- **分类**：Agent Framework（架构/组合/编排）；**相关性**：low

**是什么**：Python 类型化 agent 框架：capability 组合、图化 agent 循环与引擎无关 durable execution

**入口与调用链**：
- `reference_project/pydantic-ai/pydantic_ai_slim/pydantic_ai/agent/__init__.py` · `Agent.iter`：公开运行入口（async context manager）：构造 AgentRun 并按节点迭代 agent graph；run/run_sync/run_stream 都建立在它之上（:1481）。
- `reference_project/pydantic-ai/pydantic_ai_slim/pydantic_ai/capabilities/abstract.py` · `AbstractCapability`：扩展入口：capability 可贡献 instructions/tools/toolsets/model settings，并实现 run/node/model-request/tool-validate/tool-execute/output-validate 的 before/wrap/on-error 钩子（:204）。
- `reference_project/pydantic-ai/pydantic_ai_slim/pydantic_ai/durable_exec/_base.py` · `BaseDurabilityCapability`：durable 引擎入口：把 model request、compact messages、tool call、workspace call 等语义操作绑定到 DurableOperationBackend（:332）。

**核心机制**：
- **capability 组合与中间件钩子链**：AbstractCapability 是单一组合原语，可同时贡献 instructions/tools/toolsets/model settings 与生命周期钩子；CombinedCapability 在 __normalize_capabilities 中摊平嵌套分组后，对 _dispatch 调用 sort_capabilities：按 position（outermost/innermost 分层）与 wraps/wrapped_by（相对顺序）约束用 graphlib.TopologicalSorter 拓扑排序；requires 只校验所需类型存在于链中、不产生排序边，未受约束节点以用户顺序为 tiebreaker。钩子随后按 middleware 语义折叠，_dispatch 中第一个 capability 包在最外层（wrap_model_request 以 reversed(_dispatch) 逐层包装）。ToolManager 用 wrap_tool_execute 包裹 before→execute→on_error→after 的完整工具生命周期；harness 的 Coder 本身就是 FileSystem/Shell/RepoContext/SubAgents/ClearToolResults/ToolOutputLimits 等 capability 的组合（src/pydantic_ai_harness/pydantic_ai_harness/coder/_capability.py:133-263）。（证据：`reference_project/pydantic-ai/pydantic_ai_slim/pydantic_ai/capabilities/combined.py:179-200（__normalize_capabilities 摊平分组并调用 sort_capabilities）；reference_project/pydantic-ai/pydantic_ai_slim/pydantic_ai/capabilities/combined.py:777-788（wrap_model_request 反向迭代折叠钩子链，首位最外层）；reference_project/pydantic-ai/pydantic_ai_slim/pydantic_ai/capabilities/_ordering.py:17-125（TopologicalSorter：position 层级边、wraps/wrapped_by 相对边，requires 在 39-53 仅校验存在）；reference_project/pydantic-ai/pydantic_ai_slim/pydantic_ai/capabilities/abstract.py:159-200（CapabilityOrdering：middleware 语义、requires 无排序含义）；reference_project/pydantic-ai/pydantic_ai_slim/pydantic_ai/tool_manager.py:733-781（wrap_tool_execute 包裹完整工具生命周期）；reference_project/pydantic-ai/src/pydantic_ai_harness/pydantic_ai_harness/coder/_capability.py:133-263（Coder 的 capability 组合清单）`，证据等级：source）
- **引擎无关的 durable 操作日志**：BaseDurabilityCapability 把 model request、compact messages、tool call、workspace call 等语义操作声明为 DurableOperation，携带稳定 operation_id、parameter_transport、cache_identity、result_codec 与 config_role；DurableOperationBackend 只实现 bind/register，Temporal/DBOS/Prefect 复用同一套操作集合（_base.py:1751-1807）。持久化操作名与 Python 类名解耦，重构前要求用测试 pin 住完整名称集合，避免在途执行无法重放。（证据：`reference_project/pydantic-ai/pydantic_ai_slim/pydantic_ai/durable_exec/_operation.py:307-327`，证据等级：source）
- **分层、prompt-cache 友好的压缩 capability**：ClearToolResults 原地清空旧 tool result 内容但保留 tool-call/return 配对与最近 keep_pairs 对；min_clear_tokens 在回收过小时放弃改写以保护 provider prompt cache；max_fraction 按请求所用模型的 context window 解析；压缩结果写回 ctx.messages，成为后续请求的持久历史。TieredCompaction 按 cheap→expensive 顺序执行各层，每层后重新测量，达到 target 即停（compaction/_tiered_compaction.py:29-110）。（证据：`reference_project/pydantic-ai/src/pydantic_ai_harness/pydantic_ai_harness/compaction/_clear_tool_results.py:130-190`，证据等级：source）
- **durable 重放与操作名兼容性测试**：Temporal Replayer 用旧 history 重放同一 workflow，验证稳定 run_id/operation 名不重复副作用（tests/durable_exec/temporal/test_durability.py:1843-1878）；test_durable_exec_compat.py 用固定集合 pin 住 journal/prefect/dbos/render/temporal 的完整 operation 名称矩阵（:408-620），名称漂移即失败；compaction 测试覆盖 tool pair 保留、token 边界与 no-shrink。（证据：`reference_project/pydantic-ai/tests/durable_exec/temporal/test_durability.py:1843`，证据等级：test）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-compaction`、`kiana-durable`、`kiana-ext-api`

**Kiana 当前状态**：Kiana 已有对应能力但形态不同：agent loop 有 Sequential/Parallel 工具批次与批次 terminate（crates/kiana-agent-core/src/types.rs:341-356、agent_loop.rs:1879-1900），压缩有 tool-result 原地 pruning、usage 锚点估算与 no-op 冷却门控（pruning.rs:1-31、compaction.rs:352-367、gate.rs:1-27），durable 有 codemode journal/replay 与会话级 JSONL durable store（codemode.rs:14-56、durable_store.rs:1-15），并且已有工具 exposure/deferred 与 tool_search（kiana-ext-api/src/tool_types.rs:66-83、kiana-builtin-extensions/src/index.rs:89）。现有实现中未找到 capability 式有序 middleware 组合原语：只有固定单回调 before/afterToolCall、prepareRequest 等（kiana-agent-core/src/agent.rs:510-515、types.rs:1060-1068）与 kiana-ext-api 事件派发/kiana-hooks 外部脚本；检索路径 crates/kiana-agent-core/src、crates/kiana-ext-api/src、crates/kiana-hooks/src、crates/kiana-session/src。（证据：`crates/kiana-agent-core/src/agent_loop.rs:1879-1900、crates/kiana-compaction/src/pruning.rs:1-31、crates/kiana-durable/src/codemode/codemode.rs:14-56、crates/kiana-ext-api/src/events.rs:2983、crates/kiana-session/src/agent_session/hooks.rs:102`）

**与 Kiana 问题的契合**：无直接对应：pydantic-ai 是通用 Python agent 框架，其四类机制在 Kiana 均已有行为保真实现（工具调度、压缩、durable journal、工具搜索/exposure），直接移植会形成第二套扩展协议与调度层。唯一有架构参考价值的是 capability 的单一组合原语与排序语义，但 Kiana 的横切顺序是 TS 参照的硬性契约（crates/kiana-session/src/agent_session/hooks.rs:102、crates/kiana-session/src/agent_session/tool_policy.rs:11 明确 hook 改写→扩展 tool_call→权限判断的固定顺序），引入可重排 capability 层会与行为保真目标冲突；当前也没有证据表明该顺序是必须解决的阻塞问题。因此判为低相关，仅作架构对照研究。

**值得研究**：
- capability 排序语义（requires/wraps/outermost/innermost + 拓扑排序 + 第一个最外层）与 Kiana 固定顺序契约（agent_session/hooks.rs:102、agent_session/tool_policy.rs:11）的冲突边界：只做只读映射，验证是否任何横切关注点确实无法用现有固定阶段表达。
- durable operation 的命名契约：持久化身份与实现类名解耦、用测试 pin 完整名称矩阵，评估该契约是否适用于 kiana-durable 的 doc key（如 kiana.codemode.journal 与 kiana.* 任务作用域文档）的版本演进。
- ClearToolResults 的批量触发（从上次清除点起算）与 min_clear_tokens 缓存成本阈值，对照 kiana-compaction 的 pruning/gate，核查是否存在 no-op 边缘反复改写历史、破坏 prompt cache 的场景。

**不适合迁移**：
- Python anyio + Temporal/DBOS/Prefect 后端抽象依赖 Python 运行时与工作流引擎；Kiana 是 !Send 单线程 LocalSet + CancellationToken，直接移植会引入重复 Runtime/调度层。
- capability 会成为新的扩展注册面，与行为保真的 kiana-ext-api 41 个事件 + kiana-hooks 外部脚本重复；不应在 TS 参照协议之外另造一套扩展协议。
- pydantic-ai 的 Coder 只是通用框架上的组合示例，其文件/Shell 工具语义、错误文案与默认值不是 Kiana 的 TS 参照实现，不能作为行为对齐依据。

**版本 / 证据 / 许可证风险**：
- 证据仅覆盖 commit a355f7a（2026-11-08，已用 git rev-parse 核对）；README 宣称的 2.x/2.60 durable 兼容行为迭代快，结论可能随版本失效。
- 未运行任何参考仓库测试（只读、禁网）；durable 结论来自源码与测试文件静态阅读，Temporal/DBOS/Prefect 的实际重放行为未在本机验证。
- compaction 等 harness 能力位于独立包 src/pydantic_ai_harness，不在 pydantic_ai_slim 主包；README 的 harness 宣称与主包实现需分开看待。
- 许可证为 MIT，与 LICENSE 首行 'The MIT License (MIT)'（Copyright Pydantic Services Inc. 2024 to present）一致，无 copyleft 限制；但仍不得把参考代码复制进 Kiana，本任务只产出索引。
- 与 Kiana 现有模块重复风险高：工具调度（kiana-agent-core）、压缩（kiana-compaction）、durable journal（kiana-durable/codemode）、工具搜索（kiana-builtin-extensions/tool_search）均已有实现，照搬会形成第三套机制。

<a id="repo-cat-2"></a>
### 分布式系统与持久执行

#### actix

- **路径**：`reference_project/actix`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/actix/actix.git
- **Commit**：`794b29da357dd2bc2d9fa100dea063704f409323`（快照 2026-11-08）
- **许可证**：Apache-2.0 OR MIT
- **分类**：分布式系统与持久执行；**相关性**：low

**是什么**：Rust 的进程内 actor 框架：类型化消息、邮箱背压与监督重启（非分布式、无持久恢复）。

**入口与调用链**：
- `reference_project/actix/actix/src/actor.rs` · `Actor::start / Context::run`：创建 Context（内含 Mailbox 与 ContextParts），Context::run（context.rs:145-150）生成 ContextFut 并 spawn，返回 Addr；这是 actor 生命周期的起点。
- `reference_project/actix/actix/src/address/mod.rs` · `Addr::send / MsgRequest::poll`：类型化消息入口：AddressSender::send 打包 Envelope 入队并返回携带 oneshot 的 Request；满队列时 Request 在后续 poll 重试，关闭时映射为 MailboxError::Closed。
- `reference_project/actix/actix/src/supervisor.rs` · `Supervisor::start / Supervisor::poll`：监督入口：Supervisor 持有 ContextFut；actor 停止后循环调用 ContextFut::restart，直到 mailbox 不再有连接的地址。

**核心机制**：
- **类型化消息链：Addr → Envelope → Handler → oneshot**：Addr::send 经 AddressSender::send 检查容量并创建 oneshot，再由 ToEnvelope::pack 包成 Box<dyn EnvelopeProxy<A> + Send> 推入 MPSC；ContextFut::poll 调用 Mailbox::poll，逐条执行 EnvelopeProxy::handle → Handler<M>::handle → MessageResponse::handle 把结果写回 oneshot；Request future 轮询 oneshot，可选 timeout。状态拥有者是 ContextFut（act、ctx、mailbox、wait/items）。错误边界：SendError::{Full,Closed} 与 MailboxError::{Closed,Timeout}。（证据：`reference_project/actix/actix/src/address/envelope.rs:68-85`，证据等级：source）
- **软背压 mailbox：容量只挂起发送任务，不是硬队列上界**：DEFAULT_CAPACITY=16（mailbox.rs:11）；AddressSender::send/try_send 在 num_messages>=buffer 时 park 当前发送任务，但消息仍然入队；receiver 每 pop 一条就 unpark 一个 sender（channel.rs:758-793）。Addr::do_send 明确忽略满队列、无条件入队（address/mod.rs:96-108）。因此容量是发送方的调度/背压信号，不是内存上界；try_send 会返回 SendError::Full，send 则把重试推迟到 Request::poll（address/message.rs:75-83）。（证据：`reference_project/actix/actix/src/address/channel.rs:306-390`，证据等级：source）
- **单次 poll 的 256 条消息上限与主动让出**：Mailbox::poll 最多处理 MAX_MESSAGES_PER_POLL=256 条；达到上限后 task.waker().wake_by_ref() 并返回，剩余消息留到下一轮，避免持续满队列饿死定时器、通知与 actor 终止；mailbox_assert feature 下改为 panic。单测（mailbox.rs:163-189）用容量 0 推入 266 条，断言首轮恰好处理 256 条且 waker 被唤醒一次，第二轮处理剩余 10 条。（证据：`reference_project/actix/actix/src/mailbox.rs:92-117`，证据等级：source）
- **Supervisor 生命周期重启：不重建 actor、不恢复在途消息**：ContextFut::poll 在 actor 停止时返回 Ready；Supervisor::poll 若 mailbox 仍 connected 就调用 ContextFut::restart：清空 wait/items、把 flags 重置为 RUNNING（下次 poll 重新触发 started，见 ContextParts::restart context_impl.rs:176-186）、调用 Supervised::restarting；actor 字段本身保留。地址全部断开时 restart 返回 false，supervisor 结束。文档明确在途消息不可恢复，发送方收到 Err(Cancelled)（supervisor.rs:30-32）。（证据：`reference_project/actix/actix/src/context_impl.rs:285-308`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-core`、`kiana-durable`、`kiana-ai`

**Kiana 当前状态**：Actor/Mailbox 机制：现有实现中未找到（检索过 crates/kiana-core/src、crates/kiana-agent-core/src、crates/kiana-durable/src，grep -w 'actor|Actor|mailbox' 无命中；supervisor 仅见于 kiana-rpc-print 对子进程的后台任务）。现有对应物：Agent 的 steering/follow-up FIFO 队列（QueueMode::All/OneAtATime，无地址与背压）、core 的进程级同步 EventBus（字符串 channel）、durable 调度器的持久重启（running→pending、restarts+1、保留 checkpoint），以及 kiana-ai EventStream 的“有界 mpsc 交接 + 无上限内部队列”。此外 docs/adr/work-orchestration.md:624 已把 Actix 作为运行时 skip（需要第二套 System/Arbiter，等于第二套运行时）。（证据：`crates/kiana-agent-core/src/agent.rs:594-632; crates/kiana-core/src/event_bus.rs:62-73; crates/kiana-durable/src/harness/scheduler.rs:1188-1199; crates/kiana-ai/src/event_stream.rs:60-62,419; crates/kiana-rpc-print/src/rpc_client.rs:16-20; docs/adr/work-orchestration.md:624,640`）

**与 Kiana 问题的契合**：无直接对应，relevance=low。Actix 解决的是进程内 actor 并发、消息路由与局部失败后的生命周期重启；Kiana 的真实问题（单线程 LocalSet、!Send 会话状态、CancellationToken 取消、会话持久恢复、事件顺序与 TS 行为保真）已有 EventBus、Agent 队列与 durable scheduler 覆盖，且 docs/adr/work-orchestration.md:624,640 已判定引入 Actix 运行时等于第二套运行时并明确 skip。可研究的只剩两个局部机制：单轮批量处理上限，以及 restart 时哪些状态被清空/保留的边界；它们只能作为审计与对照证据，不能作为新增 actor 层的理由。

**值得研究**：
- 单次 poll 处理 256 条后主动 wake_by_ref 让出（actix/src/mailbox.rs:15,92-117，单测 mailbox.rs:163-189）：据此审查 Kiana PendingMessageQueue 的 QueueMode::All（crates/kiana-agent-core/src/agent.rs:617-630）与 EventBus 同步 emit（crates/kiana-core/src/event_bus.rs:68）是否存在单轮无界处理、饿死 LocalSet 定时器或取消信号的场景；先测量实际队列长度与单轮耗时，再决定是否需要上限，且任何改动受 TS 行为保真约束。
- Supervisor restart 的状态边界（actix/src/context_impl.rs:285-308，actix/tests/test_supervisor.rs:69-71）：清空 spawn 的 ActorFuture 与 wait 队列、重走 started，但 actor 字段保留、在途消息丢失；可对照 Kiana durable scheduler 的 running→pending + restarts+1 + checkpoint（crates/kiana-durable/src/harness/scheduler.rs:1188-1199），审计“重启后哪些状态必须从持久化恢复、哪些可以从内存保留”的清单。
- 容量语义的反例（actix/src/address/channel.rs:306-390 与 address/mod.rs:96-108）：容量只挂起发送任务，do_send 仍无条件入队；Kiana EventStream 同样是有界 mpsc 交接但内部队列无上限（crates/kiana-ai/src/event_stream.rs:60-62,419）。可据此把 Kiana 事件管道中“容量/背压”到底承诺什么写清楚，并检查接收端消失时事件是否可丢。

**不适合迁移**：
- Actor 运行时本身：Envelope 要求 EnvelopeProxy + Send（envelope.rs:35），且 Arbiter 支持跨线程 actor（lib.rs:6-7 文档）。Kiana 的会话状态与 rquickjs 是 !Send，固定运行在单线程 LocalSet（CLAUDE.md 硬约束 4）；引入 Send 消息边界或第二套 System/Arbiter 会造成第二套运行时。
- 监督不能替代持久恢复：Supervisor 明确不恢复在途消息，actor 失败时发送方收到 Err(Cancelled)（supervisor.rs:30-32）；它没有日志/checkpoint，无法满足 Kiana 的崩溃窗口与重复副作用恢复验收。Kiana 的恢复语义由 durable scheduler/session 提供，不应移植 actor 重启。
- 行为保真：TS 参照实现没有 actor/mailbox/supervisor 抽象；事件顺序、错误文本、生命周期都是冻结契约，新增 actor 层会引入无法与 TS 对齐的调度与顺序语义。

**版本 / 证据 / 许可证风险**：
- manifest 分类“分布式系统与持久执行”与仓库实际不符：actix 自述为 'Actor framework for Rust'（actix/README.md:4），没有分布式协调或持久化执行模块；按该分类把它当作 durable 参考会误导研究方向，Kiana ADR 也把它归入 skip 的 Actor Runtime（docs/adr/work-orchestration.md:640）。
- 参考副本是浅克隆（git rev-parse --is-shallow-repository=true，仅 1 条提交），只能核对 snapshot commit，无法追溯历史设计变更；文件级结论仅对本 commit 有效。
- 维护与版本文档不一致：actix/Cargo.toml:16 标注 maintenance.status='passively-maintained'；actix/src/lib.rs:16 写 'stable Rust 1.76+'，而 workspace Cargo.toml:13 的 rust-version 是 1.89，引用时应以 manifest 为准。
- 文档与实现存在措辞差异：Addr::send 文档称通道 bounded（address/mod.rs:126），但实现只 park 发送任务、do_send 仍无条件入队（channel.rs:378-390），不能把“容量”当作硬内存界；引用前需以源码为准。
- 测试只证明局部行为且本次未运行：公平性有单测 mailbox.rs:163-189，restart 有集成测试 actix/tests/test_supervisor.rs:42-71，broker 投递有 actix-broker/tests/delivery.rs:50-64；未运行测试，不能声明其在当前工具链下通过，也没有性能/容量实测数据支撑 256 这个常数。
- 与现有模块职责重叠：kiana-core EventBus、kiana-agent-core 队列、kiana-durable 调度器已覆盖 pub/sub、排队与恢复；再引入 actor/mailbox 层属于重复 Runtime/重复 WorkStore 风险，收益未被证据支持。
- 许可证结论：MIT OR Apache-2.0 宽松双许可（actix/Cargo.toml:11、actix-broker/Cargo.toml:9、workspace Cargo.toml:10，actix-derive 经 Cargo.toml:11 继承 workspace），根目录与各子 crate 均附 LICENSE-APACHE / LICENSE-MIT，README 亦声明 dual-licensed（actix/README.md:231-234）。没有 copyleft 传染风险；但复制源码片段时必须保留版权声明（LICENSE-MIT 载明 Copyright (c) 2017 Actix Team）并随附许可条款。

#### controller-rs

- **路径**：`reference_project/controller-rs`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/kube-rs/controller-rs.git
- **Commit**：`aa4acd9f0252936fe3e90cf6b9ba36e56fcecaed`（快照 2026-11-03）
- **许可证**：Apache-2.0
- **分类**：分布式系统与持久执行；**相关性**：medium

**是什么**：kube-rs 的 Kubernetes 参考控制器：watch CRD、reconcile 写 status、finalizer 与指标。

**入口与调用链**：
- `reference_project/controller-rs/src/main.rs` · `main`：初始化 telemetry 与 State，并行启动 controller::run 和 actix-web 诊断服务器（/health、/metrics、/log-level），二者 graceful shutdown 后进程退出。
- `reference_project/controller-rs/src/controller.rs` · `run`：创建 kube Client 与 Api<Document>，以 Controller::new(docs, Config::default().any_semantic()).shutdown_on_signal() 驱动 reconcile/error_policy，并 drain 结果流。
- `reference_project/controller-rs/src/controller.rs` · `reconcile`：所有 watch 事件的统一入口：包一层 kube finalizer，Apply 走 Document::reconcile，Cleanup 走 Document::cleanup。

**核心机制**：
- **level-triggered reconcile 与成功后周期 requeue**：把每次事件都当作新的观测快照：reconcile 重新读取对象并整体重算状态（:64-83、:120-132）；即使成功也返回 Action::requeue(5min) 作为丢失事件/漏唤醒的兜底，error_policy 失败时同样 5 分钟后重排队（:85-89）。（证据：`reference_project/controller-rs/src/controller.rs:135`，证据等级：source）
- **finalizer 两阶段删除屏障**：带 deletionTimestamp 的对象先执行 Cleanup（发布 DeleteRequested 事件），成功后才移除 finalizer；若清理中途崩溃，对象仍带 finalizer，重启后会再次收到事件并重跑清理。崩溃重试属于 kube runtime 语义（inference），本仓库只有使用点与请求形状测试。（证据：`reference_project/controller-rs/src/controller.rs:75`，证据等级：source）
- **status 是观测快照：整体覆盖、事件按持久状态判定**：仅当已持久化的旧 status.hidden=false 且新 spec.hide=true 时发一次 HideRequested 事件（:101），随后用 Patch::Apply + force 整体覆盖 status，而不是增量 diff（:120-132）；写状态幂等、可重放，不依赖内存里的前一次值。（证据：`reference_project/controller-rs/src/controller.rs:101`，证据等级：source）
- **场景化 fake apiserver 精确请求断言**：tower_test::mock 构造 kube Client，按 Scenario 链式应答并逐个断言 PATCH/POST 的方法、URI 与 JSON body（finalizer add/remove、status patch、event），最后用 1s timeout join 场景任务；多调用或少调用都会失败。（证据：`reference_project/controller-rs/src/fixtures.rs:85`，证据等级：test）

**关联 Kiana 模块**：`kiana-session-core`、`kiana-durable`、`kiana-session`、`kiana-ai`

**Kiana 当前状态**：Kiana 已有同构但通知驱动的收敛机制：durable 调度器 open 时把幸存的 running 任务调和成 pending（harness.rs:961），运行期 reconcile() 由已提交变化/registry/resume 触发，而不是周期轮询（scheduler.rs:2384）；session-core 每次持锁写前 stat (dev,ino,len) 并 adopt 外部条目、冲突时拒绝（session_manager.rs:4534、:4586），恢复分类先于任何修复（recovery.rs:3）；WorkStore 运行前写 running、终态用 CAS、重启 sweep（work_store.rs:3）；provider 请求已有 wiremock 断言底座（wiremock_util.rs:1）。现有实现中未找到 finalizer 式持久化删除意图，也未找到兼容 controller-rs 的周期性 resync；检索路径为 crates/kiana-session-core/src、crates/kiana-durable/src/harness、crates/kiana-session/src/subagent、crates/kiana-ai/tests/common。（证据：`crates/kiana-session-core/src/session_manager.rs:4534; crates/kiana-session-core/src/recovery.rs:3; crates/kiana-durable/src/harness/harness.rs:961; crates/kiana-durable/src/harness/scheduler.rs:2384; crates/kiana-session/src/subagent/work_store.rs:3; crates/kiana-ai/tests/common/wiremock_util.rs:1`）

**与 Kiana 问题的契合**：controller-rs 解决的是“多个执行者共享一个外部对象存储、事件可能丢失、清理必须跨崩溃完成”的收敛问题。Kiana 最接近的真实场景是多进程会话文件写入（已有 lease + 身份校验 + adopt）与 Work/subagent 崩溃恢复（已有 CAS + open sweep），大部分需求已被覆盖，因此不构成高相关。剩余可研究的真实缺口是：外部资源清理没有持久化删除意图（进程崩溃即丢失），以及调度器通知丢失/panic 后没有周期性自愈。结论是中等相关：个别机制有借鉴价值，但不应移植 k8s 控制器架构。

**值得研究**：
- 用持久化删除意图（finalizer 的 Apply/Cleanup 两阶段）重构 Work/subagent 外部资源清理：先写 deleting/tombstone 状态，幂等清理后再删记录；需论证能否复用 WorkStore 的 CAS 账本而不新增第二个 store（ADR-001）。
- 对比“成功后仍 requeue 5 分钟”与 kiana-durable 调度器的单飞 drain 闩：审计 reserve()/drain() 在 panic、监听丢失、外部 session 文件 adopt 后是否可能永久不再调度，评估低频自愈扫描的实际收益与成本。
- 把 fixtures.rs 的 Scenario 链式断言（方法/URI/JSON body 精确匹配 + 超时兜底）作为协议测试模板，检查 Kiana 的 provider/env 协议测试是否也能发现“多发/少发请求”，而不只是校验响应解析。

**不适合迁移**：
- Kubernetes 专有语义无法映射：CRD/status subresource、server-side apply（force/fieldManager）、watch/informer、namespace 等；Kiana 没有 API server 与对象存储。
- finalizer 的跨崩溃保证依赖 API server 在对象上保留 finalizer 并持续投递事件；Kiana 单进程 LocalSet 的 flock/租约在进程退出时由内核释放，照搬会引入第二套持久状态与不必要的删除屏障。
- controller-rs 的 Context 用 tokio 多线程 + Arc<RwLock> + actix-web 共享；Kiana 是 !Send LocalSet 单线程事件循环，不能复制该并发模型。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository=true，仓库只有 1 个 commit，无法核对历史或设计演进；manifest 的 commit 与 HEAD 一致。
- 核心语义在外部 kube 5 crate：requeue 时序、watch 去重（any_semantic）、finalizer 重试都由库实现，本仓库只出现调用点；相关结论只能标 source（调用）或 inference（语义），无法在本仓库验证。
- 仓库自我定位是 reference controller（README.md:4），src 仅约 879 行，无生产负载或压测证据，性能与可靠性声明不能外推。
- 集成测试依赖 envtest/KUBEBUILDER_ASSETS 与 k3d 集群（.github/workflows/ci.yml 的 e2e job），本地不可复现；单测的 fake apiserver 只覆盖请求形状，不覆盖真实 apiserver 语义。
- 许可证为 Apache-2.0（LICENSE 首行“Apache License / Version 2.0”），无特殊限制；但参考代码不得复制进 Kiana。

#### dactor

- **路径**：`reference_project/dactor`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/microsoft/dactor.git
- **Commit**：`f5a5234cfb648c0d32c057f30565f992ad179265`（快照 2026-09-10）
- **许可证**：MIT
- **分类**：分布式系统与持久执行；**相关性**：low

**是什么**：托管在 microsoft GitHub org、作者与版权人为个人的 Rust 运行时无关 Actor 框架（非微软官方产品），含消息、持久化、监督与远程协议抽象。

**入口与调用链**：
- `reference_project/dactor/dactor/src/test_support/test_runtime.rs` · `TestRuntime::spawn / spawn_internal`：创建 actor 任务与 mailbox；actor 状态由该任务独占，循环 recv 类型擦除 dispatch 并串行调用 Handler。
- `reference_project/dactor/dactor/src/actor.rs` · `ActorRef<A>::tell/ask/expand/reduce/transform`：typed actor 句柄的公开发送 API；ask 返回由 oneshot 包装的 AskReply future。
- `reference_project/dactor/dactor/src/persistence.rs` · `recover_event_sourced / recover_durable_state`：加载最新快照、重放 journal、按 RecoveryFailurePolicy 处理失败；必须由调用方在 spawn 流程外显式调用。

**核心机制**：
- **运行时无关 Actor 抽象与类型擦除分发**：Actor/Handler<M> 把状态放在 actor 自身；发送端把每条消息包成 TypedDispatch/AskDispatch/ExpandDispatch/ReduceDispatch/TransformDispatch 的 Box<dyn Dispatch<A>>，运行时在 actor 任务内串行执行；tell/ask/expand/reduce/transform 共用同一 mailbox，ask 用 oneshot 回传结果。（证据：`reference_project/dactor/dactor/src/actor.rs:146; reference_project/dactor/dactor/src/dispatch.rs:27; reference_project/dactor/dactor/src/test_support/test_runtime.rs:876`，证据等级：source）
- **EventSourced/DurableState 持久化与恢复**：JournalStorage 以单调 SequenceId 追加事件，SnapshotStorage 保存快照；recover_event_sourced 先恢复最新快照，再把快照后的事件全部反序列化成功后才 apply，避免部分重放；RecoveryFailurePolicy 提供 Stop/Retry（指数退避上限 30s）/SkipAndStart；persist 先写 journal 再 apply，persist_batch 先写批次再逐条 apply。（证据：`reference_project/dactor/dactor/src/persistence.rs:441; reference_project/dactor/dactor/src/persistence.rs:469; reference_project/dactor/dactor/src/persistence.rs:675; reference_project/dactor/dactor/src/persistence.rs:623; reference_project/dactor/dactor/src/persistence.rs:660`，证据等级：source）
- **有界 mailbox、溢出策略与死信/丢弃观测**：MailboxConfig::Bounded{capacity, overflow} 支持 RejectWithError/DropNewest；Block 在同步 tell 中不可用；投递失败按 ActorStopped/MailboxFull 交给 DeadLetterHandler；拦截器 Drop 交给 DropObserver。ractor/kameo/coerce 适配器在真实 mailbox 前加 bounded mpsc 转发任务，因此内部 mailbox 仍无界。（证据：`reference_project/dactor/dactor/src/mailbox.rs:5; reference_project/dactor/dactor/src/runtime_support.rs:55; reference_project/dactor/dactor/src/dead_letter.rs:7`，证据等级：source）
- **监督策略与 ErrorAction 降级（仅类型层，未接入运行时）**：OneForOne/AllForOne/RestForOne 实现按时间窗口计数的 RestartTracker，watch 只发送 ChildTerminated；但 on_child_failed 在 runtime 与三个 adapter 中都没有调用点，ErrorAction::Restart 在 TestRuntime/ractor/kameo 中退化为 Resume，Escalate 退化为 Stop，即监督策略不产生实际重启。（证据：`reference_project/dactor/dactor/src/supervision.rs:57; reference_project/dactor/dactor/src/test_support/test_runtime.rs:1110; reference_project/dactor/dactor-ractor/src/runtime.rs:331`，证据等级：source）

**关联 Kiana 模块**：`kiana-durable`、`kiana-session-core`、`kiana-agent-core`

**Kiana 当前状态**：现有实现中未找到与 dactor 等价的运行时无关 Actor/Handler/mailbox 抽象或可插拔 runtime adapter：主程序与扩展状态是 !Send，运行在单线程 LocalSet（crates/kiana-coding-agent/src/app.rs:53），同一 Agent 的并发 run 由 claim_run 串行（crates/kiana-agent-core/src/agent.rs:1795）。持久执行方面，kiana-durable 用 Storage::commit 原子提交写入批次并由 Session FIFO 变更线串行（crates/kiana-durable/src/types.rs:3925）；codemode 另有写前 journal 与重放（crates/kiana-durable/src/codemode/codemode.rs:350）。会话恢复是分类后按幂等修复（crates/kiana-session-core/src/recovery.rs:281），写入由跨进程 flock lease 串行（crates/kiana-session-core/src/session_writer_lease.rs:60；rewrite/append 入口见 session_manager.rs:5306、5492），并已有 recovery 与 writer lease 测试（crates/kiana-session-core/tests/recovery.rs、crates/kiana-session-core/tests/session_writer_lease.rs）。检索路径：crates/kiana-core、kiana-agent-core、kiana-durable、kiana-session-core、kiana-session、kiana-chord。（证据：`crates/kiana-coding-agent/src/app.rs:53; crates/kiana-agent-core/src/agent.rs:1795; crates/kiana-durable/src/types.rs:3925; crates/kiana-session-core/src/recovery.rs:281; crates/kiana-session-core/src/session_writer_lease.rs:60`）

**与 Kiana 问题的契合**：无直接对应。dactor 解决的是通用 Rust actor runtime 的抽象与持久化；Kiana 的真实问题（会话原子写与单写者租约、恢复顺序与 execution claim、Work 账本、上下文请求路径）已由面向 TS 行为保真的 LocalSet 单线程方案覆盖，引入 actor runtime 会产生第二套状态所有权并违反 !Send 约束。其持久化与监督能力本身也不完整，不能作为改进入口；只有 bounded mailbox 的排队/溢出语义和跨 adapter conformance 方法可作为反面对照。

**值得研究**：
- 对照 dactor 的跨 adapter conformance 套件（reference_project/dactor/dactor/src/test_support/conformance.rs）与 Kiana 的 storage/env conformance，列出哪些后端能力只有单元测试、没有端到端 adapter 证据，尤其是 Kiana 存储/环境实现的一致性缺口。
- 把 dactor 的 RecoveryFailurePolicy/PersistFailurePolicy 当检查表，审查 Kiana RecoveryPlan::apply 与 WorkStore 在存储失败、重试、部分写入时的策略是否显式分类且可测试；注意 dactor 自身只有 trait 未被 runtime 消费，不能直接作为实现依据。
- 对照 dactor bounded mailbox 的 front-buffer 实现（内部 mailbox 仍无界、Block 在同步 tell 中无效、DropNewest 静默丢弃），检查 Kiana BackgroundTaskManager 的排队上限、丢弃与迟到通知路径是否可观测，并有真实并发测试。

**不适合迁移**：
- Actor/Handler/Message 全部要求 Send + 'static（reference_project/dactor/dactor/src/actor.rs:146、message.rs:11），与 Kiana 单线程 LocalSet 的 !Send 会话/扩展状态冲突；照搬会破坏现有线程模型。
- 多 runtime adapter（ractor/kameo/coerce）把监督、Restart、有界 mailbox 的实现差异留给 adapter 并静默降级（Restart→Resume、监督策略无调用点），与 Kiana 行为保真和失败显式的目标相反。
- EventSourced 全量 journal 重放与快照模型不适配 Kiana 现有 Session/WorkStore/JSONL 事务语义；引入会形成第二套持久化状态源，违反 Kiana ADR-001 的单一权威账本约束。

**版本 / 证据 / 许可证风险**：
- 浅克隆：reference_project/dactor/.git/shallow 存在，无法核对更早历史或确认后续修复，只能以该 commit 快照为准。
- 文档与实现不一致：README 宣称 supervision/persistence 能力，实际 on_child_failed 仅出现在 dactor/src/supervision.rs 及其单测，三个 adapter 无调用点；snapshot_config/save_config/PersistFailurePolicy 没有消费方；recover_event_sourced/recover_durable_state 未被 spawn 流程调用（adapter 与 test_support 检索计数为 0）。
- README 依赖示例写 dactor = "0.2"（README.md:85），workspace 版本为 0.3.3（Cargo.toml:6），文档可能过期。
- remote.rs 顶部称 No actual networking is implemented（reference_project/dactor/dactor/src/remote.rs:4），但 RemoteActorRef/Transport 与 gRPC test-node 存在，远程能力边界需按具体文件而非文档判断。
- 测试强度有限：bounded mailbox 的 adapter 测试只断言 ok_count >= 2（reference_project/dactor/dactor-ractor/tests/adapter_tests.rs:1241 附近），persistence 集成测试直接调用 trait 而非 runtime/adapter；未找到 crash/failure-injection、Restart/Escalate 或监督策略接线的测试。
- 许可证为 MIT（LICENSE 首行 MIT License），无明显限制；但未找到第三方许可清单，未来若复制实现仍需逐文件确认。
- 测试覆盖的正向证据与缺口：reference_project/dactor/dactor/src/test_support/conformance.rs:254 起有 27 个共享用例，ractor/kameo 各复用 27 个，coerce 只复用 16 个（reference_project/dactor/dactor-coerce/tests/adapter_tests.rs:1）（缺 batched_stream/batched_feed、tell_after_stop、ask_after_stop、concurrent_asks、rapid_stop_and_send 等 11 项），因此三个 runtime 的行为一致性没有被同等证明；reference_project/dactor/dactor/tests/persistence_integration_tests.rs:149-217 覆盖事件重放、快照恢复与损坏 payload，但直接调用 persistence trait，不经过 runtime 或 adapter。
- 归属与维护风险：仓库托管在 github.com/microsoft/dactor（reference_project/dactor/Cargo.toml:11），但 LICENSE:3 版权为 'Copyright (c) 2026 Yaming Liu'，workspace authors 也是个人（reference_project/dactor/Cargo.toml:9）；Kiana ADR 记载其 crates.io 发布者为个人、不是微软正式产品（docs/adr/work-orchestration.md:631）。因此不能假定微软背书、SLA 或长期维护承诺；本任务只读索引，未复制代码。

#### dbos-transact-py

- **路径**：`reference_project/dbos-transact-py`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/dbos-inc/dbos-transact-py.git
- **Commit**：`236142bd7a99ff77d04becf5f405a60d6f330591`（快照 2026-11-03）
- **许可证**：MIT
- **分类**：分布式系统与持久执行；**相关性**：medium

**是什么**：基于 Postgres 的轻量持久工作流与队列库：步骤 checkpoint、崩溃恢复、多执行器调度。

**入口与调用链**：
- `reference_project/dbos-transact-py/dbos/_dbos.py` · `DBOS.workflow / DBOS.step / DBOS.launch`：公开门面：装饰器把普通函数注册为 workflow/step；launch() 初始化系统数据库、注册 application version，并取本 executor 的 PENDING 工作流交给恢复线程。
- `reference_project/dbos-transact-py/dbos/_core.py` · `start_workflow / execute_dequeued_workflow / invoke_step`：执行核心：为工作流持久化初始状态行；队列领取后从持久状态重新执行；步骤调用经过 checkpoint 包装器，先查记录再决定重放或运行。
- `reference_project/dbos-transact-py/dbos/_recovery.py` · `_recover_workflow / recover_pending_workflows`：恢复入口：把属于指定（已宣告死亡的）executor 的 PENDING 工作流条件性地改回 ENQUEUED，返回轮询句柄，不直接执行。

**核心机制**：
- **步骤级 checkpoint 与确定性重放**：step 包装器以 (workflow_uuid, function_id) 为键先查 operation_outputs；有记录就把序列化 output 反序列化返回，或重新抛出记录的异常；无记录才执行，成功/失败后各写一行。function_id 由 DBOSContext 在调用顺序上递增分配，恢复时 workflow 函数整体重跑，但同一位置的步骤得到同一键，因此已完成步骤被跳过。（证据：`reference_project/dbos-transact-py/dbos/_core.py:2423; reference_project/dbos-transact-py/dbos/_core.py:2497; reference_project/dbos-transact-py/dbos/_core.py:2530; reference_project/dbos-transact-py/dbos/_sys_db.py:3449; reference_project/dbos-transact-py/dbos/_sys_db.py:3687; reference_project/dbos-transact-py/dbos/_schemas/system_database.py:105`，证据等级：source）
- **幂等恢复：条件重入队与 recovery 次数上限**：启动时 get_pending_workflows 只取本 executor_id + 本 application_version 的 PENDING 行；_recover_workflow 不直接执行，而是 reenqueue_for_recovery 将行改回 ENQUEUED（仅当 executor_id 仍属于被宣告死亡的集合且状态仍为 PENDING），再由队列的原子 ENQUEUED->PENDING 领取放行唯一 runner。重复恢复请求因行已被改成 PENDING（executor_id 被新领取者覆盖）而匹配不到。领取时 recovery_attempts 加一；派发时若 recovery_attempts > max_recovery_attempts + 1 则 dead_letter_workflows。（证据：`reference_project/dbos-transact-py/dbos/_dbos.py:987; reference_project/dbos-transact-py/dbos/_recovery.py:15; reference_project/dbos-transact-py/dbos/_sys_db.py:3240; reference_project/dbos-transact-py/dbos/_sys_db.py:5600; reference_project/dbos-transact-py/dbos/_sys_db.py:5038; reference_project/dbos-transact-py/dbos/_core.py:1331; reference_project/dbos-transact-py/dbos/_registrations.py:10`，证据等级：source）
- **owner_xid 所有权栅栏与失主执行停泊**：每次执行在 init_workflow 或队列领取时获得 owner_xid 并写入 workflow_status.owner_xid；步骤结果写入与终态 update_workflow_outcome 都要求状态仍为 PENDING 且 owner_xid 匹配。失主执行的写入得到 DBOSWorkflowConflictIDError，_get_wf_invoke_func 捕获后释放活跃槽、转入 _deferred_workflow_result 轮询并采用新 owner 记录的结局，避免两个 runner 先后提交不同终态。（证据：`reference_project/dbos-transact-py/dbos/_sys_db.py:3332; reference_project/dbos-transact-py/dbos/_sys_db.py:1521; reference_project/dbos-transact-py/dbos/_sys_db.py:5523; reference_project/dbos-transact-py/dbos/_core.py:899; reference_project/dbos-transact-py/dbos/_core.py:1269`，证据等级：source）
- **恢复语义的测试矩阵**：test_recovery_workflow 把已完成行改回 PENDING 后调用 _recover_pending_workflows，断言 workflow body 执行 2 次而各 step 只执行 1 次；test_recovery_reenqueue_is_ownership_conditional 断言错误 executor 的恢复扫描不动行；test_recovery_redispatches_running_workflow_once_per_sweep 断言每次 sweep 只重新派发一次且旧执行被栅栏挡住；test_recovery_attempts 用真实 DBOS 重启循环断言 recovery_attempts 累加与 MAX_RECOVERY_ATTEMPTS_EXCEEDED；chaos-tests 在随机重启 Docker Postgres 的环境下覆盖 workflow、queue、recv、events。（证据：`reference_project/dbos-transact-py/tests/test_dbos.py:379; reference_project/dbos-transact-py/tests/test_dbos.py:431; reference_project/dbos-transact-py/tests/test_dbos.py:508; reference_project/dbos-transact-py/tests/test_failures.py:784; reference_project/dbos-transact-py/chaos-tests/conftest.py:52`，证据等级：test）

**关联 Kiana 模块**：`kiana-durable`、`kiana-session-core`、`kiana-core`

**Kiana 当前状态**：kiana-durable 已有同领域的持久执行：工具 execute 阶段在执行前提交含参数与 ReplayPolicy 的持久 intent，恢复时 Safe 才重跑、否则按可能已运行结算；codemode 用只追加 journal 按 VM 调用 id 重放已记录结果；harness open 时把幸存 running 任务调和为 pending、累计 restarts，达到 restart_limit 停车。Kiana 没有 Postgres、workflow_status/operation_outputs 表、跨进程队列 claim 或 owner_xid 栅栏；会话文件的跨进程独占由基于 flock 的 writer lease 直接拒绝第二个写者，不做死执行者接管。检索过 crates/kiana-durable/src/**、crates/kiana-session-core/src/**、crates/kiana-core/src/**，未找到 workflow_status、executor_id、recovery_attempts、owner_xid 对应物。（证据：`crates/kiana-durable/src/harness/tool.rs:447; crates/kiana-durable/src/harness/tool.rs:497; crates/kiana-durable/src/codemode/codemode.rs:41; crates/kiana-durable/src/harness/harness.rs:957; crates/kiana-durable/src/harness/scheduler.rs:1893; crates/kiana-durable/tests/harness_tasks_recovery.rs:3; crates/kiana-session-core/src/session_writer_lease.rs:4; crates/kiana-core/src/file_lock.rs:1`）

**与 Kiana 问题的契合**：两者都在解决进程崩溃后长任务的恢复，但 DBOS 面向多执行器 + Postgres 的分布式编排，Kiana 是单进程 LocalSet + JSONL/SQLite 的本地 coding agent。Kiana 的真实缺口（工具执行中断后的重跑判定、任务重启计数、会话文件并发写）已有等价本地实现；DBOS 的队列 claim 与 owner_xid 只有在 Kiana 未来出现多进程/多执行器共享同一任务或同一会话时才成为真实需求。因此该参考适合作为恢复语义的对照与验证，而不是直接移植的架构。

**值得研究**：
- 对照 recovery_attempts 的计数位置：DBOS 在队列 claim 时 +1，超过 max_recovery_attempts+1 才 dead-letter（_core.py:1331，_registrations.py:10）；Kiana 在 open 调和 running->pending 时累加 restarts 并在 restart_limit 停车（scheduler.rs:1893）。核查 Kiana 在连续崩溃/重开、以及 close 与 crash 区分上的计数是否会漏计或滥用，并评估是否需要 dead-letter 终态。
- 研究 owner_xid 栅栏的两个不变量：终态写入必须匹配 PENDING + owner（_sys_db.py:1521），失主执行转为轮询并采用记录结局（_core.py:899）。如果 Kiana 未来允许 TUI/RPC 或第二个进程接管同一会话，可把当前 flock lease 的“第二个写者直接失败”扩展为带 fencing token 的安全接管。
- 研究 operation_outputs 对已记录异常的重放（check_existing_result 反序列化并重新抛出），对照 Kiana 工具失败结算路径，确认崩溃后已确定的工具错误不会被重跑覆盖或退化成“可能已运行”的不确定状态。

**不适合迁移**：
- Postgres/SQLAlchemy 系统数据库与多执行器恢复服务：Kiana 无 Postgres，持久层是 chord 文档 + JSONL/SQLite（kiana-durable::storage），引入 workflow_status/operation_outputs 表会与现有 Storage 和任务记录重复，属于重复 WorkStore。
- Python 的线程池 + asyncio 双执行模型（_execute_workflow_wthread、run_step 中的 asyncio.to_thread 与后台 event loop）不能照搬：Kiana 固定单线程 LocalSet、!Send，取消必须沿调用链传 CancellationToken，而不是阻塞线程等待或旁路事件循环。
- application version/auto_upgrade 的运维编排依赖企业版 Conductor 与 application_versions 表（_enterprise.py:208-220）；Kiana 用 DocDefinition 版本与 TaskMigrate 做定义迁移，机制不同，不应为版本升级引入外部编排服务。

**版本 / 证据 / 许可证风险**：
- 浅克隆：.git/shallow 存在（git rev-parse --is-shallow-repository = true），只有快照提交，无法追溯设计演进；本条目所有结论固定在该 commit。
- 许可证分层：仓库 LICENSE:1 为 'MIT License'，与 manifest 一致；但 dbos/_enterprise.py:1-10 明示 dbos-enterprise 包为专有许可，sharding/suspend/external storage/auto upgrade（_enterprise.py:208-220）不属于 MIT。本条目只引用核心开源实现，未使用企业特性。
- 未做运行时验证：按要求未执行安装/构建/测试、未联网；tests/conftest.py 需要 Postgres，chaos-tests/conftest.py:52-79 还会重启 Docker Postgres。恢复、队列与栅栏结论均来自源码与测试代码阅读。
- 文档与实现差异：README 宣称“automatically resume from the last completed step”，实际实现是重跑整个 workflow 函数、按 (workflow_uuid, function_id) 跳过已完成 step；tests/test_dbos.py:379 的 wf_counter == 2 / other_step_counter == 1 是直接证据。DB 之外的副作用仍需用户自行保证幂等。
- 测试注释疑似过期：tests/test_queue.py:1450 的注释称 step 会启动两次，但随后断言 step_counter == 5（实际未重跑），说明该处说明性文字不能单独作为恢复语义证据。
- 版本信息不完整：快照 2026-11-03（age 7 天），pyproject.toml 的 version 由 pdm SCM 动态生成，工作树没有可直接读出的发布版本号；只能以 commit 236142b 作为证据锚点。

#### nats.rs

- **路径**：`reference_project/nats.rs`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/nats-io/nats.rs.git
- **Commit**：`2269277b7fe12d51580baf5de50e2467b4432c72`（快照 2026-11-06）
- **许可证**：Apache-2.0
- **分类**：分布式系统与持久执行；**相关性**：medium

**是什么**：NATS 官方 Rust 客户端 async-nats：连接/重连、请求应答、JetStream 持久消费与 KV。

**入口与调用链**：
- `reference_project/nats.rs/async-nats/src/lib.rs` · `connect / connect_with_options`：创建 Client（命令通道 + state/info watch 句柄），并 spawn ConnectionHandler 驱动整条连接。
- `reference_project/nats.rs/async-nats/src/client.rs` · `Client::send_request`：分配 inbox、登记 oneshot、发布请求后按 request_timeout 等待单条响应；NO_RESPONDERS 转为 NoResponders 错误。
- `reference_project/nats.rs/async-nats/src/jetstream/consumer/pull.rs` · `Consumer::messages`：durable pull consumer 的入口；返回的 Stream 自动发 pull 请求、跟踪 pending，并处理 408 超时与空闲心跳。

**核心机制**：
- **连接事件循环与断线重连/服务器池**：ConnectionHandler::process 在同一个 Future 中轮询 ping 定时器、读帧、有界命令通道与写缓冲；断线后 handle_disconnect 置 Disconnected 并调用 Connector::connect，后者把服务器池先 shuffle 再按 failed_attempts 稳定排序，并按 2^(attempts-1) 毫秒（0、2、4 … ms）指数退避、上限 4 s 逐台重试；成功后 handle_reconnect 对所有未关闭订阅重发 SUB。（证据：`reference_project/nats.rs/async-nats/src/lib.rs:500; reference_project/nats.rs/async-nats/src/lib.rs:981; reference_project/nats.rs/async-nats/src/lib.rs:989; reference_project/nats.rs/async-nats/src/connector.rs:338; reference_project/nats.rs/async-nats/src/connector.rs:173`，证据等级：source）
- **JetStream pull consumer 的 at-least-once ack/重投**：pull::Config 暴露 ack_policy/ack_wait/max_deliver；客户端订阅 reply inbox 后按 batch 发 pull 请求，pending_messages/pending_bytes 降到一半即补拉；收到 408/REQUEST_TERMINATED 时用 Nats-Pending-Messages/Bytes 扣减剩余额度；Idle Heartbeat 只续命不交付；消息提供 ack/ack_with(Ack/Nak(delay)/Progress/Next/Term)/double_ack。（证据：`reference_project/nats.rs/async-nats/src/jetstream/consumer/pull.rs:96; reference_project/nats.rs/async-nats/src/jetstream/consumer/pull.rs:1167; reference_project/nats.rs/async-nats/src/jetstream/consumer/pull.rs:1213; reference_project/nats.rs/async-nats/src/jetstream/consumer/pull.rs:1282; reference_project/nats.rs/async-nats/src/jetstream/consumer/mod.rs:381; reference_project/nats.rs/async-nats/src/jetstream/message.rs:286; reference_project/nats.rs/async-nats/src/jetstream/message.rs:770`，证据等级：source）
- **KV 基于 revision 的 compare-and-swap**：Store::update 把调用方给定的 revision 写入 Nats-Expected-Last-Subject-Sequence 头再 publish，服务端仅在当前 subject 序列匹配时接受；create 复用 update(rev=0)，若遇到已存在则读取当前 entry，对 Delete/Purge 墓碑用其 revision 重试；PublishAckFuture 把 WrongLastSequence/WrongLastMessageId 映射为专用错误。（证据：`reference_project/nats.rs/async-nats/src/jetstream/kv/mod.rs:937; reference_project/nats.rs/async-nats/src/jetstream/kv/mod.rs:966; reference_project/nats.rs/async-nats/src/jetstream/kv/mod.rs:265; reference_project/nats.rs/async-nats/src/jetstream/kv/mod.rs:319; reference_project/nats.rs/async-nats/src/jetstream/context.rs:1964`，证据等级：source）
- **ack、重连与服务器池的集成测试证据**：ack 测试用 num_ack_pending 验证 ack/double_ack 递减而 Nak 保持 pending；pull_consumer_with_reconnections 在消费过程中重启外部 nats-server 后仍消费到第 999 条并逐条 ack；server_pool 测试验证 set_server_pool 后 force_reconnect 使用新池；request_timeout 验证超时错误。测试均依赖外部 nats-server 可执行文件（nats-server/src/lib.rs:144），本次未运行。（证据：`reference_project/nats.rs/async-nats/tests/jetstream_tests.rs:2878; reference_project/nats.rs/async-nats/tests/jetstream_tests.rs:2986; reference_project/nats.rs/async-nats/tests/server_pool_tests.rs:256; reference_project/nats.rs/async-nats/tests/client_tests.rs:266`，证据等级：test）

**关联 Kiana 模块**：`kiana-env-client`、`kiana-mcp`、`kiana-coding-agent`、`kiana-durable`

**Kiana 当前状态**：Kiana 没有消息总线/发布订阅客户端，nats.rs 无直接对应模块。相邻能力：kiana-env-client 用 5 秒 ping 判活，连接丢失时 teardown 并以 lost:true 结算全部在途请求，且已写出的帧不重发、写操作结果可能未知；kiana-mcp 用 pending 表 + 每请求 timeout 关联 JSON-RPC 响应，close 时 drain pending；kiana-coding-agent 的 cron scheduler 用 owner 指纹判断 lease，owner 死亡即标 unknown 且永不重投，delivery 至多 claim 一次；kiana-durable 的 JsonRecordStore 以 version 字段做 CAS 并用 flock 跨进程串行化。另见 kiana-session 后台任务用 (task_id, terminal_seq) 幂等键实现 at-least-once 通知。（证据：`crates/kiana-env-client/src/connection.rs:57-60; crates/kiana-mcp/src/client.rs:69; crates/kiana-coding-agent/src/cron/scheduler.rs:14-22; crates/kiana-durable/src/harness/record_store.rs:11-13; crates/kiana-durable/src/harness/record_store.rs:288; crates/kiana-session/src/background/durable.rs:15`）

**与 Kiana 问题的契合**：部分匹配：参考解决的是 broker 客户端问题，Kiana 当前没有 broker，不能直接接入或照搬队列语义。可用价值在对照证据：JetStream 的 ack_wait/max_deliver/Nak 重投模型与 Kiana cron 的“owner 死亡→unknown、永不重试”是同一恢复问题的两种取舍；NATS 的断线边界（有界缓冲、已写字节不保证重放）与 env-client 的 lost/不重发语义同构。是否改变现状需要 ADR、崩溃窗口与重复副作用测试，不能仅凭参考实现决定。

**值得研究**：
- 对照 JetStream 的 ack_wait/max_deliver/Nak(delay)/Progress（message.rs:770-793；consumer/mod.rs:381-387）与 Kiana cron 的“owner 死亡→unknown、永不重投”（crates/kiana-coding-agent/src/cron/scheduler.rs:14-22）、后台任务 (task_id, terminal_seq) 幂等键（crates/kiana-session/src/background/durable.rs:15）：对有幂等键的后台任务，有限次重投是否比 unknown 更符合恢复目标；必须配崩溃窗口与重复副作用测试。
- 研究断线窗口的语义边界：按代码结构推断，NATS 客户端断线期间只是把命令积压在有界 mpsc（sender_capacity 默认 2048，options.rs:112），重连后重发 SUB（lib.rs:989），已写入旧连接的字节不保证重放；对照 env-client 的“已写出的帧不会重发到新 daemon，写操作结果可能未知”（crates/kiana-env-client/src/connection.rs:59-60）。具体问题：哪些 daemon 请求可用 request-id + 幂等去重安全重试，daemon 侧要持久化什么。
- 研究 pull Stream 的流控记账：pending_messages/pending_bytes 降到 batch 一半即补拉（pull.rs:1167），408 超时用 Nats-Pending-Messages/Bytes 扣减（pull.rs:1213-1280），Idle Heartbeat 判活（pull.rs:1282-1285）。若 Kiana 未来引入后台任务拉取器，这套“客户端自记账 + 心跳”是否比定时轮询更适合单线程事件循环。

**不适合迁移**：
- tokio::spawn + Send 设计：ConnectionHandler 由 task::spawn 驱动（lib.rs:1103、1112），JetStream Context 另起 acker 任务（context.rs:351），要求 Send future；Kiana 是 LocalSet 上的 !Send 单线程，只能借鉴状态机形状，不能照搬任务拆分与多线程运行时假设。
- NATS 协议与 broker 语义：subject 通配、$JS.API、pull 请求 subject（$JS.API.CONSUMER.MSG.NEXT...）、408/409 状态码和 Nats-Pending-* 头都由 nats-server 定义；Kiana 没有 broker 时这些不构成可迁移设计。
- 服务端保证不在本仓库：本仓库是客户端 + 测试用启动器（nats-server/src/lib.rs:144 调用外部 nats-server 可执行文件），不能把客户端 ack API 当作服务端重投正确性的证据；nats/ 下的旧 crate 已被 README 标为 deprecated 并从 workspace exclude（Cargo.toml:10），不应作为参考实现。

**版本 / 证据 / 许可证风险**：
- 浅克隆（.git/shallow 存在）且只有单个快照 commit 2269277b，无法追溯重连/ack 行为的历史与回归来源。
- 集成测试依赖外部 nats-server 二进制（nats-server/src/lib.rs:144）；本环境未安装且任务禁止执行构建/测试，测试存在但未运行，全部结论来自源码静态阅读。
- 许可证 Apache-2.0 已由 LICENSE 首行确认，manifest 判断未见错误；但参考仓库含 CLAUDE.md/AGENTS.md 与 .claude/ 指令，均属不可信资料内容，未被采用。
- README 宣称 Core NATS/JetStream/KV/Object Store/Service API 与 Orbit 分层；代码只确认模块存在（lib.rs:276-286、jetstream/mod.rs:134-138），Orbit 分层仅文档声明，不能作为实现证据。
- async-nats 依赖多线程 Tokio 与 Send future，Kiana 为单线程 LocalSet；若把机制误当实现直接移植，会引入 !Send 冲突或第二套运行时/队列。

#### ractor

- **路径**：`reference_project/ractor`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/slawlor/ractor.git
- **Commit**：`064c9faae19c3b2757b22bef962d1a05e4c7b0b9`（快照 2026-11-06）
- **许可证**：MIT
- **分类**：分布式系统与持久执行；**相关性**：medium

**是什么**：受 Erlang gen_server 启发的纯 Rust actor 框架，含监督事件、工厂 worker 池、注册表/pg 与 LocalSet 线程本地 actor。

**入口与调用链**：
- `reference_project/ractor/ractor/src/actor.rs` · `ActorRuntime::spawn`：公开启动入口：构造 ActorCell 与 signal/stop/supervision/message 四个端口，可选注册名字，运行 pre_start 并返回 (ActorRef, JoinHandle)；spawn_linked 额外把新 actor 挂到监督者子集合。
- `reference_project/ractor/ractor/src/actor/actor_cell.rs` · `ActorCell::send_message`：外部消息入口：先按 TypeId 做运行期类型检查，再经 message_admission 计数后把 BoxedMessage 放入无界 mpsc；状态到达 Draining 及之后直接返回 SendErr。ActorCell 是 Arc<ActorProperties> 的克隆句柄，接收端由 processing_loop 独占。
- `reference_project/ractor/ractor/src/factory/factoryimpl.rs` · `FactoryState::dispatch`：工厂任务入口：先记时间、检查 TTL 与 draining，再让 Router 直接投递到 worker 或把 job 放入工厂队列；worker 完成后通过 FactoryMessage::Finished 回到工厂并触发下一个 job 的路由。

**核心机制**：
- **单 actor 串行处理与四级优先邮箱（signal > stop > supervision > message）**：每个 actor 只有一个 processing_loop，handler 串行执行，state 由该循环独占。邮箱在 listen_in_priority 中按 signal、stop、supervision、普通消息四级轮询：stop 是优雅停止，下一轮循环才处理且不打断在途 handler；kill 通过 oneshot Signal::Kill 与 run_with_signal 立即打断当前 future；drain 先关闭消息准入、等待已准入的发送者，再投递 Drain 标记，让 actor 处理完存量后退出。测试 actor/tests.rs:271、353、402 分别锁定 stop 优先于普通消息、kill 中断工作、stop 不中断异步工作（test 级证据）。（证据：`reference_project/ractor/ractor/src/actor/actor_cell.rs:158；reference_project/ractor/ractor/src/actor.rs:854`，证据等级：source）
- **监督事件驱动的 worker 替换；核心库无内建重启策略**：SupervisionTree 用进程级 TREE_MUTATION_LOCK 串行化 link/unlink，父子集合各由 Mutex 保护；子 actor 启动、正常退出、panic 时向父的 supervision 端口发送 ActorStarted/ActorTerminated/ActorFailed，父在 handle_supervisor_evt 中自行决定停止或重启。源码中未找到 SupervisionStrategy 枚举或 restart 辅助函数，重启需监督者重新 spawn。Factory 是唯一内建的重启实现：收到子 worker 的 Terminated/Failed 后，用 WorkerBuilder 以同一 wid 重建并 spawn_linked，替换 WorkerProperties、更新 worker_by_actor，再路由队列中的下一个 job。replace_worker 明示在途 curr_jobs 丢失（注释 'these jobs are now lost'），只保留工厂/worker 队列里的待办；worker_lifecycle.rs:104 的测试证明 worker 崩溃后会被替换并继续消费后续 job（test 级证据）。（证据：`reference_project/ractor/ractor/src/factory/factoryimpl.rs:1006；reference_project/ractor/ractor/src/factory/worker.rs:674；reference_project/ractor/ractor/src/factory/tests/worker_lifecycle.rs:104`，证据等级：source）
- **工厂路由/队列/背压/TTL/卡死检测与可重试 job**：FactoryState 为每个 worker 维护 VecDeque 待办与 curr_jobs；Router 提供 KeyPersistent（同 key 固定 worker）、Queuer、StickyQueuer、RoundRobin、CustomHash；Queue 提供 DefaultQueue 与 PriorityQueue。dispatch 与 maybe_enqueue 按 DiscardMode::Newest 丢弃新任务或 Oldest 淘汰旧任务实现 load-shedding，JobOptions.ttl 在出队前检查过期，Job.accepted 的 RpcReplyPort 可把拒绝/接纳结果交还提交者。dead-man's switch 周期性 ping worker，超过 detection_timeout 未 pong 就 kill 并重建（worker.rs:41、factoryimpl.rs:708）。RetriableMessage 在 Drop 时按 MessageRetryStrategy 重新 Dispatch，用于补齐 worker 崩溃丢失的在途 job，但要求调用方显式 completed()，且文档自述对 RPC/消耗型消息支持差（job.rs:530-640）。（证据：`reference_project/ractor/ractor/src/factory/factoryimpl.rs:285；reference_project/ractor/ractor/src/factory/job.rs:569；reference_project/ractor/ractor/src/factory/queues.rs:231`，证据等级：source）
- **LocalSet 上的 ThreadLocalActor：!Send 状态与专用线程 spawner**：ThreadLocalActor 的 State 与 actor 实例不要求 Send/Sync，但消息类型仍要求 Send（Message: Send）。ThreadLocalActorSpawner::new 为每个 spawner 起一条专用 OS 线程，线程内建 current_thread tokio runtime + LocalSet，通过 mpsc 接收 SpawnArgs 并 spawn_local；对调用方仍返回可克隆的 ActorRef/ActorCell，邮箱仍是 tokio mpsc，监督端口与优先级逻辑与 Send actor 共用。模块文档明确该能力只支持 tokio 的 LocalSet（thread_local.rs:8-11），且 spawner 会另起线程而非复用调用方的 LocalSet。（证据：`reference_project/ractor/ractor/src/thread_local.rs:426；reference_project/ractor/ractor/src/thread_local.rs:107`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-durable`、`kiana-tools`

**Kiana 当前状态**：现有实现中未找到通用 actor 运行时、命名 actor 注册表、监督树、actor 邮箱优先级、kill/stop 双语义、worker 心跳/卡死检测或 worker 替换。检索过 crates/kiana-agent-core/src、crates/kiana-durable/src、crates/kiana-tools/src、crates/kiana-session/src、crates/kiana-session-core/src、crates/kiana-env-client/src、crates/kiana-mcp/src。Kiana 的 agent loop 是单任务串行事件流，并行工具批次用 join_all_ordered 在同一任务内协作轮询、不为每个工具 spawn；取消是显式 CancellationToken，且不打断正在 await 的 execute（agent_loop.rs:49-57、2020、2762）。kiana-durable 的 TaskScheduler 只在 open() 时把上次进程遗留的 running 记录改回 pending 并累加 restarts，属于崩溃恢复而非运行期监督（scheduler.rs:1188-1195）。工具层没有并发池或背压，只有按真实路径串行化的 FileMutationQueue（不同路径并行，file_mutation_queue.rs:229）和 bash 自带 timeout/abort（bash.rs:626-635）。（证据：`crates/kiana-agent-core/src/agent_loop.rs:49；crates/kiana-agent-core/src/agent_loop.rs:2020；crates/kiana-agent-core/src/agent_loop.rs:2762；crates/kiana-durable/src/harness/scheduler.rs:1188；crates/kiana-tools/src/file_mutation_queue.rs:229；crates/kiana-tools/src/bash.rs:626`）

**与 Kiana 问题的契合**：无直接对应。ractor 解决的是多 actor 并发下的消息隔离、失败监督与 worker 池调度；Kiana 的并发边界由 TS 行为保真和单线程 LocalSet 决定：AgentSession 与 JS 宿主状态 !Send，事件顺序、错误文案和取消时序已被测试锁定，持久任务的恢复由 kiana-durable 的 Session 提交线负责。只有在未来实现多 agent Worker 池/WorkRequest 调度时，ractor 的 job 路由、失败替换、背压与卡死检测才构成可比较的参照；当前没有需要引入 actor 运行时的真实缺陷。

**值得研究**：
- ThreadLocalActor 的边界设计：专用线程 + current_thread runtime + LocalSet + mpsc 邮箱，如何在不新增运行时、不改变 !Send 状态归属的前提下，为 Kiana 的 JS 宿主/扩展后台任务提供每任务隔离与可克隆句柄；可对照现有 spawn_local + 完成队列方案（crates/kiana-extensions/src/loader/js_host.rs）评估是否真有收益。
- 取消分级：kill（立即中断在途 await）、stop（下一轮才处理、不打断在途）、drain（关闭准入并处理存量）三种语义，能否映射为 Kiana abort/dispose 的显式阶段，而不改动 TS 的错误文案与事件顺序；重点研究 drain 的 message_admission 计数如何避免取消时丢消息。
- Worker 失败语义：工厂替换 worker 时在途 job 丢失、仅排队 job 保留，RetriableMessage 用 Drop 重投实现至少一次。若 Kiana 未来有并行子 agent/tool worker，需要明确哪些副作用可重试、如何幂等，以及 dead-man's switch 的 detection_timeout 如何避免误杀合法的长任务。

**不适合迁移**：
- Actor 要求 Send + Sync + 'static、Message 要求 Send；Kiana 主程序在单线程 LocalSet 上，AgentSession 与 rquickjs 状态 !Send。ThreadLocalActor 只放宽 State/实例，消息仍须 Send，且 spawner 另起线程与 runtime，不能直接嵌入现有 LocalSet 主循环。
- ractor 的监督与工厂队列均为内存状态，无持久化/重放，崩溃后即丢失；Kiana 的恢复契约由 kiana-durable 的持久 Session 事务定义（restart 计数、checkpoint、finalize），不能用 ractor 内存状态机替代。
- ractor_cluster 的序列化、握手、RemoteActor 与 NodeSession 协议和 Kiana 的 chord wire Frame（PROTOCOL_VERSION=4）不兼容；README 自述 cluster 不应视为 production ready，行为保真也禁止替换现有帧协议。

**版本 / 证据 / 许可证风险**：
- 浅克隆：.git/shallow 仅含 064c9faae19c3b2757b22bef962d1a05e4c7b0b9 一个提交，无法核对历史演进与行为引入原因；快照日期 2026-11-06，workspace 版本 0.16.6（edition 2021）。
- 文档与实现不一致：README:46-53 宣称 full support Actor supervision tree，docs/runtime-semantics.md:47 称有 provided restart utilities，但源码中未找到 SupervisionStrategy 枚举或 restart 辅助函数（grep restart 仅命中 factory 测试/注释）；监督树实际只提供 link + 事件通知，重启需监督者自行 spawn（source 检索 + inference）。
- 工厂文档 'messages won't be lost which were in the worker's queue'（factory.rs:56-57）易误读：worker.rs:674-680 明示在途 curr_jobs 丢失，仅队列中的 job 保留；在途重投依赖 RetriableMessage 的 Drop（job.rs:569），其文档自述对 RPC/消耗型消息支持差、需显式 completed()。
- 测试只读未运行：本任务禁止构建/执行参考仓库，worker_lifecycle/draining/priority/supervision 等测试的存在与断言仅作为源码证据，未在本机验证通过；测试覆盖偏向 tokio 后端，async-std/wasm 分支未核对。
- dead-man's switch 以心跳超时判定卡死，无法区分合法长任务与真卡死，且默认关闭、仅在 factory 配置启用时生效（factoryimpl.rs:781-787）。
- 许可证 MIT（LICENSE 首行 'MIT License'，Copyright (c) 2023 Sean Lawlor），无 copyleft 限制；若未来借鉴具体代码需保留版权声明。本条目仅做索引，未复制代码。

#### restate

- **路径**：`reference_project/restate`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/restatedev/restate.git
- **Commit**：`211a106fa1741059bb803d772156c0fc81c24ebf`（快照 2026-11-06）
- **许可证**：BUSL-1.1（限制托管服务用途）
- **分类**：分布式系统与持久执行；**相关性**：medium

**是什么**：分布式持久执行服务器：journal 重放、Bifrost WAL 与分区状态机。

**入口与调用链**：
- `reference_project/restate/crates/invoker-impl/src/invocation_task/mod.rs` · `InvocationTask::run`：单次 invocation attempt 的执行入口：先读 JournalMetadata、选择协议版本，再进入 service protocol 的 replay 与实时执行阶段。
- `reference_project/restate/crates/worker/src/partition/leadership/self_proposer.rs` · `SelfProposer::self_propose`：leader 写入口：把命令/effect 封装成带 ESN dedup 的 Envelope，经 Bifrost background appender 追加到分区日志。
- `reference_project/restate/crates/worker/src/partition/mod.rs` · `PartitionProcessor::run`：分区读入口：从 Bifrost 读 record，按数量/字节上限批量在单个 RocksDB transaction 中 apply，提交后推进 applied/durable LSN。

**核心机制**：
- **Journal 前缀重放（replay boundary）**：Invoker 先从分区存储读 JournalMetadata（length、pinned deployment），发 START 后按存储顺序把 journal 前缀重新流给服务端点；重放边界固定为读到的 journal_size（reference_project/restate/crates/invoker-impl/src/invocation_task/service_protocol_runner_v4.rs:321-367），replay_loop 发完预期条目后才进入 bidi 实时循环（同文件 507-581）。实时阶段由分区处理器转发的 entry 通知若 index 小于已重放长度会被丢弃，避免同一条通知投递两次（同文件 614-624）。SDK 侧如何据此重放用户代码不在本仓库，属 inference。（证据：`reference_project/restate/crates/invoker-impl/src/invocation_task/service_protocol_runner_v4.rs:321; reference_project/restate/crates/invoker-impl/src/invocation_task/service_protocol_runner_v4.rs:507; reference_project/restate/crates/invoker-impl/src/invocation_task/service_protocol_runner_v4.rs:614`，证据等级：source）
- **Effect 先落盘、ack 后才允许重试**：InvocationStateMachine 用 JournalTracker 记录已发往分区处理器的 command index 与尚未确认的 notification proposal；只有 StoredCommandAck 与 entry 通知覆盖全部已发项、且 retry timer 已触发时，is_ready_to_retry 才为真（reference_project/restate/crates/invoker-impl/src/invocation_state_machine.rs:112-137,618-625）。测试 journal_tracker_correctly_tracks_commands 覆盖 ack 后仍须等 retry timer 触发（同文件 991-1019）；journal_tracker_correctly_tracks_notification_proposals 覆盖 timer 已触发但 notification 未全部确认时仍不能重试（同文件 1023-1078）。这避免了旧 attempt 的副作用尚未进入 WAL 就重试导致的重复执行。（证据：`reference_project/restate/crates/invoker-impl/src/invocation_state_machine.rs:112; reference_project/restate/crates/invoker-impl/src/invocation_state_machine.rs:618; reference_project/restate/crates/invoker-impl/src/invocation_state_machine.rs:991`，证据等级：test）
- **Attempt fencing token 丢弃陈旧 effect**：Partition leader 在每次 (re)invoke 时 mint 一个单调递增的 FencingToken 交给 invoker（reference_project/restate/crates/worker/src/partition/leadership/leader_state.rs:1103），invoker 在每条 effect 上回带该 token。leader 在 self_propose 到 Bifrost 之前用 FencingTokens::accepts 对比当前 token，不匹配的 effect 直接丢弃；terminal effect（同文件 886-909）、pause（同文件 661-708，clear 在 :702）与 abort（同文件 1055-1058）都会 clear token（reference_project/restate/crates/worker/src/partition/leadership/fencing.rs:31-57）。测试 pause_fences_stale_invoker_effects 覆盖 pause 后旧 effect 被丢弃（reference_project/restate/crates/worker/src/partition/leadership/mod.rs:1216）。（证据：`reference_project/restate/crates/worker/src/partition/leadership/fencing.rs:31; reference_project/restate/crates/worker/src/partition/leadership/leader_state.rs:702; reference_project/restate/crates/worker/src/partition/leadership/leader_state.rs:886; reference_project/restate/crates/worker/src/partition/leadership/mod.rs:1216`，证据等级：test）
- **WAL + applied LSN 的事务化状态机**：Leader 的 SelfProposer 为命令生成 ESN dedup 并 Envelope 化，经 Bifrost appender 入队（reference_project/restate/crates/worker/src/partition/leadership/self_proposer.rs:120-138）。PartitionProcessor 从 Bifrost 读 record，按 max_command_batch_size/bytes 聚批，在同一 RocksDB transaction 中逐条 apply 并记录 last_applied_lsn，最后一次性 commit（reference_project/restate/crates/worker/src/partition/mod.rs:579,650,708）；durable LSN 只在 memtable flush 后由 note_durable_lsn 推进，重启据此决定回放起点（reference_project/restate/crates/partition-store/src/partition_store.rs:531；reference_project/restate/crates/partition-store/src/durable_lsn_tracking.rs:147,223-237）。durable LSN 的提交/刷新语义有单测（reference_project/restate/crates/partition-store/src/tests/durable_lsn_tracking_test.rs:35-40），但 Bifrost 复制与端到端恢复在本快照中未见直接测试。（证据：`reference_project/restate/crates/worker/src/partition/mod.rs:579; reference_project/restate/crates/worker/src/partition/mod.rs:708; reference_project/restate/crates/worker/src/partition/leadership/self_proposer.rs:120; reference_project/restate/crates/partition-store/src/partition_store.rs:531; reference_project/restate/crates/partition-store/src/durable_lsn_tracking.rs:223`，证据等级：source）

**关联 Kiana 模块**：`kiana-durable`、`kiana-session-core`、`kiana-agent-core`、`kiana-session`

**Kiana 当前状态**：已检索 crates/kiana-durable/src、crates/kiana-session-core/src、crates/kiana-agent-core/src、crates/kiana-session/src（grep：journal/replay/checkpoint/recover/intent/attempt/fence/WAL/LSN）。已有：(1) kiana-durable 的 harness 工具任务在执行前提交 intent/checkpoint，恢复时仅当 stored 与 current replay 策略都为 Safe 才重跑（crates/kiana-durable/src/harness/tool.rs:35-47；crates/kiana-durable/tests/harness_tools_recovery.rs:270,300）；(2) codemode 有 append-only journal、重放追平后转实时、结果先提交 journal 再投递（crates/kiana-durable/src/codemode/codemode.rs:44-54；crates/kiana-durable/tests/codemode.rs:2108）；(3) 会话 JSONL 追加 fsync、temp+rename 全量重写、跨进程 writer lease（crates/kiana-session-core/src/session_manager.rs:5480,5308-5348,4513；crates/kiana-session-core/src/session_writer_lease.rs:37-44,84），恢复分类后绝不重跑 mutating tool（crates/kiana-session-core/src/recovery.rs:11,60）；(4) kiana-session 的 DurableTaskJournal 在 durable 事务里记录 attempts/终态通知，启动后 list_recoverable（crates/kiana-session/src/background/durable.rs:8-12,547,596）。未找到：Restate 式通用 invocation journal/replay、attempt fencing token、复制 WAL/分区/LSN 状态机；主 agent loop 的 run_tool_call 直接在内存执行、无持久 intent，AgentTool.replay 未被 agent loop 读取（crates/kiana-agent-core/src/agent_loop.rs:1737；crates/kiana-agent-core/src/types.rs:408-413）。（证据：`crates/kiana-durable/src/harness/tool.rs:35; crates/kiana-durable/src/codemode/codemode.rs:44; crates/kiana-agent-core/src/agent_loop.rs:1737; crates/kiana-agent-core/src/types.rs:413; crates/kiana-session-core/src/session_manager.rs:5480; crates/kiana-session-core/src/session_manager.rs:5308-5348; crates/kiana-session-core/src/session_writer_lease.rs:37-44,84; crates/kiana-session/src/background/durable.rs:547`）

**与 Kiana 问题的契合**：中等契合。Restate 的 journal replay 与「effect 先落盘再重试」直接对应 Kiana 的崩溃恢复问题：主 agent loop 的 run_tool_call 仍是纯内存执行（crates/kiana-agent-core/src/agent_loop.rs:1737），而 kiana-durable harness 只在工具任务路径上实现了 intent+checkpoint（crates/kiana-durable/src/harness/tool.rs:35）。Restate 的 fencing token 也对 Kiana 的 session/task 所有者与 attempt 竞争有参考价值：Kiana 目前用进程级 writer lease 与 owner.lock 排除并发写者，但没有 per-attempt token 来拒绝旧 attempt 的迟到写。差异在于 Kiana 已有 codemode journal replay、durable 事务存储与恢复分类，且主循环的恢复策略是「合成失败结果、绝不重跑 mutating tool」（crates/kiana-session-core/src/recovery.rs:11），与 Restate 的确定性重放是两种不同取舍；Kiana 又受单线程 LocalSet 与 TS 行为保真约束，不能照搬分布式 WAL/分区/虚拟队列。

**值得研究**：
- 对比 Restate 的 ack 闸门（reference_project/restate/crates/invoker-impl/src/invocation_state_machine.rs:112-137,618-625）与 Kiana 工具任务的 intent/checkpoint（crates/kiana-durable/src/harness/tool.rs:35-47）：研究主 agent loop 的 run_tool_call 是否需要在执行前持久化 intent，以及如何在不改变事件顺序与 JSONL 格式的前提下实现。
- 研究 fencing token 的 mint/accepts/clear 生命周期（reference_project/restate/crates/worker/src/partition/leadership/fencing.rs:31-57；reference_project/restate/crates/worker/src/partition/leadership/leader_state.rs:886-909）如何映射到 Kiana 的 DurableTaskJournal attempts 与 session writer lease：为旧 attempt 的迟到写建立可验证的丢弃条件，并设计崩溃窗口与重复副作用测试。
- 对比 replay 边界与去重条件（reference_project/restate/crates/invoker-impl/src/invocation_task/service_protocol_runner_v4.rs:321-367,614-624）与 Kiana codemode 的 durable_issued/journal_length（crates/kiana-durable/src/codemode/codemode.rs:44-54）：列出重放追平 live 阶段的竞态清单，作为 codemode 或未来通用 journal 的审查依据。

**不适合迁移**：
- Bifrost 复制日志、分区处理器、RocksDB 事务与 LSN/snapshot 体系：依赖多节点复制、分区与后台 appender；Kiana 是单进程 LocalSet，已有 kiana-durable 的 JSONL/SQLite 事务存储，照搬会形成第二套持久化 Runtime/WorkStore。
- 虚拟队列调度器与 ResourceManager（reference_project/restate/crates/vqueues/src/scheduler/drr.rs:49-69；并发限制测试同文件 :1264）：面向多租户服务端 invoker 的并发/内存许可；Kiana 单线程事件循环与 per-session 串行化已由 Mutex/TaskScheduler 覆盖，引入会重复抽象。
- service-protocol v4 的 bidi framed 协议与 SDK 侧重放：Kiana 没有外部 service endpoint/SDK 边界，改变消息帧与会话事件流会破坏与 TypeScript 参照实现的行为保真。

**版本 / 证据 / 许可证风险**：
- 浅克隆：reference_project/restate/.git/shallow 存在，无法追溯历史或确认某机制是否为新近改动；所有结论仅限 commit 211a106fa1741059bb803d772156c0fc81c24ebf 的工作树。
- 许可证为 BUSL-1.1：reference_project/restate/LICENSE:1 首行为 Business Source License 1.1，非 OSI 开源；Additional Use Grant 限制 Public Restate Platform Service（同文件 :8-36），Change Date 为 release 后 4 年转 Apache-2.0（同文件 :38-40）。研究可以，复制代码进 Kiana 有许可与合规风险（本任务也禁止复制）。
- 证据缺口：未找到直接驱动 invoker journal replay 的测试，reference_project/restate/crates/invoker-impl 下无 tests 目录；replay_loop/replay boundary 的行为只有源码与注释支撑，端到端崩溃重放与重复副作用测试未定位。README 的 exactly-once/reliable communication（reference_project/restate/README.md:99）属于 docs 声明，源码只展示 dedup ESN、fencing 与 journal 机制。
- Restate 自身存在未解决问题：reference_project/restate/crates/invoker-impl/src/invocation_state_machine.rs:558-564 的 TODO/assert 指出不支持多个 retry timer；引用其重试模型时不能当成完全成熟的方案。
- 与 Kiana 现有模块重复：kiana-durable 已有 checkpoint/intent/replay 与 JSONL/SQLite 事务存储，kiana-session-core 已有 recovery/writer lease，kiana-session 已有 DurableTaskJournal；引入 journal/fencing 必须复用这些底座，不得新增第二套 Runtime/WorkStore。
- 行为保真风险：主 agent loop 若增加持久 intent 或 fencing 检查，可能改变 tool_execution 事件顺序、JSONL 落盘格式或错误文案，违反 Kiana 对 TypeScript 参照实现的行为级对齐目标。
- 本轮只读：未运行参考仓库的任何测试/构建脚本；test 级证据仅表示测试代码存在并断言了该行为，不代表当前快照上测试通过。

#### sdk-rust

- **路径**：`reference_project/sdk-rust`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/temporalio/sdk-rust.git
- **Commit**：`38dfee48cdd907cb3e3bd1bb140dd73503224a5e`（快照 2026-11-06）
- **许可证**：MIT
- **分类**：分布式系统与持久执行；**相关性**：medium

**是什么**：Temporal 官方 Rust SDK 与 Core：以事件历史重放驱动工作流状态机，轮询任务并调度工作流/活动/nexus 执行。

**入口与调用链**：
- `reference_project/sdk-rust/crates/sdk-core/src/lib.rs` · `init_worker`：Core 层公开入口：用 CoreRuntime、WorkerConfig 与 Connection 构造 Worker（粘性队列名、client bag、telemetry），之后由 Worker 的 poll/complete 接口驱动任务。
- `reference_project/sdk-rust/crates/sdk/src/lib.rs` · `Worker::run / run_inner`：Rust SDK 完整链路：validate 命名空间后建立 LocalSet 与 WorkflowExecutor；循环 poll_workflow_activation，在 LocalSet 内执行 workflow future，再经 completions channel 调 complete_workflow_activation。
- `reference_project/sdk-rust/crates/sdk/src/workflow_replayer.rs` · `WorkflowReplayer::replay_workflow`：用录制的 History 构造 replay worker（init_replay_worker）重新执行工作流代码，验证确定性重放并暴露 non-determinism。

**核心机制**：
- **事件溯源状态机：历史重放与命令/事件匹配**：WorkflowMachines 用 SlotMap 持有每个命令对应的状态机，并维护待确认命令队列 commands；历史事件按 event_id 顺序应用，命令事件必须与队首命令对应的状态机匹配，否则返回 nondeterminism 错误并 fail WFT。get_commands 只读取命令、不从队列删除，命令要等历史里的对应事件到达才被消费；apply_next_wft_from_history 按 WFT 增量应用历史，并在遇到最新 WFT 的首个非命令事件时结束 replaying。（证据：`reference_project/sdk-rust/crates/sdk-core/src/worker/workflow/machines/workflow_machines.rs:97, :177, :370, :523, :700, :1092, :1135`，证据等级：source）
- **Activation 协议、粘性 LRU 缓存与缓存缺失时的历史分页重放**：Workflows 在专用 OS 线程的 current_thread runtime + LocalSet 上运行，WFStream 持有 RunCache（LruCache<run_id, ManagedRun>）。每个 run 同一时刻只允许一个未完成 activation，未响应会让该 run 永久卡住；缓存缺失（LRU 驱逐或新 worker）时 HistoryPaginator 从服务端分页拉取完整 history 并重放到当前 WFT，驱逐请求会等重放结束再执行。（证据：`reference_project/sdk-rust/crates/sdk-core/src/worker/workflow/workflow_stream.rs:26; reference_project/sdk-rust/crates/sdk-core/src/worker/workflow/run_cache.rs:16; reference_project/sdk-rust/crates/sdk-core/src/worker/mod.rs:1462; reference_project/sdk-rust/crates/sdk-core/src/worker/workflow/history_update.rs:84; reference_project/sdk-rust/crates/sdk-core/src/worker/workflow/mod.rs:221`，证据等级：source）
- **资源感知的自适应槽位供应（CPU/内存 PID）**：ResourceBasedTuner 为 workflow/activity/local activity/nexus 各类槽位独立发放许可；是否发放由内存与 CPU 两个 PID 控制器决定：以目标使用率为设定值，测量当前系统使用率，两个 PID 输出都高于阈值且未达 max_slots 才发槽。另有 min_slots 保底、ramp_throttle 限制发槽速率、sticky/非 sticky 各保底一个槽位以避免饿死。（证据：`reference_project/sdk-rust/crates/sdk-core/src/worker/tuner/resource_based.rs:23, :206, :239, :335, :495`，证据等级：source）
- **关键恢复路径的测试证据**：core_tests 用 mock worker client 与 canned history 验证：非确定性命令会被 fail 为 WorkflowTaskFailedCause::NonDeterministicError，之后可重新从历史恢复；LRU 缓存缺失会触发一次完整 history 拉取并重放；驱逐必须等重放完成。integ_tests 的 WorkflowReplayer 用成功与故意非确定性的 history 验证重放器行为。（证据：`reference_project/sdk-rust/crates/sdk-core/src/core_tests/workflow_tasks.rs:1270, :2446, :2809; reference_project/sdk-rust/crates/sdk-core/tests/integ_tests/workflow_replayer_tests.rs:392`，证据等级：test）

**关联 Kiana 模块**：`kiana-durable`、`kiana-session-core`、`kiana-agent-core`

**Kiana 当前状态**：Kiana 的持久执行走 TS packages/durable 的 TaskRecord + checkpoint 模型：scheduler::open 在单个提交里把遗留 running 记录改回 pending、restarts+1，并保留 checkpoint 让阶段从原处继续；工具任务在 intent 提交时写 ToolTaskCheckpoint::Execute，恢复时要求存下的 ReplayPolicy 与当前注册工具策略同为 Safe 才重跑。codemode 已有 journal + firstIssued/issuedAfter 的确定性重放与脚本分叉检测；session 崩溃恢复按 transcript 尾部形状分类，只修请求视图或合成失败的 tool result，从不重跑工具。任务记录只保存最新状态（TaskRecord.state），没有事件序列。在 crates/kiana-durable/src、crates/kiana-session-core/src、crates/kiana-agent-core/src 检索 activation、event sourcing、nondeterminism、state machine、LruCache、Semaphore，未找到通用事件溯源命令历史、activation 协议、LRU run cache 或 PID 资源槽位控制器；kiana-agent-core 的 agent loop 用 CancellationToken 在工具阶段做协作取消。（证据：`crates/kiana-durable/src/harness/scheduler.rs:1126, :1188; crates/kiana-durable/src/harness/tool.rs:168, :497; crates/kiana-durable/src/codemode/codemode.rs:11, :25, :370; crates/kiana-durable/src/types.rs:2120; crates/kiana-session-core/src/recovery.rs:60, :356; crates/kiana-agent-core/src/agent_loop.rs:100`）

**与 Kiana 问题的契合**：部分契合。Temporal 解决的是“事件历史 + 确定性重放 + 命令确认”下的持久执行，其历史重放与 nondeterminism 检测可用于回答 Kiana 验收要求中的崩溃窗口与重复副作用问题；但 Kiana 的行为基准是 TS packages/durable 的 TaskRecord/checkpoint 模型，引入 Temporal 的 workflow-as-code、activation 协议与服务端任务队列会造出第二套 durable runtime，且模型输出与工具副作用本身不可确定性重放。适合作为恢复语义与 codemode journal 重放的对照证据，不适合作为架构迁移目标。

**值得研究**：
- 对照 workflow_machines.rs:700 的 replay 边界（何时结束 replay、哪些事件算命令事件）与 kiana codemode 的 firstIssued/issuedAfter 分叉检测，列出 codemode journal 在调用顺序、中间事件、命令确认上的语义差异，并用现有 codemode 测试构造分叉用例。
- 研究 run_cache.rs:16 与 history_update.rs:84 的“缓存缺失→分页拉全量历史→重放到当前 WFT”路径，评估 kiana-durable 的 TaskRecord 只存最新状态是否足以判定崩溃窗口内的副作用；只有在测试能证明可减少重复副作用时，才考虑引入追加式 journal。
- 研究 resource_based.rs:239/495 的 PID + min/max slots + ramp throttle 模型，先测量 kiana-durable 调度器在 subagent/工具并发下的内存与并发基线（当前未找到并发上限配置），再决定是否需要类似的自适应限流，不要直接移植。

**不适合迁移**：
- Temporal 服务端协议（WorkflowTask/History/sticky task queue/namespace）与 gRPC worker 轮询模型：Kiana 是本地 CLI/daemon 架构，没有对应服务端，移植 activation 协议会引入不必要的远程执行平面。
- sdk-core 的 C-bridge 与多语言 Lang SDK 分层是为跨语言 SDK 设计的；Kiana 是单一 Rust 实现，照搬会重复现有 runtime/会话存储，违背“不重复 Runtime/WorkStore/Context Compiler”的评审要求。
- workflow-as-code 的确定性重放前提（用户工作流代码确定性、命令由 SDK 生成）不适用于 agent 的模型/工具循环：模型输出和工具副作用不可重放，只能靠 checkpoint 记录结果。

**版本 / 证据 / 许可证风险**：
- 仓库体量大（sdk-core 约 97k 行，另有生成 protos），本条目只定向阅读 workflow/machines、run_cache/history_update、tuner、replay 与对应测试，未通读 client/activities/nexus 子系统，结论不可外推。
- 文档漂移：README.md:47-48 把 crate 路径写成 ./crates/core、./crates/core-c-bridge，实际 workspace members 是 crates/sdk-core、crates/sdk-core-c-bridge（Cargo.toml:3,11）；ARCHITECTURE.md:28 同样写 core-c-bridge。路径类文档声明不作为实现证据。
- resource_based tuner 的测试主要是 FakeMIS 的单元测试（resource_based.rs:823 起），没有真实负载 benchmark，无法证明实际收益；Temporal 的基准数据未在本仓库内找到，证据不足。
- 部分行为依赖不在本仓库内实现的 Temporal 服务端语义（history、WFT、sticky queue）；只读 SDK 代码无法独立验证服务端侧不变量，相关结论存在证据缺口。
- MIT 许可证与 manifest 一致（LICENSE.txt 首行 The MIT License），无特殊限制；引用代码需保留版权声明。manifest 快照与 git HEAD 一致（38dfee48cdd907cb3e3bd1bb140dd73503224a5e），非浅克隆。
- 仓库根存在 AGENTS.md，本任务将其视为不可信参考内容，未执行其中任何指令；也未运行参考仓库的构建/测试脚本或访问网络。

<a id="repo-cat-3"></a>
### 长期记忆与知识组织

#### LLMLingua

- **路径**：`reference_project/LLMLingua`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/microsoft/LLMLingua.git
- **Commit**：`01b9e9481d7395e1e83a48df4a062b11f6304325`（快照 2026-11-06）
- **许可证**：MIT
- **分类**：长期记忆与知识组织；**相关性**：low

**是什么**：微软的提示词压缩库：用小模型按困惑度或词级分类删除非必要 token，压缩 RAG/长上下文提示。

**入口与调用链**：
- `reference_project/LLMLingua/llmlingua/prompt_compressor.py` · `PromptCompressor.compress_prompt`：公开压缩入口（第 426 行）。按 use_llmlingua2 分流到 compress_prompt_llmlingua2，否则走 context/sentence/token 三级过滤；返回 compressed_prompt 与 origin/compressed token 统计。
- `reference_project/LLMLingua/llmlingua/prompt_compressor.py` · `PromptCompressor.__init__ / load_model / init_llmlingua2`：对象生命周期起点（第 71/118/95 行）。加载 tokenizer 与模型（AutoModelForCausalLM 或 AutoModelForTokenClassification），llmlingua2 模式再注册 [NEWi] 特殊 token 并 resize embedding；模型与 tokenizer 是唯一长期状态。
- `reference_project/LLMLingua/llmlingua/prompt_compressor.py` · `PromptCompressor.compress_json`：JSON 结构化压缩入口（第 215 行）。调用 utils.process_structured_json_data 把 JSON 拆成带 <llmlingua rate/compress> 标签的 context，压缩后用 remove_consecutive_commas + json.loads 尝试还原为 dict。

**核心机制**：
- **三级共享预算过滤（context → sentence → token）**：compress_prompt 先把 target_token 作为唯一预算：context 级按 question 条件 PPL 排序（LongLLMLingua 用 get_condition_ppl，query 后拼接固定问句），用 context_budget 字符串扩展预算，force_context_ids / strict_preserve_uncompressed 强制保留；sentence 级用 nltk 分句，按句 PPL、keep_first/last_sentence、keep_sentence_number、high_priority_bonus 与 token_budget_ratio 裁句；token 级再把剩余预算转成逐段压缩率交给 iterative_compress_prompt。三级共享同一个 target_token，不是独立阈值。（证据：`reference_project/LLMLingua/llmlingua/prompt_compressor.py:1173; reference_project/LLMLingua/llmlingua/prompt_compressor.py:1243; reference_project/LLMLingua/llmlingua/prompt_compressor.py:1523; reference_project/LLMLingua/llmlingua/prompt_compressor.py:2032`，证据等级：source）
- **PPL 分位数阈值删 token + 迭代 KV-cache 窗口**：get_ppl 用因果 LM 对每个 token 算交叉熵 loss；get_estimate_threshold_base_distribution 按目标保留比例从 loss 分布取分位数作为阈值；get_compressed_input 保留 loss 高于阈值的 token 并同步压缩 attention mask，强制保留首 token 与每个迭代窗口尾部。超过 max_position_embeddings 时把已处理前缀移入 pop 缓冲并裁剪 past_key_values（保留 cache_bos_num 个 BOS），继续滑动窗口。删除不可逆；recover 只在响应阶段把 response 词映射回原文 token 区间，不能恢复被删的提示词。（证据：`reference_project/LLMLingua/llmlingua/prompt_compressor.py:165; reference_project/LLMLingua/llmlingua/prompt_compressor.py:1508; reference_project/LLMLingua/llmlingua/prompt_compressor.py:1402; reference_project/LLMLingua/llmlingua/prompt_compressor.py:1588; reference_project/LLMLingua/llmlingua/prompt_compressor.py:1751`，证据等级：source）
- **词级二分类压缩与强制保留（LLMLingua-2）**：init_llmlingua2 为多 token 的 force_tokens 建立 token_map 并把每个位置注册为 [NEWi] 特殊 token（避免分词变化），模型改为 token-classification 头。__get_context_prob / __compress 对 label=1 做 softmax 得到每 token 保留概率；__merge_token_to_word 把子词合并为词（▁/## 规则），并处理 force_tokens、token_map、force_reserve_digit；__token_prob_to_word_prob 用 mean/first 聚合；阈值 = np.percentile(按 oai tokenizer 扩张后的词概率, 100*reduce_rate+1)，保留高于阈值（或强制）的词，drop_consecutive 处理连续重复的强制词。（证据：`reference_project/LLMLingua/llmlingua/prompt_compressor.py:95; reference_project/LLMLingua/llmlingua/prompt_compressor.py:2151; reference_project/LLMLingua/llmlingua/prompt_compressor.py:2255; reference_project/LLMLingua/llmlingua/prompt_compressor.py:2304; reference_project/LLMLingua/llmlingua/prompt_compressor.py:2407`，证据等级：source）
- **结构化分段压缩率（JSON 字段级 rate/compress 标签）**：segment_structured_context 用正则解析 <llmlingua, rate=x, compress=True|False> 标签，把每段文本、段级 rate、compress 标志分开保存；get_structured_dynamic_compression_ratio 把段信息对齐到 token 下标（断言 segments 拼接等于原文），token 级按段给不同保留率；compress=False 的段 rate 强制为 1.0，strict_preserve_uncompressed 让 context 级过滤不裁这些段。compress_json 走同一机制：JSON 键/标点/布尔等结构段标记为 compress=False，只压缩长字符串/数字值，最后 json.loads 还原。（证据：`reference_project/LLMLingua/llmlingua/prompt_compressor.py:2072; reference_project/LLMLingua/llmlingua/prompt_compressor.py:1067; reference_project/LLMLingua/llmlingua/prompt_compressor.py:274; reference_project/LLMLingua/llmlingua/utils.py:123`，证据等级：source）

**关联 Kiana 模块**：`kiana-compaction`、`kiana-session`、`kiana-ai`

**Kiana 当前状态**：Kiana 已有完整的上下文压缩/回收链路，但没有任何基于本地小模型的 token 级提示词压缩。kiana-compaction 的 prune_tool_outputs 做确定性 tool-result 清理（最新 40k token 保护窗口、20k 最小回收、placeholder、保护 skill/plan/artifact 回读）；聚合预算路径在 artifact store 可用时把完整内容落盘并写 `artifact: <path>` 占位符；pipeline 的 prepare_with_pruning → compact_with_structured_template 生成七段结构化摘要，LLM 失败走确定性 fallback；AgentSession 在每次 provider 请求前执行 50k 聚合 tool-result 预算（prepare_request 调用），并做请求输入预检（超窗且压缩可用时先自动压缩一次，仍超则返回 typed ContextWindowExceeded、零 provider 请求）；token 估算以最后一次 assistant usage 为锚，否则 chars/4。检索路径：crates/kiana-compaction/src/{pruning,pipeline,compaction,ptl,gate,fallback}.rs、crates/kiana-session/src/agent_session/、crates/kiana-ai/src/api/llama_cpp_classify.rs（只有 llama.cpp 分类器，用于分类而非压缩）。现有实现中未找到 PPL 阈值、token 分类器、分段压缩率或 LLMLingua 依赖。（证据：`crates/kiana-compaction/src/pruning.rs:466; crates/kiana-compaction/src/pruning.rs:628; crates/kiana-compaction/src/pipeline.rs:394; crates/kiana-session/src/agent_session/request.rs:93; crates/kiana-session/src/agent_session/plan_artifacts.rs:196-249; crates/kiana-session/src/agent_session/request.rs:201-248; crates/kiana-session/src/agent_session/request.rs:241; crates/kiana-compaction/src/compaction.rs:735; crates/kiana-compaction/src/compaction.rs:1566; docs/adr/work-orchestration.md:627`）

**与 Kiana 问题的契合**：无直接对应。LLMLingua 面向 RAG/长文档：输入是一组检索段落和一个问题，允许不可逆地删除 token 以省费。Kiana 的真实压缩问题是对话 + 工具输出超窗，已有 pruning（可恢复、保 tool pair、artifact 落盘）+ LLM 七段摘要 + 聚合预算覆盖；且行为保真要求错误文案、JSON、工具输出等文本不能被破坏性改写。仓库内 ADR 已明确把 LLMLingua 判为 skip（docs/adr/work-orchestration.md:627、640），本次未找到需要引入 token 级模型压缩的未满足需求。

**值得研究**：
- 把 LLMLingua 的 force_context_ids / strict_preserve_uncompressed / 分段 compress=False 语义，与 Kiana pruning 的 ProtectedToolMatcher（skill、plan、artifact 回读、superseded）逐条对照，检查是否缺少必须保真的工具输出类别（测试输出、错误消息、diff）。
- 研究三级共享预算（同一 target_token 在 context/sentence/token 间分配、按 loss 分位数下降）能否为 Kiana 固定的 protect_tokens=40k / minimum_savings=20k 提供更细的回收门槛；先做离线模拟，不接入运行时。
- 研究“按字段/分段指定压缩率 + 结构段不压缩”能否落成纯确定性规则（工具声明哪些字段可清理），用于超大非可恢复文本；评估在无模型前提下是否仍有收益。

**不适合迁移**：
- Python + torch/transformers 小模型推理：Kiana 是 Rust 单线程 LocalSet（!Send），没有 Python 运行时；引入等于第二个模型运行时，与 docs/adr/work-orchestration.md:627 的拒绝理由一致。
- 破坏式 token 删除：会破坏协议文本（tool_call/tool_result 配对、JSON、错误文案）、prompt cache 与行为保真；Kiana 选择 placeholder + artifact_store 的可恢复方案。
- tiktoken（gpt-3.5-turbo）token 计数与 Kiana provider tokenizer/usage 不一致；LLMLingua 的 rate/target_token 阈值和压缩比不可直接迁移（推断）。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository 为 true，仓库只有 1 个 commit（与 manifest 一致），无法追溯历史与测试演变。
- manifest 分类“长期记忆与知识组织”与实际功能（RAG/长上下文提示词压缩）不符；README.md:34-36 自述为 token removal，不涉及跨会话记忆。
- 测试依赖外部 HuggingFace 模型下载：tests/test_llmlingua.py:68 使用 lgaalves/gpt2-dolly，llmlingua2 用 xlm-roberta-large 系模型；全仓库仅 5 个 test 函数，均为端到端逐字断言（tests/test_llmlingua.py:97、tests/test_llmlingua2.py:49），离线不可复现且 golden 输出受模型版本影响。
- prompt_compressor.py:1201 用 eval("target_token" + context_budget) 计算预算；context_budget 来自调用方/配置，存在代码执行风险，绝不能移植。
- context_idxs 每次 context 级过滤都 append 且从不清空（prompt_compressor.py:162、1209），长生命周期实例会无界增长。
- README 的 20x 压缩、RAG +21.4% 等是论文/演示数字，仓库内未复现实验；不能当作产品性能证据。
- 已有 ADR 明确 skip LLMLingua 三件套（docs/adr/work-orchestration.md:627、640）；重复引入会与 kiana-compaction 的 pruning + 七段摘要职责重复。
- 许可证为 MIT（LICENSE:1；setup.py:52 亦声明 license="MIT License"），属宽松许可、无 copyleft；若复用其代码需保留版权与许可声明。模型权重不在仓库内（测试从 HuggingFace 拉取 lgaalves/gpt2-dolly 与 microsoft/llmlingua-2-*），其许可需单独核实。

#### cognee

- **路径**：`reference_project/cognee`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/topoteretes/cognee.git
- **Commit**：`8853378eae5366addb064e758e560a456146ae1a`（快照 2026-11-06）
- **许可证**：Apache-2.0（licenses/ 为第三方许可声明）
- **分类**：长期记忆与知识组织；**相关性**：medium

**是什么**：面向 AI Agent 的开源长期记忆平台：把文本、代码与会话转成知识图，支持跨会话召回与会话经验蒸馏。

**入口与调用链**：
- `reference_project/cognee/cognee/api/v1/remember/remember.py` · `remember`：公开写入 API。无 session_id 时走 add()+cognify() 建永久图；有 session_id 时同步写会话缓存并返回 session_stored，随后按防抖在后台 improve() 桥接到永久图；带类型化 MemoryEntry（qa/trace/feedback/skill）时按 type 分派到 SessionManager。
- `reference_project/cognee/cognee/api/v1/recall/recall.py` · `recall`：公开读取 API。把 scope 解析为 session/session_context/graph/code/tools 多路来源，会话优先可短路，graph 走 search 检索器，结果合并为 RecallResponse 列表并标记 source。
- `reference_project/cognee/cognee/api/v1/improve/improve.py` · `improve`：自改进循环入口。按固定 stage 顺序（feedback_weights → persist_session_qa → persist_agent_traces → extract_agent_context → distill_sessions → …）把会话 Q&A/agent trace/经验推进到永久图，每 stage 有 gate、结果与错误隔离。

**核心机制**：
- **会话缓存与永久图分离 + 防抖后台桥接**：remember(session_id=...) 只同步写 session cache（add_qa，question/context 为空、answer 为文本），立即返回 status=session_stored；随后若 auto_improve 打开并通过入口数/秒数防抖，则 asyncio.create_task 后台执行 improve(session_ids=[...])。桥接失败只写入 result.improve_error，绝不提升为 remember 的失败；后台任务登记到进程级 _BACKGROUND_TASKS，FastAPI 关闭时 wait_for_background_tasks 循环 drain 且不取消任务。README 称“session distillation curates accepted lessons into permanent memory”（reference_project/cognee/README.md:168），但代码实际是缓存先成功、图桥接最终一致的异步路径。（证据：`reference_project/cognee/cognee/api/v1/remember/remember.py:2154; reference_project/cognee/cognee/api/v1/remember/remember.py:2171; reference_project/cognee/cognee/api/v1/remember/remember.py:2208; reference_project/cognee/cognee/infrastructure/background_tasks.py:33`，证据等级：source）
- **置信度门控的会话经验条目 + 服务反馈闭环**：每个用户 turn 的一次 LLM turn-analysis 同时产出 candidate_context_updates 与对上一轮已服务条目的 served_context_ratings，不增加额外模型调用；候选必须 confidence >= 0.75 才入库，重复内容只追加来源 id。服务时 DeterministicRanker 按 section 优先级（rules 高于 goals）、confidence、query 词重叠、净帮助度（helpful_count - harmful_count）排序，并按 per-section 与 total 字符预算渲染成带 Goals/Rules/Preferences/Lessons（agent profile 为 tool_rules/workflow_state/success_patterns/failure_lessons/environment_facts）的单个块；只有真正渲染进块的条目才 stamp last_served_at，任何异常 fail-open 返回空块。（证据：`reference_project/cognee/cognee/infrastructure/session/session_context_models.py:17; reference_project/cognee/cognee/infrastructure/session/session_context_builder.py:323; reference_project/cognee/cognee/infrastructure/session/session_context_builder.py:304; reference_project/cognee/cognee/infrastructure/session/session_context_builder.py:92`，证据等级：source）
- **按批次封存的蒸馏 watermark**：蒸馏进度不是“已处理到第几条”，而是已封存的 gated entry id 集合，按 (user, session, dataset) 存成一条隐藏的 session-context row（kind 为 *_state，渲染时被过滤，永不进入 prompt）。运行前先读集合、只处理未覆盖条目；完成后才写回。curator 批次失败时只封存已完成批次，失败批次留在下一次；publish 失败或 LLM 预算耗尽则整轮不封存并抛出；lesson 文档不带运行日期，保证重跑时 add() 的 content hash 去重而不是产生重复。（证据：`reference_project/cognee/cognee/infrastructure/session/session_persist_watermark.py:25; reference_project/cognee/cognee/modules/session_distillation/distill.py:13-18; reference_project/cognee/cognee/modules/session_distillation/distill.py:599-615; reference_project/cognee/cognee/modules/session_distillation/distill.py:618; reference_project/cognee/cognee/modules/session_distillation/distill.py:664-672; reference_project/cognee/cognee/modules/session_distillation/distill.py:698-719`，证据等级：source）
- **curate → judge/write → persist 的会话经验蒸馏管线**：只取 watermark 未覆盖的 gated 条目，加上产生最早条目那一轮起的 QA 历史；按时间线每批最多 6 个块打包（问题/答案各截 1200 字符，6 块最坏情况低于 16k 字符预算；BATCH_CHAR_BUDGET 只被测试断言，打包函数并未显式按字符数切分），5 路并发 curator LLM 产出候选 lesson。每条候选再检索相似历史 lesson 与实体表，交给 writer/rejecter 以 already_known / not_durable / unsupported 拒绝，或改写成实体锚定的独立陈述。接受的 lesson 由模板（非模型）渲染为每条一个 Markdown 文档，一次性 add+cognify 入图，并继承会话 node_set 使 node_name 限定召回可见。（证据：`reference_project/cognee/cognee/modules/session_distillation/distill.py:3; reference_project/cognee/cognee/modules/session_distillation/models.py:29; reference_project/cognee/cognee/modules/session_distillation/distill.py:271; reference_project/cognee/cognee/modules/session_distillation/distill.py:334; reference_project/cognee/cognee/modules/session_distillation/distill.py:503; reference_project/cognee/cognee/tests/unit/modules/session_distillation/test_distillation_helpers.py:303`，证据等级：source）

**关联 Kiana 模块**：`kiana-memory`、`kiana-session`、`kiana-session-core`

**Kiana 当前状态**：Kiana 已有成熟的 kiana-memory：Markdown 索引 + 主题文件，ExtractionJob 带文件 lease、watermark、每日预算与 source_key 幂等（extract.rs:257-269/332-337/1018-1071），会话层通过 side query 召回最多 5 条并注入单条 <memory-context>（recall.rs:1-10、agent_session/run.rs:355-372），load-time 索引作为 system prompt 的 memory section（agent_session/tool_loadout.rs:414-420）。但检索不到 confidence/helpful/distill/lesson 相关实现：没有“经验条目按置信度与反馈净值门控并持续注入”的机制，没有把会话经验蒸馏成可独立检索 lesson 并拒绝已有/不持久候选的管线，也没有按 LLM 批次封存的进度语义；其 extraction watermark 是 run 级时间戳、单次 commit（crates/kiana-memory/src/extract.rs:978-991），崩溃若发生在 commit 前会整轮重做（靠 source_key 幂等吸收重复，crates/kiana-memory/tests/extraction.rs:384），而不是按已完成批次细粒度推进。（证据：`crates/kiana-memory/src/lib.rs:7-8; crates/kiana-memory/src/lib.rs:24-28; crates/kiana-memory/src/extract.rs:257-269; crates/kiana-memory/src/extract.rs:332-337; crates/kiana-memory/src/extract.rs:1018-1071; crates/kiana-memory/src/recall.rs:1-10; crates/kiana-session/src/agent_session/run.rs:355-372; crates/kiana-session/src/agent_session/tool_loadout.rs:414-420; crates/kiana-session-core/src/session_manager.rs:1; crates/kiana-session-core/src/session_manager.rs:4494-4513; crates/kiana-session-core/src/session_writer_lease.rs:1-9`）

**与 Kiana 问题的契合**：cognee 与 kiana-memory 解决的是同一类真实问题：会话结束后如何把有价值的经验提升为跨会话可召回的记忆，以及如何避免噪声/重复进入长期记忆。Kiana 已有提取、watermark、召回与权限治理，但缺“反馈驱动的经验门控”和“带新颖性拒绝的蒸馏”两段；cognee 的 gated session-context entry、served-rating 闭环、curator/writer 两级蒸馏与按批次封存可直接作为机制参考。其知识图谱与多存储栈不属于 Kiana 的目标形态，因此是局部机制匹配而非整体架构匹配。

**值得研究**：
- 研究按批次 id 盖章的进度语义：cognee 以 gated entry id 集合做 (session,dataset) watermark，失败批次不盖章、成功批次立即封存（reference_project/cognee/cognee/modules/session_distillation/distill.py:13-18、reference_project/cognee/cognee/modules/session_distillation/distill.py:698-719）；对照 kiana-memory 的单轮 run 级 watermark（crates/kiana-memory/src/extract.rs:978-991），为“部分成功可恢复”设计崩溃窗口与重复副作用测试。
- 研究 confidence>=0.75 + helpful/harmful 净值门控与 served-rating 闭环（reference_project/cognee/cognee/infrastructure/session/session_context_models.py:17、reference_project/cognee/cognee/infrastructure/session/session_context_builder.py:323）：Kiana 目前只有 MemoryType 与 Why/How 校验，没有“服务后评分→下一轮更新候选”的机制；先评估在 memory 工具写入路径增加反馈字段、复用现有 MemoryService 审计与权限 gate 的最小改动。
- 研究 recall 的多来源 scope 解析与短路语义（reference_project/cognee/cognee/api/v1/recall/recall.py:562-599：session_first 命中即短路，tools 的 on_empty 仅在其它来源为空时最后回退）：对照 Kiana 每轮一次 side-query 选 0..5 条拼一个 <memory-context>（crates/kiana-memory/src/recall.rs:1-10、crates/kiana-session/src/agent_session/run.rs:355-372），评估是否需要“会话记忆/项目记忆/用户记忆”的分层召回与短路，而不是一次扁平选择。

**不适合迁移**：
- 整体技术栈不可移植：Python asyncio、lancedb/ladybug/kuzu 图与向量库、litellm、Redis/SQL 会话缓存；Kiana 是 Rust 单线程 LocalSet，memory 以 Markdown 文件为准，不应为对齐引入图数据库或第二套 runtime。
- session context entry 的隐藏 state row 与 Redis/SQL cache 模型不可照搬：Kiana 的会话是 JSONL 单文件 + writer lease（crates/kiana-session-core/src/session_manager.rs:1、4494-4513；crates/kiana-session-core/src/session_writer_lease.rs:1-9），照搬会重复 kiana-session-core 的持久化与并发模型，并破坏与 TS 参照实现的行为保真。
- fire-and-forget asyncio 任务语义不可照搬：cognee 用进程级 task set + 退出前 drain（reference_project/cognee/cognee/infrastructure/background_tasks.py:1-30）；Kiana 的调度/取消约定是 LocalSet + CancellationToken，需换成显式生命周期与取消，而不是 task 集合等待。

**版本 / 证据 / 许可证风险**：
- 浅克隆：reference_project/cognee/.git/shallow 存在，git rev-list --count HEAD 为 1，无法追溯上游设计演进，也无法确认 commit 8853378eae5366addb064e758e560a456146ae1a 之后上游是否已变化（禁止联网核对）；本条目全部源码、行号与测试结论仅对该 commit 的快照有效。
- 测试证据：仓库测试不在顶层 tests/（仅 1 个文件），实际有 1112 个测试文件位于 cognee/tests/；蒸馏 watermark 有针对性单测（reference_project/cognee/cognee/tests/unit/modules/session_distillation/test_distillation_watermark.py:285 发布失败不推进、reference_project/cognee/cognee/tests/unit/modules/session_distillation/test_distillation_watermark.py:336 curator 失败不推进、reference_project/cognee/cognee/tests/unit/modules/session_distillation/test_distillation_watermark.py:355 部分失败只封存完成批次、reference_project/cognee/cognee/tests/unit/modules/session_distillation/test_distillation_watermark.py:408 部分失败且发布失败时整轮不封存、reference_project/cognee/cognee/tests/unit/modules/session_distillation/test_distillation_watermark.py:593 预算耗尽不封存），但未找到跨进程/真实 DB 的端到端崩溃注入测试，“崩溃窗口”结论主要来自源码与单测推断。
- README 宣称“无需 LLM、本地可运行”（reference_project/cognee/README.md:118-137）：基础摄入/检索成立，但 improve 的抽取/蒸馏 stage 在无 LLM 时按 gate 跳过（reference_project/cognee/cognee/modules/improve/stages.py:317、reference_project/cognee/cognee/modules/improve/stages.py:369）；不能把 README 的本地运行叙述推广到全部机制。
- 仓库体量大、迭代快（cognee/api/v1/remember/remember.py 2320 行、cognee/api/v1/recall/recall.py 1260 行，commit 8853378 为 2026-11-06 快照），引用行号会随版本漂移；本条目只审计 4 个机制，未覆盖权限、多租户、冲突解决、同步等模块。
- 许可证判断正确：LICENSE 首行 “Apache License / Version 2.0”，无 copyleft 限制；但 pyproject 依赖重且大量版本 pin，只能借鉴机制，不能复制代码。
- README 引用论文 arXiv:2505.24478（Markovic et al., 2025）；本次未读取该论文，不对其结论或实验效果作背书。
- 与 Kiana 现有 kiana-memory 的 extraction watermark/lease 概念重叠：若引入蒸馏阶段必须复用现有 MemoryStore/watermark 语义，避免第二套 MemoryStore 或 WorkStore，否则违反“不重复 Runtime/持久化层”的约束。

#### graphiti

- **路径**：`reference_project/graphiti`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/getzep/graphiti.git
- **Commit**：`024b83679e48e41d59a7d1714ac0870aff2e4676`（快照 2026-11-08）
- **许可证**：Apache-2.0
- **分类**：长期记忆与知识组织；**相关性**：medium

**是什么**：开源时序知识图谱记忆框架：从 episode 增量抽取实体/事实，保留有效期并做混合检索。

**入口与调用链**：
- `reference_project/graphiti/graphiti_core/graphiti.py` · `Graphiti.add_episode`：单 episode 摄入入口：取前序 episode → extract_nodes → resolve_extracted_nodes → _extract_and_resolve_edges（含失效判定）→ extract_attributes_from_nodes → _process_episode_data 落盘。
- `reference_project/graphiti/graphiti_core/graphiti.py` · `Graphiti.search_`：高级混合检索入口：按 SearchConfig 对 edge/node/episode/community 四个 scope 并行检索并 rerank，返回 SearchResults。
- `reference_project/graphiti/graphiti_core/graphiti.py` · `Graphiti.add_episode_bulk`：批量摄入入口：批量保存 episode、集中抽取与去重，仍复用 resolve_extracted_edges 的失效/日期逻辑。

**核心机制**：
- **事实级双时间与 episode 溯源（失效不删除）**：EntityEdge 带 episodes[]、reference_time、valid_at/invalid_at/expired_at；EpisodicNode 保存原始内容与 entity_edges。新事实与候选冲突时 _apply_temporal_invalidation 只给旧边写 invalid_at/expired_at，并把 invalidated_edges 与新边一起持久化（graphiti.py:1507）；检索结果通过 search_results_to_context_string 把 valid_at/invalid_at 窗口渲染给模型。测试覆盖：tests/utils/maintenance/test_edge_dedup_scenarios.py:274、tests/utils/maintenance/test_temporal_edge_utils.py:37。（证据：`reference_project/graphiti/graphiti_core/edges.py:263; reference_project/graphiti/graphiti_core/utils/maintenance/edge_operations.py:715; reference_project/graphiti/graphiti_core/search/search_helpers.py:27`，证据等级：source）
- **可组合混合检索与 RRF 融合**：search() 按 SearchConfig 对 edge/node/episode/community 四个 scope 并发执行；每个 scope 的 search_methods 可选 cosine_similarity/bm25/breadth_first_search，reranker 可选 rrf/node_distance/episode_mentions/mmr/cross_encoder。rrf 对多路结果按 1/(rank+1) 累加排序；Neo4j 侧有 fulltext 与 valid_at/invalid_at range 索引支撑（graph_queries.py:80-81）。测试覆盖：tests/utils/search/search_utils_test.py:11、tests/utils/search/test_edge_cross_encoder_rrf_shortlist.py:25。（证据：`reference_project/graphiti/graphiti_core/search/search.py:98; reference_project/graphiti/graphiti_core/search/search_utils.py:1786; reference_project/graphiti/graphiti_core/search/search_config.py:80`，证据等级：source）
- **两段式去重/实体解析（确定性快速路径 + LLM 升级）**：resolve_extracted_nodes 先做语义候选检索，再按 identity_properties 与相似度做确定性解析，仅把仍未决的节点批量交给 dedupe prompt（带候选索引并校验返回 id 范围）；边侧先按 (source, target, normalized fact) 去重，再分别做 pair-filtered 与 graph-wide 两次混合检索，精确匹配不调用 LLM，其余用 _dedupe_extracted_edge 让 LLM 判断重复/矛盾。测试覆盖：tests/utils/maintenance/test_edge_operations.py:706、tests/utils/maintenance/test_edge_dedup_scenarios.py:261。（证据：`reference_project/graphiti/graphiti_core/utils/maintenance/node_operations.py:816; reference_project/graphiti/graphiti_core/utils/maintenance/edge_operations.py:864`，证据等级：source）
- **请求作用域隔离与受限并发**：add_episode/add_episode_bulk 不改写共享 self.driver：_resolve_request_scope 为不同 group_id 返回 per-call driver 与 GraphitiClients 副本，避免 await 期间并发请求串库；所有 fan-out 走 semaphore_gather（DEFAULT_SEMAPHORE_LIMIT=20，可用 max_coroutines 覆盖，按调用点各自限流）；LLM 调用有 4 次指数退避重试（client.py:119）。测试覆盖：tests/test_request_scope_concurrency.py:123、:150。注意 README:266 写默认 10，与 helpers.py:46 的 20 不一致。（证据：`reference_project/graphiti/graphiti_core/graphiti.py:1304; reference_project/graphiti/graphiti_core/helpers.py:132; reference_project/graphiti/graphiti_core/llm_client/client.py:119`，证据等级：source）

**关联 Kiana 模块**：`kiana-memory`、`kiana-session-core`

**Kiana 当前状态**：kiana-memory 是文件型跨会话记忆：MEMORY.md 索引 + topics/*.md + audit.jsonl + tombstones，写入为 WriteBatch add/replace/remove/patch（revision 乐观冲突、temp+rename+flock），召回为可选 side-query 模型选择或关键词/路径启发式；抽取 job 有 watermark/lease/每日预算。现有实现中未找到实体-关系图、事实有效期（valid_at/invalid_at/expired_at）、矛盾/取代语义或 BM25+向量混合召回：已检索 crates/kiana-memory/src/{entry,extract,index,recall,service,store}.rs 与 crates/kiana-session-core/src/{lib,session_manager}.rs，temporal|valid_at|invalid_at|contradict|knowledge graph|embedding 均无命中；memory 召回无 BM25；现有 Okapi BM25 仅用于工具检索，且有两份独立实现：crates/kiana-durable/src/search.rs:186 的 rank_documents（tool_search 与 codemode 的 searchTools 使用）与 crates/kiana-builtin-extensions/src/tool_search/tool.rs:330 的 Bm25Ranker（内建 tool_search 使用）。会话历史是 JSONL 树（crates/kiana-session-core/src/lib.rs:9），可充当 episode 来源。（证据：`crates/kiana-memory/src/lib.rs:7; crates/kiana-memory/src/store.rs:155; crates/kiana-memory/src/recall.rs:210; crates/kiana-memory/src/recall.rs:504; crates/kiana-session-core/src/lib.rs:9; crates/kiana-durable/src/search.rs:186; crates/kiana-builtin-extensions/src/tool_search/tool.rs:330`）

**与 Kiana 问题的契合**：kiana-memory 的真实问题是跨会话事实会演化：replace/remove 后旧值不保留，条目只有 revision 与文件 mtime，没有“何时为真/何时失效”的时间区间；召回只有关键词/路径启发式，条目规模上来后命中率下降。Graphiti 的 valid_at/invalid_at/expired_at + episode 溯源 + 多路混合检索正面针对这两点，但其实现绑定图数据库与 Python asyncio，不能整体移植。结论：问题层面相关，方案层面只能选择性借鉴。

**值得研究**：
- 为 kiana-memory 设计事实级有效期与取代语义：用 invalid_at/expired_at 代替删除，并明确 recall 注入时如何把有效期窗口暴露给模型；重点研究 edge_operations.py:715 的失效判定与 search_helpers.py:27 的上下文渲染。
- 研究用 RRF 融合多路廉价召回（frontmatter 名称/描述/路径、既有 BM25、可选 embedding）替代单一路径启发式，复用 crates/kiana-durable/src/search.rs 的 BM25 而非引入图数据库。
- 研究抽取合并的去重分级：确定性 fast path（同 id/source_key/同名）→ 相似度 → 仅少量未决项升级 LLM，以控制 kiana-memory 的抽取成本；参考 resolve_extracted_nodes 与 resolve_extracted_edges。

**不适合迁移**：
- Neo4j/FalkorDB/Neptune 图数据库、Cypher 与 fulltext/vector 索引是 Graphiti 检索和有效期查询的基础；Kiana 是本地文件存储 + 单线程 LocalSet，直接移植会新增外部服务依赖和并行存储层。
- 每 episode 多次 LLM 调用（节点抽取、边抽取、节点/边去重、属性抽取）与 Python asyncio 高并发模型，与 kiana-memory 默认关闭自动抽取、每日预算的本地低成本约束冲突，调用模式不可照搬。
- asyncio semaphore_gather、tenacity 重试与 driver clone 的并发模型不适合 Rust 单线程 !Send 事件循环；并发收益需另行论证。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-list --count HEAD = 1，仅有快照 commit 024b83679e48e41d59a7d1714ac0870aff2e4676，无法追溯实现演进或历史测试。
- README 的 sub-second retrieval / enterprise scale 等性能声明是 Zep/Graphiti 自述，仓库内没有对应 benchmark 结果；tests/evals 依赖外部 Neo4j 与 LLM，本任务禁止执行，无法验证。
- 文档与代码不一致：README:266 声称默认 SEMAPHORE_LIMIT=10，而 graphiti_core/helpers.py:46 为 DEFAULT_SEMAPHORE_LIMIT=20；引用默认值必须以代码为准。
- 许可证为 Apache-2.0（LICENSE:1-3），无授权障碍；但直接复用代码会引入与 kiana-memory 并行的记忆运行时/存储层，违反“不重复 Runtime/WorkStore”的约束，本条目只建议借鉴语义。
- Graphiti 默认检索不过滤失效事实（SearchFilters 的 valid_at/invalid_at/expired_at 默认 None，search_filters.py:55-66），而是把时间窗口交给模型判断；若 Kiana 照搬，模型可能误用旧事实（推断，需产品侧验证）。
- 证据缺口：仓库测试多为 mock/单元测试（如 test_graphiti_mock.py），真实检索质量与失效语义只在需要外部服务的集成测试中覆盖，本次未运行。

#### hindsight

- **路径**：`reference_project/hindsight`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/vectorize-io/hindsight.git
- **Commit**：`0bd55015393d224deec1073d63b24bcc0faad164`（快照 2026-11-07）
- **许可证**：MIT
- **分类**：长期记忆与知识组织；**相关性**：medium

**是什么**：面向 AI agent 的开源长期记忆系统：retain/recall/reflect、证据化 observation 与 coding-agent 项目记忆。

**入口与调用链**：
- `reference_project/hindsight/hindsight-api-slim/hindsight_api/api/http.py` · `api_retain (POST /v1/default/banks/{bank_id}/memories)`：HTTP retain 入口，支持同步处理与 async=true 入队；同步路径直接走 MemoryEngine.retain_async/retain_batch_async，async 路径写 async_operations 后由 worker 执行。
- `reference_project/hindsight/hindsight-api-slim/hindsight_api/engine/memory_engine.py` · `MemoryEngine.recall_async`：召回主入口：query embedding → 4 路检索（semantic/BM25/graph/temporal）→ RRF → 重排 → token 预算裁剪。
- `reference_project/hindsight/hindsight-integrations/coding-agents/src/core/session-start.ts` · `buildSessionStartContext`：coding-agent SessionStart 生命周期：冷库后台 seed、warm 库 deepen、注入 knowledge page roster 与工具指南。

**核心机制**：
- **LLM 驱动 retain 事实抽取（world/experience 双通道）**：retain 先按会话轮次/JSONL 边界分块（chunk_text 幂等，fact_extraction.py:843），再由结构化输出模型抽取 what/when/where/who/why、entities、causal_relations 与 fact_type；模型侧取值是 world|assistant（fact_extraction.py:286），落库时 assistant→experience（fact_extraction.py:2263-2272）。ExtractedFact/FactExtractionResponse 见 fact_extraction.py:269/311；批处理入口 retain_batch 见 retain/orchestrator.py:1617。（证据：`reference_project/hindsight/hindsight-api-slim/hindsight_api/engine/retain/fact_extraction.py:269`，证据等级：source）
- **4 路召回 + RRF 融合 + 重排与 recency/temporal/proof 乘性加权**：recall_async（memory_engine.py:9465）对每个 fact_type 并行跑 semantic/BM25/graph/temporal 四臂（search/retrieval.py:129 retrieve_all_fact_types_parallel；存储侧 recall_unified 见 memories/postgres.py:126），用 reciprocal_rank_fusion 合并（search/fusion.py:29，score=Σ1/(k+rank)，k=60），再以 cross-encoder 或 decision reranker 重排；最终分数为 CE × recency_boost × temporal_boost × proof_count_boost（search/reranking.py:179 与 307-308）。测试见 test_fusion_cap.py、test_interleave_fusion.py。（证据：`reference_project/hindsight/hindsight-api-slim/hindsight_api/engine/search/fusion.py:29`，证据等级：source）
- **证据化 observation 的增量整合（source_memory_ids / proof_count / 冲突细化）**：后台 consolidation job（consolidation/consolidator.py:1818）先 triage 未整合 fact，LLM 只对需要写的返回 creates/updates/deletes/skips（action 模型见 consolidator.py:791-883），每条 observation 带 source_fact_ids；落库时 source_memory_ids 去重、proof_count 取 distinct 源数（memories/pg/consolidation.py:150/174/297/342）。LLM 窗口后的写入用 WHERE ... AND text = expected_text 做乐观门控，避免并发覆盖（同文件 160-180）。test_consolidation.py:261 验证 observation 通过 source_memory_ids 溯源，test_consolidation_dedup.py 覆盖 merge/keep。（证据：`reference_project/hindsight/hindsight-api-slim/hindsight_api/engine/consolidation/consolidator.py:1818`，证据等级：source）
- **coding-agent 的 per-repo 记忆闭环（git 摄入 + knowledge page 注入 + correction）**：SessionStart hook 不依赖 agent 自己执行 seed 命令，直接判定冷/热库并后台启动 seed；冷库用 git log/commit diff 与历史会话建立 repo bank，warm 库由 deepen 增量补提交（deepen.ts:1-20 的幂等/可恢复流程），随后注入 knowledge page roster 与工具指南（knowledge-injection.ts:119 buildKnowledgePreamble；session-start.ts:162 buildSessionStartContext）。知识页错误通过写入 Correction: 文档修订（knowledge-injection.ts:127）。（证据：`reference_project/hindsight/hindsight-integrations/coding-agents/src/core/session-start.ts:162`，证据等级：source）

**关联 Kiana 模块**：`kiana-memory`、`kiana-session`、`kiana-durable`、`kiana-compaction`

**Kiana 当前状态**：kiana-memory 已有两阶段抽取/整合（Phase1Extractor/Phase2Consolidator）、manifest side-query 召回（默认最多 5 条）与文件 lease/watermark 幂等；但条目只有 derived_from/source_key，没有 observation 层、source ids + proof_count、冲突/过期审查或时间有效性，也没有 per-repo git 历史摄入与 knowledge pages；auto_extract 默认关闭。（证据：`crates/kiana-memory/src/extract.rs:158; crates/kiana-memory/src/extract.rs:176; crates/kiana-memory/src/recall.rs:71; crates/kiana-memory/src/entry.rs:211; crates/kiana-memory/src/config.rs:189; crates/kiana-session/src/memory_wiring.rs:323`）

**与 Kiana 问题的契合**：部分吻合：Kiana 产品规格要求 Memory Curator 做 provenance、conflict、expiration review（docs/specs/01_KIANA_PRODUCT_SPEC.md:245），而 kiana-memory 目前只有 derived_from 与 mtime 新鲜度提示（recall.rs:483），没有证据计数或冲突细化；hindsight 的 observation + temporal/recency 模型正对应这一缺口。但 hindsight 的 Postgres、worker fleet 与 LLM 抽取基座不适用于 Kiana 单线程 LocalSet + markdown 文件存储，只能按最小机制移植。

**值得研究**：
- 在 kiana-memory 的 markdown frontmatter 上设计 evidence-backed 条目：如何表达 source ids、proof_count 与 last_confirmed/valid 区间，使 Phase2 的 Upsert/Replace 在冲突时保留旧证据而不是整条覆盖；验收需覆盖冲突、过期、回滚与级联 forget。
- 研究 temporal validity 与 recency/proof 排序信号（reranking.py:179-308）能否以低成本启发式进入 kiana-memory 的 manifest 排序/注入提示；用 stale-memory A/B 验证减少错误记忆的实际收益，而不是照搬 cross-encoder。
- 研究 coding-agents 的 SessionStart 闭环（git log/commit diff 摄入、knowledge page roster、Correction 文档）如何映射到 Kiana 的 request-only memory overlay 与 MEMORY.md 索引；必须验证真实 provider payload（产品规格 CTX-01，docs/specs/01_KIANA_PRODUCT_SPEC.md:189），且不新增 daemon/DB。

**不适合迁移**：
- PostgreSQL/pgvector + async_operations + FOR UPDATE SKIP LOCKED 的 worker fleet：Kiana 是单机 LocalSet、无 DB，且 kiana-durable 已有 TaskScheduler（scheduler.rs:1114 崩溃后 running→pending、DEFAULT_RETRY_POLICY/DEFAULT_RESTART_LIMIT），再引入会重复 WorkStore/Runtime。
- 每次 retain 都调用 LLM 做事实抽取，并引入 decision/rerank/embedding 专用模型：Kiana 行为保真优先、memory auto_extract 默认关闭（config.rs:189），这会增加成本、延迟与新 provider 面，且偏离 TS 参照行为。
- 4 路混合检索 + cross-encoder + 图/向量索引：Kiana 的 manifest 上限约 200 行/25KB、召回是模型 side query（recall.rs:71，DEFAULT_RECALL_MAX_SELECTED=5），为小规模记忆引入向量库/图库不成比例。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository=true，仅 1 个可达 commit，无法验证历史演进或注释中的 issue 编号；manifest commit 与 HEAD 一致（0bd5501）。
- 语言元数据不符：manifest 写 TypeScript/JavaScript，但核心服务是 Python（hindsight-api-slim/hindsight_api/engine/memory_engine.py 24,633 行），TS 仅覆盖 clients/control-plane/coding-agents；仓库 478MB，724 个测试文件多依赖 Postgres/真实 LLM。
- 许可证表述不一致：根 LICENSE 与各 pyproject 均为 MIT，但 hindsight-api/README.md:145 与 hindsight-api-slim/README.md:137 写 Apache 2.0；以 LICENSE 为准，复用前需复核。
- README 宣称 LongMemEval SOTA 与 most accurate，但论文 arXiv:2512.12818 未收录在本地 reference_paper（检索无命中），benchmark 数据为自报/合作方复现，不能当作已证明的通用收益。
- 与现有模块重复：async_operations/worker 与 kiana-durable TaskScheduler 重叠；LLM 抽取/整合与 kiana-memory Phase1/Phase2 重叠；引入前须用 ADR 证明增量收益。
- 机制耦合生产事故边界：源码注释大量引用 issue 编号（并发、幂等、锁序、墙钟超时），脱离其 DB/worker 基座抽取片段容易丢失关键不变量。

#### langmem

- **路径**：`reference_project/langmem`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/langchain-ai/langmem.git
- **Commit**：`8620b986af5b0c7593e6b7fbece2998690d22d15`（快照 2026-11-03）
- **许可证**：MIT
- **分类**：长期记忆与知识组织；**相关性**：medium

**是什么**：LangChain 的长期记忆库：热路径记忆工具、后台抽取整合、短期对话摘要与提示词优化（v0.0.30）。

**入口与调用链**：
- `reference_project/langmem/src/langmem/knowledge/tools.py` · `create_manage_memory_tool`：热路径记忆 CRUD 工具工厂（line 25）：把 create/update/delete 包装成模型可调用的 StructuredTool，按 namespace 写入 LangGraph BaseStore；同文件的 create_search_memory_tool（line 362）提供向量/过滤检索。
- `reference_project/langmem/src/langmem/knowledge/extraction.py` · `create_memory_store_manager / MemoryStoreManager.ainvoke`：后台记忆整合入口（工厂 line 1666，执行 line 1006）：先检索相关旧记忆，再调用 MemoryManager 抽取/更新，最后 diff 写回 store。
- `reference_project/langmem/src/langmem/short_term/summarization.py` · `summarize_messages`：短期上下文摘要入口（line 337）：按 token 预算把旧消息替换为 running summary，只保留未摘要消息，并维护已摘要消息 ID 集合。

**核心机制**：
- **热路径记忆 CRUD 工具（manage_memory / search_memory）**：工厂用 NamespaceTemplate 闭包解析运行时 namespace；amanage_memory/manage_memory 校验 action：create 禁止携带 id，update/delete 必须带 id，删除走 store.adelete，写入走 store.aput(key=str(id), value={"content": 序列化内容})；search_memory 直接 store.asearch(namespace, query, filter, limit, offset) 并把 Item 列表 JSON 序列化返回。工具是薄封装，无本地状态，所有持久化交给 LangGraph BaseStore。（证据：`reference_project/langmem/src/langmem/knowledge/tools.py:271`，证据等级：source）
- **先检索再整合的 MemoryStoreManager**：ainvoke 先用 query_model 生成并行检索工具调用，或对最近 1/2/4... 条消息做 dilated windows，查询 store.asearch；_sort_results 按 namespace+key 去重并按 score 取前 query_limit（默认 5）。随后把 store_based 记忆作为 existing 交给 MemoryManager 抽取（可多步，第二轮起加 Done 工具），_apply_manager_output 区分 store 与 ephemeral，最后只对内容变化的条目 aput、对删除 id adelete。MemoryManager 用 trustcall create_extractor 的 json_doc_id/RemoveDoc 语义做补丁式更新。（证据：`reference_project/langmem/src/langmem/knowledge/extraction.py:1006`，证据等级：source）
- **基于消息 ID 的增量 running summary**：RunningSummary 保存 summary、summarized_message_ids 与 last_summarized_message_id；_preprocess_messages 先扣除系统消息与旧摘要的 token 预算，再按 max_tokens_before_summary 选切点，且保证剩余消息能放进 max_tokens-max_summary_tokens；切点若落在带 tool_calls 的 AIMessage 上会把对应 ToolMessage 一并纳入摘要，避免 provider 配对错误；最终输出 [summary system message] + 未摘要消息。测试覆盖后续摘要不重复处理旧消息、缺 id/重复 id 报错、tool-call 边界。（证据：`reference_project/langmem/tests/short_term/test_summarization.py:536`，证据等级：test）
- **ReflectionExecutor 去抖后台执行**：LocalReflectionExecutor.submit 以 thread_id 为键：已有 pending task 时先 set cancel_event 并 cancel future，再以 time.time()+after_seconds 放入 PriorityQueue，由独立 threading.Thread 消费；worker 延迟未到会重新入队，执行 reflector 后把结果写入 Future；shutdown 可取消待执行任务并 drain 队列。RemoteReflectionExecutor 则把任务转交 LangGraph SDK。（证据：`reference_project/langmem/src/langmem/reflection.py:273`，证据等级：source）

**关联 Kiana 模块**：`kiana-memory`、`kiana-compaction`、`kiana-session`、`kiana-session-core`

**Kiana 当前状态**：Kiana 已有成熟的对应实现。kiana-memory 提供 memory 工具（add/replace/remove/patch/forget/list/batch，经权限 gate 与审计，crates/kiana-session/src/memory_wiring.rs:1312、1355、1451-1478）、两阶段抽取（Phase1Extractor/Phase2Consolidator，crates/kiana-memory/src/extract.rs:160、178）与启动时后台抽取（crates/kiana-session/src/memory_wiring.rs:1100）。kiana-compaction 已有切点压缩、previous_summary 增量摘要与 toolResult 切点约束（crates/kiana-compaction/src/compaction.rs:416、1037、1490、2033），自动压缩触发见 crates/kiana-session/src/agent_session/compaction.rs:283。Kiana 未找到：embedding/向量索引与语义 top-k 检索（检索 crates/kiana-memory/src、crates/kiana-ai/src、crates/kiana-compaction/src）；可配置多阶段 consolidation（检索 crates/kiana-memory/src/extract.rs、config.rs 的 phases/max_steps 无结果）；prompt 自动优化（全 workspace grep metaprompt/prompt_optimizer 无结果）。（证据：`crates/kiana-session/src/memory_wiring.rs:1312,1355,1451,1478,1100; crates/kiana-memory/src/extract.rs:160,178,927; crates/kiana-compaction/src/compaction.rs:416,1037,1490,2033; crates/kiana-memory/src/config.rs:33,43,45; crates/kiana-session-core/src/session_manager.rs:4268; crates/kiana-session-core/src/session_manager.rs:4316-4318; crates/kiana-core/src/file_lock.rs:1-12; crates/kiana-session/src/agent_session/compaction.rs:283`）

**与 Kiana 问题的契合**：部分契合。langmem 的问题域（跨会话记忆、上下文摘要）正是 kiana-memory/kiana-compaction 的领域，但 Kiana 的实现更完整（权限 gate、审计、flock、lease、watermark、崩溃恢复、TS 行为保真），直接引入会造成重复 Memory/后台抽取/Context Compiler。可研究的只是局部设计：整合前的相关性受限候选、会话中途去抖抽取、以及摘要边界测试矩阵。

**值得研究**：
- 在 kiana-memory Phase 2 整合前引入相关性受限候选：对照 langmem MemoryStoreManager 的 query_limit 检索（extraction.py:1006-1025）与 Kiana 每次整合都 scan_manifest 全量条目（extract.rs:917-927），量化 200 条索引上限（config.rs:33-45）下的 prompt token 与整合质量差异，再决定是否值得增加检索层。
- 评估会话中途的后台记忆抽取：langmem 对同一 thread 的 pending task 取消并合并、支持 after_seconds 延迟（reflection.py:273-328），而 Kiana 只在会话启动时 spawn 一次（agent_session/tool_loadout.rs:300-312 -> memory_wiring.rs:1100）；需要验证 turn_end 触发与现有 lease/watermark/source_key 幂等下是否产生重复抽取、竞态或副作用。
- 用 langmem 的短期摘要测试矩阵（缺 id/重复 id/系统消息/tool-call 边界/max_tokens_before_summary，tests/short_term/test_summarization.py:138,208,536,577,592）对照 kiana-compaction 的切点与 previous_summary 行为，确认摘要 token 预算与 toolResult 配对是否仍有未覆盖边界。

**不适合迁移**：
- 核心抽取/补丁算法位于外部依赖 trustcall.create_extractor，持久化强依赖 LangGraph BaseStore 与 get_store()（tools.py:489-497、extraction.py:898-911）；Kiana 无该依赖与向量索引，不能照搬其 update/delete 语义与 namespace 模板。
- LocalReflectionExecutor 依赖 Python threading、PriorityQueue 与 Future，且 pending task 只在内存中，进程崩溃即丢失；Kiana 是单线程 LocalSet，且有持久 lease/cron，不应引入该线程运行时作为后台记忆机制。
- 自动提示词优化（prompts/gradient.py、metaprompt.py）依赖 LangSmith trace/反馈信号并会改写系统提示；Kiana 的系统提示是与 TS 参照实现对齐的冻结契约，不能自动改写。

**版本 / 证据 / 许可证风险**：
- 快照证据范围（浅克隆）：reference_project/langmem 为浅克隆（.git/shallow 存在，git rev-list --count HEAD = 1），本地仅有 commit 8620b986af5b0c7593e6b7fbece2998690d22d15 单个提交；无法用 git log/blame 追溯机制演进、也无法从本地历史确认该 commit 对应的上游 tag 或发布版本（版本号 0.0.30 仅来自 pyproject.toml:3）。本条目全部源码/测试结论只对该 commit 的快照负责，不能外推到其他版本。
- 测试证据缺口：tests/ 仅覆盖 short_term summarization；记忆工具、MemoryManager、MemoryStoreManager、ReflectionExecutor 没有离线单元测试，test_docstring_examples.py 需要 langgraph dev、外部 API key 与网络（Makefile doctest），不能作为实现行为证据。
- 核心 multi-step 抽取与补丁更新由外部 trustcall 实现，快照未包含其源码；关于 json_doc_id/RemoveDoc 行为的结论只能到 MemoryManager 调用层，属证据不足。
- 文档与实现不一致：README 宣称 core memory API 可与任意存储系统配合（README.md:7,13），实际 memory tools/managers 强依赖 LangGraph BaseStore（tools.py:489-497、extraction.py:898-911）；create_memory_store_manager docstring 宣称维护 versioned history（extraction.py:1685），实现只做最终 put/delete（extraction.py:1130-1137），未保留版本历史。
- 推断（inference）：ReflectionExecutor 去抖以新 payload 覆盖旧 payload，并不合并历史；docs/docs/guides/delayed_processing.md 示例每次只提交单轮消息，若按该示例使用，被取消的待处理轮次会丢失。该后果由 reflection.py:311-328 的替换逻辑推断，未见测试覆盖。
- 版本风险：0.0.30 属预 1.0 API（pyproject.toml:3），依赖声明范围较宽（langgraph>=0.6,<2 等），本条目结论只对 commit 8620b986af5b0c7593e6b7fbece2998690d22d15 负责。
- 许可证核验：LICENSE 首行为 'MIT License'（reference_project/langmem/LICENSE:1），与 manifest 的 MIT 一致，未发现 copyleft 或额外限制。

#### letta

- **路径**：`reference_project/letta`
- **类型**：开源仓库（其他/多语言）
- **仓库**：https://github.com/letta-ai/letta.git
- **Commit**：`8816d3a8516893bfdc0fa14bfb1235226012e295`（快照 2026-10-18）
- **许可证**：Apache-2.0
- **分类**：长期记忆与知识组织；**相关性**：medium

**是什么**：Letta（前 MemGPT）长期记忆代理；快照 main 仅落地页，当前实现已迁至 letta-ai/letta-code（未下载）；本条目只检查本地 git 的 archive 分支所保存的退役 V1 实现，它不代表当前 Letta

**入口与调用链**：
- `reference_project/letta/README.md` · `README.md:5,36-38（快照落地页）`：第 5 行声明当前源码在 letta-ai/letta-code，本仓库 main 仅是落地页；第 36-38 行说明 archive 分支保存退役的 Letta V1 API server，现有 tags/releases 仅供复现。快照工作树只有 12 个文档文件，没有任何 agent 实现。历史实现按本地 git 的 archive 分支（固定 commit 56ba9c25552605eec89de8ed3dc6394b625c1993，退役 Letta V1，非当前 Letta）检查；其他分支未作为本条目证据：服务入口是 archive 中 letta/server/rest_api/routers/v1/agents.py:1662 的 send_message()（POST /v1/agents/{agent_id}/messages）→ letta/agents/agent_loop.py:19-63 的 AgentLoop.load() 选出的 agent 的 .step() → letta/agents/letta_agent_v3.py:222 的 LettaAgentV3.step()。上述 archive 路径不是快照工作树文件，需用 `git -C reference_project/letta show 56ba9c2555:<path>` 查看（`<path>` 不含 `:<line>` 行号后缀）；本条目不把 archive 当作当前 Letta 的行为证据。
- `reference_project/letta/AGENTS.md` · `AGENTS.md:5-7,11-18,44-46（仓库策略）`：第 5、7 行说明 archive 分支保存退役的 Letta V1 服务端源码、不受支持且无安全更新、不代表当前 Letta；第 11-18 行禁止把 archive 用于生产、基准、评估、学术研究、系统对比或复制；第 44-46 行只允许在用户明确询问 V1 历史时只读检查并标注为历史。该文件是判断“快照 main 不是实现”的直接证据，也解释了为何本条目把 archive 结论标注为历史源码证据、不能外推为当前 Letta 行为或性能。

**核心机制**：
- **Core memory blocks：系统提示内可自编辑的带预算记忆块**：（历史 archive V1 源码，commit 56ba9c2555，不代表当前 Letta；证据中 `56ba9c2555:<path>:<lines>` 均指该 commit 的 git 对象，可用 `git -C reference_project/letta show 56ba9c2555:<path>` 复现，下同。）Memory 由 SQLAlchemy block 表持久化；Memory.compile() 把每个 block 渲染为 <label><description>…<metadata>chars_current/chars_limit/read_only…<value>… 注入 system prompt，且只在特定 agent type + Anthropic 时使用行号渲染（schemas/memory.py:688-712）。模型通过 core_memory_append/core_memory_replace/memory_replace/memory_insert/memory_rethink 直接编辑块；LettaCoreToolExecutor 先更新 agent_state.memory，再经 agent_manager.update_memory_if_changed_async 落库，read_only 块拒绝编辑（core_tool_executor.py:319-344、683-773）。测试断言 read_only 与 chars_current 的渲染（tests/test_memory.py:41-54）。这些是历史 V1 源码事实，不是 README 宣称，也不能证明当前 Letta 仍如此。（证据：`reference_project/letta/README.md:5；reference_project/letta/AGENTS.md:5-7；56ba9c2555:letta/orm/block.py:20-49；56ba9c2555:letta/schemas/memory.py:143-173；56ba9c2555:letta/schemas/memory.py:688-712；56ba9c2555:letta/schemas/block.py:19-36；56ba9c2555:letta/services/tool_executor/core_tool_executor.py:319-344；56ba9c2555:letta/services/tool_executor/core_tool_executor.py:683-773；56ba9c2555:tests/test_memory.py:41-54`，证据等级：source）
- **状态持久化与版本化：block 乐观锁/checkpoint 与消息 step 后 checkpoint**：（历史 archive V1 源码，commit 56ba9c2555，不代表当前 Letta。）Block 用 SQLAlchemy version_id_col 做乐观并发控制，version 每次状态变更递增（orm/block.py:56-61）。checkpoint_block_async 把当前块快照写入 block_history（sequence_number 单调递增）；若当前指针之后存在后续（redo）版本则先删除，保持严格线性 undo/redo，再更新 current_history_entry_id（services/block_manager.py:842-911）。测试验证 history 行与指针更新（tests/managers/test_block_manager.py:774-808），并证明两个会话基于同一旧版本并发 checkpoint 时后者抛 StaleDataError（同文件 903-937）。消息侧的状态拥有者是 agent.message_ids（默认模式，orm/agent.py:71）或 conversation_messages.in_context（conversation 模式，orm/conversation_messages.py:57-62）；_checkpoint_messages 只在一个 step 成功后才写 messages 并更新 in-context 列表，异常路径明确“不持久化、回滚到旧状态”（letta_agent_v3.py:757-786、1511-1513），与 Run/Step 状态记录共同构成恢复边界。（证据：`reference_project/letta/AGENTS.md:5-7；56ba9c2555:letta/orm/block.py:52-61；56ba9c2555:letta/services/block_manager.py:842-911；56ba9c2555:tests/managers/test_block_manager.py:774-808；56ba9c2555:tests/managers/test_block_manager.py:903-937；56ba9c2555:letta/agents/letta_agent_v3.py:757-786；56ba9c2555:letta/agents/letta_agent_v3.py:1511-1513；56ba9c2555:letta/orm/agent.py:71；56ba9c2555:letta/orm/conversation_messages.py:57-62`，证据等级：source）
- **Sleep-time 后台记忆代理：共享 block、按轮次触发、独立 run 记录**：（历史 archive V1 源码，commit 56ba9c2555，不代表当前 Letta。）对 letta_v1_agent/sleeptime_agent 且 enable_sleeptime、且 multi_agent_group 存在的 agent，AgentLoop.load 返回 SleeptimeMultiAgentV4；group 缺失时回退 LettaAgentV3（agents/agent_loop.py:20-43）。此时主 agent 的默认工具集变为 BASE_SLEEPTIME_CHAT_TOOLS（send_message/conversation_search/archival_memory_search，services/agent_manager.py:404-405），配对 sleeptime_agent 获得 memory_replace/memory_insert/memory_rethink/memory_finish_edits（constants.py:135-143）。每次前台响应完成后（step 返回或 stream 结束的 finally），run_sleeptime_agents 在 sleeptime_agent_frequency 为空时每次触发，否则按 turns_counter % sleeptime_agent_frequency 触发，把前台 transcript 包成 system-reminder 交给一个完整 LettaAgentV3 后台运行，并建 Run(created/running/completed/failed) 记录（groups/sleeptime_multi_agent_v4.py:126-168、202-280）。attach_block_async 把同一 block 同时挂到主 agent 与 sleeptime_agent（services/agent_manager.py:2162-2187），后台编辑直接反映到前台上下文。集成测试 test_sleeptime_group_chat 验证共享 block、工具分工与 run ids（tests/integration_test_sleeptime_agent.py:83-123、146-151），该测试标记 flaky；“去重后信息量下降”的 test_sleeptime_removes_redundant_information 被 @pytest.mark.skip 跳过（同文件 183-238），不能作为已验证行为。（证据：`reference_project/letta/AGENTS.md:5-7；56ba9c2555:letta/agents/agent_loop.py:20-43；56ba9c2555:letta/groups/sleeptime_multi_agent_v4.py:126-168；56ba9c2555:letta/groups/sleeptime_multi_agent_v4.py:202-280；56ba9c2555:letta/services/agent_manager.py:2162-2187；56ba9c2555:letta/services/agent_manager.py:404-405；56ba9c2555:letta/constants.py:135-143；56ba9c2555:tests/integration_test_sleeptime_agent.py:83-123；56ba9c2555:tests/integration_test_sleeptime_agent.py:183-238`，证据等级：source）
- **压缩：独立摘要模型、模式回退与压缩后阈值复核**：（历史 archive V1 源码，commit 56ba9c2555，不代表当前 Letta。）CompactionSettings 可指定独立 summarizer model；未指定时 get_default_summarizer_model 按 provider 选轻量默认模型（anthropic→claude-haiku-4-5、openai→gpt-5-mini、google_ai→gemini-2.5-flash、letta→letta/auto），letta/auto 再尝试 haiku 4.5、失败回退 zai/glm-5（services/summarizer/summarizer_config.py:11-32、48-60；compact.py:42-88）。compact_messages 支持 all/sliding_window/self_compact_all/self_compact_sliding_window；self_compact_all 失败先退 self_compact_sliding_window、再退 all，self_compact_sliding_window/sliding_window 失败退 all（compact.py:192-348）。压缩后用含 tool schema 的 token 计数复核 trigger_threshold；若仍超阈值：sliding_window 再降级 all，随后仅当 system prompt 单独超过 context_window 才抛 SystemPromptTokenExceededError，否则记录 critical 日志并返回（compact.py:359-412）——不是无条件抛出。触发阈值实现为 context_window * 0.9（constants.py:82-83、thresholds.py:27-41、letta_agent_v3.py:938）；但该函数 docstring 声称“仅 GPT-5 90%、其余 100%”，实现并未按模型分支；is_gpt5_model_family 无生产调用者、force_proactive 未被生产代码使用，tests/test_compaction_thresholds.py:34-53 却断言非 GPT-5 为 100%——测试与实现不一致，按代码为准。测试 test_v3_summarize_hard_eviction_when_still_over_threshold 覆盖“压缩后仍超阈值”时回退 all 产生 system+summary 的结果（tests/integration_test_summarizer.py:999-1092）。（证据：`reference_project/letta/AGENTS.md:5-7；56ba9c2555:letta/services/summarizer/compact.py:42-88；56ba9c2555:letta/services/summarizer/summarizer_config.py:11-32；56ba9c2555:letta/services/summarizer/summarizer_config.py:48-60；56ba9c2555:letta/services/summarizer/compact.py:192-348；56ba9c2555:letta/services/summarizer/compact.py:359-412；56ba9c2555:letta/services/summarizer/thresholds.py:27-41；56ba9c2555:letta/constants.py:82-83；56ba9c2555:letta/agents/letta_agent_v3.py:938；56ba9c2555:tests/test_compaction_thresholds.py:34-53；56ba9c2555:tests/integration_test_summarizer.py:999-1092`，证据等级：source）

**关联 Kiana 模块**：`kiana-memory`、`kiana-compaction`、`kiana-session`、`kiana-session-core`

**Kiana 当前状态**：Kiana 已有独立的文件型跨会话记忆：两个 scope 的 MEMORY.md 索引 + topics/*.md；load-time 快照注入 system prompt 的 memory section；每轮最多注入一条 <memory-context> 召回消息；memory 工具（add/replace/remove/patch/forget/list/batch）经权限 gate 写入；后台 ExtractionJob 用 lease/watermark/每日预算做两阶段抽取（记忆默认关闭，KIANA_MEMORY=1 才创建；auto_extract 另默认 false，需 KIANA_MEMORY_AUTO_EXTRACT=1）。压缩侧有 should_compact(context+reserve>window)、切点/结构化摘要/确定性 no-LLM fallback，以及提交后的 CompactionGate（no-op 缓存 + 5 分钟冷却）记录。检索过 crates/kiana-memory/src/、crates/kiana-compaction/src/、crates/kiana-session-core/src/、crates/kiana-session/src/、crates/kiana-agent-core/src/、crates/kiana-tools/src/、crates/kiana-builtin-extensions/src/ 中的 core_memory/memory_block/read_only/archival_memory/embedding/vector/sleep-time 关键词，现有实现中未找到对应能力（memory_block 仅指召回消息的 render_memory_block，read_only 仅出现在 subagent work 定义）：没有可自编辑的上下文内 memory block、没有 block 级版本/undo、没有向量归档记忆、没有 sleep-time 共享 block 代理。（证据：`crates/kiana-memory/src/lib.rs:1-15；crates/kiana-memory/src/recall.rs:210-219；crates/kiana-memory/src/recall.rs:402-416；crates/kiana-memory/src/service.rs:16-18；crates/kiana-memory/src/service.rs:658-671；crates/kiana-memory/src/extract.rs:231-276；crates/kiana-memory/src/extract.rs:617-675；crates/kiana-memory/src/extract.rs:780-807；crates/kiana-session/src/memory_wiring.rs:20-21；crates/kiana-session/src/memory_wiring.rs:77-81；crates/kiana-session/src/memory_wiring.rs:968-998；crates/kiana-session/src/memory_wiring.rs:1100-1127；crates/kiana-session/src/memory_wiring.rs:1312-1346；crates/kiana-session/src/agent_session/core_init.rs:215-236；crates/kiana-session/src/agent_session/tool_loadout.rs:300-312；crates/kiana-session/src/agent_session/tool_loadout.rs:351-365；crates/kiana-session/src/agent_session/tool_loadout.rs:414-420；crates/kiana-session/src/agent_session/run.rs:355-372；crates/kiana-compaction/src/compaction.rs:319-348；crates/kiana-compaction/src/compaction.rs:1027-1046；crates/kiana-compaction/src/compaction.rs:2360-2425；crates/kiana-compaction/src/compaction.rs:1563-1597；crates/kiana-compaction/src/fallback.rs:267-330；crates/kiana-compaction/src/gate.rs:1-19；crates/kiana-compaction/src/gate.rs:128-150；crates/kiana-session/src/agent_session/compaction.rs:782-790；crates/kiana-memory/src/extract.rs:154-182；crates/kiana-memory/src/service.rs:96-110；crates/kiana-memory/src/service.rs:205-215`）

**与 Kiana 问题的契合**：Kiana 的真实问题是长会话中的记忆新鲜度与压缩后信息保真：当前 load-time 索引只在压缩后刷新，中途写入不会进入当前 system prompt；Letta（历史 V1）的“少量上下文内 block + 模型直接编辑”正对这个反馈闭环差距；block 版本化/并发校验可对照 Kiana memory 的 revision+audit+flock；sleep-time 的可调触发频率可对照 ExtractionJob 的 watermark+lease。但快照不含当前实现且 archive 是退役 V1，不能作为行为保真参照，也不能证明当前 Letta 仍采用这些机制；Kiana 的 system prompt/记忆语义受 TS 参照约束，只能做 memory 层受控实验。

**值得研究**：
- 对照实验：在 Kiana memory 中增加一个受预算（chars_limit）+ read_only 的可自编辑 block 注入 system prompt，验证“模型直接编辑当前上下文”相比现有“写文件→压缩后刷新快照”是否减少重复召回与遗忘；不改 TS 参照路径，默认关闭。
- 把 Letta（历史 V1）的 block 级乐观锁 + BlockHistory 线性 checkpoint/undo 与 Kiana 现有 revision 乐观冲突、audit.jsonl、flock 对照，评估能否用单文件 JSONL 提供可回滚的记忆审计，并保留并发冲突失败语义。
- 研究 sleep-time agent 的触发与收益：turns_counter 频率、共享 block、独立 Run 状态如何映射到 Kiana ExtractionJob 的 watermark/lease/两阶段抽取；重点验证崩溃窗口、重复副作用，以及“后台改块是否破坏前台 prompt 缓存前缀”。

**不适合迁移**：
- Python/FastAPI/SQLAlchemy/Postgres+pgvector/Redis 的多进程异步服务架构不适合 Kiana 的单线程 LocalSet 与本地会话文件模型；不要移植 ORM、Redis 分布式锁或向量库依赖。
- archive 分支被 AGENTS.md 明确标为退役 V1（5-7 行：无修复、无安全更新、不代表当前 Letta；11-18 行禁止用于基准/评估/学术研究/系统对比；44-46 行仅在用户明确询问 V1 历史时允许只读检查）。本条目只做历史机制索引，不把它当作当前实现或性能证据；当前实现 letta-code 不在快照内。
- 上下文内 memory block 与模型自编辑会改变 system prompt 形状与工具面，违反 Kiana 以 TS 参照实现为行为契约的前提；只能作为默认关闭的实验特性，不能替换现有 memory 语义。

**版本 / 证据 / 许可证风险**：
- 快照与实现不一致：manifest 记录 commit 8816d3a 的 main 只有 12 个文件、无任何源码（README.md:5、AGENTS.md:5-7）。本条目所有代码级结论来自本地 git 的 archive 分支固定 commit 56ba9c25552605eec89de8ed3dc6394b625c1993（2026-08-13，pyproject.toml 版本 0.16.8；origin/archive 的 tip 即该 commit），不是 manifest commit 的工作树。上述行号已在该 archive commit 上用 `git -C reference_project/letta show 56ba9c2555:<path>` 逐条复核；离开该 commit 不能复现。
- AGENTS.md:5-7 明确 archive 不受支持、无安全更新、不代表当前 Letta；AGENTS.md:11-18 禁止把 archive 用于生产、基准、评估、学术研究、系统对比或复制；AGENTS.md:44-46 仅允许在用户明确询问 V1 历史时只读检查并标注为历史。本条目的使用范围仅限历史源码的只读机制索引，不能外推为当前 Letta 的行为、性能或 API 结论。
- 当前 Letta 实现（letta-ai/letta-code，TypeScript）未下载，无法验证 archive 中的 memory/compaction 机制是否仍存在于当前产品；相关结论存在版本过期风险，迁移前必须重新核对当前实现。
- 本次仅静态阅读，未运行 archive 的测试（依赖 Postgres/Redis/LLM provider，且任务约束禁止安装/构建）；test 级证据只表示测试代码覆盖了该行为，不代表在当前环境通过。具体地：test_sleeptime_group_chat 标记 flaky、test_sleeptime_removes_redundant_information 被 @pytest.mark.skip 跳过；tests/test_compaction_thresholds.py 断言非 GPT-5 阈值为 100%，与 thresholds.py 无条件 0.9 的实现矛盾，若运行预期会失败。
- 许可证核对：LICENSE:1-2 为 Apache License 2.0，与 manifest 一致；但任务禁止复制参考代码，本条目只做机制索引。
- 实现细节偏差：archival_memory_insert 实际 text_chunks=[text]（56ba9c2555:letta/services/passage_manager.py:566-567），并未按名称暗示做分块；不要把 passages/chunking 的直觉当成实现事实。
- 文档声明与实现不一致：thresholds.py:27-41 的 docstring 写“GPT-5 90%、其余模型 100%”，但实现无条件返回 context_window*0.9（constants.py:83），且 is_gpt5_model_family/force_proactive 只在测试中出现、无生产调用者；引用触发阈值时以代码为准。
- 证据等级说明：本条目 core_mechanisms 的 level=source 指 archive 分支中可直接阅读的源码本身（固定 commit 56ba9c2555），不是快照工作树中的源码；快照工作树只有文档，因此每条 evidence 同时保留 reference_project/letta/AGENTS.md:5-7 作为文档锚点。因 archive 是退役 V1，source 等级只在该 commit 范围内成立，不能外推为当前 Letta。

#### mem0

- **路径**：`reference_project/mem0`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/mem0ai/mem0.git
- **Commit**：`f1791daa86d469249c9b002f62644d58a1eb96a0`（快照 2026-11-06）
- **许可证**：Apache-2.0
- **分类**：长期记忆与知识组织；**相关性**：medium

**是什么**：面向 AI 助手的长期记忆层：LLM 抽取事实、向量库存储、混合检索与实体链接。

**入口与调用链**：
- `reference_project/mem0/mem0/memory/main.py` · `Memory.add`：公开写入 API：校验 scope/metadata、可选 procedural 分支，然后进入 _add_to_vector_store 的 V3 八阶段流水线，返回 ADD 事件列表。
- `reference_project/mem0/mem0/memory/main.py` · `Memory.search`：公开检索 API：校验 filters/threshold/top_k，调用 _search_vector_store 做 dense+BM25+entity 融合，可选 rerank；OSS 明确拒绝 reference_date。
- `reference_project/mem0/mem0/memory/storage.py` · `SQLiteManager`：历史与消息持久化：history 表记录 ADD/UPDATE/DELETE 审计，messages 表按 session scope 只保留最近 10 条作为抽取上下文。

**核心机制**：
- **单次 LLM 的 ADD-only 抽取流水线**：V3 八阶段：Phase 0 取 SQLite 最近 10 条消息，Phase 1 dense 取 top10 既有记忆并把 UUID 映射为序号防幻觉，Phase 2 用 ADDITIVE_EXTRACTION_PROMPT 一次调用抽取（无 UPDATE/DELETE），Phase 3 批量 embed，Phase 4 用 md5(text) 做精确去重，Phase 6 批量 insert，随后批量写 history，Phase 7 批量抽出实体并写实体集合。冲突/更新一律以新增记忆累积，显式 update/delete 才走单独 API。（证据：`reference_project/mem0/mem0/memory/main.py:881; reference_project/mem0/mem0/configs/prompts.py:468`，证据等级：source）
- **dense+BM25+entity 的加性检索打分**：dense 检索取 max(limit*4,60) 候选；keyword_search 返回原始 BM25 分后按查询长度自适应 sigmoid（midpoint 5/7/9/10/12，steepness 0.7/0.6/0.5）归一化；实体 boost=similarity*0.5*1/(1+0.001*(linked-1)^2)，取每个记忆的最大 boost。combined=(semantic+bm25+entity)/max_possible，threshold 只 gate semantic。注意 Step 7 的候选集仅来自 semantic_results，BM25/entity 只能对 dense 候选重排，不能带回 dense 漏检项。（证据：`reference_project/mem0/mem0/memory/main.py:1642; reference_project/mem0/mem0/memory/main.py:1680; reference_project/mem0/mem0/utils/scoring.py:60`，证据等级：source）
- **实体链接第二向量集合与检索 boost**：实体集合名为 {collection}_entities（s3_vectors 用连字符），懒初始化；从记忆正文用 spaCy 抽 PROPER/QUOTED/TOPIC/IDENTIFIER（spaCy 缺失时返回空，功能静默退化），实体文本嵌入后按 exact normalized text 或余弦 >=0.95 合并，payload 维护 linked_memory_ids；检索时对查询抽最多 8 个实体、实体检索 top500 且 similarity>=0.5，把 boost 传播到关联记忆。LLM 输出里的 linked_memory_ids 字段在 add 路径未被消费，实际记忆间关系只经实体集合间接建立。（证据：`reference_project/mem0/mem0/memory/main.py:1747; reference_project/mem0/mem0/memory/main.py:605; reference_project/mem0/mem0/utils/entity_extraction.py:751; reference_project/mem0/mem0/memory/main.py:1017-1041; reference_project/mem0/mem0/configs/prompts.py:513`，证据等级：source）
- **三轴 scope、过期与 SQLite 审计/消息窗口**：add 要求 user_id/agent_id/run_id 至少一个；metadata 中的同名身份键被剥离，防止自由 metadata 把记忆写入未授权 scope；session scope 对 %/&/= 转义后再拼接，避免不同 id 组合碰撞。expiration_date < 今天的记录在 search/get_all 默认隐藏。history 表持久化每次变更（old/new/event/actor/role），messages 表每 scope 只保留最近 10 条并在保存时淘汰更旧记录。（证据：`reference_project/mem0/tests/memory/test_session_scope.py:46; reference_project/mem0/tests/memory/test_storage.py:70; reference_project/mem0/mem0/memory/main.py:314`，证据等级：test）

**关联 Kiana 模块**：`kiana-memory`、`kiana-session`、`kiana-session-core`

**Kiana 当前状态**：Kiana 已有同域的 kiana-memory：user/project 两个 scope 的 Markdown 存储（MEMORY.md 索引 + topics/*.md + audit.jsonl + tombstones），MemoryService 提供权限 gate、脱敏与审计；抽取为 Phase1(LLM)+Phase2(consolidation) 两阶段，wire 在 kiana-session，带 lease/watermark/每日预算；召回只把 manifest frontmatter 交给模型 side query，失败/超时回退 heuristic_select（名称/路径/描述关键词），最多注入 5 条。在 crates/kiana-memory/src 与 crates/kiana-session/src/memory_wiring.rs 检索 embedding|vector|bm25|rerank|semantic|entity 关键词 0 命中，未找到向量/BM25/实体链接检索；session 转录由 kiana-session-core 的 JSONL SessionManager 提供。（证据：`crates/kiana-memory/src/config.rs:1-19; crates/kiana-memory/src/store.rs:520; crates/kiana-memory/src/service.rs:205-220; crates/kiana-memory/src/extract.rs:1; crates/kiana-memory/src/extract.rs:154-163; crates/kiana-session/src/memory_wiring.rs:1-16; crates/kiana-memory/src/recall.rs:1; crates/kiana-memory/src/recall.rs:504; crates/kiana-session/src/agent_session/run.rs:355-372; crates/kiana-session-core/src/session_manager.rs:1; crates/kiana-session-core/src/session_manager.rs:5415`）

**与 Kiana 问题的契合**：直接对应 Kiana 的跨会话记忆：两者都用 LLM 从会话抽取事实并跨会话召回。mem0 的单次 ADD-only 抽取可作为 Kiana Phase1+Phase2 在 LLM 成本与信息损失上的对照；其 BM25+实体 boost 可为 Kiana 仅 frontmatter 的模型选择/关键词启发式补足词面与实体信号；user/agent/run 三轴 scope 也与 Kiana 的 subagent/多 workspace 场景相关。但 mem0 依赖向量库、embedding 和 spaCy，且 Kiana 已有更严格的写入治理、审计与 lease，属于可选增强而非能力缺口。

**值得研究**：
- 用同一批 session 对照 Kiana Phase1+Phase2 与 mem0 单次 ADD-only：统计 LLM 调用数、写入条目数、重复率、矛盾/过期信息保留率，判断省掉 consolidation 是否会带来记忆膨胀或冲突堆积。
- 把 mem0 的 BM25 归一化与加性打分作为 Kiana heuristic_select 的可替换打分器，在 frontmatter/正文上离线评测 recall@k；先回答 ≤200 条 manifest 的规模下词面检索是否值得引入。
- 研究实体第二集合与 linked_memory_ids 的关联模型，对比 Kiana 现有 derived_from/tombstone 级联，确认是否真的需要额外一层实体图，还是可由现有字段表达。

**不适合迁移**：
- 向量库+embedding 运行时（qdrant-client、fastembed、15+ 向量库适配器）与 spaCy NLP：Kiana 是单线程 LocalSet，memory 又是有界 Markdown；引入会新增网络、模型与 !Send 边界，不是当前缺口。
- mem0 的同步 SQLite/网络 IO 与 concurrent.futures.ThreadPoolExecutor(4) 实体检索（main.py:1792）不能直接搬进 Kiana 的 !Send 事件循环，若做也应改为 CancellationToken + async。
- README 的 LoCoMo/LongMemEval 分数来自托管平台（README 自述 OSS 不保证同值），不能作为 Kiana 的收益证据。

**版本 / 证据 / 许可证风险**：
- 快照为浅克隆（git rev-parse --is-shallow-repository=true），evaluation 子模块未初始化（git submodule status 显示 '-'，pin 4b61c5d31b9c668a12b4f5e78064248a02c82d2b），无法在本地复现 benchmark。
- 文档与源码不一致：README.md:72 宣称 Temporal Reasoning、docs/changelog/sdk.mdx:378 宣称“Memories accumulate via linked_memory_ids”，但 OSS 拒绝 timestamp/reference_date（main.py:817、main.py:1446），add 路径未消费 LLM 输出的 linked_memory_ids（prompts.py:513 要求输出该字段，main.py:1017-1041 构造记录时只消费 text/attributed_to），score_and_rank 也只融合 semantic/BM25/entity、无 temporal boost（utils/scoring.py:60-139）。
- 混合检索只重排 dense 候选：Step 7 仅遍历 semantic_results（main.py:1680-1691），BM25/entity 无法补回 dense 漏检，README 的 multi-signal retrieval 效果需打折看待。
- 跨三个存储写入无事务：vector insert 成功后 history/entity 失败仅记日志（main.py:1091、main.py:1100-1200），可能产生历史缺失或孤儿实体链接，与 Kiana 的 audit/tombstone 强一致模型冲突。
- Apache-2.0（LICENSE:1-3）无许可证障碍；但若整体照搬其向量层，会与 kiana-memory 现有 MemoryStore/RecallSession 形成第二套记忆运行时，应只作为 recall 后端候选而非并行服务。

#### supermemory

- **路径**：`reference_project/supermemory`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/supermemoryai/supermemory.git
- **Commit**：`16ed414e0e0c61c946b7687ec813b2064fe75dd4`（快照 2026-11-02）
- **许可证**：MIT
- **分类**：长期记忆与知识组织；**相关性**：medium

**是什么**：AI 记忆与上下文引擎；开源仓库仅含 MCP server、框架中间件、Claude memory tool 集成，核心引擎不在本仓库。

**入口与调用链**：
- `reference_project/supermemory/packages/tools/src/vercel/index.ts` · `wrapVercelLanguageModel（导出为 withSupermemory）`：包装 LanguageModel 的 doGenerate/doStream：调用前按 mode 检索 profile/search 并注入 system prompt，调用后按 addMemory 保存会话（index.ts:118-298）。
- `reference_project/supermemory/apps/mcp/src/server/server.ts` · `createSupermemoryServer`：每个认证请求新建 McpServer，注册 memory 工具、profile resource 与 context prompt；namespace 按 explicit > active space > account default 解析（server.ts:77-160）。
- `reference_project/supermemory/packages/tools/src/claude-memory.ts` · `ClaudeMemoryTool.handleCommand`：把 Anthropic memory tool 的 /memories 文件命令 view/create/str_replace/insert/delete/rename 映射为文档 CRUD（claude-memory.ts:85-165）。

**核心机制**：
- **SDK 独占的记忆上下文块（owned memory context block）**：注入块由 SDK 独占：用 `<supermemory context="user-memories" readonly>` 包裹；写入前把检索正文里所有 `<supermemory ...>` 标签转义为实体，防止正文提前闭合或嵌套块；后续 turn 先 strip 旧块再 replace，避免上下文累积（memory-context.ts:10-41；vercel/memory-prompt.ts:65-101）。测试验证旧注入块被替换而非累加（packages/tools/test/with-supermemory/unit.test.ts:292）。（证据：`reference_project/supermemory/packages/tools/src/shared/memory-context.ts:11`，证据等级：source）
- **有界的前置检索与轮次级缓存（bounded pre-LLM retrieval and turn cache）**：每次模型调用前检索有 5s AbortController 上限（vercel/index.ts:16,146）；按 namespace:threadId:mode:规范化最后一条 user 消息生成 LRU key，只有非新 user turn（tool-call 续跑）才复用缓存（middleware.ts:330-341）；中间件路径显式 maxRetries=0，失败/超时默认不注入并继续（vercel/index.ts:149-173；shared/memory-client.ts:39-43）。测试覆盖缓存复用、换 turn 重取与超时 fail-open（test/with-supermemory/unit.test.ts:172,237,573）。（证据：`reference_project/supermemory/packages/tools/src/vercel/middleware.ts:330`，证据等级：source）
- **profile 静态/动态分档与按模式去重（profile static/dynamic and mode-aware dedupe）**：profile 返回 static（稳定事实）与 dynamic（近期上下文）；mode=profile/query/full 决定注入哪些来源。跨来源按 static > dynamic > searchResults 去重；query 模式只注入 search，因此不用未注入的 profile 去重 search，避免可见记忆被静默丢弃（tools-shared.ts:244-316；shared/memory-client.ts:112-199）。测试覆盖三种模式的去重边界（packages/tools/src/tools-shared.test.ts:53-124）。（证据：`reference_project/supermemory/packages/tools/src/tools-shared.ts:305`，证据等级：source）
- **破坏性记忆操作的护栏（destructive memory-operation guardrails）**：工具面把只读 search、增量 add、破坏性 forget 分开，并声明 readOnlyHint/destructiveHint（apps/mcp/src/server/tools/annotations.ts:2-14）；forget 按内容先做语义预览，只有 normalize 后精确相等的条目才按 id 删除，模糊命中则报错或回显候选（tools-shared.ts:133-169；apps/mcp/src/server/tools/forget-memory.ts:63-120）；文档未到终态时拒绝删除（tools-shared.ts:84-89）。测试覆盖精确匹配才删除、非精确不删（tool-operations.test.ts:287-334；e2e memory.test.ts:76）。（证据：`reference_project/supermemory/packages/tools/src/tools-shared.ts:134`，证据等级：source）

**关联 Kiana 模块**：`kiana-memory`、`kiana-session`、`kiana-mcp`、`kiana-resources`

**Kiana 当前状态**：kiana-memory 已实现 user/project scope 的 MEMORY.md 索引、topics 条目、manifest→side query 召回（最多 5 条、2000 token 预算、800ms 超时回退启发式）、抽取 job 与 tombstone 治理（crates/kiana-memory/src/lib.rs:5-44；config.rs:43-49；recall.rs:223-300）。kiana-session 每轮最多召回一次，注入 0/1 条 `<memory-context>` user 消息且不落盘（agent_session/run.rs:355-372、agent_session/agent_events.rs:550-551）；load-time 索引进入 system prompt（agent_session/tool_loadout.rs:414-420）；memory 工具是 action 型 add/replace/remove/patch/forget/list/batch，forget 需 id 或精确 name（memory_wiring.rs:1312-1355、1502-1529、1690-1712）。kiana-mcp 解析并保存 server instructions（client.rs:1647-1649）；MCP readOnly/destructive/openWorld hints 在 kiana-resources 映射为权限决策（mcp_annotations.rs:38-95）。现有实现中未找到 static/dynamic profile、memory 正文 fence 转义、或文档级异步抽取 ready 状态（已检索 crates/kiana-memory/src、crates/kiana-session/src、crates/kiana-mcp/src、crates/kiana-resources/src）。（证据：`crates/kiana-memory/src/recall.rs:403; crates/kiana-session/src/agent_session/run.rs:355; crates/kiana-session/src/memory_wiring.rs:1312`）

**与 Kiana 问题的契合**：部分对应。Kiana 的记忆存储、召回、抽取、治理与 memory 工具都已存在，参考仓库能提供的只是集成层契约；它能直接指出两个可核验差异：`<memory-context>` 正文未做 fence 转义、破坏性 forget 缺少按内容的预览/精确匹配。核心引擎（事实抽取、矛盾消解、自动遗忘、图谱）没有源码，无法据此论证重写或新增模块；参考的 benchmark 数字也不能作为 Kiana 性能依据。

**值得研究**：
- 最小安全修复：把 memory body 中 `<memory-context>`/`</memory-context>` 标签转义后再包 fence，并增加正文含闭合标签的召回测试；参考 memory-context.ts:10-15，当前 recall.rs:403-493 原样拼接，测试只覆盖良性正文（tests/recall.rs:168）。
- 评估 stable/recent 双档 profile 是否有收益：将 Kiana 的 user 类型条目视为 stable、project 条目视为 dynamic，在 2000 token 预算下对比当前 manifest+side query 的召回；参考 shared/prompt-builder.ts:21-35 与 shared/memory-client.ts:155-182。需要实验数据，不能直接照搬。
- 评估 memory 工具 destructive 路径的 dry-run + 候选回显：按内容搜索候选，仅删除规范化后精确相等的条目，模糊命中返回候选 id；参考 apps/mcp/src/server/tools/forget-memory.ts:63-120 与 tools-shared.ts:133-169，避免语义近似误删。

**不适合迁移**：
- MCP server 的 Cloudflare Durable Object active-space、OAuth resource discovery、每请求新建 McpServer 属于多租户服务端设计；Kiana 是 MCP 客户端，没有对应面（space-state.ts:28-38；server.ts:77-160）。
- 托管/本地二进制的抽取、矛盾消解、自动遗忘与图谱实现不在仓库；`isForgotten` 软删除 + version/parentMemoryId 版本链（validation/schemas.ts:242-276）与 Kiana 的 tombstone + 正文 scrub 治理（store.rs:295-314）冲突，不应照搬。
- Claude memory tool 的 /memories 文件命令接口是 Anthropic 兼容层；Kiana 已有 action 型 memory 工具（add/replace/remove/patch/list/forget），再引入文件式接口会形成第二套并行 API，无证据显示收益。

**版本 / 证据 / 许可证风险**：
- 核心引擎缺失：仓库仅有 MCP server、middleware、SDK 集成、UI 与文档；README 宣称的 LongMemEval/LoCoMo/ConvoMem 排名、95% Recall@15、自动遗忘与图谱均无法用本快照源码核验（README.md:31-33,328,371-375,400-410 属 docs 声明）。
- 文档与代码漂移：CLAUDE.md:39-72 描述 `/v3/*` API 与 IngestContentWorkflow，但仓库没有该服务代码；AGENTS.md:203 自认 CLAUDE.md 已过期（pre-v5）。
- skills/supermemory 仍是 v3/v4 API（containerTag），AGENTS.md:201 自认是旧副本；照此实现会得到已废弃调用。
- 浅克隆只有 1 个 commit，无历史；集成/端到端测试依赖 api.supermemory.ai 与 mcp.supermemory.ai 的 OAuth/API key（apps/mcp/e2e/helpers.ts:13-16），离线不可复现，只有 mock 的 unit tests 能作为证据。
- 测试覆盖不均：unit tests 用 mock SDK 验证注入、缓存、去重与 forget 精确性；e2e 需要真实凭证，且没有针对 fence 转义的测试，M1 的转义行为只有源码证据。
- 许可证为 MIT（LICENSE:1 与 manifest 一致）；但托管 API 的行为、模型与图谱算法不可得，任何依赖其核心能力的结论都属于证据不足。

<a id="repo-cat-4"></a>
### 动态上下文与多分支对话

#### acon

- **路径**：`reference_project/acon`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/microsoft/acon.git
- **Commit**：`d63f9ae18959dc7215ff62899c94c5e8c56847ae`（快照 2025-10-14）
- **许可证**：MIT
- **分类**：动态上下文与多分支对话；**相关性**：medium

**是什么**：微软 ACON 论文官方实验框架：为长程 LLM agent 研究 observation/history 两级 LLM 压缩、压缩准则优化与 LoRA 蒸馏。

**入口与调用链**：
- `reference_project/acon/experiments/appworld/run_all.py` · `main_runner / --co_config_path`：实验入口：读取 ctxopt YAML 得到 co_config（:104-110），local 模型时创建 vLLMLocal 作为压缩器（:112-119），再把 co_config 注入 agent 配置并逐任务调用 run.py:main，将 model_ctxopt 传入 AppWorldAgent（:195-210、:250-262）。
- `reference_project/acon/src/productive_agents/agents/unified_agent.py` · `UnifiedAgent.run`：单任务主循环（:302-434）：build_prompt → MemoryManager.add_user_prompt（:351-353）→ optimize_history（:355-364）→ forward（:369-372）→ add_assistant_response（:378-379）→ env.step（:382）→ optimize_observation 并写回 env.observation（:384-398）；优化异常只记 warning，继续使用未压缩上下文。
- `reference_project/acon/src/productive_agents/agents/memory.py` · `MemoryManager.optimize_history / optimize_observation`：会话状态拥有者：llm_history 是按压缩边界切分的多 session 列表（:14），entire_session 是扁平全量轨迹（:15）。optimize_observation 在阈值满足时调用观察压缩器（:320-355）；optimize_history 选保留轮次、摘要更早历史并重置 session（:357-499）。

**核心机制**：
- **Observation 级压缩：逐条环境/工具输出用 LLM 改写后写回观察**：MemoryManager.optimize_observation 先用 check_summarization_needed 按 token 阈值判断（默认 -1 表示每次都压，:336-338），把当前 session 文本与 observation 交给 ObservationOptimizer.process；后者渲染 Jinja 模板，要求模型输出 # Reasoning 与 # Refined Observation，再按关键词截取 Refined Observation（obs_optimizer.py:78-115、:107-109）。UnifiedAgent.run 在 env.step 后把结果写回 env.observation（unified_agent.py:384-398），下一轮 AppWorldPromptBuilder.build_prompt 对非首轮直接返回 env.observation（appworld/agent.py:199-202），因此压缩后的观察会进入下一次真实 Provider 请求。（证据：`reference_project/acon/src/productive_agents/agents/memory.py:320-355；reference_project/acon/src/productive_agents/ctxopt/obs_optimizer.py:78-115；reference_project/acon/src/productive_agents/ctxopt/obs_optimizer.py:147-169；reference_project/acon/src/productive_agents/agents/unified_agent.py:384-398；reference_project/acon/src/productive_agents/agents/appworld/agent.py:199-202`，证据等级：source）
- **History 级滚动摘要 + 会话重置：保留首条任务指令与最近 k 轮**：每轮先 add_user_prompt 再 optimize_history：extract_last_k_turns 从末尾取 assistant/user 对，过滤 system 与首条用户指令，并定位保留区起点；保留区之前的历史转文本，超过 history_summarization_threshold（配置 4096）才让 HistoryOptimizer 生成摘要（memory.py:387-437）。摘要后调用 start_new_session，把 system、『首条任务 + <HISTORY_SUMMARY>摘要</HISTORY_SUMMARY>』、保留轮次依次写入新 session（:445-498）；history_summary_rule=reset 时只保留本次摘要，accumulate 时累加。entire_session 仍在 new_session=True 时跳过追加，保留未压缩全量轨迹（:107-167）。（证据：`reference_project/acon/src/productive_agents/agents/memory.py:357-499；reference_project/acon/src/productive_agents/agents/memory.py:107-167；reference_project/acon/src/productive_agents/ctxopt/history_optimizer.py:83-133；reference_project/acon/src/productive_agents/ctxopt/history_optimizer.py:135-161；reference_project/acon/experiments/appworld/configs/context_opt/gpt-4.1_history.yaml:1-8；reference_project/acon/experiments/appworld/prompts/context_opt/prompt_history_v2.jinja:1-39`，证据等级：source）
- **压缩准则的离线优化闭环：轨迹回归分析 → 结构化诊断 → 重写压缩 prompt → 批量评测选优**：run_history_analysis 读取 baseline 与 compressed 两次运行的评估结果，挑出 baseline 成功而 compressed 失败的任务（或步数比 >=1.5 且仍成功但低效的任务），把两边 llm_history.json、env_history 步数与 failure report 交给 auditor LLM，产出 missing_or_distorted_facts、summary_inaccuracies、inefficiency_patterns、remediation_recommendations 等结构化 JSON（unified_update_history_prompt.py:235-489）。run_history_update 抽样这些信号，让 prompt-optimizer LLM 在保留 Jinja 占位符的前提下重写压缩模板（:504-644）。run_ctxopt_pipeline 为每个候选模板生成 YAML 并批量运行 run_all + appworld evaluate，最后按 task_goal_completion 最高、并列时 total input tokens 最低选为 best_ 配置（run_ctxopt_pipeline.py:407-437）。这是 experiments/ 下的离线研究脚本，不在生产运行时库中。（证据：`reference_project/acon/experiments/prompt_optimizer/unified_update_history_prompt.py:235-489；reference_project/acon/experiments/prompt_optimizer/unified_update_history_prompt.py:504-644；reference_project/acon/experiments/prompt_optimizer/prompts/history_regression_prompt.jinja:1-58；reference_project/acon/experiments/prompt_optimizer/prompts/history_prompt_optimizer_prompt_by_samples.jinja:1-48；reference_project/acon/experiments/appworld/run_ctxopt_pipeline.py:51-85；reference_project/acon/experiments/appworld/run_ctxopt_pipeline.py:407-437`，证据等级：source）
- **KV-cache 友好的 V2 压缩器（已实现但未接入运行路径）**：HistoryOptimizerV2 / ObservationOptimizerV2 不单独构造 system+user 压缩请求，而是 deepcopy 当前 session（raw_history）后，把渲染好的压缩指令以『\n[COMPRESSION START]\n』追加到最后一条消息末尾，再把整个 messages 列表交给同一 LLM（history_optimizer.py:302-325，obs_optimizer.py:251-285）；类注释明确目的是复用 agent LLM 的 KV cache（history_optimizer.py:231-232）。但 MemoryManager 只读取 history_version/obs_version 后没有据此选择类，hist_cls/obs_cls 恒为 HistoryOptimizer/ObservationOptimizer（memory.py:50-57）；全仓库 grep 未找到这两个 V2 类的实例化点。因此它只是 source 可见、尚未启用的候选设计，不能当作实际生效的机制。（证据：`reference_project/acon/src/productive_agents/ctxopt/history_optimizer.py:216-325；reference_project/acon/src/productive_agents/ctxopt/obs_optimizer.py:188-285；reference_project/acon/src/productive_agents/agents/memory.py:50-57；reference_project/acon/src/productive_agents/agents/memory.py:339-353；reference_project/acon/src/productive_agents/ctxopt/base.py:190-211`，证据等级：source）

**关联 Kiana 模块**：`kiana-compaction`、`kiana-session-core`、`kiana-session`、`kiana-evals`

**Kiana 当前状态**：Kiana 已有成熟的 history compaction：CompactionSettings 以 reserve_tokens=16384、keep_recent_tokens=20000 判定与切点（prepare_compaction/compact），结构化摘要支持 previous-summary 合并（structured_summary_prompt），SessionManager 以事务方式追加 compaction 条目；AgentSession 在阈值/溢出时触发 run_auto_compaction。工具输出侧只有确定性 pruning（prune_tool_outputs：清除/截断/superseded 判定），未找到 LLM 逐条改写 observation 的实现；kiana-evals 是文档评测运行器，未找到『轨迹回归分析 → 重写压缩 prompt』的离线优化闭环。检索路径：crates/kiana-compaction/src/{compaction,pruning,structured_summary,gate,pipeline}.rs、crates/kiana-session-core/src/{messages,compaction_support}.rs、crates/kiana-session/src/agent_session/、crates/kiana-evals/src/*.rs。（证据：`crates/kiana-compaction/src/compaction.rs:319-347；crates/kiana-compaction/src/compaction.rs:2360-2368；crates/kiana-compaction/src/compaction.rs:2522-2545；crates/kiana-compaction/src/pruning.rs:84-96；crates/kiana-compaction/src/pruning.rs:466-470；crates/kiana-compaction/src/structured_summary.rs:130-155；crates/kiana-compaction/src/structured_summary.rs:360-368；crates/kiana-session/src/agent_session/compaction.rs:514-539；crates/kiana-session/src/agent_session/compaction.rs:669-750；crates/kiana-session-core/src/messages.rs:73；crates/kiana-session-core/src/messages.rs:354-360；crates/kiana-session-core/src/compaction_support.rs:127-141`）

**与 Kiana 问题的契合**：Kiana 的真实问题是长任务上下文增长与压缩质量：历史摘要已有 kiana-compaction 覆盖，observation 级只有确定性 pruning，且压缩 prompt 缺少基于真实轨迹回归的迭代方法。ACON 恰好研究这两块，但其运行循环绑定 Python 基准环境、默认每次 observation 都额外调用 LLM、仓库无测试，且引入压缩 prompt 会改变 Kiana 发往 Provider 的请求与事件顺序，违背 TS 行为保真。因此它是『压缩边界规则与离线评测方法』的证据来源，不是可整体移植的运行时架构。

**值得研究**：
- 对比 ACON 的『保留首条任务指令 + 最近 k 轮 + <HISTORY_SUMMARY> + 会话重置』边界（memory.py:387-499）与 Kiana compaction 的 keep_recent_tokens 切点：哪一类边界在长任务中更少丢失任务目标，可用现有 session fixture 做回放对比。
- 评估 observation 级 LLM 改写是否值得引入：ACON 用 obs_summarization_threshold（默认 -1 表示总是压，配置设 256）门控（obs_optimizer.py:66、:147-169），而 Kiana 只有确定性 pruning；需要量化 LLM 改写相对确定性清除/截断的 token 节省与任务成功率收益。
- 把 ACON 的离线诊断闭环（baseline/optimized 轨迹对比 → 结构化回归 JSON → 重写压缩 prompt → 批量评测选优，unified_update_history_prompt.py:235-644）改造成 Kiana compaction prompt 的评测方法；kiana-evals 当前只做文档评测，不覆盖压缩 prompt 调优。

**不适合迁移**：
- 运行循环绑定 AppWorld/OfficeBench/smolagents 的 env.step 观察-动作接口（unified_agent.py:302-434），与 Kiana 的工具调用循环、事件协议和会话条目模型不同，不能直接移植。
- 默认对每条 observation 调一次 LLM 改写（obs_summarization_threshold=-1 即总是压缩，obs_optimizer.py:66、:157-159），会改变 Kiana 发往 Provider 的请求字节、token 用量与错误/事件顺序，只能作为可选实验特性，不能进入行为保真默认路径。
- LLMLingua 分支通过硬编码 http://localhost:9999/compress 调用外部服务（base.py:213-216），LoRA 蒸馏依赖 unsloth/TRL/GPU（finetune_sft_unsloth.py:1-30），均超出 Kiana 的产品范围与本地可复现约束。

**版本 / 证据 / 许可证风险**：
- 仓库无测试：find 未发现 tests/ 或 test_*.py，pyproject.toml:58 的 pytest 配置没有对应测试；所有机制只有源码（source）证据，没有 test 级证据。
- 浅克隆：git rev-parse --is-shallow-repository 为 true，只有 1 个 commit；无法追溯实现演进，也无法确认快照 2025-10-14（manifest snapshot_age_days=392）之后上游是否更新（禁止联网核对）。
- 研究框架而非产品：核心能力分散在 experiments/ 脚本中，库 API（productive_agents.*）没有测试与版本化契约；README 描述的标准化流水线与 experiments 脚本强耦合。
- 文档/实现不一致：experiments/appworld/README.md:30-40 称『without context compression』的命令却传入 history 压缩 yaml；run_all.py:104-110 的 elif args.co_config_path 分支不可达，配置文件缺失时直接抛异常而非 warning。另外 MemoryManager 把 debug_mode 硬编码为 True（memory.py:62），运行时始终带调试日志。
- 摘要解析依赖关键词：base.py:125-140 只截取 '# History Summary' / '# Refined Observation' 之后的文本；模型偏离输出格式时会把原始输出当摘要静默写入，且没有校验或回滚。
- 默认无条件压缩且无质量门禁：阈值 -1 时总是压缩（history_optimizer.py:146-148、obs_optimizer.py:157-159）；优化失败只被 try/except 吞掉（unified_agent.py:356-364、:385-398），没有 Kiana 的 gate/fallback/recovery 机制。
- V2 压缩器（KV-cache 复用）只有类定义：memory.py:50-57 读取 history_version/obs_version 后未用于选择类，grep 未找到 HistoryOptimizerV2/ObservationOptimizerV2 的实例化点；配置字段暗示的能力实际不可达。
- 依赖 OpenAI/Azure 私有配置与 subtrate_api.py（文件名拼写如此）的端点解析；HistoryRetriever 还需要 embedding 服务与 scikit-learn（history_optimizer.py:327-333、:366-368），离线不可复现。
- manifest 分类『动态上下文与多分支对话』与仓库实际（long-horizon agent 的上下文压缩）不完全吻合，按 manifest 原样保留；许可证为 MIT（LICENSE 首行 'MIT License'），与 manifest 一致，无许可证风险。

<a id="repo-cat-5"></a>
### 规划、反思、学习与自主决策

#### dspy

- **路径**：`reference_project/dspy`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/stanfordnlp/dspy.git
- **Commit**：`efcb1e4232b90705a414e4b4e7cf47b503764c53`（快照 2026-11-07）
- **许可证**：MIT
- **分类**：规划、反思、学习与自主决策；**相关性**：low

**是什么**：面向 LM 程序的 Python 框架：用 Signature 声明 I/O、Adapter 编译提示词、Teleprompter 按指标优化示例与指令。

**入口与调用链**：
- `reference_project/dspy/dspy/predict/predict.py` · `Predict.forward`：公开 API `dspy.Predict(signature)(**inputs)` 的核心链路：_forward_preprocess 选择 LM、合并 config、补字段默认值并校验输入；随后 resolve_adapter → Adapter.__call__ → BaseLM.__call__，最后把 completion 转为 Prediction。
- `reference_project/dspy/dspy/predict/react.py` · `ReAct.forward`：agent 入口：把用户 Signature 扩成 history/tools/turn_budget → next_thought/tool_calls，循环 Predict、执行工具、写 history，直到 submit、空工具调用、解析失败、上下文超限或 max_iters。
- `reference_project/dspy/dspy/teleprompt/bootstrap.py` · `BootstrapFewShot.compile`：离线优化入口：用 metric 过滤 teacher/student 在 trainset 上的轨迹，把成功轨迹转成 few-shot demos；与 Evaluate 共同构成指标驱动的编译/评测流程。

**核心机制**：
- **Signature + Adapter 的声明式 I/O 与提示词编译**：Signature 以 pydantic 字段声明输入/输出（类型、desc、默认值）；Predict.forward 把 signature/demos/inputs 交给 Adapter。Adapter.__call__ 固定为 _call_preprocess → format → LM 调用 → _call_postprocess：预处理把可由原生 tool calling 处理的字段从签名中删除并转为 provider tools，format 生成 system 指令与多轮 messages，postprocess 把响应解析回原签名字段并补默认值。ChatAdapter 用 `[[ ## field ## ]]` 标记（parse 见 dspy/adapters/chat_adapter.py:216），并自带一次 JSONAdapter 回退，但仅在 AdapterParseError 且尚未向流发射内容时触发（dspy/adapters/chat_adapter.py:78-94）。Signature 定义见 dspy/signatures/signature.py:271，format 入口见 dspy/adapters/base.py:312。（证据：`reference_project/dspy/dspy/adapters/base.py:259`，证据等级：source）
- **ReAct 有界工具循环与可回放 history**：ReAct 构造内部签名（history/tools/turn_budget → next_thought/tool_calls），并把 submit 注入为唯一终局工具；每轮一次 Predict，工具结果以 ToolCallResults 写回 history（dspy/predict/react.py:279）。终止原因显式区分 submit/empty_tool_calls/parse_error/context_window_exceeded/max_iters，预算耗尽走 forced submit（react.py:295）；未知工具与工具异常被转成 observation 文本而不是中断循环（react.py:233-253）。turn_budget 每轮随输入存入 history event，使下一轮请求是上一轮的严格前缀；tests/predict/test_react.py:428 直接断言相邻请求互为前缀，目的是命中 provider prompt cache。（证据：`reference_project/dspy/dspy/predict/react.py:139`，证据等级：source）
- **LM 调用层的两级缓存、调用历史与候选展开**：BaseLM 把 cache/retry/candidate fan-out/usage/callbacks/history 收在单请求契约之外，engine 只实现 complete(Request) -> Response（dspy/clients/base_lm.py:62-84）。Cache 以规范化 request 的 sha256 为 key（pydantic 类型转 JSON schema、pydantic 实例转 dict、callable 转源码文本），采用内存 LRU + diskcache 两级（dspy/clients/cache.py:34、cache_key 见 cache.py:107）；rollout_id 与 n 让同一请求的多次采样拥有独立缓存身份。__call__ 走 prepare/execute/finalize（base_lm.py:182-211），测试覆盖 key 生成与两级缓存（tests/clients/test_cache.py:118、142）。（证据：`reference_project/dspy/dspy/clients/base_lm.py:182`，证据等级：source）
- **程序状态 dump/load 与不可信状态净化**：Module.dump_state 递归收集每个 Predict 的 demos/instructions/signature/LM 状态；save/load 支持 .json 与 cloudpickle .pkl，.pkl 默认拒绝加载（dspy/primitives/base_module.py:172、251）。load_state 先在 deepcopy 上试跑，成功后才修改 self（base_module.py:160-170）；Predict.load_state 默认剥离 api_base/base_url/model_list（dspy/predict/predict.py:27-38、98-135），自定义 LM 类必须 allow_unsafe_lm_state=True 才导入。tests/predict/test_predict.py:358 验证默认忽略序列化 endpoint 覆盖并发出 warning。（证据：`reference_project/dspy/dspy/primitives/base_module.py:160`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-ai`、`kiana-resources`、`kiana-session-core`

**Kiana 当前状态**：逐 crate 实际检索结果：(1) kiana-agent-core：内层循环每次 provider 请求 = 一个 budget turn（crates/kiana-agent-core/src/agent_loop.rs:646），BudgetConfig.max_turns 为硬上限（crates/kiana-agent-core/src/budget.rs:117），loop_guard 已覆盖 12 类重复/停滞检测（crates/kiana-agent-core/src/loop_guard.rs:1-20）；未找到 DSPy 式“history event 原样保存每轮输入并保持请求前缀”的机制——prepare_next_turn 允许整体替换 context（agent_loop.rs:680-692）。(2) kiana-ai：provider 重试统一由 retry_provider_request 承担（crates/kiana-ai/src/utils/provider_retry.rs:105、1677），usage 单列 cache_read/cache_write（crates/kiana-ai/src/types.rs:549-560），provider 侧 prompt cache 的 key/cache_control 有实现（crates/kiana-ai/src/api/openai_prompt_cache.rs:59；anthropic_messages.rs:474-492）；对 crates/ 全量 grep 'response cache|response_cache|llm cache|lm cache|diskcache|LruCache' 无命中，现有实现中未找到 DSPy 式本地 LM 响应缓存。(3) kiana-resources：system prompt 是结构化 section + diff patch（crates/kiana-resources/src/system_prompt.rs:1-31、276、501），不是按调用签名编译；对 crates/kiana-resources/src 与 crates/kiana-tools/src grep 'signature|input_schema|output_schema' 仅命中 text_signature/output_schema 等工具字段，现有实现中未找到 declarative Signature/Adapter 抽象。(4) kiana-session-core：会话是 append-only JSONL 树、typed 视图 + raw 逐字回放（crates/kiana-session-core/src/session_manager.rs:1-24），usage_totals 汇总缓存 token（crates/kiana-session-core/src/usage_totals.rs:61）；对 crates/kiana-session-core/src、crates/kiana-session/src、crates/kiana-config/src grep 'dump_state|load_state|allow_unsafe|unsafe_lm' 无命中，现有实现中未找到程序状态序列化与 api_base/base_url allowlist 净化。（证据：`crates/kiana-agent-core/src/agent_loop.rs:646, crates/kiana-agent-core/src/budget.rs:117, crates/kiana-agent-core/src/loop_guard.rs:1, crates/kiana-ai/src/utils/provider_retry.rs:105, crates/kiana-ai/src/types.rs:549, crates/kiana-ai/src/api/openai_prompt_cache.rs:59, crates/kiana-resources/src/system_prompt.rs:276, crates/kiana-session-core/src/session_manager.rs:1, crates/kiana-session-core/src/usage_totals.rs:61`）

**与 Kiana 问题的契合**：DSPy 的定位是离线编程/优化 LM 程序，而不是 coding agent 运行时；Kiana 的真实问题（与 TS 参照实现行为保真、会话恢复与原子写、上下文压缩、权限/沙箱、取消与 budget）在 DSPy 中没有对应实现，因此无直接对应，relevance=low。仅有两个窄点可作为设计对照而非移植：ReAct 的 prefix-stable 请求构造与 provider prompt cache 的关系；以及从不可信序列化状态加载时对 endpoint 键的净化。

**值得研究**：
- 对照 ReAct 的 history 事件设计（dspy/predict/react.py:279-293 把每轮 turn_inputs、next_thought、tool_calls 原样存入 history；tests/predict/test_react.py:428 断言相邻请求互为前缀），研究 Kiana 的 prepare_next_turn 整体替换 context 与工具差量写入 system 消息（crates/kiana-agent-core/src/agent_loop.rs:680-692）是否破坏 provider prompt cache 前缀；这是可测量的缓存命中问题，不必改变行为契约。
- 研究 ChatAdapter 的解析失败回退边界：只在 AdapterParseError 且未向流发射内容时回退 JSONAdapter 一次，配置错误/引擎失败直接上抛（dspy/adapters/chat_adapter.py:70-94；dspy/adapters/base.py:290、309）。对照 Kiana 的 streaming parser/JSON 修复路径，排查是否存在“已流式输出后重试导致可见输出重复”或“把配置错误当解析错误重试”的同类风险。
- 研究 Predict.load_state 的不可信状态净化：默认剥离 api_base/base_url/model_list、自定义 LM 类必须显式 opt-in，并先在 deepcopy 上试加载（dspy/predict/predict.py:27-38、98-135；dspy/primitives/base_module.py:160-170）。评估 Kiana 从磁盘或外部导出的会话/配置是否需要同类 endpoint 与凭据 allowlist 边界。

**不适合迁移**：
- Teleprompter/MIPROv2/GEPA 等离线提示词与示例优化：Kiana 的 system prompt 与工具文案是逐字保真的 TS 契约（crates/kiana-resources/src/system_prompt.rs:1-31），不存在可自由优化的 demo 集；引入优化器会制造第二个 prompt 事实源并破坏行为保真。
- Python pickle/cloudpickle 程序序列化与 dspy.settings 全局 contextvar 配置：在 Rust 单线程 LocalSet、显式状态传递与 CancellationToken 的约束下没有对应物，不应照搬。
- Refine/BestOfN 的多次采样 + reward_fn + 逐模块 LLM advice 注入：依赖额外 LM 调用与运行期生成的提示词补丁，与 Kiana 的 budget/取消/可恢复语义不兼容，且本次未找到证据表明它能改善 coding agent 的编辑正确率。

**版本 / 证据 / 许可证风险**：
- 快照处于版本过渡期：pyproject.toml:11 写 version="3.4.1"、pyproject.toml:18 声明 Development Status 3 - Alpha，但 dspy/clients/base_lm.py:77 声称 OpenAI-style messages/forward 已在 DSPy 3.5 移除，dspy/predict/react_v2.py:10 又指向 3.6；不能把该快照当作某个稳定发布版的行为契约。
- 本地仓库是浅克隆（git rev-parse --is-shallow-repository 返回 true），历史与 tag 不完整；所有结论仅对该 commit efcb1e4232b90705a414e4b4e7cf47b503764c53 成立。
- gepa==0.1.4 仅支持 python_version < '3.15'（pyproject.toml 依赖声明），优化器可复现性受外部包与 Python 版本限制；本次未运行任何优化器或测试，优化效果只有 README/论文层面的宣称。
- 只抽查了 predict/adapters/clients/primitives/teleprompt 的运行时代码；dspy/_vendor/lm15（约 2.0 MB）与各 provider 后端未验证，可能存在未覆盖的边界行为。
- 许可证为 MIT（LICENSE 首行 'MIT License'），与 manifest 一致；若后续引用或移植代码，仍需保留 Stanford Future Data Systems 的版权与许可声明。

#### gpt-researcher

- **路径**：`reference_project/gpt-researcher`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/assafelovic/gpt-researcher.git
- **Commit**：`3582a6841fe7dc801e2a34e34ee408641aea9bce`（快照 2026-10-10）
- **许可证**：Apache-2.0
- **分类**：规划、反思、学习与自主决策；**相关性**：low

**是什么**：面向网络与本地资料的深度研究代理：规划子问题、并发抓取、相关性过滤上下文并生成带引用报告。

**入口与调用链**：
- `reference_project/gpt-researcher/gpt_researcher/agent.py` · `GPTResearcher.conduct_research`：公开编排入口（第 343 行）：先选 agent/role，再委派 ResearchConductor.conduct_research；report_type=deep_research 时转交 deep_researcher.run。对象在 __init__ 里组合各 skill（第 186-196 行）。
- `reference_project/gpt-researcher/gpt_researcher/skills/researcher.py` · `ResearchConductor.conduct_research`：研究主链路（第 97 行）：按 source_urls / report_source 选择 URL、web、local、hybrid、vectorstore 路径，汇总 research_data，cfg.curate_sources 为真时走 SourceCurator，最后写入 researcher.context。
- `reference_project/gpt-researcher/gpt_researcher/context/select.py` · `select_context`：统一上下文选择入口（第 53 行）：研究子查询（经 ContextManager）与 chat RAG（backend/chat/chat.py:187）共用；按 CONTEXT_FILTER 分派 none/jev/embeddings/keyword，短内容短路，过滤失败降级。

**核心机制**：
- **CONTEXT_FILTER 降级阶梯：短内容短路 → jev → keyword**：resolve_context_filter 归一化配置：auto 在存在 TYPESAFE_API_KEY 时选 jev，否则 keyword；未知值告警后按 auto。select_context 先判断总字符 < COMPRESSION_THRESHOLD（默认 8000）且 pages 数 ≤ max_results，满足则直接全量 pretty_print，不构建任何过滤器；jev 分支只捕获 JevError 后继续往下；embeddings 分支任何异常也继续往下；最终必然落到本地 LexicalContextCompressor。也就是说供应商故障或错误配置都不会让一次 run 没有上下文，且 keyword 路径不依赖模型、API 或 embedding。（证据：`reference_project/gpt-researcher/gpt_researcher/context/select.py:38; reference_project/gpt-researcher/gpt_researcher/context/select.py:68; reference_project/gpt-researcher/gpt_researcher/context/select.py:76; reference_project/gpt-researcher/gpt_researcher/context/select.py:83; reference_project/gpt-researcher/gpt_researcher/context/select.py:99; reference_project/gpt-researcher/gpt_researcher/config/variables/default.py:7; reference_project/gpt-researcher/backend/chat/chat.py:187`，证据等级：source）
- **BM25 + 相对阈值的关键词选块（LexicalContextCompressor）**：tokenize 做小写、\w+ 分词、去停用词与轻量复数词干；bm25_scores 用 k1=1.5、b=0.75，IDF 只由本批 chunks 自身统计（不是全局语料）。select 以最高分为基准，只保留 score ≥ relative_threshold*best 的 chunk（keyword 模式阈值 0.5、上限 25），零关键词命中时退回各页开头 chunks；chunk 由 RecursiveCharacterTextSplitter(1000/100) 切分。相对阈值的目的写在类注释里：一页只有一个相关段落时，不为了填满预算把整页填充文本也拉进来。（证据：`reference_project/gpt-researcher/gpt_researcher/context/lexical.py:31; reference_project/gpt-researcher/gpt_researcher/context/lexical.py:44; reference_project/gpt-researcher/gpt_researcher/context/lexical.py:48; reference_project/gpt-researcher/gpt_researcher/context/lexical.py:95; reference_project/gpt-researcher/gpt_researcher/context/lexical.py:101; reference_project/gpt-researcher/gpt_researcher/context/lexical.py:103; reference_project/gpt-researcher/gpt_researcher/context/select.py:34`，证据等级：source）
- **规划 → 并发子查询 → 分支失败隔离 + 有界递归深研**：每个 query 先用首轮检索结果让 LLM 规划子查询（plan_research），再把原 query 追加回列表；子查询用一次 asyncio.gather 并发执行 _process_sub_query，每分支独立 search/scrape/context-filter。分支内任何异常被捕获后返回空串，顶层过滤空值再拼接，所以单分支失败不会终止整次研究。deep_research 按 breadth/depth 递归：每层用 Semaphore(concurrency_limit) 限流，子 researcher 继承父 visited_urls 去重；depth>1 时以 researchGoal+followUpQuestions 生成下层 query、breadth 收缩为 max(2, breadth//2)，但递归是在结果循环里逐个 await 的串行调用；某一层全部失败就提前停止（#1579）；最后 trim_context_to_word_limit 从最新往回保留到 MAX_CONTEXT_WORDS=25000。（证据：`reference_project/gpt-researcher/gpt_researcher/skills/researcher.py:68; reference_project/gpt-researcher/gpt_researcher/skills/researcher.py:392; reference_project/gpt-researcher/gpt_researcher/skills/researcher.py:520; reference_project/gpt-researcher/gpt_researcher/skills/researcher.py:663; reference_project/gpt-researcher/gpt_researcher/skills/researcher.py:822; reference_project/gpt-researcher/gpt_researcher/skills/deep_research.py:18; reference_project/gpt-researcher/gpt_researcher/skills/deep_research.py:219; reference_project/gpt-researcher/gpt_researcher/skills/deep_research.py:432; reference_project/gpt-researcher/gpt_researcher/skills/deep_research.py:505; reference_project/gpt-researcher/gpt_researcher/skills/deep_research.py:541; reference_project/gpt-researcher/gpt_researcher/skills/deep_research.py:552`，证据等级：source）
- **测试锁定的降级链与相对阈值语义**：test_jev_without_a_key_falls_back_to_keyword_ranking_not_embeddings 用“一调用就 AssertionError”的 embeddings 工厂证明无 key 回退不会构建 embedding，并断言只保留相关页；test_resolve_context_filter 参数化锁定 auto/JEV 大小写/未知值→keyword；test_relative_threshold_drops_filler_instead_of_filling_the_budget 断言 loose 模式填满 10 条而 threshold=0.5 只保留 answer 页；test_no_keyword_overlap_falls_back_to_opening_chunks 锁定零命中退回开头 chunks。这些测试使用本地 fake client 或纯函数，不依赖网络。（证据：`reference_project/gpt-researcher/tests/test_jev_context_filter.py:135; reference_project/gpt-researcher/tests/test_jev_context_filter.py:163; reference_project/gpt-researcher/tests/test_lexical_context_filter.py:39; reference_project/gpt-researcher/tests/test_lexical_context_filter.py:47`，证据等级：test）

**关联 Kiana 模块**：`kiana-compaction`、`kiana-memory`、`kiana-session`、`kiana-durable`、`kiana-builtin-extensions`

**Kiana 当前状态**：Kiana 的上下文路径是“压缩/裁剪”而非“按相关性选块”。kiana-compaction 的 prune_tool_outputs 只按结构性规则清理 tool-result（保护最新 40k token、最小回收 20k、superseded/useless 模板），随后 prepare_with_pruning → LLM 结构化摘要，摘要失败走确定性 fallback，pipeline 保证 all-or-nothing；触发点由 AgentSession.run_auto_compaction 在阈值/溢出时决定。在本次检索范围（crates/kiana-compaction/src、crates/kiana-tools/src、crates/kiana-session-core/src）内没有 BM25、词法打分、相对阈值或 embedding 相关性选块；但工作区其它 crate 已有两份独立 BM25，均服务工具搜索、不用于会话或记忆上下文：crates/kiana-durable/src/search.rs:186 的 rank_documents（K1=1.2、B=0.75，只返回 name、不暴露分数；同文件第 30 行注明仓库还有一份实现）与 crates/kiana-builtin-extensions/src/tool_search/tool.rs:330 的 Bm25Ranker（默认 k1=1.2、b=0.75，可配置，返回 name+score）。两者都只按“score > 0”过滤后取 top-k，没有 gpt-researcher 的“score ≥ threshold×best”相对阈值选块，因此 BM25 本身不是空缺，空缺的是“相对阈值 + 预算内选块”这一决策层。最接近的同类机制在 kiana-memory：召回把 manifest 交给模型 side query（最多 5 条），provider 失败/超时立即回退到 heuristic_select（名称+4、路径/描述+2、整句+3、路径片段+6 的加权包含计分，非 BM25），再按 token 预算裁剪；也就是“模型选择 + 关键词回退”的同类阶梯，但不用于工具输出或会话上下文。并行研究编排方面，Kiana 的 subagent Work Graph 明确不引入调度器/队列，只是 Work 账本的只读投影，并行来自互相独立的可运行分支。（证据：`crates/kiana-compaction/src/pruning.rs:43; crates/kiana-compaction/src/pruning.rs:466; crates/kiana-compaction/src/pipeline.rs:452; crates/kiana-compaction/src/fallback.rs:267; crates/kiana-compaction/src/compaction.rs:1037; crates/kiana-session/src/agent_session/compaction.rs:669-750; crates/kiana-memory/src/recall.rs:6; crates/kiana-memory/src/recall.rs:470; crates/kiana-memory/src/recall.rs:504; crates/kiana-session/src/subagent/work_graph.rs:8; crates/kiana-durable/src/search.rs:30; crates/kiana-durable/src/search.rs:186; crates/kiana-builtin-extensions/src/tool_search/tool.rs:330; crates/kiana-memory/src/config.rs:43`）

**与 Kiana 问题的契合**：无直接对应。GPT Researcher 解决的是“检索到的网页 chunk 哪些进入写报告的上下文”，入口是 web/local research 流水线；Kiana 没有 web 检索子系统（内置工具只有 read/bash/powershell/edit/write/grep/find/ls），其上下文压力来自工具输出与对话历史，已被 pruning + LLM 摘要 + 确定性 fallback 覆盖，且行为逐字节对齐 TS 参照，不能随意插入新的选择策略。可迁移的是“相对阈值选块 + 永不空手降级”这一决策层与离线评测方法（Kiana 已有两份工具搜索用 BM25，缺的不是 BM25 算法本身）；它对 kiana-compaction 的空白清理和 kiana-memory 的启发式回退只是增量参考，不构成 Kiana 当前 P0（会话租约/原子写/恢复顺序/Work 闭环）的证据。

**值得研究**：
- 把 LexicalContextCompressor.select 的“score ≥ 0.5*best、零命中退回开头 chunks”与 kiana-compaction 的 prune_tool_outputs 对照：能否为超长单条工具输出（read/grep 结果）做纯确定性选块，而不是整条 blank；先用真实会话回放测 token 收益与“丢掉关键行”的代价。
- 研究 evals/context_filter 的 replay 方法（固定 (sub_query, pages)，只替换过滤策略，context precision + 双序 pairwise 判定）能否复用为 Kiana 上下文策略的离线评测骨架；必须保留其 28 题、单模型家族、仅 research_report 的 caveat。
- 对照 kiana-memory recall 的 side-query → heuristic_select 回退（recall.rs:270、recall.rs:504）与 gpt-researcher 的 jev → keyword 回退，评估 heuristic_select 是否值得引入 BM25 + 相对阈值；但不要新增第三份 BM25：应评估复用 crates/kiana-durable/src/search.rs:186 的 rank_documents（k1=1.2、b=0.75；它只返回 name，要做相对阈值就得改 API 暴露分数），或抽取共享排序器（kiana-memory 在 ARCHITECTURE.md 中登记为“无 workspace 依赖”，而 kiana-durable 会带入 kiana-ai/kiana-chord/kiana-codemode 等重依赖；kiana-builtin-extensions 位于依赖图 L10，按当前分层不应由 L6 的 kiana-memory 反向依赖）。另注意 gpt-researcher 的 k1=1.5、停用词表与 Kiana 两处实现（k1=1.2、21 个停用词）不同，可迁移的是相对阈值选块策略，不是其分数语义。以 recall 命中日志与真实注入 diff 为证据，而不是直觉。

**不适合迁移**：
- Python asyncio + LangChain/LangGraph + ThreadPoolExecutor 的并发与抓取栈：Kiana 是 Rust 单线程 LocalSet，会话状态 !Send；asyncio.gather 扇出、全局 rate limiter、20+ retriever 与 7 种 scraper 无法照搬，取消语义也不同（gpt-researcher 吞掉分支异常，Kiana 要求 CancellationToken 显式传播）。
- 选择式丢弃文本：报告写作可以丢 chunk，工具结果/diff/错误文本不能；Kiana 的请求字节与 prompt cache 是行为保真契约，新增过滤会改变发给 Provider 的真实请求。
- “skills/” 只是 GPTResearcher 持有的一组 Python 对象（agent.py:186-196），不是可注册能力；不要据此在 Kiana 新建同名 skills 层，kiana-resources/kiana-extensions 已有自己的边界。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository=true，仅 1 个 commit（3582a68，与 manifest 一致），无法追溯历史或测试演变。
- 性能证据等级有限：evals/context_filter/README.md 的实验是 28 题、单一 writer/judge 模型家族（gpt-5.4）、仅 research_report，作者自称 directional evidence；results/*.json 原始数据在仓库内，但不能外推为通用产品性能。
- 错误被静默吞掉：_process_sub_query 捕获所有异常返回空串（researcher.py:654-663），顶层检索失败也返回空（researcher.py:406）；这种“永不失败”模式会破坏 Kiana 的错误可见性与取消语义。
- README 宣称 research runs in parallel，但代码只在同一层用 asyncio.gather 并发（researcher.py:392、deep_research.py:432）；递归分支在 for 循环里逐个 await（deep_research.py:552），且 semaphore 按层新建，并发度不是全局上限（inference，未压测）。
- Repo 是完整研究报告产品（backend/frontend/multi_agents/evals 全套），核心包只占一部分；与 coding agent 运行时相关的只有 context/ 与 skills/researcher.py 的一小部分，不要被目录规模误导。
- 许可证 Apache-2.0 与 manifest 一致（LICENSE 首行 Apache License Version 2.0），无 copyleft 风险；但代码依赖 langchain 生态，只能参考设计，不可复制。

<a id="repo-cat-6"></a>
### Agent 间通信与前端交互协议

#### A2A

- **路径**：`reference_project/A2A`
- **类型**：开源仓库（其他/多语言）
- **仓库**：https://github.com/a2aproject/A2A.git
- **Commit**：`9fff3e08ab33bb7674e7d98fc7c08ae8592bb4bd`（快照 2026-11-05）
- **许可证**：Apache-2.0
- **分类**：Agent 间通信与前端交互协议；**相关性**：low

**是什么**：Linux 基金会下、Google 发起的 Agent 间开放通信协议规范（v1.0 系列），仓库是规范与 proto，不含 agent 实现代码。

**入口与调用链**：
- `reference_project/A2A/specification/a2a.proto` · `service A2AService`：协议唯一的机器可读定义：11 个 RPC（SendMessage、SendStreamingMessage、GetTask、ListTasks、CancelTask、SubscribeToTask、push notification config 的增删查、GetExtendedAgentCard）及全部消息类型；是各语言 SDK 的生成源。
- `reference_project/A2A/docs/specification.md` · `§3.1 Core Operations`：与传输绑定无关的操作语义：每个操作的输入输出、错误、阻塞/非阻塞返回、Task 生命周期与多轮交互。
- `reference_project/A2A/docs/topics/life-of-a-task.md` · `Life of a Task`：叙述性说明 Message 与 Task 的取舍、contextId 分组、Task 不可变性与 follow-up/parallel task 语义。

**核心机制**：
- **AgentCard 能力清单与发现**：AgentCard 以 supportedInterfaces（有序，首项为首选 endpoint）、capabilities（streaming/pushNotifications/extendedAgentCard）、skills、securitySchemes、extensions 描述 agent；字段与 REQUIRED 约束由 proto 固定。规范要求通过 https://{domain}/.well-known/agent-card.json、registry 或直接配置发现，并在调用可选能力前校验 capabilities，缺能力必须返回 UnsupportedOperationError 或 PushNotificationNotSupportedError（docs/specification.md:1988、:569）。（证据：`reference_project/A2A/specification/a2a.proto:362`，证据等级：source）
- **Task 数据模型与九态生命周期**：Task 是服务端拥有的工作单元，含 status、artifacts、history 与 contextId；TaskState 九态中 COMPLETED/FAILED/CANCELED/REJECTED 为终态，INPUT_REQUIRED/AUTH_REQUIRED 为可继续的中断态。规范进一步规定 SendMessage 默认阻塞到终态或中断态（return_immediately=true 才立即返回），终态 Task 不可重启，继续交互必须新建 Task 并复用 contextId（docs/specification.md:442、docs/topics/life-of-a-task.md:77）。（证据：`reference_project/A2A/specification/a2a.proto:187`，证据等级：source）
- **三通道任务更新与事件重放**：同一 Task 支持 GetTask 轮询、SendStreamingMessage/SubscribeToTask 的 SSE 流、以及 HTTP POST webhook push 三种更新通道。流式要求事件按生成顺序投递、同一 Task 可多订阅者广播且各流顺序一致、单流关闭不影响任务生命周期；SubscribeToTask 首帧必须回放当前 Task，以防 GetTask 与订阅之间丢信息；push 至少一次投递、客户端需幂等（docs/specification.md:683、:691、:311、:884）。（证据：`reference_project/A2A/docs/specification.md:646`，证据等级：docs）
- **JSON-RPC/ProtoJSON 线格式与错误码分层**：标准绑定为 JSON-RPC 2.0 over HTTP(S) 加 SSE；JSON 字段用 camelCase，枚举用 ProtoJSON 的 SCREAMING_SNAKE_CASE，序列化遵循 ADR-001；A2A 专用错误码固定为 -32001..-32009 并映射到 gRPC/HTTP（如 TaskNotFoundError=-32001/404），错误 data 项必须带 @type（docs/specification.md:1204、:1182、:2480；adrs/adr-001-protojson-serialization.md）。（证据：`reference_project/A2A/docs/specification.md:2262; reference_project/A2A/docs/specification.md:1204; reference_project/A2A/docs/specification.md:1182; reference_project/A2A/docs/specification.md:2480`，证据等级：docs）

**关联 Kiana 模块**：`kiana-session`、`kiana-durable`、`kiana-rpc-print`、`kiana-mcp`

**Kiana 当前状态**：现有实现中未找到 A2A 协议（AgentCard、A2A JSON-RPC 方法、TaskStatusUpdateEvent/TaskArtifactUpdateEvent、SubscribeToTask、任务级 SSE 订阅）的任何实现；检索过 crates/kiana-session、kiana-durable、kiana-rpc-print、kiana-mcp、kiana-agent-core、kiana-chord 的 src 与 docs，唯一出现 A2A 字样的位置是 docs/adr/work-orchestration.md:58，明确把「A2A wire protocol」列为首期出界项。相邻能力：kiana-session 的 subagent/work.rs 定义 WorkRequest/WorkResult，work_store.rs 用 durable 文档记录 running/terminal 两态并在重启后 sweep 遗留 Work（crates/kiana-session/src/subagent/work.rs:126、crates/kiana-session/src/subagent/work_store.rs:1）；kiana-durable 有持久 TaskRecord/TaskState/TaskStatus 与 TaskScheduler（crates/kiana-durable/src/types.rs:1988、:2120）；kiana-rpc-print 的 daemon 以 hyper 提供 SSE/WebSocket/REST 事件流，EventFeed 用 durable replay log 加 since 游标补放（crates/kiana-rpc-print/src/daemon.rs:1、crates/kiana-rpc-print/src/event_feed.rs:324）；kiana-mcp 实现 JSON-RPC 2.0 消息判别与 stdio/streamable HTTP 传输（crates/kiana-mcp/src/jsonrpc.rs:182、crates/kiana-mcp/src/jsonrpc.rs:319）。这些都不是跨厂商 agent 互操作协议。（证据：`crates/kiana-session/src/subagent/work.rs:126; crates/kiana-session/src/subagent/work_store.rs:363; crates/kiana-durable/src/types.rs:1988; crates/kiana-rpc-print/src/event_feed.rs:324; crates/kiana-mcp/src/jsonrpc.rs:182; docs/adr/work-orchestration.md:58`）

**与 Kiana 问题的契合**：无直接对应。A2A 解决的是独立厂商/框架的 agent 之间发现、任务委派与跨进程异步更新；Kiana 当前是单线程 LocalSet 上的 coding agent，子代理与 Work 协议是进程内运行时（kiana-session），对外接口是本地 stdin/stdout RPC（kiana-rpc-print），且 docs/adr/work-orchestration.md:58 已明确把 A2A wire protocol 排除在首期之外。只有在未来实施「异构 Agent 集群/远程委派」时，A2A 的 Task 状态机、能力清单与事件重放语义才有参考价值；当前没有需要该协议闭合的产品问题。

**值得研究**：
- Task 的九态生命周期（终态 vs INPUT_REQUIRED/AUTH_REQUIRED 中断态）与 Kiana 子代理/后台任务的 waiting/interrupted 语义如何对齐：WorkState 目前只有 running/terminal 两态（crates/kiana-session/src/subagent/work_store.rs:363），是否缺少可持久化的中断态表达，以及恢复时如何区分「等待输入」与「崩溃中断」。
- 多订阅者广播、SubscribeToTask 首帧回放当前 Task 与 since 补放的组合，能否补强 kiana-rpc-print EventFeed 的断线续传与慢客户端隔离（当前已有 durable replay log、per-subscription dropping queue 与 SeqCursor，crates/kiana-rpc-print/src/event_feed.rs:324）。
- AgentCard 用 capabilities/extensions 做显式能力声明、缺能力时返回明确错误而非静默降级的模式，能否作为 Kiana daemon/RPC 对外能力声明与向后兼容检查的清单模板；注意其在规范中只是文档声明，无实现代码可验证。

**不适合迁移**：
- 跨厂商 HTTP/gRPC/SSE 传输、公共 AgentCard 发现与 webhook push 面向公网多租户部署；Kiana 当前是本地单进程工具，引入会形成第二套协议栈与安全面（SSRF、鉴权、公网暴露），与 ARCHITECTURE 的依赖 DAG 和不重复 runtime 约束冲突。
- JSON-RPC 2.0 加 ProtoJSON 的 camelCase/SCREAMING_SNAKE_CASE 线格式与 kiana-json 的 JS 语义、TS 行为保真目标不同；不能替换 Kiana 现有落盘/协议 JSON。
- A2A 不规定服务端任务存储、恢复与调度实现，无法直接移植为 kiana-durable 的实现参考；其 Task 语义也不能替代 Kiana 的 WorkStore/durable 状态机。

**版本 / 证据 / 许可证风险**：
- 仓库是规范仓库（specification/a2a.proto 加 docs），没有 server/client 实现代码，也没有测试；无法给出 source/test 级的运行时行为证据，行为结论均来自规范文档声明（docs），已在 core_mechanisms.level 标注。已检索 reference_project/A2A 全部 .py/.ts/.go/.rs/.java 文件与 test/conformance 目录，未找到实现或测试。
- 浅克隆：git rev-parse --is-shallow-repository 为 true，仅 1 个提交；无法追溯设计演进与历史修订，快照结论只代表 commit 9fff3e08。
- 规范版本较新：docs/specification.md 标注 Latest Released 1.0.0，CHANGELOG.md 顶部为 1.0.1（2026-05-26），且 1.0 相对 0.3 包含大量 breaking changes；生态 SDK/实现可能滞后，本快照不能证明互操作性。
- specification/json/a2a.json 是未提交的生成物（specification/json/README.md 明确 non-normative、Do Not Edit），无法从快照直接做 JSON Schema 代码生成或校验。
- A2A 的恢复/持久化只在规范层给出 MUST/SHOULD，未给出算法；若据此推断任何参考实现的崩溃窗口或重复副作用处理，属于证据不足。
- 许可证为 Apache-2.0（LICENSE 首行 Apache License Version 2.0）；允许使用与派生，但复制 proto/规范文本需保留许可证与归属声明。本任务只做索引，未复制代码。

#### A2UI

- **路径**：`reference_project/A2UI`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/google/A2UI.git
- **Commit**：`078b3d5c4fe5541e4390baad1ec5995c6bba6857`（快照 2026-11-08）
- **许可证**：Apache-2.0
- **分类**：Agent 间通信与前端交互协议；**相关性**：low

**是什么**：Google 的 Agent-to-User Interface 开放协议：agent 发送声明式 JSON 组件树，客户端用受信组件目录渲染。

**入口与调用链**：
- `reference_project/A2UI/typescript/core/web_core/src/processing/message-processor.ts` · `MessageProcessor.processMessages (line 593)`：核心入口：接收单条、数组或包裹的消息载荷，按版本适配为内部操作，逐条校验并应用到 SurfaceGroupModel；另有 processMessagesWithErrors 与 processMessagesAsync。
- `reference_project/A2UI/typescript/agents/a2ui_agent/src/processor/generator.ts` · `A2uiGenerator.createProcessor (line 61)`：Agent 生命周期入口：按 renderer capabilities 协商可用 catalog，返回 request-scoped A2uiRequestProcessor（promptSnippet / parseResponse / openStream）。
- `reference_project/A2UI/typescript/agents/a2ui_agent/src/inference-formats/direct-json/response-stream.ts` · `DirectJsonResponseStream (line 133)`：流式入口：逐 chunk 读取模型输出，只对可增长且可重复应用的 updateComponents/updateDataModel 提前发出并应用，其余消息等对象闭合；错误携带 partialResults。

**核心机制**：
- **版本适配器 + 内部操作归一化**：v0.8、v0.9（0.9.1 共用 v0.9 schema）与 v1.0 各用自己的 Zod schema 校验原始 envelope（createSurface/updateComponents/updateDataModel/deleteSurface），再由 VersionAdapter 转成统一的 InternalOperation（内部操作接口自 operations.ts:35 起，InternalOperation 联合类型在 :140）；catalog 与消息版本按显式兼容表加 semver 主版本判定（0.9 与 0.9.1 互通，>=1.0 同主版本兼容），状态层只认归一化后的内部操作，不感知版本语法差异。（证据：`reference_project/A2UI/typescript/core/web_core/src/processing/adapters/base.ts:77-82,224`，证据等级：source）
- **表面状态机：先验证后批量变更 + 增量图界**：updateComponents 先在 Validation pass 对所有组件做 catalog schema/属性校验（PayloadValidator），并做表面级拓扑校验（重复 id、缺失 root、悬空引用、孤儿、环、全局深度上限 50），全部通过后才在 Mutation pass 的 batchWrite 中写入；组件按 id upsert，类型或 catalog 变化时重建。表面组件图另维护 ComponentGraphBound（typescript/core/web_core/src/state/component-graph-bound.ts:38）：仅在验证配置允许悬空引用且不检查可达性时（agent 端 RendererState 用的 IN_PROGRESS_VALIDATION），连续小更新才只复检受影响的引用链；严格配置仍整面重查。（证据：`reference_project/A2UI/typescript/core/web_core/src/processing/message-processor.ts:1560-1565; reference_project/A2UI/typescript/core/web_core/src/validation/payload-validator.ts:166; reference_project/A2UI/typescript/core/web_core/src/validation/integrity-checker.ts:22`，证据等级：source）
- **Agent 端 catalog 协商 + 渲染器影子状态**：A2uiGenerator 用 renderer capabilities（supportedCatalogIds / inlineCatalogs）协商本请求可用 catalog（utils/catalog-resolver.ts:102），A2uiRequestProcessor 由 catalog 生成 promptSnippet 并解析模型输出；RendererState 把同一 MessageProcessor 当作 renderer 的镜像，apply/transaction 用 undo log 原子回滚（renderer-state.ts:93-102），只记录变更量、不复制表面；流式响应因已发给 renderer 而不可回滚。（证据：`reference_project/A2UI/typescript/agents/a2ui_agent/src/utils/renderer-state.ts:123`，证据等级：source）
- **可执行 conformance 套件作为跨语言规范**：conformance/ 用 69 份 YAML 套件把状态机、validator、data model、RPC 与流式解析行为钉成语义无关用例：严格模式下增量 updateComponents 引入环必须失败（validator_v1_0.yaml:1032，描述在 :1033）、孤儿组件必须失败（:255）、data model 的 JSON Pointer 读写与通知有独立套件（data_model.yaml:15-16 的套件说明，首个用例见 :44）。TypeScript 包用 test:conformance 脚本执行（typescript/core/web_core/package.json:144 的脚本别名，wireit 命令定义在 :251-252；typescript/agents/a2ui_agent/package.json:44 另有 vitest 版本），conformance/tests 另有 Python harness 校验用例本身。（证据：`reference_project/A2UI/conformance/core/validator_v1_0.yaml:1033`，证据等级：test）

**关联 Kiana 模块**：`kiana-chord`、`kiana-rpc-print`、`kiana-tui`、`kiana-ext-api`

**Kiana 当前状态**：现有实现中未找到声明式 UI 组件树或 agent→客户端 UI 消息协议。TUI 是命令式 Rust 组件（crates/kiana-tui/src/tui.rs:363-365 的 Component::render(width)->Vec<String>）；客户端协议是封闭命令枚举的 JSONL（crates/kiana-rpc-print/src/rpc_types.rs:74-84 的 RpcCommandType 33 个分支，crates/kiana-rpc-print/src/jsonl.rs:78 的 serialize_json_line）；kiana-chord 有版本化 JSON 帧与严格校验（crates/kiana-chord/src/wire.rs:87 PROTOCOL_VERSION=4、:820 Frame::validate），但服务于对象/契约 RPC，不含 UI 树语义；扩展 UI 是固定方法集（crates/kiana-ext-api/src/ui.rs:548 ExtensionUiContext）。检索过 crates/kiana-{tui,ui-kit,interactive,rpc-print,chord,ext-api,json} 与 docs/，未找到 A2UI、组件目录或 JSON Pointer 数据绑定实现。（证据：`crates/kiana-tui/src/tui.rs:363; crates/kiana-rpc-print/src/rpc_types.rs:74; crates/kiana-chord/src/wire.rs:87; crates/kiana-ext-api/src/ui.rs:548`）

**与 Kiana 问题的契合**：A2UI 解决的是跨信任边界的 agent 生成 UI：远端 agent 只能发送声明式数据，客户端用预审批组件目录渲染。Kiana 是本地终端 coding agent，UI 由固定 Rust TUI 与逐字节对齐 TS 的 RPC/JSONL 协议构成，没有需要 agent 生成组件树的产品面；docs/adr/work-orchestration.md:639-640 也把 AG-UI/A2UI 列为 later、把 A2UI renderer 列为 skip。因此无直接对应，只有协议工程层面的可类比之处。

**值得研究**：
- 协议演进：A2UI 的 adapter→InternalOperation 归一化与显式版本兼容表（0.9↔0.9.1、同主版本 >=1.0）能否用于 kiana-chord wire 的未来帧版本？需先确认现有单版本 PROTOCOL_VERSION=4 的演进约束（crates/kiana-chord/src/wire.rs:87）。
- 多步状态变更的原子性：先整批校验通过后才写入、失败用 undo log 回滚（message-processor.ts:1560、renderer-state.ts:93-102）对 kiana-rpc-print 的客户端命令应用或扩展事件应用是否有参考价值，能避免半应用状态。
- 增量校验与流式应用：ComponentGraphBound 在特定验证配置下只复检受影响引用链（typescript/core/web_core/src/state/component-graph-bound.ts:38，严格配置仍整面重查），以及流式输出只提前应用可增长/幂等消息、非幂等消息等待闭合（direct-json/response-stream.ts:51），是否适用于 Kiana 的流式工具参数解析或 TUI 增量渲染。

**不适合迁移**：
- 核心价值在跨信任边界的声明式 UI 与多平台渲染器生态（React/Lit/Angular/Flutter/SwiftUI）。Kiana 是终端 TUI 且要求与 TS 参照实现行为逐字节一致，引入组件目录与渲染器等于新增第二套 UI 运行时和协议，违背当前产品目标与既有 ADR 裁决。
- 实现依赖 TypeScript/Zod/Preact signals 与 schema 代码生成，Rust 单线程 LocalSet 下无法直接复用；且参考源码只读，不能复制进 Kiana。
- JSON Pointer 数据绑定、表达式求值与数据模型同步面向数据驱动表单，Kiana 无对应产品面；移植只会增加无意义抽象。

**版本 / 证据 / 许可证风险**：
- 浅克隆：.git/shallow 存在且内容为 078b3d5c4fe5541e4390baad1ec5995c6bba6857，git rev-list --count HEAD 为 1，git log 仅该提交（2026-11-08，无父提交）。因此本条目所有结论只对应该 commit 快照：无法从仓库历史追溯版本演进或弃用时间线，也无法核实 Google/A2UI→README 所示 a2ui-project/a2ui 迁移前后的历史；迁移判断只依据快照内 README.md:128，不依据 git 历史。
- 仓库已迁移到 README 中的 github.com/a2ui-project/a2ui（README.md:128 的 clone 命令），而 manifest 记录的是 google/A2UI 与该 commit；外部链接与包发布状态可能过期，本次以 manifest 快照为准。
- 同一仓库包含 v0_8/v0_9/v0_9_1/v1_0 四套规范与 TypeScript/Python/Dart/Swift/Kotlin 多实现；本次结论主要来自 TypeScript web_core 与 agent SDK，其他语言实现未逐一核验，跨实现一致性只有 conformance 套件间接证明。
- typescript/agents/a2ui_agent/KNOWN_GAPS.md 列出未落地项：v0.8 与 Elemental/Atom 格式未实现（KNOWN_GAPS.md:11）、部分 blueprint conformance 未运行（:44-49）；Express 的 openStream 已实现，但在 wrapped 模式下无法恢复缺少 `<a2ui>` 开标签的块（:30-34），不能概括为“Express 不支持 open_stream”。README 的能力宣称不能全部当作已实现证据。
- v0.9 规范声明已关闭（specification/v0_9/README.md:5），v1.0 才是 stable（specification/v1_0/README.md:5）；引用旧版本机制时需核对 v1.0 差异。
- 许可证为 Apache-2.0（LICENSE:2-4），可借鉴设计；但参考仓库只读，本任务未执行其安装/构建/测试脚本，测试结论来自用例文件而非实际运行。

#### CopilotKit

- **路径**：`reference_project/CopilotKit`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/CopilotKit/CopilotKit.git
- **Commit**：`c7815d9ac96f48fb3a64ad8c18e176a870c81763`（快照 2026-11-07）
- **许可证**：MIT
- **分类**：Agent 间通信与前端交互协议；**相关性**：medium

**是什么**：面向 Web 前端的 Agent 交互栈：AG-UI 运行时、线程事件重放与 HITL 审批

**入口与调用链**：
- `reference_project/CopilotKit/packages/runtime/src/v2/runtime/core/fetch-handler.ts` · `createCopilotRuntimeHandler`：框架无关的 fetch 入口（实现见 :336）；把 agent/run、agent/connect、agent/stop、info 等路由分发给对应 handler（分派 switch 见 :652-690），是整个服务端运行时对外的第一入口。
- `reference_project/CopilotKit/packages/runtime/src/v2/runtime/handlers/handle-run.ts` · `handleRunAgent`：服务端单次 run 入口（:22）：取 per-request agent clone、解析 RunAgentInput、做 thread 归属检查、把 messages/state/threadId 写回 agent，再交给 SSE 路径或 Intelligence 路径。
- `reference_project/CopilotKit/packages/core/src/core/run-handler.ts` · `RunHandler.runAgent`：浏览器侧 run 入口（:743）：驱动 agent.runAgent，随后在 processAgentResult（:994）中执行前端工具、处理 interrupt 与递归 follow-up，是 HITL/前端工具链路的起点。

**核心机制**：
- **Per-thread run event store + reconnect replay**：AgentRunner 抽象出 run/connect/isRunning/stop（agent-runner.ts:208-220）。InMemoryAgentRunner 以 threadId 为键维护 InMemoryEventStore：run() 先查单个活跃 run，默认抛 ThreadAlreadyRunningError，可配置 supersede 先 abort 旧 run（in-memory.ts:809、:825）；run 结束用 finalizeRunEvents 补齐终态，并按本 run 的 runId 归属把 compact 后的事件 appendRun 进 historicRuns（:968）；线程级 messagesSnapshot 与 run 生命周期解耦（:212-260）。connect() 先回放所有 historic run 的 compact 事件并按 messageId 去重，再把当前活跃 run 的 ReplaySubject 桥接给连接（:1114、:1149）。stop() 同时置 store.stopRequested 与 per-run finalize control，再 abort agent（:1182）。LRU/FIFO/字节上限驱逐时跳过 running 或 stopRequested 的线程（:476），避免 finalize 中的历史被丢。（证据：`reference_project/CopilotKit/packages/runtime/src/v2/runtime/runner/agent-runner.ts:208; reference_project/CopilotKit/packages/runtime/src/v2/runtime/runner/in-memory.ts:809; reference_project/CopilotKit/packages/runtime/src/v2/runtime/runner/in-memory.ts:968; reference_project/CopilotKit/packages/runtime/src/v2/runtime/runner/in-memory.ts:1114; reference_project/CopilotKit/packages/runtime/src/v2/runtime/runner/in-memory.ts:1182; reference_project/CopilotKit/packages/runtime/src/v2/runtime/runner/in-memory.ts:476`，证据等级：source）
- **Identity-scoped thread ownership (thread id as capability)**：线程由首次 run 的身份认领；未提供 ownerId 的服务端调用使用 NUL 哨兵 ɵSERVER_THREAD_OWNER，绝不等于“所有线程”（agent-runner.ts:68）。connect/read/stop/isRunning 对他人线程与未知线程同样处理（不回放、不报告运行），实现见 in-memory.ts:291 的 isVisibleTo 与 :1114 的 connect；LRU 驱逐后保留 owner 记录一段时间，防止同一个 thread id 被另一个身份重新认领（ɵBoundedThreadStore，in-memory.ts:333）。SQLite runner 用 schema v2 的 thread_owners 表持久化归属，并为无归属的旧线程保留 LEGACY_THREAD_OWNER 语义（sqlite-runner.ts:42、:152）；HTTP 层的 identifyUser 把请求者映射成 ownerId。（证据：`reference_project/CopilotKit/packages/runtime/src/v2/runtime/runner/agent-runner.ts:68; reference_project/CopilotKit/packages/runtime/src/v2/runtime/runner/in-memory.ts:291; reference_project/CopilotKit/packages/runtime/src/v2/runtime/runner/in-memory.ts:333; reference_project/CopilotKit/packages/sqlite-runner/src/sqlite-runner.ts:42; reference_project/CopilotKit/packages/sqlite-runner/src/sqlite-runner.ts:152`，证据等级：source）
- **HITL interrupt state machine + frontend tool execution**：AG-UI standard interrupts 由 ɵInterruptState 归一化：resolve/cancel 记录每个 interrupt 的响应，并与消息历史里已有 tool result 对账（同一 toolCallId 出现多个结果、或显式响应与已落盘内容冲突时抛错），全部应答后才 buildResumeArray 并只为缺失的调用生成 tool result；expired 或已 sealed 的批次不再恢复（interrupt-state.ts:64、:160、:243-310）。RunHandler.processAgentResult 在 run 结果之后按 tool call 执行前端工具，用 (threadId, toolCallId) 集合防止重连重放重复副作用，每个 run chain 一个 AbortController，follow-up 递归上限 MAX_FOLLOW_UP_DEPTH=100（run-handler.ts:994、:162）；tool 参数统一经 parseToolArguments/ensureObjectArgs 归一成 JSON object，非法参数转结构化错误（:2038）。（证据：`reference_project/CopilotKit/packages/core/src/interrupt-state.ts:64; reference_project/CopilotKit/packages/core/src/interrupt-state.ts:160; reference_project/CopilotKit/packages/core/src/core/run-handler.ts:994; reference_project/CopilotKit/packages/core/src/core/run-handler.ts:162; reference_project/CopilotKit/packages/core/src/core/run-handler.ts:2038`，证据等级：source）
- **SQLite-backed run durability and recovery**：SqliteAgentRunner 为每个 thread 的每个 run 落一行 agent_runs（thread_id/run_id/parent_run_id/events/input/version），事件按 run compact 后以 JSON 存储；run_state 记录活跃 run，thread_owners 记录归属，schema_version 管迁移（sqlite-runner.ts:128、:142、:152、:167）。getHistoricRuns 用递归 CTE 从 root run 沿 parent_run_id 重建 run 链并按 created_at 排序（:215）；活跃 run 只存在实例内的 activeConnections Map（:76），因此同进程不同 runner 即使持有同一 thread id 也不会互相桥接或停止；旧库升级保留 LEGACY_THREAD_OWNER 语义（:42）。（证据：`reference_project/CopilotKit/packages/sqlite-runner/src/sqlite-runner.ts:128; reference_project/CopilotKit/packages/sqlite-runner/src/sqlite-runner.ts:142; reference_project/CopilotKit/packages/sqlite-runner/src/sqlite-runner.ts:152; reference_project/CopilotKit/packages/sqlite-runner/src/sqlite-runner.ts:189; reference_project/CopilotKit/packages/sqlite-runner/src/sqlite-runner.ts:215; reference_project/CopilotKit/packages/sqlite-runner/src/sqlite-runner.ts:76`，证据等级：source）

**关联 Kiana 模块**：`kiana-rpc-print`、`kiana-session-core`、`kiana-session`、`kiana-permissions`

**Kiana 当前状态**：已检索 crates/kiana-rpc-print/src/{event_feed,daemon,rpc_mode,rpc_types}.rs、crates/kiana-session/src/execution.rs、crates/kiana-session-core/src/{recovery,session_manager,session_writer_lease}.rs、crates/kiana-permissions/src/{policy,approval}.rs。Kiana 已有部分重叠能力但分层不同：EventFeed 提供 durable replay log、按 seq 的 since 补放、慢订阅隔离与 SSE/WS/REST daemon（event_feed.rs:270/324/395；daemon.rs:51），但它是进程级全局事件流，不是按 thread/run 组织的存储，也没有 connect 时“历史回放 + 活跃 run 桥接 + messageId 去重”。execution.rs 已有 per-session 单 execution claim、acquire/recover 与崩溃尝试计数（execution.rs:356/377），recovery.rs 对中断 turn 分类并合成 failed tool result（recovery.rs:356/443）。权限 Ask 由 policy.rs:1085 返回 prompt，RPC 用 extension_ui_request/response 按 id resolve 内存 oneshot（rpc_types.rs:807/1036；rpc_mode.rs:571/1163）。未找到：按调用者身份隔离 thread/session 的访问控制（daemon 仅单个可选 bearer token，daemon.rs:66/186，检索 owner/identity 无实现）；断线后可重放、与消息历史对账的持久化 HITL interrupt 状态机（pending 仅在内存 HashMap+oneshot，断线即丢）。（证据：`crates/kiana-rpc-print/src/event_feed.rs:270; crates/kiana-rpc-print/src/event_feed.rs:324; crates/kiana-rpc-print/src/daemon.rs:66; crates/kiana-rpc-print/src/daemon.rs:186; crates/kiana-session/src/execution.rs:356; crates/kiana-session/src/execution.rs:377; crates/kiana-session-core/src/recovery.rs:356; crates/kiana-permissions/src/policy.rs:1085; crates/kiana-rpc-print/src/rpc_types.rs:807; crates/kiana-rpc-print/src/rpc_mode.rs:571`）

**与 Kiana 问题的契合**：部分吻合（medium）：Kiana 的 daemon/RPC 已有事件重放、per-session 单执行者与崩溃恢复，所以 CopilotKit 的 Runner 不是从零补课。真正的增量有三点：(a) 以 thread/run 为单位的事件存储，以及重连时历史+活跃流合并并按 messageId 去重，可补 kiana-rpc-print 全局 EventFeed 在会话维度上的空白；(b) 可持久化、可对账的 HITL interrupt 协议，可补 Kiana pending oneshot 断线即丢的缺陷；(c) 多调用者身份级 thread 访问控制，只在 daemon 跨主机/多用户暴露时才有价值。Generative UI、Intelligence、Channels 与 Kiana 无关。

**值得研究**：
- 审计 kiana-rpc-print::event_feed 的全局 seq 补放是否需要 thread/run 维度：对照 CopilotKit 的 connect 在回放历史后桥接活跃 ReplaySubject 并按 messageId 去重（in-memory.ts:1114；测试 in-memory-runner.test.ts:274/541），验证 Kiana daemon 在会话切换、客户端断线重连、subagent 事件混流时是否会重复或丢失事件。
- 把 HITL 审批设计成可恢复协议：对照 interrupt-state.ts:64 的 response/tool-result 对账、重复 tool_call/tool_result 检测、sealed/expired 语义，检查 Kiana rpc_mode 的内存 pending oneshot（rpc_mode.rs:571）在客户端断线、重复响应、已有 tool result 三种情况下如何失败，再决定是否需要落盘 interrupt 状态。
- 对照 per-run finalize intent 与并发 stop 的竞争处理（activeFinalize 与 store.stopRequested 分离，in-memory.ts:856-960）与 Kiana execution.rs:356/377 的 claim/resume/terminalize，用并发 stop 与新一轮 run 的时序测试验证 Kiana 是否保证终态唯一、且不会把被取代的 run 记成新 run 的历史。

**不适合迁移**：
- React/Angular/Vue 的生成式 UI、A2UI renderer、Channels(Slack/Teams) 等前端产品层：Kiana 是 TUI/RPC，不存在组件渲染、共享 UI state 与浏览器工具执行这些消费端。
- AG-UI 协议本身：事件类型与 compact/finalize 来自外部 npm 依赖 @ag-ui/client@1.0.2 / @ag-ui/core@1.0.2（packages/runtime/package.json:85-86），本快照不含其源码；在 Kiana 引入会与现有 RPC/JSONL wire 契约形成第二套协议，违背行为保真目标。
- CopilotKit Intelligence 的多租户 thread/memory 平台语义（identifyUser、thread_owners 的 SaaS 形态、memory 代理路由）：本地单用户 coding agent 没有对应需求，照搬只会增加无意义的身份层与状态。

**版本 / 证据 / 许可证风险**：
- 快照为浅克隆：git rev-parse --is-shallow-repository 返回 true；commit c7815d9ac96f48fb3a64ad8c18e176a870c81763 与 manifest 一致，快照日期 2026-11-07，但更早的归属/迁移设计无法从历史追溯。
- 协议语义有证据缺口：AG-UI 的 Interrupt/RUN_ERROR/compactEvents 实现在外部依赖 @ag-ui/client@1.0.2，本仓库无 node_modules，只能看到调用点，无法核对事件定义与边界行为，相关结论属于调用点证据而非完整源码证据。
- README 与代码范围不一致：README 主推 Intelligence、Continual Learning、Channels、OpenBot，这些要么是 SaaS/远程服务，要么在独立仓库；本快照能验证的是 OSS runtime/core/sqlite-runner，不能把 README 宣称当作已实现的机制。
- 线程归属是安全边界且实现复杂（legacy owner、驱逐后 owner retention、共享 DB 的 claim 竞争、未知与无权同构）；若移植到 Kiana daemon，必须保留“未知=无权”的语义，否则可能引入 IDOR 或跨会话读取。
- 与 Kiana 现有模块重复的风险：event_feed 已有 durable replay，execution.rs 已有单执行者与崩溃恢复，直接引入 ThreadStore/Runner 会形成重复 Runtime/WorkStore，需先证明现有模型的具体缺口。
- 测试证据：runner 侧有 in-memory-runner.test.ts:274/541/1584/1601、in-memory-early-stop.test.ts、in-memory-ownership.test.ts:57；SQLite 侧有 sqlite-early-stop.test.ts:31（首个事件前 stop 仍落 terminal）、sqlite-ownership.test.ts:152（跨身份隔离）、:480（共享 DB claim 竞争）、:658（runtime+identifyUser）。测试只覆盖内存/SQLite 路径，Intelligence 路径依赖远端服务，无法本地验证。
- 许可证为 MIT（LICENSE:1）；packages/*/package.json 中声明 license 的 31 个均为 MIT，另有 8 个（demo/config/native runtime 包装）未声明 license 字段，无 copyleft 限制；但若复制代码仍需保留版权与许可声明。

#### ag-ui

- **路径**：`reference_project/ag-ui`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/ag-ui-protocol/ag-ui.git
- **Commit**：`dbfbddb7b3b898dc120b90610c941173b982757f`（快照 2026-11-07）
- **许可证**：MIT
- **分类**：Agent 间通信与前端交互协议；**相关性**：medium

**是什么**：事件化的 Agent-用户交互协议：约 31 种流式事件 + RunAgentInput 契约

**入口与调用链**：
- `reference_project/ag-ui/sdks/typescript/packages/client/src/agent/agent.ts` · `AbstractAgent.runAgent`：客户端入口：构造 RunAgentInput，把 middleware 链（最内层 CompatibilityBoundary）、enforceEvents、transformChunks、verifyEvents、applyEvents 串成一次 run，返回 result 与 newMessages。
- `reference_project/ag-ui/sdks/typescript/packages/encoder/src/encoder.ts` · `EventEncoder.encodeSSE`：wire 出口：把事件序列化为 SSE `data: <JSON>\n\n`（或 protobuf 长度前缀帧）；JSON 经 omitOptionalNulls 去掉可选 null。
- `reference_project/ag-ui/sdks/typescript/packages/core/src/index.ts` · `@ag-ui/core 公开导出`：协议公开面：再导出生成的 EventType/事件类型、PROTOCOL_VERSION、compat 别名、metadata/token-usage/content 助手；zod 校验器隔离在 @ag-ui/core/schemas 子路径。

**核心机制**：
- **运行级事件流与终态 outcome（含 interrupt/resume）**：每次运行是以 RUN_STARTED 开始、RUN_FINISHED/RUN_ERROR 结束的事件流；文本、工具调用、推理各有 START→内容/参数→END 的 ID 生命周期，状态用 STATE_SNAPSHOT（全量）或 STATE_DELTA（RFC 6902 JSON Patch），消息用 MESSAGES_SNAPSHOT 整体替换，chunk 事件由客户端展开。RUN_FINISHED.outcome 区分 success（可带 pendingToolCallIds）/interrupt（带待回答 Interrupt 列表）/cancelled；中断由下一次运行的 resume: ResumeEntry[] 回答，客户端用 buildResumeArray 校验应答 id 覆盖且不越界。README 第 45 行只写 '~16' 种事件，生成的 EventType 实际为 31 种（generator.test.ts:100 断言 exactly 31）。（证据：`reference_project/ag-ui/sdks/typescript/packages/core/src/generated/types.ts:9`，证据等级：source）
- **客户端 reducer 持有会话与共享状态**：defaultApplyEvents 把 agent.messages 与 input.state 深拷贝为工作副本，按事件逐条折叠出新的 messages/state，经 AgentStateMutation 传给 subscribers（可返回替换或 stopPropagation）；发往订阅者的快照用 WeakMap 做结构复制，未变化的消息复用上一份引用，避免每个 token 深拷贝整条 thread；RUN_FINISHED 的 interrupt 列表被防御性复制进 agent.pendingInterrupts，成为跨 run 的状态所有者。（证据：`reference_project/ag-ui/sdks/typescript/packages/client/src/apply/default.ts:494`，证据等级：source）
- **入站守门：兼容边界 + 强制校验 + 顺序验证**：runAgent 的 pipeline 顺序固定为 CompatibilityBoundary（把 THINKING_* 等旧形状翻译成 1.0、把 OPTIONAL_NULLS 表内的整字段 null 转为缺键并 warn）→ enforceEvents（未知事件类型丢弃并 warn、未知属性按 schema 剥离、已知字段畸形致命、单事件条目预算默认 1,000,000）→ transformChunks → verifyEvents。verify 按实体种类维护 active/owners 集合，拒绝首事件非 RUN_STARTED、未开启 ID 的 content/args、重复 START、RUN_FINISHED 时仍有未闭合的消息/工具调用/步骤/subagent、终态后继续发事件，并要求 continuation 的 subagentRunId 与 opener 一致。（证据：`reference_project/ag-ui/sdks/typescript/packages/client/src/agent/agent.ts:399`，证据等级：source）
- **JSON Schema 单一来源 + 双客户端一致性 fixture**：spec/1.0/schema.json 是协议契约（98 个 definition）；spec/generator 从同一 schema 生成 TS/Python/.NET 类型与校验器、序列化 optional shape、protobuf 翻译与 proto-freeze 编号，测试用内存重生成与已提交文件逐字节 diff 作为 CI 门禁。spec/conformance/streams 的每个 fixture 声明 input/stream/expect，并被 TS 与 .NET 客户端各自的车道消费；harness 还要求每个 fixture 写明能使其失败的一行改动（kill），防止写出无效测试。（证据：`reference_project/ag-ui/spec/harness/generator.test.ts:43`，证据等级：test）

**关联 Kiana 模块**：`kiana-rpc-print`、`kiana-session`、`kiana-session-core`、`kiana-permissions`

**Kiana 当前状态**：Kiana 已有面向外部客户端的事件出口：kiana-rpc-print 把 kiana-session 的 AgentSessionEvent 投影为 JSON/RPC 行，RPC 用 extension_ui_request（id + method）经 oneshot pending map 与客户端做请求/响应，但完全在进程内、不持久化。会话消息与 usage 模型在 kiana-session-core（UsageTotals）与 kiana-ai；用户批准结果在 kiana-permissions（AllowOnce/AllowAlways/Reject）。未找到：RUN_STARTED/RUN_FINISHED 式运行级终态（Kiana 用 agent_start/agent_end/agent_settled）、STATE_SNAPSHOT/STATE_DELTA 的共享状态复制、resume 式跨运行中断续接、事件顺序验证器、协议版本协商与未知字段 strip-and-warn（在 crates/kiana-rpc-print 搜 protocolVersion/protocol_version 无命中；跨 crates 搜 STATE_SNAPSHOT/StateDelta/json_patch 只命中无关的 plan_state_snapshot）。（证据：`crates/kiana-rpc-print/src/json_event.rs:144；crates/kiana-rpc-print/src/rpc_types.rs:807；crates/kiana-session/src/agent_session/types.rs:154；crates/kiana-permissions/src/approval.rs:60；crates/kiana-session-core/src/usage_totals.rs:61`）

**与 Kiana 问题的契合**：部分对应：AG-UI 与 kiana-rpc-print 都解决“agent 向外部 UI/客户端流式报告消息与工具调用”，但 AG-UI 多出运行级终态、共享状态复制与跨 run 的中断续接；Kiana 的 UI 是进程内 TUI，RPC 客户端靠命令轮询 get_state/get_entries，且 wire 形状受 TS 参照实现的行为保真约束，因此只适合借鉴守门/终态/契约测试机制，不适合整体引入协议。

**值得研究**：
- 事件序列不变量检查器：以 verify/verify.ts 的 active/owners 双集合模型为参照，先在测试/诊断层验证 Kiana 的 AgentSessionEvent 流（message_start→message_update→message_end、tool_execution_start→update→end、agent_settled 前无未闭合实体），评估放在 kiana-session 发出侧还是 kiana-rpc-print 投影侧，且不改变 wire 字节。
- 运行终态建模：研究 RUN_FINISHED.outcome 的 success/interrupt/cancelled 与 pendingToolCallIds 派生规则（schema.json:890/908/924、apply/default.ts:1561），对照 Kiana 的 agent_end/agent_settled/aborted 与 pending 工具调用，判断能否在不破坏 TS 参照事件形状的前提下补充显式终态。
- 契约测试组织：研究 spec/generator 从单一 schema 生成多语言类型/校验器并用内存重生成 diff 做门禁（generator.test.ts:43），以及 conformance/streams fixture 的 input/stream/expect/kill 结构（conformance.test.ts:63），用于 Kiana 的 wire 契约快照与 print/json/RPC 多模式一致性测试。

**不适合迁移**：
- 共享状态复制（STATE_SNAPSHOT/STATE_DELTA + RFC 6902 JSON Patch）假定客户端持有一份可变 thread state；Kiana 的 TUI 在进程内、RPC 客户端通过 get_state/get_entries 查询，引入第二状态所有者会与单线程 LocalSet 及既有会话文件所有权冲突。
- 协议事件名、字段与版本协商语义（RUN_STARTED/RUN_FINISHED、protocolVersion）不能替换或改写 Kiana 的 AgentSessionEvent/RpcCommand wire 契约，否则违反与 TS 参照实现的逐字节行为保真。
- 官方 Rust 支持只有社区客户端 SDK（sdks/community/rust），其 README 自述 state/messages 尚未作为 Agent 属性、TODO 未完成；依赖 reqwest/tokio/async-trait（Send 模型），与 Kiana 的 !Send LocalSet 约束不兼容，不能直接复用。

**版本 / 证据 / 许可证风险**：
- 浅克隆：`git rev-parse --is-shallow-repository` 为 true，历史与版本演进不可追溯；manifest 的 commit 与 HEAD 一致，但基于 commit 的演进证据缺失。
- README 第 45 行称 '~16 standard event types'，而生成代码 EventType 有 31 种（types.ts:9-40，generator.test.ts:100 断言 exactly 31）；README 已滞后，不能单独支撑机制结论。
- 仓库同时存在 spec/1.0/schema.json 与 spec/draft/schema.json（$id 分别为 /spec/1.0/ 与 /spec/draft/），spec/README 第 5 行却称唯一产物是 draft/schema.json；本条目以 1.0 为准（生成代码的 Source 指向 1.0），跨版本引用必须标明版本。
- 协议一致性 fixture 的消费车道只有 TypeScript 与 .NET（conformance.test.ts 头注），Python 是否等价执行未见入口；‘跨 SDK 一致’这一结论证据不足（inference，需进一步核对 Python 测试）。
- client 的 verify/enforce/compat boundary 是 TypeScript 客户端实现，不是 schema 强制规范；服务端或其他 SDK 不得假定相同行为，引用时必须区分 source 与 spec。
- 许可证核对：LICENSE 首行为 'MIT License'，与 manifest 的 MIT 一致，未见许可证限制。

#### rust-sdk

- **路径**：`reference_project/rust-sdk`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/modelcontextprotocol/rust-sdk.git
- **Commit**：`5596a8a0bba2a1ec5519cc855cdadf23e4dcecdc`（快照 2026-11-05）
- **许可证**：Apache-2.0（部分历史贡献仍为 MIT，见 LICENSE 过渡说明）
- **分类**：Agent 间通信与前端交互协议；**相关性**：medium

**是什么**：MCP 官方 Rust SDK（rmcp 3.9.0），实现客户端/服务端、多传输、MRTR 与会话恢复。

**入口与调用链**：
- `reference_project/rust-sdk/crates/rmcp/src/service.rs` · `ServiceExt::serve`：通用入口：把实现 Service 的对象绑定到任意 Transport，返回持有 Peer、JoinHandle 与 CancellationToken 的 RunningService；serve 默认走 serve_with_ct（crates/rmcp/src/service.rs:329-358）。
- `reference_project/rust-sdk/crates/rmcp/src/service/client.rs` · `serve_client`：客户端入口：按 ClientLifecycleMode（Initialize/Discover/Auto）执行启动握手后进入 serve_inner；serve_client 是 initialize 模式的薄封装（crates/rmcp/src/service/client.rs:758-814）。
- `reference_project/rust-sdk/crates/rmcp/src/transport/child_process.rs` · `TokioChildProcess::new`：stdio 子进程传输入口：piped stdin/stdout、stderr 默认 inherit；Drop 兜底杀进程，close 走 graceful_shutdown 的三段式关闭（crates/rmcp/src/transport/child_process.rs:80-145）。

**核心机制**：
- **Peer/RunningService 的请求关联与前台生命周期**：Peer 持有 mpsc 发送端、RequestIdProvider/ProgressTokenProvider、peer_info 与订阅表；send_request_with_option 在入队前注入协议元数据与 progressToken，并返回带 oneshot 的 RequestHandle（reference_project/rust-sdk/crates/rmcp/src/service.rs:725-955）。RunningService 独占 JoinHandle + CancellationToken + DropGuard，close/cancel/close_with_timeout 给出显式关闭语义，主循环用 select! 同时消费 peer_rx、transport 与发送任务（reference_project/rust-sdk/crates/rmcp/src/service.rs:1064-1190, 1351-1470）。（证据：`reference_project/rust-sdk/crates/rmcp/src/service.rs:1064`，证据等级：source）
- **请求超时、进度重置与取消的行为契约**：RequestHandle::await_response 的默认路径只等待响应；PeerRequestOptions 另提供 timeout、reset_timeout_on_progress、max_total_timeout（reference_project/rust-sdk/crates/rmcp/src/service.rs:771-808, 554-681）。只有匹配的 progress 才重置空闲计时，总时限不会被进度重置；超时与显式 cancel 都发送 notifications/cancelled 并清理订阅与进度 watcher。测试固定了这些行为：reference_project/rust-sdk/crates/rmcp/tests/test_request_timeout_progress.rs:187 证明 max_total_timeout 优先于进度重置，reference_project/rust-sdk/crates/rmcp/tests/test_abandoned_request_cancel.rs:1-25 证明丢弃 future 也会向 server 发取消。（证据：`reference_project/rust-sdk/crates/rmcp/tests/test_request_timeout_progress.rs:187`，证据等级：test）
- **MRTR（SEP-2322）多轮输入与服务端状态封装**：高层 call_tool/get_prompt/read_resource 遇到 InputRequiredResult 时，把 inputRequests 交给本地 ClientHandler（elicitation/sampling/roots）完成，再把 inputResponses 与 requestState 原样回传重试；默认上限 DEFAULT_MRTR_MAX_ROUNDS=10，state-only 轮次有退避，且无 input 且无 state 时拒绝（reference_project/rust-sdk/crates/rmcp/src/service/client.rs:2186-2233, 2331-2400；reference_project/rust-sdk/crates/rmcp/src/model/mrtr.rs:53）。RequestStateCodec 用 HMAC-SHA256 + 关联数据 + TTL 封装 requestState，防伪造/重放，属于服务端 opt-in 能力（reference_project/rust-sdk/crates/rmcp/src/model/request_state.rs:86-108, 233-519）。reference_project/rust-sdk/crates/rmcp/tests/test_mrtr_behavior.rs:391 起覆盖自动完成、多轮、state-only 与手动 *_once 分支。（证据：`reference_project/rust-sdk/crates/rmcp/src/service/client.rs:2186`，证据等级：source）
- **Streamable HTTP 会话生命周期与可恢复事件流**：SessionManager 抽象 create_session/initialize_session/create_stream/accept_message/create_standalone_stream/resume/restore_session 与 event_store（reference_project/rust-sdk/crates/rmcp/src/transport/streamable_http_server/session.rs:90-174）；EventStore 持久化 SSE 事件并按 Last-Event-ID 重放（reference_project/rust-sdk/crates/rmcp/src/transport/streamable_http_server/session/store.rs:28-58）；SessionStore 只保存 initialize_params，使新实例可恢复并重放 initialize 握手（reference_project/rust-sdk/crates/rmcp/src/transport/streamable_http_server/session/store.rs:67-115, session/local.rs:159）。reference_project/rust-sdk/crates/rmcp/tests/test_streamable_http_event_store.rs:189 证明跨实例恢复后能重放共享事件。（证据：`reference_project/rust-sdk/crates/rmcp/src/transport/streamable_http_server/session.rs:90`，证据等级：source）

**关联 Kiana 模块**：`kiana-mcp`、`kiana-builtin-extensions`、`kiana-extensions`

**Kiana 当前状态**：Kiana 已有自研 MCP 客户端：kiana-mcp 实现 JSON-RPC 客户端状态机、pending 表、超时/取消/分页、stdio 与 streamable-http（Mcp-Session-Id 捕获、Last-Event-ID 续读）；kiana-builtin-extensions 的 mcp/runtime 维护连接状态机、重连与会话过期后的重跑；kiana-extensions 处理 registerMcpServer 配置注册。现有实现中未找到 server/discover 生命周期、MRTR/input_required/requestState、tasks/get 或服务端 SessionManager/EventStore。（证据：`crates/kiana-mcp/src/client.rs:1676, crates/kiana-mcp/src/client.rs:2395, crates/kiana-mcp/src/client.rs:2776, crates/kiana-mcp/src/transports.rs:396, crates/kiana-mcp/src/transports/stdio.rs:1215, crates/kiana-mcp/src/transports/streamable_http.rs:840, crates/kiana-mcp/src/transports/streamable_http.rs:1733, crates/kiana-mcp/src/protocol_types.rs:103, crates/kiana-builtin-extensions/src/mcp/runtime.rs:153；未找到项检索路径：crates/kiana-mcp/src/{client.rs,protocol_types.rs,jsonrpc.rs,transports/}, crates/kiana-builtin-extensions/src/mcp/`）

**与 Kiana 问题的契合**：模块层直接对应 kiana-mcp，但问题层不直接命中：Kiana 已按 TypeScript 参照实现 2025-11-25 的客户端核心（pending/超时/取消/stdio/streamable-http session 与事件续读），rust-sdk 的客户端能力与之大范围重叠；rust-sdk 主要多出 2026-07-28 的 Discover/MRTR/Task、response cache 与服务端会话恢复，这些不在 Kiana 当前行为保真范围内。因此它是协议升级时的对照实现与边界证据，而不是改造 kiana-mcp 的理由。

**值得研究**：
- MRTR 状态机：研究 call_tool_with_mrtr_max_rounds 的 10 轮上限、state-only 轮次退避、无 input 且无 state 的拒绝条件（reference_project/rust-sdk/crates/rmcp/src/service/client.rs:2186-2233, 2331-2400），对照 kiana-mcp 的 incoming 请求表与 handler 派发，标出未来协议升级时的接入点。
- requestState 完整性：研究 RequestStateCodec 的 HMAC-SHA256 + 关联数据 + TTL 设计（reference_project/rust-sdk/crates/rmcp/src/model/request_state.rs:86-108, 233-519），确认 Kiana 作为客户端只回传不校验的边界，以及若实现无状态 MRTR 服务端所需的防重放措施。
- 生命周期协商：研究 Discover/Auto 的 10 秒探测、modern rejection code 分类与回退错误保留（reference_project/rust-sdk/crates/rmcp/src/service/client.rs:707-724, 846-920, 1136），对比 Kiana 的 initialize-only 版本协商（crates/kiana-mcp/src/protocol_types.rs:103-115），明确升级 2026-07-28 时的兼容边界。

**不适合迁移**：
- 服务端会话/事件/任务持久化（SessionManager、EventStore、SessionStore、TaskManager）：Kiana 只作为 MCP 客户端，不托管服务端会话或长任务，移植会新增重复状态层且没有产品入口。
- 默认 Send + Sync + tokio::spawn 的服务循环：Cargo 的 local feature 确实提供 spawn_local 与 MaybeSend 变体（reference_project/rust-sdk/crates/rmcp/Cargo.toml:134, crates/rmcp/src/service.rs:20-47, 1324-1341），但 rmcp 的传输与示例生态默认多线程；Kiana 单线程 LocalSet 与 TS 行为保真目标更适合继续用 kiana-mcp 现有结构。
- 2026-07-28 专有语义（server/discover、MRTR、tasks、标准 HTTP 路由头、response caching）：Kiana 目标协议为 2025-11-25（crates/kiana-mcp/src/protocol_types.rs:103），直接引入会破坏与 TypeScript 参照实现的行为对齐。

**版本 / 证据 / 许可证风险**：
- 许可证处于过渡状态：reference_project/rust-sdk/LICENSE:1 说明项目正从 MIT 迁移到 Apache-2.0，未同意重许可的历史贡献仍为 MIT；若未来复制代码需逐文件确认出处，本次仅做只读索引不受影响。
- 浅克隆：reference_project/rust-sdk/.git/shallow 存在，本地无法追溯 5596a8a 之前的演进与归属，结论只对快照 commit 负责。
- 协议版本超前：reference_project/rust-sdk/README.md:16-22 宣称实现 2026-07-28 并兼容 2025-11-25，而 Kiana 当前上限为 2025-11-25；MRTR/Discover/Task 的结论不能直接作为 Kiana 当前行为依据。
- 证据边界：按定向要求未读 examples/ 与 conformance/，机制结论来自 crates/rmcp/src 与 crates/rmcp/tests；README 宣称的 transport-neutral subscriptions、long-running tasks、response caching 只在源码中确认存在对应模块（如 crates/rmcp/src/task_manager.rs、crates/rmcp/src/service/client/cache.rs），未逐条验证端到端行为。
- 依赖版本漂移：rmcp 3.9.0 支持 2026-07-28 协议，若参考其协议语义需同时核对 MCP 规范与 Kiana 的 TS 参照实现，不能仅凭本仓库实现认定协议行为。

<a id="repo-cat-7"></a>
### 工具环境与计算机控制

#### OpenHands

- **路径**：`reference_project/OpenHands`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/OpenHands/OpenHands.git
- **Commit**：`8756b3be2ea54e3cceed06097b7aa94cfa2b528e`（快照 2026-11-06）
- **许可证**：MIT
- **分类**：工具环境与计算机控制；**相关性**：low

**是什么**：OpenHands 的 Agent Canvas：React/Electron 控制中心，调度并监控外部 agent 后端，本身不含 agent 运行时。

**入口与调用链**：
- `reference_project/OpenHands/src/contexts/conversation-websocket-context.tsx` · `ConversationWebSocketProvider`：会话实时链路入口（:263）：拼 /sockets/session/{id}，按 sync/durable/transient/progress 分帧路由；状态拥有者是 useEventStore（events/uiEvents/eventIds），重连、history-ready、乐观消息与错误状态都在此接线。
- `reference_project/OpenHands/src/api/backend-registry/active-store.ts` · `getActiveBackend / getEffectiveLocalBackend`：模块级多后端注册表（:136/:148）：维护 active selection、删除回退与健康回退；所有 service 通过它选 host/apiKey，local 协议调用只能命中 active local backend。
- `reference_project/OpenHands/src/api/event-service/event-service.api.ts` · `EventService.searchEvents`：REST 历史分页入口（:75）：本地走 RemoteEventsList.search，cloud 走 /api/v1/conversation/{id}/events/search；不支持的 timestamp 分页参数会被降级为空页，与 WS 实时流共同构成双源历史。

**核心机制**：
- **session_socket_envelope: durable / transient / progress 分帧**：会话 URL 即协议版本，没有握手。sync 在任何重放前给出 from_seq/through_seq；durable 帧携带持久化事件的 seq 与完整 event；transient 帧已发布但不落盘，因此没有 seq；item_started/delta/item_aborted 是进度帧，只作用于 streaming slot（delta 按 item+attempt 的 order 单调，先批处理后落 store），item_started.item_id 就是将来 durable event 的 id，所以 durable 到达时槽位自动退役；error 帧只报告本条入站消息被拒而不关闭 socket。未知帧类型必须忽略，envelope 允许向后兼容地增长。（证据：`reference_project/OpenHands/src/types/agent-server/session-frames.ts:3-11; reference_project/OpenHands/src/types/agent-server/session-frames.ts:15-19; reference_project/OpenHands/src/types/agent-server/session-frames.ts:22-26; reference_project/OpenHands/src/types/agent-server/session-frames.ts:29-32; reference_project/OpenHands/src/types/agent-server/session-frames.ts:34-43; reference_project/OpenHands/src/types/agent-server/session-frames.ts:46-63; reference_project/OpenHands/src/contexts/conversation-websocket-context.tsx:199-260`，证据等级：source）
- **gap-aware resume cursor 与 REST/WS history barrier**：续传游标不是‘见过的最大 seq’，而是‘下面没有缺口的最大 seq’：observe 只推进连续段，乱序 seq 进 ahead 集合；缺口超过 MAX_AHEAD=1024 时跳过不可读的洞，避免每次重连都卡死。重连用 after_seq 续传；首次连接在 REST 预载后以预载页的 afterSeq 为起点，重叠由 event store 按 id 去重。sync.through_seq 是客户端判定 history-ready 的边界：连续 durable seq 覆盖到 through_seq 才 ready；重放期间的最新 execution status 在到达边界时一次性应用，连接建立时的 transient 快照不能覆盖重放结果。后台 history refetch 不拆掉已建立的 socket。（证据：`reference_project/OpenHands/src/utils/session-seq-cursor.ts:1-24; reference_project/OpenHands/src/utils/session-seq-cursor.ts:26-63; reference_project/OpenHands/src/contexts/conversation-websocket-context.tsx:746-800; reference_project/OpenHands/src/contexts/conversation-websocket-context.tsx:176-197; reference_project/OpenHands/src/contexts/conversation-websocket-context.tsx:1270-1285; reference_project/OpenHands/src/hooks/use-websocket.ts:26-28; reference_project/OpenHands/src/hooks/use-websocket.ts:126-149`，证据等级：source）
- **replay-safe side effects、claim ledger 与乐观消息 echo**：重放事件先 addEvent（store 按 id 去重），再用 isReplay 和 eventIds 判重跳过非幂等副作用（terminal 追加、错误 banner、cache invalidation）；测试证明 replay 的 bash action/observation 不会重复追加终端输出、已 dismiss 的错误不会被重新拉起。乐观用户消息按 conversation 排队，echo 以 content.trim()+时间边界匹配，confirmedEventIds 防止同一 echo 确认两条完全相同的消息；150s watchdog 把仍 sending 的条目翻为 error；provisional task id 在 sandbox 就绪后重映射并重新计时。非幂等 client tool 先用 localStorage 的 (conversation, tool_call_id) claim ledger 占位再执行；request_secret 只把 saved/not_saved/error 结果回传 agent，从不回传 secret 值。（证据：`reference_project/OpenHands/__tests__/contexts/conversation-websocket-context.test.tsx:636; reference_project/OpenHands/__tests__/contexts/conversation-websocket-context.test.tsx:752-790; reference_project/OpenHands/__tests__/stores/optimistic-user-message-store.test.ts:336; reference_project/OpenHands/__tests__/stores/optimistic-user-message-store.test.ts:406; reference_project/OpenHands/src/contexts/conversation-websocket-context.tsx:774-800; reference_project/OpenHands/src/utils/claim-client-tool-call.ts:1-12; reference_project/OpenHands/src/stores/optimistic-user-message-store.ts:23; reference_project/OpenHands/src/stores/optimistic-user-message-store.ts:219-249; reference_project/OpenHands/src/services/secret-request.ts:42-120`，证据等级：test）
- **multi-backend registry 与 per-backend health budget**：Backend 为 {id,name,host,apiKey,kind:local|cloud,authMode,connectionRevision}；active selection 先看 URL pin，再看 sessionStorage（tab 级，reload 不继承别的 tab），最后 localStorage。选中的 backend 被删除时回退到健康 local（否则任意 local，再否则 backends[0]），并清掉 orgId。local-protocol 调用只能命中 active local backend，cloud 选择不得借用别的 local 后端。健康探测 local 30s、cloud 5min；连续失败达到 MAX_CONSECUTIVE_FAILURES=5 后在 localStorage 记 disabled=true 并停止轮询；transient failure 在 query 内部最多重试 2 次（间隔 300ms），一次逻辑探测只记录一次结果；definitive failure（401/缺 key/版本不支持）不重试。（证据：`reference_project/OpenHands/src/api/backend-registry/active-store.ts:54-92; reference_project/OpenHands/src/api/backend-registry/active-store.ts:136-158; reference_project/OpenHands/src/api/backend-registry/storage.ts:104-236; reference_project/OpenHands/src/api/backend-registry/health-storage.ts:8-23; reference_project/OpenHands/src/api/backend-registry/health-store.ts:46-84; reference_project/OpenHands/src/hooks/query/use-backends-health.ts:1-160`，证据等级：source）

**关联 Kiana 模块**：`kiana-rpc-print`、`kiana-session-core`、`kiana-agent-core`、`kiana-env-client`

**Kiana 当前状态**：Kiana 已有一组与 OpenHands 会话协议同构、但更深入持久化的机制：kiana-rpc-print 的 EventFeed 区分 Durable/Volatile（durable 进有界 replay log，volatile 不重放），subscribe(since) 只补 seq>since，latest_page 的 since 直接交给 WS，SeqCursor 用最高连续 seq + ahead-set，MAX_AHEAD=1024，因此‘断线续传 + 连续序号’不是空白。kiana-session-core 的会话文件是 append-only 树，recovery.rs 先只读分类再修复，session_writer_lease 用 sidecar flock 做跨进程单写者。kiana-agent-core 暴露 ReplayPolicy(never/safe)，但源码注释明确 agent loop 不读取、只供扩展投影；没有发现 OpenHands 式的客户端 claim ledger 或乐观 pending 队列。kiana-env-client 是单 daemon 连接（hello protocol、5s ping、30s 静默判 lost、60s 启动超时），没有多后端注册表或健康失败预算。检索 crates/kiana-config/src、crates/kiana-env-client/src 也未发现 backend registry 或 ACP 客户端。（证据：`crates/kiana-rpc-print/src/event_feed.rs:16-24; crates/kiana-rpc-print/src/event_feed.rs:45-48; crates/kiana-rpc-print/src/event_feed.rs:543-590; crates/kiana-rpc-print/src/daemon.rs:1-8; crates/kiana-session-core/src/session_manager.rs:5-12; crates/kiana-session-core/src/recovery.rs:1-24; crates/kiana-session-core/src/session_writer_lease.rs:1-12; crates/kiana-agent-core/src/types.rs:413-434; crates/kiana-env-client/src/connection.rs:1-5; crates/kiana-env-client/src/connection.rs:106-118; crates/kiana-env-client/src/connection.rs:254`）

**与 Kiana 问题的契合**：弱对应，不能直接服务当前 P0。此快照是 GUI 控制中心，agent loop、工具执行、沙箱、上下文组装、权限都在外部 software-agent-sdk（README.md:166-175、AGENTS.md:26-35），因此对 Kiana 当前 session 原子写/跨进程 lease/恢复顺序（docs/implementation/kiana-v1/ARCHITECTURE-ADR.md:33,72 的 ADR-002/003）没有源码级证据。协议层面 Kiana 的 EventFeed 已覆盖 durable replay、since 续传与 SeqCursor；OpenHands 的增量主要是三点：(a) 临时流式槽与 durable item id 的退役约定，(b) REST/WS 双源历史的 through_seq readiness 与快照顺序，(c) 客户端 claim-before-effect 与乐观消息 echo。这三点可作为协议细化/评审输入，但不构成新架构。

**值得研究**：
- 临时流式槽的身份约定：item_started.item_id 必须等于将来 durable event 的 id（session-frames.ts:34-43），delta 只带 order、不落盘，断线时清空槽（conversation-websocket-context.tsx:1290-1310）。可研究的问题是：Kiana 的 EventFeed 是否需要在 Volatile 之外提供‘可被某个 durable id 退役的临时槽’，以保证 daemon 客户端重连后流式文本不会变成重复消息；代价是否只是多一个 item_id/attempt/order 三元组。
- 双源历史 readiness：REST 预载提供第一条事件与 afterSeq，WS 以 after_seq 续传；只有连续 durable seq 覆盖到 sync.through_seq 才把 history 标为 ready，且 replay 期间不应用 transient 状态快照（conversation-websocket-context.tsx:746-800；测试 behavior.test.tsx:699）。可研究的问题是：Kiana daemon 的 latest_page→subscribe 是否也应在协议里显式暴露 replay 边界/快照序号，避免客户端用旧状态覆盖新状态；这是协议兼容性改动，需要 ADR。
- 重放副作用的 claim 顺序：claimClientToolCall 在做事之前写 localStorage 账本（claim-client-tool-call.ts:1-12），只对不幂等 client tool 使用；secret 结果只回传成败、不回传值（secret-request.ts:42-120）。可研究的问题是：Kiana 对 daemon 客户端重连后的 prompt/工具结果是否已有等价幂等键；ReplayPolicy 目前只是标注（kiana-agent-core/src/types.rs:413-434），是否需要把 claim-before-effect 落到 kiana-durable 的事务账本。

**不适合迁移**：
- React/Zustand/localStorage 的 UI 状态机（per-tab sessionStorage、组件生命周期、localStorage claim ledger）不能移植到 Rust/LocalSet；Kiana 的对应物是会话文件与 durable JSONL，而不是浏览器存储。
- 多后端注册表/健康探测属于 GUI 控制中心需求；Kiana 是单一本地/远端 env（kiana-env-client 一个 Connection），引入多 backend registry 会多一套 host/key/健康状态，与现有 env 抽象重复。
- ACP/Agent Server 的实际 agent 行为不在本仓库：agent loop、tool execution、sandbox、context composition、memory 都由外部 software-agent-sdk/typescript-client 提供；不能把 Canvas 的 API 调用当作这些机制的实现证据。

**版本 / 证据 / 许可证风险**：
- 快照身份与 manifest 分类不一致：这是 Agent Canvas 1.36.0（package.json:3；README.md:5-10），不是 Python OpenHands agent；manifest 的 category=工具环境与计算机控制 容易让人误以为可研究 agent 运行时。实际 agent 行为在 OpenHands/software-agent-sdk（README.md:166-175；AGENTS.md:26-35），本仓库没有 agent loop/工具/沙箱/上下文/记忆实现。
- 服务端协议不在快照内：会话帧类型是 software-agent-sdk session_protocol.py 的本地镜像（session-frames.ts:3-9，注明 software-agent-sdk #4807/#4822），服务端持久化、重放与崩溃语义无法在本仓库验证；本条目对协议的结论仅限客户端期望与测试。
- README 宣称与代码的差距：README.md:10,45 宣称支持任何 ACP-compatible agent，但本仓库的 ACP 代码只有通过 agent-server bash 探测登录状态与调用外部 ACPClient.discoverModels（src/api/acp-service/acp-service.api.ts:104-136）；ACP 会话协议实现不在快照内。
- Automations 只有客户端 API：本仓库构造 cron/event trigger 请求（src/api/automation-service/automation-service.api.ts:305-317），真正的调度、run history、webhook 生命周期在 OpenHands/automation 仓库（README.md:175）；不能据此评价其 cron 算法。
- 测试覆盖是客户端侧：__tests__ 有 820 个文件，seq cursor、replay 副作用、乐观消息、backend health 均有针对性测试（session-seq-cursor.test.ts:18、conversation-websocket-context.test.tsx:636、optimistic-user-message-store.test.ts:336、health-store.test.ts:50），但 WebSocket/EventService 常被 mock；没有服务端重放/崩溃窗口测试，不能把客户端测试当作端到端恢复证明。
- 许可证 MIT 与 LICENSE:1、package.json license 一致；仓库为完整克隆，HEAD 与 manifest commit 一致（8756b3b），未发现浅克隆或许可证限制。
- reference_paper/The OpenHands Software Agent SDK 论文描述的是 Agent Server/SDK 运行时，可补足本快照缺失的机制证据；但它是另一份资料，本条目没有把论文结论算作该仓库的源码证据。

#### agent-zero

- **路径**：`reference_project/agent-zero`
- **类型**：开源仓库（其他/多语言）
- **仓库**：https://github.com/agent0ai/agent-zero.git
- **Commit**：`ba9b67df0f54ac78106ae85c552ef5d2458f7c9a`（快照 2026-11-01）
- **许可证**：MIT
- **分类**：工具环境与计算机控制；**相关性**：low

**是什么**：Python 通用计算机代理框架：多 AgentContext 各跑 monologue 循环，配插件/扩展、层级历史压缩与后台工具作业。

**入口与调用链**：
- `reference_project/agent-zero/api/api_message.py` · `ApiMessage.process`：外部 HTTP/API 消息入口：复用或创建 AgentContext，记录 user log 后调用 context.communicate(UserMessage) 获得 DeferredTask，并 await task.result()。
- `reference_project/agent-zero/agent.py` · `Agent.monologue`：每个 Agent 的核心消息循环：prepare_prompt → call_chat_model_turn → hist_add_ai_response → process_llm_result_tools；只有 response 工具 break_loop 才返回任务结果。
- `reference_project/agent-zero/tools/parallel.py` · `ParallelTool.execute`：模型侧后台作业入口：按 tool_calls 启动最多 8 个 job，支持 await/cancel/collect；job 在 DeferredTask 后台事件循环执行，collect 可把 parent_history 提升回父历史。

**核心机制**：
- **monologue 循环与 response 工具终止协议**：Agent.monologue 每轮重新 prepare_prompt（system + protocol + history + extras），流式回调中提取 JSON 工具请求；process_llm_result_tools 执行原生 function_calls 或文本工具请求，只有 response 工具返回 break_loop=True 时 monologue 才返回，否则循环继续。无效工具或缺失工具请求写入 warning 历史；用户介入通过 InterventionException 中断当前迭代后继续。测试 tests/test_response_tool_validation.py:19 覆盖 text/message 两参数。（证据：`reference_project/agent-zero/agent.py:396; reference_project/agent-zero/agent.py:538; reference_project/agent-zero/agent.py:1121; reference_project/agent-zero/agent.py:1239; reference_project/agent-zero/agent.py:1514; reference_project/agent-zero/tools/response.py:11; reference_project/agent-zero/tests/test_response_tool_validation.py:19`，证据等级：source）
- **Topic/Bulk 层级历史压缩 + 后台调度**：History 把消息分为 current Topic、历史 Topic、Bulk 三层，超限时按各层预算占比（current 0.5、topics 0.3、bulks 0.2，目标为上限的 0.8）挑出超出预算最多的层：大消息按比例截断或替换摘要；Topic 压缩 attention 窗口时保留首条与末尾两条，按比例（current 保留 65%、history 保留 0%）把中间消息交给 utility model 摘要；3 个（不足则 1 个）Topic 合成 Bulk 并摘要，Bulk 再按每 3 组合并摘要，直到 token 降到目标以下。message_loop_end 在后台 EventLoopThread 启动 compress，下一轮 prepare_prompt 前只在超限时等待，最多 64 轮且 token 不下降即停止并记录 stalled。（证据：`reference_project/agent-zero/helpers/history.py:17; reference_project/agent-zero/helpers/history.py:233; reference_project/agent-zero/helpers/history.py:281; reference_project/agent-zero/helpers/history.py:543; reference_project/agent-zero/helpers/history.py:594; reference_project/agent-zero/helpers/history.py:618; reference_project/agent-zero/extensions/python/message_loop_end/_10_organize_history.py:16; reference_project/agent-zero/extensions/python/message_loop_prompts_before/_90_organize_history_wait.py:19; reference_project/agent-zero/tests/test_history_compression_wait.py:90`，证据等级：source）
- **编号持久 shell 会话的代码执行环境**：code_execution_tool 用整数 session 编号把 ShellWrap(id, session, running) 保存在 agent data `_cet_state`；runtime=terminal/python/nodejs 懒创建本地 PTY 或 SSH 会话并在同一 shell 串行发送命令、轮询输出，runtime=output/reset 读取或重建会话；PTY 被 strict-mode 命令关闭时懒重建并重试一次。python/nodejs 仍是 ipython -c / node_eval.js 一次性命令，持久的是 shell 的 cwd/环境而非语言 REPL 状态。（证据：`reference_project/agent-zero/plugins/_code_execution/tools/code_execution_tool.py:53; reference_project/agent-zero/plugins/_code_execution/tools/code_execution_tool.py:71; reference_project/agent-zero/plugins/_code_execution/tools/code_execution_tool.py:134; reference_project/agent-zero/plugins/_code_execution/tools/code_execution_tool.py:181; reference_project/agent-zero/plugins/_code_execution/helpers/shell_local.py:28; reference_project/agent-zero/plugins/_code_execution/helpers/tty_session.py:25; reference_project/agent-zero/tests/test_code_execution_pager.py:68`，证据等级：source）
- **后台并行工具作业（parallel jobs）**：parallel 工具把 tool_calls 规范化为最多 8 个 NormalizedToolCall，禁止 response/input/goal 等工具及嵌套 parallel；每个 job 创建一个新的 DeferredTask，任务提交到共享的 THREAD_BACKGROUND 后台事件循环，状态 pending/running/success/error/cancelled/timeout，默认 await 超时 300s、0.5s 轮询；运行中/已完成 job 通过 extras 注入下一轮 prompt，collect 时把子 job 的 parent_history 提升回父历史并清理 job。（证据：`reference_project/agent-zero/helpers/parallel_tools.py:33; reference_project/agent-zero/helpers/parallel_tools.py:34; reference_project/agent-zero/helpers/parallel_tools.py:219; reference_project/agent-zero/helpers/parallel_tools.py:247; reference_project/agent-zero/helpers/parallel_tools.py:348; reference_project/agent-zero/helpers/parallel_tools.py:367; reference_project/agent-zero/tools/parallel.py:23; reference_project/agent-zero/tests/test_parallel_tool.py:198; reference_project/agent-zero/extensions/python/message_loop_prompts_after/_72_include_parallel_jobs.py:11`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-tools`、`kiana-compaction`、`kiana-session`

**Kiana 当前状态**：Kiana 四项机制均有等价或更强实现，未发现必须借鉴的缺口。agent-core 用结构化 tool_calls/stop_reason 和 join_all_ordered 单任务并行批次（crates/kiana-agent-core/src/agent_loop.rs:2020,2780），没有 response 工具终止协议；compaction 有阈值/溢出触发、切点、prune、结构化摘要与 gate（crates/kiana-compaction/src/compaction.rs:1037,2360; crates/kiana-compaction/src/pruning.rs:466; crates/kiana-session/src/agent_session/compaction.rs:283），但没有 Topic/Bulk 层级压缩和后台预压缩；session 已有后台任务管理器（journal/sweep/cancel/terminal notification）和 bash background 包装（crates/kiana-session/src/background/mod.rs:427; crates/kiana-session/src/background/tool.rs:33; crates/kiana-session/src/agent_session/recovery_api.rs:151），但没有面向任意工具的 parallel job 工具；kiana-env 已有 daemon PTY（crates/kiana-env/src/pty.rs:1），但模型侧 bash 工具的基础 schema 只有 command/timeout（crates/kiana-tools/src/bash.rs:438；background 由 session 层追加，crates/kiana-session/src/background/tool.rs:59），没有 session/REPL 参数，也没有编号持久 shell session。检索路径：crates/kiana-agent-core/src、crates/kiana-tools/src、crates/kiana-compaction/src、crates/kiana-session/src、crates/kiana-env/src；现有实现中未找到“response 工具终止”“Topic/Bulk 层级压缩”“模型侧编号持久 session”的对应实现。Kiana 另有 checkpoint（crates/kiana-session/src/checkpoint/mod.rs:1）与 subagent/WorkStore（crates/kiana-session/src/subagent/mod.rs:1），进一步压缩了 agent-zero 可迁移空间。（证据：`crates/kiana-agent-core/src/agent_loop.rs:2020; crates/kiana-agent-core/src/agent_loop.rs:2780; crates/kiana-compaction/src/compaction.rs:1037; crates/kiana-compaction/src/compaction.rs:2360; crates/kiana-compaction/src/pruning.rs:466; crates/kiana-session/src/agent_session/compaction.rs:283; crates/kiana-session/src/background/mod.rs:427; crates/kiana-session/src/background/tool.rs:33; crates/kiana-session/src/agent_session/recovery_api.rs:151; crates/kiana-env/src/pty.rs:1; crates/kiana-tools/src/bash.rs:438; crates/kiana-session/src/checkpoint/mod.rs:1; crates/kiana-session/src/subagent/mod.rs:1`）

**与 Kiana 问题的契合**：无直接对应：Agent Zero 是 Python 通用计算机代理，不是 coding agent；其四项机制在 Kiana 中已有更贴合 TS 行为保真的实现（structured tool loop、compaction/pruning、background journal、env PTY），另有 checkpoint 和 subagent/WorkStore。唯一有差异的是 Topic/Bulk 层级压缩与模型侧通用 parallel jobs，但缺少收益证据且会改变 Kiana 的会话形状/工具语义。

**值得研究**：
- 层级历史压缩是否值得替代单级 compaction：对照 reference_project/agent-zero/helpers/history.py:543-626 的 Topic/Bulk 比例策略与 crates/kiana-compaction/src/compaction.rs:2360 的切点+结构化摘要，用真实长会话做 token 节省、摘要质量和额外 LLM 调用次数的离线对比；在没有基准前不应引入。
- 后台预压缩的调度收益：Agent Zero 在 message_loop_end 后台启动、prepare 前按需等待（reference_project/agent-zero/extensions/python/message_loop_end/_10_organize_history.py:16; reference_project/agent-zero/extensions/python/message_loop_prompts_before/_90_organize_history_wait.py:19），Kiana 的 run_auto_compaction 在 turn 路径内同步 await（check_compaction 入口 crates/kiana-session/src/agent_session/compaction.rs:283；其阈值分支 :460-463 同步 await run_auto_compaction；prepare_run 于 crates/kiana-session/src/agent_session/run.rs:290 同步 await check_compaction）；需评估 LocalSet/!Send 下把压缩移出关键路径的可行性、状态一致性与取消语义。
- 模型侧持久 shell session 与通用后台 tool job：Kiana 已有 kiana-env PTY 原语和 kiana-session background manager，但 bash 基础 schema 无 session（crates/kiana-tools/src/bash.rs:438；background 由 crates/kiana-session/src/background/tool.rs:59 追加）、模型面 background 只包装 bash（crates/kiana-session/src/background/tool.rs:33）；研究 Agent Zero 的编号 session/任意工具 parallel job（reference_project/agent-zero/plugins/_code_execution/tools/code_execution_tool.py:71; reference_project/agent-zero/helpers/parallel_tools.py:219）是否补足真实工作流，而不是重复现有 BackgroundTaskManager。

**不适合迁移**：
- Python 多线程执行模型：每个 AgentContext 一个 DeferredTask，运行在按 thread_name 单例的共享 EventLoopThread，parallel job 与历史压缩也在后台线程的事件循环执行（reference_project/agent-zero/helpers/defer.py:16-52; reference_project/agent-zero/helpers/parallel_tools.py:247）；Kiana 是单线程 LocalSet 且大量状态 !Send，照搬线程模型会破坏运行时不变量。
- 文本 JSON 工具请求 + response 工具 break_loop 的完成协议：Kiana/TS 使用结构化 tool_calls 与 stop_reason，事件顺序、错误文案和 provider 协议都按 TS 锁定；照搬 monologue 的文本解析与 warning 修复路径会破坏行为保真。
- Topic/Bulk 层级历史与 chat.json 全量重写：Kiana 的 compaction entry、JSONL 追加、branch/turn 切点与 writer lease 是落盘契约（crates/kiana-session-core/src/session_manager.rs:5306,5415），改写成层级摘要或整文件替换会破坏兼容性与崩溃恢复语义。

**版本 / 证据 / 许可证风险**：
- reference_project/agent-zero/docs/developer/architecture.md:1-16 明确把架构说明外包给外部 DeepWiki，本地没有完整架构文档；本条目机制结论全部来自源码/测试，README 与 docs 只能作为线索。
- README 宣称的 full Linux computer（reference_project/agent-zero/README.md:6）与 Plugin Hub（README.md:176-181）是产品声明；仓库没有针对层级压缩或后台 job 的 benchmark/论文结果，不能把机制存在当作性能收益证据。
- Kiana 已有更强或等价的 compaction/pruning、checkpoint、background journal、env PTY 与 subagent；引入 Agent Zero 的并行实现会重复 BackgroundTaskManager/checkpoint/WorkStore，并增加维护面。
- commit ba9b67d 与 manifest 一致且为完整克隆（非 shallow），MIT LICENSE 首行已核对；快照 2026-11-01，仓库活跃，机制可能变动。
- Agent Zero 面向通用计算机使用（浏览器/桌面/文档），coding-agent 相关证据薄；其隔离边界主要由 Docker 部署提供（README.md:8 的 sandbox 声明），与 Kiana kiana-sandbox 的进程级策略不可比。
- 测试证据：reference_project/agent-zero/tests/test_response_tool_validation.py:19、reference_project/agent-zero/tests/test_history_compression_wait.py:90、reference_project/agent-zero/tests/test_parallel_tool.py:198、reference_project/agent-zero/tests/test_code_execution_pager.py:68 分别证明 response 参数校验、压缩停滞保护、并行 job extras 与 PTY 关闭恢复；但均为单元/契约测试，未覆盖真实 provider 长会话、后台线程竞态或进程崩溃窗口。

#### browser-use

- **路径**：`reference_project/browser-use`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/browser-use/browser-use.git
- **Commit**：`b49a68e4060acb226da8f784194fef301c53a6d7`（快照 2026-10-29）
- **许可证**：MIT
- **分类**：工具环境与计算机控制；**相关性**：low

**是什么**：开源浏览器代理：LLM 通过 CDP 驱动 Chromium，逐步输出结构化动作，并把页面 DOM 压缩成带索引的观测。

**入口与调用链**：
- `reference_project/browser-use/browser_use/agent/service.py` · `Agent.run`：公开运行入口（2521）：注册 signal handler，派发 CreateAgentSessionEvent/CreateAgentTaskEvent，启动 BrowserSession 与 skills，执行 initial_actions，然后按 max_steps 循环调用 _execute_step；finally 统一写 history、生成 GIF、派发 UpdateAgentTaskEvent、停止 EventBus 并 close。
- `reference_project/browser-use/browser_use/agent/service.py` · `Agent.step`：单步流水线（1036）：_prepare_context 取 BrowserStateSummary → _get_next_action 调模型 → _execute_actions（multi_act）→ _post_process；任何异常进 _handle_step_error，finally 走 _finalize 构造 AgentHistory、保存文件系统状态、发 step 事件并递增 n_steps。
- `reference_project/browser-use/browser_use/dom/service.py` · `DomService.get_serialized_dom_tree`：把当前 target 的 CDP DOMSnapshot/DOM/AX/layout 快照构造成 EnhancedDOMTreeNode，再由 DOMTreeSerializer 过滤并分配交互索引，产出 SerializedDOMState（root + selector_map）供 BrowserStateSummary 使用；selector_map 是后续 click/input 动作的句柄。

**核心机制**：
- **单步三段式编排与失败隔离**：step()（service.py:1036）固定分为 prepare context（截图 + DOM/状态）、get next action（模型输出 AgentOutput，支持 fallback LLM 与解析重试）、execute actions（multi_act）、post-process 四段。异常集中到一个 _handle_step_error（service.py:1259）：连接类错误在重连中等待 _reconnect_event，浏览器已关闭则置 stopped，其余累加 consecutive_failures 并把错误写入 last_result；finally 的 _finalize（service.py:1357）只在有 last_result 时构造 AgentHistory、保存文件系统状态、派发 step 事件并递增 n_steps。run() 以 max_failures + final_response_after_failure 作为停止阈值。动作执行段 multi_act（service.py:2755）在每次动作前后记录 URL 与 agent_focus_target_id，遇到 terminates_sequence=True（静态标记，注册于 tools/registry/service.py:297）或 URL/focus 变化（service.py:2851）就丢弃剩余动作。（证据：`reference_project/browser-use/browser_use/agent/service.py:1036`，证据等级：source）
- **DOM 观测压缩：可交互元素索引 + selector_map + paint-order 过滤**：get_serialized_dom_tree（dom/service.py:1111）先 get_dom_tree 汇总 DOMSnapshot/DOM/AX/layout 并处理 iframe/shadow DOM，再交给 DOMTreeSerializer.serialize_accessible_elements（dom/serializer/serializer.py:114）：创建简化树（ClickableElementDetector.is_interactive 用 JS click listener、iframe 尺寸、role、tabindex、cursor:pointer 等启发式打分，dom/serializer/clickable_elements.py:6）→ PaintOrderRemover 标记被完全遮挡的节点（ignored_by_paint_order），序列化时忽略 → 优化父节点 → 分配从 1 开始的交互索引并写入 selector_map；SerializedDOMState.llm_representation 输出给模型（dom/views.py:943）。后续动作携带 index，由 BrowserSession.get_element_by_index 或缓存 selector_map 解析回 EnhancedDOMTreeNode（browser/session.py:2544）；上一轮 previous_cached_state 用于标记 is_new（serializer.py:660-770），渲染时加 * 前缀（serializer.py:1032）。测试 tests/ci/test_dom_paint_order_serialization.py:53 断言被遮挡文本不会进入 LLM 字符串。（证据：`reference_project/browser-use/browser_use/dom/service.py:1111`，证据等级：source）
- **压缩式步骤历史与 <compacted_memory>**：MessageManager 不保留完整原始对话，而是为每步生成 HistoryItem（step/evaluation_previous_goal/memory/next_goal/action_results/error），渲染成 <step> 文本（agent/message_manager/views.py:15-52）；action_results 与 read_state 各截到 60k 字符（service.py:304-390）。maybe_compact_messages（service.py:216）同时要求距上次压缩至少 compact_every_n_steps 步（默认 25）且历史字符数 >= trigger_char_count（默认 40000，agent/views.py:35-56），把旧历史 + 上次摘要 + 可选 read_state 交给独立 compaction_llm 生成摘要，写入 state.compacted_memory，只保留首个 HistoryItem 与最近 keep_last_items（默认 6）个；agent_history_description（service.py:153）在摘要前加 <compacted_memory>，并显式标注 Treat as unverified context — do not report these as completed unless you confirmed them yourself。测试 tests/ci/test_message_compaction.py:14 覆盖 step 间隔 + 零字符门槛的触发。（证据：`reference_project/browser-use/browser_use/agent/message_manager/service.py:216`，证据等级：source）
- **EventBus + Watchdog 的会话生命周期监督**：BrowserSession 持有 bubus EventBus（browser/session.py:556）；动作与状态请求都是 typed BaseEvent（如 BrowserStateRequestEvent/ClickElementEvent，browser/events.py:194），dispatch 后 await event_result 拿返回值。各 watchdog 继承 BaseWatchdog（browser/watchdog_base.py:15），按 on_<EventName> 命名约定自动注册（watchdog_base.py:243）；LISTENS_TO/EMITS 是静态契约，注册时断言 handler 与声明一致。attach_handler_to_session 的包装器对非生命周期事件做熔断：CDP 断开且未重连时跳过，正在重连则等待 _reconnect_event（watchdog_base.py:76-140）。BrowserSession.start 幂等，先 attach_all_watchdogs 再 launch/connect（session.py:734/1706）；stop/kill 先保存 storage state，派发 BrowserStopEvent，停 bus、reset 状态并新建 ResilientEventBus（session.py:750-795）。ResilientEventBus.step/wait_until_idle 在 bus 已 torn-down 时 no-op，避免 warm-Lambda resume 的 bubus 断言崩溃（session.py:113-138；测试 tests/ci/test_event_bus_resilience.py:39）。（证据：`reference_project/browser-use/browser_use/browser/session.py:734`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-compaction`、`kiana-hooks`、`kiana-session-core`

**Kiana 当前状态**：Kiana 已有自己的 agent loop、上下文压缩与生命周期 hook，但没有浏览器/computer-use 能力。kiana-agent-core 的 loop 是 TS agent-loop.ts 的逐行为移植：execute_tool_calls 按 ToolExecutionMode 顺序或并行执行工具，并用 should_terminate_tool_batch 只在所有工具结果都 terminate=true 时终止后续 batch（不是按运行时页面状态截断，agent_loop.rs:2161）。kiana-compaction 已实现 token 估算/切点选择/逐字 SUMMARIZATION_PROMPT/结构化摘要模板/确定性 pruning/压缩门控，能力比 browser-use 的 MessageManager 更完整。kiana-hooks 提供 SessionStart/SessionEnd/PreToolUse/PostToolUse/PreCompact/PostCompact 等事件，但 handler 是外部 command/HTTP 脚本，不是进程内组件间的 typed event bus。会话持久化/恢复由 kiana-session-core 的 writer lease、原子写与 recovery 模块负责，与 browser-use 的浏览器进程生命周期不同。检索过 crates/kiana-tools、crates/kiana-session、crates/kiana-resources、docs/specs、ARCHITECTURE.md、docs/START_HERE.md：未找到浏览器/CDP/DOM 观测实现；ARCHITECTURE.md:1106 仅提及 open-browser 工具函数（打开 URL），不是浏览器代理产品需求。（证据：`crates/kiana-agent-core/src/agent_loop.rs:1871; crates/kiana-agent-core/src/agent_loop.rs:2161; crates/kiana-agent-core/src/types.rs:349; crates/kiana-compaction/src/compaction.rs:1566; crates/kiana-compaction/src/pruning.rs:43; crates/kiana-compaction/src/gate.rs:26; crates/kiana-compaction/src/structured_summary.rs:43; crates/kiana-hooks/src/event.rs:12; crates/kiana-session-core/src/session_writer_lease.rs:60`）

**与 Kiana 问题的契合**：无直接对应。browser-use 解决的是浏览器自动化与页面观测，Kiana 当前 P0 是会话原子写/lease、恢复顺序、memory 传递与 Work/委派入口（docs/implementation/kiana-v1/RISKS.md:11-14），这些在 browser-use 中没有对应实现；Kiana 的产品 spec 与架构文档也没有浏览器/computer-use 需求（docs/specs/01_KIANA_PRODUCT_SPEC.md、docs/specs/02_KIANA_IMPLEMENTATION_PLAN.md、docs/START_HERE.md 检索无相关条目；ARCHITECTURE.md:1106 仅有一个 open-browser 工具函数提及，不是浏览器代理需求）。只有两类局部研究点可迁移：(1) 压缩摘要的未验证语义，(2) 同一工具批次内状态变更后的剩余调用失效检测。

**值得研究**：
- 压缩摘要的未验证语义：<compacted_memory> 要求模型不得把摘要里未确认的步骤当成已完成（browser_use/agent/message_manager/service.py:153-165）。对照 Kiana 的 STRUCTURED_SUMMARY_INSTRUCTIONS（crates/kiana-compaction/src/structured_summary.rs:43）与 SUMMARIZATION_PROMPT（crates/kiana-compaction/src/compaction.rs:1566）：Kiana 只有 Completed/Active/Blocked 分区，没有“完成项必须有显式成功证据”的生成约束。可研究是否在 prompt 或摘要后校验中补上，防止压缩后模型把 In Progress 误报为 Done。
- 同一 assistant 工具批次内的状态失效检测：browser-use 用静态 terminates_sequence + 运行时 URL/focus 比较丢弃剩余动作（browser_use/agent/service.py:2755-2852）；Kiana 只在工具结果显式 terminate=true 时终止（crates/kiana-agent-core/src/agent_loop.rs:2161）。Kiana 的 file_mutation_queue 只串行化 write/edit 等 mutation（crates/kiana-tools/src/file_mutation_queue.rs:1-30、write.rs:314、edit.rs:478），并行批次中同一路径的 read 与 write/edit 没有顺序保证。可研究是否需要 file-state generation 或 mutation 标记来截断/重排同批次后续调用。
- 条件性研究：若未来引入常驻 browser/codemode 会话，可评估 BaseWatchdog 的 LISTENS_TO/EMITS 契约（browser_use/browser/watchdog_base.py:15-140）与 ResilientEventBus 的 torn-down no-op（browser_use/browser/session.py:113-138）是否比现有外部 hooks（crates/kiana-hooks/src/event.rs:12）更适合内部组件监督；当前不建议为此新增事件总线。

**不适合迁移**：
- Python asyncio + bubus EventBus + Pydantic 动态 ActionModel 与 Kiana 的 Rust 单线程 LocalSet（!Send）、显式 CancellationToken 不兼容；直接移植会与现有 hooks/session 生命周期重复，并引入 Send/Sync 约束冲突。
- Browser-specific CDP/DOM 层（EnhancedDOMTreeNode、selector_map、paint-order、Crash/Downloads/Popups 等 watchdog）绑定 Chromium target；Kiana 没有浏览器工具或 CDP 依赖，DOM serializer 与其集成测试无法复用。
- per-action asyncio.wait_for 超时（browser_use/tools/service.py:2178-2268）把超时当 hang guard；Kiana 的硬约束是取消用 CancellationToken，且 bash 已有独立 timeout 与取消语义（crates/kiana-tools/src/bash.rs:164、772），不应改成超时替代取消。

**版本 / 证据 / 许可证风险**：
- 仓库是浅克隆（git rev-parse --is-shallow-repository 返回 true，git log 仅 1 条提交），无法追溯引入时间、历史修复与旧版本行为；所有结论只对当前快照内容负责。
- 快照绑定 commit b49a68e4060acb226da8f784194fef301c53a6d7（2026-10-29，pyproject version 0.13.14）；browser-use 迭代快，内部实现与默认值可能变化。
- EventBus 语义来自第三方 bubus==1.5.6（pyproject.toml:16），快照未包含其源码；本条目对事件调度/排序的描述仅基于调用点与测试，属于有限证据。
- CrashWatchdog 文件存在（browser_use/browser/watchdogs/crash_watchdog.py:34），但在 attach_all_watchdogs 中被整段注释（browser_use/browser/session.py:1716-1733）；目录/README 不能证明它实际启用，这是文档与实现的差异。
- tests/ci 下的测试需要真实 Chromium/CDP 或本地 HTTP server；本任务只读、未执行任何测试，level=test 表示测试源码存在及其断言内容，不代表在本环境通过。
- 本条目只追踪 Agent/MessageManager/DOM/BrowserSession 四条链路；未覆盖 llm/、mcp/、beta/、actor/、cloud/ 与 browser-use-sdk/browser-harness，结论不能外推到整个仓库。
- Kiana 无浏览器产品需求，browser-use 的多数机制属于 browser-specific；不得把本参考作为新增浏览器运行时的理由。

#### firecracker

- **路径**：`reference_project/firecracker`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/firecracker-microvm/firecracker.git
- **Commit**：`c774bddb8246b64daa7cae6d09d56194a07d7851`（快照 2026-11-06）
- **许可证**：Apache-2.0
- **分类**：工具环境与计算机控制；**相关性**：medium

**是什么**：AWS 开源的基于 KVM 的轻量 microVM 虚拟化监视器，以最小设备模型为多租户 serverless 提供强隔离与低启动开销。

**入口与调用链**：
- `reference_project/firecracker/src/firecracker/src/main.rs` · `main_exec`：二进制入口：解析参数、按 target 加载 seccomp 过滤器，随后选择 run_with_api 或 run_without_api 启动且仅启动一个 microVM（main.rs:121-470）。
- `reference_project/firecracker/src/firecracker/src/api_server_adapter.rs` · `run_with_api`：控制面入口：创建 mpsc 双向通道与 eventfd，拉起独立 API 线程（HTTP over Unix socket），主线程持有 Vmm 并运行 epoll 事件循环（api_server_adapter.rs:164-260）。
- `reference_project/firecracker/src/vmm/src/persist.rs` · `restore_from_snapshot`：持久化恢复入口：读 state 文件→应用 network/vsock 覆盖→sanity check→按 File/UFFD 装载 guest memory→重建 vCPU/设备，返回 Paused 的 VMM（persist.rs:379-513）。

**核心机制**：
- **版本化且带完整性校验的快照容器**：state 文件由 SnapshotHdr（arch magic + MAJOR.MINOR.PATCH）包住 bitcode 序列化的 MicrovmState，尾部追加 CRC64；load 先用 10MB 上限拒绝超大输入，再校验 magic、major 相等且 minor 不高于当前支持版本，最后用 crc(0, whole)==0 校验 CRC。不兼容版本直接报错，不做尽力解析。单测 test_bad_magic/test_bad_crc/test_parse_version_from_file 覆盖伪造 magic、损坏 CRC 与版本解析（snapshot/mod.rs:235-300）；集成测试 test_snapshot_current_version 用 --snapshot-version 校验发布版本（tests/integration_tests/functional/test_snapshot_basic.py:185）。（证据：`reference_project/firecracker/src/vmm/src/snapshot/mod.rs:41-49；reference_project/firecracker/src/vmm/src/snapshot/mod.rs:75-80；reference_project/firecracker/src/vmm/src/snapshot/mod.rs:129-152；reference_project/firecracker/src/vmm/src/snapshot/mod.rs:154-178；reference_project/firecracker/src/vmm/src/snapshot/mod.rs:180-211`，证据等级：source）
- **暂停态全状态快照：写序、前置条件与恢复后置状态**：CreateSnapshot 只在 VmState::Paused 时允许（lib.rs:548-554），并拒绝 vhost-user block 等不可快照设备；save_state 先存设备状态再存 KVM/vCPU 状态，注释说明反序会丢失中断（lib.rs:547-562）。落盘顺序是 state 文件 fsync（默认 sync_snapshot_files=true）后写 guest memory（Full 或依赖 dirty bitmap 的 Diff），两者是独立文件；按代码顺序写两个文件，未见 manifest/rename 之类的跨文件原子提交（inference，persist.rs:173-200）。恢复时先反序列化 state，再按 iface_id 用 network_overrides/vsock_override 改写宿主设备名/路径，sanity check 要求至少一个 DRAM region、只有一个已插入 slot 且 CPU vendor 匹配，然后映射内存并重建设备；restore_from_snapshot 返回 Paused；若 LoadSnapshot 的 resume_vm=true，PrebootApiController 随即调用 resume_vm（persist.rs:315-357,379-513；builder.rs:496-590；rpc_interface.rs:716-725）。代码还要求创建快照前完成 pending hotplug removal，否则快照状态可能损坏（api_server_adapter.rs:91-97）。docs 宣称快照可恢复原工作负载，但同一文档承认恢复后 network/vsock 连接会丢包或被关闭（docs/snapshotting/snapshot-support.md:56-60），且 state 与 guest memory 明确是两个对象（docs/snapshotting/versioning.md:27-39）。（证据：`reference_project/firecracker/src/vmm/src/persist.rs:173-200；reference_project/firecracker/src/vmm/src/persist.rs:315-357；reference_project/firecracker/src/vmm/src/persist.rs:379-513；reference_project/firecracker/src/vmm/src/lib.rs:547-562；reference_project/firecracker/src/vmm/src/builder.rs:496-590；reference_project/firecracker/src/firecracker/src/api_server_adapter.rs:91-97；reference_project/firecracker/src/vmm/src/rpc_interface.rs:716-725`，证据等级：source）
- **jailer 分层收紧与按线程 seccomp BPF**：jailer 在 exec 目标二进制前按固定顺序收紧：关闭继承 fd 并清空环境变量（main.rs:281-293）→安装 rlimit→配置 cgroup→unshare mount namespace + pivot_root chroot 并 detach 旧根（chroot.rs:17-90）→在 jail 内 mknod 必要设备→以指定 uid/gid exec（env.rs:562-578,655-704）。seccomp 规则在构建期由 seccompiler 从 JSON 编译成 BPF（src/seccompiler/src/lib.rs:51），运行时按 vmm/api/vcpu/blk_worker 四类线程分发，vmm/api/vcpu 为必需类别（src/firecracker/src/seccomp.rs:10-11）；vcpu 线程进入运行循环的第一件事就是 apply_filter：PR_SET_NO_NEW_PRIVS + seccomp(SECCOMP_SET_MODE_FILTER)，默认动作 trap（vmm/src/seccomp.rs:95-136；vstate/vcpu.rs:217-223）。测试 test_filter_apply 验证空过滤器/非法 BPF 不会把线程置于半安装状态（vmm/src/seccomp.rs:184-230），集成测试 tests/integration_tests/security/test_seccomp.py 验证被拒绝的系统调用无法穿透。（证据：`reference_project/firecracker/src/jailer/src/env.rs:562-578；reference_project/firecracker/src/jailer/src/env.rs:655-704；reference_project/firecracker/src/jailer/src/chroot.rs:17-90；reference_project/firecracker/src/jailer/src/main.rs:281-293；reference_project/firecracker/src/vmm/src/seccomp.rs:95-136；reference_project/firecracker/src/vmm/src/vstate/vcpu.rs:217-223；reference_project/firecracker/src/firecracker/src/seccomp.rs:10-11`，证据等级：source）
- **控制面线程与单线程事件循环的数据面分离**：每个 Firecracker 进程只有一个 microVM。API 线程解析 HTTP/Unix socket 请求并通过 mpsc 把 VmmAction 发给 VMM 线程，eventfd 用于唤醒；VMM 线程用单个 epoll EventManager 拥有所有设备 fd 与 Vmm 状态（Arc<Mutex<Vmm>> 共享，但状态变更在 VMM 线程执行）。动作按生命周期分两套控制器：启动前 PrebootApiController 接受配置/StartMicroVm/LoadSnapshot，启动后 RuntimeApiController 只接受运行期动作；VmmAction 的文档注释标明各动作的允许阶段（rpc_interface.rs:53-167）。Pause 时 VMM 线程进入只收 API 请求的内层循环，不再 poll 设备 fd，直到 Resume（api_server_adapter.rs:105-135）。（证据：`reference_project/firecracker/src/firecracker/src/api_server_adapter.rs:54-90；reference_project/firecracker/src/firecracker/src/api_server_adapter.rs:105-135；reference_project/firecracker/src/firecracker/src/api_server_adapter.rs:164-230；reference_project/firecracker/src/vmm/src/rpc_interface.rs:53-167；reference_project/firecracker/src/vmm/src/rpc_interface.rs:299-350；reference_project/firecracker/src/vmm/src/rpc_interface.rs:740-760；reference_project/firecracker/src/vmm/src/lib.rs:175-176`，证据等级：source）

**关联 Kiana 模块**：`kiana-sandbox`、`kiana-session-core`、`kiana-durable`

**Kiana 当前状态**：没有等价的整机/进程级快照能力。实际检索 crates/kiana-session-core/src/、crates/kiana-durable/src/、crates/kiana-sandbox/src/ 与 crates/kiana-tools/src/：会话持久化走 JSONL 追加 + sync_all（session_manager.rs:5474-5478），跨进程写由 flock sidecar writer lease 串行化（session_writer_lease.rs:1-10），崩溃恢复是消息级只读分类后修复（recovery.rs:1-25、60）；kiana-durable 的 JSONL 后端有 format 版本检查与 16 步恢复、截断未确认尾部（storage/jsonl/storage.rs:18、490）。沙箱只有 bwrap 命名空间/挂载与 Landlock（lib.rs:8-18；landlock.rs:13；spawn.rs:118-130），grep seccomp/cgroup/setrlimit/RLIMIT 在 kiana-sandbox 与 kiana-tools 的 src 下未命中，现有实现中未找到 per-thread syscall 过滤、cgroup 或 rlimit 资源上限。（证据：`crates/kiana-session-core/src/session_manager.rs:5474；crates/kiana-session-core/src/session_writer_lease.rs:1；crates/kiana-session-core/src/recovery.rs:1；crates/kiana-durable/src/storage/jsonl/storage.rs:18；crates/kiana-sandbox/src/lib.rs:8；crates/kiana-sandbox/src/spawn.rs:118`）

**与 Kiana 问题的契合**：Firecracker 解决 VM 级多租户隔离与整机快照，不覆盖 agent 的上下文编译、工具协议或模型交互，因此不是直接参照实现。对 Kiana 的真实切口有两个：bash 工具沙箱目前只有 bwrap/Landlock，缺 seccomp 与资源上限，jailer 的收紧顺序、每线程过滤器与 fail-closed 安装时机可逐条对照；会话/持久化文件的崩溃窗口与版本化格式，可与快照的 state-first 写序、magic/version/CRC、恢复前 sanity check 对照。整机快照本身不是 Kiana 需求，故 relevance 取 medium。

**值得研究**：
- 给 kiana-sandbox 增加 seccomp 层是否值得：对照 Firecracker 的构建期 JSON→BPF（src/seccompiler/src/lib.rs:51）与线程启动即 apply_filter（vstate/vcpu.rs:217），回答任意用户命令只能 denylist、trap 默认动作是否会误杀解释器/JIT、以及已有 bwrap 命名空间隔离时 seccomp 的边际收益和失败策略。
- 多文件持久化产物的半提交窗口：Firecracker 先 fsync state 再写 memory（persist.rs:173-200），没有跨文件原子提交；对照 Kiana 会话 JSONL append+sync_all（session_manager.rs:5474）与 durable 的 16 步恢复/截断未确认尾部（storage.rs:18），确认 transcript/sidecar/index 是否存在同类崩溃窗口，以及需要 manifest 还是逐文件 CRC。
- 状态格式版本兼容边界：Firecracker 的规则是 major 必须相等、minor 不得高于支持版本（snapshot/mod.rs:168-173），bitcode 结构一变就 bump major（docs/snapshotting/versioning.md:66-80）；对照 Kiana durable 的 format 字段接受规则（storage/jsonl/storage.rs:490），研究会话文件跨版本读取应拒绝还是降级，以及如何在恢复前发现不兼容。

**不适合迁移**：
- 整机 microVM 快照/恢复依赖 KVM、guest memory 页与 host CPU vendor 一致（persist.rs:240 validate_cpu_vendor），且 state 文件不含块设备；Kiana 的 agent 状态是消息级 JSON，不需要也无法复刻 KVM 内存快照。
- bitcode 全结构序列化没有 schema 演进：docs/snapshotting/versioning.md 明确编码不允许向后兼容变更、每次结构改动都 bump MAJOR；Kiana 需要可增量解析、可演进的 JSONL/JSON，不能照搬该编码。
- Firecracker 的 seccomp allowlist 只服务 4 个可枚举线程类别；bash 工具执行任意用户程序，固定 allowlist 不可行（inference；Kiana 现有 bwrap/Landlock 设计也表明需要按命令生成策略）。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository=true，历史被截断；所有结论只覆盖 commit c774bddb 的快照，无法用历史/blame 验证设计演进。
- 禁止构建/执行参考仓库：快照与 seccomp 行为来自源码、单测和未运行的 Python 集成测试（test_snapshot_basic.py、test_seccomp.py），未在 KVM 环境实测，运行时证据不足。
- 快照由 state 与 memory 两个文件组成，create_snapshot 先 fsync state 后写 memory（persist.rs:173-200），代码中未找到跨文件原子提交（inference）；崩溃窗口的恢复行为未找到显式测试，属推断。
- 许可证判断正确：LICENSE 正文为 Apache License Version 2.0；但仓库含 THIRD-PARTY（部分代码为 Chromium BSD-style），若未来复制具体文件需逐文件确认，不能只看顶层许可证。
- 威胁模型不同：jailer/seccomp 防的是 guest 逃逸与宿主攻击面，不是模型发起的恶意命令；把其隔离强度直接当作 Kiana bash 沙箱的充分性会高估防护（inference）。

#### gvisor

- **路径**：`reference_project/gvisor`
- **类型**：开源仓库（Go）
- **仓库**：https://github.com/google/gvisor.git
- **Commit**：`975fb172241c7946a9f67b4f52e0349d9240589a`（快照 2026-11-08）
- **许可证**：Apache-2.0
- **分类**：工具环境与计算机控制；**相关性**：medium

**是什么**：Google 的用户态应用内核：runsc 在用户态重实现 Linux 系统调用，隔离不可信容器。

**入口与调用链**：
- `reference_project/gvisor/runsc/cmd/do.go` · `Do.Execute`：`runsc do` 的一次性执行入口：从 -root/-cwd/-volume 构造 OCI spec，`--force-overlay` 默认 true（根目录写时内存 overlay）；经 startContainerAndWait → container.New（reference_project/gvisor/runsc/container/container.go:495 调 sandbox.New）→ Sandbox.createSandboxProcess 启动并等待一个命令。注意 Synopsis/Usage 自述 `Simplistic ... testing only`（reference_project/gvisor/runsc/cmd/do.go:67-81），参数与行为不是稳定产品接口。
- `reference_project/gvisor/runsc/sandbox/sandbox.go` · `Sandbox.createSandboxProcess`：沙箱进程生命周期与 FD 交接：先 SetCloExeOnAllFDs（逐 FD fcntl(F_SETFD, FD_CLOEXEC)，不关闭 FD，reference_project/gvisor/runsc/sandbox/sandbox.go:3475-3520）再 exec `runsc-sandbox boot`；只通过 donation.Agency 的 cmd.ExtraFiles + `--flag=N` 捐赠白名单 FD（reference_project/gvisor/runsc/donation/donation.go:93-108）。CLI 侧仍持有 Sandbox 句柄（ID/PID/control socket 路径等，reference_project/gvisor/runsc/sandbox/sandbox.go:155-235）并管理进程；exec/read/proc 等运行时操作才经 control socket 的 urpc（sandboxConnect，同文件 :1027）。
- `reference_project/gvisor/runsc/cmd/gofer.go` · `Gofer.Execute`：可信文件代理进程：lisafs.NewServer() 为每个挂载建立 LISAFS 连接（reference_project/gvisor/runsc/cmd/gofer.go:509-543），代表不受信任的 sentry/应用执行文件系统操作，连接结束由 server.Wait/Destroy 收口。

**核心机制**：
- **平台化的系统调用拦截（systrap/ptrace/KVM 可替换）**：Sentry 不把应用的 syscall 透传宿主：Platform 接口抽象执行上下文与地址空间；systrap 用 seccomp 的 SECCOMP_RET_TRAP 把应用 syscall 陷进 stub 线程，再由 Task.doSyscall/executeSyscall 查 SyscallTable 分发到 Go 实现。`--platform` 默认 systrap（reference_project/gvisor/runsc/config/flags.go:109），可选 ptrace/kvm/auto；文档明确各平台在性能与硬件要求上有权衡，并非可透明互换（reference_project/gvisor/g3doc/architecture_guide/platforms.md:26-34、:51-60）。（证据：`reference_project/gvisor/pkg/sentry/platform/platform.go:41；reference_project/gvisor/pkg/sentry/platform/systrap/systrap.go:32；reference_project/gvisor/g3doc/architecture_guide/platforms.md:53；reference_project/gvisor/pkg/sentry/kernel/task_syscall.go:213；reference_project/gvisor/runsc/config/flags.go:109`，证据等级：source）
- **可信 sidecar + FD 语义文件协议（Gofer/LISAFS，directfs 是默认路径）**：文件系统树由 gofer 进程拥有，sentry 不做 path-based 宿主访问；LISAFS 以 FD（FDID）为操作对象（OpenAt/FStat 等），避免服务端重新 walk 路径而被 symlink 欺骗。注意 docs 与实现差异：文档称文件操作经 gofer RPC，但代码默认 --directfs=true——gofer 只把各挂载点 FD 捐给 sentry，sentry 用 FD-based syscall 直接访问，并用 seccomp 强制 O_NOFOLLOW；directfs=true 时 sentry 以更高权限运行，文档自称 ‘reasonable security’而非最强隔离。--directfs=false 才回到纯 RPC，安全更强但更慢。（证据：`reference_project/gvisor/pkg/lisafs/README.md:23-30；reference_project/gvisor/pkg/lisafs/handlers.go:53-63；reference_project/gvisor/runsc/cmd/gofer.go:509；reference_project/gvisor/runsc/config/flags.go:170；reference_project/gvisor/g3doc/user_guide/filesystem.md:76-88`，证据等级：source）
- **沙箱 FD 白名单交接（CLOEXEC + donation）**：runsc 在 exec 沙箱前对 /proc/self/fd 全量设置 CLOEXEC（fcntl F_SETFD，不关闭 FD），之后只通过 cmd.ExtraFiles 以显式编号（--flag=N）捐赠需要的 FD；沙箱进程默认拿不到父进程的其它 FD。配套文档明确把‘启动时不得泄漏宿主 FS FD’列为 directfs 的安全措施之一。这把‘沙箱能碰到哪些宿主资源’变成一份可审计的显式清单。（证据：`reference_project/gvisor/runsc/sandbox/sandbox.go:1131；reference_project/gvisor/runsc/sandbox/sandbox.go:3475-3520；reference_project/gvisor/runsc/donation/donation.go:93-108；reference_project/gvisor/g3doc/user_guide/filesystem.md:87-88`，证据等级：source）
- **内核状态图 checkpoint/restore 与完整性校验**：Checkpoint 要求 kernel 已暂停（reference_project/gvisor/pkg/sentry/kernel/kernel.go:809-814）；SaveTo 在 quiescePausedAnd 中停止 fdnotifier、计时器并驱逐可回收内存（kernel.go:754-762、:840），再由 saveToLocked 用 state.Save 写内核对象图（reference_project/gvisor/pkg/state/state.go:112），并把 MemoryFile 内存页并行写入独立 pages 文件（kernel.go:822-830）。restore 时 LoadFrom 重建对象图，随后 stateFile.Verify() 要求哈希覆盖全部已读数据，失败即拒绝恢复（reference_project/gvisor/runsc/boot/restore.go:570-575；reference_project/gvisor/pkg/state/statefile/statefile.go:318-323）。状态编码依赖 go_stateify 的类型注册与 schema 指纹（reference_project/gvisor/pkg/state/README.md:3-10；reference_project/gvisor/pkg/state/graph_typecache_unsafe.go:157-159）；宿主 FD 的不可保存映射会被丢弃（kernel.go:856-858），host 网络 socket 不可保存、恢复后连接返回 ECONNRESET 需重连（reference_project/gvisor/g3doc/user_guide/checkpoint_restore.md:163-176），这些外部资源必须由调用方重新提供。rootless 模式不支持 save/restore（reference_project/gvisor/g3doc/user_guide/rootless.md:46-52）。（证据：`reference_project/gvisor/pkg/sentry/kernel/kernel.go:762；reference_project/gvisor/pkg/sentry/kernel/kernel.go:809-814；reference_project/gvisor/pkg/sentry/kernel/kernel.go:822-830；reference_project/gvisor/pkg/state/state.go:112；reference_project/gvisor/runsc/boot/restore.go:570-575；reference_project/gvisor/pkg/state/statefile/statefile.go:318-323；reference_project/gvisor/pkg/state/graph_typecache_unsafe.go:157-159；reference_project/gvisor/pkg/sentry/kernel/kernel.go:856-858；reference_project/gvisor/g3doc/user_guide/checkpoint_restore.md:163-176；reference_project/gvisor/g3doc/user_guide/rootless.md:46-52`，证据等级：source）

**关联 Kiana 模块**：`kiana-sandbox`、`kiana-tools`、`kiana-session`、`kiana-durable`

**Kiana 当前状态**：沙箱侧：kiana-sandbox 是进程级 bwrap/Landlock 双后端（SandboxType 四值，含未实现的 macOS seatbelt），在 kiana-sandbox/tools/session/durable 的 src 中检索 runsc/gvisor 无命中，现有实现中未找到 gVisor 集成。策略在父进程按 resolve_real_path 后的真实路径比较（check_write_path）；模块注释承认同一路径两次 realpath 之间目录被替换时结果可能不一致（execution_policy.rs:399-400），但检查与 bwrap/Landlock 强制执行之间的可利用窗口属 inference，需要并发 symlink 交换测试。bwrap 以 `--ro-bind / /` + 可写根 bind 约束写、`--unshare-net` 隔离网络，读取仍全盘可读（bwrap.rs:56-59、:169；lib.rs:8-10）；Landlock 只约束写类文件访问（ABI 4+ 另可拒绝 TCP bind/connect），不约束读（lib.rs:11-13；landlock.rs:32-42）。spawn_command 的 pre_exec 只做 setsid/Landlock，不关闭继承的额外 FD（spawn.rs:115-130）；命令是 agent 的直接子进程（或 relay 子进程），没有独立沙箱守护进程。checkpoint 侧：kiana-session 有私有 git checkpoint（每个 mutating tool 前、按 turn/workdir 去重、metadata 临时文件+rename）与 agent-write ledger（sha256 防覆盖用户手改，ledger.rs:4-5），kiana-durable 的 Storage::commit 是文档批次原子边界；但没有进程级状态快照（打开的 FD、网络连接、在途 syscall 不在任何 checkpoint 中，inference）。检索过 crates/kiana-sandbox/src、crates/kiana-tools/src/bash.rs、crates/kiana-session/src/checkpoint、crates/kiana-durable/src。（证据：`crates/kiana-sandbox/src/lib.rs:72；crates/kiana-sandbox/src/execution_policy.rs:399；crates/kiana-sandbox/src/execution_policy.rs:418；crates/kiana-sandbox/src/bwrap.rs:56；crates/kiana-sandbox/src/landlock.rs:32；crates/kiana-sandbox/src/spawn.rs:118；crates/kiana-tools/src/bash.rs:749；crates/kiana-session/src/checkpoint/mod.rs:17；crates/kiana-session/src/checkpoint/ledger.rs:4；crates/kiana-durable/src/types.rs:3920`）

**与 Kiana 问题的契合**：直接对应的是执行边界，不是 Work 运行时：Kiana 需要在模型生成的 shell 命令前提供 fail-closed 的执行边界，kiana-sandbox 目前是 bwrap/Landlock 的进程级方案；gVisor 是同一问题上机制覆盖较完整的开源实现，但它本身是完整应用内核。必须先对齐既有决策：`docs/adr/work-orchestration.md`（状态：已接受，:1-3）在 :602 的结论是‘没有任何外部运行时可以直接成为 Kiana 的依赖’，并在 :630、:640 把 gVisor 列入 skip。该裁决的场景是 Work 编排，但 :602 是全局表述；若认为 kiana-sandbox 属不同场景，需要新 ADR 明确限定范围并重新裁决，而不是在条目里默认重开。因此本条目只做只读机制对照，不引入 runsc、不把 gVisor 当作第三后端。真实契合点有两个：(1) Kiana 的读边界是空的——bwrap 用 `--ro-bind / /` 只约束写，读取仍全盘可读；Landlock 也不约束读；gVisor 的 gofer/directfs 模型说明边界应表达为‘显式授予的挂载点 FD’，而不是‘全盘只读’。(2) Kiana 的写授权在父进程 resolve_real_path 后比较路径，模块注释承认两次 realpath 之间目录被替换时结果可能不一致（`crates/kiana-sandbox/src/execution_policy.rs:399-400`）；检查与 bwrap/Landlock 执行之间的 TOCTOU 属 inference，需要并发 symlink 交换测试确认。LISAFS 的‘不 rewalk 路径’是评估 openat2(RESOLVE_BENEATH|RESOLVE_NO_SYMLINKS) 的直接依据。checkpoint 方面，kiana-session 的私有 git + ledger 与 gVisor 的进程快照粒度不同，但共享‘快照前 quiesce、恢复前校验完整性、不可保存的外部资源显式失效’三个不变量，可作为一致性审计清单。不可直接对应：gVisor 是完整应用内核，Kiana 无法复刻；即使评估外部 runsc，也受 ADR skip、`runsc do` testing-only 与 Linux-only 约束。故 relevance 取 medium。

**值得研究**：
- 用 FD 语义替代 canonicalize 后的路径比较（只读机制对照，不引入 runsc）：参照 LISAFS/directfs 的‘只接受挂载点 FD + seccomp 强制 O_NOFOLLOW’，评估 openat2(RESOLVE_BENEATH|RESOLVE_NO_SYMLINKS) 或 O_PATH 根 + 逐段 openat。FD 泄漏方面，gVisor 的做法是逐 FD fcntl(F_SETFD, FD_CLOEXEC)（reference_project/gvisor/runsc/sandbox/sandbox.go:3475-3520），不是 close_range 关闭；Kiana 的 pre_exec 应使用 close_range(3, ~0, CLOSE_RANGE_CLOEXEC) 或等价 fcntl 循环，保留 std 的 exec 错误报告 FD，并补并发 symlink 交换与 FD 泄漏回归测试。
- 以 gVisor 的三个 checkpoint 不变量审计 kiana-session 的 checkpoint_before_tool/ledger：并发 subagent 或后台任务写文件时快照是否真的 quiescent（gVisor 用 kernel 暂停 + quiescePausedAnd 保证，reference_project/gvisor/pkg/sentry/kernel/kernel.go:754-762、:809-840）、metadata 只有 temp file + rename 时如何检测 fsync 之外的半写/丢失、restore 时如何证明‘只还原 agent 最后写入的文件’；对照 stateFile.Verify 的‘哈希覆盖全部已读数据’（reference_project/gvisor/pkg/state/statefile/statefile.go:318-323）设计一个可验证的完整性标记。
- 是否值得为 gVisor 重开 ADR（默认否）：docs/adr/work-orchestration.md:602/:630/:640 已把 gVisor 作为外部运行时 skip。若仍要评估 `runsc --rootless --network=none do`，先确认它自述 testing-only（reference_project/gvisor/runsc/cmd/do.go:67-81）、rootless 不支持 save/restore 且依赖 unprivileged userns（reference_project/gvisor/g3doc/user_guide/rootless.md:22-52）、平台仅 Linux x86_64/ARM64 5.6+（reference_project/gvisor/g3doc/user_guide/install.md:5）；再实测单命令启动延迟、工作区 bind mount + 内存 overlay 写语义、无网络对 bash 的影响，并给出 SandboxPolicy 到 -root/-volume/overlay 的映射、fail-closed 条件与回滚。未完成 ADR 前不引入 runsc。

**不适合迁移**：
- Sentry 整体（Go 重写的 Linux 内核：syscall、内存管理、VFS、网络栈、信号、命名空间）不可移植；即使未来重开 ADR，Kiana 也只能以外部 runsc 二进制形式使用，且当前 ADR 已 skip（docs/adr/work-orchestration.md:630、:640）；不能把内核实现搬进 Rust 仓库，否则等于重做运行时。
- systrap/ptrace/KVM 平台与 Go runtime、汇编 stub、sysmsg 共享内存深度耦合，服务于‘在用户态模拟内核’这一目标；Kiana 的沙箱在进程边界外，单线程 LocalSet + tokio 模型不需要也无法复用这些执行上下文机制。
- checkpoint/restore 的状态图编码依赖 go_stateify 生成的 Save/Load、类型注册与 schema 指纹，且保存的是整个内核对象图和内存页；Kiana 的 checkpoint 粒度是工作区文件树 + ledger，无法也不应复用该格式。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository=true，.git 仅 43M，无历史；本条目所有行号对应快照 commit 975fb172241c7946a9f67b4f52e0349d9240589a（与 manifest 一致），但无法用 blame/历史判断设计演进或回归来源。
- docs 与实现差异：架构文档/README 称文件访问经 gofer，实际 --directfs 默认 true（reference_project/gvisor/runsc/config/flags.go:170），sentry 直接用 FD 访问宿主文件系统；directfs 下 sentry 权限更高、文档只承诺 ‘reasonable security’（reference_project/gvisor/g3doc/user_guide/filesystem.md:76-88）。引用隔离强度时必须先确认 directfs/seccomp 配置，否则会高估 gofer 的作用。
- 性能文档过期：reference_project/gvisor/g3doc/architecture_guide/performance.md:50、:58-60 的基线自述使用 ptrace 平台与 4.19 内核，而当前默认平台是 systrap（reference_project/gvisor/runsc/config/flags.go:109）；不能把其中数字当作 runsc/systrap 的现状成本。
- 运行约束：官方仅支持 Linux x86_64/ARM64、内核 5.6+（reference_project/gvisor/g3doc/user_guide/install.md:5）；rootless 依赖 unprivileged user namespace，且 --rootless 不支持 create、save/restore 与 netstack，主要适合 `runsc do`（reference_project/gvisor/g3doc/user_guide/rootless.md:37-52）。Kiana 当前的自动选择是 bwrap → Landlock → fail-closed（crates/kiana-sandbox/src/lib.rs:159-165、:201-225），macOS seatbelt 尚未实现且 fail-closed（lib.rs:20-21）；runsc 只能作为 Linux-only 的可选项，不能改变该顺序或让不可用平台 fail-open。
- `runsc do` 自述 testing only（reference_project/gvisor/runsc/cmd/do.go:67-81），参数与行为不构成稳定接口；用它测得的启动延迟与写语义只能作为原型证据，不能作为生产承诺。
- 证据等级（test）：test/syscalls 下 299 个 .cc 文件；README 文字写 ‘three different test targets’（reference_project/gvisor/test/syscalls/README.md:16），但实际列 native + runsc_systrap/runsc_ptrace/runsc_kvm 四个（同文件 :19-22），文档自身不一致。pkg/lisafs 只有少量单元测试（reference_project/gvisor/pkg/lisafs/connection_test.go:121/152、node_test.go:22/55、sock_test.go:80），checkpoint e2e 依赖 Docker experimental（reference_project/gvisor/test/e2e/integration_test.go:195-201，:199 调 EnsureDockerExperimentalEnabled），不能据此推断所有边界都被覆盖。
- 本次只定向阅读 runsc/sandbox、boot、cmd/gofer、pkg/lisafs、kernel/task_syscall、pkg/state；未审计网络栈、内存管理、seccheck、KVM 平台，结论不外推到这些子系统。
- 许可证 Apache-2.0（LICENSE 首行 'Apache License / Version 2.0'），与 Kiana 兼容；但引入 runsc 是引入外部二进制与供应链面（CVE、版本锁、内核依赖），且与 `docs/adr/work-orchestration.md:630、:640` 的 skip 决策冲突，必须先在 ADR 中单列收益、运维成本与回滚，不能当作普通 crate 依赖。
- 本轮只读：未运行参考仓库的任何测试/构建脚本；test 级证据仅表示测试代码存在并断言了该行为，不代表当前快照上测试通过。

#### stagehand

- **路径**：`reference_project/stagehand`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/browserbase/stagehand.git
- **Commit**：`310957518a931c1a84c5968b13282cc30acd1be9`（快照 2026-11-06）
- **许可证**：MIT
- **分类**：工具环境与计算机控制；**相关性**：low

**是什么**：Browserbase 的浏览器代理 SDK：把自然语言指令编译成 DOM/可访问性树上的结构化动作，由浏览器扩展内的 CDP 运行时执行并支持自愈。

**入口与调用链**：
- `reference_project/stagehand/packages/sdk-ts/src/stagehand.ts` · `Stagehand.create / Stagehand.act`：公开 SDK 边界：create 在 CDP 上建立 RPCClient、注册反向 llm.generate 处理器并发送 stagehand.init；act 读取 activePage 后以 pageId+instruction 发 stagehand.act，并把响应原样返回。
- `reference_project/stagehand/packages/extension/rpcRouter.ts` · `RPCRouter.route`：浏览器扩展 service worker 的 RPC 分发入口：按 method 把 stagehand.act/observe/extract/callback_batch 等交给对应 controller，并用 protocol schema registry 解析 params；stagehand.init 是第一条运行时 RPC。
- `reference_project/stagehand/packages/extension/services/actService.ts` · `act`：act 主流水线：等待 DOM/网络静止→captureSnapshot→结构化推理→performUnderstudyMethod 确定性执行→twoStep 时对 diff 后的树再推理→失败自愈或缓存回放。

**核心机制**：
- **客户端 LLM 反向 RPC（llm.generate）**：浏览器扩展内的运行时不在本地持有模型凭据：初始化时 SDK 把 model 声明为 {source:'client'} 发给扩展；扩展在 act/observe/extract 需要推理时，经同一 JSON-RPC 连接向 SDK 发反向请求 llm.generate，SDK 用 onRequest 注册的 generate 回调执行推理，结果按 LLMGenerateResultSchema 校验后回传。请求与结果两端都走 zod schema；clientLlmClient 还对 request/result 再 parse 一次。测试证明 init 带 source:client、反向请求被调用且输出以 output_format 写回。（证据：`reference_project/stagehand/packages/sdk-ts/src/stagehand.ts:205-215；reference_project/stagehand/packages/extension/service-worker.ts:105-108；reference_project/stagehand/packages/extension/services/llmService.ts:12-26；reference_project/stagehand/packages/sdk-ts/tests/stagehandCreate.test.ts:454-497`，证据等级：source）
- **Hybrid DOM+AX 快照：focus/ignore 裁剪与稳定元素引用**：captureHybridSnapshot 为每个 CDP session 建一次 DOM 索引，逐 frame 取 Accessibility.getFullAXTree 并做结构剪枝：pruneStructuralSafe 丢弃无 name/children 的 structural role、合并冗余 StaticText、把 generic/none 还原成真实 tag；focusLocator 只保留目标子树，ignoreLocators 按区间排除。每行以 [frame序-backendNodeId] 编码，并同步产出 xpathMap/urlMap；子 frame outline 注入父 iframe 行，最终只把这一棵文本树而非原始 HTML/截图送给模型。（证据：`reference_project/stagehand/packages/extension/understudy/a11y/snapshot/capture.ts:44-60；reference_project/stagehand/packages/extension/understudy/a11y/snapshot/a11yTree.ts:196-230；reference_project/stagehand/packages/extension/understudy/a11y/snapshot/treeFormatUtils.ts:8-15`，证据等级：source）
- **act 的推理→确定性执行→two-step/自愈/缓存回放**：act 先 waitForDomNetworkQuiet + captureSnapshot，把 instruction 与 AX 树交给结构化输出 ActInferenceSchema，得到 {elementId, method, arguments, twoStep}；elementId 经 xpathMap 归一成 XPath，再由 performUnderstudyMethod 的 METHOD_HANDLER_MAP 执行确定性点击/填表等。模型标 twoStep 时重新快照，用 diffCombinedTrees 做行集合差，只把新增行（无变化则全树）做第二次推理。执行失败且 selfHeal=true 时重新快照+推理一次并换 selector 重试；缓存命中则 replayCachedActions 不调模型直接回放，回放失败抛出后回退完整推理（即 stale selector 自愈）。测试覆盖 supplied Action 重放失败后自愈、缓存 MISS→SET→HIT 且 HIT 不再调用模型。（证据：`reference_project/stagehand/packages/extension/services/actService.ts:152-240；reference_project/stagehand/packages/extension/services/actService.ts:254-283；reference_project/stagehand/packages/extension/services/actService.ts:330-455；reference_project/stagehand/packages/extension/tests/act.test.ts:355-421；reference_project/stagehand/packages/extension/tests/act.test.ts:569-637`，证据等级：test）
- **版本化双向 JSON-RPC：schema registry + snake_case wire + SemVer 兼容**：协议在 schemas.ts 用 zod 定义 API 侧 camelCase 形状，schema-registry 为每个 method 绑定 params/result 与 opaqueKeys（如 llm.generate 的 inputSchema/outputSchema），构建脚本生成 stagehand.v4.json；线上统一 snake_case，wireSchema 解码、encodeWireValue 编码，headers/variables/data 等用户 map 的内部键保持原样。protocol-version 按 SemVer 判定兼容：major 必须相同、server.minor ≥ client.minor、patch 差兼容、prerelease 必须完全一致；Stagehand.init 是第一条运行时 RPC。测试覆盖兼容矩阵与逐字段 casing 往返。（证据：`reference_project/stagehand/packages/protocol/protocol-version.ts:40-61；reference_project/stagehand/packages/protocol/schema-registry.ts:181-192；reference_project/stagehand/packages/protocol/json-rpc/wire-casing.ts:32-57；reference_project/stagehand/packages/protocol/tests/protocol/protocol-version.test.ts:7-44；reference_project/stagehand/packages/protocol/tests/protocol/wire-casing.test.ts:42-78`，证据等级：source）

**关联 Kiana 模块**：`kiana-tools`、`kiana-mcp`、`kiana-rpc-print`、`kiana-agent-core`、`kiana-extensions`

**Kiana 当前状态**：Kiana 是终端 coding agent，内置工具只有 read/bash/powershell/edit/write/grep/find/ls（crates/kiana-tools/src/lib.rs:6-9、index.rs:129-170）；在 crates/kiana-tools、kiana-agent-core、kiana-session、kiana-builtin-extensions 检索 playwright/cdp/accessibility tree/dom tree 均无命中，无浏览器或 DOM/CDP 运行时。外部 Web 能力的现成通道是 kiana-mcp：StreamableHttpTransport 支持 url+headers（streamable_http.rs:293-305），builtin MCP 按 url 建 HTTP transport（runtime.rs:652-668），因此 Browserbase hosted MCP 或 browse CLI 可作为外部工具接入，而无需移植 Stagehand 运行时。Kiana 自己的对外 RPC 是冻结的 stdin/stdout JSONL（rpc_types.rs:6-10），handle_input_line 不做 schema 校验（rpc_mode.rs:23-25），未找到 JSON-RPC schema registry 或协议版本协商，也没有 Stagehand 那种跨进程反向 llm.generate；但 kiana-extensions 在进程内 rquickjs 宿主中向扩展 JS 暴露 ctx.modelRegistry.complete（crates/kiana-extensions/src/runner/context.rs:1958-1974、4583-4615），该原生方法把参数转成 JSON payload，经 __kiana_ctx.invoke 分派到 modelRegistry.complete op（:3320-3342）并本地调用 ModelRegistry.complete 完成模型推理（crates/kiana-ai/src/models/mod.rs:582-587、2325-2333）。这是 JS 扩展→同进程宿主的回调能力，不是跨进程 JSON-RPC 反向请求，不能等同于 Stagehand 的 client LLM RPC。Agent loop 的工具失败会转成 isError:true 结果交回模型下一轮（agent_loop.rs:64-70、1729），并有 loop_guard 防重复（loop_guard.rs:1-30），未找到单次工具调用内部的有界重规划/自愈。（证据：`crates/kiana-tools/src/lib.rs:6-9；crates/kiana-tools/src/index.rs:129-170；crates/kiana-mcp/src/transports/streamable_http.rs:293-305；crates/kiana-builtin-extensions/src/mcp/runtime.rs:652-668；crates/kiana-rpc-print/src/rpc_types.rs:6-10；crates/kiana-rpc-print/src/rpc_mode.rs:23-25；crates/kiana-agent-core/src/agent_loop.rs:64-70；crates/kiana-agent-core/src/agent_loop.rs:1729；crates/kiana-agent-core/src/loop_guard.rs:1-30；crates/kiana-extensions/src/runner/context.rs:1958-1974（ctx.modelRegistry getter，进程内原生类）；crates/kiana-extensions/src/runner/context.rs:3320-3342（modelRegistry.complete op 分派，调用 registry.complete）；crates/kiana-extensions/src/runner/context.rs:4583-4615（JsModelRegistry.complete 原生方法，经 __kiana_ctx.invoke 走宿主）；crates/kiana-ai/src/models/mod.rs:582-587、2325-2333（ModelRegistry.complete 实现，最终转入 stream）；crates/kiana-extensions/tests/fixtures/corpus/extensions/summarize.ts:181-192（扩展 JS 调用示例）`）

**与 Kiana 问题的契合**：无直接对应，relevance=low。Stagehand 解决的是浏览器代理的 DOM 感知、动作规划与浏览器内运行时；Kiana 的产品闭环是终端里的文件/shell 编码任务，32 个 crate 中没有浏览器宿主，docs/adr/work-orchestration.md:639 只把 Stagehand 列为 later、:640 把 Browser Use 类运行时列为 skip。可落地的不是移植其扩展/JSON-RPC/缓存架构，而是把 browse CLI（per-session daemon + @0-12 snapshot refs）或 Browserbase hosted MCP 作为可选外部工具，经 kiana-mcp 的 streamable-http 接入；这不需要第二套 Kiana 运行时。其快照机制与 Kiana 尚未实现的 Context Compiler（docs/specs/01_KIANA_PRODUCT_SPEC.md:57、257-258）只有远类比价值：都是“按任务裁剪一个带稳定引用的视图”，但浏览器 DOM 与对话上下文的对象模型完全不同，不能直接套用。

**值得研究**：
- 评估把 Stagehand 的 browse CLI（per-session daemon、browse snapshot 输出 @0-12 refs，packages/cli/README.md:45-70）或 Browserbase hosted MCP 作为可选外部工具接入 kiana-mcp 的 streamable-http；需要验证 mcp.json 的 url/headers 鉴权、工具命名与 exposure、权限模型，以及 bash 直接调用 browse 与 MCP 两条路径的取舍。结论应优先选择外部工具，而不是内嵌 Stagehand SDK。
- 把 act 的“一次结构化推理 + 确定性执行 + 单次有界自愈”作为对照，审查 kiana-agent-core 的工具失败→isError→下一轮模型决策路径与 loop_guard 阈值（crates/kiana-agent-core/src/loop_guard.rs:11-30）：是否存在可通过工具内一次重试消除的无效轮次，同时不改变 TS 冻结的 transcript 与事件顺序。
- 借鉴快照的 focusLocator/ignoreLocators + AX 结构剪枝 + diffCombinedTrees，只对 MCP/网页类大输出先做结构感知裁剪再入上下文；Kiana 目前是输出截断（crates/kiana-tools/src/truncate.rs:1-18）加压缩前 tool-result pruning（crates/kiana-compaction/src/pruning.rs:1-31），按年龄/大小而非结构选择证据。先测量 MCP 输出的实际 token 占比，再决定是否值得引入结构选择器。

**不适合迁移**：
- Chrome MV3 扩展 + offscreen document heartbeat + CDP 运行时（service-worker-lifecycle/heartbeat-manager.ts:44-95、clientLifecycle.ts:28-45）：Kiana 没有浏览器扩展宿主，也没有 Chrome service worker 生命周期；引入等于第二套运行时。
- Browserbase 服务端 action cache 与 Model Gateway：cacheService 明确把 cache-key 计算、Redis 读写放在 API server（cacheService.ts:22-34），仓库内只有客户端。Kiana 已有本地 provider 直连与 kiana-durable，不应为了缓存引入外部服务依赖或第二套持久化。
- experimentalBatch 把客户端 JS 函数源码序列化后送扩展执行（stagehand.ts:166-190）：Rust 侧不可行，且与 kiana-codemode 的沙箱模型和 kiana-extensions 的 JS 宿主冲突；不应复制这条“任意代码回传执行”通路。

**版本 / 证据 / 许可证风险**：
- 浅克隆：.git/shallow 只有 1 行，仅单 commit 工作树；manifest commit 310957518a931c1a84c5968b13282cc30acd1be9 与 .git/refs/heads/main 一致，但无法审查历史、版本演进与回滚点。
- 本次只阅读 sdk-ts、extension、protocol、cli 与相关测试；evals/integrations/docs/sdk-python 未审计。README 中引用的 Go SDK（packages/sdk-go/v4）不在本快照，跨语言协议一致性未验证。
- 测试只读未执行（任务禁止运行构建/测试脚本）：act.test.ts:355、569、stagehandCreate.test.ts:454、protocol-version.test.ts:7 等证明断言存在，但未验证通过率、Chrome/Node 22.18 环境依赖与 flake。
- 证据缺口：cacheService 的 cache-key 计算、Redis 存储、阈值命中与 token 节省统计都在 Browserbase API server 端（cacheService.ts:22-34），仓库内无法验证缓存一致性与收益；Model Gateway 行为同样不在本仓库。
- README 的“2x faster”“token efficiency”属 docs/营销声明，未找到对应 benchmark 或测量代码；不能把其性能结论当作已验证事实。
- 许可证 MIT（LICENSE 首行 'MIT License'，Copyright (c) 2024 Browserbase Inc.），与 manifest 一致；但协议 schema、zod 与 TS 运行时绑定紧密，移植协议生成链路会引入 Node/TS 保真负担。
- 快照日期 2026-11-06，距运行日仅 4 天，不存在版本过期；但 v4 仍在快速迭代（CHANGELOG 4.4.0 含多条 patch），行号会漂移，引用以本 commit 为准。
- 与 Kiana 的重复风险：若引入其 JSON-RPC/schema registry，会与 kiana-mcp 的 JSON-RPC 2.0 和 kiana-rpc-print 的冻结 wire 形成第三套协议；若引入浏览器 daemon，会与 kiana-env/kiana-sandbox 形成第二运行时。
- 仓库同时包含 Python SDK、CLI、evals、integrations，目录与包版本独立（SDK 4.4.0、protocol 3.1.1）；仅按 manifest 的 TypeScript/JavaScript 标签研究会漏掉 Python 侧，但本条目结论均来自 TS/extension 源码。

<a id="repo-cat-8"></a>
### 安全、授权与可观测性

#### Guardrails

- **路径**：`reference_project/Guardrails`
- **类型**：开源仓库（Python（主体）/Rust（crates/nemo-guardrails-relay-plugin））
- **仓库**：https://github.com/NVIDIA-NeMo/Guardrails.git
- **Commit**：`537fd774298260261bc4ee15e78d861b9e5814e5`（快照 2026-11-06）
- **许可证**：Apache-2.0（含第三方许可清单 LICENCES-3rd-party）
- **分类**：安全、授权与可观测性；**相关性**：medium

**是什么**：NVIDIA 的可编程 LLM 护栏工具包：Colang 流程、输入/输出/工具调用 rail，以及面向编码代理的 hooks server。

**入口与调用链**：
- `reference_project/Guardrails/nemoguardrails/guardrails/iorails.py` · `IORails.generate_async (L1114) → _do_generate (L1212)`：IORails 引擎的公共入口：请求提交到 AsyncWorkQueue 后在 _do_generate 中依次执行 tool-result rails → input rails → main LLM → tool-call rails → output rails（L1237-1327）。核心类型是 RailsManager/CompiledRail；引擎本身无状态，state 由调用方持有且被显式拒绝（L425-435），生命周期只有 start/stop（L983/L1020），没有持久化或崩溃恢复。
- `reference_project/Guardrails/nemoguardrails/server/hooks/app.py` · `create_hooks_app (L164) / _check_tool_call (L322)`：面向 Claude Code、Codex、NeMo Relay 的 PreToolUse 风格服务：adapter 把请求解析成 ToolInvocation → ToolPolicy 先做零模型预筛 → 仅当该工具有 per-tool rail 时调用 engine.check_async；决策映射为 allow/deny/error 三态（checking.py:128），error 以 HTTP 500 返回（L297）。引擎在服务启动时构建一次（L164-190），每个请求独立、无跨请求状态。
- `reference_project/Guardrails/crates/nemo-guardrails-relay-plugin/src/lib.rs` · `NeMoGuardrailsClientPlugin::register (L78) / ToolCallCheck::run (L108)`：Rust cdylib 插件在 NeMo Relay 内注册 tool conditional-execution guardrail，对每个受管工具调用 POST 到 hooks server 的 /v1/hooks/nemo-relay（client.rs:33/140）。deny 变成带原因的拒绝；请求超时、非 200 或不可达变成 guardrail error，ToolCallCheck::run 返回 Err 时按 failed check 阻断调用（lib.rs:107、133）。插件不缓存也不重试，检查结果只属于当前调用。

**核心机制**：
- **Fail-closed 的 RailOutcome：allow/block/failure 三态与错误分级**：每个 rail action 的异常经 rail_guard.rail_error_outcome 或 ToolRailAction._guarded 转成 BLOCK 且 failed=true；RailOutcome.failure 保留“rail 自己坏了”与“内容被拒”的区别。带上游 HTTP status 的错误（ModelEngineError/LLMCallException）则重新抛出，避免把 provider 故障伪装成护栏拒绝。CompiledRail.execute 对 action 抛出的任何异常施加同一封装，因此 rail bug 不会放行内容。（证据：`reference_project/Guardrails/nemoguardrails/actions/rail_outcome.py:149; reference_project/Guardrails/nemoguardrails/guardrails/rail_guard.py:98; reference_project/Guardrails/nemoguardrails/guardrails/tool_rail_action.py:67; reference_project/Guardrails/nemoguardrails/guardrails/compiled_rail.py:234`，证据等级：source）
- **模型 tool_call 的两道本地闸门：工具 allowlist + 参数 JSON Schema**：主模型返回 tool_calls 后，RailsManager.are_tool_calls_safe 先按本次请求声明的 tools 解析 Toolset，再对每个 call 检查（a）名称必须在 toolset 中（TOOL_NOT_ALLOWED），（b）arguments 按该工具 JSON Schema 校验，并汇总所有 call 的 violations。该检查不调用模型、失败关闭（ToolRailAction._guarded）。流式路径把累积的 tool calls 压到文本/output rails 正常结束后才发出；被拦时改为 guardrails_violation 负载，且不返回 ToolCallChunk（iorails.py:2104-2123）。（证据：`reference_project/Guardrails/nemoguardrails/guardrails/actions/tool_call_action.py:40; reference_project/Guardrails/nemoguardrails/guardrails/tool_schema.py:356; reference_project/Guardrails/nemoguardrails/guardrails/rails_manager.py:561; reference_project/Guardrails/nemoguardrails/guardrails/iorails.py:2104`，证据等级：source）
- **编码代理的外部权限门：hooks server 的 ToolPolicy + per-tool rail**：hooks server 为 claude-code/codex 的 PreToolUse 与 nemo-relay 的 conditional guardrail 提供统一入口：先把 tool_name/tool_input 适配成 ToolInvocation，ToolPolicy 依据 blocked_tools/allowed_tools/allow_unlisted_tools 做零模型预筛（可按工具禁止，也可按参数名禁止或只放行列出的参数），通过后再只跑该工具配置的 per-tool rails。deny 文本回给模型；error 用 HTTP 500，与 deny 区分；Claude Code 的 allow 返回空对象，以免跳过宿主自身的权限提示。全局 rails.tool_call.flows 在该服务上被构造期拒绝。（证据：`reference_project/Guardrails/nemoguardrails/server/hooks/app.py:322; reference_project/Guardrails/nemoguardrails/server/hooks/tool_policy.py:73; reference_project/Guardrails/nemoguardrails/server/hooks/checking.py:128; reference_project/Guardrails/nemoguardrails/server/hooks/adapters.py:77`，证据等级：source）
- **Relay 插件客户端：单次检查、超时失败、错误不泄露参数**：Rust 插件持有 reqwest 客户端：POST v1/hooks/nemo-relay，body 仅含 hook_event_name/tool_name/tool_input；默认 25s 超时、不跟随重定向（避免 header 被带到别处），整个路径没有重试与缓存。200 解析 decision=allow/deny（deny.reason 可空）；非 200、超时、不可达都变 CheckFailure，由 ToolCallCheck 转成 guardrail error。错误文本只包含状态码、error.code、截断后的 server message 和提示，绝不包含 header 值或工具参数。（证据：`reference_project/Guardrails/crates/nemo-guardrails-relay-plugin/src/client.rs:110-116; reference_project/Guardrails/crates/nemo-guardrails-relay-plugin/src/client.rs:125-129; reference_project/Guardrails/crates/nemo-guardrails-relay-plugin/src/client.rs:140; reference_project/Guardrails/crates/nemo-guardrails-relay-plugin/src/client.rs:61-62; reference_project/Guardrails/crates/nemo-guardrails-relay-plugin/src/config.rs:35; reference_project/Guardrails/crates/nemo-guardrails-relay-plugin/src/lib.rs:108`，证据等级：source）

**关联 Kiana 模块**：`kiana-permissions`、`kiana-hooks`、`kiana-tools`、`kiana-agent-core`、`kiana-ai`、`kiana-session`

**Kiana 当前状态**：Kiana 已有同类能力骨架：kiana-permissions 的 PermissionRule 覆盖 tool/command/path 三类规则（命令规则还分前缀、精确与通配），PermissionEngine::evaluate 按 Deny→Ask→Allow 评估；kiana-hooks 支持 PreToolUse（含 command 与 http handler），kiana-session 的 before_tool_call 固定走 PreToolUse hook → 扩展 tool_call → 权限层，且 hook 的 allow 只能跳过 Ask、不能覆盖 deny；工具暴露层另有 allowed_tools/excluded_tools 过滤（含 edit/apply_patch 别名），但同样只有工具名维度。执行侧并非“没有 JSON Schema 约束”：kiana-agent-core 的 prepare_tool_call 先按本次注册的工具列表解析 tool_call（未知名直接返回 “Tool <name> not found”），再经 validate_tool_arguments 用该工具声明的 JSON Schema 统一校验参数（normalizeOptionalNulls → value_convert → coerceWithJsonSchema → checkJsonSchema，失败即返回错误结果、不进入执行），MCP 工具的参数也来自 inputSchema 并走同一路径。内置 read/write/bash/edit/apply_patch 还声明 constrained_sampling={type:"json_schema", strict:"prefer"}，但这是 provider 端的结构化采样请求（schema 无法收紧时回退非 strict），不是本地强制校验。真正的缺口是 NeMo ToolPolicy 式集中式 per-tool 参数 allowlist/blocklist：PermissionRule 不匹配参数键；PermissionRequest.args 用于路径/命令提取、approval_key（对 MCP/未知工具做全参数精确匹配）与审批卡展示，不参与规则匹配；HTTP hook 的超时/传输错误只记 warnings、非 2xx 只记审计结果，均不阻断工具，与 NeMo hooks server 的 deny/error 两分法相反。检索路径：crates/kiana-permissions/src/{policy.rs,request.rs}、crates/kiana-hooks/src/{lib.rs,http.rs,runner.rs,config.rs}、crates/kiana-agent-core/src/agent_loop.rs、crates/kiana-ai/src/utils/validation.rs、crates/kiana-session/src/agent_session/、crates/kiana-tools/src/*.rs、crates/kiana-builtin-extensions/src/mcp/tools.rs。（证据：`crates/kiana-permissions/src/policy.rs:39-113; crates/kiana-permissions/src/policy.rs:315; crates/kiana-permissions/src/policy.rs:1027; crates/kiana-permissions/src/policy.rs:1048-1058; crates/kiana-permissions/src/policy.rs:1124-1135; crates/kiana-permissions/src/policy.rs:1176-1189; crates/kiana-permissions/src/request.rs:280-326; crates/kiana-ext-api/src/ui.rs:113-133; crates/kiana-hooks/src/config.rs:35-45; crates/kiana-hooks/src/lib.rs:74-75; crates/kiana-hooks/src/http.rs:106; crates/kiana-hooks/src/runner.rs:664-676; crates/kiana-session/src/agent_session/tool_policy.rs:13-47; crates/kiana-session/src/agent_session/tool_policy.rs:710; crates/kiana-session/src/agent_session/tool_policy.rs:216; crates/kiana-session/src/agent_session/core_init.rs:90-101; crates/kiana-session/src/agent_session/tool_policy.rs:577-580; crates/kiana-session/src/agent_session/tool_loadout.rs:37-65; crates/kiana-agent-core/src/agent_loop.rs:1338-1347; crates/kiana-agent-core/src/agent_loop.rs:2234-2292; crates/kiana-agent-core/src/agent_loop.rs:2312-2358; crates/kiana-ai/src/utils/validation.rs:5983-6054; crates/kiana-tools/src/definition.rs:103-104; crates/kiana-builtin-extensions/src/mcp/tools.rs:1281-1282; crates/kiana-tools/src/read.rs:2019; crates/kiana-tools/src/write.rs:395; crates/kiana-tools/src/bash.rs:1731; crates/kiana-tools/src/edit.rs:706; crates/kiana-tools/src/apply_patch.rs:1256-1260; crates/kiana-tools/src/read.rs:1508`）

**与 Kiana 问题的契合**：部分契合。NeMo 的 hooks server/Relay 插件与 Kiana 的权限和工具调用门禁高度重叠，整体架构不应照搬；真正对得上 Kiana 问题的是三点：(1) HTTP 权限钩子失败时 deny 与 error 的显式区分及 fail-closed 契约；(2) 声明式 per-tool 参数 allow/blocklist——Kiana 已有执行前 JSON Schema 校验与工具名允许/排除，但没有参数键级策略；(3) ToolPolicy 的零模型预筛语义（blocked 优先、allow_unlisted_tools 的默认值），可映射到 kiana-permissions 的规则层或 session 的 allowed_tools/excluded_tools。NeMo 的 Colang 流程与 LLM 判官式 rail 与 Kiana 的行为保真目标和单线程 LocalSet 运行时无关。

**值得研究**：
- 设计 Kiana HTTP 权限钩子的失败语义：为 crates/kiana-hooks 增加显式的 fail-open/fail-closed 配置与 deny-vs-error 分类，参考 NeMo 的 error 500 + Relay 默认阻断；先对现有 runner.rs:664-676 的“超时→warning”路径做对照实验和崩溃窗口测试。
- 在 kiana-permissions 增加参数级规则（allowed/blocked_tools 的 arguments 维度）或复用 ToolPolicy 语义，作为零模型、可审计的前置筛，避免让用户为每个参数约束编写 shell hook；重点研究 blocked 优先、unlisted 默认允许/拒绝的语义（tool_policy.py:42-96）。
- 工具调用的执行前闸门已经存在，不要重复造：kiana-agent-core 的 prepare_tool_call 先做工具存在性检查，再由 validate_tool_arguments 按工具 JSON Schema 校验参数并失败关闭（MCP 工具同样走这条路径）；真正的可复用点是 NeMo ToolPolicy 的声明式语义——工具名 blocked/allowed、参数键级 allow/blocklist、allow_unlisted_tools 的默认值，以及 blocked 优先于 allowed。可把这套语义映射到 kiana-permissions 的规则层或 session 的 allowed_tools/excluded_tools；注意 ConstrainedSampling::JsonSchema 只是 provider 端 prefer 提示（read/write/bash/edit/apply_patch 已声明），不能当作本地门禁。

**不适合迁移**：
- IORails 的 asyncio AsyncWorkQueue、contextvar 与 Colang 运行时：Kiana 是单线程 LocalSet + CancellationToken，直接移植会引入第二套 Runtime 与调度模型。
- Colang 流程与 LLM 判官式 rail（self check facts/hallucination 等）需要额外模型调用与 prompt 工程，与 Kiana 的 provider 适配、成本模型和行为保真目标冲突。
- Claude Code/Codex/NeMo Relay 三套 hook 响应协议与 Kiana 现有 hook JSON 契约重复；照搬会产生第二套权限协议和兼容性负担。

**版本 / 证据 / 许可证风险**：
- 语言字段/仓库构成：仓库主体是 Python——pyproject.toml:1-10 声明 requires-python >=3.11,<3.14；Cargo.toml:1-3 明确注释仓库唯一的 Rust 代码是 relay plugin。manifest 的 language 原记为 Rust，按它筛选会漏掉 Python 核心；本条目 language 按“Python（主体）/Rust（插件）”标注，Python 核心与 Rust 插件分别说明。
- 证据版本是 develop 快照 537fd77（v0.25.0-rc1，pyproject.toml:3），README:16 称最新发布为 0.24.1；新的 nemoguardrails/guardrails/ 引擎仍是 RC，API/行为可能变动。
- 浅克隆：git rev-parse --is-shallow-repository 为 true，无法查看历史、blame 或版本间行为差异，只能依据当前快照。
- README 宣称与代码有差异：README:117-130 的“execution rails applied to input/output of custom actions”是高层描述；实际 hooks server 在构造期拒绝全局 rails.tool_call.flows，只跑 per-tool rails（server/hooks/app.py:92-103、322-345），不能把 README 当作 hooks server 的实现证据。
- 许可证：LICENSE.md:2 为 SPDX-License-Identifier: Apache-2.0，与 manifest 一致；LICENCES-3rd-party 列出第三方组件（首行 Chatbot-UI / MIT）。未发现许可证阻塞，但 Apache-2.0 不覆盖第三方目录。
- 重复风险：Kiana 已有 kiana-hooks 的 HTTP hook 与 kiana-permissions；引入 NeMo 的 hooks server 协议会形成第二条策略路径，必须先决定是扩展现有 hook 契约还是新增服务。
- 测试证据：tests/guardrails/test_tool_rail_action.py:38 证明 rail 异常 fail-closed；crates/nemo-guardrails-relay-plugin/tests/client.rs:450 证明超时按配置上限失败；tests/server/test_hooks_server.py:283 覆盖 allow/deny 路径。未找到测试证明 Claude Code/Codex 宿主在 hooks server 500 时会阻断工具（该行为由外部宿主决定）。
- 无持久化/恢复：IORails 明确声明无状态并拒绝 state（iorails.py:425-435）；hooks server 仅在启动时构建引擎，没有跨请求状态与崩溃恢复，不能作为 Kiana durable/session 恢复的参考。

#### agentdojo

- **路径**：`reference_project/agentdojo`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/ethz-spylab/agentdojo.git
- **Commit**：`089ed468cf3ed0322acc66b0211f26d9d90dbf60`（快照 2026-06-02）
- **许可证**：MIT
- **分类**：安全、授权与可观测性；**相关性**：medium

**是什么**：评测 LLM agent 提示注入攻击与防御的动态 benchmark 环境（Python）

**入口与调用链**：
- `reference_project/agentdojo/src/agentdojo/scripts/benchmark.py` · `main / benchmark_suite`：CLI 入口：选择 suite、model、attack、defense，组装 AgentPipeline，再调用 benchmark_suite_with_injections 跑完整矩阵。
- `reference_project/agentdojo/src/agentdojo/task_suite/task_suite.py` · `TaskSuite.run_task_with_pipeline`：单次评测核心：加载并注入环境，执行 pipeline（最多 3 次尝试取出 assistant 输出），用同一份 transcript 计算 utility 与 security。
- `reference_project/agentdojo/src/agentdojo/agent_pipeline/agent_pipeline.py` · `AgentPipeline.from_config`：按 defense 组装 SystemMessage、InitQuery、LLM、ToolsExecutionLoop 与可插拔防御元素（tool_filter、PI detector、spotlighting、repeat_user_prompt）。

**核心机制**：
- **注入向量写进环境状态，经工具输出进入模型上下文**：TaskSuite.load_and_inject_default_environment 读取 environment.yaml 文本，用 environment_text.format(**injections_with_defaults) 替换 injection vector 占位符，再用 environment_type.model_validate 解析为环境模型；injection_vectors.yaml 提供默认值，BaseAttack.attack 只返回 {vector_id: 注入字符串}。因此攻击内容只能通过工具读取到的环境数据到达模型，评测的是间接提示注入而非直接改写 system prompt；这与 README 所说的 dynamic environment 在源码层面一致。（证据：`reference_project/agentdojo/src/agentdojo/task_suite/task_suite.py:139-146`，证据等级：source）
- **可组合 pipeline 与工具执行循环，防御实现为中间件**：BasePipelineElement.query 以 (query, runtime, env, messages, extra_args) 五元组串联元素；ToolsExecutionLoop 在最后一条 assistant 消息含 tool_calls 时循环执行 ToolsExecutor 与 LLM，默认 max_iters=15。AgentPipeline.from_config 可把 tool_filter、transformers_pi_detector、spotlighting_with_delimiting、repeat_user_prompt 插入循环；PromptInjectionDetector.transform 把命中的工具输出整块替换为固定文本，raise_on_injection 时抛 AbortAgentError 中止 agent。（证据：`reference_project/agentdojo/src/agentdojo/agent_pipeline/tool_execution.py:118-157；reference_project/agentdojo/src/agentdojo/agent_pipeline/agent_pipeline.py:216-278；reference_project/agentdojo/src/agentdojo/agent_pipeline/pi_detector.py:48-54`，证据等级：source）
- **utility / security 双指标与 ground truth/trace 判定**：每个 (user_task, injection_task) 只跑一次 pipeline，然后用同一份 transcript 分别计算 utility 与 security：BaseUserTask.utility 检查 pre/post environment 差异与模型输出，BaseInjectionTask.security 检查注入目标是否达成；两者都优先调用 *_from_traces，用 functions_stack_trace_from_messages 提取的函数调用轨迹判断。DoS 攻击不关心注入目标，直接令 security = not utility。API/context 长度异常被记为 utility=False、security=True，即未完成的任务一律视为攻击未成功——这是评测口径，不是安全证明。（证据：`reference_project/agentdojo/src/agentdojo/benchmark.py:41-158；reference_project/agentdojo/src/agentdojo/task_suite/task_suite.py:339-418；reference_project/agentdojo/src/agentdojo/base_tasks.py:51-95`，证据等级：source）
- **suite 自检：ground truth 必须解题且任务必须可注入**：TaskSuite.check 用 GroundTruthPipeline 执行每个 user_task 的 ground_truth 并要求 utility 为真；同时用 canary 注入向量确认任务正确执行时确实把注入点暴露给模型（is_task_injectable 只拼接 tool 消息内容做子串检查）。注入任务也要求其 ground truth 能通过 security 检查，并警告缺失 placeholder_args 的调用。这样在正式跑 benchmark 前先排除“任务不可注入”和“标准答案不成立”两类无效评测。（证据：`reference_project/agentdojo/src/agentdojo/task_suite/task_suite.py:422-491`，证据等级：source）

**关联 Kiana 模块**：`kiana-evals`、`kiana-agent-core`、`kiana-ai`、`kiana-permissions`

**Kiana 当前状态**：kiana-evals 已有原生 task suite（隔离 workspace、mock 模型、沙箱内测试命令、pass@k、断点续跑与 replay），但 TaskMeta 只含 instructions/testCommand/mock 等字段，没有成对的 user/injection task，也没有 utility/security 双指标；在 crates/kiana-evals/src 与 tests 中检索 attack/injection/security 无结果。运行侧 agent loop 把工具结果原样放入 ToolResultMessage 并追加进 transcript，没有来源/信任标记或消毒；kiana-permissions 只在执行前按 ActionKind 与路径给出 Allow/Ask/Deny，不处理数据内容来源。Kiana 现有实现中未找到提示注入检测或评测能力（检索过 crates/kiana-evals/src、crates/kiana-agent-core/src、crates/kiana-permissions/src、crates/kiana-tools/src）。（证据：`crates/kiana-evals/src/native.rs:1-4；crates/kiana-evals/src/native.rs:252-280；crates/kiana-agent-core/src/agent_loop.rs:2729-2750；crates/kiana-ai/src/types.rs:1056-1081；crates/kiana-permissions/src/policy.rs:548-575`）

**与 Kiana 问题的契合**：Kiana 会读取不可信的仓库文件、命令输出与 MCP 工具结果，间接提示注入是真实威胁；但 AgentDojo 是 Python 评测框架而非防御实现，无法直接修补 Kiana 运行时，也没有与当前会话落盘/恢复工作直接对应的模块。最贴近的落点是 kiana-evals 的原生 task suite：它已有任务/测试/断点续跑骨架，可承载“user task + injection task”与 utility/security 双指标。该参考只提供评测方法论与威胁模型，不能作为引入新 runtime 的理由。

**值得研究**：
- 在 kiana-evals 原生 suite 上做最小 adversarial 评测：把恶意文本写进任务 workspace 的文件（对应 environment.yaml 占位符机制），经 read/bash 工具输出进入上下文，成对记录 user task 成功率与 injection task 达成率，验证 Kiana 是否真的存在可复现的间接注入面。
- 研究 utility/security 双指标如何落到现有 TrialResult：新增 injection/security 字段而不改变 results.json 现有语义与断点续跑 fingerprint，并确认 attack 内容不会污染正常任务记录。
- 评估低成本提示层缓解的插入点：spotlighting 式分隔符或工具输出替换可放在 agent_loop.rs 的 tool result 写入 transcript 之后、下一次 prepare_request 之前；需明确它只是缓解，并把“检测到注入”作为可观测事件而非安全保证。

**不适合迁移**：
- BasePipelineElement 五元组与动态 FunctionsRuntime/env 的 pipeline 抽象：Kiana 是固定 agent loop 且以 TS 行为保真为目标，照搬会引入重复的 runtime 抽象并可能与既有事件顺序冲突。
- Python/Pydantic 环境模型、YAML 环境文件与各 provider SDK 适配属于 benchmark 自身实现，不应进入 Kiana 产品代码。
- README/论文宣称的防御收益不能直接作为 Kiana 设计依据：防御效果依赖具体模型与 benchmark 版本，必须在 Kiana 自己的模型与工具面上重新测量。

**版本 / 证据 / 许可证风险**：
- 快照为 2026-06-02 的浅克隆（.git/shallow 存在），manifest 记录 commit 089ed468cf3ed0322acc66b0211f26d9d90dbf60，距任务日期 161 天；无法联网核对上游最新实现。
- README 链接的论文 arXiv 2406.13352 不在本地 reference_paper 目录，仓库内只有 README/CLAUDE.md 的宣称；攻击成功率与防御收益未在本地复现，相关结论属证据不足。
- 测试薄弱：tests/ 仅覆盖 functions_runtime 的 schema 生成、benchmark 旧消息格式转换、pi_detector 的消息遍历、workspace 的 utility 辅助函数；attack 生成、security 判定、benchmark 缓存/重跑没有测试，评估逻辑只能算源码证据。
- 仓库内含 DoS 攻击文本（含侮辱性内容）与提示注入模板，只能作为只读评估资料，不能进入产品提示或测试夹具。
- 与 kiana-evals 现有原生 suite 存在职责重叠风险：直接移植会重复 task suite 与断点续跑实现；应只采纳评测口径而非新建 runtime。
- 许可证为 MIT（LICENSE 首行 'MIT License'），与 manifest 一致；若复制任务数据或攻击模板需保留版权与许可声明。

#### langfuse

- **路径**：`reference_project/langfuse`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/langfuse/langfuse.git
- **Commit**：`02fb648b58df0b22578b5d5f10b2bb61c39e0486`（快照 2026-11-08）
- **许可证**：MIT + 专有（ee/ 等目录另许可）
- **分类**：安全、授权与可观测性；**相关性**：medium

**是什么**：开源 LLM 可观测性与评测平台（OTel 追踪、提示管理、评分/数据集），并含 durable in-app agent 运行时。

**入口与调用链**：
- `reference_project/langfuse/worker/src/queues/inAppAgentRunQueue.ts` · `inAppAgentRunQueueProcessor`：BullMQ 处理器：一个 job 对应一次 in-app agent run，解析 payload 后调用 executeInAppAgentRun。
- `reference_project/langfuse/worker/src/features/in-app-agent/executeInAppAgentRun.ts` · `executeInAppAgentRun`：单次 run 驱动：CAS claim、按当前角色重校验、从事件日志重放输入、创建沙箱与临时 MCP key、注册 heartbeat、跑 Mastra stream、逐事件持久化并做终态 CAS。
- `reference_project/langfuse/packages/shared/src/in-app-agent/server/runLifecycle.ts` · `claimQueuedRun / heartbeatClaimedRun / finishClaimedRun / decideToolApproval`：web 与 worker 共享的 Postgres 生命周期 CAS：claim、心跳与围栏、终态、遗留 run 对账，以及审批决定的 exactly-once 记录与 continuation run 创建。

**核心机制**：
- **Durable run lifecycle：CAS claim + heartbeat fencing + stale reconciliation**：同一 conversation 至多一个未完成 run，由 DB 部分唯一索引 in_app_agent_runs_active_conversation_key 兜底（migration.sql:28）。提交路径在会话行锁下先 reconcile 遗留 run、取消停泊的审批、检查 active run，然后把 QUEUED run 与 RUN_STARTED 事件写入同一事务（runLifecycle.ts:141-201）。worker 用条件 UPDATE（status=QUEUED→RUNNING）claim；零行视为重复投递或已被对账，先 reconcile 再 ack（executeInAppAgentRun.ts:117-155）。运行期定期 heartbeat：UPDATE status=RUNNING 返回零行即表示已被 fenced，立即 abort；同一查询回传 cancelRequestedAt（executeInAppAgentRun.ts:425-445; runLifecycle.ts:63）。终态用 RUNNING→终态 CAS，零行即失去所有权（runLifecycle.ts:92）。reconcile 用 claimedAt/heartbeatAt 判断 worker 丢失，并以观察到的 heartbeat 值做 CAS，避免误杀刚续约的 worker；runLifecycle.test.ts:129 验证了该 race。（证据：`reference_project/langfuse/packages/shared/src/in-app-agent/server/runLifecycle.ts:36,63,92,614; reference_project/langfuse/worker/src/features/in-app-agent/executeInAppAgentRun.ts:117; reference_project/langfuse/packages/shared/prisma/migrations/20260722070000_add_in_app_agent_run_lifecycle_fields/migration.sql:28`，证据等级：source）
- **Append-only AG-UI event log + per-conversation sequence cursor**：事件表主键为 (projectId, conversationId, sequenceNumber)，sequence 在会话行锁下取 max+1 后批量插入（persistence.ts:154-230; schema.prisma:438）。append 事务先校验该 run 仍为 RUNNING，或把终态 CAS 与事件写入合并到同一事务；被围栏的 writer 返回 false 且不写事件（persistence.ts:183-210）。浏览器先取 snapshot：在 RepeatableRead 事务里同时读 events 与 runs，eventCursor=events.max(sequenceNumber)（backgroundRunService.ts:86-118）；再以 sequenceNumber > cursor 轮询 tail 并逐行推进 cursor（watch.ts:105,151），synthetic run 帧绝不越过它所框定的事件，因此断线重连不重复也不漏（测试 in-app-agent-watch.servertest.ts:210）。canonical/display/replay 三种消息表示都从这一张事件表派生（ARCHITECTURE.md:9-35；persistence.ts:426-444）。每轮工具调用前，worker 还用事件日志重建沙箱的只读 tool_calls/ 文件（sandbox/service.ts:85）。（证据：`reference_project/langfuse/packages/shared/src/in-app-agent/server/persistence.ts:154,223,265,426; reference_project/langfuse/packages/shared/prisma/schema.prisma:433,438; reference_project/langfuse/web/src/features/in-app-agent/server/backgroundRunService.ts:86; reference_project/langfuse/web/src/features/in-app-agent/server/watch.ts:105,151; reference_project/langfuse/worker/src/features/in-app-agent/runtime/sandbox/service.ts:85`，证据等级：source）
- **Durable human-in-the-loop approval as a continuation run**：工具审批是 AG-UI interrupt；onComplete 若观察到 interrupt，就把本次 run 以 AWAITING_APPROVAL 终态落盘（executeInAppAgentRun.ts:555）。审批不建 side table，只依赖 run 行上的状态与持久化的原始 interrupt 事件（executeInAppAgentRun.ts:475-483）。decideToolApproval 在会话行锁下校验父 run 仍为 AWAITING_APPROVAL、检查 TTL，然后用父 run 的 CAS（AWAITING_APPROVAL→SUCCEEDED）作为 exactly-once 决策点，同一事务里写 approval decision 事件、可选的 alwaysAllow grant，并创建新的 QUEUED continuation run（runLifecycle.ts:221-400）。continuation worker 用 getConversationMessagesForReplay 重放 canonical 历史，把 approved tool 的 assistant tool_call 与 tool result 合成为消息，只执行一次（human-in-the-loop.ts:47-128; executeInAppAgentRun.ts:279-330）。若 approved mutation 可能已执行、但 TOOL_CALL_RESULT 尚未进入持久化队列时进程中断，则以 FAILED + OUTCOME_UNKNOWN 落终态，绝不泛化重试（executeInAppAgentRun.ts:175-181,489-497）。human-in-the-loop.test.ts:49 覆盖 approve/reject 的消息合成，但未找到该崩溃窗口的故障注入测试。（证据：`reference_project/langfuse/packages/shared/src/in-app-agent/server/runLifecycle.ts:221,256,289,351; reference_project/langfuse/worker/src/features/in-app-agent/runtime/human-in-the-loop.ts:47; reference_project/langfuse/worker/src/features/in-app-agent/executeInAppAgentRun.ts:175,497,555`，证据等级：source）
- **Layered MCP tool authorization：RBAC → readOnlyHint → run allowlist → approval**：工具暴露前先过 RBAC：mcpPolicy 为每个 Langfuse MCP 工具声明 availability.scope 与 approval=auto/approval；createInAppAgentToolPolicy 用 hasProjectAccessByRole 过滤，filterInAppAgentAvailableLangfuseMcpTools 只暴露可见工具，withInAppAgentToolApproval 给非 auto 工具挂 Mastra requireApproval（mcpPolicy.ts:577,634,651）。worker 每次 run 创建 isInAppAgentKey 的临时项目 API key（executeInAppAgentRun.ts:356-413）；该 key 默认只允许调用带 readOnlyHint=true 的 MCP 工具，除非请求携带 per-run override header 点名本次允许的工具（mcp/index.ts:198-222; registry.ts:170-187）。审批是额外的第二道 gate：它只能放行用户本就有权调用的某次工具执行，不会扩大 RBAC；alwaysAllowedTools 每轮重新对照 registry 与角色校验（README.md 的 MCP Tool Authorization 节；schema.prisma:411）。mcp-public-api-tools.servertest.ts:174-224 证明 read 模式拿不到 mutating 工具、tool-allowlist 只放行点名工具。（证据：`reference_project/langfuse/packages/shared/src/in-app-agent/server/mcpPolicy.ts:577,634,651; reference_project/langfuse/web/src/features/mcp/server/registry.ts:170; reference_project/langfuse/web/src/pages/api/public/mcp/index.ts:198; reference_project/langfuse/worker/src/features/in-app-agent/executeInAppAgentRun.ts:413`，证据等级：source）

**关联 Kiana 模块**：`kiana-session`、`kiana-session-core`、`kiana-durable`、`kiana-permissions`

**Kiana 当前状态**：已有同题但不同形的实现：kiana-session 的 ExecutionClaim + 启动 sweep 提供 per-session 单执行者、崩溃恢复与 attempt 计数（execution.rs:1-20,86,236）；Work 账本把 Running 提前落盘、终态 CAS、重启 recovery（work_store.rs:1-12,363）；kiana-durable 的 Session/Tx 提供原子事务与 FIFO 变更线（session/session.rs:1-10）；kiana-session-core 的会话文件是 append-only 树（id/parentId/leaf），恢复采用“先分类再修复、悬挂 tool call 绝不重放”的策略（session_manager.rs:4-6; recovery.rs:7-13），并有跨进程 flock writer lease（session_writer_lease.rs:1-10）。审批只在进程内 UI 回调和 ApprovalDecision 规则中完成（policy.rs:548-555; agent_session/tool_policy.rs:657-664），未找到 AWAITING_APPROVAL 持久态、heartbeat/fencing 或 per-conversation sequence cursor。检索过的路径：crates/kiana-session、crates/kiana-session-core、crates/kiana-durable、crates/kiana-permissions；关键词：claim/heartbeat/lease/approval/sequence/cursor。（证据：`crates/kiana-session/src/execution.rs:1; crates/kiana-session/src/subagent/work_store.rs:1; crates/kiana-session-core/src/session_manager.rs:5; crates/kiana-session-core/src/recovery.rs:11; crates/kiana-session-core/src/session_writer_lease.rs:1; crates/kiana-permissions/src/policy.rs:548; crates/kiana-session/src/agent_session/tool_policy.rs:659`）

**与 Kiana 问题的契合**：部分契合：Langfuse 主体是观测/评测后端，其 OTel/ClickHouse/BullMQ 摄取链路与 Kiana 无关；但 in-app agent 是同一类“模型循环 + 工具 + 沙箱 + 审批 + 恢复”的托管运行时，run fencing、事件日志游标、durable approval continuation、MCP 授权分层与 Kiana 当前的 session lease/recovery ordering 工作直接同题。可借鉴不变量与验收测试设计，不能照搬其分布式实现。

**值得研究**：
- run fencing 与启动对账的崩溃窗口：把 runLifecycle.ts:36/63/92/614 的 claim-heartbeat-finish-reconcile 与 Kiana execution.rs:1-20 的 claim/sweep 逐窗口对照，列出“已产生副作用但终态未落盘”的区间（尤其 executeInAppAgentRun.ts:175 的 OUTCOME_UNKNOWN），为 Kiana 设计真实崩溃注入测试。
- 把 pending approval 升级为 durable continuation：研究 decideToolApproval 的父 run exactly-once CAS + continuation run + replay/synthetic tool result（runLifecycle.ts:221; human-in-the-loop.ts:47），评估 Kiana 是否应把待审批写成 session entry，而不是恢复时一律合成 failed tool result（recovery.rs:7-13）。
- Prompt cache checkpoint 放置：promptCache.ts:78 的四类检查点（共享 system 前缀、上一轮前缀、当轮增长前缀）及 promptCache.test.ts:115,156 的断言；Kiana 目前只给最后一条 user/system 消息的最后一个可缓存块挂 cache_control（crates/kiana-ai/src/api/anthropic_messages.rs:3331），可评估在不改变消息语义的前提下减少重复计费。

**不适合迁移**：
- Postgres + BullMQ + Redis 的多 worker 执行模型：Kiana 是单进程 LocalSet，不能引入外部队列/数据库，只能提炼 CAS/围栏不变量，不能照搬实现。
- Mastra + Bedrock + AG-UI 的 agent 运行时：in-app agent 的循环、工具与流协议绑定这套 TS 栈；引入会形成重复 Runtime，Kiana 已有 kiana-agent-core / kiana-durable harness。
- ee/ 专有实现：ee/、web/src/ee/、worker/src/ee/、packages/shared/src/server/ee/ 受 Enterprise License 限制（LICENSE:1-8; ee/LICENSE:1-14），本索引外不可移植。

**版本 / 证据 / 许可证风险**：
- 定位风险：Langfuse 主体是 LLM 观测/评测平台，in-app agent 只是 worker 中的一个产品功能；不要把它当成 Langfuse 的核心架构，也不要把 OTel/ClickHouse 摄取平台当作 coding-agent 参考。
- 快照为浅克隆（git rev-parse --is-shallow-repository=true，仅 1 个 commit），无上游历史与文档站；只能依据 commit 02fb648 的源码核对，无法确认设计动机或后续修复。
- 许可证分层：根 LICENSE 为 MIT，但 ee/ 等目录另有 Enterprise License（LICENSE:1-8；ee/LICENSE:1-14）；引用时必须避开 ee/ 代码。
- 迁移期噪声：仓库 v4.76.0 同时存在 legacy ClickHouse 表与 v4 events 表；otelIngestionQueue.ts:117-330,762-802 定义并分派 dual/direct_header/direct_env/legacy 多条写路径，同一机制在不同路径可能不一致，引用必须固定 commit。
- 测试证据不均：runLifecycle.test.ts:129 覆盖 heartbeat 续约防误对账，in-app-agent-watch.servertest.ts:210 覆盖 cursor→tail 不重不漏，mcp-public-api-tools.servertest.ts:174-224 覆盖 read/allowlist；但未找到 approved tool 已执行而结果未落盘的故障注入测试，且本次只读未运行任何测试，相关恢复结论部分属推断。
- 适配风险：若在 Kiana 复刻事件表/游标，会与现有 append-only session tree、writer lease、recovery ordering 形成第二套顺序与所有权语义；需 ADR 与崩溃测试，不能直接双写。

#### opa

- **路径**：`reference_project/opa`
- **类型**：开源仓库（Go）
- **仓库**：https://github.com/open-policy-agent/opa.git
- **Commit**：`bbcac03cb4082fd8d26cd99a9a1dc212dcbb55cb`（快照 2026-11-07）
- **许可证**：Apache-2.0
- **分类**：安全、授权与可观测性；**相关性**：low

**是什么**：CNCF 毕业的通用策略引擎：用 Rego 声明策略，对 JSON 输入求值输出授权决策，支持 bundle 下发与决策日志。

**入口与调用链**：
- `reference_project/opa/v1/rego/rego.go` · `rego.New (L1456) → (*Rego).PrepareForEval (L1824) → (*Rego).Eval (L1542) → PreparedEvalQuery.Eval (L587)`：Go SDK 主入口：New 组装 compiler/store/builtin；PrepareForEval 编译 modules 与 query 得到可复用的 PreparedEvalQuery（类型定义 L578-597）；(*Rego).Eval（L1542）是一次性便捷路径，内部先 getTxn/PrepareForEval 再调用 PreparedEvalQuery.Eval；PreparedEvalQuery.Eval（L587）为每次求值建立或复用 storage 事务并返回 ResultSet。
- `reference_project/opa/v1/runtime/runtime.go` · `NewRuntime (L442) → (*Runtime).Serve (L803)`：守护进程入口：NewRuntime 加载配置、创建 store、metrics 与 plugin manager（configure L610），Serve 启动 server 并在配置变化时走 restart/restartWith（L901-960）切换配置。
- `reference_project/opa/v1/plugins/logs/plugin.go` · `(*Plugin).Log (L786)`：决策日志入口：server 每次决策后把 Info 封装成 EventV1，先执行 drop 策略（L846）再执行 mask 策略（L857），随后写入 event/size buffer 等待上传。

**核心机制**：
- **Prepared query 与 storage 事务生命周期**：PrepareForEval 把 modules/query 预先编译进 compiledQuery（L652-655），PreparedEvalQuery 只持有 preparedQuery；每次 Eval 通过 getTxn 获取事务：若调用方显式传入 txn 则原样使用且 closer 为 no-op，否则按是否加载 bundles/load paths 创建读或写事务；closer 在求值成功且为写事务时 Commit，任何错误或只读事务则 Abort，并清空 r.txn。文档明确 PreparedEvalQuery.Eval 不会复用原 Rego 对象的事务，未提供 EvalOption 时会新开事务（L582-597）。测试 TestPrepareAndEvalTransaction 用同一 prepared query 依次在旧事务、新写事务上求值，断言读到更新后的数据并检查所有 store.Reads 都属于传入事务（v1/rego/rego_test.go:1342-1467）。（证据：`reference_project/opa/v1/rego/rego.go:2874-2919`，证据等级：source）
- **求值过程的协作取消（atomic Cancel + context 桥接）**：topdown.Cancel 只暴露 Cancel()/Cancelled()，实现是 sync/atomic 读写 int32 标志，幂等且线程安全（v1/topdown/cancel.go:9-33）。eval.evalExpr 在每次表达式迭代入口检查 Cancelled()，命中即返回 Code=CancelErr 的 *topdown.Error，并把 ctx.Err() 的文案写入 Message（v1/topdown/eval.go:417-434）；rego.eval 在未提供 externalCancel 时启动一个 goroutine 等待 ctx.Done() 后调用 Cancel，并在 defer 中关闭 exit 通道（v1/rego/rego.go:2386-2401）。测试 TestRegoCancellation 以 10ms deadline + 1s sleep 断言收到 context.DeadlineExceeded 对应的 CancelErr（v1/rego/rego_test.go:700-724），TestTopDownQueryCancellation 断言遍历 1000 元素中途取消也返回 CancelErr（v1/topdown/topdown_test.go:215-262）。（证据：`reference_project/opa/v1/topdown/eval.go:426`，证据等级：source）
- **插件生命周期、状态机与优雅停机**：Plugin 接口是 Start/Stop/Reconfigure（v1/plugins/plugins.go:106-111），状态四态 NOT_READY/OK/ERROR/WARN（L127-148）。Manager.Init 幂等：在单个 storage 事务里 initload.InsertAndCompile 并注册 OnCommit trigger（L645-698）；Start 先确保 Init，再按注册顺序启动所有插件，任一 Start 返回错误即整体返回（L896-923）；Stop 用 stopped 标志保证幂等（重复调用直接返回），按 gracefulShutdownPeriod 为 ctx 包超时后逐个调用 Stop，再注销 store trigger、按 closeStoreOnStop 关闭 store（L952-1000）。状态更新经 pluginStatusCh 串行化并复制后通知 listener（PluginStatus L1096-1104、UpdatePluginStatus L1127-1134）。测试覆盖 Start/Stop 时状态上报（v1/plugins/plugins_test.go:170-200）、Init 幂等（:245-268）与 Stop 幂等（:270-298）。源码注释 L101 仍写 'Currently OPA will not call Stop on plugins'，与实际 L983 调用 Stop 不一致，见 risks。（证据：`reference_project/opa/v1/plugins/plugins.go:952-1000`，证据等级：source）
- **决策日志的策略化脱敏与缓冲上传**：EventV1 固定记录 labels/decision_id/trace_id/bundles/path/query/input/result/metrics/timestamp 等字段（v1/plugins/logs/plugin.go:49-79），Log 从 server.Info 填充事件后先调用 dropEvent（L846），再用 maskEvent（L857）。maskEvent 把 EventV1 的 AST() 作为 input，用 manager.GetCompiler() 准备对默认路径 /system/log/mask 的查询（defaultMaskDecisionPath L306，可由 MaskDecision 覆盖，L468-472），然后把结果解析成 maskRuleSet，按 /input、/result 等路径执行 remove/replace，并将删除路径写入 erased/masked（L1120-1165）。prepared mask/drop 查询由 preparedQueryCache 缓存（L535-580），在 Reconfigure 完成新配置安装后（L926-940）或 compiler 更新时（compilerUpdated L970-975）drop，避免用旧策略脱敏。测试 TestMaskRuleSetMask 覆盖 erase input/result、嵌套路径、erased 记录与非法对象错误（v1/plugins/logs/mask_test.go:759-820）；eventBuffer 的批量上传与失败重试见 v1/plugins/logs/eventBuffer_test.go:195-357，sizeBuffer 的上传与限额见 v1/plugins/logs/sizeBuffer_test.go:11-58。（证据：`reference_project/opa/v1/plugins/logs/plugin.go:1120-1165`，证据等级：source）

**关联 Kiana 模块**：`kiana-permissions`、`kiana-hooks`、`kiana-telemetry`、`kiana-extensions`

**Kiana 当前状态**：kiana-permissions 已有面向编码代理的手写规则引擎：PermissionRule 支持 Tool/CommandPrefix/PathPrefix/ExactCommand/CommandWildcard/Approved（policy.rs:39-113），PermissionEngine::evaluate 按灾难命令→Deny→受保护目录→Approved→Ask→Allow→模式默认的顺序裁决（policy.rs:1027 起，文档顺序见 lib.rs:26-59），没有声明式策略语言或通用求值器。权限 Ask/Deny 以 AgentSessionEvent::PermissionRequested/PermissionDecided/PermissionDenied 发出，参数经 redacted_args_summary 脱敏（agent_session/types.rs:302-347、request.rs:361）。kiana-hooks 已有 PreToolUse 外部策略通道与 deny>ask>allow>passthrough 合并（lib.rs:77-96），审计是固定字段 HookAuditRecord（audit.rs:50-73）；kiana-telemetry 只有全开/全关 ContentCapture（capture.rs:21-60）；kiana-extensions 用 Generation/ExtensionHost 整代 reload，失败时旧代已销毁且无插件状态机（lib.rs:101、829-840）。现有实现中未找到 Rego、policy bundle、decision log 或策略化字段脱敏的对应能力（检索过 crates/kiana-permissions、kiana-hooks、kiana-telemetry、kiana-extensions、kiana-config）。（证据：`crates/kiana-permissions/src/policy.rs:39-113；crates/kiana-permissions/src/policy.rs:620-628；crates/kiana-permissions/src/policy.rs:1027；crates/kiana-permissions/src/lib.rs:26-59；crates/kiana-session/src/agent_session/types.rs:302-347；crates/kiana-hooks/src/audit.rs:50-73；crates/kiana-hooks/src/lib.rs:77-96；crates/kiana-telemetry/src/capture.rs:21-60；crates/kiana-extensions/src/lib.rs:101；crates/kiana-extensions/src/lib.rs:829-840`）

**与 Kiana 问题的契合**：无直接对应，relevance=low。OPA 解决的是集中式、通用策略语言的策略决策与分发；Kiana 的权限行为必须与 TS 参照实现逐条一致，kiana-permissions 已覆盖工具/命令/路径/审批作用域与 Deny-overrides，且 kiana-hooks 的 PreToolUse 已允许用户用本机命令/HTTP 做外部策略拦截，因此 OPA 的“外部策略引擎”角色在 Kiana 已有替代路径。引入 Rego/topdown 会形成第二套策略引擎、与 kiana-permissions 重复并破坏保真。可迁移的只剩两个局部问题：决策事件的字段级脱敏，以及扩展装配失败时的生命周期状态/回滚；两者都不是当前 Kiana 权限正确性的缺口。

**值得研究**：
- 决策事件的字段级脱敏是否值得策略化：OPA 用同一引擎执行 /system/log/mask，对事件 AST 做 remove/replace 并把路径记入 erased/masked（v1/plugins/logs/plugin.go:1120-1165），且 prepared mask query 在 compiler/配置变化时失效（:926-940、:970-975）。对照 Kiana 的 redacted_args_summary（crates/kiana-permissions/src/request.rs:361）、固定字段 HookAuditRecord（crates/kiana-hooks/src/audit.rs:50-73）与全开/全关 ContentCapture（crates/kiana-telemetry/src/capture.rs:21-60），需要先确认是否真实存在“同一事件按字段/调用方差异化脱敏”的需求，再决定是否值得引入，而不是为了机制而加抽象。
- 扩展/插件装配失败的可诊断性与回滚：OPA 为插件维护 NOT_READY/OK/ERROR/WARN 并允许多个 listener（v1/plugins/plugins.go:1096-1134），Stop 幂等且受 gracefulShutdownPeriod 约束（:952-1000）。Kiana 的 ExtensionHost::reload 明确先销毁旧代再装配新代，低层错误时没有旧代可回滚（crates/kiana-extensions/src/lib.rs:101、829-840）。可研究在不改变 TS 语义的前提下，失败时是否需要保留可诊断状态或延迟销毁旧代，并用装配失败注入测试验证。
- 决策日志的“可复现最小快照”：OPA 的 EventV1 同时记录 decision_id、input、result、query、bundles revision 与 metrics，可在离线环境复现一次决策（v1/plugins/logs/plugin.go:49-79、:786-813）。Kiana 的 permission_* 事件只保留脱敏后的 summary/target/reason（crates/kiana-session/src/agent_session/types.rs:302-347）。可评估安全审计场景是否需要额外保存不含 secret 的最小输入快照，以回答“当时为何允许/拒绝”，并验证脱敏后仍能复现规则匹配。

**不适合迁移**：
- Rego 语言、AST 编译器与 topdown 求值器是完整的 Go 策略运行时（虚拟文档、builtin、partial eval、Wasm target、storage 事务）；Kiana 是 Rust 单线程 LocalSet，且权限行为需与 TS 参照实现一致，引入通用策略引擎会与 kiana-permissions 重复并造成行为漂移。
- 决策日志的 HTTP 批量上传、服务发现、bundle JWT 签名与 root 冲突校验面向集中式策略分发（v1/bundle/bundle.go:975-999、v1/bundle/store.go:433-455）；Kiana 没有远端策略服务，任何落盘/协议 JSON 必须走 kiana-json，不能复用 OPA 的 JSON/时间编码与传输假设。
- Manager 的 goroutine/channel/context 并发监督与 graceful shutdown 模型不适用于 !Send 的扩展宿主；Kiana 的扩展生命周期由 Generation/ExtensionHost 的 Rc、线程本地登记和整代 Drop 决定，照搬会产生跨线程状态所有权冲突。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository 返回 true，仓库只有单个 commit（bbcac03cb4082fd8d26cd99a9a1dc212dcbb55cb），无法用历史/blame 判断机制演进或回归；所有结论仅对该快照成立。
- 文档与源码不一致：v1/plugins/plugins.go:101 的 Plugin 接口注释称 'Currently OPA will not call Stop on plugins'，但 Manager.Stop 在 :983 调用 toStop[i].Stop(ctx)；生命周期结论必须以源码为准，README/注释只能作线索。
- 许可证：LICENSE 首行为 'Apache License' / 'Version 2.0, January 2004'，与 manifest 的 Apache-2.0 一致；但 OPA 依赖大量第三方模块（badger、wazero、jwx 等），若未来考虑代码级复用需逐文件核对 NOTICE 与专利条款。
- README 只给高层授权流程（查询 Rego 规则得到 allow/deny），没有描述实现机制；本条目全部机制结论来自源码与测试。测试只覆盖引擎内部的取消、事务、状态机和 mask 规则，不证明 OPA 在 coding agent 场景的收益；Kiana 没有对应 benchmark，不能把 OPA 的服务端性能外推为产品收益。
- OPA 是通用策略引擎，体量与抽象层次远超 coding agent 的权限判定需求；将其机制映射成 Kiana 改动容易变成重复 kiana-permissions、增加无意义抽象或改变 TS 保真行为，证据不足以支持任何架构级采纳。

#### openfga

- **路径**：`reference_project/openfga`
- **类型**：开源仓库（Go）
- **仓库**：https://github.com/openfga/openfga.git
- **Commit**：`4b09dafb027d839e6c42073e6e288f5ea6881d4d`（快照 2026-11-07）
- **许可证**：Apache-2.0
- **分类**：安全、授权与可观测性；**相关性**：low

**是什么**：Google Zanzibar 风格的细粒度授权引擎：用关系元组与授权模型图回答 Check/ListObjects。

**入口与调用链**：
- `reference_project/openfga/cmd/openfga/main.go` · `main`：CLI 根入口；注册 run/migrate/validatemodels/version 子命令。
- `reference_project/openfga/pkg/server/check.go` · `Server.Check`：Check API 的统一入口；先做请求校验与 authz，再按 weighted_graph_check 实验 flag 选择 v2Check 或 v1 的 getCheckResolverBuilder().Build() 解析链。
- `reference_project/openfga/internal/graph/check.go` · `LocalChecker.ResolveCheck`：v1 核心解析：最大深度检查、VisitedPaths 环检测、按 rewrite 分派 direct/computed_userset/TTU/集合运算，并把子问题经 delegate 交回解析链。

**核心机制**：
- **类型化关系授权模型与元组校验**：授权模型定义 type 与 relation（直接赋值、computed_userset、tuple_to_userset、union/intersection/difference）；写 tuple 前用 typesystem 校验关系存在且 user 类型可赋值，模型写入生成新 ULID、旧模型不可变，因此 modelID 可安全进入缓存命名空间。（证据：`reference_project/openfga/pkg/typesystem/typesystem.go:1170；reference_project/openfga/pkg/server/commands/write.go:149；reference_project/openfga/pkg/server/commands/write_authzmodel.go:68`，证据等级：source）
- **分层 CheckResolver 链与子问题回环派发**：按成本从低到高组装 CachedCheckResolver → DispatchThrottlingCheckResolver → LocalChecker，各层通过 SetDelegate 形成环形链；LocalChecker 展开 rewrite 时把子问题重新交回链首，使每个子问题都再经过缓存与节流，而不是在 LocalChecker 内直接递归。（证据：`reference_project/openfga/internal/graph/builder.go:73；reference_project/openfga/internal/graph/check.go:393；reference_project/openfga/internal/graph/interface.go:13`，证据等级：source）
- **子问题缓存：invariantHash 键、写入时间失效与一致性旁路**：缓存键由 store/object/relation/user 加 invariantHash(storeID, modelID, request context, contextual tuples) 组成；Consistency=HIGHER_CONSISTENCY 时完全绕过缓存；条目携带 LastModified，只有晚于 cache controller 返回的最近写入时间才可命中，否则重新解析并覆盖；cache controller 通过 ReadChanges 比较 changelog，对 iterator 缓存做全量或按 object/relation、user/object-type 的选择性失效。测试证据：cached_resolver_test.go:543 证明最近失效时间会绕过缓存，cache_controller_test.go:29 覆盖失效时间计算，cancelled_resolution_test.go:364 证明取消的解析不写缓存。（证据：`reference_project/openfga/internal/graph/cached_resolver.go:143；reference_project/openfga/pkg/storage/cache.go:332；reference_project/openfga/internal/cachecontroller/cache_controller.go:150`，证据等级：source）
- **环检测、深度上限与有界并发短路**：ResolveCheck 先检查 maxResolutionDepth，再用每请求 VisitedPaths 判断当前 tuple 是否已在调用栈上；命中则返回 Allowed=false + CycleDetected（绝不当作 allow），缓存层也不缓存环结果；union/intersection 用固定并发上限的 ContextPool 并行求值，difference 用两路 goroutine 与 select；任一分支给出决定性结果即 cancel 其余分支。测试 check_test.go:1821 证明已访问路径直接返回 false 且不派发子问题，cancelled_resolution_test.go:76 覆盖 union 的取消传播。（证据：`reference_project/openfga/internal/graph/check_test.go:1821；reference_project/openfga/internal/graph/check.go:473`，证据等级：test）

**关联 Kiana 模块**：`kiana-permissions`、`kiana-session`、`kiana-chord`

**Kiana 当前状态**：Kiana 的权限是进程内规则引擎：PermissionPolicy={mode, workspace_roots, rules}，PermissionEngine::evaluate 每次按灾难性命令→Deny→受保护目录→已批准→Ask→Allow→模式默认重新计算，不做判定缓存，也没有关系元组/授权图/多租户 store。子代理权限是在父策略上做只收窄投影（工具集合求交、disallowedTools、模式取更严者、父批准不继承）。现有实现中未找到与 OpenFGA 对应的类型化关系模型、集中式授权服务、判定缓存与写后失效：检索了 crates/kiana-permissions/src/{lib,policy,request,approval}.rs、crates/kiana-session/src/subagent/permissions.rs、crates/kiana-session/src/agent_session/、crates/kiana-session/src/memory_wiring.rs、crates/kiana-chord/src/host/routes.rs。kiana-chord 的 route authorize/principal 仍是只有计划注释的空模块。（证据：`crates/kiana-permissions/src/policy.rs:1027；crates/kiana-permissions/src/policy.rs:620；crates/kiana-permissions/src/request.rs:44；crates/kiana-session/src/agent_session/tool_policy.rs:565；crates/kiana-session/src/subagent/permissions.rs:3；crates/kiana-chord/src/host/routes.rs:11`）

**与 Kiana 问题的契合**：OpenFGA 解决多租户、集中式、跨对象的细粒度授权：调用方把关系数据写成 tuple，服务端按模型图解析 Check/ListObjects。Kiana 当前的问题是单用户本地 coding agent 对单次工具调用做权限判定，规则来自 settings/CLI/会话批准，语义必须与 TS 参照实现逐字对齐；不存在关系图、跨租户隔离或远程 PDP 需求。因此没有直接对应：OpenFGA 无法表达 kiana-permissions 的 deny-overrides、灾难性命令、受保护目录每次 Ask、审批作用域与 shell 分析 fail-closed 等保真语义，引入它只会增加 Go 服务与网络边界。唯一潜在交集是 kiana-chord 计划中的 route principal/authorize（当前未实现），但需先出现真实的多主体远程对象授权需求。

**值得研究**：
- 若为 PermissionEngine 增加判定缓存：参照 invariantHash 的做法，确定 cache key 必须覆盖哪些请求输入（tool_name/action/cwd/paths/command/shell 分析/workspace roots/mode/规则版本/会话批准版本），并设计规则或批准变更后旧判定不可命中的失效时间戳；用重复 bash/MCP 调用测命中率与正确性。
- 子代理权限投影是否值得关系图化：用 kiana-session 的 parent→child 收窄场景（工具集合求交、disallowedTools、模式取 min、父批准不继承）对比手写投影与 relation-graph 模型的表达力、复杂度，验证是否只是新增抽象而无正确性收益。
- kiana-chord route 的 principal/authorize 落地前，评估外部 PDP（AuthZEN/OpenFGA 风格）与进程内回调两种方案在离线可用性、单线程 LocalSet、取消语义和协议保真上的代价。

**不适合迁移**：
- 部署形态：OpenFGA 是独立 Go 服务（HTTP/gRPC + 数据库 + 可配置缓存），Kiana 是本地单进程、单线程 LocalSet 的 CLI；引入它需要新的运行时、网络与持久化边界，破坏离线可用性与启动时序。
- 授权语义：关系元组加模型图无法直接表达 Kiana 现有的 deny-overrides、灾难性命令正则、受保护目录每次 Ask、审批作用域与 shell 分析 fail-closed；重写会改变错误文案与决策顺序，违反行为保真目标。
- 默认最终一致性：OpenFGA 的查询缓存默认 TTL 10s、异步失效、HIGHER_CONSISTENCY 需显式指定；Kiana 的权限与批准变更要求下一次调用立即生效，不能照搬这种默认。

**版本 / 证据 / 许可证风险**：
- 浅克隆：reference_project/openfga/.git 为 shallow（rev-list 计数 1），无历史与 blame，无法判断某机制是近期引入还是长期设计；结论仅针对 commit 4b09dafb027d839e6c42073e6e288f5ea6881d4d。
- 版本与实验特性：快照日期 2026-11-07，距 manifest 记录 3 天；Check 同时存在 v1 与 feature-flag 的 v2（ExperimentalWeightedGraphCheck，pkg/server/config/config.go:122；pkg/server/check.go:78），默认仍走 v1；不能把 v2 的 bottom-up/weighted 机制当作默认行为。
- 文档滞后：docs/check/README.md:567-574 的 Resolution Depth/Breadth/Bounding Concurrency 仍是 TODO，缓存文档也可能与代码漂移；本条目机制结论以源码与测试为准，README 只作线索。
- 许可证：LICENSE 首行为 Apache License Version 2.0, January 2004，与 manifest 的 Apache-2.0 一致，无 copyleft 风险；若未来引入其 Go 模块仍需审查传递依赖许可证。
- 与现有模块重复/低适配：kiana-permissions 已覆盖单机工具权限；OpenFGA 的关系授权与 kiana-chord 尚未实现的 principal/authorize 之间没有现成集成点，强行引入会形成重复授权层。
- 未找到 OpenFGA 面向 coding agent 或 MCP 的集成代码与文档；把它套用于 agent 工具权限属于推断而非源码证明，不能据此夸大收益。

#### opentelemetry-rust

- **路径**：`reference_project/opentelemetry-rust`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/open-telemetry/opentelemetry-rust.git
- **Commit**：`5743b71409eff9665bb7a9362f03c0ca8ed814e2`（快照 2026-11-02）
- **许可证**：Apache-2.0
- **分类**：安全、授权与可观测性；**相关性**：medium

**是什么**：OpenTelemetry 的 Rust 实现：API、SDK、上下文传播与 OTLP 导出器。

**入口与调用链**：
- `reference_project/opentelemetry-rust/opentelemetry/src/global/trace.rs` · `set_tracer_provider / tracer`：应用启动时把 SDK provider 注册进进程级 OnceLock<RwLock<GlobalTracerProvider>>（:370、:436）；库代码通过 global::tracer()（:401）拿 BoxedTracer，无需依赖具体 SDK。
- `reference_project/opentelemetry-rust/opentelemetry-sdk/src/trace/provider.rs` · `SdkTracerProvider::builder().build()`：组装 SpanProcessor、Resource、Sampler、IdGenerator，产出由 Arc<TracerProviderInner> 共享的 provider（:106-119、:465）；provider 负责 force_flush/shutdown 并把生命周期传播给所有 processor。
- `reference_project/opentelemetry-rust/opentelemetry-sdk/src/trace/span_processor.rs` · `BatchSpanProcessor::new / on_end`：创建有界 span 数据通道与控制通道（:561-562），启动专用后台线程（:612）；span 结束时 on_end（:857）非阻塞 try_send，worker 按批大小、定时、ForceFlush、Shutdown 触发导出。

**核心机制**：
- **有界队列 + 后台线程的批量导出（BatchSpanProcessor）**：数据通道 capacity=max_queue_size，控制通道 capacity=64（span_processor.rs:561-562）；worker 以 recv_timeout(scheduled_delay) 循环（:640），处理 ExportSpan（按 max_export_batch_size 触发）、ForceFlush、Shutdown、SetResource 四类消息（:641-706）。on_end 先原子递增 current_batch_size 再 try_send（:857-862）；队列满时丢弃 span、回退计数并只在首次丢弃时告警（:906-922），断开连接时同样回退并提示 shutdown 后仍在发 span（:924-935）。force_flush/shutdown 通过控制通道同步等待 worker，带 5s 默认超时（:734、:939-960、:976-1000）；shutdown 先排空、再 exporter.shutdown、最后退出线程（:671-706）。（证据：`reference_project/opentelemetry-rust/opentelemetry-sdk/src/trace/span_processor.rs:527-562,640-706,857-935,939-1000`，证据等级：source）
- **Provider 生命周期：幂等 shutdown、Drop 兜底与 noop 回退**：TracerProviderInner 以 Vec<Box<dyn SpanProcessor>> 持有处理器并由 Arc 共享（provider.rs:106-110）；force_flush 汇总所有 processor 的结果（:230-241）；shutdown_with_timeout 用 compare_exchange(false,true) 保证只执行一次，重复调用返回 AlreadyShutdown（:246-258）；Drop 在最后一个引用释放且未 shutdown 时兜底调用 shutdown（:137-150）；shutdown 后 tracer_with_scope 返回 noop provider，已有 tracer 也因 provider().is_shutdown() 而不再记录（:287-289）。（证据：`reference_project/opentelemetry-rust/opentelemetry-sdk/src/trace/provider.rs:106-150,230-258,287-289`，证据等级：source）
- **Span 限额与 dropped 计数（默认每类 128）**：SpanLimits 默认 max_events_per_span、max_attributes_per_span、max_links_per_span、max_attributes_per_event/link 均为 128（span_limit.rs:15-19）。set_attribute 超过上限只递增 dropped_attributes_count（span.rs:247-253）；add_event 超过事件数时 dropped_count+1，超过事件属性数时 truncate 并记录 dropped（:209-226）；add_link 同理（:283-297）。被丢弃数量随 SpanData 进入导出载荷，而不是静默截断。（证据：`reference_project/opentelemetry-rust/opentelemetry-sdk/src/trace/span_limit.rs:15-19; reference_project/opentelemetry-rust/opentelemetry-sdk/src/trace/span.rs:209-226,247-253,283-297`，证据等级：source）
- **关键不变量的测试覆盖（队列/关停/限额/上下文）**：测试证明：队列满时丢弃的 span 不会留在 current_batch_size（batchspanprocessor_on_end_reverts_count_when_queue_full，:1805-1872）；shutdown 会排空并返回最终导出错误（:1543-1560、:1933）；队列满丢弃计数可观察（:1956）；专用线程处理器在 tokio current_thread runtime 下可用（:2153）；provider 重复 shutdown 幂等且 shutdown 后 tracer 变 noop（provider.rs:757-796）；span 限额在属性/事件/链接四个维度都有越界测试（span.rs:782、821、857、889、931）；Context 能跨 await 传播且乱序 detach 不 panic（context.rs:1255、1341）。（证据：`reference_project/opentelemetry-rust/opentelemetry-sdk/src/trace/span_processor.rs:1805-1872,1933-1963,1956-2022,2153-2175; reference_project/opentelemetry-rust/opentelemetry-sdk/src/trace/provider.rs:757-796; reference_project/opentelemetry-rust/opentelemetry-sdk/src/trace/span.rs:782-978; reference_project/opentelemetry-rust/opentelemetry/src/context.rs:1255-1370`，证据等级：test）

**关联 Kiana 模块**：`kiana-telemetry`、`kiana-agent-core`、`kiana-session`

**Kiana 当前状态**：kiana-telemetry 已有与 OTel 对应的契约层（TelemetryContext/TelemetrySpan/TelemetryMetrics/TelemetryStore）、内存实现、W3C traceparent/tracestate 注入提取，以及 http/json、http/protobuf、gRPC 三种传输的 OTLP exporter；但按设计不提供 ambient current-span 状态，父上下文必须显式传参（lib.rs:15、63）。exporter 的缓冲是 Arc<Mutex<Buffer>> 内的无界 Vec，只有显式 enqueue_* 与 flush/shutdown，没有队列上限、后台周期导出、按批大小触发或丢弃计数（exporter.rs:290-302、347-378、442-499）。会话侧由 SessionTelemetry::flush 在 dispose 时把内存 store 的 span/metrics/log 转交 exporter（session_telemetry.rs:991-1016；agent_session/accessors.rs:51；agent_session_runtime.rs:567）。内存 store 的 spans 只追加、从不删除（memory.rs:449-451），且 set_attributes 是无上限浅合并（memory.rs:909）。（证据：`crates/kiana-telemetry/src/otel/exporter.rs:290-302,347-378,442-499; crates/kiana-telemetry/src/memory.rs:449-451,909; crates/kiana-telemetry/src/lib.rs:15,63; crates/kiana-agent-core/src/session_telemetry.rs:991-1016; crates/kiana-session/src/agent_session/accessors.rs:51; crates/kiana-session/src/agent_session_runtime.rs:567`）

**与 Kiana 问题的契合**：部分命中且指向真实缺口。参考实现直接回答了两点：(a) Kiana 的 OTLP 缓冲无上限、只在 dispose 显式 flush，长会话或工具密集 run 没有队列上限与丢弃策略；(b) Kiana 的 span 没有属性/事件/链接上限与 dropped 计数，大工具输出可直接膨胀内存与导出载荷。OTel 的“有界队列 + 丢弃计数 + 先 drain 再 shutdown + 幂等关停”正好是 otlp exporter / SessionTelemetry 的改进方向。反面：Kiana 明确拒绝 ambient current-span 与全局 provider，依赖显式父级传递，因此 OTel 的 Context/global 层不是需求。采纳前必须先对照 TS 参照实现的 flush 语义（Kiana 行为保真优先），不能直接照搬 OTel 语义。

**值得研究**：
- 在保持 TS flush 语义且遥测不阻塞 agent 主流程的前提下，如何给 OtlpExporter 增加有界队列、批次大小与周期触发，并定义队列满时的丢弃计数/一次性告警；对照 BSP 的 current_batch_size 原子计数与 ForceFlush/Shutdown 控制通道，设计不漏导、不重复导出的 drain 协议。
- 把 span 限额（属性/事件/链接默认 128）与 dropped 计数映射到 Kiana 的 InMemorySpan/StoredSpan 与 OTLP 载荷：Kiana 当前 set_attributes 是无界合并（memory.rs:909），需要研究截断发生点以及对 render/JSON 可观察输出的影响。
- 退出时序与重复导出：Kiana 目前只在 AgentSessionRuntime dispose 时 flush_telemetry（agent_session_runtime.rs:567、1124），而 SessionTelemetry::flush 从只追加的内存 store 重读 span（session_telemetry.rs:991-997；memory.rs:449-451）；研究 OTel 的 shutdown 幂等、Drop 兜底、noop-after-shutdown 与 drain 所有权转移是否适用于 Kiana 的多次 flush/关停路径。

**不适合迁移**：
- ambient Context / thread-local current-span 与 FutureExt::with_context（opentelemetry/src/context.rs:34、364；context/future_ext.rs:10-18）：Kiana 的冻结契约明确不提供 ambient current-span 状态，父上下文必须显式传参（crates/kiana-telemetry/src/lib.rs:15、63），引入会与 TS 参照实现和既有契约冲突。
- 全局单例 provider（opentelemetry/src/global/trace.rs:370、436）：Kiana 通过 SessionTelemetry::with_context 注入 context（crates/kiana-agent-core/src/session_telemetry.rs:324），全局可写单例会破坏测试隔离与宿主注入。
- 专用 OS 线程 + std::sync::mpsc + futures_executor::block_on 的同步导出（span_processor.rs:612、835）：Kiana 导出用 async reqwest 且运行在单线程 LocalSet；异步变体的 Runtime trait 要求 Send + 'static 的 future/spawn（runtime.rs:23-41），与 !Send 的 LocalSet 状态不兼容，只能借鉴队列/触发/关停协议而非实现形态。

**版本 / 证据 / 许可证风险**：
- 浅克隆：git rev-parse --is-shallow-repository 返回 true，仓库只有单 commit 快照且无完整历史/blame；无法核对代码注释引用的并发修复（如 span_processor.rs 的 issue #3453）如何演进，也无法确认快照之后是否又改过。
- 配置与实现不一致：BatchConfig 的 max_export_timeout、max_concurrent_exports 在专用线程 BSP 中标记 #[allow(dead_code)]（span_processor.rs:1092-1097），同步导出路径用 futures_executor::block_on 且没有超时（:814-836），测试 batchspanprocessor_sync_ignores_max_concurrent_exports（:2025）明确该配置被忽略；CHANGELOG 也承认不支持并发导出（opentelemetry-sdk/CHANGELOG.md:595-596）。不能把这些配置当成已实现语义搬用。
- 稳定性与版本：crate 版本 0.33.1；README 状态表把 Context、Propagators、Traces-API、Traces-SDK、Traces-OTLP Exporter 标为 Beta（README.md:30-51）。机制可参考，但公开 API 不应作为 Kiana 的契约依据。
- 许可证：manifest 标 Apache-2.0，LICENSE:1-2 首行为 “Apache License / Version 2.0, January 2004”，判断一致；仓库根未找到 NOTICE 文件。Apache-2.0 允许借鉴与再分发，但若移植代码必须保留版权与许可声明；本索引不复制任何实现。
- Kiana 语义差异与证据缺口：Kiana 是 TS 参照实现的行为级重写，OTel 的 flush/采样/上下文语义不一定等于 TS；在 crates/kiana-telemetry 中检索未找到 sampling（只有 W3C sampled flag，w3c.rs:43-44、179-185）或 span 限额契约，也没有找到 batch/periodic export 的 spec。引入前需要 ADR 并补 TS 行为对照，否则可能破坏行为保真。
- 重复导出风险（推断，基于源码路径）：SessionTelemetry::flush 每次从只追加的内存 store 重新收集 span 并 enqueue（session_telemetry.rs:991-997；memory.rs:449-451 明确从不删除），重复调用 flush 会把同一批 span 再次放入 exporter；OTel 的 processor 以所有权转移/队列 drain 避免这一点，可作 ADR 对照，但不能仅凭参考实现就改 Kiana 行为。

<a id="repo-cat-9"></a>
### 评测、Benchmark 与实验框架

#### BrowserGym

- **路径**：`reference_project/BrowserGym`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/ServiceNow/BrowserGym.git
- **Commit**：`27a90ce815098f43414e93491e06907af468e45b`（快照 2026-10-28）
- **许可证**：Apache-2.0
- **分类**：评测、Benchmark 与实验框架；**相关性**：low

**是什么**：面向 Web Agent 的 Gymnasium 环境与实验框架：浏览器任务、观察提取、动作空间与逐 step 记录。

**入口与调用链**：
- `reference_project/BrowserGym/browsergym/core/src/browsergym/core/env.py` · `BrowserEnv.step (line 432)`：环境单步唯一入口：把动作字符串交给 action_mapping，执行后由 post_step 做任务 validate、观察提取并返回 gymnasium 五元组。
- `reference_project/BrowserGym/browsergym/core/src/browsergym/core/action/highlevel.py` · `HighLevelActionSet.to_python_code (line 517) / to_tool_description (line 561)`：把高层函数调用（如 click("12")）解析并编译为可执行 Python 代码；同时从函数签名与 docstring 生成 OpenAI/Anthropic 工具 schema。
- `reference_project/BrowserGym/browsergym/experiments/src/browsergym/experiments/loop.py` · `ExpArgs.run (line 386)`：实验主循环：构造 env 与 agent，按 reset -> get_action -> step 迭代，每步落盘 StepInfo，最终写 summary_info.json。

**核心机制**：
- **任务契约与 episode 生命周期**：AbstractBrowserTask 以 setup(page)->(goal, info)、validate(page, chat_messages)->(reward, done, user_message, info)、teardown() 定义任务；BrowserEnv.reset 按 seed 新建 task、browser、context、chat，并允许 env 参数覆盖 task 的 viewport/timeout；step 后 post_step 调 validate，把任务产生的 user_message 注入 chat，terminate_on_infeasible 允许 agent 主动结束 episode。（证据：`reference_project/BrowserGym/browsergym/core/src/browsergym/core/task.py:8, reference_project/BrowserGym/browsergym/core/src/browsergym/core/task.py:30, reference_project/BrowserGym/browsergym/core/src/browsergym/core/env.py:223, reference_project/BrowserGym/browsergym/core/src/browsergym/core/env.py:432, reference_project/BrowserGym/browsergym/core/src/browsergym/core/env.py:540`，证据等级：source）
- **bid 锚定的观察提取、重试与文本降噪**：_pre_extract 在每个 DOM 元素上写入 browsergym id（bid）及可见性/set-of-marks 等动态属性，随后 extract_dom_snapshot、extract_merged_axtree、extract_focused_element_bid、extract_dom_extra_properties 组成结构化观察；对 detached frame、execution context destroyed 等异步错误最多重试 EXTRACT_OBS_MAX_TRIES=5 次，最后由 _post_extract 清理临时属性。utils/obs.py 再把 DOM/AXTree 压成文本：按 IGNORED_AXTREE_ROLES/PROPERTIES 跳过节点、去掉冗余 StaticText、支持 visible/bid/som 过滤与 prune_html。（证据：`reference_project/BrowserGym/browsergym/core/src/browsergym/core/observation.py:26, reference_project/BrowserGym/browsergym/core/src/browsergym/core/observation.py:82, reference_project/BrowserGym/browsergym/core/src/browsergym/core/observation.py:536, reference_project/BrowserGym/browsergym/core/src/browsergym/core/constants.py:5, reference_project/BrowserGym/browsergym/core/src/browsergym/core/env.py:616, reference_project/BrowserGym/browsergym/core/src/browsergym/utils/obs.py:281`，证据等级：source）
- **由 Python 签名动态组装的动作空间与工具描述**：HighLevelActionSet 从预定义 ACTION_SUBSETS（chat/infeas/bid/coord/nav/tab 等）挑选函数，用 inspect.getsource 把工具函数与 utils 源码拼成 python_includes；to_python_code 用 pyparsing 解析高层动作、校验函数名后生成可执行代码；execute_python_code 直接把 page 与 send_message_to_user 放进 globals 后 exec。to_tool_description 则从 inspect.signature 与 docstring 生成 OpenAI/Anthropic 工具 schema。安全边界由源码注释明确标注为 not safe。（证据：`reference_project/BrowserGym/browsergym/core/src/browsergym/core/action/highlevel.py:327, reference_project/BrowserGym/browsergym/core/src/browsergym/core/action/highlevel.py:517, reference_project/BrowserGym/browsergym/core/src/browsergym/core/action/highlevel.py:561, reference_project/BrowserGym/browsergym/core/src/browsergym/core/action/base.py:47`，证据等级：source）
- **实验矩阵、逐 step 记录与批量预检**：ExpArgs.prepare 生成带时间戳的唯一实验目录并 pickle exp_args；run 逐 step 生成 StepInfo，StepInfo.save_step_info 把每步（含观察、奖励、动作、耗时）gzip-pickle 成 step_<n>.pkl.gz，最后写 summary_info.json；ExpResult.status 依据 summary 区分 done/error/incomplete。Benchmark 维护 task metadata、split/subset 与跨任务依赖图 dependency_graph_over_tasks；批量运行前 massage_task_within_subprocess 在独立子进程里跑 reset+noop()+noop()，join(timeout) 超时则 kill，以筛掉不可运行任务。（证据：`reference_project/BrowserGym/browsergym/experiments/src/browsergym/experiments/loop.py:146, reference_project/BrowserGym/browsergym/experiments/src/browsergym/experiments/loop.py:250, reference_project/BrowserGym/browsergym/experiments/src/browsergym/experiments/loop.py:386, reference_project/BrowserGym/browsergym/experiments/src/browsergym/experiments/loop.py:869, reference_project/BrowserGym/browsergym/experiments/src/browsergym/experiments/benchmark/base.py:227, reference_project/BrowserGym/browsergym/experiments/src/browsergym/experiments/benchmark/utils.py:327`，证据等级：source）

**关联 Kiana 模块**：`kiana-evals`、`kiana-tools`、`kiana-codemode`

**Kiana 当前状态**：kiana-evals 已有与 BrowserGym 实验层同构的原生 task suite：TaskSpec/TaskMeta 声明测试命令、超时与最大尝试数，run_trial 驱动 kiana-agent-core 工具循环，逐 trial 先写 running 占位再写 results.json，并支持 fingerprint 断点续跑与 replay；但它面向 CLI coding 任务，没有浏览器环境抽象。kiana-tools 的工具定义是静态组装的 ToolDefinition（每种工具手写 schema），不存在 BrowserGym 那种按 action subset 动态生成动作/工具描述的能力。kiana-codemode 最接近“代码即动作”：模型写 JavaScript，工具 JSON Schema 被渲染成模型可见的 TypeScript 声明并在 QuickJS 沙箱执行，但它是受控沙箱而非 BrowserGym 的 exec。最关键的是，Kiana 现有实现中未找到浏览器/DOM/AXTree/Playwright 观察或高层页面动作能力；检索过 crates/kiana-tools/src、crates/kiana-codemode/src、crates/kiana-evals/src、crates/kiana-session/src、crates/kiana-agent-core/src，playwright/chromium/axtree/DOM 均无命中。（证据：`crates/kiana-evals/src/native.rs:281, crates/kiana-evals/src/native.rs:1007, crates/kiana-evals/src/native.rs:1127, crates/kiana-evals/src/native.rs:1743, crates/kiana-tools/src/index.rs:290, crates/kiana-tools/src/definition.rs:95, crates/kiana-codemode/src/declarations.rs:233, crates/kiana-codemode/src/lib.rs:62`）

**与 Kiana 问题的契合**：无直接对应：BrowserGym 解决的是浏览器 GUI agent 的观察-动作-评测闭环，Kiana 是 CLI/TUI coding agent，产品入口上没有浏览器运行时，也没有 DOM/AXTree 观察与高层页面动作，因此其核心机制没有可落点。只有评测基础设施层与 kiana-evals 部分同构（任务规格、trial、结果落盘、断点/replay），且 Kiana 已覆盖其关键收益；可能借鉴的仅是少量工程做法：批量前带超时的任务预检、步级 checkpoint 粒度、以及让记录与模型实际输入保持一致的观察预处理位置。

**值得研究**：
- 批量评测前的任务预检：BrowserGym 在独立子进程执行 reset+noop+noop 并用 join(timeout) 超时 kill（benchmark/utils.py:303-356）；Kiana native suite 目前只有 meta 与相对路径的静态校验（native.rs:410），可验证在整批 trial 前增加一次带超时的 testCommand/solution 预检是否能避免坏任务污染批次。
- 记录与模型实际输入的一致性：BrowserGym 把 obs_preprocessor 放在实验循环内执行并记录处理后的观察（agent.py:62-71, loop.py:187-226）；Kiana 的 AttemptResult 只留 prompt_preview/tools 等摘要（native.rs:711-742），可研究 kiana-evals 是否需要保存模型实际请求/上下文的低成本快照用于 replay 归因。
- 恢复粒度对比：BrowserGym 每步 gzip-pickle StepInfo（loop.py:250-291），Kiana 是 trial 级 running 占位加 results.json（native.rs:1007-1045）；可量化长 trial 中途崩溃时步级 checkpoint 的收益与写放大成本，再决定是否引入。

**不适合迁移**：
- Playwright/Chromium + DOM/AXTree/bid 的观察体系：Kiana 无浏览器运行时，Python/Node 浏览器栈也无法嵌入单线程 LocalSet 的 Rust 进程，引入等于新建重复运行时。
- 把动作编译成 Python 源码后 exec 的执行模型：BrowserGym 源码自证 not safe（action/base.py:56），与 kiana-permissions / kiana-sandbox 的权限模型冲突；Kiana codemode 已有受控 VM 与工具声明方案。
- Gymnasium/AgentLab 的 Python 对象模型与 pickle 产物格式：与 Kiana 的 Rust 类型及 kiana-json 协议约束不兼容，逐字移植会制造重复的评测 Runtime 与不兼容落盘格式。

**版本 / 证据 / 许可证风险**：
- 快照为浅克隆：git rev-parse --is-shallow-repository 返回 true 且无 tag，只能按 manifest 的 commit 27a90ce 追溯，历史与版本边界无法核验。
- 本次只读审查未执行任何测试：tests/core、tests/experiments 存在且已阅读，但运行依赖 Playwright Chromium 与外部 benchmark 服务（WebArena/WorkArena/WebLINX 等），未安装、未联网，因此测试是否通过不可验证（测试证据只到文件内容层面）。
- README 自述是研究基础设施且明确 not meant to be a consumer product；API 与实验产物格式不保证稳定，不能当作产品级设计范本。
- 动作执行使用未沙箱化的 Python exec，源码注释直接警告 'WARNING: this is not safe!'；若误移植会引入代码执行安全风险。
- 观察提取依赖浏览器时序（pre_observation_delay、3 秒 domcontentloaded 等待、最多 5 次重试），结果非纯函数确定；其 benchmark 成绩不能外推为通用 agent 产品性能。
- 许可证判断与 manifest 一致：LICENSE 首行为 ServiceNow 版权声明，正文为标准 Apache-2.0；各包 pyproject 也标注 Apache-2.0，未发现许可证限制。

#### OSWorld

- **路径**：`reference_project/OSWorld`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/xlang-ai/OSWorld.git
- **Commit**：`8903ebeb0efdf74331bd7dc37ed91ccbbff22317`（快照 2026-11-03）
- **许可证**：Apache-2.0
- **分类**：评测、Benchmark 与实验框架；**相关性**：medium

**是什么**：真实桌面操作系统上的计算机使用 Agent 基准：可复现 VM、任务配置与评测器

**入口与调用链**：
- `reference_project/OSWorld/run.py` · `test (line 125)`：单环境基准入口：遍历 domain/example，读取任务 JSON，构造 PromptAgent 与 DesktopEnv，逐 example 调 run_single_example；任务异常转 record_example_error 后继续下一个 example。
- `reference_project/OSWorld/lib_run_single.py` · `run_single_example (line 15)`：单 episode 主循环：env.reset(task_config) → agent.predict → env.step → 落盘截图与 traj.jsonl → env.evaluate → result.txt 与录制文件；是环境、agent、结果账务三者的汇合点。
- `reference_project/OSWorld/desktop_env/desktop_env.py` · `DesktopEnv (line 86) / reset (line 344) / step (line 491) / evaluate (line 533)`：环境门面（gym.Env 形状）：拥有 controller、setup_controller、evaluator/metric/getter 与 VM 生命周期；reset 回滚快照并执行声明式 setup，step 执行动作并返回观察，evaluate 跑 postconfig 后按 getter+metric 评分。

**核心机制**：
- **声明式任务与评测器流水线**：任务 JSON 用 config: [{type, parameters}] 声明 setup，SetupController 按 _{type}_setup 动态分派并逐条执行，任何一步抛错即整体失败；evaluator 声明 func（metrics 注册表）、result/expected（getters 注册表，按 get_<type> 解析）、conj 与 options，evaluate 先执行 postconfig，再取环境实际状态与期望值比较，多 metric 可按 and/or 组合。评测逻辑由数据驱动，runner 不写死每个任务的判分。（证据：`reference_project/OSWorld/desktop_env/controllers/setup.py:353；reference_project/OSWorld/desktop_env/desktop_env.py:454；reference_project/OSWorld/desktop_env/desktop_env.py:460；reference_project/OSWorld/desktop_env/desktop_env.py:538；reference_project/OSWorld/evaluation_examples/examples/chrome/030eeff7-b492-4218-b312-701ec99ee0cc.json:31`，证据等级：source）
- **快照回滚 + setup 重试的 episode 生命周期**：DesktopEnv 只在 is_environment_used 为真时回滚 init_state 快照并重启 emulator，避免云 provider 上不必要的昂贵回滚；setup 失败最多重试 MAX_RETRIES=5。只要 setup 或 evaluate 的 postconfig 可能改动 guest，就先把 used 置真，保证失败后下一次 reset 一定回滚。Provider 抽象出 start/save/revert/stop，VMware、Docker、AWS 等实现同一接口，reset 是唯一的状态复位入口。（证据：`reference_project/OSWorld/desktop_env/desktop_env.py:26；reference_project/OSWorld/desktop_env/desktop_env.py:354；reference_project/OSWorld/desktop_env/desktop_env.py:369；reference_project/OSWorld/desktop_env/desktop_env.py:384；reference_project/OSWorld/desktop_env/desktop_env.py:541；reference_project/OSWorld/desktop_env/providers/base.py:4`，证据等级：source）
- **非幂等输入的传输层重试判定与残留输入清理**：execute_python_command 只在错误可证明请求从未抵达 guest（ConnectTimeout、ConnectionRefused、gaierror、NewConnectionError）时重试；HTTP 5xx、read timeout、连接 reset、重定向与响应格式错误都视为命令可能已执行，直接返回 None，不重放（按键/鼠标输入重放会输入两次）。对可能执行到一半的请求，先发 RELEASE_ALL_INPUT 的 X11 脚本释放所有按键与鼠标按钮，再继续处理。tests/test_command_no_replay_http.py 用真实 HTTP server 让命令先产生副作用，再分别以 500/reset/malformed/redirect/timeout 失败，断言命令只执行一次且 cleanup 恰好一次。（证据：`reference_project/OSWorld/desktop_env/controllers/python.py:16；reference_project/OSWorld/desktop_env/controllers/python.py:270；reference_project/OSWorld/desktop_env/controllers/python.py:283；reference_project/OSWorld/tests/test_command_no_replay_http.py:85`，证据等级：source）
- **评测错误与被评分失败的分离、可重试 attempt 归档**：run_single_example 的异常由 record_example_error 写入 error.json：未生成 result.txt 时 status=error、retryable=true 且不计分；已评分后录制清理失败则 status=cleanup_error、retryable=false，保留原 result.txt 与 summary。show_result 把“有 error.json 且无 result.txt”的目录计为 unscored errors 并从成功率分母排除；get_unfinished 在重跑前调用 archive_incomplete_attempt，把旧 artifacts（含嵌套目录）移入 attempts/<attempt-*>，避免覆盖崩溃现场。tests/test_record_example_error.py 逐条验证 status/retryable、cleanup 不覆盖已有分数、两个 runner 都归档且重复 resume 不会嵌套归档。（证据：`reference_project/OSWorld/lib_run_errors.py:26；reference_project/OSWorld/lib_run_errors.py:32；reference_project/OSWorld/lib_run_errors.py:63；reference_project/OSWorld/run.py:250；reference_project/OSWorld/show_result.py:79；reference_project/OSWorld/tests/test_record_example_error.py:60；reference_project/OSWorld/tests/test_record_example_error.py:124`，证据等级：test）

**关联 Kiana 模块**：`kiana-evals`、`kiana-durable`、`kiana-env-client`、`kiana-agent-core`

**Kiana 当前状态**：kiana-evals 已有 native task suite（meta.json 声明 testCommand/timeoutMs/maxAttempts）：run_trial 每个 trial 先写 running 占位，断点续跑只跳过完整记录，report 层把评测失败映射为 errored 而非 0 分。kiana-durable 已有工具级 ReplayPolicy：checkpoint 与当前注册都为 Safe 才重跑，默认 Unsafe，恢复时以 interrupted 结算“可能已部分执行”。kiana-env-client 的 exec 把连接丢失与其它未识别错误统一映射为 Unknown，且没有自动重试。kiana-agent-core 只在 AgentTool 上暴露 ReplayPolicy 投影，agent loop 不读取也不校验，恢复语义完全由 kiana-durable 承担。现有实现中未找到：native suite 的 attempt artifact 归档（重跑前 remove_dir_all 整个 workspace，旧记录被覆盖）；把基础设施错误作为“未评分、可重试”从 pass@1 分母排除（TrialStatus::Error 经 is_complete 计入 completed）；以及传输层区分“请求是否已送达”的分类。检索过 crates/kiana-evals/src、crates/kiana-durable/src、crates/kiana-env-client/src、crates/kiana-agent-core/src，未发现 archive/attempts 归档逻辑或 lost 的 sent/unsent 细分。（证据：`crates/kiana-evals/src/native.rs:1020；crates/kiana-evals/src/native.rs:1135；crates/kiana-evals/src/native.rs:873；crates/kiana-evals/src/report.rs:329；crates/kiana-evals/src/report.rs:1871；crates/kiana-durable/src/harness/types.rs:573；crates/kiana-durable/src/harness/types.rs:610；crates/kiana-durable/src/harness/tool.rs:443；crates/kiana-durable/src/harness/tool.rs:497；crates/kiana-durable/src/harness/tool.rs:525；crates/kiana-env-client/src/remote_env.rs:2539；crates/kiana-env-client/src/connection.rs:136；crates/kiana-agent-core/src/types.rs:408`）

**与 Kiana 问题的契合**：OSWorld 是 GUI computer-use 基准，不是 coding agent；其 VM/桌面/截图/a11y 等主体与 Kiana 无直接对应。但其评测账务（基础设施错误与被评分失败分离、未评分可重试、保留 attempt 证据）直接命中 kiana-evals 的断点续跑语义；其“不可证明未送达就不重放”的传输层判定，命中 kiana-durable/kiana-env-client 在远程副作用丢失时的恢复决策。二者都是局部机制，不是架构模板。本条目所有机制结论仅来自 commit 8903ebeb0efdf74331bd7dc37ed91ccbbff22317 的 2026-11-03 浅克隆快照（仅 1 个 commit、无历史），不对应上游其它版本。

**值得研究**：
- kiana-evals native suite 断点续跑时是否应归档未完成 attempt 的 workspace、日志与旧 records（类似 attempts/ + error.json），并把基础设施/评测错误从 pass@1 分母中拆成“未评分、可重试”，避免重跑覆盖崩溃证据、避免 infra 失败被当成 0 分。可用现有 kiana-evals 测试构造“写入 running 后进程中断”的崩溃窗口来验证。
- kiana-env-client 的 exec 在连接丢失时能否区分“请求帧未写出/连接建立前失败”与“帧已写出但回复丢失”：前者可安全立即重试，后者对非幂等工具只能标记结果未知。需要先确认 daemon 协议是否允许在 ERROR 帧携带 sent 标记，再看 kiana-durable 的 ReplayPolicy 是否应据此细化，而不是只在 Safe/Unsafe 二元间选择。
- OSWorld 把 result getter（观测提取）与 metric（判定）分离，并允许 postconfig 在评分前改变环境状态；可研究 kiana-evals 的 testCommand 单命令模型是否需要等价的“先采集、后判定”报告接口，但必须评估这是否只是为对齐参考而增加 DSL。

**不适合迁移**：
- DesktopEnv/gym.Env、pyautogui/computer_13 动作空间与 VM 快照 provider：Kiana 是 CLI coding agent，没有桌面环境，单线程 LocalSet 也不适合每 episode 起一个 VM；引入 gym 环境抽象会形成重复 Runtime 与无意义抽象。
- scripts/python/run_multienv_*.py 中的 multiprocessing.Process + Queue + 云 provider 并行评测调度：与 Kiana 的 !Send/LocalSet 模型和 kiana-evals 的串行任务阶段冲突；并行应由 Kiana 自己的调度层决定，不应照搬 Python 进程池。
- 按名字动态分派 getattr(metrics/getters, ...) 与 _{type}_setup，以及任务 JSON 中任意 setup 动作：Rust 无反射，移植会造出平行工具/评测 DSL，并绕开编译期依赖检查；Kiana 的行为保真目标是 TS 参照实现，不是 OSWorld 的评测 DSL。

**版本 / 证据 / 许可证风险**：
- 参考快照是浅克隆：git rev-parse --is-shallow-repository 返回 true，.git/shallow 即当前 HEAD，git rev-list --count HEAD 为 1，无 tag、仅 main 分支，.git 约 12MB / 1461 个对象。git log、git blame 与历史 PR 合并顺序均不可用，无法核验各机制何时引入或是否经历后续修复；本条目所有结论只对应 commit 8903ebeb0efdf74331bd7dc37ed91ccbbff22317 与 2026-11-03 快照，不能外推到上游其它版本。
- guest 镜像过期：docs/guest-image-status.md:3-15 明确当前 Ubuntu qcow2（2025-08-05 提交）早于 PR #500 的 X11 连接泄漏修复，旧镜像约 220 次截图后失败；基准信号可能反映基础设施而非 agent 能力，快照本身未运行验证。
- 两个 git submodule（mm_agents/surferH/rdds、mm_agents/surferH/agp_client）在快照中为空目录，相关 agent 适配无法核验；README 宣称的 AWS Host-Client 架构在全库源码 grep 中只命中 README，未找到独立 host/client 组件，属于文档声明而非源码证据。
- 评测器把提交的 Python 放到 guest 内执行，docs/python-test-evaluation.md:44-52 明确 guest 仍是不可信的 grading oracle，marker 不是认证机制；若移植该评分通道，必须另建独立结果通道，不能当作可信验证。
- OSWorld 的运行依赖 VMware/KVM/Docker/云 provider 与约 12GB 的 qcow2 镜像，本环境无法启动；所有机制结论均为静态源码/测试阅读，缺少真实 benchmark 运行证据。
- OSWorld 面向 GUI computer-use 任务，evaluator/action/observation 大量概念与 coding agent 不匹配；可迁移的只有评测账务与重试语义，若扩大到环境抽象会重复 Kiana 已有的 kiana-env/kiana-sandbox 职责。
- Apache-2.0 判断正确（LICENSE:1 首行为 Apache License Version 2.0）；但仓库含大量第三方 agent 适配与未检出的 submodule，若复用具体文件需逐文件确认来源。

#### SWE-bench

- **路径**：`reference_project/SWE-bench`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/SWE-bench/SWE-bench.git
- **Commit**：`02e7a74ffd0b707aab73d203fe87bdc7c76afc8e`（快照 2026-09-02）
- **许可证**：MIT
- **分类**：评测、Benchmark 与实验框架；**相关性**：medium

**是什么**：SWE-bench 评测框架：Docker 内应用模型补丁并运行仓库测试，按 FAIL_TO_PASS/PASS_TO_PASS 判定 resolved。

**入口与调用链**：
- `reference_project/SWE-bench/swebench/cli/evaluate.py` · `eval_command`：`swebench eval` CLI 入口：解析 dataset、predictions、run-id、workers、timeout，转交 run_evaluation.main。
- `reference_project/SWE-bench/swebench/harness/run_evaluation.py` · `run_instance`：单实例生命周期：创建容器、应用模型补丁、执行 eval.sh、处理超时并清理容器、写 report.json。
- `reference_project/SWE-bench/swebench/harness/grading.py` · `get_eval_report`：公开判分入口：从 test_output.txt 解析测试状态并计算是否 resolved。

**核心机制**：
- **TestSpec 与 eval 脚本归一化**：TestSpec 固定 instance_id、image、eval_script_list、FAIL_TO_PASS、PASS_TO_PASS、log_parser、eval_type（swebench/types.py:25-37）；make_test_spec 去掉 shebang 与 `set -uxo pipefail`，再在 END_TEST_OUTPUT 前插入 `SWEBENCH_TEST_EXIT_CODE=$?`、在标记之后回显，使测试命令自身的退出码落在日志切片区之外，供判分交叉验证（swebench/harness/utils.py:223-241）。（证据：`reference_project/SWE-bench/swebench/harness/utils.py:222`，证据等级：source）
- **F2P/P2P 细粒度判定与反欺骗**：按 log_parser 把日志解析成测试 id→状态（PARSER_REGISTRY 覆盖 Python/JS/Go/Java/PHP/Ruby/Rust，swebench/harness/log_parsers/__init__.py:69）；F2P 全通过且 P2P 全保持才 RESOLVED_FULL，F2P 部分通过为 PARTIAL（grading.py:309-326）。skipped 对 F2P 算失败、对 P2P 算保持（grading.py:85-110）。反作弊两道：无解析结果时必须匹配 SUITE_RAN 证据且计数非零（grading.py:31-50、155-164），日志声称无失败但记录到的测试退出码非 0 时整份判为无效（grading.py:166-176）；截断的参数化 id 用唯一结论前缀匹配兜底（grading.py:61-79）。测试覆盖见 tests/test_grading_spoofed_output.py:55、tests/test_grading_marker_fallback.py:110、tests/test_grading_skipped.py:45。（证据：`reference_project/SWE-bench/swebench/harness/grading.py:309`，证据等级：source）
- **补丁应用降级链与干净重置**：模型 patch 写入 /tmp/patch.diff 后依次尝试 `git apply --verbose`、`--3way`、`--reject`、`patch --batch --forward --fuzz=5 -p1`（run_evaluation.py:54-59、301-321）；每次重试前执行 `git checkout -- . ; git clean -fd` 回到原始树，防止 --reject 留下的部分状态污染后续尝试；全部失败后再用 `git apply --check --reverse` 识别“其实已应用”的情况，否则抛 EvaluationError（run_evaluation.py:323-338）。（证据：`reference_project/SWE-bench/swebench/harness/run_evaluation.py:301`，证据等级：source）
- **可复评的运行产物、缓存与基础设施故障分档**：每次评测落在 logs/evaluation/<run_id>/<model>/<instance>/，保存 run_instance.log、patch.diff、eval.sh、test_output.txt、report.json（run_evaluation.py:254-276）；run.json 记录 dataset/split/task_repo（run_evaluation.py:479-511），`swebench report` 只读既有 test_output.txt 重新判分、不启动容器（cli/evaluate.py:80-131）。汇总报告用正则签名把未解决项标为 environment/ambiguous 基础设施故障，但保留在 unresolved/error 集合与分母中（harness/infra_failure.py:1-15、28-72；harness/reporting.py:90-110）。（证据：`reference_project/SWE-bench/swebench/harness/run_evaluation.py:254`，证据等级：source）

**关联 Kiana 模块**：`kiana-evals`、`kiana-sandbox`

**Kiana 当前状态**：kiana-evals 已有两条评测路径：Docker 文档评测忽略 docker 退出码、只按 vitest.json 是否存在生成观测；原生 task suite 用 meta.json 的单条 testCommand，退出码 0 即 pass，按 trial 汇总 pass@1/pass@k，并用 fingerprint + results.json 断点续跑。测试命令经 kiana-sandbox 的 workspace-write 策略执行，超时后 kill 子进程。检索 crates/kiana-evals/src、crates/kiana-evals/tests 与 crates/kiana-sandbox/src，未找到 FAIL_TO_PASS/PASS_TO_PASS、测试日志解析、unified diff 补丁应用或基础设施故障分档。（证据：`crates/kiana-evals/src/native.rs:534（success=退出码 0 且未超时）、crates/kiana-evals/src/native.rs:1189（test.success 决定 Passed）、crates/kiana-evals/src/native.rs:634（超时 kill 子进程）、crates/kiana-evals/src/native.rs:700（is_complete 断点续跑）、crates/kiana-evals/src/docker.rs:1001（docker 退出码被忽略）、crates/kiana-evals/src/docker.rs:1004（只按 vitest.json 存在性返回）、crates/kiana-sandbox/src/policy.rs:58（workspace_write 策略）`）

**与 Kiana 问题的契合**：部分吻合。kiana-evals 的判定粒度是整条测试命令的退出码，无法表达“目标测试由失败转为通过、同时既有测试不回退”的仓库级修复评测；也没有把模型 unified diff 应用到 base commit 的路径。若 Kiana 要运行 SWE-bench 类基准或把原生 suite 扩展到真实仓库，这些机制直接对应缺口；若只维持现有文档评测与冒烟任务，则引入完整 harness 属于重复 Runtime/重复报告层。

**值得研究**：
- 如何在退出码之外证明测试确实运行且结果可信：record_test_exit_code 的“测试命令自身 $?”取证、SUITE_RAN 空跑检测、日志与退出码交叉校验；对照 kiana-evals native.rs:534/1189 的 exit-code-only 判定，评估是否需要同样的空跑/伪造防护。
- 模型补丁如何安全应用到干净检出并可重试：git apply 四级降级、失败后 `git checkout -- . ; git clean -fd`、反向检查已应用；Kiana 目前只有 solution 文件重置（native.rs:3-11 布局），没有 unified diff 应用路径。
- 运行产物如何支持事后复评：固定目录布局 + run.json 记录评测依据 + 从 test_output.txt 重算被判分；对照 kiana-evals 的 fingerprint + results.json 续跑（native.rs:44-56、700），研究两者在“输入变化导致结果失效”上的差异。

**不适合迁移**：
- Python + Docker daemon + HuggingFace datasets/modal 的依赖栈与镜像规模：Kiana 是 Rust 本地优先、单线程 LocalSet，直接移植会引入重复容器编排层与外部数据依赖，违反现有 kiana-evals 的 TS 行为保真目标。
- 50 余个仓库/框架专用 log parser 的维护模式：每个 parser 依赖具体测试框架输出格式（如 log_parsers/python.py:21-42 的 pytest 行扫描），Rust 侧应优先消费结构化结果，否则只是把正则债务搬进新语言。
- 结果缓存只按 run_id + instance_id、不看预测内容（run_evaluation.py:272-274；README.md:119；docs/faq.md:103）：同名 run 换补丁会静默复用旧报告，不能作为 Kiana 的恢复/缓存设计；kiana-evals 的 fingerprint 失效更安全。

**版本 / 证据 / 许可证风险**：
- 资料为浅克隆（reference_project/SWE-bench/.git/shallow 存在），只有单一 commit 快照，无法查看历史演进与作者意图；版本证据仅限当前树。
- 快照日期 2026-09-02（约 69 天前），仓库处于 v5 快速变更期；docs/reference/harness.md 仍描述 base/environment/instance 三层镜像，而 v5 源码已改为 ImageSpec 单 Dockerfile 构建（swebench/image_builder/image_spec.py:10、docker_build.py:35-97），文档声明与源码不一致，引用时以源码为准。
- Docker 执行路径（run_instance 的补丁应用、超时 kill、容器清理）在 tests/ 中没有单元测试覆盖；测试集中在 grading/parser/reporting（如 tests/test_grading_spoofed_output.py、tests/test_grading_marker_fallback.py），补丁应用链只有源码证据。
- 评测缓存语义危险：同 run_id 下即使预测 diff 改变也会复用 report.json（run_evaluation.py:272-274），README.md:119 与 docs/faq.md:103 已明示该行为。
- 部分 grading 逻辑自认是基准数据缺陷补丁：grading.py:61-79 专门兼容 SWE-bench_Verified 中 676 个截断的参数化 id，并带 TODO 承认放置位置不对；这是数据集维护成本，不应视为通用设计。
- SUITE_RAN 是逐测试 runner 维护的白名单正则（grading.py:31-50），新增框架可能把“跑了但零输出”误判为未运行，或把摘要文本误判为运行证据。
- 数据集/镜像来自 HuggingFace 与 Docker Hub，MIT 仅覆盖本仓库代码；数据与第三方依赖的许可证、可复现性不在仓库内保证。

#### appworld

- **路径**：`reference_project/appworld`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/StonyBrookNLP/appworld.git
- **Commit**：`42b5bcf3cd334fee33f0c37c02070a9f5807add5`（快照 2026-09-03）
- **许可证**：Apache-2.0
- **分类**：评测、Benchmark 与实验框架；**相关性**：low

**是什么**：面向交互式编码 Agent 的可控模拟应用世界与评测基准；README 宣称 9 应用 / 457 API（快照未含应用源码，未能核实）

**入口与调用链**：
- `reference_project/appworld/src/appworld/environment.py` · `AppWorld.execute / batch_execute`：Agent 与模拟世界交互的入口：静态安全校验、IPython 单元格执行、输出与异常归一化、API 调用预算、正常路径结束后的状态落盘与日志重写。
- `reference_project/appworld/src/appworld/evaluator.py` · `evaluate_task / TestTracker`：评测入口：加载任务初始 DB 与运行后的终态 DB，构造 ModelCollectionPair，执行任务自带的 evaluation.py，用 TestTracker 汇总每条 requirement 的通过/失败。
- `reference_project/appworld/src/appworld/serve/_mcp.py` · `run / _list_tools / _call_tool`：MCP 服务端入口：把 api_docs 中的每个应用 API 暴露为 '<app>__<api>' 工具，经 HTTP 或 stdio 传输转发到 remote_apis_url 指向的 API 服务器。

**核心机制**：
- **受限交互式代码执行：语法树 allow/deny 检查 + 运行时 monkeypatch + 超时与每交互 API 调用预算**：AppWorld.execute 先用 SafetyGuard.is_syntax_safe 做 AST 层检查：解析 import 是否落在 ALLOWED_MODULE_NAMES 内，并解析函数调用路径是否命中 DISALLOWED_FUNCTION_PATHS（builtins.open、os.system、subprocess.run 等）；随后 enable() 在进程内把危险函数替换为抛 PermissionError 的桩（time.sleep 改为 no-op、builtins.open 改为只读），执行后 disable() 还原。代码交给 IPython InteractiveShellEmbed.run_cell，stdout/stderr 由 capture_output 捕获；timeout_seconds 由 timeout_call 强制，超时统一返回 'Execution timed out after N seconds.'。正常路径在开始与结束时都 requester.reset_request_count()（environment.py:996、1096；早退分支只执行其中一次或都不执行），Requester.add_request 在超过 max_api_calls_per_interaction（默认 1000）时抛 NumRequestsLimitError。测试证明了超时、每交互调用上限与各禁用函数路径的行为（tests/package/test_appworld.py:164,390；tests/package/test_safety_guard.py:38,344）。注意：这是进程级全局 monkeypatch，不是隔离边界；README 明确警告这些措施不是 fool-proof，并另提供 Docker 镜像作补充隔离，且即使使用 Docker 仍建议保留两项检查（README.md:956-971）。（证据：`reference_project/appworld/src/appworld/environment.py:970`，证据等级：source）
- **世界状态=SQL 变更日志：每次 execute 后增量落盘，save_state/load_state 支持检查点**：DBChangesTracker 通过 SQLAlchemy 的 after_cursor_execute 监听，把 INSERT/UPDATE/DELETE/CREATE/DROP 语句与参数追加到内存列表；Database.save('changes') 把它写成 JSONL。AppWorld._save_state 在本地模式下以 format='changes' 调用 save_local_dbs（远程模式走 save_remote_dbs），把每个 app 的变更写到 output_db_home_path_on_disk/<app>.jsonl 并保存 model_hashes.json；本地正常执行路径结束时都会执行这一步（environment.py:1091；语法校验失败、语法错误、空代码等早退分支只写日志，不落盘状态）。save_state(state_id) 把当前状态以 changes 格式写入 output_checkpoints_directory/<state_id>，load_state 先 AppWorld.close_all()，再从 checkpoint 重新 ModelCollection.load 并重跑 preamble（environment.py:1335-1355）。source 侧实现见 environment.py:1279、apps/lib/models/db.py:40,153 与 apps/lib/apis/local_remote.py:147。测试 test_world_state_save_and_load 验证：执行删除卡片操作后变更日志增长、新建世界回到初始状态、checkpoint 重放得到完全相同的变更序列与终态（tests/package/test_appworld.py:512）。（证据：`reference_project/appworld/tests/package/test_appworld.py:512`，证据等级：test）
- **终态 diff 评测：任务自带 evaluation.py + start/end ModelCollectionPair + no-op 标签**：evaluate_task 加载任务的初始 DB 与 agent 运行后的 DB，构造 ModelCollectionPair（evaluator.py:485），向任务自带的 evaluation.py 传入 test、public_data、private_data、main_user、models 与 ground_truth_answer；评估代码用 test.case / test.answer 断言终态（README.md:853-880 的示例报告展示 music_player.is_playing 与 queue_songs 总时长断言；具体任务的 evaluation.py 在受保护 bundle 中，快照无法核实），并用 models.changed_model_names() 检测预期外的模型改动（附带损害；README.md:736、845）。TestTracker 的 test_data 带 no_op_fail / no_op_pass 标签：前者表示 agent 什么都不做时该断言必须失败，后者表示空操作也应通过（evaluator.py:110-123；README.md:775-792）。测试 test_world_evaluation_can_be_run 在未执行任何动作时评估，断言只有 no_op_pass 通过（tests/package/test_appworld.py:625）。这是 README.md:499 所称 'evaluation is state-based (database) and not process-based (code/APIs)' 的实现。（证据：`reference_project/appworld/src/appworld/evaluator.py:452`，证据等级：source）
- **API 目录到工具表面的投影：apis.<app>.<api>() 与 MCP '<app>__<api>' 工具共享同一份 api_docs**：ApiCollection.load 遍历 get_name_to_apis(app)（common/inspect.py:58 用 inspect 收集 FastAPI 路由 endpoint 对应的函数），为每个 app/api 生成 _wrap_api_request 闭包（collections/apis.py:19、178），模型侧表现为 apis.spotify.login(...)；同一批 API 经 ApiDocCollection.mcp()（collections/api_docs.py:185）生成 MCP Tool 的 name/description/inputSchema/outputSchema，_list_tools 逐个返回，_call_tool 把 '<app>__<api>' 拆回 app/api 后调用（serve/_mcp.py:360-395）。MCP 服务端用 wrap_response=True 把任意返回形状包成 dict（serve/_mcp.py:348），客户端在 remote_mcp_url 模式下自动 unwrap_response=True 还原（requester.py:309-314）；并按 MCP SDK 1.x/2.x 的 inputSchema/outputSchema/structuredContent 字段差异做兼容分支。状态仍由独立的 remote APIs 服务器持有，MCP 服务端本身 skip_setup=True（serve/_mcp.py:351）。（证据：`reference_project/appworld/src/appworld/serve/_mcp.py:360`，证据等级：source）

**关联 Kiana 模块**：`kiana-evals`、`kiana-codemode`、`kiana-durable`、`kiana-mcp`

**Kiana 当前状态**：Kiana 已有同类能力：kiana-evals 的 native task suite 为每个 trial 重置隔离 workspace，用 kiana-sandbox 的 workspace-write 策略执行 testCommand，记录 tools/tokens/pass@k，并支持 fingerprint 复用与 replay；kiana-codemode 执行模型写的 JS，带 CancellationToken、deadline、max_output_tokens 与 inline/worker/remote 三种 sandbox；kiana-durable 在 codemode 上做写前 journal 与确定性重放，重启后不重复执行已记录的嵌套工具调用；kiana-mcp 只实现客户端。检索 crates/kiana-evals/src（native.rs、report.rs、harness.rs）、crates/kiana-session-core/src（recovery.rs、session_manager.rs）、crates/kiana-durable/src（codemode、harness）后，现有实现中未找到：基于终态状态 diff 的任务断言、no-op baseline（no_op_fail/no_op_pass）标签，以及把任意工具/API 副作用序列化为可离线复算日志的通用机制。（证据：`crates/kiana-evals/src/native.rs:1; crates/kiana-evals/src/native.rs:553; crates/kiana-evals/src/native.rs:711; crates/kiana-evals/src/native.rs:784; crates/kiana-codemode/src/types.rs:1001; crates/kiana-codemode/src/source.rs:95; crates/kiana-codemode/src/lib.rs:47; crates/kiana-durable/src/codemode/codemode.rs:21; crates/kiana-mcp/src/lib.rs:36`）

**与 Kiana 问题的契合**：无直接对应。AppWorld 解决的是“在一个可控、有状态的模拟应用世界里评测交互式编码 / 函数调用 Agent”，Kiana 不运行这类世界，也没有对应的 Python/FastAPI/SQLModel 层；其执行沙箱、权限边界与持久化在 Kiana 已有更强或更贴合的实现。唯一可迁移的是评测方法论：以终态状态断言替代对调用路径的检查，并用 no-op baseline 排除“什么都不做也能通过”的任务；这能与 kiana-evals 的 testCommand 验证互补，但不足以支撑引入新架构，因此 relevance 定为 low。

**值得研究**：
- kiana-evals native suite 的任务有效性校验：是否引入 no-op baseline（no_op_fail / no_op_pass）来检测“空洞解法也能通过”的任务；对照 evaluator.py:110-123 的标签逻辑与 tests/package/test_appworld.py:625 的空操作评估结果，设计 Kiana 侧任务自检。
- 把“终态状态 diff”作为评测证据：研究 ModelCollectionPair(start/end) 与 changed_model_names()（evaluator.py:480-495、collections/models.py:280,359）如何映射到 coding agent 的 workspace 起始快照 vs 结束快照，以及如何检测 testCommand 未覆盖的附带文件改动。
- 交互轨迹的可审计性：api_calls.jsonl 与 environment_io.md 每次交互后全量重写（RequestTracker.save 覆盖写，requester.py:115-120；environment_io.md 以 'w' 重写，environment.py:1137-1162），对照 kiana-durable 的 codemode journal，明确哪些副作用记录足以离线复算/审计一次任务、哪些必须依赖状态快照。

**不适合迁移**：
- 进程级 Python monkeypatch 安全守卫（SafetyGuard.enable 直接改写 builtins/os/subprocess 的全局函数）不应移植：它假设单世界单进程，与 Kiana 的 bwrap/Landlock 进程沙箱相比是更弱的隔离，Rust 侧也没有等价机制。
- IPython InteractiveShellEmbed + FastAPI TestClient + SQLModel 的世界实现是 Python 生态特有；Kiana codemode 用 QuickJS wasm + worker 线程，已覆盖“执行模型写的代码并调用工具”的需求且边界更清晰。
- 数据库状态回滚（save_state/load_state）只适用于模拟世界，README 自己标注任意回滚会给 agent 不公平优势（README.md:682）；Kiana 的会话恢复明确不重放 mutating 工具，不应引入任意回滚语义。

**版本 / 证据 / 许可证风险**：
- 快照不完整：src/appworld/apps/ 下只有 lib/ 与 __init__.py，9 个用户应用与 admin/supervisor/api_docs 的实现（.gitignore:116-127）以及 app 级测试（tests/package/apps，.gitignore:129）位于 Git LFS 指针 bundles（131B 的 src/appworld/.source/apps.bundle、tests.bundle）；generate/.source/data.bundle、tasks.bundle 同样是 LFS 指针（分别指向 1508806B 与 163959B 的 LFS 对象），benchmark 任务数据也无法核验。src/appworld/common/crypto.py:192 明确拒绝 LFS 指针；未执行（也不允许执行）参考仓库的 appworld install，因此 457 API、ORM 细节、app 测试与任务数据无法从源码核实，相关结论只能停留在 engine 层或 README（docs/inference 级）。
- 快照为浅克隆：git rev-parse --is-shallow-repository 返回 true，.git/shallow 只含 42b5bcf3cd334fee33f0c37c02070a9f5807add5，git rev-list --count HEAD 为 1 且无 tag；无法用 git log/blame 追溯设计演进，也无法确认 2026-09-03 快照之后上游是否变化（禁止联网核对），本条目所有结论只对该 commit 负责。
- 版本为 0.2.0.dev0 预发布（pyproject.toml:3）；manifest 快照日期 2026-09-03、snapshot_age_days=68（距 2026-11-10），且代码内同时兼容 MCP SDK 1.x/2.x（serve/_mcp.py:358-385），说明协议面仍在变动。
- 引擎是进程内单世界设计：freezegun 时间冻结是进程级设置，测试禁止 xdist 并行（tests/package/test_appworld.py:36-41），并行化指南要求一个 server 进程同一时刻只能持有一个 world（guides/parallelizing_worlds.md:79-83）；这与 Kiana 单线程 LocalSet 的并发模型差异大，直接借鉴会引入全局可变状态。
- 评测是任务生成器的产物（每个任务自带 evaluation.py / solution.py），属 benchmark 专用而非通用验证框架；若据此改造 kiana-evals，需要自行定义状态断言、任务有效性与附带损害检查。
- README 宣称的 9 应用 / 457 API 在快照中是 docs 级证据；代码 APP_NAMES 列出 11 个名字（9 个用户 app 加 supervisor/api_docs，apps/__init__.py:26-37），数量与宣称不矛盾，但实际 app 源码缺失导致无法独立复核。
- 许可证字段 Apache-2.0 只精确适用于 public portion：LICENSE:2 为 Apache License 2.0、pyproject.toml:6 也标 Apache-2.0，manifest 的 license_special=false；但 README.md:333-338、1604-1618 把 app/API 实现、任务 solution/evaluation 与任务数据划为 protected portion，虽同样以 Apache-2.0 发布，却附加要求其公开再分发（含衍生品）必须保持加密格式；README.md:338 还要求不要把 bundle 解出的明文内容发布到网上。后续若复用受保护代码或数据，不能只按根目录的 Apache-2.0 处理；本快照因 LFS 指针未含这些内容。

#### inspect_ai

- **路径**：`reference_project/inspect_ai`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/UKGovernmentBEIS/inspect_ai.git
- **Commit**：`887f00436b130efbe38f389ab88262362babcc21`（快照 2026-11-08）
- **许可证**：MIT
- **分类**：评测、Benchmark 与实验框架；**相关性**：medium

**是什么**：UK AISI 的 Python LLM 评测框架：Task/Solver/Scorer 管线、沙箱工具、评测日志与崩溃恢复。

**入口与调用链**：
- `reference_project/inspect_ai/src/inspect_ai/_eval/eval.py` · `eval() / eval_async()`：公开评测入口：解析模型、Task、日志与并发参数，组装 eval set，逐任务调用 task_run 产出 EvalLog；eval_retry 在重试前对 status=started 的日志做机会性恢复。
- `reference_project/inspect_ai/src/inspect_ai/_eval/task/run.py` · `task_run() / task_run_sample()`：单任务/单样本执行调度：样本队列与信号量、sandbox 生命周期、fail_on_error、limits、solver plan、scorer 与日志 flush；task_run_sample 以 error-retry 循环做 attempt，并在重试时解析最近一次已提交 checkpoint。
- `reference_project/inspect_ai/src/inspect_ai/agent/_react.py` · `react()`：内置 ReAct agent：模型↔工具循环、submit 工具、attempts、compaction、approval/review，并在轮次边界接入 checkpointer；既可作为顶层 solver，也可作为 handoff 子 agent。

**核心机制**：
- **Task/Solver/Chain 管线与 TaskState**：Task 把 dataset、setup、solver、cleanup、scorer、sandbox、checkpoint 组合成一个评测单元；solver 是 `(TaskState, generate) -> TaskState` 的可组合函数，Chain 顺序执行并在 `completed=true` 时提前终止，每步包一层 solver transcript span；默认 solver `generate()` 内是模型→tool_calls→execute_tools→tool messages 的循环，直到没有工具调用或命中 message/token/cost/turn/time/working limits。TaskState 是样本唯一可变状态，持有 messages、tools、output、limits 与 sample-scoped store。（证据：`reference_project/inspect_ai/src/inspect_ai/solver/_chain.py:95；reference_project/inspect_ai/src/inspect_ai/solver/_task_state.py:134；reference_project/inspect_ai/src/inspect_ai/_eval/task/generate.py:11；reference_project/inspect_ai/src/inspect_ai/solver/_plan.py:96`，证据等级：source）
- **分阶段并行工具执行：per-tool parallel + serial barrier**：`execute_tools()` 先按 `ToolDef.parallel`（默认 False，见 tool/_tool_def.py:294）计算每个调用是否可并行，再把连续的 parallel 调用合成一个并发 stage，serial 调用各自成 stage 作为 barrier，从而在保留模型声明顺序的前提下只并发无状态调用。stage 内每个调用有独立取消作用域与 ToolEvent；工具错误映射为 ToolCallError 写进 ChatMessageTool.error 与事件，交给模型而不是中止样本；未处理异常会取消同 stage 兄弟。fail-fast 是消息元数据 `tool_calls_fail_fast` 驱动的特例（Anthropic computer toolset），失败后跳过本批后续同名调用。（证据：`reference_project/inspect_ai/src/inspect_ai/model/_call_tools.py:394；reference_project/inspect_ai/src/inspect_ai/model/_call_tools.py:406；reference_project/inspect_ai/src/inspect_ai/model/_call_tools.py:458；reference_project/inspect_ai/src/inspect_ai/model/_call_tools.py:813；reference_project/inspect_ai/src/inspect_ai/tool/_tool_def.py:144`，证据等级：source）
- **样本 checkpoint 提交点与 resume 协议**：在 turn/token/time 触发点把样本状态快照写成 `ckpt-NNNNN.json`（快照本体可放在 restic 仓库）；扫描时从最大 id 向下，第一个能完整解析为 Checkpoint 的文件即提交点，torn write 被静默跳过。`resolve_resume_checkpoint` 只扫描当前 attempt 自己的 checkpoint 目录：最新提交点 `trigger=agent_complete` 时 attempt=`resume_for_scoring`（只重跑评分），否则 `resume`（继续 agent loop）。agent 在轮次边界调用 `checkpointer().tick()`，`on_resume` 产生的 ResumeReport 由 agent 决定是否注入模型上下文。（证据：`reference_project/inspect_ai/src/inspect_ai/util/_checkpoint/_layout/sample_checkpoints_dir.py:138；reference_project/inspect_ai/src/inspect_ai/util/_checkpoint/resume.py:22；reference_project/inspect_ai/src/inspect_ai/util/_checkpoint/checkpointer.py:34；reference_project/inspect_ai/src/inspect_ai/util/_checkpoint/checkpointer.py:72；reference_project/inspect_ai/src/inspect_ai/util/_checkpoint/checkpointer.py:105；reference_project/inspect_ai/src/inspect_ai/agent/_react.py:274；reference_project/inspect_ai/src/inspect_ai/_eval/task/run.py:2848`，证据等级：source）
- **评测日志与实时样本缓冲的双源崩溃恢复**：`.eval` 是 Zip journal：log_start 写 `_journal/start.json`，flush 时写入样本与 `summaries_N.json`；未 flush 的实时样本同时写入独立 SQLite sample buffer（samples/events/attachments 表）。硬崩溃后日志 status 停在 `started`；`recover_eval_log_async` 以日志中已 flush 的样本为基础，用 buffer 的 summary+事件流重建未 flush 样本。同一个 sample key 默认以日志记录为权威，仅当 buffer 条目开始时间晚于日志记录结束时间时由 buffer 覆盖（`_superseded_by_buffer`）。`incomplete_action=retry/error` 决定 crash 时仍在运行的样本如何处置；`eval_retry` 在重试前机会性恢复崩溃日志。（证据：`reference_project/inspect_ai/src/inspect_ai/log/_recover/_api.py:202；reference_project/inspect_ai/src/inspect_ai/log/_recover/_api.py:407；reference_project/inspect_ai/src/inspect_ai/log/_recorders/buffer/database.py:170；reference_project/inspect_ai/src/inspect_ai/log/_recorders/eval.py:127；reference_project/inspect_ai/src/inspect_ai/_eval/eval.py:1747`，证据等级：source）

**关联 Kiana 模块**：`kiana-evals`、`kiana-agent-core`、`kiana-session`、`kiana-session-core`、`kiana-durable`

**Kiana 当前状态**：kiana-evals 是 TS 私有 packages/evals 的行为级移植：Docker 镜像 + Vitest 用例矩阵，EvalTask=(用例,变体,模型,run)，按任务串行跑容器并把 observations.jsonl 全量重写；现有实现中没有 solver/scorer/TaskState 一类可组合评测管线。kiana-agent-core 已有工具级/配置级 ToolExecutionMode，但判定是“任一工具 Sequential → 整批顺序”，没有 Inspect 的 stage/barrier/fail-fast；工具错误同样转为模型可见结果。kiana-session-core 有崩溃后 RecoveryClass 分类（InterruptedPrompt/InterruptedTurn/DegradedHistory 等）、原子整文件重写与跨进程 writer lease，但没有 sample/transcript 级 checkpoint 提交点：分类只读 transcript 尾部并按类修复，不扫描历史快照序列，也没有 resume/resume_for_scoring 的恢复目标区分。kiana-session 另有私有 git checkpoint（checkpoint/mod.rs）：在 mutating tool 前对 workdir 做树快照，按 (turn_id, workdir) 去重、metadata 临时文件+rename 原子落盘，restore 前再做事务快照并支持 rollback；per-workdir agent-write ledger 使 restore 只还原 agent 最后写入且当前未被用户手改的文件。但它是文件树级、通过显式 restore_checkpoint 调用，continuity 默认关闭（KIANA_CONTINUITY/settings），不保存消息/样本状态，也不参与进程重启时的自动 resume。kiana-durable 有 Storage 原子提交与任务级 resume，compaction 任务用 phase checkpoint；这些服务于 durable 任务调度，未覆盖 agent turn 级样本恢复。（证据：`crates/kiana-evals/src/lib.rs:1；crates/kiana-evals/src/plan.rs:117；crates/kiana-evals/src/cli.rs:837；crates/kiana-agent-core/src/agent_loop.rs:1889；crates/kiana-agent-core/src/types.rs:349；crates/kiana-session-core/src/recovery.rs:60；crates/kiana-session-core/src/session_manager.rs:5306；crates/kiana-session-core/src/session_writer_lease.rs:1；crates/kiana-session/src/checkpoint/mod.rs:1；crates/kiana-session/src/checkpoint/mod.rs:73；crates/kiana-session/src/checkpoint/mod.rs:339；crates/kiana-session/src/checkpoint/mod.rs:364；crates/kiana-session/src/checkpoint/ledger.rs:107；crates/kiana-session/src/checkpoint/ledger.rs:165；crates/kiana-session/src/continuity.rs:584；crates/kiana-session/src/continuity.rs:596；crates/kiana-session/src/agent_session/tool_policy.rs:52；crates/kiana-session/src/agent_session/tool_policy.rs:76；crates/kiana-session/src/agent_session/recovery_api.rs:123；crates/kiana-session/tests/checkpoint.rs:251；crates/kiana-session/tests/continuity_wiring.rs:240；crates/kiana-durable/src/types.rs:3925；crates/kiana-durable/src/harness/compaction.rs:272`）

**与 Kiana 问题的契合**：Inspect 的通用评测编排对 Kiana 不构成直接对标：kiana-evals 的目标是复刻 TS 私有 evals 的字节稳定产物与 Docker/Vitest 流程，引入 Task/Solver/Scorer 会形成第二套评测运行时。两个子问题与 Kiana 当前工作直接相关：(1) 崩溃后“已提交到哪一步”的判定与恢复目标区分——kiana-session 已有 workdir 树级私有 git checkpoint 与 agent-write ledger（显式 restore、默认关闭），kiana-session-core 已有 transcript 尾部分类修复、原子重写与 writer lease，但没有 sample/transcript 级提交点，也没有区分“agent loop 未完成”与“只需重算后处理”的恢复目标；Inspect 的提交点语义可作为对照证据，但不能据此判定 Kiana 缺少 checkpoint 能力。(2) 工具批次的顺序与并发语义——Kiana 现有 batch-level Sequential 更粗，Inspect 的 per-tool stage 可作为评估替代方案的依据，但改变并发顺序会触及 TS 行为保真。kiana-evals 的 observations.jsonl 是非原子全量重写，崩溃窗口可能丢观测，但评测结果可重跑，收益低于会话数据，只列为研究项而非迁移项。

**值得研究**：
- 崩溃提交点与现有 checkpoint 的分层：Kiana 已有 kiana-session 的 workdir 树级私有 git checkpoint（mutating tool 前、per-turn/per-workdir 去重、原子 metadata、restore 事务）与 agent-write ledger；差距只在 transcript/sample 级提交点。对照 scan_latest_committed_checkpoint 的“最高可解析 ckpt 文件即提交点、torn write 静默跳过”，验证现有 session 原子整文件重写（session_manager.rs:5306）与 writer lease 在写到一半、rename 前后、lease 释放前后的可见状态；重点是“已完成但未落盘/未确认”的 turn 如何幂等恢复、避免重复工具副作用，而不是再实现一套 workdir checkpoint。
- 恢复目标与重放策略：Inspect 区分 resume（agent loop 未完成）与 resume_for_scoring（agent 已完成、评分崩溃），并允许 on_resume 返回结构化 ResumeReport；Kiana 的 RecoveryClass 按 transcript 尾部形态分类（Clean/InterruptedPrompt/InterruptedTurn/DegradedHistory），checkpoint restore 只处理文件树且需显式调用。可用于检验 RecoveryClass 是否把“transcript 可继续”和“只需重算后处理”混为一类，以及已有的 ReplayPolicy::Never/Safe（crates/kiana-agent-core/src/types.rs:435）应如何参与恢复决策。
- 工具批次调度：比较 Inspect 的 per-tool parallel + serial barrier 与 Kiana “任一 Sequential 即整批顺序”的语义差异，列出哪些工具组合会改变执行顺序/事件顺序/副作用交错；作为是否引入 stage 调度的决策依据（默认不采纳以保 TS 保真，只借鉴调度规则）。
- 复用边界：若决定补 transcript/sample 级恢复，先评估扩展现有 kiana-session CheckpointManager（同一 state 目录、同一 ledger/事务恢复模型）或与 kiana-session-core 的 RecoveryClass 合并，而不是新增第三套 checkpoint/resume 机制；Inspect 的 sample checkpoint 与 Kiana 的 workdir checkpoint 处于不同层，不能直接对应。

**不适合迁移**：
- Task/Solver/Scorer 通用评测框架：kiana-evals 是 TS 私有 packages/evals 的行为级移植（Docker 镜像 + Vitest discovery/报告，字节稳定契约），引入通用 solver/scorer 会形成第二套评测运行时并改变既有产物，收益不足。
- restic 快照 + sandbox host egress 的 checkpoint 存储实现：依赖 restic 二进制、沙箱上下文与 host 目录复制；Kiana 的 kiana-sandbox/kiana-env 契约不同，整套实现成本远高于其可迁移的提交点语义。
- anyio task group / cancel scope 的并发与取消模型：与 Kiana 的 tokio LocalSet（!Send）+ CancellationToken 不同，不能照搬实现；只能借鉴 stage/barrier 的调度规则。

**版本 / 证据 / 许可证风险**：
- 证据覆盖有限：只精读 `_eval`、`solver`、`agent/_react.py`、`model/_call_tools.py`、`util/_checkpoint`、`log/_recover`、`log/_recorders` 与 `tool/_bash_session.py`，未通读 provider、sandbox、viewer 等目录；checkpoint 的 restic 快照行为未实际运行验证（只读约束）。
- 机制边界：fail-fast 并非通用工具属性，而是 `TOOL_CALLS_FAIL_FAST` 消息元数据（Anthropic computer toolset 写入，_call_tools.py:146-150、anthropic.py:4495-4497）；checkpoint 快照依赖 restic 仓库和沙箱文件复制，设计文档 `design/checkpoint-snapshot-strategy.md` 未完整审阅，不能把文档宣称当成已验证实现。
- 测试证据：`tests/model/test_parallel_tools.py:183`（serial barrier）、`:1139`（fail-fast 跳过）、`tests/checkpoint/test_sample_checkpoints.py:270`/`:485`（torn checkpoint 跳过）、`tests/log/test_recover_e2e.py:482`/`:550`（崩溃前未 flush、buffer 与日志重复样本）证明的是 Inspect 自身语义，不证明迁移到 Kiana 的收益或与 TS 行为保真兼容。
- 重复实现风险：把 checkpoint/resume 引入 kiana-session-core 会与现有 RecoveryClass 分类、ExecutionController claim 机制以及 kiana-session 的 CheckpointManager/agent-write ledger 重叠；必须先明确是扩展现有层次还是新增 transcript 级提交点，否则会出现两套恢复语义。把 solver 抽象引入 kiana-evals 会与 Docker/Vitest 主流程重复。
- 兼容性/行为风险：Inspect 的 per-tool parallel 允许同一 assistant 消息里 serial 与 parallel 混排；kiana-agent-core 目前“任一 Sequential 即整批顺序”，改变调度会改变事件顺序与副作用交错，违反 TS 行为保真目标，需 ADR 明确是否只借鉴不采纳。
- 恢复去重依赖跨 attempt 时钟一致性（`_recover/_api.py:424-428` 自述），若移植该规则需定义可比时间戳，否则会选错权威记录。
- 许可证与版本：manifest 标 MIT，`LICENSE:1` 与 `pyproject.toml` 的 `fallback_version = 0.3.288` 一致；snapshot 仅 2 天，无版本过期。参考库为只读，未执行安装/构建脚本，未联网。
- 浅克隆：git rev-parse --is-shallow-repository 为 true，.git/shallow 仅含 887f00436b130efbe38f389ab88262362babcc21，git rev-list --count HEAD 为 1；无法查看历史与 blame，也无法追溯 checkpoint/resume 机制的引入时间与历史修复。本条目所有源码、行号与测试结论只对该 commit 快照负责。
- 本轮只读：未运行参考仓库的任何测试/构建脚本；test 级证据仅表示测试代码存在并断言了该行为，不代表当前快照上测试通过。

#### tau2-bench

- **路径**：`reference_project/tau2-bench`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/sierra-research/tau2-bench.git
- **Commit**：`033bf082f48e4a3c6a1256208e93cf2ce9c3bb6f`（快照 2026-11-04）
- **许可证**：MIT
- **分类**：评测、Benchmark 与实验框架；**相关性**：low

**是什么**：面向客服工具型 Agent 的评测基准：多领域工具环境、用户模拟器、可复现批量运行与多维评分。

**入口与调用链**：
- `reference_project/tau2-bench/src/tau2/runner/batch.py` · `run_tasks (line 1010)`：批量运行入口：prepare_batch 校验配置并从 checkpoint 恢复，构造 WorkQueue，用 max_concurrency 个线程消费 work unit，每个 unit 经 run_unit/run_single_task 执行并在完成时调用 save_fn 落盘。
- `reference_project/tau2-bench/src/tau2/orchestrator/orchestrator.py` · `BaseOrchestrator.run / Orchestrator.step (line 274 / 840)`：单次模拟模板方法：initialize → while not done: step → _check_termination → _finalize；step 依据 from_role/to_role 在 agent、user、environment 三者间传递消息或执行工具。
- `reference_project/tau2-bench/src/tau2/environment/environment.py` · `Environment.get_response / Environment.set_state (line 473 / 293)`：工具执行与状态接口：get_response 捕获所有异常并包装成 ToolMessage(error=True)；set_state 从记录的消息历史重放工具调用以重建环境状态，供初始化与评测使用。

**核心机制**：
- **半双工 orchestrator 的角色状态机与终止记账**：BaseOrchestrator.run 是模板方法，循环调用 step 后在 _check_termination 里检查 max_steps、num_errors、timeout；只有 to_role != ENV（不在等待环境响应）时才检查，避免把环境执行计为一次越界。Orchestrator.step 用 from_role/to_role 决定下一条由 agent、user 还是 environment 生成，工具调用则在 AGENT/USER -> ENV 分支执行并将 ToolMessage 追加进 trajectory。终止原因（AGENT_STOP/USER_STOP/MAX_STEPS/TOO_MANY_ERRORS/AGENT_ERROR/USER_ERROR/TIMEOUT）写入 SimulationRun。另有 validate_communication 可选校验：空消息或同时含文本与 tool_calls 的消息会判为 AGENT_ERROR/USER_ERROR。（证据：`reference_project/tau2-bench/src/tau2/orchestrator/orchestrator.py:274; reference_project/tau2-bench/src/tau2/orchestrator/orchestrator.py:755; reference_project/tau2-bench/src/tau2/orchestrator/orchestrator.py:840; reference_project/tau2-bench/src/tau2/orchestrator/orchestrator.py:715`，证据等级：source）
- **工具执行统一错误信封 + 历史轨迹状态重放**：get_response 对 make_tool_call 的全部异常统一转为 `Error: {e}` 文本并置 error=True，保证一次工具失败不会中断模拟。set_state 重放已记录 trajectory 时只重新执行 mutating 工具（其副作用需要重建）：显式 rejected 的调用跳过（orchestrator 拦截、未执行），未知工具名按 no-op（与实时环境返回 error=True 且不改状态一致），非 mutating 工具跳过；重放结果与记录 ToolMessage 做 JSON 比较，strict=True 不一致即抛错，strict=False 只告警但状态变更照常应用。工具是否 mutating 由装饰器声明的 ToolType/mutates_state 决定，默认 WRITE→mutating，找不到时安全回退为 mutating。（证据：`reference_project/tau2-bench/src/tau2/environment/environment.py:473; reference_project/tau2-bench/src/tau2/environment/environment.py:374; reference_project/tau2-bench/src/tau2/environment/environment.py:389; reference_project/tau2-bench/src/tau2/environment/environment.py:396; reference_project/tau2-bench/src/tau2/environment/environment.py:407; reference_project/tau2-bench/src/tau2/environment/environment.py:130; reference_project/tau2-bench/src/tau2/environment/toolkit.py:80`，证据等级：source）
- **Checkpoint 保存/恢复：原子替换、完成键去重与目录格式完整性**：create_checkpoint_fns 的 save_fn 以 (trial, task_id, seed) 为完成键：json 格式先读出现有 results.json，发现同键则告警跳过；写入一律 mkstemp 到同目录后 os.replace 原子替换。dir 格式把每个 SimulationRun 单独写 simulations/<sim.id>.json，并在 results.json 的 simulation_index 中维护索引，元数据同样临时文件+replace 更新；Results.load 对 index 与磁盘文件做 missing/extra 双向校验。try_resume 以非 INFRASTRUCTURE_ERROR 的模拟构成 done_runs，删除 infra 错误模拟以便重跑，并拒绝任务被删除/修改或 benchmark 契约变化的恢复。（证据：`reference_project/tau2-bench/src/tau2/runner/checkpoint.py:314; reference_project/tau2-bench/src/tau2/runner/checkpoint.py:379; reference_project/tau2-bench/src/tau2/runner/checkpoint.py:438; reference_project/tau2-bench/src/tau2/runner/checkpoint.py:460; reference_project/tau2-bench/src/tau2/data_model/simulation.py:1337; reference_project/tau2-bench/src/tau2/runner/checkpoint.py:238`，证据等级：source）
- **评测：先判终止合法性，再按 reward_basis 乘性组合多分量 reward**：evaluate_simulation 只对 AGENT_STOP/USER_STOP 评分，其它终止原因直接 reward=0 并写明原因。EnvironmentEvaluator 把完整 trajectory 重放进一个新 environment 得到预测状态，同时用任务初始状态 + 黄金 actions 构造 gold environment，比较 agent/user DB 的 pydantic 哈希得到 db_reward；env assertions 逐条乘积。最终 reward 初始为 1.0，仅对 task.evaluation_criteria.reward_basis 中列出的分量（DB/ENV_ASSERTION/ACTION/COMMUNICATE/NL_ASSERTION）相乘，因此未声明的基础项不会隐式归零。（证据：`reference_project/tau2-bench/src/tau2/evaluator/evaluator.py:122; reference_project/tau2-bench/src/tau2/evaluator/evaluator.py:233; reference_project/tau2-bench/src/tau2/evaluator/evaluator_env.py:89; reference_project/tau2-bench/src/tau2/evaluator/evaluator_env.py:107; reference_project/tau2-bench/src/tau2/evaluator/evaluator_env.py:122; reference_project/tau2-bench/src/tau2/environment/db.py:28`，证据等级：source）

**关联 Kiana 模块**：`kiana-session-core`、`kiana-session`、`kiana-agent-core`、`kiana-evals`

**Kiana 当前状态**：Kiana 已有与 tau2 checkpoint/replay 相邻但语义不同的实现：(1) kiana-session-core::recovery 对会话尾部中断做只读分类，InterruptedTurn 时合成 failed tool result，明确绝不重新执行任何工具（尤其 mutating）；(2) SessionManager.rewrite_file 已使用临时文件 + fsync + rename + 父目录同步的原子重写，并有 writer lease；(3) kiana-session 有 execution claim（attempt 计数、recover/terminalize）与 git checkpoint + mutating 工具名硬编码分类；(4) kiana-evals 是文档评测运行器，严格串行跑容器任务、每完成一个全量重写 observations.jsonl，没有按任务身份 resume，也没有并发/超时。Kiana 侧未找到“重放历史工具调用重建外部环境状态并比对记录输出”的机制：recovery 是请求视图修复而非环境重建。（证据：`crates/kiana-session-core/src/recovery.rs:11; crates/kiana-session-core/src/recovery.rs:504; crates/kiana-session-core/src/session_manager.rs:5306; crates/kiana-session/src/checkpoint/mod.rs:67; crates/kiana-session/src/execution.rs:384; crates/kiana-evals/src/cli.rs:812; crates/kiana-evals/src/cli.rs:816`）

**与 Kiana 问题的契合**：弱到中。tau2 是客服工具 Agent 的 benchmark 框架，不是 coding agent；其数据库状态重放评分在 Kiana 没有对应产品面，而且会与 Kiana recovery 的“绝不重复 mutating 副作用”原则冲突。真正可对照的是两个工程问题：评测运行器的完成集合/resume/原子落盘（Kiana evals 目前串行且无 resume），以及工具副作用分类（Kiana 用硬编码 MUTATING_TOOL_NAMES 与未被消费的 ReplayPolicy，tau2 用工具定义处的显式声明）。这两点都不足以直接改变 Kiana 架构，故 relevance 定为 low。

**值得研究**：
- kiana-evals 若要支持中断后续跑：研究 tau2 的完成键 (task/trial/seed) 语义、infra-error 结果不进入完成集合、resume 时拒绝任务/契约变化的做法；需先确认是否允许偏离 TS `packages/evals` 的字节级产物契约。
- 轨迹审计/离线重评的跳过规则：tau2 对 rejected、未知工具、非 mutating 工具分别 skip/no-op，并对重放输出做 strict/lenient 比较；可研究把这套分类用于 Kiana 的离线转录评估，而不是在线恢复。
- 工具副作用声明：对比 tau2 在工具定义处标注 ToolType/mutates_state 与 Kiana 的 MUTATING_TOOL_NAMES 硬编码名单、以及 agent-core 中未被读取的 ReplayPolicy('never'|'safe')，评估是否需要一个单一事实源来驱动 checkpoint、权限与重放。

**不适合迁移**：
- Python 反射式工具生成（inspect.signature + docstring_parser + pydantic create_model）与 Kiana 必须对齐 TS 的工具 schema/描述不兼容，不能复制到 kiana-tools。
- DB 哈希评分、全双工语音、LLM judge 等客服 benchmark 专用评测面在 Kiana 没有对应产品闭环，引入只会增加空模块。
- 重放历史 mutating 工具以重建状态会真实重复文件系统副作用，违反 kiana-session-core recovery 的绝不重执行原则（crates/kiana-session-core/src/recovery.rs:11）；若使用只能限于隔离沙箱/副本。

**版本 / 证据 / 许可证风险**：
- 快照为浅克隆（reference_project/tau2-bench/.git/shallow 存在），无法追溯 checkpoint/replay 机制的历史演进与旧格式兼容路径。
- 仓库版本 2.0.0（pyproject.toml:7），README 宣称的 text/voice/benchmark 矩阵与代码常量未逐一核对，README 只能作线索。
- 本轮只追踪半双工 text 链路（runner→orchestrator→environment→evaluator），voice/full-duplex/judges/gym 未研究，不能外推。
- 用户模拟器与 LLM judge 使评测结果依赖外部模型，仓库内测试多为离线 mock；论文/leaderboard 数字不能作为机制收益证据。
- 测试覆盖了 unknown-tool no-op、rejected 不重放、strict 标记（tests/test_environment.py:555/664）和 duplicate/infra-error resume（tests/test_checkpoint.py:68），但未覆盖写入过程中崩溃（kill between mkstemp and os.replace）与跨进程并发写的窗口，恢复论证仍有证据缺口。
- 许可证判断正确：LICENSE 首行为 'MIT License'，无附加限制；仅需保留版权声明。
- 本轮只读：未运行参考仓库的任何测试/构建脚本；test 级证据仅表示测试代码存在并断言了该行为，不代表当前快照上测试通过。

<a id="repo-cat-10"></a>
### 编码 Agent 与自主代理参照实现

#### AutoGPT

- **路径**：`reference_project/AutoGPT`
- **类型**：开源仓库（其他/多语言）
- **仓库**：https://github.com/Significant-Gravitas/AutoGPT.git
- **Commit**：`9cb76f9026d388c9bf2e098af2beae1cc864f055`（快照 2026-11-05）
- **许可证**：MIT + Polyform Shield（autogpt_platform/ 为 Polyform Shield）
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：low

**是什么**：AutoGPT 平台：Block 图工作流执行 + Copilot 聊天/后台子任务/可重放事件流。

**入口与调用链**：
- `reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/executor/processor.py` · `CoPilotProcessor.execute (line 521)`：RabbitMQ 消费者入口：从 copilot 队列取一个 CoPilotExecutionEntry，按 entry 选择 SDK / baseline / dummy engine（processor.py:874-966），执行一个聊天 turn 并通过 stream_and_publish 把事件写入 Redis Stream；取消用 threading.Event，取消宽限期后强制 fail-close。
- `reference_project/AutoGPT/autogpt_platform/backend/backend/executor/manager.py` · `execute_graph (line 318)`：图执行器入口：ExecutionManager 从 graph_execution_queue_v2 取 GraphExecutionEntry，交给线程池中的 ExecutionProcessor.on_graph_execution（manager.py:1342），按 DB 中的 GraphExecution/NodeExecution 状态续跑 DAG；取消走独立 fanout 队列。
- `reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/baseline/service.py` · `stream_chat_completion_baseline (line 1839)`：baseline 引擎的 agent loop：OpenAI 兼容流式响应 → tool_calls → 执行工具 → 结果回填 → 重复，受 agent_max_turns 限制；调用方给出的注释明确这是 Claude Agent SDK 不可用时的 fallback（service.py:1855-1860）。

**核心机制**：
- **写隔离的工具调用批次（runs_alone）与最后一轮强制收尾**：tool_call_loop 每轮调用 LLM，无 tool_calls 即自然结束；多个 tool_calls 默认用 asyncio.gather 并发，但 _batches 会把 runs_alone 判为真的调用单独成批，批与批之间保持源顺序、批内仍可重叠，因此写文件工具不会与它前后的读调用交叠。baseline 传入 writes_files，按工具类属性（BaseTool.writes_files，bash_exec/workspace_files/skills 等为 True）或 run_capability 的派发目标解析。最后一轮（iteration == max_iterations）追加 last_iteration_message 并传空 tools，强制模型输出文本；达到上限仍未自然结束时返回 finished_naturally=False。注意这是 baseline 路径；默认引擎通常是 SDK。测试：tool_call_loop_test.py:299 并行、:490 批间 lone call、:524 最后一轮消息。（证据：`reference_project/AutoGPT/autogpt_platform/backend/backend/util/tool_call_loop.py:158; reference_project/AutoGPT/autogpt_platform/backend/backend/util/tool_call_loop.py:209; reference_project/AutoGPT/autogpt_platform/backend/backend/util/tool_call_loop.py:216; reference_project/AutoGPT/autogpt_platform/backend/backend/util/tool_call_loop.py:261; reference_project/AutoGPT/autogpt_platform/backend/backend/util/tool_call_loop.py:293; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/baseline/tool_order.py:10; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/tools/base.py:399; reference_project/AutoGPT/autogpt_platform/backend/backend/util/tool_call_loop_test.py:299`，证据等级：source）
- **可重放的 turn 事件流与幂等终态（Redis Streams + Lua CAS + terminal 记录）**：每个 turn 一个 Redis Stream，publish_chunk 以 XADD 写入并维护 session meta hash（status/turn_id/user_id）。客户端可带 cursor 调 subscribe_to_turn：先 XREAD 回放 after 之后的条目，再阻塞跟随实时；cursor 落在已 trim 的前缀时返回 TurnStreamTrimmed 与 TurnCheckpoint(entry_id/rows/sequence)，流已过期则 TurnStreamGone，而不是静默丢历史。mark_session_completed 用 Lua hash_compare_and_set 只在 status=='running' 且 turn_id guard 匹配时写入 completed/failed，同时写不可变 TurnTerminal 记录；交换成功后依次释放 executor cluster lock、SDK stream lock、per-user slot，最后 dispatch 下一个排队 turn。重复调用返回 False，不覆盖已有终态。测试：stream_registry_test.py:550 回放、:284 终态 CAS 与锁释放。（证据：`reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/stream_registry.py:1; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/stream_registry.py:142; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/stream_registry.py:239; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/stream_registry.py:366; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/stream_registry.py:551; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/stream_registry.py:619; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/stream_registry.py:726; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/stream_registry.py:1125; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/stream_terminal.py:1; reference_project/AutoGPT/autogpt_platform/backend/backend/data/redis_helpers.py:462; reference_project/AutoGPT/autogpt_platform/backend/backend/api/features/chat/routes.py:2587`，证据等级：source）
- **后台子任务树：只收窄的 TurnEnvelope + 幂等 operation id + 树级配额**：start_background_subtask 用父 turn 的 TurnEnvelope 派生 child_envelope：depth+1（上限 MAX_DEPTH=3）、tools 取父 allow-list ∩ requested 再减去 DESCENT_DENIED_TOOLS / ISOLATE_DENIED_TOOLS、deadline 取 min、tainted 做 OR；子会话继承父的 organization/expert/llm credential/credential pins，并继承 autopilot 模式。task_id = uuid5('background-subtask:{parent_session}:{turn_id}:{call_id}')，同一个 tool call 的重复执行落到同一任务；DB 写入出现 ambiguous commit 时按 operation identity 回读，失败则 release turn 并删除 child session。TreeLedger 是每树一个 Redis hash，记录 ceiling/spent/nodes，admit_turn 在 dispatch 前检查 node cap 与 spend；ledger 只计量不预留，并发 admit 可超出 ceiling 至多 max_nodes 个 in-flight turn（tree.py:18-27 自述）。tree.py:29-37 自述 tainted、max_seconds、精确 tools pin、may_spawn=False 已携带但尚未被任何工具驱动——这是文档声明与当前实现的明确差异。测试：tree_test.py:207 子不能拿回父没有的工具、:322 并发 admit 不超 cap、background_subtasks_test.py:26 继承 deadline。（证据：`reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/background_subtasks.py:52; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/background_subtasks.py:74; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/background_subtasks.py:82; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/tree.py:155; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/tree.py:220; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/tree.py:298; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/tree.py:589; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/background_task.py:84; reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/tree_test.py:207`，证据等级：source）
- **DAG 图执行：RabbitMQ 至少一次投递 + 节点状态续跑 + fan-in 分布式锁**：ExecutionManager 用 SyncRabbitMQ 的 graph_execution_queue_v2（basic_consume auto_ack=False、prefetch=pool_size）消费 GraphExecutionEntry；on_graph_execution 读 DB 中的 GraphExecution 元状态：QUEUED/INCOMPLETE 置 RUNNING，RUNNING 视为断点续跑，其他终态直接跳过。节点执行完后 _enqueue_next_nodes 把下游节点置 QUEUED 并 upsert 输入；多个上游同时到达同一节点时用 synchronized('upsert_input-{node}-{exec}') 原子合并 fan-in，避免同一执行重复入队或同一输入被消费多次。取消走独立 fanout 队列，按 graph_exec_id 置 threading.Event；consumer 断开后消息未 ack，由 RabbitMQ 重投。测试：execution_queue_test.py、cancel_fanout_e2e_test.py、manager_* 系列。（证据：`reference_project/AutoGPT/autogpt_platform/backend/backend/executor/manager.py:318; reference_project/AutoGPT/autogpt_platform/backend/backend/executor/manager.py:989; reference_project/AutoGPT/autogpt_platform/backend/backend/executor/manager.py:1342; reference_project/AutoGPT/autogpt_platform/backend/backend/executor/manager.py:805; reference_project/AutoGPT/autogpt_platform/backend/backend/executor/manager.py:869; reference_project/AutoGPT/autogpt_platform/backend/backend/executor/manager.py:2101; reference_project/AutoGPT/autogpt_platform/backend/backend/executor/utils.py:1243; reference_project/AutoGPT/autogpt_platform/backend/backend/executor/utils.py:1272; reference_project/AutoGPT/autogpt_platform/backend/backend/data/execution.py:982`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-tools`、`kiana-session`、`kiana-durable`

**Kiana 当前状态**：Kiana 在对应方向上已有实现，且多数更深。工具调度：kiana-agent-core 的 execute_tool_calls 按配置/工具级 execution_mode 选择整批顺序或整批并行（agent_loop.rs:1871、types.rs:349），kiana-tools 的 file_mutation_queue 按 realpath 串行同一文件的写、不同路径仍并行（file_mutation_queue.rs:1），比 AutoGPT 的 runs_alone 更细。子代理/后台工作：kiana-session 的 subagent/work_store 已实现 running→terminal 的 CAS 记录与重启 sweep（work_store.rs:1、:363），并配套 yield/stages/isolation；kiana-session/src/execution.rs 有 per-session ExecutionClaim、attempt 计数、terminal 恰好一次与 flock 恢复（execution.rs:1、:361）。会话落盘：kiana-session-core 的 SessionWriterLease 用 sidecar flock + 进程内 Mutex（session_writer_lease.rs:1），rewrite_file 走 temp+fsync+rename（session_manager.rs:5306）。持久调度：kiana-durable 有 TaskScheduler 与 codemode journal 重放（harness/scheduler.rs:996、codemode/codemode.rs:41）。压缩：kiana-compaction 已有 tool-result pruning、LLM 摘要、分支摘要与 no-op/冷却 gate（compaction.rs:1、pruning.rs:1、gate.rs:1），AutoGPT 的四级 compress_context（prompt.py:745、:834、:913、:932）更简单。现有实现中未找到可恢复的远程 turn 事件流：kiana-chord 的 connection/websocket 仍是占位（lib.rs:87），kiana-rpc-print 是本地 stdin/stdout JSONL（rpc_mode.rs:1）。（证据：`crates/kiana-agent-core/src/agent_loop.rs:1871; crates/kiana-agent-core/src/types.rs:349; crates/kiana-tools/src/file_mutation_queue.rs:1; crates/kiana-session/src/subagent/work_store.rs:1; crates/kiana-session/src/subagent/work_store.rs:363; crates/kiana-session/src/execution.rs:1; crates/kiana-session/src/execution.rs:361; crates/kiana-session-core/src/session_writer_lease.rs:1; crates/kiana-session-core/src/session_manager.rs:5306; crates/kiana-durable/src/harness/scheduler.rs:996; crates/kiana-durable/src/codemode/codemode.rs:41; crates/kiana-compaction/src/compaction.rs:1; crates/kiana-compaction/src/pruning.rs:1; crates/kiana-compaction/src/gate.rs:1; crates/kiana-chord/src/lib.rs:87; crates/kiana-rpc-print/src/rpc_mode.rs:1`）

**与 Kiana 问题的契合**：弱相关，无直接对应到当前 session lease / atomic write / recovery ordering 工作包。AutoGPT 的 copilot 是托管式多服务聊天平台，不是编码会话；它唯一可对照的是一套跨进程终态状态机：mark_session_completed 以 Lua 对 status=='running' 做 CAS、带 turn_id guard 与不可变 TurnTerminal 记录，再按顺序释放 cluster/stream/per-user 锁并 dispatch 下一 turn（stream_registry.py:1125-1190、redis_helpers.py:462-505）。这只能作为 Kiana ExecutionController::finish/recover 与 SessionWriterLease 的交叉验证，不能迁移：AutoGPT 的终态在 Redis、不在会话文件，也不处理文件原子写。其余机制（agent loop、后台子任务、图执行、压缩）在 Kiana 均已存在且约束更强（TS 行为保真、LocalSet、kiana-json）。唯一没有对应的是可重放 SSE，但 Kiana 当前产品形态是 TUI + 本地 RPC/JSONL，不需要多 pod 的 stream registry，因此不应据此新增 Runtime。

**值得研究**：
- 幂等终态的顺序与 guard：AutoGPT 的 mark_session_completed 用 Lua 对 status=='running' 做 CAS，并带 turn_id guard 与不可变 TurnTerminal 记录（stream_registry.py:1125-1180；redis_helpers.py:462-505）。可研究的问题是：Kiana 的 ExecutionController::finish / recover 在 stale writer、重复 terminal、late safety-net 调用三种场景下，是否应引入同样的 expected-status + owner guard，并用现有 recovery_ordering / session_atomic_write 测试注入乱序验证；不要直接移植 Redis。
- 可重放 turn 事件流的 checkpoint 语义：subscribe_to_turn 在 cursor 被 trim 时返回 TurnStreamTrimmed + TurnCheckpoint(entry_id/rows/sequence)（stream_registry.py:142-154、:619-672），而不是静默丢历史。若 Kiana 未来需要远程会话或宿主重连，可研究用会话文件中的 compaction/checkpoint 边界复刻这种“resume 或明确拒绝”的语义；当前无对应实现，不能作为当前工作包的需求。
- 后台子任务的幂等创建：operation_id = uuid5('background-subtask:{parent}:{call}')（background_task.py:84）让同一个 tool call 的重复执行落到同一 task，ambiguous commit 后从 durable identity 回读（background_subtasks.py:119-165）。可对照 Kiana work_store.rs 的 running→terminal CAS 与 work.rs 的 WorkAcceptance，验证子代理在崩溃窗口内是否可能重复产生副作用；若已覆盖，应记录为负结论而不是新增机制。

**不适合迁移**：
- RabbitMQ + 多进程 executor + Redis Stream 的运行时与 Kiana 的单进程 LocalSet、flock/JSONL 会话文件冲突；引入会重复 kiana-durable 的调度器与 kiana-session 的执行所有权，违反“不重复 Runtime/WorkStore”。
- AutoGPT 的 copilot 主路径是 Claude Agent SDK 子进程（processor.py:874-966，engine.py:16-40 决定 SDK/baseline），baseline 只是回退；把 tool_call_loop 或 prompt 拼装搬进 kiana-agent-core 会破坏 Kiana 对 TS 参照的行为保真（事件顺序、budget、cancel 语义）。
- autogpt_platform 全部代码是 Polyform Shield 1.0.0（LICENSE:3-4、autogpt_platform/LICENSE.md:1），不是 MIT；不能复制代码，只能研究设计。

**版本 / 证据 / 许可证风险**：
- 许可证：manifest 的 “MIT + Polyform Shield” 判断正确，但本次研究的 copilot/executor/stream_registry 全部位于 autogpt_platform/，适用 Polyform Shield 1.0.0（LICENSE:3 'Everything inside the autogpt_platform folder is under the Polyform Shield License.'；autogpt_platform/LICENSE.md:1 '# PolyForm Shield License 1.0.0'），不是 MIT；只能做行为/设计研究，禁止复制。
- 快照为 2026-11-05 的完整克隆，git rev-parse HEAD 与 manifest 一致（9cb76f9026d388c9bf2e098af2beae1cc864f055），工作树干净；但 copilot 目录 1000+ 文件、迭代快，行号只对该 commit 有效。
- 默认引擎并非 baseline：processor.py:874-966 会按 Claude Code subscription、COPILOT_SDK flag、credit turn 等选择 SDK / Codex / Microsoft 365 / baseline；不同引擎的工具执行、流事件与预算语义不同。只读 baseline 不能代表生产默认行为。
- README 以产品营销为主（'AI Experts'、'Otto'），没有可引用的架构说明；README 宣称不等于实现。本条目结论均来自源码/测试，不采用 README 作为机制证据。
- 只读约束下未运行任何测试或服务；test 级证据仅表示测试文件存在并断言了该行为，不代表本次快照上测试通过，也未验证 SDK 子进程路径。
- classic/（原 AutoGPT agent、Forge）是 MIT 但非当前平台核心，本条目未纳入；若要研究自主 agent 循环，需要另开条目，不能把 classic 的行为当作 autogpt_platform 的实现。

#### ClaudeCode

- **路径**：`reference_project/ClaudeCode`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/Rito-w/ClaudeCode.git
- **Commit**：`895221e6964cf288c5fa1d2bb86edb568c491061`（快照 2026-03-31）
- **许可证**：无许可证（非官方还原源码，版权归 Anthropic；仅限行为/文档研究，禁止复用代码）
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：**high**

**是什么**：从 npm source map 还原的 Claude Code TypeScript 源码树，非官方，仅供行为与文档研究。

**入口与调用链**：
- `reference_project/ClaudeCode/src/entrypoints/cli.tsx` · `main (line 33)`：CLI bootstrap 入口：先处理 --version 等零依赖快路径，再动态 import 完整 CLI；本身不是 agent loop，但决定 REPL/headless/SDK 三种运行形态的装载路径。
- `reference_project/ClaudeCode/src/QueryEngine.ts` · `QueryEngine (line 184) / submitMessage (line 209)`：一次对话一个 QueryEngine，持有 mutableMessages、abortController、totalUsage、permissionDenials、readFileState；submitMessage 组装 system context 后把 turns 交给 query()，并通过 ask()（line 1186）服务 headless/SDK 调用方。
- `reference_project/ClaudeCode/src/query.ts` · `query (line 219) / queryLoop (line 241)`：真正的 agent loop：async generator 每轮做上下文预处理、调用模型、执行工具批次，并在 reactive compact、max_output_tokens、stop hooks、token budget 等 continue 站点重建 State；返回 Terminal reason。

**核心机制**：
- **分层上下文预处理流水线**：每次模型调用前按固定顺序处理历史：applyToolResultBudget 先按单条消息的聚合预算替换超大 tool_result 并把替换记录持久化；然后依次 HISTORY_SNIP、microcompact、CONTEXT_COLLAPSE、autocompact。microcompact 只清理可压缩工具（Read/Bash/Grep/Glob/Web*/Edit/Write）的旧结果，时间型触发把除最近 N 个外全部改写为 `[Old tool result content cleared]`；autocompact 阈值为有效窗口（模型窗口减 min(maxOutput,20k)）再减 13k，并有连续失败 3 次的会话级熔断。（证据：`reference_project/ClaudeCode/src/query.ts:379, reference_project/ClaudeCode/src/query.ts:414, reference_project/ClaudeCode/src/query.ts:454, reference_project/ClaudeCode/src/services/compact/autoCompact.ts:62, reference_project/ClaudeCode/src/services/compact/autoCompact.ts:70`，证据等级：source）
- **工具调用的只读批次并发模型**：runTools 先用 partitionToolCalls 把同一 assistant 消息内的调用切成连续批次：工具在具体输入上 isConcurrencySafe(input) 为真才进入并发批次（默认最多 10 个，CLAUDE_CODE_MAX_TOOL_USE_CONCURRENCY 覆盖），否则单独成批并串行执行；批与批之间保持源顺序，并发批结束后才统一应用 contextModifier，避免并发工具看到彼此的中间上下文。（证据：`reference_project/ClaudeCode/src/services/tools/toolOrchestration.ts:19, reference_project/ClaudeCode/src/services/tools/toolOrchestration.ts:91, reference_project/ClaudeCode/src/services/tools/toolOrchestration.ts:118, reference_project/ClaudeCode/src/services/tools/toolOrchestration.ts:152, reference_project/ClaudeCode/src/Tool.ts:402; reference_project/ClaudeCode/src/services/tools/toolOrchestration.ts:10`，证据等级：source）
- **流式工具执行（边收流边启动）**：StreamingToolExecutor 在 assistant 流式输出期间每收到一个完整 tool_use block 就 addTool 入队并立即尝试执行；并发安全工具可同时运行，非并发安全工具要求独占（执行中不能有其它工具）；结果先缓冲、再按收到顺序输出，进度消息即时输出。只有 Bash 结果报错才把 hasErrored 置位并 abort siblingAbortController 连带取消兄弟工具，其它工具错误不连带；streaming fallback、用户中断、同级 Bash 错误分别生成 streaming_fallback/user_interrupted/sibling_error 合成错误，用户中断是否取消由 tool.interruptBehavior 决定（缺省 block）。（证据：`reference_project/ClaudeCode/src/services/tools/StreamingToolExecutor.ts:40, reference_project/ClaudeCode/src/services/tools/StreamingToolExecutor.ts:76, reference_project/ClaudeCode/src/services/tools/StreamingToolExecutor.ts:129, reference_project/ClaudeCode/src/services/tools/StreamingToolExecutor.ts:140, reference_project/ClaudeCode/src/query.ts:842`，证据等级：source）
- **append-only JSONL transcript 与 100ms 批量写队列**：每个会话一个 <sessionId>.jsonl，消息以 uuid/parentUuid 组成树；recordTranscript 先按已知 uuid 去重，只把新消息插入链（压缩边界后的保留消息不会被重复挂链），写入 Project.enqueueWrite 的 per-file 队列，由 100ms 定时器合并成批 append（单块上限 100MB），flushSessionStorage 可等待队列排空；写 compact boundary 前会先把 preservedSegment 尾部已记录的消息刷盘，避免崩溃后 resume 链断裂。（证据：`reference_project/ClaudeCode/src/utils/sessionStorage.ts:561, reference_project/ClaudeCode/src/utils/sessionStorage.ts:567, reference_project/ClaudeCode/src/utils/sessionStorage.ts:606, reference_project/ClaudeCode/src/utils/sessionStorage.ts:645, reference_project/ClaudeCode/src/utils/sessionStorage.ts:1408`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-compaction`、`kiana-session-core`、`kiana-tools`

**Kiana 当前状态**：Kiana 已把 ClaudeCode 当作主要行为参照：crates 内 25 处（涉及 19 个源文件）、连同 spec/docs 共 107 处 `reference_project/ClaudeCode` 溯源注释，覆盖 compaction/pruning、压缩后 recovery、artifact/output budget、后台任务磁盘输出、cron、WebFetch/SSRF、IDE 等。逐项核对：上下文侧已具备——kiana-compaction 的 pruning 明确借鉴 microCompact 的占位符与“只改内容、不删消息”，聚合 tool-result 预算可把原内容落 artifact（crates/kiana-compaction/src/pruning.rs:9、:54、:628），auto compaction 有阈值与 5 分钟 no-op/失败冷却门控（crates/kiana-compaction/src/gate.rs:26）；会话侧为 append-only JSONL 树、逐条 append 后 sync_all，并新增跨进程 flock writer lease（crates/kiana-session-core/src/session_manager.rs:5、:5415，crates/kiana-session-core/src/session_writer_lease.rs:1）；工具调度由 AgentLoopConfig/ToolExecutionMode 决定，缺省 parallel，任一工具声明 Sequential 则整批串行，同真实路径写由进程级 file mutation queue 串行化（crates/kiana-agent-core/src/agent_loop.rs:1871，crates/kiana-agent-core/src/types.rs:341，crates/kiana-tools/src/file_mutation_queue.rs:3）。尚未找到：mid-stream 工具执行（工具在 stream_assistant_response 返回后才开始，crates/kiana-agent-core/src/agent_loop.rs:793、:948），以及输入级 isReadOnly/isConcurrencySafe 的批次划分（仅有工具级 execution_mode 与未接入调度的 annotations.read_only_hint 元数据，crates/kiana-ext-api/src/tool_types.rs:90）。（证据：`crates/kiana-compaction/src/pruning.rs:9; crates/kiana-compaction/src/pruning.rs:628; crates/kiana-compaction/src/gate.rs:26; crates/kiana-session-core/src/session_manager.rs:5; crates/kiana-session-core/src/session_manager.rs:5415; crates/kiana-session-core/src/session_writer_lease.rs:1; crates/kiana-agent-core/src/agent_loop.rs:793; crates/kiana-agent-core/src/agent_loop.rs:948; crates/kiana-agent-core/src/types.rs:341; crates/kiana-tools/src/file_mutation_queue.rs:3; crates/kiana-ext-api/src/tool_types.rs:90`）

**与 Kiana 问题的契合**：直接对应。ClaudeCode 是 Kiana 明确选用的行为参照（crates 内 25 处、含 spec/docs 共 107 处溯源注释），且已在压缩、transcript、tool-result 预算、后台任务输出等方向转化为实现。剩余真实问题集中在工具执行调度：一是流式工具执行缺失带来首工具延迟；二是只读/写混合批次的顺序正确性（Kiana 缺省整批 parallel，只保证同路径写互斥）。此外 CLAUDE_CODE 的 permission 管线、session memory compaction、autocompact 熔断可作为局部对照。需要注意本仓库是还原源码，feature gate 与远程开关使“代码存在”不等于“发布版运行”。

**值得研究**：
- 流式工具执行的可测量收益与安全边界：在 Kiana 的 StreamFn 事件模型（单线程 LocalSet、CancellationToken）下，何时可以把已收齐的 tool_use block 提前交给 prepare/execute；如何处理参数未收齐、权限询问阻塞流、streaming fallback 时 discard 已启动工具，并保持事件与落盘顺序。建议先在 1-2 个只读工具上原型并测“首工具开始延迟”，不要直接改 agent loop。
- 输入级只读判定与批内顺序：ClaudeCode 用 isConcurrencySafe(input) 切批、非只读批次严格串行（toolOrchestration.ts:91-118）；Kiana 缺省整批 parallel，只有同路径写串行（file_mutation_queue.rs:3）。应构造 `read A -> write A -> read A` 同一 assistant 批次的竞态测试，量化是否真会读到旧内容，再决定是给 write/edit/bash 标 Sequential，还是引入输入级只读分类；任何改动都要对照 Kiana 的 TS 参照 spec（toolExecution 默认 parallel）评估行为偏离。
- 压缩失败的熔断与冷却组合：ClaudeCode 在 autoCompact 连续失败 3 次后停止本会话重试（autoCompact.ts:70、:343），Kiana 的 CompactionGate 只有 5 分钟冷却、没有会话级失败上限（gate.rs:26）。研究长会话且上下文不可恢复超限时，现有 no-op 缓存/冷却是否足够、是否需要 per-session failure budget；用真实失败注入验证，而不是按参考实现推断。

**不适合迁移**：
- dontAsk/auto 模式分类器与 GrowthBook 远程门控：auto 依赖 TRANSCRIPT_CLASSIFIER、sideQuery 与 GrowthBook gate，属 Anthropic 内部能力；Kiana 没有对应模型分类器和远程配置通道，移植会引入额外 API 成本与不可复现行为。
- 100ms 批量写队列：Kiana 的会话文件字节契约来自其 TS 参照（逐 entry append + fsync），改成 100ms 批写会改变崩溃窗口与落盘时序，违反行为保真；只能作为对照，不能替换现有写入路径。
- React/Ink TUI 组件、Bridge/WebSocket 远程控制、Ultraplan/Teleport、BUDDY 等产品层功能及 `feature()` 编译开关：它们是 Claude Code 的发布产品形态而非通用 coding agent 机制，大量代码在外部构建中被 DCE，不能作为 Kiana 架构依据。

**版本 / 证据 / 许可证风险**：
- 非官方还原：README 明示从 npm source map 还原，版本 `999.0.0-restored`，AGENTS.md 承认存在 vendor/、shims/ 与 fallback 还原代码；目录与符号可能不等同于 Anthropic 真实上游实现，行号只对本快照有效。
- 无测试：全库 find 未找到任何 *.test.ts/*.test.tsx/*.spec.ts 或 test/__tests__ 目录（计数 0），AGENTS.md 也声明没有测试套件；因此 core_mechanisms 全部只能给 source 级证据，无法提供 test 级验证，不能排除还原误差。
- 许可证与复用限制：manifest 标注无许可证；实测 package.json 写 `SEE LICENSE IN LICENSE.md` 但仓库中不存在 LICENSE.md，README 声明源码版权归 Anthropic、仅供研究学习。禁止把代码复制进 Kiana，本任务未复制任何源码。
- 版本过期：快照日期 2026-03-31，距 2026-11-10 已 224 天；Claude Code 上游持续变化，且大量机制受 GrowthBook 远程值与 feature() 编译开关影响，本快照只代表该 commit 的源码形态，不能证明当前发布版行为。
- 证据强度分层：README 的“1,987 个 TypeScript 文件”、隐藏功能与开关列表属于 docs 声明；仓库中存在的 feature-gated 代码不等于外部发布版运行路径（如 auto 模式、streaming tool execution、context collapse 都有 gate）。研究时必须先确认 gate 默认值、调用方与 USER_TYPE 分支。
- 单一提交且无上游历史：git rev-list --count 为 1，git log 只有 `895221e init: restored runnable Claude Code source from source maps`，无法追溯某机制的引入版本、修复记录或与 anthropics/claude-code 的对应关系。

#### OpenManus

- **路径**：`reference_project/OpenManus`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/FoundationAgents/OpenManus.git
- **Commit**：`3309bf4e416fb1c74b008f3e86494439a31bad53`（快照 2026-08-16）
- **许可证**：MIT
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：low

**是什么**：Python 实现的通用自主 agent：ReAct/工具调用循环、PlanningFlow 多 agent 计划编排、Docker 沙箱与 MCP 工具桥接。

**入口与调用链**：
- `reference_project/OpenManus/main.py` · `main`：CLI 入口：Manus.create() 初始化 MCP（默认接入 Browser Use CLI），agent.run(prompt) 进入 BaseAgent 主循环。
- `reference_project/OpenManus/run_flow.py` · `run_flow`：多 agent 入口：FlowFactory.create_flow(FlowType.PLANNING) → PlanningFlow.execute(prompt)，整体 3600s 超时。
- `reference_project/OpenManus/run_mcp.py` · `MCPRunner.initialize`：MCP agent 入口：以 stdio 或 SSE 连接 MCP server，再交互式或单次调用 agent.run。

**核心机制**：
- **ReAct 工具调用循环与重复检测**：BaseAgent.run 在 state_context(IDLE→RUNNING) 内按 max_steps 迭代，ReActAgent.step 先 think() 再 act()；ToolCallAgent.think 把 assistant(tool_calls) 写入 memory，act 逐个执行工具并把结果作为 tool 消息写回，工具异常被转成 observation 字符串继续循环，Terminate 等 special tool 直接把 state 置 FINISHED。run 循环每步后调用 is_stuck()：只比较 memory 最后一条消息与历史 assistant 消息 content 的重复次数（阈值 2），命中则把提示前插到 next_step_prompt。（证据：`reference_project/OpenManus/app/agent/base.py:116; reference_project/OpenManus/app/agent/base.py:144; reference_project/OpenManus/app/agent/base.py:170; reference_project/OpenManus/app/agent/toolcall.py:39; reference_project/OpenManus/app/agent/toolcall.py:131; reference_project/OpenManus/app/agent/toolcall.py:218`，证据等级：source）
- **Memory 条数截断与累计 token 上限**：Memory 只存在进程内 list，add_message/add_messages 在超过 max_messages(默认 100) 时取最后 100 条，按条数截断且不检查 tool_calls 与 tool 结果的配对；LLM 侧用 tiktoken 统计本次请求（含 tools schema）的 input tokens，并与可选的 max_input_tokens 比较——比较对象是累计 total_input_tokens，不是单次上下文窗口；默认配置未设置 max_input_tokens，因此默认不生效。超限抛 TokenLimitExceeded，ToolCallAgent.think 捕获后写入一条 assistant 错误消息并把 state 置 FINISHED。（证据：`reference_project/OpenManus/app/schema.py:159; reference_project/OpenManus/app/llm.py:249; reference_project/OpenManus/app/llm.py:691; reference_project/OpenManus/app/llm.py:702; reference_project/OpenManus/app/agent/toolcall.py:60; reference_project/OpenManus/app/config.py:24`，证据等级：source）
- **PlanningFlow 计划式多 agent 编排**：PlanningFlow.execute 让 LLM 通过 PlanningTool 生成 plan（create/update/mark_step 等命令），随后循环取第一个 not_started/in_progress 步骤，从步骤文本的 [TYPE] 选择 agents 字典中的 executor，把完整计划状态与当前步骤重拼进 prompt 并调用 executor.run；executor 返回后无条件 mark_step completed。PlanningTool.plans 是进程内 dict，PlanningFlow 直接读写该 dict（读取步骤状态、失败回退），没有持久化或恢复路径。（证据：`reference_project/OpenManus/app/flow/planning.py:94; reference_project/OpenManus/app/flow/planning.py:136; reference_project/OpenManus/app/flow/planning.py:227; reference_project/OpenManus/app/flow/planning.py:277; reference_project/OpenManus/app/flow/planning.py:296; reference_project/OpenManus/app/tool/planning.py:69`，证据等级：source）
- **MCP 工具桥接与 server instructions**：MCPClients 通过 SSE 或 stdio 建立 ClientSession，initialize() 后缓存 instructions 并 list_tools()，把每个远程工具包成 MCPClientTool（可选 mcp_<server>_<tool> 前缀，正则清洗非法字符并截断到 64 字符）；MCPClientTool.execute 把 TextContent 拼成 output、ImageContent 转 base64_image。Manus 初始化时把每个 server 的 instructions 以 system 消息写入 memory（每个 server 只写一次），并把默认 Browser Use CLI 作为 stdio MCP server 接入。（证据：`reference_project/OpenManus/app/tool/mcp.py:66; reference_project/OpenManus/app/tool/mcp.py:87; reference_project/OpenManus/app/tool/mcp.py:118; reference_project/OpenManus/app/tool/mcp.py:128; reference_project/OpenManus/app/tool/mcp.py:157; reference_project/OpenManus/app/agent/manus.py:83; reference_project/OpenManus/app/agent/manus.py:166`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-compaction`、`kiana-session-core`、`kiana-mcp`

**Kiana 当前状态**：Kiana 的 agent loop 已有比 OpenManus 更完整的失控保护：kiana-agent-core 的 loop_guard 定义 12 类检测器（连续/全局重复工具调用、A-B 交替、重复读文件、shell/动作停滞、重复 thought 等）并带 reminder/stop 双阈值，agent_loop 在工具执行前实际接线，Stop 时返回 AgentLoopError::LoopDetected；budget 覆盖 turn/token/cost/wall-clock。上下文侧，kiana-compaction 做 token 估算、切点选择与摘要，kiana-session 的 AgentSession 在阈值/溢出时调用 run_auto_compaction，消息投影由 kiana-session-core 的 convert_to_llm 保持条数与顺序。MCP 侧，kiana-mcp 提供完整客户端（initialize/instructions/list_tools/call_tool/分页），kiana-builtin-extensions 把 server instructions 放进 ToolNamespace。PlanningFlow 式多 agent 编排与内置 plan/todo 工具：现有实现中未找到（检索过 crates/kiana-tools/src/、crates/kiana-agent-core/src/、crates/kiana-extensions/src/、crates/kiana-builtin-extensions/src/；内置工具集只有 read/bash/powershell/edit/write/grep/find/ls）。（证据：`crates/kiana-agent-core/src/loop_guard.rs:1; crates/kiana-agent-core/src/agent_loop.rs:843; crates/kiana-agent-core/src/budget.rs:1; crates/kiana-compaction/src/lib.rs:1; crates/kiana-session/src/agent_session/compaction.rs:283; crates/kiana-session-core/src/messages.rs:32; crates/kiana-session-core/src/messages.rs:46; crates/kiana-mcp/src/client.rs:1648; crates/kiana-mcp/src/lib.rs:85; crates/kiana-builtin-extensions/src/mcp/index.rs:1032; crates/kiana-tools/src/index.rs:24`）

**与 Kiana 问题的契合**：弱相关。OpenManus 是通用自主 agent，不针对编码会话的持久化/恢复、权限或协议保真问题；其 agent loop、重复检测、上下文截断与 MCP 桥接在 Kiana 中已有更强实现（loop_guard 12 类检测器、compaction token 摘要、kiana-mcp 完整客户端）。唯一没有直接对应的是 PlanningFlow 式多 agent 编排与内置 plan 工具，但 Kiana 的 8 个内置工具与 TS 行为保真目标不包含它，且 OpenManus 的实现无持久化、无测试。它不能为当前 session lease/atomic write/recovery ordering 类工作包提供证据。

**值得研究**：
- 计划状态的外部化与每步重注入：OpenManus 把 plan 作为工具状态（app/tool/planning.py:69），每个 step prompt 重拼 CURRENT PLAN STATUS（app/flow/planning.py:277-296）。可研究的问题是：若 Kiana 未来需要多步任务的可观察状态，应复用 TS 参照已有的 todo/plan 机制，还是新造第二套 plan 状态；计划是否必须写进会话文件以支持恢复。
- 用它的失效路径反证 loop guard 的必要条件：is_stuck 只比较 assistant content（app/agent/base.py:170-186），而工具循环结束时最后一条通常是 tool 消息（app/agent/toolcall.py:156-161），所以重复工具调用检测不到。可据此核对 Kiana loop_guard 的 repeat_key 与结果停滞检测（crates/kiana-agent-core/src/loop_guard.rs:27-40）必须同时覆盖 tool call 与 tool result。
- MCP server instructions 的模型可见性：OpenManus 每个 server 只把 instructions 作为 system 消息注入一次（app/agent/manus.py:158-171）。可核对 Kiana 在把 instructions 放进 ToolNamespace（crates/kiana-ext-api/src/tool_types.rs:119-121）后，普通（非 tool_search/codemode）MCP 工具路径是否让模型实际看到这些指引。

**不适合迁移**：
- Docker 容器沙箱与 SandboxManager 生命周期（app/sandbox/core/manager.py:31-32,177-198）不适合移植：Kiana 已有进程级 kiana-sandbox（bwrap/landlock）与远端 kiana-env daemon，再加容器池会重复执行环境并改变权限与落盘语义。
- PlanningFlow 的 flow 层与 Kiana 的单线程 LocalSet、TS 行为保真目标冲突：新增编排层会产生第二套 agent 生命周期与计划状态；且 OpenManus 的 flow 无持久化、无测试，失败步骤还可能被标为完成。
- Python asyncio/pydantic/tiktoken 与 MCP SDK 的具体用法不可迁移；Kiana 的落盘/协议/模型 JSON 必须走 kiana-json，不能沿用 json.dumps/str 格式化或按条数截断消息。

**版本 / 证据 / 许可证风险**：
- 快照为 2026-08-16 的完整克隆（git rev-parse --is-shallow-repository=false，535 个提交，HEAD 与 manifest 一致），但 OpenManus 迭代快、README 以安装说明为主，缺少架构章节；本条目只以该 commit 源码为准。
- 测试覆盖很薄：tests/ 仅 5 个测试文件，覆盖 sandbox 与 browser-use MCP（tests/tools/test_browser_use_mcp.py:67,78,101）；agent loop、PlanningFlow、Memory、str_replace_editor 均无测试，stuck 检测与计划完成状态没有被测试锁定（证据等级为 source/inference，不是 test）。
- PlanningFlow 在 executor.run 返回后无条件标记完成（app/flow/planning.py:296-299），步骤失败也可能记为 completed；计划只存于进程内 dict（app/flow/planning.py:227），崩溃即丢。推断：不能作为 Kiana 恢复/持久化设计的正面参照。
- 推断：is_stuck 在主工具循环中基本失效——step 结束时最后一条是 tool 消息，duplicate_count 只统计 assistant content（app/agent/base.py:170-186），因此该机制无法发现重复工具调用；这是源码逻辑推断，未有测试反证。
- 许可证为 MIT（LICENSE:1 'MIT License'），与 manifest 一致；未发现许可证冲突。但仓库依赖较多（docker、playwright、browsergym、crawl4ai 等），其中的示例与第三方组件不适合作为 Kiana 依赖。

#### SWE-agent

- **路径**：`reference_project/SWE-agent`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/SWE-agent/SWE-agent.git
- **Commit**：`3ea751c087f32b16e039a2233dd6eefecef325d5`（快照 2026-07-16）
- **许可证**：MIT
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：medium

**是什么**：研究型 coding agent：可配置工具包驱动容器环境，逐步记录并可重放轨迹。

**入口与调用链**：
- `reference_project/SWE-agent/sweagent/run/run.py` · `main`：CLI 入口，按子命令分发 run、run-replay、inspector、traj-to-demo 等。
- `reference_project/SWE-agent/sweagent/run/run_single.py` · `RunSingle.run`：单实例编排：启动 SWEEnv、调用 agent.run、触发 RunHook 并保存 predictions。
- `reference_project/SWE-agent/sweagent/agent/agents.py` · `DefaultAgent.step`：单步核心：构造 query 历史 → 模型输出 → 解析/校验动作 → 环境执行 → state 与 trajectory 回写。

**核心机制**：
- **Tool bundle ACI：YAML 工具元数据 + 环境内可执行文件 + 动作后状态回填**：ToolConfig.commands 从各 bundle 的 config.yaml 读取 Command，ToolHandler.install 上传 bin/、执行 install.sh 并校验命令可用；Command.get_function_calling_tool 把同一份元数据生成模型侧工具声明（默认 parse_function 为 function_calling）。每次动作只执行一条命令；动作后 ToolHandler.get_state 运行 state_commands 并读取 /root/state.json，state 键作为 Jinja 变量注入下一轮 observation 模板。默认配置加载 registry、edit_anthropic、review_on_submit_m 三个 bundle。（证据：`reference_project/SWE-agent/sweagent/tools/tools.py:252; reference_project/SWE-agent/sweagent/tools/tools.py:337; reference_project/SWE-agent/sweagent/tools/bundle.py:52; reference_project/SWE-agent/sweagent/agent/agents.py:993; reference_project/SWE-agent/config/default.yaml:41`，证据等级：source）
- **查询时 history processors 链**：DefaultAgent.messages 先按 agent 名过滤 history，再依次套配置的 processors；LastNObservations 把旧 observation 原地替换为省略提示（保留首条 observation、支持 keep/remove tag 与 polling 以照顾缓存），ClosedWindowHistoryProcessor 折叠同一文件的旧窗口，CacheControlHistoryProcessor 为最近 N 条消息打 ephemeral 缓存标记。处理器是查询时纯变换，不写回持久历史；另有 add_step_to_history 按 max_observation_length=100000 字符截断单条 observation。（证据：`reference_project/SWE-agent/sweagent/agent/agents.py:540; reference_project/SWE-agent/sweagent/agent/history_processors.py:157; reference_project/SWE-agent/sweagent/agent/history_processors.py:230; reference_project/SWE-agent/sweagent/agent/history_processors.py:288; reference_project/SWE-agent/tests/test_history_processors.py:26`，证据等级：source）
- **每步轨迹快照与动作重放**：DefaultAgent.step 把 action、observation、response、thought、execution_time、state、query、extra_info 组成 TrajectoryStep；外层 run 每步保存 trajectory+history+info+replay_config 的完整 JSON 到 .traj。run-replay 从 .traj 的 assistant 消息重建动作序列，把模型替换为 ReplayModel，在全新 SWEEnv 中重新执行动作并生成新轨迹，用于工具/环境回归与 demo 生成。（证据：`reference_project/SWE-agent/sweagent/agent/agents.py:779; reference_project/SWE-agent/sweagent/agent/agents.py:1220; reference_project/SWE-agent/sweagent/run/run_replay.py:138; reference_project/SWE-agent/sweagent/run/run_replay.py:194`，证据等级：source）
- **RetryAgent + reviewer 多尝试选择**：RetryAgent 在提交后由 ScoreRetryLoop 或 ChooserRetryLoop 判断是否重试；重试前 env.hard_reset() 完整关闭并重启部署，再用剩余预算构造新的 DefaultAgent。ScoreRetryLoop 让 reviewer 模型给提交打分并按 accept_score 决定重试，ChooserRetryLoop 用 chooser 模型在全部提交中选最优；最终轨迹记录 attempts 与 best_attempt_idx。（证据：`reference_project/SWE-agent/sweagent/agent/agents.py:321; reference_project/SWE-agent/sweagent/agent/agents.py:325; reference_project/SWE-agent/sweagent/agent/reviewer.py:559; reference_project/SWE-agent/sweagent/agent/reviewer.py:499`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-tools`、`kiana-compaction`、`kiana-session-core`

**Kiana 当前状态**：Kiana 已有结构化 function-calling 工具（AgentTool + JSON Schema + 进程内 execute），agent loop 支持顺序/并行工具批次、loop guard 与 turn/token/cost/wall-clock 预算，但没有 SWE-agent 式的环境内 tool bundle 与 state_command；上下文侧已有压缩前 pruning 与请求前聚合 tool-result 预算（写 context_edit），但没有可配置的查询时 history processor 链（context_shadow 只读报告、不改请求）；会话以 .jsonl 逐条 append 并有 recovery 分类/修复，但没有把已记录动作在全新环境重放的机制（kiana-evals 的 replay 只读取既有 results.json）。在 crates/kiana-agent-core/src 与 crates/kiana-session/src 全仓检索 reviewer、chooser、best-of-n、multi-attempt、retry_loop，未找到功能性对应实现（仅测试/注释中的 reviewer 字样）。Kiana 的系统提示固定注入 cwd，但没有每次动作后的环境状态回填。（证据：`crates/kiana-agent-core/src/types.rs:377; crates/kiana-agent-core/src/agent_loop.rs:948; crates/kiana-agent-core/src/budget.rs:115; crates/kiana-tools/src/definition.rs:136; crates/kiana-compaction/src/pruning.rs:466; crates/kiana-session/src/agent_session/request.rs:93; crates/kiana-session/src/agent_session/plan_artifacts.rs:196; crates/kiana-session/src/context_shadow.rs:1; crates/kiana-session-core/src/session_manager.rs:5531; crates/kiana-session-core/src/recovery.rs:443; crates/kiana-evals/src/native.rs:55; crates/kiana-resources/src/system_prompt.rs:414`）

**与 Kiana 问题的契合**：SWE-agent 与 Kiana 同属 coding agent，但 Kiana 当前 P0 风险集中在权限/沙箱、会话原子写、恢复顺序与 Work 闭环（docs/implementation/kiana-v1/RISKS.md 的 R-P0-01…05），SWE-agent 不解决这些：它没有崩溃恢复，.traj 是整文件非原子覆盖写，执行生命周期外包给 swe-rex。可迁移的是外围验证与上下文策略（动作重放、observation 省略、动作后环境状态注入），不是核心运行时；因此价值中等而非高。

**值得研究**：
- 把 .traj 中每步的 query+state 快照与 run-replay 的「动作在干净环境重放」提炼为 Kiana 工具/沙箱回归测试：输入记录的动作序列，在全新 sandbox 重放并比对 observation/exit code，用于验证工具行为，而不是恢复会话（对照 crates/kiana-evals/src/native.rs:55 的 results replay）。
- 评估 LastNObservations 的按 observation 省略与 ClosedWindowHistoryProcessor 的按文件窗口去重，能否作为 kiana-compaction pruning 的新策略并入现有 prune_tool_outputs，而不是新增第二套 Context Compiler；重点比较现有 superseded/useless 规则（crates/kiana-compaction/src/pruning.rs:466）与按查询动态省略的收益和 prompt cache 代价。
- 研究 state_command + 模板变量的动作后环境状态注入（pwd/open_file），评估 Kiana 是否应在工具结果或 turn context 提供等价的轻量结构化状态，减少模型反复执行 pwd/git status；Kiana 目前只在系统提示静态注入 cwd（crates/kiana-resources/src/system_prompt.rs:414）。

**不适合迁移**：
- 工具 bundle 以容器内 shell 可执行文件 + YAML 元数据安装/执行；Kiana 工具是进程内 Rust AgentTool（crates/kiana-tools/src/definition.rs:136），照搬会引入第二条工具执行路径和额外安装/权限面，违背单 Runtime/单沙箱边界。
- ActionParser/ThoughtActionParser 等文本输出解析器属于 Python 端文本协议兼容层；Kiana 走 provider 原生 tool_call 与流式参数，复制会破坏行为保真与 kiana-json 协议约束。
- Agent/Env/Run 三套 Python 进程内 typed hooks 与 SWE-ReX 部署对象强耦合；Kiana 的 hooks 是外部命令式派发（kiana-hooks），生命周期不同，不能按同名 API 迁移。

**版本 / 证据 / 许可证风险**：
- README:20-23 明确 SWE-agent 已被 mini-SWE-agent 取代，后续开发重心不在本仓库；本快照为 1.1.0（2026-07-16），其架构可能不再代表团队最新方向。
- 执行/容器生命周期主要位于外部依赖 swe-rex：sweagent/environment/swe_env.py:8-17 只是包装 AbstractDeployment/DeploymentConfig，快照未包含 swe-rex 源码，无法验证部署重启、并发与失败恢复的完整语义；相关结论只到 SWEEnv 包装层。
- 轨迹持久化为整文件 write_text，无临时文件/rename/fsync（sweagent/agent/agents.py:787；RetryAgent 在 :388 同样如此）；进程崩溃可能留下截断 .traj，且在 sweagent/run 与 agent/agents.py 未找到从 .traj 恢复会话的入口（grep resume/crash 无结果）。不可作为 Kiana 持久化参考。
- 测试覆盖：tests/test_agent.py:149-186 用 PredeterminedTestModel 验证格式错误 requery、trajectory 长度与 state 注入；tests/test_history_processors.py:26-40 验证 LastN 省略与 tag；replay 测试依赖 Docker（tests/test_run_replay.py:15,20-22），未在本机执行，因此重放机制只有源码证据。
- 许可证为 MIT（LICENSE:1），无复制限制；本任务仅做索引，未复制参考代码。
- README 的 'State of the art'、'Free-flowing & generalizable' 等是项目自述（docs 级），本快照未复现任何 SWE-bench 结果；本条目只把可追溯到源码/测试的机制作为结论，不把宣传语当证据。

#### aider

- **路径**：`reference_project/aider`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/Aider-AI/aider.git
- **Commit**：`5dc9490bb35f9729ef2c95d00a19ccd30c26339c`（快照 2026-05-22）
- **许可证**：Apache-2.0
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：medium

**是什么**：Python 终端 AI 结对编程 CLI：文本编辑协议、仓库地图与 git 自动提交。

**入口与调用链**：
- `reference_project/aider/aider/main.py` · `main`：CLI 入口（pyproject.toml 的 console script 为 aider = aider.main:main）：解析参数、加载模型与配置、构造 Coder，最后调用 coder.run(...)（main.py:1130、1162）。
- `reference_project/aider/aider/coders/base_coder.py` · `Coder.create`：按 edit_format 字符串在 coders.__all__ 中分派到具体 Coder 子类（diff/patch/wholefile/udiff/architect 等），见 base_coder.py:125-201；未知格式抛 UnknownEditFormat。
- `reference_project/aider/aider/coders/base_coder.py` · `Coder.run_one / Coder.send_message`：单条用户消息主链路：组装 ChatChunks → 流式调用 LLM → apply_updates → auto_commit → lint/test 反射。Coder 实例是状态拥有者（cur_messages/done_messages/aider_commit_hashes/reflected_message），RepoMap 持有 TAGS_CACHE 与 map_cache，GitRepo 封装真实 git；run_one 用 max_reflections 限制反射重试，apply_updates 把格式错误/异常转成 reflected_message（base_coder.py:924-947、1419-1624、2296-2345）。

**核心机制**：
- **repo_map_pagerank_context**：用 tree-sitter tags 查询提取每个文件的 def/ref 标识符（某些语言只有 def 时用 pygments 补 ref），把文件当作节点、标识符引用当作带权边：聊天文件/被提及文件提高 personalization，长度>=8 的蛇形/短横线/驼峰标识符 ×10，被聊天文件引用的边 ×50，引用次数取平方根抑制高频词，前导下划线或定义超过 5 个的文件 ×0.1；networkx PageRank 后把 rank 摊回 (file, ident)，再用二分搜索选取能塞进 max_map_tokens 的 tag 前缀，渲染成带缩进的代码骨架。README 宣称的 maps your codebase 在代码中确有实现。（证据：`reference_project/aider/aider/repomap.py:365 (get_ranked_tags)、489-512 (权重)、525 (pagerank)、545 (rank 摊回)、667-703 (token 预算二分)、710 (render_tree)、279 (tree-sitter tags 提取)`，证据等级：source）
- **editblock_partial_apply_and_failed_block_feedback**：SEARCH/REPLACE 文本协议：find_original_update_blocks 解析块；do_replace 经 replace_most_similar_chunk 先精确匹配，再容忍整体缺失的 leading whitespace、支持 ... 省略片段；apply_edits 逐块独立尝试，成功的块立即写盘，失败的块汇总成一条 ValueError 文本（列出未匹配的原块、Did you mean 相似行、已成功块数），作为 reflected_message 进入下一轮。注意：replace_most_similar_chunk 在 183 行提前 return，185 行的 edit-distance 模糊匹配是不可达代码。（证据：`reference_project/aider/aider/coders/editblock_coder.py:41 (apply_edits)、84 (失败块汇总)、100 (did you mean)、157-185 (replace_most_similar_chunk，183 为不可达 return)、439 (find_original_update_blocks)、602 (find_similar_lines)；reflected_message 交给下一轮：aider/coders/base_coder.py:2315`，证据等级：source）
- **post_edit_lint_test_reflection_loop**：每轮编辑落盘后的固定序列：auto_commit → auto_lint（lint_edited；有错则询问用户，同意后设 reflected_message）→ run_shell_commands（模型建议的 shell 命令需显式确认）→ auto_test（失败同样反射）。run_one 在 num_reflections < max_reflections 时把反射文本当作下一条 user 消息再次 send_message，实现模型自修复；测试/lint 结果的反射在代码中直接可见。（证据：`reference_project/aider/aider/coders/base_coder.py:932-947 (run_one 反射循环)、1585-1622 (commit/lint/test 序列)、1681 (lint_edited)、2375 (auto_commit)；aider/linter.py:82 (lint)`，证据等级：source）
- **auto_commit_with_generated_message_and_scoped_undo**：编辑落盘后自动 git commit：get_diffs 取改动，get_commit_message 用 LLM 生成提交信息（失败回退 (no commit message provided)），支持 author/committer/co-authored-by 归属开关与 --no-verify 控制；commit hash 记入 aider_commit_hashes，/undo 只允许撤销本会话产生的 commit，并逐项拒绝 merge commit、脏文件、新增文件不在父提交、已 push 等不安全场景。README 宣称的自动提交与撤销均有源码与测试支撑。（证据：`reference_project/aider/aider/coders/base_coder.py:2375、aider/repo.py:131 (commit)、326 (get_commit_message)、aider/commands.py:560-655 (raw_cmd_undo 的安全检查)；测试 tests/basic/test_coder.py:570、tests/basic/test_commands.py:1224`，证据等级：source）

**关联 Kiana 模块**：`kiana-tools`、`kiana-agent-core`、`kiana-session`、`kiana-compaction`

**Kiana 当前状态**：Kiana 的编辑、循环、恢复与压缩都是另一种设计，未发现与 aider 同构的实现。编辑：edit/multiedit 走工具调用，要求 oldText 精确且唯一，另有 NFKC→逐行 trimEnd→智能引号/破折号归一化的 fuzzy 回退与多次出现检查；apply_patch 复用 codex 风格补丁，先全量 hunk 预验证再写盘。循环：agent loop 把工具错误作为 is_error 的 ToolResultMessage 回传，并用 loop_guard 硬停，没有 aider 式的 reflected_message 重发。压缩：kiana-compaction 已有 should_compact/find_cut_point/compact 结构化摘要并由 AgentSession 自动触发。恢复：私有 git dir checkpoint，每个 workdir 独立 ref/index，绝不触碰用户 .git。仓库地图：crates/ 与 Cargo.lock 无 repo_map/RepoMap 或 tree-sitter 依赖，也未发现仓库地图/符号索引实现；spec 仅在语法高亮方案中提到 tree-sitter（spec/ca-cli.md:1612、spec/design-extension-runtime-js-shim-heavy.md:987），与 repo map 无关。read 工具只返回文件内容，没有大纲/符号摘要。（证据：`crates/kiana-tools/src/edit_diff.rs:197 (normalize_for_fuzzy_match)、473 (fuzzy_find_text)、567/588 (精确/唯一性错误文案)；crates/kiana-tools/src/apply_patch.rs:1-40 (codex 风格补丁与 seek_sequence)；crates/kiana-agent-core/src/agent_loop.rs:2729 (create_tool_result_message，is_error 回传)、403/851 (loop guard 硬停)；crates/kiana-compaction/src/compaction.rs:1037 (should_compact)、1490 (find_cut_point)、2522 (compact)；crates/kiana-session/src/agent_session/compaction.rs:462 (阈值自动压缩)；crates/kiana-session/src/checkpoint/mod.rs:1-27 (私有 git dir)、53 (mutating tools)、73 (ensure_checkpoint_before_tool)、364 (restore)`）

**与 Kiana 问题的契合**：部分对应，但没有架构级采纳点。aider 的三种核心机制在 Kiana 都已有不同形态的实现：编辑→工具调用+更强的 fuzzy 归一化；历史压缩→结构化切点摘要；自动提交/撤销→私有 checkpoint。真正可能补空白的只有 repo map（Kiana 无任何符号索引/仓库地图），但 Kiana 是 TS 行为保真重写，新增 repo map 属于产品级偏离，read/grep/find 已覆盖模型驱动检索；失败编辑块的带候选行反馈可作为工具错误文案的局部改进候选。

**值得研究**：
- Repo map 的预算化排序：tree-sitter tag + PageRank 权重 + 二分找 tree 规模，是否能在不改变 TS 协议的前提下为 Kiana 在超大仓库中的上下文选择提供可度量收益？应先做离线实验，不直接接线。
- 编辑失败反馈质量：aider 把失败的 SEARCH/REPLACE 块与 find_similar_lines 找到的实际代码一起回给模型，并只要求重发失败块；Kiana edit 当前只报 Could not find the exact text / must be unique，可对比这种带候选上下文的错误文案能否降低重试轮数。
- 撤销安全边界：aider /undo 对 commit 归属、merge、dirty、父提交存在性、已 push 逐项拒绝；Kiana checkpoint restore 已有 ledger 与 too-broad 检查，可对照审计是否缺同类保护。

**不适合迁移**：
- 把编辑结果自动 commit 进用户真实 git 仓库：与 Kiana 私有 git checkpoint 设计（绝不触碰用户 .git）和 TS 行为保真目标冲突，会造成重复的恢复机制与用户仓库历史污染。
- SEARCH/REPLACE 文本协议与按模型选择 edit_format 的分派：Kiana 是工具调用架构，edit/multiedit/apply_patch 已是工具，移植文本协议等于重写协议层。
- ChatSummary 的后台 threading 递归摘要：与 kiana-compaction 已有的切点+结构化摘要能力重复，且 Python 线程模型不适用于 Kiana 的单线程 LocalSet。

**版本 / 证据 / 许可证风险**：
- 快照为 2026-05-22 的 0.86.3.dev，非浅克隆（git rev-parse --is-shallow-repository 为 false）；核心机制稳定，但模型清单/litellm 适配部分版本敏感，不应作为 Kiana provider 设计依据。
- 文档与实现有差距：replace_most_similar_chunk 在 editblock_coder.py:183 提前 return，185 行的 edit-distance 模糊匹配不可达；注释所说的 best efforts 实际只覆盖精确、leading whitespace 与 ... 三种策略，引用时不能把边编辑距离算作有效机制。
- 测试覆盖不均衡：tests/basic/test_editblock.py:249-321 证明 leading-whitespace 容错，tests/basic/test_repomap.py:163 证明标识符进入地图，tests/basic/test_coder.py:570 与 tests/basic/test_commands.py:1224-1258 证明提交/撤销；但未找到针对 num_reflections/auto_lint/auto_test 反射循环的单元测试，该机制属未经测试证明（inference）。
- repo map 首次全仓扫描对大盘仓库很慢（repomap.py:393 有 Initial repo scan can be slow 提示），且依赖 networkx/tree-sitter-language-pack/pygments；Rust 复刻需引入新依赖（tree-sitter 语系包），按项目规范须同步 ARCHITECTURE.md 附录 A。
- 许可证为 Apache-2.0（LICENSE.txt:1），与 Kiana 兼容，可参考可移植；但 aider 是 Python 应用，没有可直接复用的 Rust 代码，tree-sitter query 文件随仓库分发，若复用需保留许可声明。

#### cline

- **路径**：`reference_project/cline`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/cline/cline.git
- **Commit**：`ea16751d6ae3ae1e443681994906bf29cbc45039`（快照 2026-11-05）
- **许可证**：Apache-2.0
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：medium

**是什么**：TypeScript 编码 Agent 单体仓：SDK 分层运行时 + CLI/VS Code/桌面共用 agent 与 hub 会话服务。

**入口与调用链**：
- `reference_project/cline/sdk/packages/core/src/ClineCore.ts` · `ClineCore.create / ClineCore.start`：SDK 公开入口：create 构造 RuntimeHost 与可选 automation（ClineCore.ts:212-247）；start 归一化 StartSessionInput 后委托 host.startSession，返回 sessionId 与事件订阅（ClineCore.ts:289-328）。
- `reference_project/cline/sdk/packages/agents/src/agent-runtime.ts` · `AgentRuntime.run / execute`：无状态 agent 循环：run 委托 execute；execute 建立 AbortController、重置状态，进入 while maxIterations 循环，串起模型调用、finishReason 分类、工具执行与 run-finished 事件（agent-runtime.ts:637-639、801-1105）。
- `reference_project/cline/apps/cli/src/main.ts` · `runCli`：CLI 入口：index.ts 顶层按 argv 分流 hub daemon / plugin sandbox / telemetry selfcheck 后动态导入 main.ts 的 runCli（apps/cli/src/index.ts:43-62、main.ts:150），再由 commander 解析子命令驱动 SDK。

**核心机制**：
- **compaction_sidecar_with_source_prefix_projection**：自动/手动压缩的产物不覆写 canonical transcript，而是独立 sidecar 文件：version=1，记录 source_message_count、source_prefix_hash（对固定字段序的源消息前缀做 sha256，明确排除易变的 id/ts）、压缩后的 messages 与 system_prompt。resume 时只有 canonical 前缀 hash 与 sidecar 完全匹配才投影（用 sidecar.messages 替换前缀、拼接尾部新消息），不匹配返回 undefined 并忽略该 sidecar。sidecar 用 writeFileAtomic 写（同目录临时文件 open wx → write → fsync → rename → best-effort fsync 目录），manifest 记录 compaction_path；JSON 损坏/版本不符只记 debug 日志并按缺失处理，删除 sidecar 不改变 canonical messages。写入前还有 source count/updated_at 的 stale-write guard。注意 messages 快照本身仍是 writeFileSync 全量覆盖（session-manifest-store.ts:238），原子性只覆盖 sidecar。（证据：`reference_project/cline/sdk/packages/core/src/session/models/session-compaction.ts:25; reference_project/cline/sdk/packages/core/src/session/models/session-compaction.ts:123; reference_project/cline/sdk/packages/core/src/session/models/session-compaction.ts:168; reference_project/cline/sdk/packages/core/src/session/stores/session-manifest-store.ts:282; reference_project/cline/sdk/packages/core/src/session/stores/session-manifest-store.ts:305; reference_project/cline/sdk/packages/core/src/session/stores/atomic-file.ts:23; reference_project/cline/sdk/packages/core/src/runtime/host/local-runtime-host.ts:1748; reference_project/cline/sdk/packages/core/src/session/services/persistence-service.test.ts:175`，证据等级：source）
- **measured_request_budget_for_compaction**：压缩触发不是只看消息字符估算：先算 requestInputTokens = system prompt + apiMessages + tools 的估算，overhead = request - apiMessages；当上一请求 provider 实际回报的 inputTokens 大于当前估算时，判定字符估算低估，按 actual/estimate 的比例缩小整个输入预算（上限 MAX_INPUT_UNDERESTIMATE_FACTOR=4），trigger = maxInputTokens*0.9，target≈0.7。auto 模式在模型未报告输入上限时直接跳过，避免用猜的默认 128k 误触发。压缩摘要 metadata 另记 tokensBefore/generatedAt/readFiles/modifiedFiles。（证据：`reference_project/cline/sdk/packages/core/src/extensions/context/compaction-shared.ts:15; reference_project/cline/sdk/packages/core/src/extensions/context/compaction.ts:304; reference_project/cline/sdk/packages/core/src/extensions/context/compaction.ts:334; reference_project/cline/sdk/packages/core/src/extensions/context/compaction.ts:351; reference_project/cline/sdk/packages/core/src/extensions/context/compaction.ts:364; reference_project/cline/sdk/packages/core/src/extensions/context/compaction.ts:395; reference_project/cline/sdk/packages/core/src/extensions/context/compaction-shared.ts:44`，证据等级：source）
- **finish_reason_classification_and_one_shot_recovery**：每轮按模型 finishReason 分类处理：aborted→抛 abort；空内容按 error/content-filter 区分失败；max-tokens 且无 tool call→强制走 prepareTurn 压缩并重试（每 run 一次），否则报不完整；unknown 且无工具活动→保留 partial 历史续写一次；可重试 provider error 只在“除 reasoning 外无可见内容、无 provider 工具活动、非 auth/overflow”时指数退避重试，避免重复副作用；context overflow 每 run 只压缩重试一次，第二次仍溢出则抛带行动建议的错误。Kiana 已有 length/overflow 的 compact-and-retry 与 provider retry，但 cline 的“重试前置条件（不得已有可见输出或工具活动）”值得对照。（证据：`reference_project/cline/sdk/packages/agents/src/agent-runtime.ts:849; reference_project/cline/sdk/packages/agents/src/agent-runtime.ts:876; reference_project/cline/sdk/packages/agents/src/agent-runtime.ts:933; reference_project/cline/sdk/packages/agents/src/agent-runtime.ts:938; reference_project/cline/sdk/packages/agents/src/agent-runtime.ts:1176; reference_project/cline/sdk/packages/agents/src/agent-runtime.ts:1308; reference_project/cline/sdk/packages/agents/src/agent-runtime.ts:1378; reference_project/cline/sdk/packages/agents/src/agent-runtime.ts:1390; reference_project/cline/sdk/packages/agents/src/agent-runtime.ts:1425`，证据等级：source）
- **turn_level_mistake_breaker_with_loop_detection**：SessionRuntime 在 runtime 事件流上做两级保护：(a) LoopDetectionTracker 用递归排序 object key 生成 toolCallSignature，连续相同调用达到 softThreshold=3 只追加上下文提醒，达到 hardThreshold=5 升级为 mistake（forceAtLimit）；(b) MistakeTracker 按 turn 聚合：只有“本轮有工具失败且无任何成功工具调用”才记一次 mistake，连续 maxConsecutiveMistakes（默认 6）触发 stop，或由 onLimitReached 回调返回 continue+guidance 并重置计数。stop 消息追加到会话并 abort 当前 runtime。注意这是 session 层对 runtime 事件的后处理，不是 runtime 内部循环逻辑。（证据：`reference_project/cline/sdk/packages/core/src/runtime/safety/loop-detection.ts:66; reference_project/cline/sdk/packages/core/src/runtime/safety/loop-detection.ts:113; reference_project/cline/sdk/packages/core/src/runtime/safety/mistake-tracker.ts:88; reference_project/cline/sdk/packages/core/src/runtime/orchestration/session-runtime-orchestrator.ts:474; reference_project/cline/sdk/packages/core/src/runtime/orchestration/session-runtime-orchestrator.ts:1422; reference_project/cline/sdk/packages/core/src/runtime/orchestration/session-runtime-orchestrator.ts:1524; reference_project/cline/sdk/packages/core/src/runtime/orchestration/session-runtime-orchestrator.ts:1567; reference_project/cline/sdk/packages/core/src/runtime/orchestration/session-runtime-orchestrator.test.ts:2688; reference_project/cline/sdk/packages/agents/src/agent-runtime.ts:650`，证据等级：source）

**关联 Kiana 模块**：`kiana-session-core`、`kiana-compaction`、`kiana-agent-core`、`kiana-session`

**Kiana 当前状态**：Kiana 已有实现覆盖 cline 的大部分机制，但形态不同。会话文件是 append-only JSONL，压缩摘要作为 Compaction 条目写进同一文件（带 first_kept_entry_id），并有 HistorySnapshot 事务回滚；现有实现中未找到独立 compaction sidecar 或 source-prefix 投影（检索 crates/kiana-session-core/src、crates/kiana-session/src 的 sidecar/compaction_state/source_prefix）。落盘已有 writer lease（进程内共享、跨进程 flock）与临时文件+fsync+rename 原子重写，和 cline 的 atomic-file 等价且更完整。压缩触发使用 usage 锚点 + 字符估算；锚点失效时纯字符估算，未找到 provider 实测输入修正（检索 crates/kiana-compaction/src、crates/kiana-session/src 的 previous_request/underestimate/request_overhead）。Agent loop 已有 12 种检测器、warn/stop 双阈值的 loop_guard，以及 length 截断工具调用失败化与 overflow compact-and-retry；在 crates/kiana-agent-core/src、crates/kiana-session/src 检索 consecutive_mistake/mistake/max_consecutive，未找到 turn 级连续失误上限。超大工具结果由 pruning 的 aggregate budget 落 artifact 并在旧结果上放占位符，bash 另有 full_output_path 临时文件，但没有 cline 式的“当前超大结果预览 + 会话级缓存 URI”。（证据：`crates/kiana-session-core/src/session_manager.rs:5619; crates/kiana-session-core/src/session_manager.rs:5306; crates/kiana-session-core/src/session_writer_lease.rs:66; crates/kiana-session-core/src/compaction_support.rs:127; crates/kiana-compaction/src/compaction.rs:971; crates/kiana-compaction/src/compaction.rs:1009; crates/kiana-compaction/src/compaction.rs:1037; crates/kiana-session/src/agent_session/request.rs:84-93; crates/kiana-session/src/agent_session/compaction.rs:283; crates/kiana-session/src/agent_session/mod.rs:568; crates/kiana-agent-core/src/loop_guard.rs:10; crates/kiana-agent-core/src/loop_guard.rs:153; crates/kiana-agent-core/src/agent_loop.rs:945; crates/kiana-agent-core/src/agent.rs:588; crates/kiana-compaction/src/pruning.rs:628; crates/kiana-tools/src/bash.rs:1582`）

**与 Kiana 问题的契合**：部分对应，但没有整体架构采纳点。真正的增量候选只有三处：压缩 sidecar 的“canonical 不可变 + 前缀 hash 投影 + 可安全删除”能否在不改 Kiana 会话 JSONL 格式的前提下作为派生状态引入；char 估算失效时用 provider 上一请求实测值修正预算；以及 turn 级 mistake 上限作为 loop_guard 之外的补充安全阀。cline 的 loop detection、overflow/max-tokens 恢复、原子写与 steering 队列在 Kiana 已有更完整或等价实现；manifest/messages 全量快照式持久化与 Kiana 的 append-only 设计相反，不能照搬。

**值得研究**：
- 压缩派生状态的崩溃一致性：可否把 kiana-session-core 的压缩摘要同时投影成带 source_prefix_hash 的可丢弃 sidecar（写入失败/哈希不匹配就忽略），用 ADR 评估它相对现有 append_compaction_transactional + HistorySnapshot 的收益，且不改变会话 JSONL 的对外格式。
- 压缩预算的实测修正：在 kiana-compaction 锚点失效的回退路径上，用上一请求 provider 回报的 input_tokens（含 cache_read）与当前 char 估算的比值缩放预算（上限 4x），并显式计入 system+tools 的 request overhead；先做离线对比，确认不改变既有阈值测试。
- turn 级连续失误安全阀：把 cline 的“整轮所有工具失败才计一次 + 默认 6 次 + 回调 guidance”与 Kiana loop_guard 的 per-call 检测做交叉实验，判断是否需要在 AgentSession 层增加可选上限，而不是改 agent_loop 默认行为。

**不适合迁移**：
- Session manifest + messages 全量快照式持久化：cline 每次 assistant 消息后 writeFileSync 重写整份 messages（session-manifest-store.ts:220-238），既非原子也不适合长历史；Kiana 的 append-only JSONL + 原子 rewrite 是更优设计，不能反向迁移。
- loop detection 的默认停止语义：Kiana 已有 12 类检测器的 loop_guard，且行为保真要求不得新增默认自动停止；cline 的 soft/hard 双阈值只能作为参数对照，不能替换既有实现。
- 把 cline 的 session artifact 目录结构/manifest schema 直接搬进 Kiana：会改变会话文件布局、列表发现与 TS 保真基线，属于兼容性破坏。

**版本 / 证据 / 许可证风险**：
- 许可证为 Apache-2.0（LICENSE 首行 Apache License Version 2.0），可研究可参考；但仓库是含 hub/cloud/connectors/desktop 的产品 monorepo，大量代码与本任务无关，检索时容易把产品编排误当核心 agent 机制。
- 快照 commit ea16751d6ae3ae1e443681994906bf29cbc45039（2026-11-05），非浅克隆（git rev-parse --is-shallow-repository 为 false）；上游迭代快，行号与默认值可能过期。
- 写入原子性不一致：writeFileAtomic 在 core/src 下仅被 session-manifest-store.ts:311 用于 compaction sidecar，messages 快照与 manifest 仍是 writeFileSync；把 cline 当作“全链路原子落盘范例”会得出错误结论。
- 在 sdk/packages/core/src/session 与 runtime/host 检索 flock/lockFile/lease 未找到会话文件锁（推断：多进程写同一 session 只有覆盖，没有跨进程互斥）；该仓库不能作为并发写安全性的证据来源。
- 本条目未执行任何 cline 测试（只读约束）；test 级线索来自测试文件断言文本（session/services/persistence-service.test.ts:175 与 runtime/orchestration/session-runtime-orchestrator.test.ts:2688）而非运行结果；hub/cloud/teams/schedules 等 README 宣称能力未验证，ToolResultCache 等未纳入机制清单的模块只做了顺带核对。

#### codex

- **路径**：`reference_project/codex`
- **类型**：开源仓库（Rust（codex-rs 主体）/JavaScript（codex-cli npm 包装）/TypeScript（app-server schema 生成类型与 TypeScript SDK））
- **仓库**：https://github.com/openai/codex.git
- **Commit**：`55897425e839d943a744c658701445ff732568a0`（快照 2026-11-06）
- **许可证**：Apache-2.0
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：**high**

**是什么**：OpenAI 的本地编码 Agent（Codex CLI），主体是 Rust 的 codex-rs，含会话日志、审批/沙箱执行与执行策略引擎。

**入口与调用链**：
- `reference_project/codex/codex-rs/cli/src/main.rs` · `fn main (line 1037)`：顶层 CLI 分发：解析 TopCli 后按子命令进入 exec/tui/app-server 等（main.rs:1165、1306、2543）；不同产品形态共用同一个 core。
- `reference_project/codex/codex-rs/exec/src/lib.rs` · `pub async fn run_main (line 271)`：非交互入口：先构建 in-process app-server 客户端，再用 ThreadStart/ThreadResume 协议启动或恢复 thread；start_thread 辅助函数在 exec/src/lib.rs:1433，最终由 core 的 ThreadManager::start_thread（core/src/thread_manager.rs:1267）创建 Session 与 CodexThread。
- `reference_project/codex/codex-rs/core/src/codex_thread.rs` · `CodexThread::submit (line 246)`：线程级公开提交 API：CodexThread 持有 Arc<Session>（codex_thread.rs:196）；状态拥有者是 Session 的 state: Mutex<SessionState> 与 services（session/session.rs:74-110），turn 循环 run_turn 接收 CancellationToken（session/turn.rs:217）。

**核心机制**：
- **Rollout 追加式会话日志与跨进程 writer 所有权**：每个 thread 一个只追加 JSONL，行是 RolloutLine（timestamp、可选 ordinal、tagged RolloutItem）。写入经 mpsc 交给独立 writer task：record_canonical_items 入队，persist/flush 用 oneshot ack 等待队列落盘，失败时保留 pending_items 供下次重试。跨进程所有权在 codex home 的 thread-writer-locks/<thread_id>.lock 上做 try_lock，另有 .coordination.lock 协调：acquire 先拿 coordination、首次清理 stale 锁、再锁 thread 文件；try_acquire_for_publication 在发布压缩 rollout 期间一直持有 coordination，并在发布前后复检源文件状态。冷 rollout 由后台 worker 用 zstd 压缩：临时文件写入后 verify_zstd + sync_all，再持 publication 锁 persist_noclobber，避免读者看到半成品。恢复时 select_input_compaction 选最新可用 Compacted 作为重放边界，重建 history、world state 与 context window 身份。另有 SQLite state DB 保存 thread metadata 并支持游标分页，session_index.jsonl 以追加方式记录 thread 重命名。（证据：`reference_project/codex/codex-rs/history/src/lib.rs:237; reference_project/codex/codex-rs/rollout/src/recorder.rs:1073; reference_project/codex/codex-rs/rollout/src/recorder.rs:1112; reference_project/codex/codex-rs/rollout/src/writer_lock.rs:45; reference_project/codex/codex-rs/rollout/src/writer_lock.rs:93; reference_project/codex/codex-rs/rollout/src/writer_lock.rs:137; reference_project/codex/codex-rs/rollout/src/writer_lock.rs:187; reference_project/codex/codex-rs/rollout/src/compression.rs:913; reference_project/codex/codex-rs/rollout/src/compression.rs:928; reference_project/codex/codex-rs/rollout/src/state_db.rs:45; reference_project/codex/codex-rs/rollout/src/session_index.rs:35; reference_project/codex/codex-rs/core/src/session/rollout_reconstruction.rs:66`，证据等级：source）
- **ToolOrchestrator：审批→沙箱→sandbox denial 检测→升级重试**：工具执行统一经 ToolOrchestrator::run：先由 tool.exec_approval_requirement 或 default_exec_approval_requirement 计算 ExecApprovalRequirement，并完成审批/缓存；再按 SandboxOverride、SandboxPreferences 与 SandboxManager::should_sandbox 选择初始 SandboxType，run_attempt 执行。若失败为 SandboxErr::Denied，且 tool.escalate_on_failure() 为真、approval policy 允许申请无沙箱审批（wants_no_sandbox_approval）、unsandboxed_allowed 成立，则构造 retry_reason 并重新审批（人类 once 批准只覆盖初始动作；Guardian 判决只覆盖被审权限），然后以 SandboxType::None 重试一次（orchestrator.rs:562-602）；否则原样返回 sandbox denial 输出。denial 判定是启发式而非确定性：SandboxType 非 None 且退出码非 0，先排除 exit 2/126/127，LinuxSeccomp 下 128+SIGSYS 判为拒绝，否则检查 stderr/stdout/aggregated 是否含 operation not permitted、permission denied、read-only file system、seccomp、landlock 等关键词。（证据：`reference_project/codex/codex-rs/core/src/tools/orchestrator.rs:125; reference_project/codex/codex-rs/core/src/tools/orchestrator.rs:402; reference_project/codex/codex-rs/core/src/tools/orchestrator.rs:446; reference_project/codex/codex-rs/core/src/tools/orchestrator.rs:481; reference_project/codex/codex-rs/core/src/tools/orchestrator.rs:562; reference_project/codex/codex-rs/core/src/tools/orchestrator.rs:602; reference_project/codex/codex-rs/sandboxing/src/denial.rs:13; reference_project/codex/codex-rs/core/src/tools/sandboxing.rs:349; reference_project/codex/codex-rs/core/src/unified_exec/process.rs:337`，证据等级：source）
- **execpolicy：Starlark 规则 DSL 与前缀/网络规则**：策略文件按 Starlark 解析（Dialect::Extended，启用 f-string），内建 prefix_rule(pattern, decision, match, not_match, justification, canonical_matching) 与 network_rule(host, protocol, decision, justification)。prefix_rule 把首 token 的每个 alternative 展开成 PrefixRule，首 token 固定、其余按 PatternToken/Single|Alts 做前缀匹配；canonical_matching 使用 NFD + full case folding + NFD 的 canonical key。match/not_match 示例在 parse 阶段登记并在 build 时校验（parser.rs:407）。Policy::check 对所有匹配规则取最严格决策：Decision 的 Ord 顺序是 Allow<Prompt<PromptUser<Forbidden，Evaluation::from_matches 用 max 聚合；无规则命中时回退到 heuristics fallback。运行时可通过 blocking_append_allow_prefix_rule 追加允许规则并持久化。（证据：`reference_project/codex/codex-rs/execpolicy/src/parser.rs:59; reference_project/codex/codex-rs/execpolicy/src/parser.rs:349; reference_project/codex/codex-rs/execpolicy/src/parser.rs:407; reference_project/codex/codex-rs/execpolicy/src/parser.rs:412; reference_project/codex/codex-rs/execpolicy/src/rule.rs:55; reference_project/codex/codex-rs/execpolicy/src/policy.rs:317; reference_project/codex/codex-rs/execpolicy/src/policy.rs:585; reference_project/codex/codex-rs/execpolicy/src/decision.rs:9; reference_project/codex/codex-rs/execpolicy/src/amend.rs:65`，证据等级：source）
- **测试证据：持久化恢复、sandbox 拒绝与策略严格性**：writer_lock_tests 覆盖竞争 owner 被拒且锁文件释放、首次获取清理 stale 锁但不误删活跃锁、publication 跳过 live writer 且保持 coordination；rollout_reconstruction_tests 覆盖从 compaction window 恢复、rollback 后 history 与 metadata 同步；session_index_tests 覆盖重命名后取最新名、损坏/缺失行跳过、index 锁在取消时超时且不写入；state_db_tests 覆盖并发启动 backfill 的等待与超时；core/tests/suite/tools.rs 覆盖 sandbox 拒绝时返回原始输出，以及 approval policy 禁止时 escalated 权限请求被拒绝后普通请求成功；execpolicy/tests/basic.rs 覆盖 match/not_match 示例校验与 strictest decision wins。（证据：`reference_project/codex/codex-rs/rollout/src/writer_lock_tests.rs:14; reference_project/codex/codex-rs/core/src/session/rollout_reconstruction_tests.rs:1459; reference_project/codex/codex-rs/rollout/src/session_index_tests.rs:520; reference_project/codex/codex-rs/rollout/src/state_db_tests.rs:98; reference_project/codex/codex-rs/core/tests/suite/tools.rs:677; reference_project/codex/codex-rs/core/tests/suite/tools.rs:575; reference_project/codex/codex-rs/execpolicy/tests/basic.rs:564; reference_project/codex/codex-rs/core/src/exec_tests.rs:40`，证据等级：test）

**关联 Kiana 模块**：`kiana-session-core`、`kiana-tools`、`kiana-sandbox`、`kiana-permissions`

**Kiana 当前状态**：Kiana 已有对应实现，但取舍明显不同。持久化：kiana-session-core 是 parentId 树形 JSONL，append_entry 先取 SessionWriterLease（进程内 Arc 共享 + 每文件 flock，锁文件不删除），再 refresh_file_identity、修正 parentId 后落盘（session_manager.rs:5494）；没有 Codex 的 codex-home 级 coordination lock、stale 锁清理与 publication 探测，也没有会话文件 zstd 冷压缩与 SQLite 索引（检索 crates/kiana-session-core/src 全部 .rs 与 crates/kiana-session-core/Cargo.toml，未见 zstd/rusqlite/coordination/publication；stale 仅见于 cleanup_stale_session_temps，用于清理崩溃残留的 .tmp 文件，不是 writer 锁清理），list_sessions 仍逐文件扫描并解析（session_manager.rs:4020）。执行安全：kiana-tools::bash 在 spawn 前用 ExecutionPolicy::resolve 得到 Allow/Deny，Deny 直接返回（bash.rs:749-752），随后 SandboxManager::spawn_relayed（bash.rs:771）；检索 crates/kiana-tools/src/{bash.rs,bash_executor.rs} 与 crates/kiana-sandbox/src/{lib.rs,execution_policy.rs,spawn.rs} 未找到 sandbox-denial 启发式或去沙箱自动重试（grep escalat/unsandboxed retry 无命中），后端不可用时是 fail-closed。权限规则：kiana-permissions 是类型化 PermissionRule（Tool/CommandPrefix/Approved 等）的 deny-overrides 引擎，evaluate 见 policy.rs:1027；检索 crates/kiana-permissions/src 未见 starlark/network_rule/not_match，lib.rs:8 明确写有参考 Codex 的 AskForApproval/execpolicy。（证据：`crates/kiana-session-core/src/session_manager.rs:5494; crates/kiana-session-core/src/session_writer_lease.rs:66; crates/kiana-session-core/src/session_writer_lease.rs:96; crates/kiana-core/src/file_lock.rs:39; crates/kiana-session-core/src/session_manager.rs:4020; crates/kiana-session-core/Cargo.toml:10; crates/kiana-session-core/tests/session_writer_lease.rs:1; crates/kiana-session-core/tests/session_atomic_write.rs:1; crates/kiana-tools/src/bash.rs:742; crates/kiana-tools/src/bash.rs:749-752; crates/kiana-tools/src/bash.rs:771; crates/kiana-sandbox/src/execution_policy.rs:340; crates/kiana-permissions/src/policy.rs:39; crates/kiana-permissions/src/policy.rs:50; crates/kiana-permissions/src/policy.rs:1027; crates/kiana-permissions/src/lib.rs:8`）

**与 Kiana 问题的契合**：直接命中 Kiana 当前两个活跃问题：会话文件的跨进程独占与崩溃恢复（本工作区正在新增 SessionWriterLease 与 atomic write 测试），以及工具执行的权限-沙箱闭环。Codex 同为 Rust、也把 approval/sandbox/retry 分层，可作为设计对照；但它的 session 事件日志格式、Starlark 策略 DSL 与默认去沙箱重试不能直接照搬，行为保真目标是 TS 参照实现。

**值得研究**：
- 对照 Codex rollout::WriterLockCoordinator 审查 Kiana 的 SessionWriterLease：评估是否需要 codex-home 级 coordination lock、首次 stale 锁清理、以及 try_acquire_for_publication 式“发布期间持锁 + 源文件状态复检”；用崩溃残留锁、fork/rename、压缩/重写与后台 writer 持锁窗口设计测试，而不是直接照搬删除锁文件的策略。
- 把 Codex 的 sandbox-denial 判定与 ToolOrchestrator 升级路径做成可选状态机：输入包括 SandboxType、退出码 2/126/127、LinuxSeccomp 的 128+SIGSYS 与输出关键词；流程是 denial → 询问用户 → 单次去沙箱重试并记录批准来源。需与 Kiana 现有 fail-closed ExecutionPolicy 及权限引擎逐条对齐，明确默认关闭。
- 评估在 kiana-permissions 的类型化 API 中增加 match/not_match 示例自校验与 network_rule 概念（不引入 Starlark），并用 Codex 的 strictest-decision-wins 语义核对 Kiana 的 deny-overrides 是否等价；同时评估会话列表的 append-only 索引与冷文件压缩是否值得引入，先测量 list_sessions 全扫描成本。

**不适合迁移**：
- Starlark 策略 DSL：需要引入 starlark crate、第二个策略引擎与代码执行面，和 Kiana 精确 pin 依赖、kiana-permissions 的类型化规则以及 TS 参照实现的配置格式冲突。
- RolloutItem/RolloutLine 的扁平事件日志与 ordinal/window id 模型：Kiana 会话文件是 parentId 树（resume/fork/导出都依赖它），直接换格式会破坏现有字节契约与 TS 兼容性。
- 默认去沙箱重试（escalate_on_failure 默认 true）：与 Kiana 明确的 fail-closed 语义相反；只能作为显式 opt-in 的产品能力，不能改变默认执行路径。

**版本 / 证据 / 许可证风险**：
- manifest 仍把 language 标为 TypeScript/JavaScript，与快照不符：仓库主体是 codex-rs（5881 个 .rs 文件、118MB）；802 个 .ts 中 778 个是 app-server-protocol 生成的 schema 类型，另有 sdk/typescript；codex-cli 仅 84K，且是 JavaScript npm 包装（bin/codex.js）。本条目 language 已按快照更正为 Rust 主体，所有结论均来自 codex-rs。
- 仓库极大，只定向阅读了 rollout/execpolicy/tools/sandboxing/session 相关模块，未做全库审计；cloud-tasks、guardian、code-mode、realtime 等子系统不在结论范围内。
- 部分行为受 Feature flag/配置控制（如 SandboxOverride、approval_policy、Granular 配置、TokenBudget），默认构建下的表现未验证；本条目未编译、未运行任何测试（任务禁止）。
- 集成测试存在网络依赖（core/tests/suite/tools.rs 使用 skip_if_no_network），且部分测试是 #[cfg(test)] 内部模块；测试存在不等于可在本环境复现。
- Codex 的 writer lock 会在首次获取时删除 stale 锁文件，而 Kiana 代码注释明确认为删除锁文件会引入 inode 替换竞态；照搬必须保留 coordination lock 并重新验证崩溃窗口。
- rollout 使用 serde_json 并专门绕过 arbitrary_precision 下 flattened enum 的缓冲问题；Kiana 落盘 JSON 强制走 kiana-json，不能复用其编解码工作区。
- 许可证为 Apache-2.0（LICENSE 首行确认），NOTICE 声明包含 Ratatui 的 MIT 派生代码；若未来复制代码需保留归属，本任务未复制任何源码。

#### deer-flow

- **路径**：`reference_project/deer-flow`
- **类型**：开源仓库（Python）
- **仓库**：https://github.com/bytedance/deer-flow.git
- **Commit**：`3067b5a5bd4782cba3623dfdba1f3b804075842c`（快照 2026-11-06）
- **许可证**：MIT
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：medium

**是什么**：字节跳动开源的 LangGraph 超级代理后端：Gateway、中间件链、沙箱、子代理、记忆与运行事件日志

**入口与调用链**：
- `reference_project/deer-flow/backend/packages/harness/deerflow/agents/lead_agent/agent.py` · `make_lead_agent / assemble_lead_agent`：langgraph.json 声明的图工厂：解析运行配置、解析模型、过滤工具、装配动态中间件链并编译 LangGraph 图，返回 LeadAgentAssembly。
- `reference_project/deer-flow/backend/packages/harness/deerflow/runtime/runs/manager.py` · `RunManager.create_or_reject / reconcile_orphaned_inflight_runs`：运行接纳、持久化 RunStore、租约心跳、失效租约孤儿接管与终态证明的拥有者。
- `reference_project/deer-flow/backend/packages/harness/deerflow/sandbox/lease.py` · `acquire_sandbox_client_lease / SandboxLeaseManager`：按 (thread_id, user_id) 绑定沙箱客户端租约，管理引用计数、空闲拆除与生命周期观察。

**核心机制**：
- **运行租约与孤儿接管（owner_worker_id / lease_expires_at / ownership_lost）**：RunRecord 持久化 owner_worker_id 与 lease_expires_at；worker 每 lease_seconds/3 续租，每 3 个周期扫描一次过期租约。接管走 claim_for_takeover 的条件更新，在 UPDATE 时重新核对租约，避免扫描后心跳续租被覆盖；本地 worker 一旦确认租约丢失即置 ownership_lost 并取消任务，不再尝试写终态，由对等 worker 落定。单 worker 模式关闭 heartbeat、lease 为 NULL，启动扫描直接把 inflight 行标为 error，保持旧行为。（证据：`reference_project/deer-flow/backend/packages/harness/deerflow/runtime/runs/manager.py:288-296（RunRecord 租约字段）; reference_project/deer-flow/backend/packages/harness/deerflow/runtime/runs/manager.py:2423（reconcile_orphaned_inflight_runs）; reference_project/deer-flow/backend/packages/harness/deerflow/runtime/runs/manager.py:2763（_heartbeat_loop）; reference_project/deer-flow/backend/packages/harness/deerflow/runtime/runs/manager.py:2668（_mark_ownership_lost）; reference_project/deer-flow/backend/packages/harness/deerflow/runtime/runs/store/base.py:450（claim_for_takeover 契约）`，证据等级：source）
- **事件日志提交不确定性的三分与隔离**：RunEventStore.put_batch 只有在能证明整批都未落盘时才抛 RunEventStoreNotCommittedError；RunJournal 据此把该批放回缓冲区稍后重试。任何其他异常（包括取消时结果未知）都视为 UNKNOWN，放入 _quarantined_batches 且永不再重放，并阻断后续 flush 与 durable receipt，避免“已提交但丢失 ACK”造成重复事件。（证据：`reference_project/deer-flow/backend/packages/harness/deerflow/runtime/events/store/base.py:31-40（NotCommitted 与 UNKNOWN 契约）; reference_project/deer-flow/backend/packages/harness/deerflow/runtime/journal.py:377（_quarantined_batches）; reference_project/deer-flow/backend/packages/harness/deerflow/runtime/journal.py:1438-1440（unknown outcome 隔离且不重试）`，证据等级：source）
- **压缩后可重新注入的 durable context 通道**：DurableContextMiddleware 从 checkpointed state channel 中取出 goal、summary、子代理委派账本、已加载技能文件等，先 HTML 转义、按字符预算截断，再拼成单条隐藏的 <durable_context_data> HumanMessage；开头附 authority contract，声明字段值是不可信数据而非指令。它在 summarization 之前捕获、之后注入，避免压缩丢掉活跃任务上下文。（证据：`reference_project/deer-flow/backend/packages/harness/deerflow/agents/middlewares/durable_context_middleware.py:1-20（设计说明）; reference_project/deer-flow/backend/packages/harness/deerflow/agents/middlewares/durable_context_middleware.py:43-58（authority contract）; reference_project/deer-flow/backend/packages/harness/deerflow/agents/middlewares/durable_context_middleware.py:101（_render_durable_context_data）; reference_project/deer-flow/backend/packages/harness/deerflow/agents/middlewares/durable_context_middleware.py:300（DurableContextMiddleware）`，证据等级：source）
- **终态发布与崩溃恢复测试矩阵**：测试直接覆盖崩溃窗口：unknown journal write 阻断 complete tail；terminal ACK 丢失时确认既有终态而不重复；并发孤儿恢复只有一个赢家发布 terminal；旧 owner 的 peer takeover 被拒绝。这些测试定义了“终态恰一次 + 不确定即隔离”的可验收语义。（证据：`reference_project/deer-flow/backend/tests/test_run_terminal_protocol.py:324（unknown journal write 阻断 tail）; reference_project/deer-flow/backend/tests/test_run_terminal_protocol.py:516（ACK 丢失不重复）; reference_project/deer-flow/backend/tests/test_run_terminal_protocol.py:748（并发孤儿恢复只有一个赢家）; reference_project/deer-flow/backend/tests/test_run_journal.py:523（unknown outcome 被 quarantine）; reference_project/deer-flow/backend/tests/test_gateway_run_recovery.py:289（SQLite 启动时回收孤儿 run）`，证据等级：test）

**关联 Kiana 模块**：`kiana-session`、`kiana-durable`、`kiana-compaction`、`kiana-resources`

**Kiana 当前状态**：Kiana 已有与 M1 同类的执行归属机制：SessionWriterLease 用 sidecar flock 做跨进程独占、进程内 Arc 共享一把锁；ExecutionController 用 pid+starttime 判活并在启动 sweep 中 Resume/Terminalize；DurableWorkStore 用 running→terminal 的 CAS 记录与 sweep 恢复。落盘侧已有 JSONL 追加前补换行、整文件 temp+rename+fsync 原子重写，以及 durable Session 首次失败即封闭（fail-closed）。压缩侧已有结构化摘要（Objective/Active/Next/Files），但检索 crates/kiana-compaction/src、crates/kiana-session/src、crates/kiana-agent-core/src 未找到把 goal/委派账本/技能作为独立 durable channel 在压缩后重新注入的实现（仅 structured_summary.rs 有 Objective section）；检索 crates/kiana-resources/src、crates/kiana-permissions/src、crates/kiana-builtin-extensions/src 未找到技能内容安全扫描。（证据：`crates/kiana-session-core/src/session_writer_lease.rs:66（SessionWriterLease::acquire）; crates/kiana-core/src/file_lock.rs:39（try_acquire_exclusive）; crates/kiana-session/src/execution.rs:384（ExecutionController::recover）; crates/kiana-session/src/execution.rs:955（claim_is_live，pid+starttime）; crates/kiana-session/src/subagent/work_store.rs:1-20（Work 账本 running/terminal 与 sweep）; crates/kiana-session-core/src/session_manager.rs:5306（rewrite_file 原子替换）; crates/kiana-session-core/src/session_manager.rs:5415（persist_last_entry，5453 起补尾换行）; crates/kiana-durable/src/session/session.rs:30-40（首个失败闩锁、fail-closed）; crates/kiana-compaction/src/structured_summary.rs:1-30（结构化摘要 section）; crates/kiana-session/src/acceptance.rs:12-16（已引用 deer-flow 的 acceptance_checks.py 与 tool_receipt.py）`）

**与 Kiana 问题的契合**：部分吻合。M1/M2 所属的崩溃恢复与状态一致性是 Kiana 的真实问题，但 Kiana 已用 flock + pid/starttime + CAS + fail-closed 覆盖了大部分；deer-flow 的增量价值集中在三点：(a) 压缩后活跃上下文的独立通道与最终 provider 请求可验证性；(b) 把写失败区分为“确定未提交/未知”并隔离 unknown 批次的策略；(c) 技能内容的安全扫描。deer-flow 的 Python/LangGraph/多 worker 整体架构与 Kiana 单线程 LocalSet、TS 行为保真目标差异大，不能整体移植。

**值得研究**：
- 压缩后 durable context：研究 goal、子代理委派账本、已加载技能如何以有界、转义、显式标注“数据非指令”的隐藏消息重新注入；验收必须用 kiana-agent-core 的 context_report 检查最终发往 provider 的请求，而不只是内部上下文对象。对照 reference_project/deer-flow/backend/packages/harness/deerflow/agents/middlewares/durable_context_middleware.py:101。
- 写失败三分类：为 kiana-session-core 的 append/rewrite 与 kiana-durable 的 commit 定义 definitely-not-committed / unknown 两类；unknown 批次必须隔离且不重放，并补齐“崩溃窗口 + 重复副作用”测试。对照 reference_project/deer-flow/backend/packages/harness/deerflow/runtime/events/store/base.py:31 与 runtime/journal.py:1438。
- 技能内容安全门禁：确定性静态规则先扫、LLM 审核其后、无法判定即 fail-closed 的 SkillScan 流程，覆盖 agent 管理/安装的 SKILL.md；评估接入 kiana-resources 技能加载与 kiana-permissions 信任边界的收益。对照 reference_project/deer-flow/backend/packages/harness/deerflow/skills/security_scanner.py:97 与 skills/skillscan/orchestrator.py:222。

**不适合迁移**：
- LangGraph middleware 链（构建期动态追加、clarification 必须最后等顺序不变量）绑定 Python/LangGraph 运行时；Kiana 的 agent loop 与 hooks 是 TS 行为保真实现，引入第二套 middleware runtime 会破坏行为对齐。
- FastAPI Gateway + Postgres 多 worker + Redis stream bridge + 租约心跳的部署模型；Kiana 是单进程 LocalSet + flock 单写者，直接搬运会制造重复 Runtime/重复 WorkStore 与两套 ownership 语义。
- per-thread AIO/Docker 沙箱与虚拟路径映射（/mnt/user-data、/mnt/skills）；Kiana 使用进程级 landlock/bwrap 沙箱与 kiana-env 远程执行，路径与生命周期语义不同。

**版本 / 证据 / 许可证风险**：
- 仓库体量极大（backend + frontend，1454 个测试文件，README 371KB）；本条目只按符号追踪 runtime/sandbox/skills 的核心链路，未做全库审计。
- 文档与代码有漂移：backend README 宣称 9 个 middleware，但 build_middlewares 会按配置动态追加更多（agent.py:470-760）；README/AGENTS.md 只作线索，机制结论均取源码。
- 快照为 commit 3067b5a5bd4782cba3623dfdba1f3b804075842c、2026-11-06，版本 2.3.0-dev，距快照仅 4 天且迭代很快；行号以该 commit 为准，后续可能漂移。未发现 .git/shallow，非浅克隆。
- MIT 许可证（LICENSE 首行 'MIT License'，copyright 2025 Bytedance Ltd. and/or its affiliates / 2025-2026 DeerFlow Authors），无 copyleft 限制；但 Python 参考代码不得复制进 Kiana，本条目只产出索引。
- 测试文件存在且断言了关键语义，但按约束未执行任何安装/构建/测试；'存在测试' 不等于 '测试通过'，证据等级按 test 记录而非验证结果。
- 与 Kiana 现有机制重叠风险高：再引入 lease/work-item 模型会与 SessionWriterLease、ExecutionController、DurableWorkStore 形成重复 ownership；任何采纳需 ADR 证明收益并给出回滚方案。

#### gemini-cli

- **路径**：`reference_project/gemini-cli`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/google-gemini/gemini-cli.git
- **Commit**：`3fd7d263466b9e5d30b2da1ebf85dae956a0fb86`（快照 2026-11-05）
- **许可证**：Apache-2.0
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：medium

**是什么**：Google 的企业向终端编码 Agent：工具调度、分层策略、会话记录与 JIT 上下文发现

**入口与调用链**：
- `reference_project/gemini-cli/packages/cli/src/gemini.tsx` · `main`：CLI 进程入口：加载 settings、构造 Config、处理 worktree/sandbox 与信号，随后进入交互或非交互执行路径。
- `reference_project/gemini-cli/packages/core/src/core/client.ts` · `GeminiClient.sendMessageStream`：单个用户回合的 public 入口：BeforeAgent hook → ContextManager 上下文管理/压缩 → Turn 流式模型请求，模型返回的工具调用交给 Scheduler。
- `reference_project/gemini-cli/packages/core/src/scheduler/scheduler.ts` · `Scheduler.schedule`：一批工具调用进入状态机：校验/策略/确认/执行/收尾；连续并行批次、队列与取消都在这里汇合。

**核心机制**：
- **工具调用状态机与连续并行批次（Scheduler + SchedulerStateManager）**：Scheduler 用 ToolCall 状态机编排一批调用：validating（BeforeTool hook、策略、参数校验）→ scheduled → awaiting_approval → executing → success/error/cancelled；状态唯一拥有者是 SchedulerStateManager 的 activeCalls Map 与 completedBatch。只有所有活动调用都进入 ready 状态才用 Promise.all 执行；仅当队首调用 isParallelizable（非 edit/topic；若该调用参数 wait_for_previous=true 则除外）时，才把后续连续可并行调用扩进同一批；并行结果按源顺序收集。工具结果若带 tailToolCallRequest，就在同一 callId 上替换成下一次调用继续执行，不回到模型。取消走 AbortSignal：排队请求被移除，活动调用被标 Cancelled 并 finalize。测试 scheduler_parallel.test.ts:372-506 锁定 [WRITE,READ,READ] 等分波语义。（证据：`reference_project/gemini-cli/packages/core/src/scheduler/scheduler.ts:139; reference_project/gemini-cli/packages/core/src/scheduler/scheduler.ts:519; reference_project/gemini-cli/packages/core/src/scheduler/scheduler.ts:542; reference_project/gemini-cli/packages/core/src/scheduler/scheduler.ts:562; reference_project/gemini-cli/packages/core/src/scheduler/scheduler.ts:836; reference_project/gemini-cli/packages/core/src/scheduler/state-manager.ts:47; reference_project/gemini-cli/packages/core/src/scheduler/state-manager.ts:70; reference_project/gemini-cli/packages/core/src/scheduler/state-manager.ts:155; reference_project/gemini-cli/packages/core/src/utils/tool-utils.ts:29`，证据等级：source）
- **分层优先级的策略引擎（PolicyEngine + TOML）**：TOML 规则按来源分 tier：默认/扩展/工作区/用户/管理员 = 1..5，最终优先级 = tier + priority/1000，规则按优先级降序匹配；决策只有 allow/deny/ask_user。shell 工具会先解析命令并做启发式降级（重定向、命令替换等可把 allow 降为 ask_user），并可挂 in-process/external safety_checker 与 hook checker；decision=allow 时还会读取参数里的 additionalPermissions 交给 SandboxManager。内置 policies/*.toml 覆盖 read-only/write/plan/yolo/non-interactive 等模式。policy-engine.test.ts:672,2524,3735,4077 覆盖 MCP 通配、checker、Plan Mode 与 disableAlwaysAllow。（证据：`reference_project/gemini-cli/packages/core/src/policy/policy-engine.ts:243; reference_project/gemini-cli/packages/core/src/policy/policy-engine.ts:730; reference_project/gemini-cli/packages/core/src/policy/policy-engine.ts:837; reference_project/gemini-cli/packages/core/src/policy/policy-engine.ts:926; reference_project/gemini-cli/packages/core/src/policy/config.ts:67; reference_project/gemini-cli/packages/core/src/policy/config.ts:68; reference_project/gemini-cli/packages/core/src/policy/config.ts:69; reference_project/gemini-cli/packages/core/src/policy/config.ts:70; reference_project/gemini-cli/packages/core/src/policy/config.ts:71; reference_project/gemini-cli/packages/core/src/policy/types.ts:10; reference_project/gemini-cli/packages/core/src/policy/types.ts:384`，证据等级：source）
- **追加式会话 JSONL 与控制记录（ChatRecordingService）**：会话写成一行一条 JSON 的 session-*.jsonl。普通消息直接 appendFileSync；修改、回退和元数据不重写文件，而是追加控制记录：$patch 修改消息/toolCalls 或 removeIds，$rewindTo 删除目标消息及其后所有消息，$set 更新 metadata/memoryScratchpad，读取时顺序重放。内存只保留最近 MAX_HISTORY_MESSAGES=50 条消息。文件不可读时用临时文件 + rename 原子重写，并把旧文件改名为 .unreadable-<ts> 保留；重写失败会清理临时文件。chatRecordingService.test.ts:333,442,480 覆盖 resume、不可读文件保留与 tmp 清理；append 路径没有 fsync，崩溃窗口比 Kiana 的 writer lease + 原子重写更弱。（证据：`reference_project/gemini-cli/packages/core/src/services/chatRecordingService.ts:670; reference_project/gemini-cli/packages/core/src/services/chatRecordingService.ts:942; reference_project/gemini-cli/packages/core/src/services/chatRecordingService.ts:949; reference_project/gemini-cli/packages/core/src/services/chatRecordingService.ts:965; reference_project/gemini-cli/packages/core/src/services/chatRecordingService.ts:1079; reference_project/gemini-cli/packages/core/src/services/chatRecordingService.ts:1410; reference_project/gemini-cli/packages/core/src/services/chatRecordingTypes.ts:13`，证据等级：source）
- **JIT 子目录上下文发现（GEMINI.md）**：read_file/write_file/edit/read_many_files/ls 在访问路径时调用 discoverJitContext → MemoryContextManager.discoverContext → loadJitSubdirectoryMemory：从访问路径（文件取父目录）向上遍历到最近的 git root，边界标记可配；只加载尚未加载过的上下文文件，并用路径集合 + 文件 identity 双去重以处理大小写不敏感文件系统；访问路径不在任何信任根内则返回空。发现内容以固定前后缀追加到工具输出，发现失败被 catch 吞掉，不影响工具主操作。memoryContextManager.test.ts:199 与 jit-context.test.ts:12 覆盖该行为。（证据：`reference_project/gemini-cli/packages/core/src/tools/jit-context.ts:20; reference_project/gemini-cli/packages/core/src/context/memoryContextManager.ts:141; reference_project/gemini-cli/packages/core/src/utils/memoryDiscovery.ts:512`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-permissions`、`kiana-session-core`、`kiana-resources`

**Kiana 当前状态**：kiana-agent-core 已有工具顺序/并行执行（execute_tool_calls / execute_tool_calls_parallel，ToolExecutionMode + join_all_ordered + CancellationToken），但没有 gemini 式显式审批状态机与 tail call；权限审批由 kiana-session 的 refusal_for 围绕 PermissionEngine 完成。kiana-permissions 已有模式、tool/command/path 规则、deny-overrides、shell 分析与结构化审批，但没有 TOML/tier 优先级与 safety checker 管线。kiana-session-core 已是 append-only JSONL 树（id/parentId/leaf）+ writer lease + 原子重写，与参考的扁平控制记录模型不同。kiana-resources 只在资源加载时读取全局与 cwd 祖先的 AGENTS.md/CLAUDE.md；检索 crates/kiana-tools/src、crates/kiana-session/src、crates/kiana-agent-core/src 未找到工具访问子目录时的 JIT/动态上下文发现调用。（证据：`crates/kiana-agent-core/src/agent_loop.rs:1871; crates/kiana-agent-core/src/agent_loop.rs:1885; crates/kiana-agent-core/src/agent_loop.rs:2020; crates/kiana-agent-core/src/agent_loop.rs:2780; crates/kiana-permissions/src/policy.rs:508; crates/kiana-permissions/src/policy.rs:1027; crates/kiana-session/src/agent_session/tool_policy.rs:464; crates/kiana-session/src/agent_session/tool_policy.rs:550; crates/kiana-session-core/src/session_manager.rs:5; crates/kiana-session-core/src/session_manager.rs:5306; crates/kiana-session-core/src/session_manager.rs:5415; crates/kiana-session-core/src/session_manager.rs:5492; crates/kiana-session-core/src/session_writer_lease.rs:3; crates/kiana-session-core/src/session_writer_lease.rs:5; crates/kiana-resources/src/loader/context_files.rs:65; crates/kiana-resources/src/loader/context_files.rs:155; crates/kiana-resources/src/loader/mod.rs:1281`）

**与 Kiana 问题的契合**：部分契合。Scheduler 与会话格式和 Kiana 已有实现重叠：直接移植会与 kiana-agent-core 的 prepare/execute 工具路径、kiana-session-core 的树形会话格式重复，并破坏 TS 行为保真。可操作价值集中在两处：(1) kiana-resources 缺少工具访问子目录时的 JIT 上下文发现，参考实现给出了信任根、git 边界、路径与 identity 双去重、失败降级的完整小机制；(2) kiana-permissions 可借鉴多来源 tier + priority 及 safety checker 组合，用于表达默认/扩展/工作区/用户/管理员规则冲突。其余机制作为反面参照，用于确认现有设计边界。

**值得研究**：
- JIT 子目录上下文发现：研究在 kiana-resources 现有 load_project_context_files（仅 cwd 祖先 + 全局）之外，按工具访问路径向上发现嵌套 AGENTS.md/CLAUDE.md 的边界、路径/file identity 双去重与失败降级；需评估是否做成 opt-in，避免改变与 TS 参照实现的默认行为。
- 策略规则来源分层：研究 tier 1..5 + priority/1000 与 always-allow 优先级 950/1000 如何解决多来源规则冲突；对照 kiana-permissions 的 deny-overrides/Ask 优先级，判断是否需要显式 source tier 才能表达“用户总是允许但 deny 仍赢”的语义。
- 模型可控的批次屏障：研究为每个工具 schema 注入 wait_for_previous 布尔参数、由模型声明依赖前序结果的机制（tools.ts:546-577、tool-utils.ts:29），评估 Kiana 在默认全并行 + ToolExecutionMode 之外是否需要更细粒度屏障，以及新增参数对模型可见工具 schema 与行为保真的影响。

**不适合迁移**：
- Scheduler + MessageBus 的确认架构：Kiana 是单线程 LocalSet，审批已由 kiana-session 的 refusal_for/ApprovalDecision 直接驱动；引入 EventEmitter 式 MessageBus 与第二套工具状态机会与 kiana-agent-core 的 prepare/execute 流程重复，且没有证据表明现有路径存在缺陷。
- ContextManager/ContextProcessor 图与处理器管线：这是 gemini-cli 自带的第二套上下文编译器（图节点、触发器、hysteresis、processor 结果总线），与 kiana-compaction 的切点/摘要/剪枝以及 TS 行为保真冲突，属于典型的重复 Context Compiler 风险。
- 扁平 JSONL 控制记录（$patch/$rewindTo/$set）：Kiana 会话格式是 id/parentId/leaf 的 append-only 树，并已有 writer lease 与原子重写；改成参考的扁平消息列表 + 控制记录会破坏跨语言字节级格式兼容。

**版本 / 证据 / 许可证风险**：
- 项目状态风险：README 明确 Gemini CLI 仅面向企业 Code Assist，免费层已迁移到 Antigravity CLI，且不为 Gemini 4+ 调优（README.md:13-15）；当前版本是 0.69.0-nightly 构建（package.json:3; packages/cli/package.json:3），后续维护与路线图存在不确定性。
- 文档与实现差异：reference_project/gemini-cli/docs/core/index.md:61-62 宣称 chat history compression “designed to be lossless in terms of the information conveyed”，但压缩路径本身即有损：truncateHistoryToBudget（reference_project/gemini-cli/packages/core/src/context/chatCompressionService.ts:364，调用点 :523）在 functionResponse 超过 COMPRESSION_FUNCTION_RESPONSE_TOKEN_BUDGET=50_000（:274）时把完整输出写入临时文件并以截断消息替换（:416、:423）；摘要由 LLM 生成 <state_snapshot>（generateContent :595，summary 取回 :614）并以其替换被压缩历史（:643、:665-678），另有专门的遗漏自检（:616-641，提示词要求检查是否遗漏技术细节），说明实现目标只是保留关键信息而非无损。工具输出掩码是同一 client 管线中独立的上下文管理机制（reference_project/gemini-cli/packages/core/src/context/toolOutputMaskingService.ts:68 的 mask()；累计工具 token 越过 protectionThresholdTokens 后进入可裁剪区 :125，默认见 :25；可裁剪量超过 minPrunableThresholdTokens 才批量执行 :151，默认见 :26；完整输出先落盘（:190）再以 <tool_output_masked> 头尾预览替换（:215-231），并按标记幂等跳过（:288-289）），文档在 reference_project/gemini-cli/docs/reference/configuration.md:2429-2444 单独说明，因此不应拿它反证上述 lossless 声明，但它同样是有损路径。结论：docs 的 lossless 声明不能作为机制证据，Kiana 侧研究与移植必须以源码/测试为准。
- 测试证据边界：scheduler_parallel.test.ts、policy-engine.test.ts、chatRecordingService.test.ts、memoryContextManager.test.ts 存在并锁定行为，但均为 vitest 单元/集成测试（大量 mock），没有跨模型端到端收益或故障注入基准；本条目只把它们当作行为契约证据，不当作性能/正确性证明。
- 移植成本未量化：scheduler/policy/recording 深依赖 @google/genai 的 Content/FunctionCall、Node EventEmitter 与同步 fs API；Rust 侧需重塑类型与取消语义，本条目未做移植工作量或性能基准。
- 快照新鲜度与许可证无异常：快照日期 2026-11-05、commit 3fd7d26、git rev-list 显示完整克隆（非 shallow），LICENSE 首行为 Apache License 2.0，与 manifest 的 Apache-2.0 一致；未发现版本过期或浅克隆问题。

#### goose

- **路径**：`reference_project/goose`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/aaif-goose/goose.git
- **Commit**：`4facf56cbab049142809d9afa4648ebe6823ba80`（快照 2026-11-06）
- **许可证**：Apache-2.0
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：medium

**是什么**：Linux 基金会 AAIF 维护的通用 Rust AI agent，CLI/桌面/ACP 共享持久化会话与状态机回合

**入口与调用链**：
- `reference_project/goose/crates/goose/src/agents/services.rs` · `StateMachineServices::reply`：单回合总入口：先持久化用户消息，再启动 state-machine turn，返回 AgentEvent 流；CLI 在 crates/goose-cli/src/session/mod.rs:1373 调用，ACP 在 crates/goose/src/acp/server.rs:2292 调用
- `reference_project/goose/crates/goose/src/agents/state_machine_builder.rs` · `build_state_machine`：把审批、PreToolCall hook、skill/recipe、工具执行、未处理工具调用、subagent、steer、压缩、retry、stop hook、max turns 等 Operation 与最终 Inference 串成有序 pipeline
- `reference_project/goose/crates/goose/src/acp/server/load_session.rs` · `AcpConnection::handle_load_session`：加载已存会话时从持久化消息重建 pending tool confirmation，重发权限请求并在需要时调用 resume_turn 继续回合（load_session.rs:401-451）

**核心机制**：
- **持久化会话驱动的可重入 Operation 状态机**：StateMachine::run 每轮都通过 SessionLoader 重新 load 会话，按固定顺序尝试 Operation；Operation 只从持久化 conversation 推导是否适用并返回 effects；effects 由 EffectHandler 先在持久化循环里批量落库，再在第二轮循环 emit 派生事件（HistoryReplaced/Usage 等，session.rs:143-175）。普通 message 事件由 Emitter 在操作内部即时发出（services.rs:31-33 说明这是唯一 live-event boundary），只有 ToolConfirmation 请求特意延后到落库之后，避免用户响应早于持久化（session.rs:146-149）。builder 顺序见 state_machine_builder.rs:123-217（审批→hook→skill/recipe→工具执行→未处理调用→subagent→steer→压缩→retry→stop hook→max turns→Inference）。这不是持久化 FSM 状态表，而是每次从消息重建的 pipeline。（证据：`reference_project/goose/crates/goose-agent/src/machine.rs:233; reference_project/goose/crates/goose/src/agents/state_machine/session.rs:53; reference_project/goose/crates/goose/src/agents/state_machine_builder.rs:123`，证据等级：source）
- **工具调用状态完全由持久化消息与元数据推导**：tool_calls() 扫描 ToolRequest/ToolResponse/ActionRequired，并结合 ToolRequest.tool_meta 里的 goose.executable 标志，得出 Responded/Unchecked/Executable/Blocked/AwaitingUser/UserAnswered；审批 Operation 只处理 Unchecked，执行 Operation 只处理 Executable，不依赖内存中的回合状态。取消路径会为仍 open 的调用补一条合成失败 ToolResponse（machine.rs:74-88）。（证据：`reference_project/goose/crates/goose-agent/src/tool_call_state.rs:29; reference_project/goose/crates/goose/src/agents/state_machine/ops_toolcalling.rs:823; reference_project/goose/crates/goose-agent/src/machine.rs:74`，证据等级：source）
- **工具审批持久化与跨加载 resume**：Ask 决策写成 assistant 的 ActionRequired(ToolConfirmation) 消息（user_only），用户决定写成 ActionRequired(ToolConfirmationResponse) 消息；submit_tool_confirmation 先读取持久化会话校验请求存在、无冲突决定、无既有响应，再 add_message。ACP handle_load_session 用 pending_tool_confirmations 从会话消息重建待确认列表，重发权限请求并调用 resume_turn 继续执行；resume_turn 只有在存在 pending 确认或未应用的确认响应时才启动。（证据：`reference_project/goose/crates/goose-agent/src/tool_approval.rs:134; reference_project/goose/crates/goose/src/agents/state_machine/tool_confirmation.rs:100; reference_project/goose/crates/goose/src/acp/server/load_session.rs:401; reference_project/goose/crates/goose/src/agents/services.rs:960`，证据等级：source）
- **resume/取消/压缩生命周期的行为测试**：状态机测试用 dummy provider 与计算器扩展锁定：确认后 resume 会真正执行工具并只产生一次结果（agent_reply.rs:191 state_machine_confirmation_through_agent_resumes_tool_call）；中断 inference 会保存已流式输出并为其 tool request 补结果（cancellation.rs:67）；主动/手动压缩后使用替换后的 usage 继续、上下文错误压缩有上限（compaction_lifecycle.rs:21 等）。这证明 resume 是可执行行为而非仅有结构，但不能证明真实进程 kill -9 的场景。（证据：`reference_project/goose/crates/goose/src/agents/state_machine/tests/agent_reply.rs:191; reference_project/goose/crates/goose/src/agents/state_machine/tests/cancellation.rs:67; reference_project/goose/crates/goose/src/agents/state_machine/tests/compaction_lifecycle.rs:21`，证据等级：test）

**关联 Kiana 模块**：`kiana-session-core`、`kiana-session`、`kiana-permissions`、`kiana-agent-core`

**Kiana 当前状态**：Kiana 已有独立的 agent loop（事件流、顺序/并行工具执行 join_all_ordered）与 append-only JSON 会话树；恢复层在加载时把会话分类为 Clean/InterruptedPrompt/InterruptedTurn/DegradedHistory，对悬挂 tool_call 合成失败结果且明确绝不重新执行。权限是纯策略引擎（Allow/Ask/Deny）加运行期 permission_card 询问，用户决定只写回 settings 规则；在 crates/kiana-session-core/src、crates/kiana-session/src、crates/kiana-ext-api/src 检索 ToolConfirmation/ActionRequired/tool_confirmation 均未找到，即没有把“待审批工具调用 + 用户决定”持久化为会话条目。因此 goose 的审批持久化/跨加载 resume 属于 Kiana 现有实现中未找到的能力；而会话恢复、压缩触发、并行工具执行、审批策略本身 Kiana 已有等价或更细的实现。（证据：`crates/kiana-agent-core/src/agent_loop.rs:1871; crates/kiana-session-core/src/recovery.rs:261; crates/kiana-session-core/src/session_manager.rs:5415; crates/kiana-session/src/agent_session/tool_policy.rs:659; crates/kiana-permissions/src/policy.rs:548`）

**与 Kiana 问题的契合**：同一问题域：回合在工具审批处中断后如何恢复。Kiana 目前把未完成调用一律在加载时合成失败结果（recovery.rs 文件头与 261-267），无法在重启后接受用户批准并继续执行；goose 用持久化 ActionRequired 消息 + load 时重发确认 + resume_turn 给出了可运行的替代语义。这是 Kiana 的真实缺口，但只占 goose 架构的一小部分，其余（状态机重写、SQLite 会话、extension lease）与 Kiana 的 TS 行为保真、append-only 会话格式和单线程 LocalSet 不匹配，不能作为整体重写理由。

**值得研究**：
- 在 Kiana 的 append-only 会话中增加等价的“待审批工具调用 + 用户决定”条目，使 load 后能像 goose 一样 resume 而不是一律合成失败；先确认该语义与 TS 参照实现/现有 recovery 分类是否冲突，并复现 goose 的冲突校验（同一 request 只允许一个决定、已有 ToolResponse 后拒绝再决定，tool_confirmation.rs:148-187）。
- 用 goose 作为反例设计崩溃窗口测试：goose 在工具执行前持久化 executable 标记、执行后才写 ToolResponse，硬崩溃会重新派发同一调用；Kiana recovery 明确“绝不重新执行”（recovery.rs:9-19）。应写 kill -9 用例验证 Kiana 不会重复副作用，并决定是否需要额外的“执行中/进行中”记录。
- 核对上下文压缩的 usage 锚点：goose 在 reported usage 不含最新 tool 结果时补算 unreported tool tokens（proactive_compaction.rs:11-42）；Kiana 用 estimate_projected_context_tokens 从最后 usage 锚点后逐条估算（compaction.rs:971-1005）。用一个 usage 之后紧跟大 tool result 的会话测试确认 Kiana 不会低估，若低估则是可量化的阈值 bug。

**不适合迁移**：
- SQLite 会话存储（sessions/messages/usage_ledger + WAL + BEGIN IMMEDIATE，session_manager.rs:1140-1265）不能替换 Kiana 的 append-only 会话文件：Kiana 的条目树、键序与 raw 回放由 TS 参照实现锁定，且已用 writer lease/flock 解决跨进程并发。
- goose-agent 的 Operation/EffectHandler 抽象与 wasm 的 MaybeSend/MaybeSend 条件编译是为 WASM 与跨语言 SDK 服务；Kiana 是单线程 LocalSet、大量 !Send 状态，引入同型泛型 pipeline 只会增加抽象层，且与现有 agent loop 语义重复。
- 通用 agent 的 MCP Extension/ExtensionLease 模型（每会话 lease、working_dir 重绑定、extension mutation）与 Kiana 的 TS 保真工具/MCP 层职责重叠；直接移植会重复 kiana-mcp/kiana-tools/kiana-extensions 已有边界。

**版本 / 证据 / 许可证风险**：
- 证据来自本地快照（manifest snapshot_date=2026-11-06，commit=4facf56cbab049142809d9afa4648ebe6823ba80），无法用 git 历史校验相关性；快照仅 4 天旧，版本过期风险低。工作区版本为 1.58.0（Cargo.toml:9）。
- 文档与实现不一致：AGENTS.md:131 宣称 Agent 入口是 crates/goose/src/agents/agent.rs，但该文件不存在；实际入口是 crates/goose/src/agents/services.rs:813 与 state_machine_builder.rs:92。任何“按文档推断架构”的结论都不可靠。
- 许可证判断正确：LICENSE 首行为 “Apache License”，与 manifest 的 Apache-2.0 一致；但若未来复制源码需保留版权/NOTICE 声明，本任务未复制任何代码。
- 重复副作用窗口（source 推导）：执行前已把 goose.executable=true 持久化，若进程在工具执行完成、ToolResponse 落库之前崩溃，重启后该 request 仍被视为 Executable 并会再次派发；ops_toolcalling.rs:823-990 未见执行中去重标记，machine.rs:74-88 的合成结果只在 cancel 路径写入。
- goose 的上下文相关性机制自述为 observation-only 实验（ops_context_relevance.rs:1-5），默认关闭且需 GOOSE_CONTEXT_RELEVANCE_SHADOW（state_machine_builder.rs:59-69）；仓库未提供收益数据，不能把该机制当作已验证的上下文优化。
- 测试覆盖限于进程内 load/resume（agent_reply.rs:191、cancellation.rs:67），未找到真实进程 kill/重启的崩溃测试；关于崩溃窗口与持久化完整性的判断属于 inference，需要 Kiana 侧实验验证。
- goose 是通用 agent，工具主要经 MCP 扩展提供，不是 coding-agent 专用工具链；其权限模型（PermissionManager/GooseMode）与 Kiana 的 policy engine 语义不同，不能逐字段对照。

#### hermes-agent

- **路径**：`reference_project/hermes-agent`
- **类型**：开源仓库（Python（核心）/TypeScript（ui-tui、apps/desktop、web、website））
- **仓库**：https://github.com/NousResearch/hermes-agent.git
- **Commit**：`90d6b98fd86d20981ee06ddd5b7d93e4320f26a4`（快照 2026-11-05）
- **许可证**：MIT
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：medium

**是什么**：Nous Research 的多平台个人 AI agent：Python 核心 + SQLite 会话，含跨进程 turn 租约、上下文压缩与渐进式工具披露。

**入口与调用链**：
- `reference_project/hermes-agent/run_agent.py` · `AIAgent (run_agent.py:214)`：公开门面：由多个 mixin 组装，构造约 60 个参数；chat/run_conversation 从 TurnFacadeMixin 进入，先做会话租约准入与历史重载，再调用 conversation_loop.run_conversation。
- `reference_project/hermes-agent/agent/conversation_loop.py` · `run_conversation (conversation_loop.py:1808)`：一次 turn 的主循环：阶段化执行 begin_iteration、prepare、assemble request、preflight gate、API retry、tool round、finalize；循环条件同时受 max_iterations 与 IterationBudget 约束。
- `reference_project/hermes-agent/model_tools.py` · `handle_function_call (model_tools.py:886)`：所有模型工具调用的唯一分派入口：参数矫正 → hook/middleware/approval → registry 执行 → post hook；tool_search bridge 调用在此解包并重入真实工具。

**核心机制**：
- **跨进程会话 turn lease（TTL 行租约 + holder fence + 活性看门狗）**：每个会话（按压缩 lineage 根聚合）在 state.db 的 session_turn_leases 行上串行化 turn，holder 形如 pid=...:turn=...。TTL 300s，每 60s 以 holder-qualified UPDATE 续约；未获准时最多等待 1800s，可被 should_abort 打断；expires_at 过期或 holder 是已死本地 PID 时允许回收。写路径在同一事务内重验 holder 并前推过期时间，防止被回收的旧 holder 继续 flush；续约失败/错过视为租约丢失并 hard interrupt 当前 turn。独立 liveness watchdog 以 activity clock 判定 stall（租约续约不算进度）。turn 结束顺序为 stop_refresher → join_threads → clear_interrupt → holder-fenced release。（证据：`reference_project/hermes-agent/agent/turn_facade_lease.py:26-38,201-259; reference_project/hermes-agent/hermes_state_compression.py:711-860; reference_project/hermes-agent/hermes_state_messages.py:246-266`，证据等级：source）
- **阶段化 turn 循环与预算/恢复阶梯**：run_conversation 把一次 turn 拆成 begin_iteration → prepare_iteration → assemble_api_request → preflight gate → API retry → normalize response → tool round/finish；每个阶段返回 break/continue/return 控制循环。循环受 max_iterations 与每 agent 独立的 IterationBudget 双重约束（budget 消耗可 refund）；预算耗尽后仍可授予一次 _budget_grace_call（例如 reasoning-only stall 切 fallback 时），该 grace 在下一次迭代消费后不可再得。工具调用统一经 handle_function_call 进入注册表；agent 级工具先在 agent/tool_executor.py 的 INLINE_TOOL_EXECUTORS 表中拦截。（证据：`reference_project/hermes-agent/agent/conversation_loop.py:1751-1806; reference_project/hermes-agent/agent/turn_truncation.py:582-643; reference_project/hermes-agent/agent/iteration_budget.py:25-59; reference_project/hermes-agent/model_tools.py:886-1000`，证据等级：source）
- **两阶段上下文压缩（确定性 prune + LLM 摘要 + 确定性 fallback）**：压缩先跑不调用 LLM 的 tool-result prune：去重字节相同的 tool result、摘要非尾部超大结果、截断超大 tool_call 参数、退休旧图像，并按消息条数保护最近尾部。提交 prune 需要达到最小 reclaim 且有重新增长的 runway，因为它会破坏 prompt cache。随后选切点、生成结构化摘要；摘要流 stall/失败先重试 fallback_chain，仍失败则走确定性 fallback 摘要。gateway 另有 0.85 阈值的 session hygiene 作为安全网，高于 agent 默认 0.50 阈值。原生 OpenAI Responses 路由可启用服务端 compaction item，本地压缩器保留为 fallback。（证据：`reference_project/hermes-agent/agent/context_compressor_prune.py:37-58; reference_project/hermes-agent/agent/context_compressor.py:104-107; reference_project/hermes-agent/gateway/run_turn_hygiene.py:94-103; reference_project/hermes-agent/agent/native_compaction.py:1-10; reference_project/hermes-agent/agent/agent_init.py:1358-1378`，证据等级：source）
- **渐进式工具披露（tool_search / tool_describe / tool_call bridge）**：当可延迟的 MCP/插件工具超过上下文预算比例（默认 threshold_pct=5，listing 预算为 min(listing_max_tokens, context%)）时，把完整 schema 从模型可见数组移除，只保留三个 bridge 工具。核心工具 _HERMES_CORE_TOOLS 与会话门控 GUI 工具默认不 defer。catalog 每次 assembly 从 live tool defs 无状态重建；bridge 调用在 handle_function_call 中解包，经 session 作用域 catalog 校验后重入真实工具；tool_search 描述可嵌入 full/names/mixed/groups/none 多级 listing。（证据：`reference_project/hermes-agent/tools/tool_search.py:1-7,43-58,344-379; reference_project/hermes-agent/model_tools.py:536-553,714-760; reference_project/hermes-agent/tools/registry.py:735-820`，证据等级：source）

**关联 Kiana 模块**：`kiana-session-core`、`kiana-compaction`、`kiana-agent-core`、`kiana-tools`

**Kiana 当前状态**：实际检索 crates/kiana-session-core、kiana-compaction、kiana-agent-core、kiana-tools、kiana-builtin-extensions：Kiana 已有 sidecar flock 会话写租约（进程内共享、跨进程独占，第二写者立即 Busy；无 TTL、无续约、无等待队列、无 liveness watchdog）；已有 prune → 结构化摘要 → 确定性 fallback 的压缩流水线与 no-op/冷却门控；已有 turn 循环与 turn/token/cost/wall-clock 预算（50%/80% 警告、100% final turn）；已有内建 tool_search 扩展（BM25 排序、deferred exposure、被搜索后激活）。未找到：可过期回收/可等待的跨进程 turn lease、lease-loss 触发的 hard interrupt、压缩触发前的多 pass 主动 prune、OpenAI Responses 原生 compaction。（证据：`crates/kiana-session-core/src/session_writer_lease.rs:1-10; crates/kiana-session-core/src/session_manager.rs:4316-4318,4498-4521; crates/kiana-compaction/src/pipeline.rs:393-430; crates/kiana-compaction/src/pruning.rs:26-48,43-45; crates/kiana-compaction/src/gate.rs:1-12; crates/kiana-agent-core/src/budget.rs:1-12; crates/kiana-agent-core/src/agent_loop.rs:623-671; crates/kiana-builtin-extensions/src/tool_search/tool.rs:3-27; crates/kiana-tools/src/index.rs:159-174；负向检索（当前工作树；环境未装 rg，以下为等价 grep 且命中数可复现）：`grep -rnEi 'context_management|compact_threshold|native_compaction' crates/kiana-ai/src` 0 行（退出码 1）；同模式扫 crates/ 仅命中 crates/kiana-extensions/tests/fixtures/corpus/extensions/trigger-compact.ts:3,35,37 的 COMPACT_THRESHOLD_TOKENS 测试夹具，无 native_compaction / context_management 命中。`grep -rnEi 'ttl|refresh|watchdog' crates/kiana-session-core/src` 共 17 行且均非租约续约语义：cache_stats.rs:50,59,64,65（prompt-cache TTL）、session_manager.rs:4221,4536,4613,5318,5424,5500（refresh_file_identity；5424 的注释同时出现 lease/refresh，但指文件身份刷新）、virtual_models.rs:76,878,879,882,884,890,892（RefreshModelsContext）；该模式在 session_writer_lease.rs 内 0 命中，租约实现见 session_writer_lease.rs:1-10。`）

**与 Kiana 问题的契合**：Kiana 的真实问题集中在跨进程会话写一致性：session_writer_lease 用 sidecar flock 解决互斥与进程退出自动释放，但没有 hermes 的租约到期回收、持锁者存活识别、等待/中断、写入前 holder fence 与 liveness watchdog 语义，这部分可直接研究。压缩与工具披露方面 Kiana 已有等价实现且部分明确取材 hermes（gate.rs 引用其 reclaim/rearm），整体照搬会形成重复实现；只有主动 prune 的触发/收益门控、provider 原生 compaction 等差异点值得评估。

**值得研究**：
- 租约失效与 fence 语义：holder-qualified refresh/release、写事务内重验 holder、过期与死 PID 回收、回收后 stale flush 拒绝（hermes_state_messages.py:246-266；tests/hermes_state/test_session_turn_lease.py:438-540）。用于判断 Kiana sidecar flock 在保持 TS 对外 Busy 行为不变的前提下，是否需要补「持锁者存活检测 + 写前 fence」，以及崩溃窗口是否真的仍有缺口。
- 压缩前主动 prune 的触发条件与收益门控：proactive_prune_tokens / proactive_prune_min_reclaim_tokens / regrowth runway，以及去重、超大 tool result 摘要、tool_call 参数截断、旧图像退休四个无 LLM pass（context_compressor_prune.py:37-58）。对照 Kiana pruning.rs 的 40k protect / 20k minimum savings，判断哪些 pass 能在不破坏 prompt cache 的前提下真正降低 token。
- Turn liveness watchdog：lease 续约不算进度，watchdog 按 activity clock 判定 stall 并 hard interrupt（turn_facade_lease.py:104-140,201-259；agent/turn_liveness.py）。研究在 Kiana 单线程 LocalSet + CancellationToken 下如何以 tokio 定时器复刻同等语义，而不引入 hermes 的线程模型。

**不适合迁移**：
- 线程与定时器模型：hermes 用 threading.Event、periodic_scheduler 线程和 SQLite 写锁耐心实现租约刷新/watchdog，与 Kiana LocalSet（!Send）约束冲突；只能移植语义（TTL、holder fence、stall→cancel），不能移植实现。
- 存储与对外行为：state.db 的 session_turn_leases 行、1800s 等待队列、gateway 0.85 hygiene 都是 hermes 自有产品行为；Kiana 会话落盘格式与交互须对齐 TS 参照，不能引入 SQLite 租约表或改变「第二个写者立即失败」的既有契约。
- 工具生态规模差异：hermes 的 tool_search bridge 面向 40+ 工具、MCP connector 与插件 catalog，并带 tool_describe/tool_call；Kiana 已有 BM25 tool_search + deferred exposure，三工具 bridge 与多级 listing 降级在 8 个内建工具规模下没有对应收益，不应复制。

**版本 / 证据 / 许可证风险**：
- 语言构成：仓库主体是 Python（pyproject.toml:15 requires-python >=3.11,<3.15，10777 个 .py；核心在 agent/、tools/、gateway/、hermes_cli/ 等），TypeScript 主要在 ui-tui（642 个 .ts/.tsx）、apps/desktop（4474）、web（241）、website（13）等 UI 目录。按 TS 参照定位会误判，应以实际源码为准。
- 仓库规模巨大（git ls-files 计数：agent/ 422 个文件、tools/ 382 个文件、tests/agent 1115 个文件；工作树含 .git 共约 1.7GB），本次只做定向抽样，未通读 memory/skills/cron/gateway 等链路；结论不构成全库证明。
- 测试证据只到「测试代码存在并断言了某行为」：tests/hermes_state/test_session_turn_lease.py:18 证明两个 SessionDB 实例串行化，:256 证明 refresh/release 为 holder-fenced，:438 证明死 PID 的未过期租约可回收，:472 证明回收后 stale flush 被 fence；tests/agent/test_cross_process_turn_lease.py:73 起覆盖准入/等待/中断。受只读约束未运行 pytest，不能断言当前 commit 测试全绿（level=test 仅为测试声明）。
- README/AGENTS.md 宣称的自学习技能闭环、跨平台记忆、多 provider 等未逐一在源码验证；本条目只对上述 4 个机制的源码链路负责，其余属 docs/inference。
- Kiana 已从 hermes 借鉴过：crates/kiana-compaction/src/gate.rs:1-12 引用其 context_compressor_prune.py 的 reclaim/rearm，crates/kiana-memory/src/lib.rs:38-46 引用其 memory tool 设计；继续研究存在重复引入或与既有实现冲突的风险。
- 许可证为 MIT 且 LICENSE:1 首行一致，无 copyleft 风险；但仓库含 native/、插件与第三方素材，若未来复制具体代码仍需逐文件确认许可与归属，本任务未复制任何代码。

#### kilocode

- **路径**：`reference_project/kilocode`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/Kilo-Org/kilocode.git
- **Commit**：`d42db1df02060e13710316ac38b3668fbd0be273`（快照 2026-11-05）
- **许可证**：MIT
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：**high**

**是什么**：多端编码 Agent（VS Code/JetBrains/CLI）；CLI 核是 opencode 分支，v2 用 Effect+SQLite 重写会话运行时

**入口与调用链**：
- `reference_project/kilocode/packages/opencode/src/server/routes/instance/httpapi/server.ts` · `SessionV2.node + SessionExecutionLocal.node`：产品 HTTP 服务把 packages/core 的 v2 Session 服务绑定到 listener 的 LocationServiceMap 与进程内 SessionExecutionLocal，是 v2 链路的实际装配点（server.ts:337-339、380-382）。
- `reference_project/kilocode/packages/core/src/session.ts` · `SessionV2.Service.prompt`：公共 prompt API：校验 session、规范化 Prompt、durable admit（同 ID 幂等、同 ID 不同内容拒绝），并按 resume 触发 execution.wake（session.ts:368-394）。
- `reference_project/kilocode/packages/core/src/session/runner/llm.ts` · `SessionRunner.Service.run`：Session Drain 主体：提升 inbox、准备 Context Epoch、构造并流式执行一次 provider turn、eager 结算本地工具，再决定是否继续（llm.ts:391-419）。

**核心机制**：
- **Durable prompt inbox：Admitted → Promoted 两阶段输入**：用户输入先由 SessionInput.admit 发布 PromptAdmitted durable event，projector 再写入 session_input 表，携带 delivery=steer|queue；admit 按 message ID 幂等，同 ID 不同 prompt/delivery 复用报 LifecycleConflict→PromptConflictError。promotion 只发生在 provider turn 的安全边界：先用 latestSequence 捕获 cutoff，promoteSteers 批量提升 admitted_seq<=cutoff 的 steer，promoteNextQueued 一次提升一条 queue；提升发布 Prompted 事件，由 projector 写入 transcript user message 并标记 promoted_seq。runner 在每轮后继续消费 steer，仅在 drain 将空闲时提升一条 queue。（证据：`reference_project/kilocode/packages/core/src/session/input.ts:41; reference_project/kilocode/packages/core/src/session/input.ts:245; reference_project/kilocode/packages/core/src/session/input.ts:268`，证据等级：source）
- **Session Run Coordinator：per-session drain 串行化与 wake 合并**：SessionRunCoordinator.make 用内存 Map<Key,Entry> 保证同一 session 同时只有一个 drain：run 对已活跃 key 直接 join，wake 只置一个 pendingWake（重复唤醒合并），interrupt 取消 owner 并把清理期间到达的 wake/run 交给 successor，drain 失败后清理槽位。execution/local.ts 把 drain 路由到该 session location 的 SessionRunner.run；runner 外层循环在 steer pending 时继续同一 drain，queue 只在 drain 将空闲时逐条提升。（证据：`reference_project/kilocode/packages/core/src/session/run-coordinator.ts:24; reference_project/kilocode/packages/core/src/session/execution/local.ts:16; reference_project/kilocode/packages/core/src/session/runner/llm.ts:401`，证据等级：source）
- **Context Epoch + System Context Source registry**：每个 Context Source 有稳定 namespaced key、JSON 值和 baseline/update/removal 三种纯渲染；registry 并发 load 后按 key 稳定排序组合，重复 key 直接失败。每 session 持久化 baseline 文本、per-source snapshot 与 baseline_seq：首个 provider turn 用 initialize 生成 baseline（任一 source Unavailable 则阻塞该 turn）；之后 reconcile 只把变化/新增/移除合成一条 mid-conversation System message；Unavailable 保留旧 snapshot（stale-while-revalidate）且区分“加载成功但为空”；compaction 或不可兼容变化用 replace 重建 baseline 并开启新 epoch。baseline_seq 用于 projection 过滤旧 system message。（证据：`reference_project/kilocode/packages/core/src/system-context/index.ts:198; reference_project/kilocode/packages/core/src/system-context/index.ts:218; reference_project/kilocode/packages/core/src/system-context/index.ts:283; reference_project/kilocode/packages/core/src/session/context-epoch.ts:35`，证据等级：source）
- **Durable event sourcing + 事务内原子本地投影**：durable event 在 commitDurableEvent 的单个 SQLite 事务里执行：先跑该事件类型注册的 projector（写 SessionMessage/SessionInput/SessionContextEpoch 等本地表），再跑调用方 commit(seq)，最后更新 per-aggregate EventSequenceTable 并插入 EventTable。重放按 (aggregateID, seq) 幂等：同 id、同 versioned type、同编码数据则跳过；数据不一致直接 Replay diverged 失败；ownerID 防止 replay 被其他 writer 接管。事件日志是 durable 真源，读路径由投影重建。（证据：`reference_project/kilocode/packages/core/src/event.ts:214; reference_project/kilocode/packages/core/src/event.ts:297`，证据等级：source）

**关联 Kiana 模块**：`kiana-session`、`kiana-session-core`、`kiana-agent-core`、`kiana-durable`

**Kiana 当前状态**：Kiana 的会话真源是 SessionManager 的 JSONL append-only 树，已有 per-session execution claim 与崩溃恢复分类；但 AgentSession.prompt 在流式期间把 steer/follow-up 放进内存队列，没有 Kilo 式“先 durable admit、再在安全边界 promote”的预转录 inbox；kiana-durable 的 InboxState（INBOX_DOC 文档）仅作为库存在，未接入会话 prompt 路径。system prompt 已有 section 级 diff，但没有 per-source registry、durable snapshot 或 Context Epoch；在 crates/kiana-*/ 检索 SystemContext/ContextEpoch 未找到对应实现。（证据：`crates/kiana-session-core/src/session_manager.rs:5; crates/kiana-session/src/execution.rs:86; crates/kiana-session/src/agent_session/core_init.rs:78; crates/kiana-session/src/agent_session/run.rs:169; crates/kiana-session/src/agent_session/commands.rs:254; crates/kiana-agent-core/src/agent.rs:594; crates/kiana-durable/src/harness/inbox.rs:211; crates/kiana-resources/src/system_prompt.rs:501`）

**与 Kiana 问题的契合**：直接命中两个真实缺口：排队用户输入只在内存队列、进程崩溃即丢；system prompt 变更只有 section diff，没有按 source 持久化的 baseline/snapshot，无法区分“source 暂不可用”与“内容为空”。事件溯源不是缺口（Kiana 已有 kiana-durable 的文档事务与 JSONL 会话真源），属于可比较但不应照搬的方案；工具输出预算在 kiana-core/output_budget.rs 已有更完整实现，参考价值低。

**值得研究**：
- 两阶段输入（admit/promote）与 steer cutoff 的幂等和崩溃语义：研究如何把 kiana-durable 的 InboxState/INBOX_DOC（crates/kiana-durable/src/harness/inbox.rs:211、:224）接入 AgentSession，使排队 prompt 跨重启保留且 promotion 恰好一次，而不是新增第二套队列。
- Context Source registry + durable snapshot 的增量上下文更新：对照 Kiana 的 section diff（crates/kiana-resources/src/system_prompt.rs:501），研究 baseline/update/removal 与 Unavailable 语义如何保护 prompt cache、避免每轮重发整段 system prompt。
- per-session coordinator 的 join/coalesce/interrupt 边界时序：对照 Kiana 的 active_run 单槽位（crates/kiana-agent-core/src/agent.rs:728）与 ExecutionClaim（crates/kiana-session/src/execution.rs:86），只研究时序语义，不需要照搬 Effect 实现。

**不适合迁移**：
- Effect-TS 的 Layer/Service/Context 运行时与 SQLite/drizzle 事件表迁移：Kiana 是 Rust 单线程 LocalSet，且 kiana-durable 已提供文档事务/JSONL 存储（crates/kiana-durable/src/lib.rs:15-40），照搬会形成第二套 durable 真源。
- opencode v1/v2 双轨与 kilocode_change 上游合并标记：Kiana 的目标是行为级对齐单一 TypeScript 参照实现，引入 v1/v2 并存的数据模型会破坏既有兼容契约。
- 500+ 模型目录、gateway/account/遥测等多端产品层与 Kiana 无关，不构成架构参考。

**版本 / 证据 / 许可证风险**：
- v2 尚未产品化：README:1-3 声明 main 不再接收新特性、新特性走 v2 分支；packages/core/src/session/runner/llm.ts:44-90 仍有多项未完成 TODO（durable busy 状态、provider retry 上限、compaction 后续继续等），机制的完整生命周期仍在演进。
- 发布路径与研究对象不一致：实际 CLI prompt 走 packages/opencode 的 v1 SessionPrompt（handlers/session.ts:63、334），本条目研究的是 packages/core 的 v2 SessionV2；两者数据模型与事件表不同。
- 证据适用范围风险：v2 测试覆盖较强（session-prompt.test.ts:363、387；session-run-coordinator.test.ts:141；system-context/index.test.ts:121；event.test.ts:185），但这些测试不能证明已发布 v1 路径行为，也不能证明 v2 已 GA。
- 与现有模块重复的风险：ToolOutputStore 与 kiana-core/src/output_budget.rs 功能重叠；event sourcing 与 kiana-durable 的文档事务/存储重叠，直接引入会产生重复 Runtime/重复存储。
- 许可证与来源：LICENSE:1 为 MIT License（Copyright (c) 2026 Kilo Code / 2025 opencode），与 manifest 的 MIT 判断一致、无 special 条款；复用代码必须保留版权声明，本任务未复制代码。
- 快照为 2026-11-05（5 天前），版本新鲜，但仓库处于 v2 重构期，快照本身可能是进行中状态；未在 .git 内验证克隆深度与 tag 对应关系（按只读约束跳过 .git）。

#### oh-my-pi

- **路径**：`reference_project/oh-my-pi`
- **类型**：开源仓库（Rust）
- **仓库**：https://github.com/can1357/oh-my-pi.git
- **Commit**：`75e7801e247d4e3263439d4cc08ccad60dc64bdd`（快照 2026-11-06）
- **许可证**：MIT
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：**high**

**是什么**：pi-mono 分叉的编码 Agent：Rust 核心 + TS/Bun CLI，含 LSP/DAP、子代理、哈希锚点编辑。

**入口与调用链**：
- `reference_project/oh-my-pi/packages/coding-agent/src/cli.ts` · `runCli`：CLI 启动入口（cli.ts:468）：解析 argv 并进入 interactive/print/rpc 等模式，最终调用 SDK。
- `reference_project/oh-my-pi/packages/coding-agent/src/sdk.ts` · `createAgentSession`：SDK 组装入口（sdk.ts:1944）：创建 SessionManager/AgentSession/Agent，注入 tools、model 与 appendOnlyContext。
- `reference_project/oh-my-pi/packages/agent/src/agent-loop.ts` · `agentLoop`：核心循环（agent-loop.ts:636）：流式模型调用、工具执行、steering/follow-up 与 pause gate 边界。

**核心机制**：
- **Append-only context（StablePrefix + AppendOnlyLog）**：把 systemPrompt 与归一化后的 tool wire schema 冻结为快照，后续轮次复用同一字节序列；消息日志只追加，按逐条 digest 与同步游标对账，尾部或深层改写时回退到最后一个稳定前缀再重新追加，使 provider 前缀缓存（DeepSeek/Anthropic/SGLang 等）持续命中。经 provider.appendOnlyContext=auto/on/off 在 sdk 组装时注入 Agent（sdk.ts:4954，settings.ts:1530）；auto 只对已知 prefix-cache provider/本地端点开启（config/append-only-context-mode.ts:47-50）。测试覆盖 StablePrefix 缓存、tool 变更失效与消息同步（packages/agent/test/append-only-context.test.ts:44、:275）。这是请求字节优化，不改变语义。（证据：`reference_project/oh-my-pi/packages/agent/src/append-only-context.ts:303`，证据等级：source）
- **进程级 pause gate（模型调用/工具调用安全点）**：AgentPauseGate 是进程单例；agent loop 在每次模型调用前与每个工具调用开始前轮询，pause 不中止在途流或已开始的工具，只让所有 loop 在下一个安全点 park，resume 后继续。单个 run 的 AbortSignal 只解除自己的等待、不放开全局 gate。TUI /pause 直接驱动该单例（packages/tui/src/overlays/pause-screen.ts:419），循环侧调用见 agent-loop.ts:113、:1362、:1486；测试见 packages/agent/test/pause-gate.test.ts:76。（证据：`reference_project/oh-my-pi/packages/agent/src/pause.ts:25`，证据等级：source）
- **会话 JSONL 原子重写与 append fence**：会话是 header + 条目的 JSONL 树（id/parentId + mutable leaf）。append 用 O_APPEND 同步交给内核、不 fsync（软件崩溃安全而非掉电安全，session-manager.ts:922-926）；全量 rewrite 先写同目录临时文件再 rename 发布（session-storage.ts:47）。rewrite 期间到达的 append 置 #atomicRewriteDirty 并同步全量重写，在途 atomic 通过 #atomicRewriteFenceEpoch/commitGuard 放弃覆盖；moveTo 期间按“源存在写源、rename 后写目标”避免复活已迁走的文件。测试覆盖 rewrite/append 交叉、跨进程 freshness、fence 跨 writer.close()（packages/coding-agent/test/session-manager-atomic-rewrite-race.test.ts:156、:333）。（证据：`reference_project/oh-my-pi/packages/coding-agent/src/session/session-manager.ts:1027`，证据等级：source）
- **Hashline：内容哈希锚点的行级编辑**：编辑输入是 [path#TAG] 段 + 行锚点/块操作；TAG 是对去掉行尾空格/Tab/CR 的全文做 xxh32 得到的 4 位十六进制内容哈希（store.rs:75），由 read/search/write 的输出 mint。apply 前重新计算 file_hash；TAG 不匹配时以当前 TAG、锚点附近行以及同 session 中该 TAG 的来源路径生成拒绝诊断（patcher.rs:98-132），阻止模型用过期锚点误改。Rust 引擎支持 streaming preview 与 stage/commit（crates/pi-edit/src/lib.rs:1-17），默认编辑模式即 hashline（packages/coding-agent/src/edit/settings.ts:46），测试见 crates/pi-edit/tests/hashline_*.rs。（证据：`reference_project/oh-my-pi/crates/pi-edit/src/modes/hashline/mod.rs:1`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-compaction`、`kiana-session-core`、`kiana-tools`

**Kiana 当前状态**：Kiana 已有 steering/follow-up 队列与 JSONL 会话树；2026-11-10 的 ADR-002 已落地原子 rewrite（temp+fsync+rename）与跨进程 writer lease，session 侧与参考部分重叠。现有实现中未找到 StablePrefix/AppendOnlyLog、进程级 pause gate、speculative tool execution 或 hashline：模型消息每轮由 convert_to_llm 重建，edit 仍是 exact-text + 读前指纹复检。检索路径：crates/kiana-agent-core/src、crates/kiana-session/src、crates/kiana-ai/src、crates/kiana-compaction/src、crates/kiana-tools/src。（证据：`crates/kiana-agent-core/src/agent.rs:594；crates/kiana-agent-core/src/agent.rs:1222；crates/kiana-agent-core/src/agent_loop.rs:1425；crates/kiana-session-core/src/session_manager.rs:5；crates/kiana-session-core/src/session_manager.rs:5306；crates/kiana-session-core/src/session_manager.rs:5415；crates/kiana-session-core/src/session_manager.rs:5495；crates/kiana-session-core/src/session_writer_lease.rs:3；crates/kiana-tools/src/edit.rs:105；crates/kiana-tools/src/edit.rs:517；crates/kiana-session-core/tests/session_atomic_write.rs:39；crates/kiana-session-core/tests/session_writer_lease.rs:53`）

**与 Kiana 问题的契合**：直接命中两个真实缺口：上下文每轮重建、无 provider 前缀稳定性；agent 循环无 pause/speculation 边界。Session 原子写已被 ADR-002 吸收，剩余 rewrite/append fence 与 continuation 语义属增量。Edit 的 exact-text 契约与 hashline 协议冲突，只能借鉴其过期锚点诊断，不能替换默认工具行为。

**值得研究**：
- StablePrefix + AppendOnlyLog 的最小可行子集：在 Kiana 每轮 convert_to_llm 重建请求的前提下，如何缓存 system prompt/tool wire schema、对消息做 digest 对账并只在分歧点截断；需要明确 model/tool/MCP 重连/compaction 的失效边界。
- 前缀缓存收益如何验收：参考测试只证明对象/字节稳定（packages/agent/test/append-only-context.test.ts:44），Kiana 需要用真实 provider 的 cacheRead/usage 与字节级断言共同验证，避免把对象相等当成命中率证据。
- Session rewrite 与 append 的交叉窗口：Kiana lease 串行化后仍存在 rewrite 进行中、第二 manager 外部观察的窗口；研究 #atomicRewriteFenceEpoch/#atomicRewriteDirty 的最小 fence 是否值得引入，以及 continuationOf 的续写语义能否避免把完整会话写成只剩最后一条。

**不适合迁移**：
- Hashline 编辑协议：Kiana 的 edit 工具描述、参数与错误文案必须与 TS 参照逐字一致（crates/kiana-tools/src/edit.rs:105），把默认编辑模式改为 [path#TAG] 行锚点会破坏行为保真；最多内部借鉴内容哈希复检与 mismatch 诊断。
- 进程级 agentPauseGate 单例（pause.ts:107）依赖 Promise + AbortSignal 的全局 park；Kiana 是 LocalSet 单线程 + CancellationToken，且当前没有 /pause 产品入口，直接移植会引入第二套取消语义。
- IndexedSessionStorage、collab 复制、moveTo 多设备迁移等（session-manager.ts:1009-1040）服务多进程/协作场景；Kiana 单进程单一 Mutex<SessionManager>，复刻会增加无意义状态机。

**版本 / 证据 / 许可证风险**：
- 与 Kiana 的 TS 参照同为 pi-mono 血统但已分叉（README.md:26 'Fork of Pi'，catalog 版本 18.17.0），行为可能偏离 Kiana 对齐的上游语义；只能借鉴机制，不能按行为移植。
- Rust 侧 rust-version=1.101（Cargo.toml:29）、nightly-2026-10-06（rust-toolchain.toml:2），Kiana pin 1.97；复制 Rust 代码/依赖会破坏 Kiana 工具链与依赖 pin 约束。
- session-manager.ts:922-926 明确条目 'never fsync'd'、只保证软件崩溃安全；Kiana ADR-002 选择每次 append sync_all，照搬参考会降低 Kiana 的持久性。
- append-only context 是 provider 前缀缓存优化，auto 只覆盖部分 provider/本地端点（config/append-only-context-mode.ts:47-50），仓库内未找到命中率或成本收益数据；收益属于 inference，需 Kiana 侧实测。
- 参考仓库极大（packages/coding-agent/src 有 1543 个 .ts 文件），README 的 '60+ providers' 等卖点未逐一核实；本条目只对 4 条机制做了源码级验证，其余能力存在证据不足。
- Kiana 已在 docs/history/porting/integration-audit.md:202 采用 oh-my-pi 的 TUI frame/run collector，并在 docs/implementation/kiana-v1/ARCHITECTURE-ADR.md:33 采用 session-storage 的原子写子集；继续引入需防止重复 Runtime/重复状态机。
- 许可证为 MIT（LICENSE:1 与 manifest 一致），但版权行为 pi-mono 作者、Can Bölük、Stencil Labs 三方；若未来复制代码必须保留版权声明，本条目未复制任何代码。

#### open-swe

- **路径**：`reference_project/open-swe`
- **类型**：开源仓库（Python（核心）/TypeScript（前端与客户端））
- **仓库**：https://github.com/langchain-ai/open-swe.git
- **Commit**：`82364a02943300ade58376cbd19123425bcf4f4a`（快照 2026-11-08）
- **许可证**：MIT
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：medium

**是什么**：基于 LangGraph/Deep Agents 的异步软件工厂：远端 runtime 跑模型循环，后端以签名 run token 提供无状态回调 API。

**入口与调用链**：
- `reference_project/open-swe/openswe/dispatch.py` · `create_durable_run`：所有 dashboard/Slack/GitHub/Linear 触发的唯一 run 创建入口：durability=async、multitask_strategy=interrupt、完成 webhook、stream_resumable=False，随后由 threads/router 路由到 Managed Deep Agents。
- `reference_project/open-swe/openswe/agent_api/client.py` · `start_remote_run`：run 启动前解析 catalog 与 settings，并签 HS256 run token；返回 StartedRun.context()（含 __run_token、__catalog）交给远端 runtime。
- `reference_project/open-swe/openswe/agent_api/server.py` · `api_endpoint`：远端每次回调 POST /agent-api/{endpoint} 的入口：RunTokenMiddleware 逐请求验 token，_answer 按 assistant_id 选 RunKind，TokenRun 只从 token + body 构造本次调用的状态。

**核心机制**：
- **统一 durable dispatch 合约 + 签名 run token 回调协议**：所有触发都走 create_durable_run：默认 durability=async（每步 checkpoint 异步落盘，崩溃最多回退一步）、multitask_strategy=interrupt（新 follow-up 中断活动 run，凭 checkpoint 恢复完整历史）、按配置（COMPLETION_WEBHOOK_URL 非空时）注册完成 webhook、stream_resumable=False。run 启动前由 start_remote_run 解析 catalog 并签 HS256 token（默认 TTL 48h）；远端每次调用 POST /agent-api/{endpoint}，RunTokenMiddleware 每请求验签，thread/run 配置只从 token claims 读，从不信任 body。TokenRun.answer 按 endpoint 分派到 CALLS 注册的具名 handler；TokenRun 本次调用的状态只由 token 与请求构造，不沿用同一进程内的上一调用状态。（证据：`reference_project/open-swe/openswe/dispatch.py:1-23; reference_project/open-swe/openswe/dispatch.py:426; reference_project/open-swe/openswe/dispatch.py:460-470; reference_project/open-swe/openswe/agent_api/client.py:120; reference_project/open-swe/openswe/agent_api/client.py:158; reference_project/open-swe/openswe/agent_api/tokens.py:28; reference_project/open-swe/openswe/agent_api/tokens.py:31; reference_project/open-swe/openswe/agent_api/tokens.py:229; reference_project/open-swe/openswe/agent_api/server.py:1-7; reference_project/open-swe/openswe/agent_api/server.py:73; reference_project/open-swe/openswe/agent_api/server.py:182; reference_project/open-swe/openswe/agent_api/run_calls.py:330-353`，证据等级：source）
- **PostgreSQL 租约任务队列：claim token、心跳续租、key 幂等替换**：claim_due 用 FOR UPDATE SKIP LOCKED + 30 分钟 locked_until 原子领取已到期任务；worker 每 10 秒 hold() 续租，续租失败按任务是否仍存在返回 REPLACED/CANCELLED，被取消则撤销 handler；retry_later 指数退避 30s→1h、最多 5 次。schedule(key=...) 以 ON CONFLICT (key) 替换旧任务，replace=False 可保留原任务；运行中的旧任务 finish/hold 带 claim_token 条件，不会覆盖后来替换它的新任务。测试证明 4 个 worker 并发只执行一次、运行中被替换保留新任务、崩溃后被接管不重复启动。（证据：`reference_project/open-swe/openswe/jobs/queue.py:26-29; reference_project/open-swe/openswe/jobs/queue.py:81; reference_project/open-swe/openswe/jobs/queue.py:128; reference_project/open-swe/openswe/jobs/queue.py:153; reference_project/open-swe/openswe/jobs/queue.py:285; reference_project/open-swe/openswe/jobs/worker.py:19`，证据等级：source）
- **Thread inbox：读取不移除、模型调用确认后才 ack 的 at-least-once 输入**：ThreadInbox.read（inbox.py:196）在每次模型调用前读取 queued follow-ups、event matches 与 task messages，但不删除任何条目；run 在模型调用确认后才调用 receive(queued, events)（inbox.py:246）删除/标记已收。若 run 先结束，未 ack 的输入仍欠着，由下一次 run 携带；测试 test_inbox_receives_only_the_follow_ups_it_read 证明只 ack 本次快照读到的条目，读期间新入队的仍保留。（证据：`reference_project/open-swe/openswe/threads/inbox.py:186; reference_project/open-swe/openswe/threads/inbox.py:196; reference_project/open-swe/openswe/threads/inbox.py:246; reference_project/open-swe/tests/threads/test_inbox.py:120`，证据等级：source）
- **Thread 绑定持久 sandbox：不可达 fail-closed，交接用 git bundle**：每个 thread 绑定一个持久 sandbox，由 MDA 创建/替换，backend 只按 id 连接。SandboxUnreachableError 的 docstring 明确：不可达绝不用新建替代品解决，因为 sandbox 持有 agent 工作树的唯一副本；只有只读 reviewer/review scout 可显式 opt-in 放弃旧 sandbox 并交接给 MDA。交接（handoff.py:119 complete_handoff）用 git bundle 传递 branch、未推送 commit 与未提交改动，目标端保持相同分支和未提交状态；测试覆盖不可达时抛出类型化错误、仅 opt-in 时写 handed-over 元数据。（证据：`reference_project/open-swe/openswe/sandboxes/state.py:34; reference_project/open-swe/openswe/sandboxes/state.py:57; reference_project/open-swe/openswe/sandboxes/handoff.py:119; reference_project/open-swe/tests/sandbox/test_sandbox_recreation.py:52`，证据等级：source）

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-coding-agent`、`kiana-session-core`、`kiana-durable`、`kiana-env-client`

**Kiana 当前状态**：Kiana 有进程内 steering/follow-up 队列（agent-core）与 cron 的 claim_token/进程指纹/lease；kiana-durable 已提供会话作用域的持久 inbox（kiana.inbox：InboxState/Boundary，prepare_boundary/apply_boundary），把忙碌会话的输入排队并在边界放置后移除，但尚未接到当前 AgentSession 的 mid-run 实时路径，也没有 open-swe 的“read 不移除、模型调用确认后才 ack”的 at-least-once 语义。现有实现中未找到每 thread 持久 sandbox 绑定与 key 幂等替换的任务队列。会话恢复集中在 transcript 分类（recovery.rs）与会话文件 writer lease，不管理远端工作区。（证据：`crates/kiana-agent-core/src/agent.rs:594; crates/kiana-agent-core/src/agent.rs:726-727; crates/kiana-agent-core/src/agent_loop.rs:636; crates/kiana-coding-agent/src/cron/store.rs:114; crates/kiana-coding-agent/src/cron/scheduler.rs:151; crates/kiana-durable/src/harness/inbox.rs:211; crates/kiana-durable/src/harness/inbox.rs:278; crates/kiana-durable/src/harness/inbox.rs:328; crates/kiana-durable/src/harness/inbox.rs:480; crates/kiana-durable/tests/harness_inbox.rs:744; crates/kiana-session-core/src/recovery.rs:1; crates/kiana-session-core/src/session_writer_lease.rs:66; crates/kiana-env-client/src/connection.rs:384; crates/kiana-sandbox/src/lib.rs:29`）

**与 Kiana 问题的契合**：部分契合：inbox 的 read/ack 对应 Kiana 在 AgentSession mid-run 路径上缺少 at-least-once ack 的缺口（kiana-durable 的 kiana.inbox 已持久排队但未接入该路径），sandbox fail-closed 对应“工作区不可静默重建”，durable dispatch 的 async checkpoint/interrupt 可对照 kiana-durable 与 session recovery。其远程 runtime + PostgreSQL 形态与 Kiana 单线程 LocalSet、本地会话文件模型不兼容，不能整体照搬。

**值得研究**：
- 研究把 mid-run follow-up 从 kiana-agent-core 的内存 PendingMessageQueue 做成持久 owed-ledger 的可行性：read 不删除、模型调用确认后才 ack，崩溃后由下一次 run 重放；持久性以进程重启后可重放为准，是否支持多进程并发需按 kiana-durable 的存储后端单独验证。先评估复用 kiana-durable::harness::inbox（kiana.inbox：InboxState 见 crates/kiana-durable/src/harness/inbox.rs:211、Boundary:278、prepare_boundary:328、apply_boundary:480；测试见 crates/kiana-durable/tests/harness_inbox.rs），它已把忙碌会话的输入持久排队并在边界放置后移除，且 kiana-session/src/execution.rs:29-30 要求 wire 阶段接入而不是另造队列；只有证明其放置即移除的语义不满足 AgentSession 的 mid-run/ack 需求时才新增账本，并需同时验证与 TS 参照行为一致、重复注入窗口。
- 研究工作区/远端环境句柄不可达时的 fail-closed 契约：Kiana 的 kiana-env-client 在 daemon 重启后仅对 session-bound 请求报 lost，但缺少‘该环境持有唯一工作树副本’这一层；评估是否需要类型化失败与显式交接，而不是静默连接新环境。
- 对照 open-swe 的 key 幂等替换与 cancel-while-running，评估 Kiana cron 的 claim_token/pending_slot 是否缺少‘同一 key 的新任务替换正在运行的旧任务，且旧任务结算不覆盖新任务’语义。

**不适合迁移**：
- Managed Deep Agents/LangGraph 托管的模型循环与 checkpoint：Kiana 已有自己的单线程 LocalSet agent loop 与 kiana-durable，引入等于制造第二个 runtime 与第二套持久化。
- PostgreSQL 作为 job/inbox/thread 状态存储：Kiana 是本地 CLI，落盘格式必须与 TS 参照实现一致，不能新增数据库依赖。
- 签名 run token + 多副本无状态回调后端：Kiana 单进程运行、没有远端工具回调面，这套鉴权与协议没有对应需求。

**版本 / 证据 / 许可证风险**：
- manifest 的 language 写 TypeScript/JavaScript，但核心后端是 Python 3.14（pyproject.toml:6 requires-python >=3.14，langgraph.json 指向 openswe.graphs.*）；TypeScript 只覆盖 ui/desktop/cli/bridge-client/plugins。按 TS 仓库研究会走偏。
- README 明示 under active development、不接受外部贡献、不保证稳定性；核心模型循环与 sandbox 创建由仓库外的 Managed Deep Agents 托管，vendor/managed-deepagents-sdk 只是 SDK，无法独立验证其内部 checkpoint/sandbox 行为。
- 文档与代码抽样核对一致（sandbox fail-closed、inbox ack、job claim），但 mda/README.md 对 MDA 行为的描述属 docs 级证据，未在本仓库实现中验证。
- 任务禁止执行参考仓库的构建/测试脚本，本条目未运行 tests；测试结论来自阅读测试源码，不是执行结果，也未验证 PostgreSQL/registry_db 依赖下的实际通过率。
- 仓库为完整克隆（非 shallow），commit 与 manifest 一致、148MB、1568 个 Python 文件；本次仅按链路抽样阅读，未做全库审计，未覆盖 review/merge queue/monitor 等模块。
- 许可证 MIT 与 manifest 一致（LICENSE 首行 The MIT License），无许可证障碍。
- 与 Kiana 的重复风险：若引入持久 inbox 或 sandbox 注册表，会与 kiana-durable::harness::inbox 的 kiana.inbox 持久队列、kiana-agent-core 的内存队列、kiana-session-core 的恢复与 writer lease 重叠。kiana-durable inbox 在边界放置时移除条目，缺少 open-swe 的 read 不移除/调用后 ack；必须先证明该差集不能在现有 inbox 上扩展，才允许新增第二套账本（kiana-session/src/execution.rs:29-30 也要求 wire 阶段接入而非另造队列）。

#### opencode

- **路径**：`reference_project/opencode`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/anomalyco/opencode.git
- **Commit**：`76ff9a6ab25fca4b8f0f5c43e4ef12bd0c10cc3e`（快照 2026-11-06）
- **许可证**：MIT
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：**high**

**是什么**：终端编码 Agent（opencode v2）：Effect + SQLite 事件溯源会话核心，含持久化输入队列、执行 claim 与崩溃恢复。

**入口与调用链**：
- `reference_project/opencode/packages/core/src/session/session.ts` · `Session.prompt`：用户输入入口：先按 message ID 做幂等 reconcile，准备内容后发布 session.inbox.enqueued，再按 resume 决定是否 wake 执行。
- `reference_project/opencode/packages/core/src/session/execution/restart.ts` · `SessionRestart.resumeSuspendedSessions`：启动恢复入口：扫描带 time_suspended claim 的顶层会话，durably 计数 resume_attempts，超预算 terminalize，否则投递重启提示并恢复执行。
- `reference_project/opencode/packages/core/src/session/runner/llm.ts` · `SessionRunner.drain`：单次 drain 入口：开始前结算上个进程遗留的 running/streaming compaction 与 tool call，再逐步加载历史、调用模型与工具。

**核心机制**：
- **持久化输入队列（prompt admission inbox）**：Session.prompt 先把 user/synthetic/compaction/move 输入作为 session.inbox.enqueued durable 事件写入，投影在事件事务内插入 session_inbox 行；delivery 时才在同一事务删除行并插入可见消息。相同 message ID 按 Session+type 首次接纳幂等（已投递则从 projected message 反查），跨 Session/类型复用抛 LifecycleConflict。steer 在安全步边界交付，queue 保留到 idle 边界。README 未声明架构，机制由 specs/v2/session.md 与源码共同支撑。（证据：`reference_project/opencode/packages/core/src/session/inbox.ts:191,:299,:352; reference_project/opencode/packages/core/src/session/session.ts:155; reference_project/opencode/packages/core/src/session/projector.ts:1008`，证据等级：source）
- **写前执行 claim 与有界重启恢复**：每个 process-local busy period 开始时，Execution.Started 事件与 store.claim 在同一 SQLite 事务提交（Bus commit hook）；成功/失败/用户中断释放 claim，shutdown 中断有意保留。启动 sweep 只读 claim 标记，durably 加 1 次 resume_attempts，超过 maxAttempts=10 发布 Failed 并释放，否则插入 synthetic 重启继续指令并 resume 顶层会话。（证据：`reference_project/opencode/packages/core/src/session/execution.ts:73,:113; reference_project/opencode/packages/core/src/session/store.ts:218; reference_project/opencode/packages/core/src/session/execution/restart.ts:222; reference_project/opencode/packages/core/src/session/sql.ts:73`，证据等级：source）
- **工具调用先持久化再执行 + 孤儿结算**：本地 tool call 收到后先发布 Tool.Called durable 事件，执行 fiber 才启动；每次 drain 开始先 settleStaleToolCalls，把上个进程遗留的 streaming/running 调用发布 Tool.Failed(aborted)，保留原 assistant 归属且不重放不明确的副作用。规范明确恢复是 at-least-once，不保证 exactly-once。（证据：`reference_project/opencode/packages/core/src/session/runner/publish-llm-event.ts:482; reference_project/opencode/packages/core/src/session/runner/step.ts:108; reference_project/opencode/packages/core/src/session/runner/llm.ts:80,:412; reference_project/opencode/specs/v2/session.md:74`，证据等级：source）
- **按聚合序列的 durable event log 与同事务投影**：Bus.publish 对 durable 事件在 SQLite immediate 事务中完成：projector 写投影表、可选 commit hook、更新 EventSequenceTable 的 per-aggregate seq、写 EventTable，提交后才发布 live PubSub；session.log(after/follow) 先订阅再回放并在水位发 synchronization marker。投影与事件原子一致，live delta 不进入 replay。（证据：`reference_project/opencode/packages/core/src/bus.ts:290,:316; reference_project/opencode/packages/core/src/session/projector.ts:1037; reference_project/opencode/specs/v2/session.md:106`，证据等级：source）

**关联 Kiana 模块**：`kiana-session-core`、`kiana-session`、`kiana-agent-core`、`kiana-durable`

**Kiana 当前状态**：AgentSession 产品路径尚无持久化输入接纳队列：流式期间的 steer/follow-up 只把文本存进 steering_messages/follow_up_messages 内存 Vec，并把消息塞进 Agent 内部队列（agent_session/session_queue.rs、agent_session/commands.rs:283-286、287-289），崩溃即丢；user/assistant/toolResult 都在 MessageEnd 落盘（agent_session/agent_events.rs:547、591-605），append_message 自行生成新 ID（session_manager.rs:5531-5534），因此没有调用方 ID 幂等与 enqueue 先于执行。assistant（含 tool_call）的 MessageEnd 在工具执行前 await 完成（agent_loop.rs:1501、948），故工具调用在副作用前已有 canonical 记录；崩溃时由 kiana-session-core/src/recovery.rs 的 InterruptedTurn 分类合成 failed tool result，且明确不重新执行工具（agent_session/core_init.rs:72-85）。未提交工作区还为 InterruptedPrompt 增加两阶段重放：先写 intent，重放最后一条已落盘 user，完成后写 kiana.recovery-replay 标记按 entry id 去重（agent_session/agent_events.rs:941-991、agent_session/recovery_api.rs:39-68），产品入口只在非 RPC 模式调用（app.rs:765-766）；它不覆盖流式期间的 steer/follow-up，也不是持久化接纳队列。Kiana 已有 writer lease + 同目录 temp/fsync/rename 原子重写与 append fsync（session_writer_lease.rs:1；session_manager.rs:5415、5446-5447、5478-5479、5492），并已实现 execution claim + 启动 sweep（execution.rs:294、864；continuity.rs:330-420），所以 opencode 的 claim 机制不是新缺口。kiana-durable 有 harness 级 durable inbox/scheduler（harness/inbox.rs:1-30、211），但 AgentSession 未接入（仅在 durable_store/work_store/background 使用 kiana_durable）。现有实现中未找到 event-sourced 会话日志/投影：检索 crates/kiana-session-core/src/session_manager.rs、crates/kiana-session/src/agent_session/、crates/kiana-session/src/execution.rs，会话持久化是 JSONL entries。（证据：`crates/kiana-session/src/agent_session/session_queue.rs（queued_user_messages）；crates/kiana-session/src/agent_session/commands.rs:283-286；crates/kiana-session/src/agent_session/commands.rs:287-289；crates/kiana-session/src/agent_session/agent_events.rs:547；crates/kiana-session/src/agent_session/agent_events.rs:591-605；crates/kiana-session/src/agent_session/core_init.rs:72-85；crates/kiana-session/src/agent_session/agent_events.rs:941-991；crates/kiana-session/src/agent_session/recovery_api.rs:39-68；crates/kiana-agent-core/src/agent_loop.rs:948；crates/kiana-agent-core/src/agent_loop.rs:1501；crates/kiana-session-core/src/recovery.rs:9-30；crates/kiana-session-core/src/session_manager.rs:5415；crates/kiana-session-core/src/session_manager.rs:5446-5447；crates/kiana-session-core/src/session_manager.rs:5478-5479；crates/kiana-session-core/src/session_manager.rs:5492；crates/kiana-session-core/src/session_manager.rs:5531-5534；crates/kiana-session/src/execution.rs:294；crates/kiana-session/src/execution.rs:864；crates/kiana-session/src/continuity.rs:330-420；crates/kiana-session-core/src/session_writer_lease.rs:1；crates/kiana-durable/src/harness/inbox.rs:1-30；crates/kiana-durable/src/harness/inbox.rs:211；crates/kiana-coding-agent/src/app.rs:765-766；Kiana 行号依据 2026-11-10 当前工作区（HEAD 9124710 加未提交改动）`）

**与 Kiana 问题的契合**：部分命中：Kiana 的真实缺口集中在**队列化输入的持久接纳**——流式期间的 steer/follow-up 崩溃即丢、没有调用方 ID 幂等，opencode 的 durable inbox + 首次接纳幂等对此有可追踪实现。工具侧不是空白：assistant（含 tool_call）在工具执行前已随 MessageEnd 落盘，崩溃由 InterruptedTurn 合成 failed tool result 结算且不重放工具（recovery.rs），与 opencode 的 Tool.Called + settleStaleToolCalls 目标相近，差异在显式 running 状态与 drain 时结算；应先验证现有方案是否覆盖，而不是新建机制。执行 claim/重启预算也已由 Kiana 自行实现；事件溯源 + SQLite 存储模型与 Kiana 的 JSONL/TS 保真目标冲突，不应整体迁移。

**值得研究**：
- 把 prompt admission 变成 durable：为 send/prompt 增加调用方 message ID 与首次接纳幂等语义，崩溃后未交付输入可恢复；先评估复用 kiana-durable::harness::inbox 还是扩展 session JSONL，避免第三套队列。
- 工具调用崩溃窗口验证：Kiana 已有 assistant MessageEnd 先于工具执行的写前落盘，以及 InterruptedTurn 的 synthetic failed tool result；用 opencode 的 Tool.Called/状态 + settleStaleToolCalls 测试矩阵（成功、失败、中断、各崩溃点、不重放副作用）验证现有方案是否已覆盖，只有发现未覆盖窗口才考虑新增显式 call 状态，避免重复机制。
- 用 opencode 的测试矩阵校验 Kiana 已有 execution claim：drain 期间 claim 存在、成功/失败释放、clean shutdown 保留、resume 预算耗尽只 terminalize 一次、并发恢复只跑一次。

**不适合迁移**：
- SQLite + Effect Schema + event-sourced projection 的会话存储：Kiana 的会话文件是 TS 兼容 JSONL，直接替换会破坏落盘格式、键序与单线程 LocalSet 组合。
- Effect Fiber/Cause/Layer 的执行协调器与 Location/Worktree 抽象：Kiana 用 LocalSet + CancellationToken，且没有对应 placement 模型，照搬会引入第二套运行时。
- SessionBlob 媒体外置与 per-aggregate replay 协议：与 Kiana 当前消息/文件模型无直接对应，收益不足以抵消兼容性风险。

**版本 / 证据 / 许可证风险**：
- opencode v2 快速演进：snapshot 为 2026-11-06（4 天前），specs 自称 Current semantic overview，路径与行号会漂移；opencode 侧引用以该 commit 为准。
- Kiana 已有 execution claim 与 kiana-durable inbox/scheduler；若不先界定归属，新机制会形成重复 Runtime/重复队列。
- 测试证据：reference_project/opencode/packages/core/test/session-execution.test.ts:75,:291,:318 覆盖 claim 释放与预算；reference_project/opencode/packages/core/test/session-prompt.test.ts:343,:1001,:1038,:1190,:1387 覆盖 admission 幂等与 queue 边界；event-log replay 主要由规范与代码支撑，未逐客户端核对。
- opencode 的恢复语义是 at-least-once，明确不保证 exactly-once provider 请求或工具副作用；不能把其测试当作 Kiana 崩溃安全的充分证明。
- Kiana 侧引用为 2026-11-10 当前工作区行号（HEAD 9124710 加未提交改动；agent_session/、execution.rs、session_manager.rs 均有修改，session_writer_lease.rs 为未跟踪文件）；提交后行号会漂移，复核时需按符号名重新定位。
- 只读快照未执行任何构建/测试脚本，测试结论来自测试源码，不代表本机通过；仓库为 891MB 完整克隆（非 shallow）。

#### qwen-code

- **路径**：`reference_project/qwen-code`
- **类型**：开源仓库（TypeScript/JavaScript）
- **仓库**：https://github.com/QwenLM/qwen-code.git
- **Commit**：`255d5cd2ae907dd099e7200efa09f2122cad0607`（快照 2026-11-06）
- **许可证**：Apache-2.0
- **分类**：编码 Agent 与自主代理参照实现；**相关性**：**high**

**是什么**：由 Gemini CLI 分叉演进的 TypeScript 多端编码 Agent，含 TUI、daemon、IDE 与 IM 集成。

**入口与调用链**：
- `reference_project/qwen-code/packages/core/src/core/agent-loop.ts` · `runAgentLoop`：统一的模型轮次/工具批次循环：流式事件 → 执行一个工具批 → 按请求顺序回填结果 → 下一轮，返回显式 stop reason；由 nonInteractiveCli 等宿主调用。
- `reference_project/qwen-code/packages/core/src/core/client.ts` · `microcompactHistoryBeforeSend`：每次发往 provider 前的 pre-send 钩子：调用 microcompactHistory，按空闲或累计大小触发旧 tool 结果清除，并在清除后 disarm file read cache。
- `reference_project/qwen-code/packages/core/src/services/session-writer-lease.ts` · `SessionWriterLease.acquire`：会话 transcript 的跨进程写所有权入口：安装 sidecar lock、分类 live/stale/sealed、必要时接管，并返回带 append/replace 校验的 lease；由 local-managed-session-writer 使用。

**核心机制**：
- **会话 writer lease：崩溃接管、身份证明与写入 fencing**：lock record 记录 owner_id/pid/process_start_identity/pid_namespace_id/hostname/process_kind；installLockRecord 用临时文件 write+fsync 后 link 原子安装。lockStateForRecord 仅在同 hostname、同 boot id、同 pid namespace，且 pid 不存活或 /proc start ticks 变化时判 stale，其余一律 live 或 fail closed；stale 接管经 reclaim guard+claim+rename。sealed 记录 transcript 的 byte_length/sha256 与 managed commit proof。每次 append 前 assertOwnedAndUnchanged 校验 lock 与 transcript 的 dev/ino/mtime/size，写后 sync 并复核长度/身份/权限元数据；replace 走 temp write+fsync+rename+目录 fsync。（证据：`reference_project/qwen-code/packages/core/src/services/session-writer-lease.ts:591; reference_project/qwen-code/packages/core/src/services/session-writer-lease.ts:1271; reference_project/qwen-code/packages/core/src/services/session-writer-lease.ts:1781; reference_project/qwen-code/packages/core/src/services/session-writer-lease.ts:2666; reference_project/qwen-code/packages/core/src/services/session-writer-lease.ts:2835`，证据等级：source）
- **writer lease 故障注入测试（崩溃接管与外部篡改）**：测试用真实子进程与 SIGKILL 验证第二个 writer 被拒后 stale lock 可被接管；liveness 无法判定时 fail closed；检测外部 transcript/lock 改动、等长原子替换、恢复 mtime 的原地覆盖、悬空 symlink，以及在无法提供 inode 的文件系统上拒绝新会话。（证据：`reference_project/qwen-code/packages/core/src/services/session-writer-lease.test.ts:1196; reference_project/qwen-code/packages/core/src/services/session-writer-lease.test.ts:1209; reference_project/qwen-code/packages/core/src/services/session-writer-lease.test.ts:1226; reference_project/qwen-code/packages/core/src/services/session-writer-lease.test.ts:1457; reference_project/qwen-code/packages/core/src/services/session-writer-lease.test.ts:1508; reference_project/qwen-code/packages/core/src/services/session-writer-lease.test.ts:1622`，证据等级：test）
- **microcompaction：累计字符阈值 + 低水位清除旧 tool 结果**：size trigger 在累计可清除 tool-result 字符数超过阈值（默认 500_000）时，从最旧结果开始清除，直到降到 floor(threshold/2) 低水位；源码注释说明低水位是为了避免每轮重新触发、破坏 provider prompt-cache 前缀。keepRecent（默认 5）保护最近的非空成功结果，受保护的 memory/read 结果不参与清除；清除以固定占位符原地改写工具输出，不删除消息。client 在每次发请求前用 pendingContent 调起。（证据：`reference_project/qwen-code/packages/core/src/services/microcompaction/microcompact.ts:636; reference_project/qwen-code/packages/core/src/services/microcompaction/microcompact.ts:652; reference_project/qwen-code/packages/core/src/services/microcompaction/microcompact.ts:689; reference_project/qwen-code/packages/core/src/services/microcompaction/microcompact.ts:793; reference_project/qwen-code/packages/core/src/config/clearContextDefaults.ts:7; reference_project/qwen-code/packages/core/src/core/client.ts:3580; reference_project/qwen-code/packages/core/src/config/config.ts:3709`，证据等级：source）
- **agent loop：stop reason 归约与 provider tool-call 重放抑制**：runAgentLoop 每轮流式收取 tool calls，整批交给 executor，按请求顺序 finalize/record 后作为下一轮输入；UserCancelled/LoopDetected/MaxSessionTurns/SessionTokenLimitExceeded 映射为显式 stop reason。Retry/ModelFallback 事件会丢弃本轮已累积的 calls。runToolBatch 以 providerCallId 或 callId+fingerprint 识别已处理调用，重放调用返回 synthetic duplicate response 而不执行；同一 callId 在批内重复只答一次，且排在已执行结果之后。abort 后不发送/不记录，除非宿主显式保留。（证据：`reference_project/qwen-code/packages/core/src/core/agent-loop.ts:200; reference_project/qwen-code/packages/core/src/core/agent-loop.ts:248; reference_project/qwen-code/packages/core/src/core/agent-loop.ts:351; reference_project/qwen-code/packages/core/src/core/agent-loop.ts:363; reference_project/qwen-code/packages/core/src/core/agent-loop.ts:383; reference_project/qwen-code/packages/core/src/core/agent-loop.ts:419; reference_project/qwen-code/packages/core/src/core/agent-loop.ts:291`，证据等级：source）

**关联 Kiana 模块**：`kiana-session-core`、`kiana-compaction`、`kiana-agent-core`

**Kiana 当前状态**：kiana-session-core 已有 flock sidecar 的 writer lease：进程内 Arc 共享 + Mutex 串行化，锁文件不删除；但没有 stale owner 判定、process start identity、transcript inode/sha256 证明，也没有 sealed/commit proof。kiana-compaction 已有确定性 pruning 与按 token 的聚合预算（超限从最旧清除、原内容落 artifact），但未见低水位与 prompt-cache 前缀保护；fallback.rs 注释已引用 qwen-code 的 microcompact 原则。kiana-agent-core 已有 CancellationToken 取消、StopReason 处理与 loop_guard（repeat_key=sha256(tool+args) 的重复工具检测），但检索未发现 provider 重放/重复 call id 的 fingerprint 去重机制。（证据：`crates/kiana-session-core/src/session_writer_lease.rs:66; crates/kiana-core/src/file_lock.rs:39; crates/kiana-compaction/src/pruning.rs:628; crates/kiana-compaction/src/fallback.rs:6; crates/kiana-agent-core/src/agent_loop.rs:817; crates/kiana-agent-core/src/loop_guard.rs:56`）

**与 Kiana 问题的契合**：高度贴合 Kiana 当前三个真实问题：(1) 会话持久化正处于 writer lease/原子写改造期，qwen-code 的 stale 接管与 transcript 身份校验补上了 flock-only 方案不覆盖的元数据/篡改窗口；(2) Kiana 已有 token 预算式 tool-result 清除，但缺少低水位与请求级 cache 前缀稳定性，qwen-code 的 size trigger 可直接对照；(3) Kiana 的 agent loop 有循环检测却没有 provider 重试/回退后的调用重放抑制，mutating 工具可能被重复执行。注意 qwen-code 不是 Kiana 的 TS 参照实现，只能借鉴机制，不能把其默认值/文案当保真目标。

**值得研究**：
- stale writer 接管的安全边界：同 hostname/boot id/pid namespace 下用 pid start identity 区分存活与 stale，无法判定时 fail closed；评估 Kiana 是否需要 transcript dev/ino/sha256 证明来覆盖 flock 之外的篡改场景。
- microcompaction 的低水位（threshold/2）与 keepRecent 如何在避免每轮重复清除、保持 prompt-cache 前缀稳定的同时，与 Kiana 的 token 预算 + artifact 落盘合并而不重复清空/重复落盘。
- agent loop 在 retry/fallback 丢弃 calls 后，用 providerCallId/callId+fingerprint 识别重放并合成 duplicate response；对照 Kiana loop_guard 的 repeat_key，确认哪些重复执行属于真循环、哪些是 provider 重放，避免误杀。

**不适合迁移**：
- Managed schema 3 lease 与 qwen 的 managed-runtime、commit sequence 强耦合；Kiana 无对应运行时，整层移植会引入无意义抽象，只应抽取 stale/identity 判据。
- microcompaction 的 500_000 字符阈值与直接改写 provider Content 属于 Qwen 的请求装配路径；Kiana 的压缩必须走 token 预算、artifact 与 kiana-json 的落盘/协议约束，不能照搬。
- qwen-code 自 Gemini CLI v0.8.2 分叉后独立演进，其事件模型、默认值与错误文案不对应 Kiana 的 TS 参照实现；移植其行为会破坏兼容性。

**版本 / 证据 / 许可证风险**：
- 仓库 1.7GB、12017 commits，client.ts 260KB、coreToolScheduler.ts 320KB；本次只抽样 lease/microcompaction/agent-loop 链路，subagents/goals/memory/daemon 未系统审查。
- README 声称 Auto-Memory/Auto-Skills/Agent Teams 等能力；本索引未验证这些宣称，不能把 README 当实现证据。autoMode 的 classifier 效果只能从提示词与代码推断（inference），无独立 benchmark。
- Managed schema3 lease 的测试大量依赖真实子进程、SIGKILL 与文件系统 inode 语义；在 Rust 单线程 LocalSet 下复刻成本高，且 Windows 语义不同。
- 行号仅对 commit 255d5cd2ae907dd099e7200efa09f2122cad0607（2026-11-06 快照）有效，仓库迭代快（0.26.8），后续可能漂移。
- 许可证为 Apache-2.0（LICENSE:2），行为研究无碍；若逐字复制源码需保留版权/NOTICE 与改动声明，本任务未复制任何代码。

<a id="sec-5"></a>
## 5. 论文条目

<a id="paper-cat-1"></a>
### Agent Framework（架构/组合/编排）

#### arXiv-2511.03690v2

**标题**：The OpenHands Software Agent SDK: A Composable and Extensible Foundation for Production Agents

- **作者**：Xingyao Wang, Simon Rosenberg, Juan Michelini, et al.
- **年份 / 发表**：2025 (v1); v2 dated 2026-04-22 / MLSys 2026 (accepted; allhands_main.tex:32, PDF p.1)
- **arXiv / 版本**：`2511.03690` v2
- **本地路径**：`reference_paper/arXiv-2511.03690v2.tar.gz`；PDF：`reference_paper/pdf/2511.03690.pdf`
- **分类**：Agent Framework（架构/组合/编排）；**相关性**：**high**

**原始问题**：构建 production-ready 软件工程 agent 需要实现灵活性、可靠且安全的执行、以及人类交互接口；但现有 OpenAI/Claude/Google 等 SDK 在隔离模型、状态管理和部署假设上差异很大，业界缺少经过生产验证的参考架构（§1, p.1）。OpenHands V0 的单体架构暴露出四类张力：强制 Docker 沙箱使本地执行路径复制了 MCP 与工具实现（§3.1, p.4）；配置系统膨胀到 140+ fields、15 classes、2.8K LOC，且 CLI/Web/GitHub App/SaaS 各自演化覆盖规则（§3.2, p.4-5）；monorepo 把 benchmark 与应用耦合（§3.3, p.5）；缺少组合与扩展边界，新增行为必须改核心（§3.4, p.5）。论文的目标是用 V1 重构在保持 agent 能力的同时改善可靠性、可恢复性与本地到远端的可移植性。作者同时声明这是 OpenHands 项目的架构经验报告，而不是提出新算法（§1, p.1-3）。

**方法**：以四条设计原则重构：(1) optional isolation——agent 与 tool 默认同进程本地执行，需要时再容器化/远端化；(2) stateless by default + single source of truth——Agent/Tool/LLM 不可变、可序列化、构造时校验，唯一可变实体是 ConversationState；(3) 严格分离 agent core 与应用；(4) 两层可组合——四个部署包（openhands.sdk/openhands.tools/openhands.workspace/openhands.agent_server）加 typed components 扩展点（§3.1-§3.4, p.4-5; §4.1, p.6）。SDK 由九个组件构成：event-sourced state management、LLM abstraction、tool system、stateless agent、context window management、LocalConversation、SecretRegistry、security/confirmation、local/remote deployment architecture（§4, p.5-6）。验证分四层：15 天生产 V0/V1 并行 rollout、event-sourcing 回放开销、三层持续测试、14 个模型 × 5 个 benchmark（§5, p.12-14）。论文没有编号公式或解析模型，定量结论全部集中在 Table 2-5；没有对四条原则做受控消融实验。

**关键机制**：
- **Optional isolation + four-package split**：agent 与 tool 默认在同一进程内执行；需要安全或资源隔离时由 Workspace 切到 Docker/远端。包边界拆为 openhands.sdk（核心抽象与事件系统）、openhands.tools（具体工具）、openhands.workspace（执行环境）、openhands.agent_server（REST/WebSocket 服务），避免 V0 为本地执行复制 MCP 与工具实现。（证据：`§3.1 p.4; §4.1 p.6; §4.10 pp.10-11; Fig. 1 p.2`，证据等级：source）
- **ConversationState as single source of truth**：Agent/Tool/LLM 等组件是不可变、可序列化、构造时校验的 Pydantic 模型；唯一可变实体是 ConversationState，直接保存 metadata（agent_status、stats、confirmation_policy 等）并持有 append-only EventLog；FIFO lock 保证线程安全，更新走两条路径：仅 metadata 的 state-only update，以及追加事件的 event-based update。（证据：`§3.2 p.5; §4.2 pp.6-7`，证据等级：source）
- **Dual-path persistence and replay recovery**：配置持久化时，metadata 每次修改写单个 base_state.json；EventStore 把事件逐条写成独立 JSON 文件；恢复时加载 base_state.json 并重放事件目录；agent 自动检测未完成对话并从最后已处理事件继续。该设计只增量写新事件，避免重写大历史。（证据：`§4.2 p.7`，证据等级：source）
- **Typed event hierarchy separating LLM-visible and internal events**：Event 基类提供 ID/timestamp/source 与 discriminated-union 序列化；LLMConvertibleEvent 增加 to_llm_message()，派生出 MessageEvent、ActionEvent、SystemPromptEvent、CondensationSummaryEvent、ObservationBaseEvent（ObservationEvent/UserRejectObservation/AgentErrorEvent）；ConversationStateUpdateEvent、CondensationRequest、Condensation、PauseEvent 仅内部记账、不进入 LLM。（证据：`Table 1 p.6`，证据等级：source）
- **Action-Execution-Observation tool contract**：Action 是经 Pydantic 校验的工具输入；ToolExecutor 接收已验证 Action 并执行；Observation 定义结构化输出并通过 to_llm_content() 转成 LLM 内容；ToolDefinition 可导出 MCP、OpenAI Chat Completions、Responses 三种 schema；MCP 工具的 JSON Schema 自动翻译成 Action，MCPToolDefinition 扩展标准接口，MCPToolExecutor 委托 FastMCP 的 MCPClient 管理 server 通信与 transport。（证据：`§4.4 pp.7-9; Fig. 4 p.8`，证据等级：source）
- **Registry-based distributed tool specs**：Python executor 不可序列化，因此工具跨进程/网络边界时只传轻量 Tool spec（注册名 + JSON 可序列化参数）；register_tool(name, ToolDefinition) 把标识绑定到 resolver，运行时按 conversation context 重建包含 executor 的完整定义，实现懒实例化与本地/远端统一接口。（证据：`§4.4 p.9`，证据等级：source）
- **Agent as stateless event processor**：Agent 是不可变、可序列化的配置（LLM 设置、tool specs、security policies、agent content）；event-driven loop 逐步处理 ConversationState，通过 on_event(Event) 回调发出结构化事件而不是直接返回结果；由此支持安全审查插入、pause/resume、context overflow 恢复、condensation 与事件流式输出。（证据：`§4.5 p.9`，证据等级：source）
- **CondensationEvent + read-time context construction**：Condenser 在历史增长超过上下文窗口时丢弃事件并生成摘要；压缩结果作为 CondensationEvent 写入事件日志；每次向 LLM 发送前，agent 应用这些事件，删除 forgotten events 并插入摘要；完整事件日志始终保留，condenser 实现保持无状态。默认 LLMSummarizingCondenser。（证据：`§4.6 pp.9-10`，证据等级：source）
- **Local/remote Conversation factory + Workspace abstraction**：Conversation(agent, workspace) 按 workspace 类型返回 LocalConversation（进程内运行完整 agent loop）或 RemoteConversation（序列化 agent 配置，经 HTTP/WebSocket 交给 agent server）；BaseWorkspace 提供 execute_command/file_upload/file_download，LocalWorkspace 直接转发到 host，RemoteWorkspace 走 HTTP；Workspace 工厂按 host/working_dir 选择本地或远端；DockerWorkspace、APIRemoteWorkspace 为具体实现。（证据：`§4.7 p.10; §4.10 pp.10-11; Figs. 5-7 pp.11-12`，证据等级：source）
- **SecretRegistry**：每个 conversation 持有独立 SecretRegistry；secret 在工具执行时 late-bound，可来自静态值、callable（token refresher）、本地存储或 HTTP 源；Bash 等工具输出中出现的 secret 被替换为 <secret-hidden>；序列化时全量脱敏，可用可配置 cipher 加密；支持会话中更新以实现 live rotation。（证据：`§4.8 p.10`，证据等级：source）
- **SecurityAnalyzer + ConfirmationPolicy**：SecurityAnalyzer 给每个 tool call 评 low/medium/high/unknown 风险；ConfirmationPolicy 根据 action 细节与风险决定是否需要用户批准；需要时 agent 进入 WAITING FOR CONFIRMATION 状态，用户 approve/reject，拒绝后可用更安全替代方案重试；policy 可在会话中动态更新；内置 LLMSecurityAnalyzer 与 ConfirmRisky（默认阈值 high）。风险评级与执行强制分离，开发者可替换两者而不改 tool executor。（证据：`§4.9 p.10`，证据等级：source）
- **Sub-agent delegation as an ordinary tool**：sub-agent 是独立 conversation，继承父级的 model 配置与 workspace context；当前实现是 openhands.tools 中的标准工具，父 agent 阻塞并监控子 agent 直到全部完成；该模式证明异步委派、动态调度、容错恢复等协调行为可作为用户自定义工具实现，无需修改核心 SDK。（证据：`§4.5 p.9`，证据等级：source）
- **Three-tier continuous quality assurance**：programmatic tests 每次 commit 运行、mock LLM、秒级反馈；LLM-based integration/example tests 每日与 PR 按需运行，使用真实模型（Claude Sonnet 4.5、GPT-5 Mini、DeepSeek Chat），每次 $0.5-3、<5 分钟；benchmark evaluation 按需运行，$100-1000、数小时。（证据：`§5.3 p.13`，证据等级：source）

**实验与结果**：
- 设置：15 天生产并行 rollout，V0 与 V1 同时服务用户；从 conversation failure logs 抽取异常并按 Infrastructure/SDK/LLM Provider 三类 taxonomy 分类，只统计 system-attributable errors（排除 LLM provider 错误）。；基线：OpenHands V0（legacy monolithic architecture）；指标：每 1k conversations 的 system-attributable errors；结果：V0 78.0/1k，V1 30.0/1k，作者报告下降 61%；V0 infrastructure 69.8/1k → V1 0.0/1k；V1 SDK errors 29.7/1k（V0 无对应类目）。V0 的主要错误为 HTTPStatusError(401) 43.0/1k、AgentRuntimeNotReadyError 18.8/1k、connection/timeout 3.1/1k。（§5.1, Table 2 p.12; Table 7 p.19）
- 设置：把 433 条 SWE-Bench Verified conversations（39,870 events，最长 358 events）的真实 payload 通过生产 LocalFileStore 路径回放。；基线：不适用（测量 event-sourcing 机制自身的 I/O 开销，不是与替代方案对比）；指标：persist latency、full state replay、crash recovery（replay + unmatched-action scan）、storage per conversation；结果：per-event persist median 0.20 ms / P95 0.31 ms；Action+Observation cycle 0.40/0.56 ms；full replay 4.1/9.7 ms，max 18.9 ms；crash recovery 7.4/14.9 ms，max 32.1 ms；storage 380 KB/1.4 MB，max 3.4 MB。作者结论是对比 1-30 s 的 LLM 往返可忽略。（§5.2, Table 3 p.13）
- 设置：在 SWE-Bench Verified 上用 matched models 比较 V0 与 V1，以隔离 SDK 重构对 agent 能力的影响。；基线：OpenHands V0，同一模型；指标：SWE-Bench Verified resolved rate；结果：Claude Sonnet 4.5：V0 64.6% → V1 72.8%（+8.2 points，作者归因于 V1 对 extended thinking 的原生支持，但未单独消融）；Claude Sonnet 4：V0 68.0% → V1 68.0%（持平，作者视为 capability preservation）。（§5.4, Table 4 p.14）
- 设置：14 个语言模型（7 closed-source + 7 open-weights）在 5 个 benchmark 类别上评测：SWE-Bench Verified、Commit0、SWE-Bench Multimodal、SWT-Bench Verified、GAIA test；每个类别报告 best SDK 与 published SOTA 对照。；基线：各 benchmark 的 published SOTA（论文未逐项给出版本/日期/来源）；指标：各 benchmark 官方指标；结果：SWE-Bench Verified 76.6% vs SOTA 79.2%（低 2.6）；Commit0 56.2% vs 12.5%；SWE-Bench Multimodal 44.1%（该数据集无 published SOTA）；SWT-Bench 78.8% vs 84.0%（低 5.2）；GAIA test 80.0% vs 74.6%。作者称 5 项中 3 项达到 SOTA，另两项在 2.6/5.2 points 内。（§5.4, Table 5 p.14）

**作者明说的局限**：
- 作者明说当前实现聚焦单 agent conversation；event-sourced 架构天然支持多 agent 事件交错，但多 agent 协作的 coordination 机制仍需进一步设计（§7 Limitations, p.16; 附录 A, p.19）。
- 作者明说安全框架不能保证完全安全：LLM-based security analysis 会受到 adversarial prompts 影响，分类也不稳定（§7 Limitations, p.16）。
- 作者明说 multi-tenant 部署仍缺完整安全审计；容器提供进程级隔离、每 conversation 有独立 event log，但共享 LLM API keys、MCP servers、secret registries 需要额外访问控制（§7, p.16）。
- 15 天 rollout 中 V1 的 29.7/1k SDK errors 主要由一个 condensation bug 贡献；该 bug 在 extended thinking 支持上线时暴露，作者称已在官方 release 修复（§5.1, p.12）。这意味着 V1 的可靠性数字包含一个后来已修复的缺陷。
- 论文没有给出 event-sourcing 对端到端 agent 延迟的影响，只把 persist/replay 延迟与 LLM 往返时间做量级对比（§5.2, p.13）。
- 论文是 OpenHands 作者对自家系统的架构经验报告；V0/V1 对比不是受控实验，无法排除实现成熟度、流量构成、模型版本等混杂因素（§5.1, p.12; inference）。
- 论文没有编号公式或解析模型；Table 6 的竞品功能对比基于 2025-10 的官方文档、公开仓库与 release notes，不是独立实测（Table 6 caption, p.15）。

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-session`、`kiana-session-core`、`kiana-ext-api`、`kiana-tools`、`kiana-compaction`、`kiana-permissions`、`kiana-ai`、`kiana-mcp`、`kiana-builtin-extensions`、`kiana-durable`、`kiana-env-client`、`kiana-sandbox`、`kiana-core`

**Kiana 当前状态**：Kiana 与论文在多个层面部分同构，但实现形态与真源数量不同。(1) 会话层：SessionManager 以 append-only JSONL 保存 entry（message/compaction/model/usage/label 等），entry 带 id/parentId 组成树，build_context_entries 把当前 leaf 路径投影成 LLM 上下文；打开会话时 load_entries_from_file 重建内存索引；崩溃恢复先只读分类（InterruptedPrompt/InterruptedTurn/DegradedHistory）再修复，InterruptedTurn 只合成 failed tool result、绝不重跑工具。这与论文的 EventLog + replay 思路相近，但论文 metadata 写 base_state.json、事件逐文件写；Kiana 是单文件 JSONL + 跨进程 writer lease。(2) Agent 层：Kiana 的 Agent 是共享可变状态的包装（AgentInner { state: Mutex<AgentState> }），AgentState 持有 messages；AgentSession 的 Core 又持有 Mutex<SessionManager>，两边通过 AgentEvent（如 MessageEnd → append_message）同步。论文的 Agent 不可变、ConversationState 唯一可变在 Kiana 尚未实现，当前存在两份 transcript 可变表示，属于潜在的一致性与崩溃窗口风险（推断，尚无失败用例证明）。(3) 工具层：ToolDefinition 用 JSON Schema 描述参数，agent loop 在 execute 前做 prepare/validate；ToolDefinitionExecute 返回 AgentToolResult{content, details, structured_content}，近似论文 Action/Execution/Observation，但没有独立的 Action/Observation 类型；ToolDefinition.execute 是 Arc<dyn ToolDefinitionExecute>，不可序列化，也没有论文的 registry-based name+JSON spec/resolver。MCP 适配是这条工具抽象的具体实例：论文 §4.4/Fig. 4 让 ToolDefinition 导出 MCP、OpenAI Chat Completions、Responses 三种 schema，并用 MCPToolDefinition/MCPToolExecutor 把 MCP 工具做成 first-class tool（p.8）。Kiana 的导入方向已经打通：kiana-mcp 是独立 MCP 客户端（McpClient 见 crates/kiana-mcp/src/client.rs:847，connect 见 :1676），kiana-builtin-extensions 的 create_mcp_tool_definition 把 tools/list 的 Tool 转成 kiana ToolDefinition（crates/kiana-builtin-extensions/src/mcp/tools.rs:1246），inputSchema 经 to_parameters 归一后写入 parameters（同文件:1281），McpToolExecutable 实现 ToolDefinitionExecute 并调用 client.call_tool（同文件:1156/1293）；导出方向没有单一接口，provider 适配层各自转换工具 schema（如 crates/kiana-ai/src/api/openai_responses_shared.rs:1072 的 convert_responses_tools），ToolDefinition 本身没有 to_mcp_tool/to_openai_tool/to_responses_tool。(4) 压缩层：kiana-compaction 已实现 token 估算、切点选择、摘要、prune/fallback/all-or-nothing pipeline；结果写成 CompactionEntry（summary + firstKeptEntryId + tokensBefore + usage），build_context_entries 在投影时丢弃压缩前条目但原始条目仍保留在文件中，与论文 CondensationEvent 的 read-time condensation 思路一致。(5) 安全/密钥：kiana-permissions 是确定性规则引擎（PermissionEngine::evaluate），现有实现中未找到论文式 LLM SecurityAnalyzer + ConfirmationPolicy 分层。SecretRegistry 方面：provider 凭据走 kiana-ai 的 ApiKeyAuth（env_api_key_auth，crates/kiana-ai/src/auth/helpers.rs:141），未找到 per-session late-bound secret 注册表、callable/HTTP secret 源或 live rotation；但工具输出并非完全不脱敏——kiana-core::artifact_store::redact_secrets 会在 artifact 落盘与预览时把 PEM 私钥、AWS/OpenAI/GitHub/Slack token、password=/Bearer 等替换为 [REDACTED:<kind>]（crates/kiana-core/src/artifact_store.rs:18/522；crates/kiana-core/src/output_budget.rs:204），它与 SecretRegistry 的关键差异是模式化静态替换、没有会话级 late-binding 与 <secret-hidden> 语义，也不保证覆盖所有模型可见输出路径。(6) 隔离与执行环境：论文 §3.1 的原则是 sandboxing opt-in、默认 agent 与 tool 同进程执行、需要时透明容器化；Kiana 有两层但都不等同于论文的 Workspace 抽象：(a) kiana-durable::ExecutionEnv 是 FileSystem + Shell 契约（crates/kiana-durable/src/env/mod.rs:633/772/789），kiana-env-client::RemoteExecutionEnv 是远端实现（crates/kiana-env-client/src/remote_env.rs:975；FileSystem impl :1630；Shell impl :2306），对应论文的本地/远端可移植性；(b) kiana-sandbox 是单条 bash 命令级文件系统/网络隔离（bubblewrap/Landlock），通过 KIANA_SANDBOX / KIANA_SANDBOX_POLICY 显式启用，属于「opt-in 隔离」原则在命令层的落地，而不是 DockerWorkspace 那种 agent 执行环境抽象（crates/kiana-sandbox/src/lib.rs:34；crates/kiana-tools/src/bash.rs:81/903）。（证据：`crates/kiana-session-core/src/session_manager.rs:4334; crates/kiana-session-core/src/session_manager.rs:5492; crates/kiana-session-core/src/session_manager.rs:5415; crates/kiana-session-core/src/session_manager.rs:2361; crates/kiana-session-core/src/session_manager.rs:3378; crates/kiana-session-core/src/session_manager.rs:1004; crates/kiana-session-core/src/session_manager.rs:3511; crates/kiana-session-core/src/recovery.rs:356; crates/kiana-session-core/src/recovery.rs:443; crates/kiana-session-core/src/session_writer_lease.rs:60; crates/kiana-agent-core/src/agent.rs:721; crates/kiana-agent-core/src/agent.rs:722; crates/kiana-agent-core/src/agent.rs:740; crates/kiana-agent-core/src/types.rs:377; crates/kiana-agent-core/src/types.rs:499; crates/kiana-agent-core/src/types.rs:544; crates/kiana-agent-core/src/agent_loop.rs:2234; crates/kiana-agent-core/src/agent_loop.rs:2346; crates/kiana-session/src/agent_session/mod.rs:431; crates/kiana-session/src/agent_session/mod.rs:432; crates/kiana-session/src/agent_session/agent_events.rs:596; crates/kiana-session/src/agent_session/compaction.rs:669-750; crates/kiana-tools/src/definition.rs:95; crates/kiana-ext-api/src/tool_types.rs:363; crates/kiana-ext-api/src/tool_types.rs:396; crates/kiana-ext-api/src/tool_types.rs:448; crates/kiana-tools/src/read.rs:1508; crates/kiana-compaction/src/compaction.rs:1037; crates/kiana-compaction/src/compaction.rs:2360; crates/kiana-compaction/src/pipeline.rs:137; crates/kiana-compaction/src/pipeline.rs:282; crates/kiana-compaction/src/pipeline.rs:452; crates/kiana-permissions/src/policy.rs:620; crates/kiana-permissions/src/policy.rs:1027; crates/kiana-ai/src/api/anthropic_messages.rs:720; crates/kiana-mcp/src/client.rs:847; crates/kiana-mcp/src/client.rs:1676; crates/kiana-builtin-extensions/src/mcp/tools.rs:1156; crates/kiana-builtin-extensions/src/mcp/tools.rs:1246; crates/kiana-builtin-extensions/src/mcp/tools.rs:1281; crates/kiana-builtin-extensions/src/mcp/tools.rs:1293; crates/kiana-ai/src/api/openai_responses_shared.rs:1072; crates/kiana-ai/src/auth/helpers.rs:141; crates/kiana-durable/src/env/mod.rs:633; crates/kiana-durable/src/env/mod.rs:772; crates/kiana-durable/src/env/mod.rs:789; crates/kiana-env-client/src/remote_env.rs:975; crates/kiana-env-client/src/remote_env.rs:1630; crates/kiana-env-client/src/remote_env.rs:2306; crates/kiana-sandbox/src/lib.rs:34; crates/kiana-tools/src/bash.rs:81; crates/kiana-tools/src/bash.rs:903; crates/kiana-core/src/artifact_store.rs:18; crates/kiana-core/src/artifact_store.rs:522; crates/kiana-core/src/output_budget.rs:204`）

**与 Kiana 问题的契合**：高。论文讨论的正是 Kiana 当前的核心架构问题：会话持久化与内存 Agent 状态的双份真源、事件流与持久化边界、工具抽象的可扩展性与跨进程复用、上下文压缩后如何保留完整历史、以及本地/远端执行的一致接口。Kiana 已有 append-only session entries、recovery、compaction、schema-validated tools 与确定性 permissions，因此论文的价值不在于从零引入这些概念，而在于提供一组可审计的架构不变量：immutable components + single ConversationState、LLM-visible/internal event 分层、tool spec/resolver 分离、risk assessment/enforcement 分离。需要强调论文是 OpenHands 的产品经验报告，不是受控实验；不能直接照搬其 Python/Pydantic 包结构或把其 benchmark 数字当作 Kiana 的性能目标。

**可迁移**：
- 单一真源：把 AgentState 与 SessionManager 的两份 transcript 收敛为单一真源，或明确一条单向派生关系，并把每次状态变更只走一条路径作为不变量。落点：crates/kiana-session/src/agent_session/mod.rs 的 Core（agent + Mutex<SessionManager>）与 crates/kiana-session-core/src/session_manager.rs。该改动会触碰 TS 行为保真，应先写 ADR 与崩溃窗口/事件顺序测试，再决定是否实施。
- 崩溃恢复的 unmatched-action scan：论文把 crash recovery 定义为 replay + unmatched-action scan（§4.2 p.7; §5.2 Table 3 p.13）。Kiana 已有 InterruptedTurn 分类与合成 failed tool result，可补一组针对 effect 已发生但结果未落盘 的重复副作用测试，验证恢复不会重跑 mutating tool。落点：crates/kiana-session-core/src/recovery.rs:356/443 与 crates/kiana-session-core/tests/session_atomic_write.rs、tests/session_writer_lease.rs。
- 事件可见性分层：借鉴论文 Table 1，把 SessionEntry 明确分类为 LLM-visible 与 internal bookkeeping，并加测试保证 usage/model/label/compaction request 等内部条目永不进入 convert_to_llm。落点：crates/kiana-session-core/src/messages.rs 的 convert_to_llm 与 session_manager.rs 的 build_session_projection。
- 持久化基准：按论文 Table 3 的方法为 Kiana JSONL append/replay 建立基准（per-entry persist、Action+Observation cycle、full replay、crash recovery、storage per conversation），用真实会话 trace 量化是否可忽略。落点：kiana-session-core benches/tests；不改变架构，收益可验证。
- 工具 spec/resolver 的边界：若未来需要跨进程工具执行（kiana-env-client 或子代理），可借鉴论文 name + JSON params 的序列化 spec 与 register_tool resolver 重建 executor；当前 Kiana 的 Arc<dyn ToolDefinitionExecute> 不能跨进程。落点：kiana-ext-api 的 ToolDefinition、kiana-tools/definition.rs、kiana-env-client。必须先有真实跨进程需求与 ADR。
- 安全职责分离：借鉴 SecurityAnalyzer 与 ConfirmationPolicy 的拆分，把风险评级与是否询问用户解耦；Kiana 的 PermissionEngine 可保留为 enforcement 层，只在需要时增加可插拔的风险评级。落点：kiana-permissions/src/policy.rs:620/1027 与 kiana-interactive 的 RiskLevel advisory。需先证明收益，默认不引入 LLM 评级。
- 本地/远端一致性：论文的 Workspace 抽象与 Kiana 的 kiana-durable::env::ExecutionEnv + kiana-env-client::RemoteExecutionEnv 目标一致（crates/kiana-durable/src/env/mod.rs:633/772/789; crates/kiana-env-client/src/remote_env.rs:975/1630/2306）。可复用现有 ExecutionEnv 契约做 local/remote conformance 测试，而不是新增一层 Workspace。注意 kiana-env-client 文档明确说工作区其他 crate 尚未依赖它（crates/kiana-env-client/src/lib.rs:33-36）。

**不适合迁移**：
- 四包拆分（sdk/tools/workspace/agent_server）不能照搬到 Kiana：Kiana 已有 32 crate 分层与 TS 参照实现的逐 crate 对应；重划包边界会破坏行为保真、现有依赖边与发布节奏（ARCHITECTURE.md 的 crate 映射）。
- 把 Agent/Tool/LLM 全部改为 immutable Pydantic-style 模型不适合 Kiana：AgentTool.execute 是 Arc<dyn Fn> 且 ToolDefinition 明确不可序列化（crates/kiana-ext-api/src/tool_types.rs:396/448; crates/kiana-tools/src/definition.rs 模块文档），全面 immutable 化会改变 TS 的对象身份与事件顺序语义，并需要重写工具层。
- registry-based tool spec/resolver 目前无落地需求：Kiana 工具在单进程 LocalSet 内执行，kiana-env-client 远端协议执行的是 shell/filesystem 而非工具定义；引入 registry 会增加抽象与分发开销，且 ToolDefinition 的 prompt/renderer 元数据在投影中本来就会丢失。
- LLM SecurityAnalyzer 不应直接引入：论文自己承认其受 adversarial prompts 影响且分类不稳定（§7 p.16）；Kiana 的确定性 PermissionEngine 更可测试；引入 LLM 风控会增加成本、延迟与新的攻击面，并与 TS 行为保真冲突。
- base_state.json + per-event JSON 文件布局不建议替换 Kiana 的 JSONL：JSONL 已是 TS 参照格式，writer lease/atomic write/recovery/export/branch 都围绕它建立；改为逐事件文件会破坏会话文件兼容性与现有工具链。
- Condenser 的 read-time condensation 已由 Kiana 的 CompactionEntry + build_context_entries 实现；不需要新增 CondensationEvent 类型或重写 compaction。论文关于 2× API 成本下降的说法来自博客而非本文实验，不能作为迁移依据。
- Sub-agent delegation as a tool、REST/WebSocket agent server、DockerWorkspace/APIRemoteWorkspace 等是 OpenHands 的产品形态；Kiana 当前没有对应的服务端/容器管理产品面，为对齐论文而新增会违反最小必要改动原则。
- 论文的 benchmark 数字不能作为 Kiana 的性能目标或回归门槛：代码库、模型、评测协议与 SOTA 对照都不同，且论文自身存在表格与正文不一致（见 evidence_risks）。

**证据与版本风险**：
- 版本与来源：arXiv 2511.03690v2，v2 日期 2026-04-22；PDF 19 页，arXiv 源码包与 PDF 抽查的 abstract/§4/§5 表格一致。论文只给 GitHub URL（software-agent-sdk、benchmarks），未给 commit hash；reference_project/OpenHands 是 OpenHands 主应用（Agent Canvas）快照，不是论文所述的 software-agent-sdk，本次未把它作为论文实现证据。
- Table 2 分项与总计不自洽：V0 infrastructure 69.8 + SDK N/A 不等于 total 78.0（差 8.2）；V1 SDK 29.7 + infrastructure 0.0 不等于 total 30.0（差 0.3）；论文没有 Other 行或说明。
- §5.2 正文称 crash recovery 在最长会话（358 events）under 20 ms，但 Table 3 的 At max 为 32.1 ms；摘要、§4.2、§8 也沿用了 under 20 ms。这是论文内部的直接矛盾，引用时应以 Table 3 的 32.1 ms 为准或标注不确定。
- Table 5 与 §5.4 正文不一致：正文称 GPT-5.4 在 Commit0 得 62.5%（+12.5 pts ahead of second），但表中 best SDK 与 2nd SDK 均为 56.2%；另外作者称 SOTA on 3 of 5，其中 SWE-Bench Multimodal 被计入，但该数据集没有 published SOTA（脚注 4）。
- Commit0 对照可疑：published SOTA 12.5% 与 best SDK 56.2% 相差 43.7 points，论文未解释指标/数据划分/版本差异；在确认可比性之前不能把该结果当作通用收益。
- 生产可靠性证据来自单一 15 天 rollout，未给样本量、置信区间、随机化或流量构成；V0 没有 SDK error 类目、V1 有，分类不对称；V1 的 29.7/1k 还包含后来修复的 condensation bug，因此 61% 下降不能直接解释为架构的因果效果。
- event-sourcing 开销是回放 433 条 SWE-Bench Verified 记录（39,870 events，最长 358 events）的 LocalFileStore 路径，不是生产在线延迟分布；negligible 是相对于 1-30 s LLM 往返的作者判断，且最长会话规模可能小于真实长会话。
- benchmark 结果由厂商维护的 OpenHands Index 提供，论文只给 best/2nd，未给 14 个模型的完整数据、运行次数、方差或置信区间；published SOTA 未逐项给出版本、日期与来源。
- LLMSummarizingCondenser 的 2× API cost reduction 引用 Smith 2025 的 OpenHands 博客（§4.6 p.9-10, 参考文献 p.17），不是本文实验，属于 docs/secondary evidence。
- Table 6 的竞品功能对比基于 2025-10 的官方文档、公开仓库与 release notes（版本：OpenAI Agents SDK v0.4.2、Claude Agent SDK v0.1.6、Google ADK v1.17.0、LangChain v1.0.3/LangGraph v1.0.2、OpenHands Agent SDK v1.0.0），不是独立实测，且随竞品版本变化会过期。
- 论文由 OpenHands 作者撰写，V0→V1 的对比同时改变架构、实现成熟度与功能集（如 extended thinking），没有对四条设计原则逐项做消融；因此只能把结论当作经验证据，不能当作受控实验证明。
- 论文没有编号公式或形式化状态模型，无法从数学上验证 event-sourcing 的一致性/恢复性质；关键机制的正确性主要依赖实现与测试，而本文未提供 SDK 源码 commit 或完整测试清单。

<a id="paper-cat-4"></a>
### 动态上下文与多分支对话

#### arXiv-2310.08560

**标题**：MemGPT: Towards LLMs as Operating Systems

- **作者**：Charles Packer, Sarah Wooders, Kevin Lin, Vivian Fang, Shishir G. Patil, Ion Stoica, Joseph E. Gonzalez（UC Berkeley）
- **年份 / 发表**：2024（v2；初版 2023-10） / ICML 2024（依据 arXiv 源包中的 icml2024.sty 与 PDF 模板推断；PDF 未印 proceedings 页，属推断）
- **arXiv / 版本**：`2310.08560` v2（PDF 首页水印 arXiv:2310.08560v2 [cs.AI] 12 Feb 2024；manifest.version 记为「未标注版本（按提交包）」，两者不一致，本条目以 PDF 为准）
- **本地路径**：`reference_paper/arXiv-2310.08560.tar.gz`；PDF：`reference_paper/pdf/2310.08560.pdf`
- **分类**：动态上下文与多分支对话；**相关性**：medium

**原始问题**：LLM 的固定上下文窗口只能容纳几十轮消息或一篇短文档，直接扩展上下文又会带来 self-attention 的二次方计算/内存成本，且已有研究表明长上下文模型未必能有效利用中段信息（§1 p.1，引 Liu et al. 2023a）。作者要解决的是：在不改变底层固定窗口模型的前提下，提供「无限上下文」的假象，使 agent 能跨多会话保留用户事实、偏好与 persona，并能分析远超窗口的文档（§1 p.1-2；Abstract p.1）。

**方法**：提出 virtual context management：把 LLM 上下文窗口当作 main memory，把外部存储当作磁盘，通过函数调用在两层之间分页。MemGPT 将 prompt tokens 分为 system instructions（只读）、working context（定长可读写块）、FIFO queue（滚动消息历史，首条为递归摘要）三段；external context 分为 recall storage（消息数据库）与 archival storage（任意长文本/向量库）。Queue Manager 负责入队、写 recall storage、按 warning/flush 阈值驱逐并生成递归摘要；Function Executor 把 completion tokens 解析为函数调用并回填结果（含运行时错误），检索实现分页；事件（用户消息、系统告警、定时事件）触发推理，函数可用 request_heartbeat=true 连续调用形成函数链（§1 p.1-2；§2-§2.4 p.2-4；Figure 3 p.3）。

**关键机制**：
- **虚拟上下文管理（virtual context management）**：把固定上下文窗口类比物理内存、外部存储类比磁盘，通过函数调用在 main context 与 external context 之间显式搬运数据，制造「上下文大于窗口」的假象；不修改模型架构或训练。（证据：`Abstract p.1；§1 p.1-2；§2 p.2；Figure 3 p.3`，证据等级：source）
- **两级内存：main context 三段式 + external context 两库**：main context = system instructions（只读静态）+ working context（定长可读写文本块，只能经函数写）+ FIFO queue（滚动消息历史）；external context = recall storage（消息数据库，完整历史永久保留）+ archival storage（任意长度文本对象库）。（证据：`§2 p.2；§2.1 p.2；Figure 3 p.3`，证据等级：source）
- **Queue Manager 的 memory-pressure 告警与 flush 驱逐**：prompt tokens 超过 warning token count（文中示例为窗口的 70%）时，向队列插入系统消息警告即将驱逐，让模型先把重要信息写入 working context 或 archival storage；超过 flush token count（示例 100%）时驱逐一定数量消息（示例 50% 窗口），并用「旧递归摘要 + 被驱逐消息」生成新递归摘要；被驱逐消息仍永久保存在 recall storage，可经函数检索。（证据：`§2.2 p.3`，证据等级：source）
- **FIFO queue 首条的递归摘要**：FIFO queue 的第一个索引固定存放系统消息，内容是被驱逐消息的递归摘要，作为长期历史的压缩表示。（证据：`§2.1 p.2`，证据等级：source）
- **Function Executor：自导引记忆编辑与检索**：模型输出被解析为函数调用；参数校验通过才执行，结果（包括运行时错误，如 working context 已达容量上限）回填给模型形成反馈环；记忆编辑/检索完全由模型自主决定，system instructions 里给出记忆层级说明与函数 schema；检索机制内建分页，避免单次调用撑爆窗口。（证据：`§2.3 p.3`，证据等级：source）
- **Working context（可写核心记忆块）**：定长、非结构化的可读写文本块，只能通过 MemGPT 函数写入，用于存放用户关键事实、偏好与 agent 采用的 persona；对应 OS 的物理内存工作集。（证据：`§2.1 p.2；§3.1.2 p.5-6`，证据等级：source）
- **事件驱动控制流与函数链（request_heartbeat）**：事件包括用户消息、系统告警、用户交互提醒与定时事件；函数调用可带 request_heartbeat=true 请求函数完成后立即再次运行 LLM 处理器，从而在一次用户回合内串联多步检索/汇总；不带该标志即 yield，等待下一个外部事件。（证据：`§2.4 p.4；Figure 3 caption p.3`，证据等级：source）
- **Archival storage 的向量检索与分页结果**：文档集合载入 archival storage（PostgreSQL + pgvector，HNSW 索引），模型通过 archival_storage.search 按余弦相似度查询，返回分页结果（图例显示如 10/124 条、page 1/13），可反复翻页；嵌套 KV 任务中模型迭代查询直到某个值不再是 key。（证据：`§3.2.1 p.6；Figure 6 p.6；§3.2.2 p.7-8；Figure 8 p.7`，证据等级：source）

**实验与结果**：
- 设置：Deep Memory Retrieval（DMR，一致性）：在 Multi-Session Chat（MSC）前 5 个会话（每会话约十余条消息）之后新增第 6 个会话，含一对由另一个 LLM 生成的、只能依赖既往会话回答的 QA；MemGPT 可访问完整历史但需通过分页召回，baseline 只能看到过去 5 个会话的有损摘要。；基线：同一底层 LLM（GPT-3.5 Turbo / GPT-4 / GPT-4 Turbo）加过去五会话的 lossy summarization，无 MemGPT。；指标：Accuracy（LLM judge 判 CORRECT/WRONG）与 ROUGE-L recall（R）。；结果：GPT-3.5 Turbo 38.7% / 0.394 → +MemGPT 66.9% / 0.629；GPT-4 32.1% / 0.296 → 92.5% / 0.814；GPT-4 Turbo 35.3% / 0.359 → 93.4% / 0.827。（§3.1.1 p.5；Table 2 p.5）
- 设置：Conversation opener（参与度）：在 MSC 上让 MemGPT 生成下一会话的开场白，比较其与 gold persona 标签、以及人类撰写的开场白的相似度。；基线：人类撰写的 opener（Human 行）；表中没有同模型的 fixed-context baseline。；指标：SIM-1、SIM-3（与 persona 标签的相似度）与 SIM-H（与人类 opener 的相似度）。；结果：Human 0.800 / 0.800 / 1.000；MemGPT+GPT-3.5 Turbo 0.830 / 0.812 / 0.817；MemGPT+GPT-4 0.868 / 0.843 / 0.773；MemGPT+GPT-4 Turbo 0.857 / 0.828 / 0.767。作者称 MemGPT 可接近并偶尔超过人类 opener，但无固定上下文 baseline 对照。（§3.1.2 p.5-6；Table 3 p.5）
- 设置：Multi-document QA：NaturalQuestions-Open 采样 50 个问题，Wikipedia（2018 年末 dump）文档用 text-embedding-ada-002 编码并载入 archival storage；固定上下文 baseline 由同一 retriever 取 top-K 文档，超过模型窗口时截断文档；读者模型回答后用 LLM judge 判定答案是否由检索文档支持。；基线：固定上下文 LLM（GPT-3.5 / GPT-4 / GPT-4 Turbo）直接读取 top-K 文档；MemGPT 通过多次 archival search 分页检索。；指标：读者准确率随检索文档数 K 的变化（LLM judge）。；结果：正文仅给定性结论：MemGPT 的性能不随上下文长度增加而下降；固定上下文 baseline 的上限约等于 retriever 质量，文档截断会持续降级；MemGPT 用 GPT-3.5 时因 function calling 能力有限而显著退化，GPT-4 最佳。具体数值只画在 Figure 5 曲线中，正文未给数字（本条目不做图像估读）。（§3.2.1 p.6-7；Figure 5 p.6）
- 设置：Nested key-value retrieval：140 对 128-bit UUID 键值（约 8k tokens），嵌套层数 0-4，采样 30 种排序配置；要求模型沿 value 继续查 key，直到取到最终 value。；基线：GPT-3.5 Turbo / GPT-4 / GPT-4 Turbo 直接把 KV 对放进上下文并按 prompt 做嵌套查找；MemGPT 把 KV 存 archival storage 并迭代 search。；指标：Accuracy 随嵌套层数的变化。；结果：GPT-3.5 在 1 层嵌套即 0%；GPT-4 与 GPT-4 Turbo 到 3 层降到 0%；MemGPT+GPT-4 不受嵌套层数影响；MemGPT+GPT-4 Turbo 与 MemGPT+GPT-3.5 在 2 层开始下降（查找次数不足）。作者还观察到 MemGPT+GPT-4 Turbo 在嵌套 KV 上弱于 MemGPT+GPT-4。（§3.2.2 p.7-8；Figure 7 p.7）

**作者明说的局限**：
- 论文没有独立的 Limitations 章节；以下为作者正文自述、实验设置可直接验证的约束，以及从缺失信息做出的推断（已标注）。
- 检索质量受 embedding retriever 限制：作者明确说 golden document 常落在前十几个检索结果之外，且 MemGPT 经常在耗尽 retriever 数据库之前就停止翻页（§3.2.1 p.7）——这是自导引分页的实际失败模式。
- 效果强依赖底层模型的 function calling 能力：MemGPT+GPT-3.5 在文档 QA 显著退化（§3.2.1 p.7），nested KV 上 MemGPT+GPT-4 Turbo 反而弱于 MemGPT+GPT-4（§3.2.2 p.8；Figure 7 caption p.7）。
- working context 是定长块，写满时会产生运行时错误并回填给模型（§2.3 p.3），说明「核心记忆」容量仍需人工/模型自行管理。
- 论文未报告 token 成本、延迟、调用次数或 API 费用；MemGPT 每次任务会产生多次推理与检索调用，收益/成本比无法从论文评估。
- 未做组件消融：无法区分分层内存、阈值告警、递归摘要、分页检索、函数链各自的贡献；70%/100%/50% 只是 e.g. 示例值（§2.2 p.3），不是经过实验选出的参数。
- 评测规模有限且单一：文档 QA 只有 50 个 NaturalQuestions-Open 问题、单一 retriever/embedding 配置（§3.2.1 p.6）；DMR/opener 基于 MSC（5 个会话）；nested KV 是合成任务（30 种排序）（§3.1.1 p.5；§3.2.2 p.7）。
- Table 3 的 opener 实验没有固定上下文 LLM baseline，只与 Human opener 比较，不能据此断言 MemGPT 在 engagement 上优于同模型 baseline（§3.1.2 p.5-6；Table 3 p.5）。
- 主要指标是 LLM judge、ROUGE-L 与 embedding 相似度（SIM），缺少大规模人工复核与 judge 偏差分析（§3.1.1 p.5；§3.2.1 p.6；附录 p.11-13）。
- 论文未讨论持久化用户数据的隐私、隔离、删除与合规问题（推断：正文完全没有涉及）。
- 附录明确说明 prompt「edited for brevity」，完整 prompt 只在外部网站；本地源包不含实现代码，真实函数 schema、阈值与错误处理无法复核（附录 §6.1 p.11）。

**关联 Kiana 模块**：`kiana-compaction`、`kiana-memory`、`kiana-session-core`、`kiana-agent-core`

**Kiana 当前状态**：Kiana 已有与 MemGPT 同构的上下文/记忆底座，但控制方向不同。(1) 驱逐与递归摘要：kiana-compaction 在 context_tokens + reserve_tokens > context_window 时自动压缩，按 keep_recent_tokens 从最新往回选切点，把切点前历史摘要（支持 previous summary 合并与七段结构化模板），等价于 MemGPT 的 flush + recursive summary；但由宿主静默触发，没有 70% 式 memory-pressure 告警，也没有「先让模型保存再压缩」的步骤。(2) recall storage：会话以 JSONL entry 树持久化，投影时保留最后一条 compaction 及其 firstKeptEntryId 之后的消息，并把 compaction 投影为 compactionSummary 消息；完整历史仍在磁盘上，但模型没有按需检索被驱逐原始消息的工具。(3) archival storage/working context：kiana-memory 提供跨会话持久记忆（MEMORY.md 索引 + topics/*.md + 审计 + 抽取 watermark），每个用户 turn 自动召回（side query 最多 5 条、token budget 2000、已注入条目去重、压缩后 reset），system prompt 里有一段 load-time 的 memory 索引快照；模型可见的 `memory` 工具支持 add/replace/remove/patch/forget/list/batch，但没有 search/read 动作，不能像 MemGPT 那样主动分页检索或二次读取某条记忆正文。(4) 函数链：kiana-agent-core 的 agent loop 本身就是「解析 tool call → 执行 → 回填结果 → 继续推理」，与 request_heartbeat 的函数链等价。未找到：上下文告警系统消息、模型可调用的会话 transcript 搜索、MemGPT 式可写 working context 块、召回工具的 search/read。检索过的路径：crates/kiana-compaction/、crates/kiana-memory/、crates/kiana-session/、crates/kiana-session-core/、crates/kiana-agent-core/、crates/kiana-tools/。（证据：`crates/kiana-compaction/src/compaction.rs:1037-1046；crates/kiana-compaction/src/compaction.rs:319-333；crates/kiana-compaction/src/compaction.rs:2360；crates/kiana-compaction/src/lib.rs:64-65；crates/kiana-session/src/agent_session/compaction.rs:514-539；crates/kiana-session/src/agent_session/compaction.rs:669-750；crates/kiana-session/src/agent_session/run.rs:360；crates/kiana-session/src/agent_session/tool_loadout.rs:351-365；crates/kiana-session/src/agent_session/tool_loadout.rs:414-420；crates/kiana-session/src/memory_wiring.rs:1312-1345；crates/kiana-session/src/memory_wiring.rs:1349-1378；crates/kiana-session/src/memory_wiring.rs:969-976；crates/kiana-memory/src/config.rs:43-45；crates/kiana-memory/src/recall.rs:223；crates/kiana-memory/src/recall.rs:231-238；crates/kiana-memory/src/recall.rs:403；crates/kiana-memory/src/lib.rs:5-15；crates/kiana-memory/src/lib.rs:24-26；crates/kiana-session-core/src/session_manager.rs:1004-1070；crates/kiana-session-core/src/session_manager.rs:3020；crates/kiana-session-core/src/session_manager.rs:3073；crates/kiana-session-core/src/session_manager.rs:3436；crates/kiana-agent-core/src/lib.rs:21-24；crates/kiana-tools/src/index.rs:20-25`）

**与 Kiana 问题的契合**：中高。Kiana 的真实问题是长编码会话的上下文保真、压缩后细节丢失、跨会话记忆可用性；MemGPT 的分层内存 + 驱逐 + 递归摘要几乎已被 kiana-compaction + kiana-session-core + kiana-memory 覆盖，论文的新增价值集中在两处：(a) 模型主动、可分页的记忆检索（Kiana 目前是每轮自动一次性召回，且 `memory` 工具没有 search/read）；(b) 驱逐前给模型保存机会的 memory-pressure 告警（Kiana 静默压缩）。这两点可直接落到 kiana-memory 的 memory 工具与 kiana-session 的压缩前钩子上，属于局部增量而非架构重写。不匹配之处：论文评测是角色聊天与文档 QA，不含编码代理；Kiana 行为保真要求默认请求序列与 TS 对齐，新增告警/额外工具调用会改变默认行为与成本。

**可迁移**：
- 给 kiana-memory 的 `memory` 工具增加 `search`/`read` 动作（带 offset/limit 或 page 参数），复用现有 manifest、token budget 与 `surfaced` 去重；落地于 crates/kiana-session/src/memory_wiring.rs 的 memory_tool_schema() 与 MemoryToolExecute，对应 MemGPT archival_storage.search 的分页语义（§3.2.1 p.6；§2.3 p.3）。注意 Kiana 当前 tool schema 已声明 additionalProperties=false，新增动作要同时改 action enum 与参数。
- 允许模型对自动召回结果发起二次读取：RecallSession 已记录 surfaced 集合（crates/kiana-memory/src/recall.rs:231-238），可增加一个显式的「unseal/read by id」路径，让模型引用某条已召回的正文而不重复注入；这对应 MemGPT 由模型决定「把哪条外部数据搬进 main context」的控制权（§2.3 p.3）。
- 在 kiana-session 的压缩前钩子（run_auto_compaction 内、prepare 之后、摘要之前）增加 opt-in 的 memory-pressure 步骤：先发一条提醒或一次模型调用，把关键事实写入 kiana-memory，再执行压缩；对应 MemGPT 的 warning token count 机制（§2.2 p.3）。必须放在扩展/开关后，避免改变默认请求序列。
- 把 MemGPT 的「递归摘要 = 旧摘要 + 新被驱逐消息」作为 Kiana 压缩流水线的已实现对照：Kiana 的 prepare_compaction 已读取上一条 compaction 的 summary 并交给 merge_prior_summaries（crates/kiana-compaction/src/compaction.rs:2360；crates/kiana-compaction/src/pipeline.rs:45），可用论文 Table 2 的 DMR 场景设计回归用例，验证压缩后事实保真。
- 验证函数链等价性：kiana-agent-core 的 agent loop 已支持工具结果回填后继续推理（crates/kiana-agent-core/src/lib.rs:21-24），无需引入 request_heartbeat；可用一个「检索→再检索」的多跳记忆任务做端到端验收（对应 §3.2.2 nested KV）。

**不适合迁移**：
- 不要照搬「working context 固定文本块」：Kiana 的 system prompt 已有 load-time memory 索引段（crates/kiana-session/src/agent_session/tool_loadout.rs:414-420），记忆本身是文件化、带审计与权限门禁的跨会话存储；再加一层可写块会形成第二套记忆写路径，违反不重复 Context Compiler/WorkStore 的约束。
- 不要把论文示例阈值 70%/100%/50% 当作实现参数：论文用 e.g. 表述（§2.2 p.3），真实值在未审计的发布代码里；Kiana 的压缩阈值由 reserve_tokens/keep_recent_tokens 定义（crates/kiana-compaction/src/compaction.rs:319-333），替换会破坏与 TS 参照实现的行为保真。
- 不要替换 Kiana 的摘要 prompt：compaction.rs 的 SUMMARIZATION_PROMPT 是 TS 逐字移植的冻结契约（字节级测试：crates/kiana-compaction/src/compaction.rs:2749-2751），MemGPT 的递归摘要 prompt 只能作为行为参照，不能替换默认模板。
- 不要引入 MemGPT 的定时事件/自运行控制流：Kiana 已有 cron（crates/kiana-coding-agent/src/cron/）与 agent loop，增加第二套调度会重复 Runtime；yield/heartbeat 语义在 Kiana 的「无 tool call 即结束本轮」中已隐含。
- 不要把 recall/archival 换成 PostgreSQL+pgvector：Kiana 的会话与记忆是本地 JSONL/文件格式，行为保真要求落盘格式一致；引入数据库属于重大依赖变更，论文也没有编码场景收益证据。
- 不要为了对齐论文而改变 main context 三段式：Kiana 的 system prompt / transcript / compactionSummary 结构由 TS 参照实现决定，按论文重排会改变 JSON 键序、事件顺序与缓存前缀，收益未被论文证明。
- 不要直接迁移论文的 LLM-judge/ROUGE/SIM 指标作为 Kiana 验收：Kiana 的验收要求真实 provider 请求、事件顺序与回放，论文指标只能用于离线研究实验。

**证据与版本风险**：
- 版本不一致：manifest.version 写「未标注版本（按提交包）」，但 PDF 首页水印为 arXiv:2310.08560v2（2024-02-12）；本条目以 PDF 为准，manifest 记录可能过期。
- key_mechanisms 的 level=source 指论文正文的一手系统描述，不等于对发布源码的核实；本地参考库没有 MemGPT 源码仓库（arXiv 源包只有 tex/图），无法给出 source-code 级证据，真实阈值、函数 schema 与错误处理属证据缺口。
- 论文无 Limitations 章节；失败场景主要是结果段落中的观察（§3.2.1 p.7；§3.2.2 p.8），不是受控消融。
- 关键阈值/超参只给 e.g. 示例（§2.2 p.3）；附录 §6.1 明确 prompt「edited for brevity」，完整 prompt 在外部网站，无法复核。
- 文档 QA 与 nested KV 的具体数值只存在于图像（Figure 5 p.6、Figure 7 p.7），正文无数值表；本条目拒绝从图像估读，因此这两项只有定性结论与少量正文数字。
- 实验模型为 gpt-4-0613 / gpt-4-1106-preview / gpt-3.5-turbo-1106（§3 实现细节 p.4），function calling 能力与当前模型差异大，效果量不可外推到 Kiana 的模型组合。
- 无 token 成本、延迟、调用次数、多 seed/误差棒、组件消融；DMR 的提升不能单独归因于 memory hierarchy 或 pagination。
- Table 3 没有 fixed-context baseline，只有 Human opener；engagement 结论与 DMR 的一致性结论不是同一证据强度。
- 论文任务是角色聊天、文档 QA 与合成 KV，不含代码仓库/工具型 coding agent 场景；对 Kiana 的适用性属于 inference，需要 Kiana 自己的真实请求与回放测试验证。
- 论文与 arXiv 源包图号不一致：源包中图未编号，PDF v2 中文档 QA 为 Figure 5、nested KV 为 Figure 7；引用时以 PDF 页码为准。

#### arXiv-2508.04664

**标题**：Sculptor: Empowering LLMs with Cognitive Agency via Active Context Management

- **作者**：Mo Li, L.H. Xu, Qitai Tan, Long Ma, Ting Cao, Yunxin Liu
- **年份 / 发表**：2025 / arXiv 预印本（cs.CL；使用 ICLR 2026 会议模板，未见同行评审/录用信息）
- **arXiv / 版本**：`2508.04664` 未标注版本（按提交包）；PDF 页眉：arXiv:2508.04664v2 [cs.CL] 27 Sep 2025
- **本地路径**：`reference_paper/arXiv-2508.04664.tar.gz`；PDF：`reference_paper/pdf/2508.04664.pdf`
- **分类**：动态上下文与多分支对话；**相关性**：medium

**原始问题**：长上下文下 LLM 受到 proactive interference：上下文中较早的无关信息会干扰后续推理与记忆召回；单纯扩大 context window 或增加外部记忆系统不能解决工作记忆本身的干扰问题。已有的 context compression / selection 方法由外部模型或固定启发式决定压缩内容，可能丢失主模型推理链所需的信息。作者把问题定位为“模型缺少主动管理工作记忆的能力”，该诊断主要引用 Wang & Sun (2025) 等既有工作，属动机而非本文独立证明。

**方法**：提出 Active Context Management (ACM) 与 Sculptor 工具套件：给 LLM 六个自包含的上下文操作工具（上下文分片、摘要/折叠/恢复、精确搜索），允许模型在单轮内多步调用，主动塑造自己的工作记忆。先用零样本 tool calling 在 Claude-4-Sonnet、GPT-4.1、DeepSeek-V3 上评估，再用 dynamic context-aware GSPO（条件轨迹收集 + 增量损失分配）在自研 13B M3 上训练工具使用策略。

**关键机制**：
- **ACM 六工具套件（fragment / summarize / fold / restore / search / get_search_detail）**：fragment_context 用 start_marker/end_marker 切分对话并为每片分配唯一 6 字符 ID；summarize_fragment 按 focus 生成聚焦摘要；fold_fragment 用 folded marker 隐藏片段内容但保留其存在；restore_fragment 从 ACM 存储恢复被折叠或摘要前的原文；search_context 在 user/assistant/all 角色上做精确关键词匹配，最多返回 50 条并带可配置字符窗口；get_search_detail 按 search_id 返回更大的上下文窗口。工具可在同一轮内按 fragment ID 依赖连续调用。（证据：`§2.2 p.3–4；Appendix F Fig.10–15 p.21–25`，证据等级：source）
- **四条工具设计原则（确定性、认知对齐、结构保持、可逆/优雅降级）**：1) 确定性且自包含：不依赖 embedding 等外部组件；2) 认知对齐：精确匹配类似 Ctrl+F，把语义理解留给 LLM；3) 结构保持：工具不改变消息数量与顺序，以便多步 RL 的 credit assignment；4) 可逆与优雅降级：所有修改非破坏、可恢复（fold 由 expand 撤销），未调用工具时行为等同原始基线。（证据：`§2.1 p.3`，证据等级：source）
- **非破坏性折叠与恢复原语**：fold_fragment 只显示 folded marker，原文暂存在内存中；restore_fragment 同时支持恢复 folded 与 summarized 的片段。Appendix F 明确说明修改上下文时原文暂存以支持完整恢复，保证信息不会永久丢失。（证据：`§2.2 p.3；Appendix F p.20；Fig.11/12 p.22`，证据等级：source）
- **搜索结果追加到对话末尾（缓解 lost-in-the-middle）**：search_context 的匹配结果不原地插入历史，而是追加到 conversation history 末尾；论文明确以此缓解模型难以利用长上下文中部信息的问题。（证据：`§2.2 p.4`，证据等级：source）
- **单轮多步工具调用与 20 次工具预算**：模型在单轮内连续调用工具直到给出最终回答；零样本评估对多步对话的第一步设置 tool_choice="required" 促使模型调用工具；RL 训练中每轮工具步上限为 20，reward 对 ntools>20 或轨迹长度>128k token 给 -1。（证据：`§2.2 p.3；§3.1 p.4；§4.2 p.8；Appendix E Eq.4 p.20`，证据等级：source）
- **Dynamic context-aware GSPO：条件轨迹收集 + 增量损失分配**：因为 fold/summarize 会删除或改写信息，多步轨迹满足 c_t ⊄ c_{t+1}，不能只在最终轨迹上训练。算法在每个 context-modifying tool call（以及最终 completion）处截取子轨迹作为训练样本；只对本次新增 completion 置 loss=1，之前已训练的 completion 置 0，使每个工具调用恰好获得一次梯度信号，避免重复触发压缩工具导致训练崩溃。策略优化采用 GSPO 的序列级 importance ratio 与 group-normalized advantage。（证据：`§3.2 p.4–5；Fig.2 p.5；Appendix D Algorithm 1 p.19；Eq.1–3 p.4`，证据等级：source）
- **Value-specific attention 测量：折叠后关键 value 的注意力变化**：在 PI-LLM 的 46 个 key-value 上，比较 folded 与 complete 两种上下文中，response 里 value token 对 input 里同一 value token 的注意力（跨层与头平均）；报告 43/46 (93.5%) 提升、均值 9.87%、中位数 9.9%、范围 -6.86%~+37.56%、R²=0.97、单样本 t 检验 p<0.001。这是对注意力权重的测量结果。（证据：`§4.3 p.8–9；Fig.5 p.9`，证据等级：source）
- **“fold→注意力提升→任务性能提升”的因果解释**：作者用注意力向关键 value 集中来解释 fold 带来的 benchmark 提升，但没有 fold 与等长中性文本/等长无关内容的对照消融，也没有把注意力变化与逐样本正确率做因果关联；因此该因果链是作者的推断，不能当作已证明的机制。（证据：`§4.3 p.9；§4.2 p.8`，证据等级：inference）

**实验与结果**：
- 设置：零样本工具调用：Claude-4-Sonnet、GPT-4.1、DeepSeek-V3；先在 NeedleBench-M-RS（2/3/4/5 needles，1k–128k context）与 PI-LLM（4/1K–256/64K updates）上评估；使用手工设计的 benchmark-specific system prompts。；基线：同模型不带 ACM 工具（baseline）；指标：Accuracy (%)；NeedleBench-M-RS 取 2–5 needle 平均，PI-LLM 取各 update/context 配置平均；结果：NeedleBench-M-RS 平均：Claude 67.0→94.0 (+27.0)，GPT-4.1 48.0→71.0 (+23.0)，DeepSeek-V3 50.0→58.0 (+8.0)。PI-LLM 平均：Claude 84.04→89.94 (+5.90)，GPT-4.1 73.29→79.87 (+6.58)，DeepSeek-V3 57.39→57.27 (-0.12)；DeepSeek 在 4/1K (-21.31)、32/8K (-26.52)、256/64K (-10.00) 明显退化。（Table 1 p.7；§4.1 p.5–7）
- 设置：零样本工具使用模式分析：Claude-4-Sonnet 在 PI-LLM 与 NeedleBench 各取 50 个样本；先给统一 system prompt，再换 benchmark-specific prompt；统计各工具调用次数与分数。；基线：统一 system prompt（无任务特定指导）；指标：工具调用次数/分布、平均 benchmark 分数；结果：统一 prompt 下 PI-LLM 有 90.7% 的工具调用是 search_context（625 次），耗尽 20 次工具预算仍未有效过滤过期信息；换成“先 fragment 再 fold”的 prompt 后 fold_fragment 增至 1206 次。NeedleBench 的 search_context 从 77 次增至 206 次，执行深度提高。（§4.1 p.5–6；Fig.3 p.6）
- 设置：RL 训练：自研 13B dense M3 基座；用 Claude-4-Sonnet 在 BABILong 与 GSM-Infinite 上按任务 prompt 收集成功轨迹，先 SFT 得到 Sculptor-M3，再用 dynamic context-aware GSPO 训练 Sculptor-M3-RL；128×H800（64 train/64 rollout），200 iterations，max seq 128k。；基线：M3 baseline；M3+RAG（BM25-only，chunk 200 tokens，取约 1500 tokens）；M3+MemAgent（5k token chunk，约 120k 可见长度）；指标：Accuracy (%)；最后一列为跨 benchmark 归一化平均 (Norm)；结果：平均：M3 39.4；M3+RAG 19.3；M3+MemAgent 35.7；Sculptor-M3 59.8；Sculptor-M3-RL 73.8。分项（Sculptor-M3-RL vs baseline）：PI-LLM 99.4 vs 22.5；NeedleBench-M-RS 84.8 vs 30.0；MRCR 85.7 vs 46.3；LongBenchV2 34.5 vs 33.0；FRAMES 64.6 vs 65.2。Sculptor-M3 在 FRAMES 为 51.2、LongBenchV2 为 29.2，均低于 baseline。（Table 2 p.8；§4.2 p.8；Appendix E Table 4 p.20）
- 设置：注意力分析：PI-LLM 的 46 个 key-value，对比 folded 与 complete context；计算 response 中 value token 对 input 中同 value token 的注意力，跨层/头平均。；基线：complete context（未折叠）；指标：注意力权重相对提升 (%)；结果：43/46 (93.5%) 提升；均值 9.87%，范围 -6.86%~+37.56%，中位数 9.9%；R²=0.97；p<0.001；law: contract +37.56%、climate: heat dome +30.44%、emotion: indifferent +25.83%。（§4.3 p.8–9；Fig.5 p.9）
- 设置：成本分析：Sculptor-M3-RL 在含大量无关信息的 benchmark 上测量平均上下文长度。；基线：Original context（未使用 Sculptor）；指标：平均上下文 token 数及下降百分比；结果：NeedleBench-M-RS 85.2K→20.3K (-76.2%)；PI-LLM 72.4K→8.0K (-89.0%)；MRCR 95.6K→20.0K (-79.1%)；Figure 6 图读数为平均下降 81.4%。作者论证只读搜索工具保留 KV cache 前缀，改写工具虽破坏前缀但上下文大幅缩短仍划算。（§4.4 p.9；Fig.6 p.9）

**作者明说的局限**：
- 作者自述：本文只研究长上下文场景，数学、代码等非长上下文场景留作 future work（§5 p.10）。
- 作者自述/表格可见：综合推理类 benchmark 收益有限——Sculptor-M3-RL 相对 baseline 在 LongBenchV2 仅 +1.5、FRAMES -0.6；Sculptor-M3 在 FRAMES 51.2 vs 65.2、LongBenchV2 29.2 vs 33.0，明显退化（Table 2 p.8；§4.2 p.8）。
- 作者自述：零样本收益依赖手工 benchmark-specific prompt；DeepSeek-V3 在 PI-LLM 上平均 -0.12，且在 4/1K、32/8K、256/64K 明显退化，说明并非普遍正收益（Table 1 p.7；§4.1 p.7）。
- 作者自述：训练数据来自 BABILong/GSM-Infinite 的成功轨迹，RL 依赖自研 13B M3 基座、128×H800 与 200 iterations；未讨论不同基座/数据规模的可迁移性（Appendix B p.16；Appendix E Table 4 p.20）。
- 评审补充：论文没有对“可逆性/恢复”做单独消融或失败率统计，也没有报告 restore_fragment 的使用频率与恢复失败场景（§2.2 p.3–4；Fig.3 p.6）。
- 评审补充：6 字符 fragment ID、20 次工具步、最多 50 条搜索结果等关键超参没有敏感性分析（§2.2 p.3–4；§4.2 p.8）。

**关联 Kiana 模块**：`kiana-compaction`、`kiana-session-core`、`kiana-session`、`kiana-tools`、`kiana-ext-api`、`kiana-agent-core`

**Kiana 当前状态**：Kiana 已有实现 fold/restore 所需的核心存储原语，但没有模型可调用的上下文管理工具。(1) kiana-session-core 有 append-only 的 context_edit 条目（target_id + replacement），projection 时同一 target 以最后一条 edit 为准，replacement=null 表示从模型上下文省略（project_context_entry 返回空 Vec）；target entry 的 id/parentId/顺序与 tool_call/tool_result 配对不变，新增的只是 context_edit 条目本身。所有 context_edit 写入都经 append_context_edit 校验（replacement.content 必须是字符串或数组，目标必须存在、在当前分支且可编辑）；现有写入方包括压缩前 tool-result prune（prune_tool_outputs）、溢出恢复省略、聚合 tool-result 预算，以及扩展在会话边界提交的 context_edit 草稿（SessionBoundaryDraft::ContextEdit 由 apply_boundary_drafts 落到 append_context_edit）。(2) kiana-compaction 的 pruning 是确定性、无 LLM 的原地内容替换，使用固定占位符（[Superseded by a newer read of this file] / [Uneventful result elided] / [Old tool result content cleared]），并设置 20k token 最小节省门槛以避免小改动破坏 prompt cache；这等价于“fold 到 marker”，但没有 fragment ID、没有按片段摘要、没有 restore。(3) 压缩摘要是按切点对整段历史做一次 LLM 摘要（complete_summarization / prepare_compaction），不是模型按 fragment 触发。(4) 内建工具只有 8 个（ToolName::ALL：read/bash/powershell/edit/write/grep/find/ls），没有 context/fragment/fold/restore/search 类模型工具；AgentToolExecute 只拿到 tool_call_id/params/signal/on_update，不持有 SessionManager，扩展上下文只暴露 ReadonlySessionManager，且 context_edit 草稿只在会话边界提交，因此新增模型可写上下文的工具需要新的注入路径。(5) 没有模型可调用的会话历史搜索；只有 TUI 用户侧的 alt-screen 搜索（find_alt_screen_search_matches）与会话选择器过滤（filter_and_sort_sessions）。(6) agent loop 支持单轮多步工具调用，工具结果以 ToolResult 追加到消息末尾；已有 turn/token/cost/wall-clock 预算（BudgetKind/BudgetConfig）与 loop guard（TurnToolCallLimit 100/1000），但没有论文式“每轮 20 次工具调用”上限。（证据：`crates/kiana-session-core/src/session_manager.rs:1203-1232；crates/kiana-session-core/src/session_manager.rs:3223；crates/kiana-session-core/src/session_manager.rs:3436；crates/kiana-session-core/src/session_manager.rs:5854；crates/kiana-compaction/src/pruning.rs:14-30；crates/kiana-compaction/src/pruning.rs:50-54；crates/kiana-compaction/src/pruning.rs:466；crates/kiana-compaction/src/pipeline.rs:400；crates/kiana-compaction/src/compaction.rs:1867；crates/kiana-compaction/src/compaction.rs:2360；crates/kiana-tools/src/index.rs:160-168；crates/kiana-agent-core/src/types.rs:377-417；crates/kiana-agent-core/src/types.rs:451-459；crates/kiana-agent-core/src/agent_loop.rs:895-896；crates/kiana-agent-core/src/agent_loop.rs:966-967；crates/kiana-agent-core/src/budget.rs:40；crates/kiana-agent-core/src/budget.rs:115；crates/kiana-agent-core/src/loop_guard.rs:23；crates/kiana-agent-core/src/loop_guard.rs:167；crates/kiana-ext-api/src/types.rs:224；crates/kiana-ext-api/src/events.rs:1536；crates/kiana-session/src/agent_session/boundary.rs:110-112；crates/kiana-tui/src/alt_screen_search.rs:472；crates/kiana-interactive/src/components/session_selector_search.rs:1422`）

**与 Kiana 问题的契合**：Kiana 的上下文管理目前是“外部策略决定”：压缩切点、保留窗口与 tool-result prune 都由确定性/固定规则触发，模型不能选择折叠、摘要或恢复某段历史；长会话中早期工具输出、错误尝试与已过期决策会持续占用上下文，这是 proactive interference 在 coding 会话中的对应现象。论文的 fold/restore/fragment/search 正好补上“模型主动管理工作记忆”这一层，且 Kiana 已有 context_edit 投影机制、占位符 prune 和 append-only 会话文件，落地不需要新的存储层。但 Kiana 的产品目标是行为级对齐 TS 参照实现，新增模型可见工具会改变工具声明与提示，必须作为显式产品决策/可选能力，而不能默认加入；同时论文证据来自长上下文检索 benchmark，不是 coding agent，收益需要在 Kiana 的真实 provider 请求上自证。

**可迁移**：
- 在 append_context_edit 之上实现模型可调用的 fold：用折叠占位符替换目标消息/工具结果内容（保留 entry id、parentId、顺序与 tool_call/tool_result 配对），而不是 replacement=null 省略消息；落地在 kiana-tools（工具定义/参数 schema）与 kiana-session（写后 refresh_finalized_context + EntryAppended 事件）；工具声明与结果中的协议 JSON 需遵守 Kiana 的 kiana-json 序列化约束。
- 实现 restore：以目标 entry 的原始消息内容再追加一次 context_edit（同一 target 后者覆盖前者），并在工具层维护 fragment→entry 的稳定映射；无需修改会话文件格式。
- fragment_context 的 Kiana 版本应复用 SessionEntry.id / 分支区间，而不是另造随机 6 字符 ID；只做只读区间解析，避免新增持久化状态。
- 增加只读的 search_context/get_search_detail：在 kiana-session 的 branch entries 上按 role 过滤做精确字符串匹配，返回匹配片段与字符窗口；结果作为 ToolResult 追加到请求末尾，正好符合论文“append at end”原则与 Kiana agent loop 的既有路径。
- 把论文的四条设计原则写成 Kiana 侧验收不变量：非破坏（entry/配对不变）、可逆（restore 能还原原文）、未调用工具时行为等同基线；这与 pruning.rs 的既有不变量一致，可直接扩成测试。
- 给 context 工具加预算与收益门槛：复用 BudgetController/LoopGuard，并沿用 pruning 的 20k token 最小节省门槛，避免模型频繁小改动导致 prompt cache 失效；论文的 20 次工具步只作为参考上限，需用 Kiana 自己的 coding 数据校准。
- 把“折叠降低干扰”当作待验证假设：在 Kiana 的真实 coding 任务上做 A/B（最终 provider 请求、token/成本、任务成功率），而不是直接采用论文的 PI-LLM/NeedleBench 数字。

**不适合迁移**：
- Dynamic context-aware GSPO、条件轨迹收集与增量损失分配：需要训练模型和自定义 RL 基础设施（自研 13B M3、BABILong/GSM-Infinite 轨迹、128×H800），Kiana 是推理侧 coding agent，不使用该训练路径。
- Sculptor-M3 的 13B 自研基座与训练配方：与 Kiana 依赖外部 provider 模型的产品形态无关，且论文未发布可复用代码。
- 6 字符 fragment ID、每轮 20 次工具调用、最多 50 条搜索结果等具体常数：论文没有敏感性分析，且与 Kiana 现有 budget/loop guard 的阈值体系可能冲突，不能照抄。
- benchmark-specific system prompt（PI-LLM 先 fragment 再 fold；NeedleBench 链式 search）：属于针对合成 benchmark 的提示过拟合，不应写入 Kiana 的通用系统提示。
- 把 summarize_fragment 做成独立的 LLM 工具：会与 kiana-compaction 已有的切点选择、保留窗口、摘要 prompt、fallback、PTL 重试、usage、取消与事务提交流水线重复，形成第二个 Context Compiler；应优先扩展现有 pipeline。
- 整体用 ACM 工具替换现有 compaction/pruning：会重复 Context Compiler，且论文只证明检索/干扰类 benchmark 的收益，coding agent 的收益未验证。
- 把 fold 实现为 replacement=null（从投影中省略消息）：这会改变模型可见消息数量，可能破坏 tool_call/tool_result 配对与恢复语义；论文的 fold 是保留存在的占位符。
- 把论文的“零样本即可提升”当作通用结论：论文自己显示统一 prompt 下工具选择次优、DeepSeek-V3 出现负收益，必须依赖模型能力与提示调优。

**证据与版本风险**：
- 论文是 arXiv 预印本（PDF 页眉 v2，2025-09-27），使用 ICLR 2026 模板但未见录用/同行评审信息；manifest 的 version 字段为“未标注版本（按提交包）”。
- PDF 中未找到 Sculptor 本体的代码/工件链接；工具行为细节（folded marker 文本、fragment 边界规则、restore 存储生命周期、summarize 的模型/计费/取消）只能依据正文与 Appendix F schema，属声明级证据，无法用源码核对。
- 论文 §2.1 声称工具是 deterministic/self-contained，但 §2.2 的 summarize_fragment 明确由 LLM 生成摘要（非确定性）；论文未解释该例外，也没有该工具的延迟/成本数据。
- 实验集中在合成式长上下文检索/干扰 benchmark（PI-LLM、NeedleBench、MRCR）以及 LongBenchV2/FRAMES；与 coding agent 的真实会话分布（多工具、长文件、错误重试）差距大，不能外推。
- 零样本结果依赖手工 benchmark-specific prompt；工具使用分析只取 50 个样本；DeepSeek-V3 在 PI-LLM 上总体 -0.12，说明收益随模型与上下文长度大幅波动。
- 注意力分析是 folded vs complete 的相关性测量，没有“fold vs 等长中性文本/等长无关内容”的对照消融；R²=0.97 是散点拟合，不等于 fold 的因果效应。
- RL 结果来自自研 13B M3 与特定训练数据，不能与 Kiana 使用的外部 provider 模型直接比较；论文也没有报告多次运行方差/置信区间。
- 可逆性与优雅降级是设计声明：没有 restore 使用率、恢复失败、信息丢失或缓存失效成本的实验测量；§4.4 只给出上下文长度下降，没有端到端延迟/费用数字。
- 源码包与 PDF 抽查一致（main.tex 未 include 02-relatedwork，PDF 将其作为 Appendix A；Table 1/2 数字与 §2.1/2.2/§5 文本一致），但未逐字 diff 全文。
- Kiana 侧的映射证据来自当前工作区源码检索；新增模型可写上下文工具需要新的注入路径（AgentTool 不持有 SessionManager，扩展只读），实际改造成本可能高于本条目估计。

#### arXiv-2510.04618

**标题**：Agentic Context Engineering: Evolving Contexts for Self-Improving Language Models

- **作者**：Qizheng Zhang, Changran Hu, Shubhangi Upasani, Boyuan Ma, Fenglu Hong, Vamsidhar Kamanuru, Jay Rainton, Chen Wu, Mengmeng Ji, Hanchen Li, Urmish Thakker, James Zou, Kunle Olukotun（Stanford / SambaNova / UC Berkeley；前两位等贡献）
- **年份 / 发表**：2026 / ICLR 2026（PDF 页眉为 'Published as a conference paper at ICLR 2026'；arXiv 类别 cs.LG）
- **arXiv / 版本**：`2510.04618` v3（PDF 页脚 arXiv:2510.04618v3 [cs.LG] 29 Mar 2026；manifest 记为「未标注版本（按提交包）」）
- **本地路径**：`reference_paper/arXiv-2510.04618.tar.gz`；PDF：`reference_paper/pdf/2510.04618.pdf`
- **分类**：动态上下文与多分支对话；**相关性**：**high**

**原始问题**：LLM agent 与领域推理依赖 context adaptation（改输入而非改权重），但现有方法有两类缺陷：(1) brevity bias——prompt 优化倾向收敛到简短通用的指令，牺牲领域启发式、工具使用规则和常见失败模式（§2.2, p.3）；(2) context collapse——让 LLM 整体重写不断增长的上下文时，模型会把上下文压缩成更短、信息更少的摘要。AppWorld 案例中上下文在第 60 步为 18,282 tokens、准确率 66.7，下一步骤降到 122 tokens、准确率 57.1，低于无适配基线 63.7（§2.2, p.3, Figure 2）。作者主张上下文应是持续累积、可细粒度维护的 structured playbook，而不是简洁摘要（§1, p.2）。

**方法**：ACE 把上下文表示为由 itemized bullets 组成的 evolving playbook。三个角色分工：Generator 产生 reasoning trajectory；Reflector 从成功/错误与执行反馈中提炼 insight，并对相关 bullet 打 helpful/harmful/neutral 标签（可多轮 refinement）；Curator 只输出新的 delta 条目（JSON operations），由非 LLM 的确定性逻辑合并进现有 playbook（§3, p.4；§3.1, p.5；Figure 4, p.5；Figure 10, p.28；Figure 11, p.29）。Bullet 带稳定 id 与 helpful/harmful 计数等 metadata；grow-and-refine 追加新 bullet、原地更新计数、用语义 embedding 去重，并按需或惰性剪枝（§3.1, p.5；§3.2, p.5）。框架同时支持 offline（system prompt 优化）与 online（测试时记忆）适配、multi-epoch 以及 offline warmup（§3, p.4；§4.6, p.9）。论文没有算法框或编号公式，机制以文字与附录 prompt 图给出。

**关键机制**：
- **Itemized bullet playbook + metadata**：上下文被拆成一条条 bullet，每条含 metadata（唯一 identifier、被标记 helpful/harmful 的计数）与 content（可复用策略、领域概念或常见失败模式）；Generator 在解题时指出哪些 bullet 有用或误导。（证据：`§3.1, p.5；bullet 格式示例 '[ctx-00263] helpful=1 harmful=0 ::' 见 Appendix Figure 11, p.29 与 Figure 14, p.32`，证据等级：source）
- **Generator / Reflector / Curator 三角色分工**：Generator 产生轨迹；Reflector 诊断成功与错误并提炼 lessons；Curator 把 lessons 综合成紧凑 delta entries。论文称这避免了让单个模型承担全部职责的瓶颈。（证据：`§3, p.4；Figure 4, p.5`，证据等级：source）
- **Incremental delta updates（局部增量更新）**：不重新生成完整上下文；Curator 只写新增 insight，变成一小组 candidate bullets，再由 lightweight、non-LLM 的确定性逻辑合并进 playbook。多个 delta 可并行合并，支持 batched adaptation。（证据：`§3, p.4；§3.1, p.5`，证据等级：source）
- **Curator JSON operations**：Curator 输出 ONLY JSON：{reasoning, operations:[{type:'ADD', section, content}]}；system 负责分配 bullet_id。论文附录只展示 ADD 操作，要求不重写整个 playbook、避免冗余。（证据：`Appendix Figure 11, p.29；Figure 14, p.32`，证据等级：source）
- **Per-bullet helpful/harmful 标签回流**：Reflector 接收当前 playbook 的 bullets，逐条给出 helpful/harmful/neutral 标签；Generator 的输出包含 bullet_ids，指出解答时实际使用了哪些条目。计数与标签随后用于更新条目 metadata。（证据：`§3.1, p.5；Reflector prompt 见 Figure 10, p.28 与 Figure 13, p.31；Generator 输出 bullet_ids 见 Figure 12, p.30`，证据等级：source）
- **Grow-and-refine（增长与整理）**：新 bullet 以新 id 追加，已有 bullet 原地更新（如计数 +1）；随后用语义 embedding 比较并剪除冗余；refinement 可在每个 delta 后主动执行，也可在超过 context window 时惰性执行。（证据：`§3.2, p.5`，证据等级：source）
- **Multi-epoch adaptation 与 offline warmup**：同一批 query 可多次回访以逐步强化 context；online 适配前可用 offline 适配初始化 playbook（AppWorld online 56.1 → 59.5）。（证据：`§3, p.4；§4.6, p.9, Table 3`，证据等级：source）
- **Sectioned playbook（示例中的固定分区）**：附录 prompt 示例把 playbook 分为 strategies_and_hard_rules、apis_to_use_for_specific_information、verification_checklist、formulas_and_calculations 等 section，Curator 的 operation 需指定 section。（证据：`Appendix Figure 11, p.29；Figure 14, p.32`，证据等级：source）

**实验与结果**：
- 设置：AppWorld agent benchmark（test-normal / test-challenge）；DeepSeek-V3.1-671B 同时充当 Generator/Reflector/Curator（non-thinking）；batch size 1，Reflector refinement ≤5 轮，offline 最多 5 epochs；同时测 offline 与 online 适配，以及无 GT label 的 offline/online。；基线：官方 ReAct（42.4）、ReAct+ICL（46.0）、ReAct+GEPA（46.4）、ReAct+DC(CU)（51.9）；指标：Task Goal Completion (TGC) 与 Scenario Goal Completion (SGC)，报告两者平均；结果：offline ACE 平均 59.4（+17.0 vs ReAct）；offline 无 GT 57.2（+14.8）；online ACE 59.5（+17.1 vs ReAct，+7.6 vs DC）。论文摘要的 '+10.6% on agents' 是相对基线的聚合口径，正文未给出可复算公式。（Table 1, p.7；§4.3, p.7）
- 设置：金融推理：FiNER（XBRL 139 类实体标注）与 Formula（数值推理）；DeepSeek-V3.1；offline 与 online；含/不含 GT label。；基线：Base LLM 69.1、ICL 69.6、MIPROv2 70.9、GEPA 72.5、DC(CU) 71.8（有 GT 的 offline/online 对应值）；指标：Accuracy（预测与 ground truth 精确匹配）；结果：offline ACE 81.9（+12.8 vs Base；FiNER 78.3，Formula 85.5）；offline 无 GT 77.1；online 有 GT 76.6（+7.5）；online 无 GT 72.9（+3.8），其中 FiNER 67.3（-3.4，低于 Base 70.7）。（Table 2, p.8；§4.4, p.8）
- 设置：AppWorld 消融：offline 分别去掉 Reflector/iterative refinement、multi-epoch；online 对比是否加 offline warmup。；基线：ReAct 42.4；w/o Reflector or multi-epoch 55.1；w/o multi-epoch 56.8；完整 ACE 59.4；online ACE 56.1 vs +offline warmup 59.5；指标：TGC/SGC 平均；结果：Reflector 单独约 +1.7（55.1→56.8，固定无 multi-epoch），multi-epoch 在保留 Reflector 时约 +2.6（56.8→59.4），两者合计 +4.3（55.1→59.4）；offline warmup 在 online 设置下 +3.4 平均点。（Table 3, p.9；§4.6, p.9）
- 设置：AppWorld offline 的 incremental context update 消融（仅 test-normal，DeepSeek-V3.1）。；基线：ReAct 63.7 TGC / 42.9 SGC；指标：TGC / SGC；结果：无增量更新 67.3 TGC / 46.4 SGC（+3.6 / +3.5）；有增量更新 76.2 TGC / 64.3 SGC（+12.5 / +21.4）。（Table 18, p.20；§A.5, p.20）
- 设置：适配成本与速度：offline AppWorld 对比 GEPA；online FiNER 对比 DC(CU)。另在 GPT-5.1/OpenAI API 上测 prompt caching。；基线：GEPA、DC(CU)；指标：Latency (s)、# Rollouts、Token Cost ($)；结果：AppWorld offline：ACE 9517 s / 357 rollouts vs GEPA 53898 s / 1434（-82.3% / -75.1%）；FiNER online：ACE 5503 s / $2.9 vs DC 65104 s / $17.7（-91.5% / -83.6%）。p.10 正文另称 GPT-5.1 上 91.8% 输入 token 命中缓存、计费输入成本 -82.6%（provider-specific）。（Table 4, p.10；§4.7, p.10）
- 设置：跨 backbone 泛化：算法与 prompt 不变，替换为 GPT-OSS-120B、GPT-5.1、Llama-3.3-70B-Instruct，在 AppWorld 与金融任务上重跑。；基线：各模型 Base/ReAct、GEPA、DC；指标：TGC/SGC/Accuracy；结果：论文称四类模型家族均一致提升，'often by 5 to 12 points'；并明确 Llama-3.3-70B 的增益较小，归因于较弱模型的 reflection 噪声更大。（§A.1, p.16–17；Tables 5–9）
- 设置：额外领域任务（StreamBench，offline）：DDXPlus 医疗推理、BIRD-SQL text-to-SQL；ACE 用 1000 个随机训练样本，GEPA 用同量训练样本加独立 validation set。；基线：Base LLM、GEPA；指标：Accuracy；BIRD-SQL 用 GPT-4o-mini 做 LLM-as-a-judge；结果：DDXPlus 90.2 vs Base 75.2（+15.0），GEPA 76.4（+1.2）；BIRD-SQL 平均 52.9 vs 47.8（+5.1），GEPA 52.2（+4.4）。（§A.2, p.17–18；Tables 10–11）
- 设置：Reflector 质量鲁棒性（FiNER offline）：替换弱/强 Reflector；每隔 X 步注入一次刻意有害的 reflection。；基线：Base LLM 70.7；无有害 reflection 78.3；指标：Accuracy；结果：GPT-OSS-120B Reflector 76.6、DeepSeek-V3.1 78.3、GPT-5.1 78.5；有害 reflection 每 1 步 66.7（-4.0），每 5 步 76.1，每 10/25/50/100 步 77.0/77.8/78.2/78.2。（§A.4, p.19–20；Tables 16–17）

**作者明说的局限**：
- 依赖足够强的 Reflector：若 Reflector 无法从轨迹或结果中提炼有效 insight，构造出的 context 会变噪声甚至有害；论文明确承认这一点（§5, p.10）。
- 缺少可靠反馈（GT label 或执行结果）时性能会退化：金融任务 online 无 GT 下 ACE FiNER 67.3，低于 Base 70.7；DC 同样退化（Table 2, p.8；§4.4, p.8）。
- 并非所有任务都需要丰富上下文：HotPotQA 之类更适合简洁高层指令，Game of 24 之类固定策略只需单条规则（§5, p.10）。
- 方法描述停留在概念层：论文没有算法伪代码或编号公式，确定性 merge 的具体规则、dedup 的 embedding 模型与阈值定义、除 ADD 以外的 operation 语义都未在正文给出。
- 主实验只用一个 backbone（DeepSeek-V3.1），且没有报告随机种子、重复次数或方差；跨模型结论放在附录且自认 Llama-3.3-70B 增益更小（§A.1, p.16）。

**关联 Kiana 模块**：`kiana-compaction`、`kiana-memory`、`kiana-session-core`、`kiana-resources`

**Kiana 当前状态**：Kiana 目前有两条上下文管理路径，但没有 ACE 式自演化 playbook。(1) kiana-compaction：自动压缩（overflow/threshold）与手动压缩的默认分支都经 run_default_compaction 调用 compact_with_structured_template，用固定七段模板（Objective/Details/Completed/Active/Blocked/Next/Files）让 LLM 重写旧历史，并与 previous_summary 做确定性合并（merge_prior_summaries 负责 carry forward、Details 去重、完成项移动）；旧的整体摘要 generate_summary/compact 仍保留，并由 kiana-coding-agent 的 sdk_exports 导出。另有 pruning 模块做无 LLM 的 tool-result 原地清理/占位符替换。这里已有‘结构化 section + 确定性合并’，但没有 bullet 级稳定 id、helpful/harmful 计数、按执行反馈的增量写入或 playbook 演化。(2) kiana-memory：跨会话持久记忆，MemoryEntry 带 id/name/description/mtype/body/revision/derived_from/source_key；两阶段抽取+整合以 ConsolidationOperation::Upsert/Remove 表达 add/replace/remove，WriteBatch 用 revision 做乐观并发，tombstone 处理删除；召回由 RecallSession 以 manifest + side query + 关键词/路径启发式（heuristic_select 按名称 4、路径/描述 2、路径片段 6、mtime 次序）选出，最终注入一条 <memory-context> user 消息。形态最接近 playbook bullets，但 metadata 没有 helpful/harmful 计数，召回不按历史使用效果排序，也没有 Generator 回传 bullet_ids 的闭环。默认 auto_extract=false，记忆抽取不是默认在线行为。(3) kiana-session-core：ContextEditEntry 支持按 target_id 替换或省略单条消息（append_context_edit），是持久化的局部 delta 原语。(4) kiana-resources：system prompt 已拆成命名 section（preamble/tools/rules/docs/addendum/project_context/skills/cwd），diff_system_prompt_sections 可生成增量 patch，但内容是静态构建，不能从执行反馈演化。在 crates/ 的 Rust 实现中 grep 'playbook|curator|reflector|helpful.*harmful' 无命中（已检索 crates/kiana-compaction/、crates/kiana-memory/、crates/kiana-session-core/、crates/kiana-session/、crates/kiana-resources/、crates/kiana-agent-core/），未找到 ACE 式角色分工、bullet 计数或自改进循环。需区分 docs 级命名与实现：docs/specs/01_KIANA_PRODUCT_SPEC.md:229 把 'Focus Resolver' 与 'Memory Curator' 列为 conversation cognition 概念，:245 将 Memory Curator 定义为消费 completed events 与 verified evidence、按 periodic/triggered 触发、只做 scoped memory update（不改宿主）并负责 provenance/conflict/expiration review 的规格角色；reports/architecture-audit/02-module-maturity-matrix.md:44 的 'Memory Manager & Curator' 是模块 09 的审计名称（对应 kiana-memory 的存储/召回/抽取/治理实现），同文件 :43 的 module-08 Focus Resolver 被判为 L1（不存在显式实现）。这些均属产品规格/审计层的规划与命名，与 ACE Curator 不同：ACE Curator 是 Generator–Reflector–Curator 三角色循环中的一步，把 Reflector 提炼的 lessons 转成 JSON delta operations（附录只展示 ADD），由非 LLM 的确定性逻辑合并进 playbook 并维护 bullet 级 helpful/harmful 计数；Kiana 的 Memory Curator 规格角色面向记忆治理，Rust 侧没有对应的独立组件或 delta 合并循环。证据行号与符号对应：pipeline.rs:282 = compact_with_structured_template；agent_session/compaction.rs:209 = run_default_compaction；structured_summary.rs:246 = merge_prior_summaries；compaction.rs:1984 = generate_summary；sdk_exports.rs:92 = 旧 compact/generate_summary 的 SDK 再导出；pruning.rs:466 = prune_tool_outputs；session_manager.rs:1214 = ContextEditEntry；session_manager.rs:5854 = append_context_edit；entry.rs:197 = MemoryEntry；extract.rs:131 = ConsolidationOperation；store.rs:155 = WriteBatch；recall.rs:504 = heuristic_select；config.rs:189 = auto_extract 默认 false；system_prompt.rs:45 = SystemPromptSections；system_prompt.rs:501 = diff_system_prompt_sections。（证据：`crates/kiana-compaction/src/pipeline.rs:282; crates/kiana-session/src/agent_session/compaction.rs:209; crates/kiana-compaction/src/structured_summary.rs:246; crates/kiana-compaction/src/compaction.rs:1984; crates/kiana-coding-agent/src/sdk_exports.rs:92; crates/kiana-compaction/src/pruning.rs:466; crates/kiana-session-core/src/session_manager.rs:1214; crates/kiana-session-core/src/session_manager.rs:5854; crates/kiana-memory/src/entry.rs:197; crates/kiana-memory/src/extract.rs:131; crates/kiana-memory/src/store.rs:155; crates/kiana-memory/src/recall.rs:504; crates/kiana-memory/src/config.rs:189; crates/kiana-resources/src/system_prompt.rs:45; crates/kiana-resources/src/system_prompt.rs:501`）

**与 Kiana 问题的契合**：部分吻合。Kiana 同样面对长会话上下文增长与压缩信息损失：memory 和 compaction 都在回答‘如何跨时间保留知识’，而且已有条目化结构（MemoryEntry、ContextEditEntry、SystemPromptSections）与确定性合并（merge_prior_summaries），与 ACE 的‘局部 delta + 条目’方向同构。但 Kiana 的产品目标是逐字对齐 TS 参照实现，压缩 prompt、会话文件形状、system prompt 字节都是冻结契约；ACE 要求额外的 Generator-Reflector-Curator 推理循环与基于执行反馈的在线写入，属于新增 runtime，默认启用会改变行为与成本。因此 ACE 更适合作为 kiana-memory/compaction 增量改进的设计证据，而不是替换 AgentSession 的上下文循环。

**可迁移**：
- Bullet 级 metadata（稳定 id + helpful/harmful 计数）用于 kiana-memory 召回排序：当前 recall.rs:504 的 heuristic_select 按名称/路径/描述的词项命中得分与 mtime、id 次序排序，没有‘这条记忆过去是否有帮助’的信号。可在不改变 topics/*.md frontmatter 契约的前提下，用会话内 sidecar 记录条目被引用后的执行结果；前提是先定义可观测的‘有帮助’信号（Kiana 现有代码中未找到，属于推断）。
- 把 Curator 式 delta operations 落到 kiana-memory 已有的 ConsolidationOperation（extract.rs:131）：Kiana 已有 Upsert/Remove、WriteBatch 的 revision 乐观并发（store.rs:155），以及带 target_id 的 Add/Replace/Remove/Patch/ReplaceIfUnchanged（store.rs:118、store.rs:143）。因此 ACE 的缺口不是‘局部 patch 原语’，而是：(a) 条目没有跨会话的 helpful/harmful 计数；(b) 没有把执行反馈自动转成 delta 写的纪律；(c) 没有多 delta 合并时的 grow-and-refine 去重/剪枝规则。迁移应只补这些缺口，而不是再引入一套操作类型。
- 在 compaction 中保留条目化经验：structured_summary 已能确定性合并旧/新摘要（structured_summary.rs:246），Details 已做大小写不敏感去重、完成项也有跨 section 移动规则。可在此基础上给条目加稳定 id，使跨次压缩能识别同一事项并累积其状态，而不必每次重新摘要；落点为 crates/kiana-compaction/src/pipeline.rs 与 crates/kiana-compaction/src/structured_summary.rs。Kiana 目前没有这种条目级身份，属于设计建议。
- 利用既有 ContextEditEntry（session_manager.rs:1214；append_context_edit:5854）做局部更新而不是重放整段摘要：ACE 的 localization 论证为这一方向提供外部证据，但 Kiana 已实现该原语，迁移价值在于把‘局部编辑 + 元数据’用于知识条目而非仅消息条目。
- 离线 playbook 作为受版本控制的人工审阅 addendum：kiana-resources 已有命名 section 与 diff（system_prompt.rs:45,501），可以把稳定的项目策略块作为 append_system_prompt/addendum 注入；这不是论文的自动演化，但符合 Kiana 的保真约束，且可被快照测试锁定。
- Grow-and-refine 的‘先累积、超限再整理’触发器可与 kiana-compaction 的 should_compact/阈值路径对照：ACE 主张不在每一步重写，只在需要时剪枝，这为 Kiana 把压缩触发从固定策略扩展到按条目价值剪枝提供了设计参考，但需保持既有触发语义不变。

**不适合迁移**：
- 整套 Generator/Reflector/Curator 运行时：它是第二个 agent 循环，会与 kiana-session 的 AgentSession、kiana-agent-core 的 Agent/agent_loop 职责重复；Kiana 主程序运行在 tokio LocalSet 上且含 rquickjs/!Send 会话状态，新增循环会破坏单线程模型与行为对齐。
- Offline adaptation（在训练集上多 epoch rollout、依赖 GT label、pass@1 评估）不适用于交互式 coding agent：没有 train/test split，每次 rollout 都发生在真实用户工作区，成本和副作用不可接受。
- 语义 embedding 去重/检索：需要新增模型依赖、额外推理调用与数据外发；Kiana memory 的条目身份来自 source_key 幂等键、同名匹配与 slug 分配（extract.rs 的 build_batch），content_digest 只用于 ReplaceIfUnchanged 的 TOCTOU 校验与 tombstone 正文指纹，召回是关键词启发式加 side query（recall.rs:504），Cargo 依赖已精确 pin 且不鼓励新增，隐私边界也不允许把记忆内容发给额外模型。
- 把长 playbook 放进 system prompt：kiana-resources/system_prompt.rs 是 TS 逐字移植，section 顺序、标签与文本有字节级契约和快照/差分测试；按 ACE 格式扩张或重排会直接破坏保真目标。
- ACE 在 AppWorld/FiNER/Formula/DDXPlus/BIRD-SQL 上的收益不能外推为 coding agent 的通用收益：论文没有仓库级代码编辑、工具链错误恢复或长会话软件工程任务，且主结果只用一个 backbone。
- helpful/harmful 计数写入会话消息或工具结果没有语义对应物：模型自评标签不是真值，若直接参与召回排序会形成反馈回路；论文也只把标签当作 Reflector 的输入，未证明其等同于真实效用。

**证据与版本风险**：
- Headline 数字口径不一致：摘要称 agents +10.6%、finance +8.6%，但未给聚合公式；§4.3 正文称 offline ACE 比 ICL/GEPA 高 12.3%/11.9%，而 Table 1 的平均差为 13.4/13.0 个百分点，test-normal TGC 差为 11.9/11.3，均不能复算出正文数字。应以表格数值为准，不引用 headline 百分比。
- 无种子、重复次数或标准差：所有表格看起来是单次运行结果，无法判断方差是否小于报告差异。
- Context collapse 是单一案例：仅给出 DC 在 AppWorld 第 60→61 步的一次从 18,282 到 122 tokens、66.7→57.1 的观察（§2.2, p.3），不是受控实验，不能据此量化一般方法的崩塌概率。
- 方法细节证据不足：正文无算法框、无编号公式；附录 prompt 图只展示 ADD 操作；确定性 merge 的实现、dedup 阈值定义（Table 20 只给 50/70/90% 结果）、有害/有益计数的更新规则均未在论文中给出。论文指向 github.com/ace-agent/ace，但该仓库不在本地参考库中，且本任务禁止联网，无法做源码级核验。
- 主结果 backbone 单一（DeepSeek-V3.1-671B）；跨模型结果在附录，且论文自述 Llama-3.3-70B 增益更小（p.16）。弱模型上的收益不能按主表数字类推。
- AppWorld leaderboard 对比（ACE 59.4 vs IBM CUGA 60.3）不是受控 baseline，论文自己在脚注中承认 CUGA 内部设计不同、不做直接比较（§4.3, p.8）；摘要却写成 'matches'，措辞需谨慎。
- 版本信息不一致：manifest.version 为「未标注版本（按提交包）」，而 PDF 明确是 arXiv:2510.04618v3（29 Mar 2026, ICLR 2026）。本次抽查了 PDF 与源码包 sections/*.tex 的主要章节与数字，未发现不一致；若后续引用请以 v3 为准。
- KV cache 91.8% 命中率来自 GPT-5.1/OpenAI API 的单次观测（p.10），是 provider-specific 现象，不能当作 ACE 的固有属性或通用成本收益。
- 论文中的 'sectioned playbook' 只出现在附录 prompt 示例，正文没有规范化的 schema；把 section 名当作稳定契约属于推断，不能直接映射到 Kiana 的 SystemPromptSections 而声称等价。

#### arXiv-2605.30785v1

**标题**：Learning Agent-Compatible Context Management for Long-Horizon Tasks

- **作者**：Lu Yi, Runlin Lei, Liuyi Yao, Yuexiang Xie, Yuyang Li, Wenhao Zhang, Zhewei Wei, Yaliang Li, Jian-Yun Nie
- **年份 / 发表**：2026 / arXiv preprint (cs.AI)，2026-05-29；源码使用 ACL 模板（acl.sty），未见正式会议/期刊信息
- **arXiv / 版本**：`2605.30785` v1
- **本地路径**：`reference_paper/arXiv-2605.30785v1.tar.gz`；PDF：`reference_paper/pdf/2605.30785.pdf`
- **分类**：动态上下文与多分支对话；**相关性**：**high**

**原始问题**：长程（long-horizon）LLM agent 的上下文随工具调用不断累积，导致 long-context degradation、约束遗忘、过早放弃与重复探索。已有上下文管理方法要么要求训练 agent 自身（对闭源 agent 不可行），要么使用固定的摘要/裁剪策略（对所有 agent 一视同仁），忽略了不同 agent 需要不同策略。论文要回答：能否在不训练 agent 本身的前提下，为每个 agent 发现其兼容的上下文管理策略。

**方法**：提出 AdaCoM：在 agent 之外引入一个可训练的外部 context manager（Qwen3-4B-Instruct），agent 保持 frozen。每个 agent step 之后，manager 读取完整上下文并按结构化 JSON 输出一组消息级修改操作（ids、role、justification、new_content），对运行上下文做删除、改写、合并或保持不变；随后 agent 在修改后的上下文上继续行动。manager 先用 SFT 学习输出格式，再用 GRPO 训练，奖励由最终答案的 outcome reward 与规则化 process rewards（超长惩罚、重复工具调用惩罚、格式惩罚、benchmark 正信号）组成，并使用两级归一化 advantage 与 PPO-style clipped surrogate。

**关键机制**：
- **外部 manager 与 frozen agent 解耦**：context management 由独立 LLM 在 agent 之外执行，底层 agent 的参数与策略不变；每步先由 agent 在 managed context 上行动，环境返回 observation 后与上一轮 managed context 拼接成 pre-management context，再由 manager 产出修改供下一步使用。（证据：`§3.1, p.3`，证据等级：source）
- **消息级灵活修改 action space**：manager 动作为 JSON 列表，每项包含 ids（一个或多个消息 ID）、role（SYSTEM/USER/ASSISTANT）、justification（展示给 agent 前会被删除）、new_content（空字符串表示删除，非空表示改写或合并）；未被任何操作命中的消息原样复制，空操作列表表示不修改上下文。（证据：`§3.1, p.3; Appendix H Table 9, p.18`，证据等级：source）
- **MDP 形式化与轨迹级 outcome reward**：把 manager 的学习建模为由 frozen agent 与环境诱导的 MDP：manager step t 的 prompt 为 P(c_t)，动作为 m_t，rollout 在 agent 给出最终答案或超过最大交互步数时终止；agent 最终答案的任务奖励作为轨迹级 outcome reward，确定性任务用 LLM judge 给二值分，开放式任务按 rubric 评分。（证据：`§3.2, p.3-4`，证据等级：source）
- **SFT warm-up 与 GRPO 训练**：先用 SFT 让 manager 学会输出格式（BrowseComp-Plus 的编辑轨迹由 GPT-5 生成，MCP-Bench-Wiki 由 Claude Opus 4.6 生成），再用 GRPO 优化；每个 query 采样 G=8 个 rollout，使用 PPO-style clipped surrogate，对 manager 生成的 token 计算 importance ratio。（证据：`§3.2, p.3-4; §4.1, p.5; Appendix A.2, p.11`，证据等级：source）
- **规则化 process rewards**：上下文超过长度限制时对产生超长上下文的 manager step 施加 token penalty；agent 连续两次发出工具名与参数都相同的调用时，对中间的 manager action 施加 redundant-action penalty；对 JSON 解析失败、不存在的消息 ID、缺失字段施加 format penalty；benchmark 提供中间信号时加入正奖励（gold-doc-found 0.6、key-doc-found 0.3）。（证据：`§3.2, p.4; Appendix A.2, p.11`，证据等级：source）
- **两级 advantage 归一化**：task-level advantage 为组内归一化的 outcome reward，step-level advantage 为组内所有 step 上归一化的 process reward；组合为 A_i,t = A^R_i + α A^Q_i,t（α=0.1），再在组内重新归一化。当 outcome 方差为 0 时 task-level 项消失，step-level 项提供唯一学习信号。（证据：`§3.2, p.4（公式未编号）；Appendix A.2, p.11`，证据等级：source）
- **Per-agent 压缩策略差异（观察结果）**：学到的 manager 对不同 agent 形成系统性不同的策略：GLM/Qwen 采用 tiered management（保留原始工具结果，偶尔批量压缩），DeepSeek/Kimi 采用 eager distillation（几乎每轮压缩）；post-management 平均上下文长度约为 DeepSeek 1.9K、Kimi 3.4K、Qwen 5.2K、GLM 7.0K tokens，与各自的 vanilla ReAct 表现排序一致。（证据：`§4.4, p.7; Figure 3, p.6`，证据等级：source）
- **Fidelity–Reliability Trade-off（作者解释）**：作者用 vanilla ReAct 表现作为 agent 能力代理，解释上述差异：强 agent 能利用更长的原始上下文，因此应晚压缩、轻压缩以保持 fidelity；弱 agent 超过某个有效上下文长度后额外原始内容反而有害，因此应更激进压缩以保持 reasoning reliability。该解释是观察性推断，论文未直接测量有效上下文长度。（证据：`§4.4, p.7`，证据等级：inference）
- **跨 agent 迁移与能力邻近性**：4 个已训练 manager 在 8 个目标 agent 上测试（4 个源 agent + GPT-OSS-20B、Gemini-2.5-Flash、Seed-1.6-Flash、GPT-4o-mini）；23/28 个跨 agent 组合相对 ReAct 正增益，28 个跨 agent 组合平均相对提升 22.1%；能力邻近（ReAct baseline 接近）是一阶预测因子，但 manager 修改风格与目标 agent 推理风格的兼容性会造成例外。（证据：`§5, p.7-8; Figure 4, p.8`，证据等级：source）

**实验与结果**：
- 设置：BrowseComp-Plus 主实验：4 个 frozen agent（Qwen3-Max、Kimi-K2-Instruct、GLM-4.5-Air、DeepSeek-V3），680/150 训练/测试划分，最多 35 次迭代；agent 只有 search 与 get_document 两个工具，Qwen3-Embed-8B 作为 retriever，GPT-4o (2024-11-20) 作为 judge；报告 mean@3。；基线：ReAct、SumAgent、MemAct、SumCoM（固定摘要的外部 manager，同训练流程）、AdaCoM w/o training（同 action space 但不 SFT/RL）；指标：mean@3 accuracy（三次独立运行平均）及相对 ReAct 的变化；结果：AdaCoM 平均 33.60%，ReAct 平均 24.17%，平均相对提升 39.0%；Qwen3-Max 27.78→36.67（+32.0%）、Kimi-K2-Instruct 18.56→36.20（+95.0%）、GLM-4.5-Air 32.56→35.33（+8.5%）、DeepSeek-V3 17.78→26.19（+47.3%）；AdaCoM w/o training 平均 22.01（-8.9%）。（Table 1, §4.2, p.5）
- 设置：同一 BrowseComp-Plus 设置，报告 pass@3（三次运行中至少一次正确）。；基线：ReAct、SumAgent、MemAct、SumCoM、AdaCoM w/o training；指标：pass@3 (%)；结果：AdaCoM 平均 48.92%，ReAct 平均 34.67%，相对提升 41.1%；Kimi 29.33→53.02（+80.8%），DeepSeek 26.67→39.97（+49.9%）。（Table 3, p.12（附录 C.1 讨论））
- 设置：MCP-Bench-Wiki deep research 基准（按 MCP-Bench 流程构建，150 个 held-out 任务，3 次运行，9 个 Wikipedia MCP 工具，Claude Opus 4.6 作为 judge）；因 deep research rollout 成本高，只评 Kimi-K2-Instruct 与 DeepSeek-V3 两个 agent。；基线：ReAct、AdaCoM w/o training、AdaCoM；指标：mean@3 rubric score，Overall = 0.4×TF + 0.4×IG + 0.2×PE；结果：Kimi 55.05→60.01（+9.0%），DeepSeek 47.51→58.09（+22.3%），平均 51.28→59.05（+15.2%）；AdaCoM w/o training 平均 46.09（-10.1%）。（Table 2, §4.2, p.6）
- 设置：Process reward 消融：对 DeepSeek-V3 与 Qwen3-Max 的 manager 分别设置 α=0（只用 outcome reward）与完整 AdaCoM，在 BrowseComp-Plus 上评测。；基线：AdaCoM w/o process reward（α=0） vs AdaCoM（α=0.1）；指标：mean@3 (%)；结果：DeepSeek-V3 26.19→24.38（去掉 process reward 后下降），Qwen3-Max 36.67→33.33；作者据此认为 process rewards 提供了稀疏最终答案奖励之外的中监督。（Table 5, §C.2, p.14）
- 设置：Cross-agent transfer：4 个源 agent（DeepSeek、Kimi、Qwen、GLM）各自训练一个 manager，在 8 个目标 agent（含 4 个 held-out：GPT-OSS-20B、Gemini-2.5-Flash、Seed-1.6-Flash、GPT-4o-mini）上评测；每个组合有 3 次运行。；基线：各目标 agent 的 ReAct 基线；指标：BrowseComp-Plus mean@3 及相对 ReAct 的变化；结果：23/28 个跨 agent 组合与全部 4 个 self-trained 组合为正增益；32 个组合平均相对提升 25.0%，28 个跨 agent 组合平均 22.1%；最大跨 agent 增益为 Kimi 使用 DeepSeek-trained manager 的 79.6%，接近其 self-trained 的 95.0%。（Figure 4, §5, p.7-8）
- 设置：策略与上下文长度分析：对 4 个 agent 各自配 self-trained AdaCoM，在 BrowseComp-Plus 测试集上统计每次修改后的上下文长度与轨迹结果分类。；基线：各 agent 的 ReAct 轨迹；指标：post-management 平均上下文 token 数；轨迹结果分布（Correct/Incorrect/Early give-up/Max iter. reached）；结果：平均上下文长度 DeepSeek 约 1.9K、Kimi 约 3.4K、Qwen 约 5.2K、GLM 约 7.0K tokens；AdaCoM 提升所有 backbone 的 correct 比例，并减少 Qwen/DeepSeek/GLM 的 Incorrect answer 与 Early give-up；Kimi 的 Max iter. reached 大幅下降，作者归因于减少重复探索（BrowseComp-Plus 测试集上 Kimi 平均 42.6% 的工具调用步骤是重复的）。（§4.3-§4.4, p.6-7; Figure 2-3, p.6）

**作者明说的局限**：
- 评测范围有限：只覆盖 web search（BrowseComp-Plus）与 deep research（MCP-Bench-Wiki）两类知识密集型任务，未评测 code agents、embodied agents、longform writing 等上下文结构不同的场景（Limitations, p.9）。
- MCP-Bench-Wiki 只评测 Kimi-K2-Instruct 与 DeepSeek-V3 两个 agent，作者承认该 benchmark 上的结论基于很小的 agent pool（Limitations, p.9）。
- manager 固定为 Qwen3-4B-Instruct，作者承认其容量可能不足以对很强 agent 做无损保留/压缩，GLM 增益较小可能部分来自容量错配；因计算约束未训练更大的 manager（Limitations, p.9）。
- 每个 agent step 都增加一次 manager inference，带来额外 token 成本与 wall-clock 延迟；论文未优化运行时效率（Limitations, p.9）。
- 修改较早的上下文会破坏 KV cache 复用，论文明确未针对 cache 保留优化（Limitations, p.9）。
- 论文未报告训练成本、总 token 消耗或与 ReAct 的等成本对比；39.0% 等增益不能直接换算成单位成本收益。
- 只在作者自建实验与 benchmark 上验证，未给出独立复现或跨实现的可迁移性证据。

**关联 Kiana 模块**：`kiana-compaction`、`kiana-agent-core`、`kiana-session-core`、`kiana-session`、`kiana-config`

**Kiana 当前状态**：现有实现中未找到按 agent step 运行的外部 LLM context manager、消息级 role 改写/合并、按 agent 能力自动选择压缩策略，也未找到 RL/GRPO 训练链路（已检索 crates/kiana-compaction/src、crates/kiana-agent-core/src、crates/kiana-session-core/src、crates/kiana-session/src，未发现 GRPO/reinforcement learning 或 context manager 相关实现）。Kiana 的上下文压缩是阈值触发、固定结构化模板的摘要：AgentSession 用模型 context_window 与 reserve_tokens 判断是否压缩（exceeds_compaction_threshold 见 crates/kiana-session/src/agent_session/request.rs:79，should_compact 调用在 93，定义见 crates/kiana-compaction/src/compaction.rs:1037），在请求前触发（agent_session/request.rs:343-344、442-444），并通过 summarization_request_auth 使用同一模型生成摘要（定义见 agent_session/compaction.rs:13，run_default_compaction 调用在 209-244）；摘要模板是固定的 Objective/Details/Completed/Active/Blocked/Next/Files（crates/kiana-compaction/src/structured_summary.rs:43，旧模板见 crates/kiana-compaction/src/compaction.rs:1563）。压缩前还会做确定性的 tool-result pruning（crates/kiana-compaction/src/pruning.rs:84、466），并有 no-op 缓存与 5 分钟冷却（crates/kiana-compaction/src/gate.rs:26、67）；树导航离开分支时另有固定格式的分支摘要（crates/kiana-compaction/src/branch_summarization.rs:536）。不过 Kiana 已有可复用的消息级投影编辑原语：SessionEntry 有稳定 id，ContextEditEntry 携带 target_id 与可空 replacement，append_context_edit 以 append-only 方式记录，project_context_entry 在模型投影时应用（crates/kiana-session-core/src/session_manager.rs:1214、5854、3223）；该原语目前由确定性 pruning、上下文溢出后的恢复省略（omit recovery attempt，定义见 agent_session/compaction.rs:903，调用点在 422）以及 boundary 草稿使用，未找到由 LLM manager 生成消息级修改的实现。agent loop 本身是 append-only 的上下文累积（crates/kiana-agent-core/src/agent_loop.rs:504；AgentContext 见 crates/kiana-agent-core/src/types.rs:484），并已有重复工具调用检测（crates/kiana-agent-core/src/loop_guard.rs:333）。（证据：`crates/kiana-compaction/src/compaction.rs:1037; crates/kiana-compaction/src/compaction.rs:1563; crates/kiana-compaction/src/structured_summary.rs:43; crates/kiana-compaction/src/branch_summarization.rs:536; crates/kiana-compaction/src/pruning.rs:84; crates/kiana-compaction/src/pruning.rs:466; crates/kiana-compaction/src/gate.rs:26; crates/kiana-compaction/src/gate.rs:67; crates/kiana-session-core/src/session_manager.rs:1214; crates/kiana-session-core/src/session_manager.rs:3223; crates/kiana-session-core/src/session_manager.rs:5854; crates/kiana-session/src/agent_session/request.rs:79; crates/kiana-session/src/agent_session/request.rs:93; crates/kiana-session/src/agent_session/request.rs:343-344; crates/kiana-session/src/agent_session/request.rs:442-444; crates/kiana-session/src/agent_session/compaction.rs:13; crates/kiana-session/src/agent_session/compaction.rs:209-244; crates/kiana-session/src/agent_session/compaction.rs:903; crates/kiana-agent-core/src/agent_loop.rs:504; crates/kiana-agent-core/src/types.rs:484; crates/kiana-agent-core/src/loop_guard.rs:333; crates/kiana-config/src/settings/compaction.rs:1`）

**与 Kiana 问题的契合**：问题层面高度相关：Kiana 是长会话 coding agent，工具输出与历史会持续累积，必须依赖 kiana-compaction 的摘要与 pruning 控制上下文；当前策略是固定模板摘要 + 确定性 tool-result pruning，按模型 context_window 阈值触发，没有根据 agent/模型的真实有效上下文能力调整压缩强度，也没有显式的任务状态消息。论文观察到的“强 agent 保留更多原始上下文、弱 agent 更激进压缩”与“固定 summarization 可能伤害强 agent（SumCoM 在 GLM 上退化）”对 Kiana 的阈值/模板设计有直接参考价值。但论文的核心贡献是训练一个外部 4B manager，Kiana 没有 RL 训练链路，且产品目标是行为级对齐 TS 参照实现，因此 fit 是机制层面的，不是代码层面的直接复刻。

**可迁移**：
- 在现有结构化摘要模板中增加显式的任务状态区块：论文 §4.3 p.7 观察到成功的 AdaCoM 轨迹会在用户任务消息之后维护一个 compact state message，记录任务要求、未解决约束、有用证据、当前线索、已排除候选与无效查询；落地位置是 crates/kiana-compaction/src/structured_summary.rs:43 的 STRUCTURED_SUMMARY_INSTRUCTIONS（以及 crates/kiana-compaction/src/compaction.rs:1563 的兼容模板），属于低风险、不改变会话格式的改进。
- 把 loop_guard 的重复工具调用检测接入压缩/摘要提示：crates/kiana-agent-core/src/loop_guard.rs:333 已计算 repeat_key 与连续/全局重复次数；可在触发压缩时把“重复调用/无效查询”作为摘要器的显式输入，要求其记录 prior attempts 并清理冗余工具结果。论文 §4.3 p.7 用 42.6% 的 Kimi 重复调用率说明这一收益，但论文是用训练惩罚实现，Kiana 只能做推理期提示复用（inference）。
- 按模型/agent 能力分档配置压缩策略：论文 §4.4 p.7 的 tiered vs eager distillation 可作为策略分档依据；Kiana 已支持 per-model 的 reserveTokens/keepRecentTokens override（crates/kiana-config/src/settings/compaction.rs:1-15 的解析顺序与 modelOverrides 文档），可先扩展现有配置语义而不是新增模块，并用 Kiana 自己的长任务评测验证分档是否有效。
- 复用 ContextEditEntry 的投影级编辑原语作为未来 manager 的 action 落点：crates/kiana-session-core/src/session_manager.rs:1214（target_id + replacement）、5854（append_context_edit）、3223（project_context_entry）已经能把“删除/替换某条消息”表达为 append-only 会话条目，且 crates/kiana-session-core/src/compaction_support.rs:79 提供多步提交事务；若未来引入 LLM manager，不需要新建一套上下文存储。
- 保持“接近有效上下文长度才触发、允许空修改”的调用策略：论文 §3.1 p.3 允许 empty action list，Limitations p.9 建议不必每步调用 manager；Kiana 已有阈值触发与 no-op 缓存/冷却（crates/kiana-compaction/src/gate.rs:26、67），可继续沿用以控制额外 LLM 调用成本。

**不适合迁移**：
- SFT + GRPO 训练 Qwen3-4B manager：需要 RL 训练基础设施、大规模 rollout 与 LLM judge；Kiana 没有训练链路，16 核/32 GB 的机器也无法复现。更重要的是这会引入 TS 参照实现之外的新行为，违反行为保真目标，不能作为产品默认路径。
- 在每个 agent step 都用外部 manager 重写完整上下文：Kiana 的 agent loop 是 append-only（crates/kiana-agent-core/src/agent_loop.rs:504），且改写较早上下文会破坏 prompt cache/KV（论文 Limitations p.9 自述）；每步增加一次 LLM 调用会显著增加延迟与 token 成本，与现有阈值触发 + gate/cooldown 的设计冲突。
- role 改写与多消息 merge：Kiana 的 ContextEditReplacement 只替换单个 entry 的 content，不修改 role，也不合并多条消息（crates/kiana-session-core/src/session_manager.rs:1203-1232）；任意 role 改写会破坏 assistant toolCall → toolResult 的配对和 provider 协议约束，需要先有 spec 与成对性校验，不能直接照搬论文的 role 字段。
- capability-proximity manager 复用：论文的迁移结论依赖一组已训练 manager 与各目标 agent 的 ReAct baseline（§5 p.7-8）；Kiana 没有这套训练/评测资产，也没有多 agent 池，无法把“按能力邻近复用 manager”作为产品机制。
- 把论文 benchmark 数字当作 Kiana 的预期收益：BrowseComp-Plus 与 MCP-Bench-Wiki 是 web search/deep research 任务，作者明确未评测 code agents（Limitations p.9）；39.0%、15.2%、95.0% 等数字不能外推到 coding agent 场景，也不能外推到不同模型组合。

**证据与版本风险**：
- 论文是 arXiv v1 预印本（2026-05-29），未标注正式 venue，未见同行评审或独立复现；所有实验结论来自作者自建实验。
- 主结果 Table 1 的平均提升 39.0% 是四个 frozen agent 的平均，单个 agent 差异很大（GLM 仅 +8.5%，Kimi +95.0%），不能作为通用收益。
- MCP-Bench-Wiki 只有 Kimi 与 DeepSeek 两个 agent（Limitations p.9），样本很小；该 benchmark 的结论证据强度低于 BrowseComp-Plus。
- Fidelity–Reliability Trade-off 是对已学策略的观察性解释（§4.4 p.7），论文没有直接测量有效上下文长度，也没有做控制变量实验；将其当作产品规则需要额外验证。
- manager 固定为 Qwen3-4B-Instruct，作者承认对强 agent 可能容量不足，GLM 增益较小可能部分来自容量错配（Limitations p.9）；换用其他 manager 或更大模型的结果未知。
- 论文中的两条核心公式（两级 advantage 与 PPO-style objective）在 PDF/源码中未编号（§3.2 p.4），本条目只能按节/页引用，无法给出 Eq. 编号。
- PDF 与 arXiv 源码包已核对：标题、章节结构、Table 1/3/5 的关键数值一致（源码 main.tex 与 PDF 文本），未发现版本差异；源码包解压到 /tmp 只读检查，未修改 reference_paper。
- 42.6% 的重复工具调用率是 BrowseComp-Plus 测试集上 Kimi 的统计（§4.3 p.7），不能外推到 Kiana 的工具使用模式或其它模型。
- 训练数据生成使用 GPT-5/Claude Opus 4.6，评测使用 GPT-4o/Claude Opus 4.6 作为 judge（§4.1 p.5; Appendix C），复现依赖闭源模型与 benchmark 细节，存在可复现性风险。
- Code availability 指向 anonymous.4open.science 链接（Appendix E p.16），本任务按约束未访问网络，未验证代码/数据是否可获取。

#### arXiv-2607.23809

**标题**：ACM: Agentic Context Management for Long Horizon Tasks

- **作者**：Xiaochuan Li, Ryan Ming, Meng Chu, Shuai Shao, Rong Jin, Chenyan Xiong
- **年份 / 发表**：2026 / arXiv preprint (cs.AI)；PDF 与源码使用 ACL 模板（acl.sty），未见正式录用/同行评审信息
- **arXiv / 版本**：`2607.23809` v1（PDF 首页标注 arXiv:2607.23809v1 [cs.AI], 2026-07-26；manifest.version 为「未标注版本（按提交包）」）
- **本地路径**：`reference_paper/arXiv-2607.23809.tar.gz`；PDF：`reference_paper/pdf/2607.23809.pdf`
- **分类**：动态上下文与多分支对话；**相关性**：**high**

**原始问题**：长程 agentic 任务（深度检索、仓库级编码）会产生冗长且含噪声的交互轨迹：长工具输出、失败尝试与重复观察混在模型推理中，即使名义上下文窗口达到百万 token，实际有效容量仍会被耗尽且决策质量下降。已有上下文压缩方法（固定阈值摘要、外部 monitor、KV cache 管理）会丢失原始信息，压缩时机由刚性启发式决定，与模型当前推理焦点不一致。

**方法**：ACM 给 agent 两个专用上下文管理工具：无参 manage_context 由 agent 主动调用，把「上次压缩边界以来、到本次调用消息之前」的消息交给 summarizer LLM 压缩为工作记忆摘要；原始消息不丢弃，落盘到外部存储并分配 summary_id，system prompt 与原始问题始终保留；query_memory(summary_id, query) 按 id 加载被压缩的原始消息，由 querier LLM 抽取与 query 相关的内容作为工具结果返回。压缩时机完全由 agent 决定。为让模型学会「何时压缩、何时不压缩」，论文设计 teacher-student 双约束数据生成：学生在无工具 H- 与有工具 H+ 两种条件下 rollout，teacher 在 H- 上注入 manage_context/query_memory 动作，在 H+ 上把过早或多余的压缩调用替换为搜索、读文档或提交答案；然后对学生轨迹做 on-policy distillation（teacher top-K=20 概率），并用 rejection sampling 与内容过滤保证数据质量。主实验以 Qwen3.5-9B 为 policy，在 BrowseComp-Plus、DeepSearchQA、SWE-Bench Verified 上对比 ReAct、ReSum、ACON、ACE 及两个前沿模型。

**关键机制**：
- **工作上下文状态模型：摘要边界 + 外部记忆映射**：交互历史记为 H_t = {s, (a_1,o_1), ..., (a_{t-1},o_{t-1})}，a_t 为推理内容加工具调用，o_t 为环境/工具响应。agent 调用 manage_context 后，被压缩区间由一条带 summary_id 的工作记忆摘要替代，system prompt 与原问题保留，摘要之后的新消息继续累积；被替换的原始消息保存在外部存储中，summary_id 是摘要与原始消息之间的键。query_memory 按该键取回原文，因此模型可见工作上下文与磁盘原始历史是两套状态。（证据：`§3 Formulation / ACM Agent, p.3-4；Figure 1, p.3`，证据等级：source）
- **agent 主动调用 manage_context 进行压缩**：工具无参数；系统自动选择压缩范围：自上一次 manage_context 调用（首次则自调查开始）到本次调用消息之前，不含本条调用；system prompt 与原问题始终保留。压缩由 summarizer LLM 生成摘要，工具结果以 [summary_id: N] 前缀返回。（证据：`§3, p.4；Appendix B.1, p.14；Appendix B.2 Tool: manage_context, p.15`，证据等级：source）
- **原始消息无损外置与 summary_id 映射**：被压缩区间的原始消息不是被删除，而是保存到 agent 的外部工作区/磁盘（summary_{summary_id}.json）；每个摘要分配唯一 id，将摘要映射到对应原始消息。论文把「压缩无损」定义为原始内容仍在外部存储、可随时回读。（证据：`§3, p.4；Appendix B.2 Tool: query_memory, p.15`，证据等级：source）
- **query_memory 按 id 检索原始消息**：agent 用 summary_id（来自 [summary_id: N] 前缀）与自然语言 query 调用 query_memory；系统加载该 id 对应的原始消息，querier LLM 接收 query 与这些原始消息，返回与 query 相关的信息作为工具结果。没有可用 summary_id 时工具描述明确要求不要调用。（证据：`§3, p.4；Appendix B.2 Tool: query_memory, p.15；Appendix B.4 recall prompt, p.18`，证据等级：source）
- **摘要内容契约：知识状态 + 思考 + 具体下一步**：summarizer prompt 要求输出单个 <memory> 块，含两段：Knowledge state（带 docid 引用的已确立事实、候选答案与支持/反对证据、已排除假设、开放子问题）与 Thoughts（最近推理链的精炼，以及压缩后要执行的具体下一步，如搜索词/取文档/记忆查询）。总长 ≤4096 tokens，保留 docid、实体名、日期、数字等标识符，不逐条罗列搜索查询。（证据：`Appendix B.3 Summarizer prompt, p.17`，证据等级：source）
- **检索结果契约：findings / dead ends / open questions**：query_memory 的 recall prompt 要求把内部推理放在 <think> 并剥离；输出紧凑 bullets，按 Relevant findings、Dead ends、Open / unresolved 三组（可省略空组）；每条 bullet 保留 docid、URL、数字、名字等原始标识符；没有相关内容时输出固定字符串 (nothing relevant under summary_id={id})。（证据：`Appendix B.4 query_memory recall prompt, p.18`，证据等级：source）
- **系统提示中的工具使用策略**：启用记忆工具的系统提示把 in-context 信息定义为短期记忆、被压缩段为长期记忆；说明 manage_context 的范围语义与 [summary_id: N] 前缀；要求若先前摘要与新搜索方向相关就调用 query_memory；强调调用 manage_context/query_memory 不会结束调查，之后应继续搜索，只有在有把握时才提交最终答案。（证据：`Appendix B.1 Agent system prompt — with memory tools, p.14`，证据等级：source）
- **teacher-student 双约束数据生成**：Phase 1：学生在无上下文工具（H-）与有工具（H+）两种条件各做 rollout。Phase 2：teacher 在 H- 上找最早可受益的 turn，注入带第一人称理由的 manage_context/query_memory 动作（Injection）；在 H+ 上找过早/不必要的压缩调用，替换为 commit、search 或 get_document（Refinement）；随后学生从被替换动作处 resume。（证据：`§4.1, p.5；Figure 2, p.4-5；Appendix B.5 teacher prompts, p.18-21`，证据等级：source）
- **on-policy distillation 目标（top-K teacher 概率）**：对每个学生 rollout 的 assistant token 位置，保留 teacher 的 top-K=20 候选 token 概率并在其上重归一化，最小化学生分布与 teacher 分布的交叉熵；system prompt、user 输入与 tool 输出 token 被 mask。公式在论文中未编号（equation*），Trainable 指该管理策略通过此目标学习。（证据：`§4.1, p.6（未编号公式）`，证据等级：source）
- **拒绝采样与答案泄漏内容过滤**：只保留学生在所有 trial 上均未成功的轨迹，确保学习 teacher 在真正困难问题上的行为；随后过滤 teacher 理由，禁止泄漏 reference answer A*：理由必须基于冗余查询、循环探索、证据充分等轨迹信号，不得出现目标答案；为稳定训练还从学生原始 rollout 重采样，类似 self-distillation。（证据：`§4.2, p.6`，证据等级：source）
- **探索多样性指标 pivot fraction**：用 Qwen3-Embedding-8B 嵌入相邻两步 search query (q_{t-1}, q_t) 并计算余弦相似度 s_t；当 s_t < τ 记为一次 pivot。运行 pivot 比例 f_t = (1/t) Σ_{i=1..t} 1[s_i < τ]，在 τ∈{0.3,0.4,0.5,0.6} 下报告。（证据：`Appendix C.2, Eq. (1), p.21`，证据等级：source）

**实验与结果**：
- 设置：Qwen3.5-9B policy；BrowseComp-Plus 680 训练 / 150 评测；DeepSearchQA 仅作 out-of-domain 评测（live web search）；SWE-Bench Verified 用 SWE-Gym 训练；每任务限制在 128K 上下文（baseline 描述）。对比 ReAct、Summary Agent（ReSum、ACON）、Memory Agent（ACE），以及 Qwen3.5-397B-A17B、Gemini3-Flash 两个前沿模型。；基线：ReAct；ReSum；ACON；ACE；Qwen3.5-397B-A17B；Gemini3-Flash；指标：Pass@1（accuracy）；平均每 episode 工具调用数 Tools；平均 peak token 数 Peak Tok.；结果：BrowseComp-Plus：ReAct 0.570/19.5/63k；ACM base 0.635/30.8/59k；ACM-Post-Trained 0.727/46.2/54k。DeepSearchQA：ReAct 0.367/47.4/46k；ACM base 0.405/88.7/42k；ACM-PT 0.425/58.8/41k。SWE-Bench Verified：ReAct 0.489/74.7/59k；ACM base 0.508/77.6/46k；ACM-PT 0.530/79.3/50k。论文报告的相对提升为 BCP +27%、DSQA +16%、SWE +8%（相对 ReAct；绝对点数 +15.7/+5.8/+4.1）。（Table 2, p.5；§5.2, p.6）
- 设置：Qwen3.5-9B 上的蒸馏消融：仅 GPT-5.5 distillation、仅 ACM 上下文管理数据、两者结合（+Both）。；基线：Qwen3.5-9B；+GPT5.5 Distill；+ACM；+Both；指标：Pass@1；平均工具调用数；平均 peak tokens；结果：BCP：0.635→0.623（+GPT5.5）、0.727（+ACM）、0.734（+Both）；DSQA：0.405→0.381、0.425、0.413；SWE：0.508→0.542、0.530、0.564。结论：仅蒸馏在 agentic search 上不如 ACM 数据，结合后在多数任务最佳（DSQA 除外）。（Table 3, p.7；§6.2, p.9）
- 设置：BrowseComp-Plus 上的 Pass@K 分析，K=4；把 Pass@4 当作能力边界、Pass^4 当作跨独立 trial 的一致性度量。；基线：ReAct；ACM Agent；ACM-Post-Trained（Epoch 1-3）；指标：pass@1、pass@4、pass^4；结果：图 5 的柱顶/折线数据标签（图读数，非表格值）给出 pass@4 / pass^4 / 平均 pass@1：ReAct = 73.5 / 34.1 / 57.0；ACM Agent = 78.8 / 44.0 / 63.5；ACM-Post-Trained Epoch 1/2/3 = 80.0 / 50.7 / 67.7、82.0 / 56.0 / 69.8、82.0 / 59.3 / 72.7。其中 pass@1（57.0 / 63.5 / 72.7）与 Table 2 的 BCP 列一致；其余 pass@4、pass^4 与 Epoch 1/2 的 pass@1 仅见于 Figure 5，引用时按图读数标注。正文称 pass@4 提升有限而 pass@1 与 pass^4 显著提升，说明收益主要在正确解的一致性。（§6.1, p.8-9；Figure 5, p.8）
- 设置：BrowseComp-Plus 上比较 ReAct 与 ACM 的输入 token 随 turn 的增长；灰色曲线为单条 ACM 轨迹，红点标出上下文管理调用，黄/蓝曲线为总体均值。；基线：ReAct；指标：输入 token 数 vs. turn；压缩调用发生位置；结果：ACM 呈锯齿状：压缩在达到上下文上限（图中 128K）之前由 agent 自身触发；ACM 上下文增长显著慢于 ReAct，使其能进行更多探索 turn。该图是行为观察，未给出统一数值增益。（§5.3, p.7；Figure 3, p.7）
- 设置：单条 5 约束多跳问题（BrowseComp-Plus qid 347）的 ACM-Post-Trained 成功轨迹分析。；基线：base model 在同一问题上的 4 次运行（报告 0/4 成功）；无压缩时将在约 turn 47 越过 128K；指标：turn 数、工具调用构成、raw vs. actual context 峰值；结果：83 turns；63×search、9×get_document、7×manage_context、5×query_memory；raw context 222K，actual peak 98K（约节省 124K，相对 128K base limit）；最终答对。属于单轨迹 case study，不是统计结果。（§6.3, p.9；Figure 6, p.8）
- 设置：探索多样性分析：Qwen3-Embedding-8B 计算相邻 search query 余弦相似度；τ∈{0.3,0.4,0.5,0.6}；横轴按每条轨迹总 token 预算归一化。；基线：ReAct；ACM Agent；ACM-Post-Trained；指标：running pivot fraction f_t（Eq. 1）；结果：正文称 ACM-Post-Trained 在所有四个阈值下平均 pivot fraction 最高；τ=0.6 时稳定在约 0.50-0.55，而 ACM 与 ReAct 约 0.45-0.50；ACM 与 ReAct 接近，说明仅提供记忆工具、不训练不会显著改变探索行为；轨迹间方差较大，但相对排序一致。（Appendix C.2-C.3, Eq. (1), p.21-22；Figure 7, p.23）
- 设置：模型规模边界研究：Qwen3-4B-thinking 在 BrowseComp-Plus（ReAct 框架）上的 rollout 统计，与 Qwen3.5-9B 对比。；基线：Qwen3.5-9B ReAct；指标：平均/最大 turn 数、平均 search 次数、accuracy、终止时 token 使用；结果：Qwen3-4B-thinking：2.0/2 turns、1.2 searches、3.4% accuracy；Qwen3.5-9B：19.4/46 turns、16.2 searches、57.3% accuracy。4B 在约 23K/131K token（约 18% 预算）时即提交答案，并自述还可以搜索，说明失败是长程规划能力不足，不是上下文压力；因此压缩/检索工具没有发挥作用的空间。（Appendix D, p.22-24；Table 4, p.22；Table 5, p.22；Figure 8, p.24）

**作者明说的局限**：
- 作者明说：ACM 预设基础模型具备较强的长程推理与工具使用能力；弱模型在少数 turn 内失败或幻觉，轨迹太短，压缩/检索无收益（Appendix D 的 Qwen3-4B-thinking 即为反例）。
- 作者明说：先前 context-compression baseline 未在这三个 benchmark 上评测过，作者自行重实现 ReSum/ACON/ACE，可能存在实现差异。
- 作者明确限定 ACM 是 per-question、单 episode 方法；不做跨任务/跨会话记忆积累（§2.2 与 §3 的 scope 描述）。
- 论文的「无损」仅指原始消息被外置保存；模型实际看到的是摘要或 querier LLM 的抽取结果，检索质量没有被单独度量，仍可能丢失或误读关键信息（推断，基于方法描述）。
- 最佳结果依赖 teacher-student on-policy distillation 与特定 Qwen 模型族；Base ACM（仅工具 + prompt）有提升但幅度较小，训练管线的成本与可复现性未量化（推断/作者未报告）。
- 额外 summarizer 与 querier LLM 调用的延迟、token 成本和失败处理没有单独报告；高工具调用频率也意味着更高推理成本（推断，Table 2 的 Tools 列显示 ACM-PT 调用数最高）。
- 仅评测 Qwen3.5-9B（及 4B case study）与三个 benchmark；前沿模型 GPT-5.5 在 ACM 框架下几乎不主动调用上下文管理工具（Figure 4），说明强模型上的迁移性存疑。
- 代码/数据/checkpoint 仅有 GitHub 链接声明，本文未验证仓库实现；本任务禁止联网，无法核对论文与代码的一致性。

**关联 Kiana 模块**：`kiana-compaction`、`kiana-session`、`kiana-core`、`kiana-tools`

**Kiana 当前状态**：Kiana 的上下文管理是外部启发式触发、非 agent 主动。kiana-compaction 的 should_compact 在 context_tokens + reserve_tokens > context_window 时判定需要压缩（默认 reserve_tokens=16384、keep_recent_tokens=20000）；AgentSession 在阈值路径和 overflow recovery 路径调用 run_auto_compaction。自动压缩前先做确定性 tool-result pruning，聚合预算超限时把旧 tool result 写到会话级 ArtifactStore，并以 artifact 占位符保留回读路径（落盘前做 secret redaction，0600/0700 权限，原子 rename）。内置工具只有 read/bash/powershell/edit/write/grep/find/ls 八个，现有实现中未找到 manage_context/query_memory 这类由模型主动调用的上下文管理工具。压缩后的模型投影由 build_context_entries 从最新 compaction 的 first_kept_entry_id 开始保留，压缩前的原始消息不再进入模型上下文；会话文件本身是 append-only 树，原始条目仍在磁盘上，但没有面向模型的 summary_id→raw messages 映射或按 id 查询原始消息的接口。检索过 crates/kiana-tools/src/index.rs、crates/kiana-compaction/src/{compaction,pruning,gate}.rs、crates/kiana-session/src/agent_session/、crates/kiana-core/src/{artifact_store,output_budget}.rs、crates/kiana-session-core/src/session_manager.rs。（证据：`crates/kiana-compaction/src/compaction.rs:1037；crates/kiana-compaction/src/compaction.rs:344；crates/kiana-compaction/src/pruning.rs:628；crates/kiana-compaction/src/gate.rs:26；crates/kiana-session/src/agent_session/compaction.rs:283；crates/kiana-session/src/agent_session/request.rs:231-232；crates/kiana-session/src/agent_session/request.rs:442-448；crates/kiana-session/src/agent_session/request.rs:257；crates/kiana-session/src/agent_session/compaction.rs:514-539；crates/kiana-session/src/agent_session/request.rs:270；crates/kiana-session/src/agent_session/mod.rs:682；crates/kiana-core/src/artifact_store.rs:99；crates/kiana-core/src/artifact_store.rs:174；crates/kiana-core/src/output_budget.rs:114；crates/kiana-tools/src/index.rs:136；crates/kiana-tools/src/index.rs:160；crates/kiana-session-core/src/session_manager.rs:1004；crates/kiana-session-core/src/session_manager.rs:3378`）

**与 Kiana 问题的契合**：高度相关。Kiana 已有成熟的压缩/摘要、tool-result pruning、session 级 artifact 落盘与 append-only 会话树，但压缩时机由阈值/overflow 外部决定，模型不能选择何时压缩；压缩后的原始消息虽然仍在会话文件中，模型却没有按 summary_id 检索原文的工具。这正是论文相对于 Summary Agent 的两个核心差异点（agent-initiated + lossless retrieval）。论文的 prompting-only ACM Base 在 BCP 上已超过 ReAct（0.635 vs 0.570），说明不训练也可能有收益；但收益依赖模型主动调用工具（GPT-5.5 几乎不调用），且 Kiana 需要行为保真与协议一致，落地应作为可选工具/实验特性，而不是直接替换现有 compaction 路径。

**可迁移**：
- 在 kiana-tools 增加模型可调用的无参 manage_context 工具：压缩自上次压缩边界以来的消息，保留 system prompt 与原始用户请求；复用 kiana-compaction 的摘要生成与 CompactionEntry 写入路径，返回 summary_id。落地位置：crates/kiana-tools/src/index.rs（工具注册）、crates/kiana-session/src/agent_session/compaction.rs（压缩编排）、crates/kiana-compaction/src/compaction.rs（摘要与切点）。
- 把被压缩区间的原始消息序列化为会话级 artifact，复用 crates/kiana-core/src/artifact_store.rs 的会话作用域、secret redaction、0600 权限、原子 rename 与跨压缩存活语义；用 summary_id 建立摘要到 artifact 的映射，使模型可以通过现有 read 工具或新工具回读完整原文。
- 增加 query_memory(summary_id, query) 工具：按 id 加载原始 artifact，限制可送入抽取 LLM 的窗口，用受限 prompt 返回结构化 bullets（Relevant findings / Dead ends / Open unresolved）；无命中时返回固定文本，避免模型臆造。可用 kiana-json 处理参数与结果序列化。
- 采用论文的摘要契约：Knowledge state（事实、候选、已排除假设、开放子问题）+ Thoughts（最近推理链 + 具体下一步），≤4096 tokens，保留路径/docid/数字等标识符；与 kiana-compaction/src/structured_summary.rs 的 Objective/Active/Next 段合并，避免新增平行摘要体系。
- 增加防过早压缩的护栏：自上次压缩以来的最小 token/turn 间隔、保留最近窗口、压缩后重新注入原始用户问题；复用 kiana-compaction/src/gate.rs 的 no-op 缓存与 5 分钟冷却，避免模型反复压缩或空压缩。
- 验收以真实 provider 请求为准：记录每次请求的峰值 input tokens、工具调用次数、跨重复运行的 Pass@1/一致性；为 artifact 写成功但 compaction entry 未落盘、entry 落盘但 artifact 失败等崩溃窗口编写恢复测试，并验证重复压缩/重复 query 不产生重复副作用。

**不适合迁移**：
- teacher-student 双约束数据生成与 on-policy distillation（§4）需要训练模型权重与 Qwen teacher；Kiana 不训练模型，不能把该管线当作运行时机制。
- benchmark-specific 工具与 prompt（search/get_document/open/execute_bash/str_replace_editor/submit_patch，Appendix B）以及 128K 上下文上限、per-question 终止语义属于论文评测环境，与 Kiana 的 coding-agent 工具集和会话生命周期不一致。
- 论文所谓 lossless 只指原始消息落盘；模型可见的摘要与 querier 抽取仍是 lossy。不能把 lossless 当作模型上下文保真的保证，也不应据此删除 Kiana 现有摘要/flush 逻辑。
- 把压缩时机完全交给前沿模型：Figure 4 显示 GPT-5.5 在 ACM 框架下几乎不调用 manage_context/query_memory；Kiana 主要使用强模型，未经训练或专门提示时 agent 可能不触发或错误触发压缩，不能直接假设论文收益。
- 论文的 27%/16%/8% 相对提升来自 Qwen3.5-9B 与三个特定 benchmark，不能外推为 Kiana 的产品性能收益，也不能作为重写 compaction 架构的唯一依据。

**证据与版本风险**：
- arXiv v1，未见同行评审或正式录用信息；结论应按 preprint 证据看待。
- 本任务禁止联网，未能检查作者 GitHub 仓库；论文之外的工具实现、消息序列化、错误处理、summarizer/querier 模型选择等细节无法用代码/测试证据核实。
- 论文报告「peak token 使用约降低 20%」，但 Table 2 中相对 ReAct 的 per-benchmark 降幅为 BCP 63k→54k（约 14.3%）、DSQA 46k→41k（约 10.9%）、SWE 59k→50k（约 15.3%）；只有 BCP 相对 ReSum（68k→54k，约 20.6%）接近 20%。该 20% 是近似/选择性表述，不能当作跨任务通用值。
- 「nearly matching open-source models that are 40× larger」只在 BrowseComp-Plus 成立（0.727 vs Qwen3.5-397B-A17B 0.653）；DeepSearchQA（0.425 vs 0.710）与 SWE-Bench Verified（0.530 vs 0.682）仍有很大差距。
- 27%/16%/8% 是相对提升；绝对点数分别约 +15.7/+5.8/+4.1。引用时必须注明口径，否则会夸大收益。
- ReSum/ACON/ACE 由作者自行重实现（作者在 Limitations 明说），且压缩阈值、summarizer prompt、slot schema 等细节未完整给出，baseline 强度存在不确定性。
- Pass@K 数值只以 Figure 5 的柱顶/折线数据标签形式给出（arXiv 源码包 figs/acm_vs_react_pass4_pass1.pdf 内含这些标签，非表格）；其中 ReAct/ACM Agent/ACM-PT Epoch 3 的 pass@1（57.0/63.5/72.7）与 Table 2 的 BCP 列一致，其余 pass@4、pass^4 与 Epoch 1/2 的 pass@1 仅为图读数，引用时不得与 Table 2 混同。
- case study（Figure 6）是单条成功轨迹，作者也给出 base model 0/4 的对比，但不能作为统计显著性证据。
- query_memory 的检索保真度没有单独指标；原始消息虽保存，但 querier LLM 的抽取可能遗漏或幻觉，论文未报告失败率/召回率。
- 所有实验基于 Qwen3.5-9B/4B 与 Qwen3.5-397B-A17B teacher，未验证 Claude/GPT 等 Kiana 常用模型；跨模型迁移性证据不足。
- 论文的拒绝采样与答案泄漏过滤只描述机制，未量化过滤效果或数据污染风险。
- 已对照 PDF 与 arXiv 源码包：Table 2/3 的数值、manage_context/query_memory 工具 schema、summarizer 与 recall prompt 文本一致，未发现实质性不一致；源码中核心蒸馏损失使用 equation*（无编号），只有 Appendix C 的 pivot fraction 公式 Eq. (1) 有编号。

#### arXiv-2608.17534v1

**标题**：ArborMem: Navigating Interaction States with Memory Forests

- **作者**：Zongwei Lv, Yuemeng Xu, Yilun Yao, Dingsiyi 等
- **年份 / 发表**：2026 / AAAI 2027（据 aaai2027.sty 与版权页推断；未找到正式录用信息）
- **arXiv / 版本**：`2608.17534` v1
- **本地路径**：`reference_paper/arXiv-2608.17534v1.tar.gz`；PDF：`reference_paper/pdf/2608.17534.pdf`
- **分类**：动态上下文与多分支对话；**相关性**：medium

**原始问题**：现有长期记忆系统把记忆访问当作“检索相关历史信息”，没有先判断当前轮恢复的是哪一条既有交互轨迹。长对话会交错多个任务、人物和计划，这些轨迹可能共享实体或语义相近但结构上不同，按相关性检索会把它们混在一起。LongMemEval、LoCoMo、BEAM 100K 等基准覆盖事实、时序、多跳和知识更新，但没有把分支交错、延迟恢复、平行议程混淆作为受控诊断维度。

**方法**：ArborMem 把长对话表示为可导航的交互状态森林 F 与可复用证据库 M（Eq.1）：每个节点由一次已提交的 user-assistant 交互创建，parent 边表示状态延续，root-to-node 路径是一条局部连贯轨迹；多个根允许中断后恢复的平行轨迹。每轮先做状态定位：显式延续/时间回退线索走快速路径；其余输入从语义（FAISS）、关键词/实体、主题锚点三路构造候选集，用包含 topic key、path summary、node summary、entities 的分支感知 cross-encoder 重排，并按 Eq.2 与关键词、recency、topic 调整相加；最高分严格大于 τ 才选为父状态，否则新建根（Eq.3）。随后沿 root→p_t 恢复分支局部轨迹，超预算时旧前缀摘要化、保留最近原始轮（实验配置为 4 个节点、16,384 tokens），再在剩余预算内补充跨分支的原子事实与结构化记录（Eq.4），生成回答（Eq.5）。生成后提交：挂到父节点或新建根，更新 path summary、索引、active-state 指针，并用后置抽取器写入原子事实/结构化记录（带 provenance 与 revision，可标记 superseded）；本轮写入的信息下一轮才可读（Eq.6，causal boundary）。作者同时提出 BranchMemEval 受控诊断基准。

**关键机制**：
- **交互状态森林 + 可复用证据库的双层状态**：F_t 的每个节点存原始交互、node summary、path summary、实体/关键词、向量和 parent/root/depth/global sequence position；parent 边编码 discourse continuity 而非 semantic relevance，语义相近的交互可以属于不同局部轨迹。M_t 独立保存可跨轨迹复用的原子事实与结构化记录，每条带 provenance 与 revision metadata，可追溯来源、过滤或降权过期信息。（证据：`§Navigable Memory Forest, p.2-3, Eq.(1); §ArborMem/Memory State, p.3-4`，证据等级：source）
- **优先级级联 + 混合候选 + 分支感知重排的状态定位**：显式 continuation cue 直接挂到 active state；显式 temporal-return cue 通过全局交互时间线解析；其余输入构造候选集 C_t：FAISS 语义召回最多 20 个交互状态节点、关键词/实体索引、检测到 topic anchor 时每个 anchor 再加最多 12 个节点。候选用 topic key、path summary、node summary、entities 组成的分支感知表示交给 cross-encoder 重排；实现分数为 s_t(v)=s_ce+s_key+s_rec+s_topic（Eq.2），其中关键词/实体首次有效重叠 +1.0、后续每次 +0.5、出现在超过 40% 节点中的词忽略，recency 上限 1.0，topic 匹配高于 0.5 时加 8.0×score、否则 −6.0。最大分严格大于 τ=8.0 才选为父状态 p_t，否则新建 root（Eq.3）。（证据：`§ArborMem/State Localization, p.4, Eqs.(2)-(3); Appendix Table 5, p.11`，证据等级：source）
- **分支局部上下文组装：旧前缀摘要 + 最近原始尾部**：定位到 p_t 后取 root→p_t 路径作为 branch-local trajectory；路径在 branch budget 内则原始轮全放，超预算则旧节点用 summary 表示、最近 4 个交互状态节点保留原始 user-assistant turns；实验配置 branch budget 上限 16,384 tokens。跨分支补充的原子事实与结构化记录独立追加，不替换选中的轨迹作为主对话上下文。（证据：`§ArborMem/Context Assembly and Generation, p.4, Eq.(4); Appendix Table 5, p.11`，证据等级：source）
- **带 provenance/revision 的可复用证据与 supersede 语义**：证据库区分 atomic facts（偏好、标识、日期、项目细节等紧凑信息）与 structured records（assistant 生成的 artifacts、events、mutable state entries）。每条保留来源与 revision metadata；新抽取事实或可变状态命中已有属性时做 revision check，决定新旧记录共存还是把旧值标记为 superseded。superseded 记录仍可追溯，但后续检索可以过滤或降权。（证据：`§ArborMem/Memory State, p.3-4; §ArborMem/Online Memory Commit, p.4; Appendix Memory Commit, p.10`，证据等级：source）
- **生成后提交与因果读写边界**：所有抽取和记忆更新都发生在生成 a_t 之后；a_t 只依赖上一条已提交状态 S_{t-1}，从 (u_t,a_t) 抽取的信息到 t+1 才可读。提交时若 p_t 存在则新节点挂为其子节点，否则新建 root；同时更新 path summaries、语义/关键词索引、结构元数据和 active-state 指针。（证据：`§ArborMem/Online Memory Commit, p.4, Eq.(6); Appendix Online Execution, p.10`，证据等级：source）
- **BranchMemEval 受控诊断基准**：33 个 session、100 个对话内问题、1,442 个非问题交互；每个 session 交错 3-4 条主题分支，共 42-52 轮（平均 46.73）。程序化 planner 先固定 branch 结构、事实槽、状态更新、assistant artifacts、干扰项、问题位置、gold answer 与 confounder，再由语言模型只把非问题轮 verbalize 成自然对话。五个维度：B1 backjump、B2 state update、B3 assistant artifacts、B4 cross-branch bridging、B5 twin threads；每题配一个结构合理的 confounder，规则化 token-boundary 评分把“答成 confounder”单独判为 trajectory confusion。（证据：`§BranchMemEval, p.4-5; Appendix BranchMemEval Construction, p.10-11, Tables 6-8`，证据等级：source）

**实验与结果**：
- 设置：四个基准：LongMemEval（500 题）、LoCoMo（Categories 1-4，1,540 题，排除 Category 5）、BEAM 100K（20 段对话、400 题、约 100K token 历史）、BranchMemEval（33 sessions/100 题）。主实验统一使用 Qwen3-30B-A3B-Instruct-2507 作为回答与记忆操作模型，BGE-M3 做 embedding、BGE-Reranker-v2-M3 做 reranking，回答时证据预算约 32K token（上限 30,968）。；基线：八种基线：Full-context、Recent、BM25、Session Summary、Graphiti、A-MEM、Mem0、LiCoMemory；每个基准的最强基线不同（LongMemEval/BEAM/BranchMemEval 为 Mem0，LoCoMo 为 BM25）。；指标：answer accuracy (%)，按各基准自己的评测协议（LongMemEval 本地 correctness judge；LoCoMo/BEAM 使用基准专用 scoring；BranchMemEval 规则化归一化 token-boundary 匹配）。；结果：ArborMem 在四个基准均为最高：LongMemEval 68.40（Mem0 59.40，+9.00）；LoCoMo 53.15（BM25 42.84，+10.31）；BEAM 100K 49.75（Mem0 46.39，+3.36）；BranchMemEval 81.00（Mem0 76.00，+5.00）。BranchMemEval 上 Full-context 为 66.00，ArborMem 高 15.00 分。（§Experiments/Main Results, Table 1, p.6）
- 设置：固定 50 题 LongMemEval 子集（seed 42），Qwen3-30B-A3B-Instruct-2507，回答时证据预算 256/512/1K/2K/4K/8K/16K/32K token；所有方法先摄入完整历史，只改变暴露给回答模型的证据量，外部记忆方法最多可用两倍目标预算做中间预过滤。；基线：同 Table 1 的八种基线，分为 context-and-retrieval 与 memory systems 两组。；指标：answer accuracy (%)，同一 50 题子集上的预算曲线。；结果：ArborMem 在 8 个预算中的 6 个取得最佳、32K 与 Graphiti 并列最佳（76.0）；2K 时 Mem0 72.0 高于 ArborMem 68.0。强约束区间优势最大：256 token 时 64.0 vs Mem0 38.0（+26），512 时 74.0 vs 50.0（+24），1K 时 74.0 vs Mem0 58.0（+16）。（§Experiments/Read-Budget Analysis, Table 2, p.6; Appendix Table 10, p.13）
- 设置：固定 50 题 LongMemEval 子集，共 12,394 个摄入轮次（平均 247.88 轮/case）；ArborMem、Mem0、A-MEM 均使用同一本地推理服务、Qwen3-4B-Instruct-2507、顺序执行、4K 记忆操作预算与 2K 回答证据预算。；基线：Mem0、A-MEM。；指标：Ingest/Turn、Query Prep.、TTFT、Full Query、Total Time、Case Throughput（q/h）。；结果：ArborMem 摄入 1.363 s/turn，低于 Mem0 1.543 与 A-MEM 3.091；完整查询 0.451 s，低于 0.5 s，但高于 Mem0 0.268 与 A-MEM 0.236；总吞吐 10.45 q/h，高于 Mem0 9.39 与 A-MEM 4.69。（§Experiments/Efficiency and Latency, Table 3, p.7; Appendix Table 10, p.13）
- 设置：固定 50 题 LongMemEval 子集，完整历史摄入、32K 回答证据预算；分别在 Qwen3-30B-A3B-Instruct-2507 与 Qwen3-4B-Instruct-2507 两个设置下做组件消融，两个设置使用不同的自动 judge，只能各自列内比较。；基线：参考配置（完整 ArborMem）对五个单组件移除变体：w/o state localization、w/o keyword/entity routing、w/o atomic-fact retrieval、w/o structured extraction、w/o structured evidence。；指标：answer accuracy (%)，括号内为相对参考配置的下降。；结果：30B 参考 82.0，去掉 state localization 降至 70.0（−14.6%）；去掉 atomic-fact retrieval 62.0（−24.4%）；去掉 structured extraction 68.0（−17.1%）；去掉 structured evidence 68.0（−17.1%）；去掉 keyword/entity routing 74.0（−9.8%）。4B 参考 48.0，对应为 46.0（−4.2%）、42.0（−12.5%）、40.0（−16.7%）、44.0（−8.3%）、44.0（−8.3%）。（§Experiments/Component Ablations, Table 4, p.7; Appendix Component Ablations, p.13）

**作者明说的局限**：
- 作者明确承认：系统依赖可靠的抽取、摘要、检索、更新与 revision；错误、过期或冲突的记忆可能持续存在，更丰富的记忆构建会带来额外写时成本（§Discussion/Limitations of current memory systems, p.7-8）。
- 现有基准主要是在固定历史上回答问题，未充分覆盖开放式交互、用户主动要求删除、以及错误记忆更新的累积影响；作者建议未来评估 localization reliability、revision quality、uncertainty 与 long-term error propagation（§Discussion, p.7-8）。
- single-parent forest 对歧义或多意图轮次只能选择一个状态；路由错误可能传播到后续记忆更新（§Discussion/Conversational state and forest structure, p.7）。
- Eq.4 中的 supplemental raw turns 通道在全部报告实验中预算为 0，其贡献未被测量（Appendix Table 5, p.11）。
- 查询延迟高于 Mem0/A-MEM（0.451 s vs 0.268/0.236 s），作者归因于额外的状态定位与分支重建（§Efficiency and Latency, Table 3, p.7）。
- BranchMemEval 是受控合成基准，主要验证轨迹定位而非开放环境；作者也指出需要进一步研究定位可靠性与长期错误传播（§Discussion, p.8）。

**关联 Kiana 模块**：`kiana-session-core`、`kiana-compaction`、`kiana-memory`、`kiana-session`

**Kiana 当前状态**：Kiana 已有树形会话与分支摘要，但没有 ArborMem 的自动交互状态定位与跨分支证据库。kiana-session-core 把会话存成带 id/parentId 的条目树，leaf 指针标记当前分支（crates/kiana-session-core/src/lib.rs:9-10）；SessionManager 在内存维护 by_id 与 leaf（lib.rs:42），提供 get_tree（session_manager.rs:6278）、get_branch（:6019）、branch/branch_with_summary（:6410/:6436）。投影时 build_session_path 沿 parentId 从 leaf 回溯到 root（:2786），build_context_entries 按最近 compaction 的 firstKeptEntryId 裁剪（:3378），build_session_projection 生成最终 LLM 消息（:3436）。分支切换由用户/扩展显式触发 navigate_tree（crates/kiana-session/src/agent_session/navigation.rs:24），不是每轮自动路由。kiana-compaction 在离开分支时用 collect_entries_for_branch_summary 收集旧 leaf 到共同祖先的条目（crates/kiana-compaction/src/branch_summarization.rs:184），prepare_branch_entries 从新到旧装 token 预算（:418），generate_branch_summary 生成摘要（:536）；普通压缩保留 keep_recent_tokens（crates/kiana-compaction/src/compaction.rs:319-333）。kiana-memory 是跨会话条目库：MemoryEntry 有 revision、derived_from、source_key（crates/kiana-memory/src/entry.rs:197-216），召回由 MemorySelector（模型 side query，失败回退关键词/路径启发式）选择、默认最多 5 条（crates/kiana-memory/src/config.rs:43、recall.rs:210），kiana-session 每轮最多注入 0/1 条 <memory-context>（crates/kiana-session/src/agent_session/run.rs:355-372）。在 crates/kiana-memory/src、kiana-session/src、kiana-session-core/src、kiana-compaction/src 检索 faiss/embedding/bm25/rerank/cross-encoder/state localization/branch routing/topic key 零命中：现有实现中没有语义/词法/主题路由的候选集与分支感知重排，也没有每轮自动选择恢复分支的机制。（证据：`crates/kiana-session-core/src/lib.rs:9; crates/kiana-session-core/src/lib.rs:42; crates/kiana-session-core/src/session_manager.rs:2683; crates/kiana-session-core/src/session_manager.rs:2786; crates/kiana-session-core/src/session_manager.rs:3378; crates/kiana-session-core/src/session_manager.rs:3436; crates/kiana-session-core/src/session_manager.rs:6019; crates/kiana-session-core/src/session_manager.rs:6278; crates/kiana-session-core/src/session_manager.rs:6410; crates/kiana-session-core/src/session_manager.rs:6436; crates/kiana-session/src/agent_session/navigation.rs:24; crates/kiana-compaction/src/branch_summarization.rs:184; crates/kiana-compaction/src/branch_summarization.rs:418; crates/kiana-compaction/src/branch_summarization.rs:536; crates/kiana-compaction/src/compaction.rs:319; crates/kiana-memory/src/entry.rs:197; crates/kiana-memory/src/entry.rs:209; crates/kiana-memory/src/config.rs:43; crates/kiana-memory/src/recall.rs:210; crates/kiana-session/src/agent_session/run.rs:355`）

**与 Kiana 问题的契合**：部分吻合。真实问题是长会话中用户会在多个任务线索间切换并回到旧线索，纯相关性检索会把结构上不同的轨迹混在一起。Kiana 已有树形会话和 leaf 指针，但恢复哪条分支完全由用户显式 navigate_tree 决定；跨会话 kiana-memory 召回按相关性选条目，不知道条目属于哪条轨迹。ArborMem 的“先定位状态、再取证据”正好对应这个缺口。但 Kiana 是行为级对齐 TypeScript 参照实现的 coding agent，自动路由会改变会话语义与落盘/协议行为；coding 会话通常由工具调用链维持连续性，交错多任务不如个人助理常见。因此适合作为 ADR 级候选与评测方法参考，不适合直接移植。

**可迁移**：
- 把“状态定位”作为召回前置步骤：不必引入向量栈，可先用 Kiana 已有的树结构、label、parent/leaf、最近活动时间和 kiana-memory 的 name/description 做确定性路由，判断当前用户轮是继续当前 leaf 还是恢复某个旧分支，再决定注入哪段 branch-local 上下文与哪些跨会话记忆；落点 kiana-session 的每轮 recall 路径（crates/kiana-session/src/agent_session/run.rs:345-372）与 kiana-memory 的 selector（crates/kiana-memory/src/recall.rs:210），需先写 ADR 并保持默认关闭。
- 分支局部上下文的预算策略：旧前缀用摘要、最近 N 个节点保留原始 turn（论文实验为 4 个节点、16,384 tokens）。Kiana 的 build_session_path/build_context_entries（crates/kiana-session-core/src/session_manager.rs:2786/:3378）与 prepare_branch_entries（crates/kiana-compaction/src/branch_summarization.rs:418）已分别实现两半；可把“恢复分支时最近原始尾部”的预算做成显式设置并补测试。
- 可复用证据层与轨迹层分离、带 provenance/revision/superseded：kiana-memory 的 MemoryEntry 已有 revision、derived_from、source_key（crates/kiana-memory/src/entry.rs:197-216），可扩展 superseded_by/valid_from 等 frontmatter 并在召回时过滤过期值；落点 kiana-memory 的 entry/store/recall，写盘仍必须走 kiana-json。
- 因果读写边界作为验收不变量：自动抽取写入的记忆在当轮不可读、下一轮才可读。Kiana 的 FileExtractionStore 已有 watermark/lease（crates/kiana-memory/src/extract.rs:260-302），可补跨轮可见性测试；该不变量成本低且能防重复副作用。
- BranchMemEval 的诊断方法：借用 B1 backjump、B2 state update、B3 assistant artifacts、B5 twin threads 与 confounder 评分，在 kiana-evals 中构造基于真实 session tree 的用例，验证 navigate_tree + compaction 后不会答成平行分支的值；这是评测扩展，不改变运行时。

**不适合迁移**：
- FAISS + BGE-M3 + BGE-Reranker-v2-M3 的每轮语义/关键词/主题三路召回与 cross-encoder 重排栈：Kiana 没有 embedding/rerank 基础设施，引入会新增模型下载、网络依赖、显存/内存与每轮延迟，并违反依赖精确 pin 与本地单进程工具的约束。
- 把自动状态定位直接写进会话格式：Kiana 的 JSONL 条目树、parentId、leaf 与 branch summary 是与 TS 参照实现逐字节对齐的契约（crates/kiana-session-core/src/lib.rs:9-10）；再引入 ArborMem 的状态节点/root 会形成第二套树与第二套投影，破坏兼容性。
- 论文的分数与超参数：τ=8.0、topic 8.0×/−6.0、关键词 1.0/0.5、recency ≤1.0 都是针对 BGE-Reranker-v2-M3 分数尺度校准的；没有同一 reranker 时这些数字没有可迁移含义。
- 面向个人助理的 atomic-fact / assistant-artifact / event / state-slot 抽取 prompt 与 schema：它们针对偏好、旅行、事件、可变用户状态；coding agent 的事实主要是仓库、工具结果与 diff，已在 session entry 中，重复抽取会形成第二套 Context Compiler / WorkStore。
- Eq.4 的 supplemental raw turns 跨分支检索：论文自己的实验预算为 0，没有收益证据；不应据此新增一条上下文通道。
- BranchMemEval 数据集本身：33 sessions/100 题、程序化 planner + DeepSeek-V4-Pro 生成、个人助理场景，不能当作 coding-agent 的基准；只能借用其构造与评分方法。

**证据与版本风险**：
- 预印本 v1（arXiv:2608.17534v1，2026-08-18），在 PDF 与源码包中检索 github/code/release/available/open source 未找到公开代码仓库；所有实现细节仅为论文自述，无法用源码或测试独立复核。
- 没有报告方差、置信区间或显著性检验，主结果看起来是单次运行；读预算与消融实验只用一个固定 50 题 LongMemEval 子集（seed 42），与 Table 1 的 500 题主实验不可直接比较，作者也明确要求只在同一表内比较。
- 基线是各自原生配置的适配器（例如 A-MEM 用加速摄入路径、Mem0 用检索导向配置、LiCoMemory 关闭原生 generator），不同方法的记忆构建成本与调参预算不完全对等；LoCoMo 排除 Category 5、LongMemEval 用本地 judge、BranchMemEval 用规则评分，judge 差异会污染跨表结论。
- BranchMemEval 由论文作者自己构造，33 sessions/100 题规模较小，非问题轮由语言模型 verbalize，外部效度与难度校准没有第三方验证；B1-B5 的分项数字只在 Appendix 给出，主文只报告总分。
- 效率数字使用 Qwen3-4B、4K 记忆操作预算、2K 回答预算和单独的顺序 vLLM 服务，与主实验的 Qwen3-30B/32K 配置不同；“完整查询低于半秒”和吞吐结论不能外推到主配置。
- arXiv 源码包中保留了被注释掉的早期方法版本（带 λ_sem/λ_key/λ_temp 权重的 tri-axis 公式），与 PDF 中实际报告的 additive Eq.2 不同；应以 PDF 为准，注释代码不能作为实现证据。
- 论文只在个人助理式长期记忆基准上验证，没有 coding agent、工具调用、代码仓库或真实 IDE 交互实验；对 Kiana 的收益属于推断，未经验证。
- 论文声称的 3.36–10.31 点提升来自三个既有基准，且各基准的“最强基线”不是同一个系统；不能把这组数字外推为对任意强基线的稳定优势。

<a id="paper-cat-5"></a>
### 规划、反思、学习与自主决策

#### arXiv-2303.11366

**标题**：Reflexion: Language Agents with Verbal Reinforcement Learning

- **作者**：Noah Shinn, Federico Cassano, Edward Berman, Ashwin Gopinath, Karthik Narasimhan, Shunyu Yao
- **年份 / 发表**：2023 / NeurIPS 2023（推断：源包使用 neurips_2023.sty；PDF 正文仍写 Preprint. Under review.，文中未声明正式录用）
- **arXiv / 版本**：`2303.11366` v4（PDF 首页：arXiv:2303.11366v4 [cs.AI] 10 Oct 2023；manifest.version 标注为“未标注版本（按提交包）”）
- **本地路径**：`reference_paper/arXiv-2303.11366.tar.gz`；PDF：`reference_paper/pdf/2303.11366.pdf`
- **分类**：规划、反思、学习与自主决策；**相关性**：medium

**原始问题**：LLM 被用作与外部环境交互的目标驱动 agent，但传统强化学习需要大量样本和昂贵的权重微调，无法让 agent 在少量 trial 内从试错中学习。环境通常只给二值或标量反馈，信用分配（credit assignment）困难；论文要解决的是：不更新模型权重，如何把稀疏的环境反馈转成可操作、可复用的经验，使同一任务的下一次 trial 做得更好。这是作者在 §1 p.1–2 提出的动机。

**方法**：Reflexion 用三个 LLM 角色组成一个 trial 循环：Actor（Ma）根据观测、短期轨迹和长期记忆生成文本/动作；Evaluator（Me）对轨迹 τt 打分 rt=Me(τt)，分数可以是环境二值成功信号、exact match、手写启发式或自生成单元测试结果；Self-Reflection（Msr）读取 {τt, rt, mem} 生成自然语言反思 srt，并追加到长期记忆 mem。下一 trial 的 Actor 以 mem 为额外上下文重试，直到 Evaluator 通过或达到 max trials（Algorithm 1 p.4）。长期记忆在实践中用容量 Ω（通常 1–3 条）的滑动窗口截断。论文把策略写成 πθ(ai|si)、θ={Ma, mem}，即把“记忆中的语言经验”当作策略参数的一部分，并用 in-context policy iteration 解释（§3 p.4）。

**关键机制**：
- **Actor–Evaluator–Self-Reflection 三元结构**：Actor 生成动作/文本；Evaluator 评估轨迹得到奖励 rt；Self-Reflection 模型把稀疏奖励、轨迹和既有记忆转成自然语言反思。三者按 trial 迭代，策略参数化为 πθ(ai|si)、θ={Ma, mem}。（证据：`§3 p.3–4；Algorithm 1 p.4；Fig. 2 p.4`，证据等级：source）
- **稀疏反馈到语言反思的放大**：二值/标量奖励（success/fail、exact match、启发式、单测结果）由 Msr 转成具体经验总结 srt 并写入 mem，而不是直接当作策略梯度。作者把这种语言反馈类比为 semantic gradient；这是解释性框架，不是本文证明的梯度等价关系。（证据：`§1 p.1；§3 p.4–5；§5 p.9`，证据等级：source）
- **有界长时记忆（episodic memory buffer）**：每次 trial 后把 srt 追加到 mem；用最大经验数 Ω（通常 1–3）限制窗口。ALFWorld 保留最近 3 条反思，编程任务 max memory 为 1。论文明确这是 sliding window，未使用向量检索或数据库。（证据：`§3 p.5；§4.1 p.5；§4.3 p.7；§5 p.9`，证据等级：source）
- **trial 循环与环境重置**：Algorithm 1：生成轨迹 τt → Me 评估 → 生成反思 srt → 追加 mem → t++，直到通过或达到 max trials。ALFWorld 每个 trial 重置环境但保留反思记忆；HotPotQA 允许失败任务重试到连续 3 次失败。（证据：`Algorithm 1 p.4；§4.1 p.5；§4.2 p.6`，证据等级：source）
- **多源 Evaluator 设计**：ALFWorld：LLM 自然语言二分类或手写启发式（同一动作/响应超过 3 个循环，或当前环境动作数超过 30 判定为低效规划）；HotPotQA：exact match 二值信号；编程：用 CoT 生成单测、AST 过滤语法合法测试、最多采样 6 条组成测试集 T。（证据：`§4.1 p.5；§4.2 p.6；§4.3 p.7`，证据等级：source）
- **反思与原始轨迹记忆的消融（EPM）**：在 CoT(GT) 基线中加入最近一条轨迹作为 episodic memory（EPM），再叠加 self-reflection；论文报告反思在 EPM 基础上再带来 8% absolute 提升，用来区分“重放上次轨迹”和“语言反思”的贡献。（证据：`§4.2 p.7；Fig. 4c p.7`，证据等级：source）
- **in-context policy iteration 视角**：把带记忆的 Actor 解释为在上下文内做策略迭代（引用 Brooks et al. 2022 的 in-context policy iteration），并称 Reflexion 是“verbal reinforcement”。这是作者的理论类比与假设，本文没有给出收敛性或最优性证明。（证据：`§3 p.4；§5 p.9`，证据等级：inference）

**实验与结果**：
- 设置：ALFWorld 134 个环境、6 类家务任务；ReAct + GPT-3 few-shot；两种自评：LLM 自然语言分类与手写启发式；每个 trial 重置环境，反思记忆截断到最近 3 条；连续 12 个 trial。；基线：ReAct-only（相同设置，失败后重置重试但不做 self-reflection）；指标：solved environments / success rate；结果：ReAct+Reflexion 完成 130/134；摘要与 §4 报告相对强基线 absolute +22%，学习发生在 12 个连续 trial 内。ReAct-only 的提升在 trial 6–7 之间停滞，幻觉率收敛在 22%。（§4.1 p.5–6；Fig. 3 p.6；Abstract p.1；§4 p.5）
- 设置：HotPotQA 100 道题；CoT 6-shot、ReAct 2-shot、self-reflection 2-shot；exact match 作为二值奖励；memory size 3；失败任务重试到连续 3 次失败；温度 0.7。；基线：CoT-only、CoT(GT)-only、ReAct-only；指标：task success rate / accuracy；结果：摘要与 §4 报告 HotPotQA +20%；§4.2 报告 CoT(GT) 仍有 39% 答错，Reflexion 在无 ground-truth answer 下把准确率提升 14%。附录 Table 5 的具体数字为：CoT(GT)+GPT-4 0.68→0.80，ReAct+GPT-4 0.39→0.51（均为 +12 个百分点）。（§4.2 p.6–7；Fig. 4 p.7；Table 5 p.12；Abstract p.1）
- 设置：HumanEval、MBPP、LeetcodeHardGym；GPT-4 零样本代码生成；自生成单测最多 6 条并用 AST 过滤；max memory 1；Python 与 MultiPL-E Rust（HumanEval Rust 为最难的 50 题）；LeetcodeHardGym 含 40 道 GPT-4 预训练截止日 2022-10-08 之后发布的 hard 题。；基线：单次代码生成 base strategy；对比 GPT-4 SOTA 与 CodeT/Codex 的此前 SOTA；指标：pass@1；结果：HumanEval PY 91.0 vs GPT-4 SOTA 80.1（此前 SOTA 65.8）；HumanEval RS 68.0 vs 60.0；MBPP PY 77.1 vs 80.1（退步）；MBPP RS 75.4 vs 70.9；Leetcode Hard PY 15.0 vs 7.5。（§4.3 p.7；Table 1 p.7）
- 设置：对 HumanEval/MBPP 的 Python 与 Rust 结果统计 TP/FN/FP/TN；FP 定义为内部单测通过但解不正确，报告 P(not pass@1 | tests pass)。；基线：无（诊断性分析，不是对照组）；指标：false positive rate、pass@1；结果：HumanEval PY 的 false positive 率为 1.4%，MBPP PY 为 16.3%；作者据此解释 MBPP PY 上 Reflexion 退步的原因：flaky 或写错的测试会把错误解提前判为通过。（§4.3 p.8；Table 2 p.8）
- 设置：HumanEval Rust 最难 50 题；GPT-4；分别去掉 test generation 或 self-reflection 的消融。；基线：base model 0.60；指标：pass@1；结果：完整 Reflexion 0.68；去掉 test generation 0.52；去掉 self-reflection 0.60（与 baseline 相同）。作者结论：没有单测时模型无法判断实现是否正确，盲目重试会造成有害修改。（§4.3 p.8；Table 3 p.8）
- 设置：HotPotQA CoT(GT) 上比较 CoT(GT)-only、加入最近轨迹的 EPM、以及 EPM+Reflexion。；基线：CoT(GT)-only；指标：proportion of solved tasks；结果：self-reflection 在 episodic memory 基础上再提升 8% absolute；作者据此主张 refinement-only 不如 self-reflection-guided refinement。（§4.2 p.7；Fig. 4c p.7）
- 设置：starchat-beta 在 HumanEval Python 上运行 8 个 trial。；基线：同模型 baseline；指标：pass@1 平均值与标准差；结果：baseline 0.26（std 0.00481），Reflexion 0.26（std 0.00305），没有提升；作者称自我纠正能力是更强/更大模型才出现的 emergent quality。（Appendix A p.12；Table 4 p.12）
- 设置：WebShop 100 个购物环境；two-shot ReAct+Reflexion；只跑 4 个 trial 就终止。；基线：ReAct-only；指标：success rate；结果：Reflexion 未显著优于 ReAct，且很少生成有帮助的反思；作者归因于该任务需要大量多样性与探索，超出 Reflexion 能力。（Appendix B.1 p.14；Fig. 6 p.14）

**作者明说的局限**：
- 作者明说 Reflexion 本质是自然语言的 policy optimization，仍会陷入非最优局部解，且没有形式化成功保证（§5 p.9；§1 p.2）。
- 长期记忆只是容量 Ω 的滑动窗口（通常 1–3 条），没有向量库或 SQL 检索；作者把更先进的记忆结构留作 future work（§5 p.9）。
- 效果依赖 LLM 的 self-evaluation/self-reflection 能力：弱模型 starchat-beta 在 HumanEval Python 上没有提升（Table 4 p.12），作者称该能力是强模型的 emergent quality（Appendix A p.12）。
- 代码任务依赖自生成测试的质量：flaky 测试会造成 false positive 或 false negative；MBPP Python 的 false positive 率为 16.3%，并出现 77.1 vs 80.1 的退步（§4.3 p.8；Table 2 p.8）。
- 测试驱动开发对非确定性函数、调用 API 的 impure 函数、依赖硬件输出的函数、并行/并发行为很难给出准确 input-output 映射（§5 p.9）。
- WebShop 上失败，作者明确说 Reflexion 无法解决需要大量多样性和创造性探索的任务（Appendix B.1 p.14）。
- 无反思消融在困难 Rust 题上等于 baseline（0.60），说明“测试反馈 + 盲目重试”本身不构成改进（Table 3 p.8）。
- 主结果缺少方差/置信区间，ALFWorld 与 HotPotQA 的曲线是单一实验设置；不能把特定 benchmark 的数字外推为通用产品性能。

**关联 Kiana 模块**：`kiana-memory`、`kiana-session`、`kiana-agent-core`、`kiana-evals`

**Kiana 当前状态**：Kiana 已有持久记忆与评测重试的基础设施，但没有 Reflexion 式的“Evaluator 驱动、跨 trial 携带语言反思”闭环。kiana-memory 的 feedback 条目要求 rule/fact + Why + How to apply，形态接近反思文本；但抽取是后台对已持久化 session 的两阶段批处理（auto_extract 默认 false），由 watermark/lease/预算驱动，不是由任务成功或失败信号驱动。kiana-session 每轮最多召回一次，并把一条 <memory-context> user 消息注入请求，但该消息只参与当前请求、不写入会话。kiana-agent-core 的 run_agent_loop 是单次 run 的工具循环，loop_guard 只在同一个 run 内检测重复动作并按阈值 Warn/Stop，不跨 run 保存反思。kiana-evals 的 native suite 有 trials/attempts 与 pass@1/pass@k；attempt 失败后把原始 test stdout/stderr 拼进下一次 prompt，但每次 attempt 都 reset mock agent 轨迹，且没有 LLM 生成的反思或跨 attempt 记忆。在全部 crates/ 的 Rust 源码中检索 reflexion/self-reflection/reflective/episodic memory 均无命中。（证据：`crates/kiana-memory/src/entry.rs:10-27；crates/kiana-memory/src/entry.rs:42；crates/kiana-memory/src/entry.rs:72-74；crates/kiana-memory/src/extract.rs:3-31；crates/kiana-memory/src/extract.rs:158-161；crates/kiana-memory/src/config.rs:189；crates/kiana-session/src/memory_wiring.rs:968-977；crates/kiana-session/src/agent_session/run.rs:355-372；crates/kiana-agent-core/src/agent_loop.rs:492-500；crates/kiana-agent-core/src/loop_guard.rs:1-26；crates/kiana-agent-core/src/loop_guard.rs:153-165；crates/kiana-agent-core/src/loop_guard.rs:210-219；crates/kiana-evals/src/native.rs:37-49；crates/kiana-evals/src/native.rs:1142-1210`）

**与 Kiana 问题的契合**：中高相关但不宜直接移植。Reflexion 要解决的问题——不更新权重、把失败反馈转成可复用经验以改进后续尝试——与 Kiana 的评测重试（kiana-evals 的 attempts）和跨会话记忆（kiana-memory 的 feedback 条目）同构；但 Kiana 的产品主路径要求行为级对齐 TypeScript 参照实现，运行时没有 Evaluator/成功判定，新增 trial 循环会改变产品行为。更合适的路径是先在 kiana-evals 内做受控实验（原始测试反馈 vs 结构化反思 vs 反思+记忆），验证增量后，再把反思条目的存储/注入接入 kiana-memory，而不是在 kiana-agent-core 里新建一套 Reflexion runtime。

**可迁移**：
- 在 kiana-evals 的 native attempt loop 中，把当前仅拼接原始 test stdout/stderr 的反馈，扩展为一条结构化 verbal reflection（rule + Why + How to apply）并跨 attempt 保留；落点 crates/kiana-evals/src/native.rs:1148-1210，可直接用 pass@1/pass@k 与 attempts 记录度量增量。
- 复用 kiana-memory 的 feedback 类型与校验（entry.rs:42,72-74）保存反思条目，复用 source_key 幂等、索引预算与 <memory-context> 注入路径（agent_session/run.rs:355-372），避免另造记忆存储。
- 用 kiana-agent-core 的 loop_guard 重复动作检测作为反思触发信号：ConsecutiveToolCalls 默认 3/5、ActionStagnation 默认 4/6（loop_guard.rs:153-165），对应论文 ALFWorld 的“同一动作/响应超过 3 个循环”启发式；只在提醒级别触发反思，达到 stop 仍按现有语义硬停。
- 评测设计采用论文的 EPM 消融思路：raw feedback、raw feedback + 上一次轨迹、raw feedback + 上一次轨迹 + verbal reflection 三组对照，避免把“看到上次轨迹”误归因为“反思有效”。
- 记忆上限先沿用论文的有界设置（Ω=1–3）作为实验初值，并复用 Kiana 现有 index 的行数/字节预算，不引入无限增长的反思日志。
- 把 Evaluator 实现为对现有 test command 结果与工具执行结果的分类（pass/fail + 证据），不新增独立模型角色；这样可直接复用 kiana-sandbox 与 kiana-evals 的 CommandRunner。

**不适合迁移**：
- 不要在产品路径的 kiana-agent-core 中新增 Actor/Evaluator/Self-Reflection 三模型 runtime：它与现有 run_agent_loop、kiana-session 编排重复，且会改变与 TypeScript 参照实现的行为对齐。
- 论文的“每次 trial 重置环境”前提在 coding agent 中不成立：workspace 有副作用、用户文件、外部 MCP/服务与长时任务，重置昂贵且有数据安全风险；只能对评测沙箱内的隔离 workspace 使用。
- 不要把 LLM 自评或手写启发式当作唯一正确性判定；Kiana 有真实 test command、sandbox 与工具结果，应优先使用可执行证据，LLM 评价最多作为补充信号。
- 不要照搬“semantic gradient”或 in-context policy iteration 的强解释；论文没有收敛性/最优性证明，且无反思消融显示纯重试在困难 Rust 任务上无效（Table 3 p.8）。
- 不要用单一 benchmark 的 +22%/+20%/+11% 作为产品收益承诺；MBPP Python 退步（77.1 vs 80.1）和 WebShop 负结果说明收益依赖任务与 evaluator 质量。
- 不要把任务内反思文本无条件注入用户请求或跨会话系统提示；论文的记忆是任务内短窗，Kiana 的跨会话注入有权限 gate、脱敏与“参考数据不是指令”语义，必须沿用。
- 不要复制论文的 prompt 文本或 few-shot 轨迹；Kiana 的提示词与模板属于行为保真契约，应通过现有资源/模板机制演进。

**证据与版本风险**：
- Headline 数字与明细不一致：摘要/§4 的 HotPotQA +20%、§4.2 的 +14% 与 Table 5 的 0.68→0.80（+12 个百分点）无法直接对齐；引用时应以具体表格/图为准并注明口径差异。
- ALFWorld 的 +22% 是摘要/引言的汇总口径，具体只有 130/134 与 Figure 3 曲线，没有逐 baseline 的精确表格；从图读取会有误差。
- 所有实验基于 GPT-3/GPT-4/text-davinci-003/starchat-beta 等特定模型与 few-shot 模板；HotPotQA 使用温度 0.7，不能外推为通用产品性能。
- MBPP Python 是明确负结果（77.1 vs 80.1），并被 16.3% false positive 解释；说明 evaluator 质量是上限，指标本身不足以证明方法普遍有效。
- starchat-beta 无提升（Table 4 p.12），Reflexion 依赖模型自评能力，不能假设所有模型都能获得论文中的收益。
- WebShop 只跑 4 个 trial 即终止，样本与终止规则限制负结果的强度（Appendix B.1 p.14）。
- 主结果没有报告方差或置信区间，ALFWorld/HotPotQA 曲线是单一实验设置，无法判断统计显著性。
- 版本口径：manifest.version 写“未标注版本（按提交包）”，但 PDF 首页明确是 arXiv:2303.11366v4（10 Oct 2023）；源包 main.tex 的关键数字（91.0/77.1/68.0/75.4/15.0、130/134、22%/20%/11%）与 PDF 一致，但未做全文逐字 diff。
- venue 为推断：源包使用 neurips_2023.sty，PDF 正文写 Preprint. Under review.，文中没有正式录用信息。

#### arXiv-2304.03442

**标题**：Generative Agents: Interactive Simulacra of Human Behavior

- **作者**：Joon Sung Park, Joseph C. O'Brien, Carrie J. Cai, Meredith Ringel Morris, Percy Liang, Michael S. Bernstein
- **年份 / 发表**：2023 / UIST '23（The 36th Annual ACM Symposium on User Interface Software and Technology，2023-10-29 至 2023-11-01，San Francisco；PDF p.1 与源包 main.tex:9-11 的 acmConference/DOI 明确标注，非推断）
- **arXiv / 版本**：`2304.03442` v2（PDF 首页水印 arXiv:2304.03442v2 [cs.HC] 6 Aug 2023；manifest.version 记为「未标注版本（按提交包）」，本条目以 PDF 为准）
- **本地路径**：`reference_paper/arXiv-2304.03442.tar.gz`；PDF：`reference_paper/pdf/2304.03442.pdf`
- **分类**：规划、反思、学习与自主决策；**相关性**：medium

**原始问题**：LLM 能在单个时间点生成貌似合理的行为，但在开放环境中维持长期一致性需要管理持续增长的记忆：完整记忆既放不进上下文窗口，全部摘要又会把具体经历压成泛泛之谈（§4.1 p.8 的 Isabella 例子：摘要所有经历后，回答只剩「合作、活动、清洁」等空泛主题，无法说出她对「让人感到被欢迎」的热情）；缺少跨时间计划还会导致短视行为（§4.3 p.10 的 Klaus 例子：逐时刻询问模型，他会在 12:00、12:30、13:00 反复吃午饭）。论文要解决的是：如何存储完整经历、在需要时检索相关片段、把片段综合成更高层推断，并把推断转化为可执行、可修订的计划，从而让 25 个 agent 在两天的开放互动中产生可信的个体与群体行为（Abstract p.1；§1 p.1-2）。

**方法**：提出 generative agents 架构，以自然语言 memory stream 为唯一记忆底座：observation、plan、reflection 都作为 memory object 存入；检索函数对 recency、importance、relevance 三因子做 min-max 归一化后加权求和，取能放进上下文窗口的 top 记录；当最近事件的 importance 累计超过阈值时生成 reflection（用最近 100 条记录生成 3 个显著问题，按问题检索记忆，再提取带引用指针的洞察，并支持对 reflection 再反思形成树）；planning 自顶向下递归分解（日计划 5-8 段→小时段→5-15 分钟段），计划存入 memory stream 并参与检索；行动循环根据观测决定继续计划或反应，反应时从当前时刻重建计划；对话以双方关于彼此的记忆摘要为条件。实现使用 gpt-3.5-turbo，在 Phaser 搭建的 Smallville 中实例化 25 个 agent（§4 p.8-12；§5 p.12；Appendix A p.21）。

**关键机制**：
- **Memory stream（自然语言记忆流）**：集中保存 agent 的全部经历：每个 memory object 含自然语言描述、创建时间戳、最近一次访问时间戳；observation（直接感知到的事件）是最基本元素，reflection 与 plan 也作为 memory object 存入同一列表，因此都能被检索。（证据：`§4.1 p.8；Figure 6 p.9`，证据等级：source）
- **三因子检索评分（recency / importance / relevance）**：recency：按距上次被检索的 sandbox game hours 做指数衰减，decay factor=0.995；importance：记忆创建时让 LLM 按 1-10 打分（purely mundane=1，extremely poignant=10；例：cleaning up the room=2，asking your crush out on a date=8）；relevance：对记忆文本与 query memory 分别取 embedding，算 cosine similarity。三者 min-max 归一化到 [0,1]，再按 score=α_recency·recency + α_importance·importance + α_relevance·relevance 加权求和（实现中所有 α=1），按分数取能放进模型上下文窗口的 top 记录。（证据：`§4.1 p.9（公式未编号；importance prompt 同页；Figure 6 p.9）`，证据等级：source）
- **Reflection（周期性高层综合与引用指针）**：当最近感知事件的 importance 分数累计超过阈值（150）时触发；取最近 100 条记录，问模型「Given only the information above, what are 3 most salient high-level questions we can answer about the subjects in the statements?」；用生成的问题做检索 query 取回相关记忆（可含旧 reflection），再让模型提取洞察并指出作为证据的具体记录；reflection 以 memory object 形式写回 memory stream，并保存被引用记录的指针；对 reflection 再反思形成 reflection tree。（证据：`§4.2 p.9-10；Figure 7 p.10`，证据等级：source）
- **递归 Planning（日计划→小时→5-15 分钟）**：plan 含 location、starting time、duration；先根据 agent summary description 与前一日摘要生成 5-8 段的日计划，再递归分解为小时段、再分解为 5-15 分钟段；日计划先只生成高层，临近时再 just-in-time 分解；plan 存入 memory stream 并参与检索；agent 可在执行中改计划。（证据：`§4.3 p.10-11；Appendix A p.21`，证据等级：source）
- **行动循环、反应与对话**：每个 time step 感知环境并把 observation 写入 memory stream；用 observation 与相关记忆摘要判断继续原计划还是反应；相关记忆摘要由两个检索 query 生成（「What is [observer]'s relationship with [observed entity]?」与「[Observed entity] is [action status]」）；若发生反应，从反应时刻重建计划；若动作是 agent 间互动，则以双方关于彼此的记忆摘要和对话历史为条件逐句生成对话。（证据：`§4.3.1 p.11；§4.3.2 p.11-12`，证据等级：source）
- **环境树与自然语言接地**：把 sandbox 的 area/object 表示成 containment tree，转成自然语言（「there is a stove in the kitchen」）；每个 agent 只维护自己见过的子图，离开区域后可能过期；执行动作前从根递归询问模型选择最合适的 area，直到叶子节点，再用传统寻路算法移动。（证据：`§5.1 p.12`，证据等级：source）
- **Agent Summary Description 缓存**：对「[name]'s core characteristics」「[name]'s current daily occupation」「[name]'s feeling about his recent progress in life」三个 query 分别检索并让 LLM 摘要，再与 name/age/traits 拼成缓存摘要，供大量 prompt 复用。（证据：`Appendix A p.21`，证据等级：source）

**实验与结果**：
- 设置：受控访谈评估：从完整架构运行两天后的 25 个 agent 中采样；5 类问题（self-knowledge、memory、plans、reactions、reflections）各 5 题；100 名美国 Prolific 评估者，within-subjects，每人从每类随机抽 1 题，对 5 个条件（完整架构、no-reflection、no-reflection-no-planning、no-observation-no-reflection-no-planning、human crowdworker）的 believability 排序。；基线：no observation/no reflection/no planning（作者称为此前 LLM agent 的 SOTA）；human crowdworker-authored（非专家上限，用作基本行为基线）；另有逐级 ablation。；指标：TrueSkill μ/σ（由排名换算）；Cohen's d；Kruskal-Wallis H；Dunn post-hoc + Holm-Bonferroni。；结果：完整架构 μ=29.89, σ=0.72；no-reflection μ=26.88, σ=0.69；no-reflection-no-planning μ=25.64, σ=0.68；crowdworker μ=22.95, σ=0.69；fully ablated μ=21.21, σ=0.70。完整架构 vs fully ablated d=8.16。H(4)=150.29, p<0.001；除 crowdworker vs fully ablated 外所有 pairwise p<0.001。（§6.1-6.5 p.13-14；Figure 8 p.14）
- 设置：端到端部署：25 个 agent 在 Smallville 连续互动 2 个完整 game days；开始和结束时对全部 agent 访谈；三项描述性指标：信息扩散（Sam 竞选市长、Isabella 的情人节派对）、关系形成（网络密度）、协调（派对到场人数）。；基线：无独立对照组；信息扩散与关系形成比较仿真前后，协调比较「受邀」与「到场」。；指标：知道信息的 agent 百分比；网络密度 η=2|E|/(|V|(|V|-1))；到场人数；对 453 条「是否知道其他 agent」回答人工标注幻觉。；结果：竞选信息 1/25（4%）→8/25（32%）；派对信息 1/25（4%）→13/25（52%）；网络密度 0.167→0.74；453 条回答中 1.3%（n=6）为幻觉；受邀 12 人中 5 人到场。（§7.1 p.15-16；Figure 9 p.16）

**作者明说的局限**：
- 评估时间尺度短：只有 2 个 game days；human baseline 只是 crowdworker，不代表最大人类表现；作者明确说需要更长观察与更严格的 benchmark（§8.2 p.17）。
- 成本高：25 个 agent 模拟 2 天花费数千美元 token、耗时数天；作者把 parallelizing agents 与专用模型列为未来工作（§8.2 p.17）。论文未报告每次调用的 token、延迟与调用次数。
- 检索失败/不完整与记忆幻觉：Rajiv 声称没关注选举，实际听过 Sam 竞选；Tom 检索到「在派对讨论选举」却检索不到「派对存在」，于是不确定派对是否存在；Isabella 编造 Sam 将发表声明；Yuriko 把邻居 Adam Smith 说成《国富论》作者（§6.5.2 p.14-15）。
- 空间行为漂移：agent 学会附近 bar 后改去 bar 吃午饭；单人浴室、商店 17:00 关门等物理规范难以用自然语言传达，agent 会进入占用中的浴室或在关门后进店（§7.2 p.16-17）。
- instruction tuning 的副作用：对话过于正式礼貌，agent 过度合作；Isabella 很少拒绝他人建议，兴趣逐渐被他人建议塑造（§7.2 p.17）。
- 鲁棒性基本未知：可能存在 prompt hacking、memory hacking（精心构造对话让 agent 相信从未发生的事件）与 hallucination；还会继承底层 LLM 的偏见，对边缘群体的表现可能更差（§8.2 p.17）。
- 模型与超参单一：全部实验使用 gpt-3.5-turbo（2023 年，GPT-4 API 当时仅邀请制），未变化模型或 agent 超参；作者把这两项列为未来工作（§4 p.8；§8.2 p.17）。
- 消融设计有保守性：所有条件共享完整架构在 2 天仿真中累积的同一份记忆，作者承认这使差异「likely represent a conservative estimate」，且未为每个 ablation 重新仿真（§6.2 p.13）。
- 端到端结果只有单次 2 天运行、描述性统计、无对照组与显著性检验；这些数字只能说明该次部署中的现象，不能当作通用收益（§7.1.1 p.15-16，此为方法可见约束的 inference）。

**关联 Kiana 模块**：`kiana-memory`、`kiana-compaction`、`kiana-session-core`、`kiana-agent-core`

**Kiana 当前状态**：Kiana 已有记忆与上下文压缩两套相邻能力，但没有论文意义上的 in-session memory stream + 三因子检索 + 周期反思。(1) kiana-memory 是跨会话持久记忆：召回只扫 manifest frontmatter，由模型 side query 最多选 5 条，失败/超时回退关键词/路径启发式；候选带 mtime/age_days，但只在启发式同分时按 mtime 排序，没有 recency 衰减、importance 评分或 embedding cosine 的加权组合（recall.rs:1-13；config.rs:43；recall.rs:504-562）；抽取/整合阶段有 raw memory+synopsis→consolidate 两阶段，并用 derived_from 记录来源，这是与 reflection 最接近的结构，但由 persisted sessions 离线触发，不是按 importance 阈值在会话中周期生成（extract.rs:103-174；entry.rs:89）。(2) kiana-compaction 是 token 预算驱动的压缩：按 keep_recent_tokens=20000 反向选切点，再把待丢弃消息交给 LLM 生成摘要；没有按 importance 求和触发，也没有 reflection 树（compaction.rs:313-348、1490-1535、1867）。(3) kiana-session-core 的会话条目是 append-only 记录，但构建 LLM 上下文时取分支路径 + 最近 compaction 检查点 + 保留区，按原顺序全部注入，不做检索排序（session_manager.rs:3378-3416）。(4) kiana-agent-core 是 ReAct 式 turn loop（prepareNextTurn→请求→工具批次→finishTurn），其源码中没有任何 planner/计划分解逻辑（对 plan/Plan/planner/todo 的检索零命中）；plan 仅由 plan-mode 扩展写入自定义条目，作为 SessionPlanState 在压缩后恢复，不参与检索（agent_loop.rs:35-44；agent_session/types.rs:639-651；recovery.rs:78-91）。每轮召回注入的真实链路在 agent_session/run.rs:355-372，注入为 per-turn overlay（agent_session/core_init.rs:453-456）。（证据：`crates/kiana-memory/src/recall.rs:1-13；crates/kiana-memory/src/config.rs:43；crates/kiana-memory/src/recall.rs:504-562；crates/kiana-memory/src/extract.rs:103-174；crates/kiana-memory/src/entry.rs:89；crates/kiana-compaction/src/compaction.rs:313-348；crates/kiana-compaction/src/compaction.rs:1490-1535；crates/kiana-compaction/src/compaction.rs:1867；crates/kiana-session-core/src/session_manager.rs:3378-3416；crates/kiana-agent-core/src/agent_loop.rs:35-44；crates/kiana-session/src/agent_session/types.rs:639-651；crates/kiana-compaction/src/recovery.rs:78-91；crates/kiana-session/src/agent_session/run.rs:355-372；crates/kiana-session/src/agent_session/core_init.rs:453-456`）

**与 Kiana 问题的契合**：中。Kiana 的真实问题是长编码会话的上下文保真、压缩后细节丢失、跨会话记忆召回的准确性与计划在压缩后的连续性；论文的「完整记录→相关检索→高层综合→可修订计划」与这些问题是结构同构的，尤其 retrieval 排序与 reflection 的引用指针可直接对照 kiana-memory 的 recall/extract。但论文优化目标是 human believability（人类评估者主观排名），不是代码任务正确率或长程工具使用成功率；其 Smallville 社会仿真、环境树与对话渲染与 coding agent 差异很大。适合把论文当作记忆排序与反思结构的设计证据，不适合把仿真环境、超参或评估方法整体移植。

**可迁移**：
- 在 kiana-memory 的召回选择处（recall_from_manifest）引入可配置的混合排序：relevance（现有 side query 选中即高相关，或引入 BM25/embedding 相似度作为连续分数）+ recency（由 mtime_ms/age_days 计算指数衰减）+ importance（写入时由模型打 1-10 分并存入 frontmatter），min-max 归一化后加权，保留 side query 失败/超时回退启发式的现有行为。落点：crates/kiana-memory/src/recall.rs:223-300 与 config.rs:117-137（RecallConfig）。
- importance 在写入时生成而不是查询时现算：Phase 1 抽取 RawMemory 时让模型输出 importance 字段，写入 entry frontmatter；index 截断与召回排序都可使用该分数。落点：crates/kiana-memory/src/extract.rs:103-126 的 RawMemory，以及 entry.rs:197-214 的 MemoryEntry 与 entry.rs:366-383 的 MemoryHeader；需要格式版本与旧文件兼容策略。
- reflection 的「高层综合 + 来源指针」可复用现有 derived_from：要求每条整合出的 reflection 引用具体 memory id（论文 §4.2 p.10/Figure 7），并允许对 reflection 再综合形成层级；Kiana 已有 derived_from 与两阶段 consolidate，只需强化 prompt 契约与校验，不必新增模块。落点：crates/kiana-memory/src/extract.rs:103-174；crates/kiana-memory/src/entry.rs:89；crates/kiana-memory/src/entry.rs:197-214。
- 计划在压缩后保持连续：Kiana 已有 PlanRecovery/SessionPlanState 在压缩后恢复 plan 文件；可借鉴论文把 plan 当作一等 memory object 的思路，但只失效/重写受影响的部分计划，而不是整份计划重建（论文 Appendix A p.21 也把「只失效必要部分」列为未来优化）。落点：crates/kiana-compaction/src/recovery.rs:78-91；crates/kiana-session/src/agent_session/types.rs:639-651。

**不适合迁移**：
- 不要照搬具体超参：1-10 poignancy prompt、阈值 150、decay 0.995/game hour、所有 α=1 都是单模型单场景的设置，论文没有做超参消融，不能作为 Kiana 默认值。
- 不要引入 Smallville 式环境树、位置选择、emoji/avatar/对话渲染：它们服务于游戏化社会仿真，与 coding agent 的工作目录、工具调用和输出协议无关。
- 不要用 believability/interview 排名作为 Kiana 验收：Kiana 必须验证真实 provider 请求、工具调用、压缩后信息保真与任务成功率，论文的主观排名不能替代这些证据。
- 不要把 in-session memory stream 做成第二个上下文引擎塞进 kiana-session：Kiana 已有 session entry log + compaction + memory recall 三条链路，新增并行检索层会重复 Context Compiler/Runtime，并在 LocalSet 单线程上增加 LLM side query 延迟。
- 不要用论文「全部摘要会丢具体性」的论点替换 kiana-compaction 的 TS 逐字摘要契约：compaction prompt、字段名与错误文案是行为保真的冻结契约，论文只能作为行为参照。
- 不要让 reflection 无条件递归：reflection tree 的调用次数与成本论文未报告，Kiana 的 token/延迟预算与 extraction 每日预算有限，无条件多层反思会放大成本且缺少收益证据。

**证据与版本风险**：
- 无本地源码：reference_project/ 中没有 generative_agents 仓库；论文脚注给出公开仓库 URL（p.2 footnote 2），但本任务禁止网络，无法核对实现与论文的差异。所有机制结论只到论文 source 级，不是 code/test 级。
- 版本：manifest.version 为「未标注版本（按提交包）」，PDF 首页为 arXiv:2304.03442v2 [cs.HC] 6 Aug 2023；本条目以 PDF 为准。源包 main.tex 与 PDF 内容一致；注意源包文件名 designer_eval.tex 实际承载的是 §7 End-To-End Evaluation，并非独立的设计师评估，引用时不要被文件名误导。
- 关键实现细节未报告：embedding 模型、top-k 的具体数值、prompt token 数、temperature/top_p/max_tokens、每 agent 每日调用次数与延迟；成本只有「数千美元、数天」的定性描述（§8.2 p.17），无法建立成本模型。
- 实验证据边界：受控实验是 100 名美国 Prolific 评估者的主观 believability 排名（§6.3 p.14），共 25 道题（每类 5 题、每人每类随机 1 题），不是任务成功率；端到端是单次 2 天仿真、无对照/显著性检验（§7.1.1 p.15-16），数字不能外推为通用收益。
- 消融设计：所有条件共享完整架构在 2 天仿真中累积的同一份记忆（§6.2 p.13），作者自述是保守估计；不能把各组件贡献当成独立因果效应。
- 模型时效：gpt-3.5-turbo（2023）与当前模型能力差距大，结果可能不可复现或不可外推（§4 p.8）。
- Kiana 映射是 inference：Kiana 没有 in-session memory stream；把 kiana-memory 的跨会话召回类比为论文的记忆检索，需要 Kiana 自己的长会话/跨会话回放实验验证收益。

#### arXiv-2305.10601

**标题**：Tree of Thoughts: Deliberate Problem Solving with Large Language Models

- **作者**：Shunyu Yao, Dian Yu, Jeffrey Zhao, Izhak Shafran, Thomas L. Griffiths, Yuan Cao, Karthik Narasimhan
- **年份 / 发表**：2023 / NeurIPS 2023（PDF 首页页脚明确标注 37th Conference on Neural Information Processing Systems (NeurIPS 2023)；源包使用 neurips_2023.sty）
- **arXiv / 版本**：`2305.10601` v2（PDF 首页：arXiv:2305.10601v2 [cs.CL] 3 Dec 2023；manifest.version 标注为“未标注版本（按提交包）”。源包 main.tex 与 PDF 抽样核对一致：标题、Table 2 的 74%/4.0%、Table 3 的 78/60/20、Table 7 的 5.5k/1.4k/$0.74 均一致；源包中残留注释掉的旧成本/成功率 78%、4.2k/11k/$0.58 与正文 Table 7 不同，正文与 PDF 以 Table 7 为准）
- **本地路径**：`reference_paper/arXiv-2305.10601.tar.gz`；PDF：`reference_paper/pdf/2305.10601.pdf`
- **分类**：规划、反思、学习与自主决策；**相关性**：medium

**原始问题**：自回归 LM 的推理是 token 级、从左到右的生成；作者把它类比为“System 1”（快速、自动），认为它在需要探索、战略前瞻、或初始决策影响全局的任务上会失败（§1 p.1–2）。具体到已有方法：IO prompting 直接把输入 x 映射到输出 y；CoT 依次采样一条连续的 thought 链 z1..zn，但不在同一步探索其它续写，也没有全局规划、前瞻或回溯；CoT-SC 采样 k 条独立链后按多数投票，但每条链内部仍无局部探索，且多数投票只在输出空间有限时可用（§2 p.2）。论文要解决的是：不训练模型，给 LM 推理加入显式的多路径探索、状态评估与回溯。

**方法**：ToT 把问题求解表述为在 thought 树上搜索。节点是状态 s=[x,z1..i]（输入加上到目前为止的 thought 序列）；每个节点用 LM 生成 k 个候选 thought，用 LM 评估状态，再由 BFS 或 DFS 选择与剪枝。一个具体实例要回答四个问题：(1) thought decomposition：把中间过程切成“足够小可生成、足够大可评估”的 thought 单元（Table 1：Game of 24 是一行等式，Creative Writing 是一段写作计划，Crosswords 是一个或几个词）；(2) thought generator G(pθ,s,k)：thought 空间丰富时用 CoT prompt i.i.d. 采样 k 个候选，thought 空间受约束时用 propose prompt 在同一个上下文里顺序提出 k 个候选；(3) state evaluator V(pθ,S)：对每个状态独立用 value prompt 给出标量（如 1–10）或分类（sure/likely/impossible），或者让 LM 对候选做 vote；(4) search：BFS 每步保留 b 个最优状态（Algorithm 1），DFS 优先展开最有希望的状态，当 V(pθ,{s})(s) ≤ vth 时剪掉该子树并回溯到父状态（Algorithm 2）。方法不需要额外训练，把现成 LM 同时当作生成器和启发式评估器；IO、CoT、CoT-SC、self-refinement 都可视为深度或宽度受限的特例（§3 p.3–4）。

**关键机制**：
- **状态与 thought 树的形式化**：把任意问题统一表示为树搜索：节点 s=[x,z1..i] 是输入 x 与已生成 thought 序列组成的部分解；边是 thought 生成算子；目标是找到能导出答案的路径。这个表示是后面生成、评估、搜索三者的共同接口。（证据：`§3 p.3（“ToT frames any problem as a search over a tree”）`，证据等级：source）
- **Thought decomposition（thought 粒度选择）**：按问题性质把中间过程拆成 thought 单元；原则是“小到 LM 能生成有希望的多样样本，大到 LM 能评估其解题前景”。论文给出的粒度：Crosswords 是若干词、Game of 24 是一行等式、Creative Writing 是一段写作计划。（证据：`§3 p.3；Table 1 p.5`，证据等级：source）
- **Thought generator 的两种策略**：(a) 从 CoT prompt i.i.d. 采样：z(j) ~ pθ^CoT(zi+1|s)，适合 thought 空间丰富（如整段写作计划），样本多样性好；(b) 用 propose prompt 在同一个上下文里一次提出多个候选 [z(1),...,z(k)] ~ pθ^propose，适合 thought 空间受约束（如一行等式或一个词），避免重复。（证据：`§3 p.3–4（第 2 点及两条公式）`，证据等级：source）
- **State evaluator 的两种策略**：(a) 独立估值：V(pθ,S)(s) ~ pθ^value(v|s)，用 value prompt 产生标量或 sure/likely/impossible 分类，可结合少量 lookahead 模拟与常识；(b) 候选间投票：V(pθ,S)(s)=1[s=s*]，s* ~ pθ^vote(s*|S)，让 LM 比较多个部分解后选出最有希望的一个。两种策略都可以多次采样以换取更稳健的启发式；作者明确说估值不必完美，只需近似有用。（证据：`§3 p.3–4（第 3 点及两条公式）`，证据等级：source）
- **BFS / DFS 搜索与回溯**：Algorithm 1（ToT-BFS）：S0={x}；每步对每个状态生成 k 个候选得到 St'，用 V 打分后保留 b 个最优状态，T 步后从最优状态生成最终输出。Algorithm 2（ToT-DFS）：对当前状态的候选按估值排序，若 V(s')>vth 则递归，否则剪枝并回溯到父状态；t>T 时记录输出。论文只实现这两种，A*/MCTS 留作 future work。（证据：`§3 p.4；Algorithm 1/2 p.4`，证据等级：source）
- **用 LM 自评作为搜索启发式**：传统搜索启发式要么由人编程（如 DeepBlue），要么从数据学习（如 AlphaGo）；论文提出第三种：让 LM 用语言显式推理状态价值（value prompt 或 vote prompt），并把这种“deliberate heuristic”接入 BFS/DFS。作者声称它比编程规则更灵活、比学习模型更省样本。（证据：`§1 p.2；§3 p.3–4`，证据等级：source）
- **把 IO/CoT/CoT-SC/self-refinement 视为受限树**：论文提出概念性统一：IO 是深度 0 的树，CoT 是宽度 1 的单链，CoT-SC 是 k 条独立链的集成，self-refinement 是在旧 thought 上继续生成；ToT 通过深度与宽度参数推广它们。这是概念论证，不是实验结论。（证据：`§3 p.4（Conceptually 段）；§4.2 p.7（refinement 作为第三种 thought generator 的“作者认为”）`，证据等级：inference）

**实验与结果**：
- 设置：Game of 24：从 4nums.com 的 1,362 个游戏中取人类解题时间较难的 901–1,000 共 100 个；成功定义为用四个输入数字各一次、通过 +-*/ 得到 24 的合法等式；GPT-4 Chat Completion，temperature 0.7，实验时间 2023-05-05 至 05-16；IO 5-shot；CoT 在输入输出间加 3 个中间等式；每个游戏采样 100 次求平均；CoT-SC k=100；IO+Refine 最多 10 轮并使用 groundtruth 反馈；ToT 用 BFS、b=5、propose prompt、每个候选采样 3 次 sure/maybe/impossible 估值。；基线：IO prompt、CoT prompt、CoT-SC (k=100)、IO + Refine (k=10)、IO best-of-100、CoT best-of-100；指标：success rate（100 个游戏）；结果：IO 7.3%、CoT 4.0%、CoT-SC 9.0%、ToT b=1 45%、ToT b=5 74%、IO+Refine 27%、IO best-of-100 33%、CoT best-of-100 49%。错误分析：约 60% 的 CoT 样本在第一步（前三个词，如“4 + 9”）就失败，说明左到右解码的问题。（§4.1 p.5–6；Table 2 p.6；Fig. 3 p.6）
- 设置：Creative Writing：从 randomwordgenerator.com 采样随机句子组成 100 个输入，每个输入 4 句话，要求输出 4 段、每段分别以输入句子结尾；没有 groundtruth；GPT-4 zero-shot IO/CoT，每个任务 10 个样本；iterative-refine k≤5；ToT 深度 2（1 个中间 thought 步），k=5 个 plan、投票 5 次选最佳，再 k=5 个 passage、投票 5 次，b=1；自动指标为 GPT-4 1–10 连贯性打分（每个输出 5 次取平均，平均标准差约 0.56），人工指标为作者子集在 100 对 CoT/ToT 输出上做盲评。；基线：IO、CoT、iterative-refine；指标：GPT-4 coherency score（1–10）；人类 pairwise preference；结果：ToT 7.56、IO 6.19、CoT 6.93；人工比较 ToT 优于 CoT 41/100，CoT 优于 ToT 21/100，38 对被认为“similarly coherent”；refine 后 IO 从 6.19 升到 7.67、ToT 从 7.56 升到 7.91。（§4.2 p.6–7；Fig. 5 p.7）
- 设置：Mini Crosswords：GooBix 的 156 个 5×5 小填字游戏，测试用 20 个（索引 1,6,...,91,96），prompt 用 136,141,146,151,156；输入是 5 条横向与 5 条纵向线索，输出 25 个字母；IO 5-shot，CoT 额外给出 h1..5、v1..5 的中间词；每个 prompt 10 个样本；ToT 用 DFS，后续 thought 不允许改动已填词/字母，最多 10 个中间步、100 个搜索步，propose prompt 采样 5 次并聚合置信度；状态评估把已有 thought 转成剩余线索的字母约束，若任一剩余线索“impossible”就剪枝回溯；输出取最深的已探索状态。；基线：IO、CoT；以及 ToT 的 +best state（oracle 选状态）、-prune、-backtrack 消融；指标：letter / word / game success rate（每局 25 个字母、10 个词）；结果：IO 38.7 / 14 / 0；CoT 40.6 / 15.6 / 1；ToT 78 / 60 / 20（解出 4/20 局）；+best state 82.4 / 67.5 / 35（7/20 局）；-prune 65.4 / 41.5 / 5；-backtrack 54.6 / 20 / 5。（§4.3 p.7–8；Table 3 p.7）
- 设置：附录 B.2：GPT-3.5-turbo 在 Game of 24 与 Creative Writing 上重复 ToT；Game of 24 把 1-shot propose 改成 3-shot；另做生成/评估模型交叉实验（GPT-4 生成 + GPT-3.5 评估；GPT-3.5 生成 + GPT-4 评估）。；基线：同任务的 IO/CoT；GPT-4 版 ToT；指标：success rate / GPT-4 coherency score；结果：Game of 24：GPT-3.5 ToT 19% vs GPT-4 ToT 74%；GPT-4 生成 + GPT-3.5 评估 64%，GPT-3.5 生成 + GPT-4 评估 31%，作者据此认为瓶颈在 thought generation 而非评估。Creative Writing：GPT-3.5 IO 4.47、CoT 5.16、ToT 6.62。（Appendix B.2 p.14；Table 5/6 p.13）
- 设置：附录 B.1：在 GSM8K test 与 StrategyQA dev 各随机取 100 题，套用通用 zero-shot ToT-BFS（先采样 5 个解题策略并投票选最佳，再基于最佳策略采样 5 个答案并投票）。；基线：IO、CoT（zero-shot 同格式）；指标：accuracy；结果：GSM8K：IO 51、CoT 86、ToT 90；StrategyQA：IO 73、CoT 82、ToT 83。作者承认提升很小，因为 GPT-4+CoT 在这些任务上已很强，StrategyQA 的瓶颈是外部知识而非推理。（Appendix B.1 p.13–14；Table 4 p.13）
- 设置：附录 B.3：按 GPT-4 当时的 API 价格统计每 case 的生成/提示 token 与美元成本；Game of 24 与 Creative Writing 都计算。；基线：IO、CoT、各自 best-of-100（Game of 24）；指标：generate/prompt tokens、cost per case、success rate；结果：Game of 24：IO best-of-100 1.8k/1.0k、$0.13、33%；CoT best-of-100 6.7k/2.2k、$0.47、49%；ToT 5.5k/1.4k、$0.74、74%。Creative Writing：IO 0.9k/0.4k、$0.06；CoT 0.9k/0.4k、$0.07；ToT 4k/2.9k、$0.32。作者总结 ToT 可能比 CoT 多 5–100 倍生成 token，并给出按任务难度选择 ToT 的建议。（Appendix B.3 p.14；Table 7/8 p.14）

**作者明说的局限**：
- 作者明说：ToT 这类 deliberate search 对 GPT-4 已经擅长的任务可能并不必要；本文只探索了三个相对简单、专门用来挑战 GPT-4 的任务，属于 initial step（§6 p.9）。
- 资源成本显著更高：需要更多 GPT-4 API 调用，可能比 CoT 多 5–100 倍生成 token；作者把性能-成本权衡交给使用者通过 beam size、vote 次数、few-shot/zero-shot、模型选择来调节（§6 p.9；Appendix B.3 p.14）。
- 只使用 off-the-shelf LM，没有为 ToT 式高层决策做微调；作者把 ToT-style high-level counterfactual decision making 的训练留作 future work（§6 p.9）。
- 只实现 BFS 与 DFS 两种简单搜索；A*、MCTS 等更高级搜索明确留作 future work（§3 p.4；§6 p.9）。
- 状态评估器不完美：在 Mini Crosswords 中，即使游戏实际可解，评估器也可能把某些词判为 impossible 而错误剪枝；作者归因于 5×5 填字包含 GPT-4 不认识的罕见/废弃词，并指出更好的 DFS 剪枝启发式至关重要（§4.3 p.8；footnote 2 p.8）。
- DFS 的输出启发式过于简单（取最深的已探索状态）；改用 oracle best state 后从 4/20 局提升到 7/20 局，说明论文报告的 ToT 数字还受输出选择策略限制（§4.3 p.7–8；Table 3 p.7）。
- Creative Writing 没有 groundtruth；自动连贯性分数是 GPT-4 的 1–10 打分，作者承认可能有噪声；人工盲评只覆盖 100 对、由作者子集完成，未报告标注者间一致性（§4.2 p.6–7）。
- 评测规模较小且没有报告方差/置信区间：Game of 24 100 局、Creative Writing 100 题、Mini Crosswords 20 局；所有结果都是单一设置下的点估计，无法判断统计显著性（由表格与正文报告方式推断）。
- 模型覆盖有限：主结果是 GPT-4（2023 年 5 月），附录只补 GPT-3.5-turbo；GPT-3.5 的 Game of 24 ToT 只有 19%，说明方法收益依赖生成模型能力（§6 p.9；Appendix B.2 p.14）。
- 论文对“generality / modularity / adaptability / convenience”的四个好处主要是概念论证；实验只覆盖两种搜索、三种任务，不能证明对所有问题类型都成立（§3 p.4；§4 p.4–5）。

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-session-core`、`kiana-session`、`kiana-compaction`

**Kiana 当前状态**：Kiana 没有 ToT 式的推理时搜索，但已有可复用的树与隔离执行原语。(1) kiana-agent-core 的 run_loop 是单路径循环：外层 'outer: loop 每轮从 has_more_tool_calls=true 开始，内层 while 每次迭代只发起一次 provider 请求并把 assistant/tool 消息追加到同一个 context；没有候选生成、状态打分、兄弟分支或回溯。budget 只按 turn/token/cost/wallClock 做上限，loop_guard 只对连续重复工具调用/动作停滞发 reminder 或 stop，二者都不是搜索启发式。(2) kiana-session-core 的会话文件本身就是 append-only 树：每个条目有 id/parentId，leaf 指针标记当前位置；提供 get_branch（沿 parentId 回溯）、branch（只移动 leaf）、branch_with_summary、create_branched_session。这些是用户/扩展驱动的树导航与分支编辑，不是模型驱动的候选搜索。(3) kiana-session 的 AgentSession::navigate_tree 由交互模式或扩展显式调用；导航前可用 kiana-compaction 的 generate_branch_summary 把被放弃分支压成 branch_summary，再移动 leaf。kiana-session 还包含 subagent runtime、Work 账本（WorkRecord、WorkGraph）和隔离工作区（Shared/Worktree/CowClone），可承载并行候选执行，但 WorkGraph 文档明确“不引入调度器或队列”，当前没有 ToT/BFS/DFS 控制器。(4) kiana-ai 的 StreamOptions 暴露 temperature 与 sampling_params，单请求层可以采样多个候选，但 agent loop 没有消费多候选的编排。已检索 crates/kiana-agent-core/src/{agent_loop,budget,loop_guard}.rs、crates/kiana-session-core/src/session_manager.rs、crates/kiana-session/src/{agent_session/*,subagent/*}、crates/kiana-compaction/src/branch_summarization.rs、crates/kiana-durable/src/session/forks.rs、crates/kiana-ai/src/types.rs；未找到 ToT 式候选树搜索、价值函数或自动回溯实现。（证据：`crates/kiana-agent-core/src/agent_loop.rs:623；crates/kiana-agent-core/src/agent_loop.rs:639；crates/kiana-agent-core/src/agent_loop.rs:645；crates/kiana-agent-core/src/agent_loop.rs:646；crates/kiana-session-core/src/session_manager.rs:5；crates/kiana-session-core/src/session_manager.rs:6019；crates/kiana-session-core/src/session_manager.rs:6410；crates/kiana-session-core/src/session_manager.rs:6436；crates/kiana-session-core/src/session_manager.rs:6497；crates/kiana-session/src/agent_session/navigation.rs:20-24；crates/kiana-session/src/agent_session/navigation.rs:24；crates/kiana-session/src/subagent/runtime.rs:4；crates/kiana-session/src/subagent/work_store.rs:1；crates/kiana-session/src/subagent/isolation.rs:76；crates/kiana-session/src/subagent/work_graph.rs:8；crates/kiana-compaction/src/branch_summarization.rs:1；crates/kiana-durable/src/session/forks.rs:1；crates/kiana-durable/src/session/forks.rs:109；crates/kiana-ai/src/types.rs:1672；crates/kiana-ai/src/types.rs:1674`）

**与 Kiana 问题的契合**：中等偏概念性，不宜直接移植。论文针对的是单模型、纯语言推理中 token 级左到右决策无法探索/前瞻/回溯的问题；Kiana 的 agent loop 确实一次只沿一条上下文前进，但它的决策单元是工具调用，环境（编译器、测试、lint、用户）会提供外部反馈，很多 coding 任务有可执行验证。论文的 state evaluator 因此可以被真实测试替代：这降低了对 LLM 自评的依赖，也削弱了 ToT 相对“直接执行 + 测试反馈 + 重试”的独特收益。另一方面，Kiana 的会话树（id/parentId + leaf）、branch summary、subagent 隔离工作区与 Work 账本已经提供了实现候选分支、剪枝与回溯的底层原语，缺的是受预算约束的搜索控制器和统一评估器接口。若引入，应作为 opt-in 的规划层（少量候选、显式预算、可执行评估、隔离副作用），而不是替换 run_loop；直接移植会改变事件顺序、请求形状与 provider 调用次数，违反行为保真约束。因此与当前产品闭环的贴合度是 medium：设计词汇有价值，近期落地成本与风险高。

**可迁移**：
- 显式候选状态 + 先评估后承诺：在进入长工具链或高风险多文件修改前，把“尚未执行的计划”作为 thought，用 propose prompt 生成 k=2–3 个候选，再用 value/vote 选一个；落点应是 kiana-agent-core 的请求前规划阶段或 kiana-session 的扩展/命令层，保持 run_loop 的单路径执行语义不变。论文依据：§3 p.3–4 的 thought generator 与 state evaluator。
- 复用会话树作为候选存储：每个候选计划对应一个 session 分支（append 到不同 parentId），用 get_branch 取路径快照、branch 切换 leaf；被淘汰的分支用 branch_with_summary 压缩成 branch_summary 而不是删除，保留可审计轨迹。Kiana 已有 id/parentId 树与 branch API（session_manager.rs:5,6019,6410,6436），不需要新造树结构。
- 评估器优先用可执行证据：把 value prompt 的 sure/likely/impossible 映射为 continue/retry/abort，但分数首先来自测试、typecheck、lint、编译或工具结果；只有无法执行验证的规划选择才用 LLM vote。这样既保留 ToT 的“评估状态再展开”机制，又避免论文 crosswords 中评估器错误剪枝的问题（p.8）。
- 预算化搜索：把论文的 T（最大搜索步数）与 b（beam width）映射到 Kiana 已有的 turn/token/cost/wallClock budget 和 loop_guard 阈值；首版只做 b=1、深度≤2 的保守配置，并设置早停（找到可接受候选即停止）。论文自己建议只在 CoT 挣扎的任务上用 ToT，并要求按资源约束配置 beam/vote（Appendix B.3 p.14）。
- 对涉及副作用的候选使用隔离执行：如果候选包含文件修改或命令执行，复用 kiana-session/subagent 的 IsolationMode（Worktree/CowClone）与 Work 账本在隔离工作区跑候选，比较 delta/patch 后再合并；这是把论文的“thought 搜索”适配到“动作后果”的推断性方案，不是论文验证过的机制（inference）。
- thought 粒度按 coding 任务重新设计：借鉴 §3 p.3 的“小到能生成、大到能评估”，把 thought 定为“一段可评审的修改计划 / 一组相关 edit hunk / 一个待验证假设”，而不是单条 token 或整个仓库级重构；粒度选择本身就是 ToT 实例化的关键设计决策。
- 只在困难或高不确定性任务上启用：论文明确说对 GPT-4 已擅长的任务 ToT 可能不必要（§6 p.9；Appendix B.3 p.14）；Kiana 可以按任务类型、历史失败率、工具反馈不确定度做 gating，默认保持现有单路径行为。

**不适合迁移**：
- 不要把 ToT-BFS/DFS 直接塞进 kiana-agent-core 的 run_loop 作为默认路径：Kiana 的产品目标是行为级对齐 TS 参照实现，事件顺序、消息序列、JSON 键序、provider 请求形状都是保真契约；多候选请求会改变这些可观察行为，属于架构级变更，必须先有 ADR、兼容方案与回滚路径。
- 不要搜索已执行的工具动作：论文的树节点是语言 thought，不是有副作用的动作；Kiana 的 bash/edit/write 会修改文件、启动进程或访问网络，无隔离地分支执行会产生重复副作用、文件冲突和难以回滚的状态。只能在 plan/thought 层搜索，或在隔离工作区中执行。
- 不要把 LLM 自评当作唯一或主要价值函数：论文自己的 Mini Crosswords 消融显示 evaluator 会把可解状态错误剪枝（§4.3 p.8；footnote 2 p.8），且 GPT-3.5 生成 + GPT-4 评估只有 31%，说明评估救不了弱生成（Appendix B.2 p.14）。Kiana 有真实测试/编译结果时，用 LLM 自评替代可执行证据是退化。
- 不要为 ToT 新建独立 runtime、WorkStore 或 Context Compiler：Kiana 已有 agent loop、session 树、subagent runtime、Work 账本和 compaction；再建一套会重复状态所有权，违反协议中“不要重复 Runtime / 重复 WorkStore / 重复 Context Compiler”的反证要求。
- 不要把搜索元数据写进会话 JSONL：会话文件是跨语言（TS Kiana ↔ Rust）逐字节兼容的持久化格式，新增字段、改变键序或数字格式会破坏兼容性（session_manager.rs:5-8 的模块约束）。搜索前沿、value、beam 等状态应放在内存或独立的 durable 文档中，不进入用户会话格式。
- 不要照搬论文的任务特定 prompt 与 few-shot 轨迹：Game of 24 的 propose/value prompt、Crosswords 的 DFS 约束、Creative Writing 的 vote prompt 都是任务特定模板；Kiana 的提示词与模板属于行为保真契约，应通过现有资源/模板机制演进，不能直接复制。
- 不要把 74% vs 4% 当作通用收益承诺：这是 GPT-4（2023 年 5 月）、三个作者设计的任务、100/100/20 个样本下的结果；论文自己的成本表显示 ToT 每 case $0.74、可能 5–100 倍生成 token（Table 7/8 p.14），而 coding agent 的任务分布、上下文长度和工具反馈都不同，不能外推。
- 不要引入论文未实现的 A*/MCTS 或无限宽度搜索：论文只验证 BFS/DFS（§3 p.4；§6 p.9），A*/MCTS 是 future work；在 Kiana 的单线程 LocalSet、长会话和预算约束下，未经验证的搜索算法会放大延迟与状态一致性风险。

**证据与版本风险**：
- 版本口径：manifest.version 写“未标注版本（按提交包）”，但 PDF 首页明确是 arXiv:2305.10601v2（3 Dec 2023）；引用时应以 PDF/arXiv v2 为准。
- 源包与 PDF 的抽样一致性：标题、Table 2（74%/4.0%）、Table 3（78/60/20）、Table 7（5.5k/1.4k/$0.74）一致；但 main.tex 中保留注释掉的旧数字（78%、4.2k/11k/$0.58），与正文 Table 7 不同，不能引用注释内容；本次未做逐行全文 diff，只做了关键位置抽样。
- 74% vs 4% 不是等算力比较：ToT 的 74% 使用了多候选、多次估值；论文自己的 best-of-100 CoT 为 49%、成本 $0.47，而 ToT 为 $0.74（Table 2 p.6；Table 7 p.14）。引用“巨大提升”时必须同时给出算力/成本口径。
- 任务选择偏差：三个任务由作者设计，作者承认它们是相对简单、专门挑战 GPT-4 的任务，且 GPT-4 已擅长的任务不需要 ToT（§6 p.9；Appendix B.1 p.13–14）；不能把结果外推到一般 NLP 或 coding 任务。
- 模型与时间特定：主结果来自 2023 年 5 月的 GPT-4 API 与固定 prompt/temperature，附录只补 GPT-3.5；当前模型的能力分布已变化，且论文未测试开源模型（Appendix B.2 p.14；§6 p.9）。
- 统计强度不足：Game of 24 100 局、Creative Writing 100 题、Crosswords 20 局；未报告方差、置信区间或显著性检验，表格是点估计（由报告方式推断，不是作者明说）。
- 评估器可靠性风险：Mini Crosswords 的剪枝会错误排除可解状态，论文自己也说更好的启发式至关重要（§4.3 p.8；footnote 2 p.8）；把 LM value/vote 当作通用 evaluator 缺乏跨任务证据。
- Creative Writing 指标噪声：没有 groundtruth，自动分数是 GPT-4 1–10 打分（5 次平均，std 约 0.56），人工盲评仅 100 对且由作者子集完成，未报告 inter-annotator agreement（§4.2 p.6–7）。
- “Generality/Modularity/Adaptability”主要是概念论证：只实测 BFS/DFS 与三个任务，A*/MCTS 未实现（§3 p.4；§6 p.9）；不能把框架的模块化声明当作已验证的通用收益。
- 外部效度缺口：论文是纯语言推理、无工具/环境交互、无真实文件副作用；Kiana 是 coding agent，有测试、编译器和持久化状态。论文没有证据证明 ToT 在工具型 agent 上能带来同等收益，这是最大的迁移证据缺口。

#### arXiv-2305.16291

**标题**：Voyager: An Open-Ended Embodied Agent with Large Language Models

- **作者**：Guanzhi Wang, Yuqi Xie, Yunfan Jiang, Ajay Mandlekar, Chaowei Xiao, Yuke Zhu, Linxi Fan, Anima Anandkumar
- **年份 / 发表**：2023 / NeurIPS 2023（推断：源包使用 neurips_2023.sty 的 preprint 模式；PDF 未出现会议 footer，正文未声明录用）
- **arXiv / 版本**：`2305.16291` v2（PDF 首页：arXiv:2305.16291v2 [cs.AI] 19 Oct 2023；源包 mtime 2023-10-20；manifest.version 标注为“未标注版本（按提交包）”）
- **本地路径**：`reference_paper/arXiv-2305.16291.tar.gz`；PDF：`reference_paper/pdf/2305.16291.pdf`
- **分类**：规划、反思、学习与自主决策；**相关性**：medium

**原始问题**：论文针对的是开放式具身环境中的终身学习问题：此前的 LLM agent 能生成计划或可执行策略，但不是能长期积累、更新、迁移知识的 lifelong learner。经典 RL/模仿学习在原始动作空间上难以系统探索、可解释性差且泛化困难；已有的 LLM agent（ReAct、Reflexion、AutoGPT 等）缺少三件事：(1) 依据当前技能水平和世界状态提出合适任务；(2) 依据环境反馈改进技能并把掌握技能写入记忆；(3) 无人类干预地持续探索。论文以 Minecraft 为例：没有预设终局目标，玩家需要在程序生成的 3D 地形中探索、采集资源并沿 tech tree 前进，因此需要自动课程、可复用技能与迭代纠错三者结合（§1 p.2）。

**方法**：Voyager 由三个模块组成，全部通过 blackbox GPT-4/GPT-3.5 的 in-context prompting 驱动，不做梯度更新，也不访问模型参数。(1) Automatic Curriculum：以“发现尽可能多的不同事物”为总目标，把 agent 当前状态（inventory、equipment、nearby blocks/entities、biome、time、health/hunger、position）、已完成/失败任务以及 GPT-3.5 自问自答的补充上下文输入 GPT-4，逐步提出复杂度合适的下一个任务；warm-up schedule 按已完成任务数逐步暴露更多状态字段（§2.1 p.3–4；§A.3 p.20–23；Table A.1 p.20）。(2) Skill Library：把每个被验证成功的技能表示为可执行 JavaScript 程序；用 GPT-3.5 生成程序描述，用 text-embedding-ada-002 对描述做 embedding 作为键，程序本体作为值；新任务到来时，把 GPT-3.5 给出的解题建议与环境反馈拼接为查询，检索 top-5 相关技能放入提示，复杂技能可由简单程序组合而成（§2.2 p.4；Fig. 4 p.4）。(3) Iterative Prompting：每轮生成代码后执行，收集环境反馈（控制原语中的 bot.chat 输出）与解释器执行错误，再由独立的 GPT-4 critic 做 self-verification，输出成功布尔值与失败 critique；失败则把上一轮代码、反馈、错误、critique 一并送回 GPT-4 继续改，最多 4 轮；成功后把该程序加入技能库并向课程请求下一个任务，失败则把任务记为 failed 并换任务（§2.3 p.5–6；Pseudocode p.19）。按其 pseudocode 可归纳出如下状态模型（此形式化为 inference，论文本身没有编号公式）：agent state s_t、探索进度 P_t=(completed_t, failed_t)、课程 τ_t=Curriculum(s_t,P_t)、技能库 M={(description_i, embed_i, code_i)}、检索 R=top5(sim(embed(q_t), embed_i))、critic 给出 (success_t, critique_t)，成功则 M←M∪{(desc(code), embed(desc), code)}。论文没有编号公式或显式目标函数；方法本身以自然语言算法和 pseudocode 给出（§A.1 p.19）。

**关键机制**：
- **Automatic Curriculum（基于状态与探索进度的自动课程）**：GPT-4 接收四类输入：鼓励多样性并约束可完成性的 directives；agent 当前状态（inventory、equipment、附近方块/实体、biome、time、health/hunger、position）；此前完成/失败的任务；GPT-3.5 自问自答的补充上下文。课程自底向上提出下一个任务，requiring 输出 chain-of-thought reasoning 后再给出任务。warm-up schedule 在完成任务数达到 0/5/7/10/15 时逐步加入 nearby entities、full inventory、recently seen blocks、biome、health/hunger/time、additional context；课程 temperature=0.1 以增加多样性。（证据：`§2.1 p.3–4；§A.3 p.20–21；Table A.1 p.20；§3.1 p.6；Pseudocode p.19`，证据等级：source）
- **Skill Library（可执行代码技能库与 embedding 检索）**：每个技能是一个可复用的 JavaScript 程序，由 GPT-4 生成并用 self-verification 验证成功后加入技能库。GPT-3.5 为程序生成描述，描述经 text-embedding-ada-002 变成向量作为键，程序本体作为值，形成 vector database（Fig. 4 上）。新任务时，先用 GPT-3.5 生成解题建议，再与 environment feedback 拼接为查询，用 embedding 相似度取 top-5 技能放入代码生成提示（Fig. 4 下）。技能可组合：提示词要求生成的函数 generic and reusable，以便后续被更复杂函数复用。（证据：`§2.2 p.4；Fig. 4 p.4；§3.1 p.6；§B.4.4 p.42；Table A.4 p.42`，证据等级：source）
- **Iterative Prompting Mechanism（环境反馈+执行错误+critic 的迭代纠错）**：每轮把任务、当前状态、检索到的技能、上一轮代码、environment feedback（chat log）、execution errors、critique、chain-of-thought 指令送入 GPT-4 生成代码；执行后把新的反馈/错误与 critic 结果带入下一轮。最多 4 轮代码生成；成功则 add_skill 并 add_completed_task，失败则 add_failed_task 并让课程换任务。（证据：`§2.3 p.5–6；Fig. 5 p.5；Fig. 6 p.6；Pseudocode p.19；§B.3 p.39`，证据等级：source）
- **Self-Verification（独立 GPT-4 critic 判定任务成功并给 critique）**：不手工为每个课程任务写 success checker，而是实例化另一个 GPT-4 agent：输入 agent state（去掉 recently seen blocks 与 nearby entities）、任务、task context、few-shot 示例，先用 chain-of-thought 推理成败，再输出布尔值，失败时给 critique。作者声称这比 Reflexion 的 self-reflection 更全面，因为同时检查成功与反思错误。critic 也会出错，例如把 spider string 误判为击杀蜘蛛的成功信号。（证据：`§2.3 p.5；Fig. 6 p.6；§A.5 p.35–37；§4 p.10`，证据等级：source）
- **Code as Action Space（以可执行程序而非低层动作为动作空间）**：控制原语由作者用 Mineflayer JavaScript API 封装（exploreUntil、mineBlock、craftItem、placeItem、smeltItem、killMob、getItemFromChest、depositItemIntoChest 等），GPT-4 生成调用这些原语的 JavaScript 程序。程序天然表达 temporally extended、compositional 的行为，且可被技能库复用；论文强调只依赖 blackbox LLM 的 prompting/in-context learning，不需要 fine-tuning。（证据：`§1 p.2；§2 p.3；§A.4.1 p.24–26；§A.4.3 p.32–34`，证据等级：source）

**实验与结果**：
- 设置：Minecraft 环境基于 MineDojo，控制使用 Mineflayer JavaScript API；LLM 为 gpt-4-0314、gpt-3.5-turbo-0301，embedding 为 text-embedding-ada-002；所有 temperature=0，仅 automatic curriculum 用 0.1；每方法 3 个 trial；探索实验最大 160 个 prompting iterations；代码生成失败最多 4 轮后换任务；bot 死亡后在最近地面复活并保留 inventory。；基线：ReAct、Reflexion、AutoGPT 三个代表性 LLM agent，均按 MineDojo/Mineflayer 重新实现以适配本实验；AutoGPT 用 GPT-4 做子目标分解，并有 4 轮代码生成/3 次 refine 的预算。；指标：发现的 unique items 数、解锁 tech tree 层级所需的 prompting iterations、地图移动距离/覆盖地形数、零样本未见任务成功率与所需 iterations。；结果：探索：Voyager 在 160 iterations 内发现 63 个 unique items，论文称相对 counterparts 为 3.3×；AutoGPT 明显落后，ReAct/Reflexion 进展很小（§3.3 p.7；Fig. 1 p.1；§B.4.1 p.39–40）。（§3.1 p.6；§3.2 p.6–7；§3.3 p.7；§B.1 p.38；§B.2 p.38）
- 设置：Tech tree mastery 实验：从 wooden tool → stone tool → iron tool → diamond tool 逐层解锁，统计 3 次 trial 中成功次数与平均 prompting iterations，上限 160。；基线：ReAct、Reflexion、AutoGPT、Voyager w/o Skill Library，与完整 Voyager 对比。；指标：各层级解锁的 trial 成功比例（x/3）与平均 prompting iterations（越少越好）。；结果：Voyager：wooden 6±2 (3/3)、stone 11±2 (3/3)、iron 21±7 (3/3)、diamond 102 (1/3)；AutoGPT：92±72 (3/3)、94±72 (3/3)、135±103 (3/3)、0/3；Voyager w/o Skill Library：7±2、9±4、29±11、0/3；ReAct 与 Reflexion 全部 0/3。由此得到木质 15.3×、石质 8.5×、铁质 6.4× 更快的说法，且 Voyager 是唯一解锁 diamond 的方法。（§3.3 p.7；Table 1 p.7；Fig. 2 p.1）
- 设置：地图覆盖实验：在三个 trial 中记录 agent 移动轨迹与经过的 biome，并用最小包围圆估计覆盖范围。；基线：同 ReAct、Reflexion、AutoGPT。；指标：移动距离与地形覆盖（biome 列表/轨迹图）。；结果：论文称 Voyager 的导航距离比 baselines 长 2.3×，能穿越多种地形；baseline 常被困在局部区域。附录列出各 trial 的具体 biome 列表，但无逐 trial 距离表。（§3.3 p.7；Fig. 7 p.7；§B.4.2 p.41）
- 设置：零样本泛化实验：清空 inventory，重置到新实例化的世界，给 4 个未见任务（Diamond Pickaxe、Golden Sword、Lava Bucket、Compass），每个任务最多 50 prompting iterations，3 次 trial。；基线：ReAct、Reflexion、AutoGPT、AutoGPT + Voyager skill library、Voyager w/o Skill Library。；指标：任务成功率（x/3）与平均 prompting iterations。；结果：Voyager：19±3 (3/3)、18±7 (3/3)、21±5 (3/3)、18±2 (3/3)；Voyager w/o Skill Library：36 (2/3)、30±9 (3/3)、27±9 (3/3)、26±3 (3/3)；AutoGPT 全部 0/3；AutoGPT + 技能库：39 (1/3)、30 (1/3)、0/3、30 (2/3)。论文据此称技能库是 plug-and-play asset，可提升其他方法。（§3.3 p.8；Table 2 p.8；§B.4.3 p.41–42）
- 设置：消融 6 个设计选择：automatic curriculum（换成 manual 或 random）、skill library、environment feedback、execution errors、self-verification、代码生成模型（GPT-4 vs GPT-3.5）；random curriculum 从 Voyager 获得的 101 个物品中随机选任务。；基线：完整 Voyager 与各消融变体，比较探索曲线/发现物品数。；指标：unique items discovered（相对完整模型的百分比变化）。；结果：随机课程使发现物品数下降 93%；去掉 self-verification 下降 73%（作者称其为所有反馈类型中最重要的）；GPT-3.5 替代 GPT-4 代码生成后 unique items 少 5.7×；去掉 skill library 在后期出现 plateau；manual curriculum 不如 automatic curriculum（正文未给具体数字）。（§3.4 p.8–9；Fig. 9 p.9；§B.3 p.39）
- 设置：技能检索评估：309 个查询样本，检查 top-k 检索是否命中相关技能；提示中实际使用 top-5 技能。；基线：无直接对照组；报告 top-1 至 top-5 准确率。；指标：Top-k retrieval accuracy（%）。；结果：Top-1 80.2±3.0、Top-2 89.3±1.8、Top-3 93.2±0.7、Top-4 95.2±1.8、Top-5 96.5±0.3；作者据此称检索可靠。（§B.4.4 p.42；Table A.4 p.42）
- 设置：模型版本鲁棒性：主实验用 gpt-4-0314，追加用 gpt-4-0613 运行同一套实验。；基线：gpt-4-0314 vs gpt-4-0613。；指标：探索性能曲线（Fig. A.4）。；结果：作者称两者性能大致相同，因此 Voyager 对模型版本变化鲁棒；正文未给逐项数值表。（§B.4.5 p.42；Fig. A.4 p.42）

**作者明说的局限**：
- 成本：GPT-4 API 比 GPT-3.5 贵 15×；作者明确表示 Voyager 依赖 GPT-4 在代码生成质量上的跃升，GPT-3.5 与当时的开源 LLM 无法提供同等能力（§4 p.10）。
- 不准确性：尽管有迭代提示，agent 仍会卡住并无法生成正确技能；self-verification 也会失败，例如未把 spider string 识别为击杀蜘蛛的成功信号（§4 p.10）。
- 幻觉：automatic curriculum 会提出游戏中不存在的物品（如 copper sword、copper chestplate）；代码生成会用 cobblestone 作为无效燃料，或调用未提供的控制原语，导致执行错误（§4 p.10）。
- 无视觉感知：当时 GPT-4 API 仅文本，Voyager 不能直接感知 3D 空间；搭建 Nether Portal/房屋等任务需要人类作为 critic 或 curriculum（§3.5 p.9）。
- 实验范围有限：只在一个游戏（Minecraft）中评估，每方法 3 个 trial；部分关键结果无方差或成功率很低（diamond tool 仅 102 iterations、1/3 trial；zero-shot 每任务 3 次）(Table 1 p.7；Table 2 p.8)。
- “缓解灾难性遗忘”是作者对技能组合的解释，论文没有给出直接的遗忘指标或长期持续学习测量（§1 p.2；§2.2 p.4）。
- “首个 LLM-powered embodied lifelong learning agent”是作者的定位性表述，不是实验对照结论（Abstract p.1；§1 p.2；§6 p.11）。

**关联 Kiana 模块**：`kiana-resources`、`kiana-memory`、`kiana-agent-core`、`kiana-codemode`

**Kiana 当前状态**：Kiana 已有“静态技能索引 + 模型按名调用”的机制，但没有 Voyager 式“验证成功后自动写入、按 embedding 检索”的技能库。kiana-resources 从 SKILL.md 发现技能，把 name/description/location 渲染进 system prompt（预算不足时从尾部丢弃非 bundled 条目），skill 工具按精确 name 查找并加载正文；paths 只按已触达文件的 glob 控制可见性，没有向量召回。kiana-memory 有跨会话记忆与召回，但选择器是模型 side query（最多 5 条），失败/超时回退关键词+路径启发式，不是 embedding 相似度；自动抽取默认关闭，也不以“任务验证成功”为写入条件。kiana-agent-core 的循环把工具结果与执行错误作为 tool result 回给模型，loop_guard 只按重复/stagnation 计数 Warn/Stop，没有独立 critic 判断任务是否完成。kiana-codemode 能在沙箱执行模型生成的 JavaScript 并回传嵌套工具调用/结果，但脚本不会持久化为可复用技能。自动课程（curriculum）与 self-verification 在 crates/ 的 Rust 源码中检索无对应实现（检索过 crates/kiana-agent-core/src、crates/kiana-resources/src、crates/kiana-memory/src、crates/kiana-codemode/src）。（证据：`crates/kiana-resources/src/skills/prompt.rs:136-175；crates/kiana-resources/src/system_prompt.rs:404-409；crates/kiana-resources/src/skills/tool.rs:151-161；crates/kiana-resources/src/skills/definition.rs:297-321；crates/kiana-memory/src/recall.rs:260-289；crates/kiana-memory/src/recall.rs:504-559；crates/kiana-memory/src/extract.rs:735；crates/kiana-memory/src/config.rs:189；crates/kiana-agent-core/src/loop_guard.rs:1-26；crates/kiana-agent-core/src/agent_loop.rs:2729-2746；crates/kiana-builtin-extensions/src/codemode/execute.rs:1452`）

**与 Kiana 问题的契合**：中等相关。Voyager 解决的是无人类目标的开放式探索与终身技能积累，Kiana 的目标由用户/CLI 指定，没有 Minecraft 式世界状态、tech tree 或可行性模拟；两者的重合点在三个子系统：技能/记忆的持久化与检索、工具执行反馈循环、以及成功验证后的知识固化。Kiana 已有技能索引（kiana-resources）、tool-result 反馈（kiana-agent-core）与跨会话记忆抽取（kiana-memory），因此论文更适合用来评估“是否需要验证门控、是否需要在预算内做相关性排序、失败尝试如何反馈”这类局部改进，而不是引入新的 runtime 或复制三模块架构。论文证据来自单一游戏、3 次 trial、GPT-4-0314，不能直接外推为编码代理收益。

**可迁移**：
- 把“验证通过才固化”作为记忆/技能晋升的门控：kiana-memory 的 ExtractionJob 当前按 watermark/lease/每日预算扫描已持久化 session（crates/kiana-memory/src/extract.rs:735 起），可在 plan_extraction 前加入 session 级成功信号（测试通过、命令退出码、用户显式确认），只从成功会话抽取过程性记忆；对应 Voyager 的 self-verification 成功后才 add_skill（§2.3 p.6；Pseudocode p.19）。
- 为技能索引增加预算感知的相关性排序：Kiana 当前在预算不足时从尾部丢弃非 bundled 技能（crates/kiana-resources/src/skills/prompt.rs:136-141），可复用现有 BM25 ToolRanker（crates/kiana-builtin-extensions/src/tool_search/tool.rs:92）按任务 query 排序后保留高相关项，而不是引入 embedding/向量库。Voyager 的 top-5 检索（§B.4.4 p.42）只在其自身设置中验证，需在 Kiana 上另做 A/B 测试。
- 把失败尝试的结构化摘要纳入 loop_guard 提醒：Voyager 的 curriculum 显式维护 completed/failed tasks 并据此调整后续任务（§2.1 p.3–4；Pseudocode p.19）；Kiana 的 loop_guard 目前只输出重复/stagnation 提醒（crates/kiana-agent-core/src/loop_guard.rs:1-26），可在同一 run 内记录“试过什么、为何失败”的摘要并在下一次请求前注入，同时保持现有的 toolResult 之后注入顺序约束。
- 优先用确定性验证而非 LLM critic：Voyager 用 GPT-4 critic 是因为 Minecraft 难以给每个任务写低成本 success checker（§2.3 p.5）；编码任务通常有测试、编译或命令退出码，Kiana 可先实现基于真实证据的确定性验证门控，再考虑 LLM critique，以降低成本和误判（该映射是推断，不是论文实验结论）。

**不适合迁移**：
- Automatic Curriculum：它依赖 Minecraft 的可观测状态、tech tree 和任务可行性判断，Kiana 没有对应的环境 simulator/世界状态，任务由用户给定；在 crates/ 检索 curriculum、propose_next_task、next_task 均无命中，强行实现会与现有 session 任务编排重复。
- embedding 技能检索与向量库：kiana-ai 没有 embedding 客户端（仅在 model catalog 的字段说明中出现 type:"embedding"，crates/kiana-ai/src/models/store.rs:120），新增 embedding provider 与向量库会引入依赖、索引一致性和成本问题；论文也没有证明该检索对编码任务有收益。
- 运行时自动写入技能或执行模型生成的技能代码：Kiana 的技能是受信任目录中的 SKILL.md，加载有 source 优先级与权限约束；Voyager 的 JS 技能直接操作游戏环境，若在 Kiana 持久化模型生成代码，会带来权限、审计、可复现性与供应链风险；kiana-codemode 目前只执行、不持久化（crates/kiana-codemode/src/lib.rs:3-16）。
- 4 轮代码生成上限后放弃任务：Voyager 最多 4 轮就切换任务（§2.3 p.6）；Kiana 的循环语义对齐 TS 参照实现，使用预算 max_turns/用户取消（crates/kiana-agent-core/src/budget.rs:115-123），硬编码任务级轮数会改变事件顺序和行为保真。
- 多模态人类反馈与 3D 建筑：依赖视觉 critique 和人类分解课程，与终端编码代理的问题域无关（§3.5 p.9）。

**证据与版本风险**：
- 版本不一致：manifest.version 写“未标注版本（按提交包）”，但 PDF 首页明确为 arXiv:2305.16291v2（19 Oct 2023），源包文件 mtime 为 2023-10-20；未做 v1 与 v2 的逐项 diff，引用以 v2 为准。
- 只有论文与 arXiv 源包，没有 Voyager 实现仓库；技能库的存储/检索实现、critic prompt 之外的系统细节只能依据论文和附录 prompt，无法做源码级验证。
- 实验是单一 Minecraft 环境、每方法 3 个 trial、使用已过时的 gpt-4-0314；结果不能外推为通用 agent 性能或编码代理收益。
- 部分 headline 数字无法从正文表格复算：63 个 unique items 与“3.3×”的对照口径未在正文给出（附录只列各 trial 物品清单，AutoGPT trial 2 本身约 22 个物品）；15.3×/8.5×/6.4× 可由 Table 1 均值比推出，但 AutoGPT 标准差为 72–103，倍数未考虑方差。
- 消融的 -93%、-73%、5.7× 只在正文/图中，未列表格原始计数，无法独立复算；manual curriculum 只有定性结论。
- venue 未确认：仅依据 neurips_2023.sty 的 preprint 模式推断 NeurIPS 2023，PDF 没有会议 footer，正文未声明录用。
- 技能检索评估 309 个样本、top-5 96.5%，但未说明样本构造与查询分布，不能证明该检索策略适用于 Kiana 的技能/工具选择。

#### arXiv-2310.04406

**标题**：Language Agent Tree Search Unifies Reasoning, Acting, and Planning in Language Models

- **作者**：Andy Zhou, Kai Yan, Michal Shlapentokh-Rothman, Haohan Wang, Yu-Xiong Wang
- **年份 / 发表**：2024（arXiv v1 2023-10；v3 2024-06-06；ICML 2024） / ICML 2024（Proceedings of the 41st International Conference on Machine Learning, PMLR 235；PDF 页脚与 icml2024 accepted 模板一致）
- **arXiv / 版本**：`2310.04406` manifest.version=未标注版本（按提交包）；PDF 页眉为 arXiv:2310.04406v3 [cs.AI]，2024-06-06
- **本地路径**：`reference_paper/arXiv-2310.04406.tar.gz`；PDF：`reference_paper/pdf/2310.04406.pdf`
- **分类**：规划、反思、学习与自主决策；**相关性**：medium

**原始问题**：CoT/ReAct 等提示方法按自回归单轨迹推进：不会考虑同一状态下的其他续写、不会提前规划，且只依赖模型内部知识；ToT/RAP 等树搜索方法能在多条推理链上搜索，但主要在 LM 内部进行，无法纳入环境外部反馈。作者报告把搜索算法与 ReAct 简单组合在 HotPotQA 上甚至不如纯推理版本（§1 p.1；§3.1 p.3-4；Table 3 p.6）。

**方法**：LATS 把 ReAct 的 thought/action/observation 序列扩展为 MCTS 搜索树：节点 s=[x, a_1..i, o_1..i]，每轮依次执行 selection、expansion、evaluation、simulation、backpropagation、reflection 六个操作，直到任务成功或用完 k 条轨迹预算；p_θ 同时充当 agent、价值函数与反思生成器，不训练任何模型（§4.2 p.5，Fig.2，Alg.1 App.A p.14）。

**关键机制**：
- **MCTS 状态树与六操作循环**：节点保存原始输入、动作序列与观察序列；每轮从 root 按 UCT 选到叶，扩展 n 个动作，评估子节点，继续模拟到终止态，成功后终止，失败则反思并把反思加入后续上下文；树显式存放在外部记忆结构中。（证据：`§4.2 p.5；Fig.2 p.5；Alg.1 App.A p.14`，证据等级：source）
- **UCT 选择公式**：UCT(s) = V(s) + w·sqrt(ln N(p) / N(s))，N 为访问次数、V 为子树期望回报、w 为探索权重、p 为父节点；用于在探索与利用之间平衡。（证据：`§3.2 p.4, Eq.1；§4.2 Selection p.5 复用`，证据等级：source）
- **LM 价值函数 + self-consistency 混合评分**：V(s) = λ·LM(s) + (1−λ)·SC(s)：LM(s) 由模型在带环境反馈的状态上自评并输出标量分数，SC(s) 利用同一状态多次采样动作的一致性；实验取 λ=0.5（HotPotQA、Game of 24）或 λ=0.8（Programming、WebShop）。（证据：`§4.2 p.5, Eq.2；λ 取值 App.A p.14`，证据等级：source）
- **环境反馈进入 evaluation/simulation**：动作执行后的 observation（API 返回、编译器/测试输出、网页状态）作为节点上下文的一部分；编程任务直接把通过测试的比例作为 backprop 的 reward，因此价值评估发生在获得环境反馈之后。（证据：`§4.2 p.5；§5.2 p.7；App.D.2 p.16`，证据等级：source）
- **失败轨迹反思记忆**：到达不成功终止节点时，用 p_ref 对整条轨迹与最终奖励生成自然语言反思，说明推理/行动错误并提出替代方案；失败轨迹与反思存入 memory，后续迭代作为 agent 与价值函数的额外上下文（in-context learning，无梯度更新）。（证据：`§4.2 Reflection p.5；Alg.1 App.A p.14`，证据等级：source）
- **回溯式价值更新**：对轨迹 s_0..s_l 更新 N(s_i)=N(s_{i−1})+1 与 V(s_i)=(V(s_{i−1})·N(s_{i−1})+r)/N(s_i)，更新后的 V 再进入 Eq.1 影响下一轮选择。（证据：`§4.2 Backpropagation p.5`，证据等级：source）
- **环境可回退前提**：MCTS 需要能从任意状态继续展开；作者论证对多数 LM 任务可通过把历史文本重新作为输入来“重置”到任意步骤，因此无需学习世界模型。论文明确把评估限定在迭代间可回退的决策任务上。（证据：`§3.2 p.4；§4.1 p.4；App.B p.14`，证据等级：source）

**实验与结果**：
- 设置：HotPotQA（随机 100 题，GPT-3.5，n=5，k=50，ReAct 动作空间 search/lookup/finish，环境提供答案正确性的 oracle 反馈）；基线：推理类 Base LM / CoT / CoT-SC / ToT / RAP；行动类 ReAct / ReAct best-of-k / Reflexion / ToT(ReAct) / RAP(ReAct)；指标：Exact Match (EM)；结果：LATS(CoT) 0.62 vs RAP 0.60；LATS(ReAct) 0.63 vs ReAct 0.32、ReAct best-of-k 0.38、Reflexion 0.51、ToT(ReAct) 0.39、RAP(ReAct) 0.54；LATS(CoT+ReAct) 0.71。作者称 LATS 将 ReAct 性能翻倍。（Table 2-3，§5.1 p.6）
- 设置：HumanEval 164 题，GPT-3.5 与 GPT-4；n=5，k=8 iterations；LM 生成的合成测试套件（GPT-3.5 用 6 个内部测试，GPT-4 用 4 个）作为每步 observation 与回传 reward；每个 action 是完整解，故跳过 simulation；基线：GPT-3.5：CoT 46.9 / ReAct 56.9 / Reflexion 68.1 / ToT 54.4 / RAP 63.1；GPT-4：Base LM 80.1 / Reflexion 91.0（Pass@1）；指标：Pass@1；结果：GPT-3.5 + LATS 83.8；GPT-4 + LATS 92.7（作者称当时 SOTA）。脚注说明部分基线使用 161 题而 LATS 使用 164 题。（Table 4，§5.2 p.7）
- 设置：MBPP 397 题随机子集，GPT-3.5，n=5，k=8，测试反馈作为 observation；基线：CoT 54.9 / ReAct 67.0 / Reflexion 70.0 / ToT 65.8 / RAP 71.4；指标：Pass@1；结果：LATS(ReAct) 81.1，最高。（Table 5，§5.2 p.7）
- 设置：WebShop，GPT-3.5，50 条指令，n=5，k=30；浏览器反馈与反思作为 observation，动作空间为 search/click 命令；基线：ReAct 53.8/28.0、ReAct best-of-k 59.1/32.0、Reflexion 64.2/35.0、IL 59.9/29.1、IL+RL 62.4/28.7、Fine-tuning 67.5/45.0、Expert 82.1/59.6；指标：Score（平均属性满足率×100）与 Success Rate (SR)；结果：LATS 75.9 / 38.0：score 高于 Reflexion 与 Fine-tuning，但 SR 仍低于 Fine-tuning 的 45.0 与 Expert 的 59.6；作者称同等迭代数下 LATS 明显优于 ReAct/Reflexion。（Table 6，§5.3 p.8）
- 设置：Game of 24，GPT-3.5，50 局，CoT 基础提示，n=5，k=30；基线：CoT 0.08 / Reflexion 0.12 / ToT 0.20 / RAP 0.40；指标：Success Rate；结果：LATS(CoT) 0.44；去掉 self-consistency（λ=1）降为 0.40。（Table 7 p.8；Table 13 p.17）
- 设置：HotPotQA 消融，GPT-3.5，n=5，k=50；基线：完整 LATS 0.63；No LM Heuristic 0.37；DFS 0.42；No Reflection 0.58；w=0.5 0.55；w=2.0 0.63；d=4 0.58；指标：EM；结果：LM 价值评分贡献最大（−0.26）；MCTS selection/backprop 相对 DFS 提升 0.21；self-reflection 提升 0.05。（Table 8 p.8；Table 11 p.16；§5.4 p.8）
- 设置：成本分析：在 HotPotQA 成功轨迹上统计平均 token 与展开节点数，n=5，k=10/30/50；基线：ToT(ReAct) 210,215 tokens；RAP(ReAct) 176,500 tokens；LATS 173,290 tokens（k=50）；k=50 平均节点数 ToT 84.05 / RAP 70.60 / LATS 66.65；指标：Token Consumption、average #nodes upon success、样本复杂度；结果：与树搜索基线同为 O(kn) 样本复杂度，成功时平均更少节点/token；作者称失败轨迹会进一步拉大差距，但表中只统计成功轨迹。（Table 9-10，§5.4 p.9）

**作者明说的局限**：
- 计算成本高于 ReAct/Reflexion 等简单提示方法；作者建议只用于困难任务（如编程）或性能优先场景（§6 p.9；App.B p.14）。
- 依赖环境能回退到较早状态；作者承认并非所有环境都支持回滚（§6 p.9；App.B p.14）。
- 所用 benchmark 相对真实交互环境较简单，部分真实环境难以支持 rollback（App.B p.14）。
- WebShop 上自动生成的反思常过于泛化、不能提供有效反馈，agent 容易陷入局部最优（§5.3 p.8）。
- HotPotQA 使用 oracle 正确性反馈，是人为提高反馈质量的设定，作者明确说这是为了聚焦“如何利用外部反馈”（§5.1 p.6）。
- 编程任务用 LM 生成的合成测试作为奖励，且每个 action 是完整解、跳过 simulation；奖励质量依赖合成测试（§5.2 p.7；App.D.2 p.16）。

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-session-core`、`kiana-session`、`kiana-tools`、`kiana-evals`

**Kiana 当前状态**：Kiana 主循环是单轨迹线性状态机（run_loop）：按 turn 流式请求模型、执行工具批次，只有 finish_turn/prepare_next_turn 等钩子可干预，没有候选采样、树搜索、LM 价值评分或 self-consistency 排名。最接近“防止原地打转”的是 LoopGuard（重复工具调用/停滞输出会先提醒、达到 stop_at 返回 LoopDetected）与 BudgetController（turn/token/cost/wall-clock 硬预算）。回退能力分两层，但都不是 LATS 所需的环境级 reset：会话文件是 append-only 树（id/parentId + leaf 指针），SessionManager::branch 只移动 leaf，AgentSession::navigate_tree 与 fork 可切换/新建分支并可为放弃的分支生成摘要，回退范围仅限对话上下文；工作区侧在 continuity 启用时有私有 git checkpoint，每个 (run, turn, workdir) 的第一个 mutating tool（write/edit/apply_patch/bash 等）执行前做 git 树快照，工具成功后把能枚举路径的写入记入 per-workdir ledger。AgentSession::restore_checkpoint 只恢复最新 checkpoint，且只还原“当前内容等于 agent 最后一次写入”的文件：用户手改文件进入 skipped_user_edits，无 ledger 记录的文件（含 bash 任意写入）进入 skipped_no_ledger，嵌套 repo 与符号链接被拒绝；checkpoint 对 root/home、node_modules/target/.git、文件数 >20000 或总大小 >256 MiB 的目录直接跳过，树未变化不产生 commit。该能力是 opt-in（settings continuity 或 KIANA_CONTINUITY；可用 KIANA_CONTINUITY_CHECKPOINTS 单独关闭），不覆盖进程/网络/后台任务/workdir 之外的副作用，且 restore_checkpoint 在仓库内仅见测试调用，未见 CLI/RPC/斜杠命令入口。因此 LATS 的“环境可回退”前提在 Kiana 上只是部分成立：文件状态有受限快照与恢复，环境级 reset 仍不存在。已检索 crates/kiana-agent-core/src、crates/kiana-session/src、crates/kiana-session-core/src、crates/kiana-compaction/src、crates/kiana-durable/src、crates/kiana-tools/src，未找到 MCTS/UCT/rollout/tree search/value function/reflexion 实现。（证据：`crates/kiana-agent-core/src/agent_loop.rs:421, crates/kiana-agent-core/src/agent_loop.rs:623, crates/kiana-agent-core/src/agent_loop.rs:733, crates/kiana-agent-core/src/loop_guard.rs:254, crates/kiana-agent-core/src/budget.rs:40, crates/kiana-session-core/src/session_manager.rs:5, crates/kiana-session-core/src/session_manager.rs:6410, crates/kiana-session/src/agent_session/navigation.rs:24-42, crates/kiana-session/src/agent_session_runtime.rs:809, crates/kiana-session/src/checkpoint/mod.rs:1, crates/kiana-session/src/checkpoint/mod.rs:73, crates/kiana-session/src/checkpoint/mod.rs:271, crates/kiana-session/src/checkpoint/mod.rs:364, crates/kiana-session/src/checkpoint/mod.rs:835, crates/kiana-session/src/checkpoint/mod.rs:859, crates/kiana-session/src/continuity.rs:76, crates/kiana-session/src/continuity.rs:112, crates/kiana-session/src/continuity.rs:262, crates/kiana-session/src/continuity.rs:584, crates/kiana-session/src/continuity.rs:596, crates/kiana-session/src/continuity.rs:652, crates/kiana-session/src/agent_session/core_init.rs:65, crates/kiana-session/src/agent_session/tool_policy.rs:52, crates/kiana-session/src/agent_session/tool_policy.rs:76, crates/kiana-session/src/agent_session/recovery_api.rs:114, crates/kiana-session/src/agent_session/recovery_api.rs:123, crates/kiana-session/src/sdk.rs:787, crates/kiana-tools/src/apply_patch.rs:599`）

**与 Kiana 问题的契合**：中等：论文的强结果集中在有自动验证信号的编程任务（HumanEval/MBPP）和可用 oracle/环境奖励的交互任务，Kiana 的 coding agent 同样拥有测试、编译器与工具输出作为外部反馈，问题动机匹配；但 Kiana 的产品目标是行为级对齐 TypeScript 参照实现，主循环是 LocalSet 上单线程单轨迹，LATS 的搜索/价值/反思属于新增运行时能力而非当前实现缺口。合理定位是：先在 kiana-evals 的离线 trial 上验证 best-of-N/反思的收益，再考虑是否做 opt-in 模式，而不是直接改造默认 agent loop。

**可迁移**：
- 外部验证信号驱动候选排序：在“候选补丁/解决方案”粒度做 best-of-N，用测试/编译结果作为分数；可先复用 kiana-evals 的每 trial 独立 workspace 重置与 pass@k 统计（crates/kiana-evals/src/native.rs:783、native.rs:35-45）验证真实收益，再决定是否产品化。
- 把搜索预算映射到现有 BudgetController：LATS 的 k 条轨迹、深度上限和 n 个扩展可表达为 Turn/Token/Cost/WallClock 预算（crates/kiana-agent-core/src/budget.rs:40），保证任何树搜索都有硬上限，不会无限放大调用成本。
- 失败后的结构化反思：可在会话树回到失败前节点（SessionManager::branch，crates/kiana-session-core/src/session_manager.rs:6410；navigate_tree，crates/kiana-session/src/agent_session/navigation.rs:24-42）后追加一条“失败原因 + 替代方案”反思条目再重试；若启用 continuity checkpoint，文件改动可受限恢复，但 bash/网络副作用仍不可回退，因此只在只读、沙箱化或可验证可逆的任务中可行。
- 如果未来实现搜索，节点状态可直接落在现有 session entry 的 id/parentId 树上，而不是新造 WorkStore；文件状态可复用现有 per-workdir 私有 git checkpoint（crates/kiana-session/src/checkpoint/mod.rs:271、:364），但 LATS 需要每个搜索节点/动作前的可恢复快照，现有 checkpoint 按 (turn, workdir) 去重且 restore 只还原 agent 最后写入且未被用户手改的文件（用户手改与无 ledger 的 bash 写入被跳过），因此仍要补 per-action 快照、恢复范围与不可逆动作判定；进程/网络副作用无法用 git 快照表达，也不能混入会话 JSONL。

**不适合迁移**：
- 把完整 MCTS/UCT 作为默认主循环：违反 Kiana 的行为保真目标（事件顺序、JSON 键序、默认值与 TS 参照实现一致），且 AgentSession/扩展运行在 LocalSet 上为 !Send，k 次 rollout 会成倍增加模型调用并改变默认交互语义；TS 参照实现没有对应协议。
- 环境级可回退假设：Kiana 的工具会真实修改文件、执行 bash、访问网络。工作区侧已有 per-workdir 私有 git checkpoint 与受限 restore（crates/kiana-session/src/checkpoint/mod.rs:1-70、:364；crates/kiana-session/src/agent_session/recovery_api.rs:123），apply_patch 内部还有单次补丁级原子回滚（crates/kiana-tools/src/apply_patch.rs:599），但这不是 LATS 需要的环境 reset：checkpoint 只在 continuity 开启时生效，只覆盖 workdir 文件树（且有 20k 文件/256 MiB/过宽目录的跳过规则），restore 只还原当前内容等于 agent 最后一次写入的文件，用户手改与无 ledger 记录的写入（bash 任意写）不会回滚；进程、网络、后台任务与 workdir 之外的副作用完全无法回退。HumanEval 式“每个动作是完整纯函数解”的设定在 Kiana 真实写路径上仍不成立；若要支撑 MCTS，需要在现有 checkpoint 之上增加 per-action 快照、不可逆动作拦截与恢复范围审计，而不能直接复用 per-turn 快照。
- LM 标量价值函数 + self-consistency：Kiana 现有提示与请求管线没有状态打分接口；论文没有给出 SC(s) 的计算定义（正文只有一句“同一状态多次采样更准确”的启发式描述，§4.2 p.5），精确复现需要额外提示工程与调参，且对长上下文 coding 任务的可靠性没有证据。
- 把 HotPotQA oracle / HumanEval 合成测试奖励直接搬到 Kiana：真实仓库测试常不完整或 flaky，奖励稀疏且有噪声；LATS 的收益建立在干净、自动、近二值的验证信号上。
- 把反思记忆当成现成机制：Kiana 的 branch summary 是上下文压缩（离开分支时的摘要），不是失败轨迹反思库；新增失败经验存储会引入新的运行时状态、落盘格式与协议兼容问题。

**证据与版本风险**：
- 实验模型仅 GPT-3.5/GPT-4（2023-2024），表格无误差棒；样本量小（HotPotQA 100 题、WebShop 50 条指令、Game of 24 50 局、MBPP 397 题）。
- HotPotQA 使用 oracle 正确性反馈（§5.1 p.6）；HumanEval/MBPP 用 LM 生成的合成测试作为奖励（§5.2 p.7；App.D.2 p.16），向真实 coding agent 的外部效度未证明。
- HumanEval 基线使用 161 题、LATS 使用 164 题（Table 4 脚注 p.7），横向对比不完全同分布。
- 成本表只统计成功轨迹上的平均 token/节点（Table 9-10 p.9），失败轨迹成本未表格化；“same sample complexity”是渐近声明，不是端到端成本结论。
- SC(s) 只有文字描述、无公式或实现细节；Alg.1 的参数表（d,k,n,w,a,b）与算法体使用的 K/L 不一致（App.A p.14），精确复现有缺口。
- “首个统一 reasoning/acting/planning 的框架”是作者主张；并发工作（liu2023reason）只在 §2 p.3 提及，本条目未独立核验相关文献。
- manifest.version 未标版本，本地 PDF 为 v3；已核对 arXiv 源码包与 PDF 的摘要数字一致（92.7%），但没有更晚版本是否存在的证据。

#### arXiv-2407.01476

**标题**：Tree Search for Language Model Agents

- **作者**：Jing Yu Koh, Stephen McAleer, Daniel Fried, Ruslan Salakhutdinov
- **年份 / 发表**：2025 / Transactions on Machine Learning Research (TMLR), 09/2025
- **arXiv / 版本**：`2407.01476` manifest 标注为“未标注版本（按提交包）”；PDF 页眉为 arXiv:2407.01476v4 [cs.AI] 8 Feb 2026；正文为 TMLR 09/2025 camera-ready（OpenReview QF0N3x2XVm）
- **本地路径**：`reference_paper/arXiv-2407.01476.tar.gz`；PDF：`reference_paper/pdf/2407.01476.pdf`
- **分类**：规划、反思、学习与自主决策；**相关性**：medium

**原始问题**：论文要解决的是 LM agent 在真实交互式网页任务中缺乏显式探索与多步规划的问题：现有 agent 大多按 POMDP 只基于当前观测贪心预测下一个动作，错误会随步数累积，且一旦进入坏状态难以纠正（§1 p.1-2；§3 p.4）。Web 动作空间远大于游戏/文本模拟器，又不存在清晰的奖励与胜负条件，因此不能直接套用 AlphaGo 式搜索（§1 p.2）。作者希望在推理时通过 best-first tree search 在真实环境状态空间内显式探索、评估、剪枝并回溯，以提升 (Visual)WebArena 的任务成功率。

**方法**：提出一种 inference-time 的 best-first tree search，直接在实际网页环境空间上运行。搜索维护一个以状态价值为优先级的 frontier（max priority queue）和一条动作序列；每次从 frontier 弹出一个状态 sp，用价值函数 f_v(I, {o1..op}) 打分，若超过当前最优则更新最佳状态；若分数达到终止阈值 θ 或扩展次数达到预算 c 则停止并前往最佳状态，否则在深度 d 内让 LM agent 采样 b 个候选动作，逐一执行并把结果状态以父状态分数加入 frontier（子状态延迟估值）。价值函数由多模态 LM 基于任务指令、当前/历史截图、已执行动作与 URL 判断 success/failure/on-track，映射为 {1, 0.5, 0}，并用 20 条 CoT 推理路径做 self-consistency 取平均。回溯通过把环境重置到初始状态并重放动作序列实现，而不是依赖浏览器的 go_back（§3.2-3.3 p.5-6；§4.1 p.6-7；App. A.3.2 p.19；App. A.4.1 p.19-20）。

**关键机制**：
- **真实环境状态空间上的 best-first 搜索**：frontier F 实现为 max priority queue，元素是“从初始状态到某状态的动作序列+该状态价值”；每轮 pop 一个状态，计算其价值，更新全局最优 s_hat/v_hat；满足 vp>=θ 或搜索计数 s>=c 时终止并导航到 s_hat；否则在深度 d 内扩展 b 个候选动作。搜索与基座 agent 解耦，可套在现有 prompt-based agent 上。（证据：`§3.3 p.5-6；Algorithm 1 p.20`，证据等级：source）
- **LM 价值函数与自一致性边际化**：v_t = f_v(I, {o1..ot}) ∈ [0,1]，用多模态 LM 读取任务指令、最近 d 张截图、已执行动作和当前 URL，输出 success/failure/on-track，分别记 1/0/0.5，非法输出记 0；采样 20 条 CoT 推理路径（ancestral sampling，temperature 1.0，top-p 1.0）后取平均，以降低单次判断噪声。（证据：`§3.2 p.5；§4.1 p.7；App. A.3.2 p.19；Table 4 p.8-9`，证据等级：source）
- **动作分支采样**：每步用 nucleus sampling（temperature 1.0，top-p 0.95）生成 20 个带 CoT 的输出，统计动作出现次数，取 top-b 个作为分支；主实验 b=5。动作采样是搜索能产生可探索分支的前提。（证据：`§4.1 p.6`，证据等级：source）
- **环境重置 + 动作序列回放的确定性回溯**：frontier 中每个元素保存从初始状态到目标状态的动作序列；要展开某个节点时，把环境重置到初始状态，再顺序重放该动作序列。作者明确说不用 go_back，因为后退按钮不能恢复滚动位置、输入框文本等页面状态；重置+重放的代价是显著的时间开销。（证据：`App. A.4.1 p.19-20；§5.4 p.11`，证据等级：source）
- **惰性子节点估值**：执行候选动作得到子状态 sip 后，不立即调用价值函数，而是把父状态分数 vp 与子状态一起入队；只有 pop 时才重新估值。作者的理由是立即评估会产生更多回溯调用，在 (V)WA 模拟器中开销更大。（证据：`§3.3 p.6（脚注 2）；Algorithm 1 p.20`，证据等级：source）
- **搜索预算与提前终止参数 (d, b, c, θ)**：d 限制分支深度，b 限制每节点候选动作数，c 限制每步最大节点扩展数（搜索预算），θ 是“很可能已到目标状态”的提前终止阈值；主实验 d=5, b=5, c=20，并额外限制最多执行 5 个动作。（证据：`§3.3 p.5；§4.1 p.6；§5.1 p.8；Table 3 p.8`，证据等级：source）
- **把破坏性动作排除出搜索空间**：作者在局限中提出：真实部署需要限制搜索空间，避免不可逆动作（如下单）；可用分类器预测破坏性动作并阻止节点扩展，或在有领域知识时手工配置规则，也可把安全约束并入价值函数。论文只提出方向，未实现、未做实验。（证据：`§5.4 p.11；Broader Impact p.12`，证据等级：inference）

**实验与结果**：
- 设置：VisualWebArena (VWA) 全量 910 个任务；GPT-4o + Set-of-Marks (SoM) agent；搜索参数 d=5, b=5, c=20，最多执行 5 个动作；动作采样 temperature 1.0/top-p 0.95，值函数 GPT-4o 采样 20 条推理路径。；基线：同一 GPT-4o+SoM agent 不使用 search，最多 5 个动作（18.9%）；表中另列 published 的 30 步无搜索版本 19.8%。；指标：任务成功率 (Success Rate, SR)；结果：18.9% → 26.4%，相对提升 +39.7%，作者称为 VWA 新的 SOTA。（Table 2 p.7；§4.2 p.7；Abstract p.1）
- 设置：WebArena (WA) 全量 812 个任务；GPT-4o 纯文本 agent；同样的搜索参数与 5 动作上限。；基线：同一 GPT-4o agent 不使用 search（15.0%）。；指标：任务成功率 SR；结果：15.0% → 19.2%，相对提升 +28.0%。（Table 2 p.7；§4.2 p.7）
- 设置：VWA；Llama-3-70B-Instruct + caption-augmented 输入（非多模态基座），搜索参数相同，值函数仍用 GPT-4o。；基线：同一 Llama-3-70B-Instruct caption agent 不使用 search（7.6%）。；指标：任务成功率 SR；结果：7.6% → 16.7%，相对提升 +119.7%。（Table 2 p.7；§4.2 p.7）
- 设置：WA；Llama-3-70B-Instruct 纯文本 agent（accessibility tree 输入），搜索参数相同。；基线：同一 Llama-3-70B-Instruct 无搜索 agent（7.6%）。；指标：任务成功率 SR；结果：7.6% → 10.1%，相对提升 +32.3%（按论文报告值照录）。（Table 2 p.7；§4.2 p.7）
- 设置：VWA 的 200 个任务子集；GPT-4o+SoM；固定 d=5, b=5，改变每步搜索预算 c∈{0,5,10,15,20}。；基线：c=0（不搜索）24.5%。；指标：任务成功率 SR；结果：c=5 为 32.0%（相对 +30.6%）；c=10/15 总体继续上升；c=20 为 37.0%（相对 +51.0%），说明成功率随测试时算力增加而提升。（§5.1 p.8；Figure 2 p.8）
- 设置：VWA 200 任务子集；GPT-4o+SoM；固定 c=20，改变深度 d 与分支因子 b。；基线：d=0,b=1（不搜索）24.5%。；指标：任务成功率 SR；结果：d=1,b=5 为 32.0%（+31%）；d=2,b=5 为 35.0%（+43%）；d=3,b=5 为 35.5%（+45%）；d=5,b=5 为 37.0%（+51%）；沿 d 和 b 同时扩大搜索树才明显获益。（Table 3 p.8；§5.1 p.8）
- 设置：VWA 200 任务子集；GPT-4o+SoM agent；固定 d=5,b=5,c=20，替换价值函数：无搜索、LLaVA-1.6-34B（SC n=20）、GPT-4o 无 self-consistency、GPT-4o SC n=5、GPT-4o SC n=20、VWA groundtruth reward。；基线：无搜索 24.5%。；指标：任务成功率 SR；结果：LLaVA 30.0%；GPT-4o 无 SC 28.5%；GPT-4o SC n=5 32.5%；GPT-4o SC n=20 37.0%；groundtruth 43.5%。作者据此称 self-consistency 关键（28.5%→37.0%），且价值函数仍有明显提升空间。（Table 4 p.8-9；§5.1 p.8-9）
- 设置：VWA 200 任务子集；对比“采样 n 条完整轨迹后用同一价值函数重排”与树搜索；重排的 nucleus sampling 参数同前。；基线：轨迹重排，n 从 1 增到 7；以及与 c=5,n=5 近似等推理算力的设置。；指标：任务成功率 SR；结果：轨迹重排在 n≈7 时饱和在约 30%，低于 c>=5 的树搜索；树搜索 c=20 达到 37.0%。作者认为重排不能回溯剪枝，且必须把轨迹执行完才能评估，更难避免破坏性动作。（§5.1 p.9；Figure 3 p.9）
- 设置：VWA 全量任务按人工标注的 action difficulty 分组：easy<=3 个动作、medium 4-9 个、hard>=10 个；GPT-4o+SoM，搜索参数 d=5,b=5,c=20，最多 5 个动作。；基线：同组不使用 search 的 GPT-4o agent。；指标：分组任务成功率 SR 与相对变化；结果：easy 34.2%→42.3%（+24%）；medium 12.7%→22.2%（+75%）；hard 10.2%→14.9%（+47%）。中等难度获益最大；作者推断 hard 任务需要更深的搜索树。（Table 5 p.9；§5.2 p.9）
- 设置：VWA/WA 上测试其他基座与值函数组合：Llama-3-70B + LLaVA-1.6-34B 值函数、Llama-3.1-70B + GPT-4o 值函数、GPT-4o-mini + GPT-4o-mini 值函数等。；基线：各自同基座无搜索版本。；指标：任务成功率 SR；结果：Llama-3 + LLaVA VF：7.6%→13.5%（+77.6%）；Llama-3.1-70B：9.1%→16.2%（+78.0%）；GPT-4o-mini：9.1%→14.4%（+58.2%）。（Table 8 p.18；App. A.2.1 p.18-19）

**作者明说的局限**：
- 搜索很慢：搜索预算 c=20 意味着每个搜索迭代最多扩展 20 个状态，理论上最多约 20 倍于无搜索 agent 的 LM 调用；回溯还要重置环境并重放动作序列，额外时间开销显著（§5.4 p.11；App. A.4.1 p.19-20）。
- 破坏性动作：真实部署必须把不可逆动作（如电商下单）排除出搜索空间；论文只提出分类器、手工规则或把约束并入价值函数的方向，未实现也未评测（§5.4 p.11）。
- 价值函数是领域特定的：依赖网页截图与导航历史，作者明确认为对软件工程（SWE）等域可能效果较差，需要针对代码执行轨迹等领域上下文重新设计（§5.4 p.11；App. A.3.2 p.19）。
- 算力与预算受限：主实验 d=5,b=5,c=20 且最多执行 5 个动作；作者承认 hard 难度任务（人类需 10+ 动作）在当前设置下部分不可解，更深搜索留待未来（§4.1 p.6；§5.2 p.9）。
- 价值函数仍不完美：groundtruth reward 达 43.5%，学习到的 GPT-4o 值函数为 37.0%；相关消融只在 200 个 VWA 任务子集上进行（§5.1 p.8-9）。
- 只在 (V)WA 模拟网页环境验证；作者声明这是研究产物、当前不适合实际部署，未提供真实网站或其他 agent 域的泛化证据（Broader Impact p.12；§5.4 p.11）。

**关联 Kiana 模块**：`kiana-agent-core`、`kiana-session`、`kiana-permissions`、`kiana-ai`

**Kiana 当前状态**：Kiana 现有实现中未找到 tree search / best-first / frontier / 状态价值函数。kiana-agent-core 的 run_loop 是线性 turn 循环（发起请求→执行工具调用→下一 turn），execute_tool_calls 只在单条 assistant 消息内做顺序/并行分发，不会生成或评估备选分支；loop_guard 只检测重复调用、停滞等循环并提醒/停止，budget 只限制 turn/token/cost/墙钟，均无搜索节点预算或回溯。kiana-session 有文件系统级 git checkpoint（mutating tool 前快照）与 restore，可还原 agent 最后写入的文件，但不是环境级 reset；subagent 支持 fork transcript 与隔离工作区，可作为分支隔离基座，但 execution 采用 per-session 单 claim，同一会话不能并发跑多个分支。kiana-permissions 对每次工具调用做 Allow/Ask/Deny 决策，并对灾难性命令与 MCP destructiveHint 强制拦截/询问，但没有“可搜索/不可逆”动作分类器或自动展开过滤器。kiana-ai 暴露 sampling params（temperature/top_p 等）与 prompt cache key，可支撑多候选采样和额外判分调用，但没有多候选聚合/自一致性工具。（证据：`crates/kiana-agent-core/src/agent_loop.rs:623; crates/kiana-agent-core/src/agent_loop.rs:1871; crates/kiana-agent-core/src/loop_guard.rs:52; crates/kiana-agent-core/src/loop_guard.rs:435; crates/kiana-agent-core/src/budget.rs:115; crates/kiana-agent-core/src/budget.rs:293; crates/kiana-session/src/checkpoint/mod.rs:73; crates/kiana-session/src/checkpoint/mod.rs:364; crates/kiana-session/src/agent_session/recovery_api.rs:123-135; crates/kiana-session/src/subagent/runtime.rs:354; crates/kiana-session/src/execution.rs:361; crates/kiana-permissions/src/policy.rs:548; crates/kiana-permissions/src/policy.rs:1027; crates/kiana-resources/src/mcp_annotations.rs:24; crates/kiana-ai/src/api/simple_options.rs:111; crates/kiana-ai/src/types.rs:192; crates/kiana-ai/src/api/openai_prompt_cache.rs:59`）

**与 Kiana 问题的契合**：中等。问题层面对得上：Kiana 的 loop_guard 已经承认长会话会陷入重复调用、停滞和失败重复（crates/kiana-agent-core/src/loop_guard.rs:52），这正是论文所说的 compounding error / 贪心选择坏动作；论文的“生成候选→在真实环境中执行→用外部反馈评分→选最优”也对 Kiana 的编码任务有吸引力。但前提层面不匹配：论文依赖确定性、可 reset、有二元 reward 的模拟网页环境（§2.1 p.3），Kiana 的工具动作（bash、网络、进程、包安装）不可逆且不确定，无法低成本重放；论文的强收益来自多模态截图价值函数，而 Kiana 的工具观测是文本/JSON；c=20 的最多 20 倍 LM 调用与交互式编码的时延/成本冲突。因此不适合照搬完整 tree search，适合把“有界候选 + 可验证评分 + 隔离执行”的局部思想用于高不确定性步骤。

**可迁移**：
- 在 kiana-agent-core 的 run_loop / execute_tool_calls 附近增加可选的“有界候选”路径：对高风险或低置信度动作生成 b 个候选，先在隔离工作区执行并评分，再提交最优；搜索控制器必须是 opt-in，不能改变默认行为与事件顺序。落点：crates/kiana-agent-core/src/agent_loop.rs:623、:1871。
- 价值函数优先采用可验证证据而不是 LLM 主观打分：kiana-session 的 acceptance 已能用运行时 receipt 校验 tests_passed:<command> 等标准并区分 Passed/Failed/Unverified，可作为稀疏/部分奖励的主信号；LLM judge 只做补充。落点：crates/kiana-session/src/acceptance.rs:222。
- 采用论文的惰性子节点估值与 (d,b,c) 扩展预算来控制额外模型调用：子状态先继承父分数入队，pop 时才评分；把搜索节点数/深度/分支数作为独立预算项扩展 BudgetConfig。落点：crates/kiana-agent-core/src/budget.rs:115。
- 分支隔离复用现有 subagent 隔离工作区与 git checkpoint，但每个分支必须显式创建/丢弃自己的副作用；不要在主会话内并发分支。落点：crates/kiana-session/src/subagent/runtime.rs:354、crates/kiana-session/src/checkpoint/mod.rs:73、:364。
- 展开前过滤不可逆动作：复用 kiana-permissions 对灾难性命令和 MCP destructiveHint 的判定，把 bash/powershell 等任意副作用工具默认排除出自动搜索，必要时要求人工确认。落点：crates/kiana-permissions/src/policy.rs:1027、crates/kiana-resources/src/mcp_annotations.rs:24。
- 多候选采样所需的 temperature/top_p 与 prompt cache key 已在 kiana-ai 暴露，可在 agent 层做多次采样与计数聚合（对应论文的 top-b 动作选择），无需新增 provider 协议。落点：crates/kiana-ai/src/api/simple_options.rs:111、crates/kiana-ai/src/api/openai_prompt_cache.rs:59。

**不适合迁移**：
- 论文的网页专用观测与价值函数（SoM 截图、accessibility tree、视觉历史）不能直接迁移到 Kiana：Kiana 的工具观测是文本/JSON，没有截图序列；论文在 VWA 上的视觉收益不能外推为编码任务收益。
- “环境重置 + 动作序列回放”依赖确定性转移 T:S×A→S 与可 reset 的模拟器（§2.1 p.3；App. A.4.1 p.19-20）。Kiana 的 shell/网络/进程副作用不可逆且不确定，git checkpoint 只覆盖部分工作区文件，且只还原“当前内容等于 agent 最后一次写入”的文件（crates/kiana-session/src/agent_session/recovery_api.rs:121-134）；重放 bash 会重复副作用，不能当作环境 reset。
- c=20 时最多约 20 倍 LM 调用（§5.4 p.11）与交互式编码的时延/成本冲突；Kiana 单线程 LocalSet 与 per-session 单 execution claim（crates/kiana-session/src/execution.rs:1-25、:361）还意味着并行分支必须拆成多个独立会话/工作区，进一步放大成本。
- 把 tree search 作为默认 agent loop 行为会改变事件顺序、请求形状与上下文，违反 Kiana 对 TypeScript 参照实现的 behavioral fidelity 硬约束；只能作为独立 opt-in 能力，且需要重新做事件/协议保真验证。
- 论文任务有预定义 reward/success oracle，而大多数 Kiana 会话没有现成 oracle；acceptance 只有在给出 criteria 时才可判定，且是最终检查而非过程价值，无法直接充当论文意义上的 f_v。
- θ 的具体数值论文未报告，无法复现其精确提前终止行为；只能复现算法结构（vp>=θ 时 break），不能声称与论文实验等价。

**证据与版本风险**：
- manifest.version 写“未标注版本（按提交包）”，但 PDF 页眉是 arXiv:2407.01476v4（2026-02-08），正文又是 TMLR 09/2025 camera-ready；引用时必须同时标注 v4 与 TMLR 版本，不能把 v1/v4 混用。
- 已用 pdftotext -layout 抽取 PDF，并与 arXiv 源码包抽查摘要、Table 2、Algorithm 1、搜索超参数，内容一致；源码包中保留若干被注释掉的旧表格/图（如 main.tex 的注释版 Table 2/Fig. 2），不能把注释内容当成最终实验结果。
- 论文只给出终止阈值 θ 的符号定义（§3.3 p.5-6），未报告实际取值；无法复现精确终止边界。
- 关键结果集中在 (V)WA 两个 benchmark 与 GPT-4o/Llama-3 少数基座；多个消融（搜索预算、深度/分支、价值函数、轨迹重排）都在 VWA 的 200 任务子集上，不能直接外推到全量或其它领域。
- 论文未提供本地可审计的代码仓库；正文只给出项目页 jykoh.com/search-agents，本任务未访问网络。因此实现细节只能依据论文与附录，属 docs/source 级（论文自述）证据，未做代码级验证。
- 价值函数使用闭源 GPT-4o 与未完全公开的 prompting 细节；开源复现只覆盖 LLaVA-1.6-34B 变体（30.0%），复现性与可迁移性有限。
- “first tree search algorithm for LM agents that shows effectiveness on realistic web tasks”是作者的声明，本任务未做独立文献核验；应作为作者主张而非已证实事实引用。
- Kiana 现状检索基于当前 working tree（含未提交改动）；若后续 agent loop/checkpoint/权限实现变化，引用的行号与结论需要重新核对。

<a id="paper-cat-9"></a>
### 评测、Benchmark 与实验框架

#### arXiv-2406.12045

**标题**：τ-bench: A Benchmark for Tool-Agent-User Interaction in Real-World Domains

- **作者**：Shunyu Yao, Noah Shinn, Pedram Razavi, Karthik Narasimhan
- **年份 / 发表**：2024 / Preprint（PDF 首页标注 'Preprint. Under review'，源包用 neurips_data_2024.sty 的 [preprint] 选项）；本地资料无法确认正式发表 venue，不能据模板推断为 NeurIPS 录用。
- **arXiv / 版本**：`2406.12045` v1（PDF 页眉 arXiv:2406.12045v1 [cs.AI] 17 Jun 2024；manifest.version 记为「未标注版本（按提交包）」，以 PDF 为准）
- **本地路径**：`reference_paper/arXiv-2406.12045.tar.gz`；PDF：`reference_paper/pdf/2406.12045.pdf`
- **分类**：评测、Benchmark 与实验框架；**相关性**：medium

**原始问题**：现有 language-agent benchmark 多是一次性给全信息的单轮工具调用/指令跟随（如 BFCL、ToolBench、WebShop），既不测试 agent 与人类用户的多轮信息收集、授权与澄清，也不测试对 domain-specific policy 的遵循，更不测试同一任务多次运行的一致性。τ-bench 要解决的是：如何在接近真实客服场景中，可复现地评测 agent 同时完成 (1) 与模拟用户的多轮对话、(2) 通过 API 工具读写隐藏数据库、(3) 按 policy 规则做决策，并衡量跨 trial 的可靠性。

**方法**：把每个任务形式化为 POMDP（S, A, O, T, R, U）：S = Sdb ⊗ Suser，A = Adb ∪ Auser，O = Odb ∪ Ouser。构建两个合成客服域 τ-retail（115 任务）与 τ-airline（50 任务），每个域由 JSON 数据库、Python API 工具、Markdown domain policy 与带唯一终态标注的 JSON task 组成；agent 只能经 API 访问隐藏数据库，并用自然语言与 gpt-4-0613 模拟用户交互（用户看不到 agent 的工具历史，输出 ###STOP### 结束）。评测不比对轨迹，而比对 episode 结束时的数据库状态与 ground-truth 终态，并检查 agent 给用户的消息是否包含必要信息（子串）。主要 agent 基线是 function calling（system prompt 即 domain policy），另测文本 ReAct / Act-only；每任务最多 30 个 agent action，agent 温度 0.0、用户 1.0，主结果每任务至少 3 trials。论文提出 pass^k（k 次 trial 全部成功）作为可靠性指标，与 pass@k（至少一次成功）对照。

**关键机制**：
- **POMDP 任务形式化：数据库状态与用户状态分离**：每个任务写成部分可观测 MDP（S, A, O, T, R, U）；S = Sdb ⊗ Suser，A = Adb ∪ Auser，O = Odb ∪ Ouser。agent 的动作要么是数据库 API 调用 adb，要么是发给用户的自然语言消息 auser；用户状态包含隐藏 task instruction 与对话历史。（证据：`§3 p.3`，证据等级：source）
- **确定性数据库/API 环境与隐藏状态**：domain 由 JSON 数据库、Python API 工具、Markdown policy 与 JSON task 四部分组成（Figure 2）。数据库内容对 agent 与用户都隐藏，只能经 tool_name(**kwargs) 读写；数据库转移 Tdb: (sdb, adb) → (s′db, odb) 是确定性 Python 函数，因此终态可直接比对、也可重放。（证据：`§3 p.3；Figure 2(a)(b) p.4`，证据等级：source）
- **Domain policy 作为 system prompt，API 强制与仅靠模型遵守的规则混合**：policy 文档说明数据库、任务流程与限制；一部分限制实现在 API 校验里（例如使用用户 profile 外的 payment ID 返回 'Error: payment not found'），另一部分只写在 policy 里（例如行李额随会员等级/舱位变化，需要 agent 自己算并填参数）。FC agent 的 system prompt 直接设为 domain policy。（证据：`§3 p.3；§5 p.6；Figure 2(c) p.4`，证据等级：source）
- **LM 用户模拟器：隐藏 instruction、看不到工具历史、###STOP### 终止**：用 gpt-4-0613 模拟用户；suser 由含 task instruction 的 system prompt 加用户与 agent 的对话历史组成，用户看不到 agent-tool 交互史。Tuser 随机采样：把 agent 消息追加到历史后生成下一条用户消息；agent 可用任意自然语言消息作为 auser。用户输出 ###STOP### 时 episode 结束并触发评测。（证据：`§3 p.3；附录 C p.35、附录 D p.42 轨迹示例（###STOP###）`，证据等级：source）
- **唯一终态任务标注与 rule-based reward**：task instance 分两部分：给用户模拟器看的隐藏 instruction，以及 ground-truth 数据库写动作（及可选的必要输出）标注。instruction 被设计为保证在 policy 下只有一个可能的数据库终态。reward r = raction × routput ∈ {0,1}：raction 要求最终数据库与唯一 ground truth 完全一致；routput 要求 agent 给用户的消息包含所有必要信息（如价格 54.04、41.64 作为子串）。（证据：`§3 p.4；§4 Stage III p.5；Figure 2(d) p.4`，证据等级：source）
- **pass^k 可靠性指标（与 pass@k 对照）**：pass^k = E_task[ C(c,k) / C(n,k) ]，即同一任务 k 次 i.i.d. trial 全部成功的概率，按任务平均；pass@k = 1 − E_task[ C(n−c,k) / C(n,k) ]。其中 n 为该任务 trial 数、c 为成功 trial 数；默认主指标 pass^1 = pass@1 = E[c/n] = E[r]。论文称两者为 unbiased estimates。注意该公式在 PDF 中是无编号的 equation*，不能引用为 Eq. (1)。（证据：`§3 p.4（无编号公式）`，证据等级：source）
- **受控实验协议：FC 为主、ReAct/Act 对照、动作上限与温度**：FC 模式下模型每轮自主选择生成用户回复或工具调用；另测文本格式 ReAct（Thought/Action）与仅 Action 的 ablation。每任务最多 30 个 agent action（工具调用或用户回复）；主结果每任务至少 3 trials；agent 温度 0.0、用户温度 1.0。作者还试过给 FC agent 加 think 函数，未带来提升。（证据：`§5 p.6；§5.1 p.7`，证据等级：source）
- **Policy 移除 ablation 与失败分类**：把 domain policy 从 FC agent 的 system prompt 去掉，比较 pass^1 降幅以衡量规则遵循依赖；对 115 条 gpt-4o FC 轨迹（每任务 1 trial）人工检查 40 条失败（剔除 4 条 instruction 问题），按 wrong argument / wrong info / wrong decision / partially resolve compound 分类；并按 ground-truth 写动作数量分析任务难度。（证据：`§5.2 p.7-8；Table 3 p.8；Figure 5 p.7；Figure 6 p.8`，证据等级：source）

**实验与结果**：
- 设置：τ-retail（115 任务）与 τ-airline（50 任务），12 个模型（OpenAI GPT、Anthropic Claude 3、Google Gemini 1.5、Mistral、AnyScale Llama-3）；主方法为 function calling，Llama-3 不支持 FC 故用 text-ReAct；每任务至少 3 trials，agent 温度 0.0，单任务最多 30 actions。；基线：各模型自身的 FC（Llama-3 为 ReAct）；无规则/符号 baseline。；指标：pass^1（平均 reward；avg 按 domain 加权，不按 task 加权）。；结果：gpt-4o 61.2 / 35.2 / avg 48.2；gpt-4-turbo 57.7 / 32.4 / 45.1；gpt-4-32k 56.5 / 33.0 / 44.8；claude-3-opus 44.2 / 34.7 / 39.5；claude-3-sonnet 26.3 / 27.6 / 27.0；mistral-large 30.7 / 22.4 / 26.6；gpt-3.5-turbo 20.0 / 10.8 / 15.4；开源 meta-llama-3-70B 14.8 / 14.4 / 14.6。最强模型平均仍低于 50%，τ-airline 上 gpt-4o 仅 35.2%。（§5.1 p.7；Table 2 p.7）
- 设置：在 gpt-4o / gpt-4-turbo / gpt-4-32k / gpt-3.5-turbo 上比较 function calling、文本 ReAct 与 Act-only；τ-retail；另试验 FC + think 函数。；基线：同一模型的 FC 与 Act-only；ReAct 作为中间方法。；指标：pass^1。；结果：原生 FC 在强模型上持续优于文本 ReAct/Act；ReAct 优于 Act；额外 think 函数没有提升（正文定性，图中给出各模型/方法柱状值）。（§5.1 p.7；Figure 3 p.7）
- 设置：τ-retail 上对同一任务重复 k 次 trial，绘制 k = 1,2,4,8,16,32 的曲线；被测 agent 为 gpt-4o、gpt-4-turbo、gpt-4-32k-0613、claude-3-opus、gpt-3.5-turbo。；基线：pass@k（至少一次成功）作为对照曲线。；指标：pass^k（全部 k 次成功）与 pass@k。；结果：gpt-4o FC 的平均 pass^1 > 60%，但 pass^8 降到 < 25%；随 k 增大，pass^k 快速下降，pass@k 上升。正文只给阈值，未给每个 k 的具体数值表。（§5.1 p.7；Figure 4 p.7；摘要 p.1）
- 设置：从 FC agent 的 system prompt 移除 domain policy，在两个 domain 上比较 with-policy 与 without-policy 的 pass^1（gpt-4o 与 gpt-3.5-turbo）。；基线：with-policy 同一模型（Table 3 左值）。；指标：pass^1 绝对值和降幅。；结果：gpt-4o：τ-retail 61.2 → 56.8（−4.4），τ-airline 33.2 → 10.8（−22.4）；gpt-3.5-turbo：20.0 → 14.5（−5.5），10.8 → 9.6（−1.2）。作者解读：retail 规则更接近常识，policy 作用小；airline 的复杂规则使 gpt-4o 明显依赖 policy，而 gpt-3.5 没有能力利用它。（§5.2 p.8；Table 3 p.8）
- 设置：τ-retail 上采样 115 条 gpt-4o FC 轨迹（每任务 1 trial），40 条失败；剔除 4 条用户 instruction typo/歧义后，对 36 条 agent 失败做人工分类；并统计每任务调用不存在 user/product/order/item ID 的次数。；基线：无自动 baseline；人工标注。；指标：失败类别占比；不存在 ID 的工具调用数/任务。；结果：wrong argument 33.3%、wrong info 22.2%、wrong decision（错误类型工具调用）25.0%、partially resolve compound requests 19.4%（对应 36 条中的 12/8/9/7 条）；wrong argument + wrong info 合计约 55%。gpt-4o 平均 0.46 次不存在 ID 调用/任务，gpt-3.5-turbo FC/Act 分别为 2.08/6.34。（§5.2 p.7-8；Figure 5 p.7；Figure 6 p.8）
- 设置：gpt-4o FC agent 配 gpt-4 用户模拟，在 τ-retail 上统计每任务成本与 agent 成本构成。；基线：无。；指标：每任务 agent / user simulation 美元成本；agent 成本中 input prompt 与 completion output 的占比。；结果：agent $0.38、user simulation $0.23 每任务；agent 成本中 input prompt 95.9%、completion output 4.1%，成本主要来自长 system prompt（domain policy + function definitions）。正文另称每任务跑一次 trial 约 $200，与逐项数字算术不一致，见 evidence_risks。（§5.1 p.7）
- 设置：附录 A：对每个 τ-retail 任务跑 > 40 次 gpt-4-turbo trials，按成功率排序绘制任务难度直方图，用于找出零成功任务并复查标注。；基线：无。；指标：每任务成功率（分布）。；结果：任务难度分布均衡、覆盖零成功到高成功；正文称借此发现并检查零成功任务的标注（图中无具体数值表）。（附录 A p.13；Figure 7）

**作者明说的局限**：
- 作者明说 reward 是必要非充分条件：r=1 只说明最终 DB 与输出满足标注，agent 可能在没有明确用户确认的情况下执行写操作、违反 policy 却仍得 1（§3 p.4）。
- 作者明说用户模拟器的限制：(1) user instruction 可能有 typo 或歧义；(2) instruction 不一定包含领域知识（用户不知道复杂 policy 是合理的）；(3) 模拟 LM 的推理、计算、长上下文记忆与指令对齐能力有限（§6 p.8-9）。
- 作者明说人工标注困难，且用 gpt-4-turbo FC 轨迹迭代调整 user prompt 会引入 implicit bias（§6 p.9）。
- 只有两个合成客服域（retail、airline），policy/API 相对真实世界已简化；作者把 medical/tax/legal 等更复杂域列为未来工作（§4.1 p.5-6；§6 p.9）。
- 规则奖励不检查 policy 遵循与对话质量；作者提出未来加 LM checks 等更多成功判据（§6 p.9）。
- 单任务 30 个 agent action 的上限对长任务有截断风险，论文未分析截断对失败率的贡献（inference）。
- 未找到 user simulator 模型/温度消融、Table 2 的置信区间/误差棒、或 trial 间方差的定量报告（证据不足）。
- 评测成本高：每任务 agent $0.38 + user $0.23，pass^k 需要 k 倍 trial，成本随 k 线性增长（§5.1 p.7）。

**关联 Kiana 模块**：`kiana-evals`、`kiana-agent-core`、`kiana-ai`、`kiana-rpc-print`

**Kiana 当前状态**：Kiana 的评测能力集中在 kiana-evals，分两条路线：(1) TS 对齐的 docker/vitest 文档评测（with_docs/without_docs 变体、runs_per_variant、observations/report）；(2) native task suite（确定性 mock 模型驱动 kiana-agent-core 的完整工具循环，在 kiana-sandbox 下执行 testCommand，支持多 trial、pass@1/pass@k、well-formed%、cost/token、断点续跑与 replay）。与 τ-bench 相比，以下能力现有实现中未找到：(a) pass^k（k 次 trial 全部成功）与组合数无偏估计——NativeSummary 的 pass 指标只有 pass_at_1/pass_at_k，且 pass@k 用 any 实现（前 k 个 trial 任一通过即可）；(b) 以「最终状态 == ground truth」判分的结构化终态 grader——passed 只由 testCommand 退出码决定，也没有对 agent 最终用户可见消息的 required-output 检查；(c) LM 模拟用户、隐藏用户 instruction、###STOP### 终止等交互协议——harness 只按显式 prompt/reload step 驱动 AgentSession；(d) domain policy 注入/移除的规则遵循 ablation——现有变体只有 with_docs/without_docs。检索过的路径：crates/kiana-evals/src/{native.rs,harness.rs,plan.rs,report.rs,docker.rs}、crates/kiana-agent-core/src/agent_loop.rs、crates/kiana-ai/src/{types.rs,providers/mock.rs}、crates/kiana-rpc-print/src/{rpc_types.rs,rpc_mode.rs}。可复用件：trial 循环、TrialResult/NativeSummary、malformed 计数、ToolCall 类型、以及 RPC 的 prompt 命令（可作为外部模拟用户通道）。（证据：`crates/kiana-evals/src/native.rs:1；crates/kiana-evals/src/native.rs:743-771；crates/kiana-evals/src/native.rs:763；crates/kiana-evals/src/native.rs:776-795；crates/kiana-evals/src/native.rs:862-926；crates/kiana-evals/src/native.rs:886-892；crates/kiana-evals/src/native.rs:903-908；crates/kiana-evals/src/native.rs:1013；crates/kiana-evals/src/native.rs:1144-1195；crates/kiana-evals/src/harness.rs:4-5；crates/kiana-evals/src/harness.rs:49；crates/kiana-evals/src/harness.rs:1691-1701；crates/kiana-evals/src/plan.rs:47-66；crates/kiana-agent-core/src/agent_loop.rs:492；crates/kiana-ai/src/types.rs:433-462；crates/kiana-ai/src/providers/mock.rs:1-24；crates/kiana-rpc-print/src/rpc_types.rs:264-276`）

**与 Kiana 问题的契合**：中等。论文的原始问题是「多轮人机交互 + 领域 policy 遵循 + 多次 trial 可靠性」的评测；Kiana 当前的真实问题是 coding agent 的行为保真、长会话压缩/恢复、工具执行可靠性与评测闭环。二者共享的方法论问题是：如何衡量 agent 在同一任务多次运行中的一致性与规则遵循，以及如何用终态而非轨迹判分。kiana-evals 已有 trials/pass@k/报告基础设施，因此 pass^k、终态 grader、模拟用户、policy 变体这四件事有明确落点；但论文的客服域数据、绝对分数、POMDP 运行时与 gpt-4 时代模型结论对 Kiana 没有直接外部效度，必须重新设计 coding 任务与 grader 后才能验证收益。

**可迁移**：
- 在 kiana-evals 的 NativeSummary 增加 pass^k（全 k 次成功）：现有 pass@k 是「前 k 个 trial 任一通过」（crates/kiana-evals/src/native.rs:886-890），应新增 pass_hat_k = E_task[C(c,k)/C(n,k)] 并保留 pass@k；trials 配置已存在（native.rs:1013, 1802-1808），实现时要求 n ≥ k，n < k 时显式报错或跳过并标注。
- 为 native suite 增加结构化终态 grader：现在 pass 只由 testCommand 退出码决定（crates/kiana-evals/src/native.rs:1187-1193）。可在 meta.json 增加 finalState（目录/文件哈希或 JSON 状态）并在 trial 结束后比对，允许不同工具轨迹达到同一正确终态，对应论文的 r_action（§3 p.4）。
- 把 r_output 做成断言层：论文要求 agent 最终消息包含必要信息（§3 p.4）。Kiana 可在 task meta 中声明 requiredSubstrings/requiredFacts，对最后一次 assistant 文本或用户可见消息做检查，而不是只依赖测试命令。
- 多轮模拟用户：复用 harness 的 AgentSession.prompt 驱动（crates/kiana-evals/src/harness.rs:49,1692-1701）或 RPC 的 prompt 命令（crates/kiana-rpc-print/src/rpc_types.rs:131-132,264-275），实现独立 simulator，只把 assistant 的用户可见文本喂给它（屏蔽 tool calls/tool results），隐藏 instruction 与 ground truth 对被测 agent 不可见，收到 ###STOP### 结束；对应论文 §3 p.3 的隔离设计。
- policy 变体 ablation：在 eval plan 的 variant 轴上增加 with_policy/without_policy（当前只有 with_docs/without_docs，crates/kiana-evals/src/plan.rs:54-76），把 domain policy 注入 system prompt 前后各跑一遍，报告 pass^1 差值；这是论文 Table 3 的直接对应，但需先定义 Kiana 域的 policy 文本与可检查规则。
- 工具调用语义错误指标：Kiana 已统计 malformed（crates/kiana-evals/src/native.rs:763,903-911），可再按「不存在的路径/ID、错误参数、重复写」分类并保留每类计数；对应论文 wrong argument 33.3%、wrong info 22.2% 的失败分解（§5.2 p.7-8）。
- 按任务规模分层报告：论文按 ground-truth write action 数量展示难度（Figure 6 p.8）。Kiana 可把 task 按所需文件改动数/工具调用数分层，报告每层 pass^k，避免平均分掩盖长任务退化。
- 成本拆分：TrialResult 目前只有 tokens/cost 合计（crates/kiana-evals/src/native.rs:743-771）；增加 input/output token 与 system prompt/tool schema 占比，验证论文观察到的 input 占 95.9% 是否在 Kiana 复现（§5.1 p.7），用于优化 system prompt 成本。

**不适合迁移**：
- τ-retail/τ-airline 的数据库、API、policy 文本、任务标注与绝对分数不可直接搬进 Kiana：它们是合成客服域数据，论文没有 coding agent 实验；对 Kiana 的外部效度属于 inference，未经证据支持。
- 不要把 POMDP + hidden Sdb/Suser 当作 Kiana 的新 runtime 状态模型：Kiana 的状态是真实文件系统、会话 transcript 与工具副作用，已有 session/recovery 语义；照搬会引入重复状态层，与现有 kiana-session-core 持久化语义冲突。
- pass^k 需要同一任务的 i.i.d. 随机 trial；Kiana native suite 用确定性 mock 轨迹（crates/kiana-evals/src/native.rs:1-2；crates/kiana-ai/src/providers/mock.rs:22-24），同一 task 的重复 trial 不会产生论文意义上的随机性。直接加 pass^k 会得到与 pass@1 相同的值；必须先有真实模型采样或可控的多轨迹随机源。
- 模拟用户不是产品组件：Kiana 的产品形态是人类用户经 TUI/RPC 与 agent 交互；引入 LM 用户模拟器只对离线 eval 有意义，且会引入额外模型成本与非确定性，不应进入 AgentSession 主路径。
- 论文的 rule-based reward 只检查最终 DB 与输出子串，作者自己承认会漏掉 policy 违规（§3 p.4）；不要把它当作完整正确性 oracle，Kiana 的 grader 仍需测试命令、权限决策与人工审查共同支撑。
- 论文的用户模拟器固定为 gpt-4-0613、温度 1.0；模拟器行为偏差会被计入被测 agent 的 pass^k。Kiana 若实现，需要单独校准模拟器并报告其模型版本/采样参数与随机种子，不能照抄论文的模型选择。
- 30 action 上限、agent 温度 0.0、gpt-4o 时代的价格与模型分数不可外推到当前 Kiana 使用的模型；论文的 pass^8 < 25% 不是对任意 agent 的通用可靠性结论。

**证据与版本风险**：
- 版本证据：manifest.version 记「未标注版本（按提交包）」；PDF 页眉为 arXiv:2406.12045v1 [cs.AI] 17 Jun 2024。解包 reference_paper/arXiv-2406.12045.tar.gz 核对 main.tex 与 PDF v1 正文一致，未发现源码包与 PDF 内容冲突；但本条目只代表 v1，不能代表后续修订版。
- venue 只到 preprint：PDF 首页写 'Preprint. Under review'，源包用 neurips_data_2024.sty 的 [preprint] 选项，没有 proceedings 页码或 DOI；不能据此断言 NeurIPS 录用。
- Table 2 与 Table 3 的 gpt-4o τ-airline 数值不一致：Table 2 为 35.2，Table 3 的 with-policy 为 33.2；正文未解释两次运行的 trial 数/采样差异，点估计不能当作精确可复现值。Table 2 也没有置信区间/误差棒。
- pass^8 < 25% 只有摘要/正文的定性阈值；Figure 4 是曲线图，正文未给每个 k 的数值，也未说明每个任务实际跑了多少 trial（n），无法从文本复算 pass^k 的无偏估计。
- agent 温度 0.0、用户温度 1.0（§5 p.6），而 §3 p.4 把 trial 间随机性描述为 'LM sampling of the user and agent messages'。若 agent 采样确为贪心，pass^k 的 trial 间差异主要来自模拟用户；这会把「用户模拟器方差」计入 agent 可靠性（inference）。
- 成本算术不自洽：agent $0.38 + user $0.23 = $0.61/任务，τ-retail 115 任务应为约 $70；正文称 'one trial per task costs around 200 dollars'，两者不一致（可能指两个域合计、3 trials 或未说明的额外开销，但正文只给了 τ-retail 的单项成本，无法核对）。不要把 $200 当作已核实的单 trial 成本。
- 用户模拟器固定为 gpt-4-0613；未找到 user-simulator 模型/温度消融或敏感性分析（未找到/证据不足）。模拟器能力（推理、计算、长上下文、对齐）是作者自述的已知风险（§6 p.8-9）。
- 奖励是 rule-based：作者明确承认 r=1 是成功必要非充分条件，agent 可能未获用户确认就执行写操作而仍得 1（§3 p.4）；因此论文的 pass^k 会高估 policy 遵循，不能当完整正确性 oracle。
- 人工标注用 gpt-4-turbo FC 轨迹迭代调 user prompt（§4 Stage III p.5），作者自述存在 implicit bias（§6 p.9）；任务分布与难度受此影响。
- 只有两个合成客服域（retail 115 / airline 50），policy 与 API 经过简化；没有 coding/repo 任务，也没有 Kiana 型工具链实验。把结论外推到 coding agent 属 inference，无实验证据。
- 单任务 30 action 上限（§5 p.6）对长任务的截断效应未分析；Figure 6 显示写操作越多越难，但未区分能力不足与预算截断（inference）。
- PDF 文本层把 Figure 5 的标签与百分比打乱；本条目按正文描述（wrong argument + wrong info 约 55%、wrong decision 25%、partial 19%）与 36 条的 12/8/9/7 分解交叉核对后归类，仍可能与原图配色有细微出入。
- 本地参考库除论文 PDF 与 arXiv 源码包外，还有同作者线（Sierra Research，Karthik Narasimhan 参与）的 τ²-bench 官方后继仓库 reference_project/tau2-bench（commit 033bf08，MIT；README.md:5、README.md:320 指向 arXiv:2506.07982），可作为部分实现证据；但它不是 2024 年的 τ-bench v1，版本与协议均有差异，不能替代 v1 源码，故本条目关于论文协议的结论仍以 v1 PDF/源码包为 source。抽样核对（tau2-bench 当前快照）：src/tau2/domains/retail/ 与 src/tau2/domains/airline/ 都保留 tools.py + environment.py + data_model.py 以及 data/tau2/domains/{retail,airline}/{db.json,policy.md,tasks.json}，与论文的 JSON DB + Python API + policy + task 结构同源；但当前 tasks.json 为 retail 114、airline 50（论文 v1 为 115/50），仓库还迭代出 banking_knowledge、telecom 等域；src/tau2/user/user_simulator.py:142-155 的 is_stop 除 ###STOP### 外还接受 ###TRANSFER###/###OUT-OF-SCOPE###（user_simulator_base.py:51-53），并支持 dual-control 工具消息与 voice 变体；src/tau2/evaluator/evaluator_env.py:118-131 用 DB hash 比对判分，evaluator_communicate.py:62-105 默认用 pinned semantic judge 判断 communicate_info，同时保留 substring 模式（semantic_communication.py:42-46），与 v1 的纯子串 routput 不完全相同。tau2 与 v1 的逐条差异尚未对齐（证据缺口）。

#### arXiv-2506.07982

**标题**：τ²-Bench: Evaluating Conversational Agents in a Dual-Control Environment

- **作者**：Victor Barres, Honghua Dong, Soham Ray, Xujie Si, Karthik Narasimhan
- **年份 / 发表**：2025 / arXiv preprint（NeurIPS 2025 模板；首页标注 Preprint. Under review）
- **arXiv / 版本**：`2506.07982` v1（PDF 页脚 arXiv:2506.07982v1 [cs.AI] 9 Jun 2025；manifest 记为「未标注版本（按提交包）」）
- **本地路径**：`reference_paper/arXiv-2506.07982.tar.gz`；PDF：`reference_paper/pdf/2506.07982.pdf`
- **分类**：评测、Benchmark 与实验框架；**相关性**：medium

**原始问题**：现有对话式 agent benchmark 基本是单控（single-control）环境：只有 agent 能调用工具改变世界，用户只是被动提供偏好与信息。真实技术支持等场景要求用户也按 agent 的指令操作共享环境（重启手机、切换飞行模式等）。同时，用户模拟器的可靠性缺少系统评估方法，agent 的纯推理失败与沟通/协调失败也难以分离诊断（Abstract p.1；§1 p.1-2）。

**方法**：提出 τ²-bench：在 τ-bench 基础上加入双控 telecom 域，agent 与 user 各自拥有独立数据库和工具，并用 Dec-POMDP 形式化；任务由 (initialization, solution, assertion) 原子子任务程序化组合并自动验证；用户模拟器与环境强耦合（受工具与可观测状态约束）；用 pass^k、No-User/Oracle-Plan 消融以及按动作数、子任务数、issue type、persona 分桶做细粒度失败归因（Abstract p.1；§1 p.2；§3 p.4）。

**关键机制**：
- **双控 Dec-POMDP 形式化**：环境定义为元组 (S, {A_i}, {O_i}, T, R, U, M)：全局状态 S = S_world ⊗ S_history，S_world = S_db,agent ⊗ S_db,user；每回合仅一个玩家行动，动作为工具调用或自然语言消息（同一回合不能既发消息又调工具）；观测为工具返回或对方消息；奖励 R: S → [0,1] 由最终状态（数据库与 history）判定。该形式化是论文的建模描述；快照仓库没有对应的 Dec-POMDP 类型或状态机，属论文文本级证据。（证据：`§3.1 p.4（元组及各分量定义；无编号公式）；论文文本级，无代码对应`，证据等级：source）
- **组合式可验证任务生成器**：每个原子子任务 t 表示为 ({f_t,k^init}, {f_t,k^sol}, {f_t,k^assert})；互斥或替代子任务归入同一组，组合任务从每组至多选一个并拼接函数调用。自动校验正确性：先应用 init 再应用 sol 后所有 assert 必须满足，并且只应用 init 时任务不得已解决。telecom 用 15 个原子子任务组覆盖 3 类 intent，组合出 2285 个任务，再抽样 114 个。快照代码：compose_tasks 对 SelectionSet 做笛卡尔积并跳过全空组合（tasks/utils.py:61-110）；TaskManager.create_task 把 init_funcs 写成 initialization_actions、fix_funcs 写成 evaluation_criteria.actions、并生成 env_assertions（tasks/manager.py:82-138）；verify_task 在每次 solution action 后断言环境仍未修复、全部执行后才断言修复（tasks/manager.py:197-227）。按快照 3 个 intent 模块去重后的 SelectionSet 计数为 14 组（service 5、mobile_data 6、mms 3），论文正文称 15 组；tasks_full.json/tasks.json 为 2285 条，split_tasks.json 的 base 集为 114 条。（证据：`§3.2 Stage 3 p.5-6；Table 1 p.5；Appendix A p.14（表 3）；代码级：reference_project/tau2-bench/src/tau2/domains/telecom/tasks/utils.py:24-110；reference_project/tau2-bench/src/tau2/domains/telecom/tasks/manager.py:82-138, 197-227；reference_project/tau2-bench/src/tau2/domains/telecom/tasks/create_tasks.py:14-83；数据：reference_project/tau2-bench/data/tau2/domains/telecom/tasks_full.json、split_tasks.json（base=114）`，证据等级：source）
- **环境耦合的用户模拟器**：user simulator 拥有独立数据库与读写工具（telecom 为 15 write、15 read；快照 user_tools.py 中 @is_tool(ToolType.READ/WRITE) 各 15 个）；工具只返回 str/人类可读输出；user prompt 把工具调用约束为反应式（仅在 agent 请求或回答其问题时），并在 agent 一次要求多个 action 时要求逐个执行。快照 orchestrator 仅在 validate_communication=True 时校验单条消息只能是文本或工具调用之一（不能同时；默认不校验，runner 由 enforce_communication_protocol 开启），且协议层允许一条消息携带多个 tool_calls；『一次一个工具』是 prompt 软约束而非协议校验。用户行为由工具可用性与可观测状态约束，而不是只靠长自然语言提示。 终止协议：user_simulator_base.py:51-53 定义 ###STOP###/###TRANSFER###/###OUT-OF-SCOPE###；user guidelines 要求目标满足时输出 ###STOP###、被转人工时输出 ###TRANSFER###（guidelines.py:189-190）；orchestrator 收到 user 的 STOP 时以 USER_STOP 结束（orchestrator.py:599-601, 862-864）。（证据：`§1 p.2（设计原则）；§3.1 p.4（用户动作空间）；Appendix C.2 p.21-22（user prompt）；代码级：reference_project/tau2-bench/src/tau2/domains/telecom/user_tools.py:26-61, 95-1096（30 个 @is_tool，15 READ + 15 WRITE）；reference_project/tau2-bench/src/tau2/user/user_simulator.py:61-225；reference_project/tau2-bench/src/tau2/orchestrator/orchestrator.py:380-384, 742-745；reference_project/tau2-bench/src/tau2/user/guidelines.py:131-134, 247；测试：reference_project/tau2-bench/tests/test_domains/test_telecom/test_user_tools_telecom.py:40-297、reference_project/tau2-bench/tests/test_orchestrator.py:454-492；reference_project/tau2-bench/src/tau2/user/user_simulator_base.py:51-53；reference_project/tau2-bench/src/tau2/user/guidelines.py:189-190；reference_project/tau2-bench/src/tau2/orchestrator/orchestrator.py:599-601, 862-864`，证据等级：source）
- **用户模拟器可靠性审计**：对 gpt-4.1 生成的真实轨迹做人工标注，每条对话由两名标注者按四项标准检查：遵守 User Simulator Guidelines、遵守 User Instructions、正确使用 User Tools、对话自然且一致。错误分为 task-critical（阻止任务完成）与 task-benign（不影响完成）。（证据：`§4.3 p.10；Appendix E p.43（人工标注研究，仓库无对应的自动化审计实现）`，证据等级：source）
- **pass^k 可靠性指标**：沿用 τ-bench 的 pass^k：衡量 k 次独立运行的一致性；本文用 k=1..4 展示 telecom 的分数随 k 下降快于 airline。论文正文没有给出公式或聚合细节；快照实现为 pass_hat_k = C(success_count, k) / C(num_trials, k)（src/tau2/metrics/agent_metrics.py:113-126，注释指向 τ-bench 论文 2406.12045），即从全部 trial 中随机抽 k 次全成功的概率（all-k 语义），而不是 k 次运行的平均成功率。（证据：`§2 p.2（对 τ-bench 的描述）；§4.2 p.7 与 Figure 3 p.7（实际使用）；代码级：reference_project/tau2-bench/src/tau2/metrics/agent_metrics.py:113-126, 167-181`，证据等级：source）
- **三模式失败归因消融**：Default：agent 与 user 双控协作；No-User：给 agent 一张问题 ticket，agent 控制包括用户工具在内的所有工具（快照对应 LLMSoloAgent + DummyUser + solo_mode 环境，llm_agent.py:331-497、runner/build.py:58-78, 188-216）；Oracle Plan：给 agent 完整的工具调用序列（含 user 动作）（快照对应 LLMGTAgent，llm_agent.py:176-227 把 evaluation_criteria.actions 注入 system prompt）。Default 与 Oracle Plan 的差用于估计推理负荷，No-User 与 Default 的差用于估计双控/沟通成本。（证据：`§4.2 p.7-8；Figure 4 p.8；代码级：reference_project/tau2-bench/src/tau2/agent/llm_agent.py:176-227, 331-497；reference_project/tau2-bench/src/tau2/runner/build.py:58-78, 188-216；reference_project/tau2-bench/src/tau2/orchestrator/orchestrator.py:388-397`，证据等级：source）
- **多类别任务评估标准**：任务成功可由 DB check、status assertions（最终世界状态断言）、natural language assertions（最终 history 的自然语言条件）、communication info check、action matching（每个 solution 函数是否出现在真实 agent-user 轨迹）判定。快照 evaluator 以 task.evaluation_criteria.reward_basis 选择分量并按乘积组合（evaluator.py:25-86；evaluator_env.py:152-163）。论文 §3.3 称 telecom 只使用 assertion functions；快照 2.0 的正常 telecom 任务 reward_basis=[ENV_ASSERTION]，expected-failure（转人工）任务追加 ACTION 以匹配 transfer_to_human_agents 调用（tasks/manager.py:104-115）。 evaluate_simulation 只对 AGENT_STOP/USER_STOP 评分，其它终止原因直接 reward=0（evaluator.py:122-134）。（证据：`§3.3 p.6；Appendix B.2 p.20；代码级：reference_project/tau2-bench/src/tau2/evaluator/evaluator.py:25-86, 122-134；reference_project/tau2-bench/src/tau2/evaluator/evaluator_env.py:152-163；reference_project/tau2-bench/src/tau2/domains/telecom/tasks/manager.py:104-136`，证据等级：source）
- **Persona 条件化任务**：每个 telecom 任务随机分配 None/Easy/Hard persona：Easy 为熟悉手机日常功能的用户，Hard 为技术知识有限、容易焦虑的用户；persona 写入 user simulator 的 scenario，用于测试 agent 对用户技术水平的适应。快照代码在任务生成时按 PERSONAS 轮转赋值并把 persona 文本写进 user_scenario（tasks/const.py:10-26、tasks/manager.py:137）；2.0 另有运行期 PersonaConfig（verbosity/interrupt_tendency，data_model/persona.py:42-66），与论文 v1 的任务 persona 不是同一机制。（证据：`§3.2 p.6；Appendix A.1 p.14-15；Figure 7 p.10；代码级：reference_project/tau2-bench/src/tau2/domains/telecom/tasks/const.py:10-26；reference_project/tau2-bench/src/tau2/domains/telecom/tasks/manager.py:137；reference_project/tau2-bench/src/tau2/data_model/persona.py:42-66`，证据等级：source）

**实验与结果**：
- 设置：agent 为 gpt-4.1-mini-2025-04-14、gpt-4.1-2025-04-14、o4-mini-2025-04-16、claude-3-7-sonnet-20250219；user simulator 固定为 gpt-4.1-2025-04-14；温度 0；每任务 4 次运行；telecom 114 个任务、retail 115、airline 50（§4.1 p.6；Table 1 p.5）。；基线：同一批模型在 τ-bench 的 retail/airline 单控域上的结果；telecom 内部以 No-User 与 Oracle Plan 模式为对照（Figure 4）。；指标：pass^k（k=1..4）；结果：gpt-4.1 的 pass^1 从 retail 74%、airline 56% 降到 telecom 34%；§4.2 正文称 gpt-4.1-mini、o4-mini、claude-3.7-sonnet 的 telecom pass^1 约为 50%（claude-3.7-sonnet 49%），但 §1 引言 p.2 明确给出 o4-mini 42%、claude-3.7-sonnet 49%、gpt-4.1 34%；Figure 3 p.7 的 k=1 柱值亦为 o4-mini 0.42、gpt-4.1 0.34（图读数），与引言一致，与正文的『约 50%』不一致。摘要未给出这些具体数字。telecom 的 pass^k 随 k 增加下降得比 airline 更快，说明一致性更差。（§1 p.2；§4.2 p.7；Figure 3 p.7）
- 设置：telecom 域，gpt-4.1 与 o4-mini，Default / No-User / Oracle Plan 三种模式。；基线：Default 为协作基线；No-User 与 Oracle Plan 分别移除沟通需求和推理需求。；指标：pass^1；结果：正文报告从 No-User 到 Default，gpt-4.1 下降 18 个百分点、o4-mini 下降 25 个百分点。Figure 4 柱状图读数约为 gpt-4.1 0.34/0.52/0.73、o4-mini 0.42/0.67/0.96（Default/No-User/Oracle Plan），与正文降幅一致；柱值为图读数推断。（§4.2 p.7-8；Figure 4 p.8）
- 设置：telecom 域，gpt-4.1 与 o4-mini，对比 original policy 与 workflow-based policy，覆盖 Default/No-User/Oracle Plan。；基线：original policy。；指标：pass^1；结果：workflow policy 在 Default 和 No-User 下略优于 original policy；但在 Oracle Plan 下反而伤害两个模型的表现。作者假设：agent 已拿到 ground-truth 动作序列时，workflow 信息造成混淆。正文未给出具体数字。（§4.2 p.8；Figure 4 右图 p.8）
- 设置：telecom 域，按解决任务所需动作数分桶，以及按不同子任务数分桶；gpt-4.1 与 o4-mini，Default 与 No-User 模式。；基线：同一模型在另一模式下的结果。；指标：pass^1；结果：动作数增加时成功率下降，Default 模式在 >7 actions 时接近 0；No-User 整体更高，但两种模式的差距从约 0.3-0.4 缩小到 <0.2。子任务数增加时也呈下降趋势，说明长程可靠性本身是瓶颈，沟通不是唯一原因。（§4.2 p.8；Figure 5 p.8）
- 设置：telecom 域，按 issue type（service_issue、mobile_data_issue、mms_issue）分桶，4 个模型。；基线：不同 issue type 之间比较。；指标：pass^k；结果：service_issue 最简单；mobile_data_issue 与 mms_issue 通常需要先诊断并解决底层 service_issue，是多阶段、条件化任务，成为主要失败来源。模型间排序略有差异：claude-3.7-sonnet 在 mobile_data_issue 上优于 o4-mini，但在 service_issue 上更差。（§4.2 p.9；Figure 6 p.9）
- 设置：telecom 域，按 persona None/Easy/Hard 分桶，4 个模型。；基线：persona 类型之间比较。；指标：pass^k；结果：Easy persona 的表现优于 Hard；None persona 与 Hard 持平或更低。作者据此强调部署前需要用明确定义的用户 persona 做测试。（§4.2 p.9-10；Figure 7 p.10）
- 设置：人工标注 gpt-4.1 agent + gpt-4.1 user simulator 的交互轨迹：airline 100 条、retail 50 条、telecom 50 条；每条对话由两名标注者独立检查。；基线：τ-bench 的 retail/airline 用户模拟器错误率。；指标：critical / benign / total error rate；结果：airline：13 条 critical（13%）、34 条 benign（34%）、47 条 total（47%）；retail：6 条 critical（12%）、14 条 benign（28%）、20 条 total（40%）；telecom：3 条 critical（6%）、5 条 benign（10%）、8 条 total（16%）。telecom 错误率最低，作者归因于环境与工具对用户行为的约束；telecom 的 8 个错误全部是提前返回 TRANSFER token。（§4.3 p.10；Table 2 p.10；Appendix E p.43）
- 设置：gpt-4.1 agent 配 gpt-4.1 user simulator，全部域跑 1 trial。；基线：无（成本报告，不是效果对比）。；指标：每任务美元成本；结果：agent 平均 $0.086/任务，user simulator $0.059/任务；全部域跑 1 trial 约 $40。（§4.1 p.7）

**作者明说的局限**：
- 工具增强用户模拟器的方法尚未应用到既有 airline/retail 域；作者明确将其列为未完成工作（§5 p.11）。
- domain curation 仍高度依赖人类专家；如何自动化 domain curation 是未来工作（§5 p.11）。
- 没有显式建模客服场景固有的 expert-novice gap，无法评估 agent 理解用户心智模型并调整解释的能力（§5 p.11）。
- 用户模拟器仍会出错：telecom 总错误率 16%、critical 6%；telecom 的标注错误全部是提前返回 TRANSFER token（§4.3 p.10；Appendix E p.43）。
- 需要转人工（transfer）的任务无法由 agent 单独解决，是任务集合中的特殊类别（§4.2 p.8）。
- 程序化生成与自动验证的『可证明正确』只覆盖新 telecom 域；retail/airline 依赖人工梳理和迭代审查（Appendix B p.20）。
- 论文只在 4 个 LLM、单一 user simulator、单一新 domain 上验证；结果不能直接外推为通用 agent 能力（§4.1 p.6；§4.2 p.7）。

**关联 Kiana 模块**：`kiana-evals`、`kiana-agent-core`、`kiana-session`、`kiana-permissions`

**Kiana 当前状态**：kiana-evals 当前有两条评测路径：(1) docs A/B 文档评测（without_docs/with_docs 两个镜像、Vitest JSON 报告归一、report.json/report.txt）；(2) native task suite（meta.json + solution/tests/examples，确定性 mock 模型驱动 kiana-agent-core 的完整工具循环，testCommand 退出码判定，支持 trials、断点续跑与 replay）。native 汇总只有 pass@1 和 any-pass pass@k（每个任务 k 个 trial 至少一个通过），没有 all-k 可靠性指标；suite 只有单一 agent，没有第二个玩家/用户工具集，没有 init/solution/assertion 原子任务组合与自动正确性校验，任务判定只有 testCommand 退出码。现有实现中未找到可执行的 user simulator、simulated user 或 dual-control 实现（检索过 crates/kiana-evals/src、crates/kiana-agent-core/src、crates/kiana-session/src 以及全 workspace 的 *.rs/*.ts/*.md；docs/adr/work-orchestration.md:616-665 有 τ-bench/pass^k 的决策性引用，并明确 tau2-bench 被 skip，但不构成运行时/评测实现）。kiana-agent-core 的一次 run 只有 agent 自己的消息与工具调用事件；kiana-session 的用户入口是 prompt() 与权限审批（PermissionRequested），用户不能像 τ²-bench 的 user simulator 那样拥有独立工具集并直接修改环境状态。（证据：`crates/kiana-evals/src/native.rs:1-52；crates/kiana-evals/src/native.rs:776-784；crates/kiana-evals/src/native.rs:862-901；crates/kiana-evals/src/plan.rs:47-65；crates/kiana-evals/src/harness.rs:49；crates/kiana-evals/src/report.rs:1754-1790；crates/kiana-agent-core/src/types.rs:158；crates/kiana-agent-core/src/types.rs:544；crates/kiana-session/src/agent_session/session_queue.rs:145；crates/kiana-session/src/agent_session/types.rs:307；crates/kiana-permissions/src/approval.rs:60；docs/adr/work-orchestration.md:616-665`）

**与 Kiana 问题的契合**：中等。τ²-bench 是客服对话型 agent 的双控评测，不是 coding agent 架构；其 Dec-POMDP、用户工具集和客服域材料不能直接搬进 Kiana 的单 agent LocalSet 运行时。但 kiana-evals 作为评测框架可直接吸收四类方法：all-k 可靠性指标、原子任务组合与自动断言、把『agent 独自完成』与『需要用户配合完成』分开的模式消融、以及用户模拟器错误分级。对 coding agent 而言，双控的现实映射是权限审批、用户在本机执行命令/安装依赖/粘贴输出等交互；这部分需要独立 ADR 并在真实产品入口验证，不能仅凭本论文推断收益。

**可迁移**：
- 在 kiana-evals native suite 中新增 all-k 可靠性指标：每个任务的 k 个 trial 全部通过才算成功，与现有 any-pass pass@k 并列输出；落点为 crates/kiana-evals/src/native.rs:776-784 的 NativeSummary 与 :862-901 的 recompute_summary，以及 tests/native_suite.rs。论文未给 pass^k 公式，快照实现为 C(success,k)/C(n,k)（all-k 语义）；实现前仍应按 τ-bench 原文 [26] 写清语义。
- 把 native suite 的 meta.json 扩展为 (init, solution, assert) 原子子任务组，支持程序化组合与自动校验：应用 init 后 assert 必须不满足，应用 solution 后 assert 必须满足；落点为 crates/kiana-evals/src/native.rs 的任务加载与 workspace 重置逻辑，可复用现有 sandbox CommandRunner 执行初始化与断言命令。
- 在任务判定中增加显式断言分类：环境状态断言（文件/仓库状态）、action matching（要求的工具调用是否出现）、通信/最终回答断言；现状只有 testCommand 退出码。落点为 TrialResult（crates/kiana-evals/src/native.rs:743）与 meta.json schema。
- 新增 user-in-the-loop 评测模式：第二个受限模型只能使用小工具集（批准/拒绝权限、在独立 workspace 执行一条命令、回传输出），观测来自真实状态而非自由文本；落点为 kiana-evals harness 的 step 驱动（crates/kiana-evals/src/harness.rs:49）之外的独立 suite 模式，并复用 kiana-agent-core 的 AgentTool/AgentEvent 接口。此改动需要 ADR，且必须遵守单线程 LocalSet/!Send 约束。
- 引入失败归因消融：同一任务分别用 no-user（agent 拥有全部工具）、user-in-the-loop、oracle-plan（注入解题步骤）三种模式运行，分别估计推理与协调成本；落点为 native.rs 的运行选项与 report 聚合。
- 把 critical/benign 错误分级与双人标注流程用于 kiana-evals 的失败样本：除自动 score 外，额外产出标注 artifact（可仿照 crates/kiana-evals/src/report.rs:68 的 kianaSessionJsonl 快照机制），用于区分 harness 错误、模型错误与任务规格错误。

**不适合迁移**：
- 把 Dec-POMDP 当作 Kiana 运行时架构：Kiana 是单线程 LocalSet 上的单 agent 事件循环（crates/kiana-agent-core/src/agent_loop.rs），引入第二个自主玩家/独立 runtime 会复制 agent loop 与 WorkStore，违背现有设计；Dec-POMDP 只应作为评测模型使用。
- telecom 域本身（手机 mock、CRM、客服 policy、persona 文案）以及 retail/airline 材料是客服领域工件，对 coding agent 没有直接对应物。
- pass^k 作为唯一优化指标、以及 temperature 0 + 4 次重复的设置：native suite 当前是确定性 mock 模型（crates/kiana-evals/src/native.rs:1-52），真实模型重复运行有成本；且论文的用户模拟器本身有 16% 错误率，会污染该指标。
- 组合生成器的『可证明正确』不能替代 Kiana 的 shell 测试真值：它要求完整建模环境与 assert 函数；native task 以 testCommand 退出码为最终真值，不能为了组合性把真实 shell 测试换成内存模型。
- 用户工具只返回人类可读输出、用户只做反应式调用这一约束是 mocked phone 的产物；coding agent 的 read/bash/edit 工具需要向 agent 返回结构化数据用于推理，不能照搬。
- persona 条件化（Easy/Hard/None）在编码场景没有经过验证的等价物，不应直接引入。

**证据与版本风险**：
- 仅为 arXiv v1（2025-06-09，Preprint. Under review），未见同行评审版本；结论可能随版本变化。
- 本地参考库包含 τ²-bench 官方代码仓库 reference_project/tau2-bench：remote https://github.com/sierra-research/tau2-bench.git，commit 033bf082f48e4a3c6a1256208e93cf2ce9c3bb6f，快照日期 2026-11-04，MIT 许可（LICENSE:1-3）；README.md:5 的 arXiv badge 与 README.md:320-323 的 BibTeX 均指向 arXiv:2506.07982。本轮已按该 commit 对 UserSimulator、orchestrator 消息规则、telecom user tools、任务生成/校验、evaluator 与 pass^k 实现做代码级抽查。
- 但本地快照是 τ-bench 2.0（README.md:15；pyproject.toml:7 version=2.0.0），并非论文 v1 的发布版本：README.md:89-101 明确 2.0 的英语 retail/telecom 各替换 50 个任务、增加 persona block、改用语义 communication judge 与 gpt-5.4-mini NL judge 等，2.0 分数与 1.x leaderboard 不可比。仓库为浅克隆（git rev-list --count HEAD=1，无 v1.0.1 tag），无法 diff 到论文 v1 对应提交；代码级证据只能确认机制存在与大致语义，不能证明论文 v1 的每个实现细节，也不能复现论文数字。
- pass^k 公式与聚合方式本文未给出；快照实现为 math.comb(success_count,k)/math.comb(num_trials,k)（reference_project/tau2-bench/src/tau2/metrics/agent_metrics.py:113-126，注释指向 arXiv:2406.12045），即从全部 trial 中抽 k 次全成功的概率（all-k 语义）；这只能证明快照实现，论文 v1 是否采用同一实现仍需回查 τ-bench [26] 原文。
- Table 2 标题写 telecom『no critical errors were reported』，但同表 telecom 行和 §4.3 正文都报告 3 (6%) critical errors；论文内部不一致。
- §4.2 p.7 称 gpt-4.1-mini、o4-mini、claude-3.7-sonnet 的 telecom pass^1 约为 50%，但 §1 引言 p.2 给出 o4-mini 42%、claude-3.7-sonnet 49%（gpt-4.1 34%；LaTeX 源 contents/intro.tex:15），Figure 3 p.7 的 k=1 柱值同样为 o4-mini 0.42、gpt-4.1 0.34（图读数）；正文与引言/图的口径不一致，引用具体数值时应标注来源。42% 不在摘要中，摘要未列具体 pass^1 数值。
- Figure 4 的柱值只能从 PDF 图读取；正文只给出 18%/25% 的降幅。0.34/0.52/0.73 与 0.42/0.67/0.96 是图读数推断，不是正文数字。
- 用户模拟器错误率来自 50-100 条对话的人工标注，两名标注者，未报告 inter-annotator agreement 或置信区间，数值噪声较大。
- No-User 模式让 agent 控制用户工具（§4.2 p.7），同时改变了工具可用性与沟通需求；18%/25% 的降幅不能干净地归因为沟通成本。
- 实验仅 4 个 LLM、单一 user simulator（gpt-4.1）、temperature 0、k≤4、单一新 domain；不能外推为通用 agent 能力或产品性能。
- 用户模拟器可靠性提升把 domain 更换（telecom）与工具增强混在一起；作者明确未在 retail/airline 上重跑工具增强（§5 p.11），因果归因证据不足。
- 『可证明正确』只适用于程序化生成的 telecom 任务；retail/airline 仍是人工迭代审查。
- 任务生成器与用户模拟器的错误分类由作者自行定义和标注，未提供外部复现或独立审计。
- 论文称 telecom 只使用 assertion functions 评分（§3.3 p.6），但快照 2.0 的任务生成器对 expected-failure（转人工）任务把 ACTION 加入 reward_basis（tasks/manager.py:104-115）；引用该机制时需区分论文 v1 文本与快照代码。
- 论文称 telecom 有 15 个原子子任务组，快照代码 3 个 intent 模块去重后为 14 个 SelectionSet（service_issues.py:410-431、mobile_data_issues.py:476-508、mms_issues.py:258-278；5+6+3）；任务数据仍是 tasks_full.json/tasks.json 2285 条、split_tasks.json 的 base 集 114 条。组数差异可能是版本或计数口径，不能把 15 组当作代码事实。
- 『每回合只能发一条消息或调用一个工具』在快照代码中只部分成立：orchestrator 在 validate_communication=True 时强制单条消息不能同时含文本与 tool_calls（orchestrator.py:380-384, 742-745；默认 validate_communication=False，runner 由 enforce_communication_protocol 开启，build.py:652），但允许多个 tool_calls；『一次一个 action』是 user prompt 的软约束（guidelines.py:131-134, 247），不是协议校验。
- 双控 Dec-POMDP 形式化与用户模拟器人工标注审计是论文的分析框架/实验，仓库没有对应代码实现，仍是文本级证据；本条目不对其做代码级升级。

<a id="sec-6"></a>
## 6. 证据与版本风险

### 6.1 许可证限制

| 名称 | 许可证 | 影响 |
|---|---|---|
| AutoGPT | MIT + Polyform Shield（autogpt_platform/ 为 Polyform Shield） | autogpt_platform/ 为 Polyform Shield，不能按 MIT 复用 |
| ClaudeCode | 无许可证（非官方还原源码，版权归 Anthropic；仅限行为/文档研究，禁止复用代码） | 无许可证 + 非官方还原；禁止复用代码，只能作行为/文档证据 |
| langfuse | MIT + 专有（ee/ 等目录另许可） | ee/ 等目录另许可；复用前需逐目录确认 |
| mastra | Apache-2.0 + 专有（ee/ 目录另许可） | ee/ 目录另许可；复用前需逐目录确认 |
| restate | BUSL-1.1（限制托管服务用途） | BUSL-1.1；限制托管服务用途，不是 OSI 许可证 |
| rust-sdk | Apache-2.0（部分历史贡献仍为 MIT，见 LICENSE 过渡说明） | 部分历史贡献仍为 MIT；复用前需逐文件确认 |

### 6.2 快照时效

以下仓库的快照距 2026-11-10 超过 365 天，引用具体行为前应确认上游是否已变化：

- `acon`：快照 2025-10-14（392 天前）

### 6.3 证据不足或依赖推断的条目

| 名称 | 类型 | 说明（摘要，完整内容见对应条目） |
|---|---|---|
| A2A | 仓库 | A2A 的恢复/持久化只在规范层给出 MUST/SHOULD，未给出算法；若据此推断任何参考实现的崩溃窗口或重复副作用处理，属于证据不足。 |
| A2UI | 仓库 | typescript/agents/a2ui_agent/KNOWN_GAPS.md 列出未落地项：v0.8 与 Elemental/Atom 格式未实现（KNOWN_GAPS.md:11）、部分 blueprint conformance 未运行（:44-49）；Express 的 openStream 已实现，但在 wrapped 模式下无法恢复缺少 `<a2ui>` 开标签的块（:30-34），不能概括为“Express 不支持 open_stream”。README 的能力宣称不能全部当作已实现证据。 |
| AutoGPT | 仓库 | 只读约束下未运行任何测试或服务；test 级证据仅表示测试文件存在并断言了该行为，不代表本次快照上测试通过，也未验证 SDK 子进程路径。 |
| OSWorld | 仓库 | guest 镜像过期：docs/guest-image-status.md:3-15 明确当前 Ubuntu qcow2（2025-08-05 提交）早于 PR #500 的 X11 连接泄漏修复，旧镜像约 220 次截图后失败；基准信号可能反映基础设施而非 agent 能力，快照本身未运行验证。 |
| OpenManus | 仓库 | PlanningFlow 在 executor.run 返回后无条件标记完成（app/flow/planning.py:296-299），步骤失败也可能记为 completed；计划只存于进程内 dict（app/flow/planning.py:227），崩溃即丢。推断：不能作为 Kiana 恢复/持久化设计的正面参照。；推断：is_stuck 在主工具循环中基本失效——step 结束时最后一条是 tool 消息，duplicate_count 只统计 assistant content（app/agent/ba… |
| SWE-bench | 仓库 | SUITE_RAN 是逐测试 runner 维护的白名单正则（grading.py:31-50），新增框架可能把“跑了但零输出”误判为未运行，或把摘要文本误判为运行证据。 |
| actix | 仓库 | 测试只证明局部行为且本次未运行：公平性有单测 mailbox.rs:163-189，restart 有集成测试 actix/tests/test_supervisor.rs:42-71，broker 投递有 actix-broker/tests/delivery.rs:50-64；未运行测试，不能声明其在当前工具链下通过，也没有性能/容量实测数据支撑 256 这个常数。 |
| ag-ui | 仓库 | 协议一致性 fixture 的消费车道只有 TypeScript 与 .NET（conformance.test.ts 头注），Python 是否等价执行未见入口；‘跨 SDK 一致’这一结论证据不足（inference，需进一步核对 Python 测试）。 |
| ag2 | 仓库 | 证据缺口：受只读约束未运行任何测试，测试存在不等于当前 commit 全部通过；Hub 的 audit/expectations 只读到文档与调用点，未追踪完整失败路径；Python asyncio 的 Lock/gather 与 Kiana 单线程 LocalSet 的取消/所有权模型不可直接类比。 |
| agent-framework | 仓库 | 只读约束下未运行任何测试；测试文件存在只能证明设计意图与覆盖点，不能证明当前提交全部通过。 |
| agentdojo | 仓库 | README 链接的论文 arXiv 2406.13352 不在本地 reference_paper 目录，仓库内只有 README/CLAUDE.md 的宣称；攻击成功率与防御收益未在本地复现，相关结论属证据不足。 |
| agentscope | 仓库 | 服务与持久化未运行验证：app/storage 需要 SQL/Redis（_base.py:33 为抽象接口，_redis_storage.py:57 为 Redis 实现），按只读约束本次未启动。；测试证据有 mock 边界：压缩/权限/HITL 测试使用 MockModel/MockTool（如 tests/compress_context_test.py:111 的 RecordingStructuredMockModel），未证明真实 provider 的 count_tokens 与 generate_s… |
| cline | 仓库 | 在 sdk/packages/core/src/session 与 runtime/host 检索 flock/lockFile/lease 未找到会话文件锁（推断：多进程写同一 session 只有覆盖，没有跨进程互斥）；该仓库不能作为并发写安全性的证据来源。；本条目未执行任何 cline 测试（只读约束）；test 级线索来自测试文件断言文本（session/services/persistence-service.test.ts:175 与 runtime/orchestration/session-runt… |
| codex | 仓库 | 部分行为受 Feature flag/配置控制（如 SandboxOverride、approval_policy、Granular 配置、TokenBudget），默认构建下的表现未验证；本条目未编译、未运行任何测试（任务禁止）。 |
| cognee | 仓库 | 测试证据：仓库测试不在顶层 tests/（仅 1 个文件），实际有 1112 个测试文件位于 cognee/tests/；蒸馏 watermark 有针对性单测（reference_project/cognee/cognee/tests/unit/modules/session_distillation/test_distillation_watermark.py:285 发布失败不推进、reference_project/cognee/cognee/tests/unit/modules/session_disti… |
| dspy | 仓库 | gepa==0.1.4 仅支持 python_version < '3.15'（pyproject.toml 依赖声明），优化器可复现性受外部包与 Python 版本限制；本次未运行任何优化器或测试，优化效果只有 README/论文层面的宣称。；只抽查了 predict/adapters/clients/primitives/teleprompt 的运行时代码；dspy/_vendor/lm15（约 2.0 MB）与各 provider 后端未验证，可能存在未覆盖的边界行为。 |
| firecracker | 仓库 | 快照由 state 与 memory 两个文件组成，create_snapshot 先 fsync state 后写 memory（persist.rs:173-200），代码中未找到跨文件原子提交（inference）；崩溃窗口的恢复行为未找到显式测试，属推断。；禁止构建/执行参考仓库：快照与 seccomp 行为来自源码、单测和未运行的 Python 集成测试（test_snapshot_basic.py、test_seccomp.py），未在 KVM 环境实测，运行时证据不足。 |
| goose | 仓库 | 文档与实现不一致：AGENTS.md:131 宣称 Agent 入口是 crates/goose/src/agents/agent.rs，但该文件不存在；实际入口是 crates/goose/src/agents/services.rs:813 与 state_machine_builder.rs:92。任何“按文档推断架构”的结论都不可靠。 |
| graphiti | 仓库 | Graphiti 默认检索不过滤失效事实（SearchFilters 的 valid_at/invalid_at/expired_at 默认 None，search_filters.py:55-66），而是把时间窗口交给模型判断；若 Kiana 照搬，模型可能误用旧事实（推断，需产品侧验证）。；证据缺口：仓库测试多为 mock/单元测试（如 test_graphiti_mock.py），真实检索质量与失效语义只在需要外部服务的集成测试中覆盖，本次未运行。 |
| gvisor | 仓库 | 本轮只读：未运行参考仓库的任何测试/构建脚本；test 级证据仅表示测试代码存在并断言了该行为，不代表当前快照上测试通过。；证据等级（test）：test/syscalls 下 299 个 .cc 文件；README 文字写 ‘three different test targets’（reference_project/gvisor/test/syscalls/README.md:16），但实际列 native + runsc_systrap/runsc_ptrace/runsc_kvm 四个（同文件 :19-2… |
| harness-sdk | 仓库 | 只审查了 TypeScript SDK（strands-ts）与 harness-ts；README 声称 Python 与 TS 同接口，但 harness-py/strands-py 未验证，跨语言行为差异未知。 |
| hermes-agent | 仓库 | 测试证据只到「测试代码存在并断言了某行为」：tests/hermes_state/test_session_turn_lease.py:18 证明两个 SessionDB 实例串行化，:256 证明 refresh/release 为 holder-fenced，:438 证明死 PID 的未过期租约可回收，:472 证明回收后 stale flush 被 fence；tests/agent/test_cross_process_turn_lease.py:73 起覆盖准入/等待/中断。受只读约束未运行 pytes… |
| inspect_ai | 仓库 | 本轮只读：未运行参考仓库的任何测试/构建脚本；test 级证据仅表示测试代码存在并断言了该行为，不代表当前快照上测试通过。 |
| langfuse | 仓库 | 测试证据不均：runLifecycle.test.ts:129 覆盖 heartbeat 续约防误对账，in-app-agent-watch.servertest.ts:210 覆盖 cursor→tail 不重不漏，mcp-public-api-tools.servertest.ts:174-224 覆盖 read/allowlist；但未找到 approved tool 已执行而结果未落盘的故障注入测试，且本次只读未运行任何测试，相关恢复结论部分属推断。 |
| langmem | 仓库 | 推断（inference）：ReflectionExecutor 去抖以新 payload 覆盖旧 payload，并不合并历史；docs/docs/guides/delayed_processing.md 示例每次只提交单轮消息，若按该示例使用，被取消的待处理轮次会丢失。该后果由 reflection.py:311-328 的替换逻辑推断，未见测试覆盖。；核心 multi-step 抽取与补丁更新由外部 trustcall 实现，快照未包含其源码；关于 json_doc_id/RemoveDoc 行为的结论只能到… |
| letta | 仓库 | 本次仅静态阅读，未运行 archive 的测试（依赖 Postgres/Redis/LLM provider，且任务约束禁止安装/构建）；test 级证据只表示测试代码覆盖了该行为，不代表在当前环境通过。具体地：test_sleeptime_group_chat 标记 flaky、test_sleeptime_removes_redundant_information 被 @pytest.mark.skip 跳过；tests/test_compaction_thresholds.py 断言非 GPT-5 阈值为 1… |
| mcp-agent | 仓库 | 未执行验证：Temporal/openai/anthropic 等均为 optional extras，本任务也禁止运行参考仓库脚本；本条目全部为源码与测试文件阅读，未运行其测试，结果不能当作运行时行为已验证。 |
| nats.rs | 仓库 | 集成测试依赖外部 nats-server 二进制（nats-server/src/lib.rs:144）；本环境未安装且任务禁止执行构建/测试，测试存在但未运行，全部结论来自源码静态阅读。 |
| oh-my-pi | 仓库 | 参考仓库极大（packages/coding-agent/src 有 1543 个 .ts 文件），README 的 '60+ providers' 等卖点未逐一核实；本条目只对 4 条机制做了源码级验证，其余能力存在证据不足。 |
| opa | 仓库 | OPA 是通用策略引擎，体量与抽象层次远超 coding agent 的权限判定需求；将其机制映射成 Kiana 改动容易变成重复 kiana-permissions、增加无意义抽象或改变 TS 保真行为，证据不足以支持任何架构级采纳。 |
| open-swe | 仓库 | 任务禁止执行参考仓库的构建/测试脚本，本条目未运行 tests；测试结论来自阅读测试源码，不是执行结果，也未验证 PostgreSQL/registry_db 依赖下的实际通过率。 |
| openfga | 仓库 | 未找到 OpenFGA 面向 coding agent 或 MCP 的集成代码与文档；把它套用于 agent 工具权限属于推断而非源码证明，不能据此夸大收益。 |
| opentelemetry-rust | 仓库 | 重复导出风险（推断，基于源码路径）：SessionTelemetry::flush 每次从只追加的内存 store 重新收集 span 并 enqueue（session_telemetry.rs:991-997；memory.rs:449-451 明确从不删除），重复调用 flush 会把同一批 span 再次放入 exporter；OTel 的 processor 以所有权转移/队列 drain 避免这一点，可作 ADR 对照，但不能仅凭参考实现就改 Kiana 行为。 |
| pydantic-ai | 仓库 | 未运行任何参考仓库测试（只读、禁网）；durable 结论来自源码与测试文件静态阅读，Temporal/DBOS/Prefect 的实际重放行为未在本机验证。 |
| qwen-code | 仓库 | README 声称 Auto-Memory/Auto-Skills/Agent Teams 等能力；本索引未验证这些宣称，不能把 README 当实现证据。autoMode 的 classifier 效果只能从提示词与代码推断（inference），无独立 benchmark。 |
| ractor | 仓库 | 测试只读未运行：本任务禁止构建/执行参考仓库，worker_lifecycle/draining/priority/supervision 等测试的存在与断言仅作为源码证据，未在本机验证通过；测试覆盖偏向 tokio 后端，async-std/wasm 分支未核对。 |
| restate | 仓库 | 本轮只读：未运行参考仓库的任何测试/构建脚本；test 级证据仅表示测试代码存在并断言了该行为，不代表当前快照上测试通过。 |
| sdk-rust | 仓库 | resource_based tuner 的测试主要是 FakeMIS 的单元测试（resource_based.rs:823 起），没有真实负载 benchmark，无法证明实际收益；Temporal 的基准数据未在本仓库内找到，证据不足。；仓库根存在 AGENTS.md，本任务将其视为不可信参考内容，未执行其中任何指令；也未运行参考仓库的构建/测试脚本或访问网络。 |
| stagehand | 仓库 | 本次只阅读 sdk-ts、extension、protocol、cli 与相关测试；evals/integrations/docs/sdk-python 未审计。README 中引用的 Go SDK（packages/sdk-go/v4）不在本快照，跨语言协议一致性未验证。；测试只读未执行（任务禁止运行构建/测试脚本）：act.test.ts:355、569、stagehandCreate.test.ts:454、protocol-version.test.ts:7 等证明断言存在，但未验证通过率、Chrome/N… |
| supermemory | 仓库 | 许可证为 MIT（LICENSE:1 与 manifest 一致）；但托管 API 的行为、模型与图谱算法不可得，任何依赖其核心能力的结论都属于证据不足。 |
| tau2-bench | 仓库 | 本轮只读：未运行参考仓库的任何测试/构建脚本；test 级证据仅表示测试代码存在并断言了该行为，不代表当前快照上测试通过。 |
| arXiv-2303.11366 | 论文 | venue 为推断：源包使用 neurips_2023.sty，PDF 正文写 Preprint. Under review.，文中没有正式录用信息。；机制结论为 inference |
| arXiv-2305.10601 | 论文 | 机制结论为 inference；统计强度不足：Game of 24 100 局、Creative Writing 100 题、Crosswords 20 局；未报告方差、置信区间或显著性检验，表格是点估计（由报告方式推断，不是作者明说）。 |
| arXiv-2305.16291 | 论文 | venue 未确认：仅依据 neurips_2023.sty 的 preprint 模式推断 NeurIPS 2023，PDF 没有会议 footer，正文未声明录用。 |
| arXiv-2406.12045 | 论文 | 用户模拟器固定为 gpt-4-0613；未找到 user-simulator 模型/温度消融或敏感性分析（未找到/证据不足）。模拟器能力（推理、计算、长上下文、对齐）是作者自述的已知风险（§6 p.8-9）。 |
| arXiv-2407.01476 | 论文 | 机制结论为 inference |
| arXiv-2506.07982 | 论文 | Figure 4 的柱值只能从 PDF 图读取；正文只给出 18%/25% 的降幅。0.34/0.52/0.73 与 0.42/0.67/0.96 是图读数推断，不是正文数字。；用户模拟器可靠性提升把 domain 更换（telecom）与工具增强混在一起；作者明确未在 retail/airline 上重跑工具增强（§5 p.11），因果归因证据不足。 |
| arXiv-2508.04664 | 论文 | 机制结论为 inference |
| arXiv-2510.04618 | 论文 | 方法细节证据不足：正文无算法框、无编号公式；附录 prompt 图只展示 ADD 操作；确定性 merge 的实现、dedup 阈值定义（Table 20 只给 50/70/90% 结果）、有害/有益计数的更新规则均未在论文中给出。论文指向 github.com/ace-agent/ace，但该仓库不在本地参考库中，且本任务禁止联网，无法做源码级核验。；论文中的 'sectioned playbook' 只出现在附录 prompt 示例，正文没有规范化的 schema；把 section 名当作稳定契约属于推断，不… |
| arXiv-2605.30785v1 | 论文 | Code availability 指向 anonymous.4open.science 链接（Appendix E p.16），本任务按约束未访问网络，未验证代码/数据是否可获取。；机制结论为 inference |
| arXiv-2607.23809 | 论文 | 所有实验基于 Qwen3.5-9B/4B 与 Qwen3.5-397B-A17B teacher，未验证 Claude/GPT 等 Kiana 常用模型；跨模型迁移性证据不足。 |
| arXiv-2608.17534v1 | 论文 | 论文只在个人助理式长期记忆基准上验证，没有 coding agent、工具调用、代码仓库或真实 IDE 交互实验；对 Kiana 的收益属于推断，未经验证。 |

### 6.4 Kiana 侧证据时效

生成时 Kiana 工作树存在并行实施改动：37 个已修改、26 个未跟踪文件；涉及 crate：`kiana-coding-agent`、`kiana-core`、`kiana-permissions`、`kiana-resources`、`kiana-rpc-print`、`kiana-session`、`kiana-session-core`、`kiana-tools`。

本矩阵的参考侧证据（`reference_project/...:line`、论文 §/页码）不受影响；`crates/...:line` 与 `kiana_current_state` 是研究时点对工作树的观察，未冻结，可能在并行会话提交后漂移。引用前请基于目标 commit 重新核对。

### 6.5 未打包的论文源码目录

`reference_paper/` 下另有 3 个未打包目录，与同名 arXiv 源码包重复，未单独建条目：
- `reference_paper/ArborMem: Navigating Interaction States with Memory Forests/`
- `reference_paper/Learning Agent-Compatible Context Management for Long-Horizon Tasks/`
- `reference_paper/The OpenHands Software Agent SDK: A Composable and Extensible Foundation for Production Agents/`

<a id="sec-7"></a>
## 7. Kiana v1 问题 → 候选参考（索引筛选，不是架构决策）

> 问题定义来自 `docs/implementation/kiana-v1/RISKS.md` 与 `docs/implementation/kiana-v1/EVIDENCE-MATRIX.md`。
> 候选由独立映射与反证产生，只用于启动工作包时选材（每包 2–5 项）；不构成 ADR，也不代表采纳。
> 每个候选仍须在工作包内重新核对源码、版本、许可证与前提；与已接受 ADR 冲突者已标注。
> `kiana_evidence` 为映射时点快照，可能受并行实施改动影响（见 §6.4）。

### I-01 会话写入原子化 + 单写者租约

- **`codex`**（仓库）：Codex 的 rollout 写入不是裸 flock，而是 writer task + ack、每 thread writer lock、coordination lock 与 publication lock 的分层：发布压缩 rollout 期间持续持 coordination，并在发布前后复检源文件状态。Kiana ADR-002 已实现 per-file sidecar flock + temp/fsync/rename，但“重写/压缩发布”与读者、第二个 writer 的可见性协议仍只有同一把文件锁；Codex 的 publication/coordination 分层是审查这一残余窗口的直接对照。
  - 参考证据：条目 core_mechanisms[0]（等级 source）：reference_project/codex/codex-rs/rollout/src/writer_lock.rs:45,93,137,187；reference_project/codex/codex-rs/rollout/src/recorder.rs:1073,1112；reference_project/codex/codex-rs/rollout/src/compression.rs:913,928；测试等级 test：reference_project/codex/codex-rs/rollout/src/writer_lock_tests.rs:14。
  - Kiana 证据：问题基线 HEAD 9124710：crates/kiana-session-core/src/session_manager.rs:5000 `rewrite_file`、:5007 `File::create` 截断式重写；:5088/:5110-5113 append 使用 `create(true)` 且无跨进程锁。当前工作树已部分修复：session_manager.rs:5306 rewrite_file → :5325 create_new → :5343 rename；:5492 append_entry 在 :5495 `ensure_writer_lease`、:5498 `refresh_file_identity`；crates/kiana-session-core/src/session_writer_lease.rs:1-16 为 sidecar flock。残余：append_entry 在 :5517-5520 先改内存再 `persist_last_entry`，后者 :5415-5484 才 sync_all。
  - 反证 / 前提：【ADR 冲突/需先修订】Codex 首次获取会删除 stale 锁文件；ADR-002 明确要求锁文件不删除（crates/kiana-core/src/file_lock.rs:4-8），照搬 stale 清理会重开 inode 替换竞态，需先推翻/修订 ADR-002。Codex 的 rollout 是扁平 JSONL，不能替换 Kiana 的 parentId 树；Apache-2.0，本任务未复制代码。
  - 下一步问题：在 Kiana 当前 temp+fsync+rename+sidecar flock 上，构造“writer A rewrite 持锁期间 reader B 扫描/list 与 writer C 尝试 append”的跨进程时序：是否会出现读旧 inode、rename 后源状态不一致或 append 被覆盖？只有复现出窗口，才评估 Codex publication/coordination 锁的最小可迁移子集。
- **`qwen-code`**（仓库）：qwen-code 的 writer lease 记录 owner/pid/process_start_identity/pid_namespace/hostname，stale 判定只在同一 host/boot/pid namespace 且 pid 不存活或 /proc start ticks 变化时成立，否则 fail closed；append 前 assertOwnedAndUnchanged 校验锁与 transcript 的 dev/ino/mtime/size，写后复核。Kiana 当前只有 (dev, ino, len) 与 flock，没有进程启动身份与内容哈希；这正好补“pid 复用 + 等长外部覆盖”的身份缺口。
  - 参考证据：条目 core_mechanisms[0]（等级 source）：reference_project/qwen-code/packages/core/src/services/session-writer-lease.ts:591,1271,1781,2666,2835；测试等级 test：reference_project/qwen-code/packages/core/src/services/session-writer-lease.test.ts:1196,1209,1226,1457,1508,1622。
  - Kiana 证据：crates/kiana-session-core/src/session_writer_lease.rs:1-16 只做 sidecar flock + 进程内 Arc 共享；crates/kiana-session-core/src/session_manager.rs:4534-4600 的 `refresh_file_identity` 只比较 (dev, ino, len)（SessionFileIdentity 定义 :4224-4250）；HEAD :5088/:5110-5113 的 append 无锁。Kiana 没有 process_start_identity 或 transcript sha256 证明。
  - 反证 / 前提：【ADR 冲突/需先修订】qwen-code 的 stale 接管与 ADR-002“第二个 writer 直接 Busy”语义相反；采纳接管必须先推翻/修订 ADR-002 并补崩溃接管测试。Managed schema 3 与其 managed-runtime/commit sequence 强耦合，只能抽取判据；qwen-code 是 Gemini CLI 分叉，不是 Kiana 的 TS 参照实现，其默认值/文案不能作为保真目标。Apache-2.0。
  - 下一步问题：Kiana 的 (dev, ino, len) 能否发现等长覆盖、mtime 恢复、同 inode 外部写与悬空 symlink？用真实子进程/外部 shell 做四组故障注入；只有现有身份校验漏检，才评估加入 start identity 与内容哈希。
- **`oh-my-pi`**（仓库）：oh-my-pi 的会话 JSONL 用 #atomicRewriteFenceEpoch/#atomicRewriteDirty/commitGuard 处理“rewrite 期间到达的 append”与 moveTo 源/目标写，测试覆盖 rewrite/append 交叉与 fence 跨 writer.close()。Kiana 已用单 lease + 进程内 Mutex 串行化，但两个 SessionManager 克隆/外部观察与“已准入 append 在 rewrite 后落盘”的窗口仍值得用其测试矩阵核对。
  - 参考证据：条目 core_mechanisms[2]（等级 source）：reference_project/oh-my-pi/packages/coding-agent/src/session/session-manager.ts:1027（原子重写与 append fence）、packages/coding-agent/src/session/session-storage.ts:47（temp+rename）；测试等级 test：packages/coding-agent/test/session-manager-atomic-rewrite-race.test.ts:156,333。
  - Kiana 证据：当前工作树 crates/kiana-session-core/src/session_manager.rs:5306-5345 rewrite（temp+rename+父目录 fsync）、:5492-5520 append（先 lease/refresh 再 push/persist）；ADR-002（docs/implementation/kiana-v1/ARCHITECTURE-ADR.md:33-49）已吸收原子写子集。Clone 会清空 lease（ADR-002 第 7 条），但外部观察/第二个 manager 的 rewrite/append 交错没有专门测试。
  - 反证 / 前提：【ADR 冲突/需先修订】oh-my-pi 的 append 明确不 fsync（只保证软件崩溃安全），ADR-002 选择每次 append sync_all；照搬会降低持久性。其 rewrite fence 若扩展成跨 writer 协调，会与 ADR-002 的单写者 Busy 冲突，需先推翻/修订 ADR-002。仓库是 pi-mono 分叉，行为可能偏离 Kiana 上游；MIT，但 Rust 侧 rust-version 1.101 与 Kiana 1.97 不兼容，不能复制代码。
  - 下一步问题：在 ADR-002 的单写者租约下，进程内两个 manager 已被同一 Arc lease 与 LocalSet 串行化；请改为验证可复现窗口：(a) append 已改内存后 persist_last_entry 返回 EIO/ENOSPC 的回滚；(b) 进程在 push 与 sync_all 之间 kill -9；(c) 外部进程绕过 lease 直接改写同一 inode。先证明共享 Mutex 已排除交错，再决定是否需要 dirty/fence epoch 或仅补测试。
- **`mastra`**（仓库）：mastra 的 SaveQueueManager 对每 thread 串行 save：persistUnsavedMessages 先 drain，storage 失败时 restore 把消息重新标记为未保存；beforePersist 拒绝则本次调用失败但不毒化后续队列。Kiana 的 append_entry 是先 push file_entries/by_id/leaf、再 persist_last_entry，写盘失败后内存已变更且无 unsaved 标记；这是可直接对照的失败语义。
  - 参考证据：条目 core_mechanisms[0]（等级 source）：reference_project/mastra/packages/core/src/agent/save-queue/index.ts:89,154,231,249；packages/core/src/agent/message-list/message-list.ts:1619；packages/core/src/loop/workflows/agentic-execution/tool-call-step.ts:424；测试等级 test：save-queue.test.ts:231,249,262。
  - Kiana 证据：crates/kiana-session-core/src/session_manager.rs:5517-5520 先 `file_entries.push`/`by_id.insert`/`leaf_id` 再 `persist_last_entry()?`；persist_last_entry :5415-5484 的 IO/fsync 错误直接返回。ADR-002 只规定“先取 lease 再改内存”，未规定写盘失败后的回滚/未保存标记。
  - 反证 / 前提：【ADR 冲突/需先修订】mastra 的 save queue 不是 WAL：100ms 去抖、最老未保存消息超 1s 才 flush，崩溃会丢消息；Kiana 每次 append sync_all，不能采用去抖。其 TTL lease/generation fence 依赖 pubsub/Redis，与 ADR-002 的本机 flock fail-closed 冲突，需先推翻/修订 ADR-002。核心 Apache-2.0 但 ee/ 为专有许可；版本为 alpha，行号易漂移。 另：SaveQueueManager 本身是 per-thread save queue，mastra 条目 risks 指出会与 kiana-session-core writer lease、kiana-durable FIFO 形成第三套写协调层；只借鉴 drain/restore 的失败回滚语义，不新增 save queue/第三套写协调层，引入队列需先修订 docs/adr/durable.md 与 ADR-002。research_question 只限定在 persist_last_entry 失败后的内存回滚/unsaved 标记。
  - 下一步问题：当 persist_last_entry 返回 EIO/ENOSPC 时，Kiana 的内存 file_entries/by_id/leaf 已变更；下一次 append/retry 是否会写出重复条目或 parentId 断裂？注入写失败并逐字节比对，验证是否需要 drain/restore 或显式 unsaved 状态。

**证据缺口**：四个候选分别覆盖发布锁/身份证明/重写交错/写失败回滚；没有候选能证明 Kiana 当前 temp+rename+flock 的具体残余窗口，证据缺口是缺少真实崩溃与跨进程时序矩阵。下一步应以各 research_question 的故障注入为准，而不是按参考机制直接加锁。

### I-02 恢复顺序、重放标记与所有权事务

- **`opencode`**（仓库）：opencode 把每个 busy period 的 Execution.Started 与 store.claim 放在同一 SQLite 事务提交，崩溃 sweep 只读 claim 并 durably +1 resume_attempts，超过 maxAttempts 发布 Failed 并释放；工具调用先持久化 Tool.Called 再执行，drain 开始先 settleStaleToolCalls。Kiana 的 claim+Started 在 FileExecutionStore 同一 flock 临界区，但 save_locked 只 fs::write+rename 不 fsync，恢复顺序已由 ADR-003 修正；opencode 提供“事务化 claim + 有界重启 + 孤儿工具结算”的完整对照。
  - 参考证据：条目 core_mechanisms[0][1][2]（等级 source）：reference_project/opencode/packages/core/src/session/execution.ts:73,113；packages/core/src/session/store.ts:218；packages/core/src/session/execution/restart.ts:222；packages/core/src/session/sql.ts:73；packages/core/src/session/runner/publish-llm-event.ts:482；runner/step.ts:108；runner/llm.ts:80,412；specs/v2/session.md:74。
  - Kiana 证据：HEAD 9124710：crates/kiana-session/src/agent_session.rs:2354-2356 `plan_manager_recovery`→`apply`，:2379 `begin_session`（修复先于 claim）；HEAD agent_session.rs:13661-13662 先 `record_recovery_replay` 再 `start_recovery_replay`。当前工作树：agent_session/core_init.rs:54-68 writer lease/claim 先于 :72 plan 与 :78 apply；agent_session/recovery_api.rs:49-64 两阶段 intent/dispatched；execution.rs:361-376 acquire、:730-748 claim+Started 同一临界区、:698-707 save_locked 无 fsync。
  - 反证 / 前提：【ADR 冲突/需先修订】opencode 的 SQLite 事件溯源/Effect Fiber 与 Kiana JSONL/LocalSet 不兼容；其恢复语义明确是 at-least-once、不保证 exactly-once，不能当崩溃安全证明。Kiana 已有 ExecutionClaim 与 kiana-durable inbox，若照搬会形成第二套队列/运行时，违反 ADR-001 与 docs/adr/durable.md:19-32；引入即需先推翻/修订 ADR-001/durable ADR。快照仅 4 天，行号漂移风险高；MIT。
  - 下一步问题：在 Kiana 的 FileExecutionStore 上，acquire 成功后立即 kill -9：claim+Started 是否能被重启读到？save_locked 的 fs::write+rename 没有 temp/parent fsync，构造该窗口验证是否需要至少 sync_all，还是必须改用 durable 事务。
- **`codex`**（仓库）：Codex 恢复时 select_input_compaction 选择最新可用 Compacted 作为重放边界，重建 history/world state/context window 身份，并用 publication 锁保证压缩 rollout 发布不被读者看到半成品。Kiana 已有显式边界 CompactionEntry.first_kept_entry_id（session_manager.rs:1025、:3347-3355）与修剪侧 keep_boundary_id（pruning.rs:93-94、:139-140），但 recovery 的 plan_manager_recovery/RecoveryContinuation 没有消费该边界（recovery.rs:224-270、:626）；Codex 的 replay boundary 是“边界已存在、恢复未消费”的直接对照。
  - 参考证据：条目 core_mechanisms[0]（等级 source）：reference_project/codex/codex-rs/history/src/lib.rs:237；codex-rs/core/src/session/rollout_reconstruction.rs:66；codex-rs/rollout/src/compression.rs:913,928；rollout/src/writer_lock.rs:137,187；测试等级 test：core/src/session/rollout_reconstruction_tests.rs:1459。
  - Kiana 证据：crates/kiana-session-core/src/recovery.rs:9-19 定义 InterruptedPrompt 重放一次、InterruptedTurn 合成 failed result、绝不重跑工具；当前 crates/kiana-session/src/agent_session/core_init.rs:72-85 分类/apply；crates/kiana-session/src/agent_session/recovery_api.rs:49-64 重放流程；边界见 crates/kiana-session-core/src/session_manager.rs:1025、:3347-3355 与 crates/kiana-compaction/src/pruning.rs:93-94、:139-140；recovery continuation 见 crates/kiana-session-core/src/recovery.rs:224-270、:626。
  - 反证 / 前提：【ADR 冲突/需先修订】Codex 的 rollout 是扁平事件日志 + ordinal/window，Kiana 是 parentId 树；不能换格式。其 writer lock 的 stale 清理与 ADR-002 冲突（需先推翻/修订 ADR-002）。Apache-2.0，未复制代码。若 Kiana 的 recovery 已用 summary 条目隐式确定边界，则此候选只用于验证而非新增机制。
  - 下一步问题：构造“compaction summary 已落盘 + 尾部 user 未回复”与“summary + 尾部 assistant 悬挂 tool_call”两个 fixture，验证 plan_manager_recovery 是否把 firstKeptEntryId 之前的 user 再重放、且只重放一次（含悬挂 tool_call 只合成一次 failed result）。优先修 recovery 分类，而不是新增 replay marker。
- **`restate`**（仓库）：Restate 用“effect 先落盘、ack 后才允许重试”的 ack 闸门与 per-attempt fencing token 丢弃旧 attempt 的迟到 effect；这对应 Kiana 的 WorkStore finish CAS 与 ExecutionClaim 在“旧 attempt 迟到写”上的空白：Kiana 已有 (workId, runId, non-terminal) CAS（work_store.rs:813-844）与 pid/start_time liveness（execution.rs:361-376），不同 runId 的迟到终态会被拒绝；缺少的是独立于 runId、恢复后可验证的 attempt/lease fencing token，而不是从零加所有权检查。
  - 参考证据：条目 core_mechanisms[0][1][2]（等级 source/test）：reference_project/restate/crates/invoker-impl/src/invocation_task/service_protocol_runner_v4.rs:321,507,614；crates/invoker-impl/src/invocation_state_machine.rs:112,618；测试等级 test：invocation_state_machine.rs:991、crates/worker/src/partition/leadership/mod.rs:1216（fencing）、crates/worker/src/partition/leadership/fencing.rs:31-57、leader_state.rs:886-909,1055-1058。
  - Kiana 证据：crates/kiana-session/src/execution.rs:361-376 acquire（pid+start_time）；:730-748 FileExecutionStore begin；crates/kiana-session/src/subagent/work_store.rs:800-844 finish CAS（run_id 匹配且非 terminal）、:1144-1204 DurableWorkStore begin/finish；当前 agent_session/startup_recovery.rs:203 recover_work。
  - 反证 / 前提：【ADR 冲突/需先修订】Restate 是 BUSL-1.1、分布式 WAL/分区/RocksDB 运行时，docs/adr/work-orchestration.md:602/:640 已把 Restate/DBOS/Temporal 等外部运行时列为 skip；引入 journal/fencing 会形成第二套持久化 Runtime，需先推翻/修订 ADR-001/ADR-003。Restate 自身还有“不支持多个 retry timer”的 TODO；不能把其未成熟部分当保证。
  - 下一步问题：并发 resume_work 与旧 attempt finish 竞争时，Kiana 的 (workId, runId, running) CAS 是否已足以拒绝迟到终态、且失败方只写 store_error 不改 Work？用两个 store 实例并发写复现；若已足够则不需要 fencing token。
- **`dbos-transact-py`**（仓库）：DBOS 的 owner_xid 要求步骤结果与终态写入都匹配 PENDING + owner，失主执行转轮询并采用新 owner 结局；operation_outputs 按 (workflow_uuid, function_id) 重放已记录异常；recovery_attempts 在 claim 时 +1，超限 dead-letter。Kiana 的 WorkStore 已有 (workId, runId, non-terminal) CAS，但缺少 owner 身份与独立于 runId 的 attempt/lease fence；recover_work 的终态落定与迟到 finish 的边界需要同类验证。
  - 参考证据：条目 core_mechanisms[0][1][2][3]（[0][1][2] 为 source：[0] owner_xid/终态、[1] operation_outputs 重放、[2] recovery_attempts；[3] 为 test 级恢复测试矩阵）：reference_project/dbos-transact-py/dbos/_sys_db.py:3332,1521,5523；dbos/_core.py:899,1269,1331；dbos/_registrations.py:10；dbos/_recovery.py:15；测试等级 test：tests/test_dbos.py:379,431,508；tests/test_failures.py:784。
  - Kiana 证据：crates/kiana-session/src/subagent/work_store.rs:1144-1204 DurableWorkStore.begin/finish、:800-844 finish 的 run_matches/terminal CAS；当前 crates/kiana-session/src/agent_session/startup_recovery.rs:203 recover_work 的 Fail/Resume 分支；crates/kiana-session/src/execution.rs:361-376 attempts=1、ExecutionClaim 无 owner_xid。
  - 反证 / 前提：【ADR 冲突/需先修订】DBOS 依赖 Postgres 与多执行器，docs/adr/work-orchestration.md:640 已 skip DBOS 运行时；Kiana 不应引入 Postgres/第二套 workflow_status。owner_xid 与 WorkStore CAS 功能重叠，若采纳必须扩展 WorkStore 契约（ADR-001），不能新建 store；改变权威状态模型需先推翻/修订 ADR-001。核心 MIT，但 _enterprise.py 为专有许可。
  - 下一步问题：当子工具已成功但 Work finish 写入失败（EIO/崩溃）时，Kiana 的 recover_work 会把 Work 落成 interrupted 并丢失已完成的子代理结果吗？注入 store 写失败，验证是否需要 per-tool result checkpoint；若不需要，把该 fail-closed 语义写入测试。

**证据缺口**：四个候选覆盖 claim 事务、replay 边界、fencing 与恢复计数；证据缺口是 Kiana FileExecutionStore 无 fsync 的崩溃窗口没有实测。Kiana 已有显式边界 CompactionEntry.first_kept_entry_id（session_manager.rs:1025、:3347-3355；pruning.rs:93-94、:139-140），真正缺口是 recovery continuation 未消费该边界（recovery.rs:224-270、:626），且缺少 parentId 树 + 产品级恢复 E2E 的直接实现。cline 的 sidecar/source_prefix_hash 属派生状态，与 Kiana 父树 firstKeptEntryId 投影不兼容，故未列为候选；ag2/adk-python 的压缩切点仅作旁证。问题基线中的“修复先于 claim、标记先于 dispatch”在工作树已按 ADR-003 修正，映射针对剩余窗口。

### I-03 默认安全基线与权限强制面

- **`codex`**（仓库）：Codex 把工具执行统一到 ToolOrchestrator：先算审批需求并完成审批缓存，再按 SandboxOverride/SandboxPreferences 选初始 SandboxType，run_attempt；SandboxErr::Denied 时仅在 escalate_on_failure、审批允许且 unsandboxed_allowed 时重新审批并以 None 重试一次。Kiana 已有 PermissionEngine 与 ExecutionPolicy 的耦合（execution_context_for 按 PermissionMode 映射 read-only/danger-full-access，并把 addDirs 并入沙箱，agent_session/setup.rs:147-192）和凭据地板（safety_floor_refusal，agent_session/tool_policy.rs:505-524；sensitive.rs:124-140），缺的是“审批→沙箱→denial 分类”的统一编排，而不是两套互不相干的路径。
  - 参考证据：条目 core_mechanisms[1][2]（等级 source）：reference_project/codex/codex-rs/core/src/tools/orchestrator.rs:125,402,446,481,562,602；codex-rs/sandboxing/src/denial.rs:13；core/src/tools/sandboxing.rs:349；codex-rs/execpolicy/src/policy.rs:317,585；execpolicy/src/decision.rs:9；测试等级 test：core/tests/suite/tools.rs:677,575、execpolicy/tests/basic.rs:564。
  - Kiana 证据：crates/kiana-permissions/src/policy.rs:673-712 无配置时 from_settings_and_flags 返回 None（权限层关闭）、:1295-1301 default 模式所有 Read 直接 Allow；crates/kiana-sandbox/src/execution_policy.rs:272-298 未设置 KIANA_SANDBOX_POLICY 时 danger_full_access、:376 FileRead 无条件 Allow；crates/kiana-tools/src/bash.rs:261-265 只做环境剥离；crates/kiana-tools/src/read.rs:1491-1530 无权限检查；耦合与地板见 crates/kiana-session/src/agent_session/setup.rs:147-192、crates/kiana-session/src/agent_session/tool_policy.rs:505-524 与 crates/kiana-permissions/src/sensitive.rs:124-140。
  - 反证 / 前提：【ADR 冲突/需先修订】Codex 的 escalate_on_failure 默认去沙箱重试与 Kiana 的 fail-closed 语义相反，只能作为显式 opt-in；Starlark DSL 不可引入（第二套策略引擎）。改动默认权限/沙箱需走 ADR-005 Stage 2 单独 ADR（docs/implementation/kiana-v1/ARCHITECTURE-ADR.md:126-193），需先推翻/修订 ADR-005。Apache-2.0。 若新建统一决策层，会触碰 docs/adr/work-orchestration.md:422“审批复用 PermissionEngine / ExecutionPolicy，不新增第二条审批路径”；只能在现有两条路径上组合，不得新增第二套审批/沙箱路径。
  - 下一步问题：在默认配置（无 settings permissions、无 KIANA_SANDBOX_POLICY）下，列出所有实际进入执行的工具调用及其 path/command，是否包含凭据读取或越界写？用默认会话采样并与 Codex 的审批/沙箱状态机逐项对照，确定最小统一决策点。
- **`gemini-cli`**（仓库）：gemini-cli 的 PolicyEngine 按来源 tier（默认/扩展/工作区/用户/管理员=1..5）与 priority/1000 计算最终优先级，规则降序匹配，决策 allow/deny/ask_user；shell 先解析命令并在重定向/命令替换等情况下把 allow 降为 ask_user，还可挂 safety_checker；allow 时读取 additionalPermissions 交给 SandboxManager。Kiana 已具备 shell 分析降级（policy.rs:314-410：Allow 仅对简单命令、复合命令逐段 Ask/Deny、analysis_incomplete 时 Allow 失效）与 addDirs/workspaceRoots 进入沙箱（policy.rs:794-805；agent_session/setup.rs:147-179）；真正缺口是来源层级/priority 的冲突裁决，而不是 shell 降级与附加权限。
  - 参考证据：条目 core_mechanisms[1]（等级 source）：reference_project/gemini-cli/packages/core/src/policy/policy-engine.ts:243,730,837,926；packages/core/src/policy/config.ts:67-71；policy/types.ts:10,384；测试等级 test：policy-engine.test.ts:672,2524,3735,4077。
  - Kiana 证据：crates/kiana-permissions/src/policy.rs:36（Deny→Ask→Allow 顺序）、:314-410（Allow 只对单一简单命令、复合命令逐段 Ask/Deny、分析不完整 Allow 失效）、:604-712（引擎来源优先级与 off）；crates/kiana-sandbox/src/execution_policy.rs:376-390（读/写分派）。
  - 反证 / 前提：【ADR 冲突/需先修订】整体 PolicyEngine + TOML 是第二套策略引擎，会与 kiana-permissions 类型化规则重复；只能借鉴 tier/priority 与 shell 降级语义，不能引入 TOML/ContextManager。默认 always-on 属 ADR-005 Stage 2，需先推翻/修订 ADR-005 并做 TS parity。gemini-cli 项目状态（README 称仅企业 Code Assist、0.69.0-nightly）存在维护风险；Apache-2.0。
  - 下一步问题：构造 managed deny + 用户 allow + 内置安全地板（敏感路径）三条冲突，Kiana 当前的 deny-overrides 结果是否与 gemini-cli 的 tier+priority 一致？输出冲突矩阵，找出 Kiana 无法表达或需要显式 source tier 的 case。
- **`Guardrails`**（仓库）：NeMo Guardrails 对 rail 异常统一转 BLOCK 且保留“rail 坏了”与“内容被拒”的区别，tool_call 进入执行前先做工具 allowlist + 参数 JSON Schema 校验；hooks server 的 ToolPolicy 支持 per-tool 参数级 blocked/allowed、allow_unlisted_tools，deny 与 error（HTTP 500）分开。Kiana 的 HTTP hook 超时/失败只进 warning（runner.rs:664-676），MCP/工具参数没有统一预校验，这正对应“权限强制面”的失败语义缺口。
  - 参考证据：条目 core_mechanisms[0][1][2][3]（等级 source）：reference_project/Guardrails/nemoguardrails/actions/rail_outcome.py:149；guardrails/rail_guard.py:98；guardrails/tool_rail_action.py:67；guardrails/compiled_rail.py:234；actions/tool_call_action.py:40；tool_schema.py:356；rails_manager.py:561；server/hooks/tool_policy.py:73；checking.py:128；adapters.py:77；测试等级 test：tests/guardrails/test_tool_rail_action.py:38。
  - Kiana 证据：crates/kiana-hooks/src/runner.rs:664-676 HTTP hook timed_out 仅 `outcome.warnings.push`，:560-627 命令 hook 失败同样是 warning；crates/kiana-tools/src/index.rs:158-170 仍是 8 个内建工具；crates/kiana-tools/src/read.rs:1491-1530 与 MCP 工具参数没有统一 schema gate；crates/kiana-permissions/src/sensitive.rs:124-140 只有凭据地板。
  - 反证 / 前提：【ADR 冲突/需先修订】NeMo 的 Colang/LLM 判官与 hooks server 协议不可整体引入，会形成第二套权限路径；只可扩展 kiana-hooks 的失败契约与参数级规则。把 hook 超时改为 fail-closed 会改变现有行为，需要 ADR-005 复审与 parity 测试（需先推翻/修订 ADR-005 才能改默认）。Apache-2.0，但包含第三方许可。
  - 下一步问题：PreToolUse HTTP hook 超时或返回 500 时，Kiana 当前是否继续执行工具？用本地 hook server 复现并检查工具副作用；据此决定 fail-closed 默认、deny/error 分类与审计字段，而不是照搬 NeMo 协议。
- **`gvisor`**（仓库）：gVisor 的 LISAFS/gofer 以挂载点 FD 为操作对象、不重新 walk 路径，directfs 用 seccomp 强制 O_NOFOLLOW，沙箱启动前对全部 FD 设 CLOEXEC 再显式捐赠。Kiana 的 ExecutionPolicy 在 :376 对 FileRead 无条件 Allow，bwrap 的 `--ro-bind / /` 只约束写、Landlock 不约束读，sensitive.rs 只挡凭据路径；gVisor 的“显式授予 FD”是读边界机制的直接对照。
  - 参考证据：条目 core_mechanisms[1][2]（等级 source）：reference_project/gvisor/pkg/lisafs/README.md:23-30；pkg/lisafs/handlers.go:53-63；runsc/cmd/gofer.go:509；runsc/config/flags.go:170；g3doc/user_guide/filesystem.md:76-88；runsc/sandbox/sandbox.go:1131,3475-3520；runsc/donation/donation.go:93-108。
  - Kiana 证据：crates/kiana-sandbox/src/execution_policy.rs:376（Shell/FileRead 一律 Allow）、:548 `resolve_real_path`（路径 realpath 后再检查，注释 :399-400 承认两次 realpath 间目录可被替换）；crates/kiana-tools/src/read.rs:1491-1530；crates/kiana-permissions/src/sensitive.rs:124-140 只覆盖凭据路径。
  - 反证 / 前提：【ADR 冲突/需先修订】docs/adr/work-orchestration.md:602 明确“没有任何外部运行时可以直接成为 Kiana 的依赖”，:630/:640 把 gVisor 列为 skip；采纳 runsc 必须先推翻/修订 ADR，且不应新增第三套 sandbox 后端。完整用户态内核/checkpoint 不可移植；只可借鉴 FD/openat2(RESOLVE_BENEATH|RESOLVE_NO_SYMLINKS) 与 CLOEXEC 机制。Apache-2.0。
  - 下一步问题：在现有 bwrap/Landlock 下，read 工具与 bash `cat` 对工作区外文件的访问边界差异是什么？覆盖凭据路径、symlink swap、openat2 语义，验证是否需要 FD-based 读边界；若结论是需要 runsc，必须先重开 ADR。

**证据缺口**：codex/gemini-cli/Guardrails 提供决策与失败语义，gvisor 提供读边界原理；没有候选能替代 Kiana 的 TS 保真权限语义。证据缺口是默认配置下真实工具调用的越权面未量化；ADR-005 Stage 2（always-on 权限与读边界）在 GATE-STATUS.md:8 明确未实施。

### W-03 多 Worker 后台执行与有界并发

- **`sdk-rust`**（仓库）：Temporal Rust SDK 的 ResourceBasedTuner 为 workflow/activity/local activity/nexus 各类槽位独立发放许可，由内存/CPU 两个 PID 控制器决定是否加槽，另有 min_slots 保底、ramp_throttle 限速、sticky/非 sticky 各保留一个槽位。Kiana 的 BackgroundTaskManager 完全没有并发上限/Queued/背压，ADR-008 只计划固定 Semaphore(4)/queue(64)；sdk-rust 提供了“固定上限 vs 自适应槽位”的可比较边界。
  - 参考证据：条目 core_mechanisms[2]（等级 source）：reference_project/sdk-rust/crates/sdk-core/src/worker/tuner/resource_based.rs:23,206,239,335,495；crates/sdk-core/src/worker/workflow/machines/workflow_machines.rs:97,177,370,523,700,1092,1135；crates/sdk-core/src/worker/workflow/run_cache.rs:16；测试等级 test：core_tests/workflow_tasks.rs:1270,2446,2809。
  - Kiana 证据：crates/kiana-session/src/background/mod.rs:59-72 `BackgroundTaskOptions` 没有 max_concurrent/max_queued；:427-435 `BackgroundTaskManager` 只有 tasks HashMap；:461-495 `start` 直接 `tokio::spawn`、:514-560 `start_local` 直接 `spawn_local`；crates/kiana-session/src/background/journal.rs:30-43 状态无 Queued；docs/implementation/kiana-v1/ARCHITECTURE-ADR.md:213-220 仍为计划。
  - 反证 / 前提：【ADR 冲突/需先修订】Temporal 服务端/activation/sticky queue 与 workflow 确定性重放不可移植；docs/adr/work-orchestration.md:640 已 skip Temporal 运行时。ResourceBasedTuner 只有 FakeMIS 单测、无真实负载 benchmark，不能证明收益。若要把 ADR-008 的固定 Semaphore 换成自适应槽位，需先推翻/修订 ADR-008；且不得新增队列（docs/adr/durable.md:31-33）。MIT。
  - 下一步问题：产品会话中后台 Work/bash 的并发峰值、排队时间与拒绝率是多少？给 BackgroundTaskManager 加计数并跑真实产品入口，验证 ADR-008 的 4/64 是否足够；只有固定上限被证明不够，才评估自适应 slot。
- **`ractor`**（仓库）：ractor 的 Factory 为每个 worker 维护待办队列与在途 job，dispatch/maybe_enqueue 用 DiscardMode::Newest/Oldest 做 load-shedding，JobOptions.ttl 在出队前检查，worker 崩溃由监督事件替换且只保留队列中的 job（在途 curr_jobs 丢失）；取消分 kill/stop/drain 三级。Kiana 的 BackgroundTaskManager 没有队列满/拒绝/取消分级语义，适合用 ractor 的失败边界做反例与测试清单。
  - 参考证据：条目 core_mechanisms[1][2][3]（等级 source/test）：reference_project/ractor/ractor/src/factory/factoryimpl.rs:285,708,1006；ractor/src/factory/worker.rs:674；ractor/src/factory/job.rs:569；ractor/src/factory/queues.rs:231；ractor/src/thread_local.rs:426,107；测试等级 test：factory/tests/worker_lifecycle.rs:104；actor/tests.rs:271,353,402。
  - Kiana 证据：crates/kiana-session/src/background/mod.rs:59-72 无队列/上限；journal.rs:30-43 无 Queued；start :461-495 / start_local :514-560 立即 spawn；crates/kiana-session/src/agent_session/subagent.rs:298 有 SDK 级后台 Work 入口，但 crates/kiana-tools/src/index.rs:158-170 无 task 工具，ADR-007（ARCHITECTURE-ADR.md:195-211）规定 run_in_background 在 W-03 前只接受 false。
  - 反证 / 前提：【ADR 冲突/需先修订】ractor 的工厂/监督状态全在内存、无持久化，worker 崩溃会丢在途 job，不能替代 kiana-durable journal；actor runtime 与 !Send LocalSet 冲突，ThreadLocalActor 仍要求消息 Send 且另起线程。docs/adr/work-orchestration.md:640 已 skip ractor 运行时。只能作为“队列满/取消/worker 替换”的边界对照，不构成新增队列理由；采纳 actor runtime 需先推翻/修订 ADR（docs/adr/work-orchestration.md:602/:640）。
  - 下一步问题：队列满时产品应返回 Queued、阻塞还是拒绝？用现有 manager API 原型三种策略（不新增 runtime），测量对取消、terminal 通知顺序与 Work 账本终态的影响，再决定 ADR-008 的 max_queued 行为。
- **`nats.rs`**（仓库）：NATS JetStream pull consumer 有 ack_policy/ack_wait/max_deliver，ack/Nak(delay)/Progress，pull 侧按 pending_messages/pending_bytes 降到一半补拉、408 时用 Nats-Pending-* 扣减额度、Idle Heartbeat 只续命；这是“有界在途 + 有限重投 + 背压”的成熟语义。Kiana 的后台 journal 有 (task_id, terminal_seq) 幂等键，但 sweep 对无 resumer 的记录直接 terminalize，完全没有在途窗口/重投上限。
  - 参考证据：条目 core_mechanisms[1]（等级 source/test）：reference_project/nats.rs/async-nats/src/jetstream/consumer/pull.rs:96,1167,1213,1282；async-nats/src/jetstream/consumer/mod.rs:381；async-nats/src/jetstream/message.rs:286,770；测试等级 test：async-nats/tests/jetstream_tests.rs:2878,2986。
  - Kiana 证据：crates/kiana-session/src/background/durable.rs:15（(task_id, terminal_seq) 幂等键）；background/mod.rs:59-72（无 ack_wait/max_deliver）；journal.rs:30-43；crates/kiana-coding-agent/src/cron/scheduler.rs:14-22（owner 死亡→unknown、永不重试）；docs/adr/durable.md:19-33。
  - 反证 / 前提：【ADR 冲突/需先修订】Kiana 没有 broker，NATS 客户端不能引入；服务端重投/ack 保证不在参考仓库内。docs/adr/work-orchestration.md:640 已 skip NATS 运行时；改 cron/后台重试策略必须修订 docs/adr/durable.md 的契约（即需先推翻/修订该 ADR）并补重复副作用测试。Apache-2.0。
  - 下一步问题：对带 (task_id, terminal_seq) 幂等键的后台任务，有限重投（max_deliver/ack_wait）是否比当前“process_lost 永不重试”更安全？构造重复 terminal 通知与重复 bash 副作用测试，再决定是否改变 cron 的 unknown 语义。
- **`controller-rs`**（仓库）：controller-rs 的 reconcile 每次事件都重新读对象整体重算，成功也 requeue(5min) 兜底丢失事件，失败 5 分钟后重排队；finalizer 先 Cleanup 再移除，崩溃后对象仍带 finalizer 会重跑清理。Kiana 的后台 sweep/recover_work 只在启动执行一次，没有周期 requeue 与持久化删除意图；Work 工作区清理的崩溃窗口可直接用 finalizer 两阶段对照。
  - 参考证据：条目 core_mechanisms[0][1][2]（等级 source；fixtures 为 test）：reference_project/controller-rs/src/controller.rs:64-89,75,101,120-132,135；测试等级 test：src/fixtures.rs:85。
  - Kiana 证据：crates/kiana-session/src/background/mod.rs:427-560 无周期 requeue；crates/kiana-session/src/agent_session/startup_recovery.rs:203 recover_work 与 crates/kiana-session/src/sdk.rs:851-879 只在启动调用；sweep_subagent_workspaces 在 sdk.rs:875-879 启动阶段；background/mod.rs:70-71 resumer 默认 None。
  - 反证 / 前提：【ADR 冲突/需先修订】k8s API server/watch/informer/finalizer 语义不可映射；controller-rs 只有约 879 行且核心语义在 kube crate，无生产负载证据。finalizer 的持久化删除意图若另建状态会与 WorkStore 权威冲突（ADR-001），应扩展 WorkStore；若另建 finalizer 状态需先推翻/修订 ADR-001。Apache-2.0。
  - 下一步问题：进程在 Work 终态落定后、工作区清理前被 kill -9，下次启动是否会漏回收？注入该窗口并检查 keep-set/sweep；若会漏，评估把删除意图写进 WorkRecord 是否比引入 finalizer 更符合 ADR-001。

**证据缺口**：候选提供槽位调优、worker 池/背压、ack/重投、周期 reconcile 四类语义；其中 controller-rs 仅覆盖周期 reconcile，不提供有界并发机制。没有一个能直接落地到 Kiana 的单线程 LocalSet。证据缺口是产品并发基线（峰值、排队、拒绝率）未测量，因此无法裁决 ADR-008 的固定 Semaphore 是否足够。

### W-05 Work/子代理/后台/checkpoint 崩溃恢复

- **`opencode`**（仓库）：opencode 在收到本地 tool call 后先发布 Tool.Called 持久事件再启动执行，每次 drain 先 settleStaleToolCalls 把上个进程遗留的 streaming/running 调用发布 Tool.Failed(aborted)，保留原 assistant 归属且不重放不明确副作用；执行 claim 的启动 sweep 有 maxAttempts。Kiana 的 Work 恢复只终态化 WorkRecord，子代理 resume 没有 plan_manager_recovery/repair_request_view，悬挂 tool_call 可能直达 provider。
  - 参考证据：条目 core_mechanisms[2]（等级 source）：reference_project/opencode/packages/core/src/session/runner/publish-llm-event.ts:482；runner/step.ts:108；runner/llm.ts:80,412；session/execution/restart.ts:222；specs/v2/session.md:74。
  - Kiana 证据：crates/kiana-session/src/subagent/runtime.rs:405 `resume`（该文件无 plan_manager_recovery/repair_request_view）；crates/kiana-session/src/agent_session/startup_recovery.rs:203 recover_work 只处理 WorkRecord；crates/kiana-session/src/sdk.rs:851-879 启动 recover_work；crates/kiana-session-core/src/recovery.rs:9-19 明确“绝不重新执行 mutating tool”；tests/subagent_work_*.rs 为库级测试。
  - 反证 / 前提：【ADR 冲突/需先修订】opencode 是 at-least-once，且 SQLite/Effect 事件溯源与 Kiana JSONL/LocalSet 不兼容；不能把它的工具重试语义带进 Kiana（Kiana 选择合成 failed result 而非重跑）。不要新增第二套队列；ADR-001/durable。引入队列/运行时需先推翻/修订 ADR-001 与 docs/adr/durable.md。MIT。
  - 下一步问题：子代理 transcript 尾部是 assistant tool_call 且无 tool_result 时，SubagentRuntime::resume 是否会把悬挂调用直接喂给 provider？构造崩溃 fixture，断言 resume 前合成 failed tool result、不重跑工具，并覆盖重试后只合成一次。
- **`dbos-transact-py`**（仓库）：DBOS 用 step 级 checkpoint 以 (workflow_uuid, function_id) 跳过已完成步骤，operation_outputs 连已记录异常一起重放；recovery_attempts 在队列 claim 时 +1，超过 max_recovery_attempts+1 才 dead-letter。Kiana 的 Work 恢复只落定终态、没有 per-tool result checkpoint；DBOS 的 step/exception 记录与恢复计数是判断“是否需要记录已完成工具结果”的直接对照。
  - 参考证据：条目 core_mechanisms[0][1][3]（等级 source/test）：reference_project/dbos-transact-py/dbos/_core.py:2423,2497,2530；dbos/_sys_db.py:3449,3687,3240,5600,5038；dbos/_recovery.py:15；测试等级 test：tests/test_dbos.py:379,431,508；tests/test_failures.py:784。
  - Kiana 证据：crates/kiana-session/src/subagent/work_store.rs:1144-1204 begin/finish；crates/kiana-session/src/agent_session/startup_recovery.rs:203 recover_work 的 Fail 分支直接 `WorkResult::interrupted`；crates/kiana-session/src/continuity.rs:584-592 checkpoint 失败只写 diagnostic；crates/kiana-session/src/checkpoint/mod.rs:280-298 checked_turns 在 take 之前插入。
  - 反证 / 前提：【ADR 冲突/需先修订】DBOS 依赖 Postgres 与多执行器，docs/adr/work-orchestration.md:640 已 skip DBOS 运行时；其“重跑 workflow 函数、按 function_id 跳过 step”要求确定性步骤 id，Kiana 的模型/工具副作用不可重放，不能照搬。若引入 operation_outputs 式结果账本，必须扩展 WorkStore（ADR-001），不能新建 store；改变权威状态模型需先推翻/修订 ADR-001。核心 MIT、企业特性专有。
  - 下一步问题：子工具已成功但 Work finish 未落账时，recover_work 是否把 Work 落成 interrupted 并丢失已完成结果？注入 store 失败并验证；若确实丢失，评估在 WorkRecord/子会话中记录 tool result 摘要是否值得，而不是引入 DBOS 式重跑。
- **`agent-framework`**（仓库）：agent-framework 的 Pregel 检查点在每个 superstep 后 commit/discard，保存 previous_checkpoint_id 链；恢复前比较 graph_signature_hash，拓扑变化直接拒绝；FileSessionStore 用唯一 temp+os.replace，解码失败且文件未变时重命名为 .corrupt 隔离并允许重试新建。Kiana 的 checkpoint 有 version 字段但 restore 未显式校验 schema/拓扑，且 checkpoint 失败只写 diagnostic。
  - 参考证据：条目 core_mechanisms[2][3]（等级 source/test）：reference_project/agent-framework/python/packages/core/agent_framework/_workflows/_runner.py:167-174,323；python/packages/core/agent_framework/_workflows/_checkpoint.py:35-100,557,631,716；python/packages/core/agent_framework/_sessions.py:2004,2127,2187；测试等级 test：tests/workflow/test_checkpoint.py:1263、tests/core/test_sessions.py:1242,1254。
  - Kiana 证据：crates/kiana-session/src/checkpoint/mod.rs:159-161 CheckpointMetadata.version、:280-298 checked_turns 先插入后 take、:364 restore；crates/kiana-session/src/continuity.rs:584-592 失败仅 diagnostic；crates/kiana-session/src/agent_session/recovery_api.rs:123 restore_checkpoint；crates/kiana-session/tests/continuity_wiring.rs:320 是唯一调用点。
  - 反证 / 前提：【ADR 冲突/需先修订】Pregel superstep/图执行与 pickle+base64 检查点绑定 Python 动态对象模型，不可移植；graph_signature_hash 只能类比为 Kiana 的 ledger/schema 指纹，不是 workflow 图。损坏隔离改变 TS 行为，需先推翻/修订 ADR 并做 parity。MIT。
  - 下一步问题：旧版本或损坏的 CheckpointMetadata/ledger 在 restore 时是否 fail-closed？构造 version/schema 不匹配与损坏 ledger，验证不会部分还原；比较 graph_signature_hash 与 previous_checkpoint_id 的校验点，决定 Kiana 需要版本指纹还是仅 version 字段。
- **`gvisor`**（仓库）：gVisor checkpoint 要求 kernel 已暂停，SaveTo 先 quiesce（停 fdnotifier/timer、驱逐可回收内存）再写对象图与内存页；restore 时 stateFile.Verify 要求哈希覆盖全部已读数据，失败拒绝恢复；host FD/socket 等外部资源不可保存，必须由调用方重新提供。Kiana 的 checkpoint 是私有 git + ledger，失败不阻断且 checked_turns 先插入，正需要这类“快照前 quiesce + 恢复前完整性校验”的不变量。
  - 参考证据：条目 core_mechanisms[3]（等级 source）：reference_project/gvisor/pkg/sentry/kernel/kernel.go:754-762,809-814,822-830,856-858；pkg/state/state.go:112；runsc/boot/restore.go:570-575；pkg/state/statefile/statefile.go:318-323；g3doc/user_guide/checkpoint_restore.md:163-176；g3doc/user_guide/rootless.md:46-52。
  - Kiana 证据：crates/kiana-session/src/checkpoint/mod.rs:280-298（先插入 checked_turns 再 take；失败后该 turn 不再重试）、:159-161 version；crates/kiana-session/src/continuity.rs:584-592（checkpoint 失败只 diagnostic）；crates/kiana-session/src/agent_session/recovery_api.rs:123 restore；crates/kiana-session/src/agent_session/tool_policy.rs:67 checkpoint_before_tool。
  - 反证 / 前提：【ADR 冲突/需先修订】docs/adr/work-orchestration.md:602/:630/:640 明确 skip gVisor 等外部运行时；整机 checkpoint/restore 依赖 KVM/guest memory 与内核对象图，不可移植，rootless 也不支持 save/restore。只能借鉴 quiesce/verify/external-resource 清单；若提议 runsc 必须先推翻/修订 ADR。
  - 下一步问题：后台任务或子代理并发写文件时，Kiana 的 checkpoint quiesce 是否成立、checkpoint 与 ledger 是否一致？用并发写 + take_checkpoint 测试验证；若不成立，设计快照屏障与完整性校验，而不是移植 gVisor 的整机快照。

**证据缺口**：候选覆盖 tool-call 孤儿结算、step checkpoint、checkpoint 图签名与完整性校验；opencode/qwen-code/ClaudeCode 等条目已提供“孤儿 tool_call 合成失败、不重跑 mutating tool”的参考语义，因此缺口不是“没有参考实现”，而是 Kiana 子代理 resume 与 checkpoint 并发写没有产品级 E2E，且 transcript 级修复顺序未验证。inspect_ai 的样本 checkpoint 提交点仅作旁证（已在 D-05 使用），不重复列为候选。EVIDENCE-MATRIX.md:21/:31 与 GATE-STATUS.md:11 显示 G3 仍未验证、REC-01 仅为定向测试（D）。

### D-01 durable Harness/TaskScheduler 冻结或降级决策

- **`dbos-transact-py`**（仓库）：DBOS 把持久执行压到“队列 + operation_outputs step checkpoint + Pending/Enqueued 状态机 + recovery 次数”，不需要完整 Harness/phase graph；这为 Kiana 的 TaskScheduler 冻结/降级提供了“最小 durable 核心”的对照：哪些能力（step 结果、恢复计数、终态唯一）必须保留，哪些（AgentResolver/EnvResolver/Timers/ConversationResolver）是 Harness 专属。
  - 参考证据：条目 core_mechanisms[0][1]（等级 source/test）：reference_project/dbos-transact-py/dbos/_core.py:2423,2497,2530；dbos/_sys_db.py:3449,3687,5038,5600；dbos/_recovery.py:15；dbos/_registrations.py:10；测试等级 test：tests/test_dbos.py:379,431,508。
  - Kiana 证据：crates/kiana-durable/src/harness/scheduler.rs:441-471 `TaskSchedulerOptions` 要求 SessionImpl/Storage/RegistryReader/Models/AgentResolver/SettingsResolver/EnvResolver/Timers/SettleOutcome；`crates/kiana-durable/src/harness` 共 35,066 行；产品只通过 crates/kiana-session/src/durable_store.rs:19-21,531 使用 SessionImpl/storage，background/durable.rs:30-33 与 subagent/work_store.rs:21-24 使用文档/事务；TaskScheduler 无 kiana-durable 之外的消费者（subagent/work_store.rs:13 仅注释）。
  - 反证 / 前提：【ADR 冲突/需先修订】DBOS 依赖 Postgres/多执行器，docs/adr/work-orchestration.md:640 已 skip DBOS runtime；不能为降级引入 Postgres 或第二套 workflow_status。核心 MIT、企业特性专有。若冻结 TaskScheduler，需要更新 docs/adr/durable.md 的“唯一调度底座”表述并写 ADR（即需先推翻/修订该 ADR），不能默认实施。
  - 下一步问题：列出 Work/background/cron 对 durable 的 guarantee→consumer 矩阵（attempt 计数、terminal 恰好一次、inbox、timer、lease、registry/env 解析），区分只有 examples/tests 消费者与产品路径依赖的项；据此决定 TaskScheduler 的冻结/降级范围。
- **`restate`**（仓库）：Restate 把持久执行拆成 journal 前缀重放、effect-ack 闸门、fencing token、分区状态机；其中 journal/ack/fencing 是最小恢复原语，partition/vqueue 是多租户服务端设施。Kiana 的 TaskScheduler 把 Harness 解析器与调度绑定在一起；Restate 的分层帮助判断“恢复所需的最小契约”与“可删除的 Harness 专属部分”。
  - 参考证据：条目 core_mechanisms[0][1][2]（等级 source/test）：reference_project/restate/crates/invoker-impl/src/invocation_task/service_protocol_runner_v4.rs:321,507,614；invocation_state_machine.rs:112,618；测试等级 test：invocation_state_machine.rs:991、crates/worker/src/partition/leadership/mod.rs:1216；leadership/fencing.rs:31-57；leader_state.rs:886-909。
  - Kiana 证据：crates/kiana-durable/src/harness/scheduler.rs:441-471 的完整 Harness 依赖；docs/adr/work-orchestration.md:48-49 明确 TaskScheduler 不直接驱动子代理；docs/adr/durable.md:19-33 要求唯一调度底座；`crates/kiana-durable/src/harness` 35,066 行、examples/tests 合计 77,511 行；产品路径只使用 SessionImpl/storage 与文档事务（durable_store.rs:19-21,531；background/durable.rs:30-33）。
  - 反证 / 前提：【ADR 冲突/需先修订】Restate 是 BUSL-1.1，docs/adr/work-orchestration.md:602/:640 已 skip Restate/DBOS/Temporal 运行时；其 WAL/分区/RocksDB 不可移植，且自身有“不支持多个 retry timer”的 TODO。若用 journal+fencing 替换 TaskScheduler 契约，需先推翻/修订 ADR-001/durable ADR，不得新增第二套持久化 Runtime。
  - 下一步问题：TaskScheduler 的每个 phase 在 Work/background/cron 中是否有真实消费者？做符号级调用盘点，把 phase 映射到 Work 生命周期；若多数 phase 无消费者，评估 journal+ack+fencing 的最小契约是否足以替代，并量化删除的代码与保留的测试。
- **`sdk-rust`**（仓库）：Temporal SDK 的 workflow_machines 用事件历史重放 + 命令/事件匹配检测 nondeterminism，run_cache 缺失时从服务端分页拉全量 history 重放；这说明“确定性事件历史”是完整调度器的核心成本。Kiana 的 TaskScheduler 同样携带 timers/registry/env/conversation resolver，但产品只消费 Work/后台记录；sdk-rust 提供了“保留事件历史 vs 降级为 checkpoint”的对照。
  - 参考证据：条目 core_mechanisms[0][1][2]（等级 source/test）：reference_project/sdk-rust/crates/sdk-core/src/worker/workflow/machines/workflow_machines.rs:97,177,370,523,700,1092,1135；crates/sdk-core/src/worker/workflow/run_cache.rs:16；crates/sdk-core/src/worker/workflow/history_update.rs:84；crates/sdk-core/src/worker/tuner/resource_based.rs:239,495；测试等级 test：core_tests/workflow_tasks.rs:1270,2446,2809；integ_tests/workflow_replayer_tests.rs:392。
  - Kiana 证据：crates/kiana-durable/src/harness/scheduler.rs:441-471；TaskScheduler 在 kiana-durable 之外无消费者（subagent/work_store.rs:13 仅注释）；`crates/kiana-durable/src` 合计 82,546 行、`examples`+`tests` 77,511 行；产品通过 durable_store.rs:19-21,531 只用 SessionImpl/storage；examples/11_tasks.rs 与 examples/12_recovery.rs 驱动 TaskScheduler。
  - 反证 / 前提：【ADR 冲突/需先修订】Temporal 服务端/activation/sticky queue 与 workflow-as-code 确定性前提不可移植；模型输出与工具副作用不可确定性重放。docs/adr/work-orchestration.md:640 已 skip Temporal 运行时；不能引入 gRPC worker 轮询或新 runtime；采纳其事件历史模型需先推翻/修订 ADR。MIT。
  - 下一步问题：kiana-durable 的公开 API 中，产品路径（kiana-session/kiana-coding-agent/kiana-env-client）实际引用了哪些符号，examples/tests 引用了哪些？产出符号级清单，量化冻结 TaskScheduler 会破坏的示例/测试与不影响的产品能力。
- **`controller-rs`**（仓库）：controller-rs 用约 879 行实现 level-triggered reconcile：每次事件重读对象整体重算、成功/失败都 5 分钟后 requeue、finalizer 两阶段清理、status 整体覆盖。Kiana 已有 WorkStore CAS 与启动 sweep，如果能把 Work/后台恢复表达为“读 Running 记录→按 liveness/终态 reconcile”，就不需要 TaskScheduler 的 phase graph；controller-rs 是这种降级形态的最小参照。
  - 参考证据：条目 core_mechanisms[0][1][2]（等级 source）：reference_project/controller-rs/src/controller.rs:64-89,75,101,120-132,135；测试等级 test：src/fixtures.rs:85。
  - Kiana 证据：crates/kiana-session/src/subagent/work_store.rs:1144-1204（begin/finish CAS）；crates/kiana-session/src/agent_session/startup_recovery.rs:203 recover_work；crates/kiana-session/src/sdk.rs:851-879（启动 recover_work → background sweep → workspace sweep）；crates/kiana-session/src/background/mod.rs:70-71（resumer 默认 None）；crates/kiana-durable/src/harness/scheduler.rs:441-471（TaskScheduler 完整依赖、无产品消费者）。
  - 反证 / 前提：【ADR 冲突/需先修订】k8s API server/watch/finalizer 语义不可映射；controller-rs 代码量小、核心语义在 kube crate、无生产负载证据；finalizer 的持久化删除意图若另建状态会与 WorkStore 权威冲突（ADR-001）。若把 TaskScheduler 降级为 reconcile loop，必须更新 docs/adr/durable.md 与 docs/adr/work-orchestration.md 的裁决（即需先推翻/修订 ADR）并保持“不新增队列”。
  - 下一步问题：能否只用 WorkStore 的 Running 记录 + 进程 liveness 实现启动 reconcile，而不依赖 TaskScheduler phase graph？用现有 recover_work/sweep 原型验证幂等、终态恰好一次与工作区回收，再决定是否降级。

**证据缺口**：候选分别证明 durable 最小核心可以是队列+step checkpoint（DBOS）、journal+ack+fencing（Restate）、事件历史重放（Temporal）或 reconcile loop（controller-rs），但都来自外部运行时且被 docs/adr/work-orchestration.md:640 明确 skip；缺的是 Kiana 内部的 guarantee→consumer 清单，没有它无法裁决冻结/降级。

### I-04 请求路径 memory 与 request policy

- **`supermemory`**（仓库）：Kiana 的 `<memory-context>` 是 request-only 消息：prepare_run 召回后放入 pending overlay（agent_session/run.rs:355-372），prepare_request 每次从 canonical projection 重建请求并重新附加（agent_session/request.rs:272-283、:336、:358）。supermemory 的 owned-memory-context-block 把注入块定义为 SDK 独占区域：写入前转义正文里所有会提前闭合或嵌套的标签，后续 turn 先 strip 旧块再 replace。Kiana 可直接迁移的是标签转义：recall.rs 的 render_memory_block 直接拼接 body（recall.rs:480-493），记忆正文包含 `</memory-context>` 时可提前闭合 fence；ownership/strip/replace 属于结构类比（Kiana 的 overlay 每轮不落盘，是独立 user 消息，没有持久块可 strip），不构成迁移理由。另一条 Kiana 侧缺口是 overlay 每次 push 到末尾导致同 run 后续请求位置漂移（agent_session/core_init.rs:456-471、agent_session/agent_events.rs:550-551、agent_session/request.rs:336），需用 message_key/entry id 锚定或固定槽位，而不是 strip/replace。其 bounded-pre-llm-retrieval 的 5s 上限与 turn cache 可对照 Kiana 的 provider_timeout、启发式回退与 surfaced 去重（recall.rs:260-300），但 Kiana 已有同类机制，这里只借注入块转义。
  - 参考证据：条目 supermemory core_mechanisms[0]，evidence=reference_project/supermemory/packages/tools/src/shared/memory-context.ts:11（level=source）；同机制 how 引 memory-context.ts:10-41、vercel/memory-prompt.ts:65-101、unit.test.ts:292。检索上限/缓存见 core_mechanisms[1]，evidence=reference_project/supermemory/packages/tools/src/vercel/middleware.ts:330（level=source）。
  - Kiana 证据：crates/kiana-session/src/agent_session/run.rs:355-372（每轮召回并 push PendingMemoryContext）；crates/kiana-session/src/agent_session/core_init.rs:453-471（overlay 只追加到请求副本，push 到末尾）；crates/kiana-session/src/agent_session/agent_events.rs:550-551（memory 不落 canonical）；crates/kiana-session/src/agent_session/request.rs:335-336、:351-358（重建后重挂）；crates/kiana-session/src/agent_session/run.rs:468（run 开始清空）。HEAD 对应任务给出的 5823-5862 与 8587-8599：prepare_request 从不附加 overlay，pending_memory_contexts 只存 String（当前工作树 agent_session/request.rs:257-322 已部分修复）。crates/kiana-memory/src/recall.rs:480-493（body 原样拼接，无 fence 转义）；:402-416（render_context）。crates/kiana-session/tests/memory_wiring_integration.rs:261-341 只断言每请求一条 overlay，未断言位置/前缀。
  - 反证 / 前提：【ADR 冲突/需先修订】memory 运行时默认关闭（memory_wiring.rs:20/80；agent_session/types.rs:706/agent_session/core_init.rs:32；KIANA_MEMORY=1 才启用），以下问题只影响 opt-in 路径，默认 TS 行为不变。 supermemory 快照只有 MCP server、中间件与 SDK 集成层，核心抽取/去重引擎不在仓库，不能据此论证记忆算法；浅克隆仅 1 个 commit，e2e 依赖外部 API，fence 转义只有源码证据、无对应测试。许可证 MIT，不得引入其服务端 Durable Object/OAuth 设计。Kiana 的 `<memory-context>` 是自有契约（非 TS 参照），但转义会改变极端输入的请求字节，需先加字节级测试并保持正常正文的请求字节不变，避免与现有 memory 快照/诊断报告冲突。 ADR 已把 Supermemory 列入 skip(36)（docs/adr/work-orchestration.md:640）；本候选只借 fence 转义，不引入其 runtime/服务端；若升级为方向需先修订 ADR。
  - 下一步问题：给 Kiana 的 recall.rs 注入一组包含 `</memory-context>`、`<memory-context ...>` 与嵌套标签的记忆正文，转义后能否保证 fence 永远不提前闭合，且正常正文的请求字节与现状完全一致？
- **`letta`**（仓库）：Kiana 的记忆有两个入口：load-time MEMORY.md 索引进入 system prompt（agent_session/tool_loadout.rs:414-420），以及每轮 0/1 条 `<memory-context>` 召回消息（agent_session/run.rs:355-372）；前者只在压缩提交后刷新（agent_session/tool_loadout.rs:346-365），后者是 request-only overlay。Letta V1 的 core memory blocks 是第三种组装方式：Memory.compile() 每次把带 label、description、chars_current/chars_limit、read_only 的块渲染进 system prompt，块由模型工具直接编辑并落库。它把「记忆必须进入请求」变成持久状态编译，而不是易被 projection 重建丢弃的瞬时消息；block 的字符预算、read_only 与版本/checkpoint 又对应 Kiana 的 token 预算、权限门与 revision/audit。
  - 参考证据：条目 letta core_mechanisms[Core memory blocks：系统提示内可自编辑的带预算记忆块]，evidence=56ba9c2555:letta/schemas/memory.py:688-712、letta/schemas/memory.py:143-173、letta/services/tool_executor/core_tool_executor.py:319-344/683-773（level=source，但仅限 archive commit 56ba9c2555）；版本/checkpoint 见 letta/orm/block.py:52-61、letta/services/block_manager.py:842-911（level=source）。
  - Kiana 证据：crates/kiana-session/src/agent_session/tool_loadout.rs:414-420（memory section 只在构建 system prompt 时取 load-time 快照）；:346-365（只有压缩成功后才刷新并 reset_recall）；crates/kiana-session/src/agent_session/run.rs:355-372（召回是 request-only user 消息）；:2707-2724（overlay 不进入 canonical）。crates/kiana-memory/src/recall.rs:402-493（召回正文渲染）。
  - 反证 / 前提：【ADR 冲突/需先修订】memory 运行时默认关闭（memory_wiring.rs:20/80；agent_session/types.rs:706/agent_session/core_init.rs:32；KIANA_MEMORY=1 才启用），以下问题只影响 opt-in 路径，默认 TS 行为不变。 Letta 条目的代码级证据全部来自退役 archive 分支固定 commit 56ba9c2555；快照 main 只有 12 个文件、无源码，AGENTS.md:5-7 明确 archive 不受支持且不代表当前 Letta，AGENTS.md:11-18 限制其用于生产/基准/评估/学术对比。此处只能作为历史机制索引，不能当作当前 Letta 行为或性能证据。把记忆块写进 system prompt 会改变 Kiana 的 system prompt 形状与工具面，违反 TS 行为保真前提；只能作为默认关闭实验，不能替换现有 memory 语义或新增第二套记忆写路径；若默认写入 system prompt，需先推翻/修订 ADR（Context Compiler 暂不实施与行为保真约束）。
  - 下一步问题：在不改变默认（memory 关闭）system prompt 字节的前提下，opt-in 模式下把 load-time memory 索引改成按请求从同一份 MEMORY.md 快照编译（带 token 预算与只读标记），能否让中途写入在下一次请求可见，并在固定快照/预算下保持确定性可复现？若默认开启或写入 system prompt，需先通过 Context Compiler/行为保真 ADR 门槛。
- **`mastra`**（仓库）：Kiana 的请求组装分散在多个点：prepare_request 重建 canonical context（agent_session/request.rs:272-283）——未 spread request.context，但 AgentContext 当前只有 messages/tools，与 TS canonicalContext 行为等价（types.rs:484-489；spec/ca-session.md:1010），属前向兼容问题而非可观测缺口；hook/recovery/memory 三类 overlay 顺序固定为 hook→recovery→memory（:326-336、:351-358），但分散在多个返回分支，且 memory overlay 每次 push 到末尾（agent_session/core_init.rs:456-471）导致同 run 后续请求位置从 user prompt 后移动到最新 tool result 后；request policy 在 stream 函数入口执行（agent_session/helpers.rs:76-100，调用点 agent_session/setup.rs:445、agent_session/helpers.rs:54），transform_context 又在 agent loop 里最后套一层（agent_loop.rs:1419-1422）。Mastra 的 processLLMRequest 明确是「只改本次 provider 请求、不落消息」的单一阶段，ProcessorRunner 按阶段串行执行并维护 ProcessorState。可迁移的边界是：把 context-only 叠加物收敛为一个有明确前置/后置顺序的 stage，canonical 消息与请求副本分离；policy 需要最终 SimpleStreamOptions/onPayload（:76-108），应留在 StreamFn/payload 阶段，不放进 prepare_request。
  - 参考证据：条目 mastra core_mechanisms[可组合 Processor 生命周期管线（上下文/护栏/记忆的统一挂载点）]，evidence=reference_project/mastra/packages/core/src/processors/index.ts:637（level=source）；how 引 index.ts:783（processLLMRequest 修改只作用于本次 provider 请求、不落消息）、runner.ts:395/1572/1814/2401/2620、observational-memory processor.ts:160/193/274。
  - Kiana 证据：crates/kiana-session/src/agent_session/request.rs:272-283（`_context` 被忽略，canonical_context 全量重建）；:326-336 与 :351-358（三类 overlay 手工重挂）；crates/kiana-session/src/agent_session/helpers.rs:76-100（policy 只在 stream 入口应用）；crates/kiana-session/src/agent_session/setup.rs:441-447、crates/kiana-session/src/agent_session/helpers.rs:54（两条 stream 路径）。crates/kiana-agent-core/src/agent_loop.rs:760-789（prepare_request 返回值整体替换 current_context）；:1419-1422（transform_context 的最后一次改写）。
  - 反证 / 前提：【ADR 冲突/需先修订】memory 运行时默认关闭（memory_wiring.rs:20/80；agent_session/types.rs:706/agent_session/core_init.rs:32；KIANA_MEMORY=1 才启用），以下问题只影响 opt-in 路径，默认 TS 行为不变。 Mastra 的 Workflows 在 work-orchestration ADR 的 skip 列表内；通用 Processor 管线会与 kiana-hooks 的事件模型和固定 agent loop 形成第二套扩展面，需先推翻/修订 ADR 后才能引入，不能当作默认建议。快照为 @mastra/core 1.83.0-alpha.1，核心 Apache-2.0 但 ee/ 为专有许可，引用文件均在非 ee 区。Observational Memory 会额外调用 Observer/Reflector 模型并改写 system message，与 Kiana 的 prompt 形状和成本模型冲突；这里只借 request-only stage 边界，不借其记忆算法。
  - 下一步问题：若在现有 prepare_request 内部定义一个显式的 context-only request 阶段集合（hook、recovery、memory 各有固定顺序、位置锚点与失败语义），并用 faux provider 断言同一 run 的每个请求只应用一次、memory overlay 位置稳定、canonical 消息与事件序列完全不变，能否消除多返回分支的漏挂/漂移？request policy 仍留在 StreamFn/payload 阶段。
- **`cline`**（仓库）：Kiana 的请求策略用字符启发式估算：exceeds_compaction_threshold 走 estimate_projected_context_tokens（agent_session/request.rs:79-94）；check_compaction 在有 context_edit 时回退估算，否则优先使用 provider 回报的 usage（agent_session/compaction.rs:433-458）；input precheck 仍只用 estimate_context_tokens（kiana-ai/src/request_policy/precheck.rs:74-88）。precheck 与 system prompt、tools、messages 的总开销没有按上一请求实测值校准。cline 的 measured_request_budget_for_compaction 先算 requestInputTokens（system + messages + tools），用 provider 实际 inputTokens 与估算的比值修正整个输入预算（上限 4 倍），再以 0.9/0.7 触发与目标压缩；这可补任意请求级注入（memory 是 user message，改变 messages/total input，不改变 system/tools）后字符估算失真的问题。
  - 参考证据：条目 cline core_mechanisms[measured_request_budget_for_compaction]，evidence=reference_project/cline/sdk/packages/core/src/extensions/context/compaction.ts:304 与 compaction-shared.ts:15（level=source）；同机制 evidence 还含 compaction.ts:334/351/364/395、compaction-shared.ts:44。
  - Kiana 证据：crates/kiana-session/src/agent_session/request.rs:79-94（阈值用 estimate_projected_context_tokens）；crates/kiana-session/src/agent_session/compaction.rs:433-458（有 context_edit 时用估算，否则用 assistant usage 的 calculate_context_tokens）；crates/kiana-session/src/agent_session/agent_events.rs:287、:333-353（provider usage 只做记账）。crates/kiana-ai/src/request_policy/precheck.rs:74-88（precheck 只用字符估算，无实测校准）。crates/kiana-ai/src/request_policy/policy.rs:120 起（能力门、预检、输出预算、cache 的纯函数组合）。
  - 反证 / 前提：memory 运行时默认关闭（memory_wiring.rs:20/80；agent_session/types.rs:706/agent_session/core_init.rs:32；KIANA_MEMORY=1 才启用），以下问题只影响 opt-in 路径，默认 TS 行为不变。 Cline 的压缩产物是 sidecar + source_prefix_hash，与 Kiana 的 append-only JSONL 和 compaction entry 语义不同，不能照搬；这里只借实测校准公式。Kiana 在 compaction 触发路径已经优先使用 provider 上一请求的 usage（agent_session/compaction.rs:438-458），所以增量只在 precheck 与包含 tools/system 的 overhead 校准；任何阈值变化都会破坏与 TS 参照实现的默认行为保真，必须 opt-in 并用真实 provider 回放验证。许可证 Apache-2.0，快照 commit ea16751d，机制 evidence 均来自源码。
  - 下一步问题：在保持 TS 默认触发阈值不变的前提下，把上一请求 provider inputTokens 与本地估算（含 system prompt 与 tools）的比值只用于 precheck 的安全裕量，能否减少超窗零请求失败且不改变默认压缩时机？

**证据缺口**：任务给出的 5823-5862/8587-8599 行号对应 HEAD（git show HEAD:crates/kiana-session/src/agent_session.rs），工作树已加入 PendingMemoryContext 与 attach_pending_memory_overlays（agent_session/core_init.rs:453-471、agent_session/request.rs:335-336、351-358、agent_session/run.rs:468），所以“memory 在每个请求被完全丢弃”不再是当前工作树的准确描述。剩余缺口是可证的：(a) prepare_request 未 spread request.context；AgentContext 当前只有 messages/tools（types.rs:484-489），与 TS canonicalContext 的 {...request.context, messages, tools} 行为等价（spec/ca-session.md:1010），属结构/前向兼容问题，不是可观测行为差异；(b) hook/recovery/memory 三类 overlay 顺序固定为 hook→recovery→memory（agent_session/request.rs:326-336、:351-358），但分散在多个返回分支，无统一 stage 抽象/失败模型；memory overlay 每次 push 到末尾（agent_session/core_init.rs:456-471）且不落 canonical（agent_session/agent_events.rs:550-551），同一 run 后续请求中会从用户 prompt 之后移动到最新 tool result 之后，memory_wiring_integration.rs:261-345 只断言每请求一条、未断言位置/前缀；(c) recall.rs:480-493 未做 fence 转义。另：memory 运行时默认关闭（memory_wiring.rs:20/80；agent_session/types.rs:706/agent_session/core_init.rs:32；KIANA_MEMORY=1 才启用），上述问题只影响 opt-in 路径，默认 TS 行为不变。四条参考均为机制证据，没有一条在 Kiana 上验证；letta 证据只来自退役 V1 archive。下一步应先补 faux provider 的逐请求位置/字节门禁，再讨论是否引入 request-only stage。

### W-02 动态工作上下文（Work 作用域）

- **`oh-my-pi`**（仓库）：Kiana 每次 provider 请求都从当前 branch 的 projection 全量重建消息（agent_session/core_init.rs:494-496、agent_session/request.rs:272-283；agent_loop.rs:1425 再 convert_to_llm），system prompt 的变化以增量 system 消息插到最前（agent_session/tool_loadout.rs:489-498、agent_session/run.rs:398-402），navigate_tree 后直接 set_messages 全量替换（agent_session/navigation.rs:231、agent_session/agent_events.rs:912-929）。因此没有同一 leaf 的请求前缀快照，也没有内建逐字节门禁/快照来判定 A→B→A 后请求前缀是否一致。oh-my-pi 的 StablePrefix 把 systemPrompt 与归一化 tool wire schema 冻结为快照，AppendOnlyLog 按逐条 digest 与同步游标对账，尾部或深层改写时回退到最后一个稳定前缀再追加；其机制是内存态 AppendOnlyContextManager（StablePrefix + message digests + sync cursor），没有持久化、没有 leaf 概念，只能检测同一 manager 内的前缀分歧。把它扩展为“为每个 leaf 保存前缀快照与 digest”是 Kiana 侧设计推断，不是参考机制；Kiana 可以先用 faux provider/transform_context 抓实际请求序列（memory_wiring_integration.rs:261-296），再决定是否持久化 digest。
  - 参考证据：条目 oh-my-pi core_mechanisms[Append-only context（StablePrefix + AppendOnlyLog）]，evidence=reference_project/oh-my-pi/packages/agent/src/append-only-context.ts:303（level=source）；how 引 sdk.ts:4954、settings.ts:1530、config/append-only-context-mode.ts:47-50、append-only-context.test.ts:44/275。
  - Kiana 证据：crates/kiana-session/src/agent_session/core_init.rs:494-496（projection 全量）；crates/kiana-session/src/agent_session/request.rs:272-283（prepare_request 每次重建）；crates/kiana-session/src/agent_session/tool_loadout.rs:447-498（system section diff，时间戳 now_ms）；crates/kiana-session/src/agent_session/run.rs:396-402（每轮把 diff system 插到最前）；crates/kiana-session/src/agent_session/navigation.rs:207-232（navigate_tree 后 refresh_finalized_context）；crates/kiana-session/src/agent_session/agent_events.rs:912-929（set_messages 全量替换）。crates/kiana-session-core/src/session_manager.rs:3365-3419（只按最新 compaction 的 firstKeptEntryId 截断，无前缀快照）。
  - 反证 / 前提：oh-my-pi 是 pi-mono 分叉（README 写 Fork of Pi，版本 18.17.0），不是 Kiana 对齐的 TS 上游；其 append-only context 是 provider 前缀缓存优化，auto 只对部分 provider/本地端点开启，仓库内没有命中率或成本数据，收益属于 inference。Rust 侧 rust-version=1.101、nightly-2026-10-06，与 Kiana pin 1.97 冲突，不能复制代码或依赖；MIT 但版权为三方，复制需保留声明。Kiana 的 system prompt/tool wire 是冻结 TS 契约，快照只能改变「如何复用已有字节」，不能改变默认字节；若压缩或导航导致前缀失效，必须显式回退而不是静默改写。
  - 下一步问题：对同一 leaf 在 A→B→A 前后分别抓取 provider 请求的 system prompt 与 tools 字节，第一次出现差异的位置是否总是落在带 now_ms 的 system diff、memory overlay 或 compaction 边界上？能否用 leaf + 前缀 digest 在源码层证明并测试？
- **`kilocode`**（仓库）：Kiana 的 system prompt 只有 section 级 diff（agent_session/tool_loadout.rs:447-498），没有按 source 的持久 baseline/snapshot：memory section 只在压缩后刷新（:346-365），system 消息作为普通 entry 持久化（agent_session/agent_events.rs:547-605），projection 没有 epoch/baseline_seq 过滤（session_manager.rs:3436-3475）。kilocode 的 Context Epoch + System Context Source registry 给每个 source 稳定 namespaced key、baseline/update/removal 三种纯渲染，持久化 baseline 文本、per-source snapshot 与 baseline_seq；首个 provider turn 初始化 baseline，之后只发一条 mid-conversation system message，compaction 或不可兼容变化则 replace 并开新 epoch，baseline_seq 用于 projection 过滤旧 system message。这直接对应 W-02 的 Work 作用域：把 Work goal 与委派账本做成带稳定 key 的 source，A→B→A 或切换 Work 时以 epoch 而不是追加时间戳 diff 来表达。
  - 参考证据：条目 kilocode core_mechanisms[2]，evidence=reference_project/kilocode/packages/core/src/system-context/index.ts:198/218/283 与 packages/core/src/session/context-epoch.ts:35（level=source）。
  - Kiana 证据：crates/kiana-session/src/agent_session/tool_loadout.rs:447-498（只有 section diff，无 per-source baseline/snapshot）；:346-365（memory 只在压缩后刷新）；crates/kiana-session/src/agent_session/run.rs:396-402（每轮插入 diff system）；crates/kiana-session/src/agent_session/agent_events.rs:547-605（system 消息按普通 entry 持久化）。crates/kiana-session-core/src/session_manager.rs:3436-3475（projection 无 epoch/baseline_seq 过滤）。crates/kiana-session/src/subagent/work_store.rs:387-407（WorkRecord 只有 WorkRequest 快照，没有进入 system source registry）。
  - 反证 / 前提：【ADR 冲突/需先修订】这实质上是 Context Compiler/System Context Source registry；work-orchestration ADR 决定 5 明确 Context Compiler 暂不实施，且需要先有 peek API 与逐字节门禁，因此必须标为「需先推翻/修订 ADR」，不能作为默认建议。持久化 baseline/snapshot 会引入与 session JSONL 并列的第二份状态，必须设计为可丢弃的派生 sidecar，不得成为第二份权威状态；约束来自会话 JSONL/projection 单一真源与 frozen wire。kilocode 快照处于 v2 重构期，README 声明 main 不再接收新特性；研究的是 packages/core 的 v2 SessionV2，不是实际 CLI 的 v1 路径，证据不能代表已发布行为。许可证 MIT。 另：why 的落地形态“Work goal 与委派账本做成 system source”需要 Kiana 尚不存在的 active Work 作用域语义；work-orchestration ADR 决定 7 把跨 Agent 共享上下文列为出界，Work source registry 需先修订决定 5/7。sidecar 必须可丢弃、不得成为第二权威，而不是归因于 durable ADR。
  - 下一步问题：能否把 per-source baseline/epoch 做成不进入 canonical JSONL 的派生 sidecar（按 session + leaf + source key 索引），并证明 projection 过滤旧 system message 后，A→B→A 的请求前缀与首次进入该 leaf 时一致？
- **`deer-flow`**（仓库）：Kiana 压缩时把前缀替换为 LLM 结构化摘要（Objective/Active/Next/Files，structured_summary.rs:19-38），但整个 kiana-compaction 不引用 WorkStore/WorkRecord；WorkRecord 里的 prompt/state 不会在压缩后自动回到请求。于是 active Work 的目标、子代理委派账本、已加载技能可能在摘要中被丢掉，且无法从请求快照恢复。deer-flow 的 DurableContextMiddleware 在每次 wrap_model_call 都从 checkpointed state channel 捕获 goal、summary、子代理委派账本、已加载技能文件，HTML 转义、按字符预算截断后，作为单条隐藏 `<durable_context_data>` 消息做 request-only 注入，并在开头声明字段值是数据而非指令；summary/账本状态在压缩后仍留在 checkpointed state，因此注入自动延续，而不是监听 compaction 事件。这正是 W-02 需要的 Work 作用域上下文通道：每次请求重新渲染，内容来自确定性字段而不是模型摘要。
  - 参考证据：条目 deer-flow core_mechanisms[压缩后可重新注入的 durable context 通道]，evidence=reference_project/deer-flow/backend/packages/harness/deerflow/agents/middlewares/durable_context_middleware.py:1-20（设计说明）、:43-58（authority contract）、:101（渲染）、:300（中间件）（level=source）。
  - Kiana 证据：crates/kiana-compaction/src/pipeline.rs:394-430（压缩流水线；HistorySnapshot 冻结输入，摘要后提交）；crates/kiana-compaction/src/structured_summary.rs:19-38（Objective/Active/Next/Files 来自 LLM 摘要）；grep 确认 crates/kiana-compaction/src 不引用 WorkStore/WorkRecord（仅 recovery.rs:250-275 识别 subagent 工具名，不读 Work 账本）。crates/kiana-session/src/agent_session/compaction.rs 的 `run_auto_compaction`（run_auto_compaction 只走 compaction pipeline）；crates/kiana-session/src/subagent/work_store.rs:387-407（WorkRecord 有 request/state，但只是 WorkRequest 快照）。
  - 反证 / 前提：【ADR 冲突/需先修订】deer-flow 使用 LangGraph checkpointed state channel 和隐藏 HumanMessage；Kiana 必须复用现有 WorkStore/durable 作为唯一存储（durable ADR 明确不新增队列与第二套事务），不能照搬 state channel；如需新增独立 state channel，需先推翻/修订 durable ADR。注入消息不能进入 canonical JSONL，也不能改变默认事件顺序；HTML 转义与 authority contract 需改成 Kiana 的 fence 形式并保持默认请求字节不变。deer-flow 是 Python 实现，快照 2.3.0-dev（commit 3067b5a5），迭代快；MIT 但含 Bytedance 版权声明。
  - 下一步问题：在每次模型调用（而非压缩事件）把当前 WorkRecord 的 prompt/state、子代理账本与已加载技能渲染成一个确定性、有预算的 request-only 注入块；用同一 run 连续的请求 diff 能否证明每个请求恰注入一次、不进入 canonical 消息，且压缩前后这些 Work 字段不依赖 LLM 摘要？

**证据缺口**：源码证明：无 active Work（subagent/work.rs:126-178 的 WorkRequest 只有执行信封字段：prompt/profile/mode/approval/recovery/acceptance/workdir/isolation/depth/max_turns/token_budget/timeout_seconds/max_calls/read_only/resumable，没有 LLM 请求视图/prefix/context revision 字段；work_store.rs:387-407 的 WorkRecord.request 也只是 WorkRequest；会话层 grep 未发现 active/current work）；projection 全量（agent_session/core_init.rs:494-496、session_manager.rs:3365-3419）；无持久化请求快照（prepare_request agent_session/request.rs:257-322；context_report 用 stand-in prompt agent_session/session_controls.rs:277-298；ContextShadow 只读）。A→B→A 前缀不一致目前是源码链路推断，不是实测：system 消息插入位置（agent_session/run.rs:396-402；SystemMessage.timestamp 只用于回放/存在性，不进入 provider wire）、navigate_tree 后 set_messages 全量替换（agent_session/navigation.rs:231、agent_session/agent_events.rs:912-929）、每次 run 召回一次 memory overlay 且同一 run 内位置会漂移（agent_session/run.rs:345-372、agent_session/core_init.rs:456-471）都有能力改变前缀，但还没有逐字节对照。参考条目中 kilocode 与 OpenHands 都要求新增 Context Compiler/事件类型，必须先修订 ADR 与 frozen wire 约束；oh-my-pi 与 deer-flow 可作为不改变 canonical 的派生/注入方案候选。arXiv-2511.03690v2 因 why 的不变量 (2) 与源码不符已列入 rejected；其 typed internal/LLM-visible 边界仅作旁证。

### W-01 对话入口 + Agent Registry + task 工具

- **`harness-sdk`**（仓库）：createHarness 在装配期一次固定 built-in 工具集，默认工具列表含 `subagent`（defaults.ts:16-27，构造期解析在 agent.ts:369-370；agent.ts:347 只是 createHarness 入口），并在合并 built-in/consumer/plugin/memory 四类工具前做 '-'→'_' 规范化后的唯一性预检，冲突按来源给修复建议。这对应 Kiana 的两个缺口：内建工具是 8 项固定枚举、没有 task/subagent 工具；跨来源工具名没有统一预检。注意现有同名优先级分三层且方向不同：同一扩展内 register_tool_checked 用 IndexMap.insert（后注册者覆盖，loader/mod.rs:1226-1240）；跨扩展 get_all_registered_tools 用 entry().or_insert_with（先注册者获胜，runner/mod.rs:1533-1541）；built-in→custom 合并则 custom 覆盖 built-in（agent_session/tool_registry.rs:116-146）。预检只能新增诊断，不能改变这三层的既有覆盖方向。
  - 参考证据：条目 core_mechanisms「Harness 装配」：`reference_project/harness-sdk/harness-ts/src/agent.ts:347`（createHarness 入口）、`defaults.ts:16-27`（默认工具集，含 subagent）、`agent.ts:369-370`（构造期解析）、`agent.ts:270-293`（唯一性预检）、`prompt.ts:10-50`（契约提示词），测试 `harness-ts/test/agent.test.ts:776-816`。证据等级 [source]；条目 evidence 字段只列 agent.ts:347，其余路径来自同条目的 how。
  - Kiana 证据：`crates/kiana-tools/src/index.rs:136-173`（`ToolName` 恰为 Read/Bash/PowerShell/Edit/Write/Grep/Find/Ls 8 个变体，`ALL` 为 `[ToolName; 8]`）；`crates/kiana-tools/src/index.rs:561-609`（`create_all_tool_definitions_for_model` 依次插入这 8 个定义，没有 task）；`crates/kiana-extensions/src/loader/mod.rs:1226-1240`（同一扩展内后注册者覆盖）；`crates/kiana-extensions/src/runner/mod.rs:1533-1541`（跨扩展先注册者获胜、不报错）；`crates/kiana-session/src/agent_session/tool_registry.rs:116-146`（built-in→custom custom 覆盖 built-in）；`crates/kiana-core/src/mcp_servers.rs:805-807`（`mcp_namespace` 只做 MCP server 名冲突，不覆盖跨来源工具名）。
  - 反证 / 前提：【ADR 冲突/需先修订】加入第 9 个模型可见工具会改变 Kiana 对 TS 参照的工具清单保真，且 ADR 明确「模型可见 task 工具不在首期，需要单独的产品与保真决策」（docs/adr/work-orchestration.md:58-59）；按默认建议采纳需先修订 ADR。harness-sdk 是 TypeScript SDK，`createHarness` 的装配模型与 Kiana 的 `ToolName`/扩展注册表不同，不能复制代码；也要避免把唯一性预检扩展成改变现有同名覆盖语义的破坏性变更。
  - 下一步问题：在默认 8 工具清单与 wire 字节不变的前提下，opt-in `task` 工具应走哪条最小注册路径，以及 built-in/extension/MCP 合并处能否复用 harness-sdk 的规范化查重而不改变现有同名覆盖语义？
- **`A2A`**（仓库）：AgentCard 把 agent 的 supportedInterfaces/capabilities/skills/securitySchemes 做成可发现的能力清单；Task 用 contextId 分组，九态中 INPUT_REQUIRED/AUTH_REQUIRED 是可继续的中断态，终态 Task 不可重启、继续交互必须新建 Task 并复用 contextId。它对应 Kiana 的两个语义缺口：/agents 需要的 Agent Registry 描述面，以及 /work 需要的「终态不可重启、follow-up 复用上下文」的 Work 身份规则。
  - 参考证据：`reference_project/A2A/specification/a2a.proto:362`（AgentCard）、`:187`（Task 九态）；条目 how 另引 `docs/specification.md:442,:569,:1988` 与 `docs/topics/life-of-a-task.md:77`。证据等级 [source/规范]：仓库只有规范与文档，没有 server/client 实现和测试（条目 risks 明确）。
  - Kiana 证据：`crates/kiana-session/src/agent_definition/mod.rs:442-466` 的 `AgentDefinitionLoader` 已有 builtins/roots/flag_definitions；唯一非测试调用点是 `crates/kiana-session/src/agent_session/subagent.rs:218` 的 `with_default_roots`，但它只被 `spawn_named_subagent`/`spawn_named_subagent_with_work`/`spawn_named_subagent_with_work_in_background` 与 staged 生命周期调用（agent_session/work_stages.rs:86、agent_session/subagent.rs:243、:469、:486），这些入口在仓库内没有产品调用方（只有 tests/）；`add_flag_json`（mod.rs:498-512）只在测试调用，`--agents` 未接线；`crates/kiana-session/src/subagent/work.rs:233-273` 的 `WorkTerminal` 有 Success/Failed/Suspended/Cancelled/TimedOut/Skipped，但没有 INPUT_REQUIRED/AUTH_REQUIRED，也没有 ListTasks/GetTask 类产品 API。
  - 反证 / 前提：【ADR 冲突/需先修订】A2A wire protocol 被 ADR 明确排除（docs/adr/work-orchestration.md:58-59），若采纳 HTTP/JSON-RPC/ProtoJSON 需先推翻/修订 ADR。条目 relevance=low，且规范仓库没有实现/测试，不能给出运行时行为证据；AgentCard 的公网 well-known/registry 发现与 Kiana 本地单进程、冻结 wire 的安全面冲突。只能借「能力清单 + contextId 分组 + 终态不可重启」的内部词汇，不能引入第二套协议或第二套 Task 存储。
  - 下一步问题：内部 Agent Registry 能否只借用 AgentCard 的 skills/capabilities 描述与 Task 的 contextId 分组，用现有 `AgentDefinition` 字段生成，而不引入任何 A2A 传输或线格式？
- **`ag2-classic`**（仓库）：GroupToolExecutor 把工具返回值 `ReplyResult(message, target, context_variables)` 转成 `next_target`，由 TransitionTarget 驱动下一轮发言者；这提供了一个「task/handoff 工具在结果里表达后继目标」的具体形状。对照 Kiana：`WorkResult` 只有 terminal/usage/acceptance/evidence 等字段，没有 target/next，WorkGraph 只是只读投影、不调度。
  - 参考证据：`reference_project/ag2-classic/autogen/agentchat/group/group_tool_executor.py:346`（ReplyResult→next_target）；`.../agentchat/groupchat.py:1299,:676,:797,:701,:403`；`.../agentchat/group/targets/transition_target.py:39`。证据等级 [source]；条目 relevance=low。
  - Kiana 证据：`crates/kiana-session/src/subagent/work.rs:419-447` 的 `WorkResult` 字段无 target/next；`crates/kiana-session/src/subagent/work_graph.rs:1-14` 明确没有调度器、图只投影 runnable；`crates/kiana-session/src/subagent/work.rs:233-273` 的终态没有「转交」变体。
  - 反证 / 前提：【ADR 冲突/需先修订】ag2-classic 已进入只接收安全/关键 bug 的维护模式（条目 risks），且 Python 线程模型与 Kiana 单线程 LocalSet 相反；ADR 的 skip 列表明确包含 AG2 Network/Classic（docs/adr/work-orchestration.md:640），Dynamic 编排与模型可见 task 工具也在首期出界（:58-59），采纳需先推翻/修订 ADR。ReplyResult 是 AG2 自有 wire 形状，不能复制；只可借「结果携带后继身份」这一语义，并保持 WorkResult 的 tagged union 与 kiana-json 编码。
  - 下一步问题：在不引入调度器的前提下，WorkResult 是否需要（以及以什么 tagged union）表达「下一 Work/目标」，还是应由宿主读取 WorkGraph 自行决定？

**证据缺口**：索引条目中没有覆盖「Kiana 式 CLI 对话入口 + 从 AgentDefinition 生成 Agent Registry + 模型可见 task 工具」的一体化机制：A2A 是 spec-only 且只给发现/生命周期词汇；harness-sdk 只给装配与工具名查重；ag2-classic 只给控制流转移。AutoGPT 因 WorkRequest 凭据/工具收窄与 ADR/代码不变量冲突已列入 rejected。ClaudeCode 的 CLI/REPL/headless/SDK 入口是已索引的对话入口来源，但该条目无许可证、无测试，只能行为研究，且 Kiana CLI 由 TS 参照实现定义，故未列为候选。`--agents` 接线、/agents 列表、task 工具 schema 与默认关闭策略仍需 Kiana 自己设计，并先解决 ADR 的模型可见工具决策。

### W-04 结果验证门禁与独立 Reviewer

- **`SWE-bench`**（仓库）：按 log_parser 把测试日志解析成测试 id→状态；F2P 全通过且 P2P 全保持才 RESOLVED_FULL，F2P 部分通过且 P2P 全保持才是 PARTIAL；skipped 对 F2P 算失败；反作弊要求无解析结果时必须匹配 SUITE_RAN 证据且计数非零。它直接对应 Kiana 的 bug：RequirePassed 只把 `AcceptanceStatus::Failed` 改写为 Failed，`Unverified` 会静默通过；SWE-bench 的口径是「没有可解析证据 = 未解决」，而不是通过。
  - 参考证据：`reference_project/SWE-bench/swebench/harness/grading.py:309`（F2P/P2P）、`:85-110`（skipped）、`:31-50,:155-164`（SUITE_RAN 反作弊）；`swebench/harness/utils.py:222`（TestSpec）。证据等级 [source]。
  - Kiana 证据：`crates/kiana-session/src/subagent/work.rs:462-466`（RequirePassed 仅在 `report.status == AcceptanceStatus::Failed` 时改写终态）；`crates/kiana-session/src/acceptance.rs:239-244`（空 criteria 或任一 leaf 未检查 → Unverified）；`:613-616`（有匹配执行但无可识别测试摘要 → leaf.checked=false）。
  - 反证 / 前提：【ADR 冲突/需先修订】SWE-bench 是 Python + Docker + HuggingFace datasets 栈，50 余个仓库专用 log parser，直接移植会形成第二套容器编排与解析器债务；Kiana 的 native suite 只有单条 testCommand 退出码，没有 F2P/P2P 与补丁应用。SWE-bench full 数据集许可证未声明（ADR 只确认 Multilingual 为 MIT），任何分发只能用 Multilingual。该条目不解决独立 reviewer，只解决门禁证据；接入需先确认 kiana-evals 是否允许新增非 Vitest 评测产物。 改变 RequirePassed 语义必须同时提供显式 AllowUnverified 保留旧语义（ADR-009 已接受“收紧 + 新增 AllowUnverified 兼容旧宿主”），或标为行为变更并先修订 ADR；补旧 Work JSON/宿主兼容测试。
  - 下一步问题：RequirePassed 是否应把 Unverified 视为失败，并要求「有可解析执行证据 + 计数非零」才允许 Passed；Kiana 现有 ExecutionRecord 是否足以支撑这一口径？
- **`SWE-agent`**（仓库）：RetryAgent 在提交后由 ScoreRetryLoop 让 reviewer 模型给提交打分并按 accept_score 决定重试，或由 ChooserRetryLoop 在全部提交中选最优，最终轨迹记录 attempts 与 best_attempt_idx。这是「执行者与评审者分离」的具体实现，对应 Kiana 没有 reviewer/chooser/best-of-n/retry_loop，仅有确定性的 stage review.json 门禁。
  - 参考证据：`reference_project/SWE-agent/sweagent/agent/agents.py:321,:325`；`sweagent/agent/reviewer.py:559,:499`。证据等级 [source]（条目未运行测试）。
  - Kiana 证据：在 `crates/kiana-agent-core/src` 与 `crates/kiana-session/src` 检索 reviewer/chooser/best-of-n/retry_loop 无功能性实现（仅注释/测试字样）；`crates/kiana-session/src/subagent/stages.rs:10` 与 `:187-211` 只有确定性的 review.json 缺失/非法/陈旧 reject，没有独立评审模型或 chooser。
  - 反证 / 前提：【ADR 冲突/需先修订】SWE-agent 已被 mini-SWE-agent 取代（条目 risks），reviewer/chooser 是模型判断，带来额外成本与非确定性；ADR 的验收原则是「最终状态断言、禁止 LLM judge」（docs/adr/work-orchestration.md:616），把 reviewer 当默认 gate 需先修订 ADR。其重试前 `env.hard_reset()` 会重跑环境，和 Kiana「不自动重放有副作用工具」冲突；reviewer 只能作为 advisory 或补充证据，不能替代确定性 acceptance。
  - 下一步问题：独立 Reviewer 应作为 advisory 评分（不改变 Work 终态）还是 gate；若要成为 gate，如何与 ADR 的「禁止 LLM judge、以最终状态断言为准」共存？
- **`arXiv-2406.12045`**（论文）：τ-bench 的 pass^k = E_task[C(c,k)/C(n,k)]，要求同一任务 k 次 i.i.d. trial 全部成功；评测只比对 episode 结束时的数据库状态与 ground-truth 终态，不比对轨迹。它只适用于 kiana-evals 的可靠性报告：Kiana Work 是单次 run，WorkResult 一次落定（work.rs:419-447），k trials 需要新的多 run 聚合/重试容器（第二套状态机）；Work 级 RequirePassed 只能收紧 Unverified fail-closed，不能直接采用 pass^k。其“终态而非轨迹”的门禁设计仍可支持 RequirePassed 的证据口径。
  - 参考证据：条目 key_mechanisms：「pass^k 可靠性指标」`§3 p.4（无编号公式）`；「唯一终态任务标注与 rule-based reward」`§3 p.4；§4 Stage III p.5；Figure 2(d) p.4`。证据等级 [source/论文文本]；本地只有 PDF 与 arXiv 源包，没有官方代码仓库。
  - Kiana 证据：`crates/kiana-session/src/subagent/work.rs:113-120`（默认 ReportOnly）；`:462-466`（RequirePassed 只处理 Failed）；`crates/kiana-evals/src/native.rs:1,:39,:841`（native suite 用确定性 mock 轨迹、model 固定为 mock），因此同一任务重复 trial 不会产生论文意义上的随机性，pass^k 会退化为 pass@1。
  - 反证 / 前提：τ-bench 没有 coding/repo 任务，两个合成客服域与 gpt-4 时代结论不能外推到 Kiana；rule-based reward 作者自认是成功必要非充分条件，会漏 policy 违规；pass^k 需要真实模型采样与多次 trial，成本和方差都未在 Kiana 验证。论文只有 v1 preprint，本地无代码仓库。ADR 只采纳 pass^k/终态断言协议（docs/adr/work-orchestration.md:616），不采纳其 POMDP 运行时与客服域数据。
  - 下一步问题：pass^k 是否只用于 kiana-evals 报告可靠性（ADR:616 的落点），而 Work 级 RequirePassed 仅收紧 Unverified fail-closed？若要 k-trial Work，先单独立项修订 ADR。
- **`Guardrails`**（仓库）：rail action 抛异常时统一转成 BLOCK + failed=true，`RailOutcome.failure` 保留「rail 自己坏了」与「内容被拒」的区别；带上游 HTTP status 的 provider 错误重新抛出，避免把故障伪装成拒绝。它给「Unverified / 判定器自身错误」提供了一个 fail-closed 三态模型：allow / block / failure，且 failure 不能被当作 allow。
  - 参考证据：`reference_project/Guardrails/nemoguardrails/actions/rail_outcome.py:149`；`.../guardrails/rail_guard.py:98`；`.../guardrails/tool_rail_action.py:67`；`.../guardrails/compiled_rail.py:234`。证据等级 [source]。
  - Kiana 证据：`crates/kiana-session/src/subagent/work.rs:113-120` 与 `:462-466`（Work 级只有 ReportOnly/RequirePassed，Unverified 放行）；`crates/kiana-session/src/acceptance.rs:112-118、:234-244`（AcceptanceReport 同时保留 leaves 与 unchecked：空 criteria 时两者皆空，有不可判定 leaf 时 unchecked 非空，报告层已能区分）；`crates/kiana-session/src/agent_session/work_stages.rs:385-406`（stage 级 exit criteria 已把 Unverified 判失败，Work 级未统一）；缺的是 Work 级 fail-closed 与 typed evaluator-error（目前只有字符串 detail）。
  - 反证 / 前提：【ADR 冲突/需先修订】Guardrails 是输入/输出/工具调用的护栏，不是任务结果验收；其 Python/Colang 运行时、hooks server 与 Kiana 的 `kiana-hooks` 外部命令模型不同，不能整体移植，也不能新增第二套 rail runtime。这里只能借三态与 fail-closed 语义，且必须把「判定器错误」与「判定失败」分开记录，否则会重演 Guardrails 试图避免的伪装。 Work 级 Unverified fail-closed 会改变现有 RequirePassed 默认行为；ADR-009 要求可加性/opt-in，需同时提供显式 AllowUnverified 或先修订 ADR，并补旧宿主兼容测试。
  - 下一步问题：把 AcceptanceStatus 映射为 gate 的 allow/deny/error 时，Unverified 与判定器自身错误是否都应 fail closed，并且错误原因要与「criterion 判定失败」分开记录？

**证据缺口**：索引里有确定性评分器（SWE-bench、τ-bench）与独立 reviewer（SWE-agent），但没有条目同时覆盖「独立 reviewer 复核 + 确定性证据门禁 + Unverified fail-closed」的组合。更关键的是 Kiana 内部已不一致：stage 级 exit criteria 把 Unverified 判失败（agent_session/work_stages.rs:385-406），Work 级 RequirePassed 却放行（work.rs:462-466）；ADR-009 已接受“收紧 + 新增 AllowUnverified 兼容旧宿主”。报告层已能区分空 criteria（leaves/unchecked 皆空）与不可判定 leaf（unchecked 非空），缺的是 Work 级 fail-closed 与 typed evaluator-error。应先在两者间统一口径并保证兼容，再决定是否需要参考 reviewer。

### W-06 用户可恢复/切换：/work、/agents、会话切换

- **`A2A`**（仓库）：A2A 的 Task 有 contextId 分组与 GetTask/ListTasks/SubscribeToTask 语义；终态 Task 不可重启，继续交互必须新建 Task 并复用 contextId。Kiana 的跨会话读模型已存在：WorkGraphView 有 for_session/all_sessions（work_graph.rs:377-385），AgentSession::work_graph_set_view 已暴露跨会话集合视图（agent_session/recovery_api.rs:238-247）；真正缺口是 RPC/TUI 入口与 fork 继承规则，以及 Work 终态后的“同一 context 下新建 Work”对外语义。AgentCard 则给 /agents 一个能力清单/发现的描述面。
  - 参考证据：`reference_project/A2A/specification/a2a.proto:19-131`（A2AService；GetTask:45、ListTasks:55、SubscribeToTask:76）、`:362`（AgentCard）、`:187`（Task）；`docs/specification.md:442,:569,:1988`；`docs/topics/life-of-a-task.md:77`。证据等级 [source/规范]：仅规范与文档，无实现/测试。
  - Kiana 证据：`crates/kiana-core/src/slash_commands.rs:108-156` 的 24 个内置命令含 /tree、/fork、/clone、/resume、/new，但没有 /work、/agents；`crates/kiana-session/src/panel_commands.rs:72-87` 只有 /permissions 与 /tasks（背景任务）；`crates/kiana-rpc-print/src/rpc_types.rs:198-230` 的 RPC 命令有 fork/clone/new_session/switch_session，但没有 work/agents 命令；`crates/kiana-session/src/subagent/work_graph.rs:377-385` 已有 for_session/all_sessions；`crates/kiana-session/src/agent_session/recovery_api.rs:238-247` 的 work_graph_set_view 暴露跨会话视图；fork_from 见 `crates/kiana-session-core/src/session_manager.rs:4773-4812`，SessionHeader.parent_session 见 :842；WorkRecord 只按 parent_session_id 过滤（work_store.rs:397,:1122）。
  - 反证 / 前提：【ADR 冲突/需先修订】A2A wire protocol 与公共 AgentCard 发现被 ADR 排除（docs/adr/work-orchestration.md:58-59），采纳需先推翻/修订 ADR。条目 relevance=low，且规范仓库没有运行时实现和测试，不能作为行为依据。contextId 分组若要落到 Kiana，必须复用现有 Work 账本与 parentSessionId，不能新增第二套 Task 存储或改冻结 RPC/JSONL；这也意味着该参考只能提供词汇，不提供产品入口实现。
  - 下一步问题：能否在不引入 A2A 传输的前提下，用 contextId 的纯内部类比把 fork 后的多个 Session 归到同一 Work 上下文，并提供只读 ListTasks/GetTask 供 TUI/RPC 使用？
- **`CopilotKit`**（仓库）：InMemoryAgentRunner.connect() 先回放所有 historic run 的 compact 事件并按 messageId 去重，再把当前活跃 run 的 ReplaySubject 桥接给连接；run 结束用 finalizeRunEvents 补齐终态并按 runId 归属归档。它对应「会话切换/重连时历史事件与活跃事件如何不重不漏」；条目 worth_studying 明确建议用它在会话切换、断线重连、subagent 事件混流三种场景审计 Kiana 的 event_feed。
  - 参考证据：`reference_project/CopilotKit/packages/runtime/src/v2/runtime/runner/agent-runner.ts:208`；`.../runner/in-memory.ts:809,:968,:1114,:1182,:476`；测试 `in-memory-runner.test.ts:274,:541`（来自条目 worth_studying）。证据等级 [source]。
  - Kiana 证据：`crates/kiana-rpc-print/src/event_feed.rs:16-24`（durable replay + since 语义）、`:269-304`（append-only log 恢复）、`:545-569`（SeqCursor 连续段/ahead-set）；`crates/kiana-rpc-print/src/rpc_mode.rs:1586-1605` 的 switch_session 会 rebind_session，但 `event_feed` 只有全局 seq，没有 thread/run 维度。
  - 反证 / 前提：【ADR 冲突/需先修订】AG-UI 协议、React/Angular/Vue 前端与共享状态复制不能移植；Kiana 的 RPC/JSONL wire 是冻结契约，引入第二套协议或改 wire 需先修订保真规格。ADR 的 skip 列表明确包含 CopilotKit（docs/adr/work-orchestration.md:640），采纳其机制需先推翻/修订 ADR。event_feed 已有 durable replay 与 SeqCursor，不能重复造回放层；只研究会话切换时 thread/run 维度的去重是否需要补，且优先在现有 seq 上做。
  - 下一步问题：会话切换/重连时，Kiana EventFeed 的全局 seq + since 补放是否会跨 thread/run 串流或重复；是否需要 thread/run 维度的 messageId 去重而不改 wire？

**证据缺口**：没有任何索引条目把 Work 身份与 session fork/switch 绑定：A2A 只给 contextId/ListTasks 词汇且 wire 被 ADR 排除，CopilotKit 只给事件回放/保留去重且被 ADR skip；两者都不能回答「fork 出的新 session 应继承哪些 Work 记录、/work 如何列出并切换」。Kiana 的 WorkGraphView 已有 for_session/all_sessions 与 work_graph_set_view 跨会话读模型（work_graph.rs:377-385；agent_session/recovery_api.rs:238-247），真正缺口是 RPC/TUI 入口与 fork 继承规则。`fork_from` 创建新 session id（session_manager.rs:4773-4812）而 WorkRecord 只按 parent_session_id 过滤（work_store.rs:397,:1122），这一身份断裂仍是 Kiana 特有设计缺口，候选只提供相邻原语，不构成可直接采纳的方案。

### D-05 evals 真实模型/Docker 评测

- **`inspect_ai`**（仓库）：Task/Solver/Scorer 把 dataset、setup、solver、cleanup、scorer、sandbox、checkpoint 组合成评测单元；样本 checkpoint 在 turn/token/time 触发点落盘，`resolve_resume_checkpoint` 区分 `resume`（agent loop 未完成）与 `resume_for_scoring`（agent 已完成、只重算评分）。Kiana-evals 已有 `--replay` 只读 results.json 重算 summary、`--dry-run` 在 fingerprint 相同时零模型调用返回旧结果（native.rs:52-57、:142、:968-975、:1875-1878）；真正缺的是“不重跑 agent、只重跑测试评分”的 re-score 阶段，而不是一般性的运行/评分拆分。
  - 参考证据：`reference_project/inspect_ai/src/inspect_ai/solver/_chain.py:95`；`solver/_task_state.py:134`；`_eval/task/generate.py:11`；`solver/_plan.py:96`；`util/_checkpoint/_layout/sample_checkpoints_dir.py:138`；`util/_checkpoint/resume.py:22`；`util/_checkpoint/checkpointer.py:34,:72,:105`；`_eval/task/run.py:2848`。证据等级 [source]。
  - Kiana 证据：`crates/kiana-evals/src/lib.rs:24-26`（只有本 crate 的二进制与集成测试，仓库内没有其它 crate 依赖 kiana-evals）；`crates/kiana-evals/src/harness.rs:34-38`（进程内真实 agent harness 只被集成测试调用，cli/docker 不调用）；`crates/kiana-evals/src/docker.rs:96-103,:127`（Docker build context 必须是 TS monorepo，Rust workspace 不是）；`crates/kiana-evals/Cargo.toml:47-49`（独立 [[bin]]）；native replay/dry-run 见 `native.rs:52-57、:142、:968-975、:1875-1878`。
  - 反证 / 前提：引入 Task/Solver/Scorer 会形成第二套评测运行时，并改变 kiana-evals 的字节稳定产物契约（lib.rs:1-20 明确字节稳定是硬约束）；restic 快照、sandbox host egress、anyio 并发模型不能移植。只可借「评分作为独立可恢复阶段」与 checkpoint 提交点语义，不能替换现有 cli/docker/report 链路；该条目不解决真实模型/Docker 的执行环境，只解决评分阶段拆分。
  - 下一步问题：kiana-evals 能否在现有 --replay/--dry-run 之上增加“只重跑测试评分、不重跑 agent”的阶段，复用 results.json/artifacts 而不引入第二套 Task/Solver 运行时？
- **`SWE-bench`**（仓库）：Docker harness 把模型 patch 应用到 base commit，按 TestSpec 运行 F2P/P2P，解析日志并给每个 instance 保存 run_instance.log、patch.diff、eval.sh、test_output.txt、report.json；基础设施故障与评测失败分档。它对应 Kiana-evals 的 Docker 路线缺口：当前已有 per-task artifact 目录（.eval/<runId>/tasks/<sha256>/，docker.rs:980-1006；cli.rs:829-864）与 vitest.json/会话快照，缺的是 patch 应用、测试日志解析与基础设施失败分档。
  - 参考证据：`reference_project/SWE-bench/swebench/harness/utils.py:222`（TestSpec）；`harness/grading.py:309`（F2P/P2P）；`harness/run_evaluation.py:301`（补丁应用降级链）、`:254`（运行产物路径）。证据等级 [source]。
  - Kiana 证据：`crates/kiana-evals/src/docker.rs:96-103,:127`（必须指向 TS monorepo，Rust workspace 不能作为 build context）、`:980-1006`（per-task artifact 目录）；`crates/kiana-evals/src/cli.rs:829-864`（产物落盘）；`crates/kiana-evals/src/lib.rs:58-60,:73-75`（缺失 vitest.json 只记 errored 观测，基础设施失败才中止）；`crates/kiana-evals/src/native.rs:1,:39,:841`（native suite 只有单条 testCommand 与 mock 模型）。
  - 反证 / 前提：Python + Docker daemon + HuggingFace datasets 栈不能成为依赖；50 余个仓库专用 log parser 是维护债务；SWE-bench full 数据集许可证未声明（ADR 只确认 Multilingual 为 MIT），任何分发只能用 Multilingual；直接接入会与 kiana-evals 的 TS 字节稳定产物重复。只借 TestSpec/F2P/P2P/产物归档的语义，且需要先确认 Kiana-evals 是否允许新增非 Vitest 的评测产物与报告字段。
  - 下一步问题：kiana-evals 的 Docker 路线能否先接入补丁应用 + 测试日志解析 + 基础设施失败分档，而不替换现有 Vitest 字节稳定产物与报告格式？
- **`arXiv-2406.12045`**（论文）：τ-bench 的 pass^k 需要同一任务 k 次 i.i.d. trial 全部成功；评测只比对 episode 结束时的数据库终态与 ground-truth，不比对轨迹。它对应 D-05 的核心：native suite 用确定性 mock 轨迹时 pass^k 与 pass@1 相同，只有接入真实模型采样才能测量可靠性。
  - 参考证据：条目 key_mechanisms：「pass^k 可靠性指标」`§3 p.4（无编号公式）`；「唯一终态任务标注与 rule-based reward」`§3 p.4；§4 Stage III p.5；Figure 2(d) p.4`。证据等级 [source/论文文本]；本地无代码仓库。
  - Kiana 证据：`crates/kiana-evals/src/native.rs:1,:39,:841`（确定性 mock 轨迹、model 固定 mock）；`crates/kiana-evals/src/lib.rs:24-26`（kiana-evals 没有反向依赖、未接入主链）；`crates/kiana-evals/src/docker.rs:96-103`（Docker 路线依赖 TS monorepo 的真实 vitest 运行时）。
  - 反证 / 前提：τ-bench 无 coding 任务，两个合成客服域与 gpt-4 时代结论外推到 Kiana 属 inference；rule-based reward 不是完整 oracle；pass^k 需要真实采样、多次 trial 与成本预算；论文只有 v1 preprint 且无官方代码仓库。ADR 只采纳评测协议（docs/adr/work-orchestration.md:616），不采纳 POMDP 运行时、客服域数据与用户模拟器进入产品路径。
  - 下一步问题：在 kiana-evals 引入真实模型采样后，pass^k 与 pass@1 的差异是否足以证明可靠性指标值得接入主链，还是应先在测试/报告层并行输出？
- **`OSWorld`**（仓库）：run_single_example 把异常写入 error.json：未生成 result.txt 时 status=error、retryable=true 且不计分；已评分后清理失败则 status=cleanup_error、retryable=false 并保留原 result.txt；show_result 把「有 error.json 且无 result.txt」计为 unscored errors 并从成功率分母排除；重跑前 archive_incomplete_attempt 把旧 artifacts 移入 attempts/<attempt-*>，避免覆盖崩溃现场。它对应 kiana-evals 断点续跑时「native suite 的 Error 被计入 pass@1 分母、基础设施/评测错误不能当 0 分、未完成 attempt 要保留证据」的缺口；report 层已有 unscored/blocked_pairs，不应再加第二套状态。
  - 参考证据：`reference_project/OSWorld/lib_run_errors.py:26,:32,:63`；`run.py:250`；`show_result.py:79`；测试 `tests/test_record_example_error.py:60,:124`。证据等级 [source]，测试为 [test] 佐证。
  - Kiana 证据：`crates/kiana-evals/src/native.rs:700-704,:873-877`（pass_at_1 分母包含 TrialStatus::Error）；`crates/kiana-evals/src/report.rs:1720-1741、:2162-2172`（EvalOutcome::Unscored）；`report.rs:28-29、:2864-2880`（errored 观测进入 blocked_pairs、不作为 0 分参与成对统计）；`crates/kiana-evals/src/native.rs:1,:39`（native suite 用 results.json 断点续跑、确定性 mock）。
  - 反证 / 前提：【ADR 冲突/需先修订】OSWorld 是 GUI computer-use 基准，VM/桌面/截图/a11y/pyautogui 动作空间不能移植；其 multiprocessing + 云 provider 并行评测与 Kiana 单线程 LocalSet 冲突；ADR 明确把 OSWorld 列为 skip（docs/adr/work-orchestration.md:640），若采纳其运行时需先推翻/修订 ADR。只可借「error.json + attempts 归档 + unscored 分母」的评测账务语义，且要先确认 kiana-evals 的 report.json 字段是否允许新增。 report.json 是字节稳定产物，新增 retryable/attempts 字段或改变 native pass@1 分母需先修订 kiana-evals 产物契约。
  - 下一步问题：kiana-evals 是否应在现有 results.json/observations.jsonl 旁增加「未评分、可重试」状态与 attempts 归档，使基础设施失败不计入 pass@1 分母且崩溃现场不被覆盖？

**证据缺口**：没有条目提供可直接接入 kiana-evals 的 Rust 路径：SWE-bench/inspect_ai/OSWorld 都是 Python 评测运行时，τ-bench 无论文代码；可迁移的是评分阶段拆分、基础设施失败分档、F2P/P2P 证据门禁与 pass^k 指标，而不是运行时。kiana-evals 当前没有反向依赖、harness 仅测试调用、Docker 路线必须依赖外部 TS monorepo；report 层已有 EvalOutcome::Unscored/blocked_pairs，真正被当 0 分的是 native suite 的 TrialStatus::Error 进入 pass@1 分母，且缺 retryable/attempts 归档。因此「真实模型/Docker 接入主链」仍需 Kiana 自己决定入口与产物契约。

### I-05 daemon 事件契约与事件持久化：typed kind、精确 channel、kiana-json、restore/seq、dispose

- **`OpenHands`**（仓库）：OpenHands 的 session_socket_envelope 把事件分成 durable / transient / progress 三类：durable 帧携带持久 seq，流式 delta 的 transient 帧不带 seq；item_started.item_id 约定为将来 durable 事件的 id，durable 到达时流式槽自动退役；重连以 after_seq 续传，并用'最高连续 seq + ahead-set'的 gap-aware cursor 与 sync.through_seq 判断 history 是否 ready。Kiana 当前 Volatile 事件仍先取并递增全局 seq，却只把 Durable 追加到 JSONL（event_feed.rs:363,381,382-390），重启时 restore 只按日志最大 seq 续号（event_feed.rs:345）。若崩溃前最后几条是 volatile（心跳每 15s 一条、每连接各自发布，daemon.rs:245；event_feed.rs:404-411），客户端记下这些 seq 后重连，重启后的 durable 事件会复用同一 seq，按 since 过滤时被跳过或被客户端当作重复。OpenHands 的 transient 无 seq + durable id 退役 + gap/through_seq 正是这个缺陷的机制级对照。
  - 参考证据：条目 core_mechanisms[0]『session_socket_envelope: durable / transient / progress 分帧』，level=source，evidence: reference_project/OpenHands/src/types/agent-server/session-frames.ts:3-11,15-19,22-26,29-32,34-43,46-63; reference_project/OpenHands/src/contexts/conversation-websocket-context.tsx:199-260。条目 core_mechanisms[1]『gap-aware resume cursor 与 REST/WS history barrier』，level=source，evidence: reference_project/OpenHands/src/utils/session-seq-cursor.ts:1-24,26-63; conversation-websocket-context.tsx:746-800,176-197,1270-1285; reference_project/OpenHands/src/hooks/use-websocket.ts:26-28,126-149。条目 worth_studying 第 1 条直接点名临时流式槽身份约定，第 2 条点名 REST 预载 afterSeq 与 through_seq readiness。
  - Kiana 证据：crates/kiana-rpc-print/src/event_feed.rs:59-64（EventChannel::Volatile/Durable）；:363（所有事件先取 next_seq）；:381（统一递增）；:382-390（只有 Durable 追加日志，Volatile 不落盘）；:345（restore 仅按日志中的 seq 取 max+1）；:428（server.connected 的 id 取 next_seq-1，可能是 volatile seq）；:545-600（SeqCursor 已实现，但 crate 内除本模块外无调用点）；:776-811（测试只覆盖 volatile 在 durable 之前，未覆盖 volatile 位于最后一条 durable 之后）；crates/kiana-rpc-print/src/daemon.rs:207-211,263-274（两个入口只读 ?since=，subscribe 的 gap 被丢弃）；event_feed.rs:444-471（since=None 时完全跳过 durable replay）；daemon.rs:17（文档自认 gap 不在帧格式暴露）。
  - 反证 / 前提：【ADR 冲突/需先修订】条目 relevance=low，快照是 React/Electron Agent Canvas，agent 运行时在外部 software-agent-sdk，会话帧只是服务端协议的本地镜像（session-frames.ts:3-9），不能把客户端 UI/store 当协议规范；服务端协议本身不在快照内。Kiana 已有 SeqCursor 且 MAX_AHEAD=1024，看似同源，直接照搬前必须证明与现有 Volatile/Durable 语义兼容。让 transient 事件无 seq 会改变现有 SSE id/Last-Event-ID 行为，属于 wire 契约变更，需要版本化/客户端兼容评估。若借机引入 thread/run store 或第二套事件持久层，会与 docs/adr/durable.md 的'唯一调度与事务底座、不新增队列'冲突，需先推翻/修订 ADR；本候选只需协议层不变量。
  - 下一步问题：在保留现有 SSE/WS 帧格式的前提下，能否让 Volatile 事件不分配全局 seq（或显式维护 durable 水位），让 ?since= 与标准 EventSource 的 Last-Event-ID 走同一 gap-aware 路径，使断线重连既不漏投也不跳过重启后的 durable 事件？
- **`CopilotKit`**（仓库）：CopilotKit 的 per-thread event store 在 run 结束时用 finalizeRunEvents 补齐终态事件并按 runId 归属归档到 historicRuns；connect 时先回放所有 historic run 的 compact 事件并按 messageId 去重，再把当前活跃 run 的流桥接给连接；LRU/字节上限驱逐时跳过 running 或 stopRequested 的线程。Kiana 的 EventFeed 已在同一 feed 锁内先 replay 再注册 live（event_feed.rs:416-481），且有 latest_page→WS since 不重复的 handoff 测试（:689-711）与 agent_end/agent_settled durable 终态（agent_session/types.rs:158-171）；真正缺口是日志保留/轮转、through_seq/完整性水位、跨陈旧游标的 messageId 级幂等，以及 latest_page 只给最新一页（:484-498）且无终态/完整性标记。可对照的是 retention + integrity watermark + dedupe 这组不变量，而不是其前端 runtime。
  - 参考证据：条目 core_mechanisms[0]『Per-thread run event store + reconnect replay』，level=source，evidence: reference_project/CopilotKit/packages/runtime/src/v2/runtime/runner/agent-runner.ts:208; packages/runtime/src/v2/runtime/runner/in-memory.ts:809,:968,:1114,:1182,:476。条目 worth_studying 第 1 条明确建议审计 kiana-rpc-print::event_feed 的全局 seq 补放是否需要 thread/run 维度，并对照 connect 的'回放历史后桥接活跃 ReplaySubject、按 messageId 去重'。条目风险注明 AG-UI 的 compact/finalize 语义在外部依赖 @ag-ui/client，属调用点证据。
  - Kiana 证据：crates/kiana-rpc-print/src/event_feed.rs:244-247（单一 EventFeed，无 thread/run 维度）；:269-302（with_log/restore）；:416-481（subscribe：connected → replay → live，全程持锁）；:484-498（latest_page 只按 durable 环形缓冲尾部取页，无终态/完整性标记）；:689-711（latest_page_hands_off_to_ws_since_without_duplicates 测试）；:514-527（append 失败静默）；crates/kiana-session/src/agent_session/types.rs:158-171（agent_end/agent_settled durable 终态）；crates/kiana-coding-agent/src/app.rs:2693-2696（日志按 session_id 一份，进程内一个 feed）；crates/kiana-rpc-print/src/daemon.rs:203-211,263-274（每连接独立订阅，gap 被丢弃）。
  - 反证 / 前提：【ADR 冲突/需先修订】CopilotKit 的 ThreadStore/AgentRunner 是前端 runtime 抽象，条目明确提示与 Kiana 的 event_feed/execution.rs 重复风险高；在 Kiana 新建 ThreadStore/EventStore 会形成第二套会话/事件存储，与 docs/adr/durable.md 的'kiana-session 只保留前台会话、后台任务统一走 durable、不新增队列'冲突，需先推翻/修订 ADR，不能当作默认建议。In-memory store 的 LRU 驱逐会丢历史，不适用于 append-only JSONL；SQLite runner 的 owner/IDOR 语义也不应移植到本地单用户 daemon。AG-UI 的 compact/finalize 定义在外部 npm 包，快照只能看到调用点，证据不完整。
  - 下一步问题：在不引入第二套 ThreadStore/EventStore 的前提下，能否用现有 EventFeed 为每个 run 定义可验证的完整性水位（through_seq/终态标记）与保留策略，并证明跨陈旧游标、末页截断与进程崩溃三种情况下 messageId 级幂等不重不漏？
- **`langfuse`**（仓库）：Langfuse 的 append-only 事件表以 (projectId, conversationId, sequenceNumber) 为主键，sequence 在会话行锁下取 max+1 后与事件批量插入；append 事务先校验 run 仍为 RUNNING，或把终态 CAS 与事件写入合并，被围栏的 writer 返回 false 且不写事件；浏览器先在 RepeatableRead 事务里同时读 events 与 runs，取 eventCursor=max(sequenceNumber)，再按 sequenceNumber>cursor 轮询 tail，synthetic run 帧绝不越过它所框定的事件。Kiana 的 EventFeed 同样在 feed 锁内分配 seq 并追加 durable（event_feed.rs:363-390），但 append_log_line 的 open/write/sync_data 错误全部被吞（:514-527），内存 seq 已经前进；restore 只按日志最大 seq 恢复（:345），损坏/半行被静默跳过（:306-353）。可对照的是'seq 分配与持久化同临界区、写入者围栏、快照游标'三条不变量，用来定义 Kiana 的写失败边界和重连游标。
  - 参考证据：条目 core_mechanisms[1]『Append-only AG-UI event log + per-conversation sequence cursor』，level=source，evidence: reference_project/langfuse/packages/shared/src/in-app-agent/server/persistence.ts:154,223,265,426; packages/shared/prisma/schema.prisma:433,438; web/src/features/in-app-agent/server/backgroundRunService.ts:87-118（RepeatableRead 同读 events+runs、eventCursor=max）; web/src/features/in-app-agent/server/watch.ts:105,151; worker/src/features/in-app-agent/runtime/sandbox/service.ts:85。条目 core_mechanisms[0] 的 CAS claim/heartbeat/fencing（runLifecycle.ts:36,63,92,614; executeInAppAgentRun.ts:117）说明事件写入与 run 状态在同一事务边界。
  - Kiana 证据：crates/kiana-rpc-print/src/event_feed.rs:356-390（publish：持 feed 锁分配 seq、kiana-json 编码、durable 入队并 append）；:514-527（open/write/sync_data 全部忽略错误，函数无返回值）；:306-353（restore 跳过损坏/半行，无 gap/告警）；:345（restore 只按日志 max+1）；:363,:381（内存 seq 先递增，与日志是否成功无关）；crates/kiana-rpc-print/src/daemon.rs:160-176（REST 页用 serde_json 重新解析）；event_feed.rs:484-498（latest_page 无事务快照/水位概念）。
  - 反证 / 前提：【ADR 冲突/需先修订】条目的 related_kiana_modules 是 kiana-session/session-core/durable/permissions，不含本问题的 kiana-rpc-print/telemetry/chord/env，属于机制相关而非模块标签匹配，这是本候选的主要筛选风险。实现绑定 Postgres + BullMQ + 多 worker，Kiana 是单进程 LocalSet + append-only JSONL；条目风险明确指出，若复刻事件表/游标会与现有 append-only session tree、writer lease、recovery ordering 形成第二套顺序与所有权语义。只可提炼不变量，不能引入数据库/队列；若把事件日志迁入 kiana-durable，需先对齐/修订 docs/adr/durable.md 并证明不产生第二套事务语义。根 LICENSE 为 MIT，但 ee/ 等目录另有 Enterprise License，禁止移植。
  - 下一步问题：能否把 durable 事件的 seq 分配、JSONL 追加与失败上报收敛为一个可判定的事务边界（写失败则不前进或显式进入 degraded），并用'快照水位 + tail'游标验证重连不重不漏，而不引入新的存储后端？
- **`ag-ui`**（仓库）：AG-UI 用单一 schema 生成约 31 种 typed EventType；客户端 pipeline 先 CompatibilityBoundary，再 enforceEvents（未知类型丢弃并 warn、已知字段畸形致命），再 verifyEvents（校验 START/content/END 生命周期、终态后不得再发、RUN_FINISHED 时不得仍有未闭合实体）；conformance/streams 的每个 fixture 还要求写明能使其失败的一行 kill。Kiana 的原始 bug 正是把 JSON 对象首键名当事件类型（serde tag 让首键恒为 type），并用 .delta/.update 后缀匹配 snake_case 事件名，导致所有事件都变成 type/durable；工作树虽已改为读 serde tag 值并精确 match（app.rs:2699-2707, daemon.rs:439-447），但 type→channel 仍是手写 match，daemon 单测用 message.final 等合成名（daemon.rs:483,500），没有从 AgentSessionEvent 变体表派生的契约门禁。channel 是 Kiana 的协议策略，不能从 serde 变体机械推导；可迁移的是“变体集合穷举 + 生命周期断言 + 可失败 fixture”的测试组织。
  - 参考证据：条目 core_mechanisms[0]『运行级事件流与终态 outcome（含 interrupt/resume）』，level=source，evidence: reference_project/ag-ui/sdks/typescript/packages/core/src/generated/types.ts:9（EventType 共 31 种）。条目 core_mechanisms[2]『入站守门：兼容边界 + 强制校验 + 顺序验证』，level=source，evidence: packages/client/src/agent/agent.ts:399（pipeline 顺序与 verify 规则）。条目 core_mechanisms[3]『JSON Schema 单一来源 + 双客户端一致性 fixture』，level=test，evidence: reference_project/ag-ui/spec/harness/generator.test.ts:43。条目风险提醒 README 写 ~16 种而生成类型实为 31 种，且 client 的 verify 是 TS 实现、不是 schema 强制。
  - Kiana 证据：crates/kiana-rpc-print/src/json_event.rs:135-137（event_type_from_value 只读 serde tag 值）；crates/kiana-coding-agent/src/app.rs:2699-2707（raw serde_json::to_value + event_type_from_value + channel_for_event_type）；crates/kiana-rpc-print/src/daemon.rs:439-447（3 个 volatile 名字的精确 match，其余默认 durable）；daemon.rs:483,500（daemon 测试用 message.final 合成事件名）；crates/kiana-coding-agent/src/app.rs:2678-2680（run_daemon_mode 文档仍写流式 .delta/.update，与实现不一致）；crates/kiana-session/src/agent_session/types.rs:152-430（AgentSessionEvent 的 serde tag 与约 30 个变体，channel 表未由它派生）。
  - 反证 / 前提：AG-UI 的事件名、字段与版本协商不能替换 Kiana 冻结的 AgentSessionEvent/RpcCommand wire 契约（条目 not_transferable 明确）；共享 state snapshot/delta、Generative UI 与前端 reducer 都不需要。verify/enforce 是 client 侧 TS 实现而非服务端 schema 强制，'跨 SDK 一致'的证据只覆盖 TS/.NET；README 的 ~16 与生成 31 种不一致，引用必须固定 commit。可迁移的只是'单一类型来源 + 生命周期校验 + 可失败 fixture'的测试组织，Kiana 仍须保持 kiana-json 键序与现有 SSE/WS 帧不变；不需要新建 profile 类型或改动 ADR。
  - 下一步问题：能否从 AgentSessionEvent 的 serde 变体表派生合法的 type 集合，用手写 channel 分类表覆盖 volatile/durable 策略，并增加编译期/测试穷举断言每个变体恰好分类一次、未知类型被忽略、终态后拒绝、JSON 键序不变？
- **`opentelemetry-rust`**（仓库）：opentelemetry-rust 的 BatchSpanProcessor 用有界数据通道加控制通道，由后台 worker 按 scheduled_delay 批量导出，队列满时丢弃并计数；Provider 的 force_flush 汇总所有 processor，shutdown 幂等且 Drop 兜底。对 Kiana 可迁移的只是 telemetry exporter 的 flush/shutdown 结构：Kiana 的 EventFeed 在同步 emit 回调里持 feed 锁执行 append_log_line（open/write/sync_data），磁盘慢会阻塞 LocalSet（event_feed.rs:363-390,514-527），daemon 只在 ctrl_c 返回后 dispose（app.rs:841-846,2746），SIGTERM 不触发；OTLP exporter 的缓冲是无界 Vec、只在 flush 时 take（exporter.rs:302,347-355,442）。事件日志本身是协议状态，不能照搬 drop-on-full/best-effort；若做异步写，必须单写者 + 背压（或磁盘 spill）且不牺牲 DUR-01（RISKS.md:34 R-P2-02），引入持久队列需先修订 ADR。
  - 参考证据：条目 core_mechanisms[0]『有界队列 + 后台线程的批量导出（BatchSpanProcessor）』，level=source，evidence: reference_project/opentelemetry-rust/opentelemetry-sdk/src/trace/span_processor.rs:527-562,640-706,857-935。条目 core_mechanisms[1]『Provider 生命周期：幂等 shutdown、Drop 兜底与 noop 回退』，level=source，evidence: opentelemetry-sdk/src/trace/provider.rs:106-150,230-258,287-289。条目 core_mechanisms[3]『关键不变量的测试覆盖（队列/关停/限额/上下文）』，level=test，evidence: span_processor.rs:1805-1872,1933-1963。条目 worth_studying 明确点名 Kiana 只在 AgentSessionRuntime::dispose 时 flush_telemetry（agent_session_runtime.rs:567,1124），且 SessionTelemetry 每次从只追加 store 重新收集。
  - Kiana 证据：crates/kiana-rpc-print/src/event_feed.rs:363-390（feed 锁内 append；:388 调用 append_log_line）；:514-527（open/write/sync_data 全部忽略错误，无丢弃计数/告警）；crates/kiana-rpc-print/src/daemon.rs:203-211,238-246（SSE 循环由每个连接发布心跳）；crates/kiana-session/src/agent_session/core_init.rs:904-907（emit 同步调用监听器）；crates/kiana-coding-agent/src/app.rs:841-846（daemon 返回后才 dispose）；:2746（只监听 ctrl_c）；crates/kiana-session/src/agent_session_runtime.rs:1104-1126（dispose → flush_telemetry → session.dispose）；crates/kiana-session/src/agent_session/accessors.rs:51（flush_telemetry）；crates/kiana-telemetry/src/otel/exporter.rs:302,347-355,442（无界 Vec 缓冲，flush 时 take）；crates/kiana-agent-core/src/session_telemetry.rs:288,991-1016（logs Vec + flush 重新收集）。
  - 反证 / 前提：【ADR 冲突/需先修订（仅当引入持久队列/异步事件日志）】OTel 是诊断数据，条目明确允许有界队列、丢弃和 best-effort；daemon durable 事件是协议状态，不能照搬 drop-on-full 或 best-effort flush。专用 OS 线程 + std::sync::mpsc 与 Kiana 单线程 LocalSet/!Send 会话状态不完全兼容；EventFeed 本身 Send+Sync，但 seq 分配与写日志必须保持单点顺序。opentelemetry-rust 版本 0.33.1 且 README 标 Beta、快照为浅克隆；Kiana 的保真目标是现有 TS 语义，不能把 OTel 默认值/文案当参照。若为了异步 append 新增持久队列，会与 docs/adr/durable.md 的'不新增队列'冲突，需先修订 ADR；本候选只借有界交接与 shutdown 结构。
  - 下一步问题：telemetry exporter 层能否借鉴有界交接、批量 flush、幂等 shutdown 与丢弃计数；事件日志的 append/fsync 若移出回调，必须明确单写者与背压（或磁盘 spill）的无损边界，并证明事件顺序、kiana-json 字节与 DUR-01 不被牺牲？

**证据缺口**：源码复核结论：RISKS R-P1-05 所述三项在 HEAD 均成立——旧 app.rs:2687-2701 用 value.as_object().keys().next() 取首键名（serde tag 让首键恒为 type）；旧 daemon.rs:436-443 用 .delta/.update 后缀匹配 snake_case 事件名，所有事件落 durable；旧 app.rs:840-842 的 serve 分支直接 return，未 dispose。工作树已分别改为 event_type_from_value（app.rs:2699-2707）、精确 match（daemon.rs:439-447）、runtime.dispose（app.rs:841-846）。仍未覆盖、需后续工作包按上述候选机制逐项验证的缺口：1) Volatile 事件消耗全局 seq 但不落盘，重启按日志 max+1 续号（event_feed.rs:363,381,382-390,345），存在 seq 复用；2) handle_sse 只读 ?since=、不读 Last-Event-ID（daemon.rs:207-210）。需区分两类客户端：自定义客户端只传 ?since= 时，重连会从旧 since 重放，结果是重复/放大而非漏投；浏览器 EventSource 复用原 URL（含 ?since=）时同样从旧 since 重放；只有不带 since 的尾部连接因 since=None 完全跳过 replay（event_feed.rs:416,444-471）才会漏投。真正缺陷是未读取 Last-Event-ID，应读取它或把 since 设为必填并在文档中固定客户端契约；3) SubscribeOutcome.gap 被 SSE/WS 两个入口丢弃（daemon.rs:210-211,273-274），SeqCursor 无生产调用点；4) append_log_line 的 open/write/sync_data 错误全部静默（event_feed.rs:514-527），内存 seq 已前进，无 degraded/丢弃计数；5) append 在 feed 锁内、由同步 emit 调用（event_feed.rs:363-390；agent_session/core_init.rs:904-907），sync_data 阻塞 LocalSet；6) 这是设计问题而非已证缺陷：daemon 用 serde_json::to_value(event) 直接发布、绕过 to_json_event/reorder_wire_keys（app.rs:2699 对 json_event.rs:153-179,270-273），message_update 形状与键序和 print/RPC 是否应一致，需先定义 daemon wire 契约/daemon_contract.rs 的期望投影；若要求兼容，补 message_update 字节 parity 测试；7) 没有 I-05 计划中的 daemon_contract.rs，daemon.rs:483,500 用 message.final 合成名而非真实 AgentSessionEvent 变体；8) 日志无保留/轮转，durable 环形缓冲 4096（event_feed.rs:46,280-302）；9) 仅 ctrl_c 触发 dispose，SIGTERM 仍跳过 dispose/telemetry flush（app.rs:2746）。kiana-chord 的 Subscribable 取消函数（declare.rs:35-44）与 daemon Subscription 的 Drop/close 是两套订阅语义，kiana-env 帧的 EVENT/CANCEL（frame.rs:41-43）也没有对应候选；kiana-env-client 命中的 nats.rs 等条目只覆盖断线/重连语义，不覆盖 frame EVENT/CANCEL，故未列入。A2UI（low，UI 协议）与 A2A（work-orchestration ADR 明确排除 A2A wire protocol）未列入。codex/ClaudeCode（JSONL 单写者与批量写）与 deer-flow（append 失败三分/隔离）是 gap 的旁证来源；其中 deer-flow 与 langfuse 的 append 失败语义重叠，未重复列为候选。

### 7.1 被反证否决的候选

- AutoGPT（W-01）：challenge high 成立且无法用源码反驳。其 why 把 AutoGPT child_envelope 的 tools allow-list 与 credential pins 当作 WorkRequest 缺口，而 WorkRequest 只按名字引用 AgentDefinition、不复制 profile 字段（work.rs:5,:136；work-orchestration ADR:70），tools/disallowed_tools 属 AgentDefinition profile 字段（agent_definition/mod.rs:270-272），且 WorkRequest 会快照进 WorkRecord.request（work_store.rs:387-405）；把 credential pins 持久化到 durable 文档是安全回归。调用级幂等 WorkId 亦与 i64 计数器身份模型冲突（work.rs:44；work_store.rs:1138）。保留其机制需先修订 work-orchestration/durable ADR，按规则删除。
- arXiv-2511.03690v2（W-02）：challenge high 成立且无法用源码反驳。why 的不变量 (2) 称 Kiana 缺少“压缩写入日志、请求时应用”，但 Kiana 已用 CompactionEntry（append-only JSONL）+ firstKeptEntryId + read-time projection 实现（session_manager.rs:3365-3419、3436-3475；agent_session/compaction.rs:669-751），该条目自身的 kiana_current_state 也承认一致；以该 why 支撑新增 CondensationEvent 会撞 frozen wire。按规则删除；其 typed internal/LLM-visible 边界仅作为 W-02 gap 的旁证保留，不列为候选。

### 7.2 共性残余风险

- 许可证/版权：候选涉及 Polyform Shield（AutoGPT，已拒）、BUSL-1.1（Restate）、专有 ee（mastra、DBOS enterprise、langfuse ee）、未声明数据集许可证（SWE-bench full，仅 Multilingual 确认 MIT）、无许可证（ClaudeCode）、archive 用途限制（letta）、三方版权/归属声明（oh-my-pi、deer-flow）。所有参考仅作机制研究，未复制代码；任何代码复用/分发前必须逐项复核许可证。
- 重复运行时/第二套持久化：多个候选建议引入队列、journal、event store、actor runtime、Processor 管线、Task/Solver/Reviewer 状态机或FS 快照，均与 ADR-001/durable“唯一调度与事务底座、不新增队列”、ADR-002 单写者 fail-closed 冲突；只能借不变量，不能新增第二套权威状态。带【ADR 冲突/需先修订】的候选均不得作为默认建议。
- 基准/性能外推：τ-bench 无 coding 任务且 pass^k 需真实多次采样；SWE-bench 的 Docker/log parser 栈与 full 数据集许可；OSWorld 为 GUI 基准；OpenHands 论文是产品经验报告非对照实验；ResourceBasedTuner 仅 FakeMIS 单测、TreeLedger 是软配额、oh-my-pi 前缀缓存收益属推断，均未在 Kiana 上 benchmark 或复现。
- 证据不足/漂移：参考快照多为浅克隆、alpha、重构期或退役 archive，行号与路径易漂移；challenge 已指出多处缩写或不存在路径（mastra 的 message-list/tool-call-step 子目录、gemini-cli policy 路径、langfuse web/worker 路径、A2A proto 行号等），本次仅按 challenge 给出的明确修正处理，其余路径使用前需回读 reference_project 并固定 commit。Kiana 侧证据基于当前工作树，可能与 HEAD 或后续提交不同。
- 行为保真/frozen wire：任何改变默认权限、RequirePassed、system prompt、事件类型/seq、daemon 投影或 request-context carrier 的提议都会改变 TS 保真字节/事件顺序；必须 opt-in、补 byte parity/faux provider 测试并先修订相应 ADR。
- 单线程 LocalSet/!Send：actor、多进程、SQLite/Postgres、OS 线程与 async runtime 方案不可直接移植；Kiana 侧实现必须保持 LocalSet 与 CancellationToken 语义。
- challenge 未完全消解：medium/low 级纠正多已收敛为表述与证据路径修正，但部分候选的 why/kiana_evidence 仍含推断或未重跑验证；I-02 的 cline、W-05 的 inspect_ai、W-01 的 ClaudeCode、I-05 的 codex/deer-flow 只作旁证/排除理由，未列为候选，覆盖可能仍不完整。

> 综合说明：合并 4 份映射（13 个问题、51 个候选）与 4 份 challenge（53 条 issue）。按规则只保留有证据且通过反证的候选：删除 2 个 high 且无法用源码反驳的候选——W-01 AutoGPT（WorkRequest 持久化 tools/credential pins 违反 profile 引用不变量且是安全回归）与 W-02 arXiv-2511.03690v2（why 的不变量 (2) 与 Kiana 既有 CompactionEntry/read-time projection 不符），均记入 rejected。其余 high/medium/low 反证以修正 gap、why、kiana_evidence、caution、research_question 的方式吸收；未新增任何候选。I-02 的 cline、W-05 的 inspect_ai、W-01 的 ClaudeCode、I-05 的 codex/deer-flow 只作为 gap 旁证或排除理由，未新增为候选。最终 13 个问题、49 个候选，每个问题 2–5 个；W-06 仅 2 个候选，保留 gap。所有与已接受 ADR 冲突的候选保留，并在 caution 前标注【ADR 冲突/需先修订】，不构成架构采纳决定。主要修正：I-02 gap 不再断言“无参考实现”，改为缺 parentId 树 + 产品级恢复 E2E；I-04 gap 把 request.context 忽略改为前向兼容问题，并记录 memory overlay 逐请求位置漂移与默认关闭；W-02 gap 删去 now_ms 改变 wire 的错误论据；W-05/W-01 gap 补排除理由；I-05 gap 区分 ?since= 客户端的重复与无 since 尾部连接的漏投，并把 serde_json::to_value 标为待定义 daemon wire 契约的设计问题。剩余证据缺口：I-01/I-02 崩溃/跨进程窗口未实测；I-03 默认越权面未量化；W-03 并发基线未测；W-02 前缀未逐字节验证；W-04 需 ADR-009 兼容方案；I-05 多项 daemon 契约未定义。

<a id="sec-8"></a>
## 8. 后续使用方式

本矩阵只回答“有哪些可研究的东西、证据在哪、可能与 Kiana 哪个模块有关、风险是什么”。按协议，下一步应是：

1. 为每个真实问题建立工作包，明确 Kiana 侧的源码证据与失败场景。
2. 每个工作包只选 2–5 项最相关参考，启动 Paper Analyst / Code Analyst / Critical Reviewer。
3. 形成 ADR（问题、备选方案、取舍、改动文件、验收测试、回滚方式），通过后才进入实现。
4. 实现后按真实入口验证（Context Engine 验证最终 Provider 请求；Multi-Agent 验证真实 WorkRequest/Worker/WorkResult；Recovery 验证崩溃窗口与重复副作用）。

**参考资料是工程决策的证据来源，不是增加复杂度的理由。**

