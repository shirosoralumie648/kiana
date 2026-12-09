# Kiana UI/UX、全功能 IDE 与 TUI 同构规格说明书（v1.0）

> **编制日期**：2026-12-04  
> **状态**：已确认方向（待进入 U1 施工）  
> **定位**：Kiana Desktop（全功能 Agent 原生 IDE）与 Kiana TUI 的**统一视觉、交互、透明执行体验与前后端协议权威规格**。  
> **上位文档与修订关系**：配套 [Master PRD v2.2](KIANA_MASTER_PRD_v2.md)、[动态模型、真 Ultra、Agent 集群工作流与分层提示词规格](KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md) 与 [项目总计划与进度总账](../plans/PROJECT-MASTER-PLAN.md)。本规格**显式修订**原 PRD §1.4 中“不做 IDE”的边界与原 WP15/WP22/WP23/W24-S7 的旧 UI 方案，统一改为：**以 OpenCode（MIT）为前端与设计系统底座、吸收 Codex（Apache-2.0）终端交互精髓、采用 JetBrains Islands 级全功能 IDE 范式，并围绕“Agent 透明执行（干了什么 / 进度如何 / 思路如何 / 脑子里装着什么）”构建双端同构驾驶舱**。

---

## 目录

1. [背景诊断、范围修订与设计铁律](#1-背景诊断范围修订与设计铁律)
2. [开源借鉴矩阵与许可合规边界](#2-开源借鉴矩阵与许可合规边界)
3. [核心破局设计：四层透明驾驶舱（Glass-Box Cockpit）](#3-核心破局设计四层透明驾驶舱glass-box-cockpit)
4. [Desktop 全功能 IDE 规格（JetBrains Islands + OpenCode 底座）](#4-desktop-全功能-ide-规格jetbrains-islands--opencode-底座)
5. [TUI 终端同构规格（OpenCode 视觉骨架 + Codex 交互绝活）](#5-tui-终端同构规格opencode-视觉骨架--codex-交互绝活)
6. [前后端统一协议、架构与安全边界](#6-前后端统一协议架构与安全边界)
7. [真相到视图的数据映射表（零捏造契约）](#7-真相到视图的数据映射表零捏造契约)
8. [分阶段施工计划（U0–U4）与旧切片处置](#8-分阶段施工计划u0u4与旧切片处置)
9. [可判定验收标准（UI-01 ~ UI-12）](#9-可判定验收标准ui-01--ui-12)
10. [工程细则：JetBrains Islands 精确 Token 与 `kiana-theme` 兼容规范](#10-工程细则jetbrains-islands-精确-token-与-kiana-theme-兼容规范)
11. [工程细则：OpenCode（MIT）逐包搬运映射与依赖边界](#11-工程细则opencode-mit-逐包搬运映射与依赖边界)
12. [工程细则：Local Daemon HTTP/WS 协议与透明事件精确契约](#12-工程细则local-daemon-httpws-协议与透明事件精确契约)
13. [工程细则：Monaco ↔ `kiana-lsp` 桥接、并发冲突状态机与双键位映射](#13-工程细则monaco--kiana-lsp-桥接并发冲突状态机与双键位映射)
14. [工程细则：TUI 文件级重构清单、`BottomPane` 状态机与巨石退役路径](#14-工程细则tui-文件级重构清单bottompane-状态机与巨石退役路径)

---

<a id="1-背景诊断范围修订与设计铁律"></a>
## 1. 背景诊断、范围修订与设计铁律

### 1.1 为什么必须整体换壳，而不是继续给旧 UI 打补丁

对当前代码与实机渲染的核查结论非常明确：

1. **Desktop 既简陋又不可用**：
   - 现有 `desktop/ui/package.json` 仅依赖裸 `react` / `react-dom`，无 UI 组件库、无 Tailwind、无图标体系、无 Markdown/代码高亮、无专业 Diff 引擎、无嵌入式终端，仅凭 149 行手写 `styles.css` 与虚拟节点树拼出原始表单界面。
   - 现有 `desktop/ui/src/main.tsx` 死绑 `window.__TAURI_INTERNALS__`，且沿袭 WP22 v2 的“纯 Work 只读监工端”首屏设计，核心对话与创建回调未接通真实运行时，打开即卡死在 `Connecting. Read-only as of seq 0.`，既不能选目录聊天，也不能编码审阅。
2. **TUI 历史包袱过重、缺乏统一视觉语言**：
   - `kiana-tui` 源自早期 TypeScript 逐行移植，上层 `crates/kiana-interactive/src/components/` 堆积了数十个上百 KB 的巨石弹窗（如 137KB `settings_selector.rs`、145KB `tree_selector.rs`、135KB `session_selector.rs` 以及 156KB `easter_egg_3d.rs` 等遗留代码），信息层级混乱、框线噪音重、高频交互割裂。
3. **行业核心痛点尚未被旧设计解决**：
   - 当前多数 Coding Agent 抛弃 IDE（或把 Agent 塞进狭小侧栏），根源在于**黑盒线性聊天流**：连续数百行 `read`/`grep`/`bash` 刷屏叠加冗长意识流，导致用户切出两分钟回来完全不知道 Agent **干了什么、进度走到哪了、为什么这么改、测试到底过没过**。
   - Kiana 后端已规划并具备结构化对象（`GoalContract`、`Work`/`Run`、`Plan`/`Frontier`、`Decisions`/`Facts`、`ContextCompiler`、`ToolReceipt`、`独立验收`、`kiana-lsp`），**天然具备做出“白盒工程驾驶舱 + 全功能轻 IDE”的结构优势**。

### 1.2 显式范围修订（对原 PRD §1.4 的正式修正）

- **保留不做的边界**：仍不做臃肿的 Electron 重型套壳、不自研编译器或语言解析器、不把 Tauri 拉入根 Cargo workspace（继续严守 `scripts/check_desktop_isolation.py`）。
- **正式纳入的新边界**：Kiana Desktop 升级为 **Tauri 2 + OpenCode（MIT）SolidJS/Tailwind v4 Agent 底座 + Monaco 全功能编辑器 + 复用 Kiana 现有 `kiana-lsp` + `@pierre/diffs` + `ghostty-web` 终端** 的 **JetBrains 风格 Agent 原生全功能 IDE**。

### 1.3 五条不可退让的 UI/UX 铁律

1. **打开即写代码即聊天，Work 渐进披露**：首屏不得再用空的 `Choose or create Work` 拦路；打开目录即可同时阅读/编辑代码并直接发消息。简单任务保持轻量对话流，复杂任务自动展开多步骤进度、并发 Worker 与独立验收视图。
2. **白盒优先（透明四问）**：任何运行中的界面，用户必须在 **3 秒内看懂进度、10 秒内看懂思路与取舍、1 秒内看清改了哪些文件与真实测试结果、按需透视模型当前上下文构成**。
3. **实证与自述物理分离（`Submitted ≠ Accepted`）**：模型文字回复永远不得冒充验收通过；UI 严格消费后端权威状态，绝不自行推断或改写完成态（延续 WP21/WP22 核心不变量）。
4. **搬成熟轮子、守合规底线**：前端组件库、Diff、终端、主题机制和交互原语优先直接搬运/适配仓库内 MIT / Apache-2.0 成熟实现，不从零手搓 CSS；同时 100% 清除上游品牌、端点与遥测，规范保留许可声明。
5. **Desktop、TUI 与未来 PWA 同构**：三端共享同一套语义信息模型、状态灯定义、快捷键心智和主题 Token（以 **JetBrains Islands Dark / Light** 为 Kiana 默认视觉基座）。

---

<a id="2-开源借鉴矩阵与许可合规边界"></a>
## 2. 开源借鉴矩阵与许可合规边界

仓库 `reference_project/` 已本地归档主要开源参考实现。施工时严格遵守以下许可与搬运边界：

| 参考来源 | 本地路径 | 许可证 | 允许复用方式 | 本方案具体吸纳内容 |
|---|---|---|---|---|
| **OpenCode** (v2.4.3) | `reference_project/opencode/` | **MIT** | **可直接搬运改造源码、CSS/Token、组件与前端壳**（须保留 MIT 版权归属至 `NOTICE`，清除 OpenCode 品牌/遥测/外部域名） | ① `packages/ui`（设计系统、40+ 主题引擎、图标、Card/Collapsible/Dialog/ContextMenu/DockSurface/动效）；② `packages/session-ui`（`@pierre/diffs` 多文件 Diff、行内批注 `line-comment`、Markdown 缓存渲染、Tool 折叠卡）；③ `packages/app`（Shell 布局、Workspace/Worktree 管理、Session Timeline/Fork/Handoff/Revert、Composer 批注引用、`ghostty-web` 终端、移动端抽屉）；④ `packages/cli-rs/crates/{tui,ui}`（TUI 视觉层级、右侧信息栏、Composer 与对话框布局规范，不引入其外部 `opentui` FFI） |
| **OpenAI Codex CLI** | `reference_project/codex/codex-rs/tui/` | **Apache-2.0** | **可参考或按 Apache-2.0 合规移植 Rust TUI 交互设计/状态机**（保留归属声明） | ① `exec_cell`（连续只读探索聚合折叠为单行语义摘要，根治刷屏）；② `bottom_pane`（统一底部交互槽：Composer / 审批 / 提问 / 补全就地平滑切换）；③ 主屏流式不破坏终端原生滚屏与选字复制；④ Backtrack / Rewind 回溯体验 |
| **Monaco Editor** | npm 包 `monaco-editor` | **MIT** | 直接作为 Desktop 依赖集成 | 完整 IDE 编辑器内核（多标签/分屏、多光标、代码折叠、Sticky Scroll、Semantic Tokens、IntelliSense、Peek Definition/References、Quick Fix 灯泡、命令面板、内联装饰/Gutter 足迹） |
| **JetBrains New UI / Islands** | 商业 IDE 范式 | 专有（**严禁抄源码/图标/资产**） | **仅采用交互范式、布局语法与自研原创配色 Token** | 四边极简 Tool Window Strip 布局、`Shift×2` Search Everywhere、紧凑浮岛层级与呼吸感、Local Changes / Changelist / Multi-file Diff / Problems / Structure 面板心智与 JetBrains 键位映射预设 |
| **Charmbracelet Crush** | `reference_project/crush/` | **FSL-1.1**（非 MIT） | **严禁复制任何源码或资产**；仅作排版审美参照 | 仅参考低饱和克制配色与留白节奏，不拷贝任何实现代码 |

### 强制合规清单

- 仓库根 [NOTICE](../../NOTICE) 补充 OpenCode（MIT）、Monaco Editor（MIT）、`@pierre/diffs`、`ghostty-web` 及若移植 Codex TUI 逻辑时的 Apache-2.0 声明。
- `desktop/ui/` 严禁残留 `opencode.ai`、OpenCode Logo/名称、Sentry/外链遥测、默认外部服务 URL；所有用户可见文案接入 `desktop/ui/src/i18n/{en,zh-CN}.json` 并通过 `scripts/check_i18n_catalog.py`。
- 遵守 `scripts/check_cpo_redlines.py`（零 V8/Node/TypeBox/裸 stderr 残影）与 `scripts/check_desktop_isolation.py`（`desktop/` 与根 Cargo workspace 物理隔离）。

---

<a id="3-核心破局设计四层透明驾驶舱glass-box-cockpit"></a>
## 3. 核心破局设计：四层透明驾驶舱（Glass-Box Cockpit）

这是本规格最核心的产品差异化设计。无论用户在 Desktop 还是 TUI，整个交互界面围绕**四个正交的透明视图层**组织，彻底终结“Agent 跑了 5 分钟不知道它在干嘛”：

```text
┌────────────────────────────────────────────────────────────────────────────┐
│ Layer 1 · 进度脉搏（Where）  ：目标 · 阶段 3/5 · 状态灯 · Worker 胶囊 · 预算  │
├────────────────────────────────────────────────────────────────────────────┤
│ Layer 2 · 思路轨迹（Why）    ：语义阶段折叠 + 结构化决策/假设卡 + 行内纠偏   │
├────────────────────────────────────────────────────────────────────────────┤
│ Layer 3 · 改动实证（What）   ：文件足迹 + 逻辑 Diff 审查 + 四层独立验收灯    │
├────────────────────────────────────────────────────────────────────────────┤
│ Layer 4 · 上下文透视（Brain）：Context X-Ray（约束/记忆/文件切片/过期提醒）  │
└────────────────────────────────────────────────────────────────────────────┘
```

### 3.1 Layer 1：进度脉搏（解决“进度如何”）

#### 常驻顶栏 **Mission Pulse Bar**
任何视角（包括专注写代码模式）都在顶部工具栏常驻一条紧凑脉搏条，包含 5 个信息元：
1. **当前焦点与阶段**：`[Work/会话标题]` + `Step k/n · 当前阶段短语`（如 `3/5 · 修复 JWT 过期续签`），悬停/点击展开完整 Plan 抽屉。
2. **明确的状态灯（6 态枚举，永不模棱两可）**：
   - 🔵 `Thinking / Planning`（分析思路或拆解计划，附已耗时）
   - ⚡ `Executing`（改代码或执行命令，附当前动作短语）
   - 🧪 `Verifying`（正在运行测试或独立验收器）
   - 🟡 `Waiting for You`（阻塞在待审批或澄清问题，带闪烁角标，点击直达决策卡）
   - 🟢 `Verified / Accepted`（**仅当独立验收或用户显式确认成立才亮绿**）
   - 🔴 `Blocked / Failed`（标明失败类型：编译错误 / 测试挂 / 预算到顶 / 权限拒绝 / `SpecTestConflict`）
3. **并发 Worker 胶囊条**：当存在 Sub-PM 或多 Worker 时，直接显示胶囊 `[PM] [W1: 改 auth.rs ⚡] [W2: 跑单测 🧪] [W3: 等审批 🟡]`；点击任意胶囊即可切入观察该 Worker 的独立流与改动，不再黑盒失联。
4. **成本与预算微进度条**：实时显示 `已用 Token / 缓存命中率 / 预估费用 ($0.14)` 与阶段耗时；超过 80% 预算阈值自动转琥珀色预警。
5. **一键控制**：`Pause` / `Steer（插话纠偏）` / `Stop（立即取消）`。

#### 可展开 **Plan & DAG 进度抽屉**
点击阶段指示器展开（TUI 中在右侧抽屉或快捷键唤出）：
- 树状/步骤列表展示：`已完成 ✅` / `进行中 ⚡（耗时）` / `待执行 ○` / `阻塞 🔴（阻塞原因）` / `已放弃/重规划 ↺（说明为什么改道）`；
- 每个步骤标注归属 Worker、预期写域（目录/文件）与验收标准条（来自 `GoalContract` / `validation-contract.md`）；
- 支持用户在未开始或进行中的步骤上直接点击 **“修改/批注此步骤”**，作为高优约束下发给 PM。

---

### 3.2 Layer 2：思路与决策轨迹（解决“思路如何”）

传统 Agent 要么只显示冷冰冰的 `read_file` 列表，要么把几千字 `<thinking>` 原始独白铺满屏幕。Kiana 采用 **三层信息密度设计**：

#### ① 语义阶段分组 + Codex 风格 `ExecCell` 折叠（消灭刷屏）
- 系统按任务语义将连续的工具调用自动归拢为**阶段块（Phase Group）**，内部连续的只读操作（`read`/`grep`/`glob`/`ls`/`lsp_*`）聚合为一行动态 **ExecCell**：
  - 执行中：`⠋ 探索鉴权链路 · 已读 4 个文件、2 次搜索（src/auth/token.rs）· 3.2s`
  - 完成后：`▸ 探索鉴权链路 · 读了 6 个文件、2 次搜索 · 6.4s`（点击展开查看每一条工具入参、耗时与摘要输出）
- **写入与外部副作用永远不被静默吞进折叠里**：`edit`/`write`/`apply_patch`/修改状态的 `bash`/审批动作始终以显眼的一行实体卡片呈现（含 `+42 -8` 变更统计或命令退出码）。

#### ② 结构化 **「思路与决策卡」（Decision & Hypothesis Card）**（一等公民）
在每个关键节点（制定方案、选择实现路径、定位根因、遇到测试失败准备转向、触发派工）呈现结构化卡片，包含固定 4 栏：
1. **当前判断 / 决策结论**（1–2 句人话，如：“不改 `TokenStore` 签名，改为在 `refresh_guard` 内加单飞锁，避免波及 9 个调用方”）；
2. **备选与舍弃理由**（可选 1 行，如：“放弃全局 RwLock：会阻塞单线程 `LocalSet`”）；
3. **依据的证据与代码引用**：可点击的 `file:line` 芯片列表（点击直接在 IDE 编辑器跳转并高亮行）；若引用文件随后发生变更，后端版本校验自动打上 `[STALE]` 徽标；
4. **转向 / 证伪标记**（若为修复尝试）：显式记录 `尝试 #2 · 上一假设因 test_refresh_race 失败被推翻 → 改用单调递增 epoch 校验`。

#### ③ 原始思考折叠 + 随时行内纠偏（Mid-turn Steering）
- 模型的原始 `<thinking>` 文本默认折叠为 1–2 行意图标题（`▸ 思考 · 对比两种锁方案（4.1s）`），用户想看完整推演再点开。
- **任意思路卡、计划步、甚至正在运行的 ExecCell 上都有「插话纠偏」按钮**：输入一句纠偏意见（例：“别动旧接口，用 adapter 兼容”），立即通过 `steer` 通道在下一批次边界注入，并高亮记录为用户的决策覆盖。

---

### 3.3 Layer 3：改动与实证（解决“干了什么”与“真验过没”）

#### ① 文件足迹与编辑区 **Agent Gutter 标记**
- 文件树与改动列表为每个文件区分 **4 种足迹态**：
  - `👁 Read`（仅读过，弱灰色圆点，帮用户判断“它到底看了哪些上下文”）
  - `✏️ Modified / Added / Deleted`（带 `+N / -M` 行数与归属 Worker 徽标）
  - `⚠️ Conflict / Needs Review`（与用户手动编辑冲突或待人工审阅）
  - `✅ Verified`（已纳入通过独立验收的快照）
- 在 Monaco 编辑器内，左侧 Gutter 为 Agent 本轮修改的行绘制柔和彩色竖条；鼠标悬停直接弹出气泡：**“由 Worker-1 在 Step 3 修改 · 理由：修复并发刷新竞态 · [查看 Diff] [撤销此块] [批注让它重写]”**。

#### ② JetBrains 级 **Multi-file 逻辑 Diff 审查台**
直接基于 OpenCode `@pierre/diffs` + `line-comment` 扩展实现：
- **按逻辑模块分组**（如“核心鉴权逻辑 2 文件 / 测试用例 1 文件 / 配置 1 文件”），并支持切换按目录树排序；
- 支持 **Unified / Side-by-Side** 一键切换、**Move Detection**（识别代码搬移，减少假红绿噪音）、语法高亮与 CJK 词级行内 Diff；
- **文件级 & Hunk 级真实留/拒（Accept / Revert）**，所有撤销均配 **Toast Undo** 保护；
- **GitHub PR / JetBrains Review 式批量行内批注**：在任意 Diff 行（或编辑器选中代码块）直接写多条批注，底部汇总成 `3 条待发审阅意见`，一键打包回传给 Agent 集中返工。

#### ③ 四层完成语义与真实证据面板（严禁假绿灯）
右下角及主审查区顶部常驻 **Four-Layer Acceptance Strip**（完整保留 Kiana 领域权威）：
- **Run**（运行态：`Running / Done / Failed / Cancelled`）
- **Receipt**（回执态：`Pending / Submitted / Partial`）
- **Verification**（实证态：`Unverified / Running / Passed (18/18) / Failed (2) / SpecTestConflict`）
- **Settlement**（结算态：`Open / Accepted / Rejected / UserAcceptedUnverified`）
- 点击 `Verification` 直接查看每条实跑命令、真实退出码、耗时、失败栈（点击文件路径直接跳到出错代码行）以及独立 Validator / Playwright 截图存证。

---

### 3.4 Layer 4：上下文透视（Context X-Ray — 解决“脑子里装着什么”）

解决“Agent 为什么突然遗忘规范、漏看某个文件、或者受过期记忆误导”的终极工具：
- **堆叠占比条**：实时可视化当前上下文窗口占用（如 `68.4k / 200k (34%)`），分色展示：
  - 系统与项目规则（`AGENTS.md` / `.kiana/rules`）
  - 当前目标契约与计划（`GoalContract` / `Plan`）
  - 召回的长期记忆条（标明域：`UserGlobal` / `ProjectShared` / `DeviceLocal` 及置信度）
  - 有效文件切片与符号引用（带版本号与 `[STALE]` 失效标）
  - 历史对话与压缩摘要
- **可执行干预动作**：
  - 点击任意过期/跑偏的记忆条 → `本次排除` 或 `永久忘记`；
  - 点击任意文件 → `钉住到当前上下文（Pin）`；
  - 窗口超过 75% 时主动高亮建议：`触发三段保活压缩 (/compact)` 或 `带草稿切换新 Run (/handoff)`。

---

<a id="4-desktop-全功能-ide-规格jetbrains-islands--opencode-底座"></a>
## 4. Desktop 全功能 IDE 规格（JetBrains Islands + OpenCode 底座）

### 4.1 视觉设计系统（JetBrains Islands 为 Kiana 默认主题）

基于 OpenCode `packages/ui/src/theme` 的语义 CSS Token 架构，新增两套 Kiana 官方默认主题 **`kiana-islands-dark`**（默认）与 **`kiana-islands-light`**，同时完整保留 OpenCode 40+ 社区主题与 WCAG AA 高对比度 / Daltonized 色盲友好主题：

| 视觉维度 | JetBrains Islands Dark（默认） | JetBrains Islands Light | 设计意图 |
|---|---|---|---|
| **画布底色 (`--bg-canvas`)** | `#191A1C`（深石板灰，非纯黑） | `#ECEEF2`（柔和冷浅灰） | 让各功能面板像“浮岛”一样自然分离，彻底告别生硬黑粗线 |
| **浮岛面板 (`--bg-island`)** | `#1E1F22`（编辑器/主卡） / `#25272B`（悬浮/弹层） | `#FFFFFF`（主岛） / `#F7F8FA`（次岛） | 面板采用 `8px` 圆角 + `6px` 岛间距 + `1px` 极细边框（`#2E3035` / `#DFE2E8`） |
| **主强调色 (`--accent-primary`)** | `#3574F0`（JetBrains 经典焦点蓝） | `#2F65E0` | 仅用于焦点态、主操作按钮、选中项与激活标签指示条 |
| **语义状态色** | 绿 `#57965C` · 琥珀 `#D29922` · 红 `#E05252` · 紫 `#9876AA` | 绿 `#2E7D32` · 琥珀 `#B26A00` · 红 `#C62828` · 紫 `#7B4EA0` | 克制低饱和，长时间阅读不刺眼，同时保证正文对比度 ≥ 4.5:1 |
| **字体层级** | UI：`Inter, "PingFang SC", "Noto Sans CJK SC", system-ui`（13px 主体 / 12px 辅助）；代码：`JetBrains Mono, "Cascadia Code", monospace`（13px / 1.55 行高） | 同左 | 紧凑的 IDE 信息密度 + 中文 CJK 等宽对齐与清晰字重层次 |

### 4.2 工作台布局与四边 Tool Window Strip

完整复刻 JetBrains New UI 的四边极简图标条 + 动态多岛布局，同时原生内置 Agent 透明驾驶舱：

```text
┌───────────────────────────────────────────────────────────────────────────────────────┐
│ [Kiana] repo-name ▾ │ ⎇ main / wt-auth ▾ │ Step 3/5 修复鉴权 ⚡ 2 Workers │ $0.14 ⏹ │ 🔍⚙ │
├─┬────────────────────┬────────────────────────────────────┬─────────────────────────┬─┤
│1│ Project Files      │ [auth.rs ×] [token.rs] [Diff (4)]  │ Agent Cockpit           │A│
│📁│ ▾ src/             │ src > auth > refresh_guard.rs      │ ─────────────────────── │🤖│
│2│   ▾ auth/          │ 41 │  pub async fn refresh(...) {  │ ▸ 阶段1 探索 (6文件 4s) │C│
│⚡│     M token.rs  +15│ 42 │┃   let _g = self.lock.await; │ ┌─ 💡 思路与决策卡 ────┐ │📋│
│7│     M guard.rs  +42│ 43 │┃   if epoch <= cur {          │ │ 选用单飞锁而非 RwLock │ │X│
│{}│     👁 mod.rs      │ 44 │┃       return Ok(cached);     │ │ 依据: guard.rs:42     │ │🧠│
│ │   ▾ tests/         │ 45 │┃   }                          │ │ [纠偏] [跳代码]       │ │!│
│ │     + race_test.rs │ 46 │  }                            │ └──────────────────────┘ │🔔│
│ │ ────────────────── │                                    │ ┌─ 🟡 审批请求 ────────┐ │ │
│ │ Active Works (2)   │                                    │ │ bash: cargo test auth │ │ │
│ │ • 修复登录超时 ⚡  │                                    │ │ [允许] [总是允许▾]    │ │ │
│ │ • 缓存重构 🟡审批  │                                    │ │ [带意见拒绝]          │ │ │
│ │                    │                                    │ └──────────────────────┘ │ │
│ │                    │                                    │ ┌──────────────────────┐ │ │
│ │                    │                                    │ │ 输入指令、@文件、/命令│ │ │
│ │                    │                                    │ └──────────────────────┘ │ │
├─┴────────────────────┴────────────────────────────────────┴─────────────────────────┴─┤
│ 6:Problems (0) │ 9:Changes (4) │ F12:Terminal (ghostty) │ Run/Verify (18/18 🟢)      │
├─┴─────────────────────────────────────────────────────────────────────────────────────┤
│ UTF-8 │ LF │ Rust (rust-analyzer Ready) │ ⎇ wt-auth │ 🔒 Sandbox: Managed │ 34% ctx  │
└───────────────────────────────────────────────────────────────────────────────────────┘
```

#### 三种工作区预设（`Cmd/Ctrl+Shift+1/2/3` 一键切换，所有面板可拖拽调宽与停靠）
1. **双焦点标准态（默认）**：左 Project/Works + 中 Monaco 代码/Diff 编辑器 + 右 Agent 透明驾驶舱 + 下可折叠 Problems/Changes/Terminal。
2. **专注编码态（Full IDE）**：收起右侧 Agent 面板，顶部保留脉搏条与审批角标，需要时一键呼出或用 `Cmd/Ctrl+I` 行内改写。
3. **多 Work 监工指挥态（Multi-Work Cockpit）**：左侧展平全部 Active Works / Worktrees（`NeedsApproval` 强制置顶），中间为主 Agent 执行流与 Multi-file Diff，右侧为四层验收 + Context X-Ray + 子代理矩阵。

### 4.3 全功能 IDE 核心能力清单

#### A. 代码编辑核心（Monaco Editor）
- **多标签与任意分屏**：支持标签页固定（Pin）、未保存圆点、拖拽分屏（左右/上下）、路径面包屑（点击面包屑层级快速切同级文件或符号）。
- **完整编辑体验**：多光标、块选择、代码折叠、Sticky Scroll（顶部粘性函数/类头）、括号着色、缩进线、按需开关 Minimap、自动格式化（保存时/快捷键）、撤销栈。
- **人机并发编辑保护**：文件监听检测到 Agent 改盘时——若当前标签页无未保存修改，平滑热刷新并点亮左侧 Agent Gutter 足迹；若用户本地有未保存修改，弹出非破坏性顶部条（`保留我的版本` / `加载 Agent 版本` / `三向合并 Diff`），永不静默覆盖用户代码。

#### B. 全语言语义智能（100% 复用后端 `kiana-lsp`，人机共用同一 LSP 池）
直接将 Monaco 语言服务 Provider 桥接到 `crates/kiana-lsp`，支持 Rust（`rust-analyzer`）、TypeScript/JavaScript、Python、Go、C/C++ 等已配置语言，**避免人类编辑器与 Agent 各自起一套重复 Language Server**：
- **导航**：Go to Definition（`F12` / `Cmd+Click`）、Go to Type Definition、Go to Implementation、Find Usages（底部/Peek 结果树）、Document Symbols（`Alt+7` Structure 面板 + 面包屑）、Workspace Symbols（接入 `Search Everywhere`）。
- **智能辅助**：实时代码补全（Completion + Snippet）、Hover 文档与类型签名、Signature Help 参数提示、Inlay Hints（类型/参数内联提示，可开关）。
- **重构与修复**：语义重命名（`Shift+F6` → 调用 `kiana-lsp::prepare_rename` + `rename` 并预览多文件改动）、Quick Fix / Code Actions（`Alt+Enter` 小灯泡 → `kiana-lsp::code_actions`）、实时红黄波浪线诊断同步到 `Alt+6` Problems 面板。

#### C. JetBrains 级导航与全局搜索
- **`Shift×2`（或 `Cmd/Ctrl+K`）Search Everywhere**：单一大搜索框 + 顶部 Tab（`All` / `Files` / `Symbols` / `Works & Sessions` / `Actions` / `Settings`），毫秒级模糊匹配，支持路径片段、驼峰缩写（如输入 `rG` 命中 `refresh_guard.rs`）和即时预览。
- **`Cmd/Ctrl+Shift+F` / `Cmd/Ctrl+Shift+R` 全仓查找与替换**：后端复用 `rg`，支持正则、大小写、全词、文件 Glob 过滤、实时代码预览窗与一键批量替换（支持撤回）。
- **高频跳转**：`Cmd/Ctrl+E` 最近打开文件与 Tool Window、`Cmd/Ctrl+Shift+E` 最近改动位置、`Alt+←/→` 浏览历史前进后退、`Cmd/Ctrl+G` 跳行号。

#### D. Git、Worktree 与多文件审查（`Alt+9`）
- **Local Changes**：按默认/Agent Work 划分 Changelist，一目了然区分“用户自己改的”与“Kiana 各 Work 改的”；
- **Multi-file Diff 审查台**：基于 `@pierre/diffs`，支持 Unified / Side-by-Side、Move Detection、Hunk 级 Stage/Unstage/Accept/Revert、Commit 消息草稿生成（接入 Secret Shield 提交前密钥扫描）；
- **Blame & File History**：编辑器 Gutter 一键开启 `Git Annotate (Blame)`，点击提交查看历史 Diff；
- **多 Worktree Spaces 管理**：顶部一键新建/切换/合并/清理隔离 Worktree，每个 Space 拥有独立文件树、LSP 上下文、终端与 Work 列表。

#### E. 嵌入式终端、运行与测试面板（`Alt+F12` / `Alt+6`）
- **多标签真终端**：直接复用 OpenCode 的 `ghostty-web`（GPU 加速、支持真彩/Unicode/CJK/鼠标/链接点击跳代码行），自动定位到当前 Space/Worktree 目录；支持在“用户终端”和“Agent 后台任务只读输出流”之间切换。
- **Problems & Verification 面板（`Alt+6`）**：分三个子 Tab——`Current File`（当前文件诊断）、`Project Errors`（全仓 LSP 诊断）、`Verification & Tests`（独立验收/测试树，显示每条用例通过/失败/耗时、展开失败堆栈、点击**「一键交给 Kiana 修复此错误」**）。

#### F. 完整快捷键方案与首跑零门槛体验
- **双键位预设**：内置 `JetBrains`（默认）与 `VS Code` 两套成熟键位，可在 Settings 可视化搜索与自定义。
- **零门槛首次打开**：无任何配置或 API Key 时，不报错、不踢出——在欢迎岛内直接提供：
  1. **打开本地文件夹 / 最近项目**（即使未配模型也能先当 IDE 看代码）；
  2. **原地配模型**：自动探测本机 Ollama / LM Studio / vLLM，或粘贴 API Key / 一键 OAuth 登录并实时测通，遥测默认关闭。

---

<a id="5-tui-终端同构规格opencode-视觉骨架--codex-交互绝活"></a>
## 5. TUI 终端同构规格（OpenCode 视觉骨架 + Codex 交互绝活）

### 5.1 架构约束与换壳策略

- **保底线**：`kiana-tui` 被根工作区 14 个 crate 依赖，**不替换底层渲染依赖链、不引入外部 C/Zig FFI（如 `opentui`）**。
- **换上层**：在 `kiana-theme` 补齐 JetBrains Islands Dark/Light 与 OpenCode 语义 Token 映射；在 `kiana-interactive` 重构主视图壳与交互原语，**逐步退役历史上百 KB 巨石 selector（`settings_selector.rs`、`tree_selector.rs`、`session_selector.rs`、`config_selector.rs`）与遗留彩蛋（`easter_egg_3d.rs`、`armin.rs`、`earendil_announcement.rs`）**。

### 5.2 TUI 界面骨架（与 Desktop 四层透明模型 1:1 对齐）

```text
┌─────────────────────────────────────────────────────────────────────────────────┐
│ Kiana · kiana/wt-auth │ Step 3/5 修复鉴权 ⚡ │ W:2 │ 🟡 1 审批 │ 34% ctx │ $0.14 │ ← Top Pulse (1行)
├───────────────────────────────────────────────────────┬─────────────────────────┤
│                                                       │ Plan (3/5)              │ ← 右侧抽屉
│ ▌ 你                                                  │  ✓ 1. 复现并发竞态      │   (Alt+B 开关，
│   修复并发刷新 token 时的竞态问题，别动公开签名。       │  ✓ 2. 定位锁范围        │    窄屏自动收起)
│                                                       │  ⚡ 3. 接入单飞刷新锁   │
│ ▸ 探索鉴权链路 · 读了 6 个文件、2 次搜索 · 6.4s        │  ○ 4. 补并发回归测试    │
│                                                       │  ○ 5. 独立验收          │
│ ┌ 💡 思路 · 选用单飞锁而非全局 RwLock ───────────────┐ │ ─────────────────────── │
│ │ 依据: src/auth/guard.rs:42  [s] 纠偏  [o] 展开推理  │ │ Changes (2)             │
│ └────────────────────────────────────────────────────┘ │  M guard.rs     +42 -8  │
│                                                       │  + race_test.rs +68     │
│ ✎ 编辑 src/auth/guard.rs (+42 -8)                     │ ─────────────────────── │
│   42  + let _guard = self.refresh_gate.lock().await;  │ Verify: Running 🧪      │
│   43  + if epoch <= self.current_epoch() { ... }      │ Sandbox: Managed 🔒     │
├───────────────────────────────────────────────────────┴─────────────────────────┤
│ 🟡 需要审批 · bash: cargo test -p kiana-ai refresh_race   [高安全/工作区内]      │ ← 统一 BottomPane
│ [y] 允许一次   [a] 总是允许(工作区)   [Tab] 带意见拒绝   [n] 拒绝                │   (输入/审批/提问
├─────────────────────────────────────────────────────────────────────────────────┤    原地切换)
│ > 输入消息，@ 引用文件，/ 命令，Alt+K 命令面板，Alt+B 侧栏，Esc 中断            │
└─────────────────────────────────────────────────────────────────────────────────┘
```

### 5.3 五大核心 TUI 组件规范

1. **Top Pulse Strip（单行紧凑状态条）**：只保留最高价值 6 项（项目/Worktree · 当前阶段 · 状态灯 · 活跃 Worker/审批计数 · Context% · 费用），60 列窄屏自动渐进裁剪次要字段，永不换行炸屏。
2. **主屏优先流式画布 + Codex `ExecCell`**：
   - 默认运行在**主屏流式模式**，完全保留终端原生滚轮滚动和鼠标选字复制；仅在用户按 `Alt+B` 开启右侧信息栏或全屏审 Diff 时启用备用屏（并配合 `softWrap`/`noSelect` 智能选字与诚实剪贴板）。
   - 连续只读工具自动折叠为单行 `ExecCell`（`▸ 探索 · 读 6 文件 2 搜索 · 6.4s`），按快捷键可展开/收起最近节点；写入和命令保留彩色 Diff（支持 CJK 词级分词高亮，宽屏自动 Side-by-Side）。
   - 紧凑的「思路/决策卡」默认 2–3 行，附文件行号和 `[s]` 即时纠偏键。
3. **可开关右侧 Inspector（学 OpenCode TUI，`Alt+B`）**：终端宽度 ≥ 110 列时支持一键开合（可设默认开启），实时展示 Plan 勾选进度、Changes 文件列表、四层验收状态灯、Context 构成摘要。
4. **统一 `BottomPane`（学 Codex）**：
   - 底部固定单一交互槽，按状态平滑切换：**Composer 输入框** ↔ **审批决策卡**（兼容非 CSI-u 终端，支持 `Tab` 切入带意见拒绝）↔ **AskUser 澄清卡** ↔ **斜杠命令 / `@文件` 模糊补全弹层**。
   - 不再在屏幕中央层层嵌套阻塞式弹窗。
5. **统一 Command Palette（`Alt+K`）与精简次级视图**：
   - 聚合切模型、切主题（含实时预览）、切会话/Work、查看 Context X-Ray、管理 Hooks/MCP/记忆、触发 `/handoff` / `/compact` / `/rewind`，统一用一套轻量模糊搜索列表组件实现。

### 5.4 TUI 兼容与性能红线

- 完整继承 PRD `UX-01..03`、`CJK-01` 与 7 类终端矩阵（Apple Terminal、tmux+SSH、Wayland/Docker root、Windows/PowerShell、NO_COLOR、60 列窄屏、企业代理）。
- 默认开启硬件光标以修复中文 IME 跟随；`--help` < 15ms（目标 P95 < 10ms）、交互首屏 < 100ms；无 Key 时在 `BottomPane` 原地完成零退出首跑向导。

---

<a id="6-前后端统一协议架构与安全边界"></a>
## 6. 前后端统一协议、架构与安全边界

### 6.1 根治 Desktop 不可用：统一 Local HTTP + SSE/WS 架构

彻底改变“Desktop 前端依赖 Tauri 私有事件桥导致无法独立运行和联调”的旧架构：

```text
┌───────────────────────────┐   ┌───────────────────────────┐
│  Desktop Tauri 2 Shell    │   │  Browser (vite dev) /     │
│  (仅管窗口/菜单/选目录/    │   │  Mobile PWA (kiana-cloud) │
│   sidecar 监管/应用更新)   │   │                           │
│  ┌─────────────────────┐  │   └─────────────┬─────────────┘
│  │ desktop/ui (SolidJS │  │                 │ 同协议直连
│  │ OpenCode + Monaco)  │  │                 ▼
│  └──────────┬──────────┘  │   ┌───────────────────────────┐
└─────────────┼─────────────┘   │  kiana-host / local daemon│
              └────────────────►│  127.0.0.1:<ephemeral>    │
             HTTP + SSE / WS    │  + Bearer/Ticket 鉴权     │
                                ├───────────────────────────┤
                                │ • Protocol v3 Control RPC │
                                │ • Session / Work / PM     │
                                │ • Workspace FS + rg       │
                                │ • Shared kiana-lsp Bridge │
                                │ • Git & Worktree Ops      │
                                │ • PTY Terminal (WS)       │
                                └───────────────────────────┘
```

- **复用现有底座**：`crates/kiana-rpc-print/src/daemon.rs` 已具备 `GET /healthz`、`POST /pair`、`POST /rpc`、`POST /events/ticket`、`GET /events/latest`、`GET /events`（支持 WebSocket 升级与 SSE）。
- **Tauri 职责极简化**：`desktop/src-tauri` 只做 6 件原生事：① 启动并看护 `kiana-host` sidecar（监听 `127.0.0.1` 随机空闲端口 + 写入/注入一次性会话 Token，退出自动回收）；② 原生窗口记忆、菜单与全局快捷键；③ 原生文件夹/文件选择器；④ 深链单实例投递；⑤ 托盘角标与系统通知；⑥ Ed25519 验签更新与安全回滚。
- **开发与自测收益**：前端通过 `VITE_KIANA_DAEMON_URL` 直接在浏览器里真连本地 `kiana-host`，UI 样式、Monaco、LSP、Diff、审批、流式对话全部可秒级热重载调试与 Playwright E2E 自动化验证，彻底杜绝假壳。

### 6.2 统一 API 路由规划（在现有 Daemon 上增量扩展）

所有业务接口遵循 `kiana-json` 字节稳定序列化约定，并保留 `protocol/manifest.json`（`schema_version=3`）既有方法不破坏兼容：

| 分组 | 端点 / 方法 | 职责与核心能力 | 权限与安全边界 |
|---|---|---|---|
| **健康与事件流**（已有） | `GET /healthz`、`POST /events/ticket`、`GET /events/latest`、`GET /events` (WS/SSE) | 心跳、30s 浏览器单次票据、水位补洞分页、实时增量事件推送（支持 `from_seq` Resync 与慢订阅溢出 `resnapshot_required`） | 仅绑定回环 `127.0.0.1`；校验 `Origin` + Bearer/Ticket |
| **控制面与会话**（已有+补齐） | `POST /rpc`（v3 17 分区 + `prompt`/`steer`/`follow_up`/`abort`/`compact`/`fork`/`set_model`/`work.approve` 等） | 对话、多 Space/Work 管理、审批 CAS、四层验收、Context 报告、模型/配置管理 | `decision_seq` CAS；审批 `args` 脱敏；所有执行穿透权限/Hook/沙箱 |
| **IDE 文件与搜索**（新增） | `GET/PUT /api/v1/workspaces/:space_id/files`、`POST .../files/ops`、`GET .../search`、`POST .../replace` | 多 Space 管理、目录树（含 Git/Agent 标记）、文件读写与 ETag 乐观并发保存、新建/重命名/删除、`rg` 全仓搜索与替换 | 严格规范化并校验路径落在已授权 Space 根内；未信任仓禁用自动执行类能力 |
| **共享 LSP 桥**（新增） | `WS /api/v1/workspaces/:space_id/lsp/:lang` 或 `POST .../lsp/request` | 复用 `crates/kiana-lsp` 池，向 Monaco 透传标准 LSP（completion/hover/definition/references/documentSymbol/workspaceSymbol/rename/codeAction/diagnostics） | 与 Agent 共用同一 `LspManager`；WorkspaceEdit 走安全路径校验 |
| **Git 与审查**（新增） | `GET /api/v1/workspaces/:space_id/git/status\|diff\|blame\|log`、`POST .../git/hunk\|commit` | 状态、逻辑分组 Diff、Hunk 级 Accept/Revert/Stage、Blame、历史记录、带 Secret Shield 的提交 | 保护 `.git/hooks` 等敏感路径；写操作生成可撤回快照 |
| **嵌入式终端**（新增） | `WS /api/v1/workspaces/:space_id/terminals/:id`、`POST .../terminals` | 为 `ghostty-web` 提供多标签 PTY 会话（resize、SIGINT、退出码）及只读挂载后台任务输出 | 继承 Space 沙箱/环境变量白名单，不泄漏 `KIANA_MCP_*` 或 Provider 密钥 |

### 6.3 断连与容错契约（保留并强化 WP22/W24-S7 红线）

- `kiana-host` 异常退出或重启时，Desktop 立即切为**只读浏览态**（顶部显示温和恢复条与重连倒计时），已打开的编辑器标签、未保存草稿、Diff 批注缓存与历史对话**绝不丢失**；
- 宿主恢复后自动按 `last_seq` 执行水位 Resync（若超出保留窗口则无缝拉取快照），恢复可写态并重置指数退避计数；
- 严禁出现 `EVENT_QUEUE` 满队列强杀宿主或单请求取消击穿整条连接管道（与 `kiana-desktop-core` 修复线协同）。

---

<a id="7-真相到视图的数据映射表零捏造契约"></a>
## 7. 真相到视图的数据映射表（零捏造契约）

为避免“前端画了酷炫卡片但后端没字段、最后只能写假数据”，下表将透明驾驶舱每一块 UI 精确绑定到真实后端来源，并明确标记所需最小增量：

| UI 模块 | 已有权威后端来源 | 当前是否已有 | 需补齐的最小后端增量 |
|---|---|---|---|
| **任务脉搏条（目标/阶段/状态/预算）** | `protocol/manifest.json`: `work.header`、`plan.frontier`、`budget.get`、`sub_pm.tree`、`portfolio.list` | 协议与读分区已定义 | 补齐普通单 Agent 对话的轻量隐形投影（无显式 Work 时也能投出当前目标、状态灯、耗时与费用） |
| **Plan & DAG 进度抽屉** | `plan.frontier`、`plan.diff`、`sub_pm.tree` | 协议已定义 | 增补 `replan_count`、`replan_reason` 与步骤级 `writes_scope` 投影字段 |
| **语义阶段折叠 & `ExecCell`** | `kiana-agent-core` / `kiana-rpc-print` 工具生命周期事件（`tool_execution_start/update/end`） | 原始事件已有 | 在事件投影层新增轻量确定性分组规则（或 `phase_id` + `tool_category: read|search|write|exec|verify`），供 Desktop 与 TUI 共享一致的折叠结果 |
| **思路与决策卡（Decision Card）** | `decisions.list`、`facts.list`、`handoff.get`、`return_view.get` | 协议已定义 | ① 在 PM/Agent 关键拐点结构化落盘 `DecisionRecord`（结论、备选、引用 `file:line`、是否因失败转向）；② 结合 `facts.list` 版本校验实时下发 `stale: bool` |
| **行内批注与 Mid-turn Steering** | `legacy_surface`: `steer`、`follow_up`；`kiana-agent-core` Mid-turn Steering | 入口已有 | 扩展 `steer` 载荷支持可选锚点（`anchor: { kind: "decision"|"plan_step"|"diff_hunk"|"file_range", ... }`），回传结构化批注集 |
| **文件足迹 & 编辑器 Agent Gutter** | `receipts.list`、`detail.read` + 新增 `git.diff` | 部分已有 | 维护每轮/每 Work 的 `FileTouchIndex`（`read_files` / `written_hunks` + 归属 `run_id`/`decision_id`），供文件树徽标与 Monaco Gutter 渲染 |
| **Multi-file Diff 留/拒与 Undo** | 新增 `git.diff` / `git.hunk` + `kiana-tools` 原子文件操作 | 需接线 | 在本地 Daemon 落地真实工作区 Hunk 应用/回退与 10 步撤销栈（不再仅停留在前端内存态） |
| **四层验收灯与实证抽屉** | `receipts.list`、`receipts.get`、`evidence.preview`、`acceptance.get` | 协议已定义 | 接入真实命令退出码、测试项级结果与独立 Validator/Playwright 产物预览路径 |
| **Context X-Ray（上下文透视）** | `compile.report`、`memory_candidates.list`、`facts.list` | 协议已定义 | 补齐 `compile.report` 的分桶 Token 明细（rules/plan/memory/files/history）以及单条记忆临时排除/Pin 文件接口 |
| **IDE 语义跳转/诊断/大纲/搜索** | `crates/kiana-lsp`（`manager/operations.rs`、`client/refactor.rs`、`client/diagnostics.rs`）+ `rg` | Rust 库级已完备 | 在 `kiana-host` / Local Daemon 暴露 LSP 桥接端点与 `workspace.*` HTTP/WS 路由 |

---

<a id="8-分阶段施工计划u0u4与旧切片处置"></a>
## 8. 分阶段施工计划（U0–U4）与旧切片处置

### 8.1 与现有 Phase IV / R0–R6 计划的衔接关系

本规格作为 **独立 UI/UX 换壳轨道（U0–U4）** 并入 [PROJECT-MASTER-PLAN.md](../plans/PROJECT-MASTER-PLAN.md)，与核心底座止血（`R0` / `R1`）并行规划、按依赖汇合：

- **旧 UI 补丁切片明确处置（禁止继续在旧丑壳上做无用功）**：
  - **转为按本规格重构（暂停旧补丁写法）**：`W21-S4`（旧 `kiana-ui-kit` 零碎修补）、`W21-S11`（旧 `kiana-interactive` 补丁）、`W22-S13`（旧 TUI 交互补丁）、`W24-S7`（旧裸 React `desktop/ui/` 续写）。
  - **保留其底层能力、作为 U1–U3 的底座资产**：
    - `W22-S2`（`kiana-tui` 底层软折行选字/诚实剪贴板/硬件光标/NO_COLOR — 已有结果报告，继续为 U3 服务）；
    - `W21-S2` / `W22-S9` 中的 **`kiana-theme` 语法高亮与无障碍对比度内核**（保留，并在 U3 接入 JetBrains Islands + OpenCode 主题集）；
    - `W22-S3`（`kiana-lsp` 诊断与重构能力 — 已有结果报告，直接支撑 U2 全功能 IDE）；
    - `W24-S2` / `W24-S6`（`kiana-desktop-core` Sidecar 监管与 `kiana-host` 多 Space 架构 — 直接服务 U1/U2）。
  - **前置强依赖**：`R0`（在途脏树对账）与 `R1a-止血`（恢复全仓可编译）先于 U1 后端联调；U1 前端壳搬运可立即在独立目录 `desktop/ui/` 并行启动，零 Cargo 锁冲突。

### 8.2 五阶段交付里程碑（U0 → U4）

| 阶段 | 名称 | 核心交付内容 | 可判定出口 |
|---|---|---|---|
| **U0** | **契约与主题冻结**（已完成大部） | ① 定稿本规格；② 冻结 Local Daemon 新增 IDE/LSP/Git/PTY 端点 Schema 与 `DecisionRecord`/`ExecCell` 投影字段；③ 定义 `kiana-islands-dark.json` / `kiana-islands-light.json` 主题 Token；④ 同步更新 `PROJECT-MASTER-PLAN.md` 与 `NOTICE`。 | 规格获批；接口 Schema 与主题 Token JSON 冻结；旧 UI 补丁切片状态明确挂起/重映射。 |
| **U1** | **Desktop 搬壳 + 透明驾驶舱真可用闭环** | ① 将 OpenCode（MIT）`packages/ui`、`packages/session-ui` 与应用壳搬入 `desktop/ui/`（去品牌、配 `en`/`zh-CN` i18n、换装 JetBrains Islands 主题与四边 Tool Strip）；② 在 `kiana-host` / Local Daemon 接通统一 HTTP+WS/SSE 与基础 `workspace.*`/`git.*`/`terminal.*`；③ 首屏改成“选目录即可直接对话”；④ 落地 **Mission Pulse Bar + ExecCell 折叠流 + 思路/决策卡 + `@pierre/diffs` Diff 审查 + `ghostty-web` 终端 + 内联审批**。 | 浏览器 `vite dev` 与 Tauri 均能真连本地 `kiana-host`：选目录 → 发消息 → 实时看进度/思路/折叠探索/Diff/终端/审批；`check_desktop_isolation.py` 与 `check_i18n_catalog.py` PASS。 |
| **U2** | **Desktop JetBrains 全功能 IDE 闭环** | ① 集成 **Monaco Editor**（多标签/分屏/多光标/折叠/Sticky Scroll/人机并发保存冲突保护）；② 桥接 **`kiana-lsp`**（补全/Hover/定义与引用跳转/重命名/Code Actions/实时诊断/`Alt+7` Structure/`Alt+6` Problems）；③ 落地 **`Shift×2` Search Everywhere** 与全仓 `rg` 查找替换；④ 落地 **Agent Gutter 足迹 + 选中代码行内批注 + 真实 Hunk Accept/Revert/Undo + Git Blame/History + Context X-Ray + 四层验收面板**；⑤ 双键位预设（JetBrains / VS Code）。 | 真实 Rust/TS 仓库内跑通完整编码-跳转-重构-Agent 协同-审查-独立验收闭环；满足 `UI-01..07` 与 `DESK-01`。 |
| **U3** | **TUI 同构换壳与历史减负** | ① `kiana-theme` 落地 JetBrains Islands + OpenCode 主题体系；② 重构 `kiana-interactive` 视图层：1 行 Top Pulse + 主屏流式 `ExecCell` 与思路卡 + `Alt+B` 右侧 Inspector + 统一 `BottomPane`（输入/审批/提问/补全）+ `Alt+K` Command Palette + 零退出首跑向导；③ 退役旧 100KB+ 巨石 selector 与 `easter_egg_3d`/`armin` 遗留模块。 | 7 类终端矩阵 + `UX-01..03` + `CJK-01` + `UI-08..10` 真实终端实测 PASS；`check_cpo_redlines.py --strict` 零违规。 |
| **U4** | **多端联调、打包与跨端复审** | ① Tauri 打包、Sidecar 强杀只读保活 + 水位 Resync、应用内更新验签回滚；② 对照 `UI-01..12`、`DESK-01`、`ORCH-01`、`CTX-01..03`、`WORK-01`/`VER-01` 逐项真机实跑留证；③ 将同一套 OpenCode 响应式 UI 组件复用对接到独立云仓 `../kiana-cloud/web` PWA，实现桌面/终端/移动三端体验一致。 | 全套 UI/UX 门禁 PASS，纳入 Grand Gate IV（`R6`）发布证据包。 |

---

<a id="9-可判定验收标准ui-01--ui-12"></a>
## 9. 可判定验收标准（UI-01 ~ UI-12）

每项验收均须在**真实编译运行的 `kiana` / `kiana-host` / `desktop` 产物**上执行并留存命令、截图/录屏与日志证据，禁止纯 Mock 放行：

| 编号 | 验收维度 | 硬性可判定通过标准 |
|---|---|---|
| **UI-01** | **首屏零摩擦可用** | 冷启动 Desktop（含 Tauri 与 `vite dev` 直连两种方式）或 TUI：无 Key 时原地完成本机模型探测或 Key 配置；选择任意目录后 30 秒内完成首轮真实对话与代码读取，**不再出现无 Work 卡死或 `seq 0` 假死**。 |
| **UI-02** | **透明三问 10 秒可读实测** | 发起一个需修改 3+ 文件的多步任务，中途切离再切回：无需翻阅原始日志即可在 **顶部脉搏条** 看清阶段进度与活跃 Worker、在 **折叠执行流** 看清当前思路/决策卡与依据文件、在 **右侧/底部** 看清改动文件数与测试真伪状态。 |
| **UI-03** | **思路纠偏与防刷屏** | 连续 ≥10 次只读探索调用自动折叠为语义 `ExecCell`（≤3 行）；在任意思路卡或计划步提交行内纠偏，下一轮模型请求线缆层确认已注入该纠偏约束。 |
| **UI-04** | **JetBrains 全功能 IDE 核心体验** | 在真实 Rust/TS 仓库中打开 Monaco 多标签分屏：通过 `kiana-lsp` 实测 **补全、Hover、`F12` 跳定义、查找引用、`Shift+F6` 跨文件重命名、`Alt+Enter` Quick Fix、`Alt+7` Structure、`Alt+6` Problems、以及 `Shift×2` Search Everywhere 搜文件与工作区符号** 全部工作正常，且未重复派生第二套 Language Server。 |
| **UI-05** | **人机并发编辑与真实 Diff 审查** | Agent 改盘时无冲突标签平滑热刷新并亮起 Gutter 足迹；有本地未保存修改时弹出冲突选择不静默丢代码；`@pierre/diffs` 支持逻辑分组、Hunk 级真实落盘 Accept/Revert + Toast Undo，以及批量行内批注一键回传 Agent 返工。 |
| **UI-06** | **嵌入式终端与审批安全** | `ghostty-web` 多标签终端正常交互（含中文输入、真彩与链接跳行）；审批卡内联展示精确命令/路径/风险级别并带 `decision_seq` CAS，审批 `args` 敏感信息不出现在前端日志/快照，支持带意见拒绝。 |
| **UI-07** | **实证隔离与 Context X-Ray** | 测试挂或未验收时，四层状态条绝不显示 `Accepted` / 绿灯；Context X-Ray 实时展示各分桶 Token 占比，排除一条记忆或 Pin 一个文件后，经线缆层捕获证实下一轮请求已生效。 |
| **UI-08** | **Sidecar 断连只读与水位 Resync** | 运行中强杀 `kiana-host`：Desktop 不白屏不崩溃，编辑器未保存内容与批注保留，顶部切换只读恢复提示；宿主拉起后自动按 `last_seq` 补齐事件并恢复交互。 |
| **UI-09** | **TUI 同构与原生复制** | TUI 展示 Top Pulse + `ExecCell` + 思路卡 + `Alt+B` 右侧栏 + 统一 `BottomPane` + `Alt+K` 命令面板；主屏模式支持终端原生滚动与选字复制；非 CSI-u 终端危险审批与 `Tab` 带意见拒回 100% 可用。 |
| **UI-10** | **CJK 一等公民与 7 类环境** | Desktop 与 TUI 完整支持 `en` / `zh-CN` 双语（`check_i18n_catalog.py` 通过）；中文 IME 光标定位准确、中文词级 Diff 与搜索正常；TUI 通过 7 类终端矩阵冒烟。 |
| **UI-11** | **视觉与主题质量门槛** | 默认 `kiana-islands-dark` / `kiana-islands-light` 具备清晰浮岛层级与 WCAG AA ≥4.5:1 对比度，零浏览器原生裸控件/未样式化蓝字链接，支持 40+ OpenCode 主题与色盲高对比度切换。 |
| **UI-12** | **合规、隔离与红线** | `NOTICE` 完整归属 MIT/Apache-2.0 声明；全仓扫描 0 处 OpenCode 品牌/遥测/外链残留；`check_desktop_isolation.py`、`check_cpo_redlines.py --strict`、`check_architecture.py` 全部通过。 |


---

<a id="10-工程细则jetbrains-islands-精确-token-与-kiana-theme-兼容规范"></a>
## 10. 工程细则：JetBrains Islands 精确 Token 与 `kiana-theme` 兼容规范

### 10.1 Desktop 主题 JSON（兼容 OpenCode 主题引擎 + 浮岛语义扩展）

`desktop/ui/src/kit/theme/themes/kiana-islands.json` 作为默认主题单一真源（直接兼容 OpenCode `theme/resolve.ts` 结构，追加 `--kiana-*` 浮岛与透明驾驶舱语义变量）：

```json
{
  "id": "kiana-islands",
  "name": "Kiana Islands",
  "dark": {
    "palette": {
      "neutral": "#191A1C",
      "ink": "#DFE1E5",
      "primary": "#3574F0",
      "success": "#57965C",
      "warning": "#D29922",
      "error": "#E05252",
      "info": "#6B9BFA",
      "interactive": "#3574F0",
      "diffAdd": "#2B4631",
      "diffDelete": "#4C2528"
    },
    "overrides": {
      "kiana-canvas": "#191A1C",
      "kiana-island": "#1E1F22",
      "kiana-island-elevated": "#25272B",
      "kiana-island-border": "#2E3035",
      "kiana-island-radius": "8px",
      "kiana-island-gap": "6px",
      "kiana-strip-bg": "#191A1C",
      "kiana-strip-active-bg": "#2B2D30",
      "kiana-text-strong": "#ECEEF2",
      "kiana-text-base": "#BCBEC4",
      "kiana-text-muted": "#868A91",
      "kiana-text-subtle": "#5A5D63",
      "kiana-focus-ring": "#3574F0",
      "kiana-pulse-thinking": "#6B9BFA",
      "kiana-pulse-executing": "#3574F0",
      "kiana-pulse-verifying": "#9876AA",
      "kiana-pulse-waiting": "#D29922",
      "kiana-pulse-verified": "#57965C",
      "kiana-pulse-failed": "#E05252",
      "kiana-decision-bg": "rgba(53, 116, 240, 0.08)",
      "kiana-decision-border": "rgba(107, 155, 250, 0.30)",
      "kiana-gutter-agent-add": "#57965C",
      "kiana-gutter-agent-mod": "#3574F0",
      "kiana-gutter-agent-stale": "#D29922"
    }
  },
  "light": {
    "palette": {
      "neutral": "#ECEEF2",
      "ink": "#1C1E21",
      "primary": "#2F65E0",
      "success": "#2E7D32",
      "warning": "#B26A00",
      "error": "#C62828",
      "info": "#2F65E0",
      "interactive": "#2F65E0",
      "diffAdd": "#DAFBE1",
      "diffDelete": "#FFEBE9"
    },
    "overrides": {
      "kiana-canvas": "#ECEEF2",
      "kiana-island": "#FFFFFF",
      "kiana-island-elevated": "#F7F8FA",
      "kiana-island-border": "#DFE2E8",
      "kiana-island-radius": "8px",
      "kiana-island-gap": "6px",
      "kiana-strip-bg": "#ECEEF2",
      "kiana-strip-active-bg": "#E1E5ED",
      "kiana-text-strong": "#111315",
      "kiana-text-base": "#2E3238",
      "kiana-text-muted": "#5F6672",
      "kiana-text-subtle": "#8C93A0",
      "kiana-focus-ring": "#2F65E0",
      "kiana-pulse-thinking": "#2F65E0",
      "kiana-pulse-executing": "#1F56D0",
      "kiana-pulse-verifying": "#7B4EA0",
      "kiana-pulse-waiting": "#B26A00",
      "kiana-pulse-verified": "#2E7D32",
      "kiana-pulse-failed": "#C62828",
      "kiana-decision-bg": "rgba(47, 101, 224, 0.06)",
      "kiana-decision-border": "rgba(47, 101, 224, 0.28)",
      "kiana-gutter-agent-add": "#2E7D32",
      "kiana-gutter-agent-mod": "#2F65E0",
      "kiana-gutter-agent-stale": "#B26A00"
    }
  }
}
```

### 10.2 Rust 侧 `kiana-theme` 零破坏兼容扩展约束

核查 [crates/kiana-theme/src/theme_tokens.rs](../../crates/kiana-theme/src/theme_tokens.rs) 确认：现有 56 个 `ThemeToken::ALL` 声明顺序已冻结为 Schema 下标基准。U3 落地透明驾驶舱与 Islands 主题时必须遵守：

1. **严禁重排或删除既有 56 个 token**；
2. 仅在数组末尾追加**可选增量 token**（全部自带同 Slot 的必填 `fallback`，保证 100% 既有用户主题 JSON 零报错加载）：

| 新增 Token | Slot | 同槽 Fallback | 用途 |
|---|---|---|---|
| `islandBg` | Background | `selectedBg` | TUI 浮岛/右侧 Inspector 面板背景 |
| `pulseBg` | Background | `selectedBg` | 顶部 1 行 Mission Pulse Strip 背景 |
| `decisionAccent` | Foreground | `accent` | 思路/决策卡边框与标题高亮 |
| `decisionBg` | Background | `selectedBg` | 思路/决策卡柔和底色 |
| `execCellMuted` | Foreground | `muted` | 折叠态 Codex `ExecCell` 摘要行 |
| `verifyPassed` | Foreground | `success` | 四层验收灯通过色 |
| `verifyPending` | Foreground | `warning` | 四层验收灯待验/等待审批色 |
| `staleBadge` | Foreground | `warning` | 事实/文件引用 `[STALE]` 徽标色 |

3. 新增内置主题文件：`islands-dark.json`（TUI 默认推荐）、`islands-light.json`、以及从 OpenCode MIT 主题转换的精选内置套系（`catppuccin`、`tokyonight`、`github-dark/light`、`nord`、`daltonized-dark/light`、`high-contrast`）。

---

<a id="11-工程细则opencode-mit-逐包搬运映射与依赖边界"></a>
## 11. 工程细则：OpenCode（MIT）逐包搬运映射与依赖边界

### 11.1 精确搬运与裁剪表

来源：`reference_project/opencode/`（MIT）。搬运目标：`desktop/ui/`（独立 SolidJS + Vite + Tailwind v4 前端工程，零改动根 `Cargo.toml`）。

| 上游路径 | 处理方式 | 目标路径 (`desktop/ui/src/`) | 裁剪与改造要求 |
|---|---|---|---|
| `packages/ui/src/{theme,styles,icons,components,data-display,feedback,forms,layout,navigation,overlays,typography}` | **搬运 + 去品牌** | `src/kit/` | 移除 OpenCode/SST logo 与 `opencode.ai` schema 外链；接入 `kiana-islands.json` 为默认主题；保留 `.lab.tsx` 供组件 6 态画布验收 |
| `packages/session-ui/src/{components,pierre,timeline,tools,message}` | **搬运 + 接 Kiana 类型** | `src/session/` | 保留 `@pierre/diffs`、`line-comment`、Markdown 缓存渲染、Tool 折叠卡；将消息/工具数据模型替换为 Kiana 统一事件模型（支持 `ExecCell` 与 `DecisionCard`） |
| `packages/app/src/{shell,composer,workspaces,settings}` | **择优移植骨架** | `src/ide/` + `src/cockpit/` | 复用侧栏折叠动画、标签页管理、Composer 批注引用、`@pierre/trees` 文件树、`ghostty-web` 终端包装；**彻底移除** OpenCode Server/SDK/Plugin/Sentry/Telemetry 代码 |
| `packages/ui/src/theme/themes/*.json` | **搬运精选** | `src/kit/theme/themes/` | 保留 MIT 归属，替换 `oc-2.json` 标识，默认加载 `kiana-islands.json` |
| `@sentry/*`, `@opencode/client`, `@opencode/schema`, `@opencode/plugin`, `@opencode/gui-plugins`, `effect`, `qr-scanner`, `knobs`, `@hona/strobe` | **全部剔除** | — | 严禁带入 Kiana `desktop/ui/package.json` |

### 11.2 `desktop/ui/` 目标目录树与核心依赖

```text
desktop/ui/
├── package.json              # SolidJS 1.9 + Tailwind v4 + Monaco + @pierre/{diffs,highlights,trees} + ghostty-web
├── vite.config.ts            # 支持独立浏览器 vite dev（直连 VITE_KIANA_DAEMON_URL）与 Tauri 构建
├── src/
│   ├── main.tsx              # 自动探测 Tauri (get_daemon_endpoint) 或浏览器 dev 环境变量
│   ├── api/
│   │   ├── kianaClient.ts    # HTTP + SSE/WS 统一客户端（/events/ticket、last_seq Resync、断连只读保护）
│   │   ├── lspBridge.ts      # Monaco ↔ kiana-host LSP WebSocket JSON-RPC 适配层
│   │   └── types.ts          # 协议 v3 + IDE API v1 强类型定义
│   ├── state/
│   │   ├── spaceStore.ts     # 多 Space / Worktree / 文件树 / Git 状态
│   │   ├── editorStore.ts    # 多标签 / 分屏布局 / 脏态 / ETag 冲突状态机
│   │   ├── cockpitStore.ts   # Mission Pulse / Plan DAG / ExecCell / DecisionCard / Acceptance / Context X-Ray
│   │   └── keymapStore.ts    # JetBrains (默认) / VS Code 双键位映射引擎
│   ├── kit/                  # 搬运自 OpenCode packages/ui 的基础组件与主题引擎
│   ├── session/              # 搬运自 OpenCode packages/session-ui 的 Diff/批注/Markdown/时间线原语
│   ├── cockpit/              # Kiana 四层透明驾驶舱一等公民组件（均配 .lab.tsx）
│   │   ├── MissionPulseBar.tsx
│   │   ├── PlanDagDrawer.tsx
│   │   ├── ExecCellGroup.tsx
│   │   ├── DecisionCard.tsx
│   │   ├── InlineApprovalCard.tsx
│   │   ├── FourLayerAcceptance.tsx
│   │   └── ContextXRayPanel.tsx
│   ├── ide/                  # JetBrains Islands 全功能 IDE 壳与工作区
│   │   ├── WorkbenchShell.tsx       # 四边 Tool Window Strip + 三套布局预设 + 拖拽分屏
│   │   ├── editor/MonacoHost.tsx    # Monaco 封装 + Agent Gutter 足迹 + 并发保存冲突条 + 选中代码操作条
│   │   ├── search/SearchEverywhere.tsx  # Shift×2 全局模糊检索（All/Files/Symbols/Works/Actions/Settings）
│   │   ├── search/WorkspaceSearch.tsx   # Cmd+Shift+F/R 全仓 rg 查找与替换
│   │   ├── panels/ProblemsVerifyPanel.tsx
│   │   ├── panels/ChangesDiffPanel.tsx
│   │   ├── panels/StructurePanel.tsx
│   │   └── panels/TerminalPanel.tsx     # ghostty-web 多标签真终端
│   └── i18n/
│       ├── en.json           # 严格匹配 scripts/check_i18n_catalog.py
│       └── zh-CN.json
└── tests/
    ├── unit/                 # Store / 状态机 / 协议解析 / ETag 冲突 / 键位单测
    └── e2e/                  # Playwright 真实 kiana-host 金链路 + 关键界面视觉截图回归
```

### 11.3 品牌清零与合规自动扫描规则

在 `desktop/ui/` 引入静态校验（可并入 CI）：生产源码与构建产物中零匹配 `opencode\.ai|@opencode/|sst\.dev|sentry\.io|OpenCode`（除明确标注来源的 `NOTICE` 文件外）。

---

<a id="12-工程细则local-daemon-httpws-协议与透明事件精确契约"></a>
## 12. 工程细则：Local Daemon HTTP/WS 协议与透明事件精确契约

### 12.1 `kiana-host` HTTP 模式启动握手与 Tauri CSP 精确配置

- **CLI 扩展**（[crates/kiana-host/src/cli.rs](../../crates/kiana-host/src/cli.rs)，完全兼容现有 `--protocol wp21` 与 `--protocol acp`）：
  ```text
  kiana-host --protocol http --listen 127.0.0.1:0 --token-env KIANA_HOST_TOKEN --print-ready-json [--cwd <path>] [--log <path>]
  ```
- **就绪握手帧（stdout 首行 JSONL）**：
  ```json
  {
    "ok": true,
    "protocol": "kiana-local-http-v1",
    "base_url": "http://127.0.0.1:49213",
    "ws_url": "ws://127.0.0.1:49213",
    "pid": 28419,
    "protocol_schema": 3,
    "capabilities": ["rpc_v3", "workspace_fs", "lsp_bridge", "git_ops", "pty_terminal"]
  }
  ```
- **Tauri 侧职责**：`desktop/src-tauri` 生成 32 字节随机 hex Token 写入子进程环境 `KIANA_HOST_TOKEN`，读到首行握手帧后通过单一受控 command `get_daemon_endpoint()` 返回 `{ base_url, ws_url, token }` 给前端；前端先用 `POST /events/ticket` 换取 30 秒单次票据建立 `WS /events?ticket=...&from_seq=...`。
- **更新后的 Tauri CSP**（[desktop/src-tauri/tauri.conf.json](../../desktop/src-tauri/tauri.conf.json)）：
  ```text
  default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self' data:; img-src 'self' data: blob:; worker-src 'self' blob:; connect-src ipc: http://ipc.localhost https://ipc.localhost http://127.0.0.1:* ws://127.0.0.1:*; object-src 'none'; base-uri 'none'; frame-ancestors 'none'
  ```
  > 注：Monaco Editor 语法着色/定位样式与 Worker 需 `'unsafe-inline'`（仅限 `style-src`，严禁放开 `script-src`）及 `worker-src 'self' blob:`；所有网络外联仍由后端受管代理发起，WebView 禁止直连任何公网域名。

### 12.2 新增 IDE 工作区 REST / WS 端点契约

全部端点要求 `Authorization: Bearer <token>` 与回环 `Origin` 校验，路径参数经规范化后必须严格位于已注册 `space_id` 根目录内（越界统一返回 `403 E_PATH_OUTSIDE_WORKSPACE`）。

| 路由 | 请求体 / 查询参数 | 响应结构要点 |
|---|---|---|
| `GET /api/v1/spaces` | — | `[{ space_id, root_path, name, git_branch, is_worktree, trusted, active_work_uid, lsp_statuses }]` |
| `POST /api/v1/spaces/open` | `{ path, create_worktree?: { base_ref, branch } }` | 返回新/已有 `SpaceInfo`（并自动探测 `WorkspaceTrust` 状态；未信任仓标记 `trusted: false`） |
| `GET /api/v1/spaces/:id/tree` | `?path=&depth=2&include_ignored=false` | 树节点含 `path`, `kind`, `size`, `git_status`, `agent_touch` (`"read"\|"modified"\|"conflict"\|"verified"\|null`) |
| `GET /api/v1/spaces/:id/file` | `?path=src/auth.rs` | `{ path, content, encoding, eol, etag, language_id, size_bytes, truncated, agent_hunks: [...] }` |
| `PUT /api/v1/spaces/:id/file` | `{ path, content, expected_etag }` | 原子写盘并返回新 `etag`；若磁盘已被 Agent 或外部修改导致 ETag 不匹配，返回 `409 E_ETAG_CONFLICT` + `{ disk_content, disk_etag }` 供三向合并 |
| `POST /api/v1/spaces/:id/file-ops` | `{ op: "mkdir"\|"create"\|"rename"\|"delete", path, to_path? }` | 执行安全文件操作并推送 `workspace.fs_changed` 事件 |
| `GET /api/v1/spaces/:id/search` | `?q=&regex=false&case=false&glob=&limit=500` | 基于 `rg` 的分组匹配结果 `[{ path, matches: [{ line, col, preview, submatches }] }]` |
| `POST /api/v1/spaces/:id/replace` | `{ q, replacement, files?, expected_etags, dry_run }` | 原子多文件替换，返回 `undo_token` 支持一键全量撤回 |
| `WS /api/v1/spaces/:id/lsp` | 首帧 `{ language_id, uri }` 或按文件 URI 自动路由至 `LspManager` | 透明转发标准 LSP JSON-RPC 2.0 请求/通知（复用 `crates/kiana-lsp` 现有进程池），主动推送 `textDocument/publishDiagnostics` |
| `GET /api/v1/spaces/:id/git/status` | — | `{ branch, ahead, behind, changelists: [{ id, label, work_uid?, files: [...] }] }` |
| `GET /api/v1/spaces/:id/git/diff` | `?scope=worktree\|staged\|work:<uid>&group=logical\|tree` | `{ groups: [{ title, summary, files: [{ path, old_path?, status, additions, deletions, patch, hunks, verified }] }] }` |
| `POST /api/v1/spaces/:id/git/hunk` | `{ path, hunk_id, action: "accept"\|"revert"\|"stage"\|"unstage" }` | 真实修改工作区/暂存区并返回 `{ ok: true, undo_id }`；配 `POST .../git/undo { undo_id }` |
| `GET /api/v1/spaces/:id/git/blame` | `?path=src/auth.rs` | 按行范围返回 `{ start_line, end_line, sha, author, timestamp, summary }` |
| `POST /api/v1/spaces/:id/git/commit` | `{ message, files, run_secret_shield: true }` | 先过 Secret Shield 扫描，拦截到密钥时返回 `422 E_SECRET_DETECTED` + 命中位置 |
| `POST /api/v1/spaces/:id/terminals` + `WS .../terminals/:tid` | `{ cwd?, cols, rows, kind: "shell"\|"bg_task", task_id? }` | 二进制/JSON 帧传输 PTY I/O、`{ type: "resize", cols, rows }` 与 `{ type: "exit", code }` |

### 12.3 透明驾驶舱实时增量事件契约（复用 `/events` 水位流）

所有透明视图均经统一 `seq` 递增事件流投影（Desktop 与 TUI 消费同一 Rust 结构体，序列化走 `kiana-json`）：

```json
// 1. 语义阶段与 Codex 风格 ExecCell 聚合更新
{
  "seq": 412,
  "type": "cockpit.exec_cell",
  "space_id": "sp_01",
  "work_uid": "wk_auth",
  "run_id": "run_03",
  "phase_id": "ph_explore_1",
  "phase_title": "探索鉴权刷新链路",
  "cell_id": "cell_07",
  "category": "explore",
  "status": "running",
  "counts": { "files_read": 6, "searches": 2, "lsp_queries": 1 },
  "current_target": "src/auth/refresh_guard.rs",
  "elapsed_ms": 6400,
  "items": [
    { "tool": "read", "target": "src/auth/refresh_guard.rs:1-120", "status": "ok", "ms": 18 }
  ]
}

// 2. 结构化「思路与决策卡」（解决“思路如何”）
{
  "seq": 415,
  "type": "cockpit.decision",
  "decision_id": "dec_09",
  "work_uid": "wk_auth",
  "run_id": "run_03",
  "summary": "选用按用户分片的单飞刷新锁，不修改 TokenStore 公开签名",
  "rejected_alternatives": ["全局 RwLock：会阻塞单线程 LocalSet"],
  "evidence_refs": [
    { "path": "src/auth/refresh_guard.rs", "start_line": 41, "end_line": 58, "file_rev": "sha256:...", "stale": false }
  ],
  "pivot": { "attempt": 2, "previous_failed_because": "test_refresh_race 触发重复签发" },
  "steerable": true
}

// 3. 文件足迹与 Monaco Gutter 装饰更新（解决“干了什么”）
{
  "seq": 419,
  "type": "cockpit.file_touch",
  "space_id": "sp_01",
  "work_uid": "wk_auth",
  "path": "src/auth/refresh_guard.rs",
  "touch": "modified",
  "hunks": [
    { "start_line": 42, "end_line": 45, "kind": "modify", "worker": "W1", "step_label": "Step 3", "decision_id": "dec_09", "summary": "接入单飞锁与 epoch 校验" }
  ]
}

// 4. Context X-Ray 分桶报告（解决“脑子里装着什么”）
{
  "seq": 420,
  "type": "cockpit.context_xray",
  "context_revision": 14,
  "window_limit": 200000,
  "total_tokens": 68420,
  "cache_hit_ratio": 0.78,
  "buckets": [
    { "kind": "rules", "tokens": 4200, "items": [{ "id": "AGENTS.md", "pinned": true }] },
    { "kind": "plan", "tokens": 1850, "items": [{ "id": "goal_contract", "pinned": true }] },
    { "kind": "memory", "tokens": 2100, "items": [{ "id": "mem_12", "scope": "ProjectShared", "stale": false, "excludable": true }] },
    { "kind": "files", "tokens": 34200, "items": [{ "path": "src/auth/refresh_guard.rs", "tokens": 3100, "stale": false }] },
    { "kind": "history", "tokens": 26070, "items": [] }
  ]
}
```

- **带锚点的行内纠偏（`POST /rpc` `method: "steer"` 扩展）**：
  ```json
  {
    "method": "steer",
    "params": {
      "session_id": "sess_01",
      "text": "不要改旧 TokenStore 签名，用内部 adapter 兼容",
      "anchors": [
        { "kind": "decision", "decision_id": "dec_09" },
        { "kind": "file_range", "path": "src/auth/refresh_guard.rs", "start_line": 41, "end_line": 58 }
      ]
    }
  }
  ```

---

<a id="13-工程细则monaco--kiana-lsp-桥接并发冲突状态机与双键位映射"></a>
## 13. 工程细则：Monaco ↔ `kiana-lsp` 桥接、并发冲突状态机与双键位映射

### 13.1 Monaco ↔ `kiana-lsp` 共享池桥接规范

- **文档生命周期同步**：Monaco 打开标签页时发送 `textDocument/didOpen`，编辑防抖 120ms 发送增量 `textDocument/didChange`，保存触发 `PUT /file` + `textDocument/didSave` 并等待 `kiana-lsp::wait_for_diagnostics_stable`，关闭标签页且无其他分屏引用时发送 `textDocument/didClose`。
- **单实例共享保护**：当 Agent 修改磁盘文件而 Monaco 正打开同一文件时，后端 `LspManager` 通过文件版本单调递增协调，不会把未保存的编辑器脏缓冲区覆盖回磁盘，也不会派生第二套 `rust-analyzer`。
- **LSP 能力全映射**：
  - `registerCompletionItemProvider` → `textDocument/completion` + `completionItem/resolve`
  - `registerHoverProvider` → `textDocument/hover`
  - `registerDefinitionProvider` / `registerTypeDefinitionProvider` / `registerImplementationProvider` / `registerReferenceProvider` → 对应 LSP 请求
  - `registerDocumentSymbolProvider` → `Alt+7` Structure 树 + 顶栏面包屑
  - `registerRenameProvider` → `Shift+F6` 调用 `prepare_rename` + `rename` 并通过多文件确认卡应用 `WorkspaceEdit`
  - `registerCodeActionProvider` → `Alt+Enter` 灯泡 Quick Fix
  - `workspace/symbol` → 接入 `Shift×2` Search Everywhere 的 `Symbols` 标签

### 13.2 人机并发编辑保存冲突状态机

```text
[Clean (etag=E1)]
   ├── 用户编辑 ──────────────────────────► [Dirty (base=E1)]
   │                                           ├── 用户保存 (PUT expected=E1) ──► 200 (E2) ──► [Clean (E2)]
   │                                           └── 收到 fs_changed (disk=E2) ──► [Conflict (local vs disk=E2)]
   │                                                                               ├─ 选“加载 Agent 版” ──► [Clean (E2)]
   │                                                                               ├─ 选“保留我的版” ────► [Dirty (base=E2)]
   │                                                                               └─ 选“三向合并” ──────► Diff 合并后保存
   └── 收到 Agent fs_changed (disk=E2) ──► 静默热刷新内容 + 点亮 Agent Gutter 足迹 ──► [Clean (E2)]
```

### 13.3 双键位预设对照表（JetBrains 默认 / VS Code 可选）

| 高频操作 | JetBrains 预设（默认） | VS Code 预设 |
|---|---|---|
| Search Everywhere（全能搜） | `Shift×2` / `Cmd/Ctrl+K` | `Cmd/Ctrl+P` / `Cmd/Ctrl+Shift+P` |
| 全仓查找 / 替换 | `Cmd/Ctrl+Shift+F` / `Cmd/Ctrl+Shift+R` | `Cmd/Ctrl+Shift+F` / `Cmd/Ctrl+Shift+H` |
| 跳转定义 / 查找引用 | `Cmd/Ctrl+B` / `Alt+F7` | `F12` / `Shift+F12` |
| 语义重命名 / Quick Fix | `Shift+F6` / `Alt+Enter` | `F2` / `Cmd/Ctrl+.` |
| 最近文件 / 历史前进后退 | `Cmd/Ctrl+E` / `Cmd/Ctrl+Alt+←/→` | `Cmd/Ctrl+Tab` / `Alt+←/→` |
| Project / Works / Problems / Structure / Changes / Terminal | `Alt+1` / `Alt+2` / `Alt+6` / `Alt+7` / `Alt+9` / `Alt+F12` | `Cmd/Ctrl+Shift+E` / `G` / `M` / `` Ctrl+` `` |
| 选中代码问 Agent / 行内改写 / 加批注 | `Cmd/Ctrl+L` / `Cmd/Ctrl+I` / `Cmd/Ctrl+Shift+M` | 同左 |
| 切换三套布局预设（双焦点 / 专注 IDE / 多 Work 指挥） | `Cmd/Ctrl+Shift+1` / `2` / `3` | 同左 |

---

<a id="14-工程细则tui-文件级重构清单bottompane-状态机与巨石退役路径"></a>
## 14. 工程细则：TUI 文件级重构清单、`BottomPane` 状态机与巨石退役路径

### 14.1 `crates/kiana-interactive/src/` 模块重组清单

为遵守 `check_architecture.py` 单文件 ≤ 600 生产行与单函数 ≤ 120 行的新增红线，U3 重构按小文件拆分：

| 分类 | 文件路径 | 职责 / 处置说明 |
|---|---|---|
| **新增核心视图** | `src/cockpit/pulse_bar.rs` | 1 行 Top Pulse Strip（目标/阶段/6 态灯/Worker 与审批计数/Context%/费用；60 列渐进裁剪） |
| **新增核心视图** | `src/cockpit/exec_cell.rs` | Codex 风格探索折叠单元（同批次只读工具聚合、展开/折叠切换、动态 spinner） |
| **新增核心视图** | `src/cockpit/decision_card.rs` | 结构化「思路与决策卡」（结论、舍弃理由、文件行号、`[STALE]`、`[s]` 快速纠偏） |
| **新增核心视图** | `src/cockpit/inspector_drawer.rs` | OpenCode 风格右侧信息栏（`Alt+B` 开关，≥110 列自动适配；展示 Plan 勾选、Changes `+N/-M`、四层验收灯、Context 构成） |
| **新增核心视图** | `src/cockpit/bottom_pane.rs` | Codex 风格统一底部交互槽状态机（详见 §14.2） |
| **新增核心视图** | `src/cockpit/command_palette.rs` | `Alt+K` 统一模糊检索面板（切模型/主题/Work/会话/设置/Hooks/MCP/Context X-Ray） |
| **保留并精简** | `src/chat_viewport.rs`、`src/tui_renderer/`、`src/workbench/`、`src/components/{assistant_message,user_message,tool_execution,bash_execution,custom_editor,first_time_setup}.rs` | 保留与 `kiana-tui`、`kiana-session`、`check_i18n_catalog.py`（`workbench/operations/i18n.rs`）的接口，切换消费新 Theme Token 与 `ExecCell`/`BottomPane` |
| **分批退役（U3-S3）** | `components/easter_egg_3d.rs` (156KB)、`components/armin.rs` (46KB)、`components/earendil_announcement.rs` (7KB) | 与产品核心无关的历史遗留彩蛋，直接移除并清理无用引用 |
| **被 `CommandPalette` + `BottomPane` 替代后退役** | `components/settings_selector.rs` (137KB)、`components/tree_selector.rs` (145KB)、`components/session_selector.rs` (135KB)、`components/config_selector.rs` (112KB)、`components/permissions_dialog.rs` (94KB)、`components/tasks_dialog.rs` (75KB) | 待新 `CommandPalette` 与 `BottomPane` 100% 覆盖其有效功能并通过回归测试后下线，净减 >700KB 历史维护债 |

### 14.2 统一 `BottomPane` 交互状态机

底部槽同一时刻只激活一种模式，优先级由高到低抢占（低优状态挂起并在高优结束后恢复，绝不叠多层模态框）：

```text
优先级 1: FirstRunWizard    （无任何模型/Key 时原地探测 Ollama 或粘贴 Key，零退出）
优先级 2: ApprovalCard      （高危/常规审批：非 CSI-u 通用键 y/a/n + Tab 切入带意见拒回）
优先级 3: AskUserCard       （PM 澄清问题 / 置信度低时的选项与自由输入）
优先级 4: SteerInput        （按 [s] 针对特定思路卡/计划步插话纠偏）
优先级 5: Composer          （默认态：支持 / 斜杠命令、@ 文件模糊补全、多行粘贴防抖、Ctrl+P 提示增强）
```

### 14.3 主屏与备用屏自动协同规则

- **默认主屏流式模式**：输出按块写入主屏滚动缓冲，终端原生滚轮、触控板与鼠标划词复制 100% 原生可用；顶部/底部状态通过紧凑重绘维持无闪烁。
- **按需切入备用屏**：用户按 `Alt+B` 展开右侧 Inspector、或打开全屏 Side-by-Side Diff 审阅、或打开 `Alt+K` 预览长列表时进入备用屏（自动启用 `W22-S2` 的 `softWrap`/`noSelect` 智能选字与诚实剪贴板），退出视图即平滑回到主屏流式上下文。
