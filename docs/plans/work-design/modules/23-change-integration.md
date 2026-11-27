# 23 并行产物集成与组合版本

本模块把多个 Worker/Run 的产物（delta）组装成一个可验收、可重放、可归属、可回滚的候选组合版本。它是 `acceptance-gate` 的前置生产者：没有它，验收门只能验一个孤立工作区，无法回答"合在一起还能不能过"。

## 职责与边界

**负责**：

1. 接收 plan-task-graph 给出的 Merge 节点、成员交付物、声明的写集与接口摘要，产出集成顺序与分批方案。
2. 计算组合版本 identity：base（含未提交改动快照）+ 有序 delta 集合 + 集成 recipe，得到 `composite_id`；同时产出结果树/候选引用。
3. 在独立集成仓库中离树组装，检测 Git 文本/树冲突，运行确定性的跨 delta 语义检查，并把无法判定的部分标成 `Unknown`。
4. 把集成失败隔离到肇事 delta（或最小肇事子集），发出修复派工请求；回滚只丢弃候选并重建，不碰主线。
5. 生成 path→hunk→delta/run/worker 的来源归属侧表，支持按证据定位与 `rebuild_without(delta)` 验证。
6. 与 work-scheduler、acceptance-gate、workspace-environment 对接：集成是一次受调度、受预算、可取消的 Run；输出是不可变候选；验收判定不由本模块写。

**不负责**：

- 单个工作区的隔离、租约、revision、环境与产物 CAS：归 `workspace-environment`（14）。
- 组合版本的验收判定与 `Accepted/Rejected` 写入：归 `acceptance-gate`（16）。
- 计划图上的依赖、接口冻结、写冲突表达：归 `plan-task-graph`（06）；本模块只消费其 `MergeView`，不重新定义计划语义。
- Work 内调度、预算与准入：归 `work-scheduler`（10）；本模块只发 `AdmissionRequest`。
- Worker 的派工与回执语义：归 `worker-delegation`（07）；本模块不直接指挥 Worker。
- 把候选落到用户工作区/主线：归 work 生命周期与 workspace-environment；本模块只产出候选引用。

**输入**：`MergeView`（成员 `deliverable_id`、依赖、声明写集、接口摘要、顺序提示）、每个成员的 `WorkerReceipt`/`artifact_digest`/`head_sha`/`base_sha`、base revision（可能带未提交改动）、策略（顺序、批次、预算、审批）。
**输出**：`CompositeManifest` + `CompositionResult`（结果树、候选 ref、冲突报告、语义状态）+ `ProvenanceTable` + `RepairRequest`（如有）+ 用量与日志摘要。候选只以不可变 ref 暴露；是否可交付由 acceptance-gate 决定。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

### 用户已经提出的（原文要点）

- **"组合工作即使 Git 无冲突，也要在组合版本上验收"**（`Kiana_Work_设计想法总览.md` L50）。这是本模块存在的直接理由：Git 干净只证明文本可合，不证明组合语义成立。
- **"提交不等于接受；测试要绑定实际受检的产物、运行身份与环境"**（同上 L50）。因此组合版本必须有内容身份，验收必须绑定该身份，而不是工作区路径。
- **事实带版本、按依赖失效；未提交内容、新文件、搜索范围、配置、环境也要参与核对**（同上 L49）。因此 base 不能只取 `HEAD`，dirty 工作区必须被快照进组合身份；recipe 要记录环境与工具链。
- **旧 Run 晚到只作历史保存，不覆盖当前状态**（同上 L50）。因此候选 ref 不可变，新的组合只能 supersede 旧组合，不能改写旧候选。
- **独立 worktree、不可变审计批次和串行集成是实践线的实现方式，不是已定产品规格**（同上 L29）。本文把"串行集成"提升为默认策略，但明确它是设计选择，不是用户既定要求。
- **"单 PM 单 Worker 先跑通，再决定并行或 Sub-PM"**（同上 L51）以及同一 DeepSeek、同一快照、同一验收的三臂评测（L63）。因此本模块首期不追求高并行集成，先保证身份、回滚与归属可证伪。

### 调研新增的（不是用户原话，本文拍板）

- 组合身份的内容寻址 manifest（base + 有序 delta + recipe + 环境/工具链摘要），见 D1。
- dirty base 的**私有索引快照提交**，不扰动用户 index，见 D1。
- 离树 `git merge-tree --write-tree` + `commit-tree` 生成不可变候选 ref，见 D3。
- 冲突四分类（Text/Tree/Semantic/Policy）与"确定性检查可判冲突、模型只能降级为 Unknown"的裁决规则，见 D4。
- 失败只冻结肇事 delta、`rebuild_without` 做因果验证、禁止 `git revert -m` 回滚候选，见 D5/D6。
- 组合侧表形式的行级来源归属，见 D6。
- 集成作为 `integrator` 角色的受调度 Run，见 D7。
- 与验收门的 `ComposedCandidate` 交接、`tested_sha` 与 `accepted_sha` 分离、任何输入变化整批失效，见 D8。
- manifest/provenance 入 CAS、账本只存指针与状态机，见 D9。
- 默认全量重建、仅完整 recipe 精确命中可复用、通过结果不跨组合挪用，见 D10。

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| GitHub merge queue [9] | 按队列顺序构造累积临时分支，在 `merge_group` 上跑 required checks；队列跳跃会触发整体重建 | 候选必须是"base + 前序累积"的真实组合版本；测试跑在组合状态上，不跑在单个 PR 上 | 以 CI/PR 为中心，没有跨 delta 语义冲突模型；不解决 dirty 工作区、证据归属与 Work 账本 |
| GitLab merge trains [10] | 列车式累积 car，失败只重建受影响的后缀（suffix rebuild） | 失败后的重算范围可以小于全量；顺序进入身份 | 假设提交序列与 CI 可重跑；没有 recipe/环境摘要；不处理未提交改动 |
| Trunk [11] | batching 默认关闭，开启后目标 4、最多等 5 分钟；失败对半再递归（二分）；只复用失败结果、从不复用通过；optimistic merging 默认关闭；parallel queues 按 impacted targets 分道 | 批次默认保守；失败用有界二分；**通过结果不可跨组合挪用**；影响面相交的改动必须同 lane | 依赖 hosted CI 与 flaky 测试假设；impacted targets 需要构建图；对语义冲突只做影响面近似 |
| Mergify [12] | 每个 batch 推独立分支并开 draft PR；失败先 bisect 再驱逐；batch 1..128 默认 1、等待 30s；`skip_intermediate_results` 默认 false | 候选要物化为可审查引用（draft PR 的等价物）；失败隔离要有轮数预算；下游通过抵扣上游失败必须非默认且留痕 | 仍是 CI 队列；不产出组合 identity、来源归属或语义检查；batch 默认 1 说明保守是常态 |
| Graphite [13] | 并行验证用 `gtmq_` draft PR 承载；栈原子；失败可全并行重跑或二分隔离 | 候选引用可见、可审查；栈/批次原子语义；失败隔离策略显式 | 栈模型与 GitHub PR 强绑定；不覆盖 Work/Agent 产物 |
| open-swe merge queue [1][2][3][4][5][6] | `Candidate{repository,branch,base_sha,pulls,merges,tree_sha}`；逐项 `merge-tree --write-tree` + `commit-tree`（固定日期）；候选 pin 到 `refs/merge-queue/candidates/<id>`；准入 120s TTL + policy digest；冲突只冻结肇事 PR；`tested_sha` 与 `accepted_sha` 分离；恢复动作封闭集合 | 几乎全部结构：候选身份、逐项 merge、固定时间戳、回读校验、准入快照、肇事隔离、tested/accepted 分离 | 单仓库 PR 队列；`Candidate` 无 recipe/环境/工具链摘要；无行级归属；无 dirty base；语义冲突不在其范围 |
| qwen-code managed child workspace [7] | base 是父工作区快照提交（含未提交改动，私有 index）；离树 `merge-tree --write-tree --merge-base=S`；冲突持久化且父工作区零写入；干净结果逐路径可恢复写入；写入后验证 tree==M，否则 blocked；lease/fence | dirty base 快照；离树三方合并；冲突零写入；逐路径恢复；校验失败 fail-closed | 单个子工作区，不是 N 路组合；无顺序/批次/组合 identity；无组合验收与归属 |
| Claude Code / Codex worktree [8] | 删除/交接前检查改动与提交；状态无法确认时拒绝并报错（fail-closed） | 任何回滚/删除都必须先证明状态；不能确认就拒绝 | 只是工作区生命周期，不是集成机制 |
| jj [15] | 冲突是一等状态，写在 commit 里；rebase 成功但携带冲突；operation log 可回到任一仓库视图 | 冲突结果要显式记录、可回放；不要假装冲突不存在 | Kiana 的候选树必须是可测试的干净树；冲突只能作为记录，不能作为候选 |
| Gerrit Change-Id [14] | 与 commit id 无关的稳定改动身份 | delta 身份用 `(work_uid, artifact_digest)`，不绑定某个 commit SHA；rebase 后仍可追踪 | 只是评审身份，不含组合/验收 |
| git rerere [16] | 记录冲突的自动合并结果与人工解决，重复冲突时复用 | 冲突解决可复用为"建议"，但必须经确定性检查与独立验收 | 自动复用会掩盖语义变化；Kiana 不默认自动应用 |
| Nix / 可复现构建 [17][19] | 内容寻址 store path；构建输入显式化；可复现性>95% 但仍非 100%，时间戳是首因 | manifest digest、显式输入、固定时间戳、记录工具链 | 完整 Nix 隔离成本高；未声明依赖在 store 外不可检测；不能宣称绝对可复现 |
| Bazel Skyframe / rustc query [21][22] | 注册依赖 + 反向闭包 + 红绿失效；未注册读取不安全；red 输入重算后比较结果哈希 | 组合缓存必须绑定完整输入；默认不假设"没变"；精确 key 才复用 | Kiana 目前没有可靠的 delta 依赖图；不能直接照搬增量，首期全量重建 |
| Differential Dataflow / Noria / TVCache [23][24][25] | 增量视图维护需要时间戳/键；部分状态化数据流；全历史 key 的缓存 | 缓存 key 必须包含完整历史与 recipe；失效要能定位到输入 | 均假设可表达的数据流/查询模型；组合合并不是单调算子，不能直接套用 |

## 研究证据（支持 / 反面，分开列）

### 支持本设计的证据

- **合并冲突是常态，且经常是多 chunk、有依赖的**：2,731 个 Java 项目、25,328 次失败合并，10%–20% 的合并失败（部分项目近 50%），60% 的失败合并涉及多个 chunk，14%–46% 的多 chunk 失败存在 chunk 依赖 [48]。这支持"必须按 delta/hunk 归属并支持最小失败子集"，而不是只在文件级看冲突。
- **结构化/重构感知合并是活跃方向，但具体效果数字本文不采用**：IntelliMerge 是重构感知合并的代表工作（标题/出处已核实；具体效果数字为检索摘要级、未读全文，本文不采用，仅作背景）[26]；结构化合并的 AST 匹配不具传递性，逐对比较三棵 AST 会产生反直觉结果 [47]。这支持 recipe 必须固定 merge driver/算法/版本，并把顺序写进身份。
- **Git 干净不等于语义干净**：三方合并会在两边各自删除冗余 null 检查时静默产生三个版本都不存在的 null deref；对 52 个真实 Java 场景，39 个验证无冲突，13 个告警中 11 个是真实语义冲突、2 个误报（约 15%），平均约 0.5s/场景 [46]。这直接支持 D4 的独立语义门。
- **语义冲突检测本身不完整**：SAM 在 51 个场景、80+ 对变更上，最佳配置只检出 28 个语义冲突中的 9 个 [27]；静态 interference 检测 recall/F1 优于动态测试，但 precision 较低、误报多 [28]。这支持"确定性检查只做高置信阻断，其余进 Unknown/待裁决队列"，而不是宣称全检。
- **合并队列的工程共识**：GitHub 累积候选 + 组合状态跑检查 [9]；GitLab 失败只重建后缀 [10]；Trunk 批次默认关闭、只复用失败不复用通过 [11]；Mergify 默认 batch 1、失败 bisect [12]。这支持 D2/D5/D10 的保守默认。
- **离树合并与零写入是可行工程**：qwen-code 以父工作区快照为 base，离树 `merge-tree --merge-base`，冲突持久化且父工作区零写入，逐路径恢复并验证 tree [7]；open-swe 逐项 merge-tree/commit-tree、固定日期、回读校验候选 ref [1][4]。这支持 D3。
- **内容寻址与 provenance**：Git 对象是 `SHA-1("<type> <size>\0"+content)` 的内容寻址对象（"Merkle DAG"是隐含结构）[18]；Nix 用内容寻址 store path 表达构建输入 [17]；SLSA 用 provenance 记录构建输入与过程 [41]。这支持 D1/D9 的 manifest + 指针存储。
- **上下文掩码适合集成审查**：observation masking 相对原始 agent 成本约减半，效果与 summarization 相当或略好，hybrid 再省 7%/11% [44]；上下文压缩策略在成功率相近时可能解决不同任务，约 35,000 次 agent run、约三分之一 token 节省 [43]。这支持集成审查 Worker 只拿 diff/hunk、接口快照与失败证据，不拿全量轨迹。
- **多 agent 的代价与失败模式是真实的**：Anthropic 报告多 agent 在内部 research eval 上 90.2% 提升、约 15x token（相对 chat），但同步子 agent 造成信息流瓶颈；80%/95% 方差分析在 BrowseComp 上 [42]；MAST 归纳 14 种失败模式/3 类，1,642 条轨迹中 task verification 与 inter-agent misalignment 占比显著 [33]；Scaling Agent Systems 发现协调成本随 agent 数/任务结构变化 [34]。这支持 D7：集成不能默认再开一个自由发挥的模型回路，必须有预算、角色与确定性主路径。

### 反面/限制证据

- **测试全绿不能证明无语义冲突**：SAM 的最佳配置只检出 9/28 [27]；因此组合验收即使测试通过，也必须保留 `Unknown` 与残余风险，不能把"全绿"写成"无语义冲突"。
- **LLM 解决冲突的准确率不足**：Merge-Bench 7,938 个真实 conflict hunk、1,439 个仓库，最好的系统正确解决不到 60% [49]；ConflictBench Java 上 LLM 与开发者一致约 55%，传统工具在 20%–90% 冲突上 abstain 而 LLM 从不 abstain [45]。这支持"冲突解决是提案 + 结构检查 + 独立验收 + 升级"，而不是自动完成。
- **LLM judge 会放过结构非法的输出**：在 292 个人工标签上校准的 judge 达到 100% precision/64.6% recall，但确定性 parse/duplicate 结构检查抓到全部 5 个无效输出，而 judge 接受了其中 4 个 [45]。这支持 D4：模型不能做最终裁决器。
- **LLM 自我纠错不可靠**：在推理任务上，LLM 的自我纠错往往不能提升甚至降低准确率 [59]；LLM-as-judge 存在位置/长度/自我偏好等偏差 [60]。这支持"模型只能降级为 Unknown，不能升级为 Pass"。
- **diff3 的形式性质有限**：diff3 非幂等、不稳定，"安全条件"只是充分条件；不能假设重复合并或换顺序得到同一结果 [50]。这支持 D2/D10 的"顺序入身份、默认全量重建"。
- **可复现构建不是绝对的**：对 30,000+ Debian 包，>95% 可复现；残余原因以时间戳为首，另有 build path、archive metadata、文件系统顺序、随机性、并行、未初始化内存、未受控环境等；locale 不在原文列出的原因中 [19]。这支持 D1 记录环境/工具链并保留 `reproducibility=unverified`，而不是声称绝对可复现。
- **增量系统依赖完整依赖追踪**：Skyframe 明确未注册读取不安全，要求避免；不是"发现未声明依赖就重启 action" [21]；rustc 的 try-mark-green 在任一输入 red 时重算，只有结果哈希不变才重新标绿，且必须按原顺序访问，否则可能 ICE [22]。Kiana 目前没有可靠的 delta 依赖图，因此 D10 默认全量重建。
- **SZZ/blame 的因果识别有噪声**：SZZ 用后续修复提交反推引入提交，受重命名、重构、多提交交互影响 [39]。这支持 D6 把归属当定位器，最终用 `rebuild_without` 验证因果。
- **Delta Debugging 假设单调性**：ddmin 在测试结果单调（失败集对子集封闭）时给出 1-minimal；非单调/ flaky 会误导 [40]。Kiana 全量测试有已知 flaky 记录 [53]，因此 D5 必须限制预算、重试并允许 `offender_set=unknown`。
- **回滚决策常在不完整信息下做出**：对 528 个 V8 revert 的判定研究显示，很多回滚在没有事后信息时难以判断对错 [52]。这支持"回滚=丢弃候选并重建、保留全部审计产物"，而不是猜测性地 revert。
- **陈旧上下文会让事实失效**：Concord 在 ConcordBench 上研究 volatile context 的 incoherence，报告 3 个 frontier model、匹配 oracle 的 recover count、比最强非 oracle baseline 少 46.4% token（仅该基准/构造条件）[35]；TRACE 研究多 agent 记忆有效性治理 [38]；stale repo context 会伤害代码补全 [36]；结构化 handoff + 按需证据可减少长任务上下文问题 [37]。这支持组合身份变化时旧证据/旧验收必须失效，不能沿用。

## 设计决策（D1, D2...）

### D1 组合身份：内容寻址的 `CompositeManifest`，双身份（manifest digest + result tree）

**决策**：组合版本由 `composite_id = sha256(canonical(CompositeManifest))` 标识。Manifest 固定包含：schema 版本；base（commit + tree + `base_kind` + workspace revision digest）；按应用顺序排列的 delta 列表（`delta_id`、`artifact_digest`、`work_uid`、`run_id`、`head_sha`、`base_sha`、`changed_files`、`write_set_digest`、`receipt_digest`）；集成 recipe（merge driver、Git 版本、顺序/批次/冲突策略、环境摘要、工具链摘要、策略摘要、固定提交身份）；以及 plan/merge 节点摘要。结果身份是组合树的 Git tree OID；候选 commit OID 只是 ref 句柄，验收绑定 tree OID + `composite_id`。

base 允许 dirty：若工作区有未提交修改或未跟踪文件，用**私有索引**（`GIT_INDEX_FILE` 指向临时索引，不碰用户 index）执行 `git add -A`/`write-tree`/`commit-tree`，生成 `refs/kiana/integration/<work_uid>/base-<short>` 快照提交；记录 `base_kind=DirtySnapshot{snapshot_ref, pre_snapshot_revision}`。默认排除 `.gitignore` 忽略项；策略显式要求时才包含 ignored 文件并记录。配置、搜索范围、环境与工具链摘要进入 recipe，而不是塞进 Git 树。

**理由**：身份必须可重放、可作为缓存键、可作为验收/证据/回滚的绑定对象；只记录 delta 列表无法区分"同一组 delta、不同顺序/不同 Git 版本"的组合；只记录当前工作区路径无法复现，且 dirty 改动会丢失。内容寻址让 manifest 去重、可审计、可被 SLSA 式 provenance 引用。

**依据**：[1][2][7][17][18][41][58]。

**反面证据与应对**：可复现构建>95% 但不是 100%，时间戳是首因 [19]。应对：固定提交身份/日期写入 recipe；记录 Git 版本与 merge driver；manifest 增加 `reproducibility: verified|unverified` 字段。重算结果与记录不一致时，不静默复用：生成新 `composite_id` 并告警，而不是覆盖旧记录。dirty 快照可能带入 secret 或大文件 [7]：私有索引 + 默认 ignore + 大小/路径上限 + 本地 ref + 保留期；包含 ignored 必须显式策略并写审计。Nix 的未声明依赖在 store 外不可检测 [17]：Kiana 同样无法证明环境完全封闭，因此记录 `environment_confidence`，不把 manifest 当绝对证明。

**被否决的备选**：① 以当前 `HEAD` 或工作区路径为身份——不可重放，dirty 改动丢失，且与现有 `git:<sha>+dirty` 的展示字符串混淆 [54][56]。② 只记录 delta 列表、不记录 recipe——同一组 delta 换 Git 版本/顺序/算法可能得到不同树，无法解释差异 [47][50]。③ 以 merge commit OID 为唯一身份——commit 的 author/date/message 随工具变化，语义内容在 tree 不在 commit [1][18]。

### D2 顺序确定且进入身份；默认逐 delta 串行，批次只作验收分组

**决策**：顺序来源优先级：plan 的显式顺序提示 > 依赖拓扑序；拓扑序中同层就绪节点按 `(deliverable_id, work_uid, run_id)` 字典序打破平局。若 plan 声明若干成员相互独立，且**声明写集与实际 changed_files 都两两不相交**，可把它们放进同一批；批内按 `delta_id` 排序。批次只决定验收/失败定位的检查点，**不改变树构造**：每个 delta 仍依次以 merge commit 叠加。首期默认 `batch_size=1`，上限 8，只有 Work 策略显式开启才 >1。任何顺序、批次、recipe 变化都产生新 `composite_id`，旧验收不可迁移。

**理由**：合并不是可交换/可结合的：diff3 非幂等、不稳定 [50]；结构化合并的 AST 匹配非传递，工具/启发式会影响结果 [47]；同一文件的两种改动换顺序可能得到不同树。把顺序写进身份，才能重放、缓存和归属。批次能减少重复验收成本，但会放大失败定位与重复计费风险；业界默认也保守：Trunk batching 默认关闭、Mergify 默认 batch 1 [11][12]。

**依据**：[1][7][9][10][11][12][47][50]。

**反面证据与应对**：如果写集确实不相交，顺序可能不影响结果，固定顺序会造成"语义等价但 id 不同"的缓存 miss。应对：批内按 `delta_id` 规范排序；批与批之间仍按依赖顺序；不试图证明"语义等价"（不可判定）。GitHub 队列跳跃会整体重建、GitLab 只重建后缀 [9][10]：Kiana 借鉴"后缀可重算"，但顺序/recipe 变即新组合，不把后缀结果冒充同一组合。若 plan 的写集声明不完整，实际 changed_files 相交会强制拆批；语义检查再兜底。

**被否决的备选**：① 把 delta 当无序集合——反例是同一配置键/同一签名调用的两种假设，结果依赖顺序 [46][50]。② 默认大批次提速——失败归因与重复验收成本爆炸，且 Trunk/Mergify 的默认值是保守的 [11][12]。③ 每次动态重排求"最优"——不可复现，无法审计，缓存失效。

### D3 离树集成与不可变候选：`merge-tree` + `commit-tree` + candidate ref，用户工作区零写入

**决策**：集成在 `workspace-environment` 提供的独立集成仓库/工作树中进行。base 固定为 D1 的 base revision（含 dirty snapshot）。每个 delta 用：

`git merge-tree --write-tree --merge-base=<delta.base_sha> <parent_commit> <delta.result_commit>`

得到结果树，再用 `git commit-tree <tree> -p <parent_commit> -p <delta.result_commit>` 生成 merge commit；author/committer 身份与日期取 recipe 中的固定常量（例如 2000-01-01T00:00:00Z），不使用当前时间。候选 pin 到 `refs/kiana/integration/<work_uid>/<composite_id>`。每一步都重算 tree、核对 parents、回读 ref；不一致即 fail-closed，不发布候选。

禁止在用户工作区/用户 index 上执行合并或 apply。若 Git 版本不支持所需行为，或遇到 binary/submodule/rename 异常，退化为"临时集成工作树 + 逐路径 apply"，要求每个路径最终等于 P 或 M 的某一版本，写入后校验 `tree == expected`；失败即停止，记录 `apply_mode` 到 recipe。冲突时不生成候选 commit，只保留冲突报告；集成工作树丢弃。

**理由**：qwen-code 已证明离树 `merge-tree --merge-base`、冲突零写入、逐路径恢复、tree 校验是可行的 [7]；open-swe 用候选 ref + commit-tree + 回读校验 [1][4]；Claude Code/Codex 在无法确认工作区状态时 fail-closed [8]。用户工作区在并行 Worker 运行期间必须保持稳定，集成不能成为新的写冲突源。

**依据**：[1][4][7][8][54][55][51]。

**反面证据与应对**：`merge-tree` 的 rename/树处理随 Git 版本变化；recipe 必须记录 Git 版本与 merge driver，跨版本结果不同则 manifest 不同 [1][7]。现有 `apply_delta` 只校验 canonical root、先 root 后 nested、非事务，且 `apply_patch` 无 `--3way` [54]；因此集成绝不复用它，fallback 也逐路径校验、失败即停。固定日期会让候选提交时间看起来"很旧"：候选是机器 ref，不是主线；展示层用 manifest 的 `created_at_ms`，不用 commit date。

**被否决的备选**：① 直接在用户工作区 merge——阻塞用户、污染 dirty 状态、无法保证可回滚 [8][54]。② 以 `git apply --3way` 为主路径——当前实现没有 3way 且非事务 [54]，3way 仍然写工作树并可能留冲突标记。③ 把冲突提交成 jj 式 conflict commit——Git 工具链与验收门无法测试冲突树；冲突只能作为记录，候选必须是干净树 [15]。

### D4 冲突四分类；语义冲突"确定性检查可判冲突，模型只能降级为 Unknown"

**决策**：`ConflictKind = Text | Tree | Semantic | Policy`。Text 由 merge-tree 直接报告；Tree 覆盖 rename/delete、mode、submodule、symlink；Policy 覆盖受保护路径、写集越界、许可证/敏感路径、审批要求；Semantic 覆盖"Git 干净但组合后不成立"。

确定性语义检查（`SC-*`，可插拔）首期包含：① 接口签名 vs 调用点（Rust 优先用 rust-analyzer/LSP；无语言服务时用 plan 接口摘要 + 文本级调用点，标低置信）；② 迁移顺序（文件名序、重复序号、依赖声明）；③ 配置键互斥（同一环境同一 key 不同值）；④ 生成文件 vs 源文件（同一生成物被两个 delta 以不同内容生成）；⑤ 依赖版本冲突（同一 crate/包被改为不兼容版本）；⑥ 声明写集 vs 实际 changed_files 越界/相交。每个检查输出 `Pass | Conflict | Unknown | NotApplicable` + 证据 locator。

`semantic_status=Clean` 仅当所有适用检查 Pass 且无 Unknown；任一 `Conflict` 阻断；任一 `Unknown` 记为 `SemanticUnknown`。集成审查 Worker 只在 `semantic_status != Clean` 或存在无法归因的 Text 冲突时启动：只读、只拿 manifest + diff/hunk + 接口快照 + 失败证据（掩码上下文），输出带 locator 的 `Claim`；它可以把 Clean 降为 Unknown/ConflictCandidate，**不能把 Unknown 升为 Pass**，不能直接改代码；修复必须作为新 delta 走正常 Worker/验收。组合树上的测试由 acceptance-gate 执行，集成不宣称验收通过。

**理由**：SAM 只检出 9/28 语义冲突 [27]；静态 interference 高召回低精度，适合生成待裁决队列而非直接定罪 [28]；Verified Three-Way 证明干净合并会静默引入语义 bug [46]；LLM 解决率 <60%，judge 会放过 4/5 结构非法输出 [45][49]。确定性检查可审计、便宜、可复现；Unknown 是诚实状态，不能伪装成 Pass。学习式合并的准确率也只有 63–68% [29]；CONGRA 的 44,948 个真实冲突、34 个项目说明必须按冲突层级路由与统计 [30]。

**依据**：[27][28][45][46][49][59][60]。

**反面证据与应对**：静态检查精度低会误阻断。应对：只把少量高置信检查设为 `blocking`（如配置键互斥、重复迁移序号、写集越界），其余为 advisory；冲突报告必须带证据 locator；PM 可以改 recipe/拆 delta，但不能无记录地覆盖阻断；若策略允许覆盖，记录覆盖人/原因，并把验收上限降为 `Unverified`。语言覆盖有限：非 Rust 默认 Unknown，不宣称全语言检查 [28][46]。模型审查可能漏检：它只是提案者，Unknown 仍保留；集成审查的上下文用掩码而非全量轨迹，控制成本 [44]。

**被否决的备选**：① 只信 Git clean——被 Verified Three-Way 与 SAM 直接反驳 [46][27]。② 让 LLM judge 决定组合是否通过——judge 接受 4/5 无效输出，解决率 <60% [45][49][60]。③ 用全量测试全绿证明无语义冲突——SAM 的 9/28 说明测试覆盖不到 [27]。

### D5 失败隔离：只冻结肇事 delta；回滚=丢弃候选重建，不做主线 revert；计费按身份幂等

**决策**：失败分 `Conflicted(conflict)` / `CheckFailed(check)` / `BuildTestFailed` / `InfraFailed`。

- **肇事定位**：冲突路径经 D6 归属映射到 delta；若映射不唯一或失败只在组合树复现，在集成工作树上对 delta 集合做有界二分/差分（ddmin 思路），预算上限为 `min(2*ceil(log2(n))+4, policy.max_probes)` 次探针；每次探针是一个子组合（自己的 `composite_id`，可缓存）。找到最小失败子集后，标记 `DeltaCompositionStatus::RejectedInComposition { composite_id, reason, offender_set }`；找不到就 `offender_set=unknown`，冻结整批。
- **其他成员**：保持 `Submitted` / 单独验收有效状态；不作废、不重做、不重复计费。展示上明确"单独验收通过，但未进入本组合"。
- **回滚**：删除候选 ref、丢弃临时集成工作树；保留 CAS 中的 manifest/冲突/日志。重试从 base 重新构建，产生新组合。禁止对主线使用 `git revert -m` 回滚候选合并：它同时撤销两侧，后续重新合并会把改动带回来，且历史解释困难。
- **幂等计费/验收**：delta 验收键 `(run_id, artifact_digest, base_revision, acceptance_policy_digest)`；组合尝试键 `(work_uid, composite_id, attempt_no)`。相同的失败请求重试直接返回缓存结果，不再启动 Run/计费；修复是新 Run/新 delta。单独验收不能记作组合验收。

**理由**：open-swe 在 CandidateConflict 后只把肇事 PR 置 waiting_for_review，其他成员回队列 [3]；qwen 的冲突是持久状态、父工作区零写入 [7]；V8 回滚研究表明回滚判断常在不完整信息下做出 [52]，所以保留产物、重建优于猜测性 revert。重复计费/重复验收是并行 Work 的直接成本风险，必须用身份键消除。

**依据**：[3][4][5][7][40][52][55][62]。

**反面证据与应对**：ddmin 假设失败单调，flaky 测试会破坏单调性 [40]；Kiana 全量测试有已知 flaky 用例 [53]。应对：验收命令尽量确定性、失败重试策略显式、记录 flake；非单调时退回直接冲突证据，不强行归因。只冻结一个 delta 可能错过多 delta 交互：支持 `offender_set` 大小 >1；最小子集是"证据"，不是"责任判决"。保留其他成员"单独验收有效"可能让用户误以为组合已通过：UI/报告必须区分 `standalone_accepted` 与 `composite_accepted`，验收门只读组合状态。

**被否决的备选**：① 整批作废、所有 Worker 重做——浪费已验收成果、重复计费；open-swe/qwen 的做法相反 [3][7]。② 用 `git revert -m` 回滚候选合并——对 merge commit 语义错误，且后续重合并会复活改动 [51]。③ 无限自动重试——预算失控；必须有 attempts 上限并把失败暴露给 PM。

### D6 来源归属：组合侧表 path→span→delta，行级优先、二进制/重命名降级，回归用 `rebuild_without` 验证

**决策**：在每一步合并后，对 `parent_tree` 与 `result_tree` 做逐文件 diff（Git plumbing，`--unified=0` 解析 hunk header，不引入新 diff 依赖）。结果文件中未变化的区域沿用上一步的归属；变化区域归属当前 delta。存储 `ProvenanceEntry { composite_id, path, result_blob, level, spans[] }`，`SpanAttribution { start_line, end_line, delta_id, run_id, work_uid, base_blob, confidence }`，行号按结果文件 1-based 闭区间。二进制、重命名、生成文件、超大文件降级为 `File` 或 `Unknown`，并写 `confidence=Ambiguous/Unknown`。

归属侧表放 CAS，按 `(composite_id, result_blob)` 建索引，不写进源码/提交 trailer。证据 locator（`path:line` + blob OID）解析时先校验 blob；blob 不匹配则返回 Unknown。回归定位：由失败测试/证据得到 locator → 查 spans 得候选 delta 集合 → 用 `rebuild_without(delta)`（在集成工作树中从 manifest 去掉该 delta 重新组合）验证失败是否消失；只有验证通过才报告"由该 delta 引入"，否则报告候选集/不确定。

**理由**：用户明确要求"每个文件/hunk 来源归属到 Run/Worker，出现回归时定位并只回退该来源"。git blame/SZZ 只能给定位器，不能给因果 [39]；`rebuild_without` 是确定性的反事实检验。归属必须支持"只回退某来源"，否则只能整批回滚。

**依据**：[39][40][1][7][18][37]。

**反面证据与应对**：行级归属在移动/复制/格式化 churn 下会歧义；标记 `Ambiguous`，必要时退到 hunk/file 级，不假装精确。两个 delta 改同一行通常应已是冲突；若工具自动合并，归属标两者并降低 confidence。大文件逐行映射成本高：设行数/文件大小上限，超限降级 file 级。`rebuild_without` 需要额外组合，成本高：缓存子组合、限制一次回归最多验证 K 个 delta、按嫌疑排序。把归属写进源码注释/提交 trailer 会污染产物字节并破坏身份，禁用。

**被否决的备选**：① 只存文件级归属——回答不了 hunk 级回退，不满足用户要求。② 用 LLM 判断"这行是谁写的"——非确定、不可审计。③ 用 `git blame` 直接当因果——blame 只给最后修改者，不处理合并/重构 [39]。

### D7 集成是受调度、受预算、可取消的 Run；角色 `integrator`，单写者 lane

**决策**：集成以 `RunRole::Integrator`（字符串 `"integrator"`）执行，经 work-scheduler 的 `AdmissionRequest` 准入：`lane=integration`，同一 Work 同时最多一个集成 Run（单写者），携带 `owner_epoch`/`fence`；`idempotency_key = sha256(work_uid || composite_id || attempt_no)`。预算在 dispatch 前预留，集成有独立预算（合并操作 + 可选审查 Worker + 可选探针），不能静默消耗 Worker 预算；预算不足时按调度器语义 Queue/Degrade，不绕过。

审批与权限：集成只写集成仓库/对象库/候选 ref，不写用户分支或工作区；如果集成需要运行构建/测试命令，按正常 Run 的 sandbox/permission 策略审批。把候选落到用户工作区是**另一个显式步骤**（由 work 生命周期/workspace-environment 执行），不属于本模块。取消用 `CancellationToken` 沿调用链传递；取消后不发布候选、不写 `composed`，保留 CAS 审计，迟到的完成被 fence 拒绝。

输出 `IntegrationOutcome { manifest, candidate_ref, result_tree, conflicts, semantic_status, provenance_digest, log_digest, usage, repair }`；**不输出"完成/已接受"**。

**理由**：集成可能很贵（合并、检查、探针、审查），且会写候选 ref；如果绕过调度，就没有预算、并发控制、取消与审计。qwen 的 lease/fence、open-swe 的准入快照与尝试上限都说明集成需要租约/幂等 [2][5][7]；多 agent 的 token 与协调成本是真实的 [34][42]，不能默认再开自由模型回路。

**依据**：[2][5][7][10][11][34][42][44]。

**反面证据与应对**：审查 Worker 增加 token；默认只在非 Clean 时启动，且用掩码上下文 [44]，主路径是确定性检查。审批过重会拖慢：集成仓库写入可由策略自动批准，用户可见的落地仍审批；审批决定与 fence 一起记录。单写者 lane 可能成为吞吐瓶颈：同一 Work 的集成本质串行；不同 Work 可并行，调度器按 lane 管理。

**被否决的备选**：① PM 内联执行合并——无 fence/预算/审计，污染 PM 上下文，不可重放。② 每个组合新开一个 Work——所有权与账本割裂，违背"同一 Work 持续组织"的产品方向。③ 多个集成 Run 并发写同一候选——lost update；必须单写者 + epoch/fence。

### D8 与验收交接：`ComposedCandidate` + `manifest_digest`；`tested_sha` 与 `accepted_sha` 分离；任何输入变化整批失效

**决策**：向 acceptance-gate 输出与 16 号模块 D6 对齐的结构：

`ComposedCandidate { base: Revision, members: Vec<MemberBinding>, merge_order: Vec<String>, compose_tree_hash, manifest_digest, candidate_ref, semantic_status }`，其中 `MemberBinding { work_uid, run_id, head_sha, artifact_digest }`，`merge_order` 为按应用顺序排列的 `delta_id` 十六进制串（与 16 号模块 D6 的字段类型一致）。

验收门冻结候选 ref/tree；`tested_sha` 是实际检出并受检的 commit/tree；`accepted_sha` 只由验收门写。集成不写 `Accepted/Rejected`。base、任一成员、顺序、recipe、环境/工具链摘要任一变化 → 新 `composite_id`，旧验收不可迁移；测试证据缓存键必须含 `(composite_id, candidate_tree, receipt_digest)`，精确命中才复用。`semantic_status=Conflict` 阻断；`Unknown` 使验收上限为 `Unverified(SemanticConflictUnknown)`；`Clean` 也只是"未发现冲突"，不是"无语义冲突"的证明。

**理由**：用户明确"提交≠验收、验收绑定受检产物、组合工作要在组合版本上验收"；open-swe 把 `tested_sha` 与 `accepted_sha` 分开 [4]；SAM/Verified Three-Way 说明干净不等于语义正确 [27][46]。每个 delta 在自己的 base 上满足不变量，不等于组合后全局不变量成立——这是集成版的 write skew 类比，隔离级别/可串行化思想要求组合树重新验证跨 delta 不变量 [31][32]。严格失效避免"旧证据验收新版本"。

**依据**：[4][27][45][46][55][57][37]。

**反面证据与应对**：严格失效会增加重复测试成本。应对：批次/后缀减少重算、精确树缓存、并行 Worker 的单独验收只作为成员证据不用于组合；但绝不把通过结果跨身份复用 [9][11]。验收门可能在实际测试时发现工作树与候选树不一致（dirty test workspace）：测试前后校验 tree hash，不一致即作废本次验收。`semantic_status=Clean` 被误读为"已证明"：报告文案与 API 命名都要写"no known conflict"，并保留 Unknown 的原因列表。

**被否决的备选**：① 复用单个 Worker 的单独验收作为组合验收——正是用户要避免的失败模式 [57]。② 用 `AcceptanceReport.workdir` 字符串绑定——现有实现只绑定 workdir，路径可变、不可重放 [55]。③ 集成直接写 accepted 状态——违反验收门唯一写者，审计不可信。

### D9 持久化：manifest/provenance 入 CAS，账本只存指针与状态机，epoch/fence 幂等

**决策**：CAS（复用 workspace-environment 的 artifact store 或 `kiana-evidence`）存 manifest、冲突报告、provenance、逐步日志，按摘要寻址。Work 账本只存 `CompositeRecord { composite_id, work_uid, base_commit, member_ids, recipe_digest, result_tree, candidate_ref, state, epoch, manifest_digest, provenance_digest?, conflict_report_digest?, integration_run_id?, created_at_ms, updated_at_ms }`。

状态机：`created → composing → composed | conflicted | failed | cancelled`；`composed → submitted → accepted | rejected | superseded`；`conflicted|failed → repair_requested → superseded | abandoned`。所有转移用 `compare_and_set(record_id, expected_state, expected_epoch)`；只有 acceptance-gate 能写 `accepted/rejected`；集成最多写到 `composed`。新组合只有在被接受或显式放弃后才 supersede 旧组合，不能静默覆盖。

账本 schema 采用**加法式**扩展：work_records v2 增加可选 `composites` map（key=`composite_id`），旧记录读取时默认空，不重写历史；新字段全部经 `kiana-json`（`stringify`/`sort_js_keys`/`format_js_number`）序列化，字节稳定；`schema_version` 显式。

**理由**：manifest/provenance 可能很大，塞进账本会造成写放大与格式不稳定；CAS 天然去重、可审计。open-swe 的 durable receipt、qwen 的 durable row states 都说明"状态在账本、内容在存储"的分层 [1][4][7]；SLSA provenance 也把内容与引用分开 [41]。加法式迁移符合 Kiana 已持久化数据必须可迁移/可回滚的约束。

**依据**：[1][4][7][41][58][57]。

**反面证据与应对**：CAS 与账本两阶段写可能不一致。应对：先写 CAS，再写账本指针；启动时校验指针摘要，孤儿 CAS 条目按保留期 GC；绝不先写账本后写 CAS。状态机复杂：用小的 `CompositionState` + CAS 转移测试覆盖非法转移；不允许状态回退。旧账本迁移风险：加法式、feature flag、只读旧记录；不改变旧字段语义。

**被否决的备选**：① 把 manifest/大 patch 直接塞进 work_records JSON——膨胀、写放大、格式不稳定，违反 kiana-json 的稳定字节目标 [58]。② 用文件路径当 CAS key——不可移植、不可重放；必须内容摘要。③ 允许 `accepted → composing` 回退——审计污染；用 supersede 新记录表达。

### D10 增量复用只认完整 recipe 与已核验前缀；默认全量重建，通过结果不跨组合复用

**决策**：缓存键就是 `composite_id`（完整 manifest 摘要）。精确命中且候选 ref/tree 仍存在并通过校验时，直接返回缓存结果。前缀复用是 opt-in：`recipe.allow_prefix_reuse = VerifiedPrefix` 时才允许从"同 base、同前 k 个 delta、同 recipe、且缓存前缀树等于新 manifest 第 k 步记录树"的前缀继续；后续步骤仍逐步计算，最终树必须与全量重建一致（测试断言），provenance 按步从 CAS 复用或重算。默认 `FullRebuild`。

失败结果可在**完全相同**的 key 下复用（ReturnCachedFailure），通过结果绝不复用到不同 `composite_id`；单个 delta 的单独验收通过不等于组合通过。前缀复用一旦发现树/归属不一致，丢弃缓存、全量重建并记录事故。

**理由**：增量正确性依赖完整依赖追踪：Skyframe 未注册读取不安全 [21]；rustc 红绿需要按序读取并比较结果哈希 [22]；Differential Dataflow/Noria 需要时间戳与键 [23][24]；TVCache 用全历史 key [25]。Kiana 现在没有可靠的 delta 依赖图，直接增量会把"没变"的假设变成错误复用。Trunk 只复用失败、不复用通过 [11]，说明"通过不可跨版本挪用"是工程共识。

**依据**：[9][11][20][21][22][23][24][25]。

**反面证据与应对**：前缀复用可能因 merge 工具非确定性或环境差异而错误；recipe 固定工具/版本/环境，复用前后都校验树，不一致即全量重建并告警。全量重建成本高：用批次、后缀重算、精确缓存和并行 Worker 抵消；评测里单独度量 `integration_overhead`。跨 Git 版本复用 result tree 不可靠：recipe 含 Git 版本，版本变即新组合 [1][19]。

**被否决的备选**：① 以"每个 delta 已单独验收"推断组合通过——SAM/Verified Three-Way 直接反驳 [27][46]。② 以写集不相交推断组合安全——静态写集不完整，需要语义检查/测试 [28]。③ 跨 Git 版本/跨环境复用结果树——算法与环境差异不可控 [1][19]。

## 数据结构与接口草图（Rust 风格伪代码即可）

Rust 风格伪代码；所有进入磁盘/模型/协议流的 JSON 必须经 `kiana-json`，禁止 `serde_json`。

```rust
use std::rc::Rc;
use kiana_core::CancellationToken;
use kiana_json::Value as JsonValue;

pub type Digest = [u8; 32];   // sha256(canonical kiana-json bytes)
pub type GitOid = String;     // 40/64 hex；算法由 recipe 记录

pub struct BaseRevision {
    pub commit: GitOid,
    pub tree: GitOid,
    pub kind: BaseKind,
    pub workspace_revision_digest: Digest, // 14-workspace-environment 的 revision 摘要
}

pub enum BaseKind {
    Committed,
    DirtySnapshot {
        snapshot_ref: String,          // refs/kiana/integration/<work_uid>/base-<short>
        pre_snapshot_revision: String, // 现有 git:<sha>(+dirty) 仅作展示/历史
        included_ignored: bool,
    },
}

pub struct DeltaRef {
    pub delta_id: Digest,            // 内容摘要，不绑定 commit SHA（类似 Change-Id）
    pub work_uid: String,
    pub run_id: String,
    pub worker_id: Option<String>,
    pub artifact_digest: Digest,
    pub head_sha: GitOid,
    pub base_sha: GitOid,
    pub result_commit: GitOid,
    pub changed_files: Vec<String>,
    pub write_set_digest: Digest,
    pub receipt_digest: Digest,
}

pub struct IntegrationRecipe {
    pub schema_version: u16,
    pub merge_driver: MergeDriver,
    pub order_policy: OrderPolicy,
    pub batch_policy: BatchPolicy,
    pub conflict_policy: ConflictPolicy,
    pub env_digest: Digest,
    pub toolchain_digest: Digest,
    pub policy_digest: Digest,
    pub commit_identity: CommitIdentity,
    pub allow_prefix_reuse: bool,
}

pub enum MergeDriver {
    Git { executable: String, version: String, algorithm: String }, // algorithm: ort/recursive
    KianaApply { version: String },
}

pub struct CommitIdentity {
    pub name: String,
    pub email: String,
    pub epoch_seconds: i64, // 常量，如 946684800；不使用当前时间
    pub timezone: String,    // 如 "+0000"
}

pub struct OrderPolicy {
    pub source: OrderSource,          // PlanHint | Topological | BatchSorted
    pub tie_break: Vec<String>,       // 如 ["deliverable_id","work_uid","run_id"]
}

pub struct BatchPolicy {
    pub target_size: u16,             // 首期默认 1
    pub max_size: u16,                // 首期 8，仅策略显式开启
    pub max_wait_ms: u64,
    pub failure_bisect: bool,
    pub max_probes: u16,
}

pub struct ConflictPolicy {
    pub blocking_checks: Vec<CheckId>,
    pub allow_policy_override: bool,  // 覆盖必须留痕，且验收上限降为 Unverified
}

pub struct CompositeManifest {
    pub base: BaseRevision,
    pub deltas: Vec<DeltaRef>,        // 应用顺序
    pub batches: Vec<BatchBoundary>,  // 只影响验收/失败定位，不影响树构造
    pub recipe: IntegrationRecipe,
    pub plan_digest: Digest,
    pub merge_node: Option<DeliverableId>,
}

impl CompositeManifest {
    pub fn canonical_json(&self) -> JsonValue { /* 全部键经 kiana-json 规范化 */ }
    pub fn composite_id(&self) -> Digest {
        sha256(kiana_json::stringify(&self.canonical_json()).as_bytes())
    }
}

pub struct BatchBoundary { pub after_index: u32, pub id: Digest }

pub struct CompositionResult {
    pub composite_id: Digest,
    pub base: BaseRevision,
    pub steps: Vec<StepRecord>,
    pub result_tree: GitOid,
    pub candidate_commit: GitOid,
    pub candidate_ref: String,        // refs/kiana/integration/<work_uid>/<composite_id>
    pub semantic_status: SemanticStatus,
    pub conflicts: Vec<Conflict>,
}

pub struct MemberBinding {
    pub work_uid: String,
    pub run_id: String,
    pub head_sha: GitOid,
    pub artifact_digest: Digest,
}

// 与 16-acceptance-gate 的 ComposedCandidate 对齐；base 用 14 的 Revision。
pub struct ComposedCandidate {
    pub base: Revision,
    pub members: Vec<MemberBinding>,
    pub merge_order: Vec<String>,     // delta_id hex，按应用顺序
    pub compose_tree_hash: GitOid,
    pub manifest_digest: Digest,
    pub candidate_ref: String,
    pub semantic_status: SemanticStatus,
}

pub struct StepRecord {
    pub index: u32,
    pub delta_id: Digest,
    pub parent_tree: GitOid,
    pub parent_commit: GitOid,
    pub result_tree: GitOid,
    pub merge_commit: GitOid,
    pub apply_mode: ApplyMode,
    pub conflict_paths: Vec<String>,
}

pub enum ApplyMode { MergeTree, WorktreePathApply { verified: bool } }

pub struct Conflict {
    pub kind: ConflictKind,
    pub paths: Vec<String>,
    pub deltas: Vec<Digest>,          // 证据指向的 delta；可为空
    pub check_id: Option<CheckId>,
    pub evidence: Vec<EvidenceRef>,   // 15-receipt-evidence 的 locator
    pub blocking: bool,
    pub summary: String,
}

pub enum ConflictKind { Text, Tree, Semantic, Policy }

pub enum SemanticStatus {
    Clean,
    Unknown { reasons: Vec<CheckId> },
    Conflict { checks: Vec<CheckId> },
}

pub struct IntegrationOutcome {
    pub manifest: CompositeManifest,
    pub result: CompositionResult,
    pub provenance_digest: Digest,
    pub log_digest: Digest,
    pub usage: IntegrationUsage,
    pub repair: Option<RepairRequest>,
}

pub struct RepairRequest {
    pub repair_id: Digest,
    pub composite_id: Digest,
    pub kind: RepairKind,             // ReviseDelta | Reorder | SplitDelta | DropDelta | ChangeRecipe
    pub offender_set: Vec<Digest>,    // 可为空 = unknown
    pub minimal_failure: Option<FailureEvidence>,
    pub evidence: Vec<EvidenceRef>,
    pub suggested_assignee: Option<String>,
}

pub struct ProvenanceEntry {
    pub composite_id: Digest,
    pub path: String,
    pub result_blob: GitOid,
    pub level: ProvenanceLevel,
    pub spans: Vec<SpanAttribution>,
}

pub struct SpanAttribution {
    pub start_line: u32,              // 1-based inclusive
    pub end_line: u32,
    pub delta_id: Digest,
    pub run_id: String,
    pub work_uid: String,
    pub base_blob: GitOid,
    pub confidence: AttributionConfidence,
}

pub enum ProvenanceLevel { Hunk, File, Unknown }
pub enum AttributionConfidence { Exact, Ambiguous, Unknown }

pub struct CompositeRecord {
    pub composite_id: Digest,
    pub work_uid: String,
    pub base_commit: GitOid,
    pub member_ids: Vec<Digest>,
    pub recipe_digest: Digest,
    pub result_tree: GitOid,
    pub candidate_ref: String,
    pub state: CompositionState,
    pub epoch: u64,
    pub manifest_digest: Digest,
    pub provenance_digest: Option<Digest>,
    pub conflict_report_digest: Option<Digest>,
    pub integration_run_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

pub enum CompositionState {
    Created,
    Composing,
    Composed,
    Conflicted { offender_set: Vec<Digest> },
    Failed { reason: FailureKind },
    Cancelled,
    Submitted,
    Accepted { accepted_sha: GitOid, receipt_digest: Digest },
    Rejected { report_digest: Digest },
    Superseded { by: Digest },
    RepairRequested { repair_digest: Digest },
}

pub struct ComposeRequest {
    pub work_uid: String,
    pub merge_node: Option<DeliverableId>,
    pub base: BaseRevision,
    pub deltas: Vec<DeltaRef>,
    pub recipe: IntegrationRecipe,
    pub budget: IntegrationBudget,
    pub attempt_no: u32,
    pub repair_of: Option<Digest>,
}

pub trait ChangeIntegration {
    fn plan_batches(
        &self,
        plan: &PlanMergeView,
        deltas: &[DeltaRef],
        recipe: &IntegrationRecipe,
    ) -> Result<Vec<BatchPlan>, IntegrationError>;

    async fn compose(
        &self,
        req: ComposeRequest,
        cancel: CancellationToken,
    ) -> Result<IntegrationOutcome, IntegrationError>;

    fn locate(
        &self,
        composite: &CompositeRecord,
        locator: &Locator,
    ) -> Result<Vec<Attribution>, AttributionError>;

    async fn rebuild_without(
        &self,
        composite: &CompositeRecord,
        exclude: &[Digest],
        cancel: CancellationToken,
    ) -> Result<IntegrationOutcome, IntegrationError>;
}
```

集成事件（写入 Work ledger 的 event 流，全部 kiana-json）：

```rust
pub enum IntegrationEvent {
    CompositionStarted { composite_id: Digest, manifest_digest: Digest, run_id: String },
    StepCommitted { composite_id: Digest, index: u32, delta_id: Digest, tree: GitOid },
    ConflictFound { composite_id: Digest, conflict: Conflict },
    SemanticStatus { composite_id: Digest, status: SemanticStatus },
    CompositionFinished { composite_id: Digest, result_tree: GitOid, candidate_ref: String },
    CompositionFailed { composite_id: Digest, reason: FailureKind, offender_set: Vec<Digest> },
    RepairRequested { composite_id: Digest, repair_digest: Digest },
}
```

## 与其他模块的接口

接口命名与并行产出的兄弟模块文档对齐（06/10/14/15/16/22）[64]。

| 模块 | 方向 | 契约 | 失败/边界语义 |
|---|---|---|---|
| plan-task-graph（06） | 输入 | `PlanMergeView { node: DeliverableId, members: Vec<DeliverableId>, deps, declared_write_set, interface_summary, order_hint }`；plan 只表达依赖/接口/写冲突，不决定 merge 算法 | 没有 Merge 节点时，本模块生成单 delta 的退化组合；plan 写集不完整时以实际 changed_files 与语义检查为准 |
| workspace-environment（14） | 双向 | 提供 `snapshot_base`（dirty 快照）、`create_integration_workspace`、`pin_ref`、`verify_tree`、`discard`、`WorkspaceRevision`；本模块返回 `MergeOutcome` + manifest | 租约/fence 由 14 管；本模块不直接操作 Git 之外的环境；冲突返回记录而非自动落地；组合工作按 14 D11 重新 stamp/验收 |
| receipt-evidence（15） | 双向 | 输入 Worker 的 `artifact_digest` 与 locator；输出 `IntegrationEvidence { composite_id, candidate_tree, provenance_digest, conflict_report_digest, log_digest }` 入 CAS | 只接受精确 locator/摘要；不用摘要替代原文；证据 blob 不匹配则 Unknown |
| acceptance-gate（16） | 输出/输入 | 输出 `ComposedCandidate` + `manifest_digest` + `semantic_status`；验收门调用 `verify_composed` 并返回 verdict；`tested_sha`/`accepted_sha` 由门记录 | 门是 `Accepted/Rejected` 唯一写者；base/member/order/recipe 任一变化整批失效；Unknown 最多 `Unverified` |
| work-scheduler（10） | 双向 | 发 `AdmissionRequest`（role=integrator，lane=integration，idempotency_key，budget，priority，termination），收 `LaunchGrant`（fence/lease） | 单写者 lane；预算不足 Queue/Degrade；取消用 CancellationToken；迟到完成被 fence 拒绝 |
| worker-delegation（07） | 输入/输出 | 输入 `WorkerReceipt`（最多 `Submitted`，含 artifact/head/base/evidence）；输出 `RepairRequest` 给 PM/计划，不直接指挥 Worker | Worker 不能自报 `Accepted`；修复必须走新 Run/新 delta；本模块不内联改代码 |
| eval-and-gates（22） | 输出 | 发组合事件/指标：成功率、返工率、误判完成、归属精度、开销、重复计费 | 三臂评测同 DeepSeek/同快照/同验收；组合臂与单 Worker 臂可比 |
| kiana-session 账本 | 输出 | 通过适配器写 `CompositeRecord` 指针与 `IntegrationEvent`；不把大对象写进 `work_records` | 加法式 schema；旧记录默认空；状态 CAS + epoch |
| permissions/sandbox | 双向 | 集成工作树中的命令按正常 Run 策略审批；候选 ref 写入由策略决定是否自动批准；落地到用户工作区另行审批 | 权限拒绝即失败，不降级为"跳过检查" |
| CLI/TUI | 输出 | `/work integration status`、`show`、`retry`、`explain <composite_id>`；显示 manifest、冲突、归属、验收状态 | 只读展示；`retry` 生成新 attempt；不提供"强制通过" |

**时序**：PM 形成 Merge 计划 → `scheduler.admit(integrator)` → grant/fence → `snapshot_base` → `compose`（离树逐步）→ 冲突/语义检查 → `ComposedCandidate` → `gate.verify_composed` → `accepted/rejected` →（仅 accepted 且用户批准）workspace-environment 落地。任何一步失败都回到 PM/计划，不自动越过验收门。

## Kiana 现状差距与落地切入点

| 现状 | 位置 | 差距 | 落地切入点 |
|---|---|---|---|
| `WorkspaceDelta { root, tracked_patch, untracked_patch, nested, changed_files }` | `crates/kiana-session/src/subagent/isolation.rs:860` | 没有 `base_sha`、`delta_id`、`artifact_digest`、`result_commit`，无法三方合并或重放；也没有行级归属 | 新 crate `kiana-integration` 定义 `DeltaRef`/`CompositeManifest`；`kiana-session` 适配器把现有 delta 映射为 `legacy_unpinned`（缺 base 时禁止自动组合，必须先重算） |
| `apply_delta` 只校验 canonical root，先 root 后 nested；`apply_patch` 无 `--3way` | `isolation.rs:1379-1404`、`1414-1438` | 非事务，失败会留下部分应用；不能作为组合主路径 | 组合不使用 `apply_delta`；`kiana-workspace` 提供离树 merge/逐路径 fallback；`apply_delta` 仅保留单 delta 落地，并补前置校验/失败清理 |
| `AcceptanceReport { leaves, status, unchecked, workdir }` | `crates/kiana-session/src/acceptance.rs:112` | 只绑定 workdir 字符串，不绑定组合树/manifest；路径可变、不可重放 | `kiana-acceptance` 的 `verify_composed` 绑定 `ComposedCandidate`；旧 `workdir` 仅展示；`AcceptanceReport` 增加可选 `composite_id`/`candidate_tree` 字段（加法式） |
| `WorkResult { ..., acceptance, evidence, isolation, ... }` | `crates/kiana-session/src/subagent/work.rs:458` | 没有 `composite_id`/`candidate_ref`/组合状态；Worker 结果无法指向组合 | 账本适配器增加可选字段；`WorkResult` 保持向后兼容，组合信息放 `CompositeRecord` 并让回执引用 |
| `git_workspace_revision` 返回 `git:<sha>` 或 `git:<sha>+dirty` | `crates/kiana-session/src/agent_session/work_lifecycle.rs:628` | `+dirty` 是展示字符串，不是内容摘要；不含环境/工具链/搜索范围 | D1 的 dirty snapshot + recipe 摘要；workspace revision 用 14 的 Merkle 摘要；`+dirty` 只作 UI 提示 |
| Work v2 记录只有 `works`/`runs` 等，无 artifact/composite | `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:33` | 没有组合版本、候选 ref、验收绑定 | 账本加法式增加 `composites` map + 事件；`schema_version` 显式；旧记录读取默认空 |
| `ContextRevision` 不含 workspace/composite 绑定 | `crates/kiana-session/src/work_context.rs:717` [61] | PM/审查上下文无法知道"在审哪个组合" | Integrator Run 的 context 带 `composite_id`/manifest digest；PM 只拿到候选摘要 + locator；不把候选树绑定到 PM 上下文 |
| 没有 `integrator` 角色/lane；没有集成 crate | 当前 workspace 无 `kiana-integration`；现有 WP01–WP08 计划未包含 [63] | 集成无调度、预算、取消、审计 | 新增 `crates/kiana-integration`（lib），`RunRole`/lane 扩展；与 10/14/15/16 的 trait 对接；若兄弟 crate 未落地，先用 trait + Git CLI 实现，禁止跨 crate 反向依赖 |
| 组合 JSON 可能误用 `serde_json` | 仓库规范 `ARCHITECTURE.md` §3.2/§4.3 | 字节不稳定，破坏 digest/重放 | manifest/provenance/state/event 全部 `kiana-json::stringify`/`sort_js_keys`/`format_js_number`；CI 静态检查 `kiana-integration` 不依赖 `serde_json` 直写 |
| 没有候选 ref/GC 策略 | 无 | 不可变候选无法审计/清理 | `refs/kiana/integration/<work_uid>/<composite_id>`；accepted 保留，未引用按保留期 GC；GC 前检查验收/证据引用 |
| 没有集成测试/ fixture | 无 | 无法证伪 | `crates/kiana-integration/tests/` 用临时 Git 仓库 + insta 快照；固定 `GIT_CONFIG_NOSYSTEM`、固定 Git 版本矩阵 |

**落地阶段**：

- **P0（身份与离树组装）**：`kiana-integration` crate、`CompositeManifest`/`DeltaRef`、canonical kiana-json、dirty snapshot、`merge-tree`/`commit-tree`、候选 ref、回读校验。依赖 14 的 workspace 接口；若未就绪，用 `CompositionVcs` trait 的 Git CLI 实现，14 落地后替换。
- **P1（冲突与语义检查）**：冲突四分类、`SC-*` 确定性检查、`semantic_status`、冲突报告、`ComposedCandidate` 交接；接 16 的 `verify_composed`。
- **P2（归属与回滚）**：provenance 侧表、locator 解析、`rebuild_without`、失败隔离 + `RepairRequest`。
- **P3（调度与预算）**：`integrator` 角色、`AdmissionRequest`/`LaunchGrant`、单写者 lane、取消/fence、集成预算、审批衔接。
- **P4（复用与评测）**：精确缓存、`VerifiedPrefix`、批次/二分、CLI/TUI、三臂评测指标。

**明确不做**：不在本模块新增依赖版本；不升级现有依赖；不把 `cargo fmt` 作为修改手段；不在 `kiana-integration` 里直接依赖 `kiana-session`（避免环），适配器放 `kiana-session`。

## 验证与评测

### 确定性测试（`cargo nextest run -p kiana-integration`）

1. `manifest_digest_is_canonical`：同一 manifest 用不同插入顺序/不同绝对路径构造，digest 相同；改动字段顺序不影响；快照 `insta` 固定字节。
2. `manifest_changes_on_recipe_order_or_env`：分别改顺序、Git 版本、env/toolchain digest、batch 边界，`composite_id` 都变化；改成员 `artifact_digest` 也变化。
3. `dirty_base_snapshot_semantics`：临时仓库中修改 tracked 文件 + 新增 untracked + 创建 ignored 文件；断言快照包含前两者、默认排除 ignored；用户 index/status 不变；snapshot ref 存在且可读。
4. `compose_leaves_user_workspace_untouched`：记录 HEAD/index hash/`git status --porcelain`/文件 mtime；执行 3 delta 组合；断言全部不变，候选 ref 指向预期树，重复回读一致。
5. `text_conflict_zero_writes`：两个 delta 改同一行；断言 `Conflicted`、无候选 ref、冲突路径准确、用户工作区零写入、集成工作树已丢弃。
6. `order_sensitivity_and_identity`：构造 A/B 两 delta，A→B 与 B→A 结果树不同；断言 plan 顺序被遵守、两个 `composite_id` 不同、切换顺序必须新组合。
7. `semantic_checks_migration_config_interface`：fixture 分别制造重复迁移序号、同配置键不同值、签名变更 + 旧调用点；断言对应 `CheckId` 为 `Conflict`/`blocking`，模型审查不能清除。
8. `unknown_caps_acceptance`：不可解析语言/动态配置使某检查 `Unknown`；断言 `semantic_status=Unknown`，mock gate 只能返回 `Unverified(SemanticConflictUnknown)`。
9. `failure_isolates_offender`：3 delta 中 B 冲突；断言 A/C 仍 `Submitted`、B 为 `RejectedInComposition`、无重做、账本/计费各一次；`offender_set` 准确。
10. `rollback_by_rebuild_not_revert`：组合失败后主线 ref 不变、候选 ref 删除；修复 B 后重新组合得到新 `composite_id`；全程无 `git revert` 调用。
11. `provenance_line_and_rebuild_without`：3 delta 改不同区域，逐行归属唯一；binary/rename 降级 `File`；`rebuild_without(B)` 移除 B 的行并使对应测试失败消失；两 delta 改同一行时标 `Ambiguous`。
12. `retry_idempotent_no_double_charge`：同一 `ComposeRequest` 连续两次；第二次返回缓存结果；只启动一个 Run、只记一次账；换 attempt 才新计费。
13. `cancellation_leaves_no_candidate`：在步骤中途取消；状态 `Cancelled`、无候选 ref、临时工作树清理；迟到的提交被 fence 拒绝。
14. `prefix_reuse_equals_full_rebuild`：8 delta 全量 vs 前缀缓存 + 后续；结果树与 provenance digest 相同；篡改缓存前缀后强制全量并告警。
15. `single_writer_admission`：同一 Work 两个集成请求；第二个排队；相同 idempotency key 去重；不同 Work 可并行。
16. `kiana_json_only`：静态检查 crate 依赖与代码路径，确认持久化/协议 JSON 不经 `serde_json`；字节 golden 稳定。

测试环境：临时目录 + 真实 Git CLI；固定 `GIT_CONFIG_NOSYSTEM=1`、`GIT_AUTHOR_*`/`GIT_COMMITTER_*` 由 recipe 覆盖；Git 版本矩阵（至少当前主力版本 + 一个旧版本）验证 recipe 记录；时间相关测试用可注入时钟，不 sleep；flaky 用例单独标记并记录到 `TEST-LEDGER.md` [53]。

### 评测指标（与 22 号模块对接）

- `composite_acceptance_rate` = accepted composites / composed composites。
- `false_completion_rate` = "组合报告 Clean/完成但验收 Rejected" / (accepted + rejected)；必须与单 Worker 臂同定义比较。
- `rework_rate` = 每个 accepted deliverable 的组合尝试次数；`repair_rounds` = 修复派工轮数。
- `semantic_conflict_precision/recall`：在自建 seeded 语义冲突集上按 `CheckId` 统计；阻断检查要求 precision 高（误阻断会直接伤害吞吐），advisory 检查看 recall。
- `attribution_precision/recall`：注入已知回归，比较报告候选 delta 与真实引入 delta；`Unknown/Ambiguous` 单独统计，不混入准确率。
- `integration_overhead` = integrator token/耗时 ÷ 全 Work token/耗时；以及每个 accepted deliverable 的集成耗时。
- `duplicate_charge_ratio` = 重复计费次数 / 总计费次数；目标 0（由身份键保证）。
- `stale_acceptance_incidents` = 跨 `composite_id` 复用验收证据的次数；目标 0。
- `reproducibility_rate` = 同 recipe/环境重复组合得到相同结果树的比例；环境不同的样本单列，不混算。
- `unsupported_rate`：无法自动组合（语言/子模块/LFS/超大文件）的比例；必须显式暴露，不能算成功。

**三臂评测**（同 DeepSeek、同仓库快照、同验收）：单 Agent / PM + 单 Worker / PM + 按需并行。报告独立验收率、误判完成率、总 token、wall-clock。**证伪条件**：若 PM+并行在独立验收率上不高于 PM+单 Worker，且误判完成率不更低，则"并行组合"的产品假设不成立；若 `integration_overhead` 超过并行节省的 Worker 时间，则默认回到串行/单 Worker。该结论由数据决定，不预设通过。

## 未解决风险

1. **语义检查覆盖不足导致 Unknown 比例高**：组合可能大量停在 `Unverified`，吞吐下降。缓解：分语言/分检查度量，阻断检查只保留高置信；先 Rust 后扩展；用 seeded 集与真实任务统计。若 Unknown 使组合验收率低于单 Worker，按评测证伪条件回退。
2. **Git 版本/算法漂移破坏可复现性**：recipe 记录 Git 版本与 driver，但跨机器仍可能不同。缓解：固定镜像/工具链、组合前校验版本、结果树不一致即新组合并告警；长期可自研 Rust merge 内核，但首期不做。
3. **dirty 快照的 secret/大文件/ignored 内容**：私有索引 + ignore 默认 + 大小上限 + 本地 ref + 保留期；包含 ignored 必须显式策略。仍可能误收敏感文件，需权限/审计兜底。
4. **flaky 测试破坏失败归因**：ddmin/重试可能误判。缓解：确定性验收命令、重试与 flake 记录、非单调时退回直接证据、允许 `offender_set=unknown`；与现有全量 flaky 记录联动 [53]。
5. **行级归属在移动/复制/生成代码上歧义**：只能给候选集，不能给唯一责任。缓解：`Ambiguous/Unknown` 显式、`rebuild_without` 验证、UI 不展示伪精确。
6. **集成与验收重复测试的成本**：组合树测试与单 delta 测试重复。缓解：精确树缓存、批次/后缀、只在组合边界跑必要检查；但绝不跨身份复用通过结果。
7. **跨语言语义检查缺失**：非 Rust 项目只能做 config/migration/写集等通用检查，接口级检查为 Unknown。缓解：插件化 `SemanticProbe`，按仓库语言启用；报告能力边界。
8. **候选 ref 与 CAS 的 GC 冲突**：清理可能删掉验收/证据仍在引用的对象。缓解：引用计数/保留期、GC 前检查 gate 与 evidence 指针、accepted 永久保留（或按策略）。
9. **单写者 lane 的吞吐**：同一 Work 集成串行；大量 delta 时 wait 时间长。缓解：批次、并行 Worker 只在集成前并行；必要时按 deliverable 分多个组合（不同 `work_uid`/merge 节点），但不放宽同一组合的单写者。
10. **模型审查 Worker 的幻觉与成本**：只允许降级、不允许升级；默认关闭；掩码上下文；预算上限；输出必须带 locator。
11. **未提交改动在组合期间继续变化（TOCTOU）**：快照在开始时固定；落地前重新校验 workspace revision，变化则新组合，不复用旧候选。
12. **子模块/LFS/超大二进制**：离树合并可能不支持。首期标 `unsupported`，不自动组合；需要用户/PM 选择 fallback 或拆分。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

说明：核查状态中"已核实"指打开/核对原文或本地代码；"修正"指原调研说法有误，本文按更正后的内容使用；"未核实"只允许出现在附录且不支撑决策。本模块**没有使用未核实来源**；[26] 的数字为检索摘要级（未读全文），仅作辅助证据，不单独支撑关键决策。

[1] open-swe merge queue：`Candidate`/候选 ref/逐项 merge-tree + commit-tree/回读校验。locator: `/home/ctyun/code/kiana/reference_project/open-swe/openswe/merge_queue/git.py:39-64,146-245`。状态：已核实（抽查 39-47、160-193）。
[2] open-swe 准入快照：120s TTL、policy digest、依赖已合并集合。locator: `.../merge_queue/admission.py:17,27-50`; `.../merge_queue/store.py:2236-2290`。状态：已核实。
[3] open-swe 冲突只冻结肇事 PR，其余成员回队列。locator: `.../merge_queue/store.py:2365-2390`; `.../merge_queue/scheduler.py:40-42,180-185`。状态：已核实。
[4] open-swe 验证证据绑定 candidate/attempt/base/workflow，`tested_sha` 与 `accepted_sha` 分离。locator: `.../merge_queue/validation.py:100-185`; `.../merge_queue/validation_contract.py:23-46`; `/home/ctyun/code/kiana/reference_project/open-swe/docs/MERGE_QUEUE.md:151-152`。状态：已核实。
[5] open-swe 恢复动作封闭集合、defer 精确到成员、共享祖先时拒绝自动移除。locator: `.../merge_queue/recovery.py:40-110`; `.../merge_queue/dispatch.py:28-45,112-160`; `.../mda/bundled_skills/merge-queue-recovery/SKILL.md`。状态：已核实。
[6] open-swe native 模式：从 merge commit 拓扑重建组合成员，快照不作为测试证据。locator: `/home/ctyun/code/kiana/reference_project/open-swe/docs/MERGE_QUEUE.md:4,26-33,151-152`。状态：已核实。
[7] qwen-code 子工作区：父工作区快照（含未提交改动）、离树 `merge-tree --write-tree --merge-base`、冲突零写入、逐路径可恢复、tree 校验。locator: `/home/ctyun/code/kiana/reference_project/qwen-code/packages/managed-agent-server/adapters/src/main/java/com/alibaba/qwen/code/managedagent/adapters/workspace/ChildWorktreeGit.java:523-573,712,855`; `/home/ctyun/code/kiana/reference_project/qwen-code/docs/design/2026-10-09-managed-child-workspace.md:33-45,46-55`。状态：已核实（抽查 523-548）。
[8] Claude Code / Codex：worktree 交接与 fail-closed 删除。locator: `/home/ctyun/code/kiana/reference_project/ClaudeCode/src/tools/ExitWorktreeTool/ExitWorktreeTool.ts:79-108,190-217`; `/home/ctyun/code/kiana/reference_project/ClaudeCode/src/tools/AgentTool/prompt.ts:272`; `/home/ctyun/code/kiana/reference_project/codex/codex-rs/worktree/src/lib.rs:316`。状态：已核实（抽查 190-217）。
[9] GitHub merge queue 文档：累积临时分支、merge group、队列跳跃重建。locator: `https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue`。状态：已核实。
[10] GitLab merge trains 文档：累积 car、失败只重建后缀、并行上限。locator: `https://docs.gitlab.com/ci/pipelines/merge_trains/`。状态：已核实。
[11] Trunk merge queue 文档：batching 默认关闭、目标 4/等待 5 分钟、失败二分、只复用失败不复用通过、optimistic 默认关闭、impacted targets。locator: `https://docs.trunk.io/merge-queue/optimizations/batching`; `https://docs.trunk.io/merge-queue/optimizations/optimistic-merging`; `https://docs.trunk.io/merge-queue/optimizations/parallel-queues`。状态：修正（原调研的 flake<5% 阈值等表述不准确；按原文默认值与复用方向使用）。
[12] Mergify merge queue 文档：每 batch 独立分支/draft PR、bisect 驱逐、batch 1..128 默认 1、wait 30s、`skip_intermediate_results` 默认 false、多路切分。locator: `https://docs.mergify.com/merge-queue/batches/`; `https://docs.mergify.com/merge-queue/performance/`。状态：修正（"严格对半"不准确，原文为多路切分）。
[13] Graphite merge queue 文档：`gtmq_` draft PR 并行验证、栈原子、失败全并行或二分隔离。locator: `https://graphite.com/docs/graphite-merge-queue`; `https://graphite.com/docs/merge-queue-optimizations`。状态：已核实。
[14] Gerrit Change-Id：与 commit id 无关的稳定改动身份。locator: `https://gerrit-documentation.storage.googleapis.com/Documentation/3.9.3/user-changeid.html`。状态：已核实。
[15] jj conflicts / operation log：冲突写在 commit、rebase 携带冲突、可回到任一操作视图。locator: `http://docs.jj-vcs.dev/latest/conflicts/`; `https://docs.jj-vcs.dev/latest/operation-log/`。状态：已核实。
[16] git rerere：记录冲突 automerge 与人工解决，重复冲突复用。locator: `https://git-scm.com/docs/git-rerere`。状态：已核实。
[17] Nix: A Safe and Policy-Free System for Software Deployment。locator: `https://edolstra.github.io/pubs/nspfssd-lisa2004-final.pdf`。状态：修正（store path 为 128-bit hash；未声明依赖仅对 store 内组件可检测，store 外如 /bin/sh 不能检测）。
[18] Git Internals: Git Objects。locator: `https://git-scm.com/book/en/v2/Git-Internals-Git-Objects`。状态：修正（对象 ID = `SHA-1("<type> <size>\0"+content)`；"Merkle DAG"是隐含结构，原文未用该词）。
[19] Reproducible Builds: Increasing the Integrity of Software Supply Chains。locator: `https://arxiv.org/abs/2104.06020`。状态：修正（30,000+ Debian 包 >95% 可复现；残余原因以时间戳为首；locale 不在原文列出的原因中）。
[20] Build Systems à la Carte。locator: `https://doi.org/10.1145/3236774`。状态：已核实。
[21] Bazel Skyframe reference：SkyKey/SkyValue、注册依赖、失效。locator: `https://bazel.build/reference/skyframe`。状态：修正（未注册读取不安全、要求避免；不是"发现未声明依赖就重启 action"）。
[22] rustc incremental compilation：query DAG、red-green、try-mark-green。locator: `https://rustc-dev-guide.rust-lang.org/queries/incremental-compilation.html`。状态：修正（任一输入 red 时重算，结果哈希不变仍可标 green；无 "green shield" 术语；漏记依赖的后果不是该页原文）。
[23] Differential Dataflow。locator: `https://www.cidrdb.org/cidr2013/Papers/CIDR13_Paper111.pdf`。状态：已核实。
[24] Noria: dynamic, partially-stateful data-flow for high-performance web applications。locator: `https://www.usenix.org/system/files/osdi18-gjengset.pdf`。状态：已核实。
[25] TVCache: A Stateful Tool-Value Cache for Post-Training LLM Agents。locator: `https://arxiv.org/abs/2602.10986`。状态：已核实。
[26] IntelliMerge: A Refactoring-aware Software Merging Technique。locator: `https://doi.org/10.1145/3360596`。状态：已核实（标题/出处）；具体效果数字为检索摘要级、未读全文，本文不采用，仅作背景。
[27] Detecting Semantic Conflicts with Unit Tests（SAM）。locator: `https://arxiv.org/abs/2310.02395`。状态：已核实（51 scenarios、80+ change pairs、4 generators、最佳 9/28）。
[28] Detecting Semantic Conflicts using Static Analysis。locator: `https://arxiv.org/abs/2310.04269`。状态：已核实（99 个实验单元；recall/F1 优于动态分析、precision 较低）。
[29] Program Merge Conflict Resolution via Neural Transformers（MergeBERT）。locator: `https://arxiv.org/abs/2109.00084`。状态：已核实。
[30] CONGRA: Benchmarking Automatic Conflict Resolution。locator: `https://arxiv.org/abs/2409.14121`。状态：已核实。
[31] A Critique of ANSI SQL Isolation Levels。locator: `https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/tr-95-51.pdf`。状态：已核实。
[32] Serializable Snapshot Isolation in PostgreSQL。locator: `https://www.vldb.org/pvldb/vol5/p1850_danrkports_vldb2012.pdf`。状态：已核实。
[33] Why Do Multi-Agent LLM Systems Fail?（MAST）。locator: `https://arxiv.org/abs/2503.13657`。状态：修正（1,642 条轨迹；150 条是分类法开发集而非独立验证；类别占比 44.2%/32.3%/23.5%）。
[34] Towards a Science of Scaling Agent Systems。locator: `https://arxiv.org/abs/2512.08296`。状态：已核实。
[35] When Agent Context Goes Stale: Incoherence in Volatile Agent Context（Concord）。locator: `https://arxiv.org/abs/2610.05281`。状态：修正（benchmark 名为 ConcordBench，不是 ConcordeBench；策略为 update/annotate/suppress；oracle 匹配仅限 recover count 且限于构造条件）。
[36] When Retrieval Hurts Code Completion: A Diagnostic Study of Stale Repository Context。locator: `https://arxiv.org/abs/2605.14478`。状态：已核实。
[37] Semantic Context Handoff with On-Demand Evidence for Long-Horizon Agents。locator: `https://arxiv.org/abs/2611.24357`。状态：已核实。
[38] TRACE: Governing Memory Validity in Evolving Multi-Agent Systems。locator: `https://arxiv.org/abs/2609.33517`。状态：已核实。
[39] When Do Changes Induce Fixes?（SZZ）。locator: `https://www.st.cs.uni-saarland.de/papers/msr2005/msr2005.pdf`。状态：已核实。
[40] Simplifying and Isolating Failure-Inducing Input（Delta Debugging）。locator: `https://www.st.cs.uni-saarland.de/papers/tse2002/tse2002.pdf`。状态：已核实。
[41] SLSA v1.1 Provenance。locator: `https://slsa.dev/spec/v1.1/provenance`。状态：已核实。
[42] Anthropic: How we built our multi-agent research system。locator: `https://www.anthropic.com/engineering/multi-agent-research-system`。状态：修正（90.2% 为内部 research eval；4x/15x 为相对 chat 的 token 倍率；80%/95% 方差分析在 BrowseComp；90% 时间下降为内部评测）。
[43] Beyond Token Savings: A Systematic Study of Context Compression in LLM Agents。locator: `https://arxiv.org/abs/2609.32961`。状态：修正（标题按更正；20–80% 变慢限定 Terminal-Bench + Qwen；约 35,000 runs、约三分之一 token 节省）。
[44] The Complexity Trap: Simple Observation Masking Is as Efficient as LLM Summarization for Agent Context Management。locator: `https://arxiv.org/abs/2508.21433`。状态：修正（标题按更正；masking 约半成本，hybrid 再省 7%/11%）。
[45] Can Large Language Models Resolve Real Java Merge Conflicts? An Evaluation with a Calibrated LLM-as-Judge（ConflictBench Java）。locator: `https://arxiv.org/abs/2607.27674`。状态：修正（确定性 parse/duplicate 检查抓到 5/5 无效输出，LLM judge 放过其中 4/5；judge 100% precision/64.6% recall）。
[46] Verified Three-Way Program Merge。locator: `https://www.microsoft.com/en-us/research/wp-content/uploads/2018/11/verified-merge-oopsla-18.pdf`。状态：已核实（52 场景、39 verified、13 告警、11 真实语义冲突、2 误报约 15%、约 0.5s/场景）。
[47] On the Methodology of Three-Way Structured Merge in Version Control Systems: Top-Down, Bottom-Up, or Both。locator: `https://doi.org/10.1016/j.sysarc.2023.103011`; 预印本 `http://namasikanam.github.io/papers/setta2022.pdf`。状态：修正（出处为 JSA 145:103011 (2023)，不是 2022 JSS；AST matching 非传递性反例在 §4.3；未找到"匹配启发式不同会改变输出"的直接表述）。
[48] On the Nature of Merge Conflicts: A Study of 2,731 Open Source Java Projects Hosted by GitHub。locator: `https://leomurta.github.io/papers/ghiotto2018.pdf`。状态：修正（作者为 Gleiph Ghiotto、Márcio Barros；数字 2,731/25,328/10–20%/60%/14–46% 与原文一致）。
[49] Merge-Bench: Resolve Merge Conflicts with Large Language Models。locator: `https://arxiv.org/abs/2605.25890`。状态：修正（7,938 hunks/1,439 repos/最好不到 60% 正确；原调研的 ICPR 出处不采用）。
[50] A Formal Investigation of Diff3。locator: `https://www.cis.upenn.edu/~bcpierce/papers/diff3-short.pdf`。状态：已核实（非幂等、不稳定、安全条件仅为充分条件）。
[51] git-revert 与 merge-strategies 文档。locator: `https://git-scm.com/docs/git-revert`; `https://git-scm.com/docs/merge-strategies`。状态：已核实。
[52] Rollback uncertainty dataset: 528 V8 reverts judged without hindsight。locator: `https://sourcex.si/insights/a-dataset-for-safe-rollbacks-with-incomplete-information`。状态：已核实。
[53] Kiana 全量测试 flaky 记录。locator: `/home/ctyun/code/kiana/docs/implementation/kiana-v1/TEST-LEDGER.md:63,131,169`。状态：已核实（三处记录；#33 全量退出码 100 系 1 个已知失败，原文已注明修复）。
[54] Kiana `WorkspaceDelta`/`apply_delta`/`apply_patch` 代码。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/subagent/isolation.rs:860,1379-1404,1414-1438`。状态：已核实（抽查）。
[55] Kiana `AcceptanceReport`。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/acceptance.rs:112`。状态：已核实（抽查）。
[56] Kiana `git_workspace_revision`。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/agent_session/work_lifecycle.rs:628`。状态：已核实（抽查）。
[57] Kiana Work v2 领域模型。locator: `/home/ctyun/code/kiana/docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md:33`。状态：已核实。
[58] Kiana 序列化规范：`kiana-json` 为唯一 JSON 出口，写入磁盘/模型/协议流必须使用 `stringify`/`format_js_number`/`sort_js_keys`。locator: `/home/ctyun/code/kiana/ARCHITECTURE.md` §3.2/§4.3；`/home/ctyun/code/kiana/CLAUDE.md` 硬约束 #3。状态：已核实。
[59] Large Language Models Cannot Self-Correct Reasoning Yet。locator: `https://arxiv.org/abs/2310.01798`。状态：已核实。
[60] Judging LLM-as-a-Judge with MT-Bench and Chatbot Arena。locator: `https://arxiv.org/abs/2306.05685`。状态：已核实。
[61] Kiana `ContextRevision`。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/work_context.rs:717`。状态：已核实。
[62] Kiana `WorkResult`/`WorkIsolation`。locator: `/home/ctyun/code/kiana/crates/kiana-session/src/subagent/work.rs:429,458`。状态：已核实。
[63] 现有计划：`/tmp/kplan/plan/00-MASTER-PLAN.md`（WP01–WP08 未包含集成 crate）。状态：已核实。
[64] 本工作流兄弟模块设计文档（接口对齐用，非外部来源）：`/tmp/kplan/work-design/modules/06-plan-task-graph.md`、`10-work-scheduler.md`、`14-workspace-environment.md`、`15-receipt-evidence.md`、`16-acceptance-gate.md`、`22-eval-and-gates.md`。状态：已核实（并行产出）。
