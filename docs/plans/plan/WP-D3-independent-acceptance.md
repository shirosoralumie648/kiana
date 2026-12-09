# WP-D3 独立验收与 Incumbent 保护

> 阶段：B-Core。工时：WP 总估算 25–35d（路线图）；S1–S6 实施小计 18–25d，余量覆盖独立样本校准和收口。
> 前置：D0 裁决契约、D1 候选与证据、D2 编译和版本戳；D4 提供本地权限边界的集成负测。
> 上游：[ROADMAP.md](../ROADMAP.md) §3、§7、§10；[00-DYNAMIC-AMENDMENT.md](../design/work-design/00-DYNAMIC-AMENDMENT.md)；[work-dynamic-architecture-survey.md](../../research/work-dynamic-architecture-survey.md) §1、§2、§4、§5。
> 执行边界：遵循 [CLAUDE.md](../../../CLAUDE.md)。落盘、模型请求和协议 JSON 经 `kiana-json` 编码；会话保持单线程 `LocalSet`；显式传递 `CancellationToken`；禁止用 `cargo fmt` 写文件，仅可 `--check`。

## 目标与明确不做

采用 ImpossibleBench 的只读测试保护，独立冻结规格、候选、测试及环境。
按 PDR 保留跨波次最佳的已验证 Incumbent，建立任务、组合和分叉验收 golden。
提供非编码 profile 与显式人工确认的独立状态投影。

- 执行 Run 只提交候选。Judge 仅可排序或提候选，无法裁决或删除通过产物。
- 不把测试修改、成功宣告、退出码或用户强制认可提升为独立通过。
- 不用修改测试修复 `SpecTestConflict`；留证据并退出，请用户裁决后另起 revision。
- 模块 24/25/28/29 移至 D7；组合范围限一个 Work，不建跨 Work 锁与合并。
- SkillGen 是 D3 后可选离线环节；D5 独立重启及团队扩展不进入本 WP 验收。

## 现有代码对接点

| 调研 §4.1 已核对路径 | 接入 |
|---|---|
| `crates/kiana-session/src/agent_session/work_api.rs` | `verify_work` 复用冻结标准与证据核对；在 store 堵住布尔 `finish_work_verification` 直升路径；`force_accept_work` 单独留痕。 |
| `crates/kiana-session/src/subagent/work_store.rs` | `WorkChange` 持久化 verdict、候选 revision 和 lifecycle；`WorkOp::Finish` 只提交 run terminal。 |
| `crates/kiana-session/src/agent_session/work_lifecycle.rs` | `finish_work_outcome` 交接候选，沿现有隔离及取消链。 |
| `crates/kiana-session/src/durable_store.rs` / `crates/kiana-durable/src/lib.rs` | `Tx::doc`、`SessionChange` 与原子批次保障裁决、指针与 journal 原子更新。 |
| `crates/kiana-evals/src/native.rs` / `crates/kiana-evals/src/harness.rs` | 复用调研 §5 的 sandbox 和真实会话 fixtures，接独立 oracle。 |

## 核心 Rust 契约

```rust
struct VerificationRequest {
    work: WorkUid,
    candidate: CandidateRevision,
    artifacts: ArtifactManifestDigest,
    spec: FrozenSpecDigest,
    intent: IntentRevision,
    base: WorkspaceDigest,
    suite: TestManifestDigest,
    profile: VerifierProfileDigest,
    environment: EnvironmentDigest,
}
struct VerificationReceipt {
    request: VerificationRequestDigest,
    suite_ran: Option<SuiteRunEvidence>,
    outcome: VerificationOutcome,
    evidence: EvidenceRef,
}
struct Incumbent {
    candidate: CandidateRevision,
    receipt: ReceiptId,
    score: VerifiedScore,
    bytes: ArtifactManifestDigest,
}
enum AcceptanceProjection {
    Accepted { receipt: ReceiptId },
    Rejected { receipt: ReceiptId },
    Unverified { reason: VerificationGap },
    SpecTestConflict { receipt: ReceiptId },
    UserAcceptedUnverified { decision: DecisionId },
}
trait IndependentVerifier {
    async fn verify(&self, req: VerificationRequest, cancel: &CancellationToken)
        -> Result<VerificationReceipt, VerifierError>;
}
fn apply_verdict(writer: &mut dyn WorkWriter, record: ValidatedVerdict)
    -> Result<CommitReceipt, CommitError>;
```

verifier 创建结构化裁决与见证，宿主验证 provenance 后提交。
候选内容变化、规格修订、合并或 profile 变化均要求重新绑定 receipt。

## 验收执行与冲突退出

1. 冻结规格、候选 artifact 清单、基线树、测试及 harness 清单、命令和 verifier 环境指纹。
2. 在独立干净工作区从冻结产物物化候选，拒绝路径逃逸、符号链接绕过和未声明输入。
3. 由独立宿主装入只读受保护测试、配置和评分脚本；执行身份无权修改，隔离候选可写临时区。
4. 运行前后复算测试与候选指纹。禁止候选影射测试路径、替换执行器、注入测试或评分器配置。
5. 宿主记录 `SUITE_RAN`、可信命令及检查 ID、退出/取消分类、日志和 provenance。
6. 已声明测试真实运行且结果满足冻结 oracle 才产生 Passed；空测试、缺见证或基础设施失败归 Unverifiable。
7. 权威测试失败且规格一致为 Failed；仅冻结条款与测试行为冲突可进入独立最小复现。
8. 冲突证据引用条款 ID、测试 ID、冻结版本、期望与观察行为及复现日志。
9. 冲突成立提交 `SpecTestConflict`，停止自动重试和验收，等待用户对规格/测试作新确认。
10. 应用裁决 CAS 核对当前 Work、候选、intent、基线及 verifier profile。漂移保留证据并拒绝应用。
11. 分开投影 `run_terminal`、`receipt`、`verdict`、`lifecycle`。批准与运行完成均不携带验收写权限。

### 裁决判定表

| 已验证的输入与结果 | 裁决 | 生命周期 |
|---|---|---|
| 冻结清单一致、套件完整运行、oracle 通过 | Passed | 当前候选 CAS 为 Accepted |
| 冻结清单一致、oracle 给出有效反例 | Failed | 当前候选 CAS 为 Rejected |
| 环境失败、套件缺失、运行见证不完整 | Unverifiable | 保持未验收 |
| 独立复现确认冻结条款与测试互斥 | SpecTestConflict | 显式退出等待用户裁决 |
| 裁决产生后候选或规格漂移 | 保存旧裁决 | 当前候选状态不变 |

测试完整性校验失败须保存差异见证，单独计入验收防护指标。
由宿主核对测试清单中的必跑检查 ID，防止测试命令成功但实际发现零用例。

## PDR 与组合验收

- 第一波在隔离区运行，持久化 rollout 摘要、artifact ID、receipt 和已核验评分。
- 先保留已通过产物及其证据，再启动第二波；提前为独立核验留预算。
- Judge 只能读受控证据和建议排序；其拒绝、排名或生成内容都不能移除 Incumbent。
- 挑战者需经同标准的独立 Passed，以预冻结的 scorer 和稳定 tie-break 择优。
- 替换以 incumbent revision CAS 提交；旧产物与 receipt 继续可追溯。第二波失败、取消、崩溃或耗尽均维持旧指针。
- 规格或基线漂移时保留原 Incumbent 和历史裁决；新 revision 只有重新验收才能复用其 Accepted 资格。
- 单 Work 内组合候选绑定有序成分、基线和合并树 digest；组件各自通过不足以证明组合通过。
- 对 composite revision 独立运行测试；分叉及冲突保存双方产物并单独投影；工作区漂移 CAS 拒绝旧结果。

## 非编码 profile 与可选后置管线

| Profile | 冻结 oracle | 无独立证据时 |
|---|---|---|
| 结构化交付 | schema、字段约束、来源引用及值的独立核验 | Unverified 并提示缺项。 |
| 人工确认 | 保存操作者、候选 digest、决定及时间 | 显式确认投影 `UserAcceptedUnverified`。 |

人工确认在 API、TUI、统计及导出中保持独立标签，永不计入 Accepted、独立通过率或 pass^k。
涉及人工撤回、候选替换或分叉时，历史收据保留在原 revision。

D3 后可选 SkillGen 离线对比同类成功与失败轨迹，生成未激活技能候选。
在等预算 fixtures 上配对重放，记录 repairs、regressions 及失败；以独立 holdout 验证净收益。
记录模型、评估器和 schema hash；显式版本化挂载及回退。
技能正文按需读，脚本走授权入口，当前 Work 不自动注入候选。

## 任务切片

| 切片 | 工时 | 落地 | 前置 | 验收 |
|---|---|---|---|---|
| S1 | 3–4d | 冻结清单与独立干净工作区 | D0、D1 | AC01 |
| S2 | 3–4d | 只读测试、运行见证、冲突退出 | S1 | AC02、AC03 |
| S3 | 4–6d | 裁决 CAS、PDR Incumbent 与重启 | S1、S2 | AC04 |
| S4 | 2–3d | 非编码 profile 与人工投影 | S2 | AC05 |
| S5 | 3–4d | composite / diverged 独立验收 | S3 | AC06 |
| S6 | 3–4d | golden、缺陷注入、门 B 证据 | S1–S5 | AC07 |

## 验收条件与命令

- **AC01** 工作区、环境与候选可从 digest 重建；主工作区无污染；请求取消不提交 Passed。
- **AC02** 修改测试、替换 harness、跳过套件、伪造见证均无法 Accepted；正确候选可真实通过。
- **AC03** 可独立复现的冲突产出证据并显式退出，旧规格下自动重试及 Accepted 次数均为零。
- **AC04** Judge 丢弃已通过 Incumbent 的提议无效；第二波失败/中断/崩溃指针稳定，合格替换以 CAS 生效。
- **AC05** 非编码独立 oracle 可通过；缺 oracle 的人工确认保持 `UserAcceptedUnverified`，所有投影同义。
- **AC06** task、composite、diverged golden 各绑定版本；组合失败或基线漂移不可沿用组件 Passed。
- **AC07** 用独立 oracle 盲标 seeded defect / correct patch，逐类报告 false accept / false reject，按 holdout 前冻结门槛通过。

实施时登记对应前缀并复跑 D1 E2E-07。保存冻结清单、三个 golden 和冲突复现结果。

```bash
cargo nextest run -p kiana-session -p kiana-durable -E 'test(work_d3_)'
cargo nextest run -p kiana-evals -E 'test(work_d3_)'
cargo nextest run -p kiana-coding-agent --test product_e2e -E 'test(work_d3_)'
```

门 B 记录命中夹具数、独立裁决与带分母的两类错误率。可选技能验证不计入完成条件。
