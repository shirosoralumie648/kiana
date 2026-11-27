# WP05-S7（`background.retentionMs` 清理：终态输出删除与启动时 sweep+prune 顺序）

【上一切片已提交（c34108bdd5aed69c11a949f76ba625af39b95a6c）：feat(session): wire background.maxConcurrency into process pool (WP05-S6)】

## 目标

按 `background.retentionMs` 清理"已终态且通知已投递"的后台任务输出文件，并把
**先 sweep 再 prune** 的顺序固化进会话启动路径：kill -9 遗留的非终态记录必须先被
sweep 终态化（并发通知），再按保留期判定；因此崩溃遗留、结果尚未投递的输出永远
不会在恢复前被删掉。规格见 `docs/plans/plan/WP05-shell-runtime.md` 的 AC15
（330 行起）与 S7（459 行起）。

验收要点（逐字来源，测试里必须逐条成立）：

- 场景（`now_ms` 与 `retention_ms` 显式传入；保留期以终态时间
  `terminal.finished_at_ms` 为准，缺失时回退 `updated_at_ms`）：
  - A（终态、`notified=true`、`finished_at_ms=now-8d`）、B（终态、`notified=true`、
    `now-6d`）、C（Running、`now-30d`）；`retention_ms=7d`；
    `manager.prune_expired(now, 7d)` → 只删 A 的 `<task>.output`，B/C 保留；
    `PruneReport{removed:["A"], removed_bytes:<A 文件大小>, missing:[]}`。
  - D（终态、`notified=false`、`now-30d`）**不删**（结果尚未投递）。
  - E（终态、`notified=true`、`now-30d`、`work_backed=true`）**不删**（Work 账本
    是权威终态，清理会删除 Work 对账所需的输出）。
  - F（终态、`notified=true`、`now-8d`、无 `terminal`、`updated_at_ms=now-8d`）：
    删（回退时间戳）。
  - `retention_ms=0`：全部保留（`removed` 为空）。
  - 待删文件已被外部删除：不报错，`missing` 含该 id，`removed` 不含。
  - 清理后：`manager.list("parent")` 仍返回 A（状态/终态完整、`output_bytes` 不被
    改写），只有 `output_path` 指向的文件不存在；`tokio::fs::read(&record.output_path)`
    断言 `ErrorKind::NotFound`。**不新增** "background output expired" 错误：当前没有
    后台输出读取 API（`background/output.rs` 只有写入 + `O_NOFOLLOW`，
    `background/tool.rs:156-175` 只把 `outputPath` 交给模型），读取走通用 read 工具，
    文件不存在就是现有的 `No such file or directory`；专用过期错误留给 WP19。
  - kill -9 恢复顺序：G（Queued、`pid=Some(u32::MAX-1)`、`notified=false`、
    `updated_at_ms=now-30d`）、H（Running、同死 pid、`notified=false`、`now-30d`）、
    I（Running、`work_backed=true`、同死 pid、`now-30d`）；When 会话启动路径
    `sweep_and_prune(session, 7d)`；Then G/H 被 sweep terminalize 为 `Interrupted`
    （reason 分别 `never_started`/`process_lost`）、`notified=true`，且因刚终态
    （`finished_at_ms≈now`）**不被**清理（`removed == 0`）；I 保持 Running，
    `SweepReport.skipped_work_backed` 含 I，不被终态化也不被清理。再以
    `now + 8d` 调 `prune_expired` → G/H 被删，I 仍保留。
  - 先 prune 后 sweep 的错误顺序（负例）：只调 `prune_expired(now + 30d, 7d)` 时
    G/H 仍是非终态 → 不删（`removed == 0`），证明清理不会绕过 sweep 吃掉崩溃遗留的
    输出。
- 验证门禁：`cargo nextest run -p kiana-session --test background_retention`。

## 背景现状（已核实，均为当前 HEAD 代码事实）

1. `crates/kiana-session/src/background/journal.rs`
   - `BackgroundTaskRecord`（115 行）：`version/task_id/parent_session_id/parent_turn_id/
     tool/description/status/terminal_seq/terminal/output_path/output_bytes/
     output_truncated/notified/attempts/created_at_ms/updated_at_ms/pid/work_backed/
     work_id/run_id`；`#[serde(rename_all = "camelCase")]`，`terminal`/`pid`/
     `work_id`/`run_id` 等可缺键。
   - `BackgroundTaskTerminal`（93 行）：`status/reason/exit_code/usage/acceptance/
     finished_at_ms`。
   - `BackgroundTaskStatus`（30 行）：`Queued/Running/Completed/Failed/Cancelled/
     TimedOut/Interrupted`；`is_terminal()` = 非 `Queued`/`Running`。
   - trait `BackgroundTaskJournal`（348 行）只有 `save/load/list_recoverable/
     list_for_session/finish/record_attempt/mark_notified/replay_pending_deliveries`；
     **没有**"终态且已通知"的枚举接口。`list_recoverable` 的过滤条件恰好是补集
     `!record.is_terminal() || !record.notified`（Memory :527-537，Durable :547-573），
     不能复用。
   - `MemoryTaskJournal` 是 `Mutex<HashMap<String, BackgroundTaskRecord>>`；
     `RecordingNotifier`（436 行）记录通知，二者都由 `background/mod.rs:50-54`
     再导出，测试可直接 `use kiana_session::background::{MemoryTaskJournal,
     RecordingNotifier}`。
2. `crates/kiana-session/src/background/durable.rs`
   - `DurableTaskJournal`（非 pub 构造外，struct 由 mod.rs 再导出；`new(dir)`）；
     `all_sessions()`（333-342）→ `store.all_sessions()`，**会跳过其它存活进程以
     flock 持有的会话目录**：那些记录由对应进程自己启动时清理，跨进程强删会踩到
     正在执行的任务。
   - `list_recoverable`（547-573）的遍历形态可直接复用到新方法：`for (_, slot) in
     self.all_sessions().await?` → `slot.snapshot(&journal_target())` →
     `records_of(&value)` → `decode_record(stored)`。
3. `crates/kiana-session/src/background/mod.rs`
   - 36–37 行模块声明与 49–57 行再导出；`DEFAULT_BACKGROUND_CONCURRENCY` 在 64 行。
   - `SweepReport`（322 行）：`resumed/terminalized/renotified/skipped_live/
     skipped_work_backed`，`Default`。
   - `list`（953 行）→ journal `list_for_session`；`sweep`（987）→
     `sweep_for_session(None)`；`sweep_for_session`（1003-1070）关键语义：
     先 `replay_pending_deliveries(session_id)`；`record_is_live` 跳过活 pid；
     终态未通知 → `notify_record` + `renotified`；`work_backed` 未终态 →
     `skipped_work_backed`；其余 `record_attempt` + resumer；无 resumer 时
     `Queued`→`never_started`、`Running`→`process_lost`，`terminalize` 后通知。
   - `terminalize`（1131-1155）用 `now_millis()` 写 `finished_at_ms`；
     `now_millis`（1251）是模块私有函数。
4. `crates/kiana-session/src/agent_session/recovery_api.rs`
   - `background_task_manager`（138-145）经 `self.core.continuity` 取 manager；
     `sweep_background_tasks`（175-187）当前直接调
     `manager.sweep_for_session(Some(session_id))`，返回
     `Result<Option<SweepReport>, BackgroundTaskError>`。
5. `crates/kiana-session/src/sdk.rs` 约 897 行：`session.sweep_background_tasks()
   .await` 失败只记 `background sweep failed: {error}` 诊断；调用链与返回类型本切片
   **不改**。
6. `crates/kiana-session/src/continuity.rs`
   - `ContinuityOptions`（72–105 行）：`state_dir/execution/checkpoints/background/
     background_max_concurrency/work/acceptance/max_execution_attempts`；
     `new`（88）与 `from_features`（约 143）是仅有的完整构造点，其余均用
     `..ContinuityOptions::new(...)`；`with_env_overrides`（170）只改标志位。
   - `ContinuityRuntime` 持有 `options` 并提供 `pub fn options()`；S6 已把
     `background_max_concurrency` 接到同一个注入点。
7. `crates/kiana-session/src/agent_session/core_init.rs` 63-67 行：
   `if let Some(options) = continuity_options.as_mut() { options.
   background_max_concurrency = Some(settings_manager.get_background_settings()
   .max_concurrency); }`。`get_background_settings()` 一次返回
   `BackgroundSettings { max_concurrency, retention_ms }`，`retention_ms` 默认
   `604_800_000`、`0` 合法（S1 已实现解析与诊断，本切片**不改** kiana-config）。
8. `crates/kiana-session/src/background/output.rs` 只有写入 API
   （`open/path/written/is_truncated/truncate_to/append/append_to_path`），没有读取；
   AC15 因此只断言"文件不存在"，不引入新错误类型。
9. 保留期语义先例：`crates/kiana-session/src/checkpoint/mod.rs:600-601` 用
   `retention_ms == 0 || now.saturating_sub(last_touch) > retention_ms` 判 stale，
   即 `0` = 永不清理、严格超过才清理。S7 与之一致。
10. 测试夹具先例：`crates/kiana-session/tests/background_concurrency.rs`
    - 顶部 `manager(dir, journal, notifier)` helper（17-27 行）直接构造
      `BackgroundTaskManager::new(BackgroundTaskOptions::new(..))`；
    - `a_queued_record_from_a_dead_process_is_terminalized_once`（159 行起）构造完整
      `BackgroundTaskRecord`、`pid: Some(u32::MAX - 1)`、`journal.save(record)` 后
      调 sweep；S7 的死 pid 夹具照此。

## 设计（D1–D6）

### D1 新建 `crates/kiana-session/src/background/retention.rs`

公开面（测试与 manager 都要用）：

```rust
/// 后台输出默认保留期（毫秒）：7 天，与 settings 默认值一致。
pub const DEFAULT_BACKGROUND_RETENTION_MS: u64 = 604_800_000;

/// 一次保留期清理的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// 成功删除输出文件的任务 id（按 `created_at_ms`、`task_id` 升序）。
    pub removed: Vec<String>,
    /// 已删除文件的实际字节数之和（`u64::saturating_add`）。
    pub removed_bytes: u64,
    /// 记录已过期但输出文件已不存在的任务 id（按同一顺序）。
    pub missing: Vec<String>,
}

/// 按保留期筛出"可以删除输出文件"的记录。
pub fn prune_expired(
    records: &[BackgroundTaskRecord],
    now_ms: u64,
    retention_ms: u64,
) -> Vec<&BackgroundTaskRecord>
```

语义（写进文档注释，测试逐条覆盖）：

- `retention_ms == 0` → 空（永不清理，与 checkpoint ledger 一致）。
- `cutoff = now_ms.saturating_sub(retention_ms)`。
- 过期时间戳 = `record.terminal.as_ref().map(|terminal| terminal.finished_at_ms)
  .unwrap_or(record.updated_at_ms)`（AC15 的 F 场景：终态但 `terminal` 缺失时回退）。
- 候选条件四项同时成立：`record.status.is_terminal()`、
  `record.notified`、`!record.work_backed`、`expiry < cutoff`（**严格早于**；恰好等于
  cutoff 不删）。
- 保持入参顺序，不做排序（排序是 manager 的职责，纯函数零 IO、零时钟）。
- 只返回引用，不删任何东西：删除是 manager 的 IO 行为，测试可以只测筛选。

### D2 journal trait 新增 `list_delivered`

在 `journal.rs` 的 `list_for_session` 之后新增**无默认实现**的方法（强制两个实现都
跟上）：

```rust
/// 枚举"已终态且通知已投递"的记录（跨会话，供保留期清理）。
///
/// 与 [`Self::list_recoverable`] 互补：这里只保留
/// `record.is_terminal() && record.notified`，`work_backed` 的记录也会返回，
/// 由清理侧决定跳过。顺序未定义，调用方自行排序。
///
/// 这是只读查询：不改变恢复语义，不触发通知，也不删除任何记录；清理只删除
/// `output_path` 指向的文件。
async fn list_delivered(&self) -> Result<Vec<BackgroundTaskRecord>, BackgroundTaskError>;
```

- `MemoryTaskJournal`：与 `list_recoverable` 同形态，过滤条件改为
  `record.is_terminal() && record.notified`，克隆返回。
- `DurableTaskJournal`：照 `list_recoverable`（547-573）的遍历写：`for (_, slot) in
  self.all_sessions().await?`，`slot.snapshot(&journal_target())` → `records_of` →
  `decode_record(stored)?`，过滤同上。**不要**写 `task_owner`（那是 resume 用的
  归属表）。文档注明 `all_sessions` 跳过其它存活进程持有的目录：这些会话由持有者
  启动时清理。

### D3 manager 新增 `prune_expired` 与 `sweep_and_prune`

`background/mod.rs`：

```rust
pub mod retention;
pub use retention::{DEFAULT_BACKGROUND_RETENTION_MS, PruneReport, prune_expired};
```

在 `BackgroundTaskManager` 的 `list` 附近新增：

```rust
/// 按保留期删除"已终态且已通知"任务的输出文件。
///
/// `retention_ms == 0` 立即返回空报告（永不清理），也不枚举 journal。
/// 只删除 `output_path` 指向的文件：journal 记录、`output_bytes`、状态与终态
/// 一律不改写（读取方据 `output_path` 得到 `NotFound`）。
pub async fn prune_expired(
    &self,
    now_ms: u64,
    retention_ms: u64,
) -> Result<PruneReport, BackgroundTaskError>

/// 启动清理：先 `sweep_for_session`（终态化 kill -9 遗留记录并发通知），再以
/// sweep 之后的当前时钟执行 `prune_expired`。顺序不可交换：先 prune 会漏掉
/// 仍是非终态的崩溃遗留输出。
pub async fn sweep_and_prune(
    self: &Arc<Self>,
    session_id: Option<&str>,
    retention_ms: u64,
) -> Result<(SweepReport, PruneReport), BackgroundTaskError>
```

`prune_expired` 实现要点：

1. `retention_ms == 0` → `Ok(PruneReport::default())`，不调 journal。
2. `let records = self.inner.options.journal.list_delivered().await?;`
3. `let mut expired = retention::prune_expired(&records, now_ms, retention_ms);`
4. 按 `(created_at_ms, task_id)` 升序排序（`sort_by` + `then_with`），保证 `removed`/
   `missing` 确定性。
5. 逐条：`tokio::fs::symlink_metadata(output_path)`：
   - `Ok(metadata)` → `tokio::fs::remove_file(output_path)`：
     - `Ok(())` → `removed.push(task_id)`，
       `removed_bytes = removed_bytes.saturating_add(metadata.len())`；
     - `Err(e)` 且 `e.kind() == ErrorKind::NotFound` → `missing.push(task_id)`（
       metadata 与 remove 之间的外部删除竞态）；
     - 其它 `Err(e)` → `return Err(BackgroundTaskError::Io(e))`。
   - `Err(e)` 且 `NotFound` → `missing.push(task_id)`；
   - 其它 `Err(e)` → `Err(BackgroundTaskError::Io(e))`。
   用 `symlink_metadata`（不跟随符号链接）与 `remove_file`（只删链接本身）配对，
   避免经损坏 journal 的符号链接误删目标文件。
6. 返回报告。

`sweep_and_prune`：

```rust
let sweep = self.sweep_for_session(session_id).await?;
let prune = self.prune_expired(now_millis(), retention_ms).await?;
Ok((sweep, prune))
```

`now_millis` 保持私有（prune 的时钟在 sweep 之后读取，正是 AC15 G/H 的"刚终态不被
清理"）。

### D4 配置与启动接线

1. `continuity.rs` 的 `ContinuityOptions` 新增：

```rust
/// `background.retentionMs` 的已解析值（毫秒，`0` = 永不清理），
/// `None` 表示未配置（使用默认 7 天）。仅在 [`Self::background`] 开启时生效。
pub background_retention_ms: Option<u64>,
```

`new` 与 `from_features` 填 `None`；`with_env_overrides` 不改。

2. `core_init.rs` 63-67 行改为一次读取 settings、同时注入两个字段：

```rust
if let Some(options) = continuity_options.as_mut() {
    let background = settings_manager.get_background_settings();
    options.background_max_concurrency = Some(background.max_concurrency);
    options.background_retention_ms = Some(background.retention_ms);
}
```

3. `recovery_api.rs::sweep_background_tasks` 改调组合入口，**返回类型不变**：

```rust
match self.background_task_manager() {
    Some(manager) => {
        let retention_ms = self
            .core
            .continuity
            .as_ref()
            .and_then(|continuity| continuity.options().background_retention_ms)
            .unwrap_or(DEFAULT_BACKGROUND_RETENTION_MS);
        manager
            .sweep_and_prune(Some(self.session_id().as_str()), retention_ms)
            .await
            .map(|(sweep, _prune)| Some(sweep))
    }
    None => Ok(None),
}
```

`DEFAULT_BACKGROUND_RETENTION_MS` 从 `crate::background` 引入。prune 报告在启动路径
丢弃（AC15 没有要求暴露；headless/TUI 展示归 S8/WP19）。`sdk.rs` 不动。

### D5 新建 `crates/kiana-session/tests/background_retention.rs`

五个测试（名字与 AC15 一致），全部用 `MemoryTaskJournal` + `RecordingNotifier`：

```rust
mod common; // 仅当用到 ENV_LOCK；本文件不需要可删
```

本切片测试**不需要** `common`（不建 harness、不改环境），也不要 `mod common;`。

夹具：

- `const DAY: u64 = 86_400_000;`
- `fn now_ms() -> u64`（`SystemTime::now().duration_since(UNIX_EPOCH)`）。
- `fn manager(dir, journal, notifier) -> Arc<BackgroundTaskManager>`：照
  `background_concurrency.rs:17-27`。
- `async fn save_record(journal: &MemoryTaskJournal, path: PathBuf, spec: RecordSpec)
  -> BackgroundTaskRecord`：写入输出文件（内容长度可控），构造完整记录
  （`version: 1`、`parent_session_id: "parent"`、`parent_turn_id: "turn-1"`、
  `tool: "agent"`、`description: None`、`attempts: 1`、`pid: None`、`work_id: None`、
  `run_id: None`，其余按场景），`journal.save(record.clone())` 后返回。
- `RecordSpec` 至少覆盖：`task_id`、`status`、`notified`、`work_backed`、
  `terminal: Option<u64>`（`finished_at_ms`；`Some` 时构造
  `BackgroundTaskTerminal { status, reason: None, exit_code: Some(0),
  usage: TaskUsage::default(), acceptance: None, finished_at_ms }`）、
  `updated_at_ms`、`created_at_ms`、`output: &'static [u8]`。
  `output_bytes` = `output.len()`，`output_truncated: false`。

测试 1 `prune_matrix`（`#[tokio::test(flavor = "current_thread")]`）：A/B/C 同一夹具，
`now = now_ms()`（下同）：

- 纯函数：`prune_expired(&[A,B,C], now, 7*DAY)` 的 id 序列 == `["A"]`。
- manager：`prune_expired(now, 7*DAY).await` == `PruneReport { removed: vec!["A"],
  removed_bytes: 3, missing: vec![] }`（A 的输出写 3 字节；B/C 各写不同长度）；
  `tokio::fs::read(A.output_path)` 为 `ErrorKind::NotFound`；B/C 文件仍在。
- D 场景（新夹具）：终态、`notified=false`、`updated_at=now-30d`、有 `terminal`
  （`finished_at=now-30d`）→ `removed == []`，文件仍在。
- E 场景（新夹具）：终态、`notified=true`、`work_backed=true`、
  `finished_at=now-30d` → `removed == []`，文件仍在。
- F 场景（新夹具）：终态、`notified=true`、`terminal: None`、
  `updated_at_ms=now-8d` → `removed == ["F"]`，文件消失。
- `retention_ms=0`（新夹具）：A 同款（`finished_at=now-8d`）→
  `prune_expired(now, 0)` == `PruneReport::default()`，文件仍在。
- missing（新夹具）：终态已过期记录但**不写**输出文件（或写完先
  `tokio::fs::remove_file`）→ 报告 `{ removed: [], removed_bytes: 0,
  missing: ["<id>"] }`，`Result` 为 `Ok`。

测试 2 `prune_keeps_non_terminal_and_work_backed`：同一夹具放 C（Running、
`updated_at=now-30d`、无 terminal）、D（终态、`notified=false`、
`updated_at=now-30d`）、E（终态、`notified=true`、`work_backed=true`、
`updated_at=now-30d`），全部写输出文件；`prune_expired(now + 30*DAY, 7*DAY)` →
`removed == []`、`missing == []`、`removed_bytes == 0`，三个文件都存在，三条记录
状态不变。

测试 3 `dead_process_records_are_terminalized_then_retained`：G（Queued）、H
（Running）、I（Running、`work_backed=true`），三者 `pid=Some(u32::MAX-1)`、
`notified=false`、`updated_at=now-30d`、无 `terminal`、`created_at_ms` 分别为
1/2/3，各自写输出文件；调用
`manager.sweep_and_prune(Some("parent"), 7*DAY).await`：

- `sweep.terminalized` 排序后 == `["G","H"]`（journal 枚举顺序不保证，比较前排序）；
  `sweep.skipped_work_backed == ["I"]`。
- `prune == PruneReport::default()`（刚终态不被清理）。
- G：`Interrupted`、`terminal.reason == Some("never_started")`、`notified`；
  H：`Interrupted`、`reason == Some("process_lost")`、`notified`；
  I：仍 `Running`、`notified == false`，文件仍在。
- 再 `prune_expired(now + 8*DAY, 7*DAY)`：`removed`（排序后）== `["G","H"]`、
  `missing == []`、`removed_bytes == G 文件长度 + H 文件长度`；G/H 文件
  `NotFound`；I 记录仍 `Running` 且文件仍在。

测试 4 `prune_alone_never_removes_non_terminal_output`：同款 G/H/I 夹具，但**只**调
`prune_expired(now + 30*DAY, 7*DAY)` → `removed == []`，三条记录状态仍
`Queued`/`Running`/`Running`，三个输出文件都存在（证明清理不能绕过 sweep）。

测试 5 `record_survives_prune_and_output_path_is_gone`：A（终态、`notified=true`、
`finished_at=now-8d`、输出 7 字节）；清理前用 `manager.list("parent")` 记下
`output_bytes`；`prune_expired(now, 7*DAY)` 后：

- `manager.list("parent")` 仍返回 1 条，`status`、`terminal`、
  `output_bytes == 7`、`output_truncated == false` 与清理前完全相等；
- `manager.task("A")` 同样可读；
- `tokio::fs::read(&record.output_path)` 为 `ErrorKind::NotFound`。

测试不得调用 `std::env::set_var`/`remove_var`，不得使用 `cargo test` 作为门禁。

### D6 不新增序列化/协议面

`PruneReport` 只在内存返回，不落盘、不进模型上下文、不进协议流；本切片没有新的
`kiana-json` 调用点，不新增依赖，不改 `Cargo.lock`。journal 记录格式与字段不变
（`list_delivered` 只读）。

## 与 plan 的已知偏差（需要在报告第 4 节逐条说明）

1. **journal trait 新增 `list_delivered`**：plan 的 S7 落点没有列
   `background/journal.rs` 与 `background/durable.rs`。现有 trait 无法枚举"终态且已
   通知"的记录（`list_recoverable` 恰是补集，`list_for_session` 需要会话 id），跨会话
   清理必须新增只读枚举；两个实现各一处，`all_sessions` 语义沿用。
2. **`ContinuityOptions.background_retention_ms` + `core_init.rs` 注入**：plan 只写
   "会话启动接线"在 `recovery_api.rs`，但 `AgentSession` 拿不到 `SettingsManager`；
   S6 已在同一注入点接 `background_max_concurrency`，S7 复用同一点一次读取
   settings。生产值经 `ContinuityRuntime::options()` 读取，默认常量兜底。
3. **`sweep_and_prune(session, retention_ms)` 的保留期是显式参数**：与 AC15 的调用
   形态一致；manager 不存保留期，避免出现"构造时配置"与"调用时参数"两套来源。
4. **`sweep_background_tasks` 返回值保持 `Option<SweepReport>`**：AC15 没有要求把
   `PruneReport` 暴露到会话 API；丢弃 prune 报告使 `sdk.rs` 与
   `continuity_wiring.rs` 的既有断言（`report.terminalized == vec!["task_crashed"]`）
   零改动。
5. **删除只针对 `record.output_path`，不校验路径归属 `output_dir`**：journal 是本地
   可信状态；`symlink_metadata` + `remove_file` 对符号链接只删链接本身，不会误删
   目标。AC15 没有路径越界场景，新增校验会扩大范围且需要新的错误语义。
6. **`retentionMs=0` 在 manager 层提前返回、不枚举 journal**：AC15 只要求
   `removed` 为空；提前返回避免无意义的跨会话快照（durable `all_sessions` 有锁开销）。
   纯函数同样返回空，两层语义一致。
7. **不做周期清理、不做输出读取 API**：24h 周期在 ClaudeCode 里是 ant-only；Kiana
   只做启动时一次。读取/过期错误归 WP19（AC15 明示）。

## 触点表

| 文件 | 改动 |
|---|---|
| `crates/kiana-session/src/background/retention.rs` | **新建**：常量、`PruneReport`、纯函数 `prune_expired` 与文档 |
| `crates/kiana-session/src/background/mod.rs` | `pub mod retention;`、再导出；manager 的 `prune_expired`、`sweep_and_prune` |
| `crates/kiana-session/src/background/journal.rs` | trait 新增 `list_delivered`（无默认实现）+ `MemoryTaskJournal` 实现 |
| `crates/kiana-session/src/background/durable.rs` | `DurableTaskJournal::list_delivered`（走 `all_sessions`） |
| `crates/kiana-session/src/continuity.rs` | `ContinuityOptions.background_retention_ms`（`new`/`from_features` = `None`） |
| `crates/kiana-session/src/agent_session/core_init.rs` | 一次读取 settings，注入并发上限与保留期 |
| `crates/kiana-session/src/agent_session/recovery_api.rs` | `sweep_background_tasks` 改调 `sweep_and_prune`，返回类型不变 |
| `crates/kiana-session/tests/background_retention.rs` | **新建**：五个验收测试 |
| `docs/plans/slices/WP05-S7_result.md` | **新建**：验收报告 |

不改：`crates/kiana-config/**`（S1 已完成）、`crates/kiana-session/src/sdk.rs`、
`crates/kiana-session/src/background/output.rs`、`background/tool.rs`、
`tests/background_concurrency.rs`、`tests/continuity_wiring.rs`、`schemas/**`、
`ARCHITECTURE.md`、`docs/implementation/**`、`CLAUDE.md`、`reference_project/**`。

## 不做项（明确边界）

- 不新增后台输出读取 API、不实现 "background output expired" 错误（WP19）。
- 不做 24h 周期清理、不做后台 housekeeping 任务；只在会话启动时一次
  `sweep_and_prune`。
- 不删除 journal 记录、不改 `status/terminal/output_bytes/output_truncated/
  notified`；清理只删输出文件。
- 不清理 `work_backed` 记录（Work 账本权威，由 Work 对账路径处理）。
- 不新增 settings 键、不改解析与诊断（S1 已交付 `retentionMs`）。
- 不改 `sweep`/`sweep_for_session`/`terminalize` 的既有语义与通知行为。
- 不做 headless/兼容/文档（S8）。

## 硬性约束

1. 不得执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout` 等任何
   改写仓库状态或历史的操作；改动留在工作区。
2. 不升级、不新增任何依赖；`Cargo.lock` 必须零变化（不出现 `Cargo.lock` diff）。
3. 禁止用 `cargo fmt` 修改文件，只能 `cargo fmt --check`。改动前基线（本机实测）：
   `kiana-session` 共 54 处差异、18 个文件；其中
   `src/agent_session/core_init.rs` 有 2 处属于基线（**不得新增**，行号可随改动移动）；
   `src/continuity.rs`、`src/background/mod.rs`、`src/background/journal.rs`、
   `src/background/durable.rs`、`src/agent_session/recovery_api.rs` **不在基线内，必须
   零新增**；新建的 `src/background/retention.rs` 与 `tests/background_retention.rs`
   必须 rustfmt-clean。统计命令：`grep -c '^Diff in '`，按文件聚合用
   `grep '^Diff in ' <log> | sed -E 's/:[0-9]+:?$//' | sort | uniq -c`。
4. 不得删除既有用例、不得新增 `#[ignore]`、不得放宽既有断言；不改
   `crates/kiana-session/tests/background_concurrency.rs`、
   `tests/background_limits.rs`、`tests/continuity_wiring.rs` 的既有用例。
5. 测试不得在 `ENV_LOCK`（`tests/common` 的锁）之外修改进程环境变量。**本切片所有
   场景都由显式参数（`now_ms`/`retention_ms`）驱动，测试代码不得调用
   `std::env::set_var` / `remove_var`，也不得 `mod common;`**（不建 harness）。
6. 本切片没有新的磁盘/协议序列化格式；`PruneReport` 只进内存，不新增落盘 JSON，
   不新增 `kiana-json` 调用点；journal 记录格式与字段不变（`list_delivered` 只读）。
7. 保持单线程 `LocalSet` 语义；不得引入新线程/周期任务（只做启动时一次清理）；取消
   仍用 `CancellationToken`。
8. 只改「触点表」列出的文件；发现必须触及其它文件时，先在报告里说明理由，不要静默扩大
   范围。特别是**不要**改 `sdk.rs`（`sweep_background_tasks` 返回类型保持不变）、
   `background/output.rs`、`background/tool.rs`、`kiana-config/**`。
9. 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
   `schemas/`；`docs/plans/` 只写 `WP05-S7_result.md`（不要碰
   `docs/plans/README.md`、`ROADMAP.md` 与其它 plan 文件）。
10. 新增注释/文档全部中文；错误消息与既有英文文案保持一致。
11. **`cargo test --test background_retention` 不得作为验收门禁**；门禁一律用
    `cargo nextest run -p kiana-session --test background_retention`（每个测试独立
    进程）。新增测试二进制内的 5 个测试都必须能在 nextest 下独立通过。
12. `cargo check` 的 `--tests` 只能出现一次；clippy/fmt 的退出码要重定向到文件后单独
    `echo $?`。

## 构建与自检

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 编译
cargo check -p kiana-session --tests

# 新增验收（必须用 nextest）
cargo nextest run -p kiana-session --test background_retention

# 回归
cargo nextest run -p kiana-session --test background_concurrency
cargo nextest run -p kiana-session --test background_limits
cargo nextest run -p kiana-session --test continuity_wiring
cargo nextest run -p kiana-session --test recovery_ordering
cargo nextest run -p kiana-session --lib continuity
cargo nextest run -p kiana-config --test shell_settings

# 格式（只校验；基线：54 处/18 文件，core_init.rs 2 处属基线；
# continuity.rs / background/{mod,journal,durable}.rs / recovery_api.rs / 新文件
# 必须零新增）
cargo fmt --check -p kiana-session > /tmp/WP05-S7-fmt-session.txt 2>&1; echo $?
grep -c '^Diff in ' /tmp/WP05-S7-fmt-session.txt
grep '^Diff in ' /tmp/WP05-S7-fmt-session.txt | sed -E 's/:[0-9]+:?$//' | sort | uniq -c

# clippy
cargo clippy -p kiana-session --all-targets > /tmp/WP05-S7-clippy.txt 2>&1; echo $?

# 工作区
git diff --stat
git status --short
git diff -- Cargo.lock
```

已知环境限制：`continuity_wiring` 在默认 bwrap 沙箱下若出现
`bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted`，
用项目支持的 Landlock 后端补充复跑并在报告中注明，不得修改用例绕过：
`KIANA_SANDBOX=landlock cargo nextest run -p kiana-session --test continuity_wiring`。

## 完成定义

- [ ] `crates/kiana-session/src/background/retention.rs` 存在，公开
      `DEFAULT_BACKGROUND_RETENTION_MS: u64 = 604_800_000`、
      `PruneReport { removed: Vec<String>, removed_bytes: u64, missing: Vec<String> }`
      （`Debug + Clone + Default + PartialEq + Eq`）与纯函数
      `prune_expired(&[BackgroundTaskRecord], now_ms, retention_ms) -> Vec<&BackgroundTaskRecord>`；
      文档注释写明：`retention_ms == 0` → 空、`cutoff = now.saturating_sub(retention)`、
      时间戳取 `terminal.finished_at_ms` 缺失回退 `updated_at_ms`、四项条件
      （终态 + `notified` + `!work_backed` + 严格早于 cutoff）、保持入参顺序、零 IO。
- [ ] `background/journal.rs`：trait 在 `list_for_session` 之后新增**无默认实现**的
      `async fn list_delivered(&self) -> Result<Vec<BackgroundTaskRecord>,
      BackgroundTaskError>`，文档说明与 `list_recoverable` 互补、顺序未定义、只读；
      `MemoryTaskJournal` 按 `record.is_terminal() && record.notified` 过滤克隆。
- [ ] `background/durable.rs`：`DurableTaskJournal::list_delivered` 照
      `list_recoverable` 的遍历（`all_sessions` → `snapshot` → `records_of` →
      `decode_record`）实现同一过滤；**不写** `task_owner`；文档注明 `all_sessions`
      跳过其它存活进程持有的目录。
- [ ] `background/mod.rs`：`pub mod retention;` 与 re-export
      `DEFAULT_BACKGROUND_RETENTION_MS, PruneReport, prune_expired` 就位；
      `BackgroundTaskManager::prune_expired(&self, now_ms, retention_ms)`：
      `0` 提前返回空报告且不枚举 journal；候选按 `(created_at_ms, task_id)` 升序；
      `symlink_metadata` + `remove_file`，`NotFound` 进 `missing`，其它 IO 错误返回
      `BackgroundTaskError::Io`，`removed_bytes` 用 `saturating_add`；
      `sweep_and_prune(self: &Arc<Self>, Option<&str>, u64) ->
      Result<(SweepReport, PruneReport), BackgroundTaskError>` 先
      `sweep_for_session` 再以 `now_millis()` 调 `prune_expired`；`now_millis` 仍私有。
- [ ] `continuity.rs`：`ContinuityOptions` 新增 `pub background_retention_ms:
      Option<u64>`，`new`/`from_features` 填 `None`，`with_env_overrides` 不改。
- [ ] `core_init.rs`：一次 `get_background_settings()` 同时注入
      `background_max_concurrency` 与 `background_retention_ms`（保持既有整体
      `if let Some(options) = continuity_options.as_mut()` 结构）。
- [ ] `recovery_api.rs`：`sweep_background_tasks` 从
      `continuity.options().background_retention_ms` 取值（`None` 回退
      `DEFAULT_BACKGROUND_RETENTION_MS`），调 `sweep_and_prune(Some(session), retention)`，
      丢弃 prune 报告；**返回类型保持 `Result<Option<SweepReport>, BackgroundTaskError>`**。
- [ ] `tests/background_retention.rs` 五个测试（`prune_matrix`、
      `prune_keeps_non_terminal_and_work_backed`、
      `dead_process_records_are_terminalized_then_retained`、
      `prune_alone_never_removes_non_terminal_output`、
      `record_survives_prune_and_output_path_is_gone`）在 nextest 下全部通过，断言
      覆盖任务书 D5 的每一条（精确 `removed`/`missing`/`removed_bytes`、`retention=0`、
      F 回退 `updated_at_ms`、D/E 不删、missing 语义、G/H/I 的 sweep+prune 顺序、
      先 prune 后 sweep 负例、清理后记录与 `output_bytes` 不变、输出文件
      `ErrorKind::NotFound`）。
- [ ] 回归命令全部通过（`background_concurrency`、`background_limits`、
      `continuity_wiring`、`recovery_ordering`、`--lib continuity`、
      `kiana-config --test shell_settings`）。
- [ ] `Cargo.lock` 零差异；`cargo fmt --check` 与基线一致（`core_init.rs` 仍为 2 处，
      其余触点与新文件零新增）；clippy `--all-targets` 退出码 0 或只有既存警告
      （逐条列出并注明既存）。
- [ ] 未删除用例、未新增 `#[ignore]`、未放宽断言；新增注释/文档为中文；测试未修改
      进程环境变量。
- [ ] `docs/plans/slices/WP05-S7_result.md` 报告包含六节：
      1. 改动文件与每个文件的行为变化；
      2. 新增验收的原始命令与结果（逐用例列出，含 5 个测试的关键断言结论）；
      3. 回归的原始命令与结果；
      4. 与任务书的偏差（逐条理由；**至少覆盖任务书「与 plan 的已知偏差」第 1–6 条**：
         `list_delivered` 新增、`background_retention_ms` + `core_init.rs` 注入、
         `sweep_and_prune` 显式保留期参数、`sweep_background_tasks` 返回类型不变、
         不校验 `output_path` 归属、`retention_ms=0` 提前返回）；
      5. 未做/偏离（如有，逐条理由；第 7 条「不做周期清理/读取 API」也应在此说明）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
