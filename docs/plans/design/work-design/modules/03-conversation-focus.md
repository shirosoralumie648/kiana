# 03 对话前台、焦点与 Work 路由（Conversation & Focus）

> 状态：设计拍板稿。本文每个设计点都给出结论，不列"等待用户决定"项；"未解决风险"只记录残余风险与应对，不是待办表决清单。
>
> 引用约定：正文编号对应文末参考文献；`已核实` 表示核查结果无异常，`修正` 表示已按核查结果改写原说法，`未核实` 条目只出现在附录、不作为任何决策依据。本地代码引用均给出 `crate/文件:行号`。

本模块回答四个问题：用户看到的这一条对话是什么；当前这句话属于哪个 Work；下一轮请求应该看哪个 Work；别处的执行结果回来时，怎样不打断用户、又不会被丢掉。

## 职责与边界

**一句话**：前台让用户始终感觉在和同一个助手说话，同时保证"当前在说哪件事"是明确、可审计、可修复的；它不决定事情本身做到什么程度。

### 本模块负责

1. **唯一时间线**：维护每个会话的追加式 canonical 时间线（现有分支 entry 序列）。消息、`custom` 条目、回执、焦点标记都写在这一条线上，不按 Work 拆成多个聊天窗口。
2. **Work 派生视图**：从时间线 + Work 账本重建每个 Work 的视图（折叠无关段落、标注边界、可展开），用于阅读与审计，不作为第二份真相。
3. **焦点解析**：读当前分支上的焦点标记，结合账本、owner、fork 来源，判定 `Applied / Required / RepairRequired / None`（对应编译器的 `Applied / WorkFocusRequired / ContextScopeUnavailable / LegacyChat`）。
4. **焦点路由**：提供显式切换命令与候选列表；决定谁能写焦点（只有用户显式动作），模型与工具不能写。
5. **返回视图**：A→B→A 时给出"未完成义务、等待你、上次结论、未读回执、过期事实"的确定性摘要，切换本身不产生模型请求。
6. **收件箱与事件栏**：后台任务完成、迟到回执、失败、需要用户拍板的请求进入对应 Work 的收件箱；前台按固定车道呈现，不抢焦点。
7. **证据下钻**：回执携带证据句柄，用户在侧栏/分屏打开证据原文；前台请求不因此回注原始日志。
8. **多端视图**：Work 状态与收件箱多端共享；会话焦点单写者提交；客户端用快照 + 增量同步；"我正在看哪个面板/滚到哪里"是客户端本地状态。
9. **失败可见可修复**：焦点悬空、标记裁剪、owner 不匹配、账本不可读，一律显示修复卡并 fail-closed，禁止静默退回全历史。

### 本模块不负责

| 事项 | 归属模块 | 本模块的边界 |
|---|---|---|
| Work 状态机、验收、关闭/归档 | work-ledger | 只读账本；焦点切换不改变 Work 状态 |
| 消息裁剪、摘要、compaction、attestation | context-compiler | 只提供焦点判定与视图，不拼请求、不裁消息 |
| 何时打断、升级、静默 | human-attention | 只提供候选与车道，打断策略由策略模块决定 |
| 审批的批准/拒绝 | approval-center | 只展示待审批卡片与下钻入口 |
| 回执与证据的生成 | agent-orchestration / subagent | 只消费不可变回执，不生成、不改写 |
| JSONL 落盘格式与迁移 | storage / kiana-json | 新标记必须走 `kiana-json`，旧 entry 不改写 |

### 四个关键区分（本模块的概念地基）

- **焦点 ≠ 执行并发**：焦点只决定"下一轮请求的作用域"和"前台呈现"，不限制其它 Work 在后台跑 Run。系统可以同时做多件事，但不能同时用同一个对话前台说两件事。
- **焦点 ≠ Work 状态**：焦点是会话前台状态（可清除、可切换、随会话走），Work 的目标/状态/验收在账本。清除焦点不关闭 Work。
- **时间线 ≠ 请求视图**：时间线保留全部条目（I2 永不删改）；请求只含当前焦点 Work 的片段 + 基线 + 当前输入（I1）。
- **视图 pin ≠ 焦点**：某个客户端停留在哪个面板、滚到哪里，是本地视图状态，不写会话、不影响作用域；只有显式 `/work use` 或候选点击才写会话焦点。

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

| 类型 | 想法 | 出处 | 本文落点 |
|---|---|---|---|
| 用户提出 | 用户感觉一直在和同一个助手说话；系统实际围绕可持续的 Work 组织执行 | [1] 一句话 | D1 单时间线；D2 单焦点 |
| 用户提出 | 对话层只负责理解用户、呈现进展、操作当前 Work，不作为任务状态的最终权威 | [1] §3 分层表 | 职责边界；D3 账本为权威 |
| 用户提出 | Work Agent 只用来指挥和思考；信息由子 Agent 获取后反馈，必须看时才看原文或代码 | [2] 04:29 | D7 证据句柄与侧栏下钻 |
| 用户提出 | A 晚到的结果还是写回 A，不能把聊天焦点抢回去；只有需要拍板时才打断 | [2] 04:38 | D4 收件箱不抢焦点 |
| 用户提出 | 单一可写 Work owner、引用只读、fork 默认复制成新 Work、显式焦点为首期要求、无焦点不默默回落全历史、自然语言切换后置 | [1] §4 历史裁决 | D2/D3/D6 |
| 用户提出 | 验收标准与证据绑定版本；提交不等于接受；旧 Run 晚到只作历史 | [1] §4 | D7 适用版本；D4 迟到归因 |
| 用户提出 | 先跑通 A→B→A、压缩后的两个模型请求、后台迟到、重启恢复，再谈并行或 Sub-PM | [1] §4；[5] J2 | D5 返回视图；验证 T1/T2/T9 |
| 用户提出 | 不能把 Work 写进文档、挂到 TUI 或有一个入口，就等同于 Work 已经能用 | [1] §1 | 验证要求真实入口证据 |
| 调研新增 | 焦点标记带 `workUid + ownerConversationId + origin + seq`，账本为权威、标记可重建 | [3] §11；[13] | D3 |
| 调研新增 | 后台结果按车道隔离（用户输入 > 前台 > 后台），收件箱按 Work 归属与去重键 | [9]；[8] | D4 |
| 调研新增 | 返回视图按"未完成义务 > 等待你 > 最近活动"确定性排序，零模型调用 | [22]；[23] | D5 |
| 调研新增 | 证据句柄（来源 + 观察版本 + 选择器）与只读下钻视图 | [26]；[27] | D7 |
| 调研新增 | 多端快照 + 增量、单写者租约、read-your-writes | [15]；[14]；[29] | D8 |

## 业界与开源怎么做（对比表：项目/机制/可借鉴/不适用之处）

| 项目 | 机制 | 可借鉴 | 不适用之处 |
|---|---|---|---|
| Claude Code | 统一命令队列，优先级 `now > next > later`，同优先级 FIFO；系统通知进 `later`，注释明确"用户输入永不被系统消息饿死" [9] | 前台车道与优先级；后台结果不能压过用户输入 | 它是进程内 UI 队列，不携带 Work 语义与归属 |
| Claude Code | 后台任务通知、持久化工具输出指针、恢复时的 agentic search [11] | 回执用指针而非全文；恢复交给可复算索引 + 用户选择 | 没有 Work 账本，无法判断"这条结果属于哪件事" |
| Claude Code | `/btw` 侧问共享父级 prompt cache、不写主线；fork 相关实现保留来源信息 [12] | 侧问/下钻不污染主线；fork 保留 `forkedFrom` | fork 是会话树，不是 Work 引用；侧问仍可能被误读为当前任务内容 |
| Claude Code | 并发会话注册表：`interactive/bg/daemon` × `busy/idle/waiting`，跳过 teammate/subagent [10] | 多入口状态呈现；只暴露顶层会话 | 只解决进程发现，不解决上下文隔离与焦点 |
| Codex | ThreadStore：thread 为持久单元；fork 有 `InheritedHistoryVisibility`、`forked_from_id`、`source`、源线程保留（source reservation）[13] | fork 的继承可见性必须显式；源在子历史完成前不能被删 | 没有"对话前台焦点"概念，也没有每 Work 派生视图 |
| Codex | QueueStore：`change_version`、`changes_since(revision)`、`reorder` [14] | 多端增量同步、幂等重排、版本水位 | 面向队列条目，不是消息时间线与 Work 视图 |
| AG-UI | `STATE_SNAPSHOT / STATE_DELTA / MESSAGES_SNAPSHOT`，角色对账，协议版本协商 [15] | 快照 + 增量；角色/状态对账；重连先快照后增量 | 协议层，无焦点、无 Work 归属、无验收 |
| Gemini CLI | 检查点工具（`checkpointUtils`）把恢复点与工具调用绑定 [16] | 恢复点要绑定实际产物，而不是只绑定聊天位置 | 面向单会话恢复，不区分 Work |
| Linear AgentSession | 六种自动派生状态与响应 SLA（首个响应 10s、webhook 5s、30min 可恢复陈旧）[17] | 状态自动派生、超时可见、陈旧可恢复 | 外部工单域；SLA 数值不直接移植到本地交互 |
| Conversations in Space | 24 名用户、5 天部署，线性聊天仍是主要形态 [18] | 前台以线性时间线为默认，不强行空间化 | 样本小，只能作方向性证据 |
| Branchat | N=12 的树状重访研究，初步证据 [40] | 分支/重访需要专门视图 | 不足以支撑把主界面改成树 |
| Mixed-Initiative Context | 6 名参与者、两个 15 分钟任务，SUS 72.08 [41] | 混合主动式上下文选择可被用户接受 | 样本小，不能替代本产品入口级验证 |

## 研究证据（支持 / 反面，分开列）

### 支持本模块设计的证据

- **单一焦点**：Centering Theory 的原始版本只有一个回指中心（backward-looking center）与三种转移关系；"preferred center"和平滑/粗糙转移是后续文献扩展 [19]。这支持"一个对话同一时刻只有一个行动焦点"，但不支持把焦点数量当成理论硬约束。
- **建议而非代劳**：Horvitz 的混合主动式三带决策（用户主导 / 系统建议 / 系统自动）[20] 与注意敏感提醒 [43] 支持"模型可以提议，但不能自动切换"。
- **只在值得时问**：澄清问题的期望完美信息价值（EVPI）框架 [21] 支持"歧义只在信息价值高时问一次"，而不是每轮都问。
- **返回视图需要资格化**：TRACE 的返回视图在可用性 92.6–98.3%、拒绝率 98.4–99.5% 的约束下，三项指标分别提升 22.3 / 18.5 / 27.5 个百分点，代价约 2.3 倍 token [22]。支持返回视图必须有准入条件，不能无条件堆证据。
- **排序三因子**：Generative Agents 用 recency、importance、relevance 组合检索 [23]；本模块把它落成确定性排序键，importance 只取账本字段。
- **切换有成本**：Leroy 的注意残留研究表明任务切换后旧任务的认知残留会拖累新任务表现 [24]；CHI 2008 的受控实验（48 名参与者，81% 为德国大学生）显示被打断后完成时间 22.77 分钟 vs 同上下文 20.31 / 异上下文 20.60 分钟，质量不变但压力、挫折、时间压力与努力感更高 [25]。支持"后台结果不抢焦点"。
- **状态与证据分离**：Semantic Context Handoff 把状态与证据分离后 Pass@1 从 80.0 提升到 86.9，token 少 43%，wall-clock 少 41%，证据平均来自 18.48 步之前 [26]。支持"回执带句柄、正文不必回注"。
- **来源定位可恢复**：Concord 在完整 provenance（来源 id + 观察版本 + 选择器/范围）下 40/40 可恢复，缺失 provenance 的基线为 20/40、15/40、24/40 等，token 少 46.4% [27]。支持证据句柄的字段设计。
- **派生视图**：Noria 的物化视图以数据流增量维护派生结果 [28]；支持"每 Work 视图可重建、可增量失效"，而不是复制一份会话。
- **多端一致性**：会话保证（read-your-writes、monotonic reads 等）[29] 与 local-first 原则 [30] 支持"本地先行视图 + 显式过期 + 单写者提交"。
- **用户输入优先**：Claude Code 的命令队列把系统通知固定放在 `later`，注释写明"用户输入永不被系统消息饿死" [9]；并发会话注册表把顶层会话状态显式暴露 [10]。
- **端到端校验**：端到端论证 [42] 支持"作用域必须在编译器/分发处再次校验，不能只信前台标记"。

### 反面证据与限制（必须正视）

- **对话切分本身不可靠**：Kummerfeld 等在 77,563 条消息上的对话解缠研究，arXiv v2 报告约 80% 的对话存在缺失或多余消息，ACL 版本为 89%（版本差异必须脚注）[31]。这直接否决"首期用自然语言自动识别 Work"。
- **切分指标仍不够好**：DEF-DTS（ACL 2025 Findings）中最好的监督方法 Pk 为 TIAGE 0.265、SuperDialseg 0.185；0.485/0.429 是 GPT-4 标注与 gold 的一致率，不是人类 IAA（人类 IAA 中 TIAGE 为 0.479）[33]。任何"模型判断当前在说哪个 Work"的方案都必须带确认与失败关闭。
- **多 Agent 失败模式**：1,642 条标注轨迹（210 条人工 + 1,432 条 LLM 评审）中失败率 41–86.7%，其中历史丢失 2.80%、对话重置 2.20%、未澄清 6.80%、偏离主题 7.40% [32]。前台若隐式切焦点，等于主动制造"历史丢失/对话重置"。
- **陈旧上下文比没有更糟**：When Retrieval Hurts 中 75.0% 的 Jaccard 是"触发陈旧上下文的样本集"在不同模型之间的重叠（12/16），不是触发内容与当前内容的相似度 [34]；结论是过期证据会主动伤害回答。证据句柄必须在"使用时刻"检查状态。
- **长上下文稀释**：LLMs Get Lost 在 200,000+ 合成对话上平均下降 39% [35]；Lost in the Middle 呈 U 型 [36]。时间线可以全量保留，但请求绝不能全量投影。
- **token 少不等于效率高**：Beyond Token Savings 观察到即使 token 下降，端到端仍可能慢 20–80% [37]。评测不能只看 PM 上下文变短。
- **压缩不能藏最新失败**：The Complexity Trap 支持减少旧工具观察的噪声，但不能推出"只给摘要、隐藏最新失败"会更好 [38]。收件箱必须保留最新失败摘要。
- **MemGPT 的数字不能外推**：其引用数字来自深度记忆检索（DMR）评测，不是多文档问答；只能借"分页/指针"机制 [39]。
- **纯最近优先不足**：只按最近活动排序会淹没"等待你拍板"的旧 Work；TRACE 与注意残留证据都要求把义务与打断成本纳入排序 [22][24]。
- **样本规模限制**：Branchat 仅 N=12 [40]，Mixed-Initiative Context 仅 6 人 [41]，Conversations in Space 仅 24 人 5 天 [18]；它们只用于方向判断，不作为产品验收门槛。

## 设计决策（D1, D2...）

### D1 单一追加时间线 + 每 Work 可重建派生视图

**决策**：每个会话只有一条 canonical 追加时间线（沿用现有分支 entry 序列）；消息、custom entry、回执、焦点标记都写入这条线。前台不按 Work 拆成多个聊天窗口。每个 Work 有一个 `WorkTimelineView`，从"时间线归属 + Work 账本"重建，默认把非当前焦点的段落折叠成一行边界（可展开），但原始条目永不删除、永不改写。请求作用域由编译器裁剪，不由视图裁剪。

**理由**：用户要"感觉一直在和同一个助手说话"；线性时间线可审计、可恢复；派生视图可重建，避免出现第二份真相；折叠只影响阅读，不影响数据。

**依据**：[1] 一句话与 §3；[18] 线性聊天仍是主要形态；[28] 物化视图；[15] 快照 + 增量；[4] I1/I2；[6] 现有投影与 entry 结构。

**反面证据与应对**：长会话阅读成本与中段遗忘 [35][36]。应对：折叠 + 返回视图 + 有界摘要；但请求侧仍由编译器只取焦点片段，原文只在用户下钻时按需展开。Conversations in Space 说明空间化不是主流 [18]，因此不做多窗口主界面。

**被否决的备选**：每 Work 独立会话/独立窗口（破坏"同一助手"体感，跨 Work 通知、审计与恢复全部断裂）；把主界面改成树（Branchat 只有 N=12 的初步证据 [40]，且用户明确要对话体验不变）。

### D2 每会话单值焦点；焦点只约束请求作用域与前台呈现，不约束后台执行

**决策**：每个会话最多一个 `active_focus`（一个 `workUid`）。同一时刻只有一个 Work 拥有对话前台；其它 Work 可以继续在后台跑 Run、产出回执，但不会自动成为前台。焦点切换只由用户显式动作触发（命令或候选点击）。切换本身不产生模型请求，只改变下一次编译的作用域。

**理由**：对话是单线程交互，模型一次只能收到一个作用域（I1）；用户明确要求晚到结果不抢焦点；多焦点会让"当前这句话属于谁"不可判定。

**依据**：[19] 单一回指中心；[9] 用户输入优先、系统消息不饿死用户；[5] 显式焦点为首期要求；[2] 04:38；[3] 同一 Work 串行 Run 的现状。

**反面证据与应对**：多 Work 并行时切换有认知成本 [24][25]。应对：候选列表、零请求切换、返回视图（D5）把切换成本压到一次点击；状态栏明确"焦点不影响后台执行"，避免被误解为系统只能做一件事。用户若在 A 有未审批请求时切到 B，切换仍允许，但结果里必须显示"A 有 1 个待审批"，不阻塞。

**被否决的备选**：多焦点并行（请求无法同时作用域化，违反 I1，且污染判定不可做）；模型自由切换焦点（见 D6，切分误差不可接受 [31][33]）。

### D3 焦点标记 v2：`workUid` 权威、`workId` 兼容、带 `origin/seq`；账本是权威，标记是可重建索引

**决策**：`kiana.work.focus` 的 payload 升到 v2：

```json
{"workId":"7","workUid":"018f...","ownerConversationId":"sess-...",
 "origin":{"deviceId":"dev-...","clientSessionId":"conn-..."},
 "seq":12,"atMs":1764000000000,"policyVersion":3}
```

- `workUid` 是权威标识；`workId` 保留为字符串，供旧读者按会话内数字 id 解析（旧读者忽略新字段，仍能工作）。
- `seq` 在会话内单调递增；同一分支取"最新的合法标记"。
- 解析顺序：当前分支最新合法标记 → 分支完整历史（防投影裁剪）→ 账本中唯一可归属的 Work → `Required`/`RepairRequired`。**不猜测归属**。
- 旧 numeric-only 标记读取时经账本映射到 `workUid`；映射唯一则视为等价，映射缺失/多义则 `RepairRequired`。
- 账本是权威；焦点标记丢失可以从账本 + 最近显式选择重建，重建动作本身也写一条标记（带 `origin`，审计可见）。

**理由**：数字 id 只在会话内稳定，fork/导入/多设备下会碰撞；账本已有 `work_uid`；WORK-DOMAIN-MODEL 已明确要求焦点标记保存 `workUid + ownerConversationId` 并迁移旧数字标记。

**依据**：[3] §7/§11；[6] `ACTIVE_WORK_CUSTOM_TYPE`、`focus_marker_data`、`active_work_from_entries`（最后写入者胜）与 `scope_projection_with_history_for`（裁剪后按历史恢复归属）；[13] fork 的源保留与继承可见性；[4] I9。

**反面证据与应对**：标记可能被压缩裁剪、被 fork 复制、被旧客户端忽略。应对：双读（`workUid` 优先、`workId` 兼容）+ `seq` 定序 + 分支历史回查 + `RepairRequired` 显式修复；任何不确定都 fail-closed，不退回全历史。

**被否决的备选**：把焦点存进 Work 账本（焦点是会话前台状态，不是 Work 状态；多会话可各自聚焦同一 Work）；只存数字 id（跨设备/导入必冲突）；用"最近修改的 Work"自动推断（猜测归属，违反 I9）。

### D4 后台与迟到结果进收件箱，不抢焦点、不进非本 Work 请求

**决策**：后台任务完成、迟到回执、失败与"需要你拍板"一律写入其**产生时绑定的 `workUid`**，不按当前焦点归属。前台只做三件事：收件箱计数、状态栏提示、返回视图置顶。注入规则：一条回执只有同时满足"`workUid == 当前焦点`"且"用户本轮提及它，或编译器按有界收件箱摘要纳入"时才进入请求；其它 Work 的回执永不进入当前请求（I1）。`kind = NeedsUser` 或 `Failure` 可升级为状态行提示，但仍不切换焦点；是否真正打断由 human-attention 决定。

**理由**：用户原话"晚到的结果还是写回 A，不能把聊天焦点抢回去"；中断成本与注意残留有实验支持；现有后台通知已经带 `taskId + terminalSeq`，天然具备幂等键。

**依据**：[2] 04:38；[25] 中断代价；[24] 注意残留；[43] 注意敏感提醒；[22] 返回视图；[8] `take_background_notifications` / `take_background_notification_messages` / `ack_background_notification_message`。

**反面证据与应对**：重要失败被埋没。应对：`Failure/NeedsUser` 升级到状态栏与返回视图顶部；收件箱按 Work 分组；打断策略交给 human-attention，本模块不自行决定"要不要弹窗"。重复投递（进程崩溃重放）由 `(task_id, terminal_seq)` 去重，落盘后 ack，保持 at-least-once + 幂等。

**被否决的备选**：结果回来就自动切回 A（打断，违反用户要求）；把回执直接作为当前轮 user/system 消息插入（归因错误 + 上下文污染）；只保留在内存通知里不落盘（重启丢失）。

### D5 返回视图按"未完成义务 > 等待你 > 最近活动"确定性排序，零模型调用

**决策**：A→B→A 时，前台显示 `ReturnView`：目标（有界）、状态、未完成义务、等待你的事项、上次结论 + 证据适用版本、未读回执、过期事实。候选排序固定为：

```text
(waiting_on_user DESC, open_obligations DESC, last_activity_ms DESC, work_id ASC)
```

`ReturnView` 完全由账本 + 时间线派生，不调用模型、不写会话、不产生 token。返回后的第一次请求仍由编译器按当前焦点裁剪（I1）；返回视图本身不会自动注入成上下文，除非用户明确要求或编译器按既有 `<work-context>` ephemeral 纳入。

**理由**：用户要能"接着做"，而不是重新读一遍历史；纯最近优先会淹没等待拍板的旧 Work；模型生成的"上次进展"不可复现、成本高。

**依据**：[22] 返回视图需资格化；[23] recency/importance/relevance；[5] J2（回到 A 时请求只含 A 事实、R 内容排除、完整时间线保留）；[29] read-your-writes。

**反面证据与应对**：TRACE 的资格化代价约 2.3 倍 token [22]。应对：V1 的返回视图不调用模型，纯派生；importance 只取账本字段（状态、义务、等待标记），不做语义打分；将来若引入模型摘要，必须缓存、可复算、并标注为摘要而非事实。

**被否决的备选**：纯时间倒序（会丢掉等待你的事项）；模型生成"上次进展"摘要（不可复现、易漂移、成本高）；把返回视图自动塞进请求（等于把展示层当上下文层）。

### D6 焦点路由：显式命令是唯一写入口；V1 只做确定性候选，不做自然语言自动切换

**决策**：`/work use <id>`、`/work clear`、`/work legacy on|off` 与 UI 候选点击是唯一写入口。写入口的 Rust 类型要求 `UserActor`（只能由命令/UI 处理器构造，工具与模型没有构造权限）；模型最多可以返回"建议候选"，不能写标记。V1 不调用模型识别 Work。V1.2 若启用自然语言路由，只允许"模型提议 + 用户确认 + 确定性校验"三段式，并按预注册门槛（候选召回、误切率、上下文污染率）决定是否上线；**不达标不启用**。

**理由**：对话切分在真实数据上仍不可靠；误切的代价是上下文污染与历史丢失；用户明确要求不默默切换。

**依据**：[5] §8.1 V1.2 路线；[31][33] 切分误差；[32] 未澄清 6.80%、历史丢失 2.80%；[21] EVPI（只在价值高时问一次）；[20] 混合主动式三带。

**反面证据与应对**：显式命令有摩擦。应对：`/work list` 显示候选编号与状态，候选可直接点击；歧义时助手最多问一次澄清，不猜；V1.2 的模型建议只在用户点击后生效。命令切换零请求，成本低于一次误切。

**被否决的备选**：首期上线自然语言自动切换（证据不支持）；无焦点时回退全历史（违反 V1.1 裁决与 I10）；工具/模型直接写焦点标记（不可审计，无法区分用户意图）。

### D7 回执与证据句柄是一等对象；下钻在侧栏只读展开，不回注日志

**决策**：回执固定为"结论 + 证据定位 + 适用版本 + 未知项"四元组。证据句柄记录 `source_id`、`observed_version`、`selector`、`status`：

- `source_id`：文件、日志、网页、工具输出的稳定标识；
- `observed_version`：git commit + 未提交内容摘要 / 文件哈希 / URL + ETag / 日志偏移；
- `selector`：路径 + 行范围、日志 offset、DOM 范围；
- `status`：`Available / Moved / Stale / Missing`，在**使用时刻**检查。

下钻通过侧栏/分屏/RPC 只读视图打开记录版本；不可用时显示"无法核实"，并把依赖该证据的结论标为未核实。请求中只放有界结论与句柄，不放原始日志；只有用户显式要求时才放一小段，并标 `untrusted`。

**理由**：用户要求"除非必须看时才看原文或代码"；状态与证据分离能同时提升正确率并降低 token/wall-clock；完整 provenance 能显著提高恢复率；陈旧证据比没有更糟。

**依据**：[2] 04:29；[26] 状态-证据分离（80.0→86.9 Pass@1，token 少 43%，wall-clock 少 41%）；[27] Concord（40/40 vs 20/40 等，token 少 46.4%）；[34] 陈旧上下文有害；[38] 可减少旧观察但不能藏最新失败；[11] 持久化输出指针；[8] 后台通知已有 `outputPath`。

**反面证据与应对**：句柄失效、版本漂移、文件被移动。应对：使用时刻检查状态；缺失即标未知，不让旧结论继续"看起来有效"；验收绑定实际受检版本 [1] §4；下钻打开动作不改变当前请求，不产生隐式上下文。

**被否决的备选**：把工具输出全文留在 PM 上下文（token 与时延不可控）；只给摘要不给定位（无法复核，违背用户要求）；把下钻内容自动回注下一轮（污染 + 归因错误）。

### D8 多端共享 Work 状态与收件箱；会话焦点单写者；客户端快照 + 增量；视图 pin 本地

**决策**：

- Work 账本、收件箱、回执在多端共享；
- 会话焦点是会话级单值，由持有租约的写者提交，携带 `origin + seq`；非租约客户端只能读；
- 客户端连接时先取 `ForegroundSnapshot`（`watermark_seq`、焦点、候选、收件箱计数、视图引用），再订阅 `ForegroundDelta(from_seq, to_seq)`；发现水位缺口则重新取快照；
- 客户端自己的命令收到 ack 后，视图必须包含该效果（read-your-writes）；
- "哪个面板在前台、滚动位置、折叠状态"是客户端本地 `view_pin`，不写会话、不影响作用域；
- 离线只读，显著标注"可能过期"；V1 不做离线写入与自动合并。

**理由**：用户要求多设备共享 Work 视图；多端同时写焦点会产生不可判定的"当前在说哪件事"；快照 + 增量是协议层成熟做法；单写者让冲突可拒绝而不是静默合并。

**依据**：[29] 会话保证；[30] local-first；[15] STATE_SNAPSHOT/STATE_DELTA；[14] `change_version`/`changes_since`；[8] ack 与幂等键。

**反面证据与应对**：陈旧视图、写冲突、断线重放。应对：水位 + seq + 重取快照；非写者提交直接拒绝并提示"另一个窗口正在写入"；离线只读并显示过期横幅；不引入 CRDT（V1 无需求，复杂度高）。

**被否决的备选**：多写者 CRDT 时间线（V1 过度设计，且焦点是单值语义）；焦点全局强一致并主动打断其它设备（违反 D2/D4）；每个设备各自维护焦点（会让"共享 Work 视图"名不副实）。

### D9 失败一律可见、可修复，禁止静默降级

**决策**：`FocusResolution::Required` 与 `RepairRequired` 映射为 typed error + UI 修复卡；`allow_degraded` 只能由用户在当次会话显式确认（不持久化默认开启），一旦使用，revision 必须标 `degradedReason + focusApplied=false`。修复卡提供：选择 Work、重建焦点、查看账本错误、显式 `legacy on`。fork/import 默认保持源焦点；新 Work 进入候选；只有显式 `--switch` 才切。焦点悬空（目标 Work 不存在、owner 不匹配、标记被裁剪且历史无记录）一律 `RepairRequired`，不自动选"最近 Work"。

**理由**：I9/I10 要求不猜测、失败关闭；静默退回全历史是最危险的失败模式——请求看起来正常，但隔离已经失效；记录中已出现过 fork 后焦点悬空、id 碰撞注入错误 Work 状态的缺陷。

**依据**：[4] I9/I10 与 §3；[6] 现有 `ContextScopeUnavailable` / `WorkFocusRequired` / `allow_degraded`；[3] §11；[7] `set_allow_degraded_scope`。

**反面证据与应对**：修复卡增加摩擦。应对：卡片不阻塞普通聊天，只在发请求时 fail-closed；`legacy on` 是一键显式逃生口；旧客户端因保留 `workId` 仍能解析，新状态以可见降级呈现，不是静默兼容。

**被否决的备选**：自动选最近 Work 修复（猜测归属）；自动重建标记并继续（可能指向错误 Work）；默认允许 degraded（等于取消隔离）。

## 数据结构与接口草图（Rust 风格伪代码即可）

```rust
// crates/kiana-session/src/work_context.rs（扩展，不破坏现有常量名）
pub const ACTIVE_WORK_CUSTOM_TYPE: &str = "kiana.work.focus"; // 名称不变，payload 升 v2
pub const WORK_CONTEXT_POLICY_VERSION: u32 = 3;               // 由 2 升 3

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusMarkerV2 {
    pub work_uid: WorkUid,                 // 权威
    pub work_id: WorkId,                   // 兼容：旧读者按数字 id 解析
    pub owner_conversation_id: ConversationId,
    pub origin: FocusOrigin,
    pub seq: u64,                          // 每 conversation 单调递增
    pub at_ms: i64,
    pub policy_version: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusOrigin {
    pub device_id: DeviceId,               // 无设备概念时用 "local"
    pub client_session_id: String,         // TUI/RPC 连接 id
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FocusResolution {
    None,                                  // 从未启用 Work：LegacyChat
    Applied(FocusMarkerV2),
    Required { candidates: Vec<WorkId> },  // 有 Work 但无焦点：编译返回 WorkFocusRequired
    RepairRequired { reason: RepairReason, observed: Option<FocusMarkerV2> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepairReason {
    MarkerPrunedFromProjection,
    OwnerMismatch { expected: ConversationId, actual: ConversationId },
    WorkMissing { work_uid: WorkUid },
    LedgerUnavailable { detail: String },
    LegacyAmbiguous { work_id: WorkId },
    ForkDangling { from_uid: WorkUid },
}

// 只有命令/UI 处理器能构造；模型与工具无法获得。
pub struct UserActor(());

pub enum FocusChoice { Work(WorkUid), Clear, LegacyOn, LegacyOff }

pub struct FocusWrite {
    pub choice: FocusChoice,
    pub actor: UserActor,
    pub origin: FocusOrigin,
}

pub struct FocusCandidate {
    pub work_uid: WorkUid,
    pub work_id: WorkId,
    pub title: BoundedText,                // 账本 objective，截断
    pub state: WorkState,
    pub waiting_on_user: bool,
    pub open_obligations: u32,
    pub unseen_receipts: u32,
    pub last_activity_ms: i64,
    pub evidence_staleness: Staleness,     // Current | Stale | Unknown
}

pub struct ReturnView {
    pub work: FocusCandidate,
    pub objective: BoundedText,
    pub acceptance: Vec<BoundedText>,
    pub last_decision: Option<DecisionRef>,
    pub unseen_receipts: Vec<InboxItemId>,
    pub stale_facts: Vec<FactRef>,
    pub generated_at_ms: i64,              // 纯派生，不调用模型
}

pub struct InboxItem {
    pub id: InboxItemId,
    pub work_uid: WorkUid,
    pub kind: InboxKind,                   // Receipt | Failure | NeedsUser | Approval
    pub created_at_ms: i64,
    pub read_at_ms: Option<i64>,
    pub dedup_key: DedupKey,               // (task_id, terminal_seq) 或 (run_id, receipt_seq)
    pub receipt: ReceiptRef,
}

pub struct ReceiptRef {
    pub run_id: RunId,
    pub conclusion: BoundedText,
    pub evidence: Vec<EvidenceHandle>,
    pub applies_to: VersionSet,
    pub unknowns: Vec<BoundedText>,
}

pub struct EvidenceHandle {
    pub source_id: SourceId,
    pub observed_version: ObservedVersion, // git commit + dirty digest / file hash / url+etag / log offset
    pub selector: Selector,                // path+line range / log offset / dom range
    pub status: EvidenceStatus,            // Available | Moved | Stale | Missing
}

pub struct WorkTimelineView {
    pub work_uid: WorkUid,
    pub head_entry_id: EntryId,
    pub included_entry_ids: Vec<EntryId>,
    pub folded_segments: u32,
    pub work_view_digest: String,          // 仅用于 UI 失效，不是 attestation
    pub rebuilt_at_ms: i64,
}

// 多端同步
pub struct ForegroundSnapshot {
    pub session_id: SessionId,
    pub watermark_seq: u64,
    pub focus: FocusResolution,
    pub candidates: Vec<FocusCandidate>,
    pub inbox_counts: InboxCounts,
    pub work_views: Vec<WorkViewRef>,
}

pub struct ForegroundDelta { pub from_seq: u64, pub to_seq: u64, pub events: Vec<ForegroundEvent> }

pub enum ForegroundEvent {
    FocusChanged { seq: u64, work_uid: WorkUid },
    EntryAppended { entry_id: EntryId, work_uid: Option<WorkUid> },
    InboxAdded { item: InboxItemId },
    InboxRead { item: InboxItemId },
    ReceiptStatusChanged { item: InboxItemId, status: EvidenceStatus },
}

// 车道：数字越小越优先；用户输入永远先于系统消息。
pub enum Lane { UserInput = 0, Foreground = 1, Background = 2 }

pub trait FocusRouter {
    fn resolve(&self, conversation: &ConversationView, ledger: &WorkLedgerView) -> FocusResolution;
    fn candidates(&self, conversation: &ConversationView, ledger: &WorkLedgerView) -> Vec<FocusCandidate>;
    fn apply(&self, write: FocusWrite) -> Result<FocusMarkerV2, FocusWriteError>;
}
```

**归属规则（必须固定）**：

1. 用户消息与助手消息的归属 = 写入时刻分支上生效的焦点（由焦点标记区间确定性推导）；
2. 系统产生的条目（回执、通知、Run 结果、审批卡片）的归属 = 产生时绑定的 `workUid`，**不按当前焦点推导**；
3. 重新归属只能通过显式 custom entry（带原因、操作者、时间）追加，禁止改写原条目；
4. 无归属条目归 `unattributed`，只出现在完整时间线，不进入任何 Work 请求。

**落盘**：所有新 custom entry 的 JSON 必须经 `kiana-json::stringify`；`workId` 用字符串保存，避免数字格式差异。新增类型：`kiana.foreground.inbox_read`（阅读状态）、`kiana.foreground.attribution_fix`（显式重新归属）；回执继续复用 `kiana.background-task`，在 `details` 增加 `workUid`、`receiptId`，避免新造消息类型。

## 与其他模块的接口

| 模块 | 本模块消费 | 本模块提供 | 约定与禁止 |
|---|---|---|---|
| work-ledger | `WorkHeader`（`work_uid`、`work_id`、owner、state、objective、acceptance、fork 来源）、义务、证据引用 | 焦点意图（哪个 Work 在前台）、收件箱阅读状态、重新归属审计 | 不写 Work 状态；不调用验收；不修改 objective |
| context-compiler | `FocusResolution`、当前 `work_uid`、修复状态 | 作用域请求；`Required/RepairRequired` 的 typed 结果；revision 的 `focusApplied/degradedReason` | 编译器独占 I1–I12；本模块不拼消息、不裁 token、不算 attestation |
| human-attention | 升级候选（`NeedsUser`、`Failure`）、车道 | 收件箱计数、等待你事项、返回视图置顶 | 是否打断、何时静默由策略模块决定；本模块不弹模态 |
| approval-center | 待审批卡片引用、审批状态 | 审批下钻入口、待审批计数 | 不代替用户批准/拒绝；不改变审批 TTL |
| agent-orchestration / subagent | 不可变回执（结论、证据、适用版本、未知项） | 收件箱条目、证据下钻、失败摘要 | 回执不可改写；本模块不生成证据、不判定完成 |
| storage / kiana-json | 时间线 entry、分支、custom entry | 新标记与阅读状态条目 | 追加式；旧 entry 不改写；JSON 走 `kiana-json`；policyVersion 迁移 |
| interactive / TUI | 视图模型、候选、修复卡、收件箱 | 用户动作（选择、展开、下钻、切换） | UI 不自行推断作用域；不把折叠当删除 |
| RPC / 宿主 | 客户端连接、设备标识、租约 | 快照 + 增量、写拒绝、read-your-writes | 单写者；非租约写入拒绝；断线重连先快照 |
| kiana-evals | 场景脚本、canary、指标 | 确定性测试入口、真实 TUI/RPC 入口证据 | 不接受"历史回归总数"替代入口证据 |

## Kiana 现状差距与落地切入点

### 现状（代码事实）

| 能力 | 现状 | 差距 |
|---|---|---|
| 焦点标记 | `kiana.work.focus` payload 只有 `{"workId":"<decimal>"}` / `{"workId":null}`；`active_work_from_entries` 取最后一次写入 [6] | 无 `workUid`、无 owner、无 origin/seq；跨设备/导入/fork 无法判定 |
| 焦点写入 | `set_active_work` 追加 custom entry，失败只记 persistence error [7] | 无用户身份/来源；模型或工具理论上可经内部 API 写入 |
| 作用域解析 | `resolve_scope` 已区分 Applied/LegacyChat/Degraded，typed error 已有；裁剪后可从分支历史恢复归属 [6] | 无 `RepairRequired` 修复卡；`allow_degraded` 是进程内开关 [7]，UI 可无感打开 |
| `/work` 命令 | `list / use / status / runs / submit / verify / accept / reject / close / archive / fork / approvals / legacy / clear` 已存在 [6/panel_commands] | 无候选状态排序、无收件箱、无 `fork --switch`、无修复入口 |
| 后台通知 | `take_background_notifications` 取走、落盘后 ack，at-least-once；`take_background_notification_messages` 转成 `kiana.background-task`（带 `taskId/terminalSeq/outputPath`），只在父会话下一轮 run 开始时注入 [8] | 无 `workUid` 归属、无收件箱、无"不抢焦点"的计数呈现；迟到结果可能进入错误的前台轮次 |
| UI 呈现 | `events.rs` 只在条目到达时发终端通知；custom message 无 renderer 时显示 `[type]` 文本 | 无焦点栏、无收件箱、无返回视图、无证据侧栏 |
| fork | `fork_work` 创建新 Work；记录中报告过"fork 后焦点悬空、id 碰撞注入错误 Work 状态"的历史缺陷（本分支未复现验证） | 需要显式重绑/`RepairRequired` 与测试；不能靠 id 相同就复用 |
| 多端 | 现有 RPC/交互入口没有前台快照/增量协议 | 需 `ForegroundSnapshot/ForegroundDelta`、租约、水位 |
| 证据下钻 | 后台通知有 `outputPath`，但没有统一 `EvidenceHandle` 与查看器 | 需句柄类型、状态检查、侧栏视图 |

### 落地切入点（按依赖顺序）

1. **P0（`kiana-session`）**：在 `work_context.rs` 增 `FocusMarkerV2` 双读、`seq`、`RepairReason`；保持 `ACTIVE_WORK_CUSTOM_TYPE` 名称与 `workId` 兼容；补 marker v1→v2 迁移测试。`set_active_work` 改为接受 `FocusWrite`，构造 `UserActor`。
2. **P1（`kiana-session`）**：新增 `crates/kiana-session/src/foreground.rs`（候选、返回视图、收件箱、归属规则）；给 `kiana.background-task` 增加 `workUid/receiptId`；新增 `kiana.foreground.inbox_read` 与 `kiana.foreground.attribution_fix`。不新建 crate，避免第 33 个 crate 的维护成本。
3. **P2（`kiana-interactive`）**：焦点栏、`/work` 候选列表、收件箱徽标、返回视图、修复卡；custom renderer 注册；折叠只影响渲染。
4. **P3（`kiana-rpc-print` + 宿主入口）**：快照/增量协议、单写者租约、写拒绝；真实 TUI/RPC 冒烟。
5. **P4（证据查看）**：`EvidenceHandle` 状态检查 + 侧栏只读查看器；验收绑定版本。
6. **P5（V1.2，feature gate）**：模型建议焦点，必须经用户确认；按门槛决定启用，不默认开启。

### 与现有测试/规格的衔接

- 现有 `resolve_scope` 测试（marker 被裁剪、无焦点 fail-closed、degraded 需显式允许）保留并扩展到 v2 [6]。
- CONTEXT-INVARIANTS 的 A→B→A canary、压缩后重作用域、fork/import detached 测试扩展到前台层 [4] §9。
- SPEC V1.1 的 J2（回到 A 只含 A 事实）作为验收用例 [5]。

## 验证与评测

### 确定性测试（不调用真实模型；fake provider + canary 字符串）

| 编号 | 场景 | 断言 |
|---|---|---|
| T1 | A→B→A，在 B 产生 canary | A 的下一请求不含 B canary；`revision.focus_applied=true`、`work_uid=A`；时间线仍保留 B 条目 |
| T2 | A 的后台任务在焦点为 B 时完成 | 焦点仍为 B；B 请求不含该回执；A 收件箱 +1；切回 A 后可见；重复投递只产生一条 |
| T3 | fork A→A' | 默认焦点仍为 A；`fork --switch` 后焦点 A'；请求用 A' 的 `workUid`；旧 A 只读可见；无 id 碰撞注入 |
| T4 | 焦点标记被投影裁剪 | 从分支历史恢复归属；历史也无标记 → `RepairRequired`，不退回全历史 |
| T5 | degraded 路径 | `allow_degraded=false` → typed error、零请求；显式允许 → revision 标 degraded + `focusApplied=false` |
| T6 | 回执重复投递 / 崩溃重放 | `(task_id, terminal_seq)` 去重；落盘后 ack；不重复注入 |
| T7 | 两客户端并发 | 非租约写入被拒；水位缺口触发重取快照；写者收到 ack 后 read-your-writes |
| T8 | 返回视图排序 | 固定 fixture 下排序稳定（等待你 > 义务 > 最近活动 > id）；零模型调用 |
| T9 | 压缩后 A→B→A | A 的 checkpoint 不含 B canary；压缩后仍只含 A；不发送全量 |
| T10 | 证据缺失/漂移 | 句柄状态 `Missing/Stale`；依赖结论标未核实；请求不含原始日志；打开证据不改变请求 |

补充要求：每个场景至少一条经真实 TUI/RPC 入口的冒烟（`/work use`、候选点击、收件箱徽标、修复卡），不能只用单元测试或历史回归总数替代 [1]。

### 评测指标（预注册，实验前固定）

| 指标 | 定义 | 目标 / 门槛 |
|---|---|---|
| 独立验收率（主） | 由受控测试/独立证据判定通过的任务比例 | 相对单 Agent 基线提升 ≥5 个百分点 |
| 误判完成率（主） | 模型/系统宣称完成但独立验收未通过的比例 | 相对基线下降 ≥30% |
| 焦点误切率（硬） | 未经用户显式动作而改变焦点的次数 / 总会话数 | 0 |
| 上下文污染率（硬） | 非当前 Work 的 canary 出现在请求中的次数 | 0 |
| 迟到归因准确率 | 迟到回执归入正确 `workUid` 的比例 | 确定性场景 100%；脚本场景 ≥99% |
| 返回视图重建成功率 | 回到旧 Work 后首次请求包含正确目标/未完成义务的比例 | ≥95% |
| 总 token | 全链路输入 + 输出 token | 报告值；不高于基线 110% 作为护栏 |
| 端到端耗时 | 从用户发起到验收完成的 wall-clock | 不高于基线 125% 作为护栏 |
| 收件箱可见性 | 回到 Work 时未读回执被呈现的比例 | 100% |

**对照设计**：同一 DeepSeek 模型、同一仓库快照、同一验收标准，比较"单 Agent / PM + 单 Worker / PM + 按需并行"三臂。只有独立验收率与误判完成率改善才算 Work-Centric 有效；PM 上下文变短、token 下降本身不构成胜利（Beyond Token Savings 的提醒 [37]）。

**V1.2 自然语言路由门槛**：候选召回 ≥ 预设值、误切率 ≤ 预设值、上下文污染率 ≤ 预设值；未达标不启用 [5] §8.1。

## 未解决风险

| 编号 | 风险 | 触发条件 | 影响 | 应对 |
|---|---|---|---|---|
| R1 | 归因错误静默发生 | 旧标记、fork、导入、压缩裁剪、回执无 `workUid` | 请求注入了错误 Work 的内容，且看起来完全正常 | 归属规则固定 + fail-closed + `RepairRequired` + canary 测试（T2/T3/T4）；这是本模块最大风险 |
| R2 | 收件箱变成第二个待办地狱 | 后台任务多、失败多 | 用户忽略重要结果，或通知疲劳 | 按 Work 分组、未读上限、`NeedsUser/Failure` 才升级状态栏；摘要按需 |
| R3 | 多端写冲突/陈旧视图 | 两窗口同时操作、断线重放 | 焦点与视图不一致 | 单写者租约 + `seq/watermark` + 重取快照 + 拒绝非写者 |
| R4 | 旧客户端/旧数据兼容 | v1 marker、旧 JSONL、旧 RPC | 旧读者忽略新字段或误解状态 | 保留 `workId`；双读；policyVersion 迁移测试；旧读者 fail-closed 而非全量 |
| R5 | 证据句柄失效/版本漂移 | 文件被移动、仓库切换、网页变化 | 结论失去依据 | 使用时刻检查、`Missing/Stale` 标未知、验收绑定版本、重新采集而非猜测 |
| R6 | 折叠被误认为消息丢失 | 默认折叠非焦点 Work | 用户以为历史被删 | 显式"N 条已折叠，展开"；canonical 视图默认完整；不删条目 |
| R7 | 前台越权 | 实现中顺手做审批/验收/打断决策 | 模块边界腐烂，责任不清 | 接口表锁定；评审检查本模块不得写 Work 状态/approval/attention 决策 |
| R8 | V1.2 误启用 NL 路由 | 指标未达标但为演示开启 | 误切与污染回归 | feature gate + 预注册门槛 + 默认关闭 |

**最大风险是 R1**：焦点错配不会崩溃、不会报错，只会让模型在一个错误的作用域里"正常回答"。因此本模块把"显式、可审计、可修复、fail-closed"放在体验优化之前；任何为了顺滑而猜测归属的改动都应被否决。

## 参考文献

| 编号 | 文献/代码 | Locator | 核查状态 |
|---|---|---|---|
| [1] | Kiana Work 设计想法总览（本地） | `/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md` §1–§6 | 已核实 |
| [2] | Kiana Work 对话记录（本地） | `/home/ctyun/code/kiana/docs/archive/Kiana_Work_对话记录.md` 04:29/04:36/04:38/04:45 段，L1018–1367 | 已核实 |
| [3] | Kiana Work 领域模型 | `docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md` §7（W1–W6）、§11 实现状态 | 已核实 |
| [4] | Kiana Context 编译不变量 | `docs/implementation/kiana-v1/CONTEXT-INVARIANTS.md` I1–I12、§3、§4、§9 | 已核实 |
| [5] | Kiana V1.1 规格增量 | `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` §8.1、§9、J2 | 已核实 |
| [6] | 焦点/投影实现 | `crates/kiana-session/src/work_context.rs:26`（类型常量）、`:42`（标记 payload）、`:77`（last-write-wins）、`:615–692`（按历史恢复归属）；`crates/kiana-session/src/panel_commands.rs:111`（`/work` usage）、`:299`（fork） | 已核实 |
| [7] | 焦点写入口 | `crates/kiana-session/src/agent_session/session_admin.rs:13–37`（`set_active_work`、`set_allow_degraded_scope`、`set_work_legacy`） | 已核实 |
| [8] | 后台通知链路 | `crates/kiana-session/src/continuity.rs:578–645`（take/ack/pending）；`crates/kiana-session/src/agent_session/tool_policy.rs:102–196`（转 custom message/ack）；`crates/kiana-interactive/src/interactive_mode/events.rs:117,249`（终端通知） | 已核实 |
| [9] | Claude Code 统一命令队列 | `reference_project/ClaudeCode/src/utils/messageQueueManager.ts:35–60,115–150`（`now > next > later`；用户输入 `next`，通知 `later`；注释 "user input is never starved by system messages"） | 已核实（抽查） |
| [10] | Claude Code 并发会话注册表 | `reference_project/ClaudeCode/src/utils/concurrentSessions.ts:14–60`（`SessionKind`、`SessionStatus`，跳过 teammate/subagent） | 已核实（抽查） |
| [11] | Claude Code 输出指针与恢复搜索 | `reference_project/ClaudeCode/src/utils/toolResultStorage.ts`；`reference_project/ClaudeCode/src/utils/agenticSessionSearch.ts` | 已核实（文件存在与关键词命中，未逐行） |
| [12] | Claude Code 侧问与 fork | `reference_project/ClaudeCode/src/utils/sideQuestion.ts:2,49–83`（`/btw` 共享 prompt cache、不写主线）；`reference_project/ClaudeCode/src/utils/forkedAgent.ts` | 已核实（sideQuestion 逐行；forkedAgent 仅文件存在） |
| [13] | Codex ThreadStore fork 语义 | `reference_project/codex/codex-rs/thread-store/src/types.rs:73–127,224–273`（`InheritedHistoryVisibility`、`forked_from_id`、`source`、source reservation） | 已核实（抽查） |
| [14] | Codex QueueStore 增量 | `reference_project/codex/codex-rs/thread-store/src/queue_store.rs:16–19,51,85–94,141–144`（`change_version`、`changes_since`、`reorder`） | 已核实（抽查） |
| [15] | AG-UI 状态协议 | `reference_project/ag-ui/spec/1.0/schema.json`（`STATE_SNAPSHOT/STATE_DELTA`）；`.../fixtures/MessagesSnapshotEvent/`（角色对账） | 已核实（schema） |
| [16] | Gemini CLI 检查点 | `reference_project/gemini-cli/packages/core/src/utils/checkpointUtils.ts` | 已核实（文件存在，未逐行） |
| [17] | Linear AgentSession 状态机 | Linear 文档 "AgentSession" 段（六态自动派生；首个响应 10s、webhook 5s、30min 可恢复陈旧） | 已核实 |
| [18] | Conversations in Space | 论文（24 名用户、5 天部署；线性聊天仍为主要形态） | 已核实 |
| [19] | Centering Theory | Grosz, Joshi & Weinstein 1995（单一 backward-looking center；原始只有三种转移关系；`preferred center` 与 smooth/rough-shift 为后续文献） | 修正 |
| [20] | 混合主动式界面 | Horvitz, "Principles of Mixed-Initiative User Interfaces", CHI 1999（用户主导/系统建议/系统自动三带） | 已核实 |
| [21] | 澄清问题的期望完美信息价值 | Rao & Daumé III, 2018（EVPI 排序澄清问题） | 已核实 |
| [22] | TRACE 返回视图资格化 | 论文（可用性 92.6–98.3%、拒绝率 98.4–99.5%；三项指标 +22.3/+18.5/+27.5 个百分点；约 2.3 倍 token） | 已核实 |
| [23] | Generative Agents 检索三因子 | Park et al. 2023（recency、importance、relevance） | 已核实 |
| [24] | 注意残留 | Leroy 2009, OBHDP（任务切换后的认知残留） | 已核实 |
| [25] | 中断代价受控实验 | Mark et al., CHI 2008（48 名实验室参与者，81% 德国大学生；22.77 vs 20.31/20.60 分钟；质量不变，压力/挫折/时间压力/努力升高；"after only 20 minutes"）；网传 36 人/23 分 15 秒属另一来源，不采用 | 修正 |
| [26] | 状态-证据分离 | Semantic Context Handoff（80.0→86.9 Pass@1；token 少 43%；wall-clock 少 41%；证据平均 18.48 步之前） | 已核实 |
| [27] | Concord provenance | Concord（来源 id + 观察版本 + 选择器/范围；40/40 可恢复 vs 20/40、15/40、24/40 等；token 少 46.4%） | 已核实 |
| [28] | Noria 物化视图 | Noria 论文（数据流增量维护派生视图） | 已核实 |
| [29] | 会话保证 | Terry et al. 1994（read-your-writes、monotonic reads 等） | 已核实 |
| [30] | Local-first software | Kleppmann et al. 2019（原始来源 Ink & Switch；第三方 manifesto 页仅转载） | 已核实 |
| [31] | 对话解缠数据 | Kummerfeld et al.（77,563 条消息；arXiv v2 约 80% 对话存在缺失/多余消息，ACL 版本 89%；版本差异需脚注） | 修正 |
| [32] | 多 Agent 失败分类 | 1,642 条标注轨迹（210 人工 + 1,432 LLM 评审；失败率 41–86.7%；历史丢失 2.80%、对话重置 2.20%、未澄清 6.80%、偏离主题 7.40%；few-shot 而非 five-shot） | 修正 |
| [33] | DEF-DTS 对话切分 | ACL 2025 Findings（最佳监督 Pk：TIAGE 0.265、SuperDialseg 0.185；0.485/0.429 为 GPT-4 标注与 gold 一致率，非人类 IAA；人类 IAA TIAGE 0.479） | 修正 |
| [34] | 陈旧检索的危害 | When Retrieval Hurts（75.0% Jaccard 为不同模型间"触发陈旧上下文样本集"的重叠，12/16；不是触发内容与当前内容相似度） | 修正 |
| [35] | 长上下文性能下降 | LLMs Get Lost（200,000+ 合成对话，平均下降 39%） | 已核实 |
| [36] | 中段遗忘 | Lost in the Middle（U 型曲线） | 已核实 |
| [37] | token 与效率不等价 | Beyond Token Savings（token 下降但端到端慢 20–80%） | 已核实 |
| [38] | 观察掩蔽的边界 | The Complexity Trap（支持减少旧工具观察噪声；不能推出隐藏最新失败更好） | 已核实 |
| [39] | MemGPT 分页机制 | MemGPT（引用数字为 DMR 深度记忆检索评测，不是多文档 QA；仅借分页/指针机制） | 修正 |
| [40] | Branchat 树状重访 | Branchat（N=12，ACM 403，初步指示） | 已核实 |
| [41] | 混合主动式上下文 | Mixed-Initiative Context（6 名参与者、两个 15 分钟任务，SUS 72.08） | 已核实 |
| [42] | 端到端论证 | Saltzer, Reed & Clark 1984（端到端校验原则） | 已核实 |
| [43] | 注意敏感提醒 | Horvitz et al. 2003（标题为 communication 单数；全文付费墙，仅采用其"按注意成本决定提醒"的原则） | 修正 |

### 附录 A：未核实材料（不作为任何决策依据）

| 编号 | 材料 | 核查情况 |
|---|---|---|
| [A1] | OpenAI "dot" 相关材料 | 链接 404、检索预算耗尽，无法核实；本文未使用其任何说法 |

### 附录 B：核查中已排除的说法

- "36 名知识工作者 / 23 分 15 秒"不是 CHI 2008 的数字，已改用 [25] 的 48 人实验数据。
- Kiana 焦点模型"编译期强制、绝不回退"是过度表述：实际是运行时 typed error，且存在 `allow_degraded` 显式回退；本文按 [6][7] 的代码事实描述。
- Kiana fork 的焦点悬空/注入问题来自历史记录，属于"记录缺陷、本分支未复现验证"，本文只把它作为 D9 的设计动因，不宣称当前版本必然复现。
