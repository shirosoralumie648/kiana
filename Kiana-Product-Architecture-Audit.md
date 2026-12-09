# Kiana 产品设计与客户端架构全面审计报告

> **审计基准日期**：2026-12-07  
> **审计对象**：`/home/ctyun/code/kiana` 仓库当前工作树（基于 `HEAD = f2831ea` 及工作树中尚未提交的 Phase IV / M0 / AF / U0–U3 / REL 全部最新源码改动；排除 `reference_project/` 与 `reference_paper/` 第三方参考目录）  
> **代码规模实盘**：根 Cargo Workspace 含 **37 个 Rust crate**（2,445 个 `.rs` 源文件，约 1,039,000 LOC）、独立桌面工作区 `desktop/`（Tauri 2 + SolidJS 1.9，196 个源码/配置文件）、协议契约 `protocol/` 与三语言 SDK（`crates/kiana-sdk`、`sdks/typescript`、`sdks/python`）。  
> **审计定位与纪律**：本报告面向产品设计、UI/UX 设计与客户端架构设计，**完全以仓库当前真实源码实现为唯一事实依据**（而非仅依据 `README.md`、`CHANGELOG.md`、历史 `SPEC` 或路线图文档），客观揭示「实际已接线运行」「库级已写但未接线」「占位/降级」「尚未实现」四类边界，**不提出新的 UI 设计方案**。

---

## 审计口径与状态标注规范

全文严格区分三类架构状态与四类功能实现等级：

| 架构状态标签 | 定义 |
|---|---|
| **`AS-IS`** | **当前真实实现**：已在源码中实现且已接入真实产品运行路径（CLI / TUI / `kiana-host` / Desktop UI 等），可由用户直接触发。若受默认开关（如 `continuity.work`、`memory`）门控，均显式注明。 |
| **`PARTIAL`** | **部分实现**：满足以下任一情形——(1) 仅实现为 Rust 库/单元测试，未接入宿主或默认入口；(2) 仅在单一端接线（如仅 `kiana-host --protocol http` 可用而 TUI/CLI 不可用）；(3) 存在硬编码空返回、`E_FEATURE_DEFERRED`、截断缺陷或仅覆盖部分子场景。 |
| **`TO-BE`** | **计划中的能力**：仅存在于规划文档/PRD/ADR、枚举或 trait 占位、或完全未在真实执行链路中接线。 |

第 3 节完整功能清单逐项使用四级标签：**`完整实现`**（对应 `AS-IS`）、**`部分实现`**（对应 `PARTIAL`）、**`仅有接口`**（存在类型/枚举/协议声明但无运行逻辑）、**`尚未实现`**（代码中完全缺失）。

---

## 审计核心发现速览（高优先级产品与架构事实）

在深入各章节前，下游产品设计师与客户端架构师必须先建立以下 8 项基于源码核验的关键现实认知：

1. **文档与代码存在显著漂移**：`CLAUDE.md` 与 `docs/ARCHITECTURE_OVERVIEW.md` 仍称 `desktop/` 为 "Tauri 2 + React"，但实际 `desktop/ui/package.json` 已全面迁移至 **SolidJS 1.9 + `@kobalte/core` + Tailwind CSS v4 + `monaco-editor` + `@pierre/diffs` + `ghostty-web`**；`desktop/ui/src/main.tsx` 挂载的是 `<LiveWorkbench />`，而原 WP22/WP23 的 `App.tsx` 与 14 个 Tauri WP21 IPC 命令在当前 daemon 模式下处于未挂载/废弃状态。相反，`CHANGELOG.md` 宣称的一些能力在源码中存在明确边界（如 CLI `kiana update --self` 仅验 SHA-256，Ed25519 验签仅存在于 `kiana-desktop-core` 库中；`kiana-durable` SQLite 特性默认未启用，生产全为 JSONL；`kiana sync` 为 0 网络只读命令；`kiana connect` 仅允许读取 ≤4 KiB 的 UTF-8 文件）。
2. **执行与 Work 体系当前是“五层共存”而非单一统一引擎**：主会话 `AgentSession`（L1）与 v2 会话账本 `DurableWorkStore`（L2，**CLI 交互模式默认关闭** `continuity.work`）已落地；本地集群 `Fleet` / `WorkflowRun` / `RoleCharter` / `WorkGovernance`（L3）**仅接入 `kiana-host --protocol http`**，TUI/CLI 不可用；WP-D0..D4 与 `work_pm_v2` 高级组件（L4，含 `Concord`、`ReverseDeps`、`IndependentHostVerifier`、`WorkbenchClm`、`SubPm`、`MemoAgent`、`DecisionGate`、`UltraWork`）除 `DurableWorkLedgerV3` 读侧合并外**几乎全部停留在库级/单测**；`kiana-durable` 的 `HarnessImpl`/`TaskScheduler`（L5）因要求 `Send` handler 与主程序 `!Send` `LocalSet` 冲突，未接入宿主运行时。
3. **Desktop 与 TUI 的能力高度不对称**：
   - TUI 拥有完整的 49+ 内建斜杠命令、`/work` 核心读写闭环、`/rewind`、`/tree`、`/side`、`/queue`、`/hooks`、`/permissions`、完整 `ExtensionUiContext` 桥接、动态 `/v1/models` 发现与预检，但缺少 `Fleet`/`WorkflowRun`/`RoleCharter` 接线，且 Context X-Ray 的 pin/exclude 交互控件未接线（`cockpit_inspector.rs:222` 丢弃了 `ContextControls` 句柄）。
   - Desktop `<LiveWorkbench />` 拥有真实可用的 Monaco + `kiana-lsp`、多标签沙箱 `ghostty-web` 终端、`@pierre/diffs` 逐块留拒+撤销、Secret Shield 原子提交、`Fleet`/`Workflow`/`RoleCharter` 与 Context X-Ray pin/exclude，但**没有 workspace 文件系统 `notify` 监听**（Agent 改文件不触发 `workspace.fs_changed`）、**`LiveChat` 无法执行 `/work` 命令且无“新建 Work”按钮**、`v3_control/live_adapter.rs` 中 **25/31 个 `WorkCommand` 返回 `E_FEATURE_DEFERRED`**、且 **`ExtensionUiContext` 在 HTTP 模式完全未桥接**（绑定 `no_op_ui_context()`）。
4. **单线程 `!Send` `LocalSet` 与 UI 依赖泄漏制约架构解耦**：受 `rquickjs` JS 扩展与 `Rc<RefCell<_>>` 会话状态限制，整个运行时绑定在单线程 Tokio `LocalSet` 上；同时底层 `kiana-core`（L4）与 `kiana-ext-api`（L8）直接依赖 `kiana-tui`，导致连无头控制面二进制 `kiana-host` 也经由 `kiana-coding-agent` 间接链接了整个 95k LOC 的 `kiana-interactive` TUI。
5. **Agent 执行可观测性与工程变更溯源（第 6 节重点）当前处于“严重不足”状态**：
   - 实时文件足迹 `FileTouchIndex` 为纯内存结构（上限 32 run × 2048 文件，重启即丢），仅监听主会话的 5 个硬编码工具名，对 `bash`/`powershell`/`MCP`/全部子代理内部写入完全失明，且无行号漂移重锚。
   - **零 AST/LSP 符号级修改追踪**（`tree-sitter` 仅私用于 `read` 截断折叠，`lsp` 默认关闭且无自动回喂），**零代码导入/调用依赖图与影响面分析**。
   - **关键实体外键断裂**：`FileHunk` 缺少 `tool_call_id`/`agent_id`/`task_id`/真实 `WorkRecord.run_id`/`verification_id`；`SubagentLink` 缺少 `work_id`/`run_id`/触发 `tool_call_id`；`subagent/runner.rs` 从未调用已实现的 `capture_delta()`，且 `apply_delta` 的 `git apply` 会彻底抹去跨 Agent/Task 归因；`WorkEvidence` 超过 8 KiB 即丢弃原文且无 `ArtifactStore` 指针，导致真实长测试输出在离线验证时掉入 `Unverifiable`。

---

## 1. 产品定位

### 1.1 核心设计理念、产品目标与目标用户

#### 核心设计理念与架构公理
结合产品构想文档（`Kiana_Work_设计想法总览.md`）、主 PRD（`docs/specs/KIANA_MASTER_PRD_v2.md` §1.1）、架构决策 `ADR-015`（`docs/implementation/kiana-v1/ADR-015-KIANA-NATIVE-PI-EXIT.md`）与 `ADR-016`（`docs/implementation/kiana-v1/ADR-016-PORT-COMPLETE-OWN-PRODUCT.md`），Kiana 的产品定位是 **Work-Centric Heterogeneous Agent Platform（工作中心型异构代理平台）**，在实现上围绕五项原生抽象组织：**`Work` / `Agent` / `Run` / `Context` / `Event`**。

其底层哲学确立了四条权威边界与两条产品设计演进主线：
1. **Conversation as Interface（对话即界面）**：前台连续对话是人类交互与归档入口，**不是**任务状态的最终权威数据库（`docs/specs/KIANA_MASTER_PRD_v2.md:45`）。用户感知为面对同一助手连续对话，支持多任务 `A → B → A` 切换。
2. **Work as State（工作即状态）**：`Work`、`Run`、`Evidence`、`Artifact` 与不可变 `Event` 保存权威状态，跨越上下文压缩、多任务切换与进程崩溃持续存在（`AS-IS` 于 L2 `DurableWorkStore`；`PARTIAL` 于 L3 `Fleet`/`Workflow`；`TO-BE` 于 L4 `WorkLedgerV3` 完整闭环）。
3. **Context as Computed View（上下文即计算视图）**：每次发往 LLM 的请求应按当前 Work、角色、版本与预算动态编译有界视图，而非简单拼接线性聊天记录（`AS-IS` 于 `work_context::resolve_scope` 与 7 层 `DYNAMIC_BOUNDARY` 系统提示词；`TO-BE` 于 `work_d2` Concord 失效编译与 `WorkbenchClm`）。
4. **提交与验收物理分离（`Submitted ≠ Accepted`）**：模型文字自述与 Worker 完成不得直接将 Work 标记为 `Accepted`，必须经由绑定代码版本与确定性机器证据的独立验收门禁裁决（`AS-IS` 于 `crates/kiana-session/src/agent_session/work_api.rs::verify_work` 与 `acceptance.rs`；`PARTIAL` 于独立只读 Verifier `work_d3`）。
5. **最新三层正交架构与透明驾驶舱转向（2026-12-04 规格修订）**：
   - `docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md:6,45-49` 显式修订了早期 PRD §1.4 “不做 IDE”的边界，将 Desktop 定位升级为 **Tauri 2 + SolidJS + Monaco + 共享 `kiana-lsp` + `@pierre/diffs` + `ghostty-web` 的 JetBrains Islands 范式 Agent 原生轻 IDE**，并在 Desktop 与 TUI 推行 **Glass-Box Cockpit（四层透明驾驶舱：Where 进度脉搏 / Why 思路轨迹 / What 改动实证 / Brain 上下文透视）**。
   - `docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md:31-62` 确立三层正交架构：**Layer 3 Work 模式（PMP 目标治理与创造力）→ Layer 2 Agent 模式（精确执行 + 动态集群/工作流）→ Layer 1 动态可配置模型层（三层模型目录 + 6 档推理强度）**。

#### 产品目标与技术底牌
立足 **Rust Edition 2024 单二进制性能 + 开源纯本地优先 + 零入站企业私有化**（无硬编码上游域名，全部外部服务端点由 `KIANA_API_BASE_URL` 驱动或 `KIANA_OFFLINE=1` 全离线运行，`README.md:59-94`），目标聚焦四项差异化技术底牌：
- **Work-Centric 契约与确定性验收**：以结构化状态与独立验收集成降低对单一前沿闭源模型的依赖（目标让 DeepSeek/Qwen 等模型也能稳定交付复杂工程）。
- **原生 Wasm/QuickJS 编程式工具调用（PTC）**：通过 `crates/kiana-codemode/`（`wasmtime` + `quickjs-wasi`）与内建 `codemode` 扩展，把高密度检索与批量聚合下沉到沙箱脚本中执行，降低多轮 tool-call 上下文膨胀（`AS-IS`）。
- **多形态同核控制面与开放协议**：覆盖终端 CLI/TUI、本地 Desktop IDE、无头 JSON/Stream-JSON/RPC、ACP v1/v2 协议、三语言 SDK 与独立远端守护 `kiana-env`（各端完整度差异大，见第 5 节）。
- **纵深本地安全基线**：OS 进程沙箱（Linux Bubblewrap/seccomp/Landlock、macOS Seatbelt）、Workspace Trust 门控、deny-first 权限引擎与安全底线（17 类主目录凭据前缀保护）、无 Node.js 运行时分发（内置 `rquickjs` + `oxc` 直接执行 TypeScript 扩展）。

#### 目标用户画像（来源：`docs/specs/KIANA_MASTER_PRD_v2.md:95-105`）
| 编号 | 用户画像 | 典型环境 | 核心诉求 | 当前真实支持度 |
|---|---|---|---|---|
| **P1** | 首次冷启动新手开发者 | macOS/Linux/WSL2 终端，持 API Key 或本机 Ollama | 零退出引导、自动探测本机模型、1 分钟首轮代码修改 | `AS-IS`（TUI `cockpit_first_run.rs` 与 Desktop `ModelsSettings` 已接入本地探测，但仍有首跑状态边界） |
| **P2** | 高频日常终端编码者 | `tmux`/SSH/Ghostty/iTerm2/Terminal.app | 流畅编码心流、少打扰审批、CJK 友好 Diff、即时插话、`rewind`/`tree`/`side` | `AS-IS`（核心编码工具、CJK 宽度/分词、`/rewind`、`/tree`、`/side`、`/queue`、`/diff` 完整可用；缺自动 LSP 诊断回喂与后台 bash PTY） |
| **P3** | 长程任务、大仓重构与多代理用户 | 中大型 Monorepo，频繁 A↔B 切换与并行任务 | 单对话切多任务不串味、后台并行、压缩不失忆、独立验收 | `PARTIAL`（L2 Work 隔离与验收可用但默认关闭；L3 Fleet/Workflow 仅在 Desktop HTTP 可用；L4 PM-v2/Concord/独立 Verifier 未接线） |
| **P4** | Tech Lead 与企业安全管理员 | 内网代理/私有 CA/mTLS、国产模型网关、等保审计 | 不可绕过安全基线、Workspace Trust、可溯源配置、离线诊断、成本审计 | `AS-IS` / `PARTIAL`（11 层配置+MDM、Trust、CA/mTLS/SOCKS5、`doctor --bundle`、`stats` 已实装；Cedar/OAP 策略引擎未接线、无全局 Secret Shield、Windows 原生无沙箱） |
| **P5** | 桌面指挥官、IDE 与远端开发者 | Tauri Desktop、外部 IDE（ACP）、SSH 云机/容器 | 桌面多任务全功能 IDE、IDE 接入、远端断线保活与补丁拉回 | `PARTIAL`（Desktop LiveWorkbench + Monaco + LSP + PTY + Diff 可用；ACP Server 可用但无反向 ACP Client 纳管；`kiana-env-client` 未接入 CLI/Session；Docker/云/移动端未闭环） |
| **P6** | 扩展作者、SDK/CI 与评测工程师 | TS/Python/Rust 应用、CI 管道、模型对照评测 | TS 扩展热重载、三语言 SDK、语义化退出码、真模型评测 | `AS-IS` / `PARTIAL`（QuickJS+oxc 扩展热重载与三语言 `stream-json` SDK、`kiana-evals` 可用；SDK 缺 HTTP/WS/WP21 支持且 `call_host_tool` 服务端未实装） |

---

### 1.2 与 Pi、Codex CLI、Claude Code 等产品的本质区别

| 对比维度 | Kiana（当前源码实盘 `AS-IS` + 目标架构） | Pi / oh-my-pi（原 MVP Bootstrap 上游） | OpenAI Codex CLI | Anthropic Claude Code |
|---|---|---|---|---|
| **历史渊源与关系** | 初始以 Pi v1.4.0（MIT）Rust 移植起步，`ADR-015`（2026-11-11）与 `ADR-016`（2026-11-25）正式退出 Pi 兼容，转向原生五抽象平台；`kiana-json` 仍保留 JS 数字/键序兼容以保障既有 JSONL 会话兼容 | TypeScript/Node.js 单会话编程代理底座（树形 JSONL + 扩展体系） | Rust 原生终端编码代理（Apache-2.0），强调沙箱、`apply_patch`、`ExecCell` 与 `BottomPane` | 闭源 Node/Bun 终端编码代理，强调声明式 `.claude/agents/*.md`、Hooks、Skills、MCP、Plan Mode |
| **核心领域模型** | **五抽象**：`Work` / `Agent` / `Run` / `Context` / `Event`。试图将“对话”降级为交互界面、将“工作”提升为持久状态容器（`AS-IS` 于 L2 `DurableWorkStore` + `work_context` 作用域隔离；`PARTIAL` 于 L3 `Fleet`/`Workflow`） | **单会话树模型**：以 `SessionManager` JSONL 树为核心，无原生 Work 账本、无跨任务上下文隔离与独立验收门禁 | **单线程/单任务会话模型**：围绕 thread/turn/item 与审批状态机组织，无内建多 Work 切换隔离与确定性验收账本 | **单会话 + 子代理/团队模型**：以会话与 `.claude/agents/*.md` 任务委派为核心，无绑定 git 修订与哈希证据的 `Submitted ≠ Accepted` 状态机 |
| **运行形态与分发** | **纯 Rust 单二进制（零 Node.js 运行时）** + 内嵌 `rquickjs`/`oxc` 跑 TS 扩展 + 内嵌 `wasmtime`/`quickjs-wasi` 跑 PTC + **本地 SolidJS+Tauri 2 Agent 原生轻 IDE**（`kiana-host --protocol http`） | 依赖 Node.js / Bun 运行时，以 CLI/TUI 与 RPC 为主，无原生轻 IDE | Rust 单二进制终端 CLI + App Server / Desktop 客户端 | 依赖打包 JS 运行时，以 CLI/IDE 插件为主 |
| **多厂商模型与部署主权** | **40 个内置 Provider**（含大量国产编码套餐与本地网关）+ `/v1/models` 动态发现 + 增量 `models.d/*.json` 叠加 + 零硬编码外部域名（`KIANA_API_BASE_URL` / `KIANA_OFFLINE=1`）+ 企业 CA/mTLS/MDM | 同样多厂商开源，但偏轻量个人配置，无企业 11 层 MDM/Trust/审计治理栈 | 深度绑定 OpenAI Responses/Codex 协议与 OpenAI 账号生态 | 深度绑定 Anthropic Messages API、Prompt Cache 与 Claude 账号生态 |
| **工具调用与沙箱机制** | 内建 **WASM/QuickJS 编程式工具调用（`kiana-codemode` PTC）** + 跨平台 OS 沙箱（Linux bwrap+seccomp+ManagedProxy / Landlock、macOS Seatbelt）+ `kiana-lsp` 21 语言预置 + 原子多 `edit` / `apply_patch` + 私有 shadow-git 三粒度 `/rewind` | 基础内置工具 + JS 扩展，无原生 OS 沙箱、无 shadow-git rewind、无内建 WASM PTC | 强 OS 沙箱（Landlock/Seatbelt/Windows sandbox）与 `apply_patch` 原生优化，无内建 WASM PTC 与多语言 LSP 桥接 | 强 Hooks/Skills/MCP/Subagent 生态与后台能力，但无开源自托管 WASM PTC 与透明本地控制面协议 |
| **上下文与验收纪律** | **7 层 `DYNAMIC_BOUNDARY` 系统提示词** + `work_context` A→B→A 强制隔离 + `dispatch attestation` SHA-256 线缆校验 + 四层验收展示（`RunTerminal`/`ReceiptStatus`/`Verdict+GateOutcome`/`WorkLifecycle`） | 线性/分支会话上下文 + LLM 压缩，无多 Work 隔离与强制验证门禁 | 会话压缩与历史回溯，验收主要依赖模型执行命令与用户人工审阅 | 自动压缩 + 记忆 + `/review` 等，验收以模型自检与用户审阅为主 |

---

### 1.3 当前已实现能力与长期规划的差异总览（`AS-IS` / `PARTIAL` / `TO-BE`）

对照版本路线图（`docs/release/RELEASE_ROADMAP_AND_GOVERNANCE.md` §1、`docs/plans/PROJECT-MASTER-PLAN.md` §8）与仓库真实源码：

| 规划路线 / 能力域 | 计划归属版本 | 当前真实状态 | 源码实盘与规划的精确差异 |
|---|---|---|---|
| **核心单会话编码、工具链、权限/沙箱、Hooks、MCP、QuickJS TS 扩展、HTML 导出、`doctor --bundle`** | v1.0 | **`AS-IS`** | 核心路径已打通并接入 CLI/TUI；细节缺口包括：Windows 原生无 OS 沙箱（`Backend::Unavailable`）、无自动编辑后 LSP 诊断回喂、MCP Elicitation/Sampling 未在宿主接线、CLI 自更新缺 Ed25519 验签。 |
| **动态三层模型目录、`/v1/models` 发现、Preflight、6 档 Thinking (`off..max`)** | v1.0 (M0) | **`AS-IS` / `PARTIAL`** | 40 内置 Provider + `models.json`/`models.d/*.json` 逐条容错 + `/v1/models` 发现 + Preflight + 6 档推理（`xhigh=32768`, `max=65536`）及保守向下钳制均已实现；但**不存在 `"ultra"` 推理档位枚举**，且请求级 `ThinkingBudgets` 仅覆写 `minimal..high`；`UpstreamGatewayPool` 未接线。 |
| **Agent 动态集群 `Fleet`、可热编辑 `WorkflowRun` DAG、`RoleCharter`** | v1.0 (AF) | **`PARTIAL`** | 均已在 `kiana-session` 实现并接入 `kiana-host --protocol http`（`/api/v1/fleet/*`、`/api/v1/workflows/*`、`/api/v1/charters/*`）与 Desktop UI 组件，**但 TUI 与独立 CLI 完全未接线**，且未与 `AgentSession` 的 `/work` 共享持久化状态。 |
| **Work 模式（PMP 治理、动态 PM/Sub-PM、Ultra-Work、独立只读 Verifier、Concord 精确失效）** | v1.0 (AF / R4a) | **`PARTIAL` / `TO-BE`** | 仅 L2 `DurableWorkStore`（基础 CRUD、焦点隔离、确定性 `AcceptanceGate`）在 `AgentSession`/TUI 可用且**默认关闭**；~25 个 `/work` 子命令未实装；`AgentSession` 聚焦 Work 时不切换 `PromptMode::WorkMasterPm`；`work_d1..d4` 与 `work_pm_v2`（`WorkbenchClm`/`SubPm`/`MemoAgent`/`DecisionGate`/`UltraWork`/`IndependentHostVerifier`/`ConcordState`）几乎全为未接线库代码。 |
| **TUI 透明驾驶舱（U3）** | v1.0 (U3) | **`AS-IS` / `PARTIAL`** | 默认 `regular` 主屏 + 瞬态全屏切入、Mission Pulse Bar、`ExecCell`、`DecisionCard`、`Ctrl+B` Inspector Drawer、`Ctrl+K` Palette、`BottomPane`、JetBrains `islands-dark/light` 主题均已实装；但 Context X-Ray 交互控制未接线、存在多套重叠视图与快捷键阴影冲突、旧 `model_selector` 靠 ANSI 刮屏兼容、无 OpenCode 主题集。 |
| **Desktop Agent 原生轻 IDE（U1–U2）** | v1.0 (U1–U2) | **`AS-IS` / `PARTIAL`** | SolidJS `<LiveWorkbench />` + Monaco + `kiana-lsp` + `@pierre/diffs` + `ghostty-web` PTY + 多 Space + Trust 已真实跑通（支持独立浏览器运行）；但无文件系统 `notify` 监听、无 Work 创建入口、`v3_control/live_adapter` 仅实装 6/31 个 `WorkCommand`、无 `scope=work:<uid>` diff、无语义/块移动 Diff、无 `ExtensionUiContext` 桥接。 |
| **PTC 盘缓存、四层本地 Memory、`/dream`、双向 ACP、分层增量折叠（`R3a-Fold`）** | v1.1 | **`PARTIAL` / `TO-BE`** | PTC 盘缓存仅限 Linux；Memory 仅接入 Project+User 两层且默认关闭，4 层同步与 `/dream` 仅在库层未接线；ACP **仅实现 Server（对外暴露）**，无反向 ACP Client 纳管外部代理；`R3a-Fold` 原生增量折叠内核尚未实现。 |
| **远端 SSH/Docker 执行与三语言官方 SDK** | v1.1 (R4b) | **`PARTIAL` / `TO-BE`** | `kiana-env` 守护进程与 `kiana-env-client`（仅 SSH，`Docker`/`MicroVm` 为空枚举）已写库但**未链接进 `kiana-coding-agent`/`kiana-session`**；三语言 SDK 已实现但仅支持 `stream-json` 子进程模式，不支持连接 `kiana-host` HTTP/WS/WP21/ACP，且 `custom_tools`/`call_host_tool` 服务端未实装。 |
| **云端唯一主 PM、计费、EasyTier P2P、移动 PWA、IM 通道、Kiana Hub** | v2.0 (R5–R6) | **`TO-BE`** | 本主仓仅含只读空跑的 `kiana sync`（0 网络请求）、仅允许读 ≤4 KiB UTF-8 文件的 `kiana connect`、`kiana-sdk` 内纯数据结构占位（`gateway`/`mesh`/`sync`）与 `kiana-desktop-core::mesh_bridge`；云端服务在同级独立仓 `../kiana-cloud`，本主仓无 Hub 协议。 |

---

## 2. Agents 与 Work 模式

> **架构前置事实**：源码层面并不存在一套单一的 “Work Engine”。当前仓库在 `kiana-session`、`kiana-durable` 与 `kiana-rpc-print` 中实际**并存五套重叠的执行与工作层**（L1–L5）。理解这五层的边界与接线状态，是设计统一产品交互与客户端架构的前提。

| 层级 | 核心模块与关键符号 | 持久化存储 | 实际宿主接线范围 | 状态 |
|---|---|---|---|---|
| **L1：Agents 模式 + 子代理委派** | `kiana_agent_core::{Agent, run_agent_loop, ToolScheduler, BudgetController, LoopGuard}`；`kiana_session::{AgentSession, AgentSessionRuntime, subagent::{SubagentRuntime, SubagentRunner, task_tool}}` | 追加写入 JSONL 树（`SessionManager` v3）+ `SessionWriterLease` | 全局默认：CLI (`kiana`)、TUI (`kiana-interactive`)、RPC/ACP、`kiana-host` | **`AS-IS`** |
| **L2：会话 Work v2 账本 + 焦点隔离** | `kiana_session::{subagent::work_store::{DurableWorkStore, WorkHeader, WorkLifecycle, WorkRecord}, work_context, agent_session::{work_api, work_lifecycle, work_stages}, acceptance}` | `DurableSessionStore` → `kiana-durable::SessionImpl`（`JsonlStorage`，文档 `kiana.work_records`）+ JSONL 自定义条目（`kiana.work.focus`、`kiana.work.context_checkpoint`、`kiana.work.legacy`） | 已接入 `AgentSession`、TUI `/work` + Workbench、`kiana work` CLI、WP21 RPC、`FleetApi`（`WorkGovernance`）；**但 CLI 交互默认关闭**（需 `continuity.work`） | **`AS-IS`**（默认门控） |
| **L3：LocalSet `Fleet` + 声明式 `WorkflowRun` + 受治理 `WorkProject`** | `kiana_session::{fleet::{Fleet, FleetHandle, SessionAgentExecutor}, workflow::{WorkflowDefinition, WorkflowRun, WorkflowNode}, work_pm_v2::{WorkProject, host_authority}, role_charter::RoleCharter}` | `Fleet` 快照（`<agent_dir>/local-fleet/<ws_sha256>/`）+ `kiana-durable::WorkflowCheckpointStore`（CAS SHA-256 产物 + 原子 `RunManifest`） | **仅接入 `kiana-host --protocol http`**（`daemon/local_http.rs` → `daemon/ide/fleet_api.rs` + `work_governance.rs`）；**TUI 与独立 CLI 完全未接线** | **`PARTIAL`** |
| **L4：WP-D0..D4 与 PM-v2 扩展模块** | `work_d0::{DurableWorkLedgerV3, GoalContract, ObservationRegistry}`、`work_d1::{routing, sync_mast, repair}`、`work_d2::{compiler, concord, invalidation, strategies}`、`work_d3::{verifier, composite}`、`work_d4::{trust, approval_v3, egress}`、`work_pm_v2::{WorkbenchClm, SubPm, MemoAgent, DecisionGate, BackgroundEventFilter, UltraWork}` | `DurableWorkLedgerV3` 使用文档 `kiana.work_ledger_v3` + `legacy_cutover_marker`；其余为内存/库结构 | 仅 `DurableWorkLedgerV3` 在读侧与 v2 合并（`workbench_runtime.rs:673-728`、`v3_control/live_adapter.rs:219-262`）；`work_d1..d4` 与 PM-v2 扩展均**未接线**（仅库与评测/单测） | **`PARTIAL` / `TO-BE`** |
| **L5：`kiana-durable` Harness 与 TaskScheduler** | `kiana_durable::harness::{HarnessImpl, TaskScheduler, TaskGraphView, ConversationImpl}`、`storage::sqlite::SqliteStorage` | `JsonlStorage` / `SqliteStorage`（`sqlite` feature 默认关闭） | **未接入宿主运行时**（`work_store.rs:12-14` 注明 `TaskScheduler` 要求 `Send` handler，而 `AgentSession`/`rquickjs` 为 `!Send`）；宿主仅复用其 `SessionImpl`/`Tx`/`JsonlStorage` 与 `WorkflowCheckpointStore` | **`TO-BE`**（用于宿主编排） |

---

### 2.1 核心领域对象及其生命周期

#### A. Agents 模式核心领域对象（`AS-IS`）
1. **`Agent`（`crates/kiana-agent-core/src/agent.rs`）**：无持久化职责的内存执行驱动器，持有 `AgentState`（`system_prompt`、`model`、`thinking_level`、`tools`、`messages`、`is_streaming`、`stream_message`、`pending_tool_calls`、`error`）、`QueueMode::{All, OneAtATime}` 的 steering/follow-up 队列、`StreamFn`（含 `set_stream_function_guard` 策略守卫）、可选 `BudgetController`（`budget.rs`：轮次/Token/费用/墙钟硬上限、50%/80% 预警、`force_final` 无工具收尾）和 `LoopGuard`（`loop_guard.rs`：12 类 `LoopDetectorKind` 先告警后熔断）。
   - **生命周期**：`Idle` → `prompt()` / `continue()` → `Streaming`（循环执行 `stream_assistant_response` → `ToolScheduler::execute_batch` → 轮询 steering/follow-up）→ `AgentEnd` → `Idle`（或 `Abort` 取消 / `Error` 合成失败消息）。
2. **`SessionManager`（`crates/kiana-session-core/src/session_manager/mod.rs`）**：基于 JSONL v3（`CURRENT_SESSION_VERSION = 3.0`）的追加式会话树存储，首行为 `SessionHeader { id, timestamp, cwd, parent_session }`，后续为 11 类 `SESSION_ENTRY_TYPES`（`message`、`thinking_level_change`、`model_change`、`compaction`、`branch_summary`、`custom`、`custom_message`、`label`、`session_info`、`usage`、`context_edit`），以 `id`/`parentId` 构成有向树，以可变 `leaf_id` 指向当前活跃分支，经由 `SessionWriterLease`（`.b.jsonl.lock` + `.session-writer-coordination.lock`）实现跨进程单写者排他锁。
   - **生命周期**：`create`/`open`/`continue_recent`/`in_memory`/`fork_from` → 延迟落盘（直到出现首条 `user`/`assistant` 消息才建文件）→ 持续 `append_*` / `branch*` → 进程退出释放租约。
3. **`AgentSession` 与 `AgentSessionRuntime`（`crates/kiana-session/src/agent_session/mod.rs`, `agent_session_runtime.rs`）**：
   - `AgentSession` 是业务门面（`Arc<Core>` + 线程本地 `ResourceLoader` + `SessionThreadBridge`），整合 `Agent`、`SessionManager`、`SettingsManager`、`ModelRuntime`、`PermissionEngine`、`Sandbox`、`ReadStateRegistry`、`SessionMemory`、`ContinuityRuntime`、`CheckpointManager`、`BackgroundTaskManager`、`ExecutionController`、`HookRuntime`、`CompactionGate`、`CacheWarmer`。
   - `AgentSessionRuntime` 持有当前 `AgentSession` 与 `cwd` 级 `AgentSessionServices`，负责 `new_session` / `switch_session` / `fork` / `import_from_jsonl` / `dispose` 的原子会话切换。
4. **Agents 模式内的三类原生子形态（`AS-IS`）**：
   - **Plan Mode（`agent_session/core_init.rs:158`, `commands/plan.rs`）**：切换权限模式至只读 `PermissionMode::Plan`，持久化 `plan-mode` 自定义条目，经 `EnterPlanMode`/`ExitPlanMode`/`update_plan`/`TodoWrite` 管理计划与审批。
   - **Side Conversation（`agent_session/side.rs`, `commands/side.rs`）**：`/side` 在当前 `leaf` 分叉出一个禁用全部工具（`SIDE_TOOLS_DENIED`）的临时旁白分支，同时通过 `continuity.set_side_active(true)` 保持父会话 `ExecutionController` 租约不中断；退出时可丢弃或保存。
   - **Subagent Delegation（`subagent/{task_tool,delegation,runtime,runner}.rs`）**：模型通过 `TASK_TOOL_FAMILY`（`task`、`task_send`、`task_wait`、`task_interrupt`、`task_resume`）派生隔离的子 `AgentSession`（生成独立子 JSONL 文件，设 `header.parent_session = Some(parent)`，可选 `IsolationMode::Worktree` / `CowClone`），递归剥离委派工具防止无限嵌套（`nested_delegation_denied`）。若定义包含 `stages`，则由 `agent_session/work_stages.rs` 串行执行阶段子代理并检查 `exit_criteria` 与 ADR-009 `review_gate`。

#### B. Work 模式核心领域对象（跨越 L2 `AS-IS`、L3 `PARTIAL`、L4 `TO-BE`）
1. **L2 会话级 Work 账本（`crates/kiana-session/src/subagent/{work_store,work,work_graph}.rs`）— `AS-IS`**：
   - **`WorkHeader`**（存储于 `DurableWorkStore` 文档 `kiana.work_records`）：持有全局唯一 `work_uid: String`（UUIDv4）、会话内单调递增 `work_id: WorkId(i64)`、`conversation_id`、`owner_conversation_id`、`revision`、`owner_epoch`、`title`、`objective`、`constraints: Vec<String>`、`acceptance_criteria: Vec<String>`、`state: WorkLifecycle`、`active_run_id: Option<RunId>`、`runs: BTreeMap<String, WorkRecord>`、`acceptance_report`。
   - **`WorkLifecycle`（10 态严格状态机）**：
     ```text
     Open ──► Running ◄──► AwaitingApproval
                 │
                 ▼ (worker 提交)
             Submitted ──(verify_work 通过)──► Accepted ──► Closed ──► Archived
                 │                                              ▲
                 ├──(force_accept_work 审计覆盖)──► UserAcceptedUnverified ──┘
                 ├──(request_work_rework)──► Rejected ──► Open (返工新 Run)
                 └──(恢复/冲突异常)──► NeedsManualReconciliation
     ```
     *关键不变量*：`panel_commands.rs:575-681` 刻意移除了直接 `/work accept` 与 `/work reject` 命令；任何 Work 只能经由 `AgentSession::verify_work`（验证冻结 `acceptance_criteria` SHA-256、主机内建 `ToolReceipt` 摘要与 git 工作区版本）才能进入 `Accepted`，人工强行放行只能进入独立审计态 `UserAcceptedUnverified`。
   - **`WorkRecord`**（`subagent/work.rs`）：单次 Run 执行尝试（1 个 Work 对应 N 个 Run），记录 `work_id`、`run_id`、`parent_work_id`、`resumed_from`、`agent_name`、`status: WorkStatus::{Queued, Running, WaitingApproval, Succeeded, Failed, Cancelled, TimedOut}`、`isolation`、`evidence: Vec<WorkEvidence>`、`transcript_path`、`acceptance`、`degradation_reason`。
   - **`WorkGraph`**（`subagent/work_graph.rs`）：仅基于 `resumed_from` 边构建的纯只读 CQRS 投影，不负责调度或执行。
2. **L3 受治理 Work / Fleet / Workflow DAG（`crates/kiana-session/src/{role_charter,fleet/,workflow/,work_pm_v2/project}.rs`）— `PARTIAL`（仅 `kiana-host --protocol http`）**：
   - **`RoleCharter`**（`role_charter.rs`）：6 字段岗位说明书（`role_id`、`goal`、`owned_paths`、`allowed_tools`、`forbidden_actions`、`authority_tier: ReadOnly | WorkspaceWrite | Elevated`、`delegation_budget`、`verification_policy`、`max_turns/tokens/cost_usd`，400 token 上限），由 `host_authority.rs` 在宿主层强制收窄。
   - **`Fleet` / `AgentNode`**（`fleet/{mod,types,registry,session_executor}.rs`）：运行在 HTTP Daemon `LocalSet` 上的多代理树监管器（`MAX_AGENT_DEPTH=8`, `MAX_FAN_OUT=32`），支持 `spawn`/`send`/`patch`/`handoff`/`pause`/`resume`/`cancel` 与共享 `FleetTask` 任务板。
   - **`WorkflowDefinition` / `WorkflowRun`**（`workflow/{mod,run}.rs`）：声明式节点 DAG（支持条件路由、运行期热修补 `patch_live`、`replay_node` 失败节点重放），每节点输出经 `kiana-durable::WorkflowCheckpointStore` 以 SHA-256 内容寻址持久化。
   - **`WorkProject`**（`work_pm_v2/{project,workflow_dispatch,host_authority}.rs`）：由 `kiana-rpc-print/src/daemon/ide/fleet_api/work_governance.rs` 调用，串接 `GoalContract` + `WorkPackage` + `FrozenInterface` → `freeze_plan` → `start_workflow(WorkActor::MasterPm)` → `WorkflowRun`，并同步在 v2 `DurableWorkStore` 创建对应 `WorkHeader`。
3. **L4 WP-D0..D4 与 PM-v2 扩展领域对象 — `PARTIAL` / `TO-BE`**：
   - `work_d0::GoalContract`（冻结目标/验收/非目标/`must_not` 墓碑/`contract_hash`）：仅在 `WorkGovernance` 与 `v3_control` 投影作为输入/展示 DTO，未持久化到 v2 `WorkHeader`。
   - `work_d0::DurableWorkLedgerV3`（文档 `kiana.work_ledger_v3`）：仅在读侧合并（`workbench_runtime.rs:673-728`、`v3_control/live_adapter.rs:219-262`），`AgentSession` 不写入。
   - `work_d1`（动态拓扑路由/死锁检测/MAST/ALAS 局部修复）、`work_d2`（4 区 Context Compiler/Concord/精确失效/C1–C3）、`work_d3`（独立只读 Verifier/`SUITE_RAN`/`SpecTestConflict`/组合验收）、`work_d4`（TrustLabel/ApprovalStoreV3/EgressGate）与 `work_pm_v2` 高级模块（`WorkbenchClm`/`SubPm`/`MemoAgent`/`DecisionGate`/`UltraWork`，受 `PmV2FeatureGate` 默认 `M0Only` 门控）：**均为未接入生产运行时的库代码**。

---

### 2.2 用户与系统的交互流程

#### Agents 模式交互流程（`AS-IS`）
1. **启动装配（`crates/kiana-coding-agent/src/app/{bootstrap,session_runtime,modes}.rs`）**：解析 CLI 参数与 11 层配置 → 校验 Workspace Trust → 在单线程 `LocalSet` 上执行 `DefaultResourceLoader::reload`（27 步加载扩展、技能、规则、主题）→ 通过 `create_agent_session`（`kiana-session/src/sdk.rs`）构造 `AgentSessionRuntime` 与 `AgentSession`。**注意**：`app/session_runtime.rs:87-97` 对交互 CLI 默认设置 `ContinuityOptions::checkpoints_only`（仅开 checkpoint，**默认关闭 `continuity.work`、`background`、`execution`、`acceptance`**）。
2. **输入与分发（`crates/kiana-interactive/src/interactive_mode/commands/mod.rs` → `agent_session/run.rs:63-200`）**：
   - TUI 捕获用户输入 → 识别 `!`/`!!` 直接 shell、内置/面板/扩展斜杠命令 → 否则进入 `session.prompt(text, opts)`。
   - `AgentSession::prompt` 按序执行：扩展斜杠命令 → `run_input_handlers` → 技能/模板展开 → `UserPromptSubmit` Hook → 若正在流式输出则入队 `Steer`/`FollowUp` → **`check_work_scope()` 焦点校验**（`run.rs:173-178`）→ 鉴权检查 → `start_run` → `Agent::prompt_messages`（驱动模型流式输出与 `ToolScheduler` 并行/串行工具调用）→ 回合末执行 `check_compaction` / 自动重试 / `emit_agent_settled`。
3. **Desktop IDE 路径（`kiana-host/src/http.rs` → `desktop/ui/src/ide/LiveWorkbench.tsx`）**：前端通过 `POST /rpc` 调用 `session.prompt`（携带 `space_id` 与 `expected_focus_epoch`），并经由 `POST /rpc?stream=1`（WP21 v3 事件流）与 `GET /events`（WebSocket/SSE `EventFeed`）实时接收 `message.delta`、`cockpit.exec_cell`、`cockpit.file_touch`、`cockpit.context_xray` 与审批卡片。

#### Work 模式交互流程（TUI L2 `AS-IS` vs Desktop L3 `PARTIAL`）
- **TUI 路径（需先开启 `continuity.work`）**：
  1. 用户仍在同一 `AgentSession` 对话流中，执行 `/work create <objective> [--accept <criterion>]` 创建 `WorkHeader`，再执行 `/work use <id>`（或在 `F2` Workbench 按 `Alt+1..9`）切换焦点。
  2. 后续对话自动绑定该 Work 焦点；模型可通过 `task` 工具在后台/隔离 worktree 中派生子代理执行，回执写入 `WorkRecord`。
  3. 任务完成后经 `/work submit` → `/work verify` 运行确定性 `AcceptanceGate`，或 `/work rework` 发起返工；过程中通过 `F2`/`F4–F10` 打开 `WorkbenchOverlay` 或 `Ctrl+B` 打开 Inspector `Acceptance` 页查看四层完成态。
- **Desktop IDE 路径（`kiana-host --protocol http`）**：
  1. `LiveWorkbench.tsx` 工具栏提供 `"agent" | "work"` 模式下拉框（`LiveWorkbench.tsx:483-488`），但在 `liveSession.ts:301-312` 中这只是**前端提交前置逻辑**：选 `"work"` 仅强制要求从 `workList` 下拉框选择一个已有 `work_uid` 并调用 `focus.use` 申请租约，**面板本身没有“新建 Work”按钮**，且在 `LiveChat` 中输入 `/work create` 不会被 `session.prompt` 拦截为命令（会直接当普通自然语言发给模型！）。
  2. Desktop 唯一真实触发创建 Work 的 UI 路径是通过 `WorkflowStepsPanel` 调用 `POST /api/v1/workflows/{id}/run`，由后端 `WorkGovernance`（`fleet_api/work_governance.rs:25-184`）自动调用 `session.create_work(...)` 并启动 `WorkProject` → `WorkflowRun` → `Fleet` 执行。
- **离线 CLI 路径**：`kiana work <list|show|check|audit>`（`crates/kiana-coding-agent/src/work_cli.rs`）提供无头管理、CI 门禁退出码与审计包导出，不提供交互式 Work REPL。

---

### 2.3 Session、Conversation、Work、Run、Task、Agent 之间的关系

```text
Session (SessionHeader.id: UUID, 1 个 JSONL v3 文件, 跨进程 SessionWriterLease)
 ├── Conversation / Branch Tree (SessionEntry { id, parentId } + 可变 leaf_id)
 │    ├── Agents 模式普通回合 (message / toolResult / compaction / branch_summary / context_edit)
 │    ├── Side Conversation (/side 临时无工具分支, 共享父 ExecutionController 租约)
 │    └── Work Focus Spans (kiana.work.focus / kiana.work.context_checkpoint / kiana.work.legacy)
 │
 ├── [L2 AS-IS] DurableWorkStore (文档 "kiana.work_records", kiana-durable::JsonlStorage)
 │    └── WorkHeader { work_uid: UUIDv4, work_id: WorkId(i64), owner_conversation_id, revision, state: WorkLifecycle }
 │         ├── active_run_id: Option<RunId>
 │         └── runs: BTreeMap<RunId, WorkRecord>  (1 Work : N Run；WorkGraph 仅投影 resumed_from 边)
 │              └── SubagentRun (独立子 AgentSession + 子 JSONL [parent_session=parent] + 可选 git worktree)
 │
 ├── [L4 仅读合并] DurableWorkLedgerV3 (文档 "kiana.work_ledger_v3", AgentSession 不写入)
 │
 ├── [L3 仅 HTTP] Fleet (本地 LocalSet 监管树, 存储于 <agent_dir>/local-fleet/<ws_sha256>/)
 │    ├── AgentNode { id: AgentId(Uuid), parent_id, role_charter: RoleCharter, worktree, SessionAgentExecutor }
 │    ├── FleetTask { id, owner: Option<AgentId>, depends_on, write_scope, status }
 │    └── WorkGovernance (纯内存 map) ─► WorkProject ─► WorkflowRun { run_id, graph_revision, WorkflowNode DAG }
 │
 └── [L5 未接入宿主] kiana-durable::HarnessImpl (ConversationId(i64) + TaskId(i64) + TaskGraphView)
```

**关键关系核验结论**：
- **Session vs Conversation**：在主运行时中，`Session`（1 个 JSONL 文件）即包含多条分支 `Conversation`（由 `id`/`parentId` 树与 `leaf_id` 标识）；仅在未接线的 `kiana-durable`（L5）中存在独立的 `ConversationId(i64)` 抽象。
- **Work vs Session**：L2 中一个 `Session` 可创建并切换多个 `Work`（1:N），所有 `WorkHeader` 保存在该会话/工作区对应的 `DurableWorkStore` 文档中，焦点切换记录写入同一会话 JSONL 的 `custom` 条目。
- **Work vs Run**：1:N 关系（`WorkHeader.runs: BTreeMap<String, WorkRecord>`）；同一 Work 返工或续跑产生新 `RunId` 而保持 `work_uid`/`work_id` 稳定。
- **Work vs Task vs Agent**：
  - 在 L1/L2 中，“Task” 对应模型调用的 `task` 工具（`TASK_TOOL_FAMILY`），每次调用在 `DurableWorkStore` 生成一次 `WorkRecord` 并拉起一个一次性/可恢复的子 `AgentSession`；**没有持久化独立的 `Task` 实体表**（`/todos` 与 `PlanState` 仅是会话级计划步骤，不关联子代理 Run）。
  - 在 L3 `Fleet`（仅 HTTP）中，`FleetTask` 是独立任务板对象，可指派给树状 `AgentNode`（`AgentId`），并与 `WorkflowNode` 配合，但 **`FleetTask`/`AgentNode` 与 L2 `WorkHeader`/`WorkRecord` 之间无持久化外键**（桥接 `WorkGovernance.projects` 为纯内存 `RefCell<BTreeMap>`，重启即失）。
- **角色体系实际接线度**：Main Agent（`PromptMode::AgentPrecision`，`AS-IS`）、Subagent（`subagent/runtime.rs`，`AS-IS` 但硬编码 `DefaultSerial` 与 `WorkApproval::Headless` 把 Ask 静默转 Deny）、Fleet Worker（`RoleCharter`，`PARTIAL` 仅 HTTP）、Master PM（`WorkActor::MasterPm`，`PARTIAL` 仅 HTTP `WorkGovernance`，主 `AgentSession` 聚焦 Work 时**不切换**）、Sub-PM（`work_pm_v2::sub_pm`，`TO-BE` 未接线）、Independent Verifier（`work_d3`，`TO-BE` 未接入 `AgentSession::verify_work`）。

---

### 2.4 上下文构建、管理、隔离、压缩与恢复

#### 1. 7 层系统提示词与 `DYNAMIC_BOUNDARY`（`crates/kiana-resources/src/system_prompt/`）
以 `DYNAMIC_BOUNDARY = "<!-- KIANA_SYSTEM_PROMPT_DYNAMIC_BOUNDARY -->"`（`system_prompt.rs:32`）物理切分 KV-Cache 静态前缀区与动态后缀区（`layered.rs`）：
- **静态缓存前缀（`GlobalStatic` / `SessionStatic`）**：L1 `mode_contract`（`PromptMode::{AgentPrecision, WorkMasterPm, WorkSubPm, IndependentVerifier}`）→ L2 `truth_and_cockpit`（实证纪律）→ L3 `tools` / `rules` / `docs`。
- **动态后缀（`Dynamic`，并对注入文本中的保留标签与边界标记做转义，`layered.rs:194-210`）**：L4 `role_template` / `role_charter` / `workflow_node` / `addendum` / `output_language`（`language.rs`，支持 `auto` 或锁定语种）→ L5 `project_context`（`AGENTS.override.md`/`AGENTS.md`/`CLAUDE.md` 与 `@` 导入）→ L6 `skills` 目录 → L7 `cwd` / `git_status` / `memory`（加载期冻结 `MEMORY.md` 快照）/ `planning` / `docs_paths`。
- **真实接线差异（关键！）**：
  - 主 `AgentSession`（`agent_session/tool_loadout.rs:465-484`）：**已接线（`AS-IS`），但硬编码为 `PromptMode::AgentPrecision`**，即使执行 `/work use <id>` 也不会切换为 `WorkMasterPm`。
  - 标准子代理（`subagent/runtime/prompt.rs:64-87`）：**未接线（`TO-BE`）**，仍手工拼接 `definition.prompt` + `output_language` + 预加载技能 + `project_context`，不含 `DYNAMIC_BOUNDARY`。
  - `Fleet` / `work_pm_v2`（`fleet/session_executor.rs`, `work_pm_v2/roles.rs`）：**已接线（`PARTIAL`，仅 HTTP）**，经 `build_delegated_system_prompt` 按角色注入 `RoleCharter` 与对应 `PromptMode`。

#### 2. Context X-Ray、Concord、CLM 与缓存归因
- **Context X-Ray（`kiana-session/src/cockpit_projection/{context_xray,cache_ledger}.rs`）**：计算 5 桶 Token 占比（`rules`/`plan`/`memory`/`files`/`history`）、7 层系统提示词切分（`CACHED_PREFIX` vs `DYNAMIC_SUFFIX`）与 4 类真实 Cache Miss 归因（`NormalSuffixGrowth`、`CompactionRepay`、`UpstreamTtlExpired`、`ModelOrPrefixChanged`）。
  - **Desktop HTTP（`AS-IS`）**：`daemon/cockpit.rs:54-81` 完整绑定 `ContextFeed` + `ContextControls` + `CacheObserver`，支持实时推送 `cockpit.context_xray` 及 `POST /api/v1/spaces/{id}/context/{pin,exclude-memory}` 交互控制。
  - **TUI（`PARTIAL`）**：`cockpit_inspector.rs:108-300` 已绑定只读 `ContextXRay` 到右侧 Inspector Drawer 的 `Context` 标签页（首轮 LLM 调用后显示），但在第 222 行调用 `ContextControls::default().bind(...)` 后**立即丢弃了句柄**，pin/排除记忆按钮在 TUI 无法操作。
- **完全未接线的上下文子系统（`TO-BE`）**：`work_d2` 4 区上下文编译器 / `ConcordState` 文件变化对账 / `ReverseDeps` 精确失效 / C1–C3 策略（`kiana-session/src/work_d2/`）、`work_pm_v2::WorkbenchClm`（两区 10k 滚动工作台）、以及 `ContextShadow`（`context_shadow.rs`，`is_enforced()` 恒为 `false`）。

#### 3. Work A → B → A 上下文隔离与线缆校验（`AS-IS`）
在 `crates/kiana-session/src/work_context.rs` 与 `agent_session/{run,request,compaction,setup,core_init}.rs` 中实现了严格 fail-closed 隔离：
1. **作用域切分**：切换焦点向 JSONL 追加 `kiana.work.focus` 自定义条目；`work_context::resolve_scope` 沿分支回放条目，在聚焦 Work A 时只投影「Work 启用前基线 + Work A 所属片段（并折叠至 A 的最新 `kiana.work.context_checkpoint`）」，物理剔除 Work B 的消息与检查点。
2. **三点强制门禁**：
   - `prompt` 入口（`run.rs:173-178`）：若 `continuity.work` 已启用且存在 Work 但未设焦点（且未开 `/work legacy on`），在写盘与调模型前直接报错 `ContextScopeError::WorkFocusRequired`。
   - 请求构建（`request.rs:330-334, 372, 451, 464`）与压缩（`compaction.rs:311-347, 512-601, 717-755`）：在生效 Work 作用域下跳过全局 `prune_tool_outputs`（防跨 Work `context_edit` 污染），落盘 Work 专属 `kiana.work.context_checkpoint` 而非全局 `compaction`，剥离全局 `plan.content`，将 `ReadStateRegistry` 恢复快照严格过滤到仅本 Work 接触过的文件，并给 `PendingRecoveryAttachment` 打上 `(work_id, work_uid)` 校验戳。
3. **Dispatch Attestation（`core_init.rs:202-254`, `setup.rs:515-586`）**：`wrap_stream_with_session_policy` 在每次发往 Provider 前计算实际出站消息与工具列表的 SHA-256 `wire_digest` 并比对 `pending_attestations`，并通过 `Agent::set_stream_function_guard` 防止宿主替换 `stream_fn` 绕过校验。

#### 4. 压缩、分支摘要、记忆与崩溃恢复
- **工具输出预修剪（`kiana-compaction/src/pruning/mod.rs`，`AS-IS`）**：压缩前先确定性裁剪过期/重复工具输出（写入 `context_edit` 保持 `toolCall`/`toolResult` 配对），保护最近 40,000 token、技能/计划/产物读取，仅当净省 ≥20,000 token 才动刀以守护 Prompt Cache；并在请求构建期执行工具结果总量滞回预算（120k 高水位 / 40k 低水位）。
- **结构化摘要压缩与全有或全无事务（`kiana-compaction/src/pipeline.rs`, `agent_session/compaction.rs`，`AS-IS`）**：触发阈值为 `context_tokens + reserve_tokens(16384) > context_window`，采用结构化模板（Objective/Details/Completed/Active/Blocked/Next/Files + 先前摘要合并 + split-turn 配对检查），提交前比对 `HistorySnapshot` 防并发覆盖并通过 `CommitTransaction` 原子落盘；失败由 `CompactionGate`（FNV-1a 历史哈希去重 + 5 分钟冷却）防止死循环；压缩后经 `PendingRecoveryAttachment` 恢复最近 5 个文件快照（单文件 ≤5k / 总 ≤50k）、已调用技能与计划，并重新武装 `ReadStateRegistry`。
  - *未接线差异*：无 LLM 降级摘要 `fallback.rs` 仅接入手动 `/compact`（`run.rs:1071-1075`），**未接入自动压缩**；`cliff.rs`（`CompactionMode::Cliff`）与 `ptl.rs`（3 次丢头组重试）均**未接入 `AgentSession`**（当前溢出恢复仅单次 `overflow_recovery_attempted`）。
- **记忆管理（`crates/kiana-memory/`, `kiana-session/src/memory_wiring.rs`，`PARTIAL`）**：默认关闭（需 `settings.memory` 或 `KIANA_MEMORY=1`）。开启后接入 Project（受 Trust 门控）与 User 两层：启动冻结 `MEMORY.md`（≤200 行/25KB）进 L7 提示词（仅压缩后刷新保缓存）；每轮经 `ProviderMemorySelector` 侧查询做 JIT 召回（校验文件存在、mtime、28 天 TTL 与代码锚点漂移，单次最多 5 条）；后台两阶段抽取/整合（需 `autoExtract`）经 `flock` 锁异步扫描历史 JSONL。**4 层同步（`UserGlobal`/`ProjectShared`/`DeviceLocal`/`EphemeralSession`）、`EnvCapabilityCard`、`/dream` 整合与 `MemorySyncEngine` 均仅在库层未接线**。
- **崩溃恢复（`AS-IS`）**：启动严格遵守三步顺序（`core_init.rs:142-156`）：① 获取 `SessionWriterLease`（被占则 `Busy` 零写入）→ ② 获取 `ExecutionController` 租约 → ③ 执行 `startup_recovery.rs` + `kiana-session-core::recovery`（为悬空 `toolCall` 合成错误 `toolResult`、两阶段标记重放中断的用户提示、将孤儿运行态 Work 终结并释放续跑锚点）。

---

### 2.5 前台交互与后台执行协作机制

因 `rquickjs` JS 引擎、`ResourceLoader` 与部分 TUI 组件为 `!Send`，主进程全部运行在单线程 Tokio `LocalSet` 上（`crates/kiana-coding-agent/src/main.rs:33-38`），通过五种机制实现前后台无阻塞协作：
1. **`SessionThreadBridge`（`agent_session/session_thread.rs`，`AS-IS`）**：维护线程本地 `LOCAL_DRIVER`（50ms 心跳 + 无界通道），将工具执行回调等 `Send` 上下文发出的 `!Send` 操作（如派生子代理、触发扩展 UI 审批卡片）封送回主 `LocalSet` 执行。
2. **`BackgroundTaskManager`（`kiana-session/src/background/mod.rs`，`AS-IS` 当 `continuity.background` 开启）**：同时支持 `start()`（`tokio::spawn` 运行后台 `bash` 管道进程与磁盘输出落盘）和 `start_local()`（`tokio::task::spawn_local` 在本线程协作运行后台子代理与 Work Run），受 `settings.background.max_concurrency` 信号量限流，状态持久化至 `DurableTaskJournal`，采用**至少一次（at-least-once）通知队列**（`drain_notifications` / `ack_notification`）在回合边界回送前台会话。
3. **运行中纠偏与排队（`agent_loop/tool_scheduler.rs`, `agent_session/session_queue.rs`，`AS-IS`）**：
   - `Steer`（流式期间提交或 `Alt+S`）：`ToolScheduler::execute_batch` 每完成一个工具调用即轮询 `get_steering_messages()`；一旦存在纠偏消息，**立即跳过本批剩余所有待执行工具调用**（返回合成错误 `"Tool call skipped due to user steering"`），并立刻把纠偏消息注入下一轮模型请求。
   - `FollowUp`（`Alt+Enter` / `Ctrl+Q`）：等待当前内层工具循环彻底空闲后，自动开启下一续接回合。
4. **异步 Hook 唤醒（`agent_session/run.rs:39-46, 711-715`，`AS-IS`）**：`RewakePause` 在提交期间暂停异步 Hook 重唤醒，待回合启动前通过 `take_rewakes` 合并入队。
5. **Fleet 协作并发（`daemon/local_http.rs:117-122`，`PARTIAL` 仅 HTTP）**：每个 `Fleet` 代理节点与 `WorkflowRun` 节点以 `spawn_local` 协作并发，重 I/O 卸载至 `spawn_blocking`。

---

### 2.6 两种模式之间的切换方式与状态共享

**核心事实：底层 `AgentSession` 不存在一键式的 “Agents Mode ↔ Work Mode” 全局模式开关。** 切换机制因客户端形态而异：

| 客户端形态 | 实际切换动作 | 底层真实发生的行为 | 共享状态 | 隔离状态 |
|---|---|---|---|---|
| **TUI (`kiana`)** | `/work create` → `/work use <id>` / `F2` Workbench `Alt+1..9`；退出焦点：`/work clear` + `/work legacy on` | 在**同一个 `AgentSession`** 内追加 `kiana.work.focus` / `kiana.work.legacy` 条目；**系统提示词仍维持 `PromptMode::AgentPrecision`**；若存在 Work 但清除了焦点且未开 `legacy`，发送消息会被 fail-closed 拦截 | 同一 JSONL 文件、`ModelRuntime`、`SettingsManager`、`PermissionEngine`、`Sandbox`、`SessionMemory`、`ExecutionController`、`BackgroundTaskManager`、`CheckpointManager`、`PromptMode::AgentPrecision` | LLM 可见消息投影（`work_context::resolve_scope`）、Work 专属 `kiana.work.context_checkpoint`、`PendingRecoveryAttachment`、`DurableWorkStore` 的 `WorkHeader`/`WorkRecord`、子代理子 JSONL 与 worktree |
| **Desktop IDE (`LiveWorkbench`)** | 顶栏模式下拉框 `"agent" | "work"`（`LiveWorkbench.tsx:485`）+ Work 下拉选择 | `mode()` 为**纯前端信号**（`liveSession.ts:35,301-312`）：切 `"work"` 时发消息前先调 `focus.use` 拿 `focus_epoch`；**切回 `"agent"` 时不会调用 `focus.release`**，后端会话若曾聚焦某 Work 则继续停留在原 Work 焦点！ | 同上（走同一个 Space 的 `AgentSession`） | 若通过 `WorkflowStepsPanel` 启动 L3 `WorkflowRun`，则进入独立的 `Fleet` 存储（`<agent_dir>/local-fleet/<ws_sha256>/`）、每节点独立 `AgentSession` + `RoleCharter` + `PromptMode` + `WorkflowCheckpointStore` |
| **CLI** | `kiana` vs `kiana work <cmd>` | 无交互式 Work 模式启动参数；`kiana work` 仅为离线读/检/审计命令；**无任何 Agents→Work 自动升级机制** | 共享同一 `DurableWorkStore` 磁盘文件 | — |

---

### 2.7 当前实现中的核心限制与未完成部分汇总

1. **五层并存与双账本分裂（`PARTIAL`）**：`AgentSession` 仅写 v2 `DurableWorkStore`，读侧合并 v3 `DurableWorkLedgerV3`；`Fleet`/`Workflow`/`WorkProject` 与 v2 账本仅靠 `WorkGovernance` 内存映射临时桥接。
2. **核心连续性与记忆默认关闭（`AS-IS` 策略限制）**：CLI 交互默认仅启用 `checkpoints_only`（`continuity.work`/`background`/`execution`/`acceptance` 均关），`memory` 与 `autoExtract` 亦默认关闭，新用户开箱体验不到完整 Work 闭环。
3. **~25 个已声明 `/work` 命令未实现（`TO-BE`）**：`kiana-core/src/slash_commands.rs:469-521` 声明的 `plan`/`contract`/`pause`/`resume`/`run-now`/`abandon`/`pin`/`unpin`/`link`/`schedule`/`profile`/`workspace`/`portfolio`/`grants`/`recovery`/`connector`/`audit`/`model`/`integration`/`compile`/`facts`/`subpm`/`handoff`/`return` 在 `panel_commands.rs::execute_work` 均不可用。
4. **系统提示词模式与子代理委派短板（`PARTIAL`）**：主会话不随 Work 聚焦切至 `WorkMasterPm`；标准子代理未接入 7 层 `DYNAMIC_BOUNDARY`；`subagent/task_tool/delegation.rs:18,45-50` 硬编码 `DegradationReason::DefaultSerial` 与 `WorkApproval::Headless`（导致子代理遇到 `Ask` 权限时静默转 `Deny`）。
5. **L3 集群/工作流仅限 HTTP 宿主（`PARTIAL`）**：TUI 与独立 CLI 无法直接操作 `Fleet`、`WorkflowRun`、`RoleCharter`。
6. **大量高端架构模块停留在库/评测阶段（`TO-BE`）**：`work_d1`、`work_d2`（Concord/精确失效/C1–C3）、`work_d3`（独立只读 Verifier/SpecTestConflict/组合验收）、`work_d4`（TrustLabel/ApprovalV3/Egress）、`work_pm_v2`（PM/Sub-PM/WorkbenchClm/MemoAgent/DecisionGate/UltraWork）、`kiana-compaction` 的 `cliff`/`ptl`、`kiana-memory` 4 层云同步与 `/dream`、`kiana-durable` 的 `HarnessImpl`/`TaskScheduler`/`SqliteStorage`、`kiana-chord` 帧同步协议，以及独立会话间 `/handoff`。

---

## 3. 完整功能清单

以下逐项列出当前仓库中**所有用户可见功能**及与产品规划对照的关键项，严格标注四级实现状态：**`完整实现`**（对应 `AS-IS`）、**`部分实现`**（对应 `PARTIAL`）、**`仅有接口`**、**`尚未实现`**（对应 `TO-BE`），并明确区分「库级已写」与「宿主已接线」。

### 3.1 对话与消息管理

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| 流式多轮对话、随时中止与代理循环 | **`完整实现`** | `crates/kiana-agent-core/src/agent_loop.rs` (`run_agent_loop`)、`crates/kiana-session/src/agent_session/run.rs` (`AgentSession::prompt`)、`crates/kiana-interactive/src/interactive_mode/commands/mod.rs` (`dispatch_prompt`) | 端到端接入 TUI、Print/JSON/Stream-JSON、RPC、ACP 与 `kiana-host` HTTP/Desktop。 |
| 流式纠偏（Steer）、续接（Follow-up）与消息队列原地编辑（`/queue`） | **`完整实现`** | `crates/kiana-session/src/agent_session/session_queue.rs` (`steer`, `follow_up`, `edit_queued_user_message`, `remove_queued_user_message`)、`crates/kiana-interactive/src/interactive_mode/commands/queue.rs` | 已接入 TUI（`Alt+S` 纠偏、`Alt+Enter`/`Ctrl+Q` 续接、`Alt+Up`/`Alt+Q` 出队回编辑、`/queue` 管理队列且保留附件）、Desktop（`steer` RPC 锚定文件/步骤/决策）与 RPC。 |
| 会话树导航、非破坏性分支、Fork/Clone 与分支摘要（`/tree`、`/fork`、`/clone`） | **`完整实现`** | `crates/kiana-session/src/agent_session/navigation.rs` (`navigate_tree`)、`crates/kiana-compaction/src/branch_summarization.rs` (`generate_branch_summary`)、`crates/kiana-interactive/src/cockpit/history/tree.rs` | 已接入 TUI 与 JSONL 树；支持过滤视图、节点打标（`Shift+L`）、折叠与可选 LLM 分支摘要。 |
| 无工具副作用临时旁白对话（`/side`） | **`完整实现`** | `crates/kiana-session/src/agent_session/side.rs` (`start_side`, `exit_side`, `SIDE_TOOLS_DENIED`)、`crates/kiana-interactive/src/interactive_mode/commands/side.rs` | 已接入 TUI（设计上仅交互模式可用，无头模式显式返回 `SIDE_INTERACTIVE_ONLY`）；分叉无工具分支且退出可选保存或丢弃。 |
| 全量斜杠命令与 `!` / `!!` 终端直通命令 | **`完整实现`** | `crates/kiana-core/src/slash_commands.rs` (`BUILTIN_SLASH_COMMANDS`)、`crates/kiana-session/src/{command_registry,panel_commands}.rs`、`crates/kiana-interactive/src/interactive_mode/commands/mod.rs` | TUI 完整接线：49+ 内置命令、8 面板命令、`/queue`、`/side`、`/debug`、`/sessions purge`、扩展命令（`/mcp`、`/llama`、`/mcp__<srv>__<prompt>`）、`/skill:<name>` 及 `!`（入上下文）/ `!!`（不入上下文）shell 直通。*注：Desktop `LiveChat` 走 `session.prompt` 而不拦截 `/work` 等 TUI 面板命令。* |
| `@` 文件引用、图片粘贴与多模态自动缩放 | **`完整实现`** | `crates/kiana-coding-agent/src/cli/file_processor.rs`、`crates/kiana-core/src/image_process.rs` (`process_image`)、`crates/kiana-tui/src/autocomplete.rs` | 已接入 CLI `@file`、TUI `@` 补全与 `Ctrl+V` 图片粘贴、Desktop base64 图片附件及工具结果图片按模型 `input_limits` 自动缩放。 |
| CJK 宽字符、字素簇与 ICU 词级分词 | **`完整实现`** | `crates/kiana-tui/src/{text.rs,text_tables.rs,word_dict.rs}` (`grapheme_width`, `visible_width`, `get_word_segments`) | 全 TUI 生效：Unicode 17.0 东亚宽度表 + 内嵌 ICU 78.3 中/日/泰/老/高棉/缅词典 + UTF-16 光标对齐。 |
| 模型输出语言控制（`output_language`: `auto` 或锁定语种） | **`完整实现`** | `crates/kiana-resources/src/system_prompt/language.rs` (`OutputLanguage::{Auto, Locked}`)、`crates/kiana-session/src/agent_session/tool_registry.rs`、`crates/kiana-interactive/src/interactive_mode/cockpit_inspector.rs:402-561` | 已接入 7 层提示词动态区（保留代码与路径原字面），支持 `auto`/`en`/`zh`/`zh-CN`/`zh-TW`/`ja` 等；*TUI 设置项当前借道 `InspectorRuntime` 的弱引用保存，存在会话重置消失缺陷（见第 4.5 节）*。 |

### 3.2 Agent 管理与调度

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| 声明式角色定义（`.kiana/agents/*.md`、`.claude/agents/*.md`、`--agents`、内置 `general-purpose`/`explore`） | **`完整实现`** | `crates/kiana-resources/src/agents/mod.rs`、`crates/kiana-session/src/agent_definition.rs` (`AgentDefinitionLoader`)、`crates/kiana-session/src/panel_commands.rs` (`format_agents`) | 已接入 CLI `--agents`、子代理加载与 `/agents` 查看；项目级角色严格受 `is_project_trusted()` 门控。 |
| 子代理委派工具族（`task`/`task_send`/`task_wait`/`task_interrupt`/`task_resume`）与 `yield` 结构化输出 | **`完整实现`** | `crates/kiana-session/src/subagent/{task_tool.rs,yield_tool.rs,delegation.rs,runtime.rs}` (`TASK_TOOL_FAMILY`, `YieldContract`) | 已注册到默认会话工具；阻断嵌套委派，继承收窄权限/钩子/共享预算，强制非空 `acceptance_criteria`。*局限：`delegation.rs` 硬编码 `DefaultSerial` 与 `WorkApproval::Headless`（Ask 转 Deny）。* |
| 子代理工作区隔离（Git Worktree / CoW Clone） | **`完整实现`** | `crates/kiana-session/src/agent_session/subagent.rs`、`crates/kiana-session/src/subagent/isolation.rs` | 有改动时保留隔离目录并写 `WorkspaceOwnership`，无改动自动清理，绝不盲目覆盖父目录；*但未自动记录增量补丁到 `WorkResult`（见第 6.1 节）*。 |
| 预算硬帽与防死循环熔断（Budget & Loop Guard） | **`完整实现`** | `crates/kiana-agent-core/src/{budget.rs,loop_guard.rs}`、`crates/kiana-coding-agent/src/cli/args.rs` | 端到端接入 `--max-turns`/`--max-tokens`/`--max-cost-usd`/`--max-wall-clock-ms`/`--no-loop-guard`/`--loop-guard-stop`、无工具 Final Turn 收尾及子代理共享预算。 |
| 可编辑岗位说明书 `RoleCharter`（6 字段/400 token 上限/权限收窄） | **`部分实现`** | `crates/kiana-session/src/role_charter.rs`、`crates/kiana-rpc-print/src/daemon/ide/fleet_api/catalog.rs`、`desktop/ui/src/cockpit/RoleCharterEditor.tsx` | **仅接入 `kiana-host --protocol http`（`/api/v1/charters`）与 Desktop UI**；CLI 与 TUI 未接线，无法在 TUI `/agents` 中编辑或为主会话签发。 |
| 多代理集群监管 `Fleet`（层级树、邮箱、`spawn`/`send`/`patch`/`handoff`/`pause`/`resume`/`cancel`、共享 `FleetTask` 板） | **`部分实现`** | `crates/kiana-session/src/fleet/`、`crates/kiana-rpc-print/src/daemon/ide/fleet_api.rs`、`desktop/ui/src/cockpit/FleetTreePanel.tsx` | **仅接入 `kiana-host --protocol http`（`/api/v1/fleet/*`、`/api/v1/tasks`）与 Desktop UI**；TUI/CLI 无 `/fleet` 命令或原生模型工具入口。 |
| 可运行期热编辑的声明式 DAG 工作流（`WorkflowRun`、`patch_live`、`replay_node`） | **`部分实现`** | `crates/kiana-session/src/workflow/`、`crates/kiana-rpc-print/src/daemon/ide/fleet_api/workflows.rs`、`desktop/ui/src/cockpit/WorkflowStepsPanel.tsx` | **仅接入 `kiana-host --protocol http`（`/api/v1/workflows/*`）与 Desktop UI**；CLI 与 TUI 无入口。 |
| 动态拓扑路由、死锁检测（SyncPlan）、MAST 探针与 ALAS 局部修复（`work_d1`） | **`部分实现`** | `crates/kiana-session/src/work_d1/{graph,routing,sync_mast,repair}.rs` | **仅库级实现与单测**，未接入 `AgentSession`、`Fleet` 或 CLI/TUI 调度链路。 |

### 3.3 Work 与 Task 管理

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| 核心 Work 生命周期（创建、聚焦切换、提交、验收、返工、强行覆盖、关闭、归档、Fork、审批） | **`完整实现`** | `crates/kiana-session/src/agent_session/work_api.rs`、`crates/kiana-session/src/panel_commands.rs` (`execute_work`)、`crates/kiana-coding-agent/src/work_cli.rs` | 已接入 TUI `/work`（核心 17 个动词）与离线 `kiana work <list\|show\|check\|audit>`（支持 `--ci` 退出码）；**注意交互 CLI 默认关闭 `continuity.work`**，且 Desktop UI 缺少“新建 Work”按钮，`v3_control/live_adapter` 仅实装 6/31 个 `WorkCommand`。 |
| TUI Live Work Workbench（8 透视镜 + 内联四层完成条） | **`完整实现`** | `crates/kiana-interactive/src/interactive_mode/workbench_runtime.rs`、`crates/kiana-interactive/src/workbench/{core,review,operations}/` | 已接入 `InteractiveMode`（`F2`/`F4–F10`/`Alt+1..9` 与 `/work board\|inbox\|approvals\|receipts\|evidence\|budget\|decisions\|memory`，需 `workbench.enabled`）；*渲染无主题着色且绕过瞬态全屏切换*。 |
| 会话 Plan 模式与 Todo 管理（`/plan`、`/todos`、`TodoPanel`） | **`完整实现`** | `crates/kiana-session/src/agent_session/plan_tools.rs` (`update_plan`, `TodoWrite`, `EnterPlanMode`, `ExitPlanMode`)、`crates/kiana-interactive/src/components/todo_panel.rs` | 端到端接入 `--plan`/`--planning`/`--plans-dir`、TUI `/plan` 与 `/todos` 及压缩后计划恢复。 |
| 扩展 Work 子命令（`pause`/`resume`/`run-now`/`abandon`/`schedule`/`portfolio`/`grants`/`connector`/`subpm`/`compile`/`facts`/`handoff`） | **`部分实现`** | `crates/kiana-core/src/slash_commands.rs:469-521`、`crates/kiana-session/src/panel_commands.rs:447-681`、`crates/kiana-rpc-print/src/v3_control/live_adapter.rs` | 仅声明了命令/协议类型与部分前端视图；TUI/CLI `execute_work` 落入未实现提示，headless 返回 `ReadUnavailable`，`v3_control/live_adapter` 返回 `E_FEATURE_DEFERRED` 或空页。 |
| 结构化 `GoalContract`（冻结目标、`must_not` 墓碑、`IntentRevision`） | **`部分实现`** | `crates/kiana-session/src/work_d0/intent.rs`、`crates/kiana-rpc-print/src/daemon/ide/fleet_api/work_governance.rs` | 库级实现并作为 L3 `WorkGovernance` 输入 DTO，但 `AgentSession::create_work` 仅落盘扁平字符串 `objective`/`constraints`/`acceptance_criteria`，不存储 `GoalContract`。 |
| PM-v2 体系（`MasterPm`/`SubPm`/`UltraWork`/`DecisionGate`/`MemoAgent`/`WorkbenchClm`/`SkillCard`/`AlwaysOn`） | **`部分实现`** | `crates/kiana-session/src/work_pm_v2/` (`PmV2FeatureGate` 默认 `M0Only`) | 仅 `WorkProject` + `host_authority` 接入 HTTP `WorkGovernance`；其余 M1–M3 能力均默认关闭、仅在库与 `kiana-evals/src/pm_v2_ablation.rs` 评测驱动。 |

### 3.4 模型及 Provider 配置

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| 40 内置 Provider + `llama.cpp` 扩展 + 12 种厂商协议适配 | **`完整实现`** | `crates/kiana-ai/src/providers/all.rs` (`builtin_providers`)、`crates/kiana-ai/src/api/mod.rs`、`crates/kiana-builtin-extensions/src/llama/` | 涵盖 Anthropic、OpenAI Responses/Completions/Codex WS+zstd、Azure、Bedrock SigV4、Google GenAI/Vertex、Mistral、OpenRouter 及国产编码套餐，全端可用。 |
| 三层动态模型目录与逐条容错叠加（`Seed` → 远端/`/v1/models` → `models.json` + `models.d/*.json`） | **`完整实现`** | `crates/kiana-ai/src/model_catalog.rs`、`crates/kiana-config/src/models/{config_file/overlays.rs,remote_catalog.rs,runtime/discovery.rs}` | 已接入启动、`/model`、Desktop `ModelsSettings`（`GET/POST/PUT/DELETE /api/v1/providers`）与 `kiana --list-models`；单条损坏仅告警诊断不丢弃整份目录。 |
| 远端/本地网关 `/v1/models` 一键发现与本机 Ollama/LM Studio/vLLM 探测 | **`完整实现`** | `crates/kiana-config/src/models/remote_catalog/gateway.rs`、`crates/kiana-interactive/src/cockpit/model_manager.rs` (`Ctrl+D`)、`crates/kiana-rpc-print/src/daemon/ide/models_api.rs` (`detect-local`, `discover`) | 已接入 TUI `ModelManager`（`Ctrl+D`）、首次启动引导与 Desktop 模型设置页；支持 ETag 缓存、最多 100 页分页与 SSRF 校验。 |
| 模型实时 Preflight 连通与工具调用预检 | **`完整实现`** | `crates/kiana-config/src/models/remote_catalog/preflight.rs`、`crates/kiana-interactive/src/cockpit/model_manager.rs` (`Ctrl+P`)、`models_api.rs` (`/api/v1/models/preflight`) | 已接入 TUI（`Ctrl+P`）与 Desktop 模型设置页，执行真实流式探测与可选 `kiana_preflight` 工具调用验证。 |
| 6 档推理强度（`off`/`minimal`/`low`/`medium`/`high`/`xhigh`/`max`）与保守向下钳制回显 | **`完整实现`** | `crates/kiana-ai/src/models/thinking.rs` (`EXTENDED_THINKING_LEVELS`, `clamp_thinking_level_with_info`)、`crates/kiana-ai/src/api/simple_options.rs` | `xhigh=32768`、`max=65536` 完整解封且禁止静默升档，状态栏回显请求档与生效档；*注：请求级 `ThinkingBudgets` 仅覆盖 `minimal..high`，全 6 档预算覆写走模型级 `compat.thinkingBudgets`*。 |
| 独立 `"ultra"` 推理档位枚举 | **`尚未实现`** | `crates/kiana-ai/src/models/thinking.rs` (`ModelThinkingLevel`) | 源码中不存在 `Ultra` 枚举变体或别名，最高推理档位为 `Xhigh` / `Max`。 |
| 认证体系（9 种 OAuth、系统钥匙串、环境变量、`$ENV`/`!cmd`、Device Code） | **`完整实现`** | `crates/kiana-ai/src/auth/oauth/mod.rs`、`crates/kiana-config/src/auth/keyring/mod.rs`、`crates/kiana-coding-agent/src/{cli/auth_command.rs,device_auth_cli.rs}` | 已接入 `kiana auth`、`kiana login --device-code`、`/login`、`/logout` 及 Linux `secret-tool`/macOS `security`/Windows Credential Manager。 |
| 自动重试、过载模型故障转移（`--fallback-model`）与 Fast Mode（`/fast`） | **`完整实现`** | `crates/kiana-session/src/agent_session/{fallback_models.rs,fast_mode.rs}`、`crates/kiana-ai/src/utils/retry.rs` | 连续 3 次 529/过载自动剥离厂商思考签名并切换备用模型；`/fast` 接入会话与 TUI。 |
| 上游中转网关池（`UpstreamGatewayPool`: NewApi/Sub2Api） | **`部分实现`** | `crates/kiana-ai/src/api/upstream_gateway.rs` | **仅库级实现**，未接入 `ModelRuntime` 或配置层。 |
| 企业网络（HTTP/SOCKS5 代理、私有 CA、mTLS）与分层计费统计 | **`完整实现`** | `crates/kiana-core/src/http_dispatcher.rs`、`crates/kiana-ai/src/models/cost.rs`、`crates/kiana-coding-agent/src/stats_cli.rs` | 全局生效：支持 `socks5://`/`socks5h://`、`http.caFile`/`NODE_EXTRA_CA_CERTS`、`CLAUDE_CODE_CLIENT_CERT/KEY` 与阶梯费率/1h 缓存 2x 计费。 |

### 3.5 Tool、MCP、Skill、Extension

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| 内置核心与会话工具集（22+ 工具） | **`完整实现`** | `crates/kiana-tools/src/index.rs`、`crates/kiana-session/src/agent_session/{builtin_tools,plan_tools,ask_user,tool_registry}.rs`、`crates/kiana-coding-agent/src/{git_tools,web/mod}.rs` | 核心 10+1：`read`、`bash`、`powershell`、`edit`（可按模型动态替换为 `apply_patch`）、`write`、`grep`、`find`、`ls`、`notebook_edit`、`lsp`（需配 `tools.lsp.servers`）；会话内建 12：`update_plan`、`TodoWrite`、`EnterPlanMode`、`ExitPlanMode`、`AskUserQuestion`、`task`/`task_send`/`task_wait`/`task_interrupt`/`task_resume`、`skill`、`StructuredOutput`；内建扩展/CLI：`codemode`、`tool_search`（BM25）、`mcp__*`、`git_status`、`git_diff`、`web_search`、`web_fetch`（opt-in，3 层 SSRF 防护）、IDE 工具。 |
| MCP 客户端（stdio/Streamable HTTP/SSE 回退、OAuth PKCE/DCR/CIMD、懒加载、工具/资源/提示、治理与 stdio 沙箱） | **`完整实现`** | `crates/kiana-mcp/src/`、`crates/kiana-builtin-extensions/src/mcp/`、`crates/kiana-config/src/mcp_governance.rs` | 端到端接入 `kiana mcp`、`/mcp`、`/mcp__<srv>__<prompt>`、治理黑白名单与 `SandboxManager` stdio 隔离。 |
| MCP 现代双向原语（Elicitation `elicitation/create`、Sampling `sampling/createMessage`） | **`部分实现`** | `crates/kiana-mcp/src/client/subscriptions/modern.rs`、`crates/kiana-builtin-extensions/src/mcp/runtime.rs` (`connect_once`) | **仅 `kiana-mcp` 库级支持**；宿主 `connect_once` 未注册 elicitation 与 sampling 回调。 |
| Skills（`SKILL.md`）、Prompt 模板、分层规则（`AGENTS.md`/`CLAUDE.md`）、`@` 导入与包管理（`npm`/`git`/`local`） | **`完整实现`** | `crates/kiana-resources/src/{skills/,prompts/,loader/instructions.rs,loader/instruction_imports.rs,package/}`、`crates/kiana-coding-agent/src/package_manager_cli.rs` | 全链路接线：支持 `SKILL.md` 丰富 frontmatter（`allowed-tools`/`model`/`effort`/`context: inline\|fork`/`hooks`/`paths`）、TTL 激活、子目录规则与 `@` 导入（深 5/上限 64/环检测）。*注：默认规则文件名不含 `KIANA.md`（需在 `instructions.files` 显式配置）。* |
| 集中式扩展/资源市场（Kiana Hub） | **`尚未实现`** | `crates/kiana-resources/src/package/parse.rs` (`ParsedSource::{Npm, Git, Local}`) | 仅支持 npm、Git 与本地路径，无 Hub 注册表/市场协议。 |
| 内嵌 QuickJS + `oxc` TypeScript 扩展引擎、22 虚拟模块与 `/reload` 热重载 | **`完整实现`** | `crates/kiana-extensions/src/`、`crates/kiana-ext-api/src/` | 零 Node.js 直接转译并执行 TS 扩展，支持代数热重载与 QuickJS `WebAssembly`。*注意 `ExtensionUiContext` 仅在 TUI 完整可用，HTTP Desktop 端未桥接（见第 5.6 节）。* |
| 独立 WASM 插件宿主（`WasmPluginHost`） | **`部分实现`** | `crates/kiana-extensions/src/wasm_host/mod.rs` | **仅库级实现**，未接入 `DefaultResourceLoader` 与 CLI 扩展发现链路。 |
| Hooks 系统（15 类事件、matcher + `if`、`command`/`http`/`prompt`、`updatedInput` 重校验、Fail-Closed、子代理继承） | **`完整实现`** | `crates/kiana-hooks/src/lib.rs`、`crates/kiana-session/src/agent_session/{hooks,hook_runtime,tool_policy,config_watch,subagent}.rs`、`crates/kiana-interactive/src/components/hooks_dialog.rs` | 15 类事件全接线，修改参数后重跑安全底线与权限引擎，项目 Hook 需经 `/hooks` 审批信任，子代理经 `SubagentParentContext.run_hook` 继承。 |
| 编程式工具调用 CodeMode / PTC（`wasmtime` + QuickJS-WASI） | **`完整实现`** | `crates/kiana-codemode/src/{lib,wasm}.rs`、`crates/kiana-builtin-extensions/src/codemode/index.rs` | 作为内建 `codemode` 工具接线，支持 `inline`/`worker`/`remote` 与确定性回放；*盘缓存 `disk_cache` 仅限 Linux；`cloudflare.rs` 为 `仅有接口` 恒错占位*。 |

### 3.6 权限、安全与审批

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| `PermissionEngine`（4 模式、deny 优先、17 凭据前缀安全底线、灾难命令拦截、`.git`/`.kiana` 保护、复合命令解析、审批卡与总是允许） | **`完整实现`** | `crates/kiana-permissions/src/{policy,sensitive,shell,approval}.rs`、`crates/kiana-session/src/agent_session/{tool_policy,approval,permissions_api}.rs`、`crates/kiana-interactive/src/render_core/approval.rs` | 端到端接线（含非 CSI-u 审批兼容、`--yes`、`--permission-prompt-tool stdio`、`/permissions` 编辑面板、拒绝日志 `.audit.jsonl`）；无 UI 默认 fail-closed。 |
| Workspace / Project Trust 信任门控 | **`完整实现`** | `crates/kiana-config/src/trust/`、`crates/kiana-interactive/src/components/trust_selector.rs`、`desktop/ui/src/ide/LiveWorkbench.tsx:443-456` | CLI/TUI 与 Desktop IDE 均已接入；未信任工作区冻结项目设置、Hook、`.kiana/agents/*.md`、项目 MCP、HTTP LSP 与 PTY 终端。 |
| OS 进程级沙箱（Linux bwrap+seccomp+WSL2+ManagedProxy / Landlock；macOS Seatbelt） | **`完整实现`**（Linux/macOS）/ **`尚未实现`**（Windows 原生） | `crates/kiana-sandbox/src/{bwrap.rs,proxy.rs,landlock.rs,landlock_read.rs,seatbelt/}`、`crates/kiana-session/src/agent_session/sandbox_config.rs` | 接入 `bash`/`write`/`edit`/MCP stdio/HTTP PTY 与 `/sandbox`；Landlock 发出降级提示（不支持根目录内挖空 `.git`/无出网代理）；Seatbelt 无出网代理；Windows 原生返回 `Backend::Unavailable`（要求 WSL2 或 `--no-sandbox`）。 |
| 会话级 `ApprovalBroker`（追加式 JSONL、`argsDigest` 绑定、TTL、first-wins）与 HTTP CAS 审批 | **`完整实现`** | `crates/kiana-session/src/approval_broker.rs`、`crates/kiana-rpc-print/src/v3_control/live_adapter/approval.rs` | 接入 Work 审批与 Desktop 内联审批卡；*注：`v3_control/live_adapter` 仅实装 `AllowOnce`/`Deny`，`AllowAlways` 返回 `E_FEATURE_DEFERRED`*。 |
| Secret Shield 凭据防护与脱敏 | **`部分实现`** | `crates/kiana-permissions/src/sensitive.rs`、`crates/kiana-rpc-print/src/daemon/ide/git/commit/shield.rs`、`crates/kiana-coding-agent/src/doctor/bundle.rs`、`crates/kiana-export/src/index.rs` | 已在敏感路径拦截、Desktop `git/commit` 扫描、`doctor --bundle`、HTML 导出与记忆同步中实装；**但缺少对通用 LLM 提示词与工具实时 stdout/stderr 的统一 Secret Shield 拦截中间件**。 |
| Cedar 策略引擎、OAP Ed25519 通行证、工具栅栏与 D4 `approval_v3`/`egress` | **`部分实现`** | `crates/kiana-permissions/src/{cedar_engine,oap_passport,tool_fence}.rs`、`crates/kiana-session/src/work_d4/{approval_v3,egress,trust}.rs` | **全部仅库级实现**，`AgentSession::before_tool_call` 仅调用 `PermissionEngine`，未接入以上引擎。 |
| 本地 Daemon 安全边界（回环绑定、Host/Origin 校验、Bearer Token、30s 一次性 Ticket、配对码、限流） | **`完整实现`** | `crates/kiana-rpc-print/src/daemon/security.rs`、`crates/kiana-host/src/http.rs`、`crates/kiana-rpc-print/src/daemon/ide/paths.rs` (`Directory::pin`) | 端到端接线；含 Linux `openat(O_NOFOLLOW)` 防符号链接 TOCTOU 竞态与 `.git` 目录读写拦截。 |

### 3.7 文件操作与代码编辑

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| `read`（分页、图片、PDF、Jupyter `.ipynb`、AST 截断折叠、`ReadStateRegistry` 读后写防并发冲突） | **`完整实现`** | `crates/kiana-tools/src/{read.rs,read/registry.rs,ast_truncate.rs,pdf.rs,notebook.rs}` | 全链路接入 `AgentSession`，对 `.rs`/`.ts`/`.tsx`/`.js`/`.py` 超限读取执行 `tree-sitter` 函数体折叠，并校验五重文件指纹防止覆盖外部并发修改。 |
| `edit`（多点编辑、Unicode/模糊归一化匹配、并发写队列）、`write`、`notebook_edit` | **`完整实现`** | `crates/kiana-tools/src/{edit.rs,multi_edit.rs,write.rs,notebook_edit.rs,file_mutation_queue.rs,atomic_write.rs}` | 原子落盘并按规范路径串行化并发修改；支持外连 IDE `DiffBroker` 审阅。 |
| `apply_patch`（Codex 风格多文件原子补丁 + 回滚） | **`完整实现`**（JSON schema）/ **`尚未实现`**（`freeform`） | `crates/kiana-tools/src/apply_patch.rs` (`FREEFORM_DIAGNOSTIC`)、`crates/kiana-session/src/agent_session/builtin_tools.rs` | 命中 `tools.apply_patch.models` 自动替换 `edit` 并接入路径权限校验；开启 `freeform: true` 明确报未实现诊断。 |
| Diff 查看与逐块留/拒/撤销（TUI `/diff` + Desktop `@pierre/diffs` + Monaco 409 三方合并） | **`完整实现`** | `crates/kiana-interactive/src/interactive_mode/commands/diff.rs`、`crates/kiana-ui-kit/src/{diff,diff_word}.rs`、`crates/kiana-rpc-print/src/daemon/ide/git/{diff,hunk}.rs`、`desktop/ui/src/ide/editor/MonacoMerge.tsx` | TUI 支持全屏分栏 + CJK 词级 diff；Desktop 支持 `@pierre/diffs`、逐块 `accept`/`revert`/`stage`/`unstage` + 10 步 undo、ETag 冲突三方合并。*局限：`scope=work:<uid>` 返回空，`group=logical` 仅按一级目录分组，无块移动检测。* |
| Shadow-Git 私有检查点与三粒度回退（`/rewind`、`/undo`、`/restore`） | **`完整实现`** | `crates/kiana-session/src/checkpoint/mod.rs`、`crates/kiana-session/src/agent_session/rewind.rs` (`RewindMode::{CodeOnly, ConversationOnly, CodeAndConversation}`) | 交互 CLI 默认开启 `checkpoints_only`；写工具前在私有 `repo.git` 建快照，支持三粒度回退及会话失败时的代码原子回滚。 |
| 显式 `lsp` 工具与 Desktop Monaco LSP 桥接 vs 编辑后自动 LSP 诊断回喂 | **`完整实现`**（显式工具 & Monaco）/ **`尚未实现`**（自动编辑回喂） | `crates/kiana-lsp/src/`（21 预置服务器）、`crates/kiana-tools/src/lsp.rs`（`default_active: Some(false)`）、`crates/kiana-rpc-print/src/daemon/ide/lsp_bridge/`、`crates/kiana-session/src/agent_session/tool_policy.rs` | Desktop IDE 自动发现 21 种语言服务器并推送诊断/补全/跳转/重命名；Agent `lsp` 工具默认关闭且需手配 `tools.lsp.servers`；`after_tool_call` **不会**在 `edit`/`write` 后自动拉取 LSP 诊断回喂模型。 |

### 3.8 后台任务与并行执行

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| 后台 `bash`（磁盘持久输出、日志、并发限流、`/tasks` 管理）vs 后台交互式 PTY | **`完整实现`**（管道）/ **`尚未实现`**（后台 bash PTY） | `crates/kiana-session/src/background/mod.rs`、`crates/kiana-session/src/agent_session/tool_registry.rs` (`wrap_bash_background`)、`crates/kiana-interactive/src/cockpit/tasks/mod.rs` | 开启 `continuity.background` 后支持 `bash(background=true)` 与 `/tasks` 管理，但基于非 PTY 管道；Desktop `POST /terminals` 的 `kind: "bg_task"` 返回 `404`。 |
| 后台子代理（`task(run_in_background=true)` 与控制工具族） | **`完整实现`** | `crates/kiana-session/src/subagent/task_tool.rs`、`crates/kiana-session/src/agent_session/work_lifecycle/background.rs` | 开启 `continuity.background` + `work` 后在 `LocalSet` 并发执行并至少一次通知回传；未开启时显式报错不静默退回前台。 |
| 单轮多工具并行调度（`ToolScheduler`） | **`完整实现`** | `crates/kiana-agent-core/src/agent_loop/tool_scheduler.rs` (`DEFAULT_MAX_TOOL_CONCURRENCY = 8`) | 连续只读/共享安全工具并发执行（最多 8），独占工具加屏障，最终按模型调用顺序落盘结果。 |
| Git Worktree 并行管理（`--worktree`、`kiana worktree`、`/worktree`、子代理隔离） | **`完整实现`**（CLI/TUI/Subagent）/ **`仅有接口`**（Desktop HTTP `create_worktree`） | `crates/kiana-coding-agent/src/worktree_cli.rs`、`crates/kiana-session/src/integrations/worktree.rs`、`crates/kiana-rpc-print/src/daemon/ide/mod.rs` | CLI/TUI/子代理具备完整创建/列表/清理/租约管理；但 Desktop HTTP `POST /api/v1/spaces/open` 传入 `create_worktree` 返回 `501 E_NOT_SUPPORTED`。 |
| 远端执行守护 `kiana-env`（SSH 断线保活/重连）与 Docker/MicroVM 部署 | **`部分实现`**（SSH 独立守护与客户端库）/ **`仅有接口`**（Docker/MicroVM） | `crates/kiana-env/src/{cli.rs,detached.rs}`、`crates/kiana-env-client/src/{ssh/mod.rs,deployment.rs}` (`DeploymentKind::{Local, Ssh, Docker, MicroVm}`) | `kiana-env` 与 `kiana-env-client`（SSH）已写成独立 crate，但 **`kiana-env-client` 未被 `kiana-coding-agent` 或 `kiana-session` 依赖**（无 CLI/TUI 入口）；`Docker`/`MicroVm` 仅为枚举变体，无任何实现。 |

### 3.9 上下文与记忆管理

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| 7 层 `DYNAMIC_BOUNDARY` 系统提示词（静态前缀缓存 + 动态后缀） | **`完整实现`**（主会话 & Fleet）/ **`尚未实现`**（标准子代理） | `crates/kiana-resources/src/system_prompt/layered.rs`、`crates/kiana-session/src/agent_session/tool_loadout.rs:465-484`、`subagent/runtime/prompt.rs:64-87` | 主会话已接入（但固定 `AgentPrecision`）；Fleet 已按角色接入；标准子代理仍走旧拼接路径。 |
| Context X-Ray（5 桶分布、7 层视图、4 类 Cache Miss 归因、pin/排除记忆） | **`完整实现`**（Desktop HTTP）/ **`部分实现`**（TUI 只读） | `crates/kiana-session/src/cockpit_projection/{context_xray,cache_ledger}.rs`、`crates/kiana-rpc-print/src/daemon/context_feed.rs`、`crates/kiana-interactive/src/interactive_mode/cockpit_inspector.rs:222` | Desktop 具备完整实时可视化与 `/context/pin`、`/context/exclude-memory` 控制；TUI `/context [all\|inspect]` 与 Inspector `Context` 页仅只读展示，交互控制句柄被丢弃。 |
| Prompt Cache 工程、Cache Warmer 与缓存浪费归因 | **`完整实现`** | `crates/kiana-ai/src/cache_engineering.rs`、`crates/kiana-config/src/cache/warmer.rs`、`crates/kiana-session-core/src/cache_stats.rs` | 已接入会话用量统计、`/usage`、`/session` 与 TUI 缓存失效提示。 |
| 上下文压缩（工具预修剪、结构化摘要、恢复附件、门控冷却、`/compact`、`/autocompact`） | **`完整实现`** | `crates/kiana-compaction/src/{pipeline,pruning,recovery,gate,fallback}.rs`、`crates/kiana-session/src/agent_session/compaction.rs` | 端到端接线；*局限：无 LLM 降级摘要仅接入手动 `/compact`，`cliff.rs` 与 3 次 `ptl.rs` 重试未接线，原生增量折叠内核（`R3a-Fold`）`尚未实现`*。 |
| Context Compiler / Concord / 精确失效 / C1–C3 策略（`work_d2`） | **`部分实现`** | `crates/kiana-session/src/work_d2/{compiler,concord,invalidation,strategies}.rs` | **仅库与评测（`work_d2_ablation.rs`）实现**，未接入实时会话请求管线。 |
| 会话/工作 Handoff | **`部分实现`** | `crates/kiana-session/src/fleet/mod.rs` (`POST /api/v1/fleet/handoff`)、`crates/kiana-session/src/panel_commands.rs` | 仅 HTTP `Fleet` 支持代理间 handoff；不存在独立 `/handoff` 命令，`/work handoff` 返回 `ReadUnavailable`。 |
| 本地持久化记忆（Project/User 两层、`memory` 工具、JIT 召回、28 天 TTL/锚点校验、后台两阶段抽取、`/memory`、`kiana memory`） | **`完整实现`**（默认关闭） | `crates/kiana-memory/src/`、`crates/kiana-session/src/memory_wiring.rs`、`crates/kiana-coding-agent/src/memory_cli.rs` | 需通过配置或 `KIANA_MEMORY=1` 开启；开启后完整可用。 |
| 4 层记忆（`DeviceLocal`/`EphemeralSession`）、`/dream` 整理与云端记忆同步 | **`部分实现`** | `crates/kiana-memory/src/{sync_layers,sync_engine,maintenance/dream}.rs` | **全部仅库级实现**，未接入 `/memory`、`kiana memory`、`kiana sync` 或独立 `/dream` 命令。 |

### 3.10 历史记录、恢复与持久化

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| JSONL v3 会话存储、跨进程单写者锁与管理 CLI（`kiana sessions <list\|doctor\|repair\|purge>`） | **`完整实现`** | `crates/kiana-session-core/src/{session_manager/,session_writer_lease.rs}`、`crates/kiana-coding-agent/src/sessions_cli.rs` | 每次追加均 `fsync`，支持健康检查、损坏修复与过期清理。 |
| Durable JSONL 账本（Work 记录与后台任务日志） | **`完整实现`** | `crates/kiana-session/src/durable_store.rs`、`crates/kiana-durable/src/storage/jsonl/` | 硬编码启用 `fsync: true` + `owner.lock` + 崩溃尾部截断恢复。 |
| SQLite 持久化后端（`kiana-durable` `sqlite` feature） | **`部分实现`** | `crates/kiana-durable/src/storage/sqlite/`、`crates/kiana-session/Cargo.toml` | **未启用的可选特性**，生产运行时 100% 为 JSONL 存储。 |
| 会话续接、恢复、导入、分支、崩溃自愈（`-c`/`-r`/`--fork`/`--session`/`startup_recovery`） | **`完整实现`** | `crates/kiana-coding-agent/src/cli/args.rs`、`crates/kiana-session-core/src/recovery.rs`、`crates/kiana-session/src/agent_session/startup_recovery.rs` | 启动自动修补悬空 `toolCall`、两阶段重放中断提示、终结孤儿 Work。 |
| 11 层配置、MDM（macOS/Win）、Profile 继承、Schema、迁移、备份回滚与热重载（`kiana config`、`kiana protocol migrate`） | **`完整实现`** | `crates/kiana-config/src/settings/`、`crates/kiana-coding-agent/src/{cli/settings_command.rs,protocol_cli.rs}` | `kiana config get\|set\|unset\|explain\|validate\|schema\|backups\|rollback` 与 `notify` 热重载全接线。 |
| 零落盘阅后即焚模式（`--ephemeral`） | **`完整实现`** | `crates/kiana-coding-agent/src/ephemeral.rs`、`crates/kiana-coding-agent/src/app/{bootstrap,modes}.rs` | 强制内存会话、清零凭据、禁用记忆/扩展/MCP/工具/Hook/遥测/更新并拦截有状态子命令。 |
| 云同步（`kiana sync`）与远程 Worker Mesh 连接（`kiana connect`） | **`部分实现`** | `crates/kiana-coding-agent/src/{sync_cli.rs,connect_cli.rs,connect_cli/local_read.rs}` | `kiana sync` 仅输出离线 JSON 报告（0 网络请求、0 写盘）；`kiana connect` 仅允许本地只读 ≤4 KiB UTF-8 文件，拒绝写/执行/联网任务。 |

### 3.11 验证、产物与报告

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| 四层验收模型与确定性验证门禁（`/work verify`、`kiana work check --ci`、`kiana work audit`） | **`完整实现`** | `crates/kiana-session/src/{acceptance.rs,subagent/verify.rs,agent_session/work_api.rs,work_ops.rs}`、`crates/kiana-coding-agent/src/work_cli.rs` | 绑定冻结准则哈希、主机工具摘要与 git 版本；*重要实战缺陷：`WorkEvidence` 原始输出超过 8 KiB 会丢弃，导致真实大测试输出验证掉入 `Unverifiable`（见第 6.8 节）*。 |
| 独立洁净工作区 Verifier（`work_d3`：`SUITE_RAN`、`SpecTestConflict`、组合验收）与多 Critic 评审 | **`部分实现`** | `crates/kiana-session/src/work_d3/`、`crates/kiana-session/src/verification/critic.rs` | **仅库与评测（`work_d3_acceptance_bench.rs`）实现**，未接入 `AgentSession::verify_work` 或 `/work verify`。 |
| 工具大输出溢出产物仓库（`ArtifactStore`） | **`完整实现`** | `crates/kiana-core/src/artifact_store.rs`、`crates/kiana-session/src/agent_session/tool_registry.rs` | 包装所有内置与扩展工具，超限输出落盘并返回 JSON 大纲或中段截断预览。 |
| 会话导出（HTML / JSONL / Markdown / 纯文本） | **`完整实现`**（HTML/JSONL）/ **`部分实现`**（MD/TXT） | `crates/kiana-export/src/index.rs`、`crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs` | 自包含离线 HTML（含 CJK 排版与工具渲染）与 JSONL 已接入 `--export`/`/export`；`export_to_markdown` 与 `export_to_plain_text` 仅存在于库层，未暴露到命令行或斜杠命令。 |
| 会话分享（`/share`：Radius / 私有 GitHub Gist） | **`完整实现`** | `crates/kiana-interactive/src/session_share.rs` | 上传前弹脱敏预警与确认摘要（默认聚焦 Cancel），支持 `gh gist create` 与 Radius 上传。 |
| 脱敏诊断归档（`kiana doctor --bundle` & `--bundle-preview`） | **`完整实现`** | `crates/kiana-coding-agent/src/doctor/{command,bundle}.rs` | 生成自动脱敏 ZIP（清单、诊断项、日志、脱敏报告），CLI 与无头可用。 |
| OTLP 遥测与跨会话用量统计（`kiana stats`、`/stats`、`/cost`、`/usage`） | **`完整实现`** | `crates/kiana-telemetry/src/otel.rs`、`crates/kiana-coding-agent/src/stats_cli.rs` | 默认零外发；显式配置 OTLP 后上报 traces/metrics/logs，内容采集默认关闭。 |

### 3.12 其他实际存在的功能

| 功能项 | 实现状态 | 源码证据（路径与符号） | 事实依据（接线与边界说明） |
|---|---|---|---|
| CLI 自更新（`kiana update --self`）与 Ed25519 验签 | **`完整实现`**（SHA-256 更新）/ **`部分实现`**（Ed25519 仅桌面库） | `crates/kiana-coding-agent/src/self_update/mod.rs`、`crates/kiana-desktop-core/src/update_policy.rs` (`Ed25519SignatureVerifier`) | **与文档重要差异**：CLI 自更新仅校验 `SHA256SUMS`，**不做 Ed25519 验签**；Ed25519 验证逻辑仅存在于 `kiana-desktop-core`。 |
| 多协议运行模式（`print`/`json`/`stream-json`/`rpc`/`acp`/`--serve`/`kiana-host --protocol wp21\|acp\|http`） | **`完整实现`** | `crates/kiana-coding-agent/src/app/modes.rs`、`crates/kiana-rpc-print/src/`、`crates/kiana-host/src/` | 三核心二进制（`kiana`/`kiana-rpc`/`kiana-host`）全量支持；*注：ACP 仅实现 Server（被外部 IDE 调用），反向 ACP Client 纳管外部代理`尚未实现`*。 |
| 三语言官方无头 SDK（Rust / TypeScript / Python） | **`部分实现`** | `crates/kiana-sdk/`、`sdks/typescript/`、`sdks/python/` | 均已实现并可驱动 `kiana --print --input-format stream-json --output-format stream-json`（默认只读、结构化输出、权限回调、CI 退出码）；**但均不支持连接 `kiana-host` HTTP/WS/WP21/ACP，且三语言暴露的 `custom_tools`/`call_host_tool` 在 `kiana` 运行时侧完全未实现**。 |
| 评测运行器（`kiana-evals`） | **`完整实现`** | `crates/kiana-evals/src/` (`native`/`docker`/`legacy-docs-ab`/`ci-redteam`/`momento-bench` + 消融库) | 独立可执行目标，含本地/Docker 评测与红队安全套件。 |
| 首次启动引导向导 | **`完整实现`** | `crates/kiana-interactive/src/interactive_mode/cockpit_first_run.rs`、`crates/kiana-coding-agent/src/app/startup_session.rs:170-173` | 现行交互式启动跳过旧预启动弹窗（`FirstTimeSetupComponent` 为死代码），改由会话内 `BottomMode::FirstRun` 完成本机模型探测、登录与配置；Desktop 由 `ModelsSettings` + 信任横幅引导。 |
| 界面国际化 i18n（`en` / `zh-CN` / `en-XA`） | **`部分实现`** | `desktop/ui/src/i18n/{en,zh-CN}.json`、`crates/kiana-interactive/src/workbench/operations/i18n.rs` | Desktop UI 与 TUI Cockpit/Workbench/ModelManager 完整双语；但 TUI 旧弹窗、斜杠命令输出与 CLI `--help`/报错仍为英文。 |
| 主题系统（11 套内置主题 + `system` OKLab 自适应 + 热重载） | **`完整实现`** | `crates/kiana-theme/src/{assets,system_theme,theme_controller}.rs` | 含 JetBrains `islands-dark`/`islands-light`、`catppuccin`、`tokyonight`、`github-dark`、`nord`、`daltonized-dark`、`high-contrast`、`dark`、`light`、`system`（DEC 2031 实时跟随）；*不含 OpenCode 主题集*。 |
| 内置 Cron 无人值守调度器 | **`完整实现`** | `crates/kiana-coding-agent/src/cron/mod.rs`、`crates/kiana-coding-agent/src/app/background.rs` (`maybe_start_cron`) | 通过 `KIANA_CRON` / `settings.cron` 启动，支持 5 字段 cron/ISO-8601/间隔任务与沙箱脚本/会话回合派发。 |
| 外连 IDE 协同（`~/.kiana/ide/<port>.lock` MCP HTTP、上下文同步、DiffBroker、`/ide`） | **`完整实现`** | `crates/kiana-coding-agent/src/ide/mod.rs`、`crates/kiana-coding-agent/src/app/background.rs` (`connect_startup_ide`) | CLI 启动自动发现外部 IDE 锁文件并建立 MCP Streamable HTTP 协同（接收编辑上下文、发起 `openDiff` 审阅）。 |
| Git / PR / 审查辅助斜杠命令（`/commit`、`/pr`、`/review`、`/security-review`、`/init`、`/bug`、`/release-notes`、`/changelog`、`/copy code`） | **`完整实现`** | `crates/kiana-session/src/integrations/commands/mod.rs`、`crates/kiana-interactive/src/interactive_mode/commands/` | 均已接入 TUI 与会话提示词分发。 |

---

## 4. 当前 TUI 实现

### 4.1 技术栈与代码结构

#### 100% 自研原生终端渲染引擎（零 `ratatui` / `crossterm`）
- **底层终端 I/O（`crates/kiana-tui/src/`）**：
  - `terminal.rs`（2,260 LOC）：`ProcessTerminal` 直接处理 Unix raw mode、`ioctl(TIOCGWINSZ)`/`SIGWINCH`、Windows Console VT（`windows-sys`）、Kitty 键盘协议协商（`\x1b[?u` → `\x1b[>7u` / `\x1b[<u`）、bracketed paste（`\x1b[?2004h/l`）、焦点上报（`\x1b[?1004h/l`）、同步输出帧（`\x1b[?2026h/l`）与 DEC 2031 终端明暗主题通知。
  - `native/mod.rs`（539 LOC）：原生平台剪贴板与修饰键层（Linux `x11rb`、macOS `objc2-app-kit`、Windows `windows-sys`），支持 OSC 52 回退（`clipboard.rs`, 297 LOC）。
  - `stdin.rs`（840 LOC）与 `keys.rs`（2,680 LOC）：`StdinBuffer` 解析分片 VT/CSI/OSC/DCS/APC/SGR-mouse 序列，`keys.rs` 解码 Kitty CSI-u + xterm `modifyOtherKeys` + 传统转义键。
  - `text.rs`（3,280 LOC）：自建 Unicode 17.0 East Asian Width 宽度表与内嵌 ICU 78.3 东南亚/中日词典（`cjdict`/`thaidict`/`laodict`/`khmerdict`/`burmesedict`），提供 ANSI 感知的 `visible_width`/`grapheme_width`/`wrap_text_with_ansi`/`slice_by_column`。
  - 语法高亮由 `crates/kiana-core/src/syntax_highlight.rs`（`syntect` + 7 份补充语法，含 512 KiB / 10,000 行 / 4 KiB 行安全预算）提供，Markdown 由 `pulldown-cmark` 渲染。
- **双渲染引擎（共享 `Tui` trait，`crates/kiana-tui/src/tui/mod.rs` + `render_schedule.rs` 帧合并节流）**：
  1. **主屏差分渲染引擎 `TuiMainScreen`**（`crates/kiana-tui/src/main_screen.rs`, 1,940 LOC，**默认模式 `TuiMode::Regular`**）：直接在终端主屏输出以保留原生滚屏历史；维护 `previous_lines`/`hardware_cursor_row`，计算 `[first_changed, last_changed]` 脏区间，包裹 `\x1b[?2026h/l` 同步输出并按 1 MiB UTF-16 安全分块写出；包含 8 种清屏回退条件（宽变、高缩、脏行滚出视口顶部等）；通过 `CURSOR_MARKER`（`\x1b_pi:c\x07`）将硬件光标精确置于输入位，使系统中文 IME 候选窗跟随光标；经 `composite_line_at` 合成弹窗叠加层。
  2. **备用全屏引擎 `TuiAltScreen`**（`crates/kiana-tui/src/alt_screen/{mod,render,selection}.rs`, 1,583 LOC + `layout.rs`, 1,814 LOC）：进入 `\x1b[?1049h\x1b[?7l`，开启 SGR 鼠标与焦点上报，使用自研 Flexbox 求解器（`VStack`/`HStack`/`ScrollView`）逐行差分渲染；通过私有 APC 序列 `\x1b_KIANA-SELECT;...`（`selection_metadata.rs`）标记软换行与 `mark_no_select` 侧边槽，支持无侧栏噪点拖选、多击选词、应用内搜索与 `copy_on_select`。
- **主题体系（`crates/kiana-theme/src/`）**：定义 **64 个语义 Token**（56 基础 + 8 Cockpit 专用：`islandBg`/`pulseBg`/`decisionAccent`/`decisionBg`/`execCellMuted`/`verifyPassed`/`verifyPending`/`staleBadge`）与 **11 套内置主题**（`system` OKLab/OKHSL 自适应对比度主题、`dark`、`light`、JetBrains `islands-dark`/`islands-light`、`catppuccin`、`tokyonight`、`github-dark`、`nord`、`daltonized-dark`、`high-contrast`；**不含 OpenCode 主题集**）。

#### Crate 边界与大文件实盘
分层单向依赖：`kiana-tui` (73.6k LOC) → `kiana-theme` (9.3k LOC) / `kiana-ui-kit` (3.8k LOC) → `kiana-interactive` (95.3k LOC) → `kiana-coding-agent`。
值得架构师注意的巨型单体文件（>1,500 LOC）：`kiana-tui/src/autocomplete.rs`（4,242 LOC）、`kiana-theme/src/theme.rs`（3,692 LOC）、`kiana-interactive/src/interactive_mode/extension_ui/mod.rs`（3,286 LOC）、`kiana-tui/src/text.rs`（3,280 LOC）、`kiana-tui/src/keys.rs`（2,680 LOC）、`kiana-tui/src/terminal.rs`（2,260 LOC）、`kiana-interactive/src/interactive_mode/render.rs`（2,112 LOC）、`kiana-tui/src/main_screen.rs`（1,940 LOC）、`kiana-tui/src/layout.rs`（1,814 LOC）、`kiana-ui-kit/src/diff.rs`（1,771 LOC）、`kiana-theme/src/system_theme.rs`（1,753 LOC）、`kiana-coding-agent/src/cli/startup_ui.rs`（1,747 LOC）、`kiana-interactive/src/tui_renderer.rs`（1,661 LOC）、`kiana-interactive/src/components/model_selector.rs`（1,566 LOC）、`kiana-interactive/src/interactive_mode/commands/mod.rs`（1,511 LOC）。
*历史巨石退役核验*：早年文档提及的 `settings_selector.rs`、`tree_selector.rs`、`easter_egg_3d.rs` **已删除**（仅 `Cargo.toml` 残留空的 `easter-egg = []` feature）；`session_selector.rs`/`config_selector.rs`/`permissions_dialog`/`tasks_dialog` 已缩为 3–6 行 re-export 适配层，指向新的 `cockpit/*` 实现。

---

### 4.2 页面、组件、布局与导航机制

#### 现役布局结构（`initialization.rs`、`terminal_runtime.rs`、`cockpit_surfaces.rs`）
1. **默认主屏模式（`TuiMode::Regular`，新会话与读屏器默认）**：单列垂直 `Container`，自上而下依次挂载：
   - `header_container` → `loaded_resources_container` → `chat_container`（空态 `EmptySessionState`、用户/助手消息、`ToolExecutionComponent`、`BashExecutionComponent`、压缩/分支摘要、以及 Cockpit `ExecCell` [`cockpit/exec_cell.rs`] 与 `DecisionCard` [`cockpit/decision_card.rs`]）→ `pending_messages_container` → `status_container`（`StatusIndicator`）→ `widget_container_above`（扩展组件 + `TodoPanel` + `InlineWorkStrip`）→ **`editor_container`（统一 BottomPane 槽位）** → `widget_container_below` → `footer_container`（`FooterComponent` + 外部状态栏命令）。
   - **BottomPane 槽位（`cockpit/bottom_pane.rs`, `cockpit_bottom.rs`）**就地切换互斥态：`BottomMode::Composer`（`CustomEditor`）/ `Approval`（`render_core/approval.rs`）/ `Steer`（`Alt+S` 纠偏条）/ `FirstRun`（`cockpit_first_run.rs` 会话内首次引导）/ 各类 Selector（`show_selector`）/ 扩展弹窗栈（`extension_dialogs`）。
2. **全屏 / 瞬态 Cockpit 备用屏（`TuiMode::Fullscreen` 或按需切入的 `cockpit_fullscreen_root`，`cockpit_surfaces.rs:72-124`）**：
   - 顶栏 1 行常驻 **Mission Pulse Bar**（`cockpit/pulse_bar.rs` + `cockpit_timeline/pulse.rs`）；
   - 中部左右分栏 `HStack`：左侧主区为 `ScrollView`（`chat_viewport.rs`）+ 底部 Composer/Footer；右侧宽 38 列（**硬阈值：仅当开启且终端宽度 ≥110 列时可见**）为 **Inspector Drawer**（`cockpit/inspector_drawer.rs`），含 4 个 Tab：`Plan` / `Changes` / `Acceptance` / `Context`（`ContextXRay`）。
3. **叠加层（`ui.show_overlay`）**：
   - **Command Palette（`Ctrl+K`）**：`cockpit/command_palette.rs` + `cockpit_palette.rs`（72 列 × 95% 高，含 `Commands` [25 项] / `Models` / `Themes` 实时预览与 Esc 回滚）。
   - **DocumentView（100% × 100%）**：用于 `/diff --fullscreen`（≥110 列双栏对比）、窄屏（<110 列）`/context inspect` 及 `/release-notes all`。
   - **Work Workbench Overlay（`F2` / `F4–F10`）**：`workbench_runtime.rs:179-429` 包装 `WorkbenchBoard`（4 Tab：`Focus`/`Timeline`/`Context`/`Inbox`；8 透视镜：`Board`/`Inbox`/`Approvals`/`Receipts`/`Evidence`/`Budget`/`Decisions`/`Memory`）。
   - **扩展自定义 Overlay**：由 `ExtensionUiContext::custom` 挂载。

#### 活跃组件 vs 死代码/未接线组件盘点
- **确认死代码（仍编译但生产路径不可达）**：`components/first_time_setup.rs`（630 LOC）+ `startup_ui.rs:801-1112`（~310 LOC，已被 `startup_session.rs:170-173` 注释显式跳过）；`render_core/frame.rs`（609 LOC）与 `render_core/transcript.rs`（609 LOC，零生产调用点）；`WorkbenchBoard::mount_alt_screen`（`workbench/core/layout.rs:181`，未调用）。
- **降级/兼容包装组件**：`components/mcp_dialog.rs`（1,426 LOC，仅在内置 MCP 扩展被禁用时作只读兜底）；`components/model_selector.rs`（1,566 LOC，不直接挂载，被 `cockpit/model_manager.rs` 包装并通过 ANSI 刮屏反推状态）。

#### 导航、焦点与主屏↔备用屏瞬态切换机制
- **非劫持抽屉聚焦（`Alt+I`，`cockpit_surfaces.rs:148-211`）**：`Ctrl+B` 打开抽屉时保持 `inspector_focused = false`（焦点留给输入框）；按 `Alt+I` 切换抽屉聚焦后，全局监听器仅拦截 `Escape`、`Left`/`Right`/`Up`/`Down`/`PageUp`/`PageDown` 及 Context X-Ray 的 `Enter`，其余可打印字符直接穿透至输入框。
- **Escape 优先级链（`commands/mod.rs:754-790`）**：① 活跃叠加层 / 审批 / 聚焦抽屉 / 选择器 → ② 中止流式生成并将排队消息退回输入框 → ③ 中止运行中的 `!` bash → ④ 退出 `!` bash 模式并清空输入 → ⑤ 空输入框 500ms 内双击 `Esc` 触发 `settings.doubleEscapeAction`（`Tree` / `Fork` / `Rewind` / `None`）。
- **瞬态主屏↔备用屏切换（`cockpit_surfaces.rs:306-379`）**：在默认 `Regular` 模式下触发 `Ctrl+B`/`Ctrl+K`/全屏文档查看时，调用 `enter_cockpit_screen()` 暂存主屏状态并切入 `Fullscreen`；当抽屉与叠加层全部关闭后，`leave_cockpit_screen_if_idle()` 自动切回 `Regular` 恢复主屏滚屏历史。**注意**：若当前已存在任何 Overlay（如扩展弹窗或 `WorkbenchOverlay`），`switch_tui_mode` 直接返回 `false` 阻止切屏；且 `WorkbenchOverlay` 本身未调用 `enter_cockpit_screen()`。

---

### 4.3 全部命令、快捷键与交互方式

#### 斜杠命令与特殊前缀（`commands/mod.rs:951-1383`）
- **51 个内置斜杠命令（`kiana-core/src/slash_commands.rs` + `commands/mod.rs`）**：`/settings` (`/config`)、`/doctor`、`/scoped-models`、`/model`、`/thinking`、`/export`、`/import`、`/share`、`/bug`、`/copy` (`/copy code`)、`/name`、`/session`、`/context` (`inspect`/`all`/`--json`)、`/diff` (`--fullscreen`)、`/rewind` (`/checkpoint`)、`/undo`、`/side`、`/sessions purge`、`/help`、`/autocompact`、`/status`、`/cost`、`/usage`、`/theme`、`/stats`、`/release-notes`、`/ide`、`/commit`、`/pr`、`/worktree`、`/security-review`、`/review`、`/init`、`/memory`、`/fast`、`/changelog`、`/hotkeys`、`/plan`、`/fork`、`/clone`、`/tree`、`/trust`、`/login`、`/logout`、`/new`、`/compact`、`/reload`、`/debug`、`/resume`、`/quit`。
- **8 个面板命令（`kiana-session/src/panel_commands.rs`）**：`/work`（核心 17 动词 + Workbench 8 透视镜拦截）、`/restore`、`/sandbox`、`/permissions`、`/agents`、`/skills`、`/hooks`、`/tasks`、`/todos`、`/queue`。
- **扩展与资源命令**：`/mcp`、`/llama`、`/mcp__<server>__<prompt>`、`/skill:<name>` 及用户自定义扩展命令/Prompt 模板。
- **其他输入语法**：`@` 模糊文件路径引用（尊重 `.gitignore`，带空格自动加引号）；`!cmd`（执行并注入上下文）/ `!!cmd`（执行不注入上下文）；多行输入（`Shift+Enter` / `Ctrl+J` / `\`+`Enter` / `Ctrl+G` 外部 `$EDITOR`）；大段粘贴自动折叠为 `[Paste #N +M lines]`（`Alt+E` 展开）+ `paste_burst.rs` 防无括号粘贴撕裂；`Ctrl+V`（Win/WSL `Alt+V`）图片/路径/文本多级剪贴板粘贴；`Alt+S` 纠偏、`Alt+Enter`/`Ctrl+Q` 续接队列。

#### 全部 116 项可配置快捷键（`keybindings.json` 全可覆写/解绑）+ 模态快捷键
1. **Cockpit 全局键（5 项，`kiana-config/src/keybindings/cockpit.rs`）**：`Ctrl+B`（Inspector 抽屉）、`Alt+I`（聚焦抽屉）、`Ctrl+K`（命令面板）、`Alt+O`（展开 ExecCell）、`Alt+S`（行内纠偏）。
2. **应用级键（45 项，`kiana-config/src/keybindings/mod.rs:281-475`）**：`Esc`（中断）、`Ctrl+C`（清屏/清空）、`Ctrl+D`（退出）、`Ctrl+Z`（挂起）、`Ctrl+G`（外部编辑器）、`Ctrl+X`（复制消息）、`Alt+Enter`/`Ctrl+Q`（FollowUp）、`Alt+Up`/`Alt+Q`（出队回编辑）、`Ctrl+V`/`Alt+V`（粘图）、`Alt+T`（轮换 Thinking）、`Shift+Tab`（轮换权限模式）、`Ctrl+S`（保存 Thinking）、`Ctrl+P` / `Shift+Ctrl+P`（切换模型）、`Ctrl+L`（选模型）、`Ctrl+O`（展开工具）、`Ctrl+T`（切换思考显示），外加 `/resume` 会话选择器（7 项：`Ctrl+N/P/S/R/D`、`F3`、`Ctrl+Backspace`）、`/scoped-models`（6 项）、`/tree` 树导航（11 项）及 4 个默认未绑定的会话快捷键。
3. **Work Workbench 键（17 项，`kiana-config/src/keybindings/mod.rs:151-169`）**：`F2`（Board）、`F4`（Inbox）、`F5`（Approvals）、`F6`（Receipts）、`F7`（Evidence）、`F8`（Budget）、`F9`（Decisions）、`F10`（Memory）、`Alt+1`..`Alt+9`（快速聚焦 Work 1–9）。
4. **TUI 原语键（49 项，`kiana-tui/src/keybindings.rs`）**：编辑器 24 项（Emacs 光标/删词/yank/undo/展开粘贴）、输入 4 项、列表 6 项、全屏滚动/搜索 15 项（含 `Ctrl+Shift+F` 搜索、`Alt+O`/`Ctrl+\` 开关鼠标捕获）。
5. **硬编码不可配置模态键**：审批卡（`y`/`1` 单次、`a`/`2` 总是、`n`/`3`/`Esc` 拒绝、`d`/`4` Diff、`e` 附纠偏意见，纯 ASCII 单字节完整兼容非 CSI-u 终端）；Workbench 叠加层（`Esc`/`q`、`Tab`、`j`/`k`、`r`）；聚焦抽屉（方向键/`PgUp`/`PgDn`/`Enter`/`Esc`）。
6. **`/hotkeys` 展示遗漏**：`commands/misc.rs:182-340` 完全漏掉了全部 17 项 `app.work.*`、全部 11 项 `app.tree.*`、全部 6 项 `app.models.*`、除 `F3` 外的 `app.session.*` 及 15 项 `tui.altScreen.*` 中的 9 项。

---

### 4.4 状态管理与事件订阅机制

- **单线程 `LocalSet` 与借用防重入**：`InteractiveMode` 包装 `Rc<RefCell<InteractiveModeInner>>`，严禁跨 `.await` 持借用；所有来自 `Component::handle_input` 的副作用通过 `run_after_dispatch`（`tokio::task::spawn_local`，`commands/mod.rs:111-122`）延后派发；`show_selector` 采用身份令牌 `Rc<SelectorToken>` 与一次性 `DisposeSlot` 防止过期异步回调误关新弹窗。
- **五条事件订阅总线**：
  1. `AgentSession::subscribe`（`interactive_mode/events.rs`, 1,428 LOC）：消费 `AgentSessionEvent`（`MessageUpdate` 就地变异并经 `render_schedule.rs` 合并刷新；同步喂给 `CockpitTimeline` 生成 `ExecCell`/`DecisionCard`/`PulseBar` 快照）。
  2. `WorkbenchRuntime`（`workbench_runtime.rs`）：经 `refresh_scheduled` 合并异步刷新，并用单调递增 `watermark_seq` + `session_id` 丢弃乱序旧投影。
  3. `StatusLineRuntime.inspector`（`status_line.rs` + `cockpit_inspector.rs`）：挂接 `Agent` 的 `prepare_request`/`transform_context`/usage 订阅，驱动右侧抽屉的 `Plan`/`Changes`/`Acceptance`/`Context`。
  4. `ExtensionUiContext`（`extension_ui/mod.rs`）：经 `UnboundedSender<UiMessage>` + `oneshot` 通道与 LIFO `extension_dialogs` 栈将 `Send + Sync` 扩展回调桥接到 `!Send` TUI。
  5. 取消令牌：`Escape` 触发 `session.abort()`/`abort_bash()`，`/diff` 通过 `diff_task_cancel: Option<CancellationToken>` 取消在途 git 进程（10s 超时 / 16 MiB 上限）。

---

### 4.5 当前存在的 UI/UX 与工程问题（代码实证）

1. **已确认的工程缺陷与内存泄漏**：
   - **ANSI 刮屏黑客与线程局部偷渡**：`CockpitModelSelector::sync_from_rendered`（`cockpit/model_manager.rs:383-402`）竟剥离旧 `ModelSelectorComponent::render()` 输出的 ANSI 码并做字符串匹配（`"Effort:"`/`"思考强度"`/`"› "`）来反推状态，且通过 `thread_local! STAGED_HOST`（`cockpit/model_manager.rs:27-47`）向命令面板偷渡 `ModelRuntime`。
   - **`StatusLineRuntime` 误清空 `InspectorRuntime`**：`status_line.rs:71-75` 在 `statusLine.kind == Command` 且切换会话时直接 `inner.status_line = StatusLineRuntime::default()`，连带销毁内嵌的 `inspector`、`ObservedContext` 及 `_output_language` 弱引用持有者；导致 `cockpit_inspector.rs:402-561` 中 `ACTIVE_OUTPUT_LANGUAGE` 失效，`/settings` 中的输出语言项静默消失。
   - **主题切换与键位重载内存泄漏**：`extension_ui/mod.rs:157-183` 将每次切换的 `Arc<Theme>` 永久压入静态 `HISTORY` 以伪造 `&'static Theme`；`kiana-tui/src/keybindings.rs:36` 重载时直接 `Box::leak`。
   - **每帧全量扫描会话历史**：`components/footer.rs:576-626` 在每次 `render()` 时遍历全部 `session_manager.get_entries()` 重算累计 Token 与费用，无增量缓存。
   - **合成按键循环移光标与静默吞错**：`components/custom_editor.rs:421-437` 靠循环喂入 `"\x1b[D"` 移动光标；`startup_ui.rs:1119-1120` 注释证实 `ExtensionInputComponent` 丢弃 `_placeholder`；`commands/mod.rs:1397, 1426` 用 `let _ = session.prompt(...).await;` 吞掉流式纠偏期间的提交错误。
2. **半成品透明驾驶舱与功能表面分裂**：
   - Context X-Ray 在 TUI 中为只读死胡同（`cockpit_inspector.rs:222` 丢弃 `ContextControls` 句柄，无法 pin/排除记忆），且首轮发模型前始终为空。
   - 存在多套重复界面：**3 套计划/Work 视图**（顶部 `TodoPanel`+`InlineWorkStrip` / 右侧 `InspectorDrawer` / 全屏无主题配色的 `WorkbenchOverlay`）、**3 套模型选择器**（`/model` / `Ctrl+K` / `/scoped-models`）、**3 套主题选择器**（`/theme` / `Ctrl+K` / `/settings`）、**2 套引导向导**（死代码 `FirstTimeSetupComponent` vs 现役 `cockpit_first_run`）、**2 套 MCP 弹窗**。
3. **默认快捷键冲突、焦点分裂与窄屏截断**：
   - 4 项 Cockpit 默认热键直接遮蔽核心 TUI 快捷键：`Ctrl+B` 遮蔽左移、`Ctrl+K` 遮蔽删至行尾、`Alt+O` 遮蔽鼠标捕获切换、`Alt+I` 遮蔽全屏下翻页。
   - `Alt+I` 聚焦 Inspector 后，按下 `j`/`k`/`q`/`1`–`4` 等可打印键会悄无声息输入到底部编辑器草稿中，形成焦点歧义。
   - 宽度 <110 列硬拒打开 Inspector，且缩放变窄时直接强行关闭抽屉并退出全屏（`cockpit_surfaces.rs:21, 395-400`）。
4. **终端兼容与 CJK/选字细微缺陷**：
   - 全仓存在 **4 套互不一致的 `NO_COLOR`/`FORCE_COLOR` 判定逻辑**（`kiana-interactive/src/interactive_mode/lifecycle.rs:109-113` 甚至把空串 `NO_COLOR=""` 当作禁用彩色，违背 no-color.org 规范）。
   - `workbench/core/layout.rs:22, 721` 混用 `unicode_width` 与 `kiana_tui::text::grapheme_width`，在 CJK/Emoji/ZWJ 场景下可能行宽溢出。
   - `commands/mod.rs:1487-1493` 沿用硬编码 UTF-16 偏移切片解析命令参数，脆弱易错。
   - APC 无侧栏选字（`\x1b_KIANA-SELECT`）仅在备用全屏模式生效；默认主屏模式下鼠标拖选仍会带入边框/侧栏并插入硬换行。

---

### 4.6 可复用组件与需要重构的部分

| 分类 | 模块与体量 | 评估结论与具体依据 |
|---|---|---|
| **Tier 1：高内聚、可直接复用** | **`kiana-tui` 核心引擎**（~17k LOC，不含 4,242 LOC `autocomplete.rs`）、**`kiana-theme`**（64 Token + OKLab 自适应 + DEC 2031，需拆分 `theme.rs` 与统一 `color_mode`）、**`kiana-ui-kit`**（12 文件 ~3.6k LOC，含 CJK 词级 diff）、**`kiana-session/src/cockpit_projection`**（663 LOC 纯投影层）、**纯展示 Cockpit 控件**（`pulse_bar`/`exec_cell`/`decision_card`/`context_xray`/`command_palette`/`inspector_drawer`/`bottom_pane`，共 ~1.9k LOC） | 零业务逻辑泄漏、严格接口解耦、已支持 Unicode 17.0/ICU/i18n/Token 化，是未来 TUI 迭代与跨端复用的稳固基座。 |
| **Tier 2：功能在线但高耦合、必须重构** | `cockpit/model_manager.rs` + `components/model_selector.rs`；`cockpit_inspector.rs` + `status_line.rs` + `cockpit/settings.rs`；`extension_ui/mod.rs`（3,286 LOC）；`interactive_mode/{render,events,commands/mod,session}.rs`（6,158 LOC）；`workbench/` + `workbench_runtime.rs`（2,725 LOC）；`footer.rs` & `custom_editor.rs`；`commands/misc.rs` (`/hotkeys`) | 需消除 ANSI 刮屏与 `STAGED_HOST`、把 `InspectorRuntime` 移出 `StatusLineRuntime`、修复 `Arc<Theme>` 泄漏、拆解 `InteractiveModeInner` 上帝结构体、给 `FooterComponent` 加统计缓存、为 `WorkbenchBoard` 接入主题与统一宽度引擎、让 `/hotkeys` 从 `KeybindingsManager` 动态生成。 |
| **Tier 3：死代码/冗余实现（可清理合并）** | `components/first_time_setup.rs` (630) + `startup_ui.rs:801-1112`；`render_core/{frame,transcript}.rs` (1,218)；空 `easter-egg` feature；重复的 3 套主题选择器与 1,426 LOC 兜底 `mcp_dialog.rs`；4 处分裂的 `NO_COLOR` 判定 | 零生产调用或完全重复，保留仅增加维护噪音与架构心智负担。 |

---

## 5. Desktop 与 IDE 支撑能力

### 5.1 Desktop、Web UI 与 Client SDK 现状核查

#### 1. Desktop IDE（`desktop/ui/` + `desktop/src-tauri/` + `crates/kiana-desktop-core/`）— **`AS-IS` / `PARTIAL`**
- **前端真实技术栈（`desktop/ui/package.json`）**：**SolidJS 1.9.20**（非 React！）+ Vite 8.3.5 + TypeScript 6.0.3 + **Tailwind CSS v4** + **`@kobalte/core` 0.13.15** + **`monaco-editor` 0.58.0** + **`@pierre/diffs` 1.7.2** + **`ghostty-web` 0.4.0** + `marked` 18.4 + `fuzzysort` 4.0.2。
- **现役入口 vs 历史死壳（关键事实！）**：
  - `desktop/ui/src/main.tsx` 默认挂载 **`<LiveWorkbench />`**（`src/ide/LiveWorkbench.tsx`, 567 LOC；传 `?lab=1` 时挂载组件隔离画布 `<CockpitLab />`）。
  - 旧 WP22/WP23 壳层 **`desktop/ui/src/App.tsx`**（含 `DesktopApiClient`、`WorkListRoute`/`InboxRoute`/`ApprovalsRoute`/`SettingsRoute`、`WorkConsole`/`DiffReview`/`VNodeView`）**当前完全未挂载**。
  - `<LiveWorkbench />` 已真实接通：多 Space 切换与 Workspace Trust、文件树与多栏分屏 Monaco 编辑器、SHA-256 ETag 并发保存与 409 三方合并（`MonacoMerge.tsx`）、实时 `kiana-lsp` 诊断/补全/跳转/重命名、全仓 `rg` 查找与原子多文件替换+撤销、`@pierre/diffs` 逐块留拒+撤销、Secret Shield 提交、多标签沙箱 `ghostty-web` 终端、`ModelsSettings` 模型管理与探测、Agent 对话/纠偏/审批，以及 `FleetTreePanel`/`WorkflowStepsPanel`/`RoleCharterEditor`/`LiveContextXRay`/`FourLayerAcceptance`。
  - **已核实的 UI 缺口**：`WorkbenchShell` 右栏 `inbox` 页未传入 `inboxPanel`（空占位）；顶栏 `worktree` 仅展示当前分支名、未传 `worktrees`/`onWorktreeChange` 无法切分支或 Worktree；`workList` 只有下拉框没有“新建 Work”按钮。
- **Tauri 2 原生外壳（`desktop/src-tauri/`）**：`tauri = "=2.12.7"`（放在可选 feature `tauri-runtime` 下便于无头测试），打包外部 sidecar `binaries/kiana-host`，配置严格 CSP（仅允许 `ipc:`、`http://127.0.0.1:*`、`ws://127.0.0.1:*`，禁外网与 `eval`），定义两扇窗口（`main` 1440×900 拥有 21 条 IPC 权限；`mini` 640×168 仅授予只读 `detail_read(ReturnView)`）。
  - **运行时启动模式**：`main.rs` 仅启动单个 HTTP Sidecar：`kiana-host --protocol http --listen 127.0.0.1:0 --token-env KIANA_HOST_TOKEN --print-ready-json`；旧 WP21 stdio `actor` 为 `None`，因此 21 个 Tauri IPC 命令中仅 `get_daemon_endpoint`、`pick_folder`、`desktop_state_*`、`window_state` 处于活跃，其余 14 个 WP21 代理命令在 live daemon 模式下失效。
- **是否支持独立浏览器 Web UI 运行**：**支持（`AS-IS`）**。`KianaDaemonClient`（`kianaClient.ts:81-87`）与 `LspBridge`（`lspBridge.ts:117-125`）检测不到 `window.__TAURI_INTERNALS__` 时，自动回退读取 `VITE_KIANA_DAEMON_URL`（仅限回环校验）与 `VITE_KIANA_HOST_TOKEN`，并通过 `POST /events/ticket` 换取 30s 单次票据建立浏览器 WebSocket；目录选择器优雅降级为手输路径弹窗。

#### 2. 三语言 Client SDK（`crates/kiana-sdk/`、`sdks/typescript/`、`sdks/python/`）— **`PARTIAL`**
- 全部采用同一传输架构：**仅支持拉起子进程** `kiana --print --input-format stream-json --output-format stream-json`（安全默认 `--permission-mode read-only`），覆盖多模态、`json_schema` 结构化输出、`initialize`、`can_use_tool` 权限回调、`interrupt`/`end_session`、stderr 64 KiB 尾部捕获与 CI 语义退出码（Python 为同步+后台线程，无 `asyncio`；Rust 额外含 `MockTransport`/`ReplayTransport` 及纯数据类型模块 `gateway`/`identity`/`mesh`/`sync`）。
- **两项核心缺口**：
  1. **三语言 SDK 均不支持连接 `kiana-host` HTTP/WS、WP21 v3 或 ACP**（仅内部 `kiana-rpc-print/src/rpc_client.rs` 提供传统 stdio RPC 客户端）。
  2. **三语言暴露的 `custom_tools` / `toolHandlers` 对真实二进制不可用**：`kiana-headless-protocol` 的 `InitializeRequest` 不传递工具 Schema、`ControlRequestPayload` 无 `CallHostTool` 变体、`headless_stream.rs` 从不注册或回调宿主工具——该功能仅能通过 `MockTransport` 跑通单测。

---

### 5.2 Runtime 对独立客户端连接的全部方式（共 9 种入口）

| 入口命令 / 模式 | 传输协议 | 底层代码路径 | 架构统一性说明 |
|---|---|---|---|
| `kiana-host --protocol http` | 回环 HTTP/1.1 + WS + SSE（`kiana-local-http-v1`, `protocol_schema=3`） | `kiana-host/src/http.rs` → `ide::fleet_api::local_daemon` → `DaemonServer::with_local_http_lsp_and_spaces` | **统一核心**：整合 `DaemonServer` + `V3Dispatcher<LiveAdapter>` + `EventFeed` + 全部 `/api/v1/*` IDE/LSP/PTY/Git/Models/Fleet 路由 |
| `kiana --serve` | 回环 HTTP/1.1 + WS + SSE | `kiana-coding-agent/src/app/background.rs` → `DaemonServer` + `EventFeed` + 可选 `V3Dispatcher` | 共享核心 `DaemonServer`，但**不含 `/api/v1/*` IDE/LSP/PTY/Git/Models/Fleet 路由** |
| `kiana-host --protocol wp21`（默认） | Stdio JSONL（v3 `hello` + 兼容旧 RPC） | `kiana-host/src/wp21.rs` → `kiana_rpc_print::rpc_mode::run_rpc_mode_with_io` → `RpcServer` | 与 `kiana --mode rpc` **完全统一**，内嵌同一 `V3Dispatcher<LiveAdapter>` |
| `kiana --mode rpc` / `kiana-rpc` | Stdio JSONL（33 条传统 `RpcCommand` + 升级 WP21 v3） | `bin/kiana-rpc.rs` → `RpcServer` | `kiana-rpc` 仅前置插入 `--mode rpc`；共享 `RpcServer` + `V3Dispatcher` |
| `kiana-host --protocol acp` / `kiana --mode acp` | Stdio NDJSON JSON-RPC（ACP v1/v2，`agent-client-protocol = 5.6.1`） | `kiana_rpc_print::acp::run_acp_stdio` | 独立于 `V3Dispatcher`/`RpcServer`，每个 `session/new` 创建内存 `AgentSession` |
| `kiana --print --input-format stream-json --output-format stream-json` | Stdio JSONL（`kiana-headless-protocol` v1.0） | `kiana_rpc_print::headless_stream` + `StdioControl` | 独立路径，专供三语言 SDK |
| `kiana --print` / `--mode json` | 单次 stdout（文本 / JSON / JSONL） | `kiana_rpc_print::print_mode` | 独立单次无头路径 |
| `kiana connect --relay <wss://>` | 出站 WS Worker Mesh | `connect_cli.rs` → `kiana_rpc_print::mesh_client` | 独立出站路径（`LocalReadExecutor` 仅只读 ≤4 KiB UTF-8 文件） |
| 外连 IDE MCP（`kiana-coding-agent/src/ide/`） | 回环 MCP Streamable HTTP（发现 `~/.kiana/ide/<port>.lock`） | `ide::{lockfile,protocol,DiffBroker}` | Kiana 作为客户端主动反向连接外部 IDE 插件 |

---

### 5.3 API、RPC、IPC、事件流与状态同步机制

#### 1. HTTP / WS / SSE 全量端点清单（`crates/kiana-rpc-print/src/daemon/`）
- **基础控制面**：`GET /healthz`、`POST /pair`（60s 配对码换 `HttpOnly; SameSite=Strict` cookie）、`POST /rpc`（WP21 v3 单次调用）、`POST /rpc?stream=1`（SSE 订阅 `sessions.subscribe`）、`POST /events/ticket`（签发 30s 来源绑定一次性 WS/SSE 票据；明文 `?token=` 被显式拒绝）、`GET /events/latest?limit=N`、`GET /events`（WS 升级或 SSE，支持 `?since=`/`Last-Event-ID`）。
- **IDE 与多 Space 端点（仅 `kiana-host --protocol http`，契约 `protocol/ide-local-v1.schema.json`）**：
  - Spaces & Trust：`GET /api/v1/spaces`、`POST /api/v1/spaces/open`（*`create_worktree` 返回 `501 E_NOT_SUPPORTED`*）、`POST /api/v1/spaces/{id}/trust`。
  - 文件系统：`GET /tree`、`GET /file`（含 SHA-256 `etag` 与内存态 `agent_hunks`）、`PUT /file`（`expected_etag` CAS，冲突返回 `409 E_ETAG_CONFLICT` 附磁盘内容）、`POST /file-ops`（`mkdir|create|rename|delete`）。
  - 搜索与替换：`GET /search`、`POST /replace`（`dry_run` + `expected_etags` + 10 步 `undo_token`）、`POST /replace/undo`。
  - 上下文控制：`POST /context/pin`、`POST /context/exclude-memory`。
  - Git：`GET /git/status`、`GET /git/diff`（*`scope=work:<uid>` 固定返回空 `{"groups":[]}`*）、`GET /git/blame`、`POST /git/hunk`（`accept|revert|stage|unstage` + 10 步 `undo_id`）、`POST /git/undo`、`POST /git/commit`（强制 `run_secret_shield: true`，临时索引原子提交）。
  - LSP（需 Trust）：`GET /lsp`（WS JSON-RPC 2.0 双向推送诊断）、`POST /lsp/request`。
  - PTY 终端（需 Trust，仅 Linux/macOS，Windows 返回 `503`）：`POST /terminals`（`kind=shell` 可用，*`bg_task` 返回 `404`*）、`GET /terminals/{tid}`（WS 二进制输出 + JSON `input`/`resize`/`interrupt`）。
  - 模型与集群：`GET/PUT /api/v1/models[/active]`（广播 `model.active_apply` 同步所有活跃 Space 会话）、`POST /models/{detect-local|preflight}`、`POST/PUT/DELETE /providers[/{id}[/discover]]`；`GET/PUT/DELETE /agents[/{id}]`、`GET /fleet/tree`、`POST /fleet/{spawn|send|patch|handoff|pause|resume|cancel}`、`GET/POST /tasks`、`GET/PUT/DELETE /charters[/{id}]`、`GET/PUT /workflows[/{id}[/{run|patch_live|replay_node}]]`。

#### 2. WP21 v3（`protocol_schema = 3`）实装率核实（`v3_control/live_adapter.rs`）
`protocol/manifest.json` 与 `protocol/schema.d.ts` 定义了完整 19 个读方法与 31 个 `WorkCommand`，**但在 `LiveAdapter` 真实实现中**：
- **31 个 `WorkCommand` 仅实装 6 个**：`work.archive` 与 5 个 `acceptance.*`（`submit`/`prove`/`replan`/`close_or_reconcile`/`accept_unverified`）；**其余 25 个均返回 `E_FEATURE_DEFERRED`**。
- **读方法大量硬编码空返回**：`decisions.list`/`receipts.list`/`facts.list`/`memory_candidates.list`/`notifications.list` 返回空页；`handoff.get` 返回 `E_HANDOFF_INCOMPLETE`；`receipts.get`/`plan.frontier`/`plan.diff` 返回 `E_NOT_FOUND`。
- `approval.decide` 仅支持 `AllowOnce` 与 `Deny`（`AllowAlways` 返回 `E_FEATURE_DEFERRED`）。

#### 3. 双序列号空间、背压溢出、断连 Resync 与乐观并发（CAS）
- **两套独立单调序列号空间**：
  1. **`V3Dispatcher::Fanout`（`v3_control/fanout.rs`）**：承载 WP21 v3 会话/Work 事件；30s/20 条内 delta 合并；每客户端有界队列满时替换为单条 `overflow(resnapshot_required: true)`，请求早于保留窗口返回 `E_SEQ_GAP`；客户端 `ReplayEngine`（`kiana-desktop-core/src/protocol.rs`）检测到断号/溢出即强制重拉 `foreground.snapshot`。
  2. **`EventFeed`（`event_feed.rs`）**：承载 IDE/Cockpit/Models/Fleet/Workflow 事件；区分 `EventChannel::Durable`（追加写入 `events.jsonl`，内存环上限 4096）与 `Volatile`（流式 delta，不落盘）；慢消费端队列满（4096）触发 `overflow(snapshot_ref: "/events/latest")`，前端 `KianaDaemonClient` 指数退避重连、换新 `/events/ticket` 携带 `?since=` 续传并在 gap 时全量重载。
- **乐观并发与幂等**：`ApprovalDecide` 校验 `decision_seq`（冲突返回 `E_CONFLICT`）；`WorkCommand` 校验 `expected_revision`/`expected_owner_epoch`/`contract_hash`/`expected_repair_generation`/15 字段 `AcceptanceKey`；`FocusUse`/`SessionPrompt` 校验 `expected_focus_epoch`；幂等缓存按 `(principal_id, idempotency_key)` + 规范 JSON SHA-256 校验，载荷不匹配返 `E_IDEMPOTENCY_MISMATCH`。
- **多 Space 路由（`daemon/local_control.rs::LocalSessions`）**：按 `params.space_id` 懒加载非默认 Space 会话，强制要求 Space 已 Trust 且非临时配对客户端。

---

### 5.4 文件系统、终端、Git、LSP、代码索引、AST 与 Diff 能力核查

| 工程能力 | 实际实现状态 | 源码证据与关键局限 |
|---|---|---|
| **文件系统** | **`AS-IS`**（读写/并发锁）/ **`尚未实现`**（IDE `notify` 监听） | HTTP 侧提供树浏览、ETag 读写、原子操作、路径越界与 Linux `openat(O_NOFOLLOW)` TOCTOU 防护、`.git` 隔离；Agent 侧提供 `ReadStateRegistry` 与 `file_mutation_queue`。**关键缺口**：`kiana-core/src/fs_watch.rs`（`notify 8.2`）仅用于主题/设置/`.git/HEAD`/扩展，**`kiana-host --protocol http` 未启动工作区文件监听**——`workspace.fs_changed` 仅在用户经 HTTP IDE 接口修改时发出，**Agent 工具或外部终端改文件不会触发 IDE 实时刷新**。 |
| **嵌入式终端（PTY）** | **`AS-IS`**（Linux/macOS）/ **`尚未实现`**（Windows & `bg_task`） | 后端 `openpty`/`forkpty` + Bubblewrap/Seatbelt 沙箱（上限 16 并发，需 Trust）；前端 `ghostty-web 0.4.0` WASM 多标签终端；Windows 返回 `503`，`kind=bg_task` 返回 `404`。 |
| **Git** | **`AS-IS`**（基础 & 逐块操作）/ **`PARTIAL`**（缺分支/远端/Worktree HTTP 路由） | HTTP 支持 `status`/`diff`/`blame`、逐块 `accept|revert|stage|unstage` + 10 步 undo、Secret Shield 临时索引原子提交；**缺失** branch 列表/切换、push/pull/fetch、stash、merge/rebase 与 `create_worktree`（501）HTTP 接口；CLI 侧 `worktree_cli.rs` 功能完整。 |
| **LSP** | **`AS-IS`**（21 语言预置 & Monaco）/ **`PARTIAL`**（共享池条件限制） | `kiana-lsp` 支持 21 种语言服务器自动发现、崩溃退避重启、15m 空闲回收、9 类查询与事务性 `WorkspaceEditPlan`（含回滚）；Monaco 完整桥接诊断/补全/跳转/重命名。**细微割裂**：`AgentSession::lsp_bridge()` 仅在 `tools.lsp.servers` 显式配置时才初始化并入 `WORKSPACE_POOLS`；未配置时 Desktop 自行自动发现启动独立语言服务器，而 Agent `lsp` 工具报错未配置，二者**未能共享同一 LSP 进程**。 |
| **代码索引与全局搜索** | **`PARTIAL`**（实时 `rg` + 客户端过滤）/ **`尚未实现`**（持久化索引） | 全局文本搜索走 `rg --json`（含纯 Rust 流式回退）+ 原子多文件替换与 10 步 undo；文件快搜靠前端拉全量 `/tree?depth=32` 后 `fuzzysort` 过滤；符号快搜透传 LSP `workspace/symbol`。**全仓无倒排索引、无持久化符号库、无向量/语义代码索引**。 |
| **AST（`tree-sitter`）** | **`PARTIAL`**（仅 `read` 截断折叠） | 工作区仅 `kiana-tools` 依赖 `tree-sitter`（Rust/TS/Python），且**仅私有用于 `ast_truncate.rs`** 在 `read` 超限时折叠函数体；**不用于**符号抽取、AST 搜索、编辑或 IDE 导航。（`oxc_*` 仅在 `kiana-extensions` 用于剥离 TS 类型。） |
| **Diff 引擎** | **`AS-IS`**（3 套并存栈）/ **`尚未实现`**（语义分组 & 块移动检测） | ① Agent `edit_diff.rs` 手写 Myers 行 diff；② TUI `kiana-ui-kit/src/diff_word.rs` 含 CJK 词级行内 LCS；③ Desktop `git diff` + `@pierre/diffs` + `MonacoMerge`。**核验事实**：`group=logical`（`daemon/ide/git/diff.rs:270-294`）仅按**一级目录名分组**（无语义/AST 分组）；**无代码块移动检测**；根 `Cargo.toml` 声明的 `similar = 3.2.1` 未被任何 crate 使用。 |

---

### 5.5 多客户端连接与并发操作支持度

- **HTTP 模式（`kiana-host --protocol http` / `kiana --serve`）**：**支持多客户端同时附着（`AS-IS`）**——最多 128 并发 TCP、16 并发 RPC（64 排队）、单 IP 600 req/min / 单客户端 240 req/min 限流；支持多浏览器标签/窗口同时订阅 `Fanout` 与 `EventFeed`（各自独立有界队列防慢客户端拖垮总线）。
- **Stdio 模式（`wp21`/`acp`/`rpc`/`stream-json`）**：**单进程单客户端**；第二进程打开同一会话文件会被 `SessionWriterLease`（OS 排他锁）拒为 `E_SESSION_BUSY` 且零写入。*隐患*：`kiana-host/src/http.rs:114-135` 打开次级 Space 时若会话文件加锁失败，会**静默降级为 `open_in_memory`**，导致该 Space 对话不落盘。
- **并发写保护**：`V3Dispatcher` 通过单一 `writer: tokio::sync::Mutex<()>` 串行化全部控制面写操作；`LiveTurns` 拒绝重叠的 `session.prompt`（返 `E_SESSION_BUSY`）；IDE 文件/Git 操作由 `Ide::mutation: RwLock<()>` 保护；Agent 编辑按路径走 `file_mutation_queue`；LSP 文档由 `DocumentStore` 引用计数保护，避免多标签页或 Agent 提前触发 `didClose`。

---

### 5.6 Runtime 与 UI 的耦合现状（源码依赖审计）

1. **完全干净的核心层**：`kiana-ai`、`kiana-agent-core`、`kiana-json`、`kiana-headless-protocol`、`kiana-lsp`、`kiana-memory`、`kiana-sandbox`、`kiana-permissions`、`kiana-hooks`、`kiana-codemode`、`kiana-telemetry`、`kiana-durable`、`kiana-chord`、`kiana-mcp`、`kiana-desktop-core`、`kiana-sdk` 均**零 UI/TUI 依赖**。
2. **三处结构性 UI 依赖泄漏**：
   - **L4 底层泄漏**：`crates/kiana-core/Cargo.toml:30` 直接依赖 **`kiana-tui`**（`clipboard.rs` 调用 `kiana_tui::native::get_native_clipboard()`），将 `kiana-tui` 及其原生 GUI 依赖（`x11rb`/`objc2-app-kit`/`windows-sys`）拖入 L4 之上的全部 crate（包括 `kiana-session-core`、`kiana-config`、`kiana-compaction`）。
   - **扩展契约层泄漏**：`crates/kiana-ext-api/Cargo.toml:21,25` 直接依赖 **`kiana-tui` 与 `kiana-theme`**，`ExtensionUiContext` 与 `ToolDefinition` 直接嵌入具体 TUI trait（`Component`/`OverlayHandle`/`EditorComponent`/`Theme`），导致 `kiana-tools`、`kiana-extensions`、`kiana-session`、`kiana-rpc-print` 全部依赖 TUI。
   - **无头宿主反向链接完整 TUI**：`crates/kiana-host/Cargo.toml:13` 依赖 `kiana-coding-agent`，从而间接将整个 95k LOC、48 组件的 `kiana-interactive` 链接进无头桌面 sidecar `kiana-host` 二进制！
3. **`ExtensionUiContext` 跨端桥接矩阵（严重不对称）**：

| 宿主模式 | 实际 `ExtensionUiContext` 实现 | 交互能力真实状态 |
|---|---|---|
| **TUI (`kiana`)** | `InteractiveUiContext`（`kiana-interactive/.../extension_ui/mod.rs`） | **完整支持**：`select`/`confirm`/`input`/`editor`/`custom`/widget/footer/header/notify/theme/审批卡/`ask_user`/`plan_approval`。 |
| **传统 Stdio RPC (`--mode rpc`)** | `RpcUiContext`（`kiana-rpc-print/src/rpc_mode/ui.rs`） | **部分支持（9 方法）**：仅 `select`/`confirm`/`input`/`editor` 阻塞回传与 `notify`/`setStatus`/`setWidget(Lines)`/`setTitle`/`set_editor_text`；其余无操作。 |
| **WP21 v3 Stdio (`kiana-host --protocol wp21`)** | `RpcUiContext` 受 `send_extension_ui`（`rpc_mode/server/extensions.rs:178-188`）拦截 | **退化为单向通知**：v3 无弹窗应答协议，仅在 `Fanout` 发 `attention(extension_ui)`，所有阻塞提问立即返回默认值（`None`/`false`）。 |
| **Desktop HTTP (`kiana-host --protocol http`) / `--serve` / Print / ACP** | **未绑定（全局 `no_op_ui_context()`，`kiana-extensions/src/runner/noop_ui.rs`）** | **完全静默失效（`has_ui() == false`）**：所有扩展 UI 回调空转或返回 `"UI not available"`。（*注：工具权限审批不走此桥，Desktop 走 `ApprovalBroker` + `approval.decide`，ACP/SDK 走 `set_external_permission_handler`。*） |

---

## 6. Agent 执行可观测性与工程关联（重点深度审计）

> **核心元结论**：当前代码库在“可观测性与工程关联”上存在极其剧烈的**「生产接线路径 vs 库级/占位声明」断层**。`work_d0..d4`、`work_pm_v2`、`kiana-durable/sqlite`、`kiana-chord/file_work_index`、`receipt.rs` 中定义了大量看似完备的观测、依赖失效、血缘与验签类型，但**几乎全部停留在库代码或单测中，未被主运行时接线**；而真正在生产中运行的路径则由多个互不联通的局部存储与纯内存缓存拼合，存在严重的盲区与外键断裂。

| 子系统 / 核心数据结构 | 源码位置 | 真实生产运行状态 |
|---|---|---|
| `SessionManager` JSONL + `kiana.*` 自定义条目 | `kiana-session-core/src/session_manager/` | **`AS-IS`（实时落盘，每次 append 均 `fsync`）** |
| `DurableWorkStore`（`kiana.work_records` 文档） | `kiana-session/src/subagent/work_store.rs` → `kiana-durable` JSONL | **`AS-IS`（仅 JSONL，`durable_store.rs:475` 硬编码，未开 SQLite）** |
| `TouchEvents` + `FileTouchIndex`（`Space.touches`） | `kiana-rpc-print/src/daemon/cockpit_events.rs`, `kiana-session/src/cockpit_projection.rs` | **`PARTIAL`（仅本地 HTTP IDE 进程内存，重启即丢，仅主会话）** |
| `EventFeed`（`events.jsonl` 日志） | `kiana-rpc-print/src/event_feed.rs`, `kiana-host/src/http_state.rs` | **`AS-IS`（HTTP Daemon 落盘，但同步错静默吞，回放 API 上限 4096）** |
| `Fleet` + `WorkflowRun` + `WorkflowCheckpointStore` | `kiana-session/src/{fleet,workflow}/`, `kiana-durable/src/workflow_checkpoint.rs` | **`PARTIAL`（仅 HTTP IDE Fleet API；Fleet 为整块 JSON 快照，不含文件 Diff）** |
| `AgentWriteLedger` + `CheckpointManager` | `kiana-session/src/checkpoint/{ledger,mod}.rs` | **`PARTIAL`（CLI 默认仅 checkpoint 开启，`AgentWriteLedger` 仅记路径最终哈希）** |
| `kiana-durable` `SqliteStorage` | `kiana-durable/src/storage/sqlite/` | **`TO-BE`（Cargo feature 默认关闭，生产未启用）** |
| `work_d0..d4`（`WorkLedgerV3`/`Observation`/`ConcordState`/`ReverseDeps`/`SuiteRunEvidence`/`ApprovalBindingV3`/`TrustLabel`） | `kiana-session/src/work_d{0,1,2,3,4}/` | **`TO-BE`（纯库与单测，主运行时零实例化）** |
| `work_pm_v2`（`MemoFact`/`MemoAgent`/`DecisionCard`/`ChangeRequest`/`SymbolManifest`/`WorkbenchClm`） | `kiana-session/src/work_pm_v2/` | **`TO-BE`（受 `PmV2FeatureGate::M0Only` 关闭，仅 `WorkProject` 接入 HTTP）** |
| Ed25519 `ToolReceipt` 与 `kiana-chord::FileWorkIndex` | `kiana-session/src/receipt.rs`, `kiana-chord/src/file_work_index.rs` | **`TO-BE`（生产调用点为 0）** |
| `v3_control/live_adapter.rs` 多项读 RPC & `AcceptanceKey` | `kiana-rpc-print/src/v3_control/live_adapter.rs:462-465, 895-936` | **`PARTIAL` 硬编码占位**：`decisions`/`receipts`/`facts`/`memory_candidates` 返 `[]`，`AcceptanceKey` 中 `base`/`head`/`test_source_hash` 均为空串 `""` |
| IDE Work 作用域 Diff、验证标记与 `Space::info()` | `daemon/ide/git/diff.rs:59,188`, `daemon/ide/mod.rs:409-410` | **`PARTIAL` 硬编码占位**：`scope=work:<uid>` 返 `[]`、`DiffFile.verified = false`、`active_work_uid = null`、`lsp_statuses = {}` |

---

### 6.1 每个 Agent 读取、修改、创建、删除文件的记录能力

**结论：`NO`（`PARTIAL`）——当前系统无法准确、完整或持久化地记录每个 Agent 读取、创建、修改或删除了哪些文件。**

全仓并存 6 套局部追踪机制，全部以**工具名白名单 + 参数字段抓取**为主，**缺乏工具调用前后的文件系统差量对比**：

1. **`TouchEvents` + `FileTouchIndex`（`cockpit_events.rs`, `cockpit_projection.rs:23-121`，仅 HTTP IDE 活跃）**：
   - 硬编码仅匹配 5 个工具名：`read` / `write` / `edit` / `verify`（甚至并非 `kiana-tools` 注册工具）/ `apply_patch`（`cockpit_events.rs:64-67`）。
   - 结构 `FileTouchIndex { runs: IndexMap<TouchScope, IndexMap<String, FileTouch>>, sequence }` 存在 100% 内存中，上限 **32 个 Run × 2,048 文件 × 128 Hunk**，先进先出淘汰，重启完全清空。
   - **无法区分创建/覆盖/删除语义**：`write` 一律记 `Touch::Modified` 与整文件 `HunkKind::Modify(1..end_line)`（无法区分新建还是覆写）；只有 `apply_patch` 在结果里区分 `add`/`delete`/`moveFrom`/`update`，但归入 `FileTouch.touch` 时仍折叠为 `Touch::Modified`（`Touch` 枚举仅含 `Read`/`Modified`/`Conflict`/`Verified`，无 `Created`/`Deleted`）。
   - **子代理完全失明**：子代理在 `SubagentRuntime` 内部拥有独立 `Agent` 循环，其内部工具事件不转发到父 `AgentSessionEvent` 总线。
2. **`AgentWriteLedger`（`checkpoint/ledger.rs`, `agent_session/tool_policy.rs:122-146`）**：
   - `BTreeMap<String, AgentWriteEntry { sha256, recorded_at_ms, bytes }>` 按相对路径直接覆盖，**仅留最新哈希**——**无 `agent_id`、无 `tool_call_id`、无 `work_id`/`run_id`、无操作类型、无读取记录、无删除记录**（文件被删后哈希失败返回 `None`）。
   - 数据来自 `continuity.rs:952-991` 的参数名抓取；`tool_policy.rs:136` 源码注释直言：`// 只对能枚举路径的文件工具记 ledger；bash 的任意写入无法枚举。` 且 `subagent/runtime.rs` 从未调用 `record_agent_write`。
3. **`ReadStateRegistry`（`kiana-tools/src/read/{registry,state}.rs`）**：仅内存中保存最多 4,096 条 `ReadRecord { dev, ino, real_path, mtime, size, content_hash(FNV-1a), line_count, ranges, text }` 用于读后写冲突检测，仅由 `read`/`write`/`edit`/`apply_patch` 更新，压缩时仅保留最近 5 文件摘要，对 `bash`/`MCP` 不可见。
4. **`FileOperations`（`kiana-compaction/src/utils/file_operations.rs`）**：仅在压缩/分支摘要时扫描助手 `toolCall` 参数生成文本 `<read-files>`/`<modified-files>`（最多 20 文件）；**不检查对应 `toolResult.is_error`**（被拒绝或报错的调用也会被记为已修改），且无视 `bash`/`MCP`/`notebook_edit`。
5. **`Core::touched_paths`（`agent_session/mod.rs:731`）**：纯内存 `HashSet<PathBuf>`，仅用于解锁 `paths:` 作用域技能，无操作类型、无归因、不落盘。
6. **`bash` / `powershell` / `codemode` / `MCP` 及 Worktree 差量盲区**：
   - **`bash`/`powershell`**：对所有文件追踪器 100% 隐身；任何工具调用前后均**不采集** `git status` 或文件系统差量快照。
   - **`codemode`（`kiana-builtin-extensions/src/codemode/execute.rs:1068-1176`）**：嵌套调用经 `ctx.execute_tool` 走回会话管道，故内部 `read`/`edit`/`write` 可被捕获（`details.calls` 另记截断至 200 字符的参数与耗时），但内部调用的 `bash`/`MCP` 依然失明。
   - **`MCP`（`kiana-builtin-extensions/src/mcp/tools.rs`）**：`McpToolDetails` 仅记录 `{ server, tool, fullOutputPath }`，MCP 服务端进程内的一切文件读写删对 Kiana 完全黑盒。
   - **已实现却未调用的 Worktree 差量捕获**：`subagent/isolation.rs` 明明实现了基于 `git diff --binary` + 未跟踪文件的 `capture_baseline()` 与 `capture_delta()`（本可完整捕获隔离环境中 `bash`/`MCP` 的一切文件变更），**但 `subagent/runner.rs:442-458` 从未调用它们**，只调用了返回布尔值的 `workspace_has_changes()`，因此 `WorkResult` 既无变更文件列表也无补丁内容！（仅 `Fleet` 的 `fleet/session_executor.rs:565-598` 在结束时对 worktree 跑一次 `git status --porcelain=v1`，存成非结构化字符串 `FleetRead.diff_summary`。）

---

### 6.2 代码符号、函数、类与修改区间的追踪能力

**结论：仅存在面向 `edit`/`apply_patch` 的行级 Hunk 记录；系统具备零 AST/LSP 符号级变更追踪、零字节偏移血缘、零行号漂移重锚与零 Kiana 语义 Blame。**

- **当前实际具备的粒度（`AS-IS` / `PARTIAL`）**：
  - `edit` 工具（`kiana-tools/src/edit.rs:626-710`, `multi_edit.rs`）：在 `ToolResultMessage.details` 持久化 `diff`、`patch`、`firstChangedLine`、`strategy`、`hunks: [{ editIndex, lineRange: { start, end }, hunk }]`、`changedLineCount`。（内部计算的 UTF-8 字节偏移在替换后即丢弃，未写入 `details`。）
  - `apply_patch` 工具（`kiana-tools/src/apply_patch.rs:589-612`）：持久化 `details.files[]: { path, change, diff, oldContent?, newContent? }`，由 `cockpit_events.rs:306-313` 解析为内存 `FileHunk { start_line, end_line, kind, worker, step_label, decision_id }` 并在 `GET /api/v1/spaces/{id}/file` 作为 `agent_hunks` 喂给 Monaco Gutter。
  - `write` 工具（`kiana-tools/src/write.rs:403-406`）：`details` 为 `null`，无 diff/hunk；Cockpit 只能伪造整文件区间 `1..end_line`。
  - Git Blame（`daemon/ide/git/blame.rs`）：仅封装 `git blame --porcelain`，返回 Git commit/author，不含任何 Kiana Agent/Work/Task 信息。
- **当前明确缺失的能力（`TO-BE` / 空白）**：
  - **`tree-sitter` 零符号抽取**：仅私有用于 `kiana-tools/src/ast_truncate.rs` 折叠超长源码读取，绝不提取符号名、不建符号表、不分析编辑区间归属函数/类。
  - **LSP 零自动归因**：`kiana-lsp` 虽支持 `DocumentSymbol`/`WorkspaceSymbol`/`FindReferences`/`IncomingCalls`/`OutgoingCalls`，但 `lsp` 工具默认关闭且纯按需手动调用，编辑/验证管线从未调 LSP 反查被改行所属的符号或收集诊断作为变更证据。
  - **记忆符号锚点的脆弱性**：`kiana-memory/src/recall/anchors.rs:220-228` 的 `unique_symbol_line()` 并非 AST/LSP，而是朴素词法扫描——只有当标识符在整文件中**严格只出现 1 行**时才能定位，遇到任何被调用、导入或重载的符号即失效。
  - **行号漂移失准**：同一文件发生连续编辑插入/删除行时，`FileTouchIndex::record` 仅丢弃直接重叠的旧 `FileHunk`，**不对下方未重叠 Hunk 做行号偏移重锚**，导致编辑器 Gutter 与历史行区间迅速错位。

---

### 6.3 Work、Task、Agent、Run、Tool Call、文件变更、决策、测试之间的实体关联

#### A. 现役持久化实体的真实 ID 与外键地图

| 实体 | 存储 / 结构体 | 主键 ID | 实际持有的关联字段（与缺失外键） |
|---|---|---|---|
| **Session** | `SessionHeader`（JSONL 首行） | `id: String` | `parent_session: Option<String>`, `cwd` |
| **SessionEntry** | `SessionEntry`（JSONL 条目） | `id: String` | `parent_id`, `timestamp`。**缺失：`work_id`、`run_id`、`agent_id`**（Work 归属只能靠从头回放 `kiana.work.focus` 状态推演） |
| **ToolCall / ToolResult** | `AssistantMessage` / `ToolResultMessage` | `tool_call_id: String` | 同一会话内按 `tool_call_id` 匹配 |
| **子代理派生记录** | `kiana.subagent.spawned`（`SubagentLink`） | `sidechain_id: String` | `parent_session_id`, `child_session_id`, `agent`, `depth`。**缺失：`work_id`、`run_id`、触发该子代理的父 `tool_call_id`！** |
| **Checkpoint** | `kiana.checkpoint` | `commit_sha: String` | `turn_entry_id`, `tool_call_id`, `tool_name`, `work_id: Option<i64>` |
| **Approval（最完整链条）** | `kiana.approval.{request,decision,execution}` | `approval_id: String` | `work_uid`, `work_id`, `run_id`, `tool_call_id`, `tool`, `args_digest`, `resource_scope`, `policy_version`, `profile_hash`, `permission_mode` |
| **Work (v2)** | `DurableWorkStore` → `WorkHeader` | `work_uid`, `work_id: WorkId(i64)` | `conversation_id`, `owner_conversation_id`, `forked_from`, `active_run_id`, `state`, `runs: BTreeMap<RunId, WorkRecord>` |
| **Work Run** | `WorkRecord` | `run_id: RunId`, `run_seq` | `work_id`, `parent_session_id`, `parent_turn_id`（仅为 `"runSeq:turnIndex"` 字符串，非 `entry_id`/`tool_call_id`）, `background_task_id`, `resumed_from`, `continuation_of`, `state.session_file` |
| **Work Evidence** | `WorkResult.evidence: Vec<WorkEvidence>` | `(run_id, seq)` | `tool`, `tool_call_id`, `args_sha256`, `output_sha256`, `arguments`/`output`（>8 KiB 置 `None`）, `status`, `host_builtin`。**缺失：变更文件列表、Hunk、`stage_name`/`stage_owner`** |
| **Work Verification** | `kiana.work.verification` / `user_acceptance` | 条目 `id` | `workId`, `workUid`, `runId`, `verdict`, `criteriaHash`, `workspaceRevision`, `evidenceVerified/Mismatches/Unverifiable`。**缺失：关联测试 `tool_call_id` 列表、受验文件/Hunk 列表** |
| **Fleet Agent / Task** | `AgentSnapshot` / `FleetTask` | `AgentId(Uuid)` / `task.id` | `parent_id`, `owner: Option<AgentId>`, `depends_on`, `write_scope`, `worktree`。**缺失：`work_uid`、`work_id`、`run_id`、`session_file`、`tool_call_ids`、`file_changes`、`verification_id`** |
| **FileTouch / FileHunk** | `cockpit_projection.rs`（纯内存） | `(space_id, work_uid, ephemeral_run_id, path)` | 仅含 `start_line`, `end_line`, `kind`, `worker`（`"Agent"`/`"Subagent"`）, `step_label`, `decision_id`（仅审批 ID）。**缺失：`tool_call_id`、`agent_id`、`task_id`、`work_id`、真实 `WorkRecord.run_id`、前后 SHA-256、`verification_id`** |

#### B. 7 条明确的外键断裂点
1. **文件变更/Hunk → ToolCall / Agent / Task / Decision / Verification 完全断裂**：给定一个被改文件或代码行，无法通过数据模型反向查出对应的 `tool_call_id`、具体 `agent_id`、`task_id`、工程理由 `decision_id` 或验收记录（`DiffFile.verified` 硬编码 `false`）。
2. **父 `task` 工具调用 ↔ 子代理 `WorkRecord` / 子会话断裂**：`SubagentLink` 缺 `work_id`/`run_id`/触发 `tool_call_id`；`WorkRecord` 缺父 `entry_id` 与触发 `tool_call_id`。
3. **分阶段工作流（`run_staged_work`, `work_stages.rs:256-269`）抹除阶段归因**：后续阶段覆写中间阶段的 `session_file`（仅保留最后阶段），并将所有阶段的 `WorkEvidence` 扁平拼接且不带 `stage_name`/`stage_owner`。
4. **Fleet（`AgentId`/`FleetTask`）↔ Work（`WorkUid`/`RunId`）身份割裂**：二者唯一桥接是 `WorkGovernance.projects` 内存 `BTreeMap`，Daemon 重启即丢失关联。
5. **Work ↔ Decision（工程决策实体）生产为空**：`decisions.list` 硬编码返回空列表，无持久化工程决策表。
6. **Verification ↔ 具体测试执行与变更集合断裂**：`AcceptanceLeaf.evidence` 仅为人类可读字符串数组 `Vec<String>`，而非类型化 `tool_call_id` 或文件/Hunk 摘要外键。
7. **`WorkGraph` 边类型单一**：仅记录 `resumed_from`（`WorkId → WorkId`），无父子委派边、任务依赖边或文件写冲突边。

---

### 6.4 区分不同 Agent 与不同任务产生的修改

- **共享工作目录（`IsolationMode::Shared`）**：**无法区分**。`AgentWriteLedger` 按路径覆写且无 `agent_id`（子代理也不写）；`CheckpointManager` 每 `(turn_id, workdir)` 最多一次快照且子代理不用；`TouchEvents` 不订阅子代理且把嵌套工具统称 `"Subagent"`；`run_staged_work` 强制 `Shared` 并扁平化多阶段证据；全仓无字段将文件变更绑定到 `FleetTask.id`。
- **隔离工作树（`IsolationMode::Worktree` / `CowClone`）**：
  - **执行期间**：`Fleet::plan_fan_out`（`fleet/mod.rs:214-253`）可检测平行 `write_scope` 重叠并自动升档为 `Worktree`；隔离目录在合并前保留在盘上（附 `WorkspaceOwnership`），此时人工执行 `git diff` 可看到单个 Run 的净改动。
  - **完成后与合入时——归因彻底丢失**：`subagent/runner.rs:442-458` 既不自动合入也不调用 `capture_delta()`，一旦清理 worktree 则净改动永久消失；而 `subagent/isolation.rs::apply_delta` 直接用原始 `git apply` 贴回父工作区，**不写 Git commit trailer（如 `Kiana-Work-Uid`/`Kiana-Agent-Id`/`Kiana-Task-Id`）、不更新 `FileTouchIndex` 或 `WorkRecord`**。多个 worktree 合入后，不同 Agent 与不同任务的修改彻底混融，无法拆分溯源。（库级的 `work_d3/composite.rs` 组合验收代数尚未接线。）

---

### 6.5 修改原因、前后状态与潜在影响范围的追溯能力

1. **修改原因（Why）**：生产运行时**仅存在于 JSONL 中的非结构化助手文本与 `<thinking>` 块**。`cockpit.decision` 事件（`daemon/cockpit.rs:202,319`）仅发出「用户纠偏注入」和「工具审批结果」，不记录工程方案取舍；`work_pm_v2::change_control::{DecisionCard, ChangeRequest}` 仅停留在未接线库代码。
2. **前后状态快照粒度**：
   - `apply_patch`（默认关闭，需模型白名单命中）：**唯一**在 `ToolResultMessage.details.files[]` 同时落盘 `oldContent` + `newContent` + `diff` 的工具。
   - `edit`：仅存 `diff`/`patch`/行区间，不存整文件修改前快照。
   - `write`：`details = null`，仅参数里含修改后内容，**修改前内容完全丢失**。
   - `bash` / `MCP`：**零前后文件状态**。
   - `WorkEvidence`：序列化超 **8 KiB（`EVIDENCE_RAW_CAP_BYTES`）即把原始 `arguments`/`output` 置 `None`**，仅剩 SHA-256，且**未挂载 `ArtifactStore` 指针**。
   - `CheckpointManager`：在每个 `(turn_id, workdir)` 首个写工具**前**记一次 shadow-git 提交，不记工具间中间态，也不记回合后快照，且不覆盖子代理。
   - `WorkflowCheckpointStore`：仅存节点 JSON 输出产物，不存工作区文件快照。
3. **潜在影响范围（Blast Radius）**：**生产运行时为零（`TO-BE`）**。编辑发生时无调用图遍历、无自动 LSP `FindReferences`/`IncomingCalls` 查询、无受影响测试筛选；仅 `work_d2/invalidation.rs::ReverseDeps` 存在未接线的反向依赖表库代码。

---

### 6.6 执行过程中发现的代码依赖与语义关系记录

**结论：执行过程中零代码级依赖图（import / 调用图 / 类型引用图）被构建或落盘。**
- **`work_d2` Concord & `ReverseDeps`**（`TrustedFileSnapshot` / `SourceDep { path, line_range }` → `IntentDependent { Observation, Fact, PlanStep, WorkNode }`）：**0% 接线**（纯库与单测）。
- **`work_d0::ObservationRegistry` & `work_pm_v2::{MemoFact, SymbolManifest}`**：**0% 自动填充**（仅 `FrozenInterface` 可由调用方通过 HTTP 请求体手动传入并暂存 `WorkProject` 内存）。
- **`kiana-memory` 引用索引（`ReferenceIndex`）**：生产活跃但**仅服务记忆召回过期校验**，记录的是「某条记忆 → 引用的文件路径/行哈希/单行唯一标识符」，不建模文件间或符号间的代码依赖。
- **`FleetTask.depends_on` 与 `WorkflowDefinition` 边**：生产活跃（仅 HTTP），但属于**任务控制流顺序边**，非代码语义依赖。

---

### 6.7 事件记录的完整性、持久化、可查询性与可回放性（全仓 9 套存储审计）

| 存储 / 日志 | 源码位置 | 完整性 | 持久化与 `fsync` | 单调 `seq` | 查询与索引能力 | 可回放性 |
|---|---|---|---|---|---|---|
| **1. `SessionManager` JSONL**（活跃） | `kiana-session-core/src/session_manager/` | 单会话完整对话树；缺子代理内部事件、文件差量索引与工作区快照 | **强**：每次追加均 `sync_all()`；首写/重写原子临时文件+rename+`sync_parent_dir` | **无**（仅字符串 `id`/`parent_id`/时间戳） | 打开时**全文件线性扫描**，内存仅建 `by_id`/`labels_by_id`，无 Work/Agent/File/Tool/Time 索引 | 可重建 LLM 上下文与审批/焦点折叠态；无法重建文件系统与子代理状态 |
| **2. `kiana-durable` JSONL**（活跃） | `kiana-session/src/durable_store.rs`, `kiana-durable/src/storage/jsonl/` | 存 `WorkHeader`/`WorkRecord`/`WorkEvidence`（>8 KiB 丢原文）与后台任务日志；无文件索引 | **强**：硬编码 `fsync: true` + 侧车先落盘 + 尾截断恢复 + `owner.lock` | **有**：提交 `seq` + `(seq, ordinal)` | 打开时全量重放至内存镜像；仅支持按文档地址/Scope/ID 查询，无 File/Tool/Agent/Time 索引 | **真实状态重建**（针对 Work 与后台任务） |
| **3. `kiana-durable` SQLite**（**未启用**） | `kiana-durable/src/storage/sqlite/migrations.rs` | 7 张通用 JSON-blob 表（`conversations`/`entries`/`tasks`/`submissions`/`documents`） | 生产未启用（`sqlite` feature 关） | `commit_seq` | 仅通用主键与 scope 索引；**零文件/Hunk/符号/工具/决策/验收表或索引** | 仅 KV 文档镜像 |
| **4. `EventFeed` + `events.jsonl`**（HTTP 活跃） | `kiana-rpc-print/src/event_feed.rs`, `kiana-host/src/http_state.rs` | 落盘 `Durable` 通道（`cockpit.*`/`approval.*`/`fleet.*`/`workflow.*`/`workspace.fs_changed`）；`Volatile` 流 delta 不落盘；缺子代理内部事件 | **弱/尽力而为**：运行期写盘 `let _ = file.sync_data();`（`event_feed.rs:556`），**静默吞掉写盘错误** | **有**：跨重启恢复单调 `seq: u64` | **零过滤查询**；API 仅服务内存 `VecDeque`（**硬上限 4,096 条**），更早历史不可经 API 访问 | **仅事件流回放**（最近 4096 条）；重启时**不重建** `Space.touches` (`FileTouchIndex`) |
| **5. `WorkflowCheckpointStore` + Fleet 快照**（HTTP 活跃） | `kiana-durable/src/workflow_checkpoint.rs`, `fleet/durability.rs` | 工作流节点 CAS 产物；Fleet 把全量 Agent/Task/审计事件打成**单块 `"fleet-state"` 快照** | **强**：文件锁 + 临时文件 `sync_all` + 原子替换 + 目录同步 | 每 Run 单调 `graph_revision` | 仅按 `(run_id, node_id)` 读取，无跨 Run/文件/时间查询 | 重建节点输出与 Fleet 快照，不含文件 Diff 与会话 |
| **6. `kiana-telemetry` + `run_collector`**（活跃） | `kiana-telemetry/src/`, `kiana-agent-core/src/{session_telemetry,run_collector}.rs` | OpenTelemetry Span（`invoke_agent`/`chat`/`execute_tool`/`compaction`/`hook`）与用量汇总；内容采集默认关闭，无文件/符号/Work 属性 | **本地无落盘**（纯内存环，4,096 淘汰；可选 OTLP 外推） | 仅时间戳 / TraceId | 仅内存 `findTraces`/`getTrace` | 仅诊断链路追踪，不可回放状态 |
| **7. 权限审计日志**（活跃） | `kiana-session/src/permission_audit.rs` | `<session>.audit.jsonl`，**仅记录拒绝（Deny）**，不记 Allow/Ask，无 `tool_call_id` | 尽力 `sync_data()` | 文件顺序 | 线性扫描 | 仅拒绝记录 |
| **8. 记忆审计日志**（活跃） | `kiana-memory/src/service.rs` | `audit.jsonl`，记录记忆增删改（无 `work_id`/`run_id`/`tool_call_id`） | 追加写 | 文件顺序 | 线性扫描 | 仅记忆变更审计 |
| **9. `FileExecutionStore` / `WorkLedgerV3` / `kiana-chord`** | `execution.rs`, `work_d0/ledger.rs`, `kiana-chord/` | `FileExecutionStore` 硬截断 256 条；`WorkLedgerV3` 未接线；`kiana-chord` 非独立事件存储 | 覆写 JSON / 未接线 | `WorkLedgerV3` 有 `seq`（未接线） | 线性扫描 | 不足支撑全局回放 |

---

### 6.8 真实执行证据 vs 模型推断数据的边界与泄露点

#### 分类清册
- **真实执行证据（宿主采集 / 机器可验）**：`host_builtin == Some(true)` 的 `WorkEvidence`（SHA-256 校验）、`ExecutionRecord` 与 `AcceptanceReport`、`kiana.work.verification` / `user_acceptance` 条目（含 `criteriaHash` 与 `workspaceRevision`）、`kiana.approval.*` 完整摘要链、`ReadRecord`/`AgentWriteEntry` 文件指纹、`edit`/`apply_patch`/`bash`/`lsp` 宿主产出 `details`、shadow-git 检查点与实时 `git status/diff/blame`、`WorkflowRun` 的 `CommandOutput` 与 CAS 产物、记忆召回时本地校验通过的 `MemoryStateAnchors`。（未接线库级：`work_d0::Observation`、`work_d3::SuiteRunEvidence`、`work_d4::TrustLabel`、Ed25519 `receipt.rs`。）
- **模型推断 / 自述数据（不可信声明）**：助手正文与 `<thinking>` 块、压缩与分支摘要、`WorkResult.output`（Worker `yield` 自述）、`StageArtifact::ChangedFiles` & `TestEvidence`（`subagent/stages.rs:123` 注释明示“runner 不负责验证路径是否存在”）、`ReviewGateSummary` / `ModelCritic`（LLM 互评）、`PlanState.steps`、`FleetReceipt` 叙事字段、`MemoryEntry.body`。（未接线库级：`DecisionCard`、`MemoFact`、`WorkbenchClm::Finding`。）

#### 分离机制生效处 vs 6 处真实生产泄露
- **生效处**：`WorkLifecycle` 严格执行 `Submitted ≠ Accepted`；`AgentSession::verify_work`（`work_api.rs:228-426`）按 fail-closed 过滤 `host_builtin == Some(true)` 并重算哈希；人工强制放行落入独立态 `UserAcceptedUnverified`；Desktop UI 四层模型物理区分 `run_terminal`/`receipt_status`/`verdict+gate_outcome`/`lifecycle`。
- **6 处已证实的生产泄露与失效点**：
  1. **`FleetReceipt.evidence_refs` 污点混染（`fleet/session_executor.rs:541-555`）**：直接把 Worker 模型输出的 JSON 反序列化为 `FleetReceipt`（含模型自填的 `evidence_refs`），再把宿主采集的 `tool:<name>:<tool_call_id>` 直接 `extend` 进**同一个无类型、无信任标签的 `Vec<String>`**，下游无法区分哪些是模型伪造、哪些是宿主实证！
  2. **8 KiB 证据截断击穿真实测试验收（`subagent/work.rs:391-396`, `work_api.rs:369-389`）**：只要 `cargo test`/`pytest` 等真实测试输出超过 8 KiB，`WorkEvidence.output` 被置 `None` 且无 `ArtifactStore` 链接，导致 `verify_work` 将合法通过的测试判为 `Unverifiable`！
  3. **未校验的阶段产物传递（`subagent/stages.rs:123`）**：`StageArtifact::ChangedFiles` 与 `TestEvidence` 未经文件系统或 `WorkEvidence` 核实即直接传给下游阶段。
  4. **工具参数可伪造 `FileHunk` 归因（`cockpit_events.rs:110-129, 315-320`）**：`TouchEvents::observe` 直接从工具入参读取 `"worker"`、`"step_label"`、`"decision_id"` 写入 `FileHunk`，模型或外部输入若带同名字段即可欺骗展示层归因。
  5. **压缩 `FileOperations` 未校验 `toolResult.is_error`（`kiana-compaction/src/utils.rs`）**：执行失败或被拒绝的文件工具调用同样混入 `<modified-files>`。
  6. **WP21 v3 实时适配器空心 `AcceptanceKey`（`v3_control/live_adapter.rs:462-465`）**：`base`、`head`、`test_source_hash` 硬编码为空字符串 `""`。

---

### 6.9 当前数据模型对三大可视化目标的支撑度评估（纯事实能力与缺口）

1. **可视化工程地图（架构 / 文件 / 符号 / 依赖图 + Agent 活动叠加）——`严重不足`**：
   - 仅能提供目录树、工作区 `git status/diff` 与主会话最近 32 次 Run 的内存态 `FileTouch`。
   - **结构性缺口**：① 全仓零代码符号表、零模块/文件导入图、零调用/引用图；② 零持久化 `File/Symbol → Work/Agent/Run/ToolCall` 倒排索引（`FileTouchIndex` 纯内存重启丢、`git/diff?scope=work:<uid>` 返空、`Space::info` 硬编码 `active_work_uid: null`/`lsp_statuses: {}`）；③ 对 `bash`/`MCP`/子代理文件操作失明、无法区分 Create/Modify、丢弃 worktree `WorkspaceDelta`；④ `WorkGraph` 仅含 `resumed_from` 边，缺少父子委派、任务依赖与文件争用边。
2. **执行轨迹与因果时间线回放（PM → Subagent → Tool → File → Test 因果 DAG）——`单会话线性可用，多 Agent 因果 DAG 回放不足`**：
   - 可提供单会话 JSONL 消息/工具树、`DurableWorkStore` 的 `WorkHeader→WorkRecord`、`Fleet` 树快照、`WorkflowRun` 节点 CAS 产物与最近 4,096 条 `EventFeed`。
   - **结构性缺口**：① 事实分散在 9 套互不联通的存储中，无统一持久化可查询事件库（无跨会话 `seq`，`SessionEntry`/`WorkRecord`/`WorkEvidence` 无持久化 `trace_id`/`span_id`）；② 父 `task` 工具调用与子会话/`WorkRecord` 外键断裂，`run_staged_work` 抹除中间阶段会话与归属；③ `Fleet`（`AgentId`/`FleetTask`）与 `Work`（`WorkUid`/`RunId`）无持久化关联；④ `WorkEvidence` >8 KiB 截断且无 `ArtifactStore` 链接，子代理内部工具流未桥入父时间线或 `EventFeed`。
3. **变更溯源与决策归因（点击任意 Hunk / 符号 → 任务 / Agent / 原因 / 证据 / 验收）——`根本性不足`**：
   - 仅能提供重启即失的主会话内存 `agent_hunks`（含粗粒度 `worker="Agent"|"Subagent"` 与 `approval_id`）及纯 git commit 级 `git blame`。
   - **结构性缺口**：① 零 Hunk→Symbol 映射字段；② `FileHunk` 缺少 `tool_call_id`/`agent_id`/`task_id`/`work_id`/真实 `WorkRecord.run_id`/前后 SHA-256/`checkpoint_sha`/`verification_id`，且 `worker` 可被入参欺骗；③ 无连续编辑行号漂移重锚；④ 无持久化工程决策/理由实体（`decisions.list` 恒空）；⑤ 无文件/Hunk 到具体测试执行 `tool_call_id` 与验收结果的强外键绑定（`DiffFile.verified` 恒 `false`）；⑥ worktree `git apply` 合入、`write` 工具丢 modification-before、`bash`/`MCP` 修改与 `FleetReceipt` 污点混染直接破坏溯源完整性。

---

## 7. 核心架构与数据模型

### 7.1 系统架构图（AS-IS / PARTIAL 实际分层与运行时边界）

```mermaid
flowchart TD
    subgraph Clients["客户端层 (多端入口)"]
        CLI["kiana CLI / Interactive TUI\n(kiana-coding-agent + kiana-interactive)"]
        Desktop["Desktop IDE (Tauri 2 + SolidJS 1.9)\nLiveWorkbench / Monaco / @pierre/diffs / ghostty-web"]
        Browser["独立浏览器 Web UI\n(VITE_KIANA_DAEMON_URL)"]
        ExtIDE["外部 IDE (ACP Client)\nZed / JetBrains / VS Code"]
        SDKs["三语言 SDK (仅 stream-json 子进程)\nRust / TypeScript / Python"]
    end

    subgraph ControlPlane["控制面与协议层 (单线程 LocalSet)"]
        HostHTTP["kiana-host --protocol http\nDaemonServer (HTTP/WS/SSE)"]
        HostStdio["kiana-host --protocol wp21 / kiana-rpc\nRpcServer + V3Dispatcher"]
        HostACP["kiana-host --protocol acp / kiana --mode acp\nACP v1/v2 Server"]
        Headless["kiana --print --output-format stream-json\nkiana-headless-protocol"]
        IDESubsys["HTTP IDE 子系统 (仅 http 模式)\nFS / rg / Git / LSP Bridge / PTY / Models / FleetApi"]
    end

    subgraph SessionOrchestration["会话与编排核心层 (kiana-session, !Send LocalSet)"]
        AgentSess["AgentSession + AgentSessionRuntime\n(主会话门面 + SessionThreadBridge)"]
        WorkL2["L2 Work 账本 + 作用域隔离\nDurableWorkStore / work_context / AcceptanceGate"]
        FleetL3["L3 本地集群与工作流 (仅 HTTP 接线)\nFleet / WorkflowRun / WorkGovernance / RoleCharter"]
        Subagent["SubagentRuntime / Runner\nTASK_TOOL_FAMILY + Git Worktree 隔离"]
        BgCkpt["BackgroundTaskManager / CheckpointManager\nApprovalBroker / SessionMemory / HookRuntime"]
    end

    subgraph EngineLayer["执行引擎与工具层"]
        AgentCore["kiana-agent-core\nAgent / run_agent_loop / ToolScheduler / Budget / LoopGuard"]
        AI["kiana-ai\n40 Providers / 12 API Adapters / 6 档 Thinking"]
        Tools["kiana-tools + kiana-builtin-extensions\nread(tree-sitter)/edit/apply_patch/bash/lsp/mcp/codemode"]
        ExtJS["kiana-extensions (rquickjs + oxc)\nTS 扩展宿主 & ExtensionUiContext"]
        Security["kiana-permissions + kiana-sandbox + kiana-hooks\nPermissionEngine / bwrap / Landlock / Seatbelt"]
        LSP["kiana-lsp (21 预置语言服务器)"]
    end

    subgraph StorageLayer["持久化与观测层"]
        JsonlSess["SessionManager JSONL v3\n(fsync + SessionWriterLease)"]
        DurableJsonl["kiana-durable JsonlStorage\n(WorkRecords / TaskJournal / WorkflowCheckpoint CAS)"]
        EventLog["EventFeed events.jsonl\n(单调 seq, 内存环 4096)"]
        ShadowGit["私有 shadow-git repo.git\n(Checkpoint / Rewind)"]
        Otel["kiana-telemetry (RAM 4096 + 可选 OTLP)"]
        Unwired["未接线库层 (TO-BE)\nSQLite / work_d1..d4 / PM-v2 / kiana-env-client / Cedar"]
    end

    CLI --> AgentSess
    Desktop -->|"HTTP/WS + Tauri IPC"| HostHTTP
    Browser -->|"HTTP/WS + /events/ticket"| HostHTTP
    ExtIDE -->|"Stdio ACP"| HostACP
    SDKs -->|"Stdio JSONL"| Headless

    HostHTTP --> IDESubsys
    HostHTTP --> AgentSess
    HostStdio --> AgentSess
    HostACP --> AgentSess
    Headless --> AgentSess
    IDESubsys --> FleetL3
    IDESubsys --> LSP

    AgentSess --> WorkL2
    AgentSess --> Subagent
    AgentSess --> BgCkpt
    AgentSess --> AgentCore
    FleetL3 --> AgentSess
    Subagent --> AgentSess

    AgentCore --> AI
    AgentCore --> Tools
    AgentCore --> Security
    Tools --> ExtJS
    Tools --> LSP

    AgentSess --> JsonlSess
    WorkL2 --> DurableJsonl
    FleetL3 --> DurableJsonl
    HostHTTP --> EventLog
    BgCkpt --> ShadowGit
    AgentCore --> Otel
```

---

### 7.2 核心领域对象关系图（含实际外键与断裂边标注）

```mermaid
erDiagram
    SESSION_FILE ||--o{ SESSION_ENTRY : "tree(id, parent_id) + leaf_id"
    SESSION_FILE ||--o{ WORK_HEADER : "L2 DurableWorkStore(kiana.work_records)"
    SESSION_FILE ||--o{ APPROVAL_RECORD : "kiana.approval.* (JSONL custom)"
    SESSION_FILE ||--o{ CHECKPOINT : "kiana.checkpoint (shadow-git sha)"

    WORK_HEADER ||--o{ WORK_RECORD : "runs(1 Work : N Run)"
    WORK_HEADER ||--o{ WORK_VERIFICATION : "kiana.work.verification(workUid,runId)"
    WORK_RECORD ||--o{ WORK_EVIDENCE : "evidence(<=8KiB raw + sha256)"
    WORK_RECORD ||--o| SESSION_FILE : "state.session_file (子会话 JSONL)"
    WORK_RECORD ||--o| WORK_ISOLATION : "isolation(worktree path, 无 delta)"

    SESSION_ENTRY ||--o{ TOOL_CALL : "AssistantMessage.content"
    TOOL_CALL ||--o| TOOL_RESULT : "tool_call_id 匹配"
    TOOL_RESULT ||--o{ APPROVAL_RECORD : "approval_id / tool_call_id"

    FLEET_RUNTIME ||--o{ AGENT_NODE : "parent_id 树 (仅 HTTP)"
    FLEET_RUNTIME ||--o{ FLEET_TASK : "owner: AgentId, depends_on"
    AGENT_NODE ||--|| ROLE_CHARTER : "role_charter"
    WORK_PROJECT ||--o{ WORKFLOW_RUN : "WorkGovernance(内存桥接 WorkUid)"
    WORKFLOW_RUN ||--o{ WORKFLOW_CHECKPOINT : "CAS artifacts(sha256)"

    FILE_TOUCH_INDEX ||--o{ FILE_TOUCH : "纯内存(32 run x 2048 file)"
    FILE_TOUCH ||--o{ FILE_HUNK : "start_line..end_line(无 tool_call_id/symbol)"

    SESSION_FILE {
        string id PK
        string cwd
        string parent_session
    }
    WORK_HEADER {
        string work_uid PK
        int64 work_id
        string state_WorkLifecycle
        uint64 revision
        string active_run_id
    }
    WORK_RECORD {
        string run_id PK
        int64 work_id FK
        string status_WorkStatus
        string parent_turn_id
        string session_file
    }
    WORK_EVIDENCE {
        uint64 seq
        string tool
        string tool_call_id
        string args_sha256
        string output_sha256
        bool host_builtin
    }
    APPROVAL_RECORD {
        string approval_id PK
        string work_uid FK
        string run_id FK
        string tool_call_id FK
        string args_digest
    }
    AGENT_NODE {
        uuid agent_id PK
        uuid parent_id
        string role
        string worktree_path
    }
    FILE_HUNK {
        uint64 start_line
        uint64 end_line
        string kind
        string worker_string
        string decision_id_approval_only
    }
```

---

### 7.3 Agents 模式执行时序图（`AS-IS`）

```mermaid
sequenceDiagram
    participant User as 用户 (TUI / Desktop / RPC)
    participant Sess as AgentSession (kiana-session)
    participant Loop as Agent / run_agent_loop (kiana-agent-core)
    participant Perm as PermissionEngine + Hooks + Sandbox
    participant LLM as Provider Adapter (kiana-ai)
    participant Tool as ToolScheduler (并发<=8)
    participant Store as SessionManager JSONL

    User->>Sess: prompt(text, images)
    Sess->>Sess: 展开 Skill/模板 -> UserPromptSubmit Hook
    alt 正在流式运行
        Sess->>Loop: queue_streaming_prompt(Steer / FollowUp)
    else 空闲状态
        Sess->>Sess: check_work_scope() + 鉴权检查
        Sess->>Store: append_message(user) [fsync]
        Sess->>Loop: prompt_messages() -> emit AgentStart
        loop Turn 循环 (直到无 toolCall 且无 Steer/FollowUp)
            Loop->>Sess: prepare_request / transform_context / convert_to_llm
            Note over Sess,LLM: 计算 SHA-256 wire_digest 写入 pending_attestations
            Loop->>LLM: attested stream_fn(Context, 6档 Thinking)
            LLM-->>Loop: AssistantMessageEventStream (text/thinking/toolCall delta)
            Loop-->>User: AgentSessionEvent::MessageUpdate (节流渲染)
            Loop->>Store: append_message(assistant) [fsync]
            opt 含 ToolCall 批次
                Loop->>Tool: execute_batch(Shared并发 / Exclusive屏障)
                Tool->>Perm: PreToolUse Hook -> PermissionEngine -> Approval UI/Broker
                alt 允许执行
                    opt 首写工具且开启 Checkpoint
                        Tool->>Tool: CheckpointManager shadow-git 快照
                    end
                    Tool->>Tool: 执行工具 (ReadStateRegistry / Sandbox / file_mutation_queue)
                    Tool->>Perm: PostToolUse Hook -> ArtifactStore 超限溢出
                else 拒绝或被 Steer 跳过
                    Tool-->>Loop: 合成 error ToolResultMessage
                end
                Tool->>Store: append_message(toolResult) [fsync]
                Loop->>Loop: 轮询 get_steering_messages() (有则跳过剩余工具)
            end
        end
        Sess->>Sess: check_compaction() / 自动重试 / emit AgentSettled
    end
```

---

### 7.4 Work 模式执行时序图（并行展示 L2 会话 Work 与 L3 HTTP Fleet/Workflow）

```mermaid
sequenceDiagram
    participant User as 用户 (TUI / Desktop)
    participant Sess as AgentSession + DurableWorkStore (L2)
    participant Sub as SubagentRuntime (隔离 Worktree)
    participant Gate as AcceptanceGate (work_api::verify_work)
    participant Gov as HTTP FleetApi / WorkGovernance (L3)
    participant WF as Fleet + WorkflowRun + CheckpointStore

    rect rgb(35, 45, 60)
        Note over User,Gate: 路径 A: L2 会话级 Work 闭环 (TUI/CLI, 需开启 continuity.work)
        User->>Sess: /work create "目标" --accept "tests_passed:..."
        Sess->>Sess: 写入 WorkHeader(Open, work_uid, work_id) 到 kiana.work_records
        User->>Sess: /work use id (写入 JSONL kiana.work.focus)
        User->>Sess: 发送需求 -> 模型调用 task 工具
        Sess->>Sub: SessionTaskDelegator -> 创建隔离 Worktree + 子 AgentSession
        Sub->>Sess: 写回 WorkRecord(Submitted) + WorkEvidence(<=8KiB)
        Note over Sub,Sess: 注意: runner.rs 未调用 capture_delta(), 不自动合入父仓
        User->>Sess: /work submit -> /work verify
        Sess->>Gate: 校验 Submitted + criteriaHash + host_builtin SHA-256 + git rev
        alt 全部证据有效且准则通过
            Gate->>Sess: 写 kiana.work.verification -> WorkLifecycle::Accepted
        else 缺证据 / 8KiB 截断 / 失败
            Gate->>Sess: fail-closed -> Unverified (用户可 /work rework 或 force_accept_work)
        end
    end

    rect rgb(45, 38, 58)
        Note over User,WF: 路径 B: L3 HTTP 受治理工作流与集群 (仅 kiana-host --protocol http)
        User->>Gov: POST /api/v1/workflows/{id}/run (Desktop WorkflowStepsPanel)
        Gov->>Sess: create_work() 建 v2 WorkHeader + 内存记录 WorkProject
        Gov->>WF: freeze_plan() -> start_workflow(MasterPm, RoleCharter)
        WF->>WF: 按 DAG 并行 spawn_local AgentNode (重叠 write_scope 自动升 Worktree)
        WF->>WF: 每节点产出写入 WorkflowCheckpointStore (CAS SHA-256)
        WF-->>User: EventFeed 推送 fleet.tree_updated / workflow.node_updated / charter.issued
        opt 运行期热编辑或重跑失败节点
            User->>Gov: POST /api/v1/workflows/{id}/patch_live 或 replay_node
            Gov->>WF: 递增 graph_revision 并使下游节点失效重算
        end
    end
```

---

### 7.5 上下文构建流程图（`AS-IS` 实际请求编译与防泄露管线）

```mermaid
flowchart TD
    Start["回合触发: AgentSession::prepare_request"] --> ScopeCheck{"continuity.work 已开启?"}
    ScopeCheck -->|"是 & 存在 Work"| ResolveScope["work_context::resolve_scope()\n按 kiana.work.focus 切分分支片段\n折叠至本 Work 最新 kiana.work.context_checkpoint"]
    ScopeCheck -->|"无焦点且非 legacy"| FailClosed["Fail-Closed 拒绝\nContextScopeError::WorkFocusRequired"]
    ScopeCheck -->|"否 / legacy"| FullBranch["SessionManager::build_session_projection()\n沿 leaf_id 投影全分支至最新 compaction"]

    ResolveScope --> SystemPrompt
    FullBranch --> SystemPrompt

    SystemPrompt["编译 7 层系统提示词 (kiana-resources)\n静态前缀: L1 mode_contract(主会话固定 AgentPrecision)\n+ L2 truth_and_cockpit + L3 tools/rules/docs\n--- DYNAMIC_BOUNDARY ---\n动态后缀: L4 role/charter/output_language\n+ L5 AGENTS.md/@imports + L6 skills\n+ L7 cwd/git/frozen MEMORY.md/plan"]

    SystemPrompt --> MemoryJIT{"SessionMemory 已启用?"}
    MemoryJIT -->|"是"| Recall["JIT 召回 (ProviderMemorySelector <=5 条)\n校验存在性 + mtime + 28天 TTL + 锚点漂移\n注入单条 memory-context (不落权威历史)"]
    MemoryJIT -->|"否 (默认)"| RecoveryAttach
    Recall --> RecoveryAttach

    RecoveryAttach["注入 PendingRecoveryAttachment\n(压缩后最多5文件快照/技能/计划;\nWork 作用域按 work_id/work_uid 校验)"] --> Hysteresis["工具结果总量滞回裁剪\n(120k 高水位 / 40k 低水位)\n+ Extension transform_context 钩子"]

    Hysteresis --> XRay["ContextXRay 采样 (5 桶 + 7 层 + CacheLedger)\nHTTP: ContextFeed + pin/exclude 控制\nTUI: Inspector 只读观测"]
    XRay --> Convert["convert_to_llm()\n过滤 UI 自定义消息 -> 标准 Message[]"]
    Convert --> Attest["Dispatch Attestation\n计算出站 messages + tools 的 SHA-256 wire_digest\n写入 pending_attestations"]
    Attest --> StreamGuard["wrap_stream_with_session_policy()\n发往 Provider 前强校验 wire_digest"]
    StreamGuard --> Provider["kiana-ai Provider HTTP/SSE/WS\n(透传 6 档 Thinking 与 Prompt Cache 断点)"]
```

---

### 7.6 客户端与 Runtime 交互流程图

```mermaid
flowchart LR
    subgraph TUIPath["1. 进程内 TUI (kiana)"]
        TUI["InteractiveMode\n(Rc/RefCell, LocalSet)"] -->|"直接 Rust 方法 + subscribe()"| SessInProc["AgentSession"]
        TUI <-->|"UnboundedSender + oneshot"| ExtBridgeTUI["InteractiveUiContext (完整 UI 桥)"]
    end

    subgraph DesktopPath["2. Desktop / Browser ⇄ kiana-host --protocol http"]
        WebUI["SolidJS LiveWorkbench\n(Tauri 2 或独立浏览器)"]
        TauriShell["Tauri 2 Shell\nIPC: get_daemon_endpoint / pick_folder"]
        Daemon["DaemonServer (127.0.0.1:随机端口)\nOrigin + Bearer Token + 30s Ticket"]
        V3["V3Dispatcher (LiveAdapter)\nPOST /rpc + POST /rpc?stream=1 (Fanout seq)"]
        Feed["EventFeed (events.jsonl)\nGET /events WS/SSE (EventFeed seq)"]
        IdeAPI["/api/v1/spaces/* (FS/rg/Git/PTY/LSP/Models/Fleet)"]

        WebUI -.->|"启动取端口/Token"| TauriShell
        WebUI -->|"RPC + CAS + 幂等键"| V3
        WebUI <-->|"WS/SSE 断连 ?since= Resync"| Feed
        WebUI <-->|"REST + WS(LSP/PTY)"| IdeAPI
        Daemon --- V3
        Daemon --- Feed
        Daemon --- IdeAPI
    end

    subgraph HeadlessPaths["3. 外部程序 / IDE / SDK"]
        WP21Client["外部控制端 / kiana-rpc"] <-->|"Stdio JSONL (v3 hello / 33 RPC)"| RpcSrv["RpcServer + V3Dispatcher"]
        ACPIDE["Zed / JetBrains / VS Code"] <-->|"Stdio NDJSON (ACP v1/v2)"| AcpSrv["kiana-rpc-print::acp"]
        SDKClient["Rust / TS / Python SDK"] <-->|"子进程 Stdio stream-json"| StreamMode["headless_stream + StdioControl"]
    end
```

---

### 7.7 核心数据结构、事件类型与接口定义（源码逐字段摘要）

#### 1. `AgentEvent`（`crates/kiana-agent-core/src/types.rs:535-628`）
```rust
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum AgentEvent {
    AgentStart,
    AgentEnd { messages: Vec<AgentMessage> },
    TurnStart,
    TurnEnd { message: AgentMessage, tool_results: Vec<ToolResultMessage> },
    MessageStart { message: AgentMessage },
    MessageUpdate { assistant_message_event: AssistantMessageEvent, message: AgentMessage },
    MessageEnd { message: AgentMessage },
    ToolExecutionStart { tool_call_id: String, tool_name: String, args: JsonValue },
    ToolExecutionUpdate { tool_call_id: String, tool_name: String, args: JsonValue, partial_result: JsonValue },
    ToolExecutionEnd { tool_call_id: String, tool_name: String, result: JsonValue, is_error: bool, duration_ms: Option<f64> },
}
```

#### 2. `AgentSessionEvent`（`crates/kiana-session/src/agent_session/types.rs:164-480`）
在 `AgentEvent` 基础上扩展会话治理事件（共 27 个变体）：
- 运行与队列：`SandboxDegraded`、`AgentStart`、`AgentEnd { messages, will_retry }`、`AgentSettled { aborted }`、`QueueUpdate { steering, follow_up }`、`TurnStart`/`TurnEnd`、`MessageStart`/`MessageUpdate`/`MessageEnd`。
- 工具执行（带嵌套父调用）：`ToolExecutionStart`/`Update`/`End`（含 `parent_tool_call_id: Option<String>`）、`BashExecutionUpdate { id, delta }`。
- 压缩与重试：`CompactionStart`/`CompactionEnd`、`Condensation { event }`、`AutoRetryStart`/`AutoRetryEnd`、`FallbackModelSwitched { from, to, reason, attempts, warning }`、`SummarizationRetryScheduled`/`AttemptStart`/`Finished`。
- Hook、配置与持久化：`HookStarted`/`HookFinished`/`HookNotification`、`ConfigChanged { file, source, keys, applied, block_reason }`、`EntryAppended { entry }`、`SessionInfoChanged { name }`、`ThinkingLevelChanged { level }`。
- 权限审批：`PermissionRequested { tool_name, action, summary, target, reason, approval_id }`、`PermissionDecided { tool_name, decision, scope, reason, target, approval_id }`、`PermissionDenied { tool_name, reason, target }`。

#### 3. WP21 v3 控制面信封 `EventEnvelope`（`crates/kiana-session-core/src/work_protocol/envelope.rs:58-78`）
```rust
pub struct EventEnvelope {
    pub v: u32,                    // TRANSPORT_VERSION = 1
    pub schema_version: u32,       // SCHEMA_VERSION = 3
    pub kind: EventKind,           // "event"
    pub event_type: String,        // "run.accepted" | "message.delta" | "foreground.delta" | "attention" | "overflow" ...
    pub work_uid: String,          // 会话级事件为空串；Work 级事件非空且必须配 contract_hash
    pub contract_hash: String,
    pub revision: u64,
    pub owner_epoch: u64,
    pub seq: u64,                  // 单调递增，<= MAX_SAFE_SEQ (2^53 - 1)
    pub watermark: u64,
    pub origin: String,            // "srv" | "client:<id>"
    pub ids: Vec<String>,
    pub invalidates: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub payload: Value,
    pub trace_id: String,
}
```

#### 4. L2 Work 账本核心对象（`crates/kiana-session/src/subagent/{work_store,work}.rs`）
- **`WorkLifecycle`（10 态）**：`Open` | `Running` | `AwaitingApproval` | `Submitted` | `Accepted` | `UserAcceptedUnverified` | `Rejected` | `Closed` | `Archived` | `NeedsManualReconciliation`。
- **`WorkHeader`**：`work_uid: String`, `work_id: WorkId(i64)`, `conversation_id`, `owner_conversation_id`, `forked_from`, `revision: u64`, `owner_epoch: u64`, `title`, `objective`, `constraints: Vec<String>`, `acceptance_criteria: Vec<String>`, `state: WorkLifecycle`, `active_run_id: Option<RunId>`, `runs: BTreeMap<String, WorkRecord>`, `acceptance_report`, `created_at_ms`, `updated_at_ms`。
- **`WorkEvidence`**：`seq: u64`, `tool: String`, `tool_call_id: Option<String>`, `args_sha256: String`, `output_sha256: String`, `arguments: Option<Value>`（>8 KiB 置 `None`）, `output: Option<Value>`（>8 KiB 置 `None`）, `status`, `host_builtin: Option<bool>`。

#### 5. L3 集群、契约与驾驶舱投影核心对象
- **`RoleCharter`**（`crates/kiana-session/src/role_charter.rs`）：`role_id`, `goal`, `owned_paths: Vec<String>`, `allowed_tools: Vec<String>`, `forbidden_actions: Vec<String>`, `authority_tier: AuthorityTier::{ReadOnly, WorkspaceWrite, Elevated}`, `delegation_budget`, `verification_policy`, `max_turns`, `max_tokens`, `max_cost_usd`。
- **`FileTouch` / `FileHunk`**（`crates/kiana-session/src/cockpit_projection.rs:23-76`）：
  ```rust
  pub struct TouchScope { pub space_id: String, pub work_uid: Option<String>, pub run_id: String }
  pub enum Touch { Read, Modified, Conflict, Verified }
  pub struct FileHunk {
      pub start_line: u64, pub end_line: u64, pub kind: HunkKind, // Add | Modify | Delete
      pub worker: Option<String>, pub step_label: Option<String>, pub decision_id: Option<String>,
  }
  pub struct FileTouch {
      pub space_id: String, pub work_uid: Option<String>, pub path: String,
      pub touch: Touch, pub hunks: Vec<FileHunk>, pub range: Option<(u64, u64)>, pub sequence: u64,
  }
  ```
- **`ContextXRay` & `CacheLedgerSnapshot`**（`crates/kiana-session/src/cockpit_projection/{context_xray,cache_ledger}.rs`）：含 5 桶（`rules`/`plan`/`memory`/`files`/`history`）、7 层 `system_prompt_layers`（区分 `CACHED_PREFIX` / `DYNAMIC_SUFFIX`）与 4 类 `CacheMissReason`（`NormalSuffixGrowth` / `CompactionRepay` / `UpstreamTtlExpired` / `ModelOrPrefixChanged`）。
- **核心 Trait 契约**：`kiana_tui::Tui` & `Component`、`kiana_agent_core::AgentTool`、`kiana_durable::types::{Storage, Tx, Session}`、`kiana_durable::env::ExecutionEnv`、`kiana_ext_api::ExtensionUiContext`、`kiana_session_core::ReadonlySessionManager`。

---

## 8. 用户操作场景（基于真实代码实现的端到端流程与断点）

以下 8 个场景严格按当前代码路径还原真实步骤，明确标出哪些环节顺畅可用、哪些环节存在默认门控或真实断点。

### 场景 1：普通对话与代码修改（`AS-IS`）
- **TUI 路径**：执行 `kiana`（默认主屏 `TuiMode::Regular`）→ 若无凭据则原地进入 `BottomMode::FirstRun`（`cockpit_first_run.rs`）探测本地 Ollama 或配置 Key；首次进仓弹出 Workspace Trust → 输入自然语言（可用 `@` 引用文件）→ `AgentSession::prompt` 编译 7 层提示词（`AgentPrecision`）并调用模型 → 模型并发执行 `read`/`grep`/`find`（归并入折叠 `ExecCell`）→ 执行 `edit`/`write`/`apply_patch` 前先走 `PreToolUse` Hook、`PermissionEngine` 审批（非 CSI-u 终端可按 `y`/`a`/`n`）及 `ReadStateRegistry` 防冲突校验；开启默认 `checkpoints_only` 时在首个写工具前自动建 shadow-git 检查点 → 结果写盘 JSONL（每次 `fsync`）并在聊天流呈现差异。*真实局限：编辑后不会自动跑 LSP 诊断回喂模型。*
- **Desktop 路径**：启动 Tauri App（自动拉起 `kiana-host --protocol http`）→ 点击打开目录并确认信任横幅 → 在 `LiveChat` 发消息（也可在 Monaco 中选中代码引用到输入框）→ 右侧 Cockpit 展示 `ExecCell` 与内联审批卡 → 代码改动在左侧 `ChangesDiffPanel` 查看，但**由于缺少 `notify` 工作区监听，若 Agent 刚改完文件，Monaco 编辑器与文件树仅靠 `cockpit.exec_cell` 写入计数触发刷新，外部工具或 `bash` 修改不会实时感知**。

### 场景 2：创建一个复杂 Work（`PARTIAL` — 端间割裂明显）
- **前提门控**：默认交互 CLI 仅启用 `checkpoints_only`，必须先在 `settings.json` 配 `"continuity": {"work": true, "background": true, "execution": true, "acceptance": true}` 或设环境变量 `KIANA_CONTINUITY=1`。
- **TUI 路径（`AS-IS` 开启后）**：在对话框输入 `/work create "重构鉴权模块" --accept "tests_passed:cargo test -p auth"` → `panel_commands::execute_work` 调用 `AgentSession::create_work` 在 `DurableWorkStore` 写入 `WorkHeader`（状态 `Open`，分配 `work_uid` 与递增 `work_id`）→ 执行 `/work use 1` 写入 `kiana.work.focus` 激活隔离作用域 → 可按 `F2` 打开 `WorkbenchOverlay` 或 `Ctrl+B` 查看 `Acceptance` 页。*断点：`/work contract`、`/work plan`、`/work subpm` 等 25 个扩展子命令均未实装；主会话系统提示词也不会切换为 `WorkMasterPm`。*
- **Desktop 路径（`PARTIAL` 断点）**：
  - `LiveWorkbench.tsx` 左侧 `Works` 面板**没有“新建 Work”按钮**；在 `LiveChat` 中输入 `/work create ...` 不会被拦截，而是被当作普通聊天发给 LLM。
  - **唯一实际可用的 Desktop 创建入口**是右侧 `Plan` 面板中的 `WorkflowStepsPanel`：配置/选择工作流并点击运行 → `POST /api/v1/workflows/{id}/run` → 后端 `WorkGovernance` 自动调用 `session.create_work(...)` 创建 v2 `WorkHeader` 并在内存构造 `WorkProject` 启动 L3 `WorkflowRun`。

### 场景 3：多 Agent 并行完成工程任务（`AS-IS` 子代理 / `PARTIAL` Fleet）
- **路径 A — Agents 模式 `task` 工具子代理（TUI & Desktop 均可用）**：模型单轮可并发发起多个 `task` 工具调用（可指定 `.kiana/agents/*.md` 角色、`isolation: "worktree"`、`run_in_background: true` 与必填 `acceptance_criteria`）→ `SubagentRuntime` 在独立子 `AgentSession` + 子 JSONL + Git Worktree 中运行，继承收窄权限与共享预算 → 结束后有改动则保留 worktree 并在 `WorkRecord` 记录 `WorkIsolation.path`。
  - *真实断点*：① `delegation.rs` 硬编码 `WorkApproval::Headless`，子代理一旦碰到需用户确认的操作直接被静默 `Deny` 而非冒泡审批；② `runner.rs` 未调用 `capture_delta()`，无结构化文件 diff 汇总；③ 子代理不自动合入父目录，手动 `apply_delta`（`git apply`）会丢弃全部 Agent 归因。
- **路径 B — Desktop HTTP `Fleet` 与 `WorkflowRun`（仅 `kiana-host --protocol http`）**：经 `/api/v1/fleet/spawn` 或 `/api/v1/workflows/{id}/run` 派生多 `AgentNode`（附 `RoleCharter` 与 `write_scope`）；`Fleet::plan_fan_out` 检测到写域重叠自动升档为 `Worktree`；用户可在 `FleetTreePanel` 实时查看树状进度并执行 `send`/`pause`/`resume`/`handoff`/`cancel`，或在 `WorkflowStepsPanel` 执行热编辑 `patch_live` 与单节点 `replay_node`。*真实断点：TUI/CLI 不可见不可控；无自动跨 worktree 组合验收合入引擎；`FleetReceipt.evidence_refs` 混染模型自述与宿主实证。*

### 场景 4：用户在后台任务运行时继续对话（`AS-IS` 开启 `continuity.background` 后）
- 当后台运行 `bash(background=true)`（走 `BackgroundTaskManager::start` 管道落盘）或后台 `task(run_in_background=true)`（走 `start_local` 在 `LocalSet` 协作执行）时，前台输入框始终保持可编辑。
- 若主会话正处于流式生成中：
  - 用户直接发送消息或按 `Alt+S` 打开 `BottomMode::Steer` 输入纠偏 → 入队 `StreamingBehavior::Steer`，`ToolScheduler` 在当前工具完成瞬间**跳过本批剩余工具调用**并立刻将纠偏注入下一轮模型请求；
  - 按 `Alt+Enter`（Win/WSL `Ctrl+Q`）入队 `FollowUp`，等待当前回合空闲后自动续跑；
  - 通过 `/queue` 可原地编辑或删改排队消息，`Alt+Up` 出队回编辑框；
  - 通过 `/tasks` 查看后台任务状态与日志；后台任务结束产生的 `kiana.background-task` 通知按至少一次语义在回合边界回送会话。
- *真实局限*：后台 `bash` 非 PTY（不支持交互式 TUI 子程序）；TUI 流式期间若 `prompt` 提交报错会被 `commands/mod.rs:1397, 1426` 静默吞掉。

### 场景 5：切换 Work 后恢复原工作（A → B → A）（`AS-IS` TUI / `PARTIAL` Desktop）
- **TUI 路径（`AS-IS`）**：
  1. 在 Work A 推进数轮后，执行 `/work use B`（或按 `Alt+2`）→ JSONL 追加 `kiana.work.focus(B)`；后续对话在 `work_context::resolve_scope` 中完全剔除 Work A 的历史与检查点，Dispatch Attestation 校验出站线缆摘要，确保零串味；若期间触发压缩，只写 Work B 专属 `kiana.work.context_checkpoint`。
  2. 处理完 Work B 后执行 `/work use A` → 追加 `kiana.work.focus(A)`，自动恢复 Work A 先前的消息片段与 Work A 专属压缩检查点。
  3. 若尝试执行 `/work clear` 回到无焦点对话，只要存在 Work 且未开 `/work legacy on`，发送消息将被 `ContextScopeError::WorkFocusRequired` 拦截。
- **Desktop 路径（`PARTIAL` 隐藏缺陷）**：在顶栏选 `"work"` 并切换下拉框中的 Work A / Work B，发消息前 `liveSession.ts:303-309` 自动调用 `focus.use` 刷新 `focus_epoch`；**但若用户把顶栏切回 `"agent"` 模式，`liveSession.ts` 从未调用 `focus.release`**，后端会话实际仍锁在刚才的 Work 焦点上！同时 `work_d2` Concord 事实过期自动失效未接线，切回 Work A 时无法自动检测在 Work B 期间已被改动的文件事实。

### 场景 6：审查 Agent 修改的代码（`AS-IS`）
- **TUI 路径**：执行 `/diff [path]` 或 `/diff --fullscreen`（≥110 列自动双栏分屏，带语法高亮与 CJK 词级行内 Diff），或按 `Ctrl+B` 打开右侧 Inspector `Changes` 页浏览改动文件列表。
- **Desktop IDE 路径**：
  - 打开 `ChangesDiffPanel`（`@pierre/diffs` 渲染），支持按一级目录（`group=logical`）或完整目录（`group=tree`）浏览，对每个 Hunk 执行真实 **`Accept` / `Revert` / `Stage` / `Unstage`**（基于确定性 `hunk_id` + `git apply`），支持 **10 步 `git/undo` 撤销**，并可写行内批注汇总后通过 `steer` 批量回传 Agent 返工；
  - 在 Monaco 编辑器中查看 `agent_hunks` 侧边 Gutter 标记并支持单击 Hunk 撤销，遇并发磁盘修改弹 409 `MonacoMerge` 三方合并；
  - 审阅完毕后可调用 `git/commit`（强制经 Secret Shield 扫描后通过临时索引原子提交）。
- **真实限制**：① `git/diff?scope=work:<uid>` 后端硬编码返回空列表，无法按单个 Work 过滤 Diff；② `DiffFile.verified` 恒为 `false`；③ `group=logical` 不是语义分组，且无代码块移动检测。

### 场景 7：追踪某段代码的修改来源和关联任务（`PARTIAL` — 严重受限）
基于第 6 节审计，用户今天能做到的溯源上限非常明确：
1. **Desktop 当前进程内（未重启前）**：打开文件时 `GET /api/v1/spaces/{id}/file` 会附带内存态 `agent_hunks`，鼠标悬停 Monaco Gutter 仅能看到粗粒度 `worker`（`"Agent"` 或 `"Subagent"`）、可选 `step_label` 与 `decision_id`（仅在弹过审批时存在，为 `approval_id`）；**一旦重启 `kiana-host`、超过 32 个 Run、修改来自子代理/`bash`/`MCP`、或下方经过后续编辑导致行号偏移，该标记即消失或错位**。
2. **Git 历史级**：调用 `GET /api/v1/spaces/{id}/git/blame` 仅返回 `git blame --porcelain` 的 Git Commit/Author，不含任何 Kiana Work/Task/Agent 元数据。
3. **手工深挖日志**：用户只能手工在会话 JSONL 文件中线性搜索文件名与 `edit`/`apply_patch` 的 `ToolResultMessage.details`，再比对 `kiana.work.focus` 时间位置人工推断所属 Work，且无法从代码行直接反查 enclosing 符号、触发该子代理的父 `tool_call_id`、关联的 `FleetTask`、工程决策理由或通过该改动的测试记录。

### 场景 8：中断、恢复、回滚和验收工作（`AS-IS` 核心闭环 / `PARTIAL` 扩展能力）
1. **中断（`AS-IS`）**：TUI 按 `Esc`（按 5 级优先级先关叠加层再中止流式生成并将排队消息退回编辑框，或中止 `!` bash）；Desktop 点击 `MissionPulseBar` 的 `Stop`（`session.interrupt`）或 `Pause`（依次尝试暂停运行中的 `WorkflowRun` → 运行中的 `Fleet` Agent → 中断会话）。
2. **崩溃恢复（`AS-IS`）**：进程意外中止/SIGKILL 后重启同一会话 → `SessionWriterLease` 确保单写者互斥 → `ExecutionController` 接管 → `startup_recovery` 自动为悬空 `toolCall` 补齐合成错误 `toolResult`、按两阶段标记重放中断的用户提示、并将未终结的孤儿 Work Run 标记中断与释放续跑锚点；Desktop 断连重启后经 `ReplayEngine` / `KianaDaemonClient` 携带 `?since=` 续传并在 `overflow`/`E_SEQ_GAP` 时自动全量 Resync。
3. **回滚（`AS-IS`）**：
   - 会话与代码回退：执行 `/rewind`（别名 `/checkpoint`）、`/undo` 或 `/restore [list|<sha> confirm]`，基于私有 shadow-git 检查点提供三粒度回退（`CodeOnly` / `ConversationOnly` / `CodeAndConversation`，若会话回退失败则原子回滚代码恢复）；
   - IDE 细粒度撤销：Desktop 支持 `git/hunk` 撤销（10 步 `git/undo`）与多文件替换撤销（10 步 `replace/undo`）；配置回滚支持 `kiana config rollback`。
4. **验收工作（`AS-IS` 基础门禁 / `PARTIAL` 独立验收与截断缺陷）**：
   - Worker 完成后 Work 进入 `Submitted`（绝不自动 `Accepted`）；
   - 执行 `/work verify`（或离线 `kiana work check --ci`）调用 `AgentSession::verify_work` 核验冻结 `acceptance_criteria` SHA-256、主机内建 `WorkEvidence` 摘要与 git 工作区修订，通过则写 `kiana.work.verification` 并迁至 `Accepted`，失败则保持 `Unverified` 可执行 `/work rework` 开新 Run 返工；
   - 若用户明确决定跳过机器验证，可经 `force_accept_work` 附理由落盘 `kiana.work.user_acceptance` 进入独立审计态 `UserAcceptedUnverified`；
   - **实战陷阱**：① `WorkEvidence` 超过 8 KiB 丢原文会导致大型测试套验证掉入 `Unverifiable`；② `work_d3` 独立洁净工作区 Verifier、`SpecTestConflict` 与多 Worktree 组合验收尚未接入该入口；③ Desktop `v3_control/live_adapter` 的 `AcceptanceKey` 中 `base`/`head`/`test_source_hash` 为空字符串。

---

## 附录：审计核验范围与方法说明

- **源码覆核范围**：完整盘点 37 个根工作区 Rust crate（2,445 个 `.rs` 文件）、`desktop/ui`（SolidJS + Vite + Monaco + `@pierre/diffs` + `ghostty-web`）、`desktop/src-tauri`（Tauri 2）、`protocol/`（`manifest.json`、`schema.d.ts`、`ide-local-v1.schema.json`）以及 `crates/kiana-sdk`、`sdks/typescript`、`sdks/python`。
- **排除与防误导措施**：已严格排除 `reference_project/` 与 `reference_paper/`；针对文档与代码不一致处（包括 `CLAUDE.md`/`ARCHITECTURE_OVERVIEW.md` 的旧 React 描述、`CHANGELOG.md` 的自更新 Ed25519/SQLite/集群接线描述、`startup_session.rs` 跳过旧首次向导、`cockpit_inspector.rs` 丢弃 `ContextControls`、`liveSession.ts` 的前端模式切换行为），均直接读取对应源码行交叉确认。
- **代码零改动承诺**：本次任务仅新建本审计报告文件 `Kiana-Product-Architecture-Audit.md`，未修改仓库任何既有源码或配置文件。
