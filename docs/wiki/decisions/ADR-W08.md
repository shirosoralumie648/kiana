# ADR-W08 严格验收、组合版本与人工特批

> 当前模块归属。产品验收入口在 `kiana-session`，D3 incumbent composite 与角色对照实现及测试在 `kiana-evals`，WP21 LiveAdapter 在 `kiana-server`。

## 状态

历史设计记录，当前实施范围与未交付目标见正文。对应 Master PRD §5.2–5.5、§12 `WORK-01` / `VER-01` 与 §14.2。原 Master PRD v2.2 对应章节，仅供历史追溯

## 背景与约束

Worker 回执证明某次执行作了哪些尝试。验收须由独立验证者对冻结契约和准确候选版本重做判定。现有 `RequirePassed` 已拒绝 `Failed` 和 `Unverified`，旧 `AgentSession::verify_work` 对部分无法取证的路径返回 `Unverified` 并保留 `Submitted`，对不通过的部分路径写入 `Rejected`。既有 D0/D3 守卫和组合验证结构可复用，严格模式需要将这些结果统一投影为确定的生命周期动作。[WorkAcceptancePolicy](../../../crates/kiana-session/src/subagent/work.rs) · [旧验证入口](../../../crates/kiana-session/src/agent_session/work_api.rs) · [候选裁决](../../../crates/kiana-session/src/work_d0/verification.rs)

## 架构决策

1. Worker 通过有效的 Run/attempt 提交结构化回执，将 Work 推进至 `Submitted`。宿主锁定 `validation-contract.md` 的必选断言、配置或仓库提供的验证入口、证据预算与目标版本，并推进至 `Verifying`。独立机器验证在冻结快照执行，独立只读审查在新上下文取证，分别提交关联证据。契约中机器断言全部 `Passed`、强制审查完成且无阻断、所有证据通过版本与写入权威校验时，Owner 才能提交 `Accepted`。通过判定与终态写入之间出现版本漂移时，旧裁决归档并要求对当前版本重验。[ADR-W01](ADR-W01.md) · [ADR-W03](ADR-W03.md)

2. 验收结论与 Work 生命周期分别保存。严格模式按下表决策，并在同一次 Owner 提交中保留逐条断言结果、原因码、证据引用与下一次恢复前提。

   | 独立验证结果 | 生命周期 | 恢复条件 |
   | --- | --- | --- |
   | 当前版本所有必选断言通过且无强制审查阻断 | `Accepted` | 版本变动时旧证据留作历史，新候选须验收 |
   | 可复现断言失败或可由 Worker 修正的审查发现 | `NeedsRepair` | 以新的修复代数发起 Run，重新走 `Submitted → Verifying` |
   | `Unverified`，存在明确、在当前授权与预算内可补齐的项目证据或可修复的验证缺口 | `NeedsRepair` | 提供缺口和修复范围，补齐后由验证者重新运行 |
   | `Unverified`，所需环境、外部服务、授权、预算或可信独立验证者不可获得，或者超时重试耗尽 | `Blocked` | 记录外部前提或预算决策，前提恢复后再验证 |
   | `Unverified`，无有效契约、缺少必要的人类决策，或者规格与测试冲突 | `Blocked` | 新意图修订或人工澄清后冻结新契约，再验证 |

   必选断言缺失、跳过、取消、超时、仅有自报、仅有摘要哈希、旧版本证据都无法产生 `Passed`。可修复与外部阻塞同时存在时先投影 `Blocked`，随证据保留待修项。旧 `Rejected` 保留历史语义。迁移投影须依据已保存失败原因决定下一步，原因缺失时保持阻塞待复核。

3. 每份证据绑定 Protocol v3 `AcceptanceKey` 及相应的当前域修订。`head` 承载 Git HEAD 锚点，`artifact_digest` 覆盖准确受检制品及相关的 dirty 内容，包括影响构建或验收的未跟踪输入，`env` 固定工具链、依赖及验证环境指纹。`base`、`criteria_version` / `criteria_hash`、`test_source_hash`、`hash_scheme`、`policy_version`、`work_uid`、`run_id`、`submission_seq`、`epoch`、`runner_id` 及适用的 `verifier_id` 一并比对。验证结束后须重新查当前候选，提交时由 `expected_revision`、`expected_owner_epoch`、`acceptance_key` 和幂等键共同围住并发写入。过期证据、旧 attempt 或重复投递均不得覆盖现有决定。[v3 写入契约](../../../crates/kiana-session-core/src/work_protocol/commands.rs)

4. 并行 Worker 通过各自 Worktree 的结果只作为整合输入。集成树生成独立组合候选，身份绑定 Work、按计划固定顺序排列的 component revisions、合并树、基线、意图和规格锚点。组合版本使用独立验证请求、精确制品与 `AcceptanceKey`。合并无文本冲突仍须重验，合并排列、集成树、基线或验证环境变化均需重新绑定。失败回执与晚到成分回执保留在各自历史中。父 Work 不从已通过的子 Work、自动合并、无人值守模式或人工接收继承 `Accepted`。[组合裁决](../../../crates/kiana-evals/src/work_d3/composite.rs) · [Sub-PM 组合检查](../../../crates/kiana-evals/src/work_pm_v2/sub_pm.rs)

5. 人工特批是显式接收风险的独立审计动作。仅当本地政策允许、经认证的用户有权接收当前交付、当前结果为可特批的 `Unverified` 且已展示原因和未完成断言时，允许在 `AcceptanceAcceptUnverified` 携带 `confirm: true`、非空理由、准确 `AcceptanceKey` 和当前 CAS。特批投影 `UserAcceptedUnverified`，在 UI、导出和指标中按未验证交付记账。审计包含 decision ID、操作者与授权来源、时间、Work/Run、精确候选与 key、未验证或跳过清单、理由、证据指针及适用政策，随同 Owner 提交持久化。机器硬失败、规格冲突、企业强制门禁、安全红线及过期版本不允许使用本例外。撤销以追加决定记录，新版本不给旧特批续期。[人工确认账本](../../../crates/kiana-evals/src/work_d3/profiles.rs) · [ADR-W14](ADR-W14.md)

## 备选方案与权衡

- 将所有 `Unverified` 保持在 `Submitted` 能保留旧兼容行为，但提交后长期无法解释需要派修还是等待外部依赖。采用按恢复前提分类，审计同时保留原验收结论。
- 逐个 Worker 通过后直接验收能节省时间，无法覆盖跨分支契约、配置或构建交互。采用组合版本重验，允许复用仍有效的制品作为线索。
- 将人工接收写成 `Accepted` 便于用一个终态查询，会破坏机器通过率证据。沿用 `UserAcceptedUnverified` 独立语义，并让撤销和新意图可以追溯。

## 代码落位与不变量

| 现有落位 | 实施职责 |
| --- | --- |
| `kiana-session::agent_session::work_api` 的 `AgentSession::verify_work`、`force_accept_work` 和 `subagent::verify::WorkVerdict` | 现有执行与审计基线。严格流程复用证据校验，并由 Owner 持久化 `NeedsRepair` / `Blocked` 分类和理由。旧 `force_accept_work` 的兼容入口也须走同一授权校验。 |
| `kiana-session::work_d0::verification::evaluate_acceptance_transition`、`work_d3::composite::CompositeAcceptanceEngine`、`work_d3::profiles::ManualConfirmationLedger` | 分别承接裁决写入来源、组合候选 CAS 与人工接收审计。`verification::critic::ModelCritic` 产出审查材料，验证成功仍需独立机器证据。 |
| `kiana-session-core::work_protocol::{commands, partitions}`、`kiana-server::v3_control::live_adapter` | `check_acceptance_key`、`AcceptanceSnapshot`、`LiveAdapter` 的验收命令分派复用同一 Owner。线格式保存读兼容，透出实际原因与证据位置。CLI、RPC、桌面和云投影均以同一结果为准。 |

[旧验证入口](../../../crates/kiana-session/src/agent_session/work_api.rs) · [独立审查](../../../crates/kiana-session/src/verification/critic.rs) · [v3 Live 适配器](../../../crates/kiana-server/src/v3_control/live_adapter.rs) · [Work 编排 ADR](work-orchestration.md) · [耐久层 ADR](durable.md)

## 兼容性与回滚

- 先在只读投影生成严格分类，核对旧 `Rejected`、`Submitted`、`AllowUnverified` 与历史特批的显示和统计，再启用新版写入。旧宿主明确选用的 `AllowUnverified` 仅用于兼容执行回执，导入时没有可重验证据的历史记录保持未验证。
- 回滚严格投影时保留验证记录、组合候选身份、命令幂等结果与审计事件。旧客户端缺少新状态能力时，通过已有等待或阻塞视图和结构化原因展示，无法安全映射的操作保持只读。机器通过门和当前版本检查始终生效。

## 可执行验证门禁

当前仓库回归入口，分别检查旧会话验收、裁决写权、组合候选和协议 CAS。

```bash
cargo test -p kiana-session --tests -- verify_gate::
cargo test -p kiana-session --tests -- work_d0_verification::
cargo test -p kiana-evals --tests -- work_d3_incumbent_composite::
cargo test -p kiana-session-core --tests -- work_protocol_contract::
cargo test -p kiana-server --tests -- protocol_v3_leases_and_cas::
```

发布 `WORK-01` / `VER-01` 须在真实 CLI/Protocol v3 和独立验证进程上，以三个隔离 Worktree 构造各自通过、无冲突合并后断言失败的组合，提交通过的修复组合并重验。另走缺环境、主动跳过、证据补齐、晚到旧回执、CAS 冲突、同键重试、合规特批与政策拒绝场景。逐次检查 `work.command` 响应、`acceptance` 读视图和持久化事件，断言仅当前组合机器证据全绿可到 `Accepted`，修复与外部阻塞投影和表格一致，特批与撤销有完整审计。发布证据保留实际命令、退出码、环境和脱敏记录指针。本切片验收为文档检查，这组产品门禁为 `UNVERIFIED`。
