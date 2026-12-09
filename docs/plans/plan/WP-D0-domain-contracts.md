# WP-D0 Work 薄内核领域契约

> 阶段：B-Core。工时：6–10d。
> 前置：门 A1（WP01–07 / WP09、CI 与可复现证据）；本 WP 先于 WP12 / D1。
> 上游：[ROADMAP.md](../ROADMAP.md) §3、§7、§10；[00-DYNAMIC-AMENDMENT.md](../design/work-design/00-DYNAMIC-AMENDMENT.md)；[work-dynamic-architecture-survey.md](../../research/work-dynamic-architecture-survey.md) §1、§2、§4、§5。
> 执行边界：遵循 [CLAUDE.md](../../../CLAUDE.md)。落盘、模型请求和协议 JSON 经 `kiana-json` 编码；会话保持单线程 `LocalSet`；显式传递 `CancellationToken`；禁止用 `cargo fmt` 写文件，仅可 `--check`。

## 目标与明确不做

冻结五组内部 Rust 契约，为 D1 路由、D2 编译和 D3 验收提供唯一写入边界。
交付 v2 → v3 迁移预演、schema / conformance 和四点崩溃矩阵。
单机保留稳定身份、owner conversation、detached 门禁、本地备份及 schema 兼容。

- 模块 24 跨租户及跨主体转移移至 D7。
- 模块 25 全存储 `StorageEpoch` 注册表移至 D7。
- 模块 28 跨 Work 组合锁、去重和合并移至 D7。
- 模块 29 外部 OAuth、账户及凭据生命周期移至 D7。D7 默认不排期。
- 四扩展只冻边界；生产策略、上下文分级、独立 verifier 和审批编排由后续 WP 实现。
- 排雷：摘要、检索与模型自述均无写权限；旧 v2 数据缺失的证据或身份绑定不得推断为通过。

## 现有代码对接点

按调研 §4.1 复用以下路径，代码块中的新名称为拟议接口。

| 路径 | 接入 |
|---|---|
| `crates/kiana-session/src/subagent/work_store.rs` | `WorkHeader`、`WorkRecord`、`WorkLifecycle`、`DurableWorkStore::begin_run`、`WorkChange`；`WorkOp::Finish` 保留 Run 终态 CAS。 |
| `crates/kiana-session/src/durable_store.rs` / `crates/kiana-durable/src/lib.rs` | `SessionImpl`、`SessionChange`、`Tx::doc`、原子 Storage batch；同一 slot 提交 workflow 和 Work。 |
| `crates/kiana-session/src/work_context.rs` | `resolve_scope` 划定观测作用域；`WorkContextCheckpoint` 导入为带覆盖范围的历史候选。 |
| `crates/kiana-session/src/agent_session/agent_events.rs` / `crates/kiana-session/src/agent_session/plan_artifacts.rs` | 正式 append 时注册观测；沿 `Core::enforce_aggregate_tool_result_budget` 的原件与 artifact 引用追溯。 |
| `crates/kiana-session/src/agent_session/work_api.rs` | `verify_work` 对接类型化裁决；`force_accept_work` 显式留痕，v3 写入由 reducer 守卫。 |

## 核心 Rust 契约

以下为接口草案。ID、revision、digest 和证据引用使用窄类型。
有序集合以稳定 ID 排序，序列化层固定 schema 与字段映射。

```rust
struct GoalContract {
    revision: IntentRevision,
    clauses: BTreeMap<ClauseId, Clause>,
    must_not: BTreeMap<ClauseId, Constraint>,
}
enum IntentEdit {
    Add { clause: VersionedClause },
    Delete { target: ClauseId },
    Replace { target: ClauseId, next: VersionedClause },
}
struct IntentChange {
    expected: IntentRevision,
    confirmation: ConfirmationRef,
    edit: IntentEdit,
}
struct Tombstone {
    retired: ClauseId,
    at: IntentRevision,
    replaced_by: Option<ClauseId>,
}
struct WorkLedgerV3 {
    work_uid: WorkUid,
    owner: ConversationId,
    revision: WorkRevision,
    active_run: Option<RunId>,
    journal_cursor: JournalSeq,
}
trait WorkWriter {
    fn commit(&mut self, expected: WorkRevision, change: LedgerChange)
        -> Result<CommitReceipt, CommitError>;
}
struct SourceDep {
    path: WorkPath,
    sha256: Digest,
    range: LineRange,
}
struct Observation {
    id: ObservationId,
    work: WorkUid,
    deps: Vec<SourceDep>,
    raw: EvidenceRef,
    archive: Option<ArchiveId>,
}
trait ObservationRegistry {
    fn get(&self, work: WorkUid, id: ObservationId) -> Option<&Observation>;
}
trait ContextCompiler {
    fn compile(&self, input: CompileInput<'_>, cancel: &CancellationToken)
        -> Result<CompiledContext, CompileError>;
}
trait RoutingPolicy {
    fn propose(&self, view: RoutingView<'_>) -> TopologyProposal;
}
trait FailureProbe {
    fn inspect(&self, event: &CommittedWorkEvent) -> Vec<FailureSignal>;
}
trait BudgetGovernor {
    fn quote(&self, view: BudgetView<'_>, ask: BudgetRequest)
        -> Result<ReservationProposal, BudgetError>;
}
enum VerificationOutcome {
    Passed(EvidenceRef),
    Failed(EvidenceRef),
    Unverifiable(VerificationGap),
    SpecTestConflict(ConflictEvidence),
}
struct VerificationRecord {
    work: WorkUid,
    candidate: CandidateRevision,
    intent: IntentRevision,
    outcome: VerificationOutcome,
}
```

## 写入与兼容

1. 会话请求携带 Work、owner、expected revision；detached 或 owner 不符立即拒绝。
2. 宿主确认编辑；对照旧 revision 逐项校验，再原子提交条款及墓碑。Replace 分配新 ID。
3. 删除和替换可命中普通条款或 `must_not`；两张表共享 ID 空间，且不得复用退役 ID。
4. `must_not` 由合约原文单独投影。完整条款及其内容不得交给摘要器或摘要恢复层。
5. reducer 在同一原子批次写 revision、状态与 append-only journal；重放验证连续水位。
6. evidence 内容寻址、归属明确；归档引用可定位原件，与模型所述摘要分开。
7. 来源路径在 Work 根下规范化；范围用一基、半开行区间，未知范围显式表示整文件。
8. 跨存储只消费已提交事件，以稳定键重放；后台 journal 不写 Work lifecycle。
9. 扩展 trait 提出决策或投影；派工、预算预留与终态通过宿主写入器。
10. `run_terminal`、`receipt`、`verdict`、`lifecycle` 各有独立投影。

### 迁移与故障注入

- dry-run 只读 v2，输出身份、版本、旧证据缺口与转换计划，汇总将新增的键和拒绝原因。
- 使用真实 v2 fixture 覆盖旧终态、进行中、detached、未验收、重复 ID、未知 schema。
- 在维护边界备份并校验源指纹；显式采用时 CAS 源 revision，原子切换 schema 和权威记录。
- 未采用时保留 v2 兼容读取。旧记录归档为只读；回退演练从已核验备份恢复至隔离目录。
- 未知 schema 拒绝写；迁移中止或重试通过迁移标识和源指纹识别，禁止跨版本持续双写。

| 崩溃点 | 重启断言 |
|---|---|
| C1 转换输入已冻结，提交前 | v2 仍权威，重试能得到同一转换计划。 |
| C2 构造原子批次时，提交前 | 无 v3 半记录、游离 journal 或双活。 |
| C3 存储确认提交后、应答前 | v3 已权威，重复采用只返回原结果。 |
| C4 确认提交后、投影/消费完成前 | 重放一次逻辑变化，游标与状态对齐。 |

## 任务切片

| 切片 | 工时 | 落地 | 前置 | 验收 |
|---|---|---|---|---|
| S1 | 1–2d | 条款、修订和墓碑 | 门 A1 | AC01 |
| S2 | 2–3d | v3 reducer、原子批次、迁移与崩溃矩阵 | S1 | AC02、AC05、AC06 |
| S3 | 1–2d | observation 与来源契约 | S2 | AC03 |
| S4 | 1d | 四扩展小接口与测试替身 | S2、S3 | AC04 |
| S5 | 1–2d | 裁决契约、schema golden、写权巡检 | S1–S4 | AC02、AC07 |

## 验收条件与命令

- **AC01** 确认的 Add/Delete/Replace 各推进一次 revision；旧 revision、重放、退役 ID 复用被拒；摘要输入与输出夹具找不到 `must_not` canary。
- **AC02** 同一 Work 同时最多一个可写顶层 Run；两个相同 expected revision 仅一次提交；版本、状态、journal 同步增长，双写计数为零。
- **AC03** 路径越界、跨 Work、非法范围与摘要不匹配拒绝；同一归档可寻址并复验字节。
- **AC04** conformance 替身验证四扩展的只读/提案权限；取消传入编译器，取消结果无提交。
- **AC05** dry-run 前后存储字节及目录清单相等；重复报告稳定；v2 与未知 schema 负例均覆盖。
- **AC06** 注入 C1–C4，重启后检查权威版本、journal 顺序、活动 Run 与幂等计数；执行一次备份回退演练。
- **AC07** 四类裁决均有稳定 wire fixture；缺证据、候选 revision 过期和冲突均无法写为 Accepted。

实施时按以下前缀命名回归；nextest 选中零用例或跳过门禁用例均不计通过。

```bash
cargo nextest run -p kiana-session -p kiana-durable -E 'test(work_d0_)'
cargo nextest run -p kiana-session -p kiana-durable
cargo fmt --check -p kiana-session -p kiana-durable
```

归档 fixture 版本、迁移前后指纹、四次故障注入结果及并发 CAS 记录，供门 B 复核。
