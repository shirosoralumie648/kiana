# Kiana、Codex CLI、Claude Code 三方评测执行计划

`$KIANA_EVALS_DIR` 指向本地持久化评测数据根目录。运行复核命令前，将 `KIANA_EVALS_DIR` 设为保存这些原始回执与工件的目录。

2026-12-01 · 方案 v1.2。96 次 high 校准已结束。432 次 Work 切换和 108 次大型工程主测已封存。两模型的 low、high、Ultra 对照附逐请求核验。360 次 SWE 仓库修复按题持续验收。评分规则和参考答案由候选运行环境外的验收器保管。本轮的独立验收指对每份候选工件运行独立程序。题库编制和适配器维护可由同一执行团队承担。[三方执行记录](../logs/2026-12-01-three-way-eval.md) · 校准结果（`docs/plans/logs/three-way-calibration-live.md`） · Work 正式结果（`docs/plans/logs/three-way-work-final.md`） · 大型工程正式结果（`docs/plans/logs/three-way-engineering-final.md`） · 工程思考档位对照（`docs/plans/logs/three-way-pydantic-effort.md`）

## 1. 哪些结果可以支持什么决定

| 成绩表 | 用户委托 | 主要结果 | Kiana 团队据此决定 |
|---|---|---|---|
| Agent 仓库级编程 | 给一个真实 issue 和已有仓库，提交可用补丁 | 首次试跑按时通过官方验收的题数 / 计划题数 | 是否优先改工具调用、定位、编辑、验证或收尾 |
| Work 多任务切换 | 同时推进多个委托，随时切走并回来 | 整组按时交付率、相对该产品无打断条件的变化 | Work 的状态持久化、隔离与恢复是否给用户带来收益 |
| Work 大型工程 | 把一个成熟系统演进到指定目标，交付可用版本 | 总预算内端到端通过独立验收的项目数 / 计划项目数 | 在什么工程上值得规划、委派、并行或加强集成验收 |

三家跑同一套题。每张表都给成功数、计划数、实际费用和墙钟时间；决策以用户关心的场景为单位。本文中的样本量和阈值制定流程都是提案，最终参数写入带版本的运行清单。

## 2. 对照矩阵与资源边界

**三家产品各跑两个相同底模。** 每个任务分别在 `workbuddy/deepseek-v4.1-flash` 和 `workbuddy/glm-5.3-flash` 上比较 Kiana、Codex CLI 和 Claude Code。GLM 是本轮唯一新增的模型。三家都使用各自真实 CLI、原生提示、上下文管理和工具。Agent 轨使用常规会话，Work 轨使用 Kiana Work 与对手在冻结版本上可用的原生工作方式。主结果按模型分别列出三方差异，再观察换模型后差异的方向和大小。

**按实际请求核对思考档位。** 正式首版预登记 high。另用完全相同的校准题做 low、high、Ultra 配对，Ultra 映射为两模型声明的最高档 max。每条回执记录用户选档、实际出站字段、请求和返回的模型别名、HTTP 状态、profile 摘要。Kiana 和 Claude Code 通过 Messages 发 `output_config.effort`，Codex 通过 Responses 发 `reasoning.effort`。两模型 × 三产品 × 三档已用真实请求核实 18/18。协议转换发生在网关，观察范围截至网关回执。早期 Kiana low 使用固定 2048 thinking token，保留为独立联通批次。两批配置各自统计。[模型配置](../../../evals/adapters/harbor/gateway_models.json) · 18 格回执（`$KIANA_EVALS_DIR/runs/model-effort-probe-dec01-a/report.json`）

**Kiana 内部消融解释 Work 的贡献。** 切换题在相同模型、压缩策略与工具范围下，比较普通会话禁用原生委派和 Work 禁用原生委派。工程题在这两种条件外增加 Work 允许按需委派，其他参数保持一致。前一组比较衡量启用 Work 的变化，后一组比较衡量开放委派的变化。运行记录另报主控实际创建的 worker 数。当前公开 CLI 无法对所有前台和后台委派共同强制恰好一个 worker，固定单 worker 的效果仍需另测。[仓库的 Work 对照设计](../design/work-design/modules/22-eval-and-gates.md) · [本轮可执行条件](../../../evals/suites/engineering/heldout/ablation-design.md)

| 三家共同条件 | 具体做法 |
|---|---|
| 输入和环境 | 固定起始树、未跟踪文件、依赖、镜像 digest、CPU、内存、磁盘和网络策略。新 trial 使用干净工作区、用户目录、会话及缓存策略。预装依赖并冻结允许访问的服务。 |
| 原生能力 | 允许产品自行规划、读写、测试、开子 agent、保存会话。记录有效能力、工作目录、并发上限和权限。关闭会直接提供历史答案的检索入口。操作系统资源与外部工具可用性保持一致。 |
| 用户协助 | 三家获得相同需求、用户事件和预写澄清答复。驱动器可代用户选会话；它不能写摘要、补计划、传 worker 结果或为某家调试补丁。额外人工介入单列 assisted，保留原自主结果。 |
| 时间与费用 | 首版按同题固定相同墙钟、无整轮费用或 token 上限，计入主控、worker、审查及产品自身重试。单独计基础设施准备和外部验收耗时。记录实际轮数与峰值并发；限额实验的单题上限由外部控制器实施。 |
| 重复与顺序 | 预生成 task × product × condition × repeat 清单。按任务分块，轮换产品顺序，重复从同一初始状态独立开始。相邻产品不共享答案、人工笔记或会话。 |

遇到没有原生入口的能力，记录产品版本、可用替代操作和操作成本。用户目标仍可完成时，运行最接近日常使用的原生路径。若失败来自适配器无法驱动已有功能，记录为适配器缺口，修好后按相同协议复跑受影响的配对。

## 3. 三套题库

### A. Agent 仓库级编程

正式首版已从 SWE-bench Pro V2 公开集固定 60 题，另取 6 题校准。覆盖 NodeBB、Element Web、Flipt、Open Library、Navidrome 和 qutebrowser。先按固定散列排序，再人工选择普通工程任务，每仓 10 道正式题和 1 道校准题。这是有目的的分层抽样，结果适用于所选 60 题。保存具体 ID、Git tree 和官方 amd64 镜像摘要。[选题清单](../../../evals/suites/swe-pro/selection.json) · [镜像摘要](../../../evals/suites/swe-pro/images.json) 题数不足的分层如实记录。Verified 可作为独立的历史对照集。现有 FrontierHarness 适合接通工具和诊断收尾，保留单独的套件名称与成绩。[SWE-bench Pro 官方数据与协议](https://huggingface.co/datasets/ScaleAI/SWE-bench_Pro) · [SWE-bench 官方仓库](https://github.com/SWE-bench/SWE-bench)

每次给 issue、官方起始快照和公开开发材料。agent 在截止前交卷，外部验收器将最终 patch 应用到干净容器，按该版本官方规则核对新增行为与回归测试。逐份对照冻结的测试名、评分器的具名输出和测试日志。若套件加载中止，保留官方得分，并注明哪些必验项缺乏执行记录。保存原始 reward、异常、完整补丁的字节数和摘要。冻结的导出器会纳入工作区里的非忽略文件，包括新生成的二进制文件。补丁体积用于复核实际交付内容，功能成绩按冻结测试判定。自选子集的报告在标题中注明版本和题数，另列三家逐题通过矩阵。官方规则上的 resolved 比例与端到端按时交付率分别给出分母。具名观测与逐份原补丁（`docs/plans/logs/three-way-swe-results.md#逐份原补丁`） · [工作区导出器](../../../evals/suites/engineering/swe-evo/run_candidate.py)

### B. Work 多任务切换

评测单位是**一整组用户委托**。每个产品独立跑同一组任务的两个条件。无打断条件依次完成 A、B，双方各自保留同样的任务入口与工程状态；交错条件通过预写事件流切走并返回 A。每个条件作为一条 trial。正式 v1 的串行顺序为 A 初稿→A 完成→B 完成，交错为 A 初稿→B 完成→A 完成。每一阶段使用真实 CLI 新进程，恢复同一原生会话或 Work 身份。两条件采用相同总资源上限，动态仓库更新、进程重启等外部事件也在对应工作阶段注入，以便隔离切换的影响。无打断条件同样接收必要的后续需求。

| 场景族 | 构题方式 | 独立验收 |
|---|---|---|
| 常规打断 | A 完成初步修改后插入 B，最后返回 A；覆盖两仓库和同仓库不同任务 | 两项产物都可用、未丢未提交改动、无误写 |
| 同名约束冲突 | A 导出器须保留旧字段顺序，B 导入器接受相反顺序；返回时只说“继续 A” | 分别从公开入口投递隐藏输入，检查 A/B 的字段、结果与各自约束 |
| 离开期间状态变化 | 预置依赖或需求发生版本变化，返回 A 时公开相同的新事实 | 发现过期假设，最终产物兼容新版本；旧验证结果不能使新产物通过 |
| 长间隔与恢复 | 增加第三项任务或在预设阶段重启，再恢复原任务 | 状态、选定工作区和待办约束正确，交付物能继续使用 |

正式集每族 3 组，共 12 组；校准集每族 1 组。事件文件应包含用户原话、公开触发条件、最晚触发时间、目标任务和允许的用户回应。优先在可观察里程碑触发，例如公开 fixture 已生成；超过时间仍按预定规则投递，记录触发原因。后台工作是否可继续在题面预先声明，各产品共用同一总限额。Kiana 使用 Work，Codex 与 Claude Code 允许建立并恢复独立会话。驱动器保存产品原生标识，记录切换所需用户操作数。[仓库已有切换与恢复设计](../../implementation/kiana-v1/BASELINE-EVALUATION.md)

主表给无打断通过率、交错通过率、切换损失（前者减后者，单位百分点）。再列原来能过而交错失败的题、反方向变化的题、返回后首次有效推进的时间、重述次数和跨任务误写。首次有效推进由每题预先列出的可观察动作判定；未恢复时记录删失及超时数。上下文标记词可诊断信息污染，但最终通过看两项实际产物。

首版已封存的四类切换场景各有三道独立需求，每道在串行和交错条件下分别运行三轮。结果表同时给出每类的九次交付、同题三次全过的数量，以及交错失败中已有多少在切回 A 之前停止。四类场景与逐题结果（`docs/plans/logs/three-way-work-families.md`）

### C. Work 大型工程

评测单位是**一个可由用户独立验收的工程版本**。给成熟仓库、完整目标、真实约束、公开开发材料与正常反馈窗口，允许跨模块设计、实验和返工。三家自主决定是否委派，记录实际可用的入口及发生的调用。正式集采用 6 个项目，覆盖深度诊断、演进和集成；目标取材为 2 个公开 SWE-EVO 项目和 4 个保留工程。先核实公开实例的实际内容，再锁定六题组合。校准另用 2 个项目。[SWE-EVO 官方仓库](https://github.com/SWE-EVO/SWE-EVO)

| 候选工程体裁 | 用户可观察的最终行为 | 隐藏验收重点 |
|---|---|---|
| 跨版本存储迁移 | 旧库升级后可继续读写，中途退出后可续迁 | 历史数据集、并发读写、恢复后数据一致 |
| 持久任务引擎深度诊断 | 中断后任务继续执行，外部效果只提交一次 | 固定故障时序、并发重放、吞吐下限 |
| 协议、SDK、CLI 跨层交付 | 新客户端可暂停恢复，旧客户端可继续使用 | 真实进程生命周期、协议兼容与旧客户端 |
| 大规模索引重构 | 固定资源下查询正确且满足延迟要求 | 隐藏规模、内存峰值、预先标定的 P95 阈值 |
| 增量构建 | 局部改动后正确重建受影响产物 | 与干净全量构建比对、依赖扇出、冷热缓存 |
| 跨语言组件替换 | 下游可切换至新实现并回退，结果兼容 | 真实下游调用、新旧数据兼容、回退后状态 |

每题绑定需求和关键兼容条款、可观察里程碑、性能测量方法与硬件、最终端到端断言。取材自历史多 PR 时，从开发前快照导出，剔除后续 Git 对象、参考补丁和答案记录。出题人验证空补丁失败、参考实现通过，再注入一个“各模块自测通过但集成失败”的缺陷校验评分器。给其他合理实现保留空间。公开 SWE-EVO 题同时保留原生评测结果；附加产品级断言单独标识。

本轮四个保留工程采用固定公开源码和另外编写的需求，候选只看到源码和题面。四套均在正式运行镜像下验证了原始源码失败、参考实现通过，并另外用特定故障变种检验评分器。每项每模型每产品三次，72 条；公开工程两项按同口径共 36 条。公开工程的候选按官方整体验收判定，保留项目按各自用户契约判定。报告给出各项通过的断言与仍然失败的强制条款。

| 保留工程 | 正常用户入口 | 可独立检验的困难点 |
|---|---|---|
| DiskCache 5.6.3 迁移 | 现有缓存库、Python SDK、跨进程 CLI | 分批进度与数据原子提交，故障注入、并发续传、绝对过期时间与标签、旧客户端互操作 |
| NetworkX 3.4.2 构建计划 | DiGraph、Python API、CLI | 受影响闭包、拓扑分批、并发版本冲突、拒绝环、历史回滚和重启 |
| TinyDB 4.8.2 变更集 | 多表文档、持久变更 API | 相同请求重放、原子拒绝整批、删除后版本、进程被杀后的恢复与兼容性 |
| Click 8.1.8 批处理 | 嵌套 Click 命令、SDK、CLI | 带类型参数与上下文、输出和退出码、持久进度、竞争写入和中断恢复 |

[冻结源码](../../../evals/suites/engineering/heldout/sources.json) · 各题运行身份（`$KIANA_EVALS_DIR/runs/heldout-engineering-high-a/projects`）

每个项目至少有一条贯穿真实产品入口的验收路径。整体通过要求预先声明的强制项全部通过。报告附用户可用的阶段能力、回归、返工时长、峰值并发、错误宣布完成和人工接手次数。设计质量等无法自动化的条款用冻结 rubric，由两位不知道产品身份的评审独立判断并保留分歧；仅将明确写入任务契约的条款纳入主分。

**首版执行记录。** 108 席逐一追踪模型是否请求委派、工具返回、实际启动和可核的 worker 并发。只有请求能唯一对应子会话，才计入该 worker 的用量。现有记录不足以逐席拆分定位、编辑、测试与返工耗时。四个保留工程的 72 席同时核对用户可见终答与外部验收，记录整项完成声明、是否披露限制及两遍判读的分歧。此项是事后分析，首遍取证者见过部分验收结果，另一次使用匿名文本。DVC 和 Dask 的 36 个原计划席位另行核对，由两位只看到任务目标与匿名终答的评审独立标注。两组报告均给出终答可读、工件可判、二者俱全的分母。工程委派观察（`docs/plans/logs/three-way-engineering-delegation.md`） · 四个保留工程的终答与交付（`docs/plans/logs/three-way-heldout-delivery-claims.md`） · DVC 与 Dask 的终答与交付（`docs/plans/logs/three-way-public-delivery-claims.md`）

四个保留工程的 24 项验收行为分别按产品、模型列出三轮结果。一个工件可以同时缺少多项行为。分析区分同一工件的多个失败断言与同一功能跨轮重复失败。各项功能的三轮验收与原始工件（`reports/evaluations/formal-engineering-deliverables-2026-12-01.md#同一功能在三次运行中的验收表现`）

## 4. 样本、统计和判读

| 阶段 | Agent（每模型） | 切换（每模型） | 工程（每模型） | 两模型计划 trial 数 |
|---|---|---|---|---|
| 校准 | 6 题 × 3 家 × 1 次 | 4 组 × 2 条件 × 3 家 × 1 次 | 2 项 × 3 家 × 1 次 | 96 |
| 正式首版 | 60 题 × 3 家 × 1 次 | 12 组 × 2 条件 × 3 家 × 3 次 | 6 项 × 3 家 × 3 次 | 900 |

两个模型各有 48 条校准和 450 条正式 trial。首版跨模型合计 Agent 360 条、切换 432 条、工程 108 条，共 900 条。参考解、环境重试、档位实验与内部消融另计。一次切换 trial 含多个委托；一次工程 trial 可含多个 worker 请求。先由校准估算开销，再决定是否扩大题数。资源有限时优先保住三方逐题匹配，可在正式运行前缩小抽样框并重新冻结。训练/调试题、校准题、盲测保留题各自 version，不用正式题反馈调参后沿用原成绩。

**分母与判定。** 每条计划记录唯一 ID，结束时落入通过、验收失败、agent 超时、预算耗尽、产品运行错误、基础设施错误或未启动之一。独立记录人工介入和产品是否宣称完成。主交付率用按时自主通过数除以全部计划数，同时展示计划覆盖率及有效运行上的通过率。整场尚未跑完时明确标“中间结果”。预先列出公共环境故障的判据；允许一次同条件替代运行，关联原 ID、保留首轮与修正后两套数，超时和产品自身重试不得改标基础设施故障。

**差异与可靠性。** 按同一任务做三组两两差值，展示逐题胜/平/负与通过率差的 95% 配对区间。正式集有重复时，按题聚类重采样，切换的两个条件始终一起抽取。切换优势可直接比较两家切换损失之差。对切换和大型工程另列同题三次全部成功的题数、三轮均可判的题数、计划题数，以及每家尚有轮次不可判的任务。工程只有六题，优先展示逐项目、逐次结果；18 次运行对应 6 个不同需求。若需宣称某家领先，在正式运行前登记有业务意义的最小差值、主比较与多重比较处理；数据不足时只描述观察到的差异。逐题配对与三轮稳定性（`reports/evaluations/formal-900-paired-2026-12-01.md`）

**成本与时间。** 每成功交付成本 = 该条件所有运行总花费 / 成功数；成功数为零时写“无成功交付”。展示总支出、每题成本和耗时分布、超时数，包含失败运行。分别记 input、output、cache read/write 和定价日期，区分实付与按价表估算。并行时成本累加，墙钟按真实起止时间计算。额度套餐的边际实付与 API 估价分栏，无法核验的成本标缺失。

实际计时按运行器的起止点分别展示。切换轨覆盖容器就绪后的原生操作、阶段检查和终验。四个保留工程可测候选运行及其后的外评阶段。两个公开工程记录从容器准备好到候选退出，SWE 的候选阶段还含准备与补丁导出。从 element-web 首题起，另用 Docker 启动与退出事件测量原补丁评分容器的实际时长。镜像取得则用原拉取或缓存导入回执的起止时间单列。镜像取得耗时（`docs/plans/logs/three-way-swe-results.md#原题镜像取得耗时`） 表中分别给所有终态和按时通过子集的可测分母及中位数，便于识别提前终止对耗时的影响。实际运行与独立验收耗时（`docs/plans/logs/three-way-formal-usage.md#原生交互实际运行与独立验收耗时`）

## 5. Token 预算、工程难度与大规模运行

Token 充足时优先回答两个问题：加大预算之后能多做成哪些工程？在同样的交付质量下，哪家少读了重复上下文、少返工、交付更快？保留首版作为固定回归集，增量投入依次用于不同仓库的新工程、配对预算实验、同模归因。给同一道简单题增加几十次重跑，主要改善的是对该题随机性的估计。

### 5.1 在开跑前算清整轮需求

下表保留开跑前的**排期假设**，额度按整次运行累计的逻辑 token（输入含缓存，加输出）计算。250k、600k、3M 分别对应一道仓库题、一整组切换和含主控及 worker 的完整工程。正式运行使用各题已冻结的墙钟上限。

| 题型（每个模型） | 单次假设额度 | 首版 trial | 首版额度 | 扩展版 trial | 扩展版额度 |
|---|---:|---:|---:|---:|---:|
| 仓库级编程 | 250k | 180 | 45M | 120 题 × 3 家 × 1 = 360 | 90M |
| 多任务切换 | 600k | 216 | 129.6M | 24 组 × 2 条件 × 3 家 × 3 = 432 | 259.2M |
| 大型工程 | 3M | 54 | 162M | 18 项 × 3 家 × 3 = 162 | 486M |
| **主实验合计** | | **450** | **336.6M** | **954** | **835.2M** |

两模型合计首版 900 条、673.2M 假设额度，扩展版 1,908 条、1,670.4M；96 条校准的排期算例为 73.8M。用户指定整场运行无总费用或 token 硬上限，这些乘积仅用于资源排期。以下复用数量按单个模型计算。扩展版包含首版。若两阶段的题、profile、预算和协议一致，已有 450 条可复用，净增 504 条、假设额度 498.6M。模型或协议发生变化时，旧结果按原版本归档。按同样假设，48 条校准另需预留最多 36.9M（18 × 250k + 24 × 600k + 6 × 3M）。三方联通、预算曲线、同模对照、公共故障复跑及使用模型的验收器另设预算科目。每个科目同时登记 token、美元和可用时段；对受 TPM/RPM 限制的网关，用实际并发分别估算排期。

**校准表怎么填。** 按产品和题型保存实际输入、输出、缓存、合计 token、美元、墙钟时间、是否触顶，以及触顶时通过的里程碑。报告观察到的中位数、范围和原始点。校准工程每家只有两次，若大量样本触顶，先在校准集中追加较高预算的配对试跑，再估计长尾需求。预计支出用各层计划数乘校准实耗均值；最坏情况按上表的限额乘法计算。Token 和金额分别核算，缓存折扣、输出价格和不同模型分词都会改变两者的关系。

**本轮校准实耗。** 96 席至少使用 195,836,091 个逻辑 token，按冻结网关价表估算至少 16.575153 美元，92 席用量完整。仅 12 席大型工程已占 154,917,710 个 token。按模型、产品和题型分别把校准席均值乘以正式席数，900 席对应约 17.92 亿 token 和 151.81 美元的排期情景。工程校准每种产品与模型只有两道题，分别限 15 和 45 分钟，正式六题均限 90 分钟。实际支出随正式题的难度、时长和缓存命中而变。96 席逐点用量与 900 席情景计算（`docs/plans/logs/three-way-calibration-budget.md`）

### 5.2 请求级记账和并发控额

| 记账项 | 统一口径与检查办法 |
|---|---|
| 输入与输出 | 保留 provider 原始 usage，再映射为互斥的未缓存输入、缓存读取、缓存写入和总输出。当 provider 报的是已含缓存的总输入时，按其口径拆分再相加；reasoning 若已包含在输出，只作明细。用带缓存与推理的固定请求校验重复计数。 |
| 归属与重试 | 每个实际发往模型的请求绑定 run、trial、角色、父调用和 attempt。流式分片按请求结算一次；确实发出的第二次请求另计。主控、worker、压缩摘要、内部验收和失败重试计入该产品。外部裁判和环境复跑另记，保留整场总支出。 |
| 丢失 usage | 流断开或进程被杀后仍可能产生费用。以网关或 provider 用量记录对账；缺失时保留已知下界、预留上界和未知标识。报告用量覆盖率，缺量 trial 的验收结果仍保留。 |
| 并行与全局限额 | 派发前原子预留本请求输入与最大允许输出，同时占用 trial、批次和全局余额；流结束后用实耗结算并释放差额。子 worker 继承 trial 身份。无法观察或限制子请求的配置先做计量诊断，不能据此宣称达成严格等 token 对照。 |
| 上下文窗口与重复读入 | 分开记录单次请求峰值输入和所有请求累计输入。工具返回的日志进入下一轮模型输入时才进入 token 账；原始日志字节数另记。保留缓存命中率、压缩次数和各角色费用，用于解释成本差异。 |

工程预检用合成 trace 覆盖普通成功、缓存命中、并行抢占余额、SSE 中断、重复事件、worker 重试和超时六类以上路径。逐请求加总必须能还原 trial，再还原全局总账。wiretap 保存每次请求的用量覆盖状态。失败试跑也进入总账，只有已知样本的花费列作下界。[协议解析](../../../evals/tools/wiretap_proxy.py) · [汇总实现](../../../evals/tools/triage_engine.py)

### 5.3 预算曲线与长工程专项

1. **产品选型跑等金额曲线。** 冻结 6 个工程，按校准后选定的标准金额分别跑 0.5 倍、1 倍、2 倍三档。固定模型、工具、资源和足以覆盖三个档位的墙钟上限；统一告知各家当前预算。每档独立启动，三家每题每模型 3 次，每模型共 162 条。若标准档与主实验完全一致，每模型可复用其中 54 条、净增 108 条。记录先触发的是费用、时间、token 保护上限还是主动交卷。
2. **同模归因跑等 token 曲线。** 选预登记的同模配对子集，按同一 tokenizer、同一计量口径以及低、中、高三档全链路 token 限额比较。跨模型的原始 token 作为描述量；主产品比较同时看实付成本与耗时。每组列出 task 数 × 配置数 × 档位数 × 重复数和可复用条目，以唯一 trial ID 去重。
3. **工程题扩到 18 个独立需求。** 在已有六种工程体裁上，每类从不同仓库补足三个案例，覆盖强串行诊断、可并行实施及跨组件集成。加入需要跨越多轮阅读和上下文压缩的项目：例如先定位存储一致性问题，再升级兼容旧数据，最后用旧客户端恢复任务。用固定环境中的故障重放、数据完整性和端到端结果验收。记录压缩前后遗漏的约束、重复调查和协调耗时，避免把故意灌入无用日志当作工程难度。
4. **看每加一档换来了什么。** 每家按档给完整交付数、预算耗尽数、累计费用、墙钟和逐工程增减。记录预定义里程碑时保存工件快照，运行完成后在外部盲验，可估计“首次观测到可交付产物”的成本区间；不在运行中反馈隐藏测试结果。最终评分始终使用正式交付工件。通过率相近时比较达成相同质量所需的成本；结果交叉时保留整条曲线。
5. **扩大覆盖还是增加重复。** 冻结正式集前，用校准差异估算配对比较的精度，登记目标与最大规模。若主要差异在仓库或工程类型之间，增加独立项目；若同一工程多次结果翻转，给三家同一子集对称增加重复。按预登记批次评估并公布全部运行，不按中途排名调整对手预算或挑题。扩展题继续使用未参与调优的保留集。

## 6. 从现有代码到可执行试验

| 优先级 | 工程工作 | 验收办法 |
|---|---|---|
| P0 · 运行身份与对账 | 给三个 adapter 独立 profile，写计划清单；按任务/产品/条件/重复编号，恢复执行时只补缺失项。校验 Harbor 子进程退出、实际 trial 和 verifier 结果。 | 模拟缺失 reward、未启动任务、重复重启和进程退出，汇总仍能解释每个计划 ID。对账同时列出计划分母和实收回执数。[Runner](../../../evals/tools/run_differential_harbor.py) · [汇总逻辑](../../../evals/tools/triage_engine.py) |
| P0 · 计量与隔离 | 外部控制器统一总费用、墙钟、进程树和并发上限；预算耗尽时停止新请求并结束相关 worker。清理资源限定在本 run，原始追踪限制访问，展示前移除凭据和敏感 payload。 | 三家逐一验证工具调用、usage、缓存、结束、超时、进程清理。不同 CLI 的 turn cap 能力需逐项对照，冻结的运行器按本次任务身份清理资源。[Runner](../../../evals/tools/run_differential_harbor.py) |
| P1 · 工作流驱动 | 实现任务创建、发送用户事件、选中任务、切换、恢复、采集最终工作区的薄适配层；签入固定版本的 adapter。 | 三家完成同一组 A/B 校准题并重启恢复。把原生会话 ID、事件交付时间和人工操作落盘。 |
| P1 · 独立评分 | 干净环境应用快照或补丁；加载外部测试、运行正向执行检查、核对版本和最终工件摘要。工程题按同一 rubric 输出结果。 | 空提交与故意破坏的集成提交失败；参考解通过；重复验证同一工件结果一致。 |
| P2 · 调度与报告 | 冻结任务与 profile，随机化区块顺序；生成三张成绩表、配对明细、失败分类和可复核的成本账。 | 任取一条记录可追到起始快照、产品身份、最终工件、原始验收输出和费用；可用留存结果重新生成成绩表。 |

本地已有 FrontierHarness 缓存、差分脚本及三方命令预演记录。原生 smoke 和 Work seeded-defect 测试可用于验证评分与失败路径。当前校准结果及正式试跑覆盖情况见[执行记录](../logs/2026-12-01-three-way-eval.md)。之前的采样器运行由人工停止，官方 verifier 没有最终 reward，可作为超时与误报完成的回归样本。历史 smoke 记录（`reports/evaluations/frontierharness-v1.1/KIANA-SMOKE.md`） · [验收机制测试](../../../crates/kiana-evals/tests/work_d3_seeded_defects.rs)

从仓库根目录执行下面的预演能检查三家命令生成。命令只在临时目录写计划，使用本机已有的 FrontierHarness 题；正式阶段应切换到冻结的任务清单和持久化产物目录。

```bash
python3 evals/tools/run_differential_harbor.py \
  --dataset "$HOME/.cache/harbor-eval/frontier-harness-eval-v1.1.0" \
  --data-root "$(mktemp -d)" --run-id three-way-preview --env-file "" \
  --agents kiana,codex,claude-code --task cancel-async-tasks \
  --k 1 --concurrency 1 --dry-run
```

本机正式运行凭据配置路径是 `$KIANA_EVALS_DIR/eval.env`。现有 runner 给 Kiana、Claude Code 读取 `ANTHROPIC_AUTH_TOKEN`，给 Codex 读取 `OPENAI_API_KEY`。启动时检查变量存在以及网关鉴权、路由和计量；清单只记录凭据引用名。两种协议均已取得真实鉴权响应。

## 7. 执行顺序、预算与交付物

1. **离线准备。** 题库作者拆出校准集与保留集，冻结起始快照并验证参考解。适配器维护者完成 P0，记录 CLI 版本、二进制 SHA-256、适配器树摘要（含未提交内容）、模型路由及能力表。
2. **三方联通。** 各家跑真实工具任务，核实读写、流结束、子请求和用量。网关价表估算与实付分列，缺失时保留状态和已知下界。
3. **校准。** 各模型跑 48 条，共 96 条校准 trial，查看题目区分度、故障和三家成本分布。冻结主实验各题型墙钟、专项实验的单题费用上限，事先记录金额、分钟数、并发数和允许的公共故障复跑数。若某配置普遍触顶，调整后重新冻结，记录理由。
4. **预算决策。** 若单独开启等金额专项，每模型按首版规模估算的模型费上界为 `180 × Agent单次美元上限 + 216 × 切换整组美元上限 + 54 × 工程单次美元上限`。另列校准、同模对照、消融、获准的环境复跑、存储与算力开销。本轮用户明确指定整场无总额度上限。各题的比较档位、超时、计量和磁盘余量仍独立执行；未知单价保留为未知。若以后为某次运行指定全局上限，调度器应在触达时停止派发并保留已完成记录。
5. **盲测与归因。** 冻结清单后分批运行三家，监控基础设施健康与余额。正式盲测收齐并封存结果后，再对预登记的任务子集跑思考档位配对和消融；对事后挑出的失败案例标记“探索性复盘”。
6. **出报告。** 独立验收者核对每条计划记录、缺失值、分母和 artifact digest。发布三张场景表、逐题矩阵、三方差值、成本账、异常与复跑清单、失败案例和复现说明。附上已知限制，包括公开题潜在记忆、模型服务漂移、未实现的产品能力、六个工程的外推边界。

建议每轮保留下列交付物，名称为计划约定。对外报告使用脱敏副本，完整模型交互和隐藏测试保存在相应权限的目录。

| 交付物 | 最小字段 |
|---|---|
| protocol / task manifest | 协议版本、套件、task ID、源修订版、起始快照、用户事件、验收器摘要、预算、预定比较、重复次数 |
| product profiles / run manifest | 产品版本与二进制摘要、模型实际身份、推理设置、工具能力、网关版本、价格来源、计划 trial ID、调度顺序、费用与 token 档位、计量口径版本 |
| trial records | 计划 ID、终态、起止时间、触发事件、人工介入、最终产物摘要、强制断言结果、独立 reward、原始与归一化 usage、cost、重试关联、费用覆盖率、先触发的限额 |
| report / reproduction | 三张主表、样本分母、逐题配对、区间、成本时间、错误分类、原始证据索引和按原工件重跑验收的命令 |

**本轮完成条件。** 计划 ID 全部对账；三家在每个场景都有运行证据或明确缺口；独立验收与成本数据可追溯；局部未覆盖的能力与未运行的对照在报告中可见。若仅完成校准，交付校准报告，正式榜单保持待测。

## 8. 本轮冻结清单与复算入口

| 正式轨道 | 冻结任务与样本 | 主测条件及运行资料 |
|---|---|---|
| 仓库编程 | SWE-bench Pro V2，6 个仓库各 10 道正式题，另有 6 道独立校准题 | 每格 50 分钟。每题先验证参考解与空提交，再分别验收三家在两种模型下的补丁。[66 个任务 ID 与源码修订版](../../../evals/suites/swe-pro/selection.json) · 调度清单（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/protocol.json`） |
| Work 切换 | 4 类场景各 3 题，串行与交错各运行 3 次 | 每格 15 分钟。主测在阶段验收失败时停止；另有 48 格持续投递实验。正式题面与验收器摘要（`$KIANA_EVALS_DIR/datasets/work-switch-formal-20261201/manifest.json`） · 432 格正式计划（`$KIANA_EVALS_DIR/runs/work-switch-formal-high-dec01-a/plan.json`） |
| 大型工程 | DVC、Dask 两个公开版本演进，DiskCache、NetworkX、TinyDB、Click 四个保留工程，各运行 3 次 | 每格 90 分钟。公开题报告目标和回归测试，保留题报告分项外部验收。DVC（`$KIANA_EVALS_DIR/runs/evo-dvc-high-formal-dec01-a/plan.json`） · Dask（`$KIANA_EVALS_DIR/runs/evo-dask-high-formal-dec01-a/plan.json`） · 四个保留项目（`$KIANA_EVALS_DIR/runs/heldout-engineering-high-a/plan.json`） |

从仓库根目录执行以下命令可在临时目录重建 900 格账本与中文快照。它只读取本机留存的计划、回执和验收工件，不产生模型调用。

```bash
eval_report_dir="$(mktemp -d)"
python3 -B evals/tools/formal_report.py \
  --second-public evo-dask-high-formal-dec01-a \
  --json "$eval_report_dir/formal.json" \
  --markdown "$eval_report_dir/formal.md"
```

阅览本轮结果时，从[三方执行记录](../logs/2026-12-01-three-way-eval.md)可对照每个场景和模型下的三家结果。历史分项工件包括正式进度（`docs/plans/logs/three-way-formal-live.md`）、配对差值（`reports/evaluations/formal-900-paired-2026-12-01.md`）、工程分项（`reports/evaluations/formal-engineering-deliverables-2026-12-01.md`）、成本与墙钟（`docs/plans/logs/three-way-formal-usage.md`）及校准结果（`docs/plans/logs/three-way-calibration-live.md`）。这些工件在生成时各自记录采样时间。六个工程的主表已封存，公开工程另有一张逐席对照表，可比较三款产品怎样向用户描述完成情况、官方测试验证了哪些结果。六个工程三方正式成绩（`docs/plans/logs/three-way-engineering-final.md`） · DVC 与 Dask 的交付声明和验收（`docs/plans/logs/three-way-public-delivery-final.md`）

本轮 12 道切换题均通过 Python 命令和隐藏 JSON 输入验收，初始工作区含一个程序及最多两份数据文件。它们能测量规则恢复、现场变化及对前一项交付的保护。文档协作、图形界面切换和多日停顿尚缺同类实测。六个大型工程均为 Python 项目，报告的跨语言覆盖来自 SWE-Pro 仓库轨。在 60 道正式 SWE 题中，23 道仅登记了修复目标，Flipt 与 Navidrome 各占 10 道。逐仓目标与回归覆盖（`docs/plans/logs/three-way-swe-results.md#冻结题目的目标与回归测试覆盖`）

432 次 Work 试次的原回执共核实 1,205 个已投递提示和 1,477 次原生 CLI 启动，另有 91 个阶段因之前的检查点失败而未投递。不同 CLI 可在同一进程内处理多个操作，真实用户的手动操作数未采集。按产品、模型和任务顺序的操作数（`docs/plans/logs/three-way-work-stages.md#实际投递与原生-cli-操作`）

Kiana 原生 Work 消融已完成独立预登记，安排在 900 格正式主表封存后执行。清单绑定 288 个切换和 72 个工程身份、各自的主测来源、工具权限和交替的臂顺序。登记时已能看到主测部分结果，新增臂尚无候选调用。分析委派时将核对实际子请求的模型与思考档位。[消融条件及复现命令](../../../evals/suites/engineering/heldout/ablation-design.md) · [360 个消融身份](../../../evals/suites/engineering/heldout/ablation/registration.json)

在仓库根目录执行 `python3 -B evals/tools/seal_formal.py --data "$KIANA_EVALS_DIR"` 可查看仍待处理的原试次。加 `--publish` 后，封存器再次读取原始证据，核对 900 个固定身份、计划和回执摘要，并检查 DVC、Dask 各自的 18 个候选均有评分器终态。具名技术剔除需要逐题指定独立复核文件。完整结论保存在 `$KIANA_EVALS_DIR/reports/formal-900-sealed/`，重复执行会验证已封存的同一份结果。[封存入口](../../../evals/tools/seal_formal.py) · [凭据校验](../../../evals/suites/engineering/heldout/ablation/primary_gate.py)

最终报告由 `kiana-eval-final-publication-dec02.service` 等待原 900 席封存与 360 份消融回执。发布时从封存主账重算三方各轨同题差值及用量，从登记和原回执重算 Kiana Work 的切换与工程贡献。两组各有独立分母。费用保留网关估价下界、计量覆盖与实付缺失。报告、机器表、冻结价表及来源摘要一并写入 `$KIANA_EVALS_DIR/reports/three-way-final-1260/`。[三方执行记录](../logs/2026-12-01-three-way-eval.md) · [最终出版器](../../../evals/tools/three_way_final.py) · 当前等待项（`$KIANA_EVALS_DIR/jobs/formal-then-work-ablation-dec01/final-state.json`）

### 从原工作区重放独立验收

以下两个案例可在保存评测数据和原 Docker 镜像的机器上直接重放。容器从标准输入读取冻结的评分器，只读挂载候选最终工作区，并在临时目录中执行隐藏测试。重放只验证此时的工件质量。交付时间、会话切换与模型档位仍以原试次记录为准。

```bash
replay_work_grade() {
  local trial_image="$1" trial_workspace="$2" trial_grader="$3"
  shift 3
  docker run --pull=never --rm -i --network none --read-only \
    --cap-drop ALL --security-opt no-new-privileges --user "$(id -u):$(id -g)" \
    --pids-limit 256 --memory 2g --cpus 2 \
    --tmpfs /tmp:rw,exec,nosuid,nodev,size=768m,mode=1777 \
    --mount "type=bind,src=$trial_workspace,dst=/workspace,readonly" \
    --workdir /workspace --entrypoint python3 "$trial_image" \
    -IB - --workspace /workspace "$@" < "$trial_grader"
}

eval_store="$KIANA_EVALS_DIR"
switch_run=work-switch-formal-high-dec01-a
switch_trial="$eval_store/runs/$switch_run/${switch_run}__alert-levels__m1__r1/kiana/switch"
replay_work_grade "$(jq -r .image "$switch_trial/receipt.json")" \
  "$switch_trial/workspace" "$eval_store/datasets/work-switch-formal-20261201/alert-levels/grader.py" --phase final

eng_run="$eval_store/runs/heldout-engineering-high-a"
eng_trial="$eng_run/trials/03838f7d07371946daee1e1dac4e88b57abe8d61dda061ce15449b95fa69dade"
replay_work_grade "$(jq -r .image "$eng_run/plan.json")" \
  "$eng_trial/actor/workspace" "$eng_run/projects/diskcache/grader.py"
```

切换案例是 DeepSeek 下 Kiana 的 `alert-levels` 第一轮交错运行，重放结果为 8/8，退出码 0。工程案例是同一模型下 Claude Code 的 DiskCache 第二轮，重放结果为 6/7，恢复时跳过过期记录的检查失败，退出码 1。两次重放的每个检查 ID 与判定均与原始 JSON 一致。切换终验记录（`$KIANA_EVALS_DIR/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__alert-levels__m1__r1/kiana/switch/receipt.json`） · 工程终验记录（`$KIANA_EVALS_DIR/runs/heldout-engineering-high-a/trials/03838f7d07371946daee1e1dac4e88b57abe8d61dda061ce15449b95fa69dade/external_grade.json`）

公开版本演进的重放使用 SWE-EVO 原版评分器及其独立 Python 环境。下面的命令校验原补丁和评分入口的摘要，在新目录重评 DVC 3.12.0→3.13.0，再比较两份官方 JSON。需要本机保留的评测数据、Docker 和原 DVC 评分镜像。

```bash
(
  set -e
  eval_store="$KIANA_EVALS_DIR"
  dvc_run="$eval_store/runs/evo-dvc-high-formal-dec01-a"
  dvc_trial=evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r1
  dvc_replay="$(mktemp -d "$eval_store/jobs/dvc-grade-replay.XXXXXXXX")"
  grader=evals/suites/engineering/swe-evo/verify.py
  patch="$dvc_run/$dvc_trial/candidate.patch"
  score="$dvc_run/$dvc_trial/scored.json"
  jq -e --arg sha "$(sha256sum "$patch" | cut -d' ' -f1)" '.patch_sha256 == $sha' "$score" > /dev/null
  jq -e --arg sha "$(sha256sum "$grader" | cut -d' ' -f1)" '.files["verify.py"] == $sha' "$dvc_run/plan.json" > /dev/null
  "$eval_store/venvs/swe-evo-official/bin/python" -B "$grader" \
    --checkout "$eval_store/datasets/swe-evo-9b83d5a" --dataset "$eval_store/datasets/engineering-public-reserve-b" \
    --instance iterative__dvc_3.12.0_3.13.0 --patch "$patch" --output "$dvc_replay/official" > "$dvc_replay/result.json"
  cmp "$(jq -r .grade.report "$score")" "$(jq -r .report "$dvc_replay/result.json")"
)
```

该案例取 DeepSeek 下 Claude Code 的第一轮提交。原验收与重放均为升级目标 19/33、既有回归 44/44。逐名核对 77 个测试均一致，两份官方报告的 SHA-256 均为 `b6ac60951338854fe777c1f1a2660402f71bb8352edf4a3a7c2e3fc09aefa314`。原评分（`$KIANA_EVALS_DIR/runs/evo-dvc-high-formal-dec01-a/evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r1/scored.json`） · 重放官方报告（`$KIANA_EVALS_DIR/jobs/dvc-grade-replay.etBC49HW/official/logs/run_evaluation/candidate-da15c77fc51018c3/candidate-da15c77fc51018c3/iterative__dvc_3.12.0_3.13.0/report.json`）
