# Work 与个人 PM 生命周期

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 当前 Work 数据模型、个人 PM、执行委派、运行、工作流、审批、证据、验收、持久化和用户入口 |
| 负责维护者 | Work 领域由 `kiana-session` 维护者负责。启动、合一终端与工作台由 `kiana-coding-agent` 维护者负责。Work 角色提示由 `kiana-resources` 维护者负责。跨模块行为由集成负责人核对 |
| 最后核对 | 2026-12-29，核对默认终端、个人工作台、项目命令、账号 PM 和只读派工回执说明。验证范围见下文 |
| 权威性 | 以当前 Rust 类型、Reducer、会话适配器与 UI 桥接为实现依据。下文分别说明可用操作、已有数据和后续目标 |

本页是 Work 和 PM 生命周期的工程入口。产品模式边界见[产品模式与边界](02-product-modes.md)，数据格式与记忆见[数据、会话与记忆](08-data-and-memory.md)，终端显示入口见[Kiana 终端界面](09-terminal-ui.md)，授权模型见[安全与协议边界](07-safety-and-protocol.md)。

## 状态口径

| 状态 | 含义 |
| --- | --- |
| 已实现 | 当前源码中有可追踪的实现路径 |
| 部分实现 | 部分入口可以使用，仍需切换到项目或其他客户端才能完成其余步骤 |
| 后续目标 | 记录仍缺的具体操作和最近一次核对日期 |
| 未验证 | 本次验证未覆盖的环境或操作 |

从默认终端的 Work 标签进入个人工作台，先看跨项目的工单、审批和回执。要核对某个项目的 Work、每次 Run 或检查证据，需要进入对应项目。工单号用于派工和追踪，Work ID 代表项目中的工作，Run ID 标识一次运行。

跨项目路径由 [Personal PM 工作台](15-personal-pm-and-work-architecture.md) 发起。派工编号用于联系两端。接单前没有 Work 或 Run，接单后的权威记录仍在项目。工作台只读取有限回执，不能用另一项目的编号做本地验收。

Personal PM 的任务路由已经有一条确定性观测路径。`task_tool::engagement` 根据当前
模式、已有 Work、Sub-PM、后台执行、验收条件数量、目标长度和持续性信号生成
`recommendation`。PM 委派会把 `kiana.work.engagement_route` 的 `planned` 事件写入当前
会话的 Work 控制日志。复杂 Work 在合约绑定阶段会实际启动一次无工具、预算受限的
Project PM 当前阶段规划，规划回执通过后才启动原 Worker。路由事件仍保留“待交接”状态，
Project PM 规划完成后追加 project_pm_planned 事件，避免把建议误报成已执行。

本机终端和网页派工卡分别显示本次派工上限、工单总额和接单会话的共享限制。工单按目标和检查分配一份或四份 `workEngagement.projectPmBudget`，每份对应 10 轮。本次直派助手可用工单初始额度。走项目 PM 时，规划和执行共享一份额度，助手可用的量要扣掉规划消耗。会话或助手自身的限制可能使任务更早停止。修改卡片后按实际任务书重新计算，执行中追加要求不增加预算。（#1137，最后核对 2026-12-30）

助手先用到本次独立 token 上限时，终端工单首行和 `kiana work take` 的错误提示会列出停止时已开始的模型轮次、计入上限的用量和本次额度。独立额度按输入、输出、缓存读写之和计算，单轮用量可能超过剩余额度。技术细节中的助手总用量还包括供应商另报的额外 token。工具记录另计。旧回执或会话共享上限缺少独立证据时只报已知的停止原因。原有验收、禁止事项和文件改动记录保留。按 R 会从原目标重新派工，不能给原执行追加额度。（#1137，最后核对 2026-12-31）

子助手有独立 token 上限时，在剩余量不超过此前每轮平均用量的两倍时提示尽快收尾。Work 派工约定了 `tests_passed:` 时，提醒助手在有余量写结论的前提下优先执行最后一次修改后尚未运行且已授权的约定检查，不重复已执行的检查，并说明未验证事项。提醒不增加预算，也不保证有足够 token 完成结论。（#1137，最后核对 2026-12-31）

后台助手在启动前、排队时或运行中收到取消信号后，先把取消结果写入工单，再通知父会话。排队中的助手不用等运行名额。取消同时撤销受管模型请求许可，收尾期间不能再发起请求。

启动恢复按所属会话、任务、工单和运行编号核对旧取消记录。匹配的未完成运行补记取消，保留已有终态和需要人工对账的记录。若旧版在建立工单前就取消，后台任务记录会保留取消结果，恢复诊断列出任务、工单和运行编号，便于核对。恢复过程不根据任务摘要新建工单或占用编号。（#1177，最后核对 2026-12-30）

Project PM 回执使用 kiana.work.project-pm.v1，包含 owner、Work UID、稳定
projectPmId、leadSessionId、workerSessionId、revision、phase 和 milestones。Worker
结束后会追加同一项目的 worker_result 回执，带 Run、终态和 workerSucceeded。后台路径会先追加
worker_started 回执，终态由后台通知和 Work 账本提供，不能把 queued 当成成功。下一次同一
Work 的“继续项目”只在上一次成功回执存在时进入下一阶段。失败、取消、未验证或中断都停留在
当前阶段。Home 只投影当前 owner 对应 Work 的最新阶段摘要，不读取其他项目的完整 transcript。
实现位于 subagent/task_tool/sub_pm.rs、subagent/task_tool/delegation/contract.rs、
subagent/task_tool/delegation/outcome.rs、work_context/home.rs 和
agent_session/work_control.rs。

## 产品角色和边界

### 已实现的角色分工

| 角色 | 当前职责 | 关键约束 |
| --- | --- | --- |
| Agent | 直接接受用户指令并使用会话授权的工具，也可发起 Fleet 或非 Work 工作流 | 用户控制任务范围和执行请求 |
| Master PM | Work 应用中的个人 PM，回答问题、梳理目标、有限查证、派工、跟进阻塞与交付 | 不拥有 shell、普通读写工具或生产代码写权限。直接 Fleet 派工会被拒绝，需使用 Work 包或受治理工作流 |
| Worker | 接收绑定到 Work 的任务包并在其权限、预算和目录范围内执行 | 执行权限仍经过工具策略、沙箱和可用的人工审批 |
| Sub-PM | 可选的单次包负责人，给一个预先选定的 Worker 拟定里程碑 | 一次无工具模型调用，不能自行选择其他 Worker、改预算或改验收条件，也不能继续委派 |
| 独立验收路径 | Host 根据冻结目标、Run 证据和工作区状态核验提交 | PM 或 Worker 的文字自述不能单独产生 Accepted |

PM 的固定提示在 [templates.rs](../../crates/kiana-resources/src/system_prompt/templates.rs)，角色与工具公布约束在 [pm_tools.rs](../../crates/kiana-session/src/agent_session/pm_tools.rs)。Work 的产品边界和仍待交付的 Work 首页目标见 [AGENT_AND_WORK.md](product/agent-and-work-contract.md)。

### PM Home 与 Work 对话

**已实现**。`WorkEngine::open_pm_home` 写入带 `pmHome` 与 `isolatedChat` 的会话控制标记。`AgentSession` 按 Agent、PM Home 或 Work UID 投影可见对话，焦点标记不会自行创建、取消或重新归属一个 Run。

这些范围由同一会话管理器中的历史与标记投影而来。个人工作台提供管家首页、团队任务、流程步骤、产物和项目工单核对。项目 Work 会话通过 `/work` 命令读取账本。工作台上的团队任务与项目 Work 记录有独立的编号和状态。

相关实现见 [work_engine.rs](../../crates/kiana-session/src/work_engine.rs)、[session_admin.rs](../../crates/kiana-session/src/agent_session/session_admin.rs) 和 [feed.rs](../../crates/kiana-coding-agent/src/agent_tui/feed.rs)。

### 独立工作台的执行边界

项目的长期约定保存在[章程](../../crates/kiana-session/src/personal_home/portfolio/charter.rs)。版本随委派冻结到接收项目的 Work 合约。章程变更时，旧委派以及依赖它的工作按建立顺序标记为过期。历史验收仍然可读。已过期的派工不能继续认领、放行下游或通过对账继承另一份交付。

章程里的 `--must-not protect-tests:v1` 让项目在首次运行前记录测试文件的路径和内容摘要，包含开工前已有的本地修改。验收时，新增、删除、改动测试文件都会被拒绝，原项目的验收理由中列出第一个差异。只比较最终状态。范围包括 test、tests 等测试目录和 test_、.test.、.spec. 等常见测试文件名，跳过 Git 元数据和 Python 测试缓存。没有识别到测试文件、遇到链接、超过一万条目录项、单文件超过 1 MiB 或超过 16 个受保护文件时，保持待核对。

**在做**（#1136，最后核对 2026-12-29）：派工卡展示当前 Work 的接单会话模型，开始时传递并核对渠道与模型；模型变化时重新核对。项目的委派配置仍可能为执行助手选择其他模型，此时不能将接单会话模型视为最终执行模型。

交互式工作台的 `dispatch_project` 先生成[派工卡](user/agent-and-work.md#在项目中登记并接单)。普通本机卡的“开始”确认当前工单和已显示的权限、预算。主机在项目组合锁内写入工单并计算预期 `review_key`，再用 `review_batch` 复核，在项目目录后台执行 `kiana work take <ID> --pm-expect <review_key>`。有前置工单时首次只入队，上游通过后在“进行中”另行确认。使用个人事实或指定远程设备时只允许原有的核对草稿流程。

普通本机派工卡从完整、已脱敏的用户原话中识别以“不要”“别”“禁止”等开头的要求，在卡上单列。明确的“不要改测试文件”会启用上面的测试文件组保护，其他识别出的文字禁令需要人工核对。识别只覆盖常见句式，请在开始前核对卡片。管家补充的普通排除项脱敏后只提示助手，原项目章程、显式文件保护仍参与验收。保护路径需要脱敏时请改用不含敏感信息的路径。排队时可追加禁止事项，开工后不能改写已冻结的禁止事项。没有完整原话的派工和旧工单沿用原有全部排除项。

同一次执行正常结束、检查明细完整且全部通过，文件保护核对无异常、仍有文字禁止事项需人工核对时，详情列出需你核对的事项。对照表把本次检查通过和项目验收分开标明。超过 32 条时优先列出禁止事项，保持约定里的编号，并写明还有多少条要求未展示。此时项目仍未验收，不放行后续依赖。

主机按工单编号和结论记录每条系统汇报。终端和网页读取同一份数据，刷新和重启都不调用模型或认领任务。终端的 A 收下和 X 放弃、网页的收下和放弃只改变已读状态。

终端的 D 打开“核对并收下”，仅限本机个人工单。执行成功、自动检查通过、原项目的全部工具证据与版本可核实、只剩文字禁止事项时，可对照派工原话、记录中的文件名和逐条检查条件，核对禁止事项，读完再按 Enter 确认。调整窗口大小后从头查看。跨设备和团队工单、原话或对照清单有省略、仍有评审警告、项目占用、签名缺失、存在无法复核的旧快照或记录变化时拒绝收下。工作台单独记为 `accepted_manual`，显示“由你确认收下”。项目仍为 `submitted`，不写项目验收证明，不放行后续依赖。项目的人工验收仍按原来的单独约定办理。

派工时把用户原话（时间、出处、超长时的连续截取和范围）写进工单，执行说明末尾附上原话并要求冲突以原话为准、在结果中指出，独立验收按原话逐句对照检查项。返工和重试不新建工单：后续要求以原话追加到原工单，排队中的只追加，已结束的重置为排队，运行中的只追加并转告正在工作的执行者（[做到一半改要求](user/agent-and-work.md#做到一半改要求)）。未确认接单的请求保留在“需要你”，已认领后异常退出要到原项目运行 `work reconcile`。进程退出码不能代替验收。

用户也可以用 `work run` 批量接单或选用[网页核对](user/personal-desk-web.md)。这些入口都检查目录、工作树和先决条件。每个子进程在持锁认领时比对本次审阅的任务和章程摘要，只有独立核验通过才能将成功传播给下游。接单和现场澄清都要重新核对[直接前置的版本](user/agent-and-work.md#让集成检查等待上游交付)。跨项目可以用 `--source-dir` 补充只供核对的目录。版本不符不会消费待答复的问题，也不改写历史验收。

恢复时若项目会话仍被占用，在剩余时间内等待并重新对账；等待不接管、不重派，超时保留运行状态，其他对账错误仍明确失败。`work reconcile` 因项目会话写锁占用而无法打开时退出码为 `75`；已验收的工单再次对账只确认既有结果，不启动新执行。

`kiana work auto` 把这条流水线合成一条命令：给一句目标，先拆单（带依赖），再按依赖逐张派工，独立验收，不合格退回并写明原因，直到全部通过或到上限。它用状态目录下的一份空白个人档案运行，状态写在 `--state-dir`，杀掉进程后重跑同一条命令会跳过已通过的单。不加 `--unattended` 只拆单并打印确认步骤，不派工。权限在派工前用 `--allow-cmd`、`--write-scope`、`--network` 声明，没声明的命令不执行并记进汇报的「没做」。详见[使用 Agent 和 Work](user/agent-and-work.md#无人值守跑一组-work)。

启动派工子进程前，状态文件记录工单和本次启动的令牌。一个状态目录同时只允许一个 `work auto` 管理进程。子进程持有执行锁，并在原管理进程退出时停止。重跑同一条命令会在有限时间内等待执行锁，再按账本继续。已经认领的工单先对账，仍未认领的工单可以派工。重启后迟到的子进程不能再使用作废的启动令牌。遇到会话写锁竞争时会短暂重试，等待计入时间预算，仍被占用则保留工单状态和重试次数。状态文件从 v1 升到 v2。若旧版状态显示已尝试派工但当时仍待认领，或记为执行中，先核对该次运行的旧进程都已退出，再用原命令加 `--confirm-legacy-workers-stopped` 继续。

**在做**（#484，最后核对 2026-12-29）：评测专用事件时序将使用单调模拟时钟，在时间、工单阶段或模型调用计数到达时按脚本顺序提出待执行事件；当前离线组件只要求调用方提供动作和处理证据引用，无法验证引用真伪；待接入执行器后才能确认静默变更、送达和处理。评测 JSONL 脚本逐行校验 #338 事件字段、唯一编号与触发条件，不携带授权或可执行操作；送达时间由实际入口填写。评测进程内入口使用显式空环境的内存设置并自行创建临时空白 Work 会话；模型运行时初始化仍读取进程的 `KIANA_OFFLINE` 标记，但关闭目录网络刷新且不配置凭据或模型。评测驱动须显式建立并确认订阅，通知事件复用 #338 的来源、版本和所有权检查；它不接收用户会话、不自动处理事件、不记录虚构处理结果。该组件不修改正式时钟；运行中跨进程接线和完整回执尚待接通。

每次 Work 运行可以另存一份完整回执，记录工单、选人、验收与退回、各次尝试的用量与花费、事件、用户打扰和最终汇报。回执保存在 Personal PM 目录的 `work-runs/<runId>/work-run.json`，用 `kiana work export <runId>` 导出脱敏的规范 JSON，用 `kiana work export --verify <path>` 复核摘要、结构和花费不变量。字段和未知用量的写法见[Work 运行回执](reference/work-run-receipt.md)。

在 `kiana work` 的首页，Personal PM 按用户原始输入选择派工回执，仅向已登记项目提交请求。项目所在进程负责检查目录、写租约、任务权限和验收。跨端提议还需用户在目标工作台接收。项目内的 `--app work` 仍可使用下文的 `task`。批量运行、设备交接与回执格式见[工作台与现场的交接](15-personal-pm-and-work-architecture.md#工作台与现场的交接)。

用户可以在原项目[单独查看已验收的执行者答复](user/agent-and-work.md#查看执行者答复)。回复只能说明该次 Worker 说了什么。留存或读取失败不改变验收，不重复执行，也不能用另一条成功的 Run 来补全。

要求与检查对照表里，目标、原话和交付物中的相同句子只列一次，禁止条款仍按原编号逐条列出。唯一的测试命令是 `pytest` 或 `pytest -q` 时，“跑一遍 pytest”“让测试通过”会指向该检查。筛选部分测试或要求具体通过条数时仍需逐项核对。对照关系只用于展示，检查失败或缺少独立验收时不会显示已验证。

Personal PM 对有完整逐项回执的委派按原验收条件顺序显示每条条件摘要，以及回执报告的检查类型和状态。回执行与条件按序对应展示，但报告的 `family` 不证明它与条件语义相符。`run_answered:non_empty` 只证明执行成功且回答非空，交付消息明确回答内容和完整性未核实；文件、JSON、CSV、写入和测试检查保留各自条件摘要，无法自动判定的条件单独标出。旧回执缺少可用检查明细时不补推断，仍需复核；人工收下继续明确标为人工决定并保留原回执。以上只投影已有检查结果，不发起重跑。

## 身份、账本和运行记录

### Work 身份

一个 Work 包含以下不同身份与状态字段。

- `work_uid` 是稳定 Work 身份，用于账本和跨适配器引用。
- `work_id` 是会话内数字编号，供当前 `/work` 命令、旧接口和 Worker 记录使用。
- `owner_conversation_id` 或 v3 中的 `owner` 决定唯一写入会话。其他会话只能读到允许投影的引用。
- `revision` 在修改时单调增长。命令请求携带期望修订号，Reducer 用它拒绝过期写入。
- `active_run_id` 指向当前唯一活动 Run。终态 Run 保留在按 `run_id` 索引的历史中。

数据定义见 [work_store.rs](../../crates/kiana-session/src/subagent/work_store.rs) 和 [ledger.rs](../../crates/kiana-session/src/work_d0/ledger.rs)。

### 当前写入与兼容投影

WorkEngine 读取 [WorkEngineRecord](../../crates/kiana-session/src/work_engine/records.rs)，把 v3 `kiana.work_ledger_v3` 状态与旧版 `kiana.work_records` 中保留的 Work Header 和 Run 历史合并。存在 v3 状态时，v3 是所有者、修订号和生命周期的当前权威。兼容 Header 继续提供已有 Run 详情。升级账本时旧记录会被归档并投影，不能假定两个格式各自代表一份独立 Work。

v3 账本由 `DurableWorkLedgerV3` 经 `DurableSessionStore` 的 Session/Tx 事务写入。每次提交包含状态和顺序连续的 journal 事件，并校验 Work UID、调用会话与期望修订号。旧版 Header 也由同一 durable session document 存储。具体根目录由 Continuity 配置提供，调用方不应自行拼接用户数据路径。

### Work 生命周期

旧版 `WorkLifecycle` 与 v3 `WorkLifecycleV3` 表达相同的核心状态。受 Reducer 和验证守卫约束，合法变化不能仅由界面自行设置。

```mermaid
stateDiagram-v2
    [*] --> Open
    Open --> Running: 开始 Run
    Running --> AwaitingApproval: 工具操作待审批
    AwaitingApproval --> Running: 操作继续
    Running --> Submitted: Run 终态
    Open --> Submitted: 显式提交空 Run 工作
    Rejected --> Submitted: 再次请求验收
    Submitted --> Accepted: 验收通过且证据可绑定
    Submitted --> Rejected: 验收失败
    Submitted --> Submitted: 证据不足或版本未知
    Rejected --> Running: 重新派工
    Submitted --> Running: 返工后重新派工
    Submitted --> NeedsManualReconciliation: Run 执行结果不确定
    Open --> Closed
    Submitted --> Closed
    Accepted --> Closed
    Rejected --> Closed
    Closed --> Archived
```

生命周期实现还保留 `UserAcceptedUnverified`。该状态表示用户显式收下仍有主观条件待判的交付。系统验证通过继续单独记录；早期账本中的人工决定保留历史语义。当前 `/work accept` 与 `/work reject` 文本命令已移除。`accept`、`reject` 会提示使用独立 Acceptance Gate，v3 的用户覆盖数据操作受独立控制命令约束。

`Open`、`Submitted` 和 `Rejected` 可以开始新 Run。`Running` 与 `AwaitingApproval` 要求存在活动 Run。`Accepted`、`UserAcceptedUnverified`、`NeedsManualReconciliation`、`Closed` 和 `Archived` 不会由普通完成事件自动推进。需要人工对账的状态不能自动重放。

严格验收仍会拦住未核实的结果（#1138）。当宿主记录了执行完成，逐项记录与工单条件一致，且只有通过项和待核对项时，独立核验会保留待核对状态（`Submitted`）。即使事后补齐文件，也不会自动通过或开放人工收下。复核发现明确不通过的条件或证据摘要不符时，仍按失败处理。旧记录缺少执行完成证据时，不凭错误文字推断助手已经做完。

### 如何追踪一次未通过的验收

1. 从 [Worker 会话预留](../../crates/kiana-session/src/agent_session/work_lifecycle/receipt_identity.rs) 取得执行者身份。普通新运行使用已有或新分配的会话 ID，多阶段运行按阶段分配，续跑沿用已记录的身份。界面上的 Work 短编号不能替代这些标识。
2. 到[执行记录](../../crates/kiana-session/src/continuity/acceptance.rs)和[执行者回执](../../crates/kiana-session/src/subagent/runtime/receipts.rs)核对是否实际执行、是否启用证据采集。没有采集记录时，仅凭文本回复无法证明运行成功。
3. 到[验收证明](../../crates/kiana-session/src/work_d0/control/acceptance_proof.rs)核对提交状态和终态 Run。通过结论还要求存在 Run、候选版本和证据引用。拒绝会转入 `Rejected`，无法核验会保存证明并留在 `Submitted`。
4. 若调用直接返回提交错误，到[账本变更检查](../../crates/kiana-session/src/work_d0/ledger/reducer.rs)核对所有者和修订号。请求与提交声明的版本不一致属于输入错误。账本版本已变化时，先读取最新状态再决定是否仍需操作。
5. 若失败项是 `tests_passed:`，验收 `detail` 在 `status=...` 后给出下一步提示：运行器确认的中止阶段分为准备环境、编译、测试运行和收尾/报告；旧回执或没有运行器确认时写“失败阶段未知”，只指向原执行记录。阶段来自回执的 `failureStage`（`setup`/`compile`/`test`/`finish`/`unknown`），只作诊断提示，不受签名保护，也不改变通过/不通过判定，绝不根据输出或报错关键词推断。本地分阶段运行器（`acceptance/staged_runner.rs`）按 setup → compile → test → finish 顺序运行真实命令，只在自己确认某阶段失败、被取消或超时时记录该阶段。

### Run 生命周期

**已实现**。派工开始前写入 Work/Run 关联。一个 Work 同时最多有一个非终态 Run。完成、失败、取消、超时、挂起或跳过都会形成终态记录。重复派工产生新的 `RunId`，不会覆写之前的运行历史。启动恢复代码会检查遗留运行、审批执行状态与不确定结果。

Work v3 的 `BeginTopLevelRun` 与 `FinishTopLevelRun` 将活动 Run 和终态摘要写进账本。兼容 Header 的 `runs` 保存更详细的请求、执行者、结果、时间、用量与证据。当前 `:work runs <id>` 展示可用的运行明细。运行结果是否成功与 Work 是否 Accepted 是两个独立事实。

## 个人 PM 派工

派工工具向管家说明可自动核验的条件格式和项目根目录相对路径，目前模型仍会看到 `acceptanceCriteria` 和兼容名 `acceptance_criteria`，只能填写其中一个。请求跑测试时，工具说明要求管家填写 `tests_passed:` 和命令，实际仍须由执行记录核验。路径别名及自然语言条件在派工前的自动检查尚未实现（#1138）。

### 普通 Worker 路径

**已实现**。PM 通过 `task` 委派工具创建前台或请求的后台执行。新的具体委派在 PM Home 建立 Work 记录。普通问题直接由 PM 回答，不需要创建空 Work。对既有 Work 派工时，请求必须属于当前焦点和唯一写入所有者。

大致顺序如下。

1. 会话确认是 Master PM，账本可用，当前 Work 合法且所有权未变化。
2. Host 创建或选定 Work，关联目标、验收条件、约束与 `work_uid`。
3. 若用户要求最终提交，冻结的原验收条件会并入 Worker 请求。通用实现任务包含 `tests_passed:` 或 `file_written:` 检查时，PM 工具会默认请求最终提交。调研角色、可续跑任务、Sub-PM 包和显式草稿保留各自语义。
4. Host 解析 Worker 角色和工具范围，分配 Work/Run 身份，再由 `AgentSession` 驱动子 Agent。
5. 工具使用遵循普通权限、沙箱和审批检查。Worker 的成功终态最多表示已提交候选，不代表验收成功。
6. 用户或 PM 可以对提交的精确 Work 和 Run 请求 Host 验收。失败时按原 Work 和原验收条件返工。

逻辑由 [delegation.rs](../../crates/kiana-session/src/subagent/task_tool/delegation.rs)、[task_tool.rs](../../crates/kiana-session/src/subagent/task_tool.rs)、[work_lifecycle.rs](../../crates/kiana-session/src/agent_session/work_lifecycle.rs) 与 [work_api.rs](../../crates/kiana-session/src/agent_session/work_api.rs) 连接。PM Home 当前焦点为空时，只有明确的任务委派才建立 Work。

### Sub-PM 包

**已实现但能力有限**。PM 可为一个前台工作包指定允许的 Worker 与正数 token 额度。Sub-PM 只运行一轮、没有工具，只能返回 1 到 6 个非空步骤或说明需要升级给 Master PM。Host 校验 Work UID、revision、所有者、焦点、活动 Run、预算和取消状态后，最多启动一个预先授权的 Worker。无效计划或预算耗尽时不启动 Worker。

当显式选择 `sub-pm` 的包需要多份独立文字交付时，上报可以附上 `team`。宿主按[同一套分工约束](16-work-teams.md#管理技能与分工)核对 2 至 6 份交付，作为 `subPm.teamProposal` 写入工具回执和 `kiana.work.sub-pm.v1`，保留原 Work UID 和预算。此时 `status=escalated`，没有 Worker 或新团队。自动插入的现场 Project PM 不接受该字段。主 PM 可与用户核对目标和交付标准。需要保留时，用户取出 `teamProposal` 的值，检查没有项目路径、私有稿件或凭据，按[导入分工建议](user/work-teams.md#导入分工建议)显式建立文字流程。

路径见 [sub_pm.rs](../../crates/kiana-session/src/subagent/task_tool/sub_pm.rs)。产品目标和限制也列在 [agent-and-work.md](user/agent-and-work.md)。

### Fleet 与 Work 工作流

**基础工作流已实现，Work 专属的受治理路径部分实现**。

- Agent 可以通过 Fleet 和 Workflow 调度角色。
- Master PM 不能把普通 Fleet 派工当成 Work 委派。`prepare_dispatch` 会拒绝 PM 直接派工，并要求从已授权 Work package 或 governed workflow 进入。
- 工作流定义从工作区 `.kiana/workflows` 读取。Work 工作流绑定稳定 UID、所有者、Work revision、计划 revision、角色包、策略和预算。
- 执行前检查目标所有权、焦点、计划、角色、暂停状态和累计预算。角色必须来自已授权的 charter。预算属于整个 Work，后续执行需扣除已支出与预留额度。
- 同一运行的派出、结果保存与重放共用执行锁。检查点写入超时后，继续运行会先补存独立记录里的原始结果与回执，状态保留首次写入错误。第二次授权未通过时，恢复仍可从未派出的节点继续。
- 恢复时，宿主可按原操作编号查询单个助手的结果。结果不明且可能有外部影响时，流程停在该节点。确认需要重新执行后，用 `/flow resume <run> --retry` 或 IDE 的节点重放。纯本地计算和宿主确认可安全重复的操作可继续使用恢复路径。执行互斥要求操作同一运行的进程都支持执行锁。若检查点和独立记录都无法写入，重启仍会停在派出标记，但原结果和具体写入错误可能只留在原进程。
- Fleet 和 Workflow 运行事件进入 session-scoped 广播流。读取状态或检查点走只读路径，不会隐式恢复、批准或派工。
- 工作流可以为 Work 形成签名命令回执。它仍须进入 Work 提交和独立验收流程。

主要入口见 [workflows.rs](../../crates/kiana-session/src/work_engine/workflows.rs)、[focused.rs](../../crates/kiana-session/src/work_engine/workflows/focused.rs)、[orchestration.rs](../../crates/kiana-session/src/work_engine/orchestration.rs) 和 [receipts.rs](../../crates/kiana-session/src/work_engine/workflows/receipts.rs)。通用 Workflow 存在不表示 PM 的独立工作流设计、运行面板和跨设备调度都已经交付。

## 审批、证据与验收

### 工具审批

**在做**（#784，最后核对 2026-12-29）：手机拒绝须填写用户自己的理由；账号在移除待决卡前按设备相同规则校验，拒绝空白、超长、控制字符和疑似凭据。确认动作绑定用户看到的审批实例，旧设备未提供实例时请在执行设备处理；设备回执链正在验证。

计划中的回执将待发送、结果未知、已由执行端处理分开显示。账号持久绑定工单、请求和本次决定的身份；未确定期间不允许提交相反决定。仅执行端针对该决定的确认能证明它已应用，卡片消失、超时或其他端处理只能说明请求不再待决。设备未收到决定时，应在确认同一请求仍待决后恢复可操作状态；不确定、过期或迟到回执不得复活旧卡。重连与重启恢复须覆盖回执丢失、重复和设备版本不支持的情况。审批服务不可达、状态快照读取失败或无法枚举端点都不是空待决列表的证据。新协议先协商能力；旧中转或执行端不支持时显示未知，不能把已发送显示成已应用。执行端持久回执不保存用户填写的理由，隐私和账号侧文本保留规则须在实现前核对。

**已实现**。Worker 的操作请求由普通工具权限层判定。交互会话有可用审批通道时，PM 委派使用 Interactive approval。没有通道时走 Headless 策略，不会无限等待一个不可见的用户界面。待决、批准待执行、拒绝与过期的审批状态按 Work UID、会话内 Work ID 和 Run ID 关联。

审批批准仅允许操作继续，不表示操作已执行。实际 dispatch、工具结果和终态回执分别记录。`:work runs` 的文本输出会显示当前会话分支中可以同时匹配工作和运行的审批投影。见 [approval.rs](../../crates/kiana-session/src/agent_session/approval.rs) 与 [run_approvals.rs](../../crates/kiana-session/src/work_engine/run_approvals.rs)。

### 提交和独立验收

**已实现**。`submit` 将可提交的 Work 标为 `Submitted`。运行中的 Work 要等 Run 终态后再提交。`verify` 只允许检查 Submitted 状态，并绑定当前最新终态 Run 与当时观察到的账本修订。

Host 按冻结的验收标准检查运行回执与产物，验证证据引用来自该 Run，读取当前工作区，并尝试取得 Git workspace revision。通过结论需要有可验证证据且能绑定到已知版本。证据缺失、校验冲突或工作区版本未知会返回 `Unverified`，Work 保持等待验证。确定性失败会记为 `Rejected`。修订冲突、非 owner 写入或非当前 Run 的证据会被拒绝。

`verify_submission(work_id, run_id)` 是 PM 可用的 Host 工具，会重新检查确切提交及 Run。PM 不能传入 verdict、证据或新的验收标准。`/work verify <id>` 调用同一类宿主验收。验收代码见 [verification.rs](../../crates/kiana-session/src/agent_session/work_api/verification.rs)、[work_engine/verification.rs](../../crates/kiana-session/src/work_engine/verification.rs) 和 [acceptance_proof.rs](../../crates/kiana-session/src/work_d0/control/acceptance_proof.rs)。

已审核的项目测试检查作为历史参考注入 PM 上下文时，具体 Work 只看到与当前验收条件中的 `tests_passed:` 命令、规范化逻辑工作目录和验收时 `workspace revision` 严格匹配的条目，按当前验收条件顺序去重、最多六条；没有匹配或只有人工审阅条件时不注入。PM Home 保留旧的六条项目级规则。批准记忆候选时，条目正文记录逻辑工作目录和验收版本；旧格式条目不会注入具体 Work。

**部分实现**。账本包含用户未验证接受、变更控制、记忆候选、预算和审查状态等更丰富字段，但不能据此推断这些状态都有对应的终端交互或完整跨端验收。Acceptance 数据模型与用户可用命令必须分别核对。

### 主观交付的人工确认

项目 Work 会话可用 `/work create 写一段欢迎词 --accept run_answered:non_empty --accept manual_review:语气亲切` 冻结交付要求。管家提交时，Worker 仍须通过答复非空这一机器检查。这里的人工确认只覆盖账本保存的答复正文。用户运行 `/work review-delivery <id>` 可同时看到本次答复和需要判断的条目，再用 `/work accept-reviewed <id> <revision> <reason>` 确认所见版本。

宿主只为创建时明确授权、当前意图仍与原合约一致的有界文本答复准备人工确认。旧合同中同名的文本条目需要新建合同才能获得人工确认授权。含文件或命令验收、工具回执、额外约束、强制审查、未知候选、过期证据或确定性失败的交付无法走这条确认路径。Owner 在一次账本提交内核对 Work、终态 Run、候选版本和核查证明，并保存操作者、时间、理由和证据引用。人工确认结论使用 `UserAcceptedUnverified`。历史账本仍可读。v3 的 `acceptance.accept_unverified` 使用同一事务，旧的不带版本的 `force_accept_work` 请求需要改用可核对的入口。

个人工作台里，排队中的后续工单按顺序列出仍在等待的前置和原因。按 T 展开技术细节查看编号，用 `/work portfolio <前置编号>` 查原工单。`/work portfolio` 和 `/work watches` 也按编号说明原因。只有当前记录能核实个人确认时，才提示“由你在个人工作台收下，项目尚未验收”。旧记录、版本变更、未验证和检查失败分别提示。个人收下后，后续工单仍需等待项目验收。

Personal PM 的跨项目依赖选择、撤回与下游标记、自动补取证据、网页和手机操作仍待接入（#294，最后核对 2026-12-31）。

## 持久化与恢复

| 数据 | 当前归属 | 实现状态 |
| --- | --- | --- |
| Work Header、Run 历史和兼容迁移 | `DurableWorkStore` 中的 session-scoped `kiana.work_records` 文档 | 已实现 |
| Work v3 权威状态与有序 journal | 同一 durable session store 的 `kiana.work_ledger_v3` 文档 | 已实现 |
| Work UID、所有者、焦点和 PM Home 标记 | UID 与所有者存于 Work 账本，焦点和 PM Home 由会话 custom entries 投影 | 已实现 |
| Worker transcript、工具回执与 artifacts | transcript 按子会话与续跑策略保存，回执由 AgentSession 关联，产物由 artifact store 管理 | 已实现，普通任务与可恢复任务的保留范围不同 |
| 工作流定义 | 项目内 `.kiana/workflows/*.yaml` | 已实现 |
| 工作流 Run、项目快照和检查点 | 用户 agent data 下按 workspace、session、Work UID 派生的存储位置 | 已实现 |
| 个人团队任务和交付审阅 | `kiana work` 的 F2 进行中、`/tasks` 团队任务、F3 产物、F6 项目 | 已接入团队记录。项目 Work 账本仍用会话命令查询 |
| 批量只读资料 | `/work batch` 的清单、逐条结果和回执，保存在 workspace 的 agent data 下 `local-fleet/<workspace>/batches/` | 已实现：清单预览、逐条保存、暂停/预算停止、复核与按输入顺序导出 |
| Work 运行回执 | Personal PM 目录下 `work-runs/<runId>/work-run.json`，以 `kiana work export` 导出 | 已实现：一次运行一张回执，写入前与导出时脱敏，可校验摘要、结构与花费合计 |

旧账本在首次写迁移时转换并留有归档窗口。读取路径投影兼容数据时不会因读取而执行迁移写入。运行时对不确定的已批准操作进入 `NeedsManualReconciliation`，等待人类给出已执行、未执行可重试或放弃的决定。恢复不会把审批记录当成执行回执，也不会静默重放未知副作用。

路径和恢复实现见 [durable_store.rs](../../crates/kiana-session/src/durable_store.rs)、[work_store.rs](../../crates/kiana-session/src/subagent/work_store.rs)、[migration.rs](../../crates/kiana-session/src/work_d0/migration.rs)、[startup_recovery.rs](../../crates/kiana-session/src/agent_session/startup_recovery.rs)、[workflows/governance.rs](../../crates/kiana-session/src/work_engine/workflows/governance.rs)。

## 命令与当前界面

### 交互式 Work 命令

在项目目录运行 `kiana --app work`。项目 PM 的会话视图接收 `:work` 与 `/work` 文本，并把调用交给 `panel_commands::execute_work`。常用命令见下表。

| 用途 | 命令 |
| --- | --- |
| PM Home 与列表 | `/work home`、`/work list` |
| 建立工作或更换焦点 | `/work create <objective> [--accept <criterion>]`、`/work use <id>`、`/work focus <id>`、`/work clear` |
| 查看状态和记录 | `/work status [id]`、`/work runs <id>`、`/work timeline`、`/work bench`、`/work approvals [--all]` |
| 交付生命周期 | `/work submit <id>`、`/work verify <id>`、`/work review-delivery <id>`、`/work accept-reviewed <id> <revision> <reason>`、`/work rework <id> [reason]`、`/work close <id>`、`/work archive <id>`、`/work fork <id>` |
| 审批 | `/work approve <approvalId>`、`/work deny <approvalId> [--reason <text>]` |
| 项目记忆 | `/work memory`、`/work memory approve <id> confirm`、`/work memory discard <id>` |
| 批量只读资料（#557） | `/work batch preview <manifest> [--concurrency N] [--max-cost USD] [--max-tokens N]`、`/work batch run <batch-id> [--only-failed] [--role <role>]`、`/work batch status <batch-id>`、`/work batch export <batch-id> [path]`、`/work batch pause\|resume <batch-id>`、`/work batch recheck <batch-id> <manifest>` |

严格 headless 明确拒绝 `/work batch` 并提示使用交互入口；交互入口支持清单导入、状态查看与失败项续跑。

准确用法见[项目 Work 命令分派](../../crates/kiana-session/src/panel_commands/work.rs)。headless 行为取决于 `workbench.enabled`。启用 Workbench 后，文本模式只允许读操作，写操作会被拒绝。旧兼容路径下会调用交互 Work handler，仍支持部分写命令，但审批决定及直接接受或拒绝验收始终不可在 headless 完成。命令支持不代表有专用 TUI panel，`PANEL_COMMANDS` 当前将 Work 命令标为 `tui: false`。

### 当前界面与产品缺口

#### 已实现

- **切换 Agent 和 Work**。运行 `kiana` 或在仓库根目录运行 `cargo run`，点击顶部标签或按 `Ctrl+Tab`。两边各自保留会话和输入草稿。终端无法区分组合键时，用 `F12`、`Ctrl+6` 或输入 `/work`、`/agent`。`kiana work` 直接进入个人工作台，`kiana work --classic` 使用经典会话。见[启动分派](../../crates/kiana-coding-agent/src/app/modes/interactive.rs)、[合一终端](../../crates/kiana-coding-agent/src/app/modes/unified.rs)和[快捷键](../../crates/kiana-coding-agent/src/terminal_ui/shell/commands.rs)。
- **在 Work 内找工作**。`Ctrl+X` 在管家、进行中和团队之间切换。`F1` 回首页，`F2` 同时列出项目工单和团队任务，用方向键选择、Enter 打开。`Ctrl+G` 打开管家和成员对话列表，`F9` 或 `/next` 定位需要你优先处理的事项，`F3` 看产物。项目内用 `/work list`、`/work use <id>` 和 `/work home` 管理焦点。见[页面与计数](../../crates/kiana-coding-agent/src/app/work_tui/pages.rs)和[操作示例](user/agent-and-work.md#在进行中查看回执)。
- **确认派工、处理审批和接收汇报**。在派工卡核对项目、目标、权限和验收条件。确认后由项目接单，具体工具仍按项目策略审批。交付、需核对或失败时，管家展示系统汇报，用户无需追问模型。见 [ADR-019](decisions/ADR-019-DESK-DISPATCH.md)、[派工卡](../../crates/kiana-session/src/personal_home/portfolio/cards.rs)和[汇报记录](../../crates/kiana-session/src/personal_home/portfolio/activity.rs)。
- **跨设备跟进**。默认使用本机工作台。选用同一个账号 PM 部署的客户端可跟进同一份工单和决定。账号 PM 按登记的设备和权限分派，项目保留工具记录与验收依据。见 [ADR-020](decisions/ADR-020-ACCOUNT-PM.md) 和[账号 PM 状态机](../../crates/kiana-pm-core/src/lib.rs)。

#### 部分实现

| 需要核对的内容 | 现在能看到什么 | 仍有的限制 |
| --- | --- | --- |
| 单个 Work 的计划与预算 | 项目 `/work status <id>` 显示目标和状态。受管工作流的 [Host 查询](../../crates/kiana-session/src/work_engine/workflows/inspection.rs)可读运行与[预算](../../crates/kiana-session/src/work_pm_v2/budget.rs)，包括上限、已报告支出和未结算预留 | 工作台回执只显示已记录的用量。不能据此推算整项 Work 的可用余额，也不能从派工卡编辑全部计划阶段 |
| 运行与审批时间线 | 在工单按 `V` 查看该工单的记录。项目内 `/work runs <id>` 列出运行及关联审批，`/work approvals --all` 查审批历史 | `/work timeline` 展示 PM 首页事件。单张工单无法展示同一 Work 跨轮次的全部事件和预算变动 |
| 证据与交付审阅 | 在[进行中](../../crates/kiana-coding-agent/src/app/work_tui/progress.rs)按 `V` 查看验收、变更摘要和现场回执。按 `A` 收下交付，`X` 放弃跟进，`R` 生成待确认的返工或重试卡 | 收下或放弃只变更已读状态。完整日志、文件差异和[独立核验](../../crates/kiana-session/src/work_engine/verification.rs)仍在项目现场。返工需要再次确认，原验收结论保留 |

#### 后续目标

- **计划中**（最后核对 2026-12-21）在单项 Work 详情里按阶段串起计划、预算占用与释放、每次 Run 和审批，能从汇总记录定位到对应的证据和交付版本。详见[产品契约](product/agent-and-work-contract.md)。

#### 验证范围

本轮使用 [GNOME Terminal 冒烟测试](../../scripts/smoke_gnome_terminal.py)验证默认启动、双向切换、草稿与普通 Tab。用[账号规划测试](../../cloud/test/pm_planner.test.mjs)和[派工测试](../../cloud/test/pm_cli.test.mjs)验证本机隔离的执行端、审批与回执。模型上游使用测试替身。真实付费模型、物理设备间的公网部署和所有平台的重启恢复组合仍需单独验收。

## 主要实现地图与维护角色

| 变更内容 | 第一维护责任 | 核对入口 |
| --- | --- | --- |
| Work ID、Run、账本迁移和生命周期 | `kiana-session` Work 存储维护者 | `subagent/work_store.rs`、`work_d0/ledger.rs`、`work_engine/records.rs` |
| Work 状态命令、控制修订与恢复 | `kiana-session` 会话维护者 | `work_engine.rs`、`agent_session/work_api*`、`agent_session/startup_recovery.rs` |
| PM 派工、Sub-PM 和工具限制 | `kiana-session` subagent 与 AgentSession 维护者 | `subagent/task_tool*`、`agent_session/pm_tools*`、`agent_session/tool_policy/pm.rs` |
| 工作流预算、授权、检查点和回执 | `kiana-session` Workflow/Fleet 维护者 | `work_engine/workflows*`、`work_pm_v2/`、`workflow/`、`fleet/` |
| 验收证据、Host verdict 和审批关联 | `kiana-session` 验收与安全维护者 | `agent_session/work_api/verification.rs`、`work_engine/verification.rs`、`agent_session/approval.rs`、`work_engine/run_approvals.rs` |
| 命令文本与 headless 策略 | `kiana-session` 命令入口维护者 | `panel_commands.rs`、`panel_commands/work.rs` |
| 应用模式、工作台和会话命令 | `kiana-coding-agent` CLI/UI 维护者 | `app/modes/interactive.rs`、`app/work_tui/`、`agent_tui/` |
| Master PM、Sub-PM 与验收者角色契约 | `kiana-resources` prompt 维护者 | `system_prompt/templates.rs`、`system_prompt/layered.rs` |

涉及多个边界的功能应由各模块维护者分别核对，集成负责人核验从入口、授权、账本到结果投影的完整链路。

## 更新检查清单

- [ ] 新增或改变 Work 状态时，核对 v2 Header、v3 Reducer、迁移投影与合法状态变化。
- [ ] 新增派工路径时，追踪 PM 请求、权限、Work/Run 绑定、Worker 启动、终态结果和错误恢复。
- [ ] 改变提交或验收时，确认验收条件来源、精确 Run、账本 revision、证据真实性、候选版本和 `Unverified` 行为。
- [ ] 改变审批时，区分审批决定、实际 dispatch、工具结果和操作未知，不用授权结果代替证据。
- [ ] 改变持久化时，核对 session 文档、durable store root、迁移备份、所有权租约和恢复兼容性。
- [ ] 新增 `/work` 命令时，同时更新交互解析、headless 读写策略、CLI 帮助或协议映射与本页命令表。
- [ ] 改变 UI 时，标清通用聊天、Work 命令和独立 Work 面板各自的完成状态，不以桥接可达推断界面完整。
- [ ] 结束实现时，记录实际运行的平台、入口、命令、模型来源、是否真实服务、提交版本与验收证据，并更新核对日期。

### Work 全流程评测记录

离线登记与配对汇报已实现（#495，最后核对 2026-12-30）。

[Work 全流程评测记录接口](../../evals/suites/work-flow/README.md)校验题目清单、运行记录与证据摘要，拒绝重复记录和证据复用。每题每种做法三次全过才算稳定通过。三种做法按题配对，分别报告稳定通过率、费用、时长和用户提问数的差值与区间，环节分数分开列。样本不足时写“看不出差别”。六题、真实运行、隔天事件和判分仍待验证。
