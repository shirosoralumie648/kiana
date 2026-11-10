# Kiana V1.1 — Work Domain Model

- 状态：设计裁决（实现见 `CORRECTIVE-IMPLEMENTATION-REPORT.md` P1）
- 取代：`docs/adr/work-orchestration.md` 的“一条 WorkRecord = 一个 Work”模型
- 约束：复用同一 `DurableWorkStore` / `kiana.work_records` 文档；不新增 WorkStore

## 1. 身份

| 标识 | 类型 | 稳定性 | 用途 |
|---|---|---|---|
| `work_uid` | UUID 字符串 | **全局稳定**（跨会话/fork/import） | SDK/事件/账本关联 |
| `work_id` | i64 | 会话内稳定；同一 Work 的所有 Run 共享 | 现有 wire/命令兼容 |
| `run_id` | UUID 字符串 | 每次执行唯一 | Run 审计/审批/恢复 |
| `conversation_id` | session id | 会话生命周期 | Work 的归属 |

稳定 WorkId 的判定：`resume_work` **不再分配新 WorkId**，只追加新 Run；旧 v1 的
`resumedFrom` 链在迁移时保持为独立 Work，并写 `legacyResumedFrom`。

## 2. 存储布局（v2，同一文档）

```json
{
  "version": 2,
  "nextWorkId": 7,
  "works": {
    "1": {
      "workUid": "uuid",
      "workId": "1",
      "conversationId": "session-...",
      "ownerConversationId": "session-...",
      "referenceOnly": false,
      "forkedFrom": null,
      "objective": "...",
      "constraints": ["..."],
      "acceptanceCriteria": ["tests_passed:cargo test", "file:src/lib.rs exists"],
      "defaultProfile": "general-purpose",
      "state": "open|running|awaiting_approval|submitted|accepted|rejected|closed|archived",
      "activeRunId": "run-...",
      "createdAtMs": 0,
      "updatedAtMs": 0,
      "createdBy": "user|delegate|migration",
      "legacyResumedFrom": null,
      "detached": false,
      "runs": {
        "run-...": {
          "runId": "run-...",
          "profile": "general-purpose",
          "profileHash": "sha256...",
          "request": { "...v1 WorkRequest，runId 与 profile 为本次值..." },
          "state": { "status": "running|terminal|awaiting_approval",
                     "sessionFile": null, "result": null, "approvalId": null },
          "parentRunId": null,
          "attempts": 1,
          "startedAtMs": 0, "finishedAtMs": null,
          "pid": null, "isolationStateDir": null, "backgroundTaskId": null
        }
      }
    }
  }
}
```

要点：

- Header 是 Work 状态的**唯一权威**；Run 记录只描述执行事实。
- `runs` 是 map（按 runId），不依赖数组顺序；run 选择规则见 §4。
- 旧 v1 的 `records[workId]` 字段（request/state/attempts/...）成为 run 字段，
  不丢字段；迁移时 `request.runId == runId` 不变。
- `workUid` 由迁移/创建时生成；旧记录迁移时生成并持久化，之后不变。

## 3. 操作 API（在现有 WorkStore 上扩展）

```rust
trait WorkStore {
    async fn allocate_work_id(&self, conversation: &str) -> Result<WorkId, _>;
    async fn create_work(&self, header: WorkHeader) -> Result<WorkHeader, _>; // 零 run
    async fn begin_run(&self, work_id: WorkId, run: WorkRunRecord) -> Result<WorkBegin, _>;
    async fn attach_run_session(&self, work_id, run_id, session_file) -> Result<(), _>;
    async fn finish_run(&self, result: &WorkResult) -> Result<WorkFinish, _>;
    async fn submit_work(&self, work_id) -> Result<(), _>;       // Running→Submitted
    async fn finish_verification(&self, work_id, verdict) -> Result<(), _>;
    async fn close_work(&self, work_id, archive: bool) -> Result<(), _>;
    async fn load_work(&self, work_id) -> Result<Option<Work>, _>;
    async fn load_run(&self, work_id, run_id) -> Result<Option<WorkRunRecord>, _>;
    async fn list_work_runs(&self, work_id) -> Result<Vec<WorkRunRecord>, _>;
    async fn list_for_session(&self, conversation) -> Result<Vec<Work>, _>;
    // v1 适配器（一个 release，deprecated）：
    async fn load(&self, conversation, work_id) -> Result<Option<WorkRecord>, _>;
    async fn list_recoverable(&self, conversation) -> Result<Vec<WorkRecord>, _>;
}
```

- `begin_run` 允许同一 WorkId 的多个 Run；同 `run_id` 重复 begin 返回 `Existing`。
- `resume` 只追加 Run；一个 Work 同时最多一个非终态 Run（`activeRunId` CAS）。
- `load`（v1 适配器）返回“run 选择规则”选中的 Run，包装为旧 `WorkRecord`；
  不新增第二份账本。
- 旧 trait 默认方法保持源码兼容；外部实现者若未实现新方法，编译期报错前先经过
  `WorkStoreV2` 扩展 trait（见迁移文档）。

## 4. Run 选择规则（唯一 helper）

`select_tip_run(work) -> Option<&WorkRunRecord>`：

1. 若 `activeRunId` 指向非终态 Run → 选它；
2. 否则选 `finishedAtMs` 最大的终态 Run；
3. 若没有 Run → `None`。

所有消费者（`<work-context>`、`/work status`、WorkGraph、review 查找、恢复对账、
后台 reconciliation、SDK `load` 适配器）必须调用同一 helper，禁止各自排序。

## 5. 生命周期转移

| 当前 | 事件 | 下一状态 | 写入者 |
|---|---|---|---|
| open | `begin_run` | running | WorkStore CAS |
| open/submitted/rejected | 用户 `close` | closed | 用户命令 |
| running | Run terminal + 有验收标准 | submitted | WorkStore（run finish 后） |
| running | Run terminal + 无验收标准 | submitted（Unverified） | WorkStore |
| running | `NeedsApproval` | awaiting_approval（同一 Run 的子状态） | Approval Broker |
| awaiting_approval | 批准（同一 Run 恢复） | running | Approval Broker + WorkStore |
| awaiting_approval | 拒绝/超时 | failed（同一 Run 终态） | Approval Broker |
| submitted | Verifier `Passed` | accepted | Verification Gate |
| submitted | Verifier `Failed/Unverified` | rejected（Unverified 保持 submitted? 见下） | Verification Gate |
| closed | 用户 archive | archived | 用户命令 |

裁定：`Unverified` 不进入 accepted，也不直接 rejected 用户可继续补充证据；状态保持
`submitted` 并记录 `verificationStatus=unverified`，需用户 `close` 或重新提交。
`Rejected` 表示确定性失败（规则失败/测试失败/reviewer error）。

## 6. 零 Run Work

- `create_work` 必须允许 `runs: {}`；`objective` 非空；验收标准可为空。
- `/work status` 显示 `open (no runs)`；`<work-context>` 只注入 objective/acceptance。
- WorkGraph 生成 `Work` 节点但无 Run 子节点。
- `WorkRequest::validate` 不变（Run 级）；新增 `WorkHeader::validate`。

## 7. 所有权与 Fork / Import（跨会话裁决）

**裁定：`work_uid` 是规范身份；同一 Work 在任何时刻只有一个可写权威副本。**

- 每个 Work 有 `ownerConversationId`；header + runs 只存在于 owner 会话的 durable
  账本。Work “属于 Conversation”只是**关联**，不是身份的一部分。
- 其它 Conversation 只能持有 `WorkReference`（`workUid` + `ownerConversationId`），
  不得写 Work 状态；引用注入请求时标记来源，只读。
- **`fork_copy`（默认）**：创建独立 Work，生成**新的 `work_uid`**，`forkedFrom`
  指向原 uid；复制 header/runs 快照。之后两个 Work 独立演进，互不影响。
- **`fork_reference`（显式）**：两个 Conversation 引用同一 owner 的 Work；非 owner
  只读；所有变更必须回到 owner 会话或单一 owner 服务执行。
- **Import**：本机已有同 uid 且 owner 匹配 → 建立引用；否则按 `fork_copy` 导入为
  新 uid（保留 `forkedFrom`）。绝不产生第二个可写权威副本。
- focus 标记保存 `workUid` + `ownerConversationId`；owner 不匹配/账本不可读 →
  `detached=true`，请求不注入，UI/Revision 显式显示，不猜测归属。
- 旧 `kiana.work.focus` 只有数字 id：迁移时按当前会话账本解析为 workUid；解析失败
  → detached。
- `recover_work` 只处理 owner 会话；跨会话 sweep 默认关闭（R-11）。

**所有权不变量**

| ID | 不变量 |
|---|---|
| W1 | 同一 `work_uid` 至多一个可写权威账本（owner）；其它副本只能只读引用 |
| W2 | 非 owner 不得修改 Work/Run 状态或验收结果 |
| W3 | fork 默认生成新 uid；共享同一 Work 必须显式 `fork_reference` |
| W4 | detached 引用不得进入请求上下文，也不得阻止用户显式清理 |
| W5 | 每个 Run 属于且仅属于一个 Work；Run 不得跨 Work 迁移 |
| W6 | owner 会话删除/归档不得静默删除可恢复 Work；需显式 export/GC 并记录审计 |

**长期路线**：若未来需要跨设备/多 Agent 协作，由 owner 服务（或经认证的 Work
registry）提供单一写入口；在引入它之前，不使用“多个会话各自可写同一 uid”的伪共享
模型。该路线不新增第二套 WorkStore。

## 8. 迁移 v1 → v2

1. 读取旧文档（`records` map + `nextWorkId`）。
2. 每个 `records[workId]` → `works[workId]` header（objective=request.prompt,
   acceptance=request.acceptanceCriteria, state 由 run terminal 推导为
   submitted/accepted? **迁移裁定：terminal Success→submitted；Failed/Cancelled/
   TimedOut→submitted（等待验证）**，不伪造 accepted） + `runs[runId]`。
3. `resumedFrom` 链：每个旧工作保持独立 Work，header 记
   `legacyResumedFrom=<old workId>`；不合并历史 Run（避免改变 id 语义）。
4. 保留 `nextWorkId`，并取 max(records keys, nextWorkId) 防重复。
5. 迁移写入前导出旧文档（`works-v1.backup.json`），失败 fail-closed；迁移完成写
   `migration` 记录（版本、时间、旧文档哈希）。
6. 旧二进制读到 v2：`check_record_version` 拒绝并提示回滚；回滚使用备份导入。

测试：真实 v1 fixture（含 >2^53 WorkId、缺 nextWorkId、损坏记录、resume 链）迁移后
字节稳定；旧 API 适配器读取一致；双读窗口验证。

## 9. 与 WorkGraph / 事件 / 面板

- WorkGraph 节点：Work（header）+ Run（子节点）；边 = parentRunId / resumed 关系。
- `WorkEventKind::Created` 只在 create_work 发一次；`RunStarted/RunTerminal` 新增
  （以事件协议版本门控）；旧消费者忽略未知 type。
- `/work list` 显示 Work 状态 + Run 数 + 最新 Run 状态；`/work runs` 列出 Run。

## 10. SDK 兼容

- 新 API：`Work`, `WorkHeader`, `WorkRun`, `VerificationVerdict`, `ApprovalRequest`。
- 旧 `WorkRecord`/`WorkResult`/`WorkStore::load` 保留一个 release 的适配器；
  deprecated 标注；禁止新旧 API 写同一 Work（内部同一实现）。
## 8. 迁移 v1 → v2

1. 读取旧文档（`records` map + `nextWorkId`）。
2. 每个 `records[workId]` → `works[workId]` header（objective=request.prompt,
   acceptance=request.acceptanceCriteria, state 由 run terminal 推导为
   submitted/accepted? **迁移裁定：terminal Success→submitted；Failed/Cancelled/
   TimedOut→submitted（等待验证）**，不伪造 accepted） + `runs[runId]`。
3. `resumedFrom` 链：每个旧工作保持独立 Work，header 记
   `legacyResumedFrom=<old workId>`；不合并历史 Run（避免改变 id 语义）。
4. 保留 `nextWorkId`，并取 max(records keys, nextWorkId) 防重复。
5. 迁移写入前导出旧文档（`works-v1.backup.json`），失败 fail-closed；迁移完成写
   `migration` 记录（版本、时间、旧文档哈希）。
6. 旧二进制读到 v2：`check_record_version` 拒绝并提示回滚；回滚使用备份导入。

测试：真实 v1 fixture（含 >2^53 WorkId、缺 nextWorkId、损坏记录、resume 链）迁移后
字节稳定；旧 API 适配器读取一致；双读窗口验证。

## 9. 与 WorkGraph / 事件 / 面板

- WorkGraph 节点：Work（header）+ Run（子节点）；边 = parentRunId / resumed 关系。
- `WorkEventKind::Created` 只在 create_work 发一次；`RunStarted/RunTerminal` 新增
  （以事件协议版本门控）；旧消费者忽略未知 type。
- `/work list` 显示 Work 状态 + Run 数 + 最新 Run 状态；`/work runs` 列出 Run。

## 10. SDK 兼容

- 新 API：`Work`, `WorkHeader`, `WorkRun`, `VerificationVerdict`, `ApprovalRequest`。
- 旧 `WorkRecord`/`WorkResult`/`WorkStore::load` 保留一个 release 的适配器；
  deprecated 标注；禁止新旧 API 写同一 Work（内部同一实现）。

## 11. V1.1 评审补充（2026-11-11）

- 原“fork 复制同 workUid 到目标账本”的设计会产生两个可独立修改的权威副本，已
  废弃。默认 `fork_copy` 新 uid；共享语义只能通过 `fork_reference` + owner 写入口。
- `/work create` 返回 `(workUid, ownerConversationId, workId)`；所有后续命令必须
  校验 owner，否则拒绝写操作。
- 跨会话列表只显示引用与来源，不合并状态；需要合并时显式执行 `fork_copy` 或回到
  owner 会话。
