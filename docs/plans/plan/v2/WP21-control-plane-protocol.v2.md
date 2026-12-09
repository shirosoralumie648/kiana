# WP21（v2）控制面协议：Work 前台快照、增量水位、焦点租约与审批 CAS

> 执行：codex（gpt-6.2-sol），工作目录 `/home/ctyun/code/kiana`（分支 `integration-hardening`）。
> 本文件取代 `/tmp/kplan/plan/WP21-control-plane-protocol.md`（旧版不改），自包含；读完本文件即可实施。
> 术语：**协议 v3** = Work-Centric 语义层 `schema_version = 3`；传输层仍是「一行一个 JSON、`v = 1`」的信封，不引入 JSON-RPC 2.0（审计 §5 第 2 条）。旧客户端按 `legacy` 投影继续工作。
> 硬约束：单线程 `LocalSet`（`AgentSessionRuntime` 是 `!Send`，`rpc_mode.rs:10-17`）；取消一律 `CancellationToken`，不得用超时替代；落盘/协议/模型 JSON 全部走 `kiana-json`，禁止 `serde_json`（现存违例：`crates/kiana-coding-agent/src/app.rs:3009`）；不升级依赖；新增第三方依赖须同步 `ARCHITECTURE.md` 附录 A；`tauri` 永不进根 workspace。
> 日期 2026-11-27。本次重写未重新打开外部仓库，外部实现只作为「可抄模式」且标注未核实，不构成行为依据。

## 0.0 动态 Work 对齐补丁（2026-11-28）

权威依据为 [ROADMAP.md](../../ROADMAP.md)、[00-DYNAMIC-AMENDMENT.md](../../design/work-design/00-DYNAMIC-AMENDMENT.md)及 WP-D0..D4（修订单 §3）。原条款与下列五点冲突时，以本补丁为准。门 B（含 `kiana-evals` 四臂消融）与门 A2 均通过后方可冻结 wire format（§3.1、§6.13、WP21v2-AC01/AC40）。

1. **D7 延期字段与分区降级为可选或 `deferred`**（§0.3 N5/N11、§2.1 第 3 项、§3.1、§6.3–§6.4、§6.7、§6.17、WP21v2-AC02/AC09）。协议 v3 首期保留单机 `client_id` 与本地主体。`portfolio.list`（模块 28）、多租户 `tenant_id` 与跨主体转移语义（模块 24）、外部 OAuth 连接器状态（模块 29）、全存储 `StorageEpoch`（模块 25）均不作为必选校验项。字段可选，延期能力可标为关闭，相应读面可返回 `E_FEATURE_DEFERRED` 或空列表。
2. **验收增补 `SpecTestConflict`**（WP-D3 / ImpossibleBench，§6.5.1 的 `acceptance`、§6.7 的 `acceptance.get`、§6.10）。在 `Passed`、`Failed`、`Unverifiable`、`UserAcceptedUnverified` 之外，增补独立的验收终态/出口 `SpecTestConflict`。绑定冻结条款引用与只读测试复现证据，退出并交由用户裁决，禁止映射为 `Passed` 或普通 `Failed`。
3. **动态执行与局部修复投影**（WP-D1 / AdaptOrch / ALAS / SyncPlan / MAST，§6.2、§6.5.1、§6.7、§6.11、WP21v2-AC07/AC12/AC21）。`WorkForegroundView` 与事件信封的类型化载荷支持展示当前路由（默认 `SingleAgent`，按条件使用 `PmWorkers`）和回退原因、`LocalRepair` 局部修复作用域与 CAS 代次、`DeadlockDetected` 的 wait-for 环路，以及 `FailureEvent` 在线探针告警。WP-D5 默认关闭期间，`sub_pm.tree` 能力位关闭，投影为空。
4. **补齐 `compile.report` 遥测**（WP-D2 / Concord / ReFold，§0.3 N12、§6.7、WP21v2-AC12）。增加 4-Zone 编译策略名（`C1`、`C2_ReFold`、`C3_SCH`）、`cached_input_tokens`、`uncached_input_tokens`、`thinking_reserve`、Concord 预组装对账计数（`Fresh`、`Patched`、`Suppressed`）及 Invalidation Contracts 失效计数。
5. **目标契约修订与意图漂移**（WP-D0 / IntentFlux，§6.7 的 `work.header`、WP21v2-AC09）。`work.header` 的 `GoalContract` 投影携带 `intent_revision` 与激活/墓碑变更记录，供前端展示活跃的 `must_not` 约束。

## 0. v2 变更说明

旧版的三处根因：①信息模型是「会话式编码 CLI + 只读 Work 侧栏」，把 `runCount/awaitingApproval/ApprovalView/accept-reject` 冻进了 `v=1`（审计 `audit-protocol.md:6`）；②没有前台快照/增量与水位，多端只能各自轮询；③没有 Work 维度的写命令、CAS 与三态验收，WP15/WP22 只能各自造 UI 推断。下表逐条给出处置；「引用」列的 `审计(n)` 指 `audit-protocol.md` §2 的编号，`Dn` 指模块 30/31 的决策编号，`Rn/Mn` 指 `ui-contract.md` 的规则/裁决编号。

### 0.1 删除（协议里不再存在）

| # | 删除项（旧版位置） | 理由与引用 | v2 处置 |
|---|---|---|---|
| D1 | `work.graph` 及其子树/边结构（旧 AC13 的 `work.*` 只读族） | 旧 WorkGraph 是 Run/子代理树，与「子 Work 才是委派载体」冲突：00-OVERVIEW P0-4、07 D1/D6、06 D2/D12/D13；审计 (9) | 方法删除；旧客户端调用已知旧名返回 `E_DEPRECATED_METHOD` + `replaced_by`，从未登记的方法名才返回 `E_METHOD_NOT_FOUND`。计划走 `plan.frontier`/`plan.diff`；子代理走 `sub_pm.tree`（depth-1 子 Work，不返回 transcript） |
| D2 | `work.list` 的 `runCount`、`awaitingApproval`、`status` 三字段 | 把旧会话状态冻进协议；审计 (1)；ui-contract §1.2；30 D3/D6；31 D3/D7 | 列表项统一为 `WorkForegroundView` 派生视图（§6.5.1；`WorkTimelineView` 只指模块 03 的折叠时间线，不作 Work 头摘要），四层状态分开携带；不再有聚合 `status` |
| D3 | `work.get` 单体 `{work, approvals, receipts}` | 单包过大、无分页、无 `as_of_seq`；审计 (2)；05 D7、15 D2/D3、13 D3/D7、16 D5、04 D7、11 D12、17 D2、28 D2、27 D9 | 拆成 17 个读分区（19 个方法名，§6.7） |
| D4 | 审批四态 `pending/approved/denied/expired` 与客户端 accept/reject 按钮 | 无法表达 executing/outcomeUnknown/invalidated；审计 (3)(4)；19 D6/D7；ui-contract §1.8；31 D9/D10 | 9 态审批 + `decision_seq`；验收走 `work.command`（§6.9/§6.10） |

| # | 删除项（旧版位置） | 理由与引用 | v2 处置 |
|---|---|---|---|
| D5 | `permission_card` 三按钮 + `alwaysScopes` 字符串数组 | 无 binding、无 SecretUse、无 grant 预览；审计 (6)；19 D4/D10；ui-contract §1.8 R76–R80 | `ApprovalRequest` + `ApprovalBinding`（16 字段）+ `SecretUse` + `actions[]`（§6.9） |
| D6 | 固定 `approvalTtlMs: 600000` | 把 TTL 当常量，无法按租户/风险调；审计 (7)；19 D7 | `approval_ttl_ms: {min: 60000, default: 600000, max: 3600000}`，服务端下发绝对 `deadline_at_ms` |
| D7 | `ui.request`/`respond_ui` 同时承担注意力与扩展 UI | 注意力是产品对象，扩展 UI 是插件能力，混层导致无法做 claim/TTL/审计；审计 (8)；04 D2/D4；M2/M29 | 拆 `attention.*`、`approval.*`、`extension.ui.*`；旧 `extension_ui_response` 仅走低保真适配 |
| D8 | 全局 `--serve-allow-writes`、全局 bearer、30 天 cookie | 无 per-client 身份与能力，无法表达 TUI/桌面/legacy 各自权限；审计 (14)(15)；24 D6/D7；INV-12 | 每连接 `client_id` + 短时 token + `capabilities`；旧开关仅作 legacy 别名（§6.4） |
| D9 | 慢订阅者「断流或完整」二选一 | 无事件分类、无溢出契约，事实事件可能静默丢；审计 (16) | 事实类至少一次，增量可合并；溢出带 `dropped_from_seq/resnapshot_required/snapshot_ref`（§6.11） |
| D10 | 把旧 Work 语义冻结在 `v = 1` | 兼容锚点错位；审计 (12)；00-OVERVIEW:449 | `schema_version = 3` + 每项 `since` + legacy 投影（§6.13） |
| D11 | `work.get.receipts` 恒返回 `[]`、回执推迟 | 回执是验收与展示的一等事实；审计 (5)；15 D1–D4 | `receipts.list`/`receipts.get` 一等对象（§6.7） |
| D12 | 单活跃会话 / 一工作区一进程 | 同机多客户端是既定产品目标；审计 (11)；03 D8；31 D6；INV-12 | client 与 session 分离，多客户端共享一个 host 连接池（§6.4/§6.14） |
| D13 | `work.accept --force`、裸 `finish_work_verification` 旁路 | 用户/PM 不得直接写 Accepted；R2/R71/R73；16 D5；M18；`work_api.rs:115-141` | 只保留 `acceptance.submit/prove/replan/close_or_reconcile/accept_unverified`；`Accepted` 仅验收门可写 |

### 0.2 替换（保留能力，换形状）

| # | 旧形状 | v2 形状 | 理由与引用 |
|---|---|---|---|
| R1 | `hello` 只返回 `protocol/limits/server` 四五个键 | 完整协商：`protocol_schema/work_ledger_schema/server/identity/features/capabilities/locale/limits/server_time_ms/last_seq/ack_watermark` | 审计 (17)；03 D12；30 D12；31 §7.1 |
| R2 | 事件帧 `{v, seq, type, payload}` | v3 信封（15 字段，不含 `v`）：`{v, schema_version, kind, type, work_uid, contract_hash, revision, owner_epoch, seq, watermark, origin, ids[], invalidates[], evidence_refs[], payload, trace_id}` | 审计 (10)；ui-contract §4.2；30 §8.3；M25 |
| R3 | `sessions.subscribe` 同时承担重放与「当前视图」 | 传输重放（`since`）保留；前台语义改为 `foreground.snapshot` + `foreground.delta` | 审计 (10)(11)；03 D12；M21 |
| R4 | `work.list`/`work.get` 旧字段 | `WorkForegroundView` + 17 个读分区（19 个方法名；`work.header/plan.frontier/...`） | 审计 (1)(2)(9)；ui-contract §1.2；31 §8.2 |
| R5 | `permission_card` 15 字段 | `ApprovalRequest`/`ApprovalBinding`/`SecretUse`/`RecoveryProposal` | 审计 (6)(7)；19 D4/D7；ui-contract §1.8 |
| R6 | `E_UI_REQUEST_GONE` 先到先得 | `decision_seq` CAS：`E_CONFLICT{current}`、`expired`、`invalidated`、`superseded` | 审计 (13)；19 D6/D7；31 D6/D9 |
| R7 | `snapshot_seq` | 唯一水位值；字段名按 §6.2 位置规则（信封 `watermark`、hello/snapshot payload `watermark_seq`）；`snapshot_seq` 仅作迁移期只读别名，不落 fixture | 30 §8.1；31 §8.2；ui-contract §4.5 |
| R8 | 33 条 RPC 命令 + 6 条 `work.*` 字符串分发 | manifest 单一来源，命令标 `legacy/deprecated/replacedBy`；旧响应字节不变 | 审计 (19)；现状 `rpc_types.rs:84/:159`、`rpc_mode.rs:1392-1516` |
| R9 | daemon 单 token，`--serve-allow-writes` 全局生效 | 配对码换 cookie，cookie 只换短时 client token；写能力按 client 授予 | 审计 (14)(15)；24 D7 |
| R10 | 扩展 UI 9 方法直接改 UI | 只允许 `notify/setStatus/setWidget/setTitle` 对应事件 + capability 检查；其余进 `extension.ui.*` | 审计 (8)；`ext-api/ui.rs` 9 方法；30 D10 |

### 0.3 新增（旧版没有的协议面）

| # | 新增 | 内容与引用 |
|---|---|---|
| N1 | `ForegroundSnapshot` | 首帧：`schema_version/session_id/watermark_seq/focus/candidates/inbox_counts/work_views`；03 D12；ui-contract §4.1；31 D6 |
| N2 | `ForegroundDelta` + 5 类 `ForegroundEvent` | `focus_changed`、`entry_appended`、`inbox_added`、`inbox_read`、`receipt_status_changed`；不新增第六类（WP22 约定），需要时先改 manifest |
| N3 | watermark 与 resync | 只由服务端推进；`from_seq != last_seq`、>500 事件、>1 MiB、未知 enum 均触发重取（03 D12；31 D6；M25） |
| N4 | 焦点租约 | `focus.use/focus.renew/focus.release`；`focus_epoch + owner_client_id`，10 分钟 TTL、60 秒续租（03 D8；30 D5；31 D5） |
| N5 | 每客户端令牌与能力 | `client_id/principal_id/tenant_id/purpose/exp`；能力 `read/control/administer`（审计 14/15；24 D7） |
| N6 | `work.command` 封闭枚举 | 计划、运行控制、验收、预算、上下文、事实、记忆候选等写操作统一入口，带 `expected_revision/expected_owner_epoch/idempotency_key`（审计 4；05 D7；06 D16；16 D5；31 §8.3） |
| N7 | `approval.decide`/`approval.revoke_grant` | `decision_seq` CAS、批处理只允许批量拒绝（19 D6/D7） |
| N8 | `attention.claim/response/timeout` | claim 60 秒、心跳 20 秒、`claim_epoch` 过期不可回答（04 D4/D8） |
| N9 | `inbox.read`/`inbox.ack`/`inbox.list.counts` | 读 ≠ ack；`dedup_key` 去重；计数只来自服务端（03 D5；04 D7；M1/M29） |
| N10 | `detail.read` + 证据预览 | 只读下钻，覆盖 approval/evidence/plan diff/fact/budget/compile report/audit；`PreviewRequest/Response`（15 D3/D4；31 §8.6） |
| N11 | `ReturnView`/`handoff.get`/`portfolio.list`/`sub_pm.tree` | 四段返回视图；五段交接包；组合关系；depth-1 子 Work（03 D5；04 D6；28 D11；07 D13） |
| N12 | `budget.get`/`memory_candidates.list`/`compile.report` | 预算树、记忆候选（仅候选）、编译报告元数据（11 D12；17 D2/D4；12 D12；31 D14） |
| N13 | `UiError` 与空态代码 | 8 字段稳定错误；五种空态各有唯一主操作（31 §8.2；30 D7） |
| N14 | 三套 ack 不互推 | 通知 Seen/Dismissed/Acted、InboxItem read/ack、ReadReceipt 各自独立（27 D9；M29） |
| N15 | 版本化/迁移/回滚 | `schema_version`、逐项 `since`、未知 kind 前进水位、`contract_hash` 不匹配只读、v1 日志只读迁移（审计 12/19；R99） |
| N16 | 安全不变量扩展 | secrets 不进卡/审计/日志；ANSI/bidi 转义；统一 404；通知脱敏；同 OS 用户威胁模型（审计 18；19 D10；24 D5；27 D8） |
| N17 | 无障碍契约 | 只传 `message_key + message_args`，不传成品句子；枚举 100% 有文案键；不用颜色表达状态（30 D8；31 D11） |
| N18 | 性能预算 | 协议侧 p95 与内存上限写进 AC，UI 侧沿用 30 D9 / 31 D12（§9） |
| N19 | `protocol/` manifest + fixture + CI | 方法/事件/字段/错误码/示例单一来源；`git diff --exit-code -- protocol/` |

### 0.4 保留（旧版的工程强项，不动）

| # | 保留项 | 说明 |
|---|---|---|
| K1 | 不用 JSON-RPC 2.0 | 保持 `{v,id,method,params}`/`{v,id,result}`/`{v,id,error}` 三形状（审计 §5） |
| K2 | 分帧健壮性 | 8 MiB 行上限、CRLF、EOF 半行、UTF-8 截断、`E_LINE_TOO_LONG`（旧 AC04） |
| K3 | `kiana-json` 字节稳定 | 所有协议/落盘 JSON 走 `stringify/sort_js_keys/format_js_number`，insta 字节快照（旧 AC05） |
| K4 | seq + 追加 JSONL + 重放 | 崩溃尾半行恢复、`since` 重放、`E_SEQ_GAP`（旧 AC07/08） |
| K5 | 共享分发与 `RpcServer` | `kiana-host` 复用 `RpcServer`，不复制 39 条 match（`rpc_mode.rs:623/1068/1078`） |
| K6 | stdout 纪律 | stdout 只输出协议 JSONL；日志走 stderr，脱敏轮转（旧 AC21） |
| K7 | Web 安全基线 | 常量时间比较、`Origin == Host`、拒绝通配绑定、无 `Access-Control-Allow-Origin: *`、GET 字节不变（旧 AC17–19） |
| K8 | 会话读面 | `sessions.list/get/messages` 的游标与 header-only 语义保留（旧 AC06） |
| K9 | daemon GET 字节稳定 | 现有页面/静态资源零改动，golden sha256 守住（旧 AC17） |
| K10 | 背压可观测 | 队列深度、丢帧计数、`E_BUSY`（旧 AC25） |
| K11 | `path:line` 证据法 | 所有现状判断带文件与行号；评审可复核 |
| K12 | manifest 生成 d.ts | TS 类型由 schema 生成，禁止手写第二套（审计 §5；31 D15） |

### 0.5 与旧版验收条件的去向

| 旧 AC | 去向 | 说明 |
|---|---|---|
| AC01 manifest/CI | 本版 AC01 | 扩到方法、事件、错误码、字段、fixture 五类 |
| AC02 hello/limits | AC02 | limits 增 `approval_ttl_ms/event_retention/attachment_bytes/diff_bytes` |
| AC03 信封错误 | AC03 | 增 `E_CONFLICT/E_RESYNC_REQUIRED/E_STALE_CLAIM/E_UNSUPPORTED_SCHEMA/E_CAPABILITY_DENIED/E_TOKEN_INVALID/E_RATE_LIMITED` |
| AC04 分帧 | AC04 | 不变，补 9 MiB 与 UTF-8 劈分 |
| AC05 kiana-json golden | AC05 | 不变，扩到 v3 全部 fixture |
| AC06 sessions 读面 | AC09 | 并入分区读；游标/header-only 断言保留 |
| AC07 subscribe/seq/重放 | AC21/AC24 | 拆成信封必需字段 + 心跳/序号语义 |
| AC08 SIGKILL 恢复 | AC20 | 与写租约合并 |
| AC09 prompt 流式/取消 | AC13/AC19 | 写命令 + `CancellationToken` |
| AC10 permission_card | AC14 | 换 `ApprovalRequest`/`ApprovalBinding` |
| AC11 TTL/重复/迟到 | AC14/AC17 | TTL 进审批；重复/迟到进租约与验收 |
| AC12 ui.request/respond_ui | AC17/AC34 | 分离 attention；legacy 映射进 AC34 |
| AC13 `work.*` 只读 | 删除 | `work.graph` 删除；读能力拆入 AC09/AC13 |
| AC14 config | AC36 | 与 settings schema、只读降级合并 |
| AC15 auth.status | AC02/AC36 | 身份进 hello；状态保留 |
| AC16 daemon POST | AC29 | 增 client 身份与能力 |
| AC17 daemon GET | AC30 | 不变 |
| AC18 pairing cookie | AC31 | 增 token 交换与轮换 |
| AC19 bind guard | AC31 | 不变 |
| AC20 daemon 审批卡 | AC14 | 与本地审批同一对象 |
| AC21 host 二进制 | AC32 | 新 crate `kiana-host` |
| AC22 向后兼容 | AC34 | 33+6 条命令字节不变 + 适配清单 |
| AC23 关闭语义 | AC33 | 增进程组与 0 残留 |
| AC24 安全 | AC37 | 增 secrets/ANSI/bidi/脱敏 |
| AC25 并发背压 | AC22/AC39 | 分类合并 + 性能 |
| AC26 DoD | AC40 | 扩文档、门禁、附录 A |

## 1. 目标（可验收的终态）

- **G1 单一前台读模型**：任何客户端只通过 `foreground.snapshot` + `foreground.delta` + `watermark_seq` 获得 Work 前台状态；断线重连先重取快照，不本地补洞（M21/M25）。
- **G2 同机多客户端**：client 与 session 分离；每个连接有独立 `client_id`、能力与令牌；TUI/桌面/daemon/headless 可并存，只有一个焦点写者（03 D8；31 D5）。
- **G3 焦点租约**：`focus.use` 以 `expected_focus_epoch` 做 CAS 获取；10 分钟 TTL、60 秒续租；接管必须显式，失败返回当前持有者，不抢占（30 D5；31 D5）。
- **G4 写入可审计**：所有 Work 写操作经 `work.command` 封闭枚举，带 `expected_revision/expected_owner_epoch/idempotency_key`；同 key 重试只产生一条账本记录（审计 4）。
- **G5 审批 CAS**：审批为 9 态 append-only 事实；`decision_seq` 单次 CAS；批处理只允许批量拒绝；过期/失效/被取代都有推送（19 D6/D7）。
- **G6 验收三态**：`Verdict` 三值 + `GateOutcome` 五值 + `AcceptanceKey`；Unknown/Unverified 必须可表达；`Accepted/Rejected` 只由验收门写；不存在裸 `finish`（16 D5；R2/R73）。
- **G7 只读下钻**：证据、回执、事实、预算、编译报告、计划 diff 走 `detail.read`，带 `as_of_seq`、大小上限与路径 jail；下钻不改变任何状态、不推进水位（15 D3/D4；31 §8.6）。
- **G8 收件箱/返回视图/交接**：`inbox.*`、`return_view.get`、`handoff.get` 为一等只读投影；读 ≠ ack；三套 ack 语义不互推（M1/M29）。
- **G9 版本化与兼容**：`schema_version = 3`；未知 kind 忽略且前进水位，未知 enum 不得映射为成功；`contract_hash` 不匹配只读；旧客户端/旧日志通过单向 legacy 投影继续可用；迁移可回滚（审计 12/19）。
- **G10 可验证**：manifest + fixture + 回放 + insta 尺寸矩阵 + Playwright + 端到端脚本 + 双端共享 fixture；协议改动在 CI 中可被字节级发现（§9）。

## 2. 范围 / 非目标

### 2.1 范围（本 WP 交付）

1. **协议 v3 schema**：`protocol/` 下的 manifest、JSON Schema、生成的 `schema.d.ts`、方法/事件/错误码/枚举/示例；Rust 侧 wire 类型放 `crates/kiana-session-core/src/work_protocol.rs`（全仓唯一来源，TUI/桌面共用）。
2. **前台聚合**：`foreground.snapshot`、`foreground.delta`、5 类事件、`watermark_seq`、resync 阈值、按客户端游标与合并策略。
3. **分区读**：17 个读分区（19 个方法名，§6.7）+ `detail.read` 下钻 + `return_view.get` + `handoff.get` + `portfolio.list` + `sub_pm.tree` + `inbox.*`，全部带 `limit/cursor/etag/as_of_seq`。
4. **写命令**：`work.command` 封闭枚举、`approval.decide/revoke_grant`、`focus.use/renew/release`、`attention.claim/response/timeout`、`inbox.read/ack`、`notify.ack`、`session.prompt` 的 `expected_focus_epoch + idempotency_key`；所有 CAS 冲突形状统一。
5. **`kiana-host`**：新的 workspace 成员 crate（不是第三方依赖），复用 `RpcServer`；stdio JSONL、stdout 纪律、每次启动随机令牌、进程组、崩溃退避、`SessionWriterLease`、5 秒优雅退出。
6. **daemon 面**：`POST /rpc` 同信封 + client 身份/能力；配对码换 cookie；cookie 换短时 token；GET 路由字节不变；绑定与 Origin 防护。
7. **版本化与兼容**：`schema_version=3`、逐项 `since`、legacy 投影、v1 host-events 只读迁移标记、回滚脚本；`contract_hash` 不匹配只读。
8. **协议级质量门**：空态/错误态/断线态/恢复态的形状、结构化错误、a11y 字段、性能预算、安全不变量、fixture/回放/CI。

### 2.2 非目标（明确不做）

- **不做 TUI/桌面 UI**：视图、布局、键位、React 组件归 WP15/WP22/WP23；本 WP 只交付它们消费的协议与 fixture。
- **不引入 Tauri**：不建 `desktop/`、不加 `tauri` 依赖；桌面是独立 workspace，`kiana-host` 无 Tauri 依赖（R101）。
- **不重定义领域语义**：Work/Agent/Run/Context/Event、计划图、回执、事实、验收、审批状态机以 WP-D0 与 `ui-contract.md` §1 为准；协议只投影，不新增第二套「完成」枚举（M23/R99）。
- **不改模型/运行时/Worker/调度实现**：`work.command` 可先落到现有服务，未实现命令返回 `E_NOT_IMPLEMENTED` 并标只读，不伪造成功（M18）。
- **不做远程/多用户/TLS/跨机焦点**：V1 单机、同 OS 用户；TCP 仅 loopback；远程是后续 WP（24 D7 / INV-12）。
- **不换传输**：不引入 JSON-RPC 2.0、ACP、MCP 作为控制面；不改变 v1 帧的分帧规则。
- **不改 daemon GET 字节**：现有页面、静态资源、下载路由零改动（AC30）。
- **不做乐观 UI / 离线写队列 / 本地重放**：断线一律只读；写只在服务端确认后显示 committed（R88；31 D8）。
- **不做第二状态机**：客户端不得自行组合「测试通过 + 接受 = 完成」；四层完成语义只按服务端字段渲染（31 D2；M23）。
- **不做扩展 UI 重构**：9 个 UI 方法只加能力检查与 legacy 映射，不改造扩展 ABI。
- **不做存储引擎/GC/压缩/连接器安装**：只定义协议字段与只读视图（25/29 的实现不在本 WP）。
- **不升级依赖、不新增第三方依赖**；若确实需要，先改 `ARCHITECTURE.md` 附录 A 并单独评审。

## 3. 依赖

### 3.1 上游（必须先有或被本 WP 冻结）

| 上游 | 提供的契约 | 本 WP 消费点 |
|---|---|---|
| WP-D0 领域基线（00-OVERVIEW 路线图） | `WorkHeaderV2`、10 态 lifecycle、`work_uid`、`revision/owner_epoch`、单写者规则 | 信封、快照、CAS |
| 02 账本 | 幂等键、追加日志、单写者、`work_records v3` | `work.command`、迁移 |
| 03 会话/焦点 | `FocusResolution`（4 值）、`ReturnView`、`FocusCandidate`、5 类前台事件、`watermark_seq` | 快照/增量/租约 |
| 04 注意力/收件箱 | `AttentionRequest`、claim TTL、`InboxItem`、`HandoffPacket` | `attention.*`、`inbox.*`、`handoff.get` |
| 05 PM 决策 | `PmRoundRecord`、决策≠执行 | `decisions.list`、`work.command` |
| 06 计划 | `graph_rev/graph_hash`、`PlanView/PlanGraph`、frontier、批准 CAS | `plan.frontier`、`plan.approve/reject` |
| 11 预算 | `BudgetSnapshot`、MicroUsd、reserve/settle | `budget.get`、`budget.*` 命令 |
| 12 上下文 | `CompileReport` 元数据、attestation | `compile.report` |
| 13 事实 | `FactVersion`、`FactState`、`UnknownReason` | `facts.list`、`fact.correct` |
| 15 回执/证据 | `Receipt` 12 字段、`EvidenceManifest`、4 KiB/64 KiB/32 KiB 分级 | `receipts.*`、`evidence.preview` |
| 16 验收 | `Verdict` 3、`GateOutcome` 5、`AcceptanceKey`、`AcceptanceDecision` | `acceptance.get`、验收命令 |
| 19 审批 | `ApprovalRequest`/`ApprovalBinding`/9 态/`decision_seq` | `approval.*` |
| 24 身份 | `client_id/principal_id/tenant_id/purpose`、能力、配对 | hello、token、daemon |
| 27 通知 | `NotificationRecord`、Seen/Dismissed/Acted | `notify.*` |
| 28 组合 | `WorkRelation`、portfolio | `portfolio.list` |
| 07 子 Work | depth-1 子 Work、不返回 transcript | `sub_pm.tree` |

#### 3.1.1 依赖闭包裁定（本批 scope）

**事实核查（2026-11-27）。** `/tmp/kplan/plan/v2/` 当前只有 WP15/21/22/23/24 五份计划；`/tmp/kplan` 全盘没有 WP-D0..WP-D6 的计划文件。代码中 `decision_seq`、`GateOutcome`、`AcceptanceKey`、`WorkHeaderV2`、`outcomeUnknown` 在 `crates/` 下均 0 命中。上表是「目标契约」，不是「已可用依赖」；不得把表内任一行当作已落地。

**本批 scope（方案 b：协议/壳先行，不补写 WP-D0..D6）。**

- 交付：wire 类型与 manifest、JSON Schema、fixture、`kiana-host`、stub 数据源；不交付领域状态机、账本、回执/证据存储、审批/验收实现。
- 数据源注入：`ForegroundSource`（快照/增量）、`WorkCommandSink`（写命令）、`ApprovalSink`（审批）、`AcceptanceSink`（验收）四个 trait 由 `kiana-host` 注入；fixture 实现只回放录制数据，未实现的方法统一返回 `E_NOT_IMPLEMENTED`，禁止伪造成功、禁止用 UI 推断补状态。
- AC 三档：`[contract]` 只用 fixture/stub 即可验证；`[degraded]` 形状可验证但端到端未接真领域；`[blocked]` 必须等上游实现，当前只允许 `#[ignore]` 骨架，不得用 mock 计入 DoD。具体标注见 §7 开头。

| 上游 | 现状 | 本批处置 | 解锁条件 |
|---|---|---|---|
| WP-D0 领域基线 | 无计划、无代码 | 协议层先冻结 `WorkHeaderV2` 最小 wire 字段（`work_uid/revision/owner_epoch/lifecycle`） | WP-D0 落地后做字段映射，不改 wire |
| 02 账本 / 05 PM / 06 计划 / 07 子 Work | 无 v2 计划 | stub 只读视图 + `E_NOT_IMPLEMENTED` 写 | 对应实现 WP 落地 |
| 03 会话/焦点、04 注意力/收件箱 | 无实现；模块文档有结构 | 在本 WP §6.5/§6.7 冻结 wire 投影，fixture 回放 | 模块 03/04 代码落地 |
| 15 回执/证据 | **WP15 v2 是 TUI 计划，不提供持久化** | 回执/证据一律按模块 15 契约 stub；WP15 仅是消费者 | 模块 15 实现 + 存储 WP |
| 16 验收 / 19 审批 | 无实现 | 只冻结错误与命令形状；AC14/AC15/AC28 标 `[blocked]` | 模块 16/19 + WP-D0 |

**跨文件职责纠正（以本节为准）。**

- WP22 第 138 行「WP15 提供回执/证据/验收门的持久化与只读模型」作废：WP15 不持久化、不产出这些领域模型，只消费 TUI；归属为 WP-D0 + 模块 15/16 + 02 账本。
- WP23 第 149 行把 WP15 列为 `FocusMarkerV2`/`FocusResolution`/`ReturnView`/`InboxItem` 的硬依赖提供者，作废：这些类型由模块 03/04 定义，WP21 只冻结其 wire 投影；WP15 不定义协议类型。
- WP15 已在第 254 行对齐 §6.2 的 15 字段事件信封（9 字段写法已不存在）；仍须修：第 254 行的 `limits.eventRetention`/`limits.maxLineBytes` 与第 384 行的 `maxLineBytes` 是 camelCase，按 §6.3 改为 `event_retention`/`max_line_bytes`；第 288 行允许 `expected_epoch` 缺失退回旧行为与 v3 冲突，按 §6.6 统一 `expected_focus_epoch`、缺字段返回 `E_INVALID_PARAMS`，v3 无旧行为回退。
- WP24 AC08 的「离开期间新增回执数 / 未读计数 / 预算变化 / 事实过期数 / since-you-left 摘要」不得由 ReturnView 提供：前两类只能来自 `inbox.list` 的 `counts`/`ForegroundSnapshot.inbox_counts`，预算变化走 `budget.get`，事实过期数走 `facts.list`，摘要删除。WP24 任务需按此改写。
- WP22 第 245 行「`UiError` 固定 7 字段 `code/messageKey/messageArgs/retryable/traceId/actions[]/severity`」作废：按 §6.12 八字段 snake_case；`actions[]`/`severity` 只是 `message_key` 的客户端渲染映射。WP23 R20 同名的 8 个 camelCase 字段一律按 §6.12 改 snake_case。
- WP24 AC08 与 S3 的 `expected_epoch` 一律改为 `expected_focus_epoch`；CAS 失败按 §6.6 返回 `E_CONFLICT{reason:"focus_epoch_mismatch", current}`，不得只给字符串。WP22/WP23 现有 `expected_focus_epoch` 写法保留。
- WP22 AC20/AC26/AC28、WP23 AC13/AC14 依赖真实验收/审批领域，必须标 `[blocked]`；解锁条件分别为 WP-D0 + 模块 16 验收门、模块 19 审批状态机（9 态/16 字段/`decision_seq`）。

### 3.2 下游与顺序（硬顺序）

**WP21（协议）→ WP15（TUI）/ WP22（Desktop MVP）→ WP23（Desktop v1 多客户端）→ WP24（只读消费/产品化）。**

| 下游 | 消费内容 | 可开始条件 | 门 |
|---|---|---|---|
| WP15 TUI | `work_protocol.rs` 类型、`ForegroundSource`、fixture、`focus.use`、错误形状 | S1 即可用 `LocalForegroundSource`；跨进程能力须 AC01–AC12 通过 | 不得自造 snapshot/delta（WP15 已声明） |
| WP22 Desktop MVP | `foreground.snapshot/delta`、`detail.read`、`approval.decide`、验收命令、`UiError` | AC01–AC18 通过 | 不新增协议方法；v0 子集合并回本文件 |
| WP23 Desktop v1 | 多客户端、焦点租约、token/能力、daemon 配对、竞态语义 | AC15/AC16/AC31 通过 | 单写者与竞态测试复用本 WP harness |
| WP24 只读消费 | `return_view`、`portfolio`、`receipts`、`audit`、导出 | AC09–AC12 通过 | 只读；不得引入写路径 |

下游对上游的引用一律以 §3.1.1 的裁定为准：WP22/WP23 不得把 WP15 当作领域/类型提供者；WP22 AC20/AC26/AC28 与 WP23 AC13/AC14 在解锁前只能做 `#[ignore]` 骨架，不计入完成。WP22/WP24 的 `UiError`、焦点 epoch 与 ReturnView 字段以本文件 §6.12/§6.6/§6.7 为唯一来源。

反向依赖禁止：WP21 不得依赖 `kiana-tui`/`kiana-interactive`/React；只依赖 `kiana-session-core`（类型）、`kiana-rpc-print`（分发）、`kiana-json`、`kiana-config`。

### 3.3 硬约束落点

| 约束 | 落点 |
|---|---|
| 单线程 `LocalSet` | `kiana-host` 入口复用 `RpcServer::run_with_input`（`rpc_mode.rs:1078`）；`new_current_thread` + `LocalSet`；`AgentSessionRuntime` 只在本地槽位以 `Rc` 持有；不把会话状态搬进 `spawn` |
| `CancellationToken` | 每个连接一个 token：读循环、命令分发、host 关闭都监听它；客户端断开只取消该连接的 fanout，不取消 Run；禁止 `timeout()` 冒充取消（AC19） |
| `kiana-json` | 所有出站帧用 `kiana_json::stringify`；入站可用 `serde_json` 解析但不得回写；golden 断言字节（AC05） |
| 不升级依赖 | `Cargo.toml` 精确 pin 不动；`kiana-host` 只用 workspace 已有依赖 |
| 新增依赖须同步附录 A | 本 WP 不新增第三方依赖；新增 workspace crate 不属于第三方依赖，但仍需在 `ARCHITECTURE.md` §5 模块树登记 |
| `tauri` 不进根 workspace | `cargo metadata` 断言根 workspace 依赖图无 `tauri`；桌面在独立 workspace（AC32） |

## 4. 现状（证据，均为本次在仓库内实际核对）

### 4.1 传输与分发

- 信封三形状与错误结构在 `crates/kiana-rpc-print/src/rpc_types.rs`：`RpcCommandType` `:84`（33 个变体）、`ALL` `:159`（33 项）、`RpcResponse` `:533`、`RpcSessionState` `:659`、`RpcExtensionUIMethod` `:776`、请求类型 `:807`。`:80-84` 的注释明确：分发按字符串比较，新增命令要同时改枚举、`as_str`、`RpcCommand` 三处。
- `crates/kiana-rpc-print/src/rpc_mode.rs:623` 是 `RpcServer`（含 Mutex 粒度说明）；`:1068`/`:1078` 是 `run`/`run_with_input`；`:1207` `handle_input_line`；`:1268` `handle_command`；`:1392-1516` 是 6 条 `work.*` 字符串分发；`:1937` `get_commands` 只列扩展命令、提示模板与 skill，不含 RPC 命令；`:2224` `RpcUiContext`；`:2879` 大栈线程处理超长行。
- 因此实际命令面是 **33 条类型化 + 6 条 `work.*` 字符串 = 39 条**，与「33 条」的文档口径不一致；v3 必须由 manifest 单一来源收口（AC01/AC34）。

### 4.2 事件、seq 与 daemon

- `crates/kiana-rpc-print/src/event_feed.rs:44-50`：`DEFAULT_QUEUE_CAPACITY=4096`、`DEFAULT_DURABLE_CAPACITY=4096`、`MAX_AHEAD=1024`、`HEARTBEAT_INTERVAL_SECS=15`；`:234` `WireEvent {seq, channel, type, data}`；`:356` `publish`；`:374`/`:433` 用 `kiana_json` 序列化；`:59` `EventChannel {Volatile, Durable}`。
- `crates/kiana-rpc-print/src/daemon.rs:146` 请求处理、`:186` 授权、`:341` 常量时间比较、`:418` `serve_daemon`；配对 cookie 与 GET 静态路由已存在。
- `crates/kiana-session/src/agent_session/types.rs:154` 是 28 类 `AgentSessionEvent`；没有 Work lifecycle、回执、事实、预算、收件箱、交接事件。

### 4.3 Work 与审批的现有数据模型

- `crates/kiana-session/src/subagent/work_store.rs:898` `WorkLifecycle`、`:980` `WorkHeader`、`:1551` `DurableWorkStore`；旧 10 态把 `Accepted/Rejected` 当 Work 状态，与「Accepted 是提交级事实」冲突（00-OVERVIEW P0-4）。
- `crates/kiana-session/src/subagent/verify.rs:88` `WorkVerdict`、`:110` `WorkAcceptanceDecision`。
- `crates/kiana-session/src/approval_broker.rs:25-29` 三个 custom entry 类型（`kiana.approval.request/decision/execution`）、`:145` `ApprovalView`、`:218` `fold_approvals`。
- `crates/kiana-session/src/agent_session/work_api.rs:115-141` 是 `finish_work_verification`（裸 finish 旁路），`crates/kiana-session/src/panel_commands.rs:284` 直接调用；v3 必须从协议面移除该路径（R73/M18）。
- `crates/kiana-session/src/panel_commands.rs:81-111` 面板命令表，`:111` `WORK_COMMAND_USAGE`；`/work` 在 `:69` 被特判。
- 键位：`crates/kiana-tui/src/keybindings.rs:68` 有 47 个 tui id；`crates/kiana-config/src/keybindings/mod.rs:222` 有 43 个 `app.*`；`ctrl+p/ctrl+s/ctrl+a/ctrl+r/ctrl+o/ctrl+t/ctrl+x/ctrl+g/ctrl+d` 等已占用——30 D5 的「不重绑定」约束成立。

### 4.4 缺口（本 WP 要补的）

1. `crates/kiana-session-core/src/work_protocol.rs` **不存在**；全仓没有 `ForegroundSnapshot/ForegroundDelta` 类型。
2. `kiana-host` crate **不存在**；根 workspace 只有 5 个二进制：`kiana`、`kiana-rpc`、`kiana-settings-schema`、`kiana-env`、`kiana-evals`。
3. `desktop/` **不存在**；根 `Cargo.toml` **无 `tauri`**（已核对），符合 R101 的现状，但需持续用 CI 守住。
4. 没有 Work 维度的前台事件、快照、水位；没有 per-client 身份与能力；daemon 仍是单 token + 全局写开关。
5. 没有 `protocol/` manifest、fixture、Playwright、协议回放；`serde_json` 仍有一处出站违例：`crates/kiana-coding-agent/src/app.rs:3009`。
6. 没有 `UiError`/空态/断线态/恢复态的协议形状；这些目前散落在 UI 文案里。

### 4.5 结论

旧版的分帧、seq、kiana-json、daemon 安全与 `RpcServer` 复用是可用的工程底座（§0.4 K1–K12）；缺的是 Work 信息模型与多端写语义。v2 的策略是**在底座上加投影与命令层，不重写传输**。

## 5. 可抄来源

### 5.1 本地设计来源（本次实际打开并核对）

| 来源 | 提供了什么 | 落点 |
|---|---|---|
| `/tmp/kplan/wf-ui/ui-contract.md` §1 对象目录、§2 操作目录、§3 R1–R102、§4 信封/快照、§5 M1–M30 | 对象字段、状态枚举、操作前置/冲突、硬规则、快照字段、模块裁决 | §6 全部字段与 §7 AC 的判据 |
| `/tmp/kplan/wf-ui/audit-protocol.md` §2 (1)–(20)、§5 可保留清单 | 旧协议逐条问题与替换方向；15 条工程强项 | §0 变更说明；§0.4 保留 |
| `/tmp/kplan/work-design/modules/30-tui-work-interaction.md` D1–D12、§8 类型草图、§9 parity、§11 gaps | TUI 消费面：五类事件、focus、空/错/断/恢复、a11y、性能预算、`work_protocol.rs` 落点 | §6.5/6.6/6.12/6.16；WP15 契约 |
| `/tmp/kplan/work-design/modules/31-desktop-work-interaction.md` D1–D15、§7–§13 | 桌面消费面：snapshot/delta、lease、审批中心、`detail.read`、`UiError`、Playwright、CSP、sidecar 生命周期 | §6.4/6.6/6.9/6.12/6.15；WP22 契约 |
| `/tmp/kplan/wf-ui/code-tui-host.md` §5.3/§8/§9 | 现有 Work 字段、事件面、键位、二进制与 UI 规模 | §4 现状 |
| `/tmp/kplan/work-design/00-OVERVIEW.md` | 四权分立、INV-01…INV-22、E1–E8、WP21 映射（protocol v3）、关键路径 | §1/§3/§6.1 |
| `/tmp/kplan/plan/WP21-control-plane-protocol.md`（旧版，只读） | 章节格式、AC 写法、K1–K12 工程底座 | 全文结构与 §0.4 |

### 5.2 外部来源

旧版「可抄来源」表中的外部仓库（Codex/opencode/OpenHands 等）**本次未重新打开**，一律标 `[未核实]`，不作为行为依据；模块 30/31 引用的论文均为 `[转引]`，本文件不引用其具体数字或结论。若实施时需要外部参考，必须先在 PR 描述中给出实际打开的文件与行号，再落地；不得凭标题或记忆写入代码。

## 6. 协议设计

### 6.1 权威分层与单一读模型

四组权威拆分（00-OVERVIEW）：**会话 ≠ Work、决策 ≠ 执行、事实 ≠ 对话/检索、提交 ≠ 验收**。协议层据此定三条铁律：

1. **服务端是唯一事实源**：`revision`、`owner_epoch`、`seq`、`watermark_seq`、`decision_seq`、`AcceptanceKey`、`inbox_counts`、`lease_expires_at_ms` 只由服务端产生；客户端提交的值一律视为 `expected_*`，不匹配就冲突。
2. **客户端只有本地视图状态**：`view_pin`（只看不切）、主题、布局、a11y 偏好、滚动位置；这些不写账本、不跨端、不进协议。
3. **单一前台读模型**：Work 前台状态只能由 `foreground.snapshot` / `foreground.delta` 进入；其它对象一律 `detail.read` 按需拉取。客户端不得用会话消息、文件监听或本地事件重建 Work 状态（M21/M23）。

四层完成语义（`ui-contract.md` §1.1）必须分开携带，任一缺失显示「未产生」，不得推定成功：

| 层 | 字段 | 取值 | 写入者 |
|---|---|---|---|
| L1 运行终态 | `run_terminal` | `Pending/Running/AwaitingApproval`；`Terminal{Success/Failed/TimedOut/Cancelled/Interrupted}` | 运行时/调度 |
| L2 回执 | `last_receipt.status` | `Completed/Partial/Failed/Cancelled/Interrupted` | 回执写入方 |
| L3 验收 | `acceptance.verdict` + `gate_outcome` | `Passed/Failed/Unverified`；`Accept/Reject/StaySubmitted/Superseded/NeedsManualReconciliation` | 验收门 |
| L4 结算 | `header.lifecycle` | `Accepted/UserAcceptedUnverified/Rejected/Closed`（其余为运行态） | 验收门/结算 |

### 6.2 传输与帧

**分帧不变**：UTF-8、一行一个 JSON、`\n` 结尾，行上限 8 MiB；接受 CRLF；EOF 的半行按「不完整请求」丢弃并记录；超限返回 `E_LINE_TOO_LONG` 后关闭该连接。`v` 恒为 `1`，表示分帧/信封代际；语义代际在 `schema_version`。

**wire 命名冻结（跨 Rust/TS/JSON Schema）**：协议层所有字段名一律 snake_case；禁止 `schemaVersion`、`watermarkSeq`、`fromSeq`、`toSeq`、`lastSeq`、`maxLineBytes`、`eventRetention`、`expectedFocusEpoch` 等 camelCase 进入 wire、fixture 或 golden。TS 类型只能由 `work_protocol.rs` 的 Rust 类型经 `protocol/` manifest/JSON Schema 生成，或对生成物做 golden 字节比对；UI 内部模型可 camelCase，但必须在边界转换，不得直接序列化。`limits` 的键同样 snake_case（§6.3）。

四类帧（`kind` 是帧类别，`type` 是领域类型）：

```json
{"v":1,"schema_version":3,"kind":"command","id":"c-12","method":"focus.use","params":{"work_uid":"w_01","expected_focus_epoch":7}}
{"v":1,"schema_version":3,"kind":"result","id":"c-12","result":{"focus_epoch":8,"owner_client_id":"cli_1","lease_expires_at_ms":1764300000000}}
{"v":1,"schema_version":3,"kind":"error","id":"c-12","error":{"code":"E_CONFLICT","message":"focus held","retryable":false,"data":{"current":{"work_uid":"w_02","focus_epoch":7,"owner_client_id":"cli_9"}}}}
{"v":1,"schema_version":3,"kind":"event","type":"foreground.delta","work_uid":"","contract_hash":"","revision":0,"owner_epoch":0,"seq":18422,"watermark":18422,"origin":"srv","ids":[],"invalidates":[],"evidence_refs":[],"payload":{"from_seq":18415,"to_seq":18422,"events":[]},"trace_id":"tr_01"}
```

事件帧必需字段：`schema_version/kind/type/work_uid/contract_hash/revision/owner_epoch/seq/watermark/origin/ids/invalidates/evidence_refs/payload/trace_id`（15 个，不含传输代际 `v`）。会话级事件用 `work_uid: ""`，manifest 标 `scope: session`；Work 级事件 `work_uid` 非空且 `contract_hash` 必需。`seq` 是 JSON number（u64），客户端只接受 `<= 2^53-1`，超出按 `unsupported_state`，不得截断。`origin` 由服务端填写（`srv` 或 `client:<id>`），客户端提交的 `origin` 一律忽略并记一条诊断。

**信封字段数固定为 15（`ENVELOPE_EVENT_FIELDS = 15`）**：上列 15 个字段即事件帧的完整语义信封，不含 `v`；`v` 不得省略也不计入。逐字段由 manifest 生成 JSON Schema，缺任一字段返回 `E_INVALID_PARAMS`（AC03/AC21）。`command/result/error` 帧只有各自的 `{v,id,...}` 形状，不套用事件信封。会话级事件的空值固定为 `work_uid=""`、`contract_hash=""`、`revision=0`、`owner_epoch=0`、`ids=[]`、`invalidates=[]`、`evidence_refs=[]`，不得用 `null` 或省略字段。

**水位命名按位置冻结**：事件信封字段固定为 `watermark`（15 字段之一）；`hello` 与 `foreground.snapshot` 的 payload 内固定为 `watermark_seq`，且必须等于该帧信封的 `watermark`。两者是同一水位值的两个位置名，禁止互换或新增 `snapshot_seq`（仅迁移期只读别名，不落 fixture）。

服务端主动请求沿用旧形状 `id: "srv-<n>"`，只用于 `approval.request`、`attention.ask`、`extension.ui.request` 三类；客户端必须以同 `id` 回复，不得超时后伪造成功。

### 6.3 hello 与版本协商

`hello` 是每个连接的第一帧，必须成功后才能发其它命令。请求：

```json
{"method":"hello","params":{
  "protocol":{"min":1,"max":1},
  "protocol_schema":{"min":3,"max":3},
  "client":{"purpose":"tui","locale":"zh-CN"},
  "features":["foreground.v3","detail.read","approval.cas"],
  "token":null
}}
```

成功结果包含：`protocol`、`protocol_schema`、`server{name,version,build}`、`identity{client_id,principal_id,tenant_id,purpose,expires_at_ms}`、`capabilities[]`、`features[]`（服务端授予的子集）、`locale`、`limits`、`server_time_ms`、`last_seq`、`ack_watermark`、`legacy_projection`。

规则：

- 缺 `protocol_schema` 或 `max < 3`：进入 **legacy 投影**，服务端返回 `schema_version:1`、`legacy_projection:true`，只发旧事件帧与旧响应形状；写能力仅当旧 token 具备且显式开启。
- `min > 3`：`E_PROTOCOL_VERSION`，`data{supported:{min:3,max:3}}`，随后关闭连接。
- 第二次 `hello`：`E_ALREADY_INITIALIZED`。
- `features` 只是客户端声明；未授予的特性不得使用。客户端必须容忍「声明了但未授予」并按只读降级。
- `server_time_ms` 只用于倒计时显示；所有 TTL 以服务端绝对时间为准，客户端时钟不参与判定。
- `contract_hash` 在后续事件/命令中不匹配时，服务端返回 `E_UNSUPPORTED_SCHEMA` 并把该 Work 标只读；客户端不得自行迁移或猜测字段。

`limits` 默认值（初始值，实施后可用实测校准；AC02 断言全部可被服务端覆盖）：

| 键 | 默认 | 说明 |
|---|---|---|
| `max_line_bytes` | 8388608 | 与旧版一致 |
| `max_in_flight` | 64 | 每连接未完成请求上限 |
| `heartbeat_ms` | 15000 | 心跳间隔；心跳不消耗 seq |
| `approval_ttl_ms` | `{min:60000,default:600000,max:3600000}` | 旧版是单一数字；v3 返回对象，legacy 投影返回数字 |
| `event_retention` | `{max_events:100000,max_age_ms:604800000}` | 重放窗口 |
| `attachment_bytes` | 8388608 | 单附件上限 |
| `diff_bytes` | 1048576 | 单次 diff 渲染上限 |
| `snapshot_max_works` | 200 | 快照内 Work 视图上限，超出分页/裁剪 |
| `delta_max_events` | 500 | 超过则要求重取快照 |
| `delta_max_bytes` | 1048576 | 同上 |
| `preview` | `{text:4096,page:65536,diff:32768}` | 证据预览分级 |

上表共 11 个键；其中 `max_line_bytes/max_in_flight/heartbeat_ms/approval_ttl_ms` **四项可协商**（客户端在 `hello` 提出、服务端只能下调并回显于 `effective_limits`，AC02），其余七项由服务端固定并原样回显。键名一律 snake_case，`eventRetention`/`maxLineBytes` 等 camelCase 写法作废。

### 6.4 每客户端身份、令牌与能力

**身份由连接决定，不由请求体决定。** 客户端不得提交 `client_id/principal_id/tenant_id`；出现即 `E_INVALID_PARAMS`。服务端在 `hello` 时分配：

- `client_id`：连接级，稳定到断开；同一物理客户端重连得到新 id，旧 id 的租约按过期处理。
- `principal_id`：进程所属 OS 用户（V1 单机唯一 principal）；`tenant_id` 预留给托管模式，V1 恒为 `local`。
- `purpose`：`tui|desktop|headless|daemon-rpc|extension|test`；用于审计、能力默认值与 UI 语义，不可伪造。
- `exp`：stdio 连接随进程生命周期；TCP 连接 15 分钟，`auth.renew` 续期；过期返回 `E_TOKEN_INVALID`，必须重新配对/重启，不得静默降级。

**能力三档**：`read`（全部读、订阅、`detail.read`）、`control`（Work 写命令、审批决定、焦点）、`administer`（配置写入、配对/撤销、导出、host 重启）。默认：TUI/桌面 `read+control`；headless `read`；extension `read`；legacy token 仅 `read`，只有显式 `--serve-allow-writes` 才给 `control` 并打 `legacy_write:true` 审计。

**令牌来源**：

- stdio（`kiana-host`）：宿主每次启动生成 32 字节随机令牌，经环境变量/继承 fd 传给子进程；首行 `hello` 校验。令牌不进日志、不进 renderer、不进错误消息（31 §7.2）。
- daemon：`POST /pair` 用一次性配对码（60 秒有效，stderr + `0600` 状态文件展示）换 `HttpOnly; SameSite=Strict` cookie（名 `kiana_session_<port>`）；cookie 只用于换取短时 token，不直接用于业务命令；`POST /rpc` 接受 `Authorization: Bearer <token>`。
- UDS：socket 文件 `0600`，`SO_PEERCRED` 校验同 uid；TCP 仅 loopback，拒绝通配/非回环绑定；不提供 TLS（V1 远程非目标）。

**撤销**：`auth.revoke {client_id}` 需 `administer`，立即生效并推送 `client.revoked`；被撤销连接的下一次请求返回 `E_TOKEN_INVALID` 后关闭。`--serve-allow-writes` 不再改变全局状态，只作为「给 legacy client 授予 control」的别名。

威胁模型：同 OS 用户下的任意进程可启动 host/读取自身环境，**同用户恶意软件不在防护范围**；防护目标是跨用户、跨站、浏览器 Origin、误连与令牌泄漏（24 D2/D7）。

### 6.5 前台模型：ForegroundSnapshot / ForegroundDelta / watermark

**首帧**（`hello` 之后、订阅之前）由服务端主动推送 `foreground.snapshot`：

```json
{"v":1,"schema_version":3,"kind":"event","type":"foreground.snapshot","work_uid":"","contract_hash":"","revision":0,"owner_epoch":0,"seq":18422,"watermark":18422,"origin":"srv","ids":[],"invalidates":[],"evidence_refs":[],"trace_id":"tr_02",
 "payload":{
   "schema_version":3,"session_id":"s_7f3","watermark_seq":18422,
   "focus":{"resolution":"applied","work_uid":"w_01","focus_epoch":8,"owner_client_id":"cli_9","lease_expires_at_ms":1764300000000},
   "candidates":[],
   "inbox_counts":{"receipt":0,"failure":1,"needs_user":2,"approval":0,"unread":3},
   "work_views":[{"work_uid":"w_01","header_revision":41,"lifecycle":"Running","run_terminal":{"state":"Terminal","terminal":"Success"},
                  "last_receipt_status":"Completed","acceptance":{"verdict":"Unverified","gate_outcome":"StaySubmitted"},
                  "budget_summary":{"used_micro_usd":1200000,"limit_micro_usd":5000000},
                  "attention_summary":{"blocking":1,"open":2},"timeline_cursor":"e_900","as_of_seq":18422,"incomplete":false}],
   "incomplete":false
}}
```

`focus` 是必填的 `FocusResolution` 对象：不是 `null`、不是缺省、也不是字符串；`None/Applied/Required/RepairRequired` 四值用枚举表达，`None` 的唯一合法形状是 `{"resolution":"none"}`。`Required` 时 `candidates` 非空，且只预览、不自动切换。`inbox_counts` 的键固定为 `receipt/failure/needs_user/approval/unread`（五个，均为服务端计数；`unread` 是派生总数，不参与裁剪优先级）。`work_views` 上限 `snapshot_max_works`，超出按优先级 `attention_summary.blocking > inbox_counts.needs_user > inbox_counts.failure > inbox_counts.receipt` 裁剪并在 `incomplete` 说明；不返回全量 transcript。

#### 6.5.1 前台视图类型（wire 冻结）

`work_views[]` 的元素类型是 **`WorkForegroundView`**（本节唯一定义，固定 11 字段），不是 `WorkTimelineView`，也不存在 `WorkViewRef`：

| 字段 | 类型 | 说明 |
|---|---|---|
| `work_uid` | string | root Work id |
| `header_revision` | u64 | 与 `revision` 同源 |
| `lifecycle` | enum | 10 态；不含聚合 `status` |
| `run_terminal` | object | L1；`state + terminal?` |
| `last_receipt_status` | enum \| null | L2；无回执时显式 `null`（不得省略、不得填 `Completed`） |
| `acceptance` | object | L3；`verdict + gate_outcome` |
| `budget_summary` | object | 只读汇总，整数 MicroUsd |
| `attention_summary` | object | `blocking/open` 计数 |
| `timeline_cursor` | string | 指向模块 03 折叠时间线的游标，不内联时间线 |
| `as_of_seq` | u64 | 该视图水位 |
| `incomplete` | bool | 裁剪/未知枚举时为 true |

- `WorkTimelineView` 保留给模块 03 的折叠时间线：`work_uid/head_entry_id/included_entry_ids/folded_segments/work_view_digest/rebuilt_at_ms`；只用于详情读取，**不得**作为 `work_views[]` 元素或列表项。若需上协议，先改 manifest 增 `detail.read kind=timeline`，不得复用现有 `detail.read` 白名单。
- `WorkViewRef` 从未定义，作废；任何计划/代码出现该名一律视为错误。
- `WorkbenchView`（WP23 §8.1）是桌面端纯 UI 内部聚合，不序列化、不下发、不进 fixture/golden。WP22/WP23 的 `workViews` 若指 wire，类型必须是 `Vec<WorkForegroundView>`；若指 UI 状态，必须改名为 `workbenchView` 并在边界转换。
- TS/JSON Schema 由 Rust wire 类型经 manifest 生成；`WorkForegroundView` 是 Work 头摘要的唯一 wire 类型。

**增量**：`foreground.delta {from_seq, to_seq, events[]}`，事件固定 5 类：`focus_changed`、`entry_appended`、`inbox_added`、`inbox_read`、`receipt_status_changed`。审批、验收、事实的状态变化通过 `entry_appended` 引用 + 按需 `detail.read` 获取，不新增第六类；若要新增，先改 manifest 并升 `schema_version`。

**应用规则**（客户端与服务端测试共用同一实现）：

1. 按 `seq` 升序应用；同一 Work 的 `seq` 单调；重复事件以 `(work_uid, seq)` 去重，幂等。
2. `from_seq` 必须等于本地 `last_seq`；否则整段丢弃，进入 `resync_required`，重取快照，**不做本地补洞**。
3. 单批 > `delta_max_events`（500）或 > `delta_max_bytes`（1 MiB）→ 同样重取。
4. 未知 `type`：忽略事件体、记录 `unknown_event_count`、`last_seq` 前进；不得 panic、不得构造未知对象。
5. 已知 `type` 内出现未知枚举：保留原始字符串，状态置 `unsupported_state`，**不得映射为 Success/Completed/Accepted**。
6. `watermark_seq` 单调不减；`delta.to_seq` 小于本地水位视为重复/乱序，整段丢弃。
7. `server.connected` 与 `server.heartbeat` 不消耗 `seq`；心跳携带 `last_seq/server_time_ms`，45 秒无任何帧判定离线。
8. 重连先 `hello`（或 `auth.renew`）再 `foreground.snapshot`；快照前收到的增量一律丢弃。
9. 快照/增量的缓存键必须含 `session_id + schema_version + as_of_seq`；版本或水位不匹配的缓存直接作废（R48/R99）。

### 6.6 焦点租约

```text
focus.use    {work_uid, expected_focus_epoch}  -> applied{focus_epoch, owner_client_id, lease_expires_at_ms}
                                               | E_CONFLICT{reason:"focus_epoch_mismatch", current{work_uid, focus_epoch, owner_client_id}}
                                               | E_FOCUS_REPAIR_REQUIRED{repair_reason}
focus.renew  {expected_focus_epoch}            -> applied{focus_epoch, lease_expires_at_ms} | E_CONFLICT{...}
focus.release{expected_focus_epoch}            -> applied{released:true, focus_epoch} | E_CONFLICT{...}
```

- **唯一字段名是 `expected_focus_epoch`（snake_case），v3 必填**；`focus.use/renew/release` 三个方法一致。缺失、`null`、或写成 `expected_epoch`/`expectedFocusEpoch` 一律 `E_INVALID_PARAMS`。`0` 表示客户端认为当前无焦点。
- **CAS 失败统一为 `E_CONFLICT`**：`data.reason = "focus_epoch_mismatch"`，`data.current = {work_uid, focus_epoch, owner_client_id}`。不存在 `E_FOCUS_CONFLICT`；不得返回裸 `conflict` 或只给字符串。
- `E_FOCUS_REPAIR_REQUIRED` 只对应 `FocusResolution::RepairRequired`（先修复再操作），不是租约 CAS 的冲突码；两者不得混用。
- **旧无租约行为只作 legacy**：仅当 `hello` 授予 `features:["legacy.focus_no_lease"]` 且 `schema_version < 3` 时才允许缺省；v3 客户端不得可选、不得回退到旧行为。服务端在 v3 下遇到缺字段必须拒绝，不能静默按无租约执行。
- `owner_client_id` 由服务端按连接填写，请求不得携带；`focus_epoch` 单调递增，释放/过期不回收 epoch。
- TTL 600 秒，客户端每 60 秒 `focus.renew`；续租失败立即转只读并显示当前持有者，不重试抢锁。
- 接管必须显式：持有者活跃时，其它客户端只能发 `attention` 的 `TakeoverRequest` 或等待过期；不得用 `focus.use` 强行覆盖。
- 租约过期后，任一有 `control` 能力的客户端可用最后观察到的 epoch 获取；服务端递增 epoch 并广播 `focus_changed`。
- 只有 root Work 可成为焦点；子 Work `focus.use` 返回 `E_INVALID_PARAMS`（R21）。`RepairRequired` 必须先修复（03 D5），不能靠切换绕过。
- 焦点租约**只**门控输入/会话类写：`session.prompt`、`run.steer`、`context.expand` 与 `focus.*`。它**不是**审批或验收的写权限，四类租约彼此独立：

| 租约/序列 | 字段 | TTL/心跳 | 门控 | 冲突形状 |
|---|---|---|---|---|
| 焦点 | `focus_epoch/owner_client_id` | 600s / 60s | 输入、steer、context expand、切焦点 | `E_CONFLICT{reason:"focus_epoch_mismatch",current}` |
| 注意力认领 | `claim_epoch/claimed_by` | 60s / 20s | 回答、稍后、转交 | `E_STALE_CLAIM` |
| 审批 | `decision_seq` | 单次 CAS，无租约 | `approval.decide`、撤销 grant | `E_CONFLICT{current{status, decision_seq}}` |
| 验收 | `AcceptanceKey` | 版本绑定，无租约 | 提交/证明/重规划/对账/用户接受未验证 | `E_CONFLICT{current_key}` |

### 6.7 读面：分区、分页与只读下钻

所有读方法统一参数：`limit`（默认 20 或 50，硬上限 200）、`cursor`（不透明 keyset，禁止 offset）、`etag`（可选，命中返回 `not_modified`）、`as_of_seq`（默认最新；早于保留窗口返回 `E_RETENTION_EXPIRED{earliest_seq}`）。读操作幂等，不推进 `watermark`，不产生账本事件。越权 Work 一律 `E_NOT_FOUND`，不泄露存在性（24 D5）。

**读分区计数冻结**：下表 17 行 = **17 个读分区**；其中 `receipts.list/get` 与 `evidence.list/get` 各是 1 个分区、2 个方法名，故共 **19 个方法名**。任何「12 分区」「12 个读方法」的表述作废。

| 方法 | 返回 | 关键参数 | 备注 |
|---|---|---|---|
| `work.header` | `WorkHeaderV2` + lifecycle + reference | `work_uid` | 不含时间线 |
| `plan.frontier` | `PlanView/PlanNodeView/ProgressView` | `work_uid, as_of_seq` | frontier 可含子 Work 摘要 |
| `plan.diff` | `PlanDelta` | `from_revision, to_revision` | 超 `diff_bytes` 截断并给摘要 |
| `decisions.list` | `PmRoundRecord` | `work_uid, limit, cursor` | 决策≠执行 |
| `receipts.list` / `receipts.get` | `Receipt` 12 字段 | `work_uid, status?, limit` | `unknowns/limitations` 必须完整 |
| `evidence.list` / `evidence.get` | `EvidenceHandle` + `EvidenceManifest` | `work_uid, status?, limit` | 四态 Available/Moved/Stale/Missing |
| `facts.list` | `FactVersion` | `work_uid, state?, limit` | 三态含 Unknown |
| `acceptance.get` | `AcceptanceSnapshot` | `work_uid, as_of_seq` | Verdict/GateOutcome 并列 |
| `inbox.list` | `InboxItem` + `counts`（`receipt/failure/needs_user/approval/unread`） | `kind?, read?, limit` | 四类；`read` 与 `ack` 分离；`counts` 与 snapshot 同源，不单列方法 |
| `budget.get` | `BudgetSnapshot` | `work_uid` | 整数 MicroUsd |
| `memory_candidates.list` | `MemoryCandidate` | `work_uid, state?` | 只是候选，不是记忆 |
| `portfolio.list` | `WorkRelation` | `principal_id?` | 关系不产生授权 |
| `sub_pm.tree` | 子 Work 摘要（depth-1） | `work_uid` | 不返回 transcript；子 Work 最多 Submitted |
| `notifications.list` | `NotificationRecord` | `limit, cursor` | 未读只由 Seen 消除 |
| `compile.report` | `CompileReport` 元数据 | `work_uid, run_id` | 不显示正文；attestation 一次性 |
| `return_view.get` | `ReturnView` 四段（列表，零计数） | `work_uid` | 零 model/token；不重放对话；不返回 count/摘要 |
| `handoff.get` | `HandoffPacket` 五段 | `work_uid` | 缺摘要返回 `E_HANDOFF_INCOMPLETE` |

`ReturnView` 的 wire 形状以模块 03 结构为准，字段固定为 `work, objective, acceptance, last_decision, unseen_receipts, stale_facts, generated_at_ms`。四段固定为：**①回执**（`unseen_receipts` 列表）；**②未完成义务**（`acceptance` 列表）；**③环境差异**（`work.evidence_staleness` + 各证据 `observed_version`，经 `detail.read kind=evidence` 下钻）；**④未决事实**（`stale_facts` 列表）。`objective` 与 `last_decision` 只作上下文，不单独构成第五段；「等你决定」属于 `inbox`/`attention`，不是 ReturnView 段。

- **零计数、零摘要、零模型 token**：禁止 `unread_count/receipt_count/stale_count/budget_delta/since_you_left/model_tokens` 等字段，禁止生成「离开期间 N 件事」的摘要文本。UI 如需数量，只能对收到的列表本地 `len()`，不得回传或进 fixture。
- `inbox_counts` 只属于 `ForegroundSnapshot`/`inbox.list.counts`，与 ReturnView 无关；不得拿它填 ReturnView 的计数。
- 每段条目保持模块 03 的 id/引用形状，外层不新增聚合字段；`generated_at_ms` 只是生成时间，不是水位。

`HandoffPacket` 按状态/严重度、摘要、已完成未完成、风险与未知、下一步五段渲染；`evidence/assumptions/do_nothing/source_version` 原样携带。

`detail.read {kind, id, view?, limit?, cursor?, as_of_seq?}` 是唯一的下钻入口，`kind` 白名单：`return_view|handoff|approval|evidence|plan_diff|fact|budget|compile_report|audit|receipt`。它幂等、只读、不推进水位；返回 `{view, as_of_seq, source_version}`。

#### 6.7.1 证据预览（只读下钻）

`detail.read kind=evidence` 的 `view` 为：

```text
PreviewRequest  = Text{max_bytes<=4096} | Diff{max_bytes<=65536} | Image{max_dimension<=4096} | Pdf{max_pages<=32}
PreviewResponse = Text{content,truncated} | Diff{hunks,truncated} | Image{bytes_ref,width,height}
                | Pdf{pages,bytes_ref} | TooLarge{limit,actual} | Unsupported{reason}
```

- `Text` 首屏 4 KiB，翻页 64 KiB，diff 单页 32 KiB（R67）；超限返回 `TooLarge`，由客户端请求下一页/更大 `max_bytes`，服务端不得静默截断而不标记。
- `bytes_ref` 是 Rust 管理的临时句柄（内容寻址 + TTL），renderer/TUI 拿不到任意路径；预览在 sandbox 渲染，禁脚本、禁外网（31 §8.6）。
- 只允许 `EvidenceHandle.status = Available`；`Moved/Stale/Missing` 返回结构化状态与 `source_version`，不打开任意路径。
- 下钻不改变回执、不改变验收、不推进 `watermark`；`LegacyEvidence` 永久 `Unverifiable`（R68）。

### 6.8 写面：统一命令、幂等与 CAS

所有写方法都遵守：①必须 `control` 或 `administer` 能力；②必须 `idempotency_key`；③必须有服务端绝对时间与 `trace_id`；④成功只是 `accepted/committed`，不返回「已完成」；⑤冲突返回结构化 `current`，不覆盖、不重试抢锁。

| 方法 | 请求要点 | 成功 | 幂等/CAS |
|---|---|---|---|
| `session.prompt` | `session_id?, text, attachments[], expected_focus_epoch, idempotency_key` | `accepted{turn_id, accepted_seq}`，后续走 delta | 焦点 epoch + 幂等键 |
| `work.command` | `work_uid, command, expected_revision?, expected_owner_epoch?, expected_graph_rev?+graph_hash?, acceptance_key?, payload, idempotency_key` | `accepted{command_id, state:"held"}` → 后续 `committed` | revision/owner_epoch/CAS；同 key 只写一次 |
| `approval.decide` | `approval_id, decision_seq, decision: allow_once\|allow_always\|deny, scope?, reason?` | `accepted{decision_seq+1}` / `E_CONFLICT{current{status, decision_seq}}` | `decision_seq` 单次 CAS |
| `approval.decide_batch` | `items[{approval_id,decision_seq}], reason` | 逐项结果 | **只允许 deny**；任一项冲突不静默跳过 |
| `approval.revoke_grant` | `grant_id` | `revoked{effective_at_ms}` | 立即生效；已执行不可回滚 |
| `focus.use/renew/release` | §6.6 | 见 §6.6 | `focus_epoch` |
| `attention.claim` | `request_id` | `applied{claim_epoch,expires_at_ms}` | 60s TTL / 20s 心跳 |
| `attention.response` | `request_id, claim_epoch, outcome, answer?` | `answered{outcome}` | 过期 `E_STALE_CLAIM`；冲突回答拒绝 |
| `attention.timeout` | `request_id, claim_epoch?` | `applied{default_action}` | 仅在 `on_silence` 已定义时；不可逆动作不得默认 Proceed |
| `inbox.read` / `inbox.ack` | `ids[], dedup_key?` | `accepted{unread_count}` | 读≠ack；ack 不改 read |
| `notify.ack` | `id, fact: seen\|dismissed\|acted` | `accepted` | first-wins；三值与 inbox/receipt 不互推 |
| `auth.renew` / `auth.revoke` | `client_id?` | `renewed{expires_at_ms}` / `revoked` | 需 `administer`（renew 除外） |
| `config.set` | `scope, key, value, expected_version?` | `applied{version}` | 白名单 + schema 校验 + 设置锁；需 `administer` |
| `session.interrupt` | `session_id, idempotency_key` | `accepted{interrupt_seq}` | 幂等；取消用 `CancellationToken` |
| `shutdown` | `reason` | `accepted` 后关闭 | 需 `administer` 或 stdio 宿主 |

`work.command.command` 是**封闭枚举**（manifest 为唯一来源，反序列化拒表外值）：`plan.approve/plan.reject/plan.change_goal/plan.force_accept`、`run.pause/run.resume/run.cancel/run.steer`、`acceptance.submit/acceptance.prove/acceptance.replan/acceptance.close_or_reconcile/acceptance.accept_unverified`、`budget.topup_temporary/budget.topup_permanent/budget.accept_partial/budget.wait`、`context.expand/context.recompile`、`fact.correct`、`work.archive/work.deadline.set/work.visibility.change`、`memory.candidate.promote/memory.candidate.discard`、`review.continue/review.request_evidence/review.request_change/review.replan/review.revoke/review.reassign`。**没有** `work.accept`、`work.reject`、`work.verify`、`work.graph`；旧名在 v3 返回 `E_DEPRECATED_METHOD` + `replaced_by`，不执行任何写。

**幂等语义**：同 `idempotency_key` + 同请求摘要 → 返回首次结果（缓存 ≥24h，跨 host 重启持久化）；同 key 不同摘要 → `E_IDEMPOTENCY_MISMATCH`；超出保留期 → `E_IDEMPOTENCY_EXPIRED`。写状态只有 `held/committed/failed/unknown`；断线时 `held` 转 `unknown`，**永不自动重试**，由恢复卡让人处理（31 D8/R82）。

### 6.9 审批：9 态、decision_seq CAS 与恢复

**对象**：`ApprovalRequest`（展示/风险）+ `ApprovalBinding`（不可变绑定，16 字段：`approval_id, work_uid, run_id, tool_call_id, attempt, owner_epoch, tool_fingerprint, args_digest, resource_scope_digest, policy_hash, policy_seq, grant_id, principal_id, agent_chain, binding_version, request_digest`）+ `SecretUse`（只给 purpose/scope，不含值）+ `StandingGrant` + `RecoveryProposal`。展示必须含：风险等级与理由、`Reversibility` 四值、受影响资源、payload 的 `size/truncated/full_ref/pages`、精确 grant 预览、`actions[]`、`legacy_user_rule`（若有）。secret 值永不进入卡片、审计、日志或错误消息；执行边界只接收 `SecretUse` 句柄。

**9 态**（仅这些，不得新增「completed」）：`Pending → ApprovedPendingExecution → Executing → Executed`，以及 `Failed / Denied / Expired / Invalidated / OutcomeUnknown`。审批状态是 append-only 事实，不是 UI 本地状态。

**CAS**：`Pending` 时 `decision_seq = 0`；每次决定必须带观察到的 `decision_seq`；服务端在锁内比对并 `+1`，成功广播 `approval.decided{decision, decision_seq, decided_by, decided_at_ms}`。不匹配返回 `E_CONFLICT{current{status, decision_seq}}`，客户端只重载、不重试。重复提交同 `(approval_id, decision_seq, decision)` 幂等返回当前；同 seq 不同 decision → `E_CONFLICT`。**批量只允许 deny**（`approval.decide_batch`），任一项冲突必须逐项报告，不得静默部分成功。

**TTL**：服务端在请求时计算并持久化绝对 `deadline_at_ms`；默认 10 分钟，可配 1–60 分钟。50%/80% 只发提醒（`attention`/通知），不改变状态；到点写 `approval.expired` 事实。倒计时以服务端时间为准，客户端时钟不参与。headless/无交互客户端遇 `Ask` 一律即时 `Denied`，审计记 `headless_auto_deny`，不得降级为 allow。

**重启与未知**：

- 启动时从账本重建 `Pending` 队列与 deadline；**不自动重放**任何待审批动作。
- `ApprovedPendingExecution` 但无执行事实：重新校验 binding/policy；仍有效则继续一次；策略/绑定变化 → `Invalidated`。
- `Executing` 但无结果：转 `OutcomeUnknown`，生成 `NeedsManualReconciliation`，禁止自动重试。
- 已派发但结果未知：同样 `OutcomeUnknown`；迟到结果只归档为 `LateResultArchived`，不覆盖当前状态（INV-22）。
- `allow_always` 只在本次执行成功后创建 `StandingGrant`，scope 精确到资源，TTL 有上限；`approval.revoke_grant` 立即生效，已执行不可回滚。

事件：`approval.requested`、`approval.decided`、`approval.expired`、`approval.invalidated`、`approval.superseded`、`approval.execution_started`、`approval.execution_result`。前五类按事实至少一次投递；执行两类由执行器写账本，客户端不得自行推断。

### 6.10 验收三态与完成语义

`AcceptanceKey` 是唯一裁决键，字段固定：`work_uid, run_id, submission_seq, epoch, criteria_version, criteria_hash, base, head, artifact_digest, test_source_hash, env, runner_id, verifier_id?, policy_version, hash_scheme`；`id = canonical_hash(key)`。任何验收读写都带该键或由服务端据提交计算后返回，客户端不得自造。

验收动作全部经 `work.command`：

| 命令 | 请求要点 | 结果 | 约束 |
|---|---|---|---|
| `acceptance.submit` | `submission{criteria_version,criteria_hash,base,head,artifact_digest,test_source_hash,env,runner_id,verifier_id?,policy_version}` + `idempotency_key` | `accepted{acceptance_key,submission_seq,as_of_seq}`；随后 gate 事件 | 同 key 幂等；不直接返回 Accepted |
| `acceptance.prove` | `acceptance_key, evidence_refs[]` | `accepted`；只补证据 | 不改 verdict，不写 Accepted |
| `acceptance.replan` | `acceptance_key, plan_revision_reason` | `accepted{new_plan_revision}` | 新修订需重审批 |
| `acceptance.close_or_reconcile` | `acceptance_key, outcome, detail` + 显式确认 | `accepted{closed}` | 仅终态或人工对账；记录对账事实 |
| `acceptance.accept_unverified` | `acceptance_key, reason_code, confirm:true` | `accepted{user_accepted_unverified}` | **仅用户**；二次确认；记录用户与时间 |

- `Verdict` 三值 `Passed/Failed/Unverified` 与 `GateOutcome` 五值 `Accept/Reject/StaySubmitted/Superseded/NeedsManualReconciliation` 并列返回，不得合成一个「完成」。`StaySubmitted` 不等于 Reject；Blocked 必须带子类原因（R70）。
- `AcceptanceDecision` 的 24 个 `ReasonCode`、`Finding` P0–P3、`Decider`（Gate/UserOverride/ManualReconciliation）必须可展示（R71）。`UserAcceptedUnverified` 只由用户路径产生，显示为「未验证（用户接受）」，不得显示「已验收」。
- TTL 7d/24h/72h 到期转 `NeedsManualReconciliation`，**不自动通过**（R72）。
- 只有验收门写 `Accepted/Rejected/Closed`；协议不存在裸 `finish_work_verification`、`work.accept`、`work.reject`、`work.verify`。旧名返回 `E_DEPRECATED_METHOD`，`replaced_by` 指向对应 `work.command`。
- 事件：`acceptance.submitted`、`acceptance.verdict`、`acceptance.decided`、`acceptance.reconciled`、`acceptance.superseded`；均至少一次，客户端只按事件更新，不本地推验收。

**与回执/证据的关系**：`ReceiptVerdict`/`EvidenceVerdict` 只是输入，不能替代 `AcceptanceDecision`（R69）；`Passed` 的测试版本 `tested_sha` 与最终接受的 `accepted_sha` 必须分别展示（23 D8）。

### 6.11 事件分类、合并与背压

| 类别 | 例子 | 投递语义 | 合并 |
|---|---|---|---|
| `delta` | 流式 `entry_appended`、进度、轻量 UI 状态 | 可丢、可合并；最终以快照为准 | 同一 Work 30 秒窗口合并，单次最多 20 条（R95） |
| `fact` | `focus_changed`、`inbox_added/read`、`receipt_status_changed`、`approval.*`、`acceptance.*`、`config.changed`、`client.revoked` | **至少一次**，按 `seq` 有序，客户端按 `(work_uid, seq)` 去重 | 不合并 |
| `snapshot` | `foreground.snapshot` | 全量、可重取 | 不合并 |

- **事实永不静默丢弃**：每客户端队列满时，先丢 `delta` 并累计 `dropped_delta_count`；若 `fact` 队列也满，发送 `overflow{dropped_from_seq,resnapshot_required:true,snapshot_ref}` 并暂停该客户端的增量流，等其重取快照；仍不消费则 `E_BACKPRESSURE` 关闭连接，客户端重连重取。
- 合并只允许发生在 `delta`；必须保留 `ids[]/invalidates[]/evidence_refs[]` 的并集与最终状态，不得把 `fact` 合进 `delta`。
- 顺序：会话内 `seq` 单调；同一 Work 内单调；客户端按 `seq` 排序应用，重复幂等。跨 Work 不保证因果序，只保证同一 Work 内因果。
- **不实现 exactly-once**；以「至少一次 + 幂等 + 快照兜底」满足 R99。
- 背压可观测：`queue_depth`、`dropped_delta_count`、`resync_count`、`slow_client_count` 写入诊断端点；不进入业务事件。
- 同一 Work 的打断提醒 90 秒节流（30 D4/31 D4）是**呈现规则**，由客户端按 `delivery_level` 执行；服务端不得因此丢事实。
- `session.ack {seq}` 可选，仅用于服务端观测与保留策略；不改变账本，也不作为客户端正确性的前提。

### 6.12 空态、错误态、断线态、恢复态

**结构化错误 `UiError`（8 字段，稳定）**：

```json
{"state":"conflict","reason":"focus_held","message_key":"err.focus.held",
 "message_args":["w_02"],"doc_url":"docs/protocol.md#focus","trace_id":"tr_9f",
 "retry_after_ms":null,"suggested_action":{"command":"focus.use","label_key":"action.takeover"}}
```

`state ∈ empty|error|offline|expired|conflict`；`reason` 是稳定代码（不是英文句子）；`message_args` 只放原始值，不拼句子；可选字段缺失**不得**推断成功。协议错误码与 `reason` 分开：错误码给程序，`reason` 给本地化。

**唯一 schema 声明**：`UiError` 只有上述 8 个字段（`state/reason/message_key/message_args/doc_url/trace_id/retry_after_ms/suggested_action`），字段名一律 snake_case；由 Rust wire 类型经 manifest 生成 TS 与 JSON Schema，禁止手写第二套。WP15/WP22/WP23/WP24 不得把 `code/messageKey/messageArgs/retryable/traceId/actions[]/severity` 自定义为协议字段；`actions[]`、`severity` 只能是由 `message_key` 驱动的客户端渲染映射，不序列化、不进 fixture。`suggested_action` 是单个对象，不是数组；`retry_after_ms` 只对可重试错误非空。旧 `message` 字段只在 legacy 投影保留。

**空态**（`state=empty`，五种，各有且只有一个主操作）：`no_work`（新建或打开）、`work_disabled`（启用/切本地）、`no_permission`（申请授权/切换身份）、`offline`（重连/只读浏览）、`filtered_empty`（清除筛选）。空态不得用假数据、不得显示 0 作为「已完成」。

**断线**：TCP EOF/写失败立即判定（≤1 秒），不等心跳；界面持续横幅「只读，最后同步 seq=N」，输入禁用。V1 不做离线写队列、不做本地重放（R88）。重连：指数退避 250/500/1000 ms，最多 3 次，仍失败转 `Failed` 并给日志入口；恢复后先 `hello` 再 `foreground.snapshot`，`held` 写转 `unknown`，由恢复卡处理。

**恢复**：`RecoveryProposal` 九动作 `Resume/RetryStep/MarkExecuted/MarkNotExecutedAndRetry/Abandon/RestoreWorkspace/ReviewLateResult/Defer/Escalate`；每个动作显示是否可逆、影响范围与所需确认；`RestoreWorkspace` 需二次确认；`MarkExecuted` 与 `MarkNotExecutedAndRetry` 互斥；`Abandon` 不可撤销。`OutcomeUnknown` 与 `NeedsManualReconciliation` 分命名空间显示（效果/审批/验收三类不合并），永不自动转成功；`DeadLetter` 可查看与清除（不删审计）；`LateResultArchived` 只进历史，不覆盖当前（INV-22；M9）。

### 6.13 版本化与兼容

**版本规则**：`schema_version` 是语义主版本，当前 `3`；只增字段/枚举值不升主版本，用 `since` 标注；删除字段、改语义、改枚举含义必须升到 `4`，并为旧版本保留至少一个发布周期的只读投影。`v` 只表示分帧代际，不随语义升级。manifest 每项含 `name/kind(scope)/since/removed_at?/replaced_by?/request/response/errors/example`。

**未知处理**（客户端与服务端一致）：未知 `type` 忽略并前进 `last_seq`；未知字段丢弃但计入 `unknown_field_count` 诊断；未知枚举值保留原字符串并显示 `unsupported_state`，**永不映射为 Success/Completed/Accepted**；`contract_hash` 不匹配 → 该 Work 只读 + 升级提示，写命令返回 `E_UNSUPPORTED_SCHEMA`，不得降级渲染或猜字段（31 §8.5；R99）。

**legacy 投影（单向派生，不是第二套实现）**：当 `hello` 缺 `protocol_schema` 或 `max < 3`：

- 响应/事件使用旧形状 `{v,seq,type,payload}` 与旧字段名；v3 字段**缺省**而不是 `null`，保证旧 golden 字节不变。
- `work.list`/`work.get` 保留只读兼容，字段只来自 v3 投影；不再新增字段。
- `extension_ui_response` 映射为低保真 `attention`/`approval` 适配：无 binding、无 grant 预览、无 `decision_seq`；只允许旧的三选一，写前重新校验当前状态，冲突即拒绝。
- 33 条类型化命令 + 6 条 `work.*` 字符串命令的旧响应逐字节保持（AC34）；`work.accept/reject/verify` 在 legacy 下也返回 `E_DEPRECATED_METHOD`，不执行写。
- `export_surface` 只增不减；删除必须先标 `removed_at` 并升主版本。

**事件日志迁移**：

- 旧 `host-events/<session>.jsonl` **不重写**；v3 写 `host-events-v3/<session>.jsonl`，首事件 `seq = 旧 last_seq + 1`。
- 首次启动写 `migration-v3.json`：`{inputs:[{path,sha256,last_seq}],schema_from:1,schema_to:3,migrated_at,counts}`；已存在且输入 sha256 一致则幂等跳过，不一致则拒绝启动并要求人工处理。
- 旧历史在 v3 快照中 `incomplete:true`、`migrated_from:"v1"`，只作为文本时间线可见，不伪造回执/审批/验收事实。
- 回滚：`kiana protocol migrate --rollback` 只删除 `host-events-v3/` 与 marker（先 dry-run 列出将删文件）；旧二进制只读旧目录，因此回滚后立即可用。设置文件的迁移与回滚由 WP01 的 settings 迁移负责，本协议不碰。

### 6.14 安全不变量

1. **secret 零泄漏**：secret 值只存在于执行边界；卡片、审计、日志、错误、事件、快照只出现 `SecretUse{purpose,scope}` 与占位符 `ksh:<handle>:<nonce>`。AC37 用正则扫描全部 fixture 与日志。
2. **注入与转义**：所有外部文本带 `source_kind/trust_label`；渲染前做 ANSI/OSC/bidi 清理；通知标题、OSC 777/9、剪贴板不得包含控制字符；`detail.read view=raw` 必须 nonce 包裹并显式标「原始内容，不执行」（M20）。
3. **越权不可见**：读/写下钻未知或无权限 Work 一律 `E_NOT_FOUND`；仅「方法存在但连接缺 capability」返回 `E_CAPABILITY_DENIED`，不泄露 Work 存在性（24 D5）。
4. **通知脱敏**：按接收者投影裁剪标题/正文/深链参数，不在通知中放 secret、token、绝对路径或未授权标题（27 D8）。
5. **深链**：只接受 `kiana://w/{work_uid}/r/{run_id}?n=&a=&v=&as_of=`，校验长度/字符集/权限；解析结果五态 `Valid/Superseded/Expired/Forbidden/NotFound`，只有 `Valid` 预选，不自动切焦点，不携带命令或令牌（27 D7）。
6. **daemon 基线**：无 `Access-Control-Allow-Origin: *`；`Origin == Host`；常量时间比较；拒绝通配/非回环绑定；cookie `HttpOnly; SameSite=Strict` 且名带端口；配对码一次性、60 秒过期。
7. **host 基线**：每次启动 32 字节随机令牌，不进日志/renderer；stdout 只协议；stderr 脱敏并按 8 MiB×3 轮转；进程组 `setsid`（Windows Job Object），关闭时整组回收。
8. **威胁模型**：同 OS 用户进程互信，恶意软件不在范围；跨用户、跨站、浏览器 Origin、误连、令牌泄漏在范围。该声明必须出现在 `SECURITY.md` 与协议文档中，不夸大防护。

### 6.15 性能与资源预算（协议侧，参考机）

参考机：CI 标签 `perf-ref`（8 vCPU / 16 GiB / SSD），无网络、无模型调用、固定 fixture；预热 5 次、采样 50 次取 p95。协议侧指标（本 WP 负责）：

| 指标 | 预算 |
|---|---|
| 8 MiB 单行解析 + 校验 | p95 ≤ 50 ms |
| 快照构建（200 个 WorkForegroundView） | p95 ≤ 100 ms，序列化 ≤ 8 MiB |
| 增量入队 | p95 ≤ 5 ms |
| 4 客户端 fanout | p95 ≤ 20 ms |
| 冷启动重放 100k 事件 | ≤ 3 s，RSS ≤ 256 MiB |
| host 空闲 CPU | ≤ 5%（60 s 窗口） |
| host RSS | ≤ 150 MiB |
| 慢客户端对其它客户端 p95 的影响 | ≤ 10% |

UI 侧预算沿用模块 30 D9 / 31 D12，由 WP15/WP22 验收，本 WP 提供共享 fixture 与测量脚本：TUI 首屏本地 ≤150 ms、daemon ≤1.5 s；120×40 p95 ≤16 ms、200×50 ≤40 ms；桌面冷启动可见 ≤1.5 s、缓存 ≤500 ms；200 Work 快照首帧 ≤300 ms；delta 帧 p95 ≤16 ms；输入回显 ≤50 ms；桌面总 RSS ≤300 MiB。所有数字是初始预算，实测后只允许在 PR 中附测量报告再调整，不得静默放宽。

### 6.16 双端一致性与无障碍契约

- **文案只传键**：所有面向用户的文本用 `message_key + message_args`；协议不传成品句子，不传英文兜底文案。`protocol/message-keys.json` 必须覆盖 §1 全部枚举与 `UiError.reason`，CI 校验 100%（AC38）。
- **状态不靠颜色**：wire 类型不出现 `color/hex` 字段；每个状态有 `label_key` 与图标语义；颜色由前端主题映射（NO_COLOR/色盲模式在客户端）。
- **顺序即语义**：快照数组顺序与详情字段顺序必须稳定；`KIANA_A11Y=1` 线性模式直接按该顺序朗读，不依赖视觉分组（30 D8）。
- **语言**：`hello.locale` 协商 `zh-CN`/`en`，缺省 `zh-CN`，回退 `en`；数字/时间/货币由客户端按 locale 格式化，协议只给整数与毫秒时间戳。
- **可操作**：每个空态/错误态必须有且只有一个主操作（`suggested_action`），且该操作在键盘上可达；审批对话框 `role=alertdialog`、焦点陷阱、默认焦点在 Deny（31 D9）。
- **尺寸矩阵**：TUI 40×15/60×20/80×24/120×40/200×50；桌面 1440/1024/960 宽 + 200% zoom + 窄屏；两端共享同一 fixture 的语义断言（§9）。

### 6.17 daemon 面：可写入口与只读入口分离

现状（已核实）：`crates/kiana-rpc-print/src/daemon.rs:146 handle`、`:186 authorized`、`:341 constant_time_eq`、`:418 serve_daemon`。daemon 现有 GET 只读面必须保持不变（AC30 用 golden sha256 锁定），本规划新增独立的 **POST /rpc** 控制面：

| 路径 | 方法 | 语义 | 鉴权 |
|---|---|---|---|
| 既有只读路由 | GET | 字节不变，不加 CORS 头 | 现状 token/cookie 不变 |
| `/pair` | POST | 一次性配对码换会话 cookie | 配对码 60 s、5 次/分钟限流 |
| `/rpc` | POST | v3 请求/响应/事件（application/json，可 `?stream=1` 走 SSE 分帧） | cookie + `X-Kiana-Client` |

`POST /rpc` 状态码映射：畸形 JSON / 缺 `schema_version` → 400；Origin≠Host、cookie 无效、无 `X-Kiana-Client` → 403（不区分原因，统一 `E_TOKEN_INVALID`）；`Content-Type` 非 `application/json` → 415；体 > 8 MiB → 413；配对/握手超限 → 429；宿主忙（writer lease 被占）→ 503 + `retry_after_ms`。响应体一律 v3 envelope，错误不泄漏内部路径。

能力位：daemon 启动默认 **只读**；`--serve-control` 开启控制能力，配对时才可签发含 `control` 的令牌；旧 `--serve-allow-writes` 仅作为 `--serve-control` 的弃用别名，且只对 legacy 客户端生效（写一条 deprecation 审计）。令牌 15 分钟过期，`auth.renew` 轮换，`auth.revoke` 立即失效（内存吊销表 + 定期落盘）；cookie 名 `kiana_session_<port>`，`HttpOnly; SameSite=Strict; Path=/`。`/rpc` 的 GET 写请求（`work.command` 等）必须 `Content-Type` 正确且带 `Origin`；不接受 query 传参。

只读白名单（无 control 也可用）：`sessions.list/get/messages`、`config.get`、`auth.status`、`work.header/plan.frontier/plan.diff/decisions.list/receipts.*/evidence.*/facts.list/acceptance.get/inbox.list/budget.get/memory_candidates.list/portfolio.list/sub_pm.tree/notifications.list/compile.report/return_view.get/handoff.get/detail.read`、`foreground.snapshot/delta`、`events.subscribe`。白名单之外一律 `E_CAPABILITY_DENIED`，不做“默认允许”。

### 6.18 kiana-host 进程生命周期

新建 `crates/kiana-host`（workspace 成员，第三方依赖为零；仅 `kiana-*` 与 std/tokio 现有版本）。职责：在 LocalSet 上跑 `RpcServer`，stdin/stdout 走 v1 行分帧（`v=1`），承载 v3 语义；**同一 workspace 只有一个 host 进程**，多个窗口/客户端通过 `client_register` 多路复用。

- **启动**：`kiana-host --session <path> [--token-env KIANA_HOST_TOKEN] [--log <path>]`。先拿 `SessionWriterLease`（`session_writer_lease.rs:4-9,22,65,100`，跨进程 flock，失败返回 `Busy` 且**写 0 字节**），再绑定 stdin；拿不到 lease 直接 stderr 报 `E_SESSION_BUSY` 退出码 4。stdout 在收到首个 `hello` 前不输出任何字节；启动失败只写 stderr（脱敏），退出码非 0。
- **stdout 纪律**：stdout 只允许协议帧；panic hook、tracing、任何 debug 输出一律重定向 stderr；`#[deny(clippy::print_stdout)]` 于 crate 级。stderr 按 8 MiB × 3 轮转。
- **重启**：客户端侧监督，退避 250/500/1000 ms，最多 3 次；宿主重启后客户端必须重发 `hello` 并重新拉快照，**不回放本地事件**；连续失败 3 次进入 `offline` 并给恢复卡片。
- **关闭**：收到 `shutdown` → 取消 `CancellationToken`（请求→dispatch→session 全链）→ flush 事件日志（≤5 s）→ 退出 0；超时由父进程杀进程组。SIGTERM=143、SIGINT=130。不产生残留子进程。
- **端口/管道安全**：stdio 模式无网络面；若未来加 `--listen`，只能 loopback、拒绝 `0.0.0.0`、带 token 文件 0600，且必须另开 ADR。

## 7. 验收条件（WP21v2-AC01 … AC40）

每条格式：**场景** / **验证**（测试名或方法）/ **通过阈值** / **反例**（必须不通过的输入）/ **兼容**。测试默认落 `crates/kiana-rpc-print/tests/protocol_*.rs` 与 `crates/kiana-session-core/src/work_protocol.rs` 单测；跨端用例落 `protocol/tests/`。

**AC 状态图例（按 §3.1.1 裁定）：**

- `[contract]`：只依赖 manifest/fixture/stub，本批必须全绿并计入 DoD。
- `[degraded]`：协议形状可验证，但数据源仍是 fixture/stub，端到端未接真领域；可绿但不得宣称完整能力。
- `[blocked]`：依赖 WP-D0/模块 15/16/19；本批只允许 `#[ignore]` 骨架，**不得用 mock 计入 DoD**；上游落地并替换数据源后再转绿。

状态分配：AC01–AC08、AC19–AC27、AC29–AC40 为 `[contract]`；AC09–AC13、AC16–AC18 为 `[degraded]`；AC14、AC15、AC28 为 `[blocked]`。标题末尾未标注状态的 AC 一律按本分配取 `[contract]`；`[degraded]`/`[blocked]` 必须标在标题末尾。

#### WP21v2-AC01 协议清单是唯一真源

- 场景：方法、事件、枚举、错误码只能来自 `protocol/manifest.json`，Rust 类型与 fixture 由它生成/校验。
- 验证：`protocol_manifest_matches_committed_files`（生成物与提交物逐字节比较）；`protocol_methods_and_events_have_fixtures`（每个 method/event 至少 1 请求 + 1 响应/事件 fixture）；CI 步骤 `git diff --exit-code -- protocol/`。
- 通过阈值：0 差异；覆盖率 100%（§1 表内全部条目）；`protocol/manifest.json` 顶层含 `schema_version: 3` 与每个方法的 `since`。
- 反例：在 Rust 里手写未登记的方法名、fixture 缺失、生成后未提交——三种都必须让 CI 红。
- 兼容：manifest 只增不改既有条目语义；删除/改名须 `schema_version=4`。

#### WP21v2-AC02 握手与能力协商 `[contract]`

- 场景：新客户端、legacy 客户端、声明不支持的能力、请求越界 limits。
- 验证：`protocol_replay::hello_negotiation_v3`（发 `hello {protocol_schema:3, capabilities, limits}`，断言回包含 `session_id/watermark_seq/server_caps/effective_limits`）；`hello_legacy_client_projection`（`protocol_schema` 缺省 → 回 v1 投影）。
- 通过阈值：v3 客户端拿到 `focus` 必填对象且为 `FocusResolution` 四值之一；无焦点时必须是 `{"resolution":"none"}`，不得为 `null`/缺省/字符串；4 项 limits 全部可被服务端下调并回显 `effective_limits`（`max_line_bytes/max_in_flight/heartbeat_ms/approval_ttl_ms`，键名 snake_case）；legacy 回包字段与旧字节一致（sha256）。
- 反例：`protocol_schema:2` 想用 v3 方法 → `E_UNSUPPORTED_SCHEMA`；`max_line_bytes` 请求超过服务端上限 → 回显服务端值而非报错；重复 `hello` 不得重置 watermark。
- 兼容：v1 客户端永不收到 v3-only 字段（用 `deny_unknown_fields` 反测）。

#### WP21v2-AC03 envelope 与错误码 `[contract]`

- 场景：四类帧（command/result/error/event）的必填字段缺失、错误码分发、错误不可被当成功。
- 验证：`envelope_event_required_fields`（15 字段 × 缺一，`ENVELOPE_EVENT_FIELDS = 15`）；`command_result_error_envelope_shapes`（三类只校验各自形状，不得套用事件信封）；`error_code_matrix`（`E_CONFLICT/E_INVALID_PARAMS/E_NOT_IMPLEMENTED/E_FOCUS_REPAIR_REQUIRED/E_IDEMPOTENCY_MISMATCH/E_RESYNC_REQUIRED/E_STALE_CLAIM/E_UNSUPPORTED_SCHEMA/E_CAPABILITY_DENIED/E_TOKEN_INVALID/E_RATE_LIMITED/E_DEPRECATED_METHOD/E_METHOD_NOT_FOUND` 各 1 例，其余错误码按 manifest 逐项补齐）。
- 通过阈值：事件帧 15 字段 100% 必填（不含 `v`）；`command/result/error` 帧只按各自形状校验；未知 `kind` 回 `E_UNSUPPORTED_SCHEMA` 且不携带 `payload`；所有 `kind=error` 帧含 `code/message/retryable`（`data` 可空），投影到 UI 时再按 §6.12 生成 `UiError`；错误帧永不含 `result`。
- 反例：缺 `watermark` 的 event 必须解析失败；`kind=result` 却带 `error` 字段必须失败；把 command 帧按 15 字段事件信封校验必须失败。
- 兼容：v1 帧结构不变（`v=1` 行分帧）；v3 只在 `schema_version>=3` 下启用。

#### WP21v2-AC04 行分帧与编码边界

- 场景：8 MiB 上限、CRLF、EOF 半行、UTF-8 跨字节切分、空行、NUL、连续多帧粘包。
- 验证：`framing_edge_cases`（11 个用例的表驱动）；`framing_8mib_boundary`（8 MiB−1 / 8 MiB / 8 MiB+1）。
- 通过阈值：恰好 8 MiB 通过、+1 回 `E_LINE_TOO_LONG` 且后续帧仍可解析；CRLF 当 LF；EOF 半行丢弃并计一次协议错误，不崩溃；UTF-8 跨 chunk 由解码器缓冲恢复，0 次替换字符。
- 反例：出现 NUL → 整帧拒绝；空行 → 忽略且不推进 seq；一个 read 里 3 帧必须按序处理。
- 兼容：v1 客户端同样受 8 MiB 保护；错误码在 v1 投影为原有 `error` 字符串。

#### WP21v2-AC05 出站 JSON 全部走 kiana-json

- 场景：所有落盘、发给模型、进入协议流的 JSON。
- 验证：`protocol_json_golden_sha256`（100 个 fixture 的字节 sha256 入 golden）；静态扫描 `grep -rn "serde_json::to_(value|string)" crates/kiana-rpc-print crates/kiana-host crates/kiana-session-core` 只允许出现在测试与解析入站处；修复已核实的 `crates/kiana-coding-agent/src/app.rs:3009`（出站事件改用 `kiana_json::stringify`）。
- 通过阈值：100 个 golden 字节稳定；扫描 0 处违规；数字格式覆盖整数/浮点/2^53−1/负数 0；键序稳定。
- 反例：直接 `serde_json::to_string` 生成事件 → 扫描必须红；快照两次序列化字节不同 → golden 必须红。
- 兼容：已有落盘数据不重写；格式变化走版本化迁移。

#### WP21v2-AC06 快照 + 增量的收敛性

- 场景：从一个快照开始，依次应用 200 条增量，与直接构建快照对比。
- 验证：`snapshot_delta_convergence`（200 事件，5 类各 40）；3 组 fixture 的最终 `ForegroundSnapshot` 与 `snapshot_at(watermark_seq)` 字节相等。
- 通过阈值：字段级 100% 相等（含数组顺序）；`inbox_counts`、`work_views`、`candidates` 全等；应用增量后 `watermark_seq == to_seq`。
- 反例：顺序颠倒的增量 → `E_RESYNC_REQUIRED`，不得局部合并；缺 `focus` 的快照 → 解析失败。
- 兼容：v1 客户端只拿事件，不拿快照；`foreground.snapshot` 对 v1 返回 `E_UNSUPPORTED_SCHEMA`。

#### WP21v2-AC07 快照 schema 与未知枚举

- 场景：快照携带未知 `lifecycle/verdict/gate_outcome` 值、未知字段、缺字段。
- 验证：`snapshot_unknown_enum_is_unsupported_state`；`snapshot_unknown_field_forward_compat`。
- 通过阈值：未知枚举 → 该项 `state=unsupported_state` 且 `label_key="state.unsupported"`，**不得**降级成 success/completed；未知字段被忽略但 `watermark_seq` 正常推进；缺必填字段 → 整帧拒绝。
- 反例：把未知 `GateOutcome` 显示为 Accept → 测试必须红；未知枚举导致整条快照丢弃 → 测试必须红（应逐项降级）。
- 兼容：新增枚举值属于 additive，manifest `since` 标注，`schema_version` 仍为 3。

#### WP21v2-AC08 断点、乱序、重复与重同步

- 场景：gap（`from_seq != last_seq`）、seq 回退、重复帧、单批 >500 事件、单批 >1 MiB。
- 验证：`resync_on_gap_or_regression`（4 个用例）；`resync_on_overflow`（>500 / >1 MiB）；`duplicate_seq_is_idempotent`。
- 通过阈值：gap/回退 → 客户端丢弃本地增量、重拉快照，最终与 `snapshot_at(to_seq)` 字节相等；>500 或 >1 MiB → 服务端主动 `E_RESYNC_REQUIRED` + 快照；重复 `(work_uid, seq)` 只应用一次，界面无重复条目；0 次静默修补。
- 反例：客户端自行“补齐”缺失 seq → 测试必须红；服务端在 gap 时继续追加增量 → 测试必须红。
- 兼容：v1 客户端无增量语义，不受影响；`E_RESYNC_REQUIRED` 在 v1 投影为可读错误串。

#### WP21v2-AC09 分区读取：limit / cursor / etag / as_of_seq `[degraded]`

- 场景：17 个读分区（19 个方法名，§6.7）各取首页、翻页、按版本续读。
- 验证：`reads_partition_matrix`（17 分区 / 19 方法 × 24 fixture）；`read_cursor_keyset_not_offset`（插入新行后旧 cursor 不跳项）；`read_etag_304`（etag 命中返回 `not_modified`）。
- 通过阈值：每分区 fixture 全绿；分页无重复无遗漏；`as_of_seq` 读取与当时快照一致；keyset 分页在 1000 行并发插入下 0 重复；4 KiB 首屏 / 64 KiB 页 / 32 KiB diff 上限生效。
- 反例：offset 分页在插入后跳项 → 测试必须红；`limit` 超上限不 clamp → 测试必须红。
- 兼容：v1 的 `sessions.get` 等接口字节不变；新分区仅 v3 可见。

#### WP21v2-AC10 证据只读下钻与路径隔离 `[degraded]`

- 场景：文本/ diff / 图片 / PDF 预览，超大与不支持类型，路径逃逸。
- 验证：`preview_matrix`（9 例）；`preview_path_jail`（`../`、绝对路径、symlink 逃逸、`file://`、UNC）；`preview_roundtrip_budget`（≤2 次往返）。
- 通过阈值：9 例返回 `Text/Diff/Image/Pdf/TooLarge/Unsupported` 之一且带 `truncated`；逃逸 5 例全部 `E_NOT_FOUND`（不区分“存在但拒绝”）；文本 ≤ 4096 B 首屏、≤ 64 KiB/页；diff ≤ 32 KiB；证据预览**零写入**（只读连接）。
- 反例：预览返回可执行内容或外链 → 测试必须红；`LegacyEvidence` 被标 `Verified` → 测试必须红（只能 `Unverifiable`，R68）。
- 兼容：旧证据条目只读投影，不迁移不改写；`EvidenceVerdict` 与 `AcceptanceDecision` 不混用（R69）。

#### WP21v2-AC11 ReturnView / 收件箱投影 `[degraded]`

- 场景：四类 `InboxItem`（approval / attention / acceptance / notification）各 1 条 + 去重 + 已读未确认 + ReturnView 四段。
- 验证：`inbox_four_kinds_and_dedup`；`inbox_read_not_ack`；`return_view_four_segments_list_shapes`；`return_view_no_counts_no_model`。
- 通过阈值：四类齐全且 `dedup_key` 相同只出现 1 条；`inbox.read` 不改 `status`（read ≠ ack ≠ decide，9 组交叉断言）；`ReturnView` 字段恰为 `work/objective/acceptance/last_decision/unseen_receipts/stale_facts/generated_at_ms`，四段分别是 `unseen_receipts` 列表、`acceptance` 列表、`work.evidence_staleness` + 证据 `observed_version`（经 `detail.read kind=evidence`）、`stale_facts` 列表；**零 count/零 model token/零摘要**，不得出现 `unread_count/receipt_count/stale_count/budget_delta/since_you_left`；`ForegroundSnapshot.inbox_counts` 只与 `inbox.list` 返回的 `counts` 一致（该计数不属于 ReturnView）。
- 反例：`inbox.read` 顺带把审批标已决 → 测试必须红；同一审批在两个窗口显示不同 `status` → 测试必须红；ReturnView 出现计数字段或「离开期间 N 件事」文本 → 测试必须红。
- 兼容：v1 无 inbox，legacy 客户端仅见既有通知列表；不删旧通知接口。

#### WP21v2-AC12 预算 / CompileReport / Sub-PM 只读投影 `[degraded]`

- 场景：预算阈值（50%/80%/100%）、CompileReport 的 failed/unknown 项、Sub-PM 树三层。
- 验证：`budget_projection_thresholds`；`compile_report_unknown_not_success`；`sub_pm_tree_depth_and_cycles`（含环检测）。
- 通过阈值：预算 3 档触发正确 `label_key`；CompileReport 中 `unknown` 明确列出，不并入 success；Sub-PM 树 ≤ 5 层、环 → `E_INVALID` 而非栈溢出；只读接口 0 写入（journal 空）。
- 反例：预算 100% 仍显示绿色/正常 → 测试必须红；CompileReport 把 unknown 计为通过 → 测试必须红。
- 兼容：预算字段只增；旧 `budget` 视图字段保留。

#### WP21v2-AC13 写入口 `work.command`：幂等与 CAS `[degraded]`

- 场景：同一 `command_id` 重放、并发两个客户端改同一目标、版本过期、闭集外命令。
- 验证：`work_command_idempotent`（12 例：plan/run/acceptance/budget/context/fact/archive/review 各组）；`work_command_cas_conflict`；`work_command_closed_enum`。
- 通过阈值：重放返回首次结果且 journal 只 1 条；版本冲突返回 `E_CONFLICT` 且附 `current`（新 revision + 可读状态）；已删除的旧方法名（`work.accept`、`work.graph.*`）→ `E_DEPRECATED_METHOD` + `replaced_by`，从未登记的方法名 → `E_METHOD_NOT_FOUND`，两者均 **0 写入**；每个命令有 `expected_revision` 时必校验。
- 反例：重放产生第二条 journal → 测试必须红；冲突时静默覆盖 → 测试必须红；`work.accept` 写入成功 → 测试必须红。
- 兼容：旧 `work.accept/reject/verify` 保留方法名，返回 `E_DEPRECATED_METHOD` + 迁移指引，不写盘。

#### WP21v2-AC14 审批九态与 decision_seq CAS `[blocked]`

- 场景：Pending→Approve/Deny/Expire/Invalidate；Executing→Executed/Failed/OutcomeUnknown；批量拒绝；`decision_seq` 竞争。
- 验证：`approval_state_machine_matrix`（9 态 × 合法/非法迁移）；`approval_decision_seq_cas`（两客户端同时 decide，100 轮）；`approval_batch_deny_only`；`approval_ttl_fake_clock`（1/10/60 分钟边界）。
- 通过阈值：非法迁移 100% 拒绝且状态不变；并发 decide 恰 1 个成功、另一个 `E_CONFLICT`，0 双执行、0 双通知；批量仅允许 Deny；TTL 到点 → `Expired`，fake clock 下 0 依赖真实 sleep；headless 下 Ask → Deny（不挂起）。
- 反例：Deny 后仍执行 → 测试必须红；`OutcomeUnknown` 自动重放 → 测试必须红（只能人工对账）。
- 兼容：`approval_broker.rs:145 ApprovalView / :218 fold_approvals` 的既有折叠逻辑复用；旧审批记录只读投影，九态由新账本推导。
- 解锁与状态：依赖 WP-D0 + 模块 19 审批状态机；当前只允许 `#[ignore]` 骨架，不得用 mock 计入 DoD。

#### WP21v2-AC15 双客户端竞态：审批 / 验收 / 焦点 `[blocked]`

- 场景：两个客户端（TUI + 桌面）同时对同一 Work 审批、验收、抢焦点，重复 100 轮。
- 验证：`dual_client_races`（3 类 × 100 轮，确定性调度种子固定）；`no_double_notify`。
- 通过阈值：每轮恰 1 个赢家；0 次双写、0 次双通知、0 次焦点双持有；输家收到 `E_CONFLICT/E_STALE_CLAIM` + `current`；双方最终视图字节一致。
- 反例：两个客户端都显示“已接受”但账本只有一条 → 测试必须红；通知发两次 → 测试必须红。
- 兼容：焦点冲突不影响审批/验收（四把租约独立，AC16/AC17 佐证）。
- 解锁与状态：审批/验收竞态依赖 WP-D0 + 模块 19 + 模块 16；解锁前只保留 `#[ignore]` 骨架，双客户端焦点部分可先用 stub 覆盖，但不得计入本 AC 完成。

#### WP21v2-AC16 焦点租约 `[degraded]`

- 场景：获取/续租/释放、过期、抢占、旧 epoch 写入、非焦点客户端写 session。
- 验证：`focus_lease_lifecycle`（6 例）；`focus_lease_fake_clock`（600 s 过期 / 60 s 续租）；`focus_gates_session_writes_only`。
- 通过阈值：过期后旧 `expected_focus_epoch` CAS 失败 → `E_CONFLICT` + `data.reason="focus_epoch_mismatch"` + `data.current{work_uid,focus_epoch,owner_client_id}`；`focus.use/renew/release` 缺 `expected_focus_epoch` → `E_INVALID_PARAMS`（v3 无 `legacy.focus_no_lease` 回退）；焦点持有者写 `session.prompt` 成功，非持有者被拒；**审批/验收不被焦点阻断**（4 组断言）；续租间隔 60 s，lease 600 s。
- 反例：焦点过期后本地继续接受输入并落库 → 测试必须红；焦点持有者能替他人审批 → 测试必须红。
- 兼容：v1 客户端不发 `focus.use`（旧会话语义无焦点），发了返回 `E_UNSUPPORTED_SCHEMA`；无租约行为只在 `hello` 授予 `legacy.focus_no_lease` 且 `schema_version < 3` 时成立，v3 不存在「永久焦点」。

#### WP21v2-AC17 注意请求 claim `[degraded]`

- 场景：`attention.claim` 60 s claim、20 s 心跳、响应、超时转交。
- 验证：`attention_claim_lifecycle`（7 例）；`attention_stale_claim`。
- 通过阈值：claim 过期 → 他人可抢，旧持有者响应得 `E_STALE_CLAIM`；响应只能由当前 claim 持有者提交；超时按策略升级（Defer/Escalate），0 条永久悬挂；四类 `DeliveryLevel` 行为符合表。
- 反例：无 claim 直接 `attention.response` → 测试必须红；超时后请求消失且无记录 → 测试必须红。
- 兼容：旧 Ask 审批与 attention 并行存在，legacy 仅见 Ask。

#### WP21v2-AC18 三种“确认”不可互推 `[degraded]`

- 场景：`inbox.ack`、`approval.decide`、`acceptance.submit` 交叉调用。
- 验证：`ack_decision_acceptance_are_independent`（9 组交叉断言）。
- 通过阈值：9 组全部保持各自状态不变（例：ack 后 approval 仍 Pending；decide 后 inbox 仍 unread；acceptance.submit 不改 approval）；审计各记各的。
- 反例：任一操作隐式完成另一操作 → 测试必须红，并在错误信息里指出是哪一组。
- 兼容：旧“通知已读”映射到 `inbox.read`，不映射到 ack。

#### WP21v2-AC19 取消语义

- 场景：请求在解析、排队、执行、写盘前四个阶段被取消。
- 验证：`cancellation_at_four_stages`；`no_timeout_substitution`（静态扫描禁止用 `timeout(` 替代取消路径）。
- 通过阈值：四阶段均返回 `Cancelled` 并释放 in-flight 配额；取消后 0 残留任务、0 半写 journal；`CancellationToken` 沿 request→dispatch→session 显式传递（代码审查 + 单测钩子计数）。
- 反例：取消后仍产生一次写 → 测试必须红；用 500 ms 超时假装取消 → 扫描必须红。
- 兼容：v1 客户端 `session.interrupt` 语义不变。

#### WP21v2-AC20 单写者租约

- 场景：同一 session 启动第二个 host / 第二个进程；宿主崩溃重启。
- 验证：`second_writer_busy_zero_bytes`（子进程 + 文件大小断言）；`host_restart_no_local_replay`。
- 通过阈值：第二进程拿租约失败 → 退出码 4、`E_SESSION_BUSY`、目标文件**0 字节变化**；重启后客户端重拉快照，不回放旧事件、不重复执行命令；租约释放后可正常接管。
- 反例：第二进程写了 1 字节 → 测试必须红；重启后本地重放导致审批二次弹出 → 测试必须红。
- 兼容：复用 `session_writer_lease.rs` 既有 flock 语义，不新造锁协议。

#### WP21v2-AC21 事件 envelope 必填与未知事件

- 场景：v3 事件缺字段、未知 `type`、未知 `kind`。
- 验证：`envelope_event_required_fields`（15 字段 × 缺一，与 AC03 共用 `ENVELOPE_EVENT_FIELDS = 15`）；`unknown_event_type_advances_watermark`。
- 通过阈值：缺任一必填 → 整帧拒绝且不推进 watermark；未知 `type` → 忽略但仍推进 watermark，连接不断；未知 `kind` → `E_UNSUPPORTED_SCHEMA`；`seq` 只接受 ≤ 2^53−1 的 JSON 数字。
- 反例：未知事件导致重连风暴 → 测试必须红；`schema_version` 缺失被当 3 → 测试必须红。
- 兼容：v1 事件投影字段/字节不变（AC34）。

#### WP21v2-AC22 合并与溢出

- 场景：200 个 token 级事件、同一 Work 高频更新、缓冲区溢出、慢客户端。
- 验证：`coalescing_six_cases`；`at_least_once_no_loss`（标记事件计数）。
- 通过阈值：合并后事件数下降但语义无损（标记事件一个不少）；溢出时发送 `resync_required` 而非静默丢；慢客户端不影响他人（p95 增幅 ≤10%，AC39）；至少一次投递，允许重复不允许丢失。
- 反例：合并把 `receipt_status_changed` 吞掉 → 测试必须红；溢出静默丢事件 → 测试必须红。
- 兼容：v1 客户端走原 event_feed 队列（`event_feed.rs:44/234/356`），不参与合并。

#### WP21v2-AC23 去重与排序

- 场景：同 `(work_uid, seq)` 重复、跨 Work 交错、同一 lane 乱序到达。
- 验证：`dedupe_sort_cross_work`；`lane_monotonicity`。
- 通过阈值：按 `(work_uid, seq)` 去重后 0 重复；跨 Work 不要求全局有序，但同一 lane 严格单调；界面插入位置与账本一致（不按到达时间）。
- 反例：两个 Work 用全局 seq 排序导致界面跳动 → 测试必须红。
- 兼容：v1 事件无序语义不变。

#### WP21v2-AC24 心跳与连接存活

- 场景：空闲 60 s、半开连接、客户端假死、心跳丢失。
- 验证：`heartbeat_fake_clock`（15 s 周期）；`half_open_detection`。
- 通过阈值：空闲连接每 15 s 收到 heartbeat 且 heartbeat **不占 seq**；3 次缺失（≤45 s）判 `offline`；半开连接 ≤1 s TCP 层或心跳层发现（AC27 兜底）；0 次把心跳当业务事件推进状态。
- 反例：heartbeat 推进 watermark → 测试必须红；空闲被误判断线 → 测试必须红。
- 兼容：v1 无心跳，靠 TCP EOF；新心跳仅 v3。

#### WP21v2-AC25 空态：五种，各一个主操作

- 场景：`no_work`、`work_disabled`、`no_permission`、`offline`、`filtered_empty`。
- 验证：TUI `insta` 快照 × 5 空态 × 尺寸矩阵 40×15 / 60×20 / 80×24 / 120×40 / 200×50（25 张）；桌面 Playwright `empty-states.spec.ts` × 5 × 1440/1024/960（15 张）；`empty_state_primary_action_unique`。
- 通过阈值：每个空态恰 1 个主操作且文案键存在；快照 0 diff 或经 `cargo insta review` 明确接受；五种尺寸下不截断、不溢出、不重叠；主操作键盘可达（Tab 1 次到达）。
- 反例：空态显示两个同等按钮 → 测试必须红；`filtered_empty` 不给“清除筛选” → 测试必须红。
- 兼容：旧“无会话”界面由 WP15 替换，不在协议层保留旧空态枚举。

#### WP21v2-AC26 结构化错误八字段

- 场景：12 个错误 fixture，覆盖 `state ∈ {empty,error,offline,expired,conflict}`。
- 验证：`ui_error_eight_fields`（12 fixture）；`ui_error_message_key_arg_types`。
- 通过阈值：8 字段（`state/reason/message_key/message_args/doc_url/trace_id/retry_after_ms/suggested_action`）中除 `doc_url/retry_after_ms/suggested_action` 可选外全部存在；`state` 五值全覆盖；`message_args` 类型与 manifest 声明一致；`trace_id` 可回查日志。
- 反例：错误只给一句人类文案无 `message_key` → 测试必须红；`state=expired` 被当 `error` → 测试必须红。
- 兼容：v1 错误串作为 `message_args.legacy` 附带，不丢原信息。

#### WP21v2-AC27 断线态与恢复态

- 场景：杀掉 host、网络断开、连续重启失败 3 次、恢复后继续操作。
- 验证：端到端脚本 `e2e_disconnect_recovery.sh`（SIGKILL host → 观测 → 重启）；`recovery_proposal_nine_actions`。
- 通过阈值：断线 ≤1 s 界面进入 `offline`（不假装在线）；自动恢复 ≤5 s；连续 3 次失败 → 状态 `Failed` + 恢复卡片含 9 个动作（`Resume/RetryStep/MarkExecuted/MarkNotExecutedAndRetry/Abandon/RestoreWorkspace/ReviewLateResult/Defer/Escalate`）；恢复后快照与账本一致，无重复审批。
- 反例：断线期间本地排队写请求并恢复后自动发送 → 测试必须红（R88，禁止离线队列）；恢复后事件重复插入 → 测试必须红。
- 兼容：v1 客户端仅显示既有连接错误。

#### WP21v2-AC28 OutcomeUnknown 与人工对账 `[blocked]`

- 场景：执行结果未知、迟到结果、`NeedsManualReconciliation`。
- 验证：`outcome_unknown_never_success`；`late_result_is_historical`；`needs_manual_reconciliation_card`。
- 通过阈值：`OutcomeUnknown` 永不计为 success/完成；迟到结果以“历史结果”附加展示，不改写原决策；`NeedsManualReconciliation` 必须显示对账卡片，未对账前禁止再次提交同一 `AcceptanceKey`；0 次自动重放。
- 反例：迟到成功覆盖 `Failed` → 测试必须红；`Unknown` 计入 100% 完成 → 测试必须红。
- 兼容：旧记录无此态，读取时保持原值，不推断。
- 解锁与状态：依赖 WP-D0 + 模块 19 执行/审批状态机；解锁前只允许 `#[ignore]` 骨架，不得用 mock 计入 DoD。

#### WP21v2-AC29 daemon POST /rpc 状态码与路由

- 场景：合法请求、畸形 JSON、错误 Content-Type、超大 body、错 Origin、坏 cookie、限流、宿主忙。
- 验证：`daemon_post_rpc_http_matrix`（8 例，起真实 daemon + 原始 TCP HTTP）；`daemon_get_routes_unchanged` 由 AC30 覆盖。
- 通过阈值：400/415/413/403/429/503 精确匹配；403 响应体统一 `E_TOKEN_INVALID` 不泄漏原因；413 后连接可复用；合法请求 `Content-Type: application/json` + `Origin==Host` + cookie + `X-Kiana-Client` 才能进。
- 反例：`Origin: http://evil.example` 被接受 → 测试必须红；GET 带写副作用 → 测试必须红。
- 兼容：既有 GET 路由与鉴权不变；`--serve-allow-writes` 仅 legacy 生效并记审计。

#### WP21v2-AC30 daemon GET 只读面字节不变

- 场景：既有 GET 路由（首页、静态资源、只读 JSON）。
- 验证：`daemon_get_golden_sha256`（同 fixture 启动前后对比）；`daemon_no_cors_wildcard`。
- 通过阈值：全部 GET 响应体 sha256 与改动前 golden 相同（除显式版本字段）；0 个 `Access-Control-Allow-Origin: *`；0 个新增写方法挂在 GET。
- 反例：为桌面端方便给 GET 加 CORS `*` → 测试必须红；GET 返回体多出新字段导致旧客户端解析失败 → golden 必须红。
- 兼容：新增控制面只走 POST `/rpc`。

#### WP21v2-AC31 配对、cookie 与防 CSRF

- 场景：一次性配对码、过期码、重放码、跨站请求、cookie 属性、监听地址。
- 验证：`pairing_code_one_time_and_ttl`（60 s fake clock）；`pairing_rate_limit`（5/min）；`cookie_attributes`；`origin_host_check`；`bind_loopback_only`。
- 通过阈值：码一次性且 60 s 过期；第 6 次/分钟 → 429；cookie 含 `HttpOnly; SameSite=Strict; Path=/` 且名 `kiana_session_<port>`；`Origin != Host` → 403；`--listen 0.0.0.0` 被拒并给出说明；token 比较常数时间（`daemon.rs:341 constant_time_eq` 复用）。
- 反例：配对码可重复使用 → 测试必须红；`SameSite=None` → 测试必须红；通配监听成功 → 测试必须红。
- 兼容：旧 token 文件鉴权继续可用，不与 pairing 互斥。

#### WP21v2-AC32 kiana-host 二进制与 workspace 边界

- 场景：构建、运行、stdout 纪律、依赖边界。
- 验证：`cargo check -p kiana-host`；`host_stdout_only_protocol`（注入 panic + 日志后抓 stdout）；`host_stderr_redacted`；`cargo metadata` 检查根 workspace 无 `tauri`；`cargo tree -p kiana-host --depth 1` 仅 `kiana-*`。
- 通过阈值：构建通过；stdout 100% 可被 v1 分帧解析（0 行日志）；stderr 不含绝对家目录/令牌（正则扫描）；根 Cargo.toml/tree 0 个 `tauri`；`kiana-host` 是 workspace 成员且无第三方新依赖（否则同步 ARCHITECTURE.md 附录 A）。
- 反例：`println!` 调试输出进 stdout → 测试必须红；`tauri` 进入根依赖 → `cargo metadata` 门禁红。
- 兼容：不影响 `kiana`/`kiana-rpc` 二进制。

#### WP21v2-AC33 关闭与进程回收

- 场景：`shutdown`、EOF、SIGTERM、SIGINT、写日志阻塞。
- 验证：`e2e_shutdown.sh`（4 种信号 × 3 次）；`no_residual_processes`（`pgrep -f kiana-host` 为空）。
- 通过阈值：`shutdown` 后 ≤5 s 退出 0；EOF 同；SIGTERM=143、SIGINT=130；日志阻塞时仍 ≤5 s 退出（丢弃缓冲并记一条）；0 残留进程、0 残留锁文件。
- 反例：强杀后租约永久占用 → 测试必须红；收到 SIGTERM 直接 0 退出（掩盖）→ 测试必须红。
- 兼容：不改既有 `kiana-rpc` 的退出行为。

#### WP21v2-AC34 legacy 适配器逐字节兼容

- 场景：旧客户端连新 host；33 个 typed 命令 + 6 个 `work.*` 方法（共 39）；旧 accept/reject/verify。
- 验证：`legacy_projection_byte_identical`（39 fixture sha256）；`legacy_deprecated_methods_no_write`；`export_surface_only_grows`（`rpc_types.rs:159 ALL` 与 `get_commands` 对比）。
- 通过阈值：39 fixture 响应/事件字节与 golden 100% 相同；`work.accept/reject/verify` 返回 `E_DEPRECATED_METHOD` 且 journal 0 条；导出命令集合为超集（只增不减）；旧 `extension_ui_response` 低保真映射不丢字段。
- 反例：给旧响应加字段导致 `deny_unknown_fields` 客户端崩 → 测试必须红；旧方法写入成功 → 测试必须红。
- 兼容：这是本 WP 的兼容总闸，任何 v3 改动先跑此 AC。

#### WP21v2-AC35 事件日志迁移与回滚

- 场景：旧 `host-events/<session>.jsonl` 迁移到 `host-events-v3/`，再回滚。
- 验证：`protocol_migration_roundtrip`；`protocol_migration_rollback_sha256`；`protocol_migration_idempotent`；`protocol_migration_input_tampered`。
- 通过阈值：迁移后 `seq = 旧 last_seq + 1` 且连续；旧文件 sha256 不变；`migration-v3.json` 记录输入 sha256；重复迁移 0 变化（幂等）；回滚只删新目录 + marker，旧文件 sha256 复原；输入被改 → 拒绝迁移。
- 反例：迁移就地改写旧文件 → 测试必须红；回滚删了旧数据 → 测试必须红。
- 兼容：旧客户端不感知目录变化；`kiana protocol migrate --rollback` 是唯一回滚入口。

#### WP21v2-AC36 新 schema 只读降级

- 场景：`schema_version=4` 的 session 被当前二进制打开。
- 验证：`unsupported_schema_read_only`；`unsupported_schema_writes_rejected`；`unsupported_schema_config_auth_status`。
- 通过阈值：可只读浏览；所有写请求 100% 被拒（枚举 40 个写方法逐个断言）；`config.get`/`auth.status` 仍可用并报告版本；不自动“修复”文件。
- 反例：写请求悄悄成功 → 测试必须红；启动即崩溃 → 测试必须红。
- 兼容：为未来 v4 留门，当前只读。

#### WP21v2-AC37 安全不变量扫描

- 场景：秘密、ANSI/OSC、双向文本、通知、深链。
- 验证：`security_invariant_scan`（对全部 fixture 与 3 组真机日志跑正则/结构扫描）；`secret_never_on_wire`；`sanitizer_negative_tests`（4 组恶意输入）。
- 通过阈值：秘密命中 0（令牌、API key、`ksh:` 明文）；控制字符/OSC 52/双向覆写命中 0；通知正文不含 Work 内容（只含计数与键）；深链 5 种 `LinkResolution` 全覆盖且非法链接不打开；4 组恶意负例均被清洗或拒绝。
- 反例：fixture 里放一个假 key 漏网 → 扫描必须红；OSC 52 写入剪贴板 → 测试必须红。
- 兼容：既有日志按新规则回放扫描，不重写。

#### WP21v2-AC38 无障碍与文案覆盖

- 场景：axe 扫描、屏幕阅读器任务、200% 缩放、线性朗读、消息键覆盖。
- 验证：Playwright + `@axe-core/playwright`（5 页面）；`a11y-screen-reader.spec.ts`（5 个任务脚本）；`message_keys_coverage`；`no_color_fields_in_wire`。
- 通过阈值：axe critical=0、serious=0；5 个任务可仅用键盘 + 读屏完成（含 Deny 默认焦点、焦点陷阱）；200% 缩放无横向滚动；§1 枚举消息键 100% 覆盖；wire 类型 0 个颜色字段；`KIANA_A11Y=1` 下 TUI 输出纯线性且顺序与快照数组一致。
- 反例：状态仅靠红/绿区分 → 测试必须红；缺一个 `GateOutcome` 键 → 覆盖率红。
- 兼容：不影响非无障碍路径；文案键只增。

#### WP21v2-AC39 性能预算

- 场景：§6.15 全部协议侧指标 + 引用 UI 指标。
- 验证：`benches/protocol_perf.rs`（criterion，`perf-ref` 机器）；`e2e_perf_desktop.spec.ts`；`tui_perf_harness`（120×40/200×50）。
- 通过阈值：8 MiB 解析 p95 ≤50 ms；快照 200 Work p95 ≤100 ms；fanout p95 ≤20 ms/4 客户端；100k 重放 ≤3 s/≤256 MiB；idle CPU ≤5%；host RSS ≤150 MiB；TUI 首屏 ≤150 ms 本地 / ≤1.5 s daemon；120×40 p95 ≤16 ms；200×50 ≤40 ms；桌面首可见 ≤1.5 s 冷 / ≤500 ms 缓存；快照首帧 ≤300 ms；delta 帧 ≤16 ms；输入回显 ≤50 ms；桌面 RSS ≤300 MiB。
- 反例：任一 p95 超预算 10% 以上 → CI 失败；只测平均不测 p95 → 评审不通过。
- 兼容：预算调整须 PR 附报告并更新本节。

#### WP21v2-AC40 完成定义与门禁

- 场景：交付前全量校验。
- 验证：`protocol_manifest_matches_committed_files` + fixture 完整；`python3 scripts/comment_audit.py`；`cargo clippy -p kiana-rpc-print -p kiana-host -p kiana-session-core -- -D warnings`；`cargo fmt --check -p <crate>`（只校验）；`cargo nextest run -p kiana-rpc-print -p kiana-session-core -p kiana-host`；文档更新 `spec/` 与 `ARCHITECTURE.md` 附录 A（若有新依赖）。
- 通过阈值：全部 0 失败；comment_audit 0 违规；manifest 无未提交生成物；文档链接可达；若新增依赖，附录 A 已同步且版本 pin。
- 反例：任一命令非 0 → 不得合并；用 `cargo fmt` 改写文件 → 违反硬约束。
- 兼容：既有 CI 门禁不降级，只新增。

## 8. 工作项（任务切片 S1–S10）

切片是合并单元，不是严格串行：标注的前置满足即可并行。每片必须自带测试与文档，不留“下一片补”。

| 切片 | 目标 | 落点 | 覆盖 AC | 前置 |
|---|---|---|---|---|
| S1 协议内核 | manifest、生成/校验、envelope、错误码、分帧、kiana-json | `protocol/`、`crates/kiana-session-core/src/work_protocol.rs`（新建）、`crates/kiana-rpc-print/src/` | AC01–AC05 | 无 |
| S2 身份与配对 | `hello` 协商、客户端注册、`/pair`、cookie、能力位、只读降级 | `daemon.rs`、`work_protocol.rs`、`protocol/manifest.json` | AC02、AC31、AC36 | S1 |
| S3 快照与增量 | `ForegroundSnapshot`、5 类 delta、watermark、重放、合并、去重、心跳 | `work_protocol.rs`、`event_feed.rs`、session 投影 | AC06–AC08、AC21–AC24 | S1、S2 |
| S4 读面 | 17 个读分区（19 个方法名）、ReturnView、inbox、证据预览、预算、CompileReport、Sub-PM | `work_protocol.rs`、`panel_commands.rs` 迁移、证据读取层 | AC09–AC12 | S3 |
| S5 写面 | `work.command` 闭集、幂等、CAS、审批九态、焦点、claim、三种 ack、取消 | `work_protocol.rs`、`approval_broker.rs`、`agent_session/work_api.rs` | AC13–AC19 | S3 |
| S6 多客户端 | writer lease、双客户端竞态、通知去重 | `session_writer_lease.rs` 复用、`kiana-host` | AC15、AC18、AC20 | S5 |
| S7 状态面 | 空态、错误八字段、断线/恢复、OutcomeUnknown/人工对账 | 协议常量 + 30/31 的 UI 契约 fixture | AC25–AC28 | S3、S5 |
| S8 宿主与 daemon | `kiana-host` 二进制、生命周期、POST `/rpc`、GET 只读锁定 | `crates/kiana-host/`（新建）、`daemon.rs` | AC29–AC33 | S2–S6 |
| S9 兼容与迁移 | legacy 投影、39 fixture 字节锁、事件目录迁移回滚 | `work_protocol.rs` legacy 模块、`kiana` CLI 子命令 | AC34–AC36 | S1、S3 |
| S10 安全/无障碍/性能/门禁 | 扫描、axe、消息键、criterion、DoD | `protocol/tests/`、CI | AC37–AC40 | S4–S9 |

交付顺序建议：S1 → S2 → S3（可并行 S9 的迁移部分）→ S4 与 S5 并行 → S6 → S7 → S8 → S10。每片 PR 必须附本片 AC 的测试输出；S10 在全部前置合入后单独跑一遍。

## 9. 测试方法与阈值

### 9.1 Rust 单测与 insta 快照

- 默认 `cargo nextest run -p kiana-rpc-print -p kiana-session-core`（nextest 不跑 doctest，doctest 另行 `cargo test --doc`）。
- TUI 视图快照由 WP15 产出，本 WP 提供 fixture 与断言口径：尺寸矩阵 **40×15 / 60×20 / 80×24 / 120×40 / 200×50**，每个空态/错误态/断线态 × 5 尺寸；`insta` 快照 0 diff，变更须 `cargo insta review` 人工接受。
- 状态类断言禁止只比对字符串：先断言枚举值，再断言 `message_key`，最后比对快照。

### 9.2 协议回放（`protocol/tests/replay.rs`）

- 输入：`protocol/fixtures/**/*.jsonl`，每行一帧；驱动同一 `work_protocol` 状态机。
- 用例族：正常序列、重复帧、乱序、截断半行、>8 MiB、未知字段、未知事件类型、未知枚举、seq 回退、gap、>500 事件、>1 MiB 批。
- 判定：状态机输出与 `expected/*.json` 字节相等（`kiana_json::stringify` 生成）；错误用例断言错误码 + `state` + 0 写入（journal 长度不变）。
- 每个 fixture 自带 `description` 与 `since`；新增协议行为必须先加 fixture 再改代码。

### 9.3 端到端脚本（`protocol/tests/e2e/`）

| 脚本 | 内容 | 阈值 |
|---|---|---|
| `e2e_disconnect_recovery.sh` | SIGKILL host → 观测 → 重启 → 继续审批 | 断线 ≤1 s、恢复 ≤5 s、无重复审批 |
| `e2e_shutdown.sh` | shutdown/EOF/SIGTERM/SIGINT | 退出码 0/0/143/130，≤5 s，0 残留 |
| `e2e_dual_client.sh` | TUI + 桌面同时审批/验收/焦点 | 每轮恰 1 赢家，100 轮 |
| `e2e_migration.sh` | 迁移 → 回滚 → 校验 sha256 | 字节复原 |
| `e2e_second_writer.sh` | 第二进程启动 | 退出 4、目标 0 字节变化 |

脚本统一 `set -euo pipefail`，临时目录 `mktemp -d`，结束时 `pgrep` 断言无残留；CI 里超时 120 s。

### 9.4 双端共享 fixture 与 Playwright

- `protocol/fixtures/ui-contract/*.json` 是 TUI 与桌面的共同输入；两端各写一个“投影测试”，断言同一 fixture 得到相同语义（状态、计数、主操作、消息键），渲染差异不入此层。
- Playwright：视口 **1440 / 1024 / 960**，200% zoom，窄屏 480；`@axe-core/playwright` 扫 5 个页面；`a11y-screen-reader.spec.ts` 5 个任务；截图仅作证据，断言以 DOM 角色/可访问名为准。
- 若 CI 无 Playwright 浏览器或 tauri-driver：降级为协议回放 + 组件测试 + 手工清单，PR 标注 `[未核实]`，不得声称已通过。

### 9.5 时间与并发

- TTL/租约/心跳一律注入 fake clock（`tokio::time::pause/advance` 或显式 `Clock` trait），测试中 **禁止** `sleep` 等真实时间。
- 并发竞态用固定种子调度器重放 100 轮；失败必须可复现，附种子。
- 进程级用例用真实子进程 + SIGKILL，不用 mock。

### 9.6 性能与门禁命令

```bash
cargo bench -p kiana-rpc-print --bench protocol_perf   # perf-ref 机器
cargo nextest run -p kiana-rpc-print -p kiana-session-core -p kiana-host
cargo clippy -p kiana-rpc-print -p kiana-host -p kiana-session-core -- -D warnings
cargo fmt --check -p kiana-rpc-print                      # 只校验，禁止改写
python3 scripts/comment_audit.py
python3 scripts/check_comment_only_diff.py --baseline <dir>   # 仅注释类改动时
git diff --exit-code -- protocol/                         # 生成物已提交
```

阈值：全部命令 0 失败；性能按 §6.15 p95；任何 flake 重试两次仍失败即视为失败，不得标 FLAKY 放行。

## 10. 风险与缓解

| # | 风险 | 触发信号 | 缓解 |
|---|---|---|---|
| R1 | 领域模型仍在演进，协议冻结过早 | S3/S4 期间字段反复 | manifest 每条带 `since`；additive 不升版本；冻结前只承诺 AC 里的字段 |
| R2 | legacy 适配器变成第二个读模型 | legacy 分支出现独立缓存/状态 | 只做单向投影，禁止写；39 个 fixture 字节锁；适配器代码不引 session 状态 |
| R3 | 双端各写一套协议类型导致漂移 | TUI/桌面字段名不一致 | 共用 `work_protocol.rs` + `protocol/fixtures`；两端投影测试同 fixture |
| R4 | 四把租约被混用 | 焦点冲突挡住审批、claim 当焦点 | §6.6 独立性表 + 交叉断言（AC15–AC18）；接口签名不同名 |
| R5 | 事件丢失/乱序导致界面撒谎 | 用户看到已删审批、重复条目 | 至少一次 + 去重 + 重同步；未知一律 `unsupported_state`；fail-closed |
| R6 | tauri 依赖渗入根 workspace | `cargo metadata` 出现 tauri | CI 门禁（AC32）；桌面壳独立目录，只经 stdio JSONL 通信 |
| R7 | 大 payload / 慢客户端拖垮宿主 | p95 抖动、RSS 上升 | 8 MiB 行上限、64 in-flight、500 事件/1 MiB 批上限、慢客户端隔离（§6.15） |
| R8 | 秘密或控制字符泄漏到 wire/日志 | 扫描命中 | §6.14 八条不变量 + AC37 扫描 + 负例 |
| R9 | daemon 新增写面破坏既有只读安全 | GET 行为变化、CORS 放宽 | GET golden sha256（AC30）；写只走 POST `/rpc`；默认无 control |
| R10 | 旧事件日志迁移失败或不可回滚 | 迁移后 seq 断、旧文件被改 | 只追加新目录、marker 记 sha256、回滚只删新目录（AC35） |
| R11 | LocalSet 上做阻塞 IO 拖慢全局 | 单请求卡住整个循环 | 取消显式传递、IO 走异步、p95 门禁；S1 先做小基准 |
| R12 | 测试环境缺 Playwright/tauri-driver | CI 无法跑 UI 用例 | S1 摸环境；缺失则降级并标 `[未核实]`，不伪造通过 |
| R13 | 40 条 AC 体量大、合并拖延 | 切片 PR 长期不合 | 按 S1–S10 切，每片独立可合；AC 可分批点亮但不得删减 |

## 11. 开放问题（已定默认值，可按实测校准）

1. **协议版本号**：`schema_version = 3`（沿用 00-OVERVIEW:449 与兄弟 v2 计划）。传输分帧仍 `v = 1`，不引入 JSON-RPC 2.0。
2. **协议目录**：仓库根 `protocol/`，与 `docs/` 平级；manifest 与 fixture 同目录。
3. **类型生成**：Rust 侧手写 + manifest 校验；TypeScript `.d.ts` 生成物入库，CI 不跑 `tsc` 之外的代码生成。
4. **cookie 轮换**：15 分钟过期，`auth.renew` 轮换；吊销表内存 + 每 60 s 落盘一次，崩溃最多丢 60 s 吊销。
5. **配对码投递**：stderr 一次 + 0600 状态文件；不写日志、不进通知。
6. **网络**：仅 loopback，无 TLS；远程访问不在本 WP，需另立 ADR。
7. **host 与 Workspace**：一 workspace 一 host；多窗口经 `client_register` 复用；跨 workspace 由客户端起多个 host。
8. **图片传输**：`bytes_ref` 句柄，不传本地路径；句柄只在当前会话有效。
9. **receipt 是否一等事件**：是，`receipt_status_changed` 进 5 类 delta。
10. **config 可写键**：由 settings schema 元数据白名单决定，未标 `clientWritable` 的键拒绝。
11. **保留期**：事件 100k 条 / 7 天先到者为准；迁移不删旧数据。
12. **错误码**：稳定字符串码；未来如加数字码，只能作为附加字段。
13. **`detail.read` 超时**：默认 5 s，按分区可下调；超时返回 `E_TIMEOUT` 可重试。
14. **验收阈值校准**：§6.15 为初始预算，首次 `perf-ref` 实测后可在 PR 中调整一次，之后冻结。

## 12. 完成定义（DoD）

- [ ] `protocol/manifest.json`（`schema_version: 3`）与生成物入库，CI `git diff --exit-code -- protocol/` 通过。
- [ ] §1 的全部读写方法、5 类 delta、全部枚举与错误码都有 fixture，双向回放通过。
- [ ] v3 事件信封固定为 15 字段（`ENVELOPE_EVENT_FIELDS = 15`，不含 `v`），字段全部 snake_case；`kind/type` 语义在 TUI、桌面、host 三处一致；legacy 投影 39 fixture 字节不变。
- [ ] `ForegroundSnapshot + ForegroundDelta + watermark` 闭环：gap/乱序/重复/超限四类重同步用例全绿。
- [ ] 四把租约（焦点 / claim / decision_seq / AcceptanceKey）独立，交叉断言 9 组通过；焦点三方法统一 `expected_focus_epoch`，CAS 失败统一 `E_CONFLICT{reason:"focus_epoch_mismatch",current}`；`work.accept/reject/verify` 返回 `E_DEPRECATED_METHOD` 且零写入。
- [ ] 审批九态、`OutcomeUnknown`、`NeedsManualReconciliation` 全部可表达，且 Unknown 永不计成功；AC14/AC15/AC28 在解锁前只保留 `#[ignore]` 骨架，不用 mock 计入 DoD。
- [ ] 证据只读下钻、ReturnView（四段、零计数）、收件箱四类、预算、CompileReport、Sub-PM 读投影在 stub 数据源下可用；真领域接入前对应 AC 标 `[degraded]` 并记录解锁条件，不得宣称完整能力。
- [ ] 五种空态、八字段 `UiError`（唯一 schema，snake_case）、断线/恢复、9 动作恢复卡片通过 TUI 快照（5 尺寸）与 Playwright（3 视口）验收。
- [ ] daemon POST `/rpc` 的 400/403/413/415/429/503 矩阵通过；既有 GET 面 sha256 不变。
- [ ] `kiana-host` 可构建运行，stdout 仅协议帧、stderr 脱敏、无双写、可 5 s 内退出、0 残留进程。
- [ ] 事件日志迁移与回滚经 sha256 验证；新 schema 只读降级与写拒绝通过。
- [ ] 安全扫描（秘密 / ANSI-OSC / 双向文本 / 通知 / 深链）0 命中，4 组负例被拒。
- [ ] 无障碍：axe critical=0 serious=0，5 个读屏任务可完成，消息键覆盖 100%。
- [ ] 性能 p95 全项达标（§6.15），报告附在 PR。
- [ ] `cargo nextest`、`clippy -D warnings`、`fmt --check`、`comment_audit.py` 全绿；`spec/` 与 `ARCHITECTURE.md` 附录 A（如有依赖变化）已更新。
- [ ] 未修改 `/tmp/kplan/plan/WP21-control-plane-protocol.md`；本文件与 WP15/WP22/WP23/WP24 的接口名一致（`foreground.snapshot/delta`、`focus.use`、`work.command`、`detail.read`），wire 名一致（15 字段事件信封、snake_case、`expected_focus_epoch`、`WorkForegroundView`、8 字段 `UiError`）。

