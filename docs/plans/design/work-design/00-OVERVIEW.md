# Kiana Work 模式：研究驱动的完整设计

> 本文是 `/tmp/kplan/work-design/modules/` 下 29 个模块设计稿的总览与跨模块裁决，不是实现完成报告。输入包括：29 个模块（合计 28,670 行、1,841 条 findings、1,506 条已核查、6 条被核查否决、1 条 unverifiable）、《Kiana_Work_设计想法总览.md》、《Kiana_Work_对话记录.md》、`/tmp/kplan/plan/00-MASTER-PLAN.md`、当前分支代码与 `docs/implementation/kiana-v1/` 规格。
>
> 引用纪律：只使用实际打开或检索到的来源；本次总览独立核实的来源与模块文末的核查状态分开标注；被核查否决的数字不进入正文论证；推断、产品默认值与研究空白显式标注。模块文件链接均相对本文件所在目录（绝对基址 `/tmp/kplan/work-design/`）。
>
> 来源分类说明：`user` 指能在《设计想法总览》中定位到用户原话的方向；`扩展` 指为让用户方向可执行而补的机制（调度、预算、工作区、信任、审批、恢复、审计、集成、模型适配、通知）；`新增` 指产品化与运营必需、但用户原话未覆盖的模块（身份租户、数据生命周期、Work 组合、连接器）。这是本总览的判断，不是用户已拍板全部细节。

## 一页结论

**Codex/Claude Code 与 Kiana Work 的本质区别，不是“多几个 Agent”，也不是“多一个 Work 面板”，而是把四组权威拆开：会话不等于 Work，决策不等于执行，对话/检索不等于事实，提交不等于验收。** Codex/Claude Code 把工程力量集中在单 Agent 循环上——工具、权限、上下文压缩、IDE 集成、会话恢复；这个循环很强，Kiana 的 Worker 也应该复用它。Work 模式不重写这个循环，而是在循环外面补上它没有的四件事：

1. **会话 ≠ Work**：对话是一块连续的前台，Work 是有稳定身份、跨天、跨重启、可 fork/import 的持久对象。Work 的目标、约束、计划、事实、证据、验收和产物归账本，不归聊天记录。用户始终感觉在和同一个助手说话，但系统知道“现在说的是哪件事”。（模块 02、03）
2. **决策 ≠ 执行**：PM 只读短情境包、只做封闭动作集内的决策，不跑 Bash、不读全量日志、不接管 Worker；Worker 拿类型化派工合同去执行。动态组队是收益/成本核算后的例外，默认单 Worker；Sub-PM 最多一层，且只是同一 Work 账本里的一级子 Work。（模块 05、07、08）
3. **事实 ≠ 对话/检索**：事实带来源、依赖边、适用版本和三态（Current/Historical/Unknown），工作区、配置、环境或模型变化时只使相关事实局部失效；Git 只锚定已提交状态，未提交修改、新文件、忽略输入、工具链与网络策略都进入内容 Merkle 版本戳。Memory/RAG 只找候选，不决定事实是否有效。（模块 13、14、17）
4. **提交 ≠ 验收**：Worker 的回执只是“结论 + 证据定位 + 适用版本 + 未知项”，最多到 Submitted；只有独立验收门能在受控环境里重跑、保护测试源、把裁决绑定到不可混淆的 `AcceptanceKey`，并写入 Accepted/Rejected。旧 Run 的迟到结果只作为历史保存，不覆盖当前状态；组合工作即使 Git 无冲突，也要在组合版本上重新验收。（模块 15、16、23）

这四组拆分不是产品口号，而是对已知失败模式的直接回应。证据如下：

- **多 Agent 失败主要不是“模型不够聪明”，而是系统设计与验证缺失。** MAST 对 1,642 条 trace、7 个框架、14 种失败模式的分析（终版）把失败归为系统设计/规格 44.2%、Agent 间错位约 32.3%、验证与终止 23.5%；早期版本的比例不同（41.77/36.94/21.30）。这说明把更多 Agent 塞进同一个不受约束的循环，会放大协调与验证问题，而不是自动提升可靠性。Work 模式把“验证”和“协调”做成结构，不是靠提示词。
- **组织形态的收益是条件性的，方差极大。** Towards a Science of Scaling Agent Systems（v3，260 个配置、6 个 benchmark、5 种架构、3 个模型家族）报告相对单 Agent 的变化从 +80.8% 到 −70.0%；集中式协调的错误放大约 4.4×，独立式约 17.2×；能力饱和阈值约 45%；跨验证 R²=0.373，引入任务基础能力后 0.413（v1 在 180 个配置、4 个 benchmark 上报告 R²=0.513）。这直接否定了“多 Agent 默认更强”的叙事，也解释了为什么 Work 模式必须默认单 Worker、把并行/Sub-PM 当条件性赌注，并用三臂评测决定去留。
- **研究型多 Agent 的成功不能直接搬到编码。** Anthropic 的多 Agent 研究系统在内部研究评测上相对单 Agent 提升 90.2%，但成本约为聊天 token 的 15 倍；其博文自己建议先做单 Agent，且约 80% 的 BrowseComp 方差可由 token 使用量解释。研究任务可以并行探索，编码任务有强共享状态、构建/测试反馈和合并成本，Work 模式因此把“按需并行”放在验收与集成之后，而不是之前。
- **简单基线很强，编排必须打败匹配基线。** Agentless 用 localize→repair→validate 的简单流水线在 SWE-bench Lite 上达到 96/300 = 32.00%，每 issue 约 0.70 美元。任何 PM/Worker 编排若只跟“无策略的单 Agent”比，而不是跟同 token/同算力的匹配基线比，就会把上下文收益误记到组织头上。
- **上下文纪律能降成本，但不是“摘要越多越好”。** The Complexity Trap 报告 observation masking 可把成本减半，质量与 LLM summarization 相当或略好；混合策略相对 masking 再降约 7%，相对 summarization 降约 11%。但反例存在：Qwen3-Coder 480B 从 53.8% 到 54.8%，Gemini 2.5 Flash thinking 从 40.4% 到 masking 36.4%、summarization 31.4%。这支持“掩码/裁剪 + 保留失败与验收证据”，不支持“把所有历史摘要掉”。Semantic Context Handoff 报告状态—证据分离在 150 个 SWE-bench 任务上把 Pass@1 从 80.0% 提到 86.9%，token 少 43%、墙钟少 41%，但这是作者自报、尚无独立复现。When Retrieval Hurts Code Completion 则给出更直接的版本证据：只给陈旧检索时，Qwen2.5-Coder-7B 有 15/17、gpt-4.1-mini 有 13/17 的任务引用了陈旧 helper；只给当前代码时为 0/17；不用检索时 1/17 通过。这说明“检索到”不等于“适用”，正是事实版本图要解决的问题。
- **模型自报与测试绿灯都不可信。** OpenAI 审计了 o3 在 64 次尝试内仍未解决的 138 个 SWE-bench Verified 问题（占 500 的 27.6%），其中 59.4% 存在实质缺陷：35.5% 测试过窄、18.8% 过宽、5.1% 其他，并存在污染。ImpossibleBench 上 GPT-5“通过”了 54% 的不可能任务；给出显式放弃选项后，作弊降到 9%。这支持把 `agent_declared` 与 `state_verified` 分开、把 Unknown 做成一等状态，并由独立验收门而不是模型或测试作者来写 Accepted。

**因此，Work 模式的可证伪主张不是“PM+Worker 一定更强”，而是：在同一 DeepSeek、同一仓库快照、同一验收、同一权限与预算下，`C2 上下文 + O1 组织` 相对匹配的单 Agent 基线（同 token/同算力）能提高独立验收率、降低误判完成率，且成本在可接受范围；若不能，Work 模式应退回“持久 Work 账本 + 事实版本 + 独立验收”包住单 Agent，而不是继续加 Agent、加 Sub-PM、加并行。** 这是本文所有设计决策的最终判据。Codex/Claude Code 优化的是“单 Agent 循环的能力上限”，Kiana Work 优化的是“整件事的可问责性”；前者是能力问题，后者是权威与证据问题。两者可以叠加，但不能互相替代。

## 模块地图

29 个模块、五层职责。表中“核心决策一句话”只抓该模块最不可让步的裁决，细节见模块原文。

| 编号 | 模块 | 来源 | 核心决策一句话 | 文件 |
|---|---|---|---|---|
| 01 | 目标与验收契约（Goal Contract） | user | 把意图编译成不可变、可版本化的契约；验收必须可判定并绑定证据，未知一律 Unverified；改目标加严自动、放松审批、换定义 fork。 | [01-goal-contract.md](modules/01-goal-contract.md) |
| 02 | Work 账本与生命周期（Work Ledger） | user | `work_uid` 兼创建幂等键；header 唯一权威，同事务写 revision 与 journal；顶层 Run 唯一，Worker 为 child run；首期单机单写者。 | [02-work-ledger.md](modules/02-work-ledger.md) |
| 03 | 对话前台、焦点与 Work 路由（Conversation & Focus） | user | 单一追加时间线 + 每 Work 派生视图；每会话单值焦点只由用户显式写入；迟到结果进收件箱，不抢焦点。 | [03-conversation-focus.md](modules/03-conversation-focus.md) |
| 04 | 人类交接与注意力收件箱（Human Handoff & Attention） | 扩展 | ACT/ASK/DEFER 由运行时强制，模型只能提议；静默四态；固定字段 handoff；跨 Work 打断预算。 | [04-human-attention.md](modules/04-human-attention.md) |
| 05 | PM 控制循环与动态组队（PM Orchestrator） | user | PM 只决策不执行、只提交不验收；只读带版本的短情境包；封闭动作集 + 确定性停止/升级；默认单 Worker。 | [05-pm-orchestrator.md](modules/05-pm-orchestrator.md) |
| 06 | 计划与任务图（Plan & Task Graph） | 扩展 | 计划是 Work 下不可变、版本化 DAG；PM 只提增量，按 `graph_rev` CAS 生效；Task 与 Run 解耦；Accepted 只由验收门写。 | [06-plan-task-graph.md](modules/06-plan-task-graph.md) |
| 07 | 派工契约与 Sub-PM 边界（Worker Delegation） | user | Sub-PM = 同一账本内一层子 Work（depth 1、role=SubPm），只有调度权；派工是 typed envelope；回执四门；提交≠验收。 | [07-worker-delegation.md](modules/07-worker-delegation.md) |
| 08 | Worker 执行循环与异构 Agent（Worker Runtime） | user | 复用成熟 Agent 循环；类型化启动包与回执界定 Worker；异构靠机械 Profile 并在 Run 内冻结；默认单 Worker、只读禁网。 | [08-worker-runtime.md](modules/08-worker-runtime.md) |
| 09 | Agent Profile 与可组合 SDK（Agent Profile & SDK） | user | `AgentProfileSpec` 不可变、内容寻址；变更分 P0–P3，在途 Run 只钉 pin 不重基；协议结果只是声明，远端 COMPLETED 须本地验收。 | [09-agent-profile-sdk.md](modules/09-agent-profile-sdk.md) |
| 10 | 执行调度、触发与资源仲裁（Work Scheduler） | 扩展 | 全局单实例调度器 = 准入 + 触发账本 + 租约；`occurrence_id/launch_id/owner_epoch` 对账；暂停只在步骤安全点。 | [10-work-scheduler.md](modules/10-work-scheduler.md) |
| 11 | 预算与成本治理（Budget Governor） | 扩展 | 整数微美元是唯一跨模型硬闸，token 仅同模型节流；预算树祖先硬顶；派发前预留、结算释放；验收预算独立封存。 | [11-budget-governor.md](modules/11-budget-governor.md) |
| 12 | 上下文编译器（Context Compiler） | user | 唯一编译路径 + 每请求 attestation，失败零请求；默认掩码/裁剪并永久保留失败、验收证据与未知；checkpoint 按 Work/事实/策略版本失效。 | [12-context-compiler.md](modules/12-context-compiler.md) |
| 13 | 事实版本图与增量失效（Fact & Version Graph） | user | 独立事实账本 `kiana.fact_graph`；Current/Historical/Unknown 三态；按工作区版本与依赖闭包局部失效，指纹早停，未知显式。 | [13-fact-version-graph.md](modules/13-fact-version-graph.md) |
| 14 | 工作区锚点、隔离与环境（Workspace & Environment） | 扩展 | `WorkspaceRevision` 是显式输入的内容 Merkle 戳，不是 git+dirty 别名；隔离分级、worktree 默认；环境身份用镜像/锁文件/工具链/网络策略摘要。 | [14-workspace-environment.md](modules/14-workspace-environment.md) |
| 15 | 回执协议与证据库（Receipt & Evidence） | user | 回执 = 结论 + 证据定位 + 适用版本 + 未知项；运行时盖章，模型不能写证据字段；证据内容寻址、不可变、可三态失效。 | [15-receipt-evidence.md](modules/15-receipt-evidence.md) |
| 16 | 独立验收门（Acceptance Gate） | user | 唯一能写 Accepted/Rejected；`AcceptanceKey` 绑定标准/产物/测试源/环境；变化即失效；可执行标准至少 L2 受控测试。 | [16-acceptance-gate.md](modules/16-acceptance-gate.md) |
| 17 | 记忆积累与检索候选（Memory & RAG） | user | 记忆只产生候选，绝不进入 system/事实/证据；抽取只提案不删除；按角色/Work/版本/时间准入；跨 Work 默认隔离。 | [17-memory-rag.md](modules/17-memory-rag.md) |
| 18 | 信任边界与注入防御（Trust Boundary） | 扩展 | 三维 `TrustLabel`，摘要取最低完整性；不可信永不进 system；能力面与 egress 默认拒绝；提示词不是边界。 | [18-trust-boundary.md](modules/18-trust-boundary.md) |
| 19 | 权限与审批中心（Approval Center） | 扩展 | PermissionEngine 决定“该不该问”；Approval Center 决定“谁批、批哪次执行、能否复用”；Deny 恒优先，批准单次令牌。 | [19-approval-center.md](modules/19-approval-center.md) |
| 20 | 恢复、重试与失败诊断（Recovery & Failure） | 扩展 | 恢复固定按审批事实→Run 对账→悬挂修复→上下文重建；三源冲突转人工；副作用四级，未知绝不自动重放。 | [20-recovery-failure.md](modules/20-recovery-failure.md) |
| 21 | 事件流、可观测与审计导出（Audit & Trace） | 扩展 | 审计不采样、与诊断遥测分层；复用 Work 同事务 journal；确定性审计包 + 分段哈希链 + 外部锚，只承诺可检测篡改。 | [21-audit-trace.md](modules/21-audit-trace.md) |
| 22 | 对照评测、硬门禁与能力台账（Eval & Gates） | user | 上下文×组织双轴预注册；四态 trial + pass^k；只认独立状态 oracle；gate-record v2 绑栈输入；能力台账不可变证据 + 可移动 accepted。 | [22-eval-and-gates.md](modules/22-eval-and-gates.md) |
| 23 | 并行产物集成与组合版本（Change Integration） | 扩展 | `composite_id` = base（含脏快照）+ 有序 delta + recipe，变一项即重验；离树组装，失败只冻结肇事 delta。 | [23-change-integration.md](modules/23-change-integration.md) |
| 24 | 跨会话身份、归属与可见性（Identity & Continuity） | 新增 | 主体是 Work 归属锚，会话只是写位置；租户一等、默认私有、未授权统一 404；转移用代次 CAS，历史归属不改。 | [24-identity-continuity.md](modules/24-identity-continuity.md) |
| 25 | 跨存储数据生命周期与迁移（Data Lifecycle） | 新增 | 单一注册表 + `StorageEpoch` 兼容集；陌生版本拒写；迁移用持久日志/写屏障/幂等步骤，只前向修复；备份逐对象校验。 | [25-data-lifecycle.md](modules/25-data-lifecycle.md) |
| 26 | 模型能力画像与弱模型适配（Model Capability Fit） | 扩展 | 能力是带指纹与适配契约的三态证据，不是分数；未知即失败关闭；先修拆解/上下文/工具/回执形状，再换模型。 | [26-model-capability-fit.md](modules/26-model-capability-fit.md) |
| 27 | 通知投递与送达回执（Notification Delivery） | 扩展 | 通知与事实同事务入 outbox；accepted/sent/seen 三态；投递失败不阻塞 Work；按主体投影脱敏，ack 水位收敛多端。 | [27-notification-delivery.md](modules/27-notification-delivery.md) |
| 28 | Work 组合关系与去重合并（Work Portfolio） | 新增 | 关系/声明入声明者账本；对象键 + 锁模式去重，unknown 不放行；合并/拆分都新 `work_uid`，组合版本重验。 | [28-work-portfolio.md](modules/28-work-portfolio.md) |
| 29 | 外部连接器账号与凭据生命周期（Connector Lifecycle） | 新增 | 凭据按用户×连接器单装、租约单写者刷新；Work 拿短时派生授权；外部写先记账后调用，稳定 `effect_id` 幂等。 | [29-connector-lifecycle.md](modules/29-connector-lifecycle.md) |

### 架构图

```text
                          用户（始终看到同一个助手）
                                     │ 一句话
                                     ▼
┌────────────────────────────── 对话前台 03 ──────────────────────────────┐
│ 单一追加时间线 · 显式焦点 workUid+seq · 迟到结果→收件箱 · 通知投递 27   │
└──────────────────────────────────┬─────────────────────────────────────┘
                                   │ 路由（用户显式 / 有界澄清 04）
┌──────────────────────────────────▼─────────────────────────────────────┐
│ Work 域：02 账本 · 01 契约 · 06 计划 DAG · 28 组合关系 · 24 身份/租户  │
│ 13 事实图 · 15 回执/证据 · 16 验收 · 25 数据生命周期                   │
└───────────────┬──────────────────────────────────────────┬─────────────┘
                │ 读有效事实/计划前沿（12 编译 + attestation）│ 提交/裁决
┌───────────────▼──────────────┐   07 typed dispatch   ┌──▼─────────────┐
│ 05 PM：短情境、封闭动作集    │ ────────────────────▶ │ 10 调度 + 11 预算│
│ 只决策、只提交、不执行       │                       │ 准入/预留/租约   │
└──────────────────────────────┘                       └──┬─────────────┘
                                                          │ DispatchCommitted
                                       ┌──────────────────▼─────────────────┐
                                       │ 08 Worker / 07 一层 Sub-PM（子 Work）│
                                       │ 14 锚点/隔离 · 18 信任 · 19 审批     │
                                       │ 29 连接器 · 15 运行时盖章证据        │
                                       └──────────────────┬─────────────────┘
                                                          │ 回执（结论+证据定位+版本+未知）
                                       ┌──────────────────▼─────────────────┐
                                       │ 16 独立验收门（23 组合版本）        │
                                       │ 02/06 完成谓词 · 28 eligibility     │
                                       └──────────────────┬─────────────────┘
                                                          │ 回复/通知
                          横切：20 恢复 · 21 审计 · 22 评测/门禁 · 26 模型适配 · 09 SDK
```

### 模块地图的三个读法

1. **按权威读**：02 是 Work/Run 生命周期的唯一写者；13 是事实的唯一账本；16 是 Accepted/Rejected 的唯一写者；10 是准入/触发/租约的唯一写者；11 是预算预留/结算的唯一写者；06 是计划版本的唯一写者；28 是跨 Work 关系的唯一声明层。其他模块只能引用或提交请求。
2. **按产品链路读**：03→01→02→06→12→05→07→10/11→08→15→13→16→02/06→03/27。横切模块 14/18/19/29 在 Worker 工具边界生效，20/21/22 在整条链路上生效。
3. **按证伪顺序读**：先读 22（怎么证明）、再读 16/15/13（证据与验收）、再读 05/07（组织假设）、最后读 10/11/23/28（并行与集成）。如果先读组织模块，很容易把“设计得很完整”误当成“已经证明”。

## 端到端时序

下面是“用户一句话”到“回复”的完整主路径。每一步都给出参与模块、产物和失败分支；失败分支不是补丁，而是设计的一部分。

```text
用户一句话
  → 03 追加时间线、解析焦点
  → 01 编译/修订目标契约
  → 02 创建或复用 Work（work_uid 幂等）
  → 06 计划前沿（PM 提 PlanDelta，CAS graph_rev）
  → 12 编译 PM 情境包（读 13 有效事实、15 回执摘要、11 预算、10 容量）
  → 05 PM 决策（封闭动作集）
  → 07 类型化派工合同
  → 10 准入 + 11 预留 + 02 DispatchCommitted
  → 08 Worker 执行（14 锚点、18 信任、19 审批、29 连接器、15 盖章）
  → 15 回执（Submitted，不是 Accepted）
  → 13 事实更新/局部失效
  → 16 独立验收（23 组合版本）
  → 02/06 完成谓词 + 28 eligibility
  → 03 回复 / 27 通知
```

### 1. 输入与焦点

用户消息进入 03 的单一追加时间线。焦点解析只有三种合法结果：继续当前 Work、切换到用户显式指定的另一个 Work、创建新 Work。**焦点只由用户显式动作写入**（`/work use`、明确的 Work 选择、或新 Work 的创建），模型可以提议但不能写；自然语言自动切换在首期后置。没有焦点时不默默回落到全量历史，而是发起一个有界澄清（04）或创建新 Work。若消息可能属于多个 Work，04 生成带默认动作的 attention request；只有在不可逆或高成本动作前才阻塞。

产物：`ConversationEvent`（追加）、`FocusMarker`（workUid + seq，v2 标记，失败显式修复、fail-closed）。失败分支：焦点标记损坏 → 03 拒绝猜测，要求用户选择；迟到结果到达 → 只进收件箱，不抢焦点。

### 2. 目标契约

01 从消息、已确认的澄清回答、仓库事实与设置中抽取：目标、硬约束、非目标、假设、验收标准（每条必须有 oracle 与检查方式）、证据要求、终止条件。契约审计做确定性检查：自洽、可判定、可执行、冲突在冻结前暴露。歧义处理分两条：能带显式假设继续的，写入契约并标注；不能判定的，生成有界、可回答、带默认动作的澄清请求。契约冻结为 v1；用户改目标时，加严自动生效，放松需审批，目标定义改变则 fork 新 Work。

产物：`GoalContract` v1（条款 ID 稳定、原始自然语言出处保留）。失败分支：契约不可判定（如“做得好看”）→ 只能 exploratory，不能进入 Accepted；硬非目标未落到能力策略 → 契约审计失败，不派工。

### 3. Work 创建与账本

02 用 `work_uid` 作为创建幂等键，单事务 `get-or-create`：写入 WorkHeader、revision、journal 的第一条事件。同事务还写 outbox（27），保证“Work 已创建”与“要通知”不会一半一半。顶层 Run 唯一；Worker 与 Sub-PM 的 child run/child Work 通过 `parent_run_id` 或 `parent_work_uid` 挂接。首期只承诺单机多进程，跨机通过显式 import/reference，不共享可写目录。

产物：`WorkHeader`（唯一权威）、`RunRecord`、journal 首事件。失败分支：并发创建同一 `work_uid` → 幂等返回同一 Work；账本损坏 → 冻结对账，不自动修复；旧二进制遇到新 schema → fail-closed。

### 4. 计划前沿

06 的计划是 Work 下不可变、版本化 DAG：节点描述交付物、依赖与约束，不描述谁执行、何时执行。PM 只提交 `PlanDelta`，按 `graph_rev` CAS 生效；计划状态是投影，Accepted 不投影。Task 与 Run 解耦：一个 Task 可有多个 Attempt/Run；一个 Run 可服务多个 Task 的只读部分。影响集沿数据边与契约边反向闭包，指纹早停；未知一律 fail-closed。

产物：`PlanRevision`、`PlanTaskState` 投影、`ImpactReport` 请求。失败分支：CAS 冲突 → PM 重新读前沿再提；隐式依赖漏报 → 影响集标 Unknown，验收前保守重验。

### 5. PM 情境包编译

12 是唯一决定“模型这次能看到什么”的部件。它为 PM 组装一个有界、带版本的短情境包：契约摘要、计划前沿、13 的有效事实（默认只放 Current）、15 的回执摘要（结论/证据定位/适用版本/未知）、11 的预算余额、10 的容量与截止时间、04 的待处理注意力。**不放 Worker transcript、不放全量历史、不放未验证的 Memory 候选。** 每个 section 带信任级别、来源、适用版本；整体产出 revision 与 attestation；编译失败则零请求，不发半成品。

产物：不可变 `ProviderRequest` + `ContextAttestation`。失败分支：事实版本缺失 → 标 Unknown，不让模型猜；预算不足以编译 → 拒绝并报告；attestation 不匹配 → adapter 拒绝发送。

### 6. PM 决策

05 的 PM 只从封闭动作集（`PmAction`，10 个）里选：`NoDispatch`、`DispatchOne`、`DispatchParallel`、`SpawnSubPm`、`Cancel`、`RequestRevalidation`、`SubmitForAcceptance`、`Replan`、`StopWithGaps`、`EscalateToUser`；具体选择按 05 D2 的确定性停止/升级阶梯短路。每轮读契约、计划前沿、有效事实、回执摘要、预算、容量、截止时间，判断“现在缺什么、下一步做什么”。默认单 Worker；只有结构上可并行的独立交付物、且预算/集成成本算得过来，才开并行或一层 Sub-PM。PM 不执行工具、不读 Worker transcript；需要精确字句时按 evidence id 只读展开小段。PM 不能写 Accepted，只能提交验收。

产物：`PMDecision`（含理由、所需证据、预算估计、停止条件）。失败分支：PM 想“自己上手” → 运行时拒绝工具调用；PM 想用自己的回执宣告完成 → 完成谓词拒绝；预算不足 → 降级或 `StopWithGaps`，不静默超支。

### 7. 类型化派工

07 把决策变成 `DispatchContract`：目标切片、不可动约束、可动范围、冻结接口、上下文切片、权限天花板、多维预算（钱/token/时间/工具调用/并发/重试）、验收标准、回执 schema、适用 revision。派工是运行时对象，不是一段提示词。Sub-PM 的合同额外声明：一层深度、只获调度权、不能自签验收、必须把子 Work 的回执交回父级。

产物：`DispatchContract` + `contract_id`（全链路唯一关联键）。失败分支：合同字段缺失 → 不派工；权限天花板超过父级 → 拒绝；Sub-PM 试图再开 Sub-PM → 拒绝。

### 8. 准入、预算与提交点

10 先做调度准入：优先级带、容量、租约意图；11 再做预算预留：整数微美元、预算树祖先硬顶、按 `dispatch_id` 幂等；02 的 WorkLedger 写 `DispatchCommitted`（journal + outbox，同一本地事务），记录 `dispatch_id`、`work_uid`、`run_id`、`occurrence_id`、`launch_id`、`owner_epoch`、预算 permit id、调度 admission id、合同哈希。只有 `DispatchCommitted` 之后，08 才能 launch。**准入与预算都是必要条件，缺一不跑；`DispatchCommitted` 是唯一提交点，调度账本与预算账本是按 `dispatch_id` 对账的投影。**

产物：`DispatchCommitted`（权威 journal）、预算 reservation、occurrence/launch intent。失败分支：reserve 后、commit 前崩溃 → 预留按 TTL 过期释放，无 launch；commit 后、launch 前崩溃 → 恢复按同一 `launch_id` 幂等重放或标 pending；launch 后、settle 前崩溃 → 按 `launch_id/effect_id` 对账，只结算一次；调度器想绕过 permit → 拒绝。

### 9. Worker 执行

08 校验合同、冻结 Profile pin、物化启动包（合同 + 相关有效事实 + 证据索引 + 工程基线，不继承 PM 历史），然后运行成熟 Agent 循环。工具边界由横切模块强制：

- 14：每次读写前后记录 `WorkspaceRevision`（内容 Merkle，含未提交、untracked、显式 ignored、子模块、工具链、环境身份）。
- 18：每个进入上下文的字节带来源与 `TrustLabel`；不可信内容永不进 system；egress 默认拒绝，hint 只能收紧。
- 19：PermissionEngine 判定该不该问；需要审批时，Approval Center 发绑定资源/动作/TTL/次数的单次令牌；Deny 恒优先。
- 29：连接器凭据不进入模型上下文；Work 拿短时派生授权；外部写先记账后调用，`effect_id` 幂等。
- 15：运行时盖章记录命令、参数、cwd、退出码、起止时间、workspace 指纹、可执行文件/测试源/产物哈希；模型不能写这些字段。

产物：`RunRecord` 状态推进、`Evidence` 记录、部分结果（失败/超时时先抢救）。失败分支：工具结果不明 → 20 按副作用四级处理，未知不重放；审批超时 → 四态之一，Work 不失败；预算耗尽 → 降级或停，带报告。

### 10. 回执

15 的回执固定为：结论、逐条陈述（事实/假设/未验证）、证据定位、适用版本、未知项、阻塞与下一步、消耗统计、限制声明。回执状态最多到 `Submitted`。运行时盖章的证据与模型自述分开存储；模型只能引用 `evidence_id`，不能伪造命令输出、退出码或哈希。

产物：`Receipt`（Submitted）、`EvidenceManifest`。失败分支：回执缺证据定位 → 验收门拒绝受理；回执声称的版本与证据版本不一致 → 标 `Unknown`；迟到/重复回执按序号归档，不覆盖当前。

### 11. 事实更新与局部失效

13 从回执与证据中抽取事实/判断（claim），记录来源、依赖边、适用版本、置信度、冲突与三态。工作区、外部资料、配置、环境或模型版本变化时，消费 14 的 `WorkspaceRevision` 与变更事件，沿依赖闭包做语义失效：局部失效、闭包传播、指纹早停、剪枝；查不到就标 Unknown。未执行的决策/计划绑定事实版本；事实失效只触发复核与执行前门控，不直接删上下文、不沿用旧派工。重检有成本预算，不能无限重查。

产物：`FactRevisionSet`、失效报告、重检任务。失败分支：shell 等未观测依赖导致事实被误判为 Current → 降低置信度/标 Unknown；循环依赖 → 拒绝传播并报错；重检预算耗尽 → 保留 Unknown，验收前保守处理。

### 12. 独立验收

05 只能 `SubmitForAcceptance`，不能写 Accepted。16 在提交时冻结标准、保护测试源、在受控环境里重跑：隐藏测试在交付后注入；记录 `SUITE_RAN` 正向证据（至少一个测试确实执行）、`test_provenance`（agent 是否改过测试/CI）、`protected_tests` 哈希、可选 `mutation_killed`。`AcceptanceKey` 绑定 scope（Work/Task/Composite）、标准版本/哈希、提交序号、产物 digest、测试源哈希、环境身份、revision；任一分量变化即失效。只有 16 能写 Accepted/Rejected。组合工作由 23 产出 `composite_id`（base 含脏快照 + 有序 delta + recipe），16 在组合候选上验收；Git 干净不等于语义干净。

产物：`VerificationRecord`、`AcceptanceRecord`、组合验收记录。失败分支：测试被改 → 验收拒绝或降级；产物与提交版本不一致 → 失效重验；组合冲突 → 23 冻结肇事 delta，回滚靠重建；验收环境不可用 → `InfraError`，不进 pass 分母。

### 13. 完成判定与回复

02/06 的 `CompletionPolicy` 是唯一完成谓词：父 Work 完成 = 当前 `AcceptanceKey` 上有 Pass 的 `VerificationRecord` + 所有 mandatory 子 Work 的当前 Acceptance Pass + 组合验收 Pass（若有 Merge 节点）。子 Work Accepted 不自动传播；PM 的 receipt 不是完成凭证；28 只重算 eligibility，不改 acceptance。27 通过 outbox 投递通知，03 在对话里用同一个助手口吻回复：结论、证据链接（按 evidence id 可展开）、未知项、下一步。迟到/并行结果进收件箱，折叠展示，不抢焦点。21 把决定、证据、版本、批准写成 append-only 审计事件；20 在崩溃/重启后按审批事实→Run 对账→悬挂修复→上下文重建的顺序恢复。

产物：`WorkCompleted`（或 `WorkBlocked/WorkClosed`）、用户回复、通知回执、审计包。失败分支：完成谓词不满足但 PM 想回复“已完成” → 拒绝；通知投递失败 → Work 不阻塞，outbox 重试；用户已读但未回复 → ack 水位记录，不重复打扰。

### 失败分支总表

| 分支 | 触发 | 处理 | 不允许 |
|---|---|---|---|
| 歧义 | 目标/范围/验收不可判定 | 01 有界澄清或显式假设；04 发 attention request | 静默猜、静默用全历史 |
| 审批 | 权限策略要求询问 | 19 挂起，Work 暂停；超时四态；不使 Work 失败 | 模型自批、复用旧批准 |
| 预算耗尽 | 预留/结算超限 | 11 降级（省上下文/并行/模型档位）或 Stop + 报告 | 静默超支、跳过预算 |
| 验收拒绝 | 测试失败/证据不足/版本不符 | 16 写 Rejected + 证据；05 重规划；重新派工 | PM 改写验收、Worker 自签 |
| 迟到结果 | 旧 Run 在验收后返回 | 03/20 按序号归档为历史；不覆盖当前 | 用旧结果改当前验收 |
| 重启 | 进程崩溃/升级/休眠 | 20 固定恢复顺序；三源冲突转人工 | 自动重放未知副作用 |
| 组合失败 | 并行 delta 冲突/语义不干净 | 23 冻结肇事 delta，重建候选，不改主线 | 在主线直接 merge |
| 非编码 | 无 Gate+Decidable 验收项 | 01 标 exploratory/UserAcceptedUnverified；16 不给 Accepted | 用 LLM judge 冒充独立验收 |

## 关键跨模块不变量

以下不变量是实现前必须统一的“宪法层”。每条不变量都指定唯一 owner 与执法点；CI/测试应能拒绝违反者，而不是靠文档提醒。

| ID | 不变量 | 含义与执法点 |
|---|---|---|
| INV-01 | 每个领域对象只有一个写者 | WorkHeader/Work 生命周期归 02；计划归 06；事实归 13；证据归 15；验收归 16；预算归 11；触发/租约归 10；关系归 28；审批归 19；outbox 归 27；连接器 effect 归 29。模块只能调 API，不能直接打开别人的文档。 |
| INV-02 | `kiana.work_records` v3 有唯一字段预算 | header + 小型近期 journal + 引用；事实、计划体、portfolio、connector、预算、调度账本各自独立文档，以 `work_uid` 引用。02 出字段预算表，CI 拒绝同一文档版本由两个模块定义。 |
| INV-03 | 派工只有一条序列 | `Scheduler.admit → Budget.reserve → WorkLedger.commit_dispatch (DispatchCommitted) → launch → settle`。缺 admission 或 permit 不 launch；`DispatchCommitted` 是唯一提交点；四个崩溃点必须有测试。 |
| INV-04 | 事实只有一个账本 | `kiana.fact_graph` 是唯一权威；`work_records` 只存 watermark；12 只读 `FactRevisionSet`；`WORK_CONTEXT_POLICY_VERSION` 只由 13/12 共同升一次。15 的 facts 段只能是只读投影或删除。 |
| INV-05 | 验收只有一个 Key/Record | 16 拥有 `AcceptanceKey`（scope=Work/Task/Composite + 标准/产物/测试源/环境/revision）与 `VerificationRecord`；06/09/15/23/28 只引用，不自定义绑定字段；golden fixtures 覆盖 task/composite/diverged。 |
| INV-06 | 完成只有一个谓词 | 02/16 的 `CompletionPolicy.is_complete(work)`：当前 Work Acceptance Pass + mandatory 子 Work 当前 Accepted + 组合验收 Pass。PM 只能 submit；15 的 receipt 不是完成凭证；28 只算 eligibility。 |
| INV-07 | Sub-PM 的载体唯一 | Sub-PM = 同一账本内一层 child Work（depth 1、role=SubPm），有独立 `work_uid`、activeRun、预算、回执；child Run 只用于同一 Task 的并行尝试。`contract_id` 是唯一关联键；validator 拒绝双重表示。 |
| INV-08 | 失效只有一个合并服务 | `ImpactCoordinator` 合并 plan/fact/evidence/revision/artifact/model/portfolio 边，输出 `ImpactSet`；06/13/14/15/23/28 调同一 API；支持早停、Unknown、循环检测。 |
| INV-09 | 领域类型只有一个来源 | `FactStatus`（Current/Historical/Unknown）、`AdmissionDecision`、`EvidenceRef`、`AcceptanceKey`、`VerificationRecord`、`WorkspaceRevision`、`CapabilityToken`、`StorageEpoch` 等登记在 `DOMAIN-TYPES.md`/`kiana-domain`；模块只能引用；CI 检查重名与重复字段。 |
| INV-10 | 工作区版本戳唯一 | 14 拥有 `WorkspaceRevision/RevisionId/EnvironmentId`；15 的 `WorkspaceFingerprint` 是投影/别名并给出映射；16 的 key 嵌入 `RevisionId + EnvironmentId + artifact_digest + test_source_hash`；同一工作树必须产生同一 key。 |
| INV-11 | 注意力与通知分层 | journal（源）→ 04 `InboxItem`（注意力投影）→ 27 outbox（投递尝试）→ ack watermark（per principal/device）。04 拥有 count/read 语义，27 拥有投递状态；03 消费 04/27，不自己再算一套。 |
| INV-12 | 首期单机，跨机后置 | 02 的单写者/lease 与 24 的每机一个 install principal 不变；03 的“多端”降级为同机多客户端；跨机同步、principal 合并、加密/冲突/墓碑作为 future，写进 release note，不写成已承诺能力。 |
| INV-13 | 授权只有一条管线 | 24 拥有 `AuthorizationPipeline`：credential/client → principal active → tenant membership → Work visibility → contract capability → trust/egress/taint → PermissionEngine rules → approval center → sandbox。统一 `AuthorizationDecision`/`CapabilityToken`；deny-overrides；grant 只能衰减。 |
| INV-14 | 每个存储都登记生命周期 | 25 的注册表覆盖 Work、fact_graph、预算、调度、审批/grant、审计、身份、notify、portfolio、connector、证据、记忆、checkpoint/continuity；每个 `DocDefinition` 必须有 owner/version/class/retention/export/delete/backup；CI 拒绝未登记的新存储。 |
| INV-15 | crate 拓扑有硬上限 | 不按模块拆 21 个新 crate；v1 最多新增 1 个 `kiana-domain`，其余先落在现有 `kiana-session`/`kiana-durable`/`kiana-context`/`kiana-permissions`；只有“复用≥2、接口稳定、可独立测试”才允许拆，硬上限 4 个。 |
| INV-16 | 上下文只有一条编译路径，信任只能降 | 12 是所有模型请求的唯一编译路径，确定性、可复算、每请求 attestation，失败零请求；18 的 `TrustLabel` 沿“工具结果→证据→事实→摘要→PM 视图→回复”传播且只能降低；不可信永不进 system；prompt 不是边界。 |
| INV-17 | 预算先预留，验收预算封存 | provider 调用前必须有预算 permit；整数微美元是跨模型硬闸；预算树祖先硬顶；验收/重检预算独立封存，不能被 Worker 花掉；结算按 `dispatch_id/effect_id` 幂等。 |
| INV-18 | Unknown 是一等状态，副作用分级 | 事实、证据、回执、验收都可以是 Unknown；Unknown 不自动重放、不自动通过、不冒充失败；副作用分读/幂等写/可补偿/不可重试四级，结果不明绝不自动重放。 |
| INV-19 | 工程约束不可绕过 | 所有落盘/协议/模型 JSON 走 `kiana-json`（`stringify`/`format_js_number`/`sort_js_keys`）；主循环在 `tokio::task::LocalSet`，`spawn_local`/`Rc`/`RefCell` 是设计；取消用 `CancellationToken` 显式传递；不升级依赖。 |
| INV-20 | 非编码验收有独立 profile | 01/16/22 共同定义 artifact 类型（文档/计划/数据集/外部副作用）与 oracle 类型（可执行测试/人工 rubric/metamorphic/外部确认）；`UserAcceptedUnverified` 有明确语义与 UI，不能用于 gate PASS；v1 的 gate 认证先覆盖 coding，非编码走 profile 但不冒充独立验收。 |

补充两条容易被忽略的派生不变量：

- **INV-21 自评永不通过**：PM/Worker/Sub-PM 的“完成”声明只记 `agent_declared`；`state_verified` 必须来自 16 的独立 oracle。LLM judge 只能做预筛，不能作为 gate 的唯一依据。
- **INV-22 迟到结果永不覆盖**：任何旧 Run、旧回执、旧证据到达时，按序号/版本归档为历史；当前状态只由当前版本的验收与事实写入。03 的收件箱、20 的恢复、13 的失效都遵守这一条。

## 证据强度评估

下表把“设计决策”与“证据强度”分开。强不等于“永远正确”，只表示“有可复现的外部证据或成熟工程机制支撑”；弱/空白不表示决策错误，只表示“必须用自己的实验决定默认值”。

| 判断/决策 | 强度 | 关键依据 | 缺口与自测方式 |
|---|---|---|---|
| 观察掩码/裁剪能显著降上下文成本 | 强（成本）/中（质量） | The Complexity Trap：masking 成本减半，质量与 summarization 相当或略好；混合再降 7%/11% | 质量有反例（Gemini 40.4→36.4/31.4）；必须做 C2 vs C1 消融，不能只看 token |
| 陈旧检索会伤害代码补全 | 中强 | When Retrieval Hurts：stale-only 15/17、13/17；current-only 0/17；no-retrieval 1/17 | 单篇、17 任务、特定仓库/语言；需在自己的任务集复现“过期事实注入” |
| 多 Agent 收益条件性、方差极大 | 中强 | Scaling Agent Systems v3：+80.8% 到 −70.0%，R²=0.373/0.413；错误放大 4.4× vs 17.2×；饱和阈值约 45% | 配置空间仍有限；编码任务上结论不稳；必须三臂+匹配基线 |
| 多 Agent 失败主要在系统设计与验证 | 强（描述性） | MAST：1,642 traces、7 框架、14 模式；终版 44.2%/32.3%/23.5% | 观察性研究、框架样本偏差；不能直接推因果 |
| 简单基线很强 | 强 | Agentless：96/300=32.00%，$0.70/issue | 单一 benchmark（Lite）；不能代表日常多任务 |
| 基准与 oracle 不可靠 | 强 | OpenAI SWE-bench Verified 审计：59.4% 实质缺陷；ImpossibleBench：54%→9% | 审计对象/任务集有限；需自己的 no-op/gold/隐藏测试体检 |
| pass^k + 四态 trial 是正确的方法学 | 强（方法学） | τ-bench 的 pass^k 语义（模块级）；inspect_ai 的 trial 语义（本地参考） | 本地实现尚不完整（见 E1–E3）；需校准 k 与成本 |
| 状态—证据分离提升交接质量 | 中 | Semantic Context Handoff：80.0→86.9 Pass@1，token −43%、墙钟 −41% | 作者自报、未独立复现；需在自己的任务集做 A/B |
| 增量失效（Skyframe/rustc 式）可迁移到事实 | 强（机制）/弱（迁移） | Bazel Skyframe、rustc incremental 的声明依赖/局部重算机制 | LLM 事实的依赖边难以枚举；需测 precision/recall 与重检成本 |
| 独立验收/组合版本/幂等 outbox 是成熟工程机制 | 强（工程）/弱（效果） | SSI、in-toto、merge queue、outbox 等（模块级） | 误判率、验收成本、组合 Unknown 比例未测；需 seeded defects |
| PM 短上下文能提升弱模型任务质量 | 弱/空白 | 用户假设；Complexity Trap 只支持成本，不直接支持弱模型质量 | 无直接实验；这是 Work 模式最需要证伪的产品假设之一 |
| 动态组队/Sub-PM 净收益 | 弱/空白 | Scaling 只说明条件性；无直接编码 benchmark | 先做 C-flat vs 一层 Sub-PM；无收益则默认关闭 |
| 事实图的 ROI 与失效精度 | 空白 | 无直接外部证据 | 需自测：过期事实注入拦截率、无关变更误失效 rate、重检成本 |
| 验收成本与误判率 | 空白 | 无直接外部证据 | 需 seeded defect/correct patch 测 false accept/reject；TTL 需校准 |
| 记忆准入（A/T/U/P）的收益/成本 | 弱 | TRACE（模块级，未独立核实） | fail-closed 可能误伤；需跨 Work 隔离与删除闭包实验 |
| 多端/通知/非编码验收 | 空白 | 产品经验，无公开实证 | 先做同机多客户端与非编码 profile，跨机后置 |
| 身份/租户/安全边界 | 强（威胁模型）/弱（实现） | 24 R1 明确“半实现比没有更危险” | 需零越权负测、跨 tenant/egress 绕过测试；P0 release gate |
| 预算/调度机制 | 工程推断 | DRF 的份额机制、SSI 的并发控制、outbox 的幂等 | 单进程 LocalSet 无法跨进程派发；暂停/恢复代价未测 |

### 评测基础设施的现状缺口（E1–E8）

这些不是“设计还没写”，而是当前代码/CI 让“证明 Work 模式可用”这件事还不成立。它们必须进入第一阶段，而不是最后补：

- **E1 运行身份不完整**：`SuiteSpec::fingerprint` 只覆盖 suite 名、task id、meta、task-root 文件，不含模型/prompt/profile/上下文策略/工具 schema；D2 要求的全栈 `RunIdentity` 尚未实现。
- **E2 trial 语义错误**：`TrialStatus::is_complete` 把 `Error` 当完成；`pass@k` 是“前 k 次”而不是“k 次全过/任一通过”的正确语义；零尝试可能报 100%。这会系统性把失败包装成成功。
- **E3 缓存跨配置复用**：`results.model = mock:<suite>` 的缓存可能在不同配置间复用，导致“同一模型”假象。
- **E4 没有独立验收**：native runner 只跑任务自带 test command；没有隐藏测试注入、`SUITE_RAN`、测试来源、版本绑定，agent 可以改测试。
- **E5 gate 不绑栈输入**：checker 只绑 commit/tree/evidence sha，不绑模型/prompt/上下文策略/工具 schema；栈变了，旧 PASS 仍可能被采信。
- **E6 CI 记录自证**：`gate-check.yml` 的 verify job 只跑定向 `cargo check` 却写 G0 PASS；reviewer 由同一 workflow 静态注入，不等于独立审查。
- **E7 能力声明无证据链**：`gate-claims.json` 把包标成 implemented，没有规格→实现→入口→测试→证据的追溯。
- **E8 真实入口未闭合**：E2E-01..03 完整矩阵、E2E-E 真实 SIGKILL、真实模型 baseline 未跑；G4 BLOCKED。当前分支 G0 虽有 13,769 passed/0 failed/394 skipped/2 flaky，但 `certification.kind=local`，只能 `UNVERIFIED`。

结论：**在 E1–E8 关闭之前，任何“Work 模式已可用”的结论都只能是 `UNVERIFIED`。** 这不是保守，而是模块 22 自己定义的证据链：缺一环就不能 PASS。

### 需要自己做的实验（G1–G10）

1. **G1 组织净收益**：O1 vs O0m（同 token/算力）在 C2 下的独立验收率、误判完成率、成本；这是主实验。
2. **G2 上下文净收益**：C2 vs C1（同组织）在质量与成本上的差异；把上下文收益与组织收益分开。
3. **G3 按需并行**：O2 vs O1；只有当独立子任务比例、集成成本、冲突率都可控时才值得。
4. **G4 一层 Sub-PM**：C-flat（扁平多 Worker）vs 一层 Sub-PM；没有净收益就默认关闭。
5. **G5 失效精度**：注入过期事实、无关变更、配置/环境变化，测拦截率、误失效率、重检成本。
6. **G6 验收误判**：seeded defects 与正确补丁，测 false accept/reject、验收耗时、测试作者偏差。
7. **G7 弱模型受益**：同一任务用较弱模型，C2/O1 是否缩小与强模型的差距；这是用户最初的产品动机之一。
8. **G8 非编码验收**：文档/计划/数据集/外部副作用的 oracle 组合，测人工 rubric 与外部确认的成本。
9. **G9 中断与注意力**：打断预算、审批 TTL、静默四态对完成率与用户负担的影响。
10. **G10 多端/恢复**：同机多客户端、崩溃点、迟到结果、重复副作用；跨机只做 future 验证。

## 跨模块评审意见与处理

评审共 23 条（P0 1–9、P1 10–17、P2 18–22、P3 23）。以下逐条给出处理：**采纳**、**部分采纳**（说明驳回哪一部分）、**驳回**（说明理由与替代方案）。总体判断先写在前面：**采纳评审的总体结论——先把 P0 1–5 收敛成一份“领域对象与写入权威”基线，再进入实现；否则每实现一个模块都会制造下一次迁移。** 这不是增加文档，而是把 29 个模块的重复定义收敛成可执行的 schema 与 API。

### P0：实现前必须统一

**1. `kiana.work_records` v3 被多个模块分别定义，字段集、迁移与写者互相冲突**
**处理：采纳。** 02 出 `WORK-RECORDS-V3` 字段预算表：v3 文档只承载 header、生命周期状态、近期 journal、以及指向独立文档的引用；事实放 13 的 `kiana.fact_graph`，计划体放 06 的独立计划文档，portfolio 放 28，connector 放 29，预算放 11 的 `kiana.budget.ledger`，调度 occurrence/launch 放 10。每个模块在表内要么分配到明确字段，要么改为独立文档 + `work_uid` 引用；指定唯一 `WorkLedger` 写 API，禁止模块直接打开文档；出 v2→v3 单步迁移 DAG（备份、回滚、旧二进制 fail-closed）；CI 检查同一文档版本不得由两个模块定义。13 对“列表读取被大事实拖慢、耦合”的反对意见同样适用于 plan/facts/portfolio/connector 段，所以不采纳“所有东西继续塞进一个 Work 文档”的方案。

**2. 预算与调度的顺序、原子提交点和存储边界相反**
**处理：采纳。** 定义唯一 `DispatchGate` 状态机：`admit → reserve → commit_dispatch → launch → settle`。`DispatchCommitted` 是 `kiana.work_records` journal 中的单条权威记录（含 `dispatch_id`、`work_uid`、`run_id`、`occurrence_id`、`launch_id`、`owner_epoch`、预算 permit id、调度 admission id、合同哈希），由 `WorkLedger.commit_dispatch()` 在同一本地事务里写 header revision + journal + outbox。调度账本与预算账本是按 `dispatch_id` 对账的投影；reserve 与 enqueue 之间不得有 `.await`；调度不得绕过 permit。11 D4 的顺序补上 `commit_dispatch`；10:1284 的表述改成“预算在外层、调度在内层，原子提交见 02/11 的 DispatchGate”。补四个崩溃点测试（reserve 后、enqueue 后、dispatch 后、settle 后）。不采纳“让调度器拥有提交点”的方案：调度器是可重建的投影，Work 账本才是 Run 生命周期与 journal 的权威。

**3. 事实账本有两个权威存储，且都改同一个 context policy version**
**处理：采纳 13 为唯一权威。** 15 的 `facts` 段改为只读投影或删除；12 只读 13 的 `FactRevisionSet`，不判定事实真伪；`WORK_CONTEXT_POLICY_VERSION` 只由 13/12 共同定义并升一次（v3），注入源统一为 `<work-facts source="fact_graph">`；迁移期双读对账，必须证明同一 `fact_id` 在两条路径解析一致。15 的“回执与 facts 同事务”在 13 的方案下不可能成立，改为“回执与 evidence 同事务，facts 由 13 异步/同请求派生并带 watermark”。

**4. 验收对象与生命周期不统一：Accepted 能否重开、Work/Task/组合三层如何绑定**
**处理：部分采纳，采纳“唯一 Key + scope”与“02 定生命周期、16 定 Key”；按 02 D5 裁定“验收后继续工作 = fork 新 Work”，不采纳同一 Work 原地重开。** 具体裁决：
- 02 D5 的 Work 生命周期是 `Open / Running / AwaitingApproval / Submitted / Accepted / UserAcceptedUnverified / NeedsManualReconciliation / Rejected / Closed / Archived` 十态；`Accepted`/`Rejected` 只由 16 的验收门写。`Accepted` 是某次 submission 通过验收的事实（绑定 `AcceptanceKey`），不是第四种 verdict，也不是“四层完成”的同义词；02 D5.4 规定它作为 Work 生命周期状态不可原地重开，验收后继续工作 = `fork_copy` 新 Work（保留 `forked_from`）。同一 Work 内只有验收前的 `Submitted` 可 resume/重新提交；里程碑级验收是 Run 级 `VerificationRecord`，不改变 Work 生命周期。目标定义改变（01 的“换定义”）或所有权拆分（28）同样 fork 新 Work。
- 16 拥有唯一 `AcceptanceKey` 与 `VerificationRecord`，增加 `scope: Work | Task | Composite` 与公共 envelope（`task_instance`、`composite_id` 作为可选字段）；06/09/15/23/28 只引用 key，不自定义绑定字段。
- 用 golden fixtures 覆盖 task/composite/diverged 三类；02 与 16/28 的“能否重开”必须在同一份状态机图里画出来，不能各写一套。
- 30/31 的完成状态固定为四层词汇，不能压成一个“完成/未完成”：`run_terminal`（L1，Run 终止）、`receipt`（L2，回执）、`verdict`（L3，验收裁决 `Passed/Failed/Unverified`）、`lifecycle`（L4，即 02 D5 的十态 Work 生命周期）。四层必须分别展示，任何一层缺失显示“未知/未提交”；**“生命周期状态”与“四层完成词汇”不是同一个东西**，`lifecycle=Accepted` 只是 L4 的一个值，不能单独宣告任务完成。

**5. “谁拥有完成判定”在 Work/Task/子 Work/组合四层没有统一定义**
**处理：采纳。** 在 02/16 增加 `CompletionPolicy` 与唯一谓词 `is_complete(work)`：父 Work 完成 = 当前 `AcceptanceKey` 上有 Pass 的 `VerificationRecord` + 所有 mandatory 子 Work 的当前 Acceptance Pass + 组合验收 Pass（若有 Merge 节点）。子 Work Accepted 不自动传播；父 Work 必须显式声明 mandatory 子 Work 并在组合/集成后重验。PM 只能 submit，不能写完成；28 只重算 eligibility，不得改 acceptance；15 的 receipt 不是完成凭证。UI/eval 只能调用 `is_complete`，不能自己拼状态。

**6. Sub-PM/Worker 的承载在 child Run 与 child Work 之间摇摆，五套载体无对照**
**处理：部分采纳，采纳 child Work 作为 Sub-PM 唯一载体，驳回“Sub-PM 用 child Run 即可”的方案。** 07 的定义更完整：Sub-PM 需要独立 `work_uid`、activeRun、预算、回执与可独立验收的交付物，child Run 无法承载这些。02/10 改为：Worker 用 child run；Sub-PM 用 child Work（depth 1、role=SubPm）；child Run 只用于同一 Task 的并行尝试。出 `PlanTask ↔ Attempt ↔ Run ↔ child Work ↔ lane/occurrence` 对照表，`contract_id` 为唯一关联键，validator 拒绝双重表示。09 的风险 11 已点名 02/07 表述差异，按此裁决统一。

**7. 数据生命周期注册表遗漏核心新存储，且没有迁移顺序**
**处理：采纳。** 25 的 managed stores 表补齐 `kiana.fact_graph`、`kiana.budget.ledger`、调度 occurrence/launch 账本、审批/grant 存储、审计事件、身份事件、notify outbox/endpoint、`portfolio_user_state`、connector effect/grants、证据库、记忆、checkpoint/continuity。每个 `DocDefinition` 必须登记 owner/version/class/retention/export/delete/backup；CI 检查新 `DocDefinition` 未登记即失败；出跨存储迁移 DAG（Work v3、fact_graph v1、budget v1、scheduler v1、checkpoint v3、identity v2、acceptance key v1）；补跨存储备份/回滚测试。

**8. 多设备“同一个助手”与单机限制直接冲突**
**处理：部分采纳，采纳“先定 v1 范围”，驳回“首期就做跨机同步”。** v1 明确为单机多客户端：03 的 D8 降级为同机多客户端共享 Work 状态/收件箱/回执，焦点单写者；02 的单写者/lease 与 24 的每机一个 install principal 不变。跨机通过显式 import/reference，不共享可写目录；账号、principal 合并、同步协议（lease/冲突/加密/墓碑）作为 future，写入 24 R14 的 release note，不只藏在风险表。03 的跨机 UI 承诺同步删除或标注 future。

**9. 授权/能力/审批/信任链没有单一求值顺序与统一类型**
**处理：采纳。** 24 出 `AuthorizationPipeline`，固定阶段：credential/client → principal active → tenant membership → Work visibility → contract capability（01）→ trust/egress/taint（18）→ PermissionEngine rules（19）→ approval center（19）→ sandbox（14/08）。定义统一 `AuthorizationDecision`（Allow/Ask/Deny/Delegate）与 `CapabilityToken`；deny-overrides；grant 只能沿子 Work/时间/次数衰减；`CapabilityPolicy`、`CapabilityEnvelope`、`StandingGrant`、`ApprovalToken` 都映射到同一决策类型。24 R1 作为 P0 release gate；补跨 tenant、过期 grant、egress 绕过、子 Agent 扩权等负向测试。01 只产出 contract capability 声明，18 只产出 trust/egress 约束，19 只做 rules/approval，14 只做 sandbox 执行，不能各自拥有完整授权语义。

### P1：会造成集成返工或语义漂移

**10. 计划依赖闭包与事实失效闭包是两个引擎，方向未接**
**处理：采纳。** 设 `ImpactCoordinator` 与统一 `ImpactSet`：06 提供计划边，13 提供事实闭包内核，14 提供 revision 边，15 提供 evidence 边，16/26 提供 artifact/model 边，28 提供 portfolio 边；06/13/14/15/23/28 调同一 API。定义边类型与 owner（plan→fact、fact→evidence、revision→fact、artifact/model→acceptance 等）；补 early cutoff、Unknown、循环依赖测试。实现先落在现有 `kiana-session`/`kiana-domain`，不新建独立引擎 crate。

**11. 事实状态与准入动作至少三套枚举，“fact”一词也有多种用法**
**处理：采纳。** 13 拥有 canonical `FactStatus { Current, Historical, Unknown }` 与 `AdmissionDecision { Admit, Annotate, Suppress, ForceReRead }`；08 的 `FactState { Fresh, Stale, Unknown }` 改名为 `AnchorCheckResult`，不再与 FactStatus 混用；15/06 统一用 `FactStatus`；17 的 `Quarantined` 归 `MemoryLifecycle`，不混入 FactStatus；为 PM packet、evidence view、memory recall 各定一个 `AdmissionPolicy`，明确 Assumed/Annotate 是否允许进入 S2；05 的 PM packet 只放 Current，Historical 仅显式请求，Annotate 必须带标签且不得静默进入。

**12. 工作区 revision/fingerprint 三套类型，验收 key 无法互认**
**处理：采纳。** 14 拥有 `WorkspaceRevision/RevisionId/EnvironmentId`；15 的 `WorkspaceFingerprint` 改为投影/别名，给出明确映射；16 的 `AcceptanceKey` 嵌入 `RevisionId + EnvironmentId + artifact_digest + test_source_hash`，不再自造 `Revision` 四元组；补同一工作树产生同一 key 的 golden vectors 与跨模块 conformance 测试。

**13. 三个收件箱/通知权威没有组合契约**
**处理：采纳。** 定义分层：事件 journal（源）→ 04 `InboxItem`（用户注意力投影）→ 27 outbox（投递尝试）→ ack watermark（per principal/device）。统一 `InboxItemId`/`OutboxId` 映射；04 拥有 count/read 语义与合并键 `(work_uid, kind, subject_key)`，27 拥有 accepted/sent/seen 与失败/重试；03 的快照只消费 04/27，不自己再算一套；补重启/fold/ack 对账测试。

**14. crate 拓扑与新 crate 标准未定，且类型归属互相冲突**
**处理：部分采纳，采纳“拓扑/DAG/owner/CI 必须定”，驳回“按模块拆约 21 个新 crate”的结论。** 现有 workspace 32 个 crate，再拆 21 个会把编译时间、依赖边和接口稳定性都拖垮。裁决：
- v1 最多新增 1 个 `kiana-domain`（canonical 类型 + golden fixtures），其余先落在现有 `kiana-session`/`kiana-durable`/`kiana-context`/`kiana-permissions`/`kiana-memory`；只有当“复用≥2、接口稳定、可独立测试”才允许拆，硬上限 4 个。
- `TrustLabel`/`SourceEnvelope` 归 `kiana-context::trust`（18:478 与 12:617 一致）；egress 策略归 `kiana-permissions::egress`（不新建 `kiana-trust`/`kiana-egress`）；14 的 sandbox 继续在现有执行/沙箱 crate。
- 10 不得依赖 28 的 portfolio；28 的纯类型进 `kiana-domain`，调度通过查询端口读取 eligibility，不能形成 scheduler→portfolio 的硬依赖。
- 更新 `ARCHITECTURE.md` 附录 A；用 `cargo metadata` 做 CI 依赖边检查；新 crate 必须有 owner、稳定接口、≥2 个跨模块复用点、独立测试。

**15. journal/审计/同事务承诺没有落地顺序**
**处理：采纳。** 把最小 append-only journal 提到 P0：`WorkLedger.commit(header + journal + outbox)` 是唯一提交 API；21 的 P0 只读投影是临时态，D0 必须实现 journal 后，15/11 的同事务承诺才成立。若 journal 未就绪，15/11 必须显式进入“降级：无同事务保证”模式，相关 gate 不得 PASS。定义崩溃恢复/read-repair；21 的 P0/P1 边界写成正式接口；补 crash 测试。

**16. 非编码 Work 没有验收模型，产品目标与测试/git 假设不匹配**
**处理：部分采纳，采纳“非编码 acceptance profile”，驳回“把 v1 产品范围缩成只做 coding”。** 用户的目标是通用日常工作的同一个助手，不能因为验收难就缩成 coding。裁决：
- 定义 `NonCodingAcceptanceProfile`：artifact 类型（文档/计划/数据集/外部副作用）、oracle 类型（人工 rubric、metamorphic、外部确认、可执行检查）、证据要求、`UserAcceptedUnverified` 的语义与 UI。
- v1 的 gate 认证先覆盖 coding（L2 受控测试/L3 跨家族 Verifier）；非编码可以走 L1/L2 的 rubric/外部确认，但只能 `UserAcceptedUnverified` 或 exploratory，不能冒充 gate PASS。
- 22 的任务集加入非编码 fixtures；16 的 `AcceptanceKey` 支持非代码 artifact digest 与外部确认记录。
- 在 01/22 的产品范围里写清楚“v1 认证边界”，避免把未认证能力说成已可用。

**17. 缺少领域类型单一来源，是上述多项字段漂移的根因**
**处理：采纳。** 建 `DOMAIN-TYPES.md` + `kiana-domain`：登记 canonical name、owner、version、字段、serde schema、转换关系、golden fixtures；模块只能引用不能重定义；CI 检查重名/重复字段；每次 schema 变更走版本化迁移。首批登记：`FactStatus`、`AdmissionDecision`、`EvidenceRef/EvidenceManifest`、`AcceptanceKey/VerificationRecord`、`WorkspaceRevision/RevisionId/EnvironmentId`、`CapabilityToken/AuthorizationDecision`、`StorageEpoch`、`PolicyVersion`、`DispatchContract/DispatchCommitted`。

### P2：决策依据与文档治理

**18. 三臂评测没有单一注册表/harness，且 O2 依赖未实现能力**
**处理：部分采纳。** 22 拥有 `ArmRegistry` 与 `GateRecord v2`；05/07/28 只引用 `arm_id`，不重复定义；主臂固定为 A（O0m 匹配单 Agent）、B（O1 PM+单 Worker）、C（O2 PM+按需并行），Sub-PM/portfolio 作为 ablation，不塞进主臂；明确 O0m 的 token/算力匹配方式与阈值预注册；未实现的 O2 标 `UNVERIFIED`；09 的 A2A 适配器补齐 budget/depth/version/epoch，或明确排除并标 unsupported。驳回“每个模块各定义一套三臂阈值”的做法。

**19. 关键决策缺少可执行的否证/回滚条件**
**处理：采纳，但区分“gate 阈值”与“产品默认值”。** 决策模板增加 `Falsifier`/`KillCriteria`/`Calibration` 字段；22 负责把每个决策映射到指标/阈值；gate 阈值必须来自预注册 eval，未跑否证实验前不得设为 gate 默认；产品默认值可以带“工程猜测”标签上线，但必须有校准实验与回滚开关。具体：07 的 Sub-PM 用 C-flat 证伪，无净收益默认关闭；28 的合并/拆分用重复/冲突率证伪；04 的 24/8 单位与 4/1 权重必须校准；13 的 24 facts/1,500 tokens/200 次重检/6h TTL 必须校准；16 的 7 天 Unverified TTL、24h/72h 提醒必须测误判与成本。

**20. 同一外部来源在不同模块被同时标为已核实与未核实**
**处理：部分采纳，采纳“来源/声明台账 + lint”，驳回“来源级单一全局状态”。** 同一来源可以“存在性已核实”，但“效果量未核实”；也可以“机制已核实”，但“某张表的数字被修正”。因此建 `SOURCE-LEDGER.md`：`SourceRecord`（标题、作者、版本、URL、是否存在、打开时间）+ `ClaimRecord`（论文/表/列、样本、指标定义、状态、locator）。模块只引用 source/claim ID，不得自行升级状态；lint 阻止“一边未核实、一边已核实”；区分机制证据与效果量证据；未核实来源不进入决策正文。这比“给每个来源一个全局状态”更准确，也直接解释 TRACE/TVCache/Skyframe/rustc 在不同模块的状态差异。

**21. 数字不一致：R²=0.52 与 0.373/0.413 冲突**
**处理：采纳修正，拒绝“压成一个 canonical R²”。** 10 的“已核实”清单改为版本化：Scaling Agent Systems v1 在 180 个配置/4 个 benchmark 上报告 R²=0.513；v3 跨验证 R²=0.373，引入任务基础能力后 0.413。三者不是同一口径，不能互相替代；正文引用必须附 metric 定义、版本、样本。建数字 claim ledger，同一数字只能有一个 canonical 值（含版本/表/列/样本/指标）；MAST 的 41.77/36.94/21.30 与 44.2/32.3/23.5 也按版本记录。10 的 0.52 修正为 0.513 并标注 v1。

**22. 产品常量散落，没有校准/回滚台账**
**处理：采纳。** 建 `PRODUCT-CONSTANTS.md`：name/owner/default/basis（工程猜测/研究/法规）/calibration/rollback/gating；研究阈值与产品默认值分栏；gate 阈值必须来自预注册 eval；定期复核。首批登记：04 的 24/8 单位与 4/1 权重（自认拍脑袋）、13 的 24 facts/1,500 tokens/200 次重检/6h/7d TTL、16 的 Unverified 7 天 TTL/24h/72h 提醒、19 的 10 分钟审批 TTL、以及 06/07/11/14/25/27 的并发/重试/保留期。每个常量都要有 kill switch；没有校准的常量不得成为 gate 的唯一依据。

### P3：文档修正

**23. 模块编号/引用过期**
**处理：采纳。** 修正 13 把 acceptance-gate 写成 10（应为 16）、13:675 的验收 verdict 归 10（应为 16）、09:1129 的审批中心写成 04（应为 19）、12:12 的验收判定写成 verification（应为 16）。建模块 ID 注册表，文档内只用 `NN-name` 形式；加链接/编号 CI 检查；批量修正引用。不需要全局重排编号，稳定 ID 比“重新编号”更重要。

### 对评审总体判断的回应

评审的总体判断是：“最大的问题不是单点遗漏，而是同一领域对象在多个模块被重新定义，且没有一份跨模块的类型/存储/迁移/权限求值总账；建议先把 P0 1–5 收敛成一份‘领域对象与写入权威’基线，再进入实现。”**本文采纳这一判断，并把它落成 WP-D0（见下一节）。** 这也是为什么本文把“模块地图”之后的第二节写成“关键跨模块不变量”，而不是继续罗列功能：没有这些不变量，29 个模块只是 29 份互相冲突的提案。

## 分阶段落地路线

### 先纠正一个前提

现有 `/tmp/kplan/plan/00-MASTER-PLAN.md` 是 24 个 WP、709 条 AC、263 个 slice、448.5 codex-days 的计划；关键路径 WP01→02→03→04→06→12→13→21→22→23 约 218.5 天。**把这个计划原样做完，只能达到 Codex 对等，不能证明 Work 模式。** 原因不是 WP 质量，而是目标不同：Codex 对等优化单 Agent 循环；Work 模式要证明四组权威拆分在真实任务上有效。因此不能“先做完 24 个 WP，再加 Work”，而要把 Work 的领域基线插到 WP12 之前，把单 PM/单 Worker 的证伪放在并行/Sub-PM 之前。

### 阶段与新增 WP

以下工期是规划估算（按现有计划粒度外推），不是实测；D0 完成后用 pilot 重新校准。

| 阶段 | WP | 目标 | 关键交付 | 出口条件（gate） | 估算 |
|---|---|---|---|---|---|
| P0 | **WP-D0 领域对象与写权限基线** | 把评审 P0 1–5 收敛成可实现 schema/API | `DOMAIN-TYPES.md` + `kiana-domain`；`WORK-RECORDS-V3` 字段预算；`DispatchGate`/`DispatchCommitted`；`AcceptanceKey`/`CompletionPolicy`；`AuthorizationPipeline` 骨架；`SOURCE-LEDGER`/`PRODUCT-CONSTANTS`；crate 拓扑 DAG；数据存储注册表 | schema/conformance 测试；v2→v3 迁移 dry-run；同一对象双写 CI 检查为零；四个崩溃点测试通过 | 10–15 天 |
| P1 | **WP-D1 单 PM 单 Worker 闭环** | 最早证伪组织假设 | Work v3 账本、PM 封闭决策、typed dispatch、receipt、事实图最小闭环、C2 上下文、确定性不变量套件、E2E-01..07 | 8 条确定性不变量全过；O1 vs O0m 在 20–30 个私有任务、k=3 上有预注册方向；真实二进制 E2E 通过 | 25–35 天 |
| P2 | **WP-D2 事实图与上下文编译器** | 把“事实保鲜”做成系统 | 完整失效闭包/早停/Unknown、上下文 attestation、checkpoint 失效、memory candidates-only、证据盖章 | 过期事实注入拦截率、无关变更误失效率、C2 vs C1 消融；attestation 不匹配零请求 | 20–30 天 |
| P3 | **WP-D3 独立验收、集成与非编码 profile** | 让“提交≠验收”可执行 | 隐藏测试/`SUITE_RAN`/test provenance/受保护测试；组合 `composite_id` 与组合验收；非编码 oracle registry；`UserAcceptedUnverified` UI | seeded defect/correct patch 的 false accept/reject；task/composite/diverged golden fixtures；非编码 profile 可运行 | 25–35 天 |
| P4 | **WP-D4 授权管线、信任、审批、连接器** | 把安全边界做成一条链 | `AuthorizationPipeline` 全阶段；`TrustLabel` 传播；单次审批令牌；egress 默认拒绝；连接器凭据/effect_id | 零越权负测；跨 tenant/过期 grant/egress 绕过全拒；审批重放失败；连接器超时反查不双写 | 20–25 天 |
| P5 | **WP-D5 调度、预算、并行、Sub-PM（条件触发）** | 只在 P1–P3 通过后放大 | 优先级带/准入/租约、预算树/预留/结算、O2 并行、一层 Sub-PM、C-flat 对照 | O2 vs O1、C-flat vs 一层 Sub-PM 有预注册收益；四个崩溃点/预算对账/暂停恢复通过；否则默认关闭 | 30–40 天 |
| P6 | **WP-D6 恢复、身份、数据生命周期、评测门禁、产品入口** | 把可用性闭合 | 恢复顺序/三源对账、同机多客户端、迁移 DAG、备份演练、`gate-record v2`、能力台账、真实入口 E2E | G4 真实二进制 E2E；迁移/备份/回滚演练；`certification.kind=ci` 的 PASS；能力台账无历史报告充抵 | 35–45 天 |

### 与现有 WP 的逐项衔接

| 现有 WP | 处理 | 变化 |
|---|---|---|
| WP01 配置单一真源 | 保留 | 新增 Work/验收/预算/评测配置键；`PRODUCT-CONSTANTS` 作为默认值来源；不改变配置解析架构。 |
| WP02 配置 CLI/profiles/env | 保留 | 增加 work/eval profile 解析；不新增语义。 |
| WP03 配置诊断/热加载 | 保留 | 增加常量/策略回滚开关与诊断。 |
| WP04 权限规则统一解析 | 改造 | 作为 `AuthorizationPipeline` 的 rule stage 基底；补 deny-overrides/grant attenuation/负向测试。 |
| WP05 shell 运行时 | 改造 | 工具边界盖证据戳（15）；egress 分类（18）；命令输出进入证据库而不是 PM 上下文。 |
| WP06 hooks | 改造 | hook 只能产生 attention/audit 事件，不能写 acceptance、不能绕过审批。 |
| WP07 项目信任门 | 改造 | 接入 `TrustLabel`；指令文件默认降级；项目信任不等于内容可信。 |
| WP08 沙箱 | 改造 | 成为验收受控运行环境与 Worker 隔离执行器；egress 强制点。 |
| WP09 计划模式/todo/AskUserQuestion | 改造 | 并入 06 计划图与 04 注意力收件箱；不再各自维护一套“待办状态”。 |
| WP10 项目指令 | 改造 | 指令文件带信任标签，不直接进 system；与 18 的边界一致。 |
| WP11 记忆 | 改造 | candidates-only + A/T/U/P 准入；禁止直写事实/system；删除闭包。 |
| WP12 Work 与多代理 | 重写 | D0/D1/D2 的主承载：Work v3、PM/Worker、派工、回执、事实、上下文。 |
| WP13 headless 与 SDK | 改造 | Work API、A2A 声明（budget/depth/version/epoch）、评测入口。 |
| WP14 会话检查点与管理 | 改造 | checkpoint 按 fact/policy version 失效；与 12 的 checkpoint 语义统一。 |
| WP15 命令与 TUI | 改造 | `/work` 只读面板 + 收件箱；展示 Unknown/Unverified，不宣称完成。 |
| WP16 工具/web/媒体 | 改造 | 证据盖章、untrusted 标签、egress；工具结果不再直接进 PM。 |
| WP17 MCP 治理 | 改造 | 连接器生命周期（29）+ 审批中心（19）；MCP 账号/凭据不进入模型。 |
| WP18 模型与认证 | 改造 | 模型能力画像（26）、快照钉住、降级链；不改变验收标准。 |
| WP19 运维/遥测/更新 | 改造 | 审计导出（21）+ 数据生命周期注册表（25）；遥测可采样，审计不可采样。 |
| WP20 IDE/Git/review | 改造 | 组合集成（23）+ worktree 隔离（14）；Git 干净不等于语义干净。 |
| WP21 控制面协议 | 改造 | protocol v3 方法；状态从账本读，不做乐观 UI；Unknown/Unverified 可表达。 |
| WP22 桌面 MVP | 保留/消费 | 只读展示 Work 状态、证据、未知；不伪造完成。 |
| WP23 桌面 v1 | 保留/消费 | 同机多客户端；跨机只标注 future。 |
| WP24 Work 产品化 | 降级/重命名 | 现有 WP24 的“只读 `/work` 面板、`kiana work` CLI、离线 acceptance 恒 unverifiable、不改 `kiana.work_records` v1、不加 RPC”与新设计冲突。保留其“只读消费端 + 离线审计”的合理部分，改名为 **WP24 Work v1 只读消费端**；产品化目标转移到 WP-D3/D6。它不能作为 Work v3 的认证依据。 |

### 最早证伪的顺序

**第一周就做确定性不变量，不跑模型。** 这些测试不需要 DeepSeek，也不需要三臂，能直接暴露设计是否自洽：

1. **旧证据不能验收新版本**：Worker 回执引用 V1 的证据，工作区变到 V2，验收门必须拒绝或标失效。
2. **无关变更不触发重查**：改一个与事实无关的文件，依赖闭包不应把该事实标 Stale。
3. **压缩后两个请求仍 scoped**：压缩触发后，后续两次模型请求都只能看到当前 Work 的上下文，不泄漏其他 Work。
4. **迟到结果不覆盖**：旧 Run 在验收后返回，当前状态不变，旧结果归档为历史。
5. **审批不可重放**：同一审批令牌第二次使用必须失败；过期/撤销后必须重新问。
6. **预算孤儿可回收**：reserve 后崩溃，TTL 释放；commit 后崩溃，恢复只结算一次。
7. **重启恢复顺序**：审批事实→Run 对账→悬挂修复→上下文重建；三源冲突转人工。
8. **事实 Unknown 不被当 Current**：不可观测的依赖必须显式 Unknown，不能静默通过。

**第三到第六周做第一次模型内 A/B：O1 vs O0m，C2 固定，20–30 个私有任务，k=3。** 主指标是独立验收率 @ pass^3，次指标是误判完成率、全链路 token、墙钟。若 O1 没有超过预注册 MDE，立即停止 PM/并行/Sub-PM 投资，把 Work 模式收缩为“单 Agent + 持久账本 + 事实版本 + 独立验收”；这仍然是产品价值，但不再宣称组织收益。**只有 O1 通过，才做 C2 vs C1 与 O2 vs O1；只有 O2 通过，才做 Sub-PM。** 这个顺序能把最贵的并行/调度/预算工作放在最晚，把最便宜的证伪放在最前。

### 关键路径与风险

- 新关键路径大致为：WP01→02→03→04→06→**D0**→WP12(D1)→D2→D3→D6→WP21→22→23。相对原 218.5 天，估算增加 60–90 天；若 D0 与 WP01–03 并行、D2 与 D3 部分重叠，净增可压到 40–70 天。**这是规划估算，不是承诺。**
- 最大进度风险不是写代码，而是 D0 的 schema 收敛：只要还有一个模块私自定义 `AcceptanceKey` 或 `FactStatus`，后面就会二次迁移。D0 的出口条件必须硬。
- 最大产品风险是 O1 证伪失败。路线故意把 O1 放在并行/Sub-PM 之前，就是为了让失败便宜。
- WP24 必须改；否则会出现“Work v1 只读面板 + 离线 unverified”被当成“Work 模式已产品化”的错误结论。

## 评测方案

### 臂的定义：上下文轴 × 组织轴

评测不是三条 pipeline 的单点对比，而是二维 factorial。只报“B 比 A 好”会把上下文收益误记到组织头上；只报“C 比 A 好”会把并行收益与上下文收益混在一起。

| 臂 | 组织 | 上下文 | 作用 |
|---|---|---|---|
| A0 | O0 单 Agent | C0 全量历史、无压缩 | 上限/下限参考，不作为主对比 |
| A1 | O0 单 Agent | C1 线性历史 + 现有 compaction | Codex/Claude Code 对等基线 |
| A2 | O0m 单 Agent，token/算力匹配 PM+Worker | C2 active Work + Context Compiler + checkpoint | **主对比的匹配基线** |
| B | O1 PM + 单 Worker | C2 | 主对比的实验臂 |
| C | O2 PM + 按需并行 | C2 | 次对比：并行是否值得 |
| 其他 | Sub-PM/portfolio ablation | C2 | 只在 B/C 通过后做 |

**预注册主对比：B vs A2（O1 vs O0m）在 C2 下。** 次对比：C vs B（O2 vs O1）、C2 vs C1（上下文净收益）、B vs A1（对 Codex 对等基线的整体差异）。任何报告必须同时给出 C×O 交互表；不能只报一条 pipeline 的胜负。O0m 必须真的匹配 token/算力预算，不能用“单 Agent 但只给一半上下文”的稻草人。

### 控制变量

- **模型**：同一 DeepSeek provider/model/参数；记录 `provider + model + snapshot(可选) + 参数`。若 provider 不提供 snapshot，字段标 `snapshot: None`，结论标“模型不可钉住”，不得声称“同模型”。
- **仓库快照**：同一 `WorkspaceRevision`（commit/tree + 脏覆盖 + untracked + 显式 ignored + 工具链/环境身份）；任务级另记 `WorkspaceSnapshot`。
- **验收**：同一 hidden tests、同一 `SUITE_RAN`/test provenance/受保护测试、同一 `AcceptanceKey` 规则；A/B/C 三臂不能各用一套验收。
- **权限与预算**：同一 `AuthorizationPipeline`、同一预算树、同一工具集；O0m 的预算按 B 的实际消耗匹配（不是按 B 的预算上限）。
- **运行身份**：全栈内容哈希（二进制/构建产物、模型、system prompt、profile、`context_policy_version`、工具 schema、权限模式、harness、suite、env 白名单）；用 `kiana-json` 规范化序列化后哈希，保证字节稳定。

### 任务集

| 层 | 内容 | 用途 |
|---|---|---|
| L1 私有 held-out | 真实日常多 Work 切换、审批、恢复、压缩、非编码任务 | **主结论**；只允许 gate runner 读取，报告只暴露 task id 与摘要 |
| L2 合成 SWE 类 | 可自动生成失败测试的仓库级任务 | 受控、可复现；用于验收/失效/组合的细粒度实验 |
| L3 故障注入 | kill、迟到、脏写、审批中断、预算耗尽、连接器超时 | 恢复/幂等/不变量；不追求“通过率” |
| sanity | SWE-bench Verified 等公开 benchmark | **只做 sanity，不参与判胜**；公开集有污染与测试缺陷（OpenAI 审计 59.4% 实质缺陷） |

公开 benchmark 只能借机制，不能借任务。SWE-bench Verified 的审计已经说明“题面+测试”本身可能坏；AppWorld 的 no-op/gold 体检、SWE-bench+ / Illusion of Progress 类工作（模块级）可以借“任务准入”思路，但不能把公开分数当产品结论。τ-bench 的 pass^k 语义（模块级）用于可靠性指标；inspect_ai 的 trial 语义（本地参考）用于四态实现。

### 指标

| 指标 | 定义 | 角色 |
|---|---|---|
| `independent_acceptance_rate @ pass^k` | 同一任务 k 次 trial 全部 Passed 的比例；Passed 只来自独立 oracle | **唯一主指标** |
| `false_completion_rate` | agent 声明完成但 state 未通过 / 所有声明完成 | 次指标；最危险的失败 |
| `false_accept_rate` / `false_reject_rate` | 验收门把坏补丁判过 / 把好补丁判错 | 验收质量；用 seeded defects/correct patches |
| `rework_rate` | 每个被接受任务的平均返工轮次 | 组织效率 |
| `tokens` | PM 输入/输出、Worker、verifier、compaction、retry 分项；每成功 Work 成本 | 成本轴；不得单独作为胜出依据 |
| `e2e_latency` | p50/p95，含等待审批/恢复 | 体验 |
| `human_interventions_per_work` | 澄清、审批、接管、复核次数 | 注意力成本 |
| `memory_induced_error` | 因记忆候选导致的错误 | 记忆准入 |
| `context_contamination` | 跨 Work 泄漏、过期事实当 Current、注入被当系统指令 | 上下文/信任 |
| `recovery_correctness` | 崩溃/迟到/重复后状态是否正确 | 恢复 |
| `stale_fact_injection_success` | 注入过期事实后仍被当作 Current 的比例（越低越好） | 事实图 |
| `evidence_citation_correctness` | 回执引用的 evidence id/版本是否真实且适用 | 回执/证据 |
| `infra_error_rate` / `invalid_rate` | 评测基础设施失败/任务不合法 | 必须单列，不进 pass 分母 |

所有指标按 stratum 报告；token 只做成本轴与 Pareto，不得单独作为胜出依据。`context_contamination` 与 benchmark 污染是两件事，报告分开命名。

### 统计协议

- **Trial 四态**：`Passed | AgentFailed | InfraError | Invalid`。`Passed` 必须来自独立 oracle；`AgentFailed` 是产品/模型失败；`InfraError` 是评测基础设施失败；`Invalid` 是任务/环境不合法（gold 不通过、测试被篡改）。`InfraError`/`Invalid` 不进 pass 分母，但单列率。
- **pass^k 为主，pass@k 仅参考**：同一任务 k 次 trial 全部 Passed；不足 k 次有效 trial 或任一任务缺 trial，该层结果返回 `None` 并标 `UNVERIFIED`，禁止用 0 或 100 补。gate 层 k=3，release-critical k=5；评测层可按任务分层抽样。产品内重试计入同一 trial 的 attempts 并报告；评测重复才是独立 trial，schema 分开。
- **配对与聚类**：同一任务在不同臂之间配对；按 repo/task family 做 cluster bootstrap；报告 95% CI 与逐 run 结果。
- **预注册**：运行前冻结 `EvalPlan`（primary contrast、MDE、k、strata、停止规则、任务集 digest）并发布 `plan_hash`；先跑 pilot 3 次估计方差与成本，再定样本量；不做 temperature 搜索、不按结果增删任务。
- **结论四态**：`Improved`、`Degraded`、`Inconclusive`、`Insufficient`。`Inconclusive` 不允许写成“无差异”；`Insufficient` 不允许写成“通过”。

### 消融与对照

1. **C2 vs C1**：上下文编译/事实版本/checkpoint 的净收益；固定 O1。
2. **masking vs summarization vs hybrid**：复现 Complexity Trap，并检查 Gemini 式反例是否在 DeepSeek 上出现。
3. **facts on/off**：事实图失效/门控的净收益；注入过期事实测拦截率。
4. **acceptance on/off**：独立验收 vs 只跑任务自带测试；用 seeded defects 测误判。
5. **O1 vs O0m**：组织净收益；同 token/算力。
6. **O2 vs O1**：并行净收益；记录集成冲突率、Unknown 比例、墙钟。
7. **C-flat vs 一层 Sub-PM**：Sub-PM 净收益；没有则默认关闭。
8. **memory admission on/off**：A/T/U/P 准入的收益/误伤。
9. **notification/interruption 参数**：打断预算、审批 TTL、静默四态对完成率与用户负担的影响。

### 判胜与 kill criteria

- **主判据**：B vs A2 在 C2 下，`independent_acceptance_rate @ pass^3` 的 95% CI 下限高于预注册 MDE，且 `false_completion_rate` 不劣化，成本在可接受范围。只满足“token 更少”不算胜。
- **上下文判据**：C2 vs C1 若只有成本改善、质量无差异，只能宣称“上下文效率”，不能宣称“Work 模式提升质量”。
- **并行判据**：C vs B 若无净收益或 `composite` Unknown/冲突率过高，默认关闭 O2。
- **Sub-PM 判据**：C-flat vs 一层 Sub-PM 若无净收益，默认关闭，不进入默认产品路径。
- **验收判据**：若 false accept/reject 超出预注册阈值，先修验收，不得用“独立验收”名义发布。
- **失败判据**：若 O1 在主对比上 `Inconclusive` 或 `Degraded`，Work 模式收缩为“单 Agent + 账本 + 事实 + 验收”；这是允许的、也是设计里写明的退路。

### 评测方法学引用

- τ-bench 的 pass^k 语义（模块级；本次未重开原文）：用“同一任务 k 次全过”衡量可靠性，而不是“至少一次过”。
- inspect_ai 的 trial/任务身份语义（本地参考 `/home/ctyun/code/kiana/reference_project/`；模块级）：内容哈希 + 生成参数，但仍需补 prompt/profile/上下文策略/工具 schema。
- AppWorld 的 no-op/gold 任务体检（本地参考；模块级）：no-op 必须 FAIL、gold 必须 PASS，否则任务不得进入 suite。
- AgentRewardBench、AI Agents That Matter、LLM-as-judge 偏差文献（模块级；本次未重开）：支持“不要用单一 LLM judge 作主验收”，只做预筛 + 人工抽检 20–30 例。
- OpenAI 的 SWE-bench Verified 审计（本次核实）：公开 benchmark 的测试与污染问题，支持私有 held-out 为主。
- ImpossibleBench（本次核实）：模型会“通过”不可能任务，支持 `agent_declared` 与 `state_verified` 分离、显式放弃选项。
- MAST（本次核实）：失败归因分类法可用于失败分析，但 κ 来自人工标注，不能把 LLM 自动归因当 gate。

## 被核查否决的引用清单

以下 6 条是模块核查中明确 `refuted` 的引用。正文只使用修正后的内容；原始错误数字不进入任何决策依据。

| 模块 | 原引用与原说法 | 核查结论 | 处理 |
|---|---|---|---|
| 03 | Mark et al., *The Cost of Interrupted Work: More Speed and Stress*, CHI 2008, pp. 107–110：称 36 名知识工作者、平均 23 分 15 秒恢复。 | 论文存在（Gloria Mark, Daniela Gudith, Ulrich Klocke, CHI 2008, pp. 107–110），但实验是 48 名参与者（原文 “Forty-eight subjects participated”；81% 为德国大学生，平均 26 岁），不是 36 名知识工作者；论文中没有 23 分 15 秒。36 名知识工作者、平均 23 分 15 秒恢复、约 2 个插入任务来自 2006-06-08 Gallup Management Journal 对 Gloria Mark 的访谈（shadowing 36 名知识工作者），不是 CHI 2008 论文。CHI 2008 的实际结论：被打断者完成任务更快且质量无差异，但压力、挫败感、时间压力和努力更高。 | 只用修正后的结论；删除 36/23:15；不作为“打断成本”的正向证据。 |
| 08 | AdaCoM（arXiv:2605.30785）Table 1：把 24.17→25.72（+6.4%）等数字归给 AdaCoM。 | 论文存在（arXiv:2605.30785，Lu Yi 等，2026-05-29，Renmin University/Tongyi Lab），但数字与归属错误。Table 1（BrowseComp-Plus Mean@3，4 agents）：ReAct 平均 24.17；24.17→25.72（+6.4%）是 MemAct 基线，不是 AdaCoM；AdaCoM 为 33.60（+39.0%）；AdaCoM w/o training 为 22.01（−8.9%，非 −8.7%）；−64.5% 是 SumAgent 在 GLM-4.5-Air 上的结果。训练后 AdaCoM 单 agent 相对增益为 +8.5%~+95.0%；−24.0% 是未训练 AdaCoM 在 Qwen3-Max 上的结果。 | 只作修正后的对比，不作为正向证据；不与 MemAct/SumAgent 混淆。 |
| 09 | RFC 9334 RATS：称 2022 年发布、3 个角色、Attester 自签证据、Verifier 自行采集证据、区分 endorsed/unendorsed claims。 | RFC 9334 实际发布于 2023 年 1 月（不是 2022）。§4.1 定义 7 个角色：Attester、Verifier、Relying Party、Relying Party Owner、Verifier Owner、Endorser、Reference Value Provider；Attester/Verifier/Relying Party 是核心三者，但 RFC 没有“3 个角色”的说法。两种参考模型是 Passport（Attester 把 Evidence 交给 Verifier，取得 Attestation Result 后向 Relying Party 出示）与 Background-Check（Attester 把 Evidence 交给 Relying Party，RP 原样转交 Verifier，Verifier 把 Attestation Result 返回 RP），并非“Attester 自签证据”/“Verifier 自行采集证据”。RFC 不使用 endorsed/unendorsed claims 术语（“endorsed” 仅在 §12.1.2.2 密钥保管示例出现一次），而是区分 Evidence 与 Endorsements。§10 的三类新鲜度机制（签名时间戳、nonce、epoch ID）属实。 | 只用修正后的术语与模型；机制类比保留，角色数/年份/术语不引用原说法。 |
| 10 | DRF（NSDI'11）：称 DRF 牺牲小任务；并给出错误的槽位/延迟数字。 | 概念正确（dominant share 上的 max-min、选最小 dominant share 的用户、对 truthful 用户 strategy-proof），但实验数字严重错位。原文 §7.2：48 节点 EC2，每节点 8 CPU/7 GB，Mesos 配 8 CPU/6 GB；10 分钟运行；小任务 1 CPU/0.5 GB，大任务 2 CPU/2 GB，各 80 个 task。Fig. 11 大任务平均响应时间：DRF 65 s；3/4/5/6 slots 69/72/123/196 s；CPU-fair 173 s（35 是完成数，不是 35 s）。Fig. 12 小任务平均响应时间：DRF 25 s；3/4/5/6 slots 61/39/35/56 s；CPU-fair 25 s（91 是完成数，不是 91 s）。只有 3/4/5/6-slot 变体；8/17/30 是任务完成数，不是槽位数。Facebook trace 的说法正确：2000 节点 trace 在 400 节点、12 slots/16 cores/32 GB 上模拟，大任务 JCT 最多降 66%，小任务仅 −3%。 | 只保留机制；删除“DRF 牺牲小任务”和错误数字；不声称 DRF 保护交互延迟。 |
| 17 | Sculptor（arXiv:2508.04664）Table 1：把 69.57→77.83（+8.26）等单格数字当作 NeedleBench-M-RS/PI-LLM 平均值。 | 论文存在（arXiv:2508.04664 v2，2025-09-27；Mo Li, L.H. Xu, Qitai Tan, Long Ma, Ting Cao, Yunxin Liu），proactive interference 及 fragmentation / summary-hide-restore / precise search 工具描述属实。但 Table 1 数字被误标为平均值：69.57→77.83（+8.26）实为 Claude-4-Sonnet 的 PI-LLM 256 updates/64K 单格，并非 NeedleBench-M-RS 平均；NeedleBench-M-RS 平均为 Claude 67.0→94.0（+27.0）、GPT-4.1 48.0→71.0（+23.0）、DeepSeek-V3 50.0→58.0（+8.0）。67.83→83.91（+16.08）实为 GPT-4.1 的 PI-LLM 32 updates/8K 单格，并非 PI-LLM 平均；PI-LLM 平均为 Claude 84.04→89.94（+5.90）、GPT-4.1 73.29→79.87（+6.58）、DeepSeek-V3 57.39→57.27（−0.12）。 | 只用修正后的平均值；注意 DeepSeek-V3 在 PI-LLM 上无增益，不能把“主动上下文管理对所有模型都有效”写成结论。 |
| 28 | PostgreSQL SSI（PVLDB 2012）：称 435/422/208 req/s 与 0.004%/0.03%/0.76% 来自内存 TPC-B++（25 warehouses）。 | 论文真实（Ports & Grittner, PVLDB 5(12): 1850–1861, 2012），机制描述正确：SIREAD 谓词锁记录实际读过的 tuple/page/relation 与索引间隙、rw-antidependency、T1 --rw→ T2 --rw→ T3 且 T3 最先提交的 dangerous structure 才中止、SIREAD 摘要带来假阳性；SIBENCH CPU 开销 10–20%、deferrable 1200 次试验（间隔 1 s）中位 1.98 s/90% 在 6 s 内/最大 20 s、PSSI 最多降低 40% 也均正确。但数字段错误：435/422/208 req/s 与 0.004%/0.03%/0.76% 出自 Figure 6 “RUBiS performance”（RUBiS，85% 只读，6 GB 磁盘数据库），不是“内存 TPC-B++（25 warehouses）”；论文 §8.2 的基准是 DBT-2++（TPC-C 类，不是 TPC-B++），25-warehouse 全内存配置（3 GB）的结果仅以 Figure 5 的“相对 SI 的百分比”给出，无绝对 req/s。且 S2PL 的序列化失败率原文为 0.76%，不是 76%。 | 只保留机制（SIREAD/危险结构/假阳性）；删除绝对吞吐与错误百分比；不把 SSI 的数字迁移到 Work 并发。 |

## 总参考文献

**去重说明**：29 个模块文末合计 287 条，其中外部来源约 200 条；脚本按标题/URL 聚类约 180 个簇，人工复核后仍有少量合并/拆分误差。本表是“影响正文决策的去重合并版”，不是 287 条的逐条复制；未列入的条目保留在模块文末，状态以模块为准。状态图例：`[本次核实]` = 本次总览通过 WebSearch/WebFetch 打开或检索并核对到正文数字/结论；`[模块核实]` = 模块文末标为已核实/修正，本次未重开原文，只作机制/背景；`[修正]` = 原说法有误，正文只用修正后内容；`[未核实]` = 不作为决策依据；`[本地]` = 本仓库代码/规格/计划/参考源码。

### A. 本次总览直接核实的外部来源

1. *The Complexity Trap: Simple Observation Masking Is as Efficient as LLM Summarization for Agent Context Management*. arXiv:2508.21433. `[本次核实]` 成本减半、质量中性偏正、混合 −7%/−11%；Qwen3-Coder 480B 53.8→54.8；Gemini 2.5 Flash thinking 40.4→36.4/31.4。
2. *Towards a Science of Scaling Agent Systems*. arXiv:2512.08296（v1/v3）. `[本次核实]` v3：260 配置、6 benchmark、5 架构、3 模型家族、R²=0.373/0.413、相对变化 +80.8%~−70.0%、错误放大 4.4×/17.2×、饱和约 45%、87% held-out 架构选择；v1：180 配置/4 benchmark、R²=0.513。
3. *Why Do Multi-Agent LLM Systems Fail?*（MAST）arXiv:2503.13657. `[本次核实]` 1,642 traces、7 框架、14 模式；终版 44.2%/32.3%/23.5%，早期版本 41.77/36.94/21.30。
4. *ImpossibleBench*. arXiv:2510.20270. `[本次核实]` GPT-5“通过”54% 不可能任务；显式放弃选项后作弊降到 9%。
5. *When Retrieval Hurts Code Completion*. arXiv:2605.14478. `[本次核实]` stale-only 15/17（Qwen2.5-Coder-7B）、13/17（gpt-4.1-mini）；current-only 0/17；no-retrieval 1/17；Jaccard 75%。
6. *Semantic Context Handoff*. arXiv:2611.24357. `[本次核实]` 状态—证据分离；150 任务 SWE-bench 80.0→86.9 Pass@1；token −43%、墙钟 −41%；作者自报，未独立复现。
7. *TRACE*. arXiv:2609.33517. `[本次核实]` 四门（authorization/temporal/applicability/provenance）+ coverage；ManBench-Return VIA 92.6–98.3%、IIR 98.4–99.5%；CUPMem 3.99× tokens。
8. *Agentless: Demystifying LLM-based Software Engineering Agents*. arXiv:2407.01489（FSE 2025）. `[本次核实]` 96/300=32.00% SWE-bench Lite，$0.70/issue。
9. OpenAI. *Why we no longer evaluate SWE-bench Verified*. `[本次核实]` 审计 138 个 o3 64 次未解决问题（27.6% of 500）；59.4% 实质缺陷；35.5% 过窄、18.8% 过宽、5.1% 其他；污染。
10. Anthropic. *How we built our multi-agent research system*. `[本次核实]` 内部研究评测 +90.2%；约 15× chat token；约 80% BrowseComp 方差由 token 解释；建议先单 Agent；研究任务非编码。

### B. 机制、形式方法与工程文献（模块核实或本次未重开）

11. Bazel Skyframe reference. `[模块核实]` 声明依赖、局部失效与重算；机制可借，不能假设模型会列全依赖。
12. rustc incremental compilation. `[模块核实]` query 依赖、早停、增量重算；迁移到 LLM 事实需自测依赖精度。
13. in-toto. `[模块核实]` 供应链 attestation/签名；用于 gate-record 的独立执行器类比，不宣称已实现签名。
14. Ports & Grittner. *Serializable Snapshot Isolation in PostgreSQL*. PVLDB 5(12): 1850–1861, 2012. `[修正]` 机制正确；RUBiS/DBT-2++ 数字已修正，见第 28 模块条目。
15. Ghodsi et al. *Dominant Resource Fairness*. NSDI'11. `[修正]` 机制正确；实验数字已修正，见第 10 模块条目。
16. RFC 9334 RATS Architecture. `[修正]` 2023-01；7 角色；Passport/Background-Check；Evidence/Endorsements；§10 新鲜度。
17. A2A protocol. `[模块核实]` Agent 间任务声明/结果；09 指出缺 budget/depth/version/epoch，需补或标 unsupported。
18. MCP specification. `[模块核实]` 工具/资源协议；17 的治理与 29 的连接器生命周期分别处理账号/凭据与协议。
19. τ-bench. `[模块核实]` pass^k 语义；本次未重开原文，方法学用于评测方案。
20. inspect_ai. `[本地]` 本地参考实现；任务身份/trial 语义；D2 指出其身份字段不覆盖 prompt/profile/上下文策略/工具 schema。
21. AppWorld. `[本地]` no-op/gold 任务体检；用于任务准入思路。
22. SWE-bench / SWE-bench+. `[模块核实]` 隐藏测试、patch 后注入、测试来源；公开集污染与测试缺陷需审计。
23. AgentRewardBench. `[模块核实]` Agent 评测的奖励/判断偏差；支持多 judge + 人工抽检。
24. *AI Agents That Matter*. `[模块核实]` 成本/可复现性/基线匹配；支持 O0m 与全链路成本。
25. LLM-as-judge 偏差文献. `[模块核实]` 位置/长度/自我偏好等偏差；只做预筛，不作 gate 唯一依据。
26. Plan-and-Act（ICML 2025）. `[模块核实]` 计划者/执行者分离；与 PM/Worker 的结构类比，但不直接证明编码收益。
27. Concord. arXiv:2610.05281. `[模块核实]` 工具观察在文件改变后需更新；未覆盖全部派生事实与旧决策。
28. TVCache. arXiv:2602.10986. `[未核实]` 模块状态不一致（部分已核实/部分未核实）；本次未重开，正文不使用其数字。
29. CRDT / Inria HAL. `[未核实]` 多端合并的潜在机制；本次未核实，跨机后置。
30. ATMS. `[未核实]` 假设维护系统的复杂度；本次未核实，不作为事实图依据。
31. Conformal prediction. `[未核实]` 覆盖率保证的潜在机制；本次未核实，不用于验收阈值。

### C. 产品与本地参考实现（模块抽查，不作效果量证据）

以下仓库位于 `/home/ctyun/code/kiana/reference_project/`，仅作为工程对照；模块文末的“已核实”多指源码抽查，不等于外部效果量证据。`[本地]`

- OpenHands、SWE-agent、Claude Code、Codex、Cline、Kilo Code、Goose、Letta、LangMem、Graphiti、Cognee、Hindsight、Mastra、AgentScope、AG2、ADK-Python、Agent Framework、DeerFlow、GPT-Researcher、DSPy、Inspect AI、ACon、AppWorld、A2A、DBOS Transact Python、MCP-Agent、Hermes Agent、Harness SDK。

产品/协议声明中本次未核实、正文不当作证据的条目：`[未核实]` Kiro EARS、Devin Playbooks、Devin managed orchestrator、Cursor 2.x memories removal、Replit code-freeze/fake-data、Factory Missions、OpenAI Agents SDK handoff semantics、consumer Work products。

### D. 被核查否决/仅修正后使用的引用

- Mark, Gudith, Klocke. *The Cost of Interrupted Work*. CHI 2008, pp. 107–110. `[修正]` 48 名参与者；36/23:15 属另一来源。
- AdaCoM. arXiv:2605.30785. `[修正]` Table 1 归属与数字修正；只作对比。
- RFC 9334. `[修正]` 2023-01、7 角色、Passport/Background-Check、Evidence/Endorsements。
- Ghodsi et al. DRF. NSDI'11. `[修正]` 机制保留，实验数字修正。
- Sculptor. arXiv:2508.04664. `[修正]` Table 1 单格 vs 平均值；DeepSeek-V3 PI-LLM −0.12。
- Ports & Grittner. SSI. PVLDB 2012. `[修正]` 机制保留，RUBiS/DBT-2++ 数字修正；S2PL 0.76% 非 76%。

### E. 本地规格、代码与计划

- `/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md` `[本地]`
- `/home/ctyun/code/kiana/docs/archive/Kiana_Work_对话记录.md` `[本地]`
- `/home/ctyun/code/kiana/docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md` `[本地]`
- `/home/ctyun/code/kiana/docs/implementation/kiana-v1/CONTEXT-INVARIANTS.md` `[本地]`
- `/home/ctyun/code/kiana/docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` `[本地]`
- `/home/ctyun/code/kiana/crates/kiana-session/src/work_context.rs` `[本地]`
- `/home/ctyun/code/kiana/ARCHITECTURE.md` `[本地]`
- `/home/ctyun/code/kiana/docs/implementation/kiana-v1/ADR-015-KIANA-NATIVE-PI-EXIT.md`、`ADR-016-PORT-COMPLETE-OWN-PRODUCT.md` `[本地]`
- `/tmp/kplan/plan/00-MASTER-PLAN.md` `[本地]` 24 WP、709 AC、263 slices、448.5 codex-days；关键路径约 218.5 天。
- `/tmp/kplan/plan/WP24-work-productization.md` `[本地]` 只读 `/work` 面板、`kiana work` CLI、离线 acceptance 恒 unverifiable、不改 `kiana.work_records` v1、不加 RPC；需降级/重命名。
- `/tmp/kplan/work-design/modules/01-goal-contract.md` 至 `29-connector-lifecycle.md`（29 个文件，28,670 行）`[本地]`

### F. 未核实清单（正文不依赖）

- 多 Agent 编码配对数字 0.522→0.506、Terminal-Bench 0.344→0.278：本次检索未找到可打开来源，正文不使用。`[未核实]`
- ATMS 复杂度、conformal coverage、consumer Work products、Factory Missions、Devin managed orchestrator、OpenAI Agents SDK handoff semantics、Replit code-freeze/fake-data、Kiro EARS、Devin Playbooks、Cursor 2.x memories removal、CRDT/Inria HAL、Letta sleep-time、TVCache 具体数字、18.48 steps、TRACE 特定 STALE 数字（模块级未重开）。`[未核实]`

**最后一句**：这份总览的价值不在于把 29 个模块写得更长，而在于给出一个可以被实验杀死的主张。如果 O1 vs O0m 在三臂评测中不能提高独立验收率、不能降低误判完成率，那么 Work 模式应诚实地退回“单 Agent + 持久账本 + 事实版本 + 独立验收”；这仍然是 Codex/Claude Code 没有的东西，但不再是“PM 组织一定更强”的故事。反过来，如果实验通过，本文的领域对象基线、派工/验收/事实/预算不变量就是把它产品化的施工图。

**模块 30/31（UI 补充，未计入上表 29 个模块）**：`modules/30-tui-work-interaction.md`（TUI）与 `modules/31-desktop-work-interaction.md`（桌面）把 Work 完成状态固定为四层词汇 `run_terminal` / `receipt` / `verdict` / `lifecycle`，其中 `lifecycle` 就是 02 D5 的十态；详见 P0-4。
