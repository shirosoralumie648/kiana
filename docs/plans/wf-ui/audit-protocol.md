# 旧计划审计：WP21 控制面协议

审计对象：`/tmp/kplan/plan/WP21-control-plane-protocol.md`（522 行，已分段完整读完）。
对照：`/tmp/kplan/work-design/00-OVERVIEW.md` 与 `modules/02、03、04、05、06、11、12、13、15、16、17、19、24、27、28` 的相关 D 决策。
参考实现：只引用本轮实际打开过的 `reference_project/` 文件与行号；未打开的不写。
结论先给：WP21 的**传输、字节稳定、安全、崩溃恢复**工程质量高；问题不在工程，而在**信息模型**。它是一份“会话式编码 CLI 的控制面 + 只读 Work 侧栏”协议，不是 Work-Centric 助手的产品控制面。它把旧 Work 的 `runCount/awaitingApproval/ApprovalView/accept-reject` 冻进了 `v=1`，而总览明确要求 WP21“改造：protocol v3 方法；状态从账本读，不做乐观 UI；Unknown/Unverified 可表达”（`00-OVERVIEW.md:449`）。这是“做得很一般”的根因，也是 WP22/桌面端会再次长成旧 UI 的直接原因。

---

## 1. 旧计划结构与逐项一句话概述

### 1.1 文档骨架

| 区块 | 行号 | 内容 |
|---|---|---|
| 目标与范围 | 9-40 | 10 条目标、10 条“明确不做” |
| 现状证据 | 42-95 | 对现有 `kiana-rpc-print`/`kiana-session`/`kiana-config`/`kiana-coding-agent` 的 `path:line` 盘点 |
| 可抄来源 | 96-126 | ClaudeCode/codex/opencode/goose/本仓库的代码与许可表 |
| 验收条件 | 127-412 | AC01-AC26 |
| 任务切片 | 413-493 | S1-S11，每片 ≤2 天 |
| 依赖与开放问题 | 494-522 | 10 条依赖、12 个开放问题 |

**WP21 本身一句话**：把现有 stdio JSONL RPC 提升为可多入口（stdio / `POST /rpc` / SSE）的控制面协议，共 26 条 AC、11 个切片；但产品对象仍以 session 为中心，Work 只是只读侧栏。

### 1.2 验收条件 AC01-AC26（保留原编号）

- **AC01**（132）协议 manifest 是唯一真源：手写方法表生成 `protocol/manifest.json` 与 `protocol.d.ts`，逐字节快照、每方法 fixture、CI `git diff --exit-code`。
- **AC02**（139）`hello` 握手与版本协商：stdio 第一条请求，`protocol.min/max`，返回 `server/agentDir/cwd/features/limits`（maxLineBytes 8388608、maxInFlight 64、heartbeatMs 15000、approvalTtlMs 600000）；未 hello/重复/版本不兼容分别报错。
- **AC03**（150）信封校验与错误分类：`E_PARSE`、`E_BAD_ENVELOPE`、`E_METHOD_NOT_FOUND`、`E_INVALID_PARAMS`、`E_DUPLICATE_ID`、`E_BUSY(retryable)`；`params` 缺省等价 `{}`。
- **AC04**（168）行框架健壮性：9 MiB 上限、超长后继续服务、CRLF、空行、EOF 半行、UTF-8 跨 read、字符串内 `\r` 不剥。
- **AC05**（181）输出字节稳定：脚本化整段 stdout 的 insta 逐字节快照，固定键序，数字走 `kiana-json`，禁 `serde_json`/`println` 门禁。
- **AC06**（188）`sessions.list/get/messages` 只读面：updatedAt 降序、cursor、header-only、损坏 header 跳过并计数、messages limit 50/500 + before 游标。
- **AC07**（201）订阅、seq 与补偿重放：`server.connected` 不耗 seq、`since+1..=latest` 补放、`E_SEQ_GAP+oldestSeq/latestSeq`、15s 心跳、慢订阅者 `E_SUBSCRIBER_LAGGED`。
- **AC08**（214）崩溃恢复：SIGKILL 后 seq 从日志尾继续、尾部半行跳过、中间非法行跳过并告警。
- **AC09**（221）`sessions.prompt` 流式与取消：立即回 `{turnId,accepted:true}`，事件顺序 `assistant.delta→tool.*→assistant.final→turn.completed`，clientMessageId 5 分钟去重，interrupt 200ms 内取消，`E_SESSION_BUSY/E_TURN_IN_PROGRESS/E_SESSION_NOT_ACTIVE`。
- **AC10**（232）`permission_card` 往返：`srv-` id、固定 params 键序、`alwaysScopes` 只允许 session→project→local、allow_once/allow_always(scope)/reject(reason)、dangerous 必须显式回答且 title 前缀 `[dangerous]`。
- **AC11**（243）审批卡超时/重复/晚到：过期 `ui.cancelled(expired)` 且 fail-closed；重复/未知/过期 `E_UI_REQUEST_GONE`；scope 非法 `E_INVALID_PARAMS`；会话切走 `session_replaced`；headless 卡仍 pending 且不阻塞 prompt。
- **AC12**（256）`ui.request`/`respond_ui` 与旧 `extension_ui_response`：9 个扩展 UI 方法；notify/setStatus/setWidget/setTitle 单向不进 pending；两种回答等价、first-wins。
- **AC13**（267）`work.*` 只读：`work.list` 返回 `{works:[{workId,title,status,updatedAt,runCount,awaitingApproval}]}`；`work.get` 返回 `{work,approvals:[ApprovalView],receipts:[...]}`，审批状态域 `pending|approved_pending_execution|denied|expired`；写方法一律 `E_METHOD_NOT_FOUND`；无账本返回空数组。
- **AC14**（274）`config.*`：get/list/set/reload、origin 层名、白名单 model/thinkingLevel/permissions.mode、`E_UNSUPPORTED_KEY` 与 `E_UNKNOWN_KEY` 区分、`config.changed`、scope 只允许 global/project、写盘失败 `E_CONFIG_WRITE_FAILED`。
- **AC15**（286）`auth.status`：只返回 loggedIn/provider/account/expiresAt，整帧扫描不得出现 token/secret/长 base64url；凭据损坏降级为 `loggedIn:false`。
- **AC16**（293）daemon `POST /rpc`：同一信封同一 dispatch，默认只读白名单，写方法 403 `E_WRITES_DISABLED`，`--serve-allow-writes` 放开；413/415/400；daemon 不要求 hello。
- **AC17**（305）daemon GET 路由字节不变：`/events/latest` golden 逐字节、SSE 首帧 `server.connected`、普通帧 `{seq,channel,type,data}`、WS `since` 行为不变、`/healthz` 为 `ok`。
- **AC18**（312）配对码→会话 cookie：16 字节 base64url、5 分钟单次；`Set-Cookie: kiana_session_<port>`、HttpOnly/SameSite=Lax/30 天；`Origin==Host`；错码/过期/篡改 401；Bearer 与 `?token=` 兼容。
- **AC19**（325）拒绝通配/非回环绑定：bind 前拒绝 `0.0.0.0`、`[::]`、非回环 IP，除非显式 `--serve-allow-remote` + `--serve-token`。
- **AC20**（338）daemon 上的审批卡：SSE 收卡 + `POST /rpc respond_ui`；默认写关闭时 respond_ui 403 且 pending 保持；两 SSE 客户端先答生效、后答 `already_decided`。
- **AC21**（345）`kiana-host` 二进制与 stdout 纪律：等价 `kiana --mode host`，stdout 只有协议行，stderr 日志，`--serve` 互斥，输出逐字节一致。
- **AC22**（357）向后兼容：33 条 RPC 命令、`extension_ui_response`、旧会话文件、旧 `daemon-events` 日志、e2e_c 全部继续；`export_surface` 清单只增不改。
- **AC23**（364）关闭语义：shutdown flush 0；EOF 空闲/轮次中 5s；pending 审批先 `ui.cancelled(shutdown)`；SIGTERM 143、SIGINT 130；最后字节 `\n`；30s watchdog exit(1)。
- **AC24**（377）安全不变量：无 `ACAO *`、token/cookie 常量时间比较、无 token/cookie/配对码泄露、`E_INTERNAL` 固定 message、`--serve-token` 不进 hello。
- **AC25**（388）并发与背压：慢订阅者不阻塞主会话、最终断流或连续序列；两客户端各自完整 seq；65 个在途 `E_BUSY`；10k replay 不丢帧或明确 gap。
- **AC26**（399）DoD：全部 AC、两 crate nextest 0 failed（flake 记录）、clippy/fmt --check/comment_audit、文档、CI protocol schema 同步、gate record 更新。

### 1.3 任务切片 S1-S11（保留原编号）

- **S1**（417）信封、方法表、manifest 生成与 CI 锁（2 天）。
- **S2**（424）hello/shutdown、`HostTransport` 抽象、stdio 读写线程、watchdog（1.5 天）。
- **S3**（431）host 事件流：seq、补放、崩溃恢复、`E_SEQ_GAP`（2 天）。
- **S4**（438）会话只读面与 `FakeHost`（2 天）。
- **S5**（445）prompt 流式、取消、clientMessageId 幂等（2 天）。
- **S6**（452）`UiBroker`、审批卡、respond_ui、旧扩展 UI 兼容（2 天）。
- **S7**（459）config/work/auth 方法（1.5 天）。
- **S8**（466）`kiana-host` 二进制与 host 模式（2 天）。
- **S9**（473）daemon 写入口、GET 回归、daemon 审批卡（2 天）。
- **S10**（480）本地 Web 安全（2 天）。
- **S11**（487）兼容、文档与全量门禁（1 天）。

### 1.4 依赖与开放问题

- 依赖 10 条（494-508）：WP01 配置单一来源、WP02 CLI、WP03 热加载、WP04 权限规则、WP07 项目信任、WP12 旧 Work、WP13 headless、WP14 会话、WP18 认证、下游 WP22/WP23/WP24。
- 开放问题 12 条（509-522）：protocol 目录位置、tsc 不进 CI、cookie TTL/刷新、配对码交付、远程 TLS、kiana-host 参数与“每工作区一个进程”、images 是否 base64、`work.get.receipts` 字段、config.set 白名单、host-events 保留、`ui.request.timeoutMs` 优先级、错误码是否数值化。

### 1.5 结构性问题

1. 26 个 AC 里，**只有 AC13 一条**涉及 Work，且内容是“只读 + 拒绝写”；其余 25 条都在打磨“会话 CLI 的传输层”。Work 是产品主语，却成了协议里的边角。
2. AC 的验收方式几乎全是“单进程、单客户端、按脚本喂帧”，缺少多端、重连、长会话、无障碍、i18n、键位、真实 UI 消费方的契约测试。
3. “明确不做”把 Work 写、桌面 UI、多客户端全部推给别的 WP，但协议里没有给这些 WP 留下**可扩展的对象与事件形状**；WP22/WP23 只能自己发明，最后必然回到旧 Work 模型。
4. 现状证据与可抄来源做得很扎实，这是 WP21 最值得保留的工程习惯；问题在于“抄来的都是传输层”，没有抄“任务/审批/通知/键位/无障碍”的产品层。

---

## 2. 基于旧 Work 模型的地方与替换

以下逐条给出 WP21 的旧写法、为什么是旧模型、应替换成哪个新对象/决策。编号只为审计引用，不改变原文编号。

### 2.1 Work 读模型

**（1）`work.list` 的字段组合（WP21:267-272）**
旧：`{workId,title,status,updatedAt,runCount,awaitingApproval}`，按 `updatedAt` 降序。
为什么旧：`runCount` 只在“一个 Work 挂一棵子 agent run 树”的模型里有意义；新模型里 Task/Attempt/Run 不是 1:1，Run 是执行事实，验收按任务实例与产物版本绑定（`06-plan-task-graph.md` D3、D6）。`awaitingApproval` 把“等人”压成一个布尔，无法表达等待谁、等多久、是否已超时、是否无回应者。
替换：`WorkSummary` 至少包含 `work_uid`、`header_revision`、`lifecycle`（Planning/Dispatching/AwaitingAcceptance/Blocked/NeedsUser/Done，来自 Work 账本）、`plan {revision, graph_hash, progress}`、`open_obligations`（等待用户/等待审批/等待验证的计数与最老时限）、`acceptance {state, epoch, unverified_since}`、`budget {remaining, degraded_level}`、`focus {owner_client_id, epoch}`、`updated_seq`。排序不能只按 updatedAt：等待用户的 Work 必须优先（`03-conversation-focus.md` D5 ReturnView 排序），列表要带 `as_of_seq`/`incomplete` 水位（`28-work-portfolio.md` D11）。

**（2）`work.get` 的单体 blob（WP21:272）**
旧：`{work, approvals:[ApprovalView], receipts:[...]}` 一次返回。
为什么旧：它假设 Work 只有“头 + 审批 + 回执”三块；新 Work 的可读面至少还有计划前沿、PM 决策、事实版本、证据定位、验收提交/裁定、收件箱、预算、记忆候选、CompileReport、通知与 ack、组合关系。单体 blob 既不可分页，也无法做字段级 ETag，长会话/大 diff 会直接拖死小窗口。
替换：`work.get` 改为**分区读**：`work.header`、`work.plan.frontier`、`work.decisions`（05 D7 `PmRoundRecord`：packet_hash、action、rationale、referenced_fact_ids、budget_before/after、policy_version、model_id、outcome）、`work.receipts`（15 D2：conclusion kind、claims 的 fact/assumption/unverified、applies_to、unknowns、blockers、next_steps、limitations、usage、criterion_coverage）、`work.evidence`（15 D3/D4 内容寻址 + 03 D7 的 Available/Moved/Stale/Missing）、`work.facts`（13 D3 三态 + 13 D7 Admit/Annotate/Suppress/ForceReRead）、`work.acceptance`（16 D5 三态 + AcceptanceKey + epoch）、`work.inbox`（04 D7）、`work.budget`（11 D12 解释与追加）、`work.memory_candidates`（17 D2/D4）、`work.portfolio`（28 D2 关系）、`work.notifications`（27 D9 ack 水位）。每个分区独立 `limit/cursor/etag/as_of_seq`，默认只返回摘要，展开才取全文。

**（3）审批状态域（WP21:272）**
旧：`pending|approved_pending_execution|denied|expired`。
为什么旧：缺少执行中、已执行、失败、结果未知、已被策略/工具变更失效、迟到决定、孤儿决定；也没有 `decisionSeq`、决定来源（人类/auto-review/legacy）、principal/client。新审批中心的状态机是 `Pending→ApprovedPendingExecution→Executing→Executed|Failed|OutcomeUnknown`，或 `Pending→Denied|Expired`，策略变化到 `Invalidated`（19 D6/D7）。
替换：完整状态枚举 + `decisionSeq`、`decisionSource`、`decidedBy {principal_id, client_id}`、`executionSeq`、`outcomeUnknownAt`、`invalidatedReason`、`grantId`、`policySeq`。读模型按 `decisionSeq` 确定性 fold，重复/乱序事实不改变结果（19 D6）。

**（4）把 `accept/reject` 写成客户端写方法/按钮（WP21:35、267-273）**
旧：`work.create|submit|verify|accept|reject|close|fork|recover` 全部归后续 WP，v1 只读；隐含“以后加一个 accept/reject 按钮”即可。
为什么旧：新设计里“提交≠验收”（总览四权分立）；`SubmitForAcceptance` 是 PM 的 10 个动作之一（05 D2），`accept/reject` 是验收门的**裁定结果**，不是人点按钮；自评永不通过（INV-21），Verifier 与 PM/Worker 分离（05 D8）；验收是三态，`Unverified` 仍停留在 Submitted，7 天 TTL、24h/72h 提醒、四种出口（16 D5）；plan 审批绑定 plan revision + steps_digest（04 D13），不是“接受这个 Work”。
替换：客户端只发**带期望版本的 Work 命令**（`work.command {command, expected_revision, idempotency_key}`），命令集是 PM 动作与人类注意力的子集，不含“accept/reject Work”。验收提交/裁定用独立对象：`AcceptanceSubmission {submission_seq, criteria, artifact_digest, test_source, environment, revision}`、`Verdict {Passed|Failed|Unverified, reasons, evidence_locators, acceptance_epoch}`；`Unverified` 必须可展示、可提醒、可转人工，不得渲染成失败或成功。`fork` 走 02 D7 的 fork/reference/detached/import；`merge` 是新 Work + `merged_from`（28 D7）；`close/archive/GC` 走 02 D5/D9；恢复走 20 的 `NeedsManualReconciliation` 而不是客户端 `recover` 按钮；`transfer` 是独立的一等事件（24 D4）。

**（5）`work.get.receipts` 被推迟到审计导出（WP21:272、开放问题 8）**
旧：v1 返回 `[]`，字段依赖 WP24 审计导出。
为什么旧：回执是 Work 的核心读模型（15 D1-D4），不是审计附件；客户端看不到回执就只能看到“完成/未完成”二元，重新落回旧 UI。审计导出是 21，不是协议读面。
替换：回执从第一天就是一等对象，固定 `kiana.receipt.v1` 字段，并带 `consumption`（是否已被 PM 消费）、`limitations`、`unknowns`、`criterion_coverage`。审计导出只做脱敏与打包，不定义读模型。

### 2.2 审批、注意力与计划

**（6）审批卡字段与 `alwaysScopes`（WP21:237-241）**
旧：`approvalId,toolCallId,sessionId,tool,prompt,reason,argsDigest,args,cwd,decisionReason,alwaysScopes,dangerous,expiresAtMs,title`；`alwaysScopes` 只是 session/project/local 三个字符串。
为什么旧：没有 principal/agent 链、工具指纹、policyHash/policySeq、requested vs executed args、resourceScopeDigest、grantId；`session/project/local` 只能表达“存在哪里”，不能表达 TTL、次数、Work 归属、撤销、来源（19 D4）；没有完整 payload 披露与秘密隔离（19 D10）；`dangerous` 只变成 title 前缀，屏幕阅读器和颜色盲用户拿不到结构化风险。
替换：卡片 = 结构化 `ApprovalRequest`：绑定 `principal/agent_chain`、`tool_fingerprint`、`requested_args_digest`、`executed_args_digest?`、`resource_scope_digest`、`policy_hash/policy_seq`、`grant_id?`、`work_uid/run_id/tool_call_id`；展示 `risk {level,reasons[]}`、`reversibility`、`affected_resources[]`、`payload {size, truncated, full_ref, pages}`、`actions[]`（id/label/description/is_destructive/is_primary/disabled_reason/requires_full_view）；秘密用 `SecretUse {name,source,destination,purpose}`，值永不进入卡片/模型/审计；不可信文本加来源标签并转义 ANSI/bidi。`always` 必须预览精确 grant（资源、动作、TTL、次数、scope），默认 Work，跨 Work/global 二次确认（19 D4/D10）。旧 `Approved` 规则降为 `legacy_user_rule`，不当作新 grant。

**（7）审批 TTL 与 headless pending（WP21:243-254）**
旧：沿用 `ApprovalRecord` 600s；headless 无 UI 客户端时卡片仍进 pending、prompt 不被阻塞。
为什么旧：headless 的 Ask 应当**在评估阶段转 Deny**（19 D7），留下一个没人能答的 pending 是隐形的悬挂状态；TTL 不可配置、没有 durable deadline（TUI 关闭也要落 expired）、没有 50%/80% 提醒、没有 OutcomeUnknown/重启对账；同一 Work 的 active Run 应停在 AwaitingApproval，其他 Work 不受影响，同 Work 只允许只读/取消/补证据。
替换：交互式 TTL 默认 10 分钟、可配 1-60 分钟；50%/80% 提醒、100% 写 `Expired` 事实；deadline 由 `kiana-durable` 持久作业执行；headless Ask 直接 Deny；重启时未决 pending 重建并可见，`ApprovedPendingExecution` 无执行事实的重新校验后只自动继续一次，已 dispatch 无 result 写 `outcome_unknown` 并进入 `NeedsManualReconciliation`，禁止自动重放。等待状态用 `AwaitingApproval` 子状态表达，不产生 continuation Run（19 D7）。

**（8）`ui.request` 与人类注意力混用（WP21:256-266）**
旧：`ui.request` 承载扩展的 select/confirm/input/editor/notify/setStatus/setWidget/setTitle；审批卡与扩展 UI 共用 `respond_ui` 通道。
为什么旧：扩展 UI 是“工具向用户要输入”，人类注意力是“Work 需要用户做决定”；两者混在一起会导致高风险决定被普通 select 满足、没有绑定、没有审计、没有沉默语义。新设计要求 ACT/ASK/DEFER、1-3 问 2-5 选项、自由文本永远可用、沉默四态（declined/timed_out/no_responder/expired）、交接包固定 schema、打断预算、claim lease（04 D2/D4/D5/D6/D9/D10/D11）。
替换：拆成 `attention.ask`（带 `ask_id`、`work_uid`、`priority`、`deadline`、`options`、`free_text`、`on_silence`、`handoff_package_ref`）与 `extension.ui.request`（低风险、无 Work 决策语义、可 one-way）；`approval.request` 独立于两者。`notify/setStatus/setWidget/setTitle` 改为服务端事件 + 客户端能力检查，不占 pending 表。

**（9）计划与 Sub-PM 完全缺席（WP21:9-40、96-126）**
旧：方法面没有 plan/portfolio/Sub-PM；可抄来源也没有计划/收件箱/交接。
为什么旧：Work 模式外在“始终和同一个助手说话”，内部靠计划前沿、PM 决策、收件箱/ReturnView、交接包推进；协议不暴露这些，TUI/桌面端只能画 run 树。
替换：增加 `plan.frontier`（06 D2/D12 的确定性进度投影，不用 LLM 总结）、`decision.list`（05 D7）、`inbox.list/read/dismiss`（04 D7）、`handoff.get`（04 D6 固定 schema）、`portfolio.list`（28 D11）、`sub_pm.tree`（07 一层子 Work，默认只暴露汇总与出口契约；06 D13 父级按 locator 下钻）。所有这些都从 Work 账本读，不做乐观 UI（总览 449）。

### 2.3 会话、事件与多端

**（10）事件帧没有 Work 维度（WP21:13、201-213）**
旧：事件 `{v,seq,type,payload}`，按 session 订阅；`type` 是扁平字符串。
为什么旧：新事件至少来自 PM 决策、派发、回执、验收、事实失效、预算、注意力/收件箱、审批、通知、记忆候选、CompileReport；没有 `work_uid/work_revision/run_id/category/actor/caused_by`，客户端无法路由、过滤、去重、回放，也无法区分“对话增量”与“账本事实”。
替换：事件信封增加 `work_uid`、`work_revision`、`run_id?`、`attempt_id?`、`category`、`actor {principal_id,client_id,agent_id}`、`caused_by`、`schema_version`、`trace_id`；`seq` 保持单调。`assistant.delta` 等易丢增量与 `approval.requested`、`acceptance.verdict`、`inbox.item` 等必须至少一次的事件分开投递；增量可合并，事实不可静默丢。事件类型与 payload 进 manifest，客户端不硬编码字符串。

**（11）单活跃会话（WP21:37）**
旧：一个 host 进程只有一个活跃会话，`sessions.open` 替换；桌面按工作区各起一个 sidecar。
为什么旧：这与“同机多客户端共享 Work 状态、focus 单写、view_pin 本地、离线只读”冲突（INV-12、03 D8）。同一 Work 可能同时被 TUI、桌面、浏览器查看；一个客户端切会话不应让另一个客户端的 pending 卡片失效。
替换：协议把 **client** 与 **session** 分开：每个入口注册 `client_id`（24 D7），同一 session 可多 client 订阅；`focus` 是 session 级单写（用户显式动作 + origin/seq，03 D2/D3），客户端只读；`view_pin` 本地，作为提示上报；多客户端通过 `foreground.snapshot/delta` 收敛，不靠“替换会话”。

**（12）冻结 `v=1` 且不表达 Unknown/Unverified（WP21:39）**
旧：本 WP 冻结 `v=1`，多客户端增强归 WP23，不定义 v2。
为什么旧：总览明确要求 WP21“protocol v3 方法；状态从账本读，不做乐观 UI；Unknown/Unverified 可表达”（449）。冻结一个没有三态、没有账本版本、没有 snapshot/delta 的 `v=1`，等于把旧模型写成长期兼容负担。
替换：保留“wire 版本号”没问题，但**第一版 schema 必须能表达** `Unknown`/`Unverified`/`Stale`/`Superseded`/`Watermark` 与 `as_of_seq`；manifest 用 `since` 做增量演进，能力用 `features` 协商，不做“v2 大爆炸”。若坚持叫 `v=1`，它只能是“协议 schema 版本”，不能是“旧 Work 语义冻结版”。

**（13）两客户端 first-wins 就够了吗（WP21:338-344）**
旧：两个 SSE 客户端收到同一张卡，先答生效、后答 `E_UI_REQUEST_GONE already_decided`。
为什么旧：审批中心要求 `decisionSeq`、CAS、同种决定幂等、冲突决定 `Conflict {current}`、执行 lease、`ApprovedPendingExecution` 未取 lease 前 deny-wins、执行后迟到 Deny 只审计、`OutcomeUnknown`、重启对账（19 D6/D7）；还要把 `approval.decided` 广播给所有端，让另一端立即失效，而不是等用户再点才报错。
替换：决定写入带单调 `decisionSeq`；响应冲突返回 `Conflict {current}`；`approval.decided` 事件广播到所有 client；卡片有 `superseded/expired/invalidated` 推送；客户端从账本读当前状态，不做乐观“已批准”。测试要覆盖 TUI 批准 vs 桌面拒绝、断网重连后决定、服务重启后旧卡。

**（14）daemon 全局写开关（WP21:293-304）**
旧：`--serve-allow-writes` 一个布尔，所有写方法共享。
为什么旧：无法表达“桌面可审批、浏览器只读”“TUI 可 control 不可 administer”“legacy token 不能转移/改可见性”；审批必须记录 principal/client/credential（24 D6/D7）。全局开关也不能按方法/动作授权。
替换：每个入口注册 client，短时 token 绑定 `client_id/principal_id/tenant_id/purpose/exp`；daemon 每请求校验，未注册/撤销 401，body/query 不接受 principal/capability；能力分 `read/control/administer`，高危动作只认 `administer`；审批记录 `client_id/credential_id/actor_chain`；`--serve-allow-writes` 保留为兼容别名，但映射为 legacy client 的 `control`（无 administer）。

**（15）全局会话 cookie 与单一 bearer（WP21:312-324）**
旧：配对码换 `kiana_session_<port>` cookie，30 天不刷新；`--serve-token` 作为全局 bearer。
为什么旧：cookie 只证明“看过配对码”，不绑定 principal/client；任何本地进程拿到 bearer 就能以人类身份审批；撤销/轮换/多端审计都做不到（24 D7）。
替换：cookie/token 的 claims 含 `client_id/principal_id/tenant_id/purpose/exp/nonce`；配对码只交换一次短时 token；每个真实入口自动注册并拿 0600 文件或 env/FD 注入；支持撤销与轮换；Unix 走 0600 UDS + peer uid，TCP 仅 loopback/TLS；legacy token 降权为 `legacy-cli` 并打印迁移告警。保留“cookie 名带端口”“Origin==Host”“常量时间比较”。

**（16）慢订阅者只断流（WP21:388-398）**
旧：慢客户端最终 `E_SUBSCRIBER_LAGGED` 或完整序列，二选一。
为什么旧：审批/询问/收件箱/验收事件不可静默丢；只有 `assistant.delta` 可合并。断流后客户端需要能拿 snapshot 恢复，而不是只 replay。
替换：按事件类别做优先级与合并：`delta` 可 coalesce，`approval/attention/inbox/acceptance/fact` 至少一次；溢出错误带 `dropped_from_seq`、`resnapshot_required`、`snapshot_ref`；每 client 独立容量与公平性；保留 10k replay 测试并加 100k/长 transcript 的内存与延迟预算。

**（17）hello 的 limits 固定（WP21:139-149）**
旧：`maxLineBytes/maxInFlight/heartbeatMs/approvalTtlMs` 四个固定值。
为什么旧：缺少协议 schema 版本、Work 账本 schema 版本、server build、principal/tenant/client 身份、locale、能力位、事件保留/水位、snapshot 支持、时钟、附件/diff 上限、审批 TTL 范围。多端和离线都靠这些做兼容与降级。
替换：`hello.result` 增加 `protocol_schema`、`work_ledger_schema`、`server {name,version,build}`、`identity {principal_id,tenant_id,client_id}`（或经 token 解析后回显）、`features[]`、`capabilities[]`、`locale`、`limits {maxLineBytes,maxInFlight,heartbeatMs,approvalTtlMs:{min,default,max},eventRetention,attachmentBytes,diffBytes}`、`serverTimeMs`、`lastSeq/ackWatermark`。daemon 也应有等价协商（HTTP header 或 `POST /rpc` 的 `client` 帧），不能每个请求裸奔。

**（18）安全不变量只覆盖 Web/token（WP21:377-387）**
旧：无 ACAO *、常量时间、无 token/cookie/配对码泄露、E_INTERNAL 固定 message。
为什么旧：没有覆盖审批卡/审计/日志里的秘密（19 D10）、不可信文本的 ANSI/bidi（19 D10）、未授权 Work 的统一 404（24 D5）、出网脱敏（27 D8）、身份合并/预劫持（24 D3）、同 OS 用户恶意软件的威胁模型（24 D2/D7）。
替换：在 AC24 增加：卡片/审计/日志不得出现秘密值；`SecretUse` 只在执行边界解析；所有不可信文本转义 ANSI/bidi 并标来源；未授权读/列表/搜索/导出统一 NotFound；通知出网按收件人投影脱敏；同机同用户进程不在防护范围要写进威胁模型；legacy token 降权。

**（19）向后兼容冻结旧形状（WP21:357-363）**
旧：33 条 RPC、`extension_ui_response`、旧会话/旧日志字节兼容，`export_surface` 只增不改。
为什么旧：兼容本身对；但把旧 `work.*`/审批形状当成新协议的一部分，会让新客户端永远读旧模型。兼容应是**适配层**，不是新读模型。
替换：旧命令保留但标 `legacy`，`manifest` 标 `deprecated`/`replacedBy`；旧 `extension_ui_response` 映射为新 `attention/approval` 的低保真适配（明确“legacy 粒度、无 grant、无绑定”）；旧 `work.list/get` 可保留为只读投影，但新客户端必须走 `work.snapshot`/分区读；旧日志只读恢复，不参与新事件流。

**（20）可抄来源表与开放问题（WP21:96-126、509-522）**
旧：来源表只有 ClaudeCode bridge、codex stdio、opencode server、goose ACP 等传输/会话来源；开放问题把 `work.get.receipts`、host-events 保留、每工作区一个进程等核心问题留空。
为什么旧：缺少注意力/收件箱/键位/无障碍/i18n/长 transcript/大 diff 的来源；把核心对象推迟，后面必然返工。开放问题 6（一工作区一进程）与多客户端冲突；问题 8（回执字段）应撤销；问题 10（事件无上限）与长会话冲突；问题 3（cookie 30 天不刷新）缺撤销；问题 5（无 TLS）需要威胁模型。
替换：来源表补第 4 节的本地模式；开放问题改为“已定的默认 + 待校准参数”，特别是 snapshot/delta、事件保留、审批 TTL 范围、client 注册。

---

## 3. 交互设计弱点

WP21 自称“不做 GUI”，但协议就是 UI 的骨架；以下弱点会直接传给 WP22/30/31。

### 3.1 信息架构

- **会话是主轴线，Work 是侧栏**：方法面以 `sessions.*` 为主，`work.*` 只有 list/get。新产品的第一屏应是 Work/收件箱/focus，transcript 是下钻。协议没有 `inbox.*`、`plan.*`、`acceptance.*`、`receipt.*`、`fact.*`、`budget.*`、`memory.*`、`compile_report.*`、`portfolio.*`、`notification.*`，客户端只能把 `sessions.messages` 当主视图，必然长成旧 run 树。
- **Work 卡片信息不足**：没有当前阶段、等待对象、未知项数、陈旧事实数、验收状态、预算、plan revision、focus owner；UI 只能显示 title/status/runCount。
- **没有确定性排序**：`work.list` 按 updatedAt 降序，事件一来就重排，等待用户的 Work 会被淹没；应使用 ReturnView 的 `(waiting_on_user DESC, open_obligations DESC, last_activity_ms DESC, work_id ASC)`（03 D5）。
- **没有分层信息**：`work.get` 一次给全量，没有摘要/详情/证据三级；用户无法先看“结论 + 未知 + 证据”，再展开。
- **事件无 category/priority**：客户端无法做“审批/询问置顶、delta 合并、遥测折叠”。

### 3.2 空态、错误态、断线态

- **空态混淆**：`{"works":[]}` 同时表示“未开 Work 账本”“没有 Work”“无权限”“离线缓存为空”“筛选为空”。需要 `state: empty|not_enabled|forbidden|offline|filtered` + `reason` + `as_of_seq`；`sessions.list` 同理。空 Work 列表应引导创建/查看示例，而不是显示空白。
- **错误只有自由文本**：`{code,message,retryable,data}` 的 code 是好的，但 message 是英文硬编码，没有 `messageKey/messageArgs/docUrl/traceId/retryAfterMs/suggestedAction`；客户端无法本地化，也无法给出可操作建议。`E_INTERNAL` 固定 message 是安全优点，但用户需要 correlation id 去查日志。
- **断线没有恢复语义**：`E_SEQ_GAP` 只给 `oldestSeq/latestSeq`；客户端要恢复只能从头 replay。没有 `snapshot`、`snapshot_seq`、`resync_required`、`server.restarted`、`last_seq`。
- **重连后不知道哪些请求还 pending**：没有 `pending.list`/`approval.pending`/`attention.pending`；客户端重连后只能等下一次推送，旧卡片可能永远留在屏幕上。应推送 `approval.decided` 并允许 `since` 拉取当前 pending。
- **心跳只是服务端活着**：`server.heartbeat` 没有 client lease/ack；没有 `stale_since_ms`/`degraded` 标志；无法渲染“数据可能过期”的横幅。
- **没有离线性错误**：缺 `E_OFFLINE`、`E_STALE_VIEW`、`E_RESYNC_REQUIRED`、`E_REVISION_CONFLICT` 等可分支的稳定错误。

### 3.3 窄终端与小窗口

- **响应体积无上限**：8 MiB 是传输行上限，不是 UI 渲染上限；`work.get` 可返回全部回执/证据/diff，窄终端直接卡死。需要 `view=summary|detail`、`fields[]`、`limit/cursor`、`maxBytes`、`ETag/If-None-Match`。
- **审批卡可能内联大 payload**：`args/cwd` 原样返回；大 diff/长命令没有 `payloadSize`、`truncated`、`fullPayloadRef`、分页/导出契约。窄终端需要“先摘要、再全屏/分页”，而不是省略号。
- **没有显示能力协商**：`hello` 不交换 `width/height/colorDepth/unicode/reducedMotion`；服务端无法为小窗口选择摘要，客户端只能自己截断。
- **没有布局提示**：参考 opencode 用宽度决定 diff 的 split/unified（`permission.tsx:36`），WP21 没有任何 `layout` 字段；TUI 与桌面会各自发明。

### 3.4 键位冲突

- **协议完全没有动作/键位契约**：审批卡的按钮由各客户端自绘，TUI 与桌面容易把“批准/拒绝/总是允许/查看全文”映射到冲突键；没有 `action id`、`primary/destructive`、`disabledReason`、`requiresConfirmation`、`requiresFullView`。
- **没有输入模式**：拒绝理由需要文本输入，必须定义 `inputMode`、Esc/Ctrl+C/Enter 的归属，避免与全局键冲突；参考 opencode 的 permission reject 是独立 stage + keymap layer（`permission.tsx:283-307`）。
- **服务端应下发动作而不是字母**：`actions[{id,label,description,style,shortcutHint?}]`，客户端做本地键位映射；冲突检测与诊断在客户端，但动作语义由协议固定。

### 3.5 可达性（屏幕阅读器、颜色盲）

- **风险只靠 `[dangerous]` title 前缀**：没有结构化 `risk.level/reasons`、`reversibility`、`affectedResources`，屏幕阅读器只听到一个标题；颜色盲用户也分不清严重性。
- **没有语义角色/标签/焦点顺序**：事件、卡片、收件箱项没有 `a11yLabel`、`role`（dialog/listitem/status）、`announce` 文本；连接断开、审批已决定、预算降级都应主动播报。
- **没有 reduced motion / 高对比 / 光标可见性**：参考 ClaudeCode 用 `CLAUDE_CODE_ACCESSIBILITY` 强制可见光标（`TextInput.tsx:41`），opencode 给 dialog/button 绑定 label（`permission.tsx:309-399`）；WP21 没有对应能力位。
- **大 diff/长命令没有键盘滚动契约**：全屏查看、分页、跳转到风险行都未定义。

### 3.6 国际化

- **所有 message/标题/错误是英文硬编码**：`[dangerous]`、`internal error`、stderr 文案、文档；没有 `hello.locale`、`messageKey`、`messageArgs`、catalog 版本。
- **没有 RTL/bidi 处理**：bidi 既是 i18n 也是安全（Trojan Source）；19 D10 要求转义并显示原始/转义两种形式，WP21 未提。
- **没有复数/日期/数字格式**：审批 TTL、预算、时间戳需要 locale 格式化；协议只给 Unix ms 是好的，但 UI 需要 `locale/timezone`。
- 参考 goose i18n：支持列表含 `zh-CN/zh-TW`，中文别名映射，`navigator.languages` 逐项回退，缺 catalog 回退英文（`i18n/index.ts:27-29,37-44,72-106,130-149`）；WP21 应有同样的 locale 协商与回退契约。

### 3.7 性能（长 transcript、大 diff）

- **长 transcript**：`sessions.messages` 有 50/500 游标是优点；但 `host-events` 无上限（开放问题 10）、10k replay 一次灌入、没有 snapshot/compaction/checkpoint，百万消息会话会拖垮客户端。
- **大 diff**：`permission_card` 可能内联完整 args；没有 `diff.get` 分块、`maxBytes`、流式、`payloadRef`；8 MiB 行上限会直接拒绝大补丁。
- **没有响应缓存**：没有 ETag/If-None-Match、没有 `as_of_seq` 条件请求；多端每端全量拉取。
- **事件没有合并**：`assistant.delta` 高频逐帧推送，慢客户端积压；应按类别合并/限流，审批/收件箱事件优先。
- **测试缺口**：AC25 只测 10k 不丢帧，没有内存/延迟/取消预算；没有 1M 消息、100MB diff、1000 pending 的基准。

### 3.8 多端一致性

- **没有 client 身份**：帧里没有 `client_id/device_id`，服务端无法区分“谁在看、谁在批、谁改了 focus”。
- **没有 read-your-writes**：写请求没有 `expected_revision`/`idempotency_key`，多端同时改同一 Work 只能最后写入；没有 `E_REVISION_CONFLICT + current`。
- **没有 focus 单写/epoch**：多端可能各自认为自己是焦点；协议没有 `focus {owner_client_id,epoch,seq}`，也没有“只有用户显式动作能改焦点”（03 D2/D3）。
- **没有 ack 水位**：一台设备已读/已处理，另一台仍弹旧通知；27 D9 要求 per-principal ack watermark、端点注册、`Seen/Dismissed/Acted` 分离。
- **审批决定不广播**：只有 `E_UI_REQUEST_GONE already_decided`（被动），没有 `approval.decided`（主动）。

### 3.9 离线与重连

- **没有离线只读模式**：断线后客户端应能读本地快照并显示 stale 横幅（03 D8）；WP21 没有 snapshot，也没有 `offline_read_only`。
- **没有 resumable subscription**：只有 `since` seq，没有 `subscription_id`/`resume_token`；进程重启/网络切换后要重新 hello + subscribe，pending UI/审批/focus 状态全丢。
- **没有 client 侧待发送队列语义**：离线时用户输入/审批回答怎么办？应区分 `queued/sending/stranded/starting/steering`（opencode `actions.ts:44-53` 的 pending 状态是很好的参照），并明确“提交≠执行”。
- **服务重启没有显式事件**：seq 能续，但旧 `srv-` 请求 id、pending 卡、订阅都要重建；缺 `server.restarted {last_seq, reason}`。
- **daemon `POST /rpc` 无连接态**：每请求独立鉴权是优点，但也意味着没有订阅/推送关联；需要 `client_id` + `since_seq` + 幂等键。

### 3.10 测试方法缺失

- **协议/UI 契约**：没有“manifest 覆盖所有事件 payload”“protocol.d.ts 能编译并被客户端消费”的测试；开放问题 2 把 tsc 推出 CI，等于不验证消费方。
- **属性/模糊测试**：信封、行框架、UTF-8 跨读、重复 id、深层嵌套、数字边界没有 proptest/cargo-fuzz。
- **重连矩阵**：snapshot/delta 之间断线、离线期间 gap、服务重启时 pending 审批、两客户端批准/拒绝竞争、时钟偏移，都没有。
- **长会话/大 diff 基准**：1M 消息、100MB diff、10k 审批、内存/延迟/取消预算，没有。
- **无障碍/i18n**：没有 label/role/announce 断言，没有 locale catalog 完整性，没有 RTL。
- **键位冲突**：没有测试；参考 codex `conflict_tests.rs:10-38` 直接锁定冲突诊断文案。
- **Work 语义**：没有“Unverified 仍 Submitted”“陈旧事实不显示为当前”“迟到回执不覆盖”“AcceptanceKey 不匹配拒绝”“预算硬停只停派发”的协议级测试。
- **多端**：AC20 只有两个 SSE 客户端；需要 N 客户端、不同 capability（read/control/administer）、一台离线。
- **安全**：没有卡片/审计秘密泄露、bidi/ANSI、404 vs 403、token 轮换/撤销的测试。
- **确定性 golden**：没有带 `Unknown/Unverified/Stale/Superseded` 的 Work 读模型快照；没有每个 Work 对象的 fixture。
- **故障注入**：LocalSet 阻塞、取消中断写、磁盘满、JSONL 半行、DB 损坏。
- **可观测性**：没有 lag/dropped/compaction 的指标断言。

---

## 4. 本地参考项目里更好的做法（全部实际打开）

| 主题 | 路径:行号 | 实际做法 | 对 WP21 的用法 |
|---|---|---|---|
| 明确“不是 JSON-RPC 2.0” | `reference_project/codex/codex-rs/app-server-protocol/src/rpc.rs:1-3` | 注释直说“不发送也不期望 jsonrpc 字段”，仍沿用 Request/Notification/Response/Error 四型 | WP21 已做同样声明，保留；可补 `trace`（同文件 44-56 的可选 W3C Trace Context） |
| stdio 大响应与停机 | `reference_project/codex/codex-rs/app-server-transport/src/transport/stdio.rs:33-34,41-73,116-145,175-179,217-231` | 64KB 缓冲；文件响应特殊路径避免整帧复制；stdin/stdout 专用线程；EOF 也启动 45s 进程级 watchdog | WP21 AC23 的 5s EOF/30s watchdog 可补“进程级绝对上限”，并给大 payload 做流式/缓冲策略 |
| 上下文键位 + 冲突诊断 | `reference_project/codex/codex-rs/tui/src/keymap/bindings.rs:510-519`、`keymap/conflict_tests.rs:10-38` | `approval` 是独立 context，含 `open_fullscreen/approve/approve_for_session/deny/decline/cancel`；同键冲突给出可操作的错误文案 | WP21 至少定义 `action id` 与 `approval` 上下文；客户端可抄冲突诊断测试 |
| 长 transcript 视口 | `reference_project/codex/codex-rs/tui/src/pager_overlay/transcript.rs:1-4,86-100` | 视口独占滚动、换行布局、选择、搜索、live tail；有 reduced motion、browsing footer、Failed 状态 | WP21 的 `sessions.messages` 之外应给 `work.timeline` 分页/搜索/失败态契约 |
| 审批全屏与换行 | `reference_project/codex/codex-rs/tui/src/bottom_pane/approval_overlay.rs:317-342`、`:2378-2395` | 标题 word-wrap，`open_fullscreen` 作为 primary hint，有 Ctrl+Shift+A 打开全屏的测试 | WP21 卡片应带 `open_fullscreen` 动作与 `requires_full_view`，并锁定“长 URL/长命令换行”快照 |
| SSE 订阅者容量与溢出 | `reference_project/opencode/packages/server/src/event-feed.ts:8-13,29-31,48-70,78-83` | 每订阅者 4096 容量；溢出时删除订阅者并 `SubscriberOverflowError`；支持按事件类型过滤；SSE 帧 `data: ...\n\n` | WP21 的 `E_SUBSCRIBER_LAGGED` 应带容量/丢弃区间/是否需 resnapshot，且审批/收件箱事件不参与丢弃 |
| 会话 cookie 轮换即撤销 | `reference_project/opencode/packages/server/src/auth.ts:39-61` | session 用密码派生 key 签名，改密码即撤销全部；cookie 名带端口；`timingSafeEqual` + 长度检查 | WP21 AC18 保留端口名/常量时间；补“轮换/撤销全部会话”语义 |
| 窄终端自适应 diff | `reference_project/opencode/packages/tui/src/routes/session/permission.tsx:36,283,309-399` | 宽度 >120 才 split，否则 unified；<80 用 column；permission 是独立 stage + keymap layer；dialog/button 有语义 label；拒绝带自由文本原因 | WP21 卡片的 `layout/diffView` 应由显示能力协商；拒绝原因应是结构化 `attention` 字段而非可选字符串 |
| 注意力通知去噪 | `reference_project/opencode/packages/tui/src/attention.ts:56-63,78-83,128-181` | 去 ANSI/控制字符，title 80/message 240 上限；按 focus 状态跳过；返回结构化 skip reason（attention_disabled/focused/empty_message 等） | WP21 缺 `attention` 契约；可抄“通知/声音/跳过原因”模型，映射到 04 D8 的四级投递 |
| 提交的中间态 | `reference_project/opencode/packages/session-ui/src/actions.ts:44-53` | 未送达的 prompt 有 `starting/steering/stranded/queued/sending`，可 queue/remove；`sending` 是客户端本地态 | 替代 WP21 的 `accepted:true` 二元；与“提交≠验收”一致，客户端能显示“已提交但未执行” |
| 重连清理陈旧状态 | `reference_project/ClaudeCode/src/hooks/useRemoteSession.ts:421-438,545-555` | `onReconnecting` 清空 runningTaskIds/进行中 tool_use，因为 WS gap 可能漏事件；`onDisconnected` 清 loading；响应超时触发 reconnect | WP21 必须给“重连后清什么/重拉什么”的协议契约，而不是让客户端猜；至少提供 snapshot/resync |
| 桥接状态与错误 UI | `reference_project/ClaudeCode/src/hooks/useReplBridge.tsx:607-613,616-644` | 把 bridge 状态和 URL 写进 transcript；初始化错误进 UI、连续失败计数、定时自动消失 | WP21 的 `server.connected` 不够；应有 `connection.status` 事件与可展示的 error 字段 |
| 终端无障碍开关 | `reference_project/ClaudeCode/src/components/TextInput.tsx:41` | `CLAUDE_CODE_ACCESSIBILITY` 环境变量强制可见光标等 | WP21 的 `hello` 应有 `reducedMotion/accessibility` 能力位；卡片应有 a11y 文本 |
| i18n 回退 | `reference_project/goose/ui/desktop/src/i18n/index.ts:27-29,37-44,72-106,130-149` | 17 个 locale（含 zh-CN/zh-TW）；中文别名归一；`navigator.languages` 逐项回退；缺 catalog 回退英文 | WP21 的 `hello` 应协商 locale 与 catalog 版本；所有错误/事件带 messageKey |
| sidecar 启动/健康 | `reference_project/goose/ui/desktop/src/gooseServe.ts:104-116,120-134,139-154,174-186` | 动态找 loopback 空闲端口；status 探测 1s 超时；ready 30s/100ms 轮询；fatal 行检测 + 100 行错误尾 | `kiana-host` 作为桌面 sidecar 时应有等价 health/ready/fatal 契约，不能只靠 stdout 协议行 |

---

## 5. 值得保留的部分

1. **信封三型与 hello 版本协商**：请求/响应/错误/事件分离，`v` 显式，错误码稳定、`retryable` 明确；这是多客户端协议的正确骨架。
2. **不是 JSON-RPC 2.0 的克制**：不引入 `jsonrpc` 字段、不做 ACP、不新增依赖，减少兼容面。
3. **行框架健壮性**：9 MiB 上限、E_LINE_TOO_LONG 后继续、CRLF、空行、EOF 半行、UTF-8 跨 read、字符串内 `\r` 不剥，测试点很细。
4. **kiana-json 字节稳定 + insta golden + 每方法 fixture + CI `git diff`**：这是 WP21 最有价值的工程约束，继续保留并扩展到新的 Work 对象。
5. **seq + durable JSONL + 补偿重放 + E_SEQ_GAP + 半行恢复 + SIGKILL 测试**：恢复语义扎实；只需在其上增加 snapshot/delta。
6. **同一 dispatch 同时服务 stdio 与 `POST /rpc`**：避免两套实现漂移。
7. **stdout 协议-only、stderr 日志、退出码 143/130、watchdog、最后字节 `\n`**：sidecar 纪律正确。
8. **配对码 + `kiana_session_<port>` + Origin==Host + 常量时间比较 + 拒绝通配/非回环 + 无 ACAO ***：本地 Web 安全基线正确，保留并补 client 绑定/撤销。
9. **结构化 permission_card、TTL、first-wins、过期/重复/晚到 fail-closed、headless 不阻塞 prompt 的意图**：方向对，字段与会话模型需替换。
10. **sessions 只读面的 cursor、header-only 扫描、损坏 header 跳过**：会话 forensic 视图的正确做法。
11. **daemon GET 路由字节不变 + 旧日志兼容**：升级风险控制得好。
12. **背压可观测（E_BUSY、E_SUBSCRIBER_LAGGED、10k replay）**：意识正确，需按事件类别细化。
13. **现状证据的 `path:line` 盘点与可抄来源表**：这是后续 WP 应该继承的工作方法。
14. **明确“不做桌面 GUI、不做远程/TLS/多用户、不做富 UI”**：边界清楚；但协议必须为 WP22/30/31 留下对象与事件，而不是把产品层全部推走。
15. **协议 manifest/protocol.d.ts 生成**：多端一致性的正确基础设施；应把 Work/审批/注意力/收件箱对象也纳入，而不是只覆盖旧方法。

---

## 6. 改造优先级（给下一步 WP21 重写的建议）

1. **先改 AC13**：把“work.list/get 只读 + 拒绝写”扩成“Work 读模型分区 + Work 命令 + 事件分类”，这是全计划的分水岭。
2. **把审批卡从 `PermissionCard` 升级为 `ApprovalRequest`**：先落 19 D5/D6/D10 的绑定、状态机、完整披露，再谈 UI。
3. **加 `foreground.snapshot/delta`、`pending.list`、`approval.decided`、`server.restarted`**：没有这些，多端/重连就是不可用。
4. **加 `attention.ask` 与 `inbox`**：把“人需要做什么”从普通 `ui.request` 里拆出来。
5. **加 `work.snapshot`/`work.timeline` 分页、ETag、字段选择**：解决长 transcript/大 diff/窄终端。
6. **保留 S1-S6、S8-S11 的工程切片**，替换 S7（work/config/auth）中的 work 部分；AC 编号保留，新增 AC27+ 覆盖 Work 读模型、三态、snapshot/delta、多端、a11y/i18n/键位契约。
7. **不要等 WP23 才做多客户端**：INV-12 明确首期就是同机多客户端；协议第一版就要有 client/foreground/ack。
8. **删除或改写开放问题 6/8/10**：一工作区一进程、回执延后、事件无上限，都会把旧模型带回来。
