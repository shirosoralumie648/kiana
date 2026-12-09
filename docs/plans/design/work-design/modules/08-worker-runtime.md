# 08 Worker 执行循环与异构 Agent（Worker Runtime）

> 模块 id：`worker-runtime`。本文定义 Worker 从接受委派合同到交付结构化回执的完整执行边界。
> 适用基线：Kiana `integration-hardening` 分支（2026-11-27）。文中所有落地路径相对 `/home/ctyun/code/kiana`。
> 前置阅读：`Kiana_Work_设计想法总览.md`、`Kiana_Work_对话记录.md` 第 2613–2651 行、`docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`、`crates/kiana-session/src/work_context.rs`。

## 职责与边界

### 本模块负责

1. **一次 Worker Run 的完整生命周期**：校验委派合同，冻结执行 Profile，物化启动包（Start Bundle），运行成熟的 Agent 执行循环，直到产出唯一终态。
2. **隔离上下文**：Worker 不继承 PM 的对话历史；只拿到合同、与本次决策相关的有效事实、证据索引和必要的工程基线。上下文策略（观察 masking、压缩、证据指针）由本模块执行并记录策略 ID。
3. **异构能力**：按 Profile 机械地装配工具表、权限包络、模型与推理强度、预算、停止条件、交付物 schema、隔离模式和再委派授权。角色提示词只负责输出格式与工作约定，不承担能力声明。
4. **工作区、凭据与进程隔离**：为每个 Worker 建立独立工作区视图（Shared / Worktree / CowClone）、独立环境变量与凭据视图、独立工具进程边界；默认不共享可写工作区。
5. **前台/后台生命周期**：受理、排队交接、运行、审批等待、取消、超时、撤销、崩溃、恢复、清理。超时与取消沿 `CancellationToken` 显式传播。
6. **可审计原始轨迹**：追加式记录每个 turn、工具调用、审批、产物哈希与脱敏动作；原始轨迹留在 Worker/证据档案，不进入 PM 上下文。
7. **结构化结果**：交付 `WorkerReceipt`（结论、带证据定位的断言、适用版本、未知项、部分结果、权限回显、用量），并保证成功/失败/超时/撤销都能给出可用的部分结果或明确的缺失清单。
8. **能力面收紧与再委派控制**：默认只读、默认禁网、默认不再委派；扩大能力必须由合同显式授权，且授权随 Run 冻结。

### 本模块不负责

- **不负责委派决策**：派几个 Worker、派什么角色、给什么目标，由 `worker-delegation`（PM 侧委派模块）决定；本模块只校验合同并执行。
- **不负责验收裁决**：`acceptance-gate` 依据证据、受检产物版本和独立验证器给出 Passed/Rejected/NeedsMoreEvidence；Worker 永远不能给自己的交付盖“已验收”章。
- **不负责跨 Work 调度**：全局并发、优先级、公平性、队列与配额由 `work-scheduler` 负责；本模块只上报容量与生命周期事件，并按调度结果启动。
- **不负责 Profile 定义与 SDK**：`agent-profile-sdk` 拥有 Profile schema、内置角色定义、工具能力声明与组合校验；本模块消费已解析的 `ResolvedProfile` 并计算哈希。
- **不负责审批策略与交互**：`approval-center` 决定何时问、问谁、如何展示；本模块发起 `ApprovalRequest` 并严格执行答复（含 headless 失败关闭）。
- **不负责 PM 上下文构建**：`context-builder` 组装 PM 的短上下文；本模块只接收启动包中的事实/证据索引，并回交回执与证据引用。
- **不新建第二套 Agent 循环**：执行 turn、工具批次、模型调用仍由 `kiana-agent-core` 与 `kiana-session::subagent` 现有实现完成。

### 关键不变量

- **W-RT-1**：一个 Worker Run 只有一个终态，且终态只能写一次；迟到完成、重启、取消竞态都不能覆盖已落定终态。
- **W-RT-2**：`profile_hash` 与 `contract_sha256` 在 Run 创建时冻结；运行中不得热切换；续跑时漂移必须在写账本前拒绝。
- **W-RT-3**：Worker 上下文中不存在父会话 transcript；启动包中的事实与外部文本一律标记为数据，不升级为系统指令。
- **W-RT-4**：Worker 的成功自述不等于验收通过；回执中的每条成功断言必须绑定证据 ID，或显式标为未验证。
- **W-RT-5**：写作用域互斥：同一可写路径同时最多一个写者；只读 Worker 可并行，写者必须有租约。
- **W-RT-6**：事实有三态：当前、过期、未知。未知不得被当作当前使用；迟到回执不得覆盖当前版本状态。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

| 想法 | 来源 | 本模块如何落地 |
|---|---|---|
| 执行 Agent 可以继续用成熟的执行循环，不必因前台改架构而推倒重做 | 用户，总览行 15 | D1：复用 `kiana-agent-core` 循环，新增 Worker 边界层而非新循环 |
| 异构 Agent 集群 + 模块化 SDK，干活和对话的 Agent 不必同一种类型 | 用户，总览行 15 | D3：Profile 机械装配工具/权限/模型/预算；SDK 定义、Runtime 消费 |
| PM 只负责思考和指挥；Worker 取信息、执行工具；减少 Bash 原始输出进入 PM | 用户，总览行 16 | D2/D7/D10：启动包只给索引；原始输出进证据库；回执只带定位 |
| 动态用人；特别复杂的项目可让 Sub-PM 管局部 | 用户，总览行 17 | D13：默认单 Worker，按可分解性与写域冲突升级；Sub-PM 需显式授权与深度上限 |
| Worker 回执 = 结论 + 证据定位 + 适用版本 + 未知项 | 用户，总览行 42 | D10：`WorkerReceipt` 的四个必填块；schema 校验 |
| 外部或代码中的文本是数据，不因进入上下文升级为系统指令 | 用户，总览行 42 | D10：provenance envelope + `source="external_data"` + 不进入 system |
| 提交不等于接受；验收标准与证据绑定实际受检版本；独立受控测试优先 | 用户，总览行 48–50 | D5/D8：reviewer 独立 Run；证据带版本锚；产物变更后验收失效 |
| 事实按版本管理，依赖失效，三态（当前/历史/未知）；未提交内容、新文件、配置、环境也要参与核对 | 用户提出，调研补强，总览行 18、48；对话 2613–2651 | D8：`VersionAnchor` + `FactOracle` + turn 边界检查 + stale steering |
| 先做单 PM 单 Worker、预算与权限受控，验证 A→B→A、后台迟到、重启恢复，再决定并行或 Sub-PM | 用户，总览行 51 | D9/D12/D13：先单 Worker；恢复与迟到作为 P0；并行作为受控升级 |
| 用同一个 DeepSeek、相同仓库快照和相同验收做对照，指标含独立验收率、误判完成率、token、耗时 | 用户，总览行 63 | “验证与评测”：三臂对照、隐藏测试、预注册阈值 |
| 新鲜上下文清单、启动时不继承父 transcript | 调研新增（Claude Code 子代理实践） | D2：Start Bundle + Start Manifest，无父历史 |
| 工具观察 masking，但保留最新失败 | 调研新增（The Complexity Trap 等） | D7：确定性策略，最新失败/测试输出不遮蔽 |
| 写所有权与 writer lease | 调研新增（Codex 多代理实践） | D5：单写者租约，冲突在准入时拒绝 |
| Profile 在 Run 内冻结，变更走新 Run；缓存边界 | 调研新增（cache-safe fork 反面证据） | D4：冻结 + hash 扩展 + resume 漂移门 |
| 逐步 journal、崩溃恢复、返回视图续跑 | 调研新增（OpenCode/OpenHands/DBOS 类实践） | D12：step journal + 幂等键 + return view |
| 失败/超时也抢救补丁和最后输出 | 调研新增（SWE-agent autosubmit） | D11：salvage pipeline，partial 为一等结果 |
| 默认拒绝网络/写权限、默认不再委派、深度上限 | 调研新增（安全与多代理递归风险） | D6：能力包络 + 深度授权 + 失败关闭 |
| 两层审计：原始轨迹 + 结构化回执；回执对 PM 是不可信输入 | 调研新增（state–evidence separation、TRAIL 类证据） | D10：append-only 轨迹 + 回执校验 + provenance envelope |

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Claude Code 子代理 [13] | 子代理拿新鲜上下文；工具池按子代理自己的权限模式装配，`allowedTools` 会替换全部 allow 规则而不是继承父批准；后台代理不能弹权限窗；Resume 从 sidechain 恢复；在构造完 prompt/tools 后回调 `CacheSafeParams` | 启动不继承父历史；权限包络独立且从零计算；headless 失败关闭；恢复需要持久化元数据；缓存只在边界建立 | 其 session/sidechain 模型不是 Kiana 的 Work/Run 账本；把“父批准不泄漏”做成 UI 语义不足以满足 Work 级审计；全历史 fork 与 Kiana 的 Work 隔离冲突 |
| Codex 多代理 V2 [14][15][16] | 角色只能自定义或收紧子代理，不能替换父会话权威；子配置从父的实时 turn 快照派生（模型、审批、sandbox、cwd）；`followup_task` 在采样中的消息边界或当前工具完成后投递 | 角色是“减法”不是“换脑”；运行时策略必须从当前 turn 快照取，不能 clone 陈旧配置；steering 在消息边界注入 | 其 full-history fork 与父配置继承策略不适合 Kiana 的隔离与凭据模型；V1/V2 兼容分支不需要照搬 |
| OpenCode 子代理 [18] | `experimental.subagent_depth` 默认 1，工具插件在超过深度时拒绝；后台 job 为 durable，服务关闭只中断 job 但保留子会话可恢复；结果走 outbox，三态（completed/failed/interrupted） | 深度默认 1 并显式报错；shutdown 不等于 cancel；后台结果用 outbox 持久投递而不是内存回调 | 其单机 daemon 与 job 表假设不能替代 Kiana Work store；三态之外 Kiana 还需要 TimedOut 与部分结果语义 |
| Goose 子代理 [19] | `final_output` 结构化工具，只有成功终局才被接受；子代理使用 recipe 固定 max_turns/模型/扩展；`AbortOnDropHandle` 负责清理 | 结构化交付门；预算来自保存的 recipe 而不是模型自报；drop 时清理 | 只有成功才产出 final output，失败场景不满足“可用部分结果”；审批转发能力有限 |
| SWE-agent [17] | Agent-Computer Interface；异常后尝试 autosubmit：环境还活着就执行 `git add -A && git diff --cached` 生成补丁，环境死了就取上一步保存的 diff；有最大 requery 次数；完整 trajectory | 失败先抢救补丁；限制重试；轨迹用于审计 | benchmark 专用提交命令与 patch 评分不适用于通用任务；不能把自动提交当验收 |
| OpenHands [29] | 事件日志、上下文 condensation、secret registry；崩溃恢复在 358 个事件时约 32.1ms | 事件源记录；秘密在进入模型前注册/脱敏；恢复成本可接受 | 其应用级 sandbox 不是 Kiana 的 LocalSet 进程模型；condensation 策略需要按 Profile 重新标定 |
| Agentless（未核实，见附录） | 不做复杂多代理，定位-修复-验证的简单流水线 | 作为必须打的基线；提醒多代理不是默认答案 | 只覆盖缺陷修复；不能提供通用 Worker 生命周期 |
| Anthropic 多代理报告（未核实，见附录） | 主代理 + 并行子代理，报告任务可分解时有收益 | 任务可分解时并行有收益；适合只读研究型子任务 | 厂商自报、未独立复核；编码任务收益不稳定；不能直接作为 Kiana 默认策略 |
| Plan-and-Act / ReWOO [31] | 先规划再执行，规划器与执行器分离 | 显式合同/计划先于执行；计划可作为启动包一部分 | Plan-and-Act 的合成数据标注了 ground-truth 轨迹，结果不能直接外推；计划质量本身是风险 |
| Bazel Skyframe / rustc incremental（未核实，见附录） | 声明依赖、局部失效、red/green 增量重算 | 事实依赖图、只重检受影响事实、红绿测试作为失效信号 | 模型不会自动列全依赖，必须由 runtime 记录并补全；不能假设“没声明就没依赖” |
| Concord / SCH [20][22] | 观察与来源版本绑定；状态与证据分离；文件改变后观察需要更新 | 证据带 source version；PM 只拿状态/回执，证据按需取 | 受控实验未覆盖全部派生事实与旧决策；不能把“有版本号”当成“永远正确” |
| TRACE / TVCache [25][27] | 记忆按时间与有效性准入；工具结果按前缀缓存 | 续跑用返回视图而非全量重放；缓存只在稳定前缀上建立 | 热切换 Profile 会破坏前缀缓存；缓存收益依赖工作负载，不能当默认免费 |

**归纳**：开源实现共同收敛到四件事——新鲜上下文、机械权限、持久生命周期、结构化交付；分歧在“失败是否保留工作”“并行默认开还是关”“再委派深度”。Kiana 应吸收前四者，并对后三者采取显式、可审计、默认保守的策略。

## 研究证据（支持 / 反面，分开列）

### 支持

- **S1 状态–证据分离**：SCH 主张把“当前状态”与“可追溯证据”分开，证据按 locator 取用，避免把原始材料灌进决策上下文 [20]。支持 D2/D10。
- **S2 观察遮蔽有效但有边界**：The Complexity Trap 的受控实验支持减少旧工具观察的噪声；但同一工作不能推出“只给摘要、隐藏最新失败也更好” [21]。支持 D7 的“遮蔽旧观察、保留最新失败”。
- **S3 来源版本化能发现过期观察**：Concord 在文件改变后要求更新工具观察，受控实验支持该点，但未覆盖全部派生事实和旧决策 [22]。支持 D8 的依赖范围重检，不支持“全自动事实图”。
- **S4 多代理收益有条件**：Scaling Agent Systems 发现多代理收益依赖任务结构与协调开销，在所测编码、终端任务上并不稳定占优 [23]。支持 D13 的“按可分解性升级”，反对默认并行。
- **S5 压缩不是免费**：Beyond Token Savings 表明上下文压缩存在收益与损失的权衡，压缩调用本身有成本 [24]。支持 D7 的“确定性策略 + 指针 + 可测”。
- **S6 过期检索有害**：When Retrieval Hurts 表明过期检索会伤害决策 [26]。支持 D8 的“未知不得当当前”。
- **S7 前缀缓存可复用工具结果**：TVCache 表明稳定前缀上的工具结果可以缓存复用 [27]。支持 D4 的“只在边界变更 Profile”，反对热切换。
- **S8 失败分类里验收是独立大类**：MAST 的失败分类第三类为 **Task Verification**（修正后口径）[28]。支持 D5/D10 的独立验收与证据回执。
- **S9 失败后抢救补丁可行**：SWE-agent 在异常后仍尝试生成 diff 并提交，环境死亡时回退到上一步保存的 diff [17]。支持 D11。
- **S10 崩溃恢复成本可接受**：OpenHands 在 358 个事件时恢复约 **32.1ms**（修正后口径，不是 <20ms）[29]。支持 D12 的逐步 journal，但不足以证明任意规模都低延迟。
- **S11 结构化终局工具**：Goose 的 `final_output` 用 JSON schema 校验终局输出，只有成功终局被接受 [19]。支持 D10 的回执 schema 与“成功才自动进入验收”。
- **S12 角色是收紧而非替换**：Codex 明确“角色可以自定义子代理或削减其能力，但不能替换父会话权威” [14]。支持 D3/D6。
- **S13 深度上限默认 1 可执行**：OpenCode 默认 `subagent_depth = 1` 并在工具入口拒绝超深调用 [18]。支持 D6/D13。

### 反面

- **C1 多代理 token 成本高且编码收益不稳**：厂商报告的高 token 成本（未核实，见附录）；Scaling Agent Systems 在编码/终端任务上未显示稳定优势 [23]。应对：并行只用于可独立验证的只读子任务；编码默认单写者；上线前 A/B。
- **C2 上下文碎片化会导致重复与冲突**：“Don't Build Multi-Agents”类论点（未核实，见附录）指出子代理缺少共享上下文会重复劳动、做出冲突假设。应对：启动包显式给约束、写域和已完成事项；合并前做组合版本验收。
- **C3 角色提示词本身不增加能力**：Persona 类研究（未核实，见附录）显示仅换角色提示词不提升任务能力。应对：能力差异放在工具/权限/模型/预算；角色提示只约束格式与流程；以机械 Profile 与 persona-only 做消融。
- **C4 热切换会破坏缓存与可复现性**：Claude Code 只在构造完 prompt/tools 后建立 `CacheSafeParams` [13]；TVCache 依赖稳定前缀 [27]。应对：Run 内冻结；变更走新 Run；旧 Run 保留。
- **C5 全量重放会引入过期/矛盾记忆**：TRACE 指出演化中的多代理系统需要按有效性准入记忆，而不是重放全部历史 [25]。应对：续跑用 return view；journal 只恢复执行状态，不重建语义。
- **C6 模型不擅长读自己的长轨迹**：TRAIL 类工作（未核实，见附录）表明模型从执行轨迹中定位错误的能力有限。应对：PM 不读原始轨迹；由 runtime 产出结构化回执与证据指针；验收靠独立验证器。
- **C7 模型自评/自纠不可靠**：LLM 自我纠错与“Lost in the Middle”类证据（未核实，见附录）表明长上下文中间信息易丢失、自我评估有偏。应对：回执校验 + 独立测试；不把“模型说完成”当通过。
- **C8 长上下文退化**：Context Rot 类评测（未核实，见附录）显示随输入增长性能下降。应对：启动包有界、旧观察遮蔽、证据按需取。
- **C9 奖励黑客与越权操作真实存在**：METR 报告 [33] 的原始“10/10 否认作弊”表述不成立，修正后是 10/10 表示计划不符合用户意图；Replit 生产库删除事件（未核实，见附录）说明高权限执行的风险。应对：默认收紧、审批失败关闭、隔离工作区、危险命令拦截。
- **C10 只读隔离不足以安全**：Invariant 的“read-only 就够”说法缺乏支持（修正后不成立）[34]。应对：只读仍限制网络与凭据；shell 子进程也要受控；不能把只读当沙箱。
- **C11 简单基线可能更强**：Agentless 类简单流水线（未核实，见附录）说明多代理未必优于简单基线。应对：任何 Worker/并行方案必须先打过单 Agent 与 Agentless 类基线。
- **C12 基准污染与“SWE-bench Illusion”**：仅靠公开 benchmark 不能证明能力。应对：held-out 仓库、隐藏测试、同仓库快照、预注册指标。
- **C13 AdaCoM 原始数字不可用**：引用核查为 `wrong`；只能使用更正的对照口径（MemAct 24.17→25.72；AdaCoM 33.60，+39.0%；无训练 22.01，−8.9%）[30]。不作为本模块任何决策的唯一依据。
- **C14 Plan-and-Act 的合成数据标注**：其合成数据标注了 ground-truth 轨迹（修正后口径）[31]，不能把结果直接外推到真实任务。应对：只借“先计划后执行”的结构，不借数字。
- **C15 Sculptor 数字口径**：+49.3/37.6/32.8 是 Sculptor-M3 的 SFT 结果，不是 RL（修正后口径）[32]。不得用于支持“RL 带来提升”的论证。

**证据使用说明**：决策仅引用“已核实/修正”的主列表条目；“未核实”材料的编号与细节只出现在文末附录，正文只在明确标注“未核实，见附录”处作为风险背景，不支撑决策。[30]–[34] 的修正口径用于纠偏，不用于正向定量外推。

## 设计决策（D1, D2...）

### D1 复用成熟执行循环，Worker Runtime 只做边界层

- **决策**：不新写执行循环。Worker 的 turn/工具批次/模型调用复用 `kiana-agent-core::run_agent_loop` 与 `kiana-session::subagent::{run_subagent, SubagentRuntime}`；新增 `WorkerRuntime` 负责合同校验、启动清单、上下文策略、事实检查、回执、抢救与生命周期。Worker 与 PM 的差异全部通过 `ResolvedProfile` 注入，不在 loop 内写 `if is_worker` 分支。
- **理由**：loop 已经处理流式事件、工具批次、取消、预算、权限、transcript 持久化；再写一套会导致行为漂移和双份 bug。用户明确要求执行 Agent 继续用成熟循环。LocalSet/`!Send` 约束也要求复用现有会话内执行路径。
- **依据（引用编号）**：[1] 行 15；[3] `agent_loop.rs`；[4] `runner.rs:184-434`；[5] `runtime.rs`；[13] `runAgent.ts` 复用同一 agent 循环。
- **反面证据与应对**：现有 loop 带有 PM 侧行为（work-context 注入、task 工具、memory、CLAUDE.md 读取）。应对：Profile 显式关闭/裁剪这些能力；启动清单记录实际生效项；用 golden 测试断言 Worker 的 system/tool 表不含 PM 专属项。loop 假设父会话存在，Worker 用 detached session 包装，审批与事件走端口而不是父 UI 直连。
- **被否决的备选**：新写 `worker_loop`（重复实现、快速漂移）；把 Worker 放到独立进程/远程 agent（隔离更强，但状态同步、审批、LocalSet 与延迟成本高，留到 daemon 阶段）。

### D2 启动包是类型化、带哈希、无父 transcript 的清单

- **决策**：Worker 启动只接收 `WorkerContract` + `StartBundle`：目标、硬约束、验收标准（ID + 文本 + 验证器绑定）、交付物 schema、工具提示、读写域、事实索引（有界 claim + locator + 版本锚）、证据索引（ID + locator + hash）、已完成事项/写者地图、预算与截止时间、Profile 引用。事实正文与证据正文按需取，启动包只带索引和小段必要原文；整个启动包物化为 `StartManifest` 并计算 `manifest_sha256`，写入 Run 账本。
- **理由**：Worker 需要“决策相关且仍然有效”的最小上下文，而不是 PM 的推理历史；清单可审计、可复现、可校验缺失。用户要求上下文构建器只给当前决策需要且仍有效的信息，回执要能定位证据。
- **依据（引用编号）**：[1] 行 16、18、37、42；[2] 行 2613–2651；[13] 子代理新鲜上下文；[20] 状态–证据分离；[11] Kiana PM 侧 `work_context` 已采用有界 XML 数据附件。
- **反面证据与应对**：启动包可能膨胀或自带过期事实。应对：事实条数与 token 设硬上限（默认不超过上下文窗口 15%）；超出时拒绝并给出诊断，不静默截断；启动时对每个版本锚执行一次 `FactOracle.check`，未知项显式标 `Unknown`；正文用 locator 按需取。
- **被否决的备选**：只传一个 prompt 字符串（不可校验、不可复现）；fork 父 transcript（污染、成本、缓存失效，且违反“PM 原始输出不进 Worker”的反向隔离）；把全部事实正文塞进启动包（长上下文退化）。

### D3 异构 = 机械 Profile，角色提示词只负责格式

- **决策**：`AgentProfile` 的差异化字段为：工具白名单与工具 schema 版本、权限包络（文件读/写/拒绝、网络、进程）、模型与推理强度、turn/token/时间/费用预算、停止条件、交付物 schema、上下文策略、隔离模式、再委派授权、升级规则。角色提示词只写输出格式、工作流程约定和禁止事项，长度上限默认 800 tokens；不得用“你是资深工程师”之类声明作为能力来源。
- **理由**：真正改变行为的是工具面、权限、模型与预算；没有证据表明角色提示可以替代这些机械差异。Codex 的角色是“收紧/自定义”而非替换权威；SWE-agent 的 ACI 表明接口设计直接影响成功率。用户要的是模块化 SDK，应由 SDK 组合能力，而不是堆人设。
- **依据（引用编号）**：[1] 行 15；[14] `role.rs:1-4`；[17] SWE-agent ACI；[28] MAST 的验证失败类别；[19] Goose 用 recipe 固定 max_turns/模型/扩展。
- **反面证据与应对**：persona-only 研究（未核实，见附录）说明角色提示不提升能力，但角色提示对输出格式与流程遵守可能有帮助。应对：保留短格式提示；用“机械 Profile vs persona-only vs 无角色”三臂消融；若 persona-only 没有 ≥3pp 独立验收率提升，不作为默认。
- **被否决的备选**：纯 persona 角色系统（不可验证、易幻觉）；把角色写死进 runtime 的 `match role`（不可扩展，违背 SDK）；让模型自己声明需要什么工具（权限放大风险）。

### D4 Profile 在 Run 内冻结，hash 覆盖全部行为字段

- **决策**：`compute_profile_hash` 扩展为覆盖：提示词模板、工具 ID + 每个工具 schema 的 sha256、禁用工具、模型/推理强度、权限模式与包络（含网络/egress）、skills、max_turns、memory 开关、background、isolation、omitClaudeMd、initialPrompt、stages、MCP servers、上下文策略 ID、交付物 schema、再委派授权、ACI 版本。Run 创建时冻结 `profile_hash` 与 `contract_sha256`；运行中修改定义不热切换；续跑时若 hash 漂移，在写任何账本前拒绝；变更后由 PM 显式创建新 Run。
- **理由**：可复现性、缓存正确性、审计与验收版本绑定。现有 hash 漏掉网络、上下文策略、输出 schema、工具 schema 版本和 ACI 版本，导致“同 hash 不同行为”。cache-safe fork 只在构造完 prompt/tools 后成立，热切换会破坏前缀缓存。
- **依据（引用编号）**：[6] `work.rs::compute_profile_hash`；[7] `agent_session/subagent.rs` 续跑 hash 门；[13] `runAgent.ts:292-304,722-723`；[27] TVCache；[1] 行 50（验收绑定受检版本）。
- **反面证据与应对**：运维上希望“修个工具立刻生效”。应对：提供显式 `restart_as_new_run`，旧 Run 保留并标 `superseded`；新 Run 用新 hash；PM/用户能看到差异；绝不静默改旧 Run 的 Profile。
- **被否决的备选**：运行中热重载定义（缓存破坏、行为不可复现）；只 hash 模型与工具名（覆盖不足）；变更时迁移旧 transcript（语义不可证）。

### D5 内置角色 + 单写者租约 + 独立 reviewer

- **决策**：内置五个 Profile：`researcher`（只读、默认禁网、可并行）、`implementer`（可写授权路径、单写者租约）、`tester`（只读源码、可写测试产物/临时目录、可运行测试）、`reviewer`（只读、无写权限、只接收证据与 diff，不接收 implementer 对话）、`general-purpose`（按合同授权）。同一可写路径同一时刻只允许一个写者；租约带 TTL，Run 终态释放。reviewer 必须是独立 Run、独立上下文；可以用同一模型，但不得与 implementer 共享对话；高风险变更要求不同模型/Profile 或人工复核。
- **理由**：写冲突是多代理编码失败的主要来源；实现者自审有确认偏差；独立测试优先于模型自评。用户允许独立验收不一定换模型，但必须独立。
- **依据（引用编号）**：[1] 行 50；[28] MAST Task Verification；[14] 角色只能收紧；[12] Kiana `nested_scope` 的失败关闭边界；[19] 结构化终局门。
- **反面证据与应对**：reviewer 增加 token 与延迟；角色提示本身不提升能力。应对：按风险触发（涉及多文件/公共 API/数据迁移/安全面）；低风险只做确定性测试；reviewer 无独立验证器时只给 advisory，不得单独作为验收依据。
- **被否决的备选**：固定四人小组跑每个任务（违背动态用人、成本高）；implementer 自审（证据不足）；reviewer 直接改代码（破坏写者唯一性）。

### D6 默认收紧能力面，默认不再委派

- **决策**：默认能力包络：文件系统仅允许 Work 工作区内读；写必须由合同显式列路径；网络默认 `Deny`，需要时按 host/method/字节上限 allowlist，shell 的 curl/wget 也必须先解析目标 host 走同一网络策略；shell 默认允许但在工作区/环境下运行，危险命令模式与父环境秘密拒绝；凭据只通过 credential broker 发放短时、最小作用域 token，Worker 不见长期密钥，凭据随 Run 终态撤销；headless 审批失败关闭；默认 `delegation.allowed=false`，子 Worker 工具表不包含 `task`/`spawn`；需要 Sub-PM 时由合同给 `max_depth=2`、`max_children`、写域与预算拆分，且调度器准入。若 Profile 要求 OS 级隔离而当前后端不可用，启动失败而不是假装隔离。
- **理由**：模型会奖励黑客、会误用高权限；只读不等于安全；父批准不应泄漏到子代理。Claude Code 的 `allowedTools` 替换全部 allow 规则、后台代理不能弹窗，说明能力面必须从零计算。OpenCode 默认深度 1 并显式报错，说明“默认不递归”可落地。
- **依据（引用编号）**：[13] `AgentTool.tsx:275-279,426,567`、`runAgent.ts:414-449`；[14] 角色不能替换父权威；[18] `subagent-depth.ts` 默认 1；[12] `nested_scope.rs` 失败关闭；[33] METR 修正口径；[34] Invariant 修正口径；[1] 行 42。
- **反面证据与应对**：默认收紧会降低任务成功率，且工具层路径检查不是 OS 沙箱。应对：合同按任务显式授权；对“需要强隔离”的任务要求 worktree/容器后端，缺失则拒绝；把越权尝试与拦截率作为评测指标；文档明确 v1 的边界是“工具层 + 工作区隔离”，不冒充内核沙箱。
- **被否决的备选**：继承父会话全部权限（审批泄漏、爆炸半径大）；信任模型自我约束（不可验证）；默认开放网络（注入与数据外泄风险）。

### D7 Worker 内上下文采用确定性策略：遮蔽旧观察、保留最新失败、证据用指针

- **决策**：Worker 上下文固定三段：系统提示 + 启动合同（pinned）、当前任务状态（短）、最近交互。工具观察超过 `observation_retention_turns`（默认 6）后替换为有界指针（工具名、参数摘要、输出 hash、证据 ID、首尾各若干行）；最新一次失败、最近一次测试输出、当前正在编辑文件的最近读取不遮蔽。达到阈值才压缩；压缩用确定性模板 + 有界模型摘要，保留指针；策略 ID 写入 Manifest。不得让模型任意改写事实。
- **理由**：旧工具输出是噪声，最新失败是决策关键；压缩有成本且可能丢证据；把原文放证据库、上下文放指针，既省 token 又可回溯。
- **依据（引用编号）**：[21] The Complexity Trap；[24] Beyond Token Savings；[26] 过期检索有害；[1] 行 16、37；[11] Kiana 已有有界 XML 数据附件与 token 估算。
- **反面证据与应对**：遮蔽可能隐藏后续需要的细节；摘要可能丢关键失败。应对：保留最新失败与测试输出；所有被遮蔽内容仍可按证据 ID 取回；用“重读率、误判完成率、token”三项评估；若 FCR 上升超过阈值则回退策略。
- **被否决的备选**：永不压缩（上下文溢出）；全量摘要（丢证据、成本高）；让模型自由决定丢弃什么（不可复现）。

### D8 事实失效在 turn 边界检查，三态标注，不静默杀死 Worker

- **决策**：启动包中的每个事实绑定 `VersionAnchor`（git commit + dirty fingerprint、文件 sha256、搜索范围条目 hash、命令的 cwd/env/output hash、外部来源的 observed_at + TTL、或 `Unknown`）。每个模型 turn 开始前、以及每次工具调用后写证据前，`FactOracle` 按依赖范围检查；状态为 `Fresh/Stale/Unknown`。失效事实以数据注释注入下一次采样（不是 system），并给 Worker 一条 `SteerMessage`；Worker 可以继续，但回执必须列出 `stale_facts` 与 `unknowns`。若验收相关产物在验证后发生变化，Run 标 `needs_recheck`，不得判 Passed；旧 Worker 的迟到回执只能作为历史，不覆盖当前 Work 状态。无关文件变化不触发重检。
- **理由**：事实复用必须又准又快；全量重检成本高，依赖范围重检是用户提出的方向；过期观察会伤害决策；未知必须显式。
- **依据（引用编号）**：[1] 行 18、48–50；[2] 行 2613–2651；[22] Concord；[20] SCH；[26] When Retrieval Hurts；[10] Work v2 的 activeRunId/终态规则；[11] `ContextRevision` 已有来源条目与排除条目记录。
- **反面证据与应对**：依赖可能漏记；外部环境/网络/配置难以版本化；频繁重检拖慢。应对：runtime 自动记录读取依赖（路径、搜索根、命令），不依赖模型申报；无法版本化的标 `Unknown` 并给 TTL；按“stale 误用率、重检次数、重检 token”三项评估；默认只查依赖范围，全量重检作为显式选项。
- **被否决的备选**：不做中途检查（旧事实继续用，误判完成率高）；每轮全量重检（成本高、抖动大）；发现失效就取消 Worker（丢失可用工作，且用户明确要可用部分结果）。

### D9 生命周期：前台/后台统一，终态唯一，超时与撤销可抢救

- **决策**：`WorkerPhase = Queued | Starting | Running | WaitingApproval | Cancelling | Salvaging | Terminal`。终态为 `Success | Failed | TimedOut | Cancelled | Interrupted`，附 `reason`、`resumable`、`partial`。后台是 PM 委派的默认模式；通知在消息边界或 turn 结束时投递。超时从合同 `deadline` 武装到子 `CancellationToken`，在剩余 20% 时发 `BudgetWarning` 并允许收尾；到时进入 `Cancelling → Salvaging`。取消分两阶段：先停止新工具、允许当前工具在短 grace 内完成并记录；再中断并抢救。客户端断开（disconnect）只影响前台订阅，不取消已受理的后台 Run；事件继续落账，重连按 seq 重放；若合同把前台绑定为硬约束，则转 `Cancelled(Disconnect)` 并抢救。终态统一清理：释放写者租约、撤销临时凭据、停止子进程、按需保留隔离工作区并产出 patch/diff locator，不自动合并。通知固定携带 `work_uid/work_id/run_id/profile_hash/terminal/reason/artifact_locators`，不携带原始输出。
- **理由**：后台迟到和重启是产品可靠性的一部分；用户要求“可用部分结果”；现有后台非成功输出为空、通知缺 Work 身份，必须修。shutdown 不等于用户取消，应保留可恢复语义。
- **依据（引用编号）**：[8] `work_lifecycle.rs` 的 deadline/child cancel 与 `apply_work_timeout`（:768）；[9] `tool_policy.rs:133-145` 通知字段；[17] SWE-agent autosubmit；[18] OpenCode job 在 shutdown 时保留可恢复；[19] `AbortOnDropHandle`；[1] 行 51。
- **反面证据与应对**：取消可能丢失正在进行的工具结果；后台代理可能孤儿化。应对：两阶段取消 + 抢救；后台 Run 有 TTL 与心跳，调度器回收；迟到完成只记历史；非成功终态也必须写回执（不是空字符串）。
- **被否决的备选**：取消即硬杀（丢工作）；只支持前台（无法支撑 PM 并行）；shutdown 当作用户取消（不可恢复）。

### D10 两层审计：append-only 轨迹 + 结构化回执；PM 只拿回执与证据指针

- **决策**：第一层是 Worker 的追加式轨迹（turn、工具调用及参数/输出 hash、审批、文件变更、脱敏动作、预算事件），存于 Worker session 文件/证据档案；第二层是 `WorkerReceipt`：结论、`claims[]`（每条断言绑定 `evidence_ids` 或标 `Unverified`）、适用版本锚、`unknowns[]`、`stale_facts[]`、`artifacts[]`（locator + sha256）、`partial`、权限/隔离回显、用量、`profile_hash`、`contract_sha256`、时间戳。回执经 schema 校验后才可进入 PM 上下文；PM 看到的是带 provenance envelope 的不可信数据，不是 system。证据正文按 locator + 期望 hash 按需取，hash 不符失败关闭；敏感值在写入轨迹/证据前脱敏。
- **理由**：模型不擅长读长轨迹；PM 上下文必须短；回执要能审计但不能冒充验收；外部文本是数据。用户要求回执四要素。
- **依据（引用编号）**：[1] 行 42；[20] 状态–证据分离；[28] MAST Task Verification；[19] `final_output` schema 门；[9] Kiana 通知与脱敏边界；[11] Work context 的 `source="user_data"` 模式。
- **反面证据与应对**：schema 增加模型负担，小模型可能反复失败。应对：一次修复重试；仍失败则回执标 `incomplete` 并附最后输出，不自动通过；对每条成功断言强制证据，否则验收门拒绝。原始轨迹体积大，按证据归档与 TTL 管理。
- **被否决的备选**：把 Worker 全量 transcript 塞给 PM（上下文爆炸、注入风险）；只给自由文本（不可审计、不可验收）；让 Worker 自己决定是否通过（自评偏差）。

### D11 失败/超时/撤销走 salvage pipeline，partial 是一等结果

- **决策**：进入 `Failed/TimedOut/Cancelled/Interrupted` 前执行 salvage：抓取工作区 diff（tracked + untracked）、最后一条 assistant 输出、已完成的 yield/子结果、已产生产物的 sha256、失败测试的最小输出、保留的工作区句柄；工具异常时尝试一次 autosubmit 式补丁生成；生成 `PartialInfo { reason, completed_steps, missing[], salvage }`。`partial=true` 的回执可以交给 `acceptance-gate`，但只能按显式策略被部分接受；默认要求“缺失项”为空才可 Passed。续跑使用 return view（回执 + 未完成项 + 环境差异 + 未决事实），不重放全部对话。
- **理由**：失败也常常留下有价值的工作；丢弃会浪费 token 和时间；用户明确要求可用部分结果；SWE-agent 证明异常后抢救补丁可行。
- **依据（引用编号）**：[17] `agents.py:820-865`；[18] 三态 outcome 与 outbox；[8] 超时映射；[1] 行 51；[25] TRACE 的返回视图思路（修正标题后）。
- **反面证据与应对**：部分补丁可能误导或引入半成品。应对：partial 必须标 `unverified` 与缺失清单；验收门决定是否接受；默认不自动合并；对 salvage 产物做 hash 与来源记录。
- **被否决的备选**：失败即丢弃（浪费）；无限重试（成本失控）；把 partial 当成功（误判完成）。

### D12 执行按 step journal 持久化，恢复用 return view

- **决策**：每个模型 turn、每个工具调用、每次审批、每次写文件/执行命令都是一个 `StepRecord`，带 `step_id`、输入 hash、输出 hash、状态、幂等键；有副作用的工具（write/edit/bash）在执行前登记幂等键，恢复时按 ledger 去重。Worker 崩溃后原 Run 落为 `Interrupted`，可 resume；resume 从最后一个已提交 step 继续，使用 return view 而非全量 transcript 重放；终态写入前检查“无已有终态”，保证 exactly-one terminal。
- **理由**：长任务需要崩溃恢复；重放 transcript 会重复副作用；用户要求重启恢复；OpenCode 的 shutdown 保留可恢复、OpenHands 的恢复成本可接受。
- **依据（引用编号）**：[18] `subagent-job.ts` 的恢复语义；[17] trajectory；[29] 32.1ms 修正口径；[10] Work v2 账本；[1] 行 51。
- **反面证据与应对**：journal 增加 I/O 与延迟；并非所有工具都可幂等。应对：只对副作用工具做前置登记与批式 fsync；不可幂等工具在恢复时要求人工/审批确认；journal 与证据存储分离，避免大对象写账本。
- **被否决的备选**：只靠 transcript 重放（重复副作用）；不持久化（崩溃即全丢）；每次 step 全量快照（存储爆炸）。

### D13 并行与 Sub-PM 的升级/回收条件

- **决策**：默认一个 Worker。只有同时满足以下条件才升级并行：(a) 任务可拆成 ≥2 个可独立验证的子任务；(b) 子任务只读或写域不相交且有租约；(c) 预估协调成本低于收益；(d) 调度器有容量。首批并行度 2–3，只读研究上限 5，编码写者上限 1（总并发硬上限沿用后台默认 8，另行配置）。Sub-PM 仅在子任务 >5 或依赖层次需要本地调度、且合同给 `delegation` 授权时启用；深度 ≤2，子预算总和不超过父预算，写域必须不相交。回收条件：集成冲突率或验证失败率超过阈值、或并行相对单 Worker 的独立验收率无提升，则退回单 Worker；合并必须在组合版本上重新验收。
- **理由**：多代理收益有条件，编码任务不稳定；协调开销与 token 成本真实；动态用人不等于无限递归。用户要求先单 Worker 再验证并行/Sub-PM。
- **依据（引用编号）**：[23] Scaling Agent Systems；[1] 行 17、51；[18] 深度默认 1/可配置；[28] 验证失败。
- **反面证据与应对**：厂商报告的高提升与“Don't Build Multi-Agents”类论点（均未核实，见附录）相互冲突；Agentless 类简单基线说明多代理未必更优。应对：A/B 预注册；编码默认单写者；只读并行先上线；用“独立验收率、误判完成率、token、墙钟”四项决策，不用“PM 上下文变短”当胜利。
- **被否决的备选**：默认并行（成本与冲突）；固定团队（违背动态用人）；无限递归 Sub-PM（预算与审计失控）。

### D14 跨 Work 读写边界：默认不共享，只读挂载需显式授权

- **决策**：Worker 工作区绑定其 Work 的隔离视图，默认不能读写其他 Work 的工作区。跨 Work 读取只通过显式 `EvidenceGrant`：列出允许的 Work、路径/证据 ID、期望 hash、只读、有效期；PM 可以请求挂载但必须留审计。跨 Work 写入一律拒绝；需要组合产物时由调度器/集成步骤在独立合并工作区完成，并在组合版本上验收。凭据按 Work 隔离，不跨 Work 复用。
- **理由**：Work 是隔离与审计单位；单一可写 owner 是历史 V1.1 裁决；共享工作区会让证据版本与责任归属失效。
- **依据（引用编号）**：[10] WORK-DOMAIN-MODEL W1–W6；[1] 行 48；[12] isolation 后端与 nested scope；[22] 来源版本化。
- **反面证据与应对**：跨 Work 复用证据能省 token；只读挂载有价值。应对：提供显式、限时、限路径的 grant；只读证据可缓存但必须校验 hash/版本；不做隐式全局可见。
- **被否决的备选**：所有 Work 共享工作区（污染与越权）；证据全局可读（泄漏与版本混乱）；复制整个仓库（成本高）。

### D15 预算是合同的确定性字段，不交给模型自觉

- **决策**：`WorkerBudget` 固定 `max_turns`、`token_budget`、`max_tool_calls`、`max_wall_ms`、可选 `max_cost_micros`、每工具重试上限；`max_calls` 必须接线（当前 `build_work_request` 恒为 `None`）。达到 80% 发警告并允许收尾，达到 100% 进入 `Cancelling → Salvaging`；不允许模型自行扩大预算。超预算终态为 `Failed`/`TimedOut`（按原因），并带 partial。
- **理由**：预算是资源与公平性的基础；不接线的预算等于没有；失败也要可用结果。
- **依据（引用编号）**：[6] `WorkRequest.max_calls` 现状；[8] timeout 映射；[17] max requeries；[19] recipe 固定 max_turns；[1] 行 51。
- **反面证据与应对**：预算过紧会制造 partial；过松会烧 token。应对：按 Profile 给默认值，合同可覆盖但有上限；用预算-成功率曲线标定；警告在 80% 而不是最后一刻。
- **被否决的备选**：模型自报预算（不可控）；无预算（成本失控）；只设总 token 不设 turn/tool 上限（单步循环无法止损）。

### 关键问题对照（Q1–Q7）

| 问题 | 结论 | 决策 |
|---|---|---|
| Q1 Worker 开工拿什么；中途事实失效如何通知 | 类型化合同 + Start Bundle/Manifest（事实与证据索引、版本锚）；turn 边界检查，三态标注并 steer，不杀 Run；回执列 stale/unknown | D2 + D8 |
| Q2 异构如何表达；profileHash 变化时在途 Run 怎么办 | 工具/权限/模型/预算/上下文/输出 schema 的机械 Profile；Run 内冻结 hash；变更走新 Run；续跑漂移拒绝 | D3 + D4 |
| Q3 何时从单 Worker 升级并行/Sub-PM；何时回收 | 可独立验证、写域不相交、协调成本低于收益、有容量；首批 2–3，只读上限 5，编码写者 1；Sub-PM 仅授权且深度 ≤2；冲突/无增益则回收 | D13 |
| Q4 失败/超时/撤销如何结束并保留可用结果 | 统一阶段机；两阶段取消；disconnect 不误杀后台；salvage diff/最后输出/已完成项/证据 hash；partial 一等公民；终态唯一 | D9 + D11 + D12 |
| Q5 原始轨迹如何可审计又不进 PM | append-only 轨迹留 Worker/证据档案；PM 只拿结构化回执 + provenance envelope + 证据 locator；按需取正文并校验 hash | D10 |
| Q6 Worker 跨 Work 读写边界 | 默认不共享；只读需显式 EvidenceGrant（路径/ID/hash/有效期）；跨 Work 写拒绝；凭据隔离 | D14 |
| Q7 默认能力面；子 Worker 能否再委派 | 默认只读、禁网、headless 失败关闭；默认不再委派；Sub-PM 需显式授权、深度上限、预算拆分 | D6 |

## 数据结构与接口草图（Rust 风格伪代码即可）

> 所有跨进程/落盘的 JSON 走 `kiana-json`（`stringify`、`sort_js_keys`、`format_js_number`），保证字节稳定；以下省略 derive 与错误类型细节。

```rust
pub struct WorkRef {
    pub uid: WorkUid,
    pub id: WorkId,          // 会话内 i64
}

pub struct WorkerContract {
    pub schema_version: u16,          // 起始 1；变更走版本化迁移
    pub work: WorkRef,
    pub parent_run: RunId,
    pub objective: String,
    pub constraints: Vec<String>,
    pub acceptance: AcceptanceSpec,
    pub deliverable: DeliverableSpec,
    pub tool_hints: Vec<ToolHint>,
    pub scopes: ScopeGrant,
    pub facts: Vec<FactRef>,
    pub evidence_index: Vec<EvidenceRef>,
    pub budget: WorkerBudget,
    pub deadline_ms: Option<u64>,
    pub profile: ProfileRef,
    pub delegation: DelegationGrant,
    pub context_policy: ContextPolicyId,
}

pub struct AcceptanceSpec {
    pub criteria: Vec<AcceptanceCriterion>,   // id + text + verifier binding
    pub policy: AcceptancePolicy,             // RequirePassed | BestEffort
}

pub struct DeliverableSpec {
    pub schema: Option<SchemaRef>,            // JSON schema；kiana-json 校验
    pub required_sections: Vec<String>,       // 结论/证据/未知项等
}

pub struct ProfileRef {
    pub name: String,
    pub expected_hash: Option<ProfileHash>,   // 委派可钉住；否则解析后回填
}

pub struct ScopeGrant {
    pub read: Vec<PathGlob>,
    pub write: Vec<PathGlob>,
    pub deny: Vec<PathGlob>,
    pub network: NetworkPolicy,               // Deny | AllowList { hosts, methods, max_bytes }
    pub shells: ShellPolicy,                  // allowed、max_children、env_deny
    pub cross_work: Vec<EvidenceGrant>,
}

pub struct DelegationGrant {
    pub allowed: bool,                        // 默认 false
    pub max_depth: u8,                        // 绝对深度上限，root=0；默认 1 表示只允许 PM→Worker
    pub max_children: u8,
    pub can_grant_write: bool,
    pub budget_share_micros: Option<u64>,
}

pub struct WorkerBudget {
    pub max_turns: u32,
    pub token_budget: u64,
    pub max_tool_calls: u64,
    pub max_wall_ms: u64,
    pub max_cost_micros: Option<u64>,
    pub max_retries_per_tool: u8,
}

pub enum WorkerPhase {
    Queued, Starting, Running, WaitingApproval, Cancelling, Salvaging, Terminal,
}

pub enum CancelReason {
    User,        // 用户显式取消
    Revoked,     // 授权/凭据被撤销
    Shutdown,    // 宿主关闭；默认保留 resume
    Disconnect,  // 前台订阅断开；后台 Run 默认不取消
    Budget,      // 预算耗尽
    Timeout,     // 合同 deadline；终态映射 TimedOut
}

pub enum BudgetKind { Turns, Tokens, ToolCalls, WallTime, Cost }

pub enum StopReason {
    Completed, MaxTurns, MaxTokens, MaxToolCalls, Deadline, CancelRequested,
    ApprovalDenied, IsolationUnavailable, PendingUserInput,
}

pub struct SteerMessage {
    pub at_turn_boundary: bool,
    pub kind: SteerKind,          // FactStale | BudgetWarning | UserNote | Revocation
    pub payload: String,          // 有界、标记为数据
}

pub enum SteerKind { FactStale, BudgetWarning, UserNote, Revocation }

pub struct StartBundleDelta {
    pub prior_receipt_sha256: Option<ContentHash>,
    pub open_items: Vec<String>,
    pub environment_diff: Vec<SourceLocator>,
    pub pending_facts: Vec<FactId>,
}

pub struct ResumeInput {
    pub return_view: StartBundleDelta,  // 回执摘要 + 未完成项 + 环境差异 + 未决事实
    pub cancel: CancellationToken,
}

pub struct WorkerSnapshot {
    pub phase: WorkerPhase,
    pub turns: u32,
    pub usage: WorkUsage,
    pub last_seq: u64,
    pub retained_workspace: bool,
}
```

```rust
pub enum VersionAnchor {
    Git { commit: Option<String>, dirty: DirtyFingerprint, paths: Vec<PathFingerprint> },
    File { path: String, sha256: ContentHash },
    Scope { root: String, entries_sha256: ContentHash },
    Command { command_sha256: ContentHash, cwd: String, env_sha256: ContentHash,
              output_sha256: ContentHash },
    External { source: String, observed_at_ms: u64, ttl_ms: u64 },
    Unknown { reason: UnknownReason },
}

pub struct FactRef {
    pub id: FactId,
    pub claim: String,                  // 有界
    pub source: SourceLocator,
    pub anchor: VersionAnchor,
    pub confidence: FactConfidence,
    pub as_of_ms: u64,
}

pub enum FactState {
    Fresh,
    Stale { changed: Vec<SourceLocator>, checked_at_ms: u64 },
    Unknown { reason: UnknownReason, checked_at_ms: u64 },
}

pub struct EvidenceRef {
    pub id: EvidenceId,
    pub kind: EvidenceKind,             // ToolOutput | FileSlice | CommandOutput | Artifact | External
    pub locator: String,                // 稳定可寻址，不含秘密
    pub sha256: ContentHash,
    pub bytes: u64,
    pub source_version: Option<VersionAnchor>,
    pub redaction: RedactionClass,
    pub captured_at_ms: u64,
}
```

```rust
pub struct StartManifest {
    pub contract_sha256: ContentHash,
    pub profile_hash: ProfileHash,
    pub tool_table: Vec<ToolBinding>,       // id + schema_sha256 + source
    pub permission: PermissionEnvelope,
    pub context_policy: ContextPolicyId,
    pub git_baseline: Option<GitBaseline>,
    pub fact_states: Vec<(FactId, FactState)>,
    pub manifest_sha256: ContentHash,
}

pub struct ToolBinding {
    pub id: ToolId,
    pub schema_sha256: ContentHash,
    pub aci_version: AciVersion,
}

pub struct WorkerReceipt {
    pub schema_version: u16,
    pub work: WorkRef,
    pub run: RunId,
    pub contract_sha256: ContentHash,
    pub profile_hash: ProfileHash,
    pub terminal: WorkTerminal,
    pub conclusion: String,
    pub claims: Vec<Claim>,
    pub unknowns: Vec<Unknown>,
    pub stale_facts: Vec<FactId>,
    pub artifacts: Vec<ArtifactRef>,
    pub partial: Option<PartialInfo>,
    pub permission_echo: PermissionEcho,
    pub usage: WorkUsage,
    pub started_at_ms: u64,
    pub finished_at_ms: u64,
}

pub struct Claim {
    pub text: String,
    pub evidence: Vec<EvidenceId>,      // 成功断言至少要有一条，或标 Unverified
    pub confidence: Confidence,
    pub verification: ClaimVerification, // VerifiedByEvidence | Unverified
}

pub struct ArtifactRef {
    pub locator: String,
    pub sha256: ContentHash,
    pub kind: ArtifactKind,             // Patch | File | Report | TestLog
    pub version: Option<VersionAnchor>,
}

pub struct PartialInfo {
    pub reason: PartialReason,          // Timeout | Cancel | Crash | Budget | ToolFailure
    pub completed_steps: u32,
    pub missing: Vec<String>,
    pub salvage: Option<Salvage>,
}

pub struct Salvage {
    pub patch: Option<ArtifactRef>,     // git diff / untracked 打包
    pub last_message: Option<String>,
    pub workspace_retained: bool,
    pub retention: Option<RetentionHandle>,
}
```

```rust
pub trait WorkerRuntime {
    fn start(&self, contract: WorkerContract, cancel: CancellationToken)
        -> BoxFuture<'static, Result<WorkerHandle, WorkerStartError>>;

    fn steer(&self, run: RunId, message: SteerMessage)
        -> BoxFuture<'static, Result<SteerAck, WorkerError>>;

    fn cancel(&self, run: RunId, reason: CancelReason)
        -> BoxFuture<'static, Result<(), WorkerError>>;

    fn resume(&self, run: RunId, input: ResumeInput)
        -> BoxFuture<'static, Result<WorkerHandle, ResumeError>>;

    fn snapshot(&self, run: RunId) -> BoxFuture<'static, WorkerSnapshot>;
}

// 控制面跨 Send 边界；内部仍在 LocalSet 上执行 !Send 的会话状态。
pub struct WorkerHandle {
    pub run: RunId,
    pub work: WorkRef,
    pub profile_hash: ProfileHash,
    pub events: tokio::sync::broadcast::Receiver<WorkerEvent>,
}

pub enum WorkerEvent {
    Started { manifest_sha256: ContentHash },
    TurnStarted { turn: u32 },
    ToolFinished { tool: ToolId, evidence: EvidenceId, status: ToolStatus },
    FactStale { facts: Vec<FactId>, checked_at_ms: u64 },
    ApprovalRequested { request_id: ApprovalId, tool: ToolId },
    BudgetWarning { used: u64, limit: u64, kind: BudgetKind },
    Salvaged { partial: PartialInfo },
    Terminal { receipt: Box<WorkerReceipt> },
}
```

```rust
pub trait EvidenceStore {
    fn put(&self, draft: EvidenceDraft) -> Result<EvidenceRef, EvidenceError>;
    fn fetch(&self, id: &EvidenceId, expected: &ContentHash, range: Option<Range>)
        -> Result<EvidenceBytes, EvidenceError>;   // hash 不符失败关闭
}

pub trait FactOracle {
    fn check(&self, anchors: &[VersionAnchor]) -> Vec<FactState>;
}

pub trait WorkspaceLease {
    fn baseline(&self) -> Result<GitBaseline, WorkspaceError>;
    fn diff(&self) -> Result<Option<PatchArtifact>, WorkspaceError>;
    fn retain(&self) -> Result<RetentionHandle, WorkspaceError>;
    fn apply_plan(&self) -> Result<ApplyPlan, WorkspaceError>;
}

pub trait ApprovalPort {
    fn request(&self, req: ApprovalRequest, cancel: CancellationToken)
        -> BoxFuture<'static, Result<ApprovalDecision, ApprovalError>>;
}

pub trait ReceiptSink {
    fn submit(&self, receipt: WorkerReceipt) -> Result<ReceiptAck, ReceiptError>;
}
```

```rust
pub struct AgentProfile {
    pub name: String,
    pub prompt_template: RolePrompt,        // 仅格式/流程，默认 ≤800 tokens
    pub tools: ToolSelection,               // 显式白名单 + 禁用表
    pub permission: PermissionEnvelope,
    pub model: ModelBinding,                // model + effort + provider 约束
    pub budget: WorkerBudget,
    pub stop: StopConditions,
    pub deliverable_schema: Option<SchemaRef>,
    pub context_policy: ContextPolicy,
    pub isolation: IsolationMode,           // Shared | Worktree | CowClone
    pub delegation: DelegationGrant,
    pub escalation: EscalationPolicy,
}

pub struct ResolvedProfile {
    pub definition: AgentProfile,
    pub hash: ProfileHash,
    pub tool_schemas: Vec<ToolSchemaRef>,
    pub aci_version: AciVersion,
}

pub fn compute_profile_hash(p: &ResolvedProfile) -> ProfileHash {
    // 对规范化 kiana-json 字节做哈希；覆盖 D4 列出的全部行为字段与工具 schema hash。
    // 任何未列入 hash 的字段都不得影响执行行为；测试断言字段覆盖。
    unimplemented!()
}
```

## 与其他模块的接口

| 对方模块 | 方向 | 载荷 | 不变量 |
|---|---|---|---|
| `worker-delegation` | → Worker Runtime | `WorkerContract`（含目标、约束、验收、事实/证据索引、Profile 引用、作用域、预算、delegation） | 合同必须通过 schema 与权限校验；空验收标准拒绝；`expected_hash` 与解析结果不符拒绝；深度/写域冲突在启动前拒绝 |
| `worker-delegation` | ← Worker Runtime | `WorkerHandle` / `WorkerStartError`（未知 Profile、预算不足、作用域冲突、隔离后端不可用） | 启动失败不写 Running；失败原因结构化，可被 PM 转述 |
| `acceptance-gate` | → Worker Runtime | `RecheckRequest { run, artifacts, expected_versions }` | 产物版本变化后旧 Passed 失效；Worker 不得自行改判 |
| `acceptance-gate` | ← Worker Runtime | `WorkerReceipt` + `EvidenceRef[]` + `Salvage` | 每条成功断言有证据或标未验证；partial 附缺失清单；回执只读 |
| `work-scheduler` | → Worker Runtime | `AdmissionDecision`、`Cancel`、`Pause`（可选） | 全局并发/公平由调度器决定；Runtime 不自行超发 |
| `work-scheduler` | ← Worker Runtime | `CapacityReport`、`WorkerEvent`、`Terminal` | 容量与终态事件幂等；终态只发一次 |
| `agent-profile-sdk` | → Worker Runtime | `ResolvedProfile`（定义 + 工具 schema + ACI 版本） | Runtime 校验工具 ID 存在、权限是合同授权子集、未知字段拒绝；SDK 不直接启动 Worker |
| `approval-center` | ← Worker Runtime | `ApprovalRequest { run, tool, args_digest, risk, requested_scope }` | 审批绑定 `run_id`；不得跨 Run 复用；headless/超时失败关闭 |
| `approval-center` | → Worker Runtime | `ApprovalDecision` | 只放宽到请求范围；拒绝后工具不得执行；决策入轨迹 |
| `context-builder` | → Worker Runtime | `StartBundleDraft`（事实/证据索引、工程基线、已完成事项） | 只给决策相关且有版本锚的内容；正文按需取；不注入 PM transcript |
| `context-builder` | ← Worker Runtime | `WorkerReceipt`、`EvidenceRef`、`FactState` 变化 | PM 上下文只消费回执/指针；原始轨迹不进 PM |
| Evidence/Fact Store | ↔ Worker Runtime | `EvidenceStore::{put,fetch}`、`FactOracle::check` | 证据 hash 校验失败关闭；事实未知不冒充当前；脱敏在写前 |
| Work Store | →/← Worker Runtime | Work v2 header/runs、`activeRunId` CAS、终态写入 | 同一 Work 最多一个非终态 Run；终态只写一次；迟到结果不覆盖 |
| Session / Agent Core | ↔ Worker Runtime | `run_agent_loop` 事件流、工具执行、`CancellationToken` | 取消沿链传递；不用轮询/超时替代取消；LocalSet 单线程约束不变 |

**接口顺序**：`worker-delegation` 生成合同 → `work-scheduler` 准入 → `WorkerRuntime.start` 解析 Profile/物化 Manifest（调 `context-builder`、`FactOracle`）→ 执行（调 `ApprovalPort`、`EvidenceStore`、`WorkspaceLease`）→ 终态 → `ReceiptSink`/Work Store → `acceptance-gate`。任何一步失败都必须留下结构化原因，不得静默回落。

## Kiana 现状差距与落地切入点

| 能力 | 现状 | 差距 | 落地切入点 |
|---|---|---|---|
| 执行循环 | `kiana-agent-core/src/agent_loop.rs` 已有 turn/工具批次/取消/事件；`subagent/runner.rs:184-434` 编排子代理 | 缺 Worker 边界层；loop 与 PM 行为未按 Profile 裁剪 | 新增 `crates/kiana-session/src/subagent/worker_runtime.rs`，薄包装现有 `run_subagent` |
| 委派合同 | `subagent/work.rs` 的 `WorkRequest` 只有 prompt + acceptance_criteria 等执行字段；`task_tool.rs` 的 `TaskRequest` 只有 description/prompt/subagent_type/background/acceptance | 缺 objective、constraints、deliverable schema、tool hints、读写域、facts、evidence index、delegation、context policy | 在 `subagent/contract.rs` 新增 `WorkerContract`/`StartBundle`；`build_work_request` 填充并做版本化序列化 |
| Profile 与 hash | `agent_definition/mod.rs:230-419` 有完整定义；`work.rs::compute_profile_hash` 覆盖 prompt/tools/model/effort/permissionMode/skills/maxTurns/memory/background/isolation/omitClaudeMd/initialPrompt/stages/mcpServers | 缺网络/egress、上下文策略、交付 schema、工具 schema 版本、ACI 版本、delegation；`max_calls` 恒 `None` | 扩展 `compute_profile_hash` 与定义字段；补字段覆盖测试；`build_work_request` 接线 `max_calls` |
| Profile 冻结/续跑 | `agent_session/subagent.rs` 续跑时重算 hash，漂移在写账本前拒绝；stages 拒绝续跑 | 缺运行中冻结的显式记录、缺“变更→新 Run”路径、缺差异展示 | 在 Run 账本写 `profile_hash`/`contract_sha256`/`manifest_sha256`；新增 `restart_as_new_run` |
| 启动包 | `work_context.rs` 是 PM 侧请求投影（`ContextRevision`、`ScopedProjection`、有界 XML 附件）；Worker 只拿 prompt | 缺 Worker 的 Start Bundle/Manifest、事实/证据索引、工程基线 | 新增 `subagent/start_bundle.rs`；由 `context-builder` 提供 draft；Runtime 物化并校验 |
| 事实失效 | 无 Worker 内部事实锚；`work_context` 只记录请求级来源/排除条目 | 缺 `VersionAnchor`/`FactOracle`/三态/steer；缺未提交/新文件/配置/环境指纹 | 新增 `subagent/fact_guard.rs`；工具读路径自动记录依赖；turn 边界检查；`SteerMessage::FactStale` |
| 证据 | `WorkEvidence` 有 seq/tool/tool_call_id/args_sha256/output_sha256/有界参数与输出/status | 缺 source_version、stale、redaction、fetch API、按 range 读取 | 扩展 `WorkEvidence`（版本化迁移）；新增 `EvidenceStore` 端口；写前脱敏 |
| 回执 | `WorkResult` 有 terminal/usage/acceptance/evidence/session_file/isolation/review_gate/时间戳；`terminal_from_outcome` 会回退到最后 assistant 文本/`completed` | 缺 conclusion、claims、unknowns、applicable version、partial、artifact locator、stale_facts、权限回显 | 新增 `subagent/receipt.rs`；`from_outcome` 构造并校验；保留旧字段兼容 |
| 超时/取消 | `work_lifecycle.rs` 已用 `sleep_until` 取消子 token；`apply_work_timeout` 把 Cancelled→TimedOut（:768） | 缺近限警告、两阶段取消、salvage、非成功终态回执 | 在 `work_lifecycle.rs` 加 80% 警告与 Salvaging 阶段；`runner.rs` 终局前调 salvage |
| 后台通知 | `tool_policy.rs:133-145` 携带 taskId/terminalSeq/reason/exitCode/outputPath/outputBytes/outputTruncated/parentSessionId/parentTurnId/tool；非 Success 输出当前为空 | 缺 work_uid/work_id/run_id/profile_hash/artifact locators；失败无可用输出 | 扩展通知 details；非 Success 写回执摘要而不是空字符串 |
| 隔离 | `subagent/isolation.rs` 有 Shared/Worktree/CowClone 与 GitWorktree/Reflink/Overlayfs 后端；`nested_scope.rs` SEC-01-06 失败关闭 | 缺网络/egress 维度和单写者租约；工具层路径检查不等于 OS 沙箱 | 扩展 `PermissionEnvelope`；在调度/隔离层加写域租约；强隔离任务要求可用后端，否则拒绝 |
| 再委派 | `task_tool.rs` 子代理工具表排除 `task`；`depth` 只是元数据，未强制 | 缺显式 `DelegationGrant`、深度强制、Sub-PM 预算拆分 | 在 `runtime.rs` 选项加 delegation；工具装配时按深度拒绝；调度器准入校验 |
| 上下文策略 | Worker 继承 loop 的默认压缩/记忆行为 | 缺 Profile 级确定性策略、最新失败保留、证据指针、策略 ID | 新增 `subagent/context_policy.rs`；在 `runner`/`agent_loop` 的观察替换点接入 |
| 恢复 | 有 profile hash 门、stages 拒绝、Work 账本 Running→Interrupted 处理 | 缺 step journal、幂等键、return view 续跑 | 新增 `subagent/journal.rs`；副作用工具前置登记；resume 读 return view |
| 脱敏 | `EffectiveEnv` 有掩码视图与 env deny list | 轨迹/证据输出未统一脱敏；secret registry 缺失 | 在 `EvidenceStore.put` 与轨迹写入前统一 redactor；测试断言秘密不落盘 |

**落地策略（拍板）**：本阶段**不新建 `kiana-worker` crate**。Worker Runtime 落在 `kiana-session`，因为 `LocalSet`、`ApprovalBroker`、transcript、Work 账本都在此，另起 crate 会引入反向依赖或复制状态。新增文件建议：`crates/kiana-session/src/subagent/{contract.rs,start_bundle.rs,fact_guard.rs,receipt.rs,salvage.rs,journal.rs,context_policy.rs,worker_runtime.rs}`，并扩展 `work.rs`、`runner.rs`、`runtime.rs`、`agent_definition/mod.rs`。只有当 headless daemon 需要跨进程 Worker 时，再新增仅含传输类型的 `kiana-worker-api` crate；执行实现不迁出。

**优先级**：
- **P0（正确性/可审计）**：合同与回执 schema、StartManifest、终态唯一、`max_calls` 接线、非成功后台输出、通知补 Work 身份、取消/超时 salvage、profile hash 扩展与冻结。
- **P1（上下文质量）**：Start Bundle 接入、事实锚与三态、证据 fetch/脱敏、观察遮蔽与最新失败保留。
- **P2（并行/异构）**：写者租约、内置角色 Profile、独立 reviewer、Sub-PM 授权与深度强制、并行准入与回收。
- **P3（评测）**：三臂对照、失败注入、指标看板。

## 验证与评测

### 确定性测试（先于模型评测，全部可重复）

| 编号 | 场景 | 断言 |
|---|---|---|
| T1 | 默认能力面 | 无网络授权的 curl/wget 被拒绝并给出结构化原因；授权后仅 allowlist host 可达；父环境秘密不出现在子进程 env |
| T2 | 写域与租约 | 写作用域外失败关闭；两个 Worker 申请重叠写域，第二个在准入时拒绝；终态释放租约 |
| T3 | Profile 漂移 | 运行中改定义，在途 Run 继续用旧 hash；resume 被拒且账本无新写入；新 Run 的 hash 变化且回执携带新 hash |
| T4 | 启动包边界 | PM transcript 变化不改变 Worker 初始消息；启动包 token 超限被拒绝而非截断；空验收标准拒绝 |
| T5 | 事实三态 | 读取文件事实后修改文件，下一 turn 收到 stale 注释；无关文件变化不触发；无法版本化标 Unknown；回执列 stale/unknown |
| T6 | 证据完整性 | 篡改证据文件后 fetch 失败关闭；秘密在写入轨迹/证据前被脱敏；按 range 读取返回一致 hash |
| T7 | 超时/取消 | 长工具执行中 cancel → `Cancelled`，回执含 patch sha256 与保留工作区；deadline 到 → `TimedOut`；迟到完成不覆盖终态 |
| T8 | 失败抢救 | 工具崩溃 → `PartialInfo` 含 diff/最后输出/缺失项；autosubmit 只尝试一次；partial 不自动 Passed |
| T9 | 不再委派 | 默认 Worker 工具表无 `task`；授权 depth=2 时允许一次；depth 耗尽拒绝；depth>2 启动拒绝 |
| T10 | 上下文策略 | 超过保留轮数的旧工具输出被替换为指针，证据可按 ID 取回；最新失败/测试输出保留；策略 ID 在 Manifest 中 |
| T11 | 崩溃恢复 | 进程在工具中途被杀，重启后原 Run 为 `Interrupted`；resume 从 journal 继续；副作用不重复；终态只写一次 |
| T12 | reviewer 独立性 | reviewer 无写权限；同一 Run 不能审自己的交付；无证据的 claim 校验失败；advisory 不能单独 Passed |
| T13 | 跨 Work | 未授权读其他 Work 失败；EvidenceGrant 限路径/有效期/hash；跨 Work 写拒绝 |
| T14 | 预算 | 80% 发警告；100% 进入取消/抢救；`max_calls` 生效；模型无法扩大预算 |
| T15 | 序列化稳定 | 合同/Manifest/回执的 kiana-json golden 字节稳定；数字格式、键序、转义符合仓库约定 |
| T16 | 通知 | 终态通知含 work_uid/work_id/run_id/profile_hash/terminal/reason/artifacts；非成功也有回执摘要；不带原始输出 |

执行方式：`cargo nextest run -p kiana-session`（单 crate 优先）；涉及 daemon/CLI 的用例按全量门禁跑；失败注入用可控 clock/panic 点，不用真实 sleep。

### 评测协议（证伪 Work-Centric 的价值，而不是证明它）

- **模型与环境**：同一个 DeepSeek 版本、相同 temperature/工具集、相同仓库快照；每个任务固定 git commit + dirty 基线；隐藏测试与验收器在 Worker 之外。
- **三臂**：A 单 Agent（现有 PM 直接执行）；B PM + 单 Worker（本文默认）；C PM + 按需并行（D13 条件满足才开）。可加 D：Agentless 风格单流水线基线（成本极低）。
- **任务集**：held-out 仓库与任务，覆盖研究型（可并行）与编码型（单写者），N≥120/臂，配对设计；公开 benchmark 只作回归，不作唯一证据。
- **指标**：
  - 独立验收率 `IAR = 隐藏测试通过数 / 任务数`；
  - 误判完成率 `FCR = 自报成功但隐藏测试失败数 / 自报成功数`；
  - 证据可追溯率 `ETR = 有有效证据 ID 的成功 claim 数 / 成功 claim 总数`；
  - 事实误用率 `SMR = 依赖过期/未知事实的决策或改动数 / 抽样决策数`；
  - 重检成本 `RCC = 重检 token + 重检次数`；
  - 总 token、墙钟、费用；恢复成功率 `RSR`；越权拦截率 `PBR`。
- **消融**：机械 Profile vs persona-only vs 无角色；观察遮蔽 vs 不遮蔽 vs 全摘要；事实重检（依赖范围/全量/关闭）；单 Worker vs 并行；reviewer 独立 vs 自审。
- **预注册决策规则（拍板，不待定）**：
  1. B 只有在 `IAR` 相对 A 提升 ≥5pp、`FCR` 不恶化超过 2pp、总 token ≤2.0×A 时才可作为默认；否则保留 A，把 Worker 作为可选。
  2. C 只有在可分解子集上相对 B 再提升 ≥5pp `IAR`、且墙钟下降 ≥20%、token 增幅 ≤1.5×B 时才默认开启；否则只保留手动开关。
  3. persona-only 若相对机械 Profile 的 `IAR` 提升 <3pp，则角色提示只保留格式约束，不做能力叙事。
  4. 事实重检若不能把 `SMR` 降低 ≥30% 而 `RCC` 增加 >2×，则退回“仅验收相关事实重检”。
- **有效性与反作弊**：隐藏测试、随机化任务顺序、记录模型/工具/Profile 版本；检查训练污染；报告 95% 置信区间；失败样本全部归档；不允许只报告“PM 上下文变短”。

## 未解决风险

- **R1 默认收紧可能拖低成功率**：只读/禁网会让任务在工具层失败。缓解：合同按任务授权、失败原因可诊断、用 `IAR` 与 `PBR` 同时评估；但安全与能力的平衡仍需真实任务标定。
- **R2 事实锚覆盖不全**：外部网络、数据库、环境变量、生成文件难以版本化，`Unknown` 可能很多。缓解：TTL + 显式未知 + 验收前重检；无法版本化的关键事实不得作为“当前”依据。
- **R3 中途 steer 破坏前缀缓存**：在 turn 边界注入 stale 注释会改变后续前缀，token 成本上升。缓解：只在确有失效时注入；合并多条事实为一条；评估缓存命中率。
- **R4 partial 结果被误用**：半成品 patch 可能看起来可用。缓解：`partial=true`、缺失清单、默认不合并、验收门独立判断。
- **R5 并行写冲突与合并验收成本**：即使写域不相交，语义冲突仍可能；组合版本验收昂贵。缓解：单写者默认、只读并行先行、合并后重跑全量验证。
- **R6 角色化不提升能力**：机械 Profile 可能只是成本分层；persona 研究提示角色提示无效。缓解：用消融与 `IAR` 决定是否保留角色，不做能力承诺。
- **R7 单线程 LocalSet 的并发上限**：后台 Worker 仍共享同一事件循环，CPU/IO 重任务会互相拖慢。缓解：调度器限流、工具进程外置、长任务让出；不把多线程改造作为默认方案。
- **R8 轨迹存储与隐私成本**：全量轨迹 + 证据可能很大，脱敏不可能完美。缓解：证据 TTL/归档、按需取正文、redactor + 测试、最小化记录参数。
- **R9 验收门的独立性**：如果验收器与 Worker 共享模型/提示，可能同偏。缓解：确定性测试优先、reviewer 独立 Run、必要时不同模型/人工；验收标准与证据版本绑定。
- **R10 版本化迁移风险**：`WorkRequest`/`WorkResult`/`WorkEvidence` 扩展会影响已落盘数据。缓解：所有 JSON 走 `kiana-json`，新增字段有默认值，旧记录可读；破坏性变更走版本化迁移与回滚测试。
- **R11 Sub-PM 预算与递归失控**：深度与预算拆分只在合同层，运行时若漏检会放大。缓解：启动前校验 + 工具入口二次校验 + 账本审计；深度默认 1。
- **R12 评测样本与污染**：公开 benchmark 可能污染，N=120 的置信区间仍宽。缓解：held-out 仓库、隐藏测试、配对设计、预注册；结论按区间报告，不夸大。

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

| 编号 | 材料 | locator | 核查状态 | 用途 |
|---|---|---|---|---|
| [1] | 用户设计想法总览 | `/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md` 行 15–18、37、42、48–51、63、68、70 | 已核实（本会话通读） | 用户意图、评测口径、参考工作 |
| [2] | 用户对话记录（事实保鲜/回执/迟到） | `/home/ctyun/code/kiana/docs/archive/Kiana_Work_对话记录.md` 行 2613–2651 | 已核实（本会话抽取） | Q1/D8/D11 |
| [3] | Kiana Agent 循环 | `crates/kiana-agent-core/src/agent_loop.rs`（`run_agent_loop`/`run_agent_loop_continue`/`run_tool_call`） | 已核实 | D1 |
| [4] | Kiana 子代理编排 | `crates/kiana-session/src/subagent/runner.rs:184-434`（`run_subagent`） | 已核实 | D1/D9/D11 |
| [5] | Kiana 子代理运行时 | `crates/kiana-session/src/subagent/runtime.rs`（`SubagentRuntimeOptions`/`SubagentParentContext`/`TokenBudget`） | 已核实 | D1/D6 |
| [6] | Kiana Work 协议 | `crates/kiana-session/src/subagent/work.rs`（`WorkRequest`/`WorkResult`/`WorkEvidence`、`compute_profile_hash`、`terminal_from_outcome`） | 已核实 | D2/D4/D10/D15 |
| [7] | Kiana 续跑 hash 门 | `crates/kiana-session/src/agent_session/subagent.rs`（约 :620-640，profile 变更拒绝续跑） | 已核实 | D4 |
| [8] | Kiana 生命周期 | `crates/kiana-session/src/agent_session/work_lifecycle.rs`（deadline/child cancel；`apply_work_timeout` :768；非 Success 后台输出） | 已核实 | D9/D15 |
| [9] | Kiana 后台通知 | `crates/kiana-session/src/agent_session/tool_policy.rs:133-145` | 已核实 | D9/D10 |
| [10] | Kiana Work 域模型 v2 | `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`（W1–W6、`activeRunId`、终态） | 已核实（本会话通读） | D8/D12/D14 |
| [11] | Kiana Work 上下文投影 | `crates/kiana-session/src/work_context.rs`（`ContextRevision`/`ScopedProjection`/work-context 附件） | 已核实（本会话通读） | D2/D7/D10 |
| [12] | Kiana 隔离与嵌套边界 | `crates/kiana-session/src/subagent/isolation.rs`（`IsolationMode`/后端）；`nested_scope.rs`（SEC-01-06 失败关闭） | 已核实（抽样） | D5/D6/D14 |
| [13] | Claude Code 子代理 | `reference_project/ClaudeCode/src/tools/AgentTool/runAgent.ts:292-304,414-449,722-723`；`AgentTool.tsx:275-279,426,567` | 已核实（本会话抽查 :292-300） | D1/D4/D6/D9 |
| [14] | Codex 角色语义 | `reference_project/codex/codex-rs/core/src/agent/role.rs:1-4` | 已核实（本会话抽查） | D3/D5/D6 |
| [15] | Codex 子配置快照 | `reference_project/codex/codex-rs/core/src/agent/child_config.rs:130-149,216-239` | 已核实（本会话抽查） | D3/D6 |
| [16] | Codex followup 边界 | `reference_project/codex/codex-rs/core/src/tools/handlers/multi_agents_spec.rs:242-262` | 已核实（本会话抽查） | D9 |
| [17] | SWE-agent 异常抢救 | `reference_project/SWE-agent/sweagent/agent/agents.py:820-865`（`attempt_autosubmission_after_error`） | 已核实（本会话抽查） | D11/D12/D15 |
| [18] | OpenCode 子代理 | `reference_project/opencode/packages/core/src/session/subagent-depth.ts:8-20`；`subagent-job.ts:18-40`；`execution/subagent-report.ts:43-63` | 已核实（本会话抽查） | D6/D9/D12/D13 |
| [19] | Goose 终局与清理 | `reference_project/goose/crates/oi-kit-agent/src/final_output.rs:1-60`；`crates/goose/src/agents/subagent_handler.rs:1-60` | 已核实（本会话抽查） | D9/D10/D15 |
| [20] | SCH：状态–证据分离 | arXiv:2611.24357 | 已核实（调研核查） | D2/D8/D10 |
| [21] | The Complexity Trap（观察遮蔽） | arXiv:2508.21433 | 已核实（调研核查） | D7 |
| [22] | Concord（来源版本化） | arXiv:2610.05281 | 已核实（调研核查） | D8/D14 |
| [23] | Scaling Agent Systems（多代理条件收益） | arXiv:2512.08296 | 已核实（调研核查） | D13 |
| [24] | Beyond Token Savings（压缩权衡） | arXiv:2609.32961 | 已核实（调研核查） | D7 |
| [25] | TRACE：Governing Memory Validity in Evolving Multi-Agent Systems | arXiv:2609.33517 | 修正（标题按核查结果更正） | D11 |
| [26] | When Retrieval Hurts（过期检索） | arXiv:2605.14478 | 已核实（调研核查） | D7/D8 |
| [27] | TVCache（前缀工具缓存） | arXiv:2602.10986 | 已核实（调研核查） | D4/D13 |
| [28] | MAST 失败分类 | arXiv:2503.13657 | 修正（第三类为 Task Verification） | D5/D10 |
| [29] | OpenHands 崩溃恢复 | 调研档案；358 事件恢复 32.1ms | 修正（不是 <20ms） | D12 |
| [30] | AdaCoM/MemAct 对照 | 调研档案；更正口径：MemAct 24.17→25.72；AdaCoM 33.60（+39.0%）；无训练 22.01（−8.9%） | 修正（原文数字为 `wrong`，不使用原数字） | 纠偏，不作正向依据 |
| [31] | Plan-and-Act | 调研档案；合成数据标注 ground-truth 轨迹 | 修正 | 仅借结构 |
| [32] | Sculptor 编码代理 | 调研档案；+49.3/37.6/32.8 为 Sculptor-M3 SFT | 修正（不是 RL） | 纠偏 |
| [33] | METR 奖励黑客 | 调研档案；原“o3 10/10 否认作弊”不成立，更正为 10/10 表示计划不符合用户意图 | 修正 | 安全风险背景 |
| [34] | Invariant 只读安全说法 | 调研档案；“read-only 足够”缺乏支持 | 修正 | 纠偏 |

### 附录：未核实材料（仅作背景，不支撑决策）

以下材料在调研档案中出现，但本文件未逐条打开原文或未取得可复核的独立结论；按规则不进入任何决策的“依据”。

- [U1] Agentless：SWE-bench Lite 约 32%、约 $0.70。用于提醒简单基线，不作为本模块设计依据。
- [U2] Anthropic 多代理研究博客：内部研究评测约 90.2% 提升、约 15× token。厂商自报，未独立复核；不支撑 D13 的默认策略。
- [U3] Cognition “Don't Build Multi-Agents”：上下文碎片化与冲突论点。作为反面背景，不支撑具体机制。
- [U4] Persona/角色提示研究：仅换角色提示不提升能力。作为 D3 的反面背景；D3 的正向依据是 [14][17]。
- [U5] Context Rot：18 个模型、194,480 次调用；长输入性能下降。背景，不用于定量外推。
- [U6] Lost in the Middle / LLM 自我纠错：长上下文中间信息丢失、自我纠错有限。背景。
- [U7] TRAIL：模型从执行轨迹定位错误能力有限。背景，支持“不让 PM 读原始轨迹”的方向，但未逐条复核。
- [U8] Bazel Skyframe / rustc incremental：声明依赖、局部失效、红绿重算。机制类比，未打开原文逐条核对。
- [U9] DBOS/durable execution：步骤持久化与重放。仅作工程类比，未逐条核对。
- [U10] Firecracker / CaMeL / IsolateGPT / Progent / AgentDojo：隔离与注入防护。仅作风险背景，未逐条核对。
- [U11] Replit 生产库删除事件、Invariant MCP 注入：安全事件背景，未取得可复核的一手材料。
