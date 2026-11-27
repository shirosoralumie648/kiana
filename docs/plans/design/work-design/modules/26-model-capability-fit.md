# 26 模型能力画像与弱模型适配

> 模块 id：`model-capability-fit`。一句话：把「某个模型的某个版本，在某套适配契约下，能否胜任某个角色的某类步骤」从口头判断变成带指纹、可复算、可过期的三态证据，并据此改变拆解粒度、上下文形状、工具 schema、回执校验与失败降级；**不改变验收标准**。
>
> 适用基线：Kiana `integration-hardening`（2026-11-27）。本文所有落地路径相对 `/home/ctyun/code/kiana`。ADR-016：结构不再受 Pi/TS 溯源约束；ADR-015：以 Work/Agent/Run/Context/Event 与 SPEC-V1.1 为准。

## 职责与边界

### 本模块负责

1. **能力画像**：维护 per `(provider, model_id, version)` 的能力声明，覆盖上下文窗口、工具调用可靠性、结构化输出、指令遵循、多步规划、成本与延迟；任何声明必须绑定 **适配契约** 与 **任务类别**，不允许脱离二者谈「模型强不强」。
2. **角色选型**：为 PM / Worker / Sub-PM / Reviewer 维护能力需求（requirement），从可用目录里筛选候选，产出 `FitDecision` 与候选降级链。角色本身由 `agent-profile-sdk`（09）定义，本模块只消费。
3. **弱模型适配**：按能力状态调整拆解粒度、上下文形状、工具 schema/协议、回执校验与有界修复/重试。
4. **失败分类与能力降级**：把 provider 错误、格式错误、能力缺失分成可执行类别，给出 repair / simplify / switch / last-resort / stop 的有界动作。
5. **能力台账**：记录受控评测与现场观察，离线生成不可变 profile generation；运行时只读。
6. **弱模型专项评测**：提出并证伪「画像+适配能让弱模型在 Work 分工中受益」的假设；评测协议与门禁归 22。

### 不负责（明确归属）

| 事项 | 归属 | 本模块的边界 |
|---|---|---|
| Provider 接入、模型目录、凭据、可用性、价格 | `kiana-ai` / `kiana-config` | 只读目录快照；不新增 provider 能力探测请求，不维护第二份目录 |
| 预算记账、预算降级顺序、硬闸、验收预算封存 | `budget-governor`（11） | 只提供能力可行性、成本档与 fallback 链；不决定预算顺序，不碰余额 |
| 角色 schema、profile 注册/别名/哈希 | `agent-profile-sdk`（09） | 提供 `ModelBinding`/`RoleRequirement` 的语义与算法；不定义角色 |
| 总评测方法、三臂对照、门禁、能力台账的 gate 认证 | `eval-and-gates`（22） | 提供模型能力观测与专项消融；不产出 `GateCertified` |
| 独立验收裁决 | `acceptance-gate`（16） | 适配不得改变验收标准与证据最低要求 |
| 上下文实际编译、裁剪、压缩 | `context-compiler`（12） | 只给 effective budget 与形状约束 |
| 回执协议与证据库 | `receipt-evidence`（15） | 只给 `ReceiptPolicy` 与失败升级动作 |
| Run 生命周期与恢复 | `recovery-failure`（20） | 只给失败类别与建议动作 |

### 关键不变量

- **MC-1 未知 ≠ 支持**：必需能力为 `Unknown` 时 fail-closed 到显式降级或 typed 拒绝，不假定模型会。
- **MC-2 只收紧不放大**：画像只能收紧 provider 声明的 `context_window`/`max_tokens`，不得放大。
- **MC-3 适配不降验收**：任何适配计划都不得降低验收标准、证据最低要求、权限包络；生成时校验，冲突即拒绝。
- **MC-4 每个 Work 至多一次 last-resort**：降级链有限，不允许「一直换到成功」。
- **MC-5 步骤边界切换**：模型切换只能发生在步骤边界，工具调用中间不得换模型。
- **MC-6 冻结**：模型指纹与适配哈希随 Run 冻结，运行中不热切换（08 W-RT-2）。
- **MC-7 升级只认受控评测**：能力提升只能来自受控评测的 `pass^k`；现场失败可立即降级，现场成功不能升级。
- **MC-8 序列化纪律**：所有落盘/协议 JSON 走 `kiana-json`；禁止 `serde_json` 直写。

## 用户原始想法与扩展（标明用户提的 vs 调研新增）

| 想法 | 来源 | 本模块如何落地 | 性质 |
|---|---|---|---|
| 复杂项目要更快更好，**尤其希望较弱模型也能因此受益** | 总览行 24 | 核心动机；H26-1/H26-2 用独立验收率与成本证伪 | 用户提出（动机） |
| PM 只思考和指挥，Worker 干活；减少 Bash 原始输出进 PM | 总览行 16、38、42 | PM 需求偏上下文/指令/规划，工具面小；Worker 需求偏工具/结构化；回执只带结论与证据定位 | 用户提出 |
| 动态用人；特别复杂的项目可让 Sub-PM 管局部 | 总览行 17 | 角色需求矩阵含 Sub-PM；但「何时值得开」归 05/07，本模块不设编制阈值 | 用户提出 |
| Worker 回执 = 结论 + 证据定位 + 适用版本 + 未知项 | 总览行 42 | 15 定义 schema；本模块提供 `ReceiptPolicy` 与有界修复，不伪造证据 | 用户提出 |
| 提交不等于接受；验收绑实际受检版本；独立受控测试优先 | 总览行 49–50 | MC-3：适配不降验收；Reviewer 独立性只影响选型，不改变门 | 用户提出 |
| 事实按版本管理，变动只使相关事实失效，查不到标未知 | 总览行 18、48–49 | 类比到模型：fingerprint + profile generation + 过期/漂移；未知不可当已知 | 用户提出（机制扩展） |
| 先单 PM 单 Worker、预算与权限受控，再并行/Sub-PM | 总览行 51 | 落地顺序 P0 影子 → P2 Worker canary → P3 PM；不先上 Reviewer 自动换模型 | 用户提出 |
| 同 DeepSeek、同仓库快照、同验收做三臂对照；看独立验收率/误判完成/token/耗时 | 总览行 63 | 本模块的专项评测复用 22 的 identity 与统计协议；不重复三臂 | 用户提出 |
| 短上下文能否提升弱模型任务质量，而不只是减少 PM 输入 | 总览行 55 | H26-2：若只省 token、独立验收不升，则不算适配收益 | 用户提出（待验证） |
| 何时一个 Worker、何时并行、何时 Sub-PM，没有依据 | 总览行 57 | 本模块只回答「模型是否胜任该角色/任务类」；编制决策不在本模块 | 用户提出（边界） |
| 能力画像是「适配契约 + 条件化证据」，不是分数/榜单 | 调研新增 | D1；来自 aider 的 per-model settings、goose 的上下文来源优先级、Cline 三态 | 调研新增 |
| 指纹与同名漂移；profile 不可变、内容寻址、Run 内冻结 | 调研新增 | D2；codex `comp_hash`、22 D2 的 RunIdentity、09 D5 的 canonical hash | 调研新增 |
| 失败分类 terminal/transient/not_found/unknown + health TTL + 仅一个 last resort | 调研新增 | D5；gemini-cli 的 `FailureKind`/`isLastResort`/30s 健康窗口 | 调研新增 |
| 四类适配杠杆：拆解、上下文、工具协议、回执 | 调研新增 | D4；CodeAct、Let Me Speak Freely、JSONSchemaBench、aider `edit_format` | 调研新增 |
| 能力台账只认受控评测，现场只能降级 | 调研新增 | D6；τ-bench pass^k、22 D3/D10、污染与漂移证据 | 调研新增 |
| 成本感知选型与缓存边界切换 | 调研新增 | D3/D5；11 D8/D13、RouteLLM/FrugalGPT（任务相关） | 调研新增 |
| Reviewer 按指纹/族保持独立 | 调研新增 | D3；LLM judge 自偏好/位置偏差；单 provider 时显式标 weak | 调研新增 |

## 业界与开源怎么做（对比表）

| 项目/机制 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| aider [21] | `ModelSettings` 按模型声明 `edit_format`、`weak_model_name`、`reminder`、`use_temperature`、`reasoning_tag`；`apply_generic_model_settings` 按模型分支 | **适配策略而非分数**：同一模型换编辑/提示形状；弱模型单独绑定 | 手工维护的表；无版本化证据、无任务类别、无过期 |
| goose [22] | `ContextLimitResolver` 明确优先级：override > configured > provider discovery > canonical > default | **上下文窗口的来源优先级**必须显式；未知时给保守默认 | 只覆盖 context window 一个维度；不涉及角色 |
| Cline [26] | 能力三态（supported/unsupported/unknown）驱动降级 | 未知失败关闭；能力缺失走替代路径 | 无版本化能力台账；静态声明 |
| opencode [27] | freeform / grammar 工具渲染，按模型选择工具调用形态 | 动作通道可按模型切换；渲染与能力分开 | 渲染成功不等于任务可靠 |
| deer-flow [28] | 请求形状契约（thinking/effort/dialect）按模型整形 | 请求参数是适配的一部分 | 配置层适配，无证据闭环 |
| pydantic-ai [29] | 固定 continuation 模型；rewind 回到一致状态 | 一次 Run 内模型钉住；切换要回到边界 | 库范围，无角色/预算概念 |
| codex [23] | 模型目录带 `comp_hash`；压缩/模型切换显式标记 `<model_switch>`；服务端目录 | 指纹化 + 切换可见；不静默换模型 | 单一厂商目录；不覆盖跨厂商能力 |
| Claude Code [25] | 小/快模型承担工具摘要等辅助任务；opusplan 分层 | 角色/任务分层用不同档位 | 档位硬编码，缺证据驱动 |
| gemini-cli [24] | `FailureKind = terminal/transient/not_found/unknown`；`isLastResort`；健康状态 30s TTL；fallback policy | 失败分类 + 有界链 + 健康窗口直接可用 | 面向交互式用户确认，不适用于无人值守 Work |
| LiteLLM [30] | 分层重试、`context_window_fallbacks`、cooldown | 有序 fallback 与冷却；上下文溢出单独走 | Proxy 层，无能力证据与角色语义 |
| OpenRouter [31] | 优先改 reasoning effort，再换模型；会话粘性 | 先调 effort 再换模型；同会话尽量同指纹 | 可用性路由，不是任务能力路由 |
| Copilot/Cursor [32] | 在缓存/档位边界路由；成本/平衡/智能档 | 切换要算缓存重建；按档位而非逐请求抖动 | 信号与模型目录不公开 |
| RouteLLM / FrugalGPT [59][60] | 成本-质量级联/路由 | 候选排序加入成本；cascade 有界 | 收益依赖查询分布；需要训练/校准 |
| ToolShim [33] | 用解释器/小模型把自然语言转成工具调用 | 无原生 tool 的模型可作最后手段 | 额外调用与错误面；成本高 |
| goose Lead/Worker 自动切换（已移除）[34] | 曾按任务自动切换组织角色，后被移除 | **反例**：没有证据不要自动改组织/角色 | 与本模块「只选模型、不改角色」一致 |
| DSPy / Agentless [43][44] | 同模型换 scaffold 结果显著不同 | 适配是真实杠杆，但必须评测 | benchmark 窄，不能外推日常编码 |

## 研究证据（支持 / 反面）

### 支持

- **S1 动作/格式协议不是中性的。** CodeAct [40] 在其实验中显示可执行代码动作优于 JSON 工具调用；Let Me Speak Freely [41] 显示强制格式会压低推理表现；JSONSchemaBench [42]（修正：测的是结构化输出引擎的 schema 覆盖率/合规，不是「模型普遍不会遵循 schema」）。推论：动作通道与推理通道分离，按模型选择协议并实测。
- **S2 有效上下文远小于标称窗口。** RULER [36]、NoLiMa [37]、Context Rot [38]、Lost in the Middle [39] 共同支持：context budget 必须是 effective 的，关键约束放首尾，不能把窗口塞满。
- **S3 可靠性要按重复运行衡量。** τ-bench [35] 用 `pass^k` 衡量同一任务 k 次全部成功；单次成功或 `pass@k` 会高估可靠性。
- **S4 Scaffold 影响显著。** DSPy [43] 的 program/prompt 优化、Agentless [44] 的简单 scaffold 都能显著改变结果。推论：模型能力必须在给定适配契约下测量；换 scaffold 等同换被测对象。
- **S5 成本必须与准确率联合报告。** AI Agents That Matter [45]（修正：用成本-准确率联合评估；不引用其显著性结论）。
- **S6 失败可分类。** MAST [57] 给出多 Agent 失败分类；本模块只借分类思路，不把 14 类照搬。
- **S7 长任务会随时长失败。** METR 时间跨度研究 [58] 支持「长任务需要拆解与中途验证」；本模块不引用具体翻倍时间。
- **S8 采样+验证器可提升，但必须独立验证。** Large Language Monkeys [55] 与 test-time compute [56] 支持有界重采样；前提是有独立 verifier 且成本计入。

### 反面

- **C1 多 Agent 不总是更好。** Towards a Science of Scaling Agent Systems [46]（修正标题）报告收益跨 +80.8% 到 −70.0%，依赖任务结构与协调开销；Cognition [47] 反对过早多 Agent；Anthropic [48] 自报多 Agent 约 15× token（厂商自报）。推论：弱模型适配不能靠「多派几个」替代能力匹配。
- **C2 没有外部反馈的自纠不可靠。** Huang et al. [49] 表明模型不能可靠自纠推理。推论：回执修复只能靠 schema/测试/工具反馈，不能靠「再想想」。
- **C3 LLM judge 有偏差。** Zheng et al. [50] 的位置/冗长偏差；自偏好研究 [51]。推论：Reviewer 独立性不能只靠换提示词；单模型时不得宣称独立评审。
- **C4 漂移与污染。** GSM1k [52]、SWE-Bench Illusion [53]、Leaderboard Illusion [54] 说明同名模型会变、公开榜会记住题。推论：指纹 + 私有 holdout + 定期重跑；榜单不能当能力证据。
- **C5 pass@k / 无限重试掩盖不可靠。** τ-bench [35] 与采样研究 [55] 的成本侧：允许重试时必须报告 `pass^k`、总成本与方差。
- **C6 过度结构化可能伤推理。** Let Me Speak Freely [41]：不要把计划/推理也塞进严格 JSON；只约束动作与回执。
- **C7 路由/级联收益任务相关。** RouteLLM [59]（修正：节省只在特定查询分布/训练数据下成立）、FrugalGPT [60]。
- **C8 上下文裁剪不总优。** Complexity Trap [61]（修正：掩码成本约减半，但 Gemini Flash thinking 模式下掩码相对原始上下文为 −4pp；hybrid 不总更好）。

**关键空白**：没有找到直接证明「能力画像 + 适配能提升弱模型 agent 任务质量」的对照研究。这是本模块的核心假设 H26-1，必须用自己的评测证伪；在此之前不得宣称弱模型已被适配提升。

## 设计决策

### D1 能力画像是「条件化适配契约」，不是分数

**决策**

1. 不以单一分数、星级或排名表示模型。`ModelCapabilityProfile` 由 `CapabilityClaim` 组成：`dimension × task_class × adaptation_hash → Supported(level) | Degraded(conditions, level) | Unsupported | Unknown`，每条带证据 id 与有效期。
2. 画像只负责 **行为性能力**（tool calling、structured output、instruction following、multi-step planning、long-horizon recovery）与 **effective limits**（可从 catalog 收紧）；硬限制（context_window、max_tokens、价格、模态）以目录为准，画像不得放大。
3. 必需能力为 `Unknown` 时 fail-closed；可选能力为 `Unknown` 时选保守适配（单步、flat schema、短上下文、严格回执）。
4. 没有画像的新模型 = 全 `Unknown` + `Conservative` 适配，而不是假定强；用户可用 `allow_unprofiled=true` 显式放行，但报告与事件标 `unprofiled`。
5. 画像的「强弱」只用相对同一 task class 的 `pass^k` 与成本表达，不跨任务类别汇总。

**理由**

- aider 证明 per-model 适配策略可维护 [21]；goose 证明上下文来源必须显式优先级 [22]；codex 用 `comp_hash` 表达模型/压缩绑定 [23]。这些系统都没有「一个模型总分」。
- Kiana 当前的 `Model` 只有 context_window、max_tokens、reasoning、thinking_level_map、cost、输入模态，没有工具/结构化/指令/规划能力字段 [11]；能力画像必须是本地叠加层，不能假装目录已有。
- 任务相关性有强证据：scaffold 改变结果 [43][44]，多 Agent 收益随任务结构翻转 [46]；脱离 task class 的分数没有决策价值。

**依据**：[5][7][11][14][21][22][23][42][43][44][46]

**反面证据与应对**

- **维护成本与腐烂**：画像会过期。应对：`valid_until` + fingerprint 漂移即 Stale + 现场失败自动降级 + 季度复核；生成器自动化，不手写。
- **Unknown 过多导致永远保守**：弱模型可能被过度限制。应对：默认保守只在必需能力 Unknown 时生效；可选能力用 A/B 逐步放开；`allow_unprofiled` 给显式出口并采样评测。
- **画像过拟合评测集**：用私有 holdout、轮换任务、报告 CI [19][52][53]。
- **行为性能力难观测**：用可执行代理指标（工具调用解析成功率、schema 通过率、步骤完成率），并在报告中说明代理效度。

**被否决的备选**

- 单一 0–100 分/星级：跨任务不可比，且会诱导「分数高就全用」。
- 厂商榜单/公开 leaderboard：污染与漂移 [52][53][54]。
- 按参数量/价格猜能力：无依据。
- 手工维护 wiki：必腐烂，且无法进入哈希与审计。

### D2 指纹与版本：同名漂移必须可见，Run 内冻结

**决策**

1. `ModelFingerprint { provider_id, model_id, version: Option<String>, api, request_shape_hash }`。`version` 由 provider 上报（snapshot/revision）；缺失时 `pin_quality = Unpinned`。
2. `Unpinned` 不阻止派发（产品必须可用），但能力结论最高只能是 `Provisional`，真实模型报告必须标 `UNVERIFIED`，不得声称「同模型」[19]。
3. profile 不可变、内容寻址；`profile_hash = "kiana.model-cap.v1:" + sha256(kiana_json::stringify(canonical))`；09 的 `profileHash v2` 增加 `model_fingerprint` 与 `adaptation_hash` 两项 [14]。
4. fingerprint 变化 → `CapabilityDrift`：在途 Run 保持 pin 到结束（08 W-RT-2 [18]），新 Run 重新 fit；不把旧 Run 标 failed，标 `Interrupted/Superseded`（09 D12）。
5. `request_shape_hash` 覆盖 thinking level、采样参数策略 id、工具协议、上下文策略 id；这些变化即适配变化。

**理由**

- 22 D2 已裁定 RunIdentity 必须包含 `provider + model + snapshot(可选) + 参数`，并规定 provider 不给 snapshot 时结论降级 [19]；本模块是它在「模型能力」方向的执行者。
- 09 的 `EffectiveProfile` 已解析模型别名到 `provider_id + model_id`（可选 version），profileHash v2 已包含 model 对象 [14]；本模块只补 fingerprint 与 adaptation。
- 模型同名漂移是现实风险（GSM1k 等）[52]；codex 用 `comp_hash` 把模型与压缩配置绑定 [23]，说明指纹化可行。

**依据**：[2][5][6][8][9][14][18][19][23][52][53][54]

**反面证据与应对**

- **DeepSeek 不提供可钉住的 snapshot**：显式 `Unpinned` + 记录请求形状与观测时间 + 定期重跑 gold + 结论强度降级；不伪造 version。
- **指纹过严导致频繁失效**：分层失效——catalog 顺序/展示名变化不影响；只有 version/request shape/adaptation 变化才失效。
- **provider 自报 version 不可信**：保留 `observed_at_ms` 与 catalog digest；用行为漂移（评测）交叉验证。
- **hash 成本**：只对 canonical 对象哈希，不哈希完整 prompt/schema 正文；正文存内容寻址 blob。

**被否决的备选**

- 只用营销名（如 `deepseek-v4.1-flash`）：同名漂移无法检测。
- 指向「最新」：在途 Run 会漂移。
- 全局可变 profile：破坏审计与审批绑定。
- 把 version 写死成用户输入：会制造虚假可复现性。

### D3 角色需求驱动的选型与显式替换

**决策**

1. `RoleRequirement` 由「角色 + task class」决定，维度最小值用 `CapabilityLevel { Any, Basic, Standard, Strong }` 表达；级别到 `pass^k` 下界的映射由 `ProfileGenerationPolicy` 固定并版本化，**不写死模型名**。
2. Profile 的绑定方式：`ModelBinding = Fixed(fingerprint) | Fit(RoleRequirement) | Inherit`。字段由 09 定义，语义与算法由本模块定义。
3. `fit()` 顺序固定：硬约束（provider allow/deny、pinned、context 需求、必需能力、预算成本档、Reviewer 独立性）→ 成本/延迟排序 → 稳定性（上一请求同指纹优先）→ 确定性 tie-break（fingerprint hash 升序）。
4. 任何替换必须显式：写 `ModelFitSubstitution { requested, chosen, reason_codes }` 并发事件；PM 的 SituationPacket 只带摘要（05 PI-3 [20]），用户可审计。
5. 默认角色画像：PM 偏 context/instruction/planning；Worker 偏 tool/structured；Sub-PM 偏 planning/instruction；Reviewer 偏 instruction/structured 且要求独立性。
6. Reviewer 独立性：优先不同 fingerprint，其次不同 family；只有一个 provider 时标 `independence = WeakModelDiversity`，必须叠加确定性测试与证据核验，**不得宣称独立模型评审**。

**理由**

- 用户要求动态用人且弱模型受益 [1]；但「谁干活」是 05/07 的决策，本模块只回答「这个模型能否胜任该角色/任务类」。
- 11 D13 已规定 Verifier 不降档、模型档位只在任务边界切换 [15]；本模块的角色需求必须与之相容。
- LLM judge 的自偏好与位置/冗长偏差 [50][51] 说明 Reviewer 不能只是「同一个模型换个提示」。
- Claude Code 用 haiku 做工具摘要 [25]、codex 显式 `<model_switch>` [23]，都支持「按角色/步骤分档且切换可见」。

**依据**：[1][9][14][15][19][20][23][25][46][50][51]

**反面证据与应对**

- **阈值主观**：`Basic/Standard/Strong` 没有绝对标准。应对：由 task class 的受控评测校准（D6），阈值进 policy 版本；季度复核。
- **需求诱导「只选最强」**：应对：`max_cost_class` 硬上限 + 11 的预算否决；只有必需能力才强制 Strong。
- **同族 Reviewer 串谋**：应对：`WeakModelDiversity` 标签 + 确定性测试/证据核验 + 抽查；高风险任务要求不同 family，否则不宣称独立。
- **替换破坏缓存**：应对：只在步骤边界切换，切换前向 11 询问缓存重建成本（D5）。

**被否决的备选**

- 每角色写死一个模型名：无法利用异构目录，也无法随版本更新。
- 一律最强模型：成本不可控，且掩盖真正的能力缺口。
- 一律最便宜：验收风险。
- PM 在运行时点模型名：把基础设施决策交给模型，不可审计。

### D4 弱模型适配四杠杆，验收不降

**决策**

1. **拆解粒度**：`DecompositionPolicy` 按 planning/tool 能力选择。低能力 → 单动作步骤、每步最多一个 mutating tool call、强制 plan 摘要、每步后验证；高能力 → 允许多工具批量与并行只读。具体字段：`max_mutating_calls_per_step`、`require_plan`、`checkpoint_each_step`、`max_parallel_reads`。
2. **上下文形状**：`effective_context_tokens = min(catalog.context_window, profile.effective_limit, context_compiler_budget)`；指令遵循弱 → 关键约束放首尾、section 短、少示例、少历史；长上下文退化 → 更早压缩/指针化（12 执行 [16]），不把窗口塞满。
3. **工具 schema/协议**：`ToolProtocol = NativeJson | FlatJson | Grammar | Freeform | Shim`；工具数量设上限；简化 schema 必须保持语义（原 schema 接受简化后的参数，反之不要求）；strict `prefer/require` 由 provider 支持与画像共同决定；动作通道与推理通道分离（推理不强制 JSON）[41][42]。
4. **回执策略**：在 15 的 schema 校验前加 `ReceiptPolicy { schema_strict, max_format_repairs: 1, require_evidence_locator, require_unknowns }`；格式缺字段/可机械补全字段至多修复 1 次；内容或证据缺失不修复，转 D5；runtime 盖章字段（退出码、时间、digest、token 用量）不得由模型生成 [17]。
5. `AdaptationPlan` 有 `adaptation_hash`，属于 09 的 P1 行为变更，不改变授权面；计划可关闭（`adaptation = off`）以做消融。
6. 适配不得触碰：验收标准、证据最低要求、权限包络、隔离模式、预算硬闸（MC-3）。

**理由**

- 用户要求回执四要素 [1]，15 已把 runtime 盖章与 schema 校验作为协议 [17]；适配只能改「怎么问/怎么修」，不能改「什么算证据」。
- aider 的 `edit_format`/`weak_model_name` 证明 per-model 的输入形状适配是成熟做法 [21]；CodeAct/Let Me Speak Freely 证明动作协议会改变表现 [40][41]。
- 12 已裁定上下文编译是唯一路径 [16]；本模块只给预算与形状参数，不绕过编译器。

**依据**：[1][11][12][16][17][21][40][41][42][43][44][61]

**反面证据与应对**

- **适配可能伤强模型**：只在能力状态要求时启用；强模型默认 `NativeJson + 批量`；A/B 可关。
- **简化 schema 改变语义**：属性测试（T7）验证简化 schema 接受原 schema 的合法参数；不合法则拒绝该简化。
- **格式修复掩盖能力缺陷**：修复只限可机械补全字段；修复率与失败率进台账；连续失败降级。
- **短上下文丢关键证据**：12 必须保留最新失败、测试输出与证据指针 [16]；适配禁止把「未知」删成「已知」。
- **过度结构化伤推理**：推理通道自由文本，只有动作/回执结构化 [41]。

**被否决的备选**

- 万能提示词「请仔细思考」：不可测，不可复算。
- 只做 prompt 适配：忽略协议/拆解/回执，收益有限。
- 全模型强制严格 JSON：可能伤推理 [41]。
- 盲目截断上下文：可能删掉最新失败证据 [61]。
- 为弱模型降低验收标准：直接违反用户底线 [1]。

### D5 失败分类与有界降级链

**决策**

1. `FailureClass { CapabilityMiss, Format, Transient, Terminal, Unknown }`。映射：schema/parse 失败 → `Format`；provider 明确不支持 tool/structured output → `CapabilityMiss`；429/5xx/timeout → `Transient`；auth/quota exhausted/model removed/not_found → `Terminal`；其余 → `Unknown`。
2. 动作顺序固定：同模型 1 次格式修复 → 同指纹简化适配（协议/拆步/上下文）→ 同族能力等价候选 → 跨族候选 → `last-resort`（每 Work 至多一次）→ `ModelFitExhausted`（带部分回执与未知项）。不做无限链。
3. 只在步骤边界切换；切换前向 11 询问缓存重建最坏成本，若净节省 ≤ 0 则不换（11 D8 [15]）。
4. 只是「推理深度不够」时先调 thinking level/effort，再换模型（OpenRouter 条目 [31]；codex/gemini 的 effort 语义）。
5. 健康状态：per fingerprint 的 `health_ttl`（默认 30s，可配）+ cooldown；`Terminal` 直接隔离到目录刷新或用户重置；不因一次失败永久拉黑。
6. 不重试非幂等工具调用；重试遵守 provider `Retry-After` 与 `CancellationToken`；重试次数来自 20/11 的预算，而不是无限。

**理由**

- gemini-cli 的四类 `FailureKind`、`isLastResort` 与 30s 健康窗口是已验证的直接先例 [24]；说明分类 + 有界链 + TTL 可实现。
- 11 D8 已规定降级顺序「先省上下文/并行，最后才动模型」，并规定缓存成本核算 [15]；本模块的能力降级必须服从该顺序。
- OpenRouter 的「先 effort 后模型」与 codex 的显式 `<model_switch>` 支持「切换要有理由且可见」[23][31]。
- 无外部反馈的自纠不可靠 [49]，所以修复动作必须是格式/schema 级，不是「让模型再想想」。

**依据**：[15][17][18][23][24][31][35][49][55][56]

**反面证据与应对**

- **分类误判**：`Unknown` 保守处理；记录 provider code 与 stop reason；可人工复核；分类表可版本化更新。
- **last-resort 仍失败**：返回 typed `ModelFitExhausted` + 部分回执 + 未知项，不假装完成；由 20 决定恢复/升级。
- **cooldown 误伤**：TTL 短、可手动清、按 fingerprint 而非 provider 隔离。
- **切换成本**：缓存重建计入；净节省 ≤ 0 不换；优先 effort/裁剪。
- **重试放大**：有界 + 独立 verifier + 计成本；报告 pass^k，不报「重试到成功」。

**被否决的备选**

- 重试到绿：掩盖不可靠，且成本失控。
- 一失败就上最强模型：成本爆炸，且跳过适配验证。
- 静默换模型：破坏缓存、审计与用户信任。
- 无限 fallback 链：可能循环。
- 工具调用中途换模型：状态/参数不一致。

### D6 能力台账：受控证据生成画像，现场只降级

**决策**

1. `CapabilityObservation` 必填：fingerprint、adaptation_hash、task_class、harness identity（22 D2 的 identity_digest/suite_digest [19]）、trial 四态（Passed/AgentFailed/InfraError/Invalid）、k、metrics、source（`ControlledEval`/`FieldTrace`）、timestamp、run_id。
2. 聚合按 `(fingerprint, adaptation_hash, task_class)` 聚类；`pass^k` 定义同 22 D3：同一任务 k 次 trial 全部 `Passed`；样本不足 → `Unknown`，禁止用 0/100 补。
3. **升级只认受控评测**：`Supported(level)` 需要 `ControlledEval` 且下界（cluster bootstrap，22 D7）高于阈值；`FieldTrace` 只能触发降级或「待复核」，不能升级。
4. 生成是离线/CI 的纯函数：`observations + policy → profiles`；产物不可变、内容寻址、原子写；运行时只读当前 generation。禁止在线自学习。
5. 过期：`valid_until` 到期、fingerprint 漂移、目录大版本变化 → `Stale`；Stale 画像不得满足 `Required = Supported` 的硬选择，只能用于保守兜底。
6. 与 22 D10 的分工：26 的台账是「模型能力证据」；22 的 `CapabilityEntry` 是「产品能力/gate 认证」。22 可引用 26 的 evidence id，但 `GateCertified` 只能由 22 产生。

**理由**

- 22 D2/D3/D7 已把 RunIdentity、pass^k、统计协议定死 [19]；模型能力证据必须复用同一身份，否则无法与其他评测对齐。
- τ-bench 证明重复可靠性需要 pass^k [35]；污染/漂移证据要求私有 holdout 与定期重跑 [52][53][54]。
- 现场成功有选择偏差（用户倾向重试/换任务），不能作为能力升级依据。

**依据**：[1][19][35][45][46][52][53][54][55][56]

**反面证据与应对**

- **评测成本高**：分层任务集、pilot 估方差、按 profile/fingerprint 变化触发；复用 22 的 suite 缓存（同 identity 内）。
- **过拟合私有集**：轮换 holdout、限制调参次数、预注册 [19]。
- **现场偏差**：只降级；降级可被评测推翻。
- **聚合假阳性**：cluster bootstrap + 置信区间 + 逐任务报告 [19]。
- **画像生成滞后**：新模型先 `Unknown` + 保守适配；不阻塞派发。

**被否决的备选**

- 厂商榜单/公开分数：污染且不可复算。
- 单次现场成功即升级：选择偏差。
- 在线自学习/运行时改 profile：不可审计，可能抖动。
- 手工移动 `accepted` 无事件：破坏台账 [19]。

### D7 弱模型收益的证伪协议

**决策**

1. 预注册两个假设：
   - **H26-1**：在弱档模型上，「能力选型 + 适配」相对「固定默认模型 + 无适配」，提高独立验收率 @ `pass^k`（k≥3），且每成功 Work 成本不高于基线。
   - **H26-2**：收益主要来自输入形状/步骤粒度的改变；若成本与 token 同比例上升，则不算模型适配收益，只算「花更多钱买更多尝试」。
2. 消融四格：`fit off/on × adaptation off/on`，在弱档模型上跑；强档模型作对照；同 task set、同 identity（22 D2）、同预算。
3. 指标：primary = `independent_acceptance_rate @ pass^k`（gate k=3，release-critical k=5）；secondary = false-completion rate、tokens per accepted Work、wall time、repair success、switch rate、cache rebuild cost、human interventions、Unknown rate。
4. 结论四态：`Improved / Degraded / Inconclusive / Insufficient`（22 D7 [19]）；不足样本不得写「无差异」或「通过」。
5. 组织收益（PM/Sub-PM/并行是否值得）由 05 与 22 的三臂评测回答；本模块不把模型适配收益记到组织头上，也不把组织收益记到模型适配头上。

**理由**

- 用户明确要求三臂对照、独立验收率、误判完成率、token、耗时，并强调「不是统计 PM 上下文短了多少就判胜」[1]；22 已把这些落成协议 [19]。
- AI Agents That Matter 要求成本-准确率联合评估 [45]；Agent Scaling 表明多 Agent/组织收益不稳定 [46]。
- 没有直接研究证明弱模型适配有效（见研究证据空白），必须自行证伪。

**依据**：[1][19][35][45][46][55][56]

**反面证据与应对**

- **真实模型评测需授权与预算**：先跑确定性 faux 机制测试；真实模型列必须用户授权并标 `UNVERIFIED` 直到执行 [3][19]。
- **样本小**：pilot 3 次估方差，再定正式规模；报告 CI。
- **模型漂移**：指纹绑定；Unpinned 结论降级。
- **任务污染**：私有 holdout + 轮换。
- **适配只省 token 不升验收**：按 H26-2 判为「非适配收益」，不宣称弱模型变强。

**被否决的备选**

- 只报 `pass@1` 或「最好一次」：高估可靠性。
- 混合不同模型/任务汇总：不可比。
- 只看 token 节省：用户明确否定。
- 用单 demo 宣称「弱模型更强」：不可复算。

### D8 决策可复算与可见性

**决策**

1. 每次派发写 `ModelFitDecision`（candidates、rejected、substitutions、adaptation、reason codes、catalog_digest、algorithm_version、decision_hash）到 Run 账本或会话条目；哈希覆盖输入快照与算法版本。
2. 事件：`ModelFitSelected`、`ModelFitSubstitution`、`AdaptationApplied`、`ModelFitDegraded`、`ModelFitExhausted`；旧消费者忽略未知类型（与 02 事件协议版本门控一致 [2]）。
3. PM 只看 `SituationPacket.model_fit` 摘要（建议 ≤200 tokens）：是否替换、是否降级、是否耗尽、影响哪些节点；**不注入完整画像**（05 PI-3 [20]）。
4. 用户/调试入口可查看完整决策与 evidence id；不展示 secret 与凭据。
5. `FIT_ALGORITHM_VERSION` 进入 decision hash；22 的 RunIdentity 通过 profile/adaptation 摘要间接受其影响 [19]。

**理由**

- 用户要求可解释、可审计；05 规定 PM 不能直接读全量账本 [20]；09/22 要求身份可复算 [14][19]。
- 没有决策记录，失败归因只能靠猜；适配效果也无法回放。

**依据**：[1][2][14][19][20]

**反面证据与应对**

- **日志膨胀**：只存摘要 + 内容寻址证据；完整 profile 不重复写。
- **敏感信息**：不记 secret；只记指纹与配置摘要。
- **哈希依赖目录快照**：记录 `catalog_digest`；目录变化不影响旧决策复算。

**被否决的备选**

- 不记录决策：无法审计/回放。
- 把完整 profile 注入 PM 上下文：膨胀且越权。
- 只写自然语言理由：不可机检。

### D9 落地：类型在 protocol，引擎在新 crate，三处适配

**决策**

1. **类型**：fingerprint/profile/claim/requirement/decision/evidence 进 09 D11 提出的 `kiana-work-protocol`（L1）。若该 crate 尚未创建，先在 `kiana-model-fit` 内部 `protocol` 模块实现；crate 落地时 re-export 迁移，**禁止两份公开定义**。
2. **新 crate `kiana-model-fit`**（L2）：纯逻辑 + 存储 trait；依赖 `kiana-json`、`kiana-work-protocol`、`kiana-ai`（只读 `Model` 类型）；无 provider I/O、无 tokio runtime 依赖；可用 `cargo nextest run -p kiana-model-fit` 独立测试。
3. **`kiana-config`**：新增 `models::fit` 适配器，把 catalog 快照投影为候选；注册 Kiana 虚拟模型路由策略（如 `kiana-fit/*`），把 `resolve_model` 的 `ModelRouteRequest` 翻译成 fit 请求 [5][6]；健康状态缓存放这里。
4. **`kiana-session`**：解析 `ModelBinding`、生成/执行 `AdaptationPlan`、写事件与能力观测、执行 `ReceiptPolicy`；不复制 fit 算法（单一实现）。
5. **`kiana-evals`**：新增 `pass^k`、能力 suite、观测导出与 profile generation 命令；复用 22 的 identity 与统计协议 [19]。
6. 新增 crate 与依赖边同步 `ARCHITECTURE.md` 附录 A；依赖版本精确 pin，不升级既有依赖（CLAUDE.md）。

**理由**

- 09 D11 已提出 protocol（L1）承载协议/profile/capability/evidence 类型，session 只依赖 protocol [14]；本模块沿用它，避免 SDK 面泄漏内部类型。
- 放 `kiana-config` 会迫使 evals 构造 provider runtime；放 `kiana-session` 会把引擎绑进 `!Send` 会话层，难以单测；纯 crate 最可测。
- `kiana-ai` 已有 `constrained_sampling` 的 strict/grammar 基础 [12]，适配器只需选择，不需重写协议。

**依据**：[5][6][10][12][14][19]

**反面证据与应对**

- **crate 过多**：只新增 1 个 crate + protocol 模块；类型集中，不按角色拆。
- **protocol 未落地**：临时 `protocol` 模块 + 迁移说明 + re-export；不产生第二套 wire 类型。
- **跨 crate 版本漂移**：workspace 内精确 pin；profile/hash schema 版本独立管理。
- **先做 UI 的诱惑**：P0 先引擎与测试，UI 最后。

**被否决的备选**

- 全部塞 `kiana-config`：测试依赖重、evals 无法独立。
- 全部塞 `kiana-session`：SDK 泄漏、单测困难。
- 直接在 `kiana-agent-core` 改：把能力适配绑进执行循环，影响面过大。

### D10 与预算/调度的硬边界

**决策**

1. 能力可行性过滤先于预算分档。11 可否决候选（超预算/超配额），但不能把不满足必需能力的模型塞进来；26 不得以「省钱」为由降低必需能力或 Verifier 档位。
2. 26 输出 `fallback_chain` 与 `cost_class`；11 决定是否降档/停派；最终选择必须同时通过两者。
3. 验收/Reviewer：11 D13 的质量底线与 26 的 independence 要求同时生效；冲突时保守优先（更高能力/更独立），并记录 `ConstraintConflict`。
4. 调度（10）不参与模型选择；只感知 latency class 与配额。

**理由**

- 11 D8/D13 已把预算降级顺序与「Verifier 不降档」定死 [15]；16 要求验收独立 [19]；用户要求独立验收 [1]。
- 两个模块都能「降级」时必须有明确优先级，否则会出现「预算模块选了一个能力不足的模型」或「能力模块绕开预算」。

**依据**：[1][15][19]

**反面证据与应对**

- **双头决策冲突**：显式 `ConstraintConflict` 事件 + 保守优先；冲突率进指标。
- **预算不足以满足能力**：返回 `ModelFitUnaffordable`，请求追加预算或接受部分结果；不静默降质。
- **调度误以为能选模型**：接口文档写明只读 latency/cost class。

**被否决的备选**

- 预算模块选模型：会把成本优化凌驾于能力。
- 能力模块管钱：越权且重复记账。
- 降 Verifier 档位省钱：破坏产品承诺 [15][19]。

## 数据结构与接口草图（Rust 伪代码）

```rust
// ===== kiana-work-protocol::capability（L1；纯类型 + canonical hash）=====

pub const CAPABILITY_SCHEMA_VERSION: u32 = 1;
pub const FIT_ALGORITHM_VERSION: u32 = 1;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModelFingerprint {
    pub provider_id: String,
    pub model_id: String,
    /// provider 上报的 snapshot/revision；缺失 = Unpinned，不伪造。
    pub version: Option<String>,
    /// 适配器/协议 id，例如 "anthropic-messages"、"openai-responses"。
    pub api: String,
    /// thinking/采样策略/工具协议/上下文策略的摘要。
    pub request_shape_hash: String,
}

pub enum PinQuality { Pinned, Unpinned }

pub enum TaskClass {
    Research, EditSmall, EditMultiFile, TestFix, Refactor,
    Review, Plan, Extract, Summarize,
}

pub enum CapabilityDimension {
    ContextWindow, ToolCalling, StructuredOutput, InstructionFollowing,
    MultiStepPlanning, LongHorizonRecovery, CostEfficiency, Latency,
}

pub enum CapabilityLevel { Any, Basic, Standard, Strong }

pub enum CapabilityState {
    Supported { level: CapabilityLevel },
    /// 条件成立时可用；conditions 必须可机检（task 子类、上下文上限、工具数等）。
    Degraded { level: CapabilityLevel, conditions: Vec<Condition> },
    Unsupported,
    Unknown,
}

pub struct CapabilityClaim {
    pub dimension: CapabilityDimension,
    pub task_class: TaskClass,
    pub adaptation_hash: String,
    pub state: CapabilityState,
    pub evidence: Vec<EvidenceId>,
    pub valid_until_ms: Option<i64>,
}

pub struct ModelCapabilityProfile {
    pub schema_version: u32,
    pub fingerprint: ModelFingerprint,
    pub pin_quality: PinQuality,
    pub claims: Vec<CapabilityClaim>,          // 按 (dimension, task_class) 排序
    pub hard_limits: HardLimits,               // 只读自 catalog；画像不得放大
    pub prices: PriceSnapshot,                 // 只读自 catalog
    pub profile_hash: String,                  // "kiana.model-cap.v1:<hex>"
}

pub struct HardLimits {
    pub context_window_tokens: Option<u64>,
    pub max_output_tokens: Option<u64>,
}

// ===== 适配契约 =====

pub enum ToolProtocol { NativeJson, FlatJson, Grammar { id: String }, Freeform, Shim }

pub struct DecompositionPolicy {
    pub max_mutating_calls_per_step: u8,
    pub max_parallel_reads: u8,
    pub require_plan: bool,
    pub checkpoint_each_step: bool,
}

pub struct AdaptationProfile {
    pub id: String,                 // "worker-flatjson-single-step"
    pub version: u32,
    pub decomposition: DecompositionPolicy,
    pub effective_context_tokens: u64,
    pub context_shape: ContextShape,        // constraints_head_tail, max_history_turns, ...
    pub tool_protocol: ToolProtocol,
    pub max_exposed_tools: u16,
    pub receipt: ReceiptPolicy,
    pub thinking_level: ThinkingLevel,
}

pub struct ReceiptPolicy {
    pub schema_strict: bool,
    pub max_format_repairs: u8,     // 固定 <= 1
    pub require_evidence_locator: bool,
    pub require_unknowns: bool,
}

pub struct AdaptationPlan {
    pub profile: AdaptationProfile,
    pub adaptation_hash: String,    // canonical hash of profile
    pub rationale: Vec<FitReason>,
}

// ===== 角色需求与选型 =====

pub enum WorkRole { Pm, Worker, SubPm, Reviewer }

pub struct RoleRequirement {
    pub role: WorkRole,
    pub task_class: TaskClass,
    /// 必需维度 -> 最低级别；未知即 fail-closed。
    pub required: BTreeMap<CapabilityDimension, CapabilityLevel>,
    pub preferred: Vec<CapabilityDimension>,
    pub max_cost_class: CostClass,
    pub max_latency_class: LatencyClass,
    pub independence: Independence,          // None | DifferentFingerprint | DifferentFamily
}

pub struct FitConstraints {
    pub allowed_providers: Vec<String>,
    pub denied_fingerprints: Vec<ModelFingerprint>,
    pub pinned: Option<ModelFingerprint>,
    pub budget_envelope: Option<BudgetEnvelopeRef>,   // 来自 11
    pub cache_state: CacheState,                      // 供缓存重建估价
    pub allow_unprofiled: bool,
}

pub struct FitDecision {
    pub chosen: ModelFingerprint,
    pub adaptation: AdaptationPlan,
    pub fallback_chain: Vec<ModelFingerprint>,        // 有界；11 可否决
    pub rejected: Vec<RejectedCandidate>,             // 原因码 + 证据缺口
    pub substitutions: Vec<Substitution>,             // requested vs chosen
    pub degraded: bool,
    pub reason_codes: Vec<FitReason>,
    pub catalog_digest: String,
    pub algorithm_version: u32,
    pub decision_hash: String,
}

/// 纯函数：给定目录快照与 profile generation，结果确定。
pub fn fit(
    req: &RoleRequirement,
    candidates: &[ModelCapabilityProfile],
    constraints: &FitConstraints,
    now_ms: i64,
) -> Result<FitDecision, FitError>;

pub enum FitError {
    NoCandidate { missing: Vec<(CapabilityDimension, CapabilityLevel)> },
    Unaffordable { cheapest: CostClass },
    UnprofiledDenied,
    ProfileStale { fingerprint: ModelFingerprint },
}

// ===== 失败分类与动作 =====

pub enum FailureClass { CapabilityMiss, Format, Transient, Terminal, Unknown }

pub struct FailureObservation {
    pub fingerprint: ModelFingerprint,
    pub adaptation_hash: String,
    pub class: FailureClass,
    pub provider_code: Option<String>,
    pub stop_reason: Option<String>,
    pub at_ms: i64,
    pub detail_digest: String,
}

pub enum FitAction {
    RepairSameModel,       // <= 1 次格式修复
    SimplifyAdaptation,    // 同指纹换协议/拆步/缩上下文
    SwitchCandidate,       // 同族/跨族，步骤边界
    LastResort,            // 每 Work 至多一次
    StopWithPartial,       // ModelFitExhausted + 部分回执
}

pub fn classify_failure(obs: &ProviderErrorView) -> FailureClass;
pub fn next_action(obs: &FailureObservation, state: &FallbackState) -> FitAction;

// ===== 能力台账 =====

pub struct CapabilityObservation {
    pub schema_version: u32,
    pub id: EvidenceId,
    pub fingerprint: ModelFingerprint,
    pub adaptation_hash: String,
    pub task_class: TaskClass,
    pub harness: HarnessIdentity,     // 22 D2 的 identity_digest + suite_digest
    pub outcome: TrialOutcome,        // Passed | AgentFailed | InfraError | Invalid
    pub k: u32,
    pub metrics: ObservationMetrics,  // tokens/cost/duration/false_completion/repairs
    pub source: EvidenceSource,       // ControlledEval | FieldTrace
    pub observed_at_ms: i64,
}

pub struct AggregationPolicy {
    pub min_trials_per_task: u32,     // 至少 k
    pub promotion_ci_lower_bound: f64,// cluster bootstrap 下界
    pub demotion_failures: u32,
    pub max_age_ms: i64,
}

pub fn aggregate(
    observations: &[CapabilityObservation],
    policy: &AggregationPolicy,
) -> Vec<CapabilityClaim>;

// ===== 持久化布局（全部经 kiana_json::stringify）=====
// <state>/model-fit/
//   catalog/<catalog_digest>.json
//   profiles/<fingerprint_hash>/<profile_hash>.json   // 不可变
//   profiles/index.json                               // generation 指针 + append-only 事件
//   evidence/<evidence_id>.json                       // 内容寻址、只追加
//   decisions/<decision_hash>.json                    // 审计副本；主记录在 Run 账本
```

**序列化与哈希规则**

1. 所有 canonical 对象用 `BTreeMap`/有序数组构造；数字先 `kiana_json::format_js_number`；字符串 UTF-8；最后 `kiana_json::stringify` + sha256。禁止 `Debug`、禁止 `serde_json::to_string`（CLAUDE.md 硬约束 #3 [13]）。
2. `profile_hash`、`adaptation_hash`、`decision_hash` 都带 schema 前缀与版本；字段集变化必须升 schema，旧 hash 保留可读。
3. profile 文件原子写（临时文件 + rename）；损坏/缺失 → fail-closed 为 `ProfileStale`，不回退「最新」。

## 与其他模块的接口

| 模块 | 26 提供 | 26 消费 | 边界 |
|---|---|---|---|
| 05 PM 控制循环 | `model_fit` 摘要、替换/降级/耗尽事件 | 角色、task class、SituationPacket 上下文 | PM 不选模型、不读完整画像（PI-3） |
| 06 计划与任务图 | `TaskClass` 映射（由节点类型/交付物推导） | 节点类型、依赖、只读/可写属性 | 26 不决定计划结构 |
| 07 派工契约 | `RoleRequirement`、`FitDecision` 引用 | 角色、任务、授权、预算 | 26 不决定派几个 Worker |
| 08 Worker 运行时 | `AdaptationPlan`、`ReceiptPolicy`、失败动作 | 冻结的 profile pin、运行观测、回执校验结果 | 26 不改 Run 生命周期；08 执行计划 |
| 09 Agent Profile SDK | `ModelBinding`/`RoleRequirement` 语义、resolved fingerprint、adaptation hash | `EffectiveProfile`、别名解析、profileHash v2 | 09 定义 schema；26 提供算法 |
| 10 调度 | latency/cost class | 配额、容量事件 | 调度不参与选型 |
| 11 预算治理 | `cost_class`、`fallback_chain` | envelope、缓存重建估价、否决 | 11 管钱与预算降级顺序；26 管能力可行性 |
| 12 上下文编译器 | `effective_context_tokens`、形状约束 | 编译后的 context、裁剪遥测 | 12 是唯一编译路径 |
| 15 回执证据 | `ReceiptPolicy`、格式失败升级动作 | schema 校验结果、runtime 盖章字段 | 15 定义回执协议与证据库 |
| 16 独立验收门 | 适配不降验收的保证（哈希校验） | 验收标准与证据最低要求（只读） | 26 不产生 Accepted |
| 20 恢复与失败 | `FailureClass`、`FitAction` | Run 终态、恢复上下文 | 20 决定恢复/升级/放弃 |
| 22 评测与门禁 | `CapabilityObservation`、能力专项消融、`pass^k` 实现 | identity、统计协议、门禁状态、能力台账引用 | 22 管总评测与 gate 认证；26 管模型能力证据 |

## Kiana 现状差距与落地切入点

### 现状（已核实）

1. **模型目录只有硬字段，没有行为性能力。** `Model` 定义在 `crates/kiana-ai/src/types.rs:736-796`，包含 `context_window`（:778）、`max_tokens`（:783）、`reasoning`（:767）、`thinking_level_map`（:770）、价格、输入模态；没有 tool calling 可靠性、结构化输出、指令遵循、多步规划字段 [11]。`input_limits`/`constrained_sampling` 只说明协议能力，不说明可靠性 [12]。
2. **路由只做虚拟模型 → 物理模型 + 凭据 + thinking 钳制。** `ModelRuntime::resolve_model` 在 `crates/kiana-config/src/models/runtime.rs:3115`；`ResolveModelOptions` 在 :494-505；找不到路由报 `has no route`，目标不存在报 `not a physical model`，无凭据报 `no credentials`，thinking 由 `clamp_thinking_level` 钳制 [5]。`RouteFailure` 携带完整 `AssistantMessage`（`stopReason`/`errorMessage`）但没有失败分类 [6]；没有健康状态、cooldown、fallback 链。
3. **角色模型只有 `inherit | named`。** `AgentModel` 在 `crates/kiana-session/src/agent_definition/mod.rs:79-96`；`AgentDefinition.capabilities: Vec<String>`（:262）已解析但未使用（09 文档第 540 行也指出）[7][14]；没有角色能力需求。
4. **profileHash 用 Debug 文本，且 model 是 `format!("{:?}")`。** `compute_profile_hash` 在 `crates/kiana-session/src/subagent/work.rs:1227`，:1239 对 model 用 Debug；:2049 的测试证明改 model 会改 hash [8]；审批执行前会重校验 `profile_hash`（`subagent/runtime.rs:1136-1153`）[9]。09 D5 已要求 v2 改为 canonical 对象 + kiana-json [14]。
5. **Worker 模型是显式 `Option<Model>`。** `subagent/runtime.rs:76`、`with_model` :153 [9]；没有「按角色需求选型」的入口。
6. **Work 上下文只做 scope/focus。** `work_context.rs:38` 的 `WORK_CONTEXT_POLICY_VERSION = 2`、:256 `RequestPurpose`；没有 token 预算、模型能力或适配投影 [4]。
7. **评测只有 any-pass 的 `pass_at_k`。** `NativeSummary.pass_at_1/pass_at_k` 在 `crates/kiana-evals/src/native.rs:782-784`；`recompute_summary` 在 :862-915 按「前 k 个 trial 至少一个通过」计算 [10]；没有 `pass^k`，suite fingerprint 只覆盖 suite 内容与价格（22 E1 [19]）。
8. **没有能力画像、适配计划、能力台账、失败分类、健康/冷却。** 全仓 grep 无对应实现；`ModelFitDecision`/`CapabilityProfile` 等类型不存在。

### 差距与落地切入点

| Gap | 缺什么 | 落地位置 |
|---|---|---|
| G1 | fingerprint/profile/claim/requirement/decision/evidence 类型与 canonical hash | `kiana-work-protocol::capability`（或 `kiana-model-fit::protocol` 临时模块） |
| G2 | catalog → candidate 投影；不新增 provider 探测 | `kiana-config/src/models/fit.rs` |
| G3 | 失败分类、health TTL、cooldown、fallback 链 | `kiana-model-fit` 引擎 + `kiana-config` 路由策略 + 健康缓存 |
| G4 | 角色需求与 `ModelBinding` 解析 | 09 的 `AgentProfileSpec.model` 扩展；`subagent/work.rs` 派发时解析 |
| G5 | 适配计划生成与执行挂钩 | `kiana-session/src/subagent/{work.rs,runtime.rs}`；12 提供 context budget |
| G6 | 工具协议/工具子集选择 | `kiana-session` 工具表装配；复用 `kiana-ai::api::constrained_sampling` [12] |
| G7 | 回执有界修复与升级 | 15 的校验器 + `kiana-session` 执行循环；runtime 盖章不可模型生成 |
| G8 | 能力台账与 profile generation | `kiana-evals` + `kiana-model-fit` 纯函数；evidence 存 state dir |
| G9 | `pass^k` | `kiana-evals/src/native.rs`；按 22 D3 定义 |
| G10 | 决策事件与 PM 摘要 | `kiana-session` 会话条目 + 05 `SituationPacket` |

### 落地顺序（与用户「先单 PM 单 Worker」一致）

- **P0（无行为变化）**：类型 + fingerprint + profile store + fit 引擎 + 失败分类 + 确定性测试；shadow 模式只记录 `FitDecision`，全部 Role 仍用现模型。
- **P1**：`pass^k` + 能力 suite + 现有 DeepSeek 档位的 profile generation（未授权真实评测则只跑 faux + 标 UNVERIFIED）。
- **P2**：Worker 角色 canary：`Fit` 生效但 `Adaptation=off`；与固定模型 A/B；PM/Sub-PM/Reviewer 仍固定。
- **P3**：Worker 适配四杠杆 + fallback/health；PM/Sub-PM 只启用 `Fit`，适配保守；Reviewer 开始按独立性选型。
- **P4**：Reviewer 跨族独立性、完整消融、gate 集成（由 22 决定是否纳入）。

### 明确不做

- 不在 `kiana-ai` 的 `Model` 上加未经验证的能力布尔字段（会污染 provider 目录与协议）。
- 不从 provider 额外抓取能力元数据（26 不是 catalog owner）。
- 不把 profile 写入 Work header（header 是状态权威 [2]；profile 是只读引用）。
- 不在 P0/P1 改执行循环行为；不做「模型自动编排组织」。

## 验证与评测

### A. 确定性测试（先于任何真实模型调用；FauxCore/mock）

| ID | 被测点 | 断言 |
|---|---|---|
| T1 | fingerprint 稳定性 | 同输入同 hash；catalog 顺序/展示名变化不变；version/api/request_shape 变化必变；`kiana-json` 字节稳定 |
| T2 | hash canonical | 禁止 Debug/serde_json 路径；快照 golden；schema 前缀与版本正确 |
| T3 | fit 硬约束 | 必需能力 `Unknown` 永不入选；context 不足/denied/pinned 正确过滤；tie-break 确定 |
| T4 | 显式替换 | 请求模型不可用时：允许则产生一次 `ModelFitSubstitution`；不允许则 `FitError`，不静默 |
| T5 | 适配不降验收 | 生成前后验收标准、证据最低要求、权限包络的 canonical hash 不变；冲突时拒绝生成 |
| T6 | 拆解规则 | planning 低 → 单步、单 mutating call；planning 高 → 允许多工具；属性测试覆盖边界 |
| T7 | 工具 schema 简化 | 对样本工具集：原 schema 合法参数 ⊂ 简化 schema 合法参数；不满足则拒绝该简化 |
| T8 | effective context | `min(catalog, profile, 12 budget)`；永不超过 catalog；永不低于任务必需最小值 |
| T9 | 失败分类 | 表驱动 provider code/stop reason → class；Terminal 不重试；Transient 有界；last-resort 至多一次；cooldown 生效 |
| T10 | 回执修复 | 可机械补全字段 → 1 次修复；伪造证据 → 拒绝；第二次失败 → 升级；runtime 盖章字段不可被模型覆盖 |
| T11 | 台账聚合 | k=2 → Unknown；k=3 全过 → Supported；现场成功不升级；现场失败可降级；drift → Stale |
| T12 | 持久化/迁移 | 损坏/缺失 profile → fail-closed；写入原子；旧 generation 只读可复算；版本前缀保留 |
| T13 | 端到端 faux | 脚本化「弱模型」原生 JSON 失败、FlatJson 成功；强模型不受影响；事件/决策/回执全部可复算 |

### B. 真实模型评测（需用户明确授权；未跑标 UNVERIFIED）

- **身份**：复用 22 D2 的 `RunIdentity`（provider/model/snapshot/参数、prompt、profile、context policy、tool schema、harness、suite）[19]；Unpinned 结论降级。
- **主指标**：`independent_acceptance_rate @ pass^k`（k=3；release-critical k=5）。
- **副指标**：false-completion rate、每成功 Work 的 token/成本、wall time、repair success、switch rate、cache rebuild cost、human interventions、Unknown rate。
- **设计**：弱档模型上 2×2（fit off/on × adaptation off/on），强档模型对照；任务配对、cluster bootstrap、预注册 MDE 与停止规则（22 D7）；不足样本给 `Insufficient`。
- **结论**：`Improved / Degraded / Inconclusive / Insufficient`；不得用「至少一次成功」代替 `pass^k` [3][19]。
- **报告纪律**：先基线后目标；任何数字绑定 commit/tree/harness/模型指纹/日期；未授权列标 `UNVERIFIED`，不用 faux 结果冒充真实模型 [3][19]。

### C. 本模块的通过条件

1. T1–T13 全绿，且 P0 阶段对现有行为零变化（shadow 决策与真实派发一致）。
2. 弱档模型的 `pass^k` 在预注册对比中不劣于固定默认模型，且每成功 Work 成本不显著上升；否则默认关闭适配，只保留保守 fit。
3. 任何「弱模型受益」的对外表述必须有 22 的 identity 与 CI；否则只能写「机制已实现，效果未验证」。

## 未解决风险

| ID | 风险 | 影响 | 应对 |
|---|---|---|---|
| R1 | 缺少按任务类别的公开能力标注；画像是估计 | 选型可能错 | 保守 Unknown、现场降级、私有评测校准 |
| R2 | provider 不提供可钉住版本（如 DeepSeek） | 漂移无法检测 | `Unpinned` + 请求形状 + 定期 gold 重跑 + 结论降级 |
| R3 | 画像/适配过拟合评测集 | 虚高 | 私有 holdout、轮换、预注册、限制调参 |
| R4 | 画像维护成本高、易腐烂 | 决策失真 | 自动生成、TTL、drift 失效、季度审计 |
| R5 | 适配伤强模型或特定任务 | 质量回退 | 按状态启用、A/B、off 开关、回滚 |
| R6 | pass^k 需要多次运行，评测成本高 | 样本不足 | 分层抽样、pilot、只对 primary 推断 |
| R7 | 简化 schema 改变工具语义 | 参数被误解 | 属性测试 + 原 schema 兼容检查 + 回退 |
| R8 | 单 provider 时 Reviewer 独立性不足 | 自偏好/串谋 | `WeakModelDiversity` 标签 + 确定性测试/证据核验；不宣称独立模型评审 |
| R9 | 替换造成缓存重建，抵消收益 | 成本上升 | 只在步骤边界、11 缓存核算、净节省 ≤ 0 不换 |
| R10 | profile/decision 存储损坏或膨胀 | 不可审计 | 内容寻址、原子写、保留期与 Work 证据一致 |

## 参考文献（编号，locator，核查状态）

> 使用纪律：`exists=false` 或 `claim_status=wrong` 的引用不得作为依据；有 correction 的按修正后表述使用；未核实条目只进附录，不支撑决策。论文与产品条目来自本模块的调研输入（含逐条 citation check）；本会话未重复联网检索，但对本地 `reference_project` 的 aider、goose、codex、gemini-cli、Claude Code 路径做了抽查。本地 Kiana 代码与设计文档为本会话实际读取。

### Kiana 本地

| # | 来源与 locator | 状态 | 用于 |
|---|---|---|---|
| [1] | `Kiana_Work_设计想法总览.md` 行 15–19、24、42–51、55–63、67–70 | 已核实（通读） | 全篇；动机与边界 |
| [2] | `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md` §1、§2、§5、§7 W1–W6、§11 | 已核实（通读） | D2/D8；header 权威、Run 冻结 |
| [3] | `docs/implementation/kiana-v1/BASELINE-EVALUATION.md` §3、§7（`pass^k` k=3、执行纪律） | 已核实（通读） | D7；验证 |
| [4] | `crates/kiana-session/src/work_context.rs:38,256`（`WORK_CONTEXT_POLICY_VERSION=2`、`RequestPurpose`） | 已核实 | 现状 6；边界 |
| [5] | `crates/kiana-config/src/models/runtime.rs:494-505,3115-3170`（`ResolveModelOptions`、`resolve_model`、clamp） | 已核实（抽查） | 现状 2；D9 |
| [6] | `crates/kiana-session-core/src/virtual_models.rs:160-235`（`ModelRouteReason`、`RouteModelRef`、`RouteFailure`、`ModelRouteRequest`） | 已核实 | 现状 2；D9 |
| [7] | `crates/kiana-session/src/agent_definition/mod.rs:79-96,252-262`（`AgentModel`、`AgentDefinition.capabilities`） | 已核实 | 现状 3；D3 |
| [8] | `crates/kiana-session/src/subagent/work.rs:1215,1227-1245,2049`（profile_hash、Debug model、model 变更测试） | 已核实 | 现状 4；D2 |
| [9] | `crates/kiana-session/src/subagent/runtime.rs:76,153,1136-1153`（`model: Option<Model>`、审批重校验） | 已核实 | 现状 5；D2 |
| [10] | `crates/kiana-evals/src/native.rs:743-800,862-915`（`TrialResult`、`NativeSummary`、any-pass 计算） | 已核实 | 现状 7；G9 |
| [11] | `crates/kiana-ai/src/types.rs:736-796`（`Model` 字段：context_window、max_tokens、reasoning、thinking_level_map） | 已核实 | 现状 1；D1 |
| [12] | `crates/kiana-ai/src/api/constrained_sampling.rs:1-40`（strict JSON schema 子集、grammar 工具） | 已核实 | D4；D9 |
| [13] | `CLAUDE.md` 硬约束 #3/#4；`ARCHITECTURE.md` §4.3（kiana-json、LocalSet） | 已核实（项目约定） | 序列化；D9 |
| [14] | `/tmp/kplan/work-design/modules/09-agent-profile-sdk.md` D1/D2/D5/D11 | 已核实（本会话读取） | D2/D3/D9 |
| [15] | `.../11-budget-governor.md` D8/D13 | 已核实（本会话读取） | D5/D10 |
| [16] | `.../12-context-compiler.md` 职责、唯一编译路径、预算/裁剪 | 已核实（相关段） | D4 |
| [17] | `.../15-receipt-evidence.md` D2/D5（runtime 盖章、回执必填字段） | 已核实（相关段） | D4/D5 |
| [18] | `.../08-worker-runtime.md` W-RT-2、D4 | 已核实（相关段） | D2；MC-6 |
| [19] | `.../22-eval-and-gates.md` D2/D3/D6/D7/D10 | 已核实（本会话读取） | D6/D7；identity/pass^k/台账 |
| [20] | `.../05-pm-orchestrator.md` PI-1..PI-3、SituationPacket | 已核实（相关段） | D3/D8 |

### Reference projects（本地抽查）

| # | 来源与 locator | 状态 | 用于 |
|---|---|---|---|
| [21] | `reference_project/aider/aider/models.py:128-152,437-470`（`ModelSettings.edit_format`/`weak_model_name`、按模型分支） | 已核实（抽查） | D1/D4；业界表 |
| [22] | `reference_project/goose/crates/oi-kit-provider-types/src/context_limit.rs:44-92`（override > configured > discovery > canonical > default） | 已核实（抽查） | D1；业界表 |
| [23] | `reference_project/codex/codex-rs/protocol/src/openai_models.rs:480`（`comp_hash`）、`core/src/compact.rs:467`、`prompts/src/permissions_instructions_tests.rs:656`（`<model_switch>`） | 已核实（抽查） | D2/D3/D5；业界表 |
| [24] | `reference_project/gemini-cli/packages/core/src/availability/modelPolicy.ts:21-56`、`errorClassification.ts:24-46`、`fallback/handler.ts:16-63`、`modelAvailabilityService.ts:49-63`（FailureKind、isLastResort、30s TTL） | 已核实（抽查） | D5；业界表 |
| [25] | `reference_project/ClaudeCode/src/query.ts:1054`（haiku 承担工具摘要） | 已核实（抽查） | D3；业界表 |

### 产品机制条目（调研输入核查；仅用于对比表）

| # | 来源与机制 | 状态 | 用于 |
|---|---|---|---|
| [26] | Cline：capability 三态驱动降级 | 已核实（条目核查；未逐行） | 业界表；D1 思路 |
| [27] | opencode：freeform/grammar 工具渲染 | 已核实（条目核查） | 业界表；D4 |
| [28] | deer-flow：thinking/effort/dialect 请求整形 | 已核实（条目核查） | 业界表 |
| [29] | pydantic-ai：固定 continuation 模型 + rewind | 已核实（条目核查） | 业界表 |
| [30] | LiteLLM：有序 fallback、`context_window_fallbacks`、cooldown | 已核实（条目核查） | 业界表；D5 |
| [31] | OpenRouter：先 effort 后换模型、会话粘性 | 已核实（条目核查） | 业界表；D5 |
| [32] | Copilot/Cursor：缓存/档位边界路由 | 已核实（条目核查） | 业界表 |
| [33] | ToolShim：工具调用解释器回退 | 已核实（条目核查） | 业界表；D4 |
| [34] | goose：移除 Lead/Worker 自动切换 | 已核实（条目核查） | 业界表；反例 |

### 论文/研究

| # | 来源 | 状态 | 用于 |
|---|---|---|---|
| [35] | τ-bench，arXiv:2406.12045（`pass^k`） | 已核实（同批核查） | D6/D7 |
| [36] | RULER，arXiv:2404.06654（有效上下文） | 已核实（同批核查） | S2 |
| [37] | NoLiMa，arXiv:2502.05167（非字面匹配下退化） | 已核实（同批核查） | S2 |
| [38] | Context Rot，Chroma technical report（长度增加性能下降） | 已核实（同批核查；修正“位置效应”表述） | S2 |
| [39] | Lost in the Middle，arXiv:2307.03172 | 已核实（同批核查） | S2 |
| [40] | CodeAct，arXiv:2402.01030 | 已核实（同批核查） | S1/D4 |
| [41] | Let Me Speak Freely，arXiv:2408.02442 | 已核实（同批核查） | S1/C6/D4 |
| [42] | JSONSchemaBench，arXiv:2501.10868 | **修正**：测结构化输出引擎的 schema 覆盖率/合规，不是模型普遍能力 | S1/D4 |
| [43] | DSPy，arXiv:2310.03714 | 已核实（同批核查） | S4 |
| [44] | Agentless，arXiv:2407.01489 | 已核实（同批核查） | S4 |
| [45] | AI Agents That Matter，arXiv:2407.01502 | **修正**：使用成本-准确率联合评估；不引用其显著性结论 | S5/D7 |
| [46] | Towards a Science of Scaling Agent Systems，arXiv:2512.08296v3 | **修正**：原标题不存在；+80.8% 到 −70.0% 为多配置跨度 | C1/D3/D7 |
| [47] | Cognition，*Don't Build Multi-Agents* | 已核实（同批核查） | C1 |
| [48] | Anthropic，*How we built our multi-agent research system*（约 15× token 为厂商自报） | 已核实（厂商自报） | C1 |
| [49] | Huang et al.，*Large Language Models Cannot Self-Correct Reasoning Yet*，arXiv:2310.01798 | 已核实（同批核查） | C2/D5 |
| [50] | Zheng et al.，*Judging LLM-as-a-Judge*，arXiv:2306.05685（位置/冗长偏差） | 已核实（同批核查） | C3/D3 |
| [51] | *LLM Evaluators Recognize and Favor Their Own Generations*，arXiv:2404.13076 | **修正**：自识别 >90% 是特定实验，不外推 | C3/D3 |
| [52] | GSM1k（Scale AI 基准；不引用具体 ID） | 已核实（同批核查） | C4 |
| [53] | The SWE-Bench Illusion，arXiv:2506.12286 | 已核实（同批核查） | C4 |
| [54] | The Leaderboard Illusion，arXiv:2504.20879 | **修正**：不引用其具体归因百分比 | C4 |
| [55] | Large Language Monkeys，arXiv:2407.21787 | 已核实（同批核查） | S8/C5 |
| [56] | Scaling LLM Test-Time Compute Optimally，arXiv:2408.03314 | 已核实（同批核查） | S8/C5 |
| [57] | MAST，arXiv:2503.13657 | **修正**：6 名专家、150+ traces；κ=0.88 来自 3 名标注者对 15 条 trace | S6 |
| [58] | METR，*Measuring AI Ability to Complete Long Tasks*，arXiv:2503.14499 | 已核实（同批核查） | S7 |
| [59] | RouteLLM，arXiv:2406.18665 | **修正**：节省只在特定查询分布/训练数据下成立 | C7/D3 |
| [60] | FrugalGPT，arXiv:2305.05176 | 已核实（同批核查） | C7/D3 |
| [61] | The Complexity Trap，arXiv:2508.21433 | **修正**：掩码成本约减半；Gemini Flash thinking 上掩码 −4pp；hybrid 不总更好 | C8/D4 |

### 未核实（仅备查，不支撑任何决策）

- [U1] Agent-as-a-Judge（arXiv:2410.10934）：输入核查提示“接近人类多数”属过度表述；本会话未复核，故不用于 Reviewer 决策。
- [U2] GSM1k 的具体分数与污染审计数字：未复核；只用其“存在记忆化风险”的方向。
- [U3] Leaderboard Illusion 的归因百分比：未复核；只用“榜单可被博弈”的方向。
- [U4] METR 的时间跨度倍数：未复核；只用“长任务更难”的方向。
- [U5] 各厂商模型的具体价格/上下文数字：以 Kiana 目录为准，不在本文引用。
- [U6] Cline/opencode/deer-flow/pydantic-ai/LiteLLM/OpenRouter/Copilot/Cursor 的具体行号与实现细节：未逐行抽查；只用于业界对比，不作为决策唯一依据。

### 修正说明（本模块采用的口径）

- **JSONSchemaBench [42]**：不是“模型不能遵循 schema”，而是“结构化输出引擎的 schema 覆盖率/合规有限”；不能用它推断模型整体能力。
- **Let Me Speak Freely [41]**：格式限制会伤推理，因此只约束动作/回执，不约束推理文本。
- **Agent Scaling [46]**：标题按 *Towards a Science of Scaling Agent Systems*；收益跨度是配置级结论，不能外推单一任务。
- **Complexity Trap [61]**：掩码不是普遍更优；hybrid 与特定模型上可能更差。
- **MAST [57]**：κ 的样本量按修正口径写；不把 14 类原样搬进 Kiana。
- **RouteLLM [59]**：节省是条件性的，不能作为默认收益。
- **Leaderboard Illusion [54]**、**LLM self-recognition [51]**：不引用其具体百分比。
