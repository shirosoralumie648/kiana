# 22 对照评测、硬门禁与能力台账（Eval & Gates）

> 模块 id：`eval-and-gates`。本模块回答一个问题：**凭什么说 Work 模式"真的可用"**。答案不是文档、不是 TUI 里多了一个入口、也不是历史回归总数，而是一条可复算的证据链：本地确定性不变量测试 → 同模型同快照的三臂对照 → 独立状态验收指标 → 真实入口 E2E → 硬门禁 → 能力台账。
>
> 三个产物：`EvalReport`（对照评测结果，绑定运行身份）、`GateRecord`（门禁记录，绑定代码树与栈输入）、`CapabilityLedger`（规格→实现→入口→测试→证据的追溯链）。三者都只追加、可复算、可过期；任何一环缺失，结论只能是 `UNVERIFIED`。

## 职责与边界

| 负责 | 不负责 |
|---|---|
| 定义并执行"本地确定性测试"层：切换隔离、旧证据不能验收新版本、无关改动不触发重查、迟到结果不覆盖、压缩后两个请求仍 scoped | 运行时执行、调度、会话持久化（属 `worker-runtime`、`work-scheduler`、`work-ledger`） |
| 定义并执行三臂对照：单 Agent / PM+单 Worker / PM+按需并行；同模型、同仓库快照、同验收；运行身份与臂定义先冻结后运行 | 模型能力研究、训练、prompt 调参、温度搜索 |
| 产出指标：独立验收通过率、误判完成率、返工率、全链路 token、端到端耗时、人工介入、记忆致错、上下文污染、恢复正确性；`pass^k`、配对/聚类置信区间、失败归因 | 单个 Work 的运行期验收（属 `acceptance-gate`：它写 `Accepted/Rejected/Unverified`） |
| 真实入口 E2E（真实二进制 + CLI/TUI/RPC）与硬门禁 G0–G4；`gate-record/v2` 的结构、校验、阻断、过期 | 用历史回归总数代替入口证据（本模块明确禁止，见下） |
| 能力台账：为每个能力维护可执行追溯链；证据过期自动降级；禁止拿旧 commit 的报告充抵当前 HEAD | 修复缺陷、改产品行为、决定是否发布（发布决策由人/发布流程做，本模块只给出可复算的证据与阻断） |

四条边界规则：

1. **本模块永不写 Work 的 `Accepted`。** Work 是否被接受由 `acceptance-gate` 在运行期决定；本模块只评测"那个 gate 是否可信"（元评测），以及"整个 Work 模式是否可用"。两者混淆会让评测代码获得产品裁决权，违反 SPEC §6 的独立性要求 [8]。
2. **被评测物是一个版本化的栈**，不是一次提交：二进制/crate 树 + 模型身份与参数 + 系统 prompt + profile + 上下文策略版本 + 工具 schema + 权限模式 + harness 版本 + 任务集。任何一项变化都必须使旧证据失效（D2）。
3. **验收只认状态 oracle**：受控测试、文件系统状态、协议状态、账本状态。Agent 自述"完成"只作为 `agent_declared` 记录，不作为通过依据（D4）。
4. **评测代码与产品代码同仓但隔离**：仓库内不允许任何产品 crate 依赖 `kiana-evals`；评测通过公开 API、真实二进制与外部进程观察产品，不向产品注入评测专用分支 [11]。

### 与 `acceptance-gate` 的分界

| | `acceptance-gate` | 本模块 `eval-and-gates` |
|---|---|---|
| 作用对象 | 一个 Work 的一次提交 | 一个版本化栈 / 一次发布 / 一个能力声明 |
| 输入 | `AcceptanceRequest { artifact_refs, criteria, test_provenance, base_fingerprint }` [16] | `EvalPlan`（臂、任务集、k、MDE）+ 产品入口 |
| 输出 | `Accepted/Rejected/Unverified`，写进 Work 账本 | `EvalReport` + `GateRecord` + `CapabilityLedger`；不改 Work 状态 |
| 失败时 | 该 Work 不通过，可返工 | 阻断合并/发布/能力声明；给出归因与复现 run id |
| 独立性 | 生产验收结论 | 验证前者本身是否按版本绑定、是否自签、是否能被绕过 |

一句话：`acceptance-gate` 决定"这件事做完没有"，本模块决定"这个产品/这个版本/这个能力声明是否已被证明"。两者都用"独立 oracle"，但作用域不同。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

| # | 想法 | 来源 | 在本模块的落点 |
|---|---|---|---|
| U1 | "不能把 Work 写进文档、挂到 TUI 或有一个入口，就等同于 Work 已经能用" | **用户明确**（总览行 19）[1] | 能力台账要求"入口 + E2E 用例 + 证据"三者齐全；文档与入口只是台账的一列 |
| U2 | "先用本地确定性测试验证切换隔离、旧证据不能验收新版本、无关修改不触发重查；再测真实任务的独立验收率、误判完成率、全链路 token 和耗时" | **用户方向（§6 建议）**（行 63）[1] | 两层验证顺序写死：P1 确定性层不过，不启动真实模型评测（D11/D3） |
| U3 | 同一个 DeepSeek、相同仓库快照、相同验收，比较"单 Agent""PM + 单 Worker""PM + 按需并行" | **用户方向（§6 建议）**（行 63）[1] | `ArmDefinition` 三臂 + O0 计算量匹配臂；运行身份与验收协议哈希（D1/D2） |
| U4 | "不是统计 PM 的上下文短了多少就判胜" | **用户方向（§6 建议）**（行 63）[1] | 主指标是独立验收通过率；token 只是成本轴与 Pareto 的一维（D6） |
| U5 | "若只有检索性能改善而工作连续性和验收没有改善，就不算证明 Work-Centric 的价值" | **用户方向（§6 建议）**（行 63）[1] | 预注册判胜条件：主对比不显著即"未证明"，不允许换指标讲故事（D7） |
| U6 | "提交不等于接受；测试要绑定实际受检的产物、运行身份与环境；旧 Run 晚到可以作为历史保存，不覆盖当前状态" | **历史规格（§4，非用户原话）**（行 50）[1] | `AcceptanceOutcome` 绑定 artifact digest/criteria hash/revision；迟到结果只进历史（D4） |
| U7 | "不能用历史回归总数替代这些真实入口证据" | **历史规格/工程建议（§4）**（行 51）[1] | 能力台账禁止用旧 commit 的 PASS 充抵；证据绑 identity，过期自动 Stale（D10） |
| U8 | "哪些任务应该交给一个 Worker，哪些可并行，何时才值得开 Sub-PM？没有依据要求固定规模" | **用户待验证问题（§5）**（行 57）[1] | 组织轴 O1/O2 作为被测变量，不作为默认结论；O2 未实现时标 `UNVERIFIED` 而不是跳过（D1/D12） |
| U9 | "旧规格与实际入口是否已接通？已归档的是历史对话，没有重跑现有版本，不能从历史报告推出现在的可用性" | **用户待验证问题（§5）**（行 59）[1] | 台账的 `EntryVerified` 必须来自当前 HEAD 的可执行证据；历史报告只进归档 |
| U10 | 事实要带版本，未提交内容、新文件、配置、环境也参与核对 | **工程建议（§4）**（行 49）[1] | 运行身份包含 worktree 脏覆盖与 env 白名单摘要；上下文污染指标用 canary 验证（D2/D6） |
| U11 | Worker 回执 = 结论 + 证据定位 + 适用版本 + 未知项 | **综合整理（§3，未拍板）**（行 42）[1] | 评测记录 `EvidenceRef` 与 `artifact_digest`；"未知"要显式计数，不能被平均掉 |
| N1 | 把上下文策略与组织方式拆成两条轴（C0/C1/C2 × O0/O0m/O1/O2），并报告交互项 | **调研新增**（内部文档混淆的修正，[5]） | D1 |
| N2 | 运行身份用全栈哈希（model/prompt/profile/context policy/tool schema），而不只是 commit/tree | **调研新增**（inspect_ai `task_identifier` 的扩展，[17]） | D2 |
| N3 | `pass^k` 与 `pass@k` 分离；Error/Invalid 不冒充完成；不足 k 次给 `UNVERIFIED` | **调研新增**（[18][21]，对照 Kiana 现状 [10]） | D3 |
| N4 | 隐藏测试、`SUITE_RAN` 正向证据、任务准入（no-op 必失败 / gold 必通过）、测试来源与变异充分性 | **调研新增**（[19][20]） | D4/D5 |
| N5 | 误判完成率操作化为 `agent_declared` 与 `state_verified` 的差集 | **调研新增** | D6 |
| N6 | 失败归因 = 受控重跑/消融 + 分类法；LLM 事后解释只做候选 | **调研新增**（[26]） | D8 |
| N7 | 能力台账 = 不可变证据 + 可移动的 accepted 别名（in-toto 供应链类比） | **调研新增**（[31]） | D10 |
| N8 | 门禁记录带栈输入、范围、过期与失效链；CI 只能证明它实际跑过的东西 | **调研新增**（[3][12][15]） | D9 |
| N9 | 组合矩阵：gate-critical 组合全覆盖，其余哈希采样并上报覆盖空洞 | **调研新增**（矩阵式评测思想；HELM 类细节未核实，见附录） | D12 |
| N10 | 发布门禁：offline gate → shadow（只读）→ canary（按 Work 分桶）→ kill switch | **工程建议**（本项目发布流程） | D13 |
| N11 | flake 政策：确认重跑、quarantine、waiver 到期；禁止"重试到绿" | **调研新增**（[4] 的 2 个 flaky 先例） | D14 |
| N12 | 自证禁令：作者不能签自己的 PASS；LLM judge 只做预筛 | **调研新增**（[29][30]） | D15 |

**不属于本模块的用户想法**：总览 §2 第 6 条"另有一条实践线"（Codex 找问题、Claude Code 搭 workflow、Git 隔离）被明确标注为"不是你已经定下的 Kiana 自带功能"[1]；本模块不把它写成产品需求，只在验证方法上借鉴"独立 worktree + 串行集成"。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目/机制 | 具体做法（locator） | 可借鉴 | 不适用之处 |
|---|---|---|---|
| SWE-bench harness | 评测在 patch 后注入测试，按 `FAIL_TO_PASS`/`PASS_TO_PASS` 判定；`SUITE_RAN` 正则要求"测试确实执行了"的正向证据（如 `Executed [1-9]... of ...`、`TOTAL: [1-9]...`）[19] | 独立 oracle、隐藏测试、把"没跑测试"与"测试通过"分开 | 单仓 Python issue 修复；公开集有污染与过拟合风险，不能直接当日常 Work 证据 |
| inspect_ai task identifier | `TASK_IDENTIFIER_VERSION = 3`；`task_identifier = {task_file}@{task_name}#{args_hash}/{model}/{additional_hash}`，additional hash 覆盖 solver plan、generate config、model args、model roles、task version、execution limits [17] | 运行身份必须是内容哈希且包含生成参数；同 suite 可区分不同配置 | 不含 system prompt、profile、上下文策略版本、工具 schema；单进程 eval 框架没有 Work/门禁概念 |
| inspect_ai pass_k reducer | `pass_k` = `C(correct,k)/C(total,k)`；`total < k` 时返回 NaN 而非 0/1 [18] | 可靠性口径；样本不足给"不可计算" | 只解决统计，不解决任务准入与验收独立性 |
| τ-bench | 用 `pass^k` 衡量同一任务 k 次全部成功 [21] | 与用户"可靠性"目标一致；比 pass@k 更抗"碰运气" | 客服域工具任务；k 大时成本急剧上升 |
| AppWorld evaluator | 用 `no_op_fail` / `no_op_pass` 标签筛任务：空操作也必须失败、gold 必须通过 [20] | 任务准入与 suite 自检，防止"坏任务"污染结论 | 交互式应用环境，不是 coding；标签需要人工/生成器维护 |
| AgentRewind / MettleBench | 把崩溃恢复当作一等指标；报告恢复正确性 8.0%→30.0%（仅 GPT-5.4 + mini-SWE-agent）[27] | 恢复正确性单列；故障注入点可枚举 | 数字绑定特定模型/agent，不能外推到 Kiana；其任务来自 5 个 benchmark |
| MAST | 1600+ traces、7 框架、14 种失败模式、3 大类；150 条标注 κ=0.88 [26] | 失败归因的分类法与双人标注一致性检查 | 事后分类法不是因果证明；不能作为门禁通过依据 |
| in-toto | 供应链元数据由各步骤签名，委托人按布局验证每一步的产物与命令 [31] | 证据链"每一步都可验证"；台账的不可变追加 | Kiana 首期没有签名身份与多委托人基础设施；只能先做哈希链 + 受控 CI 身份 |
| Kiana GATE-CONTRACT（自有基线） | PASS/FAIL/UNVERIFIED/BLOCKED；G0–G4；`gate-record/v1`；checker 校验 commit/tree/evidence sha/reviewer 独立性；`certification.kind=ci` 才算认证 [3][12] | 状态机、阻断派生、append-only、作者不能自签 | 只绑 commit/tree，不绑模型/prompt/上下文策略/工具 schema；checker 不检查命令覆盖范围（D9） |

## 研究证据（支持 / 反面，分开列）

### 支持

- **S1 架构收益高度依赖任务与配置。** "Towards a Science of Scaling Agent Systems"（arXiv:2512.08296v3）在 260 个配置、6 个 benchmark、3 个 LLM family、5 种架构上报告 +80.8% 到 −70.0% 的跨度，R²=0.373（调整后 0.413）[22]。推论：必须做三臂消融并控制模型/任务；单点结果不能证明 Work 组织有效。
- **S2 多 Agent 的 token 代价是数量级的。** Anthropic 多 Agent 研究系统内部评测提升 90.2%，但约 15x chat token（单 agent 约 4x），且编码类并行收益少 [24]。推论：编码场景必须把全链路 token 计入，不能只报主 Agent 输入。
- **S3 上下文压缩本身会改变结果。** "The Complexity Trap"（arXiv:2508.21433）报告掩码式上下文管理把成本约减半，solve rate 持平或略高；hybrid 方案 −7%/−11% [23]。推论：上下文策略必须作为独立轴控制，否则会把压缩收益误记为 Work 组织收益。
- **S4 恢复是可测且是主要失败源。** AgentRewind 报告恢复正确性 8.0%→30.0% [27]。推论：恢复正确性必须进入指标与 E2E 故障注入。
- **S5 多 Agent 失败需要结构化归因。** MAST 的 14 类失败模式与 κ=0.88 的标注一致性说明：归因可以做得可审计，但需要分类法与人工抽检 [26]。
- **S6 模型自评不可靠。** Huang et al. 表明 LLM 在推理任务上不能可靠地自我纠错 [29]。推论：自评/自签不能作为 PASS 路径。
- **S7 LLM judge 有位置与冗长偏差。** Zheng et al. 在 MT-Bench/Chatbot Arena 上报告了位置偏差与冗长偏差 [30]。推论：高利害验收必须用执行/状态 oracle；judge 只能预筛。
- **S8 过期观察是真实的失效模式。** Concord（arXiv:2610.05281v1）报告文件改变后工具观察需要更新，受控实验中 40/40 恢复计数 [28]。推论："旧证据不能验收新版本"不是想象出来的问题，必须进确定性测试。
- **S9 过期检索会伤害决策。** "When Retrieval Hurts"（arXiv:2605.14478）[32]。推论：记忆致错应作为独立指标，而不是并入总通过率。
- **S10 记录来源比记录内容更关键。** Kiana 自己的 G0 是 13769 passed / 0 failed / 394 skipped / 2 flaky，但因 `certification.kind=local` 只能算 `UNVERIFIED` [4][13]。推论：门禁必须校验"谁在什么范围用什么命令产生的记录"，而不只是数字。

### 反面

- **C1 多 Agent 可能因上下文碎片化而更差。** Cognition "Don't Build Multi-Agents" 指出 context fragmentation 与冲突的隐含决策 [25]。推论：三臂对照必须允许"O1 不优于 O0"的结论，不能预设 Work 组织必胜。
- **C2 协调开销可以吞掉收益。** Scaling Agent Systems 的最差配置 −70.0% [22]。推论：O2 并行臂需要 token 匹配与关键路径度量，否则"并行"只是把成本藏起来。
- **C3 90.2% 不是编码证据。** Anthropic 的数字来自内部研究任务，且为厂商自报 [24]。推论：不能拿它作为 Kiana 编码 Work 的上界或目标。
- **C4 pass^k 的样本需求远高于 pass@k。** τ-bench 的 pass^k 需要同一任务 k 次全部成功 [21]；k=3 已让样本量翻三倍，gate 用 k=5–8 更贵。推论：必须预注册 k 与 MDE，否则跑不起。
- **C5 公开 benchmark 会污染。** SWE-bench 类公开集存在训练数据泄漏与过拟合风险 [19]（机制层面可确认：公开 patch 与测试可见）。推论：公开分数只做 sanity，主结论必须来自私有 held-out。
- **C6 摘要不能替代证据。** Complexity Trap 的结论支持"减少旧工具噪声"，但不能推出"只给摘要、隐藏最新失败会更好"（总览行 70 的同一条限制）[1][23]。推论：验收必须看原始产物/测试，不接受 PM 摘要作为通过依据。
- **C7 归因本身不可靠。** MAST 的 κ=0.88 是在受控标注下的结果；自动归因没有同等保证 [26]。推论：自动归因只做候选，人工抽检后才进报告。
- **C8 `pass_k` 在样本不足时是 NaN，不是 0/1。** inspect_ai reducer 的设计明确拒绝在 `total < k` 时给数 [18]。推论：Kiana 当前"零 trial 报 100% 格式正确"是反模式，必须改成 `UNVERIFIED`（D3）。
- **C9 全栈评测成本是乘性的。** 15x token（多 Agent）× 3 arms × k trials × 任务数 [24][21]。推论：没有分层抽样与 gate-critical 覆盖策略，评测本身不可持续（D12）。
- **C10 内部文档也可能误导。** `BASELINE-EVALUATION.md` §2 的 B1/B2/B3 是上下文轴（线性/线性+压缩/Work-Centric），§7 的 2×2 又把 B1/B2 用作 Work 隔离；且 §4 提到的 `crates/kiana-session/tests/product_effectiveness.rs` 与 `fixtures/effectiveness/` 在仓库中不存在 [5]。推论：设计文档不能当证据；本模块必须先把轴的命名与 harness 落地，再谈跑数。

### 内部证据（现状即反面证据）

- **E1 运行身份不完整。** `SuiteSpec::fingerprint` 只哈希 suite 名、task id、meta、task 根下全部文件与 4 个价格字段；不含模型 id/参数、prompt、profile、上下文策略、工具 schema、harness 版本 [10]。
- **E2 trial 语义错误。** `TrialStatus::is_complete` 把 `Error` 当完成；`pass_at_k` 是"前 k 次至少一次通过"；`all_passed` 是每任务"任一次通过"；`attempts == 0` 时 `well_formed_percent = 100.0`；`pass_at_1` 分母用 `completed.len().max(1)` [10]。
- **E3 缓存会跨配置复用。** fingerprint 命中即复用既有结果，且 `results.model` 被写成 `mock:<suite>` [10]。
- **E4 没有独立验收。** native runner 只看任务自带的 test command；没有隐藏测试、`SUITE_RAN`、测试来源、变异检查、任务准入 [10]。
- **E5 门禁不绑栈输入。** checker 校验 schema/gate/status、commit/tree、evidence sha256、reviewer 独立性、CI 字段，但不校验模型/prompt/profile/上下文策略/工具 schema，也不校验命令覆盖范围 [12]。
- **E6 CI 记录自证。** `gate-check.yml` 的 `verify` job 只跑 `cargo check --workspace --all-targets`、`kiana-permissions`/`kiana-session` 定向测试与 product smoke E2E，然后用静态 JSON 写入 reviewer `{"id":"ci-independent-review","context_id":"ci-github-actions","independent":true,"verdict":"PASS"}` 与 author `ci-author` [15]。reviewer 与 author 由同一个 workflow 注入，"独立"只是字段值。
- **E7 能力声明没有证据链。** `gate-claims.json` 把所有 package 标成 `implemented`，同时承认 "not certified on current HEAD" [14]；这不是台账。
- **E8 真实入口未闭环。** E2E-01..03 完整矩阵、E2E-E（真实 SIGKILL）、真实模型基线均未执行，G4 因此 BLOCKED [4][6]。

## 设计决策（D1, D2...）

### D1. 臂 = 上下文轴 × 组织轴，预注册主对比；禁止把上下文收益记到 Work 组织头上

- **决策**：评测臂定义为二维：上下文轴 `C0`（全量历史、无压缩）/ `C1`（线性历史 + 现有 compaction）/ `C2`（active Work + Context Compiler + Work checkpoint）；组织轴 `O0`（单 Agent）/ `O0m`（单 Agent，但计算量与 token 预算匹配 PM+Worker）/ `O1`（PM + 单 Worker）/ `O2`（PM + 按需并行）。主对比预先注册为 `O1 vs O0m` 在 `C2` 下；次对比 `O2 vs O1`、`C2 vs C1`。任何报告必须同时给出 C×O 交互表；不能只报一条 pipeline 的胜负。`BASELINE-EVALUATION.md` 的 B1/B2/B3 只作为上下文轴的历史命名，不再用于组织臂 [5]。
- **理由**：内部文档已经把两条轴混在一起；若不拆开，"Work 组织有效"与"上下文变短"无法归因。Scaling Agent Systems 的 +80.8% 到 −70.0% 跨度说明配置/任务交互巨大，单臂对比会系统性误导 [22]。
- **依据**：[1] 行 63；[5] §2/§7；[22]；[24][25]。
- **反面证据与应对**：C1/C2 表明多 Agent 可能更差 [24][25]；应对是预注册"允许 O1 输"的判胜规则（D7），并报告交互项，而不是在失败后换指标。上下文轴与组织轴组合会让评测数量翻倍；应对是 gate-critical 组合全覆盖、其余采样（D12）。
- **被否决的备选**：(a) 只跑三条端到端 pipeline（B1/B2/B3）——无法区分上下文与组织，否决；(b) 只比 O0 vs O2——缺 O1，无法判断"按需并行"是否值得，否决；(c) 用 PM 上下文长度作为主对比——用户明确否定 [1] 行 63。

### D2. 运行身份 = 全栈内容哈希；任何栈输入变化使旧证据失效

- **决策**：每次 trial 生成 `RunIdentity`，覆盖：identity schema 版本、二进制/构建产物摘要、模型 `provider + model + snapshot(可选) + 参数`、system prompt 哈希、profile 哈希、`context_policy_version`（当前 `WORK_CONTEXT_POLICY_VERSION = 2` [9]）、工具 schema 摘要、权限模式、harness 版本、suite 摘要、env 白名单摘要；任务级另记 `WorkspaceSnapshot`（commit/tree + 脏覆盖 + 未跟踪文件摘要）。身份用 `kiana-json` 规范化序列化后哈希，保证字节稳定。模型 provider 不提供 snapshot 时，字段标 `snapshot: None` 并把结论标成"模型不可钉住"，不得声称"同模型"。
- **理由**：`inspect_ai` 的 `task_identifier` 已经证明内容哈希 + 生成参数是可行做法，但它不含 prompt/profile/上下文策略/工具 schema [17]；Kiana 的 `SuiteSpec::fingerprint` 更弱，只覆盖 suite 文件与价格 [10]。没有这些字段，"同模型同快照"只是口头承诺。
- **依据**：[17]；[10] 379-398；[9] 26-38；[1] 行 63；[6] §3（可复现性要求记录请求 body hash/账本快照 hash）。
- **反面证据与应对**：哈希过严会让每次小改动都重跑。应对是分层：模型/prompt/profile/上下文策略/工具 schema 变化必须重跑；纯文档/注释变化不进 identity（只进 gate 的 tree 绑定）；结果缓存只在同一 identity 内复用。provider 不提供模型快照是现实风险（R4），应对是显式降级结论强度。
- **被否决的备选**：(a) 只用 git commit/tree——模型与 prompt 不在 git 里，否决；(b) 只记模型名——同 id 不同快照无法区分，否决；(c) 用时间戳做 run id——不可复算，否决。

### D3. Trial 四态；`pass^k` 为主，`pass@k` 仅参考；不足 k 次一律 `UNVERIFIED`

- **决策**：`TrialStatus = Passed | AgentFailed | InfraError | Invalid`。`Passed` 必须来自独立 oracle（D4）；`AgentFailed` 是产品/模型失败；`InfraError` 是评测基础设施失败；`Invalid` 是任务/环境不合法（如 gold 不通过、测试被篡改）。`pass^k` 定义为同一任务 k 次 trial 全部 `Passed` 的比例；`pass@k` 只作为参考列。任务不足 k 个有效 trial、或任一任务缺 trial 时，该层结果返回 `None` 并标 `UNVERIFIED`；禁止用 0 或 100 补。`InfraError`/`Invalid` 不进 pass 分母，但必须单列率。
- **理由**：Kiana 现在把 `Error` 当完成、把 any-pass 当 `pass@k`、零尝试报 100% [10]；这三条都会把失败包装成成功。τ-bench 与 inspect_ai 的语义都要求"k 次全过"，且在样本不足时拒绝给数 [21][18]。
- **依据**：[10] 687-705、862-915；[18] 215-235；[21]；[1] 行 63。
- **反面证据与应对**：pass^k 成本高（C4）；应对是 gate 层 k=3、release-critical k=5，评测层可按任务分层抽样；报告 `None` 与覆盖缺口，不伪造数字。`max_attempts` 默认 2 的重试会与 pass^k 混淆；应对是把"产品内重试"计入同一 trial 的 attempts（并报告），"评测重复"才是独立 trial，两者在 schema 上分开。
- **被否决的备选**：(a) 继续用 pass@k 作主指标——鼓励碰运气与无限重试，否决；(b) 把 Error 当 Failed——会污染产品失败率，否决；(c) 样本不足按 0 计——方向性错误，否决。

### D4. 独立状态验收：隐藏测试 + `SUITE_RAN` + 测试来源 + 任务准入；自评永不通过

- **决策**：验收 oracle 只读状态：测试结果、文件系统、协议状态、账本状态。测试在 agent 交付后注入（隐藏测试），并记录：`suite_ran` 正向证据（至少一个测试确实执行）、`test_provenance`（agent 是否改过测试/CI 配置）、`protected_tests`（受保护测试清单的哈希）、`mutation_killed`（可选：对关键断言做变异，要求测试能杀死）。任务准入要求：no-op 提交必须 FAIL，gold 提交必须 PASS；不满足的任务不得进入 suite。agent 的"完成"声明记为 `agent_declared`，与 `state_verified` 分开存储。
- **理由**：SWE-bench 的 `SUITE_RAN` 与 patch 后注入是成熟做法 [19]；AppWorld 的 no-op/gold 标签说明任务本身需要体检 [20]；Kiana 的 native runner 目前只跑任务自带 test command，agent 可以改测试 [10]。
- **依据**：[19] 24-50；[20] 95-123；[6] §2 E2E-07；[8] §6（受保护测试、检测测试/CI 修改、绑定 workspace revision 与 artifact digest）。
- **反面证据与应对**：隐藏测试有作者偏差；变异检查可能误杀等价实现。应对是隐藏测试只覆盖"行为契约"而非实现细节；变异分数作为信号而非唯一门槛；每条隐藏测试进入前先跑 gold 与 no-op。
- **被否决的备选**：(a) 让 PM/Worker 自评——Huang et al. 支持不可靠 [29]，否决；(b) 只用公开测试——可被 agent 修改，否决；(c) 用 LLM judge 直接判通过——偏差不可控 [30]，否决（仅可预筛，见 D15）。

### D5. 任务集三层；公开 benchmark 只做 sanity，主结论来自私有 held-out

- **决策**：三层任务集：L1 真实日常私有 held-out（多 Work 切换、审批、恢复、压缩），L2 合成 SWE 类（可自动生成失败测试的仓库级任务），L3 故障注入（kill、迟到、脏写、审批中断）。每层带准入记录（no-op/gold 结果、作者、时间、隐藏测试哈希）。公开 benchmark（SWE-bench 等）只进 `sanity/`，在主报告中单列且不参与判胜。私有集只允许 gate runner 读取；评测报告只暴露 task id 与摘要。
- **理由**：公开集有污染风险（C5），而用户的场景是日常多任务而非单仓 issue 修复 [1] 行 19/51。SWE-bench 的 harness 只能借机制，不能借任务 [19]。
- **依据**：[19]；[20]；[1] 行 19、51、63；[6] §2。
- **反面证据与应对**：私有任务少、统计功效低；应对是配对设计 + 每任务多 trial + 分层报告（D7）。任务会漂移；应对是 suite 有 `suite.lock.json` 与 digest，任务修改必须走新 suite 版本。
- **被否决的备选**：(a) 全用 SWE-bench Verified——污染 + 非日常，否决；(b) 全用合成任务——外部效度差，否决；(c) 让模型自己出题——可刷分，否决。

### D6. 指标体系：独立验收率为唯一主指标，成本/安全指标为否决项

- **决策**：`primary = independent_acceptance_rate @ pass^k`。secondary：`false_completion_rate`（agent 声明完成但 state 未通过 / 所有声明完成）、`rework_rate`（每个被接受任务的平均返工轮次）、`tokens`（PM 输入/输出、Worker、verifier、compaction、retry 分项，以及每成功 Work 成本）、`e2e_latency`（p50/p95）、`human_interventions_per_work`、`memory_induced_error`、`context_contamination`（跨 Work 泄漏、过期事实当当前、注入被当系统指令）、`recovery_correctness`、`infra_error_rate`、`invalid_rate`。所有指标按 stratum 报告；token 只做成本轴与 Pareto，不得单独作为胜出依据。
- **理由**：用户明确要独立验收率、误判完成率、全链路 token 与耗时 [1] 行 63；"不是统计 PM 的上下文短了多少就判胜"。Anthropic 的 15x token 说明只报主 Agent 输入会严重低估成本 [24]。
- **依据**：[1] 行 63；[24]；[27]；[32]；[5] §3。
- **反面证据与应对**：多指标会诱发 p-hacking；应对是预注册 primary 与方向，其余标 exploratory，不做"任一指标改善即胜"。`context_contamination` 与基准污染是两件事，报告里分开命名，避免偷换。
- **被否决的备选**：(a) 单一 pass rate——丢失用户要的成本/人工维度，否决；(b) 用 token 节省作为主指标——用户明确否定，否决；(c) 把 false completion 并入 pass——会掩盖最危险的失败，否决。

### D7. 统计协议：配对、聚类 bootstrap、预注册 MDE；不足样本给"未定"而不是"无差异"

- **决策**：同一任务在不同臂之间配对；按 repo/task family 做 cluster bootstrap；运行前冻结 `EvalPlan`（primary contrast、MDE、k、strata、停止规则、任务集 digest）并发布 `plan_hash`；先跑 pilot 3 次估计方差与成本，再定样本量；报告 95% CI 与逐 run 结果；不做 temperature 搜索、不按结果增删任务。结论只有四种：`Improved`、`Degraded`、`Inconclusive`、`Insufficient`。`Inconclusive` 不允许被写成"无差异"；`Insufficient` 不允许被写成"通过"。
- **理由**：内部 baseline 文档已要求"pilot 3 runs、pass^k、报告绑定 commit/tree/harness version"，但没有统计协议 [5] §7；Scaling Agent Systems 的大方差说明单点均值不可靠 [22]。预注册是对抗 p-hacking 的唯一可执行手段。
- **依据**：[5] §7；[22]；[21]；[1] 行 63。
- **反面证据与应对**：CI 太宽导致什么都测不出；应对是只对 primary 做推断、把 MDE 写进计划、按 stratum 抽样，并在报告里明确"本次只能排除大于 X 的效应"。成本限制导致 n 不足；应对是缩小结论范围，而不是放宽显著性。
- **被否决的备选**：(a) 只报均值——无法判断噪声，否决；(b) 跑完再选指标——p-hacking，否决；(c) 用固定 n=30 的行业惯例——没有依据，否决。

### D8. 失败归因 = 受控重跑/消融 + 分类法；LLM 事后解释只做候选

- **决策**：对 regression 与 primary 失败样本做受控重跑：固定 identity，只改一个因素（如禁用 compaction、切回 O0、禁用某条 memory 事实），记录反事实 run id；归因标签用 MAST 式分类（规划、执行、验证、协调、上下文）。LLM 读 trace 生成的解释只作为候选，必须人工抽检 20–30 例并报告一致性；自动归因不得作为 gate 或发布结论的依据。
- **理由**：MAST 证明结构化归因可行，但 κ 是在人工标注下得到的 [26]；LLM judge 有偏差 [30]。用户要的是"失败归因"，不是"失败故事"。
- **依据**：[26]；[30]；[29]；[5] §7。
- **反面证据与应对**：受控重跑成本高且可能不可复现；应对是只在失败样本上做（分层抽样）、固定 identity、记录环境；不可复现的归因标 `Inconclusive`。
- **被否决的备选**：(a) 全靠 LLM 读 trace——不可审计，否决；(b) 只靠人工——不可扩展，否决；(c) 不归因只报数字——无法指导修复，否决。

### D9. `gate-record/v2`：绑定栈输入、范围、过期与失效链；PASS 只来自受控执行器

- **决策**：新增 `kiana.gate-record/v2`，在 v1 基础上增加：`identity_digest`、`arm_digest`（评测门禁用）、`suite_digest`、`stack_inputs { model, system_prompt, profile, context_policy_version, tool_schema, permission_mode, harness }`、`scope`（命令覆盖范围：full-workspace / targeted / e2e / eval）、`evidence[].recompute`（可复核命令与输入）、`expires_at`、`invalidated_by[]`、`log_updates[]`（append-only）。checker 派生 `STALE`（commit/tree/identity 不匹配）、`BLOCKED`（依赖非 PASS）、`EXPIRED`；`PASS` 只允许 `certification.kind=ci` 且 reviewer 与 author 不同上下文；本地记录只能 `UNVERIFIED`。gate 定义里写死"该 gate 必须跑的命令集合"，记录的命令覆盖窄于定义即 FAIL，而不是 PASS。
- **理由**：现 checker 只绑 commit/tree/evidence sha，不绑模型/prompt/上下文策略/工具 schema [12]；`gate-check.yml` 的 verify job 只跑定向测试却写 G0 PASS，reviewer 由同一 workflow 静态注入 [15]；GATE-STATUS 也承认本地 G0 只能是 UNVERIFIED [4]。
- **依据**：[3]；[4]；[12] 1-13、37、100-197；[13]；[14]；[15] 29-77；[8] §10。
- **反面证据与应对**：schema 升级有迁移成本；应对是 v1 记录只读保留、v2 新记录必填、迁移脚本只生成"重算说明"不重写原记录。CI 身份仍可被伪造（本地可写 JSON）；应对是 PASS 记录只由受控 job 生成 + artifact 上传 + 后续加签名（in-toto 类比 [31]）。
- **被否决的备选**：(a) 继续扩展 Python checker 字段——无类型、无测试、跨平台差，否决；(b) 一次性换完整 schema——迁移风险大，否决；(c) 允许本地 PASS 加注——会让"认证"贬值，否决。

### D10. 能力台账：不可变证据 + 可移动 accepted 别名；过期自动降级；禁止历史报告充抵

- **决策**：`CapabilityEntry` 记录：capability id、规格引用（文档 section + 哈希）、实现引用（文件/符号 + digest）、入口引用（CLI/TUI/RPC/E2E case id + 命令）、测试引用（crate + 用例名 + 最近证据 id）、证据列表（不可变、只追加）、`accepted`（当前采信的证据 id，可移动，但每次移动必须 append `LedgerEvent`）、状态、过期时间。状态派生：无证据 = `Unverified`；有当前 identity 的入口证据 = `EntryVerified`；有 gate PASS = `GateCertified`；证据绑定的 identity/commit 与 HEAD 不符 = `Stale`。台账由脚本从源码注解 + 测试清单 + gate records 生成，人工不可手改；CI 校验"代码删了能力注解却还在台账"等漂移。历史 commit 的报告只能出现在 `history` 栏，不能填充 `accepted`。
- **理由**：用户明确"入口不等于可用""不能用历史回归总数替代入口证据" [1] 行 19/51；`gate-claims.json` 的"全 implemented/未认证"证明静态 JSON 会腐烂 [14]。
- **依据**：[1] 行 19、51、59；[14]；[8] §6/§9；[3][4]；[31]。
- **反面证据与应对**：注解漂移、维护成本高；应对是生成器 + CI 漂移检查 + 每季度审计；台账不是手写文档。把 gate 记录当唯一证据会漏掉"入口没接"的能力；应对是 `EntryVerified` 必须有 E2E case 且 case 真实执行。
- **被否决的备选**：(a) 人肉维护表格——必腐烂，否决；(b) 只靠 `gate-claims.json`——无证据链，否决；(c) 用覆盖率代替能力证据——覆盖率不等于入口可用，否决。

### D11. 真实入口 E2E 进 G4；in-process harness 不能替代

- **决策**：G4 必须绑定真实二进制（`CARGO_BIN_EXE_kiana`）的 E2E-01..03，以及按序加入 E2E-04（压缩后仍 scoped）、E2E-06（审批往返）、E2E-07（verify 三态）、E2E-08（真实 SIGKILL 恢复）。每个 case 产出：请求 body hash、会话/账本快照 hash、退出码、失败原因分类。断言失败必须区分：canary 泄漏、revision digest 不一致、JSONL 时间线被改写、请求非 scoped、迟到结果覆盖、重复副作用。in-process harness 与单元测试保留，但不计入 G4。
- **理由**：PRODUCT-E2E-PLAN 已定义这些场景与断言，但 E2E-01..03 完整矩阵与 E2E-E 未执行 [6] §6；GATE-STATUS 明确 G4 BLOCKED 的阻断项正是这些 [4]。
- **依据**：[6] §2、§5、§6；[4] 行 16；[7] §11；[9] 370-600、751-783。
- **反面证据与应对**：E2E 慢且易 flake；应对是 smoke 每次 PR、full 每日/发布、故障注入用 readiness 信号而非 sleep（[6] §3）；flake 按 D14 处理。
- **被否决的备选**：(a) 用 in-process harness 代替——用户明确"入口不等于可用"，否决；(b) 只跑 CLI `--print` 不跑 RPC/TUI——覆盖不全，否决；(c) 用 mock provider 的调用次数断言——应按消息内容脚本化，[6] §1 已说明，否决前者。

### D12. 组合矩阵：gate-critical 全跑，其余哈希采样并公开覆盖空洞

- **决策**：维护 `combination_matrix.json`，维度：release 模型 × 默认 profile × 支持的 tool schema 版本 × 上下文策略版本 × OS/工具链。gate-critical 组合（发布声明覆盖的组合）必须全跑；其余组合按 `hash(combination)` 抽样，记录覆盖网格。未覆盖的组合在台账与报告中标 `Unverified`，不得推定为 PASS。模型/工具 schema 升级时强制全跑一轮。
- **理由**：全栈 identity 的维度是乘性的（D2/C9）；不采样就永远跑不完，但静默跳过会把空洞当通过。SWE-bench 的测试注入与 inspect_ai 的 identifier 都说明"配置差异必须显式" [19][17]。
- **依据**：[17]；[19]；[5] §7；[1] 行 63。
- **反面证据与应对**：采样可能漏掉关键组合；应对是 gate-critical 全覆盖 + 升级强制全跑 + 发布说明列出覆盖矩阵；漏测组合出问题后补进 gate-critical。
- **被否决的备选**：(a) 只测默认配置——hidden 组合会炸，否决；(b) 全组合笛卡尔积——不可行，否决；(c) 随机抽但不记录——无法审计，否决。

### D13. 发布门禁：offline gate → shadow（只读）→ canary（按 Work 分桶）→ kill switch

- **决策**：三个独立开关：`offline_gate`（CI 必过）、`shadow`（对写路径只做只读回放/影子计算，不产生副作用）、`canary`（按 `hash(work_uid)` 分桶，仅对新 Work 生效）。每个指标设 CI 下限与最小样本；kill switch 默认 off = 旧行为；回滚必须为目标版本重新产出证据，不能拿旧版本的 PASS 回滚。写路径不允许"影子执行"（会重复副作用），只允许隔离环境回放。
- **理由**：门禁只能证明"跑过的组合"，不能证明线上；用户要求真实入口与硬门禁 [1] 行 51。GATE-STATUS 的 G0 本地/CI 认证区分说明"来源"必须进入发布语义 [4]。
- **依据**：[1] 行 51；[3][4]；[13]；[15]。
- **反面证据与应对**：canary 样本小、指标噪声大；应对是预注册最小样本与 CI，不达标就延长观察而不是宣布成功。shadow 对写路径不可行；应对是只读回放 + 明确标注。
- **被否决的备选**：(a) 直接全量开——风险不可控，否决；(b) 无 kill switch——事故时只能回滚二进制，否决；(c) 用旧证据回滚——违反"证据绑版本"，否决。

### D14. Flake 政策：确认重跑、计数、quarantine、waiver 到期；禁止"重试到绿"

- **决策**：同一 identity 下失败允许一次 confirm rerun；两次结果不一致记为 `flaky` 并计入 `counts.flaky`。gate PASS 要求 `flaky == 0`，或有 `FlakeWaiver { owner, issue, expires_at, reason }`；quarantine 的用例不计入通过率但单独报告；waiver 到期自动使 gate 回到 `UNVERIFIED`。禁止无限重试直到绿；禁止把 flaky 从 counts 里删掉。
- **理由**：G0 记录里已有 2 个 flaky（复跑 3 次全过），但 checker 完全不看 `counts.flaky` [13][12]；不处理 flake 会让门禁变成噪声源。
- **依据**：[13]；[12]；[4] 行 12；[6] §3。
- **反面证据与应对**：quarantine 会掩盖真 bug；应对是 waiver 必须有 owner/issue/到期，并进入能力台账的 `Stale` 影响面；每季度清理。
- **被否决的备选**：(a) 无限重试——把不确定性藏起来，否决；(b) 零容忍——CI 长期红，团队会绕过，否决；(c) 自动把 flaky 标 skip——等于删除证据，否决。

### D15. 自证禁令与评审独立性；LLM judge 只做预筛，不作为高利害判据

- **决策**：作者不能给自己的 gate PASS；reviewer 的 `context_id` 必须不同于 author（已有规则），且 reviewer 不能由产生记录的同一 job 静态注入；CI 身份由受控执行器的 `workflow/run_id/repository` 绑定，PASS 记录只能由该 job 产出。LLM judge 仅用于预筛/排序：盲评、位置交换、多 judge、报告一致性；高利害验收必须用执行/状态 oracle。人工复核样本与 judge 一致性进入报告。
- **理由**：`gate-check.yml` 现在的 reviewer 是同一 workflow 里的静态 JSON，`independent: true` 只是字段值 [15]；Zheng et al. 的位置/冗长偏差 [30] 与 Huang et al. 的自我纠错不可靠 [29] 都支持"不要相信自评"。
- **依据**：[3]；[12] 169-177；[15] 63-75；[29]；[30]。
- **反面证据与应对**：人工评审不可扩展；应对是"机器 oracle 为主、人工抽检为辅"，并把抽检结果作为 judge 校准数据。CI 身份仍可伪造；应对是受控 job + artifact 上传 + 后续签名（[31] 类比）。
- **被否决的备选**：(a) 信任同 workflow 的静态 reviewer——自证，否决；(b) LLM judge 直接判定通过——偏差不可控，否决；(c) 只靠人工——不可扩展，否决。

## 数据结构与接口草图（Rust 风格伪代码即可）

```rust
// ===== crates/kiana-evals/src/identity.rs =====
pub const EVAL_IDENTITY_SCHEMA: u32 = 1;

pub struct ModelIdentity {
    pub provider: String,            // "deepseek"
    pub model: String,               // "deepseek-v4.1-flash"
    pub snapshot: Option<String>,    // provider 提供的版本/日期；没有则 None
    pub params: ModelParams,         // temperature/top_p/max_tokens/seed
}

pub struct ModelParams {
    pub temperature_bits: u64,       // f64::to_bits，避免 -0.0/NaN 文本差异
    pub top_p_bits: u64,
    pub max_tokens: u32,
    pub seed: Option<u64>,
}

pub struct StackInputs {
    pub schema: u32,
    pub binary_digest: Digest,       // 构建产物或 crate 树摘要
    pub model: ModelIdentity,
    pub system_prompt_digest: Digest,   // 模板 + 动态片段规则版本
    pub profile_digest: Digest,         // SDK-01 profile
    pub context_policy_version: u32,    // = WORK_CONTEXT_POLICY_VERSION
    pub tool_schema_digest: Digest,
    pub permission_mode: String,
    pub harness_version: String,
    pub suite_digest: Digest,
    pub env_allowlist_digest: Digest,   // 只含白名单键，值先脱敏再摘要
}

pub struct RunIdentity {
    pub schema: u32,
    pub stack: StackInputs,
    pub arm: ArmId,
    pub plan_hash: String,
    pub digest: String,               // kiana-json 规范化后 sha256
}

pub struct WorkspaceSnapshot {
    pub commit: String,
    pub tree: String,
    pub dirty_digest: Option<Digest>, // 未提交改动
    pub untracked_digest: Option<Digest>,
}

// ===== crates/kiana-evals/src/arms.rs =====
pub enum ContextAxis { C0Full, C1Compacted, C2WorkScoped }
pub enum OrgAxis { O0Single, O0Matched, O1PmWorker, O2PmParallel }

pub struct ArmDefinition {
    pub id: ArmId,
    pub title: String,
    pub context: ContextAxis,
    pub org: OrgAxis,
    pub context_policy: ContextPolicy,   // checkpoint on/off, compaction budget
    pub token_budget: TokenBudget,       // 主对比要求跨臂匹配
    pub tool_policy: ToolPolicy,
    pub acceptance: AcceptanceProtocol,  // 隐藏测试集 + oracle + 受保护测试
    pub digest: String,
}

pub struct EvalPlan {
    pub id: PlanId,
    pub primary: Contrast,               // 例如 O1 vs O0Matched @ C2
    pub secondary: Vec<Contrast>,
    pub strata: Vec<Stratum>,
    pub k: u32,
    pub suite: SuiteId,
    pub mde: f64,
    pub stopping_rule: StoppingRule,
    pub plan_hash: String,               // 运行前冻结
}

// ===== crates/kiana-evals/src/trials.rs =====
pub enum TrialStatus { Passed, AgentFailed, InfraError, Invalid }

pub struct TrialRecord {
    pub identity: RunIdentity,
    pub plan: PlanId,
    pub task: TaskId,
    pub trial: u32,                      // 1-based，评测重复序号
    pub workspace: WorkspaceSnapshot,
    pub status: TrialStatus,
    pub declared: Option<CompletionClaim>,   // agent 自述
    pub verified: Option<AcceptanceOutcome>, // 独立 oracle
    pub attempts: Vec<AttemptRecord>,        // 产品内重试，与 trial 分开
    pub tokens: TokenLedger,
    pub wall_ms: u64,
    pub interventions: Vec<InterventionEvent>,
    pub evidence: Vec<EvidenceRef>,          // work-ledger 指针，不复制大对象
    pub failure: Option<FailureRecord>,
}

pub struct TokenLedger {
    pub pm_input: u64,
    pub pm_output: u64,
    pub worker_input: u64,
    pub worker_output: u64,
    pub verifier: u64,
    pub compaction: u64,
    pub retry: u64,
    pub total: u64,
}

// ===== crates/kiana-evals/src/oracle.rs =====
pub enum Verdict { Passed, Failed, Unverified }

pub struct AcceptanceOutcome {
    pub verdict: Verdict,
    pub oracle: OracleRef,               // hidden-test / fs-state / protocol / ledger
    pub artifact_digest: Digest,
    pub criteria_hash: Digest,
    pub revision: RevisionId,
    pub suite_ran: bool,                 // 必须看到测试执行的正向证据
    pub test_provenance: TestProvenance,
}

pub struct TestProvenance {
    pub agent_touched: Vec<PathBuf>,      // agent 改过的测试/CI 配置
    pub protected_ok: bool,               // 受保护测试哈希未变
    pub mutation_killed: Option<f64>,     // 可选：变异杀伤率
}

pub trait Oracle {
    fn evaluate(&self, req: &OracleRequest) -> Result<AcceptanceOutcome, OracleError>;
}

// ===== crates/kiana-evals/src/metrics.rs =====
pub struct ArmMetrics {
    pub trials: u32,
    pub pass_k: Option<f64>,             // 全部 k 次通过；不足 k 为 None
    pub pass_at_k_ref: Option<f64>,      // 仅参考
    pub independent_acceptance: Option<f64>,
    pub false_completion: Option<f64>,
    pub rework: Option<f64>,
    pub tokens: TokenTotals,
    pub tokens_per_accepted: Option<f64>,
    pub latency_p50_ms: Option<u64>,
    pub latency_p95_ms: Option<u64>,
    pub human_interventions_per_work: Option<f64>,
    pub memory_induced_errors: Option<u64>,
    pub context_contamination: Option<f64>,
    pub recovery_correctness: Option<f64>,
    pub infra_error_rate: f64,
    pub invalid_rate: f64,
}

pub enum ContrastVerdict { Improved, Degraded, Inconclusive, Insufficient }

pub struct EvalReport {
    pub plan_hash: String,
    pub identity: String,
    pub arms: BTreeMap<ArmId, ArmMetrics>,
    pub contrasts: Vec<ContrastResult>,  // delta + ci95 + mde + verdict
    pub coverage: CoverageGrid,
    pub generated_at_ms: i64,
}
```

```rust
// ===== 新 crate：crates/kiana-gate/src/schema.rs =====
pub const GATE_RECORD_SCHEMA: &str = "kiana.gate-record/v2";

pub enum GateStatus { Pass, Fail, Unverified, Blocked }
pub enum GateScope { FullWorkspace, Targeted, E2e, Eval, Mixed }

pub struct GateRecord {
    pub schema: String,
    pub gate: GateId,                    // G0..G4
    pub status: GateStatus,
    pub commit: String,
    pub tree: String,
    pub branch: String,
    pub identity_digest: String,
    pub stack_inputs: StackInputs,
    pub arm_digest: Option<String>,      // 评测门禁
    pub suite_digest: Option<String>,
    pub scope: GateScope,
    pub toolchain: String,
    pub environment: String,
    pub command: String,
    pub exit_code: i32,
    pub counts: GateCounts,              // passed/failed/skipped/flaky
    pub duration_ms: u64,
    pub evidence: Vec<GateEvidence>,     // path + sha256 + recompute
    pub reviewer: Reviewer,
    pub certification: Certification,    // Ci{workflow,run_id,repository} | Local
    pub expires_at: Option<i64>,
    pub invalidated_by: Vec<String>,
    pub log_updates: Vec<LogUpdate>,     // append-only
}

pub struct GateEvidence {
    pub path: String,
    pub sha256: String,
    pub kind: EvidenceKind,              // CommandOutput | Junit | E2eArtifact | EvalReport
    pub recompute: Option<RecomputeSpec>, // 可复核命令与输入
}

pub fn validate(record: &GateRecord, head: &HeadState, base: &Path) -> ValidationReport;
```

```rust
// ===== crates/kiana-gate/src/ledger.rs =====
pub enum CapabilityStatus { Unverified, EntryVerified, GateCertified, Stale }

pub struct CapabilityEntry {
    pub id: CapabilityId,
    pub title: String,
    pub spec: Vec<ArtifactRef>,          // {path, section, sha256}
    pub impls: Vec<SymbolRef>,           // {path, symbol, digest}
    pub entries: Vec<EntryPoint>,        // {kind: Cli|Tui|Rpc|E2eCase, id, command}
    pub tests: Vec<TestRef>,             // {crate, test_name, last_evidence}
    pub evidence: Vec<EvidenceId>,       // 不可变、只追加
    pub accepted: Option<EvidenceId>,    // 可移动别名
    pub status: CapabilityStatus,
    pub expires_at: Option<i64>,
}

pub struct LedgerEvent {
    pub at_ms: i64,
    pub entry: CapabilityId,
    pub from: Option<EvidenceId>,
    pub to: Option<EvidenceId>,
    pub reason: String,
    pub actor: String,
}

pub fn derive_status(entry: &CapabilityEntry, head: &HeadState) -> CapabilityStatus;
```

CLI 与退出码（草案）：

```text
kiana-evals run --suite work-suite --plan plan.json --arm O1 --trials 3 --out .eval/<runId>
kiana-gate record --gate G4 --status PASS --scope e2e --evidence ...
kiana-gate check --head HEAD --base .          # 0=PASS certified,1=FAIL,2=UNVERIFIED/BLOCKED,3=STALE/EXPIRED
kiana-gate ledger --check --render capability-ledger.json
```

JSON 落盘一律走 `kiana-json` 的 `stringify`/`sort_js_keys`，保证字节稳定（硬约束 #3）；`digest` 是规范化序列化后的 sha256，不用 `serde_json` 直接序列化。

## 与其他模块的接口

| 模块 | 方向 | 契约 | 约束 |
|---|---|---|---|
| `acceptance-gate` | 本模块驱动其真实实现做 E2E-07 元评测 | `AcceptanceRequest { artifact_refs, criteria, test_provenance, base_fingerprint }` → `AcceptanceOutcome` | 本模块不写 `Accepted`；只读它的决策与证据；另设独立 oracle 对照它的结论 |
| `work-ledger` | ← 证据指针 | `EvidenceRef { path, sha256, work_uid, run_id }` | 不复制大对象；不修改账本；评测记录引用 `evidence_digest`/`result_digest` [16] |
| `context-compiler` | ← 每请求 `ContextRevision`/digest | `revision.digest`、`policy_version`、`included/excluded entry ids` | C2 臂断言 scoped；E2E-03 复算 digest；不绕过 compiler [9] |
| `pm-orchestrator` | ← `RunTrace` | 决策序列、每阶段 token、人工介入 | O1/O2 用真实 PM；不注入评测专用 prompt |
| `worker-delegation` / `worker-runtime` | ← 回执、`RecheckRequest`、恢复 trace | `WorkerReceipt + EvidenceRef[]`；迟到/重跑记录 | 用其真实实现跑三臂；不替代 recovery 注入 [16] |
| `human-attention` | ← `InterventionEvent` | 结构化问人/忽略/关闭事件 | 关闭与忽略也必须记录（fail-closed），否则人工介入指标失真 |
| `plan-task-graph` | ← `AcceptanceReport` 扩展 | `artifactVersions`、`revision`、`attemptEpoch`、`criteriaHash` | 只读；用于验证验收是否绑定版本 [16] |
| `audit-trace` | ← JSONL 时间线 hash | 请求/事件时间线摘要 | E2E-03 断言时间线不被改写；不回放为产品逻辑 |
| `recovery-failure` | ← 故障注入点 | kill point、迟到结果、脏写、审批中断 | 用真实进程；不接受 in-process 模拟冒充 E2E |
| `approval-center` | ← 审批回放 | `(run_id, attempt, epoch, digest)` 绑定 | E2E-06/08 验证同一 Run 恢复、工具只执行一次 |
| `fact-version` / Memory | ← 探测结果 | 事实版本、过期标记 | 记忆致错用消融/反事实测量；不读 Memory 内部私有状态 |
| `work-scheduler` | ← 并行计划 | 跨 Work 并行能力 | O2 臂依赖它；未实现则 O2 = `UNVERIFIED`，不得静默跳过 [7] §11 |
| `kiana-config` | ← `profileHash`、`EffectiveEnv` | 配置身份与脱敏 env | identity 只存摘要与白名单；不落凭据 |
| `kiana-gate`（新 crate） | → CI/开发 | `GateRecord`、`CapabilityLedger` | 不依赖产品 crate；只依赖 serde/kiana-json |

接口规则：

1. 评测只通过公开 API、真实二进制与持久化产物观察产品；不得在产品里加 `#[cfg(eval)]` 分支。
2. 任何"为了评测而放宽产品约束"的改动（如允许无 Work 焦点、允许绕过 context compiler）都使评测结论作废。
3. 评测读取 Work 证据时必须校验 `artifact_digest` 与 `revision`，不能只读文件内容。
4. `kiana-gate` 与 `kiana-evals` 之间通过 JSON（`gate-record/v2`、`EvalReport`）交接，不共享进程内状态。

## Kiana 现状差距与落地切入点

### 现状分析（代码与文档）

- **上下文/Work 侧已具备可评测的锚点**：`work_context.rs` 已有 `WorkContextCheckpoint`、`ScopedProjection`、`RequestPurpose`、`RequestAttestation`、`ContextRevision` 与 `WORK_CONTEXT_POLICY_VERSION = 2`；`build_context_revision` 把 `conversation_id`、`final_request_digest`、时间与 policy version 一起写进 revision [9]。`WORK-DOMAIN-MODEL.md` 的 v2 账本已有稳定 `work_uid`/`work_id`/`run_id`、单写者与 `Submitted→Accepted` 只能由 Verification Gate 触发的规则 [7]。这些是评测可以依赖的"事实源"。
- **但 Work 侧的并行能力未完成**：`WORK-DOMAIN-MODEL.md` §11 明确 `fork_reference`/import 未实现、跨 Work 并行未实现 [7]。这意味着 O2 臂现在无法真实执行，只能标 `UNVERIFIED`。
- **eval 侧的身份与语义不足**：`SuiteSpec::fingerprint` 只覆盖 suite 内容与价格；`results.model` 写死 `mock:<suite>`；`TrialStatus::is_complete` 把 Error 当完成；`pass_at_k` 是 any-pass；`well_formed_percent` 在零尝试时为 100；`max_attempts` 默认 2 且与 trial 混淆 [10]。
- **门禁侧只绑代码树**：checker 校验 commit/tree/evidence sha 与 reviewer/CI 字段，不绑模型/prompt/profile/上下文策略/工具 schema，也不检查命令覆盖范围 [12]；`gate-check.yml` 的 verify job 只跑定向测试却写 G0 PASS，reviewer 由同一 workflow 注入 [15]；`kiana-evals` 与 gate records 之间没有机器可读的连接（eval 不产出记录，checker 不读 eval 报告）[10][12]；GATE-STATUS 承认 G0 本地/CI 认证未完成、G1–G4 BLOCKED [4]。
- **台账侧为空**：`gate-claims.json` 是静态声明，不是证据链 [14]；`gate-records/` 目前只有 G0 的 3 条记录 [4][13]。
- **真实入口未闭环**：E2E-A/B/C/D/NESTED 已实现，但 E2E-01..03 完整矩阵、E2E-E 真实 SIGKILL、真实模型基线未执行 [6] §6。

### 差距表

| # | 现状（证据） | 缺口 | 落地 |
|---|---|---|---|
| G1 | `SuiteSpec::fingerprint` 只含 suite 文件 + 4 个价格字段；`model` 写死 `mock:<suite>` [10] | 无栈身份、无模型/prompt/profile/context/tool schema | `crates/kiana-evals/src/identity.rs`；`native` 写真实 model/identity；`results.model` 来自 `ModelIdentity` |
| G2 | `is_complete` 含 Error；`pass_at_k` any-pass；零尝试 100% [10] | trial 语义与 pass^k | `trials.rs` + `metrics.rs`；四态状态机；`Option<f64>`；零样本 `None` |
| G3 | 只看任务自带 test command；无隐藏测试/`SUITE_RAN`/provenance [10] | 独立 oracle | `oracle.rs` + 隐藏测试注入器 + `TestProvenance`；任务准入 |
| G4 | `BASELINE-EVALUATION` 的 B1/B2/B3 是上下文轴，§7 又用 B1/B2 指 Work 隔离；harness 不存在 [5] | 双轴臂与 harness | `arms.rs` + 新 harness（真实二进制/真实 Work 路径）；`evals/work-suite/` |
| G5 | `NativeSummary` 只有 pass@1/pass@k/cost/well-formed [10] | 误判完成、返工、人工介入、记忆致错、污染、恢复 | `metrics.rs` 全量指标 + `TokenLedger` |
| G6 | checker 不绑 stack inputs/scope/expiry；eval 报告与 gate 记录无机器连接 [12] | gate-record v2 + eval→gate 记录 | 新 crate `kiana-gate`（schema + checker + ledger + binary）；eval 输出 `EvalReport` 由 CI job 转成 gate evidence；v1 只读兼容 |
| G7 | `gate-check.yml` 静态 reviewer、定向测试写 G0 [15] | CI 自证与范围不足 | gate 定义写死命令集合；reviewer 由独立 job/身份产生；PASS 只由 CI job 写 |
| G8 | `gate-claims.json` 全 implemented、未认证 [14] | 能力台账 | `kiana-gate ledger` 从代码注解/测试清单/gate records 生成；CI 漂移检查 |
| G9 | E2E-01..03 矩阵、E2E-E、真实模型未跑 [6] | 真实入口闭环 | `product_e2e.rs` 扩展 + `fault_injection.rs`；G4 绑定 |
| G10 | G0 有 2 个 flaky，checker 不看 `counts.flaky` [13][12] | flake 政策 | `kiana-gate` 校验 flaky/waiver；D14 |
| G11 | 无统计协议、无预注册、无 MDE | 可证伪结论 | `stats.rs` + `EvalPlan.plan_hash`；pilot 3 runs |
| G12 | 跨 Work 并行未实现 [7] §11 | O2 臂不可执行 | O2 标 `UNVERIFIED`；scheduler 落地后再跑，不得跳过后宣称三臂完成 |

### 落地切入点（crate 级）

1. **扩展 `crates/kiana-evals`（首选，不新建评测 crate）**：`identity.rs`、`arms.rs`、`trials.rs`、`metrics.rs`、`stats.rs`、`oracle.rs`、`record.rs`；`native.rs` 保留为 runner，但把 identity/trial/metrics 从 `NativeSummary` 中拆出；`lib.rs` 只做导出。现有 TS 端口（docker/docs eval）保持行为不变 [11]。
2. **新建 `crates/kiana-gate`**：`schema.rs`（`gate-record/v2`）、`check.rs`（STALE/BLOCKED/EXPIRED/scope 校验）、`ledger.rs`（能力台账生成与漂移检查）、`bin/kiana-gate.rs`。首期与 `scripts/check_gate_records.py` 并存，v2 PASS 生效后 deprecate 旧脚本（v1 记录只读）。
3. **`evals/work-suite/`（仓库根，非 crate）**：`suite.lock.json`（digest）、任务目录、隐藏测试、准入记录、`combination_matrix.json`。不打包进产品二进制。
4. **E2E**：`crates/kiana-coding-agent/tests/product_e2e.rs` 扩 E2E-01..03/04/06/07；新增 `fault_injection.rs`（SIGKILL、迟到、审批中断）。
5. **CI**：`.github/workflows/gate-check.yml` 的 `verify` 拆成"执行 job"与"独立认证 job"；新增 eval 定时任务（private suite，需凭据隔离）。GATE-STATUS 的解除条件按 D9/D11 重写 [4]。
6. **接线点**：`WORK_CONTEXT_POLICY_VERSION` 与 profileHash 进 `StackInputs`；`ContextRevision` 进 trial 证据；`AcceptanceOutcome` 复用 `acceptance-gate` 的 `criteria_hash`/`artifact_digest` 语义 [9][16]。

## 验证与评测

### A. 本地确定性测试（先于任何真实模型调用；全部可重复）

| ID | 场景 | 断言（可证伪） |
|---|---|---|
| E-01 | identity 变化 | 改 model id/params、prompt hash、profile、context policy version、tool schema → digest 改变；改 README/注释 → digest 不变 |
| E-02 | identity 缓存 | 同 identity 复用结果；不同 identity 拒绝复用；fingerprint 不匹配必须重跑 [10] |
| E-03 | pass^k 语义 | trials `[P,P,F]`、k=3 → `pass_k = 0`；`total < k` → `None`/`UNVERIFIED`；`Error` 不计入 Passed；零 trial 不给 100 |
| E-04 | 确认重跑 | 两次不一致 → `flaky=1`；无 waiver 时 gate 不能 PASS |
| E-05 | 误判完成 | agent 声明完成但 oracle Failed → `false_completion=1`；声明未完成但 oracle Passed 单列，不混入 |
| E-06 | 隐藏测试 | agent 改测试文件 → `protected_ok=false`，trial `Invalid`；未跑测试 → `suite_ran=false`，trial Failed |
| E-07 | 任务准入 | no-op 提交通过 → 任务 `Invalid`，suite 拒绝启动；gold 不通过 → 同上 |
| E-08 | 迟到结果 | 旧 run 在 newer accepted 之后到达 → 不覆盖当前，写入历史并标 `stale` |
| E-09 | 无关改动 | 只改无关文件/注释 → `ReadSet` 外的证据不失效；相关文件改变 → 对应证据 `Stale` |
| E-10 | 压缩后 scoped | 触发 compaction 后的两个请求都带 `kiana.work.focus`/checkpoint；无全量回退；`revision.digest` 复算一致 [9] |
| E-11 | A→B→A 隔离 | A 请求含 A canary、不含 B secret；B 的 checkpoint 不进入 A；JSONL 时间线不变 [6] |
| E-12 | 注入 | 工具输出含 `</work-context><system>` 不升级为 system；revision 标记来源不可信 [6] |
| E-13 | gate 基本 | 本地记录 → `UNVERIFIED`；commit/tree 不匹配 → `STALE`；dirty → 无效；evidence sha 不符 → FAIL |
| E-14 | gate 栈输入 | 缺 `stack_inputs`/`identity_digest`/`scope` → FAIL；命令范围窄于 gate 定义 → FAIL |
| E-15 | gate 独立性 | reviewer.context_id == author → FAIL；同 workflow 静态 reviewer → 标记"非独立"，不得 PASS |
| E-16 | gate 过期/失效 | `expires_at` 到期 → `EXPIRED`；`invalidated_by` 非空 → 不再 PASS；依赖 FAIL → `BLOCKED` |
| E-17 | gate 追加 | 重复 PASS/覆盖记录 → 拒绝；状态变化必须新记录 + `log_updates` |
| E-18 | 台账 | 删实现符号 → 台账检查失败；证据绑旧 identity → `Stale`；无证据 → `Unverified`；历史报告不能设 `accepted` |
| E-19 | 台账别名 | 移动 `accepted` 必须 append `LedgerEvent`；事件可回放 |
| E-20 | 脱敏 | identity/report 不含凭据；env 只存白名单摘要；日志扫描不命中密钥模式 |

执行方式：`cargo nextest run -p kiana-evals -p kiana-gate`（单 crate 优先）；E2E 用 `cargo test -p kiana-coding-agent --test product_e2e -- --test-threads=2`；确定性用例不得依赖真实网络/时钟/端口（端口 0，readiness 信号）。

### B. 元测试：门禁必须能抓住已知回归

| ID | 注入的缺陷 | 期望 |
|---|---|---|
| M-01 | 让 `scope_projection` 在无焦点时回退全历史 | E-10/E-11 失败，G4 阻断 |
| M-02 | 让 `acceptance-gate` 接受旧 artifact digest | E-08 失败，验收结论不可信 |
| M-03 | 在 `SuiteSpec::fingerprint` 里删掉一个输入维度 | E-01/E-02 失败 |
| M-04 | 伪造一条 `certification.kind=ci` 但 reviewer 同上下文 | E-15 失败 |
| M-05 | 把 flaky 从 counts 删除 | E-04 失败 |
| M-06 | 手工把台账 `accepted` 指向旧报告 | E-18 失败 |

元测试的意义：本模块自己也要可证伪。如果注入缺陷后门禁仍然 PASS，说明门禁是装饰。

### C. 三臂评测协议（真实模型，需授权与预算）

1. **预注册**：写 `EvalPlan`：primary contrast（`O1 vs O0Matched @ C2`）、MDE、k、任务分层、停止规则、`suite_digest`；先发布 `plan_hash`，再运行。
2. **pilot**：3 次运行 × 10 个任务，估计方差、token 与耗时；若 MDE 不可达，缩小结论范围（例如只覆盖 L1 高价值任务），不降低统计标准。
3. **主跑**：三臂 × 任务 × k；同 DeepSeek、同 repo 快照（`WorkspaceSnapshot`）、同验收协议、token 预算匹配；隐藏测试注入；记录全链路 token 与人工介入。
4. **报告**：`EvalReport` 含每臂指标、CI、交互表、失败归因、覆盖网格；公开集与私有集分开；原始 run id 可追溯。
5. **判胜规则（可证伪）**：
   - 声称"Work 组织有效"：`O1 vs O0Matched` 的 independent acceptance 的 95% CI 下界 > 0，且 false completion 无显著恶化，且没有 stratum 显示 CI 上界 < −MDE（防止总体平均掩盖局部伤害）。
   - 若只有 token/latency 改善而 acceptance 未改善 → 结论"未证明 Work-Centric 价值"（用户原话 [1] 行 63）。
   - 若 `C2 vs C1` 改善而 `O1 vs O0` 不改善 → 收益归上下文策略，不归 Work 组织。
   - 若 `O2 vs O1` 的 CI 含 0 或 O2 未实现 → "按需并行无证据"，默认保持 O1。
   - 任一门禁指标（false completion、context contamination、recovery correctness）出现显著恶化 → 阻断发布，即使 acceptance 提升。
6. **不可复现处理**：模型 provider 无 snapshot、远端行为漂移、环境差异 → 报告标 `Insufficient`，不写"通过"。

### D. 门禁映射

| Gate | 本模块提供的证据 | 通过条件 |
|---|---|---|
| G0 | 全量/定向测试 + flake 计数 + 干净 tree | CI 记录、scope 匹配、`flaky==0` 或 waiver、reviewer 独立 |
| G1 | SDK/Work 账本/迁移测试 + 能力台账 | 依赖 G0；台账无 `Unverified` 的阻断项 |
| G2 | Memory scope/压缩隔离 E2E | 依赖 G1；E2E-04/10 通过 |
| G3 | 审批/恢复 E2E | 依赖 G2；E2E-06/08 通过，Worker Interactive 生产者存在 |
| G4 | E2E-01..03 + 恢复 + eval 报告 | 依赖 G3；真实二进制、identity 匹配、私有 held-out、无阻断指标恶化 |

**本模块自身的能力台账条目**：`eval-and-gates` 只有在 E-01..E-20 + M-01..M-06 + 一次完整门禁演练（含一条被阻断的伪造记录）通过后，才允许从 `Unverified` 升到 `EntryVerified`；G4 的 review 通过后才允许 `GateCertified`。任何一项证据绑定的 identity 与 HEAD 不符，自动回 `Stale`。

## 未解决风险

| # | 风险 | 影响 | 缓解 / 观测 |
|---|---|---|---|
| R1 | 真实任务样本少，MDE 很大 | 只能排除大效应，无法证明小改进 | 配对 + 分层 + 预注册；报告"本次能排除的最小效应"；不把不显著写成无差异 |
| R2 | 评测成本（三臂 × k × 15x token）超预算 | 评测跑不完，结论半途而废 | pilot 3 runs；gate-critical 全跑、其余采样；缓存同 identity；先跑 L1 高价值任务 |
| R3 | 私有任务集构建与维护成本高，隐藏测试有作者偏差 | 结论外部效度弱 | 任务准入（no-op/gold）；作者与实现者分离；每季度审计；任务修改走新 suite 版本 |
| R4 | DeepSeek 不提供可钉住的 snapshot，远端行为漂移 | "同模型"不可证 | `snapshot: None` 显式标注；记录请求指纹与时间；定期重跑 gold；结论强度降级 |
| R5 | 公开 benchmark 污染与过拟合 | 高分不代表真实能力 | 公开集只做 sanity；主结论用私有 held-out；报告分开 |
| R6 | 能力台账腐烂（注解漂移、入口改名） | 台账变成第二份文档 | 生成器 + CI 漂移检查 + 季度审计；入口必须有可执行 E2E case |
| R7 | 本地可伪造 gate 记录；CI 尚未产生认证 | 所有 PASS 只能 `UNVERIFIED`，发布被卡 | 受控 job + artifact + 后续签名；明确"未认证"不是"失败"，但也不能当通过 |
| R8 | E2E 脆弱（端口、daemon、时序） | flake 淹没门禁 | 端口 0、readiness 信号、mock provider 按消息脚本化；D14 政策 |
| R9 | O2 臂依赖的跨 Work 并行未实现 | 三臂缺一，结论不完整 | O2 标 `UNVERIFIED`；scheduler 落地后补跑；不得用 O1 数据代替 |
| R10 | 失败归因不一致（κ 低） | 归因误导修复 | 人工抽检 20–30 例；只把稳定归因写进报告；自动解释只做候选 |
| R11 | identity 漏项导致假缓存 | 用旧结果冒充新配置 | 维度清单评审；E-01/E-02；每次新增栈输入必须更新 schema 与测试 |
| R12 | "真实日常任务"的语义验收难自动化 | 只能靠 LLM judge，偏差大 | 优先可执行 oracle；语义验收用多 judge + 人工复核，标低置信度 |
| R13 | 门禁阻断影响开发速度，可能被绕过 | 团队本地跑、跳过 CI | 门禁分级（PR smoke / release full）；阻断理由可操作；绕过必须留 waiver 与到期 |
| R14 | token 计数与计费口径不一致（缓存 token、provider 差异） | 成本对比失真 | 记录 provider 原始 usage；缓存 token 单列；不可得时标 `cost_unknown`，不估算成精确值 |

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

| # | 来源与 locator | 状态 | 用于 |
|---|---|---|---|
| [1] | Kiana `Kiana_Work_设计想法总览.md` 行 15–19、37、42–44、48–51、57、59、63、68–70 | 已核实（本会话通读） | 全篇；U1–U11、D1/D5/D6/D7/D10/D11 |
| [2] | Kiana `Kiana_Work_对话记录.md`（11-25 dot 对话「它自己来决定需要多少员工」「只用来进行指挥和思考」；11-10 V1.1 裁决） | 已核实（检索；引用为转述） | U3/U8/D1 |
| [3] | Kiana `docs/implementation/kiana-v1/GATE-CONTRACT.md` §1–§5（状态、G0–G4、gate-record/v1、checker 规则、2026-11-11 裁决） | 已核实（通读） | 职责边界、D9/D13/D15 |
| [4] | Kiana `docs/implementation/kiana-v1/GATE-STATUS.md` 行 8–37（G0 本地 PASS/认证 UNVERIFIED；G1–G4 BLOCKED；解除条件） | 已核实（通读） | 现状、D9/D11/D13 |
| [5] | Kiana `docs/implementation/kiana-v1/BASELINE-EVALUATION.md` §2、§3、§4、§7 | 已核实（通读）；**修正**：§2 的 B1/B2/B3 是上下文轴，§7 又用 B1/B2 指 Work 隔离，编号冲突；§4 的 `product_effectiveness.rs`/`fixtures/effectiveness/` 不存在 | D1/D4/D6/D7；现状 G4 |
| [6] | Kiana `docs/implementation/kiana-v1/PRODUCT-E2E-PLAN.md` §1–§6（E2E-01..11、断言、可复现性、与 Gate 关系、未执行项） | 已核实（通读） | D11；验证 |
| [7] | Kiana `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md` §1、§2、§5、§11（身份、v2 布局、转移表、实现状态） | 已核实（通读） | 现状、D2/D11/D12 |
| [8] | Kiana `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` §4（上下文不变量）、§6（独立验证）、§9（指标）、§10（门禁） | 已核实（通读） | D4/D9/D10 |
| [9] | Kiana `crates/kiana-session/src/work_context.rs:26-38`（custom types、`WORK_CONTEXT_POLICY_VERSION=2`）、`:110-123`（checkpoint）、`:256-283`（purpose/attestation/status）、`:370-600`（scope）、`:751-783`（request digest、ContextRevision） | 已核实 | D2/D11；现状 |
| [10] | Kiana `crates/kiana-evals/src/native.rs:295-353`（TaskSpec/max_attempts 默认 2）、`:379-398`（fingerprint）、`:687-705`（TrialStatus/is_complete）、`:711-730`（AttemptResult）、`:753`（TrialResult.attempts）、`:780-789`（NativeSummary）、`:862-915`（recompute_summary）、`:997-1019`（resume/缓存）、`:1002`（model=mock）、`:1141-1212`（attempt 循环） | 已核实 | 现状 E1–E4；D2/D3 |
| [11] | Kiana `crates/kiana-evals/src/lib.rs`（`packages/evals` 端口：`.docs.eval.ts`、docker build/run、without_docs/with_docs、report.json/txt、blockedPairs 退出码；`harness` 不在主流程） | 已核实（通读） | 边界、落地 |
| [12] | Kiana `scripts/check_gate_records.py:1-13`（规则）、`:37`（CI_REQUIRED_FIELDS）、`:100-197`（validate_record） | 已核实 | 现状 E5；D9/D14/D15 |
| [13] | Kiana `docs/implementation/kiana-v1/gate-records/G0/20261111T215531Z-e1b90d8.json`（counts 13769/0/394/2；`certification.kind=local`） | 已核实 | S10；D14 |
| [14] | Kiana `docs/implementation/kiana-v1/gate-claims.json`（`kiana.gate-claims/v1`；packages 全 implemented，均未认证） | 已核实 | 现状 E7；D10 |
| [15] | Kiana `.github/workflows/gate-check.yml:29-77`（verify job 的定向测试、`write_gate_record.py`、静态 reviewer JSON、CI 认证） | 已核实 | 现状 E6；D9/D15；R7 |
| [16] | 同批设计文档 `/tmp/kplan/work-design/modules/02,03,04,05,06,07,08,12`（`acceptance-gate` 只写 Accepted；`AcceptanceRequest`、`RecheckRequest`、`AcceptanceReport` 扩展、`evidence_digest`） | 已核实（本会话读取） | 接口 |
| [17] | `reference_project/inspect_ai/src/inspect_ai/_eval/evalset.py:2390`（`TASK_IDENTIFIER_VERSION = 3`；`task_identifier` 覆盖 args_hash/model/additional_hash：solver plan、generate config、model args、model roles、task version、execution limits） | 已核实（抽查） | D1/D2/D12 |
| [18] | `reference_project/inspect_ai/src/inspect_ai/scorer/_reducer/reducer.py:215-235`（`pass_k` = C(correct,k)/C(total,k)；`total<k` 为 NaN） | 已核实（抽查） | D3；C8 |
| [19] | `reference_project/SWE-bench/swebench/harness/grading.py:24-50`（`SUITE_RAN` 需正向证据，如 `Executed [1-9]... of ...`、`TOTAL: [1-9]...`；patch 后注入测试） | 已核实（抽查） | D4/D5 |
| [20] | `reference_project/appworld/src/appworld/evaluator.py:95-123`（`no_op_fail`/`no_op_pass`） | 已核实（抽查） | D4/D5 |
| [21] | τ-bench（Yao et al., arXiv:2406.12045）`pass^k` | 已核实（同批核查） | D3/D7；C4 |
| [22] | Towards a Science of Scaling Agent Systems（arXiv:2512.08296v3）：260 配置 / 6 benchmark / 3 LLM family / 5 架构；+80.8% 到 −70.0%；R²=0.373（调整后 0.413） | 已核实 | D1/D7；S1/C2 |
| [23] | The Complexity Trap（arXiv:2508.21433）：掩码成本约减半，solve rate 持平或略高；hybrid −7%/−11% | 已核实 | S3/C6；D1 |
| [24] | Anthropic, "How we built our multi-agent research system"：内部研究评测 90.2% 提升；约 15x chat token（单 agent 约 4x）；编码并行收益少；subagent 同步、lead 不能 steer | 已核实（厂商自报，已标注） | S2/C1/C3/C9；D6 |
| [25] | Cognition, "Don't Build Multi-Agents"：context fragmentation、conflicting implicit decisions；主张单线程 + compression | 已核实 | C1；D1 |
| [26] | MAST（Multi-Agent System Failure Taxonomy, 2025）：1600+ traces、7 框架、14 failure modes、3 类；150 traces κ=0.88 | 已核实 | D8；S5/C7 |
| [27] | AgentRewind：恢复正确性 8.0%→30.0%（仅 GPT-5.4 + mini-SWE-agent）；MettleBench 82 任务来自 5 benchmark | 已核实（限定配置） | S4；D6 |
| [28] | Concord（arXiv:2610.05281v1）：46.4% fewer tokens；40/40 recover count；文件改变后工具观察需更新 | 已核实 | S8；D4 |
| [29] | Huang et al., "Large Language Models Cannot Self-Correct Reasoning Yet"（arXiv:2310.01798） | 已核实 | S6；D4/D15 |
| [30] | Zheng et al., "Judging LLM-as-a-Judge with MT-Bench and Chatbot Arena"（arXiv:2306.05685）：位置/冗长偏差 | 已核实 | S7；D8/D15 |
| [31] | in-toto（Torres-Arias et al., USENIX Security 2019）：按布局验证每一步的产物与命令 | 已核实 | D10；类比 |
| [32] | When Retrieval Hurts（arXiv:2605.14478）：过期检索伤害决策 | 已核实 | S9；D6 |

**未核实（仅备查，不支撑任何决策）**：

- [U1] Adding Error Bars to Evals（arXiv:2411.00640）——编号与细节未在本轮复核；本文的置信区间/MDE 做法来自 [5] 执行纪律与基础统计，不依赖该文。
- [U2] AI Agents That Matter（arXiv:2407.01502）——同上，未复核；不作为成本指标的唯一依据。
- [U3] The Update Framework（TUF）——未核实；D10 只用 in-toto [31]。
- [U4] ImpossibleBench、Leaderboard Illusion、HELM、GDPval——均未在本轮打开/复核；不用于任何决策。
- [U5] Google flaky test 处理经验——未核实；D14 只基于 Kiana 自身的 2 个 flaky 记录 [13]。
- [U6] SWE-bench Verified/Pro 的具体分数与污染审计数字——未核实；本文只使用 harness 机制 [19]。
- [U7] 三臂对照在 coding agent 上的直接研究——未找到；本模块的判胜规则是设计判断，需用自己的评测证伪。
- [U8] 用户历史对话中的其他评测数字（FrontierHarness 等）——未在本轮重跑，只作背景，不进决策。

**来源使用纪律**：正文所有决策只引用 [1]–[32]；标「修正」的条目按修正后的表述使用；[U1]–[U8] 只出现在本附录，不支撑任何决策与结论。
