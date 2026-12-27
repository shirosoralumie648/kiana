# Work 团队、任务和项目交付

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 私人管家、团队助理、角色协作、流程执行、项目验收和本机邀请 |
| 维护模块 | `kiana-session/src/personal_home/team`、`kiana-coding-agent/src/app/work_tui`、`kiana-server/src/daemon/desk` |
| 最后核对 | 2026-12-28 |
| 使用入口 | [组队和交付指南](user/work-teams.md) · [团队文字步骤的资料写作](user/team-evidence.md#资料写作) · [终端](09-terminal-ui.md) · [本机网页](user/personal-desk-web.md) |

## 产品决定

用户可以一直面对同一个 Personal PM。简单任务交给一个成员，重复的协作保存为一条带依赖和验收点的流程，需要操作真实工作区的步骤交给项目现场。一份需求可以先形成方案，经用户修改再发往项目。项目的 Work、Run 和独立检查决定是否交付。用户看报告时能沿工单回到真实证据。

参考 [TRAE 的 Agent Team 发布说明](https://forum.trae.cn/t/topic/612649)、[官方体验任务](https://forum.trae.cn/t/topic/612674)和[公开操作示例](https://www.woshipm.com/ai/6510166.html)，提取了组队、角色带教、流程复用、任务总览、交付空间及节点确认这些用户动作。下面是 Kiana 自己的行为约定。运行时无需 TRAE 账号、客户端、模型或服务。

| 用户需要 | Kiana 的选择 | 明确边界 |
| --- | --- | --- |
| 在私事和工程之间切换 | 私人管家按显式主题取回相关记忆。每个团队有独立助理和成员对话 | 团队助理只推荐已定义的角色或流程。用户确认后才创建任务 |
| 管理长期项目 | 保持团队配置和多次任务历史，现场沿用项目章程、依赖、版本核对和项目 PM | 团队负责人无法在管理目录里代替项目执行工具或确认验收 |
| 给 Agent 分工 | 设置职责、标准、资料、带教人和项目工具上限。单聊、带教和正式交付分别构造上下文 | 单聊和文字交付的工具列表为空。启用资料写作的文字步骤只带勾选要点片段。项目任务仍受项目端策略约束 |
| 把协作固化为流程 | 图形或表单编辑，依赖汇合、评审返工、人工检查点及有限重试 | 手动、每日及本机项目验收事件。宿主退出后暂停调度 |
| 邀请他人参与 | 分享一位成员的带教入口，或只允许发起选定的文字流程 | 本机临时链接，访问范围与工作台所有者分离。没有常驻组织账号或公开云服务 |
| 换设备工作 | 终端 `/web` 同时打开同一台主机的工作台。远端可按[现有方式](user/personal-desk-web.md#让另一台电脑访问同一位管家)访问该主机 | 账号频道仍按[既有协议](15-personal-pm-and-work-architecture.md)交接项目。完整团队记录不会自动复制到远端 |

## 为什么这样分工

例如“让相册项目下周支持离线导出”。先把需求范围定下来，交互设计和技术方案可以并行。质量负责人读完两份交付后提出验收条件。若技术方案有误，只重做相关分支和汇总。得到你认可的方案后，再由项目现场在自己的目录里执行，拿回有版本和检查结果的回执。单纯核对一个文件时，直接委派一名成员就够了。

[研究索引](reference/agent-paper-index.md)里有四个问题直接影响这里的设计。下表把论文中的研究对象、Kiana 的具体选择和能检验它的场景分开。

| 研究线索 | Kiana 的选择 | 能用什么场景验证 |
| --- | --- | --- |
| [Towards a Science of Scaling Agent Systems](https://arxiv.org/abs/2512.08296v3) 比较可拆分任务、串行任务和协调开销 | 用户按需使用单次委派或流程。流程只并发执行依赖已满足的步骤。项目接单后另行判断是否需要 Project PM | 观察两个独立分支同时工作，汇总等待两份输入。核对短任务直接执行、长期任务先产生项目计划的两条路径 |
| [MetaGPT](https://arxiv.org/abs/2308.00352v7) 研究角色专业化与结构化交接 | 职责、交付标准和前置产物写入流程。每个步骤只取直接上游的交付和获准使用的材料 | 把识别串分别放进预算资料、行程资料和私人聊天，核对每个成员实际收到的请求 |
| [Magentic-UI](https://arxiv.org/abs/2507.22358v1) 分开讨论协同规划、动作授权和答复核验 | 采用团队提案、批准工作方案、授权现场接单和确认最终交付分别记录。操作绑定到用户看过的配置或工单 | 打开旧的运行窗口后从另一端修改分工。旧窗口应保留草稿且不派工。预览后变更工单也应阻止现场执行 |
| [MAST](https://arxiv.org/abs/2503.13657v3) 区分系统设计、成员协作和任务核验方面的错误 | 保存分支版本、评审意见和失败原因，限制返工次数。项目工单还需要独立检查 | 模拟审稿人退回行程或执行者声称完成但文件不符合规则。前者保留预算，后者不能取得已验收回执 |

流程里的“项目经理”是分工角色，只能处理获准的材料。项目现场的 Project PM 由[项目路由](../../crates/kiana-session/src/subagent/task_tool/engagement.rs)决定。持续性描述、较多验收项、已有项目治理记录和用户偏好等会影响选择，详见[路由规则](15-personal-pm-and-work-architecture.md#路由如何决定)。流程角色的名称不授予项目权限。

以上案例检验执行路径和边界。要判断某个模型是否受益，应当固定模型、任务和预算，比较一次直接委派与团队流程的验收通过率、总耗时、重做次数、人工确认次数及用量。

## 管理技能与分工

管理层的数量不随交付物数量增加。主 PM 把一个结果交给一位主责人。确有独立成果时，贡献者并行，汇总人也承担其中一份交付。Sub-PM 只协调指定工作包，新增协作者直接返回原负责人。用户可以保留决策权，项目验收仍由现场处理。[操作示例](user/work-teams.md#按交付物组队)涵盖单人、多人和工作包扩展。

这套设计借鉴 PMI 对[团队职责、阻塞和变更管理的说明](https://www.pmi.org/-/media/pmi/documents/public/pdf/certifications/new-pmp-examination-content-outline-2026.pdf)和[工作分解结构](https://www.pmi.org/standards/work-breakdown-structures-third-edition)。按交付物分解工作，把协作关系和管理层级分开。人数、接口、权限与确认节点是 Kiana 的产品选择。

| 内置技能 | PM 在什么时候使用 | 可检查的结果 |
| --- | --- | --- |
| [任务形状](../../crates/kiana-resources/src/system_prompt/pmp/pmp-task-shape/SKILL.md) | 先看依赖和共同写入 | 直接做、单人串行、强耦合或独立并行，注明与宿主路由的差异。 |
| [团队章程](../../crates/kiana-resources/src/system_prompt/pmp/pmp-team-charter/SKILL.md) | 组队、复用成员或明确分工 | 每份交付有一名主责人、一项产物和可核对的验收标准。多人汇总由其中一人承担 |
| [工作包拆分](../../crates/kiana-resources/src/system_prompt/pmp/pmp-work-packages/SKILL.md) | 拆分独立成果和交接条件 | 同级输入不相互依赖，保留原负责人和外部交接。复杂串行任务使用常规流程 |
| [进度与阻塞](../../crates/kiana-resources/src/system_prompt/pmp/pmp-flow-control/SKILL.md) | 分配前核对在手任务，跟踪实际交付 | 展示等待什么、谁负责、需要谁决定以及影响几项直接下游 |
| [变更与验收](../../crates/kiana-resources/src/system_prompt/pmp/pmp-change-control/SKILL.md) | 新增工作、受阻上报、自动评审和返工 | 原授权保持不变，返工保留不受影响的分支，文字确认与项目验收分开 |
| [风险登记](../../crates/kiana-resources/src/system_prompt/pmp/pmp-risk-register/SKILL.md) | 建立或复核 Work | 三个风险的触发信号、处置办法和当前状态。 |
| [干系人沟通](../../crates/kiana-resources/src/system_prompt/pmp/pmp-stakeholder-comms/SKILL.md) | 交接或遇到阻塞 | 报告影响、证据和用户需要决定的事项。 |
| [估算与预算](../../crates/kiana-resources/src/system_prompt/pmp/pmp-estimate-budget/SKILL.md) | 启动前和规划后 | 轮数与 token 上限，剩余不足时暂停。 |
| [收尾复盘](../../crates/kiana-resources/src/system_prompt/pmp/pmp-retro/SKILL.md) | 结束或归档 | 最多三条经验，每条引用一份经宿主验证的回执。 |

[资源装配](../../crates/kiana-resources/src/system_prompt/pmp.rs)在构建时嵌入固定的 `SKILL.md`。通用主 PM 和 Sub-PM 的[角色契约](../../crates/kiana-resources/src/system_prompt/layered.rs)各取管理技能的首条操作规则，使常驻提示保持简短。个人工作台按用途选择详细步骤。组队时读任务形状、团队章程、工作包、估算与风险，调整分工时可读取全部九项。跟进交接时取进度、变更、沟通与复盘。普通成员单聊、一般文字生成与私人话题不自动附加。项目侧[单包计划](../../crates/kiana-session/src/subagent/task_tool/sub_pm.rs)关注执行方式、拆分、预算、风险、沟通和变更，显式 Sub-PM 再加团队章程。模型不会为此获得文件读取、项目操作或再次委派的能力。

### 派工前怎样判断需要几个人

个人工作台的 `dispatch_project` 要求每个项目写清目标 `objective`、交付形式 `deliverable`、明确排除的工作 `out_of_scope` 和验收条件 `acceptance_criteria`。没有排除项也要给空数组。可选的 `sources` 列出建议先读的来源，不授予读取、运行命令或访问设备的权限。缺项时工具让 PM 补齐，用户不会收到半张派工卡。确认后的任务书会进入项目 Work 头部，历史任务保持原有约定。用户原话由宿主自动附带（时间、出处、超长时的连续截取和范围），管家只补事实，不替用户加要求或写解法。

先迁移数据库再改接口时，由一位执行者顺序完成。共用写入范围的改动也由一人负责。两个互不依赖的本地项目可以在同一张卡中列出各自的交付边界，用 `parallel` 附加一至三份独立任务书。卡片展示拆分理由和宿主判断。确认后整组一起入队，执行前仍需核对项目路径、Git 工作树和依赖。共享工作树应改用单人串行，或先准备独立的工作树。只有能独立验收的事项才值得增加人手。

### 预算、风险和收尾

新建的项目 Work 在账本的 `control.management` 保存预算、风险和复盘。`/work status 1` 可以查看第 1 项 Work 的状态。没有管理字段的历史 Work 保留原有行为。风险登记跟踪验收条件缺失或执行失败、缺少独立证据、达到预算上限，每条都标明何时处理。

直接任务初始上限是 10 轮和一份 `workEngagement.projectPmBudget`，复杂项目是 40 轮和四份预算。规划和执行共用预算。显示的 token 来自模型用量记录，单次请求返回时可能已超过上限。剩余预算不足时，PM 会停下并询问用户。用户可通过 `/work set-budget 1 20 30000` 将第 1 项 Work 的总上限改成 20 轮、30,000 token。修改总量保留已用额度和原有审批要求。

关闭或归档时只保留最近三条有真实凭据的经验。验收时需要同时核对本轮标识、工作区版本和宿主签名。没有有效回执的取消任务不会凭空生成经验。复盘与项目技能使用同一份核验依据，修改技能仍需单独评估和批准。

### 如何使用执行履历

在项目里输入 `/work team history` 可查看本机每个执行者的模型、任务类型、独立验收通过率和最近失败类别。`/work team history export` 输出 JSON，包括 Run、回执编号、耗时、token 和此前返工次数，不带任务原文、工具参数或文件正文。没有独立验收的记录用 `null` 表示。仅有命令执行的工作流用 `host/command` 标记，不归给对话模型。

每次读取都从原账本和签名回执重新核算。项目索引最多引用最近登记的 256 个会话，不保存得分。执行结束后可以查到统计，只有同一项目、同类任务和对应模型的有效验收才进入比较。删除回执或改动签名后，该样本不参与推荐。`/work team history clear confirm` 使本项目旧记录退出推荐，保留原始账本。仅有原始记录、没有履历标记的旧版本不会补填猜测的结果。

PM 先核对权限和用户指定的角色。明确只读的调研任务没有指定执行者时，可在可用的内置 `explore` 和 `reviewer` 中按最近 10 次独立验收推荐。每位候选者都需至少 3 条有效记录。样本不够或最高通过率相同时沿用原选择。执行超时和额度不足归为系统设计问题，明确的交接契约冲突归为协作问题，独立验收失败归为验收问题，其余失败保留未归类。分类仅提供排查方向。

账号 PM 按已登记设备选择，同样先检查项目、在线状态、能力和权限上限。`kiana work pm history <project>` 查看该项目仍保留的有效设备结果，`kiana work pm history <project> clear --confirm` 重置该项目的推荐历史。账号侧只使用已接收的设备回执，不上传本机履历库。用户点名的设备始终优先，离线时不会擅自换设备。

### 主 PM 与 Sub-PM 如何一起工作

- [分工定义与校验](../../crates/kiana-session/src/personal_home/team/staffing.rs)只接受 `name`、`goal`、`lead` 和 `packages`。每项含 `owner`、`output`、`check` 及可选 `brief`。新组一至六项，主责和产物不可重复。单人直接交付，多人有一个汇总步骤。最后一步保留用户确认。`create_flat` 和 `team flat` 是用户明确填写的配置，直接保存，无需模型。
- [受限提议](../../crates/kiana-session/src/personal_home/team/staffing_prompt.rs)使用 `staff` 和 `scope.kind`。`create` 只建议新组。`package` 绑定团队、流程和原步骤，最多增补六个同级输入，并受 16 名成员、16 个步骤和每步 8 个前置的限制。宿主生成标识与依赖，不接受模型直接提交的权限、触发器、任意流程图或替代审批。两者都可只答复、暂不组队。建议必须先保存，不能在采用时连带运行。
- `refine_staff` 按用户选择的答复编号追溯分工。只允许同一范围和配置下已经完成的组队或补人对话。模型拿到至多四轮关联要求、最近答复和最近一版建议中的新增交付。总计超过 24 KiB、任何一轮被删除或配置已变时，要求用户重述。一般消息从空白开始，项目简报不能借补充条件派工。
- 支持手动文字流程，以及手动项目流程中直接交给项目步骤、须经人工确认且没有任何上游现场回执的文字方案。项目方案的下游执行和报告成员不能兼任协作者。原项目、工具、验收条件、方案确认以及站点接单方式均保留。协作者和合并步骤不能层层向下派工。后续增加同级项时沿用原输入，保留原交付的标识、指令、验收、退回目标和下游边。下游自动评审者不能为受评工作包撰写新增输入。复用成员时预览已有资料数量和当前在手数。用户需判断是否允许对方在执行时使用自己的资料。
- 系统用 `part-` 或 `peer-` 加标识符创建交付步骤。每个工作包的标准随 `验收标准 · ` 这一行写在可编辑的步骤要求里。执行时根据冻结的直接前置生成 `inputChecks`，由负责人和人工验收界面共同使用。它不包含上游职责、私有标准和间接输入。手动删掉这一标注后，该项就会从新任务的交接清单中移除。清单帮助核对文字交付，项目检查仍走项目回执。
- [分工与阻塞](../../crates/kiana-session/src/personal_home/team/responsibilities.rs)按任务启动时的角色、当前步骤状态和依赖计算。先列待验收和失败，再按直接等待项数排序。同一团队同一成员的可开工、制作中和项目待回执项计入在手数量。它们反映任务分布，不能证明真实空闲时间。已完成和已停止的分工不再列出。
- [工作包简报](../../crates/kiana-session/src/personal_home/team/checkpoint.rs)用 `checkpoint` 绑定团队、任务和步骤。未追问时由工作台直接展示。追问只允许 `reply`。宿主核对交接状态，过时答复不得替代新进展。删除任务同时删除关联简报。
- [项目现场的 Sub-PM](06-work-pm-lifecycle.md#sub-pm-包)可把多人建议随上报写进原工作回执，最多仍只执行一个预授权 Worker。带多人建议的上报不启动执行者。建议不会自动复制到个人档案。

## 谁维护哪份事实

```mermaid
flowchart TD
    T["kiana work · 原生终端"] --> D["个人工作台 · 单个 PM 会话"]
    W["本机浏览器 /web 或 --web"] --> D
    D --> P["私人管家 · 个人话题与项目进展"]
    D --> B["团队配置及任务记录"]
    B --> A["助理建议、单聊、带教"]
    B --> R["任务 · 冻结分工与依赖"]
    R --> M["文字步骤 · 无工具 Agent"]
    R --> Q["项目步骤 · 本机派工单"]
    Q --> S["登记目录 · Project PM / Worker"]
    S --> C["项目 Work、Run 与独立检查"]
    C --> E["核对工单、版本和检查摘要"]
    M --> H["版本记录、评审与人工确认"]
    E --> H
    H --> N["解锁下游或退回指定分支"]
    V["独立来访链接"] --> G["受限带教建议或文字流程"]
    G --> B
```

- [交互分派](../../crates/kiana-coding-agent/src/app/modes/interactive.rs)只在个人工作台首页、没有初始提示和图片、没有选择经典会话时进入[原生 TUI](../../crates/kiana-coding-agent/src/app/work_tui/mod.rs)。独立 Agent、项目侧 Work 和经典客户端仍走原会话适配。
- [DeskClient](../../crates/kiana-server/src/daemon/desk/local.rs)共享一个 Personal PM 会话、对话版本和一个 Office。终端用 `/web` 启动额外的本机页面，`/web stop` 关闭监听并撤销来访链接。单独启动 `--web` 时由网页宿主启动 Office。[会话单写锁](../../crates/kiana-session/src/workspace_home.rs)仍有效。
- [本地命令](../../crates/kiana-session/src/personal_home/team/local.rs)和[所有者 HTTP 接口](../../crates/kiana-server/src/daemon/desk/work.rs)读取同一份 [Board](../../crates/kiana-session/src/personal_home/team/state.rs)。终端动作和网页 POST 使用相同的 [Change / Action](../../crates/kiana-session/src/personal_home/team/commands.rs)。例如 `{"revision":7,"command":{"action":"start","team":"t-example","flow":"main","goal":"评审交互方案"}}`。动作名用蛇形命名，字段名用小驼峰。提交版本过旧会拒绝，客户端要刷新和重新确认。
- [Office](../../crates/kiana-session/src/personal_home/team/runtime.rs)用独占锁运行调度。短事务内认领，就绪后在锁外执行，返回时再次检查任务、步骤、尝试号和状态。每份档案最多同时发出四个团队文字请求。没有选择模型时不认领文字任务，仍同步项目回执。项目执行有自己的队列和预算。
- 状态轮询通过 `GET /api/work` 和 `X-Work-Version` 避免重复传输未变化的正文。邀请、错误状态仍随轮询返回。Unix [快照缓存](../../crates/kiana-session/src/personal_home/team/snapshot.rs)复核身份、权限和文件元数据，写入始终加锁重读。网页使用 `POST /api/work` 变更，`POST /api/work/template` 预览或导出模板。

## 每次请求带上哪些上下文

团队选择、草稿与浏览位置属于各个客户端。任务、配置、成员历史和管家会话由同一个档案维护。从总览打开任务时定位已有的所属团队。`@团队名/成员名 消息` 只把正文交给指定成员。团队和成员必须同时匹配，不能用个人会话兜底。

查进度时按当前团队全名、团队编号或任务编号筛选。任务快照保留当时的分工，显示名称按当前团队解析。团队改名后旧名不会把旧任务带入后来使用该名称的团队。历史任务还可按编号查询。输入的名称和另一团队的编号有冲突时，返回范围不明确的提示，不提供任务摘要。

| 入口 | 本次可以进入模型的材料 | 不自动追加 |
| --- | --- | --- |
| 私人管家的“团队进展” | 最近六项任务的团队、流程、状态和计数，以及查询范围内最多八个优先分工的负责人、前置名称与阻塞计数 | 职责、成员资料、交付正文、项目原始答复 |
| 主 PM 按交付组队 | 本次请求 | 现有团队资料、项目、私聊与旧建议 |
| Sub-PM 同级分工 | 当前流程目标、原步骤要求、主责与标准、前置和协作项名称、候选人简要职责和在手计数 | 任务正文、项目工具、资料、其他流程和旧问答 |
| Sub-PM 简报 | 本次问题、当前步骤及直接上下游的名称、责任人、阶段、尝试次数和确认要求 | 任务正文、角色资料、其他步骤详情、交付正文和失败日志 |
| 团队助理 | 团队背景、角色职责、流程目标、近期任务摘要、优先分工和当前请求 | 个人话题、成员资料和其他成员的对话 |
| 成员单聊 | 指定成员的定义和资料、团队背景、近期同范围问答 | 其他成员、其他团队、管家的聊天记录 |
| 对话带教或组队 | 带教只提供指定成员的相关规则。设计流程使用剔除资料、工具、项目与自动流程后的结构 | 模型提案不得申请工具、项目或计划任务。用户核对后才持久化 |
| 文字步骤 | 角色、目标、职责、步骤指令、直接前置产物、反馈和有限旧稿。显式沿用交付时，流程起点以及在原起点增补的同级协作者共享选定版本 | 同级分支的私有输入、完整历史、项目目录 |
| 文字步骤 · 资料写作 | 勾选并确认的要点、其引文和来源/版本/字节范围，以及目标、步骤指令和用户无出处观点 | 未勾选的要点、未勾选的资料正文和完整成员资料 |
| 项目步骤 | 约定目标、职责与标准摘要、直接前置的摘要、验收条件、已有项目依赖 | 成员资料库、单聊、个人记忆和自动导出的项目执行者答复 |

[请求组装](../../crates/kiana-session/src/personal_home/team/model.rs)按身份、配置内容和会话种类隔离近期问答。最多取四组已完成问答。[同名成员交替对话的测量](12-validation.md#两个团队有同名成员时)覆盖工作台重启和只更改一位成员的标准。配置变化使旧建议失效。成员资料或用户文字可能被写入交付正文，交付给下游、导出或分享前仍需核对。项目工具上限只用于现场 Worker，文字模型没有工具。一次文字请求限一轮，配置 32,000 token 预算，十分钟超时。

[用产物继续](../../crates/kiana-session/src/personal_home/team/follow_up.rs)只接受来源任务、步骤、尝试号和目标成员或流程。宿主查找同团队已完成任务的当前交付版本，优先取编辑后的确认稿，复制原文并保留出处。只支持同团队的纯文字工作。删除原任务后，已复制到其他任务的内容会保留。删除相关任务才能去掉这些副本。

## 主对话与后台工作分开显示

主对话能否继续聊，和下层是否还有助手在跑，是两件事。会话投影层的 `BackgroundProjection`（[类型](../../crates/kiana-session/src/projections/types/background.rs)、[构建](../../crates/kiana-session/src/projections/builders/background.rs)）分别记录两者：

- `can_continue` 只由主对话当前轮是否结束决定；`main_turn_active` 与后台计数互不替代。
- 从 Fleet 的父子树逐层汇总仍在运行或等待确认的 Agent，按 `agent_id` 去重，单个等待项沿多级只计一次。已完成、失败、取消、交接等终态不计数：完成后数字下降，拒绝审批、重试或取消后不留下幽灵计数。
- 只有当前对话可见且未脱离本次委托的 Work 参与汇总。`detached`、`reference_only`、属于其他会话的 Work，以及独立运行的订阅或服务不拖住父会话。Agent 模式下无 Work 归属的 Agent 按当前对话可见性决定。
- 每条 `BackgroundWorkItem` 带 `agent_id`、`parent_id`、`task_id`、`work_uid` 和层级，客户端可直达对应任务。
- Fleet 或 Work 列表读取失败时 `knowledge` 为 `unknown`，`running` 与 `waiting_approval` 为 `null` 而不是 0，保留 `last_confirmed_at_ms`；`summary` 显示“后台状态未知 · 最后确认 …”或“尚未确认”。
- `summary` 给出“可继续聊 · 2 个助手在跑 · 1 个等你确认”这样的文案。最后一个助手结束时只说明没有后台任务，不替代原有验收与交付结论。
- `keep_in_list` 表示父会话是否应留在有活动的列表：主对话进行中、后台仍有运行或等待项、或状态未知时为真。

当前 `fleet_api` 在变更后观测并缓存最后确认时间（[观测缓存](../../crates/kiana-server/src/daemon/ide/fleet_api/control.rs)），但 HTTP/WS 协议 schema 和终端/桌面列表尚未接入该投影，用户界面入口待后续接线。

## 从目标到可验收的交付

1. [定义校验](../../crates/kiana-session/src/personal_home/team/definition.rs)检查标识、角色、项目、工具、验收条件、触发器、前置依赖及返工目标。依赖必须无环，返工指向已有上游。每个流程 1 到 16 步，每步最多八个直接上游。定义可修改，运行时冻结参与角色、流程、目标和项目绑定。
2. 队列中的步骤必须等全部前置进入 `done` 才能执行。文字步骤经 `working` 交付。项目步骤经 `project` 等待接单、现场问答和独立验收。要求人工决策时进入 `review`。仅生成文字或项目自述完成，均不能代替验收。
3. [评审和返工](../../crates/kiana-session/src/personal_home/team/progress.rs)只使选中步骤及依赖它的后续步骤失效。旧版本会标为 `superseded`，保留原稿和人工编辑稿。自动评审返回 `pass` 或 `revise`。遇到已确认的人工节点、已发往项目的步骤或累计五次尝试时停止自动返工。
4. 暂停阻止新步骤开始。停止会取消本机文字请求并尝试撤销尚未认领的项目派工，已接单的项目需要在现场处理。退出时已认领而无结果的文字步骤进入失败状态，重启后不自动重复发送。待确认和已入队的记录在重新打开时可继续处理。
5. [本机触发器](../../crates/kiana-session/src/personal_home/team/triggers.rs)与新任务一起持久化触发进度。每日按本机日历去重，项目事件记录已观察到的普通验收。跳过启用前的历史和所有团队生成的工单。绑定或约定变更后需核对再启用。队列满时明确提示。

### 项目现场如何交接

[项目交付向导](../../crates/kiana-session/src/personal_home/team/delivery.rs)把用户的真实项目别名、目标、验收条件和工具上限变成三步流程。先确认方案，再派工，最后根据证据写交付报告。用户也能自定义多项目流程。

[团队派工](../../crates/kiana-session/src/personal_home/team/project.rs)先在团队记录里保留工单编号，再按相同编号写入[项目组合](../../crates/kiana-session/src/personal_home/portfolio/teams.rs)。崩溃恢复时复核登记、约定、任务、步骤、尝试、目标、检查和前置编号。沿上游追溯到最近的项目工单，使经过文字汇总的跨项目依赖仍能检查。编号重用或项目变化不能悄悄转派。

项目执行走已有的 `work take` 或启动时显式授权的目录。[终端项目页](../../crates/kiana-coding-agent/src/app/work_tui/projects.rs)和网页复用同一个[现场执行器](../../crates/kiana-coding-agent/src/work_cli/batch/browser.rs)。终端 `F6` 针对一个工单预览，核对对话版本、完整工单、项目约定、上游依赖和两分钟时限，用户确认后才唤起现场子进程。问题、答复与原始结果只在当前界面按需打开。终端内的 `/web` 不继承目录授权。执行者的工具集合取角色上限与原有策略的交集。回执要求真实绑定的项目工单、Work、Run、已接受的生命周期和通过的独立验收。向下游交付的摘要含版本、验收项类型和结果，省略文件路径、测试命令、期望值和现场答复。当前文件是否仍与验收版本一致，另用 `work report` 核对。

## 存储与分享

- `personal-pm/teams.json` 支持独立 v1 和 v2。首次排入限定范围的 `staff` 请求时写入 `planning` 并升至 v2，后续不自动降级。纯手动组队沿用现有结构。每份档案最多 24 个团队、128 个任务、300 条成员对话，同时跟进最多 16 个任务。每团队最多 16 个角色、24 个流程、8 个登记项目。记录接近 24 MiB 时预留 2 MiB，暂停调度新工作并允许清理。损坏、权限不合或不认识的版本拒绝写入，终端仍可使用独立的管家对话。
- `portfolio.json` 在首次成功写入团队工单时才使用 v6。普通 v5 数据保留原契约。详见[数据版本表](08-data-and-memory.md)与[回退说明](13-release-and-compatibility.md#personal-pm-本地数据兼容)。团队文件含私有资料和交付，备份时与 PM 会话一并保护。
- [模板](../../crates/kiana-session/src/personal_home/team/portable.rs)格式为 `kiana.work.team` v1。导入生成新标识，拒绝项目、资料、带教人、工具和自动触发。导出剔除含项目步骤的流程，保留其他流程的文案。分享前检查文本。
- [本机邀请](../../crates/kiana-server/src/daemon/desk/collaboration.rs)只在当前监听器内存中保存凭证摘要和授权范围。最多 12 份，有效期两小时。所有者使用 `/api/work/grants`，来访者单独使用 `/join` 和 `/api/work/shared`。带教只可提交一次建议。流程邀请限一个手动文字流程和一至三次调用，重复请求按标识去重。来访者看不到其他任务。分享交付时需所有者逐次选定已完成任务的一个步骤。
- [来访页面](../../crates/kiana-server/src/daemon/desk/shared.js)接收链接后清除地址中的凭证。关闭网页宿主、团队变更、邀请到期或撤销时失效。使用已授权的本机模型可能消耗配额。邀请本身不会把提交人的身份变成可信组织账号。

## 如何验证

[验证矩阵](12-validation.md)列出可复现命令。新增测试可从以下文件进入。

| 检查 | 覆盖范围 |
| --- | --- |
| [状态机单测](../../crates/kiana-session/src/personal_home/team/tests.rs) | 图校验、并行汇合、返工、尝试上限、绑定、恢复、快照、资料隔离及容量保护 |
| [资料写作单测](../../crates/kiana-session/src/personal_home/team/source_writing/tests.rs) | 要点提取与待核、勾选确认门控、只带勾选片段起草、段落链接与版本重核、反向覆盖及离线对照 |
| [后台投影单测](../../crates/kiana-session/src/projections/builders/background/tests.rs)和 [fleet_api 观测单测](../../crates/kiana-server/src/daemon/ide/fleet_api/control.rs) | 主对话可继续时下层运行/等待计数、多级去重、完成/拒绝/取消无幽灵计数、独立或脱离 Work 不拖忙、断线未知态与最后确认时间 |
| [分工单测](../../crates/kiana-session/src/personal_home/team/staffing_tests.rs)和[端到端](../../scripts/test_work_team_pmp.mjs) | 责任唯一、交接和返工范围、简报只读、过期与撤销、旧档案迁移、无模型手动入口 |
| [本机端到端](../../scripts/test_work_team.mjs) | 本机流式模型、真实派工、临时 Git 项目改文件、检查回执、事件去重、角色权限、受限邀请、产物复用与重启 |
| [浏览器](../../scripts/test_work_team_browser.mjs) | 中文操作、桌面和窄屏、编辑流程、消息和带教、人工确认、多端同时修改时保护草稿、产物下载与协作 |
| [终端](../../scripts/test_work_team_tui.py) | 真实伪终端、无外部终端程序、返回首页、中文输入和窗口变化、跨组指派、定位工单、接力、损坏记录、终端与网页同时使用 |

这些检查不等同于不同模型输出质量、跨设备断网恢复、远程协作组织权限或长期无人值守服务的验收。
