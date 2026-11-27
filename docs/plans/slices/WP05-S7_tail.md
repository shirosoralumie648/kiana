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
