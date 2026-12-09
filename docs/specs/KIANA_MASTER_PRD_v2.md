# Kiana 产品需求文档（Master PRD v2.0）

> **产品全称**：Kiana — Work-Centric Heterogeneous Agent Platform（工作中心型异构代理平台）  
> **文档版本**：v2.2（统合总览 + 389 项 PM 追踪 + Grok Bot 式唯一云端主 PM / 四层记忆同步 / EasyTier P2P / `new-api` 组合计费 / Kiana Hub 应用市场）  
> **基准日期**：2026-12-03  
> **与 Code Review 协同边界**：仓库 `reports/crate-gap-audit/`（342 项工程缺陷）由当前 Code Review 修复线并行推进；本文档在吸收安全/耐久硬底线的基础上，**完整覆盖全部 37 Crates × 389 项 PM 体验评审条目**（`135 Must-Have + 123 Quick-Win + 94 Should-Have + 37 Nice-to-Have`）、17 款全球竞品对标能力，以及云端唯一主 PM、多设备 P2P 协同与 Kiana Hub 应用市场完整规格。  
> **适用范围**：Kiana Rust Workspace 全量 37 Crates（L0–L15）+ `desktop/`（Tauri 2 + React）+ `web/`（PWA/Web 控制台）+ `cloud/kiana-worker/`（云端/自托管执行面）+ `protocol/`（控制面协议 v3 & ACP v1/v2）  
> **权威输入源**：  
> 1. 创始产品构想：[Kiana_Work_设计想法总览.md](../archive/Kiana_Work_设计想法总览.md)（2026-11-26）
> 2. 既有 v1.0 架构规格：[01_KIANA_PRODUCT_SPEC.md](./01_KIANA_PRODUCT_SPEC.md)（2026-11-10）  
> 3. 架构分层与跨切面约束：[ARCHITECTURE_OVERVIEW.md](../ARCHITECTURE_OVERVIEW.md)、[protocol.md](../protocol.md)、[SANDBOX.md](../SANDBOX.md)  
> 4. 37 Crate 源码级代码审计与体验审计：`reports/crate-gap-audit/00-summary.md`（342 项工程缺陷）、`reports/crate-pm-audit/00-pm-summary.md`（389 项 PM/UX 改进，当前全仓均分 5.26/10）  
> 5. 全球 17 款主流产品官方文档深度对标：`reports/crate-pm-audit/03-global-products-deep-dive.md`  
> **重要声明**：本文档定义的是**目标产品规格与验收契约**，不代表当前分支已全部实现；所有“现状基线”均基于仓库代码与审计实测，未通过真实产品路径可执行验收的能力均视为 `UNVERIFIED`。

---

## 目录

- [第 1 章 文档定位、产品愿景与北极星指标](#第-1-章-文档定位产品愿景与北极星指标)
- [第 2 章 目标用户画像、核心场景与端到端用户旅程](#第-2-章-目标用户画像核心场景与端到端用户旅程)
- [第 3 章 产品形态矩阵、统一信息架构与配置治理](#第-3-章-产品形态矩阵统一信息架构与配置治理)
- [第 4 章 模块 1：冷启动、入门引导、CLI 命令族与终端 TUI](#第-4-章-模块-1冷启动入门引导cli-命令族与终端-tui)
- [第 5 章 模块 2：Work-Centric 异构代理编排、持久化与独立验收闭环](#第-5-章-模块-2work-centric-异构代理编排持久化与独立验收闭环)
- [第 6 章 模块 3：上下文编译、防毒长期记忆与代码库认知](#第-6-章-模块-3上下文编译防毒长期记忆与代码库认知)
- [第 7 章 模块 4：高密度工具引擎、`kiana-codemode`（PTC）与原生编码工具链](#第-7-章-模块-4高密度工具引擎kiana-codemodeptc与原生编码工具链)
- [第 8 章 模块 5：纵深安全架构、Workspace Trust、OS 沙箱与去疲劳审批](#第-8-章-模块-5纵深安全架构workspace-trustos-沙箱与去疲劳审批)
- [第 9 章 模块 6：双向 ACP 协议、桌面指挥台、远端/云端自托管与移动远控](#第-9-章-模块-6双向-acp-协议桌面指挥台远端云端自托管与移动远控)
- [第 10 章 模块 7：透明模型路由、Hooks 2.0、MCP/扩展/Sidecars、SDK 与评测](#第-10-章-模块-7透明模型路由hooks-20mcp扩展sidecarssdk-与评测)
- [第 11 章 非功能需求（性能、可靠性、安全、CJK/i18n 与无障碍）](#第-11-章-非功能需求性能可靠性安全cjki18n-与无障碍)
- [第 12 章 EARS 验收标准、可执行发布门禁与科学证伪实验](#第-12-章-ears-验收标准可执行发布门禁与科学证伪实验)
- [第 13 章 37 Crates 依赖纪律与四阶段发布路线图](#第-13-章-37-crates-依赖纪律与四阶段发布路线图)
- [第 14 章 开放待决问题登记簿与强制 ADR 清单](#第-14-章-开放待决问题登记簿与强制-adr-清单)
- [第 15 章 附录：37 Crates PM 体验评审全量闭环细则（389/389 追踪矩阵 · Sprint 0 清单 · 8 条发版红线）](#第-15-章-附录37-crates-pm-体验评审全量闭环细则389389-追踪矩阵--sprint-0-清单--8-条发版红线)

---

# 第 1 章 文档定位、产品愿景与北极星指标

## 1.1 一句话产品定位

> **用户感觉一直在和同一个助手说话；系统实际围绕可持续的 `Work` 组织执行。`Work Agent`（PM）只负责思考、拆解、调度与裁决，按需动态组队；异构 `Worker` 在隔离环境中干活、取证；`Context Compiler` 只给每次模型调用构建当前决策所需且仍然有效的有界上下文；所有交付必须通过绑定版本的独立机器证据验收。**

三项不可动摇的架构公理：
1. **Conversation as Interface（对话即界面）**：前台连续对话是人类交互入口，但绝非任务状态的权威数据库。
2. **Work as State（工作即状态）**：`Work`、`Run`、`Evidence`、`Artifact` 与不可变 `Event` 是唯一权威状态来源，跨多轮压缩、多任务切换与进程崩溃持久存在。
3. **Context as Computed View（上下文即计算视图）**：每次发往 LLM 的请求均经由单一强制 `Context Compiler` 路径动态编译并留存可审计的 `ContextRevision`，外部数据永远不能自动升级为系统指令。

## 1.2 战略差异化定位：为什么 Kiana 不是“第 18 个 Claude Code 克隆”

结合对全球 17 款一线产品的官方文档深度拆解，商业巨头已在“封闭云订阅 + 专属前沿模型”筑起高墙，但留下了一个清晰且巨大的结构性空白带。Kiana 立足 **Rust Edition 2024 单二进制性能 + 开源纯本地优先 + 零入站企业私有化**，以四张现成技术底牌形成错位竞争：

| 差异化王牌 | 对应 Kiana 现有底座 | 竞品对比与不可替代价值 |
|---|---|---|
| **王牌 1：Work-Centric 契约先行 + 独立双层验收** | `kiana-durable` + `kiana-chord` + `kiana-session-core`（Protocol v3） | 对标 Factory Missions + Kiro SDD/PBT + Jules Planning Critic，但开源、本地优先、且专为**让中等/国产模型（如 DeepSeek/Qwen）也能可靠交付复杂工程**设计。 |
| **王牌 2：Wasm/QuickJS 编程式工具调用（PTC）** | `kiana-codemode`（`wasmtime` + 嵌入 `quickjs-wasi` 3.6.2） | 全球 17 家中仅 Factory Droid 将 PTC 做成核心护城河（300 次调用输入 token 从 310 万压降至 6.1 万）；Kiana 已有原生底座，可直接打通为高密度检索/聚合引擎。 |
| **王牌 3：双向 ACP v1/v2 + 异构多 Harness 编排** | `kiana-headless-protocol` + `kiana-host` + `desktop/` + `acp-rust-sdk` | 对标 Zed ACP + Warp Oz + GitHub Agent HQ：向外以 `kiana --acp` 零前端成本进驻 Zed/JetBrains/Neovim/VS Code；向内纳管外部 Claude Code/Codex/外部执行器，兑现真·异构平台。 |
| **王牌 4：纯本地纵深 OS 沙箱 + 零入站自托管执行面** | `kiana-sandbox` + `kiana-permissions` + `kiana-env` + `cloud/kiana-worker` | 零 Node.js 运行时分发、4 依赖远端二进制、`bwrap`/Seatbelt/Landlock + Workspace Trust + 443 纯出站 WebSocket Docker/K8s Worker，零硬编码外部域名（`KIANA_API_BASE_URL`），精准击中政企内网/国产模型/数据主权刚需。 |

## 1.3 必须绝对守护的现有产品王牌（Top Delighters 不可退化红线）

任何后续迭代与重构严禁破坏以下已被审计确认为“持平或领先一线竞品”的既有微体验：
1. **精细会话掌控**：`/side` 零工具副作用旁白会话；`/restore` 三粒度回退（`CodeOnly` / `ConversationOnly` / `CodeAndConversation`）保护手改；`/tree` 非破坏性分支树导航与单分支抽取；`/queue` 流式输出中可原地编辑 `steer`/`followUp` 队列；`/copy code` 单代码块精准复制。
2. **终端与多语言原生质感**：`kiana-theme` 的 OKLab 对比度自适应 `system` 主题 + Mode 2031 实时明暗跟随；`kiana-tui` 内置 Unicode 17.0 / ICU 78.3 CJK 与东南亚词典 + Apple Terminal/SSH 深度兼容；`WorkingStatusIndicator` 与 `ComposerHints` 18 列极限窄屏不溢出 + `KIANA_REDUCED_MOTION`。
3. **重度编码安全网**：`kiana-tools` 原子多 Edit 引擎 + 五重指纹 `ReadBeforeEdit` + macOS 截图隐形字符（U+202F/NFD）容错；`kiana-agent-core` 预算耗尽时的“无工具 Final Turn”体面总结；`kiana-compaction` 压前保护最近 40k 工具输出且 ≥20k 净省才动刀守护 Prompt Cache；经济性驱动的 Prompt Cache 自动预热（净省 ≥$0.05 才续命）；42 个含国产编码套餐（DeepSeek/Moonshot-CN/MiniMax-CN/ZAI-Coding）内置 Provider。
4. **轻量化分发基因**：零 Node.js 单二进制直跑 TypeScript 扩展（`kiana-extensions`）；4 依赖远端守护 `kiana-env`；纯离线单文件含 CJK 排版的 HTML 导出（`kiana-export`）；`KIANA_API_BASE_URL` 严格无硬编码上游域名。

## 1.4 显式非目标（Explicit Non-Goals）

在核心门禁（G0–G4）全部实测通过之前，本项目明确不做以下事项：
- **不**自建闭源重型云端向量托管服务或强制用户上传源码建立商业 RAG（坚持本地优先 + 可选私有化）；
- **不**自研闭源 Electron 重型代码编辑器替代 VS Code/JetBrains/Zed（Desktop App 定位为轻量 Tauri 2 **多代理任务指挥台 + Diff 审阅台**，代码深度编辑通过双向 ACP 与外部编辑器互通）；
- **不**移植明确划出边界的浏览器/Workers 目标（`kiana-durable` 的 IndexedDB 与 Cloudflare Workers/DO 占位保持显式报错，符合 `ARCHITECTURE.md` §8）；
- **不**为概念模块盲目新建 Crate 或另起平行 Runtime（严格演进现有 37 Crates 依赖 DAG）；
- **不**在缺乏真机对照评测证据前宣称“短上下文必然优于长上下文”或“多代理必然胜过单代理”。

## 1.5 北极星指标与产品量化目标（v2.0 验收基线）

| 维度 | 指标定义 | 当前基线（实测/审计） | Sprint 0+Wave 1 目标 | v2.0 完整体目标 |
|---|---|---|---|---|
| **全仓体验综合分** | 37 Crates 五维 PM 均分（10 分制） | 5.26（反馈透明度 4.62） | ≥ 6.8（反馈 ≥ 6.5） | **≥ 8.2（0 个 Crate < 7.0）** |
| **冷启动速度** | `kiana --help` 响应 / 交互首屏可用（P95） | ~1–3s（被 `doctor`/迁移阻塞） | `--help` < 15ms / 首屏 < 150ms | **`--help` < 10ms / 首屏 < 100ms** |
| **首次成功时间（TTFS）** | 新用户安装 → 完成首轮有效代码问答 | 常因无 Key 踢出/Ollama 失败中断 | ≤ 90 秒（零踢出闭环） | **≤ 60 秒（含本地模型自动探测）** |
| **中文/CJK 回归通过率** | 中文指令、分词检索、Diff、IME、Token 估算套件 | 多项硬失效（见病灶 6） | ≥ 95% | **100% 一等公民回归通过** |
| **安全越界漏放率** | 未信任仓提权 / 密钥读泄漏 / `.git` 篡改 / MCP 越权 | 存在全盘可读与盲签面 | 0 已知 P0 漏洞 | **SEC-01..05 100% PASS** |
| **长程任务防伪完成率** | 严格模式下未验证/测挂任务误标 `Accepted` 比例 | 未强制门禁 | 0%（单 Worker 门禁） | **0%（含多 Worker 组合版本验收）** |
| **高密度检索 Token 降幅** | ≥6 次工具调用的复杂检索任务（开启 PTC vs 传统循环） | 基线 1.0x | — | **输入 Token 降低 ≥ 40%（批处理 ≥ 70%）** |
| **多任务切换隔离率** | A→B→A 切换在 Provider 线缆层捕获的跨 Work 泄露率 | 未达标（全分支投影） | — | **0% 私有历史泄露 + 原时间线 100% 完整** |
| **TS/Node 残影清零率** | 用户可见报错/日志/帮助中的 V8/Node/TypeBox 露馅项 | 36 项残影 | 100% 清零 | **CI 静态文本守卫 0 回归** |

---

# 第 2 章 目标用户画像、核心场景与端到端用户旅程

## 2.1 六大核心用户画像与痛点映射

| # | 用户画像 | 典型环境与工具栈 | 核心诉求（Jobs-to-be-Done） | 当前最致命断点 |
|---|---|---|---|---|
| **P1** | **首次冷启动的新手开发者** | macOS/Linux/WSL2 终端，持 DeepSeek/Anthropic/OpenAI Key 或本机 Ollama | 1 分钟内装完、连上已有模型、跑通第一条代码解释/修改任务 | `--help` 卡顿、向导无 Key 踢出重启、默认勾遥测、Ollama 开箱报错 |
| **P2** | **高频日常终端编码者**（4–8h/天） | `tmux`/SSH/Ghostty/iTerm2/Terminal.app，高频写代码/审 Diff/跑单测 | 丝滑心流、少弹窗但不裸奔、清晰 Diff、真即时插话、稳定复制与中文 IME | 危险审批死锁、「总是允许」死循环、`bash` 无后台/PTY、LSP 关、中文词级全行反显 |
| **P3** | **长任务、大仓重构与多代理用户** | 中大型 Monorepo（多模块、跨日重构、多任务频繁切换 A↔B） | 一条对话无缝切多任务不串味、后台并发干活、压缩不失忆、独立验收不造假 | Work 建完即拦+10 空壳、PTL 未接线满窗死锁、Memory 默认关、Subagent 零进度 |
| **P4** | **团队 Tech Lead 与企业安全管理员** | 自建 GitLab/GitHub、内网代理/私有 CA/mTLS、国产模型网关、等保/审计 | 不可绕过安全基线、防恶意仓库提权、零入站私有化部署、可审计成本与规则 | 无 Workspace Trust 完整门禁、11 层配置无溯源、沙箱断网一刀切、企业 CA 绕过 |
| **P5** | **桌面指挥官、IDE 与远端开发者** | Tauri Desktop、Zed/JetBrains/VS Code、云主机 SSH/Docker、通勤手机端 | 桌面满血多任务看板与逻辑 Diff 审阅、IDE 原生接入、离开工位手机审批/盯进度 | `kiana-host` 离线残血、ACP 0 实现、SSH 零 CLI 入口且 30s 断杀、无移动卡片远控 |
| **P6** | **扩展作者、SDK/CI 与评测工程师** | TS/Python/Rust 应用、GitHub/GitLab CI、模型与 Prompt 对比实验 | 写扩展有类型/行号/热重载、多语言 SDK 与稳定 JSON Schema、真实模型回归评测 | 无 `.d.ts` 与 SourceMap、`/reload` 空壳、缺 TS/Py SDK、`kiana-evals` 锁死 Mock |

## 2.2 五条核心端到端主流程（必须 100% 真实路径跑通）

### 旅程 1：零摩擦冷启动（目标 ≤ 60 秒）
```mermaid
flowchart LR
    A["执行 kiana"] --> B{"已有有效凭据/模型?"}
    B -- "是" --> C["<100ms 渲染主屏\n后台异步跑 doctor + 版本检查"]
    B -- "否" --> D["零退出交互向导\n1. 选择/搜索 Provider 或自动探测本地 Ollama/vLLM\n2. 浏览器 OAuth(OSC 8) 或原地粘贴 Key(即测连通)\n3. 隐私设置(默认 Opt-out 遥测)\n4. 允许 ← 回退修改"]
    D --> E{"项目目录首次访问?"}
    E -- "是" --> F["Workspace Trust 审阅卡\n明示仓库内 .kiana/rules, hooks, mcp 清单"]
    E -- "否" --> C
    F --> C
```

### 旅程 2：高频日常编码与去疲劳审批心流
```mermaid
flowchart LR
    U["用户自然语言/中文指令\n(可选 Ctrl+P Prompt Enhancer)"] --> P{"是否复杂需求?"}
    P -- "是 (/plan 或自动提议)" --> PL["只读调研 + 产出 plan.md\n支持 c 行内批注 / s 带意见打回 / a 批准\n(含 Plan 版本历史)"]
    P -- "否" --> E["执行轮次\n• 常规读/写/测试在 proceed-in-sandbox 自动放行\n• 大批量检索优先走 kiana-codemode (PTC)\n• 越界/高危弹三态审批(含 Tab 附纠偏意见)"]
    PL --> E
    E --> V["自动验证闭环\n• kiana-lsp 实时诊断\n• 沙箱/PTY 跑测试\n• CJK 友好语法+词级 Diff 呈现"]
    V --> R{"用户审阅"}
    R -- "满意" --> DONE["提交/继续\n(可选 /skillify 沉淀技能 或 /handoff 开新阶段)"]
    R -- "跑偏/回退" --> RW["Esc+Esc 四态 Rewind\n(仅代码 / 仅对话 / 双回退 / 从此局部摘要)\n或运行中 Enter 真即时 Steering"]
```

### 旅程 3：Work-Centric 多任务切换（A → B → A）与独立验收闭环
```mermaid
sequenceDiagram
    participant User as 用户（单一连续对话）
    participant PM as Work Agent (PM · 短上下文)
    participant CC as Context Compiler
    participant W as 隔离 Worker (Worktree + 全新上下文)
    participant V as 独立 Validator / Critic

    User->>PM: 启动任务 A（复杂重构）
    PM->>PM: Confidence Scoping (High/Medium/Low) + 锁定 validation-contract.md
    PM->>W: 派发 Work A Run#1（受限能力集 ⊆ 用户授权）
    Note over W: 后台独立 Worktree 干活，实时推 Lakeview 进度摘要
    User->>PM: 临时插队处理紧急 Bug B（/work switch B 或新建）
    PM->>CC: 编译 Work B 上下文（强制隔离 Work A 私有历史）
    CC-->>PM: ContextRevision(work=B, digest=...)
    PM-->>User: 快速处理并验收 Bug B
    W-->>V: Work A 提交四段回执（结论+证据定位+版本+未知项）→ 状态 Submitted
    V->>V: 隔离上下文核验契约（单测/LSP/PBT/回归）→ 绑定 commit/dirty 摘要
    V-->>PM: 独立验证通过 → 状态 Accepted（不通过则转 NeedsRepair 派返工）
    User->>PM: 切回 Work A（/work switch A）
    PM->>CC: 重新编译 Work A（自动校验事实版本有效性，过滤过期事实）
    PM-->>User: 精准汇报 Work A 验收证据与 Diff，待最终合并
```

### 旅程 4：本地 ↔ 云端/SSH 混合移交闭环
1. 开发者在本地 `kiana` / Desktop 低延迟探索代码并敲定方案；
2. 遇到长耗时全量测试、跨夜迁移或需释放本机算力时，执行 `/delegate`（或 Desktop 一键 Cloud Handoff）将 Work 契约与当前分支补丁移交至 `cloud/kiana-worker`（443 纯出站自托管 Docker/K8s）或 `kiana ssh` 远端 `kiana-env`；
3. 后台执行期间可在终端 Dashboard、Tauri Desktop、手机 `/gateway` Web UI 或企微/飞书/钉钉卡片查看 Lakeview 进度与审批越界操作；
4. 任务完成后（或中途 WIP 阶段），本地一行 **`kiana remote pull --apply <run-id>`** 拉回补丁跑验或直接创建 PR。

### 旅程 5：多端生态互通（ACP + Desktop + IDE）
- **向外输出能力**：开发者在 Zed / JetBrains / Neovim / VS Code 中通过标准 ACP 协议拉起 `kiana --acp`，直接复用 Kiana 的 Work、PTC、沙箱与国产/自定义模型；
- **向内聚合异构执行器**：在 Kiana Desktop（Tauri 2）指挥台中，同一个 Work 下的不同子任务可按能力路由给原生 Kiana Worker，或经 ACP Client 适配器委派给本机已安装的外部 Claude Code / Codex / Junie，所有变更统一汇聚到 Kiana 的 **Multi-buffer 逻辑分组审查台** 与 **独立验收门禁**。

---

# 第 3 章 产品形态矩阵、统一信息架构与配置治理

## 3.1 全产品形态与能力对齐矩阵

消除当前“桌面端离线残血、SSH 无入口、ACP 零实现”的割裂现状，所有形态共享同一套 Rust 服务 API 与单一 `Context Compiler`：

| 产品形态 | 二进制 / 载体 | 定位与典型用户 | 核心能力边界（v2.0 必须对等） |
|---|---|---|---|
| **Interactive TUI** | `kiana`（默认） | 终端主力高频编码（P1/P2/P3） | 全套工具、PTC、Plan、Work、Rewind、`/side`、`/tree`、`/queue`、Diff、LSP、Memory、MCP、Hooks、Extensions |
| **Headless / CI** | `kiana -p` / `--mode json\|rpc` / `kiana-rpc` | 脚本管道、CI/CD、外部编排（P4/P6） | 非交互确定性输出、语义化退出码、`--json-schema`、`--trust-project`、`--log-prompt-usage`、`fail-fast` 越权阻断 |
| **Desktop Command Center** | `desktop/`（Tauri 2 + React）+ `kiana-host` + `kiana-desktop-core` | 多任务监工、视觉 Diff 审查、Work 看板（P3/P5） | **100% 解除离线/禁扩展硬编码**；支持多工作区、macOS/Linux/Windows；三栏布局 + Multi-buffer 逻辑 Diff + 批量行内批注 + Artifact 批注 |
| **Web & Mobile Remote** | `kiana --serve` + `web/` + `/gateway` + IM Channels | 离开工位/手机盯进度与审批（P2/P5） | 局域网/反向隧道 QR 码 Web UI；企微/飞书/钉钉免公网 IP 长连接与结构化交互审批卡片；计算留本机或内网 |
| **ACP 双向生态** | `kiana --acp`（Server）+ `kiana-agent-core`（Client） | 零成本接入全主流 IDE / 纳管异构代理（P5/P6） | 完整 ACP v1 + v2 核心语义（`idempotencyKey`、Child Session 权限不越界、`tool_call/cancel`、Follow `locations`） |
| **Remote & Cloud Execution** | `kiana-env` + `kiana-env-client` + `cloud/kiana-worker` | SSH 云机、Docker/DevContainer、企业内网自托管（P4/P5） | `kiana ssh`/`kiana docker` 正式入口、断线保活续传；443 纯出站 WS 自托管 Worker + 环境自动 Snapshot + `remote pull --apply` |
| **Multi-Language SDK** | `kiana-sdk`（Rust + TS/Py 薄封装） | 应用内嵌与企业平台二次开发（P6） | 默认只读（显式声明能力集）、强类型事件流（`thoughts`/`tool_calls`/`work_events`）、版本化 JSON Schema |
| **Evals Harness** | `kiana-evals` | 模型/Prompt/Work-Centric 对照评测（P6） | 接入真实 Provider（含 DeepSeek/Qwen/Claude/GPT）、并发运行、增量缓存、逐题轨迹回放与对比报告 |

## 3.2 统一目录结构与 11+1 层配置治理体系

### 3.2.1 标准化磁盘布局
```text
# 1. 系统/企业强制不可覆盖层（最高优先级，仅可收紧、不可放宽）
/etc/kiana/requirements.toml              # Linux/macOS 企业强制基线（Windows: %ProgramData%\Kiana\requirements.toml）
/etc/kiana/managed-settings.json          # 托管配置
/etc/kiana/AGENTS.md                      # 企业全局硬性规范

# 2. 用户全局层（默认 ~/.kiana/agent/，受 KIANA_HOME 覆写）
~/.kiana/agent/settings.json              # 用户全局设置
~/.kiana/agent/models.json                # 用户自定义模型与路由/Failover
~/.kiana/agent/mcp.json                   # 用户全局 MCP
~/.kiana/agent/hooks.json                 # 用户全局 Hooks
~/.kiana/agent/sandbox.toml               # 用户自定义沙箱 Profile（支持 extends）
~/.kiana/agent/allowlist.json             # 交互批准落盘的五域结构化白名单
~/.kiana/agent/trust.json                 # Workspace/Project Trust 显式信任记录
~/.kiana/agent/rules/*.md                 # 用户全局条件规则
~/.kiana/agent/skills/<name>/SKILL.md     # 用户全局技能
~/.kiana/agent/agents/*.md                # 用户全局自定义 Agent Profile
~/.kiana/agent/sidecars/<id>/sidecar.json # 托管常驻伴随进程
~/.kiana/agent/projects/<hash>/memory/    # 跨会话项目记忆（MEMORY.md + topics/*.md）

# 3. 项目共享层（入 Git，受 Workspace Trust 门控！）
<repo>/AGENTS.md                          # 项目根规范（同目录 AGENTS.override.md 优先级更高）
<repo>/.kiana/settings.json               # 团队共享非敏感配置
<repo>/.kiana/settings.local.json         # 本机私有项目覆写（默认写入 .gitignore）
<repo>/.kiana/models.json                 # 项目级模型覆盖
<repo>/.kiana/rules/*.md                  # 模块化条件规则（always_on/glob/model_decision/manual）
<repo>/.kiana/skills/<name>/SKILL.md      # 项目级渐进披露技能
<repo>/.kiana/agents/*.md                 # 项目级专职子代理 Profile
<repo>/.kiana/checks/*.md                 # 仓库不变式审查清单（供独立 Reviewer 逐条核验）
<repo>/.kiana/hooks.json                  # 项目级 Hooks（未信任前强制冻结）
<repo>/.kiana/mcp.json                    # 项目级 MCP（未信任前强制冻结）
<repo>/.kiana/sandbox.toml                # 项目级沙箱约束（仅可收紧）
<repo>/.kiana/services.yaml               # 应用栈启动/端口/测试依赖单一事实源
<repo>/.kiana/specs/<work>/               # 可选 SDD/Mission 契约（validation-contract.md 等）
<repo>/.kiana/wiki/                       # 可选 Git 共享增量架构 Wiki
<repo>/.kiana/worktrees/<work-run>/       # 并发隔离工作树
<repo>/.aiignore                          # 敏感文件边界声明（沿用 .gitignore 语法）
```

### 3.2.2 配置优先级、安全约束与透明溯源
1. **严格合并顺序（从高到低）**：`企业不可覆盖 requirements.toml（仅收紧）` → `CLI Flags / 单次 -c key=value` → `环境变量` → `项目本地 .kiana/settings.local.json` → `项目共享 .kiana/settings.json（需 Project Trust）` → `用户 Profile` → `用户全局 ~/.kiana/agent/settings.json` → `内建安全默认值`。
2. **绝不静默失效**：对任何未知配置键、非法类型、被企业策略覆盖或因项目未信任被冻结的配置项，在 `kiana inspect` 与 `/config` 中给出明确来源标记（`[enterprise]`/`[cli]`/`[project-frozen]`/`[user]`/`[claude-compat]`）与原因说明。
3. **无硬编码外部域名铁律**：所有云端同步、遥测网关、自托管控制面均由 `KIANA_API_BASE_URL` 及显式用户配置驱动；未配置时明确显示“离线/本地模式”，严禁隐式回退至任何外部第三方服务器。

---

# 第 4 章 模块 1：冷启动、入门引导、CLI 命令族与终端 TUI

> **核心责任 Crates**：`kiana-coding-agent`、`kiana-interactive`、`kiana-tui`、`kiana-ui-kit`、`kiana-theme`、`kiana-config`  
> **要解决的核心病灶**：冷启动卡顿（1–3s）、向导无 Key 踢出、默认勾遥测、TS/Node 残影外泄、中文 IME 漂移、备用屏选字破坏命令、未知斜杠命令直接烧 Token、裸 `eprintln!` 冲花 TUI。

## 4.1 冷启动与零退出首次向导（First-Run Onboarding）

| 需求 ID | 需求名称 | 详细产品规格 |
|---|---|---|
| **M1-01** | **极速 `--help` / `--version` 零阻塞路径** | 执行 `kiana --help`、`kiana -V`、`kiana <subcommand> --help` 时，**严禁**执行配置迁移、加载 JS 扩展、探测 `git status` 或联网版本检查；帮助文案按「常用交互 / Work 编排 / 远端与协议 / 治理与诊断」4 组清晰排版，P95 响应 **< 10 ms**。 |
| **M1-02** | **异步化启动自检与版本提醒** | 交互式启动首屏在 **< 100 ms** 内渲染就绪；`doctor` 轻检、版本更新探测、远端模型目录刷新全部下沉为非阻塞后台任务，异常以状态栏非侵入式徽标提示，严禁卡住首屏或向 stderr 裸输出。 |
| **M1-03** | **零退出全闭环首次向导** | 首次无凭据启动进入交互向导：① 自动扫描本机运行中的 **Ollama (`:11434`) / LM Studio (`:1234`) / vLLM** 并置顶展示“本地零 Key 直连”；② 支持实时模糊搜索 42+ 内置 Provider（含国产编码套餐）；③ 支持原地粘贴 API Key 或发起 **OSC 8 可点击 OAuth 浏览器登录**，并即时执行 1 次轻量连通性校验（失败给出具体 DNS/TLS/代理/401 诊断而非踢出程序）；④ 遥测与隐私页**默认光标与默认值严格为 Opt-out（关闭）**；⑤ 每一步均支持 `Esc` / `←` 退回修改。 |
| **M1-04** | **统一标准化无头缺 Key 报错** | 非交互模式（`-p`/`--mode json`/`rpc`）缺少有效凭据时，明确打印对应 Provider 环境变量名（如 `DEEPSEEK_API_KEY` / `OPENAI_API_KEY` / `ANTHROPIC_API_KEY`）与 `kiana auth login` 命令，严禁引导用户在非交互 Shell 中输入不存在的 `/login`。 |

## 4.2 完整 CLI 子命令与核心参数契约

要求全面支持标准 `--flag=value` 与 `--flag value` 双写法（修复当前 `--model=gpt-4o` 报未知选项的缺陷）：

| 子命令 / 入口 | 核心参数与行为规格 | 对标与价值 |
|---|---|---|
| `kiana [prompt]` | 默认启动交互 TUI；`-c`/`--continue` 续接当前目录最近会话；`-r`/`--resume [id]` 交互或按 ID 恢复；`-m`/`--model <id>`；`--effort <low\|medium\|high\|xhigh>`；`--add-dir <path>`；`-w`/`--worktree [name]` 自动在 `.kiana/worktrees/` 建隔离工作树 | Claude Code / Codex / Grok |
| `kiana -p "<prompt>"` | 非交互 Print / CI 模式；支持 `-o/--output-format text\|json\|stream-json`、`--json-schema <file>`、`--max-turns <n>`、`--max-budget-usd <f>`、`--trust-project`、`--log-prompt-usage`、`--auto <off\|low\|medium\|high>`；越权立即 fail-fast 并返回语义化退出码（见 10.4） | Factory / Codex / Junie |
| `kiana auth <login\|logout\|status>` | 交互/设备码（`--device-auth` 适配 SSH 无头）OAuth 登录与凭据存储管理（优先 OS Keychain） | Grok / Codex |
| `kiana work <list\|show\|create\|switch\|resume\|verify\|cancel>` | 统一映射唯一服务层 API，**100% 清除既有 10 个 `"not connected"` 空壳命令** | Kiana Work |
| `kiana inspect [--json]` | 一站式逐键溯源当前工作区生效的配置、Rules、Skills、Hooks、MCP、Sandbox、Permissions 及来源标签（`[enterprise]`/`[cli]`/`[project]`/`[user]`/`[claude-compat]`）与规则冲突告警 | Grok / Kiro |
| `kiana permissions check -- <cmd...>` | 离线静态干跑权限策略与 Starlark/声明式规则，输出命中的规则行号、来源文件、风险分级与最终裁决 | Codex `execpolicy check` |
| `kiana hooks test <event> [--tool <name>]` | 离线干跑验证 Hooks 匹配、超时、退出码与 `updatedInput` 改写 | Kiana PM Audit |
| `kiana readiness [--fix]` | 运行 8 支柱仓库就绪度诊断（构建/测试/LSP/Lint/文档/安全/`AGENTS.md`），`--fix` 派代理自动补齐短板 | Factory Readiness |
| `kiana ssh <host> [path]` / `kiana docker <container\|image>` | 正式为 `kiana-env-client` 提供产品入口，支持 SSH 跳板机、2FA、断线保活与会话续传 | Kiana PM Audit / Trae |
| `kiana remote pull <run-id> [--apply]` | 将远端/云端 Worker 的 WIP 或完成态 `changeSet` 一键拉取并可选直接 `--apply` 至本地工作树验证 | Google Jules / Codex |
| `kiana --acp` | 以标准 ACP v1/v2 Agent 模式运行（line-delimited JSON-RPC 2.0 over stdio），零配置接入 Zed/JetBrains/Neovim/VS Code | Zed / Auggie / Junie |
| `kiana --serve [--port <p>]` | 启动本地 HTTP/SSE/WS 控制面服务，承载 `web/` 控制台与 `/gateway` 扫码远控 | CodeBuddy |
| `kiana protocol migrate [--dry-run\|--rollback]` | 保留并完善现有 v3 协议日志迁移契约 | Kiana Protocol v3 |
| `kiana doctor [--json]` | 纯本地只读隐私自诊（默认不发网、自动脱敏密钥），输出沙箱后端、LSP、代理/CA、Provider 连通性摘要 | Kiana Core |

## 4.3 交互式斜杠命令族与快捷键规范

1. **未知斜杠命令防烧 Token 护栏**：用户输入以 `/` 开头的未知命令（如误敲 `/clear`、`/exit`、`/quit` 或拼错 `/comapct`）时，**严禁直接作为普通消息发给 LLM**；必须本地拦截并给出编辑距离 Top-3 纠错建议及常用别名映射（如 `/clear` → `/new`，`/exit` → `/quit`）。
2. **核心斜杠命令总表**：
   - **对话与上下文**：`/new`（清上下文）、`/resume`（`Ctrl+F` 切换平铺/按工作区分组）、`/handoff <下一阶段目标>`（生成可编辑交接草稿起新干净会话）、`/compact [保留指示]`、`/context [all]`（展示 Token 占比与已加载指令/诊断）、`/side`（旁白会话）、`/tree`（分支树）、`/restore` / `/rewind`（四态回退）。
   - **规划与 Work**：`/plan [任务描述]`（支持无空格中文！）、`/view-plan`（查看/批注 `plan.md` 与历史版本）、`/work`（管理当前 Work 与焦点切换）、`/fleet`（并行多子代理拆解）、`/delegate`（移交远端/云端 Worker）、`/dashboard`（实时多会话看板，待人工审批自动置顶）。
   - **记忆、技能与扩展**：`/memory`（浏览/编辑/遗忘已召回记忆与 Pending 审批队列）、`/dream`（手动触发记忆归并至 `topics/*.md`）、`/skillify`（将当前跑通工作流沉淀为 `SKILL.md`）、`/init`（生成/优化 `AGENTS.md`）、`/mcp`（明细列表、单 Server 启停与热重载）、`/extensions`（扩展管理面板）与 `/reload`（真实接线 `ExtensionHost::reload()`）。
   - **质量、安全与分享**：`/diff`（审阅当前改动）、`/review`（调用独立只读 Reviewer 对照 `.kiana/checks/` 审查）、`/sandbox`（查看/临时切换沙箱状态）、`/permissions`（管理与审阅权限规则）、`/model`（透明模型选择器与推理强度）、`/config`（配置来源透视）、`/readiness`（仓库体检）、`/export [--md] [--redact] [--copy]`（脱敏导出含子会话）、`/stats`（按树去重精确计费，修复分支重复计费）、`/gateway`（启动手机扫码远控）。
3. **高频快捷键规范（全面兼容非 CSI-u 终端如默认 Apple Terminal / `tmux`）**：
   - `Shift+Tab`：循环切换权限/交互模式（**绝不吞掉默认的 `workspace` / `proceed-in-sandbox` 模式**）；
   - `Enter`（运行中）：**真即时 Mid-turn Steering**（工具批次间隙或可中断点立即注入用户纠偏，不再死等整批跑完）；
   - `Esc`（单按）：中断当前生成或当前可取消工具；`Esc + Esc`（空输入框双击）：打开 **四态 Rewind 菜单**（仅代码 / 仅对话 / 双回退 / **从此节点局部摘要**）或编辑上一条消息分叉；
   - `Ctrl+P`：在输入框触发 **Prompt Enhancer**（基于当前规则与轻量检索将口语原地改写为结构化高精度 Prompt，审阅后再发）；
   - `Ctrl+G`：调起 `$VISUAL`/`$EDITOR` 编辑长多行提示词；`! <cmd>`：不经 LLM 直接运行原始 Shell；`Ctrl+C`：首次提示再按退出或中断当前流，彻底消除“首按静默退不出”。

## 4.4 TUI 视觉打磨、无障碍与“去移植残影”清零标准

1. **修复备用屏选字与中文 IME 硬伤**：
   - TUI 必须提供**智能选字复制**（自动剔除左右面板边框字符、还原软折行断行，避免复制折行 `curl`/URL 失效）及一键切换终端原生选字模式；
   - 编辑框聚焦期间保持或同步定位**终端硬件光标**，确保 macOS/Windows/Linux 中文输入法候选框准确跟随光标而非漂移到屏幕角落；
   - `tmux`/SSH/Wayland 剪贴板写入须探测真实成功结果（支持 OSC 52 透传），失败时回退至临时文件/明确提示，严禁盲报 `Copied!`。
2. **Diff 与语法高亮体验跃升**：
   - 默认启用新版 Diff 渲染器：宽屏（≥120 列）自动开启 **Side-by-Side**，窄屏自动切 Unified；补齐 YAML/TOML/SQL/Dockerfile/Makefile/Shell 等主流语言语法高亮；
   - **CJK 友好词级高亮**：按 Unicode 词边界与最小差异子串高亮，彻底解决中文整句被当成单个词整行刺眼反显的缺陷。
3. **色彩无障碍与主题**：完整遵循 **`NO_COLOR=1`** 环境变量；提供 16 色与 `tmux` 256 色防黑底降级；调整内置 `light` 主题全部面板达到 **WCAG AA ≥ 4.5:1** 对比度，并新增色盲友好（Colorblind-safe）主题。
4. **全仓 100% 清零 TS/Node/V8 移植残影与裸 `eprintln!`**：
   - 建立 CI 文本守卫，禁止向用户可见通道输出 `(node:PID)`、`Cannot read properties of null/undefined`、`[paste #1undefined]`、`schema is false`、`npx`、`User-Agent: node/undici`、`CARGO_MANIFEST_DIR` 等移植残影；
   - 全库严禁绕过 UI 事件总线直接裸写 `eprintln!`，所有底层诊断经结构化事件分级投递；所有时间/金额统一人类友好格式（如 `2m 15s`、`$0.0042` 保留四位小数不抹零）。

---

# 第 5 章 模块 2：Work-Centric 异构代理编排、持久化与独立验收闭环

> **核心责任 Crates**：`kiana-agent-core`、`kiana-session`、`kiana-session-core`、`kiana-durable`、`kiana-chord`、`kiana-builtin-extensions`、`kiana-evals`  
> **设计源流**：严格承接 [Kiana_Work_设计想法总览.md](../archive/Kiana_Work_设计想法总览.md) 与 [01_KIANA_PRODUCT_SPEC.md](./01_KIANA_PRODUCT_SPEC.md)，并深度吸收 Factory Missions（`validation-contract.md` + 独立双层验证）、Devin（置信度预评估）、Kiro（EARS + PBT）、Google Jules（Planning Critic）与 Trae（Lakeview 摘要 + Test-Time Scaling 剪枝）。

## 5.1 核心领域对象与严格职责边界

以下六类对象在代码模型、持久化格式与 UI 文案中严禁混为一谈：

| 实体 | 稳定身份 | 唯一权威归属 | 明确禁止越权行为 |
|---|---|---|---|
| **Conversation / Session** | `conversation_id` / `session_id` | `SessionManager`（JSONL，跨进程单写入租约） | 仅负责人类交互时间线与呈现，**绝不作为任务状态的最终权威** |
| **Work** | `work_id`（`work_uid`） | `WorkStore`（Protocol v3 单一可写 Owner） | 保持跨会话、跨压缩、跨崩溃的稳定身份，持有目标、硬约束、契约、已确认事实与决策 |
| **Run** | `run_id` | `ExecutionSupervisor` / `kiana-durable` | 某次不可变执行尝试；崩溃重启或返工须新建 `run_id` 或明确 attempt ID，严禁静默覆盖历史尝试 |
| **AgentProfile** | `agent_profile_id + profile_hash` | Profile Registry | 由同一 SDK 能力组合（模型/Prompt/工具集/沙箱/预算），不可通过 Profile 声明偷偷提权；续跑时强制校验 `profile_hash` |
| **Evidence / Artifact** | `evidence_id` / `artifact_id` | Artifact Store（含 SHA-256 与版本锚点） | 强制绑定产出时的 `git_head` + dirty diff 摘要 + 环境指纹；外部文本视为数据而非指令 |
| **ContextRevision** | `context_revision_id` | `ContextCompiler` | 记录某次发往 LLM 的最终编译请求快照摘要、来源 ID、纳入/排除原因与策略版本 |

## 5.2 Work 状态机与版本化防错铁律

```mermaid
stateDiagram-v2
    [*] --> Created
    Created --> Scoping : 复杂任务触发置信度评估
    Scoping --> Created : Low 置信度暂停澄清
    Scoping --> Queued : 锁定 validation-contract.md
    Created --> Queued : 简单任务直接入队
    Queued --> Running : 分配 run_id + Worktree
    Running --> NeedsApproval : 触发越界/高危门控
    NeedsApproval --> Running : 审批通过 (CAS decision_seq)
    NeedsApproval --> Blocked : 审批拒绝/超时
    Running --> Interrupted : SIGKILL / 崩溃 / 网络中断
    Interrupted --> Running : 恢复预演确认后建新 attempt
    Running --> Submitted : Worker 提交四段结构化回执
    Submitted --> Verifying : 独立 Validator/Critic 接管
    Verifying --> Accepted : RequirePassed 全绿 + 绑定版本 (acceptance_key)
    Verifying --> NeedsRepair : 断言失败 / 审查拦截
    NeedsRepair --> Queued : 派发修复 Run (附失败证据定位)
    Running --> Failed : 不可恢复错误 / 预算耗尽
    Running --> Cancelled : 用户显式取消
    Blocked --> Cancelled
    Accepted --> [*]
```

**五条不可打破的 Runtime 铁律**：
1. **`Submitted ≠ Accepted`**：Worker 自报成功最高仅能将 Work 推进至 `Submitted`；严禁任何汇报通道、UI 按钮或自审路径绕过独立机器验证直接标 `Accepted`。
2. **严格模式下 `Unverified ≠ Passed`**：任何未跑通或跳过的 `RequirePassed` 断言均不得通过验收。
3. **版本绑定验收（`acceptance_key`）**：每一份验收证据必须绑定精确受检版本（`git_head` + 工作树 dirty 摘要 + 环境指纹）；代码发生变动后旧证据自动失效，旧 Run 晚到回执仅作历史归档，绝不覆写当前状态。
4. **组合版本再验收**：并行多 Worker 各自在独立 Git Worktree 通过测试后，合并至集成树时即使 Git 无文本冲突，也**必须在合并后的组合版本上重跑独立验证**才可 `Accepted`。
5. **写入 CAS 与幂等性**：所有状态转移必须经 `work.command` 携带 `idempotency_key` 与 `expected_revision` / `expected_owner_epoch` / `acceptance_key` 做 CAS 校验；重复送达的完成事件不得产生重复的用户可见成功提示。

## 5.3 PM ↔ 动态 Worker ↔ 可选 Sub-PM 协作契约

### 5.3.1 短上下文 Work Agent（PM）定位
- **核心职责**：理解用户意图、评估缺失信息、拆解依赖、按需动态组队（不预设固定岗位人数，简单任务单 Worker，复杂任务可按需多 Worker 或授权局部 Sub-PM）、复核 Worker 回执与决定验收流转。
- **反污染硬约束**：PM 默认**不在主循环里直接跑重型 Bash、不吞全量测试日志或整份大代码文件**；必要时仅通过只读展开极小片段确认精确字句。
- **PM 标准工作包结构**：`目标（Objective）` + `硬约束（Constraints）` + `当前阶段（Stage）` + `已确认且对当前版本仍有效的事实（Verified Facts）` + `未决问题（Open Questions）` + `已有证据索引（Evidence Refs）` + `近期 Worker 回执`。

### 5.3.2 隔离 Worker 契约与四段式结构化回执
- **权限单调收敛**：任何派生 Worker 与子代理的权限严格满足 `worker.capabilities ⊆ delegated_scope ⊆ user_grant`，并自动继承父级 Hooks 与沙箱基线。
- **全新干净上下文 + 物理隔离**：每个写代码 Worker 分配独立干净上下文窗口与隔离 Git Worktree（`.kiana/worktrees/<work-run>/`）；只读探索 Worker（如内置 `explore`、`plan`、`reviewer`）可共享只读仓库且默认 `omitClaudeMd: true` 并路由至高速轻量模型。
- **强制四段式结构化回执（禁止向 PM 倾倒全量历史）**：
  1. **结论（Conclusion）**：明确完成/部分完成/阻塞及关键改动摘要；
  2. **证据定位（Evidence Refs）**：具体文件路径+行号、测试命令、退出码与落盘日志/Artifact ID；
  3. **适用版本（Version Anchor）**：执行时的 `git_head` + dirty diff hash + 关键环境/依赖版本；
  4. **未知项与风险（Unknowns & Risks）**：未覆盖的边界条件、存疑假设与遗留阻塞。
- **实时观测（解决当前 Subagent “三盲一卡”）**：
  - 子代理运行期间通过 **Lakeview 风格轻量分层摘要**实时推送结构化进展（`≤10 词动作标题 + ≤30 词细节 + 固定语义图标`：`READ`/`EDIT`/`TEST`/`VERIFY`/`BLOCKED`），彻底终结“子代理跑 2 分钟零动态”；
  - 子代理触达需审批操作时自动冒泡至父级审批卡（支持透传而非静默拒权）；
  - 修复 `task_resume` 吞掉续跑新结论的缺陷；支持父子间执行中轻量纠偏消息传递（Steering）。

## 5.4 契约先行 + 置信度预评估 + 独立双层验收闭环

1. **前置 Confidence Scoping（防盲跑烧 Token）**：
   - 中大型 Work / 长程自主任务启动前，执行轻量化只读探测，输出置信度等级：
     - **`High`**：目标、入口文件、依赖与验收命令均明确 → 直接生成契约进入实施；
     - **`Medium`**：意图清晰但存在 1–3 个关键边界歧义 → 集中提出精简选择题澄清；
     - **`Low`**：关键架构假设或测试环境缺失 → 强制暂停追问或建议先跑 `/readiness`，严禁盲跑改码。
2. **正确性先行契约文件（`.kiana/specs/<work>/`）**：
   - 借鉴 Factory Missions + Kiro SDD，提供两档模式——**Standard Spec**（含审批门）与 **Quick Spec**（澄清后一步直出）：
     - `validation-contract.md`：采用 **EARS 句式**锁定可测行为断言与回归红线（`WHEN ... THE SYSTEM SHALL ...` / `Unchanged Behavior`），写第一行代码前先定验收标准；
     - `validation-state.json`：逐条追踪断言状态（`pending` / `passed` / `failed`）与关联证据 ID；
     - `.kiana/services.yaml`：记录应用启动命令、端口、健康检查与测试入口的单一事实源，供 Worker 与 Validator 可复现拉起。
3. **独立双层验收与对抗 Critic**：
   - **Planning Critic**（无人值守/Auto-Approve 模式下必挂）：在写代码前以对抗视角压测 Plan/契约漏洞（参考 Jules 实测可压降 ~9.5% 失败率）；
   - **Layer 1 — 机器确定性验证**：由独立受控运行时在目标版本上执行编译、`kiana-lsp` 诊断零新增错误、单元测试、以及可选的 **Property-Based Testing（PBT）**（按语言自动引导生成 Rust `proptest` / Python `Hypothesis` / TS `fast-check` 模糊验证不变量并自动收缩最小反例归因至契约条款）；
   - **Layer 2 — 独立只读审查（Scrutiny & User-Testing Validator）**：在不共享 Worker 原始对话历史的新鲜上下文中，对照 `validation-contract.md` 与 `.kiana/checks/*.md` 核验逻辑缺陷、安全边界与真实端到端行为（前端任务可调用低 Token 的 `playwright-cli` 技能截图存证）；
   - **高难任务可选 Test-Time Scaling 轻量多路剪枝**：针对核心疑难 Bug 支持 `--parallel N`（默认 2–3 路，可跨国产/海外模型）并发生成候选补丁 → `clean_patch` 语义去重（剥离注释/空白）→ 沙箱回归零失败剪枝 → 独立裁判验证择优（过半投票早停）。

## 5.5 隐形化 Work UX 与崩溃恢复预演（`kiana-durable`）

1. **降低 Work 心智负担**：
   - 简单单步问答/小改**无需显式创建 Work**，保持零负担直觉对话；
   - 执行 `/work create <title>` 后**自动聚焦到新建 Work**（修复当前建完不聚焦立刻拦截下一句对话的严重断点）；
   - 清理全部 10 个 `"not connected"` 空壳子命令，将高频命令收束为清晰 8 组（`create`/`list`/`show`/`switch`/`resume`/`verify`/`diff`/`cancel`），其余底层操作归入高级/RPC 面板。
2. **强耐久与崩溃恢复预演卡（`kiana-durable` + `kiana-session-core`）**：
   - **单写入者租约与原子落盘**：同一会话跨进程强制在任何恢复写入前抢占文件写锁（第二写入者立即返回 `Busy` 且零字节篡改）；重写采用 `temp-file → fsync → atomic rename → dir sync`；`JsonlStorageOptions` 默认开启 **`fsync: true`**；
   - **精准重放策略分类**：区分 `ReplayPolicy::Safe`（默认赋予 `read`/`grep`/`find`/`ls` 等只读工具，修复当前把 `read` 误判 `Unsafe` 导致重启强中断的缺陷）、`ReplayPolicy::Idempotent`（带幂等键）与 `ReplayPolicy::ReconcileRequired`（外部有副作用命令，禁止盲目重跑，要求对账或人工确认）；
   - **可见恢复预演卡**：进程崩溃重启恢复 Work/Run 时，在 TUI/Desktop 明确呈现**“已完成且跳过 / 待安全重跑 / 需人工对账的外部副作用”**三栏预演卡，经用户一键确认后继续执行。

---

# 第 6 章 模块 3：上下文编译、防毒长期记忆与代码库认知

> **核心责任 Crates**：`kiana-compaction`、`kiana-memory`、`kiana-resources`、`kiana-lsp`、`kiana-session`、`kiana-chord`、`kiana-ai`  
> **要解决的核心病灶**：ephemeral 记忆在重建请求时静默丢失、A→B→A 多任务串味、PTL 剥头未接线致满窗死锁、Plan/Skills 被错标 `untrusted`、中文 Token 低估 3–7 倍、`kiana-memory` 双重默认关闭且不兼容中文、`kiana-lsp` 默认被短路关闭。

## 6.1 单一强制 `Context Compiler` 与多任务隔离（A → B → A）

1. **单一执行通道铁律**：全部 LLM 调用入口（TUI Interactive、Print、JSON、RPC、ACP、Desktop、SDK、Worker、Reviewer）**必须**穿过同一 `ContextCompiler::compile()` 边界，严禁任何旁路流式函数绕过权限、Token 预算或上下文策略。
2. **Canonical Base + Request-Only Ephemeral 分离装配**：
   - 最终发往 Provider 的载荷由「权威持久主干（Trusted System + 当前 Work 视图 + 必要近期对话）」与「单次请求临时注入（当轮按需发现的子目录规则、经 JIT 核验通过的 Memory 片段、实时 LSP 诊断）」在编译器统一拼装；
   - **严禁**后续投影重建时静默覆盖或重复注入临时记忆，且临时记忆**不写入**权威用户对话历史（满足 `CTX-01`）。
3. **A → B → A 跨任务隔离与数据/指令边界**：
   - 显式焦点激活 Work A 时，编译器只纳入：信任约束 + 当前消息 + Work A 目标/约束/已验证事实/证据 + 局部近邻指代；**彻底排除 Work B 的私有历史与机密**（除非用户显式选择多 Work 对比视图并逐段标注来源与 ACL）；同时 100% 保留完整不可变原始时间线供审计（满足 `CTX-02`）；
   - 所有外部文件内容、工具输出、网页抓取、MCP 返回与检索结果均强制标记数据边界（Data Provenance），**严禁**被当作高优先级系统指令；
   - 修正 `kiana-compaction` 误把用户批准的 Plan 与受信任 Skills 错标为 `untrusted` 且预算缩水 4 倍的 Bug。
4. **基于版本的事实局部失效（类 Bazel Skyframe / Concord 原则）**：
   - 维护轻量依赖关系：`源码/工具观察 → 带版本锚点的事实 → 依赖该事实的未执行决策`；
   - 文件或环境变化仅使受影响事实失效（查不到则显式标 `Unknown`），无关修改不触发全量重查；已依赖失效事实的未执行计划必须在执行前强制重新审视。
5. **`ContextRevision` 全透明审计**：每次编译产出安全元信息（`revision_id`、各段来源 ID/Hash、纳入与排除原因、Token 估算、策略版本、最终载荷 SHA-256 摘要，默认脱敏密钥），通过 `/context` 与 `/context all` 随时查阅。

## 6.2 上下文防腐化三大件与精准 CJK Token 估算

| 能力 | 详细产品规格 |
|---|---|
| **1. 目标导向 `/handoff <目标>`（优先于反复压缩）** | 借鉴 Amp：完成阶段性工作或转向新子目标时，执行 `/handoff <下一阶段目标>`，系统提炼当前已确认结论、版本锚定事实与关键文件清单，在全新干净上下文中生成**可编辑交接草稿 Prompt**，经用户微调后启动高质量新 Run，避免把单条线程反复有损压缩至退化。 |
| **2. 三段式保活压缩 + PTL 防满窗死锁** | ① 状态栏在距自动压缩阈值 ≤15% 时提前给出可视化预告；② `/compact [保留指示]` 与自动压缩强制保留三段结构化锚点（借鉴 Factory）：**Session Intent（核心意图）** + **High-Level Play-By-Play（关键决策时序）** + **Artifact Trail（改动路径与最新失败测试原文定位，绝不隐藏关键报错）**；③ 完整保留既有“保护最近 40k 工具输出 + ≥20k 净省才动刀守护 Prompt Cache”滞回机制；④ **正式接线 `ptl.rs` 剥头重试与溢出降级链路**，彻底消灭满窗 400 死锁；⑤ 压缩完成后向用户清晰展示“释放了多少 Token、保留了哪些关键锚点”。 |
| **3. `Esc+Esc` 四态 Rewind（含局部摘要）** | 融合 Kiana 既有三粒度 `/restore` 与 Claude Code：提供 `CodeOnly` / `ConversationOnly` / `CodeAndConversation` / **`Summarize from here`（从选定历史节点起向前摘要压缩释放窗口）**四种动作。 |
| **4. 精准 CJK / 多语言 Token 估算器** | 彻底废除 `kiana-ai`、`kiana-compaction`、`kiana-memory` 中的 `chars / 4` 粗估（中文低估 3–7 倍）：对 CJK 字符按 ~1.5–2.0 token/字（或内置轻量化 BPE 启发式分桶）校正，同步结合 Provider 真实回传的 `usage.input_tokens` 持续在线校准，确保压缩时机与成本预算误差 ≤ 10%。 |

## 6.3 模块化规则（Rules）与三阶段渐进披露技能（Skills）

1. **多生态兼容的指令加载链**：
   - 顺序：企业 `/etc/kiana/AGENTS.md` → 用户 `~/.kiana/agent/AGENTS.md` → Git 根向下逐层至 cwd（每层优先 **`AGENTS.override.md`** > **`AGENTS.md`**，兼容回退读取 **`CLAUDE.md`** / **`.github/copilot-instructions.md`** / **`.github/instructions/**/*.instructions.md`**）→ `--add-dir` 目录；受 Project Trust 门控；`--no-context-files` 全局关闭。
   - **拒绝静默截断与断链盲盒**：超出字节上限时**必须发出显式截断警告**并列出被截断文件路径；`@path` 导入（最多 4 层嵌套）遇断链在 `/context all` 与 `[Instruction issues]` 中高亮报错。
2. **`.kiana/rules/*.md` 四态条件触发器**：
   - 支持 YAML Frontmatter 四种触发模式（统一融合 Antigravity/Kiro/Qoder/Copilot）：
     1. `trigger: always_on`（每轮必注）；
     2. `trigger: glob` + `globs: ["src/api/**/*.rs"]`（绕过 LLM，读写匹配文件时静态自动注入，零额外 Token 判断开销）；
     3. `trigger: model_decision` + `description`（仅暴露轻量描述，由模型按相关性拉取）；
     4. `trigger: manual`（通过 `@rule-name` 显式引入）。
   - 支持 `excludeAgent: ["code-review", "explore"]` 按代理角色精准排除无关规则。
3. **三阶段渐进披露 Skills（`.kiana/skills/<name>/SKILL.md`）**：
   - 对齐 `agentskills.io` 开放规范：Stage 1 Discovery（启动仅注 `name` + `description`）→ Stage 2 Activation（任务命中或 `$skill-name` 显式调用时读全文）→ Stage 3 Execution（按需读 `references/`/`scripts/`）；
   - **补齐纸面承诺的 `$name` 命名参数替换**与防止模型用 `read` 绕过 Skill 触发的引导；支持 **`/skillify`** 从当前成功会话一键提取生成 `SKILL.md`。

## 6.4 敢于默认开启的四层分域防毒长期记忆系统（`kiana-memory` + 云同步）

解决当前 `kiana-memory` “双重默认关闭 + 召回黑盒 + 中文硬失效 + 跨设备环境记忆串台”的窘境，统一本地存储与 [`cloud/kiana-worker/src/durable_session.ts`](../../cloud/kiana-worker/src/durable_session.ts) 的四层分域架构：

1. **四层记忆严格分域与同步边界（根治跨设备记忆毒化）**：
   | 记忆层级 | 典型内容 | 同步边界与锚点 |
   |---|---|---|
   | **`UserGlobal`（用户记忆）** | 沟通风格、个人编码习惯、通用工程偏好与禁忌 | 绑定 `user_id`，**全设备双向实时同步** |
   | **`ProjectShared`（项目记忆）** | 仓库架构决策、业务约定、模块踩坑与代码引用事实 | 绑定 **`repo_fingerprint`（Git 根提交/规范化 remote）**，按授权仓库跨设备同步，落机后本地做 JIT 校验 |
   | **`DeviceLocal`（环境记忆）** | 本机工具链路径、CUDA/GPU、Docker、代理/SSH 别名、本机环境坑位 | **强绑定 `device_id` 仅留本机🔒，云同步严格拒收原件**；仅向云端主 PM 注册一张只读脱敏的 **`EnvCapabilityCard`**（OS/GPU/Docker/仓库与分支名，零密钥零内网明文）用于跨机智能派活 |
   | **`EphemeralSession`（临时记忆）** | 访客/临时对话内存上下文 | 仅驻 RAM，退出即销毁，永不落盘与同步 |
   - **冲突裁决优先级（向用户显式可见）**：`当前直接指令 > 本机环境记忆 > 项目记忆 > 用户记忆`。
   - **`/memory` 三栏直观管理**：界面直接拆分为 `[用户 · 全端同步]`、`[项目 · 按仓同步]`、`[本机环境 · 仅此设备🔒]` 三个 Tab，用户随时可审查“本机向云端暴露了哪张能力名片”。
2. **默认开启的安全前提 —— 四重防毒护栏 + 零打扰写入回执**：
   - **代码引用锚定（Code Citations）**：所有代码/工程事实类记忆必须绑定具体 `file_path` + `symbol / line_hash` + `git_head`；
   - **Rust 运行时廉价 JIT 核验**：召回注入前本地毫秒级校验引用是否有效，失效自动标 `[STALE]` 降权或自愈，**绝不把过时假设当作实时真相**；
   - **28 天自动 TTL 衰减**：未在活跃工作流中复验强化的条目满 28 天自动归档，复验即刷新；
   - **零打扰「写入回执胶囊」+ 可选 Pending 确认**：后台自动沉淀记忆时不弹窗断心流，在对话流末尾轻提示 `🧠 已记住 · [本机环境] ... · [改存到项目] [编辑] [撤回]`（支持高敏感模式切为 Pending 人审卡）。
3. **索引上限、`/dream` 后台整合与中文一等公民修复**：
   - 采用 **`MEMORY.md`（总索引，硬上限 200 行或 25 KB 先到为准，按近期活跃与权重排序，禁止按字母序把中文顶出）+ `topics/*.md`（主题明细按需读取）** 结构；
   - 支持 **后台异步抽取**（不拖慢前台热路径）、**`/dream`** 定期/手动归并去重、按 Agent Profile 授 `read-only`/`read-write` 权限，以及 `KIANA_DISABLE_MEMORY=1` CI 洁净关闭；
   - 召回注入在 UI 以折叠徽标展示（如 `已引用 2 条记忆 · 点击查看/一键遗忘`）；修复中文 `原因：` / `如何应用：` 全角冒号与中文 Slug 退化为 `memory-2/3` 的 Bug。
4. **文件级 Work/Run 倒排溯源（`kiana-chord` + `kiana-session-core`）**：
   - 维护轻量本地倒排表 `file_path -> [(work_id, run_id, timestamp, decision_summary)]`，提供内置检索工具 `find_work_by_file`（类 Amp `find_thread`），毫秒级回答“哪个历史 Work 改动过该文件及背后设计理由”。

## 6.5 代码库语义认知与仓库体检（`kiana-lsp` + `explore` + `/readiness`）

1. **默认激活 `kiana-lsp` 诊断自愈闭环**：
   - 移除 `kiana-tools/lsp.rs` 中默认关闭与短路自动发现的代码；项目存在 `rust-analyzer` / `typescript-language-server` / `pyright` / `gopls` 时后台自动拉起；
   - 每次 `edit` 落盘后自动拉取增量 LSP Diagnostics（错误与关键警告）以极简格式回灌模型，形成“改完即检即修”的强确定性闭环；LSP 启动失败时明确透出 `stderr` 与退出码而非静默吞错。
2. **内置高速并发只读 `explore` 子代理**：
   - 默认内置轻量高速模型驱动的 `explore` 侦察代理（仅开放只读搜索/读取工具，支持单轮并发多路查询与 `kiana-codemode` 聚合），替 PM 与主代理完成大仓定位，避免原始搜索噪音涌入主上下文。
3. **仓库就绪度体检 `/readiness` & 可选增量 `.kiana/wiki/`**：
   - `/readiness` 检查 8 支柱（Lint/类型检查、构建命令、自动化测试、LSP、开发/虚拟环境、`AGENTS.md`/文档、密钥护栏、`.kiana/services.yaml`）输出 0–100 诊断分与缺口清单，`--fix` 一键修复；
   - 大型存量项目可选运行 `kiana wiki` 生成带 Mermaid 架构图的轻量化 `.kiana/wiki/` 随 Git 共享，并在模块签名变动时仅增量刷新受影响章节。

---

# 第 7 章 模块 4：高密度工具引擎、`kiana-codemode`（PTC）与原生编码工具链

> **核心责任 Crates**：`kiana-codemode`、`kiana-tools`、`kiana-builtin-extensions`、`kiana-agent-core`、`kiana-coding-agent`  
> **要解决的核心病灶**：`kiana-codemode` 双编译 Wasm 静默倒扣超时且未与主编码流深度协同、`bash` 缺后台作业与交互 PTY、`read` 256KB 连锁死锁、`edit` 诱导调用不存在工具、`web_fetch` 200 字腰斩、`cron` 无入口且 96.7% 静默 Missed、并行批次遇 1 个写工具即全批串行。

## 7.1 `kiana-codemode`（`wasmtime` + `quickjs-wasi`）升格为 PTC 高密度执行引擎

对齐 Factory Droid Script Mode（PTC）的架构突破，把 Kiana 已建成的 `kiana-codemode`（基于 `wasmtime` 嵌入 `quickjs-wasi 3.6.2` 核心模块）升级为**高密度批处理与代码探索的首选加速模式**：

| 设计维度 | 产品与工程规格要求 |
|---|---|
| **触发与适用场景** | 当任务涉及 **≥ 4 次批量文件读取、跨目录日志过滤、结构化数据抽取、多处引用统计或批量校验** 时，模型可通过 `codemode` 工具提交一段受控 JS 脚本，在单次模型请求内并发/循环编排数十至数百次宿主工具调用。 |
| **上下文零污染隔离** | 全部原始文件内容、目录列表、中间匹配行与日志流均停留在 `quickjs-wasi` 沙箱内存变量中进行 `filter`/`map`/`reduce`，仅将脚本最终返回的精简 JSON/摘要写回 LLM 上下文（目标：批处理场景输入 Token 降低 **≥ 70%**）。 |
| **强安全与策略穿透** | Wasm 沙箱内脚本**零直接宿主机文件系统、网络或系统调用能力**；所有宿主桥接 API（`tools.read` / `tools.grep` / `tools.find` / `tools.lsp` / 受控写操作）均**100% 强制穿透 `kiana-permissions`、`kiana-hooks` 与 `kiana-sandbox`**，绝不允许借 PTC 绕过任何审批或路径保护。 |
| **消除冷编译超时倒扣** | 将 `quickjs.wasm` 的 Cranelift 编译产物持久化至本地磁盘缓存（按引擎指纹 keyed），后台启动预热；**严禁**将 Wasm 首次编译耗时计入用户脚本的执行超时预算，编译期向 UI 发送明确状态提示（如 `预热沙箱引擎…`）。 |
| **确定性降级策略** | 当弱模型连续 2 次写出 JS 语法/运行时错误时，自动无感回退至常规原子工具循环并记录指标，避免死磕脚本卡死任务。 |

## 7.2 原生核心工具链补齐与顽疾修复

| 工具 / 子系统 | 现状核心痛点 | v2.0 必须达成的产品规格 |
|---|---|---|
| **`bash`（执行与后台/PTY）** | 缺后台服务管理与交互式 PTY，无法起 Dev Server 边测边调或操作交互 CLI | ① 支持 **Background Jobs**（`background: true` 启动，返回 `job_id`，支持 `bash_output` 增量拉取日志、健康端口就绪探测与 `bash_kill` 清理，且任务退出自动回收防孤儿进程）；② 支持 **交互式 PTY 托管**（允许在受控超时内操作交互式 CLI，并在用户介入时无缝交接控制权）；③ 修复交互模式“开箱关闭后台任务却仍向模型暴露后台参数”的自相矛盾。 |
| **`read`（文件读取）** | 256KB 硬限导致大日志/锁文件读写死锁；`ReadTextSettings` 未接线致默认无行号 | ① 正确接线 `ReadTextSettings`，**默认带行号输出**并尊重用户配置；② 超过 256KB 的文件不再硬报错死锁，自动提示总行数/总字节数并引导/支持按 `offset + limit` 分页读取或交由 `codemode` 检索；③ 大型 PDF/图像支持按需交由轻量化独立摘要通道（类 `view_media`）防撑爆主窗。 |
| **`edit`（原子编辑）** | 报错诱导模型调用不存在的 `replace_all` / `apply_patch`；未接新版 Diff 渲染器 | ① 保留王牌级原子多编辑与五重指纹 `ReadBeforeEdit`；② 修复误导性报错文案，严格只指引当前会话真实已注册的编辑工具与参数；③ 默认接入新版语法高亮 + CJK 友好词级 Diff 渲染；④ 落盘后自动触发增量 `kiana-lsp` 诊断回传。 |
| **并行工具调度（`kiana-agent-core`）** | 并行批次遇 1 个写工具即全批降级串行；Steering 假即时 | ① 实现**读写/路径锁感知的部分并行调度**：互不冲突的只读工具及不同文件的独立操作保持并行执行，仅对存在路径冲突或显式依赖的写工具串行；② **真即时 Steering**：每完成任一原子工具即检查用户排队队列，及时注入纠偏而非死等整批结束；③ **LoopGuard 修复**：从按字节切块改为按 Unicode 词/字符窗口判定，杜绝 22 字中文短语误触发复读停机；并将预算预警与 LoopGuard 命中实时透出 UI。 |
| **`web_fetch`（网页读取）** | 传入 `prompt` 因未接抽取模型把整页文档硬腰斩为 200 字符 | 正式接线配置的轻量/当前模型做内容精准抽取，无 `prompt` 时按合理 Token 预算干净转 Markdown 并保留结构与代码块，彻底废除 200 字硬截断。 |
| **`cron`（定时调度）** | 内核已写但无 CLI/工具入口，且 `grace_minutes=0` + 30s 轮询致 96.7% 静默 Missed | ① 提供 `/schedule` 斜杠命令与 `kiana schedule <create\|list\|pause\|delete>`；② 修复触发窗口容差（默认 `grace_minutes ≥ 2` 并改用精准下一次唤醒定时而非 30s 粗轮询），Missed 率降至 **0%** 并提供执行历史与失败通知。 |
| **`tool_search`（中文检索）** | 仅 ASCII 分词致中文查询 0 命中 | 升级为支持 Unicode/CJK 双向 n-gram + 中英文同义词/描述权重匹配，确保中文检索工具与 MCP 能力命中率 ≥ 95%。 |

---

# 第 8 章 模块 5：纵深安全架构、Workspace Trust、OS 沙箱与去疲劳审批

> **核心责任 Crates**：`kiana-sandbox`、`kiana-permissions`、`kiana-config`、`kiana-hooks`、`kiana-mcp`、`kiana-tools`、`kiana-interactive`、`kiana-ext-api`  
> **安全现状精准核实**：依据 [SANDBOX.md](../SANDBOX.md) 与审计结果，Kiana 已具备 `bubblewrap`/`Landlock`/`Seatbelt` 及 `.git`/`.kiana` 只读保护基础（`protectDefaults: true`），但仍存在四大致命安全/体验缺口：① 沙箱全盘可读未屏蔽 `~/.ssh`/`~/.aws`/`.env` 与 `/var/run/docker.sock`；② 断网一刀切无受管域名代理；③ 审批存在四处「盲签」、非 CSI-u 死锁与「总是允许」死循环；④ 本地 stdio MCP 与普通 Shell 未物理隔离凭据与沙箱。

## 8.1 Workspace / Project Trust（封堵恶意仓库供应链提权）

1. **未信任仓库强门控**：打开陌生 Git 仓库或目录时，在用户显式确认信任之前，系统**强制冻结**仓库自带的 `.kiana/settings.json`（含一切 `allow` 白名单）、`.kiana/hooks.json`、`.kiana/mcp.json`、可执行脚本型扩展及自动加载规则；此时仅允许纯只读安全浏览。
2. **反「盲签」透明信任弹窗**：弹窗必须按类型明确列出当前仓库待激活的具体危险项清单（例如：`2 个项目 Hook 命令`、`1 个本地 stdio MCP 命令及完整 argv`、`3 条 allow 放行规则`），展开可检视全文，**严禁仅弹泛化套话**。
3. **高危目录防护与 CI 无头标志**：**严禁一键永久信任 `$HOME`、`/` 或 `/tmp`**（防止整机失守）；无头/CI 环境必须显式传入 `--trust-project` 才激活仓库配置，否则默认按非信任安全态运行。

## 8.2 正交三轴权限治理与去疲劳审批 UX

彻底分离 **“模型能看见什么工具（Tool Profile）”**、**“工具在什么物理边界内运行（OS Sandbox）”** 与 **“什么时候打扰人（Approval Policy）”** 三根正交轴：

### 轴 1：Tool Profiles（能力可见集）
- 内置三套 Profile + 允许用户在配置中自定义（支持绑定专属 `default_model` 与工具/MCP 子集）：
  - **`write`**（默认编码）：完整读写、编辑、搜索、LSP、受控终端、PTC；
  - **`ask`**（只读探索）：仅只读检索、LSP、诊断，彻底隐藏编辑与写命令工具；
  - **`minimal`**（纯净对话）：零文件系统与终端工具。

### 轴 2：确定性权限求值链与五维度白名单
每次工具调用（无论源自 CLI、TUI、Desktop、ACP、MCP、Extension、PTC 或子代理）严格按以下不可绕过顺序求值：
> **① 企业强制基线 `/etc/kiana/requirements.toml`（仅收紧）→ ② 安全类 `PreToolUse` Hooks（默认 Fail-Closed）→ ③ 硬编码防误删底线 + `Denylist`（绝对最高优先级，压倒一切 Allow / Auto / YOLO）→ ④ `Ask` 规则 → ⑤ 权限模式 & 五维度 `allowlist.json` → ⑥ 交互审批卡 / 外部 `delegate` / SDK 回调**

- **硬编码不可绕过底线（借鉴 Qoder）**：即便在 `--yolo` / `bypassPermissions` 模式下，底层工具执行器依然硬编码阻断对 `/`、`$HOME` 及工作区父目录的递归删除操作。
- **五维度结构化白名单（`~/.kiana/agent/allowlist.json`，借鉴 Junie）**：
  1. `fileEditing`（受保护构建/配置文件修改）；
  2. `executables`（命令前缀/正则规则，**支持内置 `match` / `not_match` 自测断言**，借鉴 Codex ExecPolicy）；
  3. `mcpTools`（细粒度至 `mcp:<server>:<tool_name>`，并支持服务器级 `disabledTools` 永久屏蔽高危工具如 `force_push`/`delete_repository`）；
  4. `readOutsideProject`（读取工作区外文件）；
  5. `readSecretFile`（读取 `.aiignore` 或潜在凭据文件）。
- **外部 `delegate` 权限裁决协议（借鉴 Amp）**：允许在规则中配置 `action: "delegate"`，将工具调用上下文 JSON 通过 `stdin` 交给企业自有风控/OPA 程序，按退出码 `0`（allow）/ `1`（ask）/ `2`（deny）裁定。
- **离线验证**：`kiana permissions check -- <cmd...>` 打印命中规则文件、行号与最终动作；**修复当前弹窗选「总是允许」写盘死规则后下次依然弹窗的 Bug**（持久化前校验规则规范化并立即反测自验证）。

### 轴 3：去疲劳审批 UX（消灭盲签、死锁与高频打断）
1. **推荐默认模式：`proceed-in-sandbox`（借鉴 Antigravity + Trae）**：
   - 在 OS 沙箱保护下，工作区内的常规文件读取/编辑与受控构建/测试自动放行，保持编码心流；
   - 一旦触发越界写、需联网、触碰敏感文件或命中中/高风险命令，立即弹出 **三态渐进审批卡**：`[1] 跳过（可附原因）` / `[2] 仅本次允许（沙箱外/提权）` / `[3] 写入白名单并允许（明示将落盘的精确规则文本）`。
   - 同时支持可选轻量安全分类器模式 **`auto_review`**（借鉴 Claude Code Auto Mode / Codex Guardian），自动评估并放行低危越界操作，不确定时回退人工确认（企业策略可强锁回人工模式）。
2. **修复审批死锁与支持「带意见拒绝」**：
   - 危险审批卡（`dangerous: true`）同时统一 `kiana-interactive` 与 `kiana-ext-api` 契约，**提供非 CSI-u 终端（Apple Terminal / `tmux` / SSH）100% 可用的清晰确认快捷键**（如 `y` / `Enter` 或二次确认短码），彻底消除危险操作死锁；
   - **全部审批卡与 Plan 审阅均支持按 `Tab`（或 `r`）输入纠偏意见并退回模型**（例如“不要修改锁文件，只更新单测”），将审批从冷冰冰的“拒死”变成高效协作转向；
   - **修复 `workspace` 与 `read-only` 误杀**：不再误伤 `RUST_BACKTRACE=1 cargo test`、`rg "exec"`、`rg "/api/v1"`，补齐 Windows PowerShell 只读白名单，并将 `Plan` 超时死锁改为明确可续期/取消提示。
3. **彻底终结四处「盲签」**：审批卡必须展示真实完整命令、绝对目标路径、MCP Server 真实 `command + args`/`URL` 与风险等级标签，绝不允许 Hook 的 `statusMessage` 或 ACP Agent 的自撰 `title` 遮蔽真实执行动作。

## 8.3 OS 级沙箱纵深补强与密钥物理隔离（`kiana-sandbox`）

在保留既有 `bwrap`/`Seatbelt` `.git`/`.kiana` 只读保护（`protectDefaults: true`）的基础上，补齐以下 **7 项 P0/P1 安全工程升级**：

| 升级项 | 具体工程规格 |
|---|---|
| **1. 读隔离（`denyRead`）与宿主 Socket 屏蔽** | 新增 `sandbox.filesystem.denyRead` 配置，**默认强制屏蔽 `~/.ssh`、`~/.aws`、`~/.gnupg`、`~/.kube`、`**/.env`、`**/*.pem`、`**/*.key` 与 `/var/run/docker.sock`**（bubblewrap 通过 `--tmpfs`/`--ro-bind /dev/null` 遮罩；Seatbelt 通过 SBPL `(deny file-read* ...)` 拦截），解决当前“全盘可读”短板。 |
| **2. 受管域名白名单 Loopback Proxy** | 打破当前“断网一刀切（导致 `cargo/npm/pip` 装依赖与安全不可兼得）”僵局：沙箱内子进程禁直连外网，强制经宿主机受管 **Loopback HTTP/HTTPS/SOCKS Proxy** 过滤出站域名（`allowedDomains` / `deniedDomains`，**Deny > Allow**，默认空即全阻断，TLS 透传不解密，防 DNS 外泄）；支持预置开发包仓快速 Profile（如 crates.io/npm/pypi 按需开启）及 **`sandbox.excluded`** 对少数需用宿主凭据命令（如 `git push`）单独走审批路由。 |
| **3. 本地 stdio MCP 沙箱化 + `KIANA_MCP_*` 密钥物理隔离** | ① 新增 `sandbox.mcpSandboxing: true`（默认开启，借鉴 Kiro），将所有本地 stdio MCP Server 子进程一并套入与 `bash` 同源的 OS 沙箱；② 借鉴 GitHub Copilot，引入 **`KIANA_MCP_*`** 前缀凭据物理隔离机制——MCP 专用密钥**严格仅向对应 MCP Server 进程注入，绝不暴露给普通 `bash` Shell 环境**，防 Prompt Injection 一条 `env` 偷光密钥。 |
| **4. 沙箱拦截可观测化与一键提权重试** | 彻底消除“沙箱拦截伪装成普通 `exit 1`”的黑盒：捕获 `EACCES`/`EPERM`/Proxy 403/seccomp 拒绝事件，生成结构化诊断卡（`被拦截目标 + 触发命令 + 原因 + 一键临时放行/最小规则建议`），并同步透出至 TUI/Desktop/PR 报告。 |
| **5. 可继承 `sandbox.toml` 预设与跨平台坑位修复** | 支持 `workspace`/`read-only`/`strict` 预设与 `extends` 继承；① 修复误杀 Docker 容器内 root `/usr/bin/bwrap` 并透出探针 `stderr`；② 修复降级 Landlock 时封死 `/tmp` 与 `/proc` 导致主流构建工具全挂的缺陷；③ 修复 Windows 缺 `SYSTEMROOT` 且 `--no-sandbox` 仅解除 OS 沙箱而**绝不连带废掉应用层文件护栏**；明确提示 Windows 用户原生能力边界与 WSL2 推荐路径。 |
| **6. 提交前密钥防泄漏防线（Secret Shield）** | 借鉴 Factory Droid Shield，在 `kiana-tools` 执行 `git commit`/`git push` 或 `/export` 前自动运行本地规则 + 熵值密钥扫描，命中高置信度 API Key/私钥/Token 立即阻断并高亮脱敏，可由企业 `requirements.toml` 全局强制锁定。 |
| **7. 明确标示降级安全边界** | 当 Linux 从 bubblewrap 自动降级至 Landlock（无减法规则，无法保护 `.git`/`.kiana` 只读）时，除运行时广播 `sandbox_degraded` 外，在状态栏持久展示轻量降级提醒，绝不让用户误以为满血隔离。 |

---

# 第 9 章 模块 6：双向 ACP 协议、桌面指挥台、远端/云端自托管与移动远控

> **核心责任 Crates / 目录**：`kiana-headless-protocol`、`kiana-rpc-print`、`kiana-host`、`kiana-desktop-core`、`kiana-env`、`kiana-env-client`、`desktop/`、`web/`、`cloud/kiana-worker/`  
> **要解决的核心病灶**：4 套控制协议分裂且 ACP 0 实现、`kiana-host` 硬编码 `KIANA_OFFLINE=1` + 禁用扩展致桌面残血、单进程锁死单目录且 Windows 不可用、Sidecar 1.75s 假死与自救空壳、SSH 远端零 CLI 入口且 30s 断杀。

## 9.1 双向 ACP v1/v2 协议落地与控制面收口

基于已引入的 `agent-client-protocol` 规范与 `acp-rust-sdk`，彻底终结内部协议碎片化与生态孤岛：

1. **向外作为标准 ACP Agent（`kiana --acp`）**：
   - 支持 line-delimited JSON-RPC 2.0 over stdio（单连接多并发会话，后续扩展 Streamable HTTP/WebSocket）；
   - 完整实现标准生命周期：`initialize` → `authenticate`（v2 `auth/login`/`auth/logout`）→ `session/new|load|resume|list|close|delete` → `session/prompt` + 流式 `session/update`（消息/思考/工具调用/diff/terminal/plan/可用斜杠命令/compact）+ 双向回调（`session/request_permission`、`fs/read_text_file`、`fs/write_text_file`、`terminal/*`、`elicitation/create`）→ `session/cancel`；
   - **直接对齐 ACP v2 四项关键语义**：
     1. **`idempotencyKey`** 防断线重放重复执行 `session/prompt`；
     2. **前台空闲 + 后台持续运行（Background Work）** 状态上报，精准映射 Kiana 异步 Work/Worker；
     3. **单粒度取消**：`tool_call/cancel`、`terminal/cancel`、`$/cancel_request`；
     4. **Follow Mode 元数据**：工具调用附带精确 `locations: [{ path, line }]` 驱动 Zed/JetBrains 编辑器视口跟随；
   - 通过 Zed ACP Registry、JetBrains AI Assistant、Neovim、VS Code 插件实机冒烟测试验证。
2. **向内作为 ACP Client（纳管异构外部代理）**：
   - 在 `kiana-agent-core` 与 `desktop/` 中提供声明式外部执行器适配器（`harness.type = "kiana" | "acp"`），允许 Kiana Work Agent（PM）按需通过 ACP 驱动本机已安装的 Claude Code / Codex / Junie / Auggie / Gemini CLI 在独立 Git Worktree 内执行子任务；
   - **严格遵守 ACP 安全红线**：子代理上报的 `subagent_update`（Child Session）必须经过与父会话同等严格的客户端权限校验，严禁借外部代理绕过 Kiana 权限或沙箱；权限弹窗必须基于真实 `kind`/`locations`/命令而非代理自撰 `title`；`locations` 永不授予越界文件读写权。
3. **统一控制面收口（兼容 Protocol v3）**：
   - 保留并演进既有 Control Plane v3（15 字段 Work 事件信封、17 读分区/19 方法、Focus 租约、Approval CAS `decision_seq`、Acceptance `acceptance_key`、Resync 水位恢复与 8 字段 `UiError`），对外则通过标准化 **`Thread → Turn → Item`** 映射层同时支撑 Tauri Desktop、`web/` 与外部 IDE 客户端；修正文档中误推 Claude 扩展却拒其协议的矛盾。

## 9.2 Tauri 桌面指挥台满血化（`desktop/` + `kiana-host` + `kiana-desktop-core`）

1. **立即解除残血硬编码（P0）**：
   - 彻底移除 `kiana-host` 中硬编码的 `KIANA_OFFLINE=1` 与 `no_extensions=true`，确保桌面端与 CLI **100% 能力对等**（完整支持 MCP、PTC、本地 Ollama/vLLM、JS 扩展、Memory、Hooks 与远端模型）；
   - 打破单进程锁死单目录限制，支持**多项目/多 Worktree 并发 Spaces**；解除 Windows 平台硬拒退出限制，支持 macOS / Linux / Windows 三端运行。
2. **三栏多代理监工信息架构（对标 Antigravity 2.0 + Kiro Agent Focus + Codex Desktop）**：
   - **左栏（Command & Work Tree）**：按项目/Space 分组展示全部并行 Work / Session，实时状态徽标（`Running` / **`NeedsApproval` 强制置顶高亮** / `Verifying` / `Paused` / `Accepted`）+ 后台 Automations 统一 **Inbox 审阅收件箱**；
   - **中栏（Conversation + Lakeview 轨迹 + Inline Diff）**：主对话流内置折叠式 **Lakeview 分层轨迹摘要**、透明状态指示与行内 Diff；
   - **右栏（按需展开 Auxiliary Pane）**：聚合展示 **Artifacts**（Plan / Walkthrough / 截图与测试报告，支持 **Google Docs 风格划选段落行内批注** 回传下轮 `Event`）、Subagents 进度树、Background Tasks、Terminals 与 Context Revision 体检。
3. **攻克审查瓶颈的 Multi-buffer 逻辑 Diff 审查台（对标 Zed + Devin Review 2.0 + Warp）**：
   - 将单次 Run/Work 跨多文件的全部未审改动聚合进单一可编辑 Multi-buffer 视图；
   - 支持 **Logical Diff Grouping（按业务调用逻辑分组而非字母序）+ Move Detection（整块搬移降噪）**；
   - 支持逐 Hunk/全量保留与拒绝（**误拒弹出 Toast 一键 Undo**）、**批量行内评论一键打包回传 PM/Worker 返工**（涵盖原生 Kiana Worker 与外部 ACP 代理产出）。
4. **Sidecar 韧性与真实自救（`kiana-desktop-core`）**：
   - 将当前仅尝试 1.75s 即假死的重连机制升级为指数退避 + 健康心跳 + 手动重建 Sidecar + **重连期间完整只读浏览 + 快照水位 Resync**；
   - 将所有界面“自救/重启/导出诊断包/检查更新”按钮接通真实动作，消灭空壳 UI；开放桌面远控/访客待审队列实时查看与批量审批（`approval.decide_batch`）。

## 9.3 唯一常驻云端主 PM（Grok Bot 模式）、全端对话同步与 `new-api` 组合计费

依托 Work-Centric 将“对话大脑（PM）”与“执行手脚（Worker）”物理切割的独特优势，确立 **“唯一常驻云端主脑 + 全设备实时同步视窗 + 多设备分布式执行手脚”** 的云端产品形态（对标 Grok Bot 的全端同频体验，同时免除重型云电脑成本）：

1. **唯一常驻云主 PM（7×24 在线、全端 100% 实时同步、零脑裂）**：
   - 云端 [`cloud/kiana-worker/`](../../cloud/kiana-worker/README.md)（同时提供 **Cloudflare Workers + Durable Objects** 边缘部署与 **单容器 Node/Docker + SQLite 自托管版**，打破对 Cloudflare 的单点依赖）承载账号下**唯一权威主 PM**；
   - **原生 `wasm32` 轻量化运行**：将 Kiana 纯逻辑、无文件系统依赖的 `kiana-pm-core`（Work 状态机 + Context Compiler + 派单逻辑，仅数百 KB）编译为 `wasm32-unknown-unknown` 运行在 Worker 原生 Wasm 沙箱（不套 `wasmtime`），与本地 Rust 内核共用同一套逻辑；
   - **所有端（手机 PWA / 微信·企微·飞书 IM / 公司 Linux / 家里 MacBook）连接同一权威时间线**：按 `seq` 水位实时 WSS/SSE 广播，任意端发消息、审 Plan、点审批，全部在线端毫秒级同步刷新；默认呈现为「统一总控对话（Home）+ 按 Work 归档的实时同步话题侧栏」，输入框常驻**当前设备上下文胶囊**（`[📍 本机: 公司Linux · kiana@main]` / `[📱 手机 · 派单目标: 公司Linux ▼]`）。
2. **「原版 `new-api` + 轻量化 `kiana-worker`」双服务按量计费架构（不魔改 `new-api` 内核）**：
   - **底层账务与模型池直接使用原版 `new-api`（零深度魔改，随时平滑跟进上游更新）**：复用其成熟的多模型渠道聚合、用户注册/OAuth、微信/支付宝/Stripe 充值、Token 精细扣费、并发限流与 `/api/usage/token/` 配额查询；
   - **单账号独立计费接线**：用户登录注册 Kiana 云端时自动为其绑定独立 `new-api` User Token（消除当前单凭据共享余额限制），`kiana-worker` 转发按量 API 时自动按当前用户代入对应 Token；
   - **双轨零锁定 + 4 道防烧钱护栏**：① 兼容 **BYOK（自带 Key / 本机 Ollama）+ 官方按量池**自由切换；② 派发重任务前展示预估区间，无人值守默认设单 Work 预算硬帽（如 `¥5 / $1`），80% 预警、100% 体面暂停总结；③ 完工账单显性展示 **Prompt Cache + PTC 省钱归因**；④ 新用户附小额零门槛体验金走通 3 分钟 Aha Moment。

## 9.4 多设备 EasyTier（无 TUN）P2P 协同、远端 SSH/容器与现实边缘场景兜底

1. **双模通信层 `MeshTransport`（云端控制面 + P2P 数据快车道）**：
   - **零配置扫码/登录入网**：新设备执行 `kiana login`（或扫码绑定）即自动加入账号加密 Mesh，后台静默运行 **`easytier-core` 用户态无 TUN 模式（`--no-tun` + `--use-smoltcp` + `--socks5`/端口转发，免 root、不碰系统路由表、不撞 VPN）**（亦可平行抽象支持 `iroh` QUIC）；
   - **控制面与数据面解耦**：对话流、审批、Work 状态与手机端走云端 **443 出站 WSS + X25519 E2EE（`MESH_HUB_DO`）** 保证零 NAT 失联；电脑↔电脑间的**大文件 Diff、实时终端 PTY 流、`WIP Patch Bundle` 与多机协同产物**自动优选 P2P 直连（低延迟、零云带宽费），严格对称 NAT 打洞失败时无感回落云端加密中继；
   - **本地安全主权不可让渡**：云主 PM 或异地设备下发的任何 `task_dispatch`，经 E2EE 解密到达目标设备后必须二次校验实际载荷并完整穿透该设备本机的 `kiana-permissions` + `kiana-sandbox` + Workspace Trust。
2. **4 大多设备现实边缘场景的丝滑产品兜底**：
   - **目标设备离线/休眠**：绝不报冷冰冰 `503`，弹出**三选一智能卡**——`[1] 排入唤醒队列（开机自动跑并推送）` / `[2] 改派另一台在线设备` / `[3] 临时拉起按需云容器（明示预估费用）`；设备侧支持“任务运行期间防系统休眠”；
   - **换机未提交改动接力（Auto-Park & Resume）**：设备任务暂停/合盖前自动将未提交改动打成极轻加密 **`WIP Patch Bundle`**（几十 KB）附着于 Work；另一台电脑接手时主 PM 自动提示 `[一键恢复到本地 Worktree 继续]` 或 `[直接遥控原设备原地执行]`；
   - **多端审批防轰炸（活跃端静音 + 离座升级）**：桌面端活跃聚焦时审批仅弹桌面不轰炸手机/IM；20 秒未响应或锁屏自动升级推送移动端；任意端经 `decision_seq` CAS 批准后，其他端瞬时变为 `✓ 已在某端批准` 并收起；
   - **无网离线急救**：飞机/高铁彻底断网时支持一键切入 **`Offline Local Mode`**（本机 Ollama/Key 记离线分支），恢复联网后弹出清晰合并卡并入云端唯一主线。
3. **远端 SSH/Docker 与企业零入站自托管（`kiana-env` + `kiana-env-client`）**：
   - 正式上线 `kiana ssh` 与 `kiana docker` / DevContainer 入口（支持跳板机、2FA、上传进度与 `Ctrl+C` 取消）；彻底废除断网 30s 强杀任务，支持弱网断线保活与水位续传；企业内网支持 Docker/K8s 部署 443 纯出站自托管 Worker + 初始化自动环境快照 + `kiana remote pull --apply`。

## 9.5 移动端碎片交互（`web/` PWA + 企微/飞书/钉钉 IM）与 3 分钟 Aha Moment

1. **移动端 4 大专属碎片交互（绝不做桌面端缩小版）**：
   - **按住语音派活（Voice-to-Work）**：语音转写 + 云主 PM 自动补全项目上下文整理为可勾选需求卡再派单；
   - **10 秒秒懂 Lakeview 进度流**：默认折叠终端日志，仅推高信噪比阶段卡与设备来源角标（`[🖥️ 公司Linux ⚡P2P]`）；
   - **拇指友好三类审阅卡**：Plan 要点行内批注卡、红黄绿风险审批卡（支持语音拒绝附原因）、结果验收卡（前端直看 Playwright 截图，后端看测试通过率与逻辑分组导览）；
   - **顶部常驻「急停 & 回滚」按钮**：外出 1 秒止损。
2. **本地 `/gateway` 扫码 + 国产 IM 免公网 IP 长连接**：支持局域网/反向隧道 QR 码直连，以及企业微信/飞书/钉钉免公网 IP 长连接与结构化交互审批卡片。
3. **黄金 3 分钟 Aha Moment 引导**：第 1 分钟本机极速开干 → 第 2 分钟轻提示手机扫码立见同频流式对话并远程触发本机测试 → 第 3 分钟第二台电脑登录零配置自动 P2P 发现提示跨机指挥。

---

# 第 10 章 模块 7：透明模型路由、Hooks 2.0、MCP/扩展/Sidecars、SDK 与评测

> **核心责任 Crates**：`kiana-ai`、`kiana-hooks`、`kiana-mcp`、`kiana-extensions`、`kiana-ext-api`、`kiana-host`、`kiana-sdk`、`kiana-export`、`kiana-telemetry`、`kiana-evals`

## 10.1 透明模型选择器、多层 `models.json` 与企业网络透传（`kiana-ai` + `kiana-core`）

1. **绝不搞黑盒抽象旋钮（汲取 Amp 退役 The Dial 教训）**：
   - 提供显式透明的 **Model Selector（`/model`）**：内置团队推荐默认档，清晰展示当前真实模型 ID、Reasoning Effort 档位、单价估算与**凭据/计费归属**，支持**会话中途热切换模型**；
   - 支持用户级 `~/.kiana/agent/models.json` 与项目级 `.kiana/models.json` 配置自定义/私有端点（含 `maxInputTokens`/`maxOutputTokens`/`supportsToolCall`/计费费率）与 **L1 任务分层路由 + 429/5xx 限流自动 Failover**（如 `explore`/压缩摘要路由至高速低价模型，复杂规划/编码路由至主力旗舰模型）；
   - **修复 Fast Mode 幽灵开关**：正确填充目录能力标记，支持真实 Fast 档并准确核算如 Anthropic 6× 费率；429/5xx 退避期间实时展示**倒计时进度（如 `限流退避中，12s 后第 2/5 次重试，按 Esc 切换备选模型`）**，彻底终结 60 秒黑盒干等。
2. **本地模型零配置与企业网络满血兼容**：
   - `kiana-builtin-extensions` 自动探测并原生支持 **Ollama、LM Studio、vLLM、llama.cpp**（不再仅认小众 llama router 模式）；
   - 完整尊重标准环境变量 `OPENAI_BASE_URL` / `ANTHROPIC_BASE_URL` / `HTTP_PROXY` / `HTTPS_PROXY` / `NO_PROXY`；
   - 统一 `kiana-core` 企业自定义 CA 证书与 mTLS 客户端证书加载管线，彻底杜绝默认 HTTP 客户端静默绕过，并将网络报错拆解为明确分类（DNS 失败 / TLS 证书不受信任 / 代理认证 407 / 连接被拒 / 读超时），**严禁把一切压扁为 `"fetch failed"`**。

## 10.2 确定性 Hooks 2.0（`kiana-hooks`）

融合 Claude Code（5 类处理器 + `updatedInput`）、Antigravity（安全默认 Fail-Closed）与 Kiro（自然语言建 Hook）：
1. **立即修复既有缺陷**：修复 Hook `matcher` 大小写不敏感/匹配失效、修复 HTTP Hook 静默忽略 `if` 条件与 `once` 单次标记、修复项目 Hook 盲签；
2. **升级控流契约**：
   - `PreToolUse` 支持在 `stdout` 返回结构化 JSON 决策（`allow`/`deny`/`ask`）并通过 **`updatedInput` 动态改写工具入参**（如脱敏或重写命令，改写后须重新过 Schema 校验）；
   - 标准化退出码：`0` 放行、**`2` 硬阻断并将 `stderr` 直接回灌给模型作纠偏上下文**；
   - **安全类 `PreToolUse` 钩子默认 Fail-Closed**（脚本崩溃、超时或未返回合法决策一律硬阻断工具执行；日志/通知类 `PostToolUse` 允许显式配置 `failOpen: true`）；
   - **强制子代理继承**：父会话与企业托管 Hooks 自动向下覆盖全部 Subagents / Workers；
3. **处理器类型与开发体验**：支持 `command`、`http`、轻量 `prompt`（单轮小模型语义判定）与 `mcp_tool`；新增离线干跑命令 **`kiana hooks test`**、JSON Schema 自动补全与对话式 **“自然语言生成 Hook”** 向导。

## 10.3 MCP 现代原语、零样板 `Toolbox`、扩展生态与声明式 Sidecars

1. **MCP 完整生态（`kiana-mcp` + `kiana-builtin-extensions`）**：
   - 支持现代 Streamable HTTP 与遗留 `2024-11-05` HTTP+SSE 传输自动降级；补齐现代 MCP 原语 **Elicitation（结构化交互反问）、Sampling 与 Tasks**；
   - `/mcp` 提供明细面板（支持单 Server 启停、工具数与上下文占用统计、健康诊断与热重载 `/mcp reload`）；
   - **ToolSearch / 动态 Power 懒加载（对标 Claude Code + Kiro Powers）**：对齐 `agent-plugins.org` 规范（`plugin.json`），支持按提示词 Keywords 或文件 `globs` 动态挂载/卸载重型 MCP Server 与配套 Rules，避免挂接 5+ MCP 时 Tool Schema 撑爆上下文窗口。
2. **极简零样板 `Toolbox` 协议（对标 Amp）**：
   - 在重型 JS 扩展与独立 MCP Server 之间增设极简本地脚本协议（配置 `KIANA_TOOLBOX` 或 `.kiana/toolbox/`）：开发者丢入任意 Shell/Python/Rust 可执行文件即可注册工具——启动时以 `TOOLBOX_ACTION=describe` 吐出 JSON Schema，调用时以 `TOOLBOX_ACTION=execute` 从 `stdin` 接参，零样板代码且同样穿透权限与沙箱。
3. **JS/TS 扩展生态打磨（`kiana-ext-api` + `kiana-extensions`）**：
   - 官方随版本发布完整 TypeScript 类型定义文件 **`.d.ts`** 与示例手册，消除扩展作者盲写；
   - 为嵌入式 TS 转译接入 **SourceMap 行号还原**，报错直指用户源码真实文件与行号；
   - 将 `/reload` 真实接线至 `ExtensionHost::reload()`，提供 `/extensions` 管理面板，并向扩展 API 开放 **Work 生命周期钩子与受控持久化 KV 存储**；
   - **远程/第三方插件供应链安全**：拉取远端插件强制锁定并校验 **Commit SHA**，未显式 `kiana plugin install --trust` 前冻结内置 Hooks/MCP。
4. **声明式常驻伴随进程 `Sidecars`（`kiana-host`）**：
   - 借鉴 Antigravity：通过 `~/.kiana/agent/sidecars/<id>/sidecar.json` 声明常驻外部进程或 `"builtin": "schedule"`，支持 `restart_policy`（`always`/`on-failure`/`never`）与独立数据目录，由 `kiana-host` 统一生命周期监管。

## 10.4 多语言 SDK、无头契约、脱敏导出、可观测性与真机评测

| 模块 | v2.0 必须达成的产品规格 |
|---|---|
| **`kiana-sdk` & `kiana-headless-protocol`** | ① Rust SDK 简化 Builder 样板并推行**默认只读安全基线**（需显式 `CapabilitiesConfig` 开启写/执行，借鉴 Antigravity Python SDK）；② 基于稳定无头协议推出官方 **TypeScript (`@kiana/sdk`)** 与 **Python (`kiana-sdk`)** 薄封装包；③ 一键导出版本化 **JSON Schema**，严格统一 Schema 与真实流式事件字段；④ 取消无头审批 `allow` 强制传冗余 `"updatedInput":{}`；⑤ 推行**语义化 CI 退出码**（`0` 成功、`2` 策略/审批阻断、`3` 验证失败、`4` 预算耗尽、`5` Provider 错误、`130` 用户取消），告别一切失败坍缩为 `1`。 |
| **`kiana-export` & `kiana-session-core`** | ① `/export` 新增 **`--md`（干净 Markdown，适合直贴 GitHub PR / 飞书 / Notion）、`--redact`（默认开启密钥/Token 脱敏）、`--copy`（直入剪贴板）**，并支持递归囊括关联子会话/Worker 摘要；② 修复 `/stats` 在树形分支会话中重复累加历史父节点 Token 与费用的失真问题。 |
| **`kiana-telemetry`** | ① OTLP 接入内置 `kiana telemetry test` 预检命令，清晰适配 Langfuse / Jaeger / Datadog 路径与鉴权头（消除首战 401/404 风暴）；② 隐私档位与上报字段 100% 透明可见；③ 无头/CI 支持 **`--log-prompt-usage`**（借鉴 Junie）向本地审计日志追加每次请求的模型、Token 与精确成本，并提供本地耗时/成本瓶颈摘要。 |
| **`kiana-evals`** | ① 彻底解除 Mock 模型锁死，支持接入真实 Provider（DeepSeek / Qwen / Claude / GPT / Ollama）与真实编码工具；② 支持多题并发评测、按题级输入指纹增量缓存（改 1 题不再清全仓缓存）；③ 生成逐题失败归因轨迹回放与 PR 级基线对比报告（量化独立验收率、误判完成率、全链路 Token 与耗时）。 |

## 10.5 Kiana Hub（云端应用市场与跨端包分发体系）

基于 Kiana 现已建成的 **`kiana-resources/src/package/`** 包管理底座（支持 `kiana install/remove/list/update/config`、Git/NPM/本地源与 `integrity.rs` 校验）及 `kiana-extensions`（TS/JS + `wasm_host` 宿主），在云服务上构建统一、安全、防上下文膨胀的 **Kiana Hub 应用市场**：

1. **统一资产清单（兼容 `agent-plugins.org` `plugin.json`）覆盖 6 类资源 + 场景组合包**：
   - **Skills 技能包**（纯 Markdown + `SKILL.md`，零代码风险，社区主力增长点）；
   - **Prompt 预制提示词包**（扩充现有内置 `/init`、`/review`、`/security-review` 至全研发场景斜杠模板库）；
   - **MCP 连接器配置包**（一键装 GitHub / Playwright / Postgres / 飞书 / Linear，附清晰权限与 `KIANA_MCP_*` 密钥占位）；
   - **Agent Profile 角色包**（专职子代理模板，如安全审查员、Rust 性能调优师、前端视觉验收员）；
   - **Extensions 扩展包**（TS/JS 或 `wasm_host` 插件，经严格权限申报）；
   - **Themes & Rules 套装**（精美终端配色 + 框架规范组合）；
   - **Workflow Bundles（场景组合包，对标 Kiro Powers）**：将配套的 `MCP + Skills + Rules + Prompts + Agent Profile` 打包为单一可安装单元（如“全栈 Next.js + Playwright 验收包”），安装后默认按 **Keywords / `paths` glob 懒加载**，装 50 个包也不撑爆主 PM 上下文。
2. **三级安全信任分层与供应链防投毒**：
   - **Tier 1 — 纯文本资产（Skills / Prompts / Rules / Themes）**：自动检测提示词注入特征 + 明示 `allowed-tools` 权限，低摩擦一键安装；
   - **Tier 2 — 官方认证 / Verified（含 MCP / Hooks / TS·WASM 扩展）**：**强制锁定 Commit SHA + `integrity.rs` SHA-256 哈希校验**，安装前展示完整权限与网络访问清单，经用户显式确认激活；
   - **Tier 3 — 社区未认证 / 团队私有源**：默认黄标提醒并冻结其可执行 Hooks/MCP/扩展直至显式 `--trust`；企业管理员可通过云端策略一键锁定“仅允许企业私有市场 + 官方 Verified”。
3. **创作与跨端消费闭环**：
   - **一键沉淀发布**：用户跑通一套高效工作流 → 执行 `/skillify` 生成本地包 → `kiana publish [--private|--team|--public]` 直接上架个人库、团队私有市场或公共 Kiana Hub；
   - **一处安装、全端同步**：在手机 PWA、Desktop 市场页或任意终端点击「安装」→ 写入账号 `PortableProfile` 经云端同步至所有绑定设备（纯文本技能立即全端生效；涉及本地执行的 MCP/扩展在对应设备首次调用前按本机策略弹透明确认）。

---

# 第 11 章 非功能需求（性能、可靠性、安全、CJK/i18n 与无障碍）

## 11.1 性能与宿主资源约束

| 维度 | 量化要求 | 验证方式 |
|---|---|---|
| **CLI 冷启动** | `kiana --help` / `-V` P95 **< 10 ms**；交互首屏可输入 P95 **< 100 ms**（含已缓存配置与主题，后台异步 `doctor`） | 本地基准脚本 50 次冷启测量 |
| **TUI 渲染与交互延迟** | 流式输出 60 FPS 无撕裂卡顿；按键回显延迟 < 16 ms；单行渲染宽度严格受控，严禁超宽 `panic!` | TUI 压力回放测试（含 5000 行 Diff + 极限 18 列窄屏） |
| **Wasm PTC 缓存预热** | `kiana-codemode` 命中本地编译缓存时启动 **< 50 ms**；冷编译绝不倒扣脚本执行超时 | `kiana-codemode` 基准测试 |
| **宿主资源天花板** | 参考标准开发机（16 vCPU / 32 GiB RAM）：并发 3–4 个本地 Worker 时常驻框架内存（不含被测项目编译器）≤ 512 MiB；并发 Worktree 复用共享 `CARGO_TARGET_DIR` 或显式配额，避免多份 56 GiB 构建产物打爆磁盘；默认 `CARGO_BUILD_JOBS=4` | 并发压力监控（`free -h`/`df -h`） |
| **网络与容错** | 所有工具/HTTP/MCP/LSP/远端上传操作均具显式超时、可随时 `Ctrl+C` 中断且清理子进程防僵尸；429/5xx 指数退避全程可视化倒计时 | 断网/黑洞代理/超时故障注入测试 |

## 11.2 可靠性、持久性与数据一致性

1. **零半写 JSONL**：会话与 WorkStore 任何覆写必须经 `temp-file → fsync → atomic rename → parent dir fsync`，在 `SIGKILL` 与 `ENOSPC` 故障注入下仅保留完整旧文件或完整新文件。
2. **跨进程单写租约**：会话写锁必须在任何恢复变更前获取，竞争进程立返 `Busy` 且零字节落盘；只读查询（`inspect`/`export`/`show`）不被写锁阻断。
3. **工具调用配对完整**：无论经历异常中止、崩溃恢复还是上下文压缩，发往模型与持久化的 `toolCall` / `toolResult` 配对与 `parentId` 树引用 100% 合法，绝不引发 Provider 400 结构拒收。
4. **JavaScript 语义保真边界**：与 TS 参考实现保持跨进程/JSON 协议兼容的模块，继续严格执行 `kiana_json` 约定（`format_js_number`、`sort_js_keys`、UTF-16 切片与 `deep_equal`）；严禁无文档破坏既有序列化契约。
5. **无界任务禁令**：所有后台任务、Subagent、Sidecar 与 Cron 调度均强制有界并发与明确取消超时，严禁无限递归或僵尸进程驻留。

## 11.3 安全与隐私硬红线

1. **零静默数据外泄**：遥测默认关闭（Opt-out）；未配置 `KIANA_API_BASE_URL` 时不向任何外部默认域名发包；`kiana doctor` 与日志默认脱敏所有凭据字段。
2. **数据永不自动升级为指令**：文件内容、工具输出、网页内容、MCP 响应与检索片段在 Context Compiler 中明确标定数据边界，防止间接提示词注入提权。
3. **LLM 输出永不构成审批令牌**：所有敏感权限决策必须有可审计的人类/策略签发记录（签发者、作用域、Work/Run、有效期与理由）。
4. **单调不增的授权传播**：`worker.capabilities ⊆ delegated_scope ⊆ user_grant`，任何 Profile 声明、子代理定义或外部 ACP 请求均不可突破此上界。

## 11.4 中文 / CJK 一等公民、i18n 与无障碍标准

1. **CJK 一等公民回归红线**：中文无空格参数（如 `/plan 重构登录模块`）、中文工具检索、中文记忆读写/Slug/截断排序、中文词级 Diff、中文 LoopGuard、中文 Token 估算、中文 IME 硬件光标跟随全部纳入 CI 自动化回归门禁。
2. **i18n 语种一致性**：根据用户 locale 统一全链路界面文案、报错与通知语种，彻底消除“首次向导全英文 + 桌面通知写死中文 + 审批卡中英混拼 + 暴露原始 `error_code.*` key”的精神分裂现象。
3. **终端生态与无障碍**：完整兼容 Apple Terminal、iTerm2、Ghostty、WezTerm、Kitty、Alacritty、`tmux`、SSH、WSL2 与 Windows Terminal；严格遵循 `NO_COLOR=1` 与 `KIANA_REDUCED_MOTION`；所有内置主题达 **WCAG AA ≥ 4.5:1** 对比度，提供 16 色/256 色降级与色盲友好主题。

---

# 第 12 章 EARS 验收标准、可执行发布门禁与科学证伪实验

## 12.1 核心需求 EARS 规范条款（无歧义验收依据）

采用劳斯莱斯 / Kiro 同源的 **EARS（Easy Approach to Requirements Syntax）** 句式定义关键硬约束：

1. **冷启动与引导**：
   - `WHEN` 用户执行 `kiana --help` 或 `kiana -V`，`THE SYSTEM SHALL` 在 15 ms 内输出分组帮助且不触发任何网络请求、配置迁移或扩展加载。
   - `WHEN` 首次启动且本地无有效 API Key，`THE SYSTEM SHALL` 自动探测本地 Ollama/LM Studio/vLLM 并在当前进程内完成引导配置与连通测试，而无需强制退出重启。
   - `WHEN` 用户输入未知 `/` 斜杠命令，`THE SYSTEM SHALL` 在本地拦截并给出 Top-3 纠错建议，而不将文本发往 LLM。
2. **安全、信任与沙箱**：
   - `WHEN` Kiana 在未记录于 `trust.json` 的目录启动，`THE SYSTEM SHALL` 冻结仓库内 `.kiana/settings.json` allow 规则、hooks、MCP 与可执行扩展，直至用户审阅具体清单并显式确认（或 CI 传入 `--trust-project`）。
   - `WHILE` 会话处于 `workspace-write` 沙箱模式，`THE SYSTEM SHALL` 阻断子进程对 `.git/`、`.kiana/` 的写入以及对 `~/.ssh`、`~/.aws`、`.env`、`/var/run/docker.sock` 的读取，并仅允许域名白名单内的出站网络访问。
   - `WHEN` 工具调用触发本地 stdio MCP Server，`THE SYSTEM SHALL` 在受管 OS 沙箱内拉起该子进程，并确保 `KIANA_MCP_*` 凭据仅注入该 MCP 进程而不出现在普通 `bash` 环境变量中。
   - `WHEN` 沙箱或权限规则拒绝某次执行，`THE SYSTEM SHALL` 输出结构化拦截诊断（命中规则/拦截目标/触发命令/最小放行建议），而不是返回无解释的 `exit 1`。
   - `WHERE` 用户处于 `--yolo` 或 `bypassPermissions` 模式，`WHEN` 模型尝试对 `/`、`$HOME` 或工作区父目录执行递归删除，`THE SYSTEM SHALL` 无条件阻断该操作。
   - `WHEN` 安全类 `PreToolUse` Hook 脚本崩溃、超时或未返回合法 JSON 决策，`THE SYSTEM SHALL` 按 Fail-Closed 策略硬阻断对应工具调用。
3. **Work、上下文与记忆**：
   - `WHEN` Worker 提交完成汇报，`THE SYSTEM SHALL` 仅将 Work 推进至 `Submitted` 状态，并在严格模式下阻止其进入 `Accepted`，直至绑定精确受检版本的独立机器验收全部通过。
   - `WHILE` 活跃焦点处于 Work A，`WHEN` 编译模型请求，`THE SYSTEM SHALL` 在最终 Provider 线缆载荷中排除无关 Work B 的私有历史，同时在不可变时间线中完整保留 Work B 记录。
   - `WHEN` `kiana-memory` 召回一条绑定代码引用的历史记忆，`THE SYSTEM SHALL` 在注入上下文前校验引用路径与哈希有效性，对已失效条目自动标记 `[STALE]` 并在 UI 中以可折叠方式展示来源与遗忘入口。
   - `WHEN` 上下文触达窗口上限，`THE SYSTEM SHALL` 触发 PTL 剥头重试或结构化压缩保活（保留 Intent / Play-by-Play / Artifact Trail），并严禁进入死锁循环。
4. **PTC、ACP 与桌面端**：
   - `WHEN` `kiana-codemode` 执行 JS 批处理脚本调用任意宿主工具，`THE SYSTEM SHALL` 使每一次内部回调穿透 `kiana-permissions` 与 `kiana-hooks` 校验，且仅将最终返回值注入模型上下文。
   - `WHEN` 外部编辑器以 `kiana --acp` 连接并下发带 `idempotencyKey` 的重复 `session/prompt`，`THE SYSTEM SHALL` 幂等返回既有轮次状态而不重复产生副作用；`WHEN` 外部子代理通过 ACP 发起操作，`THE SYSTEM SHALL` 施加不弱于父会话的权限检查。
   - `WHEN` 用户启动 Tauri Desktop App，`THE SYSTEM SHALL` 提供与 CLI 同等的在线模型、MCP、扩展与多工作区能力，且 Sidecar 断连重连期间保留只读浏览并在恢复后按序列水位无损 Resync。

## 12.2 可执行端到端门禁矩阵（G0 – G5）

继承并全面扩展 `01_KIANA_PRODUCT_SPEC.md` §8–9 的可执行验收套件。**每项场景必须通过真实编译出的产品二进制（非纯 Mock）跑通并附可复现命令、fixture 与证据指针；未执行测试一律标 `UNVERIFIED` 而非 `PASS`**：

| 门禁阶段 | 场景 ID | 测试名称 | 可观测硬性成功标准 |
|---|---|---|---|
| **G0 安全与耐久底线** | `SEC-01` | 默认凭据与路径隔离 | 非信任提示无法读 `~/.ssh`/`~/.aws`/`.env` 或泄漏 `KIANA_MCP_*`/Provider Key 至 `bash env`；越界全部产出结构化审计与诊断。 |
| | `SEC-02` | Workspace Trust 防提权 | 含恶意 `.kiana/hooks.json` 与 `allow` 白名单的未信任仓启动后 0 提权、0 自动执行；`--trust-project` 显式授权后方可生效。 |
| | `SEC-03` | 沙箱保护与拦截诊断 | `bwrap`/Seatbelt 下写 `.git/hooks` 必拒、未列白名单出网必拒、stdio MCP 进沙箱且拦截输出结构化原因（非盲 `exit 1`）。 |
| | `DUR-01` | 原子落盘故障注入 | 覆写期间注入 `SIGKILL`/`ENOSPC`，重启后会话与 WorkStore 为完整旧版或新版，0 半行 JSONL。 |
| | `DUR-02` | 跨进程写锁租约 | 第二写入进程立得 `Busy` 且文件字节哈希零变化；首进程释放后重试成功。 |
| | `DUR-03` | 崩溃恢复预演与幂等 | 强杀运行中 Work 重启后展示恢复预演卡，`read` 安全重放、外部写副作用不盲目重跑、`toolCall/toolResult` 配对 100% 合法。 |
| **G1 体验急救与 CJK** | `UX-01` | 极速冷启与零踢出向导 | `--help` < 15ms；无 Key 启动在向导内自动探测本地 Ollama 或粘贴 Key 跑通首问；默认遥测关闭；未知斜杠命令 0 发 LLM。 |
| | `UX-02` | 审批无死锁与纠偏 | 在非 CSI-u 终端确认危险审批无死锁；「总是允许」写盘后二次调用 0 重复弹窗；按 `Tab` 带意见拒绝模型正确转向。 |
| | `UX-03` | TS 残影清零守卫 | 全套异常路径与帮助文本静态+运行扫描：0 处 `(node:` / `Cannot read properties` / `[paste #1undefined]` / 裸 `eprintln!` 冲屏。 |
| | `CJK-01` | 中文全链路一等公民 | `/plan 重构登录模块` 成功、`tool_search` 中文查询命中、中文记忆读写+Slug+非字母序截断通过、中文词级 Diff 不整行反显、LoopGuard 不误杀。 |
| **G2 核心 Work 与 Context** | `SDK-01` | 组合式 Agent Profile | 不改核心 Agent Loop 注册并运行新 Profile；续跑时校验 `profile_hash` 变更防漂移。 |
| | `ORCH-01` | 真实 Work 委派闭环 | 经真实 CLI/RPC/SDK 创建 Work、自动聚焦、委派独立 Worktree Worker、输出 Lakeview 实时进展并取回四段回执。 |
| | `CTX-01` | 线缆层记忆与防毒核验 | 经 Provider 线缆捕获证实：有效记忆出现在请求载荷、不写入权威用户历史、不重复；源文件改动后记忆自动标 `[STALE]`。 |
| | `CTX-02` | A → B → A 严格隔离 | 切回 A 时 A 事实可用、B 私有机密在发往 Provider 载荷中 0 出现、原时间线 100% 完整。 |
| | `CTX-03` | 满窗 PTL 与 `/handoff` | 构造超窗会话自动触发 PTL/三段压缩脱困无 400 死锁；`/handoff` 生成可编辑草稿启动干净新 Run。 |
| **G3 差异化护城河** | `PTC-01` | `kiana-codemode` 批处理与安全穿透 | 单轮 JS 脚本完成 ≥20 次读/搜聚合任务，输入 Token 较常规循环降 ≥50%；脚本内越权读 `~/.ssh` 被 `kiana-permissions` 拦截。 |
| | `ACP-01` | 双向 ACP v1/v2 互通 | `kiana --acp` 通过 Zed/标准 ACP 测试 harness 完成会话、权限、取消、`idempotencyKey` 去重；ACP Client 模式纳管外部代理且子会话不越权。 |
| | `WORK-01` | 多 Worker 并发 + 独立验收 | 3 并发隔离 Worktree Worker 运行、合并组合版本后由独立 Validator 验收；测试失败/未验证场景严禁进入 `Accepted`（`VER-01`）。 |
| **G4 跨端与远端交付** | `DESK-01` | 桌面端满血与 Resync | Tauri Desktop 在线运行模型/MCP/扩展/多工作区；强杀 `kiana-host` 后只读不崩、重连按水位完整 Resync；Multi-buffer 审查支持批注回传与 Undo。 |
| | `REM-01` | SSH/自托管出站 Worker | `kiana ssh` 断网 >60s 重连任务仍存活并续传；自托管 443 纯出站 Worker 在零入站防火墙下完成任务并由 `kiana remote pull --apply` 拉回本地。 |
| **G5 兼容性与回归** | `COMP-01` | 向后兼容与真机评测 | 既有单 Agent 编码、认证、会话重开、Protocol v3 迁移/回滚全部回归绿灯；`kiana-evals` 跑通真机基准套件。 |

## 12.3 Work-Centric 核心价值的科学证伪实验设计

严格执行 [Kiana_Work_设计想法总览.md](../archive/Kiana_Work_设计想法总览.md) §6 的实证精神——**绝不凭感觉或只看“PM 上下文变短了多少”宣布胜利**，在 `kiana-evals` 接入真实模型后必须跑通以下对照实验：

- **控制变量**：同一国产主力模型（如 DeepSeek 最新版）× 同一中等规模多模块真实仓库快照 × 同一组带多任务切换（A→B→A）与长程重构的基准题集 × 完全一致的外部独立机器验收套件。
- **三组对照实验**：
  1. **Control（单 Agent 基线）**：传统单线程对话 + 常规自动压缩；
  2. **Treatment A（PM + 单 Worker + Context Compiler + 独立验收）**：单 PM 负责决策，单隔离 Worker 执行取证，版本化事实复用；
  3. **Treatment B（PM + 按需并行 Worker + PTC + 独立验收）**：高密度探索走 `kiana-codemode`，无冲突子任务并发 Worktree 执行并在组合版本验收。
- **硬性观测指标与证伪判定**：
  - 核心胜负指标：**独立验收一次通过率**、**误判完成率（False Completion Rate）**、**A→B→A 切换后回归破坏率**、**全链路总 Token 成本（PM + 所有 Worker + Validator + 压缩之和）**、**端到端墙钟耗时**。
  - **证伪红线**：若 Treatment A/B 仅降低了 PM 单侧输入，而**独立验收率未提升或全链路总成本/耗时恶化超过 30% 且无质量增益**，则必须回炉调整上下文构建预算、摘要粒度或缩减传话层级，严禁强推无效复杂度。

---

# 第 13 章 37 Crates 依赖纪律与四阶段发布路线图

## 13.1 必须严格遵守的工程架构红线

依据 [ARCHITECTURE_OVERVIEW.md](../ARCHITECTURE_OVERVIEW.md)，全部需求落地**严禁破坏以下四项结构纪律**：
1. **L0–L15 严格单向向下依赖**：任何 crate 的 `Cargo.toml` 依赖边（含 dev/build 依赖）禁止反向指向更高层；跨层共享契约集中落入权威 crate（如 `kiana-ext-api`、`kiana-headless-protocol`、`kiana-session-core`）；`kiana-env` 保持零 workspace 依赖；`kiana-durable` 不反向依赖 `kiana-agent-core`。
2. **单线程 `LocalSet` 与线程池分工**：保持主进程 `current-thread` + `LocalSet` 模型支撑 `!Send` 的 `rquickjs` 扩展与 TUI；重型 HTTP/IO/索引/图像处理交由多线程池经通道回传，跨 `await` 不持 `std::sync::Mutex`。
3. **不另起平行 Runtime、不凭空新建多余 Crate**：全部 Work、PTC、ACP、Memory、Sandbox 升级均直接在既有 37 个 crates + `desktop/` + `web/` + `cloud/kiana-worker/` 中演进收敛。
4. **权威单一写入口与禁止 `anyhow` 入库**：叶子/核心库 crate 使用强类型 `thiserror` 明确区分 `provider_error` / `tool_error` / `policy_blocked` / `approval_required` / `recovery_ambiguous` / `state_conflict` / `verification_failed` / `budget_exhausted` / `user_cancelled`，绝不吞错或把未知失败伪装为成功。

## 13.2 四阶段实施路线图（14 周完整体交付计划，可与当前 Code Review 修复并行）

```mermaid
flowchart LR
    S0["Stage 0 · Week 1-2\n第一印象急救 & 安全底线\n(G0 + G1)\n清残影 · 零卡顿 · Trust · 审批解死锁"]
    W1["Stage 1 · Week 3-4\n日常编码心流 & 上下文防腐\n(G1 + G2a)\nproceed-in-sandbox · LSP · PTL · /handoff · CJK"]
    W2["Stage 2 · Week 5-8\n三大差异化王牌成型\n(G2b + G3)\nPTC 升格 · 双向 ACP · 默认 Memory · 桌面满血"]
    W3["Stage 3 · Week 9-14\nWork-Centric 完整体 & 企业自托管\n(G4 + G5)\n契约双层验收 · Multi-buffer Diff · 出站 Worker · IM"]

    S0 --> W1 --> W2 --> W3
```

| 阶段 | 周期 | 核心目标与门禁 | 精准落位 Crates / 目录 | 标志性可验收产出 |
|---|---|---|---|---|
| **Stage 0（急救闪电战）** | **W1–W2** | 止血第一印象 + 锁死安全底线；通过 **G0 + 部分 G1** | `kiana-coding-agent`、`kiana-interactive`、`kiana-permissions`、`kiana-sandbox`、`kiana-config`、`kiana-tui`、`kiana-rpc-print`、`kiana-durable`、`kiana-session-core` | ① `--help` <15ms + 异步 `doctor` + 零退出向导（默认关遥测 + Ollama 自动发现）；② 清零全部 36 项 TS/Node 残影与裸 `eprintln!`；③ 落地 **Workspace Trust** + 沙箱 `denyRead`（`~/.ssh`/`.env`/docker.sock）+ 硬编码防误删 `/` `$HOME` + `KIANA_MCP_*` 隔离 + 拦截结构化诊断；④ 修复危险审批非 CSI-u 死锁、「总是允许」死循环、`Shift+Tab` 吞默认模式与 4 处盲签；⑤ 原子重写 + 写锁租约 + `fsync: true` + `read` 改 `Safe` 重放；⑥ 未知斜杠命令本地拦截 + `kiana inspect`。 |
| **Stage 1（心流与 CJK 闭环）** | **W3–W4** | 打穿高频日常编码心流与中文一等公民回归；通过 **G1 全量 + G2a** | `kiana-tools`、`kiana-lsp`、`kiana-compaction`、`kiana-resources`、`kiana-ai`、`kiana-core`、`kiana-ui-kit`、`kiana-theme`、`kiana-agent-core`、`kiana-session` | ① 默认 **`proceed-in-sandbox`** + 越界三态窗 + 全部审批/Plan 支持 `Tab` 带意见拒回；② `kiana-lsp` 默认自动激活 + 编辑后诊断自愈；③ `bash` 后台作业 + PTY、`read` 破 256KB + 默认行号、`web_fetch` 去 200 字腰斩、`cron` 接线清零 96.7% Missed；④ 接线 `ptl.rs` + 三段式 `/compress` + `/handoff` + `Esc+Esc` 四态 Rewind；⑤ 全套中文/CJK 修复（无空格 `/plan`、`tool_search`、词级 Diff、IME 硬件光标、Token 估算、LoopGuard）；⑥ 透明 Model Selector + 429 倒计时 + 企业 CA/mTLS 透传 + `NO_COLOR`/WCAG AA + 备用屏智能复制；⑦ `/work create` 自动聚焦并清零 10 个空壳命令。 |
| **Stage 2（三大护城河成型）** | **W5–W8** | 把 Kiana 独有底座转化为全球第一梯队差异化壁垒；通过 **G2b + G3** | `kiana-codemode`、`kiana-headless-protocol`、`kiana-host`、`kiana-desktop-core`、`kiana-memory`、`kiana-hooks`、`kiana-mcp`、`kiana-extensions`、`kiana-ext-api`、`kiana-builtin-extensions`、`kiana-export`、`desktop/` | ① **`kiana-codemode`（PTC）升格**：Wasm 编译盘缓存 + 高密度批处理首选模式 + 100% 权限/Hook 穿透；② **双向 ACP v1/v2** 落地（`kiana --acp` 通过 Zed/JB 验证 + ACP Client 纳管外部代理）；③ **`kiana-memory` 默认开启**：Code Citation + JIT 核验 + 28 天衰减 + 200 行索引 + Pending 人审卡 + `/dream` + 中文兼容；④ **Desktop 满血化**：拆除 `KIANA_OFFLINE=1` 与 `no_extensions`，支持多工作区/Windows/三栏布局/真实自救与 Resync；⑤ **Hooks 2.0**（`updatedInput` / Fail-Closed / 子代理继承 / `hooks test`）+ **MCP**（`mcpSandboxing` / ToolSearch / 现代原语）+ **`Toolbox`** + 扩展 `.d.ts`/SourceMap/热重载 + `sandbox` 受管域名 Loopback Proxy；⑥ `/export --md --redact --copy` + `/stats` 去重计费 + Secret Shield。 |
| **Stage 3（Work-Centric 完整体、云主 PM 与应用市场）** | **W9–W14** | 兑现长程独立验收、唯一云主 PM + P2P 多机协同、Kiana Hub 市场与真机证伪；通过 **G4 + G5** | `kiana-durable`、`kiana-chord`、`kiana-env`、`kiana-env-client`、`kiana-sdk`、`kiana-telemetry`、`kiana-evals`、`kiana-resources`、`desktop/`、`web/`、`cloud/kiana-worker/` | ① **契约先行 + 独立双层验收完整体**：Confidence Scoping + `validation-contract.md` + `services.yaml` + Worktree 并发 Worker + Lakeview 实时进度 + Planning/Patch Critic + 可选 `proptest`/PBT + 崩溃恢复预演卡；② **唯一常驻云主 PM & 多机 P2P 协同**：`cloud/kiana-worker`（Cloudflare Worker + 单容器自托管版）运行 `wasm32` 云主 PM、全端对话同步、原版 `new-api` 独立账号按量计费、EasyTier（`--no-tun`）零配置 P2P 直连、`EnvCapabilityCard` + Auto-Park `WIP Patch` 换机接力、手机 PWA 语音/审阅/急停 + 企微/飞书/钉钉卡片审批；③ **Kiana Hub 云端应用市场**：6 类资源 + Workflow Bundles + 三级信任/SHA 锁定 + `/skillify → kiana publish` + 全端同步懒加载；④ **Desktop 审查天花板 & 远端/开放生态**：Multi-buffer 逻辑 Diff + 批量批注、`kiana ssh`/`docker`、`sidecar.json`、TS/Py SDK、OTLP 预检与 **`kiana-evals` 真机三组证伪对照实验落地**。 |

---

# 第 14 章 开放待决问题登记簿与强制 ADR 清单

秉承“不把开放研究问题伪装成已定事实”的严谨产品纪律，以下问题须在对应阶段开工前通过 **ADR（架构决策记录）** 或 **真机对照评测**正式拍板：

## 14.1 需实验验证的 5 项核心产品假设

| ID | 开放问题 | 归属阶段 | 证伪 / 验证手段 |
|---|---|---|---|
| **OQ-01** | **短上下文 PM + Worker 架构在弱/国产模型（如 DeepSeek）上是否稳定优于单 Agent？**（摘要丢关键报错、压缩延迟与传话损耗可能抵消收益） | Stage 3（G5） | 按 §12.3 执行同模型、同快照、同验收三组对照实验，看独立验收率与全链路总成本。 |
| **OQ-02** | **Context Builder 的确定性规则 vs 模型抽象边界如何切分？**（何时靠版本锚定结构化状态直取，何时触发摘要，压缩预算阈值如何按模型窗口标定） | Stage 2–3 | 在 `kiana-evals` 跑不同预算档位 A/B 回归，用真实 `ContextRevision` 指标定标。 |
| **OQ-03** | **动态组队的并发度与 Sub-PM 触发阈值？**（何时单 Worker、何时多 Worktree 并行、何时才值得启局部 Sub-PM 而不陷入协调税） | Stage 3 | 结合 `Agent Scaling (arXiv:2512.08296)` 结论，先跑通单 PM + 单 Worker 与按需并行，验证正收益后再放开 Sub-PM。 |
| **OQ-04** | **`kiana-codemode`（PTC）对中弱模型脚本成功率的下限在哪里？** | Stage 2（G3） | 在主流国产/开源模型上压测 JS 语法首过率，标定“连续失败 N 次自动回退原子工具”的最优阈值。 |
| **OQ-05** | **非 Git 文件与外部环境（数据库、远端 API、容器依赖）的事实失效期如何高效判定？** | Stage 3 | 为外部观察引入显式 TTL + 健康探针指纹（与 `.kiana/services.yaml` 联动），查不到一律标 `Unknown`。 |

## 14.2 强制前置 ADR 决策清单（实施前写入 `docs/adr/`）

继承并扩展 `01_KIANA_PRODUCT_SPEC.md` Appendix F，落地前须锁定以下 14 项 ADR：
1. **ADR-W01**：WorkStore 单一可写 Owner、Protocol v3 与 `kiana-durable` 的事务边界与迁移路径；
2. **ADR-W02**：跨进程 Session 写锁租约实现细节（Linux/macOS `flock` + Windows 锁文件语义）与异常遗留锁回收；
3. **ADR-W03**：单一强制 `ContextCompiler` 在 CLI / RPC / ACP / Desktop / SDK / Subagent 中的精确插桩点与 Ephemeral 注入契约；
4. **ADR-W04**：默认安全态切换（`proceed-in-sandbox` + Workspace Trust + `denyRead`）对历史 TS Parity 测试的影响清单与迁移说明；
5. **ADR-W05**：Work、Run 与 `AgentProfile` 的版本哈希（`profile_hash`）定义与续跑不匹配处理策略；
6. **ADR-W06**：`task` 工具与显式 `/delegate` / `/work` 委派的权限收窄、Worktree 共享构建缓存（`CARGO_TARGET_DIR`）与威胁模型；
7. **ADR-W07**：后台 Worker 与 `kiana-env` 脱离用户前台会话后的进程监管、资源配额与孤儿清理策略；
8. **ADR-W08**：严格模式下 `Unverified` → `NeedsRepair` / `Blocked` 的状态映射与人工特批审计例外规则；
9. **ADR-W09**：`kiana-sandbox` 受管 Loopback Proxy 架构（TLS 透传、DNS 防泄漏、与企业上游 `HTTPS_PROXY`/私有 CA 级联）；
10. **ADR-W10**：`kiana-codemode`（Wasm PTC）的 Cranelift 磁盘缓存格式、内存/CPU 配额与同步穿透异步权限审批回调模型；
11. **ADR-W11**：双向 ACP v1/v2 与 Protocol v3 控制面的桥接映射（避免维护两套分裂状态机）；
12. **ADR-W12**：`kiana-memory` 代码引用 JIT 校验索引结构、28 天衰减归档格式与 Pending Memory 审批流；
13. **ADR-W13**：`cloud/kiana-worker` 443 纯出站 WebSocket 鉴权、重连幂等、镜像环境 Snapshot 存储与零数据出网合规边界；
14. **ADR-W14**：审计数仓与脱敏策略（`ContextRevision`、审批日志、`--log-prompt-usage` 的保留配额、红线脱敏与本地轮转）。

---

# 第 15 章 附录：37 Crates PM 体验评审全量闭环细则（389/389 追踪矩阵 · Sprint 0 清单 · 8 条发版红线）

> **本附录的目的**：解决大型总 PRD “宏观模块完整、底层微体验条目易滑脱”的通病。本章直接对接 [00-pm-summary.md](../../reports/crate-pm-audit/00-pm-summary.md) 与 `_pm_audit_index.json` 的全部 **37 Crates × 389 项 PM 体验评审条目**（`135 Must-Have + 123 Quick-Win + 94 Should-Have + 37 Nice-to-Have`），确保每一条 PM 评审发现都有明确的 PRD 归属、阶段排期与验收标准。

## 15.1 Code Review 修复线与 PM Review 体验线的协同边界

由于 `reports/crate-gap-audit/`（342 项工程缺陷）已在修复推进，特明确两条工作线的边界，避免重复造轮子或修完底层却依然不好用：

| 协同维度 | Code Review 修复线（已在修） | PM Review 体验闭环线（本 PRD 管辖） | 联调交汇点 |
|---|---|---|---|
| **核心关注** | 正确性、内存/并发安全、协议/状态机 Bug、原子落盘、沙箱漏洞、竞态与测试补齐 | 冷启动、信息架构、报错文案、等待反馈、审批心流、中文/CJK、终端/容器适配、开箱默认值与多端体验 | 同一 Crate PR 合并前须同步过 **15.2 的 8 条 CPO 发版红线** |
| **典型示例** | 修好 `kiana-sandbox` Landlock/bwrap 内核调用与路径穿越 Bug | 把沙箱拦截伪装 `exit 1` 改为结构化违规归因卡 + 一键提权重试 + 受管域名代理（`kiana-sandbox PM-01/02/05/06/07/08`） | `G0 (SEC-01..03)` 门禁共同验收 |
| **典型示例** | 修好 `kiana-session-core` 原子写入与写锁并发竞争 | 补齐跨会话全文检索、修 `/stats` 分支重复计费与 UTC 时区错天、留存清理默认保护命名会话（`kiana-session-core PM-01..07`） | `G0 (DUR-01..02)` + `G2` 共同验收 |
| **典型示例** | 修好 `kiana-durable` 事务重放一致性 | 默认开启 `fsync: true`、`read` 改 `Safe`、加崩溃恢复预演卡与 `stats/prune/compact` 磁盘治理（`kiana-durable PM-DUR-01..06`） | `G0 (DUR-03)` + `G3` 共同验收 |

## 15.2 8 条首席产品官（CPO）常设发版红线（强制并入 PR Review 与 CI）

任何阶段发版（含 Stage 0–Stage 3）必须同时通过以下 **8 条常设产品验收红线**：

1. **零移植露馅红线（Zero Porting Leakage）**：面向用户的任何报错、帮助、状态与日志中，**严禁**出现 `V8`、`Node.js`、`(node:PID)`、`TypeBox`、`undefined`、`Cannot read properties of`、`npx`、`undici`、`User-Agent: node`、`CARGO_MANIFEST_DIR`、内部文档路径（如 `docs/plans/.../WP21`）或未翻译 i18n key。
2. **「三段式人话报错」红线（Reason + Context + Next Action）**：所有面向用户或集成方的报错必须包含：① 白话原因（无裸 `E_*` 枚举或 `"fetch failed"`）；② 精准现场上下文（出错文件/字段/行列号/命中规则与来源层/退出码）；③ 至少一条可直接复制执行的下一步修复命令或近似拼写建议（`Did you mean ...?`）。
3. **300ms 等待必反馈与可取消红线（No Silent Hangs）**：任何可能超过 **300 ms** 的操作（429 重试、冷启检查、`rg`/`fd` 自动下载、Wasm 编译、LSP 索引、子代理运行、Daemon 上传、批量评测、自更新）必须在界面提供阶段文案、耗时/进度/倒计时及明确取消提示（如 `Esc to cancel`），禁止在底层库裸写 `eprintln!` 冲花 TUI 或 JSON 管道。
4. **绝不盲签与隐私默认 Opt-In 红线**：所有权限、项目信任、MCP、Hook、远控审批卡必须明示即将执行的真实命令/参数/URL/域名/落盘规则；遥测与内容上报默认关闭（向导高亮拒绝项）；导出分享默认提醒或执行密钥脱敏。
5. **未接线禁止露面红线（No Ghost Switches or Empty Shells）**：未完成端到端生产接线与默认体验验证的功能（如空壳 `/work` 子命令、0 覆盖的 `Fast Mode` 开关、无效 CLI 参数、不可执行的桌面自救按钮）**严禁**暴露在用户菜单或配置面中。
6. **中文 / CJK 与 i18n 一等公民红线**：所有命令解析、搜索分词、词级 Diff、Token 估算、记忆读写/Slug/截断、LoopGuard、硬件光标 IME 跟随与中英文文案，须在每次发版前 100% 通过中文专项回归套件。
7. **7 类真实开发环境冒烟矩阵红线**：发版前必须在以下 7 类真实环境跑通核心冒烟（审批确认、选字复制、剪贴板、OAuth 链接、基础命令）：① **Apple Terminal（非 CSI-u）**、② **`tmux` + SSH**、③ **Linux Wayland / Docker root 容器**、④ **原生 Windows / PowerShell**、⑤ **`NO_COLOR=1`**、⑥ **60 列窄分屏**、⑦ **企业 HTTPS 代理 + 自定义 CA**。
8. **全仓体验分牵引红线**：全仓 37 Crates 五维 PM 综合均分从 **5.26** → Stage 0/1 达 **≥ 6.8** → 完整体达 **≥ 8.2（0 个 Crate < 7.0）**。

## 15.3 Sprint 0（Week 1–2）最高 ROI 29 项闪电战打包清单

不动大型架构，在 2 周内集中清空 **1 项 S 级 Must-Have（`kiana-hooks PM-01`）+ 28 项体感最强 Quick-Win**，直接拉高第一分钟产品质感：

| 主题包 | 精准 PM 条目 ID 清单 | 明确落地动作 |
|---|---|---|
| **Pack 0.1 消灭“露馅”TS/Node 残影与 `stderr` 冲屏** | `kiana-tui TUI-PM-05` · `kiana-rpc-print PM-05` · `kiana-theme THEME-05` · `kiana-resources GAP-04` · `kiana-ai GAP-05/06` · `kiana-mcp MCP-PM-04` · `kiana-core PM-CORE-04/05` · `kiana-export EXP-06` · `kiana-durable PM-DUR-04` · `kiana-agent-core PM-09` · `kiana-sandbox PM-05` · `kiana-extensions GAP-05` · `kiana-session PM-05` · `kiana-coding-agent PM-07` · `kiana-telemetry PM-05` | ① 清零 `[paste #1undefined]`、`(node:PID)`、TypeBox `schema is false`、`Cannot read properties of null`、`npx` 帮助、`User-Agent: node`、`undici`、`CARGO_MANIFEST_DIR`、`"dropped thinking blocks=0"` 弹窗及全部底层库裸 `eprintln!`；② 统一 `KIANA_OFFLINE=false/0`、`KIANA_TELEMETRY=false` 布尔真值表；③ 人类时间改为相对/分秒格式，费用改为 4 位亚美分（`$0.0042`）。 |
| **Pack 0.2 核心交互“止痛针”与防误烧 Token** | `kiana-interactive PM-04/05/06/07` · `kiana-permissions PERM-06/07/08` · `kiana-coding-agent PM-05/06` · `kiana-session PM-04/06` · `kiana-ui-kit GAP-04/06/07` · `kiana-ext-api GAP-05` | ① 危险审批卡向所有视觉用户明示通用确认键，同步 `kiana-ext-api` 尊重 `dangerous: true`；② `Ctrl+C` 双击窗口扩至 1500ms 且首按即提示；③ 兼容 `/clear` `/exit` 别名并本地拦截未知斜杠命令不发 LLM；④ 失败乐观气泡自动撤销回填输入框，去假 `(重试)`；⑤ 支持 `--flag=value` 与管道 `stdin` + `-p` `\n\n` 分隔；⑥ 修复 `/plan 重构登录模块` 无空格报错、`/worktree`/`/ide` 无参默认查询、`/help` 瘦身可按 Enter 执行；⑦ 修复未绑键 `"•  to copy"`、倒计时 `-1s/0s`、`web_fetch` 审批漏印域名及 `workspace` 误伤 `RUST_BACKTRACE`/`rg "exec"`。 |
| **Pack 0.3 首批高危默认配置与静默暗坑修复** | **`kiana-hooks PM-01`（S 级 Must-Have）** & `PM-05` · `kiana-theme THEME-06/07` · `kiana-ui-kit GAP-05` · `kiana-tools PM-04/05/07` · `kiana-builtin-extensions PM-05/06/07` · `kiana-config PM-04/05/06` · `kiana-durable PM-DUR-05/06` · `kiana-export EXP-04/05` · `kiana-headless-protocol PM-04/05` · `kiana-evals PM-05` · `kiana-env-client PM-05` · `kiana-json KJ-PM-04` · `kiana-chord CHORD-PM-05/06` | ① Hook `matcher` 归一化大小写与工具别名、告警 HTTP Hook 忽略字段；② 浅色自定义主题继承 `light` 基座、修 `/theme` 光标旧色；③ 新版词级 Diff 补 CJK 分词正则；④ `edit` 补真实 `replaceAll` 去幽灵报错、`notebook` 分离图表/文本预算、`ENOENT` 加 `Did you mean?`；⑤ `/llama` 认 `HF_ENDPOINT` 与速率/ETA、`codemode` 折叠保留 `Script error:`、`kiana mcp -l` 去矛盾；⑥ `keybindings.json` 改坏不归零并保留 `strict.rs` 单键诊断；⑦ `durable` 默认 `fsync: true` + `read` 改 `Safe`；⑧ 导出用 `/name` 作标题/文件名并加代码块 Copy；⑨ 无头 allow 免填 `"updatedInput":{}`、修 27 个被污染 Schema description；⑩ 修 Linux SSH 超时盲跑 PowerShell 翻倍等 120s、统一处理 Windows UTF-8 BOM、修 `Frame::validate` 字段名与 RAII 退订句柄。 |

## 15.4 全量 37 Crates × 389 项 PM Review 逐 Crate 闭环细则与追踪矩阵

> 按架构层自底向上（L0 → L15）全量列出 **37 / 37 Crates**，每行明确列出该 Crate 的 **全部 Must-Have（共 135 项）**、**全部 Quick-Win（共 123 项）** 的具体产品细则，以及 **Should-Have（94 项）+ Nice-to-Have（37 项）** 的精准 ID 与排期归属（合计 **389 / 389 项 100% 闭环追踪**）。

### 基础层（L0 – L4，共 17 Crates）

| 层 | Crate（现分） | Must-Have 必闭环细则（含精确 ID） | Quick-Win 必闭环细则（含精确 ID） | Should-Have / Nice-to-Have 归属 | PRD 正文 & 阶段 |
|---|---|---|---|---|---|
| **L0** | `kiana-json`（5.4） | `KJ-PM-01` 配置/CLI JSON 报错带精确行列号、片段与脱敏分级（去 V8 单行文本）；`KJ-PM-02` LLM 畸形输出修复支持 Markdown 围栏/JSON5/Python 字面量并接入尾逗号修复主链；`KJ-PM-03` 补全原生 64 位整数解析/流式/Pretty 通路（防大 ID 被 JS 53 位精度静默篡改） | `KJ-PM-04` 统一零配置剥离 Windows UTF-8 BOM（`\u{FEFF}`）防隐形字符坑；`KJ-PM-05` 修复失败坐标映射回原文本、`partial::parse` 空输入暴露内层根因；`KJ-PM-06` `stringify_pretty` 支持 Tab、`repair()` 返回真实 `Option`、导出 `is_array_index`、防 `to_radix_string` 越界 panic | `KJ-PM-07`（JSONC 保注释写回）、`KJ-PM-08`（流式跳过与节流合并 `kiana-ai`）、`KJ-PM-09`（场景 Profile）→ Stage 2；`KJ-PM-10`（容错 JSONL 扫描+体积上限）→ Stage 3 | 第 4/11 章 · Stage 0+2 |
| **L0** | `kiana-sandbox`（5.4） | `PM-01` 受管域名代理打破全断网/全放开二元（内置 crates.io/npm/pypi/github 预设）；`PM-02` 违规归因 `classify_denial` + 单次一键提权重试闭环；`PM-03` 放行容器 root/用户态 `bwrap` 并透出探针 stderr；`PM-04` Landlock 补私有临时目录、最小 `/proc` 与 `$HOME` 兼容 | `PM-05` 清零库内 `eprintln!` 与矛盾降级文案；`PM-06` Seatbelt 符号链接报错带真实路径与下一步命令；`PM-07` `DEFAULT_ENV_ALLOWLIST` 补全 Windows 核心变量与企业代理/CA 变量；`PM-08` 人类可读 `summary` 与装完 `bwrap` 立即刷新缓存（不等 30s） | `PM-09`（Win `--no-sandbox` 保文件护栏 + WSL2 长脚本）、`PM-10`（`.git`/Worktree 兼容与 `from_env` 统一）→ Stage 1；`PM-11`（自包含 bwrap + 代理级密钥注入）→ Stage 3 | 第 8 章 · Stage 0+1+2 |
| **L0** | `kiana-env`（6.2） | `PM-01` 弱网/断网 30s 不强杀远端任务，支持断线保活与会话续传；`PM-02` 超 256 MiB Spill 截断保活而不反杀用户命令；`PM-03` 取消/超时提供 `SIGINT`/`SIGTERM` 优雅退出窗口；`PM-04` 远端协议接通持久化 `BashSession` 与非 PTY stdin | `PM-05` 高频报错（timeout/spawn/EBUSY/ENOTSUP）改人话与上下文；`PM-06` 30s 心跳超时/终止信号写明 `stderr` 归因；`PM-07` `skipped` 分离 stdout/stderr 统计且校验不完整 window/spill 配置；`PM-08` 远端二进制补 `--help`/`-V`/`doctor` | `PM-09`（PTY 默认 TERM/重放缓冲/大粘贴 EAGAIN）、`PM-10`（login shell 补 `nvm`/`cargo`/`conda` PATH）、`PM-11`（listFiles 截断说明与 watch 预算）→ Stage 3；`PM-12`（status/批量文件原语）→ Stage 3 | 第 9 章 · Stage 0+3 |
| **L1** | `kiana-tui`（6.0） | `TUI-PM-01` 维护 `softWrap` 位图与 `noSelect` 掩码，备用屏选字还原软折行剔除边框、纯色选区且支持运行期切原生选字；`TUI-PM-02` 补全 `tmux`/SSH/Wayland 剪贴板且不盲报 `Copied!`；`TUI-PM-03` 主屏超宽行安全截断不再 `panic!`、括号粘贴加超时逃生舱；`TUI-PM-04` 支持 `NO_COLOR`/16 色/`tmux` 防黑底、默认开启硬件光标修中文 IME、加载器支持减少动效 | `TUI-PM-05` 清除 `[paste #1undefined]`、SelectList 硬编码文案与 Input 点击偏 1 列；`TUI-PM-06` `CancellableLoader` 加 `(Esc to cancel)`、去搜索栏 `Unbound`、错键名警告；`TUI-PM-07` Markdown 表格右/居中对齐与统一模糊搜索 | `TUI-PM-08`（macOS/SSH 防撞键默认键位）、`TUI-PM-09`（粘贴折叠可预览展开与无括号粘贴保护）→ Stage 1；`TUI-PM-10`（OSC 99/777 多协议通知+极窄自适应）→ Stage 2 | 第 4/11 章 · Stage 0+1 |
| **L1** | `kiana-memory`（4.8） | `MEM-01` 推 `Balanced` 预设在可信工作区默认开启；`MEM-02` 兼容中文 `原因：`/`如何应用：` 全角冒号、Unicode/短哈希 Slug ID 与精准 CJK Token 估算；`MEM-03` 补齐 `remember/forget/search/clear` 自助闭环与手改宽容解析；`MEM-04` 对话流折叠展示本轮召回记忆并支持一键忽略/遗忘；`MEM-05` 全面接通 v2 文件/Git 状态锚点写入与 JIT 核验 | `MEM-06` 清除 Rust 调试痕与裸时间戳，给下一步操作；`MEM-07` `MEMORY.md` 改按活跃权重与时间排序（不再按字母序把中文顶出）并加类型徽标；`MEM-08` 取消代码片段全量 HTML 转义、写前脱敏给显式提示 | `MEM-09`（个人 vs 项目记忆隔离防污染 Git 跨 Worktree）、`MEM-10`（Pending 轻确认卡 + 手动 `/dream` + 轻量抽取模型）→ Stage 2；`MEM-11`（兼容 Claude Code memdir 迁移导入）→ Stage 3 | 第 6 章 · Stage 0+2 |
| **L1** | `kiana-mcp`（5.6） | `MCP-PM-01` 补齐遗留 `2024-11-05` HTTP+SSE 传输与自动降级；`MCP-PM-02` 补齐 Elicitation / Sampling / Tasks / 资源订阅 / 日志控制与补全；`MCP-PM-03` 加固 OAuth（非标错误自愈、RFC 7009 吊销、防写链毒化与合规重定向） | `MCP-PM-04` 去 Node/V8 报错与 `User-Agent: node`；`MCP-PM-05` 美化 OAuth 回调页（防缓存头、错误码非 200、候选端口池与 IPv6 容错）；`MCP-PM-06` `clientInfo` 设默认名、前置 URL 校验、去 JS `setTimeout` 溢出归 1ms 怪癖 | `MCP-PM-07`（stdio 保留退出码/stderr 与 CJK 截断不乱码 `U+FFFD`）、`MCP-PM-08`（404 会话过期透明自愈与 `npx`/`uvx` 冷启宽限超时）、`MCP-PM-09`（保留 `ResourceLink` 描述与 8MiB 截断引导）→ Stage 2；`MCP-PM-10`（SSH 手动回调与诊断快照）→ Stage 3 | 第 8/10 章 · Stage 0+2 |
| **L1** | `kiana-lsp`（4.4） | `GAP-01` 扩充主流语言预设、识别项目本地虚拟环境并解除上层默认禁发现短路；`GAP-02` 打通“编辑 → 诊断稳定等待 → 结构化回喂”与文件变更通知；`GAP-03` 补齐 `rename`、`codeAction`、`typeDefinition` 与安全 `WorkspaceEdit`；`GAP-04` 响应索引进度协议、自动重试 `-32801`、显启动态并放宽 10s 超时 | `GAP-05` 保留并展示语言服务器 `stderr` 与退出码；`GAP-06` 报错改人话 + 可复制安装命令，修重启文案矛盾；`GAP-07` 修复显式 `env` 丢失、补无扩展名/常见语言 ID 与 `disabled` 开关 | `GAP-08`（单服务重启/冷却恢复/依赖刷新）、`GAP-09`（多服务器扇出与按符号名定位）→ Stage 1–2；`GAP-10`（多子包 LSP 空闲自动回收与文档 LRU）→ Stage 3 | 第 6 章 · Stage 1 |
| **L1** | `kiana-codemode`（6.0） | `CM-01` Wasm 编译产物落盘缓存 + 预热状态反馈，冷编译严禁倒扣脚本 `timeout_ms`；`CM-02` 增加执行前静态工具意图扫描与执行中流式调用钩子；`CM-03` >32 并发工具调用改为内部队列限流而非直接硬熔断杀脚本 | `CM-04` 超时/OOM/微任务报错标明“卡在哪次调用 + 怎么改”；`CM-05` 移除 L1 prelude 虚构 `searchTools` 与 Node 文案；`CM-06` 兜底模型代码围栏、`Set`/`Map`/漏 `await` 变 `{}` 与未捕获 rejection；`CM-07` 暴露清晰 Rust 配置限额、内建全局 TS 声明与无参签名修复 | `CM-08`（输出超限优雅首尾截断且保留 `store()` 状态）、`CM-09`（大 Schema 渐进精简与 CJK/连字符工具名去冲突）→ Stage 2；`CM-10`（渐进 `yield` / 受控 `sleep` / `asSettled`）→ Stage 3 | 第 7 章 · Stage 0+2 |
| **L1** | `kiana-headless-protocol`（5.0） | `PM-01` 提供 CLI 静态导出版本化 JSON Schema 与 TS 类型；`PM-02` 对齐 `StreamEvent` 与真实运行时 10+ 缺失事件并接线 `initialize`/取消帧防握手卡死；`PM-03` `ResultObject` 补结构化错误原因与耗时，拆分语义化 CI 退出码 | `PM-04` 清理 27 个事件变体被 `EventContext` 覆盖的 Schema 描述并补齐中英一致文档；`PM-05` 外部审批 `allow` 免强传空 `"updatedInput":{}`；`PM-06` 协议报错精确定位字段且脱敏截断原始行；`PM-07` `JsonlLineReader` 显式报错而非静默丢超限帧，支持协商帧上限 | `PM-08`（统一 `camelCase`/`snake_case` 契约）、`PM-09`（`--json-schema` 放开顶层数组并预检）、`PM-10`（流式多模态 + `query_id` 串联 + `tool_use_id` 拒绝归因）→ Stage 2–3；`PM-11`（长驻会话动态切模型/权限/降噪预设）→ Stage 3 | 第 9/10 章 · Stage 0+2+3 |
| **L1** | `kiana-telemetry`（5.0） | `PM-01` 隐私档位自查视图明确“此刻发什么、发给谁”；`PM-02` 修复 Langfuse/Jaeger OTLP 401/404（Header URL 解码、按配发信号、修 gRPC 校验）并加 `telemetry test` 预检；`PM-03` 升级 `render_trace` 为人类可读耗时/成本瓶颈摘要 | `PM-04` OTLP 报错告知非法值/来源/合法枚举并保留服务端报错正文；`PM-05` 统一 `KIANA_TELEMETRY=false` / `KIANA_OFFLINE=0` / `CAPTURE=1` 布尔真值表；`PM-06` 修复路径脱敏正则吞斜杠命令与 `last_export_error` 恢复不清零 | `PM-07`（`OTEL_RESOURCE_ATTRIBUTES`、Span 费用属性、gzip）、`PM-08`（接线 `Sampler`、缩短联调 Flush、mTLS）、`PM-09`（清理根导出过时 API）→ Stage 3；`PM-10`（本地离线 OTLP JSONL / Chrome Trace 导出）→ Stage 3 | 第 10 章 · Stage 0+3 |
| **L2** | `kiana-ai`（5.4） | `GAP-01` 补全目录 `Fast Mode`/`Verbosity` 真实标记与 Anthropic 6× 费率核算；`GAP-02` 透传 `RetryScheduled` 展示 429/5xx 实时倒计时；`GAP-03` 拆解 `HttpError` 终结 `"fetch failed"`；`GAP-04` 自定义 OpenAI-compatible 端点改用保守最大公约数默认参数防首句 400 | `GAP-05` 清除 `npx` 错文档、禁止密钥明文回显、修 `auth.json` V8 报错；`GAP-06` 删除 `text_verbosity.rs` 裸写 `stderr`；`GAP-07` 兼容 `GOOGLE_API_KEY` 别名与 Windows GCP ADC 路径 | `GAP-08`（9 套 OAuth 统一 SSH 自动感知/端口池/超时）、`GAP-09`（修复 Thinking 静默升档与 `xhigh` 预算塌陷）、`GAP-10`（校准中文 Token 估算）→ Stage 1；`GAP-11`（网关 `preflight` 与 ETag 热更新）→ Stage 3 | 第 6/10 章 · Stage 0+1 |
| **L2** | `kiana-chord`（5.4） | `CHORD-PM-01` Schema 校验报错内联允许值与修复建议，防 `additionalProperties` 挤占配额；`CHORD-PM-02` 跨链路 `WireError` 保真 `ChordError.details` 与错误链；`CHORD-PM-03` 慢消费者降级引入字节预算与可见背压信号；`CHORD-PM-04` 净化 Rust 开发者 API（消除 `~kind` 隐形陷阱与空壳噪音） | `CHORD-PM-05` 修复 `Frame::validate` 字段误报并补检 `resync.m`；`CHORD-PM-06` 订阅句柄支持 RAII 自动退订并修复首次回调持锁自死锁；`CHORD-PM-07` 契约/绑定/SQLite 迁移报错补明细与修复建议 | `CHORD-PM-08`（结构化 key diff 避免 Rust JSON 数组退化整段 Splice）、`CHORD-PM-09`（`OutputBuffer` 完整剥离 CSI 序列避免留 `[31m` 并支持 Head+Tail 保留）→ Stage 2–3；`CHORD-PM-10`（`with_timeout`/帧单行日志）→ Stage 3 | 第 5/9 章 · Stage 0+2+3 |
| **L2** | `kiana-sdk`（4.8） | `SDK-PM-01` 细分 `SdkError`（安装/鉴权/权限/预算）并在 `connect()` 立即暴露启动崩溃；`SDK-PM-02` 发布官方 TypeScript 与 Python SDK 封装；`SDK-PM-03` 补齐自定义工具、多模态输入、按轮结构化泛型输出与 `session_id` 查询 | `SDK-PM-04` 消除 `TextDelta`/`MessageUpdate` 暗坑，提供 `text_delta()` / `futures::Stream` / 一键 `prompt()`；`SDK-PM-05` `KianaOptions` 补 Builder/Clone/Debug 与闭包权限回调；`SDK-PM-06` 补 `--yes`/`--approve` 开关且不吞 stderr 告警；`SDK-PM-07` Drop 超时 Query 主动中断子进程且 `close()` 超时可配 | `SDK-PM-08`（分离纯云端远控契约理清 Crate 文档边界）、`SDK-PM-09`（启动前参数冲突校验与轮次工具聚合视图）→ Stage 3；`SDK-PM-10`（官方 Mock/Replay 测试替身）→ Stage 3 | 第 10 章 · Stage 2+3 |
| **L3** | `kiana-agent-core`（5.8） | `PM-01` 真即时 Steering（批次内协作式检查 + 流式中断响应）；`PM-02` `TurnCapped`/`TimeCapped` 同样享受无工具 Final Turn 体面总结并写明停因；`PM-03` 向 UI 透出预算预警、成本未知与 LoopGuard 事件并消除双重 `agent_end`；`PM-04` 按连续只读/无冲突分区并行，消除审批假转圈并设并发上限；`PM-05` 细化 `ContextReport` 归因不把残差全甩 `prompt:overhead` | `PM-06` 定制 LoopGuard 脱困文案、按 Unicode 字符窗口修复中文误报；`PM-07` 未知工具给 `Did you mean?` 纠错建议；`PM-08` `BudgetWarning` 用人性化时长与剩余量、消除百分比矛盾；`PM-09` 替换为 Rust 版 README 并去 JS/V8 文案 | `PM-10`（`abort` 后清理半截 ToolCall 支持一键 `continue_()`）、`PM-11`（防流永久挂起、RAII Subscription、Builder）→ Stage 1–2；`PM-12`（手工压缩过程进度回调）→ Stage 2 | 第 5/7 章 · Stage 0+1 |
| **L3** | `kiana-durable`（5.6） | `PM-DUR-01` 崩溃重启展示“跳过 / 安全重跑 / 需人工对账”恢复预演摘要卡；`PM-DUR-02` 本地存储补 `stats`/`prune`/`compact` 磁盘治理与单行损坏抢救；`PM-DUR-03` 补齐运行期暂停、终态查询、阶段停留耗时与轨迹观测 | `PM-DUR-04` 清理 JS/TS 风格报错；`PM-DUR-05` `read` 等只读工具默认 `ReplayPolicy::Safe`；`PM-DUR-06` `JsonlStorageOptions` 默认 `fsync: true` | `PM-DUR-07`（降低自定义任务初始化样板并同步示例）、`PM-DUR-08`（无人值守默认超时护栏与静默卡死探测）、`PM-DUR-09`（`TaskGraphNode` 补人类可读标签/耗时/重启次数）→ Stage 2–3；`PM-DUR-10`（离线重放验证与脱敏诊断包）→ Stage 3 | 第 5 章 · Stage 0+2+3 |
| **L4** | `kiana-core`（5.4） | `PM-CORE-01` 统一企业自定义 CA / mTLS / 代理环境变量并确保默认与重定向客户端 100% 透传；`PM-CORE-02` `rg`/`fd` 自动下载加进度反馈、镜像配置与可复制手动安装命令（不再 120s 静默）；`PM-CORE-03` 统一 `artifact://` 与 `/tmp` 大输出落盘并提供按行/UTF-8 安全回读分页 | `PM-CORE-04` 支持 `socks5h://`、代理不通不甩锅目标域名、去除 `undici`/`(browser)` UA；`PM-CORE-05` 统一 `KIANA_OFFLINE` 布尔语义；`PM-CORE-06` 修复 `/release-notes` 最新版置顶且不被旧本地 CHANGELOG 吞掉 | `PM-CORE-07`（WSL/SSH/tmux 浏览器与诚实剪贴板）、`PM-CORE-08`（原生 Rust 安装方式识别与升级指引去 npm 旧包名）、`PM-CORE-09`（整理公开契约去私有复制）→ Stage 1–2；`PM-CORE-10`（`Retry-After` 与底层网络探针）→ Stage 3 | 第 4/10 章 · Stage 0+1 |
| **L4** | `kiana-env-client`（3.2） | `PM-01` 上线正式 `kiana ssh` CLI 入口、文档与随包分发 `kiana-env` 二进制；`PM-02` 兼容 `~/.ssh/known_hosts`、指纹确认交互并保留错误类型；`PM-03` 支持 `ControlMaster`、跳板机、2FA 交互认证与 SSH Agent 转发；`PM-04` 支持 `kiana docker` / Podman / DevContainer 一键接入 | `PM-05` 修复 Linux 超时/鉴权失败回退跑 PowerShell 致翻倍等 120s；`PM-06` 清除 `spawn ssh ENOENT`/`timeout:undefined` Node 机器码；`PM-07` 上传 Daemon 显示阶段/字节进度条并支持 `Ctrl-C` 取消 | `PM-08`（断线状态订阅与保活续传）、`PM-09`（支持 `user@host:port`、`login_shell` 默认开启、统一 `~` 解析）→ Stage 3；`PM-10`（`kiana ssh doctor` 与远端身份铭牌）→ Stage 3 | 第 9 章 · Stage 0+3 |

### 策略、扩展、工具、会话与入口层（L5 – L15，共 20 Crates）

| 层 | Crate（现分） | Must-Have 必闭环细则（含精确 ID） | Quick-Win 必闭环细则（含精确 ID） | Should-Have / Nice-to-Have 归属 | PRD 正文 & 阶段 |
|---|---|---|---|---|---|
| **L5** | `kiana-permissions`（5.6） | `PERM-01` 统一持久化判定消灭「总是允许」死循环，选项明示将写入的精确规则；`PERM-02` 按严→宽重排模式且修复 `Shift+Tab` 吞掉默认 `workspace`；`PERM-03` 扩充 `read-only` 白名单（含 PowerShell）并修正含 `/` 字符串误判越界；`PERM-04` 拒绝/询问报错附命中规则、来源层与下一步放行命令；`PERM-05` 上线 `kiana permissions check` 干跑与死规则体检 | `PERM-06` 修复 `web_fetch` 审批漏印域名、过时尾注与 `write writes` 病句；`PERM-07` 危险审批卡向视觉用户明示确认键并统一中英文；`PERM-08` `workspace` 默认放行 `RUST_BACKTRACE=1` 等开发环境变量与引号内 `eval`/`exec` | `PERM-09`（统一四套规则语法并透出 `/permissions` 录入诊断）、`PERM-10`（会话级临时批准可查/单条撤销 + 审批拒绝附带纠偏反馈）→ Stage 1；`PERM-11`（`proceed-in-sandbox` + 可选 `auto_review` 分类器）→ Stage 1–2 | 第 8 章 · Stage 0+1 |
| **L5** | `kiana-session-core`（6.2） | `PM-01` 引入轻量元数据索引与跨会话全文检索（按标签/书签/片段直达）；`PM-02` 修正 `/stats` 对 Fork/分支重复计费并增加 Prompt Cache 省钱归因；`PM-03` 跨终端多开锁冲突给出占锁者与只读逃生引导，持久化分支指针消除静默 adopt 劫持 | `PM-04` 会话损坏/锁冲突/目录失效改人话 + 可复制修复命令；`PM-05` `doctor`/`repair` 补干跑损益预览并去 Rust Debug 枚举泄露；`PM-06` `/stats` 按本地时区切天并显示损坏文件具体路径与标题；`PM-07` 留存清理默认保护已命名会话、预览显标题并补 `.trash` 管理 | `PM-08`（人工标题 vs 自动标题隔离 + 标签/置顶/归档模型）、`PM-09`（多分支头摘要/分叉对比 API + 核心层 Markdown 导出）→ Stage 2；`PM-10`（高消费热点会话榜 + 跨会话提示词历史）→ Stage 3 | 第 4/5/10 章 · Stage 0+2 |
| **L6** | `kiana-compaction`（5.6） | `PM-01` 接线 `ptl.rs` 剥头重试与溢出本地降级彻底终结满窗 400 死锁；`PM-02` 将用户批准 Plan 与 Skills 移出 `trust="untrusted"` 并将恢复预算由 5k chars 修正为 5k tokens；`PM-03` 三段摘要模板单列用户纠偏与验证状态、修复 Split-turn 错套模板与僵尸 Active；`PM-04` 状态栏提前预告“距自动压缩剩余 X%”并按窗口自适应阈值 | `PM-05` 压缩/溢出报错去底层术语配可复制自救命令；`PM-06` 摘要 Prompt 首尾加“严禁调工具”强护栏并修复 `max_user_lines` 死配置；`PM-07` 文件追踪补认 `file_path`/`patch` 工具并消除绝对路径重复平铺 | `PM-08`（校准中文 Token 估算）、`PM-09`（压后展示收益/耗时/恢复清单且不粗暴清屏）、`PM-10`（分支摘要保关键结论失败不卡死 + `/compact <focus>` 引导与局部压缩）→ Stage 1；`PM-11`（允许缓存复用与后台预压缩）→ Stage 3 | 第 6 章 · Stage 0+1 |
| **L6** | `kiana-config`（5.8） | `PM-01` 上线 `kiana inspect` / `kiana config explain` 实现 11 层逐键覆盖链与被锁原因溯源；`PM-02` 项目信任弹窗明示具体 Hooks/MCP/扩展清单并禁一键永久信任 `$HOME`/`/tmp`；`PM-03` 修复 macOS 钥匙串 >2KB 写入硬失败、切模式丢登录态、除裸 `eprintln!` 并补过期提前刷新 | `PM-04` 修正指向不存在本地文档的登录引导，给可复制环境变量与命令；`PM-05` 保留 `strict.rs` 已算出的精确单键类型/范围/示例并统一语种；`PM-06` `keybindings.json` 语法/大小写出错时不归零冲掉既有有效快捷键 | `PM-07`（为 238 个嵌套 Schema 字段补齐描述、自动写 `$schema`、支持 JSONC）、`PM-08`（热重载真假成功反馈 + 标注“需重启生效” + 补监听键位/模型/MDM）、`PM-09`（键位模板脚手架与上下文分组防冲突）→ Stage 1–2；`PM-10`（未知 profile 拼写提示 + `config diff`）→ Stage 3 | 第 3/8 章 · Stage 0+1+2 |
| **L6** | `kiana-hooks`（5.0） | **`PM-01`（S）** `matcher` 归一化大小写与工具别名立刻修通官方首例与 Claude Code 配置；`PM-02` 消除项目 Hook 盲签、上线 `/hooks` 交互审批面板且不让 `statusMessage` 遮蔽真实命令；`PM-03` 补齐 JSON Schema、配置校验、`kiana hooks test` 干跑与脚手架；`PM-04` Hook 阻塞归因、执行期进度反馈与 256 条审计日志可见入口 | `PM-05` HTTP Hook 明确校验并支持/告警 `if`/`once`/`statusMessage`/`async` 字段；`PM-06` 诊断与报错改人话 + 拼写纠错 + 可复制命令；`PM-07` Prompt Hook 默认路由轻量模型并对客套话容错提取 JSON；`PM-08` 统一两份矛盾官方 Hook 文档与 CLI 引导链接 | `PM-09`（Command Hook 跨平台 Shell 检测、并发非阻塞与 64KB 优雅保留）、`PM-10`（安全类默认 Fail-Closed、`onFailure: block`、单 Hook 启停与 `/reload` 热重载）→ Stage 2；`PM-11`（`touched_files` 多工具 `if` + `type: agent` 验收 Hook）→ Stage 3 | 第 8/10 章 · Stage 0+2 |
| **L7** | `kiana-desktop-core`（5.2） | `PM-01` 接通全部 `SuggestedAction` 真实自救动作、补齐 27/30 错误码友好引导、修正版本不匹配误报 `TokenInvalid`；`PM-02` 远控 Mesh/访客写审批提供待审队列透明视图、可读会话名与配对倒计时；`PM-03` 落地桌面应用内更新完整生命周期（检查/日志/进度/稍后重启/Win 锁文件安全切换）；`PM-04` `DesktopStateV1` 支持多屏防跑偏、最大化态且配置损坏自动备份不永久锁死保存 | `PM-05` 修复 4 处状态错配（取消报 `E_INVALID`、最新报 `Downgrade`、未开远控报并发 0、超长帧谎称离线）；`PM-06` 延长 Sidecar 自动重连指数退避并在健康后重置计数（告别合盖 3 次永久假死）；`PM-07` 修复超长崩溃行消失、中文标点被吞与企业代理账密漏脱敏 | `PM-08`（深链冷启动排队与过期温和降级）、`PM-09`（`EVENT_QUEUE=64` 背压削峰且单请求取消不强杀 Sidecar）、`PM-10`（一键脱敏诊断包与关窗后台保活）→ Stage 2；`PM-11`（托盘角标状态投影与深链反向生成）→ Stage 3 | 第 9 章 · Stage 0+2 |
| **L7** | `kiana-theme`（5.2） | `THEME-01` 补齐 YAML/TOML/SQL/Markdown/CSS/Dockerfile/TSX 真实语法高亮；`THEME-02` 全面尊重 `NO_COLOR=1` 与 16 色/`tmux` 256 色体面降级；`THEME-03` 内置扩展至 8–10 套热门主题并新增红绿色盲友好（Daltonized）与高对比度主题；`THEME-04` 校准内置 `light` 主题全部核心面板与搜索命中达 WCAG AA ≥ 4.5:1 | `THEME-05` 清除自定义主题 TypeBox/V8 报错，精准指出错写 token；`THEME-06` 浅色自定义部分主题继承 `light` 基座并导出本地 Schema；`THEME-07` 修复 `/theme` 预览光标残留旧色、补回 `(current)` 标记、合理排序与快捷键提示 | `THEME-08`（`/theme` 实时模糊搜索、light/dark 配对与全元素宽预览）、`THEME-09`（修 `--theme`/异名文件热重载监听与写错提示）、`THEME-10`（支持 `rgb()`/`hsl()`/`ansi:` 且 `export` 单字段错不清空整段）→ Stage 1–2；`THEME-11`（`/theme fork` 固化 system 主题）→ Stage 3 | 第 4/11 章 · Stage 0+1 |
| **L8** | `kiana-ext-api`（4.8） | `GAP-01` 发布官方 `.d.ts` 类型声明包、品牌导入路径 `@kiana/ext` 与扩展开发手册；`GAP-02` 开放 Work 生命周期事件与只读视图；`GAP-03` 提供开箱即用持久化 KV 存储 API；`GAP-04` 对齐高阶交互 UI 契约并补密码掩码、富选项描述与取消态区分 | `GAP-05` 默认审批卡尊重 `dangerous: true`（不聚焦 Allow once）且单作用域不多弹窗；`GAP-06` 报错改人话、不把超时混报“用户拒绝”；`GAP-07` 统一 `timeout` 单位（ms）并为 20 字段 `ToolDefinition` 提供最小 Builder | `GAP-08`（收拢 189 扁平根导出、清晰划分 API/Ctx 并减缓 Rust `!Send` 桥接成本）、`GAP-09`（未知事件显式告警、注册失败返 Result 不 panic、补生命周期清理回调与托管定时器）、`GAP-10`（跨 Desktop/Web/RPC 声明式卡片视图与 `spinner_frame`）→ Stage 2–3；`GAP-11`（`ExtensionManifest` + 官方测试替身）→ Stage 3 | 第 8/10 章 · Stage 0+2+3 |
| **L8** | `kiana-ui-kit`（5.2） | `GAP-01` `edit` 接入新版 Diff 并默认开启语法与词级高亮（柔和底色替代刺眼反显）；`GAP-02` 上线宽屏 Side-by-Side `DiffView`、按可视行准确分页（非 ANSI 字节）与二进制文件上下文；`GAP-03` `AuthUrlComponent` 探测终端 OSC 8 能力并完善 SSH 降级与复制状态回落 | `GAP-04` 消除未绑键残留 `"•  to copy"` 并统一全站快捷键提示条视觉层级；`GAP-05` 新版词级 Diff 补 CJK 分词正则（终结中文整句反显）并修跨行语法与可配 Tab 宽；`GAP-06` 倒计时防 `0s/-1s`、补分秒格式与暂停；`GAP-07` 修复 `VisualLinePreview` 窄屏吞键、`DynamicBorder` 极窄溢出与 Logo 尊重 `NO_COLOR` | `GAP-08`（`BorderedLoader` 可动态改阶段文案、显耗时、防连按 Esc 重复 `on_abort`）、`GAP-09`（解除硬编码英文并给未初始化主题提供体面降级不 panic）→ Stage 1；`GAP-10`（Diff 纯净复制防前缀污染与文件路径跳转）→ Stage 2 | 第 4/11 章 · Stage 0+1 |
| **L9** | `kiana-export`（5.0） | `EXP-01` 新增 Markdown（完整版/纯净对话版）与 `--copy` 剪贴板直出；`EXP-02` 内置默认密钥脱敏（`--redact`）与 `--branch-only` 默认防全分支/System Prompt 泄密；`EXP-03` 完整渲染 Work、Subagent 子会话、精确 Usage 账单与全部常用工具卡片 | `EXP-04` 网页标题与默认文件名优先使用 `/name` 会话名（告别裸 UUID）；`EXP-05` 查看器补代码块一键 Copy、思考默认可单点折叠、修 `Esc` 与图片弹窗空壳；`EXP-06` 去 Node/V8 报错、自动建父目录、允许内存会话导出 HTML；`EXP-07` 导出后给可点击绝对路径、防静默覆盖旧文件并补搜索空态反馈 | `EXP-08`（导出页支持明暗切换、移动端适配与打印 PDF 优化）、`EXP-09`（搜索覆盖工具参数/思考内容与折叠块自动展开）→ Stage 2；`EXP-10`（会话执行总览卡片与超大文件流式导出）→ Stage 3 | 第 10 章 · Stage 0+2 |
| **L9** | `kiana-tools`（5.8） | `PM-01` `bash` 补齐后台进程管理（`run_in_background`/`bash_output`/`bash_stop`）与交互式 PTY；`PM-02` `read` 流式 `offset/limit` 窗口突破 256KB 锁死，接线 `ReadTextSettings` 默认开行号；`PM-03` 解除 `lsp.rs` 默认禁发现短路，打通编辑后诊断闭环与符号重命名 | `PM-04` `edit` 补真实 `replaceAll` 去幽灵功能报错、`read` 开行号保续读脚注；`PM-05` Jupyter Notebook 分离图表与文本字符预算防误杀；`PM-06` 升级 `lsp`/`notebook_edit`/`apply_patch`/`edit` 终端渲染卡片（可展开+配色+不刷屏）；`PM-07` 去 Node 底层路径堆栈味，ENOENT 给 `Did you mean?` | `PM-08`（消除 `bash` 双重截断冲突并补命令意图摘要）、`PM-09`（`grep` 补多输出模式/跨行/分页，且 `--hidden` 默认排除 `.git`）、`PM-10`（PDF 为非视觉模型提供文本降级）→ Stage 1–2；`PM-11`（文件级 `undo_edit` 与写前轻量快照）→ Stage 2 | 第 6/7 章 · Stage 0+1 |
| **L10** | `kiana-extensions`（5.2） | `GAP-01` 接入 SourceMap 还原 TS 原始行号、清除 `?v=` 缓存键、保留命令/工具/快捷键调用栈；`GAP-02` `/reload` 真实接线 `ExtensionHost::reload()`（含多文件子模块与失败回滚）；`GAP-03` 提供扩展权限边界可见性与 `/extensions` 交互管理面板；`GAP-04` 扩展卡死/异步悬空/后台抛错时保护主界面不假死，给崩溃归因与一键禁用指引 | `GAP-05` 清除加载失败泄露编译机 `CARGO_MANIFEST_DIR` 并保留真实读文件/解析原因；`GAP-06` 统一注册校验防 Rust `panic!`，透出 `package.json`/`.tsx`/`.mjs` 告警；`GAP-07` 同名命令冲突明确报错/提示归属而非静默改名 `:1/:2` | `GAP-08`（拦截 `console.log` 入扩展专属日志缓冲不冲花 TUI）、`GAP-09`（`init`/`check` 脚手架与生产态 `tsconfig.json` `paths` 解析）、`GAP-10`（空闲态驱动后台定时器/监听与 `SettingsList` 异步子菜单）→ Stage 2–3；`GAP-11`（慢扩展耗时警示与 `--watch` 保存热重载）→ Stage 3 | 第 10 章 · Stage 0+2+3 |
| **L11** | `kiana-builtin-extensions`（5.6） | `PM-01` 推出统一 Local Models 自动发现层，一等支持 Ollama (`:11434`)、LM Studio (`:1234`)、vLLM 与单模型 `llama-server`；`PM-02` 补齐 `/mcp` 工具详情钻取、单工具启停、准确计数与 Rejected 恢复；`PM-03` 项目级 MCP 审批卡明示真实 `command`/`args`/URL 消灭盲签；`PM-04` `tool_search` 支持 Unicode + CJK 2-gram、`select:` 直选、连接中提示与 TUI 渲染 | `PM-05` 修复 `kiana mcp -l` 废弃警告与 `remove` 矛盾，空态引导 `kiana mcp add`；`PM-06` `codemode` 折叠视图保留真实 `Script error:` 与「副作用未回滚」警告并显排队提示；`PM-07` `/llama` 尊重 `HF_ENDPOINT`、进度条显示速度/ETA、窄屏保百分比并展示大小/量化元数据 | `PM-08`（`/llama` 下载完引导加载与切模型、补搜索推荐）、`PM-09`（补 `add-json` / 桌面端导入 / CLI 过滤 / `/mcp reload` / Prompt 参数补全）→ Stage 2；`PM-10`（`codemode`/MCP 沙箱信任徽章与上下文开销对比）→ Stage 3 | 第 7/8/10 章 · Stage 0+2 |
| **L11** | `kiana-resources`（5.8） | `GAP-01` 实现 Skill `$name` 命名参数替换与 `/skill:` 引号参数解析；`GAP-02` 上线 `/instructions` 依赖树诊断视图、断链 `@import` 报错与 `.kiana/rules/*.md` 四态路径条件规则；`GAP-03` 修正 Skill 提示不再诱导模型用 `read` 绕过 `skill` 工具、透传 `argument-hint` 并妥善处理同名冲突 | `GAP-04` 清除 V8/Node/MCP 底层行话与过期文案；`GAP-05` `kiana remove` 补跨 Scope（`--local`）纠错、`kiana list` 不把配置错误伪装“未安装包”；`GAP-06` Skill Frontmatter 宽容未引号冒号、警示缺 `description` 并清扫 `init.md` | `GAP-07`（统一 `/init`/`/review`/`/security-review` 模板与覆写机制）、`GAP-08`（包管理展示能力清单/版本变更/超时取消）、`GAP-09`（`/bug` 上传前载荷清单预览与全量密钥/路径脱敏）→ Stage 2；`GAP-10`（内置 `/skillify` 等高频 Bundled Skills + 指令热更新 Diff）→ Stage 2–3 | 第 6 章 · Stage 0+1+2 |
| **L12** | `kiana-session`（5.2） | `PM-01` 简单任务隐形托管、`/work create` 自动聚焦、收敛高频 `/work` 命令并彻底清除 10 个“未接入”空壳；`PM-02` Subagent 按角色免除只读验收标准、桥接审批、实时推送 Lakeview 进度与 Token 并修复 `task_resume` 吞结果；`PM-03` Plan Mode 审批补齐“带意见退回”与“清空上下文执行”并消除 10 分钟超时死锁 | `PM-04` 修复 `/plan 重构登录模块` 无空格中文报错；`PM-05` 清除面板 13 位毫秒时间戳与 `"dropped thinking blocks=0"` 调试弹窗；`PM-06` `/worktree`/`/ide` 等高频命令补无参默认态，`/cost` 亚美分保留 4 位（`$0.0042`） | `PM-07`（交互模式默认开启后台任务并对齐 Schema）、`PM-08`（429/503 自动回退标明作用域与 Fast Mode 冷却提示）、`PM-09`（打磨 `/commit`/`/pr`/`/review`/`/worktree` 意图与门控明细）、`PM-10`（重启恢复摘要卡与重放确认）→ Stage 1–2；`PM-11`（`Ctrl+B` 前台子代理一键转后台）→ Stage 3 | 第 4/5/7 章 · Stage 0+1+2 |
| **L13** | `kiana-interactive`（5.8） | `PM-01` 危险审批卡明示全终端通用 `Ctrl+Y`/安全确认键消灭非 CSI-u 死锁，全审批流支持 `Tab` 带意见拒回；`PM-02` 首次向导内置当场登录/粘 Key/本地探测、模型模糊搜索、可回退且默认不开启遥测；`PM-03` `WorkbenchOverlay` 改为面向用户的自然语言与可交互面板（光标选中、详情展开、审批栏 `a/d` 就地处理，清零 `WP21` 术语） | `PM-04` 首按 `Ctrl+C` 即时提示且双击窗口扩至 1500ms；`PM-05` 本地拦截未知斜杠命令并支持 `/clear`/`/exit` 别名防烧 Token；`PM-06` 失败乐观气泡自动撤销回填输入框、清假 `(重试)`；`PM-07` `/help` 瘦身突出核心快捷键、删死路径并支持按 Enter 直接执行 | `PM-08`（统一全界面与桌面通知中英文 i18n）、`PM-09`（新增 `Ctrl+R` 模糊历史搜索、跨会话草稿持久化与内置 Vim 模式）、`PM-10`（`/rewind` 回退前展示文件变更预览与人类相对时间）→ Stage 1–2；`PM-11`（动态分阶段状态栏 + 实时 Token 反馈）→ Stage 2 | 第 4/8 章 · Stage 0+1+2 |
| **L13** | `kiana-rpc-print`（4.8） | `PM-01` 落地标准 ACP v1/v2 并收敛 4 套割裂私有协议；`PM-02` `kiana --serve` 接通活控制面、配对码支持续期、统一凭据并修复本地 Web 前端 403 CORS；`PM-03` Mesh 远控（`kiana connect`）补全运行态实时反馈、真实执行/E2EE 参数与自洽帮助；`PM-04` Print 模式长任务 stderr 进度可见、预算耗尽报用量与修复参数、JSON 模式不把 `/help` 发给 LLM | `PM-05` 彻底移除伪造 `(node:PID)` 警告与 V8 TypeError；`PM-06` V3/HTTP 错误附可读 `message` 且 Origin 拒绝不再误报 Token 无效；`PM-07` SSE 加防反代缓冲头（`X-Accel-Buffering: no`）、尊重 `Last-Event-ID`、去 50ms 轮询抖动、`-o` 补 POSIX 尾换行 | `PM-08`（多客户端同会话展示操作来源、背压告警与事件 Gap 通知）、`PM-09`（降低 `RpcClient` 集成门槛、解绑硬超时并补审批响应接口）→ Stage 2–3；`PM-10`（`--help` 补 `connect` 与复制即用范例）→ Stage 2 | 第 9 章 · Stage 0+2+3 |
| **L14** | `kiana-coding-agent`（5.8） | `PM-01` `--help` 静态 <10ms 快路径，交互首屏剥离同步 `doctor` 与 3s 网络检查异步后台运行；`PM-02` 零配置首次向导闭环 + 无头缺 Key 报错给 `kiana auth login` 与环境变量（不教敲 `/login`）；`PM-03` `web_fetch` 接线真实抽取模型取消 200 字腰斩、`web_search` 给配置引导；`PM-04` Cron 正式暴露 `/schedule` CLI/工具入口、修复 `grace_minutes` 消除 96.7% 静默 Missed 与 stderr 花屏 | `PM-05` 全量支持 `--flag=value` 且末尾缺值报准确缺失提示；`PM-06` 管道 `stdin` 与 `-p` 加 `\n\n` 分隔、`@image` 恢复智能自动缩放；`PM-07` 统一 CLI 文案语种、`kiana config --help` 展示全 8 子命令、修 `doctor` Summary 错位与鉴权误报 | `PM-08`（重构 256 行扁平 `--help` 为分层分组帮助）、`PM-09`（修正 IDE 联动文案矛盾并支持多窗口精准选连）、`PM-10`（自更新 512MB 显示进度条、`--ephemeral` 保持完整流式与工具）→ Stage 1–2；`PM-11`（Shell 自动补全 + 格式化 `kiana stats` + `--serve` 即用接入提示）→ Stage 2 | 第 4/7/10 章 · Stage 0+1 |
| **L15** | `kiana-host`（4.4） | `HOST-PM-01` 移除硬编码 `KIANA_OFFLINE=1` 与 `no_extensions=true`，注入完整 MCP/CodeMode/Local/扩展能力；`HOST-PM-02` 暴露标准 ACP v1/v2 服务端接入 Zed/JetBrains/Neovim；`HOST-PM-03` 解除单进程锁死单目录限制，支持多工作区/多窗口热切；`HOST-PM-04` 解除 Windows 硬拒退出限制 | `HOST-PM-07` 缺 `KIANA_HOST_TOKEN` 时安全输出配对凭证而非盲令牌、修复默认 `--cwd` 错落会话目录；`HOST-PM-08` `--help`/`--version` 打到 stdout 并支持 `--flag=value` 与可读报错；`HOST-PM-09` 日志补时间戳/级别/PID、不再把 `$HOME` 毁成 `[redacted]` 且不静默丢日志 | `HOST-PM-05`（`E_SESSION_BUSY` 显占锁者身份并支持只读旁观与恢复）、`HOST-PM-06`（模型回退/诊断结构化上报、背压发错误帧并放宽关停宽限期）→ Stage 2；`HOST-PM-10`（`--doctor` 与编辑器接入配置生成）→ Stage 3 | 第 9 章 · Stage 0+2 |
| **L15** | `kiana-evals`（3.4） | `PM-01` 解除原生套件 Mock 模型与 3 玩具工具锁死，接入真实 Kiana Rust 模型与完整工具集跑团队套件；`PM-02` 产出逐题明细、失败分类与具体出错步骤轨迹回放；`PM-03` 补齐 `--help` 文档、统一双轨 CLI（`run`/`list`/`inspect`/`diff`/`doctor`）；`PM-04` 拆至任务级指纹缓存，实现真正的断点续跑、`--retry-failed` 与单用例回放 | `PM-05` 移除反直觉强制手敲 `--sandbox` 默认门槛并清理 3 个静默失效 CLI 参数；`PM-06` 去 Node/libuv 底层报错并附产物路径与下一步命令；`PM-07` 原生套件实时打印逐题进度、耗时与缓存跳过统计 | `PM-08`（支持并发评测与瞬态 API 自动重试）、`PM-09`（暴露已有统计/门禁原语上线 `evals diff` 与 PR 对比报告）→ Stage 3；`PM-10`（业务任务脚手架、预校验与非补丁型行为用例）→ Stage 3 | 第 10/12 章 · Stage 0+3 |

---

> **覆盖度校验**：上表完整覆盖 Workspace 全部 **37 / 37 Crates**（基础层 L0–L4 共 17 Crates + 上层 L5–L15 共 20 Crates），精准落位 **135 / 135 Must-Have**、**123 / 123 Quick-Win**、**94 / 94 Should-Have** 与 **37 / 37 Nice-to-Have**（总计 **389 / 389 项 PM Review 条目，100.0% 闭环追踪**）。
