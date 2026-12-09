# WP-D1 动态派工与局部事务修复

> 阶段：B-Core。工时：WP 总估算 25–35d（路线图）；S1–S7 实施小计 15–22d，余量覆盖试点、真实入口矩阵和收口。
> 前置：D0；沿用 WP12 的 WP01/03/04/06/07/09；WP12 语义收口含 D2，D4 接生产审批。
> 上游：[ROADMAP.md](../ROADMAP.md) §3、§7、§10；[00-DYNAMIC-AMENDMENT.md](../design/work-design/00-DYNAMIC-AMENDMENT.md)；[work-dynamic-architecture-survey.md](../../research/work-dynamic-architecture-survey.md) §1、§2、§4、§5。
> 执行边界：遵循 [CLAUDE.md](../../../CLAUDE.md)。落盘、模型请求和协议 JSON 经 `kiana-json` 编码；会话保持单线程 `LocalSet`；显式传递 `CancellationToken`；禁止用 `cargo fmt` 写文件，仅可 `--check`。

## 目标与明确不做

新 Work 从 `SingleAgent` 启动。以 WP09 权威计划图为输入，验证后动态准入 `PmWorkers`。
单 Agent 与 worker 共用 typed dispatch、预算、证据和验收写路径。
交付 ALAS 最小子图事务修复、SyncPlan 确定性等待图和 MAST 在线事件探针。
吸收 WP12 的默认工具、任务控制、定义入口和 Work 事件；审批生产实现交 D4。

- 淘汰 AgentSpawn 权重、阈值、打分及收益假设。委派收益使用预算匹配的本地对照。
- 禁止嵌套委派、远程 worker 和多层团队；独立重启和团队预算扩展归默认关闭的 D5。
- D7 延期模块 24/25/28/29。本片只操作单 Work、本地工作区和可对账效果。
- 禁止将模型计划、超时或成功自述直接用于状态推进；缺少校准走 SingleAgent。

## 现有代码对接点

调研 §4.1 是下列运行入口的核对依据。WP12 是工程接线的补充参考。

| 路径 | 现有接口 |
|---|---|
| `crates/kiana-session/src/subagent/work_store.rs` | `DurableWorkStore::begin_run`、`WorkChange`、`WorkOp::Finish`。 |
| `crates/kiana-session/src/agent_session/work_lifecycle.rs` | `prepare_work`、`run_work_lifecycle`、`finish_work_outcome`、`WorkLaunch::Stages`。 |
| `crates/kiana-session/src/background/durable.rs` | `DurableTaskJournal`、`JournalChange`、终态序列与去重。 |
| `crates/kiana-session/src/durable_store.rs` / `crates/kiana-durable/src/lib.rs` | `SessionChange`、`Tx::doc`、原子 Storage batch；复用 `HarnessImpl` 阻塞视图。 |
| `crates/kiana-session/src/subagent/task_tool.rs` / `crates/kiana-session/src/agent_session/subagent.rs` | 委派入口、`is_delegation_tool_name`、`resume_work`。 |
| `crates/kiana-config/src/settings/tools.rs` / `crates/kiana-session/src/agent_session/session_init.rs` | 默认工具名单、会话激活与旧 transcript 恢复。 |
| `crates/kiana-session/src/subagent/work.rs` / `crates/kiana-rpc-print/src/json_event.rs` | `WorkEventSink`、`encode_work_event` 与事件 wire 投影。 |

## 核心 Rust 契约

```rust
enum Topology {
    SingleAgent,
    PmWorkers { slots: WorkerSlots, calibration: CalibrationId },
}
enum WaitFor {
    Milestone { producer: StepId, generation: Generation },
    ArtifactState { artifact: ArtifactId, generation: Generation, digest: Option<Digest> },
}
struct SyncPlan {
    revision: PlanRevision,
    waits: BTreeMap<StepId, Vec<WaitFor>>,
}
struct AttemptKey {
    run: RunId,
    step: StepId,
    attempt: AttemptNo,
    generation: Generation,
}
struct RepairFence {
    plan: PlanRevision,
    intent: IntentRevision,
    workspace: WorkspaceDigest,
    generation: Generation,
}
struct RepairDraft {
    expected: RepairFence,
    affected: BTreeSet<StepId>,
    protected: BTreeMap<ArtifactId, Digest>,
    write_scope: PathScope,
    reservation: ReservationId,
}
fn choose_topology(graph: &ValidatedGraph, quote: &BudgetQuote, policy: &Calibration)
    -> Topology;
fn find_wait_cycle(plan: &SyncPlan, state: &WorkflowView) -> Option<Vec<StepId>>;
fn commit_repair(writer: &mut dyn WorkWriter, repair: VerifiedRepair)
    -> Result<CommitReceipt, CommitError>;
```

`WorkerSlots` 活跃 worker 上限为 2，空闲槽位可保持空置；PM 不计 worker 槽，计入总预算。
`RoutingPolicy` 提案经宿主终检后才可持久化；所有句柄按 Work、Run 与 generation 定址。

## 派工、等待与修复

1. WP09 图仍为唯一计划权威。验证 DAG、边引用、唯一工件生产者、路径作用域与未知依赖。
2. 从就绪节点计算保守兼容宽度。读读可并行，写写、写读重叠或路径不明确视为冲突。
3. 宽度 ≥2、耦合低于冻结阈值、同资源预算下并行关键路径净收益为正才升级。
4. 净收益扣协调、隔离、合并、等待及共同验收开销；未知估计、权限或预算不足回退串行。
5. 在安全点持久化 topology、attempt、generation、effect key 与预算预留，再启动执行。
6. SyncPlan 用尚未满足的同代次等待建 waiter → producer 边；已满足项不入图。
7. 可解除的外部等待标为有界阻塞；缺生产者为验图错误。按稳定 ID 遍历，循环用规范旋转输出。
8. ALAS 以失败、环中步骤或失效证据为 seed，只沿必须重算的依赖与写域冲突闭包传播。
9. 将旧 attempt 隔离；修复在 staging 执行，保留闭包外状态和所有已验收产物摘要。
10. 验证新图与写域，核对受保护字节；同一提交 CAS 核对 plan、intent、workspace、generation。
11. CAS 冲突重新读图、重算闭包。写域越界、保护不满足或预算耗尽时升级给用户或显式退出。
12. 迟到回执可审计，仅当前 attempt 与终态 sequence 能推进。效果按稳定 key 对账，未知效果升级。
13. MAST 消费结构化已提交事件，识别无进展重复、不可用交接、提前完成；记录触发键、阈值与证据。
14. MAST 每事件执行有界规则，使用现有事件字段，额外模型调用及模型 tokens 均为零。

## WP12 工程承接

- 新会话默认启用 `task` 工具族；保留 `defaultTools`、精确 `--tools` 和 `--exclude-tools task`。
- 旧 transcript 保留显式 opt-out；无法证明选择来源时沿兼容规则恢复。无后台能力走启动诊断。
- 工具可以被发现，启动 worker 仍须通过宿主路由、权限和预算门禁；附稳定降级原因。
- `task_send` 支持 steer/follow_up，拒绝过期或越域句柄；终态关闭入口。
- `task_wait` 订阅状态，区分终态、超时与取消；timeout 不隐式中断。先订阅并核对当前值以防漏终态。
- `task_interrupt` 传播取消并调用 D4 清挂起审批；`task_resume` 经 `resume_work` 校验后新建 attempt。
- 父作用域控制整族工具，子代理声明、调用和恢复工具池都过滤整族。
- 委派入口注入 `WorkEventSink`；同步 sink 通过通道交给 LocalSet 消费，向 TUI/RPC/print 投影。
- 事件与 durable ledger 关联，wire 字节 golden；不写旧 transcript，观察端断连不改变账本。
- `--agents <json|@file>` 经会话工厂贯穿新建、切换及恢复；`/agents` 显示来源及未加载信任状态。
- 定义解析复用 WP12 的 frontmatter 字段与来源顺序。执行侧落实 model/effort、hooks、skills、memory、background。
- `mcpServers` 采用授权 Reference 过滤，Inline 明确拒绝；description/prompt 和现存字段纳入回归。
- 项目定义门禁复用 WP07/D4；审批 transport 必须有显式能力，卡片与令牌由 D4 实现。

## 任务切片

| 切片 | 工时 | 落地 | 前置 | 验收 |
|---|---|---|---|---|
| S1 | 2–3d | 计划验图、串行执行、预算预留 | D0 | I1–I3 |
| S2 | 2–3d | 动态路由、收益校准与降级 | S1 | I2、I3 |
| S3 | 2–3d | SyncPlan 等待图、MAST | S1 | I4、I8 |
| S4 | 3–4d | ALAS、staging、fence CAS 与迟到回执 | S2、S3 | I5–I7 |
| S5 | 2–3d | 默认工具族、控制面、事件 Sink | S1、S4 | AC02 |
| S6 | 2–3d | 定义 frontmatter、CLI 与面板接线 | S5 | AC03 |
| S7 | 2–3d | 真实入口矩阵、对照预注册 | S1–S6 | AC04、AC05 |

## 验收条件与命令

**AC01 八条确定性不变量**

| ID | 机器断言 |
|---|---|
| I1 | 同一任务图非法边或多生产者被拒；无持久 attempt/预算不得触发执行。 |
| I2 | 默认串行；仅当兼容宽度、耦合、净收益全合格才升级；活跃 worker ≤2。 |
| I3 | 不超 tokens、金额、deadline、并发及验收保留量；未知指标走串行或停止。 |
| I4 | 同输入不同插入顺序产生相同 cycle；合法外部等待没有伪环。 |
| I5 | 修复仅修改受影响闭包内授权写域；闭包外步骤记录和已验收摘要不变。 |
| I6 | 四个 fence 任一漂移均零可见修复提交；重试幂等。 |
| I7 | 迟到或重复回执零状态推进；effect key 重放零重复副作用。 |
| I8 | 三类 MAST fixture 命中且正常进展零误触发；provider 调用增量为零。 |

- **AC02** 验证默认/退出/降级、五工具权限、超时/取消/恢复与事件字节 golden。
- **AC03** 验证定义来源、配置穿透、字段生效、信任门禁及 TUI/headless 面板。
- **AC04** 以真实 `CARGO_BIN_EXE_kiana` 运行以下用例，保持历史场景编号。
- **AC05** 预注册 O1 对 O0m 的预算匹配规则、20–30 个私有任务、k=3、回退与收益阈值。D2 完成共用四臂实测。

| E2E | 通过条件 |
|---|---|
| E2E-01 | 真实入口创建 A/B，账本分别持久化且无 Run，重启 ID 稳定。 |
| E2E-02 | 前台委派同 Work 提交，覆盖宽图升级及串行回退。 |
| E2E-03 | A→B→A 请求无跨域泄漏，digest 复算一致，时间线未改写。 |
| E2E-04 | threshold/overflow 后仍 scoped，无全历史回退；D2 收口编译变体。 |
| E2E-05 | 后台状态和终态可观察；fixture 注入循环、局部修复与迟到回执，通知只推进一次。 |
| E2E-06 | Ask 后等待，绑定批准后同 Run 执行一次；D4 收口 TUI 与重放负测。 |
| E2E-07 | verify 对通过、失败、缺证据给出独立投影；D3 扩充冲突及组合路径。 |

实施时用下列过滤前缀命名。跨 WP 场景在依赖齐备后复跑，替身覆盖不抵真实入口结果。

```bash
cargo nextest run -p kiana-session -p kiana-durable -E 'test(work_d1_)'
cargo nextest run -p kiana-coding-agent --test product_e2e -E 'test(work_d1_e2e_)'
cargo nextest run -p kiana-interactive -p kiana-rpc-print -p kiana-config -E 'test(work_d1_)'
```

归档请求体和账本摘要、退出码、路由原因、cycle、修复范围及迟到回执去重键。
