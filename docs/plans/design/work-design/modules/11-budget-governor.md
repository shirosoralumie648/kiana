# 11 预算与成本治理（Budget Governor）

> 设计拍板稿。2026-11-27。范围：Work / Run / plan-node / Worker / Sub-PM / user / tenant 的金额、token、时间、工具调用、并发与重试预算，以及分配、计量、归属、估算、降级、节流、硬闸、熔断与对账；模型档位与预算联动；重检、压缩、验收成本的归属。
>
> 不负责：provider 出账与最终账单解释、跨 Work 的优先级排序（work-scheduler）、上下文裁剪算法（context-compiler）、评测指标定义本身（eval-and-gates）。ACU 只作为厂商计费单位被识别和展示，不作为 Kiana 内部单位。
>
> 文中金额比例、预留 TTL、熔断阈值都是**初始策略参数**，不是实测最优值；上线前必须用第 10 节的实验校准。本文是设计裁决，不是实现完成报告。

## 职责与边界

### 负责

1. 定义预算维度与价格口径：金额（USD）、token 分类、轮次、provider 请求次数、工具调用、工作时长、并发、重试次数、墙钟截止时间。
2. 维护预算树：tenant → user → Work → Run → plan-node → Worker / Sub-PM；负责创建、分配、追加、转移、回收与快照。
3. 在**派发前**完成预留（reserve），在请求结束后结算（settle），失败/取消/超时释放（release）；保证并发准入不超卖。
4. 对每一次 provider 调用（含重试、验收、压缩、巡检）记录用量与费用，归属到 Work / Run / 节点 / Worker / 用途，并保留价格版本与来源。
5. 给出 Work 级概率区间预测（advisory）与单请求最坏包络（hard）；维护降级阶梯、硬闸、烧预算熔断、429 与配额协同。
6. 产出结构化预算事件、`/work budget` 报表、估算偏差与对账记录；为 PM 提供可读的剩余预算摘要。
7. 管配置、价格表版本、持久化与迁移；所有落盘/进协议 JSON 走 `kiana-json`。

### 不负责

- **不做调度器**：不决定哪个 Work 先跑、哪个 Worker 先排队；它只回答“这次派发能不能拿到钱/额度”。排序、抢占、跨 Work 公平属于 work-scheduler。
- **不做账单会计**：provider 账单是外部事实；本地账本用于准入与归属，不是财务发票。对账只做偏差告警与价格表校准，不回头改写已发生历史。
- **不做上下文裁剪**：只给 context-compiler 价格信号和预算上限；具体 masking / summarization 算法由 context-compiler 决定。
- **不做验收判定**：只保证验收有独立预算且不可被挪用；通过/失败由 eval-and-gates 与 Verifier 判定。
- **不做权限授予**：预算追加审批不是工具权限审批，不能顺带扩大文件/网络/命令权限。

### 一句话

**预算是派发前必须拿到的“付款凭证”；没有凭证，不产生 provider 请求。** 预算停止不等于 Work 成功，也不等于 Work 失败；它必须留下可解释的部分回执和未知项。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

| 来源 | 想法 | 本模块如何落实 | 备注 |
|---|---|---|---|
| 用户提出 [1] | 先做单 PM 单 Worker，预算与权限受控，验证 A→B→A、压缩后的两个模型请求、后台迟到和重启恢复，再决定并行或 Sub-PM | 第一阶段只实现 Work→Run→Worker 的单层信封 + 硬闸 + 部分回执；预算树 API 一次设计好，但先不启用 plan-node/Sub-PM 多级 | 与“不要先堆并行”一致 |
| 用户提出 [1] | PM 只负责思考和指挥，具体信息由子 Agent 获取；动态决定需要多少员工、怎么安排，复杂项目可设 Sub-PM | PM 只能在自己 Work 的剩余额度内创建/回收子信封；Sub-PM 得到带硬顶的授权信封；PM 不能给自己加钱 | 预算树与动态用人直接对应 |
| 用户提出 [1] | 提交不等于接受；验收要独立，旧证据不能验收新版本 | 验收预算单独封存，PM/Worker 不可挪用；Verifier 不降档、不自验；预算不足时只能返回 Unverified，不能自动 Accepted | 独立验收是硬约束 |
| 用户提出 [1] | 同一 DeepSeek、同一仓库快照、同一验收，比较单 Agent / PM+单 Worker / PM+按需并行；看独立验收率、误判完成率、全链路 token 与耗时 | 第 10 节按这三臂做实验，并增加“每被接受产物的成本/ token”与硬超支计数 | 预算治理必须被实验检验，而不是只看省了多少钱 |
| 用户提出 [1] | 事实复用要又准又快，减少反复确定事实的 token | 预算按“用途”归因（取事实、执行、重检、压缩、验收），让重检/压缩的成本可见；不为省预算而阻止必要的版本重检 | 成本治理不能破坏事实正确性 |
| 调研新增 | 双单位账本：USD 结算、token 只做同模型节流 | D1 | 用户没有要求具体单位；这是由跨模型不可比推出的 |
| 调研新增 | 预算树 + 共享池 + 祖先硬顶 + 子分配可超配 | D2 | Devin/Hadoop/K8s 的层级与超卖经验 |
| 调研新增 | 派发前预留、结算释放、幂等、TTL、与调度原子提交 | D3、D4 | 现有产品多数是事后检查；这是本模块的核心增量 |
| 调研新增 | Work 级 p50/p90 预测、冷启动、误差归因 | D5 | 公开的编码 Agent 成本分布很少，先影子校准 |
| 调研新增 | 降级阶梯、验收预算封存、缓存感知的模型切换 | D8、D13 | 现有产品没有成体系的降级顺序 |
| 调研新增 | 双计量（结算账单 vs provider 配额）、429 分类、租户超卖按关键性 | D10、D11 | Anthropic/OpenAI 配额口径与本地费用不同 |
| 调研新增 | 烧预算熔断、重试预算、单一重试层 | D9 | SRE/AWS/Metastable 与 loop_guard 结合 |
| 调研新增 | 结构化预算事件、对账、`/work budget` 解释与追加预算 | D12 | Devin/Claude Code/OpenHands 的错误呈现经验 |
| 调研新增 | ACU 不进入 Kiana 账本 | D1 | Devin ACU 不公开换算，无法做跨模型硬闸；只识别、展示 |

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Claude Code [24][55] | `--max-budget-usd`（print 模式）、cost-tracker 按模型聚合 input/output/cache read/cache write、token budget 的 continuation 阈值 | 每模型成本聚合；预算错误 `error_max_budget_usd`；`COMPLETION_THRESHOLD=0.9`、`DIMINISHING_THRESHOLD=500`、continuation≥3 的“收益递减”信号 | 预算是**事后按产出消息检查**，不是派发前预留；会超出一条消息；单会话范围，无 Work/租户树 |
| Codex [47] | `rollout_budget`：优先使用 provider 上报的 `codex_rollout_budget_units`，否则 output×sampling_weight + non_cached_input×prefill_weight；同一把锁内先记账再执行限额；`stop_new_work`；阈值提醒去重 | provider 单位优先；记账与检查同临界区；停止新工作但允许在途请求报账；提醒不重复 | 单位不透明；线程级扁平预算，无祖先硬顶、无预留、无逐请求包络 |
| Devin [26][27][28] | 组织/团队/用户/Work 多级预算；ACU 计费；硬限在“当前任务结束时”停止；用量周期刷新；追加预算 | 多级预算；分支局部停止；在途任务完成的诚实语义；追加预算 UX | ACU 与 USD/token 无公开换算；刷新有延迟；不是派发前预留；不能保证账单精确停在 X |
| LiteLLM [25] | `max_budget`、`budget_duration`、`budget_id`、Redis 预留；用户/团队/Key 维度 | 预留 + 时间窗重置；多级预算主体；预算耗尽错误 | 网关层，粗粒度；不覆盖 Work/节点/验收/压缩；不是调度准入的一部分 |
| AutoGPT [48] | 每轮前软检查；Redis 故障 `RateLimitUnavailable` fail-closed；0=不花钱、负数=无限；dream pass `skip_daily` | 配额读取失败要 fail-closed；区分日常与后台任务预算 | 文档明确承认并发下两个 turn 可能同时通过同一快照——会超卖；是软检查 |
| Mastra [53] | `maxCost`、`scope`（run/resource/thread/user/org/session）、`window`、`warnAtPercent`、block/warn；异步指标 | 作用域 + 时间窗 + 软告警；违规信息按 provider/model 聚合 | 成本来自异步 exporter，官方明确是近似值、不是硬顶；直接模型调用不计入 |
| OpenHands [54] | `max_budget_per_task`；从 LiteLLM 错误中解析 `TeamMember=` / `Team=`，区分用户预算与组织预算 | 预算错误的作用域呈现；用户/组织两级 | 只到 task；依赖网关；无预留/调度 |
| Pydantic AI [49] | `request_limit` 按“已提交响应”计数；fallback/continuation/transport 重试不计 request 但 token/cost 计；可选请求前 input token 上限；`cost_limit: Decimal` | 请求计数与重试计数分离；token/cost 必须计入重试；Decimal 金额 | 无预留、无并发准入、无预算树 |
| Inspect AI [51] | 嵌套 cost/token/turn/working limit；`working_limit` 排除等待时间（429 重试/信号量），建议另设 `time_limit` | 嵌套作用域；工作时长与等待时长分开；截止时间与工作量分开 | 评测框架，不是生产派发；无金额预留与 provider 配额 |
| open-swe [52] | `max_attempts`、`Attempt budget exhausted`、`Planning budget exhausted`、`MODEL_CALL_BUDGET=45min`、stall 检测 | attempt/planning/time 三类预算；单次模型调用上限；deadline | merge queue 场景，不是 Work 成本；无金额/缓存/层级 |
| Hadoop CapacityScheduler [29] | 队列 capacity/max-capacity、层级队列、弹性借还 | 子队列可超配、父队列硬顶；最小/最大容量；借还审计 | 静态资源队列，不是金额；无 token/缓存 |
| Kubernetes ResourceQuota [30] | 创建前准入；requests/limits；配额对象 | 准入在创建前；硬配额与请求值分离 | 只做资源对象计数，无成本/Work 语义；层级需要额外对象 |
| Google SRE / AWS / Metastable [32][33][34] | 重试预算、指数退避+抖动、截止时间、负载丢弃、criticality、重试放大导致亚稳态 | 单一重试层、重试预算、熔断、按关键性丢弃 | 通用服务治理，不是 LLM 成本；不能直接给出 token/缓存口径 |
| FrugalGPT / RouteLLM / TALE [36][37][38] | 级联/路由/按 token 预算推理 | 模型档位与预算联动的依据；在质量约束下选便宜模型 | 收益强依赖任务分布；路由需要训练/校准；不能保证所有任务都省 |
| Anthropic 用量/成本 API [21] | 用量约 5 分钟延迟、成本约 1 天延迟；legacy 端点 | 对账用外部账单、准入用本地账本；延迟是常态 | 不能作为实时硬闸；不能逐请求精确 |
| Anthropic 速率限制 [20] / OpenAI [22] | ITPM/OTPM、RPM、headers 近似且按千位取整；cache creation 计入输入、cache read 不计入 | 双计量：结算账单与配额单位分开；429 分类退避 | 本地无法控制 provider 侧计数；headers 有误差；不同 provider 口径不同 |
| Prompt caching [18][19] / Claude Code [23] | 5m 写 1.25x、1h 写 2x、读 0.1x；前缀层级失效；切模型/工具会破坏缓存；Claude Code 的并行请求有 5s 扇出 | 缓存分级计价；降级顺序要考虑缓存重建；模型切换只在任务边界 | 缓存归属无法从 provider 账单直接拆到 Work；共享前缀归因是策略选择 |
| MAST / τ-bench / AI Agents That Matter [42][44][45] | 多 Agent 失败分类；pass^k 重复可靠性；成本-准确率联合评估 | 把浪费归因到失败类别；验收重复率；每被接受产物的成本 | 分类是诊断不是机制；pass^k 成本高；基准结论不能直接外推 |

**小结：** 业界共识是“必须计量、必须能停、必须能解释”；空白是“派发前预留 + 祖先硬顶 + 与调度原子提交 + 验收预算封存 + 缓存感知降级”。本模块的增量主要在后四项。

## 研究证据（支持 / 反面，分开列）

### 支持本模块方向的证据

1. **多 Agent 的 token 放大是结构性的。** Anthropic 多 Agent 研究系统比普通对话多约 15× token，token 使用量单独解释约 80% 的效果方差；其内部按“effort tier”决定 agent 数量与模型档位 [17]。→ 预算必须能按 effort/子 Agent 数量缩放，并且默认可见、可硬停。
2. **“到 X 就停”必须在派发前，而不是产出后。** Claude Code 的预算检查发生在每条产出消息之后 [24]；Codex 是“先记账再执行限额” [47]；AutoGPT 是每轮前软检查且承认并发超卖 [48]。→ 只有预留才能防超卖；事后检查必然多花一条请求。
3. **provider 上报费用优先于本地估算。** Codex 优先用 provider 的 budget units [47]；Goose 的优先级是 provider-reported > 自定义配置 > canonical registry > bundled [50]；Pydantic 用 Decimal 计费 [49]。→ 本地价格表只用于预留和预测，结算以 provider 为准。
4. **层级预算与父级硬顶是成熟做法。** Devin 的组织/团队/用户/Work 多级预算 [26]；Hadoop 队列 capacity/max-capacity [29]；K8s 创建前配额准入 [30]。→ 共享池 + 祖先硬顶优于静态切分。
5. **嵌套作用域与“工作时长 ≠ 等待时长”。** Inspect AI 的嵌套 limit 与 `working_limit` 排除等待时间 [51]；SRE 的 criticality/负载丢弃 [32]。→ 预算树、deadline 与 working time 分开。
6. **重试与过载会放大故障。** AWS 建议单一重试层、指数退避+抖动、重试预算 [33]；Metastable failures 说明重试可把系统推入持续坏态 [34]；SRE 的 retry budget 与 load shedding [32]。→ 重试必须单独预算并熔断。
7. **上下文侧也有便宜杠杆。** The Complexity Trap 显示 observation masking 往往比 LLM summarization 更省且不差 [41]。→ 降级第一档应是确定性裁剪，不是换小模型。
8. **级联/路由在质量约束下能省钱。** FrugalGPT 的 cascade [36]、RouteLLM 的路由 [37]、TALE 的 token-budget-aware reasoning [38]。→ 模型档位与预算联动有依据，但必须按任务类别测。
9. **验收重复与自评偏差需要独立预算。** τ-bench 用 pass^k 衡量重复可靠性 [45]；自评/自纠研究指出模型评估器偏向自己的生成、且自纠有时反而变差 [46]。→ 验收预算必须独立、Verifier 不可降档、不可自验。
10. **成本必须与准确率一起报告。** AI Agents That Matter 主张成本受控的评估，并批评只报准确率 [42]。→ 第 10 节把“每被接受产物的成本/ token”作为主指标。
11. **失败分类能指导浪费归因。** MAST 给出多 Agent 失败类别（含 step repetition、loop 等）[44]。→ 烧预算事件按失败类别归因，指导 PM 改派工。

### 反面证据与限制

1. **多 Agent 不总是更好。** “Towards a Science of Scaling Agent Systems” 在独立任务上报告 SWE-bench 约 -14.9% 的相对表现，收益依赖任务结构与协调开销 [43]。→ 不能把“PM + 并行”当默认更优；预算必须把协调开销计入，且允许退回单 Worker。
2. **多想不一定更好，硬砍也可能更差。** Overthinking 的 1,953% 是单题示例；92% / <60% 是 QwQ-32B/DeepSeek-R1 的答案轮分析；论文提出的是自训练，不是“设预算早停” [39]。Test-time compute 的结论是“测试时扩展的效率相对 best-of-N 有 >4× 优势”，不是普遍 sample efficiency [40]。→ 不能拿“少想”当默认降级；降级必须按任务类别验证，且保留质量底线。
3. **自纠可能退化。** 自评/自纠研究发现模型偏向自己的答案，且“at times performance even degrades” [46]。→ 减少验证次数、降低 Verifier 档位是高风险动作；本设计把验收预算封存、禁止自验。
4. **路由/级联收益是任务相关的。** RouteLLM 的省钱幅度依赖训练数据与查询分布 [37]；FrugalGPT 的 cascade 需要校准 [36]。→ 只在有实测节省的任务类别启用档位切换，否则固定模型。
5. **缓存会吞掉降级收益。** Prompt caching 的 5m/1h 写与读有明确倍率；前缀层级变更会使该层及后续层失效；切模型/工具会破坏缓存 [18][19][23]。→ 模型降级必须算“缓存重建最坏成本”，只在任务边界做。
6. **事后检查会超支，但预留也会降低利用率。** Claude Code 事后检查会多一条消息 [24]；AutoGPT 软检查会并发超卖 [48]；预留按最坏包络会暂时压低可用额度。→ 用“结算释放差额 + 预留只覆盖单请求 + 安全边际 10%”折中，并用利用率指标监控。
7. **provider 账单有延迟且口径不同。** Anthropic 用量约 5 分钟、成本约 1 天 [21]；headers 近似、按千位取整 [20]。→ 本地账本不能声称等于账单；必须做低频对账与偏差告警。
8. **在途请求可能继续产生费用。** Devin 的硬限在“当前任务结束时”生效 [26]；provider 对流中断/失败请求的计费口径不公开。→ “到 X 就停”只能承诺“不再发起新请求”，不能承诺账单绝对不超过 X；必须显示在途上限。
9. **ACU 不透明。** Devin 文档给出 1 ACU≈15 分钟活跃工作，但没有公开 ACU 与 USD/token 的换算（文档只说未提供，不宣称不存在）[28]。→ 不能把 ACU 作为跨模型硬闸；只能识别和展示。
10. **失败分类的标注规模有限。** MAST 的 κ=0.88 来自 3 名标注者对 15 条 trace 的一致性，不是 150+ 条都双标 [44]。→ 浪费归因是诊断信号，不可当因果结论。
11. **公开的编码 Agent 成本分布很少。** 第 11 节附录列出未核实项；本设计不引用任何“行业 p50/p90”数字，冷启动预测是启发式。
12. **成本基准的具体数字容易误读。** AI Agents That Matter 表中“LDB (Reflexion, GPT-4)”不是纯 Reflexion；纯 Reflexion 为 87.8% / $3.90；论文没有对 retry 与 Reflexion 做显著性检验 [42]。→ 不拿单行数字支持“重试更便宜”或“Reflexion 更贵”的结论。
13. **“语义原子性”不是 Sagas 的原文。** Sagas 讲的是长事务 + 补偿动作，且是集中式系统，没有分布式锁/2PC/幂等承诺 [31]。→ 本设计只借“补偿释放”模式，不声称分布式原子性。

## 设计决策（D1, D2...）

### D1 双单位账本：整数微美元是唯一跨模型硬闸，token 只做同模型节流

**决策**

1. 所有跨模型、跨 provider 的硬闸与结算统一用 `MicroUsd(i64)`（1 USD = 1,000,000 micro-USD）；预算报表、追加预算、`/work budget` 都以 USD 展示。每个预算信封必须至少有一个金额上限。
2. token 只作为**同一 `(model, tokenizer_version)` 内**的节流维度，用于 provider 输入/输出配额或旧版 token cap；不同模型/分词器之间不比较 token。原始 token 分类全部保留：净输入、cache read、5m cache write、1h cache write、输出（含 reasoning）、reasoning（信息项，不重复计费）。
3. 费用来源优先级：provider 上报总额 > 本地价格表 > `Unpriced`。`Unpriced` 是独立状态，**绝不等于 0**；未知价格模型要么配影子价格（保守上界），要么显式 `allow_unpriced`，否则拒绝派发。
4. 价格表 `PriceBook` 有 `version`、`effective_at`、`source`、每模型输入/输出/cache read/5m 写/1h 写/长上下文档位/工具费。预留时钉住版本；在途请求不因中途调价改写历史。
5. 不引入 ACU。若产品需要“点数”，只做从 USD 派生的展示值，不参与任何门禁；人民币展示用用户配置汇率，不参与门禁。
6. 账本内部整数运算；单个请求按 `ceil` 取整到 micro-USD，余数记录在 `rounding_micro_usd`，保证不低估。f64 只出现在 provider 上报值与价格表边界。

**理由**

跨模型唯一可比的是钱；token 受分词器、缓存、reasoning 口径影响，不能做跨模型硬闸。provider 上报是最终事实，本地价格表只用于“事前能不能花”。整数避免 f64 累计漂移，也让 `kiana-json` 输出字节稳定。

**依据**

[17] 多 Agent 15× token 与 effort tier；[18][19] 缓存读写倍率；[12] Kiana `Usage`/`UsageCost` 的 token 分类与 `total_from_provider`；[3] 现有 `BudgetController` 已按 USD 计费但用 f64；[47] Codex 优先 provider units；[50] Goose 费用来源优先级；[28] ACU 无公开换算。

**反面证据与应对**

- 价格会变、存在折扣/BYOK/本地模型：价格表版本化；provider 上报覆盖；BYOK 显式 0 价；未知价不静默当 0。
- provider 账单延迟：结算用本地记录，账单只用于对账（D12）；偏差告警，不改历史。
- 现有 Kiana 的 token 预算语义会变：保留旧 `BudgetConfig.max_tokens` 作为旧口径适配器（D15），新代码以金额为主。

**被否决的备选**

- 纯 token 账本：不可跨模型比较，缓存读/写与 reasoning 口径不同。
- ACU 账本：厂商私有、无换算，无法做通用硬闸。
- 加权 token 点数作为门禁：仍需按模型维护权重，且价格变化时权重失真；可保留为展示。
- f64 余额：累计误差与 JSON 数字格式不稳定。

### D2 预算树：共享池 + 祖先硬顶，子分配可超配，PM 只能在 Work 内调配

**决策**

1. 信封树固定为 `tenant → user → Work → Run → plan-node → Worker/Sub-PM`。每个节点有 `limit`（对其子树是硬顶）和 `allocation`（建议值，可被子节点合计超过）。
2. 任一维度的可用余额：
   `effective_remaining(node) = min over ancestors a of (limit_a - settled_a - outstanding_a)`。
   子节点合计超过父 `allocation` 是允许的；父 `limit` 在每次派发时被检查，因此不会超卖。
3. Work 上限来自用户/策略；PM 可以在自己 Work 的剩余额度内创建、调整、回收子信封；PM **不能**提高自己的 Work 上限，不能从兄弟 Work 挪用，不能把验收预算挪给执行。
4. 追加预算只有两种：`Temporary`（只加当前 Run，来自父节点未分配余额）和 `Permanent`（提高 Work 上限）。两者都要审计；父节点没有未分配余额时，必须由 tenant/admin 审批。PM 只能发起申请，不能自己批准。
5. Sub-PM 得到带硬顶的授权信封；父级只能回收**未使用**的预留，不能杀死在途请求；回收后新派发被阻止，在途请求正常结算。
6. `fork_copy` 创建新 `work_uid` 和新信封，历史用量作为 `inherited_usage` 展示但不计入新 Work 的已用额度；`fork_reference` 只读共享 owner 的信封，非 owner 不能花钱。`resume_work` 沿用同一 `work_uid` 和同一信封。
7. 租户层允许“承诺总量 > 租户硬顶”的超配，但准入按 `criticality`：`Acceptance > Execute > Explore > Patrol`。额度紧张时先拒绝/延后低关键性，不抢占在途。

**理由**

动态用人要求子信封可随时增减，静态切分会把额度锁死在空闲分支；父级硬顶保证不超卖。PM 的自主权必须止于自己的 Work，否则一个 Work 可以偷另一个 Work 的钱。fork 语义必须与 Work 域模型的 W1/W3 一致。

**依据**

[26] Devin 多级预算；[29] Hadoop capacity/max-capacity 与弹性；[30] K8s 创建前配额；[2] Work 单一 owner、fork 默认新 uid；[1] 动态用人/Sub-PM；[48] 后台任务独立预算（`skip_daily`）。

**反面证据与应对**

- 超配可能导致租户整体排队：用 criticality + 低优先级丢弃；监控 `overcommit_utilization` 与排队时延。
- 父级回收可能打断 Sub-PM：只回收未使用预留，在途结算；Sub-PM 必须能处理 `BudgetRevoked`。
- PM 权限过大：PM 只能动自己 Work；追加上限需用户/管理员；所有转移写事件。
- fork 复制历史用量会让新 Work 一出生就超支：明确不计入，只做展示。

**被否决的备选**

- 严格静态切分：浪费大，无法动态组队。
- 单一扁平池：无法按 Work/阶段/Worker 归属，也无法做祖先硬闸。
- PM 可跨 Work 借用：破坏 Work 隔离与 W1，v1 禁止；未来若需要，必须走父级转账并记在借款 Work 上（见 D6）。

### D3 预留 → 在途 → 结算/释放：单写者、幂等、TTL、差额释放、超支不截断

**决策**

1. 每一次 provider 调用（含首次、重试、验收、压缩、巡检）都必须先拿到 `Reservation`；禁止任何绕过账本的直接调用。
2. 预留是**单请求最坏包络**：输入按实际上下文 token 上界、最坏缓存写倍率计价；输出按 `max_output_tokens` × 输出价；加上工具费上界；再乘 1.10 安全边际。预留同时在所有祖先节点上占用额度。
3. 状态机：`Reserved(expires_at)` → `InFlight(started_at, last_heartbeat)` → `Settled | Released`。TTL（默认 120s）只约束“已预留但未开始”；一旦开始，预留保持到终态，靠 heartbeat 检测孤儿。
4. 结算用实际 `UsageRecord`：实际 < 预留，差额立即释放；实际 > 预留，超出部分照实计入同一 Work，**不截断、不静默**；若因此越过硬顶，阻止新派发并记 `ReservationBreach`。最终以 provider 为准；对账只做告警与未来价格校准。
5. 幂等键 `(work_uid, dispatch_id, attempt_index)`；重复 `settle`/`release` 返回第一次结果。崩溃恢复：过期 `Reserved` 直接释放；stale `InFlight` 按预留估算结算并标 `unverified`，等 provider 数据到达后只做对账修正、不回写准入余额。
6. `DispatchPermit` 是 RAII：未 commit 就 drop 时自动排队释放；取消/超时/入队失败都走释放。
7. 释放原因分类：`NotSent`（连接失败，未到 provider）、`CancelledBeforeSend`、`CancelledAfterSend`（按估算结算，标 unverified）、`Expired`、`SchedulerRejected`、`RunTerminated`、`CrashRecovered`。

**理由**

只有“先占后花”能在并发下保证不超卖；只有“差额释放”才不会让最坏包络永久压低利用率；只有“超支不截断”才让账本与 provider 一致。幂等 + TTL + 恢复扫描覆盖崩溃、重复回调与迟到。

**依据**

[25] LiteLLM 预留；[47] Codex “stage the bill then enforce under the same lock” 与 `stop_new_work`；[31] 补偿事务；[30] 创建前准入；[26] Devin 分支停止；[48] 并发软检查超卖的反例。

**反面证据与应对**

- 最坏包络保守，可能暂时压低并发：结算立即释放差额；预留只覆盖单请求，不覆盖整个 Work；监控 `reservation_hold_ratio`。
- 连接失败与“已发送但无 usage”难区分：明确 `NotSent` 只在确认未写出请求时释放；其余按估算结算并标 `unverified`。
- TTL 可能在长队列中过期：只在 `Reserved` 状态计时；入队后由 scheduler 调用 `mark_inflight` 或续租。
- 重复回调：幂等键 + 事件去重；provider 无 request id 时用 `(work_uid, dispatch_id, attempt_index)`。
- 预留估算本身可能低估：输入 token 用固定 tokenizer 版本计数；无法计数时按上下文估算 × 1.2 并标 unverified；安全边际 10%。

**被否决的备选**

- 事后检查：必然多花一条请求，AutoGPT/Claude Code 已暴露。
- 只做 Work 级预留：无法阻止单个巨型请求把整个 Work 打穿。
- 乐观检查（先查再花，不占）：并发超卖。
- 固定给每个请求预留一个“平均价”：会低估长输出/缓存冷启动，硬闸失真。

### D4 预留与 work-scheduler 的准入顺序：预算在外、调度在内、一次日志提交

**决策**

1. 固定顺序：context-compiler 产出请求包络 → 预算 `reserve` → scheduler `enqueue/claim` → `DispatchCommitted` 一次持久化 → Worker 启动。
2. 预算先于调度。理由是钱是外部稀缺资源，预留便宜且可释放；调度槽位先占会导致“有队列位但没钱”。固定顺序也消除反向获取造成的死锁。
3. `DispatchCommitted` 是唯一提交点，包含 `dispatch_id`、`reservation`、`queue_entry`、`criticality`。重放时同时重建预算占用与队列项；任何一侧失败都不得留下孤儿。
4. 在单进程内，`reserve` 与 `enqueue` 之间不得有 `.await`；二者在同一 LocalSet 线程的同步临界区完成，然后一次 append 提交。调度器启动 Worker 前必须持有已提交的 `DispatchPermit`。
5. 失败路径：预算拒绝 → 不产生队列项；调度拒绝 → 立即 `release`；提交后崩溃 → 启动扫描释放 `Reserved`、stale `InFlight` 按 D3 处理；提交前崩溃 → TTL 释放。
6. 不采用“预算与调度各自检查一次”的双检查；所有调用方只能走 `DispatchGate::admit()`。未来若调度器独立进程，沿用同一 `dispatch_id` 幂等 + outbox/两阶段提交，不在 v1 引入分布式事务。

**理由**

预算是“能不能花”，调度是“什么时候花”；两者必须原子，否则会出现“跑了没记账”或“记了账没跑”。单写者 + 一次日志提交在 Kiana 的单线程 LocalSet 上是可实现的最小原子方案。

**依据**

[25] 预留；[30] 创建前准入；[31] 补偿；[56] LocalSet/`!Send` 约束；[47] 停止新工作与在途报账；[5] 现有 stage 串行派发点（尚无独立 scheduler）。

**反面证据与应对**

- 两个存储的持久化原子性仍可能被崩溃窗口打破：用**一条** journal 记录同时表达预算预留与队列项，重放以它为准；TTL 兜底。
- 当前没有独立 work-scheduler：先在 `prepare_subagent` / stage 派发点实现 `DispatchGate`，接口按未来 scheduler 设计，避免以后改调用方。
- 跨进程调度：v1 不承诺；若未来需要，用 outbox + 幂等消费，不用 2PC。

**被否决的备选**

- 调度先占槽：可能占着队列等钱，降低吞吐。
- 预算与调度各自检查：双重真相，无法回滚。
- 分布式 2PC：Kiana 当前单机 LocalSet，成本远大于收益；留待跨设备 owner 服务。

### D5 估算：派发用“最坏包络”，Work 用 p50/p90 预测，误差由本 Work 承担

**决策**

1. 区分两个概念：
   - **派发预留**：单请求最坏上界，必须可计算、可执行，是硬闸依据。
   - **Work 预测**：任务开始前给用户的 p50/p90 区间，只用于选默认上限、提示追加预算和事后解释，**不作硬闸**。
2. 派发预留 = 输入 token 上界 × 最坏缓存写价 + `max_output_tokens` × 输出价 + 工具费上界，再乘 1.10；默认按冷缓存（cache miss）计，避免乐观低估。若 context-compiler 能给出精确 prefix 命中，可按实际命中降档，但必须带 `cache_prefix_hash` 与 `context_version`。
3. Work 预测：冷启动用任务类别启发式（仓库规模、预计触碰文件数、Worker 数、验收轮次、是否并行），区间故意放宽并标 `cold_start=true`；积累 N 个已完成 Work 后，按任务类别用经验分位数/分位回归更新 p50/p90。预测模型只读历史账本，不读 prompt 内容。
4. 预测展示在 Work 创建前和 `/work budget` 中；默认 Work 上限取 `max(p90, 验收底线)` 或用户显式值。用户可以选择更低上限，但会收到“可能无法完成/无法验收”的警告。
5. 误差承担：实际 > 预测时，超出部分消耗**本 Work** 的额度并触发降级/硬停；不向兄弟 Work 或公共池静默摊销。子 Work 超支先打穿自己的信封，再打穿祖先；祖先可阻止新派发，但不得把已发生费用转给无关 Work。
6. 预测误差记录为 `forecast_error`（绝对/相对、按任务类别），用于校准下一轮；PM 不能修改预测，只能申请追加预算。冷启动阶段预测只展示、不自动设硬顶。

**理由**

硬闸必须是可证明的上界，不能是统计预测；预测的作用是帮助用户做预算决策与解释偏差。把误差留在本 Work 才有一致激励，也符合 Work 隔离。

**依据**

[25] 最坏情况估算 + 预留；[17] effort tier 与任务规模；[39][40] “多想不一定更好”的反面证据；[42] 成本-准确率联合评估；[26] Devin 周期刷新与追加预算；[51] 工作时长/等待时间区分。

**反面证据与应对**

- 没有公开可信的编码 Agent p50/p90：不引用行业数字；冷启动只给宽区间并标低置信；有历史数据才收窄。
- 最坏包络可能过度保守：结算释放差额；对稳定任务类别记录实际分布，逐步用“p99 包络 + 安全边际”替代纯最坏；但硬闸仍保留上界。
- 预测可能被 PM 当成承诺：UI 明确写“估计，不是上限”；硬闸只认预留。
- 用户选低上限导致做不完：创建时给 `verification_floor` 检查与显式确认；managed 模式可拒绝。

**被否决的备选**

- 单点预测当硬闸：不确定性直接变成超支或误停。
- 公共池摊销误差：失去 Work 级问责。
- 不预测、只做事后账：用户无法在开始前做预算决策。

### D6 计量、归属与特殊成本：失败/重试/缓存/重检/压缩/巡检各有账

**决策**

1. 每次尝试产出一条 `UsageRecord`：`work_uid`、`run_id`、`node_id`、`worker_id`、`sub_pm_chain`、`purpose`（Execute / Verify / Recheck / Compact / Patrol / Plan）、`retry_index`、模型与 provider、token 分类、价格版本、费用来源、延迟、等待时长、是否失败。
2. 失败计费：provider 已上报 usage 的失败/部分流，照实计；确认未发出的连接失败，释放；已发出但无 usage，按预留估算结算并标 `unverified`；**绝不静默记 0**。重试是独立 attempt、独立记录、同一 logical request；重试预算单独计。
3. 缓存归属：谁导致 cache write，谁承担写费用；后续读者享受 cache read 折扣；共享 system prefix 的写费用记在 `system` 信封（tenant 级），不摊给某个用户 Work。跨 Work 的缓存不互相收费，因为 provider 账单按账户而非 Work。
4. 验收/重检：记入 Work 的 `verification` 子信封，计入 Work 预算，但不计入用户个人配额（避免惩罚严格验收）；第一次独立验收受保护（D8）。重检由事实版本变化触发时同样走 `verification`，不允许为了省钱阻止必要的版本重检。
5. 压缩：记入 `compaction` 子信封，默认上限为 Work 金额预算的 10%；可以先于执行降级被限制，但**不能**吃掉验收预算。压缩本身的 token/费用单独展示。
6. 后台巡检/巡逻：记入 `patrol` 信封（system/tenant），有独立日上限；不消耗用户 Work 预算，也不占用户个人配额；不得借用验收预算。
7. 跨 Work 借用：v1 禁止兄弟 Work 互借；只允许父节点把**未分配**额度转账给子 Work，记 `transfer_out`/`transfer_in`，花费仍归属发起请求的 Work。Sub-PM 的花费归属其节点并向上汇总到同一 Work。
8. 费用来源：provider 上报 > 本地价格表 > `Unpriced`；未知价必须显式，不能让 `max_cost_usd` 因“0 价”失效。

**理由**

多 Agent 的成本会被重试、缓存、验收、压缩、巡检切碎；只记 Work 总额无法解释“钱花在哪、为什么”。把验收/巡检/压缩分账，才能在降级时不误伤正确性和后台能力。

**依据**

[3][4][6][7] Kiana 现有 usage/record 路径；[12] token 分类与 provider cost；[18][19] 缓存计价；[26] 多级预算；[49] 重试也计 token/cost；[51] 工作时长/等待；[52] attempt 预算；[48] 后台 `skip_daily`；[41] 压缩成本。

**反面证据与应对**

- 共享缓存归属是策略而非事实：默认“首写者付”，可配置为 tenant 分摊；报表同时给“共享前缀”视图。
- 失败请求的 provider usage 可能缺失：标 `unverified`，对账后只调报表不调准入。
- 压缩上限 10% 可能过低：按任务类别校准；上限只限制“额外压缩”，不限制必要的上下文构建。
- 巡检独立预算可能被滥用：日上限 + 仅系统调度可创建；用户 Work 不能给自己开 patrol。

**被否决的备选**

- 只记 Work 总额：无法解释、无法降级、无法归因。
- 失败/重试不计费：与 provider 账单背离，激励坏重试。
- cache read 按全价 token 计（当前 `billable_tokens` 的做法）：会高估成本且扭曲 token 预算；新账本按 class 计价，旧 token cap 仅作兼容。
- 验收/巡检混入执行预算：会在紧张时先砍验收或后台，违背独立验收目标。

### D7 硬闸语义：“到 X 就停”只承诺不再派发；在途结算；不假装精确

**决策**

1. 硬闸发生在**派发前**：若 `effective_remaining < reservation`，拒绝派发，provider 调用数为 0；这是“到 X 就停”的可执行承诺。
2. 多层硬闸：维度上限、信封上限、租户/用户配额、provider spend cap，任一命中都产出类型化 `BudgetBlocked`，不静默。
3. Work 模式不以 `tools=None` 的 final turn 作为主要停止机制。原因：移除工具会破坏缓存、可能诱导模型编造、且无法阻止后续子派发。正确做法是停止新派发，让 PM 产出部分回执（进展 + 证据定位 + 适用版本 + 未知项），然后进入 `awaiting_approval` 申请追加，或终态 `BudgetExhausted`。
4. 简单单 Agent 会话保留 final-turn 兼容：只有当剩余额度 ≥ 一个**已预留的较小请求**时才允许；停止原因明确 `BudgetCapped`，不得声称任务成功。
5. 在途请求默认不中断（避免浪费已完成的计算）；只有 deadline、租户紧急、用户取消才发 `CancellationToken`。中断后无 usage 的请求按估算结算并标 `unverified`。
6. 对用户诚实：账单可能因在途请求超过 X；UI 显示 `bounded_overrun_upper = Σ(inflight reservations)`。不承诺“账单绝对 ≤ X”，只承诺“不再发起新请求”。
7. 余额不为负时不截断：允许 `settled > limit` 显示负剩余；负剩余阻止新派发，并触发 `ReservationBreach` 告警与对账。

**理由**

只有派发前检查能在并发下成立；final turn 的 tool stripping 是单 Agent 交互的补丁，不适合 Work 的多层派发。在途请求不可撤回，假装精确会破坏信任。

**依据**

[3][4] 现有 `begin_turn` 在请求前但基于上一轮已用、final turn 去工具；[24] Claude Code 产出后检查；[47] Codex 先记账后限额、`stop_new_work`；[26] Devin 当前任务结束才停；[48] 软检查并发超卖；[25] 预留。

**反面证据与应对**

- 在途超支：显示上界 + 允许用户选择“立刻取消在途”的紧急开关；默认不杀。
- 部分回执可能被误读为完成：回执必须带 `status=partial`、未知项、未验收标记。
- 用户要求“绝不超一分钱”：明确当前 provider 语义做不到；可把预留安全边际调大，但仍不能覆盖已发出请求的价格变动。
- final-turn 兼容路径可能被滥用：仅限单 Agent 且必须有预留；Work 模式禁用。

**被否决的备选**

- 事后检查：超支不可避免。
- 中途硬杀所有请求：浪费已生成 token，且 provider 仍可能计费。
- 去工具 final turn 作为 Work 主机制：缓存与语义问题。
- 静默停止：用户无法知道为什么停、如何继续。

### D8 降级阶梯：先省上下文/并行，最后才动模型；验收预算封存

**决策**

1. 固定降级顺序（从便宜到贵）：
   0. 停掉本 Work 的非必要后台/巡逻；
   1. 确定性 observation masking / 上下文裁剪（不额外调模型）；
   2. 停止新 fan-out、降低并发、只保留必要子任务；
   3. 收紧 `max_output_tokens`、限制付费工具；
   4. 仅在任务边界降模型档位（先算缓存重建最坏成本）；
   5. 只减少**额外**验收重复次数，首次独立验收不可减；
   6. 硬停新派发，产出部分回执，申请追加或接受部分结果。
2. 验收预算封存：默认 Work 金额预算的 15%，且不低于“一次独立验收 p90 成本”的 `verification_floor`。PM/Worker 不能花；降级 0–4 不能动；只有第 5 档可以减少重复次数，不能降 Verifier 档位、不能取消首次验收、不能自验。
3. 如果 Work 创建时的预算连 `verification_floor` 都不够：managed 模式拒绝创建或要求显式“接受可能 Unverified”；personal 模式警告并记录 `unverifiable_budget`。预算不足时返回 `Unverified`，绝不自动 `Accepted`。
4. 每次降级写 `DegradationApplied`：级别、原因、预期节省、实际节省、影响的节点；回到正常只在阶段边界，带迟滞，避免抖动。
5. 缓存感知：模型切换会破坏前缀缓存，必须把“重建缓存的最坏成本”计入降级收益；若净节省 ≤ 0，不降模型，改用裁剪/并发。
6. 降级顺序是初始策略，不是真理；上线前用消融实验验证“先裁剪/先减并行/先降模型”的实际质量-成本曲线。

**理由**

最便宜的节省通常来自不必要上下文和过度并行，而不是换小模型；换模型有缓存重建与质量风险。验收独立性是产品承诺，不能用预算紧张作为跳过验收的理由。

**依据**

[41] observation masking；[18][19][23] 缓存失效与切模型代价；[36][37][38] 级联/路由的收益与条件；[45] pass^k；[46] 自评偏差与自纠退化；[44] 验证失败分类；[1] 独立验收；[26] Devin 分支停止。

**反面证据与应对**

- 降级顺序未经验证：先影子/消融，不直接作为默认；每档记录节省与质量差。
- 模型降级可能显著降质：质量底线 + 只在任务边界 + 仅对实测有节省的类别启用。
- 减少验收重复可能增加误判完成：只减额外重复，保留首次独立验收；用 pass^k 评估。
- 15% 验收预算可能过高/过低：用历史 p90 校准 `verification_floor`；按任务类别配置。

**被否决的备选**

- 先降模型：缓存重建 + 质量风险，通常不是最便宜的第一步。
- 先砍验收：直接损害产品核心承诺。
- 先停全部并行：可能省得少、伤吞吐；应作为第二档而非第一档。
- 无验收预算：PM 会在紧张时把验收钱花掉。

### D9 烧预算熔断：只冻结分支，不冻结租户；先影子后执行

**决策**

1. 每个分支（Work/Run/节点）有 `BurnCircuit`，信号包括：重试比例 > 30%、`loop_guard` 任一检测器达到硬阈值、连续 5 次请求/10 分钟无新证据或无验收进展、烧钱速率 > 任务类别 p95 的 3×、429/5xx 风暴、同一失败码重复。
2. 动作：冻结该分支的新派发；在途结算；取消排队项；发 `CircuitOpened`；冷却 5 分钟起、指数退避到 60 分钟；连续 3 次跳闸后必须人工恢复。其它 Work/分支不受影响。
3. 区分“贵但有进展”和“烧钱无进展”：进展信号包括新增已验证事实、测试通过数增加、验收状态变化、产物 diff 前进；只有无进展/高重试/循环才跳闸。
4. 先影子模式：记录“本应跳闸”但不动作，积累 N 个 Work 后评估精确率/召回；阈值按任务类别校准后再启用。
5. 浪费归因：把失败/放弃尝试的费用按 MAST 类别（step repetition、loop、premature termination 等）汇总，供 PM 改派工与评测使用；归因是诊断，不是因果结论。

**理由**

重试和循环是最隐蔽的预算杀手；分支局部冻结能止损又不误伤其它 Work；先影子避免启发式阈值误杀生产力。

**依据**

[34] Metastable failures（重试放大）；[32] SRE retry budget/load shedding；[33] AWS 单一重试层/退避；[10] Kiana 12 个 loop detector；[44] MAST；[55] Claude Code tokenBudget 的收益递减信号（0.9/500/3 次）。

**反面证据与应对**

- 阈值是启发式，可能误杀：影子校准、人工恢复、分支局部、保留验收。
- “无进展”难判定：用多信号（证据/测试/验收/diff）+ 最小观察窗口；PM 可申诉。
- 与 429 退避叠加：429 先走 provider backoff，不直接开熔断；持续 429 才升级。
- 熔断本身可能掩盖真实 bug：事件带信号快照与上下文，便于复盘。

**被否决的备选**

- 全局熔断：一个坏 Work 冻结所有工作。
- 不熔断、只靠预算上限：会把预算烧在无进展循环上。
- 固定请求数上限：无法区分“长任务正常”与“循环烧钱”。

### D10 墙钟、并发与队列：截止时间不是计数器；等待时间不计入工作时长

**决策**

1. 墙钟是 `Deadline`（绝对时间），不是累计消费。Work/Run/stage/request 各有 deadline；请求超时从剩余 deadline 推导，不能超过父 deadline。
2. 分离 `WorkingMillis`（实际执行/模型生成/工具运行）与 `WaitingMillis`（429 退避、队列、审批、信号量）。等待不计入 working 预算，但**计入 deadline**；两者都上报。
3. 并发是预算维度：每个 `(provider, model, user)` 有 `Inflight` 上限（默认 2）；每个 Work/节点也有上限。队列有最大深度与最大等待年龄；超过就拒绝/降级/延后，不无限排队。
4. 并发自适应：成功时缓慢加（AIMD +1），429/超时时减半；上限受 provider 配额与本地策略约束；不允许为了吞吐突破硬预算。
5. 所有取消走 `CancellationToken`，沿调用链传递；取消后不再派发子任务，正在进行的请求按 D3 结算。
6. 工具调用有独立超时与输出上限；工具超时取消并记 `ToolTimeout`，不把等待时间算进模型工作时长。

**理由**

现有 `max_wall_clock_ms` 是事后 `begin_turn` 检查；长队列/审批等待会把“墙钟”变成误杀；并发不计量会导致 429 风暴和预算超卖。

**依据**

[51] Inspect 的 `working_limit` 与等待时间；[32] SRE criticality/load shedding；[35] SEDA 的队列与准入；[22] OpenAI rate limits；[5] Kiana 现有墙钟逻辑；[52] 45 分钟单次模型调用上限；[56] `CancellationToken` 约束。

**反面证据与应对**

- 排除等待会让 Work 实际挂很久：deadline 仍然严格；审批有超时。
- AIMD 可能振荡：加性增、乘性减 + 冷却窗口；按模型分别调。
- 队列拒绝会让用户看到失败：返回 `QueueDeferred { retry_after }`，由 PM/UI 决定等待或缩规模。

**被否决的备选**

- 墙钟当累计计数器：无法区分等待与工作。
- 统一请求超时：长任务被误杀，短任务等太久。
- 无限队列：延迟不可控，且占用预算预留。

### D11 配额与 429：三本账分开；fail-closed 读取；租户超配按关键性

**决策**

1. 三本账分开，不强行换算：
   - **Work 预算**：Kiana 内部 USD 账本，准入权威。
   - **用户/租户配额**：按日/月窗口的 USD 或请求数，Kiana 策略执行。
   - **provider 配额**：RPM/ITPM/OTPM 等外部单位，按 provider 规则计量（Anthropic：ITPM 计 cache creation、不计 cache read；OTPM 计实际输出；headers 近似并按千位取整 [20]）。
2. 本地同时存“结算账单”和“provider 配额计量”，两者不 1:1 对账；报表分别展示。provider 配额只用于节流/退避，不替代 USD 硬闸。
3. 429/限额分类（按状态码 + body，不只按状态码）：
   - 容量/速率：可重试，指数退避 + 抖动，降低并发；
   - provider spend cap / 账户余额：不可重试，阻止新 Work 派发，标 `ProviderCap`；
   - 用户/组织 spend limit（400/429）：fail fast，不重试，提示管理员；
   - 认证/权限/其它 5xx：走普通错误/有限重试。
4. 权威配额读取失败：准入侧 **fail-closed**（拒绝新派发）或只给 60s 租约并标 `quota_unverified`；managed 模式默认拒绝，personal 模式可配置短租约。绝不在读取失败时静默无限。
5. 租户允许超配（Work 上限之和 > 租户硬顶），准入按 `criticality`：`Acceptance > Execute > Explore > Patrol`；先拒绝/延后低关键性；不抢占在途；租户管理员可转账。
6. BYOK/本地模型：显式 0 价，但 provider 配额仍计；不能因为 0 价就绕过并发/配额。
7. 突发额度只来自观测到的 provider 余量；不做超过硬顶的投机性突发。

**理由**

USD 与 provider 配额是不同单位；把两者强行换算会在缓存/推理/批次口径上出错。429 的原因不同，统一退避会浪费或触发封禁。fail-closed 保护花费，但用短租约和清晰错误降低可用性损失。

**依据**

[20] Anthropic ITPM/OTPM 与 headers；[22] OpenAI rate limits；[48] AutoGPT Redis fail-closed 与 `skip_daily`；[26] Devin 多级预算；[30] K8s 配额；[32] SRE 过载丢弃；[33] AWS 退避。

**反面证据与应对**

- fail-closed 会降低可用性：短租约 + 本地缓存 + 明确 `QuotaUnavailable`；用户可显式允许降级为“仅估算”。
- provider headers 不精确：同时保留本地计量；以 429 为准触发退避，不用 headers 做硬闸。
- 租户超配可能不公平：criticality + 上限 + 审计；长期用配额而非超配。
- 429 分类会误判：保存 response body 摘要与 request id；按 provider 适配器维护分类表。

**被否决的备选**

- 把 provider 配额换算成 USD 统一账本：口径不一致，且 headers 不精确。
- 配额读取失败 fail-open：会超支。
- 严格按 Work 切租户配额：浪费，无法应对突发。

### D12 事件、解释、追加预算与对账：停要停得明白，继续要有路径

**决策**

1. 所有预算状态变化写 append-only `BudgetEvent`，用 `kiana-json` 序列化；事件带 `schemaVersion`、`work_uid`、`run_id`、时间、金额/token、来源。关键事件：`EnvelopeCreated`、`BudgetTransferred`、`DispatchReserved`、`ReservationInflight`、`UsageSettled`、`ReservationReleased`、`DegradationApplied`、`WarningRaised`、`BudgetBlocked`、`CircuitOpened`、`CircuitClosed`、`ReconciliationRecorded`。
2. `BudgetBlocked` 必含：作用域、实体、维度、上限、已用、在途预留、时间窗、原因（`InsufficientRemaining` / `HardCap` / `ProviderCap` / `QuotaExhausted` / `UnpricedModel` / `CircuitOpen`）、`retry_after`、可选用户动作。UI 不得只显示“预算不足”。
3. `/work budget` 展示：已花/剩余/在途预留/验收封存；按用途（执行/验收/压缩/巡检）、模型、Worker 的前三成本驱动；预测 vs 实际；降级级别；熔断状态；provider 配额与本地账单的差异。警告沿用 `[0.5, 0.8]`，每个阈值只报一次。
4. 追加预算走 approval-center 的 `BudgetTopUpRequest`：选项 `Temporary`（当前 Run）、`Permanent`（Work 上限）、`AcceptPartial`、`Wait`；超时默认拒绝；PM 只能发起，用户/管理员批准；临时追加不得超过父节点剩余，除非父级管理员转账。所有追加/转移审计。
5. 解释话术固定包含：“不会再有新请求发出；已发出的在途请求仍可能产生费用，上界为 X；当前产物/证据如下；未知项如下；可选动作如下。” 禁止把预算停止说成任务完成。
6. 对账：后台低频任务读取 provider usage/cost API（Anthropic 用量约 5 分钟、成本约 1 天 [21]；其它 provider 类似），按日/模型/账户比对本地账本；写 `ReconciliationRecord`；**不**回写准入余额；偏差超过阈值（金额 5% 或 $1，先取小者）告警并触发价格表复核。最终账单与本地账本的差异在报表中保留。
7. 指标/日志：telemetry 只带 scope/任务类别/模型等低基数标签，不带 `work_uid`/用户文本；日志不记录 prompt 正文与密钥。

**理由**

用户需要的不是“失败”，而是“为什么停、花了什么、还能怎么做”。provider 账单延迟意味着实时对账不可能，必须把“准入权威”和“事后审计”分开，否则会为了追账单而破坏可用性。

**依据**

[21] 用量/成本 API 延迟；[26] Devin 追加预算与硬限语义；[24] Claude Code `error_max_budget_usd`；[54] OpenHands 区分用户/组织预算错误；[49] Pydantic `cost_limit`；[56] kiana-json 与单线程约束；[1] 用户需要清楚解释。

**反面证据与应对**

- 追加提示会打断工作流：可预授权策略、批量提示、只在硬停时弹一次；默认不自动加钱。
- 审批延迟：临时追加支持“预授权额度”；超时拒绝并给部分回执。
- 对账可能暴露本地低估：不篡改历史，只调未来价格表与告警；保留差异字段。
- 成本数据可能含敏感信息：只存金额/模型/用途，不存 prompt；报表按 Work 权限过滤。

**被否决的备选**

- 静默停止：用户无法恢复。
- 默认自动追加：违背用户预算控制。
- 用 provider 账单做实时硬闸：延迟导致超支或误停。
- 只记总数、不做用途/Worker 归因：无法解释、无法降级。

### D13 模型档位联动：只在有实测节省的任务类别切换，验收模型不降档

**决策**

1. 路由输入：节点类别（Plan / Execute / Verify / Compact / Extract）、剩余预算、质量底线、该任务类别的历史实测节省、缓存状态；输出：模型档位 + 理由 + 预期成本 + 缓存重建成本。
2. 档位：`Small`（抽取/摘要/简单编辑/巡检）、`Default`（执行）、`High`（规划、复杂修复、独立验收）。Verifier 不得低于质量底线；PM 的档位按任务关键性选择，不能为了省钱把规划降到无法拆解任务。
3. 升级：只有剩余额度 ≥ 升级的 p90 差额且验收预算完好时才允许；降级：只在任务/阶段边界，先算缓存重建最坏成本，净节省 ≤ 0 不降。
4. 只在有实测节省的任务类别启用自动切换；没有数据时固定用户选择。每次选择写 `ModelChoice { tier, reason, expected_cost, actual_cost, cache_rebuild_cost }`，供评测。
5. 不把“Worker 一律用小模型”作为默认；多 Agent 的收益依赖任务结构 [43]，模型档位必须与任务难度和验收要求联合评估。

**理由**

档位切换是预算杠杆，但换模型会破坏缓存、可能降低质量；只有实测净节省为正才值得。验收模型降档会直接破坏产品承诺。

**依据**

[36] FrugalGPT cascade；[37] RouteLLM；[38] TALE；[18][19][23] 缓存失效；[17] effort tier；[43] 多 Agent 不总是更好；[42] 成本-准确率联合评估。

**反面证据与应对**

- 路由收益任务相关：按类别 A/B；无数据不自动切。
- 降档可能降质：质量底线 + 验收独立 + 只在边界。
- 缓存重建可能吃掉节省：把重建成本计入决策；必要时保持同模型。
- 升级可能挤占验收：预留检查；验收预算优先。

**被否决的备选**

- 固定最强模型：成本不可控。
- 一律最便宜：质量/验收风险。
- 按 Work 全局切模型：缓存与质量波动大；应按节点类别/边界。

### D14 持久化、版本与迁移：新 crate + 追加事件 + 快照，Work header 不放余额

**决策**

1. 新建 `kiana-budget` crate：纯领域类型、价格表、信封树、预留账本、预测器、熔断策略；不依赖 I/O、不依赖 session。`kiana-session` 在其上实现 `BudgetService` 与持久化。
2. 持久化用 `kiana-durable` 文档 `kiana.budget.ledger`，按 owner conversation 分文档；按 `work_uid` 存追加事件批次；每 256 个事件或 1 MiB 做一次快照；加载时重放 + 校验和；损坏时 fail-closed（阻止新派发并报诊断），不得重置为 0。
3. 单写者：预算账本只在 owner conversation 的 LocalSet 线程写；其它任务只读快照。若需要跨任务观测，仅把**镜像计数**放 atomic，authority 仍在账本。
4. Work header 不存余额：`WORK-DOMAIN-MODEL.md` 的 header 是 Work 状态唯一权威，预算余额是执行态，不应写进 header 造成双写。Work/Run 只保留 `budget_envelope_id` 与只读摘要；`/work status` 从账本读。
5. `fork_copy` 新 `work_uid` → 新信封，历史用量只展示；`fork_reference` 只读共享 owner 信封；`resume_work` 沿用原信封。与 W1/W3 一致。
6. 迁移：v0（无账本）→ v1（事件账本）。旧 `BudgetConfig`/`WorkRequest.token_budget` 转成 Work/子信封的初始上限；历史花费未知，记 `opening_balance_unknown`，**不伪造 0 或估算值**。旧二进制忽略新文档；回滚保留文档。schema 有 `version` 与迁移记录。
7. 配置：在 `kiana-config` 增加 schema 化的 `budget` 段（默认上限、比例、TTL、熔断、价格表路径）与 `prices` 段；保留 `settings.extra["budget"]` 旧读取作为兼容层一个 release；env 覆盖按现有 A/B 类规则。CLI 保留 `--max-cost-usd` 等，增加 `--budget-policy`、`--allow-unpriced`、`--budget-report`。
8. 所有落盘/协议 JSON 通过 `kiana-json` 的 `stringify`/`format_js_number`/`sort_js_keys`；金额用整数 micro-USD，时间用 i64 ms。

**理由**

预算必须是可重放、可审计、崩溃恢复的账本；放进 Work header 会破坏单一权威与版本迁移。新 crate 让领域逻辑可单测，session 只做接线与持久化。

**依据**

[2] Work header 权威与 W1/W3；[13] kiana-json 约束；[14][15] 现有配置/CLI/SDK 接线；[16] kiana-durable；[56] LocalSet/`!Send` 与依赖约束。

**反面证据与应对**

- 事件日志膨胀：快照 + 按 Work 分段 + 归档；只保留对账需要的明细，报表可聚合。
- 重放开销：快照 + 增量事件；启动只加载活跃 Work，冷 Work 懒加载。
- 历史花费未知：显式 `opening_balance_unknown`，报表单列，不参与硬闸回溯。
- 文档损坏：校验和 + fail-closed + 备份；不自动重建为 0。

**被否决的备选**

- 只在内存：重启丢账，无法恢复。
- 写进 Work header：双权威、迁移风险、并发写冲突。
- 引入独立数据库：当前单机/本地优先，运维成本过高；`kiana-durable` 已够。
- 用 f64 存金额：格式与累计误差。

### D15 维度扩展与旧兼容：新维度只在新类型；旧 `BudgetKind` 不改 wire

**决策**

1. `kiana-budget` 定义新的 `BudgetDimension`：`CostMicroUsd`、`Tokens { model_family, tokenizer_version }`、`Turns`、`ProviderAttempts`、`ToolCalls`、`WorkingMillis`、`Inflight`、`RetryAttempts`。`DeadlineMillis` 是绝对时间，不是累计维度。
2. 保留 `kiana-agent-core::BudgetKind` 的四个变体与序列化字符串不变，避免旧事件/旧消费者破坏；新增 `LegacyBudgetConfig -> Envelope` 适配器。新事件用新类型 + `schemaVersion`，旧消费者忽略未知字段/类型。
3. 只对“配置了上限”的维度做硬闸；未配置的维度仍然计量、展示，但不阻止派发。默认 Work 信封启用 Cost + Turns + ProviderAttempts + Inflight + Deadline；Token 仅作为同模型节流。
4. `BudgetConfig.max_tokens` 映射为旧口径 Token 维度（净输入+输出+cache read+cache write），仅用于兼容；混合模型 Work 中该 cap 只作展示/保守节流，不作跨模型硬闸。新 Work 默认不设 token 硬闸，除非用户显式要求。
5. `WorkRequest.token_budget` / `max_turns` / `timeout_seconds` / `max_calls` 保留；新 `WorkRequest.budget` 优先；两者冲突时以新字段为准并记录 `LegacyConflict` 警告；旧字段一个 release 后 deprecated。
6. 不引入几十个维度；每新增一个维度必须有明确的计量来源、归属和测试，否则只记事件不设闸。

**理由**

增量迁移比一次性替换安全；旧 token 预算语义不能直接当跨模型硬闸；只对配置维度执行硬闸，避免“默认无限严格”导致不可用。

**依据**

[3] `BudgetKind`/`BudgetConfig` 现状；[8] `WorkRequest` 现有字段；[14][15] 配置/CLI；[2] 版本迁移；[12] token 分类。

**反面证据与应对**

- 新旧两套预算并存会混淆：适配器 + 优先级 + 警告 + 一个 release 的弃用窗口；文档明确“Cost 主、Token 辅”。
- 旧 token cap 在混合模型下不公平：标记 legacy，只在同模型生效；跨模型只展示。
- 新维度太多：评审门禁：没有计量来源与归属就不加。

**被否决的备选**

- 直接替换 `BudgetKind`：破坏 wire/旧快照。
- 只保留新字段、不兼容旧 SDK：破坏现有入口。
- 只做金额一个维度：无法覆盖轮次/并发/重试等运营上限。

## 数据结构与接口草图（Rust 风格伪代码即可）

> 省略 `derive`、`use` 与错误类型细节；命名按 Kiana 现有 camelCase 序列化约定。金额一律 `MicroUsd(i64)`。

```rust
pub struct MicroUsd(pub i64);

pub enum BudgetDimension {
    CostMicroUsd,
    Tokens { model_family: String, tokenizer_version: String },
    Turns,
    ProviderAttempts,
    ToolCalls,
    WorkingMillis,
    Inflight,
    RetryAttempts,
}

pub struct Limit {
    pub max: i64,                 // 金额/token/计数；按维度解释
    pub window: Option<BudgetWindow>, // None = Work 生命周期；Some = 日/月/滚动窗
    pub enforcement: Enforcement, // Hard | WarnOnly
}

pub struct Envelope {
    pub id: EnvelopeId,
    pub parent: Option<EnvelopeId>,
    pub scope: BudgetScope,
    pub limits: BTreeMap<DimensionKey, Limit>,
    pub allocation: BTreeMap<DimensionKey, i64>, // 建议值，可被兄弟合计超过
    pub criticality: Criticality,
    pub policy: EnvelopePolicy,
    pub created_at_ms: i64,
}

pub enum BudgetScope {
    Tenant { tenant_id: String },
    User { user_id: String },
    Work { work_uid: String },
    Run { work_uid: String, run_id: String },
    PlanNode { work_uid: String, run_id: String, node_id: String },
    Worker { work_uid: String, run_id: String, worker_id: String },
    Purpose { work_uid: String, purpose: SpendPurpose },
    System { class: SystemClass },
}

pub enum SpendPurpose { Plan, Execute, Verify, Recheck, Compact, Patrol, Extract }
pub enum Criticality { Acceptance, Execute, Explore, Patrol }
pub enum SystemClass { SharedPrefix, BackgroundPatrol, Admin }

pub struct TokenUsage {
    pub input: u64,              // 净输入，不含缓存
    pub cache_read: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,     // 1h 写是 cache_write 的子集；5m = 总写 - 1h
    pub output: u64,             // 含 reasoning
    pub reasoning: Option<u64>,  // 信息项，不重复计费
}

pub struct CostEstimate {
    pub input_tokens_upper: u64,
    pub max_output_tokens: u64,
    pub cold_cache: bool,
    pub price_version: String,
    pub worst_case: MicroUsd,
    pub p50: Option<MicroUsd>,
    pub p90: Option<MicroUsd>,
    pub safety_margin_ratio: f64, // 默认 0.10
}

pub struct Reservation {
    pub id: ReservationId,
    pub dispatch_id: DispatchId,
    pub attempt_index: u32,
    pub envelope: EnvelopeId,
    pub ancestor_path: Vec<EnvelopeId>,
    pub purpose: SpendPurpose,
    pub estimate: CostEstimate,
    pub holds: BTreeMap<DimensionKey, i64>,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    pub state: ReservationState,
}

pub enum ReservationState {
    Reserved { expires_at_ms: i64 },
    InFlight { started_at_ms: i64, last_heartbeat_ms: i64 },
    Settled { settlement_id: String },
    Released { reason: ReleaseReason },
}

pub struct UsageRecord {
    pub attempt_id: String,
    pub reservation_id: ReservationId,
    pub dispatch_id: DispatchId,
    pub work_uid: String,
    pub run_id: String,
    pub node_id: Option<String>,
    pub worker_id: Option<String>,
    pub purpose: SpendPurpose,
    pub retry_index: u32,
    pub model: ModelRef,
    pub provider: String,
    pub tokenizer_version: String,
    pub tokens: TokenUsage,
    pub cost: CostBreakdown,
    pub latency_ms: u64,
    pub waiting_ms: u64,
    pub failed: bool,
    pub usage_status: UsageStatus, // Reported | SentNoUsage | NotSent
}

pub struct CostBreakdown {
    pub input: MicroUsd,
    pub cache_read: MicroUsd,
    pub cache_write_5m: MicroUsd,
    pub cache_write_1h: MicroUsd,
    pub output: MicroUsd,
    pub tools: MicroUsd,
    pub total: MicroUsd,
    pub source: CostSource,       // ProviderReported | PriceBook | Unpriced
    pub price_version: String,
    pub rounding_micro_usd: i64,
}

pub struct BudgetBlocked {
    pub scope: BudgetScope,
    pub entity_id: String,
    pub dimension: BudgetDimension,
    pub limit: i64,
    pub used: i64,
    pub outstanding: i64,
    pub window: Option<BudgetWindow>,
    pub reason: BlockReason,
    pub retry_after_ms: Option<u64>,
    pub actions: Vec<UserAction>, // TopUpTemporary | TopUpPermanent | AcceptPartial | Wait
}

pub trait BudgetLedger {
    fn create_envelope(&mut self, req: CreateEnvelope) -> Result<Envelope, BudgetError>;
    fn reserve(&mut self, req: ReserveRequest) -> Result<Admission, BudgetError>;
    fn mark_inflight(&mut self, id: &ReservationId, at_ms: i64) -> Result<(), BudgetError>;
    fn heartbeat(&mut self, id: &ReservationId, at_ms: i64) -> Result<(), BudgetError>;
    fn settle(&mut self, id: &ReservationId, usage: UsageRecord) -> Result<Settlement, BudgetError>;
    fn release(&mut self, id: &ReservationId, reason: ReleaseReason) -> Result<(), BudgetError>;
    fn transfer(&mut self, req: TransferRequest) -> Result<Transfer, BudgetError>;
    fn snapshot(&self, scope: &BudgetScope) -> BudgetSnapshot;
    fn replay(events: impl Iterator<Item = BudgetEvent>) -> Result<LedgerState, ReplayError>;
}

pub enum Admission {
    Admit { reservation: Reservation, permit: DispatchPermit },
    Degrade { reservation: Reservation, plan: DegradePlan },
    Deny { blocked: BudgetBlocked },
}

pub struct DispatchPermit {
    pub dispatch_id: DispatchId,
    pub reservation_id: ReservationId,
    committed: bool,
}

impl Drop for DispatchPermit {
    fn drop(&mut self) {
        if !self.committed {
            // 入队失败/调用方早退：排队释放，不在 Drop 里做 async I/O。
            self.release_on_drop();
        }
    }
}

pub struct BudgetPolicy {
    pub default_work_limit: Option<MicroUsd>,
    pub acceptance_reserve_ratio: f64,      // 初始 0.15
    pub verification_floor: Option<MicroUsd>,
    pub compaction_cap_ratio: f64,          // 初始 0.10
    pub retry_budget_ratio: f64,            // 初始 0.10
    pub max_attempts_per_request: u32,      // 初始 3
    pub reservation_ttl_ms: u64,            // 初始 120_000
    pub safety_margin_ratio: f64,           // 初始 0.10
    pub degrade_thresholds: Vec<DegradeThreshold>,
    pub breaker: BreakerPolicy,
    pub max_inflight: BTreeMap<String, u32>,
}

pub struct WorkForecast {
    pub p50: MicroUsd,
    pub p90: MicroUsd,
    pub cold_start: bool,
    pub sample_size: u32,
    pub features: ForecastFeatures,
    pub confidence: f64,
}
```

事件与持久化：

```rust
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum BudgetEvent {
    EnvelopeCreated { schema_version: u32, envelope: Envelope },
    BudgetTransferred { schema_version: u32, transfer: Transfer },
    DispatchReserved { schema_version: u32, reservation: Reservation },
    ReservationInflight { schema_version: u32, reservation_id: ReservationId, at_ms: i64 },
    UsageSettled { schema_version: u32, usage: UsageRecord, settlement: Settlement },
    ReservationReleased { schema_version: u32, reservation_id: ReservationId, reason: ReleaseReason },
    DegradationApplied { schema_version: u32, plan: DegradePlan, actual_savings: MicroUsd },
    WarningRaised { schema_version: u32, scope: BudgetScope, ratio: f64 },
    BudgetBlocked { schema_version: u32, blocked: BudgetBlocked },
    CircuitOpened { schema_version: u32, branch: String, signals: CircuitSignals },
    CircuitClosed { schema_version: u32, branch: String, reason: String },
    ReconciliationRecorded { schema_version: u32, record: ReconciliationRecord },
}
```

## 与其他模块的接口

| 模块 | 本模块提供 | 本模块需要 | 不变量 |
|---|---|---|---|
| work-ledger / WorkStore | `create_envelope(work_uid, limit)`、`WorkBudgetSummary`、`RunBudgetTerminal` | `work_uid`/`run_id`/`node_id` 生命周期、`begin_run`/`finish_run`/`submit_work` 事件 | 预算不在 Work header 里双写；Work/Run 状态仍由 WorkStore 权威；预算阻塞映射为 Run 的 `awaiting_approval` 或终态 `BudgetExhausted`，不得自动 Accepted |
| work-scheduler | `DispatchGate::admit()`、`DispatchPermit`、`BudgetBlocked`、criticality | 队列槽位、优先级、抢占/取消通知 | 固定顺序预算→调度；一次 `DispatchCommitted` 提交；调度不得绕过 permit 启动 Worker |
| context-compiler | `estimate_request()`、`can_afford()`、缓存命中/重建估价、`compaction` 子信封 | 请求上下文 token 上界、prefix hash、压缩计划、模型选择 | 派发前必须给出可计数的输入上界；裁剪算法不归预算管；压缩不能吃验收预算 |
| agent-orchestration / PM / Sub-PM | `grant_child()`、`top_up_request()`、`budget_summary()`、`degrade_plan()` | 子任务/Worker 生命周期、任务类别、质量底线 | PM 只能在自己 Work 内调配；不能提高 Work 上限；不能动验收封存 |
| subagent runtime | `reserve_for_subagent()`、`settle_usage()`、`release`、`BudgetHandle` | `prepare_subagent`、`resume_subagent`、usage 回调、取消 | 每个 attempt 一条 usage；`TokenBudget` 旧接口适配；不重复结算 |
| approval-center | `BudgetTopUpRequest`、`BudgetRevoked`、审批结果 | 审批通道、超时策略、权限主体 | 预算审批不是权限审批；默认超时拒绝；PM 不能自批 |
| human-attention / UI | `BudgetBlocked`、`WorkBudgetSummary`、`/work budget`、警告 | 展示位、通知策略、用户选择 | 每个阈值只报一次；不展示 prompt 正文；明确“在途上界” |
| eval-and-gates | `UsageRecord` 查询、`cost_per_accepted`、`verification_spend`、验收预算策略 | 验收判定、pass^k、任务类别 | 预算只保证验收有钱，不参与通过/失败判定 |
| telemetry | 预算事件镜像、低基数指标 | 现有 `TypedMetrics` | 只做观测，不做准入权威；标签不含 `work_uid`/用户文本 |
| config | `budget`/`prices` schema、默认值、迁移、env 覆盖 | 用户设置、CLI/SDK 入口 | 旧 `settings.extra["budget"]` 兼容一个 release；价格表版本化 |
| storage / kiana-json | `kiana.budget.ledger` 文档、快照、重放、校验和 | durable 文档 API、`stringify`/`sort_js_keys` | 所有落盘 JSON 走 `kiana-json`；整数 micro-USD；单写者 |

**派发时序（正常路径）**

```text
PM/Worker
  -> context-compiler: build_request(node, model, max_output)
  <- RequestEnvelope { input_tokens_upper, prefix_hash, tools, max_output }
  -> BudgetGate.admit(DispatchRequest)
       -> BudgetLedger.reserve()            // 同步，跨祖先占用
       -> work-scheduler.enqueue(dispatch)  // 同步，同一临界区
       -> durable.append(DispatchCommitted) // 一次提交
  <- DispatchPermit + Reservation
  -> scheduler.start(worker)
  -> provider call (no SDK-internal retry)
  <- Usage
  -> BudgetLedger.settle(reservation, UsageRecord)
       -> release difference / charge overage / emit UsageSettled
```

**失败/取消路径**：`reserve` 失败 → 不 enqueue；`enqueue` 失败 → `release(SchedulerRejected)`；`start` 前取消 → `release(CancelledBeforeSend)`；provider 返回后取消/超时 → `settle` 或 `release(CancelledAfterSend)` 并标 unverified；进程崩溃 → 启动扫描；Run 结束 → 释放该 Run 所有未结算预留。

## Kiana 现状差距与落地切入点

### 现状（以本地代码为准）

| 能力 | 现状 | 差距 |
|---|---|---|
| 预算维度 | `BudgetKind::{Turn,Token,Cost,WallClock}`，`BudgetConfig` 四个 cap + `warn_ratios=[0.5,0.8]` [3] | 无 attempt、tool、concurrency、queue、retry、working time；无 Deadline 语义 |
| 执行点 | `agent_loop` 每个 provider 请求前 `controller.begin_turn()`，请求后 `record_usage()` [4:649-676, 786-807]；`begin_turn` 基于上一轮已用；token/cost 触发 `force_final`，final turn 去掉 tools [3:408-507] | 事后检查，必然多一条请求；final turn 去工具破坏缓存、可能诱导编造；无预留 |
| 成本口径 | `UsageCost` 为 f64，`record_usage` 使用 `usage.total_tokens`，`cost_known` 由模型价格/provider 上报推断 [3:390-406, 12:525-568] | 无价格表版本、无 micro-USD、无 cache class 计价、无 `Unpriced` 状态 |
| token 分类 | `Usage` 有 input/output/cache_read/cache_write/cache_write1h/reasoning [12:549-568]；subagent `billable_tokens` 把四类直接相加 [7:431-437] | cache read 按全价 token 计入，成本/配额失真 |
| 层级 | staged Work 已有 `min(stage_budget, work_limit - work_budget_used)` [5:54, 155-159, 245, 673-685]；subagent `TokenBudget` 单维 `AtomicU64` [6:228-266] | 无祖先硬顶、无共享池、无预留、无金额/并发；stage 只在开始时算一次 |
| 结算 | subagent `sync_budget` 在 usage 更新后 `consume`，耗尽则 Failed+TokenCapped [6:849-869]；`consume` 先 `fetch_add` 再比较 [6:263-266] | 先花后判；无幂等、无释放、无超支处理；失败/重试路径不统一 |
| 持久化 | 预算状态在内存；Work v2 header 无预算字段 [2]；`work_context.rs` 无预算投影 [9] | 无 durable 账本、无重放、无快照、无迁移 |
| 事件/指标 | `kiana-telemetry` 只有通用 counter/updown/histogram [11:255-337]；无预算事件 | 无 `BudgetBlocked`/降级/熔断/对账事件，UI 无法解释 |
| 配额/429 | 无 provider 配额计量、无 429 分类、无租户/用户配额；重试散落在 provider/SDK | 无法与 provider 配额协同，容易 429 风暴 |
| 配置/入口 | `settings.extra["budget"]` 松散读取 [14:617-648]；CLI `--max-cost-usd`、`--max-wall-clock-ms` [15:178, 474]；SDK/服务 `budget_config` [14:215, 15:1952, 2090-2095] | 无 schema 化 budget/prices、无策略/价格表/影子模式、无 `/work budget` |
| 调度 | 无独立 work-scheduler crate；当前是 stage 串行 + `prepare_subagent` 派发 [5:162, 8] | 无原子准入；预算与派发点未绑定 |
| 回执/验收 | 现有 `WorkResult`/usage 有 token 汇总；无预算停止类型；验收与执行共用预算 | 预算停止无法产出标准化部分回执；验收无独立封存 |
| 循环检测 | `loop_guard` 有 12 个检测器（Consecutive/Global/Alternating/ReadFile/ShellStagnation/ActionStagnation/InvalidArgument/ExecutionFailure/RepeatedThought/ContentChanting/LongCycle/TurnToolCallLimit）[10:52-75] | 未与预算/熔断联动；无浪费归因 |

### 差距归纳

1. **没有“先占后花”**：当前是“已花再判”，且 final turn 会多花一条请求；并发下可能超卖。
2. **没有统一账本**：Work/Run/Stage/Worker 的用量散在 `BudgetController`、`TokenBudget`、`Usage` 与报表里，无法按 Work 重放。
3. **没有金额主单位**：token 与 USD 两套语义混用，cache read 被当全价 token，跨模型无法比较。
4. **没有预算树**：staged 只有一层 `min`，subagent 只有单维 token；无法做 PM/Sub-PM/Worker 的祖先硬顶。
5. **没有验收/压缩/巡检分账**：降级时无法保护验收，也无法解释钱花在哪。
6. **没有配额/429/熔断/对账**：provider 侧限流与本地预算脱节，重试会放大。
7. **没有可解释的停止与追加路径**：用户只看到失败/continue，不知道剩余、在途、验收封存与选项。

### 落地切入点（按依赖顺序）

**阶段 0：纯领域 crate（可先合入，不接线）**

- 新建 `crates/kiana-budget`：`types.rs`、`price_book.rs`、`envelope.rs`、`ledger.rs`、`estimator.rs`、`breaker.rs`、`policy.rs`；`Cargo.toml` 加入 workspace；同步 `ARCHITECTURE.md` 附录 A 的依赖表（不升级现有依赖）。
- 只依赖 `serde`、`thiserror`、`kiana-json`（以及 workspace 已有的 ID 工具）；不依赖 session/agent-core。
- 单测覆盖 D1–D5 的纯逻辑：信封数学、预留/结算/释放、幂等、重放、价格表、预测分位。

**阶段 1：单 PM 单 Worker 最小闭环（对应用户第 1 条）**

- `crates/kiana-session/src/agent_session/budget.rs`：`BudgetService`（`Rc<RefCell<BudgetLedger>>` 或等价单写者） + durable append/snapshot。
- `crates/kiana-session/src/agent_session/dispatch.rs`：`DispatchGate::admit()`，先接 `prepare_subagent` 与 `work_stages` 的现有派发点；没有 scheduler 时用同步队列占位。
- `crates/kiana-session/src/agent_session/work_stages.rs:155-159, 673-685`：把 `staged_stage_token_budget` 的 `min` 改为“stage 信封预留”；保留旧函数作 fallback。
- `crates/kiana-session/src/subagent/runtime.rs:228-266, 849-869`：`TokenBudget` 换成 `BudgetHandle`（保留 `TokenBudget` 适配器给旧测试）；`sync_budget` 改为结算，不再先 `fetch_add` 后判。
- `crates/kiana-agent-core/src/agent_loop.rs:649-676, 786-807`：在请求前调用 `BudgetGate` 预留；请求后 `settle`；Err/abort 路径也必须 settle/release（当前 `stream_assistant_response(...).await?` 会跳过 `record_usage`，这是必须修的缺口）。
- `crates/kiana-agent-core/src/budget.rs`：保留 `BudgetController` 作为 legacy adapter；`BudgetKind`/`BudgetConfig` wire 不变（D15）。
- 最小配置：Work USD cap + Turns + Attempts + Inflight + Deadline；验收 15% 封存；硬停产出部分回执。

**阶段 2：Work 模式与可解释性**

- `crates/kiana-session/src/work_context.rs`：增加只读 `BudgetSnapshot` 投影（剩余、在途、验收封存、降级级别），不写 Work header；PM 的上下文里能看到“还能花多少”，但看不到原始 provider 账单。
- Work 创建：`create_work` 后 `create_envelope(work_uid)`；失败时 Work 仍可创建但标 `budget_unavailable`，禁止派发（不丢用户数据）。
- Run 终态：`finish_run` 触发该 Run 的未结算预留释放/结算；`BudgetExhausted` 作为 `SubagentStopReason` 的新增（版本化），不得映射为成功。
- 验收：`verification` 子信封；PM/Worker 不能写；Verifier 独立预算；`submit_work` 前检查无未结算预留（或先结算）。
- CLI/TUI：`/work budget`、`/work status` 增加剩余；`kiana doctor --budget` 显示价格表版本、unpriced 模型、账本校验、配额读取状态。
- 事件：先落 `BudgetBlocked`/`UsageSettled`/`DegradationApplied`，UI 消费；telemetry 镜像。

**阶段 3：配额、价格表、预测、熔断**

- `crates/kiana-config/src/settings/schema.rs` + `defaults.rs` + `migrations.rs`：新增 `budget`/`prices` 段；`agent_session_services.rs:617-648` 从 `extra` 切到 typed，保留旧读取。
- `crates/kiana-coding-agent/src/cli/args.rs` + `app.rs`：保留 `--max-cost-usd`/`--max-wall-clock-ms`，新增 `--budget-policy`/`--allow-unpriced`/`--budget-report`；`sdk.rs:217` 新增 `budget_policy`，旧 `budget_config` deprecated。
- Provider 配额适配器：Anthropic ITPM/OTPM、OpenAI TPM/RPM；429 分类表；fail-closed 读取。
- 预测器：先影子跑 N 个 Work，记录 `WorkForecast` 与 `forecast_error`；不改硬闸；稳定后再用于默认上限建议。
- 熔断：影子模式 → 校准 → 分支局部启用；`loop_guard` 信号接入。

**阶段 4：对账、评测与旧路径退役**

- `kiana-durable` 对账记录 + 低频任务；价格表复核；偏差报表。
- `kiana-evals` 接入预算策略与三臂实验；`harness.rs:2382` 的 `budget_config: None` 改为显式策略。
- 一个 release 后：`WorkRequest.token_budget` 等旧字段标 deprecated；final-turn 只保留单 Agent 兼容；旧 `settings.extra["budget"]` 移除。
- 若 Work 状态机需要正式的 `budget_exhausted` 子状态，另开 Work 域模型 v3 讨论；本模块先用 `awaiting_approval` + 终态 `BudgetExhausted`，不私改 Work header。

### 迁移与回滚

- v0 → v1：现有 `BudgetConfig` 值写入 Work 信封的初始上限；`WorkRequest.token_budget` 写 child Token limit；历史花费未知记 `opening_balance_unknown`，不伪造。
- 旧二进制读到新 `kiana.budget.ledger` 文档：忽略（不崩溃）；新二进制读旧数据：无账本则按 v0 处理，首次写时迁移。
- 回滚：保留账本文档与事件，不删除；旧版本继续用自己的 `BudgetController`；再次升级时幂等重放。
- 损坏：校验和失败 → `BudgetLedgerUnavailable`，阻止新派发，保留只读报表；不自动清零。

## 验证与评测

### 确定性测试（先于任何线上灰度）

| 编号 | 测试 | 断言 |
|---|---|---|
| T1 | `reservation_never_oversells_under_concurrency` | N 个并发派发争抢同一父信封，成功预留之和 ≤ 父 limit；其余得到 `BudgetBlocked`；无负余额 |
| T2 | `settle_releases_difference_and_charges_overage` | 预留 100、实际 60 → 释放 40；实际 120 → 记 120、负剩余、`ReservationBreach`、后续派发被拒 |
| T3 | `cancel_and_crash_recovery` | 未发送取消 → 全额释放；已发送取消 → 估算结算并标 unverified；崩溃后过期 Reserved 释放、stale InFlight 只结算一次 |
| T4 | `settle_idempotent_and_replay_byte_stable` | 同一 `(work_uid, dispatch_id, attempt)` 重复 settle 返回同一结果；事件重放后余额一致；`kiana-json` 输出字节稳定 |
| T5 | `ancestor_cap_blocks_child_but_not_sibling` | 子信封有 allocation，父 limit 已满 → 子拒绝；兄弟分支不受影响；父转账后恢复 |
| T6 | `cost_gate_across_models_token_gate_same_model` | 两个不同模型 token 不可比，只有 USD 硬闸能阻止；同一模型/tokenizer 的 token cap 生效；混合模型 Work 的 legacy token cap 只展示 |
| T7 | `insufficient_budget_makes_zero_provider_calls` | 剩余 < 最坏包络 → `admit` 拒绝，mock provider 调用计数为 0；无队列项 |
| T8 | `deadline_cancels_with_token_and_excludes_waiting` | deadline 到点通过 `CancellationToken` 取消；working 时间不含 429/队列/审批等待；deadline 仍包含等待 |
| T9 | `retry_storm_opens_circuit_and_caps_attempts` | 100 次连续失败：attempt ≤ 3/请求、重试预算耗尽、熔断打开、后续派发被拒；总费用不超过配置上限（含预留安全边际） |
| T10 | `degradation_order_and_acceptance_ringfence` | 阈值触发后先 masking、再减并行、再限输出/工具、最后模型；验收子信封余额不变；首次验收始终可派发 |
| T11 | `verification_independence_cannot_be_bought_away` | Worker 不能给自己验收；预算不足时返回 Unverified 而非 Accepted；降级不能降 Verifier 档位 |
| T12 | `dispatch_commit_atomic_and_compensating` | reserve 后 enqueue 失败 → 释放；enqueue 后提交失败 → 无孤儿；重放后队列与预留一致；重复 `dispatch_id` 不双花 |
| T13 | `cache_and_price_classes` | cache read 0.1x、5m 写 1.25x、1h 写 2x；unpriced 不是 0；provider 上报覆盖本地价；价格版本钉住 |
| T14 | `forecast_is_advisory_and_calibrates` | 预测不参与硬闸；golden 历史下 p50/p90 误差在容差内；`cold_start` 标低置信；误差归因到本 Work |
| T15 | `fork_and_cross_work_isolation` | `fork_copy` 新信封、不继承已用；`fork_reference` 只读；兄弟 Work 互不影响；父→子转账才可见 |
| T16 | `legacy_budget_config_adapter` | 旧 `BudgetKind`/`BudgetConfig` 序列化不变；`WorkRequest.token_budget` 映射为 child Token limit；冲突时新字段优先并告警 |

测试位置：`crates/kiana-budget/tests/*`（纯逻辑）、`crates/kiana-session/tests/budget_*.rs`（接线/持久化）、`crates/kiana-agent-core/tests/budget_*.rs`（loop 结算）、`crates/kiana-json/tests`（字节稳定）。快照用 `insta`；待审 `*.snap.new` 不入库。

### 评测指标

| 指标 | 定义 | 初始门槛（待校准） | 数据源 |
|---|---|---|---|
| 独立验收率 | 通过独立 Verifier 的 Work / 完成 Work | 不低于基线；三臂比较 | eval-and-gates |
| 误判完成率 | 声称完成但独立验收失败 / 声称完成 | 不高于基线 | eval-and-gates + 预算事件 |
| 每被接受产物成本 | 总成本 / 被接受产物数 | 三臂 Pareto 不劣于基线 | 账本 |
| 每被接受产物 token | 总 token / 被接受产物数 | 同上 | 账本 |
| 硬超支次数 | `settled > limit` 且超出 > 5% 的 Work 数 | 确定性测试 0；线上 0 为 P0 | 账本/对账 |
| 误停率 | 预算停止中“本可在 +10% 预算内完成”的比例 | < 2%（初值） | 回放/人工评审 |
| 不可估价调用占比 | `Unpriced` 调用 / 总调用 | < 1%（初值） | 账本 |
| 预测 p90 覆盖率 | 实际 ≤ p90 的 Work 比例 | ≥ 90%（初值） | 账本 |
| 预测 MAPE | `abs(actual - p50)/actual` 的中位数 | 按任务类别报告，不设统一值 | 账本 |
| 预留占用率 | 预留持有时间 / 总时间 | 观察；过高说明包络过保守 | 账本 |
| 降级节省与质量差 | 每档实际节省、验收率变化 | 节省 > 0 且质量差在容差内 | 实验 |
| 重试开销 | 重试费用 / 总费用 | 低于基线 | 账本 |
| 浪费比例 | 失败/放弃 attempt 费用 / 总费用 | 按任务类别报告 | 账本 + MAST 归因 |
| 验收花费占比 | verification 子信封 / Work 总费用 | 与验收预算比例对照 | 账本 |
| 熔断精确率/召回 | 影子标记 vs 实际超支/无进展 | 精确率优先，再提召回 | 回放 |
| 对账偏差 | provider 账单 vs 本地账本 | < 5% 或 $1（取小者）告警 | 对账 |
| 队列/在途 | p95 等待、最大 inflight、429 次数 | 不高于基线 | telemetry |

### 实验设计（对应用户第 6 节）

- **三臂**：单 Agent / PM + 单 Worker / PM + 按需并行；同一 DeepSeek、同一仓库快照、同一验收标准与同一预算上限（按任务类别配平）。
- **指标**：独立验收率、误判完成率、总成本、总耗时、每被接受产物成本/token、硬超支、误停率、重试开销、验收花费占比；验收重复用 pass^k（k=3）估计可靠性。
- **公平性**：三臂使用同一价格表版本、同一缓存策略、同一 deadline；并行臂的协调开销计入总成本；不允许用“更多预算”换胜。
- **消融**：去掉预留、去掉验收封存、去掉降级阶梯、去掉熔断、token-only 账本，分别看硬超支、误停、验收率、成本；验证每个机制都有可测贡献。
- **影子**：预测器与熔断先只记录不动作，积累 N 个 Work（建议 ≥ 30，按任务类别分层）后再启用；启用前看误杀/漏杀。
- **治理自身有效性**：除业务指标外，单独报告“预算治理开销”（reserve/settle 的 p99 延迟、账本事件量、快照大小）与“解释可用性”（用户看到 block 后选择追加/接受/放弃的比例）。

## 未解决风险

| 风险 | 影响 | 缓解 | 验证 |
|---|---|---|---|
| **provider 账单延迟 + 缓存/推理/中断请求口径差异**（最大风险） | 本地账本与最终账单漂移；“到 X 就停”看起来不准 | 本地账本只做准入；provider 上报优先；对账只告警；UI 显示在途上界；价格表版本化 | T13/T14 + 对账偏差指标 |
| 冷启动预测误差大 | 默认上限过高/过低，误停或超支 | 宽区间 + `cold_start` 标记；预测不参与硬闸；用实际误差校准 | T14 + p90 覆盖率 |
| 最坏包络过于保守 | 预留占用高、并发下降、用户觉得“没花完却不能派发” | 结算释放差额；按实测分布从“最坏”过渡到“p99 + 边际”；监控 `reservation_hold_ratio` | 预留占用率 + 队列指标 |
| 共享前缀缓存归属 | 某个 Work 被多收/少收，报表争议 | 首写者付（默认）/tenant 分摊可配；报表单列共享前缀；不跨 Work 收费 | 缓存归属回归 |
| 价格/分词器版本中途变化 | 预留按旧价、结算按新价，产生超支 | 预留钉版本；Work 边界刷新价格表；偏差告警；不重写历史 | 价格版本测试 + 对账 |
| 在途请求无法撤回 | 账单可能超过硬顶 | 明确“不再派发”承诺；显示在途上界；紧急取消开关仍可能计费 | T3 + provider 对账 |
| 降级顺序未实证 | 可能先降了不该降的（模型）或漏掉更便宜的（裁剪） | 影子/消融；每档记录节省与质量；质量底线；缓存重建计入 | 第 10 节消融 |
| 熔断误杀 | 正常长任务被冻结，吞吐下降 | 分支局部；阴影；人工恢复；多信号 + 最小窗口 | 熔断精确率/召回 |
| 配额读取 fail-closed | provider/本地存储故障时无法工作 | 短租约（60s）+ 明确 `QuotaUnavailable`；personal 可配置；managed 默认拒绝 | 故障注入 |
| 租户超配不公平 | 低关键性 Work 饥饿；优先级反转 | criticality + 上限 + 审计；长期用配额而非超配 | 多租户模拟 |
| 验收封存成本 | 15% 可能过高，或 `verification_floor` 使小 Work 无法创建 | 按任务类别校准；小 Work 允许显式接受 Unverified；不自动接受 | 验收花费占比 + 误判完成率 |
| Work 状态机无预算态 | 预算阻塞只能用 approval 子态表达，可能不自然 | 先用 `awaiting_approval` + 终态 `BudgetExhausted`；需要时另开 Work v3 | 集成测试 |
| 无独立 scheduler | 原子准入先落在 stage/prepare 派发点，未来接 scheduler 可能改接口 | `DispatchGate` 抽象 + `dispatch_id` 幂等；一次日志提交；接口先行 | T12 |
| Unpriced/BYOK | 未知价模型让 USD 硬闸失效 | 影子价格或显式 allow；报表单列；managed 默认拒绝 | T13 |
| ACU/厂商单位 | 用户拿 ACU 对比 Kiana USD，产生误解 | 只识别、展示；文档解释不可换算；不参与门禁 | 文档/UI 评审 |
| 多租户计费/chargeback | 本模块不做财务分摊，可能被误用 | 边界声明；只提供归属数据，不做发票 | 接口评审 |
| 预算数据隐私 | 成本/模型/用途可能暴露工作内容 | 只存金额/模型/用途；不存 prompt；按 Work 权限过滤；指标低基数 | 安全评审 |

**最大风险陈述：** 本地账本与 provider 最终账单的偏差（账单延迟、缓存/推理/中断请求计费口径不同）叠加冷启动估算误差，会让“到 X 就停”的账面承诺与用户看到的账单不完全一致。应对不是追求实时账单，而是把“准入权威”和“事后审计”分开、显示在途上界、做低频对账与价格表校准，并在 UI 上诚实说明。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

**本地用户文档 / Kiana 代码**

1. [已核实] 用户《Kiana_Work_设计想法总览.md》，`/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md`；locator：§1（PM/Worker、动态用人）、§4（单 PM 单 Worker、预算与权限受控、独立验收）、§6（三臂实验、独立验收率/误判完成率/token/耗时）。
2. [已核实] `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`；locator：§1 身份、§2 存储布局（header 权威）、§7 W1–W6、§11 实现状态。
3. [已核实] `crates/kiana-agent-core/src/budget.rs`；locator：`BudgetKind` 40-64、`BudgetConfig` 115-135、`record_usage` 390-405、`begin_turn` 408-455、`finalize` 507+、`model_cost_known` 620+。
4. [已核实] `crates/kiana-agent-core/src/agent_loop.rs`；locator：649-676（`begin_turn`/`force_final`）、786-807（`stream_assistant_response` 与 `record_usage`）。
5. [已核实] `crates/kiana-session/src/agent_session/work_stages.rs`；locator：54、155-159、245、673-685（`staged_stage_token_budget` 与 `work_budget_used`）。
6. [已核实] `crates/kiana-session/src/subagent/runtime.rs`；locator：228-266（`TokenBudget`/`consume`）、849-869（`sync_budget`）。
7. [已核实] `crates/kiana-session/src/subagent/result.rs`；locator：431-437（`billable_tokens` 四类相加）。
8. [已核实] `crates/kiana-session/src/subagent/work.rs`；locator：`WorkRequest` 字段 181-190（`max_turns`/`token_budget`/`timeout_seconds`/`max_calls`）；`WorkEventKind` 见同文件。
9. [已核实] `crates/kiana-session/src/work_context.rs`；locator：全文（未发现 budget/cost/token 投影；预算未进入 Work context）。
10. [已核实] `crates/kiana-agent-core/src/loop_guard.rs`；locator：52-75（12 个 `LoopDetectorKind`）；阈值见同文件 detector 默认配置。
11. [已核实] `crates/kiana-telemetry/src/metrics.rs`；locator：255-337（`TypedMetrics` 的 counter/updown/histogram；无预算专用指标）。
12. [已核实] `crates/kiana-ai/src/types.rs`；locator：525-568（`UsageCost`/`Usage`；cache_write1h 是 cache_write 子集、reasoning 是 output 子集）。
13. [已核实] `crates/kiana-json/src/js_object.rs` 与 `js_num.rs`；locator：`format_js_number` js_num.rs:83、`sort_js_keys` js_object.rs:118、`stringify` js_object.rs:232、`stringify_pretty` js_object.rs:253。
14. [已核实] `crates/kiana-session/src/agent_session_services.rs`、`crates/kiana-session/src/sdk.rs`；locator：`budget_config` 215/496-498、`budget_config_from_settings` 617-648、`sdk.rs:217`。
15. [已核实] `crates/kiana-coding-agent/src/cli/args.rs`、`app.rs`；locator：`--max-cost-usd` args.rs:178/474、`budget_config` app.rs:1952/2090-2095/2546。
16. [已核实] `crates/kiana-durable`；locator：`src/lib.rs`、`src/session/`、`src/storage/`（文档/条目/快照能力，依赖 `kiana-json`）。

**产品/规范/论文（网页核查）**

17. [已核实] Anthropic, “How we built our multi-agent research system”, 2025-06-13；locator：多 Agent 约 15× token、相对单 Agent 90.2% 提升、token 使用解释约 80% 方差、effort tier 段。
18. [修正] Anthropic, “Prompt caching” docs；locator：缓存前缀检查顺序、变更前缀使该层及后续层失效。修正：1.25×/2×/0.1× 倍率来自定价页 [19]，不是缓存文档本身；不是“整个上下文全部失效”；5s 并行扇出属于 Claude Code 文档 [23]，不归本条。
19. [已核实] Anthropic, “Pricing” docs；locator：cache write 5m 1.25×、1h 2×、cache read 0.1×、长上下文/工具计价。
20. [已核实] Anthropic, “Rate limits” docs；locator：RPM/ITPM/OTPM、cache creation 计入输入、cache read 不计入、headers 近似并按千位取整。
21. [已核实] Anthropic, “Usage and Cost API” docs；locator：usage 约 5 分钟延迟、cost 约 1 天延迟、legacy 端点。
22. [已核实] OpenAI, “Rate limits” guide；locator：RPM/TPM、headers、`Retry-After`、批次队列。
23. [已核实] Claude Code, “Prompt caching” docs；locator：5s 扇出、子 Agent 缓存、切模型/工具对缓存的影响。
24. [修正] Claude Code, `--max-budget-usd` CLI docs；locator：print 模式限制、每条产出消息后检查 `getTotalCost() >= maxBudgetUsd` 并返回 `error_max_budget_usd`。修正：不是“只在 turn 结束检查”，也不是所有模式可用。
25. [已核实] LiteLLM, “Users / Budgets” docs；locator：`max_budget`、`budget_duration`、`budget_id`、Redis 预留、用户/团队/Key 维度。
26. [已核实] Devin, “Hierarchical budgets” blog；locator：组织/团队/用户/Work 多级预算、硬限在当前任务结束生效、在途完成、周期刷新、追加预算。
27. [修正] Devin, “Devin enterprise user limits and usage tiers”；locator：企业用户限制/用量档位、按 3 个账单周期的分析与模拟。修正：页面没有“预测/保证”措辞；原引用标题不准确。
28. [已核实] Devin, ACU/usage docs；locator：1 ACU≈15 分钟活跃工作、按增量计费、ACU 与 USD/token 换算未提供（文档措辞是“not provided”，不是“not defined”）。
29. [已核实] Apache Hadoop, “CapacityScheduler” docs；locator：队列 capacity/max-capacity、层级队列、弹性。
30. [已核实] Kubernetes, “ResourceQuota” docs；locator：创建前准入、requests/limits、配额对象。
31. [修正] Garcia-Molina & Salem, “Sagas”, SIGMOD 1987；locator：长事务 + 补偿动作、集中式协调。修正：论文没有“semantic atomicity”一词，没有分布式锁/2PC/幂等承诺；本设计只借补偿释放。
32. [已核实] Google SRE Book, “Handling Overload”；locator：criticality、load shedding、retry budget、per-request deadline。
33. [已核实] AWS Builders’ Library, “Timeouts, retries, and backoff with jitter” 等；locator：单一重试层、指数退避+抖动、重试预算、token bucket。
34. [已核实] “Metastable failures in distributed systems”；locator：重试放大、持续坏态；文中数字是示例而非实测。
35. [已核实] Welsh, “SEDA: An Architecture for Well-Conditioned, Scalable Internet Services”, SOSP 2001；locator：阶段化队列、准入控制、负载丢弃。
36. [已核实] FrugalGPT；locator：cascade/成本-质量权衡（不引用具体节省百分比）。
37. [已核实] RouteLLM；locator：路由/成本-质量权衡；收益依赖训练数据与查询分布。
38. [已核实] TALE, “Token-Budget-Aware LLM Reasoning”；locator：按 token 预算分配推理（不引用未核对的具体百分比）。
39. [修正] “Do NOT Think That Much for 2+2=? On the Overthinking of o1-like LLMs”；locator：1,953% 是单题示例；92%/<60% 是 QwQ-32B/DeepSeek-R1 的答案轮分析；论文提出自训练，不是预算早停。
40. [修正] “Scaling test-time compute” 相关论文；locator：结论是测试时扩展相对 best-of-N 的效率 >4×，不是“sample efficiency”；修正原转述。
41. [已核实] “The Complexity Trap: Simple Observation Masking Is as Efficient as LLM Summarization for Agent Context Management”；locator：observation masking 与 LLM summarization 的对比；支持先裁剪。
42. [修正] “AI Agents That Matter”；locator：成本-准确率联合评估；表中“LDB (Reflexion, GPT-4)”不是纯 Reflexion，纯 Reflexion 87.8%/$3.90；没有 retry vs Reflexion 的显著性检验。修正原引用。
43. [修正] “Towards a Science of Scaling Agent Systems”；locator：独立任务 SWE-bench 约 -14.9%；收益依赖任务结构与协调开销。修正原标题与“略差”的措辞。
44. [修正] “MAST: Multi-Agent System Failure Taxonomy”；locator：6 名专家分析 150+ traces；κ=0.88 来自 3 名标注者对 15 条 trace 的一致性。修正“150 条双标”的说法。
45. [已核实] τ-bench；locator：pass^k 重复可靠性、工具-用户交互评测。
46. [修正] “LLMs Cannot Self-Correct / Evaluators favor own generations” 相关研究；locator：模型评估器偏向自己的生成；自纠“at times performance even degrades”。修正作者与“必然退化”的措辞。
47. [已核实] Codex 本地源码 `reference_project/codex/codex-rs/core/src/rollout_budget.rs`；locator：103-146（provider units 优先、stage bill、同锁 enforce）、160-166（`enforce_posted_limit`）、221-236（`stop_new_work`/remaining）；`config/mod.rs` RolloutBudgetConfig；`session.rs` 共享 account；`client.rs` `check_generation_start`。
48. [已核实] AutoGPT 本地源码 `reference_project/AutoGPT/autogpt_platform/backend/backend/copilot/rate_limit.py`；locator：904-937（pre-turn soft check、并发同快照、0/负数语义、Redis `RateLimitUnavailable` fail-closed、`skip_daily`）。
49. [已核实] Pydantic AI 本地源码 `reference_project/pydantic-ai/pydantic_ai_slim/pydantic_ai/usage.py`；locator：`request_limit` 按 committed responses、fallback/continuation/transport 重试不计数但 token/cost 计、`per_request_input_tokens_limit`、`cost_limit: Decimal`。
50. [已核实] Goose 本地源码 `reference_project/goose/crates/goose/src/providers/canonical_cost.rs`；locator：provider-reported > custom config > canonical registry > bundled declarative；cache rates 补充；`CostSource::{ProviderReported,Estimated}`。
51. [已核实] Inspect AI 本地源码 `reference_project/inspect_ai/src/inspect_ai/util/_limit.py`；locator：嵌套 cost/token/turn/working limits、`working_limit` 排除等待、建议单独 `time_limit`。
52. [已核实] open-swe 本地源码 `reference_project/open-swe/packages/runtime-api/src/runtime_api/models.py` 与 `openswe/merge_queue/store.py`；locator：`MODEL_CALL_BUDGET=45min`、`Attempt budget exhausted`、`Planning budget exhausted`、`max_attempts`/deadline。
53. [已核实] Mastra 本地源码 `reference_project/mastra/packages/core/src/processors/processors/token-cost-control.ts`；locator：`maxCost`/`scope`/`window`/`warnAtPercent`/block|warn；官方注释说明异步指标近似、fail-open。
54. [已核实] OpenHands 本地源码 `reference_project/OpenHands/src/hooks/use-budget-limit-error.ts` 与 `src/types/settings.ts`；locator：LiteLLM `TeamMember=`/`Team=` 错误解析、`max_budget_per_task`。
55. [已核实] Claude Code 本地源码 `reference_project/claude-code/.../QueryEngine.ts`、`cost-tracker.ts`、`tokenBudget.ts`；locator：`getTotalCost() >= maxBudgetUsd` 返回 `error_max_budget_usd`；每模型 input/output/cache read/cache creation 聚合；`COMPLETION_THRESHOLD=0.9`、`DIMINISHING_THRESHOLD=500`、continuation≥3。
56. [已核实] 仓库约束：`CLAUDE.md` 硬约束 #3（`kiana-json`）、#4（LocalSet/`!Send`）、#5（`CancellationToken`）、#6（文档任务不改代码）；`ARCHITECTURE.md` §4.3（JSON 字节稳定）。

**附录：未核实材料（仅列出，未用于任何设计决策）**

以下内容没有可靠原文/本地源码支持，本设计不引用其结论；列在此处供后续核查：

1. Cursor、GitHub Copilot、Gemini CLI 的预算/配额实现细节（未打开官方文档或源码）。
2. Devin 硬限触发时“是否立即杀死在途请求”的精确语义（只依据博客“当前任务结束”描述，未做行为验证）。
3. provider 对“流中断/客户端取消/超时”请求的实际计费口径（未找到公开逐条说明）。
4. 编码 Agent 的公开 p50/p90 成本分布（未找到可复用数据；本设计不引用任何行业数字）。
5. ACU 与 USD/token 的换算（厂商明确未提供；本设计只识别、不换算）。
6. Borg/Omega 的配额与优先级细节（本设计只用 K8s/Hadoop 的公开材料）。
7. TRACE、TVCache、Beyond Token Savings、Semantic Context Handoff、Concord 等 2025–2026 工作（未逐篇阅读；本模块未使用其结论）。
8. Claude Code cost-tracker 的内部舍入与缓存计价细节（只核对了聚合字段与预算检查行为，未逐行核对所有计价）。
9. OpenAI/Anthropic 对 cache creation/cache read 是否计入各具体配额维度的逐模型差异（只核对文档主口径；实现时需按 provider 适配器复核）。
10. 多租户 chargeback/财务分摊实践（本模块不做，未调研）。
