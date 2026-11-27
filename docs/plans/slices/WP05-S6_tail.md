## 硬性约束

1. 不得执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout` 等任何
   改写仓库状态或历史的操作；改动留在工作区。
2. 不升级、不新增任何依赖；`Cargo.lock` 必须零变化（不出现 `Cargo.lock` diff）。
3. 禁止用 `cargo fmt` 修改文件，只能 `cargo fmt --check`。改动前基线（本机实测）：
   `kiana-session` 共 54 处差异、18 个文件；其中
   `src/agent_session/core_init.rs` 有 2 处属于基线（**不得新增**）；
   `src/continuity.rs` 与 `src/background/mod.rs` **不在基线内，必须零新增**；
   新建的 `src/background/limits.rs` 与 `tests/background_limits.rs` 必须 rustfmt-clean。
   统计命令：`grep -c '^Diff in '`，按文件聚合用
   `grep '^Diff in ' <log> | sed -E 's/:[0-9]+:?$//' | sort | uniq -c`。
4. 不得删除既有用例、不得新增 `#[ignore]`、不得放宽既有断言；不改
   `crates/kiana-session/tests/background_concurrency.rs` 的既有用例。
5. 测试不得在 `ENV_LOCK`（`tests/common` 的锁）之外修改进程环境变量。**本切片所有
   环境变量场景都通过纯函数 `resolve_background_limits(.., Some("..."))` 覆盖，测试
   代码不得调用 `std::env::set_var` / `remove_var`**。
6. 本切片没有新的磁盘/协议序列化格式；不新增落盘 JSON，不新增
   `kiana-json` 调用点（诊断只进内存）。
7. 保持单线程 `LocalSet` 语义；不得引入新线程/后台任务；取消仍用 `CancellationToken`。
8. 只改「触点表」列出的文件；发现必须触及其它文件时，先在报告里说明理由，不要静默扩大
   范围。
9. 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
   `schemas/`；`docs/plans/` 只写 `WP05-S6_result.md`（不要碰
   `docs/plans/README.md`、`ROADMAP.md` 与其它 plan 文件）。
10. 新增注释/文档全部中文；诊断文案与错误消息保持英文（与既有 CLI 一致）。
11. **`cargo test --test background_limits` 不得作为验收门禁**（同一测试二进制内
    `OnceLock` 无法 reset，T2/T3 会互相污染，执行顺序不定）；门禁一律用
    `cargo nextest run -p kiana-session --test background_limits`（每个测试独立进程）。
    新增测试二进制内的 4 个测试都必须能在 nextest 下独立通过。
12. `cargo check` 的 `--tests` 只能出现一次；clippy/fmt 的退出码要重定向到文件后单独
    `echo $?`。

## 构建与自检

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 编译
cargo check -p kiana-session --tests

# 新增验收（必须用 nextest）
cargo nextest run -p kiana-session --test background_limits

# 回归
cargo nextest run -p kiana-session --test background_concurrency
cargo nextest run -p kiana-session --test continuity_wiring
cargo nextest run -p kiana-session --test recovery_ordering
cargo nextest run -p kiana-session --lib continuity
cargo nextest run -p kiana-config --test shell_settings

# 格式（只校验；基线：54 处/18 文件，core_init.rs 2 处属基线，
# continuity.rs / background/mod.rs / 新文件必须零新增）
cargo fmt --check -p kiana-session > /tmp/WP05-S6-fmt-session.txt 2>&1; echo $?
grep -c '^Diff in ' /tmp/WP05-S6-fmt-session.txt
grep '^Diff in ' /tmp/WP05-S6-fmt-session.txt | sed -E 's/:[0-9]+:?$//' | sort | uniq -c

# clippy
cargo clippy -p kiana-session --all-targets > /tmp/WP05-S6-clippy.txt 2>&1; echo $?

# 工作区
git diff --stat
git status --short
git diff -- Cargo.lock
```

已知环境限制：本机偶尔出现网络/沙箱环境导致的无关失败；若出现，先确认与改动无关并在
报告中注明，不得修改用例绕过。`continuity_wiring`、`recovery_ordering` 用时会比新增
测试长，属正常。

## 完成定义

- [ ] `crates/kiana-session/src/background/limits.rs` 存在，公开
      `BackgroundDiagnostic { kind, message }` 与
      `resolve_background_limits(settings: Option<u32>, env: Option<&str>) ->
      (usize, Vec<BackgroundDiagnostic>)`，12 行语义表逐行成立；settings 诊断在前、
      env 诊断在后；env 非法文案精确为
      `Invalid KIANA_BACKGROUND_CONCURRENCY="{raw}" (expected positive integer); ignored`
      （`{raw}` 未 trim），settings 非法文案与 `kiana-config` 同文。
- [ ] `background/mod.rs`：`pub mod limits;` 与 re-export 就位；
      `effective_background_concurrency()` 为公开、无副作用 getter；
      `background_permits()` 首次初始化走 resolve 并把结果写回
      `BACKGROUND_CONCURRENCY`；`configure_background_concurrency` 签名与实现不变。
- [ ] `continuity.rs`：`ContinuityOptions` 新增 `pub background_max_concurrency:
      Option<u32>`，`new`/`from_features` 填 `None`，其它构造点无需改动（均有 `..`）；
      `ContinuityRuntime::new` 在 manager 构建前 resolve + configure，
      `background=false` 时无诊断且无 manager；冲突诊断文案精确为
      `background.maxConcurrency ignored: process pool already initialized to <N>`。
- [ ] `core_init.rs`：在 `ContinuityRuntime::new` 之前用
      `settings_manager.get_background_settings().max_concurrency` 注入；覆盖
      settings 与 `KIANA_CONTINUITY` 两条启用路径；`continuity_disabled` 时不注入。
- [ ] `tests/background_limits.rs` 四个测试（`resolve_matrix`、
      `settings_drives_semaphore`、`process_pool_conflict_diagnostic`、
      `background_settings_parse_and_validate`）在 nextest 下全部通过；T2 走
      `create_harness` + `settings_from_json({"background":{"maxConcurrency":2}})`，
      断言第三个任务 `Queued`、释放后转 `Running`、每个任务恰好一条通知。
- [ ] 回归命令全部通过（`background_concurrency`、`continuity_wiring`、
      `recovery_ordering`、`--lib continuity`、`kiana-config --test shell_settings`）。
- [ ] `Cargo.lock` 零差异；`cargo fmt --check` 与基线一致（`core_init.rs` 仍为 2 处，
      其余触点与新文件零新增）；clippy `--all-targets` 退出码 0 或只有既存警告
      （逐条列出并注明既存）。
- [ ] 未删除用例、未新增 `#[ignore]`、未放宽断言；新增注释/文档为中文；测试未修改
      进程环境变量。
- [ ] `docs/plans/slices/WP05-S6_result.md` 报告包含六节：
      1. 改动文件与每个文件的行为变化；
      2. 新增验收的原始命令与结果（逐用例列出，含 T1 12 行矩阵结论）；
      3. 回归的原始命令与结果；
      4. 与任务书的偏差（逐条理由；**至少覆盖任务书「与 plan 的已知偏差」4 条**：
         `core_init.rs` 注入点、`resolve_background_limits` 参数形态与 12 行矩阵、
         session 侧与 S1 config 测试的重复、`background_permits` 首次初始化写回
         `OnceLock` 的语义收紧）；
      5. 未做/偏离（如有，逐条理由）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
