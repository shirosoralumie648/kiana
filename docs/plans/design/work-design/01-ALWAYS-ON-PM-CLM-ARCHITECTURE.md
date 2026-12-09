# Kiana Work v2 架构设计：Always-On 自进化主 PM + CLM 活工作台 + System-1 门控（v2.3 FINAL 封版）

> 2026-12-01 · **v2.3 FINAL**（已完成一阶 + 二阶 + 三阶前沿反例压力测试，**设计彻底封版，后续严格按“单因子递进消融”以实测数据驱动增删**）
>
> **定位**：将 Kiana Work 从“单会话手动 `/work focus` 文件夹隔离”和“静态机械 4-Zone/单兵优先”路线，正式对齐到 **Always-On 自进化领导层主 PM + 提示词分化的 Sub-PM / Sub-Agent + 独立 Memo/Context Agent（CLM 活工作台）+ Jev 风格 System-1 决策门控**，并针对前缀缓存经济学、上下文坍缩、失效遵从断崖、多代理木桶效应、动态语言语义冲突、技能库路由碰撞、记忆投毒与脱敏绕过、延迟删失漂移、自我反驳盲区、打扰成本与跨组件负干扰做了完整封口。
>
> **参考输入**：
> - 本地材料：[用户原始设计想法总览](../../../archive/Kiana_Work_设计想法总览.md) · [历史修订单](00-DYNAMIC-AMENDMENT.md) · [三方实测用量与缓存诊断](../../logs/three-way-formal-usage.md)
> - 正向范式：`arXiv:2609.37725` (*Context Language Models*) · `arXiv:2609.23986` (*Jev-Mem*) · `arXiv:2609.26550` (*JEV-as-a-Judge*) · `arXiv:2611.16937` (*Loop-Triggered Routing*) · `arXiv:2610.05281` (*Concord*)
> - 一阶防坑依据：*Context Has a Price* (Nov 2026) · *TokenPilot* (EMNLP 2026) · *CONTINUUM* (ICLR 2026) · *ACE* (2025/2026) · `arXiv:2610.31778` (*Compaction-Friendly*) · `arXiv:2609.00243` (*Invalidation Contracts*) · `arXiv:2611.17520` (*Only as Safe as the Weakest Agent*) · *CodeCRDT* (2025/2026) · *Airlock* (Nov 2026) · `arXiv:2610.25858` (*Are Self-Evolving Agents Continual Learners?*) · `arXiv:2608.11888` (*Agent Skills Can Be Harmful*) · *Skill++* (Oct 2026) · *KEEL* (Oct 2026) · `arXiv:2512.16962` (*MemoryGraft*) · *Semantic Norm Drift* (2026)
> - 二阶补漏依据：`arXiv:2505.23643` (*FIDES*) · `arXiv:2607.24625` (*APPA*) · `arXiv:2610.05640` (*Can CaMeLs Talk?*) · *The Limits of IFC Enforcement for Agentic Systems* (Nov 2026) · *Conformal Cascade* (Jul 2026) · *Conformalized LLMs under Configuration Shift* (Aug 2026) · *CS-WCP* (2026) · *NP-Bench* / *AgenticFlict* / *ACG* (2026) · *Proactivity-Gym* / *UserVille* / *Do Proactive Agents Really Need an LLM to Decide When to Wake?* (2025–2026)
> - 三阶封口依据：`arXiv:2609.07251` (*ACI Under Delayed Feedback*) · `arXiv:2608.07139` (*Online Conformal Prediction Beyond Feedback / OCPQ*) · *On the Relative Security of Prompt Injection* (Isabelle/HOL, 2026) · *Beyond the Patch* (2026) · *FGSE* (Nov 2026) · *DoVer* (Dec 2025) · *Passes Alone, Fails Together* / *ParallACT* (2026) · *More Is Not Always Better: Cross-Component Interference in LLM Agent Scaffolding* (May 2026) · *How Much of a Harness Does a Strong Agent Need?* (Sept 2026) · *Single-Agent LLMs Outperform Multi-Agent Under Equal Thinking Token Budgets* (Apr 2026)

---

## 1. 设计目标与核心理念

### 1.1 解决什么根本问题
当前主流 Coding Agent（Codex CLI / Claude Code）以及 Kiana 第一版 Work 仍有三个本质瓶颈：
1. **单兵长上下文退化**：主 Agent 亲自读几万行源码、跑满屏 Bash 日志，上下文迅速膨胀变脏，偏弱/便宜模型（如 Flash 类模型）在长工程与多任务场景下极易失焦或遗忘早期红线。
2. **被动追加日志（Append-Only Transcript）**：历史消息只能往后追加、满了就一刀切压缩，既无法主动整理桌面，也很难在“上午做 A → 插队做 B → 下午回 A”的日常工作流里做到用户无感切换（手动敲 `/work use` / `--resume` 仍有心智负担）。
3. **重型模型堵在控制面**：把“这条消息属于哪个项目、要不要翻旧记忆、有没有陷入死循环、工作台要不要瘦身”这类高频结构化判别全压给昂贵的生成式推理模型，慢、贵且容易因为“不知道自己不知道”而漏查。

### 1.2 五条核心架构铁律
1. **领导层与执行层分离，且敬畏木桶效应**：主 PM（Master PM）长期在线，仿照 **PMP 项目管理**只负责立项、范围/红线管理、WBS 拆解、动态派工、风险与变更控制、验收拍板；脏活累活下沉给提示词分化的 Sub-PM / Sub-Agent，主 PM 保留极窄的**只读外科手术式兜底查证权**（`peek_source` / `peek_artifact`）。同时不迷信“主 PM 强模型 + 下属随便弱模型”，按任务关键度匹配执行层模型能力。
2. **执行层同引擎、靠提示词分化**：Sub-PM、调研员（Scout）、开发员（Builder）、独立质检员（Verifier）全部复用同一套 `kiana-agent-core` 执行循环，差异只在系统提示词、工具白名单、隔离模式与思考档位。
3. **红线、过期事实与污点边界交给 Rust 硬约束，不指望 LLM 自觉遵守**：合同条款与符号契约由 Rust 直出、禁止 LLM 缩写；过期事实**物理撤出正文**而非仅贴 `[STALE]` 标签；外部不可信文本走**污点追踪 + 结构化脱敏通道**，既防 *MemoryGraft* 洗白投毒，又防 *Label Creep* 把自进化卡死。
4. **CLM 活工作台 = 增量条目维护 + Epoch 保缓存 + 混合召回**：借鉴 `arXiv:2609.37725` 将主 PM 上下文建模为可编辑工作台（`workbench.md`），由 **主 PM 自身 + 独立 Memo/Context Agent** 共同维护；通过**低频 Epoch 重编**保住 95%+ KV Prefix Cache，通过**现象/假设分栏 + `refute_item`**防止回音室污染，通过**短红线内联 + 长背景带触发标签指针**避免弱模型懒加载断链。
5. **System 1 共形弃权门控 + 混合主动权安静分级**：可插拔 **`DecisionGate`**（优先 Jev API）在门口 <100ms 并行判别，用**在线共形预测集合**替代脆弱的固定阈值，拿不准立刻弃权交主 PM；Always-On 主 PM 严格遵守**三级安静度（L0/L1/L2）与打扰成本 $\theta$**，不把老板烦死。

---

## 2. 整体四层架构

```mermaid
flowchart TB
    User["用户（老板）<br/>CLI / TUI / Desktop 统一常驻对话入口<br/>L0 静默 / L1 微提示 / L2 节流请示"] <--> Gate

    subgraph S1["System-1 控制面（<100ms 门口哨兵 + 0ms Rust 硬规则）"]
        Gate["DecisionGate<br/>优先 Jev API · 可降级 Flash/规则<br/>4 项并行判别 + 在线共形集合弃权"]
        Rules["Rust 本地事件过滤与硬规则<br/>增量高水位 · 过期事实物理撤出 · 批量唤醒过滤"]
    end

    subgraph L1["领导层（Always-On 主 PM · kiana-host 常驻）"]
        PM["Master PM Agent<br/>PMP 拆解/派工/变更/拍板<br/>只读兜底 peek_source"]
        WB["CLM 活工作台 workbench.md（4K–10K）<br/>Zone A 铁打硬槽 + Zone B 增量笔记（现象/假设分栏）"]
        Evo["自进化 SkillCard 库（双阶段转正）<br/>结构化脱敏 · Verifier 门控 · Skill++ 排他边界"]
        PM <--> WB
        PM <--> Evo
    end

    subgraph L2["参谋与记忆层（独立 Memo/Context Agent）"]
        Memo["Memo / Context Agent<br/>短红线内联 + 长背景结构化指针<br/>检索旧对话、长期记忆、账本与资料"]
        Fresh["事实保鲜 + 污点脱敏底座<br/>Observation/Concord · trust.rs 污点与结构化脱敏"]
        Memo <--> Fresh
    end

    subgraph L3["执行层（同引擎、提示词分化 + 血缘/符号隔离）"]
        SubPM["Sub-PM（仅解耦子模块按需裂变）<br/>局部 WBS · 符号契约锁定 · 独立子预算"]
        Scout["Scout 调研员（只读）"]
        Builder["Builder 开发员（worktree 写+测）"]
        Verifier["Verifier 独立质检（组合集成验收 + Incumbent 保底）"]
        SubPM --> Scout & Builder & Verifier
    end

    subgraph L4["持久化底座（权威状态与全量归档）"]
        Ledger["Work Portfolio 账本（Work / WBS / Symbol Manifest / Run）"]
        Archive["全量原始对话归档 + 长期记忆（kiana-memory）"]
        Receipts["不可变硬证据回执（ToolReceipt / Provenance / Grade）"]
    end

    Gate -->|"|S(x)|==1 原生校准切换 / 高置信召回"| Memo
    Gate -->|"|S(x)|>=2 弃权或降级后端：候选线索交主 PM"| PM
    Rules --> Memo
    Rules --> PM
    Memo <--> WB
    PM <-->|"推理中途 ask_memo"| Memo
    PM -->|"按耦合度决定串行或解耦并行"| SubPM & Scout & Builder & Verifier
    SubPM & Scout & Builder & Verifier -->|"结构化汇报 + 机器硬回执（带血缘）"| PM
    Memo & PM <--> Ledger & Archive & Receipts
    Scout & Builder & Verifier --> Receipts
```

---

## 3. 核心组件与协议规范

### 3.1 System-1 决策门控：`DecisionGate`（Jev 适配 + 在线共形预测）

每当收到新用户消息、或本地 Rust 事件过滤器放行一批后台事件时，在唤醒主 PM 之前执行一次并行非生成式判别。

#### 3.1.1 输入状态（紧凑 JSON，控制在 ~1–2K token 内）
```json
{
  "event_kind": "user_message | subagent_batch_completed | file_drift | timer_tick",
  "incoming_text": "把刚才那个导出顺序改回兼容旧版，字段别丢",
  "active_work_id": "W-02",
  "portfolio_summary": [
    {"work_id": "W-01", "title": "旧版数据导出兼容", "state": "paused", "tags": ["export", "order", "schema"]},
    {"work_id": "W-02", "title": "支付回调重试队列", "state": "active", "tags": ["payment", "retry"]}
  ],
  "workbench_metrics": {
    "workbench_tokens": 6800,
    "epoch_delta_tokens": 18200,
    "epoch_turns": 9,
    "evicted_stale_facts_count": 1,
    "recent_tool_error_streak": 0
  },
  "recent_tail_turns": [
    {"role": "user", "summary": "..."},
    {"role": "assistant", "summary": "..."}
  ]
}
```

#### 3.1.2 并行四头输出 Schema（Jev 原生类型化输出）
```json
{
  "work_routing": {
    "action": "stay | switch_existing | create_new | meta_chat",
    "candidates": [
      {"work_id": "W-01", "score": 0.94},
      {"work_id": "W-02", "score": 0.04}
    ]
  },
  "memory_recall": {
    "level": "none | compact_brief | deep",
    "focus_facets": ["export_field_order", "legacy_constraints"],
    "confidence": 0.89
  },
  "workbench_epoch": {
    "should_rematerialize": true,
    "reason": "work_switched | evicted_stale_facts | hard_bloat | milestone | none",
    "confidence": 0.96
  },
  "anomaly_guard": {
    "state": "normal | loop_detected | subagent_conflict | risky_action",
    "confidence": 0.98
  }
}
```

#### 3.1.3 在线共形集合门控（取代固定硬阈值，抗漂移与延迟删失反馈）
*Conformal Cascade* / *Configuration Shift* / *CS-WCP*（2026）表明，改提示词、换模型或用户工作主题切换都会让固定阈值（如拍脑袋写死 `0.92`）立刻失效；同时 `arXiv:2609.07251` 与 `arXiv:2608.07139`（*OCPQ*）指出，把“用户没吭声”默认当正样本会导致**延迟/删失选择性反馈偏差**。因此路由决策采用**删失感知的在线共形预测集合 $S(x)$**（目标误切率 $\alpha \le 1\%$）：
- **只读操作（`memory_recall` / `anomaly_guard`）**：较宽松（`confidence >= 0.75` 即触发 Memo 先行准备或异常提示）。
- **改变写作用域（`work_routing = switch_existing | create_new`）**：
  - **仅原生校准后端（`JevBackend`）且共形预测集坍缩为唯一元素 `|S(x)| == 1`**：允许自动切换工作台并开启新 Epoch，同时**强制以 L1 显式回显** `[当前项目: W-01 旧版数据导出兼容]` 让老板一眼能纠错；
  - **一旦 `|S(x)| >= 2`（含任何分布漂移导致的不确定），或处于未校准降级后端（`FastLlmBackend`）**：**自动弃权（Abstain），严禁静默切换**！只把预测集 $S(x)$ 内的候选项目和轻量索引装入 `<gate-hints>` 递给主 PM 拍板。
- **校准窗更新铁律（防沉默删失污染）**：**严禁把“用户未纠错”自动计为正确样本**！仅使用显式观测到的标签（用户明确纠正、主 PM 主动切回、或极低频 ~5% 随机轻量确认点）更新在线校准窗，其余归为删失未知样本。

#### 3.1.4 可插拔后端（`DecisionGateBackend` trait）
1. **`JevBackend`（首选生产后端，已校准）**：对接 TypeSafe AI Jev API，单次并行返回 4 组类型化分布，<100ms，接入在线共形校准。
2. **`FastLlmBackend`（开源/离线降级，未校准）**：对接网关极速 Flash 模型（`thinking: off`、严格 JSON schema、`max_tokens <= 256`），**硬禁止静默切 Work**，仅产出 `<gate-hints>`。
3. **`DeterministicOnlyBackend`（纯规则基线）**：仅保留 Rust 硬规则 + 显式 `/work` 命令，用于消融评测 System-1 Gate 的真实净收益。

---

### 3.2 CLM 活工作台（`workbench.md`）与防坍缩 / 防回音室 / 保缓存协议

#### 3.2.1 三项实证经济学铁律（*Context Has a Price* + *CONTINUUM* + 本仓实测）
1. **低频 Epoch 重编，拒绝高频裁剪**：本仓 2026-12-01 实测证明 50K 逐轮原地清理导致 DeepSeek 缓存命中率掉到 70.7%、账单贵 2.7 倍；*Context Has a Price*（Nov 2026）进一步证实过早删除上下文会让 Agent 失向并推高总费用 38%–116%。因此 **Epoch 内 `[System + Tools + workbench.md (Epoch N)]` 严格逐字节冻结**，增量区允许自然增长（至 ~40K–60K 吃满 98% 缓存），仅在切任务、大批 Sub-Agent 交卷收口或触及硬高水位时重编。
2. **薄工作台对抗 KV-Cache TTL 蒸发（*CONTINUUM*, ICLR 2026）**：主 PM 等 Builder 跑数分钟测试期间，服务端 KV Cache 可能因 5 分钟 TTL 过期。将 `workbench.md` 严控在 **4K–10K token**，确保即使缓存过期重算一次也仅需极低成本（DeepSeek 约 `$0.004–$0.01`）。
3. **全生命周期三段成本核算**：所有上下文与记忆优化统一按 `未缓存输入 + 缓存读 + 输出` 的整任务总美元和端到端通过率评判。

#### 3.2.2 两区防坍缩结构（防 *ACE* 坍缩 + 防回音室 + 过期事实物理撤出）
`workbench.md` 物理切分为**不可变硬槽（Rust 直出）**与**增量条目标记区（CLM Delta，现象/假设分栏）**：

```markdown
# KIANA MASTER PM WORKBENCH · epoch=14 · updated=2026-12-01T22:50:00Z

<!-- === ZONE A: IMMUTABLE LEDGER SLOTS (Rust 机械渲染，严禁任何 LLM 改写/缩写) === -->
## 1. Portfolio（活跃项目一览，每项 1 行）
- [ACTIVE] W-01 旧版数据导出兼容 | stage=implement | owner=master | blockers=none
- [PAUSED] W-02 支付回调重试队列 | stage=verify | owner=subpm-02 | last_update=2h ago

## 2. Active Work Contract & Symbol Manifest（权威红线与并行符号契约，user_data 隔离）
- work_id: W-01 (rev=4)
- objective: 恢复 v1 导出字段顺序并保持 v2 兼容
- must_not:
  - [C1] 不得破坏现有 CSV 导入接口签名
  - [C2] 不得跳过空值校验
- frozen_symbols（并行 worktree 禁止私改）:
  - `export::writer::write_row(record: &Record, order: &[FieldId]) -> Result<()>`
- acceptance_criteria:
  - [A1][PENDING] tests/export_compat.py 全部通过（独立 Verifier）
  - [A2][PENDING] 回归测试零失败

## 3. Hard Receipts & Incumbent（机器回执与保底版本，Rust 直出）
- incumbent: none（尚无通过全量验收的保底快照）
- r12 [scout-01] ok | files_read=3 | verified_facts=[F-01]
- r15 [builder-03] running | worktree=wt-w01-t2 | budget_used=40%

<!-- === ZONE B: DELTA-CURATED NOTES (仅允许条目级增/删/反驳，禁止整段重写) === -->
## 4. WBS & 派工进度
- T1 [DONE] 定位导出序列化入口 → scout-01 (receipt#r12)
- T2 [IN_PROGRESS] 修改序列化器并补单测 → builder-03 (worktree=wt-w01-t2)
- T3 [PENDING] 独立验收与回归 → verifier (blocked_by: T2)

## 5. Verified Facts vs Hypotheses（过期项物理撤出正文；猜测严禁冒充事实）
- [F-01][OBSERVED][FRESH sha:a91c][origin:r12] src/export/writer.rs:42-88 — 字段顺序由 FIELD_ORDER 常量控制
- [F-02][EVICTED_STALE] src/export/schema.rs:10-30 — 文件已变更，原结论已物理隐藏；决策前须派 Scout 重查
- [H-01][HYPOTHESIS][unverified] 旧客户端可能忽略末尾多余空列（待 Verifier 证实，禁止当硬前提）

## 6. Open Decisions & Risks
- D1: 是否保留旧版日期格式？等待老板确认。

## 7. Active Playbook Hints（已通过双阶段转正且版本匹配，最多 2–3 条，带排他边界）
- [skill#s07][repo:demo/v2][verified:4/4] 适用：跨版本序列化兼容改动（先派 Scout 查全下游调用点）；排除：纯内部私有工具函数重构。
```

**三道硬防呆**：
1. **禁止整段重写 + 现象/假设分栏 + 外部角色自动证伪**：`edit_workbench` 只暴露 `upsert_item`、`deprecate_item`、`refute_item`、`link_pointer`；模型猜测必须标 `[HYPOTHESIS]` 并**预登记证伪条件**（借 *FGSE* / *DoVer*）。鉴于聊天角色模板会导致模型极难自行推翻自己以 `assistant` 身份写下的假设（前 2–3 轮调试效率衰减 60%–80%），一旦 Verifier 跑出与证伪条件相反的硬回执，**由系统以独立的 `[VERIFIER_REFUTATION]` 外部角色消息直接驳斥并机械标废旧假设**，同时防住 Brevity Bias（坍缩）与 Echo-Chamber（回音室锚定）。
2. **过期事实物理撤出 + 派工硬阻断**：因为 `arXiv:2609.00243` 证实弱模型对 `[STALE]` 文本标签遵从率仅 3.7%，文件哈希漂移后 Rust 直接**抹掉旧结论正文**、只留 `[EVICTED_STALE]` 空壳；若主 PM 派工引用已作废事实 ID，dispatch 层硬拦截。
3. **全量永不真删**：所有历史对话与被折叠条目均保存在全量归档中，按 `turn#id` / `receipt#id` 随时可查。

---

### 3.3 独立 Memo / Context Agent 协议

Memo Agent 是一个**只读型专职记忆与上下文参谋 Agent**（独立上下文、低成本快速模型），禁止写业务代码。

#### 3.3.1 混合召回策略：短红线内联 + 长背景带触发标签指针
为同时避开 *Context Has a Price*（乱塞大段原文增费 33%–42%）与 *Progressive Disclosure Failure*（中弱模型漏点开模糊指针）：
- **短关键约束 / 刚踩过的坑（≤ 3 行）**：**直接明文内联**给主 PM（零额外轮次，绝不赌 Flash 模型会主动去展开）；
- **长背景 / 历史讨论 / 多文件细节**：给**强结构化指针**，每条指针强制附带 `trigger_keywords`、`what_is_inside` 和 `expand_token_cost`，让主 PM 一眼判断是否值得调 `ask_memo(pointer_id, detail="expanded")` 展开（展开上限硬锁 ≤ 800 tokens）。

#### 3.3.2 四大检索源 + 版本保鲜与污点透传
1. **全量对话归档**：语义 + 关键词 + 项目/时间范围检索。
2. **长期记忆与自进化库（`kiana-memory`）**：用户偏好、版本匹配的已转正 `SkillCard`。
3. **项目账本与回执库（`DurableWorkStore`）**：WBS 历史、Sub-Agent 汇报与失败记录。
4. **版本与污点过滤器（`observation` + `concord` + `trust`）**：代码事实哈希漂移则物理撤正文；外部来源内容原样透传 `trust_label`，禁止剥离来源标记。

#### 3.3.3 标准返回契约
```json
{
  "inline_critical_notes": [
    "红线提醒：W-01 导出器必须保留旧版列顺序，不能套用 W-02 的新 schema（来源: turn#108）"
  ],
  "structured_pointers": [
    {
      "pointer_id": "turn#108-125",
      "what_is_inside": "老板关于 v1/v2 导出兼容与空值处理的完整讨论",
      "trigger_keywords": ["v1", "csv", "null_handling", "field_order"],
      "expand_token_cost": 620
    }
  ],
  "facts": [
    {
      "id": "F-19",
      "claim": "...",
      "source": "src/foo.rs:12-35",
      "freshness": "fresh | evicted_stale | unverified",
      "trust_label": "mechanical_receipt | trusted_user | untrusted_external"
    }
  ],
  "workbench_delta_proposals": [
    {"section": "Verified Facts", "op": "upsert_item", "id": "F-19", "content": "..."}
  ]
}
```

---

### 3.4 角色矩阵、PMP 派工纪律与只读兜底规范

所有执行层角色均通过 [agent_definition/mod.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/agent_definition/mod.rs) 声明式定义，复用同一底层 `Agent` 循环：

| 角色 | 职责定位 | 工具白名单 | 隔离方式 | 层级 |
|---|---|---|---|---|
| **Master PM** | 常驻领导层：需求澄清、PMP WBS、派工、变更/风险拍板、收口 | 账本工具、派工工具（`spawn_subpm` / `spawn_agent` / `message_agent` / `cancel_agent`）、`ask_memo`、`edit_workbench`、**只读兜底 `peek_source` / `peek_artifact`** | 主协调视图（无写代码权） | `depth = 0` |
| **Sub-PM** | 复杂项目中**高内聚低耦合子模块**的局部经理 | 局部 WBS、符号契约核验、二级派工、只读 `peek_source` / `peek_artifact`、向主 PM 汇总里程碑 | 独立子目标与预算子额 | `depth = 1`（上限 ≤ 2） |
| **Scout（调研员）** | 翻仓库、查依赖、定位 Bug、读长日志，输出结构化事实 | `read`, `grep`, `find`, `ls`, 只读 `bash` | `shared`（只读） | 叶子 |
| **Builder（开发员）** | 实施改动与自测 | `read`, `edit`, `write`, `apply_patch`, `grep`, `find`, `ls`, `bash` | 独立 `worktree`（并行）或 `shared`（串行） | 叶子 |
| **Verifier（独立质检）** | 单分支与**合并后组合版本**独立验收、产出裁决、维护 `Incumbent` 保底 | 只读工具 + 受控测试执行 + `record_verdict` | 干净快照 / 只读环境 | 叶子 |

#### 3.4.1 五条防多代理退化的硬纪律
1. **破解木桶效应（`arXiv:2611.17520`）**：禁止给关键 Scout / Builder 随意配极弱模型；修复 [runner.rs:239](file:///home/ctyun/code/kiana/crates/kiana-session/src/subagent/runner.rs#L239) 的 `thinking_level: None`，确保子代理继承或显式配置匹配难度的推理档位。
2. **耦合度优先于盲目并行（*CodeCRDT*）**：紧耦合模块改动由**单个 Builder 串行完成**；只有写域不重叠且接口契约已锁定的独立子任务，才开并行 worktree 或裂变 Sub-PM。
3. **语义与行为合并冲突防护（*NP-Bench* / *AgenticFlict* / *Passes Alone, Fails Together*）**：
   - **静态强类型语言（如 Rust/Go/TS）**：并行派工前在 Zone A 冻结 **导出符号/接口契约清单（Symbol Manifest）**，合入前跑静态符号 diff 检查；
   - **动态语言（如 Python/JS）**：静态签名拦不住 `dict` key、`**kwargs`、全局状态或 monkey-patch 漂移——并行前必须在主干冻结一小套**跨模块可执行契约冒烟测试（Executable Contract Test）**作为共同底线；若连契约测试都无法先写清，**直接放弃并行、单 Builder 串行**；
   - **合并后铁律**：无论各分支本地单测多绿，合入组合分支后**必须强制跑一轮独立 Verifier 组合集成验收**（直接复用 [work_d3/composite.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_d3/composite.rs)）。
4. **主 PM `peek_source` / `peek_artifact` 只读兜底硬边界**：
   - `peek_source(path, start_line, end_line)` 单次硬限 **≤ 100 行 / 4 KiB**；`peek_artifact(receipt_id, offset, limit)` 单次硬限 **≤ 4 KiB**；
   - 单 Turn 最多调用 **2 次**，超限强制引导派 `scout`；
   - **Epoch 用完即焚**：原始源码片段只留在当前 Epoch 增量区，下一 Epoch 折叠为 1 行结论 + 行号指针。
5. **血缘追踪与外科手术式止损（*Airlock* + 硬回执）**：
   - 所有下属交卷必须附带机器自动封装的 `ToolReceipt`（含 `origin_agent_id`、`run_id`、`git_base_sha`、`modified_files`、`commands_run`、`exit_code`、`verifier_verdict`），禁止口头替代独立验收；
   - 工作台事实绑定 `origin:receipt_id` 血缘；某分支被 Verifier 判毒后，按血缘精准回滚其衍生事实与 worktree，并由 [work_d3/incumbent.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_d3/incumbent.rs) 保留历史最佳已通过快照。

---

### 3.5 Always-On 守护、混合主动权静默分级与防毒自进化

#### 3.5.1 Always-On 事件过滤、批量唤醒与三级安静度（*Proactivity-Gym* / *UserVille* / *CONTINUUM*）
- 主 PM 托管在 [kiana-host/src/lifecycle.rs](file:///home/ctyun/code/kiana/crates/kiana-host/src/lifecycle.rs)，异步事件由 [background/durable.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/background/durable.rs) 持久化入队；**事件先经纯 Rust 本地规则过滤与批次合并，再决定是否唤醒主 PM**（不把原始事件流直接转文本去问重型 LLM）。
- **对老板的三级安静度与注意力预算（防 User Annoyance）**：
  - **L0 静默记账**：普通子代理进展、可自动局部修复的小错 → 只更新账本和状态栏，**零打扰**；
  - **L1 非侵入微提示**：批次里程碑交卷、原生 Jev 共形集 `|S(x)|==1` 自动切项目 → 轻量角标/回复首行回显，不打断当前心流；
  - **L2 强打断请示（带冷却预算）**：仅当**预期收益 > 打扰成本 $\theta$**（涉及不可逆副作用、规格真冲突无法推进、预算将尽、或 Conformal 弃权且涉及写操作）时才主动请示老板，且同一阻塞点绝不反复催问。

#### 3.5.2 自进化技能库（`SkillCard`）的五重防呆（防投毒 + 防 Label Creep + 防越学越傻）
1. **污点追踪 + 无自由文本的结构化脱敏通道（*FIDES* / *APPA* / *MemoryGraft* / *Beyond the Patch*）**：
   - 复用 [work_d4/trust.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_d4/trust.rs) 追踪外部污点，**硬禁止把外部自然语言原句（README/Issue/注释）自动抄进 Playbook 或行为指令**；
   - 为避免 *Label Creep* 把自进化卡死，同时防止攻击者通过编译器 stderr、pytest 断言字符串或测试名夹带指令绕过脱敏（Declassification Bypass），自动脱敏通道**彻底禁绝任何自由字符串**——仅允许**闭合枚举、整数与哈希**（如 `exit_code: i32`、`failure_kind` 固定枚举、工具名枚举序列、`outcome_delta`）填入受限模板槽位；任何自由文本策略改写必须经老板显式确认净化。
2. **Verifier 门控 + 跨任务两阶段转正（*KEEL* / `2610.25858`）**：
   - 单次任务复盘产出只进 **`candidate` 沙盒**，默认不静默注入主 PM；
   - 仅当在独立 Verifier 验收下、于 **≥ 2–3 个不同任务**实证净收益才晋升 `active`；后续连续触发返工/失败自动降权退役并支持一键回滚。
3. **无确定性信号任务禁止自动晋升规则**：缺乏硬测试/硬验收信号的纯开放式调研或闲聊任务，只记普通情景记忆，**不自动写入行动规则库**。
4. **路由防撞车重写 + 强版本绑定 + 限容（*Skill++* / `2608.11888`）**：
   - 新卡入库前自动比对最相似 Top-3 旧卡，强制写清 **`applies_when`（适用边界）** 与 **`excludes_when`（排他边界）**；
   - 分离**全局通用纪律**（≤ 10 条，人工可审）与**仓库/框架专属卡**（每仓 ≤ 20 条，绑定 `Cargo.toml`/`package.json` 依赖版本指纹，版本升级自动标待复核）。
5. **独立保留验证集（防自评自证过拟合）**：进化与路由调优必须在未参与经验提炼的保留任务集上配对验收。

---

## 4. 现有仓库代码处置清单（留 / 改 / 写 / 删）

| 类别 | 现有代码位置 | 具体处置 |
|---|---|---|
| **直接复用** | `kiana-agent-core`, `kiana-ai`, `kiana-tools`, `kiana-permissions`, `kiana-sandbox`, `kiana-durable` | 保持不动，作为所有 Agent 统一运行时与事务底座 |
| **直接复用** | [agent_definition/mod.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/agent_definition/mod.rs), [subagent/isolation.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/subagent/isolation.rs), [subagent/result.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/subagent/result.rs), [background/durable.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/background/durable.rs) | 复用声明式角色提示词、worktree 隔离、机器回执与持久化收件箱 |
| **拆解复用（关键防坑插件）** | [work_d0/observation.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_d0/observation.rs), [work_d2/concord.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_d2/concord.rs), [work_d3/verifier.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_d3/verifier.rs), [work_d3/composite.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_d3/composite.rs), [work_d3/incumbent.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_d3/incumbent.rs), [work_d4/trust.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_d4/trust.rs) | 抽取为五大确定性底座：**事实版本保鲜**、**单分支与合并后组合独立验收**、**保底快照**、**污点追踪与脱敏防火墙** |
| **P0 止血修复** | [subagent/runner.rs:236-242](file:///home/ctyun/code/kiana/crates/kiana-session/src/subagent/runner.rs#L236-L242) | 修复 `thinking_level: None` 丢档位 bug：继承父会话档位或按角色 `effort` 生效 |
| **P0 止血修复** | [agent_session/plan_artifacts.rs:228-261](file:///home/ctyun/code/kiana/crates/kiana-session/src/agent_session/plan_artifacts.rs#L228-L261) | 废除 50K 逐轮原地清理；普通模式改高/低水位批量清理，Work v2 主 PM 走 Epoch 活工作台；补齐 [anthropic_messages.rs](file:///home/ctyun/code/kiana/crates/kiana-ai/src/api/anthropic_messages.rs#L3375-L3416) 持久化前缀缓存断点 |
| **轻度改造** | [subagent/task_tool.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/subagent/task_tool.rs), [subagent/work_store.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/subagent/work_store.rs), [kiana-memory/src/service.rs](file:///home/ctyun/code/kiana/crates/kiana-memory/src/service.rs), [kiana-host/src/lifecycle.rs](file:///home/ctyun/code/kiana/crates/kiana-host/src/lifecycle.rs) | 放开 Sub-PM 嵌套层级（`depth <= 2`）与子预算；账本增血缘/Portfolio/Symbol Manifest 视图；记忆库增 `SkillCard` 沙盒、脱敏模板、版本指纹与排他边界；`kiana-host` 增本地事件过滤、批量唤醒与三级安静度 |
| **全新新增** | `crates/kiana-session/src/pm_v2/` | `decision_gate.rs`（Jev + 在线共形预测集）、`workbench.rs`（两区 CLM 活工作台 + 物理撤出过期事实 + 现象/假设分栏 + Epoch 重编）、`memo_agent.rs`（短红线内联 + 结构化指针参谋）、`pm_tools.rs`（PMP 派工 + 受限 `peek_source` + 符号契约与血缘止损）、`evolution.rs`（结构化脱敏 + 双阶段转正） |
| **降级 / 淘汰** | [work_context.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_context.rs) 强制手动 `/work focus` 门禁、[work_d1/routing.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_d1/routing.rs)（硬编码单兵优先+2 worker 上限）、[work_d2/compiler.rs](file:///home/ctyun/code/kiana/crates/kiana-session/src/work_d2/compiler.rs)（静态 4-Zone） | 手动 `/work` 降级为排错/强制覆盖入口；用动态 PMP 派工 + 两区 CLM 活工作台取代静态路由与静态拼接 |

---

## 5. 分阶段施工路线与单因子递进消融纪律（v2.3 封版铁律）

> **防跨组件负干扰铁律**（依据 *More Is Not Always Better: Cross-Component Interference in LLM Agent Scaffolding* May 2026 & *How Much of a Harness Does a Strong Agent Need?* Sept 2026）：
> 1. **本文在 `v2.3 FINAL` 彻底封版，不再纸面叠加新机制**；全图是长期地图，**严禁把全部 18 项机制一口气写进代码**（否则极易因跨组件负干扰输给极简基线）。
> 2. **严格单因子递进消融（One Component at a Time）**：每个里程碑每次只增量打开 1 个核心组件，并在**同等墙钟与同等 token/美元预算**下与上一版本跑配对 PK——**实测打赢才合入主线，没赢或产生负干扰直接砍掉**。

### M0 · 止血与基线修补（零新复杂度，当前 900 格封存后立即合入）
- 修 [subagent/runner.rs:239](file:///home/ctyun/code/kiana/crates/kiana-session/src/subagent/runner.rs#L239) 的 `thinking_level: None`；
- 替换 [plan_artifacts.rs:231](file:///home/ctyun/code/kiana/crates/kiana-session/src/agent_session/plan_artifacts.rs#L231) 50K 逐轮原地清理为高/低水位批量清理，补齐持久化前缀 `cache_control`；
- **验收**：重跑 4 个保留工程（DeepSeek），确认缓存命中率从 70.7% 拉回 **≥ 95%**、总估价从 `$29.40` 降至 **~$8–$10**，通过率不降。

### M1 · 核心假设生死局：极简主 PM + 提示词 Sub-Agent + 两区 CLM 活工作台
- **严格克制范围**：先不上 Jev、不上自进化、不上并行 Sub-PM、不上复杂脱敏；只落地 `Master PM` + `Scout / Builder / Verifier` + `peek_source`/`peek_artifact`（100 行 / 2 次硬限）+ 两区 `workbench.md`（4K–10K，Rust 硬槽 + 现象/假设分栏 + 过期物理撤出 + `[VERIFIER_REFUTATION]` 外部反驳）+ 血缘硬回执；
- **证伪对比**：同模型（DeepSeek + GLM）、同预算跑 4 个保留工程 + **DVC 3.12→3.13**，三臂配对 PK：**普通 Agent vs 旧 Work v1 vs M1 极简主 PM**。只有 M1 先打赢单兵，才进入 M2。

### M2 · 逐项叠加验证：Memo 参谋 → `DecisionGate`（在线共形）→ Sub-PM 解耦并行
- **M2a**：叠加独立 `MemoAgent`（短红线内联 + 强结构化指针）+ `Observation/Concord` + `trust.rs` 污点透传 → 跑切换与长工程配对检验净增量；
- **M2b**：叠加 `DecisionGate`（`JevBackend` + 删失感知在线共形集合弃权 + `FastLlmBackend` 降级）→ 跑无手动 `/work use` 的自然语言 12 组多任务切换，核验静默误切率 ≤ 1% 及 `museum-transit` / `lineup-handoff` 恢复率；
- **M2c**：放开 `Sub-PM`（`depth = 1`）+ 静态符号清单 / 动态语言冻结契约冒烟测试 + 合并后 `composite.rs` 强制集成验收 → 在 Dask / Pydantic 上与单 Builder 串行打同预算 PK。

### M3 · Always-On 守护、安静分级与防毒自进化
- 主 PM 迁入 `kiana-host` 常驻进程 + Rust 本地事件过滤/批量唤醒 + L0/L1/L2 安静分级；
- 上线无自由文本结构化脱敏通道、`SkillCard` 沙盒、Verifier 双阶段转正与 *Skill++* 排他边界；
- **证伪对比**：在严格隔离的保留多项目序列上对比“零 Skill 干净基线 vs M3 自进化”，同时核验跨任务泛化增益、零投毒、零 Label Creep 饿死及用户打扰率。

---

## 6. 前沿研究一阶 + 二阶 + 三阶防坑对照总表（18 项封版收口）

| 阶次 | # | 盲区与风险 | 实证来源（2025–2026） | 本文已落地的硬性防呆措施 |
|---|---:|---|---|---|
| 一阶 | 1 | 主动塞检索资料增费 33%–42%，频繁删上下文增费 38%–116% | *Context Has a Price* (Nov 2026), *ReFold+Retrieval* | 低频 Epoch 重编保 95%+ 前缀缓存；严禁无意义糊大段原文；用三段账单验收 |
| 一阶 | 2 | CLM 反复重写工作台引发上下文坍缩与规则丢失 | *ACE*, *Compaction-Friendly* (`2610.31778`) | 工作台物理分两区：合同/红线/回执由 **Rust 不可变直出**，笔记区仅允许**条目级增量编辑** |
| 一阶 | 3 | 模型对 `[STALE]` 文本标签遵从率低至 3.7% | *Invalidation Contracts* (`2609.00243`) | 文件变更时 **Rust 直接物理撤出旧事实正文**，仅留 `[EVICTED_STALE]` 空壳，dispatch 层硬阻断 |
| 一阶 | 4 | 层级多 Agent 木桶效应、传话膨胀 82%–189% 与错误传染 | *Weakest Agent* (`2611.17520`), *CodeCRDT*, *Airlock* | 禁止给关键执行员配极弱模型；紧耦合模块单 Builder 串行；血缘标定 + 精准局部止损 + `Incumbent` 保底 |
| 一阶 | 5 | 自进化技能“修复-泛化鸿沟”、路由撞车与加载反降分 | `2610.25858`, `2608.11888`, *Skill++*, *KEEL* | `candidate` 沙盒 + Verifier 跨 2–3 任务转正；入库强制写 `excludes_when` 排他边界；绑定依赖版本指纹与限容 |
| 一阶 | 6 | Always-On 长期记忆遭遇记忆投毒与信任洗白 | *MemoryGraft* (`2512.16962`), *Semantic Norm Drift* | 复用 `work_d4/trust.rs` 污点追踪，外部自然语言硬禁止自动晋升为 Playbook / 行为规范 |
| 一阶 | 7 | 非校准模型假自信切错项目；长等待熬过服务端 KV TTL | *JEV-as-a-Judge* (`2609.26550`), *CONTINUUM* (ICLR 2026) | 降级模型禁静默切；工作台压在 4K–10K token + 并发事件批量唤醒 |
| 二阶 | 8 | 污点单调蔓延（Label Creep）把代码场景自进化卡死成 0% | *FIDES* (`2505.23643`), *APPA* (`2607.24625`), *Limits of IFC* (Nov 2026) | 增加**结构化脱敏通道**：允许确定性机器信号进入受限模板槽位生成候选卡 |
| 二阶 | 9 | 纯指针渐进展开在中弱模型上引发懒加载断链或反复多跳 | 2026 Progressive Disclosure / Multi-Resolution Memory 实证 | 改为**短红线（≤3 行）明文内联 + 长背景强结构化指针**（带 `trigger_keywords` / 摘要 / token 开销） |
| 二阶 | 10 | 固定概率阈值（如 0.92）在提示词/模型/流量漂移下失效 | *Conformal Cascade*, *Configuration Shift*, *CS-WCP* (2026) | 改用**在线共形预测集合 $S(x)$**：仅 `\|S(x)\|==1` 自动切并 L1 回显，`\|S(x)\|>=2` 自动弃权交主 PM |
| 二阶 | 11 | Delta-Only 笔记将错误归因固化成回音室；开放任务无信号过拟合 | *ACE* 2026 落地复盘研究 | 笔记强制**现象（OBSERVED）/假设（HYPOTHESIS）分栏**；无硬验收信号的开放任务禁升格为规则 |
| 二阶 | 12 | 并行 worktree 写域不重叠仍爆发零冲突语义合并失败 | *NP-Bench*, *AgenticFlict*, *ACG* (2026) | 强类型冻结 **Symbol Manifest** + 静态符号 diff 报警；合并后强制跑 `composite.rs` 集成验收 |
| 二阶 | 13 | Always-On 误报打扰毁掉用户心流；原始事件流直接问 LLM 误报高 | *Proactivity-Gym*, *UserVille*, *Do Proactive Agents Need an LLM to Wake?* (2026) | 本地 Rust 规则先过滤合并事件；输出按 **L0 静默 / L1 微提示 / L2 节流请示（收益 > 打扰成本 $\theta$）** 分级 |
| 三阶 | 14 | 把“用户未纠错（沉默）”当正样本导致在线共形校准偏差 | *ACI Under Delayed Feedback* (`2609.07251`), *OCPQ* (`2608.07139`), Censoring Weights (Oct 2026) | **沉默不计正样本**：仅用显式纠正、主 PM 切回及 ~5% 随机抽检更新校准窗，其余标为删失未知 |
| 三阶 | 15 | 恶意 stderr / 断言字符串借“机器报错”绕过脱敏通道 | Isabelle/HOL IFC (2026), *Beyond the Patch* (2026) | 自动脱敏通道**彻底禁绝任何自由字符串**，只允许闭合枚举、整数与哈希入槽 |
| 三阶 | 16 | 模型难自行推翻 `assistant` 角色写下的假设（调试衰减 60%–80%） | *FGSE* (Nov 2026), *DoVer* (Dec 2025), Belief Persistence 2026 | `[HYPOTHESIS]` 强制预登记证伪条件；反证出现时由系统以 **`[VERIFIER_REFUTATION]` 外部角色**直接贴脸驳斥并标废 |
| 三阶 | 17 | Python/JS 动态语言改字典/隐式契约可完全绕过静态符号清单 | *Passes Alone, Fails Together* (2026), *ParallACT* (2026) | 动态语言并行前须先冻结**跨模块可执行契约冒烟测试**；定不清契约直接单 Builder 串行 |
| 三阶 | 18 | 一次性堆叠过多脚手架导致跨组件负干扰，实测反输极简基线 | *More Is Not Always Better* (May 2026), *How Much Harness?* (Sept 2026), *Equal Thinking Budgets* (Apr 2026) | **彻底封版停止叠机制**，施工严格遵守 **M0 → M1 → M2a/b/c → M3 单因子递进消融**，同预算打赢才准合入 |
